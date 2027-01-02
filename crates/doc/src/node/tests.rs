use super::*;

/// Only art with the id 0 is told by a flag, so an object that gets an id of its own loses the flags.
#[test]
fn an_object_with_a_fresh_id_has_no_flag_of_art_with_the_id_0() {
    let mut n = Node::group(NodeId(0), vec![]);
    {
        let mut extras = n.extras_mut();
        (extras.clip_apart, extras.solid_art) = (true, true);
    }
    crate::Document::new(100.0, 100.0).set_fresh_id(&mut n);
    assert_ne!(n.id, NodeId(0));
    assert_eq!((n.extras().clip_apart, n.extras().solid_art), (false, false));
}

/// A node writes its rarely set parts among the others, in the file's field order, and reads
/// them back into its extras; a node without any keeps none.
#[test]
fn extras_are_written_flat_in_order() {
    let mut n = Node::path(NodeId(7), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 2.0)), Appearance::default_art());
    n.name = Some("n".into());
    n.knockout_shape = true;
    n.bbox_angle = 30.0;
    {
        let mut e = n.extras_mut();
        e.mask = Some(Box::new(OpacityMask::new(Node::group(NodeId(8), vec![]), true)));
        e.trace = Some(Box::new(serde_json::json!({"preset": "p"})));
        e.auto_layer_name = Some(6);
        e.series_index = Some(2);
        e.graph_design_art = true;
        e.filled_line = Some(false);
        e.type_outlines = true;
        e.graphic_style = Some(3);
        e.attrs = Some(Box::default());
        e.slice = Some(Box::default());
        e.perspective = Some(Box::new(crate::PerspectiveAttachment::new("left", 1.0)));
        e.live_paint_gaps = Some(Box::default());
        e.colorize_opaque = true;
        e.colorize_clear_on_screen = true;
        e.compound_shape = true;
        e.shape_mode = crate::ShapeMode::Exclude;
        e.envelope_edit_margin = Some([0.5, 0.5, 0.25, 0.25]);
        e.pixel_aligned = true;
        e.warp_piece = true;
        e.warp_outline = Some([[-0.125, 0.0], [0.5, 0.0], [0.5, 0.75]]);
        e.clip_pieces = true;
    }
    /// The top-level keys of a JSON object, in the order written.
    struct Keys(Vec<String>);
    impl<'de> Deserialize<'de> for Keys {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct V;
            impl<'de> serde::de::Visitor<'de> for V {
                type Value = Keys;
                fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                    f.write_str("an object")
                }
                fn visit_map<A: serde::de::MapAccess<'de>>(self, mut a: A) -> Result<Keys, A::Error> {
                    let mut out = vec![];
                    while let Some(k) = a.next_key::<String>()? {
                        a.next_value::<serde::de::IgnoredAny>()?;
                        out.push(k);
                    }
                    Ok(Keys(out))
                }
            }
            d.deserialize_map(V)
        }
    }
    let text = serde_json::to_string(&n).unwrap();
    let keys = serde_json::from_str::<Keys>(&text).unwrap().0;
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let order = [
        "id",
        "name",
        "knockout_shape",
        "appearance",
        "mask",
        "trace",
        "auto_layer_name",
        "series_index",
        "graph_design_art",
        "filled_line",
        "type_outlines",
        "kind",
        "graphic_style",
        "attrs",
        "slice",
        "bbox_angle",
        "perspective",
        "live_paint_gaps",
        "colorize_opaque",
        "colorize_clear_on_screen",
        "compound_shape",
        "shape_mode",
        "envelope_edit_margin",
        "pixel_aligned",
        "warp_piece",
        "warp_outline",
        "clip_pieces",
    ];
    assert_eq!(keys, order);
    assert_eq!(v["filled_line"], false);
    assert_eq!(v["shape_mode"], "exclude");
    assert_eq!(v["colorize_opaque"], true);
    assert_eq!(v["colorize_clear_on_screen"], true);
    assert_eq!(v["pixel_aligned"], true);
    assert_eq!(v["warp_piece"], true);
    assert_eq!(v["clip_pieces"], true);
    assert_eq!(serde_json::from_value::<Node>(v).unwrap(), n);
    let plain = Node::path(NodeId(9), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 2.0)), Appearance::default_art());
    let back: Node = serde_json::from_value(serde_json::to_value(&plain).unwrap()).unwrap();
    assert!(back.extras_box().is_none());
    // Clearing the last extra lets them go; clearing one a node doesn't have leaves it without.
    n.extras_mut().mask = None;
    assert!(n.extras_box().is_some());
    *n.extras_mut() = NodeExtras::default();
    assert!(n.extras_box().is_none());
    n.extras_mut().mask = None;
    assert!(n.extras_box().is_none());
    assert_eq!(n.extras(), &NodeExtras::default());
    // Functions that call themselves for each level of objects hold the guard.
    assert_eq!(size_of::<crate::ExtrasMut>(), size_of::<&mut Node>());
}

/// Scaling a path sets the axes of its ports, which no other part of the extras goes with.
#[test]
fn a_scaled_path_has_only_ports() {
    let line = craft_geom::SubPath::polyline(&[Point::ZERO, Point::new(4.0, 2.0)], false);
    let mut n = Node::path(NodeId(7), PathData::single(line), Appearance::default_art());
    assert!(n.extras().only_ports(), "a node without extras");
    n.transform(Affine::scale(2.0), false);
    assert_ne!(n.extras(), &NodeExtras::default());
    assert!(n.extras().only_ports(), "scaled");
    n.transform(Affine::scale_non_uniform(1.0, 0.0), false);
    assert!(n.extras().port_segment_delta.is_some());
    assert!(n.extras().only_ports(), "flattened");
    n.extras_mut().pixel_aligned = true;
    assert!(!n.extras().only_ports(), "a setting beside the ports");
}

/// A copy of a node has the node's own value of every field, with each switch on by itself, and
/// shares the appearance and the children.
#[test]
fn a_copied_node_keeps_every_field() {
    let mut n = Node::group(NodeId(5), vec![Arc::new(Node::group(NodeId(6), vec![]))]);
    n.name = Some("art".into());
    n.opacity = 0.25;
    n.blend = BlendMode::Multiply;
    n.knockout = Knockout::On;
    n.bbox_angle = 30.0;
    n.extras_mut().series_index = Some(2);
    for on in 0..4 {
        (n.visible, n.locked, n.isolate, n.knockout_shape) = (on == 0, on == 1, on == 2, on == 3);
        let copy = n.clone();
        assert_eq!(copy, n);
        assert!(crate::Shared::ptr_eq(&copy.appearance, &n.appearance));
        assert!(Arc::ptr_eq(&copy.children().unwrap()[0], &n.children().unwrap()[0]));
    }
}

/// What the Transform effects around a placed document do to its art is saved with it, and not with
/// other objects.
#[test]
fn what_is_done_around_a_placed_document_is_saved_and_read_back() {
    let placed = crate::PlacedDocument {
        link: crate::LinkInfo::new("/art/badge.vectorcraft"),
        key: "badge".into(),
        bounding: false,
        page_box: Default::default(),
        width: 10.0,
        height: 10.0,
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    let mut n = Node::new(NodeId(1), NodeKind::PlacedDocument(Box::new(placed)));
    assert!(serde_json::to_value(&n).unwrap().get("placed_around").is_none(), "not written unset");
    let around = [Affine::new([0.0, 1.0, -1.0, 0.0, 0.0, 0.0]), Affine::scale_non_uniform(4.0, 1.0), Affine::scale_non_uniform(1.0, 4.0)];
    n.extras_mut().placed_around = Some(Box::new(around));
    let saved = serde_json::to_value(&n).unwrap();
    let back: Node = serde_json::from_value(saved.clone()).unwrap();
    assert_eq!(back.extras().placed_around.as_deref(), Some(&around));
    let mut group = serde_json::to_value(Node::group(NodeId(2), vec![])).unwrap();
    group["placed_around"] = saved["placed_around"].clone();
    assert!(serde_json::from_value::<Node>(group).unwrap().extras().placed_around.is_none(), "a group has no such field");
}

/// An image that shows its inks through the profile its file embeds is saved and read back that
/// way; an image saved without the field, or with it false, shows them through the working
/// profile, and the field is not read for other objects.
#[test]
fn an_images_embedded_profile_choice_is_saved_and_read_back() {
    let im =
        crate::ImageObject { key: "pic".into(), width: 2, height: 2, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    let mut n = Node::new(NodeId(1), NodeKind::Image(Box::new(im)));
    let plain = serde_json::to_value(&n).unwrap();
    assert!(plain.get("embedded_profile").is_none(), "not written unset");
    n.extras_mut().embedded_profile = true;
    let v = serde_json::to_value(&n).unwrap();
    assert_eq!(v["embedded_profile"], true);
    let back: Node = serde_json::from_value(v.clone()).unwrap();
    assert!(back.extras().embedded_profile);
    assert_eq!(back, n);
    let old: Node = serde_json::from_value(plain).unwrap();
    assert!(!old.extras().embedded_profile, "files without the field keep the working profile");
    let mut off = v;
    off["embedded_profile"] = false.into();
    assert!(!serde_json::from_value::<Node>(off).unwrap().extras().embedded_profile);
    let mut path = serde_json::to_value(Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 2.0)), Appearance::default_art())).unwrap();
    path["embedded_profile"] = true.into();
    let path: Node = serde_json::from_value(path).unwrap();
    assert!(!path.extras().embedded_profile && path.extras_box().is_none(), "kept for images only");
}

/// The marks that count the images around an object are not saved, and a file that holds them sets none.
#[test]
fn image_marks_are_not_saved_or_read() {
    let plain = Node::path(NodeId(9), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 2.0)), Appearance::default_art());
    let saved = serde_json::to_value(&plain).unwrap();
    let mut marked = plain.clone();
    let blend = vectorcraft_color::BlendMode::Multiply;
    let marks = crate::ImageMarks {
        draws: 7,
        images: 2,
        symbol_images: 1,
        moves_art: vec![0],
        items_stay: true,
        cuts_to_stroke: true,
        placed_art: true,
        blend,
    };
    marked.extras_mut().image_marks = Some(Box::new(marks));
    assert_ne!(marked, plain);
    assert_eq!(serde_json::to_value(&marked).unwrap(), saved);
    let mut file = saved;
    file["image_marks"] = serde_json::json!({
        "draws": 0, "images": 0, "symbol_images": 0, "moves_art": [0], "items_stay": true, "cuts_to_stroke": true, "placed_art": true,
        "blend": "Multiply",
    });
    let back: Node = serde_json::from_value(file).unwrap();
    assert!(back.extras().image_marks.is_none());
}

#[test]
fn rect_live_shape_roundtrip() {
    let l = LiveShape::Rectangle {
        w: 10.0,
        h: 20.0,
        radii: [0.0; 4],
        kinds: Default::default(),
        radii_relative: false,
        xf: Affine::translate((5.0, 5.0)),
    };
    assert_eq!(l.to_path().bounds(), Some(Rect::new(5.0, 5.0, 15.0, 25.0)));
    assert_eq!(l.label(), "Rectangle");
}

#[test]
fn corner_kinds_save_only_when_some_corner_isnt_round() {
    let mut l = LiveShape::Rectangle {
        w: 100.0,
        h: 50.0,
        radii: [0.0, 10.0, 0.0, 0.0],
        kinds: Default::default(),
        radii_relative: false,
        xf: Affine::IDENTITY,
    };
    // Older files read as round.
    let json = serde_json::to_value(&l).unwrap();
    assert!(json.get("kinds").is_none(), "{json}");
    assert_eq!(serde_json::from_value::<LiveShape>(json).unwrap(), l);
    if let LiveShape::Rectangle { kinds, .. } = &mut l {
        kinds[1] = CornerKind::Chamfer;
    }
    let json = serde_json::to_value(&l).unwrap();
    assert_eq!(json["kinds"], serde_json::json!(["round", "chamfer", "round", "round"]));
    assert_eq!(serde_json::from_value::<LiveShape>(json).unwrap(), l);
    // Polygons saved before Live Corners cut theirs read as sharp; a live path round-trips.
    let p: LiveShape = serde_json::from_value(serde_json::json!({"shape": "polygon", "radius": 10.0, "sides": 5, "xf": [1, 0, 0, 1, 0, 0]})).unwrap();
    assert_eq!(p, LiveShape::Polygon { radius: 10.0, sides: 5, xf: Affine::IDENTITY, radii: vec![], kinds: vec![], radii_relative: false });
    let star = shapes::star(Point::new(0.0, 0.0), 20.0, 10.0, 5, 0.0);
    let path = LiveShape::Path { base: star, radii: vec![2.0; 10], kinds: vec![], radii_relative: false };
    let json = serde_json::to_value(&path).unwrap();
    assert_eq!((json["shape"].as_str(), json.get("kinds")), (Some("path"), None));
    assert_eq!(serde_json::from_value::<LiveShape>(json).unwrap(), path);
    assert_eq!(path.label(), "Path");
}

/// A polygon read from a file has 3 to 1000 sides, as the commands give it: selecting one
/// with four billion made its outline and corner lists allocate tens of gigabytes.
#[test]
fn a_polygon_from_a_file_has_3_to_1000_sides() {
    let read = |sides: u32| {
        let json = serde_json::json!({"shape": "polygon", "radius": 10.0, "sides": sides, "xf": [1, 0, 0, 1, 0, 0]});
        serde_json::from_value::<LiveShape>(json).unwrap()
    };
    let sides_of = |l: &LiveShape| match l {
        LiveShape::Polygon { sides, .. } => *sides,
        _ => panic!("not a polygon: {l:?}"),
    };
    let huge = read(4_000_000_000);
    assert_eq!([0, 5, 1000].map(|n| sides_of(&read(n))), [3, 5, 1000]);
    assert_eq!(sides_of(&huge), 1000);
    assert_eq!(huge.polygon_outline().anchor_count(), 1000);
}

/// A live star saves and reads back as it was, and one read from a file has 2 to 1000 points.
#[test]
fn a_star_round_trips_and_its_file_count_is_clamped() {
    let star = LiveShape::Star {
        r1: 40.0,
        r2: 20.0,
        points: 7,
        xf: Affine::translate((10.0, 20.0)),
        radii: vec![2.0; 14],
        kinds: vec![],
        radii_relative: false,
    };
    let text = serde_json::to_string(&star).unwrap();
    assert_eq!(serde_json::from_str::<LiveShape>(&text).unwrap(), star);
    assert_eq!(star.label(), "Star");
    let read = |points: u64| {
        let json = serde_json::json!({"shape": "star", "r1": 10.0, "r2": 5.0, "points": points, "xf": [1, 0, 0, 1, 0, 0]});
        serde_json::from_value::<LiveShape>(json).unwrap().star_points().unwrap()
    };
    assert_eq!([0, 2, 5, 1000, 4_000_000_000].map(read), [2, 2, 5, 1000, 1000]);
    // Points and ratio change; the outer radius stays.
    let mut s = star.clone();
    s.set_points(9);
    s.set_star_ratio(0.25);
    assert!(matches!(&s, LiveShape::Star { r1, r2, points: 9, radii, .. } if *r1 == 40.0 && *r2 == 10.0 && *radii == vec![2.0; 18]));
    assert_eq!(s.polygon_outline().anchor_count(), 18);
}

/// A corner list shorter than the corners holds sharp corners past its end, so a new point or
/// side count does not give those corners the first corner's radius.
#[test]
fn a_short_corner_list_keeps_its_missing_corners_sharp() {
    let mut star = LiveShape::Star { r1: 40.0, r2: 20.0, points: 5, xf: Affine::IDENTITY, radii: vec![2.0], kinds: vec![], radii_relative: false };
    star.set_points(6);
    let mut want = vec![0.0; 12];
    want[0] = 2.0;
    assert!(matches!(&star, LiveShape::Star { radii, .. } if *radii == want), "{star:?}");
    let mut polygon = LiveShape::Polygon { radius: 40.0, sides: 5, xf: Affine::IDENTITY, radii: vec![2.0], kinds: vec![], radii_relative: false };
    polygon.set_sides(6);
    let mut want = vec![0.0; 6];
    want[0] = 2.0;
    assert!(matches!(&polygon, LiveShape::Polygon { radii, .. } if *radii == want), "{polygon:?}");
}

/// A corner list longer than the corners drops its entries past the old last corner, so the
/// corners a new point count adds are sharp and keep the default kind.
#[test]
fn a_long_corner_list_drops_its_entries_past_the_corners() {
    let mut radii = vec![0.0; 12];
    radii[0] = 2.0;
    radii[10] = 7.0;
    radii[11] = 7.0;
    let mut kinds = vec![CornerKind::Round; 12];
    kinds[0] = CornerKind::Chamfer;
    kinds[10] = CornerKind::Chamfer;
    kinds[11] = CornerKind::Chamfer;
    let mut star = LiveShape::Star { r1: 40.0, r2: 20.0, points: 5, xf: Affine::IDENTITY, radii, kinds, radii_relative: false };
    star.set_points(6);
    let mut want_radii = vec![0.0; 12];
    want_radii[0] = 2.0;
    let mut want_kinds = vec![CornerKind::Round; 12];
    want_kinds[0] = CornerKind::Chamfer;
    assert!(matches!(&star, LiveShape::Star { radii, .. } if *radii == want_radii), "{star:?}");
    assert!(matches!(&star, LiveShape::Star { kinds, .. } if *kinds == want_kinds), "{star:?}");
    // A complete list that all corners share still fills the new corners.
    let mut star =
        LiveShape::Star { r1: 40.0, r2: 20.0, points: 5, xf: Affine::IDENTITY, radii: vec![3.0; 10], kinds: vec![], radii_relative: false };
    star.set_points(6);
    assert!(matches!(&star, LiveShape::Star { radii, .. } if *radii == vec![3.0; 12]), "{star:?}");
}

#[test]
fn a_polygon_reports_and_takes_its_radius_angle_and_equal_sides() {
    let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
    // A hexagon of radius 10 at (50, 50), drawn 2× and turned 30° clockwise on the page.
    let xf = Affine::translate((50.0, 50.0)) * Affine::rotate(30f64.to_radians()) * Affine::scale(2.0);
    let mut p = LiveShape::Polygon { radius: 10.0, sides: 6, xf, radii: vec![], kinds: vec![], radii_relative: false };
    assert!(close(p.polygon_radius().unwrap(), 20.0) && close(p.polygon_angle().unwrap(), 330.0) && p.polygon_sides_equal());
    p.set_polygon_angle(45.0);
    assert!(close(p.polygon_angle().unwrap(), 45.0));
    let centre = p.to_path().bounds().unwrap().center();
    assert!(close(centre.x, 50.0) && close(centre.y, 50.0), "turned about its centre: {centre:?}");
    p.set_polygon_radius(30.0);
    assert!(close(p.polygon_radius().unwrap(), 30.0));
    // A hexagon's side is as long as its radius.
    assert!(close(p.polygon_radius_for_side(12.0).unwrap(), 12.0));
    // Stretched, its sides differ; Make Sides Equal keeps its centre, angle and mean radius.
    p.transform(Affine::scale_non_uniform(2.0, 1.0));
    assert!(!p.polygon_sides_equal());
    let (r, a) = (p.polygon_radius().unwrap(), p.polygon_angle().unwrap());
    p.make_sides_equal();
    assert!(p.polygon_sides_equal() && close(p.polygon_radius().unwrap(), r) && close(p.polygon_angle().unwrap(), a));
    let LiveShape::Polygon { xf, .. } = &p else { panic!("polygon") };
    assert_eq!(*xf * Point::ZERO, Point::new(100.0, 50.0));
    // Other shapes have none of it.
    let e = LiveShape::Ellipse { w: 1.0, h: 1.0, pie: (0.0, 360.0), xf: Affine::IDENTITY, anchors: 4 };
    assert_eq!((e.polygon_radius(), e.polygon_angle()), (None, None));
}

/// An ellipse's arc anchors: those of `pie` on a 200 × 100 ellipse with `anchors` anchors, without
/// the slice's center, each with its angle in degrees counterclockwise from the right.
fn arc_anchor_angles(pie: (f64, f64), anchors: u32) -> Vec<f64> {
    let path = LiveShape::Ellipse { w: 200.0, h: 100.0, pie, xf: Affine::translate((-100.0, -50.0)), anchors }.to_path();
    let sp = &path.subpaths[0];
    assert!(sp.closed && path.subpaths.len() == 1);
    assert_eq!(sp.anchors[0].p, Point::ZERO, "a slice starts at the center");
    sp.anchors
        .iter()
        .skip(1)
        .map(|a| {
            let (x, y) = (a.p.x / 100.0, -a.p.y / 50.0);
            assert!((x.hypot(y) - 1.0).abs() < 1e-9, "{:?} is off the ellipse", a.p);
            y.atan2(x).to_degrees().rem_euclid(360.0)
        })
        .collect()
}

/// A pie of a live ellipse with another count than 4 has that many anchors on its arc, evenly
/// spaced from its start angle to its end, the ones between smooth. 4 keeps an anchor at each end
/// and one more per quarter turn passed.
#[test]
fn a_pie_spreads_an_ellipses_anchors_along_its_arc() {
    let apart = |a: f64, b: f64| ((a - b + 180.0).rem_euclid(360.0) - 180.0).abs();
    let close = |got: &[f64], want: &[f64]| got.len() == want.len() && got.iter().zip(want).all(|(a, b)| apart(*a, *b) < 1e-9);
    for (pie, anchors, want) in [
        ((0.0, 90.0), 6, vec![0.0, 18.0, 36.0, 54.0, 72.0, 90.0]),
        ((300.0, 60.0), 5, vec![300.0, 330.0, 0.0, 30.0, 60.0]),
        ((0.0, 90.0), 2, vec![0.0, 90.0]),
        ((0.0, 90.0), 4, vec![0.0, 90.0]),
        ((10.0, 190.0), 4, vec![10.0, 100.0, 190.0]),
        // Too wide for the curves of 2 or 3 anchors: one more.
        ((0.0, 270.0), 2, vec![0.0, 135.0, 270.0]),
        ((0.0, 300.0), 3, vec![0.0, 100.0, 200.0, 300.0]),
    ] {
        let got = arc_anchor_angles(pie, anchors);
        assert!(close(&got, &want), "{pie:?} with {anchors}: {got:?}");
    }
    let path = LiveShape::Ellipse { w: 200.0, h: 100.0, pie: (0.0, 90.0), xf: Affine::IDENTITY, anchors: 6 }.to_path();
    let kinds: Vec<_> = path.subpaths[0].anchors.iter().map(|a| a.kind).collect();
    use craft_geom::AnchorKind::{Corner, Smooth};
    assert_eq!(kinds, [Corner, Corner, Smooth, Smooth, Smooth, Smooth, Corner]);
    // The curves between the anchors stay on the ellipse.
    for seg in path.to_bezpath().segments().skip(1).take(5) {
        let p = craft_geom::kurbo::ParamCurve::eval(&seg, 0.5);
        let on = ((p.x - 100.0) / 100.0).hypot((p.y - 50.0) / 50.0);
        assert!((on - 1.0).abs() < 1e-5, "{p:?}: {on}");
    }
}

#[test]
fn a_pie_with_two_anchors_stays_within_the_ellipse_bounds() {
    use craft_geom::Shape as _;

    for (height, angles) in [(100.0, (45.0, 404.0)), (1e-10, (0.0, 120.0))] {
        let ellipse = Rect::new(0.0, 0.0, 200.0, height);
        let pie = LiveShape::Ellipse { w: 200.0, h: height, pie: angles, xf: Affine::IDENTITY, anchors: 2 }.to_path();
        let bounds = pie.to_bezpath().bounding_box();
        assert!(ellipse.inflate(1e-9, height * 1e-10).contains_rect(bounds), "{bounds:?} protrudes past {ellipse:?}");
    }
}

/// A whole ellipse, whether its angles run all the way around, meet or aren't finite, has its full
/// count of smooth anchors and no center; as an open arc it closes on itself with both ends.
#[test]
fn a_whole_ellipse_keeps_its_anchor_count() {
    use craft_geom::shapes::EllipseMode;
    let r = Rect::new(0.0, 0.0, 200.0, 100.0);
    let whole = shapes::ellipse_with_anchors(r, 7);
    for pie in [(0.0, 360.0), (45.0, 45.0), (f64::NAN, 90.0)] {
        let path = LiveShape::Ellipse { w: 200.0, h: 100.0, pie, xf: Affine::IDENTITY, anchors: 7 }.to_path();
        assert_eq!(path, whole, "{pie:?}");
    }
    assert_eq!(ellipse_arc_with_anchors(r, 0.0, 90.0, EllipseMode::Whole, 7), whole);
    let open = ellipse_arc_with_anchors(r, 0.0, 360.0, EllipseMode::Arc, 7);
    let sp = &open.subpaths[0];
    assert!(!sp.closed && sp.anchors.len() == 8, "{sp:?}");
    assert!(sp.anchors[0].p.distance(sp.anchors[7].p) < 1e-9, "{sp:?}");
    // A chord is closed and has no center anchor.
    let chord = ellipse_arc_with_anchors(r, 0.0, 90.0, EllipseMode::Chord, 7);
    assert!(chord.subpaths[0].closed && chord.subpaths[0].anchors.len() == 7);
}

/// An arc uses the angles within one turn, even when their difference would overflow.
#[test]
fn an_ellipse_arc_wraps_large_angles() {
    use craft_geom::shapes::EllipseMode;
    let r = Rect::new(0.0, 0.0, 200.0, 100.0);
    let arc = |start, end| ellipse_arc_with_anchors(r, start, end, EllipseMode::Arc, 6);
    let extreme = arc(-1e308, 1e308);
    assert_eq!(extreme.anchor_count(), 6);
    for a in &extreme.subpaths[0].anchors {
        for p in [a.p, a.h_in, a.h_out] {
            assert!(p.x.is_finite() && p.y.is_finite(), "{p:?}");
        }
    }
    assert_eq!(arc(3_600_090.0, 3_600_180.0), arc(90.0, 180.0));
}

/// An ellipse's anchor count is saved unless it is 4, so a file with 4 is what it was before the
/// count was kept. A file without one reads as 4, and one out of range is brought into 2 to 1000.
#[test]
fn an_ellipses_anchor_count_is_saved_and_read() {
    let ellipse = |anchors| LiveShape::Ellipse { w: 20.0, h: 10.0, pie: (0.0, 90.0), xf: Affine::IDENTITY, anchors };
    let six = serde_json::to_value(ellipse(6)).unwrap();
    assert_eq!(serde_json::from_value::<LiveShape>(six.clone()).unwrap(), ellipse(6));
    let four = serde_json::to_value(ellipse(4)).unwrap();
    assert!(four.get("anchors").is_none(), "{four}");
    assert_eq!(serde_json::from_value::<LiveShape>(four).unwrap(), ellipse(4));
    for (count, want) in [(0u32, 2), (1, 2), (1001, 1000), (u32::MAX, 1000)] {
        let mut v = six.clone();
        v["anchors"] = serde_json::json!(count);
        assert_eq!(serde_json::from_value::<LiveShape>(v).unwrap(), ellipse(want), "{count}");
    }
}

/// A very large angle turns a rectangle to that angle modulo 360, whatever angle it had before.
#[test]
fn a_shape_takes_a_very_large_angle() {
    let close = |a: f64, b: f64| (a - b).abs() < 1e-6;
    let want = 1e20f64.rem_euclid(360.0);
    for turned in [0.0, 90.0] {
        let xf = Affine::translate((50.0, 50.0)) * Affine::rotate(-f64::to_radians(turned));
        let mut r = LiveShape::Rectangle { w: 100.0, h: 50.0, radii: [0.0; 4], kinds: Default::default(), radii_relative: false, xf };
        assert!(close(r.shape_angle().unwrap(), turned), "{:?}", r.shape_angle());
        r.set_shape_angle(1e20);
        assert!(close(r.shape_angle().unwrap(), want), "from {turned}°: {:?}, not {want}", r.shape_angle());
    }
}

/// A node holding a live rectangle (`w` × `h`, all radii `r`, placed by `xf`) and its path.
fn live_rect(w: f64, h: f64, r: f64, xf: Affine) -> Node {
    let live = LiveShape::Rectangle { w, h, radii: [r; 4], kinds: Default::default(), radii_relative: false, xf };
    let mut n = Node::path(NodeId(1), live.to_path(), Appearance::default_art());
    if let NodeKind::Path { live: slot, .. } = &mut n.kind {
        *slot = Some(Box::new(live));
    }
    n
}

