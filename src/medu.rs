//! MĒDU Server extensions.
//!
//! MĒDU Server is a Jellyfin-compatible gateway: sign-in, browsing and streaming
//! pass through it unchanged, and it adds recommendation endpoints under
//! `/backend/v1`. Everything here is best-effort; callers fall back to plain
//! Jellyfin behaviour when a call fails or the server is not a MĒDU Server.

use crate::config::{norm_library, PlaylistActivity};
use crate::jellyfin::{Client, Item, Track};
use anyhow::Result;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// A list of tracks picked by the server, and why.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picks {
    pub tracks: Vec<Track>,
    /// Where the picks came from: "audiomuse", "local_acoustic", "jellyfin", …
    pub source: String,
    /// "similar_audio", "genre_fallback", "personal_mix", …
    pub reason: String,
    /// Radio only: the session has nothing more to offer.
    pub exhausted: bool,
}

impl Picks {
    /// True when the tracks were matched by how they sound, not by genre tags.
    pub fn by_sound(&self) -> bool {
        self.reason == "similar_audio" || self.reason == "text_audio_similarity"
    }
}

#[derive(Deserialize)]
struct PicksBody {
    #[serde(default)]
    items: Vec<Item>,
    #[serde(default)]
    source: String,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    exhausted: bool,
}

impl From<PicksBody> for Picks {
    fn from(b: PicksBody) -> Self {
        Picks {
            tracks: b.items.iter().filter(|i| i.kind.is_empty() || i.kind == "Audio").map(Track::from).collect(),
            source: b.source,
            reason: b.reason,
            exhausted: b.exhausted,
        }
    }
}

/// A song on an FM station's clock: it plays from `start` (ms of server time) for `seconds`.
#[derive(Clone, Debug, PartialEq)]
pub struct OnAir {
    pub track: Track,
    pub start: i64,
    pub seconds: f64,
    /// It comes in over the end of the item before it, which plays on this many seconds past
    /// its slot, and how the two meet (the server decides).
    pub fade: Option<(f64, crate::audio::crossfade::Shape)>,
}

/// A MĒDU FM station: always on air, the same song at the same moment for every listener.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FmStation {
    pub id: String,
    pub name: String,
    /// What the dial shows, such as "98.3" ("" = none).
    pub frequency: String,
    pub description: String,
    /// What's playing now, then what follows, in order.
    pub on_air: Vec<OnAir>,
    /// The server's clock when it answered (ms).
    pub server_time: i64,
    /// Audio the studio plays over what is on air, not yet finished.
    pub over: Vec<Over>,
}

/// Something the studio plays over the station (an announcement, an ad, a jingle) without
/// changing what is on air: from `start` (ms of server time) for `seconds`, with the station
/// turned down to `duck` times its level meanwhile.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Over {
    /// Its audio is fetched as any item's is, by this id.
    pub id: String,
    pub start: i64,
    pub seconds: f64,
    #[serde(default = "full")]
    pub duck: f32,
    #[serde(default)]
    pub name: String,
}

fn full() -> f32 {
    1.0
}

#[derive(Deserialize)]
struct OnAirBody {
    item: Item,
    start: i64,
    seconds: f64,
    #[serde(default)]
    fade: Option<f64>,
    #[serde(default)]
    cut_in: Option<bool>,
    #[serde(default)]
    under: Option<f64>,
}

impl OnAirBody {
    /// The crossfade into this item, if the server gave it one. Should it say both, the
    /// cut-in counts.
    fn fade(&self) -> Option<(f64, crate::audio::crossfade::Shape)> {
        use crate::audio::crossfade::Shape;
        let secs = self.fade.filter(|f| f.is_finite() && *f > 0.0)?;
        let shape = if self.cut_in == Some(true) {
            Shape::CutIn
        } else if let Some(u) = self.under.filter(|u| u.is_finite()) {
            Shape::Under(u.clamp(0.0, 1.0) as f32)
        } else {
            Shape::Equal
        };
        Some((secs, shape))
    }
}

#[derive(Deserialize)]
struct FmBody {
    id: String,
    name: String,
    #[serde(default)]
    frequency: String,
    #[serde(default)]
    description: String,
    now: OnAirBody,
    #[serde(default)]
    next: Vec<OnAirBody>,
    server_time: i64,
    /// Each read on its own: one the app can't make sense of is passed over, not the station.
    #[serde(default)]
    over: Option<Vec<serde_json::Value>>,
}

