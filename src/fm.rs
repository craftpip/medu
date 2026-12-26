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
use crate::audio::crossfade::{Crossfade, Shape};
use crate::medu::{FmStation, OnAir, Over};
use std::collections::HashSet;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Ask the station for more songs once this few are left after the current one.
const LOW_WATER: usize = 2;
/// Off the station's clock by more than this (seconds): catch up.
const DRIFT: f64 = 3.0;
/// An item no longer than this (seconds) is spoken, or as good as: an ad, the news, a host's
/// link, a jingle. Its first words are the point of it, so it is always heard from its start.
const SPOKEN: f64 = 90.0;
/// A spoken item that comes on up to this late (seconds) plays from its start all the same,
/// this much behind the station's clock; the next song makes up for it. Later than this, or
/// an item coming on this early, it just follows the clock.
const LATE_OK: f64 = 8.0;
/// A song that starts up to this late (seconds) plays on that far behind the clock: moving
/// it would be heard as a skip, and a file is rarely exactly as long as it is listed.
const LATE_SONG: f64 = DRIFT;
/// Tuning in with this little (seconds) left of the item on air: the next one instead, from
/// its start, a moment early. It is fetched at once and heard whole. (The server gives a
/// studio change a few seconds' notice, then asks everyone tuned in to tune in again.)
const LEAD: f64 = 6.0;
/// Tuning in to a spoken item this few seconds after it began: from its start.
const REWIND: f64 = 4.0;
/// The station can't be reached while the listener wants it on: tried again this often (ms).
const RETRY_MS: i64 = 5_000;
/// A retry under way: no other is started until it answers.
const RETRY_ASKED: i64 = i64::MAX;
/// The server's clock is sampled this many times in a row; the quickest answer counts.
const CLOCK_SAMPLES: usize = 5;
/// Tuning in waits no longer than this for the server's clock (then goes by the station's
/// own answer, as before).
const CLOCK_BUDGET: Duration = Duration::from_millis(1500);
/// While a station is on, its clock is sampled again this often (ms).
const CLOCK_EVERY: i64 = 5 * 60_000;
/// The player is judged against the station's clock this often, and never sooner after it
/// was moved (ms): a seek has to settle before it can be judged.
const JUDGE_EVERY: i64 = 10_000;
/// Further than this (seconds) from the station's clock: put right.
#[allow(dead_code)]
const DRIFT_FINE: f64 = DRIFT;
/// Nor is it put right this close to the item's end (seconds): the next one is due.
#[allow(dead_code)]
const NEAR_END: f64 = 3.0;
/// The player's place must have been heard this many times since it was last judged.
const JUDGE_SAMPLES: usize = 5;
/// An item over the station is fetched and made ready this long before it starts (ms).
const OVER_AHEAD: i64 = 15_000;

/// The station this device is tuned to.
pub struct Live {
    pub id: String,
    pub name: String,
    /// Server clock minus this device's clock (ms).
    offset: i64,
    /// When each queued song starts on the station's clock (ms), by queue position.
    starts: Vec<i64>,
    /// How long each is on air (seconds): less than the song when the studio cut it short.
    lengths: Vec<f64>,
    /// How each comes in over the end of the one before (the server's crossfade), if it does.
    fades: Vec<Option<(f64, Shape)>>,
    /// How far behind the clock (seconds; below 0, ahead) the song at this queue position is
    /// let play, so that it was heard from its start (see `lag_at_start`).
    lag: Option<(usize, f64)>,
    /// How far behind the clock (seconds) the song at this queue position is heard to run.
    behind: Option<(usize, f64)>,
    /// When it was last moved to the clock on playing again after a pause (ms).
    rejoined: i64,
    fetching: bool,
    /// The listener wants the station on but it can't be heard (the server can't be reached,
    /// or what was on air couldn't be played): when to tune in again (this device's clock, ms).
    /// Meanwhile it stays on the station, and nothing it had planned is played.
    retry: Option<i64>,
    /// The listener has been told it can't be reached (once each time).
    told: bool,
    /// When `offset` was last taken from the server's own clock (this device's clock, ms);
    /// None: only as near as a station's answer gives it.
    synced: Option<i64>,
    /// When the server's clock was last asked (ms), and whether that answer is awaited.
    clock_asked: i64,
    syncing: bool,
    /// How far the player was from the station's clock (seconds) each time it said where it
    /// was, for the song at this queue position, since it was last judged.
    heard: (usize, Vec<f64>),
    /// When the player was last judged against the clock, or moved (ms).
    judged: i64,
    over: Overs,
}

/// What the studio plays over the station, and what of it this device has played.
#[derive(Default)]
struct Overs {
    items: Vec<Over>,
    /// Started here: each is played once (one interrupted while it was on is forgotten, so
    /// it picks up again where it has got to).
    started: HashSet<String>,
    /// Being played over the station now.
    on: Option<Over>,
}

impl Live {
    fn new(id: String, name: String, offset: i64) -> Self {
        Live {
            id,
            name,
            offset,
            starts: Vec::new(),
            lengths: Vec::new(),
            fades: Vec::new(),
            lag: None,
            behind: None,
            rejoined: 0,
            fetching: false,
            retry: None,
            told: false,
            synced: None,
            clock_asked: 0,
            syncing: false,
            heard: (0, Vec::new()),
            judged: local_ms(),
            over: Overs::default(),
        }
    }
}

fn local_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Where the station is in a song that started at `start`, in seconds, at `server_now`.
pub fn position_in(start: i64, server_now: i64) -> f64 {
    (server_now - start) as f64 / 1000.0
}

/// What to play on tuning in: the songs from the one on air now, and where to start it. A song
/// that has all but ended gives way to the next, which then starts from its beginning, a
/// moment early; a spoken item only just begun is heard from its start.
pub fn tune_plan(on_air: &[OnAir], server_now: i64) -> Option<(usize, f64)> {
    let last = on_air.len().checked_sub(1)?;
    on_air.iter().enumerate().find_map(|(i, o)| {
        let at = position_in(o.start, server_now);
        let left = o.seconds - at;
        // Cut short in the studio: it ends when the clock says, not when the song does.
        let cut = o.seconds < o.track.duration - DRIFT;
        let ending = left < 1.0 || (i < last && left < LEAD && (cut || at > REWIND));
        if ending {
            return None;
        }
        let at = if o.seconds <= SPOKEN && at <= REWIND { 0.0 } else { at.max(0.0) };
        Some((i, at))
    })
}

