//! Orbits: the show's moving picture, a style beside Artwork (ui/show.slint).
//!
//! Based on AudiOrbits by Hexxon (GPLv3), a Wallpaper Engine wallpaper: its orbit generator
//! (`gen.rs`), its scene and colour maths (`scene.rs`) and its audio levelling (`spectrum.rs`),
//! ported to Rust and drawn on the CPU.
//!
//! It runs only while it can be seen: the show is open in Orbits and its window is not
//! minimised. Otherwise its timer is stopped, the audio tap is off and the picture is let go.

pub mod gen;
pub mod scene;
pub mod spectrum;

use crate::app::{with_app, App};
use crate::Show;
use crate::config::OrbitsPrefs;
use scene::{Colors, Input, Rgb, Scene, Settings};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode};
use std::cell::RefCell;
use std::time::{Duration, Instant};

/// Its place in `Show.styles`.
pub const STYLE: i32 = 1;
/// Points in a subset for Settings' Low, Medium (the usual) and High detail.
const DETAIL: [usize; 3] = [512, 1024, 2048];
/// The most pixels it draws; a larger window shows it scaled up.
const MAX_PIXELS: u32 = 300_000;

struct Runner {
    timer: Timer,
    /// How long a frame is (Settings: 30, 60 or 120 a second).
    frame: Duration,
    scene: Scene,
    last: Instant,
    seen: usize,
    /// When the device's extra output latency was last read (macOS: Bluetooth, AirPlay).
    latency_checked: Option<Instant>,
    samples: Vec<f32>,
    /// Frame cost, for MEDU_ORBITS_STATS.
    cost: Duration,
    frames: u32,
}

thread_local! {
    static RUN: RefCell<Option<Runner>> = const { RefCell::new(None) };
}

/// One frame at Settings' frame rate (0 = 30, 1 = 60, 2 = 120 a second; 60 is the usual).
pub fn frame_time(frame_rate: i32) -> Duration {
    Duration::from_micros(match frame_rate {
        0 => 33_333,
        2 => 8_333,
        _ => 16_667,
    })
}

/// The scene's settings from the saved ones; `accent` is the Theme's accent colour at `p.color`.
pub fn scene_settings(p: &OrbitsPrefs, accent: Option<Rgb>) -> Settings {
    Settings {
        colors: match (p.colors, accent) {
            (1, _) => Colors::Rainbow,
            (2, Some(c)) => Colors::One(c),
            _ => Colors::Cover,
        },
        reaction: p.reaction.clamp(0.25, 2.0),
        brightness: p.brightness.clamp(0.5, 1.5),
        speed: p.speed.clamp(0.25, 3.0),
        rotation: p.rotation.clamp(0.0, 5.0),
        glow: p.glow,
        points: DETAIL[p.detail.clamp(0, 2) as usize],
    }
}

fn rgb(c: slint::Color) -> Rgb {
    Rgb(c.red() as f32 / 255.0, c.green() as f32 / 255.0, c.blue() as f32 / 255.0)
}

/// The saved settings, as the scene takes them.
fn settings(app: &App) -> (Settings, Duration) {
    use slint::Model;
    let p = app.cfg.borrow().orbits.clone();
    let accent = app.ui.global::<crate::Theme>().get_accents().row_data(p.color.max(0) as usize).map(rgb);
    (scene_settings(&p, accent), frame_time(p.frame_rate))
}

/// Settings changed: the running picture takes them up at once.
pub fn apply(app: &App) {
    let (set, frame) = settings(app);
    RUN.with(|r| {
        if let Some(run) = r.borrow_mut().as_mut() {
            run.scene.set_settings(set);
            if run.frame != frame {
                run.frame = frame;
                if run.timer.interval() != Duration::from_secs(1) {
                    run.timer.set_interval(frame);
                }
            }
        }
    });
}

/// The size it draws at for a view of `w` × `h` physical pixels.
pub fn render_size(w: u32, h: u32) -> (u32, u32) {
    let (w, h) = (w.max(2), h.max(2));
    let px = w as u64 * h as u64;
    if px <= MAX_PIXELS as u64 {
        return (w, h);
    }
    let k = (MAX_PIXELS as f64 / px as f64).sqrt();
    (((w as f64 * k) as u32).max(2), ((h as f64 * k) as u32).max(2))
}

fn wanted(app: &App) -> bool {
    let show = app.mini.global::<Show>();
    show.get_active() && show.get_style() == STYLE && app.mini.window().is_visible()
}