fn live_of(n: &Node) -> (f64, f64, [f64; 4], Affine) {
    let NodeKind::Path { live: Some(l), .. } = &n.kind else { panic!("not a live shape") };
    let LiveShape::Rectangle { w, h, radii, xf, .. } = &**l else { panic!("not a live rectangle") };
    (*w, *h, *radii, *xf)
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

fn near_xf(a: Affine, b: Affine) -> bool {
    a.as_coeffs().iter().zip(b.as_coeffs()).all(|(x, y)| near(*x, y))
}

/// Size and radius of a live rectangle, within rounding.
fn assert_live(n: &Node, w: f64, h: f64, r: f64) {
    let (lw, lh, radii, _) = live_of(n);
    assert!(near(lw, w) && near(lh, h) && radii.iter().all(|x| near(*x, r)), "{lw} × {lh} r {radii:?}, want {w} × {h} r {r}");
}

/// Each corner arc of a rounded rectangle's path, mapped by `back` (to undo a rotation),
/// spans `r` along x and y: the corner is a circular arc of radius `r`.
fn assert_round_corners(n: &Node, back: Affine, r: f64) {
    let NodeKind::Path { path, .. } = &n.kind else { panic!("not a path") };
    let a: Vec<Point> = path.subpaths[0].anchors.iter().map(|a| back * a.p).collect();
    assert_eq!(a.len(), 8, "a rounded rectangle");
    // Anchors 1→2, 3→4, 5→6 and 7→0 are the arcs.
    for (i, j) in [(1, 2), (3, 4), (5, 6), (7, 0)] {
        let (x, y) = ((a[j].x - a[i].x).abs(), (a[j].y - a[i].y).abs());
        assert!(near(x, r) && near(y, r), "corner spans {x} × {y}, want {r} × {r}");
    }
}

const KEEP_CORNERS: Scaling = Scaling {
    strokes: false,
    effects: None,
    keep_type_strokes: false,
    symbol_art_strokes: false,
    keep_corners: true,
    stretch_corners: false,
    patterns: false,
    pattern_frame: None,
    keep_fit_when_flat: false,
    repeater_extent: RepeaterExtent::Whole,
    repeater_choice: None,
    stroke_scale: None,
    keep_box_angle: false,
    start_corner_axes: false,
    keep_brush_spaces: false,
};

/// Transforms go together only when every choice is the same. The pattern frame and the stroke scale are told
/// apart by the caller.
#[test]
fn transforms_with_another_choice_do_not_go_together() {
    fn scale(_: &mut crate::Effect, _: f64) {}
    let plain = Scaling::default();
    let others: &[(&str, Scaling)] = &[
        ("strokes", Scaling { strokes: true, ..plain }),
        ("effects", Scaling { effects: Some(scale), ..plain }),
        ("keep_type_strokes", Scaling { keep_type_strokes: true, ..plain }),
        ("symbol_art_strokes", Scaling { symbol_art_strokes: true, ..plain }),
        ("keep_corners", Scaling { keep_corners: true, ..plain }),
        ("stretch_corners", Scaling { stretch_corners: true, ..plain }),
        ("patterns", Scaling { patterns: true, ..plain }),
        ("keep_fit_when_flat", Scaling { keep_fit_when_flat: true, ..plain }),
        ("repeater_extent", Scaling { repeater_extent: RepeaterExtent::All, ..plain }),
        ("repeater_choice", Scaling { repeater_choice: Some(true), ..plain }),
        ("keep_box_angle", Scaling { keep_box_angle: true, ..plain }),
        ("start_corner_axes", Scaling { start_corner_axes: true, ..plain }),
        ("keep_brush_spaces", Scaling { keep_brush_spaces: true, ..plain }),
    ];
    for (name, other) in others {
        assert_eq!([other.same_choices(other), other.same_choices(&plain), plain.same_choices(other)], [true, false, false], "{name}");
    }
    let placed = Scaling { pattern_frame: Some(Affine::scale(2.0)), stroke_scale: Some(3.0), ..plain };
    assert!(plain.same_choices(&placed));
}

#[test]
fn a_stroke_scale_replaces_the_mean_scale_for_weights_and_dashes() {
    let scaling = |strokes, stroke_scale| Scaling { strokes, stroke_scale, ..Scaling::default() };
    let a = Affine::scale_non_uniform(2.0, 8.0);
    assert_eq!(scaling(true, None).stroke_factor(a), Some(4.0));
    assert_eq!(scaling(true, Some(3.0)).stroke_factor(a), Some(3.0));
    assert_eq!(scaling(true, Some(1.0)).stroke_factor(a), None);
    assert_eq!(scaling(false, Some(3.0)).stroke_factor(a), None);
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    let mut n = Node::path(NodeId(1), square, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0));
    for item in &mut n.appearance.items {
        if let crate::AppearanceItem::Stroke(s) = item {
            s.dash = Some(crate::Dash { pattern: vec![4.0, 1.0], offset: 1.0, align_corners: false });
        }
    }
    n.transform(a, scaling(true, Some(3.0)));
    assert_eq!(n.geometric_bounds(), Some(Rect::new(0.0, 0.0, 20.0, 80.0)));
    let dash = n.appearance.items.iter().find_map(|i| match i {
        crate::AppearanceItem::Stroke(s) => s.dash.clone(),
        crate::AppearanceItem::Fill(_) => None,
    });
    assert_eq!(n.appearance.stroke_width(), 6.0);
    assert_eq!(dash, Some(crate::Dash { pattern: vec![12.0, 3.0], offset: 3.0, align_corners: false }));
}

#[test]
fn uneven_scales_keep_live_corners_circular() {
    // A 100 pt rounded square at (10, 10) stretched to 300 × 100 (#291).
    let mut n = live_rect(100.0, 100.0, 20.0, Affine::translate((10.0, 10.0)));
    let stretch = Affine::translate((10.0, 10.0)) * Affine::scale_non_uniform(3.0, 1.0) * Affine::translate((-10.0, -10.0));
    n.transform(stretch, KEEP_CORNERS);
    assert_live(&n, 300.0, 100.0, 20.0);
    assert!(near_xf(live_of(&n).3, Affine::translate((10.0, 10.0))), "the scale went into the size");
    let b = n.geometric_bounds().unwrap();
    assert!(near(b.x0, 10.0) && near(b.y0, 10.0) && near(b.x1, 310.0) && near(b.y1, 110.0), "{b:?}");
    assert_round_corners(&n, Affine::IDENTITY, 20.0);
    // Scale Corners on: the radius scales by the mean scale, still circular.
    let mut n = live_rect(100.0, 100.0, 20.0, Affine::IDENTITY);
    n.transform(Affine::scale_non_uniform(4.0, 1.0), Scaling::default());
    assert_live(&n, 400.0, 100.0, 40.0);
    assert_round_corners(&n, Affine::IDENTITY, 40.0);
    // Squashed below the radius, the short sides are fully round; stretched back, it returns.
    n.transform(Affine::scale_non_uniform(1.0, 0.5), KEEP_CORNERS);
    assert_round_corners(&n, Affine::IDENTITY, 25.0);
    n.transform(Affine::scale_non_uniform(1.0, 2.0), KEEP_CORNERS);
    assert_round_corners(&n, Affine::IDENTITY, 40.0);
}

/// Objects attached to a rounded rectangle that keeps its corners when scaled stay where the scale
/// takes them on the regenerated path, which is not twice as long when twice the size.
#[test]
fn objects_on_a_live_rectangle_follow_its_regenerated_path() {
    use crate::objects_on_path::{CENTER, ObjectsOnPath, stops};
    let path = live_rect(100.0, 100.0, 20.0, Affine::IDENTITY);
    let objects: Vec<Node> =
        (2..5).map(|i| Node::path(NodeId(i), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Default::default())).collect();
    let members: Vec<&Node> = objects.iter().collect();
    let rec = ObjectsOnPath { spacing: Some(20.0), start: 10.0, ..ObjectsOnPath::new(NodeId(1), &members, CENTER, 0.0) };
    let mut children = vec![Arc::new(path)];
    children.extend(objects.iter().cloned().map(Arc::new));
    let mut g = Node::new(NodeId(9), NodeKind::Group { children, clip: false });
    g.extras_mut().objects_on_path = Some(Box::new(rec));
    let path_of = |g: &Node| g.children().and_then(|c| c.first()).and_then(|p| p.path_data().cloned()).unwrap();
    let rec_of = |g: &Node| g.extras().objects_on_path.as_deref().cloned().unwrap();
    let r = rec_of(&g);
    let before = stops(&path_of(&g), 3, r.spacing, r.start).unwrap();
    let a = Affine::scale(2.0);
    g.transform(a, KEEP_CORNERS);
    assert_round_corners(&g.children().unwrap()[0], Affine::IDENTITY, 20.0);
    let r = rec_of(&g);
    let after = stops(&path_of(&g), 3, r.spacing, r.start).unwrap();
    for ((p, _), (q, _)) in before.iter().zip(&after) {
        assert!((a * *p).distance(*q) < 1e-6, "{p:?} went to {q:?}: {r:?}");
    }
}

#[test]
fn rotated_and_reflected_live_rectangles_scale_along_their_own_sides() {
    let place = Affine::translate((200.0, 100.0)) * Affine::rotate(30f64.to_radians());
    let mut n = live_rect(100.0, 50.0, 10.0, place);
    // Stretched along its own width, as a bounding-box drag of a rotated shape does.
    n.transform(place * Affine::scale_non_uniform(2.0, 1.0) * place.inverse(), KEEP_CORNERS);
    assert_live(&n, 200.0, 50.0, 10.0);
    assert!(near_xf(live_of(&n).3, place));
    assert_round_corners(&n, place.inverse(), 10.0);
    // A reflection stays in `xf`; the corners stay as they were.
    n.transform(Affine::scale_non_uniform(-1.0, 1.0), KEEP_CORNERS);
    assert_live(&n, 200.0, 50.0, 10.0);
    let xf = live_of(&n).3;
    assert!(near(xf.determinant(), -1.0));
    assert_round_corners(&n, xf.inverse(), 10.0);
}

#[test]
fn shears_cut_corners_in_the_document_and_moves_keep_the_transform() {
    // Scaling a rotated rectangle along the page axes shears it: its corners are cut on its
    // outline in the document, with its radii scaled by the mean scale (#12608).
    let rot = Affine::rotate(30f64.to_radians());
    let mut n = live_rect(100.0, 50.0, 10.0, rot);
    let a = Affine::scale_non_uniform(2.0, 1.0);
    n.transform(a, Scaling::default());
    let NodeKind::Path { path, live: Some(live), .. } = &n.kind else { panic!("not live") };
    assert_eq!(live_of(&n), (100.0, 50.0, [10.0; 4], a * rot));
    assert_eq!(*path, live.to_path());
    assert_eq!(crate::corners::tests::circular_arcs(path, 10.0 * 2f64.sqrt()), 4);
    let mut kept = live_rect(100.0, 50.0, 10.0, rot);
    kept.transform(a, KEEP_CORNERS);
    let NodeKind::Path { path, .. } = &kept.kind else { panic!("not a path") };
    assert_eq!(crate::corners::tests::circular_arcs(path, 10.0), 4);
    kept.transform(Affine::scale_non_uniform(1.5, 1.0), KEEP_CORNERS);
    let NodeKind::Path { path, .. } = &kept.kind else { panic!("not a path") };
    assert_eq!(crate::corners::tests::circular_arcs(path, 10.0), 4);
    // A file saved with an uneven scale in `xf` keeps its exact geometry when moved...
    let legacy = Affine::translate((5.0, 5.0)) * Affine::scale_non_uniform(2.0, 1.0);
    let mut n = live_rect(100.0, 100.0, 20.0, legacy);
    n.transform(Affine::translate((10.0, 0.0)), KEEP_CORNERS);
    assert_eq!(live_of(&n), (100.0, 100.0, [20.0; 4], Affine::translate((10.0, 0.0)) * legacy));
    // ...and once scaled, has document units and circular corners of its mean radius.
    n.transform(Affine::scale(2.0), Scaling::default());
    assert_live(&n, 400.0, 200.0, 20.0 * 2f64.sqrt() * 2.0);
    assert!(near(live_of(&n).3.determinant(), 1.0));
    assert_round_corners(&n, Affine::IDENTITY, 20.0 * 2f64.sqrt() * 2.0);
}

/// Art drawn under a placement stretches the cut corners of its live shapes with their outline. The shape
/// stays live where its corners stay circular, and where it has none.
#[test]
fn the_corners_of_a_live_shape_stretch_with_placed_art() {
    let placed = |n: &Node, a: Affine| {
        let mut n = n.clone();
        n.transform(a, Scaling { stretch_corners: true, ..Default::default() });
        n
    };
    let rounded = live_rect(100.0, 60.0, 10.0, Affine::IDENTITY);
    let shear = Affine::new([1.0, 0.0, 0.5, 1.0, 0.0, 0.0]);
    for a in [Affine::scale_non_uniform(4.0, 1.0), Affine::scale_non_uniform(-1.0, 2.0), shear] {
        let mut want = rounded.path_data().unwrap().clone();
        want.transform(a);
        let n = placed(&rounded, a);
        assert_eq!(n.path_data().unwrap(), &want, "{a:?}");
        assert!(n.live_shape().is_none(), "{a:?}: the shape cannot have these corners");
    }
    let turned = Affine::rotate(std::f64::consts::FRAC_PI_2) * Affine::scale(2.0);
    let n = placed(&rounded, turned);
    assert_live(&n, 200.0, 120.0, 20.0);
    assert_round_corners(&n, Affine::rotate(-std::f64::consts::FRAC_PI_2), 20.0);
    assert_live(&placed(&live_rect(100.0, 60.0, 0.0, Affine::IDENTITY), Affine::scale_non_uniform(4.0, 1.0)), 400.0, 60.0, 0.0);

    // A rectangle with an uneven scale in `xf` has elliptical corners before it is placed.
    let elliptical = live_rect(50.0, 80.0, 20.0, Affine::scale_non_uniform(4.0, 1.0));
    let mut want = elliptical.path_data().unwrap().clone();
    want.transform(Affine::scale(2.0));
    assert_eq!(placed(&elliptical, Affine::scale(2.0)).path_data().unwrap(), &want);
}

/// A rectangle saved with an uneven scale in `xf` (before #291) has elliptical corners; Live
/// Corners see and edit it in document units, with circular corners (#442).
#[test]
fn a_scale_left_in_the_transform_folds_into_the_size() {
    let legacy = Affine::translate((5.0, 5.0)) * Affine::scale_non_uniform(4.0, 1.0);
    let n = live_rect(50.0, 80.0, 20.0, legacy);
    let NodeKind::Path { live: Some(live), .. } = &n.kind else { panic!("not live") };
    let folded = live.folded();
    assert_eq!(live_of(&n).3, legacy, "folded() leaves the shape alone");
    let LiveShape::Rectangle { w, h, radii, xf, .. } = &folded else { panic!("not a rectangle") };
    // Drawn 200 × 80 with 80 × 20 corners; folded, the corners are circles of the mean radius.
    // test-lint: allow all-unguarded a rectangle has [f64; 4] radii
    assert!(near(*w, 200.0) && near(*h, 80.0) && radii.iter().all(|r| near(*r, 40.0)), "{w} × {h} r {radii:?}");
    assert!(near_xf(*xf, Affine::translate((5.0, 5.0))));
    let (a, b) = (folded.to_path().bounds().unwrap(), live.to_path().bounds().unwrap());
    assert!(near(a.x0, b.x0) && near(a.y0, b.y0) && near(a.x1, b.x1) && near(a.y1, b.y1), "same place and size: {a:?} {b:?}");
    let corners = crate::LiveCorners::of(&n).unwrap();
    assert_eq!(corners.style(&corners.all()).0, Some(40.0), "the radius in document units");
    // Nothing to fold: a moved, rotated or reflected rectangle and a sheared one stay as they are.
    let place = Affine::translate((5.0, 5.0)) * Affine::rotate(0.5) * Affine::scale_non_uniform(-1.0, 1.0);
    let shear = Affine::new([1.0, 0.0, 0.5, 1.0, 0.0, 0.0]);
    for xf in [place, shear] {
        let mut l = live_rect(100.0, 160.0, 20.0, xf);
        let NodeKind::Path { live: Some(live), .. } = &mut l.kind else { panic!("not live") };
        assert!(!live.fold_scale());
        assert_eq!(live_of(&l), (100.0, 160.0, [20.0; 4], xf));
    }
}

#[test]
fn default_transparency() {
    let p = || Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    assert!(p().has_default_transparency());
    let tweaks: [fn(&mut Node); 7] = [
        |n| n.opacity = 0.5,
        |n| n.blend = BlendMode::Multiply,
        |n| n.isolate = true,
        |n| n.knockout = Knockout::On,
        |n| n.knockout = Knockout::Off,
        |n| n.knockout_shape = true,
        |n| n.extras_mut().mask = Some(Box::new(OpacityMask::new(n.clone(), true))),
    ];
    for tweak in tweaks {
        let mut n = p();
        tweak(&mut n);
        assert!(!n.has_default_transparency(), "{n:?}");
    }
}

/// The opacity of a character fill or stroke that paints nothing is no transparency.
#[test]
fn character_paint_transparency_counts_only_active_paints() {
    use crate::{CharStyle, TextObject};
    use vectorcraft_color::{Color, Paint};
    let text = |style| Node::new(NodeId(1), NodeKind::Text(Box::new(TextObject::point(Point::new(0.0, 20.0), "Label", style))));
    assert!(!text(CharStyle::default()).shows_transparency());
    assert!(text(CharStyle { fill_opacity: 0.3, ..Default::default() }).shows_transparency());
    assert!(!text(CharStyle { fill: Paint::None, fill_opacity: 0.3, ..Default::default() }).shows_transparency());
    assert!(!text(CharStyle { stroke_opacity: 0.4, stroke_width: 2.0, ..Default::default() }).shows_transparency());
    assert!(!text(CharStyle { stroke_opacity: 0.4, stroke: Paint::solid(Color::BLACK), ..Default::default() }).shows_transparency());
    assert!(
        text(CharStyle { stroke_opacity: 0.4, stroke: Paint::solid(Color::BLACK), stroke_width: 2.0, ..Default::default() }).shows_transparency()
    );
}

#[test]
fn transform_group_recurses() {
    let p = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let mut g = Node::group(NodeId(1), vec![Arc::new(p)]);
    g.transform(Affine::scale(2.0), true);
    assert_eq!(g.geometric_bounds(), Some(Rect::new(0.0, 0.0, 20.0, 20.0)));
    let child = &g.children().unwrap()[0];
    assert_eq!(child.appearance.stroke_width(), 2.0);
}

/// A symbol instance in perspective keeps its picture moved by a transform, and loses its
/// projection when no invertible map of finite numbers draws the moved picture.
#[test]
fn a_projection_follows_the_transform_or_is_removed() {
    use craft_geom::{Homography, Point};
    let instance = |h: Homography| {
        let mut n = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        n.extras_mut().perspective =
            Some(Box::new(crate::PerspectiveAttachment { projection: Some(h.to_array()), ..crate::PerspectiveAttachment::new("left", 0.0) }));
        n
    };
    let projection = |n: &Node| n.extras().perspective.as_deref().and_then(|p| p.projection);
    // A move by 10 scaled by 1e307: moved by a scale by 10, the product overflows unless scaled down.
    let big = Homography([[1e307, 0.0, 1e308], [0.0, 1e307, 0.0], [0.0, 0.0, 1e307]]);
    let mut n = instance(big);
    n.transform(Affine::scale(10.0), false);
    let p = Point::new(3.0, 7.0);
    assert!(n.projection().unwrap().apply(p).unwrap().distance(Point::new(103.0, 7.0)) < 1e-9);
    // A move by 1e200 moved by a scale by 1e150 sends every point to about (1e350, 0).
    let far = Homography([[1.0, 0.0, 1e200], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
    let mut n = instance(far);
    n.transform(Affine::scale(1e150), false);
    assert_eq!(projection(&n), None);
    // A transform that is not invertible leaves the projection as it is, at any scale.
    let mut n = instance(far);
    n.transform(Affine::scale(0.0), false);
    assert_eq!(projection(&n), Some(far.to_array()));
    let mut n = instance(far);
    n.transform(Affine::new([1e-8, 2e-8, 2e-8, 4e-8, 0.0, 0.0]), false);
    assert_eq!(projection(&n), Some(far.to_array()));
    // A scale by 1e-8 is invertible: a move by 10 becomes a move by 1e-7.
    let ten = Homography::from_affine(Affine::translate((10.0, 0.0)));
    let mut n = instance(ten);
    n.transform(Affine::scale(1e-8), false);
    let q = n.projection().unwrap().apply(Point::new(3e-8, 7e-8)).unwrap();
    assert!(q.distance(Point::new(1.3e-7, 7e-8)) < 1e-20, "{q:?}");
}

#[test]
fn unplaced_gradients_pin_only_when_a_refit_would_differ() {
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, Paint};
    let grad = || Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let fresh = || Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), Appearance::basic(grad(), grad(), 2.0));
    let geoms = |n: &Node| match (n.appearance.fill_paint(), n.appearance.stroke_paint()) {
        (Paint::Gradient(f), Paint::Gradient(s)) => (f.geom, s.geom),
        _ => panic!("gradient fill and stroke"),
    };
    let mut n = fresh();
    n.transform(Affine::translate((10.0, 5.0)) * Affine::scale(2.0), true);
    assert_eq!(geoms(&n), (None, None), "moves and uniform scales keep refitting");
    let mut n = fresh();
    n.transform(Affine::rotate(std::f64::consts::FRAC_PI_2), false);
    let (f, s) = geoms(&n);
    // Fitted on the old bounds (strokes on the stroke-inflated box), then rotated: vertical.
    let mut want = GradientGeom::fit(GradientKind::Linear, Rect::new(0.0, 0.0, 100.0, 50.0), 0.0);
    want.transform(Affine::rotate(std::f64::consts::FRAC_PI_2), GradientKind::Linear);
    let f = f.unwrap();
    assert!(f.start.distance(want.start) < 1e-9 && f.end.distance(want.end) < 1e-9, "{f:?}");
    assert!((s.unwrap().length() - 102.0).abs() < 1e-9);
}

/// Area type or type on an open diagonal path, with gradient fill and stroke. With `placed`, both
/// gradients are pinned to a box away from the type path.
fn gradient_type_path_node(on_path: bool, placed: bool) -> Node {
    use crate::TextKind;
    use vectorcraft_color::{Gradient, GradientPaint};
    let mut t = TextObject::point(Point::new(20.0, 30.0), "Hi", Default::default());
    t.kind = if on_path {
        TextKind::OnPath {
            path: PathData::single(craft_geom::SubPath::polyline(&[Point::ZERO, Point::new(100.0, 50.0)], false)),
            start: 0.0,
            end: None,
        }
    } else {
        TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)) }
    };
    let grad = || Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let mut ap = Appearance::basic(grad(), grad(), 8.0);
    if placed {
        ap.pin_gradients(Rect::new(-80.0, -60.0, -10.0, -20.0));
    }
    t.type_path_paint = Some(Box::new(ap));
    Node::new(NodeId(2), NodeKind::Text(Box::new(t)))
}

/// Rotation pins fitted type path gradients to the original frame and stroke bounds, then
/// moves both gradients with the path. Gradients that were already placed keep their own vectors.
#[test]
fn type_path_gradients_follow_rotation() {
    let a = Affine::rotate(std::f64::consts::FRAC_PI_2);
    for on_path in [false, true] {
        for placed in [false, true] {
            let mut n = gradient_type_path_node(on_path, placed);
            let before = n.type_path_shape().unwrap();
            let bounds = before.geometric_bounds().unwrap();
            let stroke_bounds = before.appearance.stroke().unwrap().paint_bounds(bounds);
            let geoms: Vec<_> = before.appearance.gradients().zip([bounds, stroke_bounds]).map(|(g, b)| g.resolve(b)).collect();
            n.transform(a, false);
            let after = n.type_path_shape().unwrap();
            for (g, old) in after.appearance.gradients().zip(&geoms) {
                let moved = g.geom.expect("rotation pins the gradient");
                assert!(moved.start.distance(a * old.start) < 1e-9, "{on_path} {placed}: {moved:?}");
                assert!(moved.end.distance(a * old.end) < 1e-9, "{on_path} {placed}: {moved:?}");
            }
            assert_eq!(after.appearance.gradients().count(), geoms.len());
        }
    }
}

/// Gradients kept for a print plate follow a rotation and a move when the fills and strokes
/// themselves have no gradient, on an object and on a type path, placed or fitted to the bounds.
#[test]
fn plate_source_gradients_alone_follow_transforms() {
    use crate::appearance::AppearanceItem;
    use vectorcraft_color::{Gradient, GradientPaint};
    let grad = || Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let keep_sources = |ap: &mut Appearance| {
        for item in &mut ap.items {
            match item {
                AppearanceItem::Fill(f) => f.plate_source = Some(Box::new(std::mem::replace(&mut f.paint, Paint::None))),
                AppearanceItem::Stroke(s) => s.plate_source = Some(Box::new(std::mem::replace(&mut s.paint, Paint::solid(Color::BLACK)))),
            }
        }
    };
    for a in [Affine::rotate(std::f64::consts::FRAC_PI_2), Affine::translate((40.0, 30.0))] {
        for placed in [false, true] {
            for type_path in [false, true] {
                let mut n = if type_path {
                    gradient_type_path_node(false, placed)
                } else {
                    let mut ap = Appearance::basic(grad(), grad(), 8.0);
                    if placed {
                        ap.pin_gradients(Rect::new(-80.0, -60.0, -10.0, -20.0));
                    }
                    Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), ap)
                };
                // The object its fills and strokes paint: the type path, or the path itself.
                let painted = |n: &Node| if type_path { n.type_path_shape().unwrap() } else { n.clone() };
                match &mut n.kind {
                    NodeKind::Text(t) => keep_sources(t.type_path_paint.as_deref_mut().unwrap()),
                    _ => keep_sources(&mut n.appearance),
                }
                let drawn = |n: &Node| {
                    let shape = painted(n);
                    let bounds = shape.geometric_bounds().unwrap();
                    let stroke_bounds = shape.appearance.stroke().unwrap().paint_bounds(bounds);
                    assert_eq!(shape.appearance.gradients().count(), 0, "only the plate sources are gradients");
                    shape.appearance.drawing_gradients().zip([bounds, stroke_bounds]).map(|(g, b)| g.resolve(b)).collect::<Vec<_>>()
                };
                let before = drawn(&n);
                n.transform(a, false);
                let after = drawn(&n);
                assert_eq!((before.len(), after.len()), (2, 2));
                for (old, new) in before.iter().zip(&after) {
                    assert!(new.start.distance(a * old.start) < 1e-9, "{a:?} {placed} {type_path}: {new:?}");
                    assert!(new.end.distance(a * old.end) < 1e-9, "{a:?} {placed} {type_path}: {new:?}");
                }
            }
        }
    }
}

/// Rotation with a uniform scale pins type path gradients to the original paint bounds before
/// scaling stroke widths, then moves their vectors with the geometry.
#[test]
fn type_path_gradients_pin_before_scaling_strokes() {
    let a = Affine::rotate(std::f64::consts::FRAC_PI_2) * Affine::scale(2.0);
    for on_path in [false, true] {
        let mut n = gradient_type_path_node(on_path, false);
        let before = n.type_path_shape().unwrap();
        let bounds = before.geometric_bounds().unwrap();
        let stroke_bounds = before.appearance.stroke().unwrap().paint_bounds(bounds);
        let geoms: Vec<_> = before.appearance.gradients().zip([bounds, stroke_bounds]).map(|(g, b)| g.resolve(b)).collect();
        n.transform(a, Scaling { strokes: true, ..Default::default() });
        let after = n.type_path_shape().unwrap();
        assert!(after.appearance.stroke_width() > before.appearance.stroke_width());
        for (g, old) in after.appearance.gradients().zip(&geoms) {
            let moved = g.geom.expect("rotation pins the gradient before scaling strokes");
            assert!(moved.start.distance(a * old.start) < 1e-9, "{on_path}: {moved:?}");
            assert!(moved.end.distance(a * old.end) < 1e-9, "{on_path}: {moved:?}");
        }
        assert_eq!(after.appearance.gradients().count(), geoms.len());
    }
}

/// Flattening leaves fitted type path gradients unplaced only when requested. Already placed
/// gradients still follow the transform, and disabling the exception pins fitted gradients.
#[test]
fn flattening_type_paths_can_keep_gradient_fit() {
    let a = Affine::new([1.0, 0.0, 0.0, 0.0, 7.0, 9.0]);
    for on_path in [false, true] {
        for placed in [false, true] {
            for keep_fit_when_flat in [false, true] {
                let mut n = gradient_type_path_node(on_path, placed);
                let before = n.type_path_shape().unwrap();
                let bounds = before.geometric_bounds().unwrap();
                let stroke_bounds = before.appearance.stroke().unwrap().paint_bounds(bounds);
                let geoms: Vec<_> = before.appearance.gradients().zip([bounds, stroke_bounds]).map(|(g, b)| g.resolve(b)).collect();
                n.transform(a, Scaling { keep_fit_when_flat, ..Default::default() });
                let after = n.type_path_shape().unwrap();
                for (g, old) in after.appearance.gradients().zip(&geoms) {
                    if keep_fit_when_flat && !placed {
                        assert!(g.geom.is_none(), "a fitted gradient stays fitted on a flattened path");
                    } else {
                        let moved = g.geom.expect("a placed or pinned gradient stays placed");
                        assert!(moved.start.distance(a * old.start) < 1e-9, "{on_path} {placed} {keep_fit_when_flat}: {moved:?}");
                        assert!(moved.end.distance(a * old.end) < 1e-9, "{on_path} {placed} {keep_fit_when_flat}: {moved:?}");
                    }
                }
                assert_eq!(after.appearance.gradients().count(), geoms.len());
            }
        }
    }
}

#[test]
fn display_names() {
    let p = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    assert_eq!(p.display_name(), "<Path>");
    let l = Node::layer(NodeId(1), "Layer 1", LayerColor::Preset(0));
    assert_eq!(l.display_name(), "Layer 1");
}

#[test]
fn visual_bounds_include_stroke() {
    let mut p = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    p.appearance.stroke_mut().unwrap().join = crate::appearance::LineJoin::Round;
    assert_eq!(p.visual_bounds(), Some(Rect::new(-0.5, -0.5, 10.5, 10.5)));
}

/// A lone anchor 20 points right of a stroked square widens the path's geometric box, and its
/// visual box only where the stroke draws it: as the dot of a round or projecting cap on a closed
/// subpath. An open lone anchor, or a closed one under a butt cap, draws nothing.
#[test]
fn a_lone_anchor_widens_the_visual_box_only_where_its_cap_draws_a_dot() {
    use crate::appearance::LineCap;
    use craft_geom::{Point, SubPath};
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    let node = |closed: bool, cap: LineCap| {
        let mut subpaths = square.subpaths.clone();
        subpaths.push(SubPath::polyline(&[Point::new(30.0, 5.0)], closed));
        let mut p = Node::path(NodeId(2), PathData::new(subpaths), Appearance::default_art());
        let s = p.appearance.stroke_mut().unwrap();
        (s.cap, s.join) = (cap, crate::appearance::LineJoin::Round);
        p
    };
    for closed in [false, true] {
        for cap in [LineCap::Butt, LineCap::Round, LineCap::Square] {
            let p = node(closed, cap);
            let geometric = p.geometric_bounds().unwrap();
            let visual = p.visual_bounds().unwrap();
            assert!(geometric.x1 >= 30.0, "{closed} {cap:?}: the geometric box {geometric:?} leaves out the lone anchor");
            let dot = closed && cap != LineCap::Butt;
            assert_eq!(visual.x1 > 30.0, dot, "{closed} {cap:?}: the visual box {visual:?}");
            assert!(dot || visual.x1 < 11.0, "{closed} {cap:?}: the visual box {visual:?} reaches toward the lone anchor");
        }
    }
}

