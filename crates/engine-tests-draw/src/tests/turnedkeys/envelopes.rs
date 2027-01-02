//! Top object envelopes saved without corner axes, as keys that a blend draws turned: the blend draws
//! their contents along the page, and an edit takes the contents along from there.

use std::sync::Arc;

use craft_geom::{Affine, Vec2};
use vectorcraft_doc::live::EnvelopeMap;
use vectorcraft_doc::{EnvelopeKind, NodeKind, OpacityMask, RepeatSpec, RepeaterExtent};
use vectorcraft_tools::distort::perspective::{Plane, set_attachment};

use super::*;

/// Sets top object envelope `id` to how files from before the corner axes hold it.
fn make_older(s: &mut Session, id: NodeId) {
    let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
    let NodeKind::Envelope { kind, .. } = &mut n.kind else { panic!("expected an envelope") };
    let EnvelopeKind::TopObject { corners, axes, .. } = &mut **kind else { panic!("expected a top object envelope") };
    (*corners, *axes) = (None, None);
}

/// An older envelope drawn a quarter turn round by its blend, and that blend.
fn older_key(s: &mut Session) -> (NodeId, NodeId) {
    let e = quarter_turned_top_object(s);
    make_older(s, e);
    (e, s.doc().unwrap().doc.parent_of(e).unwrap())
}

/// An older envelope that a blend inside a turned key draws a quarter turn round, half a turn in all,
/// and the outer blend.
fn older_key_in_a_nested_blend(s: &mut Session) -> (NodeId, NodeId) {
    let start = rect(s, (-300.0, -300.0), (20.0, 20.0));
    let large = rect(s, (0.0, 0.0), (1000.0, 1000.0));
    let art = rect(s, (250.0, 250.0), (60.0, 20.0));
    let top = rect(s, (250.0, 250.0), (60.0, 20.0));
    s.execute("select.set", &json!({"ids": [art.0, top.0]})).unwrap();
    let e = id_of(&s.execute("object.envelope.makeWithTopObject", &json!({})).unwrap());
    make_older(s, e);
    let inner = blend_round(s, (large, Point::ZERO), (e, Point::new(250.0, 250.0)), &[Point::new(250.0, 0.0)]);
    let key = id_of(&s.execute("object.group", &json!({"ids": [inner.0]})).unwrap());
    let outer = blend_round(s, (start, Point::new(-300.0, -300.0)), (key, Point::ZERO), &[Point::new(0.0, -300.0)]);
    (e, outer)
}

/// Where the canvas draws the points `(u, v)` of envelope `id`'s contents.
fn contents(s: &Session, id: NodeId, uv: &[(f64, f64)]) -> Vec<Point> {
    let shown = drawn_object(&s.doc().unwrap().doc, id).unwrap();
    let map = EnvelopeMap::of(&shown).unwrap();
    uv.iter().map(|(u, v)| map.at(*u, *v)).collect()
}

/// The first, second to last and last anchors of envelope `id`'s outline as drawn, three corners of its
/// box, as a frame.
fn outline_frame(s: &Session, id: NodeId) -> Affine {
    let at = outline_points(s, id);
    let [.., c, d] = at[..] else { panic!("expected an outline of a box") };
    let (x, y) = (c - d, at[0] - d);
    Affine::new([x.x, x.y, y.x, y.y, d.x, d.y])
}

const CONTENTS: [(f64, f64); 4] = [(0.0, 0.0), (1.0, 0.0), (0.3, 0.6), (1.0, 1.0)];

