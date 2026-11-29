//! The adaptive jitter buffer (server plan §5), split in two so the audio callback
//! never locks or allocates:
//!
//! - [`Lateness`] runs on the network thread: it tracks how late each frame arrives
//!   over 2 s and picks the target depth (95th percentile + 1 frame, within the
//!   setting's range; shrinks by one frame per 2 s of smooth delivery).
//! - [`Playout`] runs in the output callback: fixed slots keyed by frame index,
//!   with the same start / skip-ahead / conceal rules as the Android receiver, plus
//!   a 1 ms crossfade at every seam so a gap or a skip never clicks.

use super::net::FRAME;
use std::collections::VecDeque;

/// Interleaved stereo samples of one 5 ms frame.
pub const SAMPLES: usize = FRAME * 2;
pub type Pcm = [i16; SAMPLES];
const SLOTS: usize = 64;
/// Crossfade length at seams: 1 ms at 48 kHz.
const FADE: usize = 48;

/// Target depth range in frames: Lowest delay / Balanced / Smooth (5–15, 5–30, 20–80 ms).
pub fn range(setting: i32) -> (u32, u32) {
    match setting {
        0 => (1, 3),
        2 => (4, 16),
        _ => (1, 6),
    }
}

/// Frames of depth a stream with `per_packet` 5 ms frames in each packet needs at least,
/// and may grow to: one whole packet in hand, plus the setting's range.
pub fn range_for(setting: i32, per_packet: u32) -> (u32, u32) {
    let (min, max) = range(setting);
    let p = per_packet.max(1);
    if p == 1 {
        return (min, max);
    }
    (min.max(p), max.max(2 * p + 1))
}

pub struct Lateness {
    frame_ms: f64,
    min: u32,
    max: u32,
    /// What frames rescued by their AUDIO_REPEAT call for (in frames, 0 = none lately):
    /// the copy travels `tx::REPEAT_DELAY` after the original, so when originals get lost
    /// the buffer must hold that long for the copies to be in time. It may exceed `max`
    /// up to `rescue_max`, and decays a frame per 2 s once 30 s pass without a rescue.
    rescue: u32,
    rescue_max: u32,
    last_rescue: f64,
    last_decay: f64,
    /// Per packet in the last 2 s: arrival ms and arrival − index × frame.
    arrivals: VecDeque<(f64, f64)>,
    target: u32,
    last_shrink: f64,
}

impl Lateness {
    pub fn new(frame_ms: u32, (min, max): (u32, u32)) -> Self {
        let repeat = super::tx::REPEAT_DELAY.as_secs_f64() * 1000.0;
        let rescue_max = max.max((repeat / frame_ms as f64).ceil() as u32 + 3);
        Lateness { frame_ms: frame_ms as f64, min, max, rescue: 0, rescue_max, last_rescue: 0.0, last_decay: 0.0, arrivals: VecDeque::new(), target: min, last_shrink: 0.0 }
    }

    #[cfg(test)]
    pub fn target(&self) -> u32 {
        self.target
    }

    /// Record one arrival of a frame's first copy; `repeat` when that was its AUDIO_REPEAT
    /// (the original was lost or is later still). Returns the new target depth in frames.
    pub fn push(&mut self, index: u64, arrival_ms: f64, repeat: bool) -> u32 {
        let offset = arrival_ms - index as f64 * self.frame_ms;
        if repeat {
            // Not jitter: the copy is late by design. Hold enough to play the next one in time.
            if let Some(best) = self.arrivals.iter().map(|a| a.1).reduce(f64::min) {
                let want = (((offset - best) / self.frame_ms).ceil().max(0.0) as u32 + 1).min(self.rescue_max);
                self.rescue = self.rescue.max(want);
                self.last_rescue = arrival_ms;
            }
        } else {
            self.arrivals.push_back((arrival_ms, offset));
        }
        if self.rescue > 0 && arrival_ms - self.last_rescue >= 30_000.0 && arrival_ms - self.last_decay >= 2000.0 {
            self.rescue -= 1;
            self.last_decay = arrival_ms;
        }
        if self.arrivals.is_empty() {
            self.target = self.target.max(self.rescue.min(self.rescue_max));
            return self.target;
        }
        while self.arrivals.front().is_some_and(|(t, _)| arrival_ms - t > 2000.0) {
            self.arrivals.pop_front();
        }
        // Lateness against the best-timed packet of the window: a steady offset isn't jitter.
        let best = self.arrivals.iter().map(|a| a.1).fold(f64::INFINITY, f64::min);
        let mut late: Vec<f64> = self.arrivals.iter().map(|a| a.1 - best).collect();
        late.sort_by(f64::total_cmp);
        let p95 = late[((late.len() - 1) as f64 * 0.95) as usize];
        let want = ((p95 / self.frame_ms).ceil() as u32 + 1).clamp(self.min, self.max).max(self.rescue);
        if want > self.target {
            self.target = want;
            self.last_shrink = arrival_ms;
        } else if want < self.target && arrival_ms - self.last_shrink >= 2000.0 {
            self.target -= 1;
            self.last_shrink = arrival_ms;
        }
        self.target
    }
}

