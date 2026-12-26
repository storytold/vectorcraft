//! The type path of area type and type on a path (#11682): Direct Selection selects it, the fill
//! and stroke commands then paint it and leave the characters as they are, and it draws behind the
//! characters on the canvas and in SVG, PDF and EPS.

use craft_geom::{Affine, Point, Rect};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, NodeKind, TextObject};
use vectorcraft_render::{RenderOptions, Renderer};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use crate::*;

const RED: [u8; 3] = [255, 0, 0];

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

/// 12 pt area type "Hi" in a 160 × 120 frame at (20, 20), nothing selected.
fn area(s: &mut Session) -> NodeId {
    let id = id_of(&s.execute("text.create", &json!({"x": 20, "y": 20, "size": 12, "area": {"width": 160, "height": 120}, "text": "Hi"})).unwrap());
    s.execute("select.none", &json!({})).unwrap();
    id
}

fn text(s: &Session, id: NodeId) -> TextObject {
    match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        k => panic!("not text: {k:?}"),
    }
}

fn type_path(s: &Session, id: NodeId) -> Appearance {
    text(s, id).type_path_appearance().cloned().unwrap_or_default()
}

fn solid(hex: &str) -> Paint {
    Paint::solid(Color::from_hex(hex).unwrap())
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// New commands refuse null optional targets and numbers without changing state; saved steps retain their old meaning.
fn execute_with_saved_nulls(s: &mut Session, command: &str, params: &Value) -> crate::Result<Value> {
    if !["ids", "id", "opacity", "weight"].iter().any(|key| params.get(*key).is_some_and(Value::is_null)) {
        return s.execute(command, params);
    }
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let undo = undo_len(s);
    let paint = s.paint.clone();
    let active = s.fill_active;
    let error = s.execute(command, params).unwrap_err();
    assert!(matches!(&error, EngineError::BadParams { cmd, .. } if cmd == command), "{command}: {error}");
    assert_eq!(s.doc().unwrap().doc, before, "{command}: live null must not edit");
    assert_eq!(s.doc().unwrap().selection, selection);
    assert_eq!(undo_len(s), undo);
    assert_eq!(s.paint, paint);
    assert_eq!(s.fill_active, active);
    s.replay(command, params)
}

/// RGB at (`x`, `y`) of `doc` rendered on white.
fn rgb(doc: &Document, x: u32, y: u32) -> [u8; 3] {
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let p = Renderer::new().render(doc, 200, 200, Affine::IDENTITY, &opts).pixel(x, y);
    [p[0], p[1], p[2]]
}

/// Pixels of `doc` rendered on white that are red, and that are dark (the characters).
fn red_and_dark(doc: &Document) -> (usize, usize) {
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let r = Renderer::new().render(doc, 200, 200, Affine::IDENTITY, &opts);
    let (mut red, mut dark) = (0, 0);
    for y in 0..200 {
        for x in 0..200 {
            let p = r.pixel(x, y);
            red += usize::from(p[0] > 200 && p[1] < 60 && p[2] < 60);
            dark += usize::from(p[0] < 80 && p[1] < 80 && p[2] < 80);
        }
    }
    (red, dark)
}

/// A click (press and release) of `tool` at `p`.
fn click(s: &mut Session, tool: &str, p: Point, mods: Mods) {
    let v = ViewInfo::default();
    s.select_tool(tool, v).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, p.x, p.y).with_mods(mods), v).unwrap();
    }
}

#[test]
fn a_selected_type_path_takes_the_fill_and_stroke_and_the_characters_keep_theirs() {
    let mut s = session();
    let id = area(&mut s);
    let runs = text(&s, id).runs;
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    assert!(s.doc().unwrap().selection.is_type_paths());
    let n = undo_len(&s);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 4})).unwrap();
    assert_eq!(undo_len(&s), n + 3, "one step each");
    assert_eq!(text(&s, id).runs, runs, "the characters keep their paint");
    let tp = type_path(&s, id);
    assert_eq!(tp.fill_paint(), solid("#ff0000"));
    assert_eq!(tp.stroke_paint(), solid("#0000ff"));
    assert_eq!(tp.stroke_width(), 4.0);
    // The proxies show the type path's paint, and the type's own appearance is unchanged.
    assert_eq!(s.proxy_paints(), (solid("#ff0000"), solid("#0000ff")));
    assert!(s.doc().unwrap().doc.node(id).unwrap().appearance.items.is_empty());
    // The same fill again changes nothing and records no step.
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    assert_eq!(undo_len(&s), n + 3);
    // An opacity goes to the type path's fill.
    s.execute("paint.setFill", &json!({"opacity": 50})).unwrap();
    assert_eq!(type_path(&s, id).fill().map(|f| f.opacity), Some(0.5));
    assert_eq!(s.proxy_opacity(false), Some(0.5));
    // Undo takes each step back; the first leaves the type path without paint.
    for _ in 0..4 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    assert!(text(&s, id).type_path_appearance().is_none());
    assert_eq!(text(&s, id).runs, runs);
}

/// An opacity-only fill edit counts only selected type paths with a fill, even when the
/// requested opacity already matches, and leaves paths without that row unchanged.
#[test]
fn type_path_fill_opacity_counts_only_paths_with_a_fill() {
    let mut s = session();
    let filled = area(&mut s);
    let empty = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [filled.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let before = type_path(&s, filled);
    let runs = (text(&s, filled).runs, text(&s, empty).runs);
    s.execute("select.typePath", &json!({"ids": [filled.0, empty.0]})).unwrap();
    let n = undo_len(&s);
    let reply = s.execute("paint.setFill", &json!({"opacity": 50})).unwrap();
    assert_eq!(reply["objects"], json!(1));
    assert!(type_path(&s, filled).fill().unwrap().opacity < before.fill().unwrap().opacity);
    assert!(text(&s, empty).type_path_appearance().is_none());
    assert_eq!(undo_len(&s), n + 1);
    let reply = s.execute("paint.setFill", &json!({"opacity": 50})).unwrap();
    assert_eq!(reply["objects"], json!(1));
    assert_eq!(undo_len(&s), n + 1, "unchanged opacity records no step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(type_path(&s, filled), before);
    assert!(text(&s, empty).type_path_appearance().is_none());
    assert_eq!((text(&s, filled).runs, text(&s, empty).runs), runs);
}

#[test]
fn swap_default_none_and_invert_act_on_the_type_path() {
    let mut s = session();
    let id = area(&mut s);
    let runs = text(&s, id).runs;
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
    s.execute("paint.swap", &json!({})).unwrap();
    assert_eq!((type_path(&s, id).fill_paint(), type_path(&s, id).stroke_paint()), (solid("#0000ff"), solid("#ff0000")));
    s.execute("paint.invert", &json!({"stroke": false})).unwrap();
    assert_eq!(type_path(&s, id).fill_paint(), solid("#ffff00"));
    s.execute("paint.default", &json!({})).unwrap();
    assert_eq!(type_path(&s, id), Appearance::default_art());
    // None on both: nothing draws, and the stroke without paint keeps its options, as on a path.
    s.execute("stroke.set", &json!({"cap": "round"})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    // The fill in front: None goes to it.
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.none", &json!({})).unwrap();
    let t = text(&s, id);
    assert!(t.type_path_appearance().is_none(), "{:?}", t.type_path_paint);
    assert!(s.doc().unwrap().doc.node(id).unwrap().type_path_shape().is_none(), "nothing to draw");
    s.execute("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
    let st = type_path(&s, id).stroke().cloned().unwrap_or_else(|| panic!("a stroke"));
    assert_eq!((st.cap, st.width), (vectorcraft_doc::LineCap::Round, 1.0), "painted again: its cap, and the 1 pt weight");
    assert_eq!(text(&s, id).runs, runs, "the characters keep their paint");
}

/// The Appearance panel's rows of a selected type path edit its own fill and stroke
/// (`appearance.setItem`); a row it doesn't have is refused.
#[test]
fn appearance_rows_of_a_type_path_edit_its_fill_and_stroke() {
    let mut s = session();
    let id = area(&mut s);
    let runs = text(&s, id).runs;
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
    s.execute("appearance.setItem", &json!({"index": 0, "color": "#00ff00", "opacity": 40})).unwrap();
    s.execute("appearance.setItem", &json!({"index": 1, "weight": 3, "visible": false})).unwrap();
    let tp = type_path(&s, id);
    assert_eq!((tp.fill_paint(), tp.fill().map(|f| f.opacity)), (solid("#00ff00"), Some(0.4)));
    assert_eq!(tp.stroke().map(|st| (st.width, st.visible)), Some((3.0, false)));
    assert!(s.execute("appearance.setItem", &json!({"index": 2, "color": "#000000"})).is_err());
    assert_eq!(text(&s, id).runs, runs, "the characters keep their paint");
}

/// Selecting a type path row validates its own stack, and ordinary paint and stroke edits use
/// that row until the selection changes or the row disappears.
#[test]
fn active_type_path_rows_target_paint_stroke_and_proxies() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 1})).unwrap();
    assert_eq!(s.appearance_item(), Some(1));
    // Put another stroke above the active one so the test distinguishes active and topmost edits.
    s.edit("Add type path stroke", |d, _| {
        let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("not text") };
        let ap = t.type_path_paint.as_deref_mut().unwrap();
        ap.items.push(ap.items[1].clone());
        Ok(())
    })
    .unwrap();
    s.execute("paint.setStroke", &json!({"color": "#00ff00", "opacity": 40})).unwrap();
    s.execute("stroke.set", &json!({"weight": 7, "profile": "lens"})).unwrap();
    let tp = type_path(&s, id);
    let active = tp.stroke_at(Some(1)).unwrap();
    let top = tp.stroke().unwrap();
    assert_eq!(active.paint, solid("#00ff00"));
    assert_ne!(active.paint, top.paint);
    assert!(active.width > top.width);
    assert_eq!(s.proxy_paints().1, active.paint);
    assert_eq!(s.proxy_source_id(true), Some((id, Some(1))));
    assert_eq!(s.proxy_opacity(true), Some(active.opacity));
    assert_eq!(s.shown_stroke().as_ref(), Some(active));
    assert!(s.edited_strokes_profiled());
    assert!(s.execute("appearance.setActiveItem", &json!({"index": 3})).is_err());
    assert_eq!(s.appearance_item(), Some(1));
    // A stroke row leaves fill edits on the topmost fill.
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    assert_eq!(type_path(&s, id).fill_paint(), solid("#ffffff"));
    s.execute("paint.editGradient", &json!({"kind": "radial"})).unwrap();
    let tp = type_path(&s, id);
    assert!(matches!(tp.stroke_at(Some(1)).unwrap().paint, Paint::Gradient(_)));
    assert_eq!(tp.stroke().unwrap().paint, top.paint);
    // Null still explicitly chooses the topmost stroke.
    s.execute("stroke.set", &json!({"item": null, "weight": 9})).unwrap();
    assert_eq!(type_path(&s, id).stroke_at(Some(1)).unwrap().width, active.width);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(s.appearance_item(), None);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 2})).unwrap();
    s.edit("Remove active type path row", |d, _| {
        let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("not text") };
        t.type_path_paint.as_deref_mut().unwrap().items.pop();
        Ok(())
    })
    .unwrap();
    assert_eq!(s.appearance_item(), None);
}

/// An implicit active index applies only when every selected type path has that kind at that index.
#[test]
fn active_type_path_rows_fall_back_when_another_target_lacks_the_kind() {
    let mut s = session();
    let a = area(&mut s);
    let b = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
    s.edit("Reorder type path rows", |d, _| {
        let NodeKind::Text(t) = &mut d.node_mut(b).unwrap().kind else { panic!("not text") };
        t.type_path_paint.as_deref_mut().unwrap().items.swap(0, 1);
        Ok(())
    })
    .unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 1})).unwrap();
    assert_eq!(s.appearance_item(), Some(1));
    s.execute("stroke.set", &json!({"weight": 6})).unwrap();
    for id in [a, b] {
        assert_eq!(type_path(&s, id).stroke().unwrap().width, 6.0);
    }
    assert!(s.execute("stroke.set", &json!({"item": 1, "weight": 8})).is_err());
}

/// A global swatch on the type path stays linked: an edit of the swatch recolors it, as it does a
/// path's fill.
#[test]
fn a_global_swatch_edit_recolors_the_type_path() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#c82828", "global": true})).unwrap();
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    s.execute("swatch.edit", &json!({"name": "Ink", "color": "#ff8800"})).unwrap();
    let Paint::Solid { color, swatch, .. } = type_path(&s, id).fill_paint() else { panic!("a solid fill") };
    assert_eq!((color, swatch.as_deref()), (Color::from_hex("#ff8800").unwrap(), Some("Ink")));
}

/// Transform Patterns moves the tiles of a pattern on the type path with the type.
#[test]
fn transform_patterns_moves_the_type_paths_pattern() {
    let mut s = session();
    let id = area(&mut s);
    let mut doc = (*s.doc().unwrap().doc).clone();
    let n = doc.node_mut(id).unwrap();
    let NodeKind::Text(t) = &mut n.kind else { panic!("not text") };
    let tile = Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY };
    t.type_path_paint = Some(Box::new(Appearance::basic(tile, Paint::None, 0.0)));
    n.transform(Affine::translate((10.0, 0.0)), vectorcraft_doc::Scaling { patterns: true, ..Default::default() });
    let NodeKind::Text(t) = &n.kind else { panic!("not text") };
    let moved = t.type_path_paint.as_ref().map(|a| a.fill_paint());
    assert_eq!(moved, Some(Paint::Pattern { pattern: "Dots".into(), xf: Affine::translate((10.0, 0.0)) }));
    assert!(vectorcraft_doc::pattern::uses_pattern(n, Some("Dots")));
}

/// Invalid type path requests leave selection and paint unchanged; ordinary selection still
/// directs subsequent paint edits to whole objects.
#[test]
fn bad_type_path_requests_are_refused() {
    let mut s = session();
    let id = area(&mut s);
    let point = id_of(&s.execute("text.create", &json!({"x": 20, "y": 180, "text": "P"})).unwrap());
    let rect = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap());
    s.execute("select.none", &json!({})).unwrap();
    for (p, what) in [
        (json!({"ids": [point.0]}), "point type"),
        (json!({"ids": [id.0, rect.0]}), "a rectangle beside it"),
        (json!({"ids": [id.0], "mode": "bogus"}), "an unknown mode"),
        (json!({"ids": [id.0], "mode": 5}), "a mode that is no string"),
        (json!({"ids": []}), "no ids"),
        (json!({}), "ids left out"),
    ] {
        assert!(s.execute("select.typePath", &p).is_err(), "{what}");
        assert!(s.doc().unwrap().selection.is_empty(), "{what}: the selection stays as it was");
    }
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    // A fill item the type path doesn't have, an opacity without a fill, and the appearance stack.
    assert!(s.execute("paint.setFill", &json!({"color": "#ff0000", "item": 3})).is_err());
    assert!(s.execute("paint.setFill", &json!({"opacity": 50})).is_err());
    assert!(s.execute("appearance.addFill", &json!({})).is_err());
    assert!(text(&s, id).type_path_paint.is_none());
    // Adding another object ends the type path selection: the fill then goes to both objects.
    s.execute("select.add", &json!({"ids": [rect.0]})).unwrap();
    assert!(!s.doc().unwrap().selection.is_type_paths());
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    assert!(text(&s, id).type_path_paint.is_none());
}

/// Saved null target keys do not bypass the refusal to edit a selected type object's appearance stack.
#[test]
fn type_path_stack_commands_refuse_null_object_targets() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let n = undo_len(&s);
    for command in ["appearance.addFill", "appearance.addStroke", "appearance.clear"] {
        for params in [json!({"ids": null}), json!({"id": null})] {
            let err = execute_with_saved_nulls(&mut s, command, &params).unwrap_err().to_string();
            assert!(err.contains("selected type paths"), "{command} {params}: {err}");
            assert_eq!(s.doc().unwrap().doc, before);
            assert_eq!(s.doc().unwrap().selection, selection);
            assert_eq!(undo_len(&s), n);
        }
    }
    s.execute("appearance.addFill", &json!({"ids": [id.0]})).unwrap();
    assert!(!s.doc().unwrap().doc.node(id).unwrap().appearance.items.is_empty(), "explicit ids still edit the type object");
    assert_eq!(type_path(&s, id).fill_paint(), solid("#ff0000"));
}

/// Type path appearance, recoloring, stroke options, and weight steps reject invalid targeting parameters before
/// changing the document, selection, or undo history.
#[test]
fn type_path_paint_routes_validate_target_and_aligned() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 7})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let n = undo_len(&s);
    for cmd in [
        "paint.setFill",
        "paint.setStroke",
        "appearance.setItem",
        "paint.invert",
        "paint.complement",
        "stroke.set",
        "stroke.weightUp",
        "stroke.weightDown",
    ] {
        for (key, value) in [("target", json!("bogus")), ("target", json!(5)), ("aligned", json!("true")), ("aligned", json!(1))] {
            let mut p = match cmd {
                "paint.setFill" | "paint.setStroke" => json!({"color": "#00ff00"}),
                "appearance.setItem" => json!({"index": 0, "color": "#00ff00"}),
                "stroke.set" => json!({"weight": 7}),
                "stroke.weightUp" | "stroke.weightDown" => json!({}),
                _ => json!({"stroke": false}),
            };
            p[key] = value;
            let err = s.execute(cmd, &p).unwrap_err().to_string();
            assert!(err.contains(key), "{cmd} {p}: {err}");
            assert_eq!(s.doc().unwrap().doc, before, "{cmd} {p}");
            assert_eq!(s.doc().unwrap().selection, selection);
            assert_eq!(undo_len(&s), n);
        }
    }
}

