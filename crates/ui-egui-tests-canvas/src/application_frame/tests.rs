use egui::{Event, PointerButton, RawInput, ViewportCommand, ViewportId, pos2, vec2};
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use super::*;
use crate::menus::enabled;

include!("../../../ui-egui/src/tests/support/application_frame/tests.rs");

#[test]
fn the_documents_get_windows_of_their_own_and_go_back_under_their_tabs() {
    let mut window = Window::new(3);
    window.settle();
    window.run("window.arrange.floatInWindow", json!({ "index": 1 })).unwrap();
    assert_eq!(window.floating(), 1);

    window.run(FRAME, json!({ "on": false })).unwrap();
    window.settle();
    assert_eq!(window.app.frame_phase(), Phase::Off);
    assert_eq!(window.floating(), 3, "every document has a window");
    for id in ["window.arrange.tile", "window.arrange.consolidateAllWindows"] {
        assert!(!enabled(&window.app, id), "{id} puts documents under tabs");
        assert!(window.run(id, json!({})).is_err(), "{id}");
    }
    window.run("file.new", json!({ "width": 200, "height": 200 })).unwrap();
    window.settle();
    assert_eq!(window.floating(), 4, "so does one opened later");

    window.run(FRAME, json!({ "on": true })).unwrap();
    window.settle();
    assert_eq!(window.app.frame_phase(), Phase::Framed);
    assert_eq!(window.floating(), 1, "only the one the user floated keeps its window");
    assert!(enabled(&window.app, "window.arrange.tile"));
}

/// Tile ends with the last document while the frame is off too, and no pane is known then.
#[test]
fn tile_does_not_outlast_the_documents_while_the_frame_is_off() {
    let mut window = Window::new(2);
    window.run("window.arrange.tile", json!({})).unwrap();
    window.settle();
    assert_eq!(window.app.pane_rects().len(), 2);
    window.run(FRAME, json!({ "on": false })).unwrap();
    window.settle();
    assert!(window.app.pane_rects().is_empty(), "no document is under the bars");
    for _ in 0..2 {
        window.run("file.close", json!({})).unwrap();
        window.settle();
    }
    assert!(!window.app.ui.tiled);
}

/// A document window let go of under the bars comes out from under them, at the size it has.
#[test]
fn a_document_window_keeps_its_title_bar_between_the_bars() {
    let middle = Rect::from_min_max(pos2(50.0, 40.0), pos2(1000.0, 700.0));
    let size = vec2(500.0, 400.0);
    let settled = |at: Pos2, size: Vec2| DocumentPlace::default().follow(Rect::from_min_size(at, size), false, middle, 1.0);
    let clear = Rect::from_min_size(pos2(200.0, 100.0), size);
    assert_eq!(settled(clear.min, size), clear, "a window that is clear stays");

    let dragged = settled(pos2(200.0, 5.0), size);
    assert_eq!((dragged.min, dragged.size()), (pos2(200.0, middle.top()), size), "it stops below the application bar");
    for at in [pos2(-470.0, 100.0), pos2(990.0, 100.0), pos2(200.0, 695.0)] {
        let kept = settled(at, size);
        let title = Rect::from_min_size(kept.min, vec2(kept.width(), 20.0)).intersect(middle);
        assert!(title.width() > 50.0 && title.height() >= 20.0, "let go at {at:?}: {kept:?}");
        assert_eq!(kept.size(), size);
    }
    let large = settled(pos2(0.0, 0.0), vec2(1600.0, 1200.0));
    assert_eq!((large.top(), large.size()), (middle.top(), vec2(1600.0, 1200.0)), "a window larger than the room keeps its size");
    // The bottom of the second less its height is, rounded, above its top.
    for (top, bottom) in [(40.0, 60.0), (1.1, 3.5)] {
        let narrow = Rect::from_min_max(pos2(300.0, top), pos2(360.0, bottom));
        let kept = DocumentPlace::default().follow(clear, false, narrow, 1.0);
        assert!(kept.top() == narrow.top() && kept.intersects(narrow), "a small screen leaves little room: {kept:?}");
    }
}

