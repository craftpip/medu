//! Equaliser and resampling helpers used by the decode thread.

use rubato::{FftFixedIn, Resampler};

pub const EQ_BANDS: [f32; 10] = [31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EqSettings {
    pub enabled: bool,
    pub preamp_db: f32,
    pub gains_db: [f32; 10],
}

impl Default for EqSettings {
    fn default() -> Self {
        EqSettings { enabled: false, preamp_db: 0.0, gains_db: [0.0; 10] }
    }
}

#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    active: bool,
    // Transposed direct form II state, one pair per channel.
    z: [[f32; 2]; 2],
}

impl Biquad {
    fn peaking(&mut self, freq: f32, gain_db: f32, q: f32, rate: f32) {
        if gain_db.abs() < 0.05 || freq >= rate * 0.45 {
            self.active = false;
            self.z = [[0.0; 2]; 2];
            return;
        }
        let a = 10f32.powf(gain_db / 40.0);
        let w0 = 2.0 * std::f32::consts::PI * freq / rate;
        let alpha = w0.sin() / (2.0 * q);
        let cos = w0.cos();
        let a0 = 1.0 + alpha / a;
        self.b0 = (1.0 + alpha * a) / a0;
        self.b1 = (-2.0 * cos) / a0;
        self.b2 = (1.0 - alpha * a) / a0;
        self.a1 = (-2.0 * cos) / a0;
        self.a2 = (1.0 - alpha / a) / a0;
        self.active = true;
    }

    #[inline]
    fn run(&mut self, ch: usize, x: f32) -> f32 {
        let z = &mut self.z[ch];
        let y = self.b0 * x + z[0];
        z[0] = self.b1 * x - self.a1 * y + z[1];
        z[1] = self.b2 * x - self.a2 * y;
        y
    }
}

#[derive(Default)]
pub struct Equalizer {
    bands: [Biquad; 10],
    preamp: f32,
    enabled: bool,
}

impl Equalizer {
    pub fn configure(&mut self, s: &EqSettings, rate: u32) {
        self.enabled = s.enabled;
        self.preamp = if s.enabled { 10f32.powf(s.preamp_db / 20.0) } else { 1.0 };
        for (i, b) in self.bands.iter_mut().enumerate() {
            let g = if s.enabled { s.gains_db[i] } else { 0.0 };
            b.peaking(EQ_BANDS[i], g, 1.41, rate as f32);
        }
    }

    /// Apply track gain, EQ and a hard safety clip to interleaved stereo samples.
    pub fn process(&mut self, samples: &mut [f32], gain: f32) {
        let g = gain * self.preamp;
        for frame in samples.chunks_exact_mut(2) {
            for (ch, s) in frame.iter_mut().enumerate() {
                let mut x = *s * g;
                if self.enabled {
                    for b in self.bands.iter_mut() {
                        if b.active {
                            x = b.run(ch, x);
                        }
                    }
                }
                *s = x.clamp(-1.0, 1.0);
            }
        }
    }
}

/// Streaming stereo sample-rate converter that trims its own latency, so the
/// output starts and ends exactly where the input does (needed for gapless).
pub struct Converter {
    rs: FftFixedIn<f32>,
    inbuf: [Vec<f32>; 2],
    skip: usize,
    ratio: f64,
    frames_in: u64,
    frames_out: u64,
}

impl Converter {
    pub fn new(rate_in: u32, rate_out: u32) -> Option<Self> {
        if rate_in == rate_out || rate_in == 0 {
            return None;
        }
        let rs = FftFixedIn::<f32>::new(rate_in as usize, rate_out as usize, 1024, 2, 2).ok()?;
        let skip = rs.output_delay();
        Some(Converter {
            rs,
            inbuf: [Vec::new(), Vec::new()],
            skip,
            ratio: rate_out as f64 / rate_in as f64,
            frames_in: 0,
            frames_out: 0,
        })
    }

    fn emit(&mut self, planar: &[Vec<f32>], out: &mut Vec<f32>, limit: Option<u64>) {
        let n = planar[0].len();
        for i in 0..n {
            if self.skip > 0 {
                self.skip -= 1;
                continue;
            }
            if let Some(l) = limit {
                if self.frames_out >= l {
                    break;
                }
            }
            out.push(planar[0][i]);
            out.push(planar[1][i]);
            self.frames_out += 1;
        }
    }

    /// Feed planar stereo input; converted interleaved frames are appended to `out`.
    pub fn push(&mut self, l: &[f32], r: &[f32], out: &mut Vec<f32>) {
        self.inbuf[0].extend_from_slice(l);
        self.inbuf[1].extend_from_slice(r);
        self.frames_in += l.len() as u64;
        loop {
            let need = self.rs.input_frames_next();
            if self.inbuf[0].len() < need {
                break;
            }
            let chunk = [self.inbuf[0][..need].to_vec(), self.inbuf[1][..need].to_vec()];
            self.inbuf[0].drain(..need);
            self.inbuf[1].drain(..need);
            if let Ok(res) = self.rs.process(&chunk, None) {
                self.emit(&res, out, None);
            }
        }
    }

    /// Flush everything still inside the converter at the end of a track.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        let expected = (self.frames_in as f64 * self.ratio).round() as u64;
        let rest = [std::mem::take(&mut self.inbuf[0]), std::mem::take(&mut self.inbuf[1])];
        if let Ok(res) = self.rs.process_partial(Some(&rest), None) {
            self.emit(&res, out, Some(expected));
        }
        for _ in 0..4 {
            if self.frames_out >= expected {
                break;
            }
            match self.rs.process_partial::<Vec<f32>>(None, None) {
                Ok(res) => self.emit(&res, out, Some(expected)),
                Err(_) => break,
            }
        }
    }
}
