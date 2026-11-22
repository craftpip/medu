use slint::{ComponentHandle, LogicalPosition, platform::{PointerEventButton, WindowEvent}};
use std::{cell::Cell, rc::Rc};

slint::slint! {
    #[edition = "1.19"]
    import { EchoSetup } from "../ui/echo.slint";
    export { Echo } from "../ui/echo.slint";
    export component Probe inherits Window {
        width: 480px;
        height: 600px;
        EchoSetup { width: 480px; }
    }
}

fn click_column(ui: &Probe) {
    for y in (5..595).step_by(5) {
        let position = LogicalPosition::new(240., y as f32);
        ui.window().dispatch_event(WindowEvent::PointerMoved { position });
        ui.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
        ui.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
    }
}

#[test]
fn setup_controls_allow_retry_but_prevent_duplicate_capture_requests() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = Probe::new().unwrap();
    let starts = Rc::new(Cell::new(0));
    let cancels = Rc::new(Cell::new(0));
    let count = starts.clone();
    ui.global::<Echo>().on_setup_continue(move || count.set(count.get() + 1));
    let count = cancels.clone();
    ui.global::<Echo>().on_setup_cancel(move || count.set(count.get() + 1));
    ui.global::<Echo>().set_setup_message("Allow system audio capture in macOS, then return here.".into());
    ui.global::<Echo>().set_setup_busy(true);
    ui.show().unwrap();
    slint::platform::update_timers_and_animations();
    click_column(&ui);
    assert_eq!(starts.get(), 0, "permission wait must not start duplicate captures");
    assert_eq!(cancels.get(), 0, "capture startup cannot be dismissed while pending");
    ui.global::<Echo>().set_setup_busy(false);
    ui.global::<Echo>().set_setup_retry(true);
    slint::platform::update_timers_and_animations();
    click_column(&ui);
    assert!(starts.get() > 0, "retry must be clickable after permission denial");
    assert!(cancels.get() > 0, "setup must be dismissible after permission denial");
}
