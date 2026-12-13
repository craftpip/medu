//! The song, worked out ahead, so Orbits' song path can lay out in front of the viewer what is
//! still to come: a timeline at `HOP` steps of how loud each instrument-ish range is, where the
//! kicks, snares and hi-hats hit, the sustained (harmonic) against the struck (percussive)
//! sound, the loudness and where its sections change (builds and drops).
//!
//! Signal processing only, and cheap: mono at about 22 kHz, a 1024-point FFT every 20 ms, sums
//! over 48 log-spaced bands, a median-filter harmonic/percussive split on those bands, spectral
//! flux for the hits. It goes a stretch at a time (`analyse_span`), from where the song is being
//! heard onwards, so the path ahead fills in within a moment of a song starting (`library.rs`
//! decodes and schedules it, on a background thread, never the audio thread).
//!
//! The scales are absolute (dB below full scale), so a stretch reads the same whichever is
//! worked out first.

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder as SymDecoder, DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

/// Seconds between the timeline's frames (about; `Timeline::hop` is exact).
pub const HOP: f32 = 0.02;
/// The file format's version: older files are worked out again.
pub const VERSION: u32 = 2;

/// The instrument-ish ranges, in Hz: sub/kick, bass, low-mid body, vocals/lead, presence,
/// hi-hats/cymbals.
pub const RANGES: [(f32, f32); 6] = [(30.0, 120.0), (120.0, 250.0), (250.0, 800.0), (800.0, 3000.0), (3000.0, 6000.0), (6000.0, 16000.0)];
pub const SUB: usize = 0;
pub const BASS: usize = 1;
pub const BODY: usize = 2;
pub const LEAD: usize = 3;
pub const AIR: usize = 5;

/// Hits: a kick, a snare or clap, a hi-hat.
pub const KICK: usize = 0;
pub const SNARE: usize = 1;
pub const HAT: usize = 2;

/// Context a stretch needs either side of it: the medians, thresholds and the loudness over
/// the next and last few seconds (section changes).
pub const MARGIN: f32 = 3.0;

/// One step of the song, on scales of 0..255.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    /// How loud each of `RANGES` is.
    pub bands: [u8; 6],
    /// Overall loudness, and the same over about two seconds.
    pub loud: u8,
    pub slow: u8,
    /// Sustained sound (melody, pads, voice) and struck sound (drums), in the body and lead.
    pub harmonic: u8,
    pub percussive: u8,
    /// How hard a kick, snare and hi-hat hit right here (0: none).
    pub hits: [u8; 3],
    /// A section starts here (a build, drop or breakdown), this strongly (0: none).
    pub boundary: u8,
}

/// The song so far as it has been worked out: frames not yet known read as None.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Timeline {
    /// Seconds per frame.
    pub hop: f32,
    pub frames: Vec<Frame>,
    pub known: Vec<bool>,
    /// The song's end has been reached, so `frames.len()` is its length.
    pub ended: bool,
    /// Its form as a whole, as far as it is known (`form.rs`; worked out again with each
    /// stretch, not kept on disk).
    pub form: Option<std::sync::Arc<super::form::Form>>,
}

impl Timeline {
    pub fn new(hop: f32) -> Timeline {
        Timeline { hop, ..Default::default() }
    }

    pub fn duration(&self) -> f64 {
        self.frames.len() as f64 * self.hop as f64
    }

    /// All of it is known.
    pub fn complete(&self) -> bool {
        self.ended && self.known.iter().all(|&k| k)
    }

    /// The frame at `t` seconds into the song, if it is known.
    pub fn at(&self, t: f64) -> Option<&Frame> {
        if t < 0.0 {
            return None;
        }
        let i = (t / self.hop as f64) as usize;
        if *self.known.get(i)? {
            self.frames.get(i)
        } else {
            None
        }
    }

    /// The known frames from `t0` to `t1` seconds, with their times.
    pub fn span(&self, t0: f64, t1: f64) -> impl Iterator<Item = (f64, &Frame)> {
        let hop = self.hop as f64;
        let a = (t0.max(0.0) / hop).ceil() as usize;
        let b = if t1 < 0.0 { 0 } else { ((t1 / hop).floor() as usize + 1).min(self.frames.len()) };
        let a = a.min(b);
        self.frames[a..b].iter().zip(&self.known[a..b]).enumerate().filter(|(_, (_, k))| **k).map(move |(i, (f, _))| ((a + i) as f64 * hop, f))
    }

