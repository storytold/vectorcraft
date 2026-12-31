use std::borrow::Cow;

use craft_geom::{Affine, shapes};
use serde_json::json;
use vectorcraft_doc::color::{Color, ContourGradient, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
use vectorcraft_doc::live::{EnvelopeKind, GradientMesh};
use vectorcraft_doc::repeater::BoundaryDistortion;
use vectorcraft_doc::{
    AppearanceItem, BlendSpacing, BlendSpec, Document, FillLayer, ImageObject, NodeId, PatternDef, PlacedDocument, RepeatKind, RepeatSpec,
    StrokeGradientMode, StrokeLayer, Symbol,
};

use super::*;

const TYPES: [&str; 5] = [EXTRUDE, CLASSIC_EXTRUDE, INFLATE, ROTATE, crate::REVOLVE];

fn area_with_raster_frame(raster: bool) -> Node {
    let style = vectorcraft_doc::CharStyle { size: 24.0, fill: red_to_blue(), ..Default::default() };
    let mut text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(20.0, 60.0), "x", style);
    text.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 150.0, 100.0)) };
    if raster {
        let mut paint = Appearance::basic(Paint::None, Paint::None, 0.0);
        paint.effects.push(crate::new_effect(crate::RASTERIZE, &json!({"background": "white"})).unwrap());
        text.type_path_paint = Some(Box::new(paint));
    }
    Node::new(NodeId(33), NodeKind::Text(Box::new(text)))
}

#[test]
fn a_raster_only_type_frame_adds_no_extrude_profile() {
    let plain = area_with_raster_frame(false);
    let raster = area_with_raster_frame(true);
    let drawn = crate::outline_text(&raster).unwrap();
    let frame = &drawn.children().unwrap()[0];
    assert_eq!(frame.path_data(), raster.type_path_shape().unwrap().path_data(), "drawing keeps the frame");
    assert!(!frame.appearance.effects.is_empty(), "drawing keeps the frame's raster effect");
    let want = profile(&plain).unwrap();
    assert!(!want.0.is_empty(), "the characters supply a profile");
    assert_eq!(profile(&raster).unwrap(), want);
    let [plain, raster] = [plain, raster].map(|n| three_d_meshes(&with(n, EXTRUDE, json!({}))).unwrap());
    assert!(!plain.is_empty(), "Extrude draws the characters");
    assert_eq!(raster.len(), plain.len());
    for (raster, plain) in raster.iter().zip(&plain) {
        assert_eq!(raster.mesh, plain.mesh);
    }
}

#[test]
fn a_raster_only_type_frame_keeps_the_character_gradient_on_the_layout() {
    let n = area_with_raster_frame(true);
    let NodeKind::Text(t) = &n.kind else { panic!("the fixture is area type") };
    let layout = t.xf.transform_rect_bbox(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds);
    assert_ne!(n.type_path_shape().unwrap().path_data().unwrap().bounds().unwrap(), layout);
    assert_eq!(mesh_gradient(&with(n, EXTRUDE, json!({}))), fitted(layout));
}

/// Rotate facing the viewer: the art drawn where it is.
fn front() -> Value {
    json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0})
}

fn rect(id: u64, x0: f64, y0: f64, x1: f64, y1: f64, stroke: f64) -> Node {
    let path = shapes::rectangle(Rect::new(x0, y0, x1, y1));
    let stroke_paint = if stroke > 0.0 { Paint::solid(Color::BLACK) } else { Paint::None };
    Node::path(NodeId(id), path, Appearance::basic(Paint::solid(Color::rgb(0.2, 0.5, 0.8)), stroke_paint, stroke))
}

fn with(mut n: Node, id: &str, params: Value) -> Node {
    n.appearance.effects.push(crate::new_effect(id, &params).unwrap());
    n
}

fn art(d: &Document, n: &Node, id: &str) -> Option<Node> {
    if id == crate::REVOLVE { crate::revolve_art_in(Some(d), n) } else { solid_art_in(Some(d), n) }
}

fn bounds(n: &Node) -> Rect {
    n.visual_bounds().unwrap()
}

fn close(a: Rect, b: Rect, tolerance: f64) -> bool {
    [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)].iter().all(|(p, q)| (p - q).abs() <= tolerance)
}

fn document() -> Document {
    let mut d = Document::new(1000.0, 1000.0);
    d.symbols.push(Symbol { dynamic: false, name: "Box".into(), art: Arc::new(rect(0, 0.0, 0.0, 100.0, 100.0, 2.0)) });
    d
}

/// A rectangular clipping path covering `clip`.
fn clipping_path(id: u64, clip: Rect) -> Node {
    let mut path = Node::path(NodeId(id), shapes::rectangle(clip), Appearance::default());
    if let NodeKind::Path { clipping, .. } = &mut path.kind {
        *clipping = true;
    }
    path
}

fn red_to_blue() -> Paint {
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))))
}

/// Where a gradient fitted to `bounds` is placed.
fn fitted(bounds: Rect) -> Option<GradientGeom> {
    let Paint::Gradient(mut g) = red_to_blue() else { return None };
    g.pin(bounds);
    g.geom
}

/// Are gradients placed at `a` and `b` in the same place, but for rounding?
fn same_place(a: Option<GradientGeom>, b: Option<GradientGeom>) -> bool {
    let values = |g: GradientGeom| {
        let mut v = vec![g.start.x, g.start.y, g.end.x, g.end.y, g.aspect];
        v.extend(g.focal.into_iter().flat_map(|p| [p.x, p.y]));
        v
    };
    match (a.map(values), b.map(values)) {
        (Some(a), Some(b)) => a.len() == b.len() && a.iter().zip(&b).all(|(p, q)| (p - q).abs() <= 1e-9),
        (a, b) => a.is_none() && b.is_none(),
    }
}

/// Where the gradient of the first mesh of `n` is placed; `None` for a mesh in one color.
fn mesh_gradient(n: &Node) -> Option<GradientGeom> {
    match three_d_meshes(n).unwrap().into_iter().next().unwrap().paint?.paint {
        Paint::Gradient(g) => g.geom,
        _ => None,
    }
}

/// `n` with the gradients of its strokes along them.
fn along_the_stroke(mut n: Node) -> Node {
    for item in &mut n.appearance.items {
        if let AppearanceItem::Stroke(s) = item {
            s.gradient_mode = StrokeGradientMode::Along;
        }
    }
    n
}

/// The art whose outline the gradient of `m` follows.
fn mesh_outline(m: &SolidMesh) -> Option<&Node> {
    m.paint.as_ref()?.traced.as_deref()
}

#[test]
fn a_mesh_takes_the_gradient_as_the_art_shows_it_without_the_effect() {
    let square = |fill: Paint, stroke: Paint| {
        let mut n = rect(12, 100.0, 100.0, 200.0, 200.0, 0.0);
        n.appearance = Appearance::basic(fill, stroke, 4.0).into();
        n
    };
    // Art in a clipping group shows the part of the gradient that the clipping path keeps.
    let clip = Rect::new(100.0, 100.0, 150.0, 200.0);
    let clipped = |art: Node| with(clip_group(10, clip, art), EXTRUDE, json!({}));
    let whole = fitted(Rect::new(100.0, 100.0, 200.0, 200.0));
    assert!(whole.is_some() && whole != fitted(clip));
    assert_eq!(mesh_gradient(&clipped(square(red_to_blue(), Paint::None))), whole);
    let stroked = square(Paint::None, red_to_blue());
    assert_eq!(mesh_gradient(&clipped(stroked.clone())), fitted(Rect::new(98.0, 98.0, 202.0, 202.0)));
    // A gradient along the stroke does not become the fill of what the clip keeps of the stroke: it
    // follows the whole square.
    let along = along_the_stroke(stroked);
    let made = three_d_meshes(&clipped(along.clone())).unwrap();
    assert_eq!((made.len(), made[0].color, made[0].averaged), (1, [0.5, 0.0, 0.5, 1.0], false));
    let art = mesh_outline(&made[0]).unwrap();
    assert_eq!((art.path_data(), art.appearance.items.len()), (along.path_data(), 1));
    assert_eq!(art.appearance.stroke(), along.appearance.stroke());
    // An effect that turns the art before the 3D effect turns the gradient with it: on the object, on
    // a member of a group and on a member of a clipping group.
    let turned = || with(square(red_to_blue(), Paint::None), "distort.transform", json!({"rotate": 90.0}));
    let upright = GradientGeom { start: Point::new(150.0, 200.0), end: Point::new(150.0, 100.0), aspect: 1.0, focal: None };
    let group = with(Node::group(NodeId(20), vec![Arc::new(turned())]), EXTRUDE, json!({}));
    for (what, n) in [("object", with(turned(), EXTRUDE, json!({}))), ("group", group), ("clip", clipped(turned()))] {
        let placed = mesh_gradient(&n);
        assert!(same_place(placed, Some(upright)), "{what}: {placed:?}");
    }
    // An effect that leaves the art where it is leaves the gradient there too.
    let idle =
        [("distort.transform", json!({"rotate": 90.0, "objects": false})), ("distort.transform", json!({})), ("warp.arch", json!({"bend": 0.0}))];
    for (id, params) in idle {
        let n = with(square(red_to_blue(), Paint::None), id, params);
        let placed = mesh_gradient(&with(n, EXTRUDE, json!({})));
        assert!(same_place(placed, whole), "{id}: {placed:?}, not {whole:?}");
    }
    // Strokes ignore a gradient's dither, also once a clip leaves an area in place of the stroke.
    let mut dithered = square(Paint::None, red_to_blue());
    for item in &mut dithered.appearance.items {
        if let Paint::Gradient(g) = item.paint_mut() {
            g.gradient.dither = true;
        }
    }
    for n in [with(dithered.clone(), EXTRUDE, json!({})), clipped(dithered)] {
        let made = three_d_meshes(&n).unwrap();
        let Some(Paint::Gradient(g)) = made[0].paint.as_ref().map(|p| &p.paint) else { panic!("no gradient") };
        assert!(!g.gradient.dither);
    }
    // A pattern turns with the art under Transform Patterns, and only then.
    for (patterns, right) in [(true, Point::new(150.0, 140.0)), (false, Point::new(160.0, 150.0))] {
        let tiled = square(Paint::Pattern { pattern: "x".into(), xf: Affine::IDENTITY }, Paint::None);
        let n = with(tiled, "distort.transform", json!({"rotate": 90.0, "patterns": patterns}));
        let xf = mesh_tiles(&three_d_meshes(&with(n, EXTRUDE, json!({}))).unwrap()[0]).unwrap();
        // The tiles' center of the turn stays, and the point on its right goes to `right`.
        assert!((xf * Point::new(150.0, 150.0)).distance(Point::new(150.0, 150.0)) < 1e-9, "{patterns}: {xf:?}");
        assert!((xf * Point::new(160.0, 150.0)).distance(right) < 1e-9, "{patterns}: {xf:?}");
    }
    // The clear parts of a gradient left as one color do not thin the graphics on its faces: a
    // freeform gradient takes one color on copies in one outline.
    let mut clear = square(red_to_blue(), Paint::None);
    for item in &mut clear.appearance.items {
        if let Paint::Gradient(g) = item.paint_mut() {
            g.gradient.kind = GradientKind::Freeform;
            g.gradient.stops[1].opacity = 0.0;
        }
    }
    let n = with(clear, "distort.transform", json!({"moveH": 150.0, "copies": 1}));
    let n = with(n, EXTRUDE, json!({"graphics": [{"face": "front", "symbol": "s"}]}));
    let made = three_d_meshes(&n).unwrap();
    let front = made.iter().find_map(|m| m.graphics.as_ref().map(|g| (g.opacity, m.color[3])));
    assert_eq!(front, Some((1.0, 0.5)));
}

/// [`red_to_blue`] as a freeform gradient.
fn freeform() -> Paint {
    let mut paint = red_to_blue();
    if let Paint::Gradient(g) = &mut paint {
        g.gradient.kind = GradientKind::Freeform;
    }
    paint
}

/// [`red_to_blue`] as a contour gradient over `distance` points inward from the outline.
fn contour(distance: f64) -> Paint {
    let mut paint = red_to_blue();
    if let Paint::Gradient(g) = &mut paint {
        g.gradient.kind = GradientKind::Contour;
        g.contour = Some(ContourGradient { distance, ..Default::default() });
    }
    paint
}

/// The bounds of the outline that the gradient of `m` follows ([`mesh_outline`]).
fn outline_bounds(m: &SolidMesh) -> Option<Rect> {
    mesh_outline(m)?.path_data()?.bounds()
}

/// A gradient that follows an outline, on art that a clipping path cuts, follows the outline of the
/// whole art where an effect after the cut moves or turns it. An effect that flips or bends what the
/// cut left leaves it one color.
#[test]
fn a_clipped_gradient_that_follows_an_outline_moves_with_the_whole_art() {
    let mut stroked = filled_square(Paint::None);
    stroked.appearance = Appearance::basic(Paint::None, red_to_blue(), 4.0).into();
    let made = |art: Node, id: &str, params: Value| {
        let cut = clip_group(10, Rect::new(100.0, 100.0, 150.0, 200.0), art);
        three_d_meshes(&with(with(cut, id, params), EXTRUDE, json!({}))).unwrap()
    };
    let moved = Rect::new(130.0, 100.0, 230.0, 200.0);
    for (what, art) in [("contour", filled_square(contour(20.0))), ("along", along_the_stroke(stroked))] {
        let there = made(art.clone(), "distort.transform", json!({"moveH": 30.0}));
        assert_eq!((there.len(), there[0].averaged), (1, false), "{what}");
        let bounds = outline_bounds(&there[0]);
        assert!(bounds.is_some_and(|b| close(b, moved, 1e-6)), "{what}: {bounds:?}");
        for (id, params) in [("distort.transform", json!({"reflectX": true})), ("warp.arc", json!({"bend": 40}))] {
            let there = made(art.clone(), id, params);
            assert_eq!((there.len(), there[0].averaged, there[0].paint.is_none()), (1, true, true), "{what} {id}");
        }
    }
    // The cut piece turns about its own center, (125, 150).
    let turned = made(filled_square(contour(20.0)), "distort.transform", json!({"rotate": 90.0}));
    let bounds = outline_bounds(&turned[0]);
    assert!(bounds.is_some_and(|b| close(b, Rect::new(75.0, 75.0, 175.0, 175.0), 1e-6)), "{bounds:?}");
}

/// A color adjustment recolors the gradient that follows the whole art of a cut piece with the piece, on the
/// clipping group and on the art in it, so that the mesh keeps its gradient.
#[test]
fn a_color_adjustment_recolors_the_whole_art_of_a_cut_piece() {
    let cut = |art: Node| clip_group(10, Rect::new(100.0, 100.0, 150.0, 200.0), art);
    let art = filled_square(contour(20.0));
    let mut row = art.clone();
    row.appearance.fill_mut().unwrap().effects.push(crate::new_effect(crate::addons::color::INVERT, &json!({})).unwrap());
    let inverted = |n: Node| with(n, crate::addons::color::INVERT, json!({}));
    let seen = |n: Node| {
        let made = three_d_meshes(&with(n, EXTRUDE, json!({}))).unwrap();
        let stops = |paint: &Paint| match paint {
            Paint::Gradient(g) => g.gradient.stops.iter().map(|s| s.color.to_hex()).collect(),
            _ => vec![],
        };
        let whole = mesh_outline(&made[0]).map(|art| stops(&art.appearance.fill_paint())).unwrap_or_default();
        (made[0].averaged, made[0].paint.as_ref().map(|p| stops(&p.paint)).unwrap_or_default(), whole)
    };
    let turned = |colors: [Color; 2]| colors.map(|c| c.to_hex()).to_vec();
    let (plain, inverse) =
        (turned([Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0)]), turned([Color::rgb(0.0, 1.0, 1.0), Color::rgb(1.0, 1.0, 0.0)]));
    assert_eq!(seen(cut(art.clone())), (false, plain.clone(), plain));
    let want = (false, inverse.clone(), inverse);
    for (what, n) in [("on the group", inverted(cut(art.clone()))), ("on the art", cut(inverted(art))), ("on the fill", cut(row))] {
        assert_eq!(seen(n), want, "{what}");
    }
}

/// Each copy a Transform effect makes of art with a contour gradient, or with one along its stroke,
/// has a gradient that follows the copy.
#[test]
fn the_copies_of_a_transform_effect_have_gradients_that_follow_their_own_outlines() {
    let mut stroked = filled_square(Paint::None);
    stroked.appearance = Appearance::basic(Paint::None, red_to_blue(), 4.0).into();
    for (what, art) in [("contour", filled_square(contour(20.0))), ("along", along_the_stroke(stroked))] {
        let copied = with(art, "distort.transform", json!({"moveH": 150.0, "copies": 2}));
        let made = three_d_meshes(&with(copied, EXTRUDE, json!({}))).unwrap();
        let mut lefts: Vec<f64> = made.iter().filter_map(|m| Some(outline_bounds(m)?.x0)).collect();
        lefts.sort_by(f64::total_cmp);
        assert_eq!((made.len(), lefts), (3, vec![100.0, 250.0, 400.0]), "{what}");
    }
}

/// The distance of a contour gradient on the characters of type scales with the type, as on the
/// canvas. On stretched type it has no one length: the gradient is one color.
#[test]
fn a_contour_gradient_on_characters_scales_with_the_type() {
    let made = |scale: Affine| {
        let style = vectorcraft_doc::CharStyle { size: 60.0, fill: contour(3.0), ..Default::default() };
        let mut text = vectorcraft_doc::TextObject::point(Point::new(110.0, 145.0), "HH", style);
        text.xf *= scale;
        let word = Node::new(NodeId(60), NodeKind::Text(Box::new(text)));
        three_d_meshes(&with(word, EXTRUDE, json!({}))).unwrap()
    };
    let distance = |m: &SolidMesh| match mesh_outline(m)?.appearance.items.first()?.paint() {
        Paint::Gradient(g) => g.contour().map(|c| c.distance),
        _ => None,
    };
    for scale in [1.0, 2.0] {
        let made = made(Affine::scale(scale));
        let reach = distance(&made[0]);
        assert!(reach.is_some_and(|reach| (reach - 3.0 * scale).abs() < 1e-9), "{scale}: {reach:?}");
    }
    let stretched = made(Affine::scale_non_uniform(2.0, 1.0));
    assert_eq!((stretched[0].averaged, stretched[0].paint.is_none()), (true, true));
}

/// The box that the gradient of the first mesh of `n` fits; `None` for a mesh in one color.
fn mesh_fit(n: &Node) -> Option<Rect> {
    three_d_meshes(n).unwrap().into_iter().next().unwrap().paint?.fit
}

/// The points of a freeform gradient on art that a clipping path cuts spread by the size of the box
/// the gradient fits without the cut: in one clipping path and in two, on a stroke, on type, and on a
/// group whose members an effect reshapes before the cut. An effect that moves the art before the cut
/// moves the box too. One that reshapes what the cut left leaves the gradient one color, and the cut
/// art keeps no box for a gradient that does not spread by it.
#[test]
fn a_freeform_gradient_on_clipped_art_spreads_by_the_size_of_the_whole_art() {
    let whole = Rect::new(100.0, 100.0, 200.0, 200.0);
    let clip = Rect::new(100.0, 100.0, 150.0, 150.0);
    let art = filled_square(freeform());
    let mut stroked = art.clone();
    stroked.appearance = Appearance::basic(Paint::None, freeform(), 4.0).into();
    let twice = clip_group(40, Rect::new(100.0, 100.0, 180.0, 180.0), art.clone());
    let rounded = with(Node::group(NodeId(50), vec![Arc::new(art.clone())]), "stylize.roundCorners", json!({"radius": 10.0}));
    let style = vectorcraft_doc::CharStyle { size: 60.0, fill: Paint::None, ..Default::default() };
    let text = vectorcraft_doc::TextObject::point(Point::new(110.0, 145.0), "HHH", style);
    let layout = text.xf.transform_rect_bbox(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text).bounds);
    let mut word = Node::new(NodeId(60), NodeKind::Text(Box::new(text)));
    word.appearance = Appearance::basic(freeform(), Paint::None, 0.0).into();
    let moved = with(art.clone(), "distort.transform", json!({"moveH": 10.0}));
    let cases = [
        ("fill", art, whole),
        ("moved", moved, whole + craft_geom::Vec2::new(10.0, 0.0)),
        ("two clips", twice, whole),
        ("stroke", stroked, whole.inflate(2.0, 2.0)),
        ("group", rounded, whole),
        ("type", word, layout),
    ];
    for (what, art, want) in cases {
        for id in [EXTRUDE, ROTATE, crate::REVOLVE] {
            let fit = mesh_fit(&with(clip_group(10, clip, art.clone()), id, json!({})));
            assert!(fit.is_some_and(|fit| close(fit, want, 1e-6)), "{what} {id}: {fit:?}, not {want:?}");
        }
    }
    let grown = with(clip_group(10, clip, filled_square(freeform())), "path.offsetPath", json!({"offset": 5.0}));
    let made = three_d_meshes(&with(grown, EXTRUDE, json!({}))).unwrap();
    assert_eq!((made.len(), made[0].averaged, made[0].paint.is_none()), (1, true, true));
    let linear = mesh_fit(&with(clip_group(10, clip, filled_square(red_to_blue())), EXTRUDE, json!({})));
    assert!(linear.is_some_and(|fit| close(fit, clip, 1e-6)), "{linear:?}");
}

/// Where the pattern of `m` places its tiles; `None` for a mesh without a pattern.
fn mesh_tiles(m: &SolidMesh) -> Option<Affine> {
    match m.paint.as_ref()?.paint {
        Paint::Pattern { xf, .. } => Some(xf),
        _ => None,
    }
}

/// The square from (100, 100) to (200, 200), filled with `fill`.
fn filled_square(fill: Paint) -> Node {
    let mut n = rect(12, 100.0, 100.0, 200.0, 200.0, 0.0);
    n.appearance = Appearance::basic(fill, Paint::None, 0.0).into();
    n
}

/// Where the gradient that fills path `n` is placed on flat art, after the geometry effects of `n`.
fn flat_gradient(n: &Node) -> Option<GradientGeom> {
    let (path, _) = profile(n)?;
    let (path, carry) = crate::apply_geometry_carrying(&n.appearance.effects, &path, path.bounds()?, &GeomContext::of(n));
    let mut ap = Appearance { items: n.appearance.items.clone(), ..Default::default() };
    carry.apply(&mut ap);
    ap.pin_gradients(path.bounds()?);
    match ap.items.first()?.paint() {
        Paint::Gradient(g) => g.geom,
        _ => None,
    }
}

/// Every kind of gradient that has a place lies on the solid where it lies on the flat art with the
/// same effects.
#[test]
fn gradients_follow_the_effects_before_a_3d_effect_as_on_flat_art() {
    let turn = ("distort.transform", json!({"rotate": 30.0, "scaleH": 50.0}));
    let corners = ("distort.freeDistort", json!({"corners": [[0.1, 0.0], [0.9, 0.1], [1.5, 1.0], [0.0, 0.8]]}));
    let arc = ("warp.arc", json!({"bend": 40}));
    let lists = [vec![turn.clone()], vec![corners.clone()], vec![arc.clone()], vec![turn.clone(), arc], vec![corners, turn]];
    for kind in [GradientKind::Linear, GradientKind::Radial, GradientKind::Conic, GradientKind::Diamond] {
        for effects in &lists {
            let mut fill = red_to_blue();
            if let Paint::Gradient(g) = &mut fill {
                g.gradient.kind = kind;
            }
            let plain = filled_square(fill);
            let unmoved = flat_gradient(&plain);
            let flat = effects.iter().fold(plain, |n, (id, params)| with(n, id, params.clone()));
            let want = flat_gradient(&flat);
            assert!(want.is_some() && !same_place(want, unmoved), "{kind:?} {effects:?}: the effects move the gradient");
            for id in TYPES {
                let made = three_d_meshes(&with(flat.clone(), id, json!({}))).unwrap();
                assert!(!made.is_empty() && made.iter().all(|m| !m.averaged), "{kind:?} {effects:?} {id}");
                let placed = made[0].paint.as_ref().and_then(|p| if let Paint::Gradient(g) = &p.paint { g.geom } else { None });
                assert!(same_place(placed, want), "{kind:?} {effects:?} {id}: {placed:?}, not {want:?}");
            }
        }
    }
}

/// A gradient turned by a quarter on its object and by another on the group, or on the object and on
/// its fill, is turned by half.
#[test]
fn a_gradient_follows_the_effects_of_its_object_and_of_its_group_or_fill() {
    let quarter = json!({"rotate": 90.0});
    let half = GradientGeom { start: Point::new(200.0, 150.0), end: Point::new(100.0, 150.0), aspect: 1.0, focal: None };
    for id in TYPES {
        let turned = with(filled_square(red_to_blue()), "distort.transform", quarter.clone());
        let group = with(Node::group(NodeId(20), vec![Arc::new(turned.clone())]), "distort.transform", quarter.clone());
        let mut on_fill = turned;
        for item in &mut on_fill.appearance.items {
            if let AppearanceItem::Fill(f) = item {
                f.effects.extend([("distort.transform", quarter.clone()), (id, json!({}))].map(|(id, p)| crate::new_effect(id, &p).unwrap()));
            }
        }
        for (what, n) in [("group", with(group, id, json!({}))), ("fill", on_fill)] {
            let placed = mesh_gradient(&n);
            assert!(same_place(placed, Some(half)), "{id} {what}: {placed:?}");
        }
    }
}

/// Each copy a Transform effect makes keeps its own place for its gradient, and for its pattern under
/// Transform Patterns.
#[test]
fn the_copies_of_a_transform_effect_keep_their_own_gradients_and_patterns() {
    let copies = |fill: Paint, params: Value, id: &str| {
        let copied = with(filled_square(fill), "distort.transform", params);
        three_d_meshes(&with(copied, id, json!({}))).unwrap()
    };
    let tiles = || Paint::Pattern { pattern: "x".into(), xf: Affine::IDENTITY };
    for id in [EXTRUDE, INFLATE, ROTATE, crate::REVOLVE] {
        let made = copies(red_to_blue(), json!({"moveH": 150.0, "copies": 2}), id);
        let mut starts: Vec<f64> = made
            .iter()
            .filter_map(|m| match &m.paint.as_ref()?.paint {
                Paint::Gradient(g) => Some(g.geom?.start.x),
                _ => None,
            })
            .collect();
        starts.sort_by(f64::total_cmp);
        assert_eq!((made.len(), starts), (3, vec![100.0, 250.0, 400.0]), "{id}");
        let made = copies(tiles(), json!({"moveH": 150.0, "copies": 2, "patterns": true}), id);
        let mut moves: Vec<f64> = made.iter().filter_map(|m| Some(mesh_tiles(m)?.translation().x)).collect();
        moves.sort_by(f64::total_cmp);
        assert_eq!((made.len(), moves), (3, vec![0.0, 150.0, 300.0]), "{id}");
        // Tiles that stay where they are are the same for every copy: the copies are one solid.
        let made = copies(tiles(), json!({"moveH": 150.0, "copies": 2, "patterns": false}), id);
        assert_eq!((made.len(), mesh_tiles(&made[0]), made[0].averaged), (1, Some(Affine::IDENTITY), false), "{id}");
    }
}

/// Without room for the anchors of its copies, a shape under a 3D effect is alone and keeps the place of
/// its gradient. The square has 4 anchors and its two copies 8.
#[test]
fn copies_without_room_leave_a_3d_shape_its_own_gradient() {
    use vectorcraft_doc::live::{CopiesMade, with_copy_room, without_copies};
    let n = with(with(filled_square(red_to_blue()), "distort.transform", json!({"moveH": 150.0, "copies": 2})), EXTRUDE, json!({}));
    let starts = || {
        let made = three_d_meshes(&n).unwrap();
        let start = |m: &SolidMesh| match &m.paint.as_ref()?.paint {
            Paint::Gradient(g) => Some(g.geom?.start.x),
            _ => None,
        };
        let mut starts: Vec<Option<f64>> = made.iter().map(start).collect();
        starts.sort_by(|a, b| a.partial_cmp(b).unwrap());
        starts
    };
    let whole = vec![Some(100.0), Some(250.0), Some(400.0)];
    assert_eq!(with_copy_room(8, starts), (whole, CopiesMade { copied: true, cut: false }));
    assert_eq!(with_copy_room(7, starts), (vec![Some(100.0)], CopiesMade { copied: false, cut: true }));
    assert_eq!(without_copies(starts), vec![Some(100.0)]);
}

/// The copies of a shape in a gradient under a 3D effect are counted before they are made: without room
/// for any, only the outline of the first one is made, to tell whether it can be drawn.
#[test]
fn copies_of_a_3d_shape_without_room_are_not_made() {
    use crate::distort::COPIES_MADE;
    use vectorcraft_doc::live::with_copy_room;
    let n = with(with(filled_square(red_to_blue()), "distort.transform", json!({"moveH": 150.0, "copies": 20})), EXTRUDE, json!({}));
    let made = |room: usize| {
        COPIES_MADE.set(0);
        let (meshes, copies) = with_copy_room(room, || three_d_meshes(&n).unwrap().len());
        (meshes, copies.cut, COPIES_MADE.get())
    };
    let (meshes, cut, count) = made(80);
    assert!(meshes == 21 && !cut && count >= 20, "{meshes} meshes, {count} copies");
    // GUARDS: all the copies were made before their anchors were counted.
    assert_eq!(made(0), (1, true, 1));
}

/// Shapes whose copies don't fit together, and of which a later copy is too far off to draw, each keep
/// the copies that can be drawn, as they do without a limit.
#[test]
fn copies_too_far_off_stay_in_one_outline_with_little_room() {
    use vectorcraft_doc::live::{CopiesMade, with_copy_room};
    let step = [crate::new_effect("distort.transform", &json!({"scaleH": 1000.0, "copies": 4})).unwrap()];
    let copied = || {
        let square = |x: f64| {
            let path = shapes::rectangle(Rect::new(x, 0.0, x + 5.0e5, 10.0));
            Profile::new(path, FillRule::NonZero, vec![AppearanceItem::Fill(FillLayer::new(red_to_blue()))])
        };
        let mut shapes = vec![square(0.0), square(5.0e5)];
        carried::reshape(&step, &mut shapes, &GeomContext::default(), carried::Room { most: carried::MAX_APART, drawn: carried::Drawn::Every });
        shapes.iter().map(|s| s.path.anchor_count()).collect::<Vec<_>>()
    };
    let whole = copied();
    assert!(whole.len() == 2 && whole.iter().all(|anchors| *anchors > 4), "{whole:?}");
    let most = whole.iter().map(|anchors| anchors - 4).max().unwrap();
    assert_eq!(with_copy_room(most, copied), (whole, CopiesMade { copied: true, cut: false }));
}

/// The copies that are made apart and dropped, as a later one is too far off to draw, count toward what
/// all effects may make. When the copies in one outline don't fit in the rest, that is noted, so a
/// writer leaves out the copies of the object instead of writing some of them.
#[test]
fn copies_dropped_for_one_outline_count_as_made() {
    use vectorcraft_doc::live::{CopiesMade, with_copy_room_of};
    let step = [crate::new_effect("distort.transform", &json!({"scaleH": 1000.0, "copies": 4})).unwrap()];
    // The first three copies stay within reach, and the last does not.
    let copied = || {
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 5.0e5, 10.0));
        let mut shapes = vec![Profile::new(path, FillRule::NonZero, vec![AppearanceItem::Fill(FillLayer::new(red_to_blue()))])];
        carried::reshape(&step, &mut shapes, &GeomContext::default(), carried::Room { most: carried::MAX_APART, drawn: carried::Drawn::Every });
        shapes.iter().map(|s| s.path.anchor_count()).collect::<Vec<_>>()
    };
    // All effects may make copies of 32 anchors: three copies of 4 anchors, twice.
    assert_eq!(with_copy_room_of(100, 2, copied), (vec![16], CopiesMade { copied: true, cut: false }));
    // With 16 anchors, one more copy fits after the three that were dropped.
    assert_eq!(with_copy_room_of(100, 1, copied), (vec![8], CopiesMade { copied: true, cut: true }));
}