/// A song heard from its start `late` seconds after the clock has it start (below 0: early):
/// the lag it plays on with, or None to catch up with the clock instead. A spoken item a few
/// seconds late still starts at its beginning; a song more than `DRIFT` late starts that far
/// in, which is how the lag left by a spoken item is made up. Starting early is let be: going
/// back would play the opening twice.
pub fn lag_at_start(late: f64, seconds: f64) -> Option<f64> {
    let most = if seconds <= SPOKEN { LATE_OK } else { LATE_SONG };
    (-LATE_OK..=most).contains(&late).then_some(late)
}

/// Whether an item the studio cut short (on air `length` seconds of its `duration`) has had
/// its time on air, `position` seconds in: then the next one starts. An item whose file is
/// only a little shorter or longer than its time on air was not cut, and plays to its end.
pub fn cut_due(length: f64, duration: f64, position: f64) -> bool {
    length < duration - DRIFT && position >= length
}

/// Whether an item on air from `start` for `length` seconds is still on, with time to spare
/// (more than a few seconds left), at `server_now`: resuming then plays on in it.
pub fn still_on(start: i64, length: f64, server_now: i64) -> bool {
    let at = position_in(start, server_now);
    at >= 0.0 && at < length - 5.0
}

/// A fresh look at the station while item `id` (on air from `start`) plays: where it is in
/// `on_air`, if it is still on; None when something else is on air now (the studio changed the
/// plan while this device was out of touch, or the item has had its time), and the station is
/// tuned in to afresh.
pub fn playing_in(on_air: &[OnAir], server_now: i64, id: &str, start: i64) -> Option<usize> {
    let i = on_air.iter().position(|o| o.track.id == id && o.start == start)?;
    // Heard a little behind the clock (a spoken item that came on late), it is let finish.
    (position_in(start, server_now) < on_air[i].seconds + LATE_OK).then_some(i)
}

/// Empty the player of a station's songs. The song that was loaded, and where it had got to,
/// if one was: it has gone silent.
pub fn leave_station(q: &mut crate::playback::Queue) -> Option<(String, f64)> {
    q.live = false;
    let silenced = q.loaded.then(|| q.current().map(|t| (t.id.clone(), q.position))).flatten();
    q.tracks.clear();
    q.original = None;
    q.index = None;
    q.position = 0.0;
    q.playing = false;
    q.loaded = false;
    q.next = None;
    silenced
}

/// An item as a station shows it: what is on air, not a library song (no album, no like).
pub fn as_on_air(mut t: crate::jellyfin::Track) -> crate::jellyfin::Track {
    t.album.clear();
    t.album_id.clear();
    t.artist_id.clear();
    t.favorite = false;
    t
}

/// What a station's dial shows: "98.3 Midnight FM", or the name alone.
pub fn label(s: &FmStation) -> String {
    if s.frequency.is_empty() {
        s.name.clone()
    } else {
        format!("{} {}", s.frequency, s.name)
    }
}

/// Server clock minus this device's (ms), from samples of (asked, server time, answered),
/// all in ms: the answer that came back quickest is the one least skewed by the trip, and the
/// server is taken to have answered half way through it.
pub fn best_offset(samples: &[(i64, i64, i64)]) -> Option<i64> {
    samples.iter().filter(|(asked, _, answered)| answered >= asked).min_by_key(|(asked, _, answered)| answered - asked).map(|(asked, server, answered)| server - (asked + answered) / 2)
}

