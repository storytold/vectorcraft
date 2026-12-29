//! Object › Path › Remove Anchor Points: the menu, the Control bar, the contextual task bar, the
//! Properties panel and the context menu run it on direct-selected anchors. The Control bar's and
//! the Properties panel's other anchor buttons: convert to corner or smooth, connect, cut.

use craft_geom::Point;
use egui::{Event, PointerButton, Pos2, Rect, Shape, vec2};
use serde_json::json;
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

use crate::{VectorcraftApp, chrome};

include!("../../../ui-egui/src/tests/support/tests/removeanchors.rs");

#[test]
fn the_control_bar_converts_connects_and_cuts_selected_anchors() {
    let mut app = app();
    let id = rect(&mut app);
    app.select_tool("directSelection");
    app.run("select.anchors", json!({"id": id.0, "anchors": [[0, 1]]})).unwrap();
    let ctx = crate::testing::ui_context();
    let anchor = |app: &VectorcraftApp, id: NodeId, ai: usize| {
        app.session.active().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors[ai]
    };
    let last_undo = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.last().unwrap().label.clone();
    // Convert: smooth, then corner again.
    click_button(&mut app, &ctx, "Convert:", 1);
    assert!(anchor(&app, id, 1).has_in() && anchor(&app, id, 1).has_out(), "smooth");
    assert_eq!(last_undo(&app), "Convert Anchor Points");
    click_button(&mut app, &ctx, "Convert:", 0);
    assert!(!anchor(&app, id, 1).has_in() && !anchor(&app, id, 1).has_out(), "corner");
    // Cut: the rectangle opens at the anchor, one of its two ends selected.
    click_button(&mut app, &ctx, "Anchors:", 2);
    assert_eq!(last_undo(&app), "Cut Path");
    let st = app.session.active().unwrap();
    let sp = &st.doc.node(id).unwrap().path_data().unwrap().subpaths[0];
    assert!(!sp.closed && sp.anchors.len() == 5, "{sp:?}");
    assert_eq!(st.selection.anchors[&id].iter().collect::<Vec<_>>(), [&(0, 0)]);
    // Connect: closes it again.
    click_button(&mut app, &ctx, "Anchors:", 1);
    assert_eq!(last_undo(&app), "Join");
    assert!(app.session.active().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].closed);
    assert_eq!(anchor_count(&app, id), 4, "the coincident ends merge");
}

/// #504: with a tool that edits anchors (Direct Selection, the Pen…), a path selected as a whole
/// shows all its anchors selected, and the Control bar and the Properties panel offer to convert
/// them; removing and cutting wait for anchors direct-selected. The Selection tool shows neither.
#[test]
fn a_whole_path_converts_with_the_tools_that_edit_anchors() {
    let mut app = app();
    let id = rect(&mut app);
    let ctx = crate::testing::ui_context();
    app.select_tool("selection");
    assert!(!has(&control_frame(&mut app, &ctx, vec![]), "Convert:"));
    for tool in ["directSelection", "pen"] {
        app.select_tool(tool);
        let texts = control_frame(&mut app, &ctx, vec![]);
        assert!(has(&texts, "Convert:") && !has(&texts, "Anchors:"), "{tool}: {texts:?}");
        let props = crate::tests_labels::painted_text(&mut app, crate::panels::properties::show);
        assert!(props.contains("Convert:") && !props.contains("Anchors:"), "{tool}: {props}");
    }
    click_button(&mut app, &ctx, "Convert:", 1);
    let sp = app.session.active().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].clone();
    assert_eq!(sp.anchors.len(), 4, "a rectangle's corners");
    assert!(sp.anchors.iter().all(|a| a.has_in() && a.has_out()), "every corner made smooth: {sp:?}");
}

/// Use the normal application frame: canvas pointer picking and the keyboard shortcut dispatcher.
fn anchor_delete_frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<Event>) {
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 900.0));
    let time = ctx.input(|i| i.time) + 0.1;
    crate::testing::app_frame(app, ctx, egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() });
}