#[test]
fn a_rotated_diamond_within_reach_keeps_its_gradient_without_copy_room() {
    use crate::distort::{MAX_REACH, transform_affine, within_reach};
    use vectorcraft_doc::live::{CopiesMade, with_copy_room};

    let x = MAX_REACH - 150.0;
    let radius = 120.0;
    let points = [Point::new(x - radius, 0.0), Point::new(x, -radius), Point::new(x + radius, 0.0), Point::new(x, radius)];
    let path = PathData::new(vec![craft_geom::SubPath::polyline(&points, true)]);
    let step = crate::new_effect("distort.transform", &json!({"rotate": 45.0, "reference": 4, "copies": 1})).unwrap();
    let b = path.bounds().unwrap();
    let map = transform_affine(b, &crate::merged_params(&step.id, &step.params), 0);
    // The turned outline reaches radius / sqrt(2) to the right of center. The turned box reaches radius * sqrt(2).
    assert!(within_reach(b));
    assert!(within_reach(path.transformed(map).bounds().unwrap()));
    assert!(!within_reach(map.transform_rect_bbox(b)));

    let mut shapes = vec![Profile::new(path.clone(), FillRule::NonZero, vec![AppearanceItem::Fill(FillLayer::new(red_to_blue()))])];
    let (_, copies) = with_copy_room(0, || {
        carried::reshape(&[step], &mut shapes, &GeomContext::default(), carried::Room { most: carried::MAX_APART, drawn: carried::Drawn::Every })
    });
    assert_eq!(copies, CopiesMade { copied: false, cut: true });
    assert_eq!(shapes.len(), 1);
    assert_eq!(shapes[0].path, path);
    assert!(!shapes[0].adrift.takes(&red_to_blue()));
}

/// A paint whose place an effect leaves unknown is one color, and the mesh tells that it is: a
/// freeform gradient on copies in one outline, the copies of a Transform effect past the limit or under
/// Extrude & Bevel (Classic), and copies on the fill that carries the 3D effect.
#[test]
fn a_paint_that_an_effect_moves_out_of_reach_is_one_color() {
    let mut freeform = red_to_blue();
    if let Paint::Gradient(g) = &mut freeform {
        g.gradient.kind = GradientKind::Freeform;
    }
    let copies = |n: usize| json!({"moveH": 150.0, "copies": n});
    let on_object = |fill: Paint, params: Value, id: &str| with(with(filled_square(fill), "distort.transform", params), id, json!({}));
    let mut on_fill = filled_square(red_to_blue());
    for item in &mut on_fill.appearance.items {
        if let AppearanceItem::Fill(f) = item {
            f.effects.extend([("distort.transform", copies(1)), (ROTATE, json!({}))].map(|(id, p)| crate::new_effect(id, &p).unwrap()));
        }
    }
    for (what, n) in [
        ("freeform", on_object(freeform, copies(1), ROTATE)),
        ("past the limit", on_object(red_to_blue(), copies(carried::MAX_APART), ROTATE)),
        ("Classic", on_object(red_to_blue(), copies(1), CLASSIC_EXTRUDE)),
        ("fill", on_fill),
    ] {
        let made = three_d_meshes(&n).unwrap();
        assert_eq!((made.len(), made[0].color, made[0].averaged), (1, [0.5, 0.0, 0.5, 1.0], true), "{what}");
        assert!(made[0].paint.is_none(), "{what}");
    }
    // Classic Extrude & Bevel that is hidden or not on the object yet builds one shape too, so Map
    // Art numbers the surfaces it has once it is shown.
    let copied = with(filled_square(red_to_blue()), "distort.transform", copies(1));
    let (path, rule) = profile(&copied).unwrap();
    let shapes_for =
        |id: &str| solid_shapes(&copied, (path.clone(), rule), solid_paints(&copied), &copied.appearance.effects, (id, &json!({}))).len();
    assert_eq!((shapes_for(CLASSIC_EXTRUDE), shapes_for(EXTRUDE)), (1, 2));
    // At the limit each shape still has its gradient, and a solid color is never told of.
    let made = three_d_meshes(&on_object(red_to_blue(), copies(carried::MAX_APART - 1), ROTATE)).unwrap();
    assert_eq!((made.len(), made.iter().filter(|m| m.averaged || m.paint.is_none()).count()), (carried::MAX_APART, 0));
    let plain = three_d_meshes(&on_object(Paint::solid(Color::BLACK), copies(1), ROTATE)).unwrap();
    assert_eq!((plain.len(), plain[0].averaged), (1, false));
}

/// Copies whose solids together pass an object's faces stay one outline, as copies in a
/// solid color are, on an object, on a member of a group and in a clipping group: the art is not
/// refused, and its gradient is one color. Within the limit each copy is a solid of its own.
#[test]
fn overlapping_copies_past_the_face_limit_stay_one_solid() {
    let fx = (INFLATE, &json!({}));
    let faces = |shapes: &[Profile]| {
        let (parts, bounds) = solid_parts(shapes, union_bounds(shapes).unwrap());
        let p = crate::merged_params(INFLATE, &json!({}));
        let built: Result<Vec<_>, String> = built_solids(INFLATE, &p, &parts, bounds, MAX_OBJECT_FACES).collect();
        built.unwrap().into_iter().flatten().map(|f| f.len()).sum::<usize>()
    };
    let copied = |fill: Paint| with(filled_square(fill), "distort.transform", json!({"moveH": 10.0, "copies": 5}));
    let shapes_of = |n: &Node| {
        let (path, rule) = profile(n).unwrap();
        solid_shapes(n, (path, rule), solid_paints(n), &n.appearance.effects, fx)
    };
    let (apart, whole) = (shapes_of(&copied(red_to_blue())), shapes_of(&copied(Paint::solid(Color::BLACK))));
    assert_eq!((apart.len(), whole.len()), (6, 1));
    let (most, fewest) = (faces(&apart), faces(&whole));
    assert!(fewest < most, "{fewest} faces as one outline, {most} apart");
    let group = Node::group(NodeId(20), vec![Arc::new(copied(red_to_blue()))]);
    let clip = clip_group(21, Rect::new(0.0, 0.0, 400.0, 400.0), copied(red_to_blue()));
    for (what, art) in [("object", copied(red_to_blue())), ("group", group), ("clip", clip)] {
        let n = with(art, INFLATE, json!({}));
        let _limit = super::tests::FaceLimit::set(fewest.midpoint(most));
        assert_eq!(validate_solid(&n, INFLATE, &json!({})), Ok(()), "{what}");
        assert!(solid_art_in(None, &n).is_some(), "{what}");
        let made = three_d_meshes(&n).unwrap();
        assert_eq!((made.len(), made[0].color, made[0].averaged), (1, [0.5, 0.0, 0.5, 1.0], true), "{what}");
    }
    let _limit = super::tests::FaceLimit::set(most);
    let made = three_d_meshes(&with(copied(red_to_blue()), INFLATE, json!({}))).unwrap();
    assert_eq!(made.iter().filter(|m| m.paint.is_some()).count(), 6);
}

/// The copies of a Transform effect in a group are shapes of their own when they and the other
/// objects are no more than the most shapes an effect takes, and one outline past it. The other
/// objects are before or after the copied one, and the Transform is on the object or on its group.
#[test]
fn copies_in_a_group_count_with_the_objects_before_and_after_them() {
    let copied = |n: Node| with(n, "distort.transform", json!({"moveH": 150.0, "copies": 1}));
    let square = || filled_square(red_to_blue());
    for (what, art) in [("object", copied(square())), ("group", copied(plain_group(20, vec![square()])))] {
        for (others, want) in [(MAX_MEMBERS - 2, MAX_MEMBERS), (MAX_MEMBERS - 1, MAX_MEMBERS)] {
            for first in [true, false] {
                let mut art_and_others = vec![rect(1, 0.0, 0.0, 10.0, 10.0, 0.0); others];
                art_and_others.insert(if first { 0 } else { others }, art.clone());
                let shapes = members(&plain_group(90, art_and_others), "").unwrap();
                assert_eq!(shapes.len(), want, "{what} with {others} others, first: {first}");
                let apart = shapes.iter().any(|s| s.is_copy);
                assert_eq!(apart, others == MAX_MEMBERS - 2, "{what} with {others} others, first: {first}");
            }
        }
    }
}

/// The copies of a Transform effect inside a clipping path count beside the shape they copy, which
/// counts once: they are shapes of their own up to the most objects an effect takes, and one outline
/// past it. The Transform is on the object, on its group and on both.
#[test]
fn copies_in_a_clipping_path_count_beside_the_shape_they_copy() {
    let copied = |n: Node, way: &str| with(n, "distort.transform", json!({way: 150.0, "copies": 1}));
    let grouped = |n: Node| plain_group(20, vec![n]);
    let square = || filled_square(red_to_blue());
    let cases = [
        ("object", copied(square(), "moveH"), 2),
        ("group", copied(grouped(square()), "moveH"), 2),
        ("both", copied(grouped(copied(square(), "moveH")), "moveV"), 4),
    ];
    // Without a fill or stroke it leaves no piece, and counts as an object.
    let mut unpainted = square();
    unpainted.appearance = Appearance::default().into();
    for (what, art, shapes) in cases {
        for (others, want) in [(MAX_MEMBERS - shapes, shapes), (MAX_MEMBERS - shapes + 1, 1)] {
            let mut art = vec![art.clone()];
            art.resize(others + 1, unpainted.clone());
            let n = clip_group(10, Rect::new(0.0, 0.0, 400.0, 400.0), plain_group(90, art));
            let resolved = resolve_for(None, &n, "", None).unwrap();
            assert_eq!(members(&resolved, "").unwrap().len(), want, "{what} with {others} others");
        }
    }
}

/// A Transform effect with copies on a clipping group makes as many shapes for the canvas as for the
/// meshes, also when the meshes show the gradient or pattern in one color: a gradient on merged
/// copies inside the clipping path, and a pattern that moved with merged copies.
#[test]
fn copies_of_clipped_art_are_as_many_on_the_canvas_as_in_the_meshes() {
    let tiles = || Paint::Pattern { pattern: "x".into(), xf: Affine::IDENTITY };
    // More copies than are shapes of their own, so they are one outline.
    let merged = |n: Node, patterns: bool| with(n, "distort.transform", json!({"moveH": 1.0, "copies": carried::MAX_APART, "patterns": patterns}));
    let grouped = |n: Node| plain_group(20, vec![n]);
    let mut stroked = filled_square(Paint::None);
    stroked.appearance = Appearance::basic(Paint::None, red_to_blue(), 4.0).into();
    let along = along_the_stroke(stroked.clone());
    for (what, art, want, one_color) in [
        ("solid color", filled_square(Paint::solid(Color::BLACK)), 1, false),
        ("gradient", filled_square(red_to_blue()), 2, false),
        ("gradient of merged copies", merged(filled_square(red_to_blue()), false), 2, true),
        ("gradient of a group's merged copies", merged(grouped(filled_square(red_to_blue())), false), 2, true),
        ("gradient on a stroke", stroked, 2, false),
        ("gradient along a stroke", along, 2, false),
        ("contour gradient", filled_square(contour(20.0)), 2, false),
        ("contour gradient without a distance", filled_square(contour(-20.0)), 2, true),
        ("freeform gradient", filled_square(freeform()), 1, true),
        ("pattern that stays under merged copies", merged(filled_square(tiles()), false), 2, false),
        ("pattern of merged copies", merged(filled_square(tiles()), true), 2, true),
        ("pattern of a group's merged copies", merged(grouped(filled_square(tiles())), true), 2, true),
    ] {
        let clipped = clip_group(10, Rect::new(0.0, 0.0, 400.0, 400.0), art);
        let copied = with(clipped, "distort.transform", json!({"moveV": 150.0, "copies": 1, "patterns": true}));
        let n = plain_group(30, vec![copied]);
        let count = |resolved: std::borrow::Cow<Node>| members(&resolved, "").unwrap().len();
        let canvas = count(resolve(None, &n, "").unwrap());
        let meshes = count(source::resolve_placed(None, &n, "").unwrap());
        assert_eq!((canvas, meshes), (want, want), "{what}");
        let made = three_d_meshes(&with(n, ROTATE, json!({}))).unwrap();
        assert_eq!((made.len(), made.iter().filter(|m| m.averaged).count()), (want, if one_color { want } else { 0 }), "{what}");
    }
}

/// Copies that are one outline because one of them is too far off to draw take nothing from a
/// placement limit, also one that has no room for them as shapes of their own.
#[test]
fn copies_too_far_off_take_nothing_from_a_placement_limit() {
    let x = crate::distort::MAX_REACH - 300.0;
    let mut n = rect(12, x, 100.0, x + 100.0, 200.0, 0.0);
    n.appearance = Appearance::basic(red_to_blue(), Paint::None, 0.0).into();
    // The square ends 200 pt from the reach: the first copy ends 50 pt from it, the second past it.
    let n = with(n, "distort.transform", json!({"moveH": 150.0, "copies": carried::MAX_APART - 1}));
    let (path, rule) = profile(&n).unwrap();
    let mut left = 10;
    let made = vectorcraft_doc::live::with_placement_work(&mut left, || {
        let shapes = solid_shapes(&n, (path, rule), solid_paints(&n), &n.appearance.effects, (EXTRUDE, &json!({})));
        (shapes.len(), 0)
    });
    assert_eq!((made, left), (Some((1, 0)), 10));
}

/// Copies that are built as shapes of their own and then as one outline, past the faces or the
/// shapes of one object, take nothing from a placement limit. Those that stay apart take their count
/// from it once, although those of a clipping group are measured first.
#[test]
fn copies_built_again_as_one_outline_take_nothing_from_a_placement_limit() {
    const LIMIT: usize = 100;
    let fx = (INFLATE, &json!({}));
    let copied = with(filled_square(red_to_blue()), "distort.transform", json!({"moveH": 10.0, "copies": 5}));
    // The shapes `build` makes and what they leave of the limit.
    let made = |build: &dyn Fn() -> usize| {
        let mut left = LIMIT;
        let shapes = vectorcraft_doc::live::with_placement_work(&mut left, || (build(), 0)).map(|(shapes, _)| shapes);
        (shapes, left)
    };
    let (path, rule) = profile(&copied).unwrap();
    let object = || solid_shapes(&copied, (path.clone(), rule), solid_paints(&copied), &copied.appearance.effects, fx).len();
    let group = plain_group(20, vec![copied.clone()]);
    let group = || solid_members(&group, "", &[], fx).unwrap().len();
    let resolved = |n: &Node| members(&resolve_for(None, n, "", Some(fx)).unwrap(), "").unwrap().len();
    let clip = clip_group(21, Rect::new(0.0, 0.0, 400.0, 400.0), copied.clone());
    let copied_clip = with(with(clip.clone(), "distort.transform", json!({"moveV": 150.0, "copies": 1})), INFLATE, json!({}));
    let (clip, copied_clip) = (|| resolved(&clip), || resolved(&copied_clip));
    let ways: [(&str, &dyn Fn() -> usize); 4] = [("object", &object), ("group", &group), ("clip", &clip), ("copied clip", &copied_clip)];
    for (what, build) in ways {
        assert_eq!(made(build), (Some(6), LIMIT - 6), "{what}: apart");
        let _limit = super::tests::FaceLimit::set(1);
        assert_eq!(made(build), (Some(1), LIMIT), "{what}: past the faces");
    }
    // The copies are apart when they are met, and the objects after them pass the most shapes.
    let mut many = vec![copied.clone()];
    many.resize(MAX_MEMBERS, rect(1, 0.0, 0.0, 10.0, 10.0, 0.0));
    let many = plain_group(90, many);
    assert_eq!(made(&|| members(&many, "").unwrap().len()), (Some(MAX_MEMBERS), LIMIT), "past the shapes");
}

/// A gradient fill under another fill splits the copies only for Rotate, which draws every fill:
/// the solids of the other effects take the top one, a solid color here.
#[test]
fn copies_stay_one_solid_when_the_gradient_is_not_drawn() {
    let mut n = filled_square(red_to_blue());
    let over = filled_square(Paint::solid(Color::BLACK)).appearance.items.clone();
    n.appearance.items.extend(over);
    let n = with(n, "distort.transform", json!({"moveH": 10.0, "copies": 5}));
    // Rotate has a plane for each fill of the six squares.
    for (id, count) in [(EXTRUDE, 1), (INFLATE, 1), (crate::REVOLVE, 1), (ROTATE, 12)] {
        let made = three_d_meshes(&with(n.clone(), id, json!({}))).unwrap();
        assert_eq!((made.len(), made.iter().filter(|m| m.averaged).count()), (count, 0), "{id}");
    }
}

/// A subpath without anchors before the outline does not change what a Tweak after a Transform with
/// copies, which numbers the subpaths, does to the copies.
#[test]
fn an_empty_subpath_leaves_the_tweaked_copies_as_they_are() {
    let n = with(filled_square(red_to_blue()), "distort.transform", json!({"moveH": 150.0, "copies": 1}));
    let shapes_of = |n: &Node, path: &PathData| -> Vec<PathData> {
        let shapes = solid_shapes(n, (path.clone(), FillRule::NonZero), solid_paints(n), &n.appearance.effects, (EXTRUDE, &json!({})));
        shapes.into_iter().map(|s| s.path).collect()
    };
    let (path, _) = profile(&n).unwrap();
    let mut with_empty = path.clone();
    with_empty.subpaths.insert(0, craft_geom::SubPath::default());
    let still = shapes_of(&n, &path);
    let tweaked = with(n, "distort.tweak", json!({"h": 10.0, "v": 10.0}));
    let want = shapes_of(&tweaked, &path);
    assert!(want.len() == 2 && want != still, "the Tweak moves the anchors of both copies");
    assert_eq!(shapes_of(&tweaked, &with_empty), want);
}

/// The canvas draws the gradient of a turned square where the export places it.
#[test]
fn the_canvas_places_a_carried_gradient_where_the_export_does() {
    fn first(n: &Node) -> Option<GradientGeom> {
        let own = n.appearance.items.iter().find_map(|i| match i.paint() {
            Paint::Gradient(g) => g.geom,
            _ => None,
        });
        own.or_else(|| n.children()?.iter().find_map(|c| first(c)))
    }
    let n = with(with(filled_square(red_to_blue()), "distort.transform", json!({"rotate": 90.0})), ROTATE, front());
    let (drawn, exported) = (first(&solid_art_in(None, &n).unwrap()), mesh_gradient(&n));
    assert!(exported.is_some() && same_place(drawn, exported), "{drawn:?} {exported:?}");
}

/// The gradient of a type object fits the layout, not the outlines of the characters. A freeform
/// gradient spreads by the size of the layout before the type is turned on its characters, by the
/// size of the type path it paints, and takes one color on the characters of sheared type.
#[test]
fn a_gradient_on_type_fits_the_layout() {
    let style = vectorcraft_doc::CharStyle { size: 24.0, fill: Paint::None, ..Default::default() };
    let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(20.0, 60.0), "x", style);
    let bounds = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text).bounds;
    let layout = text.xf.transform_rect_bbox(bounds);
    let mut n = Node::new(NodeId(30), NodeKind::Text(Box::new(text.clone())));
    n.appearance = Appearance::basic(red_to_blue(), Paint::None, 0.0).into();
    assert_eq!(mesh_gradient(&with(n.clone(), EXTRUDE, json!({}))), fitted(layout));
    // Freeform, as the object's fill, as its stroke and as the characters' own fill.
    let freeform = freeform();
    let mut stroked = n.clone();
    n.appearance = Appearance::basic(freeform.clone(), Paint::None, 0.0).into();
    stroked.appearance = Appearance::basic(Paint::None, freeform.clone(), 0.5).into();
    let mut characters = text;
    for r in &mut characters.runs {
        r.style.fill = freeform.clone();
    }
    // An Outline Stroke before the 3D effect takes no stroke from the characters, whatever their
    // paint, so the meshes of type in a solid color and in a freeform gradient match.
    let [solid, gradient] = [Paint::solid(Color::BLACK), freeform.clone()].map(|fill| {
        let mut t = characters.clone();
        for r in &mut t.runs {
            (r.style.fill, r.style.stroke, r.style.stroke_width) = (fill.clone(), Paint::solid(Color::BLACK), 0.25);
        }
        let n = with(Node::new(NodeId(32), NodeKind::Text(Box::new(t))), "path.outlineStroke", json!({}));
        three_d_meshes(&with(n, ROTATE, json!({}))).unwrap()
    });
    // The freeform gradient spreads by the size of the outlines that an effect leaves.
    let outlines = gradient[0].paint.as_ref().unwrap();
    let (fit, drawn) = (outlines.fit.unwrap(), outlines.art_bounds().unwrap());
    assert!(close(fit, drawn, 0.05) && !close(fit, layout, 1.0), "{fit:?}, not {drawn:?}");
    assert!(!gradient[0].averaged && !solid[0].averaged);
    assert_eq!(gradient[0].mesh, solid[0].mesh);
    // So it does on the copies of a Transform effect that are solids of their own.
    let mut copied = n.clone();
    copied.appearance = Appearance::basic(freeform.clone(), red_to_blue(), 0.5).into();
    let copied = with(copied, "distort.transform", json!({"moveH": 50.0, "copies": 1}));
    let made = three_d_meshes(&with(copied, EXTRUDE, json!({}))).unwrap();
    assert_eq!((made.len(), made.iter().filter(|m| m.averaged || m.paint.is_none()).count()), (4, 0));
    let placed = |xf: Affine| {
        let mut t = characters.clone();
        t.xf = characters.xf * xf;
        Node::new(NodeId(31), NodeKind::Text(Box::new(t)))
    };
    // Turned an eighth and doubled: the box of the turned layout is larger than the doubled layout.
    let turn = Affine::rotate(std::f64::consts::FRAC_PI_4) * Affine::scale(2.0);
    let (upright, turned) = (placed(Affine::IDENTITY), placed(turn));
    let doubled = Rect::from_center_size(characters.xf * turn * bounds.center(), (2.0 * bounds.width(), 2.0 * bounds.height()));
    // Area type with a filled frame, which the solid takes its paint from.
    let mut area = characters.clone();
    area.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 40.0)) };
    let [area, linear] = [freeform, red_to_blue()].map(|fill| {
        let mut t = area.clone();
        t.type_path_paint = Some(Box::new(Appearance::basic(fill, Paint::None, 0.0)));
        Node::new(NodeId(33), NodeKind::Text(Box::new(t)))
    });
    let frame = Rect::new(20.0, 60.0, 110.0, 100.0);
    // Another gradient fits the frame as an effect leaves it, not the letters, whose sharp corners
    // reach past it, and a later move takes the gradient along from there.
    let offset = with(linear, "path.offsetPath", json!({"offset": 10.0}));
    let grown = mesh_fit(&with(offset.clone(), EXTRUDE, json!({})));
    assert!(grown.is_some_and(|fit| close(fit, frame.inflate(10.0, 10.0), 1e-3)), "{grown:?}");
    let moved = mesh_gradient(&with(with(offset, "distort.transform", json!({"moveH": 50.0})), EXTRUDE, json!({}))).unwrap();
    let want = fitted(frame.inflate(10.0, 10.0) + craft_geom::Vec2::new(50.0, 0.0)).unwrap();
    assert!(moved.start.distance(want.start) < 1e-3 && moved.end.distance(want.end) < 1e-3, "{moved:?}, not {want:?}");
    let cases = [
        ("fill", n, layout),
        ("stroke", stroked, layout.inflate(0.25, 0.25)),
        ("characters", upright, layout),
        ("turned characters", turned, doubled),
        ("frame", area, frame),
    ];
    for (what, n, want) in cases {
        for id in [EXTRUDE, ROTATE] {
            let fit = mesh_fit(&with(n.clone(), id, json!({})));
            assert!(fit.is_some_and(|fit| close(fit, want, 1e-6)), "{what} {id}: {fit:?}, not {want:?}");
        }
    }
    let sheared = with(placed(Affine::new([1.0, 0.0, 0.5, 1.0, 0.0, 0.0])), EXTRUDE, json!({}));
    let made = three_d_meshes(&sheared).unwrap();
    let [r, g, b, a] = made[0].color;
    assert!((r - 0.5).abs() < 0.01 && g < 0.01 && (b - 0.5).abs() < 0.01 && a == 1.0, "{:?}", made[0].color);
    assert!(made[0].paint.is_none() && made[0].averaged);
}

/// The points of a freeform gradient on a path spread by the size of the outline that the effects
/// before the 3D effect leave.
#[test]
fn a_freeform_gradient_spreads_by_the_outline_the_effects_leave() {
    let whole = Rect::new(100.0, 100.0, 200.0, 200.0);
    let diagonal = 100.0 * std::f64::consts::SQRT_2;
    for (what, effect, params, want) in [
        ("turned", "distort.transform", json!({"rotate": 45.0}), Rect::from_center_size(whole.center(), (diagonal, diagonal))),
        ("larger", "distort.transform", json!({"scaleH": 200.0}), Rect::new(50.0, 100.0, 250.0, 200.0)),
        ("offset", "path.offsetPath", json!({"offset": 10.0}), whole.inflate(10.0, 10.0)),
    ] {
        for id in [EXTRUDE, ROTATE] {
            let fit = mesh_fit(&with(with(filled_square(freeform()), effect, params.clone()), id, json!({})));
            assert!(fit.is_some_and(|fit| close(fit, want, 1e-3)), "{what} {id}: {fit:?}, not {want:?}");
        }
    }
}

/// Type in several runs without a paint of its own has no single box for the freeform gradient of one
/// of them once an effect reshapes it, so the gradient is one color.
#[test]
fn a_freeform_gradient_on_one_run_of_reshaped_type_is_one_color() {
    let style = vectorcraft_doc::CharStyle { size: 24.0, fill: freeform(), ..Default::default() };
    let word = |runs: usize| {
        let mut text = vectorcraft_doc::TextObject::point(Point::new(20.0, 60.0), "xx", style.clone());
        text.runs = vec![text.runs[0].clone(); runs];
        let turned = with(Node::new(NodeId(34), NodeKind::Text(Box::new(text))), "distort.transform", json!({"rotate": 30.0}));
        three_d_meshes(&with(turned, EXTRUDE, json!({}))).unwrap()
    };
    for (runs, one_color) in [(1, false), (2, true)] {
        let made = word(runs);
        assert!(!made.is_empty(), "{runs}");
        assert_eq!((made[0].averaged, made[0].paint.is_none()), (one_color, one_color), "{runs}");
    }
}

/// The outline of type with a painted type path is that of the path and the letters together, which is
/// not the box of the path that a freeform gradient paints, so the gradient is one color once an effect
/// reshapes the type.
#[test]
fn a_freeform_gradient_on_the_path_of_reshaped_type_is_one_color() {
    let mut text = area_type();
    text.type_path_paint = Some(Box::new(Appearance::basic(freeform(), Paint::None, 0.0)));
    let plain = Node::new(NodeId(33), NodeKind::Text(Box::new(text)));
    let offset = with(plain.clone(), "path.offsetPath", json!({"offset": 10.0}));
    let turned = with(plain.clone(), "distort.transform", json!({"rotate": 30.0}));
    for (what, n, one_color) in [("plain", plain, false), ("offset", offset, true), ("turned", turned, true)] {
        let made = three_d_meshes(&with(n, EXTRUDE, json!({}))).unwrap();
        assert_eq!((made[0].averaged, made[0].paint.is_none()), (one_color, one_color), "{what}");
    }
}

/// The projection of [`receding`] type.
const RECEDING: [f64; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.01, 0.0, 1.0];

/// Type `n` in perspective.
fn receding(mut n: Node) -> Node {
    n.extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment { projection: Some(RECEDING), ..Default::default() }));
    n
}

/// Type in perspective in a group with a 3D effect makes the solid of its outlines on its plane, also
/// after an effect of its own and in a clipping path, as those outlines in its place do. Type with a
/// 3D effect of its own in the group keeps its flat outlines.
#[test]
fn type_in_perspective_in_a_group_is_built_on_its_plane() {
    let style = vectorcraft_doc::CharStyle { size: 48.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let text = vectorcraft_doc::TextObject::point(Point::new(20.0, 60.0), "HH", style);
    let plain = Node::new(NodeId(35), NodeKind::Text(Box::new(text)));
    let wider = with(plain.clone(), "distort.transform", json!({"scaleH": 150.0}));
    let map = craft_geom::Homography::from_array(RECEDING).unwrap();
    // The outlines that a group builds its solids from.
    let built = |n: Node| {
        let made = members(&plain_group(36, vec![n]), "").unwrap();
        assert_eq!(made.len(), 1);
        made[0].path.bounds().unwrap()
    };
    let clip = Rect::new(0.0, 0.0, 45.0, 200.0);
    for (what, word) in [("plain", plain.clone()), ("wider", wider)] {
        let flat = members(&plain_group(37, vec![word.clone()]), "").unwrap().remove(0);
        let mut outlines = Node::path(NodeId(38), flat.path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let flat = bounds(&outlines);
        crate::reshape::project_leaves(&mut outlines, &map, None);
        let want = bounds(&outlines);
        assert!(!close(want, flat, 1.0), "{what}: the projection moves the type");
        let drawn = built(receding(word.clone()));
        assert!(close(drawn, want, 1e-6), "{what}: {drawn:?}, not {want:?}");
        // The faces are those of the outlines too.
        let faces = |n: Node| bounds(&solid_art_in(None, &with(plain_group(39, vec![n]), ROTATE, front())).unwrap());
        let (drawn, want) = (faces(receding(word.clone())), faces(outlines.clone()));
        assert!(close(drawn, want, 1e-6), "{what}: {drawn:?}, not {want:?}");
        let cut = |n: Node| bounds(&solid_art_in(None, &with(clip_group(40, clip, n), ROTATE, front())).unwrap());
        let (drawn, want) = (cut(receding(word)), cut(outlines));
        assert!(close(drawn, want, 1e-3), "{what}, cut: {drawn:?}, not {want:?}");
    }
    let own = |n: Node| built(with(n, EXTRUDE, json!({})));
    assert!(close(own(receding(plain.clone())), own(plain), 1e-9), "a 3D effect of its own");
}

/// A freeform gradient on type in perspective in a group spreads by the size of the outlines on the
/// plane, those of the whole type in a clipping path that cuts it. The solid of the type's own 3D
/// effect is flat, and its gradient is one color.
#[test]
fn a_freeform_gradient_on_type_in_perspective_spreads_on_its_plane() {
    let style = vectorcraft_doc::CharStyle { size: 48.0, fill: freeform(), ..Default::default() };
    let text = vectorcraft_doc::TextObject::point(Point::new(20.0, 60.0), "HH", style);
    let characters = receding(Node::new(NodeId(35), NodeKind::Text(Box::new(text))));
    let mut object = characters.clone();
    if let NodeKind::Text(t) = &mut object.kind {
        t.runs.iter_mut().for_each(|r| r.style.fill = Paint::None);
    }
    object.appearance = Appearance::basic(freeform(), Paint::None, 0.0).into();
    for (what, word) in [("characters", characters), ("object", object)] {
        let made = three_d_meshes(&with(plain_group(36, vec![word.clone()]), EXTRUDE, json!({}))).unwrap();
        let paint = made[0].paint.as_ref().unwrap_or_else(|| panic!("{what}: one color"));
        let (fit, drawn) = (paint.fit.unwrap(), paint.art_bounds().unwrap());
        assert!(close(fit, drawn, 0.05), "{what}: {fit:?}, not {drawn:?}");
        // The clipping path cuts the type in half.
        let half = Rect::new(0.0, 0.0, drawn.center().x, 200.0);
        let cut = mesh_fit(&with(clip_group(37, half, word.clone()), EXTRUDE, json!({})));
        assert!(cut.is_some_and(|cut| close(cut, fit, 1e-6)), "{what}, cut: {cut:?}, not {fit:?}");
        let alone = three_d_meshes(&with(word, EXTRUDE, json!({}))).unwrap();
        assert!(alone[0].averaged && alone[0].paint.is_none(), "{what} with its own 3D effect");
    }
}

fn area_type() -> vectorcraft_doc::TextObject {
    let style = vectorcraft_doc::CharStyle { size: 24.0, baseline_shift: 30.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let mut text = vectorcraft_doc::TextObject::point(Point::new(20.0, 60.0), "x", style);
    text.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 40.0)) };
    text
}

