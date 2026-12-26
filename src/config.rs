//! Settings and state persisted between launches.

use crate::audio::dsp::EqSettings;
use crate::jellyfin::{Quality, Session, Track};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

pub const DASHBOARD_SECTIONS: [(&str, &str); 10] = [
    ("suggestions", "Suggestions"),
    ("recent-radios", "Recent Mixes"),
    ("fm-recent", "Recently Heard Radios"),
    ("fm-stations", "Radios"),
    ("played-playlists", "Recently Played Playlists"),
    ("updated-playlists", "Recently Updated / Added Playlists"),
    ("new-releases", "New Releases"),
    ("recently-added", "Recently Added"),
    ("random", "Try This Out"),
    ("new-artists", "New Artists"),
];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DashboardSectionConfig {
    pub id: String,
    pub shown: bool,
}

pub fn default_dashboard() -> Vec<DashboardSectionConfig> {
    DASHBOARD_SECTIONS.iter().map(|(id, _)| DashboardSectionConfig { id: (*id).into(), shown: true }).collect()
}

#[cfg(test)]
mod library_tests {
    use super::*;

    fn track(id: &str) -> Track {
        Track { id: id.into(), ..Default::default() }
    }

    fn queue(ids: &[&str], index: usize, position: f64) -> ParkedQueue {
        ParkedQueue { tracks: ids.iter().map(|i| track(i)).collect(), index, position, radio: None }
    }

    #[test]
    fn library_ids_compare_without_case_or_dashes() {
        assert_eq!(norm_library("7E64E319-657A-9516-EC78-490DA03EDCCB"), "7e64e319657a9516ec78490da03edccb");
        assert_eq!(library_key(Some("AB-cd")), library_key(Some("abcd")));
        assert_eq!(library_key(None), "");
    }

    #[test]
    fn switching_library_parks_the_queue_and_brings_it_back() {
        let mut cfg = Config::default();
        let mut a = queue(&["a1", "a2", "a3"], 1, 42.5);
        a.radio = Some(ParkedRadio { session: "s-all".into(), title: "Jazz".into(), backlog: vec![track("b9")], library: Some("liba".into()), ..Default::default() });
        // All → Lib1: nothing there yet.
        let got = cfg.switch_library(Some("LIB-1".into()), a.clone());
        assert_eq!(got, ParkedQueue::default());
        assert!(cfg.queue.is_empty());
        assert_eq!(cfg.library.as_deref(), Some("LIB-1"));
        // Lib1 → Lib2, with a queue made in Lib1.
        let one = queue(&["x"], 0, 3.0);
        assert_eq!(cfg.switch_library(Some("lib2".into()), one.clone()), ParkedQueue::default());
        // Lib2 (still empty) → All: All's queue, radio and position are back.
        assert_eq!(cfg.switch_library(None, ParkedQueue::default()), a);
        assert_eq!((cfg.queue.len(), cfg.queue_index, cfg.position), (3, 1, 42.5));
        assert_eq!(cfg.radio.as_ref().map(|r| (r.session.as_str(), r.library.as_deref())), Some(("s-all", Some("liba"))));
        assert!(!cfg.library_queues.contains_key(""), "the selected library's queue is `queue`");
        assert!(!cfg.library_queues.contains_key("lib2"), "an empty queue isn't kept");
        // All → Lib1 (written another way): Lib1's queue.
        assert_eq!(cfg.switch_library(Some("lib-1".into()), a.clone()), one);
        // The same library again changes nothing.
        let now = queue(&["y"], 0, 1.0);
        assert_eq!(cfg.switch_library(Some("LIB1".into()), now.clone()), now);
    }

    #[test]
    fn old_configs_and_radios_load() {
        let cfg: Config = serde_json::from_str(r#"{"radios":{"s|u":[{"key":"vibe:jazz","last_played":5}]}}"#).unwrap();
        assert_eq!(cfg.radios["s|u"][0].library_id, None);
        assert!(cfg.library_queues.is_empty());
    }
}

#[cfg(test)]
mod dashboard_tests {
    use super::*;

