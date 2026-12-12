//! A look at what is playing, for pictures that move with the music (the show's Orbits).
//!
//! The sound card callback writes the music it plays into a fixed ring of atomics: no lock,
//! no allocation, nothing it could wait on, and nothing at all while no one is looking. The
//! reader copies samples out whenever it likes; a sample overwritten while it reads only makes
//! one picture a little off.
//!
//! The callback writes each sample well before it is heard (the device's buffer, and any
//! latency after it: Bluetooth adds a lot). So each buffer is stamped with when its first
//! sample will be heard, and the reader takes the samples being heard at the moment its
//! picture shows, not the newest ones.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Mono samples kept: the device's buffer and output latency (up to ~half a second at 48 kHz),
/// plus one spectrum's worth.
pub const LEN: usize = 1 << 15;

pub struct Tap {
    ring: Box<[AtomicU32]>,
    /// Samples written since start; the next one goes at `written % LEN`.
    written: AtomicUsize,
    /// Someone is looking: the callback writes only then.
    on: AtomicBool,
    /// When a sample is heard: sample `stamp_at` at `stamp_ns` after `base`. Written by the
    /// callback under `seq` (odd while it writes), so a reader never takes half of one.
    seq: AtomicU32,
    stamp_at: AtomicUsize,
    stamp_ns: AtomicU64,
    /// The engine's count of music frames taken (`Out::consumed`) at sample `stamp_at`.
    stamp_frame: AtomicU64,
    base: Instant,
    /// Output latency the device reports beyond what the callback is told (macOS), ns.
    extra_ns: AtomicU64,
}

impl Default for Tap {
    fn default() -> Self {
        Tap {
            ring: (0..LEN).map(|_| AtomicU32::new(0)).collect(),
            written: AtomicUsize::new(0),
            on: AtomicBool::new(false),
            seq: AtomicU32::new(0),
            stamp_at: AtomicUsize::new(0),
            stamp_ns: AtomicU64::new(0),
            stamp_frame: AtomicU64::new(0),
            base: Instant::now(),
            extra_ns: AtomicU64::new(0),
        }
    }
}

/// How long after its callback a buffer's first frame is heard. `told` is the backend's own
/// estimate; PipeWire's ALSA plugin reports none (0), while its buffer, kept full by each
/// callback, holds `device_buffer` frames (measured: 208 ms queued after a write with the
/// 200 ms asked for), so what is ahead of this buffer is the rest of it.
pub fn callback_lead(told: Duration, device_buffer: u32, frames: u32, rate: u32) -> Duration {
    if rate == 0 {
        return told;
    }
    let queued = Duration::from_secs_f64(device_buffer.saturating_sub(frames) as f64 / rate as f64);
    told.max(queued)
}

/// Which sample is heard `when_ns` (ns after the base), given that sample `stamp_at` is heard
/// at `stamp_ns`, at `rate` samples a second. Before the stamp it counts back.
pub fn heard_index(stamp_at: usize, stamp_ns: u64, when_ns: u64, rate: u32) -> usize {
    let dt = when_ns as i128 - stamp_ns as i128;
    let samples = dt * rate as i128 / 1_000_000_000;
    (stamp_at as i128 + samples).max(0) as usize
}

/// The music frame heard `when_ns`, given that frame `frame` is heard at `stamp_ns`. Ahead of
/// the stamp it counts on for at most a fifth of a second (paused, the frames stop coming).
pub fn heard_frame(frame: u64, stamp_ns: u64, when_ns: u64, rate: u32) -> f64 {
    let dt = (when_ns as f64 - stamp_ns as f64) / 1e9;
    (frame as f64 + dt.min(0.2) * rate as f64).max(0.0)
}

/// The `n` samples to read for a picture that shows sample `heard`: centred on it, but never
/// past what is written (`written`) or further back than the ring keeps. Returns the end
/// (exclusive) of the window.
pub fn window_end(heard: usize, n: usize, written: usize) -> usize {
    let end = heard.saturating_add(n / 2).min(written);
    end.max(written.saturating_sub(LEN - n)).max(n.min(written))
}