/// Real canvas picking and both deletion keys split an ordinary path, then clear every survivor.
#[test]
fn open_anchor_delete_and_backspace_cut_the_clicked_anchor_then_clear() {
    for key in [egui::Key::Delete, egui::Key::Backspace] {
        let mut app = app();
        let id = NodeId(
            app.run(
                "path.create",
                json!({"anchors": [
                    {"x": 50, "y": 100}, {"x": 100, "y": 80}, {"x": 150, "y": 100},
                    {"x": 200, "y": 120}, {"x": 250, "y": 100}
                ]}),
            )
            .unwrap()["id"]
                .as_u64()
                .unwrap(),
        );
        app.select_tool("directSelection");
        let ctx = crate::testing::ui_context();
        for _ in 0..3 {
            anchor_delete_frame(&mut app, &ctx, vec![]);
        }
        let at = app.canvas_view().unwrap().to_screen(Point::new(150.0, 100.0));
        let click = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Default::default() };
        anchor_delete_frame(&mut app, &ctx, vec![Event::PointerMoved(at), click(true)]);
        anchor_delete_frame(&mut app, &ctx, vec![click(false)]);
        assert_eq!(app.session.tool_id(), "directSelection");
        let st = app.session.doc().unwrap();
        assert_eq!(st.selection.anchors[&id], [(0, 2)].into(), "the real canvas click selected the interior anchor");
        assert!(st.selection.segments.is_empty());
        let before = st.doc.clone();
        let selection = st.selection.clone();
        let undo = st.history.undo.len();
        let press = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
        anchor_delete_frame(&mut app, &ctx, vec![press(true)]);
        anchor_delete_frame(&mut app, &ctx, vec![press(false)]);
        let st = app.session.doc().unwrap();
        let pieces = st.selection.objects.clone();
        assert_eq!(pieces.len(), 2);
        assert_eq!(pieces[0], id);
        let points: Vec<Vec<_>> = pieces
            .iter()
            .map(|piece| {
                let path = st.doc.node(*piece).unwrap().path_data().unwrap();
                assert_eq!(path.subpaths.len(), 1);
                assert!(!path.subpaths[0].closed);
                path.subpaths[0].anchors.iter().map(|a| a.p).collect()
            })
            .collect();
        assert_eq!(
            points,
            vec![vec![Point::new(50.0, 100.0), Point::new(100.0, 80.0)], vec![Point::new(200.0, 120.0), Point::new(250.0, 100.0)]],
            "{key:?} must not join the gap"
        );
        assert!(st.selection.anchors.is_empty() && st.selection.segments.is_empty());
        assert_eq!(st.history.undo.len(), undo + 1);
        let after = st.doc.clone();
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(app.session.doc().unwrap().doc, before);
        assert_eq!(app.session.doc().unwrap().selection, selection);
        app.run("edit.redo", json!({})).unwrap();
        assert_eq!(app.session.doc().unwrap().doc, after);
        assert_eq!(app.session.doc().unwrap().selection.objects, pieces);
        anchor_delete_frame(&mut app, &ctx, vec![press(true)]);
        anchor_delete_frame(&mut app, &ctx, vec![press(false)]);
        assert!(pieces.iter().all(|piece| app.session.doc().unwrap().doc.node(*piece).is_none()), "the next {key:?} clears every piece");
    }
}

/// With General › Delete Removes Anchor Points and Keeps Paths Joined on, both deletion keys
/// remove the clicked anchor of a closed path and leave it closed, in one undo step.
#[test]
fn with_the_preference_on_delete_and_backspace_keep_the_path_joined() {
    for key in [egui::Key::Delete, egui::Key::Backspace] {
        let mut app = app();
        app.run("prefs.set", json!({"key": "deleteKeepsPathsJoined", "value": true})).unwrap();
        let id = rect(&mut app);
        app.select_tool("directSelection");
        let ctx = crate::testing::ui_context();
        for _ in 0..3 {
            anchor_delete_frame(&mut app, &ctx, vec![]);
        }
        let at = app.canvas_view().unwrap().to_screen(Point::new(150.0, 50.0));
        let click = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Default::default() };
        anchor_delete_frame(&mut app, &ctx, vec![Event::PointerMoved(at), click(true)]);
        anchor_delete_frame(&mut app, &ctx, vec![click(false)]);
        let st = app.session.doc().unwrap();
        assert_eq!(st.selection.anchors.get(&id).map(|a| a.len()), Some(1), "the real canvas click selected one anchor");
        let (before, undo) = (st.doc.clone(), st.history.undo.len());
        let press = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
        anchor_delete_frame(&mut app, &ctx, vec![press(true)]);
        anchor_delete_frame(&mut app, &ctx, vec![press(false)]);
        let st = app.session.doc().unwrap();
        let path = st.doc.node(id).and_then(|n| n.path_data()).unwrap();
        assert_eq!(path.subpaths.len(), 1);
        assert!(path.subpaths[0].closed, "{key:?} keeps the path closed");
        assert_eq!(anchor_count(&app, id), 3);
        assert_eq!(st.history.undo.len(), undo + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(app.session.doc().unwrap().doc, before);
    }
}

/// The Smart Pen does not take Delete, so with it chosen Delete follows the preference too.
#[test]
fn with_the_smart_pen_chosen_delete_follows_the_preference() {
    for on in [false, true] {
        let mut app = app();
        app.run("prefs.set", json!({"key": "deleteKeepsPathsJoined", "value": on})).unwrap();
        let id = rect(&mut app);
        app.select_tool("smartPen");
        let ctx = crate::testing::ui_context();
        for _ in 0..3 {
            anchor_delete_frame(&mut app, &ctx, vec![]);
        }
        app.run("select.anchors", json!({"id": id.0, "anchors": [[0, 1]], "mode": "set"})).unwrap();
        let press = |pressed| Event::Key { key: egui::Key::Delete, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
        anchor_delete_frame(&mut app, &ctx, vec![press(true)]);
        anchor_delete_frame(&mut app, &ctx, vec![press(false)]);
        assert_eq!(app.session.tool_id(), "smartPen");
        let st = app.session.doc().unwrap();
        let closed = st.doc.node(id).and_then(|n| n.path_data()).is_some_and(|p| p.subpaths.len() == 1 && p.subpaths[0].closed);
        assert_eq!(closed, on, "with the preference {on}, Delete keeps the path closed: {on}");
        assert_eq!(anchor_count(&app, id), 3, "Delete removed one anchor");
    }
}
