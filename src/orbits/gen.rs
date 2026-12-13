//! The orbit generator: a port of AudiOrbits' level worker (js/worker/levelWorker.js, by
//! Hexxon, GPLv3). Each level is a set of subsets of points from Barry Martin's Hopalong
//! iteration (one of three variants), with its parameters a–e drawn at random between the
//! wallpaper's default limits, rescaled to ±`SCALE` and opened up in the middle (its "tunnel").

/// Half the width a level is scaled to (AudiOrbits' `scaling_factor`).
pub const SCALE: f32 = 1800.0;
/// The tunnel's inner and outer radius, as fractions of `SCALE` (its defaults, 2 %).
const TUNNEL_INNER: f32 = 0.02;
const TUNNEL_OUTER: f32 = 0.02;

/// The parameters' limits (AudiOrbits' project defaults).
const A: (f32, f32) = (-25.0, 25.0);
const B: (f32, f32) = (0.25, 1.7);
const C: (f32, f32) = (5.0, 16.0);
const D: (f32, f32) = (1.0, 9.0);
const E: (f32, f32) = (1.0, 10.0);

/// A small, fast generator, the same on every computer for the same seed.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed ^ 0x9e37_79b9_7f4a_7c15)
    }

    /// The next number in 0..1.
    pub fn next(&mut self) -> f32 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        (z >> 40) as f32 / (1u64 << 24) as f32
    }

    fn between(&mut self, (lo, hi): (f32, f32)) -> f32 {
        lo + self.next() * (hi - lo)
    }
}

/// A level's parameters a–e and its variant: its family of shapes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    choice: f32,
}

/// Parameters drawn at random between the limits.
pub fn params(rng: &mut Rng) -> Params {
    let (a, b, c, d, e) = (rng.between(A), rng.between(B), rng.between(C), rng.between(D), rng.between(E));
    Params { a, b, c, d, e, choice: rng.next() }
}

/// One level: `subsets` runs of `points` (x, y) pairs each, subset after subset.
pub fn level(rng: &mut Rng, subsets: usize, points: usize, out: &mut Vec<[f32; 2]>) {
    let p = params(rng);
    level_with(p, rng, subsets, points, out);
}

/// One level of the family `p` (Song Ahead: a section's look), each subset starting where
/// `rng` says.
pub fn level_with(p: Params, rng: &mut Rng, subsets: usize, points: usize, out: &mut Vec<[f32; 2]>) {
    out.clear();
    out.reserve(subsets * points);
    let Params { a, b, c, d, e, choice } = p;
    let (mut x_min, mut x_max, mut y_min, mut y_max) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let (a, b, c, d, e) = (a as f64, b as f64, c as f64, d as f64, e as f64);
    for s in 0..subsets {
        // Each subset starts somewhere else.
        let mut x = s as f64 / 100.0 * (0.5 - rng.next() as f64);
        let mut y = s as f64 / 100.0 * (0.5 - rng.next() as f64);
        for _ in 0..points {
            let r = (b * x - c).abs().sqrt();
            let z = if choice < 0.5 {
                d + r
            } else if choice < 0.75 {
                d + r.sqrt()
            } else {
                d + (2.0 + r).ln()
            };
            let x1 = if x > 0.0 {
                y - z
            } else if x == 0.0 {
                y
            } else {
                y + z
            };
            x_min = x_min.min(x);
            x_max = x_max.max(x);
            y_min = y_min.min(y);
            y_max = y_max.max(y);
            y = a - x;
            x = x1 + e;
            out.push([x as f32, y as f32]);
        }
    }
    let scale_x = 2.0 * SCALE as f64 / (x_max - x_min).max(1e-9);
    let scale_y = 2.0 * SCALE as f64 / (y_max - y_min).max(1e-9);
    for p in out.iter_mut() {
        let mut x = (scale_x * (p[0] as f64 - x_min) - SCALE as f64) as f32;
        let mut y = (scale_y * (p[1] as f64 - y_min) - SCALE as f64) as f32;
        // Points near the middle are moved outwards, leaving a tunnel to fly down.
        let dist = (x * x + y * y).sqrt() / SCALE;
        if dist < TUNNEL_INNER && dist > 0.0 {
            let scaling = dist / TUNNEL_INNER;
            let outer = scaling / TUNNEL_OUTER;
            x = x / scaling + x * outer;
            y = y / scaling + y * outer;
        }
        if !x.is_finite() || !y.is_finite() {
            x = SCALE * 4.0;
            y = SCALE * 4.0;
        }
        *p = [x, y];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_seed_makes_the_same_level() {
        let (mut one, mut two, mut other) = (Vec::new(), Vec::new(), Vec::new());
        level(&mut Rng::new(7), 4, 500, &mut one);
        level(&mut Rng::new(7), 4, 500, &mut two);
        level(&mut Rng::new(8), 4, 500, &mut other);
        assert_eq!(one.len(), 2000);
        assert_eq!(one, two);
        assert_ne!(one, other);
    }

    #[test]
    fn levels_fill_their_square_and_keep_the_middle_open() {
        for seed in 0..40 {
            let mut pts = Vec::new();
            level(&mut Rng::new(seed), 12, 400, &mut pts);
            assert!(pts.iter().all(|p| p[0].is_finite() && p[1].is_finite()));
            // Rescaled to ±SCALE (the tunnel only pushes points outwards).
            let inside = pts.iter().filter(|p| p[0].abs() <= SCALE * 1.001 && p[1].abs() <= SCALE * 1.001).count();
            assert!(inside > pts.len() * 9 / 10, "seed {seed}: {inside} of {} inside", pts.len());
            let x_span = pts.iter().map(|p| p[0]).fold(f32::MIN, f32::max) - pts.iter().map(|p| p[0]).fold(f32::MAX, f32::min);
            assert!(x_span > SCALE, "seed {seed}: spans only {x_span}");
            // The tunnel: nothing is left right in the middle.
            assert!(pts.iter().all(|p| (p[0] * p[0] + p[1] * p[1]).sqrt() >= SCALE * TUNNEL_INNER * 0.999 || (p[0] == 0.0 && p[1] == 0.0)));
        }
    }

    #[test]
    fn the_generator_is_even_enough() {
        let mut r = Rng::new(1);
        let n = 10_000;
        let mean = (0..n).map(|_| r.next()).sum::<f32>() / n as f32;
        assert!((mean - 0.5).abs() < 0.02, "{mean}");
        assert!((0..n).all(|_| (0.0..1.0).contains(&r.next())));
    }
}
