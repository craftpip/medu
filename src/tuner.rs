//! The FM page's Tuner: an old radio's dial. Stations sit at their frequency along the FM
//! band; the listener moves a needle to find them, with static in between.
//!
//! The dial only decides two things: which station to tune in to or leave (through `fm.rs`,
//! the same "live" station the tiles use), and how loud the static and the music are (the
//! audio engine mixes them: `audio/noise.rs`). Static is only ever asked for while the Tuner
//! is on screen and nothing else is playing.

use crate::app::{with_app, App, Route, P_FM};
use crate::audio::Event;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// The FM band, in tenths of a MHz: 87.5 to 108.0.
const BAND: (i32, i32) = (875, 1080);
/// Stations are kept at least this far apart (tenths of a MHz), so each has clear static
/// on both sides.
const SPACING: i32 = 8;
/// Within this of a station (MHz) it comes in at full strength.
pub const FULL: f32 = 0.05;
/// Within this the needle is on the station: resting here tunes in, and letting go of the
/// dial here pulls the needle onto it, as a set's AFC did.
pub const LOCK: f32 = 0.15;
/// Beyond this the station is gone: nothing of it is heard, and it is left.
pub const CAPTURE: f32 = 0.30;
/// The needle rests this long on a station before the server is asked for it.
const REST: Duration = Duration::from_millis(300);
/// A station that has been left is stopped once its music has faded.
const FADE: Duration = Duration::from_millis(150);

/// The frequency an administrator typed, in tenths of a MHz, when it is on the FM band:
/// "98.3", "98,3" and "98.3 FM" all are.
pub fn wanted(frequency: &str) -> Option<i32> {
    let number: String = frequency.trim().chars().take_while(|c| c.is_ascii_digit() || matches!(c, '.' | ',')).collect();
    let mhz: f64 = number.replace(',', ".").parse().ok()?;
    let tenths = (mhz * 10.0).round() as i32;
    (BAND.0..=BAND.1).contains(&tenths).then_some(tenths)
}

/// A place on the band from a station's id alone (FNV-1a, so the same on every run and build).
fn from_id(id: &str) -> i32 {
    let hash = id.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
    BAND.0 + (hash % (BAND.1 - BAND.0 + 1) as u64) as i32
}

/// The free place nearest `want`: at least `spacing` from every place taken (upwards first).
fn free_near(want: i32, taken: &[i32], spacing: i32) -> Option<i32> {
    (0..=BAND.1 - BAND.0).flat_map(|k| [want + k, want - k]).find(|t| (BAND.0..=BAND.1).contains(t) && taken.iter().all(|p| (p - t).abs() >= spacing))
}

