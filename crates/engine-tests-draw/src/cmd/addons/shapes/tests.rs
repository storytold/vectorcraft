use craft_geom::{Affine, PathData, Point, Rect, SubPath, shapes};
use serde_json::json;
use vectorcraft_doc::{LiveShape, NodeId, NodeKind};
use vectorcraft_tools::addons::box3d::CustomShape;

use crate::Session;

include!("../../../../../engine/src/tests/support/cmd/addons/shapes/tests.rs");

#[test]
fn default_shapes_do_not_alter_standard_documents() {
    let mut s = new_session();

    // Default rectangle: standard LiveShape::Rectangle, no vc-shape-tools attribute.
    let rect_id =
        NodeId(s.execute("shape.rectangle", &json!({"x": 10.0, "y": 20.0, "width": 100.0, "height": 50.0})).unwrap()["id"].as_u64().unwrap());
    let n = s.doc().unwrap().doc.node(rect_id).unwrap();
    assert!(n.extras().attrs.is_none());
    let NodeKind::Path { path, live: Some(live), .. } = &n.kind else { panic!("expected live path") };
    assert_eq!(
        **live,
        LiveShape::Rectangle {
            w: 100.0,
            h: 50.0,
            radii: [0.0; 4],
            kinds: Default::default(),
            radii_relative: false,
            xf: Affine::translate((10.0, 20.0))
        }
    );
    assert_eq!(path, &shapes::rectangle(Rect::new(10.0, 20.0, 110.0, 70.0)));

    // Default ellipse: standard LiveShape::Ellipse, no vc-shape-tools attribute.
    let ell_id = NodeId(s.execute("shape.ellipse", &json!({"x": 0.0, "y": 0.0, "width": 80.0, "height": 60.0})).unwrap()["id"].as_u64().unwrap());
    let n = s.doc().unwrap().doc.node(ell_id).unwrap();
    assert!(n.extras().attrs.is_none());
    let NodeKind::Path { path, live: Some(live), .. } = &n.kind else { panic!("expected live path") };
    assert_eq!(**live, LiveShape::Ellipse { w: 80.0, h: 60.0, pie: (0.0, 360.0), xf: Affine::IDENTITY, anchors: 4 });
    assert_eq!(path, &shapes::ellipse(Rect::new(0.0, 0.0, 80.0, 60.0)));
}

