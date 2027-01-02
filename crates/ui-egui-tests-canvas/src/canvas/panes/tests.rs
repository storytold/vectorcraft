use std::collections::BTreeSet;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft::behavior::CanvasView;
use craft_geom::{Point, Rect};
use egui::{Color32, Pos2, Shape, vec2};
use serde_json::json;
use vectorcraft_engine::Session;

use super::*;
use crate::menus::{Node, enabled};

include!("../../../../ui-egui/src/tests/support/canvas/panes/tests.rs");

/// The command items of `nodes`, in order: each one's label, command id and params.
fn commands(nodes: &[Node]) -> Vec<(&str, &str, &serde_json::Value)> {
    nodes
        .iter()
        .filter_map(|n| match n {
            Node::Item(i) => Some((i.label.as_str(), i.command.id.as_str(), &i.command.params)),
            _ => None,
        })
        .collect()
}

/// A document closed before the panes shifts the indices of the ones after it: the document that
/// moves into another pane fits it.
#[test]
fn closing_a_document_in_an_n_up_layout_fits_the_documents_that_change_panes() {
    let mut app = app_with(4);
    let ctx = crate::testing::ui_context();
    app.run("document.activate", json!({"index": 1})).unwrap();
    app.run("window.arrange.tile", json!({"layout": "2up"})).unwrap();
    frame(&mut app, &ctx, vec![]);
    app.run("document.activate", json!({"index": 3})).unwrap();
    frame(&mut app, &ctx, vec![]);
    assert_eq!(panes(&app).0, [0, 3]);
    let moving = app.session.documents()[1].uid;
    // The second document's view, under its tab, is zoomed away from its fit.
    app.views[1].zoom *= 3.0;
    app.run("file.close", json!({"index": 0})).unwrap();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    let (docs, _) = panes(&app);
    assert_eq!(docs, [0, 2], "the former second document is first now, the current one stays last");
    assert_eq!(app.session.documents()[0].uid, moving);
    assert!(fits(&app, (0, 1)), "it fits its new pane: {:?}", app.views[0]);
}

