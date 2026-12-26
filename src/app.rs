//! Application state and the glue between the UI, the server and the player.

use crate::audio::Engine;
use crate::config::{Config, Paths};
use crate::downloads::Downloads;
use crate::jellyfin::{Client, Item, Track};
use crate::playback::Queue;
use crate::*;
use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

thread_local! {
    pub static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

/// Run `f` with the app on the UI thread (no-op during shutdown).
pub fn with_app(f: impl FnOnce(&Rc<App>)) {
    APP.with(|a| {
        if let Some(app) = a.borrow().as_ref() {
            f(app)
        }
    });
}

pub const L_TRACKS: i32 = 0;
pub const L_DETAIL: i32 = 1;
pub const L_SEARCH: i32 = 2;
pub const L_FAV: i32 = 3;
pub const L_HISTORY: i32 = 4;
pub const L_DOWNLOADS: i32 = 5;
pub const L_QUEUE: i32 = 6;
pub const L_ARTIST: i32 = 7;
pub const L_TOP: i32 = 8;
pub const L_RECENT: i32 = 9;
/// Tracks of the queue that already played, most recent first.
pub const L_QHISTORY: i32 = 10;
/// Just the current track, for the now-playing context menu.
pub const L_NOW: i32 = 11;
/// Songs on the Radio page; each one starts a radio.
pub const L_RADIO: i32 = 12;
/// The FM page: MĒDU FM stations, always on air.
pub const P_FM: i32 = 16;
const LIST_COUNT: usize = 13;

const IMAGE_SIZE: u32 = 256;
const IMAGE_MEMORY_LIMIT: usize = 260;

#[derive(Clone, Debug, PartialEq)]
pub enum Route {
    Page(i32),
    Album(String),
    Artist(String),
    Playlist(String),
    Search(String),
    /// Tracks similar to the given one (id, title).
    Similar(String, String),
}

/// One entry of the back/forward history: the page and how it was left, so going back
/// shows it exactly as it was.
#[derive(Clone, Debug)]
pub struct Visit {
    pub route: Route,
    /// The main list's scroll (Nav.scroll-y), a second list's (Nav.scroll-y2), the sideways
    /// rows' (Nav.shelf-x) and the Favorites tab.
    scroll: f32,
    scroll2: f32,
    /// The row at the top of a list whose rows differ in height, and how far it is scrolled past.
    row: i32,
    within: f32,
    shelves: Vec<f32>,
    tab: i32,
}

/// Sideways rows a page can keep (Home's sections; more than it can show).
const SHELF_SLOTS: usize = 16;

impl Visit {
    pub fn new(route: Route) -> Self {
        Visit { route, scroll: 0.0, scroll2: 0.0, row: 0, within: 0.0, shelves: vec![0.0; SHELF_SLOTS], tab: 0 }
    }
}

/// What a detail page (album, playlist, artist, similar tracks) showed when it was left,
/// so going back to it shows it at once instead of clearing and reloading it.
#[derive(Clone)]
struct PageSnapshot {
    detail: Card,
    meta: SharedString,
    overview: SharedString,
    favorite: bool,
    artist_id: String,
    list: i32,
    rows: Vec<TrackRow>,
    tracks: Vec<Track>,
    cards: Vec<Card>,
}

/// Detail pages remembered for going back.
const PAGE_CACHE: usize = 24;

#[derive(Default)]
pub struct Detail {
    pub artist_id: String,
    pub favorite: bool,
}

pub struct CardModels {
    pub home_played_playlists: Rc<VecModel<Card>>,
    pub home_updated_playlists: Rc<VecModel<Card>>,
    pub home_latest: Rc<VecModel<Card>>,
    pub home_random: Rc<VecModel<Card>>,
    pub home_new: Rc<VecModel<Card>>,
    pub home_artists: Rc<VecModel<Card>>,
    pub albums: Rc<VecModel<Card>>,
    pub artists: Rc<VecModel<Card>>,
    pub playlists: Rc<VecModel<Card>>,
    pub fav_albums: Rc<VecModel<Card>>,
    pub fav_artists: Rc<VecModel<Card>>,
    pub search: Rc<VecModel<Card>>,
    pub artist_albums: Rc<VecModel<Card>>,
}

impl CardModels {
    fn all(&self) -> [&Rc<VecModel<Card>>; 13] {
        [
            &self.home_played_playlists,
            &self.home_updated_playlists,
            &self.home_new,
            &self.home_artists,
            &self.home_latest,
            &self.home_random,
            &self.albums,
            &self.artists,
            &self.playlists,
            &self.fav_albums,
            &self.fav_artists,
            &self.search,
            &self.artist_albums,
        ]
    }
}

pub struct App {
    pub ui: AppWindow,
    pub mini: MiniWindow,
    pub tray: RefCell<Option<Tray>>,
    pub rt: tokio::runtime::Runtime,
    pub paths: Paths,
    pub cfg: RefCell<Config>,
    pub client: RefCell<Option<Client>>,
    pub engine: Engine,
    pub q: RefCell<Queue>,
    pub lists: RefCell<Vec<Vec<Track>>>,
    pub list_models: Vec<Rc<VecModel<TrackRow>>>,
    pub cards: CardModels,
    playlist_items: RefCell<Vec<Item>>,
    /// The Albums page in the server's A–Z order, and when each album was last played (ms).
    album_items: RefCell<Vec<Item>>,
    album_played: RefCell<HashMap<String, u64>>,
    pub images: RefCell<HashMap<String, Image>>,
    /// The cover the mini player's colours were last taken from.
    pub art_colors_for: RefCell<String>,
    image_order: RefCell<VecDeque<String>>,
    image_pending: RefCell<HashSet<String>>,
    /// Covers the server could not provide; not asked for again this session.
    image_missing: RefCell<HashSet<String>>,
    /// Playlists (id → etag) whose cover we build from their tracks' covers, since
    /// Jellyfin's own 2×2 collages squeeze non-square covers into their tiles.
    collage_images: RefCell<HashMap<String, String>>,
    image_gate: Arc<tokio::sync::Semaphore>,
    pub history: RefCell<Vec<Visit>>,
    pub history_pos: Cell<usize>,
    page_cache: RefCell<VecDeque<(Route, PageSnapshot)>>,
    pub detail: RefCell<Detail>,
    pub downloads: RefCell<Downloads>,
    pub loaded: RefCell<HashSet<i32>>,
    loading: Cell<i32>,
    pub media: RefCell<Option<souvlaki::MediaControls>>,
    toast_timer: slint::Timer,
    pub search_timer: slint::Timer,
    pub tick_timer: slint::Timer,
    /// The queue last shown (current track id, upcoming ids), to tell which way the
    /// Next Up list should slide when the track changes.
    pub shown_queue: RefCell<(Option<String>, Vec<String>)>,
    /// The endless MĒDU Server radio feeding the queue, if one is playing.
    pub radio: RefCell<Option<crate::playback::Radio>>,
    /// The MĒDU FM station this device is tuned to (`fm.rs`).
    pub fm: RefCell<Option<crate::fm::Live>>,
    /// The FM page's stations, and when it next reloads (ms, this device's clock).
    pub fm_stations: RefCell<Vec<crate::medu::FmStation>>,
    pub fm_page_due: Cell<i64>,
    /// The mini player's frequency meter: its needle and what the dial has asked for (`tuner.rs`).
    pub tuner: crate::tuner::Dial,
    /// Which of this app's windows have the keyboard (main, mini), and whether the mini
    /// player is believed to be in front: it was last shown or used since the listener
    /// last went to another app. (A Wayland window can't ask where it is in the stack.)
    pub focus: Cell<(bool, bool)>,
    pub mini_in_front: Cell<bool>,
    /// Bumped on each library switch: a queue load that started before it is dropped.
    pub library_gen: Cell<u64>,
    /// Plain search results, kept so vibe matches can be put above them later.
    search_tracks: RefCell<Vec<Track>>,
    /// Radios from what this listener is into (MĒDU Server taste pills).
    taste_radios: RefCell<Vec<crate::config::SavedStation>>,
    /// The radio the current search offers.
    search_radio: RefCell<Vec<crate::config::SavedStation>>,
    /// Home's Recent radios in the order shown; taken when Home opens, so playing one
    /// there doesn't jump it to the front under your finger.
    recent_order: RefCell<Vec<String>>,
    /// The Radio page's My radios in the order they had when the page was opened (or refreshed):
    /// playing one doesn't move it to the front under the pointer.
    mine_order: RefCell<Vec<String>>,
    /// The next `show` is a new visit (navigated to anew, refreshed), not back/forward.
    fresh_visit: Cell<bool>,
    /// Words vibe search knows (server vocabulary), fetched once.
    vibe_terms: RefCell<Option<Vec<String>>>,
    /// Bumped per suggestions load, so a slower earlier load cannot win.
    suggestions_gen: Cell<u64>,
    /// Bumped when the Tracks page starts loading (again), so an older load stops.
    tracks_gen: Cell<u64>,
    /// The socket that lets the user's other devices control this one (`remote.rs`).
    pub remote_task: RefCell<Option<tokio::task::JoinHandle<()>>>,
    /// Volume to restore when unmuted; set while muted.
    pub muted_volume: Cell<Option<f32>>,
    pub report_timer: slint::Timer,
    /// MĒDU Party (`party.rs`): the device in control when it isn't this computer.
    pub target: RefCell<Option<crate::party::Target>>,
    pub remote_view: RefCell<crate::party::RemoteView>,
    pub devices: RefCell<Vec<crate::party::Device>>,
    pub party_timer: slint::Timer,
    pub party_open: Cell<bool>,
    pub party_busy: Cell<bool>,
    /// Track ids waiting for a device ("Play on…"), and the tracks themselves.
    pub party_send: RefCell<Option<Vec<String>>>,
    pub party_send_tracks: RefCell<Vec<Track>>,
    pub party_volume: Cell<Option<u8>>,
    pub party_volume_timer: slint::Timer,
    /// Until then, keep the target the user just picked while the server catches up.
    pub party_hold: Cell<Option<std::time::Instant>>,
    /// The device the music is being moved to ("" = this computer) while the move is under
    /// way: a second press meanwhile would move it again, from an older place.
    pub party_moving: RefCell<Option<String>>,
    /// Counts picks in the device picker: what a pick left to do later is dropped after another.
    pub party_picks: Cell<u64>,
    /// The station moved here, as the device it left showed it, while it tunes in here.
    pub party_tuning_view: RefCell<Option<crate::party::NowPlaying>>,
    /// When music was last sent to another device: until it reports, only the server knows it has it.
    pub party_sent_at: Cell<Option<std::time::Instant>>,
    /// The device this computer's own music was sent to, until it is seen playing there.
    pub party_sent_to: RefCell<Option<String>>,
    pub party_hold_timer: slint::Timer,
    /// The tuning request (its number) whose station is still awaited here; anything asked or
    /// played after it makes it lapse.
    pub fm_on_way: Cell<Option<u64>>,
    /// The last station asked of this computer (its request) and whether it was paused on its way.
    pub party_tuned: RefCell<Option<(String, bool)>>,
    /// Playback reports, sent one after the other.
    pub reports: std::cell::OnceCell<tokio::sync::mpsc::UnboundedSender<crate::playback::Report>>,
    /// When music was last put on here (unix seconds): a station asked of this device before
    /// then is not tuned in to.
    pub party_played: Cell<f64>,
    /// Music was played here while a move here was still on its way: the move's own Play,
    /// should it come after all, gives way to it (until then).
    pub party_skip_move: Cell<Option<std::time::Instant>>,
    /// The move here under way has already arrived (its Play came).
    pub party_move_landed: Cell<bool>,
    /// This computer was picked: until the music plays here, the device it is leaving is
    /// still shown, but what is put on meanwhile plays here.
    pub party_coming_here: Cell<bool>,
    /// Paused while the music was still on its way here: it arrives paused (until then).
    pub party_arrive_paused: Cell<Option<std::time::Instant>>,
    /// Music another device sent here, still loading: what it is (as it was shown), for a pick
    /// of another device meanwhile to move on.
    pub party_incoming: RefCell<Option<Option<crate::party::NowPlaying>>>,
    pub party_socket: RefCell<Option<tokio::task::JoinHandle<()>>>,
    pub party_socket_up: Arc<std::sync::atomic::AtomicBool>,
    /// The active device's queue while following it, and what it was fetched for.
    pub remote_queue: RefCell<(Vec<Track>, Option<usize>)>,
    pub remote_queue_key: RefCell<String>,
    /// Refetches of a stale followed queue in a row (capped).
    pub remote_queue_retries: Cell<u32>,
    pub remote_queue_indexes: RefCell<Vec<usize>>,
    /// Track id → the item whose cover shows it, looked up for tracks playing elsewhere
    /// (the device list names the album's cover even when the track has its own).
    pub remote_art: RefCell<HashMap<String, String>>,
    /// Track id → artist id, from the same lookup.
    pub remote_artist: RefCell<HashMap<String, String>>,
    /// Track id → the full track, looked up for tracks playing elsewhere.
    pub remote_tracks: RefCell<HashMap<String, Track>>,
    /// The account last-playback this computer last took into its own queue.
    pub adopted_key: RefCell<String>,
    pub remote_art_pending: RefCell<HashSet<String>>,
}

/// As many as For you shows: four columns of three.
const RECENT_RADIOS: usize = 12;

fn activity_time() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

fn server_time(date: Option<&str>) -> u64 {
    date.and_then(|date| chrono::DateTime::parse_from_rfc3339(date).ok())
        .map(|date| date.timestamp_millis().max(0) as u64).unwrap_or(0)
}

fn playlist_shelf_items(items: &[Item], activity: &HashMap<String, config::PlaylistActivity>) -> (Vec<Item>, Vec<Item>) {
    let mut played = Vec::new();
    let mut updated = Vec::new();
    for item in items {
        let local = activity.get(&item.id);
        let last_played = local.map(|entry| entry.last_played).unwrap_or(0)
            .max(server_time(item.user_data.as_ref().and_then(|data| data.last_played_date.as_deref())));
        let last_updated = local.map(|entry| entry.last_updated).unwrap_or(0)
            .max(server_time(item.date_created.as_deref()))
            .max(server_time(item.date_last_media_added.as_deref()));
        if last_played > 0 {
            played.push((last_played, item.clone()));
        }
        if last_updated > 0 {
            updated.push((last_updated, item.clone()));
        }
    }
    played.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
    updated.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
    (played.into_iter().take(24).map(|(_, item)| item).collect(),
     updated.into_iter().take(24).map(|(_, item)| item).collect())
}

/// The Home sections Settings lists, as indices into `sections`: Recent Mixes only with a
/// MĒDU Server (without one it never shows, so it gets no row).
fn dashboard_listed(sections: &[config::DashboardSectionConfig], medu: bool) -> Vec<usize> {
    (0..sections.len()).filter(|&i| medu || !matches!(sections[i].id.as_str(), "recent-radios" | "fm-recent" | "fm-stations")).collect()
}

#[cfg(test)]
mod dashboard_tests {
    use super::*;

    #[test]
    fn settings_lists_recent_mixes_only_with_a_medu_server() {
        let sections = config::default_dashboard();
        assert_eq!(sections[1].id, "recent-radios");
        assert_eq!(dashboard_listed(&sections, true), (0..sections.len()).collect::<Vec<_>>());
        let listed = dashboard_listed(&sections, false);
        // Nor the two rows of radio stations, which come from a MĒDU Server too.
        assert_eq!(listed.len(), sections.len() - 3);
        assert!(!listed.contains(&1));
    }

    #[test]
    fn dashboard_playlist_shelves_merge_server_dates_and_local_activity() {
        let items: Vec<Item> = serde_json::from_str(r#"[
            {"Id":"a", "DateCreated":"2026-01-01T00:00:00Z"},
            {"Id":"b", "DateCreated":"2026-01-02T00:00:00Z",
             "DateLastMediaAdded":"2026-01-03T00:00:00Z",
             "UserData":{"LastPlayedDate":"2026-01-04T00:00:00Z"}},
            {"Id":"c", "DateCreated":"2026-01-02T00:00:00Z"},
            {"Id":"unknown", "DateCreated":null, "UserData":null}
        ]"#).unwrap();
        let mut activity = HashMap::new();
        activity.insert("c".into(), config::PlaylistActivity {
            last_played: server_time(Some("2026-01-05T00:00:00Z")),
            last_updated: server_time(Some("2026-01-06T00:00:00Z")),
            ..Default::default()
        });
        activity.insert("deleted".into(), config::PlaylistActivity {
            last_played: u64::MAX,
            ..Default::default()
        });
        let (played, updated) = playlist_shelf_items(&items, &activity);
        assert_eq!(played.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(), ["c", "b"]);
        assert_eq!(updated.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(), ["c", "b", "a"]);
    }

    #[test]
    fn dashboard_dates_handle_timezones_and_missing_metadata() {
        assert_eq!(server_time(Some("2026-01-01T01:00:00+01:00")), server_time(Some("2026-01-01T00:00:00Z")));
        assert_eq!(server_time(Some("invalid")), 0);
        assert_eq!(server_time(None), 0);
    }
}

/// The sort options of the Playlists and Albums pages, in menu order. The third value is the
/// direction an option starts in when switched to: the recent ones newest first, A–Z from A.
/// The Tracks page's orders: id, label, whether it starts descending, and Jellyfin's SortBy.
/// The server sorts them, since the page loads in pages.
const TRACKS_SORT: [(&str, &str, bool, &str); 4] = [
    ("added", "Date added", true, "DateCreated,SortName"),
    ("plays", "Play count", true, "PlayCount,SortName"),
    ("released", "Release date", true, "PremiereDate,ProductionYear,SortName"),
    ("name", "A–Z", false, "SortName"),
];

/// Jellyfin's SortBy for a Tracks page order (unknown: A–Z).
fn tracks_sort_by(sort: &str) -> &'static str {
    TRACKS_SORT.iter().find(|(id, ..)| *id == sort).map(|(.., by)| *by).unwrap_or("SortName")
}