#[test]
fn addon_shapes_commands_and_format_roundtrip_preserve_paths() {
    let mut s = new_session();

    // Create customizable shapes through addon.shapes.* commands.
    let box_id = NodeId(
        s.execute(
            "addon.shapes.box3d",
            &json!({"x": 10.0, "y": 10.0, "width": 100.0, "height": 80.0, "angleX": 30.0, "angleY": 35.0, "angleZ": 0.0}),
        )
        .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    let n = s.doc().unwrap().doc.node(box_id).unwrap();
    let NodeKind::Path { path, .. } = &n.kind else { panic!("expected path") };
    assert_eq!(path.subpaths.len(), 3);
    assert!(
        matches!(CustomShape::read(n), Some(CustomShape::Box3d { angle_x, angle_y, .. }) if (angle_x - 30.0).abs() < 1e-6 && (angle_y - 35.0).abs() < 1e-6)
    );

    s.execute("addon.shapes.configure", &json!({"angleX": 45.0, "parallelX": true})).unwrap();
    let n = s.doc().unwrap().doc.node(box_id).unwrap();
    assert!(matches!(CustomShape::read(n), Some(CustomShape::Box3d { angle_x, parallel_x: true, .. }) if (angle_x - 45.0).abs() < 1e-6));

    let ell_id = NodeId(
        s.execute(
            "addon.shapes.ellipse",
            &json!({"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0, "arcMode": "arc", "startAngle": 30.0, "endAngle": 210.0}),
        )
        .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    let n = s.doc().unwrap().doc.node(ell_id).unwrap();
    let NodeKind::Path { path, .. } = &n.kind else { panic!("expected path") };
    assert!(!path.subpaths[0].closed);

    s.execute("addon.shapes.configure", &json!({"arcMode": "chord"})).unwrap();
    let n = s.doc().unwrap().doc.node(ell_id).unwrap();
    let NodeKind::Path { path, .. } = &n.kind else { panic!("expected path") };
    assert!(path.subpaths[0].closed);

    let rect_id = NodeId(
        s.execute("addon.shapes.rectangle", &json!({"x": 0.0, "y": 0.0, "width": 100.0, "height": 80.0, "radii": [10.0, 20.0, 5.0, 0.0], "arcMode": "pie", "startAngle": 0.0, "endAngle": 180.0}))
            .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    let n = s.doc().unwrap().doc.node(rect_id).unwrap();
    assert!(
        matches!(CustomShape::read(n), Some(CustomShape::Rectangle { radii, arc_mode: shapes::EllipseMode::Slice, .. }) if radii == [10.0, 20.0, 5.0, 0.0])
    );

    let poly_id = NodeId(
        s.execute("addon.shapes.polygon", &json!({"cx": 50.0, "cy": 50.0, "radius": 40.0, "sides": 5, "rounded": 0.25, "randomized": 0.1})).unwrap()
            ["id"]
            .as_u64()
            .unwrap(),
    );
    s.execute("addon.shapes.configure", &json!({"isStar": true, "spokeRatio": 0.4})).unwrap();
    let n = s.doc().unwrap().doc.node(poly_id).unwrap();
    assert!(
        matches!(CustomShape::read(n), Some(CustomShape::Polygon { spoke_ratio: Some(sr), rounded, .. }) if (sr - 0.4).abs() < 1e-6 && (rounded - 0.25).abs() < 1e-6)
    );

    let spiral_id = NodeId(
        s.execute("addon.shapes.spiral", &json!({"cx": 60.0, "cy": 60.0, "radius": 45.0, "turns": 4.0, "divergence": 1.4, "innerRadius": 0.2}))
            .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    let n = s.doc().unwrap().doc.node(spiral_id).unwrap();
    assert!(
        matches!(CustomShape::read(n), Some(CustomShape::Spiral { turns, divergence, .. }) if (turns - 4.0).abs() < 1e-6 && (divergence - 1.4).abs() < 1e-6)
    );

    // Verify that saving and reopening a document containing add-on shapes preserves both the
    // baked PathData/LiveShape (for a build that ignores the add-on attribute) and the stored
    // extras attribute across a save/load roundtrip.
    let doc_before = s.doc().unwrap().doc.clone();
    let bytes = vectorcraft_format::save(&doc_before, false);
    let doc_after = vectorcraft_format::load(&bytes).unwrap();
    let re_saved = vectorcraft_format::save(&doc_after, false);
    assert_eq!(bytes, re_saved);
    for id in [box_id, ell_id, rect_id, poly_id, spiral_id] {
        let a = doc_before.node(id).unwrap();
        let b = doc_after.node(id).unwrap();
        assert_eq!(a.kind, b.kind);
        assert_eq!(CustomShape::read(a), CustomShape::read(b));
    }
}

fn path_of(s: &Session, id: NodeId) -> PathData {
    let n = s.doc().unwrap().doc.node(id).unwrap();
    let NodeKind::Path { path, .. } = &n.kind else { panic!("expected path") };
    path.clone()
}

/// Asserts that a 3D box draws one to three closed four-corner faces, each wound clockwise on
/// screen (positive signed area), whose areas add up to the area of the box's outline (its convex
/// hull). A face turned away from the viewer and drawn reversed lies over the faces in front of it,
/// so the faces' areas add up to more than the outline. `three` asks for exactly three faces. In
/// perspective the viewer is close to the box, so a face turned only slightly toward the viewer
/// (the top and back faces at X 30, Y 105) is out of sight, and the box can show a single face.
fn assert_visible_faces(path: &PathData, three: bool, what: &str) {
    let count = path.subpaths.len();
    assert!((1..=3).contains(&count), "{what}: {count} faces");
    if three {
        assert_eq!(count, 3, "{what}: {count} faces");
    }
    for sp in &path.subpaths {
        assert!(sp.closed && sp.anchors.len() == 4, "{what}: a face is not a closed four-corner shape");
        assert!(sp.signed_area() > 0.0, "{what}: a face is wound away from the viewer ({})", sp.signed_area());
    }
    let mut pts: Vec<Point> = path.subpaths.iter().flat_map(|sp| sp.anchors.iter().map(|a| a.p)).collect();
    pts.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    let mut hull: Vec<Point> = Vec::new();
    for pass in 0..2 {
        let start = hull.len();
        let ordered: Vec<Point> = if pass == 0 { pts.clone() } else { pts.iter().rev().copied().collect() };
        for p in ordered {
            while hull.len() >= start + 2 && (hull[hull.len() - 1] - hull[hull.len() - 2]).cross(p - hull[hull.len() - 2]) <= 0.0 {
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
    }
    let outline = SubPath::polyline(&hull, true).signed_area().abs();
    let faces: f64 = path.subpaths.iter().map(|sp| sp.signed_area()).sum();
    assert!(outline > 0.0, "{what}: the outline has no area");
    assert!((faces - outline).abs() < 1e-6 * outline, "{what}: the faces cover {faces}, the outline {outline}");
}

/// A 3D box turned past 90 degrees on Y draws no face turned away from the viewer, when it is
/// drawn there and when an existing box is turned there, with the command's default projection, in
/// perspective and in parallel projection.
#[test]
fn a_box_turned_past_ninety_degrees_draws_no_face_turned_away() {
    // (label, projection params, the parallel X, Y and Z flags they give, exactly three faces)
    let projections = [
        ("default projection", json!({}), (false, true, false), false),
        ("perspective", json!({"parallelX": false, "parallelY": false, "parallelZ": false}), (false, false, false), false),
        ("parallel", json!({"parallelX": true, "parallelY": true, "parallelZ": true}), (true, true, true), true),
    ];
    for (label, flags, parallel, three) in projections {
        let mut s = new_session();
        let params = |angle_y: f64| {
            let mut p = json!({"x": 10.0, "y": 10.0, "width": 100.0, "height": 80.0, "angleX": 30.0, "angleY": angle_y, "angleZ": 0.0});
            p.as_object_mut().unwrap().extend(flags.as_object().unwrap().clone());
            p
        };
        let drawn = id_of(&mut s, "addon.shapes.box3d", params(105.0));
        assert!(
            matches!(shape_of(&s, drawn), CustomShape::Box3d { parallel_x, parallel_y, parallel_z, .. } if (parallel_x, parallel_y, parallel_z) == parallel),
            "{label}: the box keeps other projection flags"
        );
        let drawn_path = path_of(&s, drawn);
        assert_visible_faces(&drawn_path, three, &format!("{label}: a box drawn at X 30, Y 105"));

        let turned = id_of(&mut s, "addon.shapes.box3d", params(35.0));
        let before = path_of(&s, turned);
        s.execute("addon.shapes.configure", &json!({"ids": [turned.0], "angleY": 105.0})).unwrap();
        assert!(matches!(shape_of(&s, turned), CustomShape::Box3d { angle_y, .. } if (angle_y - 105.0).abs() < 1e-9));
        let after = path_of(&s, turned);
        assert_ne!(after, before, "{label}: turning the box to Y 105 left its faces as they were");
        assert_eq!(after, drawn_path, "{label}: a box turned to Y 105 draws other faces than one drawn there");
    }
}

#[test]
fn configuring_a_live_star_keeps_its_live_shape() {
    let mut s = new_session();
    for cmd in ["shape.star", "addon.shapes.star"] {
        let id = id_of(&mut s, cmd, json!({"cx": 50.0, "cy": 50.0, "radius1": 40.0, "radius2": 20.0, "points": 5}));
        let n = s.doc().unwrap().doc.node(id).unwrap();
        assert!(matches!(&n.kind, NodeKind::Path { live: Some(live), .. } if matches!(live.as_ref(), LiveShape::Star { points: 5, .. })));
        assert!(matches!(CustomShape::read(n), Some(CustomShape::Polygon { sides: 5, spoke_ratio: Some(_), .. })));

        s.execute("addon.shapes.configure", &json!({"ids": [id.0], "sides": 7})).unwrap();
        let n = s.doc().unwrap().doc.node(id).unwrap();
        let NodeKind::Path { path, live: Some(live), .. } = &n.kind else { panic!("expected live star") };
        assert!(matches!(live.as_ref(), LiveShape::Star { points: 7, .. }));
        assert_eq!(path, &live.to_path());

        s.execute("addon.shapes.configure", &json!({"ids": [id.0], "spokeRatio": 0.4})).unwrap();
        let n = s.doc().unwrap().doc.node(id).unwrap();
        let NodeKind::Path { path, live: Some(live), .. } = &n.kind else { panic!("expected live star") };
        assert!(matches!(live.as_ref(), LiveShape::Star { points: 7, .. }));
        assert!((live.star_ratio().unwrap() - 0.4).abs() < 1e-9);
        assert_eq!(path, &live.to_path());
    }
}

/// A live star with a ratio below 0.01, which `object.setLiveShape` accepts, keeps its inner
/// radius and stays live when it is configured without a ratio.
#[test]
fn configuring_a_live_star_keeps_a_small_ratio() {
    let mut s = new_session();
    let id = id_of(&mut s, "shape.star", json!({"cx": 50.0, "cy": 50.0, "radius1": 60.0, "radius2": 30.0, "points": 5}));
    s.execute("object.setLiveShape", &json!({"id": id.0, "ratio": 0.0001})).unwrap();
    s.execute("addon.shapes.configure", &json!({"ids": [id.0], "sides": 6})).unwrap();
    let n = s.doc().unwrap().doc.node(id).unwrap();
    let NodeKind::Path { path, live: Some(live), .. } = &n.kind else { panic!("expected live star") };
    assert!(matches!(live.as_ref(), LiveShape::Star { r1, r2, points: 6, .. } if *r1 == 60.0 && (r2 - 0.006).abs() < 1e-9), "{live:?}");
    assert_eq!(path, &live.to_path());
}

/// Angles configured on a whole shape stay live and are kept for a later arc mode.
#[test]
fn angles_configured_on_a_whole_shape_are_kept_for_a_later_arc_mode() {
    let mut s = new_session();
    let shapes = [
        ("shape.star", json!({"cx": 50.0, "cy": 50.0, "radius1": 40.0, "radius2": 20.0, "points": 5})),
        ("shape.polygon", json!({"cx": 50.0, "cy": 50.0, "radius": 40.0, "sides": 5})),
        ("shape.rectangle", json!({"x": 0.0, "y": 0.0, "width": 100.0, "height": 50.0})),
        ("shape.ellipse", json!({"x": 0.0, "y": 0.0, "width": 80.0, "height": 60.0})),
    ];
    for (cmd, p) in shapes {
        let id = id_of(&mut s, cmd, p);
        s.execute("addon.shapes.configure", &json!({"ids": [id.0], "startAngle": 0.0, "endAngle": 90.0})).unwrap();
        let n = s.doc().unwrap().doc.node(id).unwrap();
        assert!(matches!(&n.kind, NodeKind::Path { live: Some(_), .. }), "{cmd} stays live");
        s.execute("addon.shapes.configure", &json!({"ids": [id.0], "arcMode": "pie"})).unwrap();
        let pie = match CustomShape::read(s.doc().unwrap().doc.node(id).unwrap()) {
            Some(CustomShape::Rectangle { pie, .. } | CustomShape::Ellipse { pie, .. } | CustomShape::Polygon { pie, .. }) => pie,
            other => panic!("{cmd}: {other:?}"),
        };
        assert_eq!(pie, (0.0, 90.0), "{cmd}");
    }
}

/// The angles and mode of the rectangle, ellipse, polygon or star `id`.
fn arc_of(s: &Session, id: NodeId) -> ((f64, f64), shapes::EllipseMode) {
    match shape_of(s, id) {
        CustomShape::Rectangle { pie, arc_mode, .. } | CustomShape::Ellipse { pie, arc_mode, .. } | CustomShape::Polygon { pie, arc_mode, .. } => {
            (pie, arc_mode)
        }
        other => panic!("expected a shape with an arc, got {other:?}"),
    }
}

/// A cut shape made whole draws its full outline, and the next cut has the angles of the last one, also after a save.
/// Reset drops them.
#[test]
fn a_cut_shape_made_whole_keeps_its_angles_for_the_next_cut() {
    use shapes::EllipseMode::{Chord, Slice, Whole};

    for (cmd, whole) in [
        ("addon.shapes.rectangle", json!({"x": 10, "y": 10, "width": 80, "height": 60})),
        ("addon.shapes.ellipse", json!({"x": 10, "y": 10, "width": 80, "height": 60})),
        ("addon.shapes.polygon", json!({"cx": 50, "cy": 50, "radius": 40})),
        ("addon.shapes.star", json!({"cx": 50, "cy": 50, "radius1": 40})),
    ] {
        let mut s = new_session();
        let uncut = id_of(&mut s, cmd, whole.clone());
        let mut cut = whole;
        for (key, value) in [("startAngle", json!(30)), ("endAngle", json!(200)), ("arcMode", json!("pie"))] {
            cut[key] = value;
        }
        let id = id_of(&mut s, cmd, cut);
        let path = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone();
        let sliced = path(&s, id);

        s.execute("addon.shapes.configure", &json!({"ids": [id.0], "arcMode": "whole"})).unwrap();
        assert_eq!(arc_of(&s, id), ((30.0, 200.0), Whole), "{cmd}");
        assert_eq!(path(&s, id), path(&s, uncut), "{cmd}: the whole outline");
        let steps = s.doc().unwrap().history.undo.len();
        assert_eq!(s.execute("addon.shapes.configure", &json!({"ids": [id.0], "arcMode": "whole"})).unwrap()["updated"], 0, "{cmd}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{cmd}: whole again records no step");

        let saved = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
        assert_eq!(CustomShape::read(saved.node(id).unwrap()), Some(shape_of(&s, id)), "{cmd}: saved");

        s.execute("addon.shapes.configure", &json!({"ids": [id.0], "arcMode": "pie"})).unwrap();
        assert_eq!((arc_of(&s, id), path(&s, id)), (((30.0, 200.0), Slice), sliced), "{cmd}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(arc_of(&s, id), ((30.0, 200.0), Whole), "{cmd}: undone");

        // One angle set on the whole shape cuts it with the other angle it kept.
        s.execute("addon.shapes.configure", &json!({"ids": [id.0], "startAngle": 50, "cutWhole": true})).unwrap();
        assert_eq!(arc_of(&s, id), ((50.0, 200.0), Slice), "{cmd}: one angle set");

        s.execute("addon.shapes.configure", &json!({"ids": [id.0], "reset": true})).unwrap();
        s.execute("addon.shapes.configure", &json!({"ids": [id.0], "arcMode": "chord"})).unwrap();
        assert_eq!(arc_of(&s, id), ((0.0, 270.0), Chord), "{cmd}: reset");
    }
}

/// Angles that leave no gap are the full turn of a whole shape, however many turns apart they are, and the next cut is
/// the first one.
#[test]
fn a_whole_shape_with_a_full_turn_keeps_no_cut() {
    for (end, whole) in [(200, json!({"arcMode": "whole", "startAngle": 0, "endAngle": 360})), (720, json!({"arcMode": "whole"}))] {
        let mut s = new_session();
        let open = json!({"x": 0, "y": 0, "width": 80, "height": 60, "startAngle": 0, "endAngle": end, "arcMode": "arc"});
        let id = id_of(&mut s, "addon.shapes.ellipse", open);
        s.execute("addon.shapes.configure", &whole).unwrap();
        assert_eq!(ellipse_arc(&s, id), ((0.0, 360.0), shapes::EllipseMode::Whole), "{end}");
        s.execute("addon.shapes.configure", &json!({"arcMode": "pie"})).unwrap();
        assert_eq!(ellipse_arc(&s, id), ((0.0, 270.0), shapes::EllipseMode::Slice), "{end}");
    }
}

#[test]
fn repeating_arc_mode_keeps_a_full_turn_until_an_angle_is_given() {
    for end in [360.0, 720.0] {
        let mut s = new_session();
        let open = json!({"x": 0, "y": 0, "width": 80, "height": 60, "startAngle": 0, "endAngle": end, "arcMode": "arc"});
        let id = id_of(&mut s, "addon.shapes.ellipse", open);
        let steps = s.doc().unwrap().history.undo.len();

        let result = s.execute("addon.shapes.configure", &json!({"ids": [id.0], "arcMode": "arc"})).unwrap();
        assert_eq!(result["updated"], 0, "{end}");
        assert_eq!(ellipse_arc(&s, id), ((0.0, end), shapes::EllipseMode::Arc));
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{end}");

        s.execute("addon.shapes.configure", &json!({"ids": [id.0], "arcMode": "arc", "startAngle": 0})).unwrap();
        assert_eq!(ellipse_arc(&s, id), ((0.0, 270.0), shapes::EllipseMode::Arc), "{end}");
    }
}

/// Open keeps a very small gap.
#[test]
fn a_cut_with_a_narrow_gap_survives_open() {
    let mut s = new_session();
    let end = 359.999_999_9;
    let cut = json!({"x": 0, "y": 0, "width": 80, "height": 60, "startAngle": 0, "endAngle": end, "arcMode": "pie"});
    let id = id_of(&mut s, "addon.shapes.ellipse", cut.clone());
    for (mode, expected) in [("whole", shapes::EllipseMode::Whole), ("pie", shapes::EllipseMode::Slice)] {
        s.execute("addon.shapes.configure", &json!({"arcMode": mode})).unwrap();
        assert_eq!(ellipse_arc(&s, id), ((0.0, end), expected), "{mode}");
    }

    let mut whole = cut;
    whole["arcMode"] = json!("whole");
    let id = id_of(&mut s, "addon.shapes.ellipse", whole);
    assert_eq!(ellipse_arc(&s, id), ((0.0, end), shapes::EllipseMode::Whole));
    s.execute("addon.shapes.configure", &json!({"ids": [id.0], "arcMode": "pie"})).unwrap();
    assert_eq!(ellipse_arc(&s, id), ((0.0, end), shapes::EllipseMode::Slice));
}

/// A pie edited through the live shape replaces the cut that Open kept, and a turn of the ellipse leaves it.
#[test]
fn editing_the_live_pie_replaces_the_kept_cut() {
    use shapes::EllipseMode::{Slice, Whole};

    let mut s = new_session();
    let cut = json!({"x": 0, "y": 0, "width": 80, "height": 60, "startAngle": 30, "endAngle": 200, "arcMode": "pie"});
    let id = id_of(&mut s, "addon.shapes.ellipse", cut);
    s.execute("addon.shapes.configure", &json!({"arcMode": "whole"})).unwrap();
    s.execute("object.rotate", &json!({"angle": 20})).unwrap();
    assert_eq!(ellipse_arc(&s, id), ((30.0, 200.0), Whole));

    s.execute("object.setLiveShape", &json!({"id": id.0, "ellipseAngle": 45})).unwrap();
    assert_eq!(ellipse_arc(&s, id), ((30.0, 200.0), Whole));

    s.execute("object.setLiveShape", &json!({"id": id.0, "pieStart": 0, "pieEnd": 120})).unwrap();
    assert_eq!(ellipse_arc(&s, id), ((0.0, 120.0), Slice));
    s.execute("object.setLiveShape", &json!({"id": id.0, "pieStart": 0, "pieEnd": 360})).unwrap();
    assert_eq!(ellipse_arc(&s, id), ((0.0, 360.0), Whole));
    s.execute("addon.shapes.configure", &json!({"arcMode": "pie"})).unwrap();
    assert_eq!(ellipse_arc(&s, id), ((0.0, 270.0), Slice));
}

fn ellipse_arc(s: &Session, id: NodeId) -> ((f64, f64), shapes::EllipseMode) {
    let Some(CustomShape::Ellipse { pie, arc_mode, .. }) = CustomShape::read(s.doc().unwrap().doc.node(id).unwrap()) else {
        panic!("expected an ellipse");
    };
    (pie, arc_mode)
}

#[test]
fn cut_whole_uses_each_ellipses_own_angles() {
    use shapes::EllipseMode::{Slice, Whole};

    let mut s = new_session();
    let [a, b] = [10, 120].map(|x| id_of(&mut s, "addon.shapes.ellipse", json!({"x": x, "y": 0, "width": 80, "height": 60})));
    for (id, end) in [(a, 90), (b, 180)] {
        s.execute("addon.shapes.configure", &json!({"ids": [id.0], "endAngle": end})).unwrap();
    }
    let steps = s.doc().unwrap().history.undo.len();
    let result = s.execute("addon.shapes.configure", &json!({"ids": [a.0, b.0], "startAngle": 90, "cutWhole": true})).unwrap();
    assert_eq!(result["updated"], 1);
    assert_eq!(ellipse_arc(&s, a), ((0.0, 90.0), Whole));
    assert_eq!(ellipse_arc(&s, b), ((90.0, 180.0), Slice));
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);

    s.execute("addon.shapes.configure", &json!({"ids": [b.0], "endAngle": 90, "cutWhole": true})).unwrap();
    assert_eq!(ellipse_arc(&s, b), ((90.0, 90.0), Slice));
}

#[test]
fn cut_shapes_keep_their_mode_at_the_default_endpoints() {
    let mut s = new_session();
    for (cmd, mut params) in [
        ("addon.shapes.rectangle", json!({"x": 10, "y": 10, "width": 80, "height": 60})),
        ("addon.shapes.ellipse", json!({"x": 10, "y": 10, "width": 80, "height": 60})),
        ("addon.shapes.polygon", json!({"cx": 50, "cy": 50, "radius": 40})),
        ("addon.shapes.star", json!({"cx": 50, "cy": 50, "radius1": 40})),
    ] {
        params["startAngle"] = json!(90);
        for (mode, expected) in [("pie", shapes::EllipseMode::Slice), ("chord", shapes::EllipseMode::Chord), ("arc", shapes::EllipseMode::Arc)] {
            params["arcMode"] = json!(mode);
            let id = id_of(&mut s, cmd, params.clone());
            s.execute("addon.shapes.configure", &json!({"ids": [id.0], "startAngle": 0, "cutWhole": true})).unwrap();
            let (pie, arc_mode) = match shape_of(&s, id) {
                CustomShape::Rectangle { pie, arc_mode, .. }
                | CustomShape::Ellipse { pie, arc_mode, .. }
                | CustomShape::Polygon { pie, arc_mode, .. } => (pie, arc_mode),
                other => panic!("expected a shape with an arc, got {other:?}"),
            };
            assert_eq!((pie, arc_mode), ((0.0, 360.0), expected), "{cmd}: {mode}");
        }
    }
}

#[test]
fn cut_whole_with_a_full_turn_keeps_both_angles_and_adds_no_undo_step() {
    let mut s = new_session();
    let id = id_of(&mut s, "addon.shapes.ellipse", json!({"x": 0, "y": 0, "width": 80, "height": 60}));
    let steps = s.doc().unwrap().history.undo.len();
    for (key, angle) in [("startAngle", 360), ("endAngle", 0), ("endAngle", 720)] {
        let result = s.execute("addon.shapes.configure", &json!({"ids": [id.0], (key): angle, "cutWhole": true})).unwrap();
        assert_eq!(result["updated"], 0, "{key}: {angle}");
        assert_eq!(ellipse_arc(&s, id), ((0.0, 360.0), shapes::EllipseMode::Whole));
        assert_eq!(s.doc().unwrap().history.undo.len(), steps);
    }
    s.execute("addon.shapes.configure", &json!({"ids": [id.0], "endAngle": 90, "cutWhole": true})).unwrap();
    assert_eq!(ellipse_arc(&s, id), ((0.0, 90.0), shapes::EllipseMode::Slice));
}

#[test]
fn cut_whole_refuses_a_wrong_type_conflicts_and_missing_angles() {
    let mut s = new_session();
    let id = id_of(&mut s, "addon.shapes.ellipse", json!({"x": 0, "y": 0, "width": 80, "height": 60}));
    for mut p in [
        json!({"cutWhole": "true", "startAngle": 30}),
        json!({"cutWhole": null, "startAngle": 30}),
        json!({"cutWhole": true, "startAngle": 30, "arcMode": "pie"}),
        json!({"cutWhole": true, "startAngle": 30, "reset": false}),
        json!({"cutWhole": true}),
    ] {
        p["ids"] = json!([id.0]);
        refused(&mut s, "addon.shapes.configure", p, "cutWhole");
    }
    s.execute("addon.shapes.configure", &json!({"ids": [id.0], "endAngle": 90, "cutWhole": false})).unwrap();
    assert_eq!(ellipse_arc(&s, id), ((0.0, 90.0), shapes::EllipseMode::Whole));
}

/// Runs `cmd` with `p`, which must fail with `msg` and leave the document and its history as they
/// were.
fn refused(s: &mut Session, cmd: &str, p: serde_json::Value, msg: &str) {
    let saved = vectorcraft_format::save(&s.doc().unwrap().doc, false);
    let undo = s.doc().unwrap().history.undo.len();
    let e = s.execute(cmd, &p).map(|v| v.to_string()).unwrap_err().to_string();
    assert!(e.contains(msg), "{cmd} {p}: {e}");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{cmd} {p}");
    assert_eq!(vectorcraft_format::save(&s.doc().unwrap().doc, false), saved, "{cmd} {p}");
}

#[test]
fn polygon_and_star_refuse_counts_that_are_not_whole_numbers_from_3_to_1000() {
    let mut s = new_session();
    for n in [json!(2.5), json!(2), json!(0), json!(-6), json!(1000.5), json!(5000), json!(4_294_967_299u64)] {
        let x = n.as_f64().unwrap();
        let p = json!({"cx": 0.0, "cy": 0.0, "radius": 10.0, "sides": n});
        refused(&mut s, "addon.shapes.polygon", p, &format!("`sides` must be a whole number between 3 and 1000 (got {x})"));
        let p = json!({"cx": 0.0, "cy": 0.0, "radius1": 10.0, "points": n});
        refused(&mut s, "addon.shapes.star", p, &format!("`points` must be a whole number between 3 and 1000 (got {x})"));
    }
    refused(&mut s, "addon.shapes.polygon", json!({"cx": 0.0, "cy": 0.0, "radius": 10.0, "sides": "6"}), "`sides` must be a number");
    refused(&mut s, "addon.shapes.star", json!({"cx": 0.0, "cy": 0.0, "radius1": 10.0, "points": [5]}), "`points` must be a number");
    refused(&mut s, "addon.shapes.polygon", json!({"cx": 0.0, "cy": 0.0, "radius": 10.0, "sides": null}), "`sides` must be a number");
    refused(&mut s, "addon.shapes.star", json!({"cx": 0.0, "cy": 0.0, "radius1": 10.0, "points": null}), "`points` must be a number");

    // The ends of the range are taken as given, and an omitted count is the default.
    for (n, want) in [(json!(3), 3), (json!(1000), 1000), (json!(7.0), 7)] {
        let id = id_of(&mut s, "addon.shapes.polygon", json!({"cx": 0.0, "cy": 0.0, "radius": 10.0, "sides": n}));
        assert!(matches!(shape_of(&s, id), CustomShape::Polygon { sides, spoke_ratio: None, .. } if sides == want), "{n}");
    }
    let id = id_of(&mut s, "addon.shapes.polygon", json!({"cx": 0.0, "cy": 0.0, "radius": 10.0}));
    assert!(matches!(shape_of(&s, id), CustomShape::Polygon { sides: 6, .. }));
    for (n, want) in [(json!(3), 3), (json!(1000), 1000)] {
        let id = id_of(&mut s, "addon.shapes.star", json!({"cx": 0.0, "cy": 0.0, "radius1": 10.0, "points": n}));
        assert!(matches!(shape_of(&s, id), CustomShape::Polygon { sides, spoke_ratio: Some(_), .. } if sides == want), "{n}");
    }
    let id = id_of(&mut s, "addon.shapes.star", json!({"cx": 0.0, "cy": 0.0, "radius1": 10.0}));
    assert!(matches!(shape_of(&s, id), CustomShape::Polygon { sides: 5, spoke_ratio: Some(_), .. }));
}

#[test]
fn shapes_refuse_numbers_outside_their_ranges() {
    let mut s = new_session();
    let poly = json!({"cx": 0.0, "cy": 0.0, "radius": 10.0});
    let star = json!({"cx": 0.0, "cy": 0.0, "radius1": 10.0});
    let spiral = json!({"cx": 0.0, "cy": 0.0, "radius": 10.0});
    let with = |base: &serde_json::Value, key: &str, v: f64| {
        let mut p = base.clone();
        p[key] = json!(v);
        p
    };
    for (cmd, base, key, bad, good) in [
        ("addon.shapes.polygon", &poly, "rounded", [-10.5, 10.5], [-10.0, 10.0]),
        ("addon.shapes.polygon", &poly, "randomized", [-11.0, 10.01], [-10.0, 10.0]),
        ("addon.shapes.star", &star, "rounded", [-10.5, 10.5], [-10.0, 10.0]),
        ("addon.shapes.star", &star, "randomized", [-11.0, 10.01], [-10.0, 10.0]),
        ("addon.shapes.star", &star, "radius2", [0.05, 11.0], [0.1, 10.0]),
        ("addon.shapes.spiral", &spiral, "turns", [0.0, 1024.5], [0.01, 1024.0]),
        ("addon.shapes.spiral", &spiral, "divergence", [-0.1, 1000.5], [0.0, 1000.0]),
        ("addon.shapes.spiral", &spiral, "innerRadius", [-0.1, 1.0], [0.0, 0.999]),
    ] {
        let (min, max) = (good[0], good[1]);
        for x in bad {
            refused(&mut s, cmd, with(base, key, x), &format!("`{key}` must be between {min} and {max} (got {x})"));
        }
        for x in good {
            s.execute(cmd, &with(base, key, x)).unwrap_or_else(|e| panic!("{cmd} {key} {x}: {e}"));
        }
    }

    // Sizes are not negative.
    for (cmd, p, key) in [
        ("addon.shapes.polygon", json!({"cx": 0.0, "cy": 0.0, "radius": -10.0}), "radius"),
        ("addon.shapes.star", json!({"cx": 0.0, "cy": 0.0, "radius1": -10.0}), "radius1"),
        ("addon.shapes.spiral", json!({"cx": 0.0, "cy": 0.0, "radius": -10.0}), "radius"),
        ("addon.shapes.rectangle", json!({"x": 0.0, "y": 0.0, "width": -10.0, "height": 10.0}), "width"),
        ("addon.shapes.rectangle", json!({"x": 0.0, "y": 0.0, "width": 10.0, "height": 10.0, "radius": -1.0}), "radius"),
        ("addon.shapes.ellipse", json!({"x": 0.0, "y": 0.0, "width": 10.0, "height": -10.0}), "height"),
        ("addon.shapes.box3d", json!({"x": 0.0, "y": 0.0, "width": -10.0, "height": 10.0}), "width"),
    ] {
        refused(&mut s, cmd, p, &format!("`{key}` must be a number not below 0"));
    }

    // Corner radii are four numbers that are not negative.
    for radii in [json!([1.0, 2.0, 3.0]), json!([1.0, 2.0, 3.0, -4.0]), json!([1.0, 2.0, 3.0, "4"]), json!(4.0)] {
        let p = json!({"x": 0.0, "y": 0.0, "width": 100.0, "height": 80.0, "radii": radii});
        refused(&mut s, "addon.shapes.rectangle", p, "`radii` must be four numbers not below 0: [tl, tr, br, bl]");
    }

    // An arc mode is one of the names the commands take.
    for mode in [json!("slices"), json!(""), json!(3)] {
        let p = json!({"x": 0.0, "y": 0.0, "width": 100.0, "height": 80.0, "arcMode": mode});
        refused(&mut s, "addon.shapes.rectangle", p.clone(), "`arcMode` must be one of whole, pie, chord, arc");
        refused(&mut s, "addon.shapes.ellipse", p, "`arcMode` must be one of whole, pie, chord, arc");
    }
    for mode in ["whole", "pie", "slice", "chord", "arc", "open"] {
        s.execute("addon.shapes.ellipse", &json!({"x": 0.0, "y": 0.0, "width": 100.0, "height": 80.0, "arcMode": mode})).unwrap();
    }
}

#[test]
fn configure_refuses_values_outside_their_ranges_before_changing_any_shape() {
    let mut s = new_session();
    let rect = id_of(&mut s, "addon.shapes.rectangle", json!({"x": 0.0, "y": 0.0, "width": 100.0, "height": 80.0, "radius": 4.0}));
    let poly = id_of(&mut s, "addon.shapes.polygon", json!({"cx": 50.0, "cy": 50.0, "radius": 40.0, "sides": 5}));
    let spiral = id_of(&mut s, "addon.shapes.spiral", json!({"cx": 60.0, "cy": 60.0, "radius": 45.0}));
    let ids = json!([rect.0, poly.0, spiral.0]);
    let cfg = |key: &str, v: serde_json::Value| json!({"ids": ids.clone(), key: v});
    let c = "addon.shapes.configure";
    for n in [json!(2.5), json!(-1), json!(5000), json!(4_294_967_299u64)] {
        let x = n.as_f64().unwrap();
        refused(&mut s, c, cfg("sides", n), &format!("`sides` must be a whole number between 2 and 1000 (got {x})"));
    }
    for (key, bad, min, max) in [
        ("spokeRatio", [0.0, 1.5], 0.01, 1.0),
        ("rounded", [-10.5, 11.0], -10.0, 10.0),
        ("randomized", [-11.0, 10.5], -10.0, 10.0),
        ("turns", [0.0, 2000.0], 0.01, 1024.0),
        ("divergence", [-1.0, 1000.5], 0.0, 1000.0),
        ("innerRadius", [-0.5, 1.0], 0.0, 0.999),
    ] {
        for x in bad {
            refused(&mut s, c, cfg(key, json!(x)), &format!("`{key}` must be between {min} and {max} (got {x})"));
        }
    }
    refused(&mut s, c, cfg("radius", json!(-1.0)), "`radius` must be a number not below 0");
    for radii in [json!([1.0, 2.0]), json!([1.0, 2.0, 3.0, -1.0]), json!("4")] {
        refused(&mut s, c, cfg("radii", radii), "`radii` must be four numbers not below 0: [tl, tr, br, bl]");
    }
    refused(&mut s, c, cfg("arcMode", json!("bogus")), "`arcMode` must be one of whole, pie, chord, arc");
    // A valid value next to a refused one changes no shape either.
    refused(&mut s, c, json!({"ids": ids.clone(), "sides": 8, "turns": 0.0}), "`turns` must be between 0.01 and 1024 (got 0)");

    // In range, the values are taken as given; a radius larger than the rectangle takes is fitted to it.
    s.execute(c, &json!({"ids": [poly.0], "sides": 1000, "rounded": -10.0, "randomized": 10.0})).unwrap();
    assert!(matches!(shape_of(&s, poly), CustomShape::Polygon { sides: 1000, rounded, randomized, .. } if rounded == -10.0 && randomized == 10.0));
    s.execute(c, &json!({"ids": [poly.0], "sides": 3})).unwrap();
    assert!(matches!(shape_of(&s, poly), CustomShape::Polygon { sides: 3, .. }));
    s.execute(c, &json!({"ids": [spiral.0], "turns": 1024.0, "divergence": 0.0, "innerRadius": 0.999})).unwrap();
    assert!(
        matches!(shape_of(&s, spiral), CustomShape::Spiral { turns, divergence, inner_radius, .. } if turns == 1024.0 && divergence == 0.0 && inner_radius == 0.999)
    );
    s.execute(c, &json!({"ids": [rect.0], "radius": 1000.0})).unwrap();
    assert!(matches!(shape_of(&s, rect), CustomShape::Rectangle { radii, .. } if radii == [40.0; 4]));
}

/// A 100 by 60 rectangle with square corners, the transform `xf` and, where `relative`, radii kept
/// as fractions.
fn rect_with(s: &mut Session, xf: Affine, relative: bool) -> NodeId {
    rect_storing(s, xf, [0.0; 4], relative)
}

/// [`rect_with`] with `radii` as the stored radii.
fn rect_storing(s: &mut Session, xf: Affine, radii: [f64; 4], relative: bool) -> NodeId {
    let id = id_of(s, "addon.shapes.rectangle", json!({"x": 0.0, "y": 0.0, "width": 100.0, "height": 60.0}));
    let shape = LiveShape::Rectangle { w: 100.0, h: 60.0, radii, kinds: Default::default(), radii_relative: relative, xf };
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Path { path, live, .. } = &mut d.node_mut(id).unwrap().kind else { panic!("expected path") };
    *path = shape.to_path();
    *live = Some(Box::new(shape));
    id
}

fn assert_same_path(a: &PathData, b: &PathData, what: &str) {
    let layout = |p: &PathData| p.subpaths.iter().map(|sp| (sp.closed, sp.anchors.len())).collect::<Vec<_>>();
    assert_eq!(layout(a), layout(b), "{what}");
    for ((_, _, a), (_, _, b)) in a.anchors().zip(b.anchors()) {
        assert_eq!(a.kind, b.kind, "{what}");
        let off = [(a.p, b.p), (a.h_in, b.h_in), (a.h_out, b.h_out)].map(|(a, b)| a.distance(b));
        assert!(off.iter().all(|d| *d < 1e-6), "{what}: {a:?} vs {b:?}");
    }
}

const SHEARED: Affine = Affine::new([2.0, 0.0, 1.0, 1.0, 10.0, 20.0]);

/// An uneven scale, as older files keep it in a rectangle's transform.
const SCALED: Affine = Affine::new([4.0, 0.0, 0.0, 1.0, 10.0, 20.0]);

/// `configure` takes document lengths however a rectangle stores its radii: relative, sheared,
/// unevenly scaled or several of these, it draws the corners `object.setLiveShape` draws for the
/// same radius, and a repeated call changes nothing.
#[test]
fn configure_takes_document_radii_on_relative_and_sheared_rectangles() {
    let c = "addon.shapes.configure";
    for (xf, relative) in [(Affine::translate((10.0, 20.0)), true), (SHEARED, false), (SHEARED, true), (SCALED, false), (SCALED, true)] {
        // The second radius is larger than any corner takes.
        for radius in [7.0, 1000.0] {
            let what = format!("{xf:?} relative {relative} radius {radius}");
            let mut s = new_session();
            let (a, b) = (rect_with(&mut s, xf, relative), rect_with(&mut s, xf, relative));
            s.execute(c, &json!({"ids": [a.0], "radius": radius})).unwrap();
            s.execute("object.setLiveShape", &json!({"ids": [b.0], "radius": radius})).unwrap();
            assert_same_path(&path_of(&s, a), &path_of(&s, b), &what);
            assert!(matches!(shape_of(&s, a), CustomShape::Rectangle { radii_relative, .. } if radii_relative == relative), "{what}");

            let undo = s.doc().unwrap().history.undo.len();
            let lengths = shape_of(&s, a).corner_lengths().unwrap();
            for same in [json!({"ids": [a.0], "radius": radius}), json!({"ids": [a.0], "radii": lengths})] {
                assert_eq!(s.execute(c, &same).unwrap()["updated"], 0, "{what}: {same}");
            }
            assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{what}");
        }
    }
}

/// A rectangle from an older file is drawn again with circular corners at the radius it has, once.
#[test]
fn configuring_the_same_radius_redraws_the_elliptical_corners_of_an_older_file() {
    let local = shapes::rectangle_with_corners(Rect::new(0.0, 0.0, 100.0, 60.0), [10.0; 4], Default::default());
    for (xf, scale) in [(SCALED, 2.0), (SHEARED, 2f64.sqrt())] {
        let mut s = new_session();
        let id = rect_storing(&mut s, xf, [10.0; 4], false);
        {
            let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let NodeKind::Path { path, .. } = &mut d.node_mut(id).unwrap().kind else { panic!("expected path") };
            *path = local.transformed(xf);
        }
        let twin = rect_with(&mut s, xf, false);
        s.execute("object.setLiveShape", &json!({"ids": [twin.0], "radius": 10.0 * scale})).unwrap();
        let same = json!({"ids": [id.0], "radius": 10.0 * scale});
        assert_eq!(s.execute("addon.shapes.configure", &same).unwrap()["updated"], 1, "{xf:?}");
        assert_same_path(&path_of(&s, id), &path_of(&s, twin), &format!("{xf:?}"));
        assert_eq!(s.execute("addon.shapes.configure", &same).unwrap()["updated"], 0, "{xf:?}");
    }
}

/// A sheared rectangle cut to an arc in an older file is drawn again at the radii it has too, once.
/// It has no live shape, only its stored settings.
#[test]
fn configuring_the_same_radius_redraws_the_elliptical_corners_of_an_older_slice() {
    let c = "addon.shapes.configure";
    for (mode, arc) in [("pie", shapes::EllipseMode::Slice), ("chord", shapes::EllipseMode::Chord), ("arc", shapes::EllipseMode::Arc)] {
        for (relative, stored, length) in [(false, 10.0, 10.0 * 2f64.sqrt()), (true, 0.5, f64::NAN)] {
            let what = format!("{mode} relative {relative}");
            let mut s = new_session();
            let cut = json!({"arcMode": mode, "startAngle": 20.0, "endAngle": 250.0});
            let sliced = |s: &mut Session| {
                let id = rect_storing(s, SHEARED, [stored; 4], relative);
                let mut p = cut.clone();
                p["ids"] = json!([id.0]);
                s.execute(c, &p).unwrap();
                id
            };
            let (id, today) = (sliced(&mut s), sliced(&mut s));
            assert!(s.doc().unwrap().doc.node(id).unwrap().live_shape().is_none(), "{what}");
            // Half of a 60 pt side leaves 30 pt to a corner, and 0.5 of that is 15 pt.
            let r = if relative { 15.0 } else { stored };
            let rounded = shapes::rectangle_with_corners(Rect::new(0.0, 0.0, 100.0, 60.0), [r; 4], Default::default());
            let older = shapes::apply_shape_arc(rounded, Point::new(50.0, 30.0), 20.0, 250.0, arc).transformed(SHEARED);
            {
                let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
                let NodeKind::Path { path, .. } = &mut d.node_mut(id).unwrap().kind else { panic!("expected path") };
                assert_ne!(*path, older, "{what}");
                *path = older;
            }
            let lengths = shape_of(&s, id).corner_lengths().unwrap();
            for l in lengths {
                assert!(relative || (l - length).abs() < 1e-9, "{what}: {lengths:?}");
            }
            for (target, updated) in [(id, 1), (id, 0), (today, 0)] {
                assert_eq!(s.execute(c, &json!({"ids": [target.0], "radii": lengths})).unwrap()["updated"], updated, "{what}");
            }
            assert_same_path(&path_of(&s, id), &path_of(&s, today), &what);
        }
    }
}

/// The [`rect_storing`] rectangle of `xf` cut to a pie, chord or arc.
fn slice_storing(s: &mut Session, xf: Affine, radius: f64, relative: bool, mode: &str) -> NodeId {
    let id = rect_storing(s, xf, [radius; 4], relative);
    configure(s, id, &json!({"arcMode": mode, "startAngle": 20.0, "endAngle": 250.0}));
    id
}

/// A sheared slice from an older file that was moved, turned, scaled or mirrored as a whole keeps
/// its settings, and so does one of today that was skewed. The radii it has cut its corners round
/// where it is now, once, and another setting cuts them round too.
#[test]
fn a_moved_slice_with_stretched_corners_is_drawn_again_where_it_is() {
    let turned = Affine::translate((31.0, -17.0)) * Affine::rotate(0.7);
    let upright = SHEARED.inverse();
    let moves = [Affine::translate((25.0, -10.0)), turned, turned * Affine::scale_non_uniform(1.5, 0.6), Affine::FLIP_X, SHEARED, upright];
    for (mode, arc) in [("pie", shapes::EllipseMode::Slice), ("chord", shapes::EllipseMode::Chord), ("arc", shapes::EllipseMode::Arc)] {
        for (older, relative, m) in moves.iter().flat_map(|m| [(true, false, *m), (true, true, *m), (false, false, *m), (false, true, *m)]) {
            let what = format!("{mode} older {older} relative {relative} {m:?}");
            let stored = if relative { 0.5 } else { 10.0 };
            let mut s = new_session();
            let id = slice_storing(&mut s, SHEARED, stored, relative, mode);
            if older {
                // Half of a 60 pt side leaves 30 pt to a corner, and 0.5 of that is 15 pt.
                let r = if relative { 15.0 } else { stored };
                let rounded = shapes::rectangle_with_corners(Rect::new(0.0, 0.0, 100.0, 60.0), [r; 4], Default::default());
                let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
                let NodeKind::Path { path, .. } = &mut d.node_mut(id).unwrap().kind else { panic!("expected path") };
                *path = shapes::apply_shape_arc(rounded, Point::new(50.0, 30.0), 20.0, 250.0, arc).transformed(SHEARED);
            }
            s.execute("object.transform", &json!({"ids": [id.0], "matrix": m.as_coeffs()})).unwrap();
            let moved = path_of(&s, id);

            // Today's slice of the rectangle where the move puts it.
            let today = slice_storing(&mut s, m * SHEARED, stored, relative, mode);
            let lengths = shape_of(&s, id).corner_lengths().unwrap();
            for (a, b) in lengths.iter().zip(shape_of(&s, today).corner_lengths().unwrap()) {
                assert!((a - b).abs() < 1e-6, "{what}: {a} vs {b}");
            }
            let radii = json!({"radii": lengths});
            let stretched = path_off(&moved, &path_of(&s, today)) > 1e-3;
            // Upright again, the older corners are round and today's are the stretched ones.
            assert!(if m == upright { stretched != older } else { stretched || !older }, "{what}");
            assert_eq!(configure(&mut s, id, &radii), u32::from(stretched), "{what}");
            assert_same_path(&path_of(&s, id), &path_of(&s, today), &what);
            assert_eq!(configure(&mut s, id, &radii), 0, "{what}: a second time");
            if stretched {
                s.execute("edit.undo", &json!({})).unwrap();
                assert_eq!(path_of(&s, id), moved, "{what}");
            }
            for slice in [id, today] {
                assert_eq!(configure(&mut s, slice, &json!({"endAngle": 200.0})), 1, "{what}");
            }
            assert_same_path(&path_of(&s, id), &path_of(&s, today), &what);
        }
    }
}

/// The largest distance between the anchors and handles of two paths, infinite when their anchor
/// counts differ.
fn path_off(a: &PathData, b: &PathData) -> f64 {
    if a.anchors().count() != b.anchors().count() {
        return f64::INFINITY;
    }
    let pairs = a.anchors().zip(b.anchors());
    pairs.map(|((_, _, x), (_, _, y))| x.p.distance(y.p).max(x.h_in.distance(y.h_in)).max(x.h_out.distance(y.h_out))).fold(0.0, f64::max)
}

/// A slice with the corners of an older file in a compound path that is moved keeps its settings,
/// and stays as it is once one of its anchors is edited.
#[test]
fn an_older_slice_in_a_moved_compound_path_keeps_its_settings() {
    let mut s = new_session();
    let id = slice_storing(&mut s, SHEARED, 10.0, false, "pie");
    let older = shape_of(&s, id).elliptical_path().unwrap();
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let NodeKind::Path { path, .. } = &mut d.node_mut(id).unwrap().kind else { panic!("expected path") };
        assert_ne!(*path, older);
        *path = older;
    }
    let front = id_of(&mut s, "path.create", json!({"d": "M90,40 L110,40 L110,50 Z"}));
    let compound = id_of(&mut s, "object.compoundPath.make", json!({"ids": [id.0, front.0]}));
    s.execute("object.move", &json!({"ids": [compound.0], "dx": 25, "dy": -10})).unwrap();
    let lengths = shape_of(&s, id).corner_lengths().unwrap();
    assert_eq!(configure(&mut s, id, &json!({"radii": lengths})), 1);
    s.execute("edit.undo", &json!({})).unwrap();

    let p = path_of(&s, id).subpaths[0].anchors[1].p;
    s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 1, "x": p.x + 3.0, "y": p.y})).unwrap();
    let path = path_of(&s, id);
    assert_eq!(configure(&mut s, id, &json!({"radii": lengths})), 0);
    assert_eq!(path_of(&s, id), path);
}

/// `corners` picks the corners `radius` sets on each rectangle, whose others keep their radius, also
/// where they are stored as fractions or the rectangle is sheared.
#[test]
fn configure_sets_the_radius_of_the_corners_it_lists() {
    let c = "addon.shapes.configure";
    let mut s = new_session();
    let ids = [
        rect_storing(&mut s, Affine::IDENTITY, [2.0, 4.0, 6.0, 8.0], false),
        rect_storing(&mut s, Affine::IDENTITY, [0.1, 0.2, 0.3, 0.4], true),
        rect_storing(&mut s, SHEARED, [1.0, 2.0, 3.0, 4.0], false),
    ];
    let before = ids.map(|id| shape_of(&s, id).corner_lengths().unwrap());
    let all = json!(ids.map(|id| id.0));
    // An empty list picks none.
    let undo = s.doc().unwrap().history.undo.len();
    assert_eq!(s.execute(c, &json!({"ids": all, "radius": 9.0, "corners": []})).unwrap()["updated"], 0);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    assert_eq!(s.execute(c, &json!({"ids": all, "radius": 9.0, "corners": [1, 3, 1]})).unwrap()["updated"], 3);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    for (id, [tl, _, br, _]) in ids.into_iter().zip(before) {
        let now = shape_of(&s, id).corner_lengths().unwrap();
        assert!(now.iter().zip([tl, 9.0, br, 9.0]).all(|(a, b)| (a - b).abs() < 1e-9), "{now:?}");
    }

    for corners in [json!([4]), json!([-1]), json!([0.5]), json!(["0"]), json!(0)] {
        let what = format!("`corners` must list corners from 0 to 3 (tl, tr, br, bl), not {corners}");
        refused(&mut s, c, json!({"ids": all, "radius": 5.0, "corners": corners}), &what);
    }
    for p in [json!({"ids": all, "corners": [0]}), json!({"ids": all, "corners": [0], "radius": 5.0, "radii": [1.0, 2.0, 3.0, 4.0]})] {
        refused(&mut s, c, p, "`corners` goes with `radius`, not with `radii`");
    }
}

/// Giving a rectangle the lengths it already has records no undo step, also where the stored radii
/// come back from a length with a rounding difference and where one corner is rounder than half
/// the shorter side.
#[test]
fn configuring_the_lengths_a_rectangle_has_changes_nothing() {
    for (xf, radii, relative) in
        [(Affine::IDENTITY, [0.03, 0.06, 0.12, 0.24], true), (SHEARED, [3.3, 3.5, 3.9, 5.7], false), (Affine::IDENTITY, [50.0, 0.0, 0.0, 0.0], false)]
    {
        let mut s = new_session();
        let id = rect_storing(&mut s, xf, radii, relative);
        let lengths = shape_of(&s, id).corner_lengths().unwrap();
        let undo = s.doc().unwrap().history.undo.len();
        assert_eq!(s.execute("addon.shapes.configure", &json!({"ids": [id.0], "radii": lengths})).unwrap()["updated"], 0, "{radii:?}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{radii:?}");
        assert!(matches!(shape_of(&s, id), CustomShape::Rectangle { radii: kept, .. } if kept == radii), "{radii:?}");
    }
}

/// Each of `radii` goes to its own corner, over a `radius` given beside them, also as the rectangle
/// is cut to an arc: it draws what a rectangle created with those radii draws.
#[test]
fn configure_sets_each_relative_corner_to_its_own_length() {
    for arc in [json!({}), json!({"arcMode": "pie", "startAngle": 20.0, "endAngle": 250.0})] {
        let mut s = new_session();
        let relative = rect_with(&mut s, Affine::IDENTITY, true);
        let mut p = arc.clone();
        p["radii"] = json!([3.0, 6.0, 12.0, 24.0]);
        p["radius"] = json!(1.0);
        let mut create = p.clone();
        p["ids"] = json!([relative.0]);
        s.execute("addon.shapes.configure", &p).unwrap();
        for (k, v) in [("x", 0.0), ("y", 0.0), ("width", 100.0), ("height", 60.0)] {
            create[k] = json!(v);
        }
        let plain = id_of(&mut s, "addon.shapes.rectangle", create);
        assert_same_path(&path_of(&s, relative), &path_of(&s, plain), &arc.to_string());
    }
}

#[test]
fn configure_records_no_undo_step_when_nothing_changes() {
    let mut s = new_session();
    let poly = id_of(&mut s, "addon.shapes.polygon", json!({"cx": 50.0, "cy": 50.0, "radius": 40.0, "sides": 5, "rounded": 0.5}));
    let undo = s.doc().unwrap().history.undo.len();
    let r = s.execute("addon.shapes.configure", &json!({"ids": [poly.0], "sides": 5, "rounded": 0.5})).unwrap();
    assert_eq!(r["updated"], 0);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);

    let r = s.execute("addon.shapes.configure", &json!({"ids": [poly.0], "sides": 6})).unwrap();
    assert_eq!(r["updated"], 1);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    assert!(matches!(shape_of(&s, poly), CustomShape::Polygon { sides: 6, .. }));
}

/// The star's ratio, or `None` for a polygon.
fn spoke_of(s: &Session, id: NodeId) -> Option<f64> {
    let CustomShape::Polygon { spoke_ratio, .. } = shape_of(s, id) else { panic!("a polygon or star") };
    spoke_ratio
}

fn star_with_ratio(s: &mut Session, ratio: f64) -> NodeId {
    id_of(s, "shape.star", json!({"cx": 100.0, "cy": 100.0, "radius1": 50.0, "radius2": 50.0 * ratio, "points": 5}))
}

#[test]
fn two_sides_require_each_target_that_takes_sides_to_end_up_a_star() {
    let mut s = new_session();
    let star = star_with_ratio(&mut s, 0.5);
    let poly = id_of(&mut s, "addon.shapes.polygon", json!({"cx": 50, "cy": 50, "radius": 40}));
    let cmd = "addon.shapes.configure";
    let both = [star.0, poly.0];
    let error = "`sides` must be a whole number between 3 and 1000 for polygons";
    refused(&mut s, cmd, json!({"ids": both, "sides": 2, "rounded": 0.5}), error);
    refused(&mut s, cmd, json!({"ids": [star.0], "sides": 2, "isStar": false}), error);

    s.execute(cmd, &json!({"ids": [star.0], "sides": 2})).unwrap();
    assert!(matches!(shape_of(&s, star), CustomShape::Polygon { sides: 2, spoke_ratio: Some(_), .. }));
    s.execute(cmd, &json!({"ids": [star.0], "isStar": false})).unwrap();
    assert!(matches!(shape_of(&s, star), CustomShape::Polygon { sides: 3, spoke_ratio: None, .. }));

    let result = s.execute(cmd, &json!({"ids": both, "sides": 2, "isStar": true})).unwrap();
    assert_eq!(result["updated"], 2);
    for id in [star, poly] {
        assert!(matches!(shape_of(&s, id), CustomShape::Polygon { sides: 2, spoke_ratio: Some(_), .. }), "{id:?}");
    }
}

#[test]
fn a_star_made_a_polygon_takes_its_own_ratio_back() {
    let mut s = new_session();
    let star = star_with_ratio(&mut s, 0.382);
    let other = star_with_ratio(&mut s, 0.7);
    s.execute("addon.shapes.configure", &json!({"ids": [star.0, other.0], "isStar": false})).unwrap();
    assert_eq!(spoke_of(&s, star), None);
    let n = s.doc().unwrap().doc.node(star).unwrap();
    assert!(matches!(&n.kind, NodeKind::Path { live: Some(live), .. } if matches!(live.as_ref(), LiveShape::Polygon { sides: 5, .. })));

    // Made a polygon a second time, it is unchanged and still keeps its ratio.
    let undo = s.doc().unwrap().history.undo.len();
    let r = s.execute("addon.shapes.configure", &json!({"ids": [star.0], "isStar": false})).unwrap();
    assert_eq!(r["updated"], 0);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);

    // Each star gets its own ratio back, not the default.
    s.execute("addon.shapes.configure", &json!({"ids": [star.0, other.0], "isStar": true})).unwrap();
    assert!((spoke_of(&s, star).unwrap() - 0.382).abs() < 1e-9, "{:?}", spoke_of(&s, star));
    assert!((spoke_of(&s, other).unwrap() - 0.7).abs() < 1e-9, "{:?}", spoke_of(&s, other));
    let n = s.doc().unwrap().doc.node(star).unwrap();
    assert!(matches!(&n.kind, NodeKind::Path { live: Some(live), .. } if matches!(live.as_ref(), LiveShape::Star { points: 5, .. })));
    assert!(matches!(shape_of(&s, star), CustomShape::Polygon { star_ratio: None, .. }), "a star keeps no second ratio");

    // A ratio given with the switch wins over the kept one.
    s.execute("addon.shapes.configure", &json!({"ids": [star.0], "isStar": false})).unwrap();
    s.execute("addon.shapes.configure", &json!({"ids": [star.0], "isStar": true, "spokeRatio": 0.25})).unwrap();
    assert!((spoke_of(&s, star).unwrap() - 0.25).abs() < 1e-9);

    // A polygon that was never a star takes the default ratio.
    let poly = id_of(&mut s, "addon.shapes.polygon", json!({"cx": 50.0, "cy": 50.0, "radius": 40.0, "sides": 5}));
    s.execute("addon.shapes.configure", &json!({"ids": [poly.0], "isStar": true})).unwrap();
    assert_eq!(spoke_of(&s, poly), Some(0.5));
}

/// An expanded polygon is a plain path: the ratio it kept as a star is not used to draw it again.
#[test]
fn an_expanded_polygon_that_was_a_star_is_a_plain_path() {
    let mut s = new_session();
    let star = star_with_ratio(&mut s, 0.382);
    s.execute("addon.shapes.configure", &json!({"ids": [star.0], "isStar": false})).unwrap();
    s.execute("select.set", &json!({"ids": [star.0]})).unwrap();
    s.execute("object.expandShape", &json!({})).unwrap();
    let node = s.doc().unwrap().doc.node(star).unwrap();
    assert!(CustomShape::read(node).is_none());
    let stored = node.extras().attrs.as_deref().is_some_and(|a| a.data.iter().any(|(k, _)| k == vectorcraft_tools::addons::box3d::KEY));
    assert!(!stored, "the stored shape settings go with the live shape");
}

/// Moving an anchor makes a polygon a plain path, and its stored settings do not redraw it.
#[test]
fn a_polygon_that_was_a_star_stays_as_edited_by_its_anchors() {
    let mut s = new_session();
    let star = star_with_ratio(&mut s, 0.382);
    s.execute("addon.shapes.configure", &json!({"ids": [star.0], "isStar": false})).unwrap();
    s.execute("path.moveAnchor", &json!({"id": star.0, "anchor": 0, "x": 100.0, "y": 20.0})).unwrap();
    let path = path_of(&s, star);
    let r = s.execute("addon.shapes.configure", &json!({"ids": [star.0], "isStar": true})).unwrap();
    assert_eq!(r["updated"], 0);
    assert_eq!(path_of(&s, star), path);

    // Live Corners on the edited path do not bring the polygon back either.
    s.execute("object.setLiveShape", &json!({"id": star.0, "radius": 4})).unwrap();
    let rounded = path_of(&s, star);
    assert_ne!(rounded, path, "the corners are rounded");
    let r = s.execute("addon.shapes.configure", &json!({"ids": [star.0], "isStar": true})).unwrap();
    assert_eq!(r["updated"], 0);
    assert_eq!(path_of(&s, star), rounded);
}

/// A star with stored settings stays as edited too, also when its outline still looks like a star.
#[test]
fn a_star_with_stored_settings_stays_as_edited_by_its_anchors() {
    let mut s = new_session();
    let star = star_with_ratio(&mut s, 0.382);
    // An angle kept for a later arc mode is stored beside the live star.
    s.execute("addon.shapes.configure", &json!({"ids": [star.0], "startAngle": 45})).unwrap();
    s.execute("path.moveAnchor", &json!({"id": star.0, "anchor": 0, "x": 100.0, "y": 49.0})).unwrap();
    let path = path_of(&s, star);
    assert!(CustomShape::detect_star_from_path(&path).is_some(), "the edited outline still looks like a star");
    let undo = s.doc().unwrap().history.undo.len();
    let r = s.execute("addon.shapes.configure", &json!({"ids": [star.0], "spokeRatio": 0.6})).unwrap();
    assert_eq!(r["updated"], 0);
    assert_eq!(path_of(&s, star), path);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

/// A live shape without stored settings stays as edited too: reversed, or with a corner moved to
/// where the outline looks like a star. A command that moves no anchor is no edit.
#[test]
fn a_live_shape_without_stored_settings_stays_as_edited_by_its_anchors() {
    let star = ("addon.shapes.star", json!({"cx": 100, "cy": 100, "radius1": 60}));
    let hexagon = ("addon.shapes.polygon", json!({"cx": 100, "cy": 100, "radius": 60}));
    for ((command, params), edit, p) in [
        (&star, "path.reverse", json!({})),
        (&star, "path.moveAnchor", json!({"anchor": 0, "x": 100.0, "y": 37.0})),
        (&hexagon, "path.moveAnchor", json!({"anchor": 0, "x": 100.0, "y": 37.0})),
    ] {
        let mut s = new_session();
        let id = id_of(&mut s, command, params.clone());
        let mut p = p.clone();
        p["id"] = json!(id.0);
        s.execute(edit, &p).unwrap();
        let path = path_of(&s, id);
        assert!(CustomShape::detect_star_from_path(&path).is_some(), "{command} {edit}: the outline looks like a star");
        let undo = s.doc().unwrap().history.undo.len();
        assert_eq!(configure(&mut s, id, &json!({"sides": 8})), 0, "{command} {edit}");
        assert_eq!(path_of(&s, id), path, "{command} {edit}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{command} {edit}");
    }

    let mut s = new_session();
    let id = id_of(&mut s, star.0, star.1);
    let path = path_of(&s, id);
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]]})).unwrap();
    s.execute("path.convertAnchors", &json!({"to": "corner"})).unwrap();
    assert_eq!(path_of(&s, id), path);
    assert!(s.doc().unwrap().doc.node(id).unwrap().live_shape().is_some());
    assert_eq!(configure(&mut s, id, &json!({"sides": 8})), 1);
}