/// Where each station sits on the dial, in tenths of a MHz, for `(id, frequency)` pairs.
///
/// A station keeps the frequency it was given when that is on the band and no other station
/// is within `SPACING` of it. Of two that clash, the one with the lower id stays and the
/// other moves to the nearest free place. A station with no usable frequency gets a place
/// worked out from its id. The answer depends only on the set of stations, not their order,
/// so a station is found at the same frequency every time.
pub fn place(stations: &[(&str, &str)]) -> Vec<i32> {
    let mut order: Vec<usize> = (0..stations.len()).collect();
    // Those with a frequency of their own choose first, then by id.
    order.sort_by_key(|i| (wanted(stations[*i].1).is_none(), stations[*i].0, stations[*i].1));
    let mut taken: Vec<i32> = Vec::with_capacity(stations.len());
    let mut places = vec![BAND.0; stations.len()];
    for i in order {
        let (id, frequency) = stations[i];
        let want = wanted(frequency).unwrap_or_else(|| from_id(id));
        // A band too full for the spacing packs closer rather than leaving a station out.
        let at = (0..=SPACING).rev().find_map(|s| free_near(want, &taken, s)).unwrap_or(want);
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
    let (lo, hi) = (BAND.0 as f32 / 10.0, BAND.1 as f32 / 10.0);
    let mut edges: Vec<f32> = places.to_vec();
    edges.extend([lo, hi]);
    edges.sort_by(f32::total_cmp);
    let (a, b) = edges.windows(2).map(|w| (w[0], w[1])).max_by(|x, y| (x.1 - x.0).total_cmp(&(y.1 - y.0))).unwrap_or((lo, hi));
    (((a + b) / 2.0) * 10.0).round() / 10.0
}

fn clamp(mhz: f32) -> f32 {
    mhz.clamp(BAND.0 as f32 / 10.0, BAND.1 as f32 / 10.0)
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
    /// The station under the needle couldn't be tuned in; not asked again until the needle moves off.
    failed: RefCell<Option<String>>,
    /// The live station as last seen, to tell when it changes.
    live: RefCell<Option<String>>,
    on_screen: Cell<bool>,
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
    /// Switch the FM page between the station tiles and the Tuner.
    pub fn set_tuner_view(self: &Rc<Self>, on: bool) {
        self.cfg.borrow_mut().fm_tuner = on;
        self.save();
        self.each_tuner(|t| t.set_on(on));
        self.tuner_sync(false);
    }

    /// Run `f` for the tuner state of both windows (each has its own copy of the global).
    pub fn each_tuner(&self, f: impl Fn(&crate::Tuner)) {
        f(&self.ui.global::<crate::Tuner>());
        f(&self.mini.global::<crate::Tuner>());
    }

    /// The Tuner is what the listener is looking at.
    fn tuner_on_screen(&self) -> bool {
        let w = self.ui.window();
        self.cfg.borrow().fm_tuner && self.route() == Route::Page(P_FM) && w.is_visible() && !w.is_minimized()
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

    /// Jump to the next station up (or down) the band.
    pub fn tuner_seek(self: &Rc<Self>, up: bool) {
        let needle = self.tuner.needle.get();
        let mut places: Vec<f32> = self.tuner.places.borrow().iter().map(|(_, p)| *p).collect();
        places.sort_by(f32::total_cmp);
        let next = if up { places.iter().find(|p| **p > needle + 0.01) } else { places.iter().rev().find(|p| **p < needle - 0.01) };
        if let Some(p) = next {
            self.tuner_move(*p);
        }
    }

    /// A station the dial asked for couldn't be tuned in.
    pub fn tuner_failed(&self, id: &str) {
        let d = &self.tuner;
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
            Event::Position { .. } => return,
        }
        // After the queue has taken the event in, so both tell the same story.
        slint::Timer::single_shot(Duration::ZERO, || with_app(|app| app.tuner_sync(false)));
    }

    /// Work out, from where the needle is and what is playing, what to tune in to or leave,
    /// how loud the static and the music are, and what the dial shows. `moved`: the listener
    /// has just moved the needle (only that can tune a station in).
    pub fn tuner_sync(&self, moved: bool) {
        let d = &self.tuner;
        let on_screen = self.tuner_on_screen();
        let opened = on_screen && !d.on_screen.replace(on_screen);
        let live = self.fm.borrow().as_ref().map(|l| l.id.clone());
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
        let heard = live.is_some() && loaded && playing && d.started.get() == token && !d.buffering.get();
        let (music, fade) = mix(live_off.map(signal).unwrap_or(1.0));
        let hiss = if !active || (loaded && playing && live.is_none()) || (live.is_some() && !playing) {
            // Off screen, other music playing, or the station paused: no static.
            0.0
        } else if heard {
            fade
        } else {
            // Nothing tuned, or a station still on its way: static covers the wait.
            1.0
        };
        let music = if active && live.is_some() { music } else { 1.0 };
        if d.asked.replace((hiss, music)) != (hiss, music) {
            self.engine.set_static(hiss);
            self.engine.set_music_level(music);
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
        self.each_tuner(|t| {
            use slint::Model;
            t.set_needle(if needle == 0.0 { BAND.0 as f32 / 10.0 } else { needle });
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
            d.dialled.borrow_mut().push(id.to_string());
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
    fn a_typed_frequency_is_used_when_it_is_on_the_band() {
        assert_eq!(wanted("98.3"), Some(983));
        assert_eq!(wanted(" 98,3 FM"), Some(983));
        assert_eq!(wanted("87.5"), Some(875));
        assert_eq!(wanted("108"), Some(1080));
        assert_eq!(wanted("108.1"), None);
        assert_eq!(wanted("87.4"), None);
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
        // "d" is too close to "c" to tell apart: it moves just clear of it, upwards first.
        assert_eq!(places[3], 1015 + SPACING);
        assert!(places.iter().all(|p| (BAND.0..=BAND.1).contains(p)), "{places:?}");
        assert!(apart(&places) >= SPACING, "{places:?}");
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
        // Of two on one frequency the lower id keeps it.
        assert_eq!((places[2], places[5]), (1015, 1015 - SPACING));
        // From the id alone, so it is the same on any computer: these are fixed values.
        assert_eq!(from_id("b"), from_id("b"));
        assert_eq!(place(&[("0c2d", "")]), vec![from_id("0c2d")]);
        assert_ne!(from_id("b"), from_id("e"));
    }

    #[test]
    fn a_station_at_the_edge_of_the_band_moves_inwards() {
        let places = place(&[("a", "108.0"), ("b", "108.0"), ("c", "87.5"), ("d", "87.6")]);
        assert_eq!(places, vec![1080, 1080 - SPACING, 875, 875 + SPACING]);
    }

    #[test]
    fn a_crowded_band_still_places_every_station() {
        let ids: Vec<String> = (0..60).map(|i| format!("station-{i}")).collect();
        let stations: Vec<(&str, &str)> = ids.iter().map(|i| (i.as_str(), "")).collect();
        let places = place(&stations);
        assert!(places.iter().all(|p| (BAND.0..=BAND.1).contains(p)));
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
