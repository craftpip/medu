//! Settings → Interface → Color Scheme: picking an entry in the dropdown must recolour the window.
//! (The app's Select used to close its menu before reporting the pick, which dropped the report:
//! every dropdown showed the new choice but nothing applied or saved it.)
use slint::{
    platform::{PointerEventButton, WindowEvent},
    ComponentHandle, LogicalPosition, LogicalSize,
};
use std::time::Duration;

slint::slint! {
    #[edition = "1.19"]
    export { AppWindow, Auth, Nav, Prefs, Theme } from "../ui/app.slint";
}

fn pump(ui: &AppWindow) {
    for _ in 0..8 {
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(60));
        slint::platform::update_timers_and_animations();
        ui.window().dispatch_event(WindowEvent::PointerMoved { position: LogicalPosition::new(1., 1.) });
    }
}

fn click(ui: &AppWindow, x: f32, y: f32) {
    let position = LogicalPosition::new(x, y);
    let w = ui.window();
    w.dispatch_event(WindowEvent::PointerMoved { position });
    w.dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
    w.dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
    pump(ui);
}

#[test]
fn picking_dark_in_settings_turns_the_window_dark() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1100., 760.));
    ui.global::<Auth>().set_signed_in(true);
    let changed = std::rc::Rc::new(std::cell::Cell::new(0));
    let c = changed.clone();
    ui.global::<Prefs>().on_changed(move || c.set(c.get() + 1));
    ui.global::<Prefs>().set_theme(1);
    ui.invoke_apply_theme();
    ui.show().unwrap();
    ui.global::<Nav>().set_page(12);
    pump(&ui);
    assert!(!ui.global::<Theme>().get_dark());

    // Measured with SLINT_EMIT_DEBUG_INFO=1 and ElementHandle at this window size:
    // the Interface tab, then the Color Scheme dropdown (bottom edge at y = 130).
    click(&ui, 281., 109.);
    click(&ui, 985., 114.);
    // Its menu: 4 px under the field, 5 px padding, rows of 30 px (Auto, Light, Dark).
    click(&ui, 985., 130. + 4. + 5. + 2. * 30. + 15.);
    assert_eq!(ui.global::<Prefs>().get_theme(), 2, "the dropdown did not select Dark");
    assert!(ui.global::<Theme>().get_dark(), "Dark was picked but the window stayed light");
    assert_eq!(changed.get(), 1, "the pick was not reported, so it would not be saved");
}