/// The gradient of a painted type path lies on each solid where flat art with the same effects places
/// it, although a raised letter reaches past the path: one fitted to the path fits it as the effects
/// leave it, and the effects that reshape the type move one with a place along with the box of the
/// whole type, each copy of a Transform effect on its own. So do the gradients of the type itself and
/// of its characters.
#[test]
fn the_gradient_of_a_type_path_lies_on_a_solid_as_on_flat_art() {
    let text = area_type();
    let type_with = |fill: Paint| {
        let type_path_paint = Some(Box::new(Appearance::basic(fill, Paint::None, 0.0)));
        Node::new(NodeId(33), NodeKind::Text(Box::new(vectorcraft_doc::TextObject { type_path_paint, ..text.clone() })))
    };
    let mut at_a_place = red_to_blue();
    if let Paint::Gradient(g) = &mut at_a_place {
        g.pin(Rect::new(30.0, 65.0, 90.0, 95.0));
    }
    let offset = ("path.offsetPath", json!({"offset": 10.0}));
    let turn = ("distort.transform", json!({"rotate": 30.0, "moveH": 50.0}));
    let copies = ("distort.transform", json!({"moveH": 150.0, "copies": 1}));
    let shift = ("distort.transform", json!({"moveH": 50.0}));
    let corners = ("distort.freeDistort", json!({"corners": [[0.1, 0.0], [0.9, 0.1], [1.5, 1.0], [0.0, 0.8]]}));
    let arc = ("warp.arc", json!({"bend": 40}));
    let after_offset = [
        vec![],
        vec![turn.clone()],
        vec![corners.clone()],
        vec![turn.clone(), arc.clone()],
        vec![shift, arc.clone()],
        vec![copies.clone(), corners.clone()],
        vec![copies.clone(), arc.clone()],
    ]
    .map(|list| (type_with(red_to_blue()), [vec![offset.clone()], list].concat()));
    let with_a_place = [
        vec![turn.clone()],
        vec![corners.clone()],
        vec![turn.clone(), arc.clone()],
        vec![offset.clone()],
        vec![offset.clone(), turn.clone()],
        vec![copies.clone(), offset.clone()],
        vec![copies.clone(), corners],
        vec![copies.clone(), arc.clone()],
        vec![copies.clone(), copies.clone(), arc.clone()],
    ]
    .map(|list| (type_with(at_a_place.clone()), list));
    let mut characters = vectorcraft_doc::TextObject { kind: vectorcraft_doc::TextKind::Point, ..text.clone() };
    let mut object = Node::new(NodeId(34), NodeKind::Text(Box::new(characters.clone())));
    object.appearance = Appearance::basic(red_to_blue(), Paint::None, 0.0).into();
    for run in &mut characters.runs {
        run.style.fill = red_to_blue();
    }
    let characters = Node::new(NodeId(35), NodeKind::Text(Box::new(characters)));
    let on_the_letters = [characters, object].into_iter().flat_map(|n| {
        let lists =
            [vec![offset.clone(), turn.clone()], vec![copies.clone()], vec![copies.clone(), offset.clone()], vec![copies.clone(), arc.clone()]];
        lists.map(|list| (n.clone(), list))
    });
    let sorted = |mut places: Vec<GradientGeom>| {
        places.sort_by(|a, b| a.start.x.total_cmp(&b.start.x));
        places
    };
    for (n, effects) in after_offset.into_iter().chain(with_a_place).chain(on_the_letters) {
        let n = effects.iter().fold(n, |n, (id, params)| with(n, id, params.clone()));
        let mut flat = vec![];
        crate::reshape::reshape(None, &n, None).unwrap().walk(&mut |c| {
            if let (Some(path), Some(Paint::Gradient(g))) = (c.path_data(), c.appearance.items.first().map(AppearanceItem::paint)) {
                let mut g = g.clone();
                g.pin(path.bounds().unwrap());
                flat.extend(g.geom);
            }
        });
        let n = with(n, EXTRUDE, json!({}));
        // Each face on the canvas shows its part of the gradient, not one of its own. The ramps that
        // shade the faces have other stops.
        let Paint::Gradient(own) = red_to_blue() else { panic!("a gradient") };
        let mut faces = vec![];
        solid_art_in(None, &n).unwrap().walk(&mut |c| {
            for item in &c.appearance.items {
                if let Paint::Gradient(g) = item.paint()
                    && g.gradient.stops == own.gradient.stops
                {
                    faces.push(g.geom);
                }
            }
        });
        assert!(!faces.is_empty(), "{effects:?}");
        let near = |a: &GradientGeom, b: &GradientGeom| a.start.distance(b.start) < 0.01 && a.end.distance(b.end) < 0.01;
        for face in &faces {
            assert!(face.is_some_and(|face| flat.iter().any(|f| near(&face, f))), "{effects:?}: a face shows {face:?}, not one of {flat:?}");
        }
        for f in &flat {
            assert!(faces.iter().flatten().any(|face| near(face, f)), "{effects:?}: no face shows {f:?}");
        }
        let made = three_d_meshes(&n).unwrap();
        let placed = made.iter().filter_map(|m| if let Paint::Gradient(g) = &m.paint.as_ref()?.paint { g.geom } else { None });
        let (placed, flat) = (sorted(placed.collect()), sorted(flat));
        assert!(!flat.is_empty() && placed.len() == flat.len(), "{effects:?}: {placed:?}, not {flat:?}");
        // A Warp effect fits its curves anew to the outlines it is given.
        for (p, f) in placed.iter().zip(&flat) {
            assert!(near(p, f), "{effects:?}: {placed:?}, not {flat:?}");
        }
    }
}

/// The gradient of a fill of type that has no 3D effect lies beside the solid of another fill where it
/// lies on the type without that fill, fitted to the layout and not to the outlines.
#[test]
fn a_flat_gradient_beside_a_solid_of_type_lies_as_on_flat_type() {
    let text = vectorcraft_doc::TextObject { kind: vectorcraft_doc::TextKind::Point, ..area_type() };
    let gradients = |art: &Node| {
        let Paint::Gradient(own) = red_to_blue() else { panic!("a gradient") };
        let mut out = vec![];
        art.walk(&mut |c| {
            for item in &c.appearance.items {
                if let Paint::Gradient(g) = item.paint()
                    && g.gradient.stops == own.gradient.stops
                {
                    out.push(g.geom);
                }
            }
        });
        out
    };
    let moves = [vec![], vec![("distort.transform", json!({"moveH": 50.0}))], vec![("path.offsetPath", json!({"offset": 10.0}))]];
    for (effects, id) in moves.iter().flat_map(|effects| [EXTRUDE, crate::REVOLVE].map(|id| (effects, id))) {
        let mut plain = Node::new(NodeId(41), NodeKind::Text(Box::new(text.clone())));
        plain.appearance = Appearance::basic(red_to_blue(), Paint::None, 0.0).into();
        let plain = effects.iter().fold(plain, |n, (id, params)| with(n, id, params.clone()));
        let flat = if effects.is_empty() { crate::outline_text(&plain) } else { crate::reshape::reshape(None, &plain, None) };
        let [Some(want)] = gradients(&flat.unwrap())[..] else { panic!("one placed gradient on flat type, {effects:?}") };

        let mut lifted = FillLayer::new(Paint::solid(Color::BLACK));
        lifted.effects.push(crate::new_effect(id, &json!({})).unwrap());
        let mut n = plain;
        n.appearance.items.push(AppearanceItem::Fill(lifted));
        let made = gradients(&art(&Document::new(100.0, 100.0), &n, id).unwrap());
        let [got] = made[..] else { panic!("{id} {effects:?}: {made:?}") };
        let near = got.is_some_and(|got| got.start.distance(want.start) < 0.01 && got.end.distance(want.end) < 0.01);
        assert!(near, "{id} {effects:?}: {got:?}, not {want:?}");
    }
}

/// The outline that the 3D effects build the solid of area type from has its painted frame after the
/// frame's own Offset Path or Transform, and the frame's gradient fits the box of that. The effect does
/// not reshape the letters, and a hidden one reshapes nothing.
#[test]
fn the_solid_of_type_takes_its_frame_after_the_frames_own_effects() {
    let type_with = |effect: Option<(&str, Value)>, visible: bool| {
        let mut paint = Appearance::basic(red_to_blue(), Paint::None, 0.0);
        paint.effects.extend(effect.map(|(id, p)| vectorcraft_doc::Effect { visible, ..crate::new_effect(id, &p).unwrap() }));
        let mut text = area_type();
        text.type_path_paint = Some(Box::new(paint));
        Node::new(NodeId(33), NodeKind::Text(Box::new(text)))
    };
    let plain = profile(&type_with(None, true)).unwrap().0;
    // The type of `area_type` is placed at (20, 60).
    let frame = Rect::new(20.0, 60.0, 110.0, 100.0);
    let cases = [
        ("path.offsetPath", json!({"offset": 10.0, "joins": "miter"}), frame.inflate(10.0, 10.0)),
        ("distort.transform", json!({"moveH": 200.0}), frame + Vec2::new(200.0, 0.0)),
    ];
    for (id, params, want) in cases {
        let n = type_with(Some((id, params.clone())), true);
        let shape = profile(&n).unwrap().0;
        assert_eq!(shape.subpaths.len(), plain.subpaths.len(), "{id}");
        let frames = shape.subpaths.iter().filter(|s| PathData::new(vec![(*s).clone()]).bounds().is_some_and(|b| close(b, want, 0.01))).count();
        assert_eq!(frames, 1, "{id}: the frame after its effect");
        let kept = plain.subpaths.iter().filter(|s| shape.subpaths.contains(s)).count();
        assert_eq!(kept, plain.subpaths.len() - 1, "{id}: the letter as it is");
        assert!(super::mesh_paint::type_frame(&n).and_then(|p| p.bounds()).is_some_and(|b| close(b, want, 0.01)), "{id}: the box of the gradient");
        assert_eq!(profile(&type_with(Some((id, params)), false)).unwrap().0, plain, "{id}, hidden");
    }
}

/// The group Warp reshapes the fitted frame left by the type's Offset Path.
#[test]
fn a_group_warp_refits_the_gradient_of_an_offset_type_frame() {
    let mut text = area_type();
    text.type_path_paint = Some(Box::new(Appearance::basic(red_to_blue(), Paint::None, 0.0)));
    let n = Node::new(NodeId(33), NodeKind::Text(Box::new(text)));
    let n = with(n, "path.offsetPath", json!({"offset": 2.0}));
    let frame_bounds = |art: &Node| {
        let mut frame = None;
        art.walk(&mut |c| {
            if matches!(c.appearance.items.first().map(AppearanceItem::paint), Some(Paint::Gradient(_))) {
                assert!(frame.is_none());
                frame = c.geometric_bounds();
            }
        });
        frame.unwrap()
    };
    let before = frame_bounds(&crate::reshape::reshape(None, &n, None).unwrap());
    let group = with(Node::group(NodeId(40), vec![Arc::new(n)]), "warp.arc", json!({"bend": 40}));
    let flat = crate::group::evaluate_container(None, &group).unwrap();
    let after = frame_bounds(&flat);
    assert!(!close(before, after, 0.01), "Warp left the frame at {before:?}");
    let want = fitted(after).unwrap();
    let matches_frame = |got: Option<GradientGeom>| {
        assert!(got.is_some_and(|g| g.start.distance(want.start) < 0.01 && g.end.distance(want.end) < 0.01), "{got:?}, expected {want:?}");
    };

    let solid = with(group, EXTRUDE, json!({}));
    matches_frame(mesh_gradient(&solid));
    let Paint::Gradient(frame) = red_to_blue() else { panic!("a gradient") };
    let mut faces = 0;
    solid_art_in(None, &solid).unwrap().walk(&mut |c| {
        for item in &c.appearance.items {
            if let Paint::Gradient(g) = item.paint()
                && g.gradient.stops == frame.gradient.stops
            {
                matches_frame(g.geom);
                faces += 1;
            }
        }
    });
    assert!(faces > 0);
}

/// Measuring the type path that a gradient fits makes no copies of it for a Transform effect that
/// leaves its copies in place: they would take from the room for the copies that are drawn.
#[test]
fn a_type_path_is_not_copied_to_measure_copies_left_in_place() {
    let (letters, frame) = (Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(20.0, 40.0, 80.0, 60.0));
    let fill = Appearance::basic(red_to_blue(), Paint::None, 0.0).items;
    let shape = Profile {
        fit: Some(frame),
        frame: Some(shapes::rectangle(frame)),
        is_type: true,
        ..Profile::new(shapes::rectangle(letters), FillRule::NonZero, fill)
    };
    let mut made = vec![shape];
    crate::distort::COPIES_MADE.with(|n| n.set(0));
    let copies = [crate::new_effect("distort.transform", &json!({"copies": 3})).unwrap()];
    carried::reshape(&copies, &mut made, &GeomContext::default(), Room { most: 0, drawn: carried::Drawn::Every });
    carried::pin_frames(&mut made);
    assert_eq!(crate::distort::COPIES_MADE.with(std::cell::Cell::get), 3, "the copies of the outline alone");
    let Some(Paint::Gradient(g)) = made[0].items.first().map(AppearanceItem::paint) else { panic!("no gradient") };
    assert!(same_place(g.geom, fitted(frame)), "{:?}", g.geom);
}

/// Offset Path leaves a fitted gradient unpinned when Transform puts its copies in one outline.
#[test]
fn a_type_path_gradient_stays_unpinned_on_copies_in_one_outline() {
    let (letters, frame) = (Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(20.0, 40.0, 80.0, 60.0));
    let fill = Appearance::basic(red_to_blue(), Paint::None, 0.0).items;
    let shape = Profile {
        fit: Some(frame),
        frame: Some(shapes::rectangle(frame)),
        is_type: true,
        ..Profile::new(shapes::rectangle(letters), FillRule::NonZero, fill)
    };
    let effects = [("path.offsetPath", json!({"offset": 10.0})), ("distort.transform", json!({"moveH": 150.0, "copies": 1}))];
    let effects = effects.map(|(id, params)| crate::new_effect(id, &params).unwrap());
    let mut made = vec![shape];
    carried::reshape(&effects, &mut made, &GeomContext::default(), Room { most: 0, drawn: carried::Drawn::Every });
    carried::pin_frames(&mut made);
    assert_eq!(made.len(), 1);
    assert!(made[0].path.bounds().unwrap().width() > 150.0);
    let Some(Paint::Gradient(g)) = made[0].items.first().map(AppearanceItem::paint) else { panic!("no gradient") };
    assert!(g.geom.is_none(), "{:?}", g.geom);
}

/// Offset Path can remove the type frame while leaving the letters.
#[test]
fn a_removed_type_frame_places_its_gradient_unless_copies_share_one_outline() {
    let (letters, frame) = (Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(20.0, 40.0, 80.0, 44.0));
    let fill = Appearance::basic(red_to_blue(), Paint::None, 0.0).items;
    let shape = Profile {
        fit: Some(frame),
        frame: Some(shapes::rectangle(frame)),
        is_type: true,
        ..Profile::new(shapes::rectangle(letters), FillRule::NonZero, fill)
    };
    let effects = [
        crate::new_effect("path.offsetPath", &json!({"offset": -5.0})).unwrap(),
        crate::new_effect("distort.transform", &json!({"moveH": 150.0, "copies": 1})).unwrap(),
    ];
    let room = Room { most: 0, drawn: carried::Drawn::Every };
    for (effects, want) in [(&effects[..1], fitted(frame)), (&effects[..], None)] {
        let mut made = vec![shape.clone()];
        carried::reshape(effects, &mut made, &GeomContext::default(), room);
        assert_eq!(made.len(), 1);
        assert!(made[0].frame.is_none());
        carried::pin_frames(&mut made);
        let Some(Paint::Gradient(g)) = made[0].items.first().map(AppearanceItem::paint) else { panic!("no gradient") };
        assert!(same_place(g.geom, want), "{:?}, expected {want:?}", g.geom);
    }
}

/// An effect left out past the budget leaves the gradient of a type path on that path for the faces too.
#[test]
fn a_skipped_effect_places_the_gradient_on_the_unchanged_type_frame() {
    let (letters, frame) = (Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(20.0, 40.0, 80.0, 60.0));
    let path = shapes::rectangle(letters);
    let frame_path = shapes::rectangle(frame);
    let fill = Appearance::basic(red_to_blue(), Paint::None, 0.0).items;
    let shape = Profile {
        fit: Some(frame),
        frame: Some(frame_path.clone()),
        is_type: true,
        // The share leaves room for the original anchors, but round joins add more.
        share: crate::geometry::Budget::EFFECTS.anchors / path.anchor_count(),
        ..Profile::new(path.clone(), FillRule::NonZero, fill)
    };
    let effects = [crate::new_effect("path.offsetPath", &json!({"offset": 10.0, "joins": "round"})).unwrap()];
    let mut made = vec![shape];
    carried::reshape(&effects, &mut made, &GeomContext::default(), Room { most: 0, drawn: carried::Drawn::Every });
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].path, path, "the budget skipped Offset Path");
    assert_eq!(made[0].frame.as_ref(), Some(&frame_path));
    assert!(!made[0].adrift.freeform());
    carried::pin_frames(&mut made);
    let Some(Paint::Gradient(g)) = made[0].items.first().map(AppearanceItem::paint) else { panic!("no gradient") };
    let want = fitted(frame);
    assert!(same_place(g.geom, want), "{:?}, expected {want:?}", g.geom);
}

/// The gradient of type's characters keeps its length on each copy that a Transform effect makes, and
/// a Warp effect after it bends each copy with a gradient of its own, not one across all of them.
#[test]
fn the_gradient_of_copied_type_stays_on_each_copy() {
    let style = vectorcraft_doc::CharStyle { size: 24.0, fill: red_to_blue(), ..Default::default() };
    let plain = Node::new(NodeId(36), NodeKind::Text(Box::new(vectorcraft_doc::TextObject::point(Point::new(20.0, 60.0), "x", style))));
    let letters = |n: &Node| {
        let mut out = vec![];
        n.walk(&mut |c| {
            if let (Some(path), Some(Paint::Gradient(g))) = (c.path_data(), c.appearance.items.first().map(AppearanceItem::paint))
                && let Some(geom) = g.geom
            {
                out.push((geom, path.bounds().unwrap()));
            }
        });
        out.sort_by(|a, b| a.0.start.x.total_cmp(&b.0.start.x));
        out
    };
    let [(own, _)] = letters(&crate::outline_text(&plain).unwrap())[..] else { panic!("one gradient on one letter") };
    let copied = with(plain, "distort.transform", json!({"moveH": 150.0, "copies": 1}));
    let made = letters(&crate::reshape::reshape(None, &copied, None).unwrap());
    let shift = craft_geom::Vec2::new(150.0, 0.0);
    let want = GradientGeom { start: own.start + shift, end: own.end + shift, ..own };
    assert_eq!(made.len(), 2);
    assert!(same_place(Some(made[0].0), Some(own)) && same_place(Some(made[1].0), Some(want)), "{made:?}, not {own:?} and {want:?}");
    let bent = crate::reshape::reshape(None, &with(copied, "warp.arc", json!({"bend": 40})), None).unwrap();
    let bent = letters(&bent);
    assert_eq!(bent.len(), 2);
    let fractions = |p: Point, b: Rect| ((p.x - b.x0) / b.width(), (p.y - b.y0) / b.height());
    for ((g, before), (h, after)) in made.into_iter().zip(bent) {
        assert_ne!(before, after);
        for (p, q) in [(g.start, h.start), (g.end, h.end)] {
            let ((x, y), (u, v)) = (fractions(p, before), fractions(q, after));
            assert!((x - u).abs() <= 1e-6 && (y - v).abs() <= 1e-6, "{p:?} in {before:?}, {q:?} in {after:?}");
        }
    }
}

#[test]
fn warp_gradients_follow_group_bounds_until_all_painted_outlines_are_marked() {
    let boxes = [Rect::new(0.0, 0.0, 20.0, 30.0), Rect::new(150.0, 0.0, 180.0, 30.0)];
    let warp = crate::new_effect("warp.arc", &json!({"bend": 40})).unwrap();
    let fractions = |p: Point, b: Rect| ((p.x - b.x0) / b.width(), (p.y - b.y0) / b.height());
    for both_marked in [false, true] {
        let children = boxes
            .into_iter()
            .enumerate()
            .map(|(i, b)| {
                let ap = Appearance::basic(red_to_blue(), Paint::None, 0.0);
                let mut path = Node::path(NodeId(37 + i as u64), shapes::rectangle(b), ap);
                path.appearance.pin_gradients(b);
                path.extras_mut().type_outlines = i == 0 || both_marked;
                Arc::new(path)
            })
            .collect();
        let mut art = Node::group(NodeId(39), children);
        art.extras_mut().type_outlines = true;
        crate::reshape::reshape_leaves(&mut art, &[&warp], std::slice::from_ref(&warp), crate::reshape::ArtOf::Object, None);

        let children = art.children().unwrap();
        assert_eq!(children.len(), boxes.len());
        let warped = [0, 1].map(|i| children[i].path_data().unwrap().bounds().unwrap());
        for (i, path) in children.iter().enumerate() {
            let Some(Paint::Gradient(g)) = path.appearance.items.first().map(AppearanceItem::paint) else { panic!("no gradient") };
            let (original, got) = (fitted(boxes[i]).unwrap(), g.geom.unwrap());
            assert!(original.start.distance(got.start) > 1e-9 || original.end.distance(got.end) > 1e-9, "{got:?} stayed in place");
            if both_marked {
                let want = fitted(warped[i]).unwrap();
                assert!(got.start.distance(want.start) < 1e-9 && got.end.distance(want.end) < 1e-9, "{got:?} on {:?}", warped[i]);
            } else {
                let (before, after) = (boxes[0].union(boxes[1]), warped[0].union(warped[1]));
                for (p, q) in [(original.start, got.start), (original.end, got.end)] {
                    let ((x, y), (u, v)) = (fractions(p, before), fractions(q, after));
                    assert!((x - u).abs() <= 1e-9 && (y - v).abs() <= 1e-9, "{p:?} in {before:?}, {q:?} in {after:?}");
                }
            }
        }
    }
}

/// Copies of converted type are marked as converted type, which Outline view draws hollow.
#[test]
fn transform_copies_preserve_converted_type_on_marked_outlines() {
    let transform = crate::new_effect("distort.transform", &json!({"moveH": 150.0, "copies": 1})).unwrap();
    for path_count in [1_u64, 2] {
        let children = (0..path_count)
            .map(|i| {
                let x = 30.0 * i as f64;
                let bounds = Rect::new(x, 0.0, x + 20.0, 30.0);
                let mut appearance = Appearance::basic(red_to_blue(), Paint::None, 0.0);
                appearance.pin_gradients(bounds);
                Arc::new(Node::path(NodeId(i + 1), shapes::rectangle(bounds), appearance))
            })
            .collect();
        let mut art = Node::group(NodeId(3), children);
        {
            let mut extras = art.extras_mut();
            extras.type_outlines = true;
            extras.converted_type = true;
        }
        crate::reshape::reshape_leaves(&mut art, &[&transform], std::slice::from_ref(&transform), crate::reshape::ArtOf::Object, None);

        let mut marked = 0;
        for child in art.children().unwrap() {
            child.walk(&mut |node| {
                if node.extras().type_outlines {
                    assert!(node.extras().converted_type, "group with {path_count} paths");
                    marked += 1;
                }
            });
        }
        assert_eq!(marked, 2, "group with {path_count} paths");
    }
}

/// Marking the letters of type for its copies clones no art that holds no type.
#[test]
fn marking_lone_letters_shares_art_without_type() {
    let plain = Arc::new(Node::group(NodeId(1), vec![Arc::new(rect(2, 0.0, 0.0, 20.0, 30.0, 0.0))]));
    let path = Node::path(NodeId(3), shapes::rectangle(Rect::new(30.0, 0.0, 50.0, 30.0)), Appearance::basic(red_to_blue(), Paint::None, 0.0));
    let mut outlines = Node::group(NodeId(4), vec![Arc::new(path)]);
    {
        let mut extras = outlines.extras_mut();
        extras.type_outlines = true;
        extras.converted_type = true;
    }
    let art = Node::group(NodeId(5), vec![Arc::clone(&plain), Arc::new(outlines)]);

    let marked = crate::reshape::mark_lone_letters(&art).unwrap();
    let children = marked.children().unwrap();
    assert!(Arc::ptr_eq(&plain, &children[0]));
    let path = &children[1].children().unwrap()[0];
    assert!(path.extras().type_outlines);
    assert!(path.extras().converted_type);
    assert!(crate::reshape::mark_lone_letters(&marked).is_none());
}

/// The gradient of a type path that an effect leaves nothing of keeps its last box, and moves from there.
#[test]
fn the_gradient_of_a_type_path_that_an_effect_removed_moves_with_the_letters() {
    let (letters, frame) = (Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(20.0, 40.0, 80.0, 44.0));
    let fill = Appearance::basic(red_to_blue(), Paint::None, 0.0).items;
    let shape = Profile {
        fit: Some(frame),
        frame: Some(shapes::rectangle(frame)),
        is_type: true,
        ..Profile::new(shapes::rectangle(letters), FillRule::NonZero, fill)
    };
    let effects = [("path.offsetPath", json!({"offset": -5.0})), ("distort.transform", json!({"moveH": 50.0}))];
    let effects = effects.map(|(id, params)| crate::new_effect(id, &params).unwrap());
    let mut made = vec![shape];
    let room = Room { most: 0, drawn: carried::Drawn::Every };
    carried::reshape(&effects, &mut made, &GeomContext::default(), room);
    assert_eq!((made.len(), made[0].path.bounds()), (1, Some(Rect::new(55.0, 5.0, 145.0, 95.0))));
    let Some(Paint::Gradient(g)) = made[0].items.first().map(AppearanceItem::paint) else { panic!("no gradient") };
    assert!(same_place(g.geom, fitted(frame + craft_geom::Vec2::new(50.0, 0.0))), "{:?}", g.geom);
}

/// The original shapes of a Shaper group make no solid, hidden or not, when the group holds art that
/// is resolved first or lies in a clipping group, and the face it draws makes one.
#[test]
fn a_resolved_shaper_group_builds_from_what_it_draws() {
    let d = document();
    let shaper = |shown: bool, members: Vec<Node>| {
        let mut originals = Node::group(NodeId(81), vec![Arc::new(rect(82, 0.0, 0.0, 50.0, 50.0, 0.0))]);
        originals.visible = shown;
        let mut g = Node::group(NodeId(80), std::iter::once(originals).chain(members).map(Arc::new).collect());
        g.extras_mut().shaper = Some(Box::default());
        g
    };
    let face = || rect(83, 100.0, 100.0, 150.0, 150.0, 0.0);
    let clipped = || clip_group(84, Rect::new(200.0, 100.0, 250.0, 150.0), rect(86, 200.0, 100.0, 300.0, 150.0, 0.0));
    for shown in [true, false] {
        let resolving = || shaper(shown, vec![face(), clipped()]);
        let in_clip = clip_group(90, Rect::new(0.0, 0.0, 120.0, 200.0), shaper(shown, vec![face()]));
        for (case, n, want) in [
            ("alone", resolving(), Rect::new(100.0, 100.0, 250.0, 150.0)),
            ("in a group", Node::group(NodeId(91), vec![Arc::new(resolving())]), Rect::new(100.0, 100.0, 250.0, 150.0)),
            ("in a clipping group", in_clip, Rect::new(100.0, 100.0, 120.0, 150.0)),
        ] {
            let got = union_bounds(&members(&resolve(Some(&d), &n, "").unwrap(), "").unwrap()).unwrap();
            assert!(close(got, want, 0.01), "{case}, originals shown: {shown}: {got:?}");
        }
    }
}

/// A clipping group: `art` inside a rectangular clipping path covering `clip`.
fn clip_group(id: u64, clip: Rect, art: Node) -> Node {
    Node::new(NodeId(id), NodeKind::Group { children: vec![Arc::new(clipping_path(id + 1, clip)), Arc::new(art)], clip: true })
}

/// Twenty bars side by side in one path, each across the whole of a square of 80 pt: upright ones or
/// lying ones. A path of each together has 20 × 20 crossings of bars, each of four pairs of sides.
fn bars(id: u64, upright: bool) -> Node {
    let bar = |i: i32| {
        let (from, to) = (f64::from(i) * 4.0 + 1.0, f64::from(i) * 4.0 + 3.0);
        let r = if upright { Rect::new(from, 0.0, to, 80.0) } else { Rect::new(0.0, from, 80.0, to) };
        shapes::rectangle(r).subpaths
    };
    let path = PathData::new((0..20).flat_map(bar).collect());
    Node::path(NodeId(id), path, Appearance::basic(Paint::solid(Color::rgb(0.2, 0.5, 0.8)), Paint::None, 0.0))
}

/// The steps that the pairs of sides in the crossings of upright and lying [`bars`] count as.
const CROSSINGS: u64 = 20 * 20 * 4 * 64;

/// What `build` gives, and the steps of 3D geometry it counts.
fn counted<T>(build: impl FnOnce() -> T) -> (T, u64) {
    let before = vectorcraft_three_d::geometry_work();
    let built = build();
    (built, vectorcraft_three_d::geometry_work() - before)
}

/// Cutting a clipping group's art to its clipping path counts the sides that may cross, before the
/// cut: art and a clipping path of many segments take more steps than plain ones, and art whose cut
/// takes more than are left is refused.
#[test]
fn a_clipping_group_counts_the_cuts_of_its_art_before_they_are_made() {
    let d = document();
    let group = |clip: Node| Node::new(NodeId(10), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(bars(12, false))], clip: true });
    let grid = group(bars(11, true));
    let (cut, steps) = counted(|| resolve(Some(&d), &grid, "Extrude").map(Cow::into_owned));
    assert!(cut.is_ok());
    assert!(steps >= CROSSINGS, "{steps}");
    let few = counted(|| resolve(Some(&d), &group(clipping_path(11, Rect::new(-1.0, -1.0, 81.0, 81.0))), "Extrude").is_ok());
    assert!(few.0 && few.1 < steps / 4, "a plain clipping path: {} of {steps}", few.1);
    let limited = vectorcraft_three_d::within_geometry_work(CROSSINGS - 1, || resolve(Some(&d), &grid, "Extrude").map(Cow::into_owned));
    assert!(limited.is_err_and(|e| e.contains("too many objects")));
}

/// A clipping path of several shapes counts their union before it is made, and an image cut to a
/// clipping path counts the cut.
#[test]
fn a_clipping_path_counts_the_union_of_its_shapes_and_the_cut_of_an_image() {
    let mask = Node::group(NodeId(11), vec![Arc::new(bars(13, true)), Arc::new(bars(14, false))]);
    let (outline, steps) = counted(|| crate::clip_outline(&mask));
    assert!(outline.is_some());
    assert!(steps >= CROSSINGS, "{steps}");
    // Past the limit the shapes are not united: every bar keeps its own outline.
    let (kept, _) = vectorcraft_three_d::within_geometry_work(1, || crate::clip_outline(&mask)).unwrap();
    assert_eq!(PathData::from_bezpath(&kept).subpaths.len(), 40);

    // An image outside a clipping path's shape, within its bounds, is cut to find that.
    let corner = PathData::single(craft_geom::SubPath::polyline(&[Point::new(-60.0, -60.0), Point::new(60.0, -60.0), Point::new(-60.0, 60.0)], true));
    let mut clip = clipping_path(16, Rect::ZERO);
    if let NodeKind::Path { path, .. } = &mut clip.kind {
        *path = corner;
    }
    let mut photo = image(17);
    if let NodeKind::Image(i) = &mut photo.kind {
        i.xf = Affine::translate((45.0, 45.0));
    }
    let art = |children: Vec<Node>| Node::new(NodeId(10), NodeKind::Group { children: children.into_iter().map(Arc::new).collect(), clip: true });
    let shape = rect(12, -50.0, -50.0, -40.0, -40.0, 0.0);
    let with_image = art(vec![clip.clone(), photo, shape.clone()]);
    let without = art(vec![clip, shape]);
    let d = document();
    let ((image_left_out, more), (plain, fewer)) =
        (counted(|| resolve(Some(&d), &with_image, "Extrude").is_ok()), counted(|| resolve(Some(&d), &without, "Extrude").is_ok()));
    assert!(image_left_out && plain);
    // The image counts as an object listed and one cut, 32 steps each; its frame and the clipping
    // path have seven segments of 8 steps, and each has its own corners as pairs of 64.
    assert!(more >= fewer + 2 * 32 + 7 * 8 + 7 * 64, "{more} {fewer}");
}

