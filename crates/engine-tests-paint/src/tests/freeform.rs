//! Freeform gradients through commands: the first application (M3.81), transforms and warps, and
//! the point and line commands (M3.82).

use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_color::{Color, Freeform, FreeformMode, FreeformPoint, GradientKind, GradientPaint, Paint};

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

/// Three clicks in Lines mode draw one line through the three new points of each run of a type
/// object, though each run has them at different indices.
#[test]
fn the_gradient_tool_draws_lines_through_points_added_to_each_run_of_type() {
    use vectorcraft_doc::NodeKind;
    use vectorcraft_tools::{PointerEvent, PointerKind};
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
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    let ramps = |s: &Session| {
        let NodeKind::Text(t) = &node(s, id).kind else { panic!("the object is type") };
        [0, 1].map(|i| {
            let Paint::Gradient(g) = &t.runs[i].style.fill else { panic!("run {i} has a gradient") };
            g.freeform.clone().expect("placed freeform points")
        })
    };
    let before = ramps(&s).map(|f| f.points.len());
    assert_ne!(before[0], before[1]);
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("gradient", v).unwrap();
    let shown = node(&s, id).proxy_freeform(false, None).unwrap().0;
    let b = node(&s, id).geometric_bounds().unwrap();
    let mut clicks: Vec<Point> = Vec::new();
    'search: for j in 0..9 {
        for i in 0..9 {
            let p = Point::new(b.x0 + b.width() * (0.08 + 0.84 * i as f64 / 8.0), b.y0 + b.height() * (0.08 + 0.84 * j as f64 / 8.0));
            if shown.points.iter().any(|pt| pt.at.distance(p) <= 12.0) || clicks.iter().any(|q| q.distance(p) <= 20.0) {
                continue;
            }
            if clicks.len() == 2 {
                let (a, c) = (clicks[0], clicks[1]);
                let d = c - a;
                let off = ((p.x - a.x) * d.y - (p.y - a.y) * d.x).abs() / d.length().max(1e-9);
                if off <= 15.0 {
                    continue;
                }
            }
            clicks.push(p);
            if clicks.len() == 3 {
                break 'search;
            }
        }
    }
    assert_eq!(clicks.len(), 3, "found three clicks in the type's bounds");
    for at in &clicks {
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, at.x, at.y), v).unwrap();
        }
    }
    let after = ramps(&s);
    for (i, &was) in before.iter().enumerate() {
        let f = &after[i];
        assert_eq!(f.points.len(), was + 3, "run {i} gets a point from each click");
        let want: Vec<usize> = (was..was + 3).collect();
        assert_eq!(f.lines.iter().filter(|l| **l == want).count(), 1, "run {i} has one line through its own three new points: {:?}", f.lines);
    }
    let click_at = |s: &mut Session, p: Point| {
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, p.x, p.y), v).unwrap();
        }
    };
    let find_art = |s: &Session| -> Point {
        let shown = node(s, id).proxy_freeform(false, None).unwrap().0;
        let b = node(s, id).geometric_bounds().unwrap();
        for j in 0..15 {
            for i in 0..15 {
                let p = Point::new(b.x0 + b.width() * (0.04 + 0.92 * i as f64 / 14.0), b.y0 + b.height() * (0.04 + 0.92 * j as f64 / 14.0));
                if shown.points.iter().any(|pt| pt.at.distance(p) <= 12.0) || shown.nearest_on_lines(p).is_some_and(|h| h.distance <= 15.0) {
                    continue;
                }
                return p;
            }
        }
        panic!("found no art click away from the points and lines");
    };
    // Close the open line by clicking off the art.
    let b = node(&s, id).geometric_bounds().unwrap();
    click_at(&mut s, Point::new(b.x0 - 40.0, b.y0 - 40.0));
    // Click an existing point (the first run's last new point, at another index in the second
    // run) and then the art: both runs join the new point to their own point.
    let shown = node(&s, id).proxy_freeform(false, None).unwrap().0;
    click_at(&mut s, shown.points[before[0] + 2].at);
    let art = find_art(&s);
    click_at(&mut s, art);
    let after = ramps(&s);
    for (i, &was) in before.iter().enumerate() {
        let f = &after[i];
        assert_eq!(f.points.len(), was + 4, "run {i} gets a point after continuing from an existing point");
        assert_eq!(f.lines, vec![vec![was, was + 1, was + 2, was + 3]], "run {i} extends its own line from its own point: {:?}", f.lines);
    }
    // With the line open, join the added point to a shared existing point, then click the art:
    // the join and the continuation reach each run at its own indices.
    let shown = node(&s, id).proxy_freeform(false, None).unwrap().0;
    click_at(&mut s, shown.points[1].at);
    let after = ramps(&s);
    for (i, &was) in before.iter().enumerate() {
        let shared = if i == 0 { 1 } else { 0 };
        assert_eq!(after[i].points.len(), was + 4, "joining existing points adds no point in run {i}");
        assert_eq!(after[i].lines, vec![vec![was, was + 1, was + 2, was + 3, shared]], "run {i} joins the two existing points: {:?}", after[i].lines);
    }
    let art = find_art(&s);
    click_at(&mut s, art);
    let after = ramps(&s);
    for (i, &was) in before.iter().enumerate() {
        let shared = if i == 0 { 1 } else { 0 };
        assert_eq!(after[i].points.len(), was + 5, "run {i} gets a point after the join");
        assert_eq!(
            after[i].lines,
            vec![vec![was, was + 1, was + 2, was + 3, shared, was + 4]],
            "run {i} continues its line after the join: {:?}",
            after[i].lines
        );
    }
    // Click a point both runs have, then the first run's point 0, which the second run lacks:
    // the first run joins them, the second stays as it was, and the clicked point is selected.
    let b = node(&s, id).geometric_bounds().unwrap();
    click_at(&mut s, Point::new(b.x0 - 40.0, b.y0 - 40.0));
    let shown = node(&s, id).proxy_freeform(false, None).unwrap().0;
    click_at(&mut s, shown.points[1].at);
    let before_click = ramps(&s);
    click_at(&mut s, shown.points[0].at);
    let after = ramps(&s);
    assert_eq!(after[0].lines, [before_click[0].lines.clone(), vec![vec![1, 0]]].concat(), "the first run joins its own points");
    assert_eq!(after[1], before_click[1], "the second run, which lacks the clicked point, stays as it was");
    assert_eq!(s.selected_freeform_point(), Some(0), "the clicked point is selected");
}

/// Lines mode clicks recorded on a square with four automatic points play on a rectangle that has
/// six: the recorded steps leave out `from` and `lineIndex`, so each object draws its own line.
#[test]
fn recorded_lines_mode_clicks_play_on_an_object_with_another_number_of_points() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    for with_stroke_row in [false, true] {
        let (mut s, id) = freeform_rect();
        run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
        if with_stroke_row {
            run(&mut s, "appearance.addStroke", json!({}));
            let row = node(&s, id).appearance.items.iter().position(|item| !item.is_fill()).expect("a stroke row");
            run(&mut s, "appearance.setActiveItem", json!({"index": row}));
            if !s.fill_active {
                run(&mut s, "paint.toggleActive", json!({}));
            }
            run(&mut s, "paint.editGradient", json!({"kind": "freeform"}));
            run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
        }
        assert_eq!(points(&s, id).points.len(), 4, "the square has four automatic points");
        let v = ViewInfo::default();
        s.select_tool("gradient", v).unwrap();
        let b = node(&s, id).geometric_bounds().unwrap();
        let shown = points(&s, id);
        let mut clicks = Vec::new();
        'search: for j in 0..15 {
            for i in 0..15 {
                let p = Point::new(b.x0 + b.width() * (0.05 + 0.9 * i as f64 / 14.0), b.y0 + b.height() * (0.05 + 0.9 * j as f64 / 14.0));
                if shown.points.iter().any(|pt| pt.at.distance(p) <= 12.0) || clicks.iter().any(|q: &Point| q.distance(p) <= 24.0) {
                    continue;
                }
                if clicks.len() == 2 {
                    let (a, c) = (clicks[0], clicks[1]);
                    let d = c - a;
                    let off = ((p.x - a.x) * d.y - (p.y - a.y) * d.x).abs() / d.length().max(1e-9);
                    if off <= 10.0 {
                        continue;
                    }
                }
                clicks.push(p);
                if clicks.len() == 3 {
                    break 'search;
                }
            }
        }
        assert_eq!(clicks.len(), 3, "found three art clicks");
        let click = |s: &mut Session, at: Point| {
            for kind in [PointerKind::Down, PointerKind::Up] {
                s.pointer(&PointerEvent::new(kind, at.x, at.y), v).unwrap();
            }
        };
        let start = s.journal.len();
        for at in &clicks {
            click(&mut s, *at);
        }
        let recorded = s.journal_for_action(start);
        assert_eq!(recorded.len(), 3, "three clicks record three steps: {recorded:?}");
        for (i, (cmd, params)) in recorded.iter().enumerate() {
            assert_eq!(cmd, "paint.freeform.addPoint");
            assert!(params.get("from").is_none() && params.get("lineIndex").is_none(), "step {i} leaves the defaults out: {params}");
            assert_eq!(params["line"], json!(i > 0), "step {i}: {params}");
        }
        let mut target = session();
        let tid = shape(&mut target, "shape.rectangle", 100.0, 100.0, 150.0, 100.0);
        run(&mut target, "paint.editGradient", json!({"kind": "freeform"}));
        run(&mut target, "paint.editGradient", json!({"mode": "lines"}));
        assert_eq!(points(&target, tid).points.len(), 6, "the 1.5:1 rectangle has six automatic points");
        for (cmd, params) in &recorded {
            target.replay(cmd, params).unwrap();
        }
        assert_eq!(points(&target, tid).lines, vec![vec![6, 7, 8]], "the clicks draw one line through the rectangle's own new points");
    }
}

