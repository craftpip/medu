// A row of Next Up is dragged to another place: the list asks for the move on release
// (`Lib.queue-move(from row, to row)`). A press that hardly moves is not a drag, and what
// already played cannot be rearranged.
use slint::{ComponentHandle, LogicalPosition, ModelRc, VecModel, platform::{PointerEventButton, WindowEvent}};
use std::{cell::RefCell, rc::Rc};

slint::slint! {
    #[edition = "1.19"]
    import { QueueList } from "../ui/app.slint";
    import { Lib, Player, TrackRow } from "../ui/common.slint";
    export { Lib, Player, TrackRow }
    export component Probe inherits Window {
        width: 400px;
        height: 500px;
        QueueList { }
    }
}

const ROW: f32 = 56.0;

fn drag(ui: &Probe, from_y: f32, to_y: f32) {
    let at = |y: f32| LogicalPosition::new(150.0, y);
    ui.window().dispatch_event(WindowEvent::PointerMoved { position: at(from_y) });
    ui.window().dispatch_event(WindowEvent::PointerPressed { position: at(from_y), button: PointerEventButton::Left });
    for i in 1..=10 {
        ui.window().dispatch_event(WindowEvent::PointerMoved { position: at(from_y + (to_y - from_y) * i as f32 / 10.0) });
    }
    ui.window().dispatch_event(WindowEvent::PointerReleased { position: at(to_y), button: PointerEventButton::Left });
}

#[test]
fn a_queue_row_is_dragged_to_another_place() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = Probe::new().unwrap();
    let rows: Vec<TrackRow> = (0..6).map(|i| TrackRow { id: format!("t{i}").into(), title: format!("Song {i}").into(), ..Default::default() }).collect();
    ui.global::<Lib>().set_queue(ModelRc::new(VecModel::from(rows)));
    let moves = Rc::new(RefCell::new(Vec::new()));
    let seen = moves.clone();
    ui.global::<Lib>().on_queue_move(move |from, to| seen.borrow_mut().push((from, to)));
    ui.show().unwrap();
    let middle = |row: f32| row * ROW + ROW / 2.0;

    // The first row, down two places.
    drag(&ui, middle(0.0), middle(2.0) + 5.0);
    // The fourth row, up to the top (and past it).
    drag(&ui, middle(3.0), -30.0);
    // A press that moves 3 px, and a drag back to its own place: nothing to do.
    drag(&ui, middle(1.0), middle(1.0) + 3.0);
    drag(&ui, middle(1.0), middle(1.0) + 20.0);
    assert_eq!(*moves.borrow(), vec![(0, 2), (3, 0)]);

    // History is what was played, in that order.
    ui.global::<Player>().set_show_history(true);
    ui.global::<Lib>().set_queue_history(ui.global::<Lib>().get_queue());
    drag(&ui, middle(0.0), middle(2.0));
    assert_eq!(moves.borrow().len(), 2);
}

#[test]
fn a_row_held_at_the_edge_scrolls_the_list() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = Probe::new().unwrap();
    let rows: Vec<TrackRow> = (0..60).map(|i| TrackRow { id: format!("t{i}").into(), ..Default::default() }).collect();
    ui.global::<Lib>().set_queue(ModelRc::new(VecModel::from(rows)));
    let moves = Rc::new(RefCell::new(Vec::new()));
    let seen = moves.clone();
    ui.global::<Lib>().on_queue_move(move |from, to| seen.borrow_mut().push((from, to)));
    ui.show().unwrap();
    let hold = |millis: u64| {
        for _ in 0..millis / 16 {
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(16));
            slint::platform::update_timers_and_animations();
            // Lays the list out again, as drawing it does: rows out of sight go away.
            let _ = ui.window().take_snapshot();
        }
    };
    let at = |y: f32| LogicalPosition::new(150.0, y);
    let carry = |from: f32, to: f32, millis: u64| {
        ui.window().dispatch_event(WindowEvent::PointerMoved { position: at(from) });
        ui.window().dispatch_event(WindowEvent::PointerPressed { position: at(from), button: PointerEventButton::Left });
        for i in 1..=10 {
            ui.window().dispatch_event(WindowEvent::PointerMoved { position: at(from + (to - from) * i as f32 / 10.0) });
        }
        hold(millis);
        ui.window().dispatch_event(WindowEvent::PointerReleased { position: at(to), button: PointerEventButton::Left });
    };
    // The first song, held at the bottom until the end of the list has come: dropped last.
    carry(28.0, 495.0, 6000);
    assert_eq!(*moves.borrow(), vec![(0, 59)]);
    // From there (the list is at its end), held at the top until the start has come.
    carry(470.0, 5.0, 6000);
    assert_eq!(moves.borrow()[1], (59, 0));
}