/// Perspective, hidden, and locked type paths are refused atomically, including after a valid
/// ID and for each selection mode, without replacing a previous type path selection.
#[test]
fn uneditable_and_perspective_type_paths_preserve_selection() {
    for reason in ["perspective", "hidden", "locked"] {
        let mut s = session();
        let previous = area(&mut s);
        let valid = area(&mut s);
        let invalid = area(&mut s);
        s.edit("Prepare unselectable type", |d, _| {
            let node = d.node_mut(invalid).unwrap();
            match reason {
                "perspective" => node.extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment::new("left", 0.0))),
                "hidden" => node.visible = false,
                "locked" => node.locked = true,
                _ => panic!("unknown reason {reason}"),
            }
            Ok(())
        })
        .unwrap();
        s.execute("select.typePath", &json!({"ids": [previous.0]})).unwrap();
        let before = s.doc().unwrap().selection.clone();
        for mode in ["set", "add", "toggle"] {
            for ids in [vec![invalid.0], vec![valid.0, invalid.0]] {
                let err = s.execute("select.typePath", &json!({"ids": ids, "mode": mode})).unwrap_err().to_string();
                assert!(err.contains(reason), "{reason} {mode}: {err}");
                assert_eq!(s.doc().unwrap().selection, before, "{reason} {mode}");
            }
        }
    }
}

/// Attaching selected type to perspective ends type path mode, so subsequent paint follows the
/// ordinary object selection route and cannot write a hidden type path appearance.
#[test]
fn perspective_attachment_returns_type_path_paint_to_the_ordinary_route() {
    let mut original = session();
    let id = area(&mut original);
    let input = original.doc().unwrap().doc.as_ref().clone();
    let mut ordinary = None;
    for select_path in [false, true] {
        let mut s = session();
        s.edit("Use the same perspective input", |d, _| {
            *d = input.clone();
            Ok(())
        })
        .unwrap();
        let command = if select_path { "select.typePath" } else { "select.set" };
        s.execute(command, &json!({"ids": [id.0]})).unwrap();
        s.execute("perspective.attach", &json!({"plane": "left"})).unwrap();
        assert!(s.doc().unwrap().doc.node(id).unwrap().extras().perspective.is_some());
        assert_eq!(s.doc().unwrap().selection.objects, [id]);
        assert!(s.doc().unwrap().selection.type_paths.is_empty());
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        assert!(text(&s, id).type_path_paint.is_none());
        let after = s.doc().unwrap().doc.clone();
        if let Some(expected) = &ordinary {
            assert_eq!(&after, expected, "painting after attachment matches ordinary object selection");
        } else {
            ordinary = Some(after);
        }
    }
}

/// Invalid blend names and non-string blends in a type path appearance row are refused before
/// a valid opacity can change the document, selection, or undo history.
#[test]
fn type_path_appearance_refuses_invalid_blends_atomically() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let n = undo_len(&s);
    for blend in [json!("bogus"), json!(42)] {
        let params = json!({"index": 0, "opacity": 40, "blend": blend});
        let err = s.execute("appearance.setItem", &params).unwrap_err().to_string();
        assert!(err.contains(&format!("unknown blend mode {blend}")), "{params}: {err}");
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(s.doc().unwrap().selection, selection);
        assert_eq!(undo_len(&s), n);
    }
}

/// Group Selection adds another area frame with Shift, paints both type paths without changing
/// characters, and removes one with Shift while retaining the other type path selection.
#[test]
fn group_selection_shift_click_keeps_type_path_paint_targets() {
    let mut s = session();
    let a = area(&mut s);
    let b = id_of(&s.execute("text.create", &json!({"x": 20, "y": 150, "size": 12, "area": {"width": 160, "height": 40}, "text": "B"})).unwrap());
    let runs = [text(&s, a).runs, text(&s, b).runs];
    s.execute("select.none", &json!({})).unwrap();
    let shift = Mods { shift: true, ..Mods::default() };
    click(&mut s, "groupSelection", Point::new(180.0, 100.0), shift);
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    assert!(s.doc().unwrap().selection.is_type_paths());
    click(&mut s, "groupSelection", Point::new(180.0, 170.0), shift);
    assert_eq!(s.doc().unwrap().selection.objects, vec![a, b]);
    assert!(s.doc().unwrap().selection.is_type_paths());
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    for (id, runs) in [a, b].into_iter().zip(runs) {
        assert_eq!(type_path(&s, id).fill_paint(), solid("#ff0000"));
        assert_eq!(text(&s, id).runs, runs);
    }
    click(&mut s, "groupSelection", Point::new(180.0, 100.0), shift);
    assert_eq!(s.doc().unwrap().selection.objects, vec![b]);
    assert!(s.doc().unwrap().selection.is_type_paths());
}

/// Removing a selected type path through `select.toggle` keeps paint edits on the remaining
/// type path and leaves both objects' character styles unchanged.
#[test]
fn toggling_off_a_type_path_preserves_the_remaining_type_path_selection() {
    let mut s = session();
    let a = area(&mut s);
    let b = area(&mut s);
    let runs = [text(&s, a).runs, text(&s, b).runs];
    s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("select.toggle", &json!({"ids": [a.0]})).unwrap();
    let selection = &s.doc().unwrap().selection;
    assert_eq!(selection.objects, vec![b]);
    assert!(selection.is_type_paths());
    assert!(!selection.type_paths.contains(&a));
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    assert_eq!(type_path(&s, b).fill_paint(), solid("#ff0000"));
    assert!(text(&s, a).type_path_paint.is_none());
    assert_eq!([text(&s, a).runs, text(&s, b).runs], runs);
    s.execute("select.toggle", &json!({"id": b.0})).unwrap();
    assert!(s.doc().unwrap().selection.is_empty());
    assert!(!s.doc().unwrap().selection.is_type_paths());
}

#[test]
fn shift_adds_a_type_path_and_toggle_takes_it_away() {
    let mut s = session();
    let a = area(&mut s);
    let b = id_of(&s.execute("text.create", &json!({"x": 20, "y": 150, "size": 12, "area": {"width": 160, "height": 40}, "text": "B"})).unwrap());
    s.execute("select.typePath", &json!({"ids": [a.0]})).unwrap();
    s.execute("select.typePath", &json!({"ids": [b.0], "mode": "add"})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![a, b]);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    assert_eq!(type_path(&s, a).fill_paint(), solid("#ff0000"));
    assert_eq!(type_path(&s, b).fill_paint(), solid("#ff0000"));
    s.execute("select.typePath", &json!({"ids": [a.0], "mode": "toggle"})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![b]);
    assert!(s.doc().unwrap().selection.is_type_paths());
}

fn select_type_paths(s: &mut Session, ids: &[NodeId], mode: &str) {
    let ids: Vec<u64> = ids.iter().map(|id| id.0).collect();
    s.execute("select.typePath", &json!({"ids": ids, "mode": mode})).unwrap();
}

fn selection(s: &Session) -> vectorcraft_doc::Selection {
    s.doc().unwrap().selection.clone()
}

/// Three area type objects and a ruler guide at x = 10; the type paths of the first two are
/// selected with the guide.
fn two_type_paths_and_a_guide() -> (Session, [NodeId; 3]) {
    let mut s = session();
    let ids = [(); 3].map(|_| area(&mut s));
    s.execute("guide.add", &json!({"vertical": true, "pos": 10})).unwrap();
    select_type_paths(&mut s, &ids[..2], "set");
    s.execute("guide.select", &json!({"indexes": [0], "toggle": true})).unwrap();
    (s, ids)
}

/// `select.typePath` with mode add or toggle keeps the selected ruler guides, and the key object
/// while it stays selected together with another object or a guide, as `select.add` and
/// `select.toggle` do; mode set drops them.
#[test]
fn adding_a_type_path_keeps_the_key_object_and_the_selected_guides() {
    let (mut s, [a, b, c]) = two_type_paths_and_a_guide();
    s.execute("select.key", &json!({"id": a.0})).unwrap();
    select_type_paths(&mut s, &[c], "add");
    let sel = selection(&s);
    assert_eq!(sel.objects, [a, b, c]);
    assert!(sel.is_type_paths());
    assert_eq!((sel.key, super::selected_guides(&s)), (Some(a), vec![0]));
    // Adding what is selected, and a refused request, change nothing.
    let n = undo_len(&s);
    select_type_paths(&mut s, &[b], "add");
    assert_eq!((selection(&s), undo_len(&s)), (sel.clone(), n));
    for mode in ["add", "toggle"] {
        s.execute("select.typePath", &json!({"ids": [b.0, u64::MAX], "mode": mode})).unwrap_err();
        assert_eq!(selection(&s), sel, "{mode}");
    }
    select_type_paths(&mut s, &[b], "toggle");
    assert_eq!((selection(&s).objects, selection(&s).key), (vec![a, c], Some(a)));
    select_type_paths(&mut s, &[a, b], "toggle");
    assert_eq!((selection(&s).objects, selection(&s).key), (vec![c, b], None), "the key object left");
    assert_eq!(super::selected_guides(&s), [0]);
    s.execute("select.key", &json!({"id": b.0})).unwrap();
    select_type_paths(&mut s, &[c], "toggle");
    assert_eq!((selection(&s).objects, selection(&s).key), (vec![b], Some(b)), "alone with the guide");
    select_type_paths(&mut s, &[a, b], "set");
    assert_eq!((selection(&s).objects, selection(&s).key), (vec![a, b], None));
    assert!(selection(&s).guides.is_empty(), "a new selection");
    s.execute("select.key", &json!({"id": a.0})).unwrap();
    select_type_paths(&mut s, &[b], "toggle");
    assert_eq!((selection(&s).objects, selection(&s).key), (vec![a], None), "alone, without a guide");
}

/// A key guide stays the key while type paths join and leave the selection, until none is left to
/// line up on it.
#[test]
fn adding_a_type_path_keeps_the_key_guide() {
    let (mut s, [a, b, c]) = two_type_paths_and_a_guide();
    s.execute("select.key", &json!({"guide": 0})).unwrap();
    for (ids, mode, left) in [(&[c][..], "add", 3), (&[a][..], "toggle", 2)] {
        select_type_paths(&mut s, ids, mode);
        assert_eq!((selection(&s).objects.len(), super::key_guide(&s)), (left, Some(0)), "{mode}");
    }
    select_type_paths(&mut s, &[b, c], "toggle");
    assert!(selection(&s).is_empty());
    assert_eq!((super::selected_guides(&s), super::key_guide(&s)), (vec![0], None));
}

/// Undo brings back the key object and the guides selected when the undone edit was made, and
/// playing the recorded commands gives the same selection.
#[test]
fn undo_and_playback_give_back_the_key_object_and_guides_of_added_type_paths() {
    let (mut s, [a, b, c]) = two_type_paths_and_a_guide();
    s.execute("select.key", &json!({"id": a.0})).unwrap();
    select_type_paths(&mut s, &[c], "add");
    let before = selection(&s);
    assert_eq!((before.objects.as_slice(), before.key, before.guides.len()), ([a, b, c].as_slice(), Some(a), 1));
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(selection(&s), before);
    // The selection given back after another one is recorded with its key object and guides.
    s.execute("select.none", &json!({})).unwrap();
    let uid = s.doc().unwrap().uid;
    s.restore_selection(uid, before.clone()).unwrap();
    assert_eq!(selection(&s), before);
    select_type_paths(&mut s, &[b], "toggle");
    let mut replayed = Session::new();
    for (id, params) in s.journal.iter() {
        replayed.replay(id, params).unwrap();
    }
    assert_eq!(selection(&replayed), selection(&s));
    assert_eq!((selection(&replayed).key, super::selected_guides(&replayed)), (Some(a), vec![0]));
}

/// With only ruler guides selected, Shift-clicks on area type frames select their type paths beside
/// the guides, and a Shift-click on a selected one takes that type path away alone.
#[test]
fn shift_clicks_on_frames_keep_the_selected_guides() {
    let shift = Mods { shift: true, ..Mods::default() };
    for tool in ["directSelection", "groupSelection"] {
        let mut s = session();
        let a = area(&mut s);
        let b = id_of(&s.execute("text.create", &json!({"x": 20, "y": 150, "size": 12, "area": {"width": 160, "height": 40}, "text": "B"})).unwrap());
        s.execute("guide.add", &json!({"vertical": true, "pos": 10})).unwrap();
        s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
        assert!(selection(&s).is_empty());
        for (at, objects) in [(100.0, vec![a]), (170.0, vec![a, b]), (100.0, vec![b])] {
            click(&mut s, tool, Point::new(180.0, at), shift);
            assert_eq!(selection(&s).objects, objects, "{tool}");
            assert!(selection(&s).is_type_paths(), "{tool}");
            assert_eq!(super::selected_guides(&s), [0], "{tool}");
        }
    }
}

#[test]
fn direct_selection_on_the_frame_selects_the_type_path() {
    let mut s = session();
    let id = area(&mut s);
    // The frame's right edge, away from the characters.
    let edge = Point::new(180.0, 100.0);
    click(&mut s, "directSelection", edge, Mods::default());
    assert_eq!(s.doc().unwrap().selection.objects, vec![id]);
    assert!(s.doc().unwrap().selection.type_paths.contains(&id));
    // Group Selection too.
    s.execute("select.none", &json!({})).unwrap();
    click(&mut s, "groupSelection", edge, Mods::default());
    assert!(s.doc().unwrap().selection.type_paths.contains(&id));
    // Type selected whole stays selected whole when its frame is clicked.
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    click(&mut s, "directSelection", edge, Mods::default());
    assert!(!s.doc().unwrap().selection.is_type_paths());
}

#[test]
fn the_type_path_draws_behind_the_characters_on_the_canvas_and_in_svg_pdf_and_eps() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    assert_eq!(rgb(&doc, 150, 120), RED, "inside the frame");
    assert_eq!(rgb(&doc, 190, 190), [255, 255, 255], "outside it");
    let (red, dark) = red_and_dark(&doc);
    assert!(dark > 0, "the characters draw over the frame's fill");
    let svg = vectorcraft_svg::export(&doc, &Default::default());
    let pdf = vectorcraft_pdf::export(&doc, &Default::default()).unwrap();
    for (what, out) in [("SVG", vectorcraft_svg::import(&svg).unwrap()), ("PDF", vectorcraft_pdf::import(&pdf).unwrap())] {
        assert_eq!(rgb(&out, 150, 120), RED, "{what}");
        let (r, d) = red_and_dark(&out);
        assert!(r.abs_diff(red) * 20 < red && d > 0, "{what}: {r} red, {d} dark against the canvas's {red}, {dark}");
    }
    let board = doc.artboards[0].rect;
    let opts = vectorcraft_eps::EpsOptions { region: board, origin: Point::new(board.x0, board.y1), ..Default::default() };
    let eps = vectorcraft_eps::export(&doc, &opts, None, None).unwrap();
    let (r, d) = red_and_dark(&vectorcraft_eps::import(&eps.bytes).unwrap().document);
    assert!(r.abs_diff(red) * 20 < red && d > 0, "EPS: {r} red, {d} dark against the canvas's {red}, {dark}");
}

/// A viewport that misses the characters and frame still draws the type path's shadow.
#[test]
fn a_type_path_shadow_reaches_a_viewport_outside_the_text_bounds() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let mut doc = (*s.doc().unwrap().doc).clone();
    let viewport = Rect::new(300.0, 0.0, 500.0, 200.0);
    let bounds = doc.node(id).unwrap().visual_bounds().unwrap();
    assert!(bounds.x1 < viewport.x0, "the viewport misses the text and its frame");
    let dark_pixels = |doc: &Document| {
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
        let image = Renderer::new().render(doc, 200, 200, Affine::translate((-viewport.x0, -viewport.y0)), &opts);
        let mut dark = 0;
        for y in 0..200 {
            for x in 0..200 {
                let p = image.pixel(x, y);
                dark += usize::from(p[0] < 80 && p[1] < 80 && p[2] < 80);
            }
        }
        dark
    };
    assert_eq!(dark_pixels(&doc), 0, "without the effect nothing reaches the viewport");
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
    t.type_path_paint.as_deref_mut().unwrap().effects.push(vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: json!({"x": 300, "y": 0, "blur": 0, "opacity": 100}),
        visible: true,
    });
    assert!(dark_pixels(&doc) > 0, "the type path's shadow reaches the viewport");
}

/// A stored type path stroke grows ordinary type bounds but contributes nothing in perspective.
#[test]
fn perspective_type_bounds_ignore_the_stored_type_path_stroke() {
    let mut s = session();
    let id = area(&mut s);
    let mut plain = s.doc().unwrap().doc.node(id).unwrap().clone();
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 100})).unwrap();
    let mut stroked = s.doc().unwrap().doc.node(id).unwrap().clone();
    assert!(stroked.visual_bounds().unwrap().width() > plain.visual_bounds().unwrap().width());
    let attachment = Some(Box::new(vectorcraft_doc::PerspectiveAttachment::new("left", 0.0)));
    plain.extras_mut().perspective = attachment.clone();
    stroked.extras_mut().perspective = attachment;
    assert!(stroked.type_path_shape().is_none(), "the stored type path does not draw in perspective");
    assert_eq!(stroked.visual_bounds(), plain.visual_bounds());
}

#[test]
fn the_type_paths_stroke_reaches_into_the_visual_bounds_and_scales_with_the_type() {
    let mut s = session();
    let id = area(&mut s);
    let before = s.doc().unwrap().doc.node(id).unwrap().visual_bounds().unwrap();
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 10})).unwrap();
    let b = s.doc().unwrap().doc.node(id).unwrap().visual_bounds().unwrap();
    assert!(b.x1 - before.x1 >= 5.0 - 1e-9 && before.y0 - b.y0 >= 5.0 - 1e-9, "{before:?} → {b:?}");
    let mut doc = (*s.doc().unwrap().doc).clone();
    let n = doc.node_mut(id).unwrap();
    n.transform(Affine::scale(2.0), vectorcraft_doc::Scaling { strokes: true, ..Default::default() });
    let NodeKind::Text(t) = &n.kind else { panic!("not text") };
    assert_eq!(t.type_path_appearance().map(Appearance::stroke_width), Some(20.0), "Scale Strokes & Effects scales it");
    let frame = t.type_path_outline().and_then(|p| p.bounds()).unwrap();
    let want = Rect::new(40.0, 40.0, 360.0, 280.0);
    assert!((frame.x0 - want.x0).abs() + (frame.y0 - want.y0).abs() + (frame.x1 - want.x1).abs() + (frame.y1 - want.y1).abs() < 1e-6, "{frame:?}");
}

