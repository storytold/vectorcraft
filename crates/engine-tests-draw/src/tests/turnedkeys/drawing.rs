//! Art drawn into a blend key that the blend turns, with the group that is the key isolated: the
//! canvas shows it where it was drawn, and the rest of the key stays in place.

use vectorcraft_doc::GraphicStyle;
use vectorcraft_tools::addons::box3d::CustomShape;

use super::*;

/// Isolates the group of [`small_square_in_a_turned_key`]: its stored (x, y) is drawn at
/// (500 − y, x). Returns the group and its small square.
fn isolated_turned_key(s: &mut Session) -> (NodeId, NodeId) {
    let small = small_square_in_a_turned_key(s, 0.0, false);
    let key = s.doc().unwrap().doc.parent_of(small).unwrap();
    s.execute("object.isolate", &json!({"id": key.0})).unwrap();
    (key, small)
}

/// Object `id` as the canvas shows it.
fn shown(s: &Session, id: NodeId) -> Node {
    drawn_object(&s.doc().unwrap().doc, id).unwrap().into_owned()
}

/// The anchors and handles of every path in `n`, and where its type starts and which way it runs.
fn points(n: &Node) -> Vec<Point> {
    let mut at = vec![];
    n.walk(&mut |n| match &n.kind {
        NodeKind::Path { path, .. } => at.extend(path.anchors().flat_map(|(_, _, a)| [a.p, a.h_in, a.h_out])),
        NodeKind::Text(t) => at.extend([Point::ORIGIN, Point::new(10.0, 0.0), Point::new(0.0, 10.0)].map(|p| t.xf * p)),
        _ => {}
    });
    at
}

/// The commands of the drawing tools put new art in a turned key where they put it in a layer, in
/// one undo step.
#[test]
fn art_drawn_in_a_turned_key_lands_where_it_is_drawn() {
    for (command, params) in [
        ("shape.rectangle", json!({"x": 300, "y": 100, "width": 60, "height": 20})),
        ("shape.line", json!({"x1": 100, "y1": 120, "x2": 180, "y2": 150})),
        ("shape.circleThroughPoints", json!({"points": [[100, 100], [140, 120]]})),
        ("shape.threePointArc", json!({"start": [100, 100], "end": [160, 100], "through": [130, 120]})),
        ("path.create", json!({"anchors": [{"x": 100, "y": 100, "out": [130, 90]}, {"x": 180, "y": 140, "in": [170, 110]}]})),
        ("path.freehand", json!({"points": [[100, 100], [120, 110], [140, 105], [170, 130]]})),
        ("path.curvature", json!({"points": [[100, 100], [140, 120], [180, 100]]})),
        ("text.create", json!({"x": 200, "y": 300, "text": "Ab", "size": 12})),
        ("shape.rectangularGrid", json!({"x": 100, "y": 120, "width": 90, "height": 40, "rows": 1, "columns": 2})),
        ("shape.flare", json!({"cx": 200, "cy": 200, "diameter": 20, "pathLength": 40, "rings": 2, "rays": 3, "seed": 7})),
        ("addon.pathtools.shape.create", json!({"center": [160, 140], "kind": "arrow", "width": 80, "height": 40})),
        ("addon.shapes.ellipse", json!({"x": 100, "y": 100, "width": 60, "height": 30, "startAngle": 0, "endAngle": 90, "arcMode": "pie"})),
        ("addon.shapes.box3d", json!({"x": 100, "y": 120, "width": 60, "height": 40})),
        ("perspective.draw", json!({"command": "shape.rectangle", "params": {"x": 300, "y": 320, "width": 50, "height": 80}})),
    ] {
        let mut s = session();
        let plain = id_of(&s.execute(command, &params).unwrap());
        let want = points(&stored(&s, plain));
        assert!(!want.is_empty(), "{command}");
        let mut s = session();
        let (key, small) = isolated_turned_key(&mut s);
        let (rest, steps) = (drawn(&s, small), undo_steps(&s));
        let id = id_of(&s.execute(command, &params).unwrap());
        assert_eq!(s.doc().unwrap().doc.parent_of(id), Some(key), "{command}");
        assert_at(&points(&shown(&s, id)), &want, command);
        assert_at(&drawn(&s, small), &rest, command);
        assert_eq!(undo_steps(&s), steps + 1, "{command}");
        if command.starts_with("addon.shapes.") {
            assert!(CustomShape::read(&stored(&s, id)).is_some(), "{command} keeps its numbers");
        }
    }
}

