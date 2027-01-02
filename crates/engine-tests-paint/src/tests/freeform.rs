//! Freeform gradients through commands: the first application (M3.81), transforms and warps, and
//! the point and line commands (M3.82).

use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_color::{Color, Freeform, GradientKind, GradientPaint, Paint};

use crate::*;

include!("../../../engine/src/tests/support/freeform.rs");

fn close(a: Point, b: Point) -> bool {
    a.distance(b) < 1e-6
}

// ---------- M3.81: the first application, transforms, warps and saving ----------

#[test]
fn the_first_application_places_points_inside_the_shape() {
    let mut s = session();
    // An ellipse: the box's corners are outside it.
    let id = shape(&mut s, "shape.ellipse", 100.0, 100.0, 300.0, 100.0);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.editGradient", &json!({"kind": "freeform"})).unwrap();
    let g = fill_gradient(&s, id);
    assert_eq!(g.gradient.kind, GradientKind::Freeform);
    let f = g.freeform.as_ref().unwrap();
    let inside = node(&s, id).contains_fn();
    assert!(f.points.len() >= 4 && f.points.iter().all(|p| inside(p.at)), "{:?}", f.points);
    // The stops follow the points' colours (swatch chips and exports show them).
    assert_eq!(g.gradient.stops.iter().map(|st| st.color).collect::<Vec<_>>(), f.points.iter().map(|p| p.color).collect::<Vec<_>>());
    // Draw mode: freeform only.
    s.execute("paint.editGradient", &json!({"mode": "lines"})).unwrap();
    assert_eq!(points(&s, id).mode, vectorcraft_color::FreeformMode::Lines);
    assert_eq!(points(&s, id).points, f.points, "the points stay");
    s.execute("paint.editGradient", &json!({"kind": "linear"})).unwrap();
    assert!(fill_gradient(&s, id).freeform.is_none(), "a linear gradient drops the points");
    let e = s.execute("paint.editGradient", &json!({"mode": "lines"})).unwrap_err().to_string();
    assert!(e.contains("freeform"), "{e}");
}

#[test]
fn new_stops_recolour_the_points() {
    let (mut s, id) = freeform_rect();
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    s.execute("paint.editGradient", &json!({"stops": stops})).unwrap();
    let f = points(&s, id);
    assert_eq!((f.points[0].color.to_hex(), f.points.last().unwrap().color.to_hex()), ("#ff0000".into(), "#0000ff".into()));
}

#[test]
fn skip_freeform_stops_leave_selected_freeform_points_unchanged() {
    let (mut s, freeform) = freeform_rect();
    let before = points(&s, freeform);
    let linear = shape(&mut s, "shape.rectangle", 300.0, 100.0, 100.0, 100.0);
    run(&mut s, "paint.editGradient", json!({"kind": "linear"}));
    run(&mut s, "select.set", json!({"ids": [linear.0, freeform.0]}));
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    run(&mut s, "paint.editGradient", json!({"stops": stops.clone(), "skipFreeform": true}));
    assert_eq!(points(&s, freeform).points, before.points, "the freeform points keep their colors");
    let edited = fill_gradient(&s, linear).gradient.stops.iter().map(|st| st.color.to_hex()).collect::<Vec<_>>();
    assert_eq!(edited, ["#ff0000", "#0000ff"], "the linear gradient takes the stops");
    let e = s.execute("paint.editGradient", &json!({"stops": stops.clone(), "skipFreeform": 1})).unwrap_err().to_string();
    assert!(e.contains("skipFreeform"), "{e}");
    // The params are still checked against the freeform gradient left out.
    run(&mut s, "select.set", json!({"ids": [freeform.0]}));
    assert!(s.execute("paint.editGradient", &json!({"stops": stops, "skipFreeform": true, "spread": "repeat"})).is_err());
    assert_eq!(points(&s, freeform).points, before.points);
}

/// An aligned row left out by `skipFreeform` stays the row the other objects are matched with, and each of them is
/// checked on its own row.
#[test]
fn skip_freeform_keeps_the_aligned_row_of_each_object() {
    let (mut s, freeform) = freeform_rect();
    let linear = shape(&mut s, "shape.rectangle", 300.0, 100.0, 100.0, 100.0);
    run(&mut s, "paint.editGradient", json!({"kind": "linear"}));
    let row = node(&s, linear).appearance.items.iter().position(|item| item.is_fill()).unwrap();
    assert!(node(&s, freeform).appearance.items[row].is_fill());
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    let edit = |ids: [NodeId; 2]| json!({"ids": ids.map(|id| id.0), "item": row, "aligned": true, "stops": stops.clone(), "skipFreeform": true});
    let (before, default) = (s.doc().unwrap().doc.clone(), s.paint.fill.clone());
    assert_eq!(run(&mut s, "paint.editGradient", edit([freeform, linear]))["ids"], json!([]));
    assert_eq!(s.paint.fill, default, "an edit without a row to change leaves the default for new art");
    assert_eq!(s.doc().unwrap().doc, before, "the linear fill is not the row of the first object");

    // Type with freeform characters under the linear fill, at another index than the first object has it.
    let text = NodeId(run(&mut s, "text.create", json!({"x": 20, "y": 300, "text": "AB"}))["id"].as_u64().unwrap());
    run(&mut s, "paint.editGradient", json!({"ids": [text.0], "stroke": false, "kind": "freeform"}));
    s.edit("Add Fill", |d, _| {
        let fill = d.node(linear).unwrap().appearance.items[row].clone();
        let mut stroke = d.node(linear).unwrap().appearance.items.iter().find(|item| !item.is_fill()).unwrap().clone();
        *stroke.paint_mut() = Paint::solid(Color::rgb8(0, 255, 0));
        let mut items = vec![stroke; row + 1];
        items.push(fill);
        d.node_mut(text).unwrap().appearance.items = items;
        Ok(())
    })
    .unwrap();
    let characters = node(&s, text).kind.clone();
    assert_eq!(run(&mut s, "paint.editGradient", edit([linear, text]))["ids"], json!([linear.0, text.0]));
    assert_eq!(node(&s, text).kind, characters, "the characters keep their paint");
    let Paint::Gradient(edited) = node(&s, text).appearance.items[row + 1].paint() else { panic!("the fill keeps a gradient") };
    assert_eq!(edited.gradient.stops.iter().map(|st| st.color.to_hex()).collect::<Vec<_>>(), ["#ff0000", "#0000ff"]);
}

/// A CMYK color's inks.
fn inks(c: Color) -> [f32; 4] {
    match c {
        Color::Cmyk { c, m, y, k } => [c, m, y, k],
        c => panic!("a CMYK color expected: {c:?}"),
    }
}

/// Cyan and black inks only, adding up to one.
fn cyan_and_black(c: Color) -> bool {
    let [c, m, y, k] = inks(c);
    m.abs() < 1e-5 && y.abs() < 1e-5 && (c + k - 1.0).abs() < 1e-5
}

#[test]
fn cmyk_stops_recolor_the_points_with_inks() {
    let cyan_to_black = json!([{"offset": 0, "color": {"c": 1, "m": 0, "y": 0, "k": 0}}, {"offset": 1, "color": {"c": 0, "m": 0, "y": 0, "k": 1}}]);
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.editGradient", json!({"stops": cyan_to_black}));
    let f = points(&s, id);
    let n = f.points.len();
    for (i, p) in f.points.iter().enumerate() {
        let k = i as f32 / (n - 1) as f32;
        let [c, m, y, kk] = inks(p.color);
        assert!((c - (1.0 - k)).abs() < 1e-5 && m.abs() < 1e-5 && y.abs() < 1e-5 && (kk - k).abs() < 1e-5, "point {i}: {:?}", p.color);
    }
    // A CMYK gradient switched to freeform places points with inks.
    let mut s = session();
    let id = shape(&mut s, "shape.rectangle", 100.0, 100.0, 100.0, 100.0);
    run(&mut s, "paint.setFill", json!({"gradient": {"kind": "linear", "stops": cyan_to_black}}));
    run(&mut s, "paint.editGradient", json!({"kind": "freeform"}));
    let placed = points(&s, id).points;
    assert!(!placed.is_empty());
    assert!(placed.iter().all(|p| cyan_and_black(p.color)), "{placed:?}");
}