/// A live square with an anchor added on each side looks like a star with 4 points, and stays as
/// edited.
#[test]
fn a_live_square_with_an_anchor_added_on_each_side_is_no_star() {
    let mut s = new_session();
    let id = id_of(&mut s, "addon.shapes.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100}));
    assert!(s.doc().unwrap().doc.node(id).unwrap().live_shape().is_some());
    for segment in [0, 2, 4, 6] {
        s.execute("path.insertAnchor", &json!({"id": id.0, "segment": segment, "t": 0.5})).unwrap();
    }
    let path = path_of(&s, id);
    assert!(CustomShape::detect_star_from_path(&path).is_some(), "the outline looks like a star");
    assert_eq!(configure(&mut s, id, &json!({"sides": 8})), 0);
    assert_eq!(path_of(&s, id), path);
}

/// A command that leaves a shape as it was keeps the shape's live corners and settings: Reverse
/// Path Direction to the direction the shape already has, while it turns another path, and
/// `path.setAnchors` with the anchors the shape has.
#[test]
fn a_shape_that_an_anchor_command_leaves_as_it_was_stays_as_it_is() {
    let polygon = json!({"cx": 100, "cy": 100, "radius": 60});
    for (command, params, radius, change) in [
        ("addon.shapes.polygon", json!({"cx": 100, "cy": 100, "radius": 60, "randomized": 0.2}), 4, json!({"randomized": 0.1})),
        ("addon.shapes.polygon", polygon.clone(), 4, json!({"sides": 8})),
        ("addon.shapes.polygon", polygon, 0, json!({"sides": 8})),
        ("addon.shapes.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 60}), 0, json!({"radius": 5})),
    ] {
        let mut s = new_session();
        let id = id_of(&mut s, command, params.clone());
        if radius > 0 {
            s.execute("object.setLiveShape", &json!({"id": id.0, "radius": radius})).unwrap();
        }
        let shape = s.doc().unwrap().doc.node(id).unwrap().clone();
        let anchors: Vec<_> = path_of(&s, id)
            .anchors()
            .map(|(_, _, a)| {
                let smooth = a.kind != craft_geom::AnchorKind::Corner;
                json!({"x": a.p.x, "y": a.p.y, "in": [a.h_in.x, a.h_in.y], "out": [a.h_out.x, a.h_out.y], "smooth": smooth})
            })
            .collect();
        s.execute("path.setAnchors", &json!({"id": id.0, "subpaths": [{"anchors": anchors, "closed": true}]})).unwrap();
        assert_eq!(*s.doc().unwrap().doc.node(id).unwrap(), shape, "{params}: path.setAnchors");
        // One triangle of each direction, so that one of them turns.
        let others = ["M300,300 L350,320 L340,380 Z", "M300,300 L340,380 L350,320 Z"].map(|d| id_of(&mut s, "path.create", json!({"d": d})));
        let before = s.doc().unwrap().doc.node(id).unwrap().clone();
        assert!(before.live_shape().is_some(), "{params}");
        let mut kept = 0;
        for reversed in [false, true] {
            let r = s.execute("path.reverse", &json!({"ids": [id.0, others[0].0, others[1].0], "reversed": reversed})).unwrap();
            if path_of(&s, id) == *before.path_data().unwrap() {
                kept += 1;
                assert_eq!(r["changed"], 1, "{params}");
                assert_eq!(*s.doc().unwrap().doc.node(id).unwrap(), before, "{params}");
                assert_eq!(configure(&mut s, id, &change), 1, "{params}");
                s.execute("edit.undo", &json!({})).unwrap();
            }
            s.execute("edit.undo", &json!({})).unwrap();
        }
        assert_eq!(kept, 1, "{params}: one of the two directions is the shape's own");
    }
}

/// Shapes that have no live shape, so only their stored settings draw them again, each with a
/// change to one of those settings.
fn stored_shapes() -> Vec<(&'static str, serde_json::Value, serde_json::Value)> {
    vec![
        ("addon.shapes.box3d", json!({"x": 40, "y": 60, "width": 120, "height": 90}), json!({"angleX": 50})),
        ("addon.shapes.spiral", json!({"cx": 100, "cy": 100, "radius": 60}), json!({"turns": 5})),
        ("addon.shapes.polygon", json!({"cx": 100, "cy": 100, "radius": 60, "rounded": 0.4}), json!({"rounded": 0.2})),
        ("addon.shapes.star", json!({"cx": 100, "cy": 100, "radius1": 60, "randomized": 0.1}), json!({"randomized": 0.2})),
        (
            "addon.shapes.polygon",
            json!({"cx": 100, "cy": 100, "radius": 60, "startAngle": 0, "endAngle": 250, "arcMode": "chord"}),
            json!({"endAngle": 200}),
        ),
        (
            "addon.shapes.ellipse",
            json!({"x": 40, "y": 60, "width": 120, "height": 90, "startAngle": 0, "endAngle": 250, "arcMode": "arc"}),
            json!({"endAngle": 200}),
        ),
        (
            "addon.shapes.rectangle",
            json!({"x": 40, "y": 60, "width": 120, "height": 90, "radius": 12, "startAngle": 0, "endAngle": 250, "arcMode": "pie"}),
            json!({"endAngle": 200}),
        ),
    ]
}

fn configure(s: &mut Session, id: NodeId, change: &serde_json::Value) -> serde_json::Value {
    let mut p = change.clone();
    p["ids"] = json!([id.0]);
    s.execute("addon.shapes.configure", &p).unwrap_or_else(|e| panic!("{p}: {e}"))["updated"].clone()
}

fn assert_same_outline(a: &PathData, b: &PathData, what: &str) {
    let shape = |p: &PathData| p.subpaths.iter().map(|sp| (sp.closed, sp.anchors.len())).collect::<Vec<_>>();
    assert_eq!(shape(a), shape(b), "{what}");
    for ((si, ai, x), (_, _, y)) in a.anchors().zip(b.anchors()) {
        let far = x.p.distance(y.p).max(x.h_in.distance(y.h_in)).max(x.h_out.distance(y.h_out));
        assert!(far < 1e-6, "{what}: anchor {ai} of subpath {si} is {far} pt off");
    }
}

/// An edited anchor or handle makes a shape that only its stored settings draw a plain path.
#[test]
fn a_stored_shape_stays_as_edited_by_its_anchors() {
    for (command, params, change) in stored_shapes() {
        for (edit, p) in [
            ("path.moveAnchor", json!({"anchor": 1, "x": 130.0, "y": 20.0})),
            ("path.moveAnchor", json!({"anchor": 1})),
            ("path.insertAnchor", json!({"segment": 0, "t": 0.5})),
        ] {
            let mut s = new_session();
            let id = id_of(&mut s, command, params.clone());
            let mut p = p.clone();
            if p.get("anchor").is_some() && p.get("x").is_none() {
                // A move too small to show.
                let at = path_of(&s, id).subpaths[0].anchors[1].p;
                (p["x"], p["y"]) = (json!(at.x + 0.0005), json!(at.y));
            }
            let drawn = path_of(&s, id);
            p["id"] = json!(id.0);
            s.execute(edit, &p).unwrap_or_else(|e| panic!("{command} {edit}: {e}"));
            let path = path_of(&s, id);
            assert_ne!(path, drawn, "{command} {edit}");
            let undo = s.doc().unwrap().history.undo.len();
            assert_eq!(configure(&mut s, id, &change), 0, "{command} {edit}");
            assert_eq!(path_of(&s, id), path, "{command} {edit}");
            assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{command} {edit}");
        }
    }
}

/// Any one anchor of a triangle moves it as a skew of the whole triangle would, and an end of a
/// straight line as a turn of the whole line would, and both stay as edited. Turned and scaled as
/// a whole, the triangle keeps its settings.
#[test]
fn a_stored_triangle_or_line_stays_as_edited_by_one_anchor() {
    let triangle = json!({"cx": 100, "cy": 100, "radius": 60, "sides": 3, "randomized": 0.2});
    // The arc keeps part of the rectangle's top side only.
    let line = json!({"x": 40, "y": 60, "width": 120, "height": 90, "startAngle": 10, "endAngle": 60, "arcMode": "arc"});
    for (command, params, change) in
        [("addon.shapes.polygon", &triangle, json!({"randomized": 0.1})), ("addon.shapes.rectangle", &line, json!({"endAngle": 200}))]
    {
        let mut s = new_session();
        let id = id_of(&mut s, command, params.clone());
        s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 0, "x": 70.0, "y": 20.0})).unwrap();
        let path = path_of(&s, id);
        assert_eq!(configure(&mut s, id, &change), 0, "{command}");
        assert_eq!(path_of(&s, id), path, "{command}");
    }
    let mut s = new_session();
    let id = id_of(&mut s, "addon.shapes.polygon", triangle);
    let matrix = Affine::rotate(0.7) * Affine::scale_non_uniform(1.5, 0.8);
    s.execute("object.transform", &json!({"ids": [id.0], "matrix": matrix.as_coeffs()})).unwrap();
    assert_eq!(configure(&mut s, id, &json!({"randomized": 0.1})), 1);
    // A turned line does not show the size the rectangle has across it.
    let id = id_of(&mut s, "addon.shapes.rectangle", line);
    s.execute("object.transform", &json!({"ids": [id.0], "matrix": matrix.as_coeffs()})).unwrap();
    assert_eq!(configure(&mut s, id, &json!({"endAngle": 200})), 0);
}