/// On a type object with two runs, a line drawn through a shared point extends the active line in
/// each run instead of the older line at that point.
#[test]
fn lines_mode_extends_the_active_line_in_each_run_through_a_shared_point() {
    use vectorcraft_doc::NodeKind;
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut s = session();
    let id = NodeId(run(&mut s, "text.create", json!({"x": 100, "y": 200, "text": "Free", "size": 40}))["id"].as_u64().unwrap());
    run(&mut s, "paint.editGradient", json!({"kind": "freeform"}));
    let b = node(&s, id).geometric_bounds().unwrap();
    let ats: Vec<Point> = [(0.25, 0.3), (0.75, 0.3), (0.25, 0.7), (0.75, 0.7)]
        .into_iter()
        .map(|(fx, fy)| Point::new(b.x0 + b.width() * fx, b.y0 + b.height() * fy))
        .collect();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("the object is type") };
    let xf = t.xf;
    let mut other = t.runs[0].clone();
    other.text = "form".into();
    t.runs.push(other);
    for run in &mut t.runs {
        let Paint::Gradient(g) = &mut run.style.fill else { panic!("the type has a gradient") };
        let points =
            ats.iter().map(|at| FreeformPoint { spread: 0.2, ..FreeformPoint::new(xf.inverse() * *at, Color::rgb(1.0, 0.0, 0.0)) }).collect();
        g.freeform = Some(Freeform { points, lines: vec![vec![0, 1]], mode: FreeformMode::Lines, ..Default::default() });
    }
    let ramps = |s: &Session| {
        let NodeKind::Text(t) = &node(s, id).kind else { panic!("the object is type") };
        [0, 1].map(|i| {
            let Paint::Gradient(g) = &t.runs[i].style.fill else { panic!("run {i} has a gradient") };
            g.freeform.clone().expect("freeform points")
        })
    };
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let click_at = |s: &mut Session, p: Point| {
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, p.x, p.y), v).unwrap();
        }
    };
    let shown = node(&s, id).proxy_freeform(false, None).unwrap().0;
    for i in [2, 1, 3] {
        click_at(&mut s, shown.points[i].at);
    }
    for (i, f) in ramps(&s).iter().enumerate() {
        assert_eq!(f.lines, vec![vec![0, 1], vec![2, 1, 3]], "run {i} extends the new active line through the shared point: {:?}", f.lines);
    }
    let shown = node(&s, id).proxy_freeform(false, None).unwrap().0;
    let mut art = None;
    'search: for j in 0..15 {
        for i in 0..15 {
            let p = Point::new(b.x0 + b.width() * (0.04 + 0.92 * i as f64 / 14.0), b.y0 + b.height() * (0.04 + 0.92 * j as f64 / 14.0));
            if shown.points.iter().any(|pt| pt.at.distance(p) <= 10.0) || shown.nearest_on_lines(p).is_some_and(|h| h.distance <= 10.0) {
                continue;
            }
            art = Some(p);
            break 'search;
        }
    }
    click_at(&mut s, art.expect("found an art click away from the points and lines"));
    for (i, f) in ramps(&s).iter().enumerate() {
        assert_eq!(f.lines, vec![vec![0, 1], vec![2, 1, 3, 4]], "run {i} extends the active line after the shared point: {:?}", f.lines);
    }
}

/// On a type object with two runs, a branch from a middle point starts a new line in each run
/// instead of extending another line that ends there, for a join and for an added point.
#[test]
fn lines_mode_branches_from_a_middle_point_in_each_run() {
    use vectorcraft_doc::NodeKind;
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut s = session();
    let id = NodeId(run(&mut s, "text.create", json!({"x": 100, "y": 200, "text": "Free", "size": 40}))["id"].as_u64().unwrap());
    run(&mut s, "paint.editGradient", json!({"kind": "freeform"}));
    let b = node(&s, id).geometric_bounds().unwrap();
    let ats: Vec<Point> = [(0.15, 0.25), (0.5, 0.25), (0.85, 0.25), (0.5, 0.75), (0.15, 0.75)]
        .into_iter()
        .map(|(fx, fy)| Point::new(b.x0 + b.width() * fx, b.y0 + b.height() * fy))
        .collect();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("the object is type") };
    let xf = t.xf;
    let mut other = t.runs[0].clone();
    other.text = "form".into();
    t.runs.push(other);
    for run in &mut t.runs {
        let Paint::Gradient(g) = &mut run.style.fill else { panic!("the type has a gradient") };
        let points =
            ats.iter().map(|at| FreeformPoint { spread: 0.2, ..FreeformPoint::new(xf.inverse() * *at, Color::rgb(1.0, 0.0, 0.0)) }).collect();
        g.freeform = Some(Freeform { points, lines: vec![vec![0, 1, 2], vec![4, 1]], mode: FreeformMode::Lines, ..Default::default() });
    }
    let ramps = |s: &Session| {
        let NodeKind::Text(t) = &node(s, id).kind else { panic!("the object is type") };
        [0, 1].map(|i| {
            let Paint::Gradient(g) = &t.runs[i].style.fill else { panic!("run {i} has a gradient") };
            g.freeform.clone().expect("freeform points")
        })
    };
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let click_at = |s: &mut Session, p: Point| {
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, p.x, p.y), v).unwrap();
        }
    };
    let shown = node(&s, id).proxy_freeform(false, None).unwrap().0;
    for i in [2, 1, 3] {
        click_at(&mut s, shown.points[i].at);
    }
    for (i, f) in ramps(&s).iter().enumerate() {
        assert_eq!(f.lines, vec![vec![0, 1, 2], vec![4, 1], vec![1, 3]], "run {i} starts a new line from the middle point: {:?}", f.lines);
    }
    // Close the line, start it again at C and join B so line 0 is active at B, then add a point
    // on the art: it starts a new line in each run too.
    click_at(&mut s, Point::new(b.x0 - 40.0, b.y0 - 40.0));
    let shown = node(&s, id).proxy_freeform(false, None).unwrap().0;
    click_at(&mut s, shown.points[2].at);
    click_at(&mut s, shown.points[1].at);
    let shown = node(&s, id).proxy_freeform(false, None).unwrap().0;
    let mut art = None;
    'search: for j in 0..15 {
        for i in 0..15 {
            let p = Point::new(b.x0 + b.width() * (0.04 + 0.92 * i as f64 / 14.0), b.y0 + b.height() * (0.04 + 0.92 * j as f64 / 14.0));
            if shown.points.iter().any(|pt| pt.at.distance(p) <= 10.0) || shown.nearest_on_lines(p).is_some_and(|h| h.distance <= 10.0) {
                continue;
            }
            art = Some(p);
            break 'search;
        }
    }
    click_at(&mut s, art.expect("found an art click away from the points and lines"));
    for (i, f) in ramps(&s).iter().enumerate() {
        assert_eq!(f.lines, vec![vec![0, 1, 2], vec![4, 1], vec![1, 3], vec![1, 5]], "run {i} starts a new line at the added point: {:?}", f.lines);
    }
}

/// On a type object with two runs, clicking two points at the same place starts a line from the
/// top point in each run, not the lower one at that place.
#[test]
fn lines_mode_starts_from_the_top_point_at_a_shared_place_in_each_run() {
    use vectorcraft_doc::NodeKind;
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut s = session();
    let id = NodeId(run(&mut s, "text.create", json!({"x": 100, "y": 200, "text": "Free", "size": 40}))["id"].as_u64().unwrap());
    run(&mut s, "paint.editGradient", json!({"kind": "freeform"}));
    let b = node(&s, id).geometric_bounds().unwrap();
    let shared = Point::new(b.x0 + b.width() * 0.5, b.y0 + b.height() * 0.5);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("the object is type") };
    let xf = t.xf;
    let mut other = t.runs[0].clone();
    other.text = "form".into();
    t.runs.push(other);
    for run in &mut t.runs {
        let Paint::Gradient(g) = &mut run.style.fill else { panic!("the type has a gradient") };
        let local = xf.inverse() * shared;
        let low = FreeformPoint { spread: 0.2, ..FreeformPoint::new(local, Color::rgb(1.0, 0.0, 0.0)) };
        let top = FreeformPoint { spread: 0.2, ..FreeformPoint::new(local, Color::rgb(0.0, 0.0, 1.0)) };
        g.freeform = Some(Freeform { points: vec![low, top], lines: vec![], mode: FreeformMode::Lines, ..Default::default() });
    }
    let ramps = |s: &Session| {
        let NodeKind::Text(t) = &node(s, id).kind else { panic!("the object is type") };
        [0, 1].map(|i| {
            let Paint::Gradient(g) = &t.runs[i].style.fill else { panic!("run {i} has a gradient") };
            g.freeform.clone().expect("freeform points")
        })
    };
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let click_at = |s: &mut Session, p: Point| {
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, p.x, p.y), v).unwrap();
        }
    };
    click_at(&mut s, shared);
    assert_eq!(s.selected_freeform_point(), Some(1), "the top point is selected");
    let shown = node(&s, id).proxy_freeform(false, None).unwrap().0;
    let mut art = None;
    'search: for j in 0..15 {
        for i in 0..15 {
            let p = Point::new(b.x0 + b.width() * (0.04 + 0.92 * i as f64 / 14.0), b.y0 + b.height() * (0.04 + 0.92 * j as f64 / 14.0));
            if shown.points.iter().any(|pt| pt.at.distance(p) <= 10.0) || shown.nearest_on_lines(p).is_some_and(|h| h.distance <= 10.0) {
                continue;
            }
            art = Some(p);
            break 'search;
        }
    }
    click_at(&mut s, art.expect("found an art click away from the points"));
    for (i, f) in ramps(&s).iter().enumerate() {
        assert_eq!(f.lines, vec![vec![1, 2]], "run {i} starts the line at the top point, not the lower point at the same place: {:?}", f.lines);
    }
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

/// Connecting existing points extends the line ending or starting at `from`, else starts a line
/// there; a point on another line is shared and that line stays as it is. The connected point is
/// selected and the step undoes and redoes.
#[test]
fn connect_points_link_existing_points_without_merging_lines() {
    let (mut s, id) = freeform_rect();
    let add =
        |s: &mut Session, x: f64, y: f64| -> usize { run(s, "paint.freeform.addPoint", json!({"at": [x, y]}))["index"].as_u64().unwrap() as usize };
    let (a, b, c, d, e, f) = (
        add(&mut s, 130.0, 130.0),
        add(&mut s, 160.0, 130.0),
        add(&mut s, 160.0, 160.0),
        add(&mut s, 130.0, 160.0),
        add(&mut s, 150.0, 150.0),
        add(&mut s, 175.0, 175.0),
    );
    let count = points(&s, id).points.len();
    assert!(points(&s, id).lines.is_empty());
    // Two points on their own make a line of their own.
    assert_eq!(run(&mut s, "paint.freeform.connectPoints", json!({"from": a, "to": b}))["line"], json!(0));
    assert_eq!(points(&s, id).lines, vec![vec![a, b]]);
    assert_eq!(s.selected_freeform_point(), Some(b), "the connected point is selected");
    // From the line's end it appends; from its start it prepends.
    run(&mut s, "paint.freeform.connectPoints", json!({"from": b, "to": c}));
    assert_eq!(points(&s, id).lines, vec![vec![a, b, c]]);
    assert_eq!(s.selected_freeform_point(), Some(c));
    run(&mut s, "paint.freeform.connectPoints", json!({"from": a, "to": d}));
    assert_eq!(points(&s, id).lines, vec![vec![d, a, b, c]]);
    assert_eq!(s.selected_freeform_point(), Some(d));
    // A point in the middle of a line starts a line of its own, shared at that point: the first
    // line keeps its points and order.
    run(&mut s, "paint.freeform.connectPoints", json!({"from": b, "to": e}));
    assert_eq!(points(&s, id).lines, vec![vec![d, a, b, c], vec![b, e]]);
    run(&mut s, "paint.freeform.connectPoints", json!({"from": e, "to": f}));
    assert_eq!(points(&s, id).lines, vec![vec![d, a, b, c], vec![b, e, f]]);
    assert_eq!(s.selected_freeform_point(), Some(f));
    assert_eq!(points(&s, id).points.len(), count, "connecting adds and removes no points");
    // A point joined to itself, or a point that doesn't exist, is refused and changes nothing.
    for p in [json!({"from": e, "to": e}), json!({"from": e, "to": 99}), json!({"from": 99, "to": e}), json!({})] {
        assert!(s.execute("paint.freeform.connectPoints", &p).is_err(), "{p}");
        assert_eq!(points(&s, id).lines, vec![vec![d, a, b, c], vec![b, e, f]], "{p}");
        assert_eq!(s.selected_freeform_point(), Some(f), "{p}");
    }
    // One undo step per connection; undo selects the point selected before it.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(points(&s, id).lines, vec![vec![d, a, b, c], vec![b, e]]);
    assert_eq!(s.selected_freeform_point(), Some(e));
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(points(&s, id).lines, vec![vec![d, a, b, c], vec![b, e, f]]);
    assert_eq!(s.selected_freeform_point(), Some(f));
}

