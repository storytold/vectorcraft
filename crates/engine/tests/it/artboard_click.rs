//! Artboard clicks fit the object without changing its art or selection, and are one undo step.
//! A click on art whose bounds an artboard already has selects that artboard instead, at any zoom.
//! The second click of a double-click on an object does not fit another artboard, and that
//! double-click does not open Artboard Options. Empty artboard space still does.

use craft_geom::Rect;
use serde_json::json;
use vectorcraft_doc::NodeId;
use vectorcraft_engine::{Session, UiRequest, ViewInfo};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

fn fixture(x: f64, y: f64) -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 500, "height": 500})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": 100, "height": 60})).unwrap()["id"].as_u64().unwrap();
    s.execute("stroke.set", &json!({"weight": 10})).unwrap();
    s.select_tool("artboard", ViewInfo::default()).unwrap();
    (s, NodeId(id))
}

fn pointer(s: &mut Session, kind: PointerKind, x: f64, y: f64) {
    s.pointer(&PointerEvent::new(kind, x, y), ViewInfo::default()).unwrap();
}

fn pointer_reqs(s: &mut Session, kind: PointerKind, x: f64, y: f64) -> Vec<UiRequest> {
    s.pointer(&PointerEvent::new(kind, x, y), ViewInfo::default()).unwrap()
}

fn is_dialog(r: &UiRequest) -> bool {
    matches!(r, UiRequest::Dialog(_, _))
}

/// The two clicks of a double-click, then the double-click. `suppress` is what the canvas does on
/// the second release, so that click does not fit a second artboard.
fn double_click(s: &mut Session, x: f64, y: f64, suppress: bool) -> Vec<UiRequest> {
    pointer(s, PointerKind::Down, x, y);
    pointer(s, PointerKind::Up, x, y);
    pointer(s, PointerKind::Down, x, y);
    if suppress {
        s.set_tool_option("suppressFitClick", &json!(true));
    }
    pointer(s, PointerKind::Up, x, y);
    pointer_reqs(s, PointerKind::DoubleClick, x, y)
}

#[test]
fn clicks_inside_and_outside_an_artboard_fit_the_visible_object_in_one_undo_step() {
    for (x, y) in [(100.0, 100.0), (650.0, 700.0)] {
        let (mut s, id) = fixture(x, y);
        let before = s.doc().unwrap().doc.clone();
        let sel = s.doc().unwrap().selection.clone();
        let history = s.doc().unwrap().history.undo.len();
        let at = (x + 40.0, y + 25.0);
        pointer(&mut s, PointerKind::Down, at.0, at.1);
        assert_eq!(s.doc().unwrap().doc.artboards.len(), 1, "a press alone does not edit the document");
        pointer(&mut s, PointerKind::Drag, at.0 + 1.0, at.1);
        pointer(&mut s, PointerKind::Up, at.0 + 1.0, at.1);
        let st = s.doc().unwrap();
        assert_eq!(st.doc.artboards.len(), 2);
        let rect = Rect::new(x - 5.0, y - 5.0, x + 105.0, y + 65.0);
        assert_eq!(st.doc.artboards[1].rect, rect, "includes the visible stroke, like Fit to Selected Art");
        assert_eq!(st.doc.bounds_of(&[id], true), Some(rect));
        assert_eq!(json!(st.doc.layers), json!(before.layers));
        assert_eq!(json!(st.selection), json!(sel));
        assert_eq!(st.history.undo.len(), history + 1);
        assert_eq!(s.tool_options()["active"], 1);
        pointer(&mut s, PointerKind::Up, at.0, at.1);
        assert_eq!(s.doc().unwrap().doc.artboards.len(), 2, "one release creates once");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(json!(s.doc().unwrap().doc), json!(before));
        assert_eq!(json!(s.doc().unwrap().selection), json!(sel));
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.artboards[1].rect, rect);
    }
}

/// Beside and on the artboard's edge, away from its handles, a click on an object still fits it and
/// opens no dialog. A drag from the same place resizes the artboard in one undo step, and one that
/// ends where it began records none.
#[test]
fn an_object_across_an_artboards_edge_is_fitted_by_a_click_and_a_drag_there_resizes() {
    for x in [498.0, 502.0] {
        let (mut s, id) = fixture(450.0, 100.0);
        let before = s.doc().unwrap().doc.artboards[0].rect;
        let history = s.doc().unwrap().history.undo.len();
        for (to, steps) in [(x, 0), (x + 60.0, 1)] {
            pointer(&mut s, PointerKind::Down, x, 130.0);
            pointer(&mut s, PointerKind::Drag, x + 60.0, 130.0);
            pointer(&mut s, PointerKind::Drag, to, 130.0);
            pointer(&mut s, PointerKind::Up, to, 130.0);
            assert_eq!(s.doc().unwrap().history.undo.len(), history + steps, "dragged from {x} to {to}");
        }
        assert_eq!(s.doc().unwrap().doc.artboards.len(), 1);
        assert!(s.doc().unwrap().doc.artboards[0].rect.x1 > before.x1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.artboards[0].rect, before);

        let requests = double_click(&mut s, x, 130.0, true);
        let st = s.doc().unwrap();
        assert_eq!(st.doc.artboards.len(), 2);
        assert_eq!(Some(st.doc.artboards[1].rect), st.doc.bounds_of(&[id], true));
        assert!(!requests.iter().any(is_dialog));
    }
}