/// 6-Up keeps its three columns and two rows with five documents: closing the sixth leaves the
/// others in their panes with the zoom they had. Side by side, closing one widens every pane, and
/// each document fits its new pane.
#[test]
fn closing_a_document_keeps_the_zoom_of_the_documents_whose_panes_stay() {
    let mut app = app_with(6);
    let ctx = crate::testing::ui_context();
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("window.arrange.tile", json!({"layout": "6up"})).unwrap();
    frame(&mut app, &ctx, vec![]);
    assert_eq!(panes(&app).0, [0, 1, 2, 3, 4, 5]);
    app.views[1].zoom *= 2.0;
    let zoomed = app.views[1].zoom;
    app.run("file.close", json!({"index": 5})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let (docs, rects) = panes(&app);
    assert_eq!((docs, columns_and_rows(&rects)), (vec![0, 1, 2, 3, 4], (3, 2)));
    assert_eq!(app.views[1].zoom, zoomed, "the document that kept its pane keeps its zoom");

    let mut app = app_with(3);
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("window.arrange.tile", json!({"layout": "vertical"})).unwrap();
    frame(&mut app, &ctx, vec![]);
    app.views[1].zoom *= 2.0;
    app.run("file.close", json!({"index": 2})).unwrap();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    let (docs, _) = panes(&app);
    assert_eq!(docs, [0, 1]);
    assert!(fits(&app, (1, 1)), "it fits its wider pane: {:?}", app.views[1]);
}

#[test]
fn tile_refuses_a_layout_it_does_not_have() {
    let mut app = app_with(3);
    for bad in [json!("5up"), json!("Vertical"), json!(3), json!(null), json!({})] {
        let err = app.run("window.arrange.tile", json!({"layout": bad})).unwrap_err();
        assert_eq!(err, "`layout` must be one of grid, vertical, horizontal, 2up, 3up, 4up, 6up", "{bad}");
        assert!(!app.ui.tiled && app.ui.tile_layout == Layout::Grid, "{bad}: the view stays as it is");
    }
    app.run("window.arrange.tile", json!({"layout": "vertical"})).unwrap();
    assert!(app.run("window.arrange.tile", json!({"layout": "diagonal"})).is_err());
    assert_eq!(app.ui.tile_layout, Layout::Vertical, "a refused layout leaves the tiled one");
    // With one document the layout is still checked, and nothing changes.
    let mut one = app_with(1);
    assert!(one.run("window.arrange.tile", json!({"layout": "7up"})).is_err());
    assert_eq!(one.run("window.arrange.tile", json!({"layout": "2up"})).unwrap(), json!({"tiled": false, "panes": 1, "layout": "grid"}));
}

#[test]
fn the_tile_items_check_the_layout_the_panes_show() {
    let mut app = app_with(3);
    let checked = |app: &VectorcraftApp, layout: Option<&str>| {
        let p = layout.map_or(serde_json::Value::Null, |l| json!({"layout": l}));
        crate::menus::checked(app, "window.arrange.tile", &p)
    };
    assert_eq!(checked(&app, None), Some(false), "not tiled");
    app.run("window.arrange.tile", json!({"layout": "4up"})).unwrap();
    assert_eq!(checked(&app, Some("4up")), Some(true));
    assert_eq!(checked(&app, None), Some(false));
    assert_eq!(checked(&app, Some("2up")), Some(false));
    app.run("window.arrange.tile", json!({})).unwrap();
    assert_eq!(checked(&app, None), Some(true), "Tile is the grid");
    app.run("window.arrange.consolidateAllWindows", json!({})).unwrap();
    assert_eq!(checked(&app, None), Some(false));
    // Window › Arrange lists every layout, after Cascade and before Float in Window.
    let window = crate::menus::menu_tree().into_iter().find(|(t, _)| *t == "Window").map(|(_, items)| items).unwrap();
    let arrange = window
        .into_iter()
        .find_map(|i| match i {
            Node::Submenu { label, children, .. } if label == "Arrange" => Some(children),
            _ => None,
        })
        .unwrap();
    let labels: Vec<&str> = commands(&arrange).into_iter().map(|(l, ..)| l).collect();
    assert_eq!(
        labels,
        [
            "Cascade",
            "Tile",
            "Tile All Vertically",
            "Tile All Horizontally",
            "2-Up Layout",
            "3-Up Layout",
            "4-Up Layout",
            "6-Up Layout",
            "Float in Window",
            "Float All in Windows",
            "Consolidate All Windows"
        ]
    );
    // Each item's params run, as the menu sends them.
    for (_, id, p) in commands(&arrange) {
        if id == "window.arrange.tile" {
            let p = if p.is_null() { json!({}) } else { p.clone() };
            assert!(app.run(id, p.clone()).is_ok(), "{p}");
        }
    }
}

/// How many objects document `i`'s first layer holds.
fn objects(app: &VectorcraftApp, i: usize) -> usize {
    app.session.documents()[i].doc.layers[0].children().map_or(0, Vec::len)
}

/// The bounds of the one object selected in the current document.
fn selected_bounds(app: &VectorcraftApp) -> Rect {
    let st = app.session.active().unwrap();
    assert_eq!(st.selection.objects.len(), 1, "one object is selected");
    st.doc.node(st.selection.objects[0]).unwrap().geometric_bounds().unwrap()
}

#[test]
fn a_selection_drag_released_in_another_documents_pane_copies_the_art_there() {
    let (mut app, ctx) = tiled_pair();
    // The target's view differs from the source's: the grab point still lands under the pointer.
    app.views[1].zoom *= 0.6;
    app.views[1].rotation = 30.0;
    app_frame(&mut app, &ctx, vec![]);
    let source = app.session.documents()[0].doc.clone();
    let source_undo = app.session.documents()[0].history.undo.len();
    let target = app.session.documents()[1].doc.clone();
    let target_undo = app.session.documents()[1].history.undo.len();
    let clipboard = app.session.clipboard.clone();
    grab(&mut app, &ctx, Point::new(100.0, 100.0));
    let (drop, _) = in_pane(&app, &ctx, (1, 1), Point::new(170.0, 120.0));
    // The release comes in the first frame the pointer is over the pane.
    app_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(drop), button(drop, false)]);
    app_frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.active_index(), Some(1), "the pane's document is the current one");
    let placed = selected_bounds(&app);
    assert!((placed.center().x - 170.0).abs() < 0.01 && (placed.center().y - 120.0).abs() < 0.01, "{placed:?}");
    assert_eq!(app.session.documents()[1].history.undo.len(), target_undo + 1, "one step to undo");
    assert_eq!(app.session.documents()[0].doc, source, "the source keeps its art where it was");
    assert_eq!(app.session.documents()[0].history.undo.len(), source_undo);
    assert_eq!(app.session.clipboard, clipboard, "the drag leaves the clipboard alone");
    assert!(!app.session.tool_busy());
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.documents()[1].doc, target);
    app.run("edit.redo", json!({})).unwrap();
    assert_eq!(app.session.documents()[1].history.undo.len(), target_undo + 1);
}

