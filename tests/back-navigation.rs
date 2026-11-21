//! Going back must show the previous page exactly as it was left: same scroll, same sideways
//! rows, same tab, even when its list only fills in after the page is on screen.
//!
//! The history bookkeeping here mirrors `App::leave` / `App::enter` in src/app.rs: on leaving,
//! the page's Nav.scroll-y / scroll-y2 / shelf-x / fav-tab go into its history entry; on
//! entering, they are put back and Nav.restore is bumped before Nav.page changes.

use slint::{
    platform::{PointerEventButton, WindowEvent},
    ComponentHandle, LogicalPosition, LogicalSize, Model, ModelRc, SharedString, VecModel,
};
use std::{cell::RefCell, rc::Rc, time::Duration};

slint::slint! {
    #[edition = "1.19"]
    export { AppWindow, Auth, Nav, Lib, Card, TrackRow } from "../ui/app.slint";
}

#[derive(Clone, Default)]
struct Visit {
    page: i32,
    scroll: f32,
    scroll2: f32,
    row: i32,
    within: f32,
    shelves: Vec<f32>,
    tab: i32,
}

struct History {
    visits: Vec<Visit>,
    pos: usize,
}

fn pump(ui: &AppWindow) {
    for _ in 0..6 {
        // As in the app's event loop: change handlers run first, then a frame lays out the
        // lists (hit-testing under the pointer does that here).
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
        slint::platform::update_timers_and_animations();
        ui.window().dispatch_event(WindowEvent::PointerMoved { position: LogicalPosition::new(450.0, 450.0) });
    }
}

fn enter(ui: &AppWindow, v: &Visit) {
    let nav = ui.global::<Nav>();
    nav.set_scroll_y(v.scroll);
    nav.set_scroll_y2(v.scroll2);
    nav.set_scroll_row(v.row);
    nav.set_scroll_within(v.within);
    let mut shelves = v.shelves.clone();
    shelves.resize(16, 0.0);
    nav.set_shelf_x(ModelRc::from(Rc::new(VecModel::from(shelves))));
    nav.set_fav_tab(v.tab);
    nav.set_restore(nav.get_restore() + 1);
    nav.set_page(v.page);
}

fn leave(ui: &AppWindow, h: &mut History) {
    let nav = ui.global::<Nav>();
    let v = &mut h.visits[h.pos];
    v.scroll = nav.get_scroll_y();
    v.scroll2 = nav.get_scroll_y2();
    v.row = nav.get_scroll_row();
    v.within = nav.get_scroll_within();
    v.shelves = nav.get_shelf_x().iter().collect();
    v.tab = nav.get_fav_tab();
}

fn go(ui: &AppWindow, h: &mut History, page: i32) {
    leave(ui, h);
    h.visits.truncate(h.pos + 1);
    h.visits.push(Visit { page, ..Default::default() });
    h.pos += 1;
    enter(ui, &h.visits[h.pos]);
    pump(ui);
}

fn back(ui: &AppWindow, h: &mut History) {
    leave(ui, h);
    h.pos -= 1;
    enter(ui, &h.visits[h.pos]);
}

fn cards(prefix: &str, n: usize) -> ModelRc<Card> {
    let v: Vec<Card> = (0..n)
        .map(|i| Card { id: format!("{prefix}-{i}").into(), kind: 0, title: format!("{prefix} {i}").into(), ..Default::default() })
        .collect();
    ModelRc::from(Rc::new(VecModel::from(v)))
}

fn rows(prefix: &str, n: usize) -> ModelRc<TrackRow> {
    let v: Vec<TrackRow> = (0..n)
        .map(|i| TrackRow { id: format!("{prefix}-{i}").into(), title: format!("{prefix} {i}").into(), ..Default::default() })
        .collect();
    ModelRc::from(Rc::new(VecModel::from(v)))
}

fn wheel(ui: &AppWindow, x: f32, y: f32, dx: f32, dy: f32) {
    let position = LogicalPosition::new(x, y);
    ui.window().dispatch_event(WindowEvent::PointerMoved { position });
    ui.window().dispatch_event(WindowEvent::PointerScrolled { position, delta_x: dx, delta_y: dy });
    pump(&ui);
}

fn click(ui: &AppWindow, x: f32, y: f32) {
    let position = LogicalPosition::new(x, y);
    ui.window().dispatch_event(WindowEvent::PointerMoved { position });
    ui.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
    ui.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
    // Past the double-click interval, so the next click is a fresh one.
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(800));
    slint::platform::update_timers_and_animations();
}