#[test]
fn gradient_edits_paint_the_selected_type_path_and_leave_the_runs_unchanged() {
    let mut s = session();
    let id = area(&mut s);
    let original = text(&s, id);
    let frame = original.type_path_outline().unwrap().bounds().unwrap();
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    let ramp = json!({"stroke": false, "kind": "radial", "aspect": 60,
        "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]});
    let reply = s.execute("paint.editGradient", &ramp).unwrap();
    assert_eq!(reply["ids"], json!([id.0]));
    let Paint::Gradient(g) = type_path(&s, id).fill_paint() else { panic!("a gradient fill") };
    assert_eq!(g.gradient.kind, vectorcraft_color::GradientKind::Radial);
    assert_eq!(g.gradient.stops[0].color, Color::from_hex("#ff0000").unwrap());
    assert!(frame.contains(g.resolve(frame).start));
    let n = undo_len(&s);
    s.execute("paint.editGradient", &ramp).unwrap();
    assert_eq!(undo_len(&s), n, "an unchanged gradient records no step");
    let geom = json!({"stroke": false, "item": 0, "start": [frame.x0, frame.y0], "end": [frame.x1, frame.y1]});
    s.execute("paint.setGradientGeom", &geom).unwrap();
    let Paint::Gradient(g) = type_path(&s, id).fill_paint() else { panic!("a gradient fill") };
    let placed = g.geom.unwrap();
    assert_eq!(placed.start, Point::new(frame.x0, frame.y0));
    assert_eq!(placed.end, Point::new(frame.x1, frame.y1));
    let n = undo_len(&s);
    s.execute("paint.setGradientGeom", &geom).unwrap();
    assert_eq!(undo_len(&s), n, "an unchanged vector records no step");
    for command in ["paint.editGradient", "paint.setGradientGeom"] {
        assert!(s.execute(command, &json!({"stroke": false, "item": 9})).is_err());
    }
    s.execute("paint.setStroke", &json!({"color": "#ff0000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 10})).unwrap();
    let fill = type_path(&s, id).fill_paint();
    let bounds = type_path(&s, id).stroke().unwrap().paint_bounds(frame);
    s.execute("paint.editGradient", &json!({"item": 1, "kind": "radial", "aspect": 70})).unwrap();
    let Paint::Gradient(mut g) = type_path(&s, id).stroke_paint() else { panic!("a gradient stroke") };
    let placed = g.geom.unwrap();
    g.geom = None;
    assert_eq!(placed.start, g.resolve(bounds).start);
    assert_eq!(placed.end, g.resolve(bounds).end);
    assert_eq!(type_path(&s, id).stroke().unwrap().width, 10.0);
    s.execute("paint.setGradientGeom", &json!({"item": 1, "start": [frame.x0, frame.y0], "end": [frame.x1, frame.y1]})).unwrap();
    let Paint::Gradient(g) = type_path(&s, id).stroke_paint() else { panic!("a gradient stroke") };
    assert_eq!(g.geom.unwrap().end, Point::new(frame.x1, frame.y1));
    assert_eq!(type_path(&s, id).fill_paint(), fill, "an explicit stroke row keeps the fill");
    assert_eq!(text(&s, id).runs, original.runs);
}

/// Saved null target keys leave the active type path stroke row in charge of both gradient commands,
/// even with the Fill proxy in front.
#[test]
fn type_path_gradient_edits_with_null_targets_use_the_active_row_kind() {
    for (cmd, edit) in [("paint.editGradient", json!({"kind": "radial"})), ("paint.setGradientGeom", json!({"start": [20, 20], "end": [180, 140]}))] {
        for target in [json!({"ids": null}), json!({"id": null}), json!({"ids": null, "id": null})] {
            let mut s = session();
            let id = area(&mut s);
            let runs = text(&s, id).runs;
            s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
            s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
            s.execute("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
            s.execute("appearance.setActiveItem", &json!({"index": 1})).unwrap();
            s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
            assert!(s.fill_active);
            assert_eq!(s.appearance_item(), Some(1));
            let before = type_path(&s, id);
            let mut params = target;
            params.as_object_mut().unwrap().extend(edit.as_object().unwrap().clone());
            execute_with_saved_nulls(&mut s, cmd, &params).unwrap();
            let after = type_path(&s, id);
            assert!(matches!(after.stroke_at(Some(1)).unwrap().paint, Paint::Gradient(_)), "{cmd}: {params}");
            assert_eq!(after.fill_paint(), before.fill_paint(), "{cmd}: {params}");
            assert_eq!(text(&s, id).runs, runs);
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(type_path(&s, id), before);
        }
    }
}

/// Both gradient commands repaint a stroke cleared with None using the shared default weight,
/// keep its other options and the characters, and restore the cleared row on Undo.
#[test]
fn type_path_gradients_restore_the_weight_of_a_cleared_stroke() {
    for (cmd, params) in [
        ("paint.editGradient", json!({"item": 1, "kind": "radial", "aspect": 60})),
        ("paint.setGradientGeom", json!({"item": 1, "start": [20, 20], "end": [180, 140]})),
    ] {
        let mut s = session();
        let id = area(&mut s);
        let runs = text(&s, id).runs;
        s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        s.execute("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
        s.execute("stroke.set", &json!({"weight": 4, "cap": "round"})).unwrap();
        s.execute("paint.none", &json!({})).unwrap();
        let cleared = type_path(&s, id);
        let old = cleared.stroke_at(Some(1)).unwrap();
        assert!(old.paint.is_none());
        assert_eq!(old.width, 0.0);
        let n = undo_len(&s);
        s.execute(cmd, &params).unwrap();
        let after = type_path(&s, id);
        let stroke = after.stroke_at(Some(1)).unwrap();
        assert!(matches!(stroke.paint, Paint::Gradient(_)), "{cmd}");
        assert!(stroke.width > old.width, "{cmd}: the stroke paints with a positive weight");
        assert_eq!(stroke.cap, old.cap);
        assert_eq!(after.fill_paint(), cleared.fill_paint());
        assert_eq!(text(&s, id).runs, runs);
        assert_eq!(undo_len(&s), n + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(type_path(&s, id), cleared);
    }
}

/// Selected type paths fit gradients to their own paint bounds by default, while a selection
/// span gives every path the same placed vector across their union, including stroke widths.
#[test]
fn type_path_gradients_span_selection_or_each_path() {
    use vectorcraft_color::{GradientGeom, GradientKind};
    for fill in [true, false] {
        let mut s = session();
        let a = area(&mut s);
        let b = id_of(&s.execute("text.create", &json!({"x": 300, "y": 60, "size": 12, "area": {"width": 100, "height": 80}, "text": "B"})).unwrap());
        let ids = [a, b];
        if !fill {
            for (id, weight) in ids.into_iter().zip([10, 30]) {
                s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
                s.execute("paint.setStroke", &json!({"color": "#ff0000"})).unwrap();
                s.execute("stroke.set", &json!({"weight": weight})).unwrap();
            }
        }
        s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
        let bounds = ids.map(|id| {
            let frame = text(&s, id).type_path_outline().unwrap().bounds().unwrap();
            if fill { frame } else { type_path(&s, id).stroke().unwrap().paint_bounds(frame) }
        });
        let cmd = if fill { "paint.setFill" } else { "paint.setStroke" };
        s.execute(cmd, &json!({"gradient": {"kind": "linear"}})).unwrap();
        let mut vectors = Vec::new();
        for (id, bounds) in ids.into_iter().zip(bounds) {
            let ap = type_path(&s, id);
            let paint = if fill { ap.fill_paint() } else { ap.stroke_paint() };
            let Paint::Gradient(g) = paint else { panic!("a gradient") };
            let vector = g.resolve(bounds);
            let want = GradientGeom::fit(GradientKind::Linear, bounds, 0.0);
            assert!(vector.start.distance(want.start) < 1e-9);
            assert!(vector.end.distance(want.end) < 1e-9);
            vectors.push(vector);
        }
        assert_ne!(vectors[0], vectors[1], "the default span fits each path separately");
        let n = undo_len(&s);
        s.execute(cmd, &json!({"gradient": {"kind": "linear"}, "span": "selection"})).unwrap();
        assert_eq!(undo_len(&s), n + 1, "one edit paints both paths");
        let want = GradientGeom::fit(GradientKind::Linear, bounds[0].union(bounds[1]), 0.0);
        for id in ids {
            let ap = type_path(&s, id);
            let paint = if fill { ap.fill_paint() } else { ap.stroke_paint() };
            let Paint::Gradient(g) = paint else { panic!("a gradient") };
            let vector = g.geom.expect("a selection span places the gradient");
            assert!(vector.start.distance(want.start) < 1e-9);
            assert!(vector.end.distance(want.end) < 1e-9);
        }
    }
}

/// An invalid span on selected type paths fails without changing their paint or undo history.
#[test]
fn type_path_gradients_refuse_invalid_span_without_an_undo_step() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    let before = type_path(&s, id);
    let n = undo_len(&s);
    for cmd in ["paint.setFill", "paint.setStroke"] {
        assert!(s.execute(cmd, &json!({"gradient": {"kind": "linear"}, "span": "invalid"})).is_err());
        assert_eq!(undo_len(&s), n);
        assert_eq!(type_path(&s, id), before);
    }
}

#[test]
fn create_outlines_keeps_a_painted_type_path_behind_the_characters() {
    let mut plain = session();
    let plain_id = area(&mut plain);
    plain.execute("select.typePath", &json!({"ids": [plain_id.0]})).unwrap();
    let reply = plain.execute("type.createOutlines", &json!({})).unwrap();
    let plain_doc = &plain.doc().unwrap().doc;
    let plain_group = plain_doc.node(NodeId(reply["ids"][0].as_u64().unwrap())).unwrap();
    let NodeKind::Group { children: plain_children, .. } = &plain_group.kind else { panic!("an outline group") };
    assert!(!plain_children.is_empty());

    let mut s = session();
    let id = area(&mut s);
    let frame = text(&s, id).type_path_outline().unwrap().bounds().unwrap();
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let reply = s.execute("type.createOutlines", &json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let group = doc.node(NodeId(reply["ids"][0].as_u64().unwrap())).unwrap();
    let NodeKind::Group { children, .. } = &group.kind else { panic!("an outline group") };
    assert_eq!(children.len(), plain_children.len() + 1, "only painted type paths add artwork");
    let path = &children[0];
    assert!(matches!(path.kind, NodeKind::Path { .. }));
    assert_eq!(path.appearance.fill_paint(), solid("#ff0000"));
    assert_eq!(path.geometric_bounds(), Some(frame));
    assert_ne!(path.id, id);
    assert_ne!(path.id, group.id);
    for (outlined, plain) in children[1..].iter().zip(plain_children) {
        assert_eq!(outlined.kind, plain.kind);
        assert_eq!(outlined.appearance, plain.appearance);
        assert_ne!(outlined.id, path.id);
    }
}

/// Mixed stroke values follow the active lower row, and fall back to the top row when another
/// selected type path lacks a stroke at that index.
#[test]
fn type_path_mixed_strokes_follow_the_active_row() {
    let mut s = session();
    let a = area(&mut s);
    let b = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 2})).unwrap();
    s.edit("Prepare lower stroke rows", |d, _| {
        for id in [a, b] {
            let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("not text") };
            let ap = t.type_path_paint.as_deref_mut().unwrap();
            ap.items.push(ap.items[1].clone());
        }
        let NodeKind::Text(t) = &mut d.node_mut(b).unwrap().kind else { panic!("not text") };
        t.type_path_paint.as_deref_mut().unwrap().stroke_at_mut(Some(1)).unwrap().width = 6.0;
        Ok(())
    })
    .unwrap();
    assert!(!s.stroke_mixed().weight, "the top strokes match");
    s.execute("appearance.setActiveItem", &json!({"index": 1})).unwrap();
    assert!(s.stroke_mixed().weight, "the active lower strokes differ");
    assert_eq!(s.shown_stroke().unwrap(), type_path(&s, a).stroke_at(Some(1)).unwrap().clone());
    s.edit("Move the second lower stroke", |d, _| {
        let NodeKind::Text(t) = &mut d.node_mut(b).unwrap().kind else { panic!("not text") };
        t.type_path_paint.as_deref_mut().unwrap().items.swap(0, 1);
        Ok(())
    })
    .unwrap();
    assert!(!s.stroke_mixed().weight, "an incompatible active row falls back to the matching top strokes");
}

#[test]
fn stroke_inspection_reads_selected_type_paths() {
    let mut s = session();
    let a = area(&mut s);
    let b = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
    assert!(s.shown_stroke().is_none(), "no type path stroke yet");
    s.execute("stroke.set", &json!({"weight": 7, "profile": "lens"})).unwrap();
    let shown = s.shown_stroke().unwrap();
    assert_eq!(shown.width, 7.0);
    assert!(shown.profile.is_some());
    assert!(s.edited_strokes_profiled());
    assert!(!s.doc().unwrap().stroke_mixed().weight);
    s.execute("select.typePath", &json!({"ids": [b.0]})).unwrap();
    s.execute("stroke.set", &json!({"weight": 3, "profile": "uniform"})).unwrap();
    assert!(!s.edited_strokes_profiled());
    s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
    assert!(s.doc().unwrap().stroke_mixed().weight);
    assert!(s.edited_strokes_profiled());
    s.edit("Brush", |d, _| {
        for id in [a, b] {
            let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("not text") };
            t.type_path_paint.as_deref_mut().unwrap().stroke_mut().unwrap().brush = Some("Bristle Round".into());
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(s.brushed_strokes_profiled(), Some(true));
    s.execute("select.typePath", &json!({"ids": [b.0]})).unwrap();
    assert_eq!(s.brushed_strokes_profiled(), Some(false));
    // A type path without a stroke has no profile to inspect.
    s.edit("Remove type path paint", |d, _| {
        let NodeKind::Text(t) = &mut d.node_mut(b).unwrap().kind else { panic!("not text") };
        t.type_path_paint = None;
        Ok(())
    })
    .unwrap();
    assert!(s.shown_stroke().is_none());
    assert!(s.brushed_strokes_profiled().is_none());
    assert!(!s.edited_strokes_profiled());
}

#[test]
fn weight_steps_edit_only_type_paths_in_one_undo_step() {
    let mut s = session();
    let a = area(&mut s);
    let b = area(&mut s);
    let runs = [text(&s, a).runs, text(&s, b).runs];
    s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
    let n = undo_len(&s);
    s.execute("stroke.weightUp", &json!({})).unwrap();
    assert_eq!(undo_len(&s), n, "a missing stroke stays missing");
    s.execute("stroke.set", &json!({"weight": 7})).unwrap();
    let n = undo_len(&s);
    s.execute("stroke.weightUp", &json!({})).unwrap();
    assert_eq!(undo_len(&s), n + 1);
    for id in [a, b] {
        assert!(type_path(&s, id).stroke().unwrap().width > 7.0);
    }
    s.execute("stroke.weightDown", &json!({})).unwrap();
    assert_eq!(undo_len(&s), n + 2);
    for (id, runs) in [a, b].into_iter().zip(runs) {
        assert_eq!(type_path(&s, id).stroke().unwrap().width, 7.0);
        assert_eq!(text(&s, id).runs, runs);
    }
    s.execute("stroke.set", &json!({"weight": 0})).unwrap();
    let n = undo_len(&s);
    s.execute("stroke.weightDown", &json!({})).unwrap();
    assert_eq!(undo_len(&s), n, "the minimum weight records no change");
}

/// Row transparency changes only the selected type path's paint, with one undo step and no step
/// for an unchanged row; the active-row readers report that row's values.
#[test]
fn transparency_edits_the_type_path_row_and_preserves_the_type() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("transparency.set", &json!({"ids": [id.0], "opacity": 75})).unwrap();
    let original = text(&s, id);
    let object = s.doc().unwrap().doc.node(id).unwrap().clone();
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let before = type_path(&s, id);
    let n = undo_len(&s);
    let params = json!({"item": 0, "opacity": 40, "blend": "Multiply"});
    s.execute("transparency.set", &params).unwrap();
    assert_eq!(undo_len(&s), n + 1);
    let ap = type_path(&s, id);
    assert_eq!(ap.fill().unwrap().opacity, 0.4);
    assert_eq!(ap.fill().unwrap().blend, vectorcraft_color::BlendMode::Multiply);
    assert_eq!(text(&s, id).runs, original.runs);
    let after = s.doc().unwrap().doc.node(id).unwrap();
    assert_eq!(after.opacity, object.opacity);
    assert_eq!(after.appearance, object.appearance);
    s.execute("transparency.set", &params).unwrap();
    assert_eq!(undo_len(&s), n + 1, "an unchanged row records no undo step");
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    assert_eq!(s.appearance_item_transparency(), Some((0.4, vectorcraft_color::BlendMode::Multiply)));
    assert_eq!(s.proxy_opacity(false), Some(0.4));
    s.execute("transparency.set", &json!({"opacity": 40, "blend": "Multiply"})).unwrap();
    assert_eq!(undo_len(&s), n + 1, "the active row is the same target");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(type_path(&s, id), before);
}

/// Invalid blend values and transparency requests without non-null opacity or blend leave the
/// document, selection, and undo history unchanged, even with valid opacity beside an invalid blend.
#[test]
fn type_path_transparency_refuses_invalid_blends_and_missing_values() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let n = undo_len(&s);
    for (params, message) in [
        (json!({"item": 0, "opacity": 40, "blend": "bogus"}), "unknown blend mode"),
        (json!({"item": 0, "opacity": 40, "blend": 42}), "unknown blend mode"),
        (json!({"item": 0}), "give opacity or blend"),
        (json!({"item": 0, "opacity": null}), "give opacity or blend"),
        (json!({"item": 0, "blend": null}), "give opacity or blend"),
        (json!({"item": 0, "opacity": null, "blend": null}), "give opacity or blend"),
    ] {
        let err = execute_with_saved_nulls(&mut s, "transparency.set", &params).unwrap_err().to_string();
        assert!(err.contains(message), "{params}: {err}");
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(s.doc().unwrap().selection, selection);
        assert_eq!(undo_len(&s), n);
    }
}

/// Omitted properties and saved null opacity stay omitted when forwarding a selected type path
/// row edit; opacity-only and blend-only requests preserve the other property.
#[test]
fn type_path_transparency_preserves_omitted_properties() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("transparency.set", &json!({"item": 0, "blend": "Multiply"})).unwrap();
    s.execute("transparency.set", &json!({"item": 0, "opacity": 40})).unwrap();
    let before = type_path(&s, id);
    assert_eq!(before.fill().unwrap().opacity, 0.4);
    assert_eq!(before.fill().unwrap().blend, vectorcraft_color::BlendMode::Multiply);
    s.execute("transparency.set", &json!({"item": 0, "blend": "Screen"})).unwrap();
    let after = type_path(&s, id);
    assert_eq!(after.fill().unwrap().opacity, before.fill().unwrap().opacity);
    assert_eq!(after.fill().unwrap().blend, vectorcraft_color::BlendMode::Screen);
    execute_with_saved_nulls(&mut s, "transparency.set", &json!({"item": 0, "opacity": null, "blend": "Multiply"})).unwrap();
    assert_eq!(type_path(&s, id), before);
    s.execute("transparency.set", &json!({"item": 0, "opacity": 60, "blend": null})).unwrap();
    assert!(type_path(&s, id).fill().unwrap().opacity > before.fill().unwrap().opacity);
    assert_eq!(type_path(&s, id).fill().unwrap().blend, before.fill().unwrap().blend);
}

/// Type path row edits refuse object transparency and object-only keys without changing paint or
/// recording undo history, including when a valid row edit accompanies the unsupported key.
#[test]
fn type_path_transparency_refuses_object_properties() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let before = type_path(&s, id);
    let n = undo_len(&s);
    for params in [
        json!({"opacity": 20}),
        json!({"item": null, "opacity": 20}),
        json!({"item": 0, "opacity": 20, "isolate": true}),
        json!({"item": 0, "opacity": 20, "knockout": "on"}),
        json!({"item": 0, "opacity": 20, "knockoutShape": true}),
        json!({"item": 0, "opacity": 20, "target": "contents"}),
    ] {
        let err = s.execute("transparency.set", &params).unwrap_err().to_string();
        assert!(err.contains("type path"), "{params}: {err}");
        assert_eq!(type_path(&s, id), before);
        assert_eq!(undo_len(&s), n);
    }
    // A key of `object.setProps` alone is no parameter of the command. A saved step can hold one.
    let params = json!({"item": 0, "opacity": 20, "visible": false});
    let err = s.execute("transparency.set", &params).unwrap_err().to_string();
    assert!(err.contains("unknown parameter `visible`"), "{err}");
    let err = s.replay("transparency.set", &params).unwrap_err().to_string();
    assert!(err.contains("`visible` is not supported on a selected type path row"), "{err}");
    assert_eq!(type_path(&s, id), before);
    assert_eq!(undo_len(&s), n);
}

/// Mixed type path stacks match rows by kind and rank, skip absent fills, and edit strokes at
/// different indices together for appearance and transparency commands.
#[test]
fn type_path_rows_match_across_different_stacks() {
    let mut s = session();
    let a = area(&mut s);
    let b = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [a.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
    s.execute("select.typePath", &json!({"ids": [b.0]})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#ffff00"})).unwrap();
    let b_stroke = type_path(&s, b).stroke().unwrap().clone();
    s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
    let n = undo_len(&s);
    s.execute("appearance.setItem", &json!({"index": 0, "color": "#00ff00"})).unwrap();
    assert_eq!(type_path(&s, a).fill_paint(), solid("#00ff00"));
    assert_eq!(type_path(&s, b).stroke(), Some(&b_stroke));
    assert!(type_path(&s, b).fill().is_none());
    s.execute("appearance.setItem", &json!({"index": 1, "weight": 7})).unwrap();
    assert_eq!(undo_len(&s), n + 2, "one step for each command");
    for id in [a, b] {
        assert_eq!(type_path(&s, id).stroke_width(), 7.0);
    }
    s.execute("transparency.set", &json!({"item": 0, "opacity": 30, "blend": "Screen"})).unwrap();
    assert_eq!(type_path(&s, a).fill().unwrap().opacity, 0.3);
    assert_eq!(type_path(&s, b).stroke().unwrap().opacity, b_stroke.opacity);
    s.execute("appearance.setActiveItem", &json!({"index": 1})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 60, "blend": "Multiply"})).unwrap();
    assert_eq!(undo_len(&s), n + 4);
    for id in [a, b] {
        let ap = type_path(&s, id);
        assert_eq!(ap.stroke().unwrap().opacity, 0.6);
        assert_eq!(ap.stroke().unwrap().blend, vectorcraft_color::BlendMode::Multiply);
    }
    assert_eq!(s.proxy_opacity(true), Some(0.6), "the active stroke is read from the first path");
    assert_eq!(s.appearance_item_transparency(), Some((0.6, vectorcraft_color::BlendMode::Multiply)));
    s.execute("transparency.set", &json!({"item": 1, "opacity": 60, "blend": "Multiply"})).unwrap();
    assert_eq!(undo_len(&s), n + 4, "an explicit matching row also leaves an unchanged stack alone");
    let n = undo_len(&s);
    for (cmd, params) in [("appearance.setItem", json!({"index": 2, "weight": 9})), ("transparency.set", json!({"item": 2, "opacity": 20}))] {
        assert!(s.execute(cmd, &params).is_err(), "the first path must have the row");
        assert_eq!(undo_len(&s), n);
    }
}

/// New art inherits shared type path paint and weight despite differing character styles;
/// mixed type path paint and weight preserve the previously chosen new art values.
#[test]
fn type_path_selection_loads_its_own_shared_paints_and_weight() {
    for shared in [true, false] {
        let mut s = session();
        let a = area(&mut s);
        let b = area(&mut s);
        s.edit("Prepare type path paint", |d, _| {
            for (i, id) in [a, b].into_iter().enumerate() {
                let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("not text") };
                let different = i == 1 && shared;
                for run in &mut t.runs {
                    run.style.fill = solid(if different { "#0000ff" } else { "#ff0000" });
                    run.style.stroke = solid(if different { "#ffff00" } else { "#00ff00" });
                    run.style.stroke_width = if different { 3.0 } else { 2.0 };
                }
                let different = i == 1 && !shared;
                t.type_path_paint = Some(Box::new(Appearance::basic(
                    solid(if different { "#0000ff" } else { "#ff0000" }),
                    solid(if different { "#ffff00" } else { "#00ff00" }),
                    if different { 9.0 } else { 7.0 },
                )));
            }
            Ok(())
        })
        .unwrap();
        s.paint.fill = solid("#ff00ff");
        s.paint.stroke = solid("#00ffff");
        s.paint.stroke_width = 0.5;
        s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
        let expected = if shared { (solid("#ff0000"), solid("#00ff00"), 7.0) } else { (solid("#ff00ff"), solid("#00ffff"), 0.5) };
        assert_eq!((s.paint.fill.clone(), s.paint.stroke.clone(), s.paint.stroke_width), expected);
    }
}

/// A row with the wrong kind in another type path makes both opacity inspection and paint
/// edits fall back to the topmost stroke, even when the first path has several strokes.
#[test]
fn type_path_opacity_uses_the_same_row_as_paint_edits() {
    use vectorcraft_doc::{AppearanceItem, FillLayer, StrokeLayer};
    let mut s = session();
    let a = area(&mut s);
    let b = area(&mut s);
    s.edit("Prepare mixed type path stacks", |d, _| {
        for id in [a, b] {
            let mut lower = StrokeLayer::new(solid("#0000ff"), 2.0);
            lower.opacity = 0.2;
            let mut upper = StrokeLayer::new(solid("#00ff00"), 4.0);
            upper.opacity = 0.8;
            let fill = AppearanceItem::Fill(FillLayer::new(solid("#ff0000")));
            let lower = AppearanceItem::Stroke(lower);
            let items = if id == a { vec![fill, lower] } else { vec![lower, fill] };
            let mut ap = Appearance { items, ..Default::default() };
            ap.items.push(AppearanceItem::Stroke(upper));
            let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("not text") };
            t.type_path_paint = Some(Box::new(ap));
        }
        Ok(())
    })
    .unwrap();
    s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 1})).unwrap();
    assert_eq!(s.proxy_opacity(true), Some(0.8));
    s.execute("paint.setStroke", &json!({"opacity": 60})).unwrap();
    assert_eq!(s.proxy_opacity(true), Some(0.6));
    for (id, lower) in [(a, 1), (b, 0)] {
        let ap = type_path(&s, id);
        assert_eq!(ap.stroke_at(Some(lower)).unwrap().opacity, 0.2);
        assert_eq!(ap.stroke().unwrap().opacity, 0.6);
    }
}