#[test]
fn points_added_between_cmyk_points_take_inks() {
    let (mut s, id) = freeform_rect();
    let n = points(&s, id).points.len();
    for i in 0..n {
        let c = if i % 2 == 0 { json!({"c": 1, "m": 0, "y": 0, "k": 0}) } else { json!({"c": 0, "m": 0, "y": 0, "k": 1}) };
        run(&mut s, "paint.freeform.setPoint", json!({"index": i, "color": c}));
    }
    run(&mut s, "paint.freeform.addLine", json!({"points": [0, 1]}));
    let i = run(&mut s, "paint.freeform.splitLine", json!({"line": 0, "segment": 0}))["index"].as_u64().unwrap() as usize;
    let split = points(&s, id).points[i].color;
    assert!(cyan_and_black(split), "the split point: {split:?}");
    let i = run(&mut s, "paint.freeform.addPoint", json!({"at": [150, 150]}))["index"].as_u64().unwrap() as usize;
    let added = points(&s, id).points[i].color;
    assert!(cyan_and_black(added), "the added point: {added:?}");
}

#[test]
fn transforms_and_warps_move_the_points() {
    let (mut s, id) = freeform_rect();
    let before = points(&s, id);
    run(&mut s, "object.move", json!({"dx": 10, "dy": 5}));
    let moved = points(&s, id);
    assert!(before.points.iter().zip(&moved.points).all(|(a, b)| close(b.at, a.at + craft_geom::Vec2::new(10.0, 5.0))));
    run(&mut s, "object.rotate", json!({"angle": 90, "origin": [160, 155]}));
    let turned = points(&s, id);
    // The y-down document turns (x, y) about the origin to (x', y') = (160 + (y − 155), 155 − (x − 160)).
    for (a, b) in moved.points.iter().zip(&turned.points) {
        let want = Point::new(160.0 + (a.at.y - 155.0), 155.0 - (a.at.x - 160.0));
        assert!(close(b.at, want), "{:?} → {:?}, want {want:?}", a.at, b.at);
    }
    // A perspective distort maps each point exactly: a point on a corner stays on it.
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.freeform.addPoint", json!({"at": [200, 200]}));
    run(&mut s, "object.distort", json!({"corners": [[100, 100], [200, 100], [260, 240], [100, 200]]}));
    let f = points(&s, id);
    assert!(close(f.points.last().unwrap().at, Point::new(260.0, 240.0)), "{:?}", f.points.last());
}

#[test]
fn freeform_paints_survive_saving_and_old_files_load() {
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    run(&mut s, "paint.freeform.addLine", json!({"points": [0, 1, 2]}));
    vectorcraft_testkit::invariants::check_native_roundtrip_exact(&s.doc().unwrap().doc).unwrap();
    // A gradient saved before freeform points existed has none.
    let old: GradientPaint = serde_json::from_value(json!({"gradient": {"kind": "Freeform", "stops": []}, "angle": 0.0})).unwrap();
    assert!(old.freeform.is_none());
    // The command params are lossless: setting the paint read back reproduces it.
    let g = fill_gradient(&s, id);
    let other = shape(&mut s, "shape.rectangle", 300.0, 300.0, 50.0, 50.0);
    run(&mut s, "paint.setFill", json!({"gradient": vectorcraft_tools::params::gradient_params(&g), "ids": [other.0]}));
    assert_eq!(fill_gradient(&s, other), g);
}

#[test]
fn reapplied_gradients_place_their_points_afresh() {
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.freeform.setPoint", json!({"index": 0, "color": "#ff0000"}));
    // The last gradient (`.`) on other art: points inside it, coloured like the first object's.
    let other = shape(&mut s, "shape.rectangle", 400.0, 300.0, 100.0, 100.0);
    run(&mut s, "paint.lastGradient", json!({}));
    let (a, (b, _)) = (points(&s, id), node(&s, other).proxy_freeform(false, None).unwrap());
    assert!(!a.points.is_empty() && b.points.len() == a.points.len(), "{:?}", b.points);
    assert!(b.points.iter().all(|p| p.at.x >= 400.0 && p.at.y >= 300.0), "{:?}", b.points);
    assert_eq!(a.points.iter().map(|p| p.color.to_hex()).collect::<Vec<_>>(), b.points.iter().map(|p| p.color.to_hex()).collect::<Vec<_>>());
}

// ---------- M3.82: points and lines ----------

#[test]
fn add_set_and_delete_points() {
    let (mut s, id) = freeform_rect();
    let n = points(&s, id).points.len();
    let field = points(&s, id);
    let r = run(&mut s, "paint.freeform.addPoint", json!({"at": [150, 150]}));
    assert_eq!(r["index"], json!(n));
    assert_eq!(s.selected_freeform_point(), Some(n), "the new point is selected");
    let p = points(&s, id).points[n];
    // Without a colour it takes the gradient's colour there.
    let (want, _) = field.sample(Point::new(150.0, 150.0), 50.0);
    assert!(close(p.at, Point::new(150.0, 150.0)) && p.color.to_hex() == want.to_hex(), "{p:?} vs {want:?}");
    // The selected point takes edits without an index; opacity and spread take 0..1 or percentages.
    run(&mut s, "paint.freeform.setPoint", json!({"color": "#00ff00", "opacity": 50, "spread": 0.4, "at": [160, 170]}));
    let p = points(&s, id).points[n];
    assert_eq!((p.color.to_hex().as_str(), p.opacity, p.spread, p.at), ("#00ff00", 0.5, 0.4, Point::new(160.0, 170.0)));
    assert_eq!(fill_gradient(&s, id).gradient.stops[n].color.to_hex(), "#00ff00", "the stops follow");
    // One undo step per command.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(points(&s, id).points[n].color.to_hex(), want.to_hex());
    run(&mut s, "edit.redo", json!({}));
    run(&mut s, "paint.freeform.deletePoint", json!({}));
    assert_eq!(points(&s, id).points.len(), n);
    assert_eq!(s.selected_freeform_point(), None);
    for i in (1..n).rev() {
        run(&mut s, "paint.freeform.deletePoint", json!({"index": i}));
    }
    let e = s.execute("paint.freeform.deletePoint", &json!({"index": 0})).unwrap_err().to_string();
    assert!(e.contains("at least one"), "{e}");
    let e = s.execute("paint.freeform.setPoint", &json!({"index": 5, "color": "#000000"})).unwrap_err().to_string();
    assert!(e.contains("no point 5"), "{e}");
}

/// Undo of a point deleted before the selected point selects the same point again where Undo puts it back, and Redo
/// selects it where the deletion moved it.
#[test]
fn undo_and_redo_of_a_deleted_point_keep_the_selected_point() {
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.freeform.addPoint", json!({"at": [150, 150]}));
    let selected_at = |s: &Session| s.selected_freeform_point().map(|i| points(s, id).points[i].at);
    assert_eq!(selected_at(&s), Some(Point::new(150.0, 150.0)), "the new point is selected");
    run(&mut s, "paint.freeform.deletePoint", json!({"index": 0}));
    assert_eq!(selected_at(&s), Some(Point::new(150.0, 150.0)), "the point stays selected after an earlier one goes");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(selected_at(&s), Some(Point::new(150.0, 150.0)), "undo keeps the point selected");
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(selected_at(&s), Some(Point::new(150.0, 150.0)), "redo keeps the point selected");
}

/// Canceling an undo group that deleted a point before the selected point selects that point again where the cancel
/// puts it back.
#[test]
fn a_canceled_undo_group_keeps_the_selected_point() {
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.freeform.addPoint", json!({"at": [150, 150]}));
    let selected_at = |s: &Session| s.selected_freeform_point().map(|i| points(s, id).points[i].at);
    s.begin_undo_group();
    run(&mut s, "paint.freeform.deletePoint", json!({"index": 0}));
    assert_eq!(selected_at(&s), Some(Point::new(150.0, 150.0)), "the point stays selected after an earlier one goes");
    s.end_undo_group(true);
    assert_eq!(selected_at(&s), Some(Point::new(150.0, 150.0)), "the cancel keeps the point selected");
}