impl From<FmBody> for FmStation {
    fn from(b: FmBody) -> Self {
        let on_air = std::iter::once(b.now)
            .chain(b.next)
            .map(|o| OnAir { track: Track::from(&o.item), start: o.start, seconds: o.seconds, fade: o.fade() })
            .collect();
        let over = b
            .over
            .unwrap_or_default()
            .into_iter()
            .filter_map(|v| serde_json::from_value::<Over>(v).ok())
            .filter(|o| !o.id.is_empty() && o.seconds.is_finite() && o.seconds > 0.0)
            .map(|o| Over { duck: if o.duck.is_finite() { o.duck.clamp(0.0, 1.0) } else { 1.0 }, ..o })
            .collect();
        FmStation { id: b.id, name: b.name, frequency: b.frequency, description: b.description, on_air, server_time: b.server_time, over }
    }
}

/// Something the listener is into, as the server words it (`GET /taste`).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct TastePill {
    pub label: String,
    /// "vibe" (search `query`, shaped by `steering`) or "artist" (`artist_id`).
    pub kind: String,
    pub query: String,
    pub artist_id: String,
    pub strength: f64,
    /// Vibe steering to send back with the query; older servers sent `terms`.
    pub steering: serde_json::Value,
    pub terms: Vec<String>,
}

impl TastePill {
    /// The words a pill is made of, for its tags.
    pub fn words(&self) -> Vec<String> {
        let mut words: Vec<String> = self.steering.as_array().map(|a| a.iter().filter_map(|t| t["term"].as_str().map(str::to_string)).collect()).unwrap_or_default();
        if words.is_empty() {
            words = self.terms.clone();
        }
        words
    }
}

#[derive(Deserialize)]
struct TasteBody {
    #[serde(default)]
    pills: Vec<TastePill>,
}

