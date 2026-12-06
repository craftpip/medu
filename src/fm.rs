//! MĒDU FM: stations that are always on air (MĒDU Server).
//!
//! The server runs each station on its own clock. Tuning in fills the queue with the song on
//! air and the ones planned after it, and plays the first from where the clock says it has
//! got to. Songs then follow each other as usual. The queue is topped up from the station,
//! and the player keeps to the station's clock (after buffering, a pause, or a song whose real
//! length differs from what Jellyfin says). Skipping, seeking, shuffle and repeat do nothing
//! while live. Playing anything else, or changing the queue, leaves the station.

use crate::app::App;
use slint::ComponentHandle;
use crate::medu::{FmStation, OnAir};
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

/// Ask the station for more songs once this few are left after the current one.
const LOW_WATER: usize = 2;
/// Off the station's clock by more than this (seconds): catch up.
const DRIFT: f64 = 3.0;

/// The station this device is tuned to.
pub struct Live {
    pub id: String,
    pub name: String,
    /// Server clock minus this device's clock (ms).
    offset: i64,
    /// When each queued song starts on the station's clock (ms), by queue position.
    starts: Vec<i64>,
    fetching: bool,
}

fn local_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Where the station is in a song that started at `start`, in seconds, at `server_now`.
pub fn position_in(start: i64, server_now: i64) -> f64 {
    (server_now - start) as f64 / 1000.0
}

/// What to play on tuning in: the songs from the one on air now, and where to start it. A song
/// that has all but ended gives way to the next.
pub fn tune_plan(on_air: &[OnAir], server_now: i64) -> Option<(usize, f64)> {
    on_air.iter().enumerate().find_map(|(i, o)| {
        let at = position_in(o.start, server_now);
        (at < o.seconds - 1.0).then_some((i, at.max(0.0)))
    })
}

/// What a station's dial shows: "98.3 Midnight FM", or the name alone.
pub fn label(s: &FmStation) -> String {
    if s.frequency.is_empty() {
        s.name.clone()
    } else {
        format!("{} {}", s.frequency, s.name)
    }
}

impl App {
    pub fn fm_active(&self) -> bool {
        self.fm.borrow().is_some()
    }

    /// Tune in to station `id`: play what is on air now, from where it has got to.
    pub fn tune_fm(self: &Rc<Self>, id: String) {
        if self.target.borrow().is_some() {
            self.toast("FM plays on this device: switch playback here first");
            self.tuner_failed(&id);
            return;
        }
        let Some(c) = self.online() else {
            self.toast("FM needs a connection to your MĒDU Server");
            self.tuner_failed(&id);
            return;
        };
        self.toast_busy("Tuning in…", "");
        self.tuner_tuning();
        let ask = self.tuner.asked_for.get() + 1;
        self.tuner.asked_for.set(ask);
        self.task(move |app| async move {
            let asked = local_ms();
            let want = id.clone();
            let result = app.bg(async move { c.fm_station(&want).await }).await;
            let answered = local_ms();
            if app.tuner.asked_for.get() != ask {
                // Another station was asked for meanwhile: that one is played, not this.
                app.tuner_overtaken(&id);
                return;
            }
            let station = match result {
                Some(Ok(s)) => s,
                other => {
                    if let Some(Err(e)) = other {
                        eprintln!("MĒDU FM: tuning in failed: {e:#}");
                    }
                    app.toast("That station can't be tuned in right now");
                    app.tuner_failed(&id);
                    return;
                }
            };
            // The server answered half way through the round trip, as near as we can tell.
            let offset = station.server_time - (asked + answered) / 2;
            app.fm_play(station, offset);
        });
    }

    fn fm_play(self: &Rc<Self>, station: FmStation, offset: i64) {
        let Some((first, at)) = tune_plan(&station.on_air, local_ms() + offset) else {
            self.toast("That station has nothing on air right now");
            self.tuner_failed(&station.id);
            return;
        };
        let on_air = &station.on_air[first..];
        // Leave any radio or station that was playing, then be live before the first song is
        // asked for: what follows it is the station's next song, whatever repeat is set to.
        self.keep_place();
        self.stop_radio();
        {
            let mut q = self.q.borrow_mut();
            q.tracks = on_air.iter().map(|o| o.track.clone()).collect();
            q.original = None;
            q.live = true;
        }
        self.cfg.borrow_mut().fm_live = Some((station.id.clone(), label(&station)));
        *self.fm.borrow_mut() = Some(Live {
            id: station.id.clone(),
            name: label(&station),
            offset,
            starts: on_air.iter().map(|o| o.start).collect(),
            fetching: false,
        });
        self.play_index(0, at, false);
        self.toast(format!("Live: {}", label(&station)));
        self.fm_changed();
    }

