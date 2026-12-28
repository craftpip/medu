//! MĒDU Party, controlling side: see what plays on the user's other devices,
//! control it, send music to them and move the queue between them.
//!
//! Everything goes through MĒDU Server's `/backend/v1/devices*` endpoints. The
//! chosen device (`App.target`) gets every play and transport action; `None`
//! means this computer, and the player behaves as it always has.

use crate::app::{with_app, App};
use crate::jellyfin::{Client, Track};
use crate::{Party, PartyDevice};
use anyhow::Result;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::rc::Rc;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NowPlaying {
    pub track: Track,
    pub paused: bool,
    pub position: f64,
    /// The FM station the device is tuned to: it plays live, as this app does on one.
    pub fm: Option<LiveStation>,
}

/// An FM station a device is tuned to, as MĒDU Server passes it between devices.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LiveStation {
    pub id: String,
    pub name: String,
    /// As the administrator typed it: "98.3", or empty.
    pub frequency: String,
}

impl LiveStation {
    /// "98.3 Flash FM", as the player shows a station.
    pub fn label(&self) -> String {
        if self.frequency.is_empty() { self.name.clone() } else { format!("{} {}", self.frequency, self.name) }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub client: String,
    pub online: bool,
    pub controllable: bool,
    /// This is the device asking.
    pub current: bool,
    /// 0–100, when the device reports it.
    pub volume: Option<u8>,
    pub now: Option<NowPlaying>,
    /// What an idle or offline device last played.
    pub resume: Option<NowPlaying>,
    /// Unix seconds of the device's last report.
    pub last_seen: f64,
    /// The account's one active player (see `plans/one-player.md` in medu-server).
    pub active: bool,
    pub shuffle: bool,
    /// 0 = off, 1 = all, 2 = one (as `Queue.repeat`).
    pub repeat: i32,
    /// The account's last playback, when it belongs to this device (server `last_state`).
    pub last_state: Option<NowPlaying>,
    pub last_updated: f64,
    /// How many tracks its queue has (`now_playing.queue_length`): a new queue changes it.
    pub queue_length: usize,
    /// A station this device has been asked to tune in to: (station id, request id, when,
    /// in Unix seconds).
    pub tune: Option<(String, String, f64)>,
    /// That station was paused on its way there: it arrives paused.
    pub tune_paused: bool,
    /// The endless mix that came with music moved to this device (`mix`, for a minute after).
    pub mix: Option<Mix>,
    /// Only that station's schedule changed (the studio): nothing to start playing for.
    pub tune_reread: bool,
    /// The music shown there is still on its way to it.
    pub switching: bool,
}

impl Device {
    /// 0 = computer, 1 = phone, 2 = browser.
    pub fn kind(&self) -> i32 {
        let c = self.client.to_lowercase();
        if c.contains("android") || c.contains("ios") || c.contains("mobile") {
            1
        } else if c.contains("web") {
            2
        } else {
            0
        }
    }

    pub fn selectable(&self) -> bool {
        self.online && self.controllable
    }
}

fn track(v: &serde_json::Value) -> Track {
    let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    Track {
        id: s("id"),
        title: s("name"),
        artist: v["artists"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default(),
        album: s("album"),
        album_id: s("album_id"),
        image_id: s("image_id"),
        duration: v["duration_seconds"].as_f64().unwrap_or(0.0),
        ..Default::default()
    }
}

fn now_playing(v: &serde_json::Value) -> Option<NowPlaying> {
    v["track"].is_object().then(|| NowPlaying {
        track: track(&v["track"]),
        paused: v["paused"].as_bool().unwrap_or(false),
        position: v["position_seconds"].as_f64().unwrap_or(0.0),
        fm: v["fm"]["id"].as_str().filter(|id| !id.is_empty()).map(|id| LiveStation {
            id: id.to_string(),
            name: v["fm"]["name"].as_str().unwrap_or_default().to_string(),
            frequency: v["fm"]["frequency"].as_str().unwrap_or_default().to_string(),
        }),
    })
}

/// An endless mix moved here with its music: the radio session the queue was topped up from
/// on the device it came from, and the song that moved.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mix {
    pub request: String,
    pub item: String,
    pub session: String,
    pub title: String,
    pub library: Option<String>,
    pub at: f64,
}

pub fn parse_devices(json: &str) -> Result<Vec<Device>> {
    let v: serde_json::Value = serde_json::from_str(json)?;
    let mut devices = v["devices"]
        .as_array()
        .map(|a| a.as_slice())
        .unwrap_or(&[])
        .iter()
        .filter_map(|d| {
            let id = d["device_id"].as_str()?.to_string();
            Some(Device {
                id,
                name: d["name"].as_str().unwrap_or("Device").to_string(),
                client: d["client"].as_str().unwrap_or_default().to_string(),
                online: d["online"].as_bool().unwrap_or(false),
                controllable: d["controllable"].as_bool().unwrap_or(false),
                current: d["current"].as_bool().unwrap_or(false),
                volume: d["volume"].as_u64().map(|v| v.min(100) as u8),
                now: now_playing(&d["now_playing"]),
                // Another device's last music is never kept: it is never shown or brought here
                // (2026-12-21 the phone took this computer's station instead of sending its song).
                resume: if d["current"].as_bool().unwrap_or(false) { now_playing(&d["resume"]) } else { None },
                tune: d["tune"]["station_id"].as_str().zip(d["tune"]["request"].as_str()).map(|(s, r)| (s.to_string(), r.to_string(), d["tune"]["at"].as_f64().unwrap_or(0.0))),
                switching: d["switching"].as_bool().unwrap_or(false),
                tune_reread: d["tune"]["reread"].as_bool().unwrap_or(false),
                tune_paused: d["tune"]["paused"].as_bool().unwrap_or(false),
                mix: d["mix"]["request"].as_str().zip(d["mix"]["item_id"].as_str()).map(|(request, item)| Mix {
                    request: request.to_string(),
                    item: item.to_string(),
                    session: d["mix"]["session"].as_str().unwrap_or_default().to_string(),
                    title: d["mix"]["title"].as_str().unwrap_or_default().to_string(),
                    library: d["mix"]["library"].as_str().map(str::to_string),
                    at: d["mix"]["at"].as_f64().unwrap_or(0.0),
                }),
                last_seen: d["last_seen"].as_f64().unwrap_or(0.0),
                active: d["active"].as_bool().unwrap_or(false),
                shuffle: d["shuffle"].as_bool().unwrap_or(false),
                repeat: match d["repeat"].as_str() {
                    Some("all") => 1,
                    Some("one") => 2,
                    _ => 0,
                },
                last_state: None,
                last_updated: 0.0,
                queue_length: d["now_playing"]["queue_length"].as_u64().unwrap_or(0) as usize,
            })
        })
        .collect::<Vec<_>>();
    // The account's playback: what the active device has now, never an older one elsewhere.
    if let Some(n) = now_playing(&v["last_state"]) {
        let id = v["last_state"]["device_id"].as_str().unwrap_or_default();
        let active = v["active_device_id"].as_str();
        if let Some(d) = devices.iter_mut().find(|d| d.id == id && (active.is_none() || active == Some(id))) {
            d.last_state = Some(n);
            d.last_updated = v["last_state"]["updated"].as_f64().unwrap_or(0.0);
        }
    }
    // Servers from before "one player per account" don't say which device is active.
    if v.get("active_device_id").is_none() {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
        let active = derive_active(&devices, now);
        for d in devices.iter_mut() {
            d.active = Some(&d.id) == active.as_ref();
        }
    }
    Ok(devices)
}

/// The active device by the server's rule: the online device that is playing
/// (most recent first), else the one that most recently played, paused, within 30 minutes.
pub fn derive_active(devices: &[Device], now: f64) -> Option<String> {
    let latest = |it: &mut dyn Iterator<Item = &Device>| it.max_by(|a, b| a.last_seen.total_cmp(&b.last_seen)).map(|d| d.id.clone());
    let playing = latest(&mut devices.iter().filter(|d| d.online && d.now.as_ref().map(|n| !n.paused).unwrap_or(false)));
    playing.or_else(|| latest(&mut devices.iter().filter(|d| d.online && d.now.is_some() && now - d.last_seen <= 30.0 * 60.0)))
}

/// Which device this app should show and control: `None` is this computer.
/// It follows the account's active device, except while this computer plays
/// itself; with no active device it keeps a device the user picked.
pub fn follow_target(devices: &[Device], own: &str, local_playing: bool, current: Option<&str>) -> Option<String> {
    if local_playing {
        return None;
    }
    let usable = |id: &str| devices.iter().any(|d| d.id == id && d.id != own && !d.current && d.selectable());
    match devices.iter().find(|d| d.active) {
        Some(a) if a.id == own || a.current => None,
        Some(a) if usable(&a.id) => Some(a.id.clone()),
        Some(_) => None,
        // Nothing active: keep a device the user picked, else stay with the device that
        // played last (as Spotify does: pressing play resumes the music there).
        None => current.filter(|c| usable(c)).map(str::to_string).or_else(|| {
            devices.iter().find(|d| d.last_state.is_some()).filter(|d| usable(&d.id)).map(|d| d.id.clone())
        }),
    }
}

/// The account's last playback that belongs to a device this computer can't
/// follow (offline, or not controllable): continue it here when play is pressed.
pub fn resume_here<'a>(devices: &'a [Device], own: &str) -> Option<&'a Device> {
    devices.iter().find(|d| d.last_state.is_some() && d.id != own && !d.current && !d.selectable())
}

/// One line under a device's name in the picker.
/// Whether it plays, never what: the music shown is this computer's, or the device it controls.
pub fn status(d: &Device) -> String {
    match (&d.now, d.online) {
        (Some(n), true) if !n.paused => "Playing".into(),
        (Some(_), true) => "Paused".into(),
        (_, false) => "Offline".into(),
        (None, true) if !d.controllable => "Can't be controlled".into(),
        (None, true) => "Ready".into(),
    }
}

/// Up to 200 ids starting at `start`, as the server accepts; returns them and the new start.
pub fn play_window(ids: &[String], start: usize) -> (Vec<String>, usize) {
    const MAX: usize = 200;
    if ids.len() <= MAX {
        return (ids.to_vec(), start.min(ids.len().saturating_sub(1)));
    }
    let from = start.saturating_sub(10).min(ids.len() - MAX);
    (ids[from..from + MAX].to_vec(), start - from)
}

impl Client {
    pub async fn devices(&self) -> Result<Vec<Device>> {
        let r = self
            .http()
            .get(format!("{}/backend/v1/devices", self.session.server))
            .header("Authorization", self.auth())
            .timeout(Duration::from_secs(8))
            .send()
            .await?
            .error_for_status()?;
        parse_devices(&r.text().await?)
    }

    async fn backend_post(&self, path: &str, body: serde_json::Value) -> Result<()> {
        // A play command waits on Jellyfin, which can take ten seconds to pass a long queue on:
        // giving up first would call a move that still happens a failure.
        self.backend_post_within(path, body, Duration::from_secs(40)).await
    }

    async fn backend_post_within(&self, path: &str, body: serde_json::Value, timeout: Duration) -> Result<()> {
        let r = self
            .http()
            .post(format!("{}/backend/v1{path}", self.session.server))
            .header("Authorization", self.auth())
            .timeout(timeout)
            .json(&body)
            .send()
            .await?;
        if !r.status().is_success() {
            let code = r.status();
            let detail = r.json::<serde_json::Value>().await.ok().and_then(|v| v["detail"].as_str().map(str::to_string));
            anyhow::bail!("{}", detail.unwrap_or_else(|| format!("The server said {code}")));
        }
        Ok(())
    }

