use egui::{Event, PointerButton, RawInput, ViewportId, pos2, vec2};
use vectorcraft_engine::Session;

use super::*;
use crate::menus::{Node, checked, enabled, menu_tree_named};

include!("../tests/support/application_frame/tests.rs");

/// The commands of the Window menu's rows.
fn window_rows(app: &VectorcraftApp) -> Vec<String> {
    let tree = menu_tree_named(true, &crate::menus::Listed::of(app));
    let rows = tree.into_iter().find(|(title, _)| *title == "Window").expect("the Window menu").1;
    let command = |node: &Node| match node {
        Node::Item(item) => Some(item.command.id.as_str().to_string()),
        _ => None,
    };
    rows.iter().filter_map(command).collect()
}

#[test]
fn the_window_menu_lists_the_frame_and_the_bar_where_the_host_can_take_the_frame_away() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    assert!(!window_rows(&app).iter().any(|id| id == FRAME || id == BAR));
    for id in [FRAME, BAR] {
        assert!(!enabled(&app, id));
        assert!(app.run(id, json!({ "on": false })).is_err(), "{id}");
    }
    assert!(app.ui.application_frame && app.ui.application_bar, "a refused command changes nothing");
    app.support_frame_off();
    let rows = window_rows(&app);
    assert!(rows.iter().any(|id| id == FRAME) && rows.iter().any(|id| id == BAR), "{rows:?}");
}

#[test]
fn the_bar_is_turned_off_only_while_the_frame_is_off() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.support_frame_off();
    assert_eq!((checked(&app, FRAME, &Value::Null), checked(&app, BAR, &Value::Null)), (Some(true), Some(true)));
    assert!(enabled(&app, FRAME) && !enabled(&app, BAR), "with the frame on, the bar is part of the window");
    assert!(app.run(BAR, json!({ "on": false })).is_err());

    assert_eq!(app.run(FRAME, json!({})), Ok(json!(false)));
    assert!(enabled(&app, BAR));
    assert_eq!(app.run(BAR, json!({})), Ok(json!(false)));
    assert_eq!((checked(&app, FRAME, &Value::Null), checked(&app, BAR, &Value::Null)), (Some(false), Some(false)));

    assert_eq!(app.run(FRAME, json!({ "on": true })), Ok(json!(true)));
    assert_eq!(checked(&app, BAR, &Value::Null), Some(true), "the window's own bar shows again");
    assert!(app.run(FRAME, json!({ "on": "no" })).is_err(), "`on` is a boolean");
    assert!(app.ui.application_frame);
}

#[test]
fn the_two_choices_are_saved_and_are_on_in_settings_without_them() {
    let old: crate::state::UiState = serde_json::from_value(json!({})).unwrap();
    assert!(old.application_frame && old.application_bar);
    let off = crate::state::UiState { application_frame: false, application_bar: false, ..Default::default() };
    let read: crate::state::UiState = serde_json::from_value(serde_json::to_value(&off).unwrap()).unwrap();
    assert!(!read.application_frame && !read.application_bar);
}