/// Moving, turning, scaling, mirroring and skewing a shape keeps its stored settings, and a change
/// to one of them draws the shape where it is now.
#[test]
fn a_stored_shape_keeps_its_settings_through_transforms() {
    for (command, params, change) in stored_shapes() {
        let mut s = new_session();
        // The same change on a shape that stays where it was drawn.
        let still = id_of(&mut s, command, params.clone());
        configure(&mut s, still, &change);
        let changed = path_of(&s, still);

        let turned = Affine::translate((31.0, -17.0)) * Affine::rotate(0.7);
        for matrix in [turned * Affine::scale(1.5), turned * Affine::scale_non_uniform(1.5, 0.6)] {
            let moved = id_of(&mut s, command, params.clone());
            s.execute("object.transform", &json!({"ids": [moved.0], "matrix": matrix.as_coeffs()})).unwrap();
            assert_eq!(configure(&mut s, moved, &change), 1, "{command}");
            assert_same_outline(&path_of(&s, moved), &changed.transformed(matrix), command);
        }

        for (edit, p) in [
            ("object.move", json!({"dx": 25, "dy": -10})),
            ("object.rotate", json!({"angle": 40})),
            ("object.scale", json!({"sx": 150, "sy": 60})),
            ("object.reflect", json!({"axis": "vertical"})),
            ("object.shear", json!({"angle": 20})),
        ] {
            let id = id_of(&mut s, command, params.clone());
            let mut p = p.clone();
            p["ids"] = json!([id.0]);
            s.execute(edit, &p).unwrap_or_else(|e| panic!("{command} {edit}: {e}"));
            assert_eq!(configure(&mut s, id, &change), 1, "{command} {edit}");
        }
    }
}