/// The numbers that making a parametric shape in a turned key replies with are the ones it takes back:
/// set again, they leave the shape where it is.
#[test]
fn a_parametric_shape_made_in_a_turned_key_replies_with_its_stored_numbers() {
    let mut s = session();
    isolated_turned_key(&mut s);
    let made = s.execute("addon.pathtools.shape.create", &json!({"center": [160, 140], "kind": "arrow", "width": 80, "height": 40})).unwrap();
    let id = id_of(&made);
    let at = points(&shown(&s, id));
    let mut same = made["shape"].clone();
    same["id"] = json!(id.0);
    s.execute("addon.pathtools.shape.set", &same).unwrap();
    assert_at(&points(&shown(&s, id)), &at, "the shape set to its own numbers");
}

/// New art that makes the key larger lands where it is drawn, and the key's other art stays there.
#[test]
fn art_drawn_past_the_edge_of_a_turned_key_leaves_the_key_in_place() {
    let mut s = session();
    let (_, small) = isolated_turned_key(&mut s);
    let rest = drawn(&s, small);
    let id = rect(&mut s, (250.0, 490.0), (20.0, 60.0));
    let want = [Point::new(240.0, 460.0), Point::new(260.0, 460.0), Point::new(260.0, 520.0), Point::new(240.0, 520.0)];
    assert_at(&drawn(&s, id), &want, "the new art");
    assert_at(&drawn(&s, small), &rest, "the rest of the key");
}

/// Draw Behind an object of a turned key, and Draw Inside one or inside the key itself, put the new
/// art where it is drawn.
#[test]
fn art_drawn_behind_and_inside_the_art_of_a_turned_key_lands_where_it_is_drawn() {
    let want = [Point::new(240.0, 262.0), Point::new(256.0, 262.0), Point::new(256.0, 270.0), Point::new(240.0, 270.0)];
    for (mode, inside_the_key) in [("behind", true), ("inside", true), ("inside", false)] {
        let mut s = session();
        let target = if inside_the_key { small_square_in_a_turned_key(&mut s, 0.0, false) } else { quarter_turned_bar(&mut s) };
        let holder = s.doc().unwrap().doc.parent_of(target);
        let at = drawn(&s, target);
        s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
        s.execute("view.drawMode", &json!({"mode": mode})).unwrap();
        let id = rect(&mut s, (248.0, 266.0), (16.0, 8.0));
        let why = format!("{mode}, in the key: {inside_the_key}");
        assert_at(&drawn(&s, id), &want, &why);
        assert_at(&drawn(&s, target), &at, &why);
        let doc = &s.doc().unwrap().doc;
        assert_eq!(doc.parent_of(id), doc.parent_of(target), "{why}");
        assert_eq!(doc.parent_of(id) == holder, mode == "behind", "{why}");
    }
}

/// A `parent` named in the params takes coordinates of its stored contents.
#[test]
fn art_sent_to_a_named_turned_key_is_stored_at_its_coordinates() {
    for (command, mut params, first) in [
        ("shape.rectangle", json!({"x": 300, "y": 100, "width": 60, "height": 20}), Point::new(300.0, 100.0)),
        ("text.create", json!({"x": 200, "y": 300, "text": "Ab", "size": 12}), Point::new(200.0, 300.0)),
    ] {
        let mut s = session();
        let (key, _) = isolated_turned_key(&mut s);
        params["parent"] = json!(key.0);
        let id = id_of(&s.execute(command, &params).unwrap());
        assert_at(&points(&stored(&s, id))[..1], &[first], command);
    }
}

/// A placed gradient of a graphic style runs down new art as the canvas shows it.
#[test]
fn a_styles_gradient_runs_along_the_canvas_on_art_drawn_in_a_turned_key() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 600, "y": 0, "width": 100, "height": 80})).unwrap();
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    s.execute("paint.setFill", &json!({"gradient": {"stops": stops, "start": [650, 0], "end": [650, 80]}})).unwrap();
    s.execute("graphicStyle.new", &json!({"name": "Vertical"})).unwrap();
    let style = s.doc().unwrap().doc.graphic_styles.iter().find(|g| g.name == "Vertical").unwrap().clone();
    assert!(style.unit_box && style.appearance.has_placed_gradient());
    isolated_turned_key(&mut s);
    for (command, params) in [
        ("shape.rectangle", json!({"x": 100, "y": 300, "width": 30, "height": 60})),
        ("text.create", json!({"x": 200, "y": 200, "text": "a", "size": 12, "area": {"width": 100, "height": 20}})),
    ] {
        s.execute("select.none", &json!({})).unwrap();
        s.execute("graphicStyle.apply", &json!({"name": "Vertical"})).unwrap();
        let id = id_of(&s.execute(command, &params).unwrap());
        let n = shown(&s, id);
        let b = n.geometric_bounds().unwrap();
        let mut placed = style.appearance.clone();
        placed.rebase_gradients(GraphicStyle::UNIT_BOX, b);
        assert!(n.appearance.approx_eq(&placed), "{command}: {:?}, not {placed:?}", n.appearance);
    }
}

