//! Queue handling and everything that reacts to the audio engine.

use crate::app::{with_app, App, Route, L_QHISTORY, L_QUEUE};
use crate::audio::{Event, Source, TrackReq};
use crate::jellyfin::Track;
use crate::*;
use rand::seq::SliceRandom;
use slint::ComponentHandle;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub struct Queue {
    pub tracks: Vec<Track>,
    pub index: Option<usize>,
    /// Order before shuffling, so shuffle can be undone.
    pub original: Option<Vec<Track>>,
    pub shuffle: bool,
    /// 0 = off, 1 = all, 2 = one
    pub repeat: i32,
    pub playing: bool,
    /// Whether the engine currently holds the current track.
    pub loaded: bool,
    pub position: f64,
    pub token: u64,
    counter: u64,
    /// Track the engine has been told to continue with, gaplessly.
    pub next: Option<(u64, usize)>,
    pub play_session: String,
    last_report: Instant,
    last_save: Instant,
    pub sleep_until: Option<Instant>,
    errors_in_a_row: u32,
    /// Tuned to a MĒDU FM station: songs follow the station, never repeat.
    pub live: bool,
    /// The track `position` belongs to. A new queue can sit under the old position for a
    /// moment, and a long track's place must not be kept for the wrong track.
    place_id: String,
}

impl Default for Queue {
    fn default() -> Self {
        Queue {
            tracks: Vec::new(),
            index: None,
            original: None,
            shuffle: false,
            repeat: 0,
            playing: false,
            loaded: false,
            position: 0.0,
            token: 0,
            counter: 0,
            next: None,
            play_session: String::new(),
            last_report: Instant::now(),
            last_save: Instant::now(),
            sleep_until: None,
            errors_in_a_row: 0,
            live: false,
            place_id: String::new(),
        }
    }
}

/// An endless MĒDU Server radio: the queue is topped up as it runs low.
pub struct Radio {
    /// Server session; empty until one is started.
    pub session: String,
    /// What the radio was started from.
    pub title: String,
    pub fetching: bool,
    /// The session has nothing more: the next top-up starts a new one from a recent song.
    pub exhausted: bool,
    /// Tracks waiting to be queued before asking the server (a vibe radio's other matches).
    pub backlog: Vec<Track>,
    /// Top-ups in a row that found nothing new; the radio stops after a few.
    pub dry: u8,
    /// The library its new sessions start in (`None` = All Libraries): the radio's own, not
    /// whatever is selected later.
    pub library: Option<String>,
}

impl From<&Radio> for crate::config::ParkedRadio {
    fn from(r: &Radio) -> Self {
        crate::config::ParkedRadio { session: r.session.clone(), title: r.title.clone(), exhausted: r.exhausted, backlog: r.backlog.clone(), library: r.library.clone() }
    }
}

impl From<crate::config::ParkedRadio> for Radio {
    fn from(r: crate::config::ParkedRadio) -> Self {
        Radio { session: r.session, title: r.title, fetching: false, exhausted: r.exhausted, backlog: r.backlog, dry: 0, library: r.library }
    }
}

/// Tracks a saved queue keeps.
const QUEUE_KEEP: usize = 600;

/// The part of a queue of `len` tracks that is saved: at most `QUEUE_KEEP`, centred on `index`
/// (shifted when near either end), as `start..end`.
pub fn cap_queue(len: usize, index: usize) -> (usize, usize) {
    if len <= QUEUE_KEEP {
        return (0, len);
    }
    let start = index.saturating_sub(QUEUE_KEEP / 2).min(len - QUEUE_KEEP);
    (start, start + QUEUE_KEEP)
}

#[cfg(test)]
mod cap_tests {
    use super::cap_queue;

    #[test]
    fn saved_queues_are_centred_on_the_current_track() {
        assert_eq!(cap_queue(10, 3), (0, 10));
        assert_eq!(cap_queue(0, 0), (0, 0));
        assert_eq!(cap_queue(2000, 1000), (700, 1300));
        assert_eq!(cap_queue(2000, 100), (0, 600));
        assert_eq!(cap_queue(2000, 1990), (1400, 2000));
        // The index stays inside, at the same track.
        let (start, end) = cap_queue(5000, 4321);
        assert!((start..end).contains(&4321));
    }
}

/// Fetch more radio tracks once this few are left after the current one.
const RADIO_LOW_WATER: usize = 3;
const RADIO_BATCH: usize = 20;

impl Queue {
    pub fn current(&self) -> Option<&Track> {
        self.index.and_then(|i| self.tracks.get(i))
    }

    fn new_token(&mut self) -> u64 {
        self.counter += 1;
        self.counter
    }

    /// Index that follows the current one, honouring the repeat mode.
    fn following(&self, manual: bool) -> Option<usize> {
        let i = self.index?;
        if self.live {
            return (i + 1 < self.tracks.len()).then_some(i + 1);
        }
        if self.repeat == 2 && !manual {
            return Some(i);
        }
        if i + 1 < self.tracks.len() {
            Some(i + 1)
        } else if self.repeat == 1 && !self.tracks.is_empty() {
            Some(0)
        } else {
            None
        }
    }
}

