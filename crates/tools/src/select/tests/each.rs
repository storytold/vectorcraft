//! Drags of the key object's bounding box with the Control bar's Transform Each switch on: which transform a drag
//! previews while it copies, moves pattern tiles alone, or neither.

use super::*;

/// The key object `key` and another object (300, 300)-(400, 400), both selected.
fn pair(key: Rect) -> (Document, Selection) {
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let ids = [key, Rect::new(300.0, 300.0, 400.0, 400.0)].map(|r| {
        let id = d.alloc_id();
        d.insert(Some(l), 0, Node::path(id, craft_geom::shapes::rectangle(r), Appearance::default_art())).unwrap();
        id
    });
    let mut s = Selection::default();
    s.set(ids);
    s.key = Some(ids[0]);
    (d, s)
}

const KEY: Rect = Rect::new(100.0, 100.0, 200.0, 200.0);

fn each(cx: ToolContext<'_>) -> ToolContext<'_> {
    ToolContext { transform_key_object_each: true, smart_guides: false, snap_to_point: false, snap_to_grid: false, ..cx }
}

/// The params of the last transform preview in `out`.
#[track_caller]
fn transform_preview(out: &[Action]) -> &Value {
    let Some((cmd, v)) = out.iter().rev().find_map(|a| if let Action::Preview(cmd, v) = a { Some((cmd, v)) } else { None }) else {
        panic!("no preview: {out:?}")
    };
    assert_eq!(cmd, "object.transform");
    v
}

/// The matrix of the last preview of `out`, and whether each object takes its own transform.
#[track_caller]
fn previewed(out: &[Action]) -> (Affine, bool) {
    let v = transform_preview(out);
    let c: Vec<f64> = v["matrix"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
    (Affine::new([c[0], c[1], c[2], c[3], c[4], c[5]]), v["keyObjectEach"] == true)
}

#[track_caller]
fn assert_fixes(m: Affine, x: f64, y: f64) {
    let p = Point::new(x, y);
    assert!((m * p).distance(p) < 1e-9, "{p:?} goes to {:?}", m * p);
}

/// Holding the backquote key, a drag of a handle scales the pattern tiles of the selection as one, as far as the key
/// object's box is dragged, about the opposite handle of the whole selection's box, or with Alt about its center.
/// Letting go of the key during the drag scales each object again.
#[test]
fn a_pattern_drag_of_a_handle_acts_about_the_whole_box() {
    let (d, s) = pair(KEY);
    let p = paint();
    let c = each(cx(&d, &s, &p));
    let mut t = SelectionTool::default();
    t.pointer(&c, &ev(PointerKind::Down, 100.0, 100.0));
    let drag = ev(PointerKind::Drag, 0.0, 0.0);
    let alt = Mods { alt: true, ..Mods::default() };
    for (event, own, fixed) in [
        (drag, true, 200.0),
        (PointerEvent { backquote: true, ..drag }, false, 400.0),
        (PointerEvent { backquote: true, ..drag.with_mods(alt) }, false, 250.0),
        (drag.with_mods(alt), true, 150.0),
        (drag, true, 200.0),
    ] {
        let (m, is_own) = previewed(&t.pointer(&c, &event));
        assert_eq!(is_own, own, "{event:?}");
        assert_fixes(m, fixed, fixed);
        let scale = if event.mods.alt { 3.0 } else { 2.0 };
        assert!((m.as_coeffs()[0] - scale).abs() < 1e-9 && (m.as_coeffs()[3] - scale).abs() < 1e-9, "{event:?}: {m:?}");
    }
}

/// An edge shear fixes the opposite edge of the key object's box. Backquote keeps the slant
/// and fixes the opposite edge of the whole selection, as a shear of pattern tiles with the switch off does.
#[test]
fn an_edge_shear_uses_the_key_box_until_backquote_is_held() {
    let (d, s) = pair(KEY);
    let p = paint();
    let c = each(cx(&d, &s, &p));
    let off = ToolContext { transform_key_object_each: false, ..c };
    let press = ev(PointerKind::Down, 150.0, KEY.y0 - 8.0);
    let drag = ev(PointerKind::Drag, 170.0, press.pos.y);
    let mut t = SelectionTool::default();
    t.pointer(&c, &press);
    let out = t.pointer(&c, &drag);
    let (m, own) = previewed(&out);
    assert!(own);
    assert_fixes(m, KEY.center().x, KEY.y1);
    let top = Point::new(KEY.center().x, KEY.y0);
    assert!((m * top).distance(top + (drag.pos - press.pos)) < 1e-9);

    let pattern = PointerEvent { backquote: true, ..drag };
    let out = t.pointer(&c, &pattern);
    let (tiles, own) = previewed(&out);
    assert!(!own);
    let whole = shown_transform_box(&off).unwrap().rect;
    assert_fixes(tiles, whole.center().x, whole.y1);

    // The taller box needs a longer drag for the same slant.
    let delta = (drag.pos - press.pos) * (whole.height() / KEY.height());
    let mut t = SelectionTool::default();
    t.pointer(&off, &press);
    let off_out = t.pointer(&off, &PointerEvent { pos: press.pos + delta, ..pattern });
    let (off_m, _) = previewed(&off_out);
    for corner in [Point::ZERO, Point::new(100.0, 0.0), Point::new(0.0, 100.0)] {
        assert!((tiles * corner).distance(off_m * corner) < 1e-6, "{corner:?}");
    }
    let mut params = transform_preview(&out).clone();
    params["matrix"] = transform_preview(&off_out)["matrix"].clone();
    assert_eq!(&params, transform_preview(&off_out));
}

/// A drag that turns the key object turns a copy with Alt, and pattern tiles alone with the backquote key, about the
/// center of the whole selection's box. The preview selects the copies, which have no key object, and letting go of Alt
/// during the drag turns each object again.
#[test]
fn a_copy_or_pattern_drag_turns_the_selection_as_one() {
    let (d, s) = pair(KEY);
    let p = paint();
    let c = each(cx(&d, &s, &p));
    let mut copies = s.clone();
    copies.key = None;
    let copied = ToolContext { selection: &copies, ..c };
    let mut t = SelectionTool::default();
    assert_eq!(t.pointer(&c, &ev(PointerKind::Down, 210.0, 210.0)), vec![Action::Begin("Rotate".into())]);
    let drag = ev(PointerKind::Drag, 90.0, 210.0);
    let alt = drag.with_mods(Mods { alt: true, ..Mods::default() });
    let pattern = PointerEvent { backquote: true, ..drag };
    for (context, event, own, center) in
        [(&c, drag, true, 150.0), (&c, alt, false, 250.0), (&copied, alt, false, 250.0), (&copied, drag, true, 150.0), (&c, pattern, false, 250.0)]
    {
        let (m, is_own) = previewed(&t.pointer(context, &event));
        assert_eq!(is_own, own, "{event:?}");
        assert_fixes(m, center, center);
        // A quarter turn.
        assert!((m * Point::new(center + 60.0, center + 60.0)).distance(Point::new(center - 60.0, center + 60.0)) < 1e-9, "{event:?}");
    }
    // Alt as the button goes up decides too.
    let up = t.pointer(&c, &PointerEvent { kind: PointerKind::Up, ..alt });
    let (m, own) = previewed(&up);
    assert!(!own);
    assert_fixes(m, 250.0, 250.0);
    assert_eq!(up.last(), Some(&Action::Commit));
}

/// With Level Guides While Rotating, a turn of the key object takes the levels of its own sides, and a copy also those
/// of the other selected objects: here a side 10° off the page's, which a turn of 9.5° brings nearly level.
#[test]
fn a_copy_turns_onto_the_levels_of_the_whole_selection() {
    let (mut d, s) = pair(KEY);
    let turn = |deg: f64, x: f64| {
        let at = craft_geom::Vec2::new(x, x);
        Affine::translate(at) * craft_geom::rotate_deg(deg) * Affine::translate(-at)
    };
    d.node_mut(s.objects[1]).unwrap().transform(turn(-10.0, 350.0), Scaling::default());
    let p = paint();
    let c = ToolContext { smart_guides: true, rotation_level_guides: true, ..each(cx(&d, &s, &p)) };
    let to = turn(9.5, 150.0) * Point::new(210.0, 210.0);
    let turned = |alt: bool| {
        let mut t = SelectionTool::default();
        t.pointer(&c, &ev(PointerKind::Down, 210.0, 210.0));
        let out = t.pointer(&c, &ev(PointerKind::Drag, to.x, to.y).with_mods(Mods { alt, ..Mods::default() }));
        let [a, b, ..] = previewed(&out).0.as_coeffs();
        b.atan2(a).to_degrees()
    };
    assert!((turned(false) - 9.5).abs() < 1e-6, "{}", turned(false));
    assert!((turned(true) - 10.0).abs() < 1e-6, "{}", turned(true));
}

/// With Use Preview Bounds, a handle drag gives the key object's visual box its size.
#[test]
fn a_visual_box_drag_sizes_the_key_object() {
    let (d, s) = pair(KEY);
    let p = paint();
    let c = ToolContext { preview_bounds: true, ..each(cx(&d, &s, &p)) };
    let r = shown_transform_box(&c).unwrap().rect;
    let mut t = SelectionTool::default();
    t.pointer(&c, &ev(PointerKind::Down, r.x1, r.y1));
    let out = t.pointer(&c, &ev(PointerKind::Drag, r.x1 + r.width(), r.y1));
    let [Action::Preview(cmd, v)] = out.as_slice() else { panic!("{out:?}") };
    assert_eq!((cmd.as_str(), &v["keyObjectEach"]), ("object.setBounds", &json!(true)));
    assert!((v["width"].as_f64().unwrap() - 2.0 * r.width()).abs() < 1e-9, "{v}");
}

/// A press works on the key object's box as the document has it when the drag begins, not as it was shown.
#[test]
fn a_settled_press_takes_the_key_objects_box_there_is_now() {
    let ((shown, s), (now, _)) = (pair(KEY), pair(Rect::new(100.0, 100.0, 250.0, 250.0)));
    let p = paint();
    let (shown, now) = (each(cx(&shown, &s, &p)), each(cx(&now, &s, &p)));
    let mut t = SelectionTool::default();
    t.press_shown(&shown, &now, &ev(PointerKind::Down, 200.0, 200.0));
    let (m, own) = previewed(&t.pointer(&now, &ev(PointerKind::Drag, 350.0, 350.0)));
    assert!(own);
    assert_fixes(m, 100.0, 100.0);
    assert!((m.as_coeffs()[0] - 2.0).abs() < 1e-9, "{m:?}");
}