#[test]
fn the_topmost_group_is_fitted_instead_of_the_selection_or_its_clicked_child() {
    let (mut s, bottom) = fixture(100.0, 100.0);
    let a = s.execute("shape.rectangle", &json!({"x": 120, "y": 110, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 250, "y": 120, "width": 40, "height": 60})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let group = s.doc().unwrap().selection.objects[0];
    let expected = s.doc().unwrap().doc.bounds_of(&[group], true).unwrap();
    s.execute("select.set", &json!({"ids": [bottom.0]})).unwrap();
    let layers = json!(s.doc().unwrap().doc.layers);
    pointer(&mut s, PointerKind::Down, 135.0, 125.0);
    pointer(&mut s, PointerKind::Up, 135.0, 125.0);
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 2);
    assert_eq!(s.doc().unwrap().doc.artboards[1].rect, expected);
    assert_eq!(s.doc().unwrap().selection.objects, vec![bottom]);
    assert_eq!(json!(s.doc().unwrap().doc.layers), layers);
}

#[test]
fn cancelled_clicks_do_not_create_an_artboard_or_leak_into_the_next_gesture() {
    for switch in [false, true] {
        let (mut s, _) = fixture(100.0, 100.0);
        let before = s.doc().unwrap().doc.clone();
        let history = s.doc().unwrap().history.undo.len();
        pointer(&mut s, PointerKind::Down, 140.0, 125.0);
        if switch {
            s.select_tool("selection", ViewInfo::default()).unwrap();
            s.select_tool("artboard", ViewInfo::default()).unwrap();
        } else {
            s.tool_key(ToolKey::Escape, Mods::default(), ViewInfo::default()).unwrap();
            s.select_tool("artboard", ViewInfo::default()).unwrap();
        }
        pointer(&mut s, PointerKind::Up, 140.0, 125.0);
        assert_eq!(json!(s.doc().unwrap().doc), json!(before));
        assert_eq!(s.doc().unwrap().history.undo.len(), history);
        pointer(&mut s, PointerKind::Down, 300.0, 300.0);
        pointer(&mut s, PointerKind::Up, 300.0, 300.0);
        assert_eq!(s.doc().unwrap().doc.artboards.len(), 1, "empty clicks do not use a stale object");
        pointer(&mut s, PointerKind::Down, 140.0, 125.0);
        pointer(&mut s, PointerKind::Up, 140.0, 125.0);
        assert_eq!(s.doc().unwrap().doc.artboards.len(), 2);
    }
}

#[test]
fn locked_hidden_modifier_handle_and_drag_gestures_keep_their_existing_meaning() {
    for command in ["object.lock", "object.hide"] {
        let (mut s, _) = fixture(100.0, 100.0);
        s.execute(command, &json!({})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        let history = s.doc().unwrap().history.undo.len();
        pointer(&mut s, PointerKind::Down, 140.0, 125.0);
        pointer(&mut s, PointerKind::Up, 140.0, 125.0);
        assert_eq!(json!(s.doc().unwrap().doc), json!(before));
        assert_eq!(s.doc().unwrap().history.undo.len(), history);
    }
    for mods in [Mods { shift: true, ..Default::default() }, Mods { alt: true, ..Default::default() }, Mods { cmd: true, ..Default::default() }] {
        let (mut s, _) = fixture(100.0, 100.0);
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, 140.0, 125.0).with_mods(mods), ViewInfo::default()).unwrap();
        }
        assert_eq!(s.doc().unwrap().doc.artboards.len(), 1);
    }
    let (mut s, _) = fixture(0.0, 0.0);
    pointer(&mut s, PointerKind::Down, 0.0, 0.0);
    pointer(&mut s, PointerKind::Up, 0.0, 0.0);
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 1, "an artboard handle wins over art beneath it");
    for (x, y) in [(100.0, 100.0), (650.0, 700.0)] {
        let (mut s, _) = fixture(x, y);
        pointer(&mut s, PointerKind::Down, x + 40.0, y + 25.0);
        pointer(&mut s, PointerKind::Drag, x + 80.0, y + 50.0);
        pointer(&mut s, PointerKind::Drag, x + 40.0, y + 25.0);
        pointer(&mut s, PointerKind::Up, x + 40.0, y + 25.0);
        assert_eq!(s.doc().unwrap().doc.artboards.len(), 1, "a drag returning to its start does not become an object click");
    }
}

