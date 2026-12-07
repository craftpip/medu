//! Audio played over the station (MĒDU FM's "over" items: an announcement, an ad, a jingle),
//! mixed on top of whatever the player plays, without touching it.
//!
//! The main stream keeps its own deck, ring buffer, tokens and events; nothing here sends an
//! event, so the queue, the reports to the server and what is shown as playing never hear of
//! it. Its own thread downloads and decodes the item into a ring buffer of its own, and hands
//! it to the sound card callback (`Voice`), which plays it from where the server's clock says
//! and turns the music down under it (`duck_at`). The callback counts the voice's place in
//! frames of its own output, so it keeps in step with the music the moment it is handed over.

use super::dsp::{EqSettings, Equalizer};
use super::{open_deck, open_source, Out, Source, Step, TrackReq};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The music is turned down over this long before the item starts (seconds).
pub const FADE_DOWN: f64 = 0.5;
/// And back up over this long after it ends (seconds).
pub const FADE_UP: f64 = 1.0;
/// Decoded ahead before the item is handed to the callback (seconds).
const PREFILL: f64 = 1.0;
/// The ring buffer holds this much (seconds).
const RING: f64 = 4.0;
/// A voice stopped (pause, leaving the station) fades out over this long (seconds).
const STOP_FADE: f32 = 0.12;
/// How quickly the music's level may move at most (full scale, seconds): only smooths a
/// sudden change (a voice stopped or replaced); the fades themselves are slower.
const DUCK_SMOOTH: f32 = 0.1;

/// What to play over the station.
#[derive(Clone, Debug)]
pub struct OverReq {
    pub source: Source,
    /// Where in the item the station's clock was (seconds; below 0, before it starts) at `when`.
    pub at: f64,
    pub when: Instant,
    /// How long it is on (seconds), and how far the music goes down under it (0 to 1).
    pub seconds: f64,
    pub duck: f32,
}

/// How loud the music is (times its level) `t` seconds into an item over it that lasts
/// `seconds`, ducking to `duck`: down over `FADE_DOWN` before it starts, held, and up again over
/// `FADE_UP` after it ends.
pub fn duck_at(t: f64, seconds: f64, duck: f32) -> f32 {
    let duck = duck.clamp(0.0, 1.0);
    let down = if t <= -FADE_DOWN {
        0.0
    } else if t < 0.0 {
        (t + FADE_DOWN) / FADE_DOWN
    } else if t <= seconds {
        1.0
    } else if t < seconds + FADE_UP {
        1.0 - (t - seconds) / FADE_UP
    } else {
        0.0
    };
    1.0 - (1.0 - duck) * down as f32
}

/// An item handed to the callback. Only the callback moves it along; the thread that feeds
/// it only fills the ring buffer, and takes it out again once it is done.
pub struct Voice {
    gen: u64,
    cons: rtrb::Consumer<f32>,
    rate: u32,
    /// The item's frame about to be heard (0: its start; below 0, before it).
    clock: i64,
    /// The frame the ring buffer's next sample belongs to.
    pcm: i64,
    /// Where the music is fully back up after it (frames).
    tail: i64,
    seconds: f64,
    duck: f32,
    fade: f32,
    stopping: bool,
    /// Over: the callback has finished with it (or can't play it).
    done: Arc<AtomicBool>,
}

impl Voice {
    /// The next frame at `rate`: how loud the music under it is to be, and the item's sound.
    #[inline]
    pub(super) fn next(&mut self, rate: u32, fade_step: f32) -> (f32, f32, f32) {
        if self.done.load(Ordering::Relaxed) {
            return (1.0, 0.0, 0.0);
        }
        if rate != self.rate {
            // The sound card changed under it: it would play at the wrong speed.
            self.done.store(true, Ordering::Relaxed);
            return (1.0, 0.0, 0.0);
        }
        if self.stopping {
            self.fade = (self.fade - fade_step).max(0.0);
            if self.fade <= 0.0 {
                self.done.store(true, Ordering::Relaxed);
                return (1.0, 0.0, 0.0);
            }
        }
        let clock = self.clock;
        self.clock += 1;
        if clock >= self.tail {
            self.done.store(true, Ordering::Relaxed);
            return (1.0, 0.0, 0.0);
        }
        let level = if self.stopping { 1.0 } else { duck_at(clock as f64 / self.rate as f64, self.seconds, self.duck) };
        // Its sound plays to the end of its file, but never on past the music's return.
        if clock < 0 {
            return (level, 0.0, 0.0);
        }
        // Behind (it came late, or the download stalled): skip ahead to keep to the clock.
        while self.pcm < clock && self.cons.slots() >= 2 {
            let _ = self.cons.pop();
            let _ = self.cons.pop();
            self.pcm += 1;
        }
        if self.pcm == clock && self.cons.slots() >= 2 {
            let l = self.cons.pop().unwrap_or(0.0);
            let r = self.cons.pop().unwrap_or(0.0);
            self.pcm += 1;
            return (level, l * self.fade, r * self.fade);
        }
        (level, 0.0, 0.0)
    }
}