/// Saved null target keys use the selected type path; new commands reject them without changing paint.
#[test]
fn null_targets_keep_paint_on_the_selected_type_path() {
    for key in ["ids", "id"] {
        let mut s = session();
        let id = area(&mut s);
        let runs = text(&s, id).runs;
        s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
        let n = undo_len(&s);
        let mut params = json!({"color": "#ff0000"});
        params[key] = Value::Null;
        execute_with_saved_nulls(&mut s, "paint.setFill", &params).unwrap();
        assert_eq!(type_path(&s, id).fill_paint(), solid("#ff0000"), "{key}");
        assert_eq!(text(&s, id).runs, runs, "{key}: character paint stays unchanged");
        assert_eq!(undo_len(&s), n + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(text(&s, id).type_path_paint.is_none());
        assert_eq!(text(&s, id).runs, runs);
    }
}

/// Saved null target keys let transparency edit the selected type path row; new commands reject them atomically.
#[test]
fn null_targets_keep_transparency_on_the_selected_type_path() {
    for target in [json!({"ids": null}), json!({"id": null}), json!({"ids": null, "id": null})] {
        let mut s = session();
        let id = area(&mut s);
        s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        let selection = s.doc().unwrap().selection.clone();
        let runs = text(&s, id).runs;
        let mut expected = type_path(&s, id);
        expected.fill_mut().unwrap().opacity = 0.4;
        let n = undo_len(&s);
        let mut params = target;
        params["item"] = json!(0);
        params["opacity"] = json!(40);
        execute_with_saved_nulls(&mut s, "transparency.set", &params).unwrap();
        assert_eq!(type_path(&s, id), expected, "{params}");
        assert_eq!(text(&s, id).runs, runs);
        assert_eq!(s.doc().unwrap().doc.node(id).unwrap().appearance, before.node(id).unwrap().appearance);
        assert_eq!(s.doc().unwrap().selection, selection);
        assert_eq!(undo_len(&s), n + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(undo_len(&s), n);
    }
}

/// Type path selection rejects targets outside isolation atomically in every supported mode.
#[test]
fn type_paths_outside_isolation_preserve_the_previous_selection() {
    let mut s = session();
    let inside = area(&mut s);
    let outside = area(&mut s);
    s.execute("select.set", &json!({"ids": [inside.0]})).unwrap();
    let group = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.execute("object.isolate", &json!({"id": group.0})).unwrap();
    s.execute("select.typePath", &json!({"ids": [inside.0]})).unwrap();
    let selection = s.doc().unwrap().selection.clone();
    let before = s.doc().unwrap().doc.clone();
    let n = undo_len(&s);
    for mode in ["set", "add", "toggle"] {
        for ids in [vec![outside.0], vec![inside.0, outside.0]] {
            let err = s.execute("select.typePath", &json!({"ids": ids, "mode": mode})).unwrap_err().to_string();
            assert!(err.contains("isolated"), "{mode}: {err}");
            assert_eq!(s.doc().unwrap().selection, selection);
            assert_eq!(s.doc().unwrap().doc, before);
            assert_eq!(undo_len(&s), n);
        }
    }
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    assert_eq!(type_path(&s, inside).fill_paint(), solid("#ff0000"));
    assert!(text(&s, outside).type_path_paint.is_none());
}

/// A redefined default style places its gradient on the type path without changing characters,
/// and the entire appearance change is restored by one undo step.
#[test]
fn redefined_default_style_paints_the_type_path_in_one_undo_step() {
    let mut s = session();
    let id = area(&mut s);
    let source = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 40, "height": 30})).unwrap());
    s.execute("paint.setFill", &json!({"gradient": {"kind": "linear"}})).unwrap();
    s.execute("paint.setGradientGeom", &json!({"stroke": false, "start": [0, 0], "end": [40, 30]})).unwrap();
    s.execute("graphicStyle.redefine", &json!({"name": "Default Graphic Style", "id": source.0})).unwrap();
    let style = s.doc().unwrap().doc.graphic_style("Default Graphic Style").unwrap().clone();
    let t = text(&s, id);
    let shape = vectorcraft_doc::Node::path(id, t.type_path_outline().unwrap(), Appearance::default());
    let expected = style.appearance_on(&shape).into_owned();
    assert!(matches!(expected.fill_paint(), Paint::Gradient(_)));
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let before = type_path(&s, id);
    let runs = text(&s, id).runs;
    assert_ne!(before, expected);
    let n = undo_len(&s);
    s.execute("paint.default", &json!({})).unwrap();
    assert_eq!(type_path(&s, id), expected);
    assert_eq!(text(&s, id).runs, runs);
    assert_eq!(undo_len(&s), n + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(type_path(&s, id), before);
    assert_eq!(text(&s, id).runs, runs);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(type_path(&s, id), expected);
    assert_eq!(text(&s, id).runs, runs);
}

/// Saved null target keys preserve active-row transparency targeting and leave the type object unchanged.
#[test]
fn null_targets_preserve_the_active_type_path_transparency_row() {
    for key in ["ids", "id"] {
        let mut s = session();
        let id = area(&mut s);
        s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
        let runs = text(&s, id).runs;
        let object = s.doc().unwrap().doc.node(id).unwrap().clone();
        let before = type_path(&s, id);
        let n = undo_len(&s);
        let mut params = json!({"opacity": 40});
        params[key] = Value::Null;
        execute_with_saved_nulls(&mut s, "transparency.set", &params).unwrap();
        assert_eq!(type_path(&s, id).fill().unwrap().opacity, 0.4);
        assert_eq!(text(&s, id).runs, runs);
        let after = s.doc().unwrap().doc.node(id).unwrap();
        assert_eq!(after.appearance, object.appearance);
        assert_eq!(after.opacity, object.opacity);
        assert_eq!(undo_len(&s), n + 1);
        execute_with_saved_nulls(&mut s, "transparency.set", &params).unwrap();
        assert_eq!(undo_len(&s), n + 1, "unchanged opacity records no step");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(type_path(&s, id), before);
    }
}

/// Advanced arrow controls edit all selected type path strokes together, preserving characters
/// and object appearances; repeated scales and absent strokes record no undo step.
#[test]
fn advanced_arrows_edit_selected_type_paths() {
    let mut s = session();
    let a = area(&mut s);
    let b = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
    let n = undo_len(&s);
    s.execute("stroke.setAdvanced", &json!({"arrowScale": [150, 250]})).unwrap();
    assert_eq!(undo_len(&s), n, "an absent stroke stays absent");
    s.execute("stroke.set", &json!({"startArrow": "Triangle", "endArrow": "Circle", "weight": 3})).unwrap();
    let originals = [a, b].map(|id| (s.doc().unwrap().doc.node(id).unwrap().appearance.clone(), text(&s, id).runs));
    let before = type_path(&s, a);
    let n = undo_len(&s);
    let params = json!({"ids": null, "id": null, "arrowScale": [150, 250]});
    execute_with_saved_nulls(&mut s, "stroke.setAdvanced", &params).unwrap();
    assert_eq!(undo_len(&s), n + 1);
    execute_with_saved_nulls(&mut s, "stroke.setAdvanced", &params).unwrap();
    assert_eq!(undo_len(&s), n + 1);
    s.execute("stroke.setAdvanced", &json!({"swapArrows": true})).unwrap();
    assert_eq!(undo_len(&s), n + 2);
    for (id, original) in [a, b].into_iter().zip(originals) {
        let ap = type_path(&s, id);
        let stroke = ap.stroke().unwrap();
        let was = before.stroke().unwrap();
        assert_eq!(stroke.start_arrow, was.end_arrow);
        assert_eq!(stroke.end_arrow, was.start_arrow);
        assert_eq!(stroke.arrow_scale, (250.0, 150.0));
        assert_eq!(text(&s, id).runs, original.1);
        assert_eq!(s.doc().unwrap().doc.node(id).unwrap().appearance, original.0);
    }
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(type_path(&s, a).stroke().unwrap().start_arrow, before.stroke().unwrap().start_arrow);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(type_path(&s, a), before);
    assert_eq!(type_path(&s, b), before);
}

/// Advanced brush edits keep options for the same brush and clear them when changing or removing
/// the brush on a selected type path, without changing the characters.
#[test]
fn advanced_brush_edits_preserve_only_the_same_brush_options_on_type_paths() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("stroke.set", &json!({"weight": 3})).unwrap();
    let runs = text(&s, id).runs;
    let options = json!({"width": 50.0}).as_object().unwrap().clone();
    for brush in [Some("Arrow"), Some("3 pt. Round"), None] {
        let mut ap = type_path(&s, id);
        let stroke = ap.stroke_at_mut(None).unwrap();
        stroke.brush = Some("Arrow".into());
        stroke.brush_options = options.clone();
        s.edit("Prepare type path brush options", |d, _| {
            if let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind {
                t.type_path_paint = Some(Box::new(ap.clone()));
            }
            Ok(())
        })
        .unwrap();
        s.execute("stroke.setAdvanced", &json!({"brush": brush})).unwrap();
        let painted = type_path(&s, id);
        let stroke = painted.stroke().unwrap();
        assert_eq!(stroke.brush.as_deref(), brush);
        if brush == Some("Arrow") {
            assert_eq!(stroke.brush_options, options);
        } else {
            assert!(stroke.brush_options.is_empty());
        }
        assert_eq!(text(&s, id).runs, runs);
    }
}