/// The copies of a repeat, and the art of a symbol instance with its opacity masks, count their
/// anchors.
#[test]
fn copies_of_art_count_their_anchors() {
    let mut d = document();
    d.symbols.push(Symbol { dynamic: false, name: "Bars".into(), art: Arc::new(bars(0, true)) });
    let (placed, steps) = counted(|| resolve(Some(&d), &instance(30, "Bars", Affine::IDENTITY), "Extrude").is_ok());
    assert!(placed && steps >= 80 * 16, "{steps}");
    // The art of a linked opacity mask, and of a linked mask on that art, is placed with the symbol's.
    // An unlinked mask's art is shared and counts nothing.
    let mut masked = |name: &str, linked: bool| {
        let mask = |art: Node| {
            let mut m = vectorcraft_doc::OpacityMask::new(art, true);
            m.linked = linked;
            Some(Box::new(m))
        };
        let (mut art, mut inner) = (bars(0, true), bars(0, false));
        inner.extras_mut().mask = mask(bars(0, true));
        art.extras_mut().mask = mask(inner);
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        counted(|| resolve(Some(&d), &instance(31, name, Affine::IDENTITY), "Extrude").is_ok())
    };
    let (placed, linked) = masked("Linked", true);
    assert!(placed && linked >= steps + 2 * 80 * 16, "{linked} {steps}");
    assert_eq!(masked("Unlinked", false), (true, steps));
    let n = repeat(RepeatSpec::grid(vec![Arc::new(bars(21, true))], 10.0, 10.0));
    let (resolved, steps) = counted(|| resolve(Some(&d), &n, "Extrude").map(Cow::into_owned));
    let mut copies = 0u64;
    resolved.unwrap().walk(&mut |c| copies += u64::from(c.path_data().is_some()));
    assert!(copies >= 2, "{copies}");
    // Eighty anchors each, of 16 steps.
    assert!(steps >= copies * 80 * 16, "{steps} for {copies} copies");
    // Each copy of a repeat holds the art of an unlinked mask too.
    let mut source = bars(21, true);
    let mut mask = vectorcraft_doc::OpacityMask::new(bars(22, false), true);
    mask.linked = false;
    source.extras_mut().mask = Some(Box::new(mask));
    let n = repeat(RepeatSpec::grid(vec![Arc::new(source)], 10.0, 10.0));
    let (resolved, masked) = counted(|| resolve(Some(&d), &n, "Extrude").is_ok());
    assert!(resolved && masked >= 2 * copies * 80 * 16, "{masked} for {copies} masked copies, {steps} without masks");
}

/// A gradient path that crosses a symbol's 9-slice guides is placed once in each cell, and the art of
/// a linked opacity mask is placed with each copy: every copy counts its anchors. The copies share an
/// unlinked mask's art, which counts nothing.
#[test]
fn the_copies_in_9_slice_cells_count_the_anchors_of_their_masks() {
    let mut d = document();
    let mut sliced = |name: &str, linked: bool| {
        let mut art = bars(0, true);
        art.appearance = Appearance::basic(gradient(), Paint::None, 0.0).into();
        let mut mask = vectorcraft_doc::OpacityMask::new(bars(0, false), true);
        mask.linked = linked;
        art.extras_mut().mask = Some(Box::new(mask));
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        d.set_symbol_nine_slice(name, Some(vectorcraft_doc::SymbolNineSlice::default()));
        counted(|| resolve(Some(&d), &instance(31, name, Affine::scale(2.0)), "Extrude").is_ok())
    };
    let ((placed, linked), (shared, unlinked)) = (sliced("Linked", true), sliced("Unlinked", false));
    assert!(placed && shared);
    // Nine cells, with the 80 anchors of the mask in each, of 16 steps.
    assert_eq!(linked - unlinked, 9 * 80 * 16, "{linked} {unlinked}");
}

/// The copies a Transform effect makes before a 3D effect count their anchors, whether they are one
/// outline or, painted with a gradient, a shape each. Past the steps left no copies are made.
#[test]
fn the_copies_before_a_3d_effect_count_their_anchors() {
    let copies = [crate::new_effect("distort.transform", &json!({"moveH": 100.0, "copies": 2})).unwrap()];
    let shapes = |paint: Paint| {
        let mut n = bars(20, true);
        n.appearance = Appearance::basic(paint, Paint::None, 0.0).into();
        let path = n.path_data().unwrap().clone();
        let shapes = solid_shapes(&n, (path, FillRule::NonZero), n.appearance.items.to_vec(), &copies, (crate::REVOLVE, &json!({})));
        shapes.iter().map(|s| s.path.anchor_count()).collect::<Vec<_>>()
    };
    // Eighty anchors each, of 16 steps.
    let ((apart, steps), (one, outline)) = (counted(|| shapes(red_to_blue())), counted(|| shapes(Paint::solid(Color::BLACK))));
    assert_eq!((apart, one), (vec![80; 3], vec![3 * 80]));
    assert!(steps >= 3 * 80 * 16 && outline >= 3 * 80 * 16, "{steps} {outline}");
    let limited = vectorcraft_three_d::within_geometry_work(3 * 80 * 16 - 1, || shapes(red_to_blue()));
    assert_eq!(limited, [80]);
}

/// The whole art that the gradient of a cut piece follows counts its steps before an effect moves it with
/// the piece. Past the steps left the gradient has no place.
#[test]
fn the_whole_art_of_a_cut_piece_counts_its_anchors_when_it_moves() {
    let moved = [crate::new_effect("distort.transform", &json!({"moveH": 100.0})).unwrap()];
    let whole = |art: Option<Node>| {
        let mut n = rect(1, 0.0, 0.0, 10.0, 10.0, 0.0);
        n.extras_mut().gradient_art = art.map(Arc::new);
        let path = n.path_data().unwrap().clone();
        let mut shapes = vec![carried::profile_of(&n, path, FillRule::NonZero, n.appearance.items.to_vec())];
        carried::reshape(&moved, &mut shapes, &GeomContext::of(&n), carried::Room { most: 0, drawn: carried::Drawn::Every });
        shapes[0].whole.as_ref().and_then(|w| w.geometric_bounds()).map(|b| b.x0)
    };
    let ((none, piece), (at, all)) = (counted(|| whole(None)), counted(|| whole(Some(bars(20, true)))));
    assert_eq!((none, at), (None, Some(101.0)));
    // The art is one object of 32 steps, with eighty anchors of 16.
    assert_eq!(all - piece, 32 + 80 * 16);
    assert_eq!(vectorcraft_three_d::within_geometry_work(all - 1, || whole(Some(bars(20, true)))), None);
}

/// A Warp measured with the strokes takes them as the Transform effects before it leave them, before a 3D
/// effect as on flat art: scaled with Scale Strokes & Effects on, for each copy that is a shape of its own
/// too, and as they were with it off. The Warp of a group measures no strokes.
#[test]
fn a_warp_measures_the_strokes_that_transforms_before_it_scaled() {
    let effect = |id: &str, params: Value| crate::new_effect(id, &params).unwrap();
    let scale = |strokes: bool, copies: u32| effect("distort.transform", json!({"scaleH": 200, "scaleV": 200, "strokes": strokes, "copies": copies}));
    let warp = |measured: bool| effect("warp.arc", json!({"bend": 50, "version": 1, "strokeBounds": measured}));
    let (small, large) = (Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(-50.0, -50.0, 150.0, 150.0));
    let path = shapes::rectangle(small);
    let bent = |of: Rect, measured: Rect| crate::apply_geometry(&[warp(false)], &shapes::rectangle(of), measured).bounds().unwrap();
    let near = |got: Rect, want: Rect, what: &str| {
        let off = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1].into_iter().fold(0.0, |far: f64, d| far.max(d.abs()));
        assert!(off < 1e-6, "{what}: {got:?}, want {want:?}");
    };
    let look = || Appearance::basic(red_to_blue(), Paint::solid(Color::BLACK), 20.0);
    let object = |effects: Vec<crate::Effect>| Node::path(NodeId(1), path.clone(), Appearance { effects, ..look() });

    for (strokes, reach) in [(true, 20.0), (false, 10.0)] {
        let want = bent(large, large.inflate(reach, reach));
        let n = object(vec![scale(strokes, 0), warp(true)]);
        let items = n.appearance.items.to_vec();
        let shapes = solid_shapes(&n, (path.clone(), FillRule::NonZero), items.clone(), &n.appearance.effects, (EXTRUDE, &json!({})));
        assert_eq!(shapes.len(), 1);
        near(shapes[0].path.bounds().unwrap(), want, &format!("before Extrude, scaled strokes: {strokes}"));
        let flat = crate::apply_geometry_with(&n.appearance.effects, &path, small, &GeomContext::of(&n));
        near(flat.bounds().unwrap(), want, &format!("flat, scaled strokes: {strokes}"));

        // The Warp on the stroke itself, after the object's Transform.
        let n = object(vec![scale(strokes, 0)]);
        let own = own_shape(&n, path.clone(), FillRule::NonZero, items).unwrap();
        let stroke = n.appearance.items.iter().find(|i| !i.is_fill()).unwrap();
        let shape = own.item(stroke, stroke, &[warp(true)]).unwrap();
        near(shape.path.bounds().unwrap(), want, &format!("on the stroke, scaled strokes: {strokes}"));

        let n = object(vec![scale(strokes, 1), warp(true)]);
        let mut made = vec![Profile::new(path.clone(), FillRule::NonZero, look().items)];
        let room = carried::Room { most: carried::MAX_APART, drawn: carried::Drawn::Every };
        carried::reshape(&n.appearance.effects, &mut made, &GeomContext::of(&n), room);
        let [copy, original] = made.as_slice() else { panic!("{} shapes", made.len()) };
        near(copy.path.bounds().unwrap(), bent(large, large.inflate(reach, reach)), &format!("the copy, scaled strokes: {strokes}"));
        near(original.path.bounds().unwrap(), bent(small, large.inflate(reach, reach)), &format!("the original, scaled strokes: {strokes}"));
    }

    // A Transform that flattens the path leaves its strokes no width, unless it leaves the path alone.
    for (objects, want) in [(true, 0.0), (false, 1.0)] {
        let options = crate::distort::TransformOptions { objects, patterns: false, strokes: true, copies_above: false };
        assert_eq!(crate::geometry::stroke_scale(Affine::scale_non_uniform(1.0, 0.0), options), want, "Transform Objects: {objects}");
    }

    let mut group = Node::group(NodeId(2), vec![Arc::new(object(vec![]))]);
    group.appearance = Appearance { effects: vec![warp(true)], ..look() }.into();
    let nested = Node::group(NodeId(3), vec![Arc::new(group.clone())]);
    for (what, n) in [("a group", &group), ("a group in a group", &nested)] {
        let shapes = solid_members(n, "Extrude", &n.appearance.effects, (EXTRUDE, &json!({}))).unwrap();
        assert_eq!(shapes.len(), 1, "{what}");
        near(shapes[0].path.bounds().unwrap(), bent(small, small), what);
        let mut turned = members(n, "Revolve").unwrap();
        reshape_members(n, &n.appearance.effects, &mut turned);
        assert_eq!(turned.len(), 1, "{what}, before Revolve");
        near(turned[0].path.bounds().unwrap(), bent(small, small), &format!("{what}, before Revolve"));
    }
}

/// A Warp with `strokeBounds` after a 3D effect measures the seam strokes of the faces of an object or
/// group with the id 0 as those of the same one with an id, also in copies that carry a shadow.
#[test]
fn a_warp_measures_the_seams_of_a_solid_with_the_id_0() {
    let copies = [("stylize.dropShadow", json!({})), ("distort.transform", json!({"moveV": 300, "copies": 1}))];
    for id in [EXTRUDE, crate::REVOLVE] {
        for (what, grouped, copied) in [("a path", false, false), ("a group", true, false), ("copies", false, true), ("group copies", true, true)] {
            let warped = |own: u64, member: u64, measured: bool| {
                let shape = rect(if grouped { member } else { own }, 0.0, 0.0, 100.0, 60.0, 0.0);
                let mut n = with(if grouped { plain_group(own, vec![shape]) } else { shape }, id, json!({}));
                for (effect, params) in copies.iter().filter(|_| copied) {
                    n = with(n, effect, params.clone());
                }
                let n = with(n, "warp.arc", json!({"bend": 50, "version": 1, "strokeBounds": measured}));
                let solids = art(&document(), &n, id).unwrap();
                crate::evaluate_container(None, &solids).unwrap().geometric_bounds().unwrap()
            };
            let with_seams = warped(7, 8, true);
            assert_eq!(warped(0, 0, true), with_seams, "{id}: {what}");
            assert_ne!(warped(7, 8, false), with_seams, "{id}: {what}, without the seams");
        }
    }
}

/// The type path that a gradient fits counts its anchors when an effect reshapes it, those read and those
/// made, and once for the shape itself and each copy that a Transform effect makes of it.
#[test]
fn the_type_path_that_a_gradient_fits_counts_its_anchors() {
    let steps_of = |params: Value, frame: Option<PathData>| {
        let effects = [crate::new_effect("distort.transform", &params).unwrap()];
        let fill = Appearance::basic(red_to_blue(), Paint::None, 0.0).items;
        let fit = frame.as_ref().and_then(PathData::bounds);
        let letters = shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 80.0));
        let mut made = vec![Profile { fit, frame, ..Profile::new(letters, FillRule::NonZero, fill) }];
        let room = carried::Room { most: carried::MAX_APART, drawn: carried::Drawn::Every };
        let ((), steps) = counted(|| {
            carried::reshape(&effects, &mut made, &GeomContext::default(), room);
        });
        (made.len(), steps)
    };
    let frame = bars(20, true).path_data().cloned();
    // Eighty anchors, of 16 steps each time.
    for (params, shapes, times) in [(json!({"moveH": 50.0}), 1, 2), (json!({"moveH": 100.0, "copies": 2}), 3, 3)] {
        let ((plain, without), (framed, with)) = (steps_of(params.clone(), None), steps_of(params, frame.clone()));
        assert_eq!((plain, framed), (shapes, shapes));
        assert_eq!(with - without, times * 80 * 16, "{shapes} shapes");
    }
    // The copies of the path share the two million anchors of geometry effects with the letters: past them
    // the copies are one shape.
    let squares = (0..8000).flat_map(|i| shapes::rectangle(Rect::new(f64::from(i) * 2.0, 0.0, f64::from(i) * 2.0 + 1.0, 1.0)).subpaths);
    let large = PathData::new(squares.collect());
    let copies = json!({"moveH": 10.0, "copies": 62});
    assert_eq!(steps_of(copies.clone(), None).0, 63);
    assert_eq!(steps_of(copies, Some(large)).0, 1);
}

/// A gradient mesh counts the quads its patches are cut into before they are cut, however few pieces
/// they make, and is refused when they are more than are left.
#[test]
fn a_gradient_mesh_counts_its_quads_before_its_pieces_are_made() {
    let d = document();
    let plain = mesh(20, 1, 2, |_| 0.5);
    // Two patches of 8 × 8 quads, of 32 steps each.
    let quads = 2 * 64 * 32;
    let (built, steps) = counted(|| resolve(Some(&d), &plain, "Extrude").is_ok());
    assert!(built && steps > quads, "{steps}");
    let limited = vectorcraft_three_d::within_geometry_work(quads - 1, || resolve(Some(&d), &plain, "Extrude").map(Cow::into_owned));
    assert!(limited.is_err_and(|e| e.contains("too many objects")));
}

fn blend(id: u64, steps: u32) -> Node {
    let keys = vec![Arc::new(rect(id + 1, 100.0, 100.0, 140.0, 140.0, 0.0)), Arc::new(rect(id + 2, 300.0, 120.0, 360.0, 180.0, 0.0))];
    let spec = BlendSpec { spacing: BlendSpacing::Steps(steps), ..Default::default() };
    Node::new(NodeId(id), NodeKind::Blend { children: keys, spec: Box::new(spec) })
}

fn instance(id: u64, symbol: &str, xf: Affine) -> Node {
    Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf })
}

fn image(id: u64) -> Node {
    Node::new(
        NodeId(id),
        NodeKind::Image(Box::new(ImageObject {
            key: "k".into(),
            width: 10,
            height: 10,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    )
}

fn sources() -> [(&'static str, Node); 3] {
    [
        ("clipping group", clip_group(10, Rect::new(100.0, 100.0, 150.0, 200.0), rect(12, 100.0, 100.0, 200.0, 200.0, 2.0))),
        ("blend", blend(20, 3)),
        ("symbol instance", instance(30, "Box", Affine::translate((300.0, 0.0)))),
    ]
}

#[test]
fn every_three_d_type_builds_clipping_groups_blends_and_symbol_instances_alone_and_in_a_group() {
    let d = document();
    for (what, source) in sources() {
        for id in TYPES {
            let n = with(source.clone(), id, json!({}));
            assert_eq!(validate_three_d_in(Some(&d), &n, id, &json!({})), Ok(()), "{id} on a {what}");
            assert!(art(&d, &n, id).is_some_and(|a| a.visual_bounds().is_some()), "{id} on a {what} draws");
            assert!(three_d_meshes_in(Some(&d), &n).is_ok_and(|m| !m.is_empty()), "{id} on a {what} exports");
            let g = with(Node::group(NodeId(90), vec![Arc::new(source.clone()), Arc::new(rect(91, 600.0, 600.0, 650.0, 650.0, 0.0))]), id, json!({}));
            assert_eq!(validate_three_d_in(Some(&d), &g, id, &json!({})), Ok(()), "{id} on a group holding a {what}");
            assert!(art(&d, &g, id).is_some(), "{id} on a group holding a {what} draws");
            assert!(three_d_meshes_in(Some(&d), &g).is_ok_and(|m| !m.is_empty()), "{id} on a group holding a {what} exports");
        }
    }
}

#[test]
fn a_clipping_groups_solid_is_built_from_its_art_inside_the_clip() {
    let d = document();
    let clip = Rect::new(100.0, 100.0, 150.0, 200.0);
    let fill_only = with(clip_group(10, clip, rect(12, 100.0, 100.0, 200.0, 200.0, 0.0)), ROTATE, front());
    let cut = with(Node::group(NodeId(10), vec![Arc::new(rect(12, 100.0, 100.0, 150.0, 200.0, 0.0))]), ROTATE, front());
    assert!(close(bounds(&solid_art_in(Some(&d), &fill_only).unwrap()), bounds(&solid_art(&cut).unwrap()), 0.01));
    // The stroke is cut to the clip too: nothing reaches past it but the faces' seams.
    let stroked = with(clip_group(10, clip, rect(12, 100.0, 100.0, 200.0, 200.0, 8.0)), EXTRUDE, front());
    let b = bounds(&solid_art_in(Some(&d), &stroked).unwrap());
    let outside = b.x0 < clip.x0 - 1.0 || b.x1 > clip.x1 + 1.0;
    let extruded =
        bounds(&solid_art(&with(Node::group(NodeId(10), vec![Arc::new(rect(12, 100.0, 100.0, 150.0, 200.0, 0.0))]), EXTRUDE, front())).unwrap());
    assert!(!outside && close(b, extruded, 1.0), "{b:?} within {clip:?}");
    // A clip inside a clip keeps what both show.
    let nested =
        with(clip_group(40, Rect::new(120.0, 0.0, 400.0, 400.0), clip_group(10, clip, rect(12, 100.0, 100.0, 200.0, 200.0, 0.0))), ROTATE, front());
    let both = with(Node::group(NodeId(10), vec![Arc::new(rect(12, 120.0, 100.0, 150.0, 200.0, 0.0))]), ROTATE, front());
    assert!(close(bounds(&solid_art_in(Some(&d), &nested).unwrap()), bounds(&solid_art(&both).unwrap()), 0.01));
    // A clipping group used as the clipping path clips by its own clipping path, not by its art.
    let mask = Arc::new(clip_group(70, clip, rect(72, 100.0, 100.0, 110.0, 110.0, 0.0)));
    let by_mask = with(
        Node::new(NodeId(10), NodeKind::Group { children: vec![mask, Arc::new(rect(12, 100.0, 100.0, 200.0, 200.0, 0.0))], clip: true }),
        ROTATE,
        front(),
    );
    assert!(close(bounds(&solid_art_in(Some(&d), &by_mask).unwrap()), bounds(&solid_art(&cut).unwrap()), 0.01));
    // A stroke between two fills keeps its place below the top fill's solid.
    let mut layered = rect(12, 100.0, 100.0, 150.0, 200.0, 0.0);
    layered.appearance = Appearance {
        items: vec![
            AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)))),
            AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), 6.0)),
            AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)))),
        ],
        ..Default::default()
    }
    .into();
    let colors = |n: &Node| three_d_meshes_in(Some(&d), &with(n.clone(), EXTRUDE, json!({}))).unwrap().iter().map(|m| m.color).collect::<Vec<_>>();
    let plain = colors(&Node::group(NodeId(10), vec![Arc::new(layered.clone())]));
    assert_eq!(plain.len(), 2, "the stroke's solid and the top fill's");
    assert_eq!(colors(&clip_group(10, Rect::new(0.0, 0.0, 400.0, 400.0), layered.clone())), plain);
    // Rotate turns both fills and the stroke, each in its own place.
    let turned = |n: &Node| three_d_meshes_in(Some(&d), &with(n.clone(), ROTATE, front())).unwrap().iter().map(|m| m.color).collect::<Vec<_>>();
    let plain = turned(&Node::group(NodeId(10), vec![Arc::new(layered.clone())]));
    assert_eq!(plain.len(), 3, "both fills' surfaces and the stroke's");
    let clipped = clip_group(10, Rect::new(0.0, 0.0, 400.0, 400.0), layered);
    assert_eq!(turned(&clipped), plain);
    assert_eq!(validate_three_d_in(Some(&d), &clipped, ROTATE, &json!({})), Ok(()));
    // Each fill Rotate turns counts against the limit on objects; another effect takes the top
    // fill only, whatever 3D effect the object carries before it changes type.
    let mut many = rect(12, 100.0, 100.0, 150.0, 200.0, 0.0);
    many.appearance =
        Appearance { items: vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK))); MAX_MEMBERS + 1], ..Default::default() }.into();
    let rotated = with(clip_group(10, Rect::new(0.0, 0.0, 400.0, 400.0), many), ROTATE, front());
    assert!(validate_three_d_in(Some(&d), &rotated, ROTATE, &json!({})).is_err_and(|e| e.contains("takes at most")));
    for id in [EXTRUDE, crate::REVOLVE] {
        assert_eq!(validate_three_d_in(Some(&d), &rotated, id, &json!({})), Ok(()), "Rotate changed to {id}");
    }
    // Art nested past the limit inside a clipping group is refused, not followed to any depth.
    let mut deep = rect(12, 100.0, 100.0, 200.0, 200.0, 0.0);
    for i in 0..200 {
        deep = Node::group(NodeId(1000 + i), vec![Arc::new(deep)]);
    }
    let n = with(clip_group(10, clip, deep.clone()), ROTATE, front());
    assert!(validate_three_d_in(Some(&d), &n, ROTATE, &json!({})).is_err_and(|e| e.contains("levels deep")));
    assert!(solid_art_in(Some(&d), &n).is_none());
    // So is a clipping path nested past the limit, and a symbol's art nested past it.
    let by_deep =
        Node::new(NodeId(10), NodeKind::Group { children: vec![Arc::new(deep.clone()), Arc::new(rect(12, 0.0, 0.0, 10.0, 10.0, 0.0))], clip: true });
    let mut deep_symbol = d.clone();
    deep_symbol.symbols.push(Symbol { dynamic: false, name: "Deep".into(), art: Arc::new(deep) });
    for n in [with(by_deep, ROTATE, front()), with(instance(30, "Deep", Affine::IDENTITY), ROTATE, front())] {
        assert!(validate_three_d_in(Some(&deep_symbol), &n, ROTATE, &json!({})).is_err_and(|e| e.contains("levels deep")), "{:?}", n.id);
        assert!(three_d_meshes_in(Some(&deep_symbol), &n).is_err());
    }
    // A compound path counts as one shape at the depth limit: a symbol's art nested as deep as a
    // path may be also takes a compound path there.
    let square = rect(80, 0.0, 0.0, 10.0, 10.0, 0.0);
    let mut compound = Node::new(NodeId(81), NodeKind::Compound { children: vec![Arc::new(square.clone())], rule: craft_geom::FillRule::NonZero });
    compound.appearance = square.appearance.clone();
    let mut seen = vec![];
    for levels in 60..70 {
        let ok = |leaf: &Node| {
            let mut art = leaf.clone();
            for i in 0..levels {
                art = Node::group(NodeId(2000 + i), vec![Arc::new(art)]);
            }
            let mut doc = d.clone();
            doc.symbols.push(Symbol { dynamic: false, name: "Nested".into(), art: Arc::new(art) });
            validate_three_d_in(Some(&doc), &with(instance(30, "Nested", Affine::IDENTITY), ROTATE, front()), ROTATE, &json!({})).is_ok()
        };
        let path_ok = ok(&square);
        assert_eq!(ok(&compound), path_ok, "{levels} levels");
        seen.push(path_ok);
    }
    assert!(seen.contains(&true) && seen.contains(&false), "the levels cross the limit: {seen:?}");
    // A clipping group used as the clipping path clips by its first member only, so deep art it
    // clips is not walked for the clip.
    let mask = Node::new(
        NodeId(70),
        NodeKind::Group { children: vec![Arc::new(clipping_path(71, clip)), Arc::new(deep_symbol.symbols[1].art.as_ref().clone())], clip: true },
    );
    let by_deep_mask = with(
        Node::new(NodeId(10), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(rect(12, 100.0, 100.0, 200.0, 200.0, 0.0))], clip: true }),
        ROTATE,
        front(),
    );
    assert_eq!(validate_three_d_in(Some(&d), &by_deep_mask, ROTATE, &json!({})), Ok(()));
    assert!(close(bounds(&solid_art_in(Some(&d), &by_deep_mask).unwrap()), bounds(&solid_art(&cut).unwrap()), 0.01));
    // A clip that shows none of the art builds nothing, and says so.
    let empty = clip_group(10, Rect::new(500.0, 500.0, 550.0, 550.0), rect(12, 100.0, 100.0, 200.0, 200.0, 2.0));
    for id in TYPES {
        let n = with(empty.clone(), id, json!({}));
        assert!(validate_three_d_in(Some(&d), &n, id, &json!({})).is_err_and(|e| e.contains("at least two anchors")), "{id}");
        assert!(art(&d, &n, id).is_none(), "{id}");
    }
}

#[test]
fn a_symbol_instances_solid_is_its_symbols_art_where_the_instance_places_it() {
    let d = document();
    let placed = with(instance(30, "Box", Affine::translate((300.0, 50.0))), EXTRUDE, json!({}));
    let same = with(Node::group(NodeId(30), vec![Arc::new(rect(31, 300.0, 50.0, 400.0, 150.0, 2.0))]), EXTRUDE, json!({}));
    assert!(close(bounds(&solid_art_in(Some(&d), &placed).unwrap()), bounds(&solid_art(&same).unwrap()), 0.01));
    // A redefined symbol reshapes the solid.
    let mut wider = d.clone();
    wider.symbols[0].art = Arc::new(rect(0, 0.0, 0.0, 200.0, 100.0, 2.0));
    assert!(bounds(&solid_art_in(Some(&wider), &placed).unwrap()).width() > bounds(&solid_art_in(Some(&d), &placed).unwrap()).width() + 50.0);
    // Without the symbol there is nothing to build from.
    let missing = with(instance(30, "Gone", Affine::IDENTITY), EXTRUDE, json!({}));
    assert!(validate_three_d_in(Some(&d), &missing, EXTRUDE, &json!({})).is_err_and(|e| e.contains("\"Gone\"")));
    assert!(validate_three_d(&placed, EXTRUDE, &json!({})).is_err(), "no document: no symbol art");
    // A symbol holding an instance of itself is refused, not followed without end.
    let mut looped = d.clone();
    let inner = Arc::new(instance(0, "Loop", Affine::translate((10.0, 10.0))));
    looped.symbols.push(Symbol {
        dynamic: false,
        name: "Loop".into(),
        art: Arc::new(Node::group(NodeId(0), vec![Arc::new(rect(0, 0.0, 0.0, 10.0, 10.0, 0.0)), inner])),
    });
    let n = with(instance(30, "Loop", Affine::IDENTITY), EXTRUDE, json!({}));
    assert!(validate_three_d_in(Some(&looped), &n, EXTRUDE, &json!({})).is_err());
    assert!(solid_art_in(Some(&looped), &n).is_none());
}

/// The color a Repeater gave a symbol instance paints its solid, as it paints the flat art.
#[test]
fn a_symbol_instances_solid_keeps_the_color_a_repeater_gave_it() {
    fn paints(n: &Node) -> Vec<Paint> {
        let mut out = vec![];
        n.walk(&mut |c| out.extend(c.appearance.fill().map(|f| f.paint.clone())));
        out
    }
    let red = Paint::solid(Color::rgb(0.9, 0.1, 0.1));
    let mut d = document();
    d.symbols[0].art = Arc::new(rect(0, 0.0, 0.0, 100.0, 100.0, 0.0));
    let plain = instance(30, "Box", Affine::IDENTITY);
    let mut colored = plain.clone();
    colored.extras_mut().repeater_color = Some(Box::new(red.clone()));
    let mut art_in_red = rect(31, 0.0, 0.0, 100.0, 100.0, 0.0);
    art_in_red.appearance.set_fill(red);
    let same = Node::group(NodeId(30), vec![Arc::new(art_in_red)]);
    for id in TYPES {
        let drawn = |n: &Node| paints(&art(&d, &with(n.clone(), id, json!({})), id).unwrap());
        assert!(!drawn(&colored).is_empty(), "{id}");
        assert_eq!(drawn(&colored), drawn(&same), "{id}");
        assert_ne!(drawn(&colored), drawn(&plain), "{id}");
    }
}

