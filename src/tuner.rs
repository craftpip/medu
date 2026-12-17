//! The mini player's frequency meter: an old radio's dial in the seek bar's place. Stations
//! sit at their frequency along the FM band; the listener moves a needle to find them, with
//! static in between. Next and Previous scan to the neighbouring station.
//!
//! The dial only decides two things: which station to tune in to or leave (through `fm.rs`,
//! the same "live" station the tiles use), and how loud the static and the music are (the
//! audio engine mixes them: `audio/noise.rs`). Static is only ever asked for while the meter
//! is on screen and nothing else is playing.

use crate::app::{with_app, App};
use crate::audio::Event;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The FM band, in tenths of a MHz: 87.5 to 108.0. The dial reaches further when a station
/// is given a frequency outside it (an administrator's "69.7"), so every station sits at its
/// own number and they follow one another up the dial in order.
const FM_BAND: (i32, i32) = (875, 1080);
/// Frequencies taken as meant for the dial at all (tenths of a MHz).
const ANY: (i32, i32) = (500, 1500);

thread_local! {
    static BAND_NOW: std::cell::Cell<(i32, i32)> = const { std::cell::Cell::new(FM_BAND) };
}

/// The dial's range now, in tenths of a MHz.
pub fn band() -> (i32, i32) {
    BAND_NOW.with(|b| b.get())
}
/// Stations given no frequency of their own are placed at least this far from the others
/// (tenths of a MHz), so each has clear static on both sides.
const SPACING: i32 = 8;
/// Within this of a station (MHz) it comes in at full strength.
pub const FULL: f32 = 0.05;
/// Within this the needle is on the station: resting here tunes in, and letting go of the
/// dial here pulls the needle onto it, as a set's AFC did.
pub const LOCK: f32 = 0.15;
/// Beyond this the station is gone: nothing of it is heard, and it is left.
pub const CAPTURE: f32 = 0.34;
/// The needle rests this long on a station before the server is asked for it.
const REST: Duration = Duration::from_millis(300);
/// A station that has been left is stopped once its music has faded.
const FADE: Duration = Duration::from_millis(350);
/// The meter gives the seek bar its place back this long after the dial was last touched,
/// once the station is playing.
const SETTLE: Duration = Duration::from_millis(2500);
/// Left between stations this long, the meter and its static give up.
const GIVE_UP: Duration = Duration::from_secs(20);

/// The frequency an administrator typed, in tenths of a MHz, when it is on the FM band:
/// "98.3", "98,3" and "98.3 FM" all are.
pub fn wanted(frequency: &str) -> Option<i32> {
    let number: String = frequency.trim().chars().take_while(|c| c.is_ascii_digit() || matches!(c, '.' | ',')).collect();
    let mhz: f64 = number.replace(',', ".").parse().ok()?;
    let tenths = (mhz * 10.0).round() as i32;
    (ANY.0..=ANY.1).contains(&tenths).then_some(tenths)
}

/// A place on the band from a station's id alone (FNV-1a, so the same on every run and build).
fn from_id(id: &str) -> i32 {
    let hash = id.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
    band().0 + (hash % (band().1 - band().0 + 1) as u64) as i32
}

/// The free place nearest `want`: at least `spacing` from every place taken (upwards first).
fn free_near(want: i32, taken: &[i32], spacing: i32) -> Option<i32> {
    (0..=band().1 - band().0).flat_map(|k| [want + k, want - k]).find(|t| (band().0..=band().1).contains(t) && taken.iter().all(|p| (p - t).abs() >= spacing))
}

/// Where each station sits on the dial, in tenths of a MHz, for `(id, frequency)` pairs.
///
/// A station is always shown at the frequency it was given when that is on the band, however
/// close another is (only two given the very same one are told apart, by a tenth). A station
/// with no usable frequency gets a place worked out from its id, clear of the others. The
/// answer depends only on the set of stations, not their order, so a station is found at the
/// same frequency every time.
pub fn place(stations: &[(&str, &str)]) -> Vec<i32> {
    // The dial covers the FM band and every station given a number, in whole MHz.
    let given: Vec<i32> = stations.iter().filter_map(|s| wanted(s.1)).collect();
    let lo = given.iter().filter(|t| **t < FM_BAND.0).map(|t| (t - 5).div_euclid(10) * 10).min().unwrap_or(FM_BAND.0);
    let hi = given.iter().filter(|t| **t > FM_BAND.1).map(|t| (t + 14).div_euclid(10) * 10).max().unwrap_or(FM_BAND.1);
    BAND_NOW.with(|b| b.set((lo, hi)));
    let mut order: Vec<usize> = (0..stations.len()).collect();
    // Those with a frequency of their own choose first, then by id.
    order.sort_by_key(|i| (wanted(stations[*i].1).is_none(), stations[*i].0, stations[*i].1));
    let mut taken: Vec<i32> = Vec::with_capacity(stations.len());
    let mut places = vec![band().0; stations.len()];
    for i in order {
        let (id, frequency) = stations[i];
        let given = wanted(frequency);
        let want = given.unwrap_or_else(|| from_id(id));
        // A band too full for the spacing packs closer rather than leaving a station out.
        let widest = if given.is_some() { 1 } else { SPACING };
        let at = (0..=widest).rev().find_map(|s| free_near(want, &taken, s)).unwrap_or(want);
        taken.push(at);
        places[i] = at;
    }
    places
}