/// The dot a round or projecting cap draws for a closed lone anchor reaches half the stroke's
/// width round the anchor under every join, miter and bevel joins included, which measure the
/// stroke along its segments.
#[test]
fn a_lone_anchors_dot_reaches_half_the_stroke_width_under_every_join() {
    use crate::appearance::{LineCap, LineJoin};
    use craft_geom::{Point, SubPath};
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    for join in [LineJoin::Miter, LineJoin::Bevel, LineJoin::Round] {
        for cap in [LineCap::Butt, LineCap::Round, LineCap::Square] {
            let mut subpaths = square.subpaths.clone();
            subpaths.push(SubPath::polyline(&[Point::new(30.0, 5.0)], true));
            let mut p = Node::path(NodeId(2), PathData::new(subpaths), Appearance::default_art());
            let s = p.appearance.stroke_mut().unwrap();
            (s.cap, s.join, s.width) = (cap, join, 4.0);
            let visual = p.visual_bounds().unwrap();
            if cap == LineCap::Butt {
                assert!(visual.x1 < 13.0, "{join:?} {cap:?}: the visual box {visual:?} reaches toward a lone anchor that draws nothing");
            } else {
                assert!(visual.x1 >= 32.0 - 1e-9 && visual.y1 >= 10.0, "{join:?} {cap:?}: the visual box {visual:?} leaves out the dot's reach");
            }
        }
    }
}

/// A group's box from its members' boxes grows by the group's own strokes, leaves out members
/// without a box, and is `None` when none has one.
#[test]
fn visual_of_members_unions_the_members_and_grows_by_the_group_stroke() {
    let mut g = Node::group(NodeId(1), vec![]);
    g.appearance = Appearance::default_art().into();
    let (a, b) = (Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(20.0, 5.0, 30.0, 8.0));
    let o = g.appearance.outset();
    assert!(o > 0.0);
    assert_eq!(g.visual_of_members([Some(a), None, Some(b)].into_iter()), Some(Rect::new(0.0, 0.0, 30.0, 10.0).inflate(o, o)));
    assert_eq!(g.visual_of_members([None, None].into_iter()), None);
    assert_eq!(g.visual_of_members([].into_iter()), None);
}

/// A group's or layer's own miter-joined stroke is measured along its members' shapes, as a
/// path's is: a 10 pt stroke round a square reaches 5 pt past it, not the 50 pt a miter spike
/// could reach, through nested groups and in a turned frame too. It paints nothing round a hidden
/// member or an image.
#[test]
fn a_containers_own_miter_stroke_is_measured_along_its_members() {
    use vectorcraft_color::{Color, Paint};
    let path = |id, r: Rect| Arc::new(Node::path(NodeId(id), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
    let stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0);
    assert_eq!(stroke.outset(), 50.0, "a 10 pt miter-joined stroke can reach 50 pt");
    let stroked = |mut n: Node| {
        n.appearance = stroke.clone().into();
        n
    };
    let square = Rect::new(100.0, 100.0, 200.0, 200.0);
    let around = Some(Rect::new(95.0, 95.0, 205.0, 205.0));
    assert_eq!(stroked(Node::group(NodeId(1), vec![path(2, square)])).visual_bounds(), around, "a group");
    let nested = Node::group(NodeId(1), vec![Arc::new(Node::group(NodeId(3), vec![path(2, square)]))]);
    assert_eq!(stroked(nested.clone()).visual_bounds(), around, "a nested group");
    // Measured in a turned frame, as a box square to a turned selection is.
    let turned = stroked(nested).bounds_in(&crate::Document::new(400.0, 400.0).symbol_boxes(), Affine::rotate(std::f64::consts::FRAC_PI_2), true);
    let want = Rect::new(-205.0, 95.0, -95.0, 205.0);
    assert!(
        turned.is_some_and(|b| (b.x0 - want.x0).abs() + (b.y0 - want.y0).abs() + (b.x1 - want.x1).abs() + (b.y1 - want.y1).abs() < 1e-9),
        "{turned:?}"
    );
    let mut layer = Node::layer(NodeId(1), "Layer 1", LayerColor::Preset(0));
    if let NodeKind::Layer { children, .. } = &mut layer.kind {
        children.push(path(2, square));
    }
    assert_eq!(stroked(layer).visual_bounds(), around, "a layer");
    let mut hidden = (*path(3, Rect::new(100.0, 300.0, 200.0, 400.0))).clone();
    hidden.visible = false;
    let image = ImageObject {
        key: "k".into(),
        width: 10,
        height: 10,
        xf: Affine::translate((500.0, 100.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let kids = vec![path(2, square), Arc::new(hidden), Arc::new(Node::new(NodeId(4), NodeKind::Image(Box::new(image))))];
    assert_eq!(stroked(Node::group(NodeId(1), kids)).visual_bounds(), Some(Rect::new(95.0, 95.0, 510.0, 400.0)), "a hidden member and an image");
}

/// Type's visual bounds grow by how far its character strokes paint past the glyphs: half the
/// weight centred, the whole weight outside, nothing inside; scaled with the type.
#[test]
fn type_visual_bounds_grow_with_the_character_stroke() {
    use crate::appearance::StrokeAlign;
    use crate::text::{CharStyle, TextObject};
    let style = CharStyle { stroke: vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), stroke_width: 4.0, ..Default::default() };
    let mut t = TextObject::point(craft_geom::Point::new(0.0, 0.0), "Ab", style);
    t.xf = Affine::scale(2.0) * t.xf;
    let node = |t: &TextObject| Node::new(NodeId(1), NodeKind::Text(Box::new(t.clone())));
    let g = node(&t).geometric_bounds().unwrap();
    for (align, grow) in [(StrokeAlign::Center, 4.0), (StrokeAlign::Outside, 8.0), (StrokeAlign::Inside, 0.0)] {
        t.runs[0].style.stroke_align = align;
        assert_eq!(node(&t).visual_bounds(), Some(g.inflate(grow, grow)), "{align:?}");
    }
    t.runs[0].style.stroke = vectorcraft_color::Paint::None;
    assert_eq!(node(&t).visual_bounds(), Some(g), "no stroke, no growth");
}

#[test]
fn perspective_type_visual_bounds_use_the_larger_character_stroke_margin_on_both_axes() {
    use crate::text::{CharStyle, TextObject};
    let style = CharStyle { stroke: vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), stroke_width: 4.0, ..Default::default() };
    let mut t = TextObject::point(craft_geom::Point::new(0.0, 0.0), "Ab", style);
    t.xf = Affine::scale_non_uniform(3.0, 0.5) * t.xf;
    let margins = t.char_stroke_outsets();
    assert!(margins.x > margins.y);
    let mut n = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
    let flat = n.geometric_bounds().unwrap();
    assert_eq!(n.visual_bounds(), Some(flat.inflate(margins.x, margins.y)));

    let mut perspective = crate::PerspectiveAttachment::new("left", 0.0);
    perspective.projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.002, 0.0, 1.0]);
    n.extras_mut().perspective = Some(Box::new(perspective));
    let projected = n.geometric_bounds().unwrap();
    assert_ne!(projected, flat);
    // The canvas outlines strokes under uneven scaling and projects them with the glyphs.
    let h = n.projection().unwrap();
    let reach = h.map_rect_bbox(flat.inflate(margins.x, margins.y)).unwrap();
    let side = |near: f64, far: f64| near.max(far).max(margins.x);
    let (mx, my) = (side(projected.x0 - reach.x0, reach.x1 - projected.x1), side(projected.y0 - reach.y0, reach.y1 - projected.y1));
    assert!(mx > margins.x, "the projection widens the left side of the stroke");
    assert_eq!(n.visual_bounds(), Some(projected.inflate(mx, my)));
    // An envelope bends the type as its plane draws it, so its content reaches as far.
    let outset = crate::live::max_outset_enveloped(&[Arc::new(n)], None);
    assert!((outset - mx.max(my)).abs() < 1e-9, "{outset}, not {mx} or {my}");
}

/// Type stretched three times as wide as it is tall has character strokes that reach three times as far
/// across. A live object leaves room for that wider reach, also for type skewed so that the strokes
/// reach farthest at a slant, where it can turn the letters.
#[test]
fn live_objects_leave_room_for_the_wider_character_strokes_of_unevenly_scaled_type() {
    use crate::text::{CharStyle, TextObject};
    let style = CharStyle { stroke: vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), stroke_width: 4.0, ..Default::default() };
    let type_with = |xf: Affine| {
        let mut t = TextObject::point(craft_geom::Point::new(0.0, 0.0), "Ab", style.clone());
        t.xf = xf;
        [Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(t))))]
    };
    let wide = type_with(Affine::scale_non_uniform(3.0, 1.0));
    let (still, bent) = (crate::live::max_outset(&wide, None), crate::live::max_outset_enveloped(&wide, None));
    assert!((still - 6.0).abs() < 1e-9 && (bent - 6.0).abs() < 1e-9, "half of 4 pt, three times as wide: {still}, {bent}");
    // Turned by 45 degrees, the strokes reach 6 pt along the slant and less along both axes.
    let slanted = type_with(craft_geom::rotate_deg(45.0) * Affine::scale_non_uniform(3.0, 1.0));
    let margins = slanted[0].char_stroke_outsets();
    let along = margins.x.max(margins.y);
    let (still, turned) = (crate::live::max_outset(&slanted, None), crate::live::max_outset_turned(&slanted, None, true));
    assert!((still - along).abs() < 1e-9, "copies that lie as their source: {still}, not {along}");
    assert!(along < 5.0 && (turned - 6.0).abs() < 1e-9, "copies that turn: {turned}, past {along}");
    // Align to Path turns the steps of a blend, also along the lines between its keys.
    let blend = |orientation| {
        let spec = crate::BlendSpec { orientation, ..Default::default() };
        let children = vec![slanted[0].clone(), slanted[0].clone()];
        crate::live::max_outset(&[Arc::new(Node::new(NodeId(2), NodeKind::Blend { children, spec: Box::new(spec) }))], None)
    };
    let (still, turned) = (blend(crate::BlendOrientation::default()), blend(crate::BlendOrientation::AlignToPath));
    assert!((still - along).abs() < 1e-9 && (turned - 6.0).abs() < 1e-9, "steps on the page: {still}, on the path: {turned}");
}

/// A live object leaves room for the strokes that a clip group in it draws: those of its clipping path,
/// and not those of the art it clips.
#[test]
fn live_objects_leave_no_room_for_strokes_that_a_clip_cuts_off() {
    use vectorcraft_color::{Color, Paint};
    let square = |id, width: f64| {
        let stroke = if width > 0.0 { Paint::solid(Color::BLACK) } else { Paint::None };
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::basic(Paint::None, stroke, width)))
    };
    let outsets = |n: Arc<Node>| {
        let content = std::slice::from_ref(&n);
        [crate::live::max_outset(content, None), crate::live::max_outset_enveloped(content, None)]
    };
    let [path, _] = outsets(square(1, 10.0));
    assert!(path >= 5.0, "half of the 10 pt stroke on its own: {path}");
    let clip_group = |members: Vec<Arc<Node>>| Arc::new(Node::new(NodeId(3), NodeKind::Group { children: members, clip: true }));
    for (clip, member, want) in [(0.0, 40.0, 0.0), (10.0, 40.0, path), (10.0, 0.0, path)] {
        let members = vec![square(1, clip), square(2, member)];
        let mut layer = Node::layer(NodeId(3), "Layer", LayerColor::Preset(0));
        let NodeKind::Layer { children, clip: clips, .. } = &mut layer.kind else { panic!("a layer") };
        (*children, *clips) = (members.clone(), true);
        // Divide draws every piece of the layer's members, without the clip.
        let mut divided = layer.clone();
        divided.appearance.effects = vec![crate::Effect { id: "pathfinder.divide".into(), params: serde_json::json!({}), visible: true }];
        let mut trapped = layer.clone();
        trapped.appearance.effects = vec![crate::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true }];
        for (what, n) in [("group", clip_group(members)), ("layer", Arc::new(layer)), ("layer with Trap", Arc::new(trapped))] {
            assert_eq!(outsets(n), [want; 2], "a {what}: a clipping path with a stroke of {clip} pt over art with one of {member} pt");
        }
        let widest = outsets(square(2, clip.max(member)));
        assert_eq!(outsets(Arc::new(divided)), widest, "a layer with Divide: strokes of {clip} pt and {member} pt");
    }
    // Between an inside stroke and a centered one, the steps of a blend can paint past both keys, but not
    // past the clipping paths.
    let mut inside = Node::clone(&square(2, 40.0));
    inside.appearance.stroke_mut().unwrap().align = crate::StrokeAlign::Inside;
    let inside = Arc::new(inside);
    let blend = |keys: Vec<Arc<Node>>| Arc::new(Node::new(NodeId(4), NodeKind::Blend { children: keys, spec: Box::default() }));
    let [open, _] = outsets(blend(vec![inside.clone(), square(2, 40.0)]));
    assert!(open >= 20.0, "half of the 40 pt stroke of the steps: {open}");
    for (clip, want) in [(0.0, 0.0), (10.0, path)] {
        let keys = vec![clip_group(vec![square(1, clip), inside.clone()]), clip_group(vec![square(1, clip), square(2, 40.0)])];
        assert_eq!(outsets(blend(keys)), [want; 2], "a blend of clip groups whose clipping paths have a stroke of {clip} pt");
    }
}

/// Strokes outlined under uneven scaling grow with a projection that enlarges them, while their
/// contour distance stays in document units.
#[test]
fn perspective_type_visual_bounds_take_in_strokes_the_projection_enlarges() {
    use crate::color::{Color, ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    use crate::text::{CharStyle, TextObject};
    let contour = Paint::Gradient(Box::new(GradientPaint {
        contour: Some(ContourGradient { distance: 20.0, direction: ContourDirection::Outward, ..Default::default() }),
        ..GradientPaint::new(Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]))
    }));
    let style = CharStyle { stroke: contour, stroke_width: 4.0, ..Default::default() };
    let mut t = TextObject::point(craft_geom::Point::new(0.0, 0.0), "Ab", style);
    t.xf = Affine::scale_non_uniform(2.0, 3.0) * t.xf;
    let mut n = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
    let mut perspective = crate::PerspectiveAttachment::new("left", 0.0);
    perspective.projection = Some([4.0, 0.0, 0.0, 0.0, 4.0, 0.0, 0.0, 0.0, 1.0]);
    n.extras_mut().perspective = Some(Box::new(perspective));
    let projected = n.geometric_bounds().unwrap();
    // Half of the 4 pt weight, stretched 2 × and 3 ×, enlarged 4 ×, plus the 20 pt contour.
    let v = n.visual_bounds().unwrap();
    let grown = [projected.x0 - v.x0, v.x1 - projected.x1, projected.y0 - v.y0, v.y1 - projected.y1];
    for (got, want) in grown.into_iter().zip([36.0, 36.0, 44.0, 44.0]) {
        assert!((got - want).abs() < 1e-9, "grew {grown:?}, want 36 across and 44 down");
    }
}

/// Projected type keeps the full outward contour distance on fills and strokes at any scale.
#[test]
fn perspective_type_visual_bounds_keep_the_whole_contour_distance() {
    use crate::color::{Color, ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    use crate::text::{CharStyle, TextObject};
    let contour = Paint::Gradient(Box::new(GradientPaint {
        contour: Some(ContourGradient { distance: 20.0, direction: ContourDirection::Outward, ..Default::default() }),
        ..GradientPaint::new(Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]))
    }));
    let fill = CharStyle { fill: contour.clone(), ..Default::default() };
    let stroke = CharStyle { stroke: contour, stroke_width: 4.0, ..Default::default() };
    for (style, scale, grow, flat_grow) in [(fill, 0.25, 20.0, 5.0), (stroke.clone(), 0.25, 20.5, 5.5), (stroke, 2.0, 24.0, 44.0)] {
        let mut t = TextObject::point(craft_geom::Point::new(0.0, 0.0), "Ab", style);
        t.xf = Affine::scale(scale) * t.xf;
        let mut n = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
        let flat = n.geometric_bounds().unwrap();
        assert_eq!(n.visual_bounds(), Some(flat.inflate(flat_grow, flat_grow)), "unprojected type scales the contour");

        let mut perspective = crate::PerspectiveAttachment::new("left", 0.0);
        perspective.projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.002, 0.0, 1.0]);
        n.extras_mut().perspective = Some(Box::new(perspective));
        let projected = n.geometric_bounds().unwrap();
        assert_eq!(n.visual_bounds(), Some(projected.inflate(grow, grow)), "projected type keeps the contour distance");
    }
}

/// A group holding a path, a compound, an image and a nested group, as a file writes it.
fn nested_group() -> Node {
    let path = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let image = ImageObject { key: "k".into(), width: 2, height: 3, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    let inner = Node::new(NodeId(5), NodeKind::Group { children: vec![Arc::new(path(6))], clip: true });
    let compound = Node::new(NodeId(3), NodeKind::Compound { children: vec![Arc::new(path(4))], rule: FillRule::EvenOdd });
    let kids = vec![Arc::new(path(2)), Arc::new(compound), Arc::new(Node::new(NodeId(7), NodeKind::Image(Box::new(image)))), Arc::new(inner)];
    Node::new(NodeId(1), NodeKind::Group { children: kids, clip: false })
}

#[test]
fn kinds_read_back_with_type_first_or_anywhere() {
    let n = nested_group();
    let json = serde_json::to_string(&n).unwrap();
    assert!(json.contains(r#""kind":{"type":"group","children":["#), "written with `type` first: {json}");
    assert_eq!(serde_json::from_str::<Node>(&json).unwrap(), n);
    // Through a JSON value, whose keys are sorted: `type` comes after `children`.
    let v = serde_json::to_value(&n).unwrap();
    assert_eq!(serde_json::from_value::<Node>(v.clone()).unwrap(), n);
    assert_eq!(serde_json::from_str::<Node>(&v.to_string()).unwrap(), n);
    // `type` last, in the middle, and keys a newer version added (ignored, as before).
    let kind = r#"{"children":[],"x":{"deep":[1,2]},"clip":true,"type":"group"}"#;
    assert_eq!(serde_json::from_str::<NodeKind>(kind).unwrap(), NodeKind::Group { children: vec![], clip: true });
    let kind = r#"{"symbol":"S","type":"symbolinstance","later":1,"xf":[1,0,0,1,5,6]}"#;
    assert_eq!(serde_json::from_str::<NodeKind>(kind).unwrap(), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::translate((5.0, 6.0)) });
    let kind = r#"{"width":2,"type":"image","key":"k","height":3,"xf":[1,0,0,1,0,0]}"#;
    assert!(matches!(serde_json::from_str::<NodeKind>(kind).unwrap(), NodeKind::Image(i) if i.key == "k" && i.height == 3));
    // Defaults as before.
    let NodeKind::Layer { printable, preview, template, .. } =
        serde_json::from_str(r#"{"type":"layer","color":{"Preset":0},"children":[]}"#).unwrap()
    else {
        panic!("a layer")
    };
    assert!(printable && preview && !template);
}

#[test]
fn bad_kinds_are_errors() {
    for bad in [r#"{"children":[]}"#, r#"{"type":"nothing"}"#, r#"{"type":"group"}"#, r#"{"type":3,"children":[]}"#, r#"[]"#, r#""group""#] {
        assert!(serde_json::from_str::<NodeKind>(bad).is_err(), "{bad}");
    }
}

/// #3587: [`with_node_budget`] counts every object read, nested ones included, refuses the one past
/// it with a message naming the budget, and is gone once its reading is done.
#[test]
fn objects_are_read_within_the_node_budget() {
    let group = Node::group(NodeId(1), vec![Arc::new(Node::group(NodeId(2), vec![])), Arc::new(Node::group(NodeId(3), vec![]))]);
    let json = serde_json::to_string(&group).unwrap();
    let read = || serde_json::from_str::<Node>(&json);
    assert_eq!(with_node_budget(3, read).unwrap(), group, "three objects fit a budget of three");
    let why = with_node_budget(2, read).unwrap_err().to_string();
    assert!(why.contains("more than 2 objects"), "{why}");
    assert_eq!(read().unwrap(), group, "no budget outside a read");
    // A budget left by a read that failed doesn't carry over to the next one.
    assert!(with_node_budget(1, read).is_err());
    assert!(with_node_budget(3, read).is_ok());
}

/// A document read in chunks may hold the objects of one for each of them. Those past the first
/// chunk's need free memory, and the error names what ran out.
#[cfg(not(target_family = "wasm"))]
#[test]
fn objects_past_the_first_chunk_need_free_memory() {
    use crate::source::{Chunks, SPARE_MEMORY, SourceError, with_free};
    let group = Node::group(NodeId(1), (2..=6).map(|id| Arc::new(Node::group(NodeId(id), vec![]))).collect());
    let json = serde_json::to_string(&group).unwrap();
    let read = |max, chunks, free| {
        with_free(Some(free), None, || with_node_budget_in_chunks(max, Chunks::of(chunks, 1), || serde_json::from_str::<Node>(&json)))
    };
    assert_eq!(read(6, 1, 0).unwrap(), group, "one chunk's objects need no look at the memory");
    assert_eq!(read(2, 3, SPARE_MEMORY + (1 << 20)).unwrap(), group);
    let why = read(2, 2, SPARE_MEMORY + (1 << 20)).unwrap_err().to_string();
    assert!(why.contains("more than 4 objects"), "{why}");
    let why = read(2, 3, SPARE_MEMORY).unwrap_err().to_string();
    assert!(why.contains(&SourceError::Memory.to_string()), "{why}");
}

/// An Intertwine member's areas of tier 2 and up are written and read back, and each one counts
/// against [`with_node_budget`] as an object does, so a file of many empty areas is refused.
#[test]
fn intertwine_tiers_are_read_within_the_node_budget() {
    let mut n = Node::group(NodeId(1), vec![]);
    let area = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
    n.extras_mut().intertwine_tiers = vec![PathData::default(), area];
    let json = serde_json::to_string(&n).unwrap();
    assert!(json.contains("\"intertwine_tiers\""), "{json}");
    let read = || serde_json::from_str::<Node>(&json);
    assert_eq!(with_node_budget(3, read).unwrap(), n, "the object and its two areas fit a budget of three");
    let why = with_node_budget(2, read).unwrap_err().to_string();
    assert!(why.contains("more than 2 objects"), "{why}");
    let plain = serde_json::to_string(&Node::group(NodeId(1), vec![])).unwrap();
    assert!(!plain.contains("intertwine_tiers"), "an object without tiers writes none: {plain}");
}

/// #3587: fields read before an object's `type` are buffered value by value within
/// [`with_buffered_value_budget`], each counted once: a group read back from the buffer buffers
/// its own fields again without counting them twice. VectorCraft writes `type` first, which
/// buffers nothing.
#[test]
fn fields_before_the_type_are_buffered_within_the_value_budget() {
    let reordered = r#"{"id":1,"kind":{"children":[{"id":2,"kind":{"children":[],"type":"group"}}],"type":"group"}}"#;
    let read = |json: &str| serde_json::from_str::<Node>(json);
    // The children's array, the inner object, its id, its kind, the kind's empty children and
    // its type: six values.
    assert!(with_buffered_value_budget(6, || read(reordered)).is_ok());
    let why = with_buffered_value_budget(5, || read(reordered)).unwrap_err().to_string();
    assert!(why.contains("more than 5 values before its type"), "{why}");
    let written = serde_json::to_string(&Node::group(NodeId(1), vec![Arc::new(Node::group(NodeId(2), vec![]))])).unwrap();
    assert!(with_buffered_value_budget(0, || read(&written)).is_ok(), "a saved object buffers nothing: {written}");
    assert!(read(reordered).is_ok(), "no budget outside a read");
}

#[test]
fn repeat_kind_rejects_duplicate_type_tags() {
    let read = serde_json::from_str::<crate::RepeatKind>;
    assert!(matches!(read(r#"{"hSpacing":1,"vSpacing":2,"type":"grid","futureField":true}"#).unwrap(), crate::RepeatKind::Grid { .. }));
    for json in [
        r#"{"type":"grid","hSpacing":1,"vSpacing":2,"type":"mirror"}"#,
        r#"{"hSpacing":1,"type":"grid","type":"grid","vSpacing":2}"#,
        r#"{"type":"repeater","type":"grid"}"#,
        r#"{"type":"grid","hSpacing":1,"vSpacing":2,"typ\u0065":"mirror"}"#,
    ] {
        let why = read(json).unwrap_err().to_string();
        assert!(why.contains("duplicate field `type`"), "{json}: {why}");
    }
}

#[test]
fn node_kind_rejects_duplicate_type_tags() {
    let json = r#"{"id":1,"kind":{"type":"group","children":[],"type":"compound"}}"#;
    let why = serde_json::from_str::<Node>(json).unwrap_err().to_string();
    assert!(why.contains("duplicate field `type`"), "{json}: {why}");
}

#[test]
fn reordered_node_rejects_duplicate_type_tags_in_buffered_maps() {
    for json in [
        r#"{"id":1,"kind":{"children":[{"id":2,"kind":{"type":"group","children":[],"type":"compound"}}],"type":"group"}}"#,
        r#"{"id":1,"kind":{"children":[{"id":2,"kind":{"type":"repeat","kind":{"type":"mirror","hSpacing":1,"vSpacing":2,"type":"grid"},"source":[]}}],"type":"group"}}"#,
    ] {
        let why = serde_json::from_str::<Node>(json).unwrap_err().to_string();
        assert!(why.contains("duplicate field `type`"), "{json}: {why}");
    }
}

/// A compound path's path is its members' paths one after another, open and closed, empty
/// members and single anchors included.
#[test]
fn compound_stroke_path_is_its_members_in_order() {
    use craft_geom::{Anchor, PathData, SubPath};
    let open = PathData::single(SubPath::new([(0.0, 0.0), (5.0, 1.0), (9.0, 7.0)].map(|(x, y)| Anchor::corner(Point::new(x, y))).to_vec(), false));
    let lone = PathData::single(SubPath::new(vec![Anchor::corner(Point::new(3.0, 3.0))], false));
    let members =
        [shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 2.0)), open, PathData::default(), lone, shapes::ellipse(Rect::new(10.0, 10.0, 20.0, 16.0))];
    let mut expected = craft_geom::BezPath::new();
    for pd in &members {
        expected.extend(pd.to_bezpath());
    }
    let children = members.iter().enumerate().map(|(i, pd)| Arc::new(Node::path(NodeId(i as u64 + 1), pd.clone(), Appearance::default()))).collect();
    let n = Node::new(NodeId(99), NodeKind::Compound { children, rule: craft_geom::FillRule::EvenOdd });
    let bp = n.stroke_path().unwrap();
    assert_eq!(bp.elements(), expected.elements());
    assert!(!bp.elements().is_empty());
}

/// The sublayers in [`guide_layers`]'s chain, each inside the one before.
const GUIDE_CHAIN: u64 = 30;

/// How many children the layers of [`guide_layers`] hold: the layer's 6, 1 in the sublayer
/// without a guide, 2 at each of the two places the shared sublayer lies, the innermost
/// sublayer's 2 and 3 in each sublayer around it.
const GUIDE_LAYER_CHILDREN: usize = 6 + 1 + 2 * 2 + 2 + (GUIDE_CHAIN as usize - 1) * 3;

/// How many ruler guides the layers of [`guide_layers`] hold: one in each sublayer of the chain,
/// one at each place the shared sublayer lies and the layer's own.
const GUIDE_LAYER_GUIDES: usize = GUIDE_CHAIN as usize + 2 + 1;

/// A layer holding, in order: [`GUIDE_CHAIN`] sublayers, each inside the one before and holding an
/// object and a ruler guide; a sublayer with an object only; a sublayer with an object and a
/// guide; an object; that last sublayer again; and a guide. Guides differ in direction, artboard
/// and lock. Returns the layer, the sublayer without a guide and the one that lies twice.
fn guide_layers() -> (Node, Arc<Node>, Arc<Node>) {
    let rect = |id| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
    let guide = |id: u64| {
        let kind = NodeKind::RulerGuide { vertical: id.is_multiple_of(2), pos: id as f64, angle: 0.0, artboard: id.is_multiple_of(3).then_some(7) };
        let mut g = Node::new(NodeId(id), kind);
        g.locked = id.is_multiple_of(5);
        Arc::new(g)
    };
    let sublayer = |id, children: Vec<Arc<Node>>| {
        let mut l = Node::layer(NodeId(id), "Sub", LayerColor::Preset(1));
        if let Some(ch) = l.children_mut() {
            *ch = children;
        }
        Arc::new(l)
    };
    let mut chain = sublayer(100, vec![rect(150), guide(200)]);
    for depth in 1..GUIDE_CHAIN {
        chain = sublayer(100 + depth, vec![rect(600 + depth), chain, guide(300 + depth)]);
    }
    let still = sublayer(500, vec![rect(501)]);
    let twice = sublayer(510, vec![rect(511), guide(512)]);
    let mut layer = Node::layer(NodeId(1), "Layer", LayerColor::Preset(0));
    if let Some(ch) = layer.children_mut() {
        *ch = vec![chain, Arc::clone(&still), Arc::clone(&twice), rect(2), Arc::clone(&twice), guide(3)];
    }
    (layer, still, twice)
}

/// Whether `a` and `b` hold the same children, none of them copied.
fn same_children(a: &Node, b: &Node) -> bool {
    let (a, b) = (a.children().unwrap(), b.children().unwrap());
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| Arc::ptr_eq(a, b))
}

/// Stripping the ruler guides of a layer looks at each child of the layer and of its sublayers
/// once, however deep the sublayers nest. The art and its order stay, a sublayer without a guide is
/// not copied, and a copy of the layer held elsewhere keeps its guides.
#[test]
fn stripping_ruler_guides_looks_at_each_child_of_nested_layers_once() {
    use std::cell::Cell;
    let (whole, still, twice) = guide_layers();
    let ids = |n: &Node| {
        let mut out = vec![];
        n.walk(&mut |c| out.push(c.id));
        out
    };
    let mut art = vec![];
    whole.walk(&mut |c| {
        if !c.is_ruler_guide() {
            art.push(c.id);
        }
    });
    assert_eq!(ids(&whole).len(), art.len() + GUIDE_LAYER_GUIDES);

    let mut n = whole.clone();
    let looked = Cell::new(0_usize);
    let pick = |c: &Node| {
        looked.set(looked.get() + 1);
        c.is_ruler_guide()
    };
    let held = super::ops::held_guides(&n, &pick).unwrap();
    assert_eq!(looked.get(), GUIDE_LAYER_CHILDREN, "each child of the layers is looked at once");
    super::ops::strip_held(&mut n, held);
    assert_eq!(looked.get(), GUIDE_LAYER_CHILDREN, "removing looks at nothing again");
    assert_eq!(ids(&n), art, "the art stays, in its order");
    let ch = n.children().unwrap();
    assert!(Arc::ptr_eq(&ch[1], &still), "a sublayer without a guide is not copied");
    assert!(Arc::ptr_eq(&ch[3], &whole.children().unwrap()[3]), "an object is not copied");
    assert!(!Arc::ptr_eq(&ch[2], &twice) && !Arc::ptr_eq(&ch[4], &twice) && !Arc::ptr_eq(&ch[2], &ch[4]));
    assert_eq!(
        (ch[2].children().map(Vec::len), ch[4].children().map(Vec::len)),
        (Some(1), Some(1)),
        "a sublayer lying twice is stripped at both places"
    );
    // The copies held elsewhere (an undo step's, say) keep their guides.
    assert_eq!(twice.children().map(Vec::len), Some(2));
    assert_eq!(ids(&whole).len(), art.len() + GUIDE_LAYER_GUIDES);

    // The method strips the same guides.
    let mut same = whole.clone();
    same.strip_ruler_guides();
    assert_eq!(same, n);
    assert!(Arc::ptr_eq(&same.children().unwrap()[1], &still));
    // With no guide left there is nothing to remove, and nothing is copied.
    let before = n.clone();
    n.strip_ruler_guides();
    assert!(same_children(&n, &before));
    let mut empty = Node::layer(NodeId(900), "Empty", LayerColor::Preset(0));
    empty.strip_ruler_guides();
    assert_eq!(empty.children().map(Vec::len), Some(0));
    // Only a layer holds ruler guides: a group is left as it is, on its own and in a layer.
    let mut group = Node::group(NodeId(901), vec![Arc::clone(&twice)]);
    assert!(super::ops::held_guides(&group, &Node::is_ruler_guide).is_none());
    group.strip_ruler_guides();
    assert!(Arc::ptr_eq(&group.children().unwrap()[0], &twice));
    let group = Arc::new(group);
    let mut around = Node::layer(NodeId(902), "Around", LayerColor::Preset(0));
    around.children_mut().unwrap().push(Arc::clone(&group));
    around.strip_ruler_guides();
    assert!(Arc::ptr_eq(&around.children().unwrap()[0], &group));
}

/// Changing the positions of the ruler guides of a layer looks at each child of the layer and of
/// its sublayers once, however deep the sublayers nest. Each guide is changed once, in the order
/// the guides lie in, and keeps everything else about it; the art is unchanged, a sublayer without
/// a guide is not copied, and a copy of the layer held elsewhere keeps its positions.
#[test]
fn mapping_ruler_guide_positions_looks_at_each_child_of_nested_layers_once() {
    use std::cell::Cell;
    let (whole, still, twice) = guide_layers();
    let mut lines = vec![];
    whole.walk(&mut |c| {
        if let NodeKind::RulerGuide { vertical, pos, .. } = c.kind {
            lines.push((vertical, pos));
        }
    });
    assert_eq!(lines.len(), GUIDE_LAYER_GUIDES);
    assert!(lines.iter().any(|l| l.0) && lines.iter().any(|l| !l.0), "guides in both directions");

    let mut n = whole.clone();
    let looked = Cell::new(0_usize);
    let pick = |c: &Node| {
        looked.set(looked.get() + 1);
        c.is_ruler_guide()
    };
    let held = super::ops::held_guides(&n, &pick).unwrap();
    assert_eq!(looked.get(), GUIDE_LAYER_CHILDREN, "each child of the layers is looked at once");
    let mut seen = vec![];
    super::ops::map_held(&mut n, held, &mut |vertical: &mut bool, pos: &mut f64, _: &mut f64| {
        seen.push((*vertical, *pos));
        *pos = *pos * 2.0 + 1.0;
    });
    assert_eq!(looked.get(), GUIDE_LAYER_CHILDREN, "changing looks at nothing again");
    assert_eq!(seen, lines, "each guide once, in the order the guides lie in");

    // The same nodes in the same order: a guide differs in its position alone, and the art not
    // at all.
    let (mut was, mut now) = (vec![], vec![]);
    whole.walk(&mut |c| was.push(c));
    n.walk(&mut |c| now.push(c));
    assert_eq!(was.len(), now.len());
    for (a, b) in was.into_iter().zip(now) {
        if a.is_layer() {
            assert_eq!((b.id, b.is_layer(), b.children().map(Vec::len)), (a.id, true, a.children().map(Vec::len)));
            continue;
        }
        let mut want = a.clone();
        if let NodeKind::RulerGuide { pos, .. } = &mut want.kind {
            *pos = *pos * 2.0 + 1.0;
        }
        assert_eq!(b, &want);
    }
    let ch = n.children().unwrap();
    assert!(Arc::ptr_eq(&ch[1], &still), "a sublayer without a guide is not copied");
    assert!(Arc::ptr_eq(&ch[3], &whole.children().unwrap()[3]), "an object is not copied");
    assert!(!Arc::ptr_eq(&ch[2], &twice) && !Arc::ptr_eq(&ch[4], &twice) && !Arc::ptr_eq(&ch[2], &ch[4]));
    // The copy held elsewhere keeps its position.
    assert!(matches!(twice.children().unwrap()[1].kind, NodeKind::RulerGuide { pos, .. } if pos == 512.0));

    // The method changes the same guides, each once.
    let mut same = whole.clone();
    let mut calls = 0;
    same.map_ruler_guide_positions(&mut |_, pos| {
        calls += 1;
        *pos = *pos * 2.0 + 1.0;
    });
    assert_eq!((calls, &same), (GUIDE_LAYER_GUIDES, &n));
    assert!(Arc::ptr_eq(&same.children().unwrap()[1], &still));
    // A function that leaves the positions as they are is still called on each guide.
    let mut kept = whole.clone();
    let mut calls = 0;
    kept.map_ruler_guide_positions(&mut |_, _| calls += 1);
    assert_eq!((calls, &kept), (GUIDE_LAYER_GUIDES, &whole));
    // A layer without a guide, an empty layer and a group: nothing to change, nothing copied.
    let mut bare = whole.clone();
    bare.strip_ruler_guides();
    let before = bare.clone();
    let mut calls = 0;
    bare.map_ruler_guide_positions(&mut |_, _| calls += 1);
    assert!(same_children(&bare, &before));
    let mut empty = Node::layer(NodeId(900), "Empty", LayerColor::Preset(0));
    empty.map_ruler_guide_positions(&mut |_, _| calls += 1);
    let mut group = Node::group(NodeId(901), vec![Arc::clone(&twice)]);
    group.map_ruler_guide_positions(&mut |_, _| calls += 1);
    assert!(Arc::ptr_eq(&group.children().unwrap()[0], &twice));
    assert_eq!(calls, 0);
}

/// `try_walk` visits in `walk`'s order and visits nothing after the node that breaks it: not its
/// children, its later siblings or its ancestors' later siblings.
#[test]
fn try_walk_ends_at_the_break() {
    use std::ops::ControlFlow;
    let leaf = |id| Arc::new(Node::group(NodeId(id), vec![]));
    let inner = Node::group(NodeId(2), vec![leaf(3), leaf(4), leaf(5)]);
    let root = Node::group(NodeId(1), vec![Arc::new(inner), leaf(6), leaf(7)]);
    let mut all = vec![];
    root.walk(&mut |n| all.push(n.id));
    let mut seen = vec![];
    assert_eq!(
        root.try_walk(&mut |n| {
            seen.push(n.id);
            ControlFlow::<()>::Continue(())
        }),
        ControlFlow::Continue(())
    );
    assert_eq!(seen, all, "without a break it visits what walk visits, in the same order");
    seen.clear();
    let flow = root.try_walk(&mut |n| {
        seen.push(n.id);
        if n.id == NodeId(3) { ControlFlow::Break(n.id) } else { ControlFlow::Continue(()) }
    });
    assert_eq!(flow, ControlFlow::Break(NodeId(3)));
    assert_eq!(seen, [NodeId(1), NodeId(2), NodeId(3)]);
}

/// A clip group's clipping path is its marked member, wherever it is, else its first member. A
/// path keeps the mark in its kind; other objects keep it in their extras, which files don't write.
#[test]
fn a_clipping_path_is_the_marked_member_else_the_first() {
    let rect = |id: u64, x: f64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 4.0, 2.0)), Appearance::default_art()));
    // A path keeps it in its kind, with no extras.
    let mut p = (*rect(1, 0.0)).clone();
    p.set_clipping_path(true);
    assert!(p.is_clipping_path() && matches!(p.kind, NodeKind::Path { clipping: true, .. }) && p.extras_box().is_none());
    p.set_clipping_path(false);
    assert!(!p.is_clipping_path());
    // A compound path keeps it in its extras, which go when it comes off; files don't write it.
    let mut c = Node::new(NodeId(2), NodeKind::Compound { children: vec![rect(3, 0.0)], rule: FillRule::NonZero });
    c.set_clipping_path(true);
    assert!(c.is_clipping_path() && c.extras().clipping);
    let back: Node = serde_json::from_value(serde_json::to_value(&c).unwrap()).unwrap();
    assert!(!back.is_clipping_path());
    c.set_clipping_path(false);
    assert!(!c.is_clipping_path() && c.extras_box().is_none());
    // A path that carries the mark in its extras (made from another object) is marked, and taking
    // it off clears it there too.
    let mut q = (*rect(4, 0.0)).clone();
    q.extras_mut().clipping = true;
    assert!(q.is_clipping_path());
    let back: Node = serde_json::from_value(serde_json::to_value(&q).unwrap()).unwrap();
    assert!(matches!(back.kind, NodeKind::Path { clipping: true, .. }));
    q.set_clipping_path(false);
    assert!(!q.is_clipping_path() && q.extras_box().is_none());
    // Which member clips.
    let mut g = Node::group(NodeId(10), vec![rect(11, 0.0), rect(12, 5.0), rect(13, 10.0)]);
    assert_eq!(g.clipping_path_index(), None, "a plain group doesn't clip");
    g.set_clips(true);
    assert_eq!(g.clipping_path_index(), Some(0), "no mark: the first member");
    if let Some(ch) = g.children_mut() {
        Arc::make_mut(&mut ch[2]).set_clipping_path(true);
    }
    assert_eq!(g.clipping_path_index(), Some(2), "the marked member, though it is on top");
    assert_eq!(g.clipping_path().map(|c| c.id), Some(NodeId(13)));
    let mut empty = Node::group(NodeId(20), vec![]);
    empty.set_clips(true);
    assert!(empty.clipping_path().is_none());
    // A clipping layer whose first member is a ruler guide holds no art to clip by.
    let mut l = Node::layer(NodeId(30), "Layer 1", LayerColor::Preset(0));
    if let Some(ch) = l.children_mut() {
        ch.push(Arc::new(Node::new(NodeId(31), NodeKind::RulerGuide { vertical: true, pos: 0.0, artboard: None, angle: 0.0 })));
    }
    l.set_clips(true);
    assert_eq!(l.clipping_path_index(), None);
}