#[test]
fn art_held_over_another_pane_shows_a_copy_and_drags_back_the_other_way() {
    let (mut app, ctx) = tiled_pair();
    grab(&mut app, &ctx, Point::new(100.0, 100.0));
    let (over, _) = in_pane(&app, &ctx, (1, 1), Point::new(200.0, 150.0));
    let cursor = app_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(over)]);
    assert_eq!(cursor, egui::CursorIcon::Copy, "over another document's pane the art is copied");
    assert_eq!(app.session.active_index(), Some(0), "holding the art over a pane does not switch documents");
    let (drop, _) = in_pane(&app, &ctx, (1, 1), Point::new(120.0, 90.0));
    app_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(drop)]);
    app_frame(&mut app, &ctx, vec![button(drop, false)]);
    app_frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.active_index(), Some(1));
    assert_eq!(objects(&app, 1), 2, "the copy joins the target's square");
    // From the target, now the canvas, back into the first document's pane.
    app_frame(&mut app, &ctx, vec![]);
    grab(&mut app, &ctx, Point::new(325.0, 255.0));
    let (back, _) = in_pane(&app, &ctx, (0, 1), Point::new(300.0, 200.0));
    app_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(back), button(back, false)]);
    app_frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.active_index(), Some(0));
    let placed = selected_bounds(&app);
    assert!((placed.center().x - 300.0).abs() < 0.01 && (placed.center().y - 200.0).abs() < 0.01, "{placed:?}");
    assert_eq!(objects(&app, 0), 2);
}

/// Backquote held at the release over another document's pane shifts the pattern in the source document, also when the
/// pointer carried the art there first; let go before the release, the art is copied as without it. Let go in the
/// release's own frame, before any art was carried, it still shifts the pattern.
#[test]
fn a_pattern_move_released_in_another_documents_pane_stays_in_its_document() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Held {
        FromTheCanvas,
        FromThePane,
        AtTheRelease,
        UntilTheRelease,
        UntilThePane,
    }
    for held in [Held::FromTheCanvas, Held::FromThePane, Held::AtTheRelease, Held::UntilTheRelease, Held::UntilThePane] {
        let (mut app, ctx) = tiled_pair();
        let square = app.session.active().unwrap().selection.objects[0];
        let tile = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        app.run("object.pattern.make", json!({"ids": [tile], "name": "Dots", "width": 20, "height": 20})).unwrap();
        app.run("object.pattern.done", json!({})).unwrap();
        app.run("paint.setFill", json!({"ids": [square.0], "swatch": "Dots"})).unwrap();
        app.run("select.set", json!({"ids": [square.0]})).unwrap();
        app_frame(&mut app, &ctx, vec![]);
        let node = |app: &VectorcraftApp| app.session.documents()[0].doc.node(square).unwrap().clone();
        let pattern_x = |app: &VectorcraftApp| {
            let vectorcraft_color::Paint::Pattern { xf, .. } = node(app).appearance.fill_paint() else { panic!("pattern fill expected") };
            xf.as_coeffs()[4]
        };
        let (bounds, x) = (node(&app).geometric_bounds(), pattern_x(&app));
        let undo = app.session.documents()[0].history.undo.len();
        let target = app.session.documents()[1].doc.clone();
        let key = |pressed| egui::Event::Key { key: egui::Key::Backtick, physical_key: None, pressed, repeat: false, modifiers: Default::default() };

        grab(&mut app, &ctx, Point::new(100.0, 100.0));
        if matches!(held, Held::FromTheCanvas | Held::UntilTheRelease | Held::UntilThePane) {
            app_frame(&mut app, &ctx, vec![key(true)]);
        }
        let (over, _) = in_pane(&app, &ctx, (1, 1), Point::new(170.0, 120.0));
        app_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(over)]);
        app_frame(&mut app, &ctx, vec![]);
        let (in_pane, at_release) = match held {
            Held::FromTheCanvas => (None, None),
            Held::FromThePane => (Some(key(true)), None),
            Held::AtTheRelease => (None, Some(key(true))),
            Held::UntilTheRelease => (None, Some(key(false))),
            Held::UntilThePane => (Some(key(false)), None),
        };
        app_frame(&mut app, &ctx, in_pane.into_iter().collect());
        app_frame(&mut app, &ctx, at_release.into_iter().chain([button(over, false)]).collect());
        app_frame(&mut app, &ctx, vec![]);

        assert_eq!(node(&app).geometric_bounds(), bounds, "{held:?}: the square stays where it was");
        assert!(!app.session.in_interaction(), "{held:?}: the move ended");
        if held == Held::UntilThePane {
            assert_eq!(objects(&app, 1), 2, "{held:?}: the other document takes a copy");
            assert_eq!(pattern_x(&app), x, "{held:?}: the source keeps its pattern in place");
            assert_eq!(app.session.documents()[0].history.undo.len(), undo, "{held:?}");
        } else {
            assert_eq!(app.session.documents()[1].doc, target, "{held:?}: the other document takes nothing");
            assert_eq!(app.session.active_index(), Some(0), "{held:?}: the source stays the current document");
            assert!((pattern_x(&app) - x).abs() > 1.0, "{held:?}: the pattern shifts in the source");
            assert_eq!(app.session.documents()[0].history.undo.len(), undo + 1, "{held:?}: one step to undo");
        }
    }
}

