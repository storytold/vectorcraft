//! Real tab-strip and canvas gestures for dragging editable artwork between documents.

use craft_geom::Point;
use egui::{Event, PointerButton, Pos2};
use serde_json::json;
use vectorcraft_engine::Session;

use crate::{VectorcraftApp, canvas, chrome};

include!("../tests/support/tests/document_drag.rs");

/// Artwork held over the tab of another view of its own document (Window › New Window) switches to
/// that view, and a drop there moves it.
#[test]
fn dragging_artwork_over_another_views_tab_switches_to_that_view() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300, "name": "Logo"})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("window.newWindow", json!({})).unwrap();
    crate::doc_windows::show_window(&mut app, (0, 1));
    app.select_tool("selection");
    app.ui.task_bar = false;
    app.ui.view.rulers = false;
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, 0.0, vec![]);
    let tabs = frame(&mut app, &ctx, 0.01, vec![]);
    assert_eq!(tabs.len(), 2);
    let grab = at(&app, 100.0, 100.0);
    frame(&mut app, &ctx, 0.05, vec![Event::PointerMoved(grab), button(grab, true)]);
    frame(&mut app, &ctx, 0.1, vec![Event::PointerMoved(grab + egui::vec2(20.0, 10.0))]);
    assert!(app.session.in_interaction());
    rest(&mut app, &ctx, 0.2, tabs[1].center());
    assert_eq!(crate::doc_windows::current(&app), Some((0, 2)), "resting the artwork over the other view's tab shows that view");
    assert!(!app.session.tool_busy(), "the switch resets the Selection tool before the drop");
    let drop = at(&app, 200.0, 150.0);
    frame(&mut app, &ctx, 0.9, vec![Event::PointerMoved(drop)]);
    frame(&mut app, &ctx, 1.0, vec![button(drop, false)]);
    frame(&mut app, &ctx, 1.1, vec![]);
    let st = app.session.active().unwrap();
    let moved = st.doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap();
    assert!((moved.center().x - 200.0).abs() < 0.01 && (moved.center().y - 150.0).abs() < 0.01, "{moved:?}");
    assert!(!app.session.tool_busy(), "the move leaves the Selection tool idle");
}

/// Alt held and let go over the view that a rest over its tab showed keeps the copy with Alt-Drag Keeps the Copy When
/// Alt Is Released First on; with it off the art moves.
#[test]
fn a_copy_shown_in_another_views_tab_is_kept_with_the_preference_on() {
    for keeps in [false, true] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300, "name": "Logo"})).unwrap();
        app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
        app.run("prefs.set", json!({"key": "altDragKeepsCopy", "value": keeps})).unwrap();
        app.run("window.newWindow", json!({})).unwrap();
        crate::doc_windows::show_window(&mut app, (0, 1));
        app.select_tool("selection");
        app.ui.task_bar = false;
        app.ui.view.rulers = false;
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, 0.0, vec![]);
        let tabs = frame(&mut app, &ctx, 0.01, vec![]);
        assert_eq!(tabs.len(), 2);
        let grab = at(&app, 100.0, 100.0);
        frame(&mut app, &ctx, 0.05, vec![Event::PointerMoved(grab), button(grab, true)]);
        frame(&mut app, &ctx, 0.1, vec![Event::PointerMoved(grab + egui::vec2(20.0, 10.0))]);
        rest(&mut app, &ctx, 0.2, tabs[1].center());
        assert_eq!(crate::doc_windows::current(&app), Some((0, 2)), "keeps: {keeps}");
        let drop = at(&app, 200.0, 150.0);
        frame(&mut app, &ctx, 0.9, vec![Event::ModifiersChanged(egui::Modifiers::ALT), Event::PointerMoved(drop)]);
        frame(&mut app, &ctx, 0.95, vec![Event::ModifiersChanged(egui::Modifiers::NONE)]);
        frame(&mut app, &ctx, 1.0, vec![button(drop, false)]);
        frame(&mut app, &ctx, 1.1, vec![]);
        let objects = app.session.active().unwrap().doc.layers[0].children().unwrap().len();
        assert_eq!(objects, if keeps { 2 } else { 1 }, "keeps: {keeps}");
    }
}
