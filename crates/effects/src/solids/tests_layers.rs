//! Which pieces of mapped art go on layers over the faces, the order of the faces around the art on them,
//! and what hides a layer on a face.

use craft_geom::shapes;
use vectorcraft_doc::PatternDef;
use vectorcraft_doc::color::{Gradient, GradientKind, GradientPaint, GradientStop};

use super::*;

/// A piece of art that fills `r` with `paint`.
fn piece(r: Rect, paint: Paint, opacity: f32, blend: BlendMode) -> Unrolled {
    let corners = vec![Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)];
    Unrolled { polygons: vec![corners], boxes: vec![r], bounds: r, rule: FillRule::NonZero, paint, opacity, blend, place: Affine::IDENTITY }
}

/// Column `k` of a row of squares that lie apart.
fn column(k: u32) -> Rect {
    let x = 20.0 * f64::from(k);
    Rect::new(x, 0.0, x + 10.0, 10.0)
}

fn red() -> Paint {
    Paint::solid(Color::rgb(1.0, 0.0, 0.0))
}

/// Red that fades out from left to right.
fn fading() -> Paint {
    let mut end = GradientStop::new(1.0, Color::rgb(1.0, 0.0, 0.0));
    end.opacity = 0.0;
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), end];
    Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))))
}

fn tiles(pattern: &str) -> Paint {
    Paint::Pattern { pattern: pattern.into(), xf: Affine::IDENTITY }
}

/// A document with pattern "Full", an opaque red square, and pattern "Clear", the same square half clear.
fn patterns() -> Document {
    let mut d = Document::new(100.0, 100.0);
    for (name, opacity) in [("Full", 1.0), ("Clear", 0.5)] {
        let mut fill = FillLayer::new(red());
        fill.opacity = opacity;
        let appearance = Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() };
        d.patterns.push(PatternDef::new(name, vec![Arc::new(Node::path(NodeId(0), shapes::rectangle(column(0)), appearance))]));
    }
    d
}

/// The layer of each piece of a plan.
fn layers_of(plan: &Plan) -> Vec<Option<usize>> {
    plan.places.iter().map(|place| place.layer).collect()
}

/// The pieces from the first one on that is not opaque go on layers. Pieces share one when they look the
/// same and lie apart, and opaque ones also when they overlap.
#[test]
fn pieces_from_the_first_clear_one_on_go_on_layers() {
    let (normal, multiply) = (BlendMode::Normal, BlendMode::Multiply);
    let solid = |k: u32| piece(column(k), red(), 1.0, normal);
    let half = |k: u32| piece(column(k), red(), 0.5, normal);
    let plan = |pieces: &mut [Unrolled]| Plan::of(pieces, (10, 0), None, &|| true);
    assert!(plan(&mut []).is_none());
    assert!(plan(&mut [solid(0), solid(0)]).is_none(), "opaque art stays on the faces");
    for (what, mut pieces, want) in [
        ("under and over", vec![solid(0), half(0), solid(0), solid(0)], vec![None, Some(0), Some(1), Some(1)]),
        ("apart", vec![half(0), half(1)], vec![Some(0), Some(0)]),
        ("one over the other", vec![half(0), half(0)], vec![Some(0), Some(1)]),
        ("two opacities", vec![half(0), piece(column(1), red(), 0.25, normal)], vec![Some(0), Some(1)]),
        ("a blending mode", vec![piece(column(0), red(), 1.0, multiply), solid(1)], vec![Some(0), Some(1)]),
    ] {
        let plan = plan(&mut pieces).unwrap_or_else(|| panic!("{what}: no plan"));
        assert_eq!(layers_of(&plan), want, "{what}");
        let plain: Vec<_> = pieces.iter().map(|piece| (piece.opacity, piece.blend)).collect();
        assert_eq!(plain, vec![(1.0, normal); want.len()], "{what}: the layer has the opacity and the blending mode");
    }
}

/// A gradient with a clear stop is drawn with opaque stops. Its coverage is opaque too, white where the
/// gradient is opaque and black where it is clear.
#[test]
fn a_fading_gradient_keeps_its_opacities_in_a_coverage() {
    let mut pieces = [piece(column(0), fading(), 1.0, BlendMode::Normal)];
    let plan = Plan::of(&mut pieces, (10, 0), None, &|| true).unwrap();
    assert_eq!((plan.layer(0), plan.laps(0)), (Some(0), true));
    let stops = |paint: &Paint| {
        let Paint::Gradient(g) = paint else { panic!("{paint:?}") };
        g.gradient.stops.iter().map(|stop| (stop.color.to_rgb().map(f32::round), stop.opacity)).collect::<Vec<_>>()
    };
    assert_eq!(stops(&pieces[0].paint), [([1.0, 0.0, 0.0], 1.0); 2]);
    assert_eq!(stops(plan.coverage(0).unwrap()), [([1.0; 3], 1.0), ([0.0; 3], 1.0)]);
}