fn double_click(ui: &AppWindow, x: f32, y: f32) {
    let position = LogicalPosition::new(x, y);
    ui.window().dispatch_event(WindowEvent::PointerMoved { position });
    for _ in 0..2 {
        ui.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
        ui.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
    }
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(800));
    slint::platform::update_timers_and_animations();
}

#[test]
fn back_restores_every_level_of_a_deep_trail() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    ui.global::<Auth>().set_signed_in(true);
    ui.window().set_size(LogicalSize::new(1000.0, 700.0));
    let opened: Rc<RefCell<Vec<String>>> = Default::default();
    let o = opened.clone();
    ui.global::<Nav>().on_open(move |c| o.borrow_mut().push(c.id.to_string()));
    let played: Rc<RefCell<Vec<(i32, i32)>>> = Default::default();
    let p = played.clone();
    ui.global::<Lib>().on_play_list(move |list, i| p.borrow_mut().push((list, i)));
    let lib = ui.global::<Lib>();
    lib.set_albums(cards("album", 400));
    let mut h = History { visits: vec![Visit { page: 1, ..Default::default() }], pos: 0 };
    enter(&ui, &h.visits[0]);
    ui.show().unwrap();
    pump(&ui);

    // Albums grid, scrolled well down; note which card sits at a fixed point.
    let (gx, gy) = (450.0, 400.0);
    for _ in 0..6 {
        wheel(&ui, gx, gy, 0.0, -600.0);
    }
    let grid_scroll = ui.global::<Nav>().get_scroll_y();
    assert!(grid_scroll < -1000.0, "the grid should have scrolled (at {grid_scroll})");
    click(&ui, gx, gy);
    let grid_card = opened.borrow().last().cloned().expect("a card was under the pointer");
    assert_ne!(grid_card, "album-0");

    // An album: its tracks arrive after the page is on screen.
    go(&ui, &mut h, 9);
    lib.set_detail_tracks(rows("a1", 90));
    pump(&ui);
    assert_eq!(ui.global::<Nav>().get_scroll_y(), 0.0, "a newly opened page starts at the top");
    let (tx, ty) = (450.0, 450.0);
    for _ in 0..4 {
        wheel(&ui, tx, ty, 0.0, -500.0);
    }
    double_click(&ui, tx, ty);
    let album_row = *played.borrow().last().expect("a track was under the pointer");
    assert!(album_row.1 > 10, "the album should have scrolled (row {album_row:?})");

    // Its artist: songs scrolled down, the album row scrolled sideways.
    go(&ui, &mut h, 10);
    lib.set_artist_albums(cards("artist-album", 30));
    lib.set_artist_tracks(rows("ar", 150));
    pump(&ui);
    // The albums row sits under the header; scroll it sideways and note a card in it.
    let (sx, sy) = (300.0, 330.0);
    wheel(&ui, sx, sy, -900.0, 0.0);
    click(&ui, sx, sy);
    let shelf_card = opened.borrow().last().cloned().expect("an album card in the artist row");
    assert_ne!(shelf_card, "artist-album-1", "the albums row should have scrolled sideways");
    for _ in 0..5 {
        wheel(&ui, tx, ty, 0.0, -600.0);
    }
    double_click(&ui, tx, ty);
    let artist_row = *played.borrow().last().unwrap();
    assert!(artist_row.1 > 10, "the artist page should have scrolled (row {artist_row:?})");

    // Another album, also scrolled.
    go(&ui, &mut h, 9);
    lib.set_detail_tracks(rows("a2", 40));
    pump(&ui);
    wheel(&ui, tx, ty, 0.0, -300.0);

    // Back to the artist: same songs, same sideways albums.
    back(&ui, &mut h);
    pump(&ui);
    double_click(&ui, tx, ty);
    assert_eq!(*played.borrow().last().unwrap(), artist_row, "the artist page's scroll is restored");
    // Scroll the songs back to the top to reach the albums row (that is a new position to keep).
    wheel(&ui, tx, ty, 0.0, 5000.0);
    click(&ui, sx, sy);
    assert_eq!(opened.borrow().last().unwrap(), &shelf_card, "the artist's albums row keeps its sideways scroll");
    // Leave it scrolled where it was for the next check of this level.
    for _ in 0..5 {
        wheel(&ui, tx, ty, 0.0, -600.0);
    }

    // Back to the first album, whose tracks are reloaded: cleared, then they arrive late.
    lib.set_detail_tracks(rows("a1", 0));
    back(&ui, &mut h);
    pump(&ui);
    lib.set_detail_tracks(rows("a1", 90));
    pump(&ui);
    double_click(&ui, tx, ty);
    assert_eq!(*played.borrow().last().unwrap(), album_row, "the first album's scroll is restored after its tracks load");

    // Back to the Albums grid.
    back(&ui, &mut h);
    pump(&ui);
    click(&ui, gx, gy);
    assert_eq!(opened.borrow().last().unwrap(), &grid_card, "the albums grid's scroll is restored");
    assert!((ui.global::<Nav>().get_scroll_y() - grid_scroll).abs() < 1.0);

    // Forward and back again keeps it too.
    leave(&ui, &mut h);
    h.pos += 1;
    enter(&ui, &h.visits[h.pos]);
    pump(&ui);
    double_click(&ui, tx, ty);
    assert_eq!(*played.borrow().last().unwrap(), album_row, "forward restores the album too");
    back(&ui, &mut h);
    pump(&ui);
    click(&ui, gx, gy);
    assert_eq!(opened.borrow().last().unwrap(), &grid_card);
}