/// The contents of an older envelope in a turned key are drawn along the page, and go with the outline as
/// it is drawn under each edit that turns the key, the blend that holds it or the blend around that one.
#[test]
fn an_older_envelopes_contents_go_with_a_turned_key_from_where_they_are_drawn() {
    let slant = json!([1.0, 0.0, 0.5, 1.0, -125.0, 0.0]);
    let edits = [
        ("object.rotate", json!({"angle": 30})),
        // Each corner of the stored box goes to the opposite one: half a turn.
        ("object.distort", json!({"from": [220, 240, 280, 260], "corners": [[280, 260], [220, 260], [220, 240], [280, 240]]})),
        ("object.rotate", json!({"angle": 30, "drawn": true})),
        ("object.reflect", json!({"axis": "vertical"})),
        ("object.transform", json!({"matrix": slant})),
        ("object.transform", json!({"matrix": slant, "drawn": true})),
        ("object.transformEach", json!({"rotate": 30})),
        ("art.replace", json!({"objectType": "envelope", "rotateDeg": 30})),
    ];
    for (nested, whole) in [(false, false), (false, true), (true, false), (true, true)] {
        // The others act on the key's own place.
        for (cmd, params) in edits.iter().take(if whole { 2 } else { edits.len() }) {
            let mut s = session();
            let (e, blend) = if nested { older_key_in_a_nested_blend(&mut s) } else { older_key(&mut s) };
            let (was, before) = (outline_frame(&s, e), contents(&s, e, &CONTENTS));
            assert!(before[0].x < before[3].x && before[0].y < before[3].y, "along the page: {before:?}");
            s.execute("select.set", &json!({"ids": [if whole { blend.0 } else { e.0 }]})).unwrap();
            s.execute(cmd, params).unwrap();
            let turn = outline_frame(&s, e) * was.inverse();
            let changed: f64 = turn.as_coeffs()[..4].iter().zip([1.0, 0.0, 0.0, 1.0]).map(|(is, was)| (is - was).abs()).sum();
            assert!(changed > 0.1, "{cmd} {params}: the outline turns");
            let want: Vec<Point> = before.iter().map(|p| turn * *p).collect();
            assert_at(&contents(&s, e, &CONTENTS), &want, &format!("{cmd} {params}, nested: {nested}, whole: {whole}"));
        }
    }
}

/// A stretch along the page of a key drawn at another angle than a quarter turn slants what is drawn,
/// and the contents go with it.
#[test]
fn a_stretch_that_slants_the_drawn_key_takes_an_older_envelopes_contents_along() {
    let mut s = session();
    let start = rect(&mut s, (50.0, 50.0), (20.0, 20.0));
    let art = rect(&mut s, (250.0, 250.0), (60.0, 20.0));
    let top = rect(&mut s, (250.0, 250.0), (60.0, 20.0));
    s.execute("select.set", &json!({"ids": [art.0, top.0]})).unwrap();
    let e = id_of(&s.execute("object.envelope.makeWithTopObject", &json!({})).unwrap());
    make_older(&mut s, e);
    blend_round(&mut s, (start, Point::new(50.0, 50.0)), (e, Point::new(250.0, 250.0)), &[Point::new(200.0, 50.0)]);
    let (was, before) = (outline_frame(&s, e), contents(&s, e, &CONTENTS));
    s.execute("select.set", &json!({"ids": [e.0]})).unwrap();
    s.execute("object.scale", &json!({"sx": 200, "sy": 100, "origin": [250, 250], "basis": "page"})).unwrap();
    let change = outline_frame(&s, e) * was.inverse();
    let want: Vec<Point> = before.iter().map(|p| change * *p).collect();
    assert_at(&contents(&s, e, &CONTENTS), &want, "the contents");
    assert!(has_corner_axes(&stored(&s, e)));
}

/// A move, and a stretch along the page, leave an older envelope in a key drawn a quarter turn round
/// without axes, its contents along the page. The stretch changes how the curved side shares the contents
/// out, as it does for the same envelope with no blend around it.
#[test]
fn an_older_envelope_in_a_turned_key_gets_no_axes_from_a_move_or_a_stretch() {
    let mut s = session();
    let (e, _) = older_key(&mut s);
    let before = contents(&s, e, &CONTENTS);
    s.execute("select.set", &json!({"ids": [e.0]})).unwrap();
    // Along the spine, which keeps its direction at the key.
    s.execute("object.move", &json!({"dx": 0, "dy": 30, "drawn": true})).unwrap();
    let want: Vec<Point> = before.iter().map(|p| *p + Vec2::new(0.0, 30.0)).collect();
    assert_at(&contents(&s, e, &CONTENTS), &want, "moved");
    // The envelope as drawn, on its own, takes the same stretch.
    let mut alone = Node::clone(&drawn_object(&s.doc().unwrap().doc, e).unwrap());
    alone.transform(Affine::new([1.5, 0.0, 0.0, 1.0, -125.0, 0.0]), false);
    let alone = EnvelopeMap::of(&alone).unwrap();
    s.execute("object.scale", &json!({"sx": 150, "sy": 100, "origin": [250, 280], "basis": "page", "drawn": true})).unwrap();
    let stretched = contents(&s, e, &CONTENTS);
    let corners = |at: &[Point]| [at[0], at[1], at[3]];
    let want: Vec<Point> = want.iter().map(|p| Point::new(250.0 + 1.5 * (p.x - 250.0), p.y)).collect();
    assert_at(&corners(&stretched), &corners(&want), "stretched corners");
    assert_at(&stretched, &CONTENTS.map(|(u, v)| alone.at(u, v)), "stretched");
    let NodeKind::Envelope { kind, .. } = stored(&s, e).kind else { panic!("expected an envelope") };
    let EnvelopeKind::TopObject { corners, axes, .. } = *kind else { panic!("expected a top object envelope") };
    assert_eq!((corners, axes), (None, None));
}