/// A visible Pathfinder effect on an instance, before or after its 3D effect, leaves the instance's
/// 3D art as it is without the Pathfinder effect: the art holds no Pathfinder effect that would
/// combine its faces, the instance's other effects stay, and a rendered image is not refused for it.
/// The art is the same as that of the group Break Link makes, and the 3D effect keeps its index.
#[test]
fn an_instances_pathfinder_effect_does_not_combine_the_faces_of_its_three_d_art() {
    let d = document();
    let xf = Affine::translate((300.0, 0.0));
    let of = |effects: &[(&str, Value)]| effects.iter().fold(instance(30, "Box", xf), |n, (id, p)| with(n, id, p.clone()));
    let add = || ("pathfinder.add", json!({}));
    let shadow = || ("stylize.dropShadow", json!({}));
    for id in TYPES {
        let effect = || (id, json!({}));
        let alone = of(&[effect(), shadow()]);
        let plain = art(&d, &alone, id).unwrap();
        assert_eq!(plain.appearance.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["stylize.dropShadow"], "{id}");
        for (index, effects) in [(1, [add(), effect(), shadow()]), (0, [effect(), add(), shadow()])] {
            let n = of(&effects);
            let mine = art(&d, &n, id).unwrap();
            assert!(!crate::has_pathfinder(&mine), "{id} at {index}");
            assert!(mine == plain, "{id} at {index} draws as without the Pathfinder effect");
            assert_eq!(graphic_frame_at(Some(&d), &n, None, index), graphic_frame_at(Some(&d), &alone, None, 0), "{id} at {index}");

            let placed = d.place_symbol_art("Box", &d.symbols[0].art, xf).unwrap();
            let mut unlinked = Node::group(NodeId(30), vec![Arc::new(placed)]);
            unlinked.appearance.effects = vectorcraft_doc::symbol_overrides::art_effects(&n);
            assert!(art(&d, &unlinked, id).unwrap() == mine, "{id} at {index} draws as its unlinked art");
        }
    }
    for id in [EXTRUDE, crate::REVOLVE] {
        let rendered = || (id, json!({"render": {"mode": "rendered", "quality": "low"}}));
        let warning = |n: &Node| rendered::rendered_warning(&d, n);
        assert_eq!(warning(&of(&[rendered(), add()])), warning(&of(&[rendered()])), "{id}");
    }
}

/// A visible Pathfinder effect on an envelope, a repeat, a gradient mesh, an Intertwine or a placed
/// document, before or after its 3D effect, stays on its 3D art, whose faces it combines.
#[test]
fn a_pathfinder_effect_combines_the_faces_of_a_live_object() {
    let mut d = document();
    let sources = live_sources(&mut d, "solid-idle-pathfinder");
    assert_eq!(sources.len(), 10);
    for (what, live) in sources {
        for id in TYPES {
            let before = with(with(live.clone(), "pathfinder.add", json!({})), id, json!({}));
            let after = with(with(live.clone(), id, json!({})), "pathfinder.add", json!({}));
            for (order, n) in [("before", before), ("after", after)] {
                assert!(crate::has_pathfinder(&art(&d, &n, id).unwrap()), "{what}, {order} {id}");
            }
        }
    }
}

/// A visible Pathfinder effect on a clip group, before or after its 3D effect, leaves the faces of its
/// 3D art apart: the art is the one without that effect. On a clipping layer the effect stays on the
/// art, whose faces it combines.
#[test]
fn a_clip_groups_pathfinder_effect_does_not_combine_the_faces_of_its_three_d_art() {
    let d = document();
    let clip = || clip_group(10, Rect::new(0.0, 0.0, 80.0, 80.0), rect(12, 20.0, 20.0, 120.0, 120.0, 0.0));
    let mut layer = Node::layer(NodeId(10), "Clip", vectorcraft_doc::LayerColor::Preset(0));
    *layer.children_mut().unwrap() = clip().children().unwrap().clone();
    layer.set_clips(true);
    for (what, source, combines) in [("clip group", clip(), false), ("clipping layer", layer, true)] {
        for id in TYPES {
            let plain = art(&d, &with(source.clone(), id, json!({})), id).unwrap();
            let before = with(with(source.clone(), "pathfinder.add", json!({})), id, json!({}));
            let after = with(with(source.clone(), id, json!({})), "pathfinder.add", json!({}));
            for (order, n) in [("before", before), ("after", after)] {
                let made = art(&d, &n, id).unwrap();
                assert_eq!(crate::has_pathfinder(&made), combines, "{what}, {order} {id}");
                assert!(combines || made == plain, "{what}, {order} {id}: the art without the Pathfinder effect");
            }
        }
    }
    // The effect does not keep a rendered image from being made.
    for id in [EXTRUDE, crate::REVOLVE] {
        let rendered = with(clip(), id, json!({"render": {"mode": "rendered", "quality": "low"}}));
        let warning = |n: &Node| rendered::rendered_warning(&d, n);
        assert_eq!(warning(&with(rendered.clone(), "pathfinder.add", json!({}))), warning(&rendered), "{id}");
    }
}

#[test]
fn a_blends_solid_is_built_from_its_keys_and_steps() {
    let d = document();
    for steps in [1, 3, 8] {
        let n = with(blend(20, steps), ROTATE, front());
        let expanded = Node::group(NodeId(20), crate::expand_live(Some(&d), &blend(20, steps)).into_iter().map(Arc::new).collect());
        assert_eq!(expanded.children().unwrap().len(), steps as usize + 2);
        let same = with(expanded, ROTATE, front());
        let (a, b) = (solid_art_in(Some(&d), &n).unwrap(), solid_art(&same).unwrap());
        assert_eq!(a.children().unwrap().len(), b.children().unwrap().len(), "a surface for each key and step");
        assert!(close(bounds(&a), bounds(&b), 0.01));
    }
    // A blend making more objects than a 3D effect takes is refused.
    let keys = (0..6).map(|i| Arc::new(rect(21 + i, 100.0 * i as f64, 0.0, 100.0 * i as f64 + 40.0, 40.0, 0.0))).collect();
    let spec = BlendSpec { spacing: BlendSpacing::Steps(1000), ..Default::default() };
    let n = with(Node::new(NodeId(20), NodeKind::Blend { children: keys, spec: Box::new(spec) }), ROTATE, front());
    assert!(validate_three_d_in(Some(&d), &n, ROTATE, &json!({})).is_err_and(|e| e.contains("at most 4096 objects")));
}

fn repeat(spec: RepeatSpec) -> Node {
    Node::new(NodeId(20), NodeKind::Repeat(spec))
}

/// A gradient mesh of `rows` by `cols` patches of 10 pt a side with its top left corner at (100, 100),
/// `red` giving the red of the point at an x coordinate.
fn mesh(id: u64, rows: u32, cols: u32, red: impl Fn(f64) -> f32) -> Node {
    let square = shapes::rectangle(Rect::new(100.0, 100.0, 100.0 + 10.0 * f64::from(cols), 100.0 + 10.0 * f64::from(rows)));
    let mesh = GradientMesh::for_path_with(&square, rows, cols, &|p| (Color::rgb(red(p.x), 0.5, 0.5), 1.0)).unwrap();
    assert_eq!((mesh.rows, mesh.cols), (rows, cols));
    Node::new(NodeId(id), NodeKind::Mesh(mesh))
}

/// An Intertwine of two rectangles, the back one raised over the front one where they overlap.
fn intertwine(id: u64) -> Node {
    let mut back = rect(id + 1, 100.0, 100.0, 140.0, 130.0, 0.0);
    back.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(120.0, 110.0, 140.0, 130.0))));
    Node::new(NodeId(id), NodeKind::Intertwine { children: vec![Arc::new(back), Arc::new(rect(id + 2, 120.0, 110.0, 160.0, 140.0, 0.0))] })
}

/// An envelope that bends `content` into an arc.
fn arc(id: u64, content: Vec<Node>) -> Node {
    let kind = NodeKind::Envelope {
        content: content.into_iter().map(Arc::new).collect(),
        kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 50.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
        frame: Box::new(Affine::IDENTITY),
        options: Default::default(),
        fidelity: 50.0,
        editing: false,
    };
    Node::new(NodeId(id), kind)
}

/// The object that shows the file `key`, 40 by 30 pt, with its top left corner at (100, 100).
fn placement(key: &str) -> PlacedDocument {
    PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new(format!("/art/{key}.vectorcraft")),
        key: key.into(),
        bounding: false,
        page_box: Default::default(),
        width: 40.0,
        height: 30.0,
        xf: Affine::translate((100.0, 100.0)),
        placement: Default::default(),
    }
}

/// Placed document `p` as an object of `d`, with its file read already: `file` with the resources
/// and `art` in the coordinates of its 40 by 30 pt artboard.
fn place(d: &mut Document, p: &PlacedDocument, id: u64, (file, art): (Document, Node)) -> Node {
    let blob = vectorcraft_doc::ImageBlob::new("application/json", p.key.as_bytes().to_vec());
    vectorcraft_doc::placed_document::prime(p, blob.bytes.clone(), (file, art, Rect::new(0.0, 0.0, 40.0, 30.0)));
    d.images.insert(p.key.clone(), blob);
    Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(p.clone())))
}

/// A placed document of `d` that shows a rectangle, read already.
fn placed_document(d: &mut Document, id: u64, key: &str) -> Node {
    let art = Node::group(NodeId(0), vec![Arc::new(rect(0, 0.0, 0.0, 40.0, 30.0, 0.0))]);
    place(d, &placement(key), id, (Document::new(0.0, 0.0), art))
}

/// Grid, radial and mirror Repeats, a Repeater (plain, clipped to its boundary and distorted by an
/// effect of its boundary) and an envelope, each showing a rectangle, a gradient mesh of two patches,
/// one of them graded, an Intertwine with a raised part and a placed document that shows a rectangle,
/// whose file `d` holds, read already under `key`.
fn live_sources(d: &mut Document, key: &str) -> Vec<(&'static str, Node)> {
    let piece = || Arc::new(rect(21, 100.0, 100.0, 140.0, 130.0, 0.0));
    let repeater = |clipped: bool, effects: Vec<Effect>| {
        let mut spec = RepeatSpec::repeater(vec![piece()], Arc::new(rect(22, 100.0, 100.0, 250.0, 210.0, 0.0)));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.clipped = clipped;
        grid.distorted = !effects.is_empty();
        grid.boundary_distortion = (!effects.is_empty()).then(|| Box::new(BoundaryDistortion { outline: None, effects }));
        repeat(spec)
    };
    let turned = crate::new_effect("distort.transform", &json!({"rotate": 30})).unwrap();
    let envelope = NodeKind::Envelope {
        content: vec![piece()],
        kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 50.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
        frame: Box::new(Affine::IDENTITY),
        options: Default::default(),
        fidelity: 50.0,
        editing: false,
    };
    vec![
        ("grid", repeat(RepeatSpec::grid(vec![piece()], 10.0, 10.0))),
        ("radial", repeat(RepeatSpec::radial(vec![piece()], 5, None))),
        ("mirror", repeat(RepeatSpec::mirror(vec![piece()], 90.0, 10.0))),
        ("Repeater", repeater(false, vec![])),
        ("clipped Repeater", repeater(true, vec![])),
        ("distorted Repeater", repeater(false, vec![turned])),
        ("envelope", Node::new(NodeId(20), envelope)),
        ("gradient mesh", mesh(20, 1, 2, |x| if x < 105.0 { 0.5 + 1.5 / 255.0 } else { 0.5 })),
        ("Intertwine", intertwine(20)),
        ("placed document", placed_document(d, 20, key)),
    ]
}

/// The boxes of the shapes `n` draws, in their order.
fn faces(n: &Node) -> Vec<Rect> {
    let mut out = vec![];
    n.walk(&mut |c| {
        let drawn = c.appearance.has_drawn_fill() || c.appearance.has_drawn_stroke();
        if let NodeKind::Path { path, .. } = &c.kind
            && drawn
        {
            out.extend(path.bounds());
        }
    });
    out
}

/// Every 3D effect draws an envelope, a Repeat, a gradient mesh, an Intertwine or a placed document as
/// it draws the group Expand makes of it (a clipping group for a clipped Repeater), the faces and their
/// order included, alone and in a group.
#[test]
fn a_live_objects_solid_is_that_of_the_group_expand_makes() {
    let mut d = document();
    for (what, live) in live_sources(&mut d, "solid-live-source") {
        let expanded = crate::expanded_live_group(Some(&d), &live);
        assert!(matches!(expanded.kind, NodeKind::Group { .. }), "{what}: {:?}", expanded.kind);
        assert_eq!(expanded.clips(), what == "clipped Repeater", "{what}");
        let in_group = |n: &Node| Node::group(NodeId(90), vec![Arc::new(n.clone()), Arc::new(rect(91, 600.0, 600.0, 650.0, 650.0, 0.0))]);
        for id in TYPES {
            for (place, n, same) in [("alone", live.clone(), expanded.clone()), ("in a group", in_group(&live), in_group(&expanded))] {
                let (n, same) = (with(n, id, json!({})), with(same, id, json!({})));
                assert_eq!(validate_three_d_in(Some(&d), &n, id, &json!({})), Ok(()), "{id} on the {what} {place}");
                let (a, b) = (faces(&art(&d, &n, id).unwrap()), faces(&art(&d, &same, id).unwrap()));
                assert!(!a.is_empty(), "{id} on the {what} {place}");
                assert_eq!(a.len(), b.len(), "{id} on the {what} {place}");
                for (a, b) in a.into_iter().zip(b) {
                    assert!(close(a, b, 0.01), "{id} on the {what} {place}: {a:?} {b:?}");
                }
                let (a, b) = (three_d_meshes_in(Some(&d), &n).unwrap(), three_d_meshes_in(Some(&d), &same).unwrap());
                assert_eq!(a.len(), b.len(), "{id} on the {what} {place} exports");
            }
        }
        // Without a 3D effect there is nothing to build.
        assert!(solid_art_in(Some(&d), &live).is_none(), "{what}");
        assert!(crate::revolve_art_in(Some(&d), &live).is_none(), "{what}");
    }
}

/// A Repeat of more copies than a 3D effect takes is refused before any copy is made, and one whose
/// copies hold more objects than the work limit before it goes past that limit. Both then draw as
/// without the effect.
#[test]
fn a_repeat_past_the_limits_is_refused_before_its_copies_are_made() {
    let d = document();
    let grid = |source: Node, rows: u32, cols: u32| {
        let mut spec = RepeatSpec::grid(vec![Arc::new(source)], 1.0, 1.0);
        let RepeatKind::Grid { rows: r, cols: c, .. } = &mut spec.kind else { panic!("a grid") };
        (*r, *c) = (rows, cols);
        spec
    };
    let square = |id: u64| rect(id, 0.0, 0.0, 10.0, 10.0, 0.0);
    let hidden = Node::group(
        NodeId(30),
        (0..300)
            .map(|i| {
                let mut c = square(31 + i);
                c.visible = i == 0;
                Arc::new(c)
            })
            .collect(),
    );
    let many = grid(square(21), 70, 70);
    let full = grid(hidden, 25, 40);
    assert_eq!(many.instances(Some(&d)), 4900);
    assert_eq!(full.instances(Some(&d)), 1000);
    for id in TYPES {
        let n = with(repeat(many.clone()), id, json!({}));
        let err = validate_three_d_in(Some(&d), &n, id, &json!({})).unwrap_err();
        assert!(err.contains("takes at most 4096 objects"), "{id}: {err}");
        let work = source::WORK.with(std::cell::Cell::get);
        assert_eq!(work, 1, "{id}: only the Repeat itself is visited");
        assert!(art(&d, &n, id).is_none(), "{id}");
        // 1,000 copies of a group of 300 objects, all but one of them hidden.
        let n = with(repeat(full.clone()), id, json!({}));
        let err = validate_three_d_in(Some(&d), &n, id, &json!({})).unwrap_err();
        assert!(err.contains("hold too many objects"), "{id}: {err}");
        // Copies counted only once they are made end past the limit.
        let work = source::WORK.with(std::cell::Cell::get);
        assert!(work <= source::MAX_WORK, "{id}: {work}");
        assert!(art(&d, &n, id).is_none(), "{id}");
    }
}

/// A group of `count` instances of the symbol, each on a perspective plane.
fn instances_on_planes(symbol: &str, count: u64) -> Node {
    let plane = craft_geom::Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.001, 0.0, 1.0]]);
    let member = |i: u64| {
        let mut n = instance(1000 + i, symbol, Affine::IDENTITY);
        let perspective = vectorcraft_doc::PerspectiveAttachment { projection: Some(plane.to_array()), ..Default::default() };
        n.extras_mut().perspective = Some(Box::new(perspective));
        Arc::new(n)
    };
    Node::group(NodeId(999), (0..count).map(member).collect())
}

/// What a 3D effect on [`instances_on_planes`] gives, and the objects it visited or made for that.
fn resolved_on_planes(d: &Document, symbol: &str, count: u64) -> (Result<(), String>, usize) {
    let out = source::resolve(Some(d), &instances_on_planes(symbol, count), "Extrude & Bevel").map(|_| ());
    (out, source::WORK.with(std::cell::Cell::get))
}

/// A symbol instance in perspective whose art shows a placed document builds its solid from the art of
/// the file, also in a symbol in that symbol, and is refused with the file named while that isn't read.
#[test]
fn an_instance_in_perspective_with_a_placed_document_without_its_file_is_refused_by_name() {
    let mut d = document();
    let missing = Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(placement("plane-missing"))));
    let hidden = Node { visible: false, ..missing.clone() };
    let art = Node::group(NodeId(0), vec![Arc::new(rect(0, 0.0, 0.0, 40.0, 30.0, 0.0))]);
    let read = place(&mut d, &placement("plane-read"), 0, (Document::new(40.0, 30.0), art));
    let square = || rect(21, 0.0, 0.0, 10.0, 10.0, 0.0);
    for (name, placed) in [("Missing", missing), ("Hidden", hidden), ("Read", read)] {
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(plain_group(0, vec![square(), placed])) });
    }
    d.symbols.push(Symbol { dynamic: false, name: "Nested".into(), art: Arc::new(instance(22, "Missing", Affine::IDENTITY)) });
    for (name, refused) in [("Missing", true), ("Nested", true), ("Hidden", false), ("Read", false)] {
        let (out, _) = resolved_on_planes(&d, name, 1);
        let named = out.as_ref().is_err_and(|e| e.contains("the placed document \"plane-missing.vectorcraft\": its file isn't read"));
        assert_eq!((out.is_err(), named), (refused, refused), "{name}: {out:?}");
    }
}

/// The symbol instances in perspective that a 3D effect builds from share its limit on objects: the one
/// whose blend or Repeat would pass it is refused before the steps or copies are made for it.
#[test]
fn instances_in_perspective_past_the_object_limit_are_refused_before_their_live_art_is_made() {
    let mut d = document();
    let grid = |rows: u32, cols: u32| {
        let mut spec = RepeatSpec::grid(vec![Arc::new(rect(21, 0.0, 0.0, 10.0, 10.0, 0.0))], 1.0, 1.0);
        let RepeatKind::Grid { rows: r, cols: c, .. } = &mut spec.kind else { panic!("a grid") };
        (*r, *c) = (rows, cols);
        repeat(spec)
    };
    // 512 objects each: two keys and 510 steps, and 16 by 32 copies.
    for (name, live) in [("Blend", blend(30, 510)), ("Repeat", grid(16, 32))] {
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(Node::group(NodeId(29), vec![Arc::new(live)])) });
        let (fits, work) = resolved_on_planes(&d, name, 8);
        assert_eq!(fits, Ok(()), "{name}: {MAX_MEMBERS} objects");
        assert!(work >= MAX_MEMBERS, "{name}: what the planes draw is counted: {work}");
        let (past, more) = resolved_on_planes(&d, name, 9);
        assert!(past.is_err_and(|e| e.contains("takes at most 4096 objects")), "{name}");
        assert_eq!(more, work + 2, "{name}: the ninth instance is only visited");
    }
}

/// The objects made to draw symbol instances in perspective, hidden ones included, share the work limit
/// of the 3D effect, up to the last instance that fits.
#[test]
fn instances_in_perspective_share_the_work_limit() {
    let mut d = document();
    let hidden = |i: u64| {
        let mut c = rect(31 + i, 0.0, 0.0, 10.0, 10.0, 0.0);
        c.visible = i == 0;
        Arc::new(c)
    };
    let mut spec = RepeatSpec::grid(vec![Arc::new(Node::group(NodeId(30), (0..300).map(hidden).collect()))], 1.0, 1.0);
    let RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("a grid") };
    (*rows, *cols) = (4, 5);
    d.symbols.push(Symbol { dynamic: false, name: "Hidden".into(), art: Arc::new(Node::group(NodeId(29), vec![Arc::new(repeat(spec))])) });
    let work = |count: u64| {
        let (out, work) = resolved_on_planes(&d, "Hidden", count);
        assert_eq!(out, Ok(()), "{count} instances");
        work
    };
    let one = work(1);
    let each = work(2) - one;
    assert!(each >= 20 * 300, "every copied object is counted: {each}");
    let most = 1 + (source::MAX_WORK - one) / each;
    assert_eq!(work(most as u64), one + (most - 1) * each);
    let (past, made) = resolved_on_planes(&d, "Hidden", most as u64 + 1);
    assert!(past.is_err_and(|e| e.contains("hold too many objects")));
    assert!(made <= source::MAX_WORK + 1, "{made}");
}

/// The copies that the Transform effects of a symbol instance in perspective, or of a group in its symbol,
/// ask for are counted before any is made.
#[test]
fn transform_copies_in_perspective_past_the_work_limit_are_refused_before_any_is_made() {
    use crate::distort::COPIES_MADE;
    let pair = || {
        let squares = [rect(31, 0.0, 0.0, 10.0, 10.0, 0.0), rect(32, 20.0, 0.0, 30.0, 10.0, 0.0)];
        Node::group(NodeId(30), squares.into_iter().map(Arc::new).collect())
    };
    // Two effects of `copies` copies each.
    let copied = |n: Node, copies: u32| {
        let params = json!({"moveH": 1, "copies": copies});
        with(with(n, "distort.transform", params.clone()), "distort.transform", params)
    };
    // What a 3D effect on the instance gives, and how many copies were made for it.
    let made = |art: Node, effects: &dyn Fn(Node) -> Node| {
        let mut d = document();
        d.symbols.push(Symbol { dynamic: false, name: "Pair".into(), art: Arc::new(art) });
        let mut group = instances_on_planes("Pair", 1);
        for c in group.children_mut().unwrap() {
            *c = Arc::new(effects((**c).clone()));
        }
        COPIES_MADE.with(|n| n.set(0));
        let out = source::resolve(Some(&d), &group, "Extrude & Bevel").map(|_| ());
        (out, COPIES_MADE.with(std::cell::Cell::get))
    };
    let offset = |n: Node| with(n, "path.offsetPath", json!({"offset": 1}));
    let mut stroked = pair();
    stroked.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0).into();
    let mut reshaped = rect(31, 0.0, 0.0, 10.0, 10.0, 0.0);
    reshaped.appearance.items[0].effects_mut().push(crate::new_effect("path.offsetPath", &json!({"offset": 1})).unwrap());
    let reshaped = Node::group(NodeId(30), vec![Arc::new(reshaped), Arc::new(rect(32, 20.0, 0.0, 30.0, 10.0, 0.0))]);
    for copies in [3, 1000] {
        let own = made(pair(), &|n| copied(n, copies));
        let inside = |n: &Node| made(Node::group(NodeId(29), vec![Arc::new(copied(n.clone(), copies))]), &offset);
        for (what, (out, count)) in [
            ("the instance's effects", own),
            ("effects in the symbol", inside(&pair())),
            ("effects of a group with a stroke", inside(&stroked)),
            ("effects of a group around a fill with an effect", inside(&reshaped)),
        ] {
            if copies == 3 {
                assert_eq!(out, Ok(()), "{what}");
                assert!(count >= 6, "{what}: {count}");
            } else {
                assert!(out.is_err_and(|e| e.contains("hold too many objects")), "{what}");
                assert_eq!(count, 0, "{what}: no copy is made");
            }
        }
    }
}

/// A group with a stroke and 1000 copies in a symbol, whose copies hold hidden objects besides one square,
/// around the limit of 262,144 objects. Each copy counts its objects, its group and the group around it. At 259
/// objects a copy the copies are made. At 263 they do not fit, and none is.
#[test]
fn transform_copies_in_perspective_are_made_up_to_the_work_limit() {
    use crate::distort::COPIES_MADE;
    let made = |hidden: u64| {
        let member = |i: u64| {
            let mut c = rect(31 + i, 0.0, 0.0, 10.0, 10.0, 0.0);
            c.visible = i == 0;
            Arc::new(c)
        };
        let mut group = Node::group(NodeId(30), (0..=hidden).map(member).collect());
        group.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0).into();
        let group = with(group, "distort.transform", json!({"moveH": 1, "copies": 1000}));
        let mut d = document();
        d.symbols.push(Symbol { dynamic: false, name: "Copied".into(), art: Arc::new(Node::group(NodeId(29), vec![Arc::new(group)])) });
        COPIES_MADE.set(0);
        let (out, _) = resolved_on_planes(&d, "Copied", 1);
        (COPIES_MADE.get(), out)
    };
    let (copies, out) = made(256);
    assert_eq!(out, Ok(()), "within the limit nothing is refused");
    assert!(copies > 0, "within the limit the copies are made");
    let (copies, out) = made(260);
    assert!(out.is_err_and(|e| e.contains("hold too many objects")));
    assert_eq!(copies, 0, "past the limit no copy is made");
}

/// A 3D effect on a group builds from the flat art of a symbol instance in perspective that has a 3D
/// effect of its own, as the instance draws the solid of its flat art outside the group. The geometry
/// effects of that instance stay on the member, which has not run them; those of a member drawn on its
/// plane are in its art.
#[test]
fn a_member_in_perspective_with_its_own_three_d_effect_builds_from_its_flat_art() {
    let d = document();
    // The box of the resolved art, and the effects left on its one member.
    let resolved = |on_plane: bool, effects: &[&str]| {
        let mut group = instances_on_planes("Box", 1);
        let member = Arc::make_mut(&mut group.children_mut().unwrap()[0]);
        if !on_plane {
            member.extras_mut().perspective = None;
        }
        for id in effects {
            *member = with(member.clone(), id, json!({}));
        }
        let art = source::resolve(Some(&d), &group, "Extrude & Bevel").unwrap();
        let members = art.children().unwrap();
        assert_eq!(members.len(), 1);
        (art.geometric_bounds().unwrap(), members[0].appearance.effects.clone())
    };
    let (flat, _) = resolved(false, &[]);
    assert!(flat.x1 - resolved(true, &[]).0.x1 > 5.0, "the plane moves the art of a plain member");
    let (own, _) = resolved(true, &[EXTRUDE]);
    assert!(close(own, flat, 1e-6), "{own:?}, not {flat:?}");

    let offset = "path.offsetPath";
    assert!(resolved(true, &[offset]).1.is_empty(), "the art on the plane has the offset");
    let (want_box, want) = resolved(false, &[offset, EXTRUDE]);
    assert_eq!(want.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), [offset, EXTRUDE]);
    let (own, left) = resolved(true, &[offset, EXTRUDE]);
    assert!(close(own, want_box, 1e-6), "{own:?}, not {want_box:?}");
    assert_eq!(left, want, "the member still has its offset to run");
}

/// The Offset Path of a group in a symbol runs before the plane of an instance in a 3D group: the solid
/// builds from the 120 pt square that it makes, projected. An object beside it whose fill has an effect does
/// not change that.
#[test]
fn a_solid_builds_from_the_effect_of_a_group_in_a_symbol_as_the_plane_draws_it() {
    let mut d = document();
    let grown = with(Node::group(NodeId(30), vec![Arc::new(rect(31, 0.0, 0.0, 100.0, 100.0, 2.0))]), "path.offsetPath", json!({"offset": 10}));
    let mut rough = rect(32, 40.0, 40.0, 60.0, 60.0, 0.0);
    rough.appearance.items[0].effects_mut().push(crate::new_effect("path.offsetPath", &json!({"offset": 1})).unwrap());
    let (near_side, far_side) = (1.0 - 10.0 / 1000.0, 1.0 + 110.0 / 1000.0);
    let want = Rect::new(-10.0 / near_side, -10.0 / near_side, 110.0 / far_side, 110.0 / near_side);
    for (name, members) in [("Grown", vec![grown.clone()]), ("Grown beside", vec![grown, rough])] {
        let symbol = Node::group(NodeId(29), members.into_iter().map(Arc::new).collect());
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(symbol) });
        let instances = instances_on_planes(name, 1);
        let art = source::resolve(Some(&d), &instances, "Extrude & Bevel").unwrap();
        let got = art.geometric_bounds().unwrap();
        assert!(close(got, want, 1e-3), "{name}: {got:?}, not {want:?}");
    }
}

/// Under a 3D effect, the Offset Path of a group with a stroke of its own, of a square whose fill has an
/// effect, of a group around a group with a stroke and of a compound shape with a fill runs before the plane,
/// which draws one 120 pt square. The stroke and the effect of the fill stay where they are, and no more
/// paths are made for them.
#[test]
fn a_solid_builds_from_the_effects_of_objects_that_paint_apart_as_one_shape() {
    let square = || rect(31, 0.0, 0.0, 100.0, 100.0, 0.0);
    let group = |id: u64, n: Node| Node::group(NodeId(id), vec![Arc::new(n)]);
    let grown = |n: Node| with(n, "path.offsetPath", json!({"offset": 10}));
    let stroked = || {
        let mut n = group(30, square());
        n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0).into();
        n
    };
    let mut reshaped = square();
    reshaped.appearance.items[0].effects_mut().push(crate::new_effect("path.offsetPath", &json!({"offset": 1})).unwrap());
    let mut moved = square();
    let copies = json!({"moveH": 50, "copies": 2, "strokes": true});
    moved.appearance.items[0].effects_mut().push(crate::new_effect("distort.transform", &copies).unwrap());
    let (near_side, far_side) = (1.0 - 10.0 / 1000.0, 1.0 + 110.0 / 1000.0);
    let want = Rect::new(-10.0 / near_side, -10.0 / near_side, 110.0 / far_side, 110.0 / near_side);
    // The strokes of groups and the effects of fills that are left.
    let cases = [
        ("Stroked group", grown(stroked()), (1, 0)),
        ("Reshaped fill", grown(reshaped), (0, 1)),
        ("Copied fill", grown(moved), (0, 1)),
        ("Around a stroked group", grown(group(32, stroked())), (1, 0)),
        ("Painted compound shape", grown(painted_compound_shape(vec![square()])), (0, 0)),
    ];
    for (name, member, kept) in cases {
        let mut d = document();
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(group(29, member)) });
        let instances = instances_on_planes(name, 1);
        let art = source::resolve(Some(&d), &instances, "Extrude & Bevel").unwrap();
        let (mut offsets, mut paths, mut strokes, mut fill_effects) = (0, 0, 0, 0);
        art.walk(&mut |n| {
            offsets += n.appearance.effects.iter().filter(|e| e.id == "path.offsetPath").count();
            fill_effects += n.appearance.items.iter().filter(|i| crate::has_geometry(i.effects())).count();
            if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
                paths += 1;
            } else {
                strokes += usize::from(n.appearance.stroke().is_some());
            }
        });
        assert_eq!((offsets, paths, (strokes, fill_effects)), (0, 1, kept), "{name}");
        let got = art.geometric_bounds().unwrap();
        assert!(close(got, want, 1e-3), "{name}: {got:?}, not {want:?}");
    }
}

/// The members of a compound shape with an effect, in an instance in perspective, can be too many to combine. A
/// 3D effect around the instance refuses that shape, and does not build the members as separate solids.
#[test]
fn a_solid_refuses_a_compound_shape_in_perspective_that_cannot_be_combined() {
    let overlapping: Vec<Node> = (0..200).map(|i| f64::from(i) * 0.25).map(|x| rect(0, x, 0.0, x + 100.0, 100.0, 0.0)).collect();
    let shape = with(painted_compound_shape(overlapping), "path.offsetPath", json!({"offset": 10}));
    let mut d = document();
    let art = Node::group(NodeId(29), vec![Arc::new(shape)]);
    d.symbols.push(Symbol { dynamic: false, name: "Overlaps".into(), art: Arc::new(art) });
    let err = source::resolve(Some(&d), &instances_on_planes("Overlaps", 1), "Extrude & Bevel").map(|_| ()).unwrap_err();
    assert!(err.contains("too complex to combine"), "{err}");
}