/// Profile flips use the selected type path's active stroke row, leaving other rows and the
/// type's characters and appearance unchanged; invalid targeting is rejected before editing.
#[test]
fn advanced_profile_flips_edit_the_active_type_path_stroke() {
    use vectorcraft_doc::{AppearanceItem, StrokeLayer};
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("stroke.set", &json!({"profile": "taperStart"})).unwrap();
    let mut ap = type_path(&s, id);
    let lower = ap.items.iter().position(|item| !item.is_fill()).unwrap();
    ap.items.push(AppearanceItem::Stroke(StrokeLayer::new(solid("#0000ff"), 5.0)));
    s.edit("Prepare type path rows", |d, _| {
        if let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind {
            t.type_path_paint = Some(Box::new(ap.clone()));
        }
        Ok(())
    })
    .unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": lower})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let runs = text(&s, id).runs;
    let n = undo_len(&s);
    for params in [
        json!({"flipProfile": "along", "item": 99}),
        json!({"flipProfile": "along", "aligned": "bad"}),
        json!({"flipProfile": "along", "target": "bad"}),
    ] {
        assert!(s.execute("stroke.setAdvanced", &params).is_err());
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(undo_len(&s), n);
    }
    execute_with_saved_nulls(&mut s, "stroke.setAdvanced", &json!({"id": null, "flipProfile": "along"})).unwrap();
    let flipped = type_path(&s, id);
    assert_ne!(flipped.stroke_at(Some(lower)).unwrap().profile, ap.stroke_at(Some(lower)).unwrap().profile);
    assert_eq!(flipped.stroke(), ap.stroke(), "the top stroke stays unchanged");
    assert_eq!(text(&s, id).runs, runs);
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().appearance, before.node(id).unwrap().appearance);
    assert_eq!(undo_len(&s), n + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(type_path(&s, id), ap);
}

/// Setting and clearing a width profile targets selected type path strokes and records one step
/// only for changed rows, preserving the characters and the type object's appearance.
#[test]
fn width_profile_set_edits_selected_type_paths() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("stroke.set", &json!({"weight": 3})).unwrap();
    let runs = text(&s, id).runs;
    let object = s.doc().unwrap().doc.node(id).unwrap().appearance.clone();
    let before = type_path(&s, id);
    let n = undo_len(&s);
    let params = json!({"ids": null, "points": [[0, 0, 0], [1, 1, 2]]});
    execute_with_saved_nulls(&mut s, "stroke.widthProfile.set", &params).unwrap();
    assert!(type_path(&s, id).stroke().unwrap().profile.is_some());
    assert_eq!(undo_len(&s), n + 1);
    execute_with_saved_nulls(&mut s, "stroke.widthProfile.set", &params).unwrap();
    assert_eq!(undo_len(&s), n + 1);
    s.execute("stroke.widthProfile.set", &json!({"points": null})).unwrap();
    assert_eq!(type_path(&s, id), before);
    assert_eq!(undo_len(&s), n + 2);
    assert_eq!(text(&s, id).runs, runs);
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().appearance, object);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(type_path(&s, id).stroke().unwrap().profile.is_some());
}

/// A Gradient click edits only the hit type path, preserving both objects' character paint and
/// the clicked frame's existing gradient vector. Undo restores the frame paint.
#[test]
fn gradient_click_edits_only_the_hit_type_path() {
    let mut s = session();
    let a = area(&mut s);
    let b = area(&mut s);
    s.execute("object.transform", &json!({"ids": [b.0], "matrix": [1, 0, 0, 1, 200, 0]})).unwrap();
    s.execute("select.typePath", &json!({"ids": [a.0]})).unwrap();
    s.execute("paint.setGradientGeom", &json!({"start": [30, 40], "end": [70, 40], "stroke": false})).unwrap();
    s.execute("select.typePath", &json!({"ids": [b.0]})).unwrap();
    s.execute("paint.setGradientGeom", &json!({"start": [230, 40], "end": [290, 40], "stroke": false})).unwrap();
    let (before_a, before_b) = (text(&s, a), text(&s, b));
    let untouched = type_path(&s, a);
    let previous = type_path(&s, b);
    let Paint::Gradient(before_gradient) = previous.fill_paint() else { panic!("a gradient fill") };
    let before_geom = before_gradient.geom.unwrap();
    s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
    let at = Point::new(300.0, 110.0);
    click(&mut s, "gradient", at, Mods::default());
    let Paint::Gradient(after) = type_path(&s, b).fill_paint() else { panic!("a gradient fill") };
    let after = after.geom.unwrap();
    assert!(after.start.distance(at) < 1e-6);
    assert!((after.end - after.start - (before_geom.end - before_geom.start)).hypot() < 1e-6);
    assert_eq!(type_path(&s, a), untouched);
    assert_eq!(text(&s, a).runs, before_a.runs);
    assert_eq!(text(&s, b).runs, before_b.runs);
    assert!(s.doc().unwrap().selection.is_type_paths());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(type_path(&s, b), previous);
}

/// A click's explicit type path target must belong to the current type path selection and cannot
/// accompany an object target. Rejected targets leave the paint and undo history unchanged.
#[test]
fn gradient_click_target_requires_a_selected_type_path() {
    let mut s = session();
    let a = area(&mut s);
    let b = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [a.0]})).unwrap();
    let before = text(&s, a);
    let undo = undo_len(&s);
    for params in [json!({"typePath": b.0}), json!({"typePath": a.0, "ids": [a.0]}), json!({"typePath": "invalid"})] {
        assert!(s.execute("paint.setGradientGeom", &params).is_err());
        assert_eq!(text(&s, a), before);
        assert_eq!(undo_len(&s), undo);
    }
}

/// With `typePath` and `item` but no `stroke`, the row's kind comes from the named type path, not
/// from the first selected one.
#[test]
fn a_named_type_path_decides_the_gradient_rows_kind() {
    use vectorcraft_doc::{AppearanceItem, FillLayer, StrokeLayer};
    let mut s = session();
    let a = area(&mut s);
    let b = area(&mut s);
    s.edit("Prepare rows", |d, _| {
        for (id, stroke_first) in [(a, false), (b, true)] {
            let fill = AppearanceItem::Fill(FillLayer::new(solid("#ff0000")));
            let stroke = AppearanceItem::Stroke(StrokeLayer::new(solid("#0000ff"), 2.0));
            let items = if stroke_first { vec![stroke, fill] } else { vec![fill, stroke] };
            let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("not text") };
            t.type_path_paint = Some(Box::new(Appearance { items, ..Default::default() }));
        }
        Ok(())
    })
    .unwrap();
    s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
    let before_a = type_path(&s, a);
    s.execute("paint.setGradientGeom", &json!({"typePath": b.0, "item": 0, "start": [0, 0], "end": [50, 0]})).unwrap();
    assert!(matches!(type_path(&s, b).stroke_at(Some(0)).unwrap().paint, Paint::Gradient(_)), "row 0 of b is its stroke");
    assert_eq!(type_path(&s, a), before_a, "the other type path is left alone");
}

/// Saved null weights restore paint like omission, live null weights are refused, and numeric zero remains intentional.
#[test]
fn type_path_review_null_weight_restores_only_omitted_width() {
    for weight in [None, Some(json!(null)), Some(json!(0)), Some(json!(4))] {
        let mut s = session();
        let id = area(&mut s);
        s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
        s.execute("paint.setStroke", &json!({"color": "#ff0000"})).unwrap();
        s.execute("paint.none", &json!({})).unwrap();
        let mut params = json!({"index": 0, "color": "#0000ff"});
        if let Some(weight) = &weight {
            params["weight"] = weight.clone();
        }
        execute_with_saved_nulls(&mut s, "appearance.setItem", &params).unwrap();
        let width = type_path(&s, id).stroke().unwrap().width;
        if weight == Some(json!(0)) {
            assert_eq!(width, 0.0);
        } else {
            assert!(width > 0.0);
        }
        let before = text(&s, id);
        let undo = undo_len(&s);
        assert!(s.execute("appearance.setItem", &json!({"index": 0, "weight": "invalid"})).is_err());
        assert_eq!(text(&s, id), before);
        assert_eq!(undo_len(&s), undo);
    }
}

/// Inserting a fill keeps the stroke active; replacing the stack clears it, defaults-only does not.
#[test]
fn type_path_review_active_rows_follow_their_stack() {
    for command in ["paint.setFill", "paint.swap", "paint.editGradient"] {
        let mut s = session();
        let id = area(&mut s);
        s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
        s.execute("paint.setStroke", &json!({"color": "#ff0000"})).unwrap();
        s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
        let params = match command {
            "paint.setFill" => json!({"color": "#0000ff"}),
            "paint.editGradient" => json!({"stroke": false}),
            _ => json!({}),
        };
        s.execute(command, &params).unwrap();
        s.execute("transparency.set", &json!({"opacity": 40})).unwrap();
        assert!(type_path(&s, id).stroke().unwrap().opacity < type_path(&s, id).fill().unwrap().opacity, "{command}");
        let active = s.appearance_item();
        s.execute(command, &params).unwrap();
        assert_eq!(s.appearance_item(), active, "updating an existing fill: {command}");
        s.execute("paint.default", &json!({"defaultsOnly": true})).unwrap();
        assert_eq!(s.appearance_item(), active);
        s.execute("paint.default", &json!({})).unwrap();
        assert!(s.appearance_item().is_none());
        let before = text(&s, id);
        assert!(s.execute("transparency.set", &json!({"opacity": 20})).is_err());
        assert_eq!(text(&s, id), before);
    }
}

/// Explicit object stack edits cannot remap a row belonging to the frame.
#[test]
fn type_path_review_object_edits_leave_frame_row_active() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("appearance.addFill", &json!({"ids": [id.0]})).unwrap();
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 1})).unwrap();
    s.execute("appearance.removeItem", &json!({"ids": [id.0], "index": 0})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 40})).unwrap();
    assert!(type_path(&s, id).stroke().unwrap().opacity < type_path(&s, id).fill().unwrap().opacity);
}

/// Counts describe strokes visited, including a clamped stroke, rather than every selected frame.
#[test]
fn type_path_review_weight_counts_missing_and_clamped_strokes() {
    let mut s = session();
    let a = area(&mut s);
    let b = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
    let undo = undo_len(&s);
    assert_eq!(s.execute("stroke.weightUp", &json!({})).unwrap()["objects"], 0);
    assert_eq!(undo_len(&s), undo);
    s.execute("select.typePath", &json!({"ids": [a.0]})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#ff0000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 1000})).unwrap();
    s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
    let undo = undo_len(&s);
    assert_eq!(s.execute("stroke.weightUp", &json!({})).unwrap()["objects"], 1);
    assert_eq!(undo_len(&s), undo);
    assert!(s.execute("stroke.weightUp", &json!({"item": 7})).is_err());
    assert_eq!(undo_len(&s), undo);
}

/// Frame samples must not silently replace characters; explicitly targeted text still accepts them.
#[test]
fn type_path_review_copy_from_refuses_implicit_character_edits() {
    let mut s = session();
    let id = area(&mut s);
    let source = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [source.0], "color": "#ff0000"})).unwrap();
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    let before = text(&s, id);
    let undo = undo_len(&s);
    assert!(s.execute("appearance.copyFrom", &json!({"source": source.0})).is_err());
    assert_eq!(text(&s, id), before);
    assert_eq!(undo_len(&s), undo);
    s.execute("appearance.copyFrom", &json!({"source": source.0, "ids": [id.0]})).unwrap();
    assert_ne!(text(&s, id).runs, before.runs);
}

/// Whole-object anchor selection exits frame mode, even if the same text id was already selected.
#[test]
fn type_path_review_anchor_members_exit_frame_mode() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("select.anchorsMany", &json!({"items": [{"id": id.0, "anchors": []}], "mode": "add"})).unwrap();
    assert!(!s.doc().unwrap().selection.is_type_paths());
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    assert!(text(&s, id).type_path_paint.is_none());
    assert_eq!(text(&s, id).runs[0].style.fill, solid("#ff0000"));
}

/// Restored selection commands replay the frame target, not the characters.
#[test]
fn type_path_review_journal_keeps_frame_selection() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    let saved = s.doc().unwrap().selection.clone();
    let uid = s.doc().unwrap().uid;
    s.execute("select.none", &json!({})).unwrap();
    s.restore_selection(uid, saved).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let mut replay = Session::new();
    for (command, params) in &s.journal {
        replay.execute(command, params).unwrap();
    }
    assert_eq!(text(&replay, id), text(&s, id));
    assert!(replay.doc().unwrap().selection.is_type_paths());
}

/// Panel availability and snapshots follow frame paint despite a different object-level row.
#[test]
fn type_path_review_gradient_panel_reads_frame_paint() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("appearance.addFill", &json!({"ids": [id.0]})).unwrap();
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.editGradient", &json!({"kind": "radial"})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    assert!(s.gradient_edit_has_objects(false));
    let before = s.gradient_edit_paints(false).unwrap();
    s.execute("paint.editGradient", &json!({"aspect": 40})).unwrap();
    assert!(s.gradient_edit_paints(false).unwrap() != before);
    assert!(s.gradient_edit_paints(false).unwrap().all_paints_match(|p| matches!(p, Paint::Gradient(_))));
    s.execute("select.none", &json!({})).unwrap();
    assert!(!s.gradient_edit_has_objects(false));
    assert!(s.gradient_edit_paints(false).unwrap().all_paints_match(|_| false));
}

/// Freeform commands edit only the selected frame and reject missing gradients atomically.
#[test]
fn type_path_review_freeform_edits_frame_and_preserves_characters() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.editGradient", &json!({"kind": "freeform"})).unwrap();
    let runs = text(&s, id).runs;
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    let undo = undo_len(&s);
    assert!(s.execute("paint.freeform.setPoint", &json!({"index": 0, "color": "#ff0000"})).is_err());
    assert_eq!(text(&s, id).runs, runs);
    assert_eq!(undo_len(&s), undo);
    s.execute("paint.editGradient", &json!({"kind": "freeform"})).unwrap();
    let before = type_path(&s, id);
    s.execute("paint.freeform.setPoint", &json!({"index": 0, "color": "#ff0000"})).unwrap();
    assert_ne!(type_path(&s, id), before);
    assert_eq!(text(&s, id).runs, runs);
    let before = text(&s, id);
    let undo = undo_len(&s);
    assert!(s.execute("paint.freeform.setPoint", &json!({"index": 999, "at": [70, 80]})).is_err());
    assert_eq!(text(&s, id), before);
    assert_eq!(undo_len(&s), undo);
    s.execute("paint.editGradient", &json!({"stroke": true, "kind": "freeform"})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 1})).unwrap();
    s.fill_active = true;
    let fill = type_path(&s, id).fill_paint();
    let stroke = type_path(&s, id).stroke_paint();
    execute_with_saved_nulls(&mut s, "paint.freeform.setPoint", &json!({"ids": null, "id": null, "index": 0, "color": "#0000ff"})).unwrap();
    assert_ne!(type_path(&s, id).stroke_paint(), stroke);
    assert_eq!(type_path(&s, id).fill_paint(), fill);
    assert_eq!(text(&s, id).runs, runs);
}

/// Shift-click removes an already selected frame, whereas a drag keeps and reshapes it.
#[test]
fn type_path_review_direct_shift_click_removes_but_drag_keeps_frame() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    let shift = Mods { shift: true, ..Default::default() };
    click(&mut s, "directSelection", Point::new(180.0, 100.0), shift);
    assert!(!s.doc().unwrap().selection.contains(id));
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    let before = text(&s, id).type_path_outline();
    let view = ViewInfo::default();
    for (kind, x) in [(PointerKind::Down, 180.0), (PointerKind::Drag, 190.0), (PointerKind::Up, 190.0)] {
        s.pointer(&PointerEvent::new(kind, x, 100.0).with_mods(shift), view).unwrap();
    }
    assert!(s.doc().unwrap().selection.type_paths.contains(&id));
    assert_ne!(text(&s, id).type_path_outline(), before);
    let before = text(&s, id);
    s.pointer(&PointerEvent::new(PointerKind::Down, 190.0, 100.0).with_mods(shift), view).unwrap();
    s.select_tool("selection", view).unwrap();
    assert!(s.doc().unwrap().selection.type_paths.contains(&id));
    assert_eq!(text(&s, id), before);
}

fn frame_effect(s: &mut Session, id: NodeId, effect: &str, params: Value) {
    s.edit("Prepare frame effect", |d, _| {
        let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("not text") };
        let mut ap = Appearance::basic(solid("#ff0000"), Paint::None, 0.0);
        ap.effects.push(vectorcraft_doc::Effect { id: effect.into(), params, visible: true });
        t.type_path_paint = Some(Box::new(ap));
        Ok(())
    })
    .unwrap();
}

/// Click culling and both marquee probes follow live frame geometry; path-only keeps the original frame.
#[test]
fn type_path_review_effect_hit_tests_follow_visible_frame() {
    use vectorcraft_doc::hit::{HitOptions, PathTouchOptions, hit_test, marquee, touched_by_path};
    let mut s = session();
    let id = area(&mut s);
    frame_effect(&mut s, id, "distort.transform", json!({"moveH": 300}));
    let doc = &s.doc().unwrap().doc;
    let point = Point::new(400.0, 100.0);
    assert_eq!(hit_test(doc, point, HitOptions::default()).map(|h| h.leaf), Some(id));
    assert!(hit_test(doc, Point::new(600.0, 100.0), HitOptions::default()).is_none());
    assert!(hit_test(doc, point, HitOptions { outline: true, ..Default::default() }).is_none());
    assert!(hit_test(doc, point, HitOptions { type_path_only: true, ..Default::default() }).is_none());
    assert!(marquee(doc, Rect::new(390.0, 90.0, 410.0, 110.0), None, true).contains(&id));
    let points = [Point::new(390.0, 100.0), Point::new(410.0, 100.0)];
    assert!(touched_by_path(doc, &points, PathTouchOptions::default()).contains(&id));
    assert!(!touched_by_path(doc, &points, PathTouchOptions { type_path_only: true, ..Default::default() }).contains(&id));
    // An outer pixel effect must not hide the frame's geometry from culling.
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "stylize.dropShadow"})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert_eq!(hit_test(doc, point, HitOptions::default()).map(|h| h.leaf), Some(id));
    assert!(marquee(doc, Rect::new(390.0, 90.0, 410.0, 110.0), None, true).contains(&id));
    assert!(touched_by_path(doc, &points, PathTouchOptions::default()).contains(&id));
}