    /// `action` with its extra fields (`position_seconds`, `volume`, `item_ids`, …).
    pub async fn device_command(&self, device: &str, action: &str, mut extra: serde_json::Value) -> Result<()> {
        if !extra.is_object() {
            extra = serde_json::json!({});
        }
        extra["device_id"] = device.into();
        extra["action"] = action.into();
        // In the order pressed: side by side, a slow server could take the last press first.
        // A dragged volume doesn't wait behind a move.
        let _turn = match action {
            "volume" => None,
            _ => Some(self.party_line.lock().await),
        };
        self.backend_post("/devices/command", extra).await
    }

    /// The queue a device last reported, where its current track is in it, and each
    /// entry's position in the device's whole queue (for `queue_jump`).
    pub async fn device_queue_full(&self, device: &str) -> Result<(Vec<Track>, Option<usize>, Vec<usize>)> {
        let r = self
            .http()
            .get(format!("{}/backend/v1/devices/{}/queue", self.session.server, urlencoding::encode(device)))
            .header("Authorization", self.auth())
            .query(&[("limit", "100")])
            .timeout(Duration::from_secs(10))
            .send()
            .await?
            .error_for_status()?;
        #[derive(serde::Deserialize)]
        struct Body {
            #[serde(default)]
            items: Vec<crate::jellyfin::Item>,
            index: Option<usize>,
            #[serde(default)]
            indexes: Vec<usize>,
        }
        let b: Body = r.json().await?;
        Ok((b.items.iter().map(Track::from).collect(), b.index, b.indexes))
    }

    pub async fn device_queue(&self, device: &str) -> Result<(Vec<Track>, Option<usize>)> {
        let (tracks, index, _) = self.device_queue_full(device).await?;
        Ok((tracks, index))
    }

    pub async fn transfer(&self, to: &str, from: Option<&str>) -> Result<()> {
        let mut body = serde_json::json!({ "to": to });
        if let Some(f) = from {
            body["from"] = f.into();
        }
        let _turn = self.party_line.lock().await;
        self.backend_post_within("/devices/transfer", body, Duration::from_secs(40)).await
    }
}

/// How long the player shows the music being moved, while the server moves it: Jellyfin can
/// take ten seconds to pass a long queue on.
const MOVE_HOLD: Duration = Duration::from_secs(30);
/// After the server has passed the music on: time for the device to start it and say so.
const AFTER_MOVE: Duration = Duration::from_secs(8);
/// How long a pause waits for the music on its way here.
const ARRIVE_HOLD: Duration = Duration::from_secs(10);

/// What the player shows for a device the music is moving to: the moving music, playing, held
/// against the device's reports (its old state) until it reports that music or `until`.
pub fn moving_view(d: &Device, moving: Option<NowPlaying>, until: Instant) -> RemoteView {
    let base = RemoteView::of(d);
    let Some(n) = moving else { return base };
    let pending = Pending { track: Some(n.track.id.clone()), paused: Some(false), until: Some(until), ..Default::default() };
    RemoteView { now: Some(n), at: Some(Instant::now()), stopped: false, pending, ..base }
}

/// The device the player controls when it isn't this computer.
#[derive(Clone, Debug)]
pub struct Target {
    pub id: String,
    pub name: String,
}

/// Last known playback on the target, moved forward locally between polls.
#[derive(Clone, Debug, Default)]
pub struct RemoteView {
    pub now: Option<NowPlaying>,
    pub at: Option<Instant>,
    pub volume: Option<u8>,
    pub shuffle: bool,
    pub repeat: i32,
    /// Changes made here that the device hasn't confirmed yet.
    pub pending: Pending,
    /// The device isn't playing anything; the view is its last playback.
    pub stopped: bool,
}

impl RemoteView {
    fn of(d: &Device) -> Self {
        // A device that stopped still shows what it last played, paused.
        let stopped = d.now.is_none() && d.last_state.is_some();
        let now = d.now.clone().or_else(|| d.last_state.clone().map(|n| NowPlaying { paused: true, ..n }));
        RemoteView { now, at: Some(Instant::now()), volume: d.volume, shuffle: d.shuffle, repeat: d.repeat, pending: Pending::default(), stopped }
    }
}

/// Where the shown track sits in a followed device's queue: the reported index, or the
/// occurrence of the shown track nearest to it (while a skip waits for the device).
pub fn display_index(ids: &[&str], reported: Option<usize>, shown: Option<&str>) -> Option<usize> {
    let i = reported?;
    match shown {
        Some(id) if ids.get(i).is_none_or(|t| *t != id) => ids
            .iter()
            .enumerate()
            .filter(|(_, t)| **t == id)
            .min_by_key(|(k, _)| k.abs_diff(i))
            .map(|(k, _)| k)
            .or(Some(i)),
        _ => Some(i),
    }
}

/// What this computer just asked the followed device to change. Each value is
/// shown until the device reports the same, or until `until`; reports that
/// arrive in between (sent before the device acted) are ignored for it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pending {
    pub track: Option<String>,
    pub paused: Option<bool>,
    pub seek: Option<f64>,
    pub volume: Option<u8>,
    pub shuffle: Option<bool>,
    pub repeat: Option<i32>,
    pub until: Option<Instant>,
}

impl Pending {
    fn is_empty(&self) -> bool {
        self.track.is_none() && self.paused.is_none() && self.seek.is_none() && self.volume.is_none() && self.shuffle.is_none() && self.repeat.is_none()
    }

    /// Record what changed between two views of the same device.
    fn note(&mut self, before: &RemoteView, after: &RemoteView, now: Instant) {
        let (b, a) = (before.now.as_ref(), after.now.as_ref());
        if let (Some(b), Some(a)) = (b, a) {
            if b.track.id != a.track.id {
                self.track = Some(a.track.id.clone());
                self.seek = None;
            }
            if b.paused != a.paused {
                self.paused = Some(a.paused);
            }
            if (before.position_at(now) - a.position).abs() > 1.0 {
                self.seek = Some(a.position);
            }
        } else if let Some(a) = a {
            self.track = Some(a.track.id.clone());
        }
        if before.volume != after.volume {
            self.volume = after.volume;
        }
        if before.shuffle != after.shuffle {
            self.shuffle = Some(after.shuffle);
        }
        if before.repeat != after.repeat {
            self.repeat = Some(after.repeat);
        }
        self.until = Some(now + Duration::from_secs(4));
    }
}

/// Fold a fresh report from the device into what the player shows. The clock
/// never steps back by a little (reports lag behind), each change made here holds
/// until the device reports the same value (or the hold runs out), and a new
/// track the device reports always wins, unless we just asked for another one.
pub fn merge_view(old: &RemoteView, new: RemoteView, now: Instant) -> RemoteView {
    let mut p = if old.pending.until.map(|u| u > now).unwrap_or(false) { old.pending.clone() } else { Pending::default() };
    let new_track = new.now.as_ref().map(|n| n.track.id.clone());
    if let Some(want) = &p.track {
        // A stopped device shows what it played last, even when that is the same music: it
        // hasn't come there yet (a pause meanwhile was sent as "play it there" again).
        if new_track.as_ref() == Some(want) && !new.stopped {
            p.track = None;
        } else {
            // A report from before the device switched track: keep what we show.
            let mut out = old.clone();
            out.pending = p;
            return out;
        }
    }
    let same_track = old.now.as_ref().map(|n| n.track.id.clone()) == new_track && new_track.is_some();
    if !same_track {
        return new;
    }
    let shown = old.position_at(now);
    let mut out = new;
    {
        let n = out.now.as_mut().unwrap();
        if let Some(want) = p.paused {
            if n.paused == want { p.paused = None } else { n.paused = want }
        }
        if let Some(_) = p.seek {
            if (n.position - shown).abs() < 3.0 {
                p.seek = None;
            } else {
                n.position = shown;
                out.at = Some(now);
            }
        }
    }
    if let Some(want) = p.volume {
        if out.volume == Some(want) { p.volume = None } else { out.volume = Some(want) }
    }
    if let Some(want) = p.shuffle {
        if out.shuffle == want { p.shuffle = None } else { out.shuffle = want }
    }
    if let Some(want) = p.repeat {
        if out.repeat == want { p.repeat = None } else { out.repeat = want }
    }
    if p.seek.is_none() {
        let n = out.now.as_mut().unwrap();
        let both_playing = !n.paused && !old.now.as_ref().unwrap().paused;
        // A report a little behind our own clock is just late: keep counting smoothly.
        if both_playing && n.position < shown && shown - n.position < 5.0 {
            n.position = shown;
            out.at = Some(now);
        }
    }
    out.pending = if p.is_empty() { Pending::default() } else { p };
    out
}

impl RemoteView {
    pub fn position(&self) -> f64 {
        self.position_at(Instant::now())
    }

    pub fn position_at(&self, now: Instant) -> f64 {
        match (&self.now, self.at) {
            (Some(n), Some(at)) if !n.paused => {
                let p = n.position + now.saturating_duration_since(at).as_secs_f64();
                if n.track.duration > 0.0 { p.min(n.track.duration) } else { p }
            }
            (Some(n), _) => n.position,
            _ => 0.0,
        }
    }
}

impl App {
    /// One line for tests: the device followed, what the player shows, a move under way.
    pub fn party_state(&self) -> String {
        let t = self.remote_target().map(|t| t.name).unwrap_or_else(|| "this computer".into());
        let shown = self.shown_track().map(|t| t.title).unwrap_or_default();
        let playing = if self.target.borrow().is_some() {
            self.remote_view.borrow().now.as_ref().is_some_and(|n| !n.paused)
        } else {
            self.q.borrow().playing
        };
        let pos = if self.target.borrow().is_some() { self.remote_view.borrow().position() } else { self.q.borrow().position };
        format!("PARTY target={t:?} shows={shown:?} playing={playing} pos={pos:.1} moving={:?} local_loaded={} devices={} socket={}",
            self.party_moving.borrow(), self.q.borrow().loaded, self.devices.borrow().len(),
            self.party_socket_up.load(std::sync::atomic::Ordering::Relaxed))
    }

    pub fn party_available(&self) -> bool {
        self.online().map(|c| c.medu()).unwrap_or(false)
    }

    pub fn remote_target(&self) -> Option<Target> {
        self.target.borrow().clone()
    }

    fn own_device_id(&self) -> String {
        self.cfg.borrow().device_id.clone()
    }

    /// Keep the device list fresh: the server pushes changes over
    /// `/backend/v1/devices/socket`; polling covers the socket being down.
    pub fn party_schedule(&self) {
        if !self.party_available() {
            self.party_timer.stop();
            if let Some(t) = self.party_socket.borrow_mut().take() {
                t.abort();
            }
            self.each_party(|p| p.set_available(false));
            return;
        }
        self.each_party(|p| p.set_available(true));
        if self.party_socket.borrow().is_none() {
            if let Some(c) = self.online() {
                let up = self.party_socket_up.clone();
                *self.party_socket.borrow_mut() = Some(self.rt.spawn(devices_socket(c, up)));
            }
        }
        let pushed = self.party_socket_up.load(std::sync::atomic::Ordering::Relaxed);
        let every = Duration::from_secs(if pushed { 30 } else { 3 });
        if self.party_timer.running() && self.party_timer.interval() == every {
            return;
        }
        self.party_timer.start(slint::TimerMode::Repeated, every, || with_app(|app| {
            app.party_refresh();
            app.party_schedule();
        }));
    }

    pub fn each_party(&self, f: impl Fn(&Party)) {
        f(&self.ui.global::<Party>());
        f(&self.mini.global::<Party>());
    }

    pub fn party_refresh(self: &Rc<Self>) {
        let Some(c) = self.online() else { return };
        if !c.medu() || self.party_busy.get() {
            return;
        }
        self.party_busy.set(true);
        self.task(|app| async move {
            let result = app.bg(async move { c.devices().await }).await;
            app.party_busy.set(false);
            match result {
                Some(Ok(devices)) => app.party_update(devices),
                Some(Err(e)) => eprintln!("MĒDU Party: devices: {e:#}"),
                None => {}
            }
        });
    }