/// The Tracks page's sort after picking option `index`, as `pick_library_sort`.
fn pick_tracks_sort(sort: &mut String, descending: &mut bool, index: i32) {
    let Some((id, _, first_desc, _)) = TRACKS_SORT.get(index as usize) else { return };
    if sort == id {
        *descending = !*descending;
    } else {
        *sort = (*id).into();
        *descending = *first_desc;
    }
}

const LIBRARY_SORT: [(&str, &str, bool); 3] = [
    ("played", "Recently played", true),
    ("added", "Recently added", true),
    ("name", "A–Z", false),
];

/// Order a library page. `items` arrive in the server's A–Z (SortName) order, which is the A–Z
/// sort and every tie-break; `date` gives an item's played or added time (0 = none), and items
/// without one go last in either direction.
fn order_library(items: &[Item], sort: &str, descending: bool, date: impl Fn(&Item) -> u64) -> Vec<Item> {
    let mut ranked: Vec<(usize, u64, &Item)> = items.iter().enumerate().map(|(i, item)| (i, date(item), item)).collect();
    if sort == "played" || sort == "added" {
        ranked.sort_by(|a, b| {
            (a.1 == 0).cmp(&(b.1 == 0))
                .then_with(|| if descending { b.1.cmp(&a.1) } else { a.1.cmp(&b.1) })
                .then_with(|| a.0.cmp(&b.0))
        });
    } else if descending {
        ranked.reverse();
    }
    ranked.into_iter().map(|(_, _, item)| item.clone()).collect()
}

/// The Playlists page: played merges the server's date with this and the user's other devices.
fn order_playlists(items: &[Item], activity: &HashMap<String, config::PlaylistActivity>, sort: &str, descending: bool) -> Vec<Item> {
    order_library(items, sort, descending, |item| match sort {
        "played" => activity.get(&item.id).map(|e| e.last_played).unwrap_or(0)
            .max(server_time(item.user_data.as_ref().and_then(|d| d.last_played_date.as_deref()))),
        "added" => server_time(item.date_created.as_deref()),
        _ => 0,
    })
}

/// The Albums page: an album was last played when any of its tracks was (`played`: id -> ms).
fn order_albums(items: &[Item], played: &HashMap<String, u64>, sort: &str, descending: bool) -> Vec<Item> {
    order_library(items, sort, descending, |item| match sort {
        "played" => played.get(&item.id).copied().unwrap_or(0),
        "added" => server_time(item.date_created.as_deref()),
        _ => 0,
    })
}

#[cfg(test)]
mod playlists_order_tests {
    use super::*;

    #[test]
    fn playlists_page_sorts_by_name_played_and_added() {
        let items: Vec<Item> = serde_json::from_str(r#"[
            {"Id":"a", "DateCreated":"2026-01-03T00:00:00Z"},
            {"Id":"b", "DateCreated":"2026-01-01T00:00:00Z", "UserData":{"LastPlayedDate":"2026-02-01T00:00:00Z"}},
            {"Id":"c", "DateCreated":"2026-01-02T00:00:00Z"},
            {"Id":"d"}
        ]"#).unwrap();
        let mut activity = HashMap::new();
        activity.insert("c".into(), config::PlaylistActivity { last_played: server_time(Some("2026-03-01T00:00:00Z")), ..Default::default() });
        let ids = |sort: &str, desc: bool| order_playlists(&items, &activity, sort, desc).iter().map(|i| i.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids("name", false), ["a", "b", "c", "d"]);
        assert_eq!(ids("name", true), ["d", "c", "b", "a"]);
        // Never played: last either way, in A–Z order.
        assert_eq!(ids("played", true), ["c", "b", "a", "d"]);
        assert_eq!(ids("played", false), ["b", "c", "a", "d"]);
        assert_eq!(ids("added", true), ["a", "c", "b", "d"]);
        assert_eq!(ids("added", false), ["b", "c", "a", "d"]);
    }

    #[test]
    fn albums_page_sorts_by_last_played_track_and_date_added() {
        let items: Vec<Item> = serde_json::from_str(r#"[
            {"Id":"a", "DateCreated":"2026-01-03T00:00:00Z"},
            {"Id":"b", "DateCreated":"2026-01-01T00:00:00Z"},
            {"Id":"c"}
        ]"#).unwrap();
        let played = HashMap::from([("b".to_string(), 5), ("c".to_string(), 9)]);
        let ids = |sort: &str, desc: bool| order_albums(&items, &played, sort, desc).iter().map(|i| i.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids("played", true), ["c", "b", "a"]);
        assert_eq!(ids("played", false), ["b", "c", "a"]);
        assert_eq!(ids("added", true), ["a", "b", "c"]);
        assert_eq!(ids("name", true), ["c", "b", "a"]);
    }
}

/// The search page's track sections: the name matches and the vibe matches ("Sounds like …").
/// A title that contains the search always puts the name matches first, however many words it
/// has ("a new error"). Otherwise a description (3+ words) or a search with no name matches puts
/// the vibe first. Vibe matches already listed by name are not repeated.
fn search_sections(query: &str, plain: Vec<Track>, vibe: Vec<Track>) -> Vec<(String, Vec<Track>)> {
    let vibe: Vec<Track> = vibe.into_iter().filter(|v| !plain.iter().any(|p| p.id == v.id)).collect();
    if vibe.is_empty() {
        return vec![(String::new(), plain)];
    }
    let sounds_like = (format!("Sounds like “{}”", query.trim()), vibe);
    if plain.is_empty() {
        return vec![sounds_like];
    }
    let titled = plain.iter().any(|t| title_matches(&t.title, query));
    let tracks = ("Tracks".to_string(), plain);
    if !titled && crate::medu::looks_like_vibe(query) { vec![sounds_like, tracks] } else { vec![tracks, sounds_like] }
}

/// Whether a track title contains the search, ignoring case, punctuation and spacing.
fn title_matches(title: &str, query: &str) -> bool {
    let words = |s: &str| -> String {
        s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
    };
    let q = words(query);
    !q.is_empty() && format!(" {} ", words(title)).contains(&format!(" {q} "))
}

#[cfg(test)]
mod search_sections_tests {
    use super::*;

    fn t(id: &str) -> Track {
        Track { id: id.into(), ..Default::default() }
    }

    fn shape(sections: &[(String, Vec<Track>)]) -> Vec<(String, Vec<String>)> {
        sections.iter().map(|(title, tracks)| (title.clone(), tracks.iter().map(|t| t.id.clone()).collect())).collect()
    }

    #[test]
    fn short_searches_lead_with_name_matches_and_still_get_vibe() {
        let s = search_sections("daft punk", vec![t("a"), t("b")], vec![t("b"), t("c")]);
        assert_eq!(shape(&s), vec![
            ("Tracks".to_string(), vec!["a".to_string(), "b".to_string()]),
            ("Sounds like “daft punk”".to_string(), vec!["c".to_string()]),
        ]);
    }

    #[test]
    fn descriptions_and_misses_lead_with_vibe() {
        let s = search_sections("calm instrumental piano", vec![t("a")], vec![t("c")]);
        assert_eq!(s[0].0, "Sounds like “calm instrumental piano”");
        assert_eq!(s[1].0, "Tracks");
        let s = search_sections("rainy", vec![], vec![t("c")]);
        assert_eq!(shape(&s), vec![("Sounds like “rainy”".to_string(), vec!["c".to_string()])]);
    }

    #[test]
    fn a_title_that_contains_the_search_leads_even_with_three_words() {
        let title = |id: &str, title: &str| Track { id: id.into(), title: title.into(), ..Default::default() };
        let s = search_sections("a new error", vec![title("a", "A New Error"), title("b", "Moderat - A New Error (Live)")], vec![t("c")]);
        assert_eq!(s[0].0, "Tracks");
        assert_eq!(s[1].0, "Sounds like “a new error”");
        let s = search_sections("calm instrumental piano", vec![title("a", "Piano Sonata")], vec![t("c")]);
        assert_eq!(s[0].0, "Sounds like “calm instrumental piano”", "a loose match keeps the vibe first");
        assert!(!title_matches("Errors", "error") && title_matches("A_New_Error!", "a new error"));
    }

    #[test]
    fn no_vibe_matches_leaves_the_plain_list() {
        let s = search_sections("daft punk", vec![t("a")], vec![t("a")]);
        assert_eq!(shape(&s), vec![(String::new(), vec!["a".to_string()])]);
    }
}

/// A library page's sort after picking option `index`: the chosen one flips direction, another
/// starts in its own direction.
fn pick_library_sort(sort: &mut String, descending: &mut bool, index: i32) {
    let Some((id, _, first_desc)) = LIBRARY_SORT.get(index as usize) else { return };
    if sort == id {
        *descending = !*descending;
    } else {
        *sort = (*id).into();
        *descending = *first_desc;
    }
}

fn order_playlist_tracks(tracks: &mut [Track], descending: bool) {
    // Jellyfin's playlist sequence is ascending; descending reverses that sequence.
    if descending {
        tracks.reverse();
    }
}

#[cfg(test)]
mod tracks_sort_tests {
    use super::*;