#[test]
fn a_selection_drag_into_another_view_of_its_document_moves_the_art() {
    let (mut app, ctx) = tiled_pair();
    app.run("window.newWindow", json!({})).unwrap();
    app.run("window.arrange.tile", json!({})).unwrap();
    app_frame(&mut app, &ctx, vec![]);
    app_frame(&mut app, &ctx, vec![]);
    let current = crate::doc_windows::current(&app).unwrap();
    let other = app.pane_rects().iter().map(|(w, _)| *w).find(|w| w.0 == 0 && *w != current).unwrap();
    let undo = app.session.documents()[0].history.undo.len();
    let target = app.session.documents()[1].doc.clone();
    grab(&mut app, &ctx, Point::new(100.0, 100.0));
    let (drop, _) = in_pane(&app, &ctx, other, Point::new(250.0, 200.0));
    let cursor = app_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(drop)]);
    assert_eq!(cursor, egui::CursorIcon::Move, "another view of the same document moves the art");
    app_frame(&mut app, &ctx, vec![button(drop, false)]);
    app_frame(&mut app, &ctx, vec![]);
    assert_eq!(crate::doc_windows::current(&app), Some(other), "the pane's view is the current window");
    assert_eq!(objects(&app, 0), 1, "the square moved, not copied");
    let moved = selected_bounds(&app);
    assert!((moved.center().x - 250.0).abs() < 0.01 && (moved.center().y - 200.0).abs() < 0.01, "{moved:?}");
    assert_eq!(app.session.documents()[0].history.undo.len(), undo + 1);
    assert_eq!(app.session.documents()[1].doc, target, "the other document is untouched");
}

#[test]
fn a_pane_drop_lands_where_the_button_went_up_and_copies_when_alt_was_held_then() {
    // A pointer move later in the frame of the release does not move the drop.
    let (mut app, ctx) = tiled_pair();
    grab(&mut app, &ctx, Point::new(100.0, 100.0));
    let (drop, _) = in_pane(&app, &ctx, (1, 1), Point::new(170.0, 120.0));
    let (later, _) = in_pane(&app, &ctx, (1, 1), Point::new(80.0, 60.0));
    app_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(drop), button(drop, false), egui::Event::PointerMoved(later)]);
    app_frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.active_index(), Some(1));
    let placed = selected_bounds(&app);
    assert!((placed.center().x - 170.0).abs() < 0.01 && (placed.center().y - 120.0).abs() < 0.01, "{placed:?}");
    // Alt held at the release and let go later in that frame copies into another view of the source.
    let (mut app, ctx) = tiled_pair();
    app.run("window.newWindow", json!({})).unwrap();
    app.run("window.arrange.tile", json!({})).unwrap();
    app_frame(&mut app, &ctx, vec![]);
    app_frame(&mut app, &ctx, vec![]);
    let current = crate::doc_windows::current(&app).unwrap();
    let other = app.pane_rects().iter().map(|(w, _)| *w).find(|w| w.0 == 0 && *w != current).unwrap();
    grab(&mut app, &ctx, Point::new(100.0, 100.0));
    let (drop, _) = in_pane(&app, &ctx, other, Point::new(250.0, 200.0));
    let alt = egui::Modifiers::ALT;
    let cursor = app_frame(&mut app, &ctx, vec![egui::Event::ModifiersChanged(alt), egui::Event::PointerMoved(drop)]);
    assert_eq!(cursor, egui::CursorIcon::Copy, "Alt shows a copy");
    let up = egui::Event::PointerButton { pos: drop, button: egui::PointerButton::Primary, pressed: false, modifiers: alt };
    app_frame(&mut app, &ctx, vec![up, egui::Event::ModifiersChanged(egui::Modifiers::NONE)]);
    app_frame(&mut app, &ctx, vec![]);
    assert_eq!(crate::doc_windows::current(&app), Some(other));
    assert_eq!(objects(&app, 0), 2, "the square was copied, not moved");
}