pub type Report = (crate::jellyfin::Client, &'static str, crate::jellyfin::PlayState);

/// Send playback reports in order. A slow one doesn't pile up the rest: of several progress
/// reports waiting only the last says anything, and none holds the line for more than 5 s.
async fn send_reports(mut rx: tokio::sync::mpsc::UnboundedReceiver<Report>) {
    let mut waiting = std::collections::VecDeque::new();
    loop {
        if waiting.is_empty() {
            match rx.recv().await {
                Some(r) => waiting.push_back(r),
                None => return,
            }
        }
        while let Ok(r) = rx.try_recv() {
            waiting.push_back(r);
        }
        let (c, event, state) = waiting.pop_front().expect("not empty");
        if outdated(event, waiting.iter().map(|r| r.1)) {
            continue;
        }
        // A report that didn't get through is sent again while it is still the latest: a paused
        // player says nothing more, so a lost "paused" left the server showing it as playing
        // (2026-12-18 11:15:59).
        for attempt in 1..=REPORT_TRIES {
            match tokio::time::timeout(Duration::from_secs(5), c.report(event, &state)).await {
                Ok(Ok(())) => break,
                failed => {
                    let why = match failed {
                        Ok(Err(e)) => e.to_string(),
                        _ => "no answer in 5 s".into(),
                    };
                    eprintln!("MĒDU: report {event} did not get through ({why}), try {attempt}");
                }
            }
            tokio::time::sleep(Duration::from_millis(400 * attempt as u64)).await;
            while let Ok(r) = rx.try_recv() {
                waiting.push_back(r);
            }
            if !waiting.is_empty() {
                // What happened since says it better.
                break;
            }
        }
    }
}

/// How often a report is sent before it is given up.
const REPORT_TRIES: u32 = 4;

/// A progress report with a newer report waiting behind it.
fn outdated(event: &str, mut behind: impl Iterator<Item = &'static str>) -> bool {
    event == "/Progress" && behind.next().is_some()
}

impl App {
    // ------------------------------------------------------------ engine requests

    fn request(&self, track: &Track, token: u64) -> Option<TrackReq> {
        let gain = match (self.cfg.borrow().normalize, track.gain_db) {
            (true, Some(db)) => 10f32.powf(db / 20.0).clamp(0.1, 4.0),
            _ => 1.0,
        };
        let source = self.source_of(&track.id)?;
        Some(TrackReq { token, source, gain, duration: track.duration, crossfade: None })
    }

    /// Where the audio of item `id` comes from: a download, or the server.
    pub fn source_of(&self, id: &str) -> Option<Source> {
        let cfg = self.cfg.borrow();
        if let Some(path) = self.downloads.borrow().path(id) {
            return Some(Source::File(path));
        }
        if cfg.offline {
            return None;
        }
        let client = self.client.borrow().clone()?;
        Some(Source::Http {
            url: client.stream_url(id, cfg.quality),
            auth: client.auth(),
            cache: self.paths.streams.join(format!("{}-{}.bin", id, cfg.quality.tag())),
        })
    }

    /// Tell the engine which track follows, so it can continue without a gap.
    pub fn send_next(&self) {
        let mut q = self.q.borrow_mut();
        if !q.loaded {
            return;
        }
        let next = q.following(false);
        let req = next.and_then(|i| {
            let token = q.new_token();
            let track = q.tracks[i].clone();
            let crossfade = self.crossfade_into(&q, i);
            if q.live {
                eprintln!("MĒDU FM: next is \"{}\", asked for with {:?}", track.title, crossfade);
            }
            self.request(&track, token).map(|r| (TrackReq { crossfade, ..r }, i))
        });
        match req {
            Some((r, i)) => {
                q.next = Some((r.token, i));
                self.engine.set_next(Some(r));
            }
            None => {
                q.next = None;
                self.engine.set_next(None);
            }
        }
    }

    /// How the track at queue position `next` comes in over the end of the current one, as it
    /// plays to its end: on a station, as the server has it; otherwise by the Crossfade setting.
    fn crossfade_into(&self, q: &Queue, next: usize) -> Option<crate::audio::crossfade::Crossfade> {
        if q.live {
            return self.fm_crossfade(next);
        }
        let current = q.current()?.duration;
        let setting = self.cfg.borrow().crossfade;
        // The same track again (repeat-one, or a queue of one on repeat-all) runs on gaplessly.
        let again = q.index == Some(next) || q.repeat == 2;
        crate::audio::crossfade::ordinary(setting, again, self.target.borrow().is_some(), current, q.tracks.get(next).map(|t| t.duration))
    }

    pub fn play_index(self: &Rc<Self>, index: usize, start: f64, paused: bool) {
        let prev = {
            let q = self.q.borrow();
            q.current().filter(|_| q.loaded).map(|t| (t.id.clone(), q.position))
        };
        if let Some((id, pos)) = prev {
            self.report("/Stopped", &id, pos, false);
        }
        self.keep_place();
        // A long track started from its beginning picks up where it was left.
        let start = if start == 0.0 { self.q.borrow().tracks.get(index).and_then(|t| self.place_of(t)).unwrap_or(0.0) } else { start };
        let req = {
            let mut q = self.q.borrow_mut();
            if index >= q.tracks.len() {
                return;
            }
            q.index = Some(index);
            q.position = start;
            q.next = None;
            let token = q.new_token();
            q.token = token;
            let track = q.tracks[index].clone();
            q.place_id = track.id.clone();
            self.request(&track, token)
        };
        let Some(req) = req else {
            self.q.borrow_mut().loaded = false;
            self.toast("This track is not downloaded, and offline mode is on");
            self.now_playing_changed();
            return;
        };
        {
            let mut q = self.q.borrow_mut();
            q.loaded = true;
            q.playing = !paused;
        }
        self.engine.play(req, start, paused);
        self.now_playing_changed();
        self.send_next();
        self.refresh_queue();
    }

    /// Replace the queue and start playing.
    pub fn play_tracks(self: &Rc<Self>, mut tracks: Vec<Track>, start: usize, force_shuffle: bool) {
        if tracks.is_empty() {
            self.toast("Nothing to play");
            return;
        }
        self.claim_here();
        if self.target.borrow().is_some() {
            if force_shuffle {
                tracks.shuffle(&mut rand::thread_rng());
            }
            self.remote_play("play", &tracks, if force_shuffle { 0 } else { start });
            return;
        }
        self.keep_place();
        self.played_here();
        self.stop_radio();
        let mut index = start.min(tracks.len() - 1);
        {
            let mut q = self.q.borrow_mut();
            if force_shuffle && !q.shuffle {
                q.shuffle = true;
                self.cfg.borrow_mut().shuffle = true;
                self.each_player(|p| p.set_shuffle(true));
            }
            if q.shuffle {
                q.original = Some(tracks.clone());
                if force_shuffle {
                    tracks.shuffle(&mut rand::thread_rng());
                    index = 0;
                } else {
                    let first = tracks.remove(index);
                    tracks.shuffle(&mut rand::thread_rng());
                    tracks.insert(0, first);
                    index = 0;
                }
            } else {
                q.original = None;
            }
            q.tracks = tracks;
        }
        self.play_index(index, 0.0, false);
    }

    pub fn toggle(self: &Rc<Self>) {
        if self.remote_toggle() || self.arriving_here(None) {
            return;
        }
        // A station wanted on but not heard yet (it is being tried again): this is Pause.
        if self.fm_stop_waiting() {
            self.playing_changed();
            return;
        }
        let (loaded, playing, index, position) = {
            let q = self.q.borrow();
            (q.loaded, q.playing, q.index, q.position)
        };
        let Some(index) = index else { return };
        if !(loaded && playing) && self.fm_resume() {
            return;
        }
        if !loaded {
            self.play_index(index, position, false);
            return;
        }
        self.set_playing(!playing);
    }

    pub fn set_playing(self: &Rc<Self>, playing: bool) {
        if self.remote_set_playing(playing) || self.arriving_here(Some(playing)) {
            return;
        }
        if playing && !self.q.borrow().playing && self.fm_resume() {
            return;
        }
        if !playing {
            self.tuner_quiet();
            if self.fm_stop_waiting() {
                self.playing_changed();
            }
        }
        let resumed_live = playing && self.fm_active();
        {
            let mut q = self.q.borrow_mut();
            if !q.loaded || q.playing == playing {
                return;
            }
            q.playing = playing;
        }
        if resumed_live {
            // Back to where the station has got to, before it sounds again: the listener
            // asked for it, so this move is not one made behind their back.
            self.fm_after_pause();
        }
        self.engine.set_paused(!playing);
        if resumed_live {
            self.fm_keep_up();
        }
        self.playing_changed();
        let (id, pos) = {
            let q = self.q.borrow();
            (q.current().map(|t| t.id.clone()), q.position)
        };
        if let Some(id) = id {
            self.report("/Progress", &id, pos, !playing);
        }
        if !playing {
            self.persist_queue();
        }
    }

    pub fn next(self: &Rc<Self>) {
        if self.remote_skip(true) {
            return;
        }
        if self.fm_active() || self.tuner_scanning() {
            return self.fm_scan(true);
        }
        let n = self.q.borrow().following(true);
        match n {
            Some(i) => {
                let paused = !self.q.borrow().playing && self.q.borrow().loaded;
                self.play_index(i, 0.0, paused);
            }
            None => self.toast("End of the queue"),
        }
    }

    pub fn previous(self: &Rc<Self>) {
        if self.remote_skip(false) {
            return;
        }
        if self.fm_active() || self.tuner_scanning() {
            return self.fm_scan(false);
        }
        let (index, position, loaded, playing) = {
            let q = self.q.borrow();
            (q.index, q.position, q.loaded, q.playing)
        };
        let Some(i) = index else { return };
        if position > 3.0 || i == 0 {
            self.seek(0.0);
        } else {
            self.play_index(i - 1, 0.0, loaded && !playing);
        }
    }

    pub fn seek(self: &Rc<Self>, secs: f64) {
        if self.remote_seek(secs) {
            return;
        }
        if self.fm_refuses("seek") {
            // The seek bar snaps back to where the station is.
            let at = self.q.borrow().position;
            self.each_player(|p| p.set_position(at as f32));
            return;
        }
        let (loaded, index) = {
            let mut q = self.q.borrow_mut();
            q.position = secs;
            (q.loaded, q.index)
        };
        self.each_player(|p| p.set_position(secs as f32));
        if loaded {
            self.engine.seek(secs);
            // A seek may have cancelled the hand-over to the next track; set it up again.
            self.send_next();
        } else if let Some(i) = index {
            let _ = i;
        }
        self.publish_playback();
        self.report_soon();
    }

    pub fn set_volume(self: &Rc<Self>, v: f32) {
        if self.remote_volume(v) {
            return;
        }
        let v = v.clamp(0.0, 1.0);
        self.muted_volume.set(None);
        self.cfg.borrow_mut().volume = v;
        self.engine.set_volume(v);
        self.each_player(|p| p.set_volume(v));
        self.report_soon();
    }

    pub fn toggle_shuffle(self: &Rc<Self>) {
        if self.remote_shuffle() {
            return;
        }
        if self.fm_refuses("shuffle") {
            return;
        }
        {
            let mut q = self.q.borrow_mut();
            q.shuffle = !q.shuffle;
            let current = q.current().cloned();
            if q.shuffle {
                q.original = Some(q.tracks.clone());
                if let Some(i) = q.index {
                    let mut rest = q.tracks.split_off(i + 1);
                    rest.shuffle(&mut rand::thread_rng());
                    q.tracks.extend(rest);
                } else {
                    q.tracks.shuffle(&mut rand::thread_rng());
                }
            } else if let Some(orig) = q.original.take() {
                // Only restore the old order if the queue still holds the same tracks.
                if orig.len() == q.tracks.len() {
                    q.tracks = orig;
                    if let Some(c) = current {
                        q.index = q.tracks.iter().position(|t| t.id == c.id).or(q.index);
                    }
                }
            }
            self.cfg.borrow_mut().shuffle = q.shuffle;
            self.each_player(|p| p.set_shuffle(q.shuffle));
        }
        self.send_next();
        self.refresh_queue();
        self.report_soon();
    }

    pub fn cycle_repeat(self: &Rc<Self>) {
        if self.remote_repeat() {
            return;
        }
        if self.fm_refuses("repeat") {
            return;
        }
        let r = {
            let mut q = self.q.borrow_mut();
            // off -> repeat one -> repeat all -> off
            q.repeat = match q.repeat {
                0 => 2,
                2 => 1,
                _ => 0,
            };
            q.repeat
        };
        self.cfg.borrow_mut().repeat = r;
        self.each_player(|p| p.set_repeat(r));
        self.send_next();
        self.report_soon();
    }

    // ------------------------------------------------------------ queue editing

    pub fn queue_insert_next(self: &Rc<Self>, tracks: Vec<Track>) {
        if self.remote_play("play_next", &tracks, 0) {
            return;
        }
        self.stop_fm();
        if tracks.is_empty() {
            return;
        }
        let empty = self.q.borrow().index.is_none();
        if empty {
            self.play_tracks(tracks, 0, false);
            return;
        }
        {
            let mut q = self.q.borrow_mut();
            let at = q.index.map(|i| i + 1).unwrap_or(0);
            let n = tracks.len();
            q.tracks.splice(at..at, tracks);
            q.original = None;
            let _ = n;
        }
        self.toast("Playing next");
        self.send_next();
        self.refresh_queue();
    }

    pub fn queue_append(self: &Rc<Self>, tracks: Vec<Track>) {
        if self.remote_play("play_last", &tracks, 0) {
            return;
        }
        self.stop_fm();
        if tracks.is_empty() {
            return;
        }
        let empty = self.q.borrow().index.is_none();
        if empty {
            self.play_tracks(tracks, 0, false);
            return;
        }
        {
            let mut q = self.q.borrow_mut();
            q.tracks.extend(tracks);
            q.original = None;
        }
        self.toast("Added to queue");
        self.send_next();
        self.refresh_queue();
    }

    pub fn queue_action(self: &Rc<Self>, index: usize, action: &str) {
        // An FM station's queue is the station's plan: it can't be reordered or jumped in.
        if self.fm_refuses("skip") {
            return;
        }
        let len = self.q.borrow().tracks.len();
        if index >= len {
            return;
        }
        match action {
            "q-jump" => {
                self.play_index(index, 0.0, false);
                return;
            }
            "q-remove" => {
                let was_current = self.q.borrow().index == Some(index);
                {
                    let mut q = self.q.borrow_mut();
                    q.tracks.remove(index);
                    q.original = None;
                    if let Some(i) = q.index {
                        if index < i {
                            q.index = Some(i - 1);
                        }
                    }
                }
                if was_current {
                    let (remaining, playing) = {
                        let q = self.q.borrow();
                        (q.tracks.len(), q.playing)
                    };
                    if remaining == 0 {
                        self.clear_queue();
                        return;
                    }
                    self.play_index(index.min(remaining - 1), 0.0, !playing);
                    return;
                }
            }
            "q-up" | "q-down" => {
                let to = if action == "q-up" { index.checked_sub(1) } else { (index + 1 < len).then_some(index + 1) };
                let Some(to) = to else { return };
                // Reordering only applies to what is still to come.
                let current = self.q.borrow().index;
                if current.map(|c| to <= c || index <= c).unwrap_or(false) {
                    return;
                }
                let mut q = self.q.borrow_mut();
                q.tracks.swap(index, to);
                q.original = None;
                if q.index == Some(index) {
                    q.index = Some(to);
                } else if q.index == Some(to) {
                    q.index = Some(index);
                }
            }
            _ => return,
        }
        self.send_next();
        self.refresh_queue();
    }

    /// Move a row of Next Up to another row (a drag and drop in the list).
    pub fn queue_move(self: &Rc<Self>, from: usize, to: usize) {
        // Another device's queue is its own, and a station's is its plan.
        if self.target.borrow().is_some() || self.fm_refuses("skip") {
            return;
        }
        let (Some(a), Some(b)) = (self.queue_position(L_QUEUE, from), self.queue_position(L_QUEUE, to)) else { return };
        if a == b {
            return;
        }
        {
            let mut q = self.q.borrow_mut();
            let track = q.tracks.remove(a);
            q.tracks.insert(b, track);
            q.original = None;
        }
        self.send_next();
        self.refresh_queue();
    }

    pub fn clear_queue(self: &Rc<Self>) {
        let prev = {
            let q = self.q.borrow();
            q.current().filter(|_| q.loaded).map(|t| (t.id.clone(), q.position))
        };
        if let Some((id, pos)) = prev {
            self.report("/Stopped", &id, pos, false);
        }
        self.engine.stop();
        self.stop_radio();
        {
            let mut q = self.q.borrow_mut();
            let (shuffle, repeat) = (q.shuffle, q.repeat);
            *q = Queue { shuffle, repeat, counter: q.counter, ..Default::default() };
        }
        self.now_playing_changed();
        self.refresh_queue();
        self.persist_queue();
    }

    /// Rebuild the two queue lists the UI shows: what is next, and what already played.
    pub fn refresh_queue(&self) {
        self.report_soon();
        let remote = self.target.borrow().is_some();
        let (current, upcoming, history) = if remote {
            let current = {
                let index = self.remote_display_index();
                let tracks = &self.remote_queue.borrow().0;
                index.and_then(|i| tracks.get(i).cloned())
            };
            let (upcoming, history) = self.remote_queue_lists();
            (current, upcoming, history)
        } else {
            let q = self.q.borrow();
            match q.index {
                Some(i) => {
                    let mut history = q.tracks[..i.min(q.tracks.len())].to_vec();
                    history.reverse();
                    let mut upcoming = q.tracks.get(i + 1..).map(|t| t.to_vec()).unwrap_or_default();
                    if q.live {
                        // A station's plan repeats (a single song on a loop is the same row
                        // over and over): each song is shown once, and not the one playing.
                        let playing = q.current().map(|t| t.id.clone());
                        let mut seen = std::collections::HashSet::new();
                        upcoming.retain(|t| Some(&t.id) != playing.as_ref() && seen.insert(t.id.clone()));
                        seen.clear();
                        history.retain(|t| Some(&t.id) != playing.as_ref() && seen.insert(t.id.clone()));
                    }
                    (q.current().cloned(), upcoming, history)
                }
                None => (None, q.tracks.clone(), Vec::new()),
            }
        };

        // Slide the list one row when the current track moved one forwards or backwards
        // (this computer's queue or the followed device's alike).
        // A station is one thing, not a list of songs: what is on air now, and nothing played
        // before or to come (and that not as a library song: no album or like).
        let (current, upcoming, history) = if self.shown_station().is_some() {
            (current.map(crate::fm::as_on_air), Vec::new(), Vec::new())
        } else {
            (current, upcoming, history)
        };
        let shown = (current.as_ref().map(|t| t.id.clone()), upcoming.iter().map(|t| t.id.clone()).collect::<Vec<_>>());
        let old = self.shown_queue.replace(shown.clone());
        let shift = queue_shift(&old, &shown);
        // The row leaving at the top (Next, or Previous in History) is the new current track.
        let current_row = current.as_ref().map(|t| self.track_row(t, "", ""));

        self.update_list(L_QUEUE, upcoming);
        self.update_list(L_QHISTORY, history);
        self.update_remaining();
        self.each_player(|p| {
            if let Some(row) = &current_row {
                p.set_queue_current(row.clone());
            }
            if shift != 0 {
                p.set_queue_moves(p.get_queue_moves().wrapping_add(shift));
            }
        });
    }

    /// Translate a row of the "Next Up" or "History" list into a queue position.
    pub fn queue_position(&self, list: i32, row: usize) -> Option<usize> {
        let q = self.q.borrow();
        let pos = match (list, q.index) {
            (L_QUEUE, Some(i)) => i + 1 + row,
            (L_QUEUE, None) => row,
            (L_QHISTORY, Some(i)) => i.checked_sub(row + 1)?,
            _ => return None,
        };
        (pos < q.tracks.len()).then_some(pos)
    }

    /// The queue as saved: at most `QUEUE_KEEP` tracks around the current one, and its radio.
    fn saved_queue(&self) -> crate::config::ParkedQueue {
        let q = self.q.borrow();
        let (start, end) = cap_queue(q.tracks.len(), q.index.unwrap_or(0));
        crate::config::ParkedQueue {
            tracks: q.tracks[start..end].to_vec(),
            index: q.index.unwrap_or(0).saturating_sub(start),
            position: q.position,
            radio: self.radio.borrow().as_ref().map(crate::config::ParkedRadio::from),
        }
    }

    pub fn persist_queue(&self) {
        self.keep_place();
        let saved = self.saved_queue();
        {
            let mut cfg = self.cfg.borrow_mut();
            cfg.queue = saved.tracks;
            cfg.queue_index = saved.index;
            cfg.position = saved.position;
            // Kept with the queue, so after a restart top-ups go on when play is pressed.
            cfg.radio = saved.radio;
        }
        self.save();
    }

    /// Remember where the current track is, if it is a long one (over twenty minutes), so it
    /// picks up from there next time. Not while tuned to an FM station, which has its own clock.
    pub fn keep_place(&self) {
        let q = self.q.borrow();
        if q.live {
            return;
        }
        if let Some(t) = q.current().filter(|t| t.id == q.place_id) {
            crate::places::note(&mut self.cfg.borrow_mut().places, &t.id, q.position, t.duration);
        }
    }

    /// Where a long track was left, if it has a place and this isn't an FM station.
    fn place_of(&self, track: &Track) -> Option<f64> {
        if self.q.borrow().live {
            return None;
        }
        let at = crate::places::find(&self.cfg.borrow().places, &track.id, track.duration)?;
        self.toast(format!("Picking up at {}", crate::app::fmt_duration(at)));
        Some(at)
    }

    // ------------------------------------------------------------ engine events

    pub fn on_engine(self: &Rc<Self>, ev: Event) {
        self.tuner_engine(&ev);
        match ev {
            Event::Started { token } => {
                let advanced = {
                    let mut q = self.q.borrow_mut();
                    q.errors_in_a_row = 0;
                    if token == q.token {
                        None
                    } else if let Some((t, i)) = q.next.filter(|(t, _)| *t == token) {
                        let finished = q.current().map(|tr| (tr.id.clone(), tr.duration));
                        q.token = t;
                        q.index = Some(i.min(q.tracks.len().saturating_sub(1)));
                        q.position = 0.0;
                        q.next = None;
                        q.place_id = q.current().map(|t| t.id.clone()).unwrap_or_default();
                        Some(finished)
                    } else {
                        return;
                    }
                };
                if let Some(finished) = advanced {
                    if let Some((id, dur)) = finished {
                        self.report("/Stopped", &id, dur, false);
                        // Played to its end: next time it starts over.
                        crate::places::note(&mut self.cfg.borrow_mut().places, &id, dur, dur);
                    }
                    // The engine began the next track at its start: a long one picks up
                    // where it was left.
                    let place = self.q.borrow().current().and_then(|t| self.place_of(t));
                    if let Some(at) = place {
                        self.q.borrow_mut().position = at;
                        self.engine.seek(at);
                    }
                    self.now_playing_changed();
                    self.send_next();
                    self.refresh_queue();
                }
            }
            Event::Position { token, secs } => {
                let (report, save) = {
                    let mut q = self.q.borrow_mut();
                    if token != q.token {
                        return;
                    }
                    q.position = secs;
                    let report = q.playing && q.last_report.elapsed() > Duration::from_secs(10);
                    if report {
                        q.last_report = Instant::now();
                    }
                    let save = q.last_save.elapsed() > Duration::from_secs(20);
                    if save {
                        q.last_save = Instant::now();
                    }
                    (report.then(|| q.current().map(|t| t.id.clone())).flatten(), save)
                };
                if self.target.borrow().is_none() {
                    self.each_player(|p| p.set_position(secs as f32));
                }
                // On a station: kept to its clock.
                self.fm_heard(secs);
                self.update_remaining();
                if let Some(id) = report {
                    self.report("/Progress", &id, secs, false);
                }
                if save {
                    self.persist_queue();
                }
            }
            Event::Buffering { token, on } => {
                if token == self.q.borrow().token {
                    self.each_player(|p| p.set_buffering(on));
                }
            }
            Event::Ended => {
                // A station never just stops while it has more planned: what follows is
                // played, and keeps to the station's clock from there.
                let follows = {
                    let q = self.q.borrow();
                    q.live.then(|| q.following(false)).flatten()
                };
                if let Some(i) = follows {
                    self.play_index(i, 0.0, false);
                    return;
                }
                // Nor when its plan runs out (the server out of reach while it was topped up):
                // it tunes in again, to what is on air now.
                if self.q.borrow().live && self.fm_active() {
                    self.fm_rejoin(true);
                    return;
                }
                let finished = {
                    let mut q = self.q.borrow_mut();
                    let f = q.current().map(|t| (t.id.clone(), t.duration));
                    q.playing = false;
                    q.loaded = false;
                    q.position = 0.0;
                    q.next = None;
                    f
                };
                if let Some((id, dur)) = finished {
                    self.report("/Stopped", &id, dur, false);
                }
                self.each_player(|p| p.set_position(0.0));
                self.playing_changed();
                self.persist_queue();
            }
            Event::Error { token, message } => {
                eprintln!("playback error: {message}");
                let (is_current, is_next, too_many) = {
                    let mut q = self.q.borrow_mut();
                    q.errors_in_a_row += 1;
                    (token == q.token, q.next.map(|(t, _)| t == token).unwrap_or(false), q.errors_in_a_row >= 4)
                };
                let live = self.q.borrow().live && self.fm_active();
                if live && is_next {
                    // A station's next item: not skipped (what follows would come on early, off
                    // the station's clock). Its turn comes, and is tried again then.
                    self.q.borrow_mut().next = None;
                    self.engine.set_next(None);
                } else if live && is_current {
                    // A station's item that can't be played (the network gone, a failed
                    // download): back to what is on air now, never on through the old plan as
                    // songs. Failing again and again, it waits a moment between tries.
                    self.fm_rejoin(!too_many);
                } else if is_next {
                    // Skip the unplayable track: carry on with the one after it.
                    let after = {
                        let mut q = self.q.borrow_mut();
                        let after = q.next.take().map(|(_, i)| i + 1).filter(|i| *i < q.tracks.len());
                        after
                    };
                    self.toast("Skipped a track that could not be played");
                    if let (Some(i), false) = (after, too_many) {
                        let mut q = self.q.borrow_mut();
                        let token = q.new_token();
                        let track = q.tracks[i].clone();
                        if let Some(r) = self.request(&track, token) {
                            q.next = Some((token, i));
                            self.engine.set_next(Some(r));
                        }
                    }
                } else if is_current {
                    self.toast(format!("Could not play this track: {message}"));
                    let next = self.q.borrow().following(true);
                    match next {
                        Some(i) if !too_many => self.play_index(i, 0.0, false),
                        _ => {
                            {
                                let mut q = self.q.borrow_mut();
                                q.playing = false;
                                q.loaded = false;
                            }
                            self.engine.stop();
                            self.playing_changed();
                        }
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------ UI sync

    pub(crate) fn playing_changed(&self) {
        // A station wanted on while it can't be reached shows as playing: Pause stops the tries.
        let playing = self.q.borrow().playing || self.fm_waiting();
        if playing && self.target.borrow().is_none() {
            if let Some(until) = self.party_arrive_paused.take() {
                if until > std::time::Instant::now() {
                    // Paused while it was on its way here: it stops as it comes in.
                    slint::Timer::single_shot(std::time::Duration::ZERO, || crate::app::with_app(|app| app.set_playing(false)));
                }
            }
        }
        if self.target.borrow().is_none() {
            self.each_player(|p| p.set_playing(playing));
            if let Some(t) = self.tray.borrow().as_ref() {
                t.set_playing(playing);
            }
        }
        self.publish_playback();
        // What a station's studio plays over it is heard only while the station is.
        self.fm_over_sync();
    }

    /// The current track changed: refresh everything that displays it.
    pub fn now_playing_changed(self: &Rc<Self>) {
        let (track, index, position, loaded, playing) = {
            let mut q = self.q.borrow_mut();
            q.play_session = uuid::Uuid::new_v4().simple().to_string();
            q.last_report = Instant::now();
            (q.current().cloned(), q.index, q.position, q.loaded, q.playing)
        };
        let img = track.as_ref().and_then(|t| self.images.borrow().get(&t.image_id).cloned());
        self.each_player(|p| {
            p.set_buffering(false);
            p.set_queue_index(index.map(|i| i as i32).unwrap_or(-1));
            match &track {
                Some(t) => {
                    p.set_has_track(true);
                    p.set_track_id(t.id.as_str().into());
                    p.set_title(t.title.as_str().into());
                    p.set_artist(t.artist.as_str().into());
                    p.set_album(t.album.as_str().into());
                    p.set_album_id(t.album_id.as_str().into());
                    p.set_artist_id(t.artist_id.as_str().into());
                    p.set_duration(t.duration as f32);
                    p.set_position(position as f32);
                    p.set_favorite(t.favorite);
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
                    p.set_has_art(false);
                    p.set_favorite(false);
                }
            }
        });
        self.set_art_colors(track.as_ref().map(|t| t.image_id.as_str()).unwrap_or(""), img.as_ref());
        if let Some(tray) = self.tray.borrow().as_ref() {
            // On a station: what is on air, and the station (not the song's artist).
            let by = |t: &Track| self.fm.borrow().as_ref().map(|l| l.name.clone()).unwrap_or_else(|| t.artist.clone());
            tray.set_now_playing(track.as_ref().map(|t| format!("{} — {}", t.title, by(t))).unwrap_or_default().into());
        }
        if let Some(t) = &track {
            if img.is_none() {
                self.need_image(t.image_id.clone());
            }
            if loaded {
                // Only what really plays is reported as started: a paused player shown again
                // (this computer stopped following another device) must not claim to play,
                // or the server pauses the device that does.
                self.report(if playing { "" } else { "/Progress" }, &t.id, position, !playing);
            }
        }
        self.playing_changed();
        self.publish_metadata();
        self.update_remaining();
        self.radio_refill();
        self.fm_keep_up();
        if self.target.borrow().is_some() {
            // Another device is in control: the player bar shows it, not this queue.
            self.show_remote();
        }
    }

    // ------------------------------------------------------------ radio

    /// The queue was just filled from a radio session: keep it going.
    pub fn start_radio(self: &Rc<Self>, session: String, title: String, exhausted: bool, library: Option<String>) {
        self.start_radio_with(session, title, exhausted, Vec::new(), library);
    }

    /// As `start_radio`, with tracks to queue before asking the server for more.
    pub fn start_radio_with(self: &Rc<Self>, session: String, title: String, exhausted: bool, backlog: Vec<Track>, library: Option<String>) {
        *self.radio.borrow_mut() = Some(Radio { session, title, fetching: false, exhausted, backlog, dry: 0, library });
        self.radio_changed();
        self.radio_refill();
    }

    /// Music was put on here (by the listener, or sent from another device): a station still
    /// tuning in here gives way, and a station moved here before now is not tuned in to after
    /// all (2026-12-17 18:15: a song played 0.3 s after a station moved here, then the station
    /// came in over it).
    pub fn played_here(&self) {
        if self.fm_coming() {
            // Played instead of the station on its way: a pause meant for that one is void.
            self.party_arrive_paused.set(None);
        }
        self.tuner.asked_for.set(self.tuner.asked_for.get() + 1);
        self.party_played.set(crate::party::unix_now());
    }

    pub fn stop_radio(&self) {
        // A new queue leaves an FM station too.
        self.stop_fm();
        if self.radio.borrow_mut().take().is_some() {
            // Not to come back after a restart either.
            self.cfg.borrow_mut().radio = None;
            self.radio_changed();
        }
    }

    pub fn radio_active(&self) -> bool {
        self.radio.borrow().is_some()
    }

    fn radio_changed(&self) {
        // The queue header is narrow: the seed's title would push out the time left ("Mix",
        // or the FM station's name).
        self.fm_changed();
    }

    /// While tuned to an FM station, skipping, seeking, shuffle and repeat do nothing.
    fn fm_refuses(&self, what: &str) -> bool {
        if !self.fm_active() {
            return false;
        }
        self.toast(match what {
            "seek" => "Radio is live: it can't be rewound or skipped ahead",
            "skip" => "Radio is live: songs can't be skipped",
            _ => "Radio is live: it plays in the station's order",
        });
        true
    }

    /// Add tracks to the end of the queue (skipping ones already in it); how many were new.
    fn radio_append(&self, tracks: Vec<Track>) -> usize {
        let fresh: Vec<Track> = {
            let q = self.q.borrow();
            let mut seen: HashSet<String> = q.tracks.iter().map(|t| t.id.clone()).collect();
            tracks.into_iter().filter(|t| seen.insert(t.id.clone())).collect()
        };
        let n = fresh.len();
        if n > 0 {
            {
                let mut q = self.q.borrow_mut();
                q.tracks.extend(fresh);
                q.original = None;
            }
            self.send_next();
            self.refresh_queue();
            self.update_remaining();
            self.persist_queue();
        }
        n
    }

    /// Append the next radio batch when the queue is about to run out. A radio never ends on
    /// its own: when a session runs dry a new one starts from a song it played recently.
    pub fn radio_refill(self: &Rc<Self>) {
        let left = {
            let q = self.q.borrow();
            q.index.map(|i| q.tracks.len().saturating_sub(i + 1)).unwrap_or(0)
        };
        if left > RADIO_LOW_WATER {
            return;
        }
        // Waiting tracks first: no server round trip.
        let waiting = {
            let mut radio = self.radio.borrow_mut();
            radio.as_mut().filter(|r| !r.fetching && !r.backlog.is_empty()).map(|r| {
                let n = r.backlog.len().min(RADIO_BATCH);
                r.backlog.drain(..n).collect::<Vec<_>>()
            })
        };
        let Some(waiting) = waiting else { return self.radio_fetch() };
        self.radio_append(waiting);
        if self.radio.borrow().as_ref().is_some_and(|r| r.backlog.is_empty()) {
            // Queued but everything was already there: go on to the server.
            let left = {
                let q = self.q.borrow();
                q.index.map(|i| q.tracks.len().saturating_sub(i + 1)).unwrap_or(0)
            };
            if left <= RADIO_LOW_WATER {
                self.radio_fetch();
            }
        }
    }

    fn radio_fetch(self: &Rc<Self>) {
        // A new session seeds from one of the last songs queued, so the radio drifts with them.
        let (session, reseed, library) = {
            let mut radio = self.radio.borrow_mut();
            let Some(r) = radio.as_mut().filter(|r| !r.fetching && r.dry < 3) else { return };
            let reseed = if r.exhausted || r.session.is_empty() {
                let q = self.q.borrow();
                let recent: Vec<&Track> = q.tracks.iter().rev().take(8).collect();
                match recent.choose(&mut rand::thread_rng()) {
                    Some(t) => Some(t.id.clone()),
                    None => return,
                }
            } else {
                None
            };
            r.fetching = true;
            (r.session.clone(), reseed, r.library.clone())
        };
        let Some(mut c) = self.online() else {
            if let Some(r) = self.radio.borrow_mut().as_mut() {
                r.fetching = false;
            }
            return;
        };
        // A session that ran dry restarts in the radio's library.
        c.library = library;
        self.task(|app| async move {
            let s = session.clone();
            let result = app
                .bg(async move {
                    let s = match reseed {
                        Some(seed) => c.radio_start(&seed).await?,
                        None => s,
                    };
                    let picks = c.radio_next(&s, RADIO_BATCH).await?;
                    anyhow::Ok((s, picks))
                })
                .await;
            let tracks = {
                let mut radio = app.radio.borrow_mut();
                // Replaced or stopped while we waited: drop the batch.
                let Some(r) = radio.as_mut().filter(|r| r.session == session && r.fetching) else { return };
                r.fetching = false;
                match result {
                    Some(Ok((s, picks))) => {
                        r.session = s;
                        r.exhausted = picks.exhausted;
                        picks.tracks
                    }
                    other => {
                        if let Some(Err(e)) = other {
                            eprintln!("MĒDU Server: radio refill failed: {e:#}");
                        }
                        r.exhausted = true;
                        Vec::new()
                    }
                }
            };
            let added = app.radio_append(tracks);
            let again = {
                let mut radio = app.radio.borrow_mut();
                let Some(r) = radio.as_mut() else { return };
                if added == 0 {
                    // Nothing new from this session: start another next time.
                    r.exhausted = true;
                    r.dry += 1;
                } else {
                    r.dry = 0;
                }
                added == 0 && r.dry < 3
            };
            if again {
                app.radio_refill();
            }
        });
    }

    /// Time left in the queue, shown next to the queue title.
    pub fn update_remaining(&self) {
        let text = if self.target.borrow().is_some() {
            // This computer's time left means nothing while another device plays.
            String::new()
        } else {
            let q = self.q.borrow();
            match q.index {
                Some(i) => {
                    let upcoming: f64 = q.tracks[i + 1..].iter().map(|t| t.duration).sum();
                    let current = q.tracks.get(i).map(|t| (t.duration - q.position).max(0.0)).unwrap_or(0.0);
                    crate::app::fmt_duration(upcoming + current)
                }
                None => String::new(),
            }
        };
        self.each_player(|p| {
            if p.get_queue_remaining() != text.as_str() {
                p.set_queue_remaining(text.as_str().into());
            }
        });
    }

    /// "Clear": drop everything after the current track but keep playing.
    pub fn clear_upcoming(self: &Rc<Self>) {
        self.stop_radio();
        {
            let mut q = self.q.borrow_mut();
            if let Some(i) = q.index {
                q.tracks.truncate(i + 1);
                q.original = None;
            }
        }
        self.send_next();
        self.refresh_queue();
    }

    /// What a playback report says about this player right now.
    pub fn play_state(&self) -> crate::jellyfin::PlayState {
        let q = self.q.borrow();
        let muted = self.muted_volume.get();
        crate::jellyfin::PlayState {
            track_id: q.current().map(|t| t.id.clone()).unwrap_or_default(),
            position: q.position,
            paused: !q.playing,
            play_session: q.play_session.clone(),
            volume: (muted.unwrap_or(self.cfg.borrow().volume).clamp(0.0, 1.0) * 100.0).round() as u8,
            muted: muted.is_some(),
            repeat: q.repeat,
            shuffle: q.shuffle,
            queue: q.tracks.iter().map(|t| t.id.clone()).collect(),
            queue_index: q.index.unwrap_or(0),
            fm: if q.live { self.fm_reported() } else { None },
            radio: self.radio.borrow().as_ref().filter(|_| !q.live).map(|r| (r.session.clone(), r.title.clone(), r.library.clone())),
        }
    }

    /// Playback reporting keeps Jellyfin's play counts and history accurate, and
    /// lets the user's other devices see (and control) what plays here.
    pub(crate) fn report(&self, event: &'static str, id: &str, position: f64, paused: bool) {
        let Some(c) = self.online() else { return };
        let mut state = self.play_state();
        state.track_id = id.to_string();
        state.position = position;
        state.paused = paused;
        // One after the other, as they happened: sent side by side, a "stopped" overtook the
        // "started" before it, and the server had this silent computer playing (2026-12-17 21:20).
        let queue = self.reports.get_or_init(|| {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            self.rt.spawn(send_reports(rx));
            tx
        });
        let _ = queue.send((c, event, state));
    }

    /// Report soon after a change other devices should see (seek, volume, queue…),
    /// at most once every 300 ms so a volume drag doesn't flood the server.
    pub fn report_soon(&self) {
        if self.report_timer.running() {
            return;
        }
        self.report_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(300), || {
            with_app(|app| {
                let (id, pos, playing, loaded) = {
                    let q = app.q.borrow();
                    (q.current().map(|t| t.id.clone()), q.position, q.playing, q.loaded)
                };
                if let (Some(id), true) = (id, loaded) {
                    app.report("/Progress", &id, pos, !playing);
                }
            })
        });
    }

    /// Replace the queue with exactly these tracks, in this order, and play from
    /// `index` at `start` seconds (music sent from another device).
    pub fn play_exact(self: &Rc<Self>, tracks: Vec<Track>, index: usize, start: f64) {
        if tracks.is_empty() {
            return;
        }
        self.keep_place();
        self.played_here();
        self.stop_radio();
        let index = index.min(tracks.len() - 1);
        {
            let mut q = self.q.borrow_mut();
            q.original = q.shuffle.then(|| tracks.clone());
            q.tracks = tracks;
        }
        self.play_index(index, start, false);
    }

    /// Stop playing (another device took over); the queue stays for later.
    pub fn stop_playback(self: &Rc<Self>) {
        let (id, pos) = {
            let mut q = self.q.borrow_mut();
            if !q.loaded {
                return;
            }
            q.playing = false;
            q.loaded = false;
            q.next = None;
            (q.current().map(|t| t.id.clone()), q.position)
        };
        self.engine.stop();
        if let Some(id) = id {
            self.report("/Stopped", &id, pos, true);
        }
        self.playing_changed();
        self.persist_queue();
    }

    /// A volume change from another device.
    pub fn set_volume_remote(self: &Rc<Self>, v: f32) {
        self.set_volume(v);
        self.save();
    }

    pub fn set_muted(self: &Rc<Self>, muted: bool) {
        match (muted, self.muted_volume.get()) {
            (true, None) => {
                self.muted_volume.set(Some(self.cfg.borrow().volume));
                self.engine.set_volume(0.0);
                self.each_player(|p| p.set_volume(0.0));
                self.report_soon();
            }
            (false, Some(v)) => self.set_volume(v),
            _ => {}
        }
    }

    pub fn set_repeat(self: &Rc<Self>, r: i32) {
        let r = r.clamp(0, 2);
        self.q.borrow_mut().repeat = r;
        self.cfg.borrow_mut().repeat = r;
        self.each_player(|p| p.set_repeat(r));
        self.send_next();
        self.report_soon();
    }

    // ------------------------------------------------------------ OS media controls

    pub fn publish_metadata(&self) {
        // While following another device, the OS shows that device's track.
        let shown = self.shown_track();
        // On a station: the name of what is on air, and the station, never the song's album.
        let station = self.shown_station();
        let mut media = self.media.borrow_mut();
        let Some(m) = media.as_mut() else { return };
        match shown.as_ref() {
            Some(t) => {
                let cover = self.image_file_url(&t.image_id);
                let _ = m.set_metadata(souvlaki::MediaMetadata {
                    title: Some(&t.title),
                    artist: Some(station.as_deref().unwrap_or(&t.artist)),
                    album: Some(station.as_deref().unwrap_or(&t.album)),
                    cover_url: cover.as_deref(),
                    // Live: no length, nothing to seek in.
                    duration: (t.duration > 0.0 && station.is_none()).then(|| Duration::from_secs_f64(t.duration)),
                });
            }
            None => {
                let _ = m.set_metadata(souvlaki::MediaMetadata::default());
            }
        }
    }

    pub fn publish_playback(&self) {
        let (has, playing, position) = if self.target.borrow().is_some() {
            let v = self.remote_view.borrow();
            (v.now.is_some(), v.now.as_ref().map(|n| !n.paused).unwrap_or(false), v.position())
        } else {
            let q = self.q.borrow();
            (q.current().is_some(), q.playing, q.position)
        };
        let mut media = self.media.borrow_mut();
        let Some(m) = media.as_mut() else { return };
        let progress = Some(souvlaki::MediaPosition(Duration::from_secs_f64(position.max(0.0))));
        let _ = m.set_playback(if !has {
            souvlaki::MediaPlayback::Stopped
        } else if playing {
            souvlaki::MediaPlayback::Playing { progress }
        } else {
            souvlaki::MediaPlayback::Paused { progress }
        });
    }

    pub fn on_media_key(self: &Rc<Self>, ev: souvlaki::MediaControlEvent) {
        use souvlaki::{MediaControlEvent as E, SeekDirection};
        let remote = self.target.borrow().is_some();
        let pos = if remote { self.remote_view.borrow().position() } else { self.q.borrow().position };
        match ev {
            // "Play" must never pause: while following, it resumes the other device.
            E::Play if remote => {
                self.remote_set_playing(true);
            }
            E::Play => {
                // A station being tried again is already wanted on: toggling would stop that.
                if !self.q.borrow().playing && !self.fm_waiting() {
                    self.toggle()
                }
            }
            E::Pause => self.set_playing(false),
            E::Toggle => self.toggle(),
            E::Next => self.next(),
            E::Previous => self.previous(),
            E::Stop => self.set_playing(false),
            E::Seek(SeekDirection::Forward) => self.seek(pos + 10.0),
            E::Seek(SeekDirection::Backward) => self.seek((pos - 10.0).max(0.0)),
            E::SeekBy(SeekDirection::Forward, d) => self.seek(pos + d.as_secs_f64()),
            E::SeekBy(SeekDirection::Backward, d) => self.seek((pos - d.as_secs_f64()).max(0.0)),
            E::SetPosition(p) => self.seek(p.0.as_secs_f64()),
            E::SetVolume(v) => {
                self.set_volume(v as f32);
                self.save();
            }
            E::Raise => self.show_main(),
            E::Quit => self.quit(),
            E::OpenUri(_) => {}
        }
    }

    // ------------------------------------------------------------ misc

    /// Called twice a second: sleep timer and download progress.
    pub fn tick(self: &Rc<Self>) {
        self.party_tick();
        self.fm_keep_up();
        self.fm_page_tick();
        // Catches what has no hook of its own: the window hidden, another device taking over.
        self.tuner_sync(false);
        let sleep = self.q.borrow().sleep_until;
        if let Some(until) = sleep {
            let now = Instant::now();
            if now >= until {
                self.q.borrow_mut().sleep_until = None;
                self.each_player(|p| p.set_sleep_text("".into()));
                self.set_playing(false);
                self.toast("Sleep timer: playback paused");
            } else {
                let left = (until - now).as_secs();
                let text = if left >= 60 { format!("{}m", left.div_ceil(60)) } else { format!("{left}s") };
                self.each_player(|p| p.set_sleep_text(text.as_str().into()));
            }
        }
        if !self.downloads.borrow().jobs.is_empty() {
            self.refresh_jobs();
        }
    }

    pub fn set_sleep(&self, minutes: i32) {
        let mut q = self.q.borrow_mut();
        if minutes <= 0 {
            q.sleep_until = None;
            self.each_player(|p| p.set_sleep_text("".into()));
        } else {
            q.sleep_until = Some(Instant::now() + Duration::from_secs(minutes as u64 * 60));
        }
    }

    pub fn show_main(&self) {
        let _ = self.ui.show();
        self.ui.window().set_minimized(false);
    }

    pub fn show_player_window(&self) {
        let _ = self.mini.show();
        self.mini.window().set_minimized(false);
        self.mini_in_front.set(true);
        // The main window's sidebar artwork rolls away while the mini player shows it (Adaptive).
        self.ui.global::<Player>().set_mini_open(true);
    }

    /// One of this app's windows gained or lost the keyboard. When neither has it the
    /// listener is in another app, whose windows may now cover the mini player.
    pub fn window_focus(&self, mini: bool, has: bool) {
        let mut f = self.focus.get();
        if mini { f.1 = has } else { f.0 = has }
        self.focus.set(f);
        if mini && has {
            self.mini_in_front.set(true);
        } else if !has {
            // Focus passing between our two windows arrives as a loss, then a gain.
            slint::Timer::single_shot(std::time::Duration::from_millis(150), || {
                with_app(|app| {
                    if app.focus.get() == (false, false) {
                        app.mini_in_front.set(false);
                    }
                })
            });
        }
    }

    pub fn hide_player_window(&self) {
        // The show is a mode of this window; it does not outlive it.
        self.close_show();
        let _ = self.mini.hide();
        self.mini_in_front.set(false);
        self.ui.global::<Player>().set_mini_open(false);
    }

    /// Tint the mini player with the colours of cover `id` (none: neutral).
    pub fn set_art_colors(&self, id: &str, img: Option<&slint::Image>) {
        let key = if img.is_some() { id } else { "" };
        if *self.art_colors_for.borrow() == key && !key.is_empty() {
            return;
        }
        *self.art_colors_for.borrow_mut() = key.to_string();
        let c = img.map(crate::art_color::from_image).unwrap_or_default();
        self.each_player(|p| {
            p.set_art_bg(c.bg);
            p.set_art_deep(c.deep);
            p.set_art_accent(c.accent);
        });
    }

    /// Run `f` for the player state of both windows (browser and player).
    pub fn each_player(&self, f: impl Fn(&Player)) {
        f(&self.ui.global::<Player>());
        f(&self.mini.global::<Player>());
    }

    pub fn quit(&self) {
        let prev = {
            let q = self.q.borrow();
            q.current().filter(|_| q.loaded).map(|t| (t.id.clone(), q.position))
        };
        if let Some((id, pos)) = prev {
            if let Some(c) = self.online() {
                let mut state = self.play_state();
                state.track_id = id;
                state.position = pos;
                let _ = self.rt.block_on(async {
                    tokio::time::timeout(Duration::from_secs(2), c.report("/Stopped", &state)).await
                });
            }
        }
        self.cfg.borrow_mut().panel = self.ui.global::<Player>().get_panel();
        self.persist_queue();
        let _ = slint::quit_event_loop();
    }

    /// Select music library `to`. Nothing is lost: this library's queue, place in it and radio
    /// are put aside, and the new library's come back (paused), or an empty queue if it has none.
    /// What the pages show came from the old library, so they load anew.
    pub fn switch_library(self: &Rc<Self>, to: Option<String>) {
        let prev = {
            let q = self.q.borrow();
            q.current().filter(|_| q.loaded).map(|t| (t.id.clone(), q.position))
        };
        if let Some((id, pos)) = prev {
            self.report("/Stopped", &id, pos, false);
        }
        self.engine.stop();
        self.stop_fm();
        // Loads still under way (a radio starting, an album to play) belong to the old library.
        self.library_gen.set(self.library_gen.get() + 1);
        let current = self.saved_queue();
        // The new library's queue and radio go to `queue` and `radio`, which restore_queue reads.
        self.cfg.borrow_mut().switch_library(to.clone(), current);
        if let Some(c) = self.client.borrow_mut().as_mut() {
            c.library = to;
        }
        {
            let mut q = self.q.borrow_mut();
            let (shuffle, repeat) = (q.shuffle, q.repeat);
            *q = Queue { shuffle, repeat, counter: q.counter, ..Default::default() };
        }
        self.restore_queue();
        self.save();
    }

    /// Restore the queue saved by the previous session (paused).
    pub fn restore_queue(self: &Rc<Self>) {
        let (tracks, index, position, shuffle, repeat) = {
            let c = self.cfg.borrow();
            (c.queue.clone(), c.queue_index, c.position, c.shuffle, c.repeat)
        };
        // Its radio, if one was feeding it: the session (or, expired, a new one from a recent
        // song in the radio's library) tops it up once it plays.
        let radio = self.cfg.borrow().radio.clone().map(Radio::from);
        *self.radio.borrow_mut() = radio;
        self.radio_changed();
        {
            let mut q = self.q.borrow_mut();
            q.shuffle = shuffle;
            q.repeat = repeat;
            if !tracks.is_empty() {
                q.index = Some(index.min(tracks.len() - 1));
                q.position = position;
                q.tracks = tracks;
            }
        }
        self.each_player(|p| {
            p.set_shuffle(shuffle);
            p.set_repeat(repeat);
        });
        self.restore_fm();
        self.now_playing_changed();
        self.refresh_queue();
    }
}

/// Bridge from the audio thread to the UI thread.
pub fn forward_engine_event(ev: Event) {
    let _ = slint::invoke_from_event_loop(move || with_app(|app| app.on_engine(ev)));
}

#[allow(dead_code)]
fn _route_marker(_: Route) {}

/// Which way the Next Up list moved between two shown queues, each given as
/// (current track id, upcoming ids): 1 = one track forwards, -1 = one back, 0 = anything
/// else (a jump, a different queue, an edit), which is shown without sliding.
pub fn queue_shift(old: &(Option<String>, Vec<String>), new: &(Option<String>, Vec<String>)) -> i32 {
    if old == new {
        return 0;
    }
    let (old_cur, old_up) = old;
    let (new_cur, new_up) = new;
    // The shared part must match; the far end may differ (a radio adds, a window moves).
    let same = |a: &[String], b: &[String]| a.iter().zip(b).all(|(x, y)| x == y);
    if let (Some(nc), Some(first)) = (new_cur, old_up.first()) {
        if nc == first && same(&old_up[1..], new_up) {
            return 1;
        }
    }
    if let (Some(oc), Some(first)) = (old_cur, new_up.first()) {
        if oc == first && new_cur.is_some() && same(old_up, &new_up[1..]) {
            return -1;
        }
    }
    0
}

#[cfg(test)]
mod report_tests {
    use super::outdated;

    #[test]
    fn only_progress_gives_way_to_newer_reports() {
        assert!(outdated("/Progress", ["/Progress"].into_iter()));
        assert!(outdated("/Progress", ["/Stopped"].into_iter()));
        assert!(!outdated("/Progress", [].into_iter()));
        // Starts and stops count plays: each is sent, in order.
        assert!(!outdated("", ["/Stopped"].into_iter()));
        assert!(!outdated("/Stopped", [""].into_iter()));
    }
}

#[cfg(test)]
mod shift_tests {
    use super::queue_shift;

    fn q(cur: &str, up: &[&str]) -> (Option<String>, Vec<String>) {
        ((!cur.is_empty()).then(|| cur.to_string()), up.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn next_and_previous_slide() {
        assert_eq!(queue_shift(&q("a", &["b", "c", "d"]), &q("b", &["c", "d"])), 1);
        assert_eq!(queue_shift(&q("b", &["c", "d"]), &q("a", &["b", "c", "d"])), -1);
        // Last upcoming track, and a followed device whose window moves on.
        assert_eq!(queue_shift(&q("a", &["b"]), &q("b", &[])), 1);
        assert_eq!(queue_shift(&q("a", &["b", "c"]), &q("b", &["c", "d"])), 1);
        assert_eq!(queue_shift(&q("b", &["c", "d"]), &q("a", &["b", "c"])), -1);
        // Previous from an empty Next Up.
        assert_eq!(queue_shift(&q("b", &[]), &q("a", &["b"])), -1);
    }

    #[test]
    fn other_changes_do_not_slide() {
        // Jumps, other queues, edits, repeat-one and refreshes.
        assert_eq!(queue_shift(&q("a", &["b", "c", "d"]), &q("c", &["d"])), 0);
        assert_eq!(queue_shift(&q("a", &["b", "c"]), &q("x", &["y", "z"])), 0);
        assert_eq!(queue_shift(&q("a", &["b", "c"]), &q("a", &["c"])), 0);
        assert_eq!(queue_shift(&q("a", &["b", "c"]), &q("a", &["x", "b", "c"])), 0);
        assert_eq!(queue_shift(&q("a", &["b"]), &q("a", &["b"])), 0);
        assert_eq!(queue_shift(&q("a", &["a", "a"]), &q("a", &["a", "a"])), 0);
        assert_eq!(queue_shift(&q("", &[]), &q("a", &["b"])), 0);
        assert_eq!(queue_shift(&q("a", &["b"]), &q("", &[])), 0);
    }
}