/// `connectPoints` refuses unpaired or missing endpoint positions and an out-of-range line, and
/// changes nothing on refusal; a position pair connects the points at it.
#[test]
fn connect_points_positions_and_line_are_refused_when_they_do_not_match() {
    let (mut s, id) = freeform_rect();
    let start = points(&s, id);
    let (a_at, b_at) = (start.points[0].at, start.points[1].at);
    run(&mut s, "paint.freeform.selectPoint", json!({"index": 0}));
    let selected = s.selected_freeform_point();
    let before = points(&s, id);
    let bad = [
        json!({"from": 0, "to": 1, "fromAt": [a_at.x, a_at.y]}),
        json!({"from": 0, "to": 1, "toAt": [b_at.x, b_at.y]}),
        json!({"from": 0, "to": 1, "fromAt": [9999.0, 9999.0], "toAt": [b_at.x, b_at.y]}),
        json!({"from": 0, "to": 1, "fromAt": [a_at.x, a_at.y], "toAt": [9999.0, 9999.0]}),
        json!({"from": 0, "to": 1, "line": 9}),
        json!({"from": 0, "to": 1, "fromAt": [a_at.x, a_at.y], "toAt": [b_at.x, b_at.y], "line": 9}),
    ];
    for p in bad {
        assert!(s.execute("paint.freeform.connectPoints", &p).is_err(), "{p}");
        assert_eq!(points(&s, id), before, "{p}");
        assert_eq!(s.selected_freeform_point(), selected, "{p}");
    }
    let p = json!({"from": 0, "to": 1, "fromAt": [a_at.x, a_at.y], "toAt": [b_at.x, b_at.y]});
    assert_eq!(run(&mut s, "paint.freeform.connectPoints", p)["line"], json!(0));
    assert_eq!(points(&s, id).lines, vec![vec![0, 1]]);
    let after = points(&s, id);
    let p = json!({"from": 0, "to": 1, "fromAt": [a_at.x, a_at.y], "toAt": [b_at.x, b_at.y], "line": 9});
    assert!(s.execute("paint.freeform.connectPoints", &p).is_err());
    assert_eq!(points(&s, id), after);
}

/// When points share a place, `connectPoints` with positions uses the given `from`/`to` index
/// first instead of the lower point at that place.
#[test]
fn connect_points_positions_prefer_the_given_index_at_a_shared_place() {
    let (mut s, id) = freeform_rect();
    let add =
        |s: &mut Session, x: f64, y: f64| -> usize { run(s, "paint.freeform.addPoint", json!({"at": [x, y]}))["index"].as_u64().unwrap() as usize };
    let (a, b, c, d) = (add(&mut s, 150.0, 150.0), add(&mut s, 150.0, 150.0), add(&mut s, 170.0, 150.0), add(&mut s, 130.0, 150.0));
    let f = points(&s, id);
    let (shared, c_at, d_at) = (f.points[a].at, f.points[c].at, f.points[d].at);
    assert_eq!(f.points[b].at, shared, "the two points share a place");
    let p = json!({"from": b, "to": c, "fromAt": [shared.x, shared.y], "toAt": [c_at.x, c_at.y]});
    assert_eq!(run(&mut s, "paint.freeform.connectPoints", p)["line"], json!(0));
    assert_eq!(points(&s, id).lines, vec![vec![b, c]], "the given start index wins over the lower point");
    let p = json!({"from": d, "to": b, "fromAt": [d_at.x, d_at.y], "toAt": [shared.x, shared.y]});
    assert_eq!(run(&mut s, "paint.freeform.connectPoints", p)["line"], json!(1));
    assert_eq!(points(&s, id).lines, vec![vec![b, c], vec![d, b]], "the given end index wins over the lower point");
}

/// `connectPoints` with an `id` that is not selected edits that object but selects no point on
/// the selected object.
#[test]
fn connect_points_with_an_id_selects_no_point_of_another_object() {
    let (mut s, a) = freeform_rect();
    let b = shape(&mut s, "shape.rectangle", 300.0, 100.0, 100.0, 100.0);
    run(&mut s, "paint.editGradient", json!({"kind": "freeform"}));
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": null}));
    let before = points(&s, a);
    assert_eq!(run(&mut s, "paint.freeform.connectPoints", json!({"id": b.0, "from": 0, "to": 1}))["line"], json!(0));
    assert_eq!(points(&s, b).lines, vec![vec![0, 1]], "the line is added to the named object");
    assert_eq!(points(&s, a), before, "the selected object is unchanged");
    assert_eq!(s.selected_freeform_point(), None, "no point of the selected object is selected");
}

/// `connectPoints {line}` and `addPoint {line: true, lineIndex}` extend the named line at the
/// point, so a drawing through a point shared with an older line never changes that older line;
/// a line index that does not exist, or `lineIndex` without `line: true`, is refused and changes
/// nothing.
#[test]
fn connect_points_line_keeps_the_active_line_through_a_shared_point() {
    let (mut s, id) = freeform_rect();
    let add =
        |s: &mut Session, x: f64, y: f64| -> usize { run(s, "paint.freeform.addPoint", json!({"at": [x, y]}))["index"].as_u64().unwrap() as usize };
    let (x, b, a, c) = (add(&mut s, 130.0, 130.0), add(&mut s, 160.0, 130.0), add(&mut s, 130.0, 160.0), add(&mut s, 160.0, 160.0));
    // The older line [X, B].
    assert_eq!(run(&mut s, "paint.freeform.connectPoints", json!({"from": x, "to": b}))["line"], json!(0));
    // A → B starts a new line; B → C with `line` extends that new line, not [X, B].
    assert_eq!(run(&mut s, "paint.freeform.connectPoints", json!({"from": a, "to": b}))["line"], json!(1));
    assert_eq!(run(&mut s, "paint.freeform.connectPoints", json!({"from": b, "to": c, "line": 1}))["line"], json!(1));
    assert_eq!(points(&s, id).lines, vec![vec![x, b], vec![a, b, c]]);
    assert_eq!(s.selected_freeform_point(), Some(c));
    // A point added with `line: true` extends the named line at the selected point too.
    let d = run(&mut s, "paint.freeform.addPoint", json!({"at": [175.0, 160.0], "line": true, "lineIndex": 1}))["index"].as_u64().unwrap() as usize;
    assert_eq!(points(&s, id).lines, vec![vec![x, b], vec![a, b, c, d]]);
    assert_eq!(s.selected_freeform_point(), Some(d));
    let before = points(&s, id);
    for (cmd, p) in [
        ("paint.freeform.connectPoints", json!({"from": b, "to": x, "line": 99})),
        ("paint.freeform.connectPoints", json!({"from": b, "to": x, "line": "1"})),
        ("paint.freeform.addPoint", json!({"at": [150.0, 150.0], "line": true, "lineIndex": 99})),
        ("paint.freeform.addPoint", json!({"at": [150.0, 150.0], "lineIndex": 1})),
        ("paint.freeform.addPoint", json!({"at": [150.0, 150.0], "line": false, "lineIndex": 1})),
    ] {
        assert!(s.execute(cmd, &p).is_err(), "{cmd} {p}");
        assert_eq!(points(&s, id), before, "{cmd} {p}");
    }
    // With no point selected, `line: true` (with or without a line index) is refused and adds
    // no loose point.
    run(&mut s, "paint.freeform.selectPoint", json!({"index": null}));
    let before = points(&s, id);
    for p in [json!({"at": [150.0, 150.0], "line": true, "lineIndex": 1}), json!({"at": [150.0, 150.0], "line": true})] {
        assert!(s.execute("paint.freeform.addPoint", &p).is_err(), "{p}");
        assert_eq!((points(&s, id), s.selected_freeform_point()), (before.clone(), None), "{p}");
    }
    // Two selected objects whose gradients both have line 0, with point 5 selected on the first
    // and only 3 points on the second: `lineIndex` refuses the point the second object lacks
    // instead of adding a loose point to it.
    assert!(points(&s, id).points.len() > 5);
    let other = shape(&mut s, "shape.rectangle", 300.0, 100.0, 100.0, 100.0);
    run(&mut s, "paint.editGradient", json!({"kind": "freeform"}));
    run(&mut s, "paint.freeform.addLine", json!({"points": [0, 1]}));
    while points(&s, other).points.len() > 3 {
        let n = points(&s, other).points.len();
        run(&mut s, "paint.freeform.deletePoint", json!({"index": n - 1}));
    }
    assert_eq!((points(&s, other).points.len(), points(&s, other).lines.clone()), (3, vec![vec![0, 1]]));
    run(&mut s, "select.set", json!({"ids": [id.0, other.0]}));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": 5}));
    let (before_first, before_other) = (points(&s, id), points(&s, other));
    let p = json!({"at": [150.0, 150.0], "line": true, "lineIndex": 0});
    let error = s.execute("paint.freeform.addPoint", &p).unwrap_err().to_string();
    assert!(error.contains("no point 5"), "{error}");
    assert_eq!((points(&s, id), points(&s, other)), (before_first, before_other));
    assert_eq!(s.selected_freeform_point(), Some(5));
}

