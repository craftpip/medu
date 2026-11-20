//! Radios: endless music from a sound, an artist or a search (MĒDU Server).

use crate::config::SavedStation;
use crate::medu::TastePill;

/// Radios kept per account (My radios and Home's Recent radios come from these), as the server.
const KEEP: usize = 100;

/// Shown: played since it was last removed.
pub fn visible(s: &SavedStation) -> bool {
    s.last_played > s.removed
}

/// Note a radio was removed (it stays as a marker until every device has heard).
pub fn remove(list: &mut [SavedStation], key: &str, now: u64) {
    if let Some(s) = list.iter_mut().find(|s| s.key == key) {
        s.removed = now.max(s.last_played + 1);
    }
}

/// Merge radios from another device (the server's merge), by the server's rules: times only
/// move forward, the newest play's details win, one made from a search stays yours.
pub fn merge(local: &mut Vec<SavedStation>, remote: Vec<SavedStation>) {
    for r in remote {
        match local.iter_mut().find(|l| l.key == r.key) {
            Some(l) => {
                let (last_played, removed) = (l.last_played.max(r.last_played), l.removed.max(r.removed));
                let mine = l.mine || r.mine;
                let image = if l.image_id.is_empty() { r.image_id.clone() } else { l.image_id.clone() };
                if r.last_played > l.last_played {
                    *l = r;
                }
                l.last_played = last_played;
                l.removed = removed;
                l.mine = mine;
                if l.image_id.is_empty() {
                    l.image_id = image;
                }
            }
            None => local.push(r),
        }
    }
    local.sort_by(|a, b| b.last_played.max(b.removed).cmp(&a.last_played.max(a.removed)));
    local.truncate(KEEP);
}

pub fn from_pill(pill: &TastePill) -> SavedStation {
    if pill.kind == "artist" {
        SavedStation {
            key: format!("artist:{}", pill.artist_id),
            title: pill.label.clone(),
            kind: "artist".into(),
            query: pill.artist_id.clone(),
            image_id: pill.artist_id.clone(),
            tags: vec!["Artist".into()],
            ..Default::default()
        }
    } else {
        let query = if pill.query.trim().is_empty() { pill.label.clone() } else { pill.query.clone() };
        let mut tags = pill.words();
        if tags.is_empty() {
            tags.push(pill.label.clone());
        }
        SavedStation {
            key: format!("vibe:{}", query.trim().to_lowercase()),
            title: title_case(&pill.label),
            kind: "vibe".into(),
            query,
            tags,
            steering: pill.steering.clone(),
            ..Default::default()
        }
    }
}

/// The radio a search offers: whatever sounds like the words typed.
pub fn from_search(query: &str) -> SavedStation {
    let query = query.split_whitespace().collect::<Vec<_>>().join(" ");
    SavedStation {
        key: format!("vibe:{}", query.to_lowercase()),
        title: query.split(' ').map(title_case).collect::<Vec<_>>().join(" "),
        kind: "vibe".into(),
        tags: query.split(' ').take(3).map(str::to_string).collect(),
        query,
        mine: true,
        ..Default::default()
    }
}

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() >= 3).map(str::to_lowercase).collect()
}

/// Two words match when one starts the other ("punk" / "punk rock", "chill" / "chillout").
fn related(a: &[String], b: &[String]) -> bool {
    a.iter().any(|x| b.iter().any(|y| x.starts_with(y.as_str()) || y.starts_with(x.as_str())))
}

/// Radios to offer beside a search's own: artists it found, sounds from the server's vocabulary
/// that share a word with it, and radios you'd like that do too. At most `max`.
pub fn alternatives(query: &str, artists: &[(String, String)], vocabulary: &[String], taste: &[SavedStation], max: usize) -> Vec<SavedStation> {
    let q = words(query);
    let own = from_search(query).key;
    let mut out: Vec<SavedStation> = Vec::new();
    let push = |s: SavedStation, out: &mut Vec<SavedStation>| {
        if s.key != own && !out.iter().any(|o| o.key == s.key) && out.len() < max {
            out.push(s);
        }
    };
    // Cleanest names first: "Daft Punk" before "Daft Punk feat. Pharrell Williams".
    // Solo names, not "Daft Punk feat. …" (unless that's all there is).
    let collab = |n: &str| [",", "&", " feat", " ft.", " x ", " with "].iter().any(|m| n.to_lowercase().contains(m));
    let mut found: Vec<&(String, String)> = artists.iter().filter(|(_, name)| related(&q, &words(name))).collect();
    found.sort_by_key(|(_, name)| (collab(name), name.len()));
    let solo = found.iter().filter(|(_, n)| !collab(n)).count();
    for (id, name) in found.into_iter().take(solo.clamp(1, 2)) {
        push(SavedStation { mine: true, ..from_pill(&TastePill { label: name.clone(), kind: "artist".into(), artist_id: id.clone(), ..Default::default() }) }, &mut out);
    }
    for t in taste.iter().filter(|t| related(&q, &words(&format!("{} {}", t.title, t.tags.join(" "))))) {
        push(t.clone(), &mut out);
    }
    for term in vocabulary.iter().filter(|t| related(&q, &words(t))) {
        let mut s = from_search(term);
        s.tags = vec![term.to_lowercase()];
        push(s, &mut out);
    }
    out
}