    #[test]
    fn tracks_sort_options_start_their_own_way_and_flip_when_picked_again() {
        let (mut sort, mut desc) = ("name".to_string(), false);
        pick_tracks_sort(&mut sort, &mut desc, 0);
        assert_eq!((sort.as_str(), desc), ("added", true), "Date added starts newest first");
        pick_tracks_sort(&mut sort, &mut desc, 0);
        assert_eq!((sort.as_str(), desc), ("added", false), "picking it again flips it");
        pick_tracks_sort(&mut sort, &mut desc, 1);
        assert_eq!((sort.as_str(), desc), ("plays", true), "Play count starts most first");
        pick_tracks_sort(&mut sort, &mut desc, 2);
        assert_eq!((sort.as_str(), desc), ("released", true), "Release date starts newest first");
        pick_tracks_sort(&mut sort, &mut desc, 3);
        assert_eq!((sort.as_str(), desc), ("name", false), "A–Z starts with A");
        pick_tracks_sort(&mut sort, &mut desc, 9);
        assert_eq!((sort.as_str(), desc), ("name", false), "an unknown option changes nothing");
        assert_eq!(tracks_sort_by("added"), "DateCreated,SortName");
        assert_eq!(tracks_sort_by("plays"), "PlayCount,SortName");
        assert_eq!(tracks_sort_by("released"), "PremiereDate,ProductionYear,SortName");
        assert_eq!(tracks_sort_by("name"), "SortName");
        assert_eq!(tracks_sort_by("???"), "SortName");
    }

    #[test]
    fn tracks_sort_is_saved_and_old_configs_default_to_a_to_z() {
        let old: Config = serde_json::from_str("{}").unwrap();
        assert_eq!((old.tracks_sort.as_str(), old.tracks_sort_desc), ("name", false));
        let mut c = old;
        c.tracks_sort = "plays".into();
        c.tracks_sort_desc = true;
        let back: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!((back.tracks_sort.as_str(), back.tracks_sort_desc), ("plays", true));
    }
}

#[cfg(test)]
mod playlist_order_tests {
    use super::*;

    #[test]
    fn playlist_order_survives_config_reload_and_defaults_to_descending() {
        let mut config: Config = serde_json::from_str("{}").unwrap();
        config.playlist_sort_desc.insert("first".into(), false);
        config.playlist_sort_desc.insert("second".into(), true);
        let saved = serde_json::to_string(&config).unwrap();
        let restored: Config = serde_json::from_str(&saved).unwrap();
        assert!(!restored.playlist_sort_desc["first"]);
        assert!(restored.playlist_sort_desc["second"]);
        assert!(restored.playlist_sort_desc.get("new-playlist").copied().unwrap_or(true));
    }

    #[test]
    fn playlist_order_preserves_or_reverses_the_original_sequence() {
        let original = vec![
            Track { title: "Zulu".into(), id: "z".into(), playlist_item_id: Some("entry-z".into()), ..Default::default() },
            Track { title: "alpha".into(), id: "a".into(), playlist_item_id: Some("entry-a".into()), ..Default::default() },
            Track { title: "Mango".into(), id: "m".into(), playlist_item_id: Some("entry-m".into()), ..Default::default() },
        ];
        let mut tracks = original.clone();
        order_playlist_tracks(&mut tracks, false);
        assert_eq!(tracks, original, "Asc must preserve Jellyfin's sequence, not sort titles");

        order_playlist_tracks(&mut tracks, true);
        let reversed: Vec<_> = original.iter().rev().cloned().collect();
        assert_eq!(tracks, reversed, "Desc must reverse the exact original entries");
        tracks.reverse();
        assert_eq!(tracks, original, "toggling back must restore the original sequence");
    }
}