    pub fn party_update(self: &Rc<Self>, devices: Vec<Device>) {
        // A station moved here from another device: tune in, here.
        let own = self.own_device_id();
        let paused = devices.iter().any(|d| d.id == own && d.tune_paused);
        if let Some((station, request, at)) = devices.iter().find(|d| d.id == own).and_then(|d| d.tune.clone()) {
            let new = TUNED.with(|t| t.borrow_mut().insert(request.clone()));
            // Only a fresh request: one a restart finds still listed was meant for before.
            let now = unix_now();
            // A pause comes over another connection, and may have been here before the station it
            // was for: the list says it too.
            let before = self.party_tuned.replace(Some((request.clone(), paused)));
            if before.is_some_and(|(r, was)| r == request && was != paused) && (now - at).abs() < 6.0 {
                self.set_playing(!paused);
            }
            let reread = devices.iter().any(|d| d.id == own && d.tune_reread);
            if new && reread {
                // Played here, its schedule is read anew; paused, it stays paused.
                self.fm_reread(&station);
            } else if new && (now - at).abs() < 20.0 && at > self.party_played.get() {
                self.party_coming_here.set(false);
                *self.party_tuning_view.borrow_mut() = self.remote_view.borrow().now.clone().filter(|n| n.fm.is_some());
                self.set_target(None);
                if paused {
                    self.party_arrive_paused.set(Some(Instant::now() + MOVE_HOLD));
                }
                if !self.fm_reread(&station) {
                    self.tune_fm(station);
                }
                self.party_hold.set(Some(Instant::now() + Duration::from_secs(5)));
            }
        }
        // Music moved here from a mix: the mix goes on here, topped up as it was there. Looked
        // at with every list while the move is fresh, as the list can come before the music.
        if let Some(mix) = devices.iter().find(|d| d.id == own).and_then(|d| d.mix.clone()) {
            let fresh = (unix_now() - mix.at).abs() < 60.0;
            let arrived = {
                let q = self.q.borrow();
                // (Its song may have been skipped already: 2026-12-26 15:54:24, a second after.)
                !q.live && q.index.is_some() && q.tracks.iter().any(|t| t.id == mix.item)
            };
            // Not once per request: this computer may still have had that song in its queue
            // when the list came, and the music arriving after it starts a new queue.
            if fresh && arrived && !self.radio_active() && !self.fm_waiting() {
                // An empty session (it had run dry there) starts a new one from a recent song.
                let dry = mix.session.is_empty();
                self.start_radio(mix.session, mix.title, dry, mix.library);
            }
        }
        let current = self.remote_target();
        let held = self.party_hold.get().map(|t| t > Instant::now()).unwrap_or(false);
        if held {
            self.party_look_again(self.party_hold.get());
        }
        let next = if held {
            // Just picked a device: the server needs a moment to catch up.
            current.as_ref().map(|t| t.id.clone())
        } else {
            let local_playing = {
                let q = self.q.borrow();
                // Tuning in to a station is playing here too: the gap before it sounds must not
                // hand the music to whichever device the server calls active in that moment.
                // Nor while a station wanted on here is being tried again.
                (q.loaded && q.playing) || self.tuner_tuning_in() || self.fm_waiting()
            };
            follow_target(&devices, &self.own_device_id(), local_playing, current.as_ref().map(|t| t.id.as_str()))
        };
        match next.as_ref().and_then(|id| devices.iter().find(|d| &d.id == id)) {
            Some(d) => {
                let switched = current.as_ref().map(|t| t.id != d.id).unwrap_or(true);
                if switched {
                    self.set_target(Some(Target { id: d.id.clone(), name: d.name.clone() }));
                } else if let Some(t) = self.target.borrow_mut().as_mut() {
                    t.name = d.name.clone();
                }
                let merged = merge_view(&self.remote_view.borrow(), RemoteView::of(d), Instant::now());
                let waiting = merged.pending.until.filter(|_| !merged.pending.is_empty());
                *self.remote_view.borrow_mut() = merged;
                self.party_look_again(waiting);
                self.show_remote();
                self.remote_queue_refresh(d);
            }
            None => {
                if let Some(t) = current {
                    let gone = !devices.iter().any(|d| d.id == t.id && d.selectable());
                    self.set_target(None);
                    if gone {
                        self.toast(format!("{} disconnected", t.name));
                    }
                }
                if !held {
                    if let Some(d) = resume_here(&devices, &self.own_device_id()) {
                        self.adopt_last_state(d);
                    }
                }
            }
        }
        // Not while the server is still being told: the device shows its old music until then.
        let told = self.party_moving.borrow().is_none();
        let sent = self.party_sent_to.borrow().as_ref().filter(|_| told).map(|id| sent_music(&devices, id));
        *self.devices.borrow_mut() = devices;
        self.party_rows();
        match sent {
            Some(Sent::Landed) => *self.party_sent_to.borrow_mut() = None,
            Some(Sent::Gone) => self.party_bring_back(),
            _ => {}
        }
    }

    /// A list that came during the hold after a pick (or after a press shown at once) was not
    /// followed in full, and the server only sends another when something changes: look again as
    /// soon as the hold is over.
    fn party_look_again(self: &Rc<Self>, until: Option<Instant>) {
        let Some(until) = until else { return };
        if self.party_hold_timer.running() {
            return;
        }
        let left = until.saturating_duration_since(Instant::now()) + Duration::from_millis(50);
        self.party_hold_timer.start(slint::TimerMode::SingleShot, left, || with_app(|app| {
            // Held anew meanwhile (another pick): its list starts this again.
            app.party_refresh();
        }));
    }

    /// The device the music was just sent to went away (its app closed, the phone slept) before
    /// playing it: the music plays on here, instead of nowhere. A moment's grace first, for a
    /// connection that only blinked.
    fn party_bring_back(self: &Rc<Self>) {
        let pick = self.party_picks.get();
        self.task(move |app| async move {
            app.bg(async { tokio::time::sleep(Duration::from_secs(2)).await }).await;
            let Some(id) = app.party_sent_to.borrow().clone() else { return };
            let gone = matches!(sent_music(&app.devices.borrow(), &id), Sent::Gone);
            let recent = app.party_sent_at.get().is_some_and(|at| at.elapsed() < MOVE_HOLD);
            if !gone || app.party_picks.get() != pick || app.party_moving.borrow().is_some() {
                return;
            }
            *app.party_sent_to.borrow_mut() = None;
            let Some(t) = app.remote_target().filter(|t| t.id == id && recent) else { return };
            let name = t.name.clone();
            app.move_here(t);
            app.toast(format!("{name} went away before it could play. The music stays here"));
        });
    }

    /// The picker's rows: this computer first, then the other devices as the server ordered them.
    fn party_rows(&self) {
        let devices = self.devices.borrow();
        let own = self.own_device_id();
        let target = self.target.borrow().as_ref().map(|t| t.id.clone());
        let mut rows = vec![PartyDevice {
            id: "".into(),
            name: format!("This computer ({})", crate::jellyfin::device_name()).into(),
            kind: 0,
            status: if target.is_none() { "Playing here".into() } else { "Play here".into() },
            playing: target.is_none() && self.q.borrow().playing,
            selectable: true,
            selected: target.is_none(),
            offline: false,
            can_continue: false,
        }];
        for d in devices.iter().filter(|d| d.id != own && !d.current) {
            rows.push(PartyDevice {
                id: d.id.as_str().into(),
                name: d.name.as_str().into(),
                kind: d.kind(),
                status: status(d).into(),
                playing: d.online && d.now.as_ref().map(|n| !n.paused).unwrap_or(false),
                selectable: d.selectable(),
                selected: target.as_deref() == Some(d.id.as_str()),
                offline: !d.online,
                can_continue: !d.online && d.resume.is_some(),
            });
        }
        let others = rows.len() > 1;
        let target_name = self.target.borrow().as_ref().map(|t| t.name.clone()).unwrap_or_default();
        let sending = self.party_send.borrow().is_some();
        drop(devices);
        self.each_party(|p| {
            p.set_devices(ModelRc::from(Rc::new(VecModel::from(rows.clone()))));
            p.set_has_others(others);
            p.set_target_name(target_name.as_str().into());
            p.set_sending(sending);
        });
    }

    /// Go back to playing on this computer (sign-out, offline, music sent here).
    pub fn release_target(self: &Rc<Self>) {
        if self.target.borrow().is_some() {
            self.set_target(None);
        }
    }

    fn set_target(self: &Rc<Self>, target: Option<Target>) {
        let was_remote = self.target.borrow().is_some();
        *self.target.borrow_mut() = target;
        self.remote_queue_key.borrow_mut().clear();
        *self.remote_queue.borrow_mut() = (Vec::new(), None);
        if self.target.borrow().is_none() {
            *self.remote_view.borrow_mut() = RemoteView::default();
            if was_remote {
                // Show this computer's own player state again. The station too: the device
                // shown was perhaps on one, and its name and "Live" stayed on this computer's
                // own songs (2026-12-28: "92.3 VCRR FM" over a plain queue, from the phone).
                self.now_playing_changed();
                self.fm_changed();
                let (v, shuffle, repeat) = {
                    let q = self.q.borrow();
                    (self.cfg.borrow().volume, q.shuffle, q.repeat)
                };
                self.each_player(|p| {
                    p.set_volume(v);
                    p.set_shuffle(shuffle);
                    p.set_repeat(repeat);
                });
            }
        }
        self.party_rows();
        self.party_schedule();
        self.refresh_queue();
    }

    /// The track the player shows: the followed device's (fully looked up once
    /// known), or this computer's. Hearts, menus and media keys act on this one.
    pub fn shown_track(&self) -> Option<Track> {
        if self.target.borrow().is_none() {
            return self.q.borrow().current().cloned();
        }
        let view = self.remote_view.borrow();
        let t = &view.now.as_ref()?.track;
        Some(self.remote_tracks.borrow().get(&t.id).cloned().unwrap_or_else(|| t.clone()))
    }

    /// The cover id for the followed device's track, once its own cover is known.
    pub fn remote_image_id(&self) -> Option<String> {
        let view = self.remote_view.borrow();
        let t = &view.now.as_ref()?.track;
        self.remote_art.borrow().get(&t.id).cloned()
    }

    pub fn remote_artist_id(&self) -> Option<String> {
        let view = self.remote_view.borrow();
        let t = &view.now.as_ref()?.track;
        self.remote_artist.borrow().get(&t.id).cloned()
    }

    /// Look up which cover a track playing elsewhere really has.
    fn resolve_remote_art(&self, track_id: String) {
        if track_id.is_empty() || self.remote_art.borrow().contains_key(&track_id) || !self.remote_art_pending.borrow_mut().insert(track_id.clone()) {
            return;
        }
        let Some(c) = self.online() else { return };
        with_app(|app| {
            app.task(|app| async move {
                let id = track_id.clone();
                let r = app.bg(async move { c.tracks_by_ids(&[id]).await }).await;
                app.remote_art_pending.borrow_mut().remove(&track_id);
                let track = match r {
                    Some(Ok(tracks)) => tracks.into_iter().next(),
                    // Leave it unresolved so a later update tries again.
                    _ => return,
                };
                if let Some(t) = &track {
                    app.remote_tracks.borrow_mut().insert(track_id.clone(), t.clone());
                }
                let (image, artist) = track.map(|t| (t.image_id, t.artist_id)).unwrap_or_default();
                app.remote_artist.borrow_mut().insert(track_id.clone(), artist);
                app.remote_art.borrow_mut().insert(track_id, image);
                if app.target.borrow().is_some() {
                    app.show_remote();
                }
            })
        });
    }

