//! Crossfades: one track coming in while the one before it goes out.
//!
//! The engine decodes both into the same stream for the length of the overlap and mixes them
//! there, each at its own level (`levels`), each with its own gain and equaliser. Everything
//! after that (pause, the listener's volume, the tuner's static, what is played over a
//! station) acts on the mixed stream, so it acts on both at once and multiplies with them.
//!
//! Ordinary playback crossfades by the listener's setting, as a track plays to its end
//! (`ordinary`). On a MĒDU FM station the server decides, item by item.

use std::f64::consts::FRAC_PI_2;

/// How the two meet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    /// Song into song: one fades out as the other fades in, at equal power, so the level
    /// doesn't dip half way.
    Equal,
    /// The hosts, an ad or a jingle after a song: in at full level at once; only the tail of
    /// what was on fades out underneath it.
    CutIn,
    /// The hosts finishing their talk over the start of the next song: the talk plays on at
    /// full level to its end, while the song comes in at this much of its level, held there,
    /// and rises to full over the overlap's last second.
    Under(f32),
}

/// A crossfade into a track, as the engine is asked for it with that track.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crossfade {
    /// How long the two overlap (seconds).
    pub secs: f64,
    pub shape: Shape,
    /// Where in the track before it the overlap begins (seconds). None: `secs` before that
    /// track's end.
    pub begin: Option<f64>,
}

/// The overlap begins this late at most (seconds) after its place, or not at all (the next
/// track came too late to be ready): then the track before plays to its end as usual.
pub const LATE: f64 = 0.25;
/// What plays on at full level is let go over this long at the very end of the overlap
/// (seconds), should its file still have sound in it then: no click.
const LET_GO: f64 = 0.03;
/// A track must be at least this many times the crossfade's length to take part in one.
pub const SHORTEST: f64 = 3.0;
/// The longest crossfade the setting offers (seconds).
pub const MOST: u32 = 12;

/// The levels of the track going out and the one coming in, `t` seconds into an overlap of
/// `secs` seconds. Past the overlap the outgoing one is silent and the incoming one full.
pub fn levels(shape: Shape, t: f64, secs: f64) -> (f32, f32) {
    if secs <= 0.0 || t >= secs {
        return (0.0, 1.0);
    }
    let t = t.max(0.0);
    let p = t / secs;
    let (out, inc) = match shape {
        Shape::Equal => ((p * FRAC_PI_2).cos(), (p * FRAC_PI_2).sin()),
        Shape::CutIn => ((p * FRAC_PI_2).cos(), 1.0),
        Shape::Under(under) => {
            let under = (under as f64).clamp(0.0, 1.0);
            let rise = secs.min(1.0);
            let from = secs - rise;
            let inc = if t <= from {
                under
            } else {
                // Smoothly, from flat to flat: no corner where it starts or ends.
                let u = (t - from) / rise;
                under + (1.0 - under) * (0.5 - 0.5 * (u * std::f64::consts::PI).cos())
            };
            let left = secs - t;
            let out = if left < LET_GO { left / LET_GO } else { 1.0 };
            (out, inc)
        }
    };
    (out as f32, inc as f32)
}

/// The crossfade an ordinary track (one playing to its natural end, not a station's) goes
/// into the next with: `setting` seconds (0: off), or none when repeat-one is on, nothing
/// follows, another device is being controlled, or either track is too short for it.
pub fn ordinary(setting: u32, repeat_one: bool, controlling: bool, current: f64, next: Option<f64>) -> Option<Crossfade> {
    let secs = setting.min(MOST) as f64;
    let next = next?;
    let long_enough = |d: f64| d >= secs * SHORTEST;
    (secs > 0.0 && !repeat_one && !controlling && long_enough(current) && long_enough(next)).then_some(Crossfade { secs, shape: Shape::Equal, begin: None })
}

/// Whether the overlap is due now that the track before has been decoded to `position`
/// (seconds), its overlap beginning at `begin`.
#[derive(Debug, PartialEq)]
pub enum Due {
    /// Not yet.
    Wait,
    /// Now.
    Now,
    /// Its moment has passed: no crossfade this time.
    Missed,
}

