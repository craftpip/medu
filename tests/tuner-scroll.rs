use slint::{platform::WindowEvent, ComponentHandle, LogicalPosition};
use std::time::Duration;

slint::slint! {
    #[edition = "1.19"]
    import { MiniDial } from "../ui/tuner.slint";
    export { ScrollInput } from "../ui/common.slint";
    export component Probe inherits Window {
        width: 300px;
        height: 32px;
        in-out property <float> needle: 90.4;
        in property <bool> hunting;
        out property <string> reading: dial.reading;
        dial := MiniDial {
            width: parent.width;
            needle: root.needle;
            hunting: root.hunting;
            moved(mhz) => {
                // The app quantizes manual tuning to 0.02 MHz.
                root.needle = Math.round(mhz * 50) / 50;
            }
        }
    }
}

fn scroll(ui: &Probe, dx: f32, dy: f32) {
    let position = LogicalPosition::new(150., 16.);
    ui.window().dispatch_event(WindowEvent::PointerMoved { position });
    ui.window().dispatch_event(WindowEvent::PointerScrolled { position, delta_x: dx, delta_y: dy });
    slint::platform::update_timers_and_animations();
}

#[test]
fn mac_trackpad_tuning_follows_fingers_without_momentum_or_animation_lag() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = Probe::new().unwrap();
    ui.global::<ScrollInput>().set_native(true);
    ui.show().unwrap();
    i_slint_backend_testing::mock_elapsed_time(Duration::from_secs(1));
    slint::platform::update_timers_and_animations();

    // Small trackpad deltas accumulate instead of being lost to quantization.
    for _ in 0..15 {
        scroll(&ui, 0., 2.);
    }
    assert!((ui.get_needle() - 90.5).abs() < 0.001);
    assert_eq!(ui.get_reading(), "90.5", "the visible needle must follow immediately");
    ui.set_hunting(true);
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
    slint::platform::update_timers_and_animations();
    assert_eq!(ui.get_reading(), "90.5", "loading animation must not fight the gesture");
    ui.set_hunting(false);

    // An accelerated event is bounded, and reversing has no leftover wheel distance.
    scroll(&ui, 0., 600.);
    assert!((ui.get_needle() - 90.7).abs() < 0.001);
    scroll(&ui, -30., 0.);
    assert!((ui.get_needle() - 90.6).abs() < 0.001);
    assert_eq!(ui.get_reading(), "90.6");

    // Native finger-up/momentum events must not tune farther.
    ui.global::<ScrollInput>().set_released(true);
    for _ in 0..10 {
        scroll(&ui, 0., 60.);
    }
    i_slint_backend_testing::mock_elapsed_time(Duration::from_secs(1));
    slint::platform::update_timers_and_animations();
    assert!((ui.get_needle() - 90.6).abs() < 0.001);
    assert_eq!(ui.get_reading(), "90.6");
}