#[test]
fn a_second_single_click_on_the_same_object_selects_the_artboard_it_fitted() {
    let (mut s, _) = fixture(100.0, 100.0);
    pointer(&mut s, PointerKind::Down, 140.0, 125.0);
    pointer(&mut s, PointerKind::Up, 140.0, 125.0);
    s.set_tool_option("active", &json!(0));
    pointer(&mut s, PointerKind::Down, 140.0, 125.0);
    pointer(&mut s, PointerKind::Up, 140.0, 125.0);
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 2, "no second artboard on top of the fitted one");
    assert_eq!(s.tool_options()["active"], 1, "the click selects the artboard that has the object's bounds");
}

/// Artboard 2 at (600, 0)–(1100, 500) holds a group whose bounds are the artboard's own: 10 pt
/// squares in its opposite corners and its middle, as an opened PDF page's art fills its page.
fn page_filling_art() -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 500, "height": 500})).unwrap();
    s.execute("artboard.new", &json!({"x": 600.0, "y": 0.0, "width": 500.0, "height": 500.0})).unwrap();
    let mut ids = vec![];
    for (x, y) in [(600.0, 0.0), (845.0, 245.0), (1090.0, 490.0)] {
        ids.push(s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap());
    }
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let group = s.doc().unwrap().selection.objects[0];
    s.execute("select.none", &json!({})).unwrap();
    s.select_tool("artboard", ViewInfo::default()).unwrap();
    s.set_tool_option("active", &json!(0));
    (s, group)
}

#[test]
fn a_press_near_art_that_fills_an_artboard_moves_that_artboard_at_any_zoom() {
    let board = Rect::new(600.0, 0.0, 1100.0, 500.0);
    // 10 pt right of the middle square, far from the artboard's handles: within the pick tolerance
    // at 14% zoom, not at 100%.
    let (x, y) = (865.0, 250.0);
    for zoom in [1.0, 0.14] {
        let (mut s, group) = page_filling_art();
        assert_eq!(s.doc().unwrap().doc.bounds_of(&[group], true), Some(board));
        let view = ViewInfo { zoom, ..ViewInfo::default() };
        let at = |kind, x, y| PointerEvent::new(kind, x, y);
        let history = s.doc().unwrap().history.undo.len();
        s.pointer(&at(PointerKind::Down, x, y), view).unwrap();
        s.pointer(&at(PointerKind::Up, x, y), view).unwrap();
        assert_eq!(s.doc().unwrap().doc.artboards.len(), 2, "zoom {zoom}: a click adds no artboard on top of artboard 2");
        assert_eq!(s.doc().unwrap().history.undo.len(), history, "zoom {zoom}");
        assert_eq!(s.tool_options()["active"], 1, "zoom {zoom}: the click selects artboard 2");
        s.pointer(&at(PointerKind::Down, x, y), view).unwrap();
        s.pointer(&at(PointerKind::Drag, x + 200.0, y), view).unwrap();
        s.pointer(&at(PointerKind::Up, x + 200.0, y), view).unwrap();
        let st = s.doc().unwrap();
        let rects: Vec<_> = st.doc.artboards.iter().map(|a| a.rect).collect();
        assert_eq!(rects, vec![Rect::new(0.0, 0.0, 500.0, 500.0), Rect::new(800.0, 0.0, 1300.0, 500.0)], "zoom {zoom}");
        assert_eq!(st.doc.bounds_of(&[group], true), Some(Rect::new(800.0, 0.0, 1300.0, 500.0)), "zoom {zoom}: the art moves with it");
    }
}

/// Art that fills an artboard but for the shadow that reaches past its edge: a click selects that
/// artboard. Elsewhere a click fits a new artboard to the art with its shadow.
#[test]
fn a_press_on_art_with_a_shadow_takes_the_artboard_it_fills() {
    let filled = Rect::new(95.0, 95.0, 205.0, 165.0);
    for fills in [true, false] {
        let (mut s, id) = fixture(100.0, 100.0);
        let shadow = json!({"x": 30, "y": 0, "blur": 0});
        s.execute("effect.apply", &json!({"ids": [id.0], "effect": "stylize.dropShadow", "params": shadow})).unwrap();
        assert_eq!(s.doc().unwrap().doc.bounds_of(&[id], true), Some(filled));
        if fills {
            s.execute("artboard.new", &json!({"x": filled.x0, "y": filled.y0, "width": filled.width(), "height": filled.height()})).unwrap();
        }
        s.set_tool_option("active", &json!(0));
        pointer(&mut s, PointerKind::Down, 140.0, 125.0);
        pointer(&mut s, PointerKind::Up, 140.0, 125.0);
        let boards = &s.doc().unwrap().doc.artboards;
        assert_eq!(boards.len(), 2, "filled: {fills}");
        if fills {
            assert_eq!(boards[1].rect, filled);
        } else {
            // The object and its shadow, 30 pt to the right.
            let (b, art) = (boards[1].rect.inflate(1e-6, 1e-6), filled.union(filled + craft_geom::Vec2::new(30.0, 0.0)));
            assert!(b.x0 <= art.x0 && b.y0 <= art.y0 && b.x1 >= art.x1 && b.y1 >= art.y1, "the shadow counts: {:?}", boards[1].rect);
        }
        assert_eq!(s.tool_options()["active"], 1, "filled: {fills}");
    }
}