/// The callback's side: the music's level under the voice, smoothed.
pub(super) struct Mixer {
    level: f32,
    step: f32,
    fade_step: f32,
    /// The level last asked for: kept while the voice can't be looked at for a moment.
    wanted: f32,
    /// Frames played while the voice couldn't be looked at: it is moved on by as many.
    missed: i64,
}

impl Mixer {
    pub(super) fn new(rate: u32) -> Self {
        let r = rate.max(1) as f32;
        Mixer { level: 1.0, step: 1.0 / (DUCK_SMOOTH * r), fade_step: 1.0 / (STOP_FADE * r), wanted: 1.0, missed: 0 }
    }

    /// Once a buffer of `frames`, after it: a voice that couldn't be looked at during it
    /// keeps its place on the clock all the same.
    pub(super) fn after(&mut self, voice: Option<&mut Option<Voice>>, frames: usize) {
        match voice {
            None => self.missed += frames as i64,
            Some(v) => {
                if let Some(v) = v.as_mut() {
                    v.clock += self.missed;
                }
                self.missed = 0;
            }
        }
    }

    /// One frame: the music's level, and the voice's sound (silent with no voice). `voice`:
    /// None while the voice couldn't be looked at (the level is held where it was).
    #[inline]
    pub(super) fn next(&mut self, voice: Option<&mut Option<Voice>>, rate: u32) -> (f32, f32, f32) {
        let (wanted, l, r) = match voice {
            Some(Some(v)) => v.next(rate, self.fade_step),
            Some(None) => (1.0, 0.0, 0.0),
            None => (self.wanted, 0.0, 0.0),
        };
        self.wanted = wanted;
        if self.level < wanted {
            self.level = (self.level + self.step).min(wanted);
        } else if self.level > wanted {
            self.level = (self.level - self.step).max(wanted);
        }
        (self.level, l, r)
    }
}

/// Whether a voice is being played (the sound card must stay up for it).
pub(super) fn sounding(out: &Out) -> bool {
    out.over.lock().map(|v| v.as_ref().is_some_and(|v| !v.done.load(Ordering::Relaxed))).unwrap_or(false)
}

/// Stop the voice being played, with a short fade.
pub(super) fn stop(out: &Out) {
    if let Ok(mut v) = out.over.lock() {
        if let Some(v) = v.as_mut() {
            v.stopping = true;
        }
    }
}