    /// Put the target's playback on the player bar, both windows.
    pub fn show_remote(&self) {
        let view = self.remote_view.borrow().clone();
        let pos = view.position();
        let image_id = self.remote_image_id();
        if image_id.is_none() {
            if let Some(n) = &view.now {
                self.resolve_remote_art(n.track.id.clone());
            }
        }
        let img = image_id.as_ref().and_then(|id| self.images.borrow().get(id).cloned());
        let artist_id = self.remote_artist_id().unwrap_or_default();
        let favorite = self.shown_track().map(|t| t.favorite).unwrap_or(false);
        self.set_art_colors(image_id.as_deref().unwrap_or(""), img.as_ref());
        if let Some(id) = image_id.filter(|id| !id.is_empty()) {
            if img.is_none() {
                with_app(|app| app.need_image(id));
            }
        }
        self.each_player(|p| {
            p.set_buffering(false);
            p.set_radio("".into());
            match &view.now {
                Some(n) => {
                    let t = &n.track;
                    p.set_has_track(true);
                    p.set_track_id(t.id.as_str().into());
                    p.set_title(t.title.as_str().into());
                    p.set_artist(t.artist.as_str().into());
                    p.set_album(t.album.as_str().into());
                    p.set_album_id(t.album_id.as_str().into());
                    p.set_artist_id(artist_id.as_str().into());
                    p.set_duration(t.duration as f32);
                    p.set_position(pos as f32);
                    p.set_playing(!n.paused);
                    p.set_favorite(favorite);
                    p.set_has_art(img.is_some());
                    p.set_art(img.clone().unwrap_or_default());
                }
                None => {
                    p.set_has_track(false);
                    p.set_track_id("".into());
                    p.set_title("".into());
                    p.set_artist("".into());
                    p.set_album("".into());
                    p.set_duration(0.0);
                    p.set_position(0.0);
                    p.set_playing(false);
                    p.set_has_art(false);
                }
            }
            if let Some(v) = view.volume {
                p.set_volume(v as f32 / 100.0);
            }
            p.set_shuffle(view.shuffle);
            p.set_repeat(view.repeat);
        });
        self.fm_changed();
        if let Some(tray) = self.tray.borrow().as_ref() {
            let text = view.now.as_ref().map(|n| format!("{} — {}", n.track.title, n.track.artist)).unwrap_or_default();
            tray.set_now_playing(text.into());
            tray.set_playing(view.now.as_ref().map(|n| !n.paused).unwrap_or(false));
        }
        self.publish_metadata();
        self.publish_playback();
    }

    /// Fetch the active device's queue when its track (or queue) changed.
    fn remote_queue_refresh(self: &Rc<Self>, d: &Device) {
        // A new queue (a radio, an album) changes its length even when the track stays the same.
        let playing = d.now.as_ref().map(|n| n.track.id.clone()).unwrap_or_default();
        let key = format!("{}|{}|{}", d.id, playing, d.queue_length);
        if *self.remote_queue_key.borrow() == key {
            return;
        }
        *self.remote_queue_key.borrow_mut() = key.clone();
        let Some(c) = self.online() else { return };
        let id = d.id.clone();
        let device = d.clone();
        self.task(|app| async move {
            let r = app.bg(async move { c.device_queue_full(&id).await }).await;
            if *app.remote_queue_key.borrow() != key {
                return;
            }
            // The server records a queue from the device's reports: right after a new one starts, it
            // can still hold the old one. A queue whose current entry isn't the playing track is stale.
            let stale = matches!(&r, Some(Ok((tracks, index, _))) if !playing.is_empty()
                && index.and_then(|i| tracks.get(i)).map(|t| t.id != playing).unwrap_or(true));
            if stale {
                app.remote_queue_key.borrow_mut().clear();
                let tries = app.remote_queue_retries.get();
                if tries < 8 {
                    app.remote_queue_retries.set(tries + 1);
                    let d = device.clone();
                    app.task(|app| async move {
                        app.bg(async { tokio::time::sleep(Duration::from_millis(700)).await }).await;
                        if app.remote_target().is_some_and(|t| t.id == d.id) {
                            let now = app.devices.borrow().iter().find(|x| x.id == d.id).cloned();
                            if let Some(now) = now {
                                app.remote_queue_refresh(&now);
                            }
                        }
                    });
                }
            } else {
                app.remote_queue_retries.set(0);
            }
            *app.remote_queue.borrow_mut() = match r {
                Some(Ok((tracks, index, indexes))) if !tracks.is_empty() => {
                    *app.remote_queue_indexes.borrow_mut() = indexes;
                    (tracks, index)
                }
                _ => {
                    // Not reported yet (or the request failed): ask again on the next update.
                    app.remote_queue_key.borrow_mut().clear();
                    (Vec::new(), None)
                }
            };
            app.refresh_queue();
        });
    }

    /// Next Up and History for the active device: (upcoming, history newest first).
    /// Where the shown track sits in the followed device's fetched queue. That is the device's
    /// reported index, except while a Next/Previous waits for the device to confirm it: then the
    /// list follows the track already shown, so quick repeated skips move it one row each and
    /// late reports in between don't throw it back and forth.
    pub fn remote_display_index(&self) -> Option<usize> {
        let (tracks, index) = &*self.remote_queue.borrow();
        let shown = self.remote_view.borrow().now.as_ref().map(|n| n.track.id.clone());
        let ids: Vec<&str> = tracks.iter().map(|t| t.id.as_str()).collect();
        display_index(&ids, *index, shown.as_deref())
    }

    pub fn remote_queue_lists(&self) -> (Vec<Track>, Vec<Track>) {
        let index = self.remote_display_index();
        let (tracks, _) = &*self.remote_queue.borrow();
        match index {
            Some(i) if i < tracks.len() => {
                let mut history = tracks[..i].to_vec();
                history.reverse();
                (tracks[i + 1..].to_vec(), history)
            }
            _ => (Vec::new(), Vec::new()),
        }
    }

    /// A Next Up / History row clicked while following: play the device's queue from there.
    pub fn remote_queue_jump(self: &Rc<Self>, history: bool, row: usize) -> bool {
        if self.target.borrow().is_none() {
            return false;
        }
        let index = self.remote_display_index();
        let tracks = self.remote_queue.borrow().0.clone();
        let Some(i) = index else { return true };
        let pos = if history { i.checked_sub(row + 1) } else { Some(i + 1 + row) };
        let Some(pos) = pos.filter(|p| *p < tracks.len()) else { return true };
        // Jump inside the device's whole queue, so nothing after the window is lost.
        let absolute = self.remote_queue_indexes.borrow().get(pos).copied();
        match absolute {
            Some(index) => {
                let track = tracks[pos].clone();
                self.remote_edit(|v| v.now = Some(NowPlaying { track, paused: false, position: 0.0, fm: v.now.as_ref().and_then(|n| n.fm.clone()) }));
                self.remote_command("queue_jump", serde_json::json!({ "index": index }));
            }
            None => {
                self.remote_play("play", &tracks, pos);
            }
        }
        true
    }

    pub fn remote_shuffle(self: &Rc<Self>) -> bool {
        if self.target.borrow().is_none() {
            return false;
        }
        let on = !self.remote_view.borrow().shuffle;
        self.remote_edit(|v| v.shuffle = on);
        self.remote_command("shuffle", serde_json::json!({ "on": on }));
        true
    }

    pub fn remote_repeat(self: &Rc<Self>) -> bool {
        if self.target.borrow().is_none() {
            return false;
        }
        // Same order as this computer: off → one → all → off.
        let next = match self.remote_view.borrow().repeat {
            0 => 2,
            2 => 1,
            _ => 0,
        };
        self.remote_edit(|v| v.repeat = next);
        let mode = ["off", "all", "one"][next as usize];
        self.remote_command("repeat", serde_json::json!({ "mode": mode }));
        true
    }

    /// Called from the half-second tick: keep the target's clock moving between polls.
    pub fn party_tick(&self) {
        if self.target.borrow().is_none() {
            return;
        }
        let view = self.remote_view.borrow();
        if view.now.as_ref().map(|n| !n.paused).unwrap_or(false) {
            let pos = view.position() as f32;
            self.each_player(|p| p.set_position(pos));
        }
    }

    /// Send a command to the target; the next poll corrects the optimistic view.
    pub fn remote_command(self: &Rc<Self>, action: &str, extra: serde_json::Value) {
        let (Some(t), Some(c)) = (self.remote_target(), self.online()) else { return };
        let action = action.to_string();
        self.task(|app| async move {
            let id = t.id.clone();
            let r = app.bg(async move { c.device_command(&id, &action, extra).await }).await;
            if let Some(Err(e)) = r {
                app.toast(format!("{}: {}", t.name, crate::app::root_cause(&e)));
            }
            app.party_refresh();
        });
    }

    /// Play on a followed device that has stopped: it picks its last playback up again.
    fn resume_on_target(self: &Rc<Self>) {
        let (Some(t), Some(c)) = (self.remote_target(), self.online()) else { return };
        self.remote_edit(|v| {
            if let Some(n) = v.now.as_mut() {
                n.paused = false;
            }
            v.stopped = false;
        });
        self.task(|app| async move {
            let id = t.id.clone();
            let r = app.bg(async move { c.transfer(&id, None).await }).await;
            if let Some(Err(e)) = r {
                app.toast(format!("{}: {}", t.name, crate::app::root_cause(&e)));
            }
            app.party_refresh();
        });
    }

    /// Nothing plays and the last playback was on a device this computer can't
    /// follow: put it in this computer's queue, paused, so play continues it here.
    fn adopt_last_state(self: &Rc<Self>, d: &Device) {
        let Some(n) = d.last_state.clone() else { return };
        let key = format!("{}|{}|{}", d.id, n.track.id, d.last_updated);
        if *self.adopted_key.borrow() == key {
            return;
        }
        {
            let q = self.q.borrow();
            if q.loaded || q.playing || self.fm_waiting() {
                return;
            }
            // Already showing that song from that point: nothing to do.
            if q.current().map(|t| t.id == n.track.id).unwrap_or(false) {
                return;
            }
        }
        if let Some(station) = n.fm.clone() {
            // Last on a station: it is still a station here, not its song. Play tunes in to
            // what is on air now.
            *self.adopted_key.borrow_mut() = key;
            if self.fm.borrow().as_ref().is_some_and(|l| l.id == station.id) {
                return;
            }
            self.stop_radio();
            {
                let mut q = self.q.borrow_mut();
                q.tracks = vec![n.track.clone()];
                q.index = Some(0);
                q.position = 0.0;
                q.original = None;
            }
            self.fm_park(station.id.clone(), station.label());
            self.now_playing_changed();
            self.refresh_queue();
            self.persist_queue();
            return;
        }
        *self.adopted_key.borrow_mut() = key.clone();
        let Some(c) = self.online() else { return };
        let id = d.id.clone();
        self.task(|app| async move {
            let (c2, id2) = (c.clone(), id.clone());
            let queue = app.bg(async move { c2.device_queue(&id2).await }).await;
            let (tracks, index) = match queue {
                Some(Ok((tracks, Some(i)))) if i < tracks.len() => (tracks, i),
                _ => {
                    let tid = n.track.id.clone();
                    match app.bg(async move { c.tracks_by_ids(&[tid]).await }).await {
                        Some(Ok(t)) if !t.is_empty() => (t, 0),
                        _ => return,
                    }
                }
            };
            if *app.adopted_key.borrow() != key {
                return;
            }
            if app.q.borrow().loaded || app.q.borrow().playing || app.fm_waiting() {
                return;
            }
            // Leaving a station first: it would take these songs with it.
            app.stop_radio();
            {
                let mut q = app.q.borrow_mut();
                q.tracks = tracks;
                q.index = Some(index);
                q.position = n.position;
                q.original = None;
            }
            app.now_playing_changed();
            app.refresh_queue();
            app.persist_queue();
        });
    }