fn parse_picks(json: &str) -> Result<Picks> {
    Ok(serde_json::from_str::<PicksBody>(json)?.into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rating {
    Like,
    Dislike,
    Neutral,
}

impl Rating {
    fn as_str(self) -> &'static str {
        match self {
            Rating::Like => "like",
            Rating::Dislike => "dislike",
            Rating::Neutral => "neutral",
        }
    }
}

/// When each playlist was last played or changed, keyed by playlist id (times in ms).
pub type ActivityMap = HashMap<String, PlaylistActivity>;

#[derive(Deserialize)]
struct ActivityBody {
    #[serde(default)]
    activity: ActivityMap,
}

/// Merge the server's playlist activity into this device's, keeping the newest time of
/// each kind. Returns the local entries the server is missing or has older times for,
/// to upload (this is also how activity from before the server was connected, or from
/// while it was unreachable, gets there). The local etag is kept: it is this device's
/// last look at the playlist and is only used to notice changes.
pub fn merge_playlist_activity(local: &mut ActivityMap, remote: &ActivityMap) -> ActivityMap {
    let upload: ActivityMap = local
        .iter()
        .filter(|(_, l)| l.last_played > 0 || l.last_updated > 0)
        .filter(|(id, l)| match remote.get(*id) {
            Some(r) => l.last_played > r.last_played || l.last_updated > r.last_updated,
            None => true,
        })
        .map(|(id, l)| (id.clone(), l.clone()))
        .collect();
    for (id, r) in remote {
        let entry = local.entry(id.clone()).or_default();
        entry.last_played = entry.last_played.max(r.last_played);
        entry.last_updated = entry.last_updated.max(r.last_updated);
        if entry.etag.is_empty() {
            entry.etag = r.etag.clone();
        }
    }
    upload
}

#[derive(Deserialize)]
struct LibrariesBody {
    #[serde(default)]
    libraries: HashMap<String, String>,
}

/// The playlists shown with library `selected`: those the server placed in it, and those it
/// hasn't placed yet (just made).
pub fn playlists_in_library(playlists: Vec<Item>, map: &HashMap<String, String>, selected: &str) -> Vec<Item> {
    let map: HashMap<String, String> = map.iter().map(|(p, l)| (norm_library(p), norm_library(l))).collect();
    let selected = norm_library(selected);
    playlists.into_iter().filter(|p| map.get(&norm_library(&p.id)).is_none_or(|l| *l == selected)).collect()
}

/// A radio as the server takes it. `library_id` only when known: an older radio is placed by
/// the server.
fn radio_body(r: &crate::config::SavedStation) -> serde_json::Value {
    let steering = if r.steering.is_array() { r.steering.clone() } else { serde_json::json!([]) };
    let mut v = serde_json::json!({
        "key": r.key, "title": r.title, "kind": r.kind, "query": r.query,
        "tags": r.tags.iter().take(10).collect::<Vec<_>>(), "steering": steering,
        "mine": r.mine, "image_id": r.image_id,
        "last_played": r.last_played, "removed": r.removed,
    });
    if let Some(library) = &r.library_id {
        v["library_id"] = library.clone().into();
    }
    v
}

/// Queries that read like a description of a sound rather than a name.
pub fn looks_like_vibe(query: &str) -> bool {
    query.split_whitespace().count() >= 3
}

/// What an answer to the MĒDU Server probe says: Some(whether it is one), or None when it says
/// nothing yet (a proxy in front of a server that is down, or one still starting).
fn probe_answer(status: u16, body: Option<&str>) -> Option<bool> {
    if status >= 500 || status == 408 || status == 429 {
        return None;
    }
    let Some(v) = body.and_then(|b| serde_json::from_str::<serde_json::Value>(b).ok()) else { return Some(false) };
    match v["status"].as_str() {
        Some("ready") => Some(true),
        Some(_) => None,
        None => Some(false),
    }
}

impl Client {
    /// Whether the server answered the MĒDU Server probe.
    pub fn medu(&self) -> bool {
        self.medu.load(Ordering::Relaxed)
    }

    /// Ask whether this server is a MĒDU Server, and remember the answer. None when it gave no
    /// answer to go by (unreachable, slow, restarting): to be asked again, never taken as "no".
    pub async fn medu_probe(&self) -> Option<bool> {
        let r = self.http().get(self.backend_url("/ready")).timeout(Duration::from_secs(8)).send().await.ok()?;
        let status = r.status().as_u16();
        let body = if r.status().is_success() { Some(r.text().await.ok()?) } else { None };
        let found = probe_answer(status, body.as_deref())?;
        self.medu.store(found, Ordering::Relaxed);
        Some(found)
    }

    fn backend_url(&self, path: &str) -> String {
        format!("{}/backend/v1{}", self.session.server, path)
    }

    fn library_param(&self) -> Vec<(&'static str, String)> {
        self.library.iter().map(|id| ("library_id", id.clone())).collect()
    }

    async fn backend(&self, method: reqwest::Method, path: &str, query: &[(&'static str, String)], body: Option<serde_json::Value>) -> Result<String> {
        let mut rb = self
            .http()
            .request(method, self.backend_url(path))
            .header("Authorization", self.auth())
            .timeout(Duration::from_secs(30))
            .query(query);
        if let Some(b) = body {
            rb = rb.json(&b);
        }
        Ok(rb.send().await?.error_for_status()?.text().await?)
    }

    /// Tracks that sound like `id` (a track, album or artist), without the seed itself.
    pub async fn similar(&self, id: &str, limit: usize) -> Result<Picks> {
        let mut q = self.library_param();
        q.push(("limit", limit.to_string()));
        parse_picks(&self.backend(reqwest::Method::GET, &format!("/tracks/{id}/similar"), &q, None).await?)
    }

    /// Tracks matching a description such as "calm instrumental piano".
    pub async fn vibe(&self, query: &str, limit: usize) -> Result<Picks> {
        self.vibe_steered(query, &serde_json::Value::Null, limit).await
    }

    /// A vibe search shaped by steering terms (`[{term, direction, weight}]`).
    pub async fn vibe_steered(&self, query: &str, steering: &serde_json::Value, limit: usize) -> Result<Picks> {
        let mut body = serde_json::json!({ "query": query, "limit": limit, "library_id": self.library });
        if steering.as_array().is_some_and(|a| !a.is_empty()) {
            body["steering"] = steering.clone();
        }
        parse_picks(&self.backend(reqwest::Method::POST, "/search/vibe", &[], Some(body)).await?)
    }

    /// Every word vibe search knows well (genres, instruments, moods…), from the server.
    pub async fn vibe_terms(&self) -> Result<Vec<String>> {
        let text = self.backend(reqwest::Method::GET, "/search/vibe/options", &[], None).await?;
        let v: serde_json::Value = serde_json::from_str(&text)?;
        Ok(v["concepts"]["categories"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|c| c["terms"].as_array().into_iter().flatten())
            .filter_map(|t| t.as_str().map(str::to_string))
            .collect())
    }

    /// Send this device's radios (played or removed); returns them merged across devices.
    pub async fn record_radios(&self, radios: &[crate::config::SavedStation]) -> Result<Vec<crate::config::SavedStation>> {
        let radios: Vec<serde_json::Value> = radios.iter().map(radio_body).collect();
        // Without `library_id` the server answers with every library's radios: all of them are
        // kept here, and the pages show the selected library's.
        let text = self.backend(reqwest::Method::POST, "/radios", &[], Some(serde_json::json!({ "radios": radios }))).await?;
        #[derive(Deserialize)]
        struct Body {
            radios: Vec<crate::config::SavedStation>,
        }
        Ok(serde_json::from_str::<Body>(&text)?.radios)
    }

    /// What this listener is into, as pills that each open a radio.
    pub async fn taste(&self) -> Result<Vec<TastePill>> {
        let text = self.backend(reqwest::Method::GET, "/taste", &self.library_param(), None).await?;
        Ok(serde_json::from_str::<TasteBody>(&text)?.pills)
    }

    /// Personal picks for the Home page.
    pub async fn for_you(&self, limit: usize) -> Result<Picks> {
        let mut q = self.library_param();
        q.push(("limit", limit.to_string()));
        parse_picks(&self.backend(reqwest::Method::GET, "/recommendations/home", &q, None).await?)
    }

    /// Start an endless radio seeded by `seed`; returns the session id.
    pub async fn radio_start(&self, seed: &str) -> Result<String> {
        let body = serde_json::json!({ "seed_id": seed, "library_id": self.library });
        let text = self.backend(reqwest::Method::POST, "/radio/sessions", &[], Some(body)).await?;
        let v: serde_json::Value = serde_json::from_str(&text)?;
        v["session_id"].as_str().map(str::to_string).ok_or_else(|| anyhow::anyhow!("Server did not start a radio session"))
    }

    /// The next batch of a radio session.
    pub async fn radio_next(&self, session: &str, limit: usize) -> Result<Picks> {
        let q = [("limit", limit.to_string())];
        parse_picks(&self.backend(reqwest::Method::POST, &format!("/radio/sessions/{session}/next"), &q, None).await?)
    }

    /// MĒDU FM: the stations this listener can hear, each with what's on air now.
    pub async fn fm_stations(&self) -> Result<Vec<FmStation>> {
        let text = self.backend(reqwest::Method::GET, "/fm", &[], None).await?;
        #[derive(Deserialize)]
        struct Body {
            stations: Vec<FmBody>,
        }
        Ok(serde_json::from_str::<Body>(&text)?.stations.into_iter().map(FmStation::from).collect())
    }

    /// One station on air, with the next few songs and their start times.
    pub async fn fm_station(&self, id: &str) -> Result<FmStation> {
        let text = self.backend(reqwest::Method::GET, &format!("/fm/{id}"), &[], None).await?;
        Ok(serde_json::from_str::<FmBody>(&text)?.into())
    }

    /// Samples of the server's clock for MĒDU FM, taken one after another within `budget`:
    /// for each, this device's clock when it asked, the server's time, and this device's
    /// clock when the answer came (all ms). Empty when the server has no clock to ask (an
    /// older server) or doesn't answer in time.
    pub async fn clock_samples(&self, count: usize, budget: Duration) -> Vec<(i64, i64, i64)> {
        fn local_ms() -> i64 {
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
        }
        #[derive(Deserialize)]
        struct Body {
            time: i64,
        }
        let until = tokio::time::Instant::now() + budget;
        let mut samples = Vec::with_capacity(count);
        for _ in 0..count {
            let left = until.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                break;
            }
            let asked = local_ms();
            let answer = tokio::time::timeout(left, async {
                let r = self.http().get(self.backend_url("/time")).timeout(left).send().await.ok()?;
                if !r.status().is_success() {
                    return None;
                }
                r.json::<Body>().await.ok()
            })
            .await;
            let answered = local_ms();
            match answer {
                Ok(Some(b)) => samples.push((asked, b.time, answered)),
                // Not there (404 from an older server), or out of time: no point asking again.
                _ => break,
            }
        }
        samples
    }

    /// The library each of this user's playlists belongs to (playlist id → library id, "" =
    /// All Libraries), as the server placed them.
    pub async fn playlist_libraries(&self) -> Result<HashMap<String, String>> {
        let text = self.backend(reqwest::Method::GET, "/playlists/libraries", &[], None).await?;
        Ok(serde_json::from_str::<LibrariesBody>(&text)?.libraries)
    }

    /// Of `playlists`, the ones to show with the selected library. Plain Jellyfin, or All
    /// Libraries: all of them. If the server can't say, all of them too.
    pub async fn scope_playlists(&self, playlists: Vec<Item>) -> Vec<Item> {
        let Some(selected) = self.library.as_deref().filter(|_| self.medu()) else { return playlists };
        match self.playlist_libraries().await {
            Ok(map) => playlists_in_library(playlists, &map, selected),
            Err(e) => {
                eprintln!("MĒDU Server: playlist libraries failed: {e:#}");
                playlists
            }
        }
    }

    /// The library each track is in (track id → library id), for tagging downloads.
    pub async fn track_libraries(&self, ids: &[String]) -> Result<HashMap<String, String>> {
        let mut out = HashMap::new();
        // The server takes up to 1000 per request.
        for chunk in ids.chunks(1000) {
            let body = serde_json::json!({ "ids": chunk });
            let text = self.backend(reqwest::Method::POST, "/tracks/libraries", &[], Some(body)).await?;
            out.extend(serde_json::from_str::<LibrariesBody>(&text)?.libraries);
        }
        Ok(out)
    }

    /// A playlist was just made through Jellyfin: it belongs to the selected library.
    pub async fn claim_playlist_library(&self, playlist_id: &str) -> Result<()> {
        let library = self.library.clone().unwrap_or_default();
        let body = serde_json::json!({ "activity": { playlist_id: { "library_id": library } } });
        self.backend(reqwest::Method::POST, "/playlists/activity", &[], Some(body)).await?;
        Ok(())
    }

    /// This user's playlist activity from all their devices.
    pub async fn playlist_activity(&self) -> Result<ActivityMap> {
        let text = self.backend(reqwest::Method::GET, "/playlists/activity", &[], None).await?;
        Ok(serde_json::from_str::<ActivityBody>(&text)?.activity)
    }

    /// Send playlist activity (newest wins on the server); returns the merged activity.
    pub async fn record_playlist_activity(&self, entries: &ActivityMap) -> Result<ActivityMap> {
        let mut merged = ActivityMap::new();
        // The server takes up to 500 per request.
        let entries: Vec<_> = entries.iter().collect();
        for chunk in entries.chunks(500) {
            let batch: ActivityMap = chunk.iter().map(|(id, a)| ((*id).clone(), (*a).clone())).collect();
            let body = serde_json::json!({ "activity": batch });
            let text = self.backend(reqwest::Method::POST, "/playlists/activity", &[], Some(body)).await?;
            merged = serde_json::from_str::<ActivityBody>(&text)?.activity;
        }
        Ok(merged)
    }

    pub async fn feedback(&self, id: &str, rating: Rating) -> Result<()> {
        let body = serde_json::json!({ "item_id": id, "rating": rating.as_str() });
        self.backend(reqwest::Method::POST, "/feedback", &[], Some(body)).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_similar_response() {
        let json = r#"{"request_id":"r","source":"local_acoustic","reason":"similar_audio","count":2,"items":[
            {"Name":"Sweet Nothing","Id":"a1","Type":"Audio","Artists":["Calvin Harris"],
             "ArtistItems":[{"Name":"Calvin Harris","Id":"ar1"}],"Album":"18 Months","AlbumId":"al1",
             "RunTimeTicks":2120000000,"UserData":{"IsFavorite":true,"PlayCount":3},
             "ImageTags":{"Primary":"t"},"ProviderIds":{},"Genres":["Pop"]},
            {"Name":"An album","Id":"x","Type":"MusicAlbum"}]}"#;
        let p = parse_picks(json).unwrap();
        assert_eq!(p.source, "local_acoustic");
        assert!(p.by_sound());
        assert!(!p.exhausted);
        assert_eq!(p.tracks.len(), 1, "non-audio items are dropped");
        let t = &p.tracks[0];
        assert_eq!((t.id.as_str(), t.title.as_str(), t.artist.as_str()), ("a1", "Sweet Nothing", "Calvin Harris"));
        assert_eq!(t.artist_id, "ar1");
        assert!(t.favorite);
        assert!((t.duration - 212.0).abs() < 1e-9);
        assert_eq!(t.image_id, "a1");
    }

    #[test]
    fn parses_what_the_studio_plays_over_a_station() {
        let station = |over: &str| {
            let json = format!(r#"{{"id":"s","name":"Midnight","now":{{"item":{{"Name":"Song","Id":"a1","Type":"Audio"}},"start":1000,"seconds":200.0}},"server_time":5000{over}}}"#);
            FmStation::from(serde_json::from_str::<FmBody>(&json).unwrap())
        };
        // An older server says nothing of it, or nothing is on.
        assert!(station("").over.is_empty());
        assert!(station(r#","over":[]"#).over.is_empty());
        assert!(station(r#","over":null"#).over.is_empty());
        let s = station(
            r#","over":[{"id":"0123456789abcdef0123456789abcdef","start":6000,"seconds":12.5,"duck":0.25,"name":"Station ident"},
                {"id":"x","start":"soon"},
                {"id":"loud","start":7000,"seconds":3.0,"duck":7.0}]"#,
        );
        // One the app can't read is passed over, not the station; the duck is kept within 0 to 1.
        assert_eq!(s.over.len(), 2);
        assert_eq!(s.over[0], Over { id: "0123456789abcdef0123456789abcdef".into(), start: 6000, seconds: 12.5, duck: 0.25, name: "Station ident".into() });
        assert_eq!((s.over[1].duck, s.over[1].name.as_str()), (1.0, ""));
        assert_eq!(s.on_air.len(), 1);
    }

    #[test]
    fn parses_how_a_stations_items_meet() {
        use crate::audio::crossfade::Shape;
        let json = r#"{"id":"s","name":"Midnight","server_time":0,
            "now":{"item":{"Name":"A","Id":"a","Type":"Audio"},"start":0,"seconds":200.0},
            "next":[
                {"item":{"Name":"B","Id":"b","Type":"Audio"},"start":200000,"seconds":180.0,"fade":6.5},
                {"item":{"Name":"Ad","Id":"c","Type":"Audio"},"start":380000,"seconds":30.0,"fade":2.0,"cut_in":true},
                {"item":{"Name":"C","Id":"d","Type":"Audio"},"start":410000,"seconds":200.0,"fade":4.0,"under":0.35},
                {"item":{"Name":"D","Id":"e","Type":"Audio"},"start":610000,"seconds":200.0,"fade":0},
                {"item":{"Name":"E","Id":"f","Type":"Audio"},"start":810000,"seconds":200.0,"fade":3.0,"under":4.0},
                {"item":{"Name":"F","Id":"g","Type":"Audio"},"start":1010000,"seconds":200.0,"fade":null,"cut_in":true}
            ]}"#;
        let s = FmStation::from(serde_json::from_str::<FmBody>(json).unwrap());
        let fades: Vec<_> = s.on_air.iter().map(|o| o.fade).collect();
        assert_eq!(
            fades,
            [None, Some((6.5, Shape::Equal)), Some((2.0, Shape::CutIn)), Some((4.0, Shape::Under(0.35))), None, Some((3.0, Shape::Under(1.0))), None]
        );
    }

    #[test]
    fn parses_radio_batch_and_exhaustion() {
        let p = parse_picks(r#"{"session_id":"s","source":"jellyfin","reason":"genre_fallback","items":[],"count":0,"exhausted":true}"#).unwrap();
        assert!(p.exhausted);
        assert!(p.tracks.is_empty());
        assert!(!p.by_sound());
    }

    fn activity(played: u64, updated: u64, etag: &str) -> PlaylistActivity {
        PlaylistActivity { last_played: played, last_updated: updated, etag: etag.into() }
    }

    #[test]
    fn playlist_activity_merge_keeps_newest_and_uploads_what_server_lacks() {
        let mut local = ActivityMap::new();
        local.insert("newer-here".into(), activity(500, 0, "a"));
        local.insert("older-here".into(), activity(100, 50, "b"));
        local.insert("only-here".into(), activity(0, 70, "c"));
        local.insert("etag-only".into(), activity(0, 0, "d"));
        local.insert("same".into(), activity(10, 10, "e"));
        let mut remote = ActivityMap::new();
        remote.insert("newer-here".into(), activity(400, 30, "x"));
        remote.insert("older-here".into(), activity(300, 60, "y"));
        remote.insert("only-there".into(), activity(900, 0, "z"));
        remote.insert("same".into(), activity(10, 10, "e"));

        let upload = merge_playlist_activity(&mut local, &remote);
        let mut ids: Vec<_> = upload.keys().map(String::as_str).collect();
        ids.sort();
        assert_eq!(ids, ["newer-here", "only-here"]);
        assert_eq!(upload["newer-here"], activity(500, 0, "a"), "uploads the local values; the server merges");

        assert_eq!(local["newer-here"], activity(500, 30, "a"));
        assert_eq!(local["older-here"], activity(300, 60, "b"), "an older device never wins");
        assert_eq!(local["only-there"], activity(900, 0, "z"));
        assert_eq!(local["only-here"], activity(0, 70, "c"));
        assert_eq!(local["etag-only"], activity(0, 0, "d"));

        // Once the server has the merged values, there is nothing more to send.
        let merged_remote = local.clone();
        assert!(merge_playlist_activity(&mut local, &merged_remote).is_empty());
    }

    #[test]
    fn first_connect_uploads_existing_history_and_parses_server_shape() {
        let mut local = ActivityMap::new();
        local.insert("p1".into(), activity(5, 0, ""));
        let remote = serde_json::from_str::<ActivityBody>(r#"{"activity":{}}"#).unwrap().activity;
        assert_eq!(merge_playlist_activity(&mut local, &remote).len(), 1);
        let body = serde_json::from_str::<ActivityBody>(
            r#"{"activity":{"p2":{"last_played":7,"last_updated":3,"etag":"t"}}}"#).unwrap();
        assert_eq!(body.activity["p2"], activity(7, 3, "t"));
    }

    #[test]
    fn playlists_show_in_their_library_or_until_placed() {
        let items: Vec<Item> = serde_json::from_str(r#"[{"Id":"p1"},{"Id":"p2"},{"Id":"p3"},{"Id":"p4"}]"#).unwrap();
        let map: HashMap<String, String> = serde_json::from_str::<LibrariesBody>(
            r#"{"libraries":{"P1":"LIB-A","p2":"libb","p3":""}}"#).unwrap().libraries;
        let ids = |v: Vec<Item>| v.into_iter().map(|i| i.id).collect::<Vec<_>>();
        assert_eq!(ids(playlists_in_library(items.clone(), &map, "liba")), ["p1", "p4"]);
        assert_eq!(ids(playlists_in_library(items.clone(), &map, "LIBB")), ["p2", "p4"]);
        assert_eq!(ids(playlists_in_library(items, &map, "libc")), ["p4"]);
    }

    #[test]
    fn radios_carry_their_library_only_when_known() {
        let mut r = crate::config::SavedStation { key: "vibe:jazz".into(), ..Default::default() };
        assert!(radio_body(&r).get("library_id").is_none());
        r.library_id = Some(String::new());
        assert_eq!(radio_body(&r)["library_id"], "");
        r.library_id = Some("liba".into());
        assert_eq!(radio_body(&r)["library_id"], "liba");
        // And back: the server's value is kept, a missing or null one is "not known".
        let back: Vec<crate::config::SavedStation> = serde_json::from_str(
            r#"[{"key":"a","library_id":"liba"},{"key":"b","library_id":null},{"key":"c"}]"#).unwrap();
        assert_eq!(back.iter().map(|s| s.library_id.as_deref()).collect::<Vec<_>>(), [Some("liba"), None, None]);
    }

    #[test]
    fn vibe_needs_a_description() {
        assert!(!looks_like_vibe("daft punk"));
        assert!(looks_like_vibe("calm instrumental piano"));
        assert!(looks_like_vibe("  rainy   night  jazz "));
    }
}

#[cfg(test)]
mod probe_tests {
    use super::probe_answer;

    #[test]
    fn a_server_that_is_down_or_starting_is_asked_again() {
        assert_eq!(probe_answer(502, None), None);
        assert_eq!(probe_answer(503, None), None);
        assert_eq!(probe_answer(200, Some(r#"{"status":"starting"}"#)), None);
        assert_eq!(probe_answer(200, Some(r#"{"status":"ready"}"#)), Some(true));
        // A plain Jellyfin server: no such page, or its web page instead.
        assert_eq!(probe_answer(404, None), Some(false));
        assert_eq!(probe_answer(200, Some("<html></html>")), Some(false));
    }
}