/// Fetch, decode and hand over `req`, then keep it fed, until it is done or `cancel` is set.
pub(super) fn spawn(req: OverReq, out: Arc<Out>, eq: Arc<Mutex<EqSettings>>, eq_gen: Arc<AtomicU64>, cancel: Arc<AtomicBool>, gen: u64) {
    let _ = std::thread::Builder::new().name("medu-over".into()).spawn(move || {
        if let Err(e) = feed(&req, &out, &eq, &eq_gen, &cancel, gen) {
            if !cancel.load(Ordering::SeqCst) {
                eprintln!("MĒDU FM: what the studio played over the station can't be played: {e}");
            }
        }
        // Take it out again once the callback is done with it (a stopped one fades first).
        let t = Instant::now();
        loop {
            let mine = {
                let Ok(mut slot) = out.over.lock() else { return };
                match slot.as_ref() {
                    Some(v) if v.gen == gen => {
                        if v.done.load(Ordering::Relaxed) || t.elapsed() > Duration::from_millis(500) {
                            slot.take()
                        } else {
                            None
                        }
                    }
                    // Replaced by another, or never handed over.
                    _ => return,
                }
            };
            if mine.is_some() {
                // Dropped here, not in the callback.
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    });
}

fn feed(req: &OverReq, out: &Arc<Out>, eq: &Arc<Mutex<EqSettings>>, eq_gen: &Arc<AtomicU64>, cancel: &Arc<AtomicBool>, gen: u64) -> anyhow::Result<()> {
    let rate = out.rate.load(Ordering::Acquire);
    if rate == 0 {
        anyhow::bail!("no sound card open");
    }
    let place = |req: &OverReq| req.at + req.when.elapsed().as_secs_f64();
    if place(req) >= req.seconds {
        return Ok(());
    }
    let opened = open_source(&req.source, cancel)?;
    let mut deck = open_deck(&TrackReq { token: 0, source: req.source.clone(), gain: 1.0, duration: req.seconds, crossfade: None }, opened, rate)?;
    // Joined while it is on: from where it has got to (the callback skips the little that
    // passes while this is fetched).
    let from = place(req);
    let mut pcm = 0i64;
    if from > 0.5 {
        if from >= req.seconds {
            return Ok(());
        }
        deck.seek(from, rate).map_err(|e| anyhow::anyhow!("{e}"))?;
        pcm = (from * rate as f64) as i64;
    }
    let mut equalizer = Equalizer::default();
    let mut eq_seen = eq_gen.load(Ordering::Acquire);
    equalizer.configure(&eq.lock().unwrap(), rate);
    let (mut prod, cons) = rtrb::RingBuffer::<f32>::new((RING * rate as f64) as usize * 2);
    // Nothing more will come into the ring buffer.
    let mut ended = false;
    let done = Arc::new(AtomicBool::new(false));
    let mut pending: Vec<f32> = Vec::with_capacity(16384);
    let mut off = 0usize;
    let mut eof = false;
    let mut handed = false;
    let mut cons = Some(cons);
    let prefill = (PREFILL * rate as f64) as usize * 2;
    loop {
        if cancel.load(Ordering::SeqCst) || done.load(Ordering::Relaxed) {
            return Ok(());
        }
        let g = eq_gen.load(Ordering::Acquire);
        if g != eq_seen {
            eq_seen = g;
            equalizer.configure(&eq.lock().unwrap(), rate);
        }
        // Into the ring buffer, as far as it has room.
        if off < pending.len() {
            let n = (prod.slots() & !1).min(pending.len() - off);
            for s in &pending[off..off + n] {
                let _ = prod.push(*s);
            }
            off += n;
            if off >= pending.len() {
                pending.clear();
                off = 0;
            }
        }
        ended |= eof && pending.is_empty();
        let finished = ended;
        if !handed && (finished || prod.buffer().capacity() - prod.slots() >= prefill) {
            if cancel.load(Ordering::SeqCst) {
                return Ok(());
            }
            // Handed over: the callback counts from where the clock has got to now.
            let clock = (place(req) * rate as f64).round() as i64;
            let voice = Voice {
                gen,
                cons: cons.take().expect("handed over once"),
                rate,
                clock,
                pcm,
                tail: ((req.seconds + FADE_UP) * rate as f64) as i64,
                seconds: req.seconds,
                duck: req.duck,
                fade: 1.0,
                stopping: false,
                done: done.clone(),
            };
            let old = out.over.lock().map_err(|_| anyhow::anyhow!("the mixer is gone"))?.replace(voice);
            // Another item that was still on (dropped here, not in the callback).
            drop(old);
            handed = true;
        }
        if finished {
            std::thread::sleep(Duration::from_millis(50));
        } else if !pending.is_empty() {
            // The ring buffer is full: it drains in real time.
            std::thread::sleep(Duration::from_millis(20));
        } else {
            match deck.step(&mut pending, &mut equalizer, cancel) {
                Step::More | Step::Interrupted => {}
                Step::Eof => {
                    deck.finish(&mut pending, &mut equalizer);
                    eof = true;
                }
                Step::Failed(e) => {
                    if !handed {
                        anyhow::bail!(e);
                    }
                    eprintln!("MĒDU FM: what the studio played over the station broke off: {e}");
                    eof = true;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn voice(rate: u32, clock: i64, seconds: f64, samples: &[f32]) -> Voice {
        let (mut prod, cons) = rtrb::RingBuffer::new(samples.len().max(2));
        for s in samples {
            prod.push(*s).unwrap();
        }
        Voice {
            gen: 1,
            cons,
            rate,
            clock,
            pcm: 0,
            tail: ((seconds + FADE_UP) * rate as f64) as i64,
            seconds,
            duck: 0.25,
            fade: 1.0,
            stopping: false,
            done: Arc::new(AtomicBool::new(false)),
        }
    }

    #[test]
    fn the_music_goes_down_before_the_item_and_comes_back_after_it() {
        // Not yet: untouched.
        assert_eq!(duck_at(-3.0, 10.0, 0.2), 1.0);
        assert_eq!(duck_at(-FADE_DOWN, 10.0, 0.2), 1.0);
        // Half way down, half a fade before it starts.
        assert!((duck_at(-0.25, 10.0, 0.2) - 0.6).abs() < 1e-6);
        // Held all through it.
        assert!((duck_at(0.0, 10.0, 0.2) - 0.2).abs() < 1e-6);
        assert!((duck_at(10.0, 10.0, 0.2) - 0.2).abs() < 1e-6);
        // Back up over a second after it ends.
        assert!((duck_at(10.5, 10.0, 0.2) - 0.6).abs() < 1e-6);
        assert_eq!(duck_at(11.0, 10.0, 0.2), 1.0);
        assert_eq!(duck_at(60.0, 10.0, 0.2), 1.0);
        // 1: no change at all; 0: silent under it.
        assert_eq!(duck_at(5.0, 10.0, 1.0), 1.0);
        assert_eq!(duck_at(5.0, 10.0, 0.0), 0.0);
        assert_eq!(duck_at(-0.25, 10.0, 0.0), 0.5);
    }

    #[test]
    fn a_voice_plays_from_its_clock_and_skips_what_it_came_too_late_for() {
        // 1 kHz: two frames before its start, then frames 0, 1, 2… in the ring.
        let samples: Vec<f32> = (0..20).flat_map(|i| [i as f32, -(i as f32)]).collect();
        let mut v = voice(1000, -2, 0.02, &samples);
        assert_eq!(v.next(1000, 0.1).1, 0.0);
        assert_eq!(v.next(1000, 0.1).1, 0.0);
        assert_eq!(v.next(1000, 0.1), (0.25, 0.0, -0.0));
        assert_eq!(v.next(1000, 0.1).1, 1.0);
        // Handed over 5 frames into it: frames 0 to 4 are skipped.
        let mut late = voice(1000, 5, 0.02, &samples);
        assert_eq!(late.next(1000, 0.1).1, 5.0);
        assert_eq!(late.next(1000, 0.1).1, 6.0);
    }

    #[test]
    fn a_voice_ends_after_the_music_is_back_up_and_a_stopped_one_fades_out() {
        let mut v = voice(100, 0, 0.1, &[0.5; 40]);
        let mut frames = 0;
        while !v.done.load(Ordering::Relaxed) {
            v.next(100, 0.5);
            frames += 1;
            assert!(frames < 1000);
        }
        // 0.1 s on, 1 s coming back up: 110 frames at 100 Hz, then done.
        assert_eq!(frames, 111);
        let mut s = voice(100, 0, 10.0, &[0.5; 40]);
        s.stopping = true;
        let (level, l, _) = s.next(100, 0.5);
        assert_eq!((level, l), (1.0, 0.25));
        s.next(100, 0.5);
        assert!(s.done.load(Ordering::Relaxed));
        // Played on a sound card of another rate: not played at all.
        let mut w = voice(100, 0, 10.0, &[0.5; 4]);
        assert_eq!(w.next(48_000, 0.5), (1.0, 0.0, 0.0));
        assert!(w.done.load(Ordering::Relaxed));
    }

    #[test]
    fn the_mixer_smooths_a_voice_taken_away_and_holds_its_level_when_it_cant_look() {
        let mut m = Mixer::new(100);
        let mut slot = Some(voice(100, 0, 10.0, &[0.0; 40]));
        // Smoothed down to the duck level (0.1 s full scale at 100 Hz: 0.1 a frame).
        let mut level = 1.0;
        for _ in 0..20 {
            level = m.next(Some(&mut slot), 100).0;
        }
        assert!((level - 0.25).abs() < 1e-6);
        // The voice couldn't be looked at: held.
        assert!((m.next(None, 100).0 - 0.25).abs() < 1e-6);
        // Gone: back up, smoothly.
        let mut none: Option<Voice> = None;
        let up = m.next(Some(&mut none), 100).0;
        assert!((up - 0.35).abs() < 1e-6);
        for _ in 0..10 {
            m.next(Some(&mut none), 100);
        }
        assert_eq!(m.next(Some(&mut none), 100).0, 1.0);
    }
}