    /// Optimistic local view change, so the UI answers at once.
    fn remote_edit(&self, f: impl FnOnce(&mut RemoteView)) {
        {
            let mut v = self.remote_view.borrow_mut();
            // Fold the elapsed time in first, so position edits start from "now".
            let pos = v.position();
            if let Some(n) = v.now.as_mut() {
                n.position = pos;
            }
            v.at = Some(Instant::now());
            let before = v.clone();
            f(&mut v);
            // Keep showing the change until the device reports it (or for a few seconds).
            let mut pending = v.pending.clone();
            pending.note(&before, &v, Instant::now());
            v.pending = pending;
        }
        self.show_remote();
    }

    // Transport actions while another device is in control. Each returns true when
    // it handled the action, so the local player leaves it alone.

    /// Play or pause pressed while the music is still on its way here: it is meant for here
    /// (2026-12-17 19:24:43 a pause went to the device the music was leaving, and the music
    /// came in here playing). The music arrives as asked.
    fn arriving_set_playing(self: &Rc<Self>, playing: Option<bool>) -> bool {
        if !self.party_coming_here.get() || self.target.borrow().is_none() {
            return false;
        }
        let shown_paused = self.remote_view.borrow().now.as_ref().map(|n| n.paused).unwrap_or(false);
        let paused = match playing {
            Some(p) => !p,
            None => !shown_paused,
        };
        self.party_arrive_paused.set(paused.then(|| Instant::now() + MOVE_HOLD));
        self.remote_edit(|v| {
            if let Some(n) = v.now.as_mut() {
                n.paused = paused;
            }
            v.pending.paused = Some(paused);
        });
        true
    }

    /// Play or pause (None: the other of the two) while music sent here is still loading, or a
    /// station still tuning in here: it arrives as asked, and what this computer played before
    /// stays out of it (2026-12-18 00:20:30 a pause was lost; with a song in the queue it even
    /// started that). False when nothing is on its way, or when a song playing until then is
    /// to be paused too.
    pub fn arriving_here(&self, playing: Option<bool>) -> bool {
        if self.target.borrow().is_some() {
            return false;
        }
        // Once it is here, play and pause are the ordinary ones again.
        if self.party_incoming.borrow().is_none() && !self.fm_coming() {
            return false;
        }
        let held = self.party_arrive_paused.get().is_some_and(|until| until > Instant::now());
        let paused = match playing {
            Some(p) => !p,
            None => !held,
        };
        self.party_arrive_paused.set(paused.then(|| Instant::now() + ARRIVE_HOLD));
        if paused {
            self.tuner_quiet();
            return !(self.q.borrow().loaded && self.q.borrow().playing);
        }
        true
    }

    pub fn remote_toggle(self: &Rc<Self>) -> bool {
        if self.target.borrow().is_none() {
            return false;
        }
        if self.arriving_set_playing(None) {
            return true;
        }
        if self.remote_view.borrow().stopped {
            self.resume_on_target();
            return true;
        }
        // Said outright, not as "the other one": the device may not have the music yet, so what
        // it would switch from is not what is shown here.
        let mut paused = true;
        self.remote_edit(|v| {
            if let Some(n) = v.now.as_mut() {
                n.paused = !n.paused;
                paused = n.paused;
            }
        });
        self.remote_command(if paused { "pause" } else { "resume" }, serde_json::json!({}));
        true
    }

    pub fn remote_set_playing(self: &Rc<Self>, playing: bool) -> bool {
        if self.target.borrow().is_none() {
            return false;
        }
        if self.arriving_set_playing(Some(playing)) {
            return true;
        }
        if playing && self.remote_view.borrow().stopped {
            self.resume_on_target();
            return true;
        }
        self.remote_edit(|v| {
            if let Some(n) = v.now.as_mut() {
                n.paused = !playing;
            }
        });
        self.remote_command(if playing { "resume" } else { "pause" }, serde_json::json!({}));
        true
    }

    pub fn remote_skip(self: &Rc<Self>, next: bool) -> bool {
        if self.target.borrow().is_none() {
            return false;
        }
        // Shown at once (like volume and seek), and held until the device reports it: the next
        // track from its queue, or for Previous after 3 s, the same track from the start (as the
        // device itself does). Each quick press moves one more.
        let pos = self.remote_view.borrow().position();
        let target = {
            let tracks = &self.remote_queue.borrow().0;
            self.remote_display_index().and_then(|i| {
                if next {
                    tracks.get(i + 1).cloned()
                } else if pos > 3.0 {
                    None
                } else {
                    i.checked_sub(1).and_then(|k| tracks.get(k).cloned())
                }
            })
        };
        match target {
            Some(track) => self.remote_edit(|v| {
                let paused = v.now.as_ref().is_some_and(|n| n.paused);
                v.now = Some(NowPlaying { track, paused, position: 0.0, fm: v.now.as_ref().and_then(|n| n.fm.clone()) });
            }),
            None if !next => self.remote_edit(|v| {
                if let Some(n) = v.now.as_mut() {
                    n.position = 0.0;
                }
            }),
            None => {}
        }
        self.remote_command(if next { "next" } else { "previous" }, serde_json::json!({}));
        self.refresh_queue();
        true
    }

    pub fn remote_seek(self: &Rc<Self>, secs: f64) -> bool {
        if self.target.borrow().is_none() {
            return false;
        }
        self.remote_edit(|v| {
            if let Some(n) = v.now.as_mut() {
                n.position = secs.max(0.0);
            }
        });
        self.remote_command("seek", serde_json::json!({ "position_seconds": secs.max(0.0) }));
        true
    }

