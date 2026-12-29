//! A tool's drag of a blend key that a command or a patch turns in the middle of the drag: the
//! drag goes on in the canvas's coordinates.

use std::sync::Arc;

use craft_geom::Affine;
use vectorcraft_doc::BlendOrientation;
use vectorcraft_tools::{Action, PointerEvent, PointerKind};

use super::*;

/// The bar of [`quarter_turned_bar`] while its blend draws it square to the page, as (220, 240)–(280, 260),
/// and its blend.
fn bar_square_to_the_page(s: &mut Session) -> (NodeId, NodeId) {
    let bar = quarter_turned_bar(s);
    let blend = s.doc().unwrap().doc.parent_of(bar).unwrap();
    s.execute("object.blend.options", &json!({"id": blend.0, "orientation": "page"})).unwrap();
    assert_at(&drawn(s, bar)[1..3], &[Point::new(280.0, 240.0), Point::new(280.0, 260.0)], "the right edge");
    (bar, blend)
}

/// Selects the bar for `tool`, presses at `from` and drags to `to`.
fn drag(s: &mut Session, bar: NodeId, tool: &str, from: (f64, f64), to: (f64, f64)) {
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    if tool == "directSelection" {
        pick(s, &[(bar, &[1, 2])]);
    } else {
        s.execute("select.set", &json!({"ids": [bar.0]})).unwrap();
    }
    s.select_tool(tool, v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, from.0, from.1), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, to.0, to.1), v).unwrap();
}

/// The params of the drag's latest preview, `cmd`.
fn previewed(s: &Session, cmd: &str) -> Value {
    let (id, params) = s.doc().unwrap().interaction.as_ref().unwrap().preview.clone().unwrap();
    assert_eq!(id, cmd);
    params
}

/// `at` stretched by the `matrix` of `params`, which has to stretch one axis alone.
fn stretched(at: &[Point], params: &Value) -> Vec<Point> {
    let m: Vec<f64> = params["matrix"].as_array().unwrap().iter().map(|n| n.as_f64().unwrap()).collect();
    assert!((m[0] - 1.0).abs() > 0.1 && (m[3] - 1.0).abs() < 1e-9, "{m:?}");
    let m = Affine::new([m[0], m[1], m[2], m[3], m[4], m[5]]);
    at.iter().map(|p| m * *p).collect()
}

/// A command that aligns a blend to its path during a drag turns the key being dragged. The Scale
/// tool's stretch and Direct Selection's move of an edge then apply to the key as it is drawn, right
/// after the command with Real-time Drawing on, and at the release with it off.
#[test]
fn a_drag_of_a_key_that_a_command_turns_goes_on_where_the_key_is_drawn() {
    let drags =
        [("scale", "object.transform", (270.0, 260.0), (300.0, 260.0)), ("directSelection", "path.moveAnchors", (280.0, 240.0), (280.0, 270.0))];
    for (tool, cmd, from, to) in drags {
        for live in [true, false] {
            let what = format!("{tool}, live: {live}");
            let mut s = session();
            s.prefs.real_time_drawing = live;
            let (bar, blend) = bar_square_to_the_page(&mut s);
            drag(&mut s, bar, tool, from, to);
            assert_eq!(previewed(&s, cmd).get("drawn"), None, "{what}: the key is drawn where it is stored");
            let steps = undo_steps(&s);

            s.execute("object.blend.options", &json!({"id": blend.0, "orientation": "path"})).unwrap();
            // The key as `quarter_turned_bar` says it is drawn, its stored right edge at the bottom.
            let turned = [(260.0, 220.0), (260.0, 280.0), (240.0, 280.0), (240.0, 220.0)].map(|(x, y)| Point::new(x, y));
            let params = previewed(&s, cmd);
            let want = if tool == "scale" { stretched(&turned, &params) } else { with_moved(&turned, &[1, 2], (0.0, 30.0)) };
            let now = if live { &want[..] } else { &turned[..] };
            assert_at(&drawn(&s, bar), now, &format!("{what}: after the command"));

            s.apply_actions(vec![Action::Commit]).unwrap();
            assert_at(&drawn(&s, bar), &want, &format!("{what}: after the release"));
            assert_eq!(undo_steps(&s), steps + 2, "{what}: the command and the drag");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_at(&drawn(&s, bar), &turned, &format!("{what}: Undo takes back the drag"));
        }
    }
}

