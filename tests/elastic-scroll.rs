use slint::ComponentHandle;
use std::time::Duration;

slint::slint! {
    #[edition = "1.19"]
    import { ElasticViewport, ScrollInput } from "../ui/common.slint";
    export { ScrollInput }
    export component ScrollTest inherits Window {
        width: 200px;
        height: 200px;
        in-out property <length> content-y;
        out property <length> offset: viewport.pull;
        viewport := ElasticViewport {
            content-y: root.content-y;
            content-height: 600px;
            Rectangle { background: blue; }
        }
    }
}

fn wheel(ui: &ScrollTest, delta: f32, released: bool) {
    let input = ui.global::<ScrollInput>();
    input.set_native(true);
    input.set_pointer_x(100.0);
    input.set_pointer_y(100.0);
    input.set_delta_y(delta);
    input.set_released(released);
    input.set_sequence(input.get_sequence() + 1);
    slint::platform::update_timers_and_animations();
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
}

#[test]
fn native_scroll_bounces_at_both_edges_and_settles_after_release() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = ScrollTest::new().unwrap();
    ui.show().unwrap();

    wheel(&ui, 60.0, false);
    assert!(ui.get_offset() > 0.0, "pulling above the top must move the content down");
    for _ in 0..4 {
        wheel(&ui, 200.0, false);
    }
    assert!(ui.get_offset() <= 28.0, "a strong pull must stay subtle");
    wheel(&ui, 0.0, true);
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(200));
    assert!(ui.get_offset().abs() < 0.1, "release must restore the content position");
    wheel(&ui, 80.0, true);
    assert!(ui.get_offset().abs() < 0.1, "momentum after finger-up must not pull the edge open again");

    ui.set_content_y(-200.0);
    wheel(&ui, -60.0, false);
    assert!(ui.get_offset().abs() < 0.1, "normal scrolling must not stretch the viewport");

    ui.set_content_y(-400.0);
    wheel(&ui, -60.0, false);
    assert!(ui.get_offset() < 0.0, "pulling past the bottom must move the content up");
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(150));
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(500));
    assert!(ui.get_offset().abs() < 0.1, "wheel input must settle even without an end phase");
}