/// How well a station `distance` MHz from the needle comes in: 1 on it, 0 out of range.
pub fn signal(distance: f32) -> f32 {
    let t = ((distance.abs() - FULL) / (CAPTURE - FULL)).clamp(0.0, 1.0);
    // Eased at both ends, so the station neither snaps in nor drops out.
    1.0 - t * t * (3.0 - 2.0 * t)
}

/// The music's and the static's level for a signal: an equal-power crossfade, so the two
/// together sound as loud all the way across. Clean music on the station, static alone off it.
pub fn mix(signal: f32) -> (f32, f32) {
    let a = signal.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2;
    (a.sin(), if signal >= 1.0 { 0.0 } else { a.cos() })
}

/// The station nearest `needle` and how far off it is (MHz).
pub fn nearest(places: &[f32], needle: f32) -> Option<(usize, f32)> {
    places.iter().map(|p| (p - needle).abs()).enumerate().min_by(|a, b| a.1.total_cmp(&b.1))
}

/// Where the needle waits before it has been moved: the middle of the widest empty stretch.
pub fn home(places: &[f32]) -> f32 {
    let (lo, hi) = (band().0 as f32 / 10.0, band().1 as f32 / 10.0);
    let mut edges: Vec<f32> = places.to_vec();
    edges.extend([lo, hi]);
    edges.sort_by(f32::total_cmp);
    let (a, b) = edges.windows(2).map(|w| (w[0], w[1])).max_by(|x, y| (x.1 - x.0).total_cmp(&(y.1 - y.0))).unwrap_or((lo, hi));
    (((a + b) / 2.0) * 10.0).round() / 10.0
}

fn clamp(mhz: f32) -> f32 {
    mhz.clamp(band().0 as f32 / 10.0, band().1 as f32 / 10.0)
}

/// The dial's state.
#[derive(Default)]
pub struct Dial {
    /// Where the needle is (MHz); 0 until the stations have been seen.
    needle: Cell<f32>,
    /// Each station's id and place (MHz), in the page's order.
    places: RefCell<Vec<(String, f32)>>,
    /// Stations the dial has asked for and not yet heard back about.
    dialled: RefCell<Vec<String>>,
    /// Counts the stations asked for: only the answer to the latest is played, so a burst of
    /// clicks or Next presses ends on the last one, not on whichever answer came back last.
    pub asked_for: Cell<u64>,
    /// The station under the needle couldn't be tuned in; not asked again until the needle moves off.
    failed: RefCell<Option<String>>,
    /// The live station as last seen, to tell when it changes.
    live: RefCell<Option<String>>,
    on_screen: Cell<bool>,
    /// The mini player is showing the meter in place of its seek bar.
    meter: Cell<bool>,
    /// The track last reported on, where it had got to, and whether it had moved on since
    /// the report before.
    moving: Cell<(u64, f64, bool)>,
    /// The needle's place as the audio engine last heard it.
    heard_at: Cell<f32>,
    /// A station is being tuned in, from wherever it was asked for: the track that was
    /// playing then, and when. Static covers the wait.
    tuning: Cell<Option<(u64, Instant)>>,
    /// What the players were last told about the station being on its way.
    loading: Cell<bool>,
    /// When the dial was last touched.
    touched: Cell<Option<Instant>>,
    idle: slint::Timer,
    /// The track the engine has begun to play, and whether it is waiting for the network.
    started: Cell<u64>,
    buffering: Cell<bool>,
    /// The levels last asked of the engine (static, music).
    asked: Cell<(f32, f32)>,
    rest: slint::Timer,
    leave: slint::Timer,
}

impl Dial {
    fn place_of(&self, id: &str) -> Option<f32> {
        self.places.borrow().iter().find(|(i, _)| i == id).map(|(_, p)| *p)
    }
}

