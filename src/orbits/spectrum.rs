//! The spectrum the Orbits picture moves to: the newest music from the audio tap, through an
//! FFT, gathered into log-spaced bands, levelled over time and between neighbours, much as
//! AudiOrbits' audio helper does with what Wallpaper Engine hands it.

/// Samples per spectrum (the tap keeps this many).
pub const N: usize = 2048;
/// Bands, lowest first.
pub const BANDS: usize = 64;
const LOW_HZ: f32 = 30.0;
const HIGH_HZ: f32 = 16_000.0;
/// What the bands read on a scale of 0 to 1: this many dB below full scale is 0, `TOP_DB` is 1.
const FLOOR_DB: f32 = -72.0;
const TOP_DB: f32 = -12.0;
/// Each band's new value keeps this much of the old one per 1/60 s ("time smoothing").
const TIME_SMOOTHING: f32 = 0.65;
/// The loudest band below this is silence.
const SILENT: f32 = 0.02;

pub struct Spectrum {
    window: Vec<f32>,
    /// Bit-reversed order and twiddles of the FFT.
    rev: Vec<u32>,
    twiddle: Vec<(f32, f32)>,
    re: Vec<f32>,
    im: Vec<f32>,
    bins: Vec<(usize, usize)>,
    /// The bands' centres, for the tilt that evens out music's fall towards the top.
    tilt: Vec<f32>,
    rate: u32,
    raw: [f32; BANDS],
    /// The bands as the picture uses them, 0..1.
    pub data: [f32; BANDS],
    pub max: f32,
    /// How hard it hits, weighted to the bass (AudiOrbits' "intensity"); about 0..30.
    pub intensity: f32,
    pub silent: bool,
}

impl Spectrum {
    pub fn new(rate: u32) -> Spectrum {
        let bits = N.trailing_zeros();
        let rev = (0..N as u32).map(|i| i.reverse_bits() >> (32 - bits)).collect();
        let twiddle = (0..N / 2)
            .map(|k| {
                let a = -2.0 * std::f32::consts::PI * k as f32 / N as f32;
                (a.cos(), a.sin())
            })
            .collect();
        let window = (0..N).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / N as f32).cos()).collect();
        let mut s = Spectrum {
            window,
            rev,
            twiddle,
            re: vec![0.0; N],
            im: vec![0.0; N],
            bins: Vec::new(),
            tilt: Vec::new(),
            rate: 0,
            raw: [0.0; BANDS],
            data: [0.0; BANDS],
            max: 0.0,
            intensity: 0.0,
            silent: true,
        };
        s.set_rate(rate);
        s
    }

    fn set_rate(&mut self, rate: u32) {
        if rate == self.rate || rate == 0 {
            return;
        }
        self.rate = rate;
        self.bins = band_bins(rate, N, BANDS);
        self.tilt = (0..BANDS)
            .map(|b| {
                let f = band_edge(b as f32 + 0.5);
                // +3 dB an octave about 1 kHz: pink noise reads flat.
                3.0 * (f / 1000.0).log2()
            })
            .collect();
    }

    /// Take in the newest `N` samples (`rate` Hz), `dt` seconds after the last.
    pub fn update(&mut self, samples: &[f32], rate: u32, dt: f32) {
        self.set_rate(rate);
        for i in 0..N {
            let s = samples.get(i).copied().unwrap_or(0.0);
            let j = self.rev[i] as usize;
            self.re[j] = s * self.window[i];
            self.im[j] = 0.0;
        }
        fft(&mut self.re, &mut self.im, &self.twiddle);
        // A full-scale sine reads 1 (the Hann window halves it).
        let norm = 4.0 / N as f32;
        for (b, &(lo, hi)) in self.bins.iter().enumerate() {
            let mut peak = 0.0f32;
            for k in lo..hi {
                peak = peak.max(self.re[k] * self.re[k] + self.im[k] * self.im[k]);
            }
            let db = 10.0 * (peak * norm * norm).max(1e-12).log10() + self.tilt[b];
            self.raw[b] = ((db - FLOOR_DB) / (TOP_DB - FLOOR_DB)).clamp(0.0, 1.0);
        }
        self.level(dt);
    }

    /// Nothing playing: the bands fall away as they would to silence.
    pub fn quiet(&mut self, dt: f32) {
        self.raw = [0.0; BANDS];
        self.level(dt);
    }

    fn level(&mut self, dt: f32) {
        let keep = TIME_SMOOTHING.powf(dt * 60.0);
        // Neighbours share a little ("value smoothing"), then each band eases from where it was.
        for b in 0..BANDS {
            let (lo, hi) = (b.saturating_sub(1), (b + 1).min(BANDS - 1));
            let near = (self.raw[lo] + 2.0 * self.raw[b] + self.raw[hi]) / 4.0;
            self.data[b] = near - (near - self.data[b]) * keep;
        }
        let (mut sum, mut max, mut bass, mut mids, mut peaks) = (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
        for (b, &v) in self.data.iter().enumerate() {
            max = max.max(v);
            sum += v;
            if b < BANDS / 8 {
                bass += v;
            } else if b > BANDS * 5 / 8 {
                peaks += v / 1.5;
            } else {
                mids += v / 1.25;
            }
        }
        let average = sum / BANDS as f32;
        self.max = max;
        self.silent = max < SILENT;
        // AudiOrbits' own formula, over twice the bands this has.
        self.intensity = if self.silent { 0.0 } else { (2.0 * (bass * 6.0 - mids + peaks) / 6.0 / average).clamp(0.0, 30.0) };
    }
}