/// Undo of a Selection-tool move rebased after deleting an earlier freeform point keeps the selected point
/// at its new index; undoing the deletion puts its original index back.
#[test]
fn undo_of_a_rebased_move_keeps_the_selected_freeform_point() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    for real_time in [true, false] {
        let (mut s, id) = freeform_rect();
        s.prefs.real_time_drawing = real_time;
        let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
        s.select_tool("selection", v).unwrap();
        let index = run(&mut s, "paint.freeform.addPoint", json!({"at": [150, 150]}))["index"].as_u64().unwrap() as usize;
        let before = points(&s, id);
        s.pointer(&PointerEvent::new(PointerKind::Down, 120.0, 120.0), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 170.0, 150.0), v).unwrap();
        run(&mut s, "paint.freeform.deletePoint", json!({"index": 0}));
        s.pointer(&PointerEvent::new(PointerKind::Up, 170.0, 150.0), v).unwrap();
        let moved = points(&s, id);
        assert_eq!(s.selected_freeform_point(), Some(index - 1));
        assert!(close(moved.points[index - 1].at, Point::new(200.0, 180.0)), "the drag moves the selected point with its object");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(points(&s, id).points.len(), before.points.len() - 1, "the deletion stays after undoing the move");
        assert_eq!(s.selected_freeform_point(), Some(index - 1), "the move's baseline keeps the deletion's selected index");
        assert!(close(points(&s, id).points[index - 1].at, before.points[index].at));
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(points(&s, id), before);
        assert_eq!(s.selected_freeform_point(), Some(index));
        run(&mut s, "edit.redo", json!({}));
        run(&mut s, "edit.redo", json!({}));
        assert_eq!(points(&s, id), moved);
        assert_eq!(s.selected_freeform_point(), Some(index - 1));
    }
}

/// A drag that another tool interrupts keeps the point that a command run during it selected.
#[test]
fn a_tool_switch_during_a_rebased_move_keeps_the_selected_freeform_point() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, id) = freeform_rect();
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("selection", v).unwrap();
    let index = run(&mut s, "paint.freeform.addPoint", json!({"at": [150, 150]}))["index"].as_u64().unwrap() as usize;
    let at = points(&s, id).points[index].at;
    s.pointer(&PointerEvent::new(PointerKind::Down, 120.0, 120.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 170.0, 150.0), v).unwrap();
    run(&mut s, "paint.freeform.deletePoint", json!({"index": 0}));
    s.select_tool("directSelection", v).unwrap();
    assert!(!s.in_interaction());
    assert_eq!(s.selected_freeform_point(), Some(index - 1));
    assert!(close(points(&s, id).points[index - 1].at, at), "the move goes back");
}

#[test]
fn a_tool_switch_during_a_drag_out_restores_the_selected_freeform_point() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, id) = freeform_rect();
    s.prefs.real_time_drawing = true;
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let before = points(&s, id);
    let at = s.proxy_freeform(false).unwrap().0.points[0].at;
    run(&mut s, "paint.freeform.selectPoint", json!({"index": 0}));
    s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 400.0, 400.0), v).unwrap();
    assert_eq!(s.selected_freeform_point(), None);
    s.select_tool("directSelection", v).unwrap();
    assert!(!s.in_interaction());
    assert_eq!(points(&s, id), before);
    assert_eq!(s.selected_freeform_point(), Some(0));
}

/// A canceled move keeps explicit point selection changes, including clearing and deleting the
/// selected point. A rejected command leaves the press's original point selected.
fn canceled_move_point_selection(cases: &[&str]) {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    for real_time in [true, false] {
        for switch in [true, false] {
            for &case in cases {
                let (mut s, id) = freeform_rect();
                s.prefs.real_time_drawing = real_time;
                let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
                s.select_tool("selection", v).unwrap();
                let index = run(&mut s, "paint.freeform.addPoint", json!({"at": [150, 150]}))["index"].as_u64().unwrap() as usize;
                let before = points(&s, id);
                s.pointer(&PointerEvent::new(PointerKind::Down, 120.0, 120.0), v).unwrap();
                s.pointer(&PointerEvent::new(PointerKind::Drag, 170.0, 150.0), v).unwrap();
                assert!(s.in_interaction());
                let expected = match case {
                    "clear" => {
                        run(&mut s, "paint.freeform.selectPoint", json!({"index": null}));
                        None
                    }
                    "delete" => {
                        run(&mut s, "paint.freeform.deletePoint", json!({}));
                        None
                    }
                    "select" => {
                        run(&mut s, "paint.freeform.selectPoint", json!({"index": 0}));
                        Some(0)
                    }
                    _ => {
                        let cmd = if case == "reject selection" { "paint.freeform.selectPoint" } else { "paint.freeform.deletePoint" };
                        let e = s.execute(cmd, &json!({"index": index + 1})).unwrap_err().to_string();
                        assert!(e.contains("no point"), "{e}");
                        Some(index)
                    }
                };
                if switch {
                    s.select_tool("directSelection", v).unwrap();
                } else {
                    s.drop_tool_press(v).unwrap();
                }
                assert!(!s.in_interaction(), "{case}");
                assert_eq!(s.selected_freeform_point(), expected, "{case}, real time {real_time}, switch {switch}");
                let mut wanted = before.clone();
                if case == "delete" {
                    wanted.remove_point(index);
                }
                assert_eq!(points(&s, id), wanted, "{case}: only the command's edit stays");
                if expected.is_none() {
                    let e = s.execute("paint.freeform.setPoint", &json!({"spread": 0.4})).unwrap_err().to_string();
                    assert!(e.contains("select"), "{e}");
                } else {
                    run(&mut s, "paint.freeform.setPoint", json!({"spread": 0.4}));
                }
            }
        }
    }
}

#[test]
fn a_canceled_move_keeps_explicit_freeform_deselection() {
    canceled_move_point_selection(&["clear"]);
}

#[test]
fn a_canceled_move_keeps_selected_freeform_point_deletion() {
    canceled_move_point_selection(&["delete"]);
}

#[test]
fn a_canceled_move_keeps_valid_freeform_selection_and_rejects_invalid_changes() {
    canceled_move_point_selection(&["select", "reject selection", "reject deletion"]);
}

/// Reapplying a preview outside tool actions must not turn its deselection into a command edit.
#[test]
fn a_canceled_move_restores_preview_only_freeform_deselection() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    for valid in [true, false] {
        let (mut s, id) = freeform_rect();
        let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
        s.select_tool("selection", v).unwrap();
        let index = run(&mut s, "paint.freeform.addPoint", json!({"at": [150, 150]}))["index"].as_u64().unwrap() as usize;
        let before = points(&s, id);
        s.pointer(&PointerEvent::new(PointerKind::Down, 120.0, 120.0), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 170.0, 150.0), v).unwrap();
        let result = s.preview("paint.freeform.deletePoint", &json!({"index": if valid { index } else { index + 1 }}));
        if valid {
            assert_eq!(result.unwrap()["index"], json!(index));
            assert_eq!(s.selected_freeform_point(), None);
        } else {
            assert!(result.unwrap_err().to_string().contains("no point"));
        }
        s.select_tool("directSelection", v).unwrap();
        assert_eq!(points(&s, id), before, "preview accepted: {valid}");
        assert_eq!(s.selected_freeform_point(), Some(index), "preview accepted: {valid}");
    }
}

/// Canceling a group restores point indices just as Undo does, while keeping a held press.
#[test]
fn a_group_during_a_move_keeps_the_restored_freeform_selection() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    for cancel in [true, false] {
        for deleted in [0, 1] {
            let (mut s, id) = freeform_rect();
            let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
            s.select_tool("selection", v).unwrap();
            run(&mut s, "paint.freeform.selectPoint", json!({"index": 1}));
            let before = points(&s, id);
            s.pointer(&PointerEvent::new(PointerKind::Down, 120.0, 120.0), v).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Drag, 170.0, 150.0), v).unwrap();
            run(&mut s, "edit.undoGroup.begin", json!({}));
            run(&mut s, "paint.freeform.deletePoint", json!({"index": deleted}));
            run(&mut s, "edit.undoGroup.end", json!({"cancel": cancel}));
            let expected = if cancel {
                Some(1)
            } else if deleted == 0 {
                Some(0)
            } else {
                None
            };
            assert_eq!(s.selected_freeform_point(), expected);
            s.drop_tool_press(v).unwrap();
            assert_eq!(s.selected_freeform_point(), expected, "cancel: {cancel}, deleted: {deleted}");
            let mut wanted = before;
            if !cancel {
                wanted.remove_point(deleted);
            }
            assert_eq!(points(&s, id), wanted);
        }
    }
}