impl App {
    /// Show the meter in the mini player (the listener reached for the dial, pressed Next or
    /// Previous, or paused the station).
    pub fn tuner_open(&self) {
        let d = &self.tuner;
        d.touched.set(Some(Instant::now()));
        if !d.meter.replace(true) {
            self.each_tuner(|t| t.set_on(true));
            d.idle.start(slint::TimerMode::Repeated, Duration::from_millis(500), || with_app(|app| app.tuner_idle()));
            self.tuner_sync(false);
        }
    }

    /// The meter is up and has the say: Next and Previous scan, even in the moment between
    /// stations when nothing is live.
    pub fn tuner_scanning(&self) -> bool {
        let q = self.q.borrow();
        self.tuner.meter.get() && !(q.loaded && q.playing && self.fm.borrow().is_none())
    }

    /// Back to the seek bar.
    fn tuner_close(&self) {
        let d = &self.tuner;
        if d.meter.replace(false) {
            d.idle.stop();
            self.each_tuner(|t| t.set_on(false));
            self.tuner_sync(false);
        }
    }

    /// While the meter shows: has it done its job?
    fn tuner_idle(&self) {
        let d = &self.tuner;
        if !self.mini.window().is_visible() {
            return self.tuner_close();
        }
        let since = d.touched.get().map(|t| t.elapsed()).unwrap_or(GIVE_UP);
        let live = self.fm.borrow().as_ref().map(|l| l.id.clone());
        let (loaded, playing, token) = {
            let q = self.q.borrow();
            (q.loaded, q.playing, q.token)
        };
        let waiting = d.rest.running() || d.leave.running() || !d.dialled.borrow().is_empty();
        match live {
            // A paused station keeps its place on the dial in view.
            Some(_) if !playing => {}
            Some(id) => {
                let on_it = d.place_of(&id).is_some_and(|p| (p - d.needle.get()).abs() <= FULL);
                let heard = loaded && d.started.get() == token && !d.buffering.get();
                if on_it && heard && since >= SETTLE {
                    self.tuner_close();
                }
            }
            // Other music has taken over.
            None if loaded && playing && !waiting => self.tuner_close(),
            None if since >= GIVE_UP && !waiting => self.tuner_close(),
            None => {}
        }
    }

    /// Next or Previous while a station is live: on to the next station up (or down) the
    /// band, round to the other end after the last.
    pub fn fm_scan(self: &Rc<Self>, up: bool) {
        let d = &self.tuner;
        // Mid-scan nothing is live for a moment: the station nearest the needle stands in.
        let from = self.fm.borrow().as_ref().map(|l| l.id.clone()).or_else(|| {
            let places: Vec<f32> = d.places.borrow().iter().map(|(_, p)| *p).collect();
            nearest(&places, d.needle.get()).map(|(i, _)| d.places.borrow()[i].0.clone())
        });
        let Some(from) = from else { return };
        if d.places.borrow().len() < 2 {
            if d.places.borrow().is_empty() {
                // The stations haven't been listed since the app started.
                self.load_fm();
            }
            self.toast("No other station to scan to");
            return;
        }
        let mut places = d.places.borrow().clone();
        places.sort_by(|a, b| a.1.total_cmp(&b.1));
        let at = places.iter().position(|(id, _)| *id == from).unwrap_or(0);
        let (id, mhz) = places[(at + if up { 1 } else { places.len() - 1 }) % places.len()].clone();
        if self.mini.window().is_visible() && self.target.borrow().is_none() && self.online().is_some() {
            // The needle glides there, through the static, and the station is tuned in.
            self.tuner_open();
            self.tuner_move(mhz);
        } else {
            self.tune_fm(id);
        }
    }

    /// Run `f` for the tuner state of both windows (each has its own copy of the global).
    pub fn each_tuner(&self, f: impl Fn(&crate::Tuner)) {
        f(&self.ui.global::<crate::Tuner>());
        f(&self.mini.global::<crate::Tuner>());
    }

    /// The meter is what the listener is looking at.
    fn tuner_on_screen(&self) -> bool {
        self.tuner.meter.get() && self.mini.window().is_visible()
    }

    /// Why the dial can't tune right now, in words for the display.
    fn tuner_note(&self) -> String {
        if self.target.borrow().is_some() {
            "Another device is playing. Switch playback to this device to use the tuner.".into()
        } else if self.online().is_none() {
            "The tuner needs a connection to your MĒDU Server.".into()
        } else if self.tuner.places.borrow().is_empty() {
            let note = self.ui.global::<crate::Lib>().get_fm_note();
            if note.is_empty() { "Looking for stations…".into() } else { note.to_string() }
        } else {
            String::new()
        }
    }