    #[test]
    fn dashboard_keeps_saved_order_and_visibility_when_sections_are_added() {
        let mut config: Config = serde_json::from_str(r#"{
            "dashboard_sections": [
                {"id": "random", "shown": false},
                {"id": "suggestions", "shown": true},
                {"id": "unknown", "shown": true},
                {"id": "random", "shown": true}
            ]
        }"#).unwrap();
        config.normalize_dashboard();
        assert_eq!(config.dashboard_sections.len(), DASHBOARD_SECTIONS.len());
        let at = |c: &Config, id: &str| c.dashboard_sections.iter().position(|s| s.id == id).unwrap();
        assert_eq!(at(&config, "random"), 0);
        assert!(!config.dashboard_sections[0].shown);
        assert!(at(&config, "random") < at(&config, "suggestions"));
        // New sections go after the one they follow by default.
        assert_eq!(at(&config, "recent-radios"), at(&config, "suggestions") + 1);
        let (r, s) = (at(&config, "random"), at(&config, "suggestions"));
        config.dashboard_sections.swap(r, s);
        let mut restored: Config = serde_json::from_str(&serde_json::to_string(&config).unwrap()).unwrap();
        restored.normalize_dashboard();
        assert!(at(&restored, "suggestions") < at(&restored, "random"));
        assert!(!restored.dashboard_sections[at(&restored, "random")].shown);
    }

    #[test]
    fn orbits_settings_default_to_its_usual_look_and_survive_a_save() {
        // A config from before Orbits had settings.
        let old: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(old.orbits, OrbitsPrefs::default());
        let d = OrbitsPrefs::default();
        assert_eq!((d.mode, d.idle, d.colors, d.detail, d.frame_rate, d.glow), (0, 0, 0, 1, 1, true));
        assert_eq!((d.reaction, d.brightness, d.speed, d.rotation), (1.0, 1.0, 1.0, 1.0));
        // Only some of them saved: the rest take their defaults.
        let part: Config = serde_json::from_str(r#"{"orbits": {"speed": 2.5, "glow": false}}"#).unwrap();
        assert_eq!(part.orbits, OrbitsPrefs { speed: 2.5, glow: false, ..OrbitsPrefs::default() });
        let mut c = Config::default();
        c.orbits = OrbitsPrefs { mode: 1, idle: 1, colors: 2, color: 7, reaction: 0.5, brightness: 1.25, speed: 0.25, rotation: 0.0, glow: false, detail: 2, frame_rate: 2 };
        let back: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back.orbits, c.orbits);
    }

    #[test]
    fn dashboard_defaults_are_available_for_old_configs() {
        let mut config: Config = serde_json::from_str("{}").unwrap();
        config.normalize_dashboard();
        assert_eq!(config.dashboard_sections.len(), 10);
        assert!(config.dashboard_sections.iter().all(|section| section.shown));
        assert!(config.dashboard_sections.iter().any(|section| section.id == "played-playlists"));
        assert!(config.dashboard_sections.iter().any(|section| section.id == "updated-playlists"));
    }
}

/// The show's Orbits style (src/orbits/). The defaults are its usual look.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OrbitsPrefs {
    /// 0 = Classic, 1 = Song Ahead (the path ahead laid out from the song still to come)
    pub mode: i32,
    /// When nothing plays (paused or stopped): 0 = Active (it glows on), 1 = Sleep (it dims to
    /// near dark and calms down, and wakes when playback starts)
    pub idle: i32,
    /// 0 = from the cover, 1 = rainbow, 2 = one colour
    pub colors: i32,
    /// The one colour: an index into the Theme's accents.
    pub color: i32,
    /// How strongly it answers the music, 0.25..2 (1 = usual).
    pub reaction: f32,
    /// 0.5..1.5 (1 = usual).
    pub brightness: f32,
    /// 0.25..3 (1 = usual).
    pub speed: f32,
    /// 0 = still .. 5 (1 = usual).
    pub rotation: f32,
    pub glow: bool,
    /// 0 = low, 1 = medium, 2 = high
    pub detail: i32,
    /// 0 = 30, 1 = 60, 2 = 120 frames a second
    pub frame_rate: i32,
}

