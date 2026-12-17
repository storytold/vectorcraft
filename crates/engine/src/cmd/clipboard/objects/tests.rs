use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, Point, Rect, shapes};
use craft_objects::model::{Anchor, Feature, SubPath};
use craft_objects::{Decoded, Limits, Report, bundle, fixtures};
use serde_json::json;
use vectorcraft_color::{Color, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint, Swatch};
use vectorcraft_doc::appearance::{Arrowhead, Dash, FillLayer, StrokeLayer};
use vectorcraft_doc::{Appearance, AppearanceItem, Effect, ImageBlob, ImageObject, Node, NodeId, NodeKind};

use super::super::Clipboard;
use super::{from_objects, to_objects};

const ARTBOARD: Rect = Rect::new(100.0, 50.0, 700.0, 850.0);

fn round_trip(clip: &Clipboard) -> (Clipboard, Report) {
    let bytes = bundle::encode(&to_objects(clip)).unwrap();
    from_objects(bundle::decode(&bytes, &Limits::DEFAULT).unwrap())
}

fn fill(paint: Paint) -> AppearanceItem {
    AppearanceItem::Fill(FillLayer::new(paint))
}

fn path(id: u64, path: PathData, items: Vec<AppearanceItem>) -> Node {
    Node::path(NodeId(id), path, Appearance { items, ..Appearance::default() })
}

fn line(a: (f64, f64), b: (f64, f64)) -> PathData {
    SubPath::to_geom(&[SubPath::new(vec![Anchor::corner(Point::new(a.0, a.1)), Anchor::corner(Point::new(b.0, b.1))], false)])
}

fn gradient(kind: GradientKind, geom: GradientGeom, stops: Vec<GradientStop>) -> Paint {
    let mut g = GradientPaint::new(Gradient::new(kind, stops));
    g.geom = Some(geom);
    Paint::Gradient(Box::new(g))
}

/// The objects the round trip test copies, in document coordinates.
fn sample() -> Clipboard {
    let brand = Color::cmyk(0.1, 0.8, 0.6, 0.0);
    let orange = Color::lab(70.0, 40.0, 70.0);
    let swatches = vec![
        Swatch { name: "Brand".into(), paint: Paint::solid(brand), global: true, spot: false },
        Swatch { name: "Spot Orange".into(), paint: Paint::solid(orange), global: true, spot: true },
    ];
    let mut stroke = StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 0.5)), 2.0);
    stroke.dash = Some(Dash { pattern: vec![6.0, 3.0], offset: 1.0, align_corners: false });
    stroke.start_arrow = Some(Arrowhead::Triangle);
    stroke.end_arrow = Some(Arrowhead::Circle);
    stroke.arrow_scale = (150.0, 100.0);
    let two_fills = path(
        1,
        line((110.0, 60.0), (300.0, 160.0)),
        vec![
            fill(Paint::Solid { color: brand, swatch: Some("Brand".into()), tint: 1.0 }),
            AppearanceItem::Fill(FillLayer {
                opacity: 0.5,
                ..FillLayer::new(Paint::Solid { color: orange.tinted(0.5), swatch: Some("Spot Orange".into()), tint: 0.5 })
            }),
            AppearanceItem::Stroke(stroke),
        ],
    );
    let ring = |id| path(id, shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), vec![]);
    let mut outer = ring(3);
    outer.transform(Affine::new([100.0, 0.0, 0.0, 100.0, 120.0, 200.0]), false);
    let mut inner = ring(4);
    inner.transform(Affine::new([40.0, 0.0, 0.0, 40.0, 150.0, 230.0]), false);
    let compound = Node {
        kind: NodeKind::Compound { children: vec![Arc::new(outer), Arc::new(inner)], rule: FillRule::EvenOdd },
        appearance: vectorcraft_doc::Shared::new(Appearance { items: vec![fill(Paint::solid(Color::gray(0.25)))], ..Appearance::default() }),
        ..Node::new(NodeId(2), NodeKind::Group { children: vec![], clip: false })
    };
    let mut linear_stop = GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0));
    linear_stop.midpoint = 0.25;
    let linear = gradient(
        GradientKind::Linear,
        GradientGeom { start: Point::new(300.0, 300.0), end: Point::new(400.0, 300.0), aspect: 1.0, focal: None },
        vec![linear_stop, GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))],
    );
    let radial = gradient(
        GradientKind::Radial,
        GradientGeom { start: Point::new(350.0, 350.0), end: Point::new(400.0, 350.0), aspect: 0.5, focal: Some(Point::new(360.0, 352.0)) },
        vec![
            GradientStop::new(0.0, Color::cmyk(0.0, 0.0, 0.0, 0.0)),
            GradientStop { opacity: 0.5, ..GradientStop::new(1.0, Color::cmyk(1.0, 0.0, 0.0, 0.0)) },
        ],
    );
    let clip_path = path(6, shapes::rectangle(Rect::new(300.0, 300.0, 400.0, 400.0)), vec![]);
    let mut clip_path = clip_path;
    clip_path.set_clipping_path(true);
    let painted = path(7, shapes::rectangle(Rect::new(280.0, 280.0, 420.0, 420.0)), vec![fill(linear), fill(radial)]);
    let mut clip_group = Node::group(NodeId(5), vec![Arc::new(clip_path), Arc::new(painted)]);
    if let NodeKind::Group { clip, .. } = &mut clip_group.kind {
        *clip = true;
    }
    let blob = ImageBlob::png(fixtures::PNG_2X2.to_vec());
    let key = blob.content_key();
    let image = ImageObject {
        key: key.clone(),
        width: 2,
        height: 2,
        xf: Affine::new([10.0, 0.0, 0.0, 10.0, 500.0, 500.0]),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let image = Node::new(NodeId(8), NodeKind::Image(Box::new(image)));
    Clipboard {
        nodes: vec![two_fills, compound, clip_group, image],
        images: [(key, blob)].into(),
        swatches,
        source_artboard: Some(ARTBOARD),
        ..Clipboard::default()
    }
}