/// An artboard fitted to art with its shadow and one that the art fills without it both match a
/// click on the art: the click selects the one on top.
#[test]
fn a_press_on_art_with_a_shadow_takes_the_topmost_artboard_that_matches() {
    let filled = Rect::new(95.0, 95.0, 205.0, 165.0);
    for filled_on_top in [true, false] {
        let (mut s, id) = fixture(100.0, 100.0);
        let shadow = json!({"x": 30, "y": 0, "blur": 0});
        s.execute("effect.apply", &json!({"ids": [id.0], "effect": "stylize.dropShadow", "params": shadow})).unwrap();
        let add_filled = |s: &mut Session| {
            let board = json!({"x": filled.x0, "y": filled.y0, "width": filled.width(), "height": filled.height()});
            s.execute("artboard.new", &board).unwrap();
        };
        if !filled_on_top {
            add_filled(&mut s);
        }
        s.execute("artboard.new", &json!({"x": 700, "y": 700, "width": 50, "height": 50})).unwrap();
        let fitted = s.doc().unwrap().doc.artboards.len() - 1;
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("artboard.fitToSelection", &json!({"index": fitted})).unwrap();
        assert_ne!(s.doc().unwrap().doc.artboards[fitted].rect, filled);
        if filled_on_top {
            add_filled(&mut s);
        }
        s.set_tool_option("active", &json!(0));
        pointer(&mut s, PointerKind::Down, 140.0, 125.0);
        pointer(&mut s, PointerKind::Up, 140.0, 125.0);
        assert_eq!(s.doc().unwrap().doc.artboards.len(), 3, "filled on top: {filled_on_top}");
        assert_eq!(s.tool_options()["active"], 2, "filled on top: {filled_on_top}");
    }
}

#[test]
fn a_press_on_art_that_fills_an_artboard_takes_that_artboard_under_a_later_overlapping_one() {
    let overlap = Rect::new(800.0, 200.0, 1000.0, 400.0);
    for (zoom, locked) in [(1.0, false), (0.14, false), (1.0, true), (0.14, true)] {
        let (mut s, group) = page_filling_art();
        s.execute("artboard.new", &json!({"x": overlap.x0, "y": overlap.y0, "width": overlap.width(), "height": overlap.height()})).unwrap();
        s.execute("artboard.setProps", &json!({"index": 1, "locked": locked})).unwrap();
        s.set_tool_option("active", &json!(0));
        let view = ViewInfo { zoom, ..ViewInfo::default() };
        let at = |kind, x, y| PointerEvent::new(kind, x, y);
        // On the middle square, inside both artboard 2 and the later artboard 3.
        let (x, y) = (850.0, 250.0);
        let before = json!(s.doc().unwrap().doc);
        let history = s.doc().unwrap().history.undo.len();
        s.pointer(&at(PointerKind::Down, x, y), view).unwrap();
        s.pointer(&at(PointerKind::Up, x, y), view).unwrap();
        assert_eq!(s.doc().unwrap().doc.artboards.len(), 3, "zoom {zoom}");
        assert_eq!(s.tool_options()["active"], 1, "zoom {zoom}: the click selects artboard 2, whose bounds the art has");
        s.pointer(&at(PointerKind::Down, x, y), view).unwrap();
        s.pointer(&at(PointerKind::Drag, x, y + 600.0), view).unwrap();
        s.pointer(&at(PointerKind::Up, x, y + 600.0), view).unwrap();
        let st = s.doc().unwrap();
        if locked {
            assert_eq!(json!(st.doc), before, "zoom {zoom}: neither the locked board nor the overlapping board moves");
            assert_eq!(st.history.undo.len(), history, "zoom {zoom}: no edit was recorded");
            continue;
        }
        assert_eq!(st.doc.artboards[1].rect, Rect::new(600.0, 600.0, 1100.0, 1100.0), "zoom {zoom}: artboard 2 moves");
        assert_eq!(st.doc.artboards[2].rect, overlap, "zoom {zoom}: artboard 3 stays");
        assert_eq!(st.doc.bounds_of(&[group], true), Some(Rect::new(600.0, 600.0, 1100.0, 1100.0)), "zoom {zoom}");
    }
}