/// `connectPoints` with several `ids` returns the line and selects the point of the gradient the
/// selection shows when it changed, not the first edited gradient's.
#[test]
fn connect_points_takes_the_shown_gradients_line_and_point() {
    let (mut s, a) = freeform_rect();
    let b = shape(&mut s, "shape.rectangle", 100.0, 100.0, 100.0, 100.0);
    run(&mut s, "paint.editGradient", json!({"kind": "freeform"}));
    // B is at the same place and loses its point 0, so A's points 1 and 2 are B's 0 and 1.
    run(&mut s, "paint.freeform.deletePoint", json!({"ids": [b.0], "index": 0}));
    // A's existing line leaves the new connection at line 1; B's new connection is line 0.
    run(&mut s, "paint.freeform.addLine", json!({"ids": [a.0], "points": [0, 3]}));
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let f = points(&s, a);
    let (from_at, to_at) = (f.points[1].at, f.points[2].at);
    let p = json!({
        "ids": [b.0, a.0],
        "from": 1,
        "to": 2,
        "fromAt": [from_at.x, from_at.y],
        "toAt": [to_at.x, to_at.y]
    });
    assert_eq!(run(&mut s, "paint.freeform.connectPoints", p)["line"], json!(1), "the shown gradient's new line");
    assert_eq!(s.selected_freeform_point(), Some(2), "the shown gradient's point index is selected");
    assert_eq!(points(&s, a).lines, vec![vec![0, 3], vec![1, 2]]);
    assert_eq!(points(&s, b).lines, vec![vec![0, 1]], "the other edited gradient is connected too");
}

/// `connectPoints` does not select a point on the shown gradient when only another run of the
/// type object has both endpoints.
#[test]
fn connect_points_selects_no_point_when_only_another_type_run_changed() {
    use vectorcraft_doc::NodeKind;
    let mut s = session();
    let id = NodeId(run(&mut s, "text.create", json!({"x": 100, "y": 200, "text": "Free", "size": 40}))["id"].as_u64().unwrap());
    run(&mut s, "paint.editGradient", json!({"kind": "freeform"}));
    let b = node(&s, id).geometric_bounds().unwrap();
    let at = |fx: f64, fy: f64| Point::new(b.x0 + b.width() * fx, b.y0 + b.height() * fy);
    let first: Vec<Point> = [at(0.15, 0.2), at(0.35, 0.2), at(0.55, 0.2)].into_iter().collect();
    let second: Vec<Point> = [at(0.5, 0.5), at(0.3, 0.75), at(0.7, 0.75)].into_iter().collect();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("the object is type") };
    let xf = t.xf;
    let mut other = t.runs[0].clone();
    other.text = "form".into();
    t.runs.push(other);
    for (run, ats) in t.runs.iter_mut().zip([&first, &second]) {
        let Paint::Gradient(g) = &mut run.style.fill else { panic!("the type has a gradient") };
        let points =
            ats.iter().map(|at| FreeformPoint { spread: 0.2, ..FreeformPoint::new(xf.inverse() * *at, Color::rgb(1.0, 0.0, 0.0)) }).collect();
        g.freeform = Some(Freeform { points, lines: vec![], mode: FreeformMode::Lines, ..Default::default() });
    }
    let ramps = |s: &Session| {
        let NodeKind::Text(t) = &node(s, id).kind else { panic!("the object is type") };
        [0, 1].map(|i| {
            let Paint::Gradient(g) = &t.runs[i].style.fill else { panic!("run {i} has a gradient") };
            g.freeform.clone().expect("freeform points")
        })
    };
    run(&mut s, "paint.freeform.selectPoint", json!({"index": 0}));
    assert_eq!(s.selected_freeform_point(), Some(0));
    let (p, q) = (second[1], second[2]);
    let result = run(&mut s, "paint.freeform.connectPoints", json!({"to": 2, "fromAt": [p.x, p.y], "toAt": [q.x, q.y]}));
    assert_eq!(result["line"], json!(0));
    assert_eq!(ramps(&s)[0].lines, Vec::<Vec<usize>>::new(), "the shown first run has neither point");
    assert_eq!(ramps(&s)[1].lines, vec![vec![1, 2]], "the second run joins its points");
    assert_eq!(s.selected_freeform_point(), Some(0), "the shown gradient's selected point does not change");
}

/// Undoing a connection made by clicking a point selects the point the line started from, so the
/// next click continues from it.
#[test]
fn undo_of_a_clicked_connection_selects_the_point_it_started_from() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    let add = |s: &mut Session, at: [f64; 2]| -> usize { run(s, "paint.freeform.addPoint", json!({"at": at}))["index"].as_u64().unwrap() as usize };
    let (a, b, c) = (add(&mut s, [120.0, 120.0]), add(&mut s, [180.0, 120.0]), add(&mut s, [150.0, 180.0]));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": a}));
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let click = |s: &mut Session, x: f64, y: f64| {
        s.pointer(&PointerEvent::new(PointerKind::Down, x, y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, x, y), v).unwrap();
    };
    click(&mut s, 120.0, 120.0);
    click(&mut s, 180.0, 120.0);
    assert_eq!(points(&s, id).lines, vec![vec![a, b]]);
    assert_eq!(s.selected_freeform_point(), Some(b));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(points(&s, id).lines, Vec::<Vec<usize>>::new());
    assert_eq!(s.selected_freeform_point(), Some(a), "undo selects the point the connection started from");
    click(&mut s, 150.0, 180.0);
    assert_eq!(points(&s, id).lines, vec![vec![a, c]]);
    assert_eq!(s.selected_freeform_point(), Some(c));
}

/// A command from outside the tool that deletes a point while a click joining it is held drops
/// the press: its release connects nothing to the point that shifted into the deleted index.
#[test]
fn an_external_delete_command_during_a_held_join_drops_the_press() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    let add = |s: &mut Session, at: [f64; 2]| -> usize { run(s, "paint.freeform.addPoint", json!({"at": at}))["index"].as_u64().unwrap() as usize };
    let (a, b, c) = (add(&mut s, [120.0, 120.0]), add(&mut s, [180.0, 120.0]), add(&mut s, [150.0, 180.0]));
    let before_delete = points(&s, id);
    run(&mut s, "paint.freeform.selectPoint", json!({"index": a}));
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    // Open a line from A.
    s.pointer(&PointerEvent::new(PointerKind::Down, 120.0, 120.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 120.0, 120.0), v).unwrap();
    // Press on B: the join from A to B is prepared and A stays selected.
    s.pointer(&PointerEvent::new(PointerKind::Down, 180.0, 120.0), v).unwrap();
    assert_eq!(s.selected_freeform_point(), Some(a));
    // Delete B from outside the tool while the button is held.
    // Execute through the command API while the press is held, so the active tool's
    // after_command callback validates its captured point indices.
    s.execute("paint.freeform.deletePoint", &json!({"index": b})).unwrap();
    assert_eq!(points(&s, id).points[b], before_delete.points[c], "C shifts into B's captured index");
    assert_eq!(s.selected_freeform_point(), Some(a));
    // Release: the dropped press dispatches no connection to the point now numbered B.
    s.pointer(&PointerEvent::new(PointerKind::Up, 180.0, 120.0), v).unwrap();
    assert_eq!(points(&s, id).lines, Vec::<Vec<usize>>::new());
    assert_eq!(s.selected_freeform_point(), Some(a));
}

/// Changing the active paint through its command while a join is held keeps the press on the
/// original paint when that gradient has not changed.
#[test]
fn a_session_focus_command_during_a_held_join_keeps_the_press_paint() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    let f = points(&s, id);
    let (a, b) = (f.points[0].at, f.points[1].at);
    run(&mut s, "paint.freeform.selectPoint", json!({"index": 0}));
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let click = |s: &mut Session, at: Point| {
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y), v).unwrap();
    };
    click(&mut s, a);
    s.pointer(&PointerEvent::new(PointerKind::Down, b.x, b.y), v).unwrap();
    // Execute the command through the session so its after_command callback checks the held press.
    s.execute("paint.toggleActive", &json!({})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, b.x, b.y), v).unwrap();
    assert_eq!(points(&s, id).lines, vec![vec![0, 1]]);
    assert_eq!(s.selected_freeform_point(), None, "the point selection belongs to Fill while Stroke has focus");
}

/// A command from outside the tool right after a joining click commits the join first, so the
/// line and the command's edit are both there and Undo takes them back one at a time.
#[test]
fn a_command_after_a_joining_click_keeps_the_join() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    let add = |s: &mut Session, at: [f64; 2]| -> usize { run(s, "paint.freeform.addPoint", json!({"at": at}))["index"].as_u64().unwrap() as usize };
    let (a, b) = (add(&mut s, [120.0, 120.0]), add(&mut s, [180.0, 120.0]));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": a}));
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let click = |s: &mut Session, at: Point| {
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y), v).unwrap();
    };
    let (a_at, b_at) = (points(&s, id).points[a].at, points(&s, id).points[b].at);
    click(&mut s, a_at);
    click(&mut s, b_at);
    assert_eq!(points(&s, id).lines, vec![vec![a, b]]);
    let before = points(&s, id).points[b].color.to_hex();
    // The pointer stays on B; an outside command edits its colour.
    run(&mut s, "paint.freeform.setPoint", json!({"color": "#00ff00"}));
    assert_eq!(points(&s, id).lines, vec![vec![a, b]], "the join is kept");
    assert_eq!(points(&s, id).points[b].color.to_hex(), "#00ff00", "the colour is applied");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(points(&s, id).points[b].color.to_hex(), before, "Undo takes back the colour");
    assert_eq!(points(&s, id).lines, vec![vec![a, b]], "the join stays");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(points(&s, id).lines, Vec::<Vec<usize>>::new(), "Undo then takes back the join");
}

/// A later double-click on a joined point that follows a press after the joining release commits
/// the join instead of cancelling it.
#[test]
fn a_later_double_click_on_the_joined_point_keeps_the_join() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    let add = |s: &mut Session, at: [f64; 2]| -> usize { run(s, "paint.freeform.addPoint", json!({"at": at}))["index"].as_u64().unwrap() as usize };
    let (a, b) = (add(&mut s, [120.0, 120.0]), add(&mut s, [180.0, 120.0]));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": a}));
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let click = |s: &mut Session, at: Point| {
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y), v).unwrap();
    };
    let (a_at, b_at) = (points(&s, id).points[a].at, points(&s, id).points[b].at);
    click(&mut s, a_at);
    click(&mut s, b_at);
    assert_eq!(points(&s, id).lines, vec![vec![a, b]]);
    // A later double-click on B: Down, Up, Down, Up and DoubleClick.
    click(&mut s, b_at);
    click(&mut s, b_at);
    s.pointer(&PointerEvent::new(PointerKind::DoubleClick, b_at.x, b_at.y), v).unwrap();
    assert_eq!(points(&s, id).lines, vec![vec![a, b]], "the join is kept");
}

