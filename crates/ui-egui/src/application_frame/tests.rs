use egui::{Event, PointerButton, RawInput, ViewportCommand, ViewportId, pos2, vec2};
use vectorcraft_engine::Session;

use super::*;
use crate::menus::{Node, checked, enabled, menu_tree_named};

/// The main window of a Mac whose host can take the frame away, with `documents` open.
struct Window {
    app: VectorcraftApp,
    ctx: egui::Context,
    /// The host has the window over the screen.
    over_screen: bool,
}

impl Window {
    fn new(documents: usize) -> Window {
        let ctx = crate::testing::window_context();
        craft::ui::testing::windows::set_os(&ctx, craft::host::target::Os::Mac);
        let mut app = crate::testing::windowed_in(VectorcraftApp::new(Session::new(), Default::default()), &ctx);
        app.support_frame_off();
        for _ in 0..documents {
            app.run("file.new", json!({ "width": 400, "height": 300 })).unwrap();
        }
        Window { app, ctx, over_screen: false }
    }

    /// One frame as the desktop app runs it.
    fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0));
        let raw = RawInput { screen_rect: Some(screen), max_texture_side: Some(8192), events, ..Default::default() };
        let over = self.over_screen;
        let mut wanted = false;
        let out = crate::testing::part_frame(&mut self.app, &self.ctx, raw, |app, ui| {
            wanted = app.follow_frame(ui.ctx(), false, over);
            app.tick(ui.ctx());
            app.ui(ui);
        });
        self.over_screen = wanted;
        out
    }

    fn settle(&mut self) -> egui::FullOutput {
        for _ in 0..4 {
            self.frame(vec![]);
        }
        self.frame(vec![])
    }

    fn run(&mut self, id: &str, p: Value) -> Result<Value, String> {
        self.app.run(id, p)
    }

    fn floating(&self) -> usize {
        self.app.ui.floating.len()
    }

    fn click(&mut self, at: Pos2) {
        self.frame(vec![Event::PointerMoved(at)]);
        self.frame(vec![press(at, true)]);
        self.frame(vec![press(at, false)]);
    }
}

fn press(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() }
}

/// Where the frame drew the controls and groups named `name`.
fn named(out: &egui::FullOutput, name: &str) -> Vec<Rect> {
    let nodes = out.platform_output.accesskit_update.as_ref().map_or(&[][..], |update| &update.nodes[..]);
    let at = |b: egui::accesskit::Rect| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32));
    nodes.iter().filter(|(_, node)| node.label() == Some(name)).filter_map(|(_, node)| node.bounds().map(at)).collect()
}

fn center_of(out: &egui::FullOutput, name: &str) -> Pos2 {
    named(out, name).first().unwrap_or_else(|| panic!("{name} shows")).center()
}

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

/// Tile ends with the last document while the frame is off too, and no pane is known then.
#[test]
fn tile_does_not_outlast_the_documents_while_the_frame_is_off() {
    let mut window = Window::new(2);
    window.run("window.arrange.tile", json!({})).unwrap();
    window.settle();
    assert_eq!(window.app.canvas.panes.last.len(), 2);
    window.run(FRAME, json!({ "on": false })).unwrap();
    window.settle();
    assert!(window.app.canvas.panes.last.is_empty(), "no document is under the bars");
    for _ in 0..2 {
        window.run("file.close", json!({})).unwrap();
        window.settle();
    }
    assert!(!window.app.ui.tiled);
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
        let out = window.ctx.run_ui(raw, |ui| assert!(!window.app.follow_frame(ui.ctx(), true, false)));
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
        let out = window.ctx.run_ui(raw, |ui| {
            window.app.follow_frame(ui.ctx(), true, true);
        });
        let commands = &out.viewport_output[&ViewportId::ROOT].commands;
        assert!(commands.contains(&ViewportCommand::Fullscreen(false)), "frame on: {on}");
    }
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