    /// Leave the station; the queue stays as it is.
    /// Leave the station. Its songs go with it: they are the station's plan, never ordinary
    /// songs to be played or sought in, so whatever comes next starts from an empty player.
    pub fn stop_fm(&self) {
        if self.fm.borrow_mut().take().is_some() {
            let id = {
                let mut q = self.q.borrow_mut();
                q.live = false;
                let id = q.loaded.then(|| q.current().map(|t| t.id.clone())).flatten();
                q.tracks.clear();
                q.original = None;
                q.index = None;
                q.position = 0.0;
                q.playing = false;
                q.loaded = false;
                q.next = None;
                id
            };
            if id.is_some() {
                self.engine.stop();
            }
            self.cfg.borrow_mut().fm_live = None;
            self.fm_changed();
            self.playing_changed();
            self.refresh_queue();
            // The now-playing card, once whatever left the station has done its part.
            slint::Timer::single_shot(std::time::Duration::ZERO, || crate::app::with_app(|app| app.now_playing_changed()));
            self.persist_queue();
        }
    }

    /// After a restart: still on the station that was live. Nothing is known yet of its
    /// clock, so Play tunes in afresh (see `fm_resume`).
    pub fn restore_fm(&self) {
        let Some((id, name)) = self.cfg.borrow().fm_live.clone() else { return };
        if self.q.borrow().tracks.is_empty() {
            return;
        }
        self.q.borrow_mut().live = true;
        *self.fm.borrow_mut() = Some(Live { id, name, offset: 0, starts: Vec::new(), fetching: false });
        self.fm_changed();
    }

    /// The player shows the station, and that it's live, instead of the queue's time left.
    pub fn fm_changed(&self) {
        // Showing another device: whether it is on a station, as it says.
        let remote = self.remote_fm();
        let live = match &remote {
            Some(r) => r.as_ref().map(|s| s.label()),
            None => self.fm.borrow().as_ref().map(|l| l.name.clone()),
        };
        // The queue header is narrow: the station's name is on its tile and in the toast.
        let label = match &live {
            Some(_) => "Live",
            None if self.radio_active() => "Radio",
            None => "",
        };
        self.each_player(|p| {
            p.set_live(live.is_some());
            p.set_live_name(live.clone().unwrap_or_default().into());
            p.set_radio(label.into());
        });
        if let Some(r) = remote {
            let mhz = r.and_then(|s| crate::tuner::wanted(&s.frequency)).map(|t| t as f32 / 10.0).unwrap_or(0.0);
            self.each_player(|p| p.set_live_mhz(mhz));
            return;
        }
        self.refresh_fm_live();
        self.tuner_sync(false);
    }

    /// While another device is shown in the player: the station it is on (Some(None): none).
    /// None while this device is shown.
    pub fn remote_fm(&self) -> Option<Option<crate::party::LiveStation>> {
        self.target.borrow().as_ref()?;
        Some(self.remote_view.borrow().now.as_ref().and_then(|n| n.fm.clone()))
    }

    /// The station this device is tuned to, for its reports.
    pub fn fm_reported(&self) -> Option<crate::party::LiveStation> {
        let live = self.fm.borrow();
        let live = live.as_ref()?;
        let station = self.fm_stations.borrow().iter().find(|s| s.id == live.id).cloned();
        Some(match station {
            Some(s) => crate::party::LiveStation { id: s.id, name: s.name, frequency: s.frequency },
            None => crate::party::LiveStation { id: live.id.clone(), name: live.name.clone(), frequency: String::new() },
        })
    }

