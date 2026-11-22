//! With Settings → Sidebar → Playback Controls off, the sidebar still has its volume slider.
use slint::{
    platform::{PointerEventButton, WindowEvent},
    ComponentHandle, LogicalPosition, LogicalSize,
};
use std::{cell::RefCell, rc::Rc};

slint::slint! {
    #[edition = "1.19"]
    export { AppWindow, Auth, Player, Prefs } from "../ui/app.slint";
}

fn drag(ui: &AppWindow, from: (f32, f32), to: (f32, f32)) {
    let w = ui.window();
    let at = |x: f32, y: f32| LogicalPosition::new(x, y);
    w.dispatch_event(WindowEvent::PointerMoved { position: at(from.0, from.1) });
    w.dispatch_event(WindowEvent::PointerPressed { position: at(from.0, from.1), button: PointerEventButton::Left });
    for i in 1..=10 {
        let t = i as f32 / 10.;
        w.dispatch_event(WindowEvent::PointerMoved { position: at(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t) });
    }
    w.dispatch_event(WindowEvent::PointerReleased { position: at(to.0, to.1), button: PointerEventButton::Left });
}

#[test]
fn volume_stays_without_the_playback_controls() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1000., 760.));
    ui.global::<Auth>().set_signed_in(true);
    ui.global::<Player>().set_has_track(true);
    ui.global::<Player>().set_volume(0.2);
    let volumes = Rc::new(RefCell::new(Vec::<f32>::new()));
    let v = volumes.clone();
    ui.global::<Player>().on_set_volume(move |x| v.borrow_mut().push(x));
    ui.global::<Prefs>().set_sidebar_controls(false);
    ui.show().unwrap();
    slint::platform::update_timers_and_animations();
    // Measured with SLINT_EMIT_DEBUG_INFO=1 and ElementHandle at this size: the volume row is at
    // x 12..184, y 681..705 (the speaker icon first, then the slider).
    drag(&ui, (45., 693.), (175., 693.));
    let vs = volumes.borrow();
    assert!(vs.len() >= 5, "no volume slider under the artwork: {vs:?}");
    assert!(vs.last().unwrap() > &vs[0] && *vs.last().unwrap() > 0.8, "volume did not follow the drag: {vs:?}");
}