#[test]
fn a_double_click_on_an_object_fits_once_and_skips_options() {
    let (mut s, id) = fixture(100.0, 100.0);
    s.execute("artboard.new", &json!({"x": 2000.0, "y": 0.0, "width": 80.0, "height": 40.0, "name": "Far"})).unwrap();
    s.execute("artboard.new", &json!({"x": 205.0, "y": 95.0, "width": 40.0, "height": 40.0, "name": "Touch"})).unwrap();
    s.execute("artboard.new", &json!({"x": 180.0, "y": 150.0, "width": 40.0, "height": 40.0, "name": "Overlap"})).unwrap();
    let before: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let layers = json!(s.doc().unwrap().doc.layers);
    let sel = s.doc().unwrap().selection.clone();
    let history = s.doc().unwrap().history.undo.len();
    let reqs = double_click(&mut s, 140.0, 125.0, true);
    assert!(reqs.iter().all(|r| !is_dialog(r)), "no Artboard Options on the object, {reqs:?}");
    let st = s.doc().unwrap();
    let fitted = Rect::new(95.0, 95.0, 205.0, 165.0);
    let rects: Vec<_> = st.doc.artboards.iter().map(|a| a.rect).collect();
    assert_eq!(rects.iter().filter(|r| **r == fitted).count(), 1, "the second click does not fit another: {rects:?}");
    for kept in &before {
        assert!(rects.contains(kept), "existing artboards stay: missing {kept:?} in {rects:?}");
    }
    assert_eq!(rects.len(), before.len() + 1);
    assert_eq!(st.doc.bounds_of(&[id], true), Some(fitted));
    assert_eq!(json!(st.doc.layers), layers);
    assert_eq!(json!(st.selection), json!(sel));
    assert_eq!(st.history.undo.len(), history + 1, "only the first click's new artboard");
    s.execute("edit.undo", &json!({})).unwrap();
    let after: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    assert_eq!(after, before);
    assert_eq!(json!(s.doc().unwrap().selection), json!(sel));
}

#[test]
fn the_canvas_flag_suppresses_only_the_release_that_follows() {
    let (mut s, _) = fixture(100.0, 100.0);
    pointer(&mut s, PointerKind::Down, 140.0, 125.0);
    s.set_tool_option("suppressFitClick", &json!(true));
    pointer(&mut s, PointerKind::Up, 140.0, 125.0);
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 1, "the flagged release fits nothing");
    pointer(&mut s, PointerKind::Down, 140.0, 125.0);
    pointer(&mut s, PointerKind::Up, 140.0, 125.0);
    let fitted = Rect::new(95.0, 95.0, 205.0, 165.0);
    assert_eq!(s.doc().unwrap().doc.artboards.last().map(|a| a.rect), Some(fitted), "the next click fits again");
}

#[test]
fn a_double_click_on_an_object_does_not_open_options_or_change_the_document() {
    let (mut s, _) = fixture(100.0, 100.0);
    let before = s.doc().unwrap().doc.clone();
    let history = s.doc().unwrap().history.undo.len();
    let reqs = pointer_reqs(&mut s, PointerKind::DoubleClick, 140.0, 125.0);
    assert!(reqs.iter().all(|r| !is_dialog(r)), "{reqs:?}");
    assert_eq!(json!(s.doc().unwrap().doc), json!(before));
    assert_eq!(s.doc().unwrap().history.undo.len(), history);
}

#[test]
fn double_click_on_an_artboard_handle_opens_options() {
    let (mut s, _) = fixture(0.0, 0.0);
    let before = s.doc().unwrap().doc.clone();
    let reqs = pointer_reqs(&mut s, PointerKind::DoubleClick, 0.0, 0.0);
    assert!(reqs.iter().any(is_dialog), "a handle keeps Artboard Options, {reqs:?}");
    assert_eq!(json!(s.doc().unwrap().doc), json!(before));
}

#[test]
fn double_click_on_empty_artboard_space_opens_options_and_changes_nothing() {
    let (mut s, _) = fixture(100.0, 100.0);
    let before = s.doc().unwrap().doc.clone();
    let history = s.doc().unwrap().history.undo.len();
    let reqs = pointer_reqs(&mut s, PointerKind::DoubleClick, 300.0, 300.0);
    assert!(reqs.iter().any(is_dialog), "{reqs:?}");
    assert_eq!(json!(s.doc().unwrap().doc), json!(before));
    assert_eq!(s.doc().unwrap().history.undo.len(), history);
}

fn inset_match(inset: f64) -> (Session, NodeId) {
    let (mut s, id) = fixture(100.0, 100.0);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("artboard.new", &json!({"x": 100.0 + inset, "y": 100.0 + inset, "width": 100.0 - 2.0 * inset, "height": 60.0 - 2.0 * inset})).unwrap();
    s.execute("artboard.new", &json!({"x": 90, "y": 90, "width": 120, "height": 80})).unwrap();
    s.set_tool_option("active", &json!(0));
    (s, id)
}