    /// Resuming a station goes back to what is on air now, as a radio does. While the song
    /// that was paused is still on air that is only a jump within it (false: the caller just
    /// plays on, and `fm_keep_up` catches up with the clock); otherwise the station is asked
    /// again.
    pub fn fm_resume(self: &Rc<Self>) -> bool {
        let still_on = {
            let fm = self.fm.borrow();
            let q = self.q.borrow();
            match (fm.as_ref(), q.index) {
                (Some(live), Some(i)) if q.loaded => {
                    let at = live.starts.get(i).map(|s| position_in(*s, local_ms() + live.offset));
                    let length = q.current().map(|t| t.duration).unwrap_or(0.0);
                    at.is_some_and(|at| at >= 0.0 && at < length - 5.0)
                }
                _ => false,
            }
        };
        if still_on {
            return false;
        }
        let id = self.fm.borrow().as_ref().map(|l| l.id.clone());
        match id {
            Some(id) => {
                self.tune_fm(id);
                true
            }
            None => false,
        }
    }

    /// Keep to the station's clock, and top the queue up. Called on every song change and
    /// every second or so.
    pub fn fm_keep_up(self: &Rc<Self>) {
        // Not while the song is still on its way: a seek then would cut the loading short,
        // and it would never arrive.
        let arrived = self.tuner_heard();
        let (expected, left) = {
            let fm = self.fm.borrow();
            // Restored after a restart and not tuned in yet: no clock to keep to.
            let Some(live) = fm.as_ref().filter(|l| !l.starts.is_empty()) else { return };
            let q = self.q.borrow();
            let Some(i) = q.index else { return };
            let left = q.tracks.len().saturating_sub(i + 1);
            let expected = live.starts.get(i).map(|s| position_in(*s, local_ms() + live.offset));
            let duration = q.current().map(|t| t.duration).unwrap_or(0.0);
            // Only within the song: a song this listener can't play leaves a gap before the
            // next, which is waited out by playing the next one early.
            let expected = expected.filter(|e| arrived && q.loaded && q.playing && *e >= 0.0 && *e < duration - 2.0 && (e - q.position).abs() > DRIFT);
            (expected, left)
        };
        if let Some(at) = expected {
            self.q.borrow_mut().position = at;
            self.engine.seek(at);
            self.send_next();
            self.each_player(|p| p.set_position(at as f32));
        }
        if left <= LOW_WATER {
            self.fm_fetch();
        }
    }

    fn fm_fetch(self: &Rc<Self>) {
        let id = {
            let mut fm = self.fm.borrow_mut();
            let Some(live) = fm.as_mut().filter(|l| !l.fetching) else { return };
            live.fetching = true;
            live.id.clone()
        };
        let Some(c) = self.online() else {
            if let Some(l) = self.fm.borrow_mut().as_mut() {
                l.fetching = false;
            }
            return;
        };
        self.task(|app| async move {
            let want = id.clone();
            let result = app.bg(async move { c.fm_station(&want).await }).await;
            let fresh: Vec<OnAir> = {
                let mut fm = app.fm.borrow_mut();
                // Tuned elsewhere (or off) while we waited.
                let Some(live) = fm.as_mut().filter(|l| l.id == id) else { return };
                live.fetching = false;
                let Some(Ok(station)) = result else { return };
                let last = live.starts.last().copied().unwrap_or(i64::MIN);
                let fresh: Vec<OnAir> = station.on_air.into_iter().filter(|o| o.start > last).collect();
                live.starts.extend(fresh.iter().map(|o| o.start));
                fresh
            };
            if fresh.is_empty() {
                return;
            }
            app.q.borrow_mut().tracks.extend(fresh.into_iter().map(|o| o.track));
            app.send_next();
            app.refresh_queue();
            app.update_remaining();
        });
    }

    // ------------------------------------------------------------ the FM page