/// Zoom fills the room between the bars and follows it, and a second Zoom gives the window its place back.
#[test]
fn a_zoomed_document_window_fills_the_room_between_the_bars() {
    let middle = Rect::from_min_max(pos2(50.0, 40.0), pos2(1000.0, 700.0));
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0));
    let own = Rect::from_min_size(pos2(200.0, 100.0), vec2(500.0, 400.0));
    let mut place = DocumentPlace::default();
    assert_eq!(place.follow(own, false, middle, 1.0), own);
    assert_eq!(place.follow(screen, true, middle, 1.0), middle);
    assert_eq!(place.follow(middle, false, middle, 1.0), middle, "it stays there");
    let wider = Rect::from_min_max(middle.min, pos2(1300.0, 700.0));
    assert_eq!(place.follow(middle, false, wider, 1.0), wider, "a panel closed beside it");
    assert_eq!(place.follow(screen, true, wider, 1.0), own, "Zoom again");

    assert_eq!(place.follow(screen, true, middle, 1.0), middle);
    let moved = own.translate(vec2(30.0, 60.0));
    assert_eq!(place.follow(moved, false, middle, 1.0), moved, "the user moves it away");
    assert_eq!(place.follow(screen, true, middle, 1.0), middle, "and zooms it from there");
    assert_eq!(place.follow(screen, true, middle, 1.0), moved);
}

/// UI Scaling makes the bars larger. A zoomed document window still fills the room, also when the change moved it.
#[test]
fn a_zoomed_document_window_stays_zoomed_when_ui_scaling_changes() {
    let middle = Rect::from_min_max(pos2(50.0, 40.0), pos2(1000.0, 700.0));
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0));
    let own = Rect::from_min_size(pos2(200.0, 100.0), vec2(500.0, 400.0));
    let mut place = DocumentPlace::default();
    place.follow(own, false, middle, 1.0);
    place.follow(screen, true, middle, 1.0);
    let smaller = Rect::from_min_max(pos2(75.0, 60.0), pos2(900.0, 650.0));
    let shifted = middle.translate(vec2(25.0, 20.0));
    assert_eq!(place.follow(shifted, false, smaller, 1.5), smaller);
    assert_eq!(place.follow(screen, true, smaller, 1.5), own);
}

/// A window that the OS had zoomed before the frame went off has no known place to go back to.
#[test]
fn a_second_zoom_makes_a_window_smaller_that_was_zoomed_from_the_start() {
    let middle = Rect::from_min_max(pos2(50.0, 40.0), pos2(1000.0, 700.0));
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0));
    let mut place = DocumentPlace::default();
    assert_eq!(place.follow(screen, true, middle, 1.0), middle);
    let back = place.follow(screen, true, middle, 1.0);
    assert!(middle.contains_rect(back) && back.width() < middle.width() && back.height() < middle.height(), "{back:?}");
}

/// The bars stay in front of the documents while an icon column's panel shows in its flyout.
#[test]
fn an_open_flyout_does_not_send_the_bars_behind_the_documents() {
    let mut window = Window::new(1);
    window.run("window.workspace", json!({ "name": "Essentials Classic" })).unwrap();
    window.run(FRAME, json!({ "on": false })).unwrap();
    window.settle();
    assert!(window.app.ui.open_panel.is_some() && window.app.any_dialog_open(), "the workspace opens a flyout");
    assert!(!window.app.frame_gives_way());
}

/// A click in another document's window makes it the current one while a flyout is open.
#[test]
fn a_click_switches_documents_with_a_flyout_open() {
    let mut window = Window::new(2);
    window.run("window.workspace", json!({ "name": "Essentials Classic" })).unwrap();
    window.run(FRAME, json!({ "on": false })).unwrap();
    window.settle();
    // Apart, so that each shows where it is clicked.
    for (document, left) in [(0, 150.0), (1, 600.0)] {
        window.app.ui.floating[document].place = Rect::from_min_size(pos2(left, 150.0), vec2(400.0, 400.0));
    }
    window.settle();
    assert!(window.app.any_dialog_open(), "the workspace opens a flyout");
    assert_eq!(window.app.session.active_index(), Some(1));
    window.click(pos2(350.0, 400.0));
    assert_eq!(window.app.session.active_index(), Some(0));
}

