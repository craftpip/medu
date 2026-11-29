//! Offline downloads: original files stored on disk plus a small index.

use crate::app::{App, Route};
use crate::config::Paths;
use crate::jellyfin::{Client, Track};
use crate::*;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::io::AsyncWriteExt;

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    track: Track,
    file: String,
    bytes: u64,
}

pub struct Job {
    pub track: Track,
    pub done: Arc<AtomicU64>,
    pub total: Arc<AtomicU64>,
    pub running: bool,
}

pub struct Downloads {
    dir: PathBuf,
    entries: Vec<Entry>,
    by_id: HashMap<String, usize>,
    pub jobs: Vec<Job>,
}

impl Downloads {
    pub fn load(paths: &Paths) -> Downloads {
        let dir = paths.downloads.clone();
        let mut entries: Vec<Entry> = std::fs::read(dir.join("index.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        entries.retain(|e| dir.join(&e.file).exists());
        let mut d = Downloads { dir, entries, by_id: HashMap::new(), jobs: Vec::new() };
        d.reindex();
        d
    }

    fn reindex(&mut self) {
        self.by_id = self.entries.iter().enumerate().map(|(i, e)| (e.track.id.clone(), i)).collect();
    }

    fn save(&self) {
        if let Ok(json) = serde_json::to_vec(&self.entries) {
            let tmp = self.dir.join("index.json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(tmp, self.dir.join("index.json"));
            }
        }
    }

    /// 0 = not downloaded, 1 = queued or in progress, 2 = available offline.
    pub fn state(&self, id: &str) -> i32 {
        if self.by_id.contains_key(id) {
            2
        } else if self.jobs.iter().any(|j| j.track.id == id) {
            1
        } else {
            0
        }
    }

    pub fn path(&self, id: &str) -> Option<PathBuf> {
        self.by_id.get(id).map(|i| self.dir.join(&self.entries[*i].file))
    }

    pub fn tracks(&self) -> Vec<Track> {
        let mut t: Vec<Track> = self.entries.iter().map(|e| e.track.clone()).collect();
        t.sort_by(|a, b| {
            (a.artist.to_lowercase(), a.album.to_lowercase(), a.disc, a.index, &a.title)
                .cmp(&(b.artist.to_lowercase(), b.album.to_lowercase(), b.disc, b.index, &b.title))
        });
        t
    }

    pub fn total_bytes(&self) -> u64 {
        self.entries.iter().map(|e| e.bytes).sum()
    }

    fn add(&mut self, track: Track, file: String, bytes: u64) {
        self.entries.retain(|e| e.track.id != track.id);
        self.entries.push(Entry { track, file, bytes });
        self.reindex();
        self.save();
    }

    fn remove(&mut self, id: &str) {
        if let Some(i) = self.by_id.get(id).copied() {
            let _ = std::fs::remove_file(self.dir.join(&self.entries[i].file));
            self.entries.remove(i);
            self.reindex();
            self.save();
        }
    }
}

async fn fetch_file(client: Client, id: String, part: PathBuf, done: Arc<AtomicU64>, total: Arc<AtomicU64>) -> anyhow::Result<u64> {
    let resp = client
        .http()
        .get(client.original_url(&id))
        .header("Authorization", client.auth())
        .send()
        .await?
        .error_for_status()?;
    total.store(resp.content_length().unwrap_or(0), Ordering::Relaxed);
    let mut file = tokio::fs::File::create(&part).await?;
    let mut stream = resp.bytes_stream();
    let mut written = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        file.write_all(&chunk).await?;
        written += chunk.len() as u64;
        done.store(written, Ordering::Relaxed);
    }
    file.flush().await?;
    Ok(written)
}

fn extension(t: &Track) -> String {
    let c = t.container.as_deref().unwrap_or("").split(',').next().unwrap_or("").trim().to_lowercase();
    match c.as_str() {
        "" => "audio".into(),
        "mov" | "mp4" | "m4a" => "m4a".into(),
        other if other.chars().all(|ch| ch.is_ascii_alphanumeric()) && other.len() <= 5 => other.into(),
        _ => "audio".into(),
    }
}

impl App {
    pub fn download_tracks(self: &Rc<Self>, tracks: Vec<Track>) {
        if self.online().is_none() {
            self.toast("Downloading needs a connection to the server");
            return;
        }
        let mut added = 0;
        for t in tracks {
            if self.downloads.borrow().state(&t.id) != 0 {
                continue;
            }
            self.downloads.borrow_mut().jobs.push(Job {
                track: t.clone(),
                done: Arc::new(AtomicU64::new(0)),
                total: Arc::new(AtomicU64::new(0)),
                running: false,
            });
            self.update_track_everywhere(&t.id, |_| {});
            self.need_image(t.image_id.clone());
            added += 1;
        }
        if added > 0 {
            self.toast(if added == 1 { "Downloading 1 track".to_string() } else { format!("Downloading {added} tracks") });
            self.pump_downloads();
        } else {
            self.toast("Already downloaded");
        }
    }