    /// The page's stations changed: put them on the dial.
    pub fn tuner_stations(&self) {
        let d = &self.tuner;
        {
            let stations = self.fm_stations.borrow();
            let pairs: Vec<(&str, &str)> = stations.iter().map(|s| (s.id.as_str(), s.frequency.as_str())).collect();
            let places = place(&pairs);
            *d.places.borrow_mut() = stations.iter().zip(places).map(|(s, p)| (s.id.clone(), p as f32 / 10.0)).collect();
        }
        if d.needle.get() == 0.0 && !d.places.borrow().is_empty() {
            let places: Vec<f32> = d.places.borrow().iter().map(|(_, p)| *p).collect();
            let live = self.fm.borrow().as_ref().and_then(|l| d.place_of(&l.id));
            d.needle.set(live.unwrap_or_else(|| home(&places)));
        }
        self.tuner_sync(false);
    }

    /// The listener moved the needle to `mhz` (dragging: it may yet move on).
    pub fn tuner_move(self: &Rc<Self>, mhz: f32) {
        if self.tuner_note().is_empty() {
            self.tuner.touched.set(Some(Instant::now()));
            self.tuner.needle.set(clamp((mhz * 50.0).round() / 50.0));
            self.tuner_sync(true);
        }
    }

    /// The listener let go of the dial at `mhz`: a needle that is all but on a station is
    /// pulled onto it.
    pub fn tuner_drop(self: &Rc<Self>, mhz: f32) {
        let places: Vec<f32> = self.tuner.places.borrow().iter().map(|(_, p)| *p).collect();
        let mhz = clamp(mhz);
        match nearest(&places, mhz) {
            Some((i, off)) if off <= LOCK => self.tuner_move(places[i]),
            _ => self.tuner_move(mhz),
        }
    }

    /// Fine tuning: `steps` tenths of a MHz up (or down) the band.
    pub fn tuner_step(self: &Rc<Self>, steps: i32) {
        let tenths = (self.tuner.needle.get() * 10.0).round() as i32 + steps;
        self.tuner_move(tenths as f32 / 10.0);
    }

    /// A station asked for here is still on its way (playing here, though nothing sounds yet).
    pub fn tuner_tuning_in(&self) -> bool {
        self.tuner.tuning.get().is_some_and(|(_, at)| at.elapsed() < Duration::from_secs(90))
    }

    /// The track now playing has begun to sound and is not waiting for the network.
    pub fn tuner_heard(&self) -> bool {
        let d = &self.tuner;
        let q = self.q.borrow();
        let moving = d.moving.get().0 == q.token && d.moving.get().2;
        q.loaded && ((d.started.get() == q.token && !d.buffering.get()) || moving)
    }

    /// The listener paused: no static over the silence, even if a station was on its way.
    pub fn tuner_quiet(&self) {
        if self.tuner.tuning.take().is_some() {
            self.tuner_sync(false);
        }
    }

    /// A station is being asked for (the dial, a tile, Next or Previous, or resuming one).
    pub fn tuner_tuning(&self) {
        let token = self.q.borrow().token;
        self.tuner.tuning.set(Some((token, Instant::now())));
        self.tuner_sync(false);
    }

    /// A station asked for here has yet to come in.
    pub fn fm_coming(&self) -> bool {
        self.fm_on_way.get() == Some(self.tuner.asked_for.get())
    }

    /// A station tuning in here is not to come in after all (the music moved on meanwhile).
    pub fn tuner_call_off(&self) {
        self.tuner.asked_for.set(self.tuner.asked_for.get() + 1);
        self.fm_on_way.set(None);
        self.tuner.tuning.set(None);
        self.tuner_sync(false);
    }

    /// A station asked for has been overtaken by a later one: forget it, quietly.
    pub fn tuner_overtaken(&self, id: &str) {
        let d = &self.tuner;
        let at = d.dialled.borrow().iter().position(|i| i == id);
        if let Some(i) = at {
            d.dialled.borrow_mut().remove(i);
            self.tuner_sync(false);
        }
    }

    /// A station the dial asked for couldn't be tuned in.
    pub fn tuner_failed(&self, id: &str) {
        let d = &self.tuner;
        self.party_arrive_paused.set(None);
        if d.tuning.take().is_some() {
            self.tuner_sync(false);
        }
        let asked = d.dialled.borrow().iter().position(|i| i == id);
        if let Some(i) = asked {
            d.dialled.borrow_mut().remove(i);
            *d.failed.borrow_mut() = Some(id.to_string());
            self.tuner_sync(false);
        }
    }