/// Frequency at band position `b` (0 = `LOW_HZ`, `BANDS` = `HIGH_HZ`).
fn band_edge(b: f32) -> f32 {
    LOW_HZ * (HIGH_HZ / LOW_HZ).powf(b / BANDS as f32)
}

/// The FFT bins (`lo..hi`) each band reads at `rate`: log-spaced, every band at least one bin,
/// in order, and never past the top of the spectrum.
pub fn band_bins(rate: u32, n: usize, bands: usize) -> Vec<(usize, usize)> {
    let hz_per_bin = rate as f32 / n as f32;
    let top = n / 2;
    let mut out = Vec::with_capacity(bands);
    let mut next = 1usize;
    for b in 0..bands {
        let lo_f = LOW_HZ * (HIGH_HZ / LOW_HZ).powf(b as f32 / bands as f32);
        let hi_f = LOW_HZ * (HIGH_HZ / LOW_HZ).powf((b + 1) as f32 / bands as f32);
        let lo = ((lo_f / hz_per_bin).round() as usize).max(1).min(top - 1);
        let hi = ((hi_f / hz_per_bin).round() as usize).min(top);
        // The low bands are narrower than a bin: they read the nearest one, which may be shared.
        let lo = lo.max(next.min(lo + 1)).min(top - 1);
        let hi = hi.max(lo + 1).min(top);
        out.push((lo, hi));
        next = hi;
    }
    out
}

/// In-place radix-2 FFT; the input is already in bit-reversed order.
pub fn fft_in_place(re: &mut [f32], im: &mut [f32], twiddle: &[(f32, f32)]) {
    fft(re, im, twiddle)
}

fn fft(re: &mut [f32], im: &mut [f32], twiddle: &[(f32, f32)]) {
    let n = re.len();
    let mut size = 2;
    while size <= n {
        let half = size / 2;
        let step = n / size;
        for start in (0..n).step_by(size) {
            for k in 0..half {
                let (wr, wi) = twiddle[k * step];
                let (a, b) = (start + k, start + k + half);
                let tr = re[b] * wr - im[b] * wi;
                let ti = re[b] * wi + im[b] * wr;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        size *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(hz: f32, rate: u32, amp: f32) -> Vec<f32> {
        (0..N).map(|i| amp * (2.0 * std::f32::consts::PI * hz * i as f32 / rate as f32).sin()).collect()
    }

    #[test]
    fn bands_are_in_order_and_each_reads_at_least_one_bin() {
        for rate in [44_100, 48_000, 96_000] {
            let bins = band_bins(rate, N, BANDS);
            assert_eq!(bins.len(), BANDS);
            for (i, &(lo, hi)) in bins.iter().enumerate() {
                assert!(lo >= 1 && hi > lo && hi <= N / 2, "band {i} at {rate}: {lo}..{hi}");
                if i > 0 {
                    assert!(lo >= bins[i - 1].0, "band {i} starts before the one below it");
                }
            }
            // The top band reaches about 16 kHz.
            let top_hz = bins[BANDS - 1].1 as f32 * rate as f32 / N as f32;
            assert!((top_hz - HIGH_HZ).abs() < 100.0, "{top_hz}");
        }
    }

    #[test]
    fn a_tone_lights_the_band_it_is_in() {
        for hz in [60.0, 440.0, 1000.0, 5000.0, 12_000.0] {
            let mut s = Spectrum::new(48_000);
            s.update(&sine(hz, 48_000, 0.5), 48_000, 1.0);
            let loudest = (0..BANDS).max_by(|&a, &b| s.raw[a].total_cmp(&s.raw[b])).unwrap();
            // The loudest band reads the tone's own bin (or the one next to it).
            let bin = (hz / (48_000.0 / N as f32)).round() as usize;
            let (lo, hi) = s.bins[loudest];
            assert!(lo <= bin + 1 && bin < hi + 1, "{hz} Hz (bin {bin}): loudest band {loudest} reads {lo}..{hi}");
            // Bands far from it stay dark.
            let far = if loudest > BANDS / 2 { 0 } else { BANDS - 1 };
            assert!(s.raw[far] < 0.2, "{hz} Hz: band {far} reads {}", s.raw[far]);
            assert!(!s.silent);
        }
    }

    #[test]
    fn silence_reads_silent_and_bands_ease_rather_than_jump() {
        let mut s = Spectrum::new(44_100);
        s.update(&vec![0.0; N], 44_100, 1.0 / 30.0);
        assert!(s.silent);
        assert_eq!(s.intensity, 0.0);
        s.update(&sine(1000.0, 44_100, 0.8), 44_100, 1.0 / 60.0);
        let first = s.data.iter().cloned().fold(0.0, f32::max);
        s.update(&sine(1000.0, 44_100, 0.8), 44_100, 1.0 / 60.0);
        let second = s.data.iter().cloned().fold(0.0, f32::max);
        assert!(first > 0.0 && second > first, "{first} then {second}");
        assert!(first < 0.5, "jumped straight to {first}");
    }
}