pub fn fmt_duration(secs: f64) -> String {
    let s = secs.max(0.0).round() as i64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

impl App {
    pub fn new(ui: AppWindow, mini: MiniWindow, paths: Paths, cfg: Config, engine: Engine) -> Rc<App> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(4)
            .thread_keep_alive(Duration::from_secs(2))
            .enable_all()
            .build()
            .expect("tokio runtime");
        let list_models: Vec<Rc<VecModel<TrackRow>>> = (0..LIST_COUNT).map(|_| Rc::new(VecModel::default())).collect();
        let m = || Rc::new(VecModel::<Card>::default());
        let cards = CardModels {
            home_played_playlists: m(),
            home_updated_playlists: m(),
            home_latest: m(),
            home_random: m(),
            home_new: m(),
            home_artists: m(),
            albums: m(),
            artists: m(),
            playlists: m(),
            fav_albums: m(),
            fav_artists: m(),
            search: m(),
            artist_albums: m(),
        };
        let lib = ui.global::<Lib>();
        lib.set_home_played_playlists(ModelRc::from(cards.home_played_playlists.clone()));
        lib.set_home_updated_playlists(ModelRc::from(cards.home_updated_playlists.clone()));
        lib.set_home_latest(ModelRc::from(cards.home_latest.clone()));
        lib.set_home_random(ModelRc::from(cards.home_random.clone()));
        lib.set_home_new(ModelRc::from(cards.home_new.clone()));
        lib.set_home_artists(ModelRc::from(cards.home_artists.clone()));
        lib.set_albums(ModelRc::from(cards.albums.clone()));
        lib.set_artists(ModelRc::from(cards.artists.clone()));
        lib.set_playlists(ModelRc::from(cards.playlists.clone()));
        lib.set_fav_albums(ModelRc::from(cards.fav_albums.clone()));
        lib.set_fav_artists(ModelRc::from(cards.fav_artists.clone()));
        lib.set_search_cards(ModelRc::from(cards.search.clone()));
        lib.set_artist_albums(ModelRc::from(cards.artist_albums.clone()));
        let lm = |i: i32| ModelRc::from(list_models[i as usize].clone());
        lib.set_tracks(lm(L_TRACKS));
        lib.set_detail_tracks(lm(L_DETAIL));
        lib.set_search_tracks(lm(L_SEARCH));
        lib.set_fav_tracks(lm(L_FAV));
        lib.set_history(lm(L_HISTORY));
        lib.set_downloads(lm(L_DOWNLOADS));
        lib.set_queue(lm(L_QUEUE));
        lib.set_artist_tracks(lm(L_ARTIST));
        lib.set_home_top(lm(L_TOP));
        lib.set_home_recent(lm(L_RECENT));
        lib.set_radio_tracks(lm(L_RADIO));
        // The player window shows the same queue.
        lib.set_queue_history(lm(L_QHISTORY));
        mini.global::<Lib>().set_queue(lm(L_QUEUE));
        mini.global::<Lib>().set_queue_history(lm(L_QHISTORY));

        let client = cfg.session.clone().map(Client::new).map(|mut c| {
            c.library = cfg.library.clone();
            c
        });
        let downloads = Downloads::load(&paths);
        Rc::new(App {
            ui,
            mini,
            art_colors_for: RefCell::new(String::new()),
            tray: RefCell::new(None),
            rt,
            cfg: RefCell::new(cfg),
            client: RefCell::new(client),
            engine,
            q: RefCell::new(Queue::default()),
            lists: RefCell::new(vec![Vec::new(); LIST_COUNT]),
            list_models,
            cards,
            playlist_items: RefCell::new(Vec::new()),
            album_items: RefCell::new(Vec::new()),
            album_played: RefCell::new(HashMap::new()),
            images: RefCell::new(HashMap::new()),
            image_order: RefCell::new(VecDeque::new()),
            image_pending: RefCell::new(HashSet::new()),
            image_missing: RefCell::new(HashSet::new()),
            collage_images: RefCell::new(HashMap::new()),
            image_gate: Arc::new(tokio::sync::Semaphore::new(8)),
            history: RefCell::new(vec![Visit::new(Route::Page(0))]),
            history_pos: Cell::new(0),
            page_cache: RefCell::new(VecDeque::new()),
            detail: RefCell::new(Detail::default()),
            downloads: RefCell::new(downloads),
            loaded: RefCell::new(HashSet::new()),
            loading: Cell::new(0),
            media: RefCell::new(None),
            toast_timer: slint::Timer::default(),
            search_timer: slint::Timer::default(),
            tick_timer: slint::Timer::default(),
            shown_queue: RefCell::new((None, Vec::new())),
            radio: RefCell::new(None),
            fm: RefCell::new(None),
            fm_stations: RefCell::new(Vec::new()),
            fm_page_due: Cell::new(i64::MAX),
            tuner: Default::default(),
            focus: Cell::new((false, false)),
            mini_in_front: Cell::new(false),
            library_gen: Cell::new(0),
            search_tracks: RefCell::new(Vec::new()),
            taste_radios: RefCell::new(Vec::new()),
            search_radio: RefCell::new(Vec::new()),
            recent_order: RefCell::new(Vec::new()),
            mine_order: RefCell::new(Vec::new()),
            fresh_visit: Cell::new(true),
            vibe_terms: RefCell::new(None),
            suggestions_gen: Cell::new(0),
            tracks_gen: Cell::new(0),
            remote_task: RefCell::new(None),
            muted_volume: Cell::new(None),
            report_timer: slint::Timer::default(),
            target: RefCell::new(None),
            remote_view: RefCell::new(Default::default()),
            devices: RefCell::new(Vec::new()),
            party_timer: slint::Timer::default(),
            party_open: Cell::new(false),
            party_busy: Cell::new(false),
            party_send: RefCell::new(None),
            party_send_tracks: RefCell::new(Vec::new()),
            party_volume: Cell::new(None),
            party_volume_timer: slint::Timer::default(),
            party_hold: Cell::new(None),
            party_moving: RefCell::new(None),
            party_picks: Cell::new(0),
            party_tuning_view: RefCell::new(None),
            party_sent_at: Cell::new(None),
            party_sent_to: RefCell::new(None),
            party_hold_timer: Default::default(),
            fm_on_way: Cell::new(None),
            party_tuned: RefCell::new(None),
            reports: Default::default(),
            party_played: Cell::new(0.0),
            party_skip_move: Cell::new(None),
            party_move_landed: Cell::new(false),
            party_coming_here: Cell::new(false),
            party_arrive_paused: Cell::new(None),
            party_incoming: RefCell::new(None),
            party_socket: RefCell::new(None),
            party_socket_up: Default::default(),
            remote_queue: RefCell::new((Vec::new(), None)),
            remote_queue_key: RefCell::new(String::new()),
            remote_queue_retries: Cell::new(0),
            remote_queue_indexes: RefCell::new(Vec::new()),
            remote_art: RefCell::new(HashMap::new()),
            remote_artist: RefCell::new(HashMap::new()),
            remote_tracks: RefCell::new(HashMap::new()),
            adopted_key: RefCell::new(String::new()),
            remote_art_pending: RefCell::new(HashSet::new()),
            paths,
        })
    }

    // ------------------------------------------------------------ helpers

    /// Run a `Send` future on the tokio runtime and await it from the UI thread.
    pub fn bg<T: Send + 'static>(&self, fut: impl Future<Output = T> + Send + 'static) -> impl Future<Output = Option<T>> {
        let handle = self.rt.spawn(fut);
        async move { handle.await.ok() }
    }

    /// Spawn UI-thread async work.
    pub fn task<F: Future<Output = ()> + 'static>(self: &Rc<Self>, f: impl FnOnce(Rc<App>) -> F) {
        let _ = slint::spawn_local(f(self.clone()));
    }

    pub fn offline(&self) -> bool {
        self.cfg.borrow().offline
    }

    /// The API client, unless signed out or in offline mode.
    pub fn online(&self) -> Option<Client> {
        if self.offline() {
            return None;
        }
        self.client.borrow().clone()
    }

    pub fn toast(&self, msg: impl Into<SharedString>) {
        self.show_toast(msg.into(), "".into(), false, Duration::from_millis(3200));
    }

    /// A toast with a spinner that stays up until the next toast replaces it
    /// (or 30 s pass, should the work never report back).
    pub fn toast_busy(&self, msg: impl Into<SharedString>, detail: impl Into<SharedString>) {
        self.show_toast(msg.into(), detail.into(), true, Duration::from_secs(30));
    }

    /// Hide a busy toast without a message of its own (e.g. a failure that already said so).
    pub fn toast_clear_busy(&self) {
        let t = self.ui.global::<Toast>();
        if t.get_busy() {
            t.set_busy(false);
            t.set_shown(false);
        }
    }

    fn show_toast(&self, msg: SharedString, detail: SharedString, busy: bool, life: Duration) {
        let t = self.ui.global::<Toast>();
        t.set_text(msg);
        t.set_detail(detail);
        t.set_busy(busy);
        t.set_shown(true);
        let weak = self.ui.as_weak();
        self.toast_timer.start(slint::TimerMode::SingleShot, life, move || {
            if let Some(ui) = weak.upgrade() {
                let t = ui.global::<Toast>();
                t.set_shown(false);
                t.set_busy(false);
            }
        });
    }

    pub fn save(&self) {
        self.cfg.borrow().save(&self.paths);
    }

    fn busy(&self, delta: i32) {
        self.loading.set((self.loading.get() + delta).max(0));
        self.ui.global::<Nav>().set_loading(self.loading.get() > 0);
    }

    /// Await a server call, showing the loading indicator and reporting failures.
    pub async fn fetch<T: Send + 'static>(&self, fut: impl Future<Output = anyhow::Result<T>> + Send + 'static) -> Option<T> {
        self.busy(1);
        let r = self.bg(fut).await;
        self.busy(-1);
        match r {
            Some(Ok(v)) => Some(v),
            Some(Err(e)) => {
                eprintln!("request failed: {e:#}");
                self.toast(format!("Could not reach the server: {}", root_cause(&e)));
                None
            }
            None => None,
        }
    }

    // ------------------------------------------------------------ rows

    pub fn track_row(&self, t: &Track, number: &str, header: &str) -> TrackRow {
        let image = self.images.borrow().get(&t.image_id).cloned();
        TrackRow {
            id: t.id.as_str().into(),
            title: t.title.as_str().into(),
            artist: t.artist.as_str().into(),
            album: t.album.as_str().into(),
            number: number.into(),
            duration: fmt_duration(t.duration).into(),
            image_id: t.image_id.as_str().into(),
            has_image: image.is_some(),
            image: image.unwrap_or_default(),
            favorite: t.favorite,
            download: self.downloads.borrow().state(&t.id),
            header: header.into(),
        }
    }

    pub fn card(&self, i: &Item) -> Card {
        let (kind, subtitle) = match i.kind.as_str() {
            "MusicArtist" => (1, "Artist".to_string()),
            "Playlist" => (
                2,
                match i.child_count {
                    Some(1) => "1 track".to_string(),
                    Some(n) => format!("{n} tracks"),
                    None => "Playlist".to_string(),
                },
            ),
            _ => (0, i.album_artist.clone()),
        };
        let image_id = if kind == 2 || i.image_tags.contains_key("Primary") { i.id.clone() } else { String::new() };
        if kind == 2 {
            self.collage_images.borrow_mut().insert(image_id.clone(), i.etag.clone().unwrap_or_default());
        }
        let image = self.images.borrow().get(&image_id).cloned();
        Card {
            id: i.id.as_str().into(),
            kind,
            title: i.name.as_str().into(),
            subtitle: subtitle.into(),
            image_id: image_id.into(),
            has_image: image.is_some(),
            image: image.unwrap_or_default(),
        }
    }

    pub fn set_cards(&self, model: &Rc<VecModel<Card>>, items: &[Item]) {
        self.replace_cards(model, items.iter().map(|i| self.card(i)).collect());
    }

    /// Set a card model, touching only the cards that changed when the count is the same, so
    /// a page reloading what it already shows (going back to it) neither flashes nor jumps.
    fn replace_cards(&self, model: &Rc<VecModel<Card>>, cards: Vec<Card>) {
        replace_model(model, cards);
    }

    /// `replace_cards` for a track list's rows.
    fn replace_rows(&self, list: i32, rows: Vec<TrackRow>) {
        replace_model(&self.list_models[list as usize], rows);
    }

    /// Replace the contents of a track list. `album_style` numbers the rows
    /// and adds disc headings instead of showing artwork.
    pub fn set_list(&self, list: i32, tracks: Vec<Track>, album_style: bool) {
        let multi_disc = album_style && tracks.iter().any(|t| t.disc > 1);
        let mut last_disc = -1;
        let rows: Vec<TrackRow> = tracks
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let number = if album_style && t.index > 0 { t.index.to_string() } else { (i + 1).to_string() };
                let header = if multi_disc && t.disc != last_disc {
                    last_disc = t.disc;
                    format!("Disc {}", t.disc)
                } else {
                    String::new()
                };
                self.track_row(t, &number, &header)
            })
            .collect();
        self.replace_rows(list, rows);
        self.lists.borrow_mut()[list as usize] = tracks;
    }

    /// Like `set_list` (no album numbering), but keeps the rows already shown and only
    /// changes their contents, so the list's rows (and their covers) are not rebuilt.
    /// Used for the queue lists, which change on every track.
    pub fn update_list(&self, list: i32, tracks: Vec<Track>) {
        let model = &self.list_models[list as usize];
        for (i, t) in tracks.iter().enumerate() {
            let row = self.track_row(t, &(i + 1).to_string(), "");
            if i < model.row_count() {
                if model.row_data(i).as_ref() != Some(&row) {
                    model.set_row_data(i, row);
                }
            } else {
                model.push(row);
            }
        }
        while model.row_count() > tracks.len() {
            model.remove(model.row_count() - 1);
        }
        self.lists.borrow_mut()[list as usize] = tracks;
    }

    /// Fill a list from consecutive sections, each headed by its title ("" for none).
    pub fn set_list_sections(&self, list: i32, sections: Vec<(String, Vec<Track>)>) {
        let mut rows = Vec::new();
        let mut tracks = Vec::new();
        for (title, section) in sections {
            for (i, t) in section.into_iter().enumerate() {
                let header = if i == 0 { title.as_str() } else { "" };
                rows.push(self.track_row(&t, &(tracks.len() + 1).to_string(), header));
                tracks.push(t);
            }
        }
        self.replace_rows(list, rows);
        self.lists.borrow_mut()[list as usize] = tracks;
    }

    /// Drop every copy of a track from a list, keeping section headers in place.
    pub fn remove_from_list(&self, list: i32, id: &str) {
        let model = &self.list_models[list as usize];
        let mut lists = self.lists.borrow_mut();
        let tracks = &mut lists[list as usize];
        let mut i = tracks.len();
        while i > 0 {
            i -= 1;
            if tracks[i].id != id || i >= model.row_count() {
                continue;
            }
            let header = model.row_data(i).map(|r| r.header).unwrap_or_default();
            tracks.remove(i);
            model.remove(i);
            if !header.is_empty() && i < model.row_count() {
                if let Some(mut next) = model.row_data(i) {
                    if next.header.is_empty() {
                        next.header = header;
                        model.set_row_data(i, next);
                    }
                }
            }
        }
    }

    pub fn list_track(&self, list: i32, index: i32) -> Option<Track> {
        self.lists.borrow().get(list as usize)?.get(index as usize).cloned()
    }

    /// Apply `f` to every visible copy of a track (rows in all lists).
    pub fn update_track_everywhere(&self, id: &str, f: impl Fn(&mut Track)) {
        let mut lists = self.lists.borrow_mut();
        for (li, list) in lists.iter_mut().enumerate() {
            for (i, t) in list.iter_mut().enumerate() {
                if t.id == id {
                    f(t);
                    if let Some(mut row) = self.list_models[li].row_data(i) {
                        row.favorite = t.favorite;
                        row.download = self.downloads.borrow().state(&t.id);
                        self.list_models[li].set_row_data(i, row);
                    }
                }
            }
        }
        drop(lists);
        let mut q = self.q.borrow_mut();
        for t in q.tracks.iter_mut() {
            if t.id == id {
                f(t);
            }
        }
        if let Some(orig) = q.original.as_mut() {
            for t in orig.iter_mut() {
                if t.id == id {
                    f(t);
                }
            }
        }
    }

    // ------------------------------------------------------------ artwork

    fn image_path(&self, id: &str) -> std::path::PathBuf {
        self.paths.images.join(format!("{id}.img"))
    }

    pub fn image_file_url(&self, id: &str) -> Option<String> {
        let p = self.image_path(id);
        p.exists().then(|| format!("file://{}", p.display()))
    }

    pub fn need_image(self: &Rc<Self>, id: String) {
        if id.is_empty() {
            return;
        }
        if let Some(img) = self.images.borrow().get(&id).cloned() {
            self.apply_image(&id, Some(img));
            return;
        }
        if self.image_missing.borrow().contains(&id) || !self.image_pending.borrow_mut().insert(id.clone()) {
            return;
        }
        let client = self.online();
        let gate = self.image_gate.clone();
        let mosaic_etag = self.collage_images.borrow().get(&id).cloned();
        if let Some(etag) = mosaic_etag {
            self.need_mosaic(id, etag, client, gate);
            return;
        }
        let path = self.image_path(&id);
        self.task(|app| async move {
            let key = id.clone();
            let pixels = app
                .bg(async move {
                    let bytes = match tokio::fs::read(&path).await {
                        Ok(b) => b,
                        Err(_) => {
                            let client = client?;
                            let _permit = gate.acquire().await.ok()?;
                            let b = client.image_bytes(&id, IMAGE_SIZE).await.ok()?;
                            let _ = tokio::fs::write(&path, &b).await;
                            b
                        }
                    };
                    tokio::task::spawn_blocking(move || {
                        let mut img = image::load_from_memory(&bytes).ok()?.into_rgba8();
                        // Covers are shown square everywhere; store the squared copy so
                        // the desktop's media controls (which read the file) match.
                        if let Some(square) = crate::artwork::squared(&img, false) {
                            img = square;
                            let mut jpeg = Vec::new();
                            let rgb = image::DynamicImage::ImageRgba8(img.clone()).into_rgb8();
                            if image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90).encode_image(&rgb).is_ok() {
                                let _ = std::fs::write(&path, jpeg);
                            }
                        }
                        Some(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(img.as_raw(), img.width(), img.height()))
                    })
                    .await
                    .ok()?
                })
                .await
                .flatten();
            app.image_loaded(key, pixels);
        });
    }

    /// Build (or load the cached) playlist cover from its tracks' covers.
    fn need_mosaic(self: &Rc<Self>, id: String, etag: String, client: Option<Client>, gate: Arc<tokio::sync::Semaphore>) {
        // The etag changes with the playlist, so an edited playlist gets a new cover.
        let tag: String = etag.chars().filter(|c| c.is_ascii_alphanumeric()).take(16).collect();
        let path = self.paths.images.join(format!("{id}-{tag}.mosaic"));
        let images = self.paths.images.clone();
        self.task(|app| async move {
            let key = id.clone();
            let pixels = app
                .bg(async move {
                    if let Ok(bytes) = tokio::fs::read(&path).await {
                        return decode_pixels(bytes).await;
                    }
                    let client = client?;
                    let ids = client.playlist_cover_ids(&id).await.ok()?;
                    let mut covers = Vec::new();
                    for cover in ids {
                        let file = images.join(format!("{cover}.img"));
                        let bytes = match tokio::fs::read(&file).await {
                            Ok(b) => b,
                            Err(_) => {
                                let _permit = gate.acquire().await.ok()?;
                                let Ok(b) = client.image_bytes(&cover, IMAGE_SIZE).await else { continue };
                                let _ = tokio::fs::write(&file, &b).await;
                                b
                            }
                        };
                        covers.push(bytes);
                    }
                    let jpeg = tokio::task::spawn_blocking(move || {
                        let covers: Vec<_> = covers.iter().filter_map(|b| image::load_from_memory(b).ok()).map(|i| i.into_rgba8()).collect();
                        let img = crate::artwork::mosaic(&covers, IMAGE_SIZE)?;
                        let mut jpeg = Vec::new();
                        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90)
                            .encode_image(&image::DynamicImage::ImageRgba8(img).into_rgb8())
                            .ok()?;
                        Some(jpeg)
                    })
                    .await
                    .ok()??;
                    let _ = tokio::fs::write(&path, &jpeg).await;
                    decode_pixels(jpeg).await
                })
                .await
                .flatten();
            app.image_loaded(key, pixels);
        });
    }

    fn image_loaded(&self, key: String, pixels: Option<SharedPixelBuffer<Rgba8Pixel>>) {
        self.image_pending.borrow_mut().remove(&key);
        if pixels.is_none() && !self.offline() {
            self.image_missing.borrow_mut().insert(key.clone());
        }
        let Some(px) = pixels else { return };
        let img = Image::from_rgba8(px);
        self.images.borrow_mut().insert(key.clone(), img.clone());
        self.apply_image(&key, Some(img));
        // Bound memory use: forget the least recently loaded covers.
        let evicted = {
            let mut order = self.image_order.borrow_mut();
            order.push_back(key);
            (order.len() > IMAGE_MEMORY_LIMIT).then(|| order.pop_front()).flatten()
        };
        if let Some(old) = evicted {
            self.images.borrow_mut().remove(&old);
            self.apply_image(&old, None);
        }
    }

    /// Put a freshly loaded cover into (or evict it from) every row that shows it.
    fn apply_image(&self, id: &str, img: Option<Image>) {
        let want = img.is_some();
        self.station_image(id, want);
        if self.fm_stations.borrow().iter().any(|s| s.on_air.first().is_some_and(|o| o.track.image_id == id)) {
            self.refresh_fm_live();
        }
        for model in self.cards.all() {
            for i in 0..model.row_count() {
                if let Some(mut c) = model.row_data(i) {
                    if c.image_id == id && c.has_image != want {
                        c.has_image = want;
                        c.image = img.clone().unwrap_or_default();
                        model.set_row_data(i, c);
                    }
                }
            }
        }
        // Track lists can be huge, so find matches in the plain data first.
        let lists = self.lists.borrow();
        for (li, list) in lists.iter().enumerate() {
            let model = &self.list_models[li];
            for (i, t) in list.iter().enumerate() {
                if t.image_id != id {
                    continue;
                }
                if let Some(mut r) = model.row_data(i) {
                    if r.has_image != want {
                        r.has_image = want;
                        r.image = img.clone().unwrap_or_default();
                        model.set_row_data(i, r);
                    }
                }
            }
        }
        drop(lists);
        let Some(img) = img else { return };
        let lib = self.ui.global::<Lib>();
        let mut d = lib.get_detail();
        if d.image_id == id && !d.has_image {
            d.has_image = true;
            d.image = img.clone();
            lib.set_detail(d);
        }
        // The cover on the player bar: the followed device's track, or this computer's.
        let current = if self.target.borrow().is_some() {
            self.remote_image_id()
        } else {
            self.q.borrow().current().map(|t| t.image_id.clone())
        };
        if current.as_deref() == Some(id) {
            self.each_player(|p| {
                p.set_art(img.clone());
                p.set_has_art(true);
            });
            self.set_art_colors(id, Some(&img));
            self.publish_metadata();
        }
    }

    // ------------------------------------------------------------ navigation

    pub fn route(&self) -> Route {
        self.history.borrow()[self.history_pos.get()].route.clone()
    }

    /// Start the history over at `route` (sign-in, offline).
    pub fn reset_history(self: &Rc<Self>, route: Route) {
        *self.history.borrow_mut() = vec![Visit::new(route)];
        self.history_pos.set(0);
        self.page_cache.borrow_mut().clear();
        self.fresh_visit.set(true);
        self.enter();
    }

    pub fn navigate(self: &Rc<Self>, route: Route) {
        {
            let pos = self.history_pos.get();
            if self.history.borrow()[pos].route == route {
                self.show();
                return;
            }
            // Typing in the search box refines the current search instead of piling up history;
            // the new results start at the top.
            if matches!((&self.history.borrow()[pos].route, &route), (Route::Search(_), Route::Search(_))) {
                self.history.borrow_mut()[pos] = Visit::new(route);
            } else {
                self.leave();
                let mut h = self.history.borrow_mut();
                h.truncate(pos + 1);
                h.push(Visit::new(route));
                self.fresh_visit.set(true);
                if h.len() > 100 {
                    h.remove(0);
                }
                self.history_pos.set(h.len() - 1);
            }
        }
        self.enter();
        self.show();
    }

    pub fn go_back(self: &Rc<Self>) {
        if self.history_pos.get() > 0 {
            self.leave();
            self.history_pos.set(self.history_pos.get() - 1);
            self.enter();
            self.show();
        }
    }

    pub fn go_forward(self: &Rc<Self>) {
        if self.history_pos.get() + 1 < self.history.borrow().len() {
            self.leave();
            self.history_pos.set(self.history_pos.get() + 1);
            self.enter();
            self.show();
        }
    }

    /// Remember how the page on screen looks before showing another: its scroll positions and
    /// tab in its history entry, and a detail page's contents for going back to it.
    fn leave(&self) {
        let nav = self.ui.global::<Nav>();
        let pos = self.history_pos.get();
        let route = {
            let mut h = self.history.borrow_mut();
            let v = &mut h[pos];
            v.scroll = nav.get_scroll_y();
            v.scroll2 = nav.get_scroll_y2();
            v.row = nav.get_scroll_row();
            v.within = nav.get_scroll_within();
            v.shelves = nav.get_shelf_x().iter().collect();
            v.shelves.resize(SHELF_SLOTS, 0.0);
            v.tab = nav.get_fav_tab();
            v.route.clone()
        };
        let list = match &route {
            Route::Album(_) | Route::Playlist(_) => L_DETAIL,
            Route::Artist(_) => L_ARTIST,
            Route::Similar(..) => L_TOP,
            _ => return,
        };
        let lib = self.ui.global::<Lib>();
        let snapshot = PageSnapshot {
            detail: lib.get_detail(),
            meta: lib.get_detail_meta(),
            overview: lib.get_detail_overview(),
            favorite: lib.get_detail_favorite(),
            artist_id: self.detail.borrow().artist_id.clone(),
            list,
            rows: self.list_models[list as usize].iter().collect(),
            tracks: self.lists.borrow()[list as usize].clone(),
            cards: if list == L_ARTIST { self.cards.artist_albums.iter().collect() } else { Vec::new() },
        };
        let mut cache = self.page_cache.borrow_mut();
        cache.retain(|(r, _)| *r != route);
        cache.push_back((route, snapshot));
        while cache.len() > PAGE_CACHE {
            cache.pop_front();
        }
    }

    /// Hand the page about to show its remembered scroll positions and tab; its scrollers
    /// restore them once their content is laid out.
    fn enter(&self) {
        let nav = self.ui.global::<Nav>();
        let v = self.history.borrow()[self.history_pos.get()].clone();
        nav.set_scroll_y(v.scroll);
        nav.set_scroll_y2(v.scroll2);
        nav.set_scroll_row(v.row);
        nav.set_scroll_within(v.within);
        nav.set_shelf_x(ModelRc::from(Rc::new(VecModel::from(v.shelves))));
        nav.set_fav_tab(v.tab);
        nav.set_restore(nav.get_restore().wrapping_add(1));
    }

    /// Put back what a detail page showed when it was left (true), if it is remembered.
    fn restore_page(&self, route: &Route) -> bool {
        let Some(s) = self.page_cache.borrow().iter().find(|(r, _)| r == route).map(|(_, s)| s.clone()) else {
            return false;
        };
        let lib = self.ui.global::<Lib>();
        if !matches!(route, Route::Similar(..)) {
            lib.set_detail(s.detail);
            lib.set_detail_meta(s.meta);
            lib.set_detail_overview(s.overview);
            lib.set_detail_favorite(s.favorite);
            *self.detail.borrow_mut() = Detail { artist_id: s.artist_id, favorite: s.favorite };
        }
        if s.list == L_ARTIST {
            self.replace_cards(&self.cards.artist_albums, s.cards);
        }
        self.replace_rows(s.list, s.rows);
        self.lists.borrow_mut()[s.list as usize] = s.tracks;
        true
    }

    /// Display the current route and load whatever it needs.
    pub fn show(self: &Rc<Self>) {
        let route = self.route();
        if matches!(route, Route::Page(0) | Route::Page(15)) {
            self.sync_radios();
        }
        // Radios keep the order they had when the page was opened: they reorder when it is
        // opened anew or refreshed, not when one is played or on coming back to the page.
        let fresh = self.fresh_visit.replace(false);
        if (route == Route::Page(0) && fresh) || self.recent_order.borrow().is_empty() {
            *self.recent_order.borrow_mut() = self.saved_radios().iter().take(RECENT_RADIOS).map(crate::radios::ui_key).collect();
        }
        if route == Route::Page(15) && fresh {
            *self.mine_order.borrow_mut() = self.saved_radios().iter().filter(|s| s.mine).map(crate::radios::ui_key).collect();
        }
        self.refresh_radios();
        let nav = self.ui.global::<Nav>();
        nav.set_can_back(self.history_pos.get() > 0);
        nav.set_can_forward(self.history_pos.get() + 1 < self.history.borrow().len());
        let page = match &route {
            Route::Page(p) => *p,
            Route::Search(_) => 8,
            Route::Album(_) => 9,
            Route::Artist(_) => 10,
            Route::Playlist(_) => 11,
            Route::Similar(..) => 14,
        };
        match &route {
            Route::Search(q) => {
                if nav.get_query() != q.as_str() {
                    nav.set_query(q.as_str().into());
                }
            }
            _ => {
                if !nav.get_query().is_empty() {
                    nav.set_query("".into());
                }
            }
        }
        let restored = self.restore_page(&route);
        match route {
            Route::Page(0) => self.load_home(),
            Route::Page(1) => {
                self.show_albums_sort();
                self.refresh_albums();
                self.load_albums();
            }
            Route::Page(2) => self.load_artists(),
            Route::Page(3) => {
                self.show_tracks_sort();
                self.load_tracks();
            }
            Route::Page(4) => {
                self.show_playlists_sort();
                self.refresh_playlist_shelves();
                self.load_playlists();
            }
            Route::Page(5) => self.load_favorites(),
            Route::Page(6) => self.load_history(),
            Route::Page(7) => self.refresh_downloads(),
            Route::Page(12) => self.refresh_cache_info(),
            Route::Page(15) => self.load_radio(),
            Route::Page(P_FM) => self.load_fm(),
            Route::Page(_) => {}
            Route::Search(q) => self.load_search(q),
            Route::Album(id) => self.load_detail(id, false),
            Route::Playlist(id) => self.load_detail(id, true),
            Route::Artist(id) => self.load_artist(id),
            Route::Similar(id, _) => {
                if !restored {
                    self.set_list(L_TOP, Vec::new(), false);
                }
                self.load_similar(id)
            }
        }
        nav.set_page(page);
        self.tuner_sync(false);
    }

    // ------------------------------------------------------------ library pages

    pub fn load_home(self: &Rc<Self>) {
        let Some(c) = self.online() else { return };
        if !self.loaded.borrow_mut().insert(0) {
            return;
        }
        self.load_playlists();
        // Home lists the radio stations too.
        if c.medu() {
            self.load_fm();
        }
        // Until each shelf has its answer, an empty one shows its outline.
        self.ui.global::<Lib>().set_home_loading(true);
        self.task(|app| async move {
            app.load_suggestions();
            let (c1, c2, c4, c5) = (c.clone(), c.clone(), c.clone(), c.clone());
            let latest = app.fetch(async move { c1.latest_albums(24).await });
            let random = app.bg(async move { c2.random_albums(24).await });
            let new = app.bg(async move { c4.new_releases(24).await });
            let artists = app.bg(async move { c5.new_artists(24).await });
            match latest.await {
                Some(items) => app.set_cards(&app.cards.home_latest, &items),
                None => {
                    app.loaded.borrow_mut().remove(&0);
                }
            }
            if let Some(Ok(items)) = new.await {
                app.set_cards(&app.cards.home_new, &items);
            }
            if let Some(Ok(items)) = random.await {
                app.set_cards(&app.cards.home_random, &items);
            }
            if let Some(Ok(items)) = artists.await {
                app.set_cards(&app.cards.home_artists, &items);
            }
            app.ui.global::<Lib>().set_home_loading(false);
        });
    }

    /// The Home shelf of suggested tracks: "For you" from a MĒDU Server, else Jellyfin's.
    pub fn load_suggestions(self: &Rc<Self>) {
        let Some(c) = self.online() else { return };
        let generation = self.suggestions_gen.get() + 1;
        self.suggestions_gen.set(generation);
        self.ui.global::<Lib>().set_suggestions_loading(true);
        self.task(|app| async move {
            let result = app
                .bg(async move {
                    if c.medu() {
                        match c.for_you(12).await {
                            Ok(p) if !p.tracks.is_empty() => return Ok((p.tracks, true)),
                            Ok(_) => {}
                            Err(e) => eprintln!("MĒDU Server: For you failed: {e:#}"),
                        }
                    }
                    c.suggestions(12).await.map(|t| (t, false))
                })
                .await;
            if app.suggestions_gen.get() != generation {
                return;
            }
            app.ui.global::<Lib>().set_suggestions_loading(false);
            if let Some(Ok((tracks, for_you))) = result {
                app.ui.global::<Lib>().set_suggestions_title(if for_you { "For you" } else { "Suggestions" }.into());
                app.set_list(L_RECENT, tracks, false);
            }
        });
    }

    pub fn load_similar(self: &Rc<Self>, id: String) {
        let Some(c) = self.online() else { return };
        self.task(|app| async move {
            let id2 = id.clone();
            let result = app
                .fetch(async move {
                    if c.medu() {
                        match c.similar(&id2, 50).await {
                            Ok(p) if !p.tracks.is_empty() => {
                                let by_sound = p.by_sound();
                                return Ok((p.tracks, Some(by_sound)));
                            }
                            Ok(_) => {}
                            Err(e) => eprintln!("MĒDU Server: similar failed: {e:#}"),
                        }
                    }
                    c.instant_mix(&id2).await.map(|t| (t, None))
                })
                .await;
            let Some((tracks, by_sound)) = result else { return };
            let Route::Similar(i, title) = app.route() else { return };
            if i != id {
                return;
            }
            let header = match by_sound {
                Some(true) => format!("Sounds like “{title}”"),
                Some(false) => format!("Same genre as “{title}”"),
                None => String::new(),
            };
            app.set_list_sections(L_TOP, vec![(header, tracks)]);
        });
    }

    /// The Radio page: songs to start a radio from, picked from your taste,
    /// favourites and recent plays. Refresh deals a new set.
    pub fn load_radio(self: &Rc<Self>) {
        let Some(c) = self.online() else { return };
        if !self.loaded.borrow_mut().insert(15) {
            return;
        }
        self.load_taste();
        self.load_station_covers(self.saved_radios());
        self.task(|app| async move {
            let result = app
                .fetch(async move {
                    use rand::seq::SliceRandom;
                    let picks = async {
                        if c.medu() {
                            if let Ok(p) = c.for_you(12).await {
                                if !p.tracks.is_empty() {
                                    return p.tracks;
                                }
                            }
                        }
                        c.suggestions(12).await.unwrap_or_default()
                    };
                    let favorites = async { c.favorite_items("Audio").await.map(|i| i.iter().map(Track::from).collect::<Vec<_>>()).unwrap_or_default() };
                    let recent = c.recently_played(40);
                    let (picks, mut favorites, recent) = tokio::join!(picks, favorites, recent);
                    let mut recent = recent?;
                    let mut rng = rand::thread_rng();
                    favorites.shuffle(&mut rng);
                    recent.shuffle(&mut rng);
                    anyhow::Ok(radio_sections(c.medu(), picks, favorites, recent))
                })
                .await;
            match result {
                Some(sections) => app.set_list_sections(L_RADIO, sections),
                None => {
                    app.loaded.borrow_mut().remove(&15);
                }
            }
        });
    }

    /// Ask the server whether it is a MĒDU Server and refresh what depends on it.
    pub fn probe_medu(self: &Rc<Self>) {
        let Some(c) = self.online() else { return };
        self.task(|app| async move {
            let c2 = c.clone();
            let answer = app.bg(async move { c2.medu_probe().await }).await.flatten();
            // The client may have been replaced (sign-out, new sign-in) meanwhile.
            let current = || app.client.borrow().as_ref().map(|x| std::sync::Arc::ptr_eq(&x.medu, &c.medu)).unwrap_or(false);
            if !current() {
                return;
            }
            let Some(found) = answer else {
                // No answer yet (it is down, slow or restarting): asked again until there is one,
                // or Party, radio and mixes would be off until MĒDU is started again.
                app.bg(async { tokio::time::sleep(std::time::Duration::from_secs(3)).await }).await;
                if current() {
                    app.probe_medu();
                }
                return;
            };
            let prefs = app.ui.global::<Prefs>();
            let changed = prefs.get_medu_server() != found;
            prefs.set_medu_server(found);
            if changed {
                // Settings lists Recent Mixes only with a MĒDU Server.
                app.sync_dashboard();
            }
            app.party_schedule();
            if found {
                app.party_refresh();
                app.sync_playlist_activity();
                app.sync_radios();
                // On a station since the last run: its frequency (for the needle, and for
                // other devices) comes with the station list, which isn't loaded otherwise.
                if app.fm.borrow().is_some() {
                    app.load_fm();
                }
            }
            if changed && app.loaded.borrow().contains(&0) {
                app.load_suggestions();
            }
        });
    }

    /// Reload whatever the current page shows.
    pub fn refresh(self: &Rc<Self>) {
        if let Route::Page(p) = self.route() {
            self.loaded.borrow_mut().remove(&p);
        }
        self.fresh_visit.set(true);
        self.show();
    }

    pub fn load_albums(self: &Rc<Self>) {
        let Some(c) = self.online() else { return };
        // Play dates change as music plays, so they are fetched on every visit.
        self.load_album_played();
        if !self.loaded.borrow_mut().insert(1) {
            return;
        }
        self.task(|app| async move {
            match app.fetch(async move { c.albums().await }).await {
                Some(items) => {
                    *app.album_items.borrow_mut() = items;
                    app.refresh_albums();
                }
                None => {
                    app.loaded.borrow_mut().remove(&1);
                }
            }
        });
    }

    /// When each album was last played, for the Albums page's Recently played sort.
    fn load_album_played(self: &Rc<Self>) {
        let Some(c) = self.online() else { return };
        self.task(|app| async move {
            let Some(Ok(played)) = app.bg(async move { c.album_last_played().await }).await else { return };
            let played: HashMap<String, u64> = played.into_iter().map(|(id, date)| (id, server_time(Some(&date)))).collect();
            if *app.album_played.borrow() != played {
                *app.album_played.borrow_mut() = played;
                app.refresh_albums();
            }
        });
    }

    pub fn load_artists(self: &Rc<Self>) {
        let Some(c) = self.online() else { return };
        if !self.loaded.borrow_mut().insert(2) {
            return;
        }
        self.task(|app| async move {
            match app.fetch(async move { c.artists().await }).await {
                Some(items) => app.set_cards(&app.cards.artists, &items),
                None => {
                    app.loaded.borrow_mut().remove(&2);
                }
            }
        });
    }

    pub fn load_tracks(self: &Rc<Self>) {
        let Some(c) = self.online() else { return };
        if !self.loaded.borrow_mut().insert(3) {
            return;
        }
        let generation = self.tracks_gen.get() + 1;
        self.tracks_gen.set(generation);
        let (sort_by, descending) = {
            let cfg = self.cfg.borrow();
            (tracks_sort_by(&cfg.tracks_sort), cfg.tracks_sort_desc)
        };
        self.task(move |app| async move {
            let lib = app.ui.global::<Lib>();
            app.set_list(L_TRACKS, Vec::new(), false);
            lib.set_tracks_status("".into());
            let page = 1000usize;
            loop {
                let start = app.lists.borrow()[L_TRACKS as usize].len();
                let c2 = c.clone();
                let result = app.fetch(async move { c2.tracks_page(start, page, sort_by, descending).await }).await;
                // Another order was picked meanwhile: that load owns the list now.
                if app.tracks_gen.get() != generation {
                    return;
                }
                let Some((tracks, total)) = result else {
                    if start == 0 {
                        app.loaded.borrow_mut().remove(&3);
                    }
                    break;
                };
                let n = tracks.len();
                let model = &app.list_models[L_TRACKS as usize];
                for (i, t) in tracks.iter().enumerate() {
                    model.push(app.track_row(t, &(start + i + 1).to_string(), ""));
                }
                app.lists.borrow_mut()[L_TRACKS as usize].extend(tracks);
                let have = start + n;
                lib.set_tracks_status(if (have as i64) < total { format!("{have} of {total} tracks").into() } else { format!("{have} tracks").into() });
                if n < page || have as i64 >= total {
                    break;
                }
            }
        });
    }

    pub fn load_playlists(self: &Rc<Self>) {
        let Some(c) = self.online() else { return };
        let scope = self.playlist_scope();
        let library = self.cfg.borrow().library.clone();
        self.task(|app| async move {
            if let Some(items) = app.fetch(async move { c.playlists().await }).await {
                // Signed in again, or another library picked, meanwhile.
                if app.playlist_scope() != scope || app.cfg.borrow().library != library {
                    return;
                }
                {
                    let mut cfg = app.cfg.borrow_mut();
                    let activity = cfg.playlist_activity.entry(scope).or_default();
                    let now = activity_time();
                    for item in &items {
                        if let Some(etag) = &item.etag {
                            let entry = activity.entry(item.id.clone()).or_default();
                            if !entry.etag.is_empty() && entry.etag != *etag {
                                entry.last_updated = now;
                            }
                            entry.etag = etag.clone();
                        }
                    }
                }
                let names: Vec<NamedId> = items
                    .iter()
                    .map(|i| NamedId { id: i.id.as_str().into(), name: i.name.as_str().into() })
                    .collect();
                app.ui.global::<Lib>().set_playlist_names(ModelRc::from(Rc::new(VecModel::from(names))));
                *app.playlist_items.borrow_mut() = items;
                app.refresh_playlist_shelves();
                app.save();
                app.sync_playlist_activity();
            }
        });
    }

    /// With a MĒDU Server, merge the playlist activity of the user's other devices into
    /// the local copy (which the shelves already show) and send up what the server lacks:
    /// on first connect that is the whole local history. Plain Jellyfin: nothing to do.
    // ------------------------------------------------------------ radios

    fn station_row(&self, s: &crate::config::SavedStation) -> crate::Station {
        let (tint, deep) = crate::radios::colors(&s.key);
        let image = self.images.borrow().get(&s.image_id).cloned();
        crate::Station {
            image_id: s.image_id.clone().into(),
            has_image: image.is_some(),
            image: image.unwrap_or_default(),
            key: crate::radios::ui_key(s).into(),
            title: s.title.clone().into(),
            subtitle: crate::radios::subtitle(s).into(),
            tags: ModelRc::from(Rc::new(VecModel::from(s.tags.iter().map(|t| SharedString::from(t.as_str())).collect::<Vec<_>>()))),
            tint,
            deep,
            mine: s.mine,
        }
    }

    fn station_model(&self, list: &[crate::config::SavedStation]) -> ModelRc<crate::Station> {
        ModelRc::from(Rc::new(VecModel::from(list.iter().map(|s| self.station_row(s)).collect::<Vec<_>>())))
    }

    /// A cover arrived: put it on the radios that show it.
    fn station_image(&self, id: &str, want: bool) {
        let lib = self.ui.global::<Lib>();
        for model in [lib.get_my_radios(), lib.get_recent_radios(), lib.get_taste_radios(), lib.get_search_radio()] {
            if model.iter().any(|s| s.image_id == id && s.has_image != want) {
                self.refresh_radios();
                return;
            }
        }
    }

    /// Radios played here or on the user's other devices, newest first (not removed ones):
    /// the selected library's, or with All Libraries every one.
    pub fn saved_radios(&self) -> Vec<crate::config::SavedStation> {
        let scope = self.playlist_scope();
        let cfg = self.cfg.borrow();
        let selected = cfg.library.as_deref();
        cfg.radios.get(&scope).map(|l| l.iter().filter(|s| crate::radios::visible_in(s, selected)).cloned().collect()).unwrap_or_default()
    }

    /// Share radios with the user's other devices through the MĒDU Server (like playlist
    /// activity): send ours, keep the merge. An older server without it: they stay local.
    pub fn sync_radios(self: &Rc<Self>) {
        let Some(c) = self.online() else { return };
        if !c.medu() {
            return;
        }
        let scope = self.playlist_scope();
        let ours = self.cfg.borrow().radios.get(&scope).cloned().unwrap_or_default();
        self.task(|app| async move {
            match app.bg(async move { c.record_radios(&ours).await }).await {
                Some(Ok(merged)) if app.playlist_scope() == scope => {
                    let changed = {
                        let mut cfg = app.cfg.borrow_mut();
                        let list = cfg.radios.entry(scope).or_default();
                        let before = list.clone();
                        crate::radios::merge(list, merged);
                        *list != before
                    };
                    if changed {
                        app.save();
                        // Home's order is kept while it's open; a new radio from elsewhere joins.
                        if app.route() == Route::Page(0) {
                            *app.recent_order.borrow_mut() = app.saved_radios().iter().take(RECENT_RADIOS).map(crate::radios::ui_key).collect();
                        }
                        app.refresh_radios();
                    }
                }
                Some(Err(e)) => eprintln!("MĒDU Server: radio sync failed: {e:#}"),
                _ => {}
            }
        });
    }

    /// My radios (made from a search), Home's Recent radios, Your radios and the search's radio.
    pub fn refresh_radios(&self) {
        let medu = self.ui.global::<Prefs>().get_medu_server();
        let saved = if medu { self.saved_radios() } else { Vec::new() };
        let lib = self.ui.global::<Lib>();
        let mut mine: Vec<_> = saved.iter().filter(|s| s.mine).cloned().collect();
        keep_order(&mut mine, &mut self.mine_order.borrow_mut());
        lib.set_my_radios(self.station_model(&mine));
        let order = self.recent_order.borrow().clone();
        let recent: Vec<_> = order.iter().filter_map(|k| saved.iter().find(|s| crate::radios::is_ui_key(s, k)).cloned()).collect();
        lib.set_recent_radios(self.station_model(&recent));
        let taste = if medu { self.taste_radios.borrow().clone() } else { Vec::new() };
        lib.set_taste_radios(self.station_model(&taste));
        let search: Vec<_> = if medu { self.search_radio.borrow().clone() } else { Vec::new() };
        lib.set_search_radio(self.station_model(&search));
    }

    /// Fetch Your radios: what the server says this listener is into.
    pub fn load_taste(self: &Rc<Self>) {
        let Some(c) = self.online() else { return };
        if !c.medu() {
            return;
        }
        let scope = self.playlist_scope();
        let library = self.cfg.borrow().library.clone();
        self.task(|app| async move {
            match app.bg(async move { c.taste().await }).await {
                Some(Ok(pills)) if app.playlist_scope() == scope && app.cfg.borrow().library == library => {
                    let mut stations: Vec<_> = pills.iter().map(crate::radios::from_pill).collect();
                    // Keep covers already found, so a reload doesn't flash.
                    for s in stations.iter_mut().filter(|s| s.image_id.is_empty()) {
                        if let Some(old) = app.taste_radios.borrow().iter().find(|o| o.key == s.key) {
                            s.image_id = old.image_id.clone();
                        }
                    }
                    *app.taste_radios.borrow_mut() = stations.clone();
                    app.refresh_radios();
                    app.load_station_covers(stations);
                }
                Some(Err(e)) => eprintln!("MĒDU Server: taste failed: {e:#}"),
                _ => {}
            }
        });
    }

    /// A sound radio's cover is its best match's: ask the server for that one song.
    fn load_station_covers(self: &Rc<Self>, stations: Vec<crate::config::SavedStation>) {
        let Some(c) = self.online() else { return };
        for s in stations.into_iter().filter(|s| s.kind == "vibe" && s.image_id.is_empty()) {
            let c = c.clone();
            self.task(|app| async move {
                let (q, steer) = (s.query.clone(), s.steering.clone());
                let Some(Ok(picks)) = app.bg(async move { c.vibe_steered(&q, &steer, 1).await }).await else { return };
                let Some(image) = picks.tracks.first().map(|t| t.image_id.clone()).filter(|i| !i.is_empty()) else { return };
                for list in [&app.taste_radios, &app.search_radio] {
                    if let Some(t) = list.borrow_mut().iter_mut().find(|t| t.key == s.key && t.image_id.is_empty()) {
                        t.image_id = image.clone();
                    }
                }
                if app.saved_radios().iter().any(|t| t.key == s.key && t.image_id.is_empty()) {
                    app.set_station_cover(&s, &image);
                }
                app.refresh_radios();
            });
        }
    }

    /// Beside a search's own radio, matching ones: its artists, related sounds, ones you'd like.
    fn offer_search_radios(self: &Rc<Self>, query: &str, artists: Vec<(String, String)>) {
        if self.search_radio.borrow().is_empty() {
            return;
        }
        let Some(c) = self.online() else { return };
        let query = query.to_string();
        self.task(|app| async move {
            if app.vibe_terms.borrow().is_none() {
                let c = c.clone();
                if let Some(Ok(terms)) = app.bg(async move { c.vibe_terms().await }).await {
                    *app.vibe_terms.borrow_mut() = Some(terms);
                }
            }
            if app.route() != Route::Search(query.clone()) {
                return;
            }
            let vocab = app.vibe_terms.borrow().clone().unwrap_or_default();
            let alts = crate::radios::alternatives(&query, &artists, &vocab, &app.taste_radios.borrow(), 5);
            {
                let mut list = app.search_radio.borrow_mut();
                list.truncate(1);
                list.extend(alts.iter().cloned());
            }
            app.refresh_radios();
            app.load_station_covers(alts);
        });
    }

    /// The radio just started: its cover is the first song's. A radio not saved yet (Your
    /// radios, a search's) gives it to the shown saved radio with the same key.
    pub fn set_station_cover(self: &Rc<Self>, station: &crate::config::SavedStation, image_id: &str) {
        if image_id.is_empty() {
            return;
        }
        let key = station.key.as_str();
        {
            let scope = self.playlist_scope();
            let mut cfg = self.cfg.borrow_mut();
            let selected = cfg.library.clone();
            let matches = |s: &crate::config::SavedStation| {
                crate::radios::same(s, station) || (station.library_id.is_none() && s.key == key && crate::radios::visible_in(s, selected.as_deref()))
            };
            if let Some(s) = cfg.radios.get_mut(&scope).and_then(|l| l.iter_mut().find(|s| matches(s))) {
                s.image_id = image_id.into();
            }
        }
        if let Some(s) = self.search_radio.borrow_mut().iter_mut().find(|s| s.key == key) {
            s.image_id = image_id.into();
        }
        self.save();
        self.refresh_radios();
        // Other devices get the cover too.
        self.sync_radios();
    }

    /// The radio the pages call `ui_key`. One not saved yet is made in the selected library.
    fn find_station(&self, ui_key: &str) -> Option<crate::config::SavedStation> {
        let search = self.search_radio.borrow().clone();
        let mut station = search
            .into_iter()
            .chain(self.saved_radios())
            .chain(self.taste_radios.borrow().iter().cloned())
            .find(|s| crate::radios::is_ui_key(s, ui_key))?;
        let saved = self.saved_radios().iter().any(|s| crate::radios::same(s, &station));
        if !saved && station.library_id.is_none() {
            station.library_id = Some(self.cfg.borrow().library.clone().unwrap_or_default());
        }
        Some(station)
    }

    /// Play a radio and keep it in My radios / Recent radios.
    pub fn play_station(self: &Rc<Self>, key: &str) {
        let Some(station) = self.find_station(key) else { return };
        self.remember_station(&station);
        self.save();
        self.sync_radios();
        crate::start_station(self, station);
    }

    /// Note a radio as just played (newest first in the saved list) and update the pages.
    pub fn remember_station(&self, station: &crate::config::SavedStation) {
        {
            let scope = self.playlist_scope();
            let mut cfg = self.cfg.borrow_mut();
            crate::radios::remember(cfg.radios.entry(scope).or_default(), station.clone(), activity_time());
        }
        self.refresh_radios();
    }

    pub fn forget_station(self: &Rc<Self>, ui_key: &str) {
        let Some(station) = self.saved_radios().into_iter().find(|s| crate::radios::is_ui_key(s, ui_key)) else { return };
        {
            let scope = self.playlist_scope();
            let mut cfg = self.cfg.borrow_mut();
            if let Some(list) = cfg.radios.get_mut(&scope) {
                crate::radios::remove(list, &station, activity_time());
            }
        }
        self.save();
        self.refresh_radios();
        self.sync_radios();
    }

    pub fn sync_playlist_activity(self: &Rc<Self>) {
        let Some(c) = self.online() else { return };
        let scope = self.playlist_scope();
        if !c.medu() || scope.is_empty() {
            return;
        }
        self.task(|app| async move {
            let c2 = c.clone();
            let remote = match app.bg(async move { c2.playlist_activity().await }).await {
                Some(Ok(remote)) => remote,
                Some(Err(e)) => return eprintln!("MĒDU Server: playlist activity failed: {e:#}"),
                None => return,
            };
            if app.playlist_scope() != scope {
                return;
            }
            let upload = {
                let mut cfg = app.cfg.borrow_mut();
                crate::medu::merge_playlist_activity(cfg.playlist_activity.entry(scope).or_default(), &remote)
            };
            app.refresh_playlist_shelves();
            app.save();
            if !upload.is_empty() {
                if let Some(Err(e)) = app.bg(async move { c.record_playlist_activity(&upload).await }).await {
                    eprintln!("MĒDU Server: playlist activity upload failed: {e:#}");
                }
            }
        });
    }

    /// Server/user scope of what is kept per account (playlist activity, radios). Radios are
    /// told apart by library inside it, by their own `library_id`.
    fn playlist_scope(&self) -> String {
        self.cfg.borrow().session.as_ref()
            .map(|session| format!("{}|{}", session.server.trim_end_matches('/'), session.user_id))
            .unwrap_or_default()
    }

    pub fn record_playlist_activity(&self, id: &str, played: bool) {
        if id.is_empty() {
            return;
        }
        let scope = self.playlist_scope();
        if scope.is_empty() {
            return;
        }
        // Looked up before the config is borrowed for writing: online() reads it too.
        let server = self.online().filter(|c| c.medu());
        let entry = {
            let mut cfg = self.cfg.borrow_mut();
            let entry = cfg.playlist_activity.entry(scope).or_default().entry(id.into()).or_default();
            if played {
                entry.last_played = activity_time();
            } else {
                entry.last_updated = activity_time();
            }
            entry.clone()
        };
        // Tell the other devices through MĒDU Server; if this fails, the next
        // sync_playlist_activity sends it.
        if let Some(c) = server {
            let entries = crate::medu::ActivityMap::from([(id.to_string(), entry)]);
            self.rt.spawn(async move {
                if let Err(e) = c.record_playlist_activity(&entries).await {
                    eprintln!("MĒDU Server: playlist activity failed: {e:#}");
                }
            });
        }
        self.refresh_playlist_shelves();
        self.save();
    }

    fn refresh_playlist_shelves(&self) {
        let scope = self.playlist_scope();
        let cfg = self.cfg.borrow();
        let empty = HashMap::new();
        let activity = cfg.playlist_activity.get(&scope).unwrap_or(&empty);
        let items = self.playlist_items.borrow();
        let (played, updated) = playlist_shelf_items(&items, activity);
        self.set_cards(&self.cards.home_played_playlists, &played);
        self.set_cards(&self.cards.home_updated_playlists, &updated);
        let page = order_playlists(&items, activity, &cfg.playlists_sort, cfg.playlists_sort_desc);
        self.set_cards(&self.cards.playlists, &page);
    }

    /// The Playlists page's Sort menu, showing the saved choice.
    fn show_playlists_sort(&self) {
        let (sort, descending) = {
            let cfg = self.cfg.borrow();
            (cfg.playlists_sort.clone(), cfg.playlists_sort_desc)
        };
        self.show_library_sort(&sort, descending);
    }

    /// Fill the Sort menu with the library pages' options and the page's choice.
    fn show_library_sort(&self, sort: &str, descending: bool) {
        let options: Vec<crate::SortOption> = LIBRARY_SORT.iter()
            .map(|(_, label, _)| crate::SortOption { label: (*label).into(), directional: true })
            .collect();
        let s = self.ui.global::<crate::Sort>();
        s.set_options(slint::ModelRc::from(std::rc::Rc::new(slint::VecModel::from(options))));
        s.set_selected(LIBRARY_SORT.iter().position(|(id, _, _)| *id == sort).unwrap_or(2) as i32);
        s.set_descending(descending);
    }

    /// Picking the chosen option flips its direction; another option starts in its own direction.
    fn pick_playlists_sort(&self, index: i32) {
        {
            let mut cfg = self.cfg.borrow_mut();
            let cfg = &mut *cfg;
            pick_library_sort(&mut cfg.playlists_sort, &mut cfg.playlists_sort_desc, index);
        }
        self.show_playlists_sort();
        self.refresh_playlist_shelves();
        self.save();
    }

    /// Open the Playlists (4) or Albums (1) page sorted by `sort` ("played" / "added"), newest
    /// first: where Home's shelves lead. The choice is saved like one made in the Sort menu.
    pub fn go_sorted(self: &Rc<Self>, page: i32, sort: &str) {
        if LIBRARY_SORT.iter().any(|(id, _, _)| *id == sort) && (page == 4 || page == 1) {
            {
                let mut cfg = self.cfg.borrow_mut();
                let cfg = &mut *cfg;
                let (field, descending) = if page == 4 {
                    (&mut cfg.playlists_sort, &mut cfg.playlists_sort_desc)
                } else {
                    (&mut cfg.albums_sort, &mut cfg.albums_sort_desc)
                };
                *field = sort.into();
                *descending = true;
            }
            self.save();
        }
        self.navigate(Route::Page(page));
    }

    /// The Tracks page's Sort menu, showing the saved choice.
    fn show_tracks_sort(&self) {
        let (sort, descending) = {
            let cfg = self.cfg.borrow();
            (cfg.tracks_sort.clone(), cfg.tracks_sort_desc)
        };
        let options: Vec<crate::SortOption> =
            TRACKS_SORT.iter().map(|(_, label, ..)| crate::SortOption { label: (*label).into(), directional: true }).collect();
        let s = self.ui.global::<crate::Sort>();
        s.set_options(slint::ModelRc::from(std::rc::Rc::new(slint::VecModel::from(options))));
        s.set_selected(TRACKS_SORT.iter().position(|(id, ..)| *id == sort).unwrap_or(3) as i32);
        s.set_descending(descending);
    }

    /// A new order reloads the Tracks page from its first page, at the top.
    fn pick_tracks_sort(self: &Rc<Self>, index: i32) {
        {
            let mut cfg = self.cfg.borrow_mut();
            let cfg = &mut *cfg;
            pick_tracks_sort(&mut cfg.tracks_sort, &mut cfg.tracks_sort_desc, index);
        }
        self.show_tracks_sort();
        self.save();
        let nav = self.ui.global::<Nav>();
        nav.set_scroll_y(0.0);
        nav.set_scroll_row(0);
        nav.set_scroll_within(0.0);
        nav.set_restore(nav.get_restore().wrapping_add(1));
        self.loaded.borrow_mut().remove(&3);
        self.load_tracks();
    }

    /// The Albums page's Sort menu, showing the saved choice.
    fn show_albums_sort(&self) {
        let (sort, descending) = {
            let cfg = self.cfg.borrow();
            (cfg.albums_sort.clone(), cfg.albums_sort_desc)
        };
        self.show_library_sort(&sort, descending);
    }

    fn pick_albums_sort(&self, index: i32) {
        {
            let mut cfg = self.cfg.borrow_mut();
            let cfg = &mut *cfg;
            pick_library_sort(&mut cfg.albums_sort, &mut cfg.albums_sort_desc, index);
        }
        self.show_albums_sort();
        self.refresh_albums();
        self.save();
    }

    /// Show the Albums page in the saved order.
    fn refresh_albums(&self) {
        let cfg = self.cfg.borrow();
        let page = order_albums(&self.album_items.borrow(), &self.album_played.borrow(), &cfg.albums_sort, cfg.albums_sort_desc);
        self.set_cards(&self.cards.albums, &page);
    }

    pub fn sync_dashboard(&self) {
        let mut cfg = self.cfg.borrow_mut();
        cfg.normalize_dashboard();
        let sections: Vec<DashboardSection> = cfg.dashboard_sections.iter().map(|section| DashboardSection {
            id: section.id.as_str().into(),
            title: config::DASHBOARD_SECTIONS.iter().find(|(id, _)| *id == section.id).unwrap().1.into(),
            shown: section.shown,
        }).collect();
        let visible: Vec<_> = sections.iter().filter(|section| section.shown).cloned().collect();
        let prefs = self.ui.global::<Prefs>();
        let listed: Vec<_> = dashboard_listed(&cfg.dashboard_sections, prefs.get_medu_server()).into_iter().map(|i| sections[i].clone()).collect();
        prefs.set_dashboard_sections(ModelRc::from(Rc::new(VecModel::from(listed))));
        prefs.set_dashboard_visible(ModelRc::from(Rc::new(VecModel::from(visible))));
    }

    pub fn change_dashboard(&self, index: i32, direction: Option<i32>) {
        {
            let mut cfg = self.cfg.borrow_mut();
            // `index` is a row in Settings, which lists Recent Mixes only with a MĒDU Server.
            let listed = dashboard_listed(&cfg.dashboard_sections, self.ui.global::<Prefs>().get_medu_server());
            let Some(&index) = listed.get(index.max(0) as usize) else { return };
            if let Some(direction) = direction {
                let row = listed.iter().position(|&i| i == index).unwrap() as i32 + direction;
                let Some(&target) = usize::try_from(row).ok().and_then(|r| listed.get(r)) else { return };
                let section = cfg.dashboard_sections.remove(index);
                cfg.dashboard_sections.insert(target, section);
            } else {
                cfg.dashboard_sections[index].shown = !cfg.dashboard_sections[index].shown;
            }
        }
        self.sync_dashboard();
        self.save();
    }

    pub fn load_favorites(self: &Rc<Self>) {
        let Some(c) = self.online() else { return };
        self.task(|app| async move {
            let (c1, c2, c3) = (c.clone(), c.clone(), c.clone());
            let tracks = app.fetch(async move { c1.favorite_items("Audio").await });
            let albums = app.bg(async move { c2.favorite_items("MusicAlbum").await });
            let artists = app.bg(async move { c3.favorite_artists().await });
            if let Some(items) = tracks.await {
                app.set_list(L_FAV, items.iter().map(Track::from).collect(), false);
            }
            if let Some(Ok(items)) = albums.await {
                app.set_cards(&app.cards.fav_albums, &items);
            }
            if let Some(Ok(items)) = artists.await {
                app.set_cards(&app.cards.fav_artists, &items);
            }
        });
    }

    pub fn load_history(self: &Rc<Self>) {
        let Some(c) = self.online() else { return };
        self.task(|app| async move {
            if let Some(t) = app.fetch(async move { c.recently_played(200).await }).await {
                app.set_list(L_HISTORY, t, false);
            }
        });
    }

    pub fn load_search(self: &Rc<Self>, query: String) {
        let offer = self.online().is_some_and(|c| c.medu()) && !query.trim().is_empty();
        *self.search_radio.borrow_mut() = if offer { vec![crate::radios::from_search(&query)] } else { Vec::new() };
        self.refresh_radios();
        if query.trim().is_empty() {
            self.cards.search.set_vec(Vec::new());
            self.set_list(L_SEARCH, Vec::new(), false);
            return;
        }
        let Some(c) = self.online() else { return };
        // Every search also goes to the server's vibe search ("Sounds like …").
        let vibe = c.medu().then(|| {
            let (c, q) = (c.clone(), query.trim().to_string());
            self.bg(async move { c.vibe(&q, 12).await })
        });
        self.task(|app| async move {
            let q = query.clone();
            let Some((albums, artists, tracks)) = app.fetch(async move { c.search(&q).await }).await else { return };
            if app.route() != Route::Search(query.clone()) {
                return;
            }
            let found: Vec<(String, String)> = artists.iter().map(|a| (a.id.clone(), a.name.clone())).collect();
            app.offer_search_radios(&query, found);
            let mut items = artists;
            items.extend(albums);
            app.set_cards(&app.cards.search, &items);
            *app.search_tracks.borrow_mut() = tracks.clone();
            app.set_list(L_SEARCH, tracks, false);
            let Some(vibe) = vibe else { return };
            // Not ready (409/503) or failed: the section just stays hidden.
            let Some(Ok(picks)) = vibe.await else { return };
            if app.route() != Route::Search(query.clone()) {
                return;
            }
            if let Some(first) = picks.tracks.first() {
                if let Some(s) = app.search_radio.borrow_mut().first_mut().filter(|s| s.image_id.is_empty()) {
                    s.image_id = first.image_id.clone();
                }
                app.refresh_radios();
            }
            let plain = app.search_tracks.borrow().clone();
            let sections = search_sections(&query, plain, picks.tracks);
            if sections.len() > 1 || sections.first().is_some_and(|(title, _)| !title.is_empty()) {
                app.set_list_sections(L_SEARCH, sections);
            }
        });
    }

    pub fn sort_playlist_tracks(&self, id: &str, tracks: &mut [Track]) {
        let descending = self.cfg.borrow().playlist_sort_desc.get(id).copied().unwrap_or(true);
        order_playlist_tracks(tracks, descending);
    }

    /// A playlist sorts by one thing: when each song was added (↑ oldest first, ↓ newest first).
    fn show_playlist_sort(&self, descending: bool) {
        let s = self.ui.global::<crate::Sort>();
        s.set_options(slint::ModelRc::from(std::rc::Rc::new(slint::VecModel::from(vec![crate::SortOption {
            label: "Date added".into(),
            directional: true,
        }]))));
        s.set_selected(0);
        s.set_descending(descending);
    }

    /// A sort option was picked in the Sort menu of the page on screen.
    pub fn sort_pick(self: &Rc<Self>, index: i32) {
        match self.route() {
            // The playlist's only option: picking it again flips the direction.
            Route::Playlist(_) if index == 0 => self.toggle_playlist_order(),
            Route::Page(4) => self.pick_playlists_sort(index),
            Route::Page(1) => self.pick_albums_sort(index),
            Route::Page(3) => self.pick_tracks_sort(index),
            _ => {}
        }
    }

    pub fn toggle_playlist_order(&self) {
        let Route::Playlist(id) = self.route() else { return };
        let descending = !self.cfg.borrow().playlist_sort_desc.get(&id).copied().unwrap_or(true);
        self.cfg.borrow_mut().playlist_sort_desc.insert(id.clone(), descending);
        self.ui.global::<Lib>().set_playlist_sort_desc(descending);
        self.mini.global::<Lib>().set_playlist_sort_desc(descending);
        self.show_playlist_sort(descending);
        let mut tracks = self.lists.borrow()[L_DETAIL as usize].clone();
        tracks.reverse();
        self.set_list(L_DETAIL, tracks, false);
        self.save();
    }

    pub fn load_detail(self: &Rc<Self>, id: String, playlist: bool) {
        let lib = self.ui.global::<Lib>();
        if playlist {
            let descending = self.cfg.borrow().playlist_sort_desc.get(&id).copied().unwrap_or(true);
            lib.set_playlist_sort_desc(descending);
            self.mini.global::<Lib>().set_playlist_sort_desc(descending);
            self.show_playlist_sort(descending);
        }
        if lib.get_detail().id != id.as_str() {
            // Show what we already know immediately, then fill in the rest.
            let known = self
                .cards
                .all()
                .iter()
                .flat_map(|m| m.iter())
                .find(|c| c.id == id.as_str());
            lib.set_detail(known.unwrap_or(Card { id: id.as_str().into(), kind: if playlist { 2 } else { 0 }, ..Default::default() }));
            lib.set_detail_meta("".into());
            lib.set_detail_overview("".into());
            lib.set_detail_favorite(false);
            self.set_list(L_DETAIL, Vec::new(), false);
        }
        if let Some(c) = self.online() {
            self.task(|app| async move {
                let (c1, c2, id1, id2) = (c.clone(), c.clone(), id.clone(), id.clone());
                let item = app.bg(async move { c1.item(&id1).await });
                let tracks = app
                    .fetch(async move { if playlist { c2.playlist_tracks(&id2).await } else { c2.album_tracks(&id2).await } })
                    .await;
                let item = item.await;
                let here = if playlist { Route::Playlist(id.clone()) } else { Route::Album(id.clone()) };
                if app.route() != here {
                    return;
                }
                let lib = app.ui.global::<Lib>();
                if let Some(mut tracks) = tracks {
                    if playlist {
                        app.sort_playlist_tracks(&id, &mut tracks);
                    }
                    let total: f64 = tracks.iter().map(|t| t.duration).sum();
                    let mut meta = Vec::new();
                    if let Some(Ok(i)) = &item {
                        if let Some(y) = i.production_year {
                            meta.push(y.to_string());
                        }
                        if !i.genres.is_empty() {
                            meta.push(i.genres.iter().take(3).cloned().collect::<Vec<_>>().join(", "));
                        }
                    }
                    meta.push(if tracks.len() == 1 { "1 track".to_string() } else { format!("{} tracks", tracks.len()) });
                    meta.push(long_duration(total));
                    lib.set_detail_meta(meta.join(" · ").into());
                    app.set_list(L_DETAIL, tracks, !playlist);
                }
                if let Some(Ok(i)) = item {
                    let mut card = app.card(&i);
                    if playlist {
                        card.subtitle = "".into();
                    }
                    let image_id = card.image_id.to_string();
                    lib.set_detail(card);
                    lib.set_detail_overview(plain_text(i.overview.as_deref().unwrap_or("")).into());
                    let favorite = i.user_data.as_ref().map(|u| u.is_favorite).unwrap_or(false);
                    lib.set_detail_favorite(favorite);
                    *app.detail.borrow_mut() = Detail {
                        artist_id: i.album_artists.first().map(|a| a.id.clone()).unwrap_or_default(),
                        favorite,
                    };
                    app.need_image(image_id);
                }
            });
        }
    }

    pub fn load_artist(self: &Rc<Self>, id: String) {
        let lib = self.ui.global::<Lib>();
        if lib.get_detail().id != id.as_str() {
            let known = self.cards.all().iter().flat_map(|m| m.iter()).find(|c| c.id == id.as_str());
            lib.set_detail(known.unwrap_or(Card { id: id.as_str().into(), kind: 1, ..Default::default() }));
            lib.set_detail_meta("".into());
            lib.set_detail_favorite(false);
            self.cards.artist_albums.set_vec(Vec::new());
            self.set_list(L_ARTIST, Vec::new(), false);
        }
        let Some(c) = self.online() else { return };
        self.task(|app| async move {
            let (c1, c2, c3, id1, id2, id3) = (c.clone(), c.clone(), c.clone(), id.clone(), id.clone(), id.clone());
            let item = app.bg(async move { c1.item(&id1).await });
            let tracks = app.bg(async move { c2.artist_all_tracks(&id2).await });
            let albums = app.fetch(async move { c3.artist_albums(&id3).await }).await;
            let (item, tracks) = (item.await, tracks.await);
            if app.route() != Route::Artist(id.clone()) {
                return;
            }
            let lib = app.ui.global::<Lib>();
            if let Some(albums) = albums {
                lib.set_detail_meta(if albums.len() == 1 { "1 album".into() } else { format!("{} albums", albums.len()).into() });
                app.set_cards(&app.cards.artist_albums, &albums);
            }
            if let Some(Ok(t)) = tracks {
                app.set_list(L_ARTIST, t, false);
            }
            if let Some(Ok(i)) = item {
                let mut card = app.card(&i);
                card.kind = 1;
                let image_id = card.image_id.to_string();
                lib.set_detail(card);
                let favorite = i.user_data.as_ref().map(|u| u.is_favorite).unwrap_or(false);
                lib.set_detail_favorite(favorite);
                *app.detail.borrow_mut() = Detail { artist_id: id, favorite };
                app.need_image(image_id);
            }
        });
    }

    pub fn refresh_downloads(self: &Rc<Self>) {
        let tracks = self.downloads.borrow().tracks();
        let bytes = self.downloads.borrow().total_bytes();
        self.ui.global::<Lib>().set_downloads_status(
            if tracks.is_empty() {
                "".into()
            } else {
                format!("{} {}  ·  {}", tracks.len(), if tracks.len() == 1 { "track" } else { "tracks" }, human_size(bytes)).into()
            },
        );
        self.set_list(L_DOWNLOADS, tracks, false);
    }

    pub fn refresh_cache_info(self: &Rc<Self>) {
        let size = dir_size(&self.paths.images) + dir_size(&self.paths.streams);
        self.ui
            .global::<Prefs>()
            .set_cache_info(format!("Artwork and recently streamed tracks: {}", human_size(size)).into());
    }

    /// Forget everything loaded from the server (after sign-in/out or leaving offline mode).
    pub fn reset_library(&self) {
        self.taste_radios.borrow_mut().clear();
        self.playlist_items.borrow_mut().clear();
        self.album_items.borrow_mut().clear();
        self.album_played.borrow_mut().clear();
        self.loaded.borrow_mut().clear();
        for m in self.cards.all() {
            m.set_vec(Vec::new());
        }
        self.search_radio.borrow_mut().clear();
        self.recent_order.borrow_mut().clear();
        self.mine_order.borrow_mut().clear();
        for l in [L_TRACKS, L_DETAIL, L_SEARCH, L_FAV, L_HISTORY, L_ARTIST, L_TOP, L_RECENT, L_RADIO] {
            self.set_list(l, Vec::new(), false);
        }
        self.ui.global::<Lib>().set_tracks_status("".into());
    }
}