    /// Volume drags send at most one command every 150 ms, with the latest value.
    pub fn remote_volume(self: &Rc<Self>, v: f32) -> bool {
        if self.target.borrow().is_none() {
            return false;
        }
        let v = (v.clamp(0.0, 1.0) * 100.0).round() as u8;
        // Shown at once and held while the device catches up, so the slider never bounces.
        self.remote_edit(|view| view.volume = Some(v));
        self.party_volume.set(Some(v));
        if !self.party_volume_timer.running() {
            self.party_volume_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(150), || {
                with_app(|app| {
                    if let Some(v) = app.party_volume.take() {
                        app.remote_command("volume", serde_json::json!({ "volume": v }));
                    }
                })
            });
        }
        true
    }

    /// Play these tracks on the target instead of here. `mode` is "play",
    /// "play_next" or "play_last".
    pub fn remote_play(self: &Rc<Self>, mode: &str, tracks: &[Track], start: usize) -> bool {
        if self.target.borrow().is_none() || tracks.is_empty() {
            return false;
        }
        let ids: Vec<String> = tracks.iter().map(|t| t.id.clone()).collect();
        let (ids, start) = play_window(&ids, start);
        if mode == "play" {
            let first = tracks.get(start).cloned();
            self.remote_edit(|v| {
                v.now = first.map(|track| NowPlaying { track, paused: false, position: 0.0, fm: None });
            });
        }
        let name = self.target.borrow().as_ref().map(|t| t.name.clone()).unwrap_or_default();
        match mode {
            "play_next" => self.toast(format!("Playing next on {name}")),
            "play_last" => self.toast(format!("Added to the queue on {name}")),
            _ => {}
        }
        self.remote_command(mode, serde_json::json!({ "item_ids": ids, "start_index": start }));
        true
    }

    // ------------------------------------------------------------ picker

    pub fn party_opened(self: &Rc<Self>, sending: Option<Vec<String>>) {
        *self.party_send.borrow_mut() = sending;
        self.party_open.set(true);
        self.party_rows();
        self.party_refresh();
        self.party_schedule();
    }

    pub fn party_closed(&self) {
        self.party_open.set(false);
        *self.party_send.borrow_mut() = None;
        self.party_schedule();
    }

    /// "Continue here" on an offline device: play what it played last on this computer.
    pub fn party_continue_here(self: &Rc<Self>, id: String) {
        self.party_hold.set(Some(Instant::now() + Duration::from_secs(5)));
        self.party_closed();
        let Some(c) = self.online() else { return };
        let own = self.own_device_id();
        let Some(d) = self.devices.borrow().iter().find(|d| d.id == id && !d.online && d.resume.is_some()).cloned() else { return };
        self.set_target(None);
        self.task(|app| async move {
            let from = d.id.clone();
            let r = app.bg(async move { c.transfer(&own, Some(&from)).await }).await;
            match r {
                Some(Ok(())) => app.toast(format!("Continuing where {} left off", d.name)),
                Some(Err(e)) => app.toast(format!("Could not continue here: {}", crate::app::root_cause(&e))),
                None => {}
            }
        });
    }

    /// A row of the picker was clicked. `id` "" is this computer.
    pub fn party_pick(self: &Rc<Self>, id: String) {
        self.party_picks.set(self.party_picks.get() + 1);
        // A move under way holds the target for longer: a press meanwhile must not cut that short.
        if self.party_moving.borrow().is_none() {
            self.party_hold.set(Some(Instant::now() + Duration::from_secs(5)));
        }
        let Some(c) = self.online() else { return };
        let device = self.devices.borrow().iter().find(|d| d.id == id).cloned();
        // "Play on …" from a track menu: send those tracks, keep the target as it is.
        if let Some(ids) = self.party_send.borrow_mut().take() {
            self.party_closed();
            if id.is_empty() {
                let tracks = self.party_send_tracks.take();
                self.play_tracks_here(tracks);
                return;
            }
            let Some(d) = device.filter(|d| d.selectable()) else { return };
            self.task(|app| async move {
                let (did, name) = (d.id.clone(), d.name.clone());
                let r = app.bg(async move { c.device_command(&did, "play", serde_json::json!({ "item_ids": ids, "start_index": 0 })).await }).await;
                match r {
                    Some(Ok(())) => app.toast(format!("Playing on {name}")),
                    Some(Err(e)) => app.toast(format!("{name}: {}", crate::app::root_cause(&e))),
                    None => {}
                }
                app.party_refresh();
            });
            return;
        }
        self.party_closed();
        let current = self.remote_target();
        if self.party_moving.borrow().as_deref() == Some(id.as_str()) {
            // Already on its way there: a second press would move it again, from an older place.
            return;
        }
        if id.is_empty() {
            match current {
                Some(t) => self.move_here(t),
                None => self.keep_here(),
            }
            return;
        }
        let Some(d) = device else { return };
        // The music is on its way here from the device shown: picking any device now, that one
        // too, sends on what is coming (2026-12-17 19:44:32 picking the moto again did nothing).
        let coming = self.party_coming_here.get() && current.is_some();
        if !d.online {
            // Never pull the music here from a click meant for that device: say why it can't play.
            self.toast(format!("{} is offline. Open MĒDU on it to play there", d.name));
            return;
        }
        if !d.controllable {
            self.toast(format!("{} can't be controlled from here", d.name));
            return;
        }
        if !coming && current.as_ref().map(|t| t.id == d.id).unwrap_or(false) {
            return;
        }
        self.party_coming_here.set(false);
        self.party_arrive_paused.set(None);
        self.move_to(d, current, coming);
    }

    /// Picking a device plays the user's music there: what plays (or is paused, or waits in the
    /// queue) here, or on the device being controlled. Only with no music anywhere does it just
    /// take control of the device.
    fn move_to(self: &Rc<Self>, d: Device, current: Option<Target>, coming: bool) {
        let Some(c) = self.online() else { return };
        let own = self.own_device_id();
        enum From {
            /// The device this computer controls: the server moves its queue and place.
            Device(String),
            /// This computer's player, loaded (playing or paused): the server moves it as
            /// this computer reports it, a station as a station.
            Here { was_playing: bool },
            /// This computer's queue, not loaded since MĒDU started: the server hasn't heard
            /// of it, so it is sent as it is.
            Queue { ids: Vec<String>, start: usize, position: f64, shuffle: bool, repeat: i32 },
            Nothing,
        }
        let (from, moving) = match &current {
            Some(_) if coming => {
                // It moves on from here, as the server has it, and must not start here when it
                // comes: not its Play, nor the station asked of this computer.
                let shown = self.remote_view.borrow().now.clone();
                if shown.as_ref().is_some_and(|n| n.fm.is_some()) {
                    self.party_played.set(unix_now());
                } else {
                    self.party_skip_move.set(Some(Instant::now() + Duration::from_secs(8)));
                }
                (From::Here { was_playing: false }, shown.map(|n| NowPlaying { paused: false, ..n }))
            }
            Some(t) => {
                let now = self.remote_view.borrow().now.clone();
                match now {
                    Some(n) => (From::Device(t.id.clone()), Some(NowPlaying { paused: false, ..n })),
                    None => (From::Nothing, None),
                }
            }
            None if !self.q.borrow().loaded && !self.q.borrow().live && self.tuner_tuning_in() => {
                // A station still tuning in here (moved here a moment ago): it moves on instead,
                // and stops tuning in here (2026-12-17 19:06:55 an old song went instead).
                self.tuner_call_off();
                self.toast_clear_busy();
                let shown = self.party_tuning_view.borrow_mut().take();
                (From::Here { was_playing: false }, shown.map(|n| NowPlaying { paused: false, ..n }))
            }
            None if !self.q.borrow().loaded && self.party_incoming.borrow().is_some() => {
                // Music sent here is still loading: that is what moves on (the server knows it).
                let shown = self.party_incoming.borrow().clone().flatten();
                (From::Here { was_playing: false }, shown.map(|n| NowPlaying { paused: false, ..n }))
            }
            None => {
                let q = self.q.borrow();
                match q.current().cloned() {
                    Some(track) if q.loaded || q.live => {
                        let fm = if q.live { self.fm_reported() } else { None };
                        (From::Here { was_playing: q.playing }, Some(NowPlaying { track, paused: false, position: q.position, fm }))
                    }
                    Some(track) => {
                        let ids: Vec<String> = q.tracks.iter().map(|t| t.id.clone()).collect();
                        let (ids, start) = play_window(&ids, q.index.unwrap_or(0));
                        let from = From::Queue { ids, start, position: q.position, shuffle: q.shuffle, repeat: q.repeat };
                        (from, Some(NowPlaying { track, paused: false, position: q.position, fm: None }))
                    }
                    None => (From::Nothing, None),
                }
            }
        };
        if matches!(from, From::Nothing) {
            self.party_hold.set(Some(Instant::now() + Duration::from_secs(5)));
            self.set_target(Some(Target { id: d.id.clone(), name: d.name.clone() }));
            *self.remote_view.borrow_mut() = RemoteView::of(&d);
            self.show_remote();
            self.toast(format!("Controlling {}", d.name));
            return;
        }
        // Silent here at once; stopped for good once the music plays there (the server stops
        // this computer too), and playing again if it can't move.
        let was_playing = match &from {
            From::Here { was_playing } => {
                if *was_playing {
                    self.set_playing(false);
                }
                *was_playing
            }
            _ => false,
        };
        self.party_sent_at.set(Some(Instant::now()));
        *self.party_sent_to.borrow_mut() = match &from {
            From::Here { .. } | From::Queue { .. } => Some(d.id.clone()),
            _ => None,
        };
        *self.party_moving.borrow_mut() = Some(d.id.clone());
        self.party_hold.set(Some(Instant::now() + MOVE_HOLD));
        self.set_target(Some(Target { id: d.id.clone(), name: d.name.clone() }));
        // Show the music that is moving, never what the device played before, until it plays.
        *self.remote_view.borrow_mut() = moving_view(&d, moving, Instant::now() + MOVE_HOLD);
        self.show_remote();
        self.toast(format!("Moving the music to {}", d.name));
        self.task(|app| async move {
            let (to, name) = (d.id.clone(), d.name.clone());
            let r = match from {
                From::Device(from) => app.bg(async move { c.transfer(&to, Some(&from)).await }).await,
                From::Here { .. } => app.bg(async move { c.transfer(&to, Some(&own)).await }).await,
                From::Queue { ids, start, position, shuffle, repeat } => {
                    app.bg(async move {
                        c.device_command(&to, "play", serde_json::json!({ "item_ids": ids, "start_index": start, "position_seconds": position })).await?;
                        // Modes go along, as the server does when it moves a queue.
                        if shuffle {
                            c.device_command(&to, "shuffle", serde_json::json!({ "on": true })).await?;
                        }
                        if repeat != 0 {
                            let mode = ["off", "all", "one"][repeat as usize];
                            c.device_command(&to, "repeat", serde_json::json!({ "mode": mode })).await?;
                        }
                        Ok(())
                    })
                    .await
                }
                From::Nothing => unreachable!(),
            };
            if app.party_moving.borrow().as_deref() == Some(d.id.as_str()) {
                *app.party_moving.borrow_mut() = None;
            }
            let still_there = app.remote_target().is_some_and(|t| t.id == d.id);
            match r {
                Some(Ok(())) => {
                    // The device has been told; give it a moment to start and say so.
                    if still_there {
                        app.party_hold.set(Some(Instant::now() + AFTER_MOVE));
                        if let Some(u) = app.remote_view.borrow_mut().pending.until.as_mut() {
                            *u = Instant::now() + AFTER_MOVE;
                        }
                    }
                    if app.remote_target().is_some() {
                        // The music left this computer for good (the server stops it here too).
                        app.stop_playback();
                        app.show_remote();
                    }
                    app.toast(format!("Playing on {name}"));
                }
                Some(Err(e)) => {
                    app.party_hold.set(None);
                    if still_there {
                        app.set_target(None);
                    }
                    if was_playing && app.remote_target().is_none() {
                        app.set_playing(true);
                    }
                    app.toast(format!("Could not move the music to {name}: {}", crate::app::root_cause(&e)));
                }
                None => {}
            }
            app.party_refresh();
        });
    }

    /// "This computer" picked while it is the one shown playing. Another device may be taking the
    /// music at this very moment, unseen here yet: the server knows, and gives it back. Where it
    /// never left, the server says so (409) and nothing changes.
    fn keep_here(self: &Rc<Self>) {
        let own = self.own_device_id();
        let taken = self.devices.borrow().iter().any(|d| d.active && d.id != own && d.now.is_some());
        // Put on here a moment ago: the server may not have heard yet, and would bring the other
        // device's older music instead.
        let fresh = unix_now() - self.party_played.get() < 3.0;
        if fresh || (!self.q.borrow().playing && !taken) {
            return;
        }
        let Some(c) = self.online() else { return };
        self.task(|app| async move {
            if let Some(Err(e)) = app.bg(async move { c.transfer(&own, None).await }).await {
                eprintln!("MĒDU Party: kept here: {}", crate::app::root_cause(&e));
            }
            app.party_refresh();
        });
    }

    /// Back to this computer, bringing the followed device's music along. Until it plays here,
    /// the player keeps showing that music (not this computer's old queue); the Play the server
    /// sends here takes over from there.
    fn move_here(self: &Rc<Self>, t: Target) {
        let Some(c) = self.online() else { return };
        *self.party_sent_to.borrow_mut() = None;
        let own = self.own_device_id();
        let now = self.remote_view.borrow().now.clone();
        // Music sent there a moment ago that it hasn't reported yet comes back all the same
        // (2026-12-17 21:07:49: the pick was dropped, as if there was nothing to bring).
        let just_sent = self.party_sent_at.get().is_some_and(|at| at.elapsed() < MOVE_HOLD);
        if now.is_none() && !just_sent {
            self.party_hold.set(Some(Instant::now() + Duration::from_secs(5)));
            self.set_target(None);
            return;
        }
        let snapshot = {
            let q = self.remote_queue.borrow();
            let shown = self.remote_display_index();
            (q.0.clone(), shown, self.remote_view.borrow().position())
        };
        *self.party_moving.borrow_mut() = Some(String::new());
        self.party_move_landed.set(false);
        self.party_coming_here.set(true);
        self.party_arrive_paused.set(None);
        let pick = self.party_picks.get();
        self.party_hold.set(Some(Instant::now() + MOVE_HOLD));
        if let Some(n) = now {
            let mut v = self.remote_view.borrow_mut();
            let pos = v.position();
            v.pending = Pending { track: Some(n.track.id.clone()), paused: Some(false), until: Some(Instant::now() + MOVE_HOLD), ..Default::default() };
            v.now = Some(NowPlaying { paused: false, position: pos, ..n });
            v.at = Some(Instant::now());
            v.stopped = false;
        }
        self.show_remote();
        self.toast("Moving the music to this computer");
        self.task(|app| async move {
            let from = t.id.clone();
            let r = app.bg(async move { c.transfer(&own, Some(&from)).await }).await;
            if app.party_moving.borrow().as_deref() == Some("") {
                *app.party_moving.borrow_mut() = None;
            }
            if app.party_picks.get() != pick {
                return;   // Another device was picked, or music put on here, meanwhile.
            }
            match r {
                Some(Ok(())) => {
                    app.party_hold.set(Some(Instant::now() + AFTER_MOVE));
                    // The server's Play normally arrives here before its answer does. If it got
                    // lost (the control socket was down), play what moved here ourselves; never
                    // after another pick since (it would start the music here again).
                    app.task(move |app| async move {
                        app.bg(async { tokio::time::sleep(AFTER_MOVE).await }).await;
                        let waiting = app.party_picks.get() == pick
                            && app.remote_target().is_some_and(|x| x.id == t.id)
                            && !app.q.borrow().loaded;
                        if waiting {
                            let (tracks, index, position) = snapshot;
                            app.set_target(None);
                            match index.filter(|i| *i < tracks.len()) {
                                Some(i) => {
                                    {
                                        let mut q = app.q.borrow_mut();
                                        q.tracks = tracks;
                                        q.original = None;
                                    }
                                    app.play_index(i, position, false);
                                }
                                None => app.toast("The music stopped there but didn't start here. Press play"),
                            }
                        }
                    });
                }
                Some(Err(e)) => {
                    app.party_hold.set(None);
                    app.toast(format!("Could not move the music here: {}", crate::app::root_cause(&e)));
                    app.party_refresh();
                }
                None => {}
            }
        });
    }

    /// "Play on → This computer" from a track menu.
    fn play_tracks_here(self: &Rc<Self>, tracks: Vec<Track>) {
        if tracks.is_empty() {
            return;
        }
        let target = self.target.borrow_mut().take();
        self.play_tracks(tracks, 0, false);
        *self.target.borrow_mut() = target;
        if self.target.borrow().is_some() {
            self.show_remote();
        }
    }

    /// Open the picker to play `tracks` on a device of the user's choice.
    pub fn party_send_open(self: &Rc<Self>, tracks: Vec<Track>, x: f32, y: f32) {
        let ids = tracks.iter().map(|t| t.id.clone()).collect();
        *self.party_send_tracks.borrow_mut() = tracks;
        self.party_opened(Some(ids));
        let ctx = self.ui.global::<crate::Ctx>();
        ctx.invoke_close();
        ctx.invoke_show(5, x, y);
    }
}

thread_local! {
    /// Tune requests already acted on (each is in the device list for a minute).
    static TUNED: std::cell::RefCell<std::collections::HashSet<String>> = std::cell::RefCell::new(Default::default());
}

/// What became of music sent to a device.
#[derive(Debug, PartialEq)]
enum Sent {
    /// Still on its way there.
    Coming,
    /// The device plays it (or has it, paused).
    Landed,
    /// The device is no longer there to play it.
    Gone,
}

fn sent_music(devices: &[Device], id: &str) -> Sent {
    match devices.iter().find(|d| d.id == id) {
        Some(d) if !d.selectable() => Sent::Gone,
        None => Sent::Gone,
        // The server shows the music there from the moment it is sent: that is not it playing.
        Some(d) if d.now.is_some() && !d.switching => Sent::Landed,
        Some(_) => Sent::Coming,
    }
}

