//! A look at what is playing, for pictures that move with the music (the show's Orbits).
//!
//! The sound card callback writes the music it plays into a fixed ring of atomics: no lock,
//! no allocation, nothing it could wait on, and nothing at all while no one is looking. The
//! reader copies the newest samples out whenever it likes; a sample overwritten while it reads
//! only makes one picture a little off.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

/// Mono samples kept: enough for one 2048-point spectrum at any usual rate.
pub const LEN: usize = 2048;

pub struct Tap {
    ring: Box<[AtomicU32]>,
    /// Samples written since start; the next one goes at `written % LEN`.
    written: AtomicUsize,
    /// Someone is looking: the callback writes only then.
    on: AtomicBool,
}

impl Default for Tap {
    fn default() -> Self {
        Tap { ring: (0..LEN).map(|_| AtomicU32::new(0)).collect(), written: AtomicUsize::new(0), on: AtomicBool::new(false) }
    }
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

    /// One sample, at `at` (the callback's own count, from `start`).
    #[inline]
    pub fn put(&self, at: usize, sample: f32) {
        self.ring[at % LEN].store(sample.to_bits(), Ordering::Relaxed);
    }

    /// The buffer is written, up to (not including) `end`.
    pub fn done(&self, end: usize) {
        self.written.store(end, Ordering::Release);
    }

    /// Copy the newest `out.len()` samples (at most `LEN`), oldest first. Returns how many
    /// samples have been written in all, so the reader can tell whether any are new.
    pub fn read(&self, out: &mut [f32]) -> usize {
        let end = self.written.load(Ordering::Acquire);
        let n = out.len().min(LEN);
        let first = end.wrapping_sub(n);
        for (i, o) in out.iter_mut().take(n).enumerate() {
            *o = f32::from_bits(self.ring[first.wrapping_add(i) % LEN].load(Ordering::Relaxed));
        }
        end
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(t.read(&mut out), LEN + 10);
        let last = (LEN + 9) as f32;
        assert_eq!(out, [last - 3.0, last - 2.0, last - 1.0, last]);
    }
}