    /// Frames `first..` are these.
    pub fn put(&mut self, first: usize, frames: &[Frame]) {
        let end = first + frames.len();
        if self.frames.len() < end {
            self.frames.resize(end, Frame::default());
            self.known.resize(end, false);
        }
        self.frames[first..end].copy_from_slice(frames);
        self.known[first..end].iter_mut().for_each(|k| *k = true);
    }

    /// The song ends after `len` frames.
    pub fn end_at(&mut self, len: usize) {
        self.frames.resize(len, Frame::default());
        self.known.resize(len, false);
        self.ended = true;
    }

    /// The first frame not yet known at or after `from`, else from the start.
    pub fn first_unknown(&self, from: usize) -> Option<usize> {
        if !self.ended && from >= self.frames.len() {
            return Some(from);
        }
        let from = from.min(self.frames.len());
        if let Some(i) = self.known[from..].iter().position(|k| !k) {
            return Some(from + i);
        }
        if !self.ended {
            return Some(self.frames.len().max(from));
        }
        self.known[..from].iter().position(|k| !k)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(16 + self.frames.len() * 14);
        out.extend_from_slice(b"MOTL");
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&self.hop.to_le_bytes());
        out.extend_from_slice(&(self.frames.len() as u32).to_le_bytes());
        for f in &self.frames {
            out.extend_from_slice(&f.bands);
            out.extend_from_slice(&[f.loud, f.slow, f.harmonic, f.percussive]);
            out.extend_from_slice(&f.hits);
            out.push(f.boundary);
        }
        out
    }

    /// A whole song kept on disk.
    pub fn from_bytes(b: &[u8]) -> Option<Timeline> {
        if b.len() < 16 || &b[..4] != b"MOTL" || u32::from_le_bytes(b[4..8].try_into().ok()?) != VERSION {
            return None;
        }
        let hop = f32::from_le_bytes(b[8..12].try_into().ok()?);
        let n = u32::from_le_bytes(b[12..16].try_into().ok()?) as usize;
        let body = &b[16..];
        if !(hop > 0.0) || body.len() != n * 14 {
            return None;
        }
        let frames = body
            .chunks_exact(14)
            .map(|c| Frame {
                bands: c[..6].try_into().unwrap(),
                loud: c[6],
                slow: c[7],
                harmonic: c[8],
                percussive: c[9],
                hits: c[10..13].try_into().unwrap(),
                boundary: c[13],
            })
            .collect();
        Some(Timeline { hop, frames, known: vec![true; n], ended: true, form: None })
    }
}

/// A track decoded to mono, at a whole fraction of its rate near 22 kHz, from any point.
pub struct Decoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn SymDecoder>,
    track: u32,
    in_rate: u32,
    factor: usize,
    /// The rate it gives.
    pub rate: u32,
    buf: Option<SampleBuffer<f32>>,
    acc: f32,
    held: usize,
}

