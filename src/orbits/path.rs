//! Song Ahead: the tunnel in front of the viewer is the song still to come. Depth is time: the
//! orbits `d` units ahead show the music heard `tau(d)` seconds from now, so whatever is seen
//! coming reaches the viewer as it is heard.
//!
//! The flight speed follows the song (`speed_factor`: faster where it is loud, so a drop
//! rushes in), and the depth of each moment ahead is the distance flown until then: the sum of
//! the speeds over the time between (`Path`). The camera flies at the speed of the moment
//! heard, so what is laid out ahead keeps its place as it comes in.

use super::analysis::{Frame, Timeline};
use super::form::Shape;

/// Seconds between the steps the path is worked out at.
const TAB: f64 = 0.02;
/// Seconds of song laid out at most.
const MOST: f64 = 24.0;

/// The next song, after this one.
pub struct Next<'a> {
    /// Seconds from now it begins.
    pub after: f64,
    pub song: Option<&'a Timeline>,
    /// Where in it it begins.
    pub base: f64,
}

/// The song heard now and what follows it, as far as they are known.
pub struct Ahead<'a> {
    /// Seconds into the song heard as the picture shows.
    pub now: f64,
    pub song: &'a Timeline,
    pub next: Option<Next<'a>>,
}

impl Ahead<'_> {
    /// Which song `tau` seconds ahead falls in (0: this, 1: the next) and where in it.
    fn locate(&self, tau: f64) -> (usize, f64) {
        match &self.next {
            Some(n) if tau >= n.after => (1, n.base + tau - n.after),
            _ => (0, self.now + tau),
        }
    }

    fn timeline(&self, which: usize) -> Option<&Timeline> {
        if which == 0 {
            Some(self.song)
        } else {
            self.next.as_ref().and_then(|n| n.song)
        }
    }

    /// The music `tau` seconds from now, if it is known (None past the end, or not worked out).
    pub fn frame(&self, tau: f64) -> Option<&Frame> {
        let (which, t) = self.locate(tau);
        self.timeline(which)?.at(t)
    }

    /// The song's shape `tau` seconds from now (its form; None where it isn't known).
    pub fn shape(&self, tau: f64) -> Option<Shape> {
        let (which, t) = self.locate(tau);
        let tl = self.timeline(which)?;
        tl.at(t)?;
        tl.form.as_ref()?.at_time(t)
    }

    /// A drop of the song heard between `tau0` and `tau1` seconds from now, and how far
    /// ahead it is.
    pub fn drop_between(&self, tau0: f64, tau1: f64) -> Option<f64> {
        let split = self.next.as_ref().map_or(f64::INFINITY, |n| n.after);
        if tau0 < split {
            if let Some(t) = self.song.form.as_ref().and_then(|f| f.drop_between(self.now + tau0, self.now + tau1.min(split))) {
                return Some(t - self.now);
            }
        }
        let n = self.next.as_ref()?;
        let f = n.song?.form.as_ref()?;
        f.drop_between(n.base + tau0 - n.after, n.base + tau1 - n.after).map(|t| t - n.base + n.after)
    }

    /// Each known frame from `tau0` to `tau1` seconds ahead, with how far ahead it is and an id
    /// that stays its own while it comes in.
    pub fn each(&self, tau0: f64, tau1: f64, mut f: impl FnMut(f64, u64, &Frame)) {
        let split = self.next.as_ref().map_or(f64::INFINITY, |n| n.after);
        if tau0 < split {
            let hop = self.song.hop as f64;
            for (t, fr) in self.song.span(self.now + tau0, self.now + tau1.min(split - 1e-9)) {
                f(t - self.now, (t / hop).round() as u64, fr);
            }
        }
        if let Some(n) = &self.next {
            if tau1 >= n.after {
                if let Some(song) = n.song {
                    let hop = song.hop as f64;
                    for (t, fr) in song.span(n.base + (tau0 - n.after).max(0.0), n.base + tau1 - n.after) {
                        f(t - n.base + n.after, (1 << 40) + (t / hop).round() as u64, fr);
                    }
                }
            }
        }
    }

    /// Section changes from now to `tau` seconds ahead (a new song is one).
    #[cfg(test)]
    pub fn sections(&self, tau: f64) -> u32 {
        let mut n = 0;
        self.each(1e-9, tau, |_, _, f| n += (f.boundary > 0) as u32);
        if self.next.as_ref().is_some_and(|x| tau >= x.after) {
            n += 1;
        }
        n
    }
}