/// Show `radios` (newest first) in `order`, the order taken when the page was opened, so
/// playing one doesn't move it. A radio made or removed changes the set: then the current
/// order is taken instead.
fn keep_order(radios: &mut [crate::config::SavedStation], order: &mut Vec<String>) {
    let keys: Vec<String> = radios.iter().map(crate::radios::ui_key).collect();
    let same = order.len() == radios.len() && keys.iter().all(|k| order.contains(k));
    if same {
        radios.sort_by_key(|s| order.iter().position(|k| crate::radios::is_ui_key(s, k)));
    } else {
        *order = keys;
    }
}

#[cfg(test)]
mod radio_order_tests {
    use super::*;

    fn station(key: &str) -> crate::config::SavedStation {
        crate::config::SavedStation { key: key.into(), mine: true, ..Default::default() }
    }

    #[test]
    fn my_radios_keep_their_order_until_the_set_changes() {
        let keys = |k: &[&str]| k.iter().map(|k| crate::radios::ui_key(&station(k))).collect::<Vec<_>>();
        let mut order = keys(&["a", "b", "c"]);
        // "c" was just played, so the saved list (newest first) has it in front.
        let mut shown = vec![station("c"), station("a"), station("b")];
        keep_order(&mut shown, &mut order);
        assert_eq!(shown.iter().map(|s| s.key.as_str()).collect::<Vec<_>>(), ["a", "b", "c"], "playing one doesn't move it");
        // A new radio: the set changed, so the current order is taken.
        let mut shown = vec![station("d"), station("c"), station("a"), station("b")];
        keep_order(&mut shown, &mut order);
        assert_eq!(order, keys(&["d", "c", "a", "b"]));
        // One removed: likewise.
        let mut shown = vec![station("c"), station("a"), station("b")];
        keep_order(&mut shown, &mut order);
        assert_eq!(order, keys(&["c", "a", "b"]));
        // The same vibe made in another library is another radio.
        let mut other = station("a");
        other.library_id = Some("lib".into());
        let mut shown = vec![station("c"), station("a"), station("b"), other];
        keep_order(&mut shown, &mut order);
        assert_eq!(order.len(), 4);
    }
}

