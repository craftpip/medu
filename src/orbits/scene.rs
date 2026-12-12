//! The Orbits picture: levels of orbits flying towards the viewer, lit by the music.
//!
//! Based on AudiOrbits by Hexxon (GPLv3): its camera, level layout, speeds and colour maths
//! (js/audiOrbits.js, animateFrame), drawn here on the CPU: each subset is a flat plane of
//! points at one depth, so its fog, point size and colour are worked out once and each point
//! is only turned, projected and added into the picture as a soft dot.

use super::gen::{self, Rng, SCALE};
use super::spectrum::{Spectrum, BANDS};

pub const LEVELS: usize = 6;
pub const SUBSETS: usize = 12;
/// Points in a subset (AudiOrbits draws 4096 on a GPU; this is drawn on the CPU).
pub const POINTS: usize = 1024;
const LEVEL_DEPTH: f32 = 1200.0;
const SUBSET_DIST: f32 = LEVEL_DEPTH / SUBSETS as f32;
const CAM_Z: f32 = SCALE / 2.0;
const FAR: f32 = 3.0 * SCALE;
/// Vertical field of view, degrees.
const FOV: f32 = 70.0;
/// Exponential-squared fog to black (its `fog_thickness` 3).
const FOG: f32 = 3.0 / 10_000.0;
/// Point size at one unit away, in fractions of half the picture's height (`texture_size` 6).
const POINT_SIZE: f32 = 6.0;
/// Settings from AudiOrbits' defaults.
const ZOOM: f32 = 1.0;
const AUDIO_ZOOM: f32 = 2.0;
const AUDIO_MULTIPLIER: f32 = 35.0;
const SPEED_SMOOTHING: f32 = 0.65;
/// Turning, radians a second: AudiOrbits stands still by default; a slow turn suits a small window.
const TURN: f32 = 0.012;
const MIN_SAT: f32 = 0.05;
const MIN_BRI: f32 = 0.10;
const DEF_SAT: f32 = 0.90;
const DEF_BRI: f32 = 0.60;
/// Seizure safety: the most a subset's lightness may change in a second, and its hue.
const MAX_LIGHT_RATE: f32 = 0.9;
const MAX_SAT_RATE: f32 = 1.5;
const MAX_HUE_RATE: f32 = 0.25;
/// How bright one point is at full lightness, before fog (1.0 = white in one pass).
const POINT_GAIN: f32 = 0.9;
/// However bright it is set, no subset goes past this lightness.
const MAX_LIGHT: f32 = 0.8;
/// Rainbow colours drift round this much a second (AudiOrbits' `color_fade_speed` 2).
const RAINBOW_DRIFT: f32 = 0.03;

/// Colours, 0..1.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rgb(pub f32, pub f32, pub f32);

/// Where the colours come from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Colors {
    /// The cover's accent and backdrop colours (the default).
    Cover,
    /// Every hue, drifting slowly round (AudiOrbits' own default).
    Rainbow,
    /// One hue throughout.
    One(Rgb),
}

/// The listener's choices (Settings → Interface → Orbits). The defaults are the look it has
/// always had; none of them loosens the limits on how fast brightness may change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub colors: Colors,
    /// How strongly it answers the music: a multiplier on AudiOrbits' audio multiplier.
    pub reaction: f32,
    /// Lightness of the points, quiet or not.
    pub brightness: f32,
    /// How fast it flies in.
    pub speed: f32,
    /// How fast it turns; 0 is still.
    pub rotation: f32,
    pub glow: bool,
    /// Points in each subset.
    pub points: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { colors: Colors::Cover, reaction: 1.0, brightness: 1.0, speed: 1.0, rotation: 1.0, glow: true, points: POINTS }
    }
}

/// What the picture is drawn from each frame.
pub struct Input<'a> {
    pub playing: bool,
    /// The newest samples from the tap and their rate, when there are new ones.
    pub samples: Option<(&'a [f32], u32)>,
    /// The cover's colours (the player's art-accent, art-bg and art-deep).
    pub accent: Rgb,
    pub bg: Rgb,
    pub deep: Rgb,
}

struct Child {
    level: usize,
    subset: usize,
    z: f32,
    points: Vec<[f32; 2]>,
    /// Bumped whenever `points` change (for the GPU's copy of them).
    gen: u64,
    hue: f32,
    sat: f32,
    light: f32,
}

