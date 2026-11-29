use slint::{ComponentHandle, LogicalPosition, platform::{PointerEventButton, WindowEvent}};
use std::{cell::RefCell, rc::Rc};

slint::slint! {
    #[edition = "1.19"]
    export { AppWindow, Auth, WindowChrome } from "../ui/app.slint";
}

fn press(ui: &AppWindow, x: f32, y: f32) {
    let position = LogicalPosition::new(x, y);
    ui.window().dispatch_event(WindowEvent::PointerMoved { position });
    ui.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
}

#[test]
fn resize_grip_releases_the_pointer_after_handing_off_to_the_compositor() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    ui.global::<Auth>().set_signed_in(true);
    ui.global::<WindowChrome>().set_enabled(true);
    ui.global::<WindowChrome>().set_linux_style(true);
    ui.window().set_size(slint::LogicalSize::new(1180., 760.));
    let actions = Rc::new(RefCell::new(Vec::<String>::new()));
    let log = actions.clone();
    ui.global::<WindowChrome>().on_action(move |a| log.borrow_mut().push(a.to_string()));
    ui.show().unwrap();
    slint::platform::update_timers_and_animations();

    // Right edge: the compositor now owns the pointer and the real release never arrives.
    press(&ui, 1170., 380.);
    assert_eq!(*actions.borrow(), ["resize-e"]);
    // What the app does right after starting the resize:
    ui.window().dispatch_event(WindowEvent::PointerReleased { position: LogicalPosition::new(1170., 380.), button: PointerEventButton::Left });
    ui.window().dispatch_event(WindowEvent::PointerExited);

    // A later click in the middle of the window must not start another resize.
    press(&ui, 600., 400.);
    ui.window().dispatch_event(WindowEvent::PointerReleased { position: LogicalPosition::new(600., 400.), button: PointerEventButton::Left });
    assert_eq!(*actions.borrow(), ["resize-e"], "a normal click restarted the resize");
}