/// Set Bounds with Use Preview Bounds gives an older envelope in a slanted key the drawn width it asks for. The
/// stretch brings the sides of the box so near the page's axes that corners found along the page would change places.
#[test]
fn set_bounds_measures_an_older_envelope_with_the_corners_that_the_edit_keeps() {
    let mut s = session();
    let start = rect(&mut s, (50.0, 50.0), (20.0, 20.0));
    // Three corners of its box, so the drawn width depends on which corners the contents go to.
    let art = id_of(&s.execute("path.create", &json!({"d": "M220 240 L280 240 C260 245 240 255 220 260 Z"})).unwrap());
    let top = rect(&mut s, (250.0, 250.0), (60.0, 20.0));
    s.execute("select.set", &json!({"ids": [art.0, top.0]})).unwrap();
    let e = id_of(&s.execute("object.envelope.makeWithTopObject", &json!({})).unwrap());
    make_older(&mut s, e);
    blend_round(&mut s, (start, Point::new(50.0, 50.0)), (e, Point::new(250.0, 250.0)), &[Point::new(200.0, 50.0)]);
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    s.execute("select.set", &json!({"ids": [e.0]})).unwrap();
    let width = 6.0 * s.selection_page_bounds().unwrap().width();
    let p = json!({"width": width, "reference": 4, "basis": "page", "drawn": true});
    s.execute("object.setBounds", &p).unwrap();
    assert!(has_corner_axes(&stored(&s, e)));
    let got = s.selection_page_bounds().unwrap().width();
    assert!((got - width).abs() < 0.01, "{got}, not {width}");
}

/// Whether the top object envelope has corner axes.
fn has_corner_axes(n: &Node) -> bool {
    let NodeKind::Envelope { kind, .. } = &n.kind else { panic!("expected an envelope") };
    matches!(**kind, EnvelopeKind::TopObject { axes: Some(_), .. })
}

/// Rotating a copy starts its axes from the drawn corners and leaves the original envelope alone.
#[test]
fn rotating_a_copy_of_an_older_envelope_in_a_turned_key_keeps_the_drawn_corners() {
    let kinds = [true, false].map(|copy| {
        let mut s = session();
        let (e, _) = older_key(&mut s);
        let before = stored(&s, e);
        s.execute("select.set", &json!({"ids": [e.0]})).unwrap();
        let reply = s.execute("object.rotate", &json!({"angle": 30, "copy": copy})).unwrap();
        let id = NodeId(reply["ids"][0].as_u64().unwrap());
        if copy {
            assert_ne!(id, e);
            assert_eq!(stored(&s, e), before);
        }
        let rotated = stored(&s, id);
        assert!(has_corner_axes(&rotated));
        let NodeKind::Envelope { kind, .. } = rotated.kind else { panic!("expected an envelope") };
        kind
    });
    assert_eq!(kinds[0], kinds[1]);
}