/// How fast it flies at a moment of the song, against its usual speed: quiet parts drift,
/// loud ones rush.
pub fn speed_factor(f: Option<&Frame>) -> f32 {
    f.map_or(1.0, |f| 0.7 + 0.6 * f.slow as f32 / 255.0)
}

/// The same from the song's form, against the song's own range: a sparse intro drifts at half
/// the usual speed, the full chorus or drop rushes at half as fast again.
pub fn speed_of(s: &Shape) -> f32 {
    0.5 + 1.0 * s.drive()
}

/// How strongly kicks just before `tau` push, 0 to 1: each swells smoothly to its peak 60 ms
/// after it is heard and has gone a third of a second later.
pub fn pulse(ahead: Option<&Ahead>, tau: f64) -> f32 {
    const PEAK: f32 = 0.06;
    let Some(a) = ahead else { return 0.0 };
    (0..18)
        .filter_map(|j| {
            let back = j as f64 * TAB;
            let f = a.frame(tau - back)?;
            let x = back as f32 / PEAK;
            Some(f.hits[crate::orbits::analysis::KICK] as f32 / 255.0 * x * (1.0 - x).exp())
        })
        .fold(0.0, f32::max)
}

/// The depth of each moment ahead.
pub struct Path {
    /// Depth at `k * TAB` seconds ahead.
    depth: Vec<f32>,
    /// Units a second now, and past the end of the table.
    pub v_now: f32,
    v_last: f32,
}

impl Path {
    /// Laid out for `ahead` at `speed` units a second (the usual), to `far` units deep.
    pub fn lay(ahead: Option<&Ahead>, speed: f32, far: f32) -> Path {
        let v = |tau: f64| {
            speed
                * match ahead.and_then(|a| a.shape(tau)) {
                    Some(s) => speed_of(&s),
                    None => speed_factor(ahead.and_then(|a| a.frame(tau))),
                }
        };
        let mut depth = Vec::with_capacity(512);
        depth.push(0.0);
        let mut d = 0.0f32;
        let mut k = 0;
        let mut last = v(0.0);
        while d < far && (k as f64) * TAB < MOST {
            last = v(k as f64 * TAB);
            d += last * TAB as f32;
            depth.push(d);
            k += 1;
        }
        Path { depth, v_now: v(0.0), v_last: last.max(1.0) }
    }

    /// How deep the moment `tau` seconds ahead is (behind the viewer when negative).
    pub fn depth(&self, tau: f64) -> f32 {
        if tau <= 0.0 {
            return self.v_now * tau as f32;
        }
        let x = tau / TAB;
        let i = x.floor() as usize;
        if i + 1 >= self.depth.len() {
            let end = (self.depth.len() - 1) as f64 * TAB;
            return self.depth[self.depth.len() - 1] + self.v_last * (tau - end) as f32;
        }
        let f = (x - i as f64) as f32;
        self.depth[i] + (self.depth[i + 1] - self.depth[i]) * f
    }

    /// How many seconds ahead the moment `depth` units deep is.
    pub fn tau(&self, depth: f32) -> f64 {
        if depth <= 0.0 {
            return depth as f64 / self.v_now.max(1.0) as f64;
        }
        let last = self.depth.len() - 1;
        if depth >= self.depth[last] {
            return last as f64 * TAB + ((depth - self.depth[last]) / self.v_last) as f64;
        }
        let i = self.depth.partition_point(|&d| d <= depth).max(1) - 1;
        let span = (self.depth[i + 1] - self.depth[i]).max(1e-6);
        (i as f64 + ((depth - self.depth[i]) / span) as f64) * TAB
    }