/// Measured without its guides (while Lock Guides or Hide Guides leaves them out), a clip group
/// keeps its clipping path though it is a guide, wherever it sits among the members: here on top.
/// The other guides go.
#[test]
fn measured_without_guides_a_clip_keeps_its_clipping_path_on_top() {
    let path = |id: u64, x: f64, guide: bool| {
        let mut p = Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 4.0, 2.0)), Appearance::default_art());
        if let NodeKind::Path { guide: g, .. } = &mut p.kind {
            *g = guide;
        }
        p
    };
    let mut clip = path(103, 10.0, true);
    clip.set_clipping_path(true);
    let mut g = Node::group(NodeId(100), vec![Arc::new(path(101, 0.0, true)), Arc::new(path(102, 5.0, false)), Arc::new(clip)]);
    g.set_clips(true);
    let out = g.without_guides().expect("a guide is left out");
    let ids: Vec<NodeId> = out.children().unwrap().iter().map(|c| c.id).collect();
    assert_eq!(ids, [NodeId(102), NodeId(103)], "the guide below the art goes, the clipping path on top stays");
    assert_eq!(out.clipping_path().map(|c| c.id), Some(NodeId(103)));
}

/// After an edit of one node in a list of 1,000, `changed_nodes` gives that node and a new one
/// with their counterparts, and looks a counterpart up for those two only: the 999 nodes that are
/// the same nodes in the same places are passed over by their pointers.
#[test]
fn changed_nodes_looks_up_only_the_nodes_that_changed() {
    let leaf = |id| Arc::new(Node::group(NodeId(id), vec![]));
    let before: Vec<Arc<Node>> = (0..1000).map(leaf).collect();
    let mut after = before.clone();
    let mut edited = (*after[500]).clone();
    edited.name = Some("edited".into());
    after[500] = Arc::new(edited);
    after.push(leaf(5000));
    COUNTERPART_LOOKUPS.with(|c| c.set(0));
    let changed: Vec<_> = changed_nodes(&before, &after).map(|(i, a, b)| (i, a.id, b.map(|b| b.id))).collect();
    assert_eq!(changed, [(500, NodeId(500), Some(NodeId(500))), (1000, NodeId(5000), None)]);
    assert_eq!(COUNTERPART_LOOKUPS.with(|c| c.get()), 2);
}

/// Only the nodes between the unchanged start and the unchanged end of a list of 1,000 are listed by
/// their ids: none for a node that was added, wherever it is, the node itself for one that was taken
/// out, and the eleven between the two places for one that moved.
#[test]
fn changed_nodes_lists_only_what_lies_between_the_changes() {
    let leaf = |id| Arc::new(Node::group(NodeId(id), vec![]));
    let before: Vec<Arc<Node>> = (0..1000).map(leaf).collect();
    let changed = |after: &[Arc<Node>]| {
        COUNTERPART_LOOKUPS.with(|c| c.set(0));
        COUNTERPARTS_LISTED.with(|c| c.set(0));
        let changed: Vec<_> = changed_nodes(&before, after).map(|(i, a, b)| (i, a.id.0, b.map(|b| b.id.0))).collect();
        (changed, COUNTERPART_LOOKUPS.with(|c| c.get()), COUNTERPARTS_LISTED.with(|c| c.get()))
    };
    for at in [0, 500, 1000] {
        let mut after = before.clone();
        after.insert(at, leaf(5000));
        assert_eq!(changed(&after), (vec![(at, 5000, None)], 1, 0), "a node added at {at}");
    }
    for (at, listed) in [(0, 1), (500, 1), (999, 0)] {
        let mut after = before.clone();
        after.remove(at);
        assert_eq!(changed(&after), (vec![], listed, listed), "the node at {at} taken out");
    }
    let mut after = before.clone();
    let moved = after.remove(100);
    after.insert(110, moved);
    assert_eq!(changed(&after), (vec![], 11, 11), "a node that moved ten places");
    let mut after = before.clone();
    after[500] = leaf(5000);
    assert_eq!(changed(&after), (vec![(500, 5000, None)], 1, 1), "a node in the place of another");
}

/// The nodes that are not wanted are passed over: no counterpart is looked for when only they moved,
/// and a wanted node that moved past them still finds its own.
#[test]
fn changed_nodes_where_finds_a_node_that_moved_past_unwanted_ones() {
    let leaf = |id| Arc::new(Node::group(NodeId(id), vec![]));
    let before: Vec<Arc<Node>> = (0..1000).map(leaf).collect();
    let changed = |after: &[Arc<Node>]| {
        COUNTERPART_LOOKUPS.with(|c| c.set(0));
        COUNTERPARTS_LISTED.with(|c| c.set(0));
        let wanted = |n: &Node| n.id == NodeId(3);
        let changed: Vec<_> = changed_nodes_where(&before, after, wanted).map(|(i, a, b)| (i, a.id.0, b.map(|b| b.id.0))).collect();
        (changed, COUNTERPART_LOOKUPS.with(|c| c.get()), COUNTERPARTS_LISTED.with(|c| c.get()))
    };
    let mut after = before.clone();
    after[10..].rotate_left(1);
    assert_eq!(changed(&after), (vec![], 0, 0), "an unwanted node that moved to the end");
    let mut edited = (*before[3]).clone();
    edited.locked = true;
    let mut after = before.clone();
    after.remove(3);
    after.insert(8, Arc::new(edited));
    assert_eq!(changed(&after), (vec![(8, 3, Some(3))], 1, 6), "a wanted node that changed and moved up");
    let mut after = before.clone();
    let moved = after.remove(3);
    after.insert(8, moved);
    assert_eq!(changed(&after), (vec![], 1, 6), "a wanted node that only moved up");
}

/// A node that moved to another place in the list is paired with itself by its id and left out
/// when it is the same node; a changed node that moved is paired with its old node, and a node
/// that is gone from the list gives nothing.
#[test]
fn changed_nodes_pairs_moved_nodes_by_id() {
    let leaf = |id| Arc::new(Node::group(NodeId(id), vec![]));
    let before = vec![leaf(1), leaf(2), leaf(3), leaf(4)];
    let mut edited = (*before[0]).clone();
    edited.locked = true;
    let after = vec![Arc::clone(&before[2]), Arc::clone(&before[1]), Arc::new(edited)];
    let changed: Vec<_> = changed_nodes(&before, &after).map(|(i, a, b)| (i, a.id, b.map(|b| b.id))).collect();
    assert_eq!(changed, [(2, NodeId(1), Some(NodeId(1)))]);
    assert!(changed_nodes(&[], &after).map(|(_, _, b)| b).all(|b| b.is_none()), "every node is new against an empty list");
    assert_eq!(changed_nodes(&[], &after).count(), 3);
}

/// Translation moves SVG filter origins on type paths, including fill and stroke effects,
/// by the same transform used for an ordinary path's appearance.
#[test]
fn type_path_svg_filter_origins_follow_translation() {
    let a = Affine::translate((17.0, -9.0));
    for on_path in [false, true] {
        let mut n = gradient_type_path_node(on_path, false);
        let NodeKind::Text(t) = &mut n.kind else { panic!("not text") };
        let ap = t.type_path_paint.as_deref_mut().unwrap();
        let effect = crate::Effect { id: Appearance::SVG_FILTER.into(), params: serde_json::json!({"origin": [3.0, 5.0]}), visible: true };
        ap.effects.push(effect.clone());
        for item in &mut ap.items {
            item.effects_mut().push(effect.clone());
        }
        let mut path = Node::path(NodeId(3), t.type_path_outline().unwrap(), t.type_path_paint.as_deref().unwrap().clone());
        n.transform(a, Scaling::default());
        path.transform(a, Scaling::default());
        let after = n.type_path_shape().unwrap();
        let effects = after.appearance.effects.iter().chain(after.appearance.items.iter().flat_map(|i| i.effects().iter()));
        for effect in effects {
            assert_eq!(effect.params["origin"], serde_json::json!([20.0, -4.0]));
        }
        assert_eq!(after.appearance, path.appearance);
    }
}

/// Clipping marks survive on their intended containers, with old files and wrong kinds staying plain.
#[test]
fn clipping_marks_read_only_for_their_container_kind() {
    let path = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let plain = Node::group(NodeId(2), vec![Arc::new(path.clone())]);
    let mut clip = plain.clone();
    clip.set_clips(true);
    let frame = Node::path(NodeId(4), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
    let paint = Node::group(NodeId(3), vec![Arc::new(clip.clone()), Arc::new(frame)]);
    for (node, overlap, wrapper, paint_bounds) in
        [(path, false, false, false), (plain, true, false, false), (clip, false, true, false), (paint, true, false, true)]
    {
        let mut value = serde_json::to_value(&node).unwrap();
        let old: Node = serde_json::from_value(value.clone()).unwrap();
        assert!(!old.extras().clip_intersect && !old.extras().clip_wrapper && old.extras().clip_paint_bounds.is_none(), "old files have no marks");
        value["clip_intersect"] = true.into();
        value["clip_wrapper"] = true.into();
        value["clip_paint_bounds"] = serde_json::json!({"clip": NodeId(2), "paint": [NodeId(4)]});
        let back: Node = serde_json::from_value(value.clone()).unwrap();
        assert_eq!((back.extras().clip_intersect, back.extras().clip_wrapper), (overlap, wrapper));
        assert_eq!(back.clip_paint_bounds().is_some(), paint_bounds);
        let roundtrip: Node = serde_json::from_value(serde_json::to_value(&back).unwrap()).unwrap();
        assert_eq!(roundtrip, back);
        if paint_bounds {
            let copy = crate::Document::new(10.0, 10.0).reid(&back);
            let bounds = copy.clip_paint_bounds().unwrap();
            let children = copy.children().unwrap();
            assert_eq!(bounds.clip, children[0].id);
            assert_eq!(bounds.paint, vec![children[1].id]);
            let read = || serde_json::from_value::<Node>(value.clone());
            assert!(with_node_budget(5, read).is_ok(), "four objects and one paint reference");
            assert!(with_node_budget(4, read).is_err(), "the paint reference counts against the budget");
        }
        value["clip_intersect"] = "invalid".into();
        assert!(serde_json::from_value::<Node>(value).is_err(), "malformed marks fail to read");
    }
}

/// A node whose kind changed in place keeps only the marks its new kind holds: the overlap mark
/// on a plain group, the Release and raised copy marks on a clip group, the symbol art mark on
/// either, and the corners and embedded profile on an image. A native file reads back the same
/// marks.
#[test]
fn marks_of_other_kinds_drop_and_reading_drops_the_same() {
    let image = ImageObject { key: "k".into(), width: 2, height: 2, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    let path = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let mut clip = Node::group(NodeId(1), vec![Arc::new(path.clone())]);
    clip.set_clips(true);
    let quad = Box::new([Point::new(0.0, 0.0), Point::new(1.0, 0.0), Point::new(2.0, 2.0), Point::new(0.0, 1.0)]);
    // (kind, keeps the overlap mark, keeps the Release mark, keeps the image marks)
    let cases = [
        (path.kind.clone(), false, false, false),
        (NodeKind::Group { children: vec![], clip: false }, true, false, false),
        (clip.kind, false, true, false),
        (NodeKind::Image(Box::new(image)), false, false, true),
    ];
    for (kind, overlap, wrapper, image_marks) in cases {
        let mut n = Node::new(NodeId(5), kind);
        {
            let mut e = n.extras_mut();
            (e.clip_intersect, e.clip_wrapper, e.embedded_profile, e.image_quad) = (true, true, true, Some(quad.clone()));
            e.raised_copy = true;
            e.instance_art = true;
        }
        let saved = serde_json::to_value(&n).unwrap();
        n.drop_marks_of_other_kinds();
        let e = n.extras();
        let what = format!("{:?}", n.kind);
        assert_eq!((e.clip_intersect, e.clip_wrapper, e.raised_copy), (overlap, wrapper, wrapper), "{what}");
        assert_eq!(e.instance_art, overlap || wrapper, "{what}: groups keep the symbol art mark");
        assert_eq!(e.embedded_profile, image_marks, "{what}");
        assert_eq!(e.image_quad, image_marks.then(|| quad.clone()), "{what}");
        // A file reads back the same marks, except an image's corners, which it also checks
        // against the image's pixels.
        let read: Node = serde_json::from_value(saved).unwrap();
        let r = read.extras();
        assert_eq!((r.clip_intersect, r.clip_wrapper, r.embedded_profile), (overlap, wrapper, image_marks), "{what}: read");
        assert_eq!(r.raised_copy, wrapper, "{what}: read");
        assert_eq!(r.instance_art, overlap || wrapper, "{what}: read, groups keep the symbol art mark");
        if !image_marks {
            assert!(r.image_quad.is_none(), "{what}: read");
        }
    }
    // Corners alone on a path are cleared too.
    let mut cornered = path.clone();
    cornered.extras_mut().image_quad = Some(quad);
    cornered.drop_marks_of_other_kinds();
    assert_eq!(cornered, path, "a path holds no image corners");
    // A node with no marks stays as it is.
    let mut plain = path.clone();
    plain.drop_marks_of_other_kinds();
    assert_eq!(plain, path);
}

/// The parts a clipping path paints share its mask, and pieces of its fills and strokes share
/// those of their group. A mask with other options, a disabled one, one that a single object uses
/// and those in the art of another mask are not shared.
#[test]
fn the_parts_of_a_clipping_path_share_its_masks() {
    let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 2.0)), Appearance::default_art());
    let mask = OpacityMask::new(square(1), true);
    let mut path = square(2);
    path.extras_mut().mask = Some(Box::new(mask.clone()));
    let paint = path.clip_paint();
    let (fill, stroke) = (Arc::new(paint.fill.unwrap()), Arc::new(paint.stroke.unwrap()));
    let shared = OpacityMask::shared_by([&fill, &stroke]);
    assert_eq!(shared.len(), 1);
    assert_eq!(shared[&mask.id()].len(), 2);
    assert!(OpacityMask::shared_by([&fill]).is_empty(), "one part draws its mask once");

    let mut pieces = Node::group(NodeId(3), vec![Arc::new(Node::group(NodeId(4), vec![Arc::new(path.clone())]))]);
    pieces.extras_mut().clip_pieces = true;
    let paint = pieces.clip_paint();
    let parts = [Arc::new(paint.fill.unwrap()), Arc::new(paint.stroke.unwrap())];
    assert_eq!(OpacityMask::shared_by(&parts)[&mask.id()].len(), 2, "the piece in each part");

    let changed = [
        ("clip", OpacityMask { clip: false, ..mask.clone() }),
        ("invert", OpacityMask { invert: true, ..mask.clone() }),
        ("disabled", OpacityMask { disabled: true, ..mask.clone() }),
    ];
    for (what, m) in changed {
        let other = (*stroke).clone().with_mask(Some(Box::new(m)));
        assert!(OpacityMask::shared_by([&fill, &Arc::new(other)]).is_empty(), "{what}");
    }

    let mut outer = [square(5), square(6)];
    for n in &mut outer {
        n.extras_mut().mask = Some(Box::new(OpacityMask::new(path.clone(), true)));
    }
    assert!(OpacityMask::shared_by(&outer.map(Arc::new)).is_empty(), "the masks in the art of two masks");
}

/// The fills of a clipping path whose Crop Marks go with its strokes keep their raster effects around all their
/// copies when a document with them as an object of its own is saved and opened. Other objects have no such field.
#[test]
fn fills_without_their_crop_marks_keep_their_copies_together_when_saved() {
    use vectorcraft_color::{Color, Paint};

    let look = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 1.0);
    let mut clip = Node::path(NodeId(5), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)), look);
    let effect = |id: &str, params: serde_json::Value| crate::Effect { id: id.into(), params, visible: true };
    let offset = effect("path.offsetPath", serde_json::json!({"offset": 4}));
    clip.appearance.items.iter_mut().filter(|i| i.is_fill()).for_each(|i| i.effects_mut().push(offset.clone()));
    clip.appearance.effects.push(effect(crate::marks::CROP_MARKS, serde_json::json!({})));
    clip.set_clipping_path(true);

    let fill = clip.clip_paint().fill.expect("the fill");
    assert!(fill.extras().copies_together && !fill.appearance.has_crop_marks());
    let saved = serde_json::to_value(&fill).unwrap();
    assert!(Node::from_value(saved).unwrap().extras().copies_together);
    assert_eq!(serde_json::to_value(&clip).unwrap().get("copies_together"), None);
}

#[test]
fn clip_paint_keeps_the_identity_of_frames_with_no_fill_copy() {
    use crate::text::{CharStyle, TextKind, TextObject};
    use vectorcraft_color::{Color, Paint};

    let set_identity = |n: &mut Node, name: &str| {
        n.name = Some(name.into());
        n.edit_attrs(|a| {
            a.url = "https://example.com/story".into();
            a.image_map = ImageMap::Polygon;
            a.data.push(("role".into(), name.into()));
        });
    };
    let frame = |id: u64, name: &str, fill: Paint| {
        let style = CharStyle { fill, stroke: Paint::solid(Color::BLACK), stroke_width: 1.0, ..Default::default() };
        let mut text = TextObject::point(craft_geom::Point::ORIGIN, "Ab", style);
        text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)) };
        let mut node = Node::new(NodeId(id), NodeKind::Text(Box::new(text)));
        set_identity(&mut node, name);
        Arc::new(node)
    };
    let both = frame(3, "Both", Paint::solid(Color::BLACK));
    let stroke_only = frame(4, "Stroke only", Paint::None);
    let nested = Node::group(NodeId(2), vec![both.clone(), stroke_only.clone()]);
    let mut story = Node::group(NodeId(1), vec![Arc::new(nested)]);
    set_identity(&mut story, "Story");
    story.extras_mut().clip_pieces = true;

    let mut paint = story.clip_paint();
    paint.keep_shared_stroke_links();
    let fill = paint.fill.unwrap();
    let stroke = paint.stroke.unwrap();
    let fill_frames = fill.children().unwrap()[0].children().unwrap();
    let stroke_frames = stroke.children().unwrap()[0].children().unwrap();
    assert_eq!(fill_frames.len(), 1);
    assert_eq!(stroke_frames.len(), 2);
    let link = ObjectAttributes { url: "https://example.com/story".into(), image_map: ImageMap::Polygon, ..Default::default() };
    for (original, fill, stroke) in [(&story, &fill, &stroke), (both.as_ref(), fill_frames[0].as_ref(), stroke_frames[0].as_ref())] {
        assert_eq!(fill.name, original.name);
        assert_eq!(fill.extras().attrs, original.extras().attrs);
        assert_eq!(stroke.name, None);
        assert_eq!(stroke.extras().attrs.as_deref(), Some(&link));
    }
    assert_eq!(stroke_frames[1].name, stroke_only.name);
    assert_eq!(stroke_frames[1].extras().attrs, stroke_only.extras().attrs);
}

