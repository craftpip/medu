use slint::{ComponentHandle, platform::{Key, WindowEvent}};
use std::{cell::Cell, rc::Rc};

slint::slint! {
    #[edition = "1.19"]
    export { AppWindow, MiniWindow, Auth, Nav, Player, WindowChrome } from "../ui/app.slint";
}

#[test]
fn activating_window_restores_next_track_shortcut() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    ui.global::<Auth>().set_signed_in(true);
    let next_count = Rc::new(Cell::new(0));
    let count = next_count.clone();
    ui.global::<Player>().on_next(move || count.set(count.get() + 1));
    ui.show().unwrap();
    slint::platform::update_timers_and_animations();
    // Switching away and back must leave the shortcuts with the keyboard.
    ui.window().dispatch_event(WindowEvent::WindowActiveChanged(false));
    ui.window().dispatch_event(WindowEvent::WindowActiveChanged(true));
    slint::platform::update_timers_and_animations();
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Shift.into() });
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: "N".into() });
    ui.window().dispatch_event(WindowEvent::KeyReleased { text: "N".into() });
    ui.window().dispatch_event(WindowEvent::KeyReleased { text: Key::Shift.into() });
    assert_eq!(next_count.get(), 1);

    let quits = Rc::new(Cell::new(0));
    let count = quits.clone();
    ui.global::<WindowChrome>().on_quit(move || count.set(count.get() + 1));
    // Focus the search input first; Ctrl+Q must still reach the app.
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Control.into() });
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: "f".into() });
    ui.window().dispatch_event(WindowEvent::KeyReleased { text: "f".into() });
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: "q".into() });
    ui.window().dispatch_event(WindowEvent::KeyReleased { text: "q".into() });
    ui.window().dispatch_event(WindowEvent::KeyReleased { text: Key::Control.into() });
    assert_eq!(quits.get(), 1, "Ctrl+Q should work while search has focus");

    ui.global::<WindowChrome>().set_macos(true);
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Meta.into() });
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: "q".into() });
    ui.window().dispatch_event(WindowEvent::KeyReleased { text: "q".into() });
    ui.window().dispatch_event(WindowEvent::KeyReleased { text: Key::Meta.into() });
    assert_eq!(quits.get(), 2, "Command+Q should reach the same quit action");

    ui.global::<WindowChrome>().set_macos(false);
    let backs = Rc::new(Cell::new(0));
    let count = backs.clone();
    ui.global::<Nav>().on_back(move || count.set(count.get() + 1));
    ui.global::<Nav>().set_page(8);
    ui.global::<Nav>().set_query("".into());
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Control.into() });
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: "f".into() });
    ui.window().dispatch_event(WindowEvent::KeyReleased { text: "f".into() });
    ui.window().dispatch_event(WindowEvent::KeyReleased { text: Key::Control.into() });
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Escape.into() });
    ui.window().dispatch_event(WindowEvent::KeyReleased { text: Key::Escape.into() });
    assert_eq!(backs.get(), 1, "Escape on an empty search should go back");
    ui.global::<Nav>().set_query("music".into());
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Control.into() });
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: "f".into() });
    ui.window().dispatch_event(WindowEvent::KeyReleased { text: "f".into() });
    ui.window().dispatch_event(WindowEvent::KeyReleased { text: Key::Control.into() });
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Escape.into() });
    ui.window().dispatch_event(WindowEvent::KeyReleased { text: Key::Escape.into() });
    assert_eq!(backs.get(), 1, "Escape with a query should leave results open");

    let mini = MiniWindow::new().unwrap();
    let count = quits.clone();
    mini.global::<WindowChrome>().on_quit(move || count.set(count.get() + 1));
    mini.show().unwrap();
    slint::platform::update_timers_and_animations();
    mini.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Control.into() });
    mini.window().dispatch_event(WindowEvent::KeyPressed { text: "q".into() });
    mini.window().dispatch_event(WindowEvent::KeyReleased { text: "q".into() });
    mini.window().dispatch_event(WindowEvent::KeyReleased { text: Key::Control.into() });
    assert_eq!(quits.get(), 3, "Ctrl+Q should also quit from the player window");
}

#[test]
fn clicking_empty_space_keeps_playback_shortcuts() {
    use slint::platform::PointerEventButton;
    use slint::LogicalPosition;
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    ui.global::<Auth>().set_signed_in(true);
    ui.window().set_size(slint::LogicalSize::new(1180., 760.));
    let next_count = Rc::new(Cell::new(0));
    let count = next_count.clone();
    ui.global::<Player>().on_next(move || count.set(count.get() + 1));
    ui.show().unwrap();
    slint::platform::update_timers_and_animations();
    for (i, (x, y)) in [(700., 400.), (100., 700.), (500., 26.), (1100., 700.)].into_iter().enumerate() {
        let position = LogicalPosition::new(x, y);
        ui.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
        ui.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
        slint::platform::update_timers_and_animations();
        ui.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Shift.into() });
        ui.window().dispatch_event(WindowEvent::KeyPressed { text: "N".into() });
        ui.window().dispatch_event(WindowEvent::KeyReleased { text: "N".into() });
        ui.window().dispatch_event(WindowEvent::KeyReleased { text: Key::Shift.into() });
        assert_eq!(next_count.get(), i + 1, "Shift+N stopped working after clicking at ({x}, {y})");
    }
}