pub struct Scene {
    /// Different for every scene made, so a copy of its points knows when it is another's.
    epoch: u64,
    settings: Settings,
    rng: Rng,
    children: Vec<Child>,
    /// Each level's next shapes, taken up subset by subset as they go round to the back.
    next: Vec<Vec<[f32; 2]>>,
    move_backs: [usize; LEVELS],
    spectrum: Spectrum,
    speed: f32,
    turn: f32,
    /// Each subset's hue from the cover's colours, gliding when the song changes.
    hues: [f32; SUBSETS],
    hue_targets: [f32; SUBSETS],
    palette_from: Option<(Rgb, Rgb, Colors)>,
    /// The backdrop, gliding with the cover too.
    top: Rgb,
    bottom: Rgb,
    acc: Vec<u16>,
    lut: Box<[u8; LUT]>,
    glow: Vec<f32>,
    glow_w: usize,
    scratch: Vec<f32>,
    up0: Vec<i32>,
    up1: Vec<i32>,
    layers: Vec<Layer>,
}

/// The glow's strength. It is worked out on a grid of cells `glow_cell` pixels wide (4 at the
/// reference height), so it spreads as far across the picture at any size.
pub const BLOOM: f32 = 2.5;
/// The height the look was set at; at other sizes points and glow scale with it, keeping the
/// same light per area of the picture (only sharper when larger).
pub const H_REF: f32 = 600.0;
/// Soft clip: shown = 1 - exp(-SOFT_CLIP * light).
pub const SOFT_CLIP: f32 = 1.1;

/// The glow's cell size for a picture `h` pixels high.
pub fn glow_cell(h: usize) -> usize {
    ((4.0 * h as f32 / H_REF).round() as usize).max(2)
}

/// One subset as it is drawn: how its points are turned and projected, and how each lights the
/// picture. `col` is in accumulation units (`ONE` is white): a small dot's whole light, spread
/// over the four pixels it falls between, or a round dot's light at its middle.
#[derive(Clone, Copy, Debug)]
pub struct Layer {
    pub child: usize,
    pub kc: f32,
    pub ks: f32,
    pub radius: f32,
    pub small: bool,
    pub col: [f32; 3],
}

/// Entries in the soft-clip table: one for every 16 steps of the accumulation buffer.
const LUT: usize = 4096;

/// Fixed point in the accumulation buffer: this much is full brightness.
pub const ONE: f32 = 1024.0;

impl Scene {
    #[cfg(test)]
    pub fn new(seed: u64) -> Scene {
        Scene::with(seed, Settings::default())
    }

    pub fn with(seed: u64, settings: Settings) -> Scene {
        let points = settings.points.max(1);
        let settings = Settings { points, ..settings };
        let mut rng = Rng::new(seed);
        let mut level = Vec::new();
        let mut children = Vec::with_capacity(LEVELS * SUBSETS);
        let mut next = Vec::with_capacity(LEVELS);
        for k in 0..LEVELS {
            gen::level(&mut rng, SUBSETS, points, &mut level);
            for s in 0..SUBSETS {
                // AudiOrbits' "level shifting": odd levels sit between the even ones' subsets.
                let mut z = -LEVEL_DEPTH * k as f32 - s as f32 * SUBSET_DIST * 2.0 + CAM_Z;
                if k % 2 == 1 {
                    z -= SUBSET_DIST;
                }
                children.push(Child { level: k, subset: s, z, gen: 0, points: level[s * points..(s + 1) * points].to_vec(), hue: 0.0, sat: DEF_SAT, light: 0.0 });
            }
            let mut pending = Vec::new();
            gen::level(&mut rng, SUBSETS, points, &mut pending);
            next.push(pending);
        }
        // Soft clip: lots of points on one pixel go towards white, never past it.
        let mut lut = Box::new([0u8; LUT]);
        for (i, l) in lut.iter_mut().enumerate() {
            let v = (i << 4) as f32 / ONE;
            *l = (255.0 * (1.0 - (-SOFT_CLIP * v).exp())).round() as u8;
        }
        let mut hues = [0.0; SUBSETS];
        for (s, h) in hues.iter_mut().enumerate() {
            *h = rng.next() * 0.1 + s as f32 / SUBSETS as f32 * 0.2;
        }
        static EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Scene {
            epoch: EPOCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            settings,
            rng,
            children,
            next,
            move_backs: [0; LEVELS],
            spectrum: Spectrum::new(48_000),
            speed: ZOOM / 1.5,
            turn: -std::f32::consts::FRAC_PI_4,
            hues,
            hue_targets: hues,
            palette_from: None,
            top: Rgb::default(),
            bottom: Rgb::default(),
            acc: Vec::new(),
            lut,
            glow: Vec::new(),
            glow_w: 0,
            scratch: Vec::new(),
            up0: Vec::new(),
            up1: Vec::new(),
            layers: Vec::new(),
        }
    }