/// A clipping path that is a group of type paints its members' frames, fills and strokes when it is marked as a group of
/// pieces, each part holding the members that have it, and nothing without the mark.
#[test]
fn a_marked_group_of_type_paints_as_its_members_do() {
    use crate::text::{CharStyle, TextKind, TextObject};
    use vectorcraft_color::{Color, Paint};

    let black = || Paint::solid(Color::BLACK);
    let frame = |id: u64, fill: Paint, stroke: Paint, framed: bool| {
        let style = CharStyle { fill, stroke, stroke_width: 1.0, ..Default::default() };
        let mut t = TextObject::point(craft_geom::Point::ORIGIN, "Ab", style);
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)) };
        t.type_path_paint = framed.then(|| Box::new(Appearance::basic(black(), Paint::None, 0.0)));
        Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t))))
    };
    let mut hidden = frame(6, black(), black(), true);
    Arc::make_mut(&mut hidden).visible = false;
    let members = vec![frame(2, black(), Paint::None, false), frame(3, Paint::None, black(), true), frame(4, black(), black(), false), hidden];
    let mut group = Node::group(NodeId(1), members);
    group.name = Some("Story".into());
    group.extras_mut().wrap = Some(crate::TextWrap { offset: 3.0, invert: false });
    assert!(!group.clips_as_type());
    let paint = group.clip_paint();
    assert!(paint.background.is_none() && paint.fill.is_none() && paint.stroke.is_none(), "{paint:?}");

    group.extras_mut().clip_pieces = true;
    assert!(group.clips_as_type());
    let paint = group.clip_paint();
    // The members of a part that show, with whether they are type.
    let shown = |part: &Option<Node>| -> Vec<(u64, bool)> {
        let part = part.as_ref().unwrap();
        assert!(!part.extras().clip_pieces && part.extras().wrap.is_none(), "{part:?}");
        part.children().unwrap().iter().filter(|c| c.visible).map(|c| (c.id.0, matches!(c.kind, NodeKind::Text(_)))).collect()
    };
    assert_eq!(shown(&paint.background), [(3, false)], "the painted frame, as a path");
    assert_eq!(shown(&paint.fill), [(2, true), (4, true)]);
    assert_eq!(shown(&paint.stroke), [(3, true), (4, true)]);
    assert_eq!(paint.background.unwrap().name, None, "the characters have the name");

    // A path among the type paints its fill below the clipped art and its stroke above it.
    let path = Node::path(NodeId(8), shapes::rectangle(Rect::new(0.0, 0.0, 9.0, 9.0)), Appearance::default_art());
    group.children_mut().unwrap().push(Arc::new(path));
    let paint = group.clip_paint();
    let looks = [&paint.fill, &paint.stroke].map(|part| {
        let last = part.as_ref().unwrap().children().unwrap().last().unwrap();
        (last.id.0, last.appearance.has_drawn_fill(), last.appearance.has_drawn_stroke())
    });
    assert_eq!(looks, [(8, true, false), (8, false, true)]);

    let mut plain = Node::group(NodeId(5), vec![Arc::new(Node::path(NodeId(7), Default::default(), Appearance::default_art()))]);
    plain.extras_mut().clip_pieces = true;
    assert!(!plain.clips_as_type(), "a group of pieces without type");
}

#[test]
fn a_marked_group_keeps_path_paint_in_its_own_pass() {
    use crate::text::{CharStyle, TextObject};
    use vectorcraft_color::{Color, Paint};

    let black = Paint::solid(Color::BLACK);
    let style = CharStyle { fill: black.clone(), stroke: black.clone(), stroke_width: 1.0, ..Default::default() };
    let text = TextObject::point(Point::ORIGIN, "Ab", style);
    let text = Node::new(NodeId(2), NodeKind::Text(Box::new(text)));
    let rect = shapes::rectangle(Rect::new(0.0, 0.0, 9.0, 9.0));
    let filled = Node::path(NodeId(3), rect.clone(), Appearance::basic(black.clone(), Paint::None, 1.0));
    let stroked = Node::path(NodeId(4), rect, Appearance::basic(Paint::None, black, 1.0));
    let mut group = Node::group(NodeId(1), vec![Arc::new(text), Arc::new(filled), Arc::new(stroked)]);
    group.extras_mut().clip_pieces = true;

    let paint = group.clip_paint();
    let fill = paint.fill.unwrap();
    let stroke = paint.stroke.unwrap();
    let fill_members = fill.children().unwrap();
    let stroke_members = stroke.children().unwrap();
    assert!(fill_members[1].appearance.has_drawn_fill());
    assert!(stroke_members[2].appearance.has_drawn_stroke());
    assert!(!fill_members[2].appearance.has_drawn_stroke(), "a paintless fill row does not bring a stroke into the fill pass");
    assert!(!stroke_members[1].appearance.has_drawn_fill(), "a paintless stroke row does not bring a fill into the stroke pass");
}

/// The hidden stroke of a piece goes with its fill, for the effects around the pieces that take its width, but
/// not under a plug-in effect alone, which is given hidden rows as it is given those that show. A hidden fill
/// beside a stroke stays out under any plug-in effect.
#[test]
fn hidden_rows_of_a_piece_stay_out_of_the_other_pass_under_a_plug_in_effect() {
    use vectorcraft_color::{Color, Paint};

    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0);
    let mut filled = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 9.0, 9.0)), look);
    let mut stroked = filled.clone();
    stroked.id = NodeId(3);
    filled.appearance.stroke_mut().unwrap().visible = false;
    stroked.appearance.fill_mut().unwrap().visible = false;
    let nested = Node::group(NodeId(4), vec![Arc::new(filled), Arc::new(stroked)]);
    let mut pieces = Node::group(NodeId(1), vec![Arc::new(nested)]);
    pieces.extras_mut().clip_pieces = true;
    // How many rows each piece of a part has.
    let rows = |part: Option<Node>| {
        let mut found = vec![];
        part.unwrap().walk(&mut |n| {
            if n.path_data().is_some() {
                found.push((n.id.0, n.appearance.items.len()));
            }
        });
        found
    };
    let effect = |id: &str| crate::Effect { id: id.into(), params: serde_json::json!({}), visible: true };
    let (plugin, outline) = (effect("plugin.test.pieces"), effect("path.outlineStroke"));
    // The effects, and how many rows the filled piece has in the fills and the stroked one in the strokes.
    for (effects, filled, stroked) in [(vec![], 2, 2), (vec![plugin.clone()], 1, 1), (vec![plugin, outline], 2, 1)] {
        let ids: Vec<String> = effects.iter().map(|e| e.id.clone()).collect();
        pieces.appearance.effects = effects;
        let paint = pieces.clip_paint();
        assert_eq!(rows(paint.fill), [(2, filled), (3, 1)], "{ids:?}");
        assert_eq!(rows(paint.stroke), [(3, stroked)], "{ids:?}");
    }
}

/// In a document separated for one plate, an overprinting row without a paint counts as one that
/// draws, so a path in a marked group has it in the part for its own kind of row only.
#[test]
fn a_marked_group_on_a_plate_keeps_paintless_overprinting_rows_in_their_own_pass() {
    use crate::text::{CharStyle, TextObject};
    use vectorcraft_color::{Color, Paint};

    let black = Paint::solid(Color::BLACK);
    let style = CharStyle { fill: black.clone(), stroke: black.clone(), stroke_width: 1.0, ..Default::default() };
    let text = Node::new(NodeId(2), NodeKind::Text(Box::new(TextObject::point(Point::ORIGIN, "Ab", style))));
    let rect = shapes::rectangle(Rect::new(0.0, 0.0, 9.0, 9.0));
    let mut filled = Node::path(NodeId(3), rect.clone(), Appearance::basic(black.clone(), Paint::None, 1.0));
    filled.appearance.stroke_mut().unwrap().overprint = true;
    let mut stroked = Node::path(NodeId(4), rect, Appearance::basic(Paint::None, black, 1.0));
    stroked.appearance.fill_mut().unwrap().overprint = true;
    let mut group = Node::group(NodeId(1), vec![Arc::new(text), Arc::new(filled), Arc::new(stroked)]);
    group.extras_mut().clip_pieces = true;

    // Each path of a part, with whether each of its rows is a fill.
    let rows = |part: &Node| -> Vec<(u64, Vec<bool>)> {
        part.children().unwrap()[1..].iter().map(|n| (n.id.0, n.appearance.items.iter().map(|i| i.is_fill()).collect())).collect()
    };
    let paint = group.clip_paint_on(true);
    assert_eq!(rows(&paint.fill.unwrap()), [(3, vec![true]), (4, vec![true])], "the fill part holds no stroke row");
    assert_eq!(rows(&paint.stroke.unwrap()), [(3, vec![false]), (4, vec![false])], "the stroke part holds no fill row");
}

/// The ids of `n` and the objects in it that have text wrap options, with those options.
fn text_wraps(n: &Node) -> Vec<(u64, crate::TextWrap)> {
    let mut found = vec![];
    n.walk(&mut |c| found.extend(c.extras().wrap.map(|w| (c.id.0, w))));
    found
}

/// What replaces a path takes its text wrap once, and what replaces a group or an object without a
/// text wrap keeps the ones it holds.
#[test]
fn a_replacement_takes_the_text_wrap_of_its_source() {
    let wrap = crate::TextWrap { offset: 9.0, invert: true };
    let own = crate::TextWrap { offset: 2.0, invert: false };
    let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 2.0)), Appearance::default_art());
    let art = || {
        let mut part = square(3);
        part.extras_mut().wrap = Some(own);
        Node::group(NodeId(1), vec![Arc::new(Node::group(NodeId(2), vec![Arc::new(part)]))])
    };

    let mut path = square(10);
    let mut group = Node::group(NodeId(11), vec![]);
    let mut plain = art();
    assert!(!plain.take_text_wrap(&path));
    assert_eq!(text_wraps(&plain), [(3, own)], "the path has no text wrap");

    for n in [&mut path, &mut group] {
        n.extras_mut().wrap = Some(wrap);
    }
    let mut parts = art();
    assert!(!parts.take_text_wrap(&path));
    assert_eq!(text_wraps(&parts), [(1, wrap)]);
    let mut members = art();
    assert!(!members.take_text_wrap(&group));
    assert_eq!(text_wraps(&members), [(1, wrap), (3, own)]);
}

/// Art of a symbol instance keeps the wrap objects inside it working, so it goes without the
/// instance's options when it has some. The instance's options replace those of the art itself, and
/// the objects inside keep theirs.
#[test]
fn symbol_art_with_wrap_objects_inside_keeps_them_in_place_of_the_instances() {
    let (outer, own) = (crate::TextWrap { offset: 9.0, invert: true }, crate::TextWrap::default());
    let mut instance = Node::new(NodeId(20), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY });
    instance.extras_mut().wrap = Some(outer);
    let square = || Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 2.0)), Appearance::default_art());
    let mut wrapped = square();
    wrapped.extras_mut().wrap = Some(own);
    let root = Some(crate::TextWrap { offset: 2.0, invert: false });
    let cases = [
        (square(), None, vec![(1, outer)]),
        (wrapped.clone(), None, vec![(2, own)]),
        (square(), root, vec![(1, outer)]),
        (wrapped, root, vec![(1, outer), (2, own)]),
    ];
    for (part, wrap, expected) in cases {
        let mut art = Node::group(NodeId(1), vec![Arc::new(part)]);
        art.extras_mut().wrap = wrap;
        assert!(!art.take_text_wrap(&instance), "the art has {wrap:?}");
        assert_eq!(text_wraps(&art), expected, "the art has {wrap:?}");
    }
}

/// Art with an outline past the limit has no text wrap, unless the object it replaces has as large
/// an outline. Then neither the art nor a part of it copied from that object keeps the options. What
/// a group holds keeps its own.
#[test]
fn art_with_a_large_outline_takes_no_text_wrap() {
    let square = Arc::new(Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 2.0)), Appearance::default_art()));
    // Each square has 4 anchors and 1 subpath.
    let most = crate::text::MAX_TAKEN_WRAP / 5;
    let mut source = (*square).clone();
    source.extras_mut().wrap = Some(crate::TextWrap::default());
    let art = |count: usize| Node::group(NodeId(1), vec![square.clone(); count]);
    let mut large = art(most + 1);
    large.extras_mut().wrap = Some(crate::TextWrap::default());
    for (count, from, taken) in [(most, &source, 1), (most + 1, &source, 0), (most + 1, &large, 1)] {
        let mut n = art(count);
        assert_eq!(n.take_text_wrap(from), taken == 0);
        assert_eq!(text_wraps(&n).len(), taken, "{count} squares");
    }
    // Art copied from its source with the options, whose first and last parts are copies too.
    let mut group = Node::group(NodeId(4), vec![square.clone()]);
    group.extras_mut().wrap = Some(crate::TextWrap::default());
    let mut copy = source.clone();
    copy.id = NodeId(3);
    let copy = Arc::new(copy);
    let wrapped = |count: usize, from: &Node| {
        let mut n = art(count);
        n.extras_mut().wrap = Some(crate::TextWrap::default());
        let parts = n.children_mut().unwrap();
        parts[0] = copy.clone();
        parts[count - 1] = copy.clone();
        assert_eq!(n.take_text_wrap(from), count > most);
        text_wraps(&n).into_iter().map(|(id, _)| id).collect::<Vec<_>>()
    };
    assert_eq!(wrapped(most, &source), [1]);
    assert!(wrapped(most + 1, &source).is_empty());
    assert_eq!(wrapped(most, &group), [1, 3, 3]);
    assert_eq!(wrapped(most + 1, &group), [3, 3]);
}

/// `count` squares with ids from `first`, each with text wrap options `wrap`.
fn wrap_squares(first: u64, count: usize, wrap: Option<crate::TextWrap>) -> Vec<Arc<Node>> {
    let square = |id| {
        let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 2.0)), Appearance::default_art());
        n.extras_mut().wrap = wrap;
        Arc::new(n)
    };
    (first..).take(count).map(square).collect()
}

/// A live object takes the text wrap options its shown objects all have, and gives them back to the
/// shown ones. Hidden objects do not count and keep theirs, and an object with options of its own
/// takes none.
#[test]
fn a_live_object_gathers_and_gives_the_text_wrap_of_its_shown_objects() {
    let (wrap, own) = (crate::TextWrap { offset: 9.0, invert: true }, crate::TextWrap::default());
    let mut hidden = (*wrap_squares(5, 1, Some(own))[0]).clone();
    hidden.visible = false;
    let children: Vec<_> = wrap_squares(2, 2, Some(wrap)).into_iter().chain([Arc::new(hidden)]).collect();
    let mut live = Node::new(NodeId(1), NodeKind::Intertwine { children });
    let mut given = live.clone();
    live.gather_text_wrap();
    assert_eq!(text_wraps(&live), [(1, wrap), (5, own)]);

    let mut objects: Vec<Node> = live.children().unwrap().iter().map(|c| (**c).clone()).collect();
    live.give_text_wrap(&mut objects);
    let options: Vec<_> = objects.iter().flat_map(text_wraps).collect();
    assert_eq!(options, [(2, wrap), (3, wrap), (5, own)]);

    given.extras_mut().wrap = Some(own);
    given.gather_text_wrap();
    assert_eq!(text_wraps(&given), [(1, own), (2, wrap), (3, wrap), (5, own)]);
}

/// The clipping path of a clip group does not count for the options that an object made of the group
/// takes, and keeps its own when the clipped art gets others, also when it is not marked as one.
#[test]
fn the_clipping_path_of_a_group_does_not_count_for_shared_text_wrap() {
    let (own, wrap) = (crate::TextWrap::default(), crate::TextWrap { offset: 9.0, invert: true });
    let new = crate::TextWrap { offset: 3.0, invert: false };
    for marked in [false, true] {
        let mut clip = (*wrap_squares(2, 1, Some(own))[0]).clone();
        clip.set_clipping_path(marked);
        let mut group = Node::group(NodeId(1), std::iter::once(Arc::new(clip)).chain(wrap_squares(3, 2, Some(wrap))).collect());
        group.set_clips(true);

        let mut image = (*wrap_squares(8, 1, None)[0]).clone();
        assert!(!image.take_shared_text_wrap(&[&group]), "marked {marked}");
        assert_eq!(image.extras().wrap, Some(wrap), "marked {marked}");

        assert!(group.replace_shared_text_wrap(&wrap_squares(9, 1, Some(new))[0]), "marked {marked}");
        assert_eq!(text_wraps(&group), [(2, own), (3, new), (4, new)], "marked {marked}");
    }
}

/// `n` as a guide when it is a path.
fn as_guide(mut n: Arc<Node>) -> Arc<Node> {
    if let NodeKind::Path { guide, .. } = &mut Arc::make_mut(&mut n).kind {
        *guide = true;
    }
    n
}

/// A group, a compound path or a live object of guides counts as a guide does for the options that an object
/// made of others takes. A compound path made of guides takes theirs, and gives them back when it is taken
/// apart. One that holds artwork too takes those of the artwork.
#[test]
fn objects_that_hold_only_guides_count_as_guides_for_shared_text_wrap() {
    let (own, wrap) = (crate::TextWrap::default(), crate::TextWrap { offset: 9.0, invert: true });
    let square = wrap_squares(2, 1, Some(wrap)).remove(0);
    let guides = |options| wrap_squares(3, 2, options).into_iter().map(as_guide).collect::<Vec<_>>();
    let compound = |children| Node::new(NodeId(1), NodeKind::Compound { children, rule: FillRule::NonZero });
    let taken = |sources: &[&Node]| {
        let mut made = Node::clone(&wrap_squares(8, 1, None)[0]);
        assert!(!made.take_shared_text_wrap(sources));
        made.extras().wrap
    };
    let intertwine = Node::new(NodeId(1), NodeKind::Intertwine { children: guides(None) });
    for mut holder in [compound(guides(None)), Node::group(NodeId(1), guides(None)), intertwine] {
        assert!(holder.holds_only_guides());
        assert_eq!(taken(&[&square, &holder]), Some(wrap), "without options: {:?}", holder.kind);
        holder.extras_mut().wrap = Some(own);
        assert_eq!(taken(&[&square, &holder]), Some(wrap), "with options: {:?}", holder.kind);
        assert_eq!(taken(&[&holder]), None, "alone: {:?}", holder.kind);
    }
    assert_eq!(Node::group(NodeId(1), guides(Some(own))).found_text_wrap(), Some(own));

    let mut made = compound(guides(Some(own)));
    made.gather_text_wrap();
    assert_eq!(text_wraps(&made), [(1, own)]);
    assert_eq!(made.members_with_text_wrap().iter().map(|n| n.extras().wrap).collect::<Vec<_>>(), [Some(own); 2]);

    let mut mixed = compound([vec![square.clone()], guides(Some(own))].concat());
    assert!(!mixed.holds_only_guides());
    mixed.gather_text_wrap();
    assert_eq!(text_wraps(&mixed), [(1, wrap), (3, own), (4, own)]);

    // Artwork made of guides, as a Live Paint group is, keeps the options of the guides on them.
    let mut sources = guides(Some(own));
    assert_eq!(Node::move_text_wrap(5, &mut sources), None);
    assert_eq!(sources.iter().map(|n| n.extras().wrap).collect::<Vec<_>>(), [Some(own); 2]);
    assert_eq!([Node::group(NodeId(1), vec![]), Node::clone(&square)].map(|n| n.holds_only_guides()), [false; 2]);
}

/// Guides do not count for the options that an object made of others takes, or that a live object gathers:
/// neither one with options nor one without. A guide made of guides takes theirs.
#[test]
fn guides_do_not_count_for_shared_text_wrap() {
    let (own, wrap) = (crate::TextWrap::default(), crate::TextWrap { offset: 9.0, invert: true });
    let square = wrap_squares(2, 1, Some(wrap)).remove(0);
    for options in [None, Some(own)] {
        let guide = as_guide(wrap_squares(3, 1, options).remove(0));
        let taken = |mut made: Node, sources: &[&Node]| {
            assert!(!made.take_shared_text_wrap(sources), "the guide has {options:?}");
            made.extras().wrap
        };
        let art = || Node::clone(&wrap_squares(8, 1, None)[0]);
        assert_eq!(taken(art(), &[&square, &guide]), Some(wrap), "the guide has {options:?}");
        assert_eq!(taken(art(), &[&guide]), None, "the guide has {options:?}");
        assert_eq!(taken(Arc::unwrap_or_clone(as_guide(Arc::new(art()))), &[&guide]), options);

        let group = Node::group(NodeId(1), vec![square.clone(), guide.clone()]);
        assert_eq!(taken(art(), &[&group]), Some(wrap), "in a group, the guide has {options:?}");

        let mut live = Node::new(NodeId(1), NodeKind::Intertwine { children: vec![square.clone(), guide] });
        live.gather_text_wrap();
        assert_eq!(live.extras().wrap, Some(wrap), "the guide has {options:?}");
        assert_eq!(live.children().unwrap()[1].extras().wrap, options);
    }
}

/// A guide among artwork keeps its own text wrap options, or none, when the object that holds both gives its
/// options to what it is made of. A guide in an object that holds only guides takes them.
#[test]
fn an_object_gives_its_text_wrap_to_a_guide_only_when_it_holds_only_guides() {
    let (own, wrap) = (crate::TextWrap::default(), crate::TextWrap { offset: 9.0, invert: true });
    for options in [None, Some(own)] {
        let guide = as_guide(wrap_squares(3, 1, options).remove(0));
        let square = wrap_squares(2, 1, None).remove(0);
        for (children, want) in [(vec![square, guide.clone()], vec![Some(wrap), options]), (vec![guide], vec![Some(wrap)])] {
            let live = Node::new(NodeId(1), NodeKind::Intertwine { children: children.clone() });
            for mut holder in [live, Node::group(NodeId(1), children.clone())] {
                holder.extras_mut().wrap = Some(wrap);
                let name = format!("the guide has {options:?} in {:?}", holder.kind);
                let wraps = |parts: &[Arc<Node>]| parts.iter().map(|n| n.extras().wrap).collect::<Vec<_>>();
                assert_eq!(wraps(&holder.members_with_text_wrap()), want, "{name}");
                assert_eq!(wraps(&holder.parts_with_text_wrap(children.clone())), want, "{name}");
                let mut released: Vec<Node> = children.iter().map(|c| Node::clone(c)).collect();
                holder.give_text_wrap(&mut released);
                assert_eq!(released.iter().map(|n| n.extras().wrap).collect::<Vec<_>>(), want, "{name}");
                let gives: Vec<bool> = children.iter().map(|c| holder.gives_text_wrap_to(c)).collect();
                assert_eq!(gives, want.iter().map(|w| *w == Some(wrap)).collect::<Vec<_>>(), "{name}");
            }
        }
    }
}

/// A guide in a group whose artwork is hidden, as the paths of a Live Paint group are, keeps its own text
/// wrap options when it leaves with that artwork.
#[test]
fn a_guide_keeps_its_text_wrap_beside_artwork_that_was_hidden() {
    let (own, wrap) = (crate::TextWrap::default(), crate::TextWrap { offset: 9.0, invert: true });
    let guide = as_guide(wrap_squares(3, 1, Some(own)).remove(0));
    let square = wrap_squares(2, 1, None).remove(0);
    let mut sources = Node::group(NodeId(4), vec![square.clone()]);
    sources.visible = false;
    let mut group = Node::group(NodeId(1), vec![Arc::new(sources), guide.clone()]);
    group.extras_mut().wrap = Some(wrap);
    let parts = group.parts_with_text_wrap(vec![square, guide]);
    assert_eq!(parts.iter().map(|n| n.extras().wrap).collect::<Vec<_>>(), [Some(wrap), Some(own)]);
}

/// Objects with outlines past the limit together, larger than the live object's, keep their text wrap
/// options in it, and it gives them none when it has options of its own. An object combined from
/// others goes without theirs when its outline is past the limit and larger than theirs together.
#[test]
fn text_wrap_stays_where_it_is_past_the_outline_limit() {
    let wrap = crate::TextWrap::default();
    // Each square has 4 anchors and 1 subpath.
    let most = crate::text::MAX_TAKEN_WRAP / 5;
    for (count, moved) in [(most, true), (most + 1, false)] {
        let mut live = Node::new(NodeId(1), NodeKind::Intertwine { children: wrap_squares(10, count, Some(wrap)) });
        live.gather_text_wrap();
        let first = text_wraps(&live)[0].0;
        assert_eq!((first, text_wraps(&live).len()), if moved { (1, 1) } else { (10, count) }, "{count} squares");

        let mut objects: Vec<Node> = wrap_squares(10, count, None).into_iter().map(Arc::unwrap_or_clone).collect();
        live.extras_mut().wrap = Some(wrap);
        live.give_text_wrap(&mut objects);
        assert_eq!(objects.iter().filter(|n| n.extras().wrap.is_some()).count(), if moved { count } else { 0 }, "{count} squares");

        let source = wrap_squares(9, 1, Some(wrap)).remove(0);
        let mut large = Node::group(NodeId(8), objects.into_iter().map(Arc::new).collect());
        large.extras_mut().wrap = Some(wrap);
        for (from, taken) in [(source.as_ref(), moved), (&large, true)] {
            let mut combined = Node::group(NodeId(7), wrap_squares(10, count, None));
            assert_eq!(combined.take_shared_text_wrap(&[from]), !taken, "{count} squares from object {}", from.id.0);
            assert_eq!(combined.extras().wrap.is_some(), taken, "{count} squares from object {}", from.id.0);
        }
    }
}

/// The shown members of a group have its text wrap options when they take its place, and its hidden
/// ones keep theirs. Of a clip group only the clipping path has them, and the shown art it clipped has
/// none at any depth.
#[test]
fn the_members_of_a_group_take_its_text_wrap() {
    let wrap = crate::TextWrap { offset: 9.0, invert: true };
    let own = crate::TextWrap { offset: 2.0, invert: false };
    let found = |group: &Node| group.members_with_text_wrap().iter().flat_map(|n| text_wraps(n)).collect::<Vec<_>>();

    let mut members = wrap_squares(10, 2, Some(own));
    members.push(Arc::new(Node::group(NodeId(20), wrap_squares(21, 1, Some(own)))));
    Arc::make_mut(&mut members[1]).visible = false;
    let mut group = Node::group(NodeId(1), members);
    assert_eq!(found(&group), [(10, own), (11, own), (21, own)], "no options to give");
    group.extras_mut().wrap = Some(wrap);
    assert_eq!(found(&group), [(10, wrap), (11, own), (20, wrap), (21, own)]);
    if let NodeKind::Group { clip, .. } = &mut group.kind {
        *clip = true;
    }
    assert_eq!(found(&group), [(10, wrap), (11, own)], "a clip group");
    Arc::make_mut(&mut group.children_mut().unwrap()[0]).visible = false;
    assert_eq!(found(&group), [(10, own), (11, own), (21, own)], "a hidden clipping path");
}

/// The clipping path of a clip group is the marked member, wherever it lies: it takes the group's text
/// wrap options, and the options of the group are found in the other members.
#[test]
fn a_marked_clipping_path_takes_the_text_wrap() {
    let wrap = crate::TextWrap { offset: 9.0, invert: true };
    let own = crate::TextWrap { offset: 2.0, invert: false };
    let mut members = wrap_squares(10, 2, Some(own));
    let path = Arc::make_mut(&mut members[1]);
    path.set_clipping_path(true);
    path.extras_mut().wrap = None;
    let mut group = Node::group(NodeId(1), members);
    if let NodeKind::Group { clip, .. } = &mut group.kind {
        *clip = true;
    }
    assert_eq!(group.found_text_wrap(), Some(own));
    let order = |group: &Node| group.members_with_text_wrap().iter().map(|n| n.id.0).collect::<Vec<_>>();
    assert_eq!(order(&group), [10, 11], "the stacking order, without options to give");
    group.extras_mut().wrap = Some(wrap);
    let found: Vec<_> = group.members_with_text_wrap().iter().flat_map(|n| text_wraps(n)).collect();
    assert_eq!(found, [(11, wrap)]);
    assert_eq!(order(&group), [10, 11], "the stacking order");
}

/// A clipping path that clips to where its members overlap has the text wrap options of the clip group
/// taken apart, unless its members are past the outline limit together and larger than the overlap.
/// The members of the clip group are then as they were.
#[test]
fn a_clipping_path_past_the_outline_limit_goes_without_the_text_wrap() {
    let wrap = crate::TextWrap { offset: 9.0, invert: false };
    let own = crate::TextWrap { offset: 2.0, invert: false };
    let most = crate::text::MAX_TAKEN_WRAP / 5;
    for (count, expected) in [(most, (1, wrap)), (most + 1, (2, own))] {
        let mut path = Node::group(NodeId(1), wrap_squares(10, count, None));
        path.extras_mut().clip_intersect = true;
        let mut children = vec![Arc::new(path)];
        children.extend(wrap_squares(2, 1, Some(own)));
        let mut group = Node::new(NodeId(3), NodeKind::Group { children, clip: true });
        group.extras_mut().wrap = Some(wrap);
        let found: Vec<_> = group.members_with_text_wrap().iter().flat_map(|n| text_wraps(n)).collect();
        assert_eq!(found, [expected], "{count} squares");
    }
}

/// The fills and strokes that a clipping path paints have none of its text wrap options, whether
/// it is a path or the group of its pieces.
#[test]
fn the_paint_of_a_clipping_path_has_no_text_wrap() {
    let mut path = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 2.0)), Appearance::default_art());
    let mut pieces = Node::group(NodeId(3), vec![Arc::new(path.clone())]);
    pieces.extras_mut().clip_pieces = true;
    for clip in [&mut path, &mut pieces] {
        clip.extras_mut().wrap = Some(crate::TextWrap::default());
        let paint = clip.clip_paint();
        for part in [paint.fill.unwrap(), paint.stroke.unwrap()] {
            assert!(text_wraps(&part).is_empty(), "object {}", clip.id.0);
        }
        assert_eq!(text_wraps(clip), [(clip.id.0, crate::TextWrap::default())]);
    }
}

