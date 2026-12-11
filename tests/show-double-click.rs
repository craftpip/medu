// In the show (the cover, or Orbits), a double click maximises the window, and another puts
// it back; a single press still moves the window, and slow presses are two moves, not a double click.
use slint::{ComponentHandle, LogicalPosition, platform::{PointerEventButton, WindowEvent}};
use std::{cell::RefCell, rc::Rc, time::Duration};

slint::slint! {
    #[edition = "1.19"]
    export { MiniWindow, Show, WindowChrome } from "../ui/app.slint";
}

fn click(ui: &MiniWindow, x: f32, y: f32) {
    let position = LogicalPosition::new(x, y);
    ui.window().dispatch_event(WindowEvent::PointerMoved { position });
    ui.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
    ui.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
}

#[test]
fn a_double_click_on_the_show_maximises_and_a_single_press_moves() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MiniWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(620., 740.));
    let actions = Rc::new(RefCell::new(Vec::<String>::new()));
    let a = actions.clone();
    ui.global::<WindowChrome>().on_action(move |s| a.borrow_mut().push(s.to_string()));
    ui.global::<Show>().set_active(true);
    ui.show().unwrap();
    slint::platform::update_timers_and_animations();

    for style in [0, 1] {
        ui.global::<Show>().set_style(style);
        actions.borrow_mut().clear();
        i_slint_backend_testing::mock_elapsed_time(Duration::from_secs(2));

        // One press: a move.
        click(&ui, 300., 400.);
        assert_eq!(*actions.borrow(), ["drag-release"], "style {style}");

        // A second press soon after, in the same place: maximise, and no move.
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(200));
        click(&ui, 302., 401.);
        assert_eq!(*actions.borrow(), ["drag-release", "maximize"], "style {style}");

        // A third press right away is not another double click: it starts again.
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(100));
        click(&ui, 302., 401.);
        assert_eq!(actions.borrow().last().unwrap(), "drag-release");

        // Presses too far apart in time, or in place, are each a move.
        actions.borrow_mut().clear();
        i_slint_backend_testing::mock_elapsed_time(Duration::from_secs(1));
        click(&ui, 300., 400.);
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(600));
        click(&ui, 300., 400.);
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(100));
        click(&ui, 380., 470.);
        assert_eq!(*actions.borrow(), ["drag-release", "drag-release", "drag-release"], "style {style}");
    }
}