    fn pump_downloads(self: &Rc<Self>) {
        loop {
            let next = {
                let mut d = self.downloads.borrow_mut();
                if d.jobs.iter().filter(|j| j.running).count() >= 2 {
                    None
                } else {
                    d.jobs.iter_mut().find(|j| !j.running).map(|j| {
                        j.running = true;
                        (j.track.clone(), j.done.clone(), j.total.clone())
                    })
                }
            };
            let Some((track, done, total)) = next else { break };
            let Some(client) = self.online() else { break };
            self.task(|app| async move {
                let dir = app.paths.downloads.clone();
                let file = format!("{}.{}", track.id, extension(&track));
                let part = dir.join(format!("{}.part", track.id));
                let result = app.bg(fetch_file(client, track.id.clone(), part.clone(), done, total)).await;
                let id = track.id.clone();
                app.downloads.borrow_mut().jobs.retain(|j| j.track.id != id);
                match result {
                    Some(Ok(bytes)) if std::fs::rename(&part, dir.join(&file)).is_ok() => {
                        app.downloads.borrow_mut().add(track, file, bytes);
                    }
                    other => {
                        let _ = std::fs::remove_file(&part);
                        let why = match other {
                            Some(Err(e)) => crate::app::root_cause(&e),
                            _ => "could not save the file".to_string(),
                        };
                        app.toast(format!("Download failed: {why}"));
                    }
                }
                app.update_track_everywhere(&id, |_| {});
                app.refresh_jobs();
                if app.route() == Route::Page(7) {
                    app.refresh_downloads();
                }
                app.pump_downloads();
            });
        }
        self.refresh_jobs();
    }

    pub fn remove_download(self: &Rc<Self>, id: &str) {
        self.downloads.borrow_mut().remove(id);
        self.update_track_everywhere(id, |_| {});
        if self.route() == Route::Page(7) {
            self.refresh_downloads();
        }
    }

    /// Push download progress to the UI (called on a timer while jobs run).
    pub fn refresh_jobs(&self) {
        let jobs: Vec<DownloadJob> = self
            .downloads
            .borrow()
            .jobs
            .iter()
            .take(6)
            .map(|j| {
                let (d, t) = (j.done.load(Ordering::Relaxed), j.total.load(Ordering::Relaxed));
                DownloadJob {
                    title: format!("{} — {}", j.track.title, j.track.artist).into(),
                    detail: if !j.running {
                        "Waiting".into()
                    } else if t > 0 {
                        format!("{} / {}", crate::app::human_size(d), crate::app::human_size(t)).into()
                    } else {
                        crate::app::human_size(d).into()
                    },
                    progress: if t > 0 { d as f32 / t as f32 } else { 0.0 },
                }
            })
            .collect();
        self.ui.global::<Lib>().set_jobs(ModelRc::from(Rc::new(VecModel::from(jobs))));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_entries_with_a_library_still_load() {
        // Downloads aren't kept per library; an index written while they were still loads.
        let mut v = serde_json::to_value(Entry { track: Track { id: "a".into(), ..Default::default() }, file: "a.flac".into(), bytes: 1 }).unwrap();
        v["library_id"] = "liba".into();
        let e: Entry = serde_json::from_value(v).unwrap();
        assert_eq!((e.track.id.as_str(), e.file.as_str(), e.bytes), ("a", "a.flac", 1));
    }
}