/// Pressing Delete right after a joining click commits the join first, so Undo takes back the
/// deleted point and then the join one at a time.
#[test]
fn delete_after_a_joining_click_keeps_the_join_as_its_own_step() {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    let add = |s: &mut Session, at: [f64; 2]| -> usize { run(s, "paint.freeform.addPoint", json!({"at": at}))["index"].as_u64().unwrap() as usize };
    let (a, b) = (add(&mut s, [120.0, 120.0]), add(&mut s, [180.0, 120.0]));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": a}));
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let click = |s: &mut Session, at: Point| {
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y), v).unwrap();
    };
    let (a_at, b_at) = (points(&s, id).points[a].at, points(&s, id).points[b].at);
    click(&mut s, a_at);
    click(&mut s, b_at);
    assert_eq!(points(&s, id).lines, vec![vec![a, b]]);
    assert_eq!(s.selected_freeform_point(), Some(b));
    let after_join = points(&s, id);
    s.tool_key(ToolKey::Delete, Mods::default(), v).unwrap();
    assert_eq!(points(&s, id).points.len(), after_join.points.len() - 1, "Delete removes the joined point");
    assert!(points(&s, id).lines.is_empty(), "the line to the removed point goes");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(points(&s, id), after_join, "Undo restores the point into the join");
    assert_eq!(s.selected_freeform_point(), Some(b));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(points(&s, id).points, after_join.points, "the deleted point stays gone");
    assert!(points(&s, id).lines.is_empty(), "Undo then takes back the join");
}

/// A click on the art close to a joining click adds its point in its own undo step, not inside
/// the held join interaction.
#[test]
fn a_click_that_adds_a_point_after_a_joining_click_keeps_the_join() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    let add = |s: &mut Session, at: [f64; 2]| -> usize { run(s, "paint.freeform.addPoint", json!({"at": at}))["index"].as_u64().unwrap() as usize };
    let (a, b) = (add(&mut s, [120.0, 120.0]), add(&mut s, [180.0, 120.0]));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": a}));
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let click = |s: &mut Session, at: Point| {
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y), v).unwrap();
    };
    let (a_at, b_at) = (points(&s, id).points[a].at, points(&s, id).points[b].at);
    click(&mut s, a_at);
    // Join B by a click 6 px below it; the release holds the join interaction.
    click(&mut s, Point::new(b_at.x, b_at.y + 6.0));
    assert_eq!(points(&s, id).lines, vec![vec![a, b]]);
    let after_join = points(&s, id);
    // A click inside the art, within reach of the release but on no point, line or handle.
    click(&mut s, Point::new(b_at.x, b_at.y + 12.5));
    let added = points(&s, id);
    let new = added.points.len() - 1;
    assert_eq!(new, after_join.points.len(), "the click adds a point");
    assert_eq!(added.lines, vec![vec![a, b, new]]);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(points(&s, id), after_join, "Undo removes the added point and keeps the join");
    run(&mut s, "edit.undo", json!({}));
    assert!(points(&s, id).lines.is_empty(), "Undo then takes back the join");
}

/// A click on a line close to a joining click splits the line in its own undo step, not inside
/// the held join interaction.
#[test]
fn a_click_that_splits_a_line_after_a_joining_click_keeps_the_join() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    let add = |s: &mut Session, at: [f64; 2]| -> usize { run(s, "paint.freeform.addPoint", json!({"at": at}))["index"].as_u64().unwrap() as usize };
    let (a, b) = (add(&mut s, [120.0, 120.0]), add(&mut s, [180.0, 120.0]));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": a}));
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let click = |s: &mut Session, at: Point| {
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y), v).unwrap();
    };
    let (a_at, b_at) = (points(&s, id).points[a].at, points(&s, id).points[b].at);
    click(&mut s, a_at);
    // Join B by a click 6 px left of it; the release holds the join interaction.
    click(&mut s, Point::new(b_at.x - 6.0, b_at.y));
    assert_eq!(points(&s, id).lines, vec![vec![a, b]]);
    let after_join = points(&s, id);
    // A click on the line near the release, not on B or its handle.
    click(&mut s, Point::new(b_at.x - 12.0, b_at.y));
    let split = points(&s, id);
    assert_eq!(split.points.len(), after_join.points.len() + 1, "the click splits the line");
    assert_eq!(split.lines[0].len(), 3);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(points(&s, id), after_join, "Undo removes the split point and keeps the join");
    run(&mut s, "edit.undo", json!({}));
    assert!(points(&s, id).lines.is_empty(), "Undo then takes back the join");
}

/// While a click on the art would join a new point to the open line, an outside selection of
/// another point drops the held press so the release adds nothing.
#[test]
fn an_outside_selection_during_a_held_add_drops_the_press() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    let add = |s: &mut Session, at: [f64; 2]| -> usize { run(s, "paint.freeform.addPoint", json!({"at": at}))["index"].as_u64().unwrap() as usize };
    let (a, c, d) = (add(&mut s, [120.0, 120.0]), add(&mut s, [150.0, 180.0]), add(&mut s, [130.0, 180.0]));
    run(&mut s, "paint.freeform.addLine", json!({"points": [c, d]}));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": a}));
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let a_at = points(&s, id).points[a].at;
    s.pointer(&PointerEvent::new(PointerKind::Down, a_at.x, a_at.y), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, a_at.x, a_at.y), v).unwrap();
    // Press on empty art: the click would add a point joined to A.
    s.pointer(&PointerEvent::new(PointerKind::Down, 140.0, 150.0), v).unwrap();
    let before = points(&s, id);
    // Select C on another line while the button is held.
    run(&mut s, "paint.freeform.selectPoint", json!({"index": c}));
    s.pointer(&PointerEvent::new(PointerKind::Up, 140.0, 150.0), v).unwrap();
    assert_eq!(points(&s, id), before, "the release adds no point and changes no line");
    assert_eq!(s.selected_freeform_point(), Some(c));
}

/// Changing the active Appearance row while a point join is held keeps the press on the row the
/// press was on.
#[test]
fn a_row_change_between_press_and_release_keeps_the_press_row() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    let add = |s: &mut Session, at: [f64; 2]| -> usize { run(s, "paint.freeform.addPoint", json!({"at": at}))["index"].as_u64().unwrap() as usize };
    let (a, b) = (add(&mut s, [120.0, 120.0]), add(&mut s, [180.0, 120.0]));
    run(&mut s, "appearance.addFill", json!({}));
    let rows: Vec<usize> = node(&s, id).appearance.items.iter().enumerate().filter(|(_, item)| item.is_fill()).map(|(i, _)| i).collect();
    assert_eq!(rows.len(), 2);
    let (first, second) = (rows[0], rows[1]);
    run(&mut s, "appearance.setActiveItem", json!({"index": first}));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": a}));
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let (a_at, b_at) = {
        let f = node(&s, id).proxy_freeform(false, Some(first)).unwrap().0;
        (f.points[a].at, f.points[b].at)
    };
    let click = |s: &mut Session, at: Point| {
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y), v).unwrap();
    };
    click(&mut s, a_at);
    // Press B to join it to the open line on the first fill row, then switch rows while held.
    s.pointer(&PointerEvent::new(PointerKind::Down, b_at.x, b_at.y), v).unwrap();
    run(&mut s, "appearance.setActiveItem", json!({"index": second}));
    s.pointer(&PointerEvent::new(PointerKind::Up, b_at.x, b_at.y), v).unwrap();
    let on_first = node(&s, id).proxy_freeform(false, Some(first)).unwrap().0;
    let on_second = node(&s, id).proxy_freeform(false, Some(second)).unwrap().0;
    assert_eq!(on_first.lines, vec![vec![a, b]], "the join runs on the press row");
    assert_eq!(on_second.lines, Vec::<Vec<usize>>::new(), "the other row is unchanged");
    // Switching back to the row the press was on finds the joined point selected there, and the
    // next click on the art continues the line from it.
    run(&mut s, "appearance.setActiveItem", json!({"index": first}));
    assert_eq!(s.selected_freeform_point(), Some(b), "the joined point is selected on the press row");
    let new = on_first.points.len();
    click(&mut s, Point::new(150.0, 160.0));
    let on_first = node(&s, id).proxy_freeform(false, Some(first)).unwrap().0;
    assert_eq!(on_first.lines, vec![vec![a, b, new]], "the click continues the joined line on the press row");
    assert_eq!(node(&s, id).proxy_freeform(false, Some(second)).unwrap().0.lines, Vec::<Vec<usize>>::new());
    // A click on the joined neighbor while the row changes selects no point of the other row.
    run(&mut s, "appearance.setActiveItem", json!({"index": first}));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": b}));
    s.pointer(&PointerEvent::new(PointerKind::Down, a_at.x, a_at.y), v).unwrap();
    run(&mut s, "appearance.setActiveItem", json!({"index": second}));
    s.pointer(&PointerEvent::new(PointerKind::Up, a_at.x, a_at.y), v).unwrap();
    assert_eq!(s.selected_freeform_point(), None, "the click selects no point of the other row");
    assert_eq!(node(&s, id).proxy_freeform(false, Some(second)).unwrap().0.lines, Vec::<Vec<usize>>::new());
}

/// A dropped press after a joining click commits the join instead of canceling it: the line and its
/// undo step remain.
#[test]
fn a_dropped_press_after_a_joining_click_keeps_the_join() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    let add = |s: &mut Session, at: [f64; 2]| -> usize { run(s, "paint.freeform.addPoint", json!({"at": at}))["index"].as_u64().unwrap() as usize };
    let (a, b) = (add(&mut s, [120.0, 120.0]), add(&mut s, [180.0, 120.0]));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": a}));
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let click = |s: &mut Session, at: Point| {
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y), v).unwrap();
    };
    let (a_at, b_at) = (points(&s, id).points[a].at, points(&s, id).points[b].at);
    click(&mut s, a_at);
    let before = s.doc().unwrap().history.undo.len();
    click(&mut s, b_at);
    assert_eq!(points(&s, id).lines, vec![vec![a, b]]);
    assert!(s.in_interaction(), "the join is held open after the click");
    // Press on B again and drop the press (a long touch, a canceled touch, a second finger).
    s.pointer(&PointerEvent::new(PointerKind::Down, b_at.x, b_at.y), v).unwrap();
    s.drop_tool_press(v).unwrap();
    assert_eq!(points(&s, id).lines, vec![vec![a, b]], "the line stays");
    assert!(!s.in_interaction(), "the join is its own undo step");
    assert_eq!(s.doc().unwrap().history.undo.len(), before + 1);
    run(&mut s, "edit.undo", json!({}));
    assert!(points(&s, id).lines.is_empty(), "Undo takes back the join");
}

