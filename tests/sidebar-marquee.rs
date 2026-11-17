use slint::ComponentHandle;
use std::time::Duration;

slint::slint! {
    #[edition = "1.19"]
    import { SidebarMarquee } from "../ui/sidebar-marquee.slint";
    export component MarqueeTest inherits Window {
        width: 120px;
        height: 30px;
        in-out property <string> text;
        in-out property <string> track;
        out property <length> offset: marquee.offset;
        marquee := SidebarMarquee { text: root.text; restart-key: root.track; }
    }
}

fn advance(millis: u64) {
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(millis));
    slint::platform::update_timers_and_animations();
}

#[test]
fn scrolling_pauses_then_moves_slowly_and_restarts_for_new_text() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MarqueeTest::new().unwrap();
    ui.set_text("A long song title that will definitely overflow the available space".into());
    ui.show().unwrap();
    advance(2000);
    assert_eq!(ui.get_offset(), 0.0, "the title must stay still while reading");
    advance(2000);
    let offset = ui.get_offset();
    assert!((18.0..22.0).contains(&offset), "after the pause, text should move about 20 pixels per second, got {offset}");
    ui.set_track("next-track".into());
    slint::platform::update_timers_and_animations();
    assert_eq!(ui.get_offset(), 0.0, "a new track must restart the pause even when text is unchanged");
    advance(4000);
    assert!(ui.get_offset() > 0.0);
    ui.set_text("A different long title that also overflows the available space".into());
    slint::platform::update_timers_and_animations();
    assert_eq!(ui.get_offset(), 0.0, "a new track must restart the reading pause");
    ui.set_text("Short".into());
    advance(4000);
    assert_eq!(ui.get_offset(), 0.0, "short titles must remain still");
}
