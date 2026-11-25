//! Settings → Interface → Sidebar → Artwork: Visible keeps the sidebar's cover, Hidden drops it,
//! Adaptive rolls it away (animated) while the mini player is open and brings it back after.
use slint::{
    platform::{PointerEventButton, WindowEvent},
    ComponentHandle, LogicalPosition, LogicalSize,
};
use std::{cell::Cell, rc::Rc, time::Duration};

slint::slint! {
    #[edition = "1.19"]
    export { AppWindow, Auth, Player, Prefs } from "../ui/app.slint";
}

fn settle(ui: &AppWindow, ms: u64) {
    for _ in 0..(ms / 20) {
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(20));
        slint::platform::update_timers_and_animations();
    }
    ui.window().dispatch_event(WindowEvent::PointerMoved { position: LogicalPosition::new(600., 5.) });
}

/// Click where the cover sits when shown (measured with SLINT_EMIT_DEBUG_INFO=1 and ElementHandle
/// at this window size: y 522..698, centred in the 196 px sidebar); true if it played or paused.
fn cover_clicked(ui: &AppWindow, toggles: &Cell<i32>) -> bool {
    let before = toggles.get();
    let position = LogicalPosition::new(98., 610.);
    let w = ui.window();
    w.dispatch_event(WindowEvent::PointerMoved { position });
    w.dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
    w.dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
    toggles.get() > before
}

#[test]
fn artwork_follows_the_setting_and_the_mini_player() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1000., 900.));
    ui.global::<Auth>().set_signed_in(true);
    ui.global::<Player>().set_has_track(true);
    ui.global::<Prefs>().set_cover_tap(true);
    let toggles = Rc::new(Cell::new(0));
    let t = toggles.clone();
    ui.global::<Player>().on_toggle(move || t.set(t.get() + 1));
    ui.show().unwrap();
    settle(&ui, 500);
    assert_eq!(ui.global::<Prefs>().get_sidebar_art(), 1, "Adaptive is the default");
    assert!(cover_clicked(&ui, &toggles), "adaptive, mini player closed: the cover should be there");

    ui.global::<Player>().set_mini_open(true);
    settle(&ui, 600);
    assert!(!cover_clicked(&ui, &toggles), "adaptive, mini player open: the cover should have rolled away");

    ui.global::<Player>().set_mini_open(false);
    settle(&ui, 600);
    assert!(cover_clicked(&ui, &toggles), "adaptive, mini player closed again: the cover should be back");

    ui.global::<Prefs>().set_sidebar_art(0);
    ui.global::<Player>().set_mini_open(true);
    settle(&ui, 600);
    assert!(cover_clicked(&ui, &toggles), "visible: the cover stays with the mini player open");

    ui.global::<Prefs>().set_sidebar_art(2);
    ui.global::<Player>().set_mini_open(false);
    settle(&ui, 600);
    assert!(!cover_clicked(&ui, &toggles), "hidden: no cover");
}