    /// Seconds of song a stretch `units` deep at `depth` covers.
    pub fn width(&self, depth: f32, units: f32) -> f64 {
        self.tau(depth + units / 2.0) - self.tau((depth - units / 2.0).max(0.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(frames: Vec<Frame>) -> Timeline {
        let mut t = Timeline::new(0.02);
        t.put(0, &frames);
        t.end_at(frames.len());
        t
    }

    #[test]
    fn depth_and_time_go_both_ways() {
        // Nothing known: the usual speed throughout.
        let p = Path::lay(None, 500.0, 7000.0);
        assert!((p.depth(2.0) - 1000.0).abs() < 0.1);
        assert!((p.tau(1000.0) - 2.0).abs() < 1e-4);
        assert!((p.depth(-0.2) + 100.0).abs() < 0.1, "behind, at the speed of now");
        assert!((p.tau(20_000.0) - 40.0).abs() < 1e-3, "past the table: on at its last speed");
        // A song quiet for 2 s, then loud: the loud part is laid out longer.
        let mut f = vec![Frame::default(); 1000];
        for x in &mut f[100..] {
            x.slow = 255;
        }
        let tl = song(f);
        let a = Ahead { now: 0.0, song: &tl, next: None };
        let p = Path::lay(Some(&a), 500.0, 7000.0);
        assert!((p.depth(2.0) - 700.0).abs() < 1.0, "{}", p.depth(2.0));
        assert!((p.depth(3.0) - 1350.0).abs() < 1.0, "{}", p.depth(3.0));
        for tau in [0.0, 0.37, 1.99, 2.01, 5.5, 13.0] {
            assert!((p.tau(p.depth(tau)) - tau).abs() < 1e-3, "{tau}");
        }
        assert!(p.width(1350.0, 100.0) < p.width(350.0, 100.0), "a loud stretch is less time per unit");
    }

    /// Fly through a path laid again each frame, as the scene does: something laid out ahead
    /// reaches the viewer when its time comes, whatever the speeds between.
    #[test]
    fn what_is_laid_ahead_arrives_when_it_is_heard() {
        let mut f = vec![Frame::default(); 2000];
        for (i, x) in f.iter_mut().enumerate() {
            x.slow = ((i as f32 * 0.37).sin() * 127.0 + 128.0) as u8;
        }
        let tl = song(f);
        let hit = 6.0;
        let dt = 1.0 / 60.0;
        let mut now = 0.0;
        let p = Path::lay(Some(&Ahead { now, song: &tl, next: None }), 500.0, 7000.0);
        // Something placed where the moment is, then carried towards the viewer frame by frame.
        let mut depth = p.depth(hit);
        while now + dt <= hit + 1e-9 {
            let p = Path::lay(Some(&Ahead { now, song: &tl, next: None }), 500.0, 7000.0);
            depth -= p.v_now * dt as f32;
            now += dt;
            // It is where the path says the moment is, all the way in.
            let p2 = Path::lay(Some(&Ahead { now, song: &tl, next: None }), 500.0, 7000.0);
            assert!((depth - p2.depth(hit - now)).abs() < 12.0, "at {now:.2}: {depth} vs {}", p2.depth(hit - now));
        }
        assert!(depth.abs() < 12.0, "arrives at {depth} units off (about {:.0} ms)", depth / 500.0 * 1000.0);
    }

    #[test]
    fn the_next_song_follows_on() {
        let mut a = vec![Frame::default(); 500];
        a[400].hits[0] = 9;
        a[450].boundary = 40;
        let mut b = vec![Frame::default(); 500];
        b[10].hits[0] = 7;
        let (a, b) = (song(a), song(b));
        // 7 s into a 10 s song; the next starts at its beginning when this one ends.
        let ahead = Ahead { now: 7.0, song: &a, next: Some(Next { after: 3.0, song: Some(&b), base: 0.0 }) };
        let mut hits = Vec::new();
        ahead.each(0.0, 5.0, |tau, id, f| {
            if f.hits[0] > 0 {
                hits.push((tau, id, f.hits[0]));
            }
        });
        assert_eq!(hits.len(), 2);
        assert!((hits[0].0 - 1.0).abs() < 1e-6 && hits[0].2 == 9);
        assert!((hits[1].0 - 3.2).abs() < 1e-6 && hits[1].2 == 7);
        assert_ne!(hits[0].1, hits[1].1);
        assert_eq!(ahead.frame(3.2).unwrap().hits[0], 7);
        assert_eq!(ahead.sections(2.0), 1);
        assert_eq!(ahead.sections(4.0), 2, "the next song is a section of its own");
        // Not known yet (or past the last song): nothing.
        let alone = Ahead { now: 7.0, song: &a, next: None };
        assert!(alone.frame(3.5).is_none());
    }
}