/// A failed batch restores the press selection; a successful batch keeps its change.
#[test]
fn a_batch_during_a_move_restores_or_keeps_freeform_selection() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    for fail in [true, false] {
        for selected in [None, Some(0)] {
            let (mut s, id) = freeform_rect();
            let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
            s.select_tool("selection", v).unwrap();
            run(&mut s, "paint.freeform.selectPoint", json!({"index": 1}));
            s.pointer(&PointerEvent::new(PointerKind::Down, 120.0, 120.0), v).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Drag, 170.0, 150.0), v).unwrap();
            let mut commands = vec![json!({"command": "paint.freeform.selectPoint", "params": {"index": selected}})];
            if fail {
                commands.push(json!({"command": "paint.freeform.deletePoint", "params": {"index": 999999}}));
            }
            let result = s.execute("command.batch", &json!({"commands": commands}));
            if fail {
                assert!(result.unwrap_err().to_string().contains("no point"));
            } else {
                result.unwrap();
            }
            s.drop_tool_press(v).unwrap();
            let expected = if fail { Some(1) } else { selected };
            assert_eq!(s.selected_freeform_point(), expected, "failed: {fail}, selection: {selected:?}");
            if let Some(i) = expected {
                let before = points(&s, id).points[i].color;
                run(&mut s, "paint.freeform.setPoint", json!({"color": "#010203"}));
                assert_ne!(points(&s, id).points[i].color, before);
            } else {
                assert!(s.execute("paint.freeform.setPoint", &json!({"spread": 0.4})).is_err());
            }
        }
    }
}

/// Deleting a point during a drag-out adjusts the saved selection independently of the preview.
#[test]
fn a_deletion_during_a_drag_out_keeps_the_saved_freeform_selection() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    for (selected, deleted, expected) in [(0, 1, Some(0)), (1, 0, Some(0)), (0, 0, None), (0, 999999, Some(0))] {
        let (mut s, id) = freeform_rect();
        s.prefs.real_time_drawing = true;
        let v = ViewInfo::default();
        s.select_tool("gradient", v).unwrap();
        let before = points(&s, id);
        let at = before.points[selected].at;
        run(&mut s, "paint.freeform.selectPoint", json!({"index": selected}));
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 400.0, 400.0), v).unwrap();
        assert_eq!(s.selected_freeform_point(), None);
        let result = s.execute("paint.freeform.deletePoint", &json!({"index": deleted}));
        let mut wanted = before.clone();
        if deleted == 999999 {
            assert!(result.unwrap_err().to_string().contains("no point"));
        } else {
            result.unwrap();
            wanted.remove_point(deleted);
        }
        s.select_tool("directSelection", v).unwrap();
        assert_eq!(points(&s, id), wanted, "selected: {selected}, deleted: {deleted}");
        assert_eq!(s.selected_freeform_point(), expected, "selected: {selected}, deleted: {deleted}");
    }
}

/// Deletion through the other paint proxy leaves the saved fill point alone.
#[test]
fn a_deletion_on_another_proxy_keeps_the_saved_freeform_selection() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    for fail in [false, true] {
        let (mut s, id) = freeform_rect();
        run(&mut s, "paint.editGradient", json!({"kind": "freeform", "stroke": true}));
        run(&mut s, "paint.freeform.selectPoint", json!({"index": 1}));
        let before = points(&s, id);
        let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
        s.select_tool("selection", v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, 120.0, 120.0), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 170.0, 150.0), v).unwrap();
        run(&mut s, "paint.toggleActive", json!({}));
        let result = s.execute("paint.freeform.deletePoint", &json!({"index": if fail { 999999 } else { 0 }}));
        if fail {
            assert!(result.unwrap_err().to_string().contains("no point"));
        } else {
            result.unwrap();
        }
        s.drop_tool_press(v).unwrap();
        run(&mut s, "paint.toggleActive", json!({}));
        assert_eq!(s.selected_freeform_point(), Some(1));
        assert_eq!(points(&s, id), before);
    }
}

/// Explicit paint and object targets update only marks belonging to the edited gradient.
#[test]
fn a_deletion_with_explicit_targets_updates_only_the_saved_points_paint() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    for mode in ["stroke", "saved fill", "object", "group", "other item", "saved item"] {
        for fail in [false, true] {
            let (mut s, id) = freeform_rect();
            run(&mut s, "paint.editGradient", json!({"kind": "freeform", "stroke": true}));
            let other = if matches!(mode, "object" | "group") {
                let other = shape(&mut s, "shape.rectangle", 300.0, 100.0, 100.0, 100.0);
                run(&mut s, "paint.editGradient", json!({"kind": "freeform"}));
                let ids = if mode == "group" { vec![id.0, other.0] } else { vec![id.0] };
                run(&mut s, "select.set", json!({"ids": ids}));
                other
            } else {
                id
            };
            if mode == "group" {
                run(&mut s, "object.group", json!({}));
            }
            let rows = if matches!(mode, "other item" | "saved item") {
                run(&mut s, "appearance.addFill", json!({}));
                let fills: Vec<_> = node(&s, id).appearance.items.iter().enumerate().filter(|(_, item)| item.is_fill()).map(|(i, _)| i).collect();
                assert!(fills.len() > 1);
                let (lower, upper) = (fills[0], *fills.last().unwrap());
                run(&mut s, "appearance.setActiveItem", json!({"index": lower}));
                Some((lower, upper))
            } else {
                None
            };
            let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
            s.select_tool("selection", v).unwrap();
            run(&mut s, "paint.freeform.selectPoint", json!({"index": 1}));
            let before = s.proxy_freeform(false).unwrap().0;
            s.pointer(&PointerEvent::new(PointerKind::Down, 120.0, 120.0), v).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Drag, 170.0, 150.0), v).unwrap();
            assert_eq!(s.selected_freeform_point(), Some(1), "{mode}: the press keeps its point");
            let mut params = json!({"index": if fail { 999999 } else { 0 }});
            let (target, stroke, item) = match mode {
                "stroke" => {
                    params["stroke"] = json!(true);
                    (id, true, None)
                }
                "saved fill" => {
                    run(&mut s, "paint.toggleActive", json!({}));
                    params["stroke"] = json!(false);
                    (id, false, None)
                }
                "object" => {
                    params["ids"] = json!([other.0]);
                    (other, false, None)
                }
                "group" => (id, false, None),
                "other item" | "saved item" => {
                    let (lower, upper) = rows.unwrap();
                    let index = if mode == "saved item" {
                        run(&mut s, "appearance.setActiveItem", json!({"index": upper}));
                        lower
                    } else {
                        upper
                    };
                    params["item"] = json!(index);
                    (id, false, Some(index))
                }
                _ => panic!("unknown target case"),
            };
            let target_before = node(&s, target).proxy_freeform(stroke, item).unwrap().0.points.len();
            let result = s.execute("paint.freeform.deletePoint", &params);
            if fail {
                assert!(result.unwrap_err().to_string().contains("no point"), "{mode}");
            } else {
                result.unwrap();
            }
            s.drop_tool_press(v).unwrap();
            if mode == "saved fill" {
                run(&mut s, "paint.toggleActive", json!({}));
            } else if mode == "saved item" {
                run(&mut s, "appearance.setActiveItem", json!({"index": rows.unwrap().0}));
            }
            let changed = !fail && matches!(mode, "saved fill" | "group" | "saved item");
            let mut wanted = before.clone();
            if changed {
                wanted.remove_point(0);
            }
            assert_eq!(s.proxy_freeform(false).unwrap().0, wanted, "{mode}, failed: {fail}");
            assert_eq!(s.selected_freeform_point(), Some(if changed { 0 } else { 1 }), "{mode}, failed: {fail}");
            let target_after = node(&s, target).proxy_freeform(stroke, item).unwrap().0.points.len();
            assert_eq!(target_after + usize::from(!fail), target_before, "{mode}: only an accepted deletion persists");
        }
    }
}