    /// Take up new settings. Only a change of detail makes new orbits; the rest applies as it goes.
    pub fn set_settings(&mut self, settings: Settings) {
        let settings = Settings { points: settings.points.max(1), ..settings };
        if settings == self.settings {
            return;
        }
        if settings.points != self.settings.points {
            let seed = (self.rng.next() as f64 * u32::MAX as f64) as u64;
            let mut fresh = Scene::with(seed, settings);
            fresh.speed = self.speed;
            fresh.turn = self.turn;
            fresh.hues = self.hues;
            fresh.top = self.top;
            fresh.bottom = self.bottom;
            fresh.spectrum = std::mem::replace(&mut self.spectrum, Spectrum::new(48_000));
            *self = fresh;
        } else {
            self.settings = settings;
            // The colours are worked out again on the next step.
            self.palette_from = None;
        }
    }

    /// Move on by `dt` seconds.
    pub fn step(&mut self, dt: f32, input: &Input) {
        let dt = dt.clamp(0.001, 0.25);
        let delta = dt * 60.0;
        match input.samples {
            Some((samples, rate)) if input.playing => self.spectrum.update(samples, rate, dt),
            _ => self.spectrum.quiet(dt),
        }
        let has_audio = input.playing && !self.spectrum.silent;
        self.palette(input, dt);

        // Speed: AudiOrbits' formula, per 1/60 s, eased (so pausing slows to a drift).
        let set = self.settings;
        let flmult = (15.0 + AUDIO_MULTIPLIER) * 0.02 * set.reaction.clamp(0.0, 4.0);
        let boost = self.spectrum.intensity * flmult;
        let mut v = ZOOM / 1.5;
        if has_audio {
            v += AUDIO_ZOOM / 3.0 + ZOOM * boost * 0.01 + boost * AUDIO_ZOOM * 0.03;
        }
        v *= set.speed.clamp(0.0, 5.0);
        let keep = SPEED_SMOOTHING.powf(delta);
        self.speed = v - (v - self.speed) * keep;
        let travel = self.speed * delta;
        self.turn -= TURN * set.rotation.clamp(0.0, 10.0) * dt;
        let bright = set.brightness.clamp(0.0, 2.0);
        let points = set.points;

        let step = (LEVELS as f32 * LEVEL_DEPTH * 1.2) / BANDS as f32;
        let max = self.spectrum.max.max(1e-3);
        let Scene { children, next, move_backs, rng, hues, spectrum, .. } = self;
        for c in children.iter_mut() {
            c.z += travel;
            if c.z > CAM_Z {
                // Past the viewer: round to the back, with its level's next shape.
                c.z -= LEVELS as f32 * LEVEL_DEPTH;
                let (k, s) = (c.level, c.subset);
                c.points.copy_from_slice(&next[k][s * points..(s + 1) * points]);
                c.gen += 1;
                move_backs[k] += 1;
                if move_backs[k] == SUBSETS {
                    move_backs[k] = 0;
                    gen::level(rng, SUBSETS, points, &mut next[k]);
                }
            }
            let base = hues[c.subset];
            let (hue, sat, light) = if has_audio {
                // The band for this depth: nearer is lower.
                let band = (((CAM_Z - c.z) / step).round() as isize + 2).clamp(0, BANDS as isize - 1) as usize;
                let f = spectrum.data[band];
                let lvl = (f * flmult / 3.0) / max;
                (base + lvl * 0.25, (MIN_SAT + lvl + lvl * boost * 0.07).clamp(0.0, 1.0), ((MIN_BRI + lvl + lvl * boost * 0.01).min(0.7) * bright).min(MAX_LIGHT))
            } else {
                (base, DEF_SAT, (DEF_BRI * bright).min(MAX_LIGHT))
            };
            c.hue = towards_hue(c.hue, hue, MAX_HUE_RATE * dt);
            c.sat = towards(c.sat, sat, MAX_SAT_RATE * dt);
            c.light = towards(c.light, light, MAX_LIGHT_RATE * dt);
        }
    }

