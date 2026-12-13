//! Orbits: the show's moving picture, a style beside Artwork (ui/show.slint).
//!
//! Based on AudiOrbits by Hexxon (GPLv3), a Wallpaper Engine wallpaper: its orbit generator
//! (`gen.rs`), its scene and colour maths (`scene.rs`) and its audio levelling (`spectrum.rs`),
//! ported to Rust. With the OpenGL renderer it is drawn on the GPU at the view's full
//! resolution (`gl.rs`); otherwise, or if that can't start, on the CPU (`Scene::draw`) at as
//! many pixels as fit the frame's time, scaled up smoothly.
//!
//! It runs only while it can be seen: the show is open in Orbits and its window is not
//! minimised. Otherwise its timer is stopped, the audio tap is off and the picture is let go.

pub mod analysis;
pub mod form;
pub mod gen;
pub mod library;
pub mod path;
pub mod gl;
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
/// The pixels the CPU draws at first; a larger view is shown scaled up. It then draws more,
/// up to the view's own size, or fewer, as its frames' cost allows (`adapt`).
const MAX_PIXELS: u32 = 300_000;
const MIN_PIXELS: u32 = 120_000;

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
    /// The CPU's pixel budget, and its cost over the last frames (`adapt`).
    cap: u32,
    cpu_cost: Duration,
    cpu_frames: u32,
    /// The scene moved since the GPU last drew it.
    moved: bool,
    /// Song Ahead: when the songs wanted were last told, and the track then.
    told: Option<(Instant, u64)>,
    /// Song Ahead: whether the track heard (by its token) is a station's ad or host talking,
    /// and whether that is what is heard now.
    talk: Option<(u64, bool)>,
    quiet: bool,
    /// The longest time between two pictures since the stats were last told (MEDU_ORBITS_STATS).
    gap: Duration,
    /// When the tap last had new sound.
    fed: Instant,
}

/// Drawing on the GPU, in the show window's OpenGL context.
#[derive(Default)]
enum Gpu {
    /// Not known yet: the window hasn't drawn since the notifier was set.
    #[default]
    Unknown,
    Ready { renderer: gl::Renderer, shown: Option<(u32, u32, u32)> },
    /// The software renderer, or OpenGL couldn't do it: the CPU draws.
    No,
}