/// `http://host` → `ws://host/backend/v1/devices/socket`.
fn devices_socket_url(server: &str) -> String {
    let base = server.trim_end_matches('/');
    let base = base.strip_prefix("https://").map(|r| format!("wss://{r}")).or_else(|| base.strip_prefix("http://").map(|r| format!("ws://{r}"))).unwrap_or_else(|| format!("ws://{base}"));
    format!("{base}/backend/v1/devices/socket")
}

/// Receive the device list whenever it changes, until aborted.
async fn devices_socket(c: Client, up: std::sync::Arc<std::sync::atomic::AtomicBool>) {
    use futures_util::{SinkExt, StreamExt};
    use std::sync::atomic::Ordering;
    use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};
    const BACKOFF: [u64; 5] = [1, 2, 5, 15, 30];
    let mut failures = 0usize;
    loop {
        let result: Result<()> = async {
            let mut req = devices_socket_url(&c.session.server).into_client_request()?;
            req.headers_mut().insert("Authorization", c.auth().parse()?);
            let (ws, _) = tokio::time::timeout(Duration::from_secs(10), tokio_tungstenite::connect_async(req)).await??;
            let (mut tx, mut rx) = ws.split();
            up.store(true, Ordering::Relaxed);
            if failures > 0 {
                // Back in touch: a station playing here may have been changed in the studio.
                let _ = slint::invoke_from_event_loop(|| with_app(|app| app.fm_recheck()));
            }
            failures = 0;
            // The server answers each ping with a pong: without any message for DEAD_AFTER the
            // connection is dead (network gone), though TCP may not notice for minutes. Meanwhile
            // `up` would stay true and the list would only be polled every 30 s.
            const DEAD_AFTER: Duration = Duration::from_secs(25);
            let mut ping = tokio::time::interval(Duration::from_secs(10));
            ping.tick().await;
            let deadline = tokio::time::sleep(DEAD_AFTER);
            tokio::pin!(deadline);
            loop {
                tokio::select! {
                    _ = &mut deadline => anyhow::bail!("no message from the server for {} s", DEAD_AFTER.as_secs()),
                    msg = rx.next() => {
                        let Some(msg) = msg else { anyhow::bail!("closed") };
                        deadline.as_mut().reset(tokio::time::Instant::now() + DEAD_AFTER);
                        match msg? {
                            Message::Text(t) => {
                                let v: serde_json::Value = serde_json::from_str(&t).unwrap_or_default();
                                if v["type"] == "devices" {
                                    if let Ok(devices) = parse_devices(&t) {
                                        let _ = slint::invoke_from_event_loop(move || with_app(|app| app.party_update(devices)));
                                    }
                                }
                            }
                            Message::Ping(p) => tx.send(Message::Pong(p)).await?,
                            Message::Close(_) => anyhow::bail!("closed by the server"),
                            _ => {}
                        }
                    }
                    _ = ping.tick() => tx.send(Message::text(r#"{"type":"ping"}"#)).await?,
                }
            }
        }
        .await;
        up.store(false, Ordering::Relaxed);
        if let Err(e) = result {
            if failures == 0 {
                eprintln!("MĒDU Party: devices socket: {e:#}");
            }
        }
        tokio::time::sleep(Duration::from_secs(BACKOFF[failures.min(BACKOFF.len() - 1)])).await;
        failures += 1;
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn music_sent_to_a_device_that_goes_away_is_known_to_be_lost() {
        let list = |body: &str| parse_devices(&format!(r#"{{"devices":[{body}]}}"#)).unwrap();
        let moto = |rest: &str| format!(r#"{{"device_id":"m","name":"Moto","client":"MEDU",{rest}}}"#);
        let song = r#""now_playing":{"track":{"id":"a","name":"A"},"paused":false,"position_seconds":1}"#;
        let on = r#""online":true,"controllable":true"#;
        assert_eq!(sent_music(&list(&moto(&format!("{on},{song},\"switching\":true"))), "m"), Sent::Coming);
        assert_eq!(sent_music(&list(&moto(on)), "m"), Sent::Coming);
        assert_eq!(sent_music(&list(&moto(&format!("{on},{song}"))), "m"), Sent::Landed);
        assert_eq!(sent_music(&list(&moto(r#""online":false,"controllable":false"#)), "m"), Sent::Gone);
        assert_eq!(sent_music(&[], "m"), Sent::Gone);
    }

    #[test]
    fn a_device_on_a_station_is_live() {
        let json = r#"{"devices":[{"device_id":"p","name":"Phone","online":true,"now_playing":{"track":{"id":"t","name":"Song"},"paused":false,"position_seconds":3,"fm":{"id":"st","name":"Flash FM","frequency":"97.9"}}},{"device_id":"q","name":"Other","online":true,"now_playing":{"track":{"id":"u","name":"Song"},"fm":null}}]}"#;
        let d = super::parse_devices(json).unwrap();
        let fm = d.iter().find(|d| d.id == "p").unwrap().now.as_ref().unwrap().fm.clone().unwrap();
        assert_eq!((fm.id.as_str(), fm.label().as_str()), ("st", "97.9 Flash FM"));
        assert!(d.iter().find(|d| d.id == "q").unwrap().now.as_ref().unwrap().fm.is_none());
    }

    #[test]
    fn a_tune_request_is_read() {
        let json = r#"{"devices":[{"device_id":"me","name":"Desk","online":true,"current":true,"tune":{"station_id":"st","request":"r1","at":1700000000.5}},{"device_id":"p","name":"Phone","online":true,"tune":null}]}"#;
        let d = super::parse_devices(json).unwrap();
        assert_eq!(d.iter().find(|d| d.id == "me").unwrap().tune, Some(("st".into(), "r1".into(), 1700000000.5)));
        assert!(d.iter().find(|d| d.id == "p").unwrap().tune.is_none());
    }
    use super::*;

    const LIST: &str = r#"{"exclusive_playback":true,"devices":[
        {"device_id":"me","name":"Desktop","client":"MĒDU","online":true,"controllable":true,"current":true,"volume":40,"muted":false,"now_playing":null,"resume":null},
        {"device_id":"p8","name":"Pixel 8","client":"MEDU Android","online":true,"controllable":true,"current":false,"volume":null,
         "now_playing":{"track":{"id":"t1","name":"Kesariya","artists":["Arijit Singh","Pritam"],"album":"Brahmastra","album_id":"al","image_id":"al","duration_seconds":268.5},"paused":true,"position_seconds":93.2,"queue_length":42},"resume":null},
        {"device_id":"lap","name":"Laptop","client":"MĒDU","online":false,"controllable":false,"current":false,
         "now_playing":null,"resume":{"track":{"id":"t2","name":"Tum Hi Ho","artists":[]},"position_seconds":12,"queue_length":3,"updated":1}},
        {"device_id":"web","name":"Firefox","client":"Jellyfin Web","online":true,"controllable":false,"current":false,"now_playing":null,"resume":null}]}"#;

    #[test]
    fn parses_the_device_list() {
        let d = parse_devices(LIST).unwrap();
        assert_eq!(d.len(), 4);
        assert!(d[0].current && d[0].selectable());
        assert_eq!(d[0].volume, Some(40));
        let n = d[1].now.as_ref().unwrap();
        assert_eq!((n.track.title.as_str(), n.track.artist.as_str(), n.paused), ("Kesariya", "Arijit Singh, Pritam", true));
        assert!((n.position - 93.2).abs() < 1e-9 && (n.track.duration - 268.5).abs() < 1e-9);
        assert_eq!(d[1].kind(), 1);
        assert_eq!((d[0].kind(), d[3].kind()), (0, 2));
        assert!(d[2].resume.is_none(), "another device's last music is not kept");
    }

    #[test]
    fn status_lines() {
        let d = parse_devices(LIST).unwrap();
        assert_eq!(status(&d[1]), "Paused");
        assert_eq!(status(&d[2]), "Offline");
        assert_eq!(status(&d[3]), "Can't be controlled");
        assert_eq!(status(&d[0]), "Ready");
    }

    #[test]
    fn position_moves_forward_only_while_playing() {
        let now = NowPlaying { track: Track { duration: 100.0, ..Default::default() }, paused: false, position: 10.0, fm: None };
        let v = RemoteView { now: Some(now.clone()), at: Some(Instant::now() - Duration::from_secs(5)), ..Default::default() };
        assert!((v.position() - 15.0).abs() < 0.2);
        let v = RemoteView { now: Some(NowPlaying { paused: true, ..now.clone() }), at: Some(Instant::now() - Duration::from_secs(5)), ..Default::default() };
        assert_eq!(v.position(), 10.0);
        // Never past the end of the track.
        let v = RemoteView { now: Some(now), at: Some(Instant::now() - Duration::from_secs(500)), ..Default::default() };
        assert_eq!(v.position(), 100.0);
    }

    fn dev(id: &str, playing: Option<bool>, last_seen: f64) -> Device {
        Device {
            id: id.into(),
            online: true,
            controllable: true,
            last_seen,
            now: playing.map(|p| NowPlaying { paused: !p, ..Default::default() }),
            ..Default::default()
        }
    }

    #[test]
    fn active_device_rules() {
        let now = 10_000.0;
        // Playing beats paused; the most recent of several playing wins.
        let d = vec![dev("a", Some(false), 9_990.0), dev("b", Some(true), 9_000.0), dev("c", Some(true), 9_500.0)];
        assert_eq!(derive_active(&d, now).as_deref(), Some("c"));
        // Only paused: the most recent within 30 minutes.
        let d = vec![dev("a", Some(false), 9_990.0), dev("b", Some(false), 9_000.0)];
        assert_eq!(derive_active(&d, now).as_deref(), Some("a"));
        let d = vec![dev("a", Some(false), now - 31.0 * 60.0), dev("b", None, now)];
        assert_eq!(derive_active(&d, now), None);
        // Offline devices are never active.
        let mut off = dev("a", Some(true), now);
        off.online = false;
        assert_eq!(derive_active(&[off], now), None);
    }

    #[test]
    fn following_the_active_device() {
        let mut d = vec![dev("me", None, 0.0), dev("phone", Some(true), 0.0), dev("tv", None, 0.0)];
        d[1].active = true;
        assert_eq!(follow_target(&d, "me", false, None).as_deref(), Some("phone"));
        // Playing here: stay here.
        assert_eq!(follow_target(&d, "me", true, Some("phone")), None);
        // This computer is the active one.
        d[1].active = false;
        d[0].active = true;
        assert_eq!(follow_target(&d, "me", false, Some("phone")), None);
        // Nobody active: keep a device the user picked, if it's still there.
        d[0].active = false;
        assert_eq!(follow_target(&d, "me", false, Some("tv")).as_deref(), Some("tv"));
        assert_eq!(follow_target(&d, "me", false, Some("gone")), None);
        // An active device that can't be controlled isn't followed.
        d[2].active = true;
        d[2].controllable = false;
        assert_eq!(follow_target(&d, "me", false, None), None);
    }

    #[test]
    fn server_active_field_wins_over_derivation() {
        let json = r#"{"active_device_id":"b","devices":[
            {"device_id":"a","online":true,"controllable":true,"active":false,"last_seen":5,"now_playing":{"track":{"id":"x"},"paused":false,"position_seconds":1}},
            {"device_id":"b","online":true,"controllable":true,"active":true,"last_seen":1,"now_playing":null}]}"#;
        let d = parse_devices(json).unwrap();
        assert!(!d[0].active && d[1].active);
        assert_eq!(devices_socket_url("https://x.example/"), "wss://x.example/backend/v1/devices/socket");
    }

    fn playing(id: &str, pos: f64, paused: bool) -> Option<NowPlaying> {
        Some(NowPlaying { track: Track { id: id.into(), duration: 300.0, ..Default::default() }, paused, position: pos, fm: None })
    }

    #[test]
    fn the_clock_never_steps_back_a_little() {
        let t0 = Instant::now();
        let old = RemoteView { now: playing("a", 50.0, false), at: Some(t0), ..Default::default() };
        let now = t0 + Duration::from_secs(5);
        // The report says 52 s, but we have counted to 55 s: keep 55.
        let m = merge_view(&old, RemoteView { now: playing("a", 52.0, false), at: Some(now), ..Default::default() }, now);
        assert!((m.position_at(now) - 55.0).abs() < 0.01);
        // A big difference is a real seek elsewhere: take it.
        let m = merge_view(&old, RemoteView { now: playing("a", 20.0, false), at: Some(now), ..Default::default() }, now);
        assert!((m.position_at(now) - 20.0).abs() < 0.01);
        // A new track always wins.
        let m = merge_view(&old, RemoteView { now: playing("b", 1.0, false), at: Some(now), ..Default::default() }, now);
        assert_eq!(m.now.unwrap().track.id, "b");
    }

    #[test]
    fn a_change_made_here_holds_until_the_device_agrees() {
        let t0 = Instant::now();
        let before = RemoteView { now: playing("a", 50.0, false), at: Some(t0), volume: Some(0), ..Default::default() };
        // Pause and turn the volume up to 100 here.
        let mut after = before.clone();
        after.now.as_mut().unwrap().paused = true;
        after.volume = Some(100);
        let mut p = Pending::default();
        p.note(&before, &after, t0);
        after.pending = p;
        // A stale report (still playing, volume 0) changes nothing on screen.
        let now = t0 + Duration::from_millis(800);
        let m = merge_view(&after, RemoteView { now: playing("a", 50.8, false), at: Some(now), volume: Some(0), ..Default::default() }, now);
        assert!(m.now.as_ref().unwrap().paused);
        assert_eq!(m.volume, Some(100));
        // The device confirms the volume but not yet the pause: only the pause stays held.
        let m2 = merge_view(&m, RemoteView { now: playing("a", 51.0, false), at: Some(now), volume: Some(100), ..Default::default() }, now);
        assert_eq!((m2.volume, m2.pending.volume), (Some(100), None));
        assert!(m2.now.as_ref().unwrap().paused);
        // Once the hold is over, the device's word stands.
        let later = t0 + Duration::from_secs(5);
        let m3 = merge_view(&m2, RemoteView { now: playing("a", 54.0, false), at: Some(later), volume: Some(30), ..Default::default() }, later);
        assert!(!m3.now.as_ref().unwrap().paused);
        assert_eq!(m3.volume, Some(30));
    }

    #[test]
    fn a_seek_or_skip_holds_against_stale_reports() {
        let t0 = Instant::now();
        let before = RemoteView { now: playing("a", 50.0, false), at: Some(t0), ..Default::default() };
        let mut after = before.clone();
        after.now.as_mut().unwrap().position = 120.0;
        let mut p = Pending::default();
        p.note(&before, &after, t0);
        after.pending = p;
        let now = t0 + Duration::from_secs(1);
        let m = merge_view(&after, RemoteView { now: playing("a", 51.0, false), at: Some(now), ..Default::default() }, now);
        assert!((m.position_at(now) - 121.0).abs() < 0.1, "stale position ignored");
        // Skipping to track b: a late report of track a doesn't bring a back.
        let mut skip = m.clone();
        skip.now = playing("b", 0.0, false);
        let mut p = skip.pending.clone();
        p.note(&m, &skip, now);
        skip.pending = p;
        let m = merge_view(&skip, RemoteView { now: playing("a", 52.0, false), at: Some(now), ..Default::default() }, now);
        assert_eq!(m.now.as_ref().unwrap().track.id, "b");
        let m = merge_view(&m, RemoteView { now: playing("b", 0.5, false), at: Some(now), ..Default::default() }, now);
        assert_eq!((m.now.as_ref().unwrap().track.id.as_str(), m.pending.track.clone()), ("b", None));
    }

    #[test]
    fn nothing_active_follows_or_adopts_the_last_playback() {
        let json = r#"{"active_device_id":null,
            "last_state":{"device_id":"desk","device_name":"Desk","track":{"id":"t9","name":"Runaway"},"position_seconds":42,"paused":true,"updated":5},
            "devices":[
              {"device_id":"me","online":true,"controllable":true,"current":true},
              {"device_id":"desk","online":true,"controllable":true,"now_playing":null}]}"#;
        let d = parse_devices(json).unwrap();
        // The device that played last is online: follow it, paused on its last song.
        assert_eq!(follow_target(&d, "me", false, None).as_deref(), Some("desk"));
        let v = RemoteView::of(&d[1]);
        assert!(v.stopped && v.now.as_ref().unwrap().paused);
        assert_eq!(v.now.as_ref().unwrap().track.title, "Runaway");
        assert!(resume_here(&d, "me").is_none());
        // It went offline: nothing to follow, so continue it here.
        let json = json.replace(r#""device_id":"desk","online":true"#, r#""device_id":"desk","online":false"#);
        let d = parse_devices(&json).unwrap();
        assert_eq!(follow_target(&d, "me", false, None), None);
        assert_eq!(resume_here(&d, "me").map(|d| d.id.as_str()), Some("desk"));
        // This computer played last: nothing to adopt.
        let json = json.replace(r#""last_state":{"device_id":"desk""#, r#""last_state":{"device_id":"me""#);
        let d = parse_devices(&json).unwrap();
        assert!(resume_here(&d, "me").is_none());
    }

    #[test]
    fn long_queues_are_windowed_for_the_server() {
        let ids: Vec<String> = (0..500).map(|i| i.to_string()).collect();
        let (w, s) = play_window(&ids, 300);
        assert_eq!((w.len(), s, w[s].as_str()), (200, 10, "300"));
        let (w, s) = play_window(&ids, 495);
        assert_eq!((w.len(), w[s].as_str()), (200, "495"));
        let (w, s) = play_window(&ids[..5], 9);
        assert_eq!((w.len(), s), (5, 4));
    }

    /// The device picked to play on, with what it played before (paused at 200 s).
    fn picked() -> Device {
        Device { id: "phone".into(), name: "Phone".into(), online: true, controllable: true, now: playing("old", 200.0, true), ..Default::default() }
    }

    fn report(d: &Device, now: Option<NowPlaying>) -> RemoteView {
        RemoteView::of(&Device { now, ..d.clone() })
    }

    #[test]
    fn a_device_the_music_moves_to_shows_that_music_at_once() {
        let d = picked();
        let t0 = Instant::now();
        let v = moving_view(&d, playing("mine", 40.0, false), t0 + MOVE_HOLD);
        let n = v.now.as_ref().unwrap();
        assert_eq!((n.track.id.as_str(), n.paused), ("mine", false));
        assert!(!v.stopped);
    }

    #[test]
    fn the_devices_old_music_never_comes_back_while_the_move_is_under_way() {
        // Jellyfin took 9 s to pass the queue on (2026-12-17 12:53): every report meanwhile
        // still says what the device played before.
        let d = picked();
        let t0 = Instant::now();
        let mut v = moving_view(&d, playing("mine", 40.0, false), t0 + MOVE_HOLD);
        for s in [0.4, 1.0, 3.0, 6.0, 9.0, 12.0, 20.0, 29.0] {
            let at = t0 + Duration::from_secs_f64(s);
            v = merge_view(&v, report(&d, playing("old", 200.0, true)), at);
            let n = v.now.as_ref().unwrap();
            assert_eq!((n.track.id.as_str(), n.paused), ("mine", false), "{s} s after the pick");
            // And the clock keeps going from where the music left off.
            assert!((v.position_at(at) - (40.0 + s)).abs() < 0.6, "{s} s: {}", v.position_at(at));
        }
        // Stopped on the very same song: that is still not it playing there.
        let same = RemoteView::of(&Device { now: None, last_state: Some(v.now.clone().unwrap()), ..d.clone() });
        v = merge_view(&v, same, t0 + Duration::from_secs(9));
        assert!(!v.stopped && !v.now.as_ref().unwrap().paused && v.pending.track.is_some());
        // The device stopped in between (no now_playing, its last state from before): still ours.
        let stopped = RemoteView::of(&Device { now: None, last_state: playing("old", 200.0, true), ..d.clone() });
        v = merge_view(&v, stopped, t0 + Duration::from_secs(10));
        assert_eq!(v.now.as_ref().unwrap().track.id, "mine");
    }

    #[test]
    fn once_the_device_plays_the_music_its_reports_count_again() {
        let d = picked();
        let t0 = Instant::now();
        let mut v = moving_view(&d, playing("mine", 40.0, false), t0 + MOVE_HOLD);
        let at = t0 + Duration::from_secs(2);
        v = merge_view(&v, report(&d, playing("mine", 41.5, false)), at);
        assert!(v.pending.track.is_none());
        assert!((v.position_at(at) - 42.0).abs() < 0.6);
        // From then on a skip on the device itself shows at once.
        let at = t0 + Duration::from_secs(4);
        v = merge_view(&v, report(&d, playing("next", 0.5, false)), at);
        assert_eq!(v.now.as_ref().unwrap().track.id, "next");
    }

    #[test]
    fn a_device_still_loading_the_music_shows_it_playing() {
        // Its first report can say paused while it fetches the song.
        let d = picked();
        let t0 = Instant::now();
        let mut v = moving_view(&d, playing("mine", 40.0, false), t0 + MOVE_HOLD);
        v = merge_view(&v, report(&d, playing("mine", 40.0, true)), t0 + Duration::from_secs(1));
        let n = v.now.as_ref().unwrap();
        assert_eq!((n.track.id.as_str(), n.paused), ("mine", false));
        // Paused for real, long after: shown paused.
        let late = t0 + MOVE_HOLD + Duration::from_secs(1);
        v = merge_view(&v, report(&d, playing("mine", 45.0, true)), late);
        assert!(v.now.as_ref().unwrap().paused);
    }

    #[test]
    fn a_move_that_never_arrives_lets_the_device_show_itself_again() {
        let d = picked();
        let t0 = Instant::now();
        let mut v = moving_view(&d, playing("mine", 40.0, false), t0 + MOVE_HOLD);
        v = merge_view(&v, report(&d, playing("old", 200.0, true)), t0 + MOVE_HOLD + Duration::from_secs(1));
        assert_eq!(v.now.as_ref().unwrap().track.id, "old");
    }

    #[test]
    fn with_nothing_to_move_the_device_shows_its_own_state() {
        let v = moving_view(&picked(), None, Instant::now() + MOVE_HOLD);
        assert_eq!(v.now.as_ref().unwrap().track.id, "old");
        assert!(v.pending.track.is_none());
    }

    #[test]
    fn the_hold_outlasts_a_slow_move() {
        // The slowest moves seen took about 9 s at the server; the request may take 40 s.
        assert!(MOVE_HOLD >= Duration::from_secs(20));
        assert!(AFTER_MOVE >= Duration::from_secs(5));
    }
}


impl App {
    /// Music is being put on here (a song, a mix, a station). If this computer was picked a
    /// moment ago and the music is still on its way, that pick is what counts: it plays here,
    /// not on the device the music is leaving, and the moved music gives way when it comes
    /// (2026-12-17 18:20:01 a song played 0.3 s after picking this computer went to the moto).
    pub fn claim_here(self: &Rc<Self>) {
        let moving = self.party_moving.borrow().as_deref() == Some("");
        if !moving && !(self.party_coming_here.get() && self.target.borrow().is_some()) {
            return;
        }
        self.party_coming_here.set(false);
        self.party_arrive_paused.set(None);
        if moving {
            *self.party_moving.borrow_mut() = None;
        }
        self.party_picks.set(self.party_picks.get() + 1);
        self.party_hold.set(Some(Instant::now() + Duration::from_secs(5)));
        let station = self.remote_view.borrow().now.as_ref().is_some_and(|n| n.fm.is_some());
        if !station && !self.party_move_landed.get() {
            self.party_skip_move.set(Some(Instant::now() + Duration::from_secs(8)));
        }
        self.set_target(None);
    }
}

pub fn unix_now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}
