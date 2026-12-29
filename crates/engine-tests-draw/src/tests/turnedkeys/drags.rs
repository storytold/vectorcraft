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

/// Sends a `document.patch` that gives `blend` the orientation `to` and keeps its keys, and returns the reply.
fn patch_orientation(s: &mut Session, blend: NodeId, to: BlendOrientation) -> Value {
    let mut patched = stored(s, blend);
    let NodeKind::Blend { spec, .. } = &mut patched.kind else { panic!("not a blend") };
    spec.orientation = to;
    let mut patched = serde_json::to_value(patched).unwrap();
    patched["kind"].as_object_mut().unwrap().remove("children").unwrap();
    let base = s.execute("document.inspect", &json!({})).unwrap();
    let patch = json!({"uid": base["uid"], "revision": base["revision"], "identity": base["identity"], "replace": [patched]});
    s.execute("document.patch", &patch).unwrap()
}

/// With Real-time Drawing on, a `document.patch` that turns a key, or turns it back, beneath the drag
/// of an object in it applies the drag's preview again where the object is drawn then. The release
/// keeps that, and Undo takes back the drag and leaves the patch.
#[test]
fn a_live_drag_in_a_key_that_a_patch_turns_goes_by_where_the_object_is_drawn() {
    // The bar of `quarter_turned_group`, drawn turned and square to the page.
    let turned = [(255.0, 255.0), (255.0, 285.0), (245.0, 285.0), (245.0, 255.0)].map(|(x, y)| Point::new(x, y));
    let square = [(255.0, 245.0), (285.0, 245.0), (285.0, 255.0), (255.0, 255.0)].map(|(x, y)| Point::new(x, y));
    let turns = [
        ("page", BlendOrientation::AlignToPath, (280.0, 255.0), (290.0, 255.0), square, turned),
        ("path", BlendOrientation::AlignToPage, (270.0, 280.0), (275.0, 280.0), turned, square),
    ];
    for (began, to, from, by, before, after) in turns {
        let what = format!("{began} to {to:?}");
        let mut s = session();
        let (key, _, bar) = super::boxes::quarter_turned_group(&mut s);
        let blend = s.doc().unwrap().doc.parent_of(key).unwrap();
        s.execute("object.blend.options", &json!({"id": blend.0, "orientation": began})).unwrap();
        assert_at(&drawn(&s, bar), &before, &format!("{what}: before the drag"));
        let steps = undo_steps(&s);
        drag(&mut s, bar, "scale", from, by);
        assert_at(&drawn(&s, bar), &stretched(&before, &previewed(&s, "object.transform")), &format!("{what}: the drag"));

        let reply = patch_orientation(&mut s, blend, to);
        assert_eq!(reply["skipped"], json!([]), "{what}: the drag leaves the blend's own settings alone");
        let params = previewed(&s, "object.transform");
        assert_eq!(params["drawn"], true, "{what}");
        let want = stretched(&after, &params);
        assert_at(&drawn(&s, bar), &want, &format!("{what}: after the patch"));
        assert!(reply["revision"].as_u64().unwrap() < s.doc().unwrap().revision, "{what}: the preview changed the document after the patch");

        s.apply_actions(vec![Action::Commit]).unwrap();
        assert_at(&drawn(&s, bar), &want, &format!("{what}: after the release"));
        assert_eq!(undo_steps(&s), steps + 1, "{what}: the drag alone is a step");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_at(&drawn(&s, bar), &after, &format!("{what}: Undo takes back the drag"));
    }
}

