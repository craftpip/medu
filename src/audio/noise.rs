//! FM static for the tuner: the hiss between stations, made inside the sound card callback.
//!
//! Everything the callback touches here is plain arithmetic on its own state: no allocation,
//! no lock, no system call. The UI thread sets two targets through atomics (`Levels`): how
//! loud the static is and how far the music is turned up. The callback moves towards them a
//! little each sample, so a change never clicks.

use std::sync::atomic::{AtomicU32, Ordering};

/// The static's RMS at full level, relative to full scale: about -32 dBFS, whatever the
/// volume is set to. Music mastered for streaming sits near -14 to -18 dBFS at full volume,
/// so the hiss is plainly heard but never loud.
pub const STATIC_RMS: f32 = 0.025;
/// How long a level takes to go all the way from 0 to 1 (seconds).
pub const RAMP_SECS: f32 = 0.2;
/// Below this the hiss is rumble an FM set never passed on (Hz).
const LOW_CUT: f32 = 600.0;
/// Above this it rolls off, as after a receiver's de-emphasis: a rush, not a sizzle (Hz).
const HIGH_CUT: f32 = 7000.0;
/// Crackles a second, on average.
const POPS_PER_SEC: f32 = 5.0;
/// How long a crackle rings (seconds).
const POP_SECS: f32 = 0.0004;

/// What the UI thread asks of the callback, and what the callback is doing about it.
pub struct Levels {
    hiss: AtomicU32,
    music: AtomicU32,
    hiss_now: AtomicU32,
    music_now: AtomicU32,
    /// Where the needle is on the band (0 to 1): the static sounds different all the way along.
    place: AtomicU32,
    /// How far the needle has moved since the callback last looked (thousandths of the band).
    stir: AtomicU32,
}

impl Default for Levels {
    fn default() -> Self {
        let (off, full) = (0f32.to_bits(), 1f32.to_bits());
        Levels { hiss: AtomicU32::new(off), music: AtomicU32::new(full), hiss_now: AtomicU32::new(off), music_now: AtomicU32::new(full), place: AtomicU32::new(0.5f32.to_bits()), stir: AtomicU32::new(0) }
    }
}

impl Levels {
    /// Ask for static at `level` (0 to 1); returns the level asked for before.
    pub fn set_hiss(&self, level: f32) -> f32 {
        f32::from_bits(self.hiss.swap(level.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed))
    }
    pub fn set_music(&self, level: f32) {
        self.music.store(level.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }
    /// The needle moved to `place` (0 to 1 along the band).
    pub fn set_place(&self, place: f32) {
        let place = place.clamp(0.0, 1.0);
        let was = f32::from_bits(self.place.swap(place.to_bits(), Ordering::Relaxed));
        self.stir.fetch_add(((place - was).abs() * 1000.0) as u32, Ordering::Relaxed);
    }
    /// For the callback: where the needle is, and how far it has moved since last asked.
    pub fn needle(&self) -> (f32, f32) {
        (f32::from_bits(self.place.load(Ordering::Relaxed)), self.stir.swap(0, Ordering::Relaxed) as f32 / 1000.0)
    }
    pub fn hiss(&self) -> f32 {
        f32::from_bits(self.hiss.load(Ordering::Relaxed))
    }
    pub fn music(&self) -> f32 {
        f32::from_bits(self.music.load(Ordering::Relaxed))
    }
    /// The callback reports the levels it has reached, once per buffer.
    pub fn report(&self, hiss: f32, music: f32) {
        self.hiss_now.store(hiss.to_bits(), Ordering::Relaxed);
        self.music_now.store(music.to_bits(), Ordering::Relaxed);
    }
    /// The static and music levels the callback last applied.
    pub fn now(&self) -> (f32, f32) {
        (f32::from_bits(self.hiss_now.load(Ordering::Relaxed)), f32::from_bits(self.music_now.load(Ordering::Relaxed)))
    }
}

/// A level that moves to its target by a fixed step per sample.
pub struct Ramp {
    now: f32,
    step: f32,
}

impl Ramp {
    pub fn new(now: f32, rate: u32) -> Self {
        Ramp { now, step: 1.0 / (RAMP_SECS * rate.max(1) as f32) }
    }

