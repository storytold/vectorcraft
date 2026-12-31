use craft_geom::kurbo::{Circle, Shape};
use craft_geom::{BezPath, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::color::{Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Node, NodeId};

use super::*;
use crate::solids::members;

fn square(x: f64, y: f64, size: f64) -> PathData {
    let mut b = BezPath::new();
    b.move_to((x, y));
    b.line_to((x + size, y));
    b.line_to((x + size, y + size));
    b.line_to((x, y + size));
    b.close_path();
    PathData::from_bezpath(&b)
}

/// A filled 100 pt square without a stroke, with effect `id` and `params`.
fn solid_square(id: &str, params: Value) -> Node {
    let mut n = Node::path(NodeId(1), square(100.0, 100.0, 100.0), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    n.appearance.effects.push(crate::new_effect(id, &params).unwrap());
    n
}

/// Every segment of `wire`, each as its two ends on the grid.
fn segments(wire: &[PathData]) -> Vec<(Snap, Snap)> {
    wire.iter()
        .flat_map(|p| &p.subpaths)
        .flat_map(|sp| (0..sp.segment_count()).map(move |i| sp.segment(i)))
        .map(|c| (snap(c.p0), snap(c.p3)))
        .collect()
}

fn bounds(paths: &[PathData]) -> Rect {
    paths.iter().filter_map(PathData::bounds).reduce(|a, b| a.union(b)).unwrap()
}

/// The paths of the faces `art` draws (every leaf of the art).
fn face_paths(art: &Node) -> Vec<PathData> {
    let mut out = vec![];
    art.walk(&mut |c| out.extend(c.path_data().cloned()));
    out
}

#[test]
fn two_faces_that_share_an_edge_give_it_once() {
    let wire = edges(&[square(0.0, 0.0, 10.0), square(10.0, 0.0, 10.0)]).unwrap();
    let segs = segments(&wire);
    assert_eq!(segs.len(), 7, "{segs:?}");
    for (i, a) in segs.iter().enumerate() {
        for b in segs.iter().skip(i + 1) {
            assert!(a != b && (a.1, a.0) != *b, "{a:?} twice");
        }
    }
}

#[test]
fn a_loop_of_edges_is_one_closed_path_and_a_curve_stays_a_curve() {
    let wire = edges(&[square(0.0, 0.0, 10.0)]).unwrap();
    assert_eq!(wire.len(), 1);
    assert!(wire[0].subpaths[0].closed);
    assert_eq!(wire[0].subpaths[0].anchors.len(), 4);

    let mut b = BezPath::new();
    b.move_to((0.0, 0.0));
    b.curve_to((0.0, 10.0), (10.0, 10.0), (10.0, 0.0));
    b.close_path();
    let wire = edges(&[PathData::from_bezpath(&b)]).unwrap();
    let curved = wire.iter().flat_map(|p| &p.subpaths).any(|sp| (0..sp.segment_count()).any(|i| !sp.segment_is_line(i)));
    assert!(curved, "{wire:?}");
}

/// A single curve that comes back to its start keeps its segment: it stays open, with two anchors on
/// one point, since a path of one anchor has no segment.
#[test]
fn a_single_curve_that_comes_back_to_its_start_keeps_its_segment() {
    let p = Point::new(0.0, 0.0);
    let anchors = vec![Anchor::with_handles(p, p, Point::new(0.0, 10.0)), Anchor::with_handles(p, Point::new(10.0, 10.0), p)];
    let face = PathData::single(SubPath::new(anchors, false));
    assert_eq!(face.subpaths[0].segment_count(), 1);
    let wire = edges(&[face]).unwrap();
    assert_eq!(wire.len(), 1);
    let sp = &wire[0].subpaths[0];
    assert_eq!(sp.segment_count(), 1, "{sp:?}");
    assert!(!sp.segment_is_line(0));
}

#[test]
fn edges_without_length_or_with_non_finite_points_are_left_out() {
    let point = PathData::single(SubPath::polyline(&[Point::new(5.0, 5.0), Point::new(5.0, 5.0)], false));
    let bad = PathData::single(SubPath::polyline(&[Point::new(f64::NAN, 0.0), Point::new(1.0, 1.0)], false));
    assert!(edges(&[point, bad]).unwrap().is_empty());
    assert!(edges(&[]).unwrap().is_empty());
}

#[test]
fn a_box_turned_off_axis_shows_the_nine_edges_of_its_three_faces() {
    let n = solid_square(super::super::EXTRUDE, json!({}));
    let wire = three_d_wireframe_in(None, &n).unwrap();
    assert_eq!(segments(&wire).len(), 9, "{wire:?}");
    // The wireframe covers what the effect draws, in the same place.
    let art = super::super::solid_art(&n).unwrap();
    let (w, a) = (bounds(&wire), bounds(&face_paths(&art)));
    for (x, y) in [(w.x0, a.x0), (w.y0, a.y0), (w.x1, a.x1), (w.y1, a.y1)] {
        assert!((x - y).abs() < 1e-6, "{w:?} {a:?}");
    }
}

#[test]
fn the_classic_wireframe_surface_expands_to_all_twelve_edges() {
    let n = solid_square(super::super::CLASSIC_EXTRUDE, json!({"surface": "wireframe"}));
    assert_eq!(segments(&three_d_wireframe_in(None, &n).unwrap()).len(), 12);
}

#[test]
fn revolve_inflate_and_rotate_expand_too() {
    for id in [crate::REVOLVE, super::super::INFLATE, ROTATE] {
        let wire = three_d_wireframe_in(None, &solid_square(id, json!({}))).unwrap_or_else(|e| panic!("{id}: {e}"));
        assert!(!wire.is_empty(), "{id}");
        assert!(wire.iter().flat_map(|p| &p.subpaths).flat_map(|sp| &sp.anchors).all(|a| a.p.x.is_finite() && a.p.y.is_finite()), "{id}");
    }
    // Rotate is one flat face: its outline.
    let plane = three_d_wireframe_in(None, &solid_square(ROTATE, json!({}))).unwrap();
    assert_eq!(segments(&plane).len(), 4);
}

/// Revolve (Classic) and Rotate (Classic) expand to the edges of the faces they draw, in the same
/// place.
#[test]
fn revolve_classic_and_rotate_classic_expand_too() {
    let n = solid_square(crate::CLASSIC_REVOLVE, json!({}));
    let wire = three_d_wireframe_in(None, &n).unwrap();
    assert!(!wire.is_empty());
    let art = crate::revolve_art(&n).unwrap();
    let (w, a) = (bounds(&wire), bounds(&face_paths(&art)));
    for (x, y) in [(w.x0, a.x0), (w.y0, a.y0), (w.x1, a.x1), (w.y1, a.y1)] {
        assert!((x - y).abs() < 1e-6, "{w:?} {a:?}");
    }
    // On a fill, with a geometry effect after it.
    let mut n = solid_square(crate::CLASSIC_REVOLVE, json!({}));
    let fx = n.appearance.effects.remove(0);
    for item in &mut n.appearance.items {
        if matches!(item, AppearanceItem::Fill(_)) {
            item.effects_mut().push(fx.clone());
        }
    }
    let plain = bounds(&three_d_wireframe_in(None, &n).unwrap());
    for item in &mut n.appearance.items {
        if matches!(item, AppearanceItem::Fill(_)) {
            item.effects_mut().push(crate::new_effect("distort.transform", &json!({"moveH": 50.0})).unwrap());
        }
    }
    let moved = bounds(&three_d_wireframe_in(None, &n).unwrap());
    assert!((moved.x0 - plain.x0 - 50.0).abs() < 1e-6 && (moved.y0 - plain.y0).abs() < 1e-6, "{plain:?} {moved:?}");
    // Rotate (Classic) is one flat face: its outline.
    let plane = three_d_wireframe_in(None, &solid_square(super::super::CLASSIC_ROTATE, json!({}))).unwrap();
    assert_eq!(segments(&plane).len(), 4);
}

/// The geometry effects after a 3D effect reshape each face on its own, as they reshape each face
/// of the drawn surface: two faces that touch stay two outlines.
#[test]
fn later_geometry_effects_reshape_each_face_on_its_own() {
    let n = solid_square(super::super::EXTRUDE, json!({}));
    let fx = [crate::new_effect("path.offsetPath", &json!({"offset": 1.0})).unwrap()];
    let faces = [square(0.0, 0.0, 10.0), square(10.0, 0.0, 10.0)].map(|path| WireFace { path, stroke: 0.75 });
    let out = reshaped(faces.into(), &fx, &GeomContext::of(&n));
    assert_eq!(out.len(), 2);
    let (a, b) = (out[0].path.bounds().unwrap(), out[1].path.bounds().unwrap());
    assert!((a.x0 + 1.0).abs() < 1e-3 && (a.x1 - 11.0).abs() < 1e-3, "{a:?}");
    assert!((b.x0 - 9.0).abs() < 1e-3 && (b.x1 - 21.0).abs() < 1e-3, "{b:?}");
}

/// An Outline Stroke after a 3D effect outlines the stroke each face is drawn with (the seam between
/// faces, or a Classic wire edge), not a plain 1 pt stroke: the wireframe covers the outlined faces
/// the canvas draws, in the same place.
#[test]
fn a_later_outline_stroke_outlines_the_stroke_each_face_is_drawn_with() {
    let outline = || crate::new_effect("path.outlineStroke", &json!({})).unwrap();
    let cases = [
        (super::super::EXTRUDE, json!({})),
        (super::super::CLASSIC_EXTRUDE, json!({})),
        (super::super::CLASSIC_EXTRUDE, json!({"surface": "wireframe"})),
        (super::super::INFLATE, json!({})),
        (ROTATE, json!({})),
        (crate::REVOLVE, json!({})),
        (crate::CLASSIC_REVOLVE, json!({})),
        (crate::CLASSIC_REVOLVE, json!({"surface": "wireframe"})),
    ];
    for (id, params) in cases {
        let mut n = solid_square(id, params.clone());
        n.appearance.effects.push(outline());
        let wire = three_d_wireframe_in(None, &n).unwrap_or_else(|e| panic!("{id} {params}: {e}"));
        let art = if crate::revolve::is_revolve(id) { crate::revolve_art(&n) } else { super::super::solid_art(&n) }.unwrap();
        let drawn = crate::group::shape_art(None, &art, None).unwrap();
        let (w, a) = (bounds(&wire), bounds(&face_paths(&drawn)));
        for (x, y) in [(w.x0, a.x0), (w.y0, a.y0), (w.x1, a.x1), (w.y1, a.y1)] {
            assert!((x - y).abs() < 1e-6, "{id} {params}: {w:?} {a:?}");
        }
    }
}

/// A geometry effect after a fill's 3D effect moves that fill's edges, as it moves its drawn surface.
#[test]
fn a_geometry_effect_after_a_fill_s_3d_effect_reshapes_its_edges() {
    for id in [super::super::EXTRUDE, crate::REVOLVE] {
        let mut n = solid_square(id, json!({}));
        let fx = n.appearance.effects.remove(0);
        for item in &mut n.appearance.items {
            if matches!(item, AppearanceItem::Fill(_)) {
                item.effects_mut().push(fx.clone());
            }
        }
        let plain = bounds(&three_d_wireframe_in(None, &n).unwrap_or_else(|e| panic!("{id}: {e}")));
        for item in &mut n.appearance.items {
            if matches!(item, AppearanceItem::Fill(_)) {
                item.effects_mut().push(crate::new_effect("distort.transform", &json!({"moveH": 50.0})).unwrap());
            }
        }
        let moved = bounds(&three_d_wireframe_in(None, &n).unwrap());
        assert!((moved.x0 - plain.x0 - 50.0).abs() < 1e-6 && (moved.y0 - plain.y0).abs() < 1e-6, "{id}: {plain:?} {moved:?}");
    }
}

/// A Transform effect after the 3D effect scales the faces about the center of the drawn art with
/// its shadow, as it scales the surfaces on the canvas.
#[test]
fn a_later_transform_measures_the_faces_with_their_shadow() {
    for id in [super::super::EXTRUDE, crate::REVOLVE] {
        let scale = crate::new_effect("distort.transform", &json!({"scaleH": 50.0, "scaleV": 50.0})).unwrap();
        let mut n = solid_square(id, json!({"shadow": true, "shadowDistance": 100}));
        n.appearance.effects.push(scale.clone());
        let wire = bounds(&three_d_wireframe_in(None, &n).unwrap_or_else(|e| panic!("{id}: {e}")));
        let art = if id == crate::REVOLVE { crate::revolve_art(&n) } else { super::super::solid_art(&n) }.unwrap();
        let mut drawn = art.clone();
        let fx: Vec<&Effect> = art.appearance.effects.iter().collect();
        crate::reshape::reshape_leaves(&mut drawn, &fx, &art.appearance.effects, crate::reshape::ArtOf::Object, None);
        // The shadow is the art's first member; the surfaces follow it.
        let surfaces: Vec<PathData> = drawn.children().unwrap().iter().skip(1).flat_map(|c| face_paths(c)).collect();
        let a = bounds(&surfaces);
        for (x, y) in [(wire.x0, a.x0), (wire.y0, a.y0), (wire.x1, a.x1), (wire.y1, a.y1)] {
            assert!((x - y).abs() < 1e-6, "{id}: {wire:?} {a:?}");
        }
        // Without the shadow, the faces are scaled about their own center.
        let mut alone = solid_square(id, json!({}));
        alone.appearance.effects.push(scale);
        assert!((bounds(&three_d_wireframe_in(None, &alone).unwrap()).x0 - wire.x0).abs() > 1.0, "{id}");
    }
}

/// With two 3D effects, a geometry effect between them reshapes the faces of the one drawn only
/// once: Revolve is drawn, so a Transform before it moves its profile and not its faces again.
#[test]
fn a_geometry_effect_before_the_drawn_3d_effect_is_not_applied_again() {
    let mut n = solid_square(crate::REVOLVE, json!({}));
    n.appearance.effects.insert(0, crate::new_effect("distort.transform", &json!({"moveH": 50.0})).unwrap());
    let alone = bounds(&three_d_wireframe_in(None, &n).unwrap());
    n.appearance.effects.insert(0, crate::new_effect(super::super::EXTRUDE, &json!({})).unwrap());
    let both = bounds(&three_d_wireframe_in(None, &n).unwrap());
    assert!((both.x0 - alone.x0).abs() < 1e-6 && (both.x1 - alone.x1).abs() < 1e-6, "{alone:?} {both:?}");
}

/// A clipping group with Revolve and Rotate draws Revolve, which cuts the art's fills as one piece
/// in the top fill's place. Its wireframe is cut the same way, so art with more fills than a 3D
/// effect takes members still expands, to the edges of Revolve alone.
#[test]
fn a_clipping_group_with_revolve_and_rotate_expands_the_art_revolve_cuts() {
    let mut art = Node::path(NodeId(3), square(100.0, 100.0, 100.0), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let fill = art.appearance.items.iter().find(|i| matches!(i, AppearanceItem::Fill(_))).cloned().unwrap();
    art.appearance.items = vec![fill; super::super::MAX_MEMBERS + 4];
    let mut clip = Node::path(NodeId(2), square(100.0, 100.0, 50.0), Appearance::default());
    if let vectorcraft_doc::NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let mut n = Node::new(NodeId(1), vectorcraft_doc::NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
    n.appearance.effects.push(crate::new_effect(crate::REVOLVE, &json!({})).unwrap());
    let alone = segments(&three_d_wireframe_in(None, &n).unwrap());
    n.appearance.effects.push(crate::new_effect(ROTATE, &json!({})).unwrap());
    assert!(crate::revolve_art_in(None, &n).is_some(), "the canvas draws Revolve");
    let both = segments(&three_d_wireframe_in(None, &n).unwrap());
    assert_eq!(both, alone);
}

/// The leaves `art` draws: each path with its fill and stroke.
fn leaves(art: &Node) -> Vec<(PathData, bool, Option<StrokeLayer>)> {
    let mut out = vec![];
    art.walk(&mut |c| {
        if let Some(p) = c.path_data() {
            out.push((p.clone(), c.appearance.fill().is_some(), c.appearance.stroke().cloned()));
        }
    });
    out
}

/// The art the canvas draws for `n`: Revolve's, else the other 3D effects'.
fn drawn(n: &Node) -> Node {
    crate::revolve_art(n).or_else(|| super::super::solid_art(n)).unwrap_or_else(|| panic!("no art for {n:?}"))
}

/// The filled paths drawn for `n` are the faces of its 3D effect: they have the edges that Expand as
/// Wireframes gives, and no others.
fn fills_its_faces(n: &Node) {
    let id = &n.appearance.effects[0].id;
    // Each edge once, whichever way it runs.
    let ends = |wire: &[PathData]| segments(wire).into_iter().map(|(a, b)| (a.min(b), a.max(b))).collect::<HashSet<_>>();
    let filled: Vec<PathData> = leaves(&drawn(n)).into_iter().filter(|(_, filled, _)| *filled).map(|(path, ..)| path).collect();
    assert!(!filled.is_empty(), "{id}: shaded faces are filled");
    let wire = three_d_wireframe_in(None, n).unwrap_or_else(|e| panic!("{id}: {e}"));
    assert_eq!(ends(&edges(&filled).unwrap()), ends(&wire), "{id}: the filled paths are the faces");
}

const WIRE: [&str; 4] = [super::super::EXTRUDE, crate::REVOLVE, super::super::INFLATE, ROTATE];

/// Render Settings › Wireframe: each of the panel's four effects draws the edges Expand as
/// Wireframes gives, each a 0.5 pt black stroke with round joins and no fill, in place of its
/// shaded faces; shaded again, it draws filled faces.
#[test]
fn wireframe_mode_draws_the_expanded_edges_as_strokes() {
    for id in WIRE {
        let n = solid_square(id, json!({"render": {"mode": "wireframe"}}));
        let art = leaves(&drawn(&n));
        let wire = three_d_wireframe_in(None, &n).unwrap_or_else(|e| panic!("{id}: {e}"));
        assert_eq!(art.len(), wire.len(), "{id}");
        for ((path, filled, stroke), edge) in art.iter().zip(&wire) {
            assert!(!filled, "{id}: an edge has no fill");
            let stroke = stroke.as_ref().unwrap_or_else(|| panic!("{id}: an edge is stroked"));
            assert_eq!((stroke.width, stroke.join, &stroke.paint), (WIRE_WEIGHT, LineJoin::Round, &Paint::solid(Color::BLACK)), "{id}");
            assert_eq!(segments(std::slice::from_ref(path)), segments(std::slice::from_ref(edge)), "{id}");
        }
        fills_its_faces(&solid_square(id, json!({"render": {"mode": "shaded"}})));
    }
    // The box turned off axis shows the nine edges of its three faces.
    let n = solid_square(super::super::EXTRUDE, json!({"render": {"mode": "wireframe"}}));
    let paths: Vec<PathData> = leaves(&drawn(&n)).into_iter().map(|(p, ..)| p).collect();
    assert_eq!(segments(&paths).len(), 9);
}

/// The wireframe stays live: a deeper extrusion and a turned view redraw the edges.
#[test]
fn wireframe_mode_follows_the_effects_settings() {
    let paths = |p: Value| -> Vec<PathData> { leaves(&drawn(&solid_square(super::super::EXTRUDE, p))).into_iter().map(|(p, ..)| p).collect() };
    let flat = bounds(&paths(json!({"render": {"mode": "wireframe"}, "depth": 10.0})));
    let deep = bounds(&paths(json!({"render": {"mode": "wireframe"}, "depth": 200.0})));
    assert!(deep.width() > flat.width() + 1.0 || deep.height() > flat.height() + 1.0, "{flat:?} {deep:?}");
    let turned = paths(json!({"render": {"mode": "wireframe"}, "rotationY": 60.0}));
    assert_ne!(segments(&turned), segments(&paths(json!({"render": {"mode": "wireframe"}}))));
}

/// In wireframe mode no shadow and no graphic is drawn: only the edges.
#[test]
fn wireframe_mode_draws_no_shadow() {
    for id in WIRE {
        let n = solid_square(id, json!({"render": {"mode": "wireframe"}, "shadow": true}));
        let art = leaves(&drawn(&n));
        assert!(!art.is_empty() && art.iter().all(|(_, filled, stroke)| !filled && stroke.is_some()), "{id}");
    }
}

/// The mode works where the effect is on a fill and on a group: the fill's solid and every member's
/// solid draw as edges, and the geometry effects after a fill's effect still apply to them.
#[test]
fn wireframe_mode_on_a_fill_and_on_a_group() {
    for id in WIRE {
        let mut n = solid_square(id, json!({}));
        let mut fx = n.appearance.effects.remove(0);
        fx.params["render"] = json!({"mode": "wireframe"});
        let fill = n.appearance.items.iter_mut().find(|i| matches!(i, AppearanceItem::Fill(_))).unwrap();
        fill.effects_mut().push(fx.clone());
        fill.effects_mut().push(crate::new_effect("distort.transform", &json!({"moveH": 500.0})).unwrap());
        let art = leaves(&drawn(&n));
        assert!(!art.is_empty() && art.iter().all(|(_, filled, stroke)| !filled && stroke.is_some()), "{id} on a fill");

        let member = |x: f64, id: u64| {
            Arc::new(Node::path(NodeId(id), square(x, 100.0, 50.0), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
        };
        let mut g = Node::group(NodeId(1), vec![member(100.0, 2), member(200.0, 3)]);
        g.appearance.effects.push(fx);
        let art = leaves(&drawn(&g));
        assert!(!art.is_empty() && art.iter().all(|(_, filled, stroke)| !filled && stroke.is_some()), "{id} on a group");
        // Both members' edges are drawn.
        let paths: Vec<PathData> = art.into_iter().map(|(p, ..)| p).collect();
        assert!(bounds(&paths).width() > 100.0, "{id}");
    }
}

/// The mesh shows every edge, as Expand as Wireframes gives them, whatever the opacity of the fill
/// and the opacity masks of the group's members; the object's own opacity stays on the art. Two
/// members that touch, one at 50% and one masked, draw their shared edge once: seven edges.
#[test]
fn the_mesh_shows_every_edge_whatever_the_members_transparency() {
    let member = |x: f64, id: u64, opacity: f32| {
        let mut n = Node::path(NodeId(id), square(x, 100.0, 50.0), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        if let Some(AppearanceItem::Fill(f)) = n.appearance.items.iter_mut().find(|i| matches!(i, AppearanceItem::Fill(_))) {
            f.opacity = opacity;
        }
        n
    };
    let mut masked = member(150.0, 3, 1.0);
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(member(0.0, 900, 1.0), true)));
    let mut g = Node::group(NodeId(1), vec![Arc::new(member(100.0, 2, 0.5)), Arc::new(masked)]);
    g.opacity = 0.75;
    g.appearance.effects.push(crate::new_effect(ROTATE, &json!({"render": {"mode": "wireframe"}})).unwrap());
    let art = drawn(&g);
    assert_eq!(art.opacity, 0.75);
    let paths: Vec<PathData> = leaves(&art).into_iter().map(|(p, ..)| p).collect();
    assert_eq!(segments(&paths).len(), 7, "{paths:?}");
    assert_eq!(segments(&paths).len(), segments(&three_d_wireframe_in(None, &g).unwrap()).len());
    let mut scoped = 0;
    for c in art.children().into_iter().flatten() {
        c.walk(&mut |c| scoped += usize::from(c.extras().mask.is_some() || c.opacity < 1.0));
    }
    assert_eq!(scoped, 0, "no part of the mesh is masked or faded");
    // A fill at 0% still shows its mesh.
    for id in WIRE {
        let mut n = solid_square(id, json!({"render": {"mode": "wireframe"}}));
        if let Some(AppearanceItem::Fill(f)) = n.appearance.items.iter_mut().find(|i| matches!(i, AppearanceItem::Fill(_))) {
            f.opacity = 0.0;
        }
        assert!(!leaves(&drawn(&n)).is_empty(), "{id}");
    }
}

/// Expand Appearance of a Revolve in wireframe mode gives the stroked edges, not the shaded faces.
#[test]
fn expanding_a_revolve_in_wireframe_mode_gives_the_edges() {
    let n = solid_square(crate::REVOLVE, json!({"render": {"mode": "wireframe"}}));
    let art = leaves(&crate::revolve::expand_revolve_art(&n).unwrap());
    assert_eq!(art.len(), three_d_wireframe_in(None, &n).unwrap().len());
    assert!(art.iter().all(|(_, filled, stroke)| !filled && stroke.as_ref().is_some_and(|s| s.width == WIRE_WEIGHT)));
}

/// `render` is checked before an edit: an object holding only `mode` (shaded, wireframe or
/// rendered), `quality` (low, medium or high), `resolution` (null or 1 to 2400), `background`
/// (transparent or white) and `colorModel` (document, grayscale or bitmap), and only on the panel's
/// four effects.
#[test]
fn render_settings_are_validated() {
    for id in WIRE {
        for good in [
            json!({}),
            json!({"render": {}}),
            json!({"render": {"mode": "shaded"}}),
            json!({"render": {"mode": "wireframe"}}),
            json!({"render": {"mode": "rendered"}}),
            json!({"render": {"mode": "rendered", "quality": "high", "resolution": 300, "background": "white"}}),
            json!({"render": {"mode": "rendered", "quality": "low", "resolution": null, "background": "transparent"}}),
            json!({"render": {"resolution": 1}}),
            json!({"render": {"resolution": 2400}}),
            json!({"render": {"mode": "rendered", "colorModel": "document"}}),
            json!({"render": {"mode": "rendered", "colorModel": "grayscale"}}),
            json!({"render": {"colorModel": "bitmap"}}),
        ] {
            assert_eq!(crate::validate_three_d_params(id, &good), Ok(()), "{id} {good}");
        }
        for bad in [
            json!({"render": "wireframe"}),
            json!({"render": null}),
            json!({"render": {"mode": "raytrace"}}),
            json!({"render": {"mode": true}}),
            json!({"render": {"mode": "rendered", "quality": "ultra"}}),
            json!({"render": {"mode": "rendered", "resolution": 0.5}}),
            json!({"render": {"mode": "rendered", "resolution": 2401}}),
            json!({"render": {"mode": "rendered", "resolution": "300"}}),
            json!({"render": {"mode": "rendered", "background": "black"}}),
            json!({"render": {"mode": "rendered", "samples": 4}}),
            json!({"render": {"mode": "rendered", "colorModel": "rgb"}}),
            json!({"render": {"mode": "rendered", "colorModel": "Grayscale"}}),
            json!({"render": {"mode": "rendered", "colorModel": null}}),
            json!({"render": {"mode": "rendered", "colorModel": 1}}),
        ] {
            let e = crate::validate_three_d_params(id, &bad).unwrap_err();
            assert_eq!(
                e,
                "`render` must be an object holding only mode (shaded, wireframe or rendered), quality (low, medium or high), resolution (null \
                 or a number from 1 to 2400), background (transparent or white) and colorModel (document, grayscale or bitmap)",
                "{id} {bad}"
            );
        }
        // The command check on the object refuses it too.
        let n = solid_square(id, json!({}));
        assert!(crate::validate_three_d(&n, id, &json!({"render": {"mode": "x"}})).is_err(), "{id}");
    }
    for id in [super::super::CLASSIC_EXTRUDE, crate::CLASSIC_REVOLVE, super::super::CLASSIC_ROTATE] {
        let e = crate::validate_three_d_params(id, &json!({"render": {"mode": "wireframe"}})).unwrap_err();
        assert!(e.contains("`render`"), "{id}: {e}");
    }
}

/// A Revolve whose shaded surface is past the budget of paint copies (a gradient with many stops) is
/// refused shaded, but in wireframe mode, which draws only the black edges, it is accepted and drawn:
/// on the object and on a fill.
#[test]
fn wireframe_mode_is_checked_against_the_edges_it_draws() {
    use vectorcraft_doc::color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let n = solid_square(crate::REVOLVE, json!({}));
    let path = n.path_data().unwrap().clone();
    let faces = vectorcraft_three_d::revolve(&path, path.bounds().unwrap(), crate::revolve::revolve_options(&json!({}))).unwrap().len();
    let stops = crate::revolve::MAX_PAINT_COPIES / (faces * 4) / std::mem::size_of::<GradientStop>() + 1;
    let stops = (0..stops).map(|i| GradientStop::new(i as f32 / stops as f32, Color::BLACK)).collect();
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let mut n = n;
    n.appearance = Appearance::basic(gradient, Paint::None, 0.0).into();
    let shaded = json!({});
    let wire = json!({"render": {"mode": "wireframe"}});
    let refused = crate::validate_revolve(&n, &shaded).unwrap_err();
    assert!(refused.contains("simplify the gradient"), "{refused}");
    assert_eq!(crate::validate_revolve(&n, &wire), Ok(()));
    n.appearance.effects.push(crate::new_effect(crate::REVOLVE, &wire).unwrap());
    let edges = leaves(&drawn(&n));
    assert!(!edges.is_empty() && edges.iter().all(|(_, filled, stroke)| !filled && stroke.is_some()), "{} pieces", edges.len());
    // On the fill.
    let fx = n.appearance.effects.remove(0);
    let at = n.appearance.items.iter().position(|i| matches!(i, AppearanceItem::Fill(_))).unwrap();
    assert!(crate::revolve::validate_item_revolve(&n, &shaded, at, 0).is_err());
    assert_eq!(crate::revolve::validate_item_revolve(&n, &wire, at, 0), Ok(()));
    n.appearance.items[at].effects_mut().push(fx);
    let edges = leaves(&drawn(&n));
    assert!(!edges.is_empty() && edges.iter().all(|(_, filled, stroke)| !filled && stroke.is_some()), "{} pieces", edges.len());
}

/// A 3D (Classic) effect ignores a `render` it does not take in a loaded file: it draws as before.
#[test]
fn a_classic_effect_is_not_drawn_as_a_render_wireframe() {
    let mut n = solid_square(super::super::CLASSIC_EXTRUDE, json!({}));
    n.appearance.effects[0].params["render"] = json!({"mode": "wireframe"});
    assert!(!renders_wireframe(&n.appearance.effects[0]));
    fills_its_faces(&n);
}

#[test]
fn an_object_without_a_visible_3d_effect_is_an_error() {
    let mut n = solid_square(super::super::EXTRUDE, json!({}));
    n.appearance.effects[0].visible = false;
    assert!(three_d_wireframe_in(None, &n).unwrap_err().contains("no 3D effect"));
    n.appearance.effects.clear();
    assert!(three_d_wireframe_in(None, &n).is_err());
}

/// Sampling exclusions remove generated edges while ordinary zero opacity keeps its mesh.
#[test]
fn wireframe_sampling_exclusions_keep_surviving_members_and_shared_bounds() {
    for id in WIRE {
        let member =
            |x, key| Arc::new(Node::path(NodeId(key), square(x, 100.0, 50.0), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
        let mut g = Node::group(NodeId(1), vec![member(100.0, 2), member(300.0, 3)]);
        g.appearance.effects.push(crate::new_effect(id, &json!({"rotationZ": 180, "render": {"mode": "wireframe"}})).unwrap());
        let all = face_paths(&drawn(&g));
        let children = g.children_mut().unwrap();
        Arc::make_mut(&mut children[0]).opacity = 0.0;
        assert_eq!(segments(&face_paths(&drawn(&g))), segments(&all), "{id}: ordinary transparency keeps its edges");
        Arc::make_mut(&mut g.children_mut().unwrap()[0]).extras_mut().exclude_effect_paint = true;
        let surviving = segments(&face_paths(&drawn(&g)));
        let all = segments(&all);
        assert!(!surviving.is_empty() && surviving.len() < all.len(), "{id}: only surviving members draw");
        assert!(
            surviving.iter().all(|edge| all.contains(edge) || all.contains(&(edge.1, edge.0))),
            "{id}: exclusions retain shared projection bounds"
        );
        Arc::make_mut(&mut g.children_mut().unwrap()[1]).extras_mut().exclude_effect_paint = true;
        assert!(face_paths(&drawn(&g)).is_empty(), "{id}: excluded members cannot regenerate edges");
    }
}

/// Resolved clipping and symbol sources retain exclusions on their enclosing source scopes.
#[test]
fn wireframe_sampling_exclusions_survive_resolved_sources() {
    fn draw(doc: &Document, n: &Node) -> Node {
        crate::revolve_art_in(Some(doc), n).or_else(|| super::super::solid_art_in(Some(doc), n)).unwrap()
    }
    for id in WIRE {
        for symbol in [false, true] {
            let mut doc = Document::new(1000.0, 1000.0);
            let mut member = |x, key| {
                let art = |x, y| Node::path(NodeId(key + 100), square(x, y, 50.0), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
                let mut n = if symbol {
                    let name = format!("Source {key}");
                    doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.clone(), art: Arc::new(art(0.0, 0.0)) });
                    let mut n = Node::group(NodeId(key), vec![]);
                    n.kind = vectorcraft_doc::NodeKind::SymbolInstance { symbol: name, xf: craft_geom::Affine::translate((x, 100.0)) };
                    n
                } else {
                    let clip = Node::path(NodeId(key + 200), square(x, 100.0, 50.0), Appearance::default());
                    let mut n = Node::group(NodeId(key), vec![Arc::new(clip), Arc::new(art(x, 100.0))]);
                    if let vectorcraft_doc::NodeKind::Group { clip, .. } = &mut n.kind {
                        *clip = true;
                    }
                    n
                };
                n.opacity = 0.0;
                Arc::new(n)
            };
            let mut g = Node::group(NodeId(1), vec![member(100.0, 2), member(300.0, 3)]);
            g.appearance.effects.push(crate::new_effect(id, &json!({"rotationZ": 180, "render": {"mode": "wireframe"}})).unwrap());
            let all = segments(&face_paths(&draw(&doc, &g)));
            assert!(!all.is_empty(), "{id} symbol={symbol}: ordinary transparency keeps source edges");
            Arc::make_mut(&mut g.children_mut().unwrap()[0]).extras_mut().exclude_effect_paint = true;
            let surviving = segments(&face_paths(&draw(&doc, &g)));
            assert!(!surviving.is_empty() && surviving.len() < all.len(), "{id} symbol={symbol}: excluded resolved sources draw no edges");
            assert!(
                surviving.iter().all(|edge| all.contains(edge) || all.contains(&(edge.1, edge.0))),
                "{id} symbol={symbol}: shared bounds survive resolution"
            );
            Arc::make_mut(&mut g.children_mut().unwrap()[1]).extras_mut().exclude_effect_paint = true;
            assert!(face_paths(&draw(&doc, &g)).is_empty(), "{id} symbol={symbol}: all resolved sources are excluded");
        }
    }
}

/// Cutting a geometry-effect group reconstructs its members' scopes around the cut pieces.
#[test]
fn wireframe_sampling_exclusions_survive_clipped_geometry_scopes() {
    for id in WIRE {
        let member = |x, key| {
            let mut n = Node::path(NodeId(key), square(x, 100.0, 50.0), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            n.opacity = 0.0;
            Arc::new(n)
        };
        let mut geometry = Node::group(NodeId(4), vec![member(100.0, 2), member(300.0, 3)]);
        geometry.appearance.effects.push(crate::new_effect("distort.transform", &json!({"moveH": 0.0})).unwrap());
        let mask = Node::path(NodeId(5), square(50.0, 50.0, 350.0), Appearance::default());
        let mut clip = Node::group(NodeId(6), vec![Arc::new(mask), Arc::new(geometry)]);
        if let vectorcraft_doc::NodeKind::Group { clip, .. } = &mut clip.kind {
            *clip = true;
        }
        let mut g = Node::group(NodeId(1), vec![Arc::new(clip)]);
        g.appearance.effects.push(crate::new_effect(id, &json!({"rotationZ": 180, "render": {"mode": "wireframe"}})).unwrap());
        let exclude = |g: &mut Node, at: usize| {
            let clip = Arc::make_mut(&mut g.children_mut().unwrap()[0]);
            let geometry = Arc::make_mut(&mut clip.children_mut().unwrap()[1]);
            Arc::make_mut(&mut geometry.children_mut().unwrap()[at]).extras_mut().exclude_effect_paint = true;
        };
        let all = segments(&face_paths(&drawn(&g)));
        assert!(!all.is_empty(), "{id}: ordinary transparent members keep their edges");
        exclude(&mut g, 0);
        let surviving = segments(&face_paths(&drawn(&g)));
        assert!(!surviving.is_empty() && surviving.len() < all.len(), "{id}: reconstructed scopes exclude hidden members");
        assert!(surviving.iter().all(|edge| all.contains(edge) || all.contains(&(edge.1, edge.0))), "{id}: reconstructed scopes keep shared bounds");
        exclude(&mut g, 1);
        assert!(face_paths(&drawn(&g)).is_empty(), "{id}: excluded cut pieces draw no edges");
    }
}

/// Excluded Rotate profiles still determine whether the canvas falls back to source art.
#[test]
fn wireframe_sampling_exclusions_preserve_rotate_build_failures() {
    let member = |key, path| Arc::new(Node::path(NodeId(key), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
    let mut g = Node::group(NodeId(1), vec![member(2, square(100.0, 100.0, 50.0)), member(3, square(300.0, 100.0, 50.0))]);
    let fx = crate::new_effect(crate::solids::ROTATE, &json!({"render": {"mode": "wireframe"}})).unwrap();
    let profiles = |g: &Node| members(g, "Rotate").unwrap();
    assert!(!facet_paths(&fx, &profiles(&g), WireStrokes::Outlined).unwrap().is_empty());
    Arc::make_mut(&mut g.children_mut().unwrap()[0]).extras_mut().exclude_effect_paint = true;
    assert!(!facet_paths(&fx, &profiles(&g), WireStrokes::Outlined).unwrap().is_empty(), "valid excluded profiles leave surviving edges");
    let anchors = (0..65_537)
        .map(|i| {
            let angle = i as f64 * std::f64::consts::TAU / 65_537.0;
            craft_geom::Anchor::corner(craft_geom::Point::new(100.0 + 50.0 * angle.cos(), 100.0 + 50.0 * angle.sin()))
        })
        .collect();
    let mut oversized = member(2, PathData::single(craft_geom::SubPath::new(anchors, true)));
    Arc::make_mut(&mut oversized).extras_mut().exclude_effect_paint = true;
    g.children_mut().unwrap()[0] = oversized;
    assert!(facet_paths(&fx, &profiles(&g), WireStrokes::Outlined).is_err(), "excluded over-limit profiles must still reject the build");
    Arc::make_mut(&mut g.children_mut().unwrap()[0]).extras_mut().exclude_effect_paint = false;
    assert!(facet_paths(&fx, &profiles(&g), WireStrokes::Outlined).is_err(), "the visible profile rejects the same build");
}

fn black() -> Paint {
    Paint::solid(Color::BLACK)
}

/// `path` with a 10 pt stroke, with `fill` under it, and effect `id` with `params`.
fn stroked(id: &str, path: PathData, fill: Paint, params: &Value) -> Node {
    let mut n = Node::path(NodeId(1), path, Appearance::basic(fill, black(), 10.0));
    n.appearance.effects.push(crate::new_effect(id, params).unwrap());
    n
}

fn single(n: &Node) -> Vec<PathData> {
    three_d_wireframe_with(None, n, WireStrokes::SingleLines).unwrap()
}

/// The three corners of an open path that turns once.
fn elbow() -> PathData {
    PathData::single(SubPath::polyline(&[Point::new(100.0, 100.0), Point::new(200.0, 100.0), Point::new(200.0, 200.0)], false))
}

/// Are `a` and `b` one closed path each, with corners in the same places?
fn same_loop(a: &[PathData], b: &[PathData]) -> bool {
    let corners = |w: &[PathData]| -> Vec<Point> { w.iter().flat_map(|p| &p.subpaths).flat_map(|sp| &sp.anchors).map(|a| a.p).collect() };
    let one = |w: &[PathData]| w.len() == 1 && w[0].subpaths.len() == 1 && w[0].subpaths[0].closed;
    let (p, q) = (corners(a), corners(b));
    one(a) && one(b) && p.len() == q.len() && p.iter().all(|p| q.iter().any(|q| p.distance(*q) < 0.01))
}

/// #14001: a stroke is outlined to a band before Rotate turns it, so its wireframe is the band's two
/// sides; as a single line it is the path itself, where a fill of the same path has its edges.
#[test]
fn a_stroked_plane_gives_its_path_once_with_single_lines() {
    for id in [ROTATE, CLASSIC_ROTATE] {
        for perspective in [0.0, 90.0] {
            let params = json!({"rotationX": 20.0, "rotationY": 30.0, "rotationZ": 5.0, "perspectiveAngle": perspective});
            let fill = three_d_wireframe_in(None, &solid_square(id, params.clone())).unwrap();
            for paint in [Paint::None, black()] {
                let n = stroked(id, square(100.0, 100.0, 100.0), paint, &params);
                assert!(three_d_wireframe_in(None, &n).unwrap().len() >= 2, "{id}: outlined, both sides of the stroke");
                let wire = single(&n);
                assert!(same_loop(&wire, &fill), "{id} at {perspective}: {wire:?} instead of {fill:?}");
            }
        }
    }
}

/// An open path stays open where nothing closes it, and its fill closes it with a straight edge.
#[test]
fn an_open_stroked_plane_gives_one_line_that_a_fill_closes() {
    let params = json!({"rotationX": 20.0, "rotationY": 30.0});
    let shape = |fill| {
        let wire = single(&stroked(ROTATE, elbow(), fill, &params));
        (wire.len(), wire[0].subpaths[0].closed, segments(&wire).len())
    };
    assert_eq!(shape(Paint::None), (1, false, 2));
    assert_eq!(shape(black()), (1, true, 3));
}

/// A stroke of no width paints no band, so the fill's plane gives the edges.
#[test]
fn a_hairless_stroke_leaves_the_fill_s_edges() {
    let mut n = stroked(ROTATE, square(100.0, 100.0, 100.0), black(), &json!({}));
    let Some(AppearanceItem::Stroke(s)) = n.appearance.items.last_mut() else { panic!("a stroke") };
    s.width = 0.0;
    assert!(same_loop(&single(&n), &three_d_wireframe_in(None, &solid_square(ROTATE, json!({}))).unwrap()));
}

/// The solids of a stroked box: with single lines the box itself, whose three faces have nine edges,
/// however many strokes it has.
#[test]
fn a_stroked_box_gives_the_nine_edges_of_the_box_with_single_lines() {
    for id in [super::super::EXTRUDE, super::super::CLASSIC_EXTRUDE] {
        for paint in [Paint::None, black()] {
            let mut n = stroked(id, square(100.0, 100.0, 100.0), paint, &json!({}));
            assert!(segments(&three_d_wireframe_in(None, &n).unwrap()).len() > 9, "{id}: outlined");
            assert_eq!(segments(&single(&n)).len(), 9, "{id}");
            n.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(black(), 4.0)));
            assert_eq!(segments(&single(&n)).len(), 9, "{id}: two strokes");
        }
    }
}

/// A shape with a subpath that bounds no area has no solid of its own inside it: its strokes keep
/// their bands, and the wireframe is the one drawn.
#[test]
fn a_solid_of_a_path_without_an_area_keeps_the_stroke_s_band() {
    let line = PathData::single(SubPath::polyline(&[Point::new(100.0, 100.0), Point::new(200.0, 150.0)], true));
    for path in [elbow(), line] {
        for id in [super::super::EXTRUDE, super::super::INFLATE] {
            let n = stroked(id, path.clone(), Paint::None, &json!({}));
            assert_eq!(single(&n), three_d_wireframe_in(None, &n).unwrap(), "{id}");
        }
    }
}

#[test]
fn only_a_stroke_that_keeps_its_band_gets_a_gap_limit() {
    let corners = [(0.0, 0.0), (11.5, 0.0), (11.5, 100.0), (0.0, 100.0)].map(Point::from);
    let stem = PathData::single(SubPath::polyline(&corners, true));
    let mut with_line = stem.clone();
    with_line.subpaths.push(SubPath::polyline(&[Point::new(50.0, 0.0), Point::new(51.0, 0.0)], false));
    let stroke = AppearanceItem::Stroke(StrokeLayer { join: LineJoin::Round, ..StrokeLayer::new(black(), 10.0) });
    let shapes = [Profile::new(stem, FillRule::EvenOdd, vec![stroke.clone()]), Profile::new(with_line, FillRule::EvenOdd, vec![stroke])];
    let p = crate::merged_params(EXTRUDE, &json!({"depth": 20.0, "bevel": "classic"}));
    let (mut parts, _) = solid_parts(&shapes, union_bounds(&shapes).unwrap());
    let band = parts[1].2.clone();

    trace_strokes(EXTRUDE, &p, &shapes, &mut parts);

    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].2, shapes[0].path);
    assert_eq!(parts[0].6, 0.0);
    assert_eq!(parts[1].2, band);
    assert!(parts[1].6 > 0.0);
}

/// Parts of a path that run along each other cancel in the area inside it, so its strokes keep
/// their bands: squares that share a side, a square drawn twice and a line that comes back along
/// itself. Shapes that only cross lose no edge.
#[test]
fn a_solid_that_would_lose_an_edge_keeps_the_stroke_s_band() {
    let two = |x: f64, y: f64| {
        let mut path = square(100.0, 100.0, 100.0);
        path.subpaths.extend(square(x, y, 100.0).subpaths);
        path
    };
    let corners = [(100.0, 100.0), (200.0, 100.0), (200.0, 200.0), (200.0, 100.0)].map(Point::from);
    let back = PathData::single(SubPath::polyline(&corners, true));
    for id in [super::super::EXTRUDE, super::super::INFLATE] {
        for path in [two(200.0, 100.0), two(100.0, 100.0), back.clone()] {
            let n = stroked(id, path, Paint::None, &json!({}));
            assert_eq!(single(&n), three_d_wireframe_in(None, &n).unwrap(), "{id}");
        }
        let n = stroked(id, two(150.0, 150.0), Paint::None, &json!({}));
        assert_ne!(single(&n), three_d_wireframe_in(None, &n).unwrap(), "{id}: crossing");
    }
}

/// The check for lost edges does not depend on the size of the shape: squares of 0.005 pt that lie
/// on each other or share a side lose edges as large ones do, and crossing shapes, curved ones too,
/// lose none.
#[test]
fn lost_edges_are_found_at_any_size() {
    let circle = |x: f64, size: f64| PathData::from_bezpath(&Circle::new((x, 100.0), size / 2.0).to_path(1e-6));
    let two = |mut a: PathData, b: PathData| {
        a.subpaths.extend(b.subpaths);
        a
    };
    for size in [0.005, 0.02, 1.0, 100.0] {
        let beside = |x: f64, y: f64| two(square(100.0, 100.0, size), square(100.0 + x * size, 100.0 + y * size, size));
        assert!(!keeps_edges(&beside(0.0, 0.0)), "{size}: one square drawn twice");
        assert!(!keeps_edges(&beside(1.0, 0.0)), "{size}: a shared side");
        assert!(keeps_edges(&beside(0.5, 0.5)), "{size}: crossing squares");
        assert!(keeps_edges(&circle(100.0, size)), "{size}: a circle");
        assert!(keeps_edges(&two(circle(100.0, size), circle(100.0 + size / 2.0, size))), "{size}: crossing circles");
    }
    // The inner circle reaches 1.4e-6 pt past the outer one.
    let touching = two(circle(100.0, 100.0), circle(125.0 + 1.4e-6, 50.0));
    assert!(keeps_edges(&touching), "a sliver too thin for the area is not an edge");
}

/// The check for lost edges counts its boolean first, and takes a path as it is when no steps are
/// left for it.
#[test]
fn the_check_for_lost_edges_stops_at_the_steps_left() {
    let twice = PathData::new([square(100.0, 100.0, 10.0), square(100.0, 100.0, 10.0)].into_iter().flat_map(|p| p.subpaths).collect());
    assert!(!keeps_edges(&twice));
    assert!(vectorcraft_three_d::within_geometry_work(1, || keeps_edges(&twice)));
}

/// A subpath of one anchor draws nothing, so it does not stand in the way of the solid.
#[test]
fn a_stray_anchor_does_not_keep_the_stroke_s_band() {
    let mut path = square(100.0, 100.0, 100.0);
    path.subpaths.push(SubPath::polyline(&[Point::new(150.0, 150.0)], false));
    assert_eq!(segments(&single(&stroked(super::super::EXTRUDE, path, Paint::None, &json!({})))).len(), 9);
}

/// An Offset Path that takes the whole band away leaves the path, which the next effect still
/// scales.
#[test]
fn an_effect_that_empties_the_band_does_not_stop_the_next_one() {
    let flat = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0});
    let mut n = stroked(ROTATE, square(100.0, 100.0, 100.0), Paint::None, &flat);
    n.appearance.effects.push(crate::new_effect("path.offsetPath", &json!({"offset": -6.0})).unwrap());
    let offset = bounds(&single(&n));
    assert!(offset.width() < 99.0, "{offset:?}");
    n.appearance.effects.push(crate::new_effect("distort.transform", &json!({"scaleH": 50.0, "scaleV": 50.0})).unwrap());
    let half = bounds(&single(&n));
    assert!((half.width() * 2.0 - offset.width()).abs() < 0.01, "{offset:?} {half:?}");
}

/// A Transform effect after the 3D effect scales the lines about the center of the drawn art, whose
/// wider stroke moves it to the left.
#[test]
fn a_later_transform_measures_the_strokes_that_single_lines_leave_out() {
    let member = |key, x, width| Arc::new(Node::path(NodeId(key), square(x, 100.0, 100.0), Appearance::basic(Paint::None, black(), width)));
    let mut g = Node::group(NodeId(1), vec![member(2, 100.0, 40.0), member(3, 300.0, 1.0)]);
    let flat = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0});
    g.appearance.effects.push(crate::new_effect(ROTATE, &flat).unwrap());
    g.appearance.effects.push(crate::new_effect("distort.transform", &json!({"scaleH": 50.0, "scaleV": 50.0})).unwrap());
    let wire = bounds(&single(&g));
    // The strokes reach from x = 80 to 400.5.
    let center = (80.0 + 400.5) / 2.0;
    for (x, from) in [(wire.x0, 100.0), (wire.x1, 400.0)] {
        assert!((x - (center + (from - center) / 2.0)).abs() < 0.01, "{wire:?}");
    }
}

/// In art that a placement turned, a Transform effect after the 3D effect scales the lines about a
/// corner of the box that the drawn art had before the turn.
#[test]
fn a_later_transform_of_turned_art_keeps_its_corner_of_the_drawn_strokes() {
    let member = |key, x, width| Arc::new(Node::path(NodeId(key), square(x, 100.0, 100.0), Appearance::basic(Paint::None, black(), width)));
    let mut g = Node::group(NodeId(1), vec![member(2, 100.0, 40.0), member(3, 300.0, 1.0)]);
    let flat = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0});
    g.appearance.effects.push(crate::new_effect(ROTATE, &flat).unwrap());
    let eighth = std::f64::consts::FRAC_1_SQRT_2;
    let half = json!({"scaleH": 50.0, "scaleV": 50.0, "reference": 0, "referenceMap": [eighth, eighth, -eighth, eighth]});
    g.appearance.effects.push(crate::new_effect("distort.transform", &half).unwrap());
    let wire = bounds(&single(&g));
    // Turned back, the strokes start at (80, 80) along one axis and at (400.5, 99.5) along the other.
    let corner = Point::new(230.5, -70.5);
    for (got, from, about) in [(wire.x0, 100.0, corner.x), (wire.x1, 400.0, corner.x), (wire.y0, 100.0, corner.y), (wire.y1, 200.0, corner.y)] {
        assert!((got - (about + (from - about) / 2.0)).abs() < 0.01, "{wire:?}");
    }
}