/// Shapes drawn into an isolated key stay where they were drawn when a patch turns the key.
#[test]
fn shapes_drawn_in_a_key_that_a_patch_turns_stay_where_they_are_drawn() {
    for (tool, cmd) in [("rectangle", "shape.rectangle"), ("box3d", "addon.shapes.box3d")] {
        let mut s = session();
        let small = small_square_in_a_turned_key(&mut s, 0.0, false);
        let key = s.doc().unwrap().doc.parent_of(small).unwrap();
        let blend = s.doc().unwrap().doc.parent_of(key).unwrap();
        s.execute("object.blend.options", &json!({"id": blend.0, "orientation": "page"})).unwrap();
        s.execute("object.isolate", &json!({"id": key.0})).unwrap();
        let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
        s.select_tool(tool, v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, 300.0, 200.0), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 340.0, 220.0), v).unwrap();
        previewed(&s, cmd);
        let points = |s: &Session| {
            let doc = &s.doc().unwrap().doc;
            let new = doc.node(key).unwrap().children().unwrap().last().unwrap().id;
            assert_ne!(new, small, "{tool}: the new shape is in the key");
            let mut at = vec![];
            drawn_object(doc, new).unwrap().walk(&mut |node| {
                if let Some(path) = node.path_data() {
                    at.extend(path.anchors().map(|(.., a)| a.p));
                }
            });
            at.sort_by(|a, b| (a.x.round(), a.y.round()).partial_cmp(&(b.x.round(), b.y.round())).unwrap());
            at
        };
        let want = points(&s);
        assert!(!want.is_empty(), "{tool}: the new shape has drawn points");

        let reply = patch_orientation(&mut s, blend, BlendOrientation::AlignToPath);
        assert_eq!(reply["skipped"], json!([]), "{tool}: the drawing leaves the blend's own settings alone");
        assert_ne!(vectorcraft_doc::hit::drawn_transform(&s.doc().unwrap().doc, key), Affine::IDENTITY, "{tool}: the patch turns the key");
        assert_at(&points(&s), &want, &format!("{tool}: after the patch"));
        s.apply_actions(vec![Action::Commit]).unwrap();
        assert_at(&points(&s), &want, &format!("{tool}: after the release"));
    }
}

/// Draw Inside keeps a rectangle where it was drawn when a patch turns the target key.
#[test]
fn a_rectangle_drawn_inside_a_key_stays_where_it_was_drawn_when_a_patch_turns_the_key() {
    let mut s = session();
    let (bar, blend) = bar_square_to_the_page(&mut s);
    s.execute("select.set", &json!({"ids": [bar.0]})).unwrap();
    s.execute("view.drawMode", &json!({"mode": "inside"})).unwrap();
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("rectangle", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 243.0, 246.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 255.0, 253.0), v).unwrap();
    previewed(&s, "shape.rectangle");
    let points = |s: &Session| {
        let st = s.doc().unwrap();
        let new = st.selection.objects[0];
        let clip = st.doc.parent_of(bar).unwrap();
        assert_ne!(new, bar);
        assert_eq!(st.doc.parent_of(new), Some(clip));
        assert_eq!(st.doc.parent_of(clip), Some(blend));
        drawn(s, new)
    };
    let want = points(&s);

    let reply = patch_orientation(&mut s, blend, BlendOrientation::AlignToPath);
    assert_eq!(reply["skipped"], json!([]));
    assert_ne!(vectorcraft_doc::hit::drawn_transform(&s.doc().unwrap().doc, bar), Affine::IDENTITY, "the patch turns the key");
    assert_at(&points(&s), &want, "after the patch");
    s.apply_actions(vec![Action::Commit]).unwrap();
    assert_at(&points(&s), &want, "after the release");
}

/// Draw Inside does not make a Scale drag of another object run again when a patch turns the target key.
#[test]
fn a_patch_that_turns_the_draw_inside_target_leaves_a_scale_drag_outside_the_blend_alone() {
    let mut s = session();
    let (bar, blend) = bar_square_to_the_page(&mut s);
    let plain = rect(&mut s, (500.0, 300.0), (40.0, 40.0));
    s.execute("select.set", &json!({"ids": [bar.0]})).unwrap();
    s.execute("view.drawMode", &json!({"mode": "inside"})).unwrap();
    let before = drawn(&s, plain);
    drag(&mut s, plain, "scale", (515.0, 310.0), (535.0, 310.0));
    assert_eq!(s.draw_mode, vectorcraft_engine::DrawMode::Inside);
    assert_eq!(s.draw_inside, Some(bar));
    let scaled = drawn(&s, plain);
    assert_ne!(scaled, before, "the drag previews the stretch");
    let previews = s.preview_count();

    let reply = patch_orientation(&mut s, blend, BlendOrientation::AlignToPath);
    assert_eq!(reply["skipped"], json!([]));
    assert_ne!(vectorcraft_doc::hit::drawn_transform(&s.doc().unwrap().doc, bar), Affine::IDENTITY, "the patch turns the key");
    assert_eq!(s.preview_count(), previews);
    assert_at(&drawn(&s, plain), &scaled, "after the patch");
}