#[derive(Clone, Copy)]
struct Slot {
    index: u64,
    full: bool,
    pcm: Pcm,
}

/// What [`Playout::pop`] produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Popped {
    Frame,
    /// The previous frame again, 6 dB down and fading out.
    Concealed,
    Silence,
}

pub struct Playout {
    slots: Box<[Slot; SLOTS]>,
    count: usize,
    next: Option<u64>,
    started: bool,
    last: Pcm,
    has_last: bool,
    concealed: u32,
    /// Last sample pair written, and whether the next frame follows it directly.
    prev: [i16; 2],
    continuous: bool,
    /// Frames that arrive together (one packet's worth): never skip ahead over that much.
    pub burst: usize,
    /// Output ticks spent waiting for the current frame.
    held: usize,
}

impl Default for Playout {
    fn default() -> Self {
        Self::new()
    }
}

impl Playout {
    /// Allocates once, here; nothing in `push`/`pop` allocates.
    pub fn new() -> Self {
        Playout {
            slots: Box::new([Slot { index: 0, full: false, pcm: [0; SAMPLES] }; SLOTS]),
            count: 0,
            next: None,
            started: false,
            last: [0; SAMPLES],
            has_last: false,
            concealed: 0,
            prev: [0; 2],
            continuous: false,
            burst: 1,
            held: 0,
        }
    }

    pub fn depth(&self) -> usize {
        self.count
    }

    /// False for duplicates and frames already too late.
    pub fn push(&mut self, index: u64, pcm: &Pcm) -> bool {
        if self.next.is_some_and(|n| index < n) {
            return false;
        }
        let slot = &mut self.slots[(index % SLOTS as u64) as usize];
        if slot.full {
            if slot.index == index {
                return false;
            }
            // A stale frame far behind: replaced.
            self.count -= 1;
        }
        slot.index = index;
        slot.full = true;
        slot.pcm = *pcm;
        self.count += 1;
        true
    }

    fn first(&self) -> Option<u64> {
        self.slots.iter().filter(|s| s.full).map(|s| s.index).min()
    }

    fn take(&mut self, index: u64) -> bool {
        let slot = &mut self.slots[(index % SLOTS as u64) as usize];
        if slot.full && slot.index == index {
            slot.full = false;
            self.count -= 1;
            true
        } else {
            false
        }
    }

    /// The next 5 ms of output into `out`, at `target` frames of depth.
    pub fn pop(&mut self, target: usize, out: &mut Pcm) -> Popped {
        let target = target.max(1);
        let popped = self.pop_inner(target, out);
        match popped {
            Popped::Silence => {
                out.fill(0);
                if self.prev != [0, 0] {
                    // Ramp from the last sample down to zero instead of stepping.
                    self.seam(out);
                }
                self.continuous = false;
            }
            Popped::Frame | Popped::Concealed => {
                if !self.continuous {
                    self.seam(out);
                }
                self.continuous = popped == Popped::Frame;
            }
        }
        self.prev = [out[SAMPLES - 2], out[SAMPLES - 1]];
        popped
    }

    fn pop_inner(&mut self, target: usize, out: &mut Pcm) -> Popped {
        if !self.started {
            if self.count < target {
                return Popped::Silence;
            }
            self.started = true;
            self.next = self.first();
            self.continuous = false;
        }
        // Running too far behind (a burst arrived): skip ahead so delay doesn't build up.
        while self.count > target + 1 + self.burst.max(1) {
            let Some(k) = self.first() else { break };
            self.take(k);
            self.next = Some(k + 1);
            self.continuous = false;
        }
        let Some(n) = self.next else { return Popped::Silence };
        self.next = Some(n + 1);
        let slot = (n % SLOTS as u64) as usize;
        if self.take(n) {
            *out = self.slots[slot].pcm;
            self.held = 0;
            self.last = *out;
            self.has_last = true;
            self.concealed = 0;
            return Popped::Frame;
        }
        self.continuous = false;
        // Below the target depth (it just grew: frames are being rescued by their late
        // repeats): wait for this frame rather than give up on it, which deepens the buffer.
        if self.count < target && self.held < target {
            self.next = Some(n);
            self.held += 1;
        } else {
            self.held = 0;
        }
        if self.count == 0 && self.concealed > 0 {
            // Nothing coming: wait for the stream to refill before playing again.
            self.started = false;
            self.next = None;
            return Popped::Silence;
        }
        self.concealed += 1;
        if self.concealed == 1 && self.has_last {
            for (i, (o, s)) in out.iter_mut().zip(self.last.iter()).enumerate() {
                let fade = 1.0 - (i / 2) as f32 / FRAME as f32;
                *o = ((*s as f32) * 0.5 * fade) as i16;
            }
            return Popped::Concealed;
        }
        Popped::Silence
    }