/// Geometry baking keeps the characters editable and places the frame with its effects behind them once.
#[test]
fn type_path_review_exports_bake_frame_geometry() {
    let mut s = session();
    let id = area(&mut s);
    frame_effect(&mut s, id, "distort.transform", json!({"moveH": 15}));
    let doc = &s.doc().unwrap().doc;
    let baked = vectorcraft_render::effects::bake_document(doc).unwrap();
    let n = baked.node(id).unwrap();
    let ch = n.children().unwrap();
    assert!(ch[0].geometric_bounds().unwrap().x0 > text(&s, id).type_path_outline().unwrap().bounds().unwrap().x0);
    assert!(matches!(ch.last().unwrap().kind, NodeKind::Text(_)));
    assert_eq!(rgb(&baked, 190, 120), RED);
    let board = doc.artboards[0].rect;
    let opts = vectorcraft_eps::EpsOptions { region: board, origin: Point::new(board.x0, board.y1), ..Default::default() };
    let eps = vectorcraft_eps::export(doc, &opts, None, None).unwrap();
    let imported = vectorcraft_eps::import(&eps.bytes).unwrap().document;
    assert_eq!(rgb(&imported, 190, 120), RED);
    assert_eq!(rgb(&imported, 25, 120), [255, 255, 255]);
}

/// Raster preparation images the frame alone; plain frames need no preparation.
#[test]
fn type_path_review_raster_preparation_keeps_characters_vector() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    assert!(crate::cmd::rasterfx::flatten_raster_effects(&s.doc().unwrap().doc).is_none());
    frame_effect(&mut s, id, "blur.gaussian", json!({"radius": 3}));
    let before = s.doc().unwrap().doc.clone();
    let flat = crate::cmd::rasterfx::flatten_raster_effects(&before).unwrap();
    let mut images = 0;
    let mut types = 0;
    for layer in &flat.layers {
        layer.walk(&mut |n| match &n.kind {
            NodeKind::Image(_) => images += 1,
            NodeKind::Text(t) => {
                types += 1;
                assert!(t.type_path_paint.is_none());
            }
            _ => {}
        });
    }
    assert!(images > 0);
    assert!(types > 0);
    assert_eq!(s.doc().unwrap().doc, before);
}

/// Whole-text geometry effects transform the frame with the characters.
#[test]
fn type_path_review_whole_text_effects_keep_frame_artwork() {
    use vectorcraft_doc::hit::{HitOptions, PathTouchOptions, hit_test, marquee, touched_by_path};
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "distort.transform", "params": {"moveH": 15}})).unwrap();
    assert_eq!(rgb(&s.doc().unwrap().doc, 190, 120), RED);
    assert_eq!(rgb(&s.doc().unwrap().doc, 25, 120), [255, 255, 255]);
    let doc = &s.doc().unwrap().doc;
    let point = Point::new(190.0, 120.0);
    assert_eq!(hit_test(doc, point, Default::default()).map(|h| h.leaf), Some(id));
    assert!(hit_test(doc, Point::new(25.0, 120.0), Default::default()).is_none());
    assert!(hit_test(doc, point, HitOptions { outline: true, ..Default::default() }).is_none());
    assert!(hit_test(doc, point, HitOptions { type_path_only: true, ..Default::default() }).is_none());
    assert!(marquee(doc, Rect::new(188.0, 118.0, 192.0, 122.0), None, true).contains(&id));
    assert!(!marquee(doc, Rect::new(23.0, 118.0, 27.0, 122.0), None, true).contains(&id));
    let points = [Point::new(189.0, 119.0), Point::new(191.0, 121.0)];
    assert!(touched_by_path(doc, &points, PathTouchOptions::default()).contains(&id));
    assert!(!touched_by_path(doc, &points, PathTouchOptions { type_path_only: true, ..Default::default() }).contains(&id));
}

/// Transparency and backdrop preflights include only drawable frame appearances.
#[test]
fn type_path_review_preflights_include_drawable_frame_paint() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    assert!(!s.doc().unwrap().doc.node(id).unwrap().shows_transparency());
    s.execute("transparency.set", &json!({"item": 0, "blend": "Multiply", "opacity": 50})).unwrap();
    let n = s.doc().unwrap().doc.node(id).unwrap();
    assert!(n.blends_through());
    assert!(n.shows_transparency());
    s.execute("appearance.setItem", &json!({"index": 0, "visible": false})).unwrap();
    let n = s.doc().unwrap().doc.node(id).unwrap();
    assert!(!n.shows_transparency());
    assert!(!n.blends_through());
}

/// Isolated text blends its frame against its own group rather than the surrounding page.
#[test]
fn type_path_review_isolation_contains_frame_blending() {
    let mut s = session();
    let back = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 200, "height": 200})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [back.0], "color": "#0000ff"})).unwrap();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("transparency.set", &json!({"item": 0, "blend": "Multiply"})).unwrap();
    let outside = rgb(&s.doc().unwrap().doc, 150, 120);
    s.execute("transparency.set", &json!({"ids": [id.0], "isolate": true})).unwrap();
    assert_eq!(rgb(&s.doc().unwrap().doc, 150, 120), RED);
    assert_ne!(outside, RED);
}

/// Area resize honors Transform Patterns without scaling character paints or stroke weights.
#[test]
fn type_path_review_area_resize_transforms_patterns_only_when_requested() {
    for patterns in [false, true] {
        let mut s = session();
        let id = area(&mut s);
        s.edit("Prepare pattern", |d, _| {
            let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("not text") };
            t.type_path_paint = Some(Box::new(Appearance::basic(Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY }, Paint::None, 0.0)));
            Ok(())
        })
        .unwrap();
        let runs = text(&s, id).runs;
        s.execute("object.transform", &json!({"ids": [id.0], "matrix": [2, 0, 0, 1, 10, 0], "typeAreas": true, "patterns": patterns})).unwrap();
        let Paint::Pattern { xf, .. } = type_path(&s, id).fill_paint() else { panic!("pattern") };
        assert_eq!(xf == Affine::IDENTITY, !patterns);
        assert_eq!(text(&s, id).runs, runs);
        let before = text(&s, id);
        assert!(s.execute("object.transform", &json!({"ids": [id.0], "matrix": [2, 0, 0, 1, 10, 0], "typeAreas": true, "patterns": "bad"})).is_err());
        assert_eq!(text(&s, id), before);
    }
}

/// Expand Appearance recognizes frame effects and expands them without applying them to the text.
#[test]
fn type_path_review_expand_appearance_includes_frame_effects() {
    let mut s = session();
    let id = area(&mut s);
    frame_effect(&mut s, id, "path.offsetPath", json!({"offset": 10}));
    let before = text(&s, id).type_path_outline().unwrap().bounds().unwrap();
    s.execute("effect.expandAppearance", &json!({"ids": [id.0]})).unwrap();
    let node = s.doc().unwrap().doc.node(id).unwrap();
    assert!(node.geometric_bounds().unwrap().width() > before.width());
    let mut ids = std::collections::HashSet::new();
    node.walk(&mut |n| assert!(ids.insert(n.id), "expanded art repeats {:?}", n.id));
    let mut types = 0;
    node.walk(&mut |n| {
        if let NodeKind::Text(t) = &n.kind {
            types += 1;
            assert!(t.type_path_paint.is_none());
        }
    });
    assert!(types > 0);
}

/// Empty text whose brushed frame reaches the page survives export culling.
#[test]
fn type_path_review_pdf_culling_keeps_frame_brush_reach() {
    let mut s = session();
    let id = id_of(&s.execute("text.create", &json!({"x": -30, "y": 10, "text": "", "area": {"width": 27, "height": 60}})).unwrap());
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 2, "join": "round"})).unwrap();
    s.execute("stroke.setAdvanced", &json!({"brush": "Dots"})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    assert!(red_and_dark(&doc).1 > 0, "the canvas also keeps the frame brush reach");
    let with = vectorcraft_pdf::export(&doc, &Default::default()).unwrap();
    let imported = vectorcraft_pdf::import(&with).unwrap();
    assert!(red_and_dark(&imported).1 > 0);
    s.execute("stroke.setAdvanced", &json!({"brush": null})).unwrap();
    let without = vectorcraft_pdf::export(&s.doc().unwrap().doc, &Default::default()).unwrap();
    assert_eq!(red_and_dark(&vectorcraft_pdf::import(&without).unwrap()).1, 0);
}

/// Unprepared EPS exports report raster loss on frame artwork, while hidden effects add no warning.
#[test]
fn type_path_review_eps_reports_omitted_frame_raster_effects() {
    let mut s = session();
    let id = area(&mut s);
    frame_effect(&mut s, id, "stylize.dropShadow", json!({"x": 4, "y": 4}));
    let opts = vectorcraft_eps::EpsOptions { region: Rect::new(0.0, 0.0, 200.0, 200.0), origin: Point::new(0.0, 200.0), ..Default::default() };
    let raw = vectorcraft_eps::export(&s.doc().unwrap().doc, &opts, None, None).unwrap();
    assert!(raw.warnings.iter().any(|w| w.contains("raster")), "{:?}", raw.warnings);
    s.edit("Hide frame effect", |d, _| {
        let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("text") };
        t.type_path_paint.as_mut().unwrap().effects[0].visible = false;
        Ok(())
    })
    .unwrap();
    let hidden = vectorcraft_eps::export(&s.doc().unwrap().doc, &opts, None, None).unwrap();
    assert!(!hidden.warnings.iter().any(|w| w.contains("raster")), "{:?}", hidden.warnings);
}

/// SVG pixel preparation includes the frame; a canceled render leaves the editable source intact.
#[test]
fn type_path_review_pixel_preparation_and_cancellation_preserve_source() {
    let mut s = session();
    let id = area(&mut s);
    frame_effect(&mut s, id, "blur.radial", json!({"amount": 4}));
    let source = s.doc().unwrap().doc.clone();
    let flat = crate::cmd::rasterfx::flatten_pixel_effects(&source).unwrap();
    let mut images = 0;
    let mut text = 0;
    for layer in &flat.layers {
        layer.walk(&mut |n| {
            images += usize::from(matches!(n.kind, NodeKind::Image(_)));
            text += usize::from(matches!(n.kind, NodeKind::Text(_)));
        });
    }
    assert!(images > 0 && text > 0);
    let token = vectorcraft_doc::cancel::CancelToken::default();
    token.cancel();
    vectorcraft_doc::cancel::scope(&token, None, || {
        assert!(crate::cmd::rasterfx::flatten_pixel_effects(&source).is_none());
    });
    assert_eq!(s.doc().unwrap().doc, source);
}

/// Direct Selection toggles a selected path anchor as well as an area edge, keeping neighboring frames selected.
#[test]
fn type_path_review_shift_removes_on_path_anchors() {
    let mut s = session();
    let other = area(&mut s);
    let path = s.execute("path.create", &json!({"d": "M20 160 L180 160"})).unwrap()["id"].clone();
    let id = id_of(&s.execute("text.createInPath", &json!({"path": path, "mode": "onPath", "text": "Hi", "size": 12, "at": [80, 160]})).unwrap());
    s.execute("select.typePath", &json!({"ids": [other.0, id.0]})).unwrap();
    click(&mut s, "directSelection", Point::new(180.0, 160.0), Mods { shift: true, ..Default::default() });
    assert_eq!(s.doc().unwrap().selection.objects, vec![other]);
    assert!(s.doc().unwrap().selection.is_type_paths());
}

/// A frame snapshot must not resolve through the text object's unrelated appearance row.
#[test]
fn type_path_review_gradient_snapshots_capture_frame_rows() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("appearance.addFill", &json!({"ids": [id.0]})).unwrap();
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.editGradient", &json!({"kind": "radial"})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    let before = s.gradient_edit_paints(false).unwrap();
    assert!(before.all_paints_match(|p| matches!(p, Paint::Gradient(_))));
    s.execute("paint.editGradient", &json!({"aspect": 40})).unwrap();
    assert!(s.gradient_edit_paints(false).unwrap() != before);
    s.execute("select.none", &json!({})).unwrap();
    assert!(s.gradient_edit_paints(false).unwrap().all_paints_match(|_| false));
}

/// A frame Rasterize followed by Transform keeps the same pixel grid and padding as a path.
#[test]
fn type_path_review_raster_staging_preserves_frame_pixels() {
    let mut s = session();
    let id = area(&mut s);
    frame_effect(&mut s, id, "rasterize", json!({"useDocumentResolution": false, "resolution": 72, "addAround": 3}));
    s.edit("Transform the rasterized frame", |d, _| {
        let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("text") };
        t.type_path_paint.as_mut().unwrap().effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: json!({"scaleH": 150, "scaleV": 150, "rotate": 20}),
            visible: true,
        });
        Ok(())
    })
    .unwrap();
    let before = s.doc().unwrap().doc.clone();
    let mut path_doc = before.as_ref().clone();
    *path_doc.node_mut(id).unwrap() = before.node(id).unwrap().type_path_shape().unwrap();
    let expected = crate::flatten_raster_effects(&path_doc).unwrap();
    let actual = crate::flatten_raster_effects(&before).unwrap();
    let images = |d: &Document| {
        let mut images = vec![];
        for layer in &d.layers {
            layer.walk(&mut |n| {
                if let NodeKind::Image(im) = &n.kind {
                    images.push((im.width, im.height, im.xf, d.images[&im.key].bytes.to_vec()));
                }
            });
        }
        images
    };
    let want = images(&expected);
    assert!(!want.is_empty());
    assert_eq!(images(&actual), want, "frame and equivalent path keep the same image and placements");
    let mut types = 0;
    for layer in &actual.layers {
        layer.walk(&mut |n| {
            if matches!(n.kind, NodeKind::Text(_)) {
                types += 1;
            }
        });
    }
    assert!(types > 0, "characters remain editable text");
    assert_eq!(s.doc().unwrap().doc, before);
}

/// Restored rows bring their owning stack's paint kind forward, and stale rows leave the proxy alone.
#[test]
fn restored_type_path_rows_keep_their_paint_proxy() {
    use vectorcraft_doc::{AppearanceItem, FillLayer, StrokeLayer};
    for frame in [true, false] {
        for fill in [true, false] {
            let mut s = session();
            let id = area(&mut s);
            let row = |fill| {
                if fill {
                    AppearanceItem::Fill(FillLayer::new(solid("#ff0000")))
                } else {
                    AppearanceItem::Stroke(StrokeLayer::new(solid("#0000ff"), 2.0))
                }
            };
            s.edit("Prepare different paint owners", |d, _| {
                let n = d.node_mut(id).unwrap();
                n.appearance = Appearance { items: vec![row(if frame { !fill } else { fill })], ..Default::default() }.into();
                let NodeKind::Text(t) = &mut n.kind else { panic!("not text") };
                t.type_path_paint = Some(Box::new(Appearance { items: vec![row(if frame { fill } else { !fill })], ..Default::default() }));
                Ok(())
            })
            .unwrap();
            s.execute(if frame { "select.typePath" } else { "select.set" }, &json!({"ids": [id.0]})).unwrap();
            s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
            let saved = s.active_appearance_item.clone();
            s.fill_active = !fill;
            s.restore_appearance_item(saved.clone());
            assert_eq!(s.fill_active, fill, "restored frame={frame} fill={fill}");
            assert_eq!(s.appearance_item(), Some(0));
            s.execute("paint.none", &json!({})).unwrap();
            let appearance = if frame {
                text(&s, id).type_path_paint.map(|ap| *ap).unwrap_or_default()
            } else {
                (*s.doc().unwrap().doc.node(id).unwrap().appearance).clone()
            };
            assert!(appearance.paint_at(Some(0), fill).unwrap().is_none(), "the restored proxy clears its own paint row");
            s.execute(if frame { "select.set" } else { "select.typePath" }, &json!({"ids": [id.0]})).unwrap();
            s.fill_active = !fill;
            s.restore_appearance_item(saved);
            assert_eq!(s.appearance_item(), None, "a row from the other paint owner is stale");
            assert_eq!(s.fill_active, !fill, "a stale row cannot change the proxy");
            s.restore_appearance_item(None);
            assert_eq!(s.fill_active, !fill);
        }
    }
}

/// Defaults sampling remains available without editing selected frame or character paint.
#[test]
fn review6_defaults_only_sample_leaves_type_untouched() {
    let mut s = session();
    let source = area(&mut s);
    s.execute("paint.setFill", &json!({"ids": [source.0], "color": "#ff0000"})).unwrap();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.paint.fill = solid("#0000ff");
    let before = s.doc().unwrap().doc.clone();
    s.execute("appearance.copyFrom", &json!({"source": source.0, "defaultsOnly": true})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.paint.fill, text(&s, source).runs[0].style.fill);
    assert!(s.execute("appearance.copyFrom", &json!({"source": source.0})).is_err());
    assert!(s.execute("appearance.copyFrom", &json!({"source": source.0, "defaultsOnly": true, "append": true})).is_err());
}

/// Aligned stroke options address corresponding strokes despite different fill counts.
#[test]
fn review6_aligned_frame_strokes_resolve_each_row() {
    for advanced in [false, true] {
        let mut s = session();
        let a = area(&mut s);
        let b = area(&mut s);
        s.edit("Prepare unequal stacks", |d, _| {
            for (id, fill) in [(a, true), (b, false)] {
                let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("expected text") };
                let mut ap = Appearance::basic(if fill { solid("#ff0000") } else { Paint::None }, solid("#000000"), 2.0);
                if !fill {
                    ap.remove_item(0);
                }
                t.type_path_paint = Some(Box::new(ap));
            }
            Ok(())
        })
        .unwrap();
        s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
        let cmd = if advanced { "stroke.setAdvanced" } else { "stroke.set" };
        let mut p =
            if advanced { json!({"item": 1, "aligned": true, "arrowScale": [150, 200]}) } else { json!({"item": 1, "aligned": true, "weight": 7}) };
        let original = type_path(&s, a).stroke().cloned();
        s.execute(cmd, &p).unwrap();
        assert_ne!(type_path(&s, a).stroke().cloned(), original);
        assert_eq!(type_path(&s, a).stroke(), type_path(&s, b).stroke());
        let before = s.doc().unwrap().doc.clone();
        p["aligned"] = json!(false);
        assert!(s.execute(cmd, &p).is_err());
        assert_eq!(s.doc().unwrap().doc, before);
        p["item"] = json!(99);
        p["aligned"] = json!(true);
        assert!(s.execute(cmd, &p).is_err());
    }
}