#[test]
fn an_implicit_edit_follows_each_new_point_on_mixed_freeform_gradients() {
    let (mut s, square) = freeform_rect();
    let wide = shape(&mut s, "shape.rectangle", 300.0, 100.0, 150.0, 50.0);
    run(&mut s, "paint.editGradient", json!({"kind": "freeform"}));
    assert_ne!(points(&s, square).points.len(), points(&s, wide).points.len());
    run(&mut s, "select.set", json!({"ids": [square.0, wide.0]}));
    let ramps = |s: &Session| [square, wide].map(|id| points(s, id));
    let original = ramps(&s);
    run(&mut s, "paint.freeform.addPoint", json!({"at": [170, 150], "color": "#800080"}));
    let mut added = ramps(&s);
    run(&mut s, "paint.freeform.setPoint", json!({"color": "#00ff00"}));
    for ramp in &mut added {
        ramp.points.last_mut().unwrap().color = Color::rgb8(0, 255, 0);
    }
    assert_eq!(ramps(&s), added, "each ramp keeps every earlier point and recolors the new one");

    let mut explicit = added.clone();
    run(&mut s, "paint.freeform.setPoint", json!({"index": 0, "opacity": 0.5}));
    for ramp in &mut explicit {
        ramp.points.first_mut().unwrap().opacity = 0.5;
    }
    assert_eq!(ramps(&s), explicit, "an explicit index still names the same numbered point in both ramps");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(ramps(&s), added);
    run(&mut s, "paint.freeform.deletePoint", json!({}));
    assert_eq!(ramps(&s), original, "deleting the selection removes the new point from each ramp");
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "paint.freeform.setPoint", json!({"spread": 0.5}));
    for ramp in &mut added {
        ramp.points.last_mut().unwrap().spread = 0.5;
    }
    assert_eq!(ramps(&s), added, "Undo restores the new point marks for both ramps");
}

/// The Gradient tool drags and deletes a point added to the gradient of each run of a type object, also where the point
/// has another index in each.
#[test]
fn the_gradient_tool_edits_a_point_added_to_each_run_of_type() {
    use vectorcraft_doc::NodeKind;
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};
    let mut s = session();
    let id = NodeId(run(&mut s, "text.create", json!({"x": 100, "y": 200, "text": "Free", "size": 40}))["id"].as_u64().unwrap());
    run(&mut s, "paint.editGradient", json!({"kind": "freeform"}));
    run(&mut s, "paint.freeform.addPoint", json!({"at": [110, 190], "color": "#ff0000"}));
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("the object is type") };
    let mut other = t.runs[0].clone();
    other.text = "form".into();
    let Paint::Gradient(g) = &mut other.style.fill else { panic!("the type has a gradient") };
    assert!(g.freeform.as_mut().unwrap().remove_point(0), "the second run has a point less");
    t.runs.push(other);
    let xf = t.xf;
    let ramps = |s: &Session| {
        let NodeKind::Text(t) = &node(s, id).kind else { panic!("the object is type") };
        [0, 1].map(|i| {
            let Paint::Gradient(g) = &t.runs[i].style.fill else { panic!("run {i} has a gradient") };
            g.freeform.clone().expect("placed freeform points")
        })
    };
    let original = ramps(&s);
    assert_ne!(original[0].points.len(), original[1].points.len());
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("gradient", v).unwrap();
    run(&mut s, "paint.freeform.addPoint", json!({"at": [150, 130], "color": "#800080"}));
    let added = ramps(&s);
    for (now, was) in added.iter().zip(&original) {
        assert_eq!(now.points.len(), was.points.len() + 1, "each run gets the point");
    }
    let moved_to = |x: f64, y: f64| {
        let mut moved = added.clone();
        for ramp in &mut moved {
            ramp.points.last_mut().unwrap().at = xf.inverse() * Point::new(x, y);
        }
        moved
    };
    let selects_added = |s: &Session| s.selected_freeform_point().and_then(|i| s.added_freeform_point_tag(i)).is_some();
    let send = |s: &mut Session, kind: PointerKind, x: f64, y: f64| s.pointer(&PointerEvent::new(kind, x, y), v).unwrap();

    send(&mut s, PointerKind::Down, 150.0, 130.0);
    send(&mut s, PointerKind::Drag, 140.0, 125.0);
    assert_eq!(ramps(&s), moved_to(140.0, 125.0), "the drag moves the added point of each run");
    send(&mut s, PointerKind::Drag, 160.0, 120.0);
    assert_eq!(ramps(&s), moved_to(160.0, 120.0), "the drag goes on from the added point of each run");
    send(&mut s, PointerKind::Up, 160.0, 120.0);
    assert!(selects_added(&s), "the point stays selected in each run");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(ramps(&s), added);

    send(&mut s, PointerKind::Down, 150.0, 130.0);
    send(&mut s, PointerKind::Drag, 140.0, 125.0);
    s.drop_tool_press(v).unwrap();
    assert_eq!(ramps(&s), added);
    assert!(selects_added(&s), "a canceled drag keeps the point selected in each run");

    s.tool_key(ToolKey::Delete, Mods::default(), v).unwrap();
    assert_eq!(ramps(&s), original, "Delete removes the added point of each run");
}

/// The Eyedropper samples into a point added to each gradient of a group, also where the point has another index in
/// each. A previewed removal that is replaced or canceled keeps the point selected in each.
#[test]
fn the_eyedropper_samples_into_a_point_added_to_each_gradient_of_a_group() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, square) = freeform_rect();
    let source = shape(&mut s, "shape.rectangle", 500.0, 100.0, 50.0, 50.0);
    run(&mut s, "paint.setFill", json!({"color": "#00ff00"}));
    let wide = shape(&mut s, "shape.rectangle", 100.0, 100.0, 150.0, 50.0);
    run(&mut s, "paint.editGradient", json!({"kind": "freeform"}));
    run(&mut s, "select.set", json!({"ids": [square.0, wide.0]}));
    run(&mut s, "object.group", json!({}));
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("gradient", v).unwrap();
    let ramps = |s: &Session| [square, wide].map(|id| points(s, id));
    let original = ramps(&s);
    assert_ne!(original[0].points.len(), original[1].points.len());
    run(&mut s, "paint.freeform.addPoint", json!({"at": [150, 130], "color": "#800080"}));
    let added = ramps(&s);
    let moved_to = |x: f64, y: f64| {
        let mut moved = added.clone();
        for ramp in &mut moved {
            ramp.points.last_mut().unwrap().at = Point::new(x, y);
        }
        moved
    };
    let selects_added = |s: &Session| s.selected_freeform_point().and_then(|i| s.added_freeform_point_tag(i)).is_some();
    let send = |s: &mut Session, kind: PointerKind, x: f64, y: f64| s.pointer(&PointerEvent::new(kind, x, y), v).unwrap();

    s.begin_interaction("Gradient").unwrap();
    s.preview("paint.freeform.deletePoint", &json!({})).unwrap();
    assert_eq!(ramps(&s), original, "the preview removes the added point of each gradient");
    s.preview("paint.freeform.setPoint", &json!({"at": [160, 120]})).unwrap();
    assert_eq!(ramps(&s), moved_to(160.0, 120.0), "the preview that replaces the removal moves the point of each gradient");
    s.commit_interaction().unwrap();
    assert!(selects_added(&s), "the point stays selected in each gradient");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(ramps(&s), added);

    s.begin_interaction("Gradient").unwrap();
    s.preview("paint.freeform.deletePoint", &json!({})).unwrap();
    s.cancel_interaction().unwrap();
    assert_eq!(ramps(&s), added);
    assert!(selects_added(&s), "a canceled removal keeps the point selected in each gradient");

    s.select_tool("eyedropper", v).unwrap();
    s.set_tool_option("freeformPoint", &json!("gradient"));
    send(&mut s, PointerKind::Down, 525.0, 125.0);
    send(&mut s, PointerKind::Up, 525.0, 125.0);
    let mut sampled = added.clone();
    let Paint::Solid { color, .. } = node(&s, source).appearance.fill_paint() else { panic!("the source has a solid fill") };
    for ramp in &mut sampled {
        ramp.points.last_mut().unwrap().color = color;
    }
    assert_eq!(ramps(&s), sampled, "the sampled color goes to the added point of each gradient");
}