/// Turning a selected key leaves a rectangle preview on an ordinary layer alone.
#[test]
fn a_patch_that_turns_a_selected_key_leaves_a_rectangle_preview_on_the_layer() {
    let mut s = session();
    let (bar, blend) = bar_square_to_the_page(&mut s);
    s.execute("select.set", &json!({"ids": [bar.0]})).unwrap();
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("rectangle", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 300.0, 200.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 340.0, 220.0), v).unwrap();
    let st = s.doc().unwrap();
    assert!(st.interaction.as_ref().unwrap().selection.objects.contains(&bar));
    let new = st.doc.layers[0].children().unwrap().last().unwrap().id;
    assert_ne!(new, blend, "the rectangle is on the layer");
    let previews = s.preview_count();

    let reply = patch_orientation(&mut s, blend, BlendOrientation::AlignToPath);
    assert_ne!(vectorcraft_doc::hit::drawn_transform(&s.doc().unwrap().doc, bar), Affine::IDENTITY, "the patch turns the key");
    assert_eq!(s.preview_count(), previews);
    assert_eq!(reply["revision"], s.doc().unwrap().revision);
}

/// A refused patch, an empty patch, and a rename all leave the drag's preview alone.
#[test]
fn a_patch_that_turns_nothing_leaves_the_preview_of_a_live_drag() {
    let mut s = session();
    let (key, _, bar) = super::boxes::quarter_turned_group(&mut s);
    let blend = s.doc().unwrap().doc.parent_of(key).unwrap();
    drag(&mut s, bar, "scale", (270.0, 280.0), (275.0, 280.0));
    let (previews, at) = (s.preview_count(), drawn(&s, bar));

    let base = s.execute("document.inspect", &json!({})).unwrap();
    let mut patch = json!({"uid": base["uid"], "revision": base["revision"], "identity": base["identity"], "remove": [u64::MAX]});
    s.execute("document.patch", &patch).unwrap_err();
    assert_eq!((s.preview_count(), drawn(&s, bar)), (previews, at.clone()), "a refused patch");

    patch["remove"] = json!([]);
    patch["replace"] = json!([]);
    let revision = s.doc().unwrap().revision;
    let reply = s.execute("document.patch", &patch).unwrap();
    assert_eq!((s.preview_count(), s.doc().unwrap().revision), (previews, revision), "an empty patch");
    assert_eq!(reply["revision"], revision);

    let mut renamed = serde_json::to_value(stored(&s, blend)).unwrap();
    renamed["kind"].as_object_mut().unwrap().remove("children").unwrap();
    renamed["name"] = json!("renamed");
    patch["replace"] = json!([renamed]);
    let reply = s.execute("document.patch", &patch).unwrap();
    assert_eq!(stored(&s, blend).name.as_deref(), Some("renamed"));
    assert_eq!((s.preview_count(), drawn(&s, bar)), (previews, at), "a new name");
    assert_eq!(reply["revision"], s.doc().unwrap().revision, "the reply is the base of the next patch");
}

/// A live preview that no tool sent keeps the coordinates its caller gave when a `document.patch`
/// turns the key.
#[test]
fn a_callers_live_preview_in_a_key_that_a_patch_turns_goes_by_the_stored_object() {
    let mut s = session();
    let (key, _, bar) = super::boxes::quarter_turned_group(&mut s);
    let blend = s.doc().unwrap().doc.parent_of(key).unwrap();
    s.execute("object.blend.options", &json!({"id": blend.0, "orientation": "page"})).unwrap();
    s.execute("select.set", &json!({"ids": [bar.0]})).unwrap();
    s.begin_interaction("Panel").unwrap();
    s.preview("object.transform", &json!({"matrix": [1, 0, 0, 1, 10, 0]})).unwrap();
    patch_orientation(&mut s, blend, BlendOrientation::AlignToPath);
    assert_eq!(previewed(&s, "object.transform").get("drawn"), None);
    // Stored 10 to the right, the bar is drawn 10 further down.
    let moved = [(255.0, 265.0), (255.0, 295.0), (245.0, 295.0), (245.0, 265.0)].map(|(x, y)| Point::new(x, y));
    assert_at(&drawn(&s, bar), &moved, "after the patch");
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