thread_local! {
    /// Song Ahead's songs, worked out in the background (made when first wanted).
    static SONGS: RefCell<Option<library::Library>> = const { RefCell::new(None) };
    static GPU: RefCell<Gpu> = const { RefCell::new(Gpu::Unknown) };
    static NOTIFIER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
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
        song: p.mode == 1,
        sleep: p.idle == 1,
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

/// The size the CPU draws at for a view of `w` × `h` physical pixels, `cap` pixels at most.
pub fn render_size(w: u32, h: u32, cap: u32) -> (u32, u32) {
    let (w, h) = (w.max(2), h.max(2));
    let px = w as u64 * h as u64;
    if px <= cap as u64 {
        return (w, h);
    }
    let k = (cap as f64 / px as f64).sqrt();
    (((w as f64 * k) as u32).max(2), ((h as f64 * k) as u32).max(2))
}

/// The CPU's next pixel budget, from what `frames` frames at `cap` cost: it may take up to half
/// a frame's time (the rest is the window's own drawing and everything else), growing a step
/// at a time while well under that, and shrinking at once when over. Never past `view` pixels.
pub fn adapt(cap: u32, cost: Duration, frames: u32, frame: Duration, view: u32) -> u32 {
    if frames == 0 {
        return cap;
    }
    let each = cost.as_secs_f64() / frames as f64;
    let budget = frame.as_secs_f64() * 0.5;
    let next = if each > budget {
        // Cost goes with pixels; aim a little under.
        (cap as f64 * (budget * 0.85 / each).max(0.5)) as u32
    } else if each < budget * 0.6 {
        (cap as f64 * 1.25) as u32
    } else {
        cap
    };
    next.clamp(MIN_PIXELS, view.max(MIN_PIXELS))
}

/// Draw on the GPU when the show window renders with OpenGL: Slint calls back just before
/// it draws the window, and the picture is drawn into a texture there.
fn use_gpu(app: &App) {
    if NOTIFIER.get() {
        return;
    }
    NOTIFIER.set(true);
    let mini = app.mini.as_weak();
    let set = app.mini.window().set_rendering_notifier(move |state, api| {
        let Some(mini) = mini.upgrade() else { return };
        match state {
            slint::RenderingState::BeforeRendering => gpu_frame(&mini, api),
            slint::RenderingState::RenderingTeardown => {
                // The context goes: so does all of it, and the picture made from it.
                if let Gpu::Ready { renderer, .. } = GPU.replace(Gpu::Unknown) {
                    unsafe { renderer.destroy() };
                }
                if RUN.with(|r| r.borrow().is_some()) {
                    mini.global::<Show>().set_orbits(Image::default());
                }
            }
            _ => {}
        }
    });
    if set.is_err() {
        // The software renderer: the CPU draws.
        GPU.set(Gpu::No);
    }
}

fn gpu_failed(why: &str) {
    eprintln!("Orbits: drawing on the CPU, as OpenGL couldn't ({why})");
    GPU.set(Gpu::No);
}

fn gpu_frame(mini: &crate::MiniWindow, api: &slint::GraphicsAPI<'_>) {
    let running = RUN.with(|r| r.borrow().is_some());
    let mut gpu = GPU.take();
    if !running {
        // Not showing: let go of its textures (about 60 MB at full screen).
        if let Gpu::Ready { renderer, .. } = gpu {
            unsafe { renderer.destroy() };
            gpu = Gpu::Unknown;
        }
        GPU.set(gpu);
        return;
    }
    if let Gpu::Unknown = gpu {
        let slint::GraphicsAPI::NativeOpenGL { get_proc_address } = api else {
            GPU.set(Gpu::No);
            return;
        };
        let context = unsafe { glow::Context::from_loader_function_cstr(|name| get_proc_address(name)) };
        match unsafe { gl::Renderer::new(context) } {
            Ok(renderer) => {
                if std::env::var_os("MEDU_ORBITS_STATS").is_some() {
                    eprintln!("Orbits: drawing on the GPU ({:?})", renderer.flavour());
                }
                gpu = Gpu::Ready { renderer, shown: None };
            }
            Err(e) => return gpu_failed(&e),
        }
    }
    let Gpu::Ready { renderer, shown } = &mut gpu else {
        GPU.set(gpu);
        return;
    };
    let size = mini.window().size();
    let drawn = RUN.with(|r| {
        let mut r = r.borrow_mut();
        let run = r.as_mut()?;
        let resized = shown.is_none_or(|(_, w, h)| (w, h) != (size.width.max(2), size.height.max(2)));
        // Move the picture on, once for this picture the screen will show (at the frame rate
        // chosen, when that is below the screen's).
        let now = Instant::now();
        if now.duration_since(run.last) + Duration::from_millis(3) >= run.frame {
            with_app(|app| {
                advance(app, run, now);
                tell(app, run, now, (size.width, size.height), true);
            });
            run.moved = true;
        }
        if !run.moved && !resized {
            return Some(Ok(None));
        }
        run.moved = false;
        let start = Instant::now();
        let result = unsafe { renderer.render(&run.scene, size.width, size.height) };
        run.cost += start.elapsed();
        // And the next one, at the screen's pace (a lower frame rate chosen: the timer asks).
        if run.frame <= Duration::from_micros(16_667) {
            mini.window().request_redraw();
        }
        Some(result.map(Some))
    });
    match drawn {
        Some(Ok(Some((tex, w, h)))) => {
            // A new picture in the same texture: the view has to be repainted to show it.
            let show = mini.global::<Show>();
            show.set_orbits_frame((show.get_orbits_frame() + 1) & 0xFFFF);
            let id = tex.0.get();
            if *shown != Some((id, w, h)) {
                *shown = Some((id, w, h));
                let image = unsafe {
                    slint::BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(tex.0, (w, h).into())
                        .origin(slint::BorrowedOpenGLTextureOrigin::BottomLeft)
                        .build()
                };
                mini.global::<Show>().set_orbits(image);
            }
            GPU.set(gpu);
        }
        Some(Err(e)) => {
            if let Gpu::Ready { renderer, .. } = gpu {
                unsafe { renderer.destroy() };
            }
            mini.global::<Show>().set_orbits(Image::default());
            gpu_failed(&e);
        }
        _ => GPU.set(gpu),
    }
}

/// The song heard at a moment, and the one after it: (its timeline, seconds until it starts if
/// already decoded, where in it it starts).
struct Known {
    song: library::Song,
    now: f64,
    next: Option<(Option<library::Song>, Option<f64>, f64)>,
}

/// Which song is heard as this frame shows, and where; tells the library what to work out.
fn song_ahead(app: &App, run: &mut Runner, start: Instant) -> Option<Known> {
    run.quiet = false;
    let rate = app.engine.output_rate();
    let heard = app.engine.tap().heard_frame(start + run.frame, rate)?;
    let playing = app.engine.playing();
    let (part, now, after) = playing.at(heard, rate)?;
    // An ad or the host talking is no song: nothing is worked out for it, and Song Ahead shows
    // it as when nothing plays.
    let talk = match run.talk {
        Some((token, talk)) if token == part.token => talk,
        _ => {
            let talk = app.q.borrow().tracks.iter().filter(|t| t.is_talk()).any(|t| app.source_of(&t.id).as_ref() == Some(&part.source));
            run.talk = Some((part.token, talk));
            talk
        }
    };
    if talk {
        run.quiet = true;
        if run.told.is_none_or(|(_, token)| token != part.token) {
            SONGS.with(|s| s.borrow().as_ref().map(|l| l.want(&[])));
            run.told = Some((start, part.token));
        }
        return None;
    }
    let next = after.map(|a| (a.source.clone(), Some((a.start_frame as f64 - heard) / rate.max(1) as f64), a.base)).or_else(|| playing.next.clone().map(|n| (n, None, 0.0)));
    SONGS.with(|s| {
        let mut s = s.borrow_mut();
        let lib = s.get_or_insert_with(|| library::Library::new(app.paths.streams.with_file_name("orbits")));
        // From where it is heard, now and then (and at once for another track or a seek).
        let due = run.told.is_none_or(|(t, token)| token != part.token || start.duration_since(t) > Duration::from_millis(400));
        if due {
            let mut wanted = vec![(part.source.clone(), now)];
            if let Some((n, _, base)) = &next {
                // (Not an ad or the host coming up next.)
                let talk = app.q.borrow().tracks.iter().filter(|t| t.is_talk()).any(|t| app.source_of(&t.id).as_ref() == Some(n));
                if !talk {
                    wanted.push((n.clone(), *base));
                }
            }
            lib.want(&wanted);
            run.told = Some((start, part.token));
        }
        Some(Known { song: lib.song(&part.source)?, now, next: next.map(|(n, after, base)| (lib.song(&n), after, base)) })
    })
}

/// Whether the picture is told music plays: in Song Ahead an ad or the host talking (on its
/// own, or over a song turned down under it) is shown as nothing playing. Classic is as it was.
fn shows_playing(playing: bool, song_mode: bool, talk: bool) -> bool {
    playing && !(song_mode && talk)
}

/// A song's timeline, unless the worker has it this moment.
fn try_song(song: &std::sync::Mutex<analysis::Timeline>) -> Option<std::sync::MutexGuard<'_, analysis::Timeline>> {
    match song.try_lock() {
        Ok(g) => Some(g),
        Err(std::sync::TryLockError::Poisoned(p)) => Some(p.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => None,
    }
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
                use_gpu(app);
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
                    cap: MAX_PIXELS,
                    cpu_cost: Duration::ZERO,
                    cpu_frames: 0,
                    moved: true,
                    told: None,
                    talk: None,
                    quiet: false,
                    gap: Duration::ZERO,
                    fed: Instant::now(),
                });
            }
            (false, true) => {
                // Nothing more to work out while it isn't seen.
                SONGS.with(|s| s.borrow().as_ref().map(|l| l.want(&[])));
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
        // On the GPU the picture moves as the window draws, once for each picture the screen
        // shows (gpu_frame): a timer of its own drifts against the screen's refresh, so some
        // refreshes would get two moves and some none, and the picture would stick.
        if GPU.with(|g| matches!(*g.borrow(), Gpu::Ready { .. })) {
            window.request_redraw();
            return;
        }
        let start = Instant::now();
        advance(app, run, start);
        let size = window.size();
        let (w, h) = if GPU.with(|g| !matches!(*g.borrow(), Gpu::No)) {
            // OpenGL not set up yet: the window's next drawing does it.
            run.moved = true;
            window.request_redraw();
            (size.width, size.height)
        } else {
            let (w, h) = render_size(size.width, size.height, run.cap);
            let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
            let drawing = Instant::now();
            run.scene.draw(buffer.make_mut_bytes(), w as usize, h as usize);
            run.cpu_cost += drawing.elapsed();
            run.cpu_frames += 1;
            app.mini.global::<Show>().set_orbits(Image::from_rgba8(buffer));
            if run.cpu_frames == 30 {
                run.cap = adapt(run.cap, run.cpu_cost, run.cpu_frames, run.frame, size.width.saturating_mul(size.height));
                run.cpu_cost = Duration::ZERO;
                run.cpu_frames = 0;
            }
            (w, h)
        };
        tell(app, run, start, (w, h), false);
    });
}