    /// The engine says where playback has got to: whether the station can be heard yet.
    pub fn tuner_engine(&self, ev: &Event) {
        let d = &self.tuner;
        match ev {
            Event::Started { token } => d.started.set(*token),
            Event::Buffering { on, .. } => d.buffering.set(*on),
            Event::Ended | Event::Error { .. } => {}
            Event::Position { token, secs } => {
                // Sound that is moving along is being heard, whatever else was last said.
                let (was, at, moving) = d.moving.get();
                let now = *token == was && *secs > at + 0.05;
                d.moving.set((*token, *secs, now));
                if now == moving && *token == was {
                    return;
                }
            }
        }
        // After the queue has taken the event in, so both tell the same story.
        slint::Timer::single_shot(Duration::ZERO, || with_app(|app| app.tuner_sync(false)));
    }

    /// Work out, from where the needle is and what is playing, what to tune in to or leave,
    /// how loud the static and the music are, and what the dial shows. `moved`: the listener
    /// has just moved the needle (only that can tune a station in).
    pub fn tuner_sync(&self, moved: bool) {
        let d = &self.tuner;
        let live = self.fm.borrow().as_ref().map(|l| l.id.clone());
        // A paused station shows where it sits on the dial.
        if live.is_some() && !d.meter.get() && self.mini.window().is_visible() && {
            let q = self.q.borrow();
            q.loaded && !q.playing
        } {
            self.tuner_open();
        }
        let on_screen = self.tuner_on_screen();
        let opened = on_screen && !d.on_screen.replace(on_screen);
        if !on_screen {
            d.on_screen.set(false);
        }
        let changed = *d.live.borrow() != live;
        if changed {
            *d.live.borrow_mut() = live.clone();
        }
        // A station the dial didn't ask for (a tile, or one live before the Tuner was opened):
        // the needle goes to it. One the dial did ask for is judged by where the needle is now.
        let dialled = changed && live.as_ref().is_some_and(|id| {
            let mut asked = d.dialled.borrow_mut();
            let at = asked.iter().position(|i| i == id);
            at.map(|i| asked.remove(i)).is_some()
        });
        if (opened || (changed && !dialled)) && !moved {
            if let Some(p) = live.as_ref().and_then(|id| d.place_of(id)) {
                d.needle.set(p);
            }
        }
        let needle = d.needle.get();
        if d.heard_at.replace(needle) != needle {
            self.engine.set_needle((needle - band().0 as f32 / 10.0) / ((band().1 - band().0) as f32 / 10.0));
        }
        let note = if on_screen { self.tuner_note() } else { String::new() };
        let active = on_screen && note.is_empty();
        let places: Vec<f32> = d.places.borrow().iter().map(|(_, p)| *p).collect();
        let near = nearest(&places, needle);
        let under = near.filter(|(_, off)| *off <= LOCK).map(|(i, _)| d.places.borrow()[i].0.clone());
        let live_off = live.as_ref().and_then(|id| d.place_of(id)).map(|p| (p - needle).abs());
        if d.failed.borrow().is_some() && *d.failed.borrow() != under {
            *d.failed.borrow_mut() = None;
        }

        // ---- tune in once the needle has rested on a station
        let want = under.clone().filter(|id| active && live.as_ref() != Some(id) && !d.dialled.borrow().contains(id) && d.failed.borrow().as_ref() != Some(id));
        match want {
            Some(id) if moved => {
                d.rest.start(slint::TimerMode::SingleShot, REST, move || with_app(|app| app.tuner_rested(&id)));
            }
            Some(_) => {}
            None => d.rest.stop(),
        }

        // ---- leave a station the needle has clearly moved away from, once it has faded
        let away = active && live_off.is_some_and(|off| off > CAPTURE);
        if !away {
            d.leave.stop();
        } else if !d.leave.running() {
            d.leave.start(slint::TimerMode::SingleShot, FADE, || with_app(|app| app.tuner_left()));
        }

        // ---- levels
        let (loaded, playing, token) = {
            let q = self.q.borrow();
            (q.loaded, q.playing, q.token)
        };
        // The station's music has reached the speakers (not still being fetched or buffered).
        let moving = d.moving.get().0 == token && d.moving.get().2;
        let heard = live.is_some() && loaded && playing && ((d.started.get() == token && !d.buffering.get()) || moving);
        // One being tuned in has arrived when a new track is heard (or it has taken too long).
        let tuning = d.tuning.get().filter(|(was, at)| at.elapsed() < Duration::from_secs(90) && !(heard && token != *was));
        d.tuning.set(tuning);
        let loading = tuning.is_some() || (live.is_some() && playing && !heard);
        if d.loading.replace(loading) != loading {
            self.each_player(|p| p.set_live_loading(loading));
        }
        let (music, fade) = mix(live_off.map(signal).unwrap_or(1.0));
        let hiss = if tuning.is_some() {
            // Static covers the wait, as on a radio, wherever the station was asked for and
            // however long it takes to tune in.
            1.0
        } else if !active || (loaded && playing && live.is_none()) || (live.is_some() && !playing) {
            // Off screen, other music playing, or the station paused: no static.
            0.0
        } else if heard {
            fade
        } else if live.is_some() {
            // The station's next item (an ad, the hosts over a song) on its way: the station
            // isn't being tuned, so no static.
            0.0
        } else {
            // Nothing tuned, or a station still on its way: static covers the wait.
            1.0
        };
        // What was playing gives way to the static at once.
        let music = if tuning.is_some() { 0.0 } else if active && live.is_some() { music } else { 1.0 };
        if d.asked.replace((hiss, music)) != (hiss, music) {
            self.engine.set_static(hiss);
            self.engine.set_music_level(music);
        }

        // The player's meter shows the live station's place even while the dial is closed.
        let live_mhz = live.as_ref().and_then(|id| d.place_of(id)).unwrap_or(0.0);
        if self.remote_fm().is_none() {
            self.each_player(|p| p.set_live_mhz(live_mhz));
        }

        // ---- what the dial shows
        if !on_screen && !changed {
            return;
        }
        let shown = live.clone().filter(|_| live_off.is_some_and(|off| off <= CAPTURE)).or(under.clone());
        let stations = self.fm_stations.borrow();
        let station = shown.as_ref().and_then(|id| stations.iter().find(|s| &s.id == id));
        let is_live = station.is_some_and(|s| live.as_deref() == Some(s.id.as_str()));
        let song = if is_live && heard {
            self.q.borrow().current().map(|t| (t.title.clone(), t.artist.clone()))
        } else {
            station.and_then(|s| s.on_air.first()).map(|o| (o.track.title.clone(), o.track.artist.clone()))
        };
        let (title, artist) = song.unwrap_or_default();
        let status = match station {
            _ if !note.is_empty() => note.as_str(),
            Some(_) if is_live && heard => "On air",
            Some(_) if is_live && !playing => "Paused",
            Some(s) if d.failed.borrow().as_deref() == Some(s.id.as_str()) => "This station can't be tuned in right now",
            Some(s) if is_live || d.rest.running() || d.dialled.borrow().contains(&s.id) => "Tuning in…",
            Some(_) => "Nudge the dial to tune in",
            None => "Drag the dial to find a station",
        };
        let name = station.map(|s| s.name.as_str()).unwrap_or("");
        let strength = if note.is_empty() { near.map(|(_, off)| signal(off)).unwrap_or(0.0) } else { 0.0 };
        let marks: Vec<crate::TunerMark> = d
            .places
            .borrow()
            .iter()
            .map(|(id, p)| crate::TunerMark { mhz: *p, live: live.as_deref() == Some(id.as_str()) })
            .collect();
        let (lo, hi) = band();
        self.each_tuner(|t| {
            use slint::Model;
            t.set_low(lo as f32 / 10.0);
            t.set_high(hi as f32 / 10.0);
            t.set_needle(if needle == 0.0 { band().0 as f32 / 10.0 } else { needle });
            t.set_frequency(format!("{needle:.1}").into());
            t.set_station(name.into());
            t.set_title(title.as_str().into());
            t.set_artist(artist.as_str().into());
            t.set_status(status.into());
            t.set_ready(note.is_empty());
            t.set_signal(strength);
            t.set_tuned(is_live && heard);
            let model = t.get_marks();
            if model.row_count() != marks.len() || marks.iter().enumerate().any(|(i, m)| model.row_data(i).as_ref() != Some(m)) {
                t.set_marks(ModelRc::from(Rc::new(VecModel::from(marks.clone()))));
            }
        });
    }