impl Tap {
    /// Start or stop writing (the reader's side).
    pub fn set_on(&self, on: bool) {
        self.on.store(on, Ordering::Relaxed);
    }

    pub fn on(&self) -> bool {
        self.on.load(Ordering::Relaxed)
    }

    /// Where the callback starts writing this buffer.
    pub fn start(&self) -> usize {
        self.written.load(Ordering::Relaxed)
    }

    /// The callback: sample `at`, the music's frame `frame`, will be heard at `heard`.
    pub fn stamp(&self, at: usize, heard: Instant, frame: u64) {
        let ns = heard.saturating_duration_since(self.base).as_nanos() as u64;
        self.seq.fetch_add(1, Ordering::AcqRel);
        self.stamp_at.store(at, Ordering::Relaxed);
        self.stamp_ns.store(ns, Ordering::Relaxed);
        self.stamp_frame.store(frame, Ordering::Relaxed);
        self.seq.fetch_add(1, Ordering::Release);
    }

    /// Latency after the callback's own estimate (the reader keeps it up to date).
    pub fn set_extra_latency(&self, extra: Duration) {
        self.extra_ns.store(extra.as_nanos() as u64, Ordering::Relaxed);
    }

    /// One sample, at `at` (the callback's own count, from `start`).
    #[inline]
    pub fn put(&self, at: usize, sample: f32) {
        self.ring[at % LEN].store(sample.to_bits(), Ordering::Relaxed);
    }

    /// The buffer is written, up to (not including) `end`.
    pub fn done(&self, end: usize) {
        self.written.store(end, Ordering::Release);
    }

    /// The stamp, if the callback isn't writing it right now.
    fn stamp_now(&self) -> Option<(usize, u64)> {
        self.stamp_all().map(|(at, ns, _)| (at, ns))
    }

    fn stamp_all(&self) -> Option<(usize, u64, u64)> {
        for _ in 0..4 {
            let a = self.seq.load(Ordering::Acquire);
            if a % 2 == 1 {
                std::hint::spin_loop();
                continue;
            }
            let (at, ns, frame) = (self.stamp_at.load(Ordering::Relaxed), self.stamp_ns.load(Ordering::Relaxed), self.stamp_frame.load(Ordering::Relaxed));
            if self.seq.load(Ordering::Acquire) == a {
                return Some((at, ns, frame));
            }
        }
        None
    }

    /// The music's frame (as `Out::consumed` counts) heard at `when`, at `rate`: counted back
    /// from the newest stamp, as frames go out one for one while music plays. None before any.
    pub fn heard_frame(&self, when: Instant, rate: u32) -> Option<f64> {
        let (at, ns, frame) = self.stamp_all()?;
        if rate == 0 || (at == 0 && ns == 0) {
            return None;
        }
        let when_ns = when.saturating_duration_since(self.base).as_nanos() as u64;
        let when_ns = when_ns.saturating_sub(self.extra_ns.load(Ordering::Relaxed));
        Some(heard_frame(frame, ns, when_ns, rate))
    }

    /// Copy the `out.len()` samples (at most `LEN`) around the one heard at `when`, oldest
    /// first; with no stamp yet, the newest. Returns how many samples have been written in
    /// all, so the reader can tell whether any are new.
    pub fn read_heard(&self, out: &mut [f32], when: Instant, rate: u32) -> usize {
        let written = self.written.load(Ordering::Acquire);
        let n = out.len().min(LEN);
        let end = match self.stamp_now() {
            Some((at, ns)) if rate > 0 && (at != 0 || ns != 0) => {
                let when_ns = when.saturating_duration_since(self.base).as_nanos() as u64;
                let when_ns = when_ns.saturating_sub(self.extra_ns.load(Ordering::Relaxed));
                window_end(heard_index(at, ns, when_ns, rate), n, written)
            }
            _ => written,
        };
        let first = end.wrapping_sub(n);
        for (i, o) in out.iter_mut().take(n).enumerate() {
            *o = f32::from_bits(self.ring[first.wrapping_add(i) % LEN].load(Ordering::Relaxed));
        }
        written
    }