/// Changing clipping kind normalizes marks just as saving and reopening would.
#[test]
fn clipping_kind_transitions_normalize_marks() {
    let mut group = Node::group(NodeId(1), vec![]);
    group.extras_mut().clip_intersect = true;
    group.set_clips(false);
    assert!(group.extras().clip_intersect, "a plain overlap mask keeps its region");
    group.set_clips(true);
    assert!(!group.extras().clip_intersect, "a clipping container cannot also be an overlap mask");
    group.extras_mut().clip_wrapper = true;
    group.set_clips(true);
    assert!(group.extras().clip_wrapper, "an unchanged clip group keeps its release behavior");
    let saved: Node = serde_json::from_value(serde_json::to_value(&group).unwrap()).unwrap();
    group.set_clips(false);
    let mut reopened = saved;
    reopened.set_clips(false);
    assert_eq!(group, reopened, "release behaves the same before and after reopening");
    assert!(!group.extras().clip_wrapper, "a plain group cannot remain a generated clip wrapper");
    group.set_clips(true);
    assert!(!group.extras().clip_wrapper, "a later toggle cannot revive the old release behavior");
    let mut layer = Node::layer(NodeId(2), "Layer", LayerColor::Preset(0));
    layer.extras_mut().clip_intersect = true;
    layer.extras_mut().clip_wrapper = true;
    layer.set_clips(true);
    assert!(!layer.extras().clip_intersect && !layer.extras().clip_wrapper, "layers have neither group mark");
    let mut path = Node::path(NodeId(3), PathData::default(), Appearance::default());
    let before = path.clone();
    path.set_clips(true);
    path.set_clips(false);
    assert_eq!(path, before, "unsupported kinds remain untouched");
}

/// Frame-only clip paint is detected and each operation occurs in only its own branch.
#[test]
fn review6_clip_frame_paint_splits_once() {
    let mut t = crate::TextObject::point(Point::ZERO, "", crate::CharStyle::default());
    t.kind = crate::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)) };
    t.runs.clear();
    t.type_path_paint = Some(Box::new(Appearance::default_art()));
    let mut n = Node::new(NodeId(9), NodeKind::Text(Box::new(t)));
    let paint = n.clip_paint();
    let background = paint.background.unwrap();
    assert!(background.appearance.fill().is_some());
    assert!(background.appearance.stroke().is_some());
    assert!(paint.fill.is_none() && paint.stroke.is_none());
    let NodeKind::Text(t) = &mut n.kind else { panic!("expected text") };
    t.runs = crate::TextObject::point(Point::ZERO, "H", crate::CharStyle::default()).runs;
    for run in &mut t.runs {
        run.style.stroke = Paint::solid(Color::BLACK);
        run.style.stroke_width = 1.0;
    }
    let painted = n.clip_paint();
    for part in [painted.fill.as_ref().unwrap(), painted.stroke.as_ref().unwrap()] {
        let NodeKind::Text(t) = &part.kind else { panic!("expected text") };
        assert!(t.type_path_paint.is_none());
    }
    // Each part has the type's knockout shape setting, its frame included.
    for shape in [true, false] {
        n.knockout_shape = shape;
        let painted = n.clip_paint();
        let parts = [painted.background, painted.fill, painted.stroke].map(|part| part.unwrap().knockout_shape);
        assert_eq!(parts, [shape; 3]);
    }
    let NodeKind::Text(t) = &mut n.kind else { panic!("expected text") };
    for run in &mut t.runs {
        run.style.stroke = Paint::None;
    }
    assert_eq!(n.clip_paint().background.unwrap().appearance, background.appearance);
    assert!(n.clip_paint().stroke.is_none());
    n.visible = false;
    assert!(n.clip_paint().background.is_none());
    n.visible = true;
    let NodeKind::Text(t) = &mut n.kind else { panic!("expected text") };
    let ap = t.type_path_paint.as_mut().unwrap();
    ap.fill_mut().unwrap().visible = false;
    ap.stroke_mut().unwrap().visible = false;
    assert!(n.clip_paint().background.is_none());
    let NodeKind::Text(t) = &mut n.kind else { panic!("expected text") };
    t.runs.clear();
    t.type_path_paint = None;
    assert!(n.clip_paint().background.is_none());
    assert!(n.clip_paint().fill.is_none());
    assert!(n.clip_paint().stroke.is_none());
}

/// An object paints as a clipping path when it gives a fill or a stroke that paints: a path or type
/// by its own, and a group of a clipping path's pieces by those at any depth in it.
#[test]
fn an_object_paints_as_a_clipping_path_when_it_gives_a_fill_or_a_stroke() {
    let black = || Paint::solid(Color::BLACK);
    let square =
        |fill, stroke, width| Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 2.0)), Appearance::basic(fill, stroke, width));
    let grouped = |n: Node, clip_pieces| {
        let mut group = Node::group(NodeId(2), vec![Arc::new(Node::group(NodeId(3), vec![Arc::new(n)]))]);
        group.extras_mut().clip_pieces = clip_pieces;
        group
    };
    let mut hidden = square(black(), Paint::None, 0.0);
    hidden.appearance.fill_mut().unwrap().visible = false;
    let letters = |fill, stroke| {
        let style = crate::CharStyle { fill, stroke, stroke_width: 1.0, ..Default::default() };
        let t = crate::TextObject::point(Point::ZERO, "H", style);
        Node::new(NodeId(4), NodeKind::Text(Box::new(t)))
    };
    let cases = [
        ("filled", square(black(), Paint::None, 0.0), (true, false)),
        ("stroked", square(Paint::None, black(), 1.0), (false, true)),
        ("a stroke without a width", square(Paint::None, black(), 0.0), (false, false)),
        ("a hidden fill", hidden, (false, false)),
        ("filled letters", letters(black(), Paint::None), (true, false)),
        ("stroked letters", letters(Paint::None, black()), (false, true)),
        ("bare letters", letters(Paint::None, Paint::None), (false, false)),
        ("filled pieces", grouped(square(black(), Paint::None, 0.0), true), (true, false)),
        ("stroked pieces", grouped(square(Paint::None, black(), 1.0), true), (false, true)),
        ("bare pieces", grouped(square(Paint::None, Paint::None, 0.0), true), (false, false)),
        ("another group", grouped(square(black(), black(), 1.0), false), (false, false)),
    ];
    for (name, n, gives) in cases {
        let paint = n.clip_paint();
        assert_eq!((paint.fill.is_some(), paint.stroke.is_some()), gives, "{name}");
        assert_eq!(n.paints_as_clip(), gives.0 || gives.1, "{name}");
    }
}

/// Crop Marks draw around a type frame that nothing paints, so such a frame is drawn, behind
/// clipping type too. Hidden Crop Marks and other effects draw nothing of an unpainted frame.
#[test]
fn crop_marks_alone_make_a_type_frame_drawn() {
    let effect = |id: &str, visible| crate::Effect { id: id.into(), params: serde_json::json!({}), visible };
    let marks = crate::marks::CROP_MARKS;
    let cases = [
        ("no effect", vec![], false),
        ("hidden Crop Marks", vec![effect(marks, false)], false),
        ("a drop shadow", vec![effect("stylize.dropShadow", true)], false),
        ("Crop Marks", vec![effect(marks, true)], true),
    ];
    for (what, effects, drawn) in cases {
        let mut look = Appearance::basic(Paint::None, Paint::None, 0.0);
        look.effects = effects;
        let mut t = crate::TextObject::point(Point::ZERO, "H", crate::CharStyle::default());
        t.type_path_paint = Some(Box::new(look));
        assert!(t.type_path_appearance().is_none(), "{what}: point type has no frame");
        t.kind = crate::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)) };
        let mut n = Node::new(NodeId(9), NodeKind::Text(Box::new(t)));
        assert_eq!(n.type_path_shape().is_some(), drawn, "{what}");
        assert_eq!(n.clip_paint().background.is_some(), drawn, "{what}, behind clipping type");
        n.visible = false;
        assert!(n.clip_paint().background.is_none(), "{what}, behind hidden clipping type");
        assert!(n.clip_paint_kept(false).background.is_none(), "{what}, in output without hidden objects");
        let kept = n.clip_paint_kept(true).background;
        assert_eq!(kept.map(|frame| frame.visible), drawn.then_some(false), "{what}, in output with hidden objects");

        // A hidden piece of a clipping path gives its frame in the group of the pieces.
        let mut pieces = Node::group(NodeId(10), vec![std::sync::Arc::new(n)]);
        pieces.extras_mut().clip_pieces = true;
        assert!(pieces.clip_paint().background.is_none(), "{what}, behind a hidden piece");
        let kept = pieces.clip_paint_kept(true).background;
        let frame = kept.as_ref().and_then(|group| group.children()).map(|members| members[0].visible);
        assert_eq!(frame, drawn.then_some(false), "{what}, behind a hidden piece in output with hidden objects");
    }
}

/// Visible Crop Marks on a clipping path or on clipping type without a stroke give a part over the
/// clipped art that draws the marks alone, with the effects that reshape the object and none that paint.
#[test]
fn crop_marks_alone_draw_over_the_art_that_an_object_clips() {
    let effect = |id: &str, visible| crate::Effect { id: id.into(), params: serde_json::json!({}), visible };
    let black = || Paint::solid(Color::BLACK);
    let square = |fill| {
        let mut n = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 2.0)), Appearance::basic(fill, Paint::None, 0.0));
        n.set_clipping_path(true);
        n
    };
    let style = crate::CharStyle { fill: black(), ..Default::default() };
    let letters = Node::new(NodeId(4), NodeKind::Text(Box::new(crate::TextObject::point(Point::ZERO, "H", style))));
    let cases = [("an unpainted path", square(Paint::None)), ("a filled path", square(black())), ("filled letters", letters)];
    for (what, mut n) in cases {
        n.appearance.effects = vec![effect("distort.transform", true), effect("rasterize", true), effect(crate::marks::CROP_MARKS, false)];
        n.appearance.set_contents_at(1);
        let hidden = n.clip_paint();
        assert!(hidden.stroke.is_none(), "{what}: hidden Crop Marks draw nothing");
        n.appearance.effects[2].visible = true;
        let paint = n.clip_paint();
        let marks = paint.stroke.unwrap_or_else(|| panic!("{what}: the marks draw"));
        let fill = hidden.fill.map(|mut part| {
            part.appearance.effects.truncate(2);
            part
        });
        assert_eq!(paint.fill, fill, "{what}: only the visible Crop Marks leave the fill");
        if matches!(n.kind, NodeKind::Text(_)) {
            let _frames = crate::marks::MarkedFramesLeftOut::enter();
            let paint = n.clip_paint();
            assert!(paint.stroke.is_none(), "{what}: the marks are left out");
            assert_eq!(paint.fill, fill, "{what}: the fill still draws without marks");
        }
        assert!(matches!(marks.kind, NodeKind::Path { .. }), "{what}: no letters are drawn again");
        assert_eq!(marks.geometric_bounds(), n.geometric_bounds(), "{what}");
        assert!(marks.appearance.fill_paint().is_none(), "{what}: the fill stays in the clip");
        let ids: Vec<&str> = marks.appearance.effects.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["distort.transform", crate::marks::CROP_MARKS], "{what}");
        assert!(!n.strokes_as_clip(), "{what}: no stroke paints");
        assert_eq!(marks.is_clipping_path(), n.is_clipping_path(), "{what}");
        // A piece of a clipping path keeps its own part in the group of the pieces.
        let mut unmarked = square(black());
        unmarked.id = NodeId(6);
        unmarked.appearance.effects.push(crate::Effect { params: serde_json::json!({"background": "white"}), ..effect("rasterize", true) });
        let mut pieces = Node::group(NodeId(5), vec![Arc::new(n.clone()), Arc::new(unmarked)]);
        pieces.extras_mut().clip_pieces = true;
        pieces.appearance.effects.push(effect(crate::marks::CROP_MARKS, true));
        let paint = pieces.clip_paint();
        let part = paint.stroke.unwrap_or_else(|| panic!("{what}: the marks draw in a group"));
        let group = paint.fill.expect("the fill draws in a group");
        assert!(!group.appearance.has_crop_marks(), "{what}: the group's marks leave the fill");
        for child in group.children().unwrap() {
            child.walk(&mut |piece| assert!(!piece.appearance.has_crop_marks(), "{what}: the fill pieces have no marks"));
        }
        assert!(part.appearance.has_crop_marks(), "{what}: the group's marks are with the strokes");
        let marked: Vec<bool> = part.children().unwrap().iter().map(|c| c.appearance.has_crop_marks()).collect();
        assert_eq!(marked, [true, false], "{what}: the group's marks go around the unmarked piece too");
        assert!(part.children().unwrap()[1].appearance.effects.is_empty(), "{what}: the unmarked piece paints nothing");
        assert_eq!(part.geometric_bounds(), pieces.geometric_bounds(), "{what}, in a group");
        assert!(!pieces.strokes_as_clip(), "{what}, in a group: no stroke paints");
        pieces.appearance.effects = vec![effect("rasterize", true)];
        let part = pieces.clip_paint().stroke.unwrap_or_else(|| panic!("{what}: the piece's marks draw"));
        assert_eq!(part.children().unwrap().len(), 1, "{what}: without marks of the group, the unmarked piece is left out");
        assert_eq!(part.appearance.effects, pieces.appearance.effects, "{what}: the group's effects apply to the piece's marks");
        let alone = pieces.clip_crop_marks().unwrap_or_else(|| panic!("{what}: the piece's marks draw alone"));
        assert!(alone.appearance.effects.is_empty(), "{what}: the group's effects paint nothing without a region");
    }
}

/// The Crop Marks of a group of a clipping path's pieces go around all its pieces, also those that no
/// stroke paints. Without the strokes ([`Node::clip_crop_marks`]) they go around what the strokes paint,
/// and only the effects that change the shape of the pieces stay.
#[test]
fn crop_marks_of_a_group_of_clipping_pieces_go_around_all_of_them() {
    let effect = |id: &str| crate::Effect { id: id.into(), params: serde_json::json!({}), visible: true };
    let square = |id: u64, x: f64, stroke: Paint| {
        let path = shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));
        Arc::new(Node::path(NodeId(id), path, Appearance::basic(Paint::solid(Color::BLACK), stroke, 4.0)))
    };
    let (stroked, plain) = (square(1, 0.0, Paint::solid(Color::WHITE)), square(2, 30.0, Paint::None));
    let reach = stroked.visual_bounds().unwrap();
    assert!(reach.x0 < -1.0, "the stroke reaches past the square: {reach:?}");
    let mut pieces = Node::group(NodeId(5), vec![stroked, plain]);
    pieces.extras_mut().clip_pieces = true;
    let ids = ["rasterize", "path.outlineStroke", "stylize.scribble", crate::marks::CROP_MARKS];
    pieces.appearance.effects = ids.map(effect).to_vec();

    let paint = pieces.clip_paint();
    let (fill, stroke) = (paint.fill.unwrap(), paint.stroke.unwrap());
    assert!(!fill.appearance.has_crop_marks(), "the marks are not inside the clip");
    assert!(stroke.appearance.has_crop_marks(), "the marks draw over the clipped art");
    let painted: Vec<bool> = stroke.children().unwrap().iter().map(|c| c.strokes_as_clip()).collect();
    assert_eq!(painted, [true, false], "the piece without a stroke is there for the marks");
    assert_eq!(stroke.geometric_bounds(), Some(Rect::new(0.0, 0.0, 40.0, 10.0)));

    let marks = pieces.clip_crop_marks().unwrap();
    let kept: Vec<&str> = marks.appearance.effects.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(kept, ids[1..], "only the effects that change shapes stay beside the marks");
    let painted: Vec<bool> = marks.children().unwrap().iter().map(|c| c.strokes_as_clip()).collect();
    assert_eq!(painted, [false, false], "no stroke is drawn with the marks");
    assert_eq!(marks.visual_bounds(), Some(reach.union(Rect::new(30.0, 0.0, 40.0, 10.0))));

    // An image clips by its frame, which the marks go around without its pixels.
    let xf = Affine::translate((50.0, 0.0));
    let image = crate::ImageObject { key: "pic".into(), width: 10, height: 20, xf, link: None, placement: Default::default(), pixels: None };
    let mut framed = pieces.clone();
    framed.children_mut().unwrap().push(Arc::new(Node::new(NodeId(3), NodeKind::Image(Box::new(image)))));
    let stroke = framed.clip_paint().stroke.unwrap();
    assert!(matches!(stroke.children().unwrap()[2].kind, NodeKind::Path { .. }), "the image is not drawn over the art");
    assert_eq!(stroke.geometric_bounds(), Some(Rect::new(0.0, 0.0, 60.0, 20.0)));
    // A stroke of the group paints around the pieces, and not around the frame.
    let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
    let painted: Vec<_> = stroke.children().unwrap().iter().map(|c| c.painted_by_container(&look, None)).collect();
    assert_eq!(painted, [Some(Rect::new(-2.0, -2.0, 12.0, 12.0)), Some(Rect::new(28.0, -2.0, 42.0, 12.0)), None]);

    pieces.appearance.effects[3].visible = false;
    assert!(pieces.clip_crop_marks().is_none(), "hidden Crop Marks draw nothing");
    let bounds = pieces.clip_paint().stroke.unwrap().visual_bounds().unwrap();
    assert_eq!((bounds.x0, bounds.y0), (reach.x0, reach.y0), "the stroke still draws");
}

#[test]
fn crop_marks_of_a_group_of_clipping_pieces_skip_hidden_stroked_pieces() {
    let near = Rect::new(0.0, 0.0, 10.0, 10.0);
    let look = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 4.0);
    let shown = Node::path(NodeId(1), shapes::rectangle(near), look.clone());
    let mut hidden = Node::path(NodeId(2), shapes::rectangle(Rect::new(100.0, 0.0, 110.0, 10.0)), look);
    hidden.visible = false;
    let mut pieces = Node::group(NodeId(3), vec![Arc::new(shown), Arc::new(hidden)]);
    pieces.extras_mut().clip_pieces = true;
    pieces.appearance.effects.push(crate::Effect { id: crate::marks::CROP_MARKS.into(), params: serde_json::json!({}), visible: true });

    let paint = pieces.clip_paint();
    let stroke = paint.stroke.unwrap();
    assert_eq!(stroke.children().unwrap().len(), 1);
    assert_eq!(stroke.geometric_bounds(), Some(near));
    let fill = paint.fill.unwrap();
    assert_eq!(fill.children().unwrap().len(), 2);
    assert!(!fill.children().unwrap()[1].visible);
}

#[test]
fn crop_marks_of_a_group_of_clipping_pieces_keep_group_paint_off_unpainted_boxes() {
    let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
    let stroked = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
    let plain_bounds = Rect::new(30.0, 0.0, 40.0, 10.0);
    let plain = Node::path(NodeId(2), shapes::rectangle(plain_bounds), Appearance::default());
    let mut pieces = Node::group(NodeId(3), vec![Arc::new(stroked), Arc::new(plain)]);
    pieces.extras_mut().clip_pieces = true;
    pieces.opacity = 0.5;
    let blue = Paint::solid(Color::rgb8(0, 0, 255));
    pieces.appearance.items.push(crate::AppearanceItem::Fill(crate::FillLayer::new(blue.clone())));
    pieces.appearance.contents_index = Some(1);
    pieces.appearance.effects.push(crate::Effect { id: crate::marks::CROP_MARKS.into(), params: serde_json::json!({}), visible: true });

    let stroke = pieces.clip_paint().stroke.unwrap();
    assert!(stroke.appearance.items.is_empty());
    assert_eq!(stroke.appearance.contents_index, None);
    assert_eq!(stroke.appearance.effects, pieces.appearance.effects);
    assert_eq!(stroke.opacity, pieces.opacity);
    let members = stroke.children().unwrap();
    assert_eq!(members.len(), 2);
    let inner = &members[0];
    assert_eq!(inner.id, pieces.id);
    assert_eq!(inner.appearance.fill().unwrap().paint, blue);
    assert_eq!(inner.appearance.contents_index, pieces.appearance.contents_index);
    assert!(inner.appearance.effects.is_empty());
    let painted = inner.children().unwrap();
    assert_eq!(painted.len(), 1);
    assert_eq!(painted[0].id, NodeId(1));
    assert!(painted[0].strokes_as_clip());
    assert_eq!(members[1].id, NodeId(2));
    assert_eq!(members[1].geometric_bounds(), Some(plain_bounds));
    assert!(members[1].appearance.items.is_empty());
}

#[test]
fn crop_marks_split_nested_clipping_pieces_without_marks_of_their_own() {
    let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
    let stroked = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
    let plain = Node::path(NodeId(2), shapes::rectangle(Rect::new(30.0, 0.0, 40.0, 10.0)), Appearance::default());
    let marks = crate::Effect { id: crate::marks::CROP_MARKS.into(), params: serde_json::json!({}), visible: true };
    let mut nested = Node::group(NodeId(3), vec![Arc::new(stroked), Arc::new(plain)]);
    nested.appearance.effects.push(crate::Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({}), visible: true });
    let stroke_pass = |nested: Node| {
        let wrapper = Node::group(NodeId(4), vec![Arc::new(nested)]);
        let mut pieces = Node::group(NodeId(5), vec![Arc::new(wrapper)]);
        pieces.extras_mut().clip_pieces = true;
        pieces.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        pieces.appearance.effects.push(marks.clone());
        pieces.clip_paint().stroke.unwrap()
    };

    let stroke = stroke_pass(nested.clone());
    let [inner, boxes] = stroke.children().unwrap().as_slice() else { panic!("paint and boxes") };
    let painted = &inner.children().unwrap()[0].children().unwrap()[0];
    assert_eq!(painted.appearance.effects, nested.appearance.effects);
    let [piece] = painted.children().unwrap().as_slice() else { panic!("one painted piece") };
    assert_eq!(piece.id, NodeId(1));
    let boxed = &boxes.children().unwrap()[0];
    assert!(boxed.appearance.effects.is_empty());
    assert!(boxed.appearance.items.is_empty());
    assert_eq!(boxed.appearance.contents_index, None);
    let [box_piece] = boxed.children().unwrap().as_slice() else { panic!("one box") };
    assert_eq!(box_piece.id, NodeId(2));

    let mut transformed = nested.clone();
    transformed.appearance.effects.push(crate::Effect { id: "distort.transform".into(), params: serde_json::json!({}), visible: true });
    let stroke = stroke_pass(transformed.clone());
    let [inner] = stroke.children().unwrap().as_slice() else { panic!("one paint group") };
    let whole = &inner.children().unwrap()[0].children().unwrap()[0];
    assert_eq!(whole.appearance.effects, transformed.appearance.effects);
    let [painted_piece, box_piece] = whole.children().unwrap().as_slice() else { panic!("both pieces") };
    assert_eq!((painted_piece.id, box_piece.id), (NodeId(1), NodeId(2)));

    nested.appearance.effects.push(marks.clone());
    let stroke = stroke_pass(nested);
    let [inner] = stroke.children().unwrap().as_slice() else { panic!("one paint group") };
    let marked = &inner.children().unwrap()[0].children().unwrap()[0];
    assert!(marked.appearance.has_crop_marks());
    assert_eq!(marked.children().unwrap().len(), 2);
}

/// A nested group with transparency of its own stays whole in the stroke pass, so the stroke and the Crop
/// Marks in it are composited once, together. Another one is split into the piece with a stroke and the one
/// with marks alone. The fill of the group around it goes to the stroked piece alone in both.
#[test]
fn a_nested_group_with_transparency_keeps_its_marks_with_its_strokes() {
    let square = |id: u64, x: f64, look| Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), look);
    let crop_marks = || crate::Effect { id: crate::marks::CROP_MARKS.into(), params: serde_json::json!({}), visible: true };
    type Case = (&'static str, fn(&mut Node), usize);
    let cases: [Case; 6] = [
        ("plain", |_| {}, 2),
        ("opacity", |n| n.opacity = 0.5, 1),
        ("blend mode", |n| n.blend = BlendMode::Multiply, 1),
        ("isolation", |n| n.isolate = true, 1),
        ("knockout", |n| n.knockout = Knockout::On, 1),
        ("opacity mask", |n| n.extras_mut().mask = Some(Box::new(OpacityMask::new(Node::group(NodeId(8), vec![]), true))), 1),
    ];
    for (what, change, parts) in cases {
        let stroked = square(1, 0.0, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0));
        let mut marked = square(2, 5.0, Appearance::default());
        marked.appearance.effects.push(crop_marks());
        let mut nested = Node::group(NodeId(3), vec![Arc::new(stroked), Arc::new(marked)]);
        change(&mut nested);
        let mut pieces = Node::group(NodeId(4), vec![Arc::new(nested)]);
        pieces.extras_mut().clip_pieces = true;
        pieces.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();

        let (mut groups, mut members) = (0, vec![]);
        pieces.clip_paint().stroke.unwrap().walk(&mut |n| {
            groups += usize::from(n.id == NodeId(3));
            if n.path_data().is_some() {
                members.push((n.id, n.extras().operand_instance, n.appearance.has_crop_marks()));
            }
        });
        assert_eq!(groups, parts, "{what}");
        assert_eq!(members, [(NodeId(1), false, false), (NodeId(2), parts == 1, true)], "{what}");
    }
}

/// A nested group with a Transform effect stays whole in the stroke pass. The fill of the group around it
/// goes to its stroked piece, and its other piece, at any depth, is marked to take none of it.
#[test]
fn group_paint_leaves_out_unstroked_members_of_whole_nested_clipping_pieces() {
    let square = |id: u64, x: f64, look| Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), look);
    let stroked = square(1, 0.0, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0));
    let inner = Node::group(NodeId(6), vec![Arc::new(stroked), Arc::new(square(2, 30.0, Appearance::default()))]);
    let mut nested = Node::group(NodeId(3), vec![Arc::new(inner), Arc::new(square(7, 60.0, Appearance::default()))]);
    nested.appearance.effects.push(crate::Effect { id: "distort.transform".into(), params: serde_json::json!({"rotate": 30}), visible: true });
    let mut pieces = Node::group(NodeId(5), vec![Arc::new(nested)]);
    pieces.extras_mut().clip_pieces = true;
    pieces.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    pieces.appearance.effects.push(crate::Effect { id: crate::marks::CROP_MARKS.into(), params: serde_json::json!({}), visible: true });

    let mut left_out = vec![];
    pieces.clip_paint().stroke.unwrap().walk(&mut |n| {
        if n.path_data().is_some() {
            left_out.push((n.id, n.extras().operand_instance));
        }
    });
    assert_eq!(left_out, [(NodeId(1), false), (NodeId(2), true), (NodeId(7), true)]);
}

/// The marks of a stroked square without its stroke have the path of the square, for its effects to
/// change, and the visual bounds of the square with its stroke, which paints nothing, and with a contour
/// fill that reaches past it. A square in perspective has its visual box as the path.
#[test]
fn crop_marks_without_strokes_keep_the_path_and_the_reach_of_the_stroke() {
    use crate::color::{ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop};
    let square = Rect::new(0.0, 0.0, 100.0, 100.0);
    let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
    let mut piece = Node::path(NodeId(1), shapes::rectangle(square), look);
    piece.appearance.effects.push(crate::Effect { id: crate::marks::CROP_MARKS.into(), params: serde_json::json!({}), visible: true });
    let aligned = |align| {
        let mut n = piece.clone();
        n.appearance.stroke_mut().unwrap().align = align;
        n
    };
    let mut projected = piece.clone();
    let mut perspective = crate::PerspectiveAttachment::new("left", 0.0);
    perspective.projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.002, 0.0, 1.0]);
    projected.extras_mut().perspective = Some(Box::new(perspective));
    let mut filled = piece.clone();
    filled.appearance.set_fill(Paint::Gradient(Box::new(GradientPaint {
        contour: Some(ContourGradient { distance: 20.0, direction: ContourDirection::Outward, ..Default::default() }),
        ..GradientPaint::new(Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]))
    })));
    let cases = [
        ("inside", aligned(crate::StrokeAlign::Inside), true),
        ("centered", aligned(crate::StrokeAlign::Center), true),
        ("outside", aligned(crate::StrokeAlign::Outside), true),
        ("in perspective", projected, false),
        ("contour fill", filled, true),
    ];
    let mut reaches = vec![];
    for (what, piece, keeps_path) in cases {
        let marks = piece.clip_crop_marks().unwrap();
        assert!(!marks.strokes_as_clip() && !marks.appearance.has_drawn_stroke(), "{what}: no stroke is drawn");
        assert_eq!(marks.path_data() == piece.path_data(), keeps_path, "{what}");
        let reach = piece.visual_bounds().unwrap();
        assert_eq!(marks.visual_bounds(), Some(reach), "{what}");
        reaches.push(reach);
    }
    assert_eq!(reaches[..3], [square, square.inflate(2.0, 2.0), square.inflate(4.0, 4.0)]);
}

/// Without a region, a group of clipping pieces draws its Crop Marks alone over the art. A clipping path
/// and pieces with a region draw their strokes, and pieces without strokes do not ask for the region.
#[test]
fn clipping_pieces_draw_strokes_over_the_art_with_a_region_only() {
    let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
    let piece = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
    let mut pieces = Node::group(NodeId(2), vec![Arc::new(piece.clone())]);
    pieces.extras_mut().clip_pieces = true;
    let over = |clip: &Node, region: bool| clip.strokes_over_clip(clip.clip_paint().stroke, || region);
    assert_eq!(over(&pieces, false), None);
    assert_eq!(over(&pieces, true), pieces.clip_paint().stroke);
    let mut path = piece;
    path.set_clipping_path(true);
    let stroke = over(&path, false).unwrap();
    assert_eq!(stroke.appearance.stroke_paint(), Paint::solid(Color::BLACK));
    assert_eq!(pieces.strokes_over_clip(None, || panic!("no stroke needs a region")), None);

    pieces.appearance.effects.push(crate::Effect { id: crate::marks::CROP_MARKS.into(), params: serde_json::json!({}), visible: true });
    let marks = over(&pieces, false).unwrap();
    assert!(marks.appearance.has_crop_marks());
    let mut painted = 0;
    marks.walk(&mut |n| painted += usize::from(n.strokes_as_clip()));
    assert_eq!(painted, 0, "the marks have no stroke");
}