    /// The needle has rested on station `id`: tune in, if it is still there.
    fn tuner_rested(self: &Rc<Self>, id: &str) {
        let d = &self.tuner;
        let on_it = d.place_of(id).is_some_and(|p| (p - d.needle.get()).abs() <= LOCK);
        if on_it && self.tuner_on_screen() && self.tuner_note().is_empty() && !self.fm.borrow().as_ref().is_some_and(|l| l.id == id) {
            // Only the latest station asked for is waited on.
            *d.dialled.borrow_mut() = vec![id.to_string()];
            self.tune_fm(id.to_string());
        }
        self.tuner_sync(false);
    }

    /// The station the needle left has faded out: stop it.
    fn tuner_left(self: &Rc<Self>) {
        let d = &self.tuner;
        let off = self.fm.borrow().as_ref().and_then(|l| d.place_of(&l.id)).map(|p| (p - d.needle.get()).abs());
        if off.is_some_and(|off| off > CAPTURE) && self.tuner_on_screen() {
            self.stop_fm();
            self.stop_playback();
        }
        self.tuner_sync(false);
    }

    /// For the test script: where the needle is, what is tuned, and the levels the sound
    /// card callback is really applying.
    pub fn tuner_state(&self) -> String {
        let d = &self.tuner;
        let (hiss, music) = d.asked.get();
        let (hiss_now, music_now) = self.engine.tuner_levels();
        let t = self.ui.global::<crate::Tuner>();
        format!(
            "TUNER on_screen={} needle={:.2} live={:?} station={:?} status={:?} signal={:.2} tuned={} static={hiss:.2} (engine {hiss_now:.2}) music={music:.2} (engine {music_now:.2}) places={:?}",
            d.on_screen.get(),
            d.needle.get(),
            self.fm.borrow().as_ref().map(|l| l.name.clone()),
            t.get_station(),
            t.get_status(),
            t.get_signal(),
            t.get_tuned(),
            d.places.borrow().iter().map(|(_, p)| *p).collect::<Vec<_>>(),
        ) + &{
            let q = self.q.borrow();
            format!(" note={:?} loaded={} playing={} tk={} started={} buffering={} dialled={:?} failed={:?} rest={} leave={}", self.tuner_note(), q.loaded, q.playing, q.token, d.started.get(), d.buffering.get(), d.dialled.borrow(), d.failed.borrow(), d.rest.running(), d.leave.running())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apart(places: &[i32]) -> i32 {
        let mut p = places.to_vec();
        p.sort();
        p.windows(2).map(|w| w[1] - w[0]).min().unwrap_or(i32::MAX)
    }

    #[test]
    fn a_dial_wide_enough_for_every_station_keeps_them_in_order() {
        let stations = [("a", "97.5"), ("b", "69.7"), ("c", "67.420"), ("d", "90.4")];
        let places = place(&stations);
        assert_eq!(places, vec![975, 697, 674, 904]);
        assert_eq!(band(), (660, 1080));
        // Back to the FM band once no station is off it.
        place(&[("a", "97.5")]);
        assert_eq!(band(), FM_BAND);
    }

    #[test]
    fn a_typed_frequency_is_used_when_it_is_on_the_band() {
        assert_eq!(wanted("98.3"), Some(983));
        assert_eq!(wanted(" 98,3 FM"), Some(983));
        assert_eq!(wanted("87.5"), Some(875));
        assert_eq!(wanted("108"), Some(1080));
        // Off the FM band but plainly a frequency: the dial widens to take it in.
        assert_eq!(wanted("108.1"), Some(1081));
        assert_eq!(wanted("69.7"), Some(697));
        assert_eq!(wanted("67.420"), Some(674));
        assert_eq!(wanted("49.9"), None);
        assert_eq!(wanted("1035"), None);
        assert_eq!(wanted(""), None);
        assert_eq!(wanted("Rock FM"), None);
        assert_eq!(wanted("-98.3"), None);
        assert_eq!(wanted("98.3.1"), None);
    }

    #[test]
    fn stations_keep_their_frequency_and_the_rest_find_a_free_place() {
        let stations = [("a", "88.1"), ("b", ""), ("c", "101.5"), ("d", "101.7"), ("e", "kiss"), ("f", "250")];
        let places = place(&stations);
        assert_eq!(places[0], 881);
        assert_eq!(places[2], 1015);
        // Close to "c", but it is where it was put: the dial shows it there.
        assert_eq!(places[3], 1017);
        assert!(places.iter().all(|p| (band().0..=band().1).contains(p)), "{places:?}");
        // Those without a frequency keep clear of everything.
        for i in [1, 4, 5] {
            assert!(places.iter().enumerate().all(|(j, p)| j == i || (p - places[i]).abs() >= SPACING), "{places:?}");
        }
        // Two given the same frequency are told apart by a tenth.
        assert_eq!(place(&[("x", "95.0"), ("y", "95.0")]), vec![950, 951]);
    }

    #[test]
    fn a_station_lands_on_the_same_frequency_every_time() {
        let stations = [("a", "88.1"), ("b", ""), ("c", "101.5"), ("d", "101.7"), ("e", ""), ("f", "101.5")];
        let places = place(&stations);
        assert_eq!(places, place(&stations));
        // Whatever order the server lists them in.
        let mut turned = stations;
        turned.reverse();
        let mut again = place(&turned);
        again.reverse();
        assert_eq!(places, again);
        // Of two on one frequency the lower id keeps it, the other a tenth away.
        assert_eq!((places[2], places[5]), (1015, 1016));
        // From the id alone, so it is the same on any computer: these are fixed values.
        assert_eq!(from_id("b"), from_id("b"));
        assert_eq!(place(&[("0c2d", "")]), vec![from_id("0c2d")]);
        assert_ne!(from_id("b"), from_id("e"));
    }

    #[test]
    fn a_station_at_the_edge_of_the_band_moves_inwards() {
        let places = place(&[("a", "108.0"), ("b", "108.0"), ("c", "87.5"), ("d", "87.6")]);
        assert_eq!(places, vec![1080, 1079, 875, 876]);
    }

    #[test]
    fn moonlight_keeps_its_frequency_among_nearby_stations() {
        let stations = [
            ("00353928241042dcadc27a46fc705a41", "88.1"),
            ("664a73cff9984b30aeeb604d7e265c0d", "90.0"),
            ("5f739999c3d74528b0698318669fbbeb", "90.0"),
            ("23cfcfd66aa94a29a779fe5bc1719695", "90.1"),
            ("bf935d951cfa4dc2b693816fcca7b76e", "90.4"),
            ("33130860dd5144ddb4a945fa0cdaa0fa", "91"),
            ("10f3f420237e4d67a76ebb8a05e1d2c6", "91.1"),
        ];
        assert_eq!(place(&stations)[4], 904);
    }

    #[test]
    fn a_crowded_band_still_places_every_station() {
        let ids: Vec<String> = (0..60).map(|i| format!("station-{i}")).collect();
        let stations: Vec<(&str, &str)> = ids.iter().map(|i| (i.as_str(), "")).collect();
        let places = place(&stations);
        assert!(places.iter().all(|p| (band().0..=band().1).contains(p)));
        // More than fit at the full spacing: closer together, but never on top of each other.
        assert!(apart(&places) >= 1, "{places:?}");
        let few: Vec<(&str, &str)> = stations[..20].to_vec();
        assert!(apart(&place(&few)) >= SPACING);
    }

    #[test]
    fn signal_is_full_on_the_station_and_gone_out_of_range() {
        assert_eq!(signal(0.0), 1.0);
        assert_eq!(signal(FULL), 1.0);
        assert_eq!(signal(-FULL), 1.0);
        assert_eq!(signal(CAPTURE), 0.0);
        assert_eq!(signal(1.0), 0.0);
        // Falling all the way, and still well received where resting tunes in.
        let steps: Vec<f32> = (0..=30).map(|i| signal(i as f32 / 100.0)).collect();
        assert!(steps.windows(2).all(|w| w[1] <= w[0]), "{steps:?}");
        assert!(signal(LOCK) > 0.5 && signal(LOCK) < 1.0);
        // Two stations at the least spacing leave clear static between them.
        assert!(SPACING as f32 / 10.0 > 2.0 * CAPTURE + 0.1);
    }

    #[test]
    fn the_station_comes_up_through_the_static() {
        assert_eq!(mix(1.0), (1.0, 0.0));
        let (music, hiss) = mix(0.0);
        assert!(music.abs() < 1e-6 && hiss == 1.0);
        let mut last = mix(0.0);
        for i in 1..=20 {
            let now = mix(i as f32 / 20.0);
            assert!(now.0 >= last.0 && now.1 <= last.1, "{last:?} then {now:?}");
            // Equal power: together as loud all the way across.
            assert!(i == 20 || ((now.0 * now.0 + now.1 * now.1) - 1.0).abs() < 1e-5);
            last = now;
        }
    }

    #[test]
    fn the_nearest_station_and_a_quiet_place_to_start() {
        let places = [88.1, 101.5, 102.3];
        let (i, off) = nearest(&places, 101.8).unwrap();
        assert_eq!(i, 1);
        assert!((off - 0.3).abs() < 1e-4);
        assert_eq!(nearest(&[], 98.0), None);
        // The widest gap is 88.1 to 101.5.
        assert_eq!(home(&places), 94.8);
        assert_eq!(home(&[]), 97.8);
        assert!(nearest(&places, home(&places)).unwrap().1 > CAPTURE);
    }
}