/// A drag into another view of its document that has shown a copy, with Alt let go before the release, drops a copy
/// there with Alt-Drag Keeps the Copy When Alt Is Released First on, and moves the art with it off. The copy showed on
/// the canvas before the art first left it, on the canvas after the art came back, or only over the other view, the
/// first or the second time the art went there. The cursor over the other view shows which. The next drag without Alt
/// moves the art.
#[test]
fn a_copy_carried_into_another_view_is_kept_with_the_preference_on() {
    #[derive(Clone, Copy, Debug)]
    enum Shown {
        BeforeLeaving,
        AfterComingBack,
        OverTheOtherView,
        OverTheOtherViewAgain,
    }
    let cases = [Shown::BeforeLeaving, Shown::AfterComingBack, Shown::OverTheOtherView, Shown::OverTheOtherViewAgain];
    for (keeps, shown) in [false, true].into_iter().flat_map(|keeps| cases.map(|shown| (keeps, shown))) {
        let what = format!("keeps: {keeps}, shown: {shown:?}");
        let (mut app, ctx) = tiled_pair();
        app.run("prefs.set", json!({"key": "altDragKeepsCopy", "value": keeps})).unwrap();
        app.run("window.newWindow", json!({})).unwrap();
        app.run("window.arrange.tile", json!({})).unwrap();
        app_frame(&mut app, &ctx, vec![]);
        app_frame(&mut app, &ctx, vec![]);
        let current = crate::doc_windows::current(&app).unwrap();
        let other = app.pane_rects().iter().map(|(w, _)| *w).find(|w| w.0 == 0 && *w != current).unwrap();
        let undo = app.session.documents()[0].history.undo.len();
        grab(&mut app, &ctx, Point::new(100.0, 100.0));
        let near = app.canvas_view().unwrap().to_screen(Point::new(130.0, 110.0));
        let (over, _) = in_pane(&app, &ctx, other, Point::new(200.0, 150.0));
        let to = |at, modifiers| vec![egui::Event::ModifiersChanged(modifiers), egui::Event::PointerMoved(at)];
        let (none, alt) = (egui::Modifiers::NONE, egui::Modifiers::ALT);
        if !matches!(shown, Shown::BeforeLeaving) {
            assert_eq!(app_frame(&mut app, &ctx, to(over, none)), egui::CursorIcon::Move, "{what}: no copy yet");
        }
        if matches!(shown, Shown::OverTheOtherViewAgain) {
            app_frame(&mut app, &ctx, to(near, none));
            assert_eq!(objects(&app, 0), 1, "{what}: the move goes on");
        }
        if matches!(shown, Shown::OverTheOtherView | Shown::OverTheOtherViewAgain) {
            assert_eq!(app_frame(&mut app, &ctx, to(over + vec2(4.0, 0.0), alt)), egui::CursorIcon::Copy, "{what}");
        } else {
            app_frame(&mut app, &ctx, to(near, alt));
            assert_eq!(objects(&app, 0), 2, "{what}: the copy shows on the canvas");
        }
        let (drop, _) = in_pane(&app, &ctx, other, Point::new(250.0, 200.0));
        let cursor = app_frame(&mut app, &ctx, to(drop, none));
        assert_eq!(cursor, if keeps { egui::CursorIcon::Copy } else { egui::CursorIcon::Move }, "{what}");
        app_frame(&mut app, &ctx, vec![button(drop, false)]);
        app_frame(&mut app, &ctx, vec![]);
        assert_eq!(crate::doc_windows::current(&app), Some(other), "{what}");
        assert_eq!(objects(&app, 0), if keeps { 2 } else { 1 }, "{what}");
        let placed = selected_bounds(&app);
        assert!((placed.center().x - 250.0).abs() < 0.01 && (placed.center().y - 200.0).abs() < 0.01, "{what}: {placed:?}");
        assert_eq!(app.session.documents()[0].history.undo.len(), undo + 1, "{what}: one undo step");
        // The other view is the current window now: the next drag goes back into the first.
        app_frame(&mut app, &ctx, vec![]);
        grab(&mut app, &ctx, Point::new(250.0, 200.0));
        let (back, _) = in_pane(&app, &ctx, current, Point::new(300.0, 220.0));
        assert_eq!(app_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(back)]), egui::CursorIcon::Move, "{what}: the next drag");
        app_frame(&mut app, &ctx, vec![button(back, false)]);
        app_frame(&mut app, &ctx, vec![]);
        assert_eq!(objects(&app, 0), if keeps { 2 } else { 1 }, "{what}: the next drag copies nothing");
    }
}