#[test]
fn favorites_tab_and_scroll_come_back() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    ui.global::<Auth>().set_signed_in(true);
    ui.window().set_size(LogicalSize::new(1000.0, 700.0));
    let opened: Rc<RefCell<Vec<SharedString>>> = Default::default();
    let o = opened.clone();
    ui.global::<Nav>().on_open(move |c| o.borrow_mut().push(c.id));
    let lib = ui.global::<Lib>();
    lib.set_fav_tracks(rows("fav", 20));
    lib.set_fav_albums(cards("fav-album", 300));
    let mut h = History { visits: vec![Visit { page: 5, ..Default::default() }], pos: 0 };
    enter(&ui, &h.visits[0]);
    ui.show().unwrap();
    pump(&ui);

    // Switch to the Albums tab (the pills sit at the top of the page) and scroll it.
    let nav = ui.global::<Nav>();
    nav.set_fav_tab(1);
    pump(&ui);
    let (gx, gy) = (450.0, 450.0);
    for _ in 0..5 {
        wheel(&ui, gx, gy, 0.0, -600.0);
    }
    click(&ui, gx, gy);
    let card = opened.borrow().last().cloned().unwrap();
    assert_ne!(card.as_str(), "fav-album-0");

    go(&ui, &mut h, 9);
    assert_eq!(nav.get_fav_tab(), 0, "a new page does not inherit the tab");
    back(&ui, &mut h);
    pump(&ui);
    assert_eq!(nav.get_fav_tab(), 1, "the Albums tab is still selected");
    click(&ui, gx, gy);
    assert_eq!(opened.borrow().last().unwrap(), &card, "and still scrolled to the same albums");
}

#[test]
fn a_page_on_its_way_out_does_not_take_the_restored_position() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    ui.global::<Auth>().set_signed_in(true);
    ui.window().set_size(LogicalSize::new(1000.0, 700.0));
    let opened: Rc<RefCell<Vec<String>>> = Default::default();
    let o = opened.clone();
    ui.global::<Nav>().on_open(move |c| o.borrow_mut().push(c.id.to_string()));
    let lib = ui.global::<Lib>();
    lib.set_playlists(cards("playlist", 200));
    let mut h = History { visits: vec![Visit { page: 4, ..Default::default() }], pos: 0 };
    enter(&ui, &h.visits[0]);
    ui.show().unwrap();
    pump(&ui);
    let (gx, gy) = (450.0, 450.0);
    for _ in 0..3 {
        wheel(&ui, gx, gy, 0.0, -500.0);
    }
    click(&ui, gx, gy);
    let card = opened.borrow().last().cloned().unwrap();

    // A playlist, scrolled far down; its list is still there when going back.
    go(&ui, &mut h, 11);
    lib.set_detail_tracks(rows("p", 300));
    pump(&ui);
    for _ in 0..8 {
        wheel(&ui, gx, gy, 0.0, -600.0);
    }
    back(&ui, &mut h);
    pump(&ui);
    click(&ui, gx, gy);
    assert_eq!(opened.borrow().last().unwrap(), &card, "the Playlists grid is where it was");
}