/// A color that the Eyedropper samples for the selected freeform point leaves a solid color that is selected with the
/// gradient as it is.
#[test]
fn the_eyedropper_samples_into_a_point_selected_beside_a_solid_color() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, square) = freeform_rect();
    let [source, solid] = [(500.0, "#00ff00"), (600.0, "#204060")].map(|(x, color)| {
        let id = shape(&mut s, "shape.rectangle", x, 100.0, 50.0, 50.0);
        run(&mut s, "paint.setFill", json!({"color": color}));
        id
    });
    run(&mut s, "select.set", json!({"ids": [square.0, solid.0]}));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": 1}));
    let [sampled, kept] = [source, solid].map(|id| node(&s, id).appearance.fill_paint());
    let mut want = points(&s, square);
    want.points[1].color = sampled.color().unwrap();
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("eyedropper", v).unwrap();
    s.set_tool_option("freeformPoint", &json!("gradient"));
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 525.0, 125.0), v).unwrap();
    }
    assert_eq!(points(&s, square), want);
    assert_eq!(node(&s, solid).appearance.fill_paint(), kept);
}

/// A point picked to take a sampled color takes it also when type was laid out again in other fonts meanwhile.
#[test]
fn a_point_picked_for_the_eyedropper_stays_picked_while_type_is_laid_out_again() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, square) = freeform_rect();
    run(&mut s, "text.create", json!({"x": 300, "y": 400, "text": "Type"}));
    let source = shape(&mut s, "shape.rectangle", 500.0, 100.0, 50.0, 50.0);
    run(&mut s, "paint.setFill", json!({"color": "#00ff00"}));
    run(&mut s, "select.set", json!({"ids": [square.0]}));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": 1}));
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("eyedropper", v).unwrap();
    s.set_tool_option("freeformPoint", &json!("gradient"));
    let mut sampled = points(&s, square);
    let st = s.doc().unwrap();
    let revision = st.revision;
    st.doc.type_measured.set(u64::MAX);
    s.poll_fonts();
    assert!(s.doc().unwrap().revision > revision, "the document has type to lay out again");

    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 525.0, 125.0), v).unwrap();
    }
    let Paint::Solid { color, .. } = node(&s, source).appearance.fill_paint() else { panic!("the source has a solid fill") };
    sampled.points[1].color = color;
    assert_eq!(points(&s, square).points, sampled.points);
}

/// Undoing a previewed removal selects its point again, unless a command has set the selection since.
#[test]
fn a_canceled_removal_keeps_a_later_deselection() {
    for deselect in [false, true] {
        let (mut s, _) = freeform_rect();
        run(&mut s, "paint.freeform.selectPoint", json!({"index": 1}));
        s.begin_interaction("Gradient").unwrap();
        s.preview("paint.freeform.deletePoint", &json!({"index": 1})).unwrap();
        assert_eq!(s.selected_freeform_point(), None);
        if deselect {
            run(&mut s, "paint.freeform.selectPoint", json!({"index": null}));
        }
        s.cancel_interaction().unwrap();
        assert_eq!(s.selected_freeform_point(), (!deselect).then_some(1), "deselected: {deselect}");
    }
}

/// Canceling a Gradient tool drag that removed the selected point selects that point again, at the index a command run
/// during the drag gave it. A deselection made during the drag stays.
#[test]
fn a_canceled_removal_drag_follows_the_commands_run_during_it() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    for (command, expected) in [
        (None, Some(1)),
        (Some(("paint.freeform.selectPoint", json!({"index": null}))), None),
        (Some(("paint.freeform.deletePoint", json!({"index": 0}))), Some(0)),
    ] {
        let (mut s, id) = freeform_rect();
        s.select_tool("gradient", v).unwrap();
        run(&mut s, "paint.freeform.selectPoint", json!({"index": 1}));
        let at = points(&s, id).points[1].at;
        let count = points(&s, id).points.len();
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 400.0), v).unwrap();
        assert_eq!((points(&s, id).points.len(), s.selected_freeform_point()), (count - 1, None), "the drag removes the point");
        if let Some((name, params)) = &command {
            run(&mut s, name, params.clone());
        }
        s.cancel_interaction().unwrap();
        assert_eq!(s.selected_freeform_point(), expected, "after {command:?}");
    }
}

/// The color of a point added to several gradients is compared at that point's place in each of them.
#[test]
fn an_added_points_color_is_compared_at_its_place_in_each_gradient() {
    let (mut s, square) = freeform_rect();
    let wide = shape(&mut s, "shape.rectangle", 300.0, 100.0, 150.0, 50.0);
    run(&mut s, "paint.editGradient", json!({"kind": "freeform"}));
    run(&mut s, "select.set", json!({"ids": [square.0, wide.0]}));
    run(&mut s, "paint.freeform.addPoint", json!({"at": [170, 150], "color": "#800080"}));
    assert_ne!(points(&s, square).points.len(), points(&s, wide).points.len(), "the point has another index in each");

    let index = s.selected_freeform_point().unwrap();
    let tag = s.added_freeform_point_tag(index);
    assert!(tag.is_some());
    let paints = s.gradient_edit_paints(false).unwrap();
    assert!(paints.all_freeform_point_colors_match(index, tag, Color::rgb8(128, 0, 128)));
    assert!(!paints.all_freeform_point_colors_match(index, tag, Color::rgb8(0, 255, 0)));
}

#[test]
fn lines_join_split_and_follow_the_selection() {
    let (mut s, id) = freeform_rect();
    assert_eq!(run(&mut s, "paint.freeform.addLine", json!({"points": [0, 1]}))["line"], json!(0));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": 1}));
    // Adding a point with `line` extends the line ending at the selected point.
    let i = run(&mut s, "paint.freeform.addPoint", json!({"at": [190, 190], "line": true}))["index"].as_u64().unwrap() as usize;
    assert_eq!(points(&s, id).lines, vec![vec![0, 1, i]]);
    let j = run(&mut s, "paint.freeform.splitLine", json!({"line": 0, "segment": 1}))["index"].as_u64().unwrap() as usize;
    assert_eq!((points(&s, id).lines[0].clone(), s.selected_freeform_point()), (vec![0, 1, j, i], Some(j)));
    assert!(s.execute("paint.freeform.splitLine", &json!({"line": 0, "segment": 3})).is_err());
    assert!(s.execute("paint.freeform.addLine", &json!({"points": [0, 99]})).is_err());
    // The query reports points in document coordinates, the lines and the selection.
    let g = run(&mut s, "paint.freeform.get", json!({}));
    assert_eq!((g["lines"].clone(), g["selected"].clone(), g["mode"].clone()), (json!([[0, 1, j, i]]), json!(j), json!("points")));
    assert_eq!(g["points"][i]["at"], json!([190.0, 190.0]));
}

/// Split Line refuses a `t` that is not a number, and the point commands and the query a `stroke`
/// that is not true or false, given as text or as another value of the wrong kind; the gradient and
/// the undo history stay as they were. Numbers, false and null still work.
#[test]
fn freeform_commands_refuse_a_number_or_boolean_given_as_text() {
    use crate::tests::{not_a_number, not_a_switch, not_refused};
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.freeform.addLine", json!({"points": [0, 1]}));
    let calls = [
        not_a_number("paint.freeform.splitLine", json!({"line": 0, "segment": 0, "t": "0.25"}), "t"),
        not_a_switch("paint.freeform.addPoint", json!({"at": [150, 150], "stroke": "false"}), "stroke"),
        not_a_switch("paint.freeform.get", json!({"stroke": [false]}), "stroke"),
        not_a_number("paint.freeform.splitLine", json!({"line": 0, "segment": 0, "t": null}), "t"),
    ];
    let wrong = not_refused(&mut s, &calls);
    assert!(wrong.is_empty(), "not refused: {wrong:#?}");
    run(&mut s, "paint.freeform.splitLine", json!({"line": 0, "segment": 0}));
    let g = run(&mut s, "paint.freeform.get", json!({"stroke": false}));
    assert_eq!(g["lines"][0].as_array().map(Vec::len), Some(3));
    assert_eq!(points(&s, id).lines[0].len(), 3);
}

