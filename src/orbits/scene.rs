//! The Orbits picture: levels of orbits flying towards the viewer, lit by the music.
//!
//! Based on AudiOrbits by Hexxon (GPLv3): its camera, level layout, speeds and colour maths
//! (js/audiOrbits.js, animateFrame), drawn here on the CPU: each subset is a flat plane of
//! points at one depth, so its fog, point size and colour are worked out once and each point
//! is only turned, projected and added into the picture as a soft dot.

use super::analysis::{self, Frame};
use super::form::Shape;
use super::gen::{self, Rng, SCALE};
use super::path::{Ahead, Path};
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
/// Song Ahead: how much faster the orbits fly on a kick (at Reaction 1), as Classic's surge
/// with the beat. Only the orbits: the beat's own shapes keep to the song's time.
const KICK_SURGE: f32 = 0.6;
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

/// Song Ahead (`path.rs`): the usual flight speed, units a second (about six seconds of the
/// song in sight before the fog).
const SONG_SPEED: f32 = 600.0;
/// The orbits that fly in.
const MAIN: usize = LEVELS * SUBSETS;
/// Shapes for the song's hits, used in turn: rings for kicks, bursts for snares and claps,
/// sparkles for hi-hats.
const RINGS: usize = 20;
const BURSTS: usize = 12;
const SPARKS: usize = 24;
const EVENTS: usize = RINGS + BURSTS + SPARKS;
const RING_R: f32 = 0.55 * SCALE;
/// A ring reaches the picture's edge this far ahead: it is placed so that it sweeps past the
/// viewer as its kick is heard.
const RING_HIT: f32 = RING_R * 1.3;
const SPARK_POINTS: usize = 40;
/// However the song goes (a drop included), the picture's light grows by at most this share a
/// second in Song Ahead.
const MAX_RISE: f32 = 1.2;
/// How fast Song Ahead takes over, and lets go, a second.
const FOLLOW_RATE: f32 = 0.8;
/// Song Ahead, while the music heard isn't worked out yet: no Classic look, only a calm,
/// quiet tunnel (this lightness and saturation, drifting), until the song's is there.
const CALM_BRI: f32 = 0.22;
const CALM_SAT: f32 = 0.55;
/// How fast its speed goes calm, or back, a second.
const CALM_RATE: f32 = 1.0;
/// Idle state Sleep: how far it dims (light, backdrop) and slows when asleep, and how fast it
/// falls asleep and wakes, a second (the light then changes no faster than MAX_LIGHT_RATE).
const SLEEP_DIM: f32 = 0.92;
const SLEEP_BACKDROP: f32 = 0.75;
const SLEEP_SLOW: f32 = 0.85;
const SLEEP_RATE: f32 = 0.5;
const WAKE_RATE: f32 = 0.9;
/// Song Ahead's look from the song's form (`form.rs`), against the song's own range: how the
/// tunnel opens with its drive (narrow and sparse in a bare intro, wide and full in the
/// chorus or drop), how the bass thickens its walls, how fast its width and density may move.
const WIDTH_RATE: f32 = 4.0;
const DENSITY_RATE: f32 = 1.5;
const SIZE_RATE: f32 = 2.0;
/// A drop heard bursts open: this much wider, faster and more colourful, fading this much a
/// second.
const BURST_WIDE: f32 = 0.6;
const BURST_RUSH: f32 = 0.5;
const BURST_FADE: f32 = 1.0;
/// The voice or lead: a bright core ribbon down the middle, in slices this far apart (seconds)
/// and this wide.
const RIBBONS: usize = 40;
const RIBBON_GAP: f64 = 0.16;
const RIBBON_R: f32 = 0.022 * SCALE;
const RIBBON_POINTS: usize = 160;
/// Held pads light the backdrop this much at most, and it moves this much a second.
const FILL: f32 = 0.14;
const FILL_RATE: f32 = 0.3;
/// A hit's shape whose hit is gone (another song, a seek) flies on, fading by this much of its
/// light a second.
const GHOST_FADE: f32 = 0.5;
/// New hits come in this far beyond where another song's tunnel ends, fading in over it.
const SEAM_EDGE: f32 = 300.0;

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
    /// Song Ahead: the path ahead is the song still to come (else Classic).
    pub song: bool,
    /// Idle state Sleep: when nothing plays it dims to near dark and calms (else it glows on).
    pub sleep: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { colors: Colors::Cover, reaction: 1.0, brightness: 1.0, speed: 1.0, rotation: 1.0, glow: true, points: POINTS, song: false, sleep: false }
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
    /// Song Ahead: the song still to come, where it is known.
    pub ahead: Option<Ahead<'a>>,
    /// Song Ahead: the song couldn't be read this frame (it was being written to); what is
    /// shown carries on as it was.
    pub hold: bool,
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
    /// Points drawn (0: none; a hit's shape not in use).
    count: usize,
    /// How wide it is drawn (the bass widens the tunnel).
    width: f32,
    /// Song Ahead: the share of its points shown, and how big they are drawn (1 in Classic).
    dens: f32,
    size: f32,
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
    /// How far Song Ahead has taken over (0: Classic, or calm while it waits).
    follow: f32,
    /// How calm what lies under Song Ahead is (1: Song Ahead plays and waits for the song,
    /// 0: Classic).
    calm: f32,
    /// Section changes heard so far (each shifts the colours), and the song and time last heard.
    sections: u32,
    heard: Option<(u64, f64)>,
    /// Song Ahead's limit on how fast the light grows: the share of it shown, and the light
    /// shown last.
    exposure: f32,
    shown: Option<f32>,
    /// Which hit each of the hits' shapes stands for.
    slots: [Option<u64>; EVENTS],
    /// Song Ahead's flight speed last worked out, units a second.
    v_song: f32,
    /// How far asleep it is (Idle state Sleep, nothing playing): 0 awake, 1 asleep.
    sleep: f32,
    /// Song Ahead: a drop just heard (1, fading), how fast it turns against the usual, the
    /// pads' light on the backdrop and its hue, and the look each level's next shapes were
    /// made for.
    burst: f32,
    spin: f32,
    fill: f32,
    fill_hue: f32,
    families: [Option<u64>; LEVELS],
    /// After a change of song (or a seek), the tunnel shown before it carries on to this depth:
    /// the new song's comes in beyond it, from the far end, as it flies in.
    seam: Option<f32>,
    /// Hit shapes flying on after their hit has gone: the light each had (before its fade as it
    /// sweeps past), and how much of it is left.
    ghosts: [Option<(f32, f32)>; EVENTS],
    /// The song shown after this one last frame (its id, where in it it begins, and how soon).
    next_was: Option<(u64, f64, f64)>,
    had_song: bool,
    was_playing: bool,
    #[cfg(test)]
    last_travel: f32,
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
    /// Its first `count` points.
    pub count: usize,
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
                children.push(Child { level: k, subset: s, z, gen: 0, points: level[s * points..(s + 1) * points].to_vec(), hue: 0.0, sat: DEF_SAT, light: 0.0, count: points, width: 1.0, dens: 1.0, size: 1.0 });
            }
            let mut pending = Vec::new();
            gen::level(&mut rng, SUBSETS, points, &mut pending);
            next.push(pending);
        }
        // The hits' shapes, each turned its own way.
        for e in 0..EVENTS {
            let turn = rng.next() * std::f32::consts::TAU;
            let (sin, cos) = turn.sin_cos();
            let mut pts = Vec::with_capacity(points);
            let arcs: Vec<f32> = (0..5).map(|_| rng.next() * std::f32::consts::TAU).collect();
            for i in 0..points {
                let (r, a) = if e < RINGS {
                    (RING_R * (1.0 + 0.03 * (rng.next() - 0.5)), i as f32 / points as f32 * std::f32::consts::TAU)
                } else if e < RINGS + BURSTS {
                    (SCALE * (0.2 + 0.75 * rng.next().sqrt()), arcs[i % 5] + (rng.next() - 0.5) * 0.6)
                } else {
                    (SCALE * 0.9 * rng.next().sqrt(), rng.next() * std::f32::consts::TAU)
                };
                let (x, y) = (r * a.cos(), r * a.sin());
                pts.push([x * cos - y * sin, x * sin + y * cos]);
            }
            children.push(Child { level: 0, subset: e % SUBSETS, z: CAM_Z + 1.0, gen: 0, points: pts, hue: 0.0, sat: 0.0, light: 0.0, count: 0, width: 1.0, dens: 1.0, size: 1.0 });
        }
        // The voice's ribbon: thin bright rings down the middle (from their own numbers, so
        // Classic's orbits are as they always were).
        let mut own = Rng::new(seed ^ 0x5eed_0f_5011_9a11);
        for r in 0..RIBBONS {
            let turn = own.next() * std::f32::consts::TAU;
            let pts: Vec<[f32; 2]> = (0..points)
                .map(|i| {
                    let a = turn + i as f32 / RIBBON_POINTS.min(points) as f32 * std::f32::consts::TAU;
                    let rr = RIBBON_R * (1.0 + 0.25 * (own.next() - 0.5));
                    [rr * a.cos(), rr * a.sin()]
                })
                .collect();
            children.push(Child { level: 0, subset: r % SUBSETS, z: CAM_Z + 1.0, gen: 0, points: pts, hue: 0.0, sat: 0.0, light: 0.0, count: 0, width: 1.0, dens: 1.0, size: 1.0 });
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
            follow: 0.0,
            calm: 0.0,
            sections: 0,
            heard: None,
            exposure: 1.0,
            shown: None,
            slots: [None; EVENTS],
            v_song: SONG_SPEED,
            sleep: 0.0,
            burst: 0.0,
            spin: 1.0,
            fill: 0.0,
            fill_hue: 0.0,
            families: [None; LEVELS],
            seam: None,
            ghosts: [None; EVENTS],
            next_was: None,
            had_song: false,
            was_playing: true,
            #[cfg(test)]
            last_travel: 0.0,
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
            fresh.sleep = self.sleep;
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
        // Idle state Sleep: nothing playing, it falls asleep slowly; playing, it wakes.
        let asleep = set.sleep && !input.playing;
        self.sleep = towards(self.sleep, asleep as u8 as f32, if asleep { SLEEP_RATE } else { WAKE_RATE } * dt);
        let slow = 1.0 - SLEEP_SLOW * self.sleep;
        let bright = set.brightness.clamp(0.0, 2.0);
        let points = set.points;

        let step = (LEVELS as f32 * LEVEL_DEPTH * 1.2) / BANDS as f32;
        let max = self.spectrum.max.max(1e-3);

        // Song Ahead takes over gently once the song is known, and lets go the same way. Paused,
        // it lets go of the song (whose clock has stopped): its shapes fly on and fade, and it
        // glides on into the idle drift.
        let ahead = input.ahead.as_ref().filter(|_| set.song && input.playing);
        // The song couldn't be read this frame: everything carries on as it was.
        let hold = set.song && input.hold && ahead.is_none();
        if !hold {
            self.follow = towards(self.follow, if ahead.is_some() { 1.0 } else { 0.0 }, FOLLOW_RATE * dt);
            // In Song Ahead, playing, what lies under the song's look is calm: while the song
            // isn't known yet it waits quietly, never showing Classic in between.
            self.calm = towards(self.calm, if set.song && input.playing { 1.0 } else { 0.0 }, CALM_RATE * dt);
        }
        let (follow, calm) = (self.follow, self.calm);
        // Song Ahead turns with the song's drive, and faster as a drop bursts open.
        let shape_now = ahead.and_then(|a| a.shape(0.0));
        let spin = match shape_now {
            Some(sh) => 1.0 + (0.3 + 1.6 * sh.drive() + 1.5 * self.burst - 1.0) * follow,
            None => 1.0,
        };
        if !hold {
            self.spin = towards(self.spin, spin, 1.5 * dt);
        }
        self.turn -= TURN * set.rotation.clamp(0.0, 10.0) * dt * slow * self.spin;
        if follow == 0.0 {
            self.families = [None; LEVELS];
        }
        // The look goes calm at once (each subset's colour still changes no faster than the
        // limits allow); the speed eases.
        let calm_look = set.song && input.playing;
        let path = Path::lay(ahead, SONG_SPEED * set.speed.clamp(0.25, 3.0), LEVELS as f32 * LEVEL_DEPTH);
        // (Without the song it keeps the pace it had, so letting go never jolts.)
        if ahead.is_some() {
            self.v_song = path.v_now;
        }
        let v_song = self.v_song;
        // Another song, or a seek: what is in sight carries on, the new song comes in from the
        // far end (if a tunnel was drawn at all; at the start it simply begins).
        if !hold && set.song {
            let broke = match (ahead, self.heard) {
                (Some(a), Some((last, t))) => {
                    let id = a.song as *const _ as u64;
                    let goes_on = id == last && a.now >= t - 0.05 && a.now - t < 1.0;
                    let next_on = self.next_was.is_some_and(|(n, base, after)| n == id && after < 1.0 && (a.now - base).abs() < 1.5);
                    !goes_on && !next_on
                }
                // Lost while it plays (skipped to a song not worked out yet).
                (None, Some(_)) => input.playing && self.had_song,
                _ => false,
            };
            if broke && follow > 0.05 {
                self.seam = Some(FAR);
                // The hits in sight were the old song's, whatever names the new one's have.
                self.slots = [None; EVENTS];
            }
            if !input.playing {
                self.seam = None;
            } else if !self.was_playing && follow > 0.0 {
                // Playing again after a pause: the song comes back in from the far end.
                self.seam = Some(FAR);
                self.slots = [None; EVENTS];
            }
            self.was_playing = input.playing;
            self.had_song = ahead.is_some();
            self.next_was = ahead.and_then(|a| a.next.as_ref().and_then(|n| n.song.map(|s| (s as *const _ as u64, n.base, n.after))));
        }
        // Sections heard since the last frame (a new song is one).
        if let Some(a) = ahead {
            let id = a.song as *const _ as u64;
            match self.heard {
                Some((last, t)) if last == id && a.now > t && a.now - t < 1.0 => {
                    for (_, f) in a.song.span(t + 1e-9, a.now) {
                        self.sections += (f.boundary > 0) as u32;
                    }
                    // A drop heard: the tunnel bursts open.
                    if a.drop_between(t - a.now, 0.0).is_some() {
                        self.burst = 1.0;
                    }
                }
                Some((last, _)) if last != id => self.sections += 1,
                _ => {}
            }
            self.heard = Some((id, a.now));
        }
        if !hold {
            self.burst = (self.burst - BURST_FADE * dt).max(0.0) * (ahead.is_some() as u8 as f32);
            // Held pads light the backdrop softly, in the section's colour.
            let pad = shape_now.map_or(0.0, |sh| sh.pad * sh.drive().max(0.3));
            self.fill = towards(self.fill, pad * follow, FILL_RATE * dt);
        }
        let burst = self.burst;
        // Each section's look has its own colour: a chorus that comes back has the same.
        let shift_span = match set.colors {
            Colors::Rainbow => 1.0,
            Colors::One(_) => 0.12,
            Colors::Cover => 0.5,
        };
        let section_shift = |tau: f64| ahead.and_then(|a| a.shape(tau)).map_or(0.0, |sh| palette_shift(&sh, shift_span));
        if let Some(sh) = shape_now {
            self.fill_hue = (self.hues[0] + palette_shift(&sh, shift_span)).rem_euclid(1.0);
        }
        // Calm, it drifts as when nothing plays; with the song, at the song's pace.
        let travel = travel + ((ZOOM / 1.5) * set.speed.clamp(0.0, 5.0) * delta - travel) * calm;
        // (Paused it eases from the song's pace to the drift as Song Ahead lets go.)
        let travel = (travel + (v_song * (1.0 + BURST_RUSH * burst) * dt - travel) * follow) * slow;
        #[cfg(test)]
        {
            self.last_travel = travel / dt;
        }
        // The tunnel before a change flies in, and the seam with it.
        if !hold {
            if let Some(d) = &mut self.seam {
                *d -= travel;
            }
            self.seam = self.seam.filter(|d| *d > 0.0);
        }
        let carry = if hold { f32::INFINITY } else { self.seam.unwrap_or(-1.0) };
        let seam = self.seam;

        // The orbits surge forward on each kick heard.
        let kick = ahead.map_or(0.0, |a| crate::orbits::path::pulse(Some(a), 0.0));
        let orbit_travel = travel + v_song * dt * KICK_SURGE * set.reaction.clamp(0.0, 4.0) * kick * follow * slow * (input.playing as u8 as f32);
        let Scene { children, next, move_backs, rng, hues, spectrum, families, .. } = self;
        for c in children[..MAIN].iter_mut() {
            c.z += orbit_travel;
            if c.z > CAM_Z {
                // Past the viewer: round to the back, with its level's next shape.
                c.z -= LEVELS as f32 * LEVEL_DEPTH;
                let (k, s) = (c.level, c.subset);
                // Song Ahead: the shapes of the section it comes back in at, the same family
                // each time that look comes round.
                if let (Some(a), true) = (ahead, follow > 0.5) {
                    if let Some(sh) = a.shape(path.tau(CAM_Z - c.z)) {
                        let want = (sh.cluster as u64 + 1).wrapping_mul(0x9e37_79b9) ^ a.song.frames.len() as u64;
                        if families[k] != Some(want) {
                            gen::level_with(gen::params(&mut Rng::new(want)), rng, SUBSETS, points, &mut next[k]);
                            families[k] = Some(want);
                        }
                    }
                }
                c.points.copy_from_slice(&next[k][s * points..(s + 1) * points]);
                c.gen += 1;
                move_backs[k] += 1;
                if move_backs[k] == SUBSETS {
                    move_backs[k] = 0;
                    if families[k].is_none() {
                        gen::level(rng, SUBSETS, points, &mut next[k]);
                    }
                }
            }
            // Before the seam (or for a frame without the song) it keeps its look.
            if CAM_Z - c.z < carry {
                continue;
            }
            let base = hues[c.subset];
            let mut lvl = 0.0;
            let (mut hue, mut sat, mut light) = if has_audio {
                // The band for this depth: nearer is lower.
                let band = (((CAM_Z - c.z) / step).round() as isize + 2).clamp(0, BANDS as isize - 1) as usize;
                let f = spectrum.data[band];
                lvl = (f * flmult / 3.0) / max;
                (base + lvl * 0.25, (MIN_SAT + lvl + lvl * boost * 0.07).clamp(0.0, 1.0), ((MIN_BRI + lvl + lvl * boost * 0.01).min(0.7) * bright).min(MAX_LIGHT))
            } else {
                (base, DEF_SAT, (DEF_BRI * bright).min(MAX_LIGHT))
            };
            if calm_look {
                (hue, sat, light) = (base, CALM_SAT, (CALM_BRI * bright).min(MAX_LIGHT));
            }
            let (mut width, mut dens, mut size) = (1.0, 1.0, 1.0);
            if let (Some(a), true) = (ahead, follow > 0.0) {
                // The music this orbit stands for: the moment at its depth, and any hit within
                // the stretch of song it covers.
                let d = CAM_Z - c.z;
                let tau = path.tau(d);
                let half = path.width(d, SUBSET_DIST) / 2.0;
                let mut kick = 0.0f32;
                a.each(tau - half, tau + half, |_, _, f| kick = kick.max(f.hits[analysis::KICK] as f32 / 255.0));
                // Near the viewer the live sound plays on it, as it does in Classic.
                let live = lvl.min(1.5) * (1.0 - d / 1800.0).clamp(0.0, 1.0);
                let (h, s, l, w, n, z) = match a.shape(tau) {
                    Some(sh) => song_shape(&sh, kick, base + palette_shift(&sh, shift_span), bright, live, burst),
                    None => {
                        let (h, s, l, w) = song_look(a.frame(tau), kick, base, bright);
                        (h, s, (l + 0.12 * live * bright).min(MAX_LIGHT), w, 1.0, 1.0)
                    }
                };
                hue += hue_diff(hue, h) * follow;
                sat += (s - sat) * follow;
                light += (l - light) * follow;
                width = 1.0 + (w - 1.0) * follow;
                dens = 1.0 + (n - 1.0) * follow;
                size = 1.0 + (z - 1.0) * follow;
            }
            c.hue = towards_hue(c.hue, hue, MAX_HUE_RATE * dt);
            c.sat = towards(c.sat, sat, MAX_SAT_RATE * dt);
            c.light = towards(c.light, light, MAX_LIGHT_RATE * dt);
            c.width = towards(c.width, width, if set.song { WIDTH_RATE } else { 0.8 } * dt);
            if set.song || c.dens < 1.0 || c.size != 1.0 {
                c.dens = towards(c.dens, dens, DENSITY_RATE * dt);
                c.size = towards(c.size, size, SIZE_RATE * dt);
                c.count = ((points as f32 * c.dens) as usize).clamp(1, points);
            }
        }

        let near = 150.0;
        if hold {
            // The hits shown fly on as they were.
            for c in children[MAIN..].iter_mut().filter(|c| c.count > 0) {
                c.z += travel;
                if CAM_Z - c.z <= near {
                    c.count = 0;
                }
            }
        } else {
            self.hits(ahead, &path, travel, dt, near, seam, shift_span, &section_shift);
            self.ribbon(ahead, &path, near, seam, &section_shift);
        }
        self.limit_light(follow, dt);
    }

    /// The hits coming in, each keeping its shape while it comes.
    #[allow(clippy::too_many_arguments)]
    fn hits(&mut self, ahead: Option<&Ahead>, path: &Path, travel: f32, dt: f32, near: f32, seam: Option<f32>, shift_span: f32, section_shift: &dyn Fn(f64) -> f32) {
        let (follow, points, bright) = (self.follow, self.settings.points, self.settings.brightness.clamp(0.0, 2.0));
        let Scene { children, hues, ghosts, slots, .. } = self;
        let lead_of = |kind: usize| match kind {
            analysis::KICK => RING_HIT,
            analysis::SNARE => RING_HIT * 0.8,
            _ => 300.0,
        };
        let pools = [(0, RINGS), (RINGS, BURSTS), (RINGS + BURSTS, SPARKS)];
        let kind_of = |slot: usize| pools.iter().position(|&(first, n)| (first..first + n).contains(&slot)).unwrap();
        // Shapes whose hit has gone fly on, fading, until they have passed.
        for (i, ghost) in ghosts.iter_mut().enumerate() {
            let Some((light, left)) = ghost else { continue };
            let c = &mut children[MAIN + i];
            c.z += travel;
            *left -= GHOST_FADE * dt;
            let depth = CAM_Z - c.z;
            let lead = lead_of(kind_of(i));
            if *left <= 0.0 || depth <= near {
                c.count = 0;
                *ghost = None;
            } else {
                c.light = *light * *left * ((depth - near) / (lead - near).max(1.0)).clamp(0.0, 1.0);
            }
        }
        // Where each shape was shown last, now it has flown on.
        let shown: Vec<Option<(f32, usize)>> = children[MAIN..].iter().zip(ghosts.iter()).map(|(c, g)| (c.count > 0 && g.is_none()).then(|| (CAM_Z - c.z - travel, c.count))).collect();
        for (c, g) in children[MAIN..].iter_mut().zip(ghosts.iter()) {
            if g.is_none() {
                c.count = 0;
            }
        }
        let mut hits: Vec<(usize, u64, f32, f32, f32)> = Vec::new();
        if let (Some(a), true) = (ahead, follow > 0.0) {
            // From those passing the viewer now (still held while they sweep past) to the fog.
            a.each(-(RING_HIT / path.v_now.max(1.0)) as f64, path.tau(FAR), |tau, id, f| {
                for kind in [analysis::KICK, analysis::SNARE, analysis::HAT] {
                    if f.hits[kind] > 0 {
                        hits.push((kind, id, tau as f32, f.hits[kind] as f32 / 255.0, path.depth(tau) + lead_of(kind)));
                    }
                }
            });
        }
        // Shapes whose hit has gone: the same hit under another name (the next song now playing)
        // keeps the shape; otherwise it flies on as a ghost.
        for slot in 0..EVENTS {
            let kind = kind_of(slot);
            if slots[slot].is_some_and(|id| hits.iter().any(|h| h.0 == kind && h.1 == id)) {
                continue;
            }
            slots[slot] = None;
            let Some((was, count)) = shown[slot] else { continue };
            let same = hits.iter().find(|h| h.0 == kind && (h.4 - was).abs() < 40.0 && seam.is_none_or(|s| h.4 >= s + SEAM_EDGE) && !slots.contains(&Some(h.1)));
            if let Some(h) = same {
                slots[slot] = Some(h.1);
            } else if was > near {
                let c = &mut children[MAIN + slot];
                // Its light before the fade as it sweeps past (put back on as it flies on).
                let fade = ((was - near) / (lead_of(kind) - near).max(1.0)).clamp(0.0, 1.0);
                ghosts[slot] = Some((if fade > 0.05 { c.light / fade } else { c.light }, 1.0));
                c.z += travel;
                c.count = count;
            }
        }
        let base = hues[0];
        for &(kind, id, tau, strength, depth) in &hits {
            let (first, pool) = pools[kind];
            let slot = match slots[first..first + pool].iter().position(|h| *h == Some(id)) {
                Some(i) => first + i,
                None => match (first..first + pool).position(|i| slots[i].is_none() && ghosts[i].is_none()) {
                    Some(i) => {
                        slots[first + i] = Some(id);
                        first + i
                    }
                    // More hits ahead than shapes: the farthest go without.
                    None => continue,
                },
            };
            let shift = section_shift(tau as f64);
            let lead = lead_of(kind);
            let (count, sat, hue) = match kind {
                analysis::KICK => (points, 0.75, base + shift),
                analysis::SNARE => (points / 2, 0.9, base + shift + if shift_span > 0.2 { 0.5 } else { 0.0 }),
                _ => (SPARK_POINTS.min(points), 0.12, base + shift),
            };
            // Only beyond the seam after a change of song.
            let beyond = seam.map_or(1.0, |s| ((depth - s) / SEAM_EDGE).clamp(0.0, 1.0));
            if depth <= near || depth >= FAR || beyond <= 0.0 {
                continue;
            }
            // Gone once it has swept past.
            let fade = ((depth - near) / (lead - near).max(1.0)).clamp(0.0, 1.0) * beyond;
            let c = &mut children[MAIN + slot];
            c.z = CAM_Z - depth;
            c.count = count;
            c.hue = hue.rem_euclid(1.0);
            c.sat = sat;
            c.light = ((0.3 + 0.5 * strength) * bright * follow * fade).min(MAX_LIGHT);
        }
    }

    /// The voice or lead: a bright ribbon down the middle, ahead wherever it plays and nowhere
    /// else. Its slices keep to the song's time, each its own while it comes in.
    fn ribbon(&mut self, ahead: Option<&Ahead>, path: &Path, near: f32, seam: Option<f32>, section_shift: &dyn Fn(f64) -> f32) {
        let (follow, points, bright) = (self.follow, self.settings.points, self.settings.brightness.clamp(0.0, 2.0));
        let first = MAIN + EVENTS;
        let Scene { children, hues, .. } = self;
        for c in children[first..].iter_mut() {
            c.count = 0;
        }
        let Some(a) = ahead.filter(|_| follow > 0.0) else { return };
        let k0 = (a.now / RIBBON_GAP).floor() as i64;
        for j in 0..RIBBONS as i64 {
            let tau = (k0 + j) as f64 * RIBBON_GAP - a.now;
            let Some(sh) = a.shape(tau) else { continue };
            // (Only where it stands out: a faint lead isn't a voice.)
            let voice = ((sh.vocal - 0.15) / 0.85).max(0.0);
            if voice <= 0.0 {
                continue;
            }
            let depth = path.depth(tau);
            let beyond = seam.map_or(1.0, |s| ((depth - s) / SEAM_EDGE).clamp(0.0, 1.0));
            if depth <= near || depth >= FAR || beyond <= 0.0 {
                continue;
            }
            let c = &mut children[first + (k0 + j).rem_euclid(RIBBONS as i64) as usize];
            c.z = CAM_Z - depth;
            c.count = RIBBON_POINTS.min(points);
            c.hue = (hues[0] + section_shift(tau) + 0.08).rem_euclid(1.0);
            c.sat = 0.35;
            let fade = ((depth - near) / 400.0).clamp(0.0, 1.0);
            c.light = (0.78 * voice.powf(0.7) * bright * follow * beyond * fade).min(MAX_LIGHT);
        }
    }

    fn limit_light(&mut self, follow: f32, dt: f32) {
        let points = self.settings.points;
        // However the song goes, the light grows no faster than MAX_RISE allows (Song Ahead;
        // Classic keeps its own limits, above).
        let total: f32 = self.children.iter().filter(|c| c.count > 0).map(|c| light_of(c)).sum();
        if follow > 0.0 {
            let unit = 0.02 * MAIN as f32 * points as f32;
            let allowed = self.shown.map_or(total, |shown| shown * (1.0 + MAX_RISE * dt) + unit * dt);
            self.exposure = if total > allowed { allowed / total } else { 1.0 };
        } else {
            self.exposure = 1.0;
        }
        self.shown = Some(total * self.exposure);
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
            if c.count == 0 || c.light <= 0.0 || !(1.0..FAR).contains(&d) {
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
            let radius = (radius_ref * scale * c.size).min(max_radius * c.size);
            let total = total_ref * scale * scale;
            let small = radius <= 1.0;
            let light = if small { total } else { total / kernel_area(radius) } * self.exposure * self.awake();
            let rgb = hsl_to_rgb(c.hue, c.sat, c.light);
            let k = focal / d * c.width;
            out.push(Layer { child: i, count: c.count.min(c.points.len()), kc: k * cos, ks: k * sin, radius, small, col: [rgb.0 * light, rgb.1 * light, rgb.2 * light] });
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
        let k = 1.0 - SLEEP_BACKDROP * self.sleep;
        let (top, bottom) = (scale(self.top, k), scale(self.bottom, k));
        if self.fill <= 0.0 {
            return (top, bottom);
        }
        // Song Ahead: held pads glow softly in the backdrop.
        let glow = scale(hsl_to_rgb(self.fill_hue, 0.6, 0.5), FILL * self.fill * k);
        let add = |a: Rgb, g: f32| Rgb((a.0 + glow.0 * g).min(1.0), (a.1 + glow.1 * g).min(1.0), (a.2 + glow.2 * g).min(1.0));
        (add(top, 0.6), add(bottom, 1.0))
    }

    /// How much of its light it shows: all of it awake, little asleep.
    fn awake(&self) -> f32 {
        1.0 - SLEEP_DIM * self.sleep
    }

    /// How fast it flies now, units a second (tests).
    #[cfg(test)]
    fn speed_now(&self) -> f32 {
        self.last_travel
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
                for p in &c.points[..layer.count] {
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
                for p in &c.points[..layer.count] {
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
        let (top, bottom) = self.backdrop();
        for y in 0..h {
            let t = y as f32 / hf;
            let bg = [
                ((top.0 + (bottom.0 - top.0) * t) * 255.0 + 0.5) as u16,
                ((top.1 + (bottom.1 - top.1) * t) * 255.0 + 0.5) as u16,
                ((top.2 + (bottom.2 - top.2) * t) * 255.0 + 0.5) as u16,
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

/// How the song looks at one depth of the path: hue, saturation, lightness and width, from
/// the music there (None: not known, or past the end), any kick in its stretch, and its hue.
fn song_look(f: Option<&Frame>, kick: f32, hue: f32, bright: f32) -> (f32, f32, f32, f32) {
    let Some(f) = f else { return (hue, 0.5, (0.05 * bright).min(MAX_LIGHT), 1.0) };
    let n = |v: u8| v as f32 / 255.0;
    let loud = n(f.loud);
    let bass = (n(f.bands[analysis::SUB]) + n(f.bands[analysis::BASS])) / 2.0;
    // Melody and voice: sustained sound in the lead range.
    let lead = n(f.bands[analysis::LEAD]) * n(f.harmonic);
    let light = ((0.06 + 0.4 * loud * loud + 0.28 * kick + 0.18 * lead) * bright).min(MAX_LIGHT);
    let sat = (0.5 + 0.35 * lead + 0.15 * loud).min(1.0);
    // The bass warms the colour a little and widens the tunnel, as do the loud sections.
    let hue = hue - 0.05 * bass;
    let width = 1.0 + 0.25 * bass * bass + 0.2 * n(f.slow);
    (hue, sat, light, width)
}

/// A section's colour, against the subset's: each look of the song its own, the same each
/// time it comes round.
fn palette_shift(sh: &Shape, span: f32) -> f32 {
    if sh.clusters <= 1 {
        return 0.0;
    }
    ((sh.cluster as f32 * 0.618).fract() - 0.5) * span
}

/// An orbit's look from the song's shape at its moment: (hue, saturation, lightness, width,
/// share of points shown, point size). The drive opens it up (narrow, sparse, dim and pale in
/// a bare intro; wide, full, bright and rich in the chorus or drop), a build tightens and
/// brightens it towards the drop, the bass thickens and warms it, and its shade shimmers
/// with the pitch of the moment: the high ranges (lead, presence, hi-hats) lift its hue,
/// saturation and light, and the live sound near the viewer plays on it as in Classic.
fn song_shape(sh: &Shape, kick: f32, hue: f32, bright: f32, live: f32, burst: f32) -> (f32, f32, f32, f32, f32, f32) {
    let drive = sh.drive();
    let b = &sh.bands;
    let hi = (b[analysis::LEAD] + b[4] + b[analysis::AIR]) / 3.0;
    let lo = (b[analysis::SUB] + b[analysis::BASS] + b[analysis::BODY]) / 3.0;
    let hue = hue + 0.16 * (hi - 0.5) - 0.05 * (lo - 0.5) - 0.06 * sh.bass + 0.25 * live * 0.5;
    let sat = (0.28 + 0.45 * drive + 0.35 * (hi - 0.4) + 0.2 * live + 0.25 * burst).clamp(0.12, 1.0);
    let light = 0.05 + 0.48 * drive.powf(1.3) + 0.16 * sh.build + 0.22 * kick + 0.16 * hi * drive.sqrt() + 0.15 * live + 0.1 * burst;
    let light = (light * bright).min(MAX_LIGHT);
    let width = 0.5 + 0.8 * drive + 0.25 * sh.bass - 0.32 * sh.build + BURST_WIDE * burst;
    let dens = (0.15 + 0.85 * drive.powf(0.8) + 0.1 * sh.pad).min(1.0);
    let size = 1.0 + 0.8 * sh.bass;
    (hue, sat, light, width, dens, size)
}

/// About how much light a subset gives the picture: its points' light, fog and size, and
/// how many of them are in view (near ones spread past the edges).
fn light_of(c: &Child) -> f32 {
    let d = CAM_Z - c.z;
    if !(1.0..FAR).contains(&d) {
        return 0.0;
    }
    let fog = (-(FOG * d) * (FOG * d)).exp();
    let size = POINT_SIZE * (H_REF / 2.0) / d;
    let r = (size * 0.5).min(H_REF * 0.012);
    let each = fog * size.min(1.5) / 1.5 * if r <= 1.0 { 1.0 } else { kernel_area(r) };
    let in_view = (d / (1.43 * SCALE * 0.6)).min(1.0).powi(2);
    each * c.light * c.count as f32 * in_view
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
        Input { playing, samples, accent: Rgb(0.9, 0.4, 0.1), bg: Rgb(0.2, 0.3, 0.6), deep: Rgb(0.05, 0.05, 0.1), ahead: None, hold: false }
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

    /// Classic's picture for a fixed input, as a fingerprint: Song Ahead's work must never
    /// change it. Paused, playing music, and a song known (which Classic takes no notice of).
    fn classic_fingerprint() -> u64 {
        let mut s = Scene::new(11);
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut out = vec![0u8; 240 * 150 * 4];
        for t in 0..300 {
            let m = music(t);
            let playing = !(100..140).contains(&t);
            s.step(1.0 / 60.0, &input(playing, Some((&m[..], 48_000))));
            if t % 50 == 49 {
                s.draw(&mut out, 240, 150);
                for &b in &out {
                    h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
                }
            }
        }
        h
    }

    #[test]
    fn classic_is_unchanged() {
        let h = classic_fingerprint();
        println!("Classic fingerprint {h:#018x}");
        assert_eq!(h, CLASSIC);
    }

    /// Classic's fingerprint as of the Song Ahead redesign (2a88a11 + 4d28881).
    const CLASSIC: u64 = 0xb4df_5a16_3079_bbbd;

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
            let before: Vec<f32> = s.children[..MAIN].iter().map(|c| c.light).collect();
            let samples: &[f32] = if (t / 3) % 2 == 0 { &loud } else { &silent };
            s.step(dt, &input(true, Some((samples, 48_000))));
            for (c, b) in s.children[..MAIN].iter().zip(before) {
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
        assert!(s.children[..MAIN].iter().all(|c| (c.light - DEF_BRI).abs() < 0.01 && (c.sat - DEF_SAT).abs() < 0.01));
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
        assert!(s.children[..MAIN].iter().all(|c| c.z <= CAM_Z && c.z > CAM_Z - LEVELS as f32 * LEVEL_DEPTH - 1.0));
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
        Input { playing, samples, accent: Rgb(0.9, 0.4, 0.1), bg: Rgb(0.2, 0.3, 0.6), deep: Rgb(0.05, 0.05, 0.1), ahead: None, hold: false }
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
            let before: Vec<f32> = s.children[..MAIN].iter().map(|c| c.light).collect();
            let samples: &[f32] = if (t / 2) % 2 == 0 { &loud } else { &silent };
            s.step(dt, &input(true, Some((samples, 48_000))));
            for (c, b) in s.children[..MAIN].iter().zip(before) {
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
        assert!(s.children[..MAIN].iter().all(|c| hue_diff(c.hue, want).abs() < 0.01));
    }
}

#[cfg(test)]
mod song_tests {
    use super::*;
    use crate::orbits::analysis::Timeline;
    use crate::orbits::path::Next;

    /// A song: quiet for 8 s with a kick every half second and hi-hats between, then a drop:
    /// loud, kicks and snares, a new section.
    fn song() -> Timeline {
        let mut f = vec![Frame::default(); 1500];
        for (i, x) in f.iter_mut().enumerate() {
            let t = i as f32 * 0.02;
            let drop = t >= 8.0;
            x.loud = if drop { 230 } else { 90 };
            x.slow = x.loud;
            x.bands = if drop { [220, 200, 180, 200, 150, 140] } else { [120, 90, 80, 150, 60, 90] };
            x.harmonic = 160;
            x.percussive = 120;
            if i % 25 == 0 {
                x.hits[analysis::KICK] = if drop { 250 } else { 160 };
            }
            if !drop && i % 25 == 12 {
                x.hits[analysis::HAT] = 120;
            }
            if drop && i % 50 == 25 {
                x.hits[analysis::SNARE] = 220;
            }
        }
        f[400].boundary = 120;
        let mut tl = Timeline::new(0.02);
        tl.put(0, &f);
        tl.end_at(f.len());
        tl
    }

    fn input<'a>(tl: &'a Timeline, now: f64) -> Input<'a> {
        Input {
            playing: true,
            samples: None,
            accent: Rgb(0.9, 0.4, 0.1),
            bg: Rgb(0.2, 0.3, 0.6),
            deep: Rgb(0.05, 0.05, 0.1),
            ahead: Some(Ahead { now, song: tl, next: None::<Next> }),
            hold: false,
        }
    }

    fn song_scene() -> Scene {
        Scene::with(5, Settings { song: true, ..Settings::default() })
    }

    #[test]
    fn a_kick_ring_sweeps_past_as_the_kick_is_heard() {
        let tl = song();
        let mut s = song_scene();
        let dt = 1.0 / 60.0;
        let mut now = 0.0;
        // Fully taken over.
        while now < 2.0 {
            s.step(dt as f32, &input(&tl, now));
            now += dt;
        }
        // The kick at 4.0 s: its ring is out ahead, and comes in to the picture's edge then.
        let ring_depth = |s: &Scene| -> Option<f32> {
            s.children[MAIN..MAIN + RINGS].iter().filter(|c| c.count > 0).map(|c| CAM_Z - c.z).filter(|d| (d - RING_HIT).abs() < 100.0 || *d > RING_HIT).min_by(|a, b| a.total_cmp(b))
        };
        while now < 4.0 - dt / 2.0 {
            s.step(dt as f32, &input(&tl, now));
            now += dt;
        }
        s.step(dt as f32, &input(&tl, 4.0));
        let d = ring_depth(&s).expect("a ring in sight");
        assert!((d - RING_HIT).abs() < 15.0, "the ring is {} units from the edge when its kick is heard (about {:.0} ms)", d - RING_HIT, (d - RING_HIT) / SONG_SPEED * 1000.0);
        // Rings are laid out ahead for the kicks to come, several seconds of them.
        let rings = s.children[MAIN..MAIN + RINGS].iter().filter(|c| c.count > 0).count();
        assert!(rings >= 8, "{rings} rings ahead");
        assert!(s.children[MAIN + RINGS + BURSTS..].iter().any(|c| c.count > 0), "hi-hat sparkles ahead");
    }

    #[test]
    fn the_drop_comes_in_no_faster_than_the_light_may_grow() {
        let tl = song();
        let mut s = song_scene();
        let dt = 1.0 / 60.0;
        let mut now = 0.0;
        let mut last: Option<f32> = None;
        let mut most = 0.0f32;
        let mut speeds = (0.0, 0.0);
        while now < 14.0 {
            s.step(dt as f32, &input(&tl, now));
            let shown = s.shown.unwrap();
            if let Some(l) = last {
                if now > 1.0 {
                    most = most.max(shown / l);
                }
            }
            last = Some(shown);
            if (5.0..5.1).contains(&now) {
                speeds.0 = s.speed_now();
            }
            if (11.0..11.1).contains(&now) {
                speeds.1 = s.speed_now();
            }
            now += dt;
        }
        let rise = (most - 1.0) / dt as f32;
        assert!(rise <= MAX_RISE * 1.01 + 0.5, "light grew {rise:.2} a second");
        assert!(speeds.1 > speeds.0 * 1.3, "the drop rushes in: {speeds:?}");
        // Colour moved on at the section change.
        assert!(s.sections >= 1);
    }

    #[test]
    fn a_song_being_written_to_holds_the_picture_as_it_was() {
        let tl = song();
        let mut s = song_scene();
        let dt = 1.0 / 60.0;
        let mut now = 0.0;
        while now < 3.0 {
            s.step(dt as f32, &input(&tl, now));
            now += dt;
        }
        let looks: Vec<(f32, f32, f32)> = s.children[..MAIN].iter().map(|c| (c.hue, c.sat, c.light)).collect();
        let hits: Vec<(usize, f32)> = s.children[MAIN..].iter().enumerate().filter(|(_, c)| c.count > 0).map(|(i, c)| (i, c.z)).collect();
        let follow = s.follow;
        assert!(!hits.is_empty());
        // A frame without the song: nothing is dropped or changed, it flies on at its pace.
        s.step(dt as f32, &Input { ahead: None, hold: true, ..input(&tl, now) });
        assert_eq!(s.follow, follow);
        let after: Vec<(f32, f32, f32)> = s.children[..MAIN].iter().map(|c| (c.hue, c.sat, c.light)).collect();
        assert_eq!(after, looks);
        let moved = s.speed_now() * dt as f32;
        for (i, z) in hits {
            let c = &s.children[MAIN + i];
            if CAM_Z - z - moved > 150.0 {
                assert!(c.count > 0, "hit shape {i} kept");
                assert!((c.z - z - moved).abs() < 0.01, "hit shape {i} flew on");
            }
        }
        assert!((s.speed_now() - SONG_SPEED).abs() < SONG_SPEED * 0.5, "{}", s.speed_now());
    }

    #[test]
    fn it_waits_calmly_for_the_song_then_its_tunnel_starts() {
        let tl = song();
        let mut s = song_scene();
        let mut classic = Scene::with(5, Settings::default());
        let dt = 1.0 / 60.0;
        // Loud music playing, the song not worked out yet.
        let loud: Vec<f32> = (0..4096).map(|i| ((i as f32 * 0.07).sin() + (i as f32 * 0.31).sin()) * 0.6).collect();
        let waiting = |playing| Input { ahead: None, samples: Some((&loud[..], 48_000)), playing, ..input(&tl, 0.0) };
        for k in 0..240 {
            s.step(dt as f32, &waiting(true));
            classic.step(dt as f32, &waiting(true));
            if k > 30 {
                for c in &s.children[..MAIN] {
                    assert!(c.light <= CALM_BRI + 1e-3, "waiting, a subset is lit {:.2}", c.light);
                }
            }
        }
        assert_eq!(s.follow, 0.0);
        assert!(s.children[MAIN..].iter().all(|c| c.count == 0), "no hits while waiting");
        // Quiet: not lit by the music, as Classic is.
        let spread = |s: &Scene| {
            let l = s.children[..MAIN].iter().map(|c| c.light);
            l.clone().fold(0.0f32, f32::max) - l.fold(1.0f32, f32::min)
        };
        assert!(spread(&s) < 0.01 && spread(&classic) > 0.1, "calm {:.2}, Classic {:.2}", spread(&s), spread(&classic));
        assert!(s.speed_now() < classic.speed_now() * 0.7, "slower than Classic: {} vs {}", s.speed_now(), classic.speed_now());
        // The song's data is there: its tunnel starts, never by way of Classic.
        let mut now = 0.0;
        while now < 3.0 {
            s.step(dt as f32, &input(&tl, now));
            now += dt;
        }
        assert_eq!(s.follow, 1.0);
        assert!(s.children[MAIN..MAIN + RINGS].iter().any(|c| c.count > 0), "the song's rings");
        // Paused, Song Ahead lets go of the calm (the idle look is the Idle state's).
        for _ in 0..120 {
            s.step(dt as f32, &waiting(false));
        }
        assert_eq!(s.calm, 0.0);
    }

    /// Each hit shape: shown, how deep, how lit.
    fn shapes(s: &Scene) -> Vec<(bool, f32, f32)> {
        s.children[MAIN..].iter().map(|c| (c.count > 0, CAM_Z - c.z, c.light)).collect()
    }

    /// No shape in sight vanishes or jumps from one frame to the next.
    fn no_jumps(before: &[(bool, f32, f32)], s: &Scene, what: &str) {
        let travel = s.speed_now() / 60.0;
        for (i, (&(shown, d, l), (now_shown, nd, nl))) in before.iter().zip(shapes(s)).enumerate() {
            if shown && l > 0.05 && d > 150.0 + 2.0 * travel {
                assert!(now_shown, "{what}: shape {i} ({d:.0} deep, lit {l:.2}) vanished");
                assert!((d - travel - nd).abs() < 30.0, "{what}: shape {i} jumped from {d:.0} to {nd:.0}");
                assert!(nl > l - 0.05, "{what}: shape {i} went from {l:.2} to {nl:.2}");
            }
        }
    }

    #[test]
    fn a_skip_keeps_what_is_in_sight_and_the_new_song_comes_in_from_the_far_end() {
        let (a, b) = (song(), song());
        let mut s = song_scene();
        let dt = 1.0 / 60.0;
        let mut now = 0.0;
        while now < 4.0 {
            let before = shapes(&s);
            s.step(dt as f32, &input(&a, now));
            if now > 2.0 {
                no_jumps(&before, &s, "playing");
            }
            now += dt;
        }
        let shown_before = shapes(&s).iter().filter(|x| x.0).count();
        assert!(shown_before > 5);
        // Skipped to another song, part way in.
        let mut t = 9.13;
        let mut since = 0.0;
        while since < 10.0 {
            let before = shapes(&s);
            let looks: Vec<(f32, f32, f32, f32)> = s.children[..MAIN].iter().map(|c| (c.hue, c.sat, c.light, c.z)).collect();
            s.step(dt as f32, &input(&b, t));
            if since == 0.0 {
                // The tunnel in sight keeps its look.
                for (c, &(h, sa, l, z)) in s.children[..MAIN].iter().zip(&looks) {
                    // (Past the fog it is out of sight.)
                    if c.z > z && CAM_Z - c.z < FAR - 100.0 {
                        assert_eq!((c.hue, c.sat, c.light), (h, sa, l));
                    }
                }
            }
            no_jumps(&before, &s, &format!("{since:.2} s after the skip"));
            if since < 1.0 {
                // New shapes only come in out at the far end.
                for (i, (&(was, _, _), (is, d, _))) in before.iter().zip(shapes(&s)).enumerate() {
                    if !was && is {
                        assert!(d > FAR - 1200.0, "shape {i} came in {d:.0} deep, {since:.2} s after the skip");
                    }
                }
            }
            t += dt;
            since += dt;
        }
        assert!(s.seam.is_none());
        // The new song's tunnel has come all the way in.
        let near = s.children[MAIN..MAIN + RINGS].iter().filter(|c| c.count > 0 && CAM_Z - c.z < 2500.0).count();
        assert!(near >= 3, "{near} of the new song's rings near");
        // Lost (a song not worked out yet): what is in sight carries on too.
        let before = shapes(&s);
        s.step(dt as f32, &Input { ahead: None, ..input(&b, t) });
        no_jumps(&before, &s, "lost");
    }

    #[test]
    fn the_next_song_carries_straight_on() {
        let (a, b) = (song(), song());
        let mut s = song_scene();
        let dt = 1.0 / 60.0;
        // A's last seconds, B queued after them.
        let mut now = 24.0;
        while now < 30.0 - dt / 2.0 {
            let before = shapes(&s);
            let next = Some(Next { after: 30.0 - now, song: Some(&b), base: 0.0 });
            s.step(dt as f32, &Input { ahead: Some(Ahead { now, song: &a, next }), ..input(&a, now) });
            if now > 26.0 {
                no_jumps(&before, &s, "before");
            }
            now += dt;
        }
        for k in 0..240 {
            let before = shapes(&s);
            s.step(dt as f32, &input(&b, k as f64 * dt));
            no_jumps(&before, &s, "after");
            assert!(s.seam.is_none(), "no seam");
            // The new song's shapes, laid out before it began, keep theirs.
            for (i, g) in s.ghosts.iter().enumerate() {
                assert!(g.is_none() || CAM_Z - s.children[MAIN + i].z < RING_HIT + 300.0, "shape {i} let go");
            }
        }
    }

    /// The picture's mean brightness, 0..255.
    fn mean(s: &mut Scene) -> f32 {
        let mut out = vec![0u8; 160 * 100 * 4];
        s.draw(&mut out, 160, 100);
        out.chunks(4).map(|p| (p[0] as u32 + p[1] as u32 + p[2] as u32) as f32 / 3.0).sum::<f32>() / (160 * 100) as f32
    }

    #[test]
    fn asleep_it_dims_and_calms_when_nothing_plays_and_wakes_with_the_music() {
        let tl = song();
        for song_ahead in [false, true] {
            let mut active = Scene::with(5, Settings { song: song_ahead, ..Settings::default() });
            let mut sleepy = Scene::with(5, Settings { song: song_ahead, sleep: true, ..Settings::default() });
            let dt = 1.0 / 60.0;
            let mut now = 0.0;
            while now < 3.0 {
                active.step(dt as f32, &input(&tl, now));
                sleepy.step(dt as f32, &input(&tl, now));
                now += dt;
            }
            // Playing, Sleep looks as Active does.
            assert_eq!(mean(&mut active), mean(&mut sleepy));
            // Paused: Active glows on; Sleep fades, never by more than the limits allow.
            let paused = |now| Input { playing: false, ..input(&tl, now) };
            let mut last = mean(&mut sleepy);
            for _ in 0..(6 * 60) {
                active.step(dt as f32, &paused(now));
                sleepy.step(dt as f32, &paused(now));
                let m = mean(&mut sleepy);
                assert!((m - last).abs() <= 255.0 * MAX_LIGHT_RATE * dt as f32 + 1.0, "{last} to {m} in a frame");
                last = m;
            }
            let (a, z) = (mean(&mut active), mean(&mut sleepy));
            assert!(z < a * 0.25, "asleep {z:.1}, active {a:.1} (Song Ahead {song_ahead})");
            assert!(sleepy.speed_now() < active.speed_now() * 0.3, "asleep it drifts: {} vs {}", sleepy.speed_now(), active.speed_now());
            // Playing again: it wakes smoothly.
            let mut last = z;
            for _ in 0..(3 * 60) {
                sleepy.step(dt as f32, &input(&tl, now));
                let m = mean(&mut sleepy);
                assert!((m - last).abs() <= 255.0 * MAX_LIGHT_RATE * dt as f32 + 1.0, "{last} to {m} in a frame");
                last = m;
                now += dt;
            }
            assert_eq!(sleepy.sleep, 0.0);
            assert!(last > z * 2.0, "awake again: {last:.1} from {z:.1}");
        }
    }

    #[test]
    fn paused_it_glides_on_into_the_drift_and_eases_back_in() {
        let tl = song();
        let mut s = song_scene();
        let dt = 1.0 / 60.0;
        let mut now = 0.0;
        while now < 5.0 {
            s.step(dt as f32, &input(&tl, now));
            now += dt;
        }
        // Each frame: nothing moves backwards, the pace changes smoothly.
        let check = |s: &mut Scene, inp: &Input, what: &str| {
            let planes: Vec<f32> = s.children.iter().map(|c| c.z).collect();
            let counts: Vec<usize> = s.children.iter().map(|c| c.count).collect();
            let v = s.speed_now();
            s.step(dt as f32, inp);
            for (i, (c, (&z, &n))) in s.children.iter().zip(planes.iter().zip(&counts)).enumerate() {
                let wrapped = i < MAIN && c.z < z - LEVEL_DEPTH;
                let freshly = i >= MAIN && (n == 0 || c.count == 0);
                assert!(wrapped || freshly || c.z >= z - 0.01, "{what}: {i} went back from {z:.1} to {:.1}", c.z);
            }
            assert!((s.speed_now() - v).abs() < 0.03 * SONG_SPEED, "{what}: the pace jumped from {v:.0} to {:.0}", s.speed_now());
        };
        // Paused: the heard clock creeps on a little and stops.
        let lit = |s: &Scene| s.children[MAIN..].iter().filter(|c| c.count > 0 && c.light > 0.01).count();
        assert!(lit(&s) > 0);
        for k in 0..(4 * 60) {
            let held = now + (k as f64 * dt).min(0.2);
            check(&mut s, &Input { playing: false, ..input(&tl, held) }, "paused");
        }
        assert_eq!(lit(&s), 0, "the song's shapes have faded");
        assert!(s.speed_now() < SONG_SPEED * 0.2, "drifting: {}", s.speed_now());
        // Paused for good, it is Classic paused: the same pace and the same lights.
        let mut classic = Scene::with(5, Settings::default());
        for _ in 0..(6 * 60) {
            classic.step(dt as f32, &Input { playing: false, ..input(&tl, now) });
        }
        for _ in 0..(2 * 60) {
            s.step(dt as f32, &Input { playing: false, ..input(&tl, now) });
        }
        assert!((s.speed_now() - classic.speed_now()).abs() < 0.01, "{} vs Classic {}", s.speed_now(), classic.speed_now());
        for (a, b) in s.children[..MAIN].iter().zip(&classic.children[..MAIN]) {
            assert!((a.light - b.light).abs() < 1e-3 && (a.sat - b.sat).abs() < 1e-3 && (a.width - b.width).abs() < 1e-3, "{:?} vs Classic {:?}", (a.light, a.sat, a.width), (b.light, b.sat, b.width));
        }
        // Playing again (before the drop, which rushes in by design).
        for _ in 0..(2 * 60 + 30) {
            check(&mut s, &input(&tl, now), "playing again");
            now += dt;
        }
        assert_eq!(s.follow, 1.0);
        assert!(lit(&s) > 0, "the song's tunnel is back");
    }

    /// A song with an arc, its form worked out: a bare intro (0–16 s), a verse (–40), a build
    /// (–48), a sung chorus (–72), the verse again (–96) and the chorus again (–120).
    fn arc_song() -> Timeline {
        let parts: [(f64, u8, [u8; 6], u8, u8); 6] = [
            (16.0, 60, [60, 50, 120, 80, 40, 40], 120, 60),
            (24.0, 110, [150, 130, 170, 110, 70, 80], 110, 110),
            (8.0, 135, [150, 130, 170, 130, 110, 120], 120, 110),
            (24.0, 205, [220, 200, 160, 220, 190, 200], 230, 220),
            (24.0, 112, [150, 130, 170, 110, 70, 80], 110, 110),
            (24.0, 207, [220, 200, 160, 220, 190, 200], 230, 220),
        ];
        let mut f = Vec::new();
        for (k, &(secs, loud, bands, harmonic, lead)) in parts.iter().enumerate() {
            for i in 0..(secs / 0.02) as usize {
                let rise = if k == 2 { (i as f32 / 400.0 * 20.0) as u8 } else { 0 };
                let mut bands = bands;
                bands[analysis::LEAD] = lead;
                let mut x = Frame { loud: loud + rise + ((i * 7919) % 7) as u8, slow: loud, bands, harmonic, percussive: 120, ..Default::default() };
                if i == 0 && k > 0 {
                    x.boundary = 120;
                }
                if k > 0 && i % 25 == 0 {
                    x.hits[analysis::KICK] = 200;
                }
                if i % 25 == 12 {
                    x.hits[analysis::HAT] = 110;
                }
                f.push(x);
            }
        }
        let mut tl = Timeline::new(0.02);
        tl.put(0, &f);
        tl.end_at(f.len());
        tl.form = Some(std::sync::Arc::new(crate::orbits::form::Form::of(&tl)));
        tl
    }

    /// Plays `tl` from `from` to `to` seconds.
    fn play(s: &mut Scene, tl: &Timeline, from: f64, to: f64) {
        let dt = 1.0 / 60.0;
        let mut now = from;
        while now < to - dt / 2.0 {
            s.step(dt as f32, &input(tl, now));
            now += dt;
        }
    }

    /// The tunnel near the viewer (within `d` units): its mean width, share of points shown and
    /// lightness, and its mean hue.
    fn near(s: &Scene, d: f32) -> (f32, f32, f32, f32) {
        let c: Vec<&Child> = s.children[..MAIN].iter().filter(|c| (300.0..d).contains(&(CAM_Z - c.z))).collect();
        let n = c.len().max(1) as f32;
        let (x, y) = c.iter().fold((0.0, 0.0), |(x, y), c| (x + (c.hue * std::f32::consts::TAU).cos(), y + (c.hue * std::f32::consts::TAU).sin()));
        (
            c.iter().map(|c| c.width).sum::<f32>() / n,
            c.iter().map(|c| c.count as f32 / s.settings.points as f32).sum::<f32>() / n,
            c.iter().map(|c| c.light).sum::<f32>() / n,
            (y.atan2(x) / std::f32::consts::TAU).rem_euclid(1.0),
        )
    }

    #[test]
    fn you_feel_it_grow_a_bare_intro_is_narrow_sparse_dim_and_slow_the_chorus_full() {
        let tl = arc_song();
        let mut s = song_scene();
        play(&mut s, &tl, 0.0, 10.0);
        let (intro, intro_v) = (near(&s, 2500.0), s.speed_now());
        play(&mut s, &tl, 10.0, 62.0);
        let (chorus, chorus_v) = (near(&s, 2500.0), s.speed_now());
        println!("intro {intro:?} at {intro_v:.0}, chorus {chorus:?} at {chorus_v:.0}");
        assert!(chorus.0 > intro.0 * 1.6, "width {:.2} to {:.2}", intro.0, chorus.0);
        assert!(chorus.1 > intro.1 * 3.0, "points shown {:.2} to {:.2}", intro.1, chorus.1);
        assert!(chorus.2 > intro.2 * 2.0, "lightness {:.2} to {:.2}", intro.2, chorus.2);
        assert!(chorus_v > intro_v * 1.8, "speed {intro_v:.0} to {chorus_v:.0}");
    }

    #[test]
    fn the_build_is_seen_coming_and_the_drop_bursts_open_as_it_is_heard() {
        let tl = arc_song();
        let mut s = song_scene();
        play(&mut s, &tl, 0.0, 42.0);
        // The chorus hits at 48 s. From 42 s the build lies ahead: tighter and brighter than
        // the verse before it, and beyond it the chorus opens out.
        let (mut build, mut verse, mut beyond) = (Vec::new(), Vec::new(), Vec::new());
        let path = Path::lay(Some(&Ahead { now: 42.0, song: &tl, next: None }), SONG_SPEED, LEVELS as f32 * LEVEL_DEPTH);
        for c in &s.children[..MAIN] {
            let d = CAM_Z - c.z;
            if !(200.0..FAR).contains(&d) {
                continue;
            }
            let t = 42.0 + path.tau(d);
            if (45.0..47.8).contains(&t) {
                build.push((c.width, c.light));
            } else if t < 43.0 {
                verse.push((c.width, c.light));
            } else if t > 48.5 {
                beyond.push((c.width, c.light));
            }
        }
        let mean = |v: &[(f32, f32)]| (v.iter().map(|x| x.0).sum::<f32>() / v.len().max(1) as f32, v.iter().map(|x| x.1).sum::<f32>() / v.len().max(1) as f32);
        let (b, v, a) = (mean(&build), mean(&verse), mean(&beyond));
        println!("verse {v:?}, build {b:?}, chorus beyond {a:?}");
        assert!(!build.is_empty() && !beyond.is_empty());
        assert!(b.1 > v.1 + 0.05, "the build is brighter: {:.2} vs {:.2}", b.1, v.1);
        assert!(a.0 > b.0 * 1.3, "beyond the build it opens out: {:.2} vs {:.2}", a.0, b.0);
        // As the drop is heard: it bursts open, faster.
        play(&mut s, &tl, 42.0, 47.9);
        let (v0, w0) = (s.speed_now(), near(&s, 1200.0).0);
        assert_eq!(s.burst, 0.0);
        play(&mut s, &tl, 47.9, 48.3);
        assert!(s.burst > 0.5, "burst {}", s.burst);
        assert!(s.speed_now() > v0 * 1.3, "it rushes: {v0:.0} to {:.0}", s.speed_now());
        play(&mut s, &tl, 48.3, 48.7);
        assert!(near(&s, 1200.0).0 > w0 + 0.15, "it opens: {w0:.2} to {:.2}", near(&s, 1200.0).0);
    }

    #[test]
    fn the_voice_is_a_ribbon_ahead_where_it_sings() {
        let tl = arc_song();
        let mut s = song_scene();
        play(&mut s, &tl, 0.0, 44.0);
        // The chorus is sung from 48 s: its ribbon is out ahead, not before it.
        let path = Path::lay(Some(&Ahead { now: 44.0, song: &tl, next: None }), SONG_SPEED, LEVELS as f32 * LEVEL_DEPTH);
        let ribbon: Vec<f64> = s.children[MAIN + EVENTS..].iter().filter(|c| c.count > 0 && c.light > 0.05).map(|c| 44.0 + path.tau(CAM_Z - c.z)).collect();
        assert!(ribbon.len() >= 5, "{ribbon:?}");
        assert!(ribbon.iter().all(|&t| t > 47.0), "{ribbon:?}");
        play(&mut s, &tl, 44.0, 55.0);
        let lit = s.children[MAIN + EVENTS..].iter().filter(|c| c.count > 0 && c.light > 0.2).count();
        assert!(lit >= 20, "{lit} slices while it sings");
        play(&mut s, &tl, 55.0, 85.0);
        let lit = s.children[MAIN + EVENTS..].iter().filter(|c| c.count > 0 && c.light > 0.05).count();
        assert_eq!(lit, 0, "none in the verse");
    }

    #[test]
    fn a_chorus_that_comes_back_looks_the_same_and_the_verse_otherwise() {
        let tl = arc_song();
        let form = tl.form.as_ref().unwrap();
        let look = |t: f64| form.at_time(t).unwrap().cluster;
        assert_eq!(look(60.0), look(108.0));
        assert_eq!(look(30.0), look(84.0));
        assert_ne!(look(30.0), look(60.0));
        let mut s = song_scene();
        play(&mut s, &tl, 0.0, 34.0);
        let (verse1, fam_v1) = (near(&s, 2500.0), s.families);
        play(&mut s, &tl, 34.0, 66.0);
        let (chorus1, fam_c1) = (near(&s, 2500.0), s.families);
        play(&mut s, &tl, 66.0, 90.0);
        let verse2 = near(&s, 2500.0);
        play(&mut s, &tl, 90.0, 114.0);
        let (chorus2, fam_c2) = (near(&s, 2500.0), s.families);
        println!("verse {verse1:?} / {verse2:?}, chorus {chorus1:?} / {chorus2:?}");
        let hue_gap = |a: f32, b: f32| hue_diff(a, b).abs();
        assert!(hue_gap(chorus1.3, chorus2.3) < 0.03, "chorus hues {:.3} {:.3}", chorus1.3, chorus2.3);
        assert!(hue_gap(verse1.3, verse2.3) < 0.03, "verse hues {:.3} {:.3}", verse1.3, verse2.3);
        assert!(hue_gap(verse1.3, chorus1.3) > 0.08, "verse {:.3} and chorus {:.3}", verse1.3, chorus1.3);
        assert!((chorus1.0 - chorus2.0).abs() < 0.1 && (chorus1.2 - chorus2.2).abs() < 0.05);
        // The same family of shapes each time the chorus comes round, another for the verse.
        let shared = |a: &[Option<u64>; LEVELS], b: &[Option<u64>; LEVELS]| a.iter().filter(|x| x.is_some() && b.contains(x)).count();
        assert!(shared(&fam_c1, &fam_c2) > 0, "{fam_c1:?} {fam_c2:?}");
        assert_eq!(shared(&fam_v1, &fam_c1).min(1), shared(&fam_v1, &fam_c1).min(1) * 0, "{fam_v1:?} {fam_c1:?}");
    }

    #[test]
    fn a_planes_shade_shimmers_with_the_pitch_of_its_moment() {
        // The same song, but the high ranges ring out every other second.
        let mut tl = arc_song();
        for (i, f) in tl.frames.iter_mut().enumerate() {
            if (i / 50) % 2 == 0 {
                f.bands[4] = 40;
                f.bands[analysis::AIR] = 30;
                f.bands[analysis::LEAD] = 60;
            }
        }
        tl.form = Some(std::sync::Arc::new(crate::orbits::form::Form::of(&tl)));
        let mut s = song_scene();
        play(&mut s, &tl, 0.0, 30.0);
        let path = Path::lay(Some(&Ahead { now: 30.0, song: &tl, next: None }), SONG_SPEED, LEVELS as f32 * LEVEL_DEPTH);
        let (mut bright, mut dull) = (Vec::new(), Vec::new());
        for c in &s.children[..MAIN] {
            let d = CAM_Z - c.z;
            if !(300.0..FAR).contains(&d) {
                continue;
            }
            let t = 30.0 + path.tau(d);
            if t > 40.0 {
                continue;
            }
            if ((t / 1.0) as usize) % 2 == 1 {
                bright.push(c);
            } else {
                dull.push(c);
            }
        }
        let m = |v: &[&Child], f: fn(&Child) -> f32| v.iter().map(|c| f(c)).sum::<f32>() / v.len().max(1) as f32;
        println!("high: sat {:.2} light {:.2}; low: sat {:.2} light {:.2}", m(&bright, |c| c.sat), m(&bright, |c| c.light), m(&dull, |c| c.sat), m(&dull, |c| c.light));
        assert!(m(&bright, |c| c.sat) > m(&dull, |c| c.sat) + 0.08);
        assert!(m(&bright, |c| c.light) > m(&dull, |c| c.light) + 0.02);
        // One colour family: against each subset's own hue, the section's planes stay close.
        let off: Vec<f32> = bright.iter().chain(&dull).map(|c| hue_diff(s.hues[c.subset], c.hue)).collect();
        let spread = off.iter().map(|h| hue_diff(off[0], *h).abs()).fold(0.0f32, f32::max);
        assert!(spread < 0.2, "hues spread {spread:.2}");
    }

    /// Real songs (`MEDU_ORBITS_SONGS=a.mp3:b.mp3 MEDU_ORBITS_PNG=dir cargo test --release
    /// real_song_grid -- --ignored --nocapture`): their form, the tunnel's width, points shown
    /// and lightness in each section, the step's cost, and a grid of frames for each, at the
    /// intro, the build, just before the drop, the drop, the verse and chorus and the two again.
    #[test]
    #[ignore]
    fn real_song_grid() {
        use crate::orbits::analysis::Decoder;
        let songs = std::env::var("MEDU_ORBITS_SONGS").expect("MEDU_ORBITS_SONGS");
        let dir = std::env::var_os("MEDU_ORBITS_PNG").map(std::path::PathBuf::from);
        for (n, file) in songs.split(':').enumerate() {
            let mut dec = Decoder::new(Box::new(std::fs::File::open(file).unwrap())).unwrap();
            let mut pcm = Vec::new();
            while dec.read(&mut pcm, 1 << 20).unwrap() {}
            let mut tl = analysis::analyse(&pcm, dec.rate);
            let t = std::time::Instant::now();
            let form = crate::orbits::form::Form::of(&tl);
            let form_ms = t.elapsed().as_secs_f64() * 1000.0;
            let hop = tl.hop as f64;
            println!("\nSong {n}: {:.0} s, form in {form_ms:.1} ms, drops at {:?} s", tl.duration(), form.drops.iter().map(|&d| (d as f64 * hop * 10.0).round() / 10.0).collect::<Vec<_>>());
            for s in &form.sections {
                println!("  {:6.1}-{:6.1} s  look {}  energy {:.2}", s.start as f64 * hop, s.end as f64 * hop, s.cluster, s.energy);
            }
            let sections = form.sections.clone();
            let drops = form.drops.clone();
            tl.form = Some(std::sync::Arc::new(form));
            // The moments to show.
            let mid = |s: &crate::orbits::form::Section| (s.start + (s.end - s.start) * 2 / 5) as f64 * hop;
            let mut looks: Vec<(u8, f32, usize)> = Vec::new();
            for s in &sections {
                match looks.iter_mut().find(|l| l.0 == s.cluster) {
                    Some(l) => {
                        l.1 += s.energy;
                        l.2 += 1;
                    }
                    None => looks.push((s.cluster, s.energy, 1)),
                }
            }
            let loudest = looks.iter().filter(|l| l.2 >= 2).max_by(|a, b| (a.1 / a.2 as f32).total_cmp(&(b.1 / b.2 as f32))).or(looks.iter().max_by(|a, b| a.1.total_cmp(&b.1))).map(|l| l.0).unwrap_or(0);
            // The verse: another look that comes back, not the intro's if there is a choice.
            let first = sections[0].cluster;
            let other = looks
                .iter()
                .filter(|l| l.0 != loudest && l.2 >= 2 && l.0 != first)
                .max_by_key(|l| l.2)
                .or(looks.iter().find(|l| l.0 != loudest && l.0 != first))
                .or(looks.iter().find(|l| l.0 != loudest))
                .map(|l| l.0);
            let of = |c: Option<u8>, k: usize| sections.iter().filter(|s| Some(s.cluster) == c && s.start > 0).nth(k).map(mid);
            let drop = drops.first().map(|&d| d as f64 * hop);
            let intro = mid(&sections[0]).min(8.0).min(drop.map_or(f64::MAX, |d| d - 6.0)).max(1.0);
            let mut moments: Vec<(&str, f64)> = vec![("intro", intro)];
            if let Some(d) = drop {
                moments.extend([("build", d - 4.0), ("before-drop", d - 0.7), ("drop", d + 0.5)]);
            }
            for (name, t) in [("verse-1", of(other, 0)), ("chorus-1", of(Some(loudest), 0)), ("verse-2", of(other, 1)), ("chorus-2", of(Some(loudest), 1))] {
                if let Some(t) = t {
                    moments.push((name, t));
                }
            }
            moments.retain(|m| m.1 > 0.5);
            moments.sort_by(|a, b| a.1.total_cmp(&b.1));
            // Play it through, as heard.
            let mut s = Scene::with(7, Settings { song: true, ..Settings::default() });
            let (w, h) = (480usize, 300usize);
            let mut out = vec![0u8; w * h * 4];
            let mut tiles: Vec<(String, Vec<u8>)> = Vec::new();
            let dt = 1.0 / 60.0;
            let (mut cost, mut most, mut steps) = (std::time::Duration::ZERO, std::time::Duration::ZERO, 0);
            let mut per: Vec<(f64, (f32, f32, f32, f32))> = Vec::new();
            let end = moments.last().map_or(0.0, |m| m.1).max(sections.last().map_or(0.0, |s| s.end as f64 * hop - 1.0));
            let mut now = 0.0;
            let mut k = 0;
            while now < end {
                let t = std::time::Instant::now();
                s.step(dt as f32, &input(&tl, now));
                let e = t.elapsed();
                cost += e;
                most = most.max(e);
                steps += 1;
                if sections.iter().any(|x| ((now / hop) as usize) == (x.start + x.end) / 2) {
                    per.push((now, near(&s, 2500.0)));
                }
                while k < moments.len() && now >= moments[k].1 {
                    s.draw(&mut out, w, h);
                    tiles.push((format!("{} {:.1}s", moments[k].0, now), out.clone()));
                    k += 1;
                }
                now += dt;
            }
            println!("  step: {:.3} ms a frame on average, {:.3} ms at most", cost.as_secs_f64() * 1000.0 / steps as f64, most.as_secs_f64() * 1000.0);
            for (t, (wd, dn, li, hu)) in &per {
                let sec = sections.iter().find(|x| (x.start as f64 * hop..x.end as f64 * hop).contains(t)).unwrap();
                println!("  at {t:6.1} s (look {}, energy {:.2}): width {wd:.2}, points shown {:.0}%, lightness {li:.2}, hue {hu:.2}", sec.cluster, sec.energy, dn * 100.0);
            }
            for (name, _) in &tiles {
                println!("  tile: {name}");
            }
            if let Some(dir) = &dir {
                let cols = 4;
                let rows = tiles.len().div_ceil(cols);
                let mut grid = image::RgbaImage::new((w * cols + 4 * (cols - 1)) as u32, (h * rows + 4 * (rows.max(1) - 1)) as u32);
                for (i, (_, px)) in tiles.iter().enumerate() {
                    let (cx, cy) = ((i % cols) * (w + 4), (i / cols) * (h + 4));
                    let tile = image::RgbaImage::from_raw(w as u32, h as u32, px.clone()).unwrap();
                    image::imageops::overlay(&mut grid, &tile, cx as i64, cy as i64);
                }
                let path = dir.join(format!("song-ahead-grid-{n}.png"));
                grid.save(&path).unwrap();
                println!("  grid: {}", path.display());
            }
        }
    }

    #[test]
    fn classic_takes_no_notice_of_the_song() {
        let tl = song();
        let mut a = Scene::with(5, Settings::default());
        let mut b = Scene::with(5, Settings::default());
        for k in 0..240 {
            let now = k as f64 / 60.0;
            a.step(1.0 / 60.0, &input(&tl, now));
            b.step(1.0 / 60.0, &Input { ahead: None, ..input(&tl, now) });
        }
        assert_eq!(a.follow, 0.0);
        let (mut x, mut y) = (vec![0u8; 320 * 200 * 4], vec![0u8; 320 * 200 * 4]);
        a.draw(&mut x, 320, 200);
        b.draw(&mut y, 320, 200);
        assert!(x == y, "Classic looks the same with or without the song known");
    }

    /// Frames of Song Ahead for a look (`MEDU_ORBITS_PNG=dir cargo test --release song_ahead_look
    /// -- --ignored --nocapture`), and their cost.
    #[test]
    #[ignore]
    fn song_ahead_look() {
        let tl = song();
        let mut s = song_scene();
        let (w, h) = (960usize, 600usize);
        let mut out = vec![0u8; w * h * 4];
        let dir = std::env::var_os("MEDU_ORBITS_PNG");
        let mut cost = std::time::Duration::ZERO;
        let mut frames = 0;
        for k in 0..(13 * 60) {
            let now = k as f64 / 60.0;
            let t = std::time::Instant::now();
            s.step(1.0 / 60.0, &input(&tl, now));
            s.draw(&mut out, w, h);
            cost += t.elapsed();
            frames += 1;
            if k % 60 == 0 {
                let lights: f32 = s.children[..MAIN].iter().map(|c| c.light).sum::<f32>() / MAIN as f32;
                println!("{now:.0} s: exposure {:.2}, light shown {:.0}, mean lightness {lights:.2}, rings {}", s.exposure, s.shown.unwrap_or(0.0), s.children[MAIN..MAIN + RINGS].iter().filter(|c| c.count > 0).count());
            }
            if let Some(dir) = &dir {
                // Before the drop, just before a kick, on it, and in the drop.
                for (at, name) in [(5.9, "quiet"), (6.0, "kick"), (7.5, "drop-ahead"), (10.0, "drop")] {
                    if (now - at).abs() < 0.5 / 60.0 {
                        let img = image::RgbaImage::from_raw(w as u32, h as u32, out.clone()).unwrap();
                        img.save(std::path::Path::new(dir).join(format!("song-ahead-{name}.png"))).unwrap();
                    }
                }
            }
        }
        println!("Song Ahead {w}x{h}: {:.2} ms a frame (step + draw)", cost.as_secs_f64() * 1000.0 / frames as f64);
    }
}