impl Decoder {
    pub fn new(media: Box<dyn symphonia::core::io::MediaSource>) -> anyhow::Result<Decoder> {
        let mss = MediaSourceStream::new(media, Default::default());
        let probed = symphonia::default::get_probe().format(&Hint::new(), mss, &FormatOptions::default(), &MetadataOptions::default())?;
        let format = probed.format;
        let track = format.tracks().iter().find(|t| t.codec_params.codec != CODEC_TYPE_NULL).ok_or_else(|| anyhow::anyhow!("no audio track"))?;
        let in_rate = track.codec_params.sample_rate.unwrap_or(44_100);
        let factor = (in_rate / 22_050).max(1) as usize;
        let decoder = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default())?;
        Ok(Decoder {
            track: track.id,
            format,
            decoder,
            in_rate,
            factor,
            rate: in_rate / factor as u32,
            buf: None,
            acc: 0.0,
            held: 0,
        })
    }

    /// Go to about `secs` in; returns the sample (at `rate`) the next read starts at.
    pub fn seek(&mut self, secs: f64) -> anyhow::Result<u64> {
        self.acc = 0.0;
        self.held = 0;
        if secs <= 0.0 {
            let to = self.format.seek(SeekMode::Accurate, SeekTo::TimeStamp { ts: 0, track_id: self.track });
            self.decoder.reset();
            return match to {
                Ok(_) => Ok(0),
                Err(e) => Err(e.into()),
            };
        }
        // Exactly (a coarse seek can land anywhere, and symphonia's MP3 one can panic).
        let to = self.format.seek(SeekMode::Accurate, SeekTo::Time { time: Time::from(secs), track_id: Some(self.track) })?;
        self.decoder.reset();
        // The packets read next start at `actual_ts`, in the track's time base (its samples,
        // for the formats played here).
        let tb = self.format.tracks().iter().find(|t| t.id == self.track).and_then(|t| t.codec_params.time_base);
        let at = match tb {
            Some(tb) => {
                let t = tb.calc_time(to.actual_ts);
                t.seconds as f64 + t.frac
            }
            None => to.actual_ts as f64 / self.in_rate as f64,
        };
        Ok((at * self.rate as f64).round() as u64)
    }

    /// Add at least `want` samples (fewer at the end) to `out`. Returns false at the end.
    pub fn read(&mut self, out: &mut Vec<f32>, want: usize) -> anyhow::Result<bool> {
        let goal = out.len() + want;
        while out.len() < goal {
            let packet = match self.format.next_packet() {
                Ok(p) => p,
                Err(symphonia::core::errors::Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(false),
                Err(symphonia::core::errors::Error::ResetRequired) => return Ok(false),
                Err(e) => return Err(e.into()),
            };
            if packet.track_id() != self.track {
                continue;
            }
            let decoded = match self.decoder.decode(&packet) {
                Ok(d) => d,
                // A damaged packet: skipped, as playback does.
                Err(symphonia::core::errors::Error::DecodeError(_)) => continue,
                Err(e) => return Err(e.into()),
            };
            let spec = *decoded.spec();
            let ch = spec.channels.count().max(1);
            let b = match &mut self.buf {
                Some(b) if b.capacity() >= decoded.capacity() * ch => b,
                _ => self.buf.insert(SampleBuffer::new(decoded.capacity() as u64, spec)),
            };
            b.copy_interleaved_ref(decoded);
            for frame in b.samples().chunks_exact(ch) {
                self.acc += frame.iter().sum::<f32>() / ch as f32;
                self.held += 1;
                if self.held == self.factor {
                    out.push(self.acc / self.factor as f32);
                    self.acc = 0.0;
                    self.held = 0;
                }
            }
        }
        Ok(true)
    }
}

/// Log-spaced bands the spectrum is gathered into, from 30 Hz up.
const LOG_BANDS: usize = 48;
const FFT: usize = 1024;
/// Below this (dB below full scale) is silence, for the flux.
const FLOOR_DB: f32 = -90.0;

fn band_hz(b: usize) -> f32 {
    30.0 * (16_000.0f32 / 30.0).powf(b as f32 / LOG_BANDS as f32)
}

fn percentile(v: &[f32], p: f32) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    let k = ((s.len() - 1) as f32 * p) as usize;
    *s.select_nth_unstable_by(k, |a, b| a.total_cmp(b)).1
}

fn median(buf: &mut [f32]) -> f32 {
    let k = buf.len() / 2;
    *buf.select_nth_unstable_by(k, |a, b| a.total_cmp(b)).1
}