/// A dialog or panel interaction started after a joining click commits the join first, so its
/// preview starts from the joined document and the join keeps its own undo step.
#[test]
fn an_interaction_after_a_joining_click_keeps_the_join() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    let add = |s: &mut Session, at: [f64; 2]| -> usize { run(s, "paint.freeform.addPoint", json!({"at": at}))["index"].as_u64().unwrap() as usize };
    let (a, b) = (add(&mut s, [120.0, 120.0]), add(&mut s, [180.0, 120.0]));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": a}));
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let click = |s: &mut Session, at: Point| {
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y), v).unwrap();
    };
    let (a_at, b_at) = (points(&s, id).points[a].at, points(&s, id).points[b].at);
    click(&mut s, a_at);
    click(&mut s, b_at);
    assert_eq!(points(&s, id).lines, vec![vec![a, b]]);
    let before = s.doc().unwrap().history.undo.len();
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"dx": 5.0, "dy": 0.0})).unwrap();
    assert_eq!(points(&s, id).lines, vec![vec![a, b]], "the preview starts from the joined document");
    s.cancel_interaction().unwrap();
    assert_eq!(points(&s, id).lines, vec![vec![a, b]]);
    assert_eq!(s.doc().unwrap().history.undo.len(), before + 1, "the join is an undo step of its own");
    run(&mut s, "edit.undo", json!({}));
    assert!(points(&s, id).lines.is_empty(), "Undo takes back the join");
}

/// Once the double-click time has passed after a joining click, the join commits on its own and no
/// interaction is open.
#[test]
fn a_joining_click_commits_after_the_double_click_time() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    let add = |s: &mut Session, at: [f64; 2]| -> usize { run(s, "paint.freeform.addPoint", json!({"at": at}))["index"].as_u64().unwrap() as usize };
    let (a, b) = (add(&mut s, [120.0, 120.0]), add(&mut s, [180.0, 120.0]));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": a}));
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let click = |s: &mut Session, at: Point| {
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y), v).unwrap();
    };
    let (a_at, b_at) = (points(&s, id).points[a].at, points(&s, id).points[b].at);
    click(&mut s, a_at);
    click(&mut s, b_at);
    assert!(s.in_interaction(), "the join is held open");
    assert!(s.tool_wants_ticks(), "the tool counts the double-click time");
    s.tool_tick(0.1, v).unwrap();
    assert!(s.in_interaction(), "still open before the double-click time");
    s.tool_tick(0.3, v).unwrap();
    assert!(!s.in_interaction(), "no interaction is open after the double-click time");
    assert_eq!(points(&s, id).lines, vec![vec![a, b]]);
}

/// A first tick after a joining release can include a pause before that release, so it must not
/// consume the double-click window before the next click arrives.
#[test]
fn a_pause_before_the_joining_release_does_not_consume_the_double_click_window() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    let add = |s: &mut Session, at: [f64; 2]| -> usize { run(s, "paint.freeform.addPoint", json!({"at": at}))["index"].as_u64().unwrap() as usize };
    let (a, b) = (add(&mut s, [120.0, 120.0]), add(&mut s, [180.0, 120.0]));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": a}));
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let click = |s: &mut Session, at: Point| {
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y), v).unwrap();
    };
    let (a_at, b_at) = (points(&s, id).points[a].at, points(&s, id).points[b].at);
    let undo_before = s.doc().unwrap().history.undo.len();
    click(&mut s, a_at);
    click(&mut s, b_at);
    assert_eq!(points(&s, id).lines, vec![vec![a, b]]);
    assert!(s.in_interaction(), "the join waits for the double-click decision");

    s.tool_tick(0.25, v).unwrap();
    assert!(s.in_interaction(), "the first tick is ignored because it can include the pre-release pause");
    s.tool_tick(0.12, v).unwrap();
    s.tool_tick(0.12, v).unwrap();
    assert!(s.in_interaction(), "less than the double-click time has passed since the first tick");

    click(&mut s, b_at);
    s.pointer(&PointerEvent::new(PointerKind::DoubleClick, b_at.x, b_at.y), v).unwrap();
    assert_eq!(points(&s, id).lines, Vec::<Vec<usize>>::new(), "the double-click cancels the held join");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo_before, "the cancelled join adds no undo step");
    assert!(!s.in_interaction(), "the cancelled join leaves no interaction open");
}

/// Leaving the canvas after a joining click commits the join.
#[test]
fn leaving_the_canvas_after_a_joining_click_keeps_the_join() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    let add = |s: &mut Session, at: [f64; 2]| -> usize { run(s, "paint.freeform.addPoint", json!({"at": at}))["index"].as_u64().unwrap() as usize };
    let (a, b) = (add(&mut s, [120.0, 120.0]), add(&mut s, [180.0, 120.0]));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": a}));
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let click = |s: &mut Session, at: Point| {
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y), v).unwrap();
    };
    let (a_at, b_at) = (points(&s, id).points[a].at, points(&s, id).points[b].at);
    click(&mut s, a_at);
    click(&mut s, b_at);
    assert!(s.in_interaction());
    s.tool_hover_ended(v);
    assert!(!s.in_interaction(), "the join is kept as its own step when the pointer leaves");
    assert_eq!(points(&s, id).lines, vec![vec![a, b]]);
}

/// A Fill/Stroke focus switch between press and release keeps a held click on the art joined to
/// the point selected on the pressed paint.
#[test]
fn a_focus_switch_before_release_keeps_a_held_add_on_the_press_paint() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    let add = |s: &mut Session, at: [f64; 2]| -> usize { run(s, "paint.freeform.addPoint", json!({"at": at}))["index"].as_u64().unwrap() as usize };
    let (a, b) = (add(&mut s, [120.0, 120.0]), add(&mut s, [180.0, 120.0]));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": a}));
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let a_at = points(&s, id).points[a].at;
    s.pointer(&PointerEvent::new(PointerKind::Down, a_at.x, a_at.y), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, a_at.x, a_at.y), v).unwrap();
    let before = points(&s, id);
    let at = Point::new(150.0, 165.0);
    s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
    run(&mut s, "paint.toggleActive", json!({}));
    s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y), v).unwrap();
    let after = points(&s, id);
    let new = before.points.len();
    assert_eq!(after.points.len(), new + 1, "the point is added on the pressed fill");
    assert_eq!(after.lines, vec![vec![a, new]], "the point joins the line from A on the pressed fill");
    assert_eq!(points(&s, id).points[b].at, before.points[b].at);
}

/// An Appearance row change between press and release keeps a held click on the art joined to the
/// point selected on the pressed row.
#[test]
fn a_row_change_before_release_keeps_a_held_add_on_the_press_row() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    let add = |s: &mut Session, at: [f64; 2]| -> usize { run(s, "paint.freeform.addPoint", json!({"at": at}))["index"].as_u64().unwrap() as usize };
    let (a, b) = (add(&mut s, [120.0, 120.0]), add(&mut s, [180.0, 120.0]));
    run(&mut s, "appearance.addFill", json!({}));
    let rows: Vec<usize> = node(&s, id).appearance.items.iter().enumerate().filter(|(_, item)| item.is_fill()).map(|(i, _)| i).collect();
    assert_eq!(rows.len(), 2);
    let (first, second) = (rows[0], rows[1]);
    run(&mut s, "appearance.setActiveItem", json!({"index": first}));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": a}));
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let a_at = node(&s, id).proxy_freeform(false, Some(first)).unwrap().0.points[a].at;
    s.pointer(&PointerEvent::new(PointerKind::Down, a_at.x, a_at.y), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, a_at.x, a_at.y), v).unwrap();
    let first_before = node(&s, id).proxy_freeform(false, Some(first)).unwrap().0;
    let second_before = node(&s, id).proxy_freeform(false, Some(second)).unwrap().0;
    let at = Point::new(150.0, 165.0);
    s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
    run(&mut s, "appearance.setActiveItem", json!({"index": second}));
    s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y), v).unwrap();
    let first_after = node(&s, id).proxy_freeform(false, Some(first)).unwrap().0;
    let second_after = node(&s, id).proxy_freeform(false, Some(second)).unwrap().0;
    let new = first_before.points.len();
    assert_eq!(first_after.points.len(), new + 1, "the point is added on the pressed row");
    assert_eq!(first_after.lines, vec![vec![a, new]], "the point joins the line from A on the pressed row");
    assert_eq!(second_after, second_before, "the other row is unchanged");
    assert_eq!(points(&s, id).points[b].at, first_before.points[b].at);

    // On type with two freeform runs, holding a click on the art while the Appearance row changes
    // to a stroke row still adds and joins the point on the pressed fill runs.
    use vectorcraft_doc::NodeKind;
    let mut s = session();
    let id = NodeId(run(&mut s, "text.create", json!({"x": 100, "y": 200, "text": "Free", "size": 40}))["id"].as_u64().unwrap());
    run(&mut s, "paint.editGradient", json!({"kind": "freeform"}));
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("the object is type") };
    let mut other = t.runs[0].clone();
    other.text = "form".into();
    t.runs.push(other);
    run(&mut s, "appearance.addStroke", json!({}));
    let stroke_row = node(&s, id).appearance.items.iter().position(|item| !item.is_fill()).expect("a stroke row");
    run(&mut s, "appearance.setActiveItem", json!({"index": null}));
    if !s.fill_active {
        run(&mut s, "paint.toggleActive", json!({}));
    }
    assert!(s.fill_active, "Fill is in front");
    run(&mut s, "paint.editGradient", json!({"kind": "freeform"}));
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    let ramps = |s: &Session| {
        let NodeKind::Text(t) = &node(s, id).kind else { panic!("the object is type") };
        [0, 1].map(|i| {
            let Paint::Gradient(g) = &t.runs[i].style.fill else { panic!("run {i} has a gradient") };
            g.freeform.clone().expect("placed freeform points")
        })
    };
    let stroke = |s: &Session| node(s, id).appearance.stroke().cloned();
    s.select_tool("gradient", v).unwrap();
    let find_art = |s: &Session| -> Point {
        let (shown, scale) = node(s, id).proxy_freeform(false, None).unwrap();
        let b = node(s, id).geometric_bounds().unwrap();
        let doc = &s.doc().unwrap().doc;
        let hit = |p: Point| {
            vectorcraft_doc::hit::hit_test(doc, p, vectorcraft_doc::hit::HitOptions { tol: 1.0, ..Default::default() }).is_some_and(|h| h.leaf == id)
        };
        for j in 0..15 {
            for i in 0..15 {
                let p = Point::new(b.x0 + b.width() * (0.04 + 0.92 * i as f64 / 14.0), b.y0 + b.height() * (0.04 + 0.92 * j as f64 / 14.0));
                if shown.nearest_on_lines(p).is_some_and(|h| h.distance <= 15.0) || !hit(p) {
                    continue;
                }
                let on_chip = shown.points.iter().any(|pt| {
                    let r = pt.spread as f64 * scale;
                    let handle = Point::new(pt.at.x + r.max(16.0), pt.at.y);
                    p.distance(pt.at) <= 8.0 || p.distance(handle) <= 8.0 || (r > 0.0 && (p.distance(pt.at) - r).abs() <= 6.0)
                });
                if !on_chip {
                    return p;
                }
            }
        }
        panic!("found no art click away from the points, rings and lines");
    };
    let click_at = |s: &mut Session, at: Point| {
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y), v).unwrap();
    };
    let first_art = find_art(&s);
    click_at(&mut s, first_art);
    let before = ramps(&s);
    let stroke_before = stroke(&s);
    assert_eq!(before[0].points.len(), before[1].points.len(), "the first art click adds a point to each run");
    let first_added = before[0].points.len() - 1;
    let second_art = find_art(&s);
    s.pointer(&PointerEvent::new(PointerKind::Down, second_art.x, second_art.y), v).unwrap();
    run(&mut s, "appearance.setActiveItem", json!({"index": stroke_row}));
    s.pointer(&PointerEvent::new(PointerKind::Up, second_art.x, second_art.y), v).unwrap();
    let after = ramps(&s);
    for (i, f) in after.iter().enumerate() {
        assert_eq!(f.points.len(), before[i].points.len() + 1, "run {i} gets the held point");
        let new = f.points.len() - 1;
        assert_eq!(f.lines, vec![vec![first_added, new]], "run {i} joins the held point to the selected point: {:?}", f.lines);
    }
    assert_eq!(stroke(&s), stroke_before, "the stroke row is unchanged");
}