/// With Real-time Drawing off a drag is applied at its release, so a `document.patch` that turns the
/// key beneath it leaves the drag to act on the turned key.
#[test]
fn a_queued_drag_of_a_key_that_a_patch_turns_goes_by_where_the_key_is_drawn() {
    let mut s = session();
    s.prefs.real_time_drawing = false;
    let (bar, blend) = bar_square_to_the_page(&mut s);
    drag(&mut s, bar, "scale", (270.0, 260.0), (300.0, 260.0));

    let mut patched = stored(&s, blend);
    let NodeKind::Blend { spec, .. } = &mut patched.kind else { panic!("not a blend") };
    spec.orientation = BlendOrientation::AlignToPath;
    let base = s.execute("document.inspect", &json!({})).unwrap();
    let patch = json!({"uid": base["uid"], "revision": base["revision"], "identity": base["identity"], "replace": [patched]});
    s.execute("document.patch", &patch).unwrap();
    let turned = drawn(&s, bar);
    assert_at(&turned[1..3], &[Point::new(260.0, 280.0), Point::new(240.0, 280.0)], "the patch turns the key");

    let want = stretched(&turned, &previewed(&s, "object.transform"));
    s.apply_actions(vec![Action::Commit]).unwrap();
    assert_at(&drawn(&s, bar), &want, "the release stretches the key as it is drawn");
}

/// A preview that no tool sent keeps the coordinates its caller gave, those of the stored key, when a
/// command turns the key: the same transform without `drawn` gives the same result. The command runs
/// inside a panel's own interaction, and beneath a tool's drag whose preview the caller replaced.
#[test]
fn a_callers_preview_of_a_key_that_a_command_turns_goes_by_the_stored_key() {
    for dragging in [false, true] {
        let what = if dragging { "in a drag" } else { "in a panel's interaction" };
        let mut s = session();
        let (bar, blend) = bar_square_to_the_page(&mut s);
        let stretch = json!({"matrix": [2, 0, 0, 1, -250, 0]});
        let turn = json!({"id": blend.0, "orientation": "path"});
        if dragging {
            drag(&mut s, bar, "scale", (270.0, 260.0), (300.0, 260.0));
        } else {
            s.execute("select.set", &json!({"ids": [bar.0]})).unwrap();
            s.begin_interaction("Panel").unwrap();
        }
        s.preview("object.transform", &stretch).unwrap();
        s.execute("object.blend.options", &turn).unwrap();
        assert_eq!(previewed(&s, "object.transform").get("drawn"), None, "{what}: the caller gave no `drawn`");
        let shown = drawn(&s, bar);

        s.cancel_interaction().unwrap();
        if !dragging {
            // The command was a part of the panel's interaction, so the cancel took it back.
            let square = [(220.0, 240.0), (280.0, 240.0), (280.0, 260.0), (220.0, 260.0)].map(|(x, y)| Point::new(x, y));
            assert_at(&drawn(&s, bar), &square, "the cancel takes back the panel's command");
            s.execute("object.blend.options", &turn).unwrap();
        }
        let turned = drawn(&s, bar);
        assert_at(&turned[1..3], &[Point::new(260.0, 280.0), Point::new(240.0, 280.0)], &format!("{what}: the turned key"));
        s.execute("object.transform", &stretch).unwrap();
        assert_at(&shown, &drawn(&s, bar), &format!("{what}: the preview after the command"));
        // The stored stretch runs along the key, which is drawn upright.
        assert_at(&[shown[1]], &[turned[1] + craft_geom::Vec2::new(0.0, 30.0)], &format!("{what}: the drawn bottom edge"));
    }
}

/// A command that turns the key back during a drag leaves the drag on the key as it is drawn then.
#[test]
fn a_drag_of_a_turned_key_that_a_command_turns_back_goes_on_where_the_key_is_drawn() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let blend = s.doc().unwrap().doc.parent_of(bar).unwrap();
    let before = Arc::clone(&s.doc().unwrap().doc);
    drag(&mut s, bar, "scale", (260.0, 270.0), (280.0, 270.0));
    assert!(!Arc::ptr_eq(&before, &s.doc().unwrap().doc), "the drag previews the stretch");
    s.execute("object.blend.options", &json!({"id": blend.0, "orientation": "page"})).unwrap();
    let square = [(220.0, 240.0), (280.0, 240.0), (280.0, 260.0), (220.0, 260.0)].map(|(x, y)| Point::new(x, y));
    assert_at(&drawn(&s, bar), &stretched(&square, &previewed(&s, "object.transform")), "after the command");
}