/// Replace a model's rows; with the same count only the changed rows are updated (no reset).
fn replace_model<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    if model.row_count() != rows.len() {
        model.set_vec(rows);
        return;
    }
    for (i, row) in rows.into_iter().enumerate() {
        if model.row_data(i).as_ref() != Some(&row) {
            model.set_row_data(i, row);
        }
    }
}

pub fn root_cause(e: &anyhow::Error) -> String {
    let s = e.root_cause().to_string();
    if s.len() > 90 {
        format!("{}…", &s[..s.char_indices().nth(90).map(|(i, _)| i).unwrap_or(s.len())])
    } else {
        s
    }
}

pub fn long_duration(secs: f64) -> String {
    let m = (secs / 60.0).round() as i64;
    if m >= 60 {
        format!("{} hr {} min", m / 60, m % 60)
    } else {
        format!("{m} min")
    }
}

pub fn human_size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.0} MB", b / 1e6)
    } else {
        format!("{:.0} KB", b / 1e3)
    }
}

pub fn dir_size(dir: &std::path::Path) -> u64 {
    std::fs::read_dir(dir)
        .map(|rd| rd.flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum())
        .unwrap_or(0)
}

/// Jellyfin overviews may contain simple HTML; keep just the text.
pub fn plain_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                out.push(' ');
            }
            c if !in_tag => out.push(if c == '\n' || c == '\r' { ' ' } else { c }),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