/// Art that showed a copy over another view of its document, and came back to its own canvas with Alt let go, is
/// copied there with Alt-Drag Keeps the Copy When Alt Is Released First on, and moved with it off.
#[test]
fn a_copy_shown_over_another_view_is_kept_back_on_the_canvas_with_the_preference_on() {
    for keeps in [false, true] {
        let (mut app, ctx) = tiled_pair();
        app.run("prefs.set", json!({"key": "altDragKeepsCopy", "value": keeps})).unwrap();
        app.run("window.newWindow", json!({})).unwrap();
        app.run("window.arrange.tile", json!({})).unwrap();
        app_frame(&mut app, &ctx, vec![]);
        app_frame(&mut app, &ctx, vec![]);
        let current = crate::doc_windows::current(&app).unwrap();
        let other = app.pane_rects().iter().map(|(w, _)| *w).find(|w| w.0 == 0 && *w != current).unwrap();
        let undo = app.session.documents()[0].history.undo.len();
        grab(&mut app, &ctx, Point::new(100.0, 100.0));
        let near = app.canvas_view().unwrap().to_screen(Point::new(130.0, 110.0));
        let (over, _) = in_pane(&app, &ctx, other, Point::new(200.0, 150.0));
        let alt = vec![egui::Event::ModifiersChanged(egui::Modifiers::ALT), egui::Event::PointerMoved(over)];
        assert_eq!(app_frame(&mut app, &ctx, alt), egui::CursorIcon::Copy, "keeps: {keeps}");
        app_frame(&mut app, &ctx, vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE), egui::Event::PointerMoved(near)]);
        // The canvas takes the move back once the other view no longer takes the art.
        app_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(near + vec2(1.0, 0.0))]);
        app_frame(&mut app, &ctx, vec![button(near + vec2(1.0, 0.0), false)]);
        app_frame(&mut app, &ctx, vec![]);
        assert_eq!(objects(&app, 0), if keeps { 2 } else { 1 }, "keeps: {keeps}");
        assert_eq!(app.session.documents()[0].history.undo.len(), undo + 1, "keeps: {keeps}: one undo step");
    }
}

/// Where `out` shows the titles of the documents' tabs, from left to right.
fn tab_titles(app: &VectorcraftApp, out: &egui::FullOutput) -> Vec<egui::Rect> {
    // A tab's title starts with its document's name (an inactive tab shows the name alone).
    let names: Vec<String> = app.session.documents().iter().map(|d| d.title()).collect();
    let mut titles: Vec<_> = crate::tests_labels::text_shapes(out)
        .into_iter()
        .filter(|(t, _)| names.iter().any(|n| t.galley.text().starts_with(n.as_str())))
        .map(|(t, transform)| transform * egui::Rect::from_min_size(t.pos, t.galley.size()))
        .collect();
    titles.sort_by(|a, b| a.left().total_cmp(&b.left()));
    titles
}