/// The clipping path grows before projection when a member inside it has geometry effects on its fill.
#[test]
fn a_solid_builds_from_a_clipping_path_reshaped_before_the_plane() {
    let mut d = document();
    let clip = with(clipping_path(30, Rect::new(20.0, 20.0, 80.0, 80.0)), "path.offsetPath", json!({"offset": 10}));
    let mut face = rect(31, 0.0, 0.0, 100.0, 100.0, 0.0);
    face.appearance.items[0].effects_mut().push(crate::new_effect("path.offsetPath", &json!({"offset": 1})).unwrap());
    let symbol = Node::new(NodeId(29), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(face)], clip: true });
    d.symbols.push(Symbol { dynamic: false, name: "Clipped".into(), art: Arc::new(symbol) });

    let instances = instances_on_planes("Clipped", 1);
    let art = source::resolve(Some(&d), &instances, "Extrude & Bevel").unwrap();
    let got = art.geometric_bounds().unwrap();
    let want = Rect::new(10.0 / 1.01, 10.0 / 1.09, 90.0 / 1.09, 90.0 / 1.01);
    assert!(close(got, want, 1e-3), "{got:?}, expected {want:?}");
}

/// Revolve is drawn in place of an Extrude & Bevel listed before it, so the errors for the wireframe and the
/// meshes of an object that can't be built name Revolve. Without the Revolve they name Extrude & Bevel.
#[test]
fn errors_name_the_3d_effect_that_builds_the_object() {
    let d = document();
    let extruded = with(instance(5, "Missing", Affine::IDENTITY), EXTRUDE, json!({}));
    let revolved = with(extruded.clone(), crate::REVOLVE, json!({}));
    for (id, n) in [(EXTRUDE, extruded), (crate::REVOLVE, revolved)] {
        let errors = [crate::three_d_wireframe_in(Some(&d), &n).unwrap_err(), three_d_meshes_in(Some(&d), &n).unwrap_err()];
        let label = label_of(id);
        for error in errors {
            assert!(error.starts_with(label), "{label}: {error}");
        }
    }
}

/// Symbols that hold several instances of others multiply at each level: the art of one in perspective
/// is refused at the work limit, not made in full.
#[test]
fn nested_symbols_in_perspective_are_refused_at_the_work_limit() {
    let mut d = document();
    let mut add = |level: u64, members: Vec<Node>| {
        let art = Node::group(NodeId(29), members.into_iter().map(Arc::new).collect());
        d.symbols.push(Symbol { dynamic: false, name: format!("Level {level}"), art: Arc::new(art) });
    };
    add(0, vec![blend(30, 3)]);
    for level in 1..=8 {
        let below = format!("Level {}", level - 1);
        let instances = (0..8).map(|i| instance(40 + i, &below, Affine::IDENTITY));
        add(level, std::iter::once(blend(30, 3)).chain(instances).collect());
    }
    assert_eq!(resolved_on_planes(&d, "Level 1", 1).0, Ok(()));
    let (past, made) = resolved_on_planes(&d, "Level 8", 1);
    assert!(past.is_err_and(|e| e.contains("hold too many objects")));
    assert!(made <= source::MAX_WORK + 1, "{made}");
}

/// The flat art that an envelope draws on the planes shares one limit: the art that passes it is empty,
/// as is the art after it, never half drawn.
#[test]
fn flat_art_on_planes_shares_one_limit() {
    let marked = |i: u64| {
        let mut n = Node::group(NodeId(50 + i), vec![Arc::new(blend(30, 20))]);
        n.extras_mut().flat_of = Some(Box::new(craft_geom::Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.001, 0.0, 1.0]])));
        Arc::new(n)
    };
    let group = Node::group(NodeId(49), (0..3).map(marked).collect());
    let drawn = |mut left: usize| {
        let (room, mut art) = (left, None);
        let fits = vectorcraft_doc::live::with_inner_placement_work(&mut left, || {
            art = crate::reshape::flat_art_drawn(None, &group);
            ((), 0)
        });
        let sizes: Vec<usize> = art.unwrap().children().unwrap().iter().map(|c| c.count_with_masks()).collect();
        (fits.is_some(), room - left, sizes)
    };
    let (fits, used, sizes) = drawn(10_000);
    assert!(fits);
    assert!(sizes.len() == 3 && sizes[0] > 22 && sizes.iter().all(|s| *s == sizes[0]), "{sizes:?}");
    assert!(used >= 3 * 20, "every step is counted: {used}");
    assert_eq!(drawn(used), (true, used, sizes.clone()));
    let (fits, _, short) = drawn(used - 1);
    assert!(!fits);
    assert_eq!(short, [sizes[0], sizes[0], 1]);
    let (fits, _, none) = drawn(5);
    assert!(!fits);
    assert_eq!(none, [1, 1, 1]);
}

/// The linked opacity mask of a symbol instance in flat art goes on the plane with the instance. An
/// unlinked one stays on the page.
#[test]
fn the_linked_mask_of_an_instance_goes_on_the_plane_with_it() {
    let d = document();
    let mask_box = |linked: bool| {
        let mut nested = instance(51, "Box", Affine::IDENTITY);
        nested.extras_mut().mask =
            Some(Box::new(vectorcraft_doc::OpacityMask { linked, ..vectorcraft_doc::OpacityMask::new(rect(52, 0.0, 0.0, 100.0, 100.0, 0.0), true) }));
        let mut n = Node::group(NodeId(50), vec![Arc::new(nested)]);
        n.extras_mut().flat_of = Some(Box::new(craft_geom::Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.005, 0.0, 1.0]])));
        let art = crate::reshape::flat_art_drawn(Some(&d), &Node::group(NodeId(49), vec![Arc::new(n)])).unwrap();
        let mut boxes = vec![];
        art.walk(&mut |c| boxes.extend(c.extras().mask.as_ref().and_then(|m| m.art.geometric_bounds())));
        let [mask] = boxes[..] else { panic!("one mask: {boxes:?}") };
        mask
    };
    // The plane divides 100 by 1.5.
    let linked = mask_box(true);
    assert!((linked.x1 - 100.0 / 1.5).abs() < 0.05, "{linked:?}");
    let unlinked = mask_box(false);
    assert!((unlinked.x1 - 100.0).abs() < 1e-6, "{unlinked:?}");
}

/// The characters of type in a linked opacity mask, also in a mask of that mask and in the copies of a
/// Repeat, are counted before the plane outlines them: without room for them, they take nothing from the
/// limit. Type in an unlinked mask stays type.
#[test]
fn type_in_a_mask_on_a_plane_is_counted_before_it_is_outlined() {
    let masked = |mut n: Node, art: Node, linked: bool| {
        let mask = vectorcraft_doc::OpacityMask { linked, ..vectorcraft_doc::OpacityMask::new(art, true) };
        n.extras_mut().mask = Some(Box::new(mask));
        n
    };
    let square = |id: u64| rect(id, 0.0, 0.0, 10.0, 10.0, 0.0);
    let text = || {
        let t = vectorcraft_doc::TextObject::point(craft_geom::Point::new(0.0, 10.0), &"x".repeat(1000), Default::default());
        Node::new(NodeId(60), NodeKind::Text(Box::new(t)))
    };
    // What the limit of `left` gives, what it is charged and whether type is left in the masks.
    let drawn = |member: &Node, mut left: usize| {
        let mut n = Node::group(NodeId(50), vec![Arc::new(member.clone())]);
        n.extras_mut().flat_of = Some(Box::new(craft_geom::Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.001, 0.0, 1.0]])));
        let group = Node::group(NodeId(49), vec![Arc::new(n)]);
        let (room, mut art) = (left, None);
        let fits = vectorcraft_doc::live::with_inner_placement_work(&mut left, || {
            art = crate::reshape::flat_art_drawn(None, &group);
            ((), 0)
        });
        let (art, mut typed) = (art.unwrap(), false);
        vectorcraft_doc::swatches::walk_with_masks(&art, &mut |n| typed |= matches!(n.kind, NodeKind::Text(_)));
        (fits.is_some(), room - left, art.children().unwrap()[0].count_with_masks(), typed)
    };
    let inside = masked(square(51), text(), true);
    for (what, member) in [("a mask", inside.clone()), ("a mask of a mask", masked(square(52), inside, true))] {
        let (fits, used, size, typed) = drawn(&member, 10_000);
        assert!(fits && used >= 1000 && size > 2 && !typed, "{what}: {fits} {used} {size} {typed}");
        assert_eq!(drawn(&member, 100), (false, 0, 1, false), "{what}: refused before the type is outlined");
    }
    // The type of all 20 copies of a Repeat, before any copy is made.
    let mut spec = RepeatSpec::grid(vec![Arc::new(text())], 1.0, 1.0);
    let RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("a grid") };
    (*rows, *cols) = (4, 5);
    let repeated = masked(square(51), repeat(spec), true);
    assert_eq!(drawn(&repeated, 10_000), (false, 0, 1, false), "a Repeat");
    let (fits, used, _, typed) = drawn(&repeated, 100_000);
    assert!(fits && used >= 20 * 1000 && !typed, "a Repeat: {fits} {used} {typed}");
    let unlinked = masked(square(51), text(), false);
    assert_eq!(drawn(&unlinked, 100), (true, 0, 3, true), "an unlinked mask");
}

/// A distorted Repeater in a linked opacity mask, also in a mask of that mask, is expanded on the plane
/// without taking anything from what an export lets distorted Repeaters generate. With room for one
/// Repeater, the one outside the mask fits.
#[test]
fn a_repeater_in_a_mask_on_a_plane_leaves_the_allowance_to_the_others() {
    let repeater = |id: u64| {
        let shape = |id: u64, side: f64| Arc::new(rect(id, 0.0, 0.0, side, side, 0.0));
        let mut spec = RepeatSpec::repeater(vec![shape(id + 1, 10.0)], shape(id + 2, 100.0));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.distorted = true;
        let effects = vec![crate::new_effect("distort.transform", &json!({"moveH": 20})).unwrap()];
        grid.boundary_distortion = Some(Box::new(BoundaryDistortion { outline: None, effects }));
        Node { id: NodeId(id), ..repeat(spec) }
    };
    let masked = |id: u64, art: Node| {
        let mut n = rect(id, 0.0, 0.0, 100.0, 100.0, 0.0);
        n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
        n
    };
    // Whether the Repeaters fit in `room`, and what they take from it. No Repeater that fits stays live.
    let drawn = |members: Vec<Node>, room: usize| {
        let mut n = Node::group(NodeId(50), members.into_iter().map(Arc::new).collect());
        n.extras_mut().flat_of = Some(Box::new(craft_geom::Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.001, 0.0, 1.0]])));
        let group = Node::group(NodeId(49), vec![Arc::new(n)]);
        let mut left = room;
        let art = vectorcraft_doc::live::with_distorted_repeater_work(
            &mut left,
            |_| false,
            false,
            || crate::reshape::flat_art_drawn(None, &group).expect("flat art to draw"),
        );
        if let Some(art) = &art {
            let mut live = false;
            vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| live |= matches!(n.kind, NodeKind::Repeat(_)));
            assert!(!live, "every Repeater is expanded: {art:?}");
        }
        (art.is_some(), room - left)
    };
    let room = vectorcraft_doc::live::MAX_GENERATED;
    let (fits, alone) = drawn(vec![repeater(60)], room);
    assert!(fits && alone > 0, "{fits} {alone}");
    assert!(!drawn(vec![repeater(60)], alone - 1).0);
    for (what, member) in [("a mask", masked(70, repeater(80))), ("a mask of a mask", masked(71, masked(70, repeater(80))))] {
        assert_eq!(drawn(vec![member.clone()], room), (true, 0), "{what}");
        assert_eq!(drawn(vec![member, repeater(60)], alone), (true, alone), "{what}, beside another Repeater");
    }
}

/// The type that the geometry effects of an instance on a plane outline, and the type that an envelope,
/// a Repeat, a blend or an Intertwine in its symbol outlines or copies, is counted before it is
/// outlined: without room for it, it takes nothing from the limit. So is the type in the linked opacity
/// masks that an envelope, an effect or the plane of a nested instance takes along, each once.
#[test]
fn type_in_effects_and_live_art_on_a_plane_is_counted_before_it_is_outlined() {
    let words = |id: u64, y: f64, count: usize| {
        let t = vectorcraft_doc::TextObject::point(craft_geom::Point::new(0.0, y), &"x".repeat(count), Default::default());
        Node::new(NodeId(id), NodeKind::Text(Box::new(t)))
    };
    let text = |id: u64, y: f64| words(id, y, 100);
    // Type of 10 characters under a ruby reading of 90.
    let read = || {
        let mut n = words(87, 10.0, 10);
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        t.ruby = vec![vectorcraft_doc::RubySpan::new(0, 10, "x".repeat(90))];
        n
    };
    let masked = |id: u64, art: Node| {
        let mut n = rect(id, 0.0, 0.0, 10.0, 10.0, 0.0);
        n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
        n
    };
    let mut d = document();
    for (name, art) in [("Words", text(60, 10.0)), ("Masked", masked(65, text(66, 10.0)))] {
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(Node::group(NodeId(29), vec![Arc::new(art)])) });
    }
    // What the limit of `left` gives, what it is charged and whether type is left.
    let drawn = |member: &Node, offset: bool, mut left: usize| {
        let mut n = Node::group(NodeId(50), vec![Arc::new(member.clone())]);
        if offset {
            n = with(n, "path.offsetPath", json!({"offset": 1}));
        }
        n.extras_mut().flat_of = Some(Box::new(craft_geom::Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.001, 0.0, 1.0]])));
        let group = Node::group(NodeId(49), vec![Arc::new(n)]);
        let (room, mut art) = (left, None);
        let fits = vectorcraft_doc::live::with_inner_placement_work(&mut left, || {
            art = crate::reshape::flat_art_drawn(Some(&d), &group);
            ((), 0)
        });
        let (art, mut typed) = (art.unwrap(), false);
        vectorcraft_doc::swatches::walk_with_masks(&art, &mut |n| typed |= matches!(n.kind, NodeKind::Text(_)));
        (fits.is_some(), room - left, art.children().unwrap()[0].count_with_masks(), typed)
    };
    let envelope = |member: Node| {
        let kind = NodeKind::Envelope {
            content: vec![Arc::new(member)],
            kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 50.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
            frame: Box::new(Affine::IDENTITY),
            options: Default::default(),
            fidelity: 50.0,
            editing: false,
        };
        Node::new(NodeId(70), kind)
    };
    let grid = |source: Node| {
        let mut grid = RepeatSpec::grid(vec![Arc::new(source)], 1.0, 1.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut grid.kind else { panic!("a grid") };
        (*rows, *cols) = (2, 5);
        repeat(grid)
    };
    // An Intertwine of one member, which is raised in one area.
    let woven = |mut member: Node| {
        member.extras_mut().intertwine_tiers = vec![shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0))];
        Node::new(NodeId(71), NodeKind::Intertwine { children: vec![Arc::new(member)] })
    };
    let offset = |n: Node| with(n, "path.offsetPath", json!({"offset": 1}));
    let spec = BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() };
    let blended = NodeKind::Blend { children: vec![Arc::new(text(63, 10.0)), Arc::new(text(64, 60.0))], spec: Box::new(spec) };
    // The first of the three steps draws the type once for each of the ten paths.
    let paths = (0..10).map(|i| Arc::new(rect(90 + i, 20.0 * i as f64, 50.0, 20.0 * i as f64 + 10.0, 60.0, 0.0))).collect();
    let shared = NodeKind::Blend {
        children: vec![Arc::new(Node::group(NodeId(88), vec![Arc::new(text(63, 10.0))])), Arc::new(Node::group(NodeId(89), paths))],
        spec: Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() }),
    };
    let mask = || masked(65, text(66, 10.0));
    // Beside live art, the nested instance is drawn on its own plane first.
    let beside = Node::group(NodeId(69), vec![Arc::new(blend(80, 1)), Arc::new(instances_on_planes("Masked", 1))]);
    let cases = [
        ("an effect", text(62, 10.0), true, 100),
        ("an effect on type with a ruby reading", read(), true, 100),
        ("an envelope around type with a ruby reading", envelope(read()), false, 100),
        ("a Repeat of type with a ruby reading", grid(read()), false, 1000),
        ("an effect on a mask", mask(), true, 100),
        ("an effect on a Repeat", grid(text(61, 10.0)), true, 1000),
        ("an effect on an instance with an effect", offset(instance(67, "Words", Affine::IDENTITY)), true, 100),
        ("an envelope", envelope(text(62, 10.0)), false, 100),
        ("an envelope around an instance", envelope(instance(67, "Words", Affine::IDENTITY)), false, 100),
        ("an envelope around a mask", envelope(mask()), false, 100),
        ("an envelope around a mask in a symbol", envelope(instance(67, "Masked", Affine::IDENTITY)), false, 100),
        ("a mask with an envelope around a mask", masked(81, envelope(mask())), false, 100),
        ("a Repeat", grid(text(61, 10.0)), false, 1000),
        ("a mask in a Repeat with an effect", offset(grid(mask())), false, 1000),
        ("an envelope around an Intertwine", envelope(woven(text(62, 10.0))), false, 200),
        ("a mask in an Intertwine with an effect", offset(woven(mask())), false, 200),
        ("a mask in a nested instance in perspective", beside, false, 100),
        ("a blend", Node::new(NodeId(68), blended), false, 500),
        ("an envelope around a blend of type to ten paths", envelope(Node::new(NodeId(68), shared)), false, 1100),
    ];
    for (what, member, offset, characters) in cases {
        let (fits, used, size, typed) = drawn(&member, offset, 100_000);
        assert!(fits && used >= characters && size > 1 && !typed, "{what}: {fits} {used} {size} {typed}");
        assert_eq!(drawn(&member, offset, characters - 1), (false, 0, 1, false), "{what}: refused before the type is outlined");
    }
    // The type in the mask in the envelope counts before the evaluation, that in the mask beside it after.
    let both = Node::group(NodeId(84), vec![Arc::new(envelope(mask())), Arc::new(masked(85, words(86, 10.0, 3000)))]);
    let (fits, used, _, typed) = drawn(&both, false, 100_000);
    assert!(fits && !typed, "{fits} {typed}");
    assert!((3100..6000).contains(&used), "the type in each mask counts once: {used}");
    assert!(!drawn(&both, false, 3099).0, "the type in both masks counts");
}

/// A tight plane budget refuses copies that run now and leaves a 3D group's copies for later.
#[test]
fn flat_art_on_a_plane_leaves_the_copies_of_a_solid_for_later() {
    let plane = craft_geom::Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.001, 0.0, 1.0]]);
    let draw = |member: Node, mut left| {
        let mut flat = with(Node::group(NodeId(50), vec![Arc::new(member)]), "path.offsetPath", json!({"offset": 1}));
        let nodes = crate::reshape::SymbolNodes::default();
        let result = vectorcraft_doc::live::with_inner_placement_work(&mut left, || {
            (crate::reshape::draw_instance_on_plane(None, &mut flat, plane, &nodes, false), 0)
        });
        (result.is_some_and(|(done, _)| done), left, flat)
    };
    let squares = [rect(31, 0.0, 0.0, 10.0, 10.0, 0.0), rect(32, 20.0, 0.0, 30.0, 10.0, 0.0)];
    let params = json!({"moveH": 1, "copies": 20});
    let group = with(Node::group(NodeId(51), squares.clone().map(Arc::new).into()), "distort.transform", params.clone());
    let (done, left, _) = draw(group.clone(), 8);
    assert!(!done && left == 8, "the group is refused before making copies");

    let (done, _, flat) = draw(with(group, EXTRUDE, json!({})), 8);
    assert!(done, "the 3D group's copies can run later");
    let solid = &flat.children().unwrap()[0];
    assert!(solid.appearance.effects.iter().any(|e| e.visible && e.id == "distort.transform"));

    let member = with(squares[0].clone(), "distort.transform", json!({"moveH": 1, "copies": 20, "strokes": true}));
    let (done, left, _) = draw(member, 8);
    assert!(!done && left == 8, "the path is refused before making its own copies");
}

/// Art on a plane that is left out for its number of copies is told to the evaluation around it.
#[test]
fn flat_art_left_out_for_its_copies_is_a_generation_refusal() {
    use vectorcraft_doc::live::generation_refusals;
    let refused = |copies: u32| {
        let params = json!({"moveH": 1, "copies": copies});
        let squares = [rect(31, 0.0, 0.0, 10.0, 10.0, 0.0), rect(32, 20.0, 0.0, 30.0, 10.0, 0.0)];
        let mut n = Node::group(NodeId(50), squares.into_iter().map(Arc::new).collect());
        n = with(with(n, "distort.transform", params.clone()), "distort.transform", params);
        n.extras_mut().flat_of = Some(Box::new(craft_geom::Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.001, 0.0, 1.0]])));
        let before = generation_refusals();
        let art = crate::reshape::flat_art_drawn(None, &Node::group(NodeId(49), vec![Arc::new(n)])).unwrap();
        (generation_refusals() > before, art.children().unwrap()[0].count_with_masks() == 1)
    };
    assert_eq!(refused(3), (false, false));
    assert_eq!(refused(1000), (true, true));
}

/// Art on a plane that a limit leaves out of a group with a 3D effect stays out of what an envelope bends:
/// the baked art is there without it, so the envelope does not bend the source art in its place.
#[test]
fn flat_art_left_out_of_a_solid_is_left_out_of_the_baked_art() {
    let d = document();
    let extruded_with = |copies: u32, visible: bool| {
        let params = json!({"moveH": 1, "copies": copies});
        let mut n = Node::group(NodeId(50), vec![Arc::new(rect(31, 0.0, 0.0, 10.0, 10.0, 0.0))]);
        n = with(with(n, "distort.transform", params.clone()), "distort.transform", params);
        n.extras_mut().flat_of = Some(Box::new(craft_geom::Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.001, 0.0, 1.0]])));
        n.visible = visible;
        with(Node::group(NodeId(49), vec![Arc::new(n)]), EXTRUDE, json!({}))
    };
    let extruded = |copies| extruded_with(copies, true);
    let baked = |copies: u32| {
        let art = crate::bake::bake_appearance(Some(&d), &extruded(copies)).expect("art to bend instead of the group");
        let mut paths = 0;
        art.walk(&mut |c| paths += usize::from(matches!(c.kind, NodeKind::Path { .. })));
        paths
    };
    assert!(baked(3) > 0, "the solid of the copies");
    assert_eq!(baked(1000), 0, "nothing is left to make a solid of");
    let whole = |n: Node| crate::try_whole_effects(|| crate::bake::bake_appearance(Some(&d), &n)).is_ok();
    assert_eq!((whole(extruded(3)), whole(extruded(1000))), (true, false), "an edit that expands the art fails instead of losing it");
    assert!(whole(extruded_with(1000, false)), "hidden art draws nothing to lose");
}

/// Each piece of a gradient mesh builds a solid of its own: a patch whose color hardly changes gives a
/// few pieces and a uniform one a single piece, all with the paint of the mesh there.
#[test]
fn a_gradient_meshs_solids_are_those_of_its_pieces() {
    let d = document();
    let n = with(mesh(20, 1, 2, |x| if x < 105.0 { 0.5 + 1.5 / 255.0 } else { 0.5 }), ROTATE, front());
    let faces = faces(&solid_art_in(Some(&d), &n).unwrap());
    let is = |b: Rect| faces.iter().filter(|f| close(**f, b, 0.1)).count();
    for (x, y) in [(100.0, 100.0), (105.0, 100.0), (100.0, 105.0), (105.0, 105.0)] {
        assert!(is(Rect::new(x, y, x + 5.0, y + 5.0)) > 0, "a quarter of the graded patch at ({x}, {y}): {faces:?}");
    }
    assert!(is(Rect::new(110.0, 100.0, 120.0, 110.0)) > 0, "the uniform patch: {faces:?}");
}

/// A gradient mesh of more pieces than a 3D effect takes is refused before any piece is made, whether
/// its patches alone or only the pieces they are cut into pass the limit, and so is the group it
/// expands into. The meshes of a group share the limit.
#[test]
fn a_gradient_mesh_past_the_limit_is_refused_before_its_pieces_are_made() {
    let d = document();
    let patches = mesh(20, 65, 64, |_| 0.5);
    let pieces = mesh(20, 9, 9, |x| ((x - 100.0) / 90.0) as f32);
    let half = |id: u64| Arc::new(mesh(id, 40, 60, |_| 0.5));
    let shared = Node::group(NodeId(30), vec![half(31), half(32)]);
    for id in TYPES {
        for (what, n, most) in [("patches", &patches, 1), ("pieces", &pieces, 1), ("two meshes", &shared, 2 * 2400 + 5)] {
            let n = with(n.clone(), id, json!({}));
            let err = validate_three_d_in(Some(&d), &n, id, &json!({})).unwrap_err();
            assert!(err.contains("takes at most 4096 objects"), "{id}, {what}: {err}");
            let work = source::WORK.with(std::cell::Cell::get);
            assert!(work <= most, "{id}, {what}: {work}");
            assert!(art(&d, &n, id).is_none(), "{id}, {what}");
        }
        let expanded = with(crate::expanded_live_group(Some(&d), &pieces), id, json!({}));
        let err = validate_three_d_in(Some(&d), &expanded, id, &json!({})).unwrap_err();
        assert!(err.contains("takes at most 4096 objects"), "{id}: {err}");
    }
}

/// An Intertwine whose members and raised copies hold more objects than the work limit is refused
/// before any of them is copied.
#[test]
fn an_intertwine_past_the_work_limit_is_refused_before_its_members_are_copied() {
    let d = document();
    let mut member = Node::group(NodeId(21), (0..100).map(|i| Arc::new(rect(100 + i, 0.0, 0.0, 10.0, 10.0, 0.0))).collect());
    member.extras_mut().intertwine_tiers = (0..2700).map(|_| shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0))).collect();
    let n = with(Node::new(NodeId(20), NodeKind::Intertwine { children: vec![Arc::new(member)] }), EXTRUDE, json!({}));
    let err = validate_three_d_in(Some(&d), &n, EXTRUDE, &json!({})).unwrap_err();
    assert!(err.contains("hold too many objects"), "{err}");
    let work = source::WORK.with(std::cell::Cell::get);
    assert_eq!(work, 1, "only the Intertwine itself is visited");
    assert!(solid_art_in(Some(&d), &n).is_none());
}

/// The names of the patterns that paint the shapes in `n`.
fn patterns(n: &Node) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    n.walk(&mut |c| {
        out.extend(c.appearance.items.iter().filter_map(|item| match item.paint() {
            Paint::Pattern { pattern, .. } => Some(pattern.clone()),
            _ => None,
        }));
    });
    out
}

/// The faces of `n`, an object of `d` with no 3D effect, turned to the viewer.
fn front_faces(d: &Document, n: &Node) -> Vec<Rect> {
    let n = with(n.clone(), ROTATE, front());
    assert_eq!(validate_three_d_in(Some(d), &n, ROTATE, &json!({})), Ok(()));
    faces(&solid_art_in(Some(d), &n).unwrap())
}

/// `drawn` holds the boxes `expected` and no others, in any order.
fn assert_faces(drawn: &[Rect], expected: &[Rect], what: &str) {
    assert_eq!(drawn.len(), expected.len(), "{what}: {drawn:?}");
    let mut left = drawn.to_vec();
    for b in expected {
        let at = left.iter().position(|a| close(*a, *b, 0.1));
        left.remove(at.unwrap_or_else(|| panic!("{what}: no face at {b:?}: {drawn:?}")));
    }
}

/// The solids of a placed document use the symbols and patterns of its file, also where the document
/// it is placed in has others of the same names, and the art after it uses the document's again. The
/// document commands build from holds the pattern its faces name.
#[test]
fn a_placed_documents_solids_use_the_symbols_and_patterns_of_its_file() {
    let tile = |side: f64| PatternDef { tile: Rect::new(0.0, 0.0, side, side), ..PatternDef::new("Tile", vec![]) };
    let tiled = |id: u64, r: Rect| {
        let fill = vectorcraft_doc::pattern::pattern_paint("Tile");
        Arc::new(Node::path(NodeId(id), shapes::rectangle(r), Appearance::basic(fill, Paint::None, 0.0)))
    };
    let mut d = document();
    d.patterns.push(tile(50.0));
    let mut file = Document::new(40.0, 30.0);
    file.symbols.push(Symbol { dynamic: false, name: "Box".into(), art: Arc::new(rect(0, 0.0, 0.0, 10.0, 20.0, 0.0)) });
    file.patterns.push(tile(5.0));
    let shown = Node::group(NodeId(0), vec![Arc::new(instance(0, "Box", Affine::IDENTITY)), tiled(0, Rect::new(20.0, 0.0, 40.0, 30.0))]);
    let p = placement("solid-same-names");
    let placed = place(&mut d, &p, 20, (file, shown));

    let (own, other) = (Rect::new(100.0, 100.0, 110.0, 120.0), Rect::new(120.0, 100.0, 140.0, 130.0));
    assert_faces(&front_faces(&d, &placed), &[own, other], "alone");
    let after = instance(30, "Box", Affine::translate((500.0, 0.0)));
    let group = Node::group(NodeId(40), vec![Arc::new(placed.clone()), Arc::new(after.clone())]);
    let expected = [vec![own, other], front_faces(&d, &after)].concat();
    assert_faces(&front_faces(&d, &group), &expected, "before an instance of the document's symbol");

    let n = with(placed, EXTRUDE, json!({}));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n.clone()).unwrap();
    let within = three_d_document(&d, [&n]);
    let named = patterns(&solid_art_in(Some(&within), &n).unwrap());
    assert_eq!(named.iter().map(String::as_str).collect::<Vec<_>>(), ["placed:solid-same-names/Tile"]);
    assert_eq!(within.pattern("placed:solid-same-names/Tile").map(|p| p.tile.width()), Some(5.0), "the pattern of the file");
    assert!(d.pattern("placed:solid-same-names/Tile").is_none(), "the document keeps its own patterns only");
}

/// The document that commands build the solids of an object in holds the file that the object shows, in a
/// group too, and those placed in the symbols. A file that only another object places is left out.
#[test]
fn only_the_files_that_the_objects_show_are_mounted_for_their_solids() {
    let mut d = document();
    let [shown, other, held] =
        [("mounted-shown", 20), ("mounted-other", 21), ("mounted-symbol", 22)].map(|(key, id)| placed_document(&mut d, id, key));
    d.symbols.push(Symbol { dynamic: false, name: "Held".into(), art: Arc::new(held) });
    let shown = with(Node::group(NodeId(23), vec![Arc::new(shown)]), EXTRUDE, json!({}));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, shown.clone()).unwrap();
    d.insert(Some(layer), 1, other).unwrap();
    let mounted =
        |within: &Document| ["mounted-shown", "mounted-other", "mounted-symbol"].map(|key| within.mounted_placement(&placement(key)).is_some());
    assert_eq!(mounted(&three_d_document(&d, [&shown])), [true, false, true]);
    assert_eq!(mounted(&d.with_placed_art()), [true; 3], "output mounts all of them");
    assert_eq!(mounted(&three_d_document(&d, [&rect(24, 0.0, 0.0, 10.0, 10.0, 0.0)])), [false; 3], "nothing for an object without a file");
}

/// A file placed in a placed file, and one in the art of a symbol of a placed file, build the solids
/// of their art.
#[test]
fn the_files_placed_in_a_placed_file_build_solids() {
    for (key, in_symbol) in [("solid-outer", false), ("solid-outer-symbol", true)] {
        let mut d = document();
        let mut inner = placement("solid-inner");
        inner.xf = Affine::scale(0.5);
        let mut file = Document::new(40.0, 30.0);
        // Read under the name it has in the document that shows the outer file.
        let held = inner.within(&placement(key), None);
        let small = Node::group(NodeId(0), vec![Arc::new(rect(0, 0.0, 0.0, 40.0, 30.0, 0.0))]);
        place(&mut Document::new(0.0, 0.0), &held, 0, (Document::new(40.0, 30.0), small));
        file.images.insert(inner.key.clone(), vectorcraft_doc::ImageBlob::new("application/json", held.key.as_bytes().to_vec()));
        let inner = Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(inner)));
        let shown = if in_symbol {
            file.symbols.push(Symbol { dynamic: false, name: "Box".into(), art: Arc::new(inner) });
            instance(0, "Box", Affine::IDENTITY)
        } else {
            inner
        };
        let art = Node::group(NodeId(0), vec![Arc::new(shown), Arc::new(rect(0, 30.0, 0.0, 40.0, 30.0, 0.0))]);
        let placed = place(&mut d, &placement(key), 20, (file, art));
        let expected = [Rect::new(100.0, 100.0, 120.0, 115.0), Rect::new(130.0, 100.0, 140.0, 130.0)];
        assert_faces(&front_faces(&d, &placed), &expected, key);
    }
}

