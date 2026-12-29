//! Transform & utility tools driven through `Session::pointer`, and their commands.

use craft_geom::{Point, Rect, Vec2, shapes};
use serde_json::json;
use vectorcraft_doc::{Appearance, Node};
use vectorcraft_tools::distort::perspective::Plane;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use crate::tests_large_edits::{soon, undo_gives_back};
use crate::tests_persp_select::{bounds_of, grid, persp_session, plane_pts};
use crate::*;

include!("support/xform.rs");

/// An Alt-drag with the Selection tool or the Rotate tool copies the selection on its first move,
/// and the moves after it transform those copies: the interaction keeps them, made once, until
/// the drag ends. The Move dialog's Preview with Copy previews `object.move` with `copy` in the
/// same way.
#[test]
fn an_alt_drag_copies_the_selection_once() {
    let kept = |s: &Session| s.doc().unwrap().interaction.as_ref().and_then(|it| it.copies.clone());
    for (tool, [press, moves @ ..]) in [
        ("selection", [(120.0, 120.0), (140.0, 120.0), (160.0, 120.0), (180.0, 120.0)]),
        ("rotate", [(300.0, 120.0), (300.0, 140.0), (300.0, 160.0), (300.0, 180.0)]),
    ] {
        let mut s = group_and_rect();
        s.select_tool(tool, ViewInfo::default()).unwrap();
        drag_at(&mut s, PointerKind::Down, press, true);
        let mut first = None;
        for at in moves {
            drag_at(&mut s, PointerKind::Drag, at, true);
            let k = kept(&s).unwrap_or_else(|| panic!("{tool}: the move to {at:?} keeps its copies"));
            assert!(Arc::ptr_eq(first.get_or_insert_with(|| k.clone()), &k), "{tool}: the move to {at:?} transforms the first move's copies");
        }
        drag_at(&mut s, PointerKind::Up, moves[2], true);
        assert!(s.doc().unwrap().interaction.is_none());
        assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 4, "{tool}: the objects and their copies");
    }
    let mut s = group_and_rect();
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"dx": 10, "dy": 0, "copy": true})).unwrap();
    let first = kept(&s).expect("the first preview keeps its copies");
    s.preview("object.move", &json!({"dx": 20, "dy": 0, "copy": true})).unwrap();
    assert!(kept(&s).is_some_and(|k| Arc::ptr_eq(&k, &first)), "the second preview transforms the first one's copies");
}

/// An Alt-drag of objects in perspective with the Perspective Selection tool, and an Alt-drag of a
/// plane widget with that tool or the Perspective Grid tool, copy the objects on the first move, and
/// the moves after it map those copies: the interaction keeps them, made once, until the drag ends.
#[test]
fn an_alt_drag_in_perspective_copies_the_objects_once() {
    let kept = |s: &Session| s.doc().unwrap().interaction.as_ref().and_then(|it| it.copies.clone());
    for (tool, widget) in [("perspectiveSelection", false), ("perspectiveSelection", true), ("perspectiveGrid", true)] {
        let what = if widget { "plane widget" } else { "objects" };
        let (mut s, square) = square_and_group_in_perspective();
        let [press, moves @ ..] = persp_drag(&s, square, widget);
        s.select_tool(tool, ViewInfo::default()).unwrap();
        drag_at(&mut s, PointerKind::Down, press, true);
        let mut first = None;
        for at in moves {
            drag_at(&mut s, PointerKind::Drag, at, true);
            let k = kept(&s).unwrap_or_else(|| panic!("{tool}, {what}: the move to {at:?} keeps its copies"));
            assert!(Arc::ptr_eq(first.get_or_insert_with(|| k.clone()), &k), "{tool}, {what}: the move to {at:?} maps the first move's copies");
        }
        drag_at(&mut s, PointerKind::Up, moves[2], true);
        assert!(s.doc().unwrap().interaction.is_none());
        assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 4, "{tool}, {what}: the objects and their copies");
    }
}