    #[inline]
    pub fn next(&mut self, target: f32) -> f32 {
        if self.now < target {
            self.now = (self.now + self.step).min(target);
        } else if self.now > target {
            self.now = (self.now - self.step).max(target);
        }
        self.now
    }

    pub fn now(&self) -> f32 {
        self.now
    }
}

/// The static itself: white noise from a xorshift generator, band-limited to an FM hiss by a
/// one-pole high-pass and low-pass per channel, with a faint crackle now and then.
pub struct Static {
    level: Ramp,
    rng: u32,
    high: f32,
    low: f32,
    gain: f32,
    /// Per channel: the last input and output of the high-pass, and the low-pass's output.
    x1: [f32; 2],
    h1: [f32; 2],
    y1: [f32; 2],
    pop: f32,
    pop_decay: f32,
    /// A crackle starts when a random number falls under this.
    pop_odds: u32,
    /// The needle's doing: the low-pass the hiss is heading for (it wanders along the band),
    /// and the stir a moving needle makes (more crackle, a swell), which dies away.
    rate: f32,
    low_to: f32,
    stir: f32,
    stir_decay: f32,
}

impl Static {
    pub fn new(rate: u32) -> Self {
        let r = rate.max(1) as f32;
        let dt = 1.0 / r;
        let rc = 1.0 / (2.0 * std::f32::consts::PI * LOW_CUT);
        let mut s = Static {
            level: Ramp::new(0.0, rate),
            rng: 0x9E37_79B9,
            high: rc / (rc + dt),
            low: 1.0 - (-2.0 * std::f32::consts::PI * HIGH_CUT.min(r * 0.45) / r).exp(),
            gain: 1.0,
            x1: [0.0; 2],
            h1: [0.0; 2],
            y1: [0.0; 2],
            pop: 0.0,
            pop_decay: (-1.0 / (POP_SECS * r)).exp(),
            pop_odds: (POPS_PER_SEC / r * u32::MAX as f32) as u32,
            rate: r,
            low_to: 0.0,
            stir: 0.0,
            stir_decay: (-1.0 / (0.25 * r)).exp(),
        };
        s.low_to = s.low;
        // The filters pass a different share of the noise at each sample rate: measure what
        // comes out (here, not in the callback) and scale it to the level we promise.
        let n = 32_768;
        let mut sum = 0.0f64;
        for _ in 0..n {
            let (l, r) = s.raw();
            sum += (l * l + r * r) as f64;
        }
        s.gain = STATIC_RMS / ((sum / (2 * n) as f64).sqrt() as f32).max(1e-6);
        s
    }

    #[inline]
    fn rand(&mut self) -> u32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        x
    }

    #[inline]
    fn shape(&mut self, ch: usize, x: f32) -> f32 {
        let h = self.high * (self.h1[ch] + x - self.x1[ch]);
        self.x1[ch] = x;
        self.h1[ch] = h;
        self.y1[ch] += self.low * (h - self.y1[ch]);
        self.y1[ch]
    }

    /// One stereo frame at full level, before `gain`.
    #[inline]
    fn raw(&mut self) -> (f32, f32) {
        const UNIT: f32 = 1.0 / 2_147_483_648.0;
        let trigger = self.rand();
        // Sweeping the dial crackles: up to twenty times as often while the needle moves.
        if trigger < self.pop_odds.saturating_mul(1 + (self.stir * 19.0) as u32) {
            // Either way up, two to four times the noise's peak: a tick, not a bang.
            let size = 2.0 + (trigger & 0xff) as f32 / 128.0;
            self.pop = if trigger & 0x100 == 0 { size } else { -size };
        }
        self.pop *= self.pop_decay;
        self.stir *= self.stir_decay;
        self.low += (self.low_to - self.low) * 0.002;
        let l = self.rand() as i32 as f32 * UNIT + self.pop;
        let r = self.rand() as i32 as f32 * UNIT + self.pop;
        (self.shape(0, l), self.shape(1, r))
    }