/// With a stroke row active and Fill in front, a click on a joined neighbor and a drag out and
/// back in Points mode still select the fill point: the annotator shows the fill, not the active
/// Appearance row of the other kind.
#[test]
fn a_fill_point_is_selected_while_the_stroke_row_is_active() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let prepare = |mode: &str| -> (Session, NodeId) {
        let (mut s, id) = freeform_rect();
        run(&mut s, "paint.editGradient", json!({"mode": mode}));
        run(&mut s, "appearance.addStroke", json!({}));
        let stroke_row = node(&s, id).appearance.items.iter().position(|item| !item.is_fill()).expect("a stroke row");
        run(&mut s, "appearance.setActiveItem", json!({"index": stroke_row}));
        if !s.fill_active {
            run(&mut s, "paint.toggleActive", json!({}));
        }
        assert!(s.fill_active, "Fill is in front");
        // The active paint follows the front layer, so restore the freeform gradient to Fill.
        run(&mut s, "paint.editGradient", json!({"kind": "freeform"}));
        run(&mut s, "paint.editGradient", json!({"mode": mode}));
        (s, id)
    };
    let add = |s: &mut Session, at: [f64; 2]| -> usize {
        run(s, "paint.freeform.addPoint", json!({"at": at, "stroke": false}))["index"].as_u64().unwrap() as usize
    };
    let click = |s: &mut Session, v: ViewInfo, at: Point| {
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y), v).unwrap();
    };
    // A click on a joined neighbor while a line is open selects that neighbor.
    let (mut s, id) = prepare("lines");
    let (a, b) = (add(&mut s, [130.0, 130.0]), add(&mut s, [170.0, 130.0]));
    run(&mut s, "paint.freeform.addLine", json!({"points": [a, b], "stroke": false}));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": a}));
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let (a_at, b_at) = (points(&s, id).points[a].at, points(&s, id).points[b].at);
    click(&mut s, v, a_at);
    click(&mut s, v, b_at);
    assert_eq!(s.selected_freeform_point(), Some(b), "the joined neighbor is selected");
    // In Points mode, a point dragged out of the object and back is selected again on release.
    let (mut s, id) = prepare("points");
    let p = add(&mut s, [150.0, 150.0]);
    run(&mut s, "paint.freeform.selectPoint", json!({"index": p}));
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let at = points(&s, id).points[p].at;
    s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 400.0, 400.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, at.x, at.y), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y), v).unwrap();
    assert_eq!(s.selected_freeform_point(), Some(p), "the dragged-out-and-back point is selected again");
    // In Lines mode, two clicks on the art join the second new point to the first.
    let (mut s, id) = prepare("lines");
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let f = points(&s, id);
    let mut clicks = Vec::new();
    'grid: for j in 0..9 {
        for i in 0..9 {
            let p = Point::new(105.0 + 90.0 * i as f64 / 8.0, 105.0 + 90.0 * j as f64 / 8.0);
            if f.points.iter().any(|pt| pt.at.distance(p) <= 12.0) || clicks.iter().any(|q: &Point| q.distance(p) <= 15.0) {
                continue;
            }
            clicks.push(p);
            if clicks.len() == 2 {
                break 'grid;
            }
        }
    }
    assert_eq!(clicks.len(), 2, "found two art clicks");
    for at in &clicks {
        click(&mut s, v, *at);
    }
    let f = points(&s, id);
    let n = f.points.len();
    assert!(f.lines.iter().any(|l| l.as_slice() == [n - 2, n - 1]), "the second new point is joined to the first: {:?}", f.lines);
    // Two unjoined points clicked in Lines mode join and the clicked one is selected.
    let (mut s, id) = prepare("lines");
    let (a, b) = (add(&mut s, [130.0, 130.0]), add(&mut s, [170.0, 130.0]));
    let f = points(&s, id);
    assert!(f.lines.is_empty());
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let (a_at, b_at) = (f.points[a].at, f.points[b].at);
    click(&mut s, v, a_at);
    click(&mut s, v, b_at);
    assert_eq!(points(&s, id).lines, vec![vec![a, b]]);
    assert_eq!(s.selected_freeform_point(), Some(b), "the clicked point is selected after a join");
}

/// A command that selects a point on another line drops the active line, so the next click on the
/// art extends the selected point's line.
#[test]
fn a_command_selecting_a_point_on_another_line_ends_the_active_line() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    let add = |s: &mut Session, at: [f64; 2]| -> usize { run(s, "paint.freeform.addPoint", json!({"at": at}))["index"].as_u64().unwrap() as usize };
    let (a, b) = (add(&mut s, [120.0, 120.0]), add(&mut s, [130.0, 130.0]));
    let (c, d) = (add(&mut s, [180.0, 120.0]), add(&mut s, [170.0, 130.0]));
    run(&mut s, "paint.freeform.addLine", json!({"points": [a, b]}));
    run(&mut s, "paint.freeform.addLine", json!({"points": [d, c]}));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": a}));
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let a_at = points(&s, id).points[a].at;
    for (kind, x, y) in [(PointerKind::Down, a_at.x, a_at.y), (PointerKind::Up, a_at.x, a_at.y)] {
        s.pointer(&PointerEvent::new(kind, x, y), v).unwrap();
    }
    run(&mut s, "paint.freeform.selectPoint", json!({"index": c}));
    let new = points(&s, id).points.len();
    let at = Point::new(150.0, 160.0);
    for (kind, x, y) in [(PointerKind::Down, at.x, at.y), (PointerKind::Up, at.x, at.y)] {
        s.pointer(&PointerEvent::new(kind, x, y), v).unwrap();
    }
    assert_eq!(points(&s, id).lines, vec![vec![a, b], vec![d, c, new]], "the click extends D-C");
}

/// Deleting a point can leave the active line's index and points unchanged while replacing the
/// rest of the topology; the active line must be cleared so the selected point picks its line.
#[test]
fn an_outside_point_delete_clears_an_active_line_when_the_topology_changes() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    let added = run(&mut s, "paint.freeform.addPoint", json!({"at": [170.0, 150.0]}))["index"].as_u64().unwrap() as usize;
    assert_eq!(added, 4);
    run(&mut s, "paint.freeform.addLine", json!({"points": [0, 4]}));
    run(&mut s, "paint.freeform.addLine", json!({"points": [1, 2]}));
    run(&mut s, "paint.freeform.addLine", json!({"points": [2, 3]}));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": 2}));
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let active_at = points(&s, id).points[2].at;
    s.pointer(&PointerEvent::new(PointerKind::Down, active_at.x, active_at.y), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, active_at.x, active_at.y), v).unwrap();
    assert_eq!(points(&s, id).lines, vec![vec![0, 4], vec![1, 2], vec![2, 3]]);

    run(&mut s, "paint.freeform.deletePoint", json!({"index": 0}));
    assert_eq!(points(&s, id).lines, vec![vec![0, 1], vec![1, 2]]);
    assert_eq!(s.selected_freeform_point(), Some(1));

    let at = Point::new(150.0, 160.0);
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, at.x, at.y), v).unwrap();
    }
    let new = points(&s, id).points.len() - 1;
    assert_eq!(points(&s, id).lines, vec![vec![0, 1, new], vec![1, 2]], "the click extends the remapped [0, 1] line");
}

/// A committed point-to-point join records the resulting full topology before an outside delete
/// can renumber a different line to the same active index and points.
#[test]
fn a_committed_join_clears_its_active_line_after_an_outside_point_delete() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    let add = |s: &mut Session, at: [f64; 2]| -> usize { run(s, "paint.freeform.addPoint", json!({"at": at}))["index"].as_u64().unwrap() as usize };
    add(&mut s, [140.0, 160.0]);
    add(&mut s, [160.0, 160.0]);
    run(&mut s, "paint.freeform.addLine", json!({"points": [0, 5]}));
    run(&mut s, "paint.freeform.addLine", json!({"points": [1, 2]}));
    run(&mut s, "paint.freeform.addLine", json!({"points": [2, 3, 4]}));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": 2}));
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let click = |s: &mut Session, at: Point| {
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y), v).unwrap();
    };
    let (point2, point3) = (points(&s, id).points[2].at, points(&s, id).points[3].at);
    click(&mut s, point2);
    click(&mut s, point3);
    assert_eq!(points(&s, id).lines, vec![vec![0, 5], vec![1, 2, 3], vec![2, 3, 4]]);
    assert!(s.in_interaction(), "the join waits through the double-click window");
    s.tool_tick(0.1, v).unwrap(); // The first host tick may include time from before release.
    s.tool_tick(0.3, v).unwrap();
    assert!(!s.in_interaction(), "the join is committed after the double-click window");

    run(&mut s, "paint.freeform.deletePoint", json!({"index": 0}));
    assert_eq!(points(&s, id).lines, vec![vec![0, 1, 2], vec![1, 2, 3]]);
    assert_eq!(s.selected_freeform_point(), Some(2));
    let at = Point::new(155.0, 140.0);
    click(&mut s, at);
    let new = points(&s, id).points.len() - 1;
    assert_eq!(points(&s, id).lines, vec![vec![0, 1, 2, new], vec![1, 2, 3]], "the click extends the remapped [0, 1, 2] line");
}