pub fn due(position: f64, begin: f64) -> Due {
    if position < begin {
        Due::Wait
    } else if position < begin + LATE {
        Due::Now
    } else {
        Due::Missed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn equal_power_keeps_the_level_through_the_overlap() {
        assert_eq!(levels(Shape::Equal, 0.0, 6.0), (1.0, 0.0));
        for i in 0..=60 {
            let (out, inc) = levels(Shape::Equal, i as f64 / 10.0, 6.0);
            // The power of the two together stays where one track's was.
            assert!(close(out * out + inc * inc, 1.0), "at {i}: {out} {inc}");
        }
        let (out, inc) = levels(Shape::Equal, 3.0, 6.0);
        assert!(close(out, inc) && close(out, std::f32::consts::FRAC_1_SQRT_2));
        // Over: the outgoing one is gone.
        assert_eq!(levels(Shape::Equal, 6.0, 6.0), (0.0, 1.0));
        assert_eq!(levels(Shape::Equal, 9.0, 6.0), (0.0, 1.0));
    }

    #[test]
    fn a_cut_in_is_at_full_level_at_once() {
        for t in [0.0, 1.0, 2.5, 3.9] {
            assert_eq!(levels(Shape::CutIn, t, 4.0).1, 1.0);
        }
        assert_eq!(levels(Shape::CutIn, 0.0, 4.0).0, 1.0);
        assert!(close(levels(Shape::CutIn, 2.0, 4.0).0, std::f32::consts::FRAC_1_SQRT_2));
        assert!(levels(Shape::CutIn, 3.99, 4.0).0 < 0.01);
    }

    #[test]
    fn a_song_comes_in_under_the_talk_and_rises_in_the_last_second() {
        let under = Shape::Under(0.3);
        // The talk at full level to its end; the song held at 0.3 until a second is left.
        for t in [0.0, 1.0, 3.0, 4.0] {
            let (out, inc) = levels(under, t, 5.0);
            assert_eq!(out, 1.0);
            assert!(close(inc, 0.3), "at {t}: {inc}");
        }
        // Half way up half a second before the end, smoothly, then full.
        assert!(close(levels(under, 4.5, 5.0).1, 0.65));
        assert!(levels(under, 4.25, 5.0).1 < 0.65 && levels(under, 4.25, 5.0).1 > 0.3);
        assert!(close(levels(under, 4.999_999, 5.0).1, 1.0));
        assert_eq!(levels(under, 5.0, 5.0), (0.0, 1.0));
        // The talk is let go only in the very last moment.
        assert_eq!(levels(under, 4.96, 5.0).0, 1.0);
        assert!(levels(under, 4.99, 5.0).0 < 0.5);
        // An overlap shorter than a second rises over all of it.
        assert!(close(levels(under, 0.0, 0.5).1, 0.3));
        assert!(close(levels(under, 0.25, 0.5).1, 0.65));
        // 0: the song silent under the talk until it rises.
        assert_eq!(levels(Shape::Under(0.0), 2.0, 5.0).1, 0.0);
    }

    #[test]
    fn ordinary_tracks_crossfade_only_when_it_makes_sense() {
        let x = Some(Crossfade { secs: 6.0, shape: Shape::Equal, begin: None });
        assert_eq!(ordinary(6, false, false, 200.0, Some(180.0)), x);
        // Off.
        assert_eq!(ordinary(0, false, false, 200.0, Some(180.0)), None);
        // Repeat-one, nothing next, or another device in control.
        assert_eq!(ordinary(6, true, false, 200.0, Some(180.0)), None);
        assert_eq!(ordinary(6, false, false, 200.0, None), None);
        assert_eq!(ordinary(6, false, true, 200.0, Some(180.0)), None);
        // Either track shorter than three times the crossfade.
        assert_eq!(ordinary(6, false, false, 17.9, Some(180.0)), None);
        assert_eq!(ordinary(6, false, false, 200.0, Some(17.0)), None);
        assert_eq!(ordinary(6, false, false, 18.0, Some(18.0)), x);
        // Never longer than the setting offers.
        assert_eq!(ordinary(40, false, false, 600.0, Some(600.0)).map(|c| c.secs), Some(MOST as f64));
    }

    #[test]
    fn the_overlap_starts_on_time_or_not_at_all() {
        assert_eq!(due(193.9, 194.0), Due::Wait);
        assert_eq!(due(194.0, 194.0), Due::Now);
        assert_eq!(due(194.2, 194.0), Due::Now);
        // The next track was ready too late: it follows as usual instead.
        assert_eq!(due(194.3, 194.0), Due::Missed);
    }
}