/// The circle through the selected anchors of a turned key goes through the points where the canvas
/// marks them.
#[test]
fn a_circle_through_selected_anchors_of_a_turned_key_goes_through_where_they_are_drawn() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    pick(&mut s, &[(bar, &[1, 2])]);
    // The stored right edge of the bar is drawn as its bottom one, (240, 280)–(260, 280).
    let v = s.execute("shape.circleThroughPoints", &json!({})).unwrap();
    let [cx, cy, radius] = [&v["cx"], &v["cy"], &v["radius"]].map(|n| n.as_f64().unwrap());
    assert!((cx - 250.0).abs() < 1e-6 && (cy - 280.0).abs() < 1e-6 && (radius - 10.0).abs() < 1e-6, "{v}");
}

/// A curvature circle drawn while a turned key is isolated lies on the path it was measured on: one
/// in the key where it is stored, or with `drawn` where the canvas shows it, and one outside the
/// blend.
#[test]
fn a_curvature_circle_drawn_in_a_turned_key_stays_on_its_path() {
    let oval = json!({"x": 210, "y": 200, "width": 80, "height": 60});
    for (in_key, on_canvas) in [(true, false), (true, true), (false, false)] {
        let mut s = session();
        let outside = id_of(&s.execute("shape.ellipse", &oval).unwrap());
        let (key, _) = isolated_turned_key(&mut s);
        let mut inside = oval.clone();
        inside["parent"] = json!(key.0);
        let id = if in_key { id_of(&s.execute("shape.ellipse", &inside).unwrap()) } else { outside };
        let v = s.execute("shape.curvatureCircle", &json!({"id": id.0, "segment": 0, "t": 0, "drawn": on_canvas})).unwrap();
        let place = |id: NodeId| if in_key && !on_canvas { stored(&s, id) } else { shown(&s, id) };
        let touch = place(id).path_data().unwrap().subpaths[0].anchors[0].p;
        let center = place(id_of(&v)).geometric_bounds().unwrap().center();
        let why = format!("in the key: {in_key}, drawn: {on_canvas}");
        assert_at(&[center], &[Point::new(v["cx"].as_f64().unwrap(), v["cy"].as_f64().unwrap())], &why);
        let radius = v["radius"].as_f64().unwrap();
        assert!((center.distance(touch) - radius).abs() < 1e-6, "{why}: the circle around {center:?} misses {touch:?}");
    }
}

/// While new objects are aligned to the pixel grid, a rectangle drawn in a turned key snaps where it
/// is stored, also as a reversed path. The key's center is 0.3 pt off the grid.
#[test]
fn a_reversed_shape_drawn_in_a_turned_key_snaps_where_the_plain_one_does() {
    let mut s = session();
    let small = small_square_in_a_turned_key(&mut s, 0.3, false);
    let key = s.doc().unwrap().doc.parent_of(small).unwrap();
    s.execute("object.isolate", &json!({"id": key.0})).unwrap();
    s.execute("document.setup", &json!({"alignNewObjectsToPixelGrid": true})).unwrap();
    for reversed in [false, true] {
        let square = json!({"x": 100.1, "y": 100.1, "width": 30, "height": 30, "reversed": reversed});
        let id = id_of(&s.execute("shape.rectangle", &square).unwrap());
        let b = stored(&s, id).geometric_bounds().unwrap();
        // The canvas x of 100.1 is stored as the y of 400.2, and a 1 pt stroke goes to half points.
        assert_at(&[b.origin(), Point::new(b.x1, b.y1)], &[Point::new(100.5, 370.5), Point::new(130.5, 400.5)], &format!("reversed: {reversed}"));
    }
}

/// Each click of the Curvature tool replaces the path being drawn: in a turned key its points stay
/// where they were clicked.
#[test]
fn curvature_tool_clicks_in_a_turned_key_keep_the_points_where_they_are() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut s = session();
    let (key, _) = isolated_turned_key(&mut s);
    let v = ViewInfo { smart_guides: false, snap_to_point: false, ..ViewInfo::default() };
    s.select_tool("curvature", v).unwrap();
    let clicks = [Point::new(120.0, 130.0), Point::new(160.0, 170.0), Point::new(210.0, 120.0)];
    for (i, p) in clicks.iter().enumerate() {
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, p.x, p.y), v).unwrap();
        }
        let id = s.doc().unwrap().selection.objects[0];
        assert_eq!(s.doc().unwrap().doc.parent_of(id), Some(key));
        assert_at(&drawn(&s, id), &clicks[..=i], "the points clicked");
    }
    // After Undo the next click goes on from the points left.
    s.execute("edit.undo", &json!({})).unwrap();
    let next = Point::new(190.0, 200.0);
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, next.x, next.y), v).unwrap();
    }
    let id = s.doc().unwrap().selection.objects[0];
    assert_at(&drawn(&s, id), &[clicks[0], clicks[1], next], "the points left and the one clicked");
}