impl Default for OrbitsPrefs {
    fn default() -> Self {
        OrbitsPrefs { mode: 0, idle: 0, colors: 0, color: 5, reaction: 1.0, brightness: 1.0, speed: 1.0, rotation: 1.0, glow: true, detail: 1, frame_rate: 1 }
    }
}

/// A radio this listener played: from a search, a taste or an artist.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedStation {
    /// "vibe:<query>" or "artist:<id>".
    pub key: String,
    pub title: String,
    /// "vibe" or "artist".
    pub kind: String,
    /// Vibe search words, or the artist id.
    pub query: String,
    pub tags: Vec<String>,
    /// MĒDU Server vibe steering, passed back as it came.
    pub steering: serde_json::Value,
    /// Made from a search: listed under My radios.
    pub mine: bool,
    /// Cover shown on the radio: its first song's (an artist radio: the artist's).
    pub image_id: String,
    pub last_played: u64,
    /// When it was removed (ms); shown while `last_played` is newer. Kept so the removal
    /// reaches the user's other devices through the MĒDU Server.
    pub removed: u64,
    /// The music library it was made in: "" = All Libraries, `None` = not known yet (made
    /// before radios had libraries; the MĒDU Server places it).
    pub library_id: Option<String>,
}

/// A library id as stored and compared: Jellyfin GUIDs lower-cased, without dashes.
pub fn norm_library(id: &str) -> String {
    id.trim().to_lowercase().replace('-', "")
}

/// The key a library's things are kept under: its normalised id, "" for All Libraries.
pub fn library_key(library: Option<&str>) -> String {
    library.map(norm_library).unwrap_or_default()
}

/// A radio session parked with its library's queue.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ParkedRadio {
    pub session: String,
    pub title: String,
    pub exhausted: bool,
    pub backlog: Vec<Track>,
    /// Where its new sessions start (`None` = All Libraries).
    pub library: Option<String>,
}