/// Move the picture on to `start` (the music heard then, the time passed since the last one).
fn advance(app: &App, run: &mut Runner, start: Instant) {
    run.gap = run.gap.max(start.duration_since(run.last));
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
    // The sound card takes sound in batches (about every 20 ms), less often than the screen
    // shows pictures: a picture between two batches still shows the music heard then (the
    // window above moves on with the clock), not silence. Silence is when none has come for a
    // while (a stall, or nothing playing).
    if written != run.seen {
        run.fed = start;
    }
    let fresh = written > 0 && start.duration_since(run.fed) < Duration::from_millis(150);
    run.seen = written;
    let p = app.mini.global::<crate::Player>();
    // Song Ahead: the song heard as this picture shows, and what is known of it and of
    // the one after it.
    let song_mode = app.cfg.borrow().orbits.mode == 1;
    let known = if song_mode { song_ahead(app, run, start) } else { None };
    if known.is_none() && app.cfg.borrow().orbits.mode != 1 && run.told.is_some() {
        run.told = None;
        SONGS.with(|s| s.borrow().as_ref().map(|l| l.want(&[])));
    }
    // The next song may be this one again (repeat, the same file queued): lock it once.
    // Never wait for a song: while the worker is writing to one, this frame keeps what is
    // shown (`hold`).
    let mut busy = false;
    let guards = known.as_ref().and_then(|k| {
        let next = k.next.as_ref().and_then(|n| n.0.as_ref());
        let same = next.is_some_and(|n| std::sync::Arc::ptr_eq(n, &k.song));
        let Some(song) = try_song(&k.song) else {
            busy = true;
            return None;
        };
        let next = match next.filter(|_| !same) {
            Some(n) => match try_song(n) {
                Some(g) => Some(g),
                None => {
                    busy = true;
                    return None;
                }
            },
            None => None,
        };
        Some((song, next, same))
    });
    let ahead = match (&known, &guards) {
        (Some(k), Some((song, next, same))) if song.at(k.now).is_some() => Some(path::Ahead {
            now: k.now,
            song,
            next: k.next.as_ref().and_then(|n| {
                // Queued, not yet decoded: after this one ends, if its end is known.
                let after = n.1.or_else(|| song.ended.then(|| song.duration() - k.now))?;
                Some(path::Next { after, song: if *same { Some(&**song) } else { next.as_deref() }, base: n.2 })
            }),
        }),
        _ => None,
    };
    let input = Input {
        // An ad or the host talking (over the music too) shows as nothing playing in Song Ahead.
        playing: shows_playing(p.get_playing(), song_mode, run.quiet || app.fm_over_heard()),
        samples: fresh.then_some((&run.samples[..], app.engine.output_rate())),
        accent: rgb(p.get_art_accent()),
        bg: rgb(p.get_art_bg()),
        deep: rgb(p.get_art_deep()),
        ahead,
        hold: busy,
    };
    run.scene.step(dt, &input);
    drop(input);
    drop(guards);
}

