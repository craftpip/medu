use slint::{ComponentHandle, LogicalPosition, LogicalSize, platform::{PointerEventButton, WindowEvent}};

slint::slint! {
    #[edition = "1.19"]
    export { AppWindow, Auth, Ctx, Nav, Player, Prefs, WindowChrome } from "../ui/app.slint";
}

#[test]
fn account_remains_clickable_at_bottom_in_short_windows_with_activity() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    ui.global::<Auth>().set_signed_in(true);
    ui.global::<WindowChrome>().set_enabled(true);
    ui.global::<WindowChrome>().set_linux_style(true);
    ui.global::<Prefs>().set_user("Example user".into());
    ui.global::<Prefs>().set_server_host("music.example.com".into());
    ui.global::<Prefs>().set_sidebar_controls(true);
    ui.global::<Player>().set_has_track(true);
    ui.global::<Player>().set_title("Example track".into());
    ui.global::<Nav>().set_page(13); // Activity adds another group of items.
    ui.show().unwrap();

    for height in [420.0, 500.0, 650.0, 800.0] {
        ui.window().set_size(LogicalSize::new(800.0, height));
        slint::platform::update_timers_and_animations();
        ui.global::<Ctx>().set_kind(0);
        let position = LogicalPosition::new(70.0, height - 44.0);
        ui.window().dispatch_event(WindowEvent::PointerMoved { position });
        ui.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
        ui.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
        assert_eq!(ui.global::<Ctx>().get_kind(), 4, "account should be reachable at height {height}");
    }
}
