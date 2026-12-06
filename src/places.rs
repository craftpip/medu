//! Places in long tracks: a song over twenty minutes (a mix, a live set, a podcast) picks up
//! where it was left the next time it plays.

use serde::{Deserialize, Serialize};

/// Tracks longer than this (seconds) remember their place.
pub const LONG: f64 = 20.0 * 60.0;
/// Within this of the start or the end there is no place to keep: it plays from the start.
const EDGE: f64 = 30.0;
/// Places kept, most recent last.
const KEEP: usize = 300;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub id: String,
    pub position: f64,
}

/// A track of `duration` seconds was left at `position`: keep the place, or forget it when
/// the track is short, has only just begun or is all but over.
pub fn note(places: &mut Vec<Place>, id: &str, position: f64, duration: f64) {
    if duration <= LONG {
        return;
    }
    places.retain(|p| p.id != id);
    if position >= EDGE && position < duration - EDGE {
        places.push(Place { id: id.to_string(), position });
        if places.len() > KEEP {
            let extra = places.len() - KEEP;
            places.drain(..extra);
        }
    }
}

/// Where to pick a track of `duration` seconds up, if it is long and has a place.
pub fn find(places: &[Place], id: &str, duration: f64) -> Option<f64> {
    if duration <= LONG {
        return None;
    }
    places.iter().find(|p| p.id == id).map(|p| p.position).filter(|at| *at < duration - EDGE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_tracks_keep_their_place_and_short_ones_do_not() {
        let mut places = Vec::new();
        note(&mut places, "song", 100.0, 240.0);
        assert!(places.is_empty());
        note(&mut places, "mix", 1500.0, 3600.0);
        assert_eq!(find(&places, "mix", 3600.0), Some(1500.0));
        assert_eq!(find(&places, "other", 3600.0), None);
        // Exactly twenty minutes is not "more than twenty minutes".
        note(&mut places, "edge", 600.0, LONG);
        assert_eq!(find(&places, "edge", LONG), None);
    }

    #[test]
    fn the_newest_place_wins_and_a_finished_or_restarted_track_starts_over() {
        let mut places = Vec::new();
        note(&mut places, "mix", 1500.0, 3600.0);
        note(&mut places, "mix", 2000.0, 3600.0);
        assert_eq!(places.len(), 1);
        assert_eq!(find(&places, "mix", 3600.0), Some(2000.0));
        note(&mut places, "mix", 3590.0, 3600.0);
        assert_eq!(find(&places, "mix", 3600.0), None);
        note(&mut places, "mix", 2000.0, 3600.0);
        note(&mut places, "mix", 5.0, 3600.0);
        assert_eq!(find(&places, "mix", 3600.0), None);
    }

    #[test]
    fn only_the_most_recent_places_are_kept() {
        let mut places = Vec::new();
        for i in 0..KEEP + 5 {
            note(&mut places, &format!("t{i}"), 100.0, 3600.0);
        }
        assert_eq!(places.len(), KEEP);
        assert_eq!(find(&places, "t0", 3600.0), None);
        assert!(find(&places, "t5", 3600.0).is_some());
    }
}