/// Live Corners cut on a shape with stored settings keep its outline, so an edit of that outline
/// also ends the settings.
#[test]
fn a_stored_shape_with_live_corners_stays_as_edited() {
    for edited in [false, true] {
        let mut s = new_session();
        let id = id_of(&mut s, "addon.shapes.polygon", json!({"cx": 100, "cy": 100, "radius": 60, "randomized": 0.2}));
        s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 4})).unwrap();
        assert!(matches!(s.doc().unwrap().doc.node(id).unwrap().live_shape(), Some(LiveShape::Path { .. })));
        if edited {
            s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]]})).unwrap();
            s.execute("path.moveAnchors", &json!({"dx": 9, "dy": -7})).unwrap();
            assert!(matches!(s.doc().unwrap().doc.node(id).unwrap().live_shape(), Some(LiveShape::Path { .. })));
        }
        let path = path_of(&s, id);
        assert_eq!(configure(&mut s, id, &json!({"randomized": 0.1})), u32::from(!edited));
        assert_eq!(path_of(&s, id) == path, edited);
    }
}

/// Snapping a pixel-aligned shape to the pixel grid is not an anchor edit.
#[test]
fn a_pixel_aligned_stored_shape_keeps_its_settings() {
    for (command, params, change) in stored_shapes() {
        let mut s = new_session();
        s.execute("document.setup", &json!({"alignNewObjectsToPixelGrid": true})).unwrap();
        let id = id_of(&mut s, command, params.clone());
        assert!(s.doc().unwrap().doc.node(id).unwrap().extras().pixel_aligned);
        s.execute("object.move", &json!({"ids": [id.0], "dx": 20.4, "dy": 7.7})).unwrap();
        let before = path_of(&s, id).bounds().unwrap();
        assert_eq!(configure(&mut s, id, &change), 1, "{command}");
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 1, "x": before.x0 - 30.0, "y": before.y0 - 20.0})).unwrap();
        assert_eq!(configure(&mut s, id, &change), 0, "{command}: edited");
        s.execute("edit.undo", &json!({})).unwrap();
        // Also an edit no larger than a snap, which the outline alone does not tell from one.
        let p = path_of(&s, id).subpaths[0].anchors[1].p;
        s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 1, "x": p.x + 0.6, "y": p.y + 0.6})).unwrap();
        let path = path_of(&s, id);
        assert_eq!(configure(&mut s, id, &change), 0, "{command}: edited by less than a point");
        assert_eq!(path_of(&s, id), path, "{command}");
    }
}