async fn decode_pixels(bytes: Vec<u8>) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    tokio::task::spawn_blocking(move || {
        let img = image::load_from_memory(&bytes).ok()?.into_rgba8();
        Some(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(img.as_raw(), img.width(), img.height()))
    })
    .await
    .ok()?
}

/// The Radio page's sections, each song at most once, eight per section.
fn radio_sections(medu: bool, picks: Vec<Track>, favorites: Vec<Track>, recent: Vec<Track>) -> Vec<(String, Vec<Track>)> {
    let mut seen = HashSet::new();
    let mut take = |tracks: Vec<Track>, n: usize| -> Vec<Track> {
        tracks.into_iter().filter(|t| seen.insert(t.id.clone())).take(n).collect()
    };
    let picks_title = if medu { "Picked for you" } else { "Suggested" };
    [
        (picks_title, take(picks, 12)),
        ("From your favourites", take(favorites, 8)),
        ("From what you played recently", take(recent, 8)),
    ]
    .into_iter()
    .filter(|(_, t)| !t.is_empty())
    .map(|(title, t)| (title.to_string(), t))
    .collect()
}

#[cfg(test)]
mod radio_page_tests {
    use super::*;

    fn t(id: &str) -> Track {
        Track { id: id.into(), ..Default::default() }
    }

    #[test]
    fn sections_skip_repeats_and_empty_groups() {
        let s = radio_sections(true, vec![t("a"), t("b")], vec![t("b"), t("c")], vec![t("a")]);
        let ids: Vec<(String, Vec<String>)> = s.into_iter().map(|(h, ts)| (h, ts.into_iter().map(|t| t.id).collect())).collect();
        assert_eq!(ids, vec![
            ("Picked for you".to_string(), vec!["a".to_string(), "b".to_string()]),
            ("From your favourites".to_string(), vec!["c".to_string()]),
        ]);
    }
}