/// A library's queue while another library is selected.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ParkedQueue {
    pub tracks: Vec<Track>,
    pub index: usize,
    pub position: f64,
    pub radio: Option<ParkedRadio>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaylistActivity {
    pub last_played: u64,
    pub last_updated: u64,
    pub etag: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub session: Option<Session>,
    /// Id of the music library to browse; `None` shows all of them.
    pub library: Option<String>,
    pub device_id: String,
    /// 0 = follow system, 1 = light, 2 = dark
    pub theme: i32,
    /// Index into the Theme's accents; 10 = gray, the default.
    pub accent: i32,
    pub volume: f32,
    pub quality: Quality,
    pub normalize: bool,
    /// Seconds one track fades into the next as it ends (0 = off). Not on FM stations.
    pub crossfade: u32,
    pub eq: EqSettings,
    pub close_to_tray: bool,
    /// Draw the interface with the GPU (OpenGL) instead of the CPU. Read at startup.
    pub gpu_rendering: bool,
    pub sidebar_controls: bool,
    /// The sidebar's artwork: 0 = visible, 1 = adaptive (rolls away while the mini player is open), 2 = hidden
    pub sidebar_art: i32,
    pub cover_tap: bool,
    /// The show's display style: an index into `Show.styles` (ui/show.slint); 0 = Artwork
    pub show_style: i32,
    /// Settings → Interface → Orbits.
    pub orbits: OrbitsPrefs,
    /// The FM station that was live (id, and its name as the player shows it): after a
    /// restart the player is still on it, and Play tunes in to what is on air then.
    pub fm_live: Option<(String, String)>,
    /// The FM stations tuned in to on this computer, the latest first (Home's Recently Heard
    /// Radios).
    pub fm_recent: Vec<String>,
    /// 0 = hidden, 1 = queue
    pub panel: i32,
    pub offline: bool,
    pub shuffle: bool,
    /// 0 = off, 1 = all, 2 = one
    pub repeat: i32,
    pub queue: Vec<Track>,
    pub queue_index: usize,
    pub position: f64,
    /// The queues (and radios) of the libraries not selected now, by `library_key`; the
    /// selected one's is `queue`. Switching library swaps them, so nothing is lost.
    pub library_queues: HashMap<String, ParkedQueue>,
    /// The radio feeding `queue`, if one is.
    pub radio: Option<ParkedRadio>,
    /// The selected library's name, shown before (or without) the server's list.
    pub library_name: String,
    /// Original/reversed playlist order, saved per playlist. Unset means descending (reversed).
    pub playlist_sort_desc: HashMap<String, bool>,
    /// The Playlists page's order: "name" (A–Z), "played" (recently played) or "added" (recently added).
    pub playlists_sort: String,
    /// Direction of `playlists_sort`: false = ↑ (A–Z, oldest first), true = ↓.
    pub playlists_sort_desc: bool,
    /// The Albums page's order and direction, as `playlists_sort`.
    pub albums_sort: String,
    pub albums_sort_desc: bool,
    /// The Tracks page's order: "added", "plays", "released" or "name" (A–Z), and its direction.
    pub tracks_sort: String,
    pub tracks_sort_desc: bool,
    pub dashboard_sections: Vec<DashboardSectionConfig>,
    /// Server/user scope -> playlist id -> activity. No authentication data is stored here.
    pub playlist_activity: HashMap<String, HashMap<String, PlaylistActivity>>,
    /// Server/user scope -> radios played, newest first.
    pub radios: HashMap<String, Vec<SavedStation>>,
    /// Name other devices see; empty uses the host name.
    pub device_name: String,
    /// Let the user's other devices control this player (MĒDU Party).
    pub remote_control: bool,
    /// Settings → MĒDU Echo.
    pub echo: crate::echo::EchoPrefs,
    /// Where long tracks (over twenty minutes) were left, to pick them up from there.
    pub places: Vec<crate::places::Place>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            session: None,
            device_id: uuid::Uuid::new_v4().to_string(),
            theme: 0,
            accent: 10,
            volume: 0.8,
library: None,
                        quality: Quality::Original,
            normalize: true,
            crossfade: 0,
            eq: EqSettings::default(),
            close_to_tray: true,
            // Linux's software path keeps the window's transparency; elsewhere it is untested.
            gpu_rendering: !cfg!(target_os = "linux"),
            sidebar_controls: true,
            sidebar_art: 1,
            cover_tap: true,
            show_style: 0,
            orbits: OrbitsPrefs::default(),
            fm_live: None,
            fm_recent: Vec::new(),
            panel: 1,
            offline: false,
            shuffle: false,
            repeat: 0,
            queue: Vec::new(),
            queue_index: 0,
            position: 0.0,
            library_queues: HashMap::new(),
            radio: None,
            library_name: String::new(),
            playlist_sort_desc: HashMap::new(),
            playlists_sort: "name".into(),
            playlists_sort_desc: false,
            albums_sort: "name".into(),
            albums_sort_desc: false,
            tracks_sort: "name".into(),
            tracks_sort_desc: false,
            dashboard_sections: default_dashboard(),
            playlist_activity: HashMap::new(),
            radios: HashMap::new(),
            device_name: String::new(),
            remote_control: true,
            echo: Default::default(),
            places: Vec::new(),
        }
    }
}

pub struct Paths {
    pub config: PathBuf,
    pub images: PathBuf,
    pub streams: PathBuf,
    pub downloads: PathBuf,
}