/// Backquote pressed once art is carried over another document's tab keeps the source document current, where the
/// move of the patterns goes on, also when it goes down in the frame that would show the tab's document.
#[test]
fn a_pattern_move_over_a_tab_does_not_show_its_document() {
    for in_the_last_frame in [false, true] {
        let (mut app, ctx) = tiled_pair();
        timed_frame(&mut app, &ctx, Some(0.0), vec![]);
        let out = timed_frame(&mut app, &ctx, Some(0.01), vec![]);
        let tabs = tab_titles(&app, &out);
        assert_eq!(tabs.len(), 2);
        let p = app.canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
        timed_frame(&mut app, &ctx, Some(0.05), vec![egui::Event::PointerMoved(p), button(p, true)]);
        timed_frame(&mut app, &ctx, Some(0.1), vec![egui::Event::PointerMoved(p + vec2(20.0, 10.0))]);
        timed_frame(&mut app, &ctx, Some(0.2), vec![egui::Event::PointerMoved(tabs[1].center())]);
        let key = egui::Event::Key { key: egui::Key::Backtick, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        let (early, late) = if in_the_last_frame { (vec![], vec![key]) } else { (vec![key], vec![]) };
        timed_frame(&mut app, &ctx, Some(0.25), early);
        // Art alone would show the tab's document after this rest.
        timed_frame(&mut app, &ctx, Some(0.3 + craft::ui::contract::tooltip::DELAY), late);
        timed_frame(&mut app, &ctx, Some(1.0), vec![]);
        assert_eq!(app.session.active_index(), Some(0), "the source stays the current document: {in_the_last_frame}");
        assert!(app.session.in_interaction(), "the move of the patterns goes on: {in_the_last_frame}");
    }
}

#[test]
fn art_carried_through_a_tab_drops_into_a_third_documents_pane() {
    let (mut app, ctx) = tiled_pair();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("window.arrange.tile", json!({})).unwrap();
    let source = app.session.documents()[0].doc.clone();
    let third = app.session.documents()[2].doc.clone();
    timed_frame(&mut app, &ctx, Some(0.0), vec![]);
    let out = timed_frame(&mut app, &ctx, Some(0.01), vec![]);
    let tabs = tab_titles(&app, &out);
    assert_eq!(tabs.len(), 3);
    let p = app.canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
    timed_frame(&mut app, &ctx, Some(0.05), vec![egui::Event::PointerMoved(p), button(p, true)]);
    timed_frame(&mut app, &ctx, Some(0.1), vec![egui::Event::PointerMoved(p + vec2(20.0, 10.0))]);
    timed_frame(&mut app, &ctx, Some(0.2), vec![egui::Event::PointerMoved(tabs[2].center())]);
    timed_frame(&mut app, &ctx, Some(0.25), vec![]);
    // A tab under a drag becomes current after the pointer rests the tooltip delay (cv.F23).
    timed_frame(&mut app, &ctx, Some(0.3 + craft::ui::contract::tooltip::DELAY), vec![]);
    assert_eq!(app.session.active_index(), Some(2), "holding the art over the third tab makes that document current");
    timed_frame(&mut app, &ctx, Some(1.0), vec![]);
    let (drop, _) = in_pane(&app, &ctx, (1, 1), Point::new(150.0, 100.0));
    timed_frame(&mut app, &ctx, Some(1.05), vec![egui::Event::PointerMoved(drop)]);
    timed_frame(&mut app, &ctx, Some(1.15), vec![button(drop, false)]);
    timed_frame(&mut app, &ctx, Some(1.25), vec![]);
    assert_eq!(app.session.active_index(), Some(1), "the pane's document is the current one");
    assert_eq!(objects(&app, 1), 2, "the copy joins the second document's square");
    let placed = selected_bounds(&app);
    assert!((placed.center().x - 150.0).abs() < 0.01 && (placed.center().y - 100.0).abs() < 0.01, "{placed:?}");
    assert_eq!(app.session.documents()[0].doc, source);
    assert_eq!(app.session.documents()[2].doc, third, "the document the tab showed is untouched");
}

#[test]
fn arrange_items_follow_the_open_documents() {
    let mut app = app_with(0);
    let items = |app: &VectorcraftApp| (enabled(app, "window.arrange.tile"), enabled(app, "window.arrange.consolidateAllWindows"));
    assert_eq!(items(&app), (false, false), "no document");
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    assert_eq!(items(&app), (false, false), "one document");
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    assert_eq!(items(&app), (true, false), "two documents under their tabs");
    app.run("window.arrange.tile", json!({})).unwrap();
    assert_eq!(items(&app), (true, true), "tiled");
    app.run("window.arrange.consolidateAllWindows", json!({})).unwrap();
    assert_eq!(items(&app), (true, false), "consolidated");
    app.run("window.arrange.tile", json!({})).unwrap();
    app.run("file.close", json!({})).unwrap();
    app.run("file.close", json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    assert_eq!(items(&app), (false, false), "every document closed");
    assert!(!app.ui.tiled);
}

#[test]
fn tile_with_one_document_leaves_the_next_one_under_its_tab() {
    let mut app = app_with(1);
    let ctx = crate::testing::ui_context();
    assert_eq!(app.run("window.arrange.tile", json!({})).unwrap(), json!({"tiled": false, "panes": 1, "layout": "grid"}));
    assert!(!app.ui.tiled);
    assert!(!enabled(&app, "window.arrange.consolidateAllWindows"));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    frame(&mut app, &ctx, vec![]);
    assert!(panes(&app).0.is_empty(), "the second document opens under its tab");
}

/// A pane draws its document through its own view's Outline or Preview: the white pasteboard and the registration points
/// of symbol instances show in the window whose view is in Outline, and only there.
#[test]
fn outline_view_marks_only_the_window_it_is_on_in() {
    let mut app = app_with(2);
    for i in 0..2 {
        app.run("document.activate", json!({"index": i})).unwrap();
        app.run("shape.rectangle", json!({"x": 100, "y": 50, "width": 80, "height": 40})).unwrap();
        app.run("symbol.new", json!({"name": "Corner", "registration": 0})).unwrap();
        app.run("select.none", json!({})).unwrap();
    }
    app.run("window.arrange.tile", json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    for outline in 0..2 {
        app.run("document.activate", json!({"index": outline})).unwrap();
        app.run("view.outline", json!({})).unwrap();
        for current in 0..2 {
            app.run("document.activate", json!({"index": current})).unwrap();
            let shapes = rested(&mut app, &ctx);
            for window in 0..2 {
                let view = pane_view(&app, (window, 1));
                let (point, corner) = (view.to_screen(Point::new(100.0, 50.0)), view.rect.min + vec2(2.0, 2.0));
                let arms = shapes.iter().filter(|shape| match shape {
                    Shape::LineSegment { points: [a, b], .. } => (*a + (*b - *a) / 2.0 - point).length() < 0.1 && (*b - *a).length() < 5.0,
                    _ => false,
                });
                let white = shapes.iter().any(|shape| {
                    let fill = match shape {
                        Shape::Path(p) => p.fill,
                        Shape::Rect(r) => r.fill,
                        Shape::Mesh(m) if m.texture_id == egui::TextureId::default() => m.vertices.first().map_or(Color32::TRANSPARENT, |v| v.color),
                        _ => return false,
                    };
                    fill == Color32::WHITE && shape.visual_bounding_rect().contains(corner)
                });
                let expected = if window == outline { (2, true) } else { (0, false) };
                assert_eq!((arms.count(), white), expected, "Outline in window {outline}, document {current} current: window {window}");
            }
        }
        app.run("document.activate", json!({"index": outline})).unwrap();
        app.run("view.outline", json!({})).unwrap();
    }
}

#[test]
fn opening_a_document_while_tiled_fits_each_document_to_its_new_pane() {
    let mut app = app_with(2);
    let ctx = crate::testing::ui_context();
    app.run("window.arrange.tile", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let side_by_side = app.views[0].zoom;
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    let v = app.views[0];
    assert!(fits(&app, (0, 1)), "fitted to its new pane: {v:?}");
    assert_ne!(v.zoom, side_by_side, "the pane changed size");
}

#[test]
fn a_resized_window_fits_the_tiled_documents_again_unless_one_was_zoomed() {
    let mut app = app_with(3);
    let ctx = crate::testing::ui_context();
    app.run("window.arrange.tile", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    app.views[1].zoom *= 2.0;
    let zoomed = app.views[1];
    let smaller = vec2(900.0, 600.0);
    frame_in(&mut app, &ctx, vec![], smaller);
    frame_in(&mut app, &ctx, vec![], smaller);
    frame_in(&mut app, &ctx, vec![], smaller);
    for i in [0, 2] {
        assert!(fits(&app, (i, 1)), "document {i} fits its smaller pane: {:?}", app.views[i]);
    }
    assert_eq!(app.views[1].zoom, zoomed.zoom, "the zoomed document keeps its zoom");
}

/// A pane zooms in the range of its own document, whichever document is current. Beside a standard document, a
/// 30,000 pt wide one fits its pane below the least zoom of the standard one, and the wheel takes each of the two
/// down to its own least zoom.
#[test]
fn a_large_document_in_a_pane_zooms_out_to_its_own_least_zoom() {
    let mut app = app_with(0);
    app.session.prefs.zoom_with_mouse_wheel = true;
    app.session.prefs.animated_zoom = false;
    app.session.prefs.display_print_size = false;
    app.run("file.new", json!({"width": 30_000, "height": 20_000})).unwrap();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("window.arrange.tile", json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    assert_eq!((panes(&app).0, app.session.active_index()), (vec![0, 1], Some(1)));
    let percent = |app: &VectorcraftApp, document: usize| crate::state::zoom_display_percent(app.views[document].zoom, None);
    let least_percent = |document: usize| {
        let doc = &app.session.documents()[document].doc;
        let canvas = doc.canvas;
        let large = !canvas.is_infinite() && doc.is_large_canvas();
        crate::state::zoom_display_percent(canvas.zoom_range_for(large).0, None)
    };
    let [large, standard] = [0, 1].map(least_percent);
    let fitted = percent(&app, 0);
    assert!(large < fitted && fitted < standard, "the large document fits its pane at {fitted}%");
    for (document, least) in [(0, large), (1, standard)] {
        let over = app.views[document].rect.center();
        // A turn of the wheel stays with the pane it began over until the wheel rests.
        let later = ctx.input(|i| i.time) + craft::behavior::GESTURE_GAP * 2.0;
        timed_frame(&mut app, &ctx, Some(later), vec![egui::Event::PointerMoved(over)]);
        for _ in 0..20 {
            let wheel = egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: vec2(0.0, -5.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
                source: egui::MouseWheelSource::Wheel,
            };
            frame(&mut app, &ctx, vec![wheel]);
        }
        let shown = percent(&app, document);
        assert!((shown - least).abs() < 0.001, "document {document} is at {shown}%");
    }
}

/// A turn asked for before the first fit turns the view the fit gives inside the rulers, and that view counts as
/// fitted: the first reading of the display's density keeps its zoom.
#[test]
fn a_turn_asked_for_before_the_fit_turns_the_fitted_view() {
    let shown = |turn: bool| {
        let mut app = app_with(1);
        app.run("prefs.set", json!({"key": "displayPrintSize", "value": true})).unwrap();
        app.ui.view.rulers = true;
        app.sync_views();
        app.views[0].fitted = false;
        app.views[0].request = turn.then_some((craft::ui::canvas::ViewRequest::Command(craft::ui::canvas::ViewCommands::RotateClockwise), None));
        frame(&mut app, &crate::testing::ui_context(), vec![]);
        app
    };
    let fitted = shown(false).views[0];
    let mut app = shown(true);
    let turned = app.views[0];
    assert!(fitted.rotation == 0.0 && turned.rotation != 0.0, "the view turned by {}°", turned.rotation);
    assert!((turned.zoom - fitted.zoom).abs() < 1e-6, "the zoom that fits inside the rulers: {} and {}", turned.zoom, fitted.zoom);
    assert!(app.set_screen_ppi(Some(127.0)));
    assert_eq!(app.views[0].zoom, turned.zoom, "the display's first reading keeps a fitted view's zoom");
}