    /// Nothing to add to the output: the callback skips the generator altogether.
    #[inline]
    pub fn silent(&self, target: f32) -> bool {
        target <= 0.0 && self.level.now <= 0.0
    }

    /// Once a buffer: where the needle is on the band (0 to 1) and how far it has just moved.
    /// The hiss is duller in some places and sharper in others, as the band is, and a
    /// moving needle stirs it up.
    pub fn tune(&mut self, place: f32, moved: f32) {
        // A slow wander with a quicker ripple on it: no two places sound quite alike.
        let t = 0.5 + 0.32 * (place * 23.0).sin() + 0.18 * (place * 71.0).sin();
        let cut = (1800.0 + 7200.0 * t.clamp(0.0, 1.0)).min(self.rate * 0.45);
        self.low_to = 1.0 - (-2.0 * std::f32::consts::PI * cut / self.rate).exp();
        self.stir = (self.stir + moved * 12.0).min(1.0);
    }

    /// The next stereo frame, with the level one step nearer `target`.
    #[inline]
    pub fn next(&mut self, target: f32) -> (f32, f32) {
        // A stirred needle swells the hiss by up to a third.
        let g = self.gain * self.level.next(target) * (1.0 + 0.35 * self.stir);
        let (l, r) = self.raw();
        (l * g, r * g)
    }