#[test]
fn matched_artboard_drag_carries_exact_and_inset_art_and_undo_restores_both() {
    let view = ViewInfo { smart_guides: false, snap_to_point: false, ..ViewInfo::default() };
    for inset in [0.0, 0.5] {
        for move_art in [true, false] {
            let (mut s, id) = inset_match(inset);
            s.set_tool_option("moveArt", &json!(move_art));
            let before = s.doc().unwrap().doc.clone();
            let history = s.doc().unwrap().history.undo.len();
            for (kind, x) in [(PointerKind::Down, 150.0), (PointerKind::Drag, 350.0), (PointerKind::Drag, 400.0), (PointerKind::Up, 400.0)] {
                s.pointer(&PointerEvent::new(kind, x, 130.0), view).unwrap();
            }
            let d = &s.doc().unwrap().doc;
            assert_eq!(d.artboards[1].rect, before.artboards[1].rect + craft_geom::Vec2::new(250.0, 0.0));
            assert_eq!(d.artboards[0].rect, before.artboards[0].rect);
            assert_eq!(d.artboards[2].rect, before.artboards[2].rect);
            let bounds = before.bounds_of(&[id], true).unwrap();
            assert_eq!(
                d.bounds_of(&[id], true),
                Some(if move_art { bounds + craft_geom::Vec2::new(250.0, 0.0) } else { bounds }),
                "inset {inset}, moveArt {move_art}"
            );
            assert_eq!(s.doc().unwrap().history.undo.len(), history + 1);
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(json!(s.doc().unwrap().doc), json!(before));
            s.execute("edit.redo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc.artboards[1].rect, before.artboards[1].rect + craft_geom::Vec2::new(250.0, 0.0));
        }
    }
}

#[test]
fn matched_artboard_drag_cancellation_restores_art_and_does_not_leak_to_next_drag() {
    let (mut s, id) = inset_match(0.5);
    s.execute("artboard.new", &json!({"x": 600, "y": 0, "width": 100, "height": 100})).unwrap();
    let before = json!(s.doc().unwrap().doc);
    let view = ViewInfo { smart_guides: false, snap_to_point: false, ..ViewInfo::default() };
    s.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 130.0), view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 350.0, 130.0), view).unwrap();
    s.tool_key(ToolKey::Escape, Mods::default(), view).unwrap();
    assert_eq!(json!(s.doc().unwrap().doc), before);
    // An empty board must not carry the previously matched art.
    for (kind, x) in [(PointerKind::Down, 650.0), (PointerKind::Drag, 850.0), (PointerKind::Up, 850.0)] {
        s.pointer(&PointerEvent::new(kind, x, 50.0), view).unwrap();
    }
    assert_eq!(s.doc().unwrap().doc.bounds_of(&[id], true), Some(Rect::new(100.0, 100.0, 200.0, 160.0)));
}

#[test]
fn matched_artboard_move_validates_extra_art_and_keeps_lock_protections() {
    for protection in ["object", "layer", "hidden", "board", "none"] {
        for all in [false, true] {
            let (mut s, id) = inset_match(0.5);
            let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            match protection {
                "object" => d.node_mut(id).unwrap().locked = true,
                "layer" => std::sync::Arc::make_mut(&mut d.layers[0]).locked = true,
                "hidden" => d.node_mut(id).unwrap().visible = false,
                "board" => d.artboards[2].locked = true,
                _ => {}
            }
            let before = d.bounds_of(&[id], true);
            let result =
                s.execute("artboard.move", &json!({"index": 1, "dx": 200, "moveArt": true, "matchedArt": id.0, "lockedAndHidden": all})).unwrap();
            let moved = all || protection == "none";
            assert_eq!(result["moved"].as_array().unwrap().contains(&json!(id.0)), moved, "{protection}, all {all}");
            if !moved {
                assert_eq!(s.doc().unwrap().doc.bounds_of(&[id], true), before);
            }
        }
    }
    let (mut s, id) = inset_match(0.5);
    let layer = s.doc().unwrap().doc.layers[0].id;
    for invalid in [json!("bad"), json!(null), json!(-1), json!(0.5), json!(999999999), json!(layer.0)] {
        let before = json!(s.doc().unwrap().doc);
        assert!(s.execute("artboard.move", &json!({"index": 1, "dx": 200, "moveArt": true, "matchedArt": invalid})).is_err());
        assert_eq!(json!(s.doc().unwrap().doc), before);
    }
    let before = s.doc().unwrap().doc.bounds_of(&[id], true);
    s.execute("artboard.move", &json!({"index": 1, "dx": 200, "moveArt": true, "matchedArt": id.0, "copy": true})).unwrap();
    assert_eq!(s.doc().unwrap().doc.bounds_of(&[id], true), before, "copies leave original artwork in place");
}

