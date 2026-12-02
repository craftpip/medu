//! Radios: endless music from a sound, an artist or a search (MĒDU Server).

use crate::config::{norm_library, SavedStation};
use crate::medu::TastePill;

/// Radios kept per library (My radios and Home's Recent radios come from these), as the server.
const KEEP: usize = 100;

/// Shown: played since it was last removed.
pub fn visible(s: &SavedStation) -> bool {
    s.last_played > s.removed
}

/// The library a radio was made in, as compared: "" = All Libraries, `None` = not known yet.
fn library_of(s: &SavedStation) -> Option<String> {
    s.library_id.as_deref().map(norm_library)
}

/// The same radio: the same key made in the same library.
pub fn same(a: &SavedStation, b: &SavedStation) -> bool {
    a.key == b.key && library_of(a) == library_of(b)
}

/// Shown with `selected` (`None` = All Libraries): All shows every radio, a library only the
/// radios made in it.
pub fn visible_in(s: &SavedStation, selected: Option<&str>) -> bool {
    visible(s) && selected.is_none_or(|l| library_of(s) == Some(norm_library(l)))
}

/// What the pages call a radio: its key with its library, as the same vibe can be a radio in
/// two libraries.
pub fn ui_key(s: &SavedStation) -> String {
    format!("{}\u{1f}{}", library_of(s).unwrap_or_else(|| "?".into()), s.key)
}

/// Whether `s` is the radio the pages call `ui_key`.
pub fn is_ui_key(s: &SavedStation, ui_key: &str) -> bool {
    self::ui_key(s) == ui_key
}

/// Note a radio was removed (it stays as a marker until every device has heard).
pub fn remove(list: &mut [SavedStation], station: &SavedStation, now: u64) {
    if let Some(s) = list.iter_mut().find(|s| same(s, station)) {
        s.removed = now.max(s.last_played + 1);
    }
}

/// Merge radios from another device (the server's merge), by the server's rules: times only
/// move forward, the newest play's details win, one made from a search stays yours. Radios are
/// told apart by library and key; one saved here before radios had libraries takes the
/// library the server placed it in.
pub fn merge(local: &mut Vec<SavedStation>, remote: Vec<SavedStation>) {
    for r in remote {
        let at = local.iter().position(|l| same(l, &r)).or_else(|| {
            if r.library_id.is_none() {
                return None;
            }
            local.iter().position(|l| l.key == r.key && l.library_id.is_none())
        });
        match at {
            Some(i) => {
                let l = &mut local[i];
                let library = l.library_id.clone().or_else(|| r.library_id.clone());
                let (last_played, removed) = (l.last_played.max(r.last_played), l.removed.max(r.removed));
                let mine = l.mine || r.mine;
                let image = if l.image_id.is_empty() { r.image_id.clone() } else { l.image_id.clone() };
                if r.last_played > l.last_played {
                    *l = r;
                }
                l.last_played = last_played;
                l.removed = removed;
                l.mine = mine;
                l.library_id = library;
                if l.image_id.is_empty() {
                    l.image_id = image;
                }
            }
            None => local.push(r),
        }
    }
    local.sort_by(|a, b| b.last_played.max(b.removed).cmp(&a.last_played.max(a.removed)));
    keep_per_library(local);
}