/// Every anchor of `n` and what it holds, in paint order.
fn anchors(n: &Node) -> Vec<Point> {
    let mut out = vec![];
    n.walk(&mut |c| match &c.kind {
        NodeKind::Path { path, .. } => out.extend(path.subpaths.iter().flat_map(|s| s.anchors.iter().map(|a| a.p))),
        NodeKind::Image(img) => out.push(img.xf * Point::new(2.0, 2.0)),
        _ => {}
    });
    out
}

fn assert_near(a: Point, b: Point) {
    assert!((a - b).hypot() < 1e-9, "{a:?} != {b:?}");
}

/// Shapes, paints, swatches, a clip group and an image come back as they were, in page points.
#[test]
fn objects_round_trip_through_craft_objects() {
    let clip = sample();
    let (back, report) = round_trip(&clip);
    assert!(report.is_empty(), "{:?}", report.dropped());
    assert_eq!(back.source_artboard, Some(Rect::new(0.0, 0.0, ARTBOARD.width(), ARTBOARD.height())));
    assert_eq!(back.nodes.len(), 4);
    let page = Affine::translate(-ARTBOARD.origin().to_vec2());
    for (was, now) in clip.nodes.iter().zip(&back.nodes) {
        let (a, b) = (anchors(was), anchors(now));
        assert_eq!(a.len(), b.len(), "{now:?}");
        a.iter().zip(&b).for_each(|(a, b)| assert_near(page * *a, *b));
    }
    // Two fills and a dashed stroke with arrowheads, linked to the global and spot swatches.
    let items = &back.nodes[0].appearance.items;
    assert_eq!(items[..2], clip.nodes[0].appearance.items[..2]);
    let AppearanceItem::Stroke(s) = &items[2] else { panic!("{items:?}") };
    assert_eq!(s.dash.as_ref().map(|d| (d.pattern.clone(), d.offset)), Some((vec![6.0, 3.0], 1.0)));
    assert_eq!((s.start_arrow.clone(), s.end_arrow.clone(), s.arrow_scale), (Some(Arrowhead::Triangle), Some(Arrowhead::Circle), (150.0, 100.0)));
    let names: Vec<_> = back.swatches.iter().map(|s| (s.name.as_str(), s.spot)).collect();
    assert!(names.contains(&("Brand", false)) && names.contains(&("Spot Orange", true)), "{names:?}");
    assert_eq!(back.swatches.iter().find(|s| s.name == "Spot Orange").map(|s| s.paint.clone()), Some(Paint::solid(Color::lab(70.0, 40.0, 70.0))));
    // The compound path is one even-odd path.
    assert!(matches!(back.nodes[1].kind, NodeKind::Path { rule: FillRule::EvenOdd, .. }), "{:?}", back.nodes[1].kind);
    // The clip group clips by its first member; its gradients keep their stops and places.
    let NodeKind::Group { children, clip: true } = &back.nodes[2].kind else { panic!("{:?}", back.nodes[2].kind) };
    assert!(children[0].is_clipping_path());
    let gradients: Vec<_> = children[1]
        .appearance
        .items
        .iter()
        .map(|i| match i.paint() {
            Paint::Gradient(g) => (g.gradient.stops.clone(), g.geom.unwrap()),
            p => panic!("{p:?}"),
        })
        .collect();
    let NodeKind::Group { children: was, .. } = &clip.nodes[2].kind else { unreachable!() };
    for (i, (stops, geom)) in gradients.into_iter().enumerate() {
        let Paint::Gradient(g) = was[1].appearance.items[i].paint() else { unreachable!() };
        let mut want = g.geom.unwrap();
        want.transform(page, g.gradient.kind);
        assert_eq!(stops, g.gradient.stops);
        assert_near(geom.start, want.start);
        assert_near(geom.end, want.end);
        assert!((geom.aspect - want.aspect).abs() < 1e-9, "{geom:?} != {want:?}");
        assert_eq!(geom.focal.is_some(), want.focal.is_some());
        if let (Some(a), Some(b)) = (geom.focal, want.focal) {
            assert_near(a, b);
        }
    }
    // The image keeps its pixels.
    let NodeKind::Image(img) = &back.nodes[3].kind else { panic!("{:?}", back.nodes[3].kind) };
    assert_eq!(back.images.get(&img.key).map(|b| b.bytes.as_slice()), Some(fixtures::PNG_2X2));
}