/// A shape that a snap moved keeps its settings where the pixel-aligned property is not its own: in
/// a compound path, which snaps its paths, and once the property is turned off. It also keeps them
/// when it is scaled up, which scales the move of the snap too.
#[test]
fn a_snapped_stored_shape_keeps_its_settings_without_the_property() {
    let off_grid = json!({"dx": 20.4, "dy": 7.7});
    // A rounded polygon has no straight side along the grid, so a snap leaves it alone.
    for (command, params, change) in stored_shapes().into_iter().filter(|(_, p, _)| p.get("rounded").is_none()) {
        let mut s = new_session();
        s.execute("document.setup", &json!({"alignNewObjectsToPixelGrid": true})).unwrap();
        let aligned = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().extras().pixel_aligned;

        // In a compound path: the backmost path, which keeps its direction.
        let child = id_of(&mut s, command, params.clone());
        let front = id_of(&mut s, "path.create", json!({"d": "M90,90 L110,90 L110,110 Z"}));
        let compound = id_of(&mut s, "object.compoundPath.make", json!({"ids": [child.0, front.0]}));
        assert_eq!((aligned(&s, compound), aligned(&s, child)), (true, false), "{command}");
        s.execute("object.move", &json!({"ids": [compound.0], "dx": off_grid["dx"], "dy": off_grid["dy"]})).unwrap();
        let before = path_of(&s, child);
        assert_eq!(configure(&mut s, child, &change), 1, "{command}: in a compound path");
        assert_ne!(path_of(&s, child), before, "{command}");
        s.execute("edit.undo", &json!({})).unwrap();
        // An anchor edit still ends the settings.
        let p = before.subpaths[0].anchors[1].p;
        s.execute("path.moveAnchor", &json!({"id": child.0, "anchor": 1, "x": p.x - 30.0, "y": p.y - 20.0})).unwrap();
        assert_eq!(configure(&mut s, child, &change), 0, "{command}: edited in a compound path");

        // With the property turned off again.
        let id = id_of(&mut s, command, params.clone());
        s.execute("object.move", &json!({"ids": [id.0], "dx": off_grid["dx"], "dy": off_grid["dy"]})).unwrap();
        s.execute("object.setPixelAligned", &json!({"ids": [id.0], "on": false})).unwrap();
        assert_eq!(configure(&mut s, id, &change), 1, "{command}: not aligned any more");
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("object.scale", &json!({"ids": [id.0], "sx": 1000, "sy": 1000})).unwrap();
        assert_eq!(configure(&mut s, id, &change), 1, "{command}: scaled up");
    }
}