    /// Crossfade from the last sample written into the start of `out`.
    fn seam(&self, out: &mut Pcm) {
        for i in 0..FADE {
            let t = (i + 1) as f32 / (FADE + 1) as f32;
            for c in 0..2 {
                let o = &mut out[i * 2 + c];
                *o = (self.prev[c] as f32 * (1.0 - t) + *o as f32 * t) as i16;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(v: i16) -> Pcm {
        [v; SAMPLES]
    }

    #[test]
    fn starts_after_one_frame_and_ignores_duplicates() {
        let mut p = Playout::new();
        let mut out = [0; SAMPLES];
        assert_eq!(p.pop(1, &mut out), Popped::Silence);
        assert!(p.push(10, &frame(100)));
        assert!(!p.push(10, &frame(100)), "duplicate (the repeat of a frame we have)");
        assert_eq!(p.pop(1, &mut out), Popped::Frame);
        assert_eq!(out[SAMPLES - 1], 100);
        assert!(!p.push(10, &frame(100)), "already played");
        assert!(!p.push(9, &frame(100)), "too late");
    }

    #[test]
    fn a_lost_frame_uses_its_repeat_else_conceals_then_goes_silent() {
        let mut p = Playout::new();
        let mut out = [0; SAMPLES];
        p.push(0, &frame(1000));
        p.push(1, &frame(1000));
        assert_eq!(p.pop(1, &mut out), Popped::Frame);
        // Frame 1 arrived (perhaps only as AUDIO_REPEAT): played normally.
        assert_eq!(p.pop(1, &mut out), Popped::Frame);
        // Frame 2 never arrives, frame 3 does.
        p.push(3, &frame(1000));
        assert_eq!(p.pop(1, &mut out), Popped::Concealed);
        assert!(out[0].abs() <= 1000 && out[SAMPLES - 1].abs() < 10, "6 dB down and fading out");
        assert_eq!(p.pop(1, &mut out), Popped::Frame);
        // Then nothing at all: one concealment, then silence and a restart.
        assert_eq!(p.pop(1, &mut out), Popped::Concealed);
        assert_eq!(p.pop(1, &mut out), Popped::Silence);
        p.push(20, &frame(50));
        assert_eq!(p.pop(1, &mut out), Popped::Frame);
    }

    #[test]
    fn skips_ahead_after_a_burst() {
        let mut p = Playout::new();
        let mut out = [0; SAMPLES];
        for i in 0..10 {
            p.push(i, &frame(i as i16));
        }
        assert_eq!(p.pop(2, &mut out), Popped::Frame);
        // Down to target + 2 buffered (then one played), so the delay didn't grow.
        assert_eq!(p.depth(), 3);
        assert_eq!(out[SAMPLES - 1], 6);
    }

    #[test]
    fn no_clicks_at_seams() {
        let mut p = Playout::new();
        let mut out = [0; SAMPLES];
        p.push(0, &frame(20000));
        p.pop(1, &mut out);
        assert!(out[0] < 1000, "fades in from silence");
        assert_eq!(out[SAMPLES - 1], 20000);
        // A skip to a very different frame crossfades rather than stepping.
        p.push(5, &frame(-20000));
        p.push(6, &frame(-20000));
        p.push(7, &frame(-20000));
        p.push(8, &frame(-20000));
        assert_eq!(p.pop(1, &mut out), Popped::Frame);
        let max_step = out.chunks(2).collect::<Vec<_>>().windows(2).map(|w| (w[1][0] as i32 - w[0][0] as i32).abs()).max().unwrap();
        assert!((20000 - out[0] as i32).abs() < 1500 && max_step < 1500, "max step {max_step}");
        // And into silence: a ramp, not a step.
        loop {
            if p.pop(1, &mut out) != Popped::Frame {
                break;
            }
        }
        assert!(out[0] < -18000 || out[0].abs() < 1500);
    }

    #[test]
    fn target_grows_under_jitter_and_shrinks_when_smooth() {
        let mut l = Lateness::new(5, range(1));
        assert_eq!(l.target(), 1);
        let mut t = 0.0;
        for i in 0..400u64 {
            // Every 10th packet arrives 18 ms late.
            let late = if i % 10 == 0 { 18.0 } else { 0.0 };
            t = i as f64 * 5.0;
            l.push(i, t + late, false);
        }
        assert_eq!(l.target(), 5, "p95 of 18 ms = 4 frames + 1");
        // Smooth delivery: one frame less per 2 s.
        for i in 400..4000u64 {
            t = i as f64 * 5.0;
            l.push(i, t, false);
        }
        assert_eq!(l.target(), 1);
        // Capped by the setting.
        let mut l = Lateness::new(5, range(0));
        for i in 0..100u64 {
            l.push(i, i as f64 * 5.0 + if i % 2 == 0 { 100.0 } else { 0.0 }, false);
        }
        assert_eq!(l.target(), 3);
        let _ = t;
    }

    /// Lost originals rescued by repeats sent 30 ms later (tx::REPEAT_DELAY): the buffer grows
    /// to hold them, even at "Lowest delay", so the next rescued frame is in time and played.
    #[test]
    fn repeats_30ms_late_are_played_not_dropped() {
        let repeat_ms = super::super::tx::REPEAT_DELAY.as_secs_f64() * 1000.0;
        for setting in [0, 1, 2] {
            let mut l = Lateness::new(5, range(setting));
            let mut p = Playout::new();
            let mut out = [0; SAMPLES];
            // Network events and 5 ms output ticks, in time order; every 50th original is lost
            // (a burst also eats it) and only its repeat arrives, repeat_ms later.
            let mut events: Vec<(f64, u64, bool)> = Vec::new();
            for i in 0..2000u64 {
                let t = i as f64 * 5.0;
                if i % 50 == 25 {
                    events.push((t + repeat_ms, i, true));
                } else {
                    events.push((t, i, false));
                }
            }
            events.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (mut played, mut dropped, mut target) = (0, 0, 1u32);
            let mut ev = events.into_iter().peekable();
            let mut tick = 0.0;
            while tick < 2000.0 * 5.0 + 200.0 {
                while let Some(&(at, i, rep)) = ev.peek() {
                    if at > tick {
                        break;
                    }
                    ev.next();
                    target = l.push(i, at, rep);
                    if !p.push(i, &frame(1000)) && i >= 500 {
                        dropped += 1;
                    }
                }
                if p.pop(target as usize, &mut out) == Popped::Frame {
                    played += 1;
                }
                tick += 5.0;
            }
            assert!(target as f64 * 5.0 > repeat_ms, "setting {setting}: target {target} frames covers the repeat delay");
            assert_eq!(dropped, 0, "setting {setting}: no rescued frame arrived too late after the first few");
            assert!(played >= 1950, "setting {setting}: played {played}");
        }
    }

    #[test]
    fn rescue_decays_on_a_clean_network() {
        let mut l = Lateness::new(5, range(0));
        for i in 0..100u64 {
            l.push(i, i as f64 * 5.0, false);
        }
        assert_eq!(l.push(100, 100.0 * 5.0 + 30.0, true), 7);
        for i in 101..20_000u64 {
            l.push(i, i as f64 * 5.0, false);
        }
        assert_eq!(l.target(), 1, "back to the lowest delay after the losses stop");
    }

    #[test]
    fn larger_packets_get_a_whole_packet_in_hand_and_are_not_skipped() {
        assert_eq!(range_for(0, 4), (4, 9));
        assert_eq!(range_for(1, 1), range(1));
        // 20 ms packets: four 5 ms frames arrive at once, every 20 ms.
        let mut l = Lateness::new(5, range_for(0, 4));
        let mut p = Playout::new();
        p.burst = 4;
        let mut out = [0; SAMPLES];
        let (mut played, mut target) = (0, 1);
        for tick in 0..800u64 {
            if tick % 4 == 0 {
                for k in 0..4 {
                    let i = tick + k;
                    target = l.push(i, tick as f64 * 5.0, false);
                    assert!(p.push(i, &frame(1000)));
                }
            }
            if p.pop(target as usize, &mut out) == Popped::Frame {
                played += 1;
            }
        }
        assert!(played >= 795, "played {played} of 800");
    }
}