    /// The subsets' hues come from the cover's accent and backdrop colours, and glide to the
    /// next cover's.
    fn palette(&mut self, input: &Input, dt: f32) {
        let colors = self.settings.colors;
        if self.palette_from != Some((input.accent, input.bg, colors)) {
            self.palette_from = Some((input.accent, input.bg, colors));
            let (ha, sa, _) = hsl(input.accent);
            let (hb, sb, _) = hsl(input.bg);
            for s in 0..SUBSETS {
                let t = s as f32 / SUBSETS as f32;
                self.hue_targets[s] = match colors {
                    Colors::Rainbow => self.rng.next(),
                    Colors::One(c) => hsl(c).0,
                    // A grey cover has no hue to give: a gentle spread of cool tones.
                    Colors::Cover if sa < 0.12 => (0.55 + t * 0.25).fract(),
                    Colors::Cover => {
                        // From the accent towards the backdrop's hue, never all one colour.
                        let mut range = hue_diff(ha, if sb < 0.12 { ha + 0.15 } else { hb });
                        if range.abs() < 0.08 {
                            range = 0.12_f32.copysign(if range == 0.0 { 1.0 } else { range });
                        }
                        (ha + t * range).rem_euclid(1.0)
                    }
                };
            }
        }
        if colors == Colors::Rainbow {
            for h in self.hue_targets.iter_mut() {
                *h = (*h + RAINBOW_DRIFT * dt).rem_euclid(1.0);
            }
        }
        for s in 0..SUBSETS {
            self.hues[s] = towards_hue(self.hues[s], self.hue_targets[s], 0.3 * dt);
        }
        let k = 1.0 - (-dt * 1.5).exp();
        let mix = |a: Rgb, b: Rgb| Rgb(a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k, a.2 + (b.2 - a.2) * k);
        self.top = mix(self.top, scale(input.bg, 0.30));
        self.bottom = mix(self.bottom, scale(input.deep, 0.45));
    }