    /// How far ahead of the sound the newest sample is, now (for the log and tests).
    pub fn lead(&self, rate: u32) -> Option<Duration> {
        let (at, ns) = self.stamp_now()?;
        let written = self.written.load(Ordering::Acquire);
        let heard_newest = ns as i128 + (written as i128 - at as i128) * 1_000_000_000 / rate.max(1) as i128
            + self.extra_ns.load(Ordering::Relaxed) as i128;
        let now = Instant::now().saturating_duration_since(self.base).as_nanos() as i128;
        Some(Duration::from_nanos((heard_newest - now).max(0) as u64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_music_heard_is_counted_back_from_the_stamp() {
        // Frame 48 000 is heard at 2 s: at 1.5 s, frame 24 000 is.
        assert_eq!(heard_frame(48_000, 2_000_000_000, 1_500_000_000, 48_000), 24_000.0);
        assert_eq!(heard_frame(48_000, 2_000_000_000, 2_100_000_000, 48_000), 52_800.0);
        // Long after the last stamp (paused): no further than a fifth of a second on.
        assert_eq!(heard_frame(48_000, 2_000_000_000, 9_000_000_000, 48_000), 57_600.0);
        assert_eq!(heard_frame(10, 2_000_000_000, 0, 48_000), 0.0);
        let tap = Tap::default();
        let t0 = Instant::now();
        assert_eq!(tap.heard_frame(t0, 48_000), None);
        tap.stamp(100, t0 + Duration::from_secs(1), 1000);
        let f = tap.heard_frame(t0 + Duration::from_millis(500), 48_000).unwrap();
        assert!((f - (1000.0 - 24_000.0f64).max(0.0)).abs() < 1.0 && f == 0.0);
        let f = tap.heard_frame(t0 + Duration::from_millis(1100), 48_000).unwrap();
        assert!((f - 5800.0).abs() < 2.0, "{f}");
    }

    #[test]
    fn a_full_device_buffer_is_ahead_of_each_callback() {
        // PipeWire's ALSA plugin: told nothing, 200 ms buffer, a 60 ms callback.
        let lead = callback_lead(Duration::ZERO, 8820, 2646, 44_100);
        assert!((lead.as_secs_f64() - 0.14).abs() < 0.001, "{lead:?}");
        // CoreAudio: told one buffer, which is all the device buffer there is.
        assert_eq!(callback_lead(Duration::from_millis(11), 512, 512, 48_000), Duration::from_millis(11));
        // The backend's default buffer (size unknown): what it says.
        assert_eq!(callback_lead(Duration::from_millis(5), 0, 512, 48_000), Duration::from_millis(5));
        assert_eq!(callback_lead(Duration::from_millis(5), 4800, 512, 0), Duration::from_millis(5));
    }

    #[test]
    fn the_heard_sample_follows_the_clock() {
        // Sample 1000 is heard at 2 s; at 48 kHz, a quarter second later it is sample 13 000.
        assert_eq!(heard_index(1000, 2_000_000_000, 2_250_000_000, 48_000), 13_000);
        // Before the stamp it counts back, but never below 0.
        assert_eq!(heard_index(1000, 2_000_000_000, 1_990_000_000, 48_000), 520);
        assert_eq!(heard_index(10, 2_000_000_000, 0, 48_000), 0);
    }

    #[test]
    fn the_window_is_centred_on_what_is_heard_within_what_is_kept() {
        // Heard well behind the newest sample: centred on it.
        assert_eq!(window_end(10_000, 2048, 20_000), 11_024);
        // Heard "after" the newest (a stale stamp): the newest there is.
        assert_eq!(window_end(30_000, 2048, 20_000), 20_000);
        // Far behind: no further back than the ring keeps.
        assert_eq!(window_end(0, 2048, 100_000), 100_000 - (LEN - 2048));
        // At the very start: the first full window.
        assert_eq!(window_end(0, 2048, 5000), 2048);
        assert_eq!(window_end(0, 2048, 100), 100);
    }

    #[test]
    fn reads_what_is_heard_not_the_newest() {
        let t = Tap::default();
        let rate = 48_000;
        // 0.3 s of samples, each its own index; the first is heard 0.2 s from now.
        let at = t.start();
        for i in 0..14_400usize {
            t.put(at + i, i as f32);
        }
        let now = Instant::now();
        t.stamp(at, now + Duration::from_millis(200), 0);
        t.done(at + 14_400);
        let lead = t.lead(rate).unwrap().as_secs_f64();
        assert!((lead - 0.5).abs() < 0.05, "newest is heard 0.5 s on: {lead}");
        let mut out = vec![0.0f32; 2048];
        // Half a second on, the last of them is heard: the window ends there.
        t.read_heard(&mut out, now + Duration::from_millis(500), rate);
        assert_eq!(*out.last().unwrap(), 14_399.0);
        // 0.25 s on, sample 2400 is heard: the window is centred on it.
        t.read_heard(&mut out, now + Duration::from_millis(250), rate);
        assert!((out[1024] - 2400.0).abs() <= 2.0, "{}", out[1024]);
        // Device latency the callback isn't told about moves it back.
        t.set_extra_latency(Duration::from_millis(50));
        t.read_heard(&mut out, now + Duration::from_millis(300), rate);
        assert!((out[1024] - 2400.0).abs() <= 2.0, "{}", out[1024]);
    }

    #[test]
    fn reads_the_newest_samples_in_order_across_the_wrap() {
        let t = Tap::default();
        let mut at = t.start();
        for i in 0..(LEN + 10) {
            t.put(at, i as f32);
            at += 1;
        }
        t.done(at);
        let mut out = [0.0f32; 4];
        assert_eq!(t.read_heard(&mut out, Instant::now(), 48_000), LEN + 10);
        let last = (LEN + 9) as f32;
        assert_eq!(out, [last - 3.0, last - 2.0, last - 1.0, last]);
    }
}

#[cfg(test)]
mod lead {
    /// What the backend tells the callback on this computer's default output, opened as the
    /// engine opens it (a 200 ms device buffer). Plays silence for a second. (PipeWire's ALSA
    /// plugin tells 0; `callback_lead` makes up for that.)
    /// `cargo test --release tap_lead -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn tap_lead() {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
        use std::sync::{Arc, Mutex};
        let host = cpal::default_host();
        let device = host.default_output_device().expect("no output device");
        let supported = device.default_output_config().unwrap();
        let rate = supported.sample_rate().0;
        let mut config: cpal::StreamConfig = supported.config();
        if let Some(frames) = super::super::output_buffer_frames(rate, supported.buffer_size()) {
            config.buffer_size = cpal::BufferSize::Fixed(frames);
        }
        let ch = config.channels as usize;
        let seen = Arc::new(Mutex::new(Vec::<(f64, usize)>::new()));
        let s = seen.clone();
        let stream = device
            .build_output_stream(
                &config,
                move |d: &mut [f32], info: &cpal::OutputCallbackInfo| {
                    d.fill(0.0);
                    let t = info.timestamp();
                    let lead = t.playback.duration_since(&t.callback).map(|d| d.as_secs_f64()).unwrap_or(-1.0);
                    if let Ok(mut v) = s.try_lock() {
                        v.push((lead, d.len() / ch));
                    }
                },
                |e| eprintln!("{e}"),
                None,
            )
            .unwrap();
        stream.play().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1200));
        drop(stream);
        let v = seen.lock().unwrap();
        let n = v.len().max(1);
        let lead = v.iter().map(|x| x.0).sum::<f64>() / n as f64;
        let frames = v.iter().map(|x| x.1).sum::<usize>() / n;
        println!(
            "rate {rate}, {} callbacks, {frames} frames each ({:.1} ms); callback→playback {:.1} ms; newest tapped sample heard {:.1} ms after it is written",
            v.len(),
            frames as f64 * 1000.0 / rate as f64,
            lead * 1000.0,
            (lead + frames as f64 / rate as f64) * 1000.0
        );
    }
}