/// A direct-selected anchor of a pixel-aligned shape that a snap takes back to where it was is no
/// edit: the shape keeps its settings, and nothing is recorded.
#[test]
fn an_anchor_move_that_snaps_back_keeps_the_settings() {
    let mut s = new_session();
    s.execute("document.setup", &json!({"alignNewObjectsToPixelGrid": true})).unwrap();
    let shape = json!({"x": 40, "y": 60, "width": 120, "height": 90, "startAngle": 0, "endAngle": 270, "arcMode": "pie"});
    let id = id_of(&mut s, "addon.shapes.rectangle", shape);
    let path = path_of(&s, id);
    let anchors = &path.subpaths[0].anchors;
    let after = |i: usize| (i + 1) % anchors.len();
    let side = (0..anchors.len()).find(|&i| anchors[i].p.y == anchors[after(i)].p.y).expect("a horizontal side");
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, side], [0, after(side)]]})).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("path.moveAnchors", &json!({"dx": 0.0, "dy": 0.2})).unwrap();
    assert_eq!((path_of(&s, id), s.doc().unwrap().history.undo.len()), (path.clone(), undo));
    assert_eq!(configure(&mut s, id, &json!({"endAngle": 180})), 1);
    s.execute("edit.undo", &json!({})).unwrap();

    // Also beside an object that does move.
    let other = id_of(&mut s, "path.create", json!({"d": "M300,300 L350,320 L340,380"}));
    s.execute("object.setPixelAligned", &json!({"ids": [other.0], "on": false})).unwrap();
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, side], [0, after(side)]]})).unwrap();
    s.execute("select.anchors", &json!({"id": other.0, "anchors": [[0, 1]], "mode": "add"})).unwrap();
    let before = path_of(&s, other);
    s.execute("path.moveAnchors", &json!({"dx": 0.0, "dy": 0.2})).unwrap();
    assert_eq!(path_of(&s, id), path);
    assert_ne!(path_of(&s, other), before);
    assert_eq!(configure(&mut s, id, &json!({"endAngle": 180})), 1);
}