/// The menu beside a document window's tab offers nothing that the Application Frame rules out.
#[test]
fn the_menu_of_a_documents_window_does_not_offer_to_consolidate() {
    let mut window = Window::new(1);
    window.run(FRAME, json!({ "on": false })).unwrap();
    let out = window.settle();
    // A group around the whole main window has the strip's name too.
    let strips = named(&out, "Window").into_iter().filter(|rect| rect.width() > 100.0);
    let strip = strips.min_by(|a, b| a.height().total_cmp(&b.height())).expect("the tab strip of the window");
    let at = pos2(strip.right() - 6.0, strip.center().y);
    let secondary = |pressed| Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed, modifiers: Default::default() };
    window.frame(vec![Event::PointerMoved(at), secondary(true)]);
    window.frame(vec![secondary(false)]);
    let out = window.frame(vec![]);
    let nodes = &out.platform_output.accesskit_update.as_ref().expect("access nodes").nodes;
    let disabled = |name: &str| nodes.iter().find(|(_, node)| node.label() == Some(name)).map(|(_, node)| node.is_disabled());
    assert_eq!(disabled("Consolidate All into Main Window"), Some(true));
    assert_eq!(disabled("Close All"), Some(false));
}

/// A Control bar that floats for the first time is at the same place of the window with the app bar and without it.
#[test]
fn the_control_bar_first_floats_at_one_place_with_and_without_the_app_bar() {
    let mut window = Window::new(1);
    window.app.ui.control_bar = true;
    window.run(FRAME, json!({ "on": false })).unwrap();
    window.run("window.control.dock", json!({ "edge": "float" })).unwrap();
    let mut grip = |app_bar: bool| {
        window.run("window.applicationBar", json!({ "on": app_bar })).unwrap();
        center_of(&window.settle(), "Move bar")
    };
    assert_eq!(grip(true), grip(false));
}

/// The isolation bar is over the document in its own window, as it is under the tabs.
#[test]
fn a_document_in_its_own_window_shows_the_isolation_bar() {
    let mut window = Window::new(1);
    let id = window.run("shape.rectangle", json!({ "x": 10, "y": 10, "width": 30, "height": 20 })).unwrap()["id"].clone();
    window.run("object.isolate", json!({ "id": id })).unwrap();
    window.run(FRAME, json!({ "on": false })).unwrap();
    let out = window.settle();
    let canvas = window.app.canvas_view().expect("the document shows").rect;
    let bars = named(&out, "Isolation path");
    assert_eq!(bars.len(), 1);
    assert!(canvas.contains_rect(bars[0]), "{bars:?} is over the canvas {canvas:?}");
    window.click(center_of(&out, "Exit Isolation Mode"));
    assert_eq!(window.app.session.active().unwrap().isolation, None);
}

/// A full-screen mode shows the document in the main window, and the frame goes again after it.
#[test]
fn a_full_screen_mode_brings_the_window_back_until_it_ends() {
    let mut window = Window::new(1);
    window.run(FRAME, json!({ "on": false })).unwrap();
    window.settle();
    window.app.ui.screen_mode = 2;
    window.settle();
    assert_eq!((window.app.frame_phase(), window.floating()), (Phase::Framed, 0));
    window.app.ui.screen_mode = 0;
    window.settle();
    assert_eq!((window.app.frame_phase(), window.floating()), (Phase::Off, 1));
}

/// Each document is back in the window it had, at the zoom it had there, after a full-screen mode.
#[test]
fn a_full_screen_mode_leaves_the_documents_windows_as_they_were() {
    let mut window = Window::new(2);
    window.run(FRAME, json!({ "on": false })).unwrap();
    window.settle();
    let moved = Rect::from_min_size(pos2(300.0, 200.0), vec2(500.0, 400.0));
    window.app.ui.floating[1].place = moved;
    let current = window.app.view_mut().expect("a document is open");
    (current.zoom, current.fitted) = (5.0, true);
    window.settle();
    for mode in [2, 3] {
        window.app.ui.screen_mode = mode;
        window.settle();
        assert_eq!(window.app.frame_phase(), Phase::Framed);
        window.app.ui.screen_mode = 0;
        window.settle();
        assert_eq!((window.app.frame_phase(), window.floating()), (Phase::Off, 2));
        assert_eq!(window.app.ui.floating[1].place, moved, "after mode {mode}");
        assert_eq!(window.app.view().expect("a document is open").zoom, 5.0, "after mode {mode}");
    }

    // The frame came back during the mode: the documents stay under their tabs after it.
    window.app.ui.screen_mode = 2;
    window.settle();
    window.run(FRAME, json!({ "on": true })).unwrap();
    window.app.ui.screen_mode = 0;
    window.settle();
    assert_eq!((window.app.frame_phase(), window.floating()), (Phase::Framed, 0));
}

