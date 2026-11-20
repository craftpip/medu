//! Colours for the mini player, taken from the cover of what is playing.
//!
//! The cover is sampled into hue buckets; the strongest bucket (weighted by
//! saturation and brightness, so vivid areas beat large dull ones) gives the hue.
//! From it come two deep background tones that white text stays readable on, and
//! a bright accent for highlights. Grey covers get neutral greys.
use slint::{Color, Image, Rgba8Pixel, SharedPixelBuffer};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArtColors {
    /// Top of the background gradient (behind the cover).
    pub bg: Color,
    /// Bottom of the background gradient (behind the controls).
    pub deep: Color,
    /// A bright tone of the cover's main colour for highlights.
    pub accent: Color,
}

impl Default for ArtColors {
    fn default() -> Self {
        ArtColors { bg: hsv(25.0, 0.10, 0.25), deep: hsv(25.0, 0.10, 0.09), accent: hsv(40.0, 0.70, 0.96) }
    }
}

const BINS: usize = 24;

pub fn from_image(img: &Image) -> ArtColors {
    img.to_rgba8().map(|buf| from_pixels(&buf)).unwrap_or_default()
}

fn from_pixels(buf: &SharedPixelBuffer<Rgba8Pixel>) -> ArtColors {
    let (w, h) = (buf.width() as usize, buf.height() as usize);
    if w == 0 || h == 0 {
        return ArtColors::default();
    }
    let px = buf.as_slice();
    // About 64×64 samples whatever the cover's size.
    let step = (w.max(h) / 64).max(1);
    let mut weight = [0f32; BINS];
    let mut sum = [[0f32; 3]; BINS];
    let (mut all, mut all_n) = ([0f32; 3], 0f32);
    for y in (0..h).step_by(step) {
        for x in (0..w).step_by(step) {
            let p = px[y * w + x];
            if p.a < 128 {
                continue;
            }
            let rgb = [p.r as f32 / 255.0, p.g as f32 / 255.0, p.b as f32 / 255.0];
            for c in 0..3 {
                all[c] += rgb[c];
            }
            all_n += 1.0;
            let (hue, s, v) = to_hsv(rgb);
            if s < 0.15 || v < 0.08 {
                continue;
            }
            // Vivid, mid-bright pixels count most; near-white highlights little.
            let wgt = s * s * v * (1.0 - (v - 0.7).max(0.0));
            let bin = ((hue / 360.0 * BINS as f32) as usize).min(BINS - 1);
            weight[bin] += wgt;
            for c in 0..3 {
                sum[bin][c] += rgb[c] * wgt;
            }
        }
    }
    if all_n == 0.0 {
        return ArtColors::default();
    }
    // Neighbouring bins join in, so a hue split across a bin edge still wins.
    let (best, score) = (0..BINS)
        .map(|i| (i, weight[i] + 0.5 * (weight[(i + 1) % BINS] + weight[(i + BINS - 1) % BINS])))
        .fold((0, 0f32), |a, b| if b.1 > a.1 { b } else { a });
    let samples = all_n;
    if score / samples < 0.006 || weight[best] == 0.0 {
        // A grey cover: keep its overall lightness only.
        let (hue, s, _) = to_hsv([all[0] / samples, all[1] / samples, all[2] / samples]);
        let s = s.min(0.12);
        return ArtColors { bg: hsv(hue, s, 0.26), deep: hsv(hue, s, 0.08), accent: hsv(hue, s * 0.5, 0.94) };
    }
    let w = weight[best];
    let (hue, s, _) = to_hsv([sum[best][0] / w, sum[best][1] / w, sum[best][2] / w]);
    ArtColors {
        bg: hsv(hue, (s * 0.85).clamp(0.30, 0.75), 0.42),
        deep: hsv(hue, (s * 0.80).clamp(0.30, 0.70), 0.10),
        accent: hsv(hue, s.clamp(0.40, 0.80), 0.97),
    }
}

fn to_hsv([r, g, b]: [f32; 3]) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let hue = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (hue, if max == 0.0 { 0.0 } else { d / max }, max)
}

fn hsv(hue: f32, s: f32, v: f32) -> Color {
    let c = v * s;
    let x = c * (1.0 - ((hue / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match (hue.rem_euclid(360.0) / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let to = |f: f32| ((f + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    Color::from_rgb_u8(to(r), to(g), to(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(r: u8, g: u8, b: u8) -> SharedPixelBuffer<Rgba8Pixel> {
        let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(32, 32);
        for p in buf.make_mut_slice() {
            *p = Rgba8Pixel { r, g, b, a: 255 };
        }
        buf
    }

    #[test]
    fn red_cover_gives_red_tones() {
        let c = from_pixels(&solid(200, 30, 30));
        assert!(c.accent.red() > 200 && c.accent.green() < 120);
        assert!(c.bg.red() > c.bg.green() && c.bg.red() > c.bg.blue());
        assert!(c.deep.red() < 40);
    }

    #[test]
    fn grey_cover_stays_neutral() {
        let c = from_pixels(&solid(128, 128, 128));
        let spread = |c: Color| c.red().max(c.green()).max(c.blue()) - c.red().min(c.green()).min(c.blue());
        assert!(spread(c.bg) < 12 && spread(c.accent) < 20);
    }

    #[test]
    fn small_vivid_area_beats_large_dull_one() {
        let mut buf = solid(110, 100, 90);
        for (i, p) in buf.make_mut_slice().iter_mut().enumerate() {
            if i % 32 < 8 {
                *p = Rgba8Pixel { r: 20, g: 90, b: 230, a: 255 };
            }
        }
        let c = from_pixels(&buf);
        assert!(c.accent.blue() > c.accent.red());
    }
}
