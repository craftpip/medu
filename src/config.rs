//! Settings and state persisted between launches.

use crate::audio::dsp::EqSettings;
use crate::jellyfin::{Quality, Session, Track};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub session: Option<Session>,
    /// Id of the music library to browse; `None` shows all of them.
    pub library: Option<String>,
    pub device_id: String,
    /// 0 = follow system, 1 = light, 2 = dark
    pub theme: i32,
    pub accent: i32,
    pub volume: f32,
    pub quality: Quality,
    pub normalize: bool,
    pub eq: EqSettings,
    pub close_to_tray: bool,
    pub sidebar_controls: bool,
    pub cover_tap: bool,
    /// 0 = hidden, 1 = queue
    pub panel: i32,
    pub offline: bool,
    pub shuffle: bool,
    /// 0 = off, 1 = all, 2 = one
    pub repeat: i32,
    pub queue: Vec<Track>,
    pub queue_index: usize,
    pub position: f64,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            session: None,
            device_id: uuid::Uuid::new_v4().to_string(),
            theme: 0,
            accent: 0,
            volume: 0.8,
library: None,
                        quality: Quality::Original,
            normalize: true,
            eq: EqSettings::default(),
            close_to_tray: false,
            sidebar_controls: true,
            cover_tap: true,
            panel: 1,
            offline: false,
            shuffle: false,
            repeat: 0,
            queue: Vec::new(),
            queue_index: 0,
            position: 0.0,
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
        // CADENZA_HOME keeps everything under one folder (portable installs, testing).
        let (config, cache, data) = match std::env::var_os("CADENZA_HOME") {
            Some(home) => {
                let home = PathBuf::from(home);
                (home.join("config"), home.join("cache"), home.join("data"))
            }
            None => {
                let dirs = directories::ProjectDirs::from("", "", "cadenza").expect("home directory");
                (dirs.config_dir().to_path_buf(), dirs.cache_dir().to_path_buf(), dirs.data_dir().to_path_buf())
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