/// Stop marks follow paint ownership even when the text ID and topmost row stay the same.
#[test]
fn review6_gradient_marks_distinguish_frame_and_characters() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.editGradient", &json!({"kind": "linear"})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
    assert_eq!(s.selected_stop(), Some(0));
    let owner = s.gradient_owner();
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    assert_ne!(s.gradient_owner(), owner);
    assert_eq!(s.selected_stop(), None);
    assert_eq!(s.gradient_owner().freeform_point_count(&s), None);
    s.execute("paint.editGradient", &json!({"kind": "freeform"})).unwrap();
    let owner = s.gradient_owner();
    let points = s.proxy_freeform(false).unwrap().0.points.len();
    assert_eq!(owner.freeform_point_count(&s), Some(points));
    assert_eq!(s.gradient_owner(), owner, "reading the same paint retains its owner");
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(owner.freeform_point_count(&s), Some(points), "saved frame marks still count frame points");
}

/// `skipFreeform` leaves out the frames painted with a freeform gradient.
#[test]
fn skip_freeform_leaves_out_frames_with_a_freeform_gradient() {
    let mut s = session();
    let (a, b) = (area(&mut s), area(&mut s));
    for (id, kind) in [(a, "freeform"), (b, "linear")] {
        s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
        s.execute("paint.editGradient", &json!({"kind": kind})).unwrap();
    }
    s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
    let (freeform, linear) = (type_path(&s, a), type_path(&s, b));
    let stops = json!([{"offset": 0, "color": "#00ff00"}, {"offset": 1, "color": "#ffff00"}]);
    let edit = json!({"stops": stops, "skipFreeform": true});
    assert_eq!(s.execute("paint.editGradient", &edit).unwrap()["ids"], json!([b.0]));
    assert_eq!(type_path(&s, a), freeform);
    assert_ne!(type_path(&s, b), linear);

    s.execute("select.typePath", &json!({"ids": [a.0]})).unwrap();
    let (steps, default, last) = (undo_len(&s), s.paint.fill.clone(), s.last_gradient.clone());
    let reverse = json!({"reverse": true, "skipFreeform": true});
    assert_eq!(s.execute("paint.editGradient", &reverse).unwrap()["ids"], json!([]));
    assert_eq!(type_path(&s, a), freeform);
    assert_eq!((undo_len(&s), &s.paint.fill, &s.last_gradient), (steps, &default, &last));
}

#[test]
fn a_stop_edit_remembers_the_gradient_after_a_solid_frame() {
    let mut s = session();
    let (a, b) = (area(&mut s), area(&mut s));
    s.execute("select.typePath", &json!({"ids": [a.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#800080"})).unwrap();
    s.execute("select.typePath", &json!({"ids": [b.0]})).unwrap();
    s.execute("paint.editGradient", &json!({"kind": "linear"})).unwrap();
    s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
    let last_solid = Color::BLACK;
    s.last_solid = last_solid;
    let before = type_path(&s, a);
    s.execute("paint.editGradient", &json!({"stop": {"index": 0, "color": "#00ff00"}})).unwrap();
    assert_eq!(type_path(&s, a), before);
    let after = type_path(&s, b);
    let Paint::Gradient(edited) = &after.fill().unwrap().paint else { panic!("expected an edited gradient") };
    assert_eq!(edited.gradient.stops[0].color.to_hex(), "#00ff00");
    assert_eq!(&s.last_gradient, edited.as_ref());
    assert_eq!(s.last_solid, last_solid);
}

/// Naming one frame lets a freeform gesture leave another selected solid frame alone.
#[test]
fn review6_freeform_named_frame_is_atomic() {
    let mut s = session();
    let a = area(&mut s);
    let b = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [a.0]})).unwrap();
    s.execute("paint.editGradient", &json!({"kind": "freeform"})).unwrap();
    s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    assert!(s.execute("paint.freeform.setPoint", &json!({"index": 0, "at": [80, 90]})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    s.execute("select.typePath", &json!({"ids": [b.0, a.0]})).unwrap();
    s.execute("paint.freeform.selectPoint", &json!({"typePath": a.0, "index": null})).unwrap();
    assert!(s.execute("paint.freeform.selectPoint", &json!({"typePath": 999999, "index": null})).is_err());
    s.execute("paint.freeform.selectPoint", &json!({"typePath": a.0, "index": 0})).unwrap();
    assert!(s.execute("paint.freeform.selectPoint", &json!({"typePath": b.0, "index": 0})).is_err());
    assert!(s.execute("paint.freeform.selectPoint", &json!({"typePath": 999999, "index": 0})).is_err());
    s.execute("paint.freeform.setPoint", &json!({"typePath": a.0, "index": 0, "at": [80, 90]})).unwrap();
    assert_ne!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().doc.node(b), before.node(b));
    let before = s.doc().unwrap().doc.clone();
    assert!(s.execute("paint.freeform.setPoint", &json!({"typePath": 999999, "index": 0, "at": [10, 10]})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
}

/// Frame resizes move placed gradients while preserving text size, stroke width and rejected geometry.
#[test]
fn review6_area_options_and_anchors_move_frame_paint() {
    for anchors in [false, true] {
        let mut s = session();
        let id = area(&mut s);
        s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
        s.execute("paint.editGradient", &json!({"kind": "linear"})).unwrap();
        s.execute("paint.setGradientGeom", &json!({"start": [20, 20], "end": [180, 20]})).unwrap();
        s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
        let before = text(&s, id);
        if anchors {
            s.execute("text.reshapeArea", &json!({"id": id.0, "anchors": [[0,1], [0,2]], "dx": 40, "dy": 0})).unwrap();
        } else {
            s.execute("text.areaOptions", &json!({"ids": [id.0], "width": 200})).unwrap();
        }
        assert_ne!(text(&s, id).type_path_paint, before.type_path_paint);
        assert_eq!(text(&s, id).runs, before.runs);
        assert_eq!(type_path(&s, id).stroke_width(), before.type_path_paint.as_ref().unwrap().stroke_width());
        let changed = text(&s, id);
        s.execute("text.reshapeArea", &json!({"id": id.0, "anchors": [[0,1]], "dx": 5, "dy": 3})).unwrap();
        assert_eq!(text(&s, id).type_path_paint, changed.type_path_paint, "a non-affine corner edit does not stretch placed paint");
        let changed = text(&s, id);
        assert!(s.execute("text.reshapeArea", &json!({"id": id.0, "anchors": [[0,1], [0,2]], "dx": crate::MAX_COORD * 2.0, "dy": 0})).is_err());
        assert_eq!(text(&s, id), changed);
        assert!(s.execute("text.reshapeArea", &json!({"id": id.0, "anchors": [[0,99]], "dx": 10, "dy": 0})).is_err());
        assert_eq!(text(&s, id), changed);
    }
}

/// Transparency controls keep addressing the masked object when its mask selects a type path.
#[test]
fn review6_mask_edit_takes_precedence_over_frame_rows() {
    for row in [false, true] {
        let mut s = session();
        let object = area(&mut s);
        let mask = area(&mut s);
        s.execute("select.set", &json!({"ids": [object.0, mask.0]})).unwrap();
        s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
        s.execute("transparency.editOpacityMask", &json!({})).unwrap();
        let mask = area(&mut s);
        s.execute("select.typePath", &json!({"ids": [mask.0]})).unwrap();
        if row {
            s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
            s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
        }
        let before = text(&s, mask);
        s.execute("transparency.set", &json!({"opacity": 40})).unwrap();
        assert!((s.doc().unwrap().doc.node(object).unwrap().opacity - 0.4).abs() < 1e-6);
        assert_eq!(text(&s, mask), before);
    }
}

/// Every aligned frame-paint route edits equivalent rows and leaves missing rows untouched.
#[test]
fn aligned_type_path_commands_resolve_rows_in_each_frame() {
    use vectorcraft_doc::{AppearanceItem, FillLayer, StrokeLayer};
    let cases = [
        ("paint.setFill", true, json!({"color": "#008080"})),
        ("paint.setStroke", false, json!({"color": "#008080"})),
        ("paint.setFill", true, json!({"opacity": 40})),
        ("paint.setStroke", false, json!({"opacity": 40})),
        ("paint.invert", true, json!({"stroke": false})),
        ("paint.invert", false, json!({"stroke": true})),
        ("paint.complement", true, json!({"stroke": false})),
        ("paint.complement", false, json!({"stroke": true})),
        ("paint.editGradient", true, json!({"stroke": false, "kind": "radial"})),
        ("paint.editGradient", false, json!({"stroke": true, "kind": "radial"})),
        ("paint.setGradientGeom", true, json!({"stroke": false, "start": [10,10], "end": [50,50]})),
        ("paint.setGradientGeom", false, json!({"stroke": true, "start": [10,10], "end": [50,50]})),
        ("paint.freeform.setPoint", true, json!({"stroke": false, "index": 0, "at": [45,55]})),
        ("paint.freeform.setPoint", false, json!({"stroke": true, "index": 0, "at": [45,55]})),
    ];
    for (command, fill, mut params) in cases {
        let mut s = session();
        let a = area(&mut s);
        let b = area(&mut s);
        let empty = area(&mut s);
        let chosen = if fill {
            AppearanceItem::Fill(FillLayer::new(solid("#ff0000")))
        } else {
            AppearanceItem::Stroke(StrokeLayer::new(solid("#ff0000"), 2.0))
        };
        let other = if fill {
            AppearanceItem::Stroke(StrokeLayer::new(solid("#000000"), 2.0))
        } else {
            AppearanceItem::Fill(FillLayer::new(solid("#000000")))
        };
        s.edit("Prepare corresponding rows", |d, _| {
            for (id, rows) in [(a, vec![other.clone(), chosen.clone()]), (b, vec![chosen.clone()])] {
                let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("expected text") };
                t.type_path_paint = Some(Box::new(Appearance { items: rows, ..Default::default() }));
            }
            Ok(())
        })
        .unwrap();
        s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
        if command == "paint.freeform.setPoint" {
            s.execute("paint.editGradient", &json!({"stroke": !fill, "kind": "freeform"})).unwrap();
        }
        s.execute("select.typePath", &json!({"ids": [a.0, b.0, empty.0]})).unwrap();
        let before = type_path(&s, a).items[1].clone();
        let runs = text(&s, a).runs;
        params["item"] = json!(1);
        params["aligned"] = json!(true);
        s.execute(command, &params).unwrap_or_else(|e| panic!("{command} fill={fill}: {e}"));
        let changed = type_path(&s, a).items[1].clone();
        assert_ne!(changed, before, "{command} fill={fill}");
        assert_eq!(changed, type_path(&s, b).items[0], "{command} fill={fill}");
        assert_eq!(type_path(&s, a).items[0], other);
        assert!(text(&s, empty).type_path_paint.is_none());
        assert_eq!(text(&s, a).runs, runs);
        let saved = s.doc().unwrap().doc.clone();
        let selection = s.doc().unwrap().selection.clone();
        let paint = s.paint.clone();
        let active = s.fill_active;
        let undo = undo_len(&s);
        for (aligned, item) in [(false, 1), (true, 99)] {
            params["aligned"] = json!(aligned);
            params["item"] = json!(item);
            assert!(s.execute(command, &params).is_err(), "{command}: requested row is absent");
            assert_eq!(s.doc().unwrap().doc, saved);
            assert_eq!(s.doc().unwrap().selection, selection);
            assert_eq!(s.paint, paint);
            assert_eq!(s.fill_active, active);
            assert_eq!(undo_len(&s), undo);
        }
    }
    for command in ["stroke.weightUp", "stroke.weightDown", "stroke.widthProfile.set"] {
        let mut s = session();
        let id = area(&mut s);
        s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
        s.execute("paint.setStroke", &json!({"color": "#ff0000"})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        let undo = undo_len(&s);
        for mut params in [json!({"item": 0}), json!({"aligned": true})] {
            if command == "stroke.widthProfile.set" {
                params["points"] = json!(null);
            }
            assert!(s.execute(command, &params).is_err(), "{command} has no explicit-row parameter");
            assert_eq!(s.doc().unwrap().doc, before);
            assert_eq!(undo_len(&s), undo);
        }
    }
}

/// Named freeform marks keep their own frame and row through deletion, undo and redo.
#[test]
fn review10_named_freeform_point_tracks_its_frame_and_row() {
    for operation in ["selectPoint", "addPoint", "splitLine"] {
        let mut s = session();
        let a = area(&mut s);
        let b = area(&mut s);
        s.execute("select.typePath", &json!({"ids": [a.0]})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        s.execute("select.typePath", &json!({"ids": [b.0]})).unwrap();
        s.execute("paint.editGradient", &json!({"kind": "freeform"})).unwrap();
        let mut ap = type_path(&s, b);
        let row = ap.items.iter().position(|it| it.is_fill()).unwrap();
        ap.items.push(vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(solid("#00ff00"))));
        s.edit("Prepare named freeform row", |d, _| {
            let NodeKind::Text(t) = &mut d.node_mut(b).unwrap().kind else { panic!("expected text") };
            t.type_path_paint = Some(Box::new(ap));
            Ok(())
        })
        .unwrap();
        s.execute("paint.freeform.addLine", &json!({"item": row, "points": [0, 1]})).unwrap();
        s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
        let params = match operation {
            "selectPoint" => json!({"typePath": b.0, "item": row, "index": 1}),
            "addPoint" => json!({"typePath": b.0, "item": row, "at": [80, 90]}),
            _ => json!({"typePath": b.0, "item": row, "line": 0, "segment": 0}),
        };
        s.execute(&format!("paint.freeform.{operation}"), &params).unwrap();
        let (index, owner) = s.freeform_point.unwrap();
        let count = owner.freeform_point_count(&s).expect("the named gradient owns the mark");
        s.execute("paint.freeform.setPoint", &json!({"typePath": b.0, "item": row, "color": "#0000ff"})).unwrap();
        assert!(index > 0 && index < count);
        s.execute("paint.freeform.deletePoint", &json!({"typePath": b.0, "item": row, "index": 0})).unwrap();
        assert_eq!(s.freeform_point, Some((index - 1, owner)), "{operation}: deletion shifts the named frame's mark");
        assert_eq!(owner.freeform_point_count(&s), Some(count - 1));
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.freeform_point, Some((index, owner)), "{operation}: undo restores the mark");
        assert_eq!(owner.freeform_point_count(&s), Some(count));
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.freeform_point, Some((index - 1, owner)), "{operation}: redo restores the shifted mark");
        let added = s.execute("paint.freeform.addPoint", &json!({"typePath": b.0, "item": row, "at": [70, 80], "line": true})).unwrap()["index"]
            .as_u64()
            .unwrap() as usize;
        let frame = s.doc().unwrap().doc.node(b).unwrap().type_path_shape().unwrap();
        let freeform = frame.proxy_freeform(false, Some(row)).unwrap().0;
        assert!(
            freeform.lines.iter().any(|line| line.windows(2).any(|pair| pair == [index - 1, added] || pair == [added, index - 1])),
            "the new point connects to the named mark"
        );
    }
    // A solid first frame must not hide the mark on the frame the annotator displays.
    let mut s = session();
    let a = area(&mut s);
    let b = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [a.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("select.typePath", &json!({"ids": [b.0]})).unwrap();
    s.execute("paint.editGradient", &json!({"kind": "freeform"})).unwrap();
    s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("paint.freeform.selectPoint", &json!({"typePath": b.0, "index": 1})).unwrap();
    assert_eq!(s.selected_freeform_point(), Some(1));
    s.execute("paint.freeform.deletePoint", &json!({"typePath": b.0, "index": 0})).unwrap();
    assert_eq!(s.selected_freeform_point(), Some(0));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.selected_freeform_point(), Some(1));
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.selected_freeform_point(), Some(0));
    let paint = text(&s, b).type_path_paint;
    s.edit("Show another frame's gradient", |d, _| {
        let NodeKind::Text(t) = &mut d.node_mut(a).unwrap().kind else { panic!("expected text") };
        t.type_path_paint = paint;
        Ok(())
    })
    .unwrap();
    assert_eq!(s.selected_freeform_point(), None, "the mark on B must not appear on A's annotator");
}

/// An unsupported singular target cannot bypass the frame-copy guard.
#[test]
fn review11_copy_target_guard() {
    let mut s = session();
    let id = area(&mut s);
    let source = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    let before = text(&s, id);
    let undo = undo_len(&s);
    assert!(s.execute("appearance.copyFrom", &json!({"source": source.0, "id": source.0})).is_err());
    assert!(s.replay("appearance.copyFrom", &json!({"source": source.0, "id": source.0, "ids": null})).is_err());
    assert_eq!(text(&s, id), before);
    assert_eq!(undo_len(&s), undo);
    s.execute("appearance.copyFrom", &json!({"source": source.0, "ids": [id.0]})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": source.0, "defaultsOnly": true})).unwrap();
}

/// Stroke-row identity survives both first-fill insertion and replacement of the frame stack.
#[test]
fn review11_frame_insert_history() {
    review11_frame_row_history(false);
}

#[test]
fn review11_frame_reset_history() {
    review11_frame_row_history(true);
}

fn review11_frame_row_history(reset: bool) {
    {
        let mut s = session();
        let id = area(&mut s);
        s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
        s.execute("paint.setStroke", &json!({"color": "#ff0000"})).unwrap();
        s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
        let (command, params) = if reset { ("paint.default", json!({})) } else { ("paint.setFill", json!({"color": "#0000ff"})) };
        s.execute(command, &params).unwrap();
        let after = s.appearance_item();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.appearance_item(), Some(0), "{command}: undo restores stroke");
        s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.appearance_item(), after, "{command}: redo follows the row");
        if !reset {
            let undo = undo_len(&s);
            s.execute(command, &params).unwrap();
            assert_eq!(undo_len(&s), undo);
            assert_eq!(s.appearance_item(), after);
        }
    }
}