    pub fn level(&self) -> f32 {
        self.level.now
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(s: &mut Static, target: f32, frames: usize) -> Vec<f32> {
        let mut out = Vec::with_capacity(frames * 2);
        for _ in 0..frames {
            let (l, r) = s.next(target);
            out.push(l);
            out.push(r);
        }
        out
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|s| (*s as f64).powi(2)).sum::<f64>() / x.len() as f64).sqrt() as f32
    }

    /// Mean power of the left channel between two frequencies (a plain DFT over the band).
    fn band(x: &[f32], rate: f32, from: f32, to: f32) -> f64 {
        let left: Vec<f32> = x.chunks_exact(2).map(|f| f[0]).collect();
        let n = 4096;
        let (lo, hi) = ((from * n as f32 / rate).ceil() as usize, (to * n as f32 / rate).floor() as usize);
        let mut power = 0.0;
        let mut count = 0;
        for block in left.chunks_exact(n).take(8) {
            for k in (lo..=hi).step_by(((hi - lo) / 24).max(1)) {
                let w = 2.0 * std::f64::consts::PI * k as f64 / n as f64;
                let (mut re, mut im) = (0.0, 0.0);
                for (i, s) in block.iter().enumerate() {
                    // A Hann window, so the loud middle doesn't leak into the quiet ends.
                    let s = *s as f64 * (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos());
                    re += s * (w * i as f64).cos();
                    im -= s * (w * i as f64).sin();
                }
                power += re * re + im * im;
                count += 1;
            }
        }
        power / count as f64
    }

    #[test]
    fn static_is_as_loud_as_promised_at_any_sample_rate() {
        for rate in [44_100, 48_000, 96_000] {
            let mut s = Static::new(rate);
            run(&mut s, 1.0, rate as usize / 10);
            let x = run(&mut s, 1.0, rate as usize * 2);
            let db = 20.0 * (rms(&x) / STATIC_RMS).log10();
            assert!(db.abs() < 0.5, "{rate} Hz: {db:.2} dB off the promised level");
            // Half level is half the amplitude.
            let mut h = Static::new(rate);
            run(&mut h, 0.5, rate as usize / 10);
            let half = rms(&run(&mut h, 0.5, rate as usize * 2));
            assert!((half / STATIC_RMS - 0.5).abs() < 0.03, "{rate} Hz: half level gave {half}");
        }
    }

    #[test]
    fn static_has_no_dc_and_stays_far_inside_full_scale() {
        let mut s = Static::new(48_000);
        let x = run(&mut s, 1.0, 48_000 * 4);
        let mean = x.iter().map(|s| *s as f64).sum::<f64>() / x.len() as f64;
        assert!(mean.abs() < 1e-4, "DC offset {mean}");
        let peak = x.iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!(peak < 0.8, "peak {peak}");
        // It does crackle: something stands well clear of the hiss.
        assert!(peak > 5.0 * STATIC_RMS, "peak {peak}");
    }

    #[test]
    fn static_is_shaped_like_hiss() {
        let rate = 48_000.0;
        let mut s = Static::new(48_000);
        let x = run(&mut s, 1.0, 4096 * 8);
        let (rumble, mid, top) = (band(&x, rate, 20.0, 150.0), band(&x, rate, 1500.0, 5000.0), band(&x, rate, 16_000.0, 22_000.0));
        // The body of the hiss is in the middle: next to no rumble, and a softened top.
        assert!(mid > 10.0 * rumble, "mid {mid:.3e} rumble {rumble:.3e}");
        assert!(mid > 3.0 * top, "mid {mid:.3e} top {top:.3e}");
        assert!(top > rumble, "top {top:.3e} rumble {rumble:.3e}");
        // Left and right are different noise, so it sounds wide rather than in the head.
        let same = x.chunks_exact(2).map(|f| (f[0] * f[1]) as f64).sum::<f64>() / (x.len() / 2) as f64;
        assert!(same.abs() < 0.3 * (STATIC_RMS * STATIC_RMS) as f64, "left and right correlate: {same:.3e}");
    }

    #[test]
    fn the_level_ramps_so_nothing_clicks() {
        let rate = 48_000;
        let step = 1.0 / (RAMP_SECS * rate as f32);
        let mut r = Ramp::new(0.0, rate);
        let mut last = 0.0;
        let mut n = 0;
        while r.now() < 1.0 {
            let v = r.next(1.0);
            assert!(v - last <= step * 1.001);
            last = v;
            n += 1;
        }
        assert_eq!(n, (RAMP_SECS * rate as f32).round() as usize);
        assert_eq!(r.next(0.25), 1.0 - step);

        // The static comes in under that ramp: no sample jumps further from the one before
        // than steady static does, and the first ones are next to nothing.
        let mut s = Static::new(rate);
        let steady = {
            let mut t = Static::new(rate);
            run(&mut t, 1.0, rate as usize / 10);
            let x = run(&mut t, 1.0, rate as usize);
            x.chunks_exact(2).zip(x.chunks_exact(2).skip(1)).map(|(a, b)| (b[0] - a[0]).abs()).fold(0f32, f32::max)
        };
        assert!(s.silent(0.0));
        let up = run(&mut s, 1.0, (RAMP_SECS * rate as f32) as usize + 2);
        assert!(up[..2 * 24].iter().all(|v| v.abs() < 0.002), "a burst as the static starts");
        let mut prev = 0.0;
        for f in up.chunks_exact(2) {
            assert!((f[0] - prev).abs() <= steady, "a step of {} as the static comes in", (f[0] - prev).abs());
            prev = f[0];
        }
        assert_eq!(s.level(), 1.0);
        // And out again: silent, and free, a ramp later.
        let down = run(&mut s, 0.0, (RAMP_SECS * rate as f32) as usize + 2);
        for f in down.chunks_exact(2) {
            assert!((f[0] - prev).abs() <= steady);
            prev = f[0];
        }
        assert_eq!(down[down.len() - 2..], [0.0, 0.0]);
        assert!(s.silent(0.0));
        assert!(!s.silent(0.1));
    }
}