/// Art that the crop of a placed document cuts builds the solid of the part inside it, at the size
/// and place of the placement.
#[test]
fn a_cropped_placed_documents_solids_stay_inside_the_crop() {
    let mut d = document();
    let clip = clip_group(0, Rect::new(0.0, 0.0, 40.0, 30.0), rect(0, 20.0, -50.0, 90.0, 10.0, 0.0));
    let mut p = placement("solid-cropped");
    p.xf = Affine::translate((100.0, 100.0)) * Affine::scale(2.0);
    let placed = place(&mut d, &p, 20, (Document::new(40.0, 30.0), clip));
    assert_faces(&front_faces(&d, &placed), &[Rect::new(140.0, 100.0, 180.0, 120.0)], "cropped");
}

/// A placed document whose art holds more objects than the work limit is refused before any of the art
/// is copied, and so is one placed in another file.
#[test]
fn a_placed_document_past_the_work_limit_is_refused_before_its_art_is_copied() {
    let mut d = document();
    let row = Arc::new(Node::group(NodeId(0), (0..512).map(|_| Arc::new(rect(0, 0.0, 0.0, 10.0, 10.0, 0.0))).collect()));
    let full = Node::group(NodeId(0), vec![row; source::MAX_WORK / 512]);
    assert!(full.count_with_masks() > source::MAX_WORK);
    let outer = placement("solid-past-limit-outer");
    let inner = placement("solid-past-limit-inner");
    place(&mut Document::new(0.0, 0.0), &inner.within(&outer, None), 0, (Document::new(40.0, 30.0), full.clone()));
    let mut file = Document::new(40.0, 30.0);
    file.images.insert(inner.key.clone(), vectorcraft_doc::ImageBlob::new("application/json", inner.within(&outer, None).key.into_bytes()));
    let holds = Node::group(NodeId(0), vec![Arc::new(Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(inner))))]);
    let nested = place(&mut d, &outer, 21, (file, holds));
    let alone = place(&mut d, &placement("solid-past-limit"), 20, (Document::new(40.0, 30.0), full));
    // The nested file is reached through the outer placed document, the two objects of its art
    // evaluated and listed, and the inner placed document.
    for (what, placed, most) in [("alone", alone, 1), ("in another file", nested, 8)] {
        for id in TYPES {
            let n = with(placed.clone(), id, json!({}));
            let err = validate_three_d_in(Some(&d), &n, id, &json!({})).unwrap_err();
            assert!(err.contains("hold too many objects"), "{id}, {what}: {err}");
            let work = source::WORK.with(std::cell::Cell::get);
            assert!(work <= most, "{id}, {what}: {work}");
            assert!(art(&d, &n, id).is_none(), "{id}, {what}");
        }
    }
}

/// A placed document whose art holds an image is refused with that file and Image Trace named, also
/// when another placed file shows it, and one whose file isn't read with the file named, alone, in a
/// group and in an Intertwine. Each draws as without the effect.
#[test]
fn a_placed_document_with_an_image_or_no_file_is_refused_by_name() {
    let mut d = document();
    let pictured = Node::group(NodeId(0), vec![Arc::new(rect(0, 0.0, 0.0, 10.0, 10.0, 0.0)), Arc::new(image(0))]);
    let (outer, inner) = (placement("solid-image-outer"), placement("solid-image-inner"));
    place(&mut document(), &inner.within(&outer, None), 0, (Document::new(40.0, 30.0), pictured.clone()));
    let mut file = Document::new(40.0, 30.0);
    file.images.insert(inner.key.clone(), vectorcraft_doc::ImageBlob::new("application/json", inner.within(&outer, None).key.into_bytes()));
    let holds = plain_group(0, vec![Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(inner)))]);
    let nested = place(&mut d, &outer, 42, (file, holds));
    let pictured = place(&mut d, &placement("solid-image"), 42, (Document::new(40.0, 30.0), pictured));
    let missing = Node::new(NodeId(42), NodeKind::PlacedDocument(Box::new(placement("solid-missing"))));
    let traced =
        |file: &str| format!("an image in the placed document \"{file}.vectorcraft\": trace it first with Object › Image Trace › Make in that file.");
    let cases = [
        (pictured, traced("solid-image")),
        (nested, traced("solid-image-inner")),
        (missing, "the placed document \"solid-missing.vectorcraft\": its file isn't read".to_string()),
    ];
    for (placed, message) in &cases {
        let group = Node::group(NodeId(40), vec![Arc::new(rect(41, 0.0, 0.0, 10.0, 10.0, 0.0)), Arc::new(placed.clone())]);
        let woven = Node::new(NodeId(40), NodeKind::Intertwine { children: vec![Arc::new(placed.clone())] });
        for id in TYPES {
            for n in [placed, &group, &woven] {
                let n = with(n.clone(), id, json!({}));
                let err = validate_three_d_in(Some(&d), &n, id, &json!({})).unwrap_err();
                assert!(err.contains(message.as_str()), "{id}: {err}");
                assert!(art(&d, &n, id).is_none(), "{id}");
            }
        }
    }
}

/// An envelope around a placed document whose file isn't read, or is shown by its saved preview, is
/// refused with the file named, also when a symbol, another placed file or a pattern whose tiles it
/// bends shows the placed document. One that doesn't show in the bent art refuses nothing.
#[test]
fn a_placed_document_without_its_file_in_an_envelope_is_refused_by_name() {
    let mut d = document();
    let missing = |id: u64| Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(placement("bent-missing"))));
    let square = || rect(41, 100.0, 100.0, 140.0, 130.0, 0.0);
    d.symbols.push(Symbol { dynamic: false, name: "Missing".into(), art: Arc::new(missing(0)) });
    let previewed = PlacedDocument { key: "bent-previewed".into(), ..placement("bent-missing") };
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbImage::new(2, 2).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let mut blob = vectorcraft_doc::ImageBlob::new("application/json", b"no file".to_vec());
    blob.proxy = Some(Arc::new(png.into_inner()));
    assert!(vectorcraft_doc::placed_document::read_saved_preview(&previewed, &blob).is_some_and(|read| read.is_preview()));
    d.images.insert(previewed.key.clone(), blob);
    let previewed = Node::new(NodeId(42), NodeKind::PlacedDocument(Box::new(previewed)));
    let tiled = |name: &str| {
        let fill = vectorcraft_doc::pattern::pattern_paint(name);
        Node::path(NodeId(42), shapes::rectangle(Rect::new(100.0, 100.0, 140.0, 130.0)), Appearance::basic(fill, Paint::None, 0.0))
    };
    let hidden = || Node { visible: false, ..missing(42) };
    d.patterns.push(PatternDef::new("Shown", vec![Arc::new(square()), Arc::new(missing(0))]));
    d.patterns.push(PatternDef::new("Hidden", vec![Arc::new(square()), Arc::new(hidden())]));
    let outer = plain_group(0, vec![square(), missing(0)]);
    let outer = place(&mut d, &placement("bent-outer"), 42, (Document::new(40.0, 30.0), outer));
    let empty = place(&mut d, &placement("bent-empty"), 42, (Document::new(40.0, 30.0), plain_group(0, vec![])));
    let clipped_by = |clip: Node| Node::new(NodeId(43), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(square())], clip: true });
    let clip = rect(44, 200.0, 200.0, 220.0, 220.0, 0.0);
    let outside = Node::new(NodeId(43), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(missing(42))], clip: true });
    let cases = [
        ("a placed document", missing(42), true),
        ("one in a group", plain_group(43, vec![missing(42)]), true),
        ("one in an envelope", arc(43, vec![missing(42)]), true),
        ("one in a symbol", instance(43, "Missing", Affine::IDENTITY), true),
        ("one in a placed file", outer, true),
        ("one shown by its preview", previewed, true),
        ("one in the tiles of a pattern fill", tiled("Shown"), true),
        ("one in the tiles of a clipping path", clipped_by(tiled("Shown")), true),
        ("a hidden one", hidden(), false),
        ("a hidden one in the tiles of a pattern fill", tiled("Hidden"), false),
        ("one that clips", clipped_by(missing(42)), false),
        ("one outside the clipping path around it", outside, true),
        ("a file without art", empty, false),
    ];
    for (what, member, refused) in cases {
        // Revolve takes fewer steps around, which leaves room for the edges of bent pattern tiles.
        for (id, params) in [(EXTRUDE, json!({})), (crate::REVOLVE, json!({"segments": 8}))] {
            let mut n = with(arc(40, vec![square(), member.clone()]), id, params.clone());
            if let NodeKind::Envelope { options, .. } = &mut n.kind {
                (options.distort_appearance, options.distort_pattern_fills) = (true, true);
            }
            let result = validate_three_d_in(Some(&d), &n, id, &params);
            let named = result.as_ref().is_err_and(|e| e.contains("the placed document \"bent-missing.vectorcraft\": its file isn't read"));
            assert_eq!((result.is_err(), named), (refused, refused), "{id}: {what}: {result:?}");
            assert_eq!(art(&d, &n, id).is_none(), refused, "{id}: {what}");
        }
    }
}

/// Outline mode shows a placed document as its box crossed from corner to corner, which builds no
/// solid.
#[test]
fn the_crossed_box_of_a_placed_document_builds_no_solid() {
    let mut d = document();
    let n = with(placed_document(&mut d, 20, "solid-crossed"), EXTRUDE, json!({}));
    assert!(solid_art_in(Some(&d), &n).is_some());
    let _crossed = vectorcraft_doc::placed_document::Crossed::set(true);
    assert!(solid_art_in(Some(&d), &n).is_none());
}

/// An envelope around a Repeat of more copies, a blend of more steps, or a gradient mesh of more
/// patches, than a 3D effect takes is refused before any is made, however deep in the envelope it
/// is. A hidden one doesn't count, nor do the copies of a hidden source.
#[test]
fn an_envelope_around_too_many_copies_is_refused_before_they_are_made() {
    let d = document();
    let grid = |id: u64, source: Node, rows: u32, cols: u32| {
        let mut spec = RepeatSpec::grid(vec![Arc::new(source)], 1.0, 1.0);
        let RepeatKind::Grid { rows: r, cols: c, .. } = &mut spec.kind else { panic!("a grid") };
        (*r, *c) = (rows, cols);
        Node::new(NodeId(id), NodeKind::Repeat(spec))
    };
    let square = || rect(21, 0.0, 0.0, 10.0, 10.0, 0.0);
    let many = || grid(22, square(), 70, 70);
    let keys = (0..6).map(|i| Arc::new(rect(31 + i, 100.0 * i as f64, 0.0, 100.0 * i as f64 + 40.0, 40.0, 0.0))).collect();
    let spec = BlendSpec { spacing: BlendSpacing::Steps(1000), ..Default::default() };
    let steps = Node::new(NodeId(30), NodeKind::Blend { children: keys, spec: Box::new(spec) });
    let cases = [
        ("a Repeat", many()),
        ("a Repeat in a group", Node::group(NodeId(23), vec![Arc::new(many())])),
        ("a Repeat in an envelope", arc(24, vec![many()])),
        ("a Repeat in a Repeat", grid(25, grid(22, square(), 40, 40), 1, 3)),
        ("a Repeat in an Intertwine", Node::new(NodeId(26), NodeKind::Intertwine { children: vec![Arc::new(many())] })),
        ("a blend", steps),
        ("a gradient mesh", mesh(27, 65, 64, |_| 0.5)),
        ("a Repeat of a gradient mesh", grid(25, mesh(27, 40, 40, |_| 0.5), 1, 3)),
    ];
    for (what, content) in cases {
        let n = with(arc(20, vec![content]), EXTRUDE, json!({}));
        let err = validate_three_d_in(Some(&d), &n, EXTRUDE, &json!({})).unwrap_err();
        assert!(err.contains("takes at most 4096 objects"), "{what}: {err}");
        assert_eq!(source::WORK.with(std::cell::Cell::get), 1, "{what}: only the envelope itself is visited");
    }
    let mut hidden = many();
    hidden.visible = false;
    let mut source = square();
    source.visible = false;
    for (what, content) in [("a hidden Repeat", hidden), ("a Repeat of a hidden object", grid(22, source, 70, 70))] {
        let n = with(arc(20, vec![square(), content]), EXTRUDE, json!({}));
        assert_eq!(validate_three_d_in(Some(&d), &n, EXTRUDE, &json!({})), Ok(()), "{what}");
    }
}

/// Counted before an envelope is evaluated, a Repeat's copies hold the steps of a blend in it that
/// has a number of steps of its own. The steps of another blend depend on how a copy is turned and
/// scaled, so only its keys count. A Repeater's copy counts once, and not at all when one of its
/// sources is hidden. A gradient mesh counts its patches, an Intertwine its members and a Shaper
/// group the shapes it draws.
#[test]
fn the_objects_counted_before_an_envelope_is_evaluated_are_the_fewest_it_leaves() {
    let d = document();
    let counted = |n: Node| vectorcraft_doc::fewest_solid_members(Some(&d), &[Arc::new(n)], 0, false).0;
    let fewest = |spec: &RepeatSpec| counted(repeat(spec.clone()));
    let smooth = || {
        let mut n = blend(30, 3);
        let NodeKind::Blend { spec, .. } = &mut n.kind else { panic!("a blend") };
        spec.spacing = BlendSpacing::SmoothColor;
        n
    };
    assert!(counted(smooth()) > 2, "steps of its own outside a Repeat");
    assert_eq!(fewest(&RepeatSpec::radial(vec![Arc::new(smooth())], 8, None)), 8 * 2);
    assert_eq!(fewest(&RepeatSpec::radial(vec![Arc::new(blend(30, 3))], 8, None)), 8 * 5);
    let repeater = |sources: Vec<Node>| {
        let boundary = Arc::new(rect(40, 0.0, 0.0, 900.0, 900.0, 0.0));
        RepeatSpec::repeater(sources.into_iter().map(Arc::new).collect(), boundary)
    };
    // Two keys and three steps.
    let grid = RepeatSpec::grid(vec![Arc::new(blend(30, 3))], 0.0, 0.0);
    assert_eq!(fewest(&grid), 5 * grid.instances(Some(&d)));
    let one = repeater(vec![blend(30, 3)]);
    let copies = one.instances(Some(&d));
    assert!(copies > 1, "{copies}");
    assert_eq!(fewest(&one), copies);
    let mut hidden = rect(35, 0.0, 0.0, 40.0, 40.0, 0.0);
    hidden.visible = false;
    assert_eq!(fewest(&repeater(vec![blend(30, 3), hidden])), 0);
    // The original shapes of a Shaper group are not drawn.
    let square = |id| rect(id, 0.0, 0.0, 40.0, 40.0, 0.0);
    assert_eq!(counted(shaper_group(36, vec![square(37), square(38)], vec![square(39)])), 1);
    assert_eq!(counted(mesh(50, 2, 3, |_| 0.5)), 6, "a piece for each patch");
    let mut mask = square(70);
    mask.set_clipping_path(true);
    let members = [Arc::new(mask), Arc::new(mesh(71, 2, 3, |_| 0.5))];
    let clipping = |children: Vec<Arc<Node>>| Node::new(NodeId(72), NodeKind::Group { children, clip: true });
    assert_eq!(counted(clipping(members.to_vec())), 6, "a clip group: what it clips");
    assert_eq!(counted(clipping(members.into_iter().rev().collect())), 6, "the same with the clipping path on top");
    assert_eq!(counted(intertwine(50)), 2, "the members, without the raised part");
    let mut compound = Node::group(NodeId(60), vec![Arc::new(square(61)), Arc::new(square(62))]);
    compound.extras_mut().compound_shape = true;
    assert_eq!(counted(compound.clone()), 2, "a compound shape without paint: its members");
    compound.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    assert_eq!(counted(compound), 0, "a painted compound shape, whose members may leave no area");
}

/// The solids of a live object or a symbol instance that an envelope with Distort Appearance bends
/// show through each other, whatever the Knockout Group of the object; those of a group keep the
/// group's setting.
#[test]
fn baked_solids_of_live_objects_and_instances_never_knock_each_other_out() {
    use vectorcraft_doc::Knockout;
    let mut d = document();
    let mut sources = live_sources(&mut d, "solid-baked-source");
    let knocking = |n: &Node, id: &str| {
        let mut n = with(n.clone(), id, json!({}));
        n.knockout = Knockout::On;
        crate::bake_appearance(Some(&d), &n).unwrap().knockout
    };
    sources.extend([("blend", blend(20, 3)), ("symbol instance", instance(30, "Box", Affine::IDENTITY))]);
    let group = Node::group(NodeId(40), vec![Arc::new(rect(41, 0.0, 0.0, 50.0, 50.0, 0.0))]);
    for id in TYPES {
        for (what, n) in &sources {
            assert_eq!(knocking(n, id), Knockout::Off, "{id} on the {what}");
        }
        assert_eq!(knocking(&group, id), Knockout::On, "{id} on a group");
    }
}

#[test]
fn images_are_refused_alone_and_in_a_group_with_image_trace_named() {
    let d = document();
    for id in TYPES {
        for n in [
            with(image(50), id, json!({})),
            with(Node::group(NodeId(51), vec![Arc::new(rect(52, 0.0, 0.0, 10.0, 10.0, 0.0)), Arc::new(image(53))]), id, json!({})),
            with(clip_group(60, Rect::new(0.0, 0.0, 10.0, 10.0), image(62)), id, json!({})),
        ] {
            let err = validate_three_d_in(Some(&d), &n, id, &json!({})).unwrap_err();
            assert!(err.contains("Object › Image Trace › Make"), "{id}: {err}");
            assert!(art(&d, &n, id).is_none(), "{id}");
            assert!(three_d_meshes_in(Some(&d), &n).is_err_and(|e| e.contains("Image Trace")), "{id}");
        }
        // An image wholly outside the clip, alone or in a group, shows nothing and is left out;
        // one the clip shows part of is refused.
        let clip = Rect::new(100.0, 100.0, 150.0, 150.0);
        let masked = |inside: bool| {
            let mut img = image(63);
            if let NodeKind::Image(i) = &mut img.kind {
                i.xf = Affine::translate(if inside { (95.0, 95.0) } else { (300.0, 300.0) });
            }
            img
        };
        for img in [masked(false), Node::group(NodeId(64), vec![Arc::new(masked(false))])] {
            let children = vec![Arc::new(clipping_path(61, clip)), Arc::new(rect(62, 100.0, 100.0, 200.0, 200.0, 0.0)), Arc::new(img)];
            let n = with(Node::new(NodeId(60), NodeKind::Group { children, clip: true }), id, json!({}));
            assert_eq!(validate_three_d_in(Some(&d), &n, id, &json!({})), Ok(()), "{id}");
            assert!(art(&d, &n, id).is_some(), "{id}");
        }
        let partly = with(clip_group(60, clip, masked(true)), id, json!({}));
        assert!(validate_three_d_in(Some(&d), &partly, id, &json!({})).is_err_and(|e| e.contains("Image Trace")), "{id}");
        // An effect on the image, or on a group holding it, can move it into the clip: refused.
        let moved = |n: Node| with(n, "distort.transform", json!({"moveH": -200.0, "moveV": -200.0}));
        for img in [moved(masked(false)), moved(Node::group(NodeId(64), vec![Arc::new(masked(false))]))] {
            let n = with(clip_group(60, clip, img), id, json!({}));
            assert!(validate_three_d_in(Some(&d), &n, id, &json!({})).is_err_and(|e| e.contains("Image Trace")), "{id}");
        }
        // A hidden image is not drawn, so it builds nothing and refuses nothing.
        let mut hidden = image(53);
        hidden.visible = false;
        let g = with(Node::group(NodeId(51), vec![Arc::new(rect(52, 0.0, 0.0, 10.0, 10.0, 0.0)), Arc::new(hidden)]), id, json!({}));
        assert_eq!(validate_three_d_in(Some(&d), &g, id, &json!({})), Ok(()), "{id}");
    }
}

/// A clipping group: `art` inside a clipping path of `path` filled under `rule`.
fn shaped_clip_group(id: u64, path: PathData, rule: FillRule, art: Vec<Node>) -> Node {
    let mut clipping = Node::path(NodeId(id + 1), path, Appearance::default());
    if let NodeKind::Path { clipping: c, rule: r, .. } = &mut clipping.kind {
        *c = true;
        *r = rule;
    }
    let children = std::iter::once(clipping).chain(art).map(Arc::new).collect();
    Node::new(NodeId(id), NodeKind::Group { children, clip: true })
}

/// An image `width` by `height` pixels placed by `xf`.
fn placed(id: u64, width: u32, height: u32, xf: Affine) -> Node {
    let mut img = image(id);
    if let NodeKind::Image(i) = &mut img.kind {
        i.width = width;
        i.height = height;
        i.xf = xf;
    }
    img
}

#[test]
fn an_image_inside_a_clips_box_but_outside_its_shape_is_left_out() {
    let d = document();
    let circle = || shapes::ellipse(Rect::new(100.0, 100.0, 200.0, 200.0));
    let square = || shapes::rectangle(Rect::new(100.0, 100.0, 150.0, 150.0));
    let at = |x: f64, y: f64| Affine::translate((x, y));
    // Two circles inside each other's clips: they show together only the lens between them.
    let lens = |art: Vec<Node>| {
        let inner = shaped_clip_group(70, shapes::ellipse(Rect::new(120.0, 100.0, 220.0, 200.0)), FillRule::NonZero, art);
        shaped_clip_group(80, shapes::ellipse(Rect::new(80.0, 100.0, 180.0, 200.0)), FillRule::NonZero, vec![inner])
    };
    let mut ring = shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0));
    ring.subpaths.extend(shapes::rectangle(Rect::new(130.0, 130.0, 170.0, 170.0)).subpaths);
    // Turned 45° about its center at (156, 156): its box reaches into the square's corner, and its
    // frame does not.
    let turned = at(156.0, 156.0) * Affine::rotate(std::f64::consts::FRAC_PI_4) * at(-5.0, -5.0);
    // A shown rectangle and an image `w` by `h` at `xf` inside the clipping path `path`.
    let clipped = |path: PathData, rule: FillRule, shown: Rect, (w, h, xf): (u32, u32, Affine)| {
        shaped_clip_group(60, path, rule, vec![rect(62, shown.x0, shown.y0, shown.x1, shown.y1, 0.0), placed(63, w, h, xf)])
    };
    let middle = Rect::new(140.0, 140.0, 160.0, 160.0);
    let band = Rect::new(100.0, 100.0, 110.0, 200.0);
    let left_out = [
        // In the corner of the circle's box, outside the circle.
        ("a circle's corner", clipped(circle(), FillRule::NonZero, middle, (10, 10, at(100.0, 100.0)))),
        ("a turned frame", clipped(square(), FillRule::NonZero, Rect::new(110.0, 110.0, 140.0, 140.0), (10, 10, turned))),
        // Above the lens: inside each circle, outside both at once.
        ("two clips' shared area", lens(vec![rect(62, 145.0, 140.0, 155.0, 160.0, 0.0), placed(63, 8, 3, at(146.0, 100.0))])),
        ("an even-odd hole", clipped(ring.clone(), FillRule::EvenOdd, band, (10, 10, at(140.0, 140.0)))),
    ];
    let shown = [
        ("part of the circle", clipped(circle(), FillRule::NonZero, middle, (10, 10, at(145.0, 145.0)))),
        ("a non-zero hole", clipped(ring, FillRule::NonZero, band, (10, 10, at(140.0, 140.0)))),
        // A strip 0.005 pt wide inside the square still shows.
        ("a narrow strip", clipped(square(), FillRule::NonZero, Rect::new(110.0, 110.0, 140.0, 140.0), (10, 10, at(149.995, 120.0)))),
        ("the lens", lens(vec![rect(62, 145.0, 140.0, 155.0, 160.0, 0.0), placed(63, 8, 3, at(146.0, 108.0))])),
    ];
    for id in TYPES {
        for (what, g) in &left_out {
            let n = with(g.clone(), id, json!({}));
            assert_eq!(validate_three_d_in(Some(&d), &n, id, &json!({})), Ok(()), "{id}: {what}");
            assert!(art(&d, &n, id).is_some(), "{id}: {what} draws");
            assert!(three_d_meshes_in(Some(&d), &n).is_ok_and(|m| !m.is_empty()), "{id}: {what} exports");
        }
        for (what, g) in &shown {
            let n = with(g.clone(), id, json!({}));
            assert!(validate_three_d_in(Some(&d), &n, id, &json!({})).is_err_and(|e| e.contains("Image Trace")), "{id}: {what}");
            assert!(art(&d, &n, id).is_none(), "{id}: {what}");
        }
    }
    // Each frame cut to a clip counts: past the limit the art is refused, never left out unchecked.
    let many: Vec<Node> = std::iter::once(rect(62, 140.0, 140.0, 160.0, 160.0, 0.0))
        .chain((0..=source::MAX_IMAGE_CUTS as u64).map(|i| placed(100 + i, 10, 10, at(100.0, 100.0))))
        .collect();
    let n = with(shaped_clip_group(60, circle(), FillRule::NonZero, many), ROTATE, front());
    assert!(validate_three_d_in(Some(&d), &n, ROTATE, &json!({})).is_err_and(|e| e.contains("too many objects")));
}

/// Symbols `L0` to `L{levels}`: `L0` holds `leaf`, each later one `fan` instances of the one
/// before it.
fn nested_symbols(levels: usize, fan: usize, leaf: Node) -> Document {
    let mut d = document();
    d.symbols.push(Symbol { dynamic: false, name: "L0".into(), art: Arc::new(Node::group(NodeId(0), vec![Arc::new(leaf)])) });
    for level in 1..=levels {
        let below = format!("L{}", level - 1);
        let members = (0..fan).map(|i| Arc::new(instance(0, &below, Affine::translate((i as f64 * 2.0, 0.0))))).collect();
        d.symbols.push(Symbol { dynamic: false, name: format!("L{level}"), art: Arc::new(Node::group(NodeId(0), members)) });
    }
    d
}

#[test]
fn nested_symbol_instances_that_repeat_hidden_art_are_refused_past_the_work_limit() {
    // Four instances at each of ten levels repeat the hidden path about a million times, with no
    // object to count against the 4,096-object limit.
    let mut hidden = rect(0, 0.0, 0.0, 10.0, 10.0, 0.0);
    hidden.visible = false;
    let d = nested_symbols(10, 4, hidden);
    for id in TYPES {
        let n = with(instance(30, "L10", Affine::IDENTITY), id, json!({}));
        let err = validate_three_d_in(Some(&d), &n, id, &json!({})).unwrap_err();
        assert!(err.contains("hold too many objects"), "{id}: {err}");
        assert!(source::WORK.with(std::cell::Cell::get) <= source::MAX_WORK + 1, "{id}: stopped at the limit");
        assert!(art(&d, &n, id).is_none(), "{id}");
        assert!(three_d_meshes_in(Some(&d), &n).is_err(), "{id}");
    }
    // A clipped shape with more strokes than a 3D effect takes objects is refused before its
    // strokes are cut into pieces.
    let mut stroked = rect(12, 100.0, 100.0, 200.0, 200.0, 0.0);
    let strokes = (0..5000).map(|_| AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 2.0))).collect();
    stroked.appearance = Appearance { items: strokes, ..Default::default() }.into();
    let n = with(clip_group(10, Rect::new(100.0, 100.0, 150.0, 200.0), stroked), ROTATE, front());
    let err = validate_three_d_in(Some(&d), &n, ROTATE, &json!({})).unwrap_err();
    assert!(err.contains("takes at most 4096 objects") && !err.contains("on a group"), "{err}");
    // The same nesting with 1,024 visible squares stays far below the limit and builds: each
    // square, group and instance is visited once (an instance twice: listed, then resolved).
    let d = nested_symbols(5, 4, rect(0, 0.0, 0.0, 10.0, 10.0, 0.0));
    let n = with(instance(30, "L5", Affine::IDENTITY), ROTATE, front());
    assert_eq!(validate_three_d_in(Some(&d), &n, ROTATE, &json!({})), Ok(()));
    let work = source::WORK.with(std::cell::Cell::get);
    assert!(work <= 1024 + 1365 * 3, "{work}");
    assert!(solid_art_in(Some(&d), &n).is_some());
}

#[test]
fn a_symbol_holding_more_objects_than_the_work_limit_is_refused_before_its_art_is_placed() {
    let mut d = document();
    let members = (0..=source::MAX_WORK).map(|i| Arc::new(rect(0, i as f64, 0.0, i as f64 + 1.0, 1.0, 0.0))).collect();
    d.symbols.push(Symbol { dynamic: false, name: "Big".into(), art: Arc::new(Node::group(NodeId(0), members)) });
    let n = with(instance(30, "Big", Affine::IDENTITY), EXTRUDE, json!({}));
    let err = validate_three_d_in(Some(&d), &n, EXTRUDE, &json!({})).unwrap_err();
    assert!(err.contains("hold too many objects"), "{err}");
    let work = source::WORK.with(std::cell::Cell::get);
    assert!(work <= 2, "refused before the symbol's art is placed and listed: {work}");
}

/// A compound shape of `members` with a black fill of its own.
fn painted_compound_shape(members: Vec<Node>) -> Node {
    let mut shape = Node::group(NodeId(0), members.into_iter().map(Arc::new).collect());
    shape.extras_mut().compound_shape = true;
    shape.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    shape
}

/// The members that compound shapes combine count toward the work limit, and so does the art of a
/// symbol among them, though each shape builds one solid.
#[test]
fn compound_shapes_combining_more_members_than_the_work_limit_are_refused() {
    // Hidden members count without the time it takes to combine them.
    let mut members = vec![rect(0, 0.0, 0.0, 10.0, 10.0, 0.0); 1024];
    for m in members.iter_mut().skip(1) {
        m.visible = false;
    }
    let mut d = document();
    let art = Node::group(NodeId(0), members.iter().cloned().map(Arc::new).collect());
    d.symbols.push(Symbol { dynamic: false, name: "Bars".into(), art: Arc::new(art) });
    let bars = instance(0, "Bars", Affine::IDENTITY);
    for (what, shape) in [("paths", painted_compound_shape(members)), ("a symbol instance", painted_compound_shape(vec![bars]))] {
        let shape = Arc::new(shape);
        let group = |shapes: usize| with(Node::group(NodeId(0), vec![shape.clone(); shapes]), ROTATE, front());
        let refused = |n: &Node| validate_three_d_in(Some(&d), n, ROTATE, &json!({}));
        assert_eq!(refused(&group(2)), Ok(()), "{what}");
        let err = refused(&group(source::MAX_WORK / 1024)).unwrap_err();
        assert!(err.contains("hold too many objects") || err.contains("too complex to combine"), "{what}: {err}");
    }
}

/// The art of a symbol among the members of a compound shape counts its anchors when it is placed, as
/// that of an instance outside one does.
#[test]
fn a_compound_shape_counts_the_anchors_of_the_symbols_it_places() {
    let mut d = document();
    d.symbols.push(Symbol { dynamic: false, name: "Bars".into(), art: Arc::new(bars(0, true)) });
    let steps = |member: Node| {
        let (built, steps) = counted(|| resolve(Some(&d), &painted_compound_shape(vec![member]), "Extrude").is_ok());
        assert!(built);
        steps
    };
    let (path, placed) = (steps(bars(1, true)), steps(instance(1, "Bars", Affine::IDENTITY)));
    // Eighty anchors, of 16 steps each.
    assert!(placed >= path + 80 * 16, "{placed} {path}");
}

