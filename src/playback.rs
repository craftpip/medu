//! Queue handling and everything that reacts to the audio engine.

use crate::app::{with_app, App, Route, L_QHISTORY, L_QUEUE};
use crate::audio::{Event, Source, TrackReq};
use crate::jellyfin::Track;
use crate::*;
use rand::seq::SliceRandom;
use slint::ComponentHandle;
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
        }
    }
}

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

impl App {
    // ------------------------------------------------------------ engine requests

    fn request(&self, track: &Track, token: u64) -> Option<TrackReq> {
        let cfg = self.cfg.borrow();
        let gain = match (cfg.normalize, track.gain_db) {
            (true, Some(db)) => 10f32.powf(db / 20.0).clamp(0.1, 4.0),
            _ => 1.0,
        };
        let source = if let Some(path) = self.downloads.borrow().path(&track.id) {
            Source::File(path)
        } else {
            if cfg.offline {
                return None;
            }
            let client = self.client.borrow().clone()?;
            Source::Http {
                url: client.stream_url(&track.id, cfg.quality),
                auth: client.auth(),
                cache: self.paths.streams.join(format!("{}-{}.bin", track.id, cfg.quality.tag())),
            }
        };
        Some(TrackReq { token, source, gain, duration: track.duration })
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
            self.request(&track, token).map(|r| (r, i))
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

    pub fn play_index(self: &Rc<Self>, index: usize, start: f64, paused: bool) {
        let prev = {
            let q = self.q.borrow();
            q.current().filter(|_| q.loaded).map(|t| (t.id.clone(), q.position))
        };
        if let Some((id, pos)) = prev {
            self.report("/Stopped", &id, pos, false);
        }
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
        let (loaded, playing, index, position) = {
            let q = self.q.borrow();
            (q.loaded, q.playing, q.index, q.position)
        };
        let Some(index) = index else { return };
        if !loaded {
            self.play_index(index, position, false);
            return;
        }
        self.set_playing(!playing);
    }

    pub fn set_playing(self: &Rc<Self>, playing: bool) {
        {
            let mut q = self.q.borrow_mut();
            if !q.loaded || q.playing == playing {
                return;
            }
            q.playing = playing;
        }
        self.engine.set_paused(!playing);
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
    }

    pub fn set_volume(&self, v: f32) {
        let v = v.clamp(0.0, 1.0);
        self.cfg.borrow_mut().volume = v;
        self.engine.set_volume(v);
        self.each_player(|p| p.set_volume(v));
    }

    pub fn toggle_shuffle(self: &Rc<Self>) {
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
    }

    pub fn cycle_repeat(self: &Rc<Self>) {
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
    }

    // ------------------------------------------------------------ queue editing

    pub fn queue_insert_next(self: &Rc<Self>, tracks: Vec<Track>) {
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

    pub fn clear_queue(self: &Rc<Self>) {
        let prev = {
            let q = self.q.borrow();
            q.current().filter(|_| q.loaded).map(|t| (t.id.clone(), q.position))
        };
        if let Some((id, pos)) = prev {
            self.report("/Stopped", &id, pos, false);
        }
        self.engine.stop();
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
        let (upcoming, history) = {
            let q = self.q.borrow();
            match q.index {
                Some(i) => {
                    let mut history = q.tracks[..i.min(q.tracks.len())].to_vec();
                    history.reverse();
                    (q.tracks.get(i + 1..).map(|t| t.to_vec()).unwrap_or_default(), history)
                }
                None => (q.tracks.clone(), Vec::new()),
            }
        };
        self.set_list(L_QUEUE, upcoming, false);
        self.set_list(L_QHISTORY, history, false);
        self.update_remaining();

        // Slide the list one row when the current track moved forwards or backwards.
        let index = self.q.borrow().index;
        let shift = match (self.shown_index.replace(index), index) {
            (Some(old), Some(new)) if new > old => 1,
            (Some(old), Some(new)) if new < old => -1,
            _ => 0,
        };
        if shift != 0 {
            self.each_player(|p| p.set_queue_shift(shift));
            self.shift_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(30), || {
                with_app(|app| app.each_player(|p| p.set_queue_shift(0)));
            });
        }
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

    pub fn persist_queue(&self) {
        {
            let q = self.q.borrow();
            let mut cfg = self.cfg.borrow_mut();
            // Keep the saved queue to a sensible size.
            let start = q.index.unwrap_or(0).saturating_sub(100);
            let end = (start + 600).min(q.tracks.len());
            cfg.queue = q.tracks[start.min(end)..end].to_vec();
            cfg.queue_index = q.index.unwrap_or(0).saturating_sub(start);
            cfg.position = q.position;
        }
        self.save();
    }

    // ------------------------------------------------------------ engine events

    pub fn on_engine(self: &Rc<Self>, ev: Event) {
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
                        Some(finished)
                    } else {
                        return;
                    }
                };
                if let Some(finished) = advanced {
                    if let Some((id, dur)) = finished {
                        self.report("/Stopped", &id, dur, false);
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
                self.each_player(|p| p.set_position(secs as f32));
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
                if is_next {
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

    fn playing_changed(&self) {
        let playing = self.q.borrow().playing;
        self.each_player(|p| p.set_playing(playing));
        if let Some(t) = self.tray.borrow().as_ref() {
            t.set_playing(playing);
        }
        self.publish_playback();
    }

    /// The current track changed: refresh everything that displays it.
    pub fn now_playing_changed(self: &Rc<Self>) {
        let (track, index, position, loaded) = {
            let mut q = self.q.borrow_mut();
            q.play_session = uuid::Uuid::new_v4().simple().to_string();
            q.last_report = Instant::now();
            (q.current().cloned(), q.index, q.position, q.loaded)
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
        if let Some(tray) = self.tray.borrow().as_ref() {
            tray.set_now_playing(track.as_ref().map(|t| format!("{} — {}", t.title, t.artist)).unwrap_or_default().into());
        }
        if let Some(t) = &track {
            if img.is_none() {
                self.need_image(t.image_id.clone());
            }
            if loaded {
                self.report("", &t.id, position, false);
            }
        }
        self.playing_changed();
        self.publish_metadata();
        self.update_remaining();
    }

    /// Time left in the queue, shown next to the queue title.
    pub fn update_remaining(&self) {
        let text = {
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

    /// Playback reporting keeps Jellyfin's play counts and history accurate.
    fn report(&self, event: &'static str, id: &str, position: f64, paused: bool) {
        let Some(c) = self.online() else { return };
        let (id, session) = (id.to_string(), self.q.borrow().play_session.clone());
        self.rt.spawn(async move {
            let _ = c.report(event, &id, position, paused, &session).await;
        });
    }

    // ------------------------------------------------------------ OS media controls

    pub fn publish_metadata(&self) {
        let q = self.q.borrow();
        let mut media = self.media.borrow_mut();
        let Some(m) = media.as_mut() else { return };
        match q.current() {
            Some(t) => {
                let cover = self.image_file_url(&t.image_id);
                let _ = m.set_metadata(souvlaki::MediaMetadata {
                    title: Some(&t.title),
                    artist: Some(&t.artist),
                    album: Some(&t.album),
                    cover_url: cover.as_deref(),
                    duration: (t.duration > 0.0).then(|| Duration::from_secs_f64(t.duration)),
                });
            }
            None => {
                let _ = m.set_metadata(souvlaki::MediaMetadata::default());
            }
        }
    }

    pub fn publish_playback(&self) {
        let q = self.q.borrow();
        let mut media = self.media.borrow_mut();
        let Some(m) = media.as_mut() else { return };
        let progress = Some(souvlaki::MediaPosition(Duration::from_secs_f64(q.position.max(0.0))));
        let _ = m.set_playback(if q.current().is_none() {
            souvlaki::MediaPlayback::Stopped
        } else if q.playing {
            souvlaki::MediaPlayback::Playing { progress }
        } else {
            souvlaki::MediaPlayback::Paused { progress }
        });
    }

    pub fn on_media_key(self: &Rc<Self>, ev: souvlaki::MediaControlEvent) {
        use souvlaki::{MediaControlEvent as E, SeekDirection};
        let pos = self.q.borrow().position;
        match ev {
            E::Play => {
                if !self.q.borrow().playing {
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
                let session = self.q.borrow().play_session.clone();
                let _ = self.rt.block_on(async {
                    tokio::time::timeout(Duration::from_secs(2), c.report("/Stopped", &id, pos, false, &session)).await
                });
            }
        }
        self.cfg.borrow_mut().panel = self.ui.global::<Player>().get_panel();
        self.persist_queue();
        let _ = slint::quit_event_loop();
    }

    /// Restore the queue saved by the previous session (paused).
    pub fn restore_queue(self: &Rc<Self>) {
        let (tracks, index, position, shuffle, repeat) = {
            let c = self.cfg.borrow();
            (c.queue.clone(), c.queue_index, c.position, c.shuffle, c.repeat)
        };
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