/// `v` dB on a scale of 0..255: `top` dB is 255 and `range` below it 0.
fn scale(v: f32, top: f32, range: f32) -> u8 {
    (((v - (top - range)) / range).clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Samples per frame at `rate`, and the frame's length in seconds.
pub fn hop_at(rate: u32) -> (usize, f32) {
    let n = ((rate as f32 * HOP).round() as usize).max(1);
    (n, n as f32 / rate as f32)
}

/// A whole song (or any sound) at once.
#[cfg(test)]
pub fn analyse(samples: &[f32], rate: u32) -> Timeline {
    let (hop_n, hop) = hop_at(rate);
    let n = samples.len() / hop_n;
    let mut tl = Timeline::new(hop);
    tl.put(0, &analyse_span(samples, rate, 0, 0, n));
    tl.end_at(n);
    tl
}

/// Frames `from..to` of a stretch whose `samples` start at frame `first` (on the frame grid) and
/// run on to frame `first + samples.len() / hop`. Frames outside `from..to` are context only;
/// give `MARGIN` seconds of it either side where the song has it. `len` is where the song ends,
/// if known (else `usize::MAX`).
pub fn analyse_span(samples: &[f32], rate: u32, first: usize, from: usize, to: usize) -> Vec<Frame> {
    let _ = first;
    let (hop_n, hop) = hop_at(rate);
    let frames = samples.len() / hop_n;
    let (lo, hi) = (from.saturating_sub(first).min(frames), to.saturating_sub(first).min(frames));
    let window: Vec<f32> = (0..FFT).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / FFT as f32).cos()).collect();
    let bits = FFT.trailing_zeros();
    let rev: Vec<usize> = (0..FFT as u32).map(|i| (i.reverse_bits() >> (32 - bits)) as usize).collect();
    let twiddle: Vec<(f32, f32)> = (0..FFT / 2)
        .map(|k| {
            let a = -2.0 * std::f32::consts::PI * k as f32 / FFT as f32;
            (a.cos(), a.sin())
        })
        .collect();
    let nyquist = rate as f32 / 2.0;
    let bin_hz = rate as f32 / FFT as f32;
    // Each log band's bins, and its centre; empty above the Nyquist frequency.
    let bands: Vec<(usize, usize, f32)> = (0..LOG_BANDS)
        .map(|b| {
            let (lo, hi) = (band_hz(b), band_hz(b + 1));
            let a = ((lo.min(nyquist) / bin_hz) as usize).max(1).min(FFT / 2);
            let z = ((hi.min(nyquist) / bin_hz) as usize).max(a + 1).min(FFT / 2);
            (a, if lo >= nyquist { a } else { z }, (lo * hi).sqrt())
        })
        .collect();
    // A sine of amplitude A reads about A² in its bins' power.
    let norm = (4.0 / FFT as f32).powi(2);
    // Each band's power per frame, and each frame's loudness (RMS, dB below full scale).
    let mut spec = vec![0f32; frames * LOG_BANDS];
    let mut loud_db = vec![-120f32; frames];
    let (mut re, mut im) = (vec![0f32; FFT], vec![0f32; FFT]);
    for t in 0..frames {
        // The window ends where the frame does: a hit is found in the frame it falls in (the
        // first window that has any of it), not one early.
        let start = ((t + 1) * hop_n) as isize - FFT as isize;
        let mut ms = 0.0;
        for i in 0..FFT {
            let j = start + i as isize;
            let x = if j >= 0 && (j as usize) < samples.len() { samples[j as usize] } else { 0.0 };
            re[rev[i]] = x * window[i];
            im[rev[i]] = 0.0;
            ms += (x * window[i]).powi(2);
        }
        super::spectrum::fft_in_place(&mut re, &mut im, &twiddle);
        for (b, &(a, z, _)) in bands.iter().enumerate() {
            spec[t * LOG_BANDS + b] = (a..z).map(|k| re[k] * re[k] + im[k] * im[k]).sum::<f32>() * norm;
        }
        // The window's mean power (a Hann window keeps 3/8 of it).
        loud_db[t] = 10.0 * (ms / (FFT as f32 * 0.375) + 1e-12).log10();
    }

    // Harmonic against percussive: medians across time (sustained) and across frequency
    // (struck), on the log bands (Fitzgerald's median-filter split, soft masks).
    let mut harm = vec![0f32; spec.len()];
    let mut perc = vec![0f32; spec.len()];
    let mut buf = Vec::with_capacity(17);
    for t in 0..frames {
        for b in 0..LOG_BANDS {
            buf.clear();
            for u in t.saturating_sub(8)..(t + 9).min(frames) {
                buf.push(spec[u * LOG_BANDS + b]);
            }
            let h = median(&mut buf);
            buf.clear();
            for c in b.saturating_sub(4)..(b + 5).min(LOG_BANDS) {
                buf.push(spec[t * LOG_BANDS + c]);
            }
            let p = median(&mut buf);
            let s = spec[t * LOG_BANDS + b];
            let (h2, p2) = (h * h, p * p);
            let sum = h2 + p2 + 1e-30;
            harm[t * LOG_BANDS + b] = s * h2 / sum;
            perc[t * LOG_BANDS + b] = s * p2 / sum;
        }
    }

    let pick = |lo_hz: f32, hi_hz: f32| -> Vec<usize> { (0..LOG_BANDS).filter(|&b| bands[b].2 >= lo_hz && bands[b].2 < hi_hz && bands[b].1 > bands[b].0).collect() };
    let range_bands: Vec<Vec<usize>> = RANGES.iter().map(|&(a, b)| pick(a, b)).collect();
    let db = |p: f32| (10.0 * (p + 1e-30).log10()).max(FLOOR_DB);
    let energy = |m: &[f32], t: usize, bs: &[usize]| -> f32 { bs.iter().map(|&b| m[t * LOG_BANDS + b]).sum::<f32>() };

    let mut out = vec![Frame::default(); frames];
    for (r, bs) in range_bands.iter().enumerate() {
        for t in 0..frames {
            out[t].bands[r] = scale(db(energy(&spec, t, bs)), -10.0, 50.0);
        }
    }
    let mids: Vec<usize> = range_bands[BODY].iter().chain(&range_bands[LEAD]).copied().collect();
    for t in 0..frames {
        out[t].loud = scale(loud_db[t], -9.0, 42.0);
        out[t].harmonic = scale(db(energy(&harm, t, &mids)), -10.0, 50.0);
        out[t].percussive = scale(db(energy(&perc, t, &mids)), -10.0, 50.0);
    }
    // About two seconds' loudness, centred.
    let half = (1.0 / hop) as usize;
    let mut prefix = vec![0f32; frames + 1];
    for t in 0..frames {
        prefix[t + 1] = prefix[t] + out[t].loud as f32;
    }
    let mean = |a: usize, b: usize| if b > a { (prefix[b] - prefix[a]) / (b - a) as f32 } else { 0.0 };
    for t in 0..frames {
        out[t].slow = mean(t.saturating_sub(half), (t + half + 1).min(frames)).round() as u8;
    }

    // Hits: rises of the struck sound in each range (spectral flux), against a threshold that
    // follows the music, at local peaks only, where there is sound at all.
    let flux = |bs: &[usize]| -> Vec<f32> {
        (0..frames)
            .map(|t| if t == 0 { 0.0 } else { bs.iter().map(|&b| (db(perc[t * LOG_BANDS + b]) - db(perc[(t - 1) * LOG_BANDS + b])).max(0.0)).sum::<f32>() / bs.len().max(1) as f32 })
            .collect()
    };
    let low = pick(30.0, 150.0);
    let snare_bands = pick(250.0, 5000.0);
    let kick = flux(&low);
    let mut snare = flux(&snare_bands);
    let hat = flux(&range_bands[AIR]);
    // A snare or clap is broad: most of the mid bands rise together (a kick's overtones or a
    // sung note's don't).
    for t in 1..frames {
        let rising = snare_bands.iter().filter(|&&b| db(perc[t * LOG_BANDS + b]) - db(perc[(t - 1) * LOG_BANDS + b]) > 6.0).count();
        if (rising as f32) < snare_bands.len() as f32 * 0.6 {
            snare[t] = 0.0;
        }
    }
    let sounding = |t: usize| loud_db[t].max(loud_db[(t + 1).min(frames - 1)]) > -55.0;
    // ...and where the range is a real part of the sound, not another hit's edge spilling into
    // it (a kick's click up top, a hi-hat's down low).
    // A kick is most of the sound; a snare is a good part of it and holds its own against the
    // lows; a hi-hat can sit well under the rest.
    let level = |bs: &[usize], t: usize| db(energy(&spec, t, bs).max(energy(&spec, (t + 1).min(frames - 1), bs)));
    let present = |kind: usize, t: usize| {
        let loud = loud_db[t].max(loud_db[(t + 1).min(frames - 1)]);
        match kind {
            KICK => level(&low, t) > loud - 15.0 && level(&low, t) > level(&snare_bands, t) - 3.0,
            SNARE => level(&snare_bands, t) > loud - 20.0 && level(&snare_bands, t) > level(&low, t) - 12.0,
            _ => level(&range_bands[AIR], t) > loud - 30.0,
        }
    };
    for (kind, f, gap) in [(KICK, &kick, 0.1), (SNARE, &snare, 0.1), (HAT, &hat, 0.06)] {
        let strong = percentile(f, 0.99).max(1.0);
        let gap = (gap / hop) as usize;
        let mut last: Option<usize> = None;
        let mut w = Vec::with_capacity(21);
        for t in 1..frames {
            w.clear();
            w.extend_from_slice(&f[t.saturating_sub(10)..(t + 11).min(frames)]);
            let thr = median(&mut w) * 1.5 + strong * 0.2 + 3.0;
            let peak = f[t.saturating_sub(3)..(t + 4).min(frames)].iter().all(|&x| x <= f[t]);
            if f[t] > thr && peak && sounding(t) && present(kind, t) && last.is_none_or(|l| t - l >= gap) {
                out[t].hits[kind] = (((f[t] - thr) / strong).clamp(0.0, 1.0) * 254.0 + 1.0) as u8;
                last = Some(t);
            }
        }
    }

    // Section changes: where the loudness over the next few seconds differs from the last few
    // (a build, a drop, a breakdown), at the strongest point within a second.
    let span = (3.0 / hop) as usize;
    let novelty: Vec<f32> = (0..frames).map(|t| if t < span || t + span > frames { 0.0 } else { mean(t, t + span) - mean(t - span, t) }).collect();
    for t in 0..frames {
        let n = novelty[t].abs();
        let peak = novelty[t.saturating_sub(50)..(t + 51).min(frames)].iter().all(|x| x.abs() <= n);
        if n > 30.0 && peak {
            out[t].boundary = (n * 2.0).min(255.0) as u8;
        }
    }
    out[lo..hi.max(lo)].to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 22_050;

    /// A kick drum: a falling sine from 110 to 50 Hz, a quick decay.
    fn kick(out: &mut [f32], at: f32) {
        let start = (at * RATE as f32) as usize;
        let mut phase = 0.0f32;
        for i in 0..(0.2 * RATE as f32) as usize {
            let t = i as f32 / RATE as f32;
            let hz = 50.0 + 60.0 * (-t * 30.0).exp();
            phase += 2.0 * std::f32::consts::PI * hz / RATE as f32;
            if let Some(o) = out.get_mut(start + i) {
                *o += 0.8 * phase.sin() * (-t * 18.0).exp();
            }
        }
    }

    struct Noise(u32);
    impl Noise {
        fn next(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0
        }
    }

    /// A closed hi-hat: high-passed noise, 40 ms.
    fn hat(out: &mut [f32], at: f32, noise: &mut Noise) {
        let start = (at * RATE as f32) as usize;
        let mut prev = 0.0;
        for i in 0..(0.04 * RATE as f32) as usize {
            let t = i as f32 / RATE as f32;
            let n = noise.next();
            // Differences of differences: only the top octaves.
            let hp = n - prev;
            prev = n;
            if let Some(o) = out.get_mut(start + i) {
                *o += 0.25 * hp * (-t * 90.0).exp();
            }
        }
    }

    /// A snare or clap: broadband noise over a 200 Hz body, 120 ms.
    fn snare(out: &mut [f32], at: f32, noise: &mut Noise) {
        let start = (at * RATE as f32) as usize;
        for i in 0..(0.12 * RATE as f32) as usize {
            let t = i as f32 / RATE as f32;
            if let Some(o) = out.get_mut(start + i) {
                *o += (0.5 * noise.next() + 0.3 * (2.0 * std::f32::consts::PI * 200.0 * t).sin()) * (-t * 30.0).exp();
            }
        }
    }

    fn hits(tl: &Timeline, kind: usize) -> Vec<f32> {
        tl.frames.iter().enumerate().filter(|(_, f)| f.hits[kind] > 0).map(|(i, _)| i as f32 * tl.hop).collect()
    }

    fn near(found: &[f32], wanted: &[f32], within: f32) -> bool {
        found.len() == wanted.len() && found.iter().zip(wanted).all(|(f, w)| (f - w).abs() <= within)
    }

    #[test]
    fn a_kick_every_half_second_is_found_where_it_is() {
        let mut s = vec![0.0f32; 8 * RATE as usize];
        let wanted: Vec<f32> = (1..16).map(|k| k as f32 * 0.5).collect();
        for &t in &wanted {
            kick(&mut s, t);
        }
        let tl = analyse(&s, RATE);
        let found = hits(&tl, KICK);
        assert!(near(&found, &wanted, 0.03), "kicks at {found:?}");
        assert!(hits(&tl, HAT).is_empty(), "no hi-hats in a kick: {:?}", hits(&tl, HAT));
        assert!(hits(&tl, SNARE).is_empty(), "no snares in a kick: {:?}", hits(&tl, SNARE));
        // It is all low: the sub range is loud, the top silent.
        let f = tl.at(1.02).unwrap();
        assert!(f.bands[SUB] > 200 && f.bands[AIR] < 60, "{f:?}");
    }

    #[test]
    fn a_hi_hat_pattern_is_found_and_isnt_a_kick() {
        let mut noise = Noise(7);
        let mut s = vec![0.0f32; 6 * RATE as usize];
        // Eighths, with one left out.
        let wanted: Vec<f32> = (2..22).filter(|k| k % 7 != 3).map(|k| k as f32 * 0.25).collect();
        for &t in &wanted {
            hat(&mut s, t, &mut noise);
        }
        let tl = analyse(&s, RATE);
        let found = hits(&tl, HAT);
        assert!(near(&found, &wanted, 0.03), "hats at {found:?}\nwanted {wanted:?}");
        assert!(hits(&tl, KICK).is_empty(), "{:?}", hits(&tl, KICK));
    }

    #[test]
    fn a_beat_is_told_apart_kick_snare_and_hat() {
        let mut noise = Noise(3);
        let mut s = vec![0.0f32; 8 * RATE as usize];
        let (mut kicks, mut snares) = (Vec::new(), Vec::new());
        for bar in 0..3 {
            let b = 0.5 + bar as f32 * 2.0;
            for k in [0.0, 1.0] {
                kick(&mut s, b + k);
                kicks.push(b + k);
            }
            for k in [0.5, 1.5] {
                snare(&mut s, b + k, &mut noise);
                snares.push(b + k);
            }
        }
        let tl = analyse(&s, RATE);
        assert!(near(&hits(&tl, KICK), &kicks, 0.03), "kicks {:?}", hits(&tl, KICK));
        assert!(near(&hits(&tl, SNARE), &snares, 0.03), "snares {:?}", hits(&tl, SNARE));
        // The snares are struck sound, the drums percussive rather than harmonic.
        let f = tl.at(snares[0] as f64 + 0.01).unwrap();
        assert!(f.percussive > f.harmonic, "{f:?}");
    }

    #[test]
    fn a_held_note_is_harmonic() {
        let s: Vec<f32> = (0..4 * RATE as usize).map(|i| 0.3 * (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / RATE as f32).sin()).collect();
        let tl = analyse(&s, RATE);
        let f = tl.at(2.0).unwrap();
        assert!(f.harmonic > 200 && f.percussive < f.harmonic / 2, "{f:?}");
        assert!(f.bands[LEAD] > 200, "{f:?}");
        // (Its start, from silence, may count as one.)
        assert!(tl.frames.iter().skip(5).all(|f| f.hits == [0; 3]), "a steady note has no hits");
    }

    #[test]
    fn silence_is_quiet_and_has_nothing_in_it() {
        let tl = analyse(&vec![0.0; 3 * RATE as usize], RATE);
        assert_eq!(tl.frames.len(), 150);
        assert!(tl.frames.iter().all(|f| *f == Frame::default()));
        assert!(analyse(&[], RATE).frames.is_empty());
    }

    #[test]
    fn sections_change_at_a_drop() {
        // Quiet for 8 s, then loud.
        let s: Vec<f32> = (0..16 * RATE as usize)
            .map(|i| {
                let a = if i < 8 * RATE as usize { 0.01 } else { 0.5 };
                a * (2.0 * std::f32::consts::PI * 300.0 * i as f32 / RATE as f32).sin()
            })
            .collect();
        let tl = analyse(&s, RATE);
        let changes: Vec<f32> = tl.frames.iter().enumerate().filter(|(_, f)| f.boundary > 0).map(|(i, _)| i as f32 * tl.hop).collect();
        assert_eq!(changes.len(), 1, "{changes:?}");
        assert!((changes[0] - 8.0).abs() < 1.0, "section changes at {changes:?}");
        assert!(tl.at(14.0).unwrap().slow > tl.at(2.0).unwrap().slow + 100);
    }

    #[test]
    fn it_keeps_on_disk_as_it_was() {
        let mut s = vec![0.0f32; 3 * RATE as usize];
        kick(&mut s, 1.0);
        let tl = analyse(&s, RATE);
        assert_eq!(Timeline::from_bytes(&tl.to_bytes()), Some(tl.clone()));
        assert!(tl.complete());
        let mut old = tl.to_bytes();
        old[4] = 99;
        assert_eq!(Timeline::from_bytes(&old), None, "another version is worked out again");
        assert_eq!(Timeline::from_bytes(&tl.to_bytes()[..20]), None);
        let span: Vec<f64> = tl.span(0.95, 1.05).map(|(t, _)| t).collect();
        assert!(span.first().unwrap() >= &0.95 && span.last().unwrap() <= &1.05 && span.len() >= 4);
    }

    #[test]
    fn a_stretch_at_a_time_finds_what_the_whole_does() {
        let mut s = vec![0.0f32; 20 * RATE as usize];
        let wanted: Vec<f32> = (1..40).map(|k| k as f32 * 0.5).collect();
        for &t in &wanted {
            kick(&mut s, t);
        }
        let whole = analyse(&s, RATE);
        let (hop_n, hop) = hop_at(RATE);
        let n = s.len() / hop_n;
        let margin = (MARGIN / hop) as usize;
        // From 7 s on (where the song was heard), then the rest from the start.
        let mut tl = Timeline::new(hop);
        for (from, to) in [(350usize, 850usize), (850, n), (0, 350)] {
            let first = from.saturating_sub(margin);
            let last = (to + margin).min(n);
            let part = analyse_span(&s[first * hop_n..last * hop_n], RATE, first, from, to);
            assert_eq!(part.len(), to - from);
            tl.put(from, &part);
            if to == n {
                tl.end_at(n);
            }
            assert_eq!(tl.complete(), from == 0);
        }
        assert_eq!(hits(&tl, KICK), hits(&whole, KICK));
        for t in [3.0, 9.0, 15.0] {
            assert_eq!(tl.at(t), whole.at(t), "at {t}");
        }
    }

    #[test]
    fn what_is_not_worked_out_yet_reads_as_unknown() {
        let mut tl = Timeline::new(0.02);
        tl.put(100, &[Frame { loud: 9, ..Frame::default() }; 50]);
        assert_eq!(tl.at(1.0), None);
        assert_eq!(tl.at(2.5).unwrap().loud, 9);
        assert_eq!(tl.first_unknown(120), Some(150));
        assert_eq!(tl.first_unknown(0), Some(0));
        assert_eq!(tl.first_unknown(500), Some(500), "past what is known, before the end is");
        tl.end_at(150);
        assert_eq!(tl.first_unknown(120), Some(0), "round to the start once the end is known");
        assert_eq!(tl.span(0.0, 10.0).count(), 50);
    }

    /// The analysis' speed on four minutes of music-like sound
    /// (`cargo test --release analysis_speed -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn analysis_speed() {
        let mut noise = Noise(1);
        let mut s = vec![0.0f32; 240 * RATE as usize];
        for k in 0..480 {
            let b = k as f32 * 0.5;
            kick(&mut s, b);
            hat(&mut s, b + 0.25, &mut noise);
            if k % 2 == 1 {
                snare(&mut s, b, &mut noise);
            }
        }
        for (i, x) in s.iter_mut().enumerate() {
            *x += 0.1 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / RATE as f32).sin();
        }
        let t = std::time::Instant::now();
        let tl = analyse(&s, RATE);
        eprintln!("4 minutes analysed in {:.0} ms; {} frames, {} kB", t.elapsed().as_secs_f64() * 1000.0, tl.frames.len(), tl.to_bytes().len() / 1024);
    }
}
