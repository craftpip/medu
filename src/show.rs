//! The show: the player's third mode, after the main window and the mini player. The mini
//! player's window grows to the show's size and draws what is playing large (ui/show.slint).
//! Leaving it puts the window back at the mini player's size.

use crate::app::{with_app, App};
use crate::*;
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

/// Covers elsewhere are 256 px, which is a blur at this size.
const ART_SIZE: u32 = 1400;

thread_local! {
    /// The cover (image id) that the show's full-size picture is of, or is being fetched for.
    static ART_FOR: RefCell<String> = const { RefCell::new(String::new()) };
}

pub fn wire(app: &Rc<App>) {
    let show = app.mini.global::<Show>();
    show.set_style(valid_style(app.cfg.borrow().show_style, show.get_styles().row_count()));
    show.on_close(|| with_app(|app| app.close_show()));
    show.on_track_changed(|| with_app(load_art));
    show.on_style_picked(|style| {
        with_app(|app| {
            app.cfg.borrow_mut().show_style = style;
            app.save();
            crate::orbits::sync(app);
        })
    });
}

/// The window's size as the mini player and as the show: each always opens at its own.
const MINI_SIZE: (f32, f32) = (380.0, 600.0);
const SHOW_SIZE: (f32, f32) = (620.0, 740.0);

/// A saved style that this version does not have (an older build, an edited file) is the first one.
fn valid_style(saved: i32, count: usize) -> i32 {
    if saved >= 0 && (saved as usize) < count { saved } else { 0 }
}

impl App {
    /// Switch to the show, from the main window or the mini player (which opens if it was not).
    pub fn open_show(self: &Rc<Self>) {
        let show = self.mini.global::<Show>();
        show.set_awake(true);
        show.set_menu_open(false);
        show.set_active(true);
        self.show_player_window();
        self.mini.window().set_size(slint::LogicalSize::new(SHOW_SIZE.0, SHOW_SIZE.1));
        load_art(self);
        crate::orbits::sync(self);
    }

    /// Back to the ordinary mini player.
    pub fn close_show(&self) {
        let show = self.mini.global::<Show>();
        if !show.get_active() {
            return;
        }
        show.set_active(false);
        self.mini.window().set_size(slint::LogicalSize::new(MINI_SIZE.0, MINI_SIZE.1));
        // The large cover is only worth its memory while it is on screen.
        show.set_has_art(false);
        show.set_art(Image::default());
        ART_FOR.with(|a| a.borrow_mut().clear());
        crate::orbits::sync(self);
    }
}

/// Fetch the playing track's cover at full size; the small one shows until it arrives
/// (and stays, offline or when the server has none).
fn load_art(app: &Rc<App>) {
    let show = app.mini.global::<Show>();
    if !show.get_active() {
        return;
    }
    // The followed device's track, or this computer's.
    let id = if app.target.borrow().is_some() {
        app.remote_image_id()
    } else {
        app.q.borrow().current().map(|t| t.image_id.clone())
    }
    .unwrap_or_default();
    if ART_FOR.with(|a| *a.borrow() == id) {
        return;
    }
    ART_FOR.with(|a| a.borrow_mut().clone_from(&id));
    show.set_has_art(false);
    let Some(client) = app.online().filter(|_| !id.is_empty()) else { return };
    app.task(|app| async move {
        let key = id.clone();
        let pixels = app
            .bg(async move {
                let bytes = client.image_bytes(&id, ART_SIZE).await.ok()?;
                tokio::task::spawn_blocking(move || {
                    let img = image::load_from_memory(&bytes).ok()?.into_rgba8();
                    let img = crate::artwork::squared(&img, false).unwrap_or(img);
                    Some(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(img.as_raw(), img.width(), img.height()))
                })
                .await
                .ok()?
            })
            .await
            .flatten();
        // The track may have changed, or the show closed, while this was on its way.
        if let Some(pixels) = pixels.filter(|_| ART_FOR.with(|a| *a.borrow() == key)) {
            let show = app.mini.global::<Show>();
            show.set_art(Image::from_rgba8(pixels));
            show.set_has_art(true);
        }
    });
}