#[test]
fn matched_art_member_keeps_its_containing_groups_locked_artboard_protection() {
    for depth in [1, 2] {
        for locked in [false, true] {
            for all in [false, true] {
                let (mut s, id) = inset_match(0.5);
                let sibling = s.execute("shape.rectangle", &json!({"x": 300, "y": 100, "width": 20, "height": 60})).unwrap()["id"].clone();
                s.execute("select.set", &json!({"ids": [id.0, sibling]})).unwrap();
                for _ in 0..depth {
                    s.execute("object.group", &json!({})).unwrap();
                }
                s.execute("artboard.new", &json!({"x": 300, "y": 90, "width": 100, "height": 80})).unwrap();
                std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).artboards[3].locked = locked;
                let before = s.doc().unwrap().doc.clone();
                let locks = before.locked_artboards_except(1);
                assert!(!locks.holds(before.node(id).unwrap()), "the member itself is clear of the locked board");
                assert_eq!(locks.holds_id(id), locked, "the containing object reaches the other board");
                let result =
                    s.execute("artboard.move", &json!({"index": 1, "dx": 200, "moveArt": true, "matchedArt": id.0, "lockedAndHidden": all})).unwrap();
                let moved = !locked || all;
                assert_eq!(result["moved"].as_array().unwrap().contains(&json!(id.0)), moved, "depth {depth}, locked {locked}, all {all}");
                let bounds = before.bounds_of(&[id], true).unwrap();
                let d = &s.doc().unwrap().doc;
                assert_eq!(d.bounds_of(&[id], true), Some(if moved { bounds + craft_geom::Vec2::new(200.0, 0.0) } else { bounds }));
                assert_eq!(d.bounds_of(&[NodeId(sibling.as_u64().unwrap())], true), before.bounds_of(&[NodeId(sibling.as_u64().unwrap())], true));
                assert_eq!(d.artboards[1].rect, before.artboards[1].rect + craft_geom::Vec2::new(200.0, 0.0));
                assert_eq!(d.artboards[3].rect, before.artboards[3].rect);
                s.execute("edit.undo", &json!({})).unwrap();
                assert_eq!(json!(s.doc().unwrap().doc), json!(before));
            }
        }
    }
}

#[test]
fn matched_art_already_carried_by_a_selected_board_or_ancestor_moves_only_once() {
    for grouped in [false, true] {
        let (mut s, id) = inset_match(0.5);
        if grouped {
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            s.execute("object.group", &json!({})).unwrap();
        }
        for indices in [json!([1]), json!([1, 2])] {
            let before = s.doc().unwrap().doc.bounds_of(&[id], true).unwrap();
            s.execute("artboard.move", &json!({"indices": indices, "dx": 200, "moveArt": true, "matchedArt": id.0})).unwrap();
            assert_eq!(s.doc().unwrap().doc.bounds_of(&[id], true), Some(before + craft_geom::Vec2::new(200.0, 0.0)));
            s.execute("edit.undo", &json!({})).unwrap();
        }
    }
}

#[test]
fn matched_managed_marks_stay_snap_targets_until_their_owner_moves() {
    for selected in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 500, "height": 500})).unwrap();
        let marks = s.execute("addon.color.screenMarks", &json!({"positions": ["topLeft", "bottomRight"]})).unwrap();
        let id = NodeId(marks["ids"][0].as_u64().unwrap());
        let layer = NodeId(marks["layer"].as_u64().unwrap());
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.node_mut(layer).unwrap().locked = false;
        let bounds = d.bounds_of(&[id], true).unwrap();
        d.artboards[0].rect = Rect::new(1000.0, 1000.0, 1500.0, 1500.0);
        let board = bounds.inflate(-0.75, -0.75);
        s.execute("artboard.new", &json!({"x": board.x0, "y": board.y0, "width": board.width(), "height": board.height()})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        s.select_tool("artboard", ViewInfo::default()).unwrap();
        s.set_tool_option("selected", &if selected { json!([1, 0]) } else { json!([1]) });
        let view = ViewInfo { smart_guides: true, snap_to_point: false, ..ViewInfo::default() };
        for (kind, x) in [(PointerKind::Down, 36.0), (PointerKind::Drag, 40.0), (PointerKind::Up, 40.0)] {
            s.pointer(&PointerEvent::new(kind, x, 36.0), view).unwrap();
        }
        let d = &s.doc().unwrap().doc;
        let dx = d.artboards[1].rect.x0 - board.x0;
        assert_eq!((dx - 4.0).abs() < 1e-9, selected, "only stationary marks attract the board: {dx}");
        assert_eq!(d.bounds_of(&[id], true), Some(if selected { bounds + craft_geom::Vec2::new(dx, 0.0) } else { bounds }));
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(json!(s.doc().unwrap().doc), json!(before));
    }
}

