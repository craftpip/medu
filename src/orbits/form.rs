//! Song Ahead: a song's form as a whole, worked out from its frames (`analysis.rs`), so the
//! tunnel shows this song's own shape: how it builds and drops, which sections it has and
//! which of them come back, where the voice or lead plays, where the pads hold.
//!
//! Every measure is taken against the song itself (its own quiet-to-loud range, between its
//! 5th and 97th percentiles), so a quiet song still has its arc. All of it is plain arithmetic
//! over the frames: a few milliseconds for a whole song, done in the background with each
//! stretch worked out.

use super::analysis::{Frame, Timeline, BASS, BODY, LEAD, SUB};

/// Seconds of the song that must be known before its own range is trusted fully (before
/// that, absolute levels are mixed in).
const TRUST: f64 = 60.0;
/// The least range taken as the song's own (frame units, 0.2 dB each): a flat master isn't
/// stretched into noise.
const LEAST_RANGE: f32 = 30.0;
/// Sections are at least this long (seconds).
const LEAST_SECTION: f64 = 6.0;
/// A drop: the energy a second after is this much above a second before (0..1), and high.
const DROP_RISE: f32 = 0.3;
const DROP_HIGH: f32 = 0.55;
/// Drops are at least this far apart (seconds), and their build-up lasts up to this long.
const DROP_GAP: f64 = 10.0;
const BUILD: f64 = 8.0;
/// No drop is found in a song's first seconds (it starting is no drop).
const START: f64 = 4.0;
/// Two sections look alike (the same cluster) when their sound is this alike (cosine of
/// their centred profiles) and their energy this close.
const ALIKE: f32 = 0.55;
const ALIKE_ENERGY: f32 = 0.2;
/// At most this many looks a song has.
const MOST_CLUSTERS: usize = 8;

/// A section: frames `start..end`, which look it has, and how much energy.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub start: usize,
    pub end: usize,
    pub cluster: u8,
    pub energy: f32,
}

/// The song's shape at one moment, each 0..1 against the song itself.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Shape {
    /// Over about two seconds, and over about eight (the section's level).
    pub energy: f32,
    pub arc: f32,
    /// Rising towards a drop to come (1 just before it).
    pub build: f32,
    pub bass: f32,
    /// The voice or lead (sustained sound in the lead range), and held pads.
    pub vocal: f32,
    pub pad: f32,
    /// Each range against its own range in the song, barely smoothed: what sounds right now.
    pub bands: [f32; 6],
    /// Which look its section has (alike sections share one).
    pub cluster: u8,
    /// How many looks the song has.
    pub clusters: u8,
}

