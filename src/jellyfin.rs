//! Minimal Jellyfin API client covering what a music player needs.

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashMap;

pub const CLIENT_NAME: &str = "MĒDU";
pub const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");

fn nd<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Session {
    pub server: String,
    pub server_name: String,
    pub user_id: String,
    pub user_name: String,
    pub token: String,
    pub device_id: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct NameId {
    #[serde(deserialize_with = "nd")]
    pub name: String,
    #[serde(deserialize_with = "nd")]
    pub id: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct UserData {
    #[serde(deserialize_with = "nd")]
    pub is_favorite: bool,
    #[serde(deserialize_with = "nd")]
    pub play_count: i64,
    pub last_played_date: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Item {
    #[serde(deserialize_with = "nd")]
    pub id: String,
    #[serde(deserialize_with = "nd")]
    pub name: String,
    #[serde(rename = "Type", deserialize_with = "nd")]
    pub kind: String,
    #[serde(deserialize_with = "nd")]
    pub album: String,
    #[serde(deserialize_with = "nd")]
    pub album_id: String,
    #[serde(deserialize_with = "nd")]
    pub album_artist: String,
    #[serde(deserialize_with = "nd")]
    pub artists: Vec<String>,
    #[serde(deserialize_with = "nd")]
    pub artist_items: Vec<NameId>,
    #[serde(deserialize_with = "nd")]
    pub album_artists: Vec<NameId>,
    pub run_time_ticks: Option<i64>,
    pub index_number: Option<i32>,
    pub parent_index_number: Option<i32>,
    pub production_year: Option<i32>,
    #[serde(deserialize_with = "nd")]
    pub image_tags: HashMap<String, String>,
    pub album_primary_image_tag: Option<String>,
    pub user_data: Option<UserData>,
    pub normalization_gain: Option<f32>,
    pub playlist_item_id: Option<String>,
    pub child_count: Option<i32>,
    pub song_count: Option<i32>,
    pub overview: Option<String>,
    #[serde(deserialize_with = "nd")]
    pub genres: Vec<String>,
    pub container: Option<String>,
    pub date_created: Option<String>,
    pub date_last_media_added: Option<String>,
    pub etag: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ItemsResult {
    #[serde(deserialize_with = "nd")]
    pub items: Vec<Item>,
    #[serde(deserialize_with = "nd")]
    pub total_record_count: i64,
}

/// A playable track, in the shape the rest of the app uses (and persists).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_id: String,
    pub artist_id: String,
    pub duration: f64,
    pub index: i32,
    pub disc: i32,
    pub year: i32,
    /// Item whose Primary image represents this track ("" if none).
    pub image_id: String,
    pub gain_db: Option<f32>,
    pub favorite: bool,
    pub playlist_item_id: Option<String>,
    pub container: Option<String>,
}

impl From<&Item> for Track {
    fn from(i: &Item) -> Self {
        let artist = if !i.artists.is_empty() {
            i.artists.join(", ")
        } else {
            i.album_artist.clone()
        };
        let artist_id = i
            .artist_items
            .first()
            .or(i.album_artists.first())
            .map(|a| a.id.clone())
            .unwrap_or_default();
        let image_id = if i.image_tags.contains_key("Primary") {
            i.id.clone()
        } else if i.album_primary_image_tag.is_some() && !i.album_id.is_empty() {
            i.album_id.clone()
        } else {
            String::new()
        };
        Track {
            id: i.id.clone(),
            title: i.name.clone(),
            artist,
            album: i.album.clone(),
            album_id: i.album_id.clone(),
            artist_id,
            duration: i.run_time_ticks.unwrap_or(0) as f64 / 10_000_000.0,
            index: i.index_number.unwrap_or(0),
            disc: i.parent_index_number.unwrap_or(1),
            year: i.production_year.unwrap_or(0),
            image_id,
            gain_db: i.normalization_gain,
            favorite: i.user_data.as_ref().map(|u| u.is_favorite).unwrap_or(false),
            playlist_item_id: i.playlist_item_id.clone(),
            container: i.container.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Quality {
    #[default]
    Original,
    Kbps320,
    Kbps192,
    Kbps128,
}

impl Quality {
    pub fn from_index(i: i32) -> Self {
        match i {
            1 => Quality::Kbps320,
            2 => Quality::Kbps192,
            3 => Quality::Kbps128,
            _ => Quality::Original,
        }
    }
    pub fn index(self) -> i32 {
        match self {
            Quality::Original => 0,
            Quality::Kbps320 => 1,
            Quality::Kbps192 => 2,
            Quality::Kbps128 => 3,
        }
    }
    pub fn tag(self) -> &'static str {
        match self {
            Quality::Original => "orig",
            Quality::Kbps320 => "320",
            Quality::Kbps192 => "192",
            Quality::Kbps128 => "128",
        }
    }
}

pub fn normalize_server(input: &str) -> String {
    let s = input.trim().trim_end_matches('/');
    if s.starts_with("http://") || s.starts_with("https://") {
        s.to_string()
    } else {
        format!("https://{s}")
    }
}

/// Jellyfin URL-decodes each Authorization value, so percent-encoding keeps the
/// header ASCII (HTTP headers are not reliably UTF-8) and names like "MĒDU" intact.
fn auth_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn auth_header(device_id: &str, token: Option<&str>) -> String {
    let device = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "Desktop".into());
    auth_header_for(&device, device_id, token)
}

fn auth_header_for(device: &str, device_id: &str, token: Option<&str>) -> String {
    let mut h = format!(
        "MediaBrowser Client=\"{}\", Device=\"{}\", DeviceId=\"{}\", Version=\"{}\"",
        auth_value(CLIENT_NAME), auth_value(device), auth_value(device_id), auth_value(CLIENT_VERSION)
    );
    if let Some(t) = token {
        h.push_str(&format!(", Token=\"{}\"", auth_value(t)));
    }
    h
}

#[cfg(test)]
mod auth_header_tests {
    use super::*;

    #[test]
    fn auth_header_is_ascii_and_round_trips_unicode_names() {
        let header = auth_header_for("Bonï's \"PC\"", "abc-123", Some("0123abcd"));
        assert!(header.is_ascii(), "{header}");
        assert!(reqwest::header::HeaderValue::from_str(&header).is_ok());
        assert!(header.contains("Client=\"M%C4%92DU\""), "{header}");
        assert!(header.contains("Device=\"Bon%C3%AF%27s%20%22PC%22\""), "{header}");
        assert!(header.contains("DeviceId=\"abc-123\""));
        assert!(header.ends_with(", Token=\"0123abcd\""));
    }
}

const ITEM_FIELDS: &str = "ChildCount,Genres";
const AUDIO_FIELDS: &str = "ParentId";

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    pub session: Session,
    /// Limit browsing to this music library; `None` shows every library.
    pub library: Option<String>,
}

impl Client {
    pub fn new(session: Session) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .read_timeout(std::time::Duration::from_secs(30))
            .pool_idle_timeout(std::time::Duration::from_secs(15))
            .build()
            .expect("http client");
        Client { http, session, library: None }
    }

    pub fn auth(&self) -> String {
        auth_header(&self.session.device_id, Some(&self.session.token))
    }

    /// Sign in with a username and password.
    pub async fn login(server: &str, user: &str, password: &str, device_id: &str) -> Result<Session> {
        let server = normalize_server(server);
        let http = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(30))
            .build()?;
        let info: serde_json::Value = http
            .get(format!("{server}/System/Info/Public"))
            .send()
            .await
            .with_context(|| format!("Could not reach {server}"))?
            .error_for_status()
            .context("That address does not look like a Jellyfin server")?
            .json()
            .await
            .context("That address does not look like a Jellyfin server")?;
        let resp = http
            .post(format!("{server}/Users/AuthenticateByName"))
            .header("Authorization", auth_header(device_id, None))
            .json(&serde_json::json!({ "Username": user, "Pw": password }))
            .send()
            .await?;
        if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err(anyhow!("Wrong username or password"));
        }
        let v: serde_json::Value = resp.error_for_status()?.json().await?;
        Ok(Session {
            server,
            server_name: info["ServerName"].as_str().unwrap_or("Jellyfin").to_string(),
            user_id: v["User"]["Id"].as_str().unwrap_or_default().to_string(),
            user_name: v["User"]["Name"].as_str().unwrap_or(user).to_string(),
            token: v["AccessToken"]
                .as_str()
                .ok_or_else(|| anyhow!("Server did not return an access token"))?
                .to_string(),
            device_id: device_id.to_string(),
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.session.server, path)
    }

    async fn get<T: serde::de::DeserializeOwned>(&self, path: &str, query: &[(&str, String)]) -> Result<T> {
        // A pooled connection may have been closed by the server; one retry hides that.
        let mut attempt = 0;
        loop {
            let sent = self
                .http
                .get(self.url(path))
                .header("Authorization", self.auth())
                .query(query)
                .send()
                .await;
            match sent {
                Ok(r) => return Ok(r.error_for_status()?.json().await?),
                Err(e) if attempt == 0 && !e.is_timeout() => {
                    attempt += 1;
                    let _ = e;
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    async fn send(&self, method: reqwest::Method, path: &str, query: &[(&str, String)], body: Option<serde_json::Value>) -> Result<reqwest::Response> {
        let mut rb = self
            .http
            .request(method, self.url(path))
            .header("Authorization", self.auth())
            .query(query);
        if let Some(b) = body {
            rb = rb.json(&b);
        }
        Ok(rb.send().await?.error_for_status()?)
    }

    fn base_query(&self) -> Vec<(&'static str, String)> {
        vec![("userId", self.session.user_id.clone())]
    }

    /// A query limited to the chosen music library, for listings that browse it.
    fn library_query(&self) -> Vec<(&'static str, String)> {
        let mut q = self.base_query();
        if let Some(id) = &self.library {
            q.push(("parentId", id.clone()));
        }
        q
    }

    /// The server's music libraries as (id, name).
    pub async fn music_libraries(&self) -> Result<Vec<(String, String)>> {
        let v: serde_json::Value = self.get("/UserViews", &self.base_query()).await?;
        let mut out = Vec::new();
        for item in v["Items"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
            if item["CollectionType"].as_str() == Some("music") {
                if let (Some(id), Some(name)) = (item["Id"].as_str(), item["Name"].as_str()) {
                    out.push((id.to_string(), name.to_string()));
                }
            }
        }
        Ok(out)
    }

    async fn items(&self, extra: &[(&'static str, &str)]) -> Result<ItemsResult> {
        // Playlists live outside the music libraries, and an explicit parent wins.
        let unscoped = extra.iter().any(|(k, v)| *k == "parentId" || (*k == "includeItemTypes" && v.contains("Playlist")));
        let mut q = if unscoped { self.base_query() } else { self.library_query() };
        q.push(("recursive", "true".into()));
        q.push(("enableTotalRecordCount", "true".into()));
        for (k, v) in extra {
            q.push((k, v.to_string()));
        }
        self.get("/Items", &q).await
    }

    /// Fetch every page of a (potentially large) listing.
    async fn items_all(&self, extra: &[(&'static str, &str)]) -> Result<Vec<Item>> {
        let mut out = Vec::new();
        let page = 2000usize;
        loop {
            let start = out.len().to_string();
            let limit = page.to_string();
            let mut e: Vec<(&'static str, &str)> = extra.to_vec();
            e.push(("startIndex", &start));
            e.push(("limit", &limit));
            let r = self.items(&e).await?;
            let n = r.items.len();
            out.extend(r.items);
            if n < page || out.len() as i64 >= r.total_record_count {
                break;
            }
        }
        Ok(out)
    }

    pub async fn albums(&self) -> Result<Vec<Item>> {
        self.items_all(&[("includeItemTypes", "MusicAlbum"), ("sortBy", "SortName"), ("fields", ITEM_FIELDS)])
            .await
    }

    pub async fn artists(&self) -> Result<Vec<Item>> {
        let mut q = self.library_query();
        q.push(("sortBy", "SortName".into()));
        let r: ItemsResult = self.get("/Artists/AlbumArtists", &q).await?;
        Ok(r.items)
    }

    pub async fn playlists(&self) -> Result<Vec<Item>> {
        let r = self
            .items(&[("includeItemTypes", "Playlist"), ("sortBy", "SortName"), ("fields", "ChildCount,Genres,DateCreated,DateLastMediaAdded,Etag")])
            .await?;
        // Only audio playlists (or empty ones) belong in a music player.
        Ok(r.items)
    }

    /// One page of the full track listing.
    pub async fn tracks_page(&self, start: usize, limit: usize) -> Result<(Vec<Track>, i64)> {
        let (s, l) = (start.to_string(), limit.to_string());
        let r = self
            .items(&[
                ("includeItemTypes", "Audio"),
                ("sortBy", "SortName"),
                ("fields", AUDIO_FIELDS),
                ("startIndex", &s),
                ("limit", &l),
            ])
            .await?;
        Ok((r.items.iter().map(Track::from).collect(), r.total_record_count))
    }

    pub async fn album_tracks(&self, album_id: &str) -> Result<Vec<Track>> {
        let mut q = self.base_query();
        q.push(("parentId", album_id.into()));
        q.push(("sortBy", "ParentIndexNumber,IndexNumber,SortName".into()));
        q.push(("fields", AUDIO_FIELDS.into()));
        let r: ItemsResult = self.get("/Items", &q).await?;
        Ok(r.items.iter().filter(|i| i.kind == "Audio").map(Track::from).collect())
    }

    pub async fn playlist_tracks(&self, playlist_id: &str) -> Result<Vec<Track>> {
        let mut q = self.base_query();
        q.push(("fields", AUDIO_FIELDS.into()));
        let r: ItemsResult = self.get(&format!("/Playlists/{playlist_id}/Items"), &q).await?;
        Ok(r.items.iter().filter(|i| i.kind == "Audio").map(Track::from).collect())
    }

    pub async fn item(&self, id: &str) -> Result<Item> {
        self.get(&format!("/Items/{id}"), &self.base_query()).await
    }

    pub async fn artist_albums(&self, artist_id: &str) -> Result<Vec<Item>> {
        let r = self
            .items(&[
                ("includeItemTypes", "MusicAlbum"),
                ("albumArtistIds", artist_id),
                ("sortBy", "ProductionYear,SortName"),
                ("sortOrder", "Descending"),
                ("fields", ITEM_FIELDS),
            ])
            .await?;
        Ok(r.items)
    }

    pub async fn artist_tracks(&self, artist_id: &str, limit: usize) -> Result<Vec<Track>> {
        let l = limit.to_string();
        let r = self
            .items(&[
                ("includeItemTypes", "Audio"),
                ("artistIds", artist_id),
                ("sortBy", "PlayCount,SortName"),
                ("sortOrder", "Descending"),
                ("fields", AUDIO_FIELDS),
                ("limit", &l),
            ])
            .await?;
        Ok(r.items.iter().map(Track::from).collect())
    }

    pub async fn artist_all_tracks(&self, artist_id: &str) -> Result<Vec<Track>> {
        let r = self
            .items(&[
                ("includeItemTypes", "Audio"),
                ("artistIds", artist_id),
                ("sortBy", "Album,ParentIndexNumber,IndexNumber,SortName"),
                ("fields", AUDIO_FIELDS),
                ("limit", "1000"),
            ])
            .await?;
        Ok(r.items.iter().map(Track::from).collect())
    }

    pub async fn random_tracks(&self, limit: usize) -> Result<Vec<Track>> {
        let l = limit.to_string();
        let r = self
            .items(&[("includeItemTypes", "Audio"), ("sortBy", "Random"), ("fields", AUDIO_FIELDS), ("limit", &l)])
            .await?;
        Ok(r.items.iter().map(Track::from).collect())
    }

    pub async fn latest_albums(&self, limit: usize) -> Result<Vec<Item>> {
        let l = limit.to_string();
        Ok(self
            .items(&[
                ("includeItemTypes", "MusicAlbum"),
                ("sortBy", "DateCreated,SortName"),
                ("sortOrder", "Descending"),
                ("limit", &l),
            ])
            .await?
            .items)
    }

    pub async fn new_releases(&self, limit: usize) -> Result<Vec<Item>> {
        let l = limit.to_string();
        Ok(self
            .items(&[
                ("includeItemTypes", "MusicAlbum"),
                ("sortBy", "PremiereDate,ProductionYear,SortName"),
                ("sortOrder", "Descending"),
                ("limit", &l),
            ])
            .await?
            .items)
    }

    pub async fn new_artists(&self, limit: usize) -> Result<Vec<Item>> {
        let mut q = self.library_query();
        q.push(("sortBy", "DateCreated".into()));
        q.push(("sortOrder", "Descending".into()));
        q.push(("limit", limit.to_string()));
        let r: ItemsResult = self.get("/Artists/AlbumArtists", &q).await?;
        Ok(r.items)
    }

    /// Jellyfin's own suggestions, topped up with random tracks when it has few.
    pub async fn suggestions(&self, limit: usize) -> Result<Vec<Track>> {
        let mut q = self.base_query();
        q.push(("mediaType", "Audio".into()));
        q.push(("type", "Audio".into()));
        q.push(("limit", limit.to_string()));
        // The suggestions endpoint cannot be limited to one library, so skip it then.
        let r: ItemsResult = if self.library.is_some() { ItemsResult::default() } else { self.get("/Items/Suggestions", &q).await.unwrap_or_default() };
        let mut tracks: Vec<Track> = r.items.iter().filter(|i| i.kind == "Audio").map(Track::from).collect();
        if tracks.len() < limit {
            for t in self.random_tracks(limit - tracks.len()).await? {
                if !tracks.iter().any(|x| x.id == t.id) {
                    tracks.push(t);
                }
            }
        }
        Ok(tracks)
    }

    pub async fn random_albums(&self, limit: usize) -> Result<Vec<Item>> {
        let l = limit.to_string();
        Ok(self
            .items(&[("includeItemTypes", "MusicAlbum"), ("sortBy", "Random"), ("limit", &l)])
            .await?
            .items)
    }

    pub async fn recently_played(&self, limit: usize) -> Result<Vec<Track>> {
        let l = limit.to_string();
        let r = self
            .items(&[
                ("includeItemTypes", "Audio"),
                ("sortBy", "DatePlayed"),
                ("sortOrder", "Descending"),
                ("filters", "IsPlayed"),
                ("fields", AUDIO_FIELDS),
                ("limit", &l),
            ])
            .await?;
        Ok(r.items.iter().map(Track::from).collect())
    }

    pub async fn favorite_items(&self, kind: &str) -> Result<Vec<Item>> {
        Ok(self
            .items(&[
                ("includeItemTypes", kind),
                ("filters", "IsFavorite"),
                ("sortBy", "SortName"),
                ("fields", AUDIO_FIELDS),
            ])
            .await?
            .items)
    }

    pub async fn favorite_artists(&self) -> Result<Vec<Item>> {
        let mut q = self.library_query();
        q.push(("isFavorite", "true".into()));
        let r: ItemsResult = self.get("/Artists", &q).await?;
        Ok(r.items)
    }

    pub async fn search(&self, term: &str) -> Result<(Vec<Item>, Vec<Item>, Vec<Track>)> {
        let album_query = [("searchTerm", term), ("includeItemTypes", "MusicAlbum"), ("limit", "24")];
        let playlist_query = [("searchTerm", term), ("includeItemTypes", "Playlist"), ("limit", "12")];
        let track_query = [
            ("searchTerm", term),
            ("includeItemTypes", "Audio"),
            ("fields", AUDIO_FIELDS),
            ("limit", "60"),
        ];
        let albums = self.items(&album_query);
        let tracks = self.items(&track_query);
        let playlists = self.items(&playlist_query);
        let mut q = self.library_query();
        q.push(("searchTerm", term.into()));
        q.push(("limit", "24".into()));
        let artists = self.get::<ItemsResult>("/Artists", &q);
        let (albums, tracks, artists, playlists) = tokio::join!(albums, tracks, artists, playlists);
        let mut albums = albums?.items;
        albums.extend(playlists.map(|p| p.items).unwrap_or_default());
        Ok((
            albums,
            artists.map(|a| a.items).unwrap_or_default(),
            tracks?.items.iter().map(Track::from).collect(),
        ))
    }

    pub async fn instant_mix(&self, id: &str) -> Result<Vec<Track>> {
        let mut q = self.base_query();
        q.push(("limit", "100".into()));
        q.push(("fields", AUDIO_FIELDS.into()));
        let r: ItemsResult = self.get(&format!("/Items/{id}/InstantMix"), &q).await?;
        Ok(r.items.iter().filter(|i| i.kind == "Audio").map(Track::from).collect())
    }

    pub async fn set_favorite(&self, id: &str, favorite: bool) -> Result<()> {
        let m = if favorite { reqwest::Method::POST } else { reqwest::Method::DELETE };
        self.send(m, &format!("/UserFavoriteItems/{id}"), &self.base_query(), None).await?;
        Ok(())
    }

    pub async fn create_playlist(&self, name: &str, ids: &[String]) -> Result<String> {
        let body = serde_json::json!({
            "Name": name, "Ids": ids, "UserId": self.session.user_id, "MediaType": "Audio"
        });
        let v: serde_json::Value = self
            .send(reqwest::Method::POST, "/Playlists", &[], Some(body))
            .await?
            .json()
            .await?;
        Ok(v["Id"].as_str().unwrap_or_default().to_string())
    }

    pub async fn add_to_playlist(&self, playlist_id: &str, ids: &[String]) -> Result<()> {
        let mut q = self.base_query();
        q.push(("ids", ids.join(",")));
        self.send(reqwest::Method::POST, &format!("/Playlists/{playlist_id}/Items"), &q, None).await?;
        Ok(())
    }

    pub async fn remove_from_playlist(&self, playlist_id: &str, entry_ids: &[String]) -> Result<()> {
        let q = [("entryIds", entry_ids.join(","))];
        self.send(reqwest::Method::DELETE, &format!("/Playlists/{playlist_id}/Items"), &q, None).await?;
        Ok(())
    }

    pub async fn delete_item(&self, id: &str) -> Result<()> {
        self.send(reqwest::Method::DELETE, &format!("/Items/{id}"), &[], None).await?;
        Ok(())
    }

    /// Playback reporting: `event` is "", "/Progress" or "/Stopped".
    pub async fn report(&self, event: &str, track_id: &str, position: f64, paused: bool, play_session: &str) -> Result<()> {
        let body = serde_json::json!({
            "ItemId": track_id,
            "PositionTicks": (position * 10_000_000.0) as i64,
            "IsPaused": paused,
            "CanSeek": true,
            "PlayMethod": "DirectPlay",
            "PlaySessionId": play_session,
        });
        self.send(reqwest::Method::POST, &format!("/Sessions/Playing{event}"), &[], Some(body)).await?;
        Ok(())
    }

    pub async fn image_bytes(&self, item_id: &str, size: u32) -> Result<Vec<u8>> {
        let q = [
            ("fillWidth", size.to_string()),
            ("fillHeight", size.to_string()),
            ("quality", "90".to_string()),
        ];
        let r = self
            .http
            .get(self.url(&format!("/Items/{item_id}/Images/Primary")))
            .header("Authorization", self.auth())
            .query(&q)
            .send()
            .await?
            .error_for_status()?;
        Ok(r.bytes().await?.to_vec())
    }

    /// URL the audio engine streams from. The server sends the original file
    /// when our decoder understands it and transcodes otherwise.
    pub fn stream_url(&self, track_id: &str, quality: Quality) -> String {
        let s = &self.session;
        let containers = "flac,mp3,wav,aiff,m4a|aac,m4a|alac,mp4|aac,mp4|alac,aac,ogg|vorbis,oga|vorbis";
        let (max, extra) = match quality {
            Quality::Original => (140_000_000, "&audioBitRate=320000"),
            Quality::Kbps320 => (320_000, "&audioBitRate=320000"),
            Quality::Kbps192 => (192_000, "&audioBitRate=192000"),
            Quality::Kbps128 => (128_000, "&audioBitRate=128000"),
        };
        format!(
            "{}/Audio/{}/universal?userId={}&deviceId={}&container={}&transcodingContainer=mp3&transcodingProtocol=http&audioCodec=mp3&maxStreamingBitrate={}{}",
            s.server,
            track_id,
            s.user_id,
            urlencoding::encode(&s.device_id),
            urlencoding::encode(containers),
            max,
            extra
        )
    }

    /// URL of the untouched original file (used for offline downloads).
    pub fn original_url(&self, track_id: &str) -> String {
        format!("{}/Audio/{}/stream?static=true", self.session.server, track_id)
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }
}