    /// The subsets to draw on a picture `h` pixels high, nearest last.
    pub fn layers_into(&self, h: usize, out: &mut Vec<Layer>) {
        out.clear();
        let scale = h as f32 / H_REF;
        let half_h = h as f32 / 2.0;
        let focal = half_h / (FOV.to_radians() / 2.0).tan();
        let max_radius = (h as f32 * 0.012).max(2.0 * scale);
        let (sin, cos) = self.turn.sin_cos();
        for (i, c) in self.children.iter().enumerate() {
            let d = CAM_Z - c.z;
            if !(1.0..FAR).contains(&d) {
                continue;
            }
            let fog = (-(FOG * d) * (FOG * d)).exp();
            // Sized and lit as at the reference height...
            let size_ref = POINT_SIZE * (H_REF / 2.0) / d;
            let radius_ref = (size_ref * 0.5).min(H_REF * 0.012);
            // Far points are smaller than a pixel: they give less light.
            let energy = fog * POINT_GAIN * size_ref.min(1.5) / 1.5 * ONE;
            if energy < 1.0 {
                continue;
            }
            let total_ref = if radius_ref <= 1.0 { energy } else { energy * kernel_area(radius_ref) };
            // ...then drawn at this size with the same light per area of the picture.
            let radius = (radius_ref * scale).min(max_radius);
            let total = total_ref * scale * scale;
            let small = radius <= 1.0;
            let light = if small { total } else { total / kernel_area(radius) };
            let rgb = hsl_to_rgb(c.hue, c.sat, c.light);
            let k = focal / d;
            out.push(Layer { child: i, kc: k * cos, ks: k * sin, radius, small, col: [rgb.0 * light, rgb.1 * light, rgb.2 * light] });
        }
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// How many subsets there are, and points in each.
    pub fn shape(&self) -> (usize, usize) {
        (self.children.len(), self.settings.points)
    }

    /// Subset `i`'s points, and their version.
    pub fn points(&self, i: usize) -> (&[[f32; 2]], u64) {
        let c = &self.children[i];
        (&c.points, c.gen)
    }

    /// The backdrop's colours, top and bottom.
    pub fn backdrop(&self) -> (Rgb, Rgb) {
        (self.top, self.bottom)
    }

    pub fn glow(&self) -> bool {
        self.settings.glow
    }

    /// Draw into `out`, RGBA, `w` × `h`.
    pub fn draw(&mut self, out: &mut [u8], w: usize, h: usize) {
        if w < 2 || h < 2 || out.len() < w * h * 4 {
            return;
        }
        self.acc.clear();
        self.acc.resize(w * h * 3, 0);
        let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
        let (wf, hf) = (w as f32 - 1.0, h as f32 - 1.0);
        let mut layers = std::mem::take(&mut self.layers);
        self.layers_into(h, &mut layers);
        for layer in &layers {
            let c = &self.children[layer.child];
            let (col, kc, ks, radius) = (layer.col, layer.kc, layer.ks, layer.radius);
            if layer.small {
                // A dot of about a pixel, spread over the four it falls between.
                for p in &c.points {
                    let sx = cx + p[0] * kc - p[1] * ks;
                    let sy = cy - (p[0] * ks + p[1] * kc);
                    if !(0.0..wf).contains(&sx) || !(0.0..hf).contains(&sy) {
                        continue;
                    }
                    let (x0, y0) = (sx as usize, sy as usize);
                    let (fx, fy) = (sx - x0 as f32, sy - y0 as f32);
                    let i = (y0 * w + x0) * 3;
                    add(&mut self.acc, i, &col, (1.0 - fx) * (1.0 - fy));
                    add(&mut self.acc, i + 3, &col, fx * (1.0 - fy));
                    add(&mut self.acc, i + w * 3, &col, (1.0 - fx) * fy);
                    add(&mut self.acc, i + w * 3 + 3, &col, fx * fy);
                }
            } else {
                // A soft round dot, brightest in the middle.
                let r = radius.ceil() as isize;
                let mut kernel = [(0isize, 0isize, 0f32); 2601];
                let mut n = 0;
                for dy in -r..=r {
                    for dx in -r..=r {
                        let q = (dx * dx + dy * dy) as f32 / (radius * radius);
                        if q < 1.0 && n < kernel.len() {
                            kernel[n] = (dx, dy, (1.0 - q) * (1.0 - q));
                            n += 1;
                        }
                    }
                }
                let kernel = &kernel[..n];
                let (lo_x, hi_x, lo_y, hi_y) = (r as f32, wf - r as f32, r as f32, hf - r as f32);
                for p in &c.points {
                    let sx = cx + p[0] * kc - p[1] * ks;
                    let sy = cy - (p[0] * ks + p[1] * kc);
                    if !(lo_x..hi_x).contains(&sx) || !(lo_y..hi_y).contains(&sy) {
                        continue;
                    }
                    let (x0, y0) = (sx.round() as isize, sy.round() as isize);
                    for &(dx, dy, wgt) in kernel {
                        let i = (((y0 + dy) as usize) * w + (x0 + dx) as usize) * 3;
                        add(&mut self.acc, i, &col, wgt);
                    }
                }
            }
        }
        self.layers = layers;
        self.bloom(w, h);
        let (gw, g) = (self.glow_w, glow_cell(h) as f32);
        // Each glow row widened to the picture's width (bilinear across), two at a time.
        let cols: Vec<(usize, f32)> = (0..w)
            .map(|x| {
                let gx = ((x as f32 + 0.5) / g - 0.5).max(0.0);
                (gx as usize * 3, gx.fract())
            })
            .collect();
        let widen = |glow: &[f32], gy: usize, out: &mut Vec<i32>| {
            out.clear();
            let r = &glow[gy * gw * 3..(gy + 1) * gw * 3];
            for &(i, fx) in &cols {
                out.push((r[i] + (r[i + 3] - r[i]) * fx) as i32);
                out.push((r[i + 1] + (r[i + 4] - r[i + 1]) * fx) as i32);
                out.push((r[i + 2] + (r[i + 5] - r[i + 2]) * fx) as i32);
            }
        };
        let (mut up0, mut up1) = (std::mem::take(&mut self.up0), std::mem::take(&mut self.up1));
        // The glow row `up0` holds (`up1` the next), none yet.
        let mut have: Option<usize> = None;
        // The backdrop, top to bottom, with the light and its glow added on.
        for y in 0..h {
            let t = y as f32 / hf;
            let bg = [
                ((self.top.0 + (self.bottom.0 - self.top.0) * t) * 255.0 + 0.5) as u16,
                ((self.top.1 + (self.bottom.1 - self.top.1) * t) * 255.0 + 0.5) as u16,
                ((self.top.2 + (self.bottom.2 - self.top.2) * t) * 255.0 + 0.5) as u16,
            ];
            let gy = ((y as f32 + 0.5) / g - 0.5).max(0.0);
            let (g0, fy) = (gy as usize, (gy.fract() * 256.0) as i32);
            if have != Some(g0) {
                if have.map(|h| h + 1) == Some(g0) {
                    std::mem::swap(&mut up0, &mut up1);
                } else {
                    widen(&self.glow, g0, &mut up0);
                }
                widen(&self.glow, g0 + 1, &mut up1);
                have = Some(g0);
            }
            let row = &self.acc[y * w * 3..(y + 1) * w * 3];
            let px = &mut out[y * w * 4..(y + 1) * w * 4];
            let lut: &[u8; LUT] = &self.lut;
            for (((a, o), u0), u1) in row.chunks_exact(3).zip(px.chunks_exact_mut(4)).zip(up0.chunks_exact(3)).zip(up1.chunks_exact(3)) {
                for c in 0..3 {
                    let v = (a[c] as i32 + u0[c] + (((u1[c] - u0[c]) * fy) >> 8)).clamp(0, 65535) as usize;
                    // Rounded to the nearest step, as the GPU (which has none) would.
                    o[c] = (bg[c] + lut[((v + 8) >> 4).min(LUT - 1)] as u16).min(255) as u8;
                }
                o[3] = 255;
            }
        }
        self.up0 = up0;
        self.up1 = up1;
    }

    /// A soft glow around the light: the picture at a quarter of its size, blurred.
    fn bloom(&mut self, w: usize, h: usize) {
        let cell = glow_cell(h);
        let (gw, gh) = (w / cell + 2, h / cell + 2);
        self.glow_w = gw;
        self.glow.clear();
        self.glow.resize(gw * gh * 3, 0.0);
        if !self.settings.glow {
            return;
        }
        for y in 0..h {
            let gy = y / cell;
            let row = &self.acc[y * w * 3..(y + 1) * w * 3];
            let dst = &mut self.glow[gy * gw * 3..(gy + 1) * gw * 3];
            for (block, d) in row.chunks(cell * 3).zip(dst.chunks_exact_mut(3)) {
                for p in block.chunks_exact(3) {
                    d[0] += p[0] as f32;
                    d[1] += p[1] as f32;
                    d[2] += p[2] as f32;
                }
            }
        }
        // Box blur, across then down, twice: about a gaussian.
        let k = BLOOM / (cell * cell) as f32 / 81.0;
        self.scratch.clear();
        self.scratch.resize(self.glow.len(), 0.0);
        let stride = gw * 3;
        for _ in 0..2 {
            for y in 0..gh {
                let src = &self.glow[y * stride..(y + 1) * stride];
                let dst = &mut self.scratch[y * stride..(y + 1) * stride];
                for i in 0..stride {
                    let left = if i >= 3 { src[i - 3] } else { 0.0 };
                    let right = if i + 3 < stride { src[i + 3] } else { 0.0 };
                    dst[i] = left + src[i] + right;
                }
            }
            for y in 0..gh {
                for i in 0..stride {
                    let up = if y > 0 { self.scratch[(y - 1) * stride + i] } else { 0.0 };
                    let down = if y + 1 < gh { self.scratch[(y + 1) * stride + i] } else { 0.0 };
                    self.glow[y * stride + i] = up + self.scratch[y * stride + i] + down;
                }
            }
        }
        for v in self.glow.iter_mut() {
            *v *= k;
        }
    }
}

/// The light of a soft round dot of `radius` with 1 at its middle: ∫(1 - r²/R²)² dA = πR²/3.
fn kernel_area(radius: f32) -> f32 {
    std::f32::consts::PI * radius * radius / 3.0
}

#[inline]
fn add(acc: &mut [u16], i: usize, col: &[f32; 3], w: f32) {
    acc[i] = acc[i].saturating_add((col[0] * w + 0.5) as u16);
    acc[i + 1] = acc[i + 1].saturating_add((col[1] * w + 0.5) as u16);
    acc[i + 2] = acc[i + 2].saturating_add((col[2] * w + 0.5) as u16);
}

fn scale(c: Rgb, k: f32) -> Rgb {
    Rgb(c.0 * k, c.1 * k, c.2 * k)
}

fn towards(from: f32, to: f32, most: f32) -> f32 {
    from + (to - from).clamp(-most, most)
}

/// The shorter way round from hue `a` to hue `b` (-0.5..0.5).
fn hue_diff(a: f32, b: f32) -> f32 {
    (b - a + 0.5).rem_euclid(1.0) - 0.5
}

fn towards_hue(from: f32, to: f32, most: f32) -> f32 {
    (from + hue_diff(from, to).clamp(-most, most)).rem_euclid(1.0)
}

pub fn hsl(c: Rgb) -> (f32, f32, f32) {
    let (r, g, b) = (c.0, c.1, c.2);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d < 1e-6 {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, s, l)
}

pub fn hsl_to_rgb(h: f32, s: f32, l: f32) -> Rgb {
    if s <= 0.0 {
        return Rgb(l, l, l);
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let f = |t: f32| {
        let t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    Rgb(f(h + 1.0 / 3.0), f(h), f(h - 1.0 / 3.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(playing: bool, samples: Option<(&[f32], u32)>) -> Input<'_> {
        Input { playing, samples, accent: Rgb(0.9, 0.4, 0.1), bg: Rgb(0.2, 0.3, 0.6), deep: Rgb(0.05, 0.05, 0.1) }
    }

    fn music(t: usize) -> Vec<f32> {
        (0..super::super::spectrum::N)
            .map(|i| {
                let x = (t * 1600 + i) as f32 / 48_000.0;
                let kick = if (x * 2.0).fract() < 0.1 { 0.8 } else { 0.0 };
                0.3 * (2.0 * std::f32::consts::PI * 110.0 * x).sin() * (1.0 + kick)
                    + 0.1 * (2.0 * std::f32::consts::PI * 2500.0 * x).sin()
            })
            .collect()
    }

    #[test]
    fn hsl_round_trips() {
        for c in [Rgb(0.9, 0.4, 0.1), Rgb(0.2, 0.3, 0.6), Rgb(0.5, 0.5, 0.5), Rgb(0.1, 0.8, 0.3)] {
            let (h, s, l) = hsl(c);
            let back = hsl_to_rgb(h, s, l);
            assert!((back.0 - c.0).abs() < 1e-4 && (back.1 - c.1).abs() < 1e-4 && (back.2 - c.2).abs() < 1e-4, "{c:?} -> {back:?}");
        }
    }

    #[test]
    fn the_same_seed_draws_the_same_picture() {
        let draw = |seed| {
            let mut s = Scene::new(seed);
            let mut out = vec![0u8; 64 * 48 * 4];
            for _ in 0..10 {
                s.step(1.0 / 30.0, &input(false, None));
            }
            s.draw(&mut out, 64, 48);
            out
        };
        assert_eq!(draw(3), draw(3));
        assert_ne!(draw(3), draw(4));
    }

    #[test]
    fn brightness_never_flashes() {
        // Seizure safety: however the music jumps, no subset's lightness moves faster than the limit.
        let mut s = Scene::new(1);
        let loud: Vec<f32> = music(0);
        let silent = vec![0.0; super::super::spectrum::N];
        let dt = 1.0 / 60.0;
        for t in 0..600 {
            let before: Vec<f32> = s.children.iter().map(|c| c.light).collect();
            let samples: &[f32] = if (t / 3) % 2 == 0 { &loud } else { &silent };
            s.step(dt, &input(true, Some((samples, 48_000))));
            for (c, b) in s.children.iter().zip(before) {
                assert!((c.light - b).abs() <= MAX_LIGHT_RATE * dt + 1e-5);
            }
        }
    }

    #[test]
    fn paused_it_drifts_slowly_at_the_resting_brightness() {
        let mut s = Scene::new(2);
        let loud = music(0);
        for _ in 0..120 {
            s.step(1.0 / 30.0, &input(true, Some((&loud, 48_000))));
        }
        let playing_speed = s.speed;
        for _ in 0..300 {
            s.step(1.0 / 30.0, &input(false, None));
        }
        assert!(s.speed < playing_speed, "{} vs {playing_speed}", s.speed);
        assert!((s.speed - ZOOM / 1.5).abs() < 0.01, "still moves, gently: {}", s.speed);
        assert!(s.children.iter().all(|c| (c.light - DEF_BRI).abs() < 0.01 && (c.sat - DEF_SAT).abs() < 0.01));
    }

    #[test]
    fn levels_come_round_again_with_new_shapes() {
        let mut s = Scene::new(5);
        let first = s.children[0].points.clone();
        // Long enough for every subset to pass the viewer.
        for _ in 0..(60 * 120) {
            s.step(1.0 / 30.0, &input(false, None));
        }
        assert_ne!(s.children[0].points, first);
        assert!(s.children.iter().all(|c| c.z <= CAM_Z && c.z > CAM_Z - LEVELS as f32 * LEVEL_DEPTH - 1.0));
    }

    /// The cost of a frame at the sizes the show is seen at. Run with
    /// `cargo test --release orbits_frame_cost -- --ignored --nocapture`; MEDU_ORBITS_PNG=dir also
    /// writes each size's picture there.
    #[test]
    #[ignore]
    fn orbits_frame_cost() {
        // 2880 × 1800 (a Retina screen) as the CPU first draws it, and whole.
        let retina = super::super::render_size(2880, 1800, super::super::MAX_PIXELS);
        for &(w, h) in &[(400usize, 400usize), (620, 740), (retina.0 as usize, retina.1 as usize), (1920, 1080), (2880, 1800)] {
            let mut s = Scene::new(9);
            let mut out = vec![0u8; w * h * 4];
            let loud = music(0);
            for t in 0..300 {
                let m = music(t);
                s.step(1.0 / 30.0, &input(true, Some((if t % 2 == 0 { &m } else { &loud }, 48_000))));
            }
            let frames = 200;
            let start = std::time::Instant::now();
            for t in 0..frames {
                let m = music(t);
                s.step(1.0 / 30.0, &input(true, Some((&m, 48_000))));
                s.draw(&mut out, w, h);
            }
            let ms = start.elapsed().as_secs_f64() * 1000.0 / frames as f64;
            println!("orbits {w}x{h}: {ms:.2} ms a frame (step + draw)");
            if let Some(dir) = std::env::var_os("MEDU_ORBITS_PNG") {
                let img = image::RgbaImage::from_raw(w as u32, h as u32, out.clone()).unwrap();
                img.save(std::path::Path::new(&dir).join(format!("orbits-{w}x{h}.png"))).unwrap();
                // And paused a while later.
                for _ in 0..150 {
                    s.step(1.0 / 30.0, &input(false, None));
                }
                s.draw(&mut out, w, h);
                let img = image::RgbaImage::from_raw(w as u32, h as u32, out.clone()).unwrap();
                img.save(std::path::Path::new(&dir).join(format!("orbits-{w}x{h}-paused.png"))).unwrap();
            }
        }
    }
}

#[cfg(test)]
mod settings_tests {
    use super::*;

    fn input(playing: bool, samples: Option<(&[f32], u32)>) -> Input<'_> {
        Input { playing, samples, accent: Rgb(0.9, 0.4, 0.1), bg: Rgb(0.2, 0.3, 0.6), deep: Rgb(0.05, 0.05, 0.1) }
    }

    #[test]
    fn only_a_change_of_detail_makes_new_orbits() {
        let mut s = Scene::new(4);
        let before = s.children[3].points.clone();
        s.set_settings(Settings { speed: 2.0, rotation: 0.0, glow: false, colors: Colors::Rainbow, ..Settings::default() });
        assert_eq!(s.children[3].points, before);
        s.set_settings(Settings { points: 512, ..s.settings });
        assert!(s.children.iter().all(|c| c.points.len() == 512));
        assert_eq!(s.settings.speed, 2.0);
        s.step(1.0 / 60.0, &input(false, None));
    }

    #[test]
    fn no_setting_loosens_the_flash_limits() {
        let mut s = Scene::with(6, Settings { reaction: 4.0, brightness: 2.0, speed: 3.0, ..Settings::default() });
        let n = super::super::spectrum::N;
        let loud: Vec<f32> = (0..n).map(|i| 0.9 * (i as f32 * 0.05).sin()).collect();
        let silent = vec![0.0; n];
        let dt = 1.0 / 120.0;
        for t in 0..1200 {
            let before: Vec<f32> = s.children.iter().map(|c| c.light).collect();
            let samples: &[f32] = if (t / 2) % 2 == 0 { &loud } else { &silent };
            s.step(dt, &input(true, Some((samples, 48_000))));
            for (c, b) in s.children.iter().zip(before) {
                assert!((c.light - b).abs() <= MAX_LIGHT_RATE * dt + 1e-5);
                assert!(c.light <= MAX_LIGHT + 1e-5);
            }
        }
    }

    #[test]
    fn one_colour_gives_every_subset_its_hue() {
        let mut s = Scene::with(2, Settings { colors: Colors::One(Rgb(0.2, 0.4, 0.95)), ..Settings::default() });
        for _ in 0..600 {
            s.step(1.0 / 30.0, &input(false, None));
        }
        let want = hsl(Rgb(0.2, 0.4, 0.95)).0;
        assert!(s.children.iter().all(|c| hue_diff(c.hue, want).abs() < 0.01));
    }
}