/// The puff of the area inside a stroked path reaches past the drawn band once it is turned: two
/// Transform effects still scale the edges about the centers of the drawn art, before and after the
/// first one.
#[test]
fn later_transforms_measure_the_drawn_band_and_not_the_puff() {
    let half = |n: &mut Node| n.appearance.effects.push(crate::new_effect("distort.transform", &json!({"scaleH": 50.0, "scaleV": 50.0})).unwrap());
    let mut n = stroked(super::super::INFLATE, square(100.0, 100.0, 300.0), Paint::None, &json!({"volume": 100.0, "rotationY": 45.0}));
    let (plain, band) = (bounds(&single(&n)), bounds(&three_d_wireframe_in(None, &n).unwrap()));
    assert!((plain.center().x - band.center().x).abs() > 10.0, "the puff reaches to one side: {plain:?} {band:?}");
    half(&mut n);
    half(&mut n);
    let wire = bounds(&single(&n));
    let c = band.center();
    for (x, from) in [(wire.x0, plain.x0), (wire.x1, plain.x1)] {
        assert!((x - (c.x + (from - c.x) / 4.0)).abs() < 0.01, "{wire:?}");
    }
}

/// A Transform effect in art that a placement turned scales the lines about the corner of the art
/// turned back: the drawn band's corner, or that of the lines once an effect took the whole band away.
#[test]
fn a_later_transform_of_turned_art_finds_its_corner_on_the_drawn_band() {
    let turn = craft_geom::Affine::rotate(std::f64::consts::FRAC_PI_4);
    let check = |mut n: Node, measured: &[PathData], what: &str| {
        let turned_back: Vec<PathData> = measured.iter().map(|p| p.transformed(turn.inverse())).collect();
        let corner = turn * bounds(&turned_back).origin();
        let plain = bounds(&single(&n));
        let [a, b, c, d, ..] = turn.as_coeffs();
        let half = json!({"scaleH": 50.0, "scaleV": 50.0, "reference": 0, "referenceMap": [a, b, c, d]});
        n.appearance.effects.push(crate::new_effect("distort.transform", &half).unwrap());
        let wire = bounds(&single(&n));
        for (got, from, at) in
            [(wire.x0, plain.x0, corner.x), (wire.x1, plain.x1, corner.x), (wire.y0, plain.y0, corner.y), (wire.y1, plain.y1, corner.y)]
        {
            assert!((got - (at + (from - at) / 2.0)).abs() < 0.01, "{what}: {plain:?} about {corner:?} gives {wire:?}");
        }
    };
    let flat = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0});
    let mut n = stroked(ROTATE, square(100.0, 100.0, 100.0), Paint::None, &flat);
    check(n.clone(), &three_d_wireframe_in(None, &n).unwrap(), "the drawn band");
    n.appearance.effects.push(crate::new_effect("path.offsetPath", &json!({"offset": -6.0})).unwrap());
    let lines = single(&n);
    check(n, &lines, "the lines");
}