/// The frame's cost, and every 300 frames, with MEDU_ORBITS_STATS, how it went.
fn tell(app: &App, run: &mut Runner, start: Instant, (w, h): (u32, u32), on_gpu: bool) {
    run.cost += start.elapsed();
    run.frames += 1;
    if run.frames == 300 {
        if std::env::var_os("MEDU_ORBITS_STATS").is_some() {
            let lead = app.engine.tap().lead(app.engine.output_rate()).unwrap_or_default();
            eprintln!(
                "Orbits ({}): {w}x{h}, {:.2} ms a frame, longest between two {:.1} ms; the newest tapped sample is heard in {:.0} ms",
                if on_gpu { "GPU" } else { "CPU" },
                run.cost.as_secs_f64() * 1000.0 / run.frames as f64,
                run.gap.as_secs_f64() * 1000.0,
                lead.as_secs_f64() * 1000.0
            );
        }
        run.cost = Duration::ZERO;
        run.frames = 0;
        run.gap = Duration::ZERO;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ad_or_the_host_talking_shows_as_nothing_playing_in_song_ahead_only() {
        assert!(shows_playing(true, true, false));
        assert!(!shows_playing(true, true, true));
        assert!(!shows_playing(false, true, false));
        // Classic takes no notice.
        assert!(shows_playing(true, false, true));
        assert!(!shows_playing(false, false, false));
    }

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
        assert_eq!(render_size(400, 400, MAX_PIXELS), (400, 400));
        let (w, h) = render_size(3840, 2160, MAX_PIXELS);
        assert!(w * h <= MAX_PIXELS && w * h > MAX_PIXELS * 9 / 10, "{w}x{h}");
        assert!(((w as f32 / h as f32) - 16.0 / 9.0).abs() < 0.01);
        assert_eq!(render_size(0, 0, MAX_PIXELS), (2, 2));
    }

    #[test]
    fn the_cpu_draws_as_many_pixels_as_the_frame_allows() {
        let frame = frame_time(1);
        let view = 2880 * 1800;
        let ms = |m: f64| Duration::from_secs_f64(m / 1000.0 * 30.0);
        // Cheap frames: more pixels, a step at a time, up to the view's own.
        assert_eq!(adapt(300_000, ms(2.0), 30, frame, view), 375_000);
        assert_eq!(adapt(5_000_000, ms(1.0), 30, frame, view), view);
        // Near the budget (half a frame): as it is.
        assert_eq!(adapt(1_000_000, ms(6.5), 30, frame, view), 1_000_000);
        // Over it: fewer, at once, aiming under it.
        let less = adapt(1_000_000, ms(10.0), 30, frame, view);
        assert!((700_000..715_000).contains(&less), "{less}");
        // By half at most at a time.
        assert_eq!(adapt(1_000_000, ms(16.0), 30, frame, view), 500_000);
        assert_eq!(adapt(200_000, ms(100.0), 30, frame, view), MIN_PIXELS);
        // A small window: all of it.
        assert_eq!(adapt(300_000, ms(1.0), 30, frame, 400 * 300), 120_000);
        assert_eq!(adapt(300_000, Duration::ZERO, 0, frame, view), 300_000);
    }
}