impl Paths {
    pub fn new() -> Paths {
        // MEDU_HOME keeps everything under one folder (portable installs, testing).
        let (config, cache, data) = match std::env::var_os("MEDU_HOME") {
            Some(home) => {
                let home = PathBuf::from(home);
                (home.join("config"), home.join("cache"), home.join("data"))
            }
            None => {
                let dirs = directories::ProjectDirs::from("", "", "medu").expect("home directory");
                let (config, cache, data) =
                    (dirs.config_dir().to_path_buf(), dirs.cache_dir().to_path_buf(), dirs.data_dir().to_path_buf());
                // The app was called "cadenza" before; move its folders over once.
                if let Some(old) = directories::ProjectDirs::from("", "", "cadenza") {
                    for (from, to) in [(old.config_dir(), &config), (old.cache_dir(), &cache), (old.data_dir(), &data)] {
                        if from != to.as_path() && from.exists() && !to.exists() {
                            if let Some(parent) = to.parent() {
                                let _ = std::fs::create_dir_all(parent);
                            }
                            let _ = std::fs::rename(from, to);
                        }
                    }
                }
                (config, cache, data)
            }
        };
        let p = Paths {
            config: config.join("config.json"),
            images: cache.join("images"),
            streams: cache.join("streams"),
            downloads: data.join("downloads"),
        };
        for d in [&config, &p.images, &p.streams, &p.downloads] {
            let _ = std::fs::create_dir_all(d);
        }
        p
    }
}

impl Config {
    /// Station `id` was tuned in to: it is the latest heard.
    pub fn fm_heard(&mut self, id: &str) {
        if self.fm_recent.first().is_some_and(|f| f == id) {
            return;
        }
        self.fm_recent.retain(|f| f != id);
        self.fm_recent.insert(0, id.to_string());
        self.fm_recent.truncate(12);
    }

    pub fn normalize_dashboard(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.dashboard_sections.retain(|section| {
            DASHBOARD_SECTIONS.iter().any(|(id, _)| *id == section.id) && seen.insert(section.id.clone())
        });
        // A section added in an update goes where it is by default: after the one before it.
        let defaults = default_dashboard();
        for (i, section) in defaults.iter().enumerate() {
            if seen.insert(section.id.clone()) {
                let at = defaults[..i]
                    .iter()
                    .rev()
                    .find_map(|before| self.dashboard_sections.iter().position(|s| s.id == before.id))
                    .map_or(0, |p| p + 1);
                self.dashboard_sections.insert(at, section.clone());
            }
        }
    }

    /// Select `to` and swap queues: `current` (the selected library's queue, as playing) is
    /// parked under the old library and the new library's comes back (empty if it has none).
    /// The new one is also written to `queue`, as if it had been playing all along.
    pub fn switch_library(&mut self, to: Option<String>, current: ParkedQueue) -> ParkedQueue {
        let old = library_key(self.library.as_deref());
        let new = library_key(to.as_deref());
        self.library = to;
        if old == new {
            return current;
        }
        if current.tracks.is_empty() && current.radio.is_none() {
            self.library_queues.remove(&old);
        } else {
            self.library_queues.insert(old, current);
        }
        let back = self.library_queues.remove(&new).unwrap_or_default();
        self.queue = back.tracks.clone();
        self.queue_index = back.index;
        self.position = back.position;
        self.radio = back.radio.clone();
        back
    }

    pub fn load(paths: &Paths) -> Config {
        std::fs::read(&paths.config)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, paths: &Paths) {
        if let Ok(json) = serde_json::to_vec_pretty(self) {
            let tmp = paths.config.with_extension("tmp");
            if std::fs::write(&tmp, json).is_ok() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
                }
                let _ = std::fs::rename(&tmp, &paths.config);
            }
        }
    }
}

/// Keep the streaming cache from growing without bound: drop the oldest
/// files until it fits in `max_bytes`, and remove stale partial downloads.
pub fn trim_stream_cache(paths: &Paths, max_bytes: u64) {
    let Ok(rd) = std::fs::read_dir(&paths.streams) else { return };
    let mut files = Vec::new();
    for e in rd.flatten() {
        let path = e.path();
        if path.extension().map(|x| x == "part").unwrap_or(false) {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        if let Ok(m) = e.metadata() {
            files.push((m.modified().unwrap_or(std::time::UNIX_EPOCH), m.len(), path));
        }
    }
    files.sort_by(|a, b| b.0.cmp(&a.0));
    let mut total = 0u64;
    for (_, len, path) in files {
        total += len;
        if total > max_bytes {
            let _ = std::fs::remove_file(path);
        }
    }
}