/// Note a radio was played: newest first, once each. One made from a search stays yours.
pub fn remember(list: &mut Vec<SavedStation>, mut station: SavedStation, now: u64) {
    if let Some(i) = list.iter().position(|s| s.key == station.key) {
        let old = list.remove(i);
        station.mine |= old.mine;
        if station.image_id.is_empty() {
            station.image_id = old.image_id;
        }
    }
    station.last_played = now;
    station.removed = station.removed.min(now.saturating_sub(1));
    list.insert(0, station);
    list.truncate(KEEP);
}

pub fn subtitle(s: &SavedStation) -> &'static str {
    match (s.kind.as_str(), s.mine) {
        ("artist", _) => "Artist radio",
        (_, true) => "Radio from your search",
        _ => "Sound radio",
    }
}

fn title_case(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// A block's two colours, the same every time for the same radio.
pub fn colors(key: &str) -> (slint::Color, slint::Color) {
    let h = key.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    let hue = (h % 360) as f32;
    (hsv(hue, 0.55, 0.78), hsv((hue + 40.0) % 360.0, 0.70, 0.38))
}

fn hsv(h: f32, s: f32, v: f32) -> slint::Color {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    let to = |f: f32| ((f + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    slint::Color::from_rgb_u8(to(r), to(g), to(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pill(json: &str) -> TastePill {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn pills_become_radios() {
        let v = from_pill(&pill(r#"{"label":"electronic","kind":"vibe","query":"electronic music","steering":[{"term":"electronic","direction":"more","weight":3}]}"#));
        assert_eq!((v.key.as_str(), v.title.as_str(), v.kind.as_str()), ("vibe:electronic music", "Electronic", "vibe"));
        assert_eq!(v.tags, vec!["electronic"]);
        assert!(v.steering.is_array());
        let old = from_pill(&pill(r#"{"label":"relaxed jazz","kind":"vibe","query":"relaxed jazz","terms":["jazz","relaxed"]}"#));
        assert_eq!(old.tags, vec!["jazz", "relaxed"]);
        let a = from_pill(&pill(r#"{"label":"Doja Cat","kind":"artist","artist_id":"a4d"}"#));
        assert_eq!((a.key.as_str(), a.query.as_str(), a.kind.as_str()), ("artist:a4d", "a4d", "artist"));
    }

    #[test]
    fn search_radios_are_yours_and_stay_yours() {
        let s = from_search("  Daft   Punk ");
        assert_eq!((s.key.as_str(), s.title.as_str(), s.query.as_str()), ("vibe:daft punk", "Daft Punk", "Daft Punk"));
        assert!(s.mine);
        let mut list = Vec::new();
        remember(&mut list, s.clone(), 1);
        remember(&mut list, from_pill(&pill(r#"{"label":"x","kind":"artist","artist_id":"x"}"#)), 2);
        // Played again, from somewhere that doesn't know it's yours.
        remember(&mut list, SavedStation { mine: false, ..s }, 3);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].key, "vibe:daft punk");
        assert!(list[0].mine);
        assert_eq!(list[0].last_played, 3);
    }

    #[test]
    fn searches_offer_matching_radios() {
        let artists = vec![("1".to_string(), "Daft Punk feat. Todd Edwards".to_string()), ("2".to_string(), "Daft Punk".to_string()), ("3".to_string(), "Daft Punk, Julian Casablancas".to_string()), ("4".to_string(), "Moby".to_string())];
        let vocab: Vec<String> = ["punk rock", "jazz", "Progressive rock"].iter().map(|s| s.to_string()).collect();
        let taste = vec![from_pill(&pill(r#"{"label":"punk","kind":"vibe","query":"punk music"}"#))];
        let alt = alternatives("daft punk", &artists, &vocab, &taste, 5);
        let keys: Vec<&str> = alt.iter().map(|s| s.key.as_str()).collect();
        assert_eq!(keys, vec!["artist:2", "vibe:punk music", "vibe:punk rock"]);
        assert!(alt.iter().all(|s| s.key != "vibe:daft punk"));
        // Short words don't match everything; nothing matching, nothing offered.
        assert!(alternatives("xq", &artists, &vocab, &taste, 5).is_empty());
        assert_eq!(alternatives("rock", &[], &vocab, &[], 1).len(), 1);
    }

    #[test]
    fn radios_merge_like_the_server_and_removals_travel() {
        let jazz = SavedStation { key: "vibe:jazz".into(), title: "Jazz".into(), mine: true, image_id: "img".into(), last_played: 100, ..Default::default() };
        let mut here = vec![jazz.clone()];
        // Another device played it later with fewer details, and has a radio we don't.
        let there = vec![
            SavedStation { title: "Jazz Radio".into(), mine: false, image_id: String::new(), last_played: 200, ..jazz.clone() },
            SavedStation { key: "artist:a".into(), last_played: 150, ..Default::default() },
        ];
        merge(&mut here, there);
        assert_eq!(here.iter().map(|s| s.key.as_str()).collect::<Vec<_>>(), vec!["vibe:jazz", "artist:a"]);
        assert_eq!((here[0].title.as_str(), here[0].mine, here[0].image_id.as_str(), here[0].last_played), ("Jazz Radio", true, "img", 200));
        // Removed here: hidden, and the marker wins over an older play from elsewhere.
        remove(&mut here, "vibe:jazz", 300);
        merge(&mut here, vec![SavedStation { last_played: 250, ..jazz.clone() }]);
        assert!(!visible(&here[0]));
        // Played again: back.
        remember(&mut here, jazz.clone(), 400);
        assert!(visible(&here[0]));
    }

    #[test]
    fn colours_are_stable() {
        assert_eq!(colors("vibe:jazz"), colors("vibe:jazz"));
        assert_ne!(colors("vibe:jazz"), colors("vibe:rock"));
    }
}