/// A point double-click cancels the join from its first release and closes the open line without
/// adding an undo step.
#[test]
fn double_clicking_a_point_does_not_join_it_to_the_open_line() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    let f = points(&s, id);
    let (a, b) = (f.points[0].at, f.points[1].at);
    run(&mut s, "paint.freeform.selectPoint", json!({"index": 0}));
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let click = |s: &mut Session, at: Point| {
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y), v).unwrap();
    };
    click(&mut s, a);
    let before = (points(&s, id).lines, s.doc().unwrap().history.undo.len());
    click(&mut s, b);
    click(&mut s, b);
    s.pointer(&PointerEvent::new(PointerKind::DoubleClick, b.x, b.y), v).unwrap();
    assert_eq!((points(&s, id).lines, s.doc().unwrap().history.undo.len()), before);
}

/// A saved addPoint step with `line: true` and no selected point keeps its old unjoined result.
#[test]
fn a_saved_joined_point_adds_unjoined_when_no_point_is_selected() {
    let (mut s, id) = freeform_rect();
    let from = run(&mut s, "paint.freeform.addPoint", json!({"at": [125.0, 125.0]}))["index"].as_u64().unwrap() as usize;
    run(&mut s, "paint.freeform.selectPoint", json!({"index": from}));
    run(&mut s, "paint.freeform.addPoint", json!({"at": [175.0, 175.0], "line": true}));
    let (command, params) = s.journal.last().unwrap().clone();
    assert_eq!(command, "paint.freeform.addPoint");
    run(&mut s, "paint.freeform.selectPoint", json!({"index": null}));
    let before = points(&s, id);
    let added = s.replay(&command, &params).unwrap()["index"].as_u64().unwrap() as usize;
    let after = points(&s, id);
    assert_eq!(after.lines, before.lines);
    assert_eq!(after.points.len(), before.points.len() + 1);
    assert_eq!(s.selected_freeform_point(), Some(added));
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
        not_a_switch("paint.freeform.connectPoints", json!({"from": 0, "to": 1, "stroke": "false"}), "stroke"),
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
            ("paint.freeform.connectPoints", json!({"from": 0, "to": 1})),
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
        ("paint.freeform.connectPoints", json!({"from": 1, "to": 2})),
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
        ("paint.freeform.connectPoints", json!({"from": past(1), "to": 0})),
        ("paint.freeform.connectPoints", json!({"from": 0, "to": past(1)})),
        ("paint.freeform.connectPoints", json!({"from": 0, "to": 1, "line": past(0)})),
        ("paint.freeform.addPoint", json!({"at": [150.0, 150.0], "line": true, "lineIndex": past(0)})),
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

/// An outside colour change during a begun point drag keeps the gesture, so the release commits
/// the move as its own step after the colour command.
#[test]
fn a_color_change_during_a_point_drag_keeps_the_move_as_its_own_step() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    for real_time in [true, false] {
        let (mut s, id) = freeform_rect();
        s.prefs.real_time_drawing = real_time;
        run(&mut s, "paint.editGradient", json!({"mode": "points"}));
        let p = run(&mut s, "paint.freeform.addPoint", json!({"at": [150.0, 150.0]}))["index"].as_u64().unwrap() as usize;
        run(&mut s, "paint.freeform.selectPoint", json!({"index": p}));
        let before = points(&s, id);
        let at = before.points[p].at;
        let old = before.points[p].color.to_hex();
        let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
        s.select_tool("gradient", v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, at.x + 10.0, at.y + 5.0), v).unwrap();
        assert!(s.in_interaction(), "{real_time}: the point drag is open");
        run(&mut s, "paint.freeform.setPoint", json!({"index": p, "color": "#00ff00"}));
        s.pointer(&PointerEvent::new(PointerKind::Up, at.x + 10.0, at.y + 5.0), v).unwrap();
        assert!(!s.in_interaction(), "{real_time}: the drag is committed");
        let moved = points(&s, id);
        assert!(close(moved.points[p].at, Point::new(at.x + 10.0, at.y + 5.0)), "{real_time}: the point moved");
        assert_eq!(moved.points[p].color.to_hex(), "#00ff00", "{real_time}: the colour is kept");
        run(&mut s, "edit.undo", json!({}));
        let undone_move = points(&s, id);
        assert_eq!(undone_move.points[p].at, before.points[p].at, "{real_time}: Undo takes back the move");
        assert_eq!(undone_move.points[p].color.to_hex(), "#00ff00", "{real_time}: the colour stays");
        run(&mut s, "edit.undo", json!({}));
        let undone_color = points(&s, id);
        assert_eq!(undone_color.points[p].at, before.points[p].at, "{real_time}: the point stays put");
        assert_eq!(undone_color.points[p].color.to_hex(), old, "{real_time}: Undo then takes back the colour");
    }
}

/// Deselecting during a begun point drag ends the drag cleanly: no interaction stays open after the
/// release.
#[test]
fn a_deselect_during_a_point_drag_leaves_no_interaction_open() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    for real_time in [true, false] {
        let (mut s, id) = freeform_rect();
        s.prefs.real_time_drawing = real_time;
        run(&mut s, "paint.editGradient", json!({"mode": "points"}));
        let p = run(&mut s, "paint.freeform.addPoint", json!({"at": [150.0, 150.0]}))["index"].as_u64().unwrap() as usize;
        run(&mut s, "paint.freeform.selectPoint", json!({"index": p}));
        let at = points(&s, id).points[p].at;
        let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
        s.select_tool("gradient", v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, at.x + 10.0, at.y + 5.0), v).unwrap();
        assert!(s.in_interaction(), "{real_time}: the point drag is open");
        run(&mut s, "select.none", json!({}));
        s.pointer(&PointerEvent::new(PointerKind::Up, at.x + 10.0, at.y + 5.0), v).unwrap();
        assert!(!s.in_interaction(), "{real_time}: no interaction is open after the release");
    }
}

/// A Cmd/Ctrl drag right after a joining click commits the join before the lent Selection tool
/// previews from the document, so the line stays and Undo takes back the move and the join one at
/// a time.
#[test]
fn a_cmd_drag_after_a_joining_click_keeps_the_join() {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind};
    let (mut s, id) = freeform_rect();
    run(&mut s, "paint.editGradient", json!({"mode": "lines"}));
    let add = |s: &mut Session, at: [f64; 2]| -> usize { run(s, "paint.freeform.addPoint", json!({"at": at}))["index"].as_u64().unwrap() as usize };
    let (a, b) = (add(&mut s, [120.0, 120.0]), add(&mut s, [180.0, 120.0]));
    run(&mut s, "paint.freeform.selectPoint", json!({"index": a}));
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("gradient", v).unwrap();
    let click = |s: &mut Session, at: Point| {
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y), v).unwrap();
    };
    let (a_at, b_at) = (points(&s, id).points[a].at, points(&s, id).points[b].at);
    click(&mut s, a_at);
    click(&mut s, b_at);
    assert_eq!(points(&s, id).lines, vec![vec![a, b]]);
    assert!(s.in_interaction(), "the join is held open after the click");
    let joined = points(&s, id);
    let cmd = Mods { cmd: true, ..Mods::default() };
    s.pointer(&PointerEvent::new(PointerKind::Down, b_at.x, b_at.y).with_mods(cmd), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, b_at.x + 10.0, b_at.y).with_mods(cmd), v).unwrap();
    assert!(s.in_interaction(), "the lent Selection tool drags the art");
    s.pointer(&PointerEvent::new(PointerKind::Up, b_at.x + 10.0, b_at.y).with_mods(cmd), v).unwrap();
    assert!(!s.in_interaction(), "the drag and the join are committed");
    let moved = points(&s, id);
    assert_eq!(moved.lines, vec![vec![a, b]], "the join stays after the Cmd drag");
    assert!(close(moved.points[b].at, Point::new(b_at.x + 10.0, b_at.y)), "the drag moves the point with the object");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(points(&s, id), joined, "Undo takes back the move and keeps the join");
    run(&mut s, "edit.undo", json!({}));
    assert!(points(&s, id).lines.is_empty(), "Undo then takes back the join");
}

/// Two points at one place: the active line is found by its neighbor's place in each run.
#[test]
fn lines_mode_extends_the_active_line_through_a_shared_place_in_each_run() {
    use vectorcraft_doc::NodeKind;
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut s = session();
    let id = NodeId(run(&mut s, "text.create", json!({"x": 100, "y": 200, "text": "Free", "size": 40}))["id"].as_u64().unwrap());
    run(&mut s, "paint.editGradient", json!({"kind": "freeform"}));
    let b = node(&s, id).geometric_bounds().unwrap();
    // Points 0 and 1 share a place.
    let ats: Vec<Point> = [(0.25, 0.3), (0.25, 0.3), (0.75, 0.3), (0.25, 0.7), (0.75, 0.7)]
        .into_iter()
        .map(|(fx, fy)| Point::new(b.x0 + b.width() * fx, b.y0 + b.height() * fy))
        .collect();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("the object is type") };
    let xf = t.xf;
    let mut other = t.runs[0].clone();
    other.text = "form".into();
    t.runs.push(other);
    for run in &mut t.runs {
        let Paint::Gradient(g) = &mut run.style.fill else { panic!("the type has a gradient") };
        let points =
            ats.iter().map(|at| FreeformPoint { spread: 0.2, ..FreeformPoint::new(xf.inverse() * *at, Color::rgb(1.0, 0.0, 0.0)) }).collect();
        g.freeform = Some(Freeform { points, lines: vec![vec![3, 2], vec![1, 2]], mode: FreeformMode::Lines, ..Default::default() });
    }
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let shown = node(&s, id).proxy_freeform(false, None).unwrap().0;
    // The shared place picks point 1, the top one; then point 2 on its line, then point 4.
    for i in [1, 2, 4] {
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, shown.points[i].at.x, shown.points[i].at.y), v).unwrap();
        }
    }
    let NodeKind::Text(t) = &node(&s, id).kind else { panic!("the object is type") };
    for (i, run) in t.runs.iter().enumerate() {
        let Paint::Gradient(g) = &run.style.fill else { panic!("run {i} has a gradient") };
        let lines = &g.freeform.as_ref().expect("freeform points").lines;
        assert_eq!(*lines, vec![vec![3, 2], vec![1, 2, 4]], "run {i} extends the active line");
    }
}