/// Start or stop, after the show opened or closed or its style changed.
pub fn sync(app: &App) {
    let want = wanted(app);
    RUN.with(|r| {
        let mut r = r.borrow_mut();
        match (want, r.is_some()) {
            (true, false) => {
                app.engine.tap().set_on(true);
                let (set, frame_len) = settings(app);
                let timer = Timer::default();
                timer.start(TimerMode::Repeated, frame_len, || with_app(|app| frame(app)));
                let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
                *r = Some(Runner {
                    timer,
                    frame: frame_len,
                    scene: Scene::with(seed, set),
                    last: Instant::now(),
                    seen: 0,
                    latency_checked: None,
                    samples: vec![0.0; spectrum::N],
                    cost: Duration::ZERO,
                    frames: 0,
                });
            }
            (false, true) => {
                app.engine.tap().set_on(false);
                *r = None;
                app.mini.global::<Show>().set_orbits(Image::default());
            }
            _ => {}
        }
    });
}

fn frame(app: &App) {
    if !wanted(app) {
        // Not from inside its own timer's tick: a moment later.
        Timer::single_shot(Duration::ZERO, || with_app(|app| sync(app)));
        return;
    }
    let window = app.mini.window();
    RUN.with(|r| {
        let mut r = r.borrow_mut();
        let Some(run) = r.as_mut() else { return };
        // Minimised: nothing is drawn, and it only looks once a second to see if it is back.
        if window.is_minimized() {
            if run.timer.interval() != Duration::from_secs(1) {
                run.timer.set_interval(Duration::from_secs(1));
                app.engine.tap().set_on(false);
            }
            run.last = Instant::now();
            return;
        }
        if run.timer.interval() != run.frame {
            run.timer.set_interval(run.frame);
            app.engine.tap().set_on(true);
        }
        let start = Instant::now();
        let dt = start.duration_since(run.last).as_secs_f32();
        run.last = start;
        let tap = app.engine.tap();
        // Follow the output device (headphones come and go): its latency, now and then.
        if run.latency_checked.is_none_or(|t| start.duration_since(t) > Duration::from_secs(2)) {
            tap.set_extra_latency(crate::audio::latency::extra_output_latency());
            run.latency_checked = Some(start);
        }
        // The samples being heard when this picture shows (a frame from now), not the newest:
        // those are still in the sound card's buffer.
        let written = tap.read_heard(&mut run.samples, start + run.frame, app.engine.output_rate());
        let fresh = written != run.seen;
        run.seen = written;
        let p = app.mini.global::<crate::Player>();
        let input = Input {
            playing: p.get_playing(),
            samples: fresh.then_some((&run.samples[..], app.engine.output_rate())),
            accent: rgb(p.get_art_accent()),
            bg: rgb(p.get_art_bg()),
            deep: rgb(p.get_art_deep()),
        };
        run.scene.step(dt, &input);
        let size = window.size();
        let (w, h) = render_size(size.width, size.height);
        let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
        run.scene.draw(buffer.make_mut_bytes(), w as usize, h as usize);
        app.mini.global::<Show>().set_orbits(Image::from_rgba8(buffer));
        run.cost += start.elapsed();
        run.frames += 1;
        if run.frames == 300 {
            if std::env::var_os("MEDU_ORBITS_STATS").is_some() {
                let lead = app.engine.tap().lead(app.engine.output_rate()).unwrap_or_default();
                eprintln!(
                    "Orbits: {w}x{h}, {:.2} ms a frame; the newest tapped sample is heard in {:.0} ms",
                    run.cost.as_secs_f64() * 1000.0 / run.frames as f64,
                    lead.as_secs_f64() * 1000.0
                );
            }
            run.cost = Duration::ZERO;
            run.frames = 0;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_saved_defaults_are_the_usual_look() {
        assert_eq!(scene_settings(&OrbitsPrefs::default(), Some(Rgb(1.0, 0.0, 0.0))), Settings::default());
        assert_eq!(frame_time(OrbitsPrefs::default().frame_rate), Duration::from_micros(16_667));
        // Out-of-range values in an edited file are held to what Settings offers.
        let wild = OrbitsPrefs { colors: 9, reaction: 50.0, brightness: -1.0, speed: 0.0, rotation: -3.0, detail: 7, frame_rate: 5, ..OrbitsPrefs::default() };
        let s = scene_settings(&wild, None);
        assert_eq!((s.colors, s.reaction, s.brightness, s.speed, s.rotation, s.points), (Colors::Cover, 2.0, 0.5, 0.25, 0.0, 2048));
        assert_eq!(frame_time(0), Duration::from_micros(33_333));
        assert_eq!(frame_time(2), Duration::from_micros(8_333));
        assert_eq!(scene_settings(&OrbitsPrefs { colors: 2, ..OrbitsPrefs::default() }, Some(Rgb(0.0, 0.0, 1.0))).colors, Colors::One(Rgb(0.0, 0.0, 1.0)));
    }

    #[test]
    fn large_views_are_drawn_smaller_and_keep_their_shape() {
        assert_eq!(render_size(400, 400), (400, 400));
        let (w, h) = render_size(3840, 2160);
        assert!(w * h <= MAX_PIXELS && w * h > MAX_PIXELS * 9 / 10, "{w}x{h}");
        assert!(((w as f32 / h as f32) - 16.0 / 9.0).abs() < 0.01);
        assert_eq!(render_size(0, 0), (2, 2));
    }
}