/// Out-of-range numbers and missing or malformed points are refused without changing the gradient or
/// undo history. A saved step still uses the nearest end and the first two coordinates.
#[test]
fn freeform_commands_refuse_a_number_outside_its_range() {
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.freeform.addLine", json!({"points": [0, 1]}));
    let (before, undo) = (points(&s, id), s.doc().unwrap().history.undo.len());
    for (cmd, p, expected) in [
        ("paint.freeform.setPoint", json!({"index": 0, "opacity": -0.1}), "`opacity` must be from 0 to 1"),
        ("paint.freeform.setPoint", json!({"index": 0, "spread": 100.5}), "`spread` must be from 0 to 1"),
        ("paint.freeform.addPoint", json!({"at": [150, 150], "opacity": 101}), "`opacity` must be from 0 to 1"),
        ("paint.freeform.addPoint", json!({}), "missing `at` [x, y]"),
        ("paint.freeform.addPoint", json!({"at": null}), "`at` must be [x, y]"),
        ("paint.freeform.addPoint", json!({"at": [150, 150, 0]}), "`at` must be [x, y]"),
        ("paint.freeform.setPoint", json!({"index": 0, "at": [150, 150, 0]}), "`at` must be [x, y]"),
        ("paint.freeform.splitLine", json!({"line": 0, "segment": 0, "t": 1.5}), "`t` must be from 0 to 1, not 1.5"),
        ("paint.freeform.splitLine", json!({"line": 0, "segment": 0, "t": -1}), "`t` must be from 0 to 1, not -1"),
    ] {
        let error = s.execute(cmd, &p).unwrap_err().to_string();
        assert!(error.contains(expected), "{cmd} {p}: {error}");
        assert_eq!((points(&s, id), s.doc().unwrap().history.undo.len()), (before.clone(), undo), "{cmd} {p}");
    }
    // Both ends of the percentage.
    run(&mut s, "paint.freeform.setPoint", json!({"index": 0, "opacity": 0, "spread": 100}));
    let p = points(&s, id).points[0];
    assert_eq!((p.opacity, p.spread), (0.0, 1.0));

    s.replay("paint.freeform.setPoint", &json!({"index": 0, "opacity": 250, "spread": -3, "at": [150, 160, 0]})).unwrap();
    let p = points(&s, id).points[0];
    assert_eq!((p.opacity, p.spread), (1.0, 0.0));
    assert!(close(p.at, Point::new(150.0, 160.0)), "{:?}", p.at);
    let i = s.replay("paint.freeform.splitLine", &json!({"line": 0, "segment": 0, "t": 1.5})).unwrap()["index"].as_u64().unwrap() as usize;
    let f = points(&s, id);
    assert!(close(f.points[i].at, f.points[1].at), "the split is at the segment's end");
}

#[test]
fn set_fill_refuses_a_freeform_point_with_opacity_above_100() {
    let (mut s, id) = freeform_rect();
    let before = node(&s, id).appearance.fill_paint();
    let p = json!({
        "gradient": {
            "kind": "freeform",
            "freeform": {"points": [{"at": [150, 150], "color": "#ff0000", "opacity": 150}]}
        }
    });
    let error = s.execute("paint.setFill", &p).unwrap_err().to_string();
    assert!(error.contains("freeform point 0: `opacity` must be from 0 to 1, or a percentage up to 100, not 150"), "{error}");
    assert_eq!(node(&s, id).appearance.fill_paint(), before);
}

#[test]
fn point_commands_need_a_freeform_gradient() {
    let mut s = session();
    shape(&mut s, "shape.rectangle", 0.0, 0.0, 50.0, 50.0);
    for paint in [json!({"color": "#ff0000"}), json!({"gradient": {"kind": "radial"}})] {
        run(&mut s, "paint.setFill", paint);
        for (cmd, p) in [
            ("paint.freeform.addPoint", json!({"at": [10, 10]})),
            ("paint.freeform.setPoint", json!({"index": 0, "color": "#000000"})),
            ("paint.freeform.deletePoint", json!({"index": 0})),
            ("paint.freeform.addLine", json!({"points": [0, 1]})),
            ("paint.freeform.splitLine", json!({"line": 0, "segment": 0})),
            ("paint.freeform.selectPoint", json!({"index": 0})),
            ("paint.freeform.get", json!({})),
        ] {
            let e = s.execute(cmd, &p).unwrap_err().to_string();
            assert!(e.contains("not a freeform gradient"), "{cmd}: {e}");
        }
    }
    // Nothing selected: nothing to edit.
    run(&mut s, "select.none", json!({}));
    assert!(s.execute("paint.freeform.addPoint", &json!({"at": [1, 1]})).is_err());
}

/// While the Live Paint Bucket is the active tool, the point and line commands that name no `ids`,
/// `id` or `item` leave a selected freeform fill as it is and report an error, as
/// `paint.freeform.get` finds no freeform gradient then. With `ids` they edit that object. `get` and
/// `selectPoint` with an index name the bucket's colors in their error.
#[test]
fn point_commands_without_a_target_leave_the_selection_alone_under_the_bucket() {
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.freeform.addLine", json!({"points": [0, 1]}));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": 1}));
    s.select_tool("livePaintBucket", ViewInfo::default()).unwrap();
    // get and selectPoint with an index name the bucket's colors; clearing the point still works.
    for (cmd, p) in [("paint.freeform.get", json!({})), ("paint.freeform.selectPoint", json!({"index": 0}))] {
        let err = s.execute(cmd, &p).unwrap_err().to_string();
        assert!(err.contains("Live Paint Bucket"), "{cmd}: {err}");
    }
    run(&mut s, "paint.freeform.selectPoint", json!({"index": null}));
    let before = points(&s, id);
    // A bad `aligned` is reported as such, before the missing target.
    let err = s.execute("paint.freeform.addPoint", &json!({"at": [150, 150], "aligned": 3})).unwrap_err().to_string();
    assert!(err.contains("aligned"), "{err}");
    for (cmd, p) in [
        ("paint.freeform.addPoint", json!({"at": [150, 150]})),
        ("paint.freeform.setPoint", json!({"index": 0, "color": "#ff0000"})),
        ("paint.freeform.deletePoint", json!({"index": 0})),
        ("paint.freeform.addLine", json!({"points": [1, 2]})),
        ("paint.freeform.splitLine", json!({"line": 0, "segment": 0})),
        ("paint.freeform.setPoint", json!({"index": 0, "color": "#ff0000", "ids": null})),
    ] {
        assert!(s.execute(cmd, &p).is_err(), "{cmd} {p}");
        assert_eq!(points(&s, id), before, "{cmd} {p}: the object's points");
    }
    run(&mut s, "paint.freeform.setPoint", json!({"index": 0, "color": "#ff0000", "ids": [id.0]}));
    assert_ne!(points(&s, id), before, "with ids the object's point changes");
}