/// The desktop shows between the docks, and only there. A menu that opens over it takes the pointer.
#[test]
fn nothing_is_drawn_between_the_docks_and_the_pointer_goes_through() {
    let mut window = Window::new(0);
    window.settle();
    assert!(crate::menus::home_showing(&window.app), "a window with no document shows Home");
    window.run(FRAME, json!({ "on": false })).unwrap();
    let out = window.settle();
    assert!(!crate::menus::home_showing(&window.app), "the desktop stays free with no document open");
    let hole = window.app.pointer_area().hole.expect("the middle is open");
    let middle = hole.center();
    let covers = |out: &egui::FullOutput| {
        crate::tests_labels::painted_shapes(&out.shapes).into_iter().any(|(shape, moved, clip)| {
            let Shape::Rect(part) = shape else { return false };
            part.fill.a() > 0 && clip.contains(middle) && (moved * part.rect).contains(middle)
        })
    };
    assert!(!covers(&out), "nothing is painted at {middle:?}");
    assert!(!window.app.pointer_area().takes(middle));
    assert!(window.app.pointer_area().takes(pos2(700.0, 2.0)), "the app bar takes the pointer");
    let corner = pos2(100.0, 50.0);
    let desktop = |at: egui::Pos2| crate::canvas::drag_out::shows_desktop(&window.app, corner, at + corner.to_vec2());
    assert!(desktop(middle), "art dragged over the middle is outside the app");
    assert!(!desktop(pos2(700.0, 2.0)), "art dragged over the app bar is not");

    window.run("app.home", json!({})).unwrap();
    let out = window.settle();
    assert!(covers(&out) && window.app.pointer_area().takes(middle), "Home fills the middle");
    window.click(center_of(&out, "Home"));
    let out = window.settle();
    assert!(!covers(&out) && !window.app.pointer_area().takes(middle), "the Home button shows the desktop again");

    window.app.stop_window("the window failed");
    let out = window.settle();
    assert!(covers(&out) && window.app.pointer_area().takes(middle), "the error of a stopped window fills the middle");
    window.click(center_of(&out, "Try Again"));
    let out = window.settle();
    assert!(!covers(&out) && !window.app.pointer_area().takes(middle), "the desktop shows again once the window runs");

    window.run(FRAME, json!({ "on": true })).unwrap();
    let out = window.settle();
    assert!(covers(&out), "a window again, it has a background");
}

/// The documents get their windows while Home covers the middle, and Home stays open over them.
#[test]
fn documents_get_their_windows_while_home_shows() {
    let mut window = Window::new(2);
    window.run("app.home", json!({})).unwrap();
    window.settle();
    window.run(FRAME, json!({ "on": false })).unwrap();
    window.settle();
    assert_eq!(window.app.frame_phase(), Phase::Off);
    assert_eq!(window.floating(), 2);
    assert!(crate::menus::home_showing(&window.app), "Home stays open");
}

/// The OS gives each document window the keys as it opens. Under Home they go back to the main window, and a
/// window that gets them again is one the user chose.
#[test]
fn home_keeps_the_keys_when_the_documents_get_their_windows() {
    let mut window = Window::new(2);
    let with_keys = std::rc::Rc::new(std::cell::RefCell::new(None::<ViewportId>));
    let opened = std::rc::Rc::new(std::cell::RefCell::new(std::collections::HashSet::new()));
    let (keys, known) = (std::rc::Rc::clone(&with_keys), std::rc::Rc::clone(&opened));
    egui::Context::set_immediate_viewport_renderer(move |ctx, mut viewport| {
        let id = viewport.ids.this;
        if known.borrow_mut().insert(id) {
            *keys.borrow_mut() = Some(id);
        }
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(500.0, 400.0));
        let info = |has| egui::ViewportInfo { inner_rect: Some(rect), outer_rect: Some(rect), focused: Some(has), ..Default::default() };
        let has = *keys.borrow() == Some(id);
        let viewports = [(ViewportId::ROOT, info(false)), (id, info(has))].into_iter().collect();
        let raw = RawInput { viewport_id: id, viewports, screen_rect: Some(rect), focused: has, ..Default::default() };
        ctx.run_ui(raw, |ui| (viewport.viewport_ui_cb)(ui)).textures_delta.clear();
    });
    window.ctx.set_embed_viewports(false);
    window.run("app.home", json!({})).unwrap();
    window.settle();
    window.run(FRAME, json!({ "on": false })).unwrap();
    let stays_open = |window: &mut Window, when: &str| {
        let mut asked = 0;
        for _ in 0..8 {
            let out = window.frame(vec![]);
            if out.viewport_output[&ViewportId::ROOT].commands.contains(&egui::ViewportCommand::Focus) {
                asked += 1;
                *with_keys.borrow_mut() = None;
            }
        }
        assert_eq!(window.app.document_windows().len(), 2, "each document has an OS window {when}");
        assert!(asked > 0, "the main window asks for the keys back {when}");
        assert_eq!(*with_keys.borrow(), None, "{when}");
        assert!(crate::menus::home_showing(&window.app), "Home stays open {when}");
    };
    stays_open(&mut window, "as the frame goes");

    // A stopped window draws no document windows: they close, and open again with Try Again.
    window.app.stop_window("the window failed");
    let out = window.settle();
    assert_eq!(window.app.document_windows(), vec![], "the stopped window drew no document's window");
    opened.borrow_mut().clear();
    window.click(center_of(&out, "Try Again"));
    stays_open(&mut window, "after Try Again");
}