/// Parts of a pattern reach over the faces beside their own when its tile is opaque. Where the faces
/// cover one another, art with a pattern stays on them as it is.
#[test]
fn a_pattern_goes_on_a_layer_over_faces_that_lie_side_by_side() {
    let d = patterns();
    for (name, laps) in [("Full", true), ("Clear", false), ("Missing", false)] {
        let pieces = || [piece(column(0), tiles(name), 0.5, BlendMode::Normal)];
        let plan = Plan::of(&mut pieces(), (10, 0), Some(&d), &|| false).unwrap();
        assert_eq!((plan.layer(0), plan.laps(0)), (Some(0), laps), "{name}");
        let mut kept = pieces();
        assert!(Plan::of(&mut kept, (10, 0), Some(&d), &|| true).is_none(), "{name}");
        assert_eq!(kept[0].opacity, 0.5, "{name}: the art is as it was");
    }
}

/// Art that needs more layers than the limits allow stays on the faces as it is. The layers that other art
/// has on the faces count too.
#[test]
fn art_past_the_limits_on_layers_stays_on_the_faces() {
    let half = MAX_LAYER_FACES / 2;
    for (faces, below, most) in [
        (10, 0, MAX_LAYERS),
        (10, 150, MAX_LAYERS - 150),
        (10, MAX_LAYERS, 0),
        (half, 0, 2),
        (half, 1, 1),
        (MAX_LAYER_FACES, 0, 1),
        (MAX_LAYER_FACES + 1, 0, 0),
    ] {
        for (count, fits) in [(most, true), (most + 1, false)] {
            let what = format!("{count} layers over {below} on {faces} faces");
            let mut pieces: Vec<Unrolled> = (0..count).map(|_| piece(column(0), red(), 0.5, BlendMode::Normal)).collect();
            let plan = Plan::of(&mut pieces, (faces, below), None, &|| false);
            assert_eq!(plan.map(|plan| plan.looks.len()), (fits && count > 0).then_some(count), "{what}");
            let opacity = if fits { 1.0 } else { 0.5 };
            let opacities: Vec<f32> = pieces.iter().map(|piece| piece.opacity).collect();
            assert_eq!(opacities, vec![opacity; count], "{what}");
        }
    }
}

fn face(x0: f64, y0: f64, x1: f64, y1: f64) -> Outline {
    Outline::new(shapes::rectangle(Rect::new(x0, y0, x1, y1)), 0.75)
}

/// A face, one beside it, and one that covers the top half of the first.
fn three_faces() -> Vec<Outline> {
    vec![face(0.0, 0.0, 10.0, 10.0), face(10.0, 0.0, 20.0, 10.0), face(0.0, 0.0, 10.0, 5.0)]
}

#[test]
fn only_faces_that_share_an_area_cover_one_another() {
    let [first, beside, over] = <[Outline; 3]>::try_from(three_faces()).unwrap_or_else(|_| panic!("three faces"));
    assert!(over.covers(&first) && first.covers(&over));
    assert!(!beside.covers(&first) && !first.covers(&beside), "an edge in common");
    assert!(overlapping(&[first, over]));
    for (shared, covers) in [(0.5, true), (0.005, false)] {
        let (large, next) = (face(0.0, 0.0, 1000.0, 1000.0), face(1000.0 - shared, 0.0, 2000.0, 1000.0));
        assert_eq!(next.covers(&large), covers, "large faces with a strip {shared} wide in common");
    }
    assert!(face(998.0, 998.0, 1998.0, 1998.0).covers(&face(0.0, 0.0, 1000.0, 1000.0)), "large faces that share a corner");
    assert!(!overlapping(&[beside]));
    assert!(!overlapping(&[]));
}

/// A face with art right after it is drawn after the faces beside it, and still before one that covers it.
#[test]
fn a_face_with_art_goes_after_the_faces_beside_it() {
    let order = |faces: usize, carries: &[usize]| {
        let carries = (0..3).map(|face| carries.contains(&face)).collect();
        let surface = Over { faces: three_faces(), carries, layers: vec![] };
        around_art(&[surface], &(0..faces).map(|face| (0, face)).collect::<Vec<_>>())
    };
    assert_eq!(order(3, &[]), [0, 1, 2]);
    assert_eq!(order(2, &[0]), [1, 0]);
    assert_eq!(order(3, &[0]), [1, 0, 2]);
    assert_eq!(order(3, &[0, 1, 2]), [0, 1, 2]);
}

