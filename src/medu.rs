//! MĒDU Server extensions.
//!
//! MĒDU Server is a Jellyfin-compatible gateway: sign-in, browsing and streaming
//! pass through it unchanged, and it adds recommendation endpoints under
//! `/backend/v1`. Everything here is best-effort; callers fall back to plain
//! Jellyfin behaviour when a call fails or the server is not a MĒDU Server.

use crate::jellyfin::{Client, Item, Track};
use anyhow::Result;
use serde::Deserialize;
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

/// Queries that read like a description of a sound rather than a name.
pub fn looks_like_vibe(query: &str) -> bool {
    query.split_whitespace().count() >= 3
}

impl Client {
    /// Whether the server answered the MĒDU Server probe.
    pub fn medu(&self) -> bool {
        self.medu.load(Ordering::Relaxed)
    }

    /// Ask whether this server is a MĒDU Server, and remember the answer.
    pub async fn medu_probe(&self) -> bool {
        let found = async {
            let r = self
                .http()
                .get(self.backend_url("/ready"))
                .timeout(Duration::from_secs(2))
                .send()
                .await
                .ok()?;
            if !r.status().is_success() {
                return None;
            }
            let v: serde_json::Value = r.json().await.ok()?;
            Some(v["status"] == "ready")
        }
        .await
        .unwrap_or(false);
        self.medu.store(found, Ordering::Relaxed);
        found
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
        let body = serde_json::json!({ "query": query, "limit": limit, "library_id": self.library });
        parse_picks(&self.backend(reqwest::Method::POST, "/search/vibe", &[], Some(body)).await?)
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
    fn parses_radio_batch_and_exhaustion() {
        let p = parse_picks(r#"{"session_id":"s","source":"jellyfin","reason":"genre_fallback","items":[],"count":0,"exhausted":true}"#).unwrap();
        assert!(p.exhausted);
        assert!(p.tracks.is_empty());
        assert!(!p.by_sound());
    }

    #[test]
    fn vibe_needs_a_description() {
        assert!(!looks_like_vibe("daft punk"));
        assert!(looks_like_vibe("calm instrumental piano"));
        assert!(looks_like_vibe("  rainy   night  jazz "));
    }
}