impl Shape {
    /// What drives the tunnel: energy now and the section's level together.
    pub fn drive(&self) -> f32 {
        0.55 * self.energy + 0.45 * self.arc
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Form {
    pub hop: f32,
    energy: Vec<u8>,
    arc: Vec<u8>,
    build: Vec<u8>,
    bass: Vec<u8>,
    vocal: Vec<u8>,
    pad: Vec<u8>,
    bands: Vec<[u8; 6]>,
    section: Vec<u8>,
    /// Where the drops are (frames).
    pub drops: Vec<usize>,
    pub sections: Vec<Section>,
    clusters: u8,
}

impl Form {
    /// The form of what is known of `tl`.
    pub fn of(tl: &Timeline) -> Form {
        let n = tl.frames.len();
        let hop = tl.hop.max(1e-3) as f64;
        let frames = &tl.frames;
        let known = &tl.known;
        let known_secs = known.iter().filter(|k| **k).count() as f64 * hop;
        // How far the song's own range is trusted.
        let trust = if tl.complete() { 1.0 } else { (known_secs / TRUST).min(1.0) as f32 };
        let rel = |get: &dyn Fn(&Frame) -> u8| -> Vec<f32> {
            let (lo, hi) = range(frames.iter().zip(known).filter(|(_, k)| **k).map(|(f, _)| get(f)));
            frames.iter().zip(known).map(|(f, k)| if *k { mix(get(f), lo, hi, trust) } else { f32::NAN }).collect()
        };
        let loud = rel(&|f| f.loud);
        let harm = rel(&|f| f.harmonic);
        let perc = rel(&|f| f.percussive);
        let band: Vec<Vec<f32>> = (0..6).map(|b| rel(&move |f: &Frame| f.bands[b])).collect();
        let secs = |s: f64| (s / hop).round() as usize;

        let energy = stretch(&smooth(&smooth(&loud, secs(0.5)), secs(0.5)), known);
        let arc = stretch(&smooth(&smooth(&loud, secs(2.0)), secs(2.0)), known);
        let low: Vec<f32> = (0..n).map(|i| (band[SUB][i] + band[BASS][i]) / 2.0).collect();
        let bass = smooth(&low, secs(0.25));
        // The voice or lead: sustained sound where the lead range is strong, shown only where
        // it stands out from the song's usual.
        let lead: Vec<f32> = (0..n).map(|i| harm[i] * (0.4 * band[BODY][i] + 0.6 * band[LEAD][i])).collect();
        let lead = smooth(&lead, secs(0.4));
        let (mid, top) = percentiles(lead.iter().zip(known).filter(|(_, k)| **k).map(|(v, _)| *v), 0.5, 0.92);
        let vocal: Vec<f32> = lead.iter().map(|v| ((v - mid) / (top - mid).max(0.05)).clamp(0.0, 1.0)).collect();
        let vocal = smooth(&vocal, secs(0.2));
        let held: Vec<f32> = (0..n).map(|i| harm[i] * (1.0 - 0.7 * perc[i])).collect();
        let pad = stretch(&smooth(&held, secs(1.0)), known);
        let sharp: Vec<Vec<f32>> = band.iter().map(|b| smooth(b, 2)).collect();

        // Drops: the energy leaps up and stays high.
        let mut drops: Vec<usize> = Vec::new();
        let quick = smooth(&loud, secs(0.1));
        let s1 = secs(1.0);
        let mut i = s1;
        while i + s1 < n {
            let (before, after) = (energy[i - s1], energy[i + s1]);
            if after - before > DROP_RISE && after > DROP_HIGH {
                // The steepest rise near here is the drop itself.
                let to = (i + s1 * 2).min(n - 1);
                let mut best = (i, f32::MIN);
                for j in i.saturating_sub(s1)..to {
                    let rise = quick[(j + 2).min(n - 1)] - quick[j.saturating_sub(2)];
                    if rise > best.1 {
                        best = (j, rise);
                    }
                }
                // (The music starting after silence isn't a drop.)
                if best.0 as f64 * hop >= START && drops.last().is_none_or(|&d| (best.0 - d) as f64 * hop >= DROP_GAP) {
                    drops.push(best.0);
                }
                i = best.0 + secs(DROP_GAP);
                continue;
            }
            i += 1;
        }
        // The build-up to each: from up to eight seconds before (not past the drop before).
        let mut build = vec![0.0f32; n];
        for (k, &d) in drops.iter().enumerate() {
            let from = d.saturating_sub(secs(BUILD)).max(if k > 0 { drops[k - 1] + s1 } else { 0 });
            let size = ((energy[(d + s1).min(n - 1)] - energy[d.saturating_sub(s1)]) / 0.5).clamp(0.4, 1.0);
            for (j, b) in build.iter_mut().enumerate().take(d).skip(from) {
                let x = (j - from) as f32 / (d - from).max(1) as f32;
                *b = x.powf(1.6) * size;
            }
        }

        // Sections: from the analysis's section changes and the drops, none too short.
        let mut cuts: Vec<(usize, bool)> = frames.iter().enumerate().filter(|(i, f)| f.boundary > 0 && known[*i]).map(|(i, _)| (i, false)).collect();
        cuts.extend(drops.iter().map(|&d| (d, true)));
        cuts.sort();
        let least = secs(LEAST_SECTION);
        let mut starts: Vec<usize> = vec![0];
        for (c, is_drop) in cuts {
            let last = *starts.last().unwrap();
            if c >= last + least && c + least <= n {
                starts.push(c);
            } else if is_drop && c > 0 && last > 0 {
                // A drop is where a section starts, rather than a change just before it.
                *starts.last_mut().unwrap() = c;
            }
        }
        let mut sections: Vec<Section> = starts.iter().enumerate().map(|(k, &s)| Section { start: s, end: starts.get(k + 1).copied().unwrap_or(n), cluster: 0, energy: 0.0 }).collect();
        // Each section's sound: its ranges, sustained and struck sound, against the song's.
        let profile = |s: &Section| -> Option<[f32; 9]> {
            let mut sum = [0.0f32; 9];
            let mut count = 0;
            for i in s.start..s.end {
                if !known[i] {
                    continue;
                }
                for b in 0..6 {
                    sum[b] += band[b][i];
                }
                sum[6] += harm[i];
                sum[7] += perc[i];
                sum[8] += energy[i];
                count += 1;
            }
            (count > 0).then(|| sum.map(|v| v / count as f32))
        };
        let profiles: Vec<Option<[f32; 9]>> = sections.iter().map(profile).collect();
        let mut mean = [0.0f32; 9];
        let mut weight = 0.0;
        for (s, p) in sections.iter().zip(&profiles) {
            if let Some(p) = p {
                let w = (s.end - s.start) as f32;
                for k in 0..9 {
                    mean[k] += p[k] * w;
                }
                weight += w;
            }
        }
        mean.iter_mut().for_each(|m| *m /= weight.max(1.0));
        let mut centroids: Vec<([f32; 9], f32)> = Vec::new();
        for (s, p) in sections.iter_mut().zip(&profiles) {
            let Some(p) = p else { continue };
            s.energy = p[8];
            let v: [f32; 9] = std::array::from_fn(|k| (p[k] - mean[k]) * if k == 8 { 2.0 } else { 1.0 });
            let best = centroids
                .iter()
                .enumerate()
                .map(|(c, (sum, e))| (c, cosine(&v, sum), (e - p[8]).abs()))
                .filter(|(_, _, de)| *de < ALIKE_ENERGY || centroids.len() >= MOST_CLUSTERS)
                .max_by(|a, b| a.1.total_cmp(&b.1));
            let c = match best {
                Some((c, cos, _)) if cos >= ALIKE || centroids.len() >= MOST_CLUSTERS => c,
                // Too quiet to tell apart (almost the song's usual): with the one nearest.
                Some((c, _, _)) if norm(&v) < 0.03 => c,
                _ => {
                    centroids.push(([0.0; 9], 0.0));
                    centroids.len() - 1
                }
            };
            let (sum, e) = &mut centroids[c];
            for k in 0..9 {
                sum[k] += v[k];
            }
            *e = if *e == 0.0 { p[8] } else { (*e + p[8]) / 2.0 };
            s.cluster = c as u8;
        }
        let mut section = vec![0u8; n];
        for (k, s) in sections.iter().enumerate() {
            section[s.start..s.end].iter_mut().for_each(|x| *x = k as u8);
        }
        let q = |v: &[f32]| -> Vec<u8> { v.iter().map(|x| if x.is_finite() { (x.clamp(0.0, 1.0) * 255.0).round() as u8 } else { 0 }).collect() };
        Form {
            hop: tl.hop,
            energy: q(&energy),
            arc: q(&arc),
            build: q(&build),
            bass: q(&bass),
            vocal: q(&vocal),
            pad: q(&pad),
            bands: (0..n).map(|i| std::array::from_fn(|b| if sharp[b][i].is_finite() { (sharp[b][i].clamp(0.0, 1.0) * 255.0).round() as u8 } else { 0 })).collect(),
            section,
            drops,
            sections,
            clusters: centroids.len().max(1) as u8,
        }
    }

    /// The shape at frame `i`.
    pub fn at(&self, i: usize) -> Option<Shape> {
        let f = |v: &Vec<u8>| v[i] as f32 / 255.0;
        (i < self.energy.len()).then(|| Shape {
            energy: f(&self.energy),
            arc: f(&self.arc),
            build: f(&self.build),
            bass: f(&self.bass),
            vocal: f(&self.vocal),
            pad: f(&self.pad),
            bands: self.bands[i].map(|b| b as f32 / 255.0),
            cluster: self.sections.get(self.section[i] as usize).map_or(0, |s| s.cluster),
            clusters: self.clusters,
        })
    }

    /// The shape `t` seconds into the song.
    pub fn at_time(&self, t: f64) -> Option<Shape> {
        if t < 0.0 {
            return None;
        }
        self.at((t / self.hop.max(1e-3) as f64) as usize)
    }

    /// A drop between `t0` and `t1` seconds (its time).
    pub fn drop_between(&self, t0: f64, t1: f64) -> Option<f64> {
        let hop = self.hop as f64;
        self.drops.iter().map(|&d| d as f64 * hop).find(|&t| t > t0 && t <= t1)
    }
}

/// The 5th and 97th percentiles of `values`, at least `LEAST_RANGE` apart.
fn range(values: impl Iterator<Item = u8>) -> (f32, f32) {
    let mut hist = [0u32; 256];
    let mut n = 0u32;
    for v in values {
        hist[v as usize] += 1;
        n += 1;
    }
    if n == 0 {
        return (0.0, 255.0);
    }
    let at = |p: f32| {
        let want = (p * n as f32) as u32;
        let mut seen = 0;
        for (v, &c) in hist.iter().enumerate() {
            seen += c;
            if seen > want {
                return v as f32;
            }
        }
        255.0
    };
    let (mut lo, mut hi) = (at(0.05), at(0.97));
    if hi - lo < LEAST_RANGE {
        let mid = (lo + hi) / 2.0;
        lo = (mid - LEAST_RANGE / 2.0).max(0.0);
        hi = lo + LEAST_RANGE;
    }
    (lo, hi)
}

/// `v` against the song's range (`lo..hi`), mixed with its absolute level as far as the
/// range isn't trusted yet.
fn mix(v: u8, lo: f32, hi: f32, trust: f32) -> f32 {
    let own = ((v as f32 - lo) / (hi - lo)).clamp(0.0, 1.0);
    own * trust + v as f32 / 255.0 * (1.0 - trust)
}

/// Two percentiles of finite `values` (0.5 if none).
fn percentiles(values: impl Iterator<Item = f32>, a: f32, b: f32) -> (f32, f32) {
    let mut v: Vec<f32> = values.filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return (0.5, 1.0);
    }
    v.sort_by(|x, y| x.total_cmp(y));
    let at = |p: f32| v[((p * (v.len() - 1) as f32) as usize).min(v.len() - 1)];
    (at(a), at(b))
}

/// The mean over `±r` frames of the known (finite) values; unknown stays unknown.
fn smooth(v: &[f32], r: usize) -> Vec<f32> {
    let n = v.len();
    let mut sum = vec![0.0f64; n + 1];
    let mut cnt = vec![0u32; n + 1];
    for i in 0..n {
        let ok = v[i].is_finite();
        sum[i + 1] = sum[i] + if ok { v[i] as f64 } else { 0.0 };
        cnt[i + 1] = cnt[i] + ok as u32;
    }
    (0..n)
        .map(|i| {
            if !v[i].is_finite() {
                return f32::NAN;
            }
            let (a, b) = (i.saturating_sub(r), (i + r + 1).min(n));
            let c = cnt[b] - cnt[a];
            (sum[b] - sum[a]) as f32 / c.max(1) as f32
        })
        .collect()
}

/// Spread over the song's own range again (smoothing narrows it), so its arc is bold.
fn stretch(v: &[f32], known: &[bool]) -> Vec<f32> {
    let (lo, hi) = percentiles(v.iter().zip(known).filter(|(_, k)| **k).map(|(x, _)| *x), 0.03, 0.98);
    let span = (hi - lo).max(0.15);
    v.iter().map(|x| ((x - lo) / span).clamp(0.0, 1.0)).collect()
}

fn cosine(a: &[f32; 9], b: &[f32; 9]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    dot / (norm(a) * norm(b)).max(1e-6)
}

fn norm(a: &[f32; 9]) -> f32 {
    a.iter().map(|x| x * x).sum::<f32>().sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orbits::analysis::HAT;

    /// A song in sections of `(seconds, loudness, bands, harmonic)`, frames of 20 ms.
    fn song(parts: &[(f64, u8, [u8; 6], u8)]) -> Timeline {
        let mut f = Vec::new();
        for (k, &(secs, loud, bands, harmonic)) in parts.iter().enumerate() {
            for i in 0..(secs / 0.02) as usize {
                let mut x = Frame { loud, slow: loud, bands, harmonic, percussive: 120, ..Default::default() };
                // A little life in it, the same everywhere.
                x.loud = loud.saturating_add(((i * 7919) % 9) as u8);
                if i == 0 && k > 0 {
                    x.boundary = 100;
                }
                if i % 25 == 12 {
                    x.hits[HAT] = 100;
                }
                f.push(x);
            }
        }
        let mut tl = Timeline::new(0.02);
        tl.put(0, &f);
        tl.end_at(f.len());
        tl
    }

    const VERSE: [u8; 6] = [90, 80, 160, 120, 60, 70];
    const CHORUS: [u8; 6] = [200, 190, 150, 200, 170, 180];

    #[test]
    fn a_quiet_song_has_its_own_arc_as_a_loud_one_does() {
        let shape = |base: u8| song(&[(20.0, base, VERSE, 120), (20.0, base + 25, CHORUS, 160), (20.0, base + 8, VERSE, 120)]);
        let (quiet, loud) = (Form::of(&shape(40)), Form::of(&shape(180)));
        for f in [&quiet, &loud] {
            let e = |t: f64| f.at_time(t).unwrap().energy;
            assert!(e(10.0) < 0.3 && e(30.0) > 0.8, "{} {}", e(10.0), e(30.0));
            assert!(f.at_time(10.0).unwrap().drive() < f.at_time(30.0).unwrap().drive() - 0.5);
        }
        // The same arc, whatever the level it was mastered at.
        for t in [5.0, 15.0, 25.0, 35.0, 50.0] {
            let (a, b) = (quiet.at_time(t).unwrap().energy, loud.at_time(t).unwrap().energy);
            assert!((a - b).abs() < 0.08, "at {t} s: {a} vs {b}");
        }
    }

    #[test]
    fn a_chorus_that_comes_back_has_the_same_look_and_the_verse_another() {
        let tl = song(&[(16.0, 90, VERSE, 120), (16.0, 140, CHORUS, 170), (16.0, 92, VERSE, 120), (16.0, 142, CHORUS, 170), (12.0, 60, [40, 40, 200, 90, 40, 40], 220)]);
        let f = Form::of(&tl);
        let looks: Vec<u8> = f.sections.iter().map(|s| s.cluster).collect();
        assert_eq!(looks.len(), 5, "{:?}", f.sections);
        assert_eq!(looks[0], looks[2], "{looks:?}");
        assert_eq!(looks[1], looks[3], "{looks:?}");
        assert_ne!(looks[0], looks[1], "{looks:?}");
        assert_ne!(looks[4], looks[0], "{looks:?}");
        assert_ne!(looks[4], looks[1], "{looks:?}");
        assert_eq!(f.at_time(20.0).unwrap().cluster, f.at_time(52.0).unwrap().cluster);
    }

    #[test]
    fn the_build_rises_towards_the_drop_and_the_drop_is_found_where_it_hits() {
        let tl = song(&[(24.0, 80, VERSE, 120), (8.0, 105, VERSE, 130), (24.0, 170, CHORUS, 160)]);
        let f = Form::of(&tl);
        assert_eq!(f.drops.len(), 1, "{:?}", f.drops);
        let at = f.drops[0] as f64 * 0.02;
        assert!((at - 32.0).abs() < 0.3, "the drop is found at {at:.2} s");
        let b = |t: f64| f.at_time(t).unwrap().build;
        assert!(b(31.5) > 0.7, "{}", b(31.5));
        assert!(b(31.5) > b(29.0) && b(29.0) > b(26.0) && b(26.0) > 0.0);
        assert_eq!(b(20.0), 0.0);
        assert_eq!(b(33.0), 0.0);
        assert!(f.drop_between(31.0, 33.0).is_some_and(|t| (t - at).abs() < 1e-3));
        // The drop starts a section.
        assert!(f.sections.iter().any(|s| s.start == f.drops[0]), "{:?}", f.sections);
    }

    #[test]
    fn the_voice_shows_where_it_sings_and_not_where_it_doesnt() {
        let mut tl = song(&[(30.0, 120, VERSE, 120)]);
        // Sung from 10 s to 20 s: sustained sound in the lead range.
        for i in 500..1000 {
            tl.frames[i].harmonic = 230;
            tl.frames[i].bands[LEAD] = 220;
        }
        let f = Form::of(&tl);
        let v = |t: f64| f.at_time(t).unwrap().vocal;
        assert!(v(15.0) > 0.8 && v(12.0) > 0.6, "{} {}", v(15.0), v(12.0));
        assert!(v(5.0) < 0.1 && v(25.0) < 0.1, "{} {}", v(5.0), v(25.0));
    }

    #[test]
    fn a_song_known_in_part_has_a_form_so_far() {
        let mut tl = song(&[(20.0, 90, VERSE, 120), (20.0, 160, CHORUS, 160)]);
        tl.ended = false;
        tl.known[1500..].iter_mut().for_each(|k| *k = false);
        let f = Form::of(&tl);
        assert!(f.at_time(5.0).is_some());
        assert_eq!(f.at_time(35.0).unwrap().energy, 0.0);
    }

    /// How long a whole song's form takes (`cargo test --release form_speed -- --ignored
    /// --nocapture`).
    #[test]
    #[ignore]
    fn form_speed() {
        let parts: Vec<(f64, u8, [u8; 6], u8)> = (0..16).map(|k| (15.0, if k % 2 == 0 { 90 } else { 160 }, if k % 2 == 0 { VERSE } else { CHORUS }, 140)).collect();
        let tl = song(&parts);
        let t = std::time::Instant::now();
        let f = Form::of(&tl);
        println!("the form of {:.0} s: {:.2} ms, {} sections, {} looks", tl.duration(), t.elapsed().as_secs_f64() * 1000.0, f.sections.len(), f.clusters);
    }
}