/// What is drawn over the first `faces` of [`three_faces`] with one half clear layer that has a part on
/// each face of `on`.
fn drawn(faces: usize, on: &[usize], fades: bool, highlight: Option<Highlight>) -> Vec<Arc<Node>> {
    let outlines: Vec<Outline> = three_faces().into_iter().take(faces).map(|face| face.lit(highlight)).collect();
    let part = |face: usize| {
        let path = outlines[face].path.clone();
        let white = Paint::solid(Color::WHITE);
        let coverage = fades.then(|| Arc::new(coverage(NodeId(1), &white, (path.clone(), FillRule::NonZero), Affine::IDENTITY)));
        Part { face, piece: 0, node: Arc::new(filled(NodeId(1), path, FillRule::NonZero, red(), Affine::IDENTITY)), coverage }
    };
    let layer = Layer { look: Look { opacity: 0.5, blend: BlendMode::Multiply, fades }, parts: on.iter().map(|face| part(*face)).collect() };
    let surface = Over { faces: outlines, carries: vec![false; faces], layers: vec![layer] };
    drawn_over(NodeId(1), &[surface], &(0..faces).map(|face| (0, face)).collect::<Vec<_>>())
}

/// The bounds and the top fill of each shape in the mask of `layer`, in drawing order.
fn mask_of(layer: &Node) -> Option<Vec<(Rect, Color)>> {
    let mask = layer.extras().mask.as_ref()?;
    let shapes = mask.art.children().unwrap().iter();
    let top = |n: &Arc<Node>| {
        let fill = n.appearance.items.iter().rev().find(|item| matches!(item, AppearanceItem::Fill(_))).unwrap();
        (n.path_data().unwrap().bounds().unwrap(), fill.paint().color().unwrap())
    };
    Some(shapes.map(top).collect())
}

/// A layer takes the opacity and the blending mode once for all of its parts. It is hidden where a later
/// face covers one of them, and shows again in the part on that face. Parts with a coverage have strokes and
/// a rectangle under them that reach past their edges, so that the coverage alone gives the edges.
#[test]
fn a_layer_shows_nothing_where_a_later_face_covers_its_art() {
    let first = Rect::new(0.0, 0.0, 10.0, 10.0);
    let over = Rect::new(0.0, 0.0, 10.0, 5.0);
    let whole = first.inflate(1.0, 1.0);
    for (faces, on, fades, want) in [
        (2, vec![0, 1], false, None),
        (3, vec![2], false, None),
        (3, vec![0], false, Some(vec![(whole, Color::WHITE), (over, Color::BLACK)])),
        (3, vec![0, 2], false, Some(vec![(whole, Color::WHITE), (over, Color::BLACK), (over, Color::WHITE)])),
        (2, vec![0], true, Some(vec![(first, Color::WHITE)])),
        (3, vec![0], true, Some(vec![(first, Color::WHITE), (over, Color::BLACK)])),
    ] {
        let what = format!("{faces} faces, art on {on:?}, fading: {fades}");
        let made = drawn(faces, &on, fades, None);
        assert_eq!(made.len(), 1, "{what}");
        assert_eq!((made[0].opacity, made[0].blend), (0.5, BlendMode::Multiply), "{what}");
        let children = made[0].children().unwrap();
        let strokes = children.iter().filter(|n| matches!(n.appearance.items[..], [AppearanceItem::Stroke(_)])).count();
        let (rims, backs) = if fades { (on.len(), 1) } else { (0, 0) };
        assert_eq!((strokes, children.len()), (rims, backs + rims + on.len()), "{what}");
        if fades {
            let (back, part) = (children[0].geometric_bounds().unwrap(), children[2].geometric_bounds().unwrap());
            assert!(back.x0 <= part.x0 - RIM && back.y1 >= part.y1 + RIM, "{what}: {back:?} goes past {part:?}");
        }
        assert_eq!(mask_of(&made[0]), want, "{what}");
    }
    assert!(drawn(3, &[], false, None).is_empty(), "a layer without parts");
}

/// A material's highlight on the faces lies over the layers, as one group that only lightens.
#[test]
fn highlights_lie_over_the_layers() {
    let light = Highlight { flat: [0.5; 3], ramp: None };
    let made = drawn(2, &[0], false, Some(light));
    assert_eq!(made.len(), 2);
    assert_eq!((made[1].isolate, made[1].blend), (true, BlendMode::Screen));
    assert_eq!(made[1].children().map(Vec::len), Some(4), "each of the two faces in black, with its highlight");
}

/// What is under a face in a pattern or a clear gradient shows through it, and there a layer would show
/// art that a nearer face has to tint.
#[test]
fn surfaces_that_show_what_is_under_them_take_no_layers() {
    for (what, paint, takes) in
        [("a color", red(), true), ("no paint", Paint::None, true), ("a fading gradient", fading(), false), ("a pattern", tiles("Full"), false)]
    {
        assert_eq!(takes_layers(&paint), takes, "{what}");
    }
}