/// MEDU_SCRIPT commands for the show, for tests: "show", "show-track:Title|Artist|Album|cover.png", …
/// (`minishot` takes its picture: it is the mini player's window.)
pub fn script(app: &Rc<App>, cmd: &str, arg: &str) {
    use slint::platform::{PointerEventButton, WindowEvent};
    let show = app.mini.global::<Show>();
    match cmd {
        // Full screen, as the cover's button does it; "show:1280x720" stays a window, of that size.
        "show" => match arg.split_once('x') {
            None => app.ui.global::<Player>().invoke_switch_show(),
            Some((w, h)) => {
                show.set_awake(true);
                show.set_active(true);
                app.show_player_window();
                app.mini.window().set_size(slint::LogicalSize::new(w.parse().unwrap_or(1280.0), h.parse().unwrap_or(720.0)));
                crate::orbits::sync(app);
            }
        },
        "show-close" => show.invoke_close(),
        "show-menu" => show.set_menu_open(arg != "0"),
        "show-state" => {
            let w = app.mini.window();
            println!(
                "SHOW active={} mini-visible={} fullscreen={} size={:?} style={} awake={} art={} main-visible={}",
                show.get_active(),
                w.is_visible(),
                w.is_fullscreen(),
                w.size(),
                show.get_style(),
                show.get_awake(),
                show.get_has_art(),
                app.ui.window().is_visible()
            );
        }
        // A made-up track in both windows, with a cover (and its colours) from a picture file.
        "show-track" => {
            // "…|cover.png|small" keeps to the small cover, as when offline.
            let small_only = arg.ends_with("|small");
            let mut p = arg.trim_end_matches("|small").splitn(4, '|');
            let (title, artist, album) = (p.next().unwrap_or(""), p.next().unwrap_or(""), p.next().unwrap_or(""));
            let full = p.next().and_then(|path| image::open(path).ok()).map(|i| i.into_rgba8());
            let pixels = |i: &image::RgbaImage| Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(i.as_raw(), i.width(), i.height()));
            // The size covers have everywhere else.
            let small = full.as_ref().map(|i| pixels(&image::imageops::resize(i, 256, 256, image::imageops::FilterType::Triangle)));
            app.ui.global::<Auth>().set_signed_in(true);
            app.each_player(|p| {
                p.set_has_track(true);
                p.set_track_id(title.into());
                p.set_title(title.into());
                p.set_artist(artist.into());
                p.set_album(album.into());
                p.set_duration(240.0);
                p.set_position(84.0);
                p.set_has_art(small.is_some());
                p.set_art(small.clone().unwrap_or_default());
            });
            app.set_art_colors(title, small.as_ref());
            let large = full.as_ref().filter(|_| !small_only);
            show.set_has_art(large.is_some());
            show.set_art(large.map(pixels).unwrap_or_default());
        }
        // The pointer: "show-point:mini,300,80" moves it there (main or mini window), "show-click:…" also clicks.
        "show-point" | "show-click" => {
            let mut p = arg.split(',');
            let window = if p.next() == Some("mini") { app.mini.window() } else { app.ui.window() };
            let mut number = || p.next().and_then(|n| n.parse().ok()).unwrap_or(0.0);
            let position = slint::LogicalPosition::new(number(), number());
            window.dispatch_event(WindowEvent::PointerMoved { position });
            if cmd == "show-click" {
                window.dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
                window.dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
            }
        }
        // A key in the mini player's window: "show-key:escape", "show-key: ".
        "show-key" => {
            let text: slint::SharedString = if arg == "escape" { slint::platform::Key::Escape.into() } else { arg.into() };
            app.mini.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            app.mini.window().dispatch_event(WindowEvent::KeyReleased { text });
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::valid_style;

    #[test]
    fn a_saved_style_this_build_lacks_falls_back_to_the_first() {
        assert_eq!(valid_style(0, 1), 0);
        assert_eq!(valid_style(2, 3), 2);
        assert_eq!(valid_style(3, 3), 0);
        assert_eq!(valid_style(-1, 3), 0);
        assert_eq!(valid_style(1, 0), 0);
    }
}