/// An anchor command that leaves every anchor and handle as it was is no edit: corner points made
/// corner points keep the shape's settings.
#[test]
fn an_anchor_command_that_changes_nothing_keeps_the_settings() {
    let mut s = new_session();
    let id = id_of(&mut s, "addon.shapes.polygon", json!({"cx": 100, "cy": 100, "radius": 60, "randomized": 0.2}));
    let path = path_of(&s, id);
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]]})).unwrap();
    s.execute("path.convertAnchors", &json!({"to": "corner"})).unwrap();
    assert_eq!(path_of(&s, id), path);
    assert_eq!(configure(&mut s, id, &json!({"randomized": 0.1})), 1);
}

/// Global Edit gives the other shapes the outline of the edited one with its stored settings: a
/// changed setting goes with the outline it drew, and an edited anchor ends the settings of all.
#[test]
fn global_edit_gives_the_settings_with_the_outline() {
    let mut s = new_session();
    let shape = |cx: i32| json!({"cx": cx, "cy": 100, "radius": 60, "sides": 3, "randomized": 0.2});
    let a = id_of(&mut s, "addon.shapes.polygon", shape(100));
    let b = id_of(&mut s, "addon.shapes.polygon", shape(300));
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("select.globalEdit", &json!({"size": true})).unwrap();
    let before = path_of(&s, b);
    assert_eq!(configure(&mut s, a, &json!({"randomized": 0.1})), 1);
    assert_ne!(path_of(&s, b), before);
    assert!(matches!(shape_of(&s, b), CustomShape::Polygon { randomized, .. } if (randomized - 0.1).abs() < 1e-9));

    let p = path_of(&s, a).subpaths[0].anchors[1].p;
    s.execute("path.moveAnchor", &json!({"id": a.0, "anchor": 1, "x": p.x + 12.0, "y": p.y - 5.0})).unwrap();
    let edited = path_of(&s, b);
    assert_same_outline(&edited, &path_of(&s, a).transformed(Affine::translate((200.0, 0.0))), "the other triangle");
    assert_eq!(configure(&mut s, b, &json!({"randomized": 0.3})), 0);
    assert_eq!(path_of(&s, b), edited);
}

/// `spokeRatio` is applied after `isStar`, so the two together always give a star with that ratio.
#[test]
fn a_ratio_given_with_is_star_false_leaves_a_star() {
    let mut s = new_session();
    let star = star_with_ratio(&mut s, 0.382);
    s.execute("addon.shapes.configure", &json!({"ids": [star.0], "isStar": false, "spokeRatio": 0.7})).unwrap();
    assert!(matches!(shape_of(&s, star), CustomShape::Polygon { spoke_ratio: Some(r), star_ratio: None, .. } if (r - 0.7).abs() < 1e-9));

    // The former ratio is not kept: made a polygon and a star again, it has the new one.
    s.execute("addon.shapes.configure", &json!({"ids": [star.0], "isStar": false})).unwrap();
    s.execute("addon.shapes.configure", &json!({"ids": [star.0], "isStar": true})).unwrap();
    assert!((spoke_of(&s, star).unwrap() - 0.7).abs() < 1e-9);
}

#[test]
fn reset_keeps_a_stars_ratio() {
    let mut s = new_session();
    let star = star_with_ratio(&mut s, 0.382);
    s.execute("addon.shapes.configure", &json!({"ids": [star.0], "rounded": 0.5, "randomized": 0.3})).unwrap();
    s.execute("addon.shapes.configure", &json!({"ids": [star.0], "reset": true})).unwrap();
    let CustomShape::Polygon { sides, spoke_ratio, rounded, randomized, .. } = shape_of(&s, star) else { panic!("a star") };
    assert_eq!((sides, rounded, randomized), (5, 0.0, 0.0));
    assert!((spoke_ratio.unwrap() - 0.382).abs() < 1e-9, "{spoke_ratio:?}");

    // With nothing left to clear, Reset changes nothing and records no undo step.
    let undo = s.doc().unwrap().history.undo.len();
    let r = s.execute("addon.shapes.configure", &json!({"ids": [star.0], "reset": true})).unwrap();
    assert_eq!(r["updated"], 0);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);

    // A polygon that was a star keeps that ratio through Reset too.
    s.execute("addon.shapes.configure", &json!({"ids": [star.0], "isStar": false})).unwrap();
    s.execute("addon.shapes.configure", &json!({"ids": [star.0], "reset": true})).unwrap();
    s.execute("addon.shapes.configure", &json!({"ids": [star.0], "isStar": true})).unwrap();
    assert!((spoke_of(&s, star).unwrap() - 0.382).abs() < 1e-9);
}