/// Corners that an older envelope has saved stay on their anchors when its turned key is rotated.
#[test]
fn an_older_envelope_in_a_turned_key_keeps_its_saved_corners() {
    let mut s = session();
    let (e, _) = older_key(&mut s);
    // The corners of the stored box from the opposite one on, which no turn of the key gives.
    let saved = [3, 4, 0, 2];
    let n = Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(e).unwrap();
    let NodeKind::Envelope { kind, .. } = &mut n.kind else { panic!("expected an envelope") };
    let EnvelopeKind::TopObject { corners, .. } = &mut **kind else { panic!("expected a top object envelope") };
    *corners = Some(saved);
    let (was, before) = (outline_frame(&s, e), contents(&s, e, &CONTENTS));
    s.execute("select.set", &json!({"ids": [e.0]})).unwrap();
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    let turn = outline_frame(&s, e) * was.inverse();
    let want: Vec<Point> = before.iter().map(|p| turn * *p).collect();
    assert_at(&contents(&s, e, &CONTENTS), &want, "the contents");
    let NodeKind::Envelope { kind, .. } = stored(&s, e).kind else { panic!("expected an envelope") };
    let EnvelopeKind::TopObject { corners, .. } = *kind else { panic!("expected a top object envelope") };
    assert_eq!(corners, Some(saved));
}

/// Puppet Warp starts the axes of an older envelope where its turned key is drawn, from the rest shape
/// or not. The rest shape keeps none, and neither does the envelope with its pins put back.
#[test]
fn a_puppet_warp_starts_an_older_envelopes_axes_and_keeps_its_rest_shape() {
    let warp = |rest: bool, to: [f64; 2]| json!({"pins": [[225, 250], [275, 250]], "moved": [[225, 250], to], "rest": rest});
    for rest in [true, false] {
        let mut s = session();
        let (e, _) = older_key(&mut s);
        let before = stored(&s, e);
        let run = |s: &mut Session, mut params: Value| {
            params["id"] = json!(e.0);
            s.execute("object.puppetWarp", &params).unwrap();
        };
        run(&mut s, warp(rest, [275.0, 250.0]));
        assert!(!has_corner_axes(&stored(&s, e)), "pins at rest");
        let (was, drawn) = (outline_frame(&s, e), contents(&s, e, &CONTENTS));
        run(&mut s, warp(rest, [265.0, 275.0]));
        let turn = outline_frame(&s, e) * was.inverse();
        let want: Vec<Point> = drawn.iter().map(|p| turn * *p).collect();
        assert_at(&contents(&s, e, &CONTENTS), &want, &format!("from rest: {rest}"));
        if rest {
            assert_eq!(*s.doc().unwrap().doc.puppet.as_ref().unwrap().rest[0], before);
            run(&mut s, warp(rest, [275.0, 250.0]));
            assert!(!has_corner_axes(&stored(&s, e)), "the pins are back");
        }
    }
}

/// A warp by points leaves the mask of a group alone, and an edit of the whole group takes it along.
#[test]
fn only_an_edit_that_moves_a_mask_starts_the_axes_in_it() {
    let mut s = session();
    let (e, blend) = older_key(&mut s);
    let art = rect(&mut s, (250.0, 250.0), (20.0, 20.0));
    let mut group = Node::new(NodeId(100), NodeKind::Group { children: vec![Arc::new(stored(&s, art))], clip: false });
    group.extras_mut().mask = Some(Box::new(OpacityMask::new(stored(&s, blend), true)));
    let masked = |n: &Node| {
        let mask = n.extras().mask.clone().unwrap();
        has_corner_axes(mask.art.children().unwrap().iter().find(|n| n.id == e).unwrap())
    };
    vectorcraft_tools::distort::start_warp_corner_axes(&mut group, Affine::IDENTITY, None);
    assert!(!masked(&group));
    group.start_corner_axes(Affine::IDENTITY, None);
    assert!(masked(&group));
}

/// Attaching an older envelope in a turned key to a perspective plane starts its axes.
#[test]
fn attaching_an_older_envelope_in_a_turned_key_starts_its_axes() {
    let (mut s, _) = crate::tests_persp_select::persp_session();
    let (e, _) = older_key(&mut s);
    s.execute("perspective.attach", &json!({"ids": [e.0], "plane": "right"})).unwrap();
    assert!(has_corner_axes(&stored(&s, e)));
}