/// The copies that 9-slice guides make of a symbol's art among the members of a compound shape count
/// their anchors, with those of the linked opacity mask placed with each copy. The copies share an
/// unlinked mask's art, which counts nothing.
#[test]
fn a_compound_shape_counts_the_copies_in_the_9_slice_cells_of_its_symbols() {
    let mut d = document();
    let mut add = |name: &str, linked: bool| {
        let mut art = rect(0, 0.0, 0.0, 100.0, 100.0, 0.0);
        art.appearance = Appearance::basic(gradient(), Paint::None, 0.0).into();
        let mut mask = vectorcraft_doc::OpacityMask::new(bars(0, false), true);
        mask.linked = linked;
        art.extras_mut().mask = Some(Box::new(mask));
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        d.set_symbol_nine_slice(name, Some(vectorcraft_doc::SymbolNineSlice::default()));
    };
    add("Linked", true);
    add("Unlinked", false);
    let builds = |name: &str| {
        let shape = painted_compound_shape(vec![instance(31, name, Affine::scale(2.0))]);
        resolve(Some(&d), &shape, "Extrude").is_ok()
    };
    let ((placed, linked), (shared, unlinked)) = (counted(|| builds("Linked")), counted(|| builds("Unlinked")));
    assert!(placed && shared);
    // Nine cells, with the 80 anchors of the mask in each, of 16 steps.
    let mask = 80 * 16;
    assert_eq!(linked - unlinked, 9 * mask, "{linked} {unlinked}");
    // Room for the mask of the symbol's own art is not enough for the one in each cell.
    let within = |steps: u64, name: &str| vectorcraft_three_d::within_geometry_work(steps, || builds(name));
    assert!(within(unlinked, "Unlinked"));
    assert!(!within(unlinked + mask, "Linked"));
    assert!(within(linked, "Linked"));
}

/// A 3D effect on a compound shape whose members can't be combined is refused with the reason: the
/// members would build solids the shape does not draw, and leaving the shape out would hide it.
/// One whose members leave no area builds nothing beside other art.
#[test]
fn a_compound_shape_whose_members_cannot_be_combined_is_refused() {
    let square = |x: f64| rect(0, x, 0.0, x + 100.0, 100.0, 0.0);
    let overlapping: Vec<Node> = (0..200).map(|i| square(f64::from(i) * 0.25)).collect();
    // Too far from the origin for the path operations to tell its sides apart.
    let far = rect(0, 1e14, 1e14, 1e14 + 100.0, 1e14 + 100.0, 0.0);
    let mut cutter = square(0.0);
    cutter.extras_mut().shape_mode = vectorcraft_doc::ShapeMode::Subtract;
    let validated = |members: Vec<Node>| {
        let n = with(Node::group(NodeId(0), vec![Arc::new(square(500.0)), Arc::new(painted_compound_shape(members))]), EXTRUDE, json!({}));
        validate_three_d_in(None, &n, EXTRUDE, &json!({}))
    };
    for (what, members) in [("too many overlaps", overlapping), ("refused by the path operations", vec![far])] {
        let err = validated(members).unwrap_err();
        assert!(err.contains("too complex to combine"), "{what}: {err}");
    }
    assert_eq!(validated(vec![square(0.0), cutter]), Ok(()));
    // A visible instance of a symbol the document does not hold, also inside a group, can't take part.
    let mut gone = instance(0, "Gone", Affine::IDENTITY);
    let err = validated(vec![square(0.0), Node::group(NodeId(0), vec![Arc::new(gone.clone())])]).unwrap_err();
    assert!(err.contains("instance of symbol \"Gone\""), "{err}");
    gone.visible = false;
    assert_eq!(validated(vec![square(0.0), gone]), Ok(()));
}

/// Every 3D effect builds from an instance of a symbol whose art's root is hidden, as from one
/// whose root is visible, and leaves out the hidden objects inside the art.
#[test]
fn an_instance_of_a_symbol_whose_root_is_hidden_builds_its_art() {
    let with_root = |visible: bool| {
        let mut d = document();
        let mut inside = rect(0, 200.0, 0.0, 300.0, 100.0, 0.0);
        inside.visible = false;
        let mut root = Node::group(NodeId(0), vec![Arc::new(rect(0, 0.0, 0.0, 100.0, 100.0, 0.0)), Arc::new(inside)]);
        root.visible = visible;
        d.symbols.push(Symbol { dynamic: false, name: "Root".into(), art: Arc::new(root) });
        d
    };
    let (hidden, visible) = (with_root(false), with_root(true));
    for id in TYPES {
        let n = with(instance(30, "Root", Affine::IDENTITY), id, json!({}));
        assert_eq!(validate_three_d_in(Some(&hidden), &n, id, &json!({})), Ok(()), "{id}");
        let built = art(&hidden, &n, id).unwrap_or_else(|| panic!("{id} builds a solid"));
        let want = art(&visible, &n, id).unwrap_or_else(|| panic!("{id} builds a solid from a visible root"));
        assert!(close(bounds(&built), bounds(&want), 1e-9), "{id}");
    }
    let n = with(instance(30, "Root", Affine::IDENTITY), ROTATE, front());
    let shown = bounds(&art(&hidden, &n, ROTATE).unwrap());
    assert!(shown.width() < 150.0, "the hidden square is left out: {shown:?}");
}

/// A gradient fill: a path filled with one is drawn in clip groups where it crosses 9-slice guides.
fn gradient() -> Paint {
    use vectorcraft_doc::color::{Gradient, GradientPaint};
    Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())))
}

/// A document whose symbol "Sliced" has 9-slice guides and holds `count` paths across all of them,
/// each filled with `fill`, and an Extrude on an instance of it at twice its size.
fn sliced(count: usize, fill: impl Fn() -> Paint) -> (Document, Node) {
    let mut d = document();
    let members = (0..count).map(|i| {
        Arc::new(Node::path(NodeId(i as u64 + 1), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(fill(), Paint::None, 0.0)))
    });
    d.symbols.push(Symbol { dynamic: true, name: "Sliced".into(), art: Arc::new(Node::group(NodeId(0), members.collect())) });
    d.set_symbol_nine_slice("Sliced", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let n = with(instance(30, "Sliced", Affine::scale(2.0)), EXTRUDE, json!({}));
    (d, n)
}

#[test]
fn a_symbol_whose_9_slice_guides_would_place_too_many_objects_is_refused_before_its_art_is_placed() {
    // Each gradient path becomes a group of nine clip groups, so the art placed is far past the
    // limit while the symbol itself holds less than a tenth of it.
    let (d, n) = sliced(source::MAX_WORK / 20, gradient);
    assert!(d.symbols[1].art.count_with_masks() < source::MAX_WORK);
    let err = validate_three_d_in(Some(&d), &n, EXTRUDE, &json!({})).unwrap_err();
    assert!(err.contains("hold too many objects"), "{err}");
    let work = source::WORK.with(std::cell::Cell::get);
    assert!(work <= 2, "refused before the symbol's art is placed and listed: {work}");
}

#[test]
fn a_dynamic_symbol_whose_overrides_would_place_too_many_objects_is_refused_before_its_art_is_placed() {
    // Solid paths are cut at the guides and stay one path each; the instance's overrides fill them
    // with a gradient, which places each in nine clip groups.
    let (d, mut n) = sliced(source::MAX_WORK / 20, || Paint::solid(Color::BLACK));
    n.extras_mut().symbol_overrides = (0..source::MAX_WORK / 20)
        .map(|i| vectorcraft_doc::SymbolOverride { path: vec![i as u32], fill: Some(gradient()), ..Default::default() })
        .collect();
    let err = validate_three_d_in(Some(&d), &n, EXTRUDE, &json!({})).unwrap_err();
    assert!(err.contains("hold too many objects"), "{err}");
    let work = source::WORK.with(std::cell::Cell::get);
    assert!(work <= 2, "refused before the instance's art is placed and listed: {work}");
    // A few such paths build.
    let (d, n) = sliced(4, || Paint::solid(Color::BLACK));
    assert!(solid_art_in(Some(&d), &n).is_some());
}

#[test]
fn empty_sources_and_sources_inside_sources_build_or_refuse_cleanly() {
    let mut d = document();
    d.symbols.push(Symbol { dynamic: false, name: "Empty".into(), art: Arc::new(Node::group(NodeId(0), vec![])) });
    let clip = Rect::new(0.0, 0.0, 50.0, 100.0);
    d.symbols.push(Symbol { dynamic: false, name: "Clipped".into(), art: Arc::new(clip_group(0, clip, rect(0, 0.0, 0.0, 100.0, 100.0, 0.0))) });
    let empty_clip = Node::new(NodeId(10), NodeKind::Group { children: vec![], clip: true });
    let empty_symbol = instance(30, "Empty", Affine::IDENTITY);
    let no_keys = Node::new(NodeId(20), NodeKind::Blend { children: vec![], spec: Box::default() });
    for id in TYPES {
        // Alone, an empty clipping group, an instance of an empty symbol and a blend without keys
        // build nothing and say so.
        for empty in [&empty_clip, &empty_symbol, &no_keys] {
            let n = with(empty.clone(), id, json!({}));
            let err = validate_three_d_in(Some(&d), &n, id, &json!({})).unwrap_err();
            assert!(err.contains("at least two anchors"), "{id} on {:?}: {err}", empty.kind);
            assert!(art(&d, &n, id).is_none(), "{id}");
            assert!(three_d_meshes_in(Some(&d), &n).is_err(), "{id}");
            // In a group they add nothing, and the group's other members still build.
            let g = with(Node::group(NodeId(90), vec![Arc::new(empty.clone()), Arc::new(rect(91, 0.0, 0.0, 50.0, 50.0, 0.0))]), id, json!({}));
            assert_eq!(validate_three_d_in(Some(&d), &g, id, &json!({})), Ok(()), "{id} on a group holding {:?}", empty.kind);
            assert!(art(&d, &g, id).is_some(), "{id}");
        }
        // A blend set to no steps draws one step, and builds from its keys and that step.
        let n = with(blend(20, 0), id, json!({}));
        assert_eq!(validate_three_d_in(Some(&d), &n, id, &json!({})), Ok(()), "{id}");
    }
    let drawn = Node::group(NodeId(20), crate::expand_live(Some(&d), &blend(20, 0)).into_iter().map(Arc::new).collect());
    assert_eq!(drawn.children().unwrap().len(), 3);
    let (a, b) = (solid_art_in(Some(&d), &with(blend(20, 0), ROTATE, front())).unwrap(), solid_art(&with(drawn, ROTATE, front())).unwrap());
    assert_eq!(a.children().unwrap().len(), b.children().unwrap().len());
    assert!(close(bounds(&a), bounds(&b), 0.01));
    // A symbol holding a clipping group builds from the art inside the clip, where the instance
    // places it.
    let placed = with(instance(30, "Clipped", Affine::translate((200.0, 0.0))), ROTATE, front());
    let cut = with(Node::group(NodeId(30), vec![Arc::new(rect(31, 200.0, 0.0, 250.0, 100.0, 0.0))]), ROTATE, front());
    assert!(close(bounds(&solid_art_in(Some(&d), &placed).unwrap()), bounds(&solid_art(&cut).unwrap()), 0.01));
}

/// The id of the art of [`masked_by`]'s opacity masks.
const MASK_ART: NodeId = NodeId(900);

/// `n` with an opacity mask of white art covering `r`.
fn masked_by(mut n: Node, r: Rect) -> Node {
    let art = Node::path(MASK_ART, shapes::rectangle(r), Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
    n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
    n
}

/// The faces (paths) of `art`, and how many of them are inside an object [`masked_by`] masks with
/// a mask that is not disabled.
fn masked_faces(art: &Node) -> (usize, usize) {
    fn walk(n: &Node, masked: bool, out: &mut (usize, usize)) {
        let masked = masked || n.extras().mask.as_ref().is_some_and(|m| m.art.id == MASK_ART && !m.disabled);
        match n.children() {
            Some(children) => children.iter().for_each(|c| walk(c, masked, out)),
            None => {
                out.0 += 1;
                out.1 += usize::from(masked);
            }
        }
    }
    let mut out = (0, 0);
    walk(art, false, &mut out);
    out
}

#[test]
fn an_opacity_mask_on_a_member_or_a_group_in_a_three_d_group_masks_its_solids() {
    let d = document();
    let mask = Rect::new(0.0, 0.0, 400.0, 400.0);
    let mut members = vec![("a path", rect(1, 100.0, 100.0, 150.0, 200.0, 2.0))];
    members.extend(sources());
    for (what, member) in members {
        let other = || Arc::new(rect(91, 600.0, 600.0, 650.0, 650.0, 0.0));
        let in_group = Node::group(NodeId(80), vec![Arc::new(member.clone())]);
        let cases = [
            ("masked", Node::group(NodeId(90), vec![Arc::new(masked_by(member.clone(), mask)), other()])),
            ("in a masked group", Node::group(NodeId(90), vec![Arc::new(masked_by(in_group, mask)), other()])),
        ];
        for (how, g) in cases {
            for id in TYPES {
                let g = with(g.clone(), id, json!({}));
                let (faces, masked) = masked_faces(&art(&d, &g, id).expect("drawn"));
                assert!(masked > 0, "{id}: the faces of {what} {how} are masked");
                assert!(masked < faces, "{id}: the other member's faces are not ({masked} of {faces})");
            }
        }
        // A disabled mask masks nothing.
        let mut off = masked_by(member.clone(), mask);
        if let Some(m) = off.extras_mut().mask.as_mut() {
            m.disabled = true;
        }
        for id in TYPES {
            let g = with(Node::group(NodeId(90), vec![Arc::new(off.clone()), other()]), id, json!({}));
            assert_eq!(masked_faces(&art(&d, &g, id).expect("drawn")).1, 0, "{id}: {what} with a disabled mask");
        }
    }
}

/// The leaf faces of `art` that draw something, each with its visual bounds and whether it is drawn
/// inside a group with blending mode `mode`.
fn faces_in_mode(art: &Node, mode: BlendMode) -> Vec<(Rect, bool)> {
    fn walk(n: &Node, inside: bool, mode: BlendMode, out: &mut Vec<(Rect, bool)>) {
        let inside = inside || (n.children().is_some() && n.blend == mode);
        match n.children() {
            Some(children) => children.iter().for_each(|c| walk(c, inside, mode, out)),
            None => out.extend(n.visual_bounds().map(|b| (b, inside))),
        }
    }
    let mut out = Vec::new();
    walk(art, false, mode, &mut out);
    out
}

#[test]
fn a_blending_mode_on_a_member_or_a_group_in_a_three_d_group_applies_to_its_solids() {
    let d = document();
    let mode = |mut n: Node, mode: BlendMode| {
        n.blend = mode;
        n
    };
    let other = || Arc::new(rect(91, 600.0, 600.0, 650.0, 650.0, 0.0));
    let member = || rect(1, 100.0, 100.0, 150.0, 200.0, 2.0);
    let cases = [
        ("a multiplied member", Node::group(NodeId(90), vec![Arc::new(mode(member(), BlendMode::Multiply)), other()])),
        (
            "a member of a multiplied group",
            Node::group(NodeId(90), vec![Arc::new(mode(Node::group(NodeId(80), vec![Arc::new(member())]), BlendMode::Multiply)), other()]),
        ),
    ];
    for (what, g) in cases {
        for id in TYPES {
            let g = with(g.clone(), id, json!({}));
            // The member spans y 100 to 200 and the other member y 600 to 650, and every type keeps
            // its faces near those heights (Revolve turns them around a vertical axis): a face whose
            // center is above y 400 belongs to the member.
            let (mine, others): (Vec<_>, Vec<_>) =
                faces_in_mode(&art(&d, &g, id).expect("drawn"), BlendMode::Multiply).into_iter().partition(|(b, _)| b.center().y < 400.0);
            assert!(!mine.is_empty() && !others.is_empty(), "{id}: both members draw faces ({} and {})", mine.len(), others.len());
            assert!(mine.iter().all(|(_, m)| *m), "{id}: every face of {what} is drawn in Multiply");
            assert!(others.iter().all(|(_, m)| !m), "{id}: no face of the other member is drawn in Multiply");
        }
    }
}

#[test]
fn resolved_objects_and_groups_in_a_three_d_group_keep_their_geometry_effects() {
    let mut d = document();
    d.symbols.push(Symbol { dynamic: false, name: "Left".into(), art: Arc::new(rect(0, 0.0, 100.0, 50.0, 200.0, 0.0)) });
    let moved = |n: Node| with(n, "distort.transform", json!({"moveH": 100.0}));
    let clip = Rect::new(100.0, 100.0, 150.0, 200.0);
    let target = rect(1, 100.0, 100.0, 150.0, 200.0, 0.0);
    let expected = bounds(&solid_art(&with(Node::group(NodeId(90), vec![Arc::new(target.clone())]), ROTATE, front())).unwrap());
    let left = || rect(2, 0.0, 100.0, 50.0, 200.0, 0.0);
    let members = [
        ("a symbol instance", moved(instance(30, "Left", Affine::IDENTITY))),
        ("a clipping group", moved(clip_group(40, Rect::new(0.0, 100.0, 50.0, 200.0), left()))),
        ("a plain group", moved(Node::group(NodeId(50), vec![Arc::new(left())]))),
        ("a group in a clipping group", clip_group(60, clip, moved(Node::group(NodeId(62), vec![Arc::new(left())])))),
    ];
    for (what, member) in members {
        for id in TYPES {
            let g = with(Node::group(NodeId(90), vec![Arc::new(member.clone())]), id, json!({}));
            assert_eq!(validate_three_d_in(Some(&d), &g, id, &json!({})), Ok(()), "{id} on a group holding {what}");
        }
        let g = with(Node::group(NodeId(90), vec![Arc::new(member)]), ROTATE, front());
        assert!(close(bounds(&solid_art_in(Some(&d), &g).unwrap()), expected, 0.01), "{what} moved by its Transform effect");
    }
    // A blend's effect moves its keys and steps together.
    let blended = with(Node::group(NodeId(90), vec![Arc::new(moved(blend(20, 3)))]), ROTATE, front());
    let unmoved = with(Node::group(NodeId(90), vec![Arc::new(blend(20, 3))]), ROTATE, front());
    let (a, b) = (bounds(&solid_art_in(Some(&d), &blended).unwrap()), bounds(&solid_art_in(Some(&d), &unmoved).unwrap()));
    assert!(close(a, Rect::new(b.x0 + 100.0, b.y0, b.x1 + 100.0, b.y1), 0.01), "{a:?} is {b:?} moved");
    // A geometry effect that reads the object's stroke reads the resolved object's, as a group's.
    let stroked = |kind: NodeKind| {
        let mut n = Node::new(NodeId(20), kind);
        n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0).into();
        with(n, "path.outlineStroke", json!({}))
    };
    let NodeKind::Blend { children, spec } = blend(20, 3).kind else { panic!("a blend") };
    let steps = crate::expand_live(Some(&d), &blend(20, 3)).into_iter().map(Arc::new).collect();
    let group_of = |n: Node| with(Node::group(NodeId(90), vec![Arc::new(n)]), ROTATE, front());
    let resolved = bounds(&solid_art_in(Some(&d), &group_of(stroked(NodeKind::Blend { children, spec }))).unwrap());
    let plain = bounds(&solid_art(&group_of(stroked(NodeKind::Group { children: steps, clip: false }))).unwrap());
    assert!(close(resolved, plain, 0.01), "{resolved:?} {plain:?}");
    // A member's opacity and blending mode stay on it when its group's effects reshape it in a clip.
    let mut multiplied = left();
    multiplied.opacity = 0.5;
    multiplied.blend = BlendMode::Multiply;
    let n = clip_group(60, clip, moved(Node::group(NodeId(62), vec![Arc::new(multiplied), Arc::new(left())])));
    let resolved = resolve(Some(&d), &n, "").unwrap().into_owned();
    let mut found = vec![];
    resolved.walk(&mut |c| {
        if c.blend == BlendMode::Multiply {
            found.push((c.opacity, c.children().map_or(0, Vec::len)));
        }
    });
    assert_eq!(found, vec![(0.5, 1)], "one Multiply group at 50% holding the one member's piece");
    // Groups nested past the limit under a group with geometry effects in a clipping group are
    // refused before the effects reshape them.
    let mut deep = left();
    for i in 0..200 {
        deep = Node::group(NodeId(1000 + i), vec![Arc::new(deep)]);
    }
    let n = with(clip_group(60, clip, moved(deep.clone())), ROTATE, front());
    assert!(validate_three_d_in(Some(&d), &n, ROTATE, &json!({})).is_err_and(|e| e.contains("levels deep")));
    // A hidden member nested past the limit is left out, as it is drawn, and does not refuse.
    deep.visible = false;
    let n = with(clip_group(60, clip, moved(Node::group(NodeId(62), vec![Arc::new(deep), Arc::new(left())]))), ROTATE, front());
    assert_eq!(validate_three_d_in(Some(&d), &n, ROTATE, &json!({})), Ok(()));
    // Hidden members of a group inside a clipping group build nothing.
    let mut hidden = rect(63, 100.0, 100.0, 150.0, 200.0, 0.0);
    hidden.visible = false;
    let n = with(clip_group(60, clip, Node::group(NodeId(62), vec![Arc::new(hidden)])), ROTATE, front());
    assert!(validate_three_d_in(Some(&d), &n, ROTATE, &json!({})).is_err_and(|e| e.contains("at least two anchors")));
}

/// A Shaper group that keeps `originals`, which are not drawn, and draws `shown`.
fn shaper_group(id: u64, originals: Vec<Node>, shown: Vec<Node>) -> Node {
    let mut sources = Node::group(NodeId(800), originals.into_iter().map(Arc::new).collect());
    sources.name = Some(vectorcraft_doc::shaper::SOURCES.into());
    sources.opacity = 0.0;
    let mut group = Node::group(NodeId(id), std::iter::once(sources).chain(shown).map(Arc::new).collect());
    group.extras_mut().shaper = Some(Box::default());
    group
}

/// A plain group of `members`.
fn plain_group(id: u64, members: Vec<Node>) -> Node {
    Node::group(NodeId(id), members.into_iter().map(Arc::new).collect())
}

#[test]
fn a_shaper_groups_original_shapes_take_no_part_in_a_three_d_effect() {
    let d = document();
    let shown = || vec![rect(1, 100.0, 100.0, 150.0, 200.0, 2.0), rect(2, 160.0, 120.0, 200.0, 180.0, 0.0)];
    // The originals reach far past the shapes shown, so taking them in would move the axis.
    let originals = || vec![rect(3, 0.0, 0.0, 900.0, 300.0, 4.0)];
    let marked = || shaper_group(90, originals(), shown());
    let plain = || plain_group(90, shown());
    let other = || rect(91, 600.0, 600.0, 650.0, 650.0, 0.0);
    let with_instance = |mut n: Node| {
        if let Some(children) = n.children_mut() {
            children.push(Arc::new(instance(30, "Box", Affine::translate((300.0, 0.0)))));
        }
        n
    };
    let clip = Rect::new(110.0, 110.0, 190.0, 190.0);
    let moved = |n: Node| with(n, "distort.transform", json!({"moveH": 10.0, "scaleH": 50.0}));
    let cases = [
        ("alone", marked(), plain()),
        ("drawing a symbol instance", with_instance(marked()), with_instance(plain())),
        ("with a geometry effect before", moved(marked()), moved(plain())),
        ("in a group", plain_group(92, vec![marked(), other()]), plain_group(92, vec![plain(), other()])),
        ("in a group, with a geometry effect", plain_group(92, vec![moved(marked()), other()]), plain_group(92, vec![moved(plain()), other()])),
        (
            "in a group with a symbol instance",
            plain_group(92, vec![with_instance(marked()), other()]),
            plain_group(92, vec![with_instance(plain()), other()]),
        ),
        ("in a clipping group", clip_group(40, clip, marked()), clip_group(40, clip, plain())),
        ("in a clipping group, with a geometry effect", clip_group(40, clip, moved(marked())), clip_group(40, clip, moved(plain()))),
    ];
    for (what, marked, plain) in cases {
        for id in TYPES {
            let (marked, plain) = (with(marked.clone(), id, json!({})), with(plain.clone(), id, json!({})));
            assert_eq!(validate_three_d_in(Some(&d), &marked, id, &json!({})), Ok(()), "{id} on a Shaper group {what}");
            let drawn = art(&d, &marked, id).expect("drawn");
            assert!(drawn.extras().shaper.is_none(), "{id}: the art of a Shaper group {what} is drawn from its first piece");
            assert!(drawn == art(&d, &plain, id).expect("drawn"), "{id}: the art of a Shaper group {what} is that of the shapes it shows");
            let meshes = three_d_meshes_in(Some(&d), &marked).unwrap();
            assert!(!meshes.is_empty() && meshes == three_d_meshes_in(Some(&d), &plain).unwrap(), "{id}: the meshes of a Shaper group {what}");
        }
    }
    // The first member of a group that is no Shaper group builds its solids.
    for id in TYPES {
        let first = with(plain_group(90, shown()), id, json!({}));
        let without = with(plain_group(90, shown().split_off(1)), id, json!({}));
        let count = |n: &Node| three_d_meshes_in(Some(&d), n).unwrap().len();
        assert!(count(&first) > count(&without), "{id}");
    }
}

/// [`takes_three_d_art`] tells whether each effect draws solids or leaves the object flat.
#[test]
fn the_art_a_three_d_effect_takes_is_the_art_it_draws() {
    let d = document();
    let square = |id: u64| rect(id, 0.0, 0.0, 10.0, 10.0, 0.0);
    let spaces = vectorcraft_doc::TextObject::point(craft_geom::Point::new(20.0, 60.0), "  ", Default::default());
    let cases = [
        ("a rectangle", square(2), true),
        ("a gradient mesh", mesh(2, 2, 2, |_| 0.5), true),
        ("an image", image(2), false),
        ("type without outlines", Node::new(NodeId(2), NodeKind::Text(Box::new(spaces))), false),
        ("a missing symbol", instance(2, "Gone", Affine::IDENTITY), false),
        ("too many objects", plain_group(2, vec![square(3); MAX_MEMBERS]), false),
    ];
    for (what, member, takes) in cases {
        let group = plain_group(90, vec![square(1), member]);
        assert!(!takes_three_d_art(Some(&d), &group), "{what}, no 3D effect");
        for id in TYPES {
            let n = with(group.clone(), id, json!({}));
            assert_eq!(takes_three_d_art(Some(&d), &n), takes, "{id}: {what}");
            assert_eq!(art(&d, &n, id).is_some(), takes, "{id}: {what}, drawn");
        }
    }
    // Rotate turns every fill, each counted; Revolve takes the top fill, beside a Rotate too.
    let mut many = square(12);
    many.appearance =
        Appearance { items: vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK))); MAX_MEMBERS + 1], ..Default::default() }.into();
    let rotated = with(clip_group(10, Rect::new(0.0, 0.0, 400.0, 400.0), many), ROTATE, front());
    assert!(!takes_three_d_art(Some(&d), &rotated));
    assert!(takes_three_d_art(Some(&d), &with(rotated.clone(), crate::REVOLVE, json!({}))));
    // A Revolve on a fill of the clipping group draws nothing, with the Rotate or alone.
    let few = clip_group(10, Rect::new(0.0, 0.0, 400.0, 400.0), square(12));
    for mut n in [rotated, few] {
        let effects = vec![crate::new_effect(crate::REVOLVE, &json!({})).unwrap()];
        n.appearance.items.push(AppearanceItem::Fill(FillLayer { effects, ..FillLayer::new(Paint::solid(Color::BLACK)) }));
        assert!(!takes_three_d_art(Some(&d), &n));
        assert!(TYPES.iter().all(|id| art(&d, &n, id).is_none()));
    }
}

/// An envelope with Distort Appearance makes art of a group with paint or effects before it bends that.
/// The instance of a missing symbol stays in that art, which the 3D effects refuse, unless a Pathfinder
/// effect of the group replaces its members.
#[test]
fn a_missing_symbol_in_a_group_that_an_envelope_bends_refuses_a_three_d_effect() {
    let d = document();
    let square = |id: u64| rect(id, 0.0, 0.0, 10.0, 10.0, 0.0);
    let group = |symbol: &str| plain_group(2, vec![square(3), instance(4, symbol, Affine::IDENTITY)]);
    let stroked = |symbol: &str| {
        let mut n = group(symbol);
        n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0).into();
        n
    };
    let cases = [
        ("a group", group("Gone"), false),
        ("a group with a stroke", stroked("Gone"), false),
        ("a group with a raster effect", with(group("Gone"), "stylize.dropShadow", json!({})), false),
        ("a group with a 3D effect", with(group("Gone"), EXTRUDE, json!({})), false),
        ("a group with a Pathfinder effect", with(group("Gone"), "pathfinder.add", json!({})), true),
        ("a group with a stroke and a symbol that is there", stroked("Box"), true),
    ];
    for (what, member, takes) in cases {
        for id in TYPES {
            let mut n = with(arc(40, vec![square(1), member.clone()]), id, json!({}));
            if let NodeKind::Envelope { options, .. } = &mut n.kind {
                options.distort_appearance = true;
            }
            assert_eq!(takes_three_d_art(Some(&d), &n), takes, "{id}: {what}");
        }
    }
}

#[test]
fn a_shaper_groups_original_shapes_do_not_refuse_a_three_d_effect() {
    let d = document();
    let shown = || rect(1, 100.0, 100.0, 150.0, 200.0, 2.0);
    let mut deep = rect(3, 0.0, 0.0, 10.0, 10.0, 0.0);
    for i in 0..200 {
        deep = Node::group(NodeId(1000 + i), vec![Arc::new(deep)]);
    }
    let originals = [
        ("an image", vec![image(53)]),
        ("a clipping path", vec![clipping_path(54, Rect::new(0.0, 0.0, 10.0, 10.0))]),
        ("an instance of a missing symbol", vec![instance(55, "Gone", Affine::IDENTITY)]),
        ("more shapes than the effect takes", vec![rect(56, 0.0, 0.0, 10.0, 10.0, 0.0); MAX_MEMBERS + 1]),
        ("a clipping group of groups nested past the limit", vec![clip_group(57, Rect::new(0.0, 0.0, 10.0, 10.0), deep)]),
    ];
    for (what, originals) in originals {
        let marked = shaper_group(90, originals, vec![shown()]);
        for id in TYPES {
            for (n, plain) in [
                (marked.clone(), plain_group(90, vec![shown()])),
                (plain_group(92, vec![marked.clone()]), plain_group(92, vec![plain_group(90, vec![shown()])])),
            ] {
                let (n, plain) = (with(n, id, json!({})), with(plain, id, json!({})));
                assert_eq!(validate_three_d_in(Some(&d), &n, id, &json!({})), Ok(()), "{id}: {what}");
                assert!(art(&d, &n, id).expect("drawn") == art(&d, &plain, id).expect("drawn"), "{id}: {what}");
            }
        }
    }
    // A Shaper group that shows nothing is a group without shapes.
    for id in TYPES {
        let n = with(shaper_group(90, vec![shown()], vec![]), id, json!({}));
        assert!(validate_three_d_in(Some(&d), &n, id, &json!({})).is_err_and(|e| e.contains("at least two anchors")), "{id}");
        assert!(art(&d, &n, id).is_none(), "{id}");
        assert!(three_d_meshes_in(Some(&d), &n).is_err(), "{id}");
    }
}

#[test]
fn solid_shapes_respects_transform_stack_order() {
    let path = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    for (order, want_xs) in [("below", [40.0, 20.0, 0.0]), ("above", [0.0, 20.0, 40.0])] {
        let mut n = Node::path(NodeId(91), path.clone(), Appearance::basic(red_to_blue(), Paint::None, 0.0));
        n.appearance.effects.push(crate::new_effect("distort.transform", &json!({"moveH": 20, "copies": 2, "stackOrder": order})).unwrap());
        let shapes = solid_shapes(&n, (path.clone(), FillRule::NonZero), solid_paints(&n), &n.appearance.effects, (EXTRUDE, &json!({})));
        let xs: Vec<f64> = shapes.iter().map(|s| s.path.bounds().unwrap().x0).collect();
        assert_eq!(xs, want_xs, "{order}: {xs:?}");
    }
}