#[test]
fn a_layer_over_the_open_middle_takes_the_pointer() {
    let hole = Rect::from_min_max(pos2(50.0, 40.0), pos2(800.0, 600.0));
    let menu = Rect::from_min_size(pos2(100.0, 30.0), vec2(120.0, 200.0));
    let area = PointerArea { hole: Some(hole), over: vec![menu] };
    assert!(area.takes(pos2(20.0, 300.0)), "a dock");
    assert!(area.takes(pos2(150.0, 100.0)), "the menu");
    assert!(!area.takes(pos2(400.0, 300.0)), "the open middle");
    assert!(PointerArea { hole: None, over: vec![] }.takes(pos2(400.0, 300.0)), "a window that fills itself");
}

#[test]
fn a_dialog_over_the_open_middle_takes_the_pointer_until_it_closes() {
    let mut window = Window::new(1);
    window.run(FRAME, json!({ "on": false })).unwrap();
    window.settle();
    window.run("file.newDialog", json!({})).unwrap();
    window.settle();
    let middle = window.app.pointer_area().hole.expect("the middle is open").center();
    assert!(window.app.pointer_area().takes(middle));
    assert!(!window.app.frame_gives_way(), "the main window draws it, in front of the documents");
}

/// The save question is drawn in the main window, which stays in front of every document for it.
#[test]
fn the_save_question_keeps_the_bars_in_front_of_the_documents() {
    let mut window = Window::new(2);
    window.run(FRAME, json!({ "on": false })).unwrap();
    window.settle();
    window.run("shape.rectangle", json!({ "x": 10, "y": 10, "width": 50, "height": 40 })).unwrap();
    window.run("file.close", json!({})).unwrap();
    window.settle();
    assert!(window.app.modal_pending(), "it asks to save");
    assert!(!window.app.frame_gives_way());
}

/// The bars go behind a dialog that has a window of its own, and come back when it closes.
#[test]
fn the_bars_give_way_to_a_dialog_in_a_window_of_its_own() {
    let mut window = Window::new(1);
    window.run(FRAME, json!({ "on": false })).unwrap();
    window.settle();
    assert!(!window.app.frame_gives_way());
    window.run("edit.preferences", json!({})).unwrap();
    window.settle();
    assert!(window.app.frame_gives_way(), "Preferences");
    window.app.prefs = None;
    window.settle();
    assert!(!window.app.frame_gives_way());
    window.run("edit.keyboardShortcuts", json!({})).unwrap();
    assert!(window.app.frame_gives_way(), "Keyboard Shortcuts, until the main window has drawn it");
    window.settle();
    assert!(window.app.shortcuts_dialog.is_some() && !window.app.frame_gives_way());
}

/// The host finds each document's window by its title and place, and keeps what it knows of the window until
/// the document closes, a full-screen mode included.
#[test]
fn a_documents_window_is_known_until_the_document_closes() {
    let mut window = Window::new(2);
    window.run(FRAME, json!({ "on": false })).unwrap();
    window.settle();
    let documents: Vec<_> = window.app.ui.floating.iter().map(|w| w.number).collect();
    assert_eq!(documents.len(), 2);
    window.run("view.presentation", json!({})).unwrap();
    window.settle();
    assert!(window.app.ui.floating.is_empty(), "Presentation Mode shows the document in the main window");
    assert!(documents.iter().all(|key| window.app.keeps_document_window(*key)));
    window.run("view.presentation", json!({})).unwrap();
    window.settle();
    window.run("file.close", json!({})).unwrap();
    window.settle();
    let known = |window: &Window| documents.iter().filter(|key| window.app.keeps_document_window(**key)).count();
    assert_eq!(known(&window), 1);
    // Closed during a full-screen mode, its window does not open again.
    window.app.ui.screen_mode = 2;
    window.settle();
    assert_eq!(known(&window), 1);
    window.run("file.close", json!({})).unwrap();
    assert!(window.app.session.documents().is_empty());
    assert_eq!(known(&window), 0, "the closed document's window waits for the end of the mode");
}