#[test]
fn matched_mark_descendants_move_only_with_their_managed_group() {
    for depth in [1, 2] {
        for (managed, owner_exists, owner_moves, locked, all) in [
            (true, true, false, false, false),
            (true, true, false, false, true),
            (true, true, true, false, false),
            (true, true, true, true, false),
            (true, true, true, true, true),
            (false, true, false, false, false),
            (true, false, false, false, false),
        ] {
            let (mut s, id) = inset_match(0.5);
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            for _ in 0..depth {
                s.execute("object.group", &json!({})).unwrap();
            }
            let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let group = d.ancestry(id).unwrap()[1];
            let layer = d.layers[0].id;
            let owner = if owner_exists { d.artboards[0].id.to_string() } else { "99999".into() };
            d.node_mut(group).unwrap().edit_attrs(|a| a.data.push(("vc-screen-print-marks".into(), owner)));
            if managed {
                d.node_mut(layer).unwrap().edit_attrs(|a| a.data.push(("vc-screen-print-marks".into(), "layer".into())));
            }
            d.node_mut(layer).unwrap().locked = locked;
            d.artboards[0].rect = Rect::new(1000.0, 1000.0, 1500.0, 1500.0);
            let before = s.doc().unwrap().doc.clone();
            let indices = if owner_moves { json!([1, 0]) } else { json!([1]) };
            s.execute("artboard.move", &json!({"indices": indices, "dx": 200, "moveArt": true, "matchedArt": id.0, "lockedAndHidden": all})).unwrap();
            let carried = (!managed || !owner_exists || owner_moves) && (!locked || all);
            let bounds = before.bounds_of(&[id], true).unwrap();
            assert_eq!(
                s.doc().unwrap().doc.bounds_of(&[id], true),
                Some(if carried { bounds + craft_geom::Vec2::new(200.0, 0.0) } else { bounds }),
                "depth={depth}, managed={managed}, owner_moves={owner_moves}, locked={locked}, all={all}"
            );
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(json!(s.doc().unwrap().doc), json!(before));
        }
    }
}

#[test]
fn matched_art_is_ignored_when_copying_or_moving_only_the_board() {
    for (move_art, copy) in [(false, false), (false, true), (true, true)] {
        for value in [json!(999999999), json!("bad"), json!(null)] {
            let (mut s, id) = inset_match(0.5);
            let before = s.doc().unwrap().doc.bounds_of(&[id], true);
            let board = s.doc().unwrap().doc.artboards[1].rect;
            let result = s.execute("artboard.move", &json!({"index": 1, "dx": 200, "moveArt": move_art, "copy": copy, "matchedArt": value})).unwrap();
            assert_eq!(s.doc().unwrap().doc.bounds_of(&[id], true), before);
            let moved = result["index"].as_u64().unwrap() as usize;
            assert_eq!(s.doc().unwrap().doc.artboards[moved].rect, board + craft_geom::Vec2::new(200.0, 0.0));
        }
    }
}

#[test]
fn matched_art_rejects_ruler_guides_without_blocking_attached_guide_moves() {
    let (mut s, _) = inset_match(0.5);
    for attached in [false, true] {
        let mut params = json!({"vertical": true, "pos": 150});
        if attached {
            params["artboard"] = json!(1);
        }
        s.execute("guide.add", &params).unwrap();
        let guide = s.doc().unwrap().doc.ruler_guides().last().unwrap().id.unwrap().0;
        let before = json!(s.doc().unwrap().doc);
        assert!(s.execute("artboard.move", &json!({"index": 1, "dx": 200, "moveArt": true, "matchedArt": guide})).is_err());
        assert_eq!(json!(s.doc().unwrap().doc), before, "a rejected guide leaves the document intact");
    }
    let before = s.doc().unwrap().doc.ruler_guides();
    s.execute("artboard.move", &json!({"index": 1, "dx": 200, "moveArt": true})).unwrap();
    let after = s.doc().unwrap().doc.ruler_guides();
    assert_eq!(after[0], before[0], "global guides remain stationary");
    assert_ne!(after[1], before[1], "attached guides follow their board");
}

#[test]
fn matched_art_stays_in_the_journal_but_not_in_reusable_actions() {
    for batch in [false, true] {
        let (mut s, id) = inset_match(0.5);
        let start = s.journal.len();
        let params = json!({"index": 1, "dx": 200, "moveArt": true, "matchedArt": id.0});
        if batch {
            s.execute("command.batch", &json!({"commands": [{"command": "artboard.move", "params": params}]})).unwrap();
        } else {
            s.execute("artboard.move", &params).unwrap();
        }
        let journal = serde_json::to_value(s.journal.since(start)).unwrap();
        assert!(journal.to_string().contains("matchedArt"), "same-document replay keeps its artwork id");
        let action = s.journal_for_action(start);
        assert!(!serde_json::to_string(&action).unwrap().contains("matchedArt"));
        let (mut playback, playback_art) = inset_match(0.5);
        // The same id can name unrelated art in the playback document.
        let d = std::sync::Arc::make_mut(&mut playback.doc_mut().unwrap().doc);
        d.node_mut(playback_art).unwrap().transform(craft_geom::Affine::translate((1000.0, 1000.0)), vectorcraft_doc::Scaling::default());
        let before = d.bounds_of(&[playback_art], true);
        for (command, params) in action {
            playback.execute(&command, &params).unwrap();
        }
        assert_eq!(playback.doc().unwrap().doc.bounds_of(&[playback_art], true), before);
        assert_eq!(playback.doc().unwrap().doc.artboards[1].rect, s.doc().unwrap().doc.artboards[1].rect);
    }
}