/// With Real-time Drawing off, a batch of samples of an Alt-drag measures its queued copy once, and only
/// with `altDragKeepsCopy` on, until a copy has shown.
#[test]
fn a_batch_of_samples_measures_its_queued_copy_once() {
    let v = ViewInfo::default();
    let at = |kind, y| PointerEvent::new(kind, 220.0, y).with_mods(Mods { alt: true, ..Mods::default() });
    for (keeps, want) in [(true, [1, 0]), (false, [0, 0])] {
        let (mut s, _) = three_squares();
        keep_copy(&mut s, keeps);
        s.prefs.real_time_drawing = false;
        s.select_tool("selection", v).unwrap();
        s.pointer(&at(PointerKind::Down, 120.0), v).unwrap();
        let measured = [140.0, 180.0].map(|y| {
            let before = crate::session::previews_run();
            let (fed, r) = s.pointer_samples(&[0.0, 5.0, 10.0, 15.0].map(|dy| at(PointerKind::Drag, y + dy)), v);
            r.unwrap();
            assert_eq!(fed, 4, "every sample fed");
            crate::session::previews_run() - before
        });
        assert_eq!(measured, want, "keeps: {keeps}");
    }
}

/// With Alt held, a Perspective Selection tool press on one of 30,000 squares on the left plane,
/// four moves of 20 pt and the release copy the squares once: each move maps the copies that the
/// first one kept, and the drag leaves what one `perspective.move` with copy leaves, as one undo
/// step.
#[test]
fn alt_drag_in_perspective_of_30000_objects_takes_few_tree_walks() {
    // The squares are 6 pt wide and 10 pt apart, in rows of 150, between the left vanishing point
    // of the two-point grid and its origin.
    let on_the_left = |d: &mut Document, k: usize| {
        let (x, y) = (300.0 + (k % 150) as f64 * 10.0, 100.0 + (k / 150) as f64 * 10.0);
        Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, y, x + 6.0, y + 6.0)), Appearance::default_art())
    };
    let in_perspective = || {
        let mut s = crate::tests_large_edits::session(30_000, on_the_left);
        s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
        s.execute("perspective.attach", &json!({"plane": "left"})).unwrap();
        s
    };
    let s = in_perspective();
    let before = s.doc().unwrap().doc.clone();
    // The press lands on a square in the middle of the art.
    let grab = bounds(&s, s.doc().unwrap().selection.objects[15_075]).center();
    let (mut s, kept) = soon(s, "the Alt-drag in perspective", move |s| {
        let (v, alt) = (ViewInfo::default(), Mods { alt: true, ..Mods::default() });
        s.select_tool("perspectiveSelection", v)?;
        let at = |kind, dx: f64| PointerEvent::new(kind, grab.x + dx, grab.y).with_mods(alt);
        s.pointer(&at(PointerKind::Down, 0.0), v)?;
        let mut kept = vec![];
        for dx in [20.0, 40.0, 60.0, 80.0] {
            s.pointer(&at(PointerKind::Drag, dx), v)?;
            kept.push(s.doc()?.interaction.as_ref().and_then(|it| it.copies.clone()));
        }
        s.pointer(&at(PointerKind::Up, 80.0), v)?;
        Ok::<_, EngineError>(kept)
    });
    let kept = kept.unwrap();
    let first = kept[0].clone().expect("the first move keeps its copies");
    assert!(kept.iter().all(|k| k.as_ref().is_some_and(|k| Arc::ptr_eq(k, &first))), "each move maps the copies the first one kept");
    let (cmd, params) = s.journal.last().cloned().unwrap();
    let mut want = in_perspective();
    want.execute(&cmd, &params).unwrap();
    assert!(*s.doc().unwrap().doc == *want.doc().unwrap().doc, "the document one perspective.move with copy leaves");
    assert!(s.doc().unwrap().selection.objects == want.doc().unwrap().selection.objects, "the copies are selected");
    assert_eq!(s.doc().unwrap().history.undo.last().map(|e| e.label.as_str()), Some("Copy in Perspective"));
    undo_gives_back(&mut s, &before);
}

/// A raster effect's baked pixels already show the distortion: the image that replaces a
/// distorted one is placed by its own transform.
#[test]
fn baked_raster_effect_pixels_replace_a_distortion() {
    let mut s = session();
    let img = placed_image(&mut s);
    s.execute("object.distort", &json!({ "corners": [[40, 0], [60, 0], [100, 100], [0, 100]] })).unwrap();
    let v = s.doc().unwrap().doc.node(img).unwrap().clone();
    let baked = Node::new(NodeId(99), v.kind.clone());
    let out = crate::cmd::rasterfx::replace_with_image(v, baked);
    assert!(!out.is_distorted_image());
    assert!(out.extras().image_quad.is_none());
}