/// Beside a stroked piece, a nested group that is in the stroke pass for Crop Marks alone keeps no effect
/// that paints without painted input, which would cover the clipped art, and no fill of a group around
/// it paints it. The marks are those of the outer group or of the piece in the nested one.
#[test]
fn crop_marks_of_unstroked_nested_clipping_pieces_draw_nothing_else_over_the_art() {
    let effect = |id: &str, params| crate::Effect { id: id.into(), params, visible: true };
    let marks = || effect(crate::marks::CROP_MARKS, serde_json::json!({}));
    let square = |id: u64, x: f64, look| Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), look);
    let stroked = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
    let filled = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    // The effects of each node with `id` in `n`.
    let effects_of = |n: &Node, id: u64| {
        let mut found: Vec<Vec<String>> = vec![];
        n.walk(&mut |c| {
            if c.id == NodeId(id) {
                found.push(c.appearance.effects.iter().map(|e| e.id.clone()).collect());
            }
        });
        found
    };
    for (outer_marks, own_fill, reshaped) in [(true, false, false), (true, false, true), (true, true, false), (true, true, true), (false, true, true)]
    {
        let what = format!("marks on the outer group {outer_marks}, own fill {own_fill}, reshaped {reshaped}");
        let mut unstroked = square(2, 30.0, filled.clone());
        if !outer_marks {
            unstroked.appearance.effects.push(marks());
        }
        let mut nested = Node::group(NodeId(3), vec![Arc::new(unstroked)]);
        nested.appearance.effects.push(effect("rasterize", serde_json::json!({"background": "white"})));
        if reshaped {
            nested.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 5})));
        }
        let mut pieces = Node::group(NodeId(4), vec![Arc::new(square(1, 0.0, stroked.clone())), Arc::new(nested)]);
        pieces.extras_mut().clip_pieces = true;
        if own_fill {
            pieces.appearance = filled.clone().into();
        }
        if outer_marks {
            pieces.appearance.effects.push(marks());
        }

        let stroke = pieces.clip_paint().stroke.unwrap();
        let kept: Vec<String> = if reshaped { vec!["distort.transform".into()] } else { vec![] };
        assert_eq!(effects_of(&stroke, 3), [kept], "{what}: the nested group is there once, without its white background");
        let on_piece: Vec<String> = if outer_marks { vec![] } else { vec![crate::marks::CROP_MARKS.into()] };
        assert_eq!(effects_of(&stroke, 2), [on_piece], "{what}");
        assert_eq!(stroke.appearance.has_crop_marks(), outer_marks, "{what}");
        assert!(stroke.appearance.items.is_empty(), "{what}: no paint of the group reaches the unstroked piece");
        let painted = &stroke.children().unwrap()[0];
        assert_eq!(effects_of(painted, 1).len(), 1, "{what}: the stroked piece is painted");
        assert_eq!(effects_of(painted, 2).len(), 0, "{what}: the unstroked piece is not");
    }

    // Without a stroke, the group itself is there for the marks of its piece alone.
    let mut marked = square(2, 30.0, filled.clone());
    marked.appearance.effects.push(marks());
    let mut pieces = Node::group(NodeId(4), vec![Arc::new(marked)]);
    pieces.extras_mut().clip_pieces = true;
    pieces.appearance = filled.into();
    pieces.appearance.effects.push(effect("rasterize", serde_json::json!({"background": "white"})));
    let stroke = pieces.clip_paint().stroke.unwrap();
    assert!(stroke.appearance.effects.is_empty(), "no white background over the art");
    assert!(stroke.appearance.items.is_empty(), "the group's fill stays in the clip");
    assert!(stroke.children().unwrap()[0].appearance.has_crop_marks());
}

/// Crop Marks of clipping type with a painted frame draw once: over the clipped art, and not with the
/// frame behind it.
#[test]
fn crop_marks_of_clipping_type_are_not_drawn_with_its_frame() {
    let effect = |id: &str| crate::Effect { id: id.into(), params: serde_json::json!({}), visible: true };
    let mut t = crate::TextObject::point(Point::ZERO, "H", crate::CharStyle::default());
    t.kind = crate::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)) };
    t.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
    let mut n = Node::new(NodeId(9), NodeKind::Text(Box::new(t)));
    n.appearance.effects = vec![effect("distort.transform"), effect(crate::marks::CROP_MARKS)];
    let paint = n.clip_paint();
    assert!(paint.stroke.unwrap().appearance.has_crop_marks());
    let ids: Vec<String> = paint.background.unwrap().appearance.effects.iter().map(|e| e.id.clone()).collect();
    assert_eq!(ids, ["distort.transform"], "the frame keeps the other effects");
}

/// Crop Marks over the clipped art keep a plug-in effect of the clipping path that only changes shapes,
/// and not one that may paint.
#[test]
fn crop_marks_of_a_clipping_path_keep_the_plugin_effects_that_change_its_shape() {
    crate::hit::set_plugin_reshapes(|id| id == "plugin.test-clip-shape");
    let mut n = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 2.0)), Appearance::default());
    n.set_clipping_path(true);
    n.appearance.effects = ["plugin.test-clip-shape", "plugin.test-clip-paint", crate::marks::CROP_MARKS]
        .map(|id| crate::Effect { id: id.into(), params: serde_json::json!({}), visible: true })
        .to_vec();
    let marks = n.clip_paint().stroke.unwrap();
    let kept: Vec<&str> = marks.appearance.effects.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(kept, ["plugin.test-clip-shape", crate::marks::CROP_MARKS]);
}

/// The fills of a clipping path or of clipping type hold its strokes as hidden strokes only when an
/// Outline Stroke effect takes its settings from them.
#[test]
fn the_fills_of_a_clipping_object_keep_the_strokes_that_outline_stroke_takes() {
    let outline = || crate::Effect { id: "path.outlineStroke".into(), params: serde_json::json!({}), visible: true };
    let look = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 8.0);
    let plain = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), look);
    assert!(plain.clip_paint().fill.unwrap().appearance.stroke().is_none(), "no effect takes the stroke");
    let mut on_path = plain.clone();
    on_path.appearance.effects.push(outline());
    let mut on_fill = plain;
    on_fill.appearance.items[0].effects_mut().push(outline());
    for (what, path) in [("the path", on_path), ("the fill", on_fill)] {
        let fill = path.clip_paint().fill.unwrap();
        let stroke = fill.appearance.stroke().unwrap();
        assert_eq!((stroke.visible, stroke.width), (false, 8.0), "{what}");
        let again = fill.clip_paint();
        assert!(again.stroke.is_none(), "{what}: the hidden stroke paints nothing");
        assert_eq!(again.fill.unwrap(), fill, "{what}: the fills of the fills");
    }

    let mut t = crate::TextObject::point(Point::ZERO, "H", crate::CharStyle::default());
    t.runs[0].style.stroke_width = 4.0;
    t.runs.push(t.runs[0].clone());
    t.runs[0].style.stroke = Paint::solid(Color::BLACK);
    let weights = |n: &Node| {
        let NodeKind::Text(t) = &n.kind else { panic!("expected text") };
        assert!(t.runs.iter().all(|r| r.style.stroke.is_none()), "the fills paint no stroke");
        t.runs.iter().map(|r| r.style.stroke_width).collect::<Vec<_>>()
    };
    let plain = Node::new(NodeId(2), NodeKind::Text(Box::new(t)));
    assert!(!plain.clip_paint().fill.unwrap().extras().hidden_text_strokes);
    let warp = |measured: bool| crate::Effect { id: "warp.arc".into(), params: serde_json::json!({"strokeBounds": measured}), visible: true };
    let mut unmeasured = plain.clone();
    unmeasured.appearance.effects.push(warp(false));
    assert!(!unmeasured.clip_paint().fill.unwrap().extras().hidden_text_strokes, "a Warp without stroke bounds");
    let mut numeric = warp(true);
    numeric.params = serde_json::json!({"strokeBounds": 1});
    let effects = [("Outline Stroke", outline()), ("a Warp with stroke bounds", warp(true)), ("stroke bounds as a number", numeric)];
    for (what, effect) in effects {
        let mut text = plain.clone();
        text.appearance.effects.push(effect);
        let fill = text.clip_paint().fill.unwrap();
        assert!(fill.extras().hidden_text_strokes, "{what}");
        assert_eq!(weights(&fill), [4.0, 0.0], "{what}: only the first run has a stroke");
        assert_eq!(fill.clip_paint().fill.unwrap(), fill, "{what}: the fills of the fills");
        let NodeKind::Text(t) = &mut text.kind else { panic!("expected text") };
        t.xf = Affine::scale_non_uniform(1.0, 2.0);
        assert!(!text.clip_paint().fill.unwrap().extras().hidden_text_strokes, "{what}: type placed unevenly");
    }
}

/// The fills and the strokes of a clipping path each hold the other rows hidden for a visible live-effect
/// plug-in that is given them, and the fills of clipping type hold the weights of its characters' strokes.
#[test]
fn the_parts_of_a_clipping_object_keep_the_rows_a_plug_in_is_given() {
    let plugin = |visible: bool| crate::Effect { id: "plugin.test.shape".into(), params: serde_json::json!({}), visible };
    let look = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 8.0);
    let plain = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), look);
    // Whether each row of the part is a fill, and whether it shows.
    let rows = |n: &Node| n.appearance.items.iter().map(|i| (i.is_fill(), i.visible())).collect::<Vec<_>>();
    let parts = |n: &Node| {
        let paint = n.clip_paint();
        (paint.fill.unwrap(), paint.stroke.unwrap())
    };
    let alone = |n: &Node| {
        let (fill, stroke) = parts(n);
        rows(&fill) == [(true, true)] && rows(&stroke) == [(false, true)]
    };
    assert!(alone(&plain), "no plug-in");
    let mut hidden = plain.clone();
    hidden.appearance.effects.push(plugin(false));
    assert!(alone(&hidden), "a hidden plug-in");

    let mut on_path = plain.clone();
    on_path.appearance.effects.push(plugin(true));
    let (fill, stroke) = parts(&on_path);
    assert_eq!((rows(&fill), rows(&stroke)), (vec![(true, true), (false, false)], vec![(true, false), (false, true)]), "on the path");
    assert!(fill.clip_paint().stroke.is_none() && stroke.clip_paint().fill.is_none(), "hidden rows paint nothing");
    assert_eq!((fill.clip_paint().fill, stroke.clip_paint().stroke), (Some(fill.clone()), Some(stroke.clone())), "the parts of the parts");

    // On one row, only the part with that row holds the other.
    let on_row = |fill: bool| {
        let mut n = plain.clone();
        n.appearance.items.iter_mut().filter(|i| i.is_fill() == fill).for_each(|i| i.effects_mut().push(plugin(true)));
        let (fill, stroke) = parts(&n);
        (rows(&fill), rows(&stroke))
    };
    assert_eq!(on_row(true), (vec![(true, true), (false, false)], vec![(false, true)]), "on the fill");
    assert_eq!(on_row(false), (vec![(true, true)], vec![(true, false), (false, true)]), "on the stroke");

    let white = Paint::solid(Color::WHITE);
    let mut t = crate::TextObject::point(Point::ZERO, "H", crate::CharStyle { fill: white.clone(), ..Default::default() });
    (t.runs[0].style.stroke, t.runs[0].style.stroke_width) = (Paint::solid(Color::BLACK), 4.0);
    let mut text = Node::new(NodeId(2), NodeKind::Text(Box::new(t)));
    text.appearance.effects.push(plugin(true));
    let (fill, stroke) = parts(&text);
    let NodeKind::Text(t) = &fill.kind else { panic!("expected text") };
    assert_eq!((fill.extras().hidden_text_strokes, t.runs[0].style.stroke_width), (true, 4.0), "the weight of the characters' stroke");
    // The paint of the characters that each part does not paint, as (fill, stroke) for each run.
    let kept = |n: &Node| n.extras().hidden_text_paints.iter().map(|p| (p.fill.clone(), p.stroke.clone())).collect::<Vec<_>>();
    assert_eq!(kept(&fill), [(Paint::None, Paint::solid(Color::BLACK))], "the fill of type");
    assert_eq!(kept(&stroke), [(white.clone(), Paint::None)], "the stroke of type");
    assert_eq!(kept(&fill.clip_paint().fill.unwrap()), kept(&fill), "the fill of the fill");
    assert_eq!(kept(&text.only_fills().only_strokes()), [(white, Paint::solid(Color::BLACK))], "neither painted");
    text.appearance.effects[0].visible = false;
    let (fill, stroke) = parts(&text);
    assert_eq!([kept(&fill), kept(&stroke)], [vec![], vec![]], "a hidden plug-in");
}

#[test]
fn clipping_type_parts_keep_only_their_own_source_paints() {
    let fill = Paint::solid(Color::WHITE);
    let stroke = Paint::solid(Color::BLACK);
    let style = crate::CharStyle {
        fill: fill.clone(),
        stroke: stroke.clone(),
        stroke_width: 4.0,
        fill_plate_source: Some(Box::new(fill.clone())),
        stroke_plate_source: Some(Box::new(stroke.clone())),
        ..Default::default()
    };
    let mut node = Node::new(NodeId(1), NodeKind::Text(Box::new(crate::TextObject::point(Point::ZERO, "H", style))));
    node.appearance = Appearance::basic(fill.clone(), stroke.clone(), 4.0).into();
    node.appearance.stroke_mut().unwrap().plate_source = Some(Box::new(stroke.clone()));
    node.appearance.effects.push(crate::Effect { id: "path.outlineStroke".into(), params: serde_json::json!({}), visible: true });

    let parts = node.clip_paint();
    let fills = parts.fill.unwrap();
    let strokes = parts.stroke.unwrap();
    assert!(fills.appearance.stroke().unwrap().plate_source.is_none());
    assert_eq!(strokes.appearance.stroke().unwrap().plate_source.as_deref(), Some(&stroke));
    let NodeKind::Text(fills) = &fills.kind else { panic!("expected text") };
    let NodeKind::Text(strokes) = &strokes.kind else { panic!("expected text") };
    let filled = &fills.runs[0].style;
    let stroked = &strokes.runs[0].style;
    assert!(filled.stroke.is_none() && filled.stroke_plate_source.is_none());
    assert!(stroked.fill.is_none() && stroked.fill_plate_source.is_none());
    assert_eq!(filled.fill_plate_source.as_deref(), Some(&fill));
    assert_eq!(stroked.stroke_plate_source.as_deref(), Some(&stroke));
}

/// The fill and stroke of type that clips have none of its visible Pathfinder effects, whether the type is
/// marked as a clipping path or clips as the first member: they would combine its letters once the paint is
/// art of its own. The other effects and the mark stay.
#[test]
fn the_paint_of_clipping_type_leaves_out_its_pathfinder_effects() {
    let effect = |id: &str, visible| crate::Effect { id: id.into(), params: serde_json::json!({}), visible };
    let (fill, stroke) = (Paint::solid(Color::BLACK), Paint::solid(Color::WHITE));
    let style = crate::CharStyle { fill, stroke, stroke_width: 1.0, ..Default::default() };
    let mut n = Node::new(NodeId(9), NodeKind::Text(Box::new(crate::TextObject::point(Point::ZERO, "HO", style))));
    let kept = [effect("pathfinder.divide", false), effect("stylize.dropShadow", true)];
    n.appearance.effects = vec![effect("pathfinder.add", true), kept[0].clone(), kept[1].clone()];
    for marked in [false, true] {
        n.set_clipping_path(marked);
        let paint = n.clip_paint();
        for part in [paint.fill.unwrap(), paint.stroke.unwrap()] {
            assert_eq!(part.appearance.effects, kept, "marked: {marked}");
            assert_eq!(part.is_clipping_path(), marked);
        }
    }
}

/// The groups made of type's frame, as a clipping path's background and apart from the characters,
/// carry the type's effects but for its visible Pathfinder effects, which would combine the frame with
/// the characters. The characters keep those, and no other effect, so that they are combined, except in
/// type with 3D faces, whose effects are all on the group.
#[test]
fn groups_of_a_type_path_leave_out_the_types_pathfinder_effects() {
    let effect = |id: &str, visible| crate::Effect { id: id.into(), params: serde_json::json!({}), visible };
    let mut t = crate::TextObject::point(Point::ZERO, "H", crate::CharStyle::default());
    t.kind = crate::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)) };
    t.type_path_paint = Some(Box::new(Appearance::default_art()));
    let mut n = Node::new(NodeId(9), NodeKind::Text(Box::new(t)));
    let (add, hidden, shadow) = (effect("pathfinder.add", true), effect("pathfinder.divide", false), effect("stylize.dropShadow", true));
    n.appearance.effects = vec![add.clone(), hidden.clone(), shadow.clone()];
    let kept = [hidden, shadow];
    assert_eq!(n.appearance.effects_on_art(), kept);
    let characters = |n: &Node| n.separate_type_path().unwrap().children().unwrap()[1].appearance.effects.clone();
    assert!(n.combines_letters());
    assert_eq!(n.separate_type_path().unwrap().appearance.effects, kept);
    assert_eq!(characters(&n), std::slice::from_ref(&add));
    assert_eq!(n.clip_paint().background.unwrap().appearance.effects, kept);

    // After the paint, Subtract leaves the letters as they are, and no group carries it.
    let mut subtract = effect("pathfinder.subtract", true);
    subtract.params = serde_json::json!({"afterPaint": true});
    n.appearance.effects = vec![subtract.clone()];
    assert!(!n.combines_letters());
    assert!(n.appearance.effects_on_art().is_empty());
    subtract.params = serde_json::json!({"afterPaint": 1});
    n.appearance.effects = vec![subtract.clone()];
    assert!(!n.combines_letters(), "a switch stored as a number");
    n.appearance.effects = vec![subtract, add.clone()];
    assert!(n.combines_letters());

    n.appearance.effects = vec![add.clone()];
    assert!(n.separate_type_path().unwrap().appearance.effects.is_empty());
    let background = n.clip_paint().background.unwrap();
    assert!(matches!(background.kind, NodeKind::Path { .. }), "the frame alone, in no group");

    // The faces of a visible 3D effect are combined by a Pathfinder effect after it or before it,
    // and the groups are marked to leave their flat pieces apart until then.
    let extrude = effect("threeD.extrude", true);
    for faces in [[extrude.clone(), add.clone()], [add.clone(), extrude.clone()]] {
        n.appearance.effects = faces.to_vec();
        assert!(!n.combines_letters());
        assert!(characters(&n).is_empty());
        for group in [n.separate_type_path().unwrap(), n.clip_paint().background.unwrap()] {
            assert_eq!(group.appearance.effects, faces);
            assert!(group.awaits_faces());
        }
    }

    // A 3D effect on a fill of the type builds no faces from the frame.
    n.appearance = Appearance::default_art().into();
    n.appearance.items[0].effects_mut().push(extrude);
    n.appearance.effects = vec![add];
    assert!(n.separate_type_path().unwrap().appearance.effects.is_empty());
    assert!(matches!(n.clip_paint().background.unwrap().kind, NodeKind::Path { .. }), "the flat frame, in no group");
}

/// The group that takes the place of one object leaves out its visible Pathfinder effects, unless a
/// visible 3D effect builds faces for them to combine: from a path, a compound path, type or a live
/// object. On a visible fill or stroke it does so only for the first three. The Pathfinder effects of a
/// symbol instance do nothing on its faces either.
#[test]
fn effects_as_group_leave_out_pathfinder_effects_without_faces() {
    let effect = |id: &str, visible| crate::Effect { id: id.into(), params: serde_json::json!({}), visible };
    let (add, hidden) = (effect("pathfinder.add", true), effect("pathfinder.divide", false));
    let (extrude, flat, shadow) = (effect("threeD.extrude", true), effect("threeD.extrude", false), effect("stylize.dropShadow", true));
    let square = || Arc::new(Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
    let text = crate::TextObject::point(Point::ZERO, "H", crate::CharStyle::default());
    let warp = crate::EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
    let envelope = NodeKind::Envelope {
        content: vec![square()],
        kind: Box::new(warp),
        fidelity: 100.0,
        editing: false,
        options: Default::default(),
        frame: Box::new(Affine::IDENTITY),
    };
    let placed = crate::PlacedDocument {
        link: crate::LinkInfo::new("a.vectorcraft"),
        key: "k".into(),
        bounding: false,
        page_box: Default::default(),
        width: 10.0,
        height: 10.0,
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    let grid = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    let mesh = crate::GradientMesh::for_path(&grid, 1, 1, vectorcraft_color::Color::BLACK, crate::live::MeshAppearance::Flat, 0.0).unwrap();
    // Whether a 3D effect on the object, and one on its fill, build faces.
    let kinds = [
        ("path", square().kind.clone(), true, true),
        ("compound path", NodeKind::Compound { children: vec![square()], rule: FillRule::NonZero }, true, true),
        ("type", NodeKind::Text(Box::new(text)), true, true),
        ("instance", NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY }, false, false),
        ("blend", NodeKind::Blend { children: vec![square(), square()], spec: Box::default() }, true, false),
        ("envelope", envelope, true, false),
        ("repeat", NodeKind::Repeat(RepeatSpec::grid(vec![square()], 2.0, 2.0)), true, false),
        ("Intertwine group", NodeKind::Intertwine { children: vec![square(), square()] }, true, false),
        ("gradient mesh", NodeKind::Mesh(mesh), true, false),
        ("placed document", NodeKind::PlacedDocument(Box::new(placed)), true, false),
    ];
    for (what, kind, on_object, on_fill) in kinds {
        let mut n = Node::new(NodeId(1), kind);
        let mut with = |effects: &[&crate::Effect]| {
            n.appearance.effects = effects.iter().map(|e| (*e).clone()).collect();
            n.effects_as_group()
        };
        assert_eq!(with(&[&add, &hidden, &shadow]), [hidden.clone(), shadow.clone()], "{what}");
        assert_eq!(with(&[&flat, &add]), std::slice::from_ref(&flat), "{what}: a hidden 3D effect");
        let kept = if on_object { vec![extrude.clone(), add.clone()] } else { vec![extrude.clone()] };
        assert_eq!(with(&[&extrude, &add]), kept, "{what}");

        n.appearance = Appearance::default_art().into();
        n.appearance.effects = vec![add.clone()];
        n.appearance.items[0].effects_mut().push(extrude.clone());
        assert_eq!(n.effects_as_group().len(), usize::from(on_fill), "{what}: on the fill");
        let crate::AppearanceItem::Fill(fill) = &mut n.appearance.items[0] else { panic!("the fill") };
        fill.visible = false;
        assert!(n.effects_as_group().is_empty(), "{what}: a hidden fill has no faces");
    }
}

/// The group that takes an object's effects is marked as its flat pieces exactly when the object
/// itself has a visible 3D effect and a visible Pathfinder effect is among those taken.
#[test]
fn a_group_that_takes_effects_is_marked_when_it_waits_for_faces() {
    let effect = |id: &str, visible| crate::Effect { id: id.into(), params: serde_json::json!({}), visible };
    let (add, extrude, hidden) = (effect("pathfinder.add", true), effect("threeD.extrude", true), effect("threeD.extrude", false));
    let square = || Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let taken = |from: &Node| {
        let mut group = Node::group(NodeId(1), vec![Arc::new(square())]);
        group.appearance.effects.push(effect("stylize.dropShadow", true));
        // The mark of what it was made from is replaced.
        group.extras_mut().object_pieces = true;
        group.take_effects_as_group(from);
        assert_eq!(group.appearance.effects, from.effects_as_group());
        group.extras().object_pieces
    };
    for (effects, marked) in [
        (vec![extrude.clone(), add.clone()], true),
        (vec![add.clone(), extrude.clone()], true),
        (vec![extrude.clone()], false),
        (vec![add.clone()], false),
        (vec![hidden, add.clone()], false),
        (vec![], false),
    ] {
        let mut from = square();
        from.appearance.effects = effects.clone();
        assert_eq!(taken(&from), marked, "{effects:?}");
    }

    // The faces of a 3D effect on a fill are built from the object, not from the pieces.
    let mut from = square();
    from.appearance.effects = vec![add];
    from.appearance.items[0].effects_mut().push(extrude);
    assert_eq!(from.effects_as_group().len(), 1);
    assert!(!taken(&from));
}

/// A translucent frame stroke is detected while character paint is opaque and object rows are empty.
#[test]
fn type_path_frame_stroke_transparency_is_independent_of_characters() {
    let mut t = crate::TextObject::point(Point::ZERO, "Text", crate::CharStyle::default());
    t.kind = crate::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 80.0)) };
    let mut gradient = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default());
    gradient.gradient.stops[0].opacity = 0.5;
    t.type_path_paint = Some(Box::new(Appearance::basic(Paint::None, Paint::Gradient(Box::new(gradient)), 3.0)));
    let mut n = Node::new(NodeId(10), NodeKind::Text(Box::new(t)));
    assert!(n.shows_transparency());
    let NodeKind::Text(t) = &mut n.kind else { panic!("expected text") };
    t.type_path_paint.as_mut().unwrap().stroke_mut().unwrap().visible = false;
    assert!(!n.shows_transparency());
}

/// A path in a compound path gives it only an outline, so what makes the path itself see-through doesn't
/// count there, as it does in a group. What the compound path has does.
#[test]
fn the_paths_of_a_compound_path_show_no_transparency_of_their_own() {
    let square = || Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let mut faint = square();
    faint.opacity = 0.5;
    let mut blended = square();
    blended.blend = BlendMode::Multiply;
    let mut shaded = square();
    shaded.appearance.effects.push(crate::Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({}), visible: true });
    for (what, member) in [("opacity", faint), ("a blend mode", blended), ("an effect", shaded)] {
        let compound = |member: Node| Node::new(NodeId(2), NodeKind::Compound { children: vec![Arc::new(member)], rule: FillRule::NonZero });
        assert!(Node::group(NodeId(2), vec![Arc::new(member.clone())]).shows_transparency(), "{what} in a group");
        assert!(!compound(member).shows_transparency(), "{what} in a compound path");
        let mut own = compound(square());
        own.opacity = 0.5;
        assert!(own.shows_transparency(), "the compound path's own opacity");
    }
}

#[test]
fn clipping_marks_can_be_set_and_cleared_on_different_node_kinds() {
    let rect = |id: u64, x: f64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 4.0, 2.0)), Appearance::default_art()));
    // A path keeps it in its kind, with no extras.
    let mut p = (*rect(1, 0.0)).clone();
    p.set_clipping_path(true);
    assert!(p.is_clipping_path() && matches!(p.kind, NodeKind::Path { clipping: true, .. }) && p.extras_box().is_none());
    p.set_clipping_path(false);
    assert!(!p.is_clipping_path());
    // A compound path keeps it in its extras, which go when it comes off; files don't write it.
    let mut c = Node::new(NodeId(2), NodeKind::Compound { children: vec![rect(3, 0.0)], rule: FillRule::NonZero });
    c.set_clipping_path(true);
    assert!(c.is_clipping_path() && c.extras().clipping);
    let back: Node = serde_json::from_value(serde_json::to_value(&c).unwrap()).unwrap();
    assert!(!back.is_clipping_path());
    let mut group = Node::group(NodeId(5), vec![Arc::new(c.clone()), rect(6, 1.0)]);
    group.set_clips(true);
    let reopened: Node = serde_json::from_value(serde_json::to_value(&group).unwrap()).unwrap();
    assert!(reopened.children().unwrap()[0].is_clipping_path());
    assert!(!reopened.children().unwrap()[1].is_clipping_path());
    c.set_clipping_path(false);
    assert!(!c.is_clipping_path() && c.extras_box().is_none());
    // A path that carries the mark in its extras (made from another object) is marked, and taking
    // it off clears it there too.
    let mut q = (*rect(4, 0.0)).clone();
    q.extras_mut().clipping = true;
    assert!(q.is_clipping_path());
    let back: Node = serde_json::from_value(serde_json::to_value(&q).unwrap()).unwrap();
    assert!(matches!(back.kind, NodeKind::Path { clipping: true, .. }));
    q.set_clipping_path(false);
    assert!(!q.is_clipping_path() && q.extras_box().is_none());
}

/// A 4 pt square at `x`.
fn clip_square(id: u64, x: f64) -> Arc<Node> {
    Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 4.0, 4.0)), Appearance::default_art()))
}

/// A blend of two squares with two steps.
fn clip_blend(id: u64, x: f64) -> Arc<Node> {
    let spec = BlendSpec { spacing: crate::BlendSpacing::Steps(2), ..Default::default() };
    Arc::new(Node::new(NodeId(id), NodeKind::Blend { children: vec![clip_square(id + 1, x), clip_square(id + 2, x + 20.0)], spec: Box::new(spec) }))
}

fn clip_group(id: u64, children: Vec<Arc<Node>>) -> Arc<Node> {
    Arc::new(Node::new(NodeId(id), NodeKind::Group { children, clip: true }))
}

fn hidden_copy(n: &Node) -> Arc<Node> {
    Arc::new(Node { visible: false, ..n.clone() })
}

/// The live art in a blend or repeat that clips takes from the object limit only where it adds to
/// the region.
#[test]
fn a_live_clipping_path_evaluates_only_the_live_art_it_clips_by() {
    use crate::live::{expand_deep, expanded_group, generation_refusals, with_generation_budget};

    let skipped = [
        ("a hidden member", hidden_copy(&clip_blend(10, 0.0))),
        ("a member of a hidden group", hidden_copy(&Node::group(NodeId(13), vec![clip_blend(10, 0.0)]))),
        ("art that a nested clip group clips", clip_group(13, vec![clip_square(14, 60.0), clip_blend(10, 0.0)])),
    ];
    let shown = clip_blend(20, 100.0);
    let needed = expanded_group(&shown, None).count();
    for (what, skipped) in skipped {
        let source = Arc::new(Node::group(NodeId(2), vec![skipped, shown.clone()]));
        let blend = NodeKind::Blend { children: vec![source.clone()], spec: Default::default() };
        let repeat = NodeKind::Repeat(RepeatSpec::grid(vec![source], 2.0, 2.0));
        for (kind, copies) in [(blend, 1), (repeat, 9)] {
            let clip = Node::new(NodeId(1), kind);
            let region = clip.clip_shapes(None);
            assert!(!region.is_empty(), "{what}");
            assert_eq!(region, expand_deep(&clip, None).clip_shapes(None), "{what}, {copies} copies");

            // Room for the object's own copies and for the shown blend in each of them.
            let room = expanded_group(&clip, None).count() + copies * needed;
            let refusals = generation_refusals();
            assert_eq!(with_generation_budget(room, || clip.clip_shapes(None)), region, "{what}, {copies} copies");
            assert_eq!(generation_refusals(), refusals, "{what}, {copies} copies");

            let short = with_generation_budget(room - 1, || clip.clip_shapes(None));
            assert!(short.len() < region.len(), "{what}, {copies} copies");
            assert_ne!(generation_refusals(), refusals, "a blend that adds to the region and does not fit is reported");
        }
    }
}

