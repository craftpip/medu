// The mini player moves its window when dragged anywhere (its cover too, which
// ignores clicks), but clicks still reach its buttons and the sliders keep their own drags.
use slint::{ComponentHandle, LogicalPosition, platform::{PointerEventButton, WindowEvent}};
use std::{cell::RefCell, rc::Rc};

slint::slint! {
    #[edition = "1.19"]
    export { MiniWindow, Player } from "../ui/app.slint";
}

fn at(x: f32, y: f32) -> LogicalPosition {
    LogicalPosition::new(x, y)
}

fn press(ui: &MiniWindow, x: f32, y: f32) {
    ui.window().dispatch_event(WindowEvent::PointerMoved { position: at(x, y) });
    ui.window().dispatch_event(WindowEvent::PointerPressed { position: at(x, y), button: PointerEventButton::Left });
}

fn release(ui: &MiniWindow, x: f32, y: f32) {
    ui.window().dispatch_event(WindowEvent::PointerReleased { position: at(x, y), button: PointerEventButton::Left });
}

fn drag(ui: &MiniWindow, from: (f32, f32), to: (f32, f32)) {
    press(ui, from.0, from.1);
    for i in 1..=10 {
        let t = i as f32 / 10.0;
        ui.window().dispatch_event(WindowEvent::PointerMoved { position: at(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t) });
    }
    release(ui, to.0, to.1);
}

#[test]
fn drags_move_the_window_but_clicks_and_sliders_still_work() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MiniWindow::new().unwrap();
    // No custom chrome: no header or shadow margin, so the layout is easy to place.
    ui.window().set_size(slint::LogicalSize::new(380., 660.));
    let toggles = Rc::new(RefCell::new(0));
    let volumes = Rc::new(RefCell::new(Vec::<f32>::new()));
    let p = ui.global::<Player>();
    p.set_has_track(true);
    let t = toggles.clone();
    p.on_toggle(move || *t.borrow_mut() += 1);
    let v = volumes.clone();
    p.on_set_volume(move |x| v.borrow_mut().push(x));
    ui.show().unwrap();
    slint::platform::update_timers_and_animations();

    // The play button (centre of the controls, which sit as a group in the middle of the window) still clicks.
    press(&ui, 190., 516.);
    release(&ui, 190., 516.);
    assert_eq!(*toggles.borrow(), 1, "play button click was swallowed");

    // The cover is only a picture: a click on it doesn't play or pause...
    press(&ui, 190., 200.);
    release(&ui, 190., 200.);
    assert_eq!(*toggles.borrow(), 1, "a click on the cover played or paused");

    // ...and dragging from it moves the window like the rest of the backdrop.
    drag(&ui, (190., 200.), (250., 260.));
    assert_eq!(*toggles.borrow(), 1, "a drag on the cover counted as a click");

    // The volume slider follows the drag instead of moving the window.
    drag(&ui, (100., 566.), (250., 566.));
    let vs = volumes.borrow();
    assert!(vs.len() >= 5, "volume drag was taken over: {vs:?}");
    assert!(vs.last().unwrap() > &vs[0] && *vs.last().unwrap() > 0.6, "volume did not follow the drag: {vs:?}");
}