/// An inner contour that runs the same way as the outer one is a stroke of its own.
#[test]
fn nested_contours_of_one_direction_both_give_edges_with_single_lines() {
    let mut path = square(100.0, 100.0, 100.0);
    path.subpaths.extend(square(130.0, 130.0, 40.0).subpaths);
    let flat = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0});
    for id in [super::super::EXTRUDE, ROTATE] {
        let wire = single(&stroked(id, path.clone(), Paint::None, &flat));
        let at = |x: f64| wire.iter().flat_map(|p| &p.subpaths).flat_map(|sp| &sp.anchors).any(|a| (a.p.x - x).abs() < 0.01);
        assert!([100.0, 130.0, 170.0, 200.0].into_iter().all(at), "{id}: {wire:?}");
    }
}

/// The members of a group and a stroke's own 3D effect follow the choice too, and so do the scopes
/// that keep a member out of the art.
#[test]
fn single_lines_reach_group_members_and_a_stroke_s_own_effect() {
    let plain = |key, x| Arc::new(Node::path(NodeId(key), square(x, 100.0, 50.0), Appearance::basic(Paint::None, black(), 10.0)));
    let mut g = Node::group(NodeId(1), vec![plain(2, 100.0), plain(3, 300.0)]);
    g.appearance.effects.push(crate::new_effect(ROTATE, &json!({})).unwrap());
    assert_eq!((three_d_wireframe_in(None, &g).unwrap().len(), single(&g).len()), (4, 2));
    Arc::make_mut(&mut g.children_mut().unwrap()[0]).extras_mut().exclude_effect_paint = true;
    assert_eq!(single(&g).len(), 1, "the excluded member gives no line");

    let mut n = Node::path(NodeId(1), square(100.0, 100.0, 100.0), Appearance::basic(Paint::None, black(), 10.0));
    let Some(AppearanceItem::Stroke(s)) = n.appearance.items.last_mut() else { panic!("a stroke") };
    s.effects.push(crate::new_effect(ROTATE, &json!({})).unwrap());
    assert_eq!((three_d_wireframe_in(None, &n).unwrap().len(), single(&n).len()), (2, 1));
}

/// Render Settings › Wireframe draws the outlined strokes, as Expand as Wireframes gives them by
/// default.
#[test]
fn wireframe_mode_draws_both_sides_of_a_stroke() {
    let n = stroked(ROTATE, square(100.0, 100.0, 100.0), Paint::None, &json!({"render": {"mode": "wireframe"}}));
    assert_eq!(face_paths(&drawn(&n)).len(), 2);
}