/// A document fitted to its window still follows the window's size after a full-screen mode.
#[test]
fn a_fitted_document_follows_its_window_after_a_full_screen_mode() {
    let mut window = Window::new(1);
    window.run(FRAME, json!({ "on": false })).unwrap();
    window.settle();
    window.app.ui.screen_mode = 2;
    window.settle();
    window.app.ui.screen_mode = 0;
    window.settle();
    let zoom = window.app.view().expect("a document is open").zoom;
    let place = &mut window.app.ui.floating[0].place;
    *place = Rect::from_min_size(place.min, place.size() * 0.5);
    window.settle();
    assert!(window.app.view().expect("a document is open").zoom < zoom, "the artboard fits the smaller window");
}

/// A document's second window goes back under the tabs with the first.
#[test]
fn a_new_window_of_a_document_goes_back_under_the_tabs() {
    let mut window = Window::new(1);
    window.run(FRAME, json!({ "on": false })).unwrap();
    window.settle();
    window.run("window.newWindow", json!({})).unwrap();
    window.settle();
    assert_eq!(window.floating(), 2);
    window.run(FRAME, json!({ "on": true })).unwrap();
    window.settle();
    assert_eq!(window.floating(), 0);
}

/// The window draws without its frame before the host moves it, and as a window only once it is back.
#[test]
fn the_phases_follow_where_the_host_has_the_window() {
    let (mut app, ctx) = (VectorcraftApp::new(Session::new(), Default::default()), crate::testing::window_context());
    app.support_frame_off();
    assert!(!app.follow_frame(&ctx, false, false));
    app.ui.application_frame = false;
    assert!(app.follow_frame(&ctx, false, false));
    assert_eq!(app.frame_phase(), Phase::Leaving);
    app.follow_frame(&ctx, false, false);
    assert_eq!(app.frame_phase(), Phase::Leaving, "the host has not moved the window yet");
    app.follow_frame(&ctx, false, true);
    assert_eq!(app.frame_phase(), Phase::Off);
    app.ui.application_frame = true;
    assert!(!app.follow_frame(&ctx, false, true));
    assert_eq!(app.frame_phase(), Phase::Off, "the window still lies over the screen");
    app.follow_frame(&ctx, false, false);
    assert_eq!(app.frame_phase(), Phase::Framed);
}

/// A window in the OS's full screen is asked once to leave it, and keeps its frame until it has.
#[test]
fn a_window_in_full_screen_leaves_it_first() {
    let mut window = Window::new(1);
    window.settle();
    window.app.ui.application_frame = false;
    let mut asked = || {
        let raw = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0))), ..Default::default() };
        let mut out = window.ctx.run_ui(raw, |ui| assert!(!window.app.follow_frame(ui.ctx(), true, false)));
        out.textures_delta.clear();
        let commands = &out.viewport_output[&ViewportId::ROOT].commands;
        assert_eq!(window.app.frame_phase(), Phase::Framed);
        commands.contains(&ViewportCommand::Fullscreen(false))
    };
    assert!(asked());
    assert!(!asked(), "the window is on its way");
}

/// The OS took the window to full screen without its frame: it leaves, also when the frame is wanted again.
#[test]
fn a_window_without_its_frame_leaves_full_screen() {
    for on in [false, true] {
        let mut window = Window::new(1);
        window.run(FRAME, json!({ "on": false })).unwrap();
        window.settle();
        window.run(FRAME, json!({ "on": on })).unwrap();
        let raw = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0))), ..Default::default() };
        let mut out = window.ctx.run_ui(raw, |ui| {
            window.app.follow_frame(ui.ctx(), true, true);
        });
        out.textures_delta.clear();
        let commands = &out.viewport_output[&ViewportId::ROOT].commands;
        assert!(commands.contains(&ViewportCommand::Fullscreen(false)), "frame on: {on}");
    }
}