/// A perspective move that would take an older envelope past the horizon leaves it and Undo alone.
#[test]
fn refusing_a_perspective_move_keeps_an_older_envelope_in_a_turned_key_unchanged() {
    let (mut s, _) = crate::tests_persp_select::persp_session();
    let (e, _) = older_key(&mut s);
    let n = Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(e).unwrap();
    // Put the stored box 10 points from the right plane's vanishing point, at (104, 360) to (774, 400).
    n.transform(Affine::translate((104.0, 360.0)) * Affine::scale_non_uniform(670.0 / 60.0, 2.0) * Affine::translate((-220.0, -240.0)), false);
    set_attachment(n, Plane::Right, 0.0);
    let (before, steps) = (s.doc().unwrap().doc.clone(), undo_steps(&s));
    assert_ne!(before.corner_placement(e), Affine::IDENTITY);
    let p = json!({"ids": [e.0], "from": [584, 380], "to": [551, 380], "snap": false});
    let error = s.execute("perspective.move", &p).unwrap_err();
    assert!(error.to_string().contains("would cross the horizon"), "{error}");
    assert_eq!((s.doc().unwrap().doc.clone(), undo_steps(&s)), (before, steps));
}

/// Resizing only a Repeater's boundary leaves its source envelope without axes, and starts axes in the
/// linked mask of the boundary.
#[test]
fn resizing_a_repeaters_boundary_keeps_its_source_envelope_without_axes() {
    let mut s = session();
    let (e, _) = older_key(&mut s);
    let boundary = rect(&mut s, (250.0, 250.0), (200.0, 200.0));
    let mut boundary = stored(&s, boundary);
    boundary.extras_mut().mask = Some(Box::new(OpacityMask::new(stored(&s, e), true)));
    let spec = RepeatSpec::repeater(vec![Arc::new(stored(&s, e))], Arc::new(boundary));
    let mut repeat = Node::new(NodeId(100), NodeKind::Repeat(spec));
    let placement = Affine::rotate(std::f64::consts::FRAC_PI_2);
    let stretch = Affine::new([2.0, 0.5, 0.5, 1.0, 0.0, 0.0]);
    repeat.start_corner_axes(placement, Some((stretch, RepeaterExtent::All)));
    let [source, boundary] = repeat.children().unwrap().as_slice() else { panic!("a source and a boundary") };
    assert!(!has_corner_axes(source));
    assert!(has_corner_axes(&boundary.extras().mask.as_ref().unwrap().art));
}

/// An unturned Repeat starts axes in the turned keys of its linked mask.
#[test]
fn an_unturned_repeat_starts_axes_in_its_linked_mask() {
    let mut s = session();
    let (e, blend) = older_key(&mut s);
    let source = rect(&mut s, (250.0, 250.0), (20.0, 20.0));
    let spec = RepeatSpec::grid(vec![Arc::new(stored(&s, source))], 30.0, 30.0);
    let mut repeat = Node::new(NodeId(100), NodeKind::Repeat(spec));
    repeat.extras_mut().mask = Some(Box::new(OpacityMask::new(stored(&s, blend), true)));
    repeat.start_corner_axes(Affine::IDENTITY, Some((Affine::rotate(0.5), RepeaterExtent::Whole)));
    let mask = repeat.extras().mask.as_ref().unwrap();
    let key = mask.art.children().unwrap().iter().find(|n| n.id == e).unwrap();
    assert!(has_corner_axes(key));
}

/// Moving or removing an anchor in the middle of a side of an older envelope's outline leaves its contents'
/// corners on the anchors where the turned key is drawn.
#[test]
fn an_outline_edit_of_an_older_envelope_in_a_turned_key_keeps_the_drawn_corners() {
    let corners = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];
    for (cmd, params) in [
        ("object.mesh.movePoint", json!({"index": 1, "x": 258, "y": 252, "drawn": true})),
        ("object.mesh.movePoints", json!({"points": [1], "dx": 0, "dy": 3, "drawn": true})),
        ("object.mesh.deletePoint", json!({"index": 1})),
    ] {
        let mut s = session();
        let (e, _) = older_key(&mut s);
        let (before, outline) = (contents(&s, e, &corners), outline_points(&s, e));
        let mut params = params;
        params["id"] = json!(e.0);
        s.execute(cmd, &params).unwrap();
        assert_ne!(outline_points(&s, e), outline, "{cmd}");
        assert_at(&contents(&s, e, &corners), &before, cmd);
    }
}
