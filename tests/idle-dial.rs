// The mini player's frequency meter reads the clock only while its needle hunts for a station.
// Reading it asks for another frame, so a still needle must not: it kept the whole app drawing
// without a pause, on one CPU core.
use slint::{ComponentHandle, platform::update_timers_and_animations};
use std::time::Duration;

slint::slint! {
    #[edition = "1.19"]
    import { MiniDial } from "../ui/tuner.slint";
    export component DialTest inherits Window {
        width: 300px;
        height: 40px;
        in property <bool> hunting;
        out property <string> reading: dial.reading;
        dial := MiniDial { needle: 98; hunting: root.hunting; }
    }
}

fn animating(ui: &DialTest) -> bool {
    for _ in 0..80 {
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(16));
        update_timers_and_animations();
        let _ = ui.get_reading();
    }
    ui.window().has_active_animations()
}

#[test]
fn a_still_needle_asks_for_no_frames() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = DialTest::new().unwrap();
    ui.show().unwrap();
    assert!(!animating(&ui), "the needle is still");
    ui.set_hunting(true);
    assert!(animating(&ui), "the needle hunts");
    ui.set_hunting(false);
    assert!(!animating(&ui), "it came to rest");
}