/// A refused gradient edit leaves typing in progress. A successful edit records typing and paint separately.
#[test]
fn character_gradient_edits_keep_typing_until_an_edit_succeeds() {
    let mut s = session();
    let text = run(&mut s, "text.create", json!({"x": 100, "y": 200, "text": "Free", "size": 40}))["id"].clone();
    let id = NodeId(text.as_u64().unwrap());
    run(&mut s, "paint.editGradient", json!({"kind": "freeform"}));
    let text_and_opacity = |s: &Session| {
        let vectorcraft_doc::NodeKind::Text(t) = &node(s, id).kind else { panic!("expected text") };
        let Paint::Gradient(g) = &t.runs[0].style.fill else { panic!("expected a gradient fill") };
        (t.plain_text(), g.freeform_on(t.local_bounds()).points[0].opacity)
    };
    let original = text_and_opacity(&s);
    let view = ViewInfo::default();
    s.select_tool("type", view).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": text, "anchor": 4, "caret": 4}));
    s.tool_text("form", view).unwrap();
    s.set_tool_option("select", &json!({"start": 0, "end": 4}));
    assert!(s.typing_in_progress());
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    for (cmd, p, expected) in [
        ("paint.freeform.addPoint", json!({"at": [150, 190], "color": "no color"}), "`color`"),
        ("paint.freeform.addPoint", json!({"at": [150, 190], "opacity": "half"}), "`opacity`"),
        ("paint.freeform.setPoint", json!({"index": 0, "at": [150]}), "`at`"),
        ("paint.freeform.setPoint", json!({"index": 0, "spread": "wide"}), "`spread`"),
        ("paint.freeform.setPoint", json!({"index": 99, "opacity": 0.25}), "no point 99"),
        ("paint.freeform.setPoint", json!({"index": 99, "opacity": 0.25, "skipMissing": true}), "no point 99"),
        ("paint.editGradient", json!({"kind": "bogus"}), "unknown gradient kind `bogus`"),
        ("paint.setGradientGeom", json!({"aspect": -100}), "a negative `aspect` applies to conic gradients"),
    ] {
        let error = s.execute(cmd, &p).unwrap_err();
        assert!(matches!(&error, EngineError::BadParams { msg, .. } if msg.contains(expected)), "{cmd} {p}: {error}");
        assert!(s.typing_in_progress(), "{cmd} {p}");
        assert_eq!(s.doc().unwrap().doc, before, "{cmd} {p}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{cmd} {p}");
    }

    let result = run(&mut s, "paint.freeform.setPoint", json!({"index": 0, "opacity": 0.25}));
    assert_eq!(result, json!({"index": 0}));
    assert!(!s.typing_in_progress());
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 2);
    assert_eq!(text_and_opacity(&s), (String::from("Freeform"), 0.25));

    run(&mut s, "edit.undo", json!({}));
    assert_eq!(text_and_opacity(&s), (String::from("Freeform"), original.1));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(text_and_opacity(&s), original);
}

/// With `skipMissing`, a point edit of characters in two paints ends the typing when one of the paints has the point,
/// and leaves the typing in progress when neither has it.
#[test]
fn a_point_edit_that_skips_some_characters_ends_the_typing_only_when_it_edits_others() {
    let mut s = session();
    let text = run(&mut s, "text.create", json!({"x": 100, "y": 200, "text": "Free", "size": 40}))["id"].clone();
    let id = NodeId(text.as_u64().unwrap());
    run(&mut s, "paint.editGradient", json!({"kind": "freeform"}));
    let view = ViewInfo::default();
    s.select_tool("type", view).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": text, "anchor": 0, "caret": 2}));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    s.set_tool_option("textSelection", &json!({"editing": text, "anchor": 4, "caret": 4}));
    s.tool_text("form", view).unwrap();
    s.set_tool_option("select", &json!({"start": 0, "end": 8}));
    // The first characters in red, and the opacity of the first point of the last ones.
    let paints = |s: &Session| {
        let vectorcraft_doc::NodeKind::Text(t) = &node(s, id).kind else { panic!("expected text") };
        let (first, last) = (&t.runs[0].style.fill, &t.runs[t.runs.len() - 1].style.fill);
        let Paint::Gradient(g) = last else { panic!("expected a gradient fill") };
        (first.clone(), g.freeform_on(t.local_bounds()).points[0].opacity)
    };
    let red = Paint::Solid(Color::rgb8(255, 0, 0));
    let (before, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    assert_eq!(paints(&s), (red.clone(), 1.0));
    assert!(s.typing_in_progress());

    s.execute("paint.freeform.setPoint", &json!({"index": 99, "opacity": 0.25, "skipMissing": true})).unwrap_err();
    assert!(s.typing_in_progress());
    assert_eq!((&s.doc().unwrap().doc, s.doc().unwrap().history.undo.len()), (&before, undo));

    run(&mut s, "paint.freeform.setPoint", json!({"index": 0, "opacity": 0.25, "skipMissing": true}));
    assert!(!s.typing_in_progress());
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 2);
    assert_eq!(paints(&s), (red, 0.25));
}

/// The point and line commands refuse a point, line or segment of 2^32 + k, where k names one that
/// exists, and the points and the selected point stay as they were. A 32-bit build read the number
/// as k.
#[test]
fn point_commands_refuse_an_index_past_u32() {
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.freeform.addLine", json!({"points": [0, 1]}));
    let (before, selected) = (points(&s, id), s.selected_freeform_point());
    let past = |k: u64| (1u64 << 32) + k;
    for (cmd, p) in [
        ("paint.freeform.setPoint", json!({"index": past(1), "color": "#000000"})),
        ("paint.freeform.deletePoint", json!({"index": past(1)})),
        ("paint.freeform.selectPoint", json!({"index": past(1)})),
        ("paint.freeform.splitLine", json!({"line": past(0), "segment": 0})),
        ("paint.freeform.splitLine", json!({"line": 0, "segment": past(0)})),
    ] {
        assert!(s.execute(cmd, &p).is_err(), "{cmd} {p}");
        assert_eq!((points(&s, id), s.selected_freeform_point()), (before.clone(), selected), "{cmd} {p}");
    }
}

#[test]
fn selection_follows_the_object_and_the_proxy() {
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.freeform.selectPoint", json!({"index": 2}));
    assert_eq!(s.selected_freeform_point(), Some(2));
    run(&mut s, "paint.toggleActive", json!({}));
    assert_eq!(s.selected_freeform_point(), None, "the Stroke proxy has its own paint");
    run(&mut s, "paint.toggleActive", json!({}));
    assert_eq!(s.selected_freeform_point(), Some(2));
    run(&mut s, "select.none", json!({}));
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    assert_eq!(s.selected_freeform_point(), Some(2), "same object, same proxy");
    assert!(s.execute("paint.freeform.selectPoint", &json!({"index": 99})).is_err());
}

#[test]
fn type_objects_keep_points_in_text_space() {
    let mut s = session();
    let r = run(&mut s, "text.create", json!({"x": 100, "y": 200, "text": "Freeform", "size": 40}));
    let id = NodeId(r["id"].as_u64().unwrap());
    run(&mut s, "paint.editGradient", json!({"kind": "freeform"}));
    run(&mut s, "object.rotate", json!({"angle": 90, "origin": [100, 200]}));
    let i = run(&mut s, "paint.freeform.addPoint", json!({"at": [90, 150], "color": "#ff00ff"}))["index"].as_u64().unwrap() as usize;
    let (f, _) = node(&s, id).proxy_freeform(false, None).unwrap();
    assert!(close(f.points[i].at, Point::new(90.0, 150.0)), "back in document coordinates: {:?}", f.points[i].at);
    assert_eq!(f.points[i].color, Color::rgb(1.0, 0.0, 1.0));
}

/// A dropped press (a long touch, a canceled touch) of the Gradient tool that dragged a selected
/// point out of the object, and out and back in, keeps the point and its selection.
#[test]
fn a_dropped_drag_of_a_point_keeps_it_selected() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, id) = freeform_rect();
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let count = points(&s, id).points.len();
    assert!(count > 1, "a point can be dragged out");
    let at = s.proxy_freeform(false).unwrap().0.points[0].at;
    for back in [false, true] {
        run(&mut s, "paint.freeform.selectPoint", json!({"index": 0}));
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 400.0, 400.0), v).unwrap();
        assert_eq!(s.selected_freeform_point(), None, "the removal the drag previews deselects the point");
        if back {
            s.pointer(&PointerEvent::new(PointerKind::Drag, at.x + 5.0, at.y + 5.0), v).unwrap();
        }
        s.drop_tool_press(v).unwrap();
        assert!(!s.tool_busy(), "the tool is at rest");
        assert_eq!(points(&s, id).points.len(), count, "back inside: {back}");
        assert_eq!(s.selected_freeform_point(), Some(0), "back inside: {back}");
    }
}