#[test]
fn the_app_bar_goes_with_its_choice_while_the_frame_is_off() {
    let mut window = Window::new(1);
    window.settle();
    let top = |window: &Window| window.app.pointer_area().hole.expect("the middle is open").top();
    window.run(FRAME, json!({ "on": false })).unwrap();
    window.settle();
    let with_bar = top(&window);
    window.run(BAR, json!({ "on": false })).unwrap();
    window.settle();
    assert!(top(&window) < with_bar, "the middle reaches up where the bar was");
    window.run(BAR, json!({ "on": true })).unwrap();
    window.settle();
    assert_eq!(top(&window), with_bar);
}

/// UI Scaling changed during a full-screen mode: the document's window comes back where it was on the desktop.
#[test]
fn ui_scaling_during_a_full_screen_mode_leaves_the_documents_window_in_place() {
    let mut window = Window::new(1);
    window.run(FRAME, json!({ "on": false })).unwrap();
    window.settle();
    let place = Rect::from_min_size(pos2(300.0, 200.0), vec2(500.0, 400.0));
    window.app.ui.floating[0].place = place;
    window.settle();
    window.app.ui.screen_mode = 2;
    window.settle();
    // From here on the documents' windows are OS windows.
    window.ctx.set_embed_viewports(false);
    window.app.session.prefs.ui_scaling = 2.0;
    window.settle();
    let kept: Vec<_> = window.app.frame.shelved_windows().map(|window| window.place).collect();
    assert_eq!(kept, [place * 0.5], "half as many points, each twice the size");
}

/// The view left when the other closes during a full-screen mode gets its own window back, not the
/// closed one's, though it has the closed one's number.
#[test]
fn a_view_closed_during_a_full_screen_mode_leaves_the_other_its_window() {
    let mut window = Window::new(1);
    window.run(FRAME, json!({ "on": false })).unwrap();
    window.settle();
    window.run("window.newWindow", json!({})).unwrap();
    window.settle();
    let place = Rect::from_min_size(pos2(320.0, 210.0), vec2(500.0, 400.0));
    let second = window.app.ui.floating.iter_mut().find(|w| w.view == 2).expect("the second view floats");
    second.place = place;
    let number = second.number;
    window.settle();
    window.app.ui.screen_mode = 2;
    window.settle();
    crate::doc_windows::close_window(&mut window.app, (0, 1)).unwrap();
    window.app.ui.screen_mode = 0;
    window.settle();
    let windows: Vec<_> = window.app.ui.floating.iter().map(|w| (w.view, w.number, w.place)).collect();
    assert_eq!(windows, [(1, number, place)]);
}

/// The app keeps running with no window of a document, and a press in the open middle does not open Home.
#[test]
fn closing_the_last_document_leaves_the_app_ready_for_another() {
    let mut window = Window::new(1);
    window.run(FRAME, json!({ "on": false })).unwrap();
    window.settle();
    window.run("file.close", json!({})).unwrap();
    window.settle();
    assert_eq!((window.app.session.documents().len(), window.floating()), (0, 0));
    let middle = window.app.pointer_area().hole.expect("the middle is open").center();
    window.click(middle);
    assert!(!crate::menus::home_showing(&window.app));
    window.run("file.new", json!({ "width": 200, "height": 200 })).unwrap();
    window.settle();
    assert_eq!(window.floating(), 1);
}

/// What the docks leave of the window's body is filled around the open middle, never in it.
#[test]
fn the_fill_around_the_middle_covers_the_rest_of_the_body_once() {
    let body = Rect::from_min_size(pos2(10.0, 20.0), vec2(300.0, 200.0));
    let hole = Rect::from_min_max(pos2(60.0, 50.0), pos2(250.0, 180.0));
    let area = |parts: &[Rect]| parts.iter().map(Rect::area).sum::<f32>();
    let parts = around(body, Some(hole));
    assert_eq!(area(&parts), body.area() - hole.area());
    assert!(parts.iter().all(|part| !part.shrink(0.5).intersects(hole)), "{parts:?}");
    assert_eq!(around(body, None), [body], "with Home up the whole body is filled");
    assert!(around(body, Some(body.expand(5.0))).is_empty(), "no docks, no fill");
}