    /// Show these stations on the FM page (`note` when there are none to show).
    pub fn set_fm_stations(&self, mut list: Vec<FmStation>, note: &str) {
        // Up the dial: by frequency, then those without one, by name.
        list.sort_by(|a, b| {
            let f = |s: &FmStation| s.frequency.trim().parse::<f64>().ok().filter(|f| f.is_finite());
            match (f(a), f(b)) {
                (Some(x), Some(y)) => x.total_cmp(&y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            }
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        let now = local_ms();
        // When the first song on air ends, as this device's clock has it: the page reloads then.
        let due = list
            .iter()
            .filter_map(|s| s.on_air.first().map(|o| o.start + (o.seconds * 1000.0) as i64 - s.server_time + now))
            .min()
            .unwrap_or(i64::MAX);
        self.fm_page_due.set(due);
        *self.fm_stations.borrow_mut() = list;
        self.ui.global::<crate::Lib>().set_fm_note(note.into());
        self.refresh_fm_live();
        self.tuner_stations();
    }

    /// Redraw the station cards (which one is live, covers that arrived).
    pub fn refresh_fm_live(&self) {
        use slint::{Model, ModelRc, VecModel};
        let live = self.fm.borrow().as_ref().map(|l| l.id.clone());
        let images = self.images.borrow();
        let rows: Vec<crate::FmCard> = self
            .fm_stations
            .borrow()
            .iter()
            .map(|s| {
                let (tint, deep) = crate::radios::colors(&s.id);
                let now = s.on_air.first().map(|o| &o.track);
                let image_id = now.map(|t| t.image_id.clone()).unwrap_or_default();
                let image = images.get(&image_id).cloned();
                crate::FmCard {
                    id: s.id.as_str().into(),
                    name: s.name.as_str().into(),
                    frequency: s.frequency.as_str().into(),
                    description: s.description.as_str().into(),
                    title: now.map(|t| t.title.as_str()).unwrap_or("").into(),
                    artist: now.map(|t| t.artist.as_str()).unwrap_or("").into(),
                    image_id: image_id.as_str().into(),
                    has_image: image.is_some(),
                    image: image.unwrap_or_default(),
                    tint,
                    deep,
                    live: live.as_deref() == Some(s.id.as_str()),
                }
            })
            .collect();
        let lib = self.ui.global::<crate::Lib>();
        let model = lib.get_fm_stations();
        let same = model.row_count() == rows.len() && rows.iter().enumerate().all(|(i, r)| model.row_data(i).as_ref() == Some(r));
        if !same {
            lib.set_fm_stations(ModelRc::from(std::rc::Rc::new(VecModel::from(rows))));
        }
    }

    /// The FM page reloads when a song on air ends, so it shows what is on now.
    pub fn fm_page_tick(self: &Rc<Self>) {
        if self.route() != crate::app::Route::Page(crate::app::P_FM) || local_ms() < self.fm_page_due.get() {
            return;
        }
        // Not again until this load answers (or in a minute, should it fail quietly).
        self.fm_page_due.set(local_ms() + 60_000);
        self.load_fm();
    }

    /// The FM page: every station this listener can hear, with what's on air.
    pub fn load_fm(self: &Rc<Self>) {
        let Some(c) = self.online().filter(|c| c.medu()) else {
            self.set_fm_stations(Vec::new(), "FM stations come from a MĒDU Server.");
            return;
        };
        self.task(|app| async move {
            match app.fetch(async move { c.fm_stations().await }).await {
                Some(list) => {
                    let note = if list.is_empty() { "No stations on air yet.\nYour server's administrator sets them up on the MĒDU Server dashboard, under FM stations." } else { "" };
                    app.set_fm_stations(list, note);
                }
                None => app.set_fm_stations(Vec::new(), "Stations can't be loaded.\nIs your MĒDU Server up to date?"),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jellyfin::Track;

    fn song(id: &str, start: i64, seconds: f64) -> OnAir {
        OnAir { track: Track { id: id.into(), ..Default::default() }, start, seconds }
    }

    #[test]
    fn tuning_in_starts_part_way_through_the_song_on_air() {
        let on_air = [song("a", 10_000, 200.0), song("b", 210_000, 180.0)];
        assert_eq!(tune_plan(&on_air, 70_000), Some((0, 60.0)));
        // Its last second: the next song instead, from its start.
        assert_eq!(tune_plan(&on_air, 209_500), Some((1, 0.0)));
        assert_eq!(tune_plan(&on_air, 400_000), None);
    }

    #[test]
    fn the_dial_shows_the_frequency_when_there_is_one() {
        let mut s = FmStation { name: "Midnight".into(), ..Default::default() };
        assert_eq!(label(&s), "Midnight");
        s.frequency = "98.3".into();
        assert_eq!(label(&s), "98.3 Midnight");
    }
}