/// Creating a radial stroke places it before applying its aspect; stop-only edits do not create rows.
#[test]
fn review11_missing_stroke_gradient_geometry() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.editGradient", &json!({"stroke": true, "stop": {"index": 0, "color": "#ffffff"}})).unwrap();
    assert!(type_path(&s, id).stroke().is_none());
    s.execute("paint.editGradient", &json!({"stroke": true, "kind": "radial", "aspect": 50})).unwrap();
    let first = type_path(&s, id).stroke_paint();
    assert!(matches!(&first, Paint::Gradient(g) if g.geom.is_some_and(|geom| (geom.aspect - 0.5).abs() < 1e-6)));
    s.execute("paint.editGradient", &json!({"stroke": true, "aspect": 80})).unwrap();
    assert_ne!(type_path(&s, id).stroke_paint(), first);
    let before = text(&s, id);
    assert!(s.execute("paint.editGradient", &json!({"stroke": true, "aspect": -50})).is_err());
    assert_eq!(text(&s, id), before);
}

/// A missing stroke and an existing unpainted row start from the same ramp, edited once.
#[test]
fn review12_missing_stroke_gradient_edits_once() {
    fn setup(existing: bool, custom_default: bool) -> (Session, NodeId) {
        let mut s = session();
        if custom_default {
            s.execute(
                "paint.editGradient",
                &json!({"stroke": true, "defaultsOnly": true,
                    "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}),
            )
            .unwrap();
        }
        let id = area(&mut s);
        s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
        if existing {
            s.edit("Unpainted frame stroke", |d, _| {
                let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("text") };
                t.type_path_paint.get_or_insert_with(|| Box::new(Appearance::default())).set_stroke(Paint::None);
                Ok(())
            })
            .unwrap();
        }
        (s, id)
    }
    for existing in [false, true] {
        for custom_default in [false, true] {
            let (mut control, control_id) = setup(true, custom_default);
            control.execute("paint.editGradient", &json!({"stroke": true})).unwrap();
            let Paint::Gradient(base) = type_path(&control, control_id).stroke_paint() else { panic!("gradient") };
            let (mut s, id) = setup(existing, custom_default);
            let before = text(&s, id);
            let undo = undo_len(&s);
            s.execute("paint.editGradient", &json!({"stroke": true, "reverse": true})).unwrap();
            let Paint::Gradient(after) = type_path(&s, id).stroke_paint() else { panic!("gradient") };
            assert_ne!(after.gradient, base.gradient, "reverse must change the ramp");
            for t in [0.0, 0.25, 0.75, 1.0] {
                assert_eq!(
                    after.gradient.sample(t).0,
                    base.gradient.sample(1.0 - t).0,
                    "existing={existing}, custom_default={custom_default}, sample={t}"
                );
            }
            assert!(type_path(&s, id).stroke_width() > 0.0);
            assert_eq!(text(&s, id).runs, before.runs);
            assert_eq!(undo_len(&s), undo + 1);
            let edited = text(&s, id);
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(text(&s, id), before);
            s.execute("edit.redo", &json!({})).unwrap();
            assert_eq!(text(&s, id), edited);
        }
    }
}

/// Implicit queries report the frame row, while explicit IDs report the text object.
#[test]
fn review11_transparency_query_target() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 40, "blend": "Multiply"})).unwrap();
    let row = s.execute("transparency.info", &json!({})).unwrap();
    assert_eq!(row["opacity"], json!(40.0));
    assert_eq!(s.replay("transparency.info", &json!({"ids": null, "id": null})).unwrap(), row);
    s.execute("paint.none", &json!({})).unwrap();
    assert_eq!(s.execute("transparency.info", &json!({})).unwrap(), row);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let object = s.execute("transparency.info", &json!({"id": id.0})).unwrap();
    assert_eq!(object["opacity"], json!(100.0));
    assert_ne!(row["blend"], object["blend"]);
    assert!(s.execute("appearance.setActiveItem", &json!({"index": 999})).is_err());
    assert_eq!(s.execute("transparency.info", &json!({})).unwrap(), row);
    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    assert!(s.execute("transparency.info", &json!({})).unwrap()["opacity"].is_null());
    let other = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [other.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 60})).unwrap();
    s.execute("select.typePath", &json!({"ids": [id.0, other.0]})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    let mixed = s.execute("transparency.info", &json!({})).unwrap();
    assert!(mixed["opacity"].is_null() && mixed["blend"].is_null());
    let missing = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [missing.0]})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("select.typePath", &json!({"ids": [id.0, missing.0]})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    assert_eq!(s.execute("transparency.info", &json!({})).unwrap()["opacity"], json!(40.0));
}

/// A displayed mark belongs to one frame and one paint kind, including without an explicit index.
#[test]
fn review11_freeform_kind_owner() {
    review11_freeform_mark_target(true);
}

#[test]
fn review11_freeform_displayed_target() {
    review11_freeform_mark_target(false);
}

fn review11_freeform_mark_target(check_kind: bool) {
    let mut s = session();
    let a = area(&mut s);
    let b = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [a.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("select.typePath", &json!({"ids": [b.0]})).unwrap();
    s.execute("paint.editGradient", &json!({"kind": "freeform"})).unwrap();
    s.execute("paint.editGradient", &json!({"stroke": true, "kind": "freeform"})).unwrap();
    let ids = if check_kind { vec![b.0] } else { vec![a.0, b.0] };
    s.execute("select.typePath", &json!({"ids": ids})).unwrap();
    s.fill_active = true;
    s.execute("paint.freeform.selectPoint", &json!({"typePath": b.0, "index": 1})).unwrap();
    let before_a = text(&s, a);
    let before_b = text(&s, b);
    if check_kind {
        assert!(s.execute("paint.freeform.setPoint", &json!({"stroke": true, "color": "#0000ff"})).is_err());
        assert_eq!(text(&s, b), before_b);
    }
    s.execute("paint.freeform.setPoint", &json!({"color": "#0000ff"})).unwrap();
    assert_ne!(text(&s, b), before_b);
    assert_eq!(text(&s, a), before_a);
    s.execute("paint.freeform.setPoint", &json!({"typePath": b.0, "stroke": true, "index": 1, "color": "#0000ff"})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.freeform.selectPoint", &json!({"index": null})).unwrap();
    assert!(s.selected_freeform_point().is_none(), "a cleared paint still allows deselection");
}

/// Placement-only stroke edits also create the stroke before resolving automatic geometry.
#[test]
fn review11_missing_stroke_vector_geometry() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setGradientGeom", &json!({"stroke": true, "aspect": 50})).unwrap();
    let first = type_path(&s, id).stroke_paint();
    assert!(matches!(&first, Paint::Gradient(g) if g.geom.is_some_and(|geom| (geom.aspect - 0.5).abs() < 1e-6)));
    s.execute("paint.setGradientGeom", &json!({"stroke": true, "aspect": 80})).unwrap();
    assert_ne!(type_path(&s, id).stroke_paint(), first);
    let before = text(&s, id);
    assert!(s.execute("paint.setGradientGeom", &json!({"stroke": true, "start": [20,20]})).is_err());
    assert_eq!(text(&s, id), before);
}

/// Binding an implicit frame mark cannot turn a tool's default colors into editable artwork.
#[test]
fn review11_freeform_implicit_tool_colors_remain_uneditable() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.editGradient", &json!({"kind": "freeform"})).unwrap();
    s.select_tool("livePaintBucket", ViewInfo::default()).unwrap();
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.freeform.selectPoint", &json!({"typePath": id.0, "index": 1})).unwrap();
    let before = text(&s, id);
    let undo = undo_len(&s);
    assert!(s.execute("paint.freeform.setPoint", &json!({"color": "#ff00ff"})).is_err());
    assert_eq!(text(&s, id), before);
    assert_eq!(undo_len(&s), undo);
    assert!(s.execute("paint.freeform.setPoint", &json!({"color": "#ff00ff", "aligned": "yes"})).is_err());
    assert_eq!(text(&s, id), before);
    s.execute("paint.freeform.setPoint", &json!({"typePath": id.0, "index": 1, "color": "#ff00ff"})).unwrap();
    assert_ne!(text(&s, id), before);
}

/// Restoring frame selections filters targets that selection commands cannot replay.
#[test]
fn review13_restore_frame_selection_is_replayable() {
    for state in ["visible", "hidden", "locked", "isolated", "allHidden", "converted"] {
        let mut s = session();
        let a = area(&mut s);
        let b = area(&mut s);
        s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
        let saved = s.doc().unwrap().selection.clone();
        let uid = s.doc().unwrap().uid;
        s.execute("select.none", &json!({})).unwrap();
        if state == "allHidden" {
            s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
        }
        if state == "converted" {
            s.execute("type.convertToPointType", &json!({"ids": [a.0]})).unwrap();
        }
        let st = s.active_mut().unwrap();
        match state {
            "hidden" => Arc::make_mut(&mut st.doc).node_mut(a).unwrap().visible = false,
            "locked" => Arc::make_mut(&mut st.doc).node_mut(a).unwrap().locked = true,
            "isolated" => st.isolation = Some(b),
            "allHidden" => {
                Arc::make_mut(&mut st.doc).node_mut(a).unwrap().visible = false;
                Arc::make_mut(&mut st.doc).node_mut(b).unwrap().visible = false;
            }
            _ => {}
        }
        let start = s.journal.len();
        s.restore_selection(uid, saved).unwrap();
        let selected = s.doc().unwrap().selection.clone();
        assert_eq!(selected.contains(a), state == "visible", "{state}");
        assert_eq!(selected.contains(b), state != "allHidden");
        let steps = s.journal.since(start).to_vec();
        s.execute("select.none", &json!({})).unwrap();
        for (command, params) in steps {
            s.execute(&command, &params).unwrap();
        }
        assert_eq!(s.doc().unwrap().selection.objects, selected.objects);
        assert_eq!(s.doc().unwrap().selection.is_type_paths(), state != "allHidden");
    }
}

/// An unavailable frame should not prevent playback from restoring the remaining frame targets.
#[test]
fn replaying_a_type_path_restoration_keeps_the_eligible_frames() {
    for change in ["hide", "delete", "convert"] {
        let mut s = session();
        let unavailable = area(&mut s);
        let visible = area(&mut s);
        match change {
            "hide" => s.execute("layer.setProps", &json!({"id": unavailable.0, "visible": false})).unwrap(),
            "delete" => s.execute("edit.clear", &json!({"ids": [unavailable.0]})).unwrap(),
            _ => s.execute("type.convertToPointType", &json!({"ids": [unavailable.0]})).unwrap(),
        };
        s.execute("select.none", &json!({})).unwrap();
        let params = json!({"ids": [unavailable.0, visible.0]});
        assert!(s.execute("select.typePath", &params).is_err());
        s.replay("command.batch", &json!({"commands": [{"command": "select.typePath", "params": params, "restoredSelection": true}]})).unwrap();
        let selection = &s.doc().unwrap().selection;
        assert_eq!(selection.objects, [visible]);
        assert!(selection.is_type_paths());
    }
}

/// A departing tool's restoration whose only frame became point type leaves the current pick alone.
#[test]
fn replaying_a_type_path_restoration_with_no_eligible_frame_keeps_the_selection() {
    let mut s = session();
    let converted = area(&mut s);
    let other = area(&mut s);
    s.execute("type.convertToPointType", &json!({"ids": [converted.0]})).unwrap();
    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    let params = json!({"ids": [converted.0]});
    let result =
        s.replay("command.batch", &json!({"commands": [{"command": "select.typePath", "params": params, "restoredSelection": true}]})).unwrap();
    assert_eq!(result["results"][0]["skipped"], true);
    assert_eq!(s.doc().unwrap().selection.objects, [other]);
}

#[test]
fn replaying_a_type_path_restoration_with_new_art_keeps_the_selection_if_the_frame_became_point_type() {
    let mut s = session();
    let other = id_of(&s.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 20, "height": 20})).unwrap());
    s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
    let frame = id_of(&s.execute("text.create", &json!({"x": 20, "y": 20, "area": {"width": 160, "height": 120}, "text": "Hi"})).unwrap());
    s.execute("select.typePath", &json!({"ids": [frame.0]})).unwrap();
    let st = s.doc().unwrap();
    let uid = st.uid;
    let saved = st.selection.clone();
    assert!(saved.new_art.contains(&frame));
    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    let start = s.journal.len();
    s.restore_tool_selection(uid, saved).unwrap();
    assert!(s.doc().unwrap().selection.new_art.contains(&frame));
    let steps = s.journal.since(start).to_vec();

    s.execute("type.convertToPointType", &json!({"ids": [frame.0]})).unwrap();
    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    let before = s.doc().unwrap().selection.clone();
    for (command, params) in steps {
        s.replay(&command, &params).unwrap();
    }
    assert_eq!(s.doc().unwrap().selection, before);
}

/// Clearing a named mark validates the target and row, but needs no remaining gradient.
#[test]
fn review13_named_freeform_clear_after_repaint() {
    let mut s = session();
    let a = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [a.0]})).unwrap();
    s.execute("paint.editGradient", &json!({"kind": "freeform"})).unwrap();
    s.execute("paint.freeform.selectPoint", &json!({"typePath": a.0, "item": 0, "index": 1})).unwrap();
    assert!(s.freeform_point.is_some());
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let mark = s.freeform_point;
    for p in
        [json!({"typePath": a.0 + 100, "index": null}), json!({"typePath": a.0, "item": 100, "index": null}), json!({"typePath": a.0, "index": 0})]
    {
        assert!(s.execute("paint.freeform.selectPoint", &p).is_err());
        assert_eq!(s.freeform_point, mark);
    }
    s.execute("paint.freeform.selectPoint", &json!({"typePath": a.0, "item": 0, "index": null})).unwrap();
    assert!(s.freeform_point.is_none());
    s.execute("paint.freeform.selectPoint", &json!({"typePath": a.0, "index": null})).unwrap();
}

/// Picker no-op detection compares frame paints, including links and missing rows.
#[test]
fn review13_picker_compares_frame_paints() {
    for stroke in [false, true] {
        let mut s = session();
        let a = area(&mut s);
        let b = area(&mut s);
        let command = if stroke { "paint.setStroke" } else { "paint.setFill" };
        for (id, color) in [(a, "#000000"), (b, "#ff0000")] {
            s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
            s.execute(command, &json!({"color": color})).unwrap();
        }
        s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
        assert!(!s.proxy_shows_all(stroke));
        s.execute(command, &json!({"color": "#000000"})).unwrap();
        assert!(s.proxy_shows_all(stroke));
        s.edit("Change only frame paint link", |d, _| {
            let NodeKind::Text(t) = &mut d.node_mut(b).unwrap().kind else { panic!("text") };
            let ap = t.type_path_paint.as_mut().unwrap();
            let p = if stroke { &mut ap.stroke_mut().unwrap().paint } else { &mut ap.fill_mut().unwrap().paint };
            let Paint::Solid { swatch, .. } = p else { panic!("solid") };
            *swatch = Some("Linked".into());
            Ok(())
        })
        .unwrap();
        assert!(!s.proxy_shows_all(stroke), "links matter despite equal colors");
        s.execute(command, &json!({"color": "#000000"})).unwrap();
        let row = type_path(&s, a).items.iter().rposition(|it| it.is_fill() != stroke).unwrap();
        s.execute("appearance.setActiveItem", &json!({"index": row})).unwrap();
        assert!(s.proxy_shows_all(stroke));
        s.edit("Remove second frame paint", |d, _| {
            let NodeKind::Text(t) = &mut d.node_mut(b).unwrap().kind else { panic!("text") };
            t.type_path_paint = None;
            Ok(())
        })
        .unwrap();
        assert!(!s.proxy_shows_all(stroke), "an absent row differs from the shown paint");
    }
}

/// Threaded copies move placed frame paint with their new origin.
#[test]
fn review13_threaded_frame_moves_placed_paint() {
    for target in [json!({"at": [220,20]}), json!({"rect": [220,20,160,120]})] {
        let mut s = session();
        let a = area(&mut s);
        s.execute("select.typePath", &json!({"ids": [a.0]})).unwrap();
        s.execute("paint.editGradient", &json!({"kind": "linear"})).unwrap();
        s.execute("paint.setGradientGeom", &json!({"start": [20,20], "end": [180,20]})).unwrap();
        s.edit("Add a placed pattern row", |d, _| {
            let NodeKind::Text(t) = &mut d.node_mut(a).unwrap().kind else { panic!("text") };
            t.type_path_paint.as_mut().unwrap().items.push(vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::Pattern {
                pattern: "Tile".into(),
                xf: Affine::translate((3.0, 4.0)),
            })));
            Ok(())
        })
        .unwrap();
        let original = text(&s, a);
        let before = s.doc().unwrap().doc.clone();
        let undo = undo_len(&s);
        assert!(s.execute("text.thread.add", &json!({"from": a.0, "at": [220]})).is_err());
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(undo_len(&s), undo);
        let mut params = target;
        params["from"] = json!(a.0);
        let v = s.execute("text.thread.add", &params).unwrap();
        let b = id_of(&v);
        let mut expected = original.type_path_paint.clone().unwrap();
        expected.transform_gradients(Affine::translate((200.0, 0.0)));
        let Paint::Pattern { xf, .. } = expected.items.last_mut().unwrap().paint_mut() else { panic!("pattern") };
        *xf = Affine::translate((203.0, 4.0));
        assert_eq!(text(&s, b).type_path_paint.as_deref(), Some(&*expected));
        assert_eq!(text(&s, a).type_path_paint, original.type_path_paint);
    }
}

/// Outlining refuses to discard hidden frame paint, while ordinary conversions still work.
#[test]
fn review13_outlines_preserve_hidden_frame_paint() {
    for (perspective, painted) in [(true, true), (true, false), (false, true)] {
        let mut s = session();
        let a = area(&mut s);
        if painted {
            s.execute("select.typePath", &json!({"ids":[a.0]})).unwrap();
            s.execute("paint.setFill", &json!({"color":"#ff0000"})).unwrap();
        }
        s.execute("select.set", &json!({"ids":[a.0]})).unwrap();
        if perspective {
            Arc::make_mut(&mut s.active_mut().unwrap().doc).node_mut(a).unwrap().extras_mut().perspective =
                Some(Box::new(vectorcraft_doc::PerspectiveAttachment::new("left", 0.0)));
        }
        let before = s.doc().unwrap().doc.clone();
        let undo = undo_len(&s);
        let result = s.execute("type.createOutlines", &json!({}));
        if perspective && painted {
            assert!(result.is_err());
            assert_eq!(s.doc().unwrap().doc, before);
            assert_eq!(undo_len(&s), undo);
        } else {
            result.unwrap();
        }
    }
}