fn keep_per_library(list: &mut Vec<SavedStation>) {
    let mut count: std::collections::HashMap<Option<String>, usize> = Default::default();
    list.retain(|s| {
        let n = count.entry(library_of(s)).or_default();
        *n += 1;
        *n <= KEEP
    });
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
    if let Some(i) = list.iter().position(|s| same(s, &station)) {
        let old = list.remove(i);
        station.mine |= old.mine;
        if station.image_id.is_empty() {
            station.image_id = old.image_id;
        }
    }
    station.last_played = now;
    station.removed = station.removed.min(now.saturating_sub(1));
    list.insert(0, station);
    keep_per_library(list);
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
        remove(&mut here, &jazz, 300);
        merge(&mut here, vec![SavedStation { last_played: 250, ..jazz.clone() }]);
        assert!(!visible(&here[0]));
        // Played again: back.
        remember(&mut here, jazz.clone(), 400);
        assert!(visible(&here[0]));
    }

    fn in_lib(key: &str, lib: Option<&str>, played: u64) -> SavedStation {
        SavedStation { key: key.into(), library_id: lib.map(str::to_string), last_played: played, ..Default::default() }
    }

    #[test]
    fn the_same_vibe_in_two_libraries_is_two_radios() {
        let mut here = vec![in_lib("vibe:jazz", Some("LIB-A"), 10)];
        merge(&mut here, vec![in_lib("vibe:jazz", Some("libb"), 20), in_lib("vibe:jazz", Some("liba"), 30)]);
        assert_eq!(here.len(), 2);
        assert_eq!((library_of(&here[0]).as_deref(), here[0].last_played), (Some("liba"), 30));
        assert_eq!(here[1].library_id.as_deref(), Some("libb"));
        // Playing one leaves the other alone.
        remember(&mut here, in_lib("vibe:jazz", Some("libb"), 0), 40);
        assert_eq!((here.len(), here[0].library_id.as_deref(), here[0].last_played), (2, Some("libb"), 40));
        // Removing one leaves the other shown.
        remove(&mut here, &in_lib("vibe:jazz", Some("lib-b"), 0), 50);
        assert_eq!(here.iter().filter(|s| visible(s)).count(), 1);
        assert_ne!(ui_key(&here[0]), ui_key(&here[1]));
        assert!(is_ui_key(&here[1], &ui_key(&in_lib("vibe:jazz", Some("LIBA"), 0))));
    }

    #[test]
    fn old_radios_take_the_library_the_server_placed_them_in() {
        let mut here = vec![in_lib("vibe:jazz", None, 10), in_lib("vibe:rock", None, 5)];
        merge(&mut here, vec![in_lib("vibe:jazz", Some("liba"), 10), in_lib("vibe:rock", None, 5)]);
        assert_eq!(here.len(), 2);
        assert_eq!(here[0].library_id.as_deref(), Some("liba"));
        assert_eq!(here[1].library_id, None, "not placed yet: still unknown");
        // Made in All Libraries is not the same as not known.
        merge(&mut here, vec![in_lib("vibe:rock", Some(""), 6)]);
        assert_eq!(here.iter().filter(|s| s.key == "vibe:rock").count(), 1, "adopted, not doubled");
        assert_eq!(here.iter().find(|s| s.key == "vibe:rock").unwrap().library_id.as_deref(), Some(""));
    }

    #[test]
    fn a_library_shows_only_its_radios_and_all_shows_every_one() {
        let list = [in_lib("a", Some("liba"), 1), in_lib("b", Some("libb"), 1), in_lib("c", Some(""), 1), in_lib("d", None, 1)];
        let shown = |sel: Option<&str>| list.iter().filter(|s| visible_in(s, sel)).map(|s| s.key.as_str()).collect::<Vec<_>>();
        assert_eq!(shown(None), ["a", "b", "c", "d"]);
        assert_eq!(shown(Some("LIB-A")), ["a"]);
        assert_eq!(shown(Some("libc")), Vec::<&str>::new());
    }

    #[test]
    fn each_library_keeps_its_own_radios() {
        let mut list: Vec<SavedStation> = (0..KEEP as u64).map(|i| in_lib(&format!("vibe:{i}"), Some("liba"), 1000 + i)).collect();
        merge(&mut list, vec![in_lib("vibe:old", Some("libb"), 1)]);
        assert_eq!(list.len(), KEEP + 1, "a busy library doesn't push out another's radios");
        remember(&mut list, in_lib("vibe:new", Some("liba"), 0), 5000);
        assert_eq!(list.iter().filter(|s| s.library_id.as_deref() == Some("liba")).count(), KEEP);
        assert!(list.iter().any(|s| s.key == "vibe:old"));
    }

    #[test]
    fn colours_are_stable() {
        assert_eq!(colors("vibe:jazz"), colors("vibe:jazz"));
        assert_ne!(colors("vibe:jazz"), colors("vibe:rock"));
    }
}