/// The middle of what was heard (`off`: seconds from where the clock has the song), so a
/// stray report doesn't count; None with too few to judge by.
pub fn middle(off: &[f64]) -> Option<f64> {
    if off.len() < JUDGE_SAMPLES {
        return None;
    }
    let mut sorted = off.to_vec();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    Some(if n % 2 == 1 { sorted[n / 2] } else { (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0 })
}

/// Which of the items over the station to play now (by index), at `server_now`: the first
/// not yet started, not over, and soon to start. While another is on (`on`) a new one waits
/// for its own turn (the music going down for it).
pub fn over_next(items: &[Over], server_now: i64, started: &HashSet<String>, on: Option<&Over>) -> Option<usize> {
    let ends = |o: &Over| o.start + (o.seconds * 1000.0) as i64;
    let (k, o) = items.iter().enumerate().filter(|(_, o)| !started.contains(&o.id) && server_now < ends(o) && o.start - server_now <= OVER_AHEAD).min_by_key(|(_, o)| o.start)?;
    let busy = on.is_some_and(|c| c.id != o.id && server_now < ends(c));
    let turn = o.start - (crate::audio::over::FADE_DOWN * 1000.0) as i64 <= server_now;
    (!busy || turn).then_some(k)
}

/// Where in an item over the station that starts at `start` the clock is at `server_now`
/// (seconds; below 0, before it starts).
pub fn over_from(start: i64, server_now: i64) -> f64 {
    position_in(start, server_now)
}

/// Whether the item over the station is heard now: from the music going down for it to its
/// end (an ad or the host talking over the song).
pub fn over_heard(on: Option<&Over>, server_now: i64) -> bool {
    on.is_some_and(|o| server_now >= o.start - (crate::audio::over::FADE_DOWN * 1000.0) as i64 && server_now < o.start + (o.seconds * 1000.0) as i64)
}

/// Whether the item over the station has played out, the music back up after it.
fn over_done(o: &Over, server_now: i64) -> bool {
    server_now >= o.start + ((o.seconds + crate::audio::over::FADE_UP) * 1000.0) as i64
}

impl App {
    pub fn fm_active(&self) -> bool {
        self.fm.borrow().is_some()
    }

    /// The station is playing something over the music now (an ad, the host talking).
    pub fn fm_over_heard(&self) -> bool {
        let Ok(fm) = self.fm.try_borrow() else { return false };
        fm.as_ref().is_some_and(|l| over_heard(l.over.on.as_ref(), local_ms() + l.offset))
    }

    /// Tune in to station `id`: play what is on air now, from where it has got to.
    pub fn tune_fm(self: &Rc<Self>, id: String) {
        self.fm_tune(id, false);
    }

    /// `again`: this device is on the station already and wants it heard (a retry, or after
    /// what was on air couldn't be played). It tunes in here, quietly.
    fn fm_tune(self: &Rc<Self>, id: String, again: bool) {
        if !again {
            self.claim_here();
        }
        if let Some(target) = self.remote_target().filter(|_| !again) {
            // Playing on another device: that device changes station, not this one.
            self.toast(format!("Tuning {} in…", target.name));
            self.tuner_overtaken(&id);
            self.remote_command("tune", serde_json::json!({ "station_id": id }));
            return;
        }
        let Some(c) = self.online() else {
            if !self.fm_unreachable(&id) {
                self.toast("Radio needs a connection to your MĒDU Server");
                self.tuner_failed(&id);
            }
            return;
        };
        if !again {
            self.toast_busy("Tuning in…", "");
            self.tuner_tuning();
        }
        let ask = self.tuner.asked_for.get() + 1;
        self.tuner.asked_for.set(ask);
        self.fm_on_way.set((!again).then_some(ask));
        self.task(move |app| async move {
            let want = id.clone();
            // The server's own clock is asked meanwhile, before the place to start is worked out.
            let both = app
                .bg(async move {
                    let clock = c.clone();
                    let station = async move {
                        let asked = local_ms();
                        let result = c.fm_station(&want).await;
                        (asked, result, local_ms())
                    };
                    tokio::join!(station, clock.clock_samples(CLOCK_SAMPLES, CLOCK_BUDGET))
                })
                .await;
            let (result, asked, answered, clock) = match both {
                Some(((asked, result, answered), samples)) => (Some(result), asked, answered, best_offset(&samples)),
                None => (None, 0, 0, None),
            };
            if app.tuner.asked_for.get() != ask {
                // Another station was asked for meanwhile: that one is played, not this.
                app.tuner_overtaken(&id);
                // A retry overtaken: the next one is due as usual.
                if let Some(l) = app.fm.borrow_mut().as_mut().filter(|l| l.id == id && l.retry == Some(RETRY_ASKED)) {
                    l.retry = Some(local_ms() + RETRY_MS);
                }
                return;
            }
            app.fm_on_way.set(None);
            let station = match result {
                Some(Ok(s)) => s,
                other => {
                    if let Some(Err(e)) = other {
                        eprintln!("MĒDU FM: tuning in failed: {e:#}");
                    }
                    if !app.fm_unreachable(&id) {
                        app.toast("That station can't be tuned in right now");
                        app.tuner_failed(&id);
                    }
                    return;
                }
            };
            // The server's clock, or else (an older server) its answer, given half way through
            // the round trip as near as we can tell (late by however long it took to make).
            let offset = clock.unwrap_or(station.server_time - (asked + answered) / 2);
            // Back after the listener was told it couldn't be reached: say so.
            let told = app.fm.borrow().as_ref().is_some_and(|l| l.told);
            app.fm_play(station, offset, clock.map(|_| local_ms()), again && !told);
        });
    }

    /// `quiet`: the station this device is on, read again: no word of it. `synced`: when
    /// `offset` was taken from the server's own clock.
    fn fm_play(self: &Rc<Self>, station: FmStation, offset: i64, synced: Option<i64>, quiet: bool) {
        let Some((first, at)) = tune_plan(&station.on_air, local_ms() + offset) else {
            if !self.fm_unreachable(&station.id) {
                self.toast("That station has nothing on air right now");
                self.tuner_failed(&station.id);
            }
            return;
        };
        let on_air = &station.on_air[first..];
        // Leave any radio or station that was playing, then be live before the first song is
        // asked for: what follows it is the station's next song, whatever repeat is set to.
        self.keep_place();
        let mut was = None;
        if self.fm.borrow().as_ref().is_some_and(|l| l.id == station.id) {
            // The same station: it is not left (nor reported stopped) on the way, and what
            // the studio plays over it carries on.
            was = self.fm.borrow_mut().take();
        }
        self.stop_radio();
        {
            let mut q = self.q.borrow_mut();
            q.tracks = on_air.iter().map(|o| o.track.clone()).collect();
            q.original = None;
            q.live = true;
        }
        {
            let mut cfg = self.cfg.borrow_mut();
            cfg.fm_live = Some((station.id.clone(), label(&station)));
            cfg.fm_heard(&station.id);
        }
        let mut live = Live::new(station.id.clone(), label(&station), offset);
        live.starts = on_air.iter().map(|o| o.start).collect();
        live.lengths = on_air.iter().map(|o| o.seconds).collect();
        live.fades = on_air.iter().map(|o| o.fade).collect();
        live.synced = synced;
        live.clock_asked = synced.unwrap_or(0);
        if let Some(was) = was {
            live.clock_asked = live.clock_asked.max(was.clock_asked);
            live.syncing = was.syncing;
            live.over = was.over;
        }
        live.over.items = station.over.clone();
        *self.fm.borrow_mut() = Some(live);
        self.play_index(0, at, false);
        if !quiet {
            self.toast(format!("Live: {}", label(&station)));
        }
        self.fm_changed();
    }

    /// Leave the station. Its songs go with it: they are the station's plan, never ordinary
    /// songs to be played or sought in, so whatever comes next starts from an empty player.
    pub fn stop_fm(&self) {
        if self.fm.borrow_mut().take().is_some() {
            self.engine.over_stop();
            let silenced = leave_station(&mut self.q.borrow_mut());
            if let Some((id, position)) = silenced {
                self.engine.stop();
                // Other devices, and the server, must hear that it stopped: nothing else will
                // say so now that the queue is empty (stopped from elsewhere, by a move to
                // another device, the server would otherwise show it playing on).
                self.report("/Stopped", &id, position, true);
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
        self.fm_park(id, name);
    }

    /// On station `id`, paused, with nothing known yet of its clock: Play tunes in afresh. The
    /// queue holds what was last on air there, for the player to show.
    pub fn fm_park(&self, id: String, name: String) {
        self.q.borrow_mut().live = true;
        self.cfg.borrow_mut().fm_live = Some((id.clone(), name.clone()));
        *self.fm.borrow_mut() = Some(Live::new(id, name, 0));
        self.fm_changed();
    }

    /// Tuning in again to station `id`, this device's own, failed: it stays on the station and
    /// tries again shortly, for as long as the listener wants it on (false: not on it, or it
    /// plays on here regardless).
    fn fm_unreachable(&self, id: &str) -> bool {
        let first = {
            let heard = {
                let q = self.q.borrow();
                q.loaded && q.playing
            };
            let mut fm = self.fm.borrow_mut();
            let Some(live) = fm.as_mut().filter(|l| l.id == id && (l.retry.is_some() || !heard)) else { return false };
            live.retry = Some(local_ms() + RETRY_MS);
            !std::mem::replace(&mut live.told, true)
        };
        if first {
            self.toast("Can't reach the station right now: trying again…");
        } else {
            self.toast_clear_busy();
        }
        self.tuner_failed(id);
        self.playing_changed();
        true
    }

    /// Whether the listener wants the station on while it can't be heard (see `Live::retry`).
    pub fn fm_waiting(&self) -> bool {
        self.fm.borrow().as_ref().is_some_and(|l| l.retry.is_some())
    }

    /// The listener paused while the station was being tried again: stop trying. Whether it was.
    pub fn fm_stop_waiting(&self) -> bool {
        let was = match self.fm.borrow_mut().as_mut() {
            Some(live) => {
                live.told = false;
                live.retry.take().is_some()
            }
            None => false,
        };
        if was {
            // A try under way is not to start the station after all.
            self.tuner.asked_for.set(self.tuner.asked_for.get() + 1);
            self.toast_clear_busy();
        }
        was
    }

    /// What was on air couldn't be heard (it failed to play, or the station's plan ran out):
    /// tune in again to what is on air now, rather than play on in the station's old plan.
    /// `now`: at once; otherwise after a short wait, silent meanwhile.
    pub fn fm_rejoin(self: &Rc<Self>, now: bool) {
        let id = {
            let mut fm = self.fm.borrow_mut();
            let Some(live) = fm.as_mut() else { return };
            live.retry = Some(if now { RETRY_ASKED } else { local_ms() + RETRY_MS });
            live.id.clone()
        };
        // Silent until it is heard again (the player shows it wanted on: see `playing_changed`).
        {
            let mut q = self.q.borrow_mut();
            q.playing = false;
            q.loaded = false;
            q.next = None;
        }
        self.engine.stop();
        self.playing_changed();
        if now {
            self.fm_tune(id, true);
        }
    }

    /// The player shows the station, and that it's live, instead of the queue's time left.
    pub fn fm_changed(&self) {
        // Showing another device: whether it is on a station, as it says.
        let remote = self.remote_fm();
        let live = self.shown_station();
        // The queue header is narrow: the station's name is on its tile and in the toast.
        let label = match &live {
            Some(_) => "Live",
            None if self.radio_active() => "Mix",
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

    /// The station the player shows (this device's, or the device shown), as "98.3 Midnight FM".
    pub fn shown_station(&self) -> Option<String> {
        match self.remote_fm() {
            Some(r) => r.map(|s| s.label()),
            None => self.fm.borrow().as_ref().map(|l| l.name.clone()),
        }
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
                (Some(live), Some(i)) if q.loaded && live.retry.is_none() => {
                    // Its time on air: less than the song when the studio cut it short.
                    let duration = q.current().map(|t| t.duration).unwrap_or(0.0);
                    let length = live.lengths.get(i).copied().unwrap_or(duration).min(duration);
                    live.starts.get(i).is_some_and(|s| still_on(*s, length, local_ms() + live.offset))
                }
                _ => false,
            }
        };
        if still_on {
            // The plan may have changed meanwhile (in the studio, while this device was out of
            // touch): a fresh look, once it plays on.
            self.fm_recheck();
            return false;
        }
        let id = self.fm.borrow().as_ref().map(|l| l.id.clone());
        match id {
            Some(id) => {
                // Wanted on from now: should it fail, it is tried again. The station isn't
                // being tuned (it is this one still): no static.
                if let Some(l) = self.fm.borrow_mut().as_mut() {
                    l.retry = Some(RETRY_ASKED);
                }
                self.toast_busy("Tuning in…", "");
                self.fm_tune(id, true);
                true
            }
            None => false,
        }
    }

    /// The server asks this device to tune in to `id` (the studio changed the station's plan,
    /// or the station moved here). The station already playing here is only read again,
    /// gently: what plays carries on if it is still on air, else what is on air now follows,
    /// with no static and no word of it. False: not playing that station here; tune in.
    pub fn fm_reread(self: &Rc<Self>, id: &str) -> bool {
        let here = {
            let q = self.q.borrow();
            q.loaded && q.playing
        };
        let on_it = self.fm.borrow().as_ref().is_some_and(|l| l.id == id && (l.retry.is_some() || (here && !l.starts.is_empty())));
        if !on_it {
            return false;
        }
        if self.fm_waiting() {
            // Being tried again: now, the server being there to ask.
            if let Some(l) = self.fm.borrow_mut().as_mut() {
                l.retry = Some(RETRY_ASKED);
            }
            self.fm_tune(id.to_string(), true);
        } else {
            self.fm_recheck();
        }
        true
    }

    /// Back in touch with the server (or resuming): read the station again, and if what is on
    /// air now isn't what plays here, go to what is on air. Otherwise what follows is brought up
    /// to date with the studio's plan.
    pub fn fm_recheck(self: &Rc<Self>) {
        let id = self.fm.borrow().as_ref().filter(|l| !l.starts.is_empty() && l.retry.is_none()).map(|l| l.id.clone());
        let Some(id) = id else { return };
        let Some(c) = self.online() else { return };
        let ask = self.tuner.asked_for.get();
        self.task(move |app| async move {
            let asked = local_ms();
            let want = id.clone();
            let result = app.bg(async move { c.fm_station(&want).await }).await;
            let answered = local_ms();
            // Tuned elsewhere, or tuning in again, meanwhile: that answer counts, not this one.
            if app.tuner.asked_for.get() != ask {
                return;
            }
            let Some(Ok(station)) = result else { return };
            let mut offset = station.server_time - (asked + answered) / 2;
            let mut synced = None;
            let followed = {
                let mut fm = app.fm.borrow_mut();
                let Some(live) = fm.as_mut().filter(|l| l.id == id && !l.starts.is_empty() && l.retry.is_none()) else { return };
                // Set by the server's own clock: that is nearer than this answer's.
                if live.synced.is_some() {
                    (offset, synced) = (live.offset, live.synced);
                }
                live.over.items = station.over.clone();
                let mut q = app.q.borrow_mut();
                // Paused: Play looks again.
                if !(q.loaded && q.playing) {
                    return;
                }
                let Some(i) = q.index else { return };
                let (Some(track), Some(start)) = (q.current().map(|t| t.id.clone()), live.starts.get(i).copied()) else { return };
                match playing_in(&station.on_air, local_ms() + offset, &track, start) {
                    Some(k) => {
                        let fresh = &station.on_air[k + 1..];
                        let same = live.starts.len() == i + 1 + fresh.len()
                            && fresh.iter().enumerate().all(|(j, o)| {
                                let at = i + 1 + j;
                                live.starts[at] == o.start && q.tracks.get(at).is_some_and(|t| t.id == o.track.id) && live.lengths.get(at) == Some(&o.seconds) && live.fades.get(at) == Some(&o.fade)
                            });
                        // Its time on air moved: so does where what follows comes in over it.
                        let length_same = live.lengths.get(i) == Some(&station.on_air[k].seconds);
                        if let Some(l) = live.lengths.get_mut(i) {
                            *l = station.on_air[k].seconds;
                        }
                        let next_same = length_same
                            && match (fresh.first(), live.starts.get(i + 1)) {
                                (Some(o), Some(s)) => *s == o.start && q.tracks.get(i + 1).is_some_and(|t| t.id == o.track.id) && live.fades.get(i + 1) == Some(&o.fade),
                                (None, None) => true,
                                _ => false,
                            };
                        if !same {
                            live.starts.truncate(i + 1);
                            live.lengths.truncate(i + 1);
                            live.fades.truncate(i + 1);
                            q.tracks.truncate(i + 1);
                            live.starts.extend(fresh.iter().map(|o| o.start));
                            live.lengths.extend(fresh.iter().map(|o| o.seconds));
                            live.fades.extend(fresh.iter().map(|o| o.fade));
                            q.tracks.extend(fresh.iter().map(|o| o.track.clone()));
                        }
                        Some((same, next_same))
                    }
                    None => None,
                }
            };
            app.fm_over_sync();
            match followed {
                // Still on air, and the plan after it as it was.
                Some((true, true)) => {}
                Some((_, next_same)) => {
                    if !next_same {
                        app.send_next();
                    }
                    app.refresh_queue();
                    app.update_remaining();
                }
                // Something else is on air: go to it.
                None => app.fm_play(station, offset, synced, true),
            }
        });
    }

    /// Keep to the station's clock, and top the queue up. Called on every song change and
    /// every second or so.
    pub fn fm_keep_up(self: &Rc<Self>) {
        // Waiting to tune in again: when it is time (not while another device is played to).
        let due = {
            let here = self.target.borrow().is_none();
            let mut fm = self.fm.borrow_mut();
            fm.as_mut().filter(|l| here && l.retry.is_some_and(|r| r != RETRY_ASKED && local_ms() >= r)).map(|l| {
                l.retry = Some(RETRY_ASKED);
                l.id.clone()
            })
        };
        if let Some(id) = due {
            return self.fm_tune(id, true);
        }
        if self.fm_waiting() {
            return;
        }
        self.fm_clock();
        self.fm_over_sync();
        // Not while the song is still on its way: a seek then would cut the loading short,
        // and it would never arrive.
        let arrived = self.tuner_heard();
        let (cut, left) = {
            let mut fm = self.fm.borrow_mut();
            // Restored after a restart and not tuned in yet: no clock to keep to.
            let Some(live) = fm.as_mut().filter(|l| !l.starts.is_empty()) else { return };
            let q = self.q.borrow();
            let Some(i) = q.index else { return };
            let left = q.tracks.len().saturating_sub(i + 1);
            let expected = live.starts.get(i).map(|s| position_in(*s, local_ms() + live.offset));
            let duration = q.current().map(|t| t.duration).unwrap_or(0.0);
            let heard = arrived && q.loaded && q.playing;
            // How far behind the clock this song plays: settled once, as it is first heard.
            let _lag = match (live.lag, expected) {
                (Some((at, lag)), _) if at == i => lag,
                (_, Some(e)) if heard => {
                    // From its start (a song begun part way in, on tuning in, keeps to the clock).
                    let lag = if q.position < 2.0 { lag_at_start(e - q.position, duration).unwrap_or(0.0) } else { 0.0 };
                    live.lag = Some((i, lag));
                    lag
                }
                _ => 0.0,
            };
            // A song that is playing, or starting, is never moved: that is heard as a skip
            // or as words said twice. One that runs behind the clock gives way to the next
            // on time instead, losing the last of its end (see `fm_crossfade`).
            // Cut short in the studio: on to the next when its time on air is up.
            let length = live.lengths.get(i).copied().unwrap_or(duration);
            let cut = heard && left > 0 && cut_due(length, duration, q.position);
            (cut.then_some(i + 1), left)
        };
        if let Some(next) = cut {
            self.play_index(next, 0.0, false);
        }
        if left <= LOW_WATER {
            self.fm_fetch();
        }
    }

    /// Playing again after a pause: the song goes to where the station's clock has it now
    /// (the only time a song is moved, and the listener asked for it). Without this it would
    /// play on from where it was paused, behind the station by as long as the pause.
    pub fn fm_after_pause(self: &Rc<Self>) {
        let at = {
            let mut fm = self.fm.borrow_mut();
            let Some(live) = fm.as_mut().filter(|l| !l.starts.is_empty()) else { return };
            let q = self.q.borrow();
            let Some(i) = q.index else { return };
            let Some(start) = live.starts.get(i).copied() else { return };
            let duration = q.current().map(|t| t.duration).unwrap_or(0.0);
            let at = position_in(start, local_ms() + live.offset);
            // Once: the player says "playing" again a moment after the move, as it loads.
            if !(at >= 0.0 && at < duration - 2.0) || (at - q.position).abs() < 1.0 || local_ms() - live.rejoined < 5_000 {
                return;
            }
            live.rejoined = local_ms();
            live.lag = Some((i, 0.0));
            live.behind = None;
            live.judged = local_ms();
            live.heard.1.clear();
            at
        };
        eprintln!("MĒDU FM: playing again after a pause: on to {at:.2} s, where the station is");
        self.q.borrow_mut().position = at;
        self.engine.seek(at);
        self.send_next();
        self.each_player(|p| p.set_position(at as f32));
    }

    /// How the station's item at queue position `next` comes in over the one before, as the
    /// server has it: when that one's time on air is up, its tail going on under the new one.
    pub fn fm_crossfade(&self, next: usize) -> Option<Crossfade> {
        let fm = self.fm.try_borrow().ok()?;
        let live = fm.as_ref()?;
        let before = next.checked_sub(1)?;
        let length = *live.lengths.get(before)?;
        // Running behind the clock (it came on late, or loading held it up): what follows
        // still comes in when the clock says, that much sooner in this one, which loses the
        // last of its end instead of ever being moved while it plays.
        let behind = live.behind.filter(|(at, _)| *at == before).map(|(_, b)| b).unwrap_or(0.0).clamp(0.0, LATE_OK);
        let begin = (length - behind).max(1.0);
        match *live.fades.get(next)? {
            Some((secs, shape)) => Some(Crossfade { secs, shape, begin: Some(begin) }),
            // No overlap planned: a short one, only so that it can start on time.
            None if behind > 0.4 => Some(Crossfade { secs: 1.0, shape: Shape::Equal, begin: Some(begin) }),
            None => None,
        }
    }

    /// Every few minutes while a station is on: the server's clock again, so this device
    /// keeps to it however its own clock wanders. (An older server has none to ask: the
    /// station's answers go on giving it, as before.)
    fn fm_clock(self: &Rc<Self>) {
        let now = local_ms();
        let id = {
            let mut fm = self.fm.borrow_mut();
            let Some(live) = fm.as_mut().filter(|l| !l.starts.is_empty() && l.retry.is_none() && !l.syncing && now - l.clock_asked >= CLOCK_EVERY) else { return };
            live.clock_asked = now;
            live.id.clone()
        };
        let Some(c) = self.online() else { return };
        if let Some(l) = self.fm.borrow_mut().as_mut() {
            l.syncing = true;
        }
        self.task(move |app| async move {
            let samples = app.bg(async move { c.clock_samples(CLOCK_SAMPLES, CLOCK_BUDGET).await }).await.unwrap_or_default();
            let mut fm = app.fm.borrow_mut();
            let Some(live) = fm.as_mut().filter(|l| l.id == id) else { return };
            live.syncing = false;
            if let Some(offset) = best_offset(&samples) {
                if (offset - live.offset).abs() > 20 {
                    eprintln!("MĒDU FM: the server's clock is {} ms from where this device had it", offset - live.offset);
                }
                live.offset = offset;
                live.synced = Some(local_ms());
            }
        });
    }

    /// The player said where it is in the song now playing (`secs`): every so often, if it has
    /// drifted off the station's clock (the sound card's clock is not quite the server's, a
    /// stall, the clock itself put right), it is moved back onto it.
    pub fn fm_heard(&self, secs: f64) {
        let now = local_ms();
        let heard = self.tuner_heard();
        let fix = {
            let Ok(mut fm) = self.fm.try_borrow_mut() else { return };
            let Some(live) = fm.as_mut().filter(|l| !l.starts.is_empty() && l.retry.is_none()) else { return };
            let Ok(q) = self.q.try_borrow() else { return };
            let Some(i) = q.index else { return };
            if live.heard.0 != i {
                // Another song: judged once it has played a while.
                live.heard = (i, Vec::new());
                live.judged = now;
            }
            if !(heard && q.loaded && q.playing) {
                // Loading, buffering or paused: what it says now is no measure, and it is
                // judged once it has played on a while again.
                live.heard.1.clear();
                live.judged = now;
                return;
            }
            // How far behind the clock it is let play, as `fm_keep_up` settled it on starting.
            let Some(lag) = live.lag.filter(|(at, _)| *at == i).map(|(_, lag)| lag) else { return };
            let Some(start) = live.starts.get(i).copied() else { return };
            let duration = q.current().map(|t| t.duration).unwrap_or(0.0);
            let length = live.lengths.get(i).copied().unwrap_or(duration).min(duration);
            // The lag it started with is kept (a small one is not worth a skip that is heard):
            // it is moved only when it has drifted from there.
            let target = position_in(start, now + live.offset) - lag;
            live.heard.1.push(secs - target);
            if now - live.judged < JUDGE_EVERY {
                return;
            }
            let off = std::mem::take(&mut live.heard.1);
            live.judged = now;
            // Never moved while it plays (a move is heard). How far behind it runs is noted,
            // and what follows is told to come in when the clock says, over its end.
            let _ = length;
            let Some(really) = middle(&off).map(|m| lag - m) else { return };
            // A little behind (it took a moment to load, or came on a little late) is let
            // be: the song plays to its end, and what follows is that little late too. Only
            // well behind does the next come in over its end, to get back to the clock.
            let behind = if really > DRIFT { really.min(LATE_OK) } else { 0.0 };
            let told = live.behind.filter(|(at, _)| *at == i).map(|(_, b)| b).unwrap_or(0.0);
            live.behind = Some((i, behind));
            ((behind - told).abs() > 0.4).then_some((really, behind))
        };
        if let Some((really, behind)) = fix {
            eprintln!("MĒDU FM: {secs:.2} s in, {really:.2} s behind the station's clock; the next comes in {behind:.2} s before this one's end");
            self.send_next();
        }
    }

    /// Start or stop what the studio plays over the station, as the station's clock and this
    /// player have it: only while the station plays here. It never touches what is on air.
    pub fn fm_over_sync(&self) {
        let now = local_ms();
        let (stop, start) = {
            let Ok(mut fm) = self.fm.try_borrow_mut() else { return };
            let Some(live) = fm.as_mut() else { return };
            let playing = match self.q.try_borrow() {
                Ok(q) => q.live && q.loaded && q.playing,
                Err(_) => return,
            };
            let server_now = now + live.offset;
            let on_air = playing && !live.starts.is_empty() && live.retry.is_none();
            let o = &mut live.over;
            if o.on.as_ref().is_some_and(|c| over_done(c, server_now)) {
                o.on = None;
            }
            // Ids the server no longer lists are over and done with.
            let (items, on) = (&o.items, &o.on);
            o.started.retain(|id| items.iter().any(|i| &i.id == id) || on.as_ref().is_some_and(|c| &c.id == id));
            if !on_air {
                // Paused, stopped, or played elsewhere: should it still be on when the station
                // is heard here again, it picks up where it has got to.
                let stop = o.on.take().map(|c| o.started.remove(&c.id));
                (stop.is_some(), None)
            } else {
                let next = over_next(&o.items, server_now, &o.started, o.on.as_ref()).map(|k| o.items[k].clone());
                if let Some(n) = &next {
                    o.started.insert(n.id.clone());
                    o.on = Some(n.clone());
                }
                (false, next.map(|n| (over_from(n.start, server_now), n)))
            }
        };
        if stop {
            self.engine.over_stop();
        }
        let Some((at, o)) = start else { return };
        let Some(source) = self.source_of(&o.id) else { return };
        eprintln!("MĒDU FM: over the station: \"{}\" ({:.1} s, music at {:.0}%) from {at:.1} s", o.name, o.seconds, o.duck * 100.0);
        self.engine.over_play(crate::audio::over::OverReq { source, at, when: Instant::now(), seconds: o.seconds, duck: o.duck });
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
                live.over.items = station.over.clone();
                let last = live.starts.last().copied().unwrap_or(i64::MIN);
                let fresh: Vec<OnAir> = station.on_air.into_iter().filter(|o| o.start > last).collect();
                live.starts.extend(fresh.iter().map(|o| o.start));
                live.lengths.extend(fresh.iter().map(|o| o.seconds));
                live.fades.extend(fresh.iter().map(|o| o.fade));
                fresh
            };
            app.fm_over_sync();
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
        // What the studio plays over the station this device is on, as the list has it.
        let over = {
            let mut fm = self.fm.borrow_mut();
            fm.as_mut().and_then(|l| list.iter().find(|s| s.id == l.id).map(|s| l.over.items = s.over.clone()))
        };
        *self.fm_stations.borrow_mut() = list;
        self.ui.global::<crate::Lib>().set_fm_note(note.into());
        self.refresh_fm_live();
        self.tuner_stations();
        if over.is_some() {
            self.fm_over_sync();
        }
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
        // Home's Recently Heard Radios: those tuned in to here that are still on the dial.
        let recent: Vec<crate::FmCard> = self.cfg.borrow().fm_recent.iter().filter_map(|id| rows.iter().find(|r| r.id.as_str() == id.as_str()).cloned()).collect();
        let heard = lib.get_fm_recent();
        if heard.row_count() != recent.len() || recent.iter().enumerate().any(|(i, r)| heard.row_data(i).as_ref() != Some(r)) {
            lib.set_fm_recent(ModelRc::from(std::rc::Rc::new(VecModel::from(recent))));
        }
        let model = lib.get_fm_stations();
        let same = model.row_count() == rows.len() && rows.iter().enumerate().all(|(i, r)| model.row_data(i).as_ref() == Some(r));
        if !same {
            lib.set_fm_stations(ModelRc::from(std::rc::Rc::new(VecModel::from(rows))));
        }
    }

    /// The FM page (and Home, which lists the stations too) reloads when a song on air ends,
    /// so it shows what is on now.
    pub fn fm_page_tick(self: &Rc<Self>) {
        let shown = matches!(self.route(), crate::app::Route::Page(crate::app::P_FM) | crate::app::Route::Page(0));
        if !shown || local_ms() < self.fm_page_due.get() {
            return;
        }
        // Not again until this load answers (or in a minute, should it fail quietly).
        self.fm_page_due.set(local_ms() + 60_000);
        self.load_fm();
    }

    /// The FM page: every station this listener can hear, with what's on air.
    pub fn load_fm(self: &Rc<Self>) {
        let Some(c) = self.online().filter(|c| c.medu()) else {
            self.set_fm_stations(Vec::new(), "Radio stations come from a MĒDU Server.");
            return;
        };
        self.task(|app| async move {
            match app.fetch(async move { c.fm_stations().await }).await {
                Some(list) => {
                    let note = if list.is_empty() { "No stations on air yet.\nYour server's administrator sets them up on the MĒDU Server dashboard, under Radio stations." } else { "" };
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
        OnAir { track: Track { id: id.into(), ..Default::default() }, start, seconds, fade: None }
    }

    fn cut(id: &str, start: i64, seconds: f64, length: f64) -> OnAir {
        OnAir { track: Track { id: id.into(), duration: length, ..Default::default() }, start, seconds, fade: None }
    }

    #[test]
    fn tuning_in_starts_part_way_through_the_song_on_air() {
        let on_air = [song("a", 10_000, 200.0), song("b", 210_000, 180.0)];
        assert_eq!(tune_plan(&on_air, 70_000), Some((0, 60.0)));
        // Its last seconds: the next song instead, from its start, so it is heard whole.
        assert_eq!(tune_plan(&on_air, 205_000), Some((1, 0.0)));
        assert_eq!(tune_plan(&on_air, 209_500), Some((1, 0.0)));
        // The last song known plays out what it has left.
        assert_eq!(tune_plan(&on_air, 385_000), Some((1, 175.0)));
        assert_eq!(tune_plan(&on_air, 400_000), None);
    }

    #[test]
    fn tuning_in_to_a_studio_change_plays_the_new_item_from_its_start() {
        // The song on air was cut short to end 4 s from the change (the server's notice), and
        // an ad put after it: the tune request arrives a second later.
        let on_air = [cut("song", 0, 64.0, 240.0), song("ad", 64_000, 20.0), song("next", 84_000, 200.0)];
        assert_eq!(tune_plan(&on_air, 61_000), Some((1, 0.0)));
        // Arriving late, once the ad has begun: still from its start.
        assert_eq!(tune_plan(&on_air, 66_500), Some((1, 0.0)));
        // Well into it: where the clock says.
        assert_eq!(tune_plan(&on_air, 74_000), Some((1, 10.0)));
    }

    #[test]
    fn the_hosts_over_a_song_cut_18_seconds_in() {
        // The studio put words over the song 9 s in: the song is cut to end 9 s later, then
        // 3.3 s of words (a 3.21 s file), then the rest of the song.
        let on_air = [cut("song", 0, 18.0, 240.0), cut("words", 18_000, 3.3, 3.21), cut("rest", 21_300, 150.0, 150.0)];
        // Told of it at once: the song plays on to its cut.
        assert_eq!(tune_plan(&on_air, 9_500), Some((0, 9.5)));
        // Told of it with less than LEAD left: the words, from their start, a moment early.
        assert_eq!(tune_plan(&on_air, 13_000), Some((1, 0.0)));
        assert_eq!(tune_plan(&on_air, 17_500), Some((1, 0.0)));
        // Once they have begun: still from their start.
        assert_eq!(tune_plan(&on_air, 19_500), Some((1, 0.0)));
        // All but over: the rest of the song, from its start.
        assert_eq!(tune_plan(&on_air, 20_800), Some((2, 0.0)));
        // The song gives way to the words at its time on air, not before.
        assert!(!cut_due(18.0, 240.0, 17.9));
        assert!(cut_due(18.0, 240.0, 18.0));
        // The words are not themselves cut short: their file is a little shorter than their
        // time on air, and plays to its end; nor is the rest of the song.
        assert!(!cut_due(3.3, 3.21, 3.21));
        assert!(!cut_due(3.21, 3.3, 3.25));
        assert!(!cut_due(150.0, 150.0, 150.0));
    }

    #[test]
    fn a_short_item_just_begun_is_not_passed_over() {
        // A 6 s jingle one second in: from its start, though it has less than LEAD left.
        let on_air = [song("jingle", 0, 6.0), song("song", 6_000, 200.0)];
        assert_eq!(tune_plan(&on_air, 1_000), Some((0, 0.0)));
        // Nearly over: the song instead.
        assert_eq!(tune_plan(&on_air, 5_000), Some((1, 0.0)));
    }

    #[test]
    fn a_spoken_item_that_comes_on_late_is_heard_from_its_start() {
        // An ad 3.5 s late (it was the old 3 s tolerance that cut its first words).
        assert_eq!(lag_at_start(3.5, 20.0), Some(3.5));
        assert_eq!(lag_at_start(LATE_OK, 45.0), Some(LATE_OK));
        // Far too late: it keeps to the clock.
        assert_eq!(lag_at_start(LATE_OK + 1.0, 20.0), None);
        // A song makes up a lag of more than DRIFT by starting that far in.
        assert_eq!(lag_at_start(0.8, 200.0), Some(0.8));
        assert_eq!(lag_at_start(2.0, 200.0), Some(2.0));
        assert_eq!(lag_at_start(3.5, 200.0), None);
        // Early (the previous song was shorter than listed): never back to replay the opening.
        assert_eq!(lag_at_start(-5.0, 200.0), Some(-5.0));
        assert_eq!(lag_at_start(-LATE_OK - 1.0, 20.0), None);
    }

    #[test]
    fn leaving_a_station_says_which_song_went_silent() {
        let mut q = crate::playback::Queue::default();
        q.tracks = vec![Track { id: "on-air".into(), ..Default::default() }, Track { id: "next".into(), ..Default::default() }];
        q.index = Some(0);
        q.position = 42.0;
        q.loaded = true;
        q.playing = true;
        q.live = true;
        // Stopped from elsewhere: the song that was playing is reported stopped, here.
        assert_eq!(leave_station(&mut q), Some(("on-air".to_string(), 42.0)));
        assert!(!q.loaded && !q.playing && !q.live && q.tracks.is_empty() && q.index.is_none());
        // Nothing was loaded: nothing to report.
        assert_eq!(leave_station(&mut q), None);
    }

    #[test]
    fn resuming_plays_on_only_while_the_item_paused_is_still_on_air() {
        // On air from 10 s for 200 s.
        assert!(still_on(10_000, 200.0, 60_000));
        // Its last few seconds, or over: the station is tuned in to again.
        assert!(!still_on(10_000, 200.0, 206_000));
        assert!(!still_on(10_000, 200.0, 400_000));
        // Not begun yet (the clock went back): tuned in to again.
        assert!(!still_on(10_000, 200.0, 5_000));
        // Cut short in the studio to 30 s: over at 40 s, though the song runs on.
        assert!(!still_on(10_000, 30.0, 60_000));
    }

    #[test]
    fn back_in_touch_the_station_is_followed_where_it_has_got_to() {
        let on_air = [song("a", 0, 200.0), song("b", 200_000, 180.0)];
        // Still on air: found, and what follows it comes from the fresh plan.
        assert_eq!(playing_in(&on_air, 50_000, "a", 0), Some(0));
        assert_eq!(playing_in(&on_air, 250_000, "b", 200_000), Some(1));
        // Its time is up: tune in again.
        assert_eq!(playing_in(&on_air, 205_000, "a", 0), Some(0));
        assert_eq!(playing_in(&on_air, 210_000, "a", 0), None);
        // The studio changed what is on: the item playing here is no longer in the plan.
        let changed = [song("ad", 0, 30.0), song("c", 30_000, 200.0)];
        assert_eq!(playing_in(&changed, 50_000, "a", 0), None);
        // The same song, put on again at another time, is another item.
        assert_eq!(playing_in(&[song("a", 5_000, 200.0)], 50_000, "a", 0), None);
    }

    #[test]
    fn a_stations_item_is_shown_as_what_is_on_air_not_as_a_song() {
        let t = Track { id: "x".into(), title: "Song".into(), artist: "Singer".into(), album: "Album".into(), album_id: "al".into(), artist_id: "ar".into(), favorite: true, ..Default::default() };
        let o = as_on_air(t);
        assert_eq!((o.title.as_str(), o.artist.as_str()), ("Song", "Singer"));
        assert!(o.album.is_empty() && o.album_id.is_empty() && o.artist_id.is_empty() && !o.favorite);
    }

    #[test]
    fn the_quickest_answer_sets_the_clock() {
        // Asked at 1000 (this device), the server said 5000, answered at 1100: 3950. The
        // slow one (a 600 ms trip, the server's answer late in it) is passed over.
        let samples = [(1000, 5000, 1100), (2000, 6400, 2600), (3000, 7020, 3040)];
        assert_eq!(best_offset(&samples), Some(7020 - 3020));
        assert_eq!(best_offset(&samples[..2]), Some(3950));
        // Nothing to go by (an older server): the station's answer is used instead.
        assert_eq!(best_offset(&[]), None);
        // A sample this device's clock jumped back in is no sample.
        assert_eq!(best_offset(&[(5000, 9000, 4000)]), None);
    }

    #[test]
    fn how_far_off_the_clock_is_the_middle_of_what_was_heard() {
        assert_eq!(middle(&[-0.5; 8]), Some(-0.5));
        // One stray report among good ones doesn't count.
        assert_eq!(middle(&[0.05, 0.1, 4.0, 0.0, 0.08]), Some(0.08));
        // Too few reports to judge by.
        assert_eq!(middle(&[-0.5; 4]), None);
    }

    fn over(id: &str, start: i64, seconds: f64) -> Over {
        Over { id: id.into(), start, seconds, duck: 0.3, name: String::new() }
    }

    #[test]
    fn an_item_over_the_station_is_heard_from_the_music_going_down_to_its_end() {
        let o = over("ad", 100_000, 20.0);
        assert!(!over_heard(None, 100_000));
        assert!(!over_heard(Some(&o), 99_000));
        assert!(over_heard(Some(&o), 99_600));
        assert!(over_heard(Some(&o), 119_900));
        assert!(!over_heard(Some(&o), 120_000));
    }

    #[test]
    fn an_item_over_the_station_is_made_ready_ahead_and_played_once() {
        let items = [over("ad", 100_000, 20.0)];
        let none = HashSet::new();
        // Told of it 5 s ahead: made ready now, to start 5 s in.
        assert_eq!(over_next(&items, 95_000, &none, None), Some(0));
        assert_eq!(over_from(100_000, 95_000), -5.0);
        // Too far ahead yet.
        assert_eq!(over_next(&items, 100_000 - OVER_AHEAD - 1, &none, None), None);
        // Tuned in while it is on: from where it has got to.
        assert_eq!(over_next(&items, 107_500, &none, None), Some(0));
        assert_eq!(over_from(100_000, 107_500), 7.5);
        // Over: ignored.
        assert_eq!(over_next(&items, 120_000, &none, None), None);
        // Started already: not again.
        let started: HashSet<String> = ["ad".to_string()].into();
        assert_eq!(over_next(&items, 101_000, &started, Some(&items[0])), None);
    }

    #[test]
    fn a_second_item_over_the_station_waits_for_its_turn() {
        let items = [over("news", 100_000, 30.0), over("jingle", 125_000, 5.0)];
        let started: HashSet<String> = ["news".to_string()].into();
        let on = Some(&items[0]);
        // The first is on: the next waits until the music goes down for it.
        assert_eq!(over_next(&items, 115_000, &started, on), None);
        assert_eq!(over_next(&items, 124_400, &started, on), None);
        assert_eq!(over_next(&items, 124_500, &started, on), Some(1));
        // The first ended (or was never started): the next is made ready ahead.
        assert_eq!(over_next(&items, 115_000, &started, None), Some(1));
        // The earliest due comes first.
        assert_eq!(over_next(&items, 99_000, &HashSet::new(), None), Some(0));
        // Done, music back up, a second after it ends.
        assert!(!over_done(&items[1], 130_900));
        assert!(over_done(&items[1], 131_000));
    }

    #[test]
    fn the_dial_shows_the_frequency_when_there_is_one() {
        let mut s = FmStation { name: "Midnight".into(), ..Default::default() };
        assert_eq!(label(&s), "Midnight");
        s.frequency = "98.3".into();
        assert_eq!(label(&s), "98.3 Midnight");
    }
}