/// `depth` Smooth Color blends, each one the first key of the blend around it. `wrap` makes the key
/// from the blend inside it.
fn nested_smooth_blends(depth: u64, wrap: fn(Node) -> Node) -> Node {
    let square = |id: u64, x: f64| {
        let art = Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::BLACK), 4.0);
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), art))
    };
    let blend = |level: u64, first: Arc<Node>| {
        let children = vec![first, square(10 * level + 1, 100.0 * level as f64)];
        Node::new(NodeId(10 * level), NodeKind::Blend { children, spec: Box::default() })
    };
    (2..=depth).fold(blend(1, square(1, 0.0)), |inner, level| blend(level, Arc::new(wrap(inner))))
}

/// `node` as a separation plate has it: its blends keep their source keys, and its paths lose their
/// strokes.
fn on_a_plate(node: &Node) -> Node {
    let mut plate = node.clone();
    if let NodeKind::Blend { children, spec } = &mut plate.kind {
        crate::blend::retain_plate_sources(children, spec);
    }
    if matches!(plate.kind, NodeKind::Path { .. }) {
        plate.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    }
    for child in plate.children_mut().into_iter().flatten() {
        *child = Arc::new(on_a_plate(child));
    }
    plate
}

/// Nested blends on a plate hold the same source keys, so a transform reaches the art drawn and
/// the source art once each, however deep the blends are, and leaves the source keys shared.
#[test]
fn nested_plate_source_keys_are_transformed_once() {
    let transformed = |node: &mut Node| {
        let before = NODES_TRANSFORMED.with(std::cell::Cell::get);
        node.transform(Affine::translate((5.0, 5.0)), false);
        NODES_TRANSFORMED.with(std::cell::Cell::get) - before
    };
    let group = |inner| Node::group(NodeId(1000), vec![Arc::new(inner)]);
    type Wrap = fn(Node) -> Node;
    let wraps: [(&str, Wrap); 2] = [("a blend", |inner| inner), ("a group", group)];
    for (key, wrap) in wraps {
        for depth in [1, 2, 6] {
            let mut composite = nested_smooth_blends(depth, wrap);
            let mut plate = on_a_plate(&composite);
            let nodes = transformed(&mut composite);
            // The source art is every node except the outermost blend.
            assert_eq!(transformed(&mut plate), 2 * nodes - 1, "{key} as the key, {depth} deep");
            assert_eq!(transformed(&mut plate), 2 * nodes - 1, "{key} as the key, {depth} deep, transformed again");
        }
    }
}

/// The 10 by 10 square `id` at the origin.
fn plain_square(id: u64) -> Node {
    let art = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 4.0);
    Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), art)
}

/// The art of the opacity mask of `n`.
fn mask_art(n: &Node) -> &Arc<Node> {
    &n.extras().mask.as_deref().unwrap().art
}

#[test]
fn counting_nested_shared_masks_includes_each_use_and_saturates() {
    let nest = |inner: Node, level: u64| {
        let mask = OpacityMask::new(inner, true);
        let masked = |id: u64| Arc::new(Node::group(NodeId(id), vec![]).with_mask(Some(Box::new(mask.clone()))));
        Node::group(NodeId(10 * level), vec![masked(10 * level + 1), masked(10 * level + 2)])
    };
    let once = nest(plain_square(1), 1);
    assert_eq!(once.count_with_masks(), 5);

    let nested = (2..=70).fold(once, nest);
    assert_eq!(nested.count_with_masks(), usize::MAX);
}

/// A linked mask shared by graph design art and regular art moves once and stays shared.
#[test]
fn graph_design_and_regular_art_share_a_transformed_linked_mask() {
    let mask = OpacityMask::new(plain_square(3), true);
    let mut design = plain_square(1).with_mask(Some(Box::new(mask.clone())));
    design.extras_mut().graph_design_art = true;
    let regular = plain_square(2).with_mask(Some(Box::new(mask)));
    let mut graph = Node::group(NodeId(4), vec![Arc::new(design), Arc::new(regular)]);
    graph.extras_mut().graph = Some(Box::default());

    graph.transform(Affine::translate((5.0, 0.0)), false);

    let children = graph.children().unwrap();
    let art = mask_art(&children[0]);
    assert!(Arc::ptr_eq(art, mask_art(&children[1])));
    assert_eq!(art.geometric_bounds().unwrap().x0, 5.0);
}

/// Opacity masks nested in one another, each shared by two objects, are transformed once each
/// however deep they are, and the objects go on sharing them. So are unlinked ones that placed art takes along.
#[test]
fn nested_shared_opacity_masks_are_transformed_once() {
    const DEPTH: u64 = 20;
    for linked in [true, false] {
        let mut art = (1..=DEPTH).fold(plain_square(1), |inner, level| {
            let mask = OpacityMask { linked, ..OpacityMask::new(inner, true) };
            let masked = |id| Arc::new(plain_square(id).with_mask(Some(Box::new(mask.clone()))));
            Node::group(NodeId(10 * level), vec![masked(10 * level + 1), masked(10 * level + 2)])
        });
        let before = NODES_TRANSFORMED.with(std::cell::Cell::get);
        crate::pattern::place_art(&mut art, Affine::translate((5.0, 0.0)), false);
        // A group and its two members at each depth, and the innermost square.
        assert_eq!(NODES_TRANSFORMED.with(std::cell::Cell::get) - before, 3 * DEPTH as usize + 1, "linked {linked}");
        for depth in 0..DEPTH {
            let [a, b] = [0, 1].map(|i| mask_art(&art.children().unwrap()[i]).clone());
            assert!(Arc::ptr_eq(&a, &b), "linked {linked}, {depth} deep");
            art = (*a).clone();
        }
        assert_eq!(art.geometric_bounds(), Some(Rect::new(5.0, 0.0, 15.0, 10.0)), "linked {linked}");
    }
}

/// Placing unlinked masks stops on a canceled thread when its record says so, and only then.
#[test]
fn placing_opacity_masks_stops_when_canceled() {
    let mask = OpacityMask { linked: false, ..OpacityMask::new(plain_square(1), true) };
    let masked = |id| Arc::new(plain_square(id).with_mask(Some(Box::new(mask.clone()))));
    let token = crate::cancel::CancelToken::new();
    token.cancel();
    let left_edges = [TransformedMasks::stopping_when_canceled(), TransformedMasks::default()].map(|mut masks| {
        let mut art = Node::group(NodeId(4), vec![masked(2), masked(3)]);
        crate::cancel::scope(&token, None, || {
            crate::pattern::place_unlinked_masks(&mut art, Affine::translate((5.0, 0.0)), false, &mut masks);
        });
        [0, 1].map(|i| mask_art(&art.children().unwrap()[i]).geometric_bounds().unwrap().x0)
    });
    assert_eq!(left_edges, [[0.0, 0.0], [5.0, 5.0]]);
}

/// Repeats whose source art shares an opacity mask go on sharing it when they are transformed together.
#[test]
fn repeats_share_a_transformed_opacity_mask() {
    let source = Arc::new(plain_square(1).with_mask(Some(Box::new(OpacityMask::new(plain_square(2), true)))));
    let repeat = |id| Arc::new(Node::new(NodeId(id), NodeKind::Repeat(RepeatSpec::grid(vec![source.clone()], 5.0, 5.0))));
    let mut art = Node::group(NodeId(3), vec![repeat(4), repeat(5)]);
    art.transform(Affine::translate((5.0, 0.0)), false);
    let [a, b] = [0, 1].map(|i| match &art.children().unwrap()[i].kind {
        NodeKind::Repeat(spec) => mask_art(&spec.source[0]).clone(),
        kind => panic!("not a Repeat: {kind:?}"),
    });
    assert!(Arc::ptr_eq(&a, &b));
    assert_eq!(a.geometric_bounds(), Some(Rect::new(5.0, 0.0, 15.0, 10.0)));
}

/// Of the objects that one edit transforms, those that take the same transform go on sharing their
/// opacity mask, and the others get a copy with their own transform and stroke scaling.
#[test]
fn an_edit_shares_an_opacity_mask_for_each_transform_of_it() {
    let masked = plain_square(1).with_mask(Some(Box::new(OpacityMask::new(plain_square(2), true))));
    let mut masks = TransformedMasks::default();
    let mut transformed = |by: Affine, strokes: bool| {
        let mut n = masked.clone();
        n.transform_with(by, strokes, &mut masks);
        mask_art(&n).clone()
    };
    let [first, other, same] = [5.0, 7.0, 5.0].map(|x| transformed(Affine::translate((x, 0.0)), false));
    assert_eq!([&same, &other].map(|art| Arc::ptr_eq(&first, art)), [true, false]);
    assert_eq!([&first, &other].map(|art| art.geometric_bounds().unwrap().x0), [5.0, 7.0]);
    let [thin, thick, same] = [false, true, false].map(|strokes| transformed(Affine::scale(2.0), strokes));
    assert_eq!([&same, &thick].map(|art| Arc::ptr_eq(&thin, art)), [true, false]);
    assert_eq!([&thin, &thick].map(|art| art.appearance.stroke().unwrap().width), [4.0, 8.0]);
}

/// A linked and an unlinked opacity mask with the same art share the placed one, and so do the masks nested in them.
#[test]
fn placed_art_shares_a_mask_that_is_linked_on_one_object_only() {
    let masked = |id, inner: &Arc<Node>, linked| {
        let mask = OpacityMask { art: inner.clone(), linked, ..OpacityMask::new(plain_square(1), true) };
        Arc::new(plain_square(id).with_mask(Some(Box::new(mask))))
    };
    let pair = |id, inner: &Arc<Node>| Node::group(NodeId(id), vec![masked(id + 1, inner, true), masked(id + 2, inner, false)]);
    let inner = Arc::new(pair(20, &Arc::new(plain_square(10))));
    let mut art = pair(30, &inner);
    crate::pattern::place_art(&mut art, Affine::translate((5.0, 0.0)), false);
    let arts = |n: &Node| [0, 1].map(|i| mask_art(&n.children().unwrap()[i]).clone());
    let [a, b] = arts(&art);
    assert!(Arc::ptr_eq(&a, &b));
    let [a, b] = arts(&a);
    assert!(Arc::ptr_eq(&a, &b));
    assert_eq!(a.geometric_bounds(), Some(Rect::new(5.0, 0.0, 15.0, 10.0)));
}

/// An envelope that clips bends no live art of hidden members, of what a nested clip group clips or
/// of opacity masks, and clips to the same region.
#[test]
fn a_clipping_envelope_bends_only_the_live_art_it_clips_by() {
    use crate::live::{expand_deep, expanded_group, with_placement_work};

    let mut masked = (*clip_square(5, 0.0)).clone();
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new((*clip_blend(10, 0.0)).clone(), true)));
    let hidden_clip = hidden_copy(&Node::group(NodeId(13), vec![hidden_copy(&clip_blend(10, 0.0)), clip_square(5, 8.0)]));
    // A visible template layer adds its members' shapes to the region.
    let mut template = Node::layer(NodeId(15), "Template", LayerColor::Preset(0));
    let NodeKind::Layer { children, template: marked, .. } = &mut template.kind else { panic!("expected a layer") };
    (*children, *marked) = (vec![clip_group(16, vec![clip_blend(20, 0.0), clip_blend(10, 0.0)])], true);
    let contents = [
        ("a hidden member", vec![hidden_copy(&clip_blend(10, 0.0)), clip_square(5, 8.0)]),
        ("art that a nested clip group clips", vec![clip_group(13, vec![clip_square(5, 8.0), clip_blend(10, 0.0)])]),
        ("an opacity mask", vec![Arc::new(masked)]),
        ("a hidden member of a hidden clipping path", vec![clip_group(14, vec![hidden_clip])]),
        ("a nested clip group in a template layer", vec![Arc::new(template)]),
    ];
    for (what, content) in contents {
        let clip = Node::new(
            NodeId(1),
            NodeKind::Envelope {
                content,
                kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 30.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                frame: Box::new(Affine::IDENTITY),
                options: Default::default(),
                fidelity: 50.0,
                editing: false,
            },
        );
        let region = clip.clip_shapes(None);
        assert!(!region.is_empty(), "{what}");
        assert_eq!(region, expand_deep(&clip, None).clip_shapes(None), "{what}");

        // The region pays once for each object, so evaluating all of the art spends `all` or more.
        let all = expanded_group(&clip, None).count_with_masks();
        let mut left = 100_000;
        assert_eq!(with_placement_work(&mut left, || (clip.clip_shapes(None), 0)), Some((region, 0)), "{what}");
        let used = 100_000 - left;
        assert!(used < all, "{what}: {used} of {all}");
    }
}

/// An opacity mask on a blend inside a clipping envelope adds no placement work or clipping geometry.
#[test]
fn a_clipping_envelope_spends_no_work_on_its_blends_own_mask() {
    use crate::live::with_placement_work;

    let blend = clip_blend(20, 100.0);
    let mask = Node::group(NodeId(30), (0..256).map(|i| clip_square(31 + i, i as f64)).collect());
    let masked = Arc::new((*blend).clone().with_mask(Some(Box::new(OpacityMask::new(mask, true)))));
    let evaluate = |blend| {
        let clip = Node::new(
            NodeId(1),
            NodeKind::Envelope {
                content: vec![blend],
                kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 30.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                frame: Box::new(Affine::IDENTITY),
                options: Default::default(),
                fidelity: 50.0,
                editing: false,
            },
        );
        let mut left = 100_000;
        let (region, _) = with_placement_work(&mut left, || (clip.clip_shapes(None), 0)).unwrap();
        (region, 100_000 - left)
    };
    let (region, spent) = evaluate(blend);
    assert!(!region.is_empty());
    assert_eq!(evaluate(masked), (region, spent));
}

/// The placement budget pays once for each object a clipping blend makes.
#[test]
fn a_clipping_blend_spends_its_expanded_object_count() {
    use crate::live::{expanded_group, with_placement_work};

    let blend = clip_blend(20, 100.0);
    let region = blend.clip_shapes(None);
    assert!(!region.is_empty());
    let mut left = expanded_group(&blend, None).count_with_masks();
    assert_eq!(with_placement_work(&mut left, || (blend.clip_shapes(None), 0)), Some((region, 0)));
    assert_eq!(left, 0);
}

/// A hidden clipping path supplies its region, also when it is live or in a live object.
#[test]
fn a_hidden_live_clipping_path_keeps_its_region() {
    let shown = clip_blend(20, 100.0);
    let region = shown.clip_shapes(None);
    assert_eq!(region.len(), 4, "two keys and two steps");
    assert_eq!(hidden_copy(&shown).clip_shapes(None), region);

    let nested = clip_group(3, vec![hidden_copy(&shown), clip_square(4, 0.0)]);
    let clip = Node::new(NodeId(1), NodeKind::Blend { children: vec![nested], spec: Default::default() });
    assert_eq!(clip.clip_shapes(None), region);
}

/// A distorted image in a blend that clips gives the shape its corners make, without the pieces
/// its pixels are cut into.
#[test]
fn a_distorted_image_in_a_live_clipping_path_clips_by_its_corners() {
    use crate::live::{expanded_group, with_generation_budget};

    let pixels =
        ImageObject { key: "k".into(), width: 100, height: 100, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    let mut image = Node::new(NodeId(2), NodeKind::Image(Box::new(pixels)));
    image.set_image_corners([(40.0, 0.0), (60.0, 0.0), (100.0, 100.0), (0.0, 100.0)].map(|(x, y)| Point::new(x, y))).unwrap();
    assert!(image.is_distorted_image());
    let clip = Node::new(NodeId(1), NodeKind::Blend { children: vec![Arc::new(image.clone())], spec: Default::default() });
    let room = expanded_group(&clip, None).count();
    assert_eq!(with_generation_budget(room, || clip.clip_shapes(None)), image.clip_shapes(None));
}

/// The blends of a transformed plate count their steps from the composite's keys under the same
/// transforms, at every depth, and the art drawn is the plate's own.
#[test]
fn transformed_plates_keep_the_composites_step_counts() {
    fn blends(node: &Node) -> Vec<(&Vec<Arc<Node>>, &BlendSpec)> {
        let mut found = Vec::new();
        node.walk(&mut |n| {
            if let NodeKind::Blend { children, spec } = &n.kind {
                found.push((children, &**spec));
            }
        });
        found
    }
    let mut composite = nested_smooth_blends(4, |inner| inner);
    let mut plate = on_a_plate(&composite);
    let transforms = [
        (Affine::translate((30.0, -20.0)), false),
        (Affine::scale(2.5), true),
        (Affine::rotate(0.4), false),
        (Affine::scale_non_uniform(-0.5, 3.0), false),
    ];
    for (a, strokes) in transforms {
        composite.transform(a, strokes);
        plate.transform(a, strokes);
        assert_eq!(plate, on_a_plate(&composite), "transforming the plate gives the plate of the transformed art");
        let (shown, separated) = (blends(&composite), blends(&plate));
        assert_eq!((shown.len(), separated.len()), (4, 4));
        for ((keys, spec), (plate_keys, plate_spec)) in shown.into_iter().zip(separated) {
            assert_eq!(&plate_spec.plate_source_keys, keys);
            assert_eq!(crate::blend::blend_steps(plate_keys, plate_spec), crate::blend::blend_steps(keys, spec));
        }
    }
}

/// A path transformed and back has a plain port frame, and equals the path it was without it. A scaled frame, and one
/// that a turned box does not stand for, are not plain.
#[test]
fn a_plain_port_frame_is_one_along_the_bounding_box() {
    let path = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)), Appearance::default_art());
    let mut scaled = path.clone();
    scaled.transform(Affine::scale_non_uniform(2.0, 1.0), false);
    assert!(scaled.extras().port_frame.is_some(), "the scale gives the path a frame");
    assert!(!scaled.has_plain_port_frame(), "a scaled frame is not plain");
    scaled.transform(Affine::scale_non_uniform(0.5, 1.0), false);
    assert!(scaled.has_plain_port_frame());
    scaled.extras_mut().port_frame = None;
    assert!(!scaled.has_plain_port_frame(), "there is no frame");
    assert_eq!(scaled, path);

    let mut turned = path.clone();
    turned.transform(Affine::rotate(0.5), false);
    assert!(turned.has_plain_port_frame(), "the frame turns with the box");
    let along_box = turned.box_port_frame();
    turned.extras_mut().port_frame = Some(along_box * Affine::scale(1.0 + 1e-15));
    turned.settle_port_frame();
    assert_eq!(turned.extras().port_frame, Some(along_box), "settling takes the rounding off");
    let scaled = Some(along_box * Affine::scale(2.0));
    turned.extras_mut().port_frame = scaled;
    turned.settle_port_frame();
    assert_eq!(turned.extras().port_frame, scaled, "and leaves another frame");

    let mut reset = path.clone();
    reset.transform(Affine::rotate(0.5), false);
    reset.bbox_angle = 0.0;
    reset.transform(Affine::rotate(-0.5), false);
    assert_ne!(reset.bbox_angle, 0.0, "a box reset while the path was turned turns with it");
    assert!(reset.extras().port_frame.is_some(), "the frame says where the path's sides are");
    assert!(!reset.has_plain_port_frame(), "a frame on the page's axes is not along a turned box");
}

/// A copy of a node is equal to it until any one field changes, and copies that share their
/// children are compared without reading the children.
#[test]
fn nodes_are_equal_until_a_field_changes_and_shared_children_are_not_read() {
    let child = Arc::new(Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 2.0)), Appearance::default_art()));
    let group = Node::group(NodeId(1), vec![child]);
    let compared = || NODES_COMPARED.with(std::cell::Cell::get);
    let before = compared();
    assert_eq!(group, group.clone());
    assert_eq!(compared(), before + 1, "the group, not its shared child");
    let mut unshared = group.clone();
    if let Some(children) = unshared.children_mut() {
        children[0] = Arc::new(Node::clone(&children[0]));
    }
    let before = compared();
    assert_eq!(group, unshared);
    assert_eq!(compared(), before + 2, "the group and its child");

    type Change = fn(&mut Node);
    let changes: [(&str, Change); 14] = [
        ("id", |n| n.id = NodeId(9)),
        ("name", |n| n.name = Some("n".into())),
        ("visible", |n| n.visible = !n.visible),
        ("locked", |n| n.locked = !n.locked),
        ("opacity", |n| n.opacity = 0.5),
        ("blend", |n| n.blend = BlendMode::Multiply),
        ("isolate", |n| n.isolate = !n.isolate),
        ("knockout", |n| n.knockout = Knockout::On),
        ("knockout_shape", |n| n.knockout_shape = !n.knockout_shape),
        ("appearance", |n| n.appearance = Appearance::default_art().into()),
        ("kind", |n| n.children_mut().unwrap().clear()),
        ("a child", |n| Arc::make_mut(&mut n.children_mut().unwrap()[0]).opacity = 0.5),
        ("bbox_angle", |n| n.bbox_angle = 30.0),
        ("extras", |n| n.extras_mut().pixel_aligned = true),
    ];
    for (field, change) in changes {
        let mut changed = group.clone();
        change(&mut changed);
        assert_ne!(group, changed, "{field}");
    }
}

#[test]
fn automatic_layer_names_read_the_previous_wire_key() {
    let mut layer = Node::layer(NodeId(1), "Layer 1", crate::LayerColor::Preset(0));
    layer.extras_mut().auto_layer_name = Some(1);
    let mut wire = serde_json::to_value(layer).unwrap();
    let previous = wire.as_object_mut().unwrap().remove("auto_layer_name").unwrap();
    wire.as_object_mut().unwrap().insert("eps_page_layer".into(), previous);
    let read: Node = serde_json::from_value(wire).unwrap();
    assert_eq!(read.extras().auto_layer_name, Some(1));
    let saved = serde_json::to_value(read).unwrap();
    assert_eq!(saved["auto_layer_name"], 1);
    assert!(saved.get("eps_page_layer").is_none());
}

/// A number too large for the stored type reads as infinity, which a saved file can't hold.
#[test]
fn extras_leave_out_numbers_that_are_not_finite() {
    let group = serde_json::to_value(Node::group(NodeId(1), vec![])).unwrap();
    for (key, value) in [
        ("warp_outline", serde_json::json!([[0.0, 0.0], [1e39, 0.0], [0.5, 0.75]])),
        ("envelope_edit_margin", serde_json::json!([0.5, 0.5, 1e39, 0.25])),
    ] {
        let mut wire = group.clone();
        wire.as_object_mut().unwrap().insert(key.into(), value);
        let read: Node = serde_json::from_value(wire).unwrap();
        assert!(serde_json::to_value(read).unwrap().get(key).is_none(), "{key}");
    }
}

/// Frame effects remain background artwork while character pieces omit the frame.
#[test]
fn clipping_type_keeps_an_effect_only_frame_as_background() {
    let mut text = crate::TextObject::point(Point::ZERO, "H", crate::CharStyle::default());
    text.kind = crate::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)) };
    let appearance = Appearance {
        effects: vec![crate::Effect { id: "rasterize".into(), params: serde_json::json!({"background": "white"}), visible: true }],
        ..Default::default()
    };
    text.type_path_paint = Some(Box::new(appearance.clone()));
    let mut node = Node::new(NodeId(9), NodeKind::Text(Box::new(text)));
    node.set_clipping_path(true);
    let paint = node.clip_paint();
    let background = paint.background.unwrap();
    assert_eq!(*background.appearance, appearance);
    assert!(!background.is_clipping_path());
    let fill = paint.fill.unwrap();
    let NodeKind::Text(text) = &fill.kind else { panic!("expected text") };
    assert!(text.type_path_paint.is_none(), "the character piece excludes the frame");
    assert!(paint.stroke.is_none());
    let NodeKind::Text(text) = &mut node.kind else { panic!("expected text") };
    text.type_path_paint.as_mut().unwrap().effects[0] =
        crate::Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 5.0}), visible: true };
    assert!(node.clip_paint().background.is_none(), "blur without painted input supplies no background");
    let NodeKind::Text(text) = &mut node.kind else { panic!("expected text") };
    text.type_path_paint.as_mut().unwrap().effects = appearance.effects;
    node.visible = false;
    assert!(node.clip_paint().background.is_none());
}

/// A white image on the frame of clipping type is art while it is among the last 16 Rasterize
/// effects, the only ones drawn.
#[test]
fn clipping_type_counts_only_the_last_sixteen_rasterize_effects_on_the_frame() {
    let on = |back: &str| crate::Effect { id: "rasterize".into(), params: serde_json::json!({"background": back}), visible: true };
    for (clear_count, kept) in [(16, false), (15, true)] {
        let mut text = crate::TextObject::point(Point::ZERO, "H", crate::CharStyle::default());
        text.kind = crate::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)) };
        let effects = std::iter::once(on("white")).chain(std::iter::repeat_n(on("transparent"), clear_count)).collect();
        text.type_path_paint = Some(Box::new(Appearance { effects, ..Default::default() }));
        let mut node = Node::new(NodeId(9), NodeKind::Text(Box::new(text)));
        node.set_clipping_path(true);
        assert_eq!(node.clip_paint().background.is_some(), kept, "{clear_count} transparent Rasterize effects after white");
    }
}

/// A stroke of no weight is art of a clipping path when an effect of its own paints without input:
/// on the frame of type, on type itself and on a path. A Rasterize without a background or with
/// Create Clipping Mask alone gives none, nor does one on a stroke that is hidden or has no paint.
#[test]
fn a_clipping_path_keeps_a_stroke_of_no_weight_that_its_effect_paints() {
    let image = |background: &str, mask: serde_json::Value| {
        let params = serde_json::json!({"background": background, "clippingMask": mask});
        crate::Effect { id: "rasterize".into(), params, visible: true }
    };
    let (white, clear) = (image("white", false.into()), image("transparent", false.into()));
    let (white_mask, clear_mask) = (image("white", true.into()), image("transparent", true.into()));
    let white_then_clear = |count| std::iter::once(white.clone()).chain(std::iter::repeat_n(clear.clone(), count)).collect();
    let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
    let cases = [
        ("a white image", vec![white.clone()], black.clone(), true, true),
        ("a clear image", vec![clear.clone()], black.clone(), true, false),
        ("a white image clipped to the stroke", vec![white_mask], black.clone(), true, false),
        ("a white image with a numeric clipping mask", vec![image("white", 1.into())], black.clone(), true, false),
        ("a white image and a mask of it", vec![white.clone(), clear_mask.clone()], black.clone(), true, true),
        ("a mask and a white image", vec![clear_mask, white.clone()], black.clone(), true, true),
        ("a white image followed by 16 clear images", white_then_clear(16), black.clone(), true, false),
        ("a white image followed by 15 clear images", white_then_clear(15), black.clone(), true, true),
        ("a hidden stroke", vec![white.clone()], black, false, false),
        ("a stroke without a paint", vec![white], vectorcraft_color::Paint::None, true, false),
    ];
    for (what, effects, paint, visible, kept) in cases {
        let mut stroke = crate::StrokeLayer::new(paint, 0.0);
        stroke.effects = effects;
        stroke.visible = visible;
        let appearance = Appearance { items: vec![crate::AppearanceItem::Stroke(stroke)], ..Default::default() };
        let frame = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
        let area = |on_frame: bool| {
            let mut text = crate::TextObject::point(Point::ZERO, "H", crate::CharStyle::default());
            text.kind = crate::TextKind::Area { frame: frame.clone() };
            text.type_path_paint = on_frame.then(|| Box::new(appearance.clone()));
            let mut n = Node::new(NodeId(9), NodeKind::Text(Box::new(text)));
            if !on_frame {
                n.appearance = appearance.clone().into();
            }
            n.set_clipping_path(true);
            n
        };
        assert_eq!(area(true).clip_paint().background.is_some(), kept, "{what} on the frame");
        let own = area(false).clip_paint();
        assert_eq!(own.stroke.is_some(), kept, "{what} on the type");
        assert!(own.background.is_none(), "{what}: the frame has no paint");
        let mut path = Node::path(NodeId(9), frame.clone(), appearance.clone());
        path.set_clipping_path(true);
        assert_eq!(path.clip_paint().stroke.is_some(), kept, "{what} on a path");
    }
}

/// Groups that clip to where their two squares overlap, beside a path with many points: the area holds
/// each shape once, and it ends at the overlap of the squares and at the path.
#[test]
fn the_area_of_a_clipping_path_holds_each_shape_once() {
    let square = |id, x: f64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 20.0)), Appearance::default()));
    let overlap = |id| {
        let mut group = Node::group(NodeId(id), vec![square(1, 0.0), square(2, 10.0)]);
        group.extras_mut().clip_intersect = true;
        Arc::new(group)
    };
    let mut outline: Vec<Point> = (0..100_000).map(|i| Point::new(200.0 + f64::from(i) / 1000.0, 0.0)).collect();
    outline.extend([Point::new(300.0, 0.0), Point::new(300.0, 20.0), Point::new(200.0, 20.0)]);
    let path = Node::path(NodeId(3), PathData::single(craft_geom::SubPath::polyline(&outline, true)), Appearance::default());
    let members = std::iter::once(Arc::new(path)).chain((10..30).map(overlap)).collect();
    let area = Node::group(NodeId(4), members).clip_area(None);
    let (mut shapes, mut elements) = (0, 0);
    area.each_shapes(&mut |part| {
        shapes += part.len();
        elements += part.iter().map(|(path, _)| path.elements().len()).sum::<usize>();
    });
    assert_eq!(shapes, 41);
    assert!((100_000..101_000).contains(&elements), "{elements} elements");
    let shown = |x: f64| area.holds(&|part| part.iter().any(|(shape, _)| shape.contains(Point::new(x, 10.0))));
    assert_eq!([5.0, 15.0, 25.0, 100.0, 250.0].map(shown), [false, true, false, false, true]);
}