/// An object with an effect pastes as its fallback (here the objects Object › Expand makes of it),
/// and the report names the effect.
#[test]
fn an_effect_pastes_as_its_fallback() {
    let mut n = path(1, shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 40.0)), vec![fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6)))]);
    n.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({ "offset": 5.0 }), visible: true });
    let (back, report) = round_trip(&Clipboard { nodes: vec![n], ..Clipboard::default() });
    assert!(report.dropped().contains(&Feature::Other("vectorcraft_effects".into())), "{:?}", report.dropped());
    assert_eq!(back.nodes.len(), 1);
    assert!(matches!(back.nodes[0].kind, NodeKind::Group { .. }), "{:?}", back.nodes[0].kind);
    let mut effects = 0;
    back.nodes[0].walk(&mut |c| effects += c.appearance.effects.len());
    assert_eq!(effects, 0);
    let b = back.nodes[0].geometric_bounds().unwrap();
    assert!((b.x0 - 5.0).abs() < 0.5 && (b.y1 - 45.0).abs() < 0.5, "{b:?}");
}

/// craft-libs' version 1.0 sample pastes its paths, gradients and image, and reports the text and
/// the node it draws as a fallback.
#[test]
fn the_sample_payload_pastes() {
    let decoded: Decoded = bundle::decode(fixtures::VECTOR_V1_0, &Limits::DEFAULT).unwrap();
    let (clip, report) = from_objects(decoded);
    let (mut paths, mut gradients, mut images) = (0, 0, 0);
    for n in &clip.nodes {
        n.walk(&mut |c| match &c.kind {
            NodeKind::Path { .. } => {
                paths += 1;
                gradients += c.appearance.items.iter().filter(|i| matches!(i.paint(), Paint::Gradient(_))).count();
            }
            NodeKind::Image(_) => images += 1,
            _ => {}
        });
    }
    assert!(paths >= 5 && gradients >= 1 && images >= 1, "{paths} paths, {gradients} gradients, {images} images");
    assert_eq!(clip.images.len(), 1);
    assert_eq!(clip.source_artboard, Some(Rect::new(0.0, 0.0, 612.0, 792.0)));
    let dropped = report.dropped();
    for f in [Feature::Other(fixtures::SAMPLE_REQUIREMENT.into()), Feature::Text, Feature::Profile] {
        assert!(dropped.contains(&f), "{f:?} not in {dropped:?}");
    }
}
