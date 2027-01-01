use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, Point, Rect, shapes};
use craft_objects::model::{
    Anchor, CharAttrs, Colour, ColourSpace, Fallback, Feature, Font, FontId, Frame, Generator, Node as CoNode, NodeId as CoId, NodeKind as CoKind,
    Paint as CoPaint, Paragraph, Run, Solid, Story, StoryId, SubPath, Text,
};
use craft_objects::{Decoded, Limits, Payload, Report, bundle, fixtures};
use serde_json::json;
use vectorcraft_color::{BlendMode, Color, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint, Swatch};
use vectorcraft_doc::appearance::{Arrowhead, Dash, FillLayer, StrokeLayer};
use vectorcraft_doc::text::{AreaOptions, FirstBaseline, FirstBaselineMeasure, Justify, VerticalAlign};
use vectorcraft_doc::{
    Appearance, AppearanceItem, CharStyle, Effect, ImageBlob, ImageObject, Node, NodeId, NodeKind, ParaStyle, TextKind, TextObject, TextRun,
};

use super::super::{Clipboard, WithoutProcessTag};
use super::{Requirement, from_objects, requirement, to_objects};

const ARTBOARD: Rect = Rect::new(100.0, 50.0, 700.0, 850.0);

fn round_trip(clip: &Clipboard) -> (Clipboard, Report) {
    let bytes = bundle::encode(&to_objects(clip), &Limits::DEFAULT).unwrap();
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
    let mut clip_group = Node::group(NodeId(5), vec![Arc::new(painted), Arc::new(clip_path)]);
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

#[test]
fn copied_objects_have_no_source_without_random_numbers() {
    let clip = Clipboard { source_doc: Some(1), ..sample() };
    assert!(to_objects(&clip).source.is_some());
    let _no_tag = WithoutProcessTag::new();
    let payload = to_objects(&clip);
    assert!(payload.source.is_none());
    assert_eq!(payload.nodes.len(), clip.nodes.len());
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
    // The clip group clips by its topmost member; its gradients keep their stops and places.
    let NodeKind::Group { children, clip: true } = &back.nodes[2].kind else { panic!("{:?}", back.nodes[2].kind) };
    assert!(children[1].is_clipping_path());
    let gradients: Vec<_> = children[0]
        .appearance
        .items
        .iter()
        .map(|i| match i.paint() {
            Paint::Gradient(g) => (g.gradient.stops.clone(), g.geom.unwrap()),
            p => panic!("{p:?}"),
        })
        .collect();
    let NodeKind::Group { children: was, .. } = &clip.nodes[2].kind else { panic!("{:?}", clip.nodes[2].kind) };
    for (i, (stops, geom)) in gradients.into_iter().enumerate() {
        let Paint::Gradient(g) = was[0].appearance.items[i].paint() else { panic!("item {i} is not a gradient") };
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

/// An end arrowhead on a subpath other than the last, which the format cannot place, pastes as its
/// fallback and the report names it.
#[test]
fn an_end_arrowhead_on_a_named_subpath_pastes_as_its_fallback() {
    let mut lines = line((0.0, 0.0), (100.0, 0.0));
    lines.subpaths.extend(line((0.0, 50.0), (100.0, 50.0)).subpaths);
    let mut stroke = StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 0.5)), 2.0);
    stroke.end_arrow = Some(Arrowhead::Triangle);
    let feature = Feature::Other("vectorcraft_arrowhead_subpath".into());
    let dropped = |stroke: &StrokeLayer| {
        let n = path(1, lines.clone(), vec![AppearanceItem::Stroke(stroke.clone())]);
        round_trip(&Clipboard { nodes: vec![n], ..Clipboard::default() }).1.dropped().contains(&feature)
    };
    for (named, lost) in [(None, false), (Some(0), true), (Some(1), false), (Some(usize::MAX), false)] {
        stroke.end_arrow_subpath = named;
        assert_eq!(dropped(&stroke), lost, "{named:?}");
    }
}

/// A stroke's weight, miter limit and dashes paste within the ranges a document takes.
#[test]
fn a_pasted_strokes_numbers_are_kept_in_range() {
    let max = vectorcraft_doc::MAX_COORD;
    let mut stroke = StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 0.5)), 2.0 * max);
    stroke.miter_limit = 9000.0;
    stroke.dash = Some(Dash { pattern: vec![2.0 * max, 2.0], offset: 0.0, align_corners: false });
    let n = path(1, line((0.0, 0.0), (100.0, 0.0)), vec![AppearanceItem::Stroke(stroke)]);
    let (back, _) = round_trip(&Clipboard { nodes: vec![n], ..Clipboard::default() });
    let st = back.nodes[0].appearance.stroke().expect("a stroke");
    assert_eq!((st.width, st.miter_limit), (max, 500.0));
    assert_eq!(st.dash.as_ref().map(|d| d.pattern.clone()), Some(vec![max, 2.0]));
}

/// A stroke's numbers are kept in range at the size the stroke pastes at, after the scale of its
/// object's transform.
#[test]
fn a_pasted_strokes_numbers_are_kept_in_range_at_its_objects_scale() {
    let max = vectorcraft_doc::MAX_COORD;
    for (length, scale, want) in [(3.0, 2.0, [6.0, 4.0]), (0.5 * max, 4.0, [max, 8.0]), (2.0 * max, 0.25, [0.5 * max, 0.5])] {
        let mut stroke = StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 0.5)), length);
        stroke.dash = Some(Dash { pattern: vec![length, 2.0], offset: 0.0, align_corners: false });
        let n = path(1, line((0.0, 0.0), (100.0, 0.0)), vec![AppearanceItem::Stroke(stroke)]);
        let mut payload = to_objects(&Clipboard { nodes: vec![n], ..Clipboard::default() });
        payload.nodes[0].transform = Some(Affine::scale(scale));
        let bytes = bundle::encode(&payload, &Limits::DEFAULT).unwrap();
        let (back, _) = from_objects(bundle::decode(&bytes, &Limits::DEFAULT).unwrap());
        let st = back.nodes[0].appearance.stroke().expect("a stroke");
        assert_eq!(st.width, want[0], "{length} at {scale}");
        assert_eq!(st.dash.as_ref().map(|d| d.pattern.clone()), Some(want.to_vec()), "{length} at {scale}");
    }
}

/// The report names a Smooth curve only for a gradient that draws one.
#[test]
fn a_smooth_midpoint_is_reported() {
    for (midpoint, reported) in [(0.8, true), (0.5, false)] {
        let first = GradientStop { midpoint, ..GradientStop::new(0.0, Color::rgb(0.0, 0.0, 0.0)) };
        let ramp = Gradient::new(GradientKind::Linear, vec![first, GradientStop::new(1.0, Color::rgb(1.0, 1.0, 1.0))]);
        let smooth = Gradient { midpoints: vectorcraft_color::MidpointCurve::Smooth, ..ramp };
        let paint = Paint::Gradient(Box::new(GradientPaint::new(smooth)));
        let n = path(1, shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 40.0)), vec![fill(paint)]);
        let (_, report) = round_trip(&Clipboard { nodes: vec![n], ..Clipboard::default() });
        let named = report.dropped().contains(&Feature::Other("vectorcraft_gradient_midpoints".into()));
        assert_eq!(named, reported, "midpoint {midpoint}: {:?}", report.dropped());
    }
    assert_eq!(requirement("vectorcraft_gradient_midpoints"), Some(Requirement::GradientMidpoints));
}

/// A contour gradient, which no gradient shape of the format draws, pastes as its fallback and the
/// report names it.
#[test]
fn a_contour_gradient_pastes_as_its_fallback() {
    let stops = vec![GradientStop::new(0.0, Color::rgb(0.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(1.0, 1.0, 1.0))];
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Contour, stops))));
    let n = path(1, shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 40.0)), vec![fill(paint)]);
    let (back, report) = round_trip(&Clipboard { nodes: vec![n], ..Clipboard::default() });
    assert!(report.dropped().contains(&Feature::Other("vectorcraft_contour_gradient".into())), "{:?}", report.dropped());
    assert_eq!(back.nodes.len(), 1);
    let mut contours = 0;
    back.nodes[0].walk(&mut |c| {
        contours += c.appearance.items.iter().filter(|i| matches!(i.paint(), Paint::Gradient(g) if g.gradient.kind == GradientKind::Contour)).count()
    });
    assert_eq!(contours, 0);
}

/// craft-libs' version 1.0 sample pastes its paths, gradients, image and type, its tables as
/// editable objects (the one in a story's text flow below the paragraph it followed), and reports
/// what it draws as a fallback or drops.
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
    for f in [Feature::Other(fixtures::SAMPLE_REQUIREMENT.into()), Feature::Profile, Feature::Table, Feature::InlineTable] {
        assert!(dropped.contains(&f), "{f:?} not in {dropped:?}");
    }
    // Its point, threaded and on-path text pastes as type.
    assert!(!dropped.contains(&Feature::Text), "{dropped:?}");
    let mut texts = vec![];
    let (mut table, mut inline) = (None, None);
    for n in &clip.nodes {
        n.walk(&mut |c| {
            if let NodeKind::Text(t) = &c.kind {
                texts.push(t.plain_text());
            }
            match c.name.as_deref() {
                Some("Price table") => table = Some(c.clone()),
                Some("Inline table") => inline = Some(c.clone()),
                _ => {}
            }
        });
    }
    // Four frames, the inline table's story without it, and six cells.
    assert_eq!(texts.len(), 11, "{texts:?}");
    for text in ["Point text", "Along a curve", "Before the table.\nAfter the table.", "Size", "A4"] {
        assert!(texts.contains(&text.to_string()), "{text:?} not in {texts:?}");
    }

    // The inline table: 2 × 1 at the area frame's left edge (400, 460), just below its first
    // paragraph's 10 pt line.
    let inline = inline.expect("the inline table pastes as a group named after it");
    let b = inline.geometric_bounds().unwrap();
    assert!((b.x0 - 400.0).abs() < 0.5 && (b.width() - 120.0).abs() < 1.0 && (b.height() - 16.0).abs() < 1.0, "{b:?}");
    assert!(b.y0 > 465.0 && b.y0 < 480.0, "{b:?}");

    // The 3 × 3 table: a group of filled cell rectangles, border paths and area type per cell
    // with text.
    let table = table.expect("the table pastes as a group named after it");
    assert!(matches!(table.kind, NodeKind::Group { .. }), "{:?}", table.kind);
    let (mut filled, mut stroked, mut cells) = (0, 0, vec![]);
    table.walk(&mut |c| match &c.kind {
        NodeKind::Path { .. } => {
            filled += usize::from(c.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(_))));
            stroked += usize::from(c.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(_))));
        }
        NodeKind::Text(t) => {
            assert!(matches!(t.kind, TextKind::Area { .. }), "{:?}", t.kind);
            cells.push(t.clone());
        }
        _ => {}
    });
    assert_eq!(filled, 2, "the two header cells have fills");
    assert!(stroked >= 4, "{stroked} border paths");
    let mut cell_texts: Vec<String> = cells.iter().map(|t| t.plain_text()).collect();
    cell_texts.sort();
    assert_eq!(cell_texts, ["2.50", "Item", "Price", "Tea"]);
    let b = table.geometric_bounds().unwrap();
    assert!((b.width() - 210.0).abs() < 1.5 && (b.height() - 56.0).abs() < 1.5, "{b:?}");

    // The header cells keep the `Table Head` paragraph style's link and the look it gives, and the
    // style its character attributes.
    assert!(!dropped.contains(&Feature::ParaStyle), "{dropped:?}");
    let head = clip.para_styles.iter().find(|s| s.name == "Table Head").unwrap();
    assert_eq!(head.char_attrs.get("size"), Some(&serde_json::json!(10.0)));
    assert_eq!(head.char_attrs.get("fill"), Some(&serde_json::to_value(Paint::solid(Color::rgb(1.0, 1.0, 1.0))).unwrap()));
    assert!(clip.para_styles.iter().any(|s| s.name == "Body" && s.char_attrs.is_empty()), "{:?}", clip.para_styles);
    let item = cells.iter().find(|t| t.plain_text() == "Item").unwrap();
    assert_eq!(item.para_at(0).style_name.as_deref(), Some("Table Head"));
    assert_eq!(item.para_at(0).justify, Justify::Center);
    assert_eq!((item.runs[0].style.size, item.runs[0].style.fill.clone()), (10.0, Paint::solid(Color::rgb(1.0, 1.0, 1.0))));
}

/// A copied style is written with what the document's Normal styles give type in it, also after the
/// copy went through the private flavour, and the Normal styles themselves are not pasted. Without
/// [`super::super::NormalType`] the tracking is 0.
#[test]
fn a_copied_paragraph_style_keeps_what_the_normal_styles_give_it() {
    let mut s = crate::Session::new();
    let mut run = |id: &str, p: serde_json::Value| s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"));
    run("file.new", json!({"width": 200, "height": 200}));
    let id = run("text.create", json!({"x": 10, "y": 50, "text": "Body"}))["id"].as_u64().unwrap();
    run("charStyle.setAttrs", json!({"name": "[Normal Character Style]", "attrs": {"baseline_shift": 3.0}}));
    run("paraStyle.setAttrs", json!({"name": "[Normal Paragraph Style]", "charAttrs": {"tracking": 40.0}}));
    run("paraStyle.new", json!({"name": "Body", "attrs": {}, "charAttrs": {"size": 24.0}}));
    run("paraStyle.apply", json!({"name": "Body", "id": id}));
    let doc = &s.doc().unwrap().doc;
    let clip = Clipboard::gather(doc, vec![doc.node(NodeId(id)).unwrap().clone()]);
    assert_eq!(clip.para_styles.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Body"]);
    for clip in [Clipboard::from_private(&clip.to_private()).unwrap(), clip] {
        let payload = to_objects(&clip);
        let chars = payload.para_styles.iter().find(|p| p.name == "Body").and_then(|p| p.char.as_ref()).unwrap();
        assert_eq!((chars.size, chars.tracking, chars.baseline_shift), (24.0, 40.0, 3.0));
    }
}

/// A copied character style is written over the Normal character style alone. With the character
/// attributes of the Normal paragraph style in it, the tracking is 40, and pasted into another
/// document the style would set it on all type it is applied to.
#[test]
fn a_copied_character_style_has_nothing_of_the_normal_paragraph_style() {
    let mut s = crate::Session::new();
    let mut run = |id: &str, p: serde_json::Value| s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"));
    run("file.new", json!({"width": 200, "height": 200}));
    let id = run("text.create", json!({"x": 10, "y": 50, "text": "Word"}))["id"].as_u64().unwrap();
    run("charStyle.setAttrs", json!({"name": "[Normal Character Style]", "attrs": {"baseline_shift": 3.0}}));
    run("paraStyle.setAttrs", json!({"name": "[Normal Paragraph Style]", "charAttrs": {"tracking": 40.0}}));
    run("charStyle.new", json!({"name": "Big", "attrs": {"size": 24.0}}));
    run("charStyle.apply", json!({"name": "Big", "id": id}));
    let doc = &s.doc().unwrap().doc;
    let payload = to_objects(&Clipboard::gather(doc, vec![doc.node(NodeId(id)).unwrap().clone()]));
    let chars = &payload.char_styles.iter().find(|c| c.name == "Big").unwrap().attrs;
    assert_eq!((chars.size, chars.tracking, chars.baseline_shift), (24.0, 0.0, 3.0));
}

/// A copied style keeps the spot ink that a Normal style gives it where no copied character shows
/// that ink, and a paste does not bring the ink. Without the swatches of
/// [`super::super::NormalType`] the style's fill names no ink.
#[test]
fn a_copied_style_keeps_the_spot_ink_of_the_normal_style() {
    for (kind, normal, param) in [("charStyle", "[Normal Character Style]", "attrs"), ("paraStyle", "[Normal Paragraph Style]", "charAttrs")] {
        let mut s = crate::Session::new();
        let run = |s: &mut crate::Session, id: &str, p: serde_json::Value| s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"));
        run(&mut s, "file.new", json!({"width": 200, "height": 200}));
        let id = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Body"}))["id"].as_u64().unwrap();
        run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff8000", "spot": true}));
        let Paint::Solid { color, .. } = s.doc().unwrap().doc.swatch("Ink").unwrap().paint else { panic!("not a color") };
        let ink = Paint::Solid { color, swatch: Some("Ink".into()), tint: 1.0 };
        run(&mut s, &format!("{kind}.setAttrs"), json!({"name": normal, param: {"fill": ink}}));
        run(&mut s, "paraStyle.new", json!({"name": "Body", "attrs": {}, "charAttrs": {"size": 24.0}}));
        run(&mut s, "paraStyle.apply", json!({"name": "Body", "id": id}));
        run(&mut s, "charStyle.new", json!({"name": "Red", "attrs": {"fill": Paint::solid(Color::rgb(1.0, 0.0, 0.0))}}));
        run(&mut s, "charStyle.apply", json!({"name": "Red", "id": id}));
        let doc = &s.doc().unwrap().doc;
        let clip = Clipboard::gather(doc, vec![doc.node(NodeId(id)).unwrap().clone()]);
        assert!(clip.swatches.iter().all(|w| w.name != "Ink"), "{normal}: a paste does not bring the ink");
        for clip in [Clipboard::from_private(&clip.to_private()).unwrap(), clip] {
            let payload = to_objects(&clip);
            let chars = payload.para_styles.iter().find(|p| p.name == "Body").and_then(|p| p.char.as_ref()).unwrap();
            let CoPaint::Solid(fill) = &chars.fill else { panic!("{normal}: {:?}", chars.fill) };
            assert_eq!(fill.colour.spot.as_deref(), Some("Ink"), "{normal}");
            let swatch = fill.swatch.map(|id| &payload.swatches[id.0 as usize]).unwrap();
            assert_eq!((swatch.name.as_str(), swatch.spot), ("Ink", true), "{normal}");
        }
    }
}

fn styled(size: f64, color: Color) -> CharStyle {
    CharStyle { size, fill: Paint::solid(color), ..CharStyle::default() }
}

fn text_node(id: u64, t: TextObject) -> Node {
    Node::new(NodeId(id), NodeKind::Text(Box::new(t)))
}

fn text_of(n: &Node) -> &TextObject {
    let NodeKind::Text(t) = &n.kind else { panic!("{:?}", n.kind) };
    t
}

fn assert_xf(a: Affine, b: Affine) {
    assert!(a.as_coeffs().iter().zip(b.as_coeffs()).all(|(x, y)| (x - y).abs() < 1e-9), "{a:?} != {b:?}");
}

/// Point, area and on-path type come back as type: text, runs, character and paragraph attributes,
/// frames and placement, and each carries its outlines for apps without editable text.
#[test]
fn type_round_trips_through_craft_objects() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let mut point = TextObject::point(Point::new(200.0, 100.0), "", CharStyle::default());
    point.runs = vec![TextRun::new("Hel", styled(24.0, red)), TextRun::new("lo\nWorld", styled(12.0, blue))];
    let para = |justify| ParaStyle { justify, space_after: 6.0, ..ParaStyle::default() };
    point.set_paragraph_styles(vec![para(Justify::Center), para(Justify::Right)]);

    let mut area = TextObject::point(Point::ZERO, "In an area", styled(10.0, blue));
    area.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 150.0, 80.0)) };
    area.xf = Affine::new([2.0, 0.0, 0.0, 2.0, 300.0, 300.0]);
    area.area = AreaOptions {
        columns: 2,
        gutter: 10.0,
        inset: 4.0,
        vertical_align: VerticalAlign::Center,
        first_baseline: FirstBaseline::CapHeight,
        ..AreaOptions::default()
    };

    let mut along = TextObject::point(Point::ZERO, "Along", styled(9.0, red));
    along.kind = TextKind::OnPath { path: line((0.0, 0.0), (200.0, 0.0)), start: 0.1, end: Some(0.9) };
    along.xf = Affine::translate((150.0, 500.0));

    let clip = Clipboard {
        nodes: vec![text_node(1, point), text_node(2, area), text_node(3, along)],
        source_artboard: Some(ARTBOARD),
        ..Clipboard::default()
    };
    let payload = to_objects(&clip);
    for n in &payload.nodes {
        assert!(matches!(&n.fallback, Some(Fallback::Nodes(nodes)) if !nodes.is_empty()), "{:?}", n.fallback);
        assert!(n.requires.is_empty(), "{:?}", n.requires);
    }
    let (back, report) = round_trip(&clip);
    assert!(report.is_empty(), "{:?}", report.dropped());
    assert_eq!(back.nodes.len(), 3);
    let page = Affine::translate(-ARTBOARD.origin().to_vec2());
    for (was, now) in clip.nodes.iter().zip(&back.nodes) {
        assert_xf(text_of(now).xf, page * text_of(was).xf);
    }

    let p = text_of(&back.nodes[0]);
    assert_eq!(p.kind, TextKind::Point);
    let runs: Vec<_> = p.runs.iter().map(|r| (r.text.as_str(), r.style.size, r.style.fill.clone())).collect();
    assert_eq!(runs, [("Hel", 24.0, Paint::solid(red)), ("lo\nWorld", 12.0, Paint::solid(blue))]);
    assert_eq!(p.runs[0].style.font_family, CharStyle::default().font_family);
    let paras: Vec<_> = p.paragraph_styles().iter().map(|s| (s.justify, s.space_after)).collect();
    assert_eq!(paras, [(Justify::Center, 6.0), (Justify::Right, 6.0)]);

    let a = text_of(&back.nodes[1]);
    let TextKind::Area { frame } = &a.kind else { panic!("{:?}", a.kind) };
    assert_eq!(frame.bounds(), Some(Rect::new(0.0, 0.0, 150.0, 80.0)));
    assert_eq!((a.area.columns, a.area.gutter, a.area.inset), (2, 10.0, 4.0));
    assert_eq!((a.area.vertical_align, a.area.first_baseline), (VerticalAlign::Center, FirstBaseline::CapHeight));
    assert_eq!((a.plain_text(), a.runs[0].style.size), ("In an area".to_string(), 10.0));

    let o = text_of(&back.nodes[2]);
    let TextKind::OnPath { path, start, end } = &o.kind else { panic!("{:?}", o.kind) };
    assert_eq!(path.bounds(), Some(Rect::new(0.0, 0.0, 200.0, 0.0)));
    assert!((start - 0.1).abs() < 1e-9 && end.is_some_and(|e| (e - 0.9).abs() < 1e-9), "{start} {end:?}");
    assert_eq!(o.plain_text(), "Along");
}

/// Independent character fill and stroke opacities survive a shared clipboard round trip.
#[test]
fn character_paint_opacity_round_trips_through_craft_objects() {
    let fill = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let stroke = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    let style =
        CharStyle { fill: fill.clone(), fill_opacity: 0.3, stroke: stroke.clone(), stroke_width: 2.0, stroke_opacity: 0.6, ..Default::default() };
    let point = TextObject::point(Point::new(200.0, 100.0), "Label", style);
    let clip = Clipboard { nodes: vec![text_node(1, point)], source_artboard: Some(ARTBOARD), ..Clipboard::default() };
    let (back, report) = round_trip(&clip);
    assert!(!report.dropped().contains(&Feature::Opacity), "{:?}", report.dropped());
    let st = &text_of(&back.nodes[0]).runs[0].style;
    assert_eq!((&st.fill, &st.stroke, st.stroke_width), (&fill, &stroke, 2.0));
    assert_eq!((st.fill_opacity, st.stroke_opacity), (0.3, 0.6));
}

/// Area frames keep their shared story and its order through the clipboard, even when their
/// paint order differs from their thread order.
#[test]
fn a_threaded_story_round_trips_in_frame_order() {
    let text = "one two three four five six seven eight nine ten eleven twelve thirteen fourteen";
    let mut payload = Payload::new(Generator { app: "Test".into(), version: "1".into() });
    payload.fonts = vec![Font::new(CharStyle::default().font_family, "Regular")];
    payload.stories = vec![Story {
        text: text.into(),
        paragraphs: vec![Paragraph::default()],
        runs: vec![Run::new(text.len(), CharAttrs::new(FontId(0), 12.0))],
        frames: vec![CoId(1), CoId(2)],
    }];
    let frame = |id, x: f64| {
        let path = SubPath::from_geom(&shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 20.0)));
        let mut n = CoNode::new(CoId(id), CoKind::Text(Text::new(StoryId(0), Frame::Area { path })));
        n.transform = Some(Affine::translate((x, 0.0)));
        n
    };
    // The tree holds the frames in another order than the thread.
    payload.nodes = vec![frame(2, 200.0), frame(1, 0.0)];
    let bytes = bundle::encode(&payload, &Limits::DEFAULT).unwrap();
    let (back, report) = from_objects(bundle::decode(&bytes, &Limits::DEFAULT).unwrap());
    assert!(!report.dropped().contains(&Feature::ThreadedText), "{:?}", report.dropped());
    assert_eq!(back.text_threads, vec![vec![back.nodes[1].id, back.nodes[0].id]]);
    let (second, first) = (text_of(&back.nodes[0]), text_of(&back.nodes[1]));
    assert_xf(first.xf, Affine::IDENTITY);
    let (a, b) = (first.plain_text(), second.plain_text());
    assert!(a.starts_with("one") && !b.is_empty(), "{a:?} | {b:?}");
    assert_eq!(a + &b, text);
    let out = to_objects(&back);
    let [story] = out.stories.as_slice() else { panic!("the two frames should share a story") };
    assert_eq!(story.text, text);
    assert_eq!(story.frames, [out.nodes[1].id, out.nodes[0].id]);
    let bytes = bundle::encode(&out, &Limits::DEFAULT).unwrap();
    let (clip, _) = from_objects(bundle::decode(&bytes, &Limits::DEFAULT).unwrap());
    let mut session = crate::Session::new();
    session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    session.adopt_copy(clip);
    session.execute("edit.pasteInPlace", &json!({})).unwrap();
    let doc = &session.active().unwrap().doc;
    let [thread] = doc.text_threads.as_slice() else { panic!("the destination should have one thread") };
    let first = text_of(doc.node(thread[0]).unwrap());
    let second = text_of(doc.node(thread[1]).unwrap());
    assert!(first.xf.translation().x < second.xf.translation().x);
    assert_eq!(first.plain_text() + &second.plain_text(), text);
}

/// A thread of area type and type on a path, copied from a Display P3 document, stays linked in a
/// ProPhoto RGB one, and every frame's type takes its converted color.
#[test]
fn a_thread_onto_a_path_stays_linked_and_converts_its_colors() {
    use vectorcraft_color::cms::{self, Cms, ColorSettings, IccProfile};

    let settings = ColorSettings::default();
    let numbers = [0.62, 0.35, 0.21];
    let style = styled(12.0, Color::rgb(numbers[0], numbers[1], numbers[2]));
    let mut area = TextObject::point(Point::ZERO, "one two three ", style.clone());
    area.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 20.0)) };
    let mut along = TextObject::point(Point::ZERO, "four five six seven", style);
    along.kind = TextKind::OnPath { path: line((0.0, 100.0), (400.0, 100.0)), start: 0.0, end: None };
    let clip = Clipboard {
        nodes: vec![text_node(1, area), text_node(2, along)],
        text_threads: vec![vec![NodeId(1), NodeId(2)]],
        source_profiles: Some([cms::DISPLAY_P3.into(), settings.cmyk.clone()]),
        ..Clipboard::default()
    };
    let payload = to_objects(&clip);
    assert_eq!(payload.stories.len(), 1, "the frames share a story");
    let destination = Cms::new(&ColorSettings { rgb: cms::PROPHOTO_RGB.into(), ..settings }).unwrap();
    let bytes = bundle::encode(&payload, &Limits::DEFAULT).unwrap();
    let (back, report) = super::from_objects_in(bundle::decode(&bytes, &Limits::DEFAULT).unwrap(), &destination);
    assert!(!report.dropped().contains(&Feature::ThreadedText), "{:?}", report.dropped());
    assert_eq!(back.text_threads, [vec![back.nodes[0].id, back.nodes[1].id]]);
    let (first, second) = (text_of(&back.nodes[0]), text_of(&back.nodes[1]));
    assert!(matches!(second.kind, TextKind::OnPath { .. }), "{:?}", second.kind);
    assert_eq!(first.plain_text() + &second.plain_text(), "one two three four five six seven");

    let p3 = IccProfile::from_bytes(None, &cms::icc_bytes(cms::DISPLAY_P3).unwrap()).unwrap();
    let converted = destination.tagged_to_rgb(&p3, &numbers).unwrap();
    assert_ne!(converted, numbers);
    for run in first.runs.iter().chain(&second.runs) {
        let Paint::Solid { color: Color::Rgb { r, g, b }, .. } = &run.style.fill else { panic!("{:?}", run.style.fill) };
        assert!([*r, *g, *b].iter().zip(converted).all(|(got, want)| (got - want).abs() < 1e-4), "{:?}", run.style.fill);
    }
}

/// Type in a round frame pastes as type whose lines are measured by their cap height. Type from an
/// older document that isn't measured so carries its outlines for a paste to keep its lines.
#[test]
fn type_in_a_round_frame_needs_its_outlines_only_when_its_lines_would_move() {
    let mut new = TextObject::point(Point::ZERO, "In a circle", styled(10.0, Color::rgb(0.0, 0.0, 1.0)));
    new.set_new_frame(shapes::ellipse(Rect::new(0.0, 0.0, 150.0, 150.0)));
    let mut old = new.clone();
    old.cap_height_lines = false;
    let mut old_rect = old.clone();
    let anchors = [(0.0, 0.0), (75.0, 0.0), (150.0, 0.0), (150.0, 150.0), (0.0, 150.0)].map(|(x, y)| Anchor::corner(Point::new(x, y)));
    old_rect.kind = TextKind::Area { frame: SubPath::to_geom(&[SubPath::new(anchors.to_vec(), true)]) };
    let clip = Clipboard {
        nodes: vec![text_node(1, new), text_node(2, old), text_node(3, old_rect)],
        source_artboard: Some(ARTBOARD),
        ..Clipboard::default()
    };
    let payload = to_objects(&clip);
    let needs: Vec<bool> = payload.nodes.iter().map(|n| !n.requires.is_empty()).collect();
    assert_eq!(needs, [false, true, false]);
    let (back, _) = round_trip(&clip);
    assert!(text_of(&back.nodes[0]).cap_height_lines);
    assert!(!matches!(back.nodes[1].kind, NodeKind::Text(_)), "{:?}", back.nodes[1].kind);
}

/// How far below the top of its frame each line of area type `t` is.
fn baselines(t: &TextObject) -> Vec<f64> {
    let TextKind::Area { frame } = &t.kind else { panic!("area type: {:?}", t.kind) };
    let top = frame.bounds().unwrap().y0;
    vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).lines.iter().map(|l| l.baseline - top).collect()
}

/// Type whose Ascent goes by its letters pastes as type with a fixed first baseline where its first line
/// was, in a rectangle and in a round frame, at the top, centered, at the bottom and justified. Type
/// whose Ascent goes by the font's metrics pastes with an Ascent, and vertical type, whose Ascent is the
/// font's either way, is copied with one.
#[test]
fn an_ascent_by_the_letters_pastes_with_its_lines_in_place() {
    let typed = |frame: PathData, vertical_align: VerticalAlign| {
        let mut t = TextObject::point(Point::ZERO, "One\nTwo\nThree", styled(10.0, Color::rgb(0.0, 0.0, 1.0)));
        t.set_new_frame(frame);
        t.area.vertical_align = vertical_align;
        t
    };
    let square = Rect::new(0.0, 0.0, 150.0, 150.0);
    let mut rows = vec![];
    for align in VerticalAlign::ALL {
        rows.extend([shapes::rectangle(square), shapes::ellipse(square)].map(|frame| (typed(frame, align), FirstBaseline::Fixed)));
    }
    let mut by_font = typed(shapes::rectangle(square), VerticalAlign::Top);
    by_font.area.first_baseline_measure = FirstBaselineMeasure::Font;
    assert!(baselines(&by_font)[0] > baselines(&rows[0].0)[0] + 1.0, "the measures differ");
    rows.push((by_font, FirstBaseline::Ascent));
    let copied = |t: TextObject| Clipboard { nodes: vec![text_node(1, t)], source_artboard: Some(ARTBOARD), ..Clipboard::default() };
    for (t, first_baseline) in rows {
        let what = format!("{:?}", t.area);
        let want = baselines(&t);
        assert_eq!(want.len(), 3, "{what}");
        let (back, _) = round_trip(&copied(t));
        let pasted = text_of(&back.nodes[0]);
        assert_eq!(pasted.area.first_baseline, first_baseline, "{what}");
        let got = baselines(pasted);
        assert_eq!(got.len(), want.len(), "{what}");
        assert!(got.iter().zip(&want).all(|(a, b)| (a - b).abs() < 1e-6), "{what}: {got:?}, not {want:?}");
    }
    let mut vertical = typed(shapes::rectangle(square), VerticalAlign::Top);
    vertical.vertical = true;
    let payload = to_objects(&copied(vertical));
    let CoKind::Text(text) = &payload.nodes[0].kind else { panic!("{:?}", payload.nodes[0].kind) };
    assert!(matches!(text.first_baseline, craft_objects::model::FirstBaseline::Ascent), "{:?}", text.first_baseline);
}

/// Area type whose lines a file set lower than its options put them pastes as type, its lines in the
/// same places. Justified type whose last line is lower too has no options for that and pastes as its
/// fallback. Type in a frame too short for a line stays type.
#[test]
fn type_whose_lines_its_file_set_lower_pastes_with_its_lines_in_place() {
    let shifted = |vertical_align: VerticalAlign, (first, last): (f64, f64)| {
        let mut t = TextObject::point(Point::ZERO, "One\nTwo\nThree", styled(10.0, Color::rgb(0.0, 0.0, 1.0)));
        t.set_new_frame(shapes::rectangle(Rect::new(0.0, 0.0, 150.0, 150.0)));
        t.area.vertical_align = vertical_align;
        let (first_baseline, first_baseline_measure) = (t.area.first_baseline, t.area.measure());
        t.area.line_shift = Some(vectorcraft_doc::LineShift { first_baseline, first_baseline_measure, vertical_align, first, last });
        t
    };
    for (align, shares, live) in [
        (VerticalAlign::Top, (0.2, 0.0), true),
        (VerticalAlign::Center, (-0.2, 0.0), true),
        (VerticalAlign::Bottom, (-0.2, 0.0), true),
        (VerticalAlign::Justify, (0.2, 0.0), true),
        (VerticalAlign::Justify, (0.2, -0.2), false),
    ] {
        let t = shifted(align, shares);
        let mut plain = t.clone();
        plain.area.line_shift = None;
        let want = baselines(&t);
        assert_eq!(want.len(), 3, "{align:?}");
        assert!(want.iter().zip(baselines(&plain)).any(|(a, b)| (a - b).abs() > 1.0), "{align:?}: the lines are lower or higher");
        let clip = Clipboard { nodes: vec![text_node(1, t)], source_artboard: Some(ARTBOARD), ..Clipboard::default() };
        let (back, _) = round_trip(&clip);
        assert_eq!(matches!(back.nodes[0].kind, NodeKind::Text(_)), live, "{align:?} {shares:?}");
        if live {
            let pasted = text_of(&back.nodes[0]);
            if align == VerticalAlign::Justify {
                assert_eq!(pasted.area.vertical_align, align);
            }
            let got = baselines(pasted);
            assert_eq!(got.len(), want.len(), "{align:?}");
            assert!(got.iter().zip(&want).all(|(a, b)| (a - b).abs() < 1e-6), "{align:?}: {got:?}, not {want:?}");
        }
    }
    let mut short = shifted(VerticalAlign::Center, (0.2, 0.0));
    short.set_new_frame(shapes::rectangle(Rect::new(0.0, 0.0, 150.0, 2.0)));
    assert_eq!(baselines(&short), Vec::<f64>::new());
    let clip = Clipboard { nodes: vec![text_node(1, short)], source_artboard: Some(ARTBOARD), ..Clipboard::default() };
    assert_eq!(text_of(&round_trip(&clip).0.nodes[0]).plain_text(), "One\nTwo\nThree");
}

/// A frame whose centered or justified lines go lower than its options put them pastes linked.
/// A frame that could take lines from its successor pastes as its fallback. The last frame can
/// paste linked with lines that start higher. Each frame keeps its own lines.
#[test]
fn a_thread_whose_lines_its_file_set_higher_leaves_each_frame_its_lines() {
    let lines = |t: &TextObject| vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).lines;
    let rows = [
        (VerticalAlign::Center, 0.2, 0.0, true),
        (VerticalAlign::Center, -0.9, 0.0, false),
        (VerticalAlign::Center, 0.0, -0.9, true),
        (VerticalAlign::Justify, 0.2, 0.0, true),
        (VerticalAlign::Justify, -0.9, 0.0, false),
        (VerticalAlign::Justify, 0.0, -0.9, true),
    ];
    for first_baseline_measure in [FirstBaselineMeasure::Font, FirstBaselineMeasure::Letters] {
        // A word a line, the first line lower by `first` of its ascent.
        let words = |text: &str, height: f64, vertical_align, first: f64| {
            let mut t = TextObject::point(Point::ZERO, text, styled(10.0, Color::rgb(0.0, 0.0, 1.0)));
            t.set_new_frame(shapes::rectangle(Rect::new(0.0, 0.0, 26.0, height)));
            (t.area.vertical_align, t.area.first_baseline_measure) = (vertical_align, first_baseline_measure);
            t.area.line_shift = Some(vectorcraft_doc::LineShift { first_baseline_measure, vertical_align, first, ..Default::default() });
            t
        };
        let tall = lines(&words("One Two Six", 150.0, VerticalAlign::Top, 0.0));
        assert_eq!(tall.len(), 3);
        // Half a point short of a third line.
        let height = tall[2].baseline + tall[2].descent - 0.5;
        for (align, first, second, linked) in rows {
            let what = format!("{first_baseline_measure:?} {align:?} {first} {second}");
            let one = words("One Two ", height, align, first);
            let start = lines(&one)[0].baseline;
            if first != 0.0 {
                assert_eq!(start > tall[0].baseline, first > 0.0, "{what}: {start}");
            }
            let clip = Clipboard {
                nodes: vec![text_node(1, one), text_node(2, words("Six Ten", height, align, second))],
                text_threads: vec![vec![NodeId(1), NodeId(2)]],
                source_artboard: Some(ARTBOARD),
                ..Clipboard::default()
            };
            let (back, _) = round_trip(&clip);
            assert_eq!((back.nodes.len(), back.text_threads.len()), (2, usize::from(linked)), "{what}");
            assert_eq!(matches!(back.nodes[0].kind, NodeKind::Text(_)), linked, "{what}");
            if linked {
                assert_eq!(text_of(&back.nodes[0]).plain_text().trim_end(), "One Two");
            }
            assert_eq!(text_of(&back.nodes[1]).plain_text(), "Six Ten", "{what}");
        }
    }
}

/// An image placed by a transform, with an effect, pastes as its fallback where it was.
#[test]
fn a_placed_image_with_an_effect_pastes_where_it_was() {
    let blob = ImageBlob::png(fixtures::PNG_2X2.to_vec());
    let key = blob.content_key();
    let xf = Affine::new([10.0, 0.0, 0.0, 10.0, 500.0, 500.0]);
    let image = ImageObject { key: key.clone(), width: 2, height: 2, xf, link: None, placement: Default::default(), pixels: None };
    let mut n = Node::new(NodeId(1), NodeKind::Image(Box::new(image)));
    n.appearance.effects.push(Effect {
        id: "stylize.dropShadow".into(),
        params: json!({ "x": 10, "y": 0, "blur": 0, "opacity": 100 }),
        visible: true,
    });
    let (back, report) = round_trip(&Clipboard { nodes: vec![n], images: [(key, blob)].into(), ..Clipboard::default() });
    assert!(report.dropped().contains(&Feature::Other("vectorcraft_effects".into())), "{:?}", report.dropped());
    // The fallback covers the image and its shadow, with at most a margin round them.
    let b = back.nodes[0].geometric_bounds().unwrap();
    let drawn = Rect::new(500.0, 500.0, 530.0, 520.0);
    assert!(b.inflate(0.5, 0.5).contains_rect(drawn) && drawn.inflate(15.0, 15.0).contains_rect(b), "{b:?} != {drawn:?}");
}

/// Runs and paragraphs whose boundaries fall between multi-byte characters keep their text and
/// attributes.
#[test]
fn non_ascii_runs_and_paragraphs_round_trip() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let mut t = TextObject::point(Point::new(200.0, 100.0), "", CharStyle::default());
    t.runs = vec![TextRun::new("Grüße ", styled(24.0, red)), TextRun::new("日本\n語é", styled(12.0, blue)), TextRun::new("🙂", styled(18.0, red))];
    let para = |justify| ParaStyle { justify, ..ParaStyle::default() };
    t.set_paragraph_styles(vec![para(Justify::Center), para(Justify::Right)]);
    let (back, report) = round_trip(&Clipboard { nodes: vec![text_node(1, t)], ..Clipboard::default() });
    assert!(report.is_empty(), "{:?}", report.dropped());
    let p = text_of(&back.nodes[0]);
    let runs: Vec<_> = p.runs.iter().map(|r| (r.text.as_str(), r.style.size)).collect();
    assert_eq!(runs, [("Grüße ", 24.0), ("日本\n語é", 12.0), ("🙂", 18.0)]);
    let paras: Vec<_> = p.paragraph_styles().iter().map(|s| s.justify).collect();
    assert_eq!(paras, [Justify::Center, Justify::Right]);
}

/// Type on a closed path whose span runs on past the path's start is written as a span from 0
/// on the path started at the type's start, and pastes in the same place.
#[test]
fn closed_path_type_past_the_paths_start_round_trips() {
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
    let at = |path: &PathData, f: f64| {
        let arc = craft_geom::ArcPath::new(path);
        arc.at(f * arc.len()).0
    };
    for (start, end, run) in [(0.7, Some(0.2), 0.5), (0.3, None, 1.0)] {
        let mut t = TextObject::point(Point::ZERO, "Round", styled(9.0, Color::rgb(1.0, 0.0, 0.0)));
        t.kind = TextKind::OnPath { path: square.clone(), start, end };
        let clip = Clipboard { nodes: vec![text_node(1, t)], ..Clipboard::default() };
        let payload = to_objects(&clip);
        let CoKind::Text(text) = &payload.nodes[0].kind else { panic!("{:?}", payload.nodes[0].kind) };
        let Frame::OnPath { start: s, end: e, .. } = &text.frame else { panic!("{:?}", text.frame) };
        assert!(*s == 0.0 && (e - run).abs() < 1e-9, "{s} {e}");
        let (back, report) = round_trip(&clip);
        assert!(report.is_empty(), "{:?}", report.dropped());
        let TextKind::OnPath { path, start: s, end: e } = &text_of(&back.nodes[0]).kind else { panic!() };
        let near = |a: Point, b: Point| assert!((a - b).hypot() < 1e-3, "{a:?} != {b:?}");
        near(at(path, *s), at(&square, start));
        let e = e.unwrap_or(*s + 1.0);
        assert!((e - s - run).abs() < 1e-6, "{s} {e}");
        near(at(path, e), at(&square, start + run));
    }
}

/// The minimal payload with a fill of each of `fills`, front to back, and `swatches`, pasted.
fn paste_fills(fills: Vec<CoPaint>, swatches: Vec<craft_objects::model::Swatch>) -> (Clipboard, Report) {
    let mut payload = fixtures::minimal();
    let CoKind::Path(p) = &mut payload.nodes[0].kind else { panic!("{:?}", payload.nodes[0].kind) };
    p.fills = fills;
    payload.swatches = swatches;
    from_objects(Decoded { payload, report: Report::default() })
}

/// The gray of ink `i` at half strength, with no swatch named for it.
fn spot_fill(i: usize) -> CoPaint {
    let colour = Colour { space: ColourSpace::Gray, components: vec![0.5], profile: None, spot: Some(format!("Ink {i}")) };
    CoPaint::Solid(Solid { colour, opacity: 1.0, swatch: None, tint: Some(0.5) })
}

/// Each spot ink is looked up once by its name to make its swatch.
#[test]
fn each_pasted_spot_ink_is_looked_up_once() {
    const INKS: usize = 200;
    let before = super::read::SWATCH_LOOKUPS.with(std::cell::Cell::get);
    let (clip, report) = paste_fills((0..INKS).map(spot_fill).collect(), vec![]);
    assert_eq!(super::read::SWATCH_LOOKUPS.with(std::cell::Cell::get) - before, INKS);
    assert_eq!(clip.swatches.iter().filter(|s| s.spot).count(), INKS);
    assert_eq!(report.dropped(), []);
}

/// Past the limit on linked swatches a paint keeps the color it shows, with no link or tint, and
/// the paste reports it: a spot ink's as a spot color, and one linked to a swatch of the payload
/// as a swatch.
#[test]
fn paints_past_the_swatch_limit_paste_without_their_links() {
    use craft_objects::model::{Gradient as CoGradient, Stop, SwatchId};
    let max = super::read::MAX_LINKED;
    let grey = || Colour { space: ColourSpace::Gray, components: vec![0.5], profile: None, spot: None };
    let plain = |swatch| CoPaint::Solid(Solid { colour: grey(), opacity: 1.0, swatch, tint: None });
    let swatches = |n: usize| {
        let one = |i| craft_objects::model::Swatch { name: format!("Swatch {i}"), paint: plain(None), global: true, spot: false };
        (0..n).map(one).collect::<Vec<_>>()
    };
    let linked = |i: usize| plain(Some(SwatchId(i as u32)));
    let stop = |offset| Stop { offset, colour: grey(), opacity: 1.0, midpoint: 0.5 };
    let gradient = |i: usize| {
        CoPaint::Gradient(CoGradient {
            shape: Default::default(),
            stops: vec![stop(0.0), stop(1.0)],
            start: Point::new(0.0, 0.0),
            end: Point::new(80.0, 0.0),
            focal: None,
            swatch: Some(SwatchId(i as u32)),
            transform: None,
        })
    };
    let links = |clip: &Clipboard| -> Vec<Option<String>> {
        let items = &clip.nodes[0].appearance.items;
        items
            .iter()
            .map(|item| match item.paint() {
                Paint::Solid { swatch, tint, color } => {
                    assert_eq!(*color, Color::gray(0.5));
                    assert_eq!(*tint, if swatch.as_deref().is_some_and(|n| n.starts_with("Ink")) { 0.5 } else { 1.0 });
                    swatch.clone()
                }
                Paint::Gradient(g) => g.swatch.clone(),
                p => panic!("{p:?}"),
            })
            .collect()
    };

    // Swatches that no paint links to take no room.
    let (clip, report) = paste_fills(vec![linked(max), spot_fill(0)], swatches(max + 1));
    assert_eq!(links(&clip), [Some(format!("Swatch {max}")), Some("Ink 0".to_string())]);
    assert_eq!(report.dropped(), []);

    // The first `max` swatches linked fill it; paints of theirs still link after that.
    let past = |last: CoPaint| {
        let fills = (0..max).map(linked).chain([last, linked(0)]).collect();
        let (clip, report) = paste_fills(fills, swatches(max + 1));
        let links = links(&clip);
        assert_eq!(links[..max].iter().flatten().count(), max);
        assert_eq!(links[max + 1].as_deref(), Some("Swatch 0"));
        (links[max].clone(), report.dropped().to_vec())
    };
    assert_eq!(past(linked(max)), (None, vec![Feature::Swatch]));
    assert_eq!(past(gradient(max)), (None, vec![Feature::Swatch]));
    assert_eq!(past(spot_fill(0)), (None, vec![Feature::SpotColour]));
}

/// The format's gray is lightness (0 black, 1 white) and VectorCraft's is ink (0 white, 1 black):
/// a payload's dark gray pastes as much ink, and much ink copies as a dark gray.
#[test]
fn gray_is_lightness_in_the_format_and_ink_in_vectorcraft() {
    let dark = Colour { space: ColourSpace::Gray, components: vec![0.2], profile: None, spot: None };
    let mut payload = fixtures::minimal();
    let CoKind::Path(p) = &mut payload.nodes[0].kind else { panic!("{:?}", payload.nodes[0].kind) };
    p.fills = vec![CoPaint::Solid(Solid { colour: dark, opacity: 1.0, swatch: None, tint: None })];
    let bytes = bundle::encode(&payload, &Limits::DEFAULT).unwrap();
    let (clip, _) = from_objects(bundle::decode(&bytes, &Limits::DEFAULT).unwrap());
    let paint = clip.nodes[0].appearance.items[0].paint();
    assert!(matches!(paint, Paint::Solid { color: Color::Gray { k }, .. } if (k - 0.8).abs() < 1e-6), "{paint:?}");

    let n = path(1, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), vec![fill(Paint::solid(Color::gray(0.8)))]);
    let out = to_objects(&Clipboard { nodes: vec![n], ..Clipboard::default() });
    let CoKind::Path(p) = &out.nodes[0].kind else { panic!("{:?}", out.nodes[0].kind) };
    let [CoPaint::Solid(s)] = p.fills.as_slice() else { panic!("{:?}", p.fills) };
    assert_eq!(s.colour.space, ColourSpace::Gray);
    assert!((s.colour.components[0] - 0.2).abs() < 1e-6, "{:?}", s.colour.components);
}

#[test]
fn mixed_clipboard_profiles_convert_each_paint_to_the_destination() {
    use craft_objects::model::{Profile, ProfileId};
    use vectorcraft_color::cms::{self, Cms, ColorSettings, IccProfile};

    let destination = Cms::new(&ColorSettings { rgb: cms::PROPHOTO_RGB.into(), ..ColorSettings::default() }).unwrap();
    let numbers = [0.62, 0.35, 0.21];
    let p3 = cms::icc_bytes(cms::DISPLAY_P3).unwrap();
    let srgb = cms::icc_bytes(cms::SRGB).unwrap();
    let target = cms::icc_bytes(cms::PROPHOTO_RGB).unwrap();
    let target = IccProfile::from_bytes(None, &target).unwrap();
    let mut payload = fixtures::minimal();
    payload.profiles.push(Profile { name: "Built-in RGB".into(), icc_hash: super::write::icc_hash(&p3), bytes: None });
    let asset = payload.add_asset("application/vnd.iccprofile", srgb.to_vec());
    payload.profiles.push(Profile { name: "Embedded RGB".into(), icc_hash: super::write::icc_hash(&srgb), bytes: Some(asset) });
    let CoKind::Path(path) = &mut payload.nodes[0].kind else { panic!("fixture must have a path") };
    path.fills = [ProfileId(0), ProfileId(1)]
        .into_iter()
        .map(|id| {
            CoPaint::Solid(Solid {
                colour: Colour { space: ColourSpace::Rgb, components: numbers.map(f64::from).to_vec(), profile: Some(id), spot: None },
                opacity: 1.0,
                swatch: None,
                tint: None,
            })
        })
        .collect();

    let bytes = bundle::encode(&payload, &Limits::DEFAULT).unwrap();
    let decoded = bundle::decode(&bytes, &Limits::DEFAULT).unwrap();
    let (clip, report) = Clipboard::from_copy_in(super::super::OBJECTS, &bytes, &destination).unwrap();
    assert!(!report.dropped().contains(&Feature::Profile));
    let [one, other] = clip.nodes[0].appearance.items.as_slice() else { panic!("expected both fills") };
    assert_ne!(one.paint(), other.paint(), "equal channels with different profiles must look different");
    for (paint, bytes) in [(one.paint(), p3), (other.paint(), srgb)] {
        let profile = IccProfile::from_bytes(None, &bytes).unwrap();
        let [r, g, b] = profile.to_rgb_of(&target, &numbers, destination.settings().intent, destination.settings().bpc).unwrap();
        assert_eq!(*paint, Paint::solid(Color::rgb(r, g, b)));
    }
    assert_eq!(super::from_objects_in(decoded, &destination).0.nodes, clip.nodes);
}

/// The SVG made of a copy that was read for a document with a profile of its own shows the colors
/// through that profile, which they were converted into.
#[test]
fn the_svg_of_a_copy_read_for_a_document_shows_its_colors_through_the_documents_profile() {
    use vectorcraft_color::cms;

    let mut payload = fixtures::minimal();
    let CoKind::Path(path) = &mut payload.nodes[0].kind else { panic!("fixture must have a path") };
    let colour = Colour { space: ColourSpace::Cmyk, components: vec![0.9, 0.2, 0.1, 0.1], profile: None, spot: None };
    path.fills = vec![CoPaint::Solid(Solid { colour, opacity: 1.0, swatch: None, tint: None })];
    let bytes = bundle::encode(&payload, &Limits::DEFAULT).unwrap();

    let destination = cms::for_document(None, Some(cms::FOGRA51_CMYK));
    let (clip, _) = Clipboard::from_copy_in(super::super::OBJECTS, &bytes, &destination).unwrap();
    let Paint::Solid { color, .. } = clip.nodes[0].appearance.items[0].paint() else { panic!("expected a solid fill") };
    let shown = cms::with_active(destination, || color.to_hex());
    assert_ne!(shown, cms::with_active(cms::working(), || color.to_hex()), "the profiles show the color differently");
    let svg = clip.svg().unwrap();
    assert!(svg.contains(&shown), "{shown}: {svg}");

    // The profiles that are the working ones are not a document's own.
    let (clip, _) = Clipboard::from_copy_in(super::super::OBJECTS, &bytes, &cms::working()).unwrap();
    assert_eq!(clip.source_settings.color_profiles, vectorcraft_doc::ColorProfiles::default());
}

/// Versions up to 0.27 put Display P3 on the clipboard by its ID alone, and packed it into a file
/// of another ID. This version sends the file along.
#[test]
fn display_p3_paint_copied_by_an_earlier_version_keeps_its_profile() {
    use craft_objects::model::{Profile, ProfileId};
    use vectorcraft_color::cms::{self, Cms, IccProfile};

    let numbers = [0.9, 0.2, 0.1];
    let mut payload = fixtures::minimal();
    payload.profiles.push(Profile { name: cms::DISPLAY_P3.into(), icc_hash: "debc00887d205cb9b3e6824a60bb4dd1".into(), bytes: None });
    let CoKind::Path(path) = &mut payload.nodes[0].kind else { panic!("fixture must have a path") };
    let colour = Colour { space: ColourSpace::Rgb, components: numbers.map(f64::from).to_vec(), profile: Some(ProfileId(0)), spot: None };
    path.fills = vec![CoPaint::Solid(Solid { colour, opacity: 1.0, swatch: None, tint: None })];

    let destination = Cms::default();
    let bytes = bundle::encode(&payload, &Limits::DEFAULT).unwrap();
    let (clip, report) = Clipboard::from_copy_in(super::super::OBJECTS, &bytes, &destination).unwrap();
    assert!(!report.dropped().contains(&Feature::Profile));
    let p3 = IccProfile::from_bytes(None, &cms::icc_bytes(cms::DISPLAY_P3).unwrap()).unwrap();
    let [r, g, b] = destination.tagged_to_rgb(&p3, &numbers).unwrap();
    assert_ne!([r, g, b], numbers);
    assert_eq!(*clip.nodes[0].appearance.items[0].paint(), Paint::solid(Color::rgb(r, g, b)));

    // A document in that space takes the numbers as they are.
    let same = Cms::new(&cms::ColorSettings { rgb: cms::DISPLAY_P3.into(), ..cms::ColorSettings::default() }).unwrap();
    let (clip, _) = Clipboard::from_copy_in(super::super::OBJECTS, &bytes, &same).unwrap();
    let [r, g, b] = numbers;
    assert_eq!(*clip.nodes[0].appearance.items[0].paint(), Paint::solid(Color::rgb(r, g, b)));

    let n = path_in_p3();
    let clip = Clipboard { nodes: vec![n], source_profiles: Some([cms::DISPLAY_P3.into(), cms::working_settings().cmyk]), ..Clipboard::default() };
    let sent = to_objects(&clip);
    let profile = sent.profiles.iter().find(|p| p.name == cms::DISPLAY_P3).unwrap();
    assert_eq!(sent.assets.get(profile.bytes.unwrap()).unwrap().bytes, *cms::icc_bytes(cms::DISPLAY_P3).unwrap());
}

fn path_in_p3() -> Node {
    path(1, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), vec![fill(Paint::solid(Color::rgb(0.9, 0.2, 0.1)))])
}

/// A profile without an inverse transform can't be a working space, but colors read through it.
#[test]
fn a_forward_only_profile_converts_the_paints_that_carry_it() {
    use craft_objects::model::{Profile, ProfileId};
    use vectorcraft_color::cms::{self, Cms, IccProfile};

    let mut icc = cms::icc_bytes(cms::FOGRA51_CMYK).unwrap().to_vec();
    let tags = u32::from_be_bytes(icc[128..132].try_into().unwrap()) as usize;
    for tag in icc[132..132 + tags * 12].as_chunks_mut::<12>().0 {
        if tag.starts_with(b"B2A") {
            tag[..3].copy_from_slice(b"zzz");
        }
    }
    let profile = IccProfile::from_bytes(None, &icc).unwrap();
    assert!(!profile.usable(), "the fixture has no inverse");

    let mut payload = fixtures::minimal();
    let asset = payload.add_asset("application/vnd.iccprofile", icc.clone());
    payload.profiles.push(Profile { name: "Forward only".into(), icc_hash: super::write::icc_hash(&icc), bytes: Some(asset) });
    let CoKind::Path(path) = &mut payload.nodes[0].kind else { panic!("fixture must have a path") };
    let inks = [0.75, 0.25, 0.5, 0.125];
    let colour = Colour { space: ColourSpace::Cmyk, components: inks.map(f64::from).to_vec(), profile: Some(ProfileId(0)), spot: None };
    path.fills = vec![CoPaint::Solid(Solid { colour, opacity: 1.0, swatch: None, tint: None })];

    let destination = Cms::default();
    let bytes = bundle::encode(&payload, &Limits::DEFAULT).unwrap();
    let (clip, report) = Clipboard::from_copy_in(super::super::OBJECTS, &bytes, &destination).unwrap();
    assert!(!report.dropped().contains(&Feature::Profile));
    let converted = destination.tagged_cmyk(&Arc::new(profile), inks).unwrap();
    assert_ne!(converted, Color::cmyk(inks[0], inks[1], inks[2], inks[3]));
    assert_eq!(*clip.nodes[0].appearance.items[0].paint(), Paint::solid(converted));
}

/// A gray stop among RGB ones is written in the RGB space the objects were copied in, whatever
/// the active space is when the copy is written. Objects from outside a document are in sRGB.
#[test]
fn mixed_gradient_stops_are_in_the_space_the_objects_were_copied_in() {
    use vectorcraft_color::cms::{self, Cms, ColorSettings};
    let cmyk = cms::working_settings().cmyk;
    let wide = Arc::new(Cms::new(&ColorSettings { rgb: cms::PROPHOTO_RGB.into(), ..Default::default() }).unwrap());
    let gray = Color::gray(0.4);
    let geom = GradientGeom { start: Point::ZERO, end: Point::new(10.0, 0.0), aspect: 1.0, focal: None };
    let blend = gradient(GradientKind::Linear, geom, vec![GradientStop::new(0.0, Color::rgb(0.5, 0.3, 0.4)), GradientStop::new(1.0, gray)]);
    let n = path(1, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), vec![fill(blend)]);
    let in_srgb = gray.to_rgb();
    let in_p3 = cms::for_document(Some(cms::DISPLAY_P3), None).srgb_to_rgb(in_srgb);
    for (source, want) in [(None, in_srgb), (Some(cms::SRGB), in_srgb), (Some(cms::DISPLAY_P3), in_p3)] {
        let clip = Clipboard { nodes: vec![n.clone()], source_profiles: source.map(|rgb| [rgb.into(), cmyk.clone()]), ..Clipboard::default() };
        let out = cms::with_active(Arc::clone(&wide), || to_objects(&clip));
        let CoKind::Path(p) = &out.nodes[0].kind else { panic!("{:?}", out.nodes[0].kind) };
        let [CoPaint::Gradient(g)] = p.fills.as_slice() else { panic!("{:?}", p.fills) };
        let colour = &g.stops[1].colour;
        assert_eq!((colour.space, colour.components.len()), (ColourSpace::Rgb, 3), "from {source:?}");
        for (got, want) in colour.components.iter().zip(want) {
            assert!((got - f64::from(want)).abs() < 1e-3, "from {source:?}: {:?}, not {want}", colour.components);
        }
    }
}

/// An RGB stop after a CMYK one in a CMYK document is written in the inks of the CMYK profile the
/// objects were copied with, and a gray one as black ink alone.
#[test]
fn mixed_gradient_stops_take_the_inks_of_the_copied_profile() {
    use vectorcraft_color::cms::{self, Intent};
    let blue = Color::rgb8(51, 102, 153);
    let geom = GradientGeom { start: Point::ZERO, end: Point::new(10.0, 0.0), aspect: 1.0, focal: None };
    let stops = [Color::cmyk(1.0, 0.0, 0.0, 0.0), blue, Color::gray(0.4)];
    let stops = stops.iter().zip([0.0, 0.5, 1.0]).map(|(c, at)| GradientStop::new(at, *c)).collect();
    let n = path(1, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), vec![fill(gradient(GradientKind::Linear, geom, stops))]);
    let mut clip = Clipboard { nodes: vec![n], source_profiles: Some([cms::SRGB.into(), cms::FOGRA51_CMYK.into()]), ..Clipboard::default() };
    clip.source_settings.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let out = to_objects(&clip);
    let CoKind::Path(p) = &out.nodes[0].kind else { panic!("{:?}", out.nodes[0].kind) };
    let [CoPaint::Gradient(g)] = p.fills.as_slice() else { panic!("{:?}", p.fills) };
    let profiles = cms::for_document(Some(cms::SRGB), Some(cms::FOGRA51_CMYK));
    let inks = profiles.srgb_to_cmyk(blue.to_rgb_uncalibrated(), Intent::RelativeColorimetric);
    assert_eq!(g.stops.len(), 3);
    for (stop, want) in g.stops.iter().zip([[1.0, 0.0, 0.0, 0.0], inks, [0.0, 0.0, 0.0, 0.4]]) {
        assert_eq!((stop.colour.space, stop.colour.components.len()), (ColourSpace::Cmyk, 4));
        for (got, want) in stop.colour.components.iter().zip(want) {
            assert!((got - f64::from(want)).abs() < 1e-3, "{:?}, not {want}", stop.colour.components);
        }
    }
}

/// Stops of different models are written in the space the canvas mixes them in, whichever comes first:
/// a gray first stop takes no color from the others.
#[test]
fn stops_of_different_models_are_in_the_space_of_the_document() {
    use vectorcraft_doc::ColorMode;

    let red = Color::rgb(0.9, 0.2, 0.1);
    let geom = GradientGeom { start: Point::ZERO, end: Point::new(10.0, 0.0), aspect: 1.0, focal: None };
    for first in [Color::gray(0.0), Color::cmyk(0.0, 0.0, 0.0, 0.0)] {
        let blend = gradient(GradientKind::Linear, geom, vec![GradientStop::new(0.0, first), GradientStop::new(1.0, red)]);
        let n = path(1, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), vec![fill(blend)]);
        for (mode, space, want) in
            [(ColorMode::Rgb, ColourSpace::Rgb, vec![0.9, 0.2, 0.1]), (ColorMode::Cmyk, ColourSpace::Cmyk, red.inks().to_vec())]
        {
            let mut clip = Clipboard { nodes: vec![n.clone()], ..Clipboard::default() };
            clip.source_settings.color_mode = mode;
            let out = to_objects(&clip);
            let CoKind::Path(p) = &out.nodes[0].kind else { panic!("{:?}", out.nodes[0].kind) };
            let [CoPaint::Gradient(g)] = p.fills.as_slice() else { panic!("{:?}", p.fills) };
            let [start, end] = g.stops.as_slice() else { panic!("{:?}", g.stops) };
            assert_eq!((start.colour.space, end.colour.space), (space, space), "{first:?} in {mode:?}");
            assert_eq!(end.colour.components.len(), want.len());
            for (got, want) in end.colour.components.iter().zip(&want) {
                assert!((got - f64::from(*want)).abs() < 1e-3, "{first:?} in {mode:?}: {:?}, not {want}", end.colour.components);
            }
        }
    }
}

/// The moved midpoint between stops of different models is copied in a CMYK document with the inks of
/// the display color the canvas has there, not with half the inks of each stop.
#[test]
fn a_moved_midpoint_between_different_models_keeps_its_color_in_a_cmyk_document() {
    let (cyan, red) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::rgb(0.9, 0.2, 0.1));
    let geom = GradientGeom { start: Point::ZERO, end: Point::new(10.0, 0.0), aspect: 1.0, focal: None };
    let start = GradientStop { midpoint: 0.25, ..GradientStop::new(0.0, cyan) };
    let blend = gradient(GradientKind::Linear, geom, vec![start, GradientStop::new(1.0, red)]);
    let n = path(1, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), vec![fill(blend)]);
    let mut clip = Clipboard { nodes: vec![n], ..Clipboard::default() };
    clip.source_settings.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let out = to_objects(&clip);
    let CoKind::Path(p) = &out.nodes[0].kind else { panic!("{:?}", out.nodes[0].kind) };
    let [CoPaint::Gradient(g)] = p.fills.as_slice() else { panic!("{:?}", p.fills) };
    let middle = g.stops.iter().find(|s| (s.offset - 0.25).abs() < 1e-6).expect("a stop at the midpoint");
    let want = cyan.lerp(&red, 0.5).inks();
    assert_eq!(middle.colour.components.len(), want.len());
    for (got, want) in middle.colour.components.iter().zip(want) {
        assert!((got - f64::from(want)).abs() < 1e-3, "{:?}, not {want}", middle.colour.components);
    }
}

/// A group with a mixed-model gradient uses a picture when its vector fallback has no room for
/// the stop at the moved midpoint.
#[test]
fn a_mixed_model_gradient_without_room_in_a_vector_fallback_uses_a_picture() {
    use super::write::Writer;

    let geom = GradientGeom { start: Point::ZERO, end: Point::new(10.0, 0.0), aspect: 1.0, focal: None };
    let start = GradientStop { midpoint: 0.25, ..GradientStop::new(0.0, Color::cmyk(1.0, 0.0, 0.0, 0.0)) };
    let end = GradientStop::new(1.0, Color::rgb(0.9, 0.2, 0.1));
    let square = path(1, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), vec![fill(Paint::solid(Color::WHITE))]);
    let mut group = Node::group(NodeId(2), vec![Arc::new(square)]);
    group.appearance.items.push(fill(gradient(GradientKind::Linear, geom, vec![start, end])));
    let mut clip = Clipboard { nodes: vec![group], ..Clipboard::default() };
    clip.source_settings.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let payload = to_objects(&clip);
    assert_eq!(payload.nodes[0].requires, ["vectorcraft_container_paint"]);
    assert!(matches!(payload.nodes[0].fallback, Some(Fallback::Nodes(_))));

    let mut writer = Writer::new(&clip, usize::MAX);
    writer.stop_room = 0;
    let payload = writer.payload().expect("the group is copied");
    assert_eq!(payload.nodes[0].requires, ["vectorcraft_container_paint"]);
    assert!(matches!(payload.nodes[0].fallback, Some(Fallback::Image { .. })));
}

/// Copies preserve the document's Spot Colors setting and write the gradient stops it shows
/// between two partially tinted Lab spot inks.
#[test]
fn a_copy_keeps_how_its_document_shows_lab_spot_colors() {
    let inks = [("Warm Ink", Color::lab(70.0, 40.0, 70.0), 0.6), ("Cool Ink", Color::lab(55.0, -20.0, -45.0), 0.4)];
    for spot_use_lab in [true, false] {
        let mut d = vectorcraft_doc::Document::new(100.0, 100.0);
        d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        d.spot_use_lab = spot_use_lab;
        d.swatches.extend(inks.map(|(name, lab, _)| Swatch { name: name.into(), paint: Paint::solid(lab), global: true, spot: true }));
        let stops = inks
            .into_iter()
            .zip([0.0, 1.0])
            .map(|((name, lab, tint), at)| GradientStop {
                swatch: Some(name.into()),
                tint,
                ..GradientStop::new(at, d.linked_color(lab, true).tinted(tint))
            })
            .collect();
        let geom = GradientGeom { start: Point::ZERO, end: Point::new(10.0, 0.0), aspect: 1.0, focal: None };
        let blend = gradient(GradientKind::Linear, geom, stops);
        let Paint::Gradient(source) = &blend else { panic!("a gradient") };
        let shown = vectorcraft_doc::inks::shown_gradient(&d, &source.gradient).expect("the inks mix");
        let square = path(1, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), vec![fill(blend)]);
        let clip = Clipboard::gather(&d, vec![square]);
        assert_eq!(clip.shown_document().spot_use_lab, spot_use_lab);

        let payload = to_objects(&clip);
        let CoKind::Path(p) = &payload.nodes[0].kind else { panic!("{:?}", payload.nodes[0].kind) };
        let [CoPaint::Gradient(copied)] = p.fills.as_slice() else { panic!("{:?}", p.fills) };
        assert_eq!(copied.stops.len(), shown.stops.len(), "spot_use_lab={spot_use_lab}");
        for (got, want) in copied.stops.iter().zip(&shown.stops) {
            let inks = want.color.inks();
            assert_eq!((got.colour.space, got.colour.components.len()), (ColourSpace::Cmyk, inks.len()));
            for (got, want) in got.colour.components.iter().zip(inks) {
                assert!((got - f64::from(want)).abs() < 1e-3, "spot_use_lab={spot_use_lab}: {got} vs {want}");
            }
        }
    }
}

/// The colors of spot swatches "Gold" and "Sky", and a square with a gradient from one to the other.
fn gold_to_sky() -> (Vec<Swatch>, Node) {
    let inks = [("Gold", Color::rgb(1.0, 0.2, 0.0)), ("Sky", Color::rgb(0.2, 0.6, 1.0))];
    let stops = inks.iter().zip([0.0, 1.0]).map(|((name, c), at)| GradientStop { swatch: Some((*name).into()), ..GradientStop::new(at, *c) });
    let geom = GradientGeom { start: Point::new(20.0, 20.0), end: Point::new(60.0, 20.0), aspect: 1.0, focal: None };
    let blend = gradient(GradientKind::Linear, geom, stops.collect());
    let square = path(1, shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), vec![fill(blend)]);
    let swatches = inks.map(|(name, c)| Swatch { name: name.into(), paint: Paint::solid(c), global: true, spot: true });
    (swatches.into(), square)
}

/// Half of each ink of [`gold_to_sky`] printed over the other in display RGB: what half of one lets
/// through times what half of the other does.
const GOLD_OVER_SKY: [f32; 3] = [0.6, 0.6 * 0.8, 0.5];

/// A gradient between two spot inks is copied with the stops that show the inks printed over each
/// other, in the way the color mode of its document mixes them. It needs no fallback.
#[test]
fn a_gradient_between_two_spot_inks_is_copied_as_the_canvas_shows_it() {
    use vectorcraft_doc::ColorMode;

    let (swatches, square) = gold_to_sky();
    let Paint::Gradient(own) = square.appearance.items[0].paint().clone() else { panic!("a gradient") };
    for mode in [ColorMode::Rgb, ColorMode::Cmyk] {
        let mut clip = Clipboard { nodes: vec![square.clone()], swatches: swatches.clone(), ..Clipboard::default() };
        clip.source_settings.color_mode = mode;
        let payload = to_objects(&clip);
        assert!(payload.nodes[0].requires.is_empty() && payload.nodes[0].fallback.is_none(), "{mode:?}: {:?}", payload.nodes[0].requires);

        let back = round_trip(&clip).0;
        let Paint::Gradient(g) = back.nodes[0].appearance.items[0].paint() else { panic!("a gradient") };
        let shown = vectorcraft_doc::inks::shown_gradient(&clip.shown_document(), &own.gradient).expect("the inks mix");
        assert_eq!(g.gradient.stops.len(), shown.stops.len(), "{mode:?}");
        let middle = g.gradient.sample_keep_model(0.5).0;
        let want = shown.sample_keep_model(0.5).0;
        assert_eq!(middle.model(), want.model(), "{mode:?}");
        let apart = |a: [f32; 3], b: [f32; 3]| a.into_iter().zip(b).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(apart(middle.to_rgb(), want.to_rgb()) < 0.005, "{mode:?}: {middle:?}, not {want:?}");
        if mode == ColorMode::Rgb {
            assert!(apart(middle.to_rgb(), GOLD_OVER_SKY) < 0.005, "{middle:?}");
        }
    }
}

/// Gradients share the stop budget. A square whose gradient exceeds it and a placed document whose
/// expanded art exceeds it each get a picture fallback.
#[test]
fn a_copy_without_room_for_all_gradient_stops_gives_the_second_square_a_picture() {
    use super::write::Writer;

    let (swatches, square) = gold_to_sky();
    let mut second = square.clone();
    second.id = NodeId(2);
    let clip = Clipboard { nodes: vec![square, second], swatches, ..Clipboard::default() };
    let payload = to_objects(&clip);
    let CoKind::Path(p) = &payload.nodes[0].kind else { panic!("{:?}", payload.nodes[0].kind) };
    let [CoPaint::Gradient(g)] = p.fills.as_slice() else { panic!("{:?}", p.fills) };
    let added = g.stops.len() - 2;
    assert!(added > 0, "{:?}", g.stops);
    for room in [2 * added, 2 * added - 1] {
        let mut writer = Writer::new(&clip, usize::MAX);
        writer.stop_room = room;
        let payload = writer.payload().expect("both squares are copied");
        let [first, second] = payload.nodes.as_slice() else { panic!("{:?}", payload.nodes) };
        let has_gradient = |node: &CoNode| matches!(&node.kind, CoKind::Path(p) if matches!(p.fills.as_slice(), [CoPaint::Gradient(_)]));
        assert!(has_gradient(first));
        assert!(first.requires.is_empty() && first.fallback.is_none());
        if room == 2 * added {
            assert!(has_gradient(second));
            assert!(second.requires.is_empty() && second.fallback.is_none());
        } else {
            assert_eq!(second.requires, ["vectorcraft_gradient_method"]);
            assert!(matches!(second.fallback, Some(Fallback::Image { .. })));
        }
    }

    let (_dir, placed) = copy_placed_document("clipboard-placed-spot-gradient-room", &clip.to_document());
    let mut writer = Writer::new(&placed, usize::MAX);
    writer.stop_room = 2 * added - 1;
    assert!(matches!(writer.fallback(&placed.nodes[0], 1.0), Some(Fallback::Image { .. })));
    assert_eq!(writer.stop_room, 2 * added - 1, "the dropped objects give their room back");
}

/// Text frames keep their separate editable stories and vector fallbacks when the joined story
/// would exceed the gradient stop budget.
#[test]
fn a_joined_story_without_room_for_its_gradient_stops_keeps_separate_stories() {
    let (swatches, square) = gold_to_sky();
    let mut style = styled(12.0, Color::BLACK);
    style.fill = square.appearance.items[0].paint().clone();
    let frame = |id: u64, y: f64, text: &str| {
        let mut t = TextObject::point(Point::ZERO, text, style.clone());
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, y, 90.0, y + 20.0)) };
        text_node(id, t)
    };
    let apart = Clipboard { nodes: vec![frame(1, 0.0, "one two "), frame(2, 40.0, "three")], swatches, ..Clipboard::default() };
    let threaded = Clipboard { text_threads: vec![vec![NodeId(1), NodeId(2)]], ..apart.clone() };
    assert_eq!(to_objects(&threaded).stories.len(), 1, "the frames share a story");

    let copy = |clip: &Clipboard, room: usize| {
        let mut writer = super::write::Writer::new(clip, usize::MAX);
        writer.stop_room = room;
        writer.payload().expect("both frames are copied")
    };
    let editable_with_outlines = |payload: &Payload| {
        payload.nodes.len() == 2 && payload.nodes.iter().all(|n| n.requires.is_empty() && matches!(n.fallback, Some(Fallback::Nodes(_))))
    };
    // The least room for the separate frames and their vector fallbacks.
    let (mut short, mut room) = (0, 1 << 14);
    assert!(!editable_with_outlines(&copy(&apart, short)) && editable_with_outlines(&copy(&apart, room)));
    while room - short > 1 {
        let middle = usize::midpoint(short, room);
        *(if editable_with_outlines(&copy(&apart, middle)) { &mut room } else { &mut short }) = middle;
    }
    let payload = copy(&threaded, room);
    assert_eq!(payload.stories.len(), 2, "room for {room} stops");
    assert!(editable_with_outlines(&payload), "room for {room} stops");
}

/// A joined story that turns out too large gives back the room that its first gradient took, so the next
/// thread still gets its shared story.
#[test]
fn a_thread_that_cannot_be_joined_leaves_its_room_to_the_next() {
    let (swatches, square) = gold_to_sky();
    let frame = |id: u64, text: &str, size: f64, ramp: bool| {
        let mut style = styled(size, Color::BLACK);
        if ramp {
            style.fill = square.appearance.items[0].paint().clone();
        }
        let mut t = TextObject::point(Point::ZERO, text, style);
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 20.0)) };
        text_node(id, t)
    };
    // The first thread has two gradients to convert, and the second has one.
    let nodes = vec![frame(1, "one ", 12.0, true), frame(2, "two", 14.0, true), frame(3, "three ", 12.0, true), frame(4, "four", 14.0, false)];
    let apart = Clipboard { nodes, swatches, ..Clipboard::default() };
    let threaded = Clipboard { text_threads: vec![vec![NodeId(1), NodeId(2)], vec![NodeId(3), NodeId(4)]], ..apart.clone() };
    let CoPaint::Gradient(ramp) = &to_objects(&apart).stories[0].runs[0].attrs.fill else { panic!("a gradient") };
    let added = ramp.stops.len() - 2;
    assert!(added > 0, "{:?}", ramp.stops);

    let copy = |clip: &Clipboard, room: usize| {
        let mut writer = super::write::Writer::new(clip, usize::MAX);
        writer.stop_room = room;
        writer.payload().expect("the frames are copied")
    };
    let complete = |payload: &Payload| payload.nodes.iter().all(|n| n.requires.is_empty() && !matches!(n.fallback, Some(Fallback::Image { .. })));
    // The least room for the separate frames.
    let (mut short, mut room) = (0, 1 << 14);
    assert!(!complete(&copy(&apart, short)) && complete(&copy(&apart, room)));
    while room - short > 1 {
        let middle = usize::midpoint(short, room);
        *(if complete(&copy(&apart, middle)) { &mut room } else { &mut short }) = middle;
    }
    let frames = |room: usize| copy(&threaded, room).stories.iter().map(|story| story.frames.len()).collect::<Vec<_>>();
    assert_eq!(frames(room), [1, 1, 1, 1], "room for no story more");
    assert_eq!(frames(room + added), [1, 1, 2], "room for one gradient more");
    assert_eq!(frames(room + 3 * added), [2, 2], "room for all");
}

/// A gradient swatch without room for its stops is left out with the link to it. The object that uses it
/// keeps its gradient.
#[test]
fn a_gradient_swatch_without_room_for_its_stops_is_left_out() {
    let (mut swatches, mut square) = gold_to_sky();
    let blend = square.appearance.items[0].paint().clone();
    swatches.push(Swatch { name: "Blend".into(), paint: blend, global: false, spot: false });
    let Paint::Gradient(g) = square.appearance.items[0].paint_mut() else { panic!("a gradient") };
    g.swatch = Some("Blend".into());
    let clip = Clipboard { nodes: vec![square], swatches, ..Clipboard::default() };
    let gradient_of = |payload: &Payload| {
        assert!(payload.nodes[0].requires.is_empty() && payload.nodes[0].fallback.is_none(), "{:?}", payload.nodes[0].requires);
        let CoKind::Path(p) = &payload.nodes[0].kind else { panic!("{:?}", payload.nodes[0].kind) };
        let [CoPaint::Gradient(g)] = p.fills.as_slice() else { panic!("{:?}", p.fills) };
        g.clone()
    };
    let added = gradient_of(&to_objects(&clip)).stops.len() - 2;
    for (room, linked) in [(2 * added, true), (2 * added - 1, false), (added, false)] {
        let mut writer = super::write::Writer::new(&clip, usize::MAX);
        writer.stop_room = room;
        let payload = writer.payload().expect("the square is copied");
        let shown = gradient_of(&payload);
        assert_eq!(shown.stops.len(), added + 2, "room {room}");
        let entry = payload.swatches.iter().position(|s| s.name == "Blend");
        assert_eq!((shown.swatch.map(|id| id.0 as usize), entry.is_some()), (entry, linked), "room {room}");
        let empty = payload.swatches.iter().filter(|s| matches!(s.paint, CoPaint::None)).count();
        assert_eq!(empty, 0, "room {room}: no swatch is without a paint");
    }
}

/// The objects that a placed document is copied as show its own spot inks printed over each other,
/// though the clipboard has no swatches of theirs.
#[test]
fn a_placed_documents_spot_ink_gradient_is_copied_as_the_canvas_shows_it() {
    fn gradients(nodes: &[CoNode], found: &mut Vec<craft_objects::model::Gradient>) {
        for n in nodes {
            match &n.kind {
                CoKind::Path(p) => found.extend(p.fills.iter().filter_map(|f| if let CoPaint::Gradient(g) = f { Some(g.clone()) } else { None })),
                CoKind::Group(g) => gradients(&g.children, found),
                _ => {}
            }
        }
    }

    let (swatches, square) = gold_to_sky();
    let source = Clipboard { nodes: vec![square], swatches, ..Clipboard::default() }.to_document();
    let (_dir, clip) = copy_placed_document("clipboard-placed-spot-gradient", &source);
    assert!(clip.swatches.iter().all(|s| !["Gold", "Sky"].contains(&s.name.as_str())), "the swatches are in the placed file");

    let payload = to_objects(&clip);
    let Some(Fallback::Nodes(nodes)) = &payload.nodes[0].fallback else { panic!("{:?}", payload.nodes[0].fallback) };
    let mut found = vec![];
    gradients(nodes, &mut found);
    let [g] = found.as_slice() else { panic!("one gradient: {found:?}") };
    let middle = g.stops.iter().find(|s| (s.offset - 0.5).abs() < 1e-6).expect("a stop in the middle");
    assert_eq!(middle.colour.components.len(), GOLD_OVER_SKY.len());
    for (got, want) in middle.colour.components.iter().zip(GOLD_OVER_SKY) {
        assert!((got - f64::from(want)).abs() < 0.005, "{:?}, not {GOLD_OVER_SKY:?}", middle.colour);
    }
}

/// A session with a symbol instance and point type on the right plane of a two-point grid: the
/// session, the instance's id and the type's id.
fn in_perspective() -> (crate::Session, NodeId, NodeId) {
    let (mut s, rect) = crate::tests_persp_select::persp_session();
    s.execute("perspective.release", &json!({"ids": [rect.0]})).unwrap();
    s.execute("select.set", &json!({"ids": [rect.0]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Box"})).unwrap();
    // The selection is the instance that replaced the square.
    s.execute("edit.clear", &json!({})).unwrap();
    let mut ids = vec![];
    for (cmd, p) in
        [("symbol.place", json!({"name": "Box", "x": 470, "y": 380})), ("text.create", json!({"x": 430, "y": 400, "text": "HELLO", "size": 48}))]
    {
        let id = s.execute(cmd, &p).unwrap()["id"].as_u64().unwrap();
        s.execute("perspective.attach", &json!({"ids": [id], "plane": "right"})).unwrap();
        ids.push(NodeId(id));
    }
    (s, ids[0], ids[1])
}

/// The bounds of the art the exporters draw for `id` of `s`'s document, on its perspective plane.
fn drawn_on_plane(s: &crate::Session, id: NodeId) -> Rect {
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(id).unwrap().projection().is_some());
    vectorcraft_render::effects::bake_document(doc).unwrap().node(id).unwrap().geometric_bounds().unwrap()
}

fn assert_bounds_near(got: Rect, want: Rect, tol: f64) {
    let near = (got.x0 - want.x0).abs() < tol && (got.y0 - want.y0).abs() < tol && (got.x1 - want.x1).abs() < tol && (got.y1 - want.y1).abs() < tol;
    assert!(near, "{got:?} drawn {want:?}");
}

/// A symbol instance on a perspective plane, which other apps have no symbols for, copies as its
/// art drawn on the plane.
#[test]
fn a_symbol_instance_in_perspective_copies_as_drawn_on_its_plane() {
    let (s, instance, _) = in_perspective();
    let want = drawn_on_plane(&s, instance);
    let (back, _) = round_trip(&Clipboard::copy(s.doc().unwrap(), &[instance], false));
    assert_eq!(back.nodes.len(), 1);
    let mut symbols = 0;
    back.nodes[0].walk(&mut |c| symbols += usize::from(matches!(c.kind, NodeKind::SymbolInstance { .. })));
    assert_eq!(symbols, 0);
    assert_bounds_near(back.nodes[0].geometric_bounds().unwrap(), want, 1e-6);
}

/// Type on a perspective plane pastes as the outlines drawn on the plane, which its fallback holds
/// as paths.
#[test]
fn type_in_perspective_copies_as_drawn_on_its_plane() {
    let (s, _, text) = in_perspective();
    let want = drawn_on_plane(&s, text);
    let (back, report) = round_trip(&Clipboard::copy(s.doc().unwrap(), &[text], false));
    assert!(report.dropped().contains(&Feature::Other("vectorcraft_perspective".into())), "{:?}", report.dropped());
    assert_eq!(back.nodes.len(), 1);
    let (mut paths, mut others) = (0, 0);
    back.nodes[0].walk(&mut |c| match c.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => paths += 1,
        NodeKind::Group { .. } => {}
        _ => others += 1,
    });
    assert!(paths > 0 && others == 0, "{paths} paths, {others} other objects");
    assert_bounds_near(back.nodes[0].geometric_bounds().unwrap(), want, 1e-6);
}

/// Type on a perspective plane that holds an inline graphic pastes with the graphic's art among its
/// outlines, on the plane.
#[test]
fn type_in_perspective_copies_with_its_inline_graphics_on_the_plane() {
    let (mut s, _, text) = in_perspective();
    let count = |n: &Node| {
        let mut paths = 0;
        n.walk(&mut |c| {
            assert!(!matches!(c.kind, NodeKind::Text(_) | NodeKind::SymbolInstance { .. } | NodeKind::Image(_)), "{:?}", c.kind);
            paths += usize::from(matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }));
        });
        paths
    };
    let copied = |s: &crate::Session| round_trip(&Clipboard::copy(s.doc().unwrap(), &[text], false)).0.nodes.remove(0);
    let letters = count(&copied(&s));
    // Raised above the letters, so the graphic is part of the outlines' bounds.
    s.execute("text.insertInline", &json!({"id": text.0, "at": 5, "symbol": "Box", "shift": 80})).unwrap();
    let want = drawn_on_plane(&s, text);
    let clip = Clipboard::copy(s.doc().unwrap(), &[text], false);
    assert!(clip.symbols.iter().any(|sym| sym.name == "Box"), "the symbol the graphic shows goes with the type");
    let back = copied(&s);
    assert_eq!(count(&back), letters + 1);
    assert_bounds_near(back.geometric_bounds().unwrap(), want, 1e-6);
}

/// Check that each image in the objects of `clip` has pixels that show.
fn assert_images_show(clip: &Clipboard, what: &str) {
    for n in &clip.nodes {
        n.walk(&mut |c| {
            if let NodeKind::Image(im) = &c.kind {
                let (w, h, rgba) = clip.images[&im.key].rgba().unwrap();
                let shown = rgba.as_chunks::<4>().0.iter().filter(|p| p[3] > 0).count();
                assert!(shown > 0, "{what}: none of the {w} by {h} pixels show");
            }
        });
    }
}

/// Give the art of symbol "Box" a member with Extrude, in Rendered mode with `rendered`, and in a
/// group with Offset Path with `offset`.
fn box_with_solid(s: &mut crate::Session, rendered: bool, offset: bool) {
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let solid = crate::tests_persp_select::group_with_solid(d, rendered);
    let art = if offset { crate::tests_persp_select::offset_group(d, solid) } else { solid };
    d.symbols.iter_mut().find(|sym| sym.name == "Box").unwrap().art = Arc::new(art);
    d.resolve_inline_art();
}

/// Type on a perspective plane pastes with one image of an inline graphic's member in Rendered
/// mode, where the canvas draws it, and its letters as paths. Without Rendered mode, and in a group
/// with Offset Path, the member pastes as its shaded faces.
#[test]
fn type_in_perspective_copies_a_rendered_member_of_its_inline_graphic_as_an_image() {
    use crate::tests_persp_select::images_and_paths;

    for (what, rendered, offset, image) in
        [("rendered", true, false, true), ("shaded", false, false, false), ("rendered in an offset group", true, true, false)]
    {
        let (mut s, _, text) = in_perspective();
        let copied = |s: &crate::Session| {
            let mut clip = round_trip(&Clipboard::copy(s.doc().unwrap(), &[text], false)).0;
            assert_images_show(&clip, what);
            clip.nodes.remove(0)
        };
        let (_, letters) = images_and_paths(&copied(&s));
        s.execute("text.insertInline", &json!({"id": text.0, "at": 5, "symbol": "Box", "shift": 80})).unwrap();
        box_with_solid(&mut s, rendered, offset);

        let back = copied(&s);

        let (images, paths) = images_and_paths(&back);
        assert_eq!(images, usize::from(image), "{what}");
        assert_eq!(paths > letters, !image, "{what}: {paths} paths, {letters} of letters");
        assert!(paths >= letters, "{what}: the letters stay paths");
        if image {
            assert_bounds_near(back.geometric_bounds().unwrap(), drawn_on_plane(&s, text), 0.5);
        }
    }
}

/// A symbol instance on a perspective plane pastes with the image of a member in Rendered mode, in
/// its symbol's art or in an inline graphic of type in that art, and without Rendered mode with
/// the shaded faces.
#[test]
fn an_instance_in_perspective_copies_a_rendered_member_as_an_image() {
    use crate::tests_persp_select::images_and_paths;

    for (what, in_type) in [("in the symbol", false), ("in an inline graphic of its type", true)] {
        for rendered in [true, false] {
            let (mut s, mut instance, _) = in_perspective();
            if in_type {
                let id = s.execute("text.create", &json!({"x": 300, "y": 400, "text": "HI", "size": 48})).unwrap()["id"].as_u64().unwrap();
                s.execute("text.insertInline", &json!({"id": id, "at": 2, "symbol": "Box"})).unwrap();
                s.execute("select.set", &json!({"ids": [id]})).unwrap();
                s.execute("symbol.new", &json!({"name": "Label"})).unwrap();
                let id = s.execute("symbol.place", &json!({"name": "Label", "x": 470, "y": 380})).unwrap()["id"].as_u64().unwrap();
                s.execute("perspective.attach", &json!({"ids": [id], "plane": "right"})).unwrap();
                instance = NodeId(id);
            }
            box_with_solid(&mut s, rendered, false);

            let (back, _) = round_trip(&Clipboard::copy(s.doc().unwrap(), &[instance], false));

            let (images, paths) = images_and_paths(&back.nodes[0]);
            assert_eq!(images, usize::from(rendered), "{what}, rendered {rendered}");
            assert_eq!(paths > 0, in_type || !rendered, "{what}, rendered {rendered}: {paths} paths");
        }
    }
}

/// Type on a perspective plane pastes with an image for each image in its inline graphic, up to 16
/// of them, and with more as one image of the whole. An instance, whose images have a fallback each,
/// pastes with all of them.
#[test]
fn type_in_perspective_copies_with_up_to_sixteen_images_of_its_own() {
    use crate::tests_persp_select::images_and_paths;

    for count in [16_u32, 17] {
        let (mut s, instance, text) = in_perspective();
        s.execute("text.insertInline", &json!({"id": text.0, "at": 5, "symbol": "Box", "shift": 80})).unwrap();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.images.insert("small-png".into(), ImageBlob::png(fixtures::PNG_2X2.to_vec()));
        let mut images = vec![];
        for i in 0..count {
            let xf = Affine::translate((f64::from(i % 4) * 15.0, f64::from(i / 4) * 15.0)) * Affine::scale(6.0);
            let image = ImageObject { key: "small-png".into(), width: 2, height: 2, xf, link: None, placement: Default::default(), pixels: None };
            images.push(Arc::new(Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)))));
        }
        let art = Node::group(d.alloc_id(), images);
        d.symbols.iter_mut().find(|sym| sym.name == "Box").unwrap().art = Arc::new(art);
        d.resolve_inline_art();
        for (what, id, want, letters) in
            [("type", text, if count == 16 { 16 } else { 1 }, count == 16), ("instance", instance, count as usize, false)]
        {
            let (back, _) = round_trip(&Clipboard::copy(s.doc().unwrap(), &[id], false));
            let (images, paths) = images_and_paths(&back.nodes[0]);
            assert_eq!((images, paths > 0), (want, letters), "{what}, {count} images: {paths} paths");
        }
    }
}

/// The pieces that a Warp effect cuts the image of a rendered member into paste as one image: in
/// an inline graphic of type in perspective, in an instance there, and when the type's own Warp cuts
/// them and a group with a Transform holds the type, whose letters stay paths. The outlines that
/// Create Outlines makes of the warped type paste the same way.
#[test]
fn a_warped_rendered_member_in_perspective_copies_as_one_image() {
    use crate::tests_persp_select::images_and_paths;

    let warp = |n: &mut Node| n.appearance.effects.push(Effect { id: "warp.arc".into(), params: json!({"bend": 40}), visible: true });
    let (mut s, instance, text) = in_perspective();
    s.execute("text.insertInline", &json!({"id": text.0, "at": 5, "symbol": "Box", "shift": 80})).unwrap();
    box_with_solid(&mut s, true, false);
    let mut plain = s.doc().unwrap().doc.node(text).unwrap().clone();
    warp(&mut plain);
    let mut group = Node::group(NodeId(9000), vec![Arc::new(plain)]);
    group.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true });
    let grouped = Clipboard::gather(&s.doc().unwrap().doc, vec![group]);
    s.execute("effect.apply", &json!({"ids": [text.0], "effect": "warp.arc", "params": {"bend": 40}})).unwrap();
    s.execute("select.set", &json!({"ids": [text.0]})).unwrap();
    s.execute("type.createOutlines", &json!({})).unwrap();
    let outlined = Clipboard::copy(s.doc().unwrap(), &[s.doc().unwrap().selection.objects[0]], false);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let sym = d.symbols.iter_mut().find(|sym| sym.name == "Box").unwrap();
    let mut holder = Node::group(NodeId(9001), vec![sym.art.clone()]);
    warp(&mut holder);
    sym.art = Arc::new(holder);
    d.resolve_inline_art();
    for (what, clip, letters) in [
        ("type", Clipboard::copy(s.doc().unwrap(), &[text], false), true),
        ("instance", Clipboard::copy(s.doc().unwrap(), &[instance], false), false),
        ("warped type in a group", grouped, true),
        ("the outlines of warped type", outlined, true),
    ] {
        let (back, _) = round_trip(&clip);
        assert_eq!(back.nodes.len(), 1, "{what}");
        let (images, paths) = images_and_paths(&back.nodes[0]);
        assert_eq!((images, paths > 0), (1, letters), "{what}: {paths} paths");
        assert_images_show(&back, what);
    }
}

/// A group with a fill of its own that holds type on a perspective plane pastes with the image of a
/// rendered member of the type's inline graphic, and its letters as paths. Object › Expand leaves
/// that graphic a symbol instance on the plane, also when its symbol holds an instance of the symbol
/// with the member. Without Rendered mode the member pastes as its shaded faces.
#[test]
fn a_group_with_a_fill_copies_the_rendered_member_in_its_type_as_an_image() {
    use crate::tests_persp_select::images_and_paths;

    for (symbol, rendered) in [("Box", true), ("Box", false), ("Outer", true), ("Outer", false)] {
        let (mut s, _, text) = in_perspective();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let nested = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Box".into(), xf: Affine::IDENTITY });
        let art = Arc::new(Node::group(d.alloc_id(), vec![Arc::new(nested)]));
        d.symbols.push(vectorcraft_doc::Symbol { name: "Outer".into(), art, dynamic: false });
        s.execute("text.insertInline", &json!({"id": text.0, "at": 5, "symbol": symbol, "shift": 80})).unwrap();
        box_with_solid(&mut s, rendered, false);
        let doc = &s.doc().unwrap().doc;
        let mut group = Node::group(NodeId(9000), vec![Arc::new(doc.node(text).unwrap().clone())]);
        group.appearance.items.push(fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6))));

        let (back, report) = round_trip(&Clipboard::gather(doc, vec![group]));

        assert!(report.dropped().contains(&Feature::Other("vectorcraft_container_paint".into())), "{:?}", report.dropped());
        assert_eq!(back.nodes.len(), 1);
        let (images, paths) = images_and_paths(&back.nodes[0]);
        assert_eq!(images, usize::from(rendered), "{symbol}, rendered {rendered}");
        assert!(paths > 1, "{symbol}, rendered {rendered}: {paths} paths");
        assert_images_show(&back, "in a group with a fill");
    }
}

/// A 10 pt square at `x`, filled with black.
fn small_square(id: u64, x: f64) -> Node {
    path(id, shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), vec![fill(Paint::solid(Color::BLACK))])
}

/// A group of `members` with the fill or stroke `item` of its own.
fn painted_group(id: u64, item: AppearanceItem, members: Vec<Node>) -> Node {
    let mut group = Node::group(NodeId(id), members.into_iter().map(Arc::new).collect());
    group.appearance.items.push(item);
    group
}

/// Groups with fills or strokes of their own paste as paths: those that they paint, and those of
/// their members with the letters of type. A group in another does too, and so does one in the art of a
/// copied symbol instance, also when a painted group holds that instance.
#[test]
fn groups_with_paint_of_their_own_copy_as_paths() {
    use crate::tests_persp_select::images_and_paths;

    let blue = || Paint::solid(Color::rgb(0.2, 0.4, 0.6));
    let stroke = || AppearanceItem::Stroke(StrokeLayer::new(blue(), 2.0));
    let text = || text_node(1, TextObject::point(Point::new(0.0, 60.0), "HELLO", styled(48.0, Color::BLACK)));
    let mut outlined = small_square(11, 0.0);
    outlined.appearance.items = vec![stroke()];
    let badge = vectorcraft_doc::Symbol { name: "Badge".into(), art: Arc::new(painted_group(10, fill(blue()), vec![outlined])), dynamic: false };
    let instance = || Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::IDENTITY });
    // The fewest paths each pastes as: one or more for the type, and one for each square and for
    // each of the shapes that a group paints.
    for (what, node, fewest) in [
        ("fill", painted_group(9, fill(blue()), vec![text(), small_square(2, 0.0)]), 4),
        ("stroke", painted_group(9, stroke(), vec![text(), small_square(2, 0.0)]), 4),
        ("nested", painted_group(9, fill(blue()), vec![small_square(2, 0.0), painted_group(8, stroke(), vec![small_square(4, 20.0)])]), 5),
        ("in a symbol", instance(), 2),
        ("in a symbol in a painted group", painted_group(9, fill(blue()), vec![instance(), small_square(2, 20.0)]), 4),
    ] {
        let clip = Clipboard { nodes: vec![node], symbols: vec![badge.clone()], ..Clipboard::default() };
        let (back, report) = round_trip(&clip);
        assert!(report.dropped().contains(&Feature::Other("vectorcraft_container_paint".into())), "{what}: {:?}", report.dropped());
        assert_eq!(back.nodes.len(), 1, "{what}");
        let (images, paths) = images_and_paths(&back.nodes[0]);
        assert!(images == 0 && paths >= fewest, "{what}: {images} images, {paths} paths");
    }
}

/// A group with a fill of its own that a symbol, blend, Repeat or placed document holds pastes as
/// paths with what holds it. The fill paints the square in the group at its own size, and not the
/// outline of the square's stroke, which is 2 points wider.
#[test]
fn painted_groups_in_containers_copy_as_paths() {
    use craft_geom::kurbo::Shape as _;

    use crate::tests_persp_select::images_and_paths;
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};
    use vectorcraft_doc::{RepeatSpec, Symbol};

    let blue = || fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6)));
    let outlined = |id: u64, x: f64| {
        let mut square = small_square(id, x);
        square.appearance.items = vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 2.0))];
        square
    };
    let badge = |id: u64, x: f64| painted_group(id, blue(), vec![outlined(id + 1, x)]);
    let symbol = Symbol { name: "Badge".into(), art: Arc::new(badge(10, 0.0)), dynamic: false };
    let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::IDENTITY });
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..BlendSpec::default() });
    let blend = Node::new(NodeId(4), NodeKind::Blend { children: vec![Arc::new(badge(20, 0.0)), Arc::new(badge(30, 60.0))], spec });
    let repeat = Node::new(NodeId(5), NodeKind::Repeat(RepeatSpec::radial(vec![Arc::new(badge(40, 0.0))], 3, Some(40.0))));
    let mut doc = Clipboard::default().to_document();
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, badge(9010, 0.0)).unwrap();
    let (_dir, placed) = copy_placed_document("clipboard-placed-painted-group", &doc);

    let holding = |n: Node| Clipboard { nodes: vec![Node::group(NodeId(9), vec![Arc::new(n)])], symbols: vec![symbol.clone()], ..Default::default() };
    // The fewest paths: the outline of the stroke and the fill of each copy.
    let clips = [("symbol", holding(instance), 2), ("blend", holding(blend), 6), ("Repeat", holding(repeat), 6), ("placed document", placed, 2)];
    for (what, clip, fewest) in clips {
        let (back, _) = round_trip(&clip);
        assert_eq!(back.nodes.len(), 1, "{what}");
        let (images, paths) = images_and_paths(&back.nodes[0]);
        assert!(images == 0 && paths >= fewest, "{what}: {images} images, {paths} paths");
        let mut areas = vec![];
        back.nodes[0].walk(&mut |c| {
            if let (Some(path), Some(FillLayer { paint: Paint::Solid { color, .. }, .. })) = (c.path_data(), c.appearance.fill())
                && color.to_rgb()[2] > 0.3
            {
                areas.push(path.to_bezpath().area().abs());
            }
        });
        // Each copy has a square and its fill.
        assert_eq!(areas.len(), fewest / 2, "{what}: {areas:?}");
        assert!(areas.iter().all(|a| (a - 100.0).abs() < 1e-3), "{what}: {areas:?}");
    }
}

/// The group in a symbol pastes as paths with the paints of a dynamic instance's overrides, and with
/// its fill on each square where the symbol's 9-slice guides place that square. A group around the
/// instance with a fill of its own makes Expand take the art out of the symbol.
#[test]
fn painted_groups_in_dynamic_and_9_slice_symbols_copy_as_paths() {
    use craft_geom::kurbo::Shape as _;

    use crate::cmd::clipboard::SymbolOptions;
    use crate::tests_persp_select::images_and_paths;
    use vectorcraft_doc::symbol_overrides::SymbolOverride;
    use vectorcraft_doc::{Document, Symbol, SymbolNineSlice};

    let (blue, violet) = (Color::rgb(0.2, 0.4, 0.6), Color::rgb(0.5, 0.1, 0.8));
    let (red, orange) = (Color::rgb(0.8, 0.1, 0.3), Color::rgb(0.9, 0.5, 0.1));
    let same = |a: Color, b: Color| a.to_rgb().iter().zip(b.to_rgb()).all(|(a, b)| (a - b).abs() < 1e-3);
    let outlined = |id: u64, at: f64| {
        let square = shapes::rectangle(Rect::new(at, at, at + 10.0, at + 10.0));
        path(id, square, vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(violet), 2.0))])
    };
    let symbol = |dynamic: bool, members: Vec<Node>| Symbol {
        name: "Badge".into(),
        art: Arc::new(painted_group(10, fill(Paint::solid(blue)), members)),
        dynamic,
    };
    let instance = |xf: Affine| Node::new(NodeId(30), NodeKind::SymbolInstance { symbol: "Badge".into(), xf });

    let mut overridden = instance(Affine::IDENTITY);
    overridden.extras_mut().symbol_overrides = vec![
        SymbolOverride { fill: Some(Paint::solid(red)), ..Default::default() },
        SymbolOverride { path: vec![0], stroke: Some(Paint::solid(orange)), ..Default::default() },
    ];
    // At twice the size the squares in the corners keep theirs. The middle section grows from 0.4 to
    // 1.4 times the width of the art, so the square in it is 3.5 times as wide and high.
    let corners_and_middle = vec![outlined(11, 0.0), outlined(12, 15.0), outlined(13, 30.0)];
    let guides = SymbolNineSlice::new(0.3, 0.3, 0.3, 0.3);
    assert!(guides.is_some());
    let cases = [
        ("overrides", symbol(true, vec![outlined(11, 0.0)]), None, overridden, red, orange, vec![100.0]),
        ("9-slice", symbol(false, corners_and_middle), guides, instance(Affine::scale(2.0)), blue, violet, vec![100.0, 100.0, 1225.0]),
    ];
    for (what, symbol, nine_slice, instance, fill_color, stroke_color, want) in cases {
        let options = SymbolOptions { nine_slice, ..SymbolOptions::of(&Document::new(100.0, 100.0), "Badge") };
        let green = fill(Paint::solid(Color::rgb(0.2, 0.6, 0.2)));
        let holders = [
            ("group", Node::group(NodeId(40), vec![Arc::new(instance.clone())])),
            ("painted group", painted_group(40, green, vec![instance, small_square(41, 200.0)])),
        ];
        for (holder, node) in holders {
            let clip = Clipboard {
                nodes: vec![node],
                symbols: vec![symbol.clone()],
                symbol_options: [("Badge".to_string(), options.clone())].into(),
                ..Default::default()
            };
            let (back, _) = round_trip(&clip);
            assert_eq!(back.nodes.len(), 1, "{what} in a {holder}");
            assert_eq!(images_and_paths(&back.nodes[0]).0, 0, "{what} in a {holder}: images");
            let (mut areas, mut stroked) = (vec![], false);
            back.nodes[0].walk(&mut |c| {
                stroked |= c.appearance.items.iter().any(|i| i.paint().color().is_some_and(|color| same(color, stroke_color)));
                if let (Some(path), Some(color)) = (c.path_data(), c.appearance.fill().and_then(|f| f.paint.color()))
                    && same(color, fill_color)
                {
                    areas.push(path.to_bezpath().area().abs());
                }
            });
            assert!(stroked, "{what} in a {holder}: no path has the color of the stroke");
            areas.sort_by(f64::total_cmp);
            assert_eq!(areas.len(), want.len(), "{what} in a {holder}: {areas:?}");
            for (got, want) in areas.iter().zip(&want) {
                assert!((got - want).abs() < 1e-3, "{what} in a {holder}: {areas:?}");
            }
        }
    }
}

/// A blend or Intertwine with a fill of its own pastes with only its members' paint.
#[test]
fn blend_and_intertwine_copy_only_their_members_paint() {
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};

    let children = vec![Arc::new(small_square(10, 0.0)), Arc::new(small_square(11, 6.0))];
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..BlendSpec::default() });
    let blend = NodeKind::Blend { children: children.clone(), spec };
    let intertwine = NodeKind::Intertwine { children };
    for (what, kind) in [("blend", blend), ("Intertwine", intertwine)] {
        let mut live = Node::new(NodeId(20), kind);
        live.appearance.items.push(fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6))));
        let group = Node::group(NodeId(21), vec![Arc::new(live)]);
        let clip = Clipboard { nodes: vec![group], ..Default::default() };

        let (back, _) = round_trip(&clip);
        assert_eq!(back.nodes.len(), 1, "{what}");
        let mut filled_paths = 0;
        back.nodes[0].walk(&mut |n| {
            if let Some(FillLayer { paint: Paint::Solid { color, .. }, .. }) = n.appearance.fill()
                && n.path_data().is_some()
            {
                filled_paths += 1;
                assert!(color.to_rgb()[2] < 0.3, "{what}: the unused blue fill appeared on a path");
            }
        });
        assert!(filled_paths >= 2, "{what}: the members' filled squares are missing");
    }
}

/// A Repeat with an unused fill pastes as editable paths with an inert Pathfinder Add or a Transform effect.
#[test]
fn a_repeat_with_unused_fill_copies_its_placed_art_as_paths() {
    use crate::tests_persp_select::images_and_paths;
    use vectorcraft_doc::RepeatSpec;

    let mut doc = Clipboard::default().to_document();
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, small_square(9010, 0.0)).unwrap();
    for (name, effect) in [
        ("clipboard-repeat-ignored-paint", None),
        ("clipboard-repeat-ignored-paint-pathfinder", Some(("pathfinder.add", json!({})))),
        ("clipboard-repeat-ignored-paint-transform", Some(("distort.transform", json!({"moveH": 10})))),
    ] {
        let (_dir, mut clip) = copy_placed_document(name, &doc);
        let spec = RepeatSpec::radial(vec![Arc::new(clip.nodes.pop().unwrap())], 3, Some(40.0));
        let mut repeat = Node::new(NodeId(9000), NodeKind::Repeat(spec));
        repeat.appearance.items.push(fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6))));
        if let Some((id, params)) = effect {
            repeat.appearance.effects.push(Effect { id: id.into(), params, visible: true });
        }
        clip.nodes.push(repeat);

        let (back, _) = round_trip(&clip);
        assert_eq!(back.nodes.len(), 1, "{name}");
        let (images, paths) = images_and_paths(&back.nodes[0]);
        assert!(images == 0 && paths >= 3, "{name}: {images} images, {paths} paths");
    }
}

/// A group with a fill and a Transform effect copies clipped Repeater tiles as editable paths.
#[test]
fn clipped_repeater_in_painted_group_copies_placed_tiles_as_paths() {
    use crate::tests_persp_select::images_and_paths;
    use vectorcraft_doc::{RepeatKind, RepeatSpec};

    let mut doc = Clipboard::default().to_document();
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, small_square(9010, 0.0)).unwrap();
    let (_dir, mut clip) = copy_placed_document("clipboard-clipped-repeater-placed-tile", &doc);
    let tile = clip.nodes.pop().unwrap();
    let boundary = path(9000, shapes::rectangle(tile.geometric_bounds().unwrap().inflate(5.0, 5.0)), vec![]);
    let mut spec = RepeatSpec::repeater(vec![Arc::new(tile)], Arc::new(boundary));
    let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    grid.clipped = true;
    let repeat = Node::new(NodeId(9001), NodeKind::Repeat(spec));
    let mut group = painted_group(9002, fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6))), vec![repeat]);
    group.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true });
    clip.nodes.push(group);

    let (back, _) = round_trip(&clip);
    assert_eq!(back.nodes.len(), 1);
    let (images, paths) = images_and_paths(&back.nodes[0]);
    assert!(images == 0 && paths > 0, "{images} images, {paths} paths");
}

/// A placed document with a fill of its own, which the canvas does not draw, pastes as its file's art
/// without that fill.
#[test]
fn a_placed_document_copies_only_its_files_paint() {
    let mut doc = Clipboard::default().to_document();
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, small_square(9010, 0.0)).unwrap();
    let (_dir, mut clip) = copy_placed_document("clipboard-placed-ignored-paint", &doc);
    clip.nodes[0].appearance.items.push(fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6))));

    let (back, _) = round_trip(&clip);

    assert_eq!(back.nodes.len(), 1);
    let mut filled_paths = 0;
    back.nodes[0].walk(&mut |n| {
        if let Some(FillLayer { paint: Paint::Solid { color, .. }, .. }) = n.appearance.fill()
            && n.path_data().is_some()
        {
            filled_paths += 1;
            assert!(color.to_rgb()[2] < 0.3, "the placed document's blue fill appeared on a path");
        }
    });
    assert!(filled_paths > 0, "the file's filled square is missing");
}

/// In a blend from a placed document to a blue square, only the square and the step made from it paste
/// with blue paths.
#[test]
fn placed_steps_of_a_blend_copy_only_their_files_paint() {
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};

    let mut doc = Clipboard::default().to_document();
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, small_square(9010, 0.0)).unwrap();
    let (_dir, mut clip) = copy_placed_document("clipboard-placed-blend-step-paint", &doc);
    let placed = clip.nodes.pop().unwrap();
    let mut square = small_square(9011, 400.0);
    square.appearance.items = vec![fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6)))];
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(2), ..BlendSpec::default() });
    clip.nodes.push(Node::new(NodeId(9012), NodeKind::Blend { children: vec![placed.into(), square.into()], spec }));

    let (back, _) = round_trip(&clip);
    assert_eq!(back.nodes.len(), 1);
    let mut blue_paths = 0;
    back.nodes[0].walk(&mut |n| {
        if let Some(FillLayer { paint: Paint::Solid { color, .. }, .. }) = n.appearance.fill()
            && n.path_data().is_some()
            && color.to_rgb()[2] > 0.3
        {
            blue_paths += 1;
        }
    });
    assert_eq!(blue_paths, 2, "only the path key and the path step draw blue");
}

/// The path step of a blend interpolates the placed key's fill and the path key's fill.
#[test]
fn a_path_step_keeps_the_placed_keys_fill_in_its_color() {
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};

    let mut doc = Clipboard::default().to_document();
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, small_square(9010, 0.0)).unwrap();
    let (_dir, mut clip) = copy_placed_document("clipboard-placed-blend-interpolated-fill", &doc);
    let mut placed = clip.nodes.pop().unwrap();
    placed.appearance.items.push(fill(Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
    let mut square = small_square(9011, 400.0);
    square.appearance.items = vec![fill(Paint::solid(Color::rgb(0.0, 0.0, 1.0)))];
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(2), ..BlendSpec::default() });
    clip.nodes.push(Node::new(NodeId(9012), NodeKind::Blend { children: vec![placed.into(), square.into()], spec }));

    let (back, _) = round_trip(&clip);
    assert_eq!(back.nodes.len(), 1);
    let mut mixed_paths = 0;
    back.nodes[0].walk(&mut |n| {
        if let Some(FillLayer { paint: Paint::Solid { color, .. }, .. }) = n.appearance.fill()
            && n.path_data().is_some()
        {
            let [red, _, blue] = color.to_rgb();
            mixed_paths += usize::from(red > 0.1 && blue > 0.1);
        }
    });
    assert_eq!(mixed_paths, 1, "the path step has both key colors");
}

/// A painted Blend key pastes as paths without its own fill, including in a symbol's art.
#[test]
fn a_painted_blend_key_copies_as_paths_without_its_own_fill() {
    use crate::tests_persp_select::images_and_paths;
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};

    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..BlendSpec::default() });
    let children = vec![small_square(1, 0.0).into(), small_square(2, 20.0).into()];
    let mut key = Node::new(NodeId(3), NodeKind::Blend { children, spec: spec.clone() });
    key.appearance.items.push(fill(Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
    let children = vec![key.into(), small_square(4, 60.0).into()];
    let blend = Node::new(NodeId(5), NodeKind::Blend { children, spec });
    let art = Arc::new(Node::group(NodeId(6), vec![blend.clone().into()]));
    let instance = Node::new(NodeId(7), NodeKind::SymbolInstance { symbol: "Blend".into(), xf: Affine::IDENTITY });
    let symbols = vec![vectorcraft_doc::Symbol { name: "Blend".into(), art, dynamic: false }];

    for (what, node) in [("blend", blend), ("symbol", Node::group(NodeId(8), vec![instance.into()]))] {
        let clip = Clipboard { nodes: vec![node], symbols: symbols.clone(), ..Default::default() };
        let (back, _) = round_trip(&clip);
        assert_eq!(back.nodes.len(), 1, "{what}");
        let (images, paths) = images_and_paths(&back.nodes[0]);
        assert!(images == 0 && paths > 0, "{what}: {images} images, {paths} paths");
        back.nodes[0].walk(&mut |n| {
            if let Some(FillLayer { paint: Paint::Solid { color, .. }, .. }) = n.appearance.fill()
                && n.path_data().is_some()
            {
                assert!(color.to_rgb()[0] < 0.99, "{what}: the Blend key's red fill appeared on a path");
            }
        });
    }
}

/// Only the path key and the path-shaped step paste with the path key's blue fill.
#[test]
fn a_generated_blend_step_copies_only_its_members_paint() {
    use crate::tests_persp_select::images_and_paths;
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};

    let spec = |steps| Box::new(BlendSpec { spacing: BlendSpacing::Steps(steps), ..BlendSpec::default() });
    let children = vec![small_square(1, 0.0).into(), small_square(2, 20.0).into()];
    let key = Node::new(NodeId(3), NodeKind::Blend { children, spec: spec(1) });
    let mut square = small_square(4, 60.0);
    square.appearance.items = vec![fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6)))];
    let children = vec![key.into(), square.into()];
    let blend = Node::new(NodeId(5), NodeKind::Blend { children, spec: spec(2) });
    let clip = Clipboard { nodes: vec![blend], ..Default::default() };

    let (back, _) = round_trip(&clip);
    assert_eq!(back.nodes.len(), 1);
    assert_eq!(images_and_paths(&back.nodes[0]).0, 0);
    let mut blue_paths = 0;
    back.nodes[0].walk(&mut |n| {
        if let Some(FillLayer { paint: Paint::Solid { color, .. }, .. }) = n.appearance.fill()
            && n.path_data().is_some()
            && color.to_rgb()[2] > 0.3
        {
            blue_paths += 1;
        }
    });
    assert_eq!(blue_paths, 2);
}

/// `n` with a red stroke of its own and an Outline Stroke effect.
fn with_outlined_stroke(mut n: Node) -> Node {
    n.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 6.0)));
    n.appearance.effects.push(Effect { id: "path.outlineStroke".into(), params: json!({}), visible: true });
    n
}

/// A 3D Rotate effect that turns nothing.
fn flat_rotation() -> Effect {
    Effect { id: "threeD.rotate".into(), params: json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0}), visible: true }
}

/// A Blend of two squares with one step, and a Repeat of three squares.
fn blend_and_repeat() -> [(&'static str, Node); 2] {
    use vectorcraft_doc::RepeatSpec;
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};

    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..BlendSpec::default() });
    let blend = NodeKind::Blend { children: vec![small_square(1, 0.0).into(), small_square(2, 20.0).into()], spec };
    let repeat = NodeKind::Repeat(RepeatSpec::radial(vec![small_square(1, 0.0).into()], 3, Some(40.0)));
    [("Blend", Node::new(NodeId(3), blend)), ("Repeat", Node::new(NodeId(3), repeat))]
}

/// Without a 3D effect, Outline Stroke on a live object does not read the object's own stroke, which the
/// canvas does not draw: the object pastes as paths without that stroke.
#[test]
fn live_objects_with_outline_stroke_copy_as_paths_without_their_own_stroke() {
    use crate::tests_persp_select::images_and_paths;

    let mut doc = Clipboard::default().to_document();
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, small_square(9010, 0.0)).unwrap();
    let (_dir, placed) = copy_document_placed_whole("clipboard-placed-outline-stroke", &doc);
    let intertwine = NodeKind::Intertwine { children: vec![small_square(1, 0.0).into(), small_square(2, 6.0).into()] };
    let [blend, repeat] = blend_and_repeat();
    let objects = [blend, repeat, ("Intertwine", Node::new(NodeId(3), intertwine)), ("placed document", placed.nodes[0].clone())];
    for (what, node) in objects {
        let clip = Clipboard { nodes: vec![with_outlined_stroke(node)], ..placed.clone() };
        let (back, _) = round_trip(&clip);
        assert_eq!(back.nodes.len(), 1, "{what}");
        let (images, paths) = images_and_paths(&back.nodes[0]);
        assert!(images == 0 && paths > 0, "{what}: {images} images, {paths} paths");
        let mut own = 0;
        back.nodes[0].walk(&mut |n| {
            let red = |i: &&AppearanceItem| matches!(i.paint(), Paint::Solid { color, .. } if color.to_rgb()[0] > 0.5);
            own += n.appearance.items.iter().filter(red).count();
        });
        assert_eq!(own, 0, "{what}: the object's own stroke appeared");
    }
}

/// Clipboard expansion keeps the image fallback for container paint that the faces of a 3D effect follow.
#[test]
fn containers_with_strokes_used_by_effects_copy_as_images() {
    use crate::tests_persp_select::images_and_paths;
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};
    use vectorcraft_flatten::own_paint::PaintScope;

    let [(_, blend), (_, repeat)] = blend_and_repeat();
    let keys = vec![with_outlined_stroke(blend).into(), small_square(4, 60.0).into()];
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..BlendSpec::default() });
    let mut rotated = Node::group(NodeId(6), vec![Node::new(NodeId(5), NodeKind::Blend { children: keys, spec }).into()]);
    rotated.appearance.effects.push(flat_rotation());
    let mut repeat = with_outlined_stroke(repeat);
    repeat.appearance.effects.push(flat_rotation());

    let mut plugin_repeat = repeat.clone();
    for (what, node) in [("Blend key in a rotated group", rotated), ("rotated Repeat", repeat)] {
        let clip = Clipboard { nodes: vec![node], ..Default::default() };
        let (back, _) = round_trip(&clip);
        assert_eq!(back.nodes.len(), 1, "{what}");
        assert_eq!(images_and_paths(&back.nodes[0]), (1, 0), "{what}");
    }

    const PLUGIN: &str = "test.clipboard.container.paint";
    let manifest = vectorcraft_plugins::wat::manifest(PLUGIN, "effect", "{}");
    let module = wat::parse_str(vectorcraft_plugins::wat::returning(&manifest, r#"{"objects":[]}"#)).unwrap();
    vectorcraft_plugins::registry::install_bytes(&module).unwrap();
    plugin_repeat.appearance.items = vec![fill(Paint::solid(Color::BLACK))];
    plugin_repeat.appearance.effects = vec![Effect { id: vectorcraft_plugins::effect::effect_id(PLUGIN), params: json!({}), visible: true }];
    let mut turned = plugin_repeat.clone();
    turned.appearance.effects.push(flat_rotation());
    let results = [plugin_repeat, turned].map(|mut n| crate::cmd::expand::discard_own_paint(&mut n, PaintScope::default()).is_ok());
    vectorcraft_plugins::registry::remove(PLUGIN);
    assert_eq!(results, [true, false], "a live-effect plug-in can read the container's fill in the faces of a 3D effect only");
}

/// An Intertwine key and a step that copies it paste as paths without the Intertwine's own fill.
#[test]
fn a_painted_intertwine_key_copies_as_paths_without_its_own_fill() {
    use crate::tests_persp_select::images_and_paths;
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};

    let children = vec![small_square(1, 0.0).into(), small_square(2, 6.0).into()];
    let mut key = Node::new(NodeId(3), NodeKind::Intertwine { children });
    key.appearance.items.push(fill(Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
    let children = vec![small_square(4, 60.0).into(), key.into()];
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..BlendSpec::default() });
    let blend = Node::new(NodeId(5), NodeKind::Blend { children, spec });
    let clip = Clipboard { nodes: vec![blend], ..Default::default() };

    let (back, _) = round_trip(&clip);
    assert_eq!(back.nodes.len(), 1);
    let (images, paths) = images_and_paths(&back.nodes[0]);
    assert!(images == 0 && paths > 0, "{images} images, {paths} paths");
    back.nodes[0].walk(&mut |n| {
        if let Some(FillLayer { paint: Paint::Solid { color, .. }, .. }) = n.appearance.fill()
            && n.path_data().is_some()
        {
            assert!(color.to_rgb()[0] < 0.1, "the Intertwine's red fill appeared on a path");
        }
    });
}

/// Only the path key and the path-shaped step draw blue. The other step copies the Intertwine.
#[test]
fn an_intertwine_step_ignores_the_fill_it_inherits_from_a_path() {
    use crate::tests_persp_select::images_and_paths;
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};

    let children = vec![small_square(1, 0.0).into(), small_square(2, 6.0).into()];
    let key = Node::new(NodeId(3), NodeKind::Intertwine { children });
    let mut square = small_square(4, 60.0);
    square.appearance.items = vec![fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6)))];
    let children = vec![key.into(), square.into()];
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(2), ..BlendSpec::default() });
    let blend = Node::new(NodeId(5), NodeKind::Blend { children, spec });
    let clip = Clipboard { nodes: vec![blend], ..Default::default() };

    let (back, _) = round_trip(&clip);
    assert_eq!(back.nodes.len(), 1);
    assert_eq!(images_and_paths(&back.nodes[0]).0, 0);
    let mut blue_paths = 0;
    back.nodes[0].walk(&mut |n| {
        if let Some(FillLayer { paint: Paint::Solid { color, .. }, .. }) = n.appearance.fill()
            && n.path_data().is_some()
            && color.to_rgb()[2] > 0.3
        {
            blue_paths += 1;
        }
    });
    assert_eq!(blue_paths, 2);
}

/// An Intertwine of two squares with `effect`.
fn intertwine_with(id: u64, effect: Effect) -> Node {
    let children = vec![small_square(id + 1, 0.0).into(), small_square(id + 2, 6.0).into()];
    let mut n = Node::new(NodeId(id + 3), NodeKind::Intertwine { children });
    n.appearance.effects.push(effect);
    n
}

/// An Offset Path effect of 5 points.
fn offset_path() -> Effect {
    Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true }
}

/// A Blend from an Intertwine with an Offset Path of 5 points to a square. The canvas gives the fill of a
/// group around the Blend the offset shapes of the Intertwine.
fn blend_of_offset_intertwine(id: u64) -> Node {
    blend_of_intertwine(id, offset_path())
}

/// A Blend from an Intertwine with `effect` to a square.
fn blend_of_intertwine(id: u64, effect: Effect) -> Node {
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};

    let key = intertwine_with(id, effect);
    let children = vec![key.into(), small_square(id + 4, 60.0).into()];
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..BlendSpec::default() });
    Node::new(NodeId(id), NodeKind::Blend { children, spec })
}

/// The fill of a group in a placed document paints the Blend in it before the Blend becomes a group of
/// its steps, so it has the shapes that the effect of a Blend key makes.
#[test]
fn a_placed_groups_fill_paints_the_effects_of_blend_keys() {
    use craft_geom::kurbo::Shape as _;

    use crate::tests_persp_select::images_and_paths;

    let blue = fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6)));
    let mut doc = Clipboard::default().to_document();
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, painted_group(9010, blue, vec![blend_of_offset_intertwine(9020)])).unwrap();
    let (_dir, clip) = copy_placed_document("clipboard-placed-painted-blend-key-effect", &doc);

    let (back, _) = round_trip(&clip);
    assert_eq!(back.nodes.len(), 1);
    assert_eq!(images_and_paths(&back.nodes[0]).0, 0);
    let mut largest = 0.0_f64;
    back.nodes[0].walk(&mut |n| {
        if let (Some(path), Some(FillLayer { paint: Paint::Solid { color, .. }, .. })) = (n.path_data(), n.appearance.fill())
            && color.to_rgb()[2] > 0.3
        {
            largest = largest.max(path.to_bezpath().area().abs());
        }
    });
    // A square is 10 points on a side, and 20 with the offset.
    assert!(largest > 300.0, "{largest}");
}

/// A group in a Blend or Repeat gets its paint when the live objects in it are groups. It pastes as an image
/// when one of those has an effect that the fill of the group has to follow.
#[test]
fn groups_that_paint_nested_live_effects_copy_as_images() {
    use crate::tests_persp_select::images_and_paths;
    use vectorcraft_doc::RepeatSpec;
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};

    let blue = || fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6)));
    let badge = || painted_group(1, blue(), vec![blend_of_offset_intertwine(10)]);
    let spec = || Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..BlendSpec::default() });
    let blend = NodeKind::Blend { children: vec![badge().into(), small_square(2, 200.0).into()], spec: spec() };
    // Halfway, the step copies the Blend in the hidden second group, and is visible.
    let mut hidden = badge();
    hidden.visible = false;
    let step = NodeKind::Blend { children: vec![painted_group(3, blue(), vec![small_square(4, 200.0)]).into(), hidden.into()], spec: spec() };
    let repeat = NodeKind::Repeat(RepeatSpec::radial(vec![badge().into()], 3, Some(40.0)));
    for (what, kind) in [("Blend", blend), ("Blend step", step), ("Repeat", repeat)] {
        let clip = Clipboard { nodes: vec![Node::new(NodeId(100), kind)], ..Default::default() };
        let (back, _) = round_trip(&clip);
        assert_eq!(back.nodes.len(), 1, "{what}");
        assert_eq!(images_and_paths(&back.nodes[0]), (1, 0), "{what}");
    }
}

/// The fill of a group has the same shapes with and without a color adjustment or a Pathfinder effect on a
/// live object that a Blend in the group holds, so the group pastes as paths.
#[test]
fn groups_that_paint_live_objects_with_effects_on_color_copy_as_paths() {
    use crate::tests_persp_select::images_and_paths;
    use vectorcraft_doc::RepeatSpec;
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};

    for (id, params) in [("adjust.hueSaturation", json!({"hue": 120})), ("pathfinder.add", json!({}))] {
        let effect = Effect { id: id.into(), params, visible: true };
        let badge = painted_group(1, fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6))), vec![blend_of_intertwine(10, effect)]);
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..BlendSpec::default() });
        let blend = NodeKind::Blend { children: vec![badge.clone().into(), small_square(2, 200.0).into()], spec };
        let repeat = NodeKind::Repeat(RepeatSpec::radial(vec![badge.into()], 3, Some(40.0)));
        for (what, kind) in [("Blend", blend), ("Repeat", repeat)] {
            let clip = Clipboard { nodes: vec![Node::new(NodeId(100), kind)], ..Default::default() };
            let (back, _) = round_trip(&clip);
            assert_eq!(back.nodes.len(), 1, "{what}, {id}");
            let images = images_and_paths(&back.nodes[0]).0;
            let blue = blue_paths(&back.nodes[0]);
            assert!(images == 0 && blue > 0, "{what}, {id}: {images} images, {blue} blue paths");
        }
    }
}

/// How many paths in `n` have a fill with blue in it.
fn blue_paths(n: &Node) -> usize {
    let mut paths = 0;
    n.walk(&mut |n| {
        let blue = |f: &FillLayer| matches!(&f.paint, Paint::Solid { color, .. } if color.to_rgb()[2] > 0.3);
        paths += usize::from(n.path_data().is_some() && n.appearance.fill().is_some_and(blue));
    });
    paths
}

/// Expand for the clipboard is refused for a live object in a group with a 3D effect when the faces of that
/// effect can follow the object's own stroke. It goes on when the object is hidden, or a group around it.
#[test]
fn clipboard_expansion_goes_on_past_hidden_paint_for_effects() {
    let mut doc = Clipboard::default().to_document();
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, small_square(9010, 0.0)).unwrap();
    let (_dir, placed) = copy_placed_document("clipboard-placed-hidden-paint", &doc);
    let expanded = |object: &Node, object_visible: bool, group_visible: bool| {
        let mut object = with_outlined_stroke(object.clone());
        object.visible = object_visible;
        let mut inner = Node::group(NodeId(9003), vec![object.into()]);
        inner.visible = group_visible;
        let mut root = Node::group(NodeId(9006), vec![inner.into(), small_square(9004, 0.0).into()]);
        root.appearance.effects.push(flat_rotation());
        expand_for_clipboard(&Clipboard { nodes: vec![root], ..placed.clone() })
    };
    let [blend, repeat] = blend_and_repeat();
    for (what, object) in [blend, repeat, ("placed document", placed.nodes[0].clone())] {
        let error = expanded(&object, true, true).unwrap_err().to_string();
        assert!(error.contains("would paint other shapes"), "{what}: {error}");
        expanded(&object, false, true).unwrap_or_else(|e| panic!("{what}, hidden: {e}"));
        expanded(&object, true, false).unwrap_or_else(|e| panic!("{what} in a hidden group: {e}"));
    }
}

/// Expand the first object of `clip` for the clipboard, without making the fills and strokes of groups art.
fn expand_for_clipboard(clip: &Clipboard) -> crate::Result<serde_json::Value> {
    use crate::cmd::expand::expand_painting;

    let mut s = crate::Session::new();
    s.add_document(clip.to_document(), None);
    let id = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id.0;
    s.execute("select.set", &json!({ "ids": [id] })).unwrap();
    let mut paint = |_: &mut vectorcraft_doc::Document, _: NodeId| Ok(());
    s.execute_with("object.expand", &json!({ "fill": false }), |s, _, p| expand_painting(s, p, &mut paint))
}

/// An envelope around a Repeat of a symbol instance with a sampled color becomes the same art for the
/// clipboard as with Envelope Distort › Expand. The envelope maps from the square that stands for the instance,
/// and the symbol's art has another place and size.
#[test]
fn clipboard_expansion_keeps_the_place_of_sampled_instances_in_an_envelope() {
    use crate::cmd::expand::expand_painting;
    use vectorcraft_doc::{RepeatSpec, Symbol};

    let mut s = crate::Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let art = path(9001, shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 30.0)), vec![fill(Paint::solid(Color::BLACK))]);
    doc.symbols.push(Symbol { dynamic: false, name: "Dot".into(), art: Arc::new(art) });
    let mut dot = Node::new(NodeId(9002), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::translate((60.0, 60.0)) });
    dot.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));
    let repeat = Node::new(NodeId(9003), NodeKind::Repeat(RepeatSpec::mirror(vec![Arc::new(dot)], 90.0, 10.0)));
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, repeat).unwrap();
    doc.fix_next_id();
    s.execute("select.set", &json!({"ids": [9003]})).unwrap();
    let envelope = s.execute("object.envelope.makeWithMesh", &json!({"rows": 1, "cols": 1})).unwrap()["id"].as_u64().unwrap();

    let sides = |s: &crate::Session| {
        let art = &s.doc().unwrap().doc.layers[0];
        art.walk(&mut |n| assert!(!matches!(n.kind, NodeKind::Envelope { .. } | NodeKind::SymbolInstance { .. }), "expanded"));
        let bounds = art.geometric_bounds().unwrap();
        [bounds.x0, bounds.y0, bounds.x1, bounds.y1]
    };
    s.execute("select.set", &json!({"ids": [envelope]})).unwrap();
    s.execute("object.envelope.expand", &json!({})).unwrap();
    let expanded = sides(&s);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [envelope]})).unwrap();
    let mut paint = |_: &mut vectorcraft_doc::Document, _: NodeId| Ok(());
    s.execute_with("object.expand", &json!({"fill": false}), |s, _, p| expand_painting(s, p, &mut paint)).unwrap();
    let copied = sides(&s);
    for (a, b) in expanded.into_iter().zip(copied) {
        assert!((a - b).abs() < 1e-6, "{expanded:?} became {copied:?}");
    }
}

/// The gradient of a group is fitted to the frame of a placed document, which the strokes of the document
/// widen, and to the paths of its art after Expand.
#[test]
fn clipboard_expansion_is_refused_when_it_moves_the_gradient_of_a_group() {
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::rgb(0.2, 0.4, 0.6))];
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    for (name, stroked) in [("clipboard-placed-gradient", false), ("clipboard-placed-stroked-gradient", true)] {
        let mut square = small_square(9010, 0.0);
        if stroked {
            square.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 8.0)));
        }
        let mut doc = Clipboard::default().to_document();
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, square).unwrap();
        let (_dir, mut clip) = copy_document_placed_whole(name, &doc);
        let group = painted_group(9020, fill(gradient.clone()), vec![clip.nodes[0].clone()]);
        let outer = painted_group(9021, fill(Paint::solid(Color::BLACK)), vec![group.clone()]);
        for (what, node) in [("group", group), ("group in a painted group", outer)] {
            clip.nodes = vec![node];
            let result = expand_for_clipboard(&clip);
            if stroked {
                let error = result.unwrap_err().to_string();
                assert!(error.contains("would paint other shapes"), "{name}, {what}: {error}");
            } else {
                result.unwrap_or_else(|e| panic!("{name}, {what}: {e}"));
            }
        }
    }
}

/// A group with a fill and a Transform effect pastes as paths with a placed document in it when the fill
/// has the same shapes once the document is art: the artboard it is clipped to, or its paths. It pastes
/// as an image when the file holds an Intertwine whose Offset Path the fill follows only until then.
#[test]
fn a_painted_group_with_an_effect_around_a_placed_document_copies_as_paths() {
    use crate::tests_persp_select::images_and_paths;

    for (name, member, clipped, as_paths) in [
        ("clipboard-painted-placed-artboard", small_square(9010, 0.0), true, true),
        ("clipboard-painted-placed-paths", small_square(9010, 0.0), false, true),
        ("clipboard-painted-placed-offset", intertwine_with(9010, offset_path()), false, false),
    ] {
        let mut doc = Clipboard::default().to_document();
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, member).unwrap();
        let (_dir, mut clip) = if clipped { copy_placed_document(name, &doc) } else { copy_document_placed_whole(name, &doc) };
        let blue = fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6)));
        let mut group = painted_group(9020, blue, vec![clip.nodes.pop().unwrap()]);
        group.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true });
        clip.nodes.push(group);

        let (back, _) = round_trip(&clip);
        assert_eq!(back.nodes.len(), 1, "{name}");
        let counts = images_and_paths(&back.nodes[0]);
        if as_paths {
            assert!(counts.0 == 0 && blue_paths(&back.nodes[0]) > 0, "{name}: {counts:?} images and paths");
        } else {
            assert_eq!(counts, (1, 0), "{name}");
        }
    }
}

/// A hidden gradient of a group is not drawn, so its place does not matter.
#[test]
fn clipboard_expansion_ignores_a_hidden_fitted_gradient_on_a_painted_group() {
    let mut square = small_square(9010, 0.0);
    square.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 8.0)));
    let mut doc = Clipboard::default().to_document();
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, square).unwrap();
    let (_dir, mut clip) = copy_document_placed_whole("clipboard-placed-hidden-gradient", &doc);

    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::rgb(0.2, 0.4, 0.6))];
    let mut hidden = FillLayer::new(Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops)))));
    hidden.visible = false;
    let mut group = painted_group(9020, fill(Paint::solid(Color::BLACK)), vec![clip.nodes.pop().unwrap()]);
    group.appearance.items.push(AppearanceItem::Fill(hidden));
    clip.nodes.push(group);

    expand_for_clipboard(&clip).unwrap();
}

/// A clip group keeps the paint of a group around it off its members, so the shapes of a painted group in
/// it are compared on their own.
#[test]
fn clipboard_expansion_checks_painted_shapes_inside_a_clip() {
    let mut doc = Clipboard::default().to_document();
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, intertwine_with(9010, offset_path())).unwrap();
    let (_dir, mut clip) = copy_document_placed_whole("clipboard-placed-painted-inside-clip", &doc);

    let black = || fill(Paint::solid(Color::BLACK));
    let placed = clip.nodes.pop().unwrap();
    let bounds = placed.geometric_bounds().unwrap().inflate(10.0, 10.0);
    let inner = painted_group(9020, black(), vec![placed]);
    let outline = path(9021, shapes::rectangle(bounds), vec![]);
    let children = vec![Arc::new(outline), Arc::new(inner)];
    let clipped = Node::new(NodeId(9022), NodeKind::Group { children, clip: true });
    clip.nodes.push(painted_group(9023, black(), vec![clipped]));

    let error = expand_for_clipboard(&clip).unwrap_err().to_string();
    assert!(error.contains("would paint other shapes"), "{error}");
}

/// The midpoint is a visible painted group with a placed document from the hidden group key.
#[test]
fn a_painted_blend_step_with_a_placed_document_copies_as_paths() {
    use crate::tests_persp_select::images_and_paths;
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};

    let mut doc = Clipboard::default().to_document();
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, small_square(9010, 0.0)).unwrap();
    let (_dir, mut clip) = copy_placed_document("clipboard-hidden-group-placed-blend-step", &doc);
    let blue = fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6)));
    let visible = painted_group(9012, blue.clone(), vec![small_square(9011, 400.0)]);
    let mut hidden = painted_group(9013, blue, vec![clip.nodes.pop().unwrap()]);
    hidden.visible = false;
    let children = vec![visible.into(), hidden.into()];
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..BlendSpec::default() });
    clip.nodes.push(Node::new(NodeId(9014), NodeKind::Blend { children, spec }));

    let (back, _) = round_trip(&clip);
    assert_eq!(back.nodes.len(), 1);
    let images = images_and_paths(&back.nodes[0]).0;
    let blue = blue_paths(&back.nodes[0]);
    assert!(images == 0 && blue >= 2, "{images} images, {blue} blue paths: the visible key and the step have the fill");
}

/// A group that keeps its own fill until Object › Expand has put a symbol's art in it pastes as one
/// image: the fill paints nothing for the instance, and would paint that art. A group with a Transform
/// effect keeps it, and so does one in the art of an instance that takes its color from a Repeater,
/// which Expand turns into art with the instance in it.
#[test]
fn a_group_does_not_paint_the_art_of_an_instance_in_it() {
    use crate::tests_persp_select::images_and_paths;
    use vectorcraft_doc::{RepeatSpec, Symbol};

    let instance = |id: u64, symbol: &str| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
    let badge = |id: u64| {
        let blue = fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6)));
        painted_group(id, blue, vec![instance(id + 1, "Square"), small_square(id + 2, 0.0)])
    };
    let mut moved = badge(20);
    moved.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true });
    let mut colored = instance(30, "Badge");
    colored.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));
    let repeat = Node::new(NodeId(31), NodeKind::Repeat(RepeatSpec::radial(vec![Arc::new(colored)], 3, Some(40.0))));
    let symbols = vec![
        Symbol { name: "Square".into(), art: Arc::new(small_square(10, 40.0)), dynamic: false },
        Symbol { name: "Badge".into(), art: Arc::new(badge(40)), dynamic: false },
    ];
    for (what, node) in [("effect", moved), ("Repeat", repeat)] {
        let clip = Clipboard { nodes: vec![node], symbols: symbols.clone(), ..Clipboard::default() };
        let (back, _) = round_trip(&clip);
        assert_eq!(back.nodes.len(), 1, "{what}");
        assert_eq!(images_and_paths(&back.nodes[0]), (1, 0), "{what}");
    }
}

/// Sampled instances in a clipping path stay linked when a Repeat expands.
#[test]
fn sampled_paint_ignores_instances_in_clipping_paths() {
    use crate::cmd::expand::paints_around_samples;
    use vectorcraft_doc::{RepeatKind, RepeatSpec, Symbol};

    let mut instance = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
    instance.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));
    let blue = fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6)));
    let mut clipped = clip_group(3, instance.clone(), small_square(4, 0.0));
    clipped.appearance.items.push(blue.clone());
    let painted = painted_group(3, blue.clone(), vec![instance.clone()]);
    let repeat = |source| Node::new(NodeId(5), NodeKind::Repeat(RepeatSpec::radial(vec![Arc::new(source)], 3, Some(40.0))));
    let mut spec = RepeatSpec::repeater(vec![Arc::new(instance)], Arc::new(small_square(4, 0.0)));
    let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    grid.clipped = true;
    let clipped_repeater = painted_group(6, blue, vec![Node::new(NodeId(5), NodeKind::Repeat(spec))]);
    let square = Symbol { name: "Square".into(), art: Arc::new(small_square(10, 0.0)), dynamic: false };

    for (root, selected, needs_guard) in [
        (repeat(clipped), 5, false),
        (repeat(painted.clone()), 5, true),
        (clip_group(6, repeat(painted), small_square(7, 0.0)), 5, false),
        (clipped_repeater, 6, false),
    ] {
        let clip = Clipboard { nodes: vec![root], symbols: vec![square.clone()], ..Clipboard::default() };
        assert_eq!(paints_around_samples(&clip.to_document(), &[NodeId(selected)]), needs_guard);
    }
}

/// Each branch of overridden symbol art counts toward the sampled paint scan limit.
#[test]
fn sampled_paint_limits_overridden_symbol_work() {
    use vectorcraft_doc::symbol_overrides::SymbolOverride;
    use vectorcraft_doc::{RepeatSpec, Symbol};

    let instance = |id, level| {
        let mut n = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: format!("S{level}"), xf: Affine::IDENTITY });
        n.extras_mut().symbol_overrides.push(SymbolOverride { opacity: Some(0.5), ..Default::default() });
        n
    };
    let mut symbols = vec![Symbol { name: "S0".into(), art: Arc::new(small_square(1, 0.0)), dynamic: true }];
    for level in 1..=10 {
        let id = 10 * level;
        let children = (1..=8).map(|offset| Arc::new(instance(id + offset, level - 1))).collect();
        let art = Arc::new(Node::group(NodeId(id), children));
        symbols.push(Symbol { name: format!("S{level}"), art, dynamic: true });
    }
    let mut sampled = instance(200, 10);
    sampled.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));
    let spec = RepeatSpec::radial(vec![Arc::new(sampled)], 3, Some(40.0));
    let id = NodeId(201);
    let clip = Clipboard { nodes: vec![Node::new(id, NodeKind::Repeat(spec))], symbols, ..Default::default() };

    assert!(crate::cmd::expand::paints_around_samples(&clip.to_document(), &[id]));
}

/// The depth of a chain of symbols counts from the Repeat that takes them apart, and not from the
/// groups around the Repeat.
#[test]
fn sampled_paint_counts_depth_from_the_repeat() {
    use vectorcraft_doc::depth::MAX_DEPTH;
    use vectorcraft_doc::{RepeatSpec, Symbol};

    let instance = |id, index: usize| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: format!("Square {index}"), xf: Affine::IDENTITY });
    let mut art = small_square(100, 0.0);
    let mut symbols = vec![];
    for index in (0..12).rev() {
        symbols.push(Symbol { name: format!("Square {index}"), art: Arc::new(art), dynamic: false });
        art = instance(101 + index as u64, index);
    }
    art.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));
    let spec = RepeatSpec::radial(vec![Arc::new(art)], 3, Some(40.0));
    let mut root = Node::new(NodeId(200), NodeKind::Repeat(spec));
    for level in 0..MAX_DEPTH - 10 {
        root = Node::group(NodeId(201 + level as u64), vec![Arc::new(root)]);
    }
    let id = root.id;
    let clip = Clipboard { nodes: vec![root], symbols, ..Default::default() };

    assert!(!crate::cmd::expand::paints_around_samples(&clip.to_document(), &[id]));
}

/// A Repeat with a sampled group fill override pastes as an image to preserve the nested symbol's outline.
#[test]
fn sampled_instance_group_fill_override_preserves_the_outline() {
    use crate::tests_persp_select::images_and_paths;
    use vectorcraft_doc::symbol_overrides::SymbolOverride;
    use vectorcraft_doc::{RepeatSpec, Symbol};

    let instance = |id, symbol: &str| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
    let mut square = small_square(10, 0.0);
    square.appearance.items = vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 2.0))];
    let badge = Node::group(NodeId(20), vec![Arc::new(instance(21, "Outline"))]);
    let symbols = vec![
        Symbol { name: "Outline".into(), art: Arc::new(square), dynamic: false },
        Symbol { name: "Badge".into(), art: Arc::new(badge), dynamic: true },
    ];
    let mut plain = instance(30, "Badge");
    plain.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));
    let mut overridden = plain.clone();
    overridden.id = NodeId(31);
    overridden.extras_mut().symbol_overrides.push(SymbolOverride { fill: Some(Paint::solid(Color::BLACK)), ..Default::default() });
    let spec = RepeatSpec::radial(vec![Arc::new(plain), Arc::new(overridden)], 3, Some(40.0));
    let repeat = Node::new(NodeId(32), NodeKind::Repeat(spec));
    let clip = Clipboard { nodes: vec![repeat], symbols, ..Default::default() };

    assert!(crate::cmd::expand::paints_around_samples(&clip.to_document(), &[NodeId(32)]));
    let (back, _) = round_trip(&clip);
    assert_eq!(back.nodes.len(), 1);
    assert_eq!(images_and_paths(&back.nodes[0]), (1, 0));
}

/// A painted group with an instance in it counts in the art that a Repeater copies. It does not count
/// as the Repeater's boundary, or as a source of a Template without an area of its name.
#[test]
fn sampled_paint_checks_only_the_art_a_repeater_can_copy() {
    use crate::cmd::expand::paints_around_samples;
    use vectorcraft_doc::repeater::{BackdropMode, RepeaterGeometry};
    use vectorcraft_doc::repeater_template::{RepeaterTemplate, TemplateArea};
    use vectorcraft_doc::{RepeatKind, RepeatSpec, Symbol};

    let instance = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
    let group = painted_group(3, fill(Paint::solid(Color::BLACK)), vec![instance]);
    let mut square = small_square(1, 0.0);
    square.name = Some("Tile".into());
    let root = NodeId(5);
    for (source, boundary, template, painted) in [
        (vec![square.clone()], group.clone(), false, false),
        (vec![square.clone(), group.clone()], small_square(4, 0.0), true, false),
        (vec![square, group], small_square(4, 0.0), false, true),
    ] {
        let mut spec = RepeatSpec::repeater(source.into_iter().map(Arc::new).collect(), Arc::new(boundary));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.backdrop.colorizer = BackdropMode::BackdropContent;
        if template {
            grid.geometry = RepeaterGeometry::Template;
            let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
            grid.template = RepeaterTemplate::new(vec![TemplateArea { name: "Tile".into(), bounds }]).map(Box::new);
        }
        let symbols = vec![Symbol { name: "Square".into(), art: Arc::new(small_square(10, 0.0)), dynamic: false }];
        let clip = Clipboard { nodes: vec![Node::new(root, NodeKind::Repeat(spec))], symbols, ..Clipboard::default() };
        assert_eq!(paints_around_samples(&clip.to_document(), &[root]), painted);
    }
}

/// An instance draws its symbol's art also when the root of that art is hidden, so a painted group
/// there with an instance in it pastes as one image too.
#[test]
fn a_sampled_symbol_shows_its_hidden_root_without_filling_nested_symbol_art() {
    use crate::tests_persp_select::images_and_paths;
    use vectorcraft_doc::{RepeatSpec, Symbol};

    let sampled_instance = |id, symbol: &str| {
        let mut instance = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        instance.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));
        instance
    };
    let mut square = small_square(10, 40.0);
    square.appearance.items = vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 2.0))];
    let blue = fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6)));
    let mut badge = painted_group(20, blue, vec![sampled_instance(21, "Square")]);
    badge.visible = false;
    let symbols = vec![
        Symbol { name: "Square".into(), art: Arc::new(square), dynamic: false },
        Symbol { name: "Badge".into(), art: Arc::new(badge), dynamic: false },
    ];
    let repeat = RepeatSpec::radial(vec![Arc::new(sampled_instance(30, "Badge"))], 3, Some(40.0));
    let clip = Clipboard { nodes: vec![Node::new(NodeId(31), NodeKind::Repeat(repeat))], symbols, ..Clipboard::default() };

    let (back, _) = round_trip(&clip);

    assert_eq!(back.nodes.len(), 1);
    assert_eq!(images_and_paths(&back.nodes[0]), (1, 0));
    assert_images_show(&back, "sampled symbol with a hidden definition root");
}

/// The group in the symbol's art paints what the effect of the inner Repeat makes, also when the root of
/// the art is hidden. A Repeat that samples colors makes groups of the Repeats in the art.
#[test]
fn sampled_paint_checks_the_effects_in_symbol_art() {
    use crate::cmd::expand::paints_around_samples;
    use vectorcraft_doc::{RepeatSpec, Symbol};

    for (offset, visible) in [(true, true), (true, false), (false, true)] {
        let mut inner = Node::new(NodeId(11), NodeKind::Repeat(RepeatSpec::radial(vec![small_square(10, 0.0).into()], 3, Some(40.0))));
        if offset {
            inner.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({ "offset": 5.0 }), visible: true });
        }
        let outer = Node::new(NodeId(12), NodeKind::Repeat(RepeatSpec::radial(vec![inner.into()], 3, Some(90.0))));
        let mut badge = painted_group(20, fill(Paint::solid(Color::BLACK)), vec![outer]);
        badge.visible = visible;
        let mut instance = Node::new(NodeId(30), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::IDENTITY });
        instance.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));
        let root = Node::new(NodeId(31), NodeKind::Repeat(RepeatSpec::radial(vec![instance.into()], 3, Some(40.0))));
        let symbols = vec![Symbol { name: "Badge".into(), art: Arc::new(badge), dynamic: false }];
        let clip = Clipboard { nodes: vec![root], symbols, ..Clipboard::default() };

        assert_eq!(paints_around_samples(&clip.to_document(), &[NodeId(31)]), offset, "{offset} {visible}");
    }
}

/// The own stroke of a Repeat in the art of a sampled symbol is dropped, and pastes as an image only when
/// the faces of a 3D effect follow it.
#[test]
fn a_sampled_symbol_with_an_outlined_repeat_copies_as_an_image_with_a_3d_effect() {
    use crate::tests_persp_select::images_and_paths;
    use vectorcraft_doc::Symbol;

    for solid in [false, true] {
        let [_, (_, repeat)] = blend_and_repeat();
        let mut inner = with_outlined_stroke(repeat);
        if solid {
            inner.appearance.effects.push(flat_rotation());
        }
        let badge = Node::group(NodeId(20), vec![inner.into()]);
        let symbols = vec![Symbol { name: "Badge".into(), art: Arc::new(badge), dynamic: false }];
        let mut instance = Node::new(NodeId(30), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::IDENTITY });
        instance.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));
        let root = Node::new(NodeId(31), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::radial(vec![instance.into()], 3, Some(90.0))));
        let clip = Clipboard { nodes: vec![root], symbols, ..Clipboard::default() };

        let (back, _) = round_trip(&clip);
        assert_eq!(back.nodes.len(), 1);
        let (images, paths) = images_and_paths(&back.nodes[0]);
        assert_eq!((images, paths > 0), (usize::from(solid), !solid), "3D effect: {solid}, {paths} paths");
    }
}

#[test]
fn a_painted_repeat_source_with_a_hidden_effect_copies_as_paths() {
    use crate::tests_persp_select::images_and_paths;
    use vectorcraft_doc::RepeatSpec;

    let mut inner = Node::new(NodeId(2), NodeKind::Repeat(RepeatSpec::radial(vec![small_square(1, 0.0).into()], 3, Some(40.0))));
    inner.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({ "offset": 5.0 }), visible: true });
    for hide_repeat in [true, false] {
        inner.visible = !hide_repeat;
        let mut branch = Node::group(NodeId(3), vec![inner.clone().into()]);
        branch.visible = hide_repeat;
        let copies = RepeatSpec::radial(vec![small_square(4, 40.0).into(), branch.into()], 3, Some(90.0));
        let repeat = Node::new(NodeId(5), NodeKind::Repeat(copies));
        let group = painted_group(7, fill(Paint::solid(Color::BLACK)), vec![small_square(6, 0.0), repeat]);
        let root = Node::new(NodeId(8), NodeKind::Repeat(RepeatSpec::radial(vec![group.into()], 3, Some(200.0))));
        let clip = Clipboard { nodes: vec![root], ..Clipboard::default() };

        let (back, _) = round_trip(&clip);
        assert_eq!(back.nodes.len(), 1);
        let (images, paths) = images_and_paths(&back.nodes[0]);
        assert!(images == 0 && paths > 0, "hide Repeat: {hide_repeat}, {images} images, {paths} paths");
    }
}

/// The paths that a group in a symbol's art paints count against the room of the copy: with its fill,
/// the art needs more room to paste as paths than without it.
#[test]
fn the_paint_of_a_group_in_a_symbol_uses_the_copy_budget() {
    use super::budget::SymbolBudget;

    let blue = || fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6)));
    let least_room = |art: Node| {
        let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::IDENTITY });
        let symbols = vec![vectorcraft_doc::Symbol { name: "Badge".into(), art: Arc::new(art), dynamic: false }];
        let clip = Clipboard { symbols, ..Clipboard::default() };
        let group = Node::group(NodeId(9), vec![Arc::new(instance)]);
        let as_paths = |room: &u64| {
            let mut writer = super::write::Writer::new(&clip, usize::MAX);
            writer.symbols = SymbolBudget::with_room(*room);
            matches!(writer.fallback(&group, 1.0), Some(Fallback::Nodes(_)))
        };
        (0..100_u64).find(as_paths).unwrap()
    };
    // Any instance needs room for its art, its group and itself before it expands. With three squares,
    // the paths of the fill need more than that.
    let squares = || [11, 12, 13].map(|id| small_square(id, (id - 11) as f64 * 20.0)).to_vec();
    let plain = least_room(Node::group(NodeId(10), squares().into_iter().map(Arc::new).collect()));
    let painted = least_room(painted_group(10, blue(), squares()));
    assert!(painted > plain, "{painted} and {plain} objects");
}

/// A compound shape without a fill, in a group with a fill, becomes its area: the group paints that
/// area once, and the shape's members, which the canvas does not draw, are not there. On its own the
/// shape is written with that area as its fallback. Without room for the area it is written without
/// its members too.
#[test]
fn a_compound_shape_copies_as_its_area() {
    use super::budget::SymbolBudget;
    use super::write::paint_groups;

    let (black, blue) = (fill(Paint::solid(Color::BLACK)), fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6))));
    let mut shape = Node::group(NodeId(5), vec![Arc::new(small_square(6, 0.0)), Arc::new(small_square(7, 5.0))]);
    shape.extras_mut().compound_shape = true;
    let clip = Clipboard::default();

    let mut group = painted_group(9, blue.clone(), vec![shape.clone(), small_square(2, 40.0)]);
    assert!(paint_groups(&mut group, &clip.to_document(), &mut SymbolBudget::default()));
    let mut paints = vec![];
    group.walk(&mut |c| {
        if matches!(c.kind, NodeKind::Path { .. }) {
            paints.push(c.appearance.items.clone());
        }
    });
    // The area, the square, and the group's fill of both, which is above its members.
    assert_eq!(paints, [vec![], vec![black], vec![blue.clone()], vec![blue]]);

    let mut w = super::write::Writer::new(&clip, usize::MAX);
    let node = w.node(&shape, false, super::write::Mode::Full, &mut vec![]).unwrap();
    assert_eq!(node.requires, ["vectorcraft_live_object"]);
    let Some(Fallback::Nodes(nodes)) = node.fallback else { panic!("{:?}", node.fallback) };
    let CoKind::Group(area) = &nodes[0].kind else { panic!("{nodes:?}") };
    assert!(matches!(&area.children[..], [CoNode { kind: CoKind::Path(p), .. }] if p.fills.is_empty() && !p.subpaths.is_empty()), "{area:?}");

    let mut w = super::write::Writer::new(&clip, usize::MAX);
    w.symbols = SymbolBudget::with_room(0);
    let node = w.node(&shape, false, super::write::Mode::Full, &mut vec![]).unwrap();
    assert!(!matches!(node.fallback, Some(Fallback::Nodes(_))), "{:?}", node.fallback);
    assert!(matches!(&node.kind, CoKind::Group(group) if group.children.is_empty()), "{:?}", node.kind);
}

/// A group whose own fill has an effect stays as it is with the painted groups in it, whose fills would
/// be members for that fill to paint. So does one without room for its paths.
#[test]
fn a_group_that_keeps_its_fill_keeps_the_groups_in_it() {
    use super::budget::SymbolBudget;
    use super::write::paint_groups;

    let blue = || fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6)));
    let mut moved = blue();
    moved.effects_mut().push(Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true });
    let doc = Clipboard::default().to_document();
    // The outer group paints two squares, which are three objects with their group.
    for (what, item, room) in [("an effect", moved, u64::MAX), ("no room", blue(), 2)] {
        let inner = painted_group(8, blue(), vec![small_square(1, 0.0)]);
        let group = painted_group(9, item, vec![inner, small_square(2, 20.0)]);
        let mut left = group.clone();
        let mut budget = SymbolBudget::with_room(room);
        assert!(!paint_groups(&mut left, &doc, &mut budget), "{what}");
        assert_eq!(left, group, "{what}");
        assert_eq!(budget.left(), room, "{what}");
    }
}

/// The paths that a group's own fills paint count against the room of the copy before they are made:
/// one for each shape and one for their group. Past it the group pastes as one image, and no room is
/// taken.
#[test]
fn the_paint_of_a_group_counts_before_it_is_made() {
    use super::budget::SymbolBudget;

    let mut group = painted_group(9, fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6))), (1..=3).map(|i| small_square(i, i as f64 * 20.0)).collect());
    group.appearance.items.push(fill(Paint::solid(Color::rgb(0.6, 0.4, 0.2))));
    let clip = Clipboard::default();
    for (room, paths, left) in [(8, true, 0), (7, false, 7)] {
        let mut w = super::write::Writer::new(&clip, usize::MAX);
        w.symbols = SymbolBudget::with_room(room);
        let node = w.node(&group, false, super::write::Mode::Full, &mut vec![]).unwrap();
        assert_eq!(matches!(node.fallback, Some(Fallback::Nodes(_))), paths, "room for {room} objects");
        assert_eq!(matches!(node.fallback, Some(Fallback::Image { .. })), !paths, "room for {room} objects");
        assert_eq!(w.symbols.left(), left, "room for {room} objects");
    }
}

/// The objects a symbol instance off a perspective plane is written as, for readers that leave its
/// effects out, hold the image of a member in Rendered mode, which the instance's Transform moves, and
/// its shaded faces without Rendered mode.
#[test]
fn an_instance_with_a_transform_is_written_with_the_image_of_a_rendered_member() {
    fn count(n: &CoNode, images: &mut usize, paths: &mut usize) {
        match &n.kind {
            CoKind::Group(g) => g.children.iter().for_each(|c| count(c, images, paths)),
            CoKind::Image(_) => *images += 1,
            CoKind::Path(_) => *paths += 1,
            _ => {}
        }
    }
    for rendered in [true, false] {
        let (mut s, instance, _) = in_perspective();
        box_with_solid(&mut s, rendered, false);
        let doc = &s.doc().unwrap().doc;
        let mut flat = doc.node(instance).unwrap().clone();
        flat.extras_mut().perspective = None;
        flat.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true });

        let payload = to_objects(&Clipboard::gather(doc, vec![flat]));

        let (mut images, mut paths) = (0, 0);
        assert_eq!(payload.nodes.len(), 1);
        assert_eq!(payload.nodes[0].requires, ["vectorcraft_effects"]);
        count(&payload.nodes[0], &mut images, &mut paths);
        assert_eq!((images, paths > 0), (usize::from(rendered), !rendered), "rendered {rendered}: {paths} paths");
    }
}

/// A PNG of noise, `side` pixels a side without see-through ones.
fn noise_png(side: u32) -> Vec<u8> {
    let mut noise = 1_u32;
    let pixels = image::RgbaImage::from_fn(side, side, |_, _| {
        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let [r, g, b, _] = noise.to_be_bytes();
        image::Rgba([r, g, b, 255])
    });
    let mut png = Vec::new();
    pixels.write_with_encoder(image::codecs::png::PngEncoder::new(&mut png)).unwrap();
    png
}

/// A group with a fill of its own that holds a 10 pt square and an image, 32 pixels a side without
/// see-through ones, for each of `boxes`, whose corners it is distorted to: its lower corners stand in
/// from the box by a tenth of the width.
fn group_with_distorted_images(boxes: &[Rect]) -> Clipboard {
    let blob = ImageBlob::png(noise_png(32));
    let key = blob.content_key();
    let mut members = vec![Arc::new(path(1, shapes::rectangle(Rect::new(40.0, 0.0, 50.0, 10.0)), vec![fill(Paint::solid(Color::BLACK))]))];
    for (id, b) in (2..).zip(boxes) {
        let image =
            ImageObject { key: key.clone(), width: 32, height: 32, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let mut n = Node::new(NodeId(id), NodeKind::Image(Box::new(image)));
        let inset = b.width() / 10.0;
        n.set_image_corners([Point::new(b.x0, b.y0), Point::new(b.x1, b.y0), Point::new(b.x1 - inset, b.y1), Point::new(b.x0 + inset, b.y1)])
            .unwrap();
        members.push(Arc::new(n));
    }
    let mut group = Node::group(NodeId(9000), members);
    group.appearance.items.push(fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6))));
    Clipboard { nodes: vec![group], images: [(key, blob)].into(), ..Clipboard::default() }
}

/// Distorted images paste as images of their own beside the paths of their group while each fits in
/// 4096 pixels a side at 2 pixels a point and together they have no more than 4096 by 4096 pixels.
/// Past either limit the group pastes as one image.
#[test]
fn distorted_images_too_large_to_draw_paste_as_one_image_of_their_group() {
    use crate::tests_persp_select::images_and_paths;

    let sized = |width: f64, height: f64| Rect::new(0.0, 0.0, width, height);
    for (what, boxes, own) in [
        ("4000 pixels wide", vec![sized(2000.0, 10.0)], true),
        ("4200 pixels wide", vec![sized(2100.0, 10.0)], false),
        ("two of 4000 by 200 pixels", vec![sized(2000.0, 100.0); 2], true),
        ("two of 4000 by 2200 pixels", vec![sized(2000.0, 1100.0); 2], false),
    ] {
        let (back, _) = round_trip(&group_with_distorted_images(&boxes));
        assert_eq!(back.nodes.len(), 1, "{what}");
        let (images, paths) = images_and_paths(&back.nodes[0]);
        assert_eq!((images, paths > 0), (if own { boxes.len() } else { 1 }, own), "{what}: {paths} paths");
        assert_images_show(&back, what);
    }
}

/// Distorted images paste separately when their unique files fit. One byte less makes the group
/// paste as one image.
#[test]
fn distorted_images_with_too_many_bytes_paste_as_one_image_of_their_group() {
    use crate::tests_persp_select::images_and_paths;

    let mut clip = group_with_distorted_images(&[Rect::new(0.0, 0.0, 100.0, 80.0); 2]);
    let group = &mut clip.nodes[0];
    let cover = path(4, shapes::rectangle(Rect::new(-1.0, -1.0, 101.0, 81.0)), vec![fill(Paint::solid(Color::BLACK))]);
    group.children_mut().unwrap().push(Arc::new(cover));
    group.appearance.items.clear();
    // The group fallback draws the images at a different size from their individual fallbacks.
    group.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"scaleH": 50, "scaleV": 50}), visible: true });
    let sizes: Vec<usize> = to_objects(&clip).assets.iter().map(|(_, asset)| asset.bytes.len()).collect();
    let [source, member, scaled] = sizes[..] else { panic!("three files: {sizes:?}") };
    let enough = source + member + scaled;
    for (limit, own) in [(enough, true), (enough - 1, false)] {
        let payload = super::to_objects_with_limit(&clip, limit).unwrap();
        let bytes = bundle::encode(&payload, &Limits::DEFAULT).unwrap();
        let (back, _) = from_objects(bundle::decode(&bytes, &Limits::DEFAULT).unwrap());
        assert_eq!(back.nodes.len(), 1);
        let (images, paths) = images_and_paths(&back.nodes[0]);
        assert_eq!((images, paths > 0), (if own { 2 } else { 1 }, own), "{limit} bytes: {paths} paths");
    }
}

/// A group fallback can reuse the distorted image files already written for its members.
#[test]
fn distorted_images_reuse_files_already_in_the_payload() {
    let clip = group_with_distorted_images(&[Rect::new(0.0, 0.0, 100.0, 80.0); 2]);
    let payload = to_objects(&clip);
    assert_eq!(payload.assets.len(), 2);
    let limit = payload.assets.iter().map(|(_, asset)| asset.bytes.len()).sum();
    let exact = super::to_objects_with_limit(&clip, limit).unwrap();
    assert_eq!(exact.nodes.len(), 1);
    assert!(matches!(exact.nodes[0].fallback, Some(Fallback::Nodes(_))));
}

/// The clipboard with `doc`, saved as a file and placed, and the folder of that file, which has to last
/// as long as the clipboard is read.
fn copy_placed_document(name: &str, doc: &vectorcraft_doc::Document) -> (crate::tests_links::Folder, Clipboard) {
    copy_document_placed_by(name, doc, crate::tests_links::place)
}

/// [`copy_placed_document`] with all the art of `doc`, not clipped to its artboard.
fn copy_document_placed_whole(name: &str, doc: &vectorcraft_doc::Document) -> (crate::tests_links::Folder, Clipboard) {
    copy_document_placed_by(name, doc, |s, file| {
        let placed = s.execute("file.place", &json!({"path": file, "at": [200, 150], "crop": "bounding"})).unwrap();
        assert_eq!(placed["linked"], true, "{placed}");
        NodeId(placed["ids"][0].as_u64().unwrap())
    })
}

/// [`copy_placed_document`] with the file placed by `place`.
fn copy_document_placed_by(
    name: &str,
    doc: &vectorcraft_doc::Document,
    place: impl FnOnce(&mut crate::Session, &str) -> NodeId,
) -> (crate::tests_links::Folder, Clipboard) {
    use crate::tests_links::{Folder, session, write};

    let dir = Folder::new(name);
    let file = dir.file(&format!("{name}.vectorcraft"));
    write(&file, &vectorcraft_format::save_file(doc));
    let mut s = session();
    let id = place(&mut s, &file);
    let doc = &s.doc().unwrap().doc;
    let clip = Clipboard::gather(doc, vec![doc.node(id).unwrap().clone()]);
    (dir, clip)
}

/// A copied placed file, `name`, of a square in the spot ink "Ink" of `color`, at half its tint.
fn placed_square_in_ink(name: &str, color: Color) -> (crate::tests_links::Folder, Clipboard) {
    let ink = Swatch { name: "Ink".into(), paint: Paint::solid(color), global: true, spot: true };
    let half = Paint::Solid { color: color.tinted(0.5), swatch: Some("Ink".into()), tint: 0.5 };
    let square = path(1, shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), vec![fill(half)]);
    copy_document_placed_whole(name, &Clipboard { nodes: vec![square], swatches: vec![ink], ..Clipboard::default() }.to_document())
}

/// The spot ink, the swatch's name and the tint of each solid fill in the paths that stand in for the
/// objects of `payload`.
fn fallback_inks(payload: &Payload) -> Vec<(Option<&str>, Option<&str>, Option<f64>)> {
    fn solids<'a>(n: &'a CoNode, out: &mut Vec<&'a Solid>) {
        match &n.kind {
            CoKind::Group(g) => g.children.iter().for_each(|c| solids(c, out)),
            CoKind::Path(p) => out.extend(p.fills.iter().filter_map(|f| if let CoPaint::Solid(s) = f { Some(s) } else { None })),
            _ => {}
        }
    }
    let mut found = vec![];
    for n in &payload.nodes {
        let Some(Fallback::Nodes(nodes)) = &n.fallback else { panic!("no paths: {:?}", n.fallback) };
        nodes.iter().for_each(|n| solids(n, &mut found));
    }
    let name = |s: &Solid| s.swatch.map(|id| payload.swatches[id.0 as usize].name.as_str());
    found.into_iter().map(|s| (s.colour.spot.as_deref(), name(s), s.tint)).collect()
}

/// A placed file's spot ink stays an ink in the paths that stand in for the file, at its tint, and a
/// paste of them brings the ink's swatch.
#[test]
fn a_placed_files_spot_ink_is_copied_with_its_art() {
    let (_dir, clip) = placed_square_in_ink("clipboard-placed-ink", Color::cmyk(0.0, 1.0, 0.0, 0.0));
    let payload = to_objects(&clip);
    // GUARDS: the paths had the tint's process color, without a swatch or an ink.
    assert_eq!(fallback_inks(&payload), [(Some("Ink"), Some("Ink"), Some(0.5))]);
    assert_eq!(payload.swatches.iter().map(|s| (s.name.as_str(), s.spot)).collect::<Vec<_>>(), [("Ink", true)]);

    let (back, _) = round_trip(&clip);
    let ink = back.swatches.iter().find(|s| s.name == "Ink").expect("the ink's swatch");
    assert!(ink.spot && ink.global, "{ink:?}");
    let mut links = vec![];
    back.nodes[0].walk(&mut |n| {
        if let Paint::Solid { swatch: Some(name), tint, .. } = n.appearance.fill_paint() {
            links.push((name, tint));
        }
    });
    assert_eq!(links, [("Ink".to_string(), 0.5)]);
}

/// Two placed files that define an ink alike share its swatch in a copy. The art of a file that defines
/// another ink by the same name is not linked to the first file's.
#[test]
fn placed_files_share_a_copied_swatch_only_for_the_same_ink() {
    let magenta = Color::cmyk(0.0, 1.0, 0.0, 0.0);
    for (what, other, shared) in [("same", magenta, true), ("other", Color::cmyk(1.0, 0.0, 0.0, 0.0), false)] {
        let (_first, mut clip) = placed_square_in_ink(&format!("clipboard-placed-ink-{what}-1"), magenta);
        let (_second, second) = placed_square_in_ink(&format!("clipboard-placed-ink-{what}-2"), other);
        clip.nodes.extend(second.nodes.into_iter().map(|n| Node { id: NodeId(9100), ..n }));
        clip.images.extend(second.images.iter().map(|(key, blob)| (key.clone(), blob.clone())));

        let payload = to_objects(&clip);
        let inks = fallback_inks(&payload);
        let [first, second] = inks[..] else { panic!("{what}: {inks:?}") };
        assert_eq!(first, (Some("Ink"), Some("Ink"), Some(0.5)), "{what}");
        assert_eq!((second.0 == Some("Ink"), second.1 == Some("Ink")), (shared, shared), "{what}: {second:?}");
        assert_eq!(payload.swatches.iter().filter(|s| s.name == "Ink").count(), 1, "{what}");
    }
}

/// What Object › Expand makes of a placed document counts against the room of the copy, also when it
/// leaves no symbol instance.
#[test]
fn a_placed_documents_expanded_symbol_art_uses_the_copy_budget() {
    let (_dir, clip) = copy_placed_document("clipboard-placed-symbol-budget", &doubling_symbols(0).to_document());
    let group = Node::group(NodeId(9001), vec![Arc::new(clip.nodes[0].clone())]);

    let mut writer = super::write::Writer::new(&clip, usize::MAX);
    assert!(matches!(writer.fallback(&group, 1.0), Some(Fallback::Nodes(_))));
    writer.symbols = super::budget::SymbolBudget::with_room(0);
    assert!(matches!(writer.fallback(&group, 1.0), Some(Fallback::Image { .. })));
}

/// Placed documents outside blends count against the limit on what Expand makes for the clipboard before
/// their art is copied.
#[test]
fn clipboard_expansion_charges_placed_copies_outside_blends() {
    use std::collections::HashSet;

    use crate::cmd::expand::{TOO_MANY_PLACED_OBJECTS, expand_placed_under};
    use crate::cmd::place::document::Passes;

    let mut source = Clipboard::default().to_document();
    let layer = source.layers[0].id;
    source.insert(Some(layer), 0, small_square(9010, 0.0)).unwrap();
    let (_dir, clip) = copy_document_placed_whole("clipboard-placed-copy-limit", &source);
    let mut doc = clip.to_document();
    let layer = doc.layers[0].id;
    let mut copy = (**doc.layers[0].children().unwrap().first().unwrap()).clone();
    let first = copy.id;
    copy.id = doc.alloc_id();
    let ids = [first, copy.id];
    doc.insert(Some(layer), 1, copy).unwrap();

    let mut left = 1;
    let error = expand_placed_under(&mut doc, &ids, &mut left, &mut HashSet::new(), &mut Passes::new(true)).unwrap_err();
    assert_eq!(error.to_string(), TOO_MANY_PLACED_OBJECTS);
    let placed = ids.iter().filter(|id| matches!(doc.node(**id).unwrap().kind, NodeKind::PlacedDocument(_))).count();
    assert_eq!(placed, 2, "neither is art yet");
}

/// 256 placed documents fill the room for PNGs. Each copy in a Repeater counts, and so does one in a
/// mask, in the art of a symbol or hidden in a group.
#[test]
fn placed_files_charge_png_work_through_containers() {
    use super::budget::{NoRoom, SymbolBudget};
    use vectorcraft_doc::{OpacityMask, RepeatSpec, Symbol};

    let (_dir, mut clip) = copy_placed_document("clipboard-placed-png-budget", &doubling_symbols(0).to_document());
    let placed = clip.nodes[0].clone();
    let mut hidden = placed.clone();
    hidden.visible = false;
    let group = Node::group(NodeId(9002), vec![Arc::new(hidden)]);
    let repeat = Node::new(NodeId(9003), NodeKind::Repeat(RepeatSpec::radial(vec![Arc::new(group.clone())], 3, Some(40.0))));
    let mut masked = Node::group(NodeId(9004), vec![]);
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(repeat.clone(), true)));
    clip.symbols.push(Symbol { name: "Placed art".into(), art: Arc::new(masked.clone()), dynamic: false });
    let instance = Node::new(NodeId(9005), NodeKind::SymbolInstance { symbol: "Placed art".into(), xf: Affine::IDENTITY });
    let doc = clip.to_document();
    for (node, fit) in [(placed, 256), (group, 256), (repeat, 85), (masked, 85), (instance, 85)] {
        let mut budget = SymbolBudget::default();
        for _ in 0..fit {
            assert_eq!(budget.fallback(&doc, &node, true, false), Ok(()), "{:?}", node.id);
        }
        assert_eq!(budget.fallback(&doc, &node, true, false), Err(NoRoom), "{:?}", node.id);
    }
}

/// A placed document's distorted image uses the document's own symbol in its opacity mask.
#[test]
fn a_placed_documents_distorted_image_pastes_with_its_own_symbol_in_the_mask() {
    use crate::tests_persp_select::images_and_paths;

    let mut source = group_with_distorted_images(&[Rect::new(0.0, 0.0, 100.0, 80.0)]);
    let group = source.nodes.pop().unwrap();
    let mut img = (**group.children().unwrap().last().unwrap()).clone();
    let mut doc = source.to_document();
    let art = path(20, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 80.0)), vec![fill(Paint::solid(Color::WHITE))]);
    doc.symbols.push(vectorcraft_doc::Symbol { name: "Mask art".into(), art: Arc::new(art), dynamic: false });
    let mask = Node::new(NodeId(21), NodeKind::SymbolInstance { symbol: "Mask art".into(), xf: Affine::IDENTITY });
    img.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
    img.id = doc.alloc_id();
    doc.insert(Some(doc.layers[0].id), 0, img).unwrap();
    let id = doc.alloc_id();
    let square = path(id.0, shapes::rectangle(Rect::new(0.0, 85.0, 10.0, 95.0)), vec![fill(Paint::solid(Color::BLACK))]);
    doc.insert(Some(doc.layers[0].id), 1, square).unwrap();
    let (_dir, mut clip) = copy_placed_document("clipboard-placed-distorted-image", &doc);

    let payload = to_objects(&clip);
    assert_eq!(payload.nodes.len(), 1);
    assert!(matches!(payload.nodes[0].fallback, Some(Fallback::Nodes(_))));
    let (back, _) = round_trip(&clip);
    assert_eq!(back.nodes.len(), 1);
    let (images, paths) = images_and_paths(&back.nodes[0]);
    assert_eq!(images, 1);
    assert!(paths > 0);
    assert_images_show(&back, "a placed image masked by its document's symbol");

    let placed = clip.nodes.pop().unwrap();
    clip.symbols.push(vectorcraft_doc::Symbol { name: "Placed art".into(), art: Arc::new(placed), dynamic: false });
    let instance = Node::new(NodeId(9001), NodeKind::SymbolInstance { symbol: "Placed art".into(), xf: Affine::IDENTITY });
    let square = path(9002, shapes::rectangle(Rect::new(130.0, 0.0, 140.0, 10.0)), vec![]);
    clip.nodes.push(painted_group(9003, fill(Paint::solid(Color::BLACK)), vec![instance, square]));

    let payload = to_objects(&clip);
    assert_eq!(payload.nodes.len(), 1);
    assert!(matches!(payload.nodes[0].fallback, Some(Fallback::Nodes(_))));
    let (back, _) = round_trip(&clip);
    assert_eq!(back.nodes.len(), 1);
    let (images, paths) = images_and_paths(&back.nodes[0]);
    assert_eq!(images, 1);
    assert!(paths >= 2);
    assert_images_show(&back, "a placed image in symbol art masked by its document's symbol");
}

/// When placement drops an inline graphic, the projected outlines cannot serve as a vector fallback.
#[test]
fn incomplete_projected_type_is_rejected_as_a_vector_fallback() {
    let (mut s, _, text) = in_perspective();
    s.execute("text.insertInline", &json!({"id": text.0, "at": 5, "symbol": "Box"})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let n = doc.node(text).unwrap();
    assert!(super::write::on_plane(doc, n).is_some());
    let mut left = 0;
    let refused = vectorcraft_doc::live::with_placement_work(&mut left, || {
        assert!(super::write::on_plane(doc, n).is_none(), "the projected letters are an incomplete fallback");
        ((), 0)
    });
    assert!(refused.is_none(), "the placement limit was reached");
}

/// Type on a perspective plane with an inline graphic of a symbol that holds an instance of itself
/// copies without writing that instance's art again and again.
#[test]
fn projected_type_with_a_graphic_that_shows_itself_copies() {
    let (mut s, _, text) = in_perspective();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    d.symbols.push(vectorcraft_doc::Symbol { name: "Loop".into(), art: Arc::new(square.clone()), dynamic: false });
    s.execute("text.insertInline", &json!({"id": text.0, "at": 5, "symbol": "Loop"})).unwrap();
    // Edits refuse a symbol that holds itself (too deep to draw), so the document is given one
    // directly, as an opened file can.
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let itself = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Loop".into(), xf: Affine::translate((12.0, 0.0)) });
    let art = Arc::new(Node::group(d.alloc_id(), vec![Arc::new(square), Arc::new(itself)]));
    let loop_symbol = d.symbols.iter_mut().find(|sym| sym.name == "Loop").unwrap();
    loop_symbol.art = art;
    d.resolve_inline_art();
    let (back, _) = round_trip(&Clipboard::copy(s.doc().unwrap(), &[text], false));
    assert_eq!(back.nodes.len(), 1);
}

/// Type and a symbol instance on a perspective plane with an effect of their own paste as a picture
/// of them drawn on the plane, which Object › Expand would outline off it.
#[test]
fn objects_in_perspective_with_effects_copy_as_drawn_on_their_plane() {
    let (mut s, instance, text) = in_perspective();
    for id in [instance, text] {
        s.execute("effect.apply", &json!({"ids": [id.0], "effect": "path.offsetPath", "params": {"offset": 2.0}, "item": null})).unwrap();
        let st = s.doc().unwrap();
        let want = vectorcraft_render::drawn_bounds(&st.doc, st.doc.node(id).unwrap()).unwrap();
        let (back, report) = round_trip(&Clipboard::copy(st, &[id], false));
        assert!(report.dropped().contains(&Feature::Other("vectorcraft_effects".into())), "{:?}", report.dropped());
        assert_eq!(back.nodes.len(), 1);
        assert!(matches!(back.nodes[0].kind, NodeKind::Image(_)), "{:?}", back.nodes[0].kind);
        // The picture covers whole pixels at two a point.
        assert_bounds_near(back.nodes[0].geometric_bounds().unwrap(), want, 0.5);
    }
}

/// Type on a perspective plane that clips a group, alone or in a group that is the clipping path,
/// clips to its flat outlines, as the canvas draws the clip.
#[test]
fn type_in_perspective_that_clips_copies_flat() {
    let (mut s, _, text) = in_perspective();
    let art = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 900, "height": 900})).unwrap()["id"].as_u64().unwrap();
    let doc = &s.doc().unwrap().doc;
    let text = doc.node(text).unwrap();
    let art = doc.node(NodeId(art)).unwrap();
    assert!(text.projection().is_some());
    let mut flat = text.clone();
    flat.extras_mut().perspective = None;
    let flat_box = crate::cmd::flatten::outlined_text(doc, &flat, true).unwrap().geometric_bounds().unwrap();

    for grouped in [false, true] {
        let mask = if grouped {
            let mut mask = Node::group(NodeId(art.id.0 + 1), vec![Arc::new(text.clone())]);
            mask.set_clipping_path(true);
            mask
        } else {
            let mut mask = text.clone();
            crate::cmd::object::as_clipping_path(&mut mask).unwrap();
            mask
        };
        let mut group = Node::group(NodeId(art.id.0 + 2), vec![Arc::new(mask), Arc::new(art.clone())]);
        if let NodeKind::Group { clip, .. } = &mut group.kind {
            *clip = true;
        }
        let (back, report) = round_trip(&Clipboard::gather(doc, vec![group]));
        assert_eq!(back.nodes.len(), 1);
        let mask = back.nodes[0].clipping_path().expect("a clip group");
        // The type in the clipping path is written without its perspective.
        assert!(!report.dropped().contains(&Feature::Other("vectorcraft_perspective".into())), "grouped {grouped}: {:?}", report.dropped());
        if grouped {
            assert!(matches!(&mask.kind, NodeKind::Group { children, clip: false } if children.len() == 1), "{:?}", mask.kind);
        }
        let (outline, _) = vectorcraft_render::effects::clip_outline(mask).unwrap();
        assert_bounds_near(craft_geom::kurbo::Shape::bounding_box(&outline), flat_box, 1e-6);
    }
}

/// Written with the format's core kinds only, as the members of a fallback are, type on a
/// perspective plane is its outlines drawn on the plane.
#[test]
fn type_in_perspective_in_core_kinds_is_drawn_on_its_plane() {
    let (s, _, text) = in_perspective();
    let want = drawn_on_plane(&s, text);
    let clip = Clipboard::copy(s.doc().unwrap(), &[text], false);
    let resources = Clipboard { nodes: vec![], ..clip.clone() };
    let mut w = super::write::Writer::new(&resources, usize::MAX);
    let mut lost = vec![];
    let node = w.node(&clip.nodes[0], false, super::write::Mode::Core, &mut lost).unwrap();
    assert!(lost.is_empty(), "{lost:?}");
    let mut payload = w.payload().unwrap();
    payload.nodes = vec![node];
    let bytes = bundle::encode(&payload, &Limits::DEFAULT).unwrap();
    let (back, _) = from_objects(bundle::decode(&bytes, &Limits::DEFAULT).unwrap());
    let mut texts = 0;
    back.nodes[0].walk(&mut |c| texts += usize::from(matches!(c.kind, NodeKind::Text(_))));
    assert_eq!(texts, 0);
    assert_bounds_near(back.nodes[0].geometric_bounds().unwrap(), want, 1e-6);
}

/// Written with the format's core kinds only, flat type holds the art of its inline graphics, except
/// in a clipping path, where they are no part of the region.
#[test]
fn type_in_core_kinds_holds_its_inline_graphics() {
    let (mut s, _, _) = in_perspective();
    let text = NodeId(s.execute("text.create", &json!({"x": 40, "y": 100, "text": "HI", "size": 48})).unwrap()["id"].as_u64().unwrap());
    let paths = |s: &crate::Session, clipping: bool| {
        let clip = Clipboard::copy(s.doc().unwrap(), &[text], false);
        let resources = Clipboard { nodes: vec![], ..clip.clone() };
        let mut w = super::write::Writer::new(&resources, usize::MAX);
        w.clipping = clipping;
        let mut lost = vec![];
        let node = w.node(&clip.nodes[0], false, super::write::Mode::Core, &mut lost).unwrap();
        let mut payload = w.payload().unwrap();
        payload.nodes = vec![node];
        let bytes = bundle::encode(&payload, &Limits::DEFAULT).unwrap();
        let (back, _) = from_objects(bundle::decode(&bytes, &Limits::DEFAULT).unwrap());
        let mut paths = 0;
        back.nodes[0].walk(&mut |c| paths += usize::from(matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })));
        paths
    };
    let letters = paths(&s, false);
    s.execute("text.insertInline", &json!({"id": text.0, "at": 2, "symbol": "Box"})).unwrap();
    assert_eq!((paths(&s, false), paths(&s, true)), (letters + 1, letters));
}

/// Written with the format's core kinds only, flat type holds the image of an inline graphic's member
/// in Rendered mode, also when the type has an Offset Path of its own, and the shaded faces without
/// Rendered mode and in a group with Offset Path.
#[test]
fn type_in_core_kinds_holds_the_image_of_a_rendered_member() {
    use crate::tests_persp_select::images_and_paths;

    for (what, rendered, offset_group, offset_type, image) in [
        ("rendered", true, false, false, true),
        ("rendered in offset type", true, false, true, true),
        ("shaded", false, false, false, false),
        ("rendered in an offset group", true, true, false, false),
    ] {
        let (mut s, _, _) = in_perspective();
        let text = NodeId(s.execute("text.create", &json!({"x": 40, "y": 100, "text": "HI", "size": 48})).unwrap()["id"].as_u64().unwrap());
        let written = |s: &crate::Session| {
            let mut clip = Clipboard::copy(s.doc().unwrap(), &[text], false);
            let mut n = clip.nodes.remove(0);
            if offset_type {
                n.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 2}), visible: true });
            }
            let mut w = super::write::Writer::new(&clip, usize::MAX);
            let node = w.node(&n, false, super::write::Mode::Core, &mut vec![]).unwrap();
            let mut payload = w.payload().unwrap();
            payload.nodes = vec![node];
            let bytes = bundle::encode(&payload, &Limits::DEFAULT).unwrap();
            from_objects(bundle::decode(&bytes, &Limits::DEFAULT).unwrap()).0
        };
        let (_, letters) = images_and_paths(&written(&s).nodes[0]);
        s.execute("text.insertInline", &json!({"id": text.0, "at": 2, "symbol": "Box"})).unwrap();
        box_with_solid(&mut s, rendered, offset_group);

        let back = written(&s);

        let (images, paths) = images_and_paths(&back.nodes[0]);
        assert_eq!((images, paths > letters), (usize::from(image), !image), "{what}: {paths} paths, {letters} of letters");
        assert_images_show(&back, what);
    }
}

/// The art of the inline graphics of flat type written with core kinds counts before it is made.
/// Without room for all of it only the letters are written, and the type is reported as incomplete.
#[test]
fn inline_graphics_in_core_kinds_count_before_their_art_is_made() {
    use super::budget::SymbolBudget;
    use super::write::{Mode, Writer, needs};

    let mut text = TextObject::point(Point::new(0.0, 40.0), "A", CharStyle::default());
    text.runs.push(TextRun::inline(vectorcraft_doc::InlineArt::new("S3"), CharStyle::default()));
    let text = Node::new(NodeId(9003), NodeKind::Text(Box::new(text)));
    let clip = Clipboard { nodes: vec![], ..doubling_symbols(3) };
    // The graphic shows a group that holds the art of "S3", as an instance does.
    for (room, want, left) in [(S3_OBJECTS, vec![], 0), (S3_OBJECTS - 1, vec![needs::INLINE_ART], S3_OBJECTS - 1)] {
        let mut w = Writer::new(&clip, usize::MAX);
        w.symbols = SymbolBudget::with_room(room);
        let mut lost = vec![];
        assert!(w.node(&text, false, Mode::Core, &mut lost).is_some());
        assert_eq!((lost, w.symbols.left()), (want, left), "room for {room} objects");
    }
}

/// The copies that a Transform effect in an inline graphic makes count against the room of the copy with
/// the art of each type object, on a perspective plane and off it. Art that does not fit is dropped and
/// takes no room.
#[test]
fn copies_made_by_effects_in_inline_graphics_count_against_one_budget() {
    use super::budget::SymbolBudget;
    use super::write::{Mode, Writer, needs};

    const COPIES: u64 = 20;
    let (mut s, _, text) = in_perspective();
    s.execute("text.insertInline", &json!({"id": text.0, "at": 5, "symbol": "Box"})).unwrap();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let square = path(d.alloc_id().0, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), vec![fill(Paint::solid(Color::BLACK))]);
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(square)]);
    group.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 3, "copies": COPIES}), visible: true });
    d.symbols.iter_mut().find(|sym| sym.name == "Box").unwrap().art = Arc::new(group);
    d.resolve_inline_art();
    let clip = Clipboard::copy(s.doc().unwrap(), &[text], false);
    let on_plane = clip.nodes[0].clone();
    let mut flat = on_plane.clone();
    flat.extras_mut().perspective = None;

    for (what, n) in [("on a plane", on_plane), ("flat", flat)] {
        // Whether the type is made with its graphic.
        let made = |w: &mut Writer<'_>| {
            if n.projection().is_some() {
                return w.on_plane(&n).is_some();
            }
            let mut lost = vec![];
            assert!(w.node(&n, false, Mode::Core, &mut lost).is_some(), "{what}");
            !lost.contains(&needs::INLINE_ART)
        };
        let mut w = Writer::new(&clip, usize::MAX);
        let room = w.symbols.left();
        assert!(made(&mut w), "{what}");
        let each = room - w.symbols.left();
        assert!(each > COPIES, "{what}: {each} objects counted for {COPIES} copies");

        let mut w = Writer::new(&clip, usize::MAX);
        w.symbols = SymbolBudget::with_room(3 * each - 1);
        assert_eq!([made(&mut w), made(&mut w), made(&mut w)], [true, true, false], "{what}");
        assert_eq!(w.symbols.left(), each - 1, "{what}");
    }
}

/// `clip_path` clipping `art`, in a group `id`.
fn clip_group(id: u64, clip_path: Node, art: Node) -> Node {
    let mut group = Node::group(NodeId(id), vec![Arc::new(clip_path), Arc::new(art)]);
    if let NodeKind::Group { clip, .. } = &mut group.kind {
        *clip = true;
    }
    group
}

/// `n` made a clipping path, then given a live effect.
fn clipping_with_effect(mut n: Node, effect: &str, params: serde_json::Value) -> Node {
    crate::cmd::object::as_clipping_path(&mut n).unwrap();
    n.appearance.effects.push(Effect { id: effect.into(), params, visible: true });
    n
}

/// Filled art from (0, 0) to (900, 900).
fn large_square(id: u64) -> Node {
    path(id, shapes::rectangle(Rect::new(0.0, 0.0, 900.0, 900.0)), vec![fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6)))])
}

/// The bounds and the area of the region clip group `group`, with one clipped object, clips to.
fn clip_region(group: &Node) -> (Rect, f64) {
    use craft_geom::kurbo::Shape;
    let mask = group.clipping_path().expect("a clip group");
    assert_eq!(group.children().unwrap().len(), 2);
    vectorcraft_render::effects::clip_outline(mask).map_or((Rect::ZERO, 0.0), |(outline, _)| (outline.bounding_box(), outline.area().abs()))
}

/// Is `p` in the region clip group `group` clips to?
fn clips_at(group: &Node, p: Point) -> bool {
    use craft_geom::kurbo::Shape;
    vectorcraft_render::effects::clip_outline(group.clipping_path().unwrap()).is_some_and(|(outline, rule)| match rule {
        FillRule::NonZero => outline.winding(p) != 0,
        FillRule::EvenOdd => outline.winding(p) % 2 != 0,
    })
}

/// The region `got` of case `name` has the bounds and the area of `want`.
fn assert_region_near(name: &str, got: (Rect, f64), want: (Rect, f64)) {
    let bounds = (got.0.origin() - want.0.origin()).hypot().max((got.0.size().to_vec2() - want.0.size().to_vec2()).hypot());
    assert!(bounds < 1e-6 && (got.1 - want.1).abs() < 1e-3, "{name}: {got:?}, expected {want:?}");
}

/// A clipping path with an effect pastes clipping to the region the canvas clips to: a geometry
/// effect reshapes it, on its own, in a group or compound path that is the clipping path, or on that
/// group, and a shadow adds nothing to it.
#[test]
fn a_clipping_path_with_an_effect_pastes_as_the_region_it_clips_to() {
    let mut t = TextObject::point(Point::ZERO, "HELLO", styled(48.0, Color::gray(1.0)));
    // Rotated, so the fallback is placed by more than a move.
    t.xf = Affine::translate((200.0, 400.0)) * Affine::rotate(0.4);
    let text = text_node(1, t);
    let square = path(1, shapes::rectangle(Rect::new(100.0, 300.0, 190.0, 390.0)), vec![fill(Paint::solid(Color::gray(1.0)))]);
    let hole = path(2, shapes::rectangle(Rect::new(120.0, 320.0, 150.0, 350.0)), vec![]);
    let apart = path(2, shapes::rectangle(Rect::new(500.0, 500.0, 550.0, 550.0)), vec![]);
    let offset = |n: &Node| clipping_with_effect(n.clone(), "path.offsetPath", json!({ "offset": 2.0 }));
    let shadow = |n: &Node| clipping_with_effect(n.clone(), "stylize.dropShadow", json!({}));
    let mask = |kind| {
        let mut mask = Node::new(NodeId(3), kind);
        mask.set_clipping_path(true);
        mask
    };
    let grouped = |n: Node| mask(NodeKind::Group { children: vec![Arc::new(n), Arc::new(apart.clone())], clip: false });
    let compound = |n: Node| mask(NodeKind::Compound { children: vec![Arc::new(n), Arc::new(hole.clone())], rule: FillRule::EvenOdd });
    let mut group_offset = grouped(text.clone());
    group_offset.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({ "offset": 2.0 }), visible: true });
    for (name, mask) in [
        ("type, offset", offset(&text)),
        ("type, shadow", shadow(&text)),
        ("type in a group, offset", grouped(offset(&text))),
        ("type in a group, shadow", grouped(shadow(&text))),
        ("group of type, offset", group_offset),
        ("path, offset", offset(&square)),
        ("path, shadow", shadow(&square)),
        ("path in a compound path, offset", compound(offset(&square))),
        ("compound path, shadow", shadow(&compound(square.clone()))),
    ] {
        let group = clip_group(4, mask, large_square(5));
        let want = clip_region(&group);
        assert!(want.1 > 0.0, "{name}: {want:?}");
        let (back, report) = round_trip(&Clipboard { nodes: vec![group.clone()], ..Clipboard::default() });
        assert!(report.dropped().contains(&Feature::Other("vectorcraft_effects".into())), "{name}: {:?}", report.dropped());
        assert_eq!(back.nodes.len(), 1);
        assert_region_near(name, clip_region(&back.nodes[0]), want);
        // The hole of a compound path stays a hole.
        let in_hole = Point::new(135.0, 335.0);
        assert_eq!(clips_at(&back.nodes[0], in_hole), clips_at(&group, in_hole), "{name}");
    }
}

/// A compound shape that is a clipping path pastes as the area its members make, also in the fallback
/// of another object, which the core then carries.
#[test]
fn a_compound_shape_clips_to_its_area() {
    let square = path(1, shapes::rectangle(Rect::new(100.0, 300.0, 190.0, 390.0)), vec![]);
    let mut hole = path(2, shapes::rectangle(Rect::new(120.0, 320.0, 150.0, 350.0)), vec![]);
    hole.extras_mut().shape_mode = vectorcraft_doc::ShapeMode::Subtract;
    let mut shape = Node::group(NodeId(3), vec![Arc::new(square), Arc::new(hole)]);
    shape.extras_mut().compound_shape = true;
    let group = clip_group(4, shape, large_square(5));
    let clip = Clipboard { nodes: vec![group.clone()], ..Clipboard::default() };

    let (back, _) = round_trip(&clip);
    assert_eq!(back.nodes.len(), 1);
    assert_region_near("compound shape", clip_region(&back.nodes[0]), (Rect::new(100.0, 300.0, 190.0, 390.0), 7200.0));
    assert!(!clips_at(&back.nodes[0], Point::new(135.0, 335.0)));

    let mut lost = vec![];
    super::write::Writer::new(&clip, usize::MAX).node(&group, false, super::write::Mode::Core, &mut lost).unwrap();
    assert!(lost.is_empty(), "{lost:?}");
}

/// A clipping path with an effect that clips to nothing keeps hiding the art when it is pasted.
#[test]
fn a_clipping_path_with_an_effect_that_clips_to_nothing_pastes_hiding_the_art() {
    let mut s = crate::Session::new();
    s.execute("file.new", &json!({"width": 900, "height": 900})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 300, "width": 90, "height": 90})).unwrap();
    s.execute("symbol.new", &json!({"name": "Box"})).unwrap();
    let id = s.execute("symbol.place", &json!({"name": "Box", "x": 300, "y": 300})).unwrap()["id"].as_u64().unwrap();
    let doc = &s.doc().unwrap().doc;
    // Symbol instances have no outline to clip to.
    let mut instance = doc.node(NodeId(id)).unwrap().clone();
    instance.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({ "offset": 2.0 }), visible: true });
    instance.set_clipping_path(true);
    assert!(vectorcraft_render::effects::clip_outline(&instance).is_none());
    let (back, _) = round_trip(&Clipboard::gather(doc, vec![clip_group(id + 1, instance, large_square(id + 2))]));
    assert_eq!(back.nodes.len(), 1);
    let (region, area) = clip_region(&back.nodes[0]);
    assert_eq!(area, 0.0, "{region:?}");
}

/// The art in a clip group that is itself the clipping path of another keeps the look of its own
/// fallback: only that clip group's clipping path is written as the region it clips to.
#[test]
fn the_art_of_a_nested_clip_group_keeps_its_fallback() {
    let inner_path = clipping_with_effect(
        path(1, shapes::rectangle(Rect::new(100.0, 300.0, 190.0, 390.0)), vec![fill(Paint::solid(Color::gray(1.0)))]),
        "path.offsetPath",
        json!({ "offset": 2.0 }),
    );
    let mut art = large_square(2);
    art.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({ "offset": 2.0 }), visible: true });
    let mut mask = clip_group(3, inner_path, art);
    mask.set_clipping_path(true);
    let group = clip_group(4, mask, large_square(5));
    let want = clip_region(&group);
    let (back, _) = round_trip(&Clipboard { nodes: vec![group], ..Clipboard::default() });
    assert_region_near("nested clip group", clip_region(&back.nodes[0]), want);
    let mask = back.nodes[0].clipping_path().unwrap();
    let (_, mut clipped) = vectorcraft_doc::split_clipping_path(mask.children().unwrap()).unwrap();
    let mut painted = 0;
    clipped.next().unwrap().walk(&mut |c| painted += usize::from(c.appearance.items.iter().any(|i| !i.paint().is_none())));
    assert!(painted > 0, "the clipped art lost its paint: {mask:?}");
}

/// A document whose 3 pt. Round brush has a `size` pt nib for each point of stroke weight, and a
/// black stroke `weight` pt wide drawn with it.
fn nib(size: f64, weight: f64) -> (vectorcraft_doc::Document, AppearanceItem) {
    let mut doc = vectorcraft_doc::Document::new(900.0, 900.0);
    let mut lib = vectorcraft_brush::library(&doc);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
        panic!("the 3 pt. Round brush")
    };
    c.size = size;
    vectorcraft_brush::store(&mut doc, &lib);
    let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), weight);
    stroke.brush = Some("3 pt. Round".into());
    (doc, AppearanceItem::Stroke(stroke))
}

/// `n` with an opacity mask that shows all of it. Neither the format nor Object › Expand carries
/// opacity masks as objects, so the fallback of `n` is a picture.
fn masked(mut n: Node) -> Node {
    let white = path(90, shapes::rectangle(Rect::new(0.0, 0.0, 900.0, 900.0)), vec![fill(Paint::solid(Color::WHITE))]);
    n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(white, true)));
    n
}

/// Masked art clipped by the square from (340, 340) to (360, 360), whose outline is painted with
/// `stroke`.
fn clipped_by_stroked_square(stroke: AppearanceItem) -> Node {
    let mut square = path(1, shapes::rectangle(Rect::new(340.0, 340.0, 360.0, 360.0)), vec![stroke]);
    square.set_clipping_path(true);
    let art = path(2, shapes::rectangle(Rect::new(300.0, 300.0, 400.0, 400.0)), vec![fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6)))]);
    clip_group(3, square, masked(art))
}

/// What `n` of `doc` pastes as in another app: the box of the picture, and of the pixels painted in it.
fn pasted_picture(name: &str, doc: &vectorcraft_doc::Document, n: Node) -> (Rect, Rect) {
    let (back, _) = round_trip(&Clipboard::gather(doc, vec![n]));
    assert_eq!(back.nodes.len(), 1, "{name}");
    let NodeKind::Image(img) = &back.nodes[0].kind else { panic!("{name}: {:?}", back.nodes[0].kind) };
    let pixels = image::load_from_memory(&back.images[&img.key].bytes).unwrap().to_rgba8();
    let painted = pixels
        .enumerate_pixels()
        .filter(|(_, _, p)| p.0[3] > 0)
        .map(|(x, y, _)| Rect::new(f64::from(x), f64::from(y), f64::from(x) + 1.0, f64::from(y) + 1.0))
        .reduce(|a, b| a.union(b))
        .unwrap_or_else(|| panic!("{name}: an empty picture"));
    (back.nodes[0].geometric_bounds().unwrap(), img.xf.transform_rect_bbox(painted))
}

/// The picture an object pastes as holds its brush art where a geometry effect moves the brushed
/// path and where a clipping path is brushed, and shows it where it was.
#[test]
fn the_picture_an_object_pastes_as_holds_its_brush_art() {
    // A 20 pt nib paints 10 pt past the path on each side.
    let (doc, stroke) = nib(20.0, 1.0);
    let mut moved = path(1, line((350.0, 340.0), (350.0, 360.0)), vec![stroke.clone()]);
    moved.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({ "moveH": 100 }), visible: true });
    for (name, n, want) in [
        ("a path moved by an effect", masked(moved), Rect::new(440.0, 330.0, 460.0, 370.0)),
        ("a clipping path", clipped_by_stroked_square(stroke), Rect::new(330.0, 330.0, 370.0, 370.0)),
    ] {
        let (_, painted) = pasted_picture(name, &doc, n);
        let off = [painted.x0 - want.x0, painted.y0 - want.y0, painted.x1 - want.x1, painted.y1 - want.y1];
        assert!(off.iter().fold(0.0, |a: f64, d| a.max(d.abs())) < 1.0, "{name}: {painted:?} painted, {want:?} expected");
    }
}

/// The picture of a warped image includes the clipping path's brush art whether the path is below
/// or above the image. If more art sits above the path, the lowest clipped object is still the image.
#[test]
fn the_picture_of_a_distorted_image_holds_the_brush_art_of_its_clip() {
    let (mut doc, stroke) = nib(20.0, 1.0);
    let clip = group_with_distorted_images(&[Rect::new(280.0, 280.0, 420.0, 420.0)]);
    doc.images = clip.images;
    let image = clip.nodes[0].children().unwrap().last().unwrap().clone();
    let mut piece = clipped_by_stroked_square(stroke);
    piece.extras_mut().warp_piece = true;
    piece.children_mut().unwrap()[1] = image;
    let mut opened = piece.clone();
    opened.children_mut().unwrap().reverse();
    let mut opened_with_more_art = opened.clone();
    opened_with_more_art.children_mut().unwrap().push(Arc::new(large_square(5)));
    for (name, piece) in [("path below", piece), ("path above", opened), ("path between the image and more art", opened_with_more_art)] {
        let warped = Node::group(NodeId(4), vec![Arc::new(piece)]);
        let clip = Clipboard::gather(&doc, vec![warped.clone()]);

        let mut writer = super::write::Writer::new(&clip, usize::MAX);
        let mut art = [warped];
        assert_eq!(writer.draw_distorted_images(&mut art, 1.0, None), Some(()), "{name}");
        assert!(matches!(art[0].kind, NodeKind::Image(_)), "{name}: {:?}", art[0].kind);
        // A 20 pt nib paints 10 pt past the square, whose sides the 1 pt stroke covers half a point past.
        let bounds = art[0].geometric_bounds().unwrap();
        assert!(bounds.inflate(0.5, 0.5).contains_rect(Rect::new(330.0, 330.0, 370.0, 370.0)), "{name}: {bounds:?}");
    }
}

/// A group in which a piece of a warped image clips nothing keeps its members: only the distorted image
/// in it becomes an image.
#[test]
fn a_warped_image_with_a_piece_that_clips_nothing_stays_a_group() {
    let clip = group_with_distorted_images(&[Rect::new(280.0, 280.0, 420.0, 420.0)]);
    let image = clip.nodes[0].children().unwrap().last().unwrap().clone();
    let outline = |id| {
        let mut n = path(id, shapes::rectangle(Rect::new(300.0, 300.0, 400.0, 400.0)), vec![]);
        n.set_clipping_path(true);
        n
    };
    let mut whole = clip_group(11, outline(10), (*image).clone());
    whole.extras_mut().warp_piece = true;
    for (name, members) in [("only a clipping path", vec![Arc::new(outline(12))]), ("empty", vec![])] {
        let mut bare = Node::new(NodeId(13), NodeKind::Group { children: members, clip: true });
        bare.extras_mut().warp_piece = true;
        let group = Node::group(NodeId(14), vec![Arc::new(whole.clone()), Arc::new(bare)]);
        let clip = Clipboard { nodes: vec![group.clone()], ..clip.clone() };

        let mut writer = super::write::Writer::new(&clip, usize::MAX);
        let mut art = [group];
        assert_eq!(writer.draw_distorted_images(&mut art, 1.0, None), Some(()), "{name}");
        let pieces = art[0].children().unwrap_or_else(|| panic!("{name}: {:?}", art[0].kind));
        assert_eq!(pieces.iter().map(|c| c.id).collect::<Vec<_>>(), [NodeId(11), NodeId(13)], "{name}");
        let drawn = &pieces[0].children().unwrap()[1];
        assert!(matches!(drawn.kind, NodeKind::Image(_)) && !drawn.is_distorted_image(), "{name}: {:?}", drawn.kind);
    }
}

/// The pieces that draw a distorted image become one image, with the path of its corners below them or
/// above them.
#[test]
fn the_pieces_of_a_distorted_image_become_one_image_in_either_clip_order() {
    let clip = group_with_distorted_images(&[Rect::new(280.0, 280.0, 420.0, 420.0)]);
    let image = clip.nodes[0].children().unwrap().last().unwrap().clone();
    let cut = vectorcraft_doc::image_quad::distorted_art(&image).unwrap();
    let mut opened = cut.clone();
    opened.children_mut().unwrap().reverse();
    for (name, cut) in [("path below", cut), ("path above", opened)] {
        let clip = Clipboard { nodes: vec![cut.clone()], ..clip.clone() };
        let mut writer = super::write::Writer::new(&clip, usize::MAX);
        let mut art = [cut];
        assert_eq!(writer.draw_distorted_images(&mut art, 1.0, None), Some(()), "{name}");
        assert!(matches!(art[0].kind, NodeKind::Image(_)), "{name}: {:?}", art[0].kind);
    }
}

/// A picture holds all of the brush art of an object, however far that reaches past its strokes. When it
/// is too large for a picture of all of it, the copy goes without this format instead of with a picture
/// that leaves art out.
#[test]
fn an_object_with_brush_art_too_large_for_a_picture_leaves_the_format_out() {
    // 12,960 pt wide.
    let (doc, stroke) = nib(1296.0, 10.0);
    let (picture, _) = pasted_picture("a large nib", &doc, clipped_by_stroked_square(stroke));
    assert!(picture.width() > 12_000.0 && picture.height() > 12_000.0, "{picture:?}");
    // 518,400 pt wide, which the smallest scale brings to more than 4096 pixels.
    let (doc, stroke) = nib(1296.0, 400.0);
    let clip = Clipboard::gather(&doc, vec![clipped_by_stroked_square(stroke)]);
    assert_eq!(clip.objects_bundle_or_note(usize::MAX).err().as_deref(), Some(super::NO_FALLBACK_FOR_OBJECTS));
}

/// A path whose brush draws its art far to one side copies with a picture that reaches the art, and
/// without this format when that is too far for a picture.
#[test]
fn a_path_with_brush_art_far_away_copies_with_that_art_or_not_at_all() {
    // The brush places its art once, ten times the art's height from the path.
    let brushed = |height: f64| {
        let mut multiply = FillLayer::new(Paint::solid(Color::BLACK));
        multiply.blend = BlendMode::Multiply;
        let art = path(5, shapes::rectangle(Rect::new(0.0, 0.0, 1000.0, height)), vec![AppearanceItem::Fill(multiply)]);
        let scatter = vectorcraft_brush::Scatter { art, spacing: (10.0, 10.0), scatter: (1000.0, 1000.0), ..Default::default() };
        let mut doc = vectorcraft_doc::Document::new(900.0, 900.0);
        vectorcraft_brush::append(&mut doc, &[vectorcraft_brush::Brush { name: "Far".into(), kind: vectorcraft_brush::BrushKind::Scatter(scatter) }]);
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        stroke.brush = Some("Far".into());
        (doc, path(1, line((0.0, 0.0), (100.0, 0.0)), vec![AppearanceItem::Stroke(stroke)]))
    };
    let (doc, n) = brushed(10_000.0);
    let (picture, _) = pasted_picture("within reach", &doc, n);
    assert!(picture.y0.abs().max(picture.y1.abs()) > 104_000.0, "{picture:?}");
    let (doc, n) = brushed(100_000.0);
    assert!(super::to_objects_with_limit(&Clipboard::gather(&doc, vec![n]), usize::MAX).is_none());
}

/// An image's `file:` link reads as RFC 8089 spells it: any letter case in the scheme and
/// `localhost`, the one-slash form, the fragment left out.
#[cfg(not(windows))]
#[test]
fn a_file_link_names_its_local_path() {
    use super::read::file_path;
    assert_eq!(file_path("file:///home/a/b%20c.png").as_deref(), Some("/home/a/b c.png"));
    assert_eq!(file_path("FILE://LocalHost/x.png").as_deref(), Some("/x.png"));
    assert_eq!(file_path("file:/x.png").as_deref(), Some("/x.png"));
    assert_eq!(file_path("file:///a.png#page=2").as_deref(), Some("/a.png"));
    // The link Copy writes reads back as the path it came from.
    assert_eq!(file_path("file:///a%252Fb.png").as_deref(), Some("/a%2Fb.png"));
    let path = "/home/a/my #1 50%?.png";
    assert_eq!(file_path(&super::write::file_uri(path)).as_deref(), Some(path));
}

/// Windows drive and share paths survive pasting on any platform, in either URI spelling, with
/// either separator, and as Copy writes them, a verbatim path in its plain form.
#[test]
fn a_file_link_keeps_a_windows_path_on_every_platform() {
    use super::read::file_path;
    use super::write::file_uri;
    assert_eq!(file_path("file:///C:/a/b%20c.png").as_deref(), Some(r"C:\a\b c.png"));
    assert_eq!(file_path("file://C:/a.png").as_deref(), Some(r"C:\a.png"));
    assert_eq!(file_path("file:///C:%5Ca.png").as_deref(), Some(r"C:\a.png"));
    assert_eq!(file_path("file://server/share/f.png").as_deref(), Some(r"\\server\share\f.png"));
    assert_eq!(file_path("file:////server/share/f.png").as_deref(), Some(r"\\server\share\f.png"));
    assert_eq!(file_path(r"file:////server\share/photo.png").as_deref(), Some(r"\\server\share\photo.png"));
    assert_eq!(file_path("file:////server/share%5Cphotos%5Ca.png").as_deref(), Some(r"\\server\share\photos\a.png"));
    assert_eq!(file_path("file://server/share%2fphotos/a.png").as_deref(), Some(r"\\server\share\photos\a.png"));
    for path in [r"C:\a\my #1.png", r"\\server\my share\my #1.png"] {
        assert_eq!(file_path(&file_uri(path)).as_deref(), Some(path));
    }
    assert_eq!(file_path(&file_uri(r"\\?\C:\a\b.png")).as_deref(), Some(r"C:\a\b.png"));
    assert_eq!(file_path("file:////%3F/C:/").as_deref(), Some(r"C:\"));
    assert_eq!(file_path("file:////%3F/C:%5Ca.png").as_deref(), Some(r"C:\a.png"));
    assert_eq!(file_path("file:////%3f/C:%2fa.png").as_deref(), Some(r"C:\a.png"));
    assert_eq!(file_path("file:////%3F/C|%5Ca.png"), None);
    assert_eq!(file_path(&file_uri(r"\\?\UNC\server\share\b.png")).as_deref(), Some(r"\\server\share\b.png"));
}

/// Pasting requires a file URI with a rooted path and no control characters.
#[test]
fn a_file_link_without_a_rooted_file_path_is_refused() {
    use super::read::file_path;
    assert_eq!(file_path("file:rel.png"), None);
    assert_eq!(file_path("file:C:relative.png"), None);
    assert_eq!(file_path("file:%66ile:/absolute.png"), None);
    assert_eq!(file_path("file:///a%00b.png"), None);
    assert_eq!(file_path("file:///bad%2.png"), None);
    assert_eq!(file_path("file:///a.png#bad\nfragment"), None);
    assert_eq!(file_path("https://h/a.png"), None);
    assert_eq!(file_path("/a.png"), None);
}

/// A link whose escapes are not UTF-8 names a file whose name can't be stored, so it pastes
/// without it.
#[test]
fn a_file_link_with_escapes_that_are_not_utf8_is_refused() {
    use super::read::file_path;
    assert_eq!(file_path("file:///tmp/caf%E9.png"), None);
    assert_eq!(file_path("file:///C:/caf%E9.png"), None);
}

/// A network link whose server or share is empty, `localhost`, escaped into another shape, or
/// climbs out of the share pastes without its link.
#[test]
fn a_file_link_with_an_invalid_share_path_is_refused() {
    use super::read::file_path;
    assert_eq!(file_path("file://C:/NUL/photo.png"), None);
    assert_eq!(file_path("file:////C:/share/photo.png"), None);
    assert_eq!(file_path("file:////%3F/UNC/localhost/share/b.png"), None);
    assert_eq!(file_path("file:////server%5Cshare%5Cphoto.png"), None);
    assert_eq!(file_path("file:///%5Cserver/share/photo.png"), None);
    assert_eq!(file_path("file://server/share/a%00b.png"), None);
    assert_eq!(file_path("file://server/share/../f.png"), None);
    assert_eq!(file_path("file://localhost//server/share/x.png"), None);
    assert_eq!(file_path("file://%6Cocalhost//server/share/photo.png"), None);
}

/// Windows allows none of `" * < > |` in a server or share name, written out or escaped, in any
/// spelling of a network link. A name of only dots and spaces names no server or share either.
#[test]
fn a_file_link_with_a_server_or_share_name_windows_forbids_is_refused() {
    use super::read::file_path;
    for name in ["a|b", "a%7Cb", "a<b", "a%3cb", "a>b", "a*b", "a\"b", "a%22b", "a%3Fb", "..", "%2E%2e", "%20"] {
        for authority in ["file://", "FILE:////", "file:////%3F/UNC/"] {
            let server = format!("{authority}{name}/share/photo.png");
            assert_eq!(file_path(&server), None, "{server}");
            let share = format!("{authority}server/{name}/photo.png");
            assert_eq!(file_path(&share), None, "{share}");
        }
    }
    assert_eq!(file_path("file:////C|/share/photo.png"), None);
    assert_eq!(file_path("file://C|/photo.png").as_deref(), Some(r"C:\photo.png"));
    assert_eq!(file_path("file://files.example/art$/photo.png").as_deref(), Some(r"\\files.example\art$\photo.png"));
}

/// A name ending in a dot or space, or an empty name, would change in the plain form.
#[test]
fn a_verbatim_file_link_its_plain_form_would_change_is_refused() {
    use super::read::file_path;
    assert_eq!(file_path("file://%3F/C:/photo.png"), None);
    assert_eq!(file_path("file:////%3F/C:/a/photo.png."), None);
    assert_eq!(file_path("file:////%3F/UNC/server/share/photo.png%20"), None);
    assert_eq!(file_path("file:////%3F/C:/a/./photo.png"), None);
    assert_eq!(file_path("file:////%3F/UNC/server/share/a/../photo.png"), None);
    assert_eq!(file_path("file:////%3F/C:/art//photo.png"), None);
    assert_eq!(file_path("file:////%3F/C:"), None);
}

#[test]
fn offer_budget_counts_identical_stored_images_once() {
    let png = fixtures::PNG_2X2;
    let blob = ImageBlob::png(png.to_vec());
    let key = "small-png".to_owned();
    let image = ImageObject { key: key.clone(), width: 2, height: 2, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    let clip = Clipboard {
        nodes: vec![Node::new(NodeId(1), NodeKind::Image(Box::new(image.clone()))), Node::new(NodeId(2), NodeKind::Image(Box::new(image)))],
        images: [(key, blob)].into_iter().collect(),
        ..Clipboard::default()
    };
    let payload = super::to_objects_with_limit(&clip, png.len()).expect("stored image fits once");
    assert_eq!(payload.assets.len(), 1);
    assert_eq!(payload.nodes.len(), 2);
    assert_eq!(super::payload_or_note(&clip, png.len() - 1).err().as_deref(), Some(super::TOO_MUCH_FOR_OBJECTS));
    // The clipboard takes the whole bundle, which is larger than its images.
    let bundle = clip.objects_bundle_or_note(usize::MAX).unwrap();
    assert_eq!(clip.objects_bundle_or_note(bundle.len()).as_ref(), Ok(&bundle));
    assert!(bundle.len() > png.len());
    assert_eq!(clip.objects_bundle_or_note(bundle.len() - 1).err().as_deref(), Some(super::TOO_MUCH_FOR_OBJECTS));
}

/// Copy says that the art is too large only when the encoder refuses it for its size.
#[test]
fn a_payload_the_encoder_refuses_is_noted_with_its_reason() {
    let square = path(1, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), vec![fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6)))]);
    let mut payload = to_objects(&Clipboard { nodes: vec![square], ..Clipboard::default() });
    let mut no_nodes = Limits::DEFAULT;
    no_nodes.nodes = 0;
    let over = bundle::encode(&payload, &no_nodes).unwrap_err();
    assert_eq!(super::encode_note(&over), super::TOO_MUCH_FOR_OBJECTS);
    let twice = payload.nodes[0].clone();
    payload.nodes.push(twice);
    let broken = bundle::encode(&payload, &Limits::DEFAULT).unwrap_err();
    assert_eq!(super::encode_note(&broken), super::NOT_MADE_FOR_OBJECTS);
}

/// A clipboard with an instance of symbol "S`last`". "S0" is a filled square, and each symbol after it is
/// a group of two instances of the one before.
fn doubling_symbols(last: usize) -> Clipboard {
    let instance = |id: usize, level: usize, x: f64| {
        Node::new(NodeId(id as u64), NodeKind::SymbolInstance { symbol: format!("S{level}"), xf: Affine::translate((x, 0.0)) })
    };
    let square = path(1, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), vec![fill(Paint::solid(Color::BLACK))]);
    let mut symbols = vec![vectorcraft_doc::Symbol { name: "S0".into(), art: Arc::new(square), dynamic: false }];
    for level in 1..=last {
        let id = 10 * level;
        let both = vec![Arc::new(instance(id + 1, level - 1, 0.0)), Arc::new(instance(id + 2, level - 1, 12.0))];
        let art = Arc::new(Node::group(NodeId(id as u64), both));
        symbols.push(vectorcraft_doc::Symbol { name: format!("S{level}"), art, dynamic: false });
    }
    Clipboard { nodes: vec![instance(9000, last, 0.0)], symbols, ..Clipboard::default() }
}

/// The objects that an instance of "S3" of [`doubling_symbols`] shows. Each instance shows a group that
/// holds its symbol's art: 2 objects for one of "S0", and 4 with those of two instances for the others.
const S3_OBJECTS: u64 = 4 + 2 * (4 + 2 * (4 + 2 * 2));

/// Each PNG of a distorted image counts the symbol art in its mask against the copy's fallback budget.
#[test]
fn distorted_images_charge_the_symbol_art_in_their_masks() {
    use super::budget::SymbolBudget;
    use vectorcraft_doc::{MAX_SYMBOL_NODES, OpacityMask};

    let small = Rect::new(0.0, 0.0, 100.0, 80.0);
    let mut resources = group_with_distorted_images(&[small, small, Rect::new(0.0, 0.0, 2100.0, 80.0)]);
    let mut symbols = doubling_symbols(3);
    let mut mask = OpacityMask::new(symbols.nodes.pop().unwrap(), true);
    mask.invert = true;
    resources.symbols = symbols.symbols;
    let group = resources.nodes.pop().unwrap();
    let mut images: Vec<_> = group.children().unwrap()[1..].iter().map(|n| (**n).clone()).collect();
    for image in &mut images {
        image.extras_mut().mask = Some(Box::new(mask.clone()));
    }

    // Each mask's symbol art costs the minimum charge of 512 objects per PNG.
    for (count, room, want) in [(2, 512, None), (2, 1024, Some(())), (3, 1024, None)] {
        for replacement in [false, true] {
            let empty = Clipboard::default();
            let clip = if replacement { &empty } else { &resources };
            let mut writer = super::write::Writer::new(clip, usize::MAX);
            let used = MAX_SYMBOL_NODES - room;
            writer.symbols = SymbolBudget::with_room(used);
            writer.symbols.spend(used).unwrap();
            writer.symbols.give_back(used);

            let mut art = images[..count].to_vec();
            assert_eq!(
                writer.draw_distorted_images(&mut art, 1.0, replacement.then_some(&resources)),
                want,
                "{count} images with room for {room} objects, replacement clipboard: {replacement}"
            );
            if count == 2 && room == 512 {
                assert_eq!(art[1], images[1], "a refused image keeps its mask and distortion");
            }
            if count == 3 {
                // The oversized third image prevents all drawing, leaving room for both smaller images.
                let doc = resources.to_document();
                for image in &images[..2] {
                    assert_eq!(writer.symbols.fallback(&doc, image, true, false), Ok(()));
                }
            }
        }
    }
}

/// Symbols that double the objects at each level copy as paths while the copy has room for all of
/// them, and as one image with room for one object less.
#[test]
fn nested_symbols_copy_as_one_image_past_the_limit_on_their_objects() {
    use super::budget::SymbolBudget;
    use crate::tests_persp_select::images_and_paths;

    let clip = doubling_symbols(3);
    for (room, want) in [(S3_OBJECTS, (0, 8)), (S3_OBJECTS - 1, (1, 0))] {
        let mut w = super::write::Writer::new(&clip, usize::MAX);
        w.symbols = SymbolBudget::with_room(room);
        let bytes = bundle::encode(&w.payload().unwrap(), &Limits::DEFAULT).unwrap();
        let (back, _) = from_objects(bundle::decode(&bytes, &Limits::DEFAULT).unwrap());
        assert_eq!(back.nodes.len(), 1);
        assert_eq!(images_and_paths(&back.nodes[0]), want, "room for {room} objects");
        assert_images_show(&back, "past the limit");
    }
}

/// The fallback of an object counts the symbol art in it again, against what writing the object left.
#[test]
fn a_fallback_counts_the_symbol_art_of_its_object_again() {
    use super::budget::SymbolBudget;

    let mut clip = doubling_symbols(3);
    let mut group = Node::group(NodeId(9001), vec![Arc::new(clip.nodes.remove(0))]);
    group.appearance.items.push(fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6))));
    for (room, image) in [(2 * S3_OBJECTS + 1000, None), (2 * S3_OBJECTS - 1, Some(S3_OBJECTS - 1))] {
        let mut w = super::write::Writer::new(&clip, usize::MAX);
        w.symbols = SymbolBudget::with_room(room);
        let node = w.node(&group, false, super::write::Mode::Full, &mut vec![]).unwrap();
        assert_eq!(node.requires, ["vectorcraft_container_paint"]);
        match image {
            // There is no room to expand it, so nothing more is counted.
            Some(left) => {
                assert!(matches!(node.fallback, Some(Fallback::Image { .. })), "{:?}", node.fallback);
                assert_eq!(w.symbols.left(), left);
            }
            // Object › Expand gives the group of two, whose instances then show 20 objects each.
            None => {
                assert!(matches!(node.fallback, Some(Fallback::Nodes(_))), "{:?}", node.fallback);
                assert!(w.symbols.left() <= room - S3_OBJECTS - 40, "{} of {room} left", w.symbols.left());
            }
        }
    }
}

/// The instances that Object › Expand leaves become their art while there is room for all of it,
/// counted against one budget however many objects are drawn. Past it no art is made, also when the
/// objects are more than a number holds.
#[test]
fn instances_left_by_expand_are_drawn_within_one_budget() {
    use super::budget::{NoRoom, SymbolBudget};
    use super::write::draw_instances;
    use crate::tests_persp_select::images_and_paths;

    let clip = doubling_symbols(3);
    let doc = clip.to_document();
    let mut budget = SymbolBudget::with_room(2 * S3_OBJECTS - 1);
    let mut first = clip.nodes[0].clone();
    assert_eq!(draw_instances(&mut first, &doc, &mut vec![], &mut budget), Ok(()));
    assert_eq!(images_and_paths(&first), (0, 8));
    assert_eq!(budget.left(), S3_OBJECTS - 1);
    let mut second = clip.nodes[0].clone();
    assert_eq!(draw_instances(&mut second, &doc, &mut vec![], &mut budget), Err(NoRoom));
    assert_eq!(second, clip.nodes[0]);
    assert_eq!(budget.left(), S3_OBJECTS - 1);

    let clip = doubling_symbols(70);
    let mut budget = SymbolBudget::with_room(u64::MAX - 1);
    let mut n = clip.nodes[0].clone();
    assert_eq!(draw_instances(&mut n, &clip.to_document(), &mut vec![], &mut budget), Err(NoRoom));
    assert_eq!(n, clip.nodes[0]);
    assert_eq!(budget.left(), u64::MAX - 1);
}

/// The groups in the art of an instance that Object › Expand leaves have the paths their own fills
/// paint, a fill below its group's members included.
#[test]
fn an_instance_left_by_expand_draws_the_paint_of_the_groups_in_its_art() {
    use super::budget::SymbolBudget;
    use super::write::draw_instances;

    let mut clip = doubling_symbols(0);
    let blue = fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6)));
    let mut group = painted_group(10, blue.clone(), vec![small_square(11, 0.0)]);
    group.appearance.set_contents_at(1);
    clip.symbols[0].art = Arc::new(group);
    let mut n = clip.nodes[0].clone();
    assert_eq!(draw_instances(&mut n, &clip.to_document(), &mut vec![], &mut SymbolBudget::default()), Ok(()));
    let (mut painted_groups, mut paints) = (0, vec![]);
    n.walk(&mut |c| match &c.kind {
        NodeKind::Path { .. } => paints.push(c.appearance.items.clone()),
        _ => painted_groups += usize::from(!c.appearance.items.is_empty()),
    });
    assert_eq!(painted_groups, 0);
    assert_eq!(paints, [vec![blue], vec![fill(Paint::solid(Color::BLACK))]]);
}

/// The PNGs of a copy draw as much symbol art as one PNG can. The copy goes without this format when
/// they would draw more.
#[test]
fn a_copy_whose_images_draw_too_much_symbol_art_leaves_the_format_out() {
    use super::budget::{NoRoom, SymbolBudget};
    use vectorcraft_doc::MAX_SYMBOL_NODES;

    let (clip, large) = (doubling_symbols(3), doubling_symbols(40));
    for (what, clip, drawn_before, offered) in [
        ("an instance", &clip, false, true),
        ("an instance after as much art as one PNG draws", &clip, true, false),
        ("an instance of more art than one PNG draws", &large, false, false),
    ] {
        let mut w = super::write::Writer::new(clip, usize::MAX);
        w.symbols = SymbolBudget::with_room(1);
        if drawn_before {
            assert_eq!(w.symbols.spend(MAX_SYMBOL_NODES), Err(NoRoom));
        }
        assert_eq!(w.payload().err(), (!offered).then_some(super::TOO_MUCH_FOR_OBJECTS), "{what}");
    }
}

/// A PNG can fit when it skips large symbol art that is hidden or on a template layer.
#[test]
fn a_png_with_much_hidden_symbol_art_counts_as_the_most_that_one_draws() {
    use super::budget::{NoRoom, SymbolBudget};
    use vectorcraft_doc::node::LayerColor;

    let large = doubling_symbols(40);
    let doc = large.to_document();
    for (visible, fits) in [(false, Ok(())), (true, Err(NoRoom))] {
        let mut instance = large.nodes[0].clone();
        instance.visible = visible;
        let group = Node::group(NodeId(9500), vec![Arc::new(small_square(9501, 0.0)), Arc::new(instance)]);
        assert_eq!(SymbolBudget::default().fallback(&doc, &group, true, false), fits, "visible: {visible}");
    }
    let mut layer = Node::layer(NodeId(9502), "Template", LayerColor::Preset(1));
    let NodeKind::Layer { children, template, .. } = &mut layer.kind else { panic!("a layer") };
    *template = true;
    children.push(Arc::new(large.nodes[0].clone()));
    let group = Node::group(NodeId(9500), vec![Arc::new(small_square(9501, 0.0)), Arc::new(layer)]);
    assert_eq!(SymbolBudget::default().fallback(&doc, &group, true, false), Ok(()));
}

/// Symbol art that a PNG may leave out does not make it too much: that of transparent objects, in clip groups and
/// layers, and in Repeaters. Every copy of another Repeat draws it.
#[test]
fn a_png_is_refused_only_for_symbol_art_that_it_draws() {
    use super::budget::{NoRoom, SymbolBudget};
    use vectorcraft_doc::RepeatSpec;
    use vectorcraft_doc::node::LayerColor;

    // An instance of "S22" shows more than one PNG draws, and one of "S21" about half as much.
    let large = doubling_symbols(22);
    let doc = large.to_document();
    let group = |n: Node| Node::group(NodeId(9500), vec![Arc::new(small_square(9501, 0.0)), Arc::new(n)]);
    let instance = |level: usize| Node::new(NodeId(9502), NodeKind::SymbolInstance { symbol: format!("S{level}"), xf: Affine::IDENTITY });
    let mut transparent = instance(22);
    transparent.opacity = 0.0;
    let layer = |clips: bool| {
        let mut layer = Node::layer(NodeId(9503), "Layer", LayerColor::Preset(1));
        let NodeKind::Layer { children, clip, .. } = &mut layer.kind else { panic!("a layer") };
        *clip = clips;
        children.extend([small_square(9504, 0.0), instance(22)].map(Arc::new));
        layer
    };
    let boundary = path(9505, shapes::rectangle(Rect::new(-50.0, -50.0, 50.0, 50.0)), vec![]);
    let repeater = RepeatSpec::repeater(vec![Arc::new(instance(22))], Arc::new(boundary));
    assert!(repeater.instances(Some(&doc)) > 0);
    let radial = RepeatSpec::radial(vec![Arc::new(instance(21))], 3, Some(40.0));
    assert_eq!(radial.instances(Some(&doc)), 3);
    for (what, n, fits) in [
        ("an instance", group(instance(22)), Err(NoRoom)),
        ("a transparent instance", group(transparent), Ok(())),
        ("a layer", group(layer(false)), Err(NoRoom)),
        ("a clipping layer", group(layer(true)), Ok(())),
        ("a clip group", clip_group(9506, small_square(9501, 0.0), instance(22)), Ok(())),
        ("a Repeater", Node::new(NodeId(9507), NodeKind::Repeat(repeater)), Ok(())),
        ("a smaller instance", group(instance(21)), Ok(())),
        ("three copies of the smaller instance", Node::new(NodeId(9507), NodeKind::Repeat(radial)), Err(NoRoom)),
    ] {
        assert_eq!(SymbolBudget::default().fallback(&doc, &n, true, false), fits, "{what}");
    }
}

/// The objects in placed documents are estimated, so many of them in one PNG count as all that it draws and
/// do not make it too much.
#[test]
fn a_png_of_many_placed_documents_counts_as_the_most_that_one_draws() {
    use super::budget::{NoRoom, PLACED_FILE_OBJECTS, SymbolBudget};
    use vectorcraft_doc::MAX_SYMBOL_NODES;

    let (_dir, clip) = copy_placed_document("clipboard-many-placed-documents", &doubling_symbols(0).to_document());
    let placed = Arc::new(clip.nodes[0].clone());
    assert!(matches!(placed.kind, NodeKind::PlacedDocument(_)));
    let group = Node::group(NodeId(9500), vec![placed; 300]);
    const { assert!(300 * PLACED_FILE_OBJECTS > MAX_SYMBOL_NODES) }
    let (doc, mut budget) = (clip.to_document(), SymbolBudget::default());
    assert_eq!(budget.fallback(&doc, &group, true, false), Ok(()));
    assert_eq!(budget.fallback(&doc, &group, true, false), Err(NoRoom));
}

/// An instance too large for a PNG copies as paths when there is room for them. Without room the copy
/// goes without this format, so the art is never missing from what it holds.
#[test]
fn an_instance_that_has_no_room_and_no_image_leaves_the_format_out() {
    use super::budget::SymbolBudget;

    let mut clip = doubling_symbols(3);
    clip.nodes[0].kind = NodeKind::SymbolInstance { symbol: "S3".into(), xf: Affine::scale(1e6) };
    for (room, offered) in [(S3_OBJECTS, true), (S3_OBJECTS - 1, false)] {
        let mut w = super::write::Writer::new(&clip, usize::MAX);
        w.symbols = SymbolBudget::with_room(room);
        assert_eq!(w.payload().is_ok(), offered, "room for {room} objects");
    }
}

/// A group with a fill or an effect of its own leaves the format out when its fallback has no room for the
/// symbol art in it a second time and is too large for a PNG: the members written with it do not show that
/// fill or effect. A group with neither, or with a fill or stroke that paints nothing, keeps the format, with
/// all of that art.
#[test]
fn a_group_without_a_fallback_keeps_the_format_only_when_its_members_show_it() {
    use super::budget::SymbolBudget;
    use crate::tests_persp_select::images_and_paths;

    let mut clip = doubling_symbols(3);
    // About 900,000 points wide: a PNG fits 409,600 at most.
    clip.nodes[0].kind = NodeKind::SymbolInstance { symbol: "S3".into(), xf: Affine::scale(2e4) };
    let plain = Node::group(NodeId(9001), vec![Arc::new(clip.nodes.remove(0))]);
    // A group's fill paints its paths, not its symbol instances.
    let mut unpainted = plain.clone();
    unpainted.appearance.items.push(fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6))));
    let mut painted = unpainted.clone();
    painted.children_mut().unwrap().push(Arc::new(small_square(9003, 0.0)));
    let mut hidden = small_square(9003, 0.0);
    hidden.visible = false;
    let spaces = text_node(9004, TextObject::point(Point::new(0.0, 60.0), "  ", styled(48.0, Color::BLACK)));
    unpainted.children_mut().unwrap().extend([Arc::new(hidden), Arc::new(spaces)]);
    // Nor does it paint what a hidden group holds, such as a Repeat of an instance.
    let instance = Node::new(NodeId(9005), NodeKind::SymbolInstance { symbol: "S0".into(), xf: Affine::IDENTITY });
    let repeat = Node::new(NodeId(9006), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::radial(vec![Arc::new(instance)], 3, Some(40.0))));
    let mut hidden_group = Node::group(NodeId(9007), vec![Arc::new(repeat)]);
    hidden_group.visible = false;
    let mut over_hidden_group = plain.clone();
    over_hidden_group.appearance.items.push(fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6))));
    over_hidden_group.children_mut().unwrap().push(Arc::new(hidden_group));
    let mut moved = plain.clone();
    moved.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true });
    let written = |group: &Node, room: u64| {
        let clip = Clipboard { nodes: vec![group.clone()], ..clip.clone() };
        let mut w = super::write::Writer::new(&clip, usize::MAX);
        w.symbols = SymbolBudget::with_room(room);
        w.payload().ok()
    };

    // A fill over one square makes two objects, and the group holds no symbol art.
    let square = path(9002, shapes::rectangle(Rect::new(0.0, 0.0, 1e6, 1e6)), vec![fill(Paint::solid(Color::BLACK))]);
    let shapes_only = painted_group(9001, fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6))), vec![square]);

    for (what, group, room) in [("a fill", &painted, S3_OBJECTS), ("an effect", &moved, S3_OBJECTS), ("a fill over a path", &shapes_only, 1)] {
        assert!(written(group, room).is_none(), "{what} is not shown");
        let payload = written(group, 10 * S3_OBJECTS).expect("room for the fallback");
        assert!(matches!(payload.nodes[0].fallback, Some(Fallback::Nodes(_))), "{what}: {:?}", payload.nodes[0].fallback);
    }

    let mut no_width = plain.clone();
    no_width.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 0.0)));
    let mut no_width_moved = no_width.clone();
    no_width_moved.appearance.items[0].effects_mut().append(&mut moved.appearance.effects);
    for (what, group, images_paths) in [
        ("no paint", &plain, (0, 8)),
        ("a fill over an instance, a hidden path and spaces", &unpainted, (0, 9)),
        ("a fill over an instance and a hidden group", &over_hidden_group, (1, 8)),
        ("a stroke without width", &no_width, (0, 8)),
        ("one with an effect", &no_width_moved, (0, 8)),
    ] {
        let payload = written(group, S3_OBJECTS).expect("the art is complete");
        assert!(payload.nodes[0].fallback.is_none() && payload.nodes[0].requires.is_empty(), "{what}");
        let bytes = bundle::encode(&payload, &Limits::DEFAULT).unwrap();
        let (back, _) = from_objects(bundle::decode(&bytes, &Limits::DEFAULT).unwrap());
        assert_eq!(images_and_paths(&back.nodes[0]), images_paths, "{what}");
    }
}

/// Objects that only a PNG can show as drawn, because a fill in them has a blending mode of its own, copy
/// with that PNG while one can hold them. When they are too large for one, the copy goes without this
/// format: a Repeat would paste as nothing, and a path without its blending.
#[test]
fn an_object_too_large_for_the_picture_it_needs_leaves_the_format_out() {
    for (extent, offered) in [(1_000.0, true), (500_000.0, false)] {
        let (mut repeat, _, resources, _) = repeat_of_image_and_squares(true);
        let NodeKind::Repeat(spec) = &mut repeat.kind else { panic!("a Repeat") };
        *spec = vectorcraft_doc::RepeatSpec::radial(spec.source.clone(), 3, Some(extent));
        let [_, mut square] = brand_and_black(20, 0.0, true);
        square.transform(Affine::scale_non_uniform(extent / 10.0, 1.0), true);
        for (what, n) in [("a Repeat", repeat), ("a path", square)] {
            let clip = Clipboard { nodes: vec![n], images: resources.images.clone(), swatches: vec![brand_swatch()], ..Clipboard::default() };
            let payload = super::to_objects_with_limit(&clip, usize::MAX);
            let picture = payload.as_ref().is_some_and(|p| matches!(p.nodes[0].fallback, Some(Fallback::Image { .. })));
            assert_eq!((payload.is_some(), picture), (offered, offered), "{what}, {extent} points");
        }
    }
}

/// An image whose pixels are far smaller than a point copies with a picture for its opacity mask.
#[test]
fn a_dense_image_with_a_mask_copies_with_a_picture() {
    let blob = ImageBlob::png(noise_png(1024));
    let key = blob.content_key();
    let xf = Affine::translate((100.0, 100.0)) * Affine::scale(0.004);
    let image = ImageObject { key: key.clone(), width: 1024, height: 1024, xf, link: None, placement: Default::default(), pixels: None };
    let n = masked(Node::new(NodeId(1), NodeKind::Image(Box::new(image))));
    let clip = Clipboard { nodes: vec![n], images: [(key, blob)].into(), ..Clipboard::default() };

    let payload = super::to_objects_with_limit(&clip, usize::MAX).expect("the picture fits");

    assert_eq!(payload.nodes[0].requires, ["vectorcraft_opacity_mask"]);
    assert!(matches!(payload.nodes[0].fallback, Some(Fallback::Image { .. })), "{:?}", payload.nodes[0].fallback);
}

/// The pieces of a warped image paste as one image. When that image is too large to make, the copy goes
/// without this format.
#[test]
fn a_warped_image_that_has_no_image_of_its_own_leaves_the_format_out() {
    for (side, offered) in [(100.0, true), (1e6, false)] {
        let mut clip = group_with_distorted_images(&[Rect::new(0.0, 0.0, side, side)]);
        let mut piece = (*clip.nodes[0].children().unwrap()[1]).clone();
        piece.extras_mut().warp_piece = true;
        clip.nodes = vec![Node::group(NodeId(9001), vec![Arc::new(piece)])];
        assert_eq!(super::to_objects_with_limit(&clip, usize::MAX).is_some(), offered, "{side} points a side");
    }
}

/// A small clip can supply the fallback for a warped image that is too large to draw on its own.
#[test]
fn a_small_clipping_group_supplies_the_fallback_for_a_large_warped_image() {
    let mut clip = group_with_distorted_images(&[Rect::new(0.0, 0.0, 1e6, 1e6)]);
    let mut piece = (*clip.nodes[0].children().unwrap()[1]).clone();
    piece.extras_mut().warp_piece = true;
    let warped = Node::group(NodeId(9001), vec![Arc::new(piece)]);
    let bounds = Rect::new(40.0, 20.0, 60.0, 40.0);
    let outline = path(9002, shapes::rectangle(bounds), vec![]);
    let plain = Node::group(NodeId(9004), vec![Arc::new(warped)]);
    let children = vec![Arc::new(outline), Arc::new(plain)];
    clip.nodes = vec![Node::new(NodeId(9003), NodeKind::Group { children, clip: true })];

    let doc = clip.to_document();
    assert_bounds_near(vectorcraft_render::drawn_bounds(&doc, &clip.nodes[0]).unwrap(), bounds, 1e-6);
    let payload = super::to_objects_with_limit(&clip, usize::MAX).expect("the clipping group supplies the fallback");
    assert_eq!(payload.nodes.len(), 1);
    assert!(matches!(payload.nodes[0].fallback, Some(Fallback::Image { .. })));
    assert_eq!(payload.nodes[0].requires, ["vectorcraft_image_distort"]);

    let NodeKind::Group { clip: clipped, .. } = &mut clip.nodes[0].kind else { panic!("a group") };
    *clipped = false;
    assert!(super::to_objects_with_limit(&clip, usize::MAX).is_none());
}

/// The copies of a Repeat each count, art that does not fit leaves the room as it was for smaller
/// art, and symbols by the same name in another document are counted again.
#[test]
fn the_symbol_art_limit_counts_what_each_object_shows() {
    use super::budget::{NoRoom, SymbolBudget};

    let clip = doubling_symbols(3);
    let doc = clip.to_document();
    let spec = vectorcraft_doc::RepeatSpec::radial(vec![Arc::new(clip.nodes[0].clone())], 3, Some(40.0));
    let repeat = Node::new(NodeId(9002), NodeKind::Repeat(spec));
    let mut budget = SymbolBudget::with_room(4 * S3_OBJECTS - 1);
    assert_eq!(budget.take(&doc, &repeat), Ok(()));
    assert_eq!(budget.left(), S3_OBJECTS - 1);
    assert_eq!(budget.take(&doc, &repeat), Err(NoRoom));
    assert_eq!(budget.spend(S3_OBJECTS), Err(NoRoom));
    assert_eq!(budget.left(), S3_OBJECTS - 1);
    // Dropped art gives its room back.
    assert_eq!(budget.spend(3), Ok(()));
    budget.give_back(S3_OBJECTS - 1);
    assert_eq!(budget.left(), S3_OBJECTS - 1);

    let mut other = doc.clone();
    other.symbols[3].art = other.symbols[0].art.clone();
    budget.forget_symbols();
    assert_eq!(budget.room_for(&other, &clip.nodes[0]), Ok(2));
}

/// `keys` in a blend whose steps are spaced by `spacing`.
fn blend(id: u64, keys: Vec<Node>, spacing: vectorcraft_doc::BlendSpacing) -> Node {
    let spec = vectorcraft_doc::BlendSpec { spacing, ..Default::default() };
    Node::new(NodeId(id), NodeKind::Blend { children: keys.into_iter().map(Arc::new).collect(), spec: Box::new(spec) })
}

/// Symbol art in a blend counts for its keys and for each step, which counts as the larger of the two keys
/// it is between.
#[test]
fn the_symbol_art_limit_counts_the_steps_of_a_blend() {
    use super::budget::{NoRoom, SymbolBudget};
    use vectorcraft_doc::{BlendSpacing, OpacityMask};

    let doc = doubling_symbols(3).to_document();
    let instance = |id: u64, level: usize| {
        Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: format!("S{level}"), xf: Affine::translate((id as f64 * 50.0, 0.0)) })
    };
    let group = |id: u64, members: Vec<Node>| Node::group(NodeId(id), members.into_iter().map(Arc::new).collect());
    let mut masked = instance(1, 0);
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(instance(3, 0), true)));
    let nested = |id: u64| blend(id, vec![instance(id + 1, 0), instance(id + 2, 0)], BlendSpacing::Steps(2));
    // Keys 50 pt apart, with 4 steps between them, and keys twice as far, with 9.
    let near = |id: u64| blend(id, vec![instance(id + 1, 0), instance(id + 2, 0)], BlendSpacing::Distance(10.0));
    let far = |id: u64| blend(id, vec![instance(id + 1, 0), instance(id + 3, 0)], BlendSpacing::Distance(10.0));
    // Seven times as high as `near`, and twice as wide.
    let large = Node::new(NodeId(40), NodeKind::SymbolInstance { symbol: "S0".into(), xf: Affine::scale(7.0) });
    // An instance of "S0" shows 2 objects.
    for (what, keys, steps, want) in [
        ("equal keys", vec![instance(1, 3), instance(2, 3)], 7, 9 * S3_OBJECTS),
        ("a heavy and a light key", vec![instance(1, 3), instance(2, 0)], 5, 6 * S3_OBJECTS + 2),
        ("groups", vec![group(10, vec![instance(1, 3)]), group(11, vec![instance(2, 0)])], 5, 6 * S3_OBJECTS + 2),
        ("three keys", vec![instance(1, 0), instance(2, 0), instance(3, 0)], 4, 11 * 2),
        ("a masked key", vec![masked, instance(2, 0)], 5, 4 + 2 + 5 * 4),
        ("blends as keys", vec![nested(20), nested(30)], 3, 5 * 4 * 2),
        ("blends with a distance as keys", vec![near(20), near(30)], 3, 5 * 6 * 2),
        // Copies between them are at most as large as the second one, which makes 9 steps.
        ("such blends of two sizes", vec![near(20), far(30)], 3, (6 + 4 * 11) * 2),
        // The copies of the blend grow up to 7 times, which counts as 8 times: 39 steps between its keys.
        ("such a blend and a larger object", vec![near(20), large], 3, (6 + 1 + 3 * 41) * 2),
        ("keys without symbol art", vec![small_square(1, 0.0), small_square(2, 50.0)], 9, 0),
    ] {
        let n = blend(9000, keys, BlendSpacing::Steps(steps));
        assert_eq!(SymbolBudget::with_room(want).room_for(&doc, &n), Ok(want), "{what}");
        if want > 0 {
            assert_eq!(SymbolBudget::with_room(want - 1).room_for(&doc, &n), Err(NoRoom), "{what}");
        }
    }
}

/// A PNG draws every copy that nested Repeats make and every step of a Blend, also of plain paths, so all of
/// them count: in the art of an instance and in an object of symbol art that has a PNG of its own. The
/// objects written hold a Repeat or a Blend once.
#[test]
fn pngs_count_each_copy_and_step_of_plain_paths_in_symbol_art() {
    use super::budget::{NoRoom, SymbolBudget};
    use vectorcraft_doc::blend::blend_steps;
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};
    use vectorcraft_doc::{MAX_SYMBOL_NODES, RepeatSpec, Symbol};

    // Ten Repeats of three copies, each in the next one: 59,049 squares.
    let mut repeat = small_square(1, 0.0);
    for id in 2..12 {
        let spec = RepeatSpec::radial(vec![Arc::new(repeat)], 3, Some(40.0));
        assert_eq!(spec.instances(None), 3, "Repeat {id}");
        repeat = Node::new(NodeId(id), NodeKind::Repeat(spec));
    }
    let key = |id: u64, x: f64| {
        let squares = (0..100_u32).map(|i| Arc::new(small_square(id + 1 + u64::from(i), x + 12.0 * f64::from(i)))).collect();
        Arc::new(Node::group(NodeId(id), squares))
    };
    let keys = vec![key(1000, 0.0), key(2000, 5000.0)];
    let spec = BlendSpec { spacing: BlendSpacing::Steps(1000), ..BlendSpec::default() };
    assert_eq!(blend_steps(&keys, &spec), [1000]);

    let blend = Node::new(NodeId(3000), NodeKind::Blend { children: keys, spec: Box::new(spec) });

    // The boundary of a Repeater counts once: one object, and one more for every 32 of its 960 points.
    let boundary = path(5001, shapes::polygon(Point::new(5.0, 5.0), 100.0, 960, 0.0), vec![]);
    let repeater = RepeatSpec::repeater(vec![Arc::new(small_square(5000, 0.0))], Arc::new(boundary));
    let doc = Clipboard::default().to_document();
    let copies = repeater.instances(Some(&doc)) as u64;
    assert!(copies > 16, "{copies} copies");
    let repeater = Node::new(NodeId(5002), NodeKind::Repeat(repeater));
    let used = MAX_SYMBOL_NODES - (1 + copies * 2 + 31).max(512);
    let mut budget = SymbolBudget::with_room(used);
    budget.spend(used).unwrap();
    budget.give_back(used);
    assert_eq!(budget.fallback(&doc, &repeater, true, true), Ok(()));

    // Each copy of a Repeat is a group of what it repeats, so its PNG draws 3^11 - 2 objects. That of the
    // Blend draws 1 + 1002 * 101.
    for (art, held, fit) in [(repeat, 11, 90), (blend, 203, 158)] {
        let mut clip = Clipboard::default();
        clip.symbols.push(Symbol { name: "Plain".into(), art: Arc::new(art.clone()), dynamic: false });
        let instance = Node::new(NodeId(9001), NodeKind::SymbolInstance { symbol: "Plain".into(), xf: Affine::IDENTITY });
        let doc = clip.to_document();
        assert_eq!(SymbolBudget::default().room_for(&doc, &instance), Ok(held + 1));
        for (what, n, inside) in [("an instance", &instance, false), ("an object in symbol art", &art, true)] {
            let mut budget = SymbolBudget::default();
            for _ in 0..fit {
                assert_eq!(budget.fallback(&doc, n, true, inside), Ok(()), "{what}: {:?}", n.id);
            }
            assert_eq!(budget.fallback(&doc, n, true, inside), Err(NoRoom), "{what}: {:?}", n.id);
        }
    }
}

/// Assert that a PNG of `n`, which counts at least 512, draws `objects` objects of symbol art.
fn assert_png_objects(doc: &vectorcraft_doc::Document, n: &Node, inside: bool, objects: u64, what: &str) {
    use super::budget::{NoRoom, SymbolBudget};

    for (room, fits) in [(objects, Ok(())), (objects - 1, Err(NoRoom))] {
        let used = vectorcraft_doc::MAX_SYMBOL_NODES - room;
        let mut budget = SymbolBudget::with_room(used);
        budget.spend(used).unwrap();
        budget.give_back(used);
        assert_eq!(budget.fallback(doc, n, true, inside), fits, "{what}: room for {room} objects");
    }
}

/// Each step between two paths counts for the anchor points of both, because its contours take those of
/// the more detailed contour of each pair.
#[test]
fn pngs_count_the_anchor_points_that_paired_contours_give_the_steps_of_a_blend() {
    use vectorcraft_doc::BlendSpacing;
    use vectorcraft_doc::blend::blend_expand;

    let key = |id: u64, x: f64, sides: [u32; 2]| {
        let mut both = shapes::polygon(Point::new(x, 0.0), 10.0, sides[0], 0.0);
        both.subpaths.extend(shapes::polygon(Point::new(x + 30.0, 0.0), 10.0, sides[1], 0.0).subpaths);
        path(id, both, vec![fill(Paint::solid(Color::BLACK))])
    };
    let art = blend(3, vec![key(1, 0.0, [320, 4]), key(2, 500.0, [4, 320])], BlendSpacing::Steps(60));
    let NodeKind::Blend { children, spec } = &art.kind else { panic!("a blend") };
    let drawn = blend_expand(children, spec);
    assert_eq!(drawn.len(), 62);
    for step in &drawn[1..61] {
        let NodeKind::Path { path, .. } = &step.kind else { panic!("a path") };
        assert!(path.anchor_count() >= 640, "{} anchor points", path.anchor_count());
    }

    let mut clip = doubling_symbols(0);
    clip.symbols[0].art = Arc::new(art);
    // The instance, the blend, two keys of 324 anchor points and 60 steps of at most 648.
    assert_png_objects(&clip.to_document(), &clip.nodes[0], false, 1 + 1 + 2 * (1 + 324 / 32) + 60 * (1 + 648 / 32), "an instance");
}

/// A step that stretches a blend unevenly can flatten a corner of its keys, after which the steps of that
/// blend take more anchor points than those between the keys as drawn. They count at the most they can have.
#[test]
fn pngs_count_the_anchor_points_of_a_blend_that_a_step_stretches() {
    use craft_geom::{Anchor, AnchorKind, SubPath};
    use vectorcraft_doc::BlendSpacing;
    use vectorcraft_doc::blend::blend_expand;

    // The anchor points of the first step of `blend`.
    let step_anchors = |blend: &Node| {
        let NodeKind::Blend { children, spec } = &blend.kind else { panic!("a blend: {:?}", blend.kind) };
        let drawn = blend_expand(children, spec);
        assert_eq!(drawn.len(), 202);
        let NodeKind::Path { path, .. } = &drawn[1].kind else { panic!("a path") };
        path.anchor_count()
    };
    let at = Point::new;
    let corner = |p: Point, h_in: Point, h_out: Point| Anchor { p, h_in, h_out, kind: AnchorKind::Corner };
    let bent = SubPath::new(
        vec![
            corner(at(0.0, 0.0), at(0.0, 0.0), at(30.0, 0.0)),
            corner(at(100.0, 10.0), at(70.0, 9.67), at(130.0, 9.67)),
            corner(at(200.0, 0.0), at(170.0, 0.0), at(200.0, 0.0)),
        ],
        false,
    );
    let line = SubPath::polyline(&[at(0.0, 100.0), at(60.0, 100.0), at(130.0, 100.0), at(200.0, 100.0)], false);
    let black = || vec![fill(Paint::solid(Color::BLACK))];
    let inner = blend(3, vec![path(1, PathData::single(bent), black()), path(2, PathData::single(line), black())], BlendSpacing::Steps(200));
    assert_eq!(step_anchors(&inner), 5);

    let wide = path(4, shapes::rectangle(Rect::new(1000.0, 0.0, 3000.0, 100.0)), black());
    let outer = blend(5, vec![wide, inner], BlendSpacing::Steps(1));
    let NodeKind::Blend { children, spec } = &outer.kind else { panic!("a blend") };
    let drawn = blend_expand(children, spec);
    assert_eq!(drawn.len(), 3);
    let stretched = step_anchors(&drawn[1]);
    // Each of the 4 intervals between the 5 anchor points can split into 32.
    let most = 4 * 32 + 1;
    assert!(stretched > 5 && stretched <= most, "{stretched} anchor points");

    // The blend, its keys and its steps.
    let inner = |anchors: u64| 1 + 2 + 200 * (1 + anchors / 32);
    let doc = Clipboard::default().to_document();
    assert_png_objects(&doc, &outer, true, 1 + 1 + inner(5) + inner(most as u64), "stretched by a step");
}

/// A PNG counts the steps of a blend in a symbol at the size the symbol is placed at, rounded up to a
/// quarter power of two, so never fewer than it draws.
#[test]
fn pngs_count_the_steps_of_a_blend_in_a_scaled_symbol_at_its_placed_size() {
    use vectorcraft_doc::blend::blend_steps;
    use vectorcraft_doc::{BlendSpacing, BlendSpec};

    // Keys 200 pt apart. Scaled by 10, which rounds up to 2^3.5, they are 905 times 2.5 pt apart.
    for (what, xf, spacing, made, counted) in [("scaled", Affine::scale(10.0), 2.5, 799, 904), ("turned", Affine::rotate(0.3), 0.25, 799, 799)] {
        let keys = [small_square(1, 0.0), small_square(2, 200.0)];
        let placed = keys.clone().map(|mut key| {
            key.transform(xf, true);
            Arc::new(key)
        });
        let spec = BlendSpec { spacing: BlendSpacing::Distance(spacing), ..BlendSpec::default() };
        assert_eq!(blend_steps(&placed, &spec), [made], "{what}");

        let mut clip = doubling_symbols(0);
        clip.symbols[0].art = Arc::new(blend(3, keys.to_vec(), BlendSpacing::Distance(spacing)));
        clip.nodes[0].kind = NodeKind::SymbolInstance { symbol: "S0".into(), xf };
        // With the instance, the blend and its two keys.
        assert_png_objects(&clip.to_document(), &clip.nodes[0], false, 4 + counted, what);
    }
}

/// A black bar 100 pt long and 4 pt high with its long side at `y`, turned by 45 degrees around the origin.
fn turned_bar(id: u64, y: f64) -> Node {
    let mut bar = path(id, shapes::rectangle(Rect::new(0.0, y, 100.0, y + 4.0)), vec![fill(Paint::solid(Color::BLACK))]);
    bar.transform(craft_geom::rotate_deg(45.0), true);
    bar
}

/// A PNG counts the steps of a Smooth Color blend of one color in a turned symbol, which has more of them than
/// the symbol's art when its keys are narrower where they are turned to.
#[test]
fn pngs_count_the_steps_that_a_smooth_color_blend_makes_in_a_turned_symbol() {
    use vectorcraft_doc::blend::blend_steps;
    use vectorcraft_doc::{BlendSpacing, BlendSpec};

    let turned = [turned_bar(1, 0.0), turned_bar(2, 3000.0)];
    let back = craft_geom::rotate_deg(-45.0);
    let [made, drawn] = [Affine::IDENTITY, back].map(|xf| {
        let keys = turned.clone().map(|mut key| {
            key.transform(xf, true);
            Arc::new(key)
        });
        blend_steps(&keys, &BlendSpec { spacing: BlendSpacing::SmoothColor, ..BlendSpec::default() })
    });
    assert_eq!([made, drawn], [[28], [749]]);

    let mut clip = doubling_symbols(0);
    clip.symbols[0].art = Arc::new(blend(3, turned.to_vec(), BlendSpacing::SmoothColor));
    clip.nodes[0].kind = NodeKind::SymbolInstance { symbol: "S0".into(), xf: back };
    // The instance, the blend, its two keys and the most steps that Smooth Color makes.
    assert_png_objects(&clip.to_document(), &clip.nodes[0], false, 4 + 1000, "turned");
}

/// The counts of symbol art are kept by its address, so the budget holds the art: a later document's art can not
/// take the address and count as this art.
#[test]
fn the_budget_holds_the_symbol_art_that_it_counted_by_address() {
    use super::budget::SymbolBudget;
    use vectorcraft_doc::BlendSpacing;

    let mut clip = doubling_symbols(0);
    clip.symbols[0].art = Arc::new(blend(3, vec![small_square(1, 0.0), small_square(2, 200.0)], BlendSpacing::SmoothColor));
    clip.nodes[0].appearance.items.push(fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6))));
    let art = Arc::downgrade(&clip.symbols[0].art);
    let mut budget = SymbolBudget::with_room(1_000_000);
    assert!(budget.room_for(&clip.to_document(), &clip.nodes[0]).is_ok_and(|objects| objects > 3));
    drop(clip);
    assert!(art.upgrade().is_some(), "the budget holds the art");
    drop(budget);
    assert!(art.upgrade().is_none(), "nothing else does");
}

/// Repeats and Align to Path turn the blends in them, whose bars then make the most steps there can be.
#[test]
fn pngs_count_the_steps_of_blends_that_a_repeat_or_align_to_path_turns() {
    use vectorcraft_doc::{BlendOrientation, BlendSpacing, RepeatSpec};

    let bars = || blend(3, vec![turned_bar(1, 0.0), turned_bar(2, 3000.0)], BlendSpacing::SmoothColor);
    let doc = Clipboard::default().to_document();
    // The blend, its two keys and its steps.
    let most = 3 + 1000;
    let radial = RepeatSpec::radial(vec![Arc::new(bars())], 3, Some(40.0));
    assert_eq!(radial.instances(Some(&doc)), 3);
    let radial = Node::new(NodeId(9002), NodeKind::Repeat(radial));
    // Each copy is a group of its own.
    assert_png_objects(&doc, &radial, true, 1 + 3 * (1 + most), "a Radial Repeat");

    let mut aligned = blend(9003, vec![bars(), small_square(4, 5000.0)], BlendSpacing::Steps(1));
    let NodeKind::Blend { spec, .. } = &mut aligned.kind else { panic!("a blend") };
    spec.orientation = BlendOrientation::AlignToPath;
    // The step counts as the larger key.
    assert_png_objects(&doc, &aligned, true, 1 + most + 1 + most, "Align to Path");
}

/// The steps that turned pairs of keys ask for are counted one pair at a time, and all of them together as no
/// more than a blend makes.
#[test]
fn pngs_count_no_more_steps_than_a_turned_blend_can_make() {
    use vectorcraft_doc::BlendSpacing;
    use vectorcraft_doc::blend::MAX_BLEND_STEPS;

    // Each of the 101 pairs asks for 1,000 steps.
    let bars: Vec<Node> = (0..102_u32).map(|k| turned_bar(100 + u64::from(k), if k % 2 == 0 { 0.0 } else { 3000.0 })).collect();
    let mut clip = doubling_symbols(0);
    clip.symbols[0].art = Arc::new(blend(3, bars, BlendSpacing::SmoothColor));
    clip.nodes[0].kind = NodeKind::SymbolInstance { symbol: "S0".into(), xf: craft_geom::rotate_deg(-45.0) };
    // The instance, the blend, its keys and its steps.
    assert_png_objects(&clip.to_document(), &clip.nodes[0], false, 2 + 102 + MAX_BLEND_STEPS as u64, "turned");
}

/// The steps of a blend in a Repeater count at the size of the copies.
#[test]
fn pngs_count_the_steps_of_a_blend_that_a_repeater_enlarges() {
    use vectorcraft_doc::{BlendSpacing, RepeatKind, RepeatSpec};

    // Keys 200 pt apart make 49 steps, and 399 in copies that fill 800 percent of their cells.
    let source = blend(3, vec![small_square(1, 0.0), small_square(2, 200.0)], BlendSpacing::Distance(4.0));
    let boundary = path(4, shapes::rectangle(Rect::new(-200.0, -150.0, 400.0, 160.0)), vec![]);
    let doc = Clipboard::default().to_document();
    for (content, steps) in [(100.0, 49), (800.0, 399)] {
        let mut spec = RepeatSpec::repeater(vec![Arc::new(source.clone())], Arc::new(boundary.clone()));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.content = content;
        let copies = spec.instances(Some(&doc)) as u64;
        assert!(copies > 1, "{copies} copies");
        // Each copy is a group of the blend, its keys and its steps. The boundary counts once.
        let objects = 1 + copies * (1 + 3 + steps) + 1;
        assert!(objects > 512, "a PNG counts at least 512 objects");
        assert_png_objects(&doc, &Node::new(NodeId(9002), NodeKind::Repeat(spec)), true, objects, &format!("{content} percent"));
    }
}

/// Each Template copy counts only the source it draws, at the size its area gives it.
#[test]
fn pngs_count_the_steps_of_a_blend_at_the_size_that_a_template_gives_it() {
    use vectorcraft_doc::repeater::RepeaterGeometry;
    use vectorcraft_doc::repeater_template::{RepeaterTemplate, TemplateArea};
    use vectorcraft_doc::{BlendSpacing, RepeatKind, RepeatSpec};

    let mut square = small_square(1, 0.0);
    square.name = Some("Square".into());
    // The blend makes 799 steps in an area of its own size.
    let mut blended = blend(4, vec![small_square(2, 0.0), small_square(3, 200.0)], BlendSpacing::Distance(0.25));
    blended.name = Some("Blend".into());
    let area = |name: &str, bounds| TemplateArea { name: name.into(), bounds };
    let areas = vec![area("Square", Rect::new(0.0, 0.0, 80.0, 80.0)), area("Blend", Rect::new(0.0, 100.0, 210.0, 110.0))];
    let boundary = path(5, shapes::rectangle(Rect::new(-300.0, -300.0, 300.0, 300.0)), vec![]);
    let mut spec = RepeatSpec::repeater(vec![Arc::new(square), Arc::new(blended)], Arc::new(boundary));
    let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    grid.geometry = RepeaterGeometry::Template;
    grid.template = RepeaterTemplate::new(areas).map(Box::new);
    let doc = Clipboard::default().to_document();
    let placements = spec.transforms_by_source(Some(&doc));
    let squares = placements.iter().filter(|(_, source)| *source == Some(0)).count() as u64;
    let blends = placements.iter().filter(|(_, source)| *source == Some(1)).count() as u64;
    assert!(squares > 0 && blends > 0);
    // Each copy counts as a group of its source. The boundary counts once.
    let objects = 1 + squares * (1 + 1) + blends * (1 + 3 + 799) + 1;
    assert_png_objects(&doc, &Node::new(NodeId(9002), NodeKind::Repeat(spec)), true, objects, "a Template");
}

/// A Repeater in a slanted symbol fits its sources to its slanted cells again, and a blend in them counts at the
/// size that they take there.
#[test]
fn pngs_count_the_steps_of_a_blend_in_a_repeater_of_a_slanted_symbol() {
    use vectorcraft_doc::{BlendSpacing, RepeatKind, RepeatSpec};

    // Keys 200 pt apart in cells three times as wide as the blend and as high as it is.
    let source = blend(3, vec![small_square(1, 0.0), small_square(2, 200.0)], BlendSpacing::Distance(4.0));
    let boundary = path(4, shapes::rectangle(Rect::new(-200.0, -150.0, 400.0, 160.0)), vec![]);
    let mut spec = RepeatSpec::repeater(vec![Arc::new(source)], Arc::new(boundary));
    let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    grid.extent_w *= 3.0;
    let mut clip = doubling_symbols(1);
    clip.symbols[0].art = Arc::new(Node::new(NodeId(5), NodeKind::Repeat(spec.clone())));
    let instance = |symbol: &str, xf: Affine| Node::new(NodeId(20), NodeKind::SymbolInstance { symbol: symbol.into(), xf });
    let (slant, turn, wide) = (Affine::new([1.0, 1.0, 0.0, 1.0, 0.0, 0.0]), craft_geom::rotate_deg(45.0), Affine::scale_non_uniform(2.0, 1.0));
    clip.symbols[1].art = Arc::new(instance("S0", turn));
    let doc = clip.to_document();
    // The slant turns the rows by 45 degrees, where the blend is lower than its cell by a factor of the square root
    // of 2, which the copies are enlarged by. The slant stretches by 1.62, which rounds up to 2^0.75, so the keys are
    // 200 * 2^1.25 pt apart. A turn in a symbol twice as wide slants too: the copies are 1.25 times as large, which
    // rounds up to 2^0.5, and the keys are 200 * 2^1.5 pt apart. The turned instance counts as an object of the art
    // and as the art it shows.
    for (what, n, placed, steps, more) in
        [("slanted", instance("S0", slant), slant, 118, 0), ("turned in a wide symbol", instance("S1", wide), wide * turn, 140, 2)]
    {
        let mut drawn = spec.clone();
        drawn.transform(placed, false);
        let copies = drawn.transforms_by_source(Some(&doc)).len() as u64;
        // The instance, the Repeater, a group of the blend, its keys and its steps for each copy, and the boundary.
        let objects = more + 2 + copies * (1 + 3 + steps) + 1;
        assert!(objects > 512, "a PNG counts at least 512 objects");
        assert_png_objects(&doc, &n, false, objects, what);
    }
}

/// A Repeater that is the source of another one in a slanted symbol lays its copies out for the slant and then for
/// the turned copy of the outer one, which gives it other cells than one placement by both.
#[test]
fn pngs_count_the_copies_of_a_repeater_in_a_turned_copy_of_a_slanted_one() {
    use vectorcraft_doc::pattern::place_art;
    use vectorcraft_doc::{RepeatKind, RepeatSpec};

    let boundary = |id: u64, bounds: Rect| Arc::new(path(id, shapes::rectangle(bounds), vec![]));
    let inner = RepeatSpec::repeater(vec![Arc::new(small_square(1, 0.0))], boundary(2, Rect::new(-101.0, -103.0, 102.0, 104.0)));
    let inner = Node::new(NodeId(3), NodeKind::Repeat(inner));
    let mut outer = RepeatSpec::repeater(vec![Arc::new(inner)], boundary(4, Rect::new(-400.0, -410.0, 400.0, 410.0)));
    let RepeatKind::Repeater(grid) = &mut outer.kind else { panic!("a Repeater") };
    grid.copy_rotation = 90.0;
    let mut clip = doubling_symbols(0);
    clip.symbols[0].art = Arc::new(Node::new(NodeId(5), NodeKind::Repeat(outer.clone())));
    let doc = clip.to_document();
    let slant = Affine::new([1.0, 1.0, 0.0, 1.0, 0.0, 0.0]);

    let mut drawn = outer.clone();
    drawn.transform(slant, false);
    let copies = drawn.transforms_by_source(Some(&doc));
    let (first, _) = copies[0];
    let made = |source: &Node, placed: Affine| {
        let mut copy = source.clone();
        place_art(&mut copy, placed, false);
        let NodeKind::Repeat(repeat) = &copy.kind else { panic!("a Repeater") };
        repeat.instances(Some(&doc)) as u64
    };
    let in_order = made(&drawn.repeated()[0], first);
    assert_ne!(in_order, made(&outer.repeated()[0], first * slant), "the cells differ from those of one placement");
    // The instance, the outer Repeater, a group of the inner one, its boundary, and a group of a square for each
    // of its copies, and the outer boundary.
    let objects = 2 + copies.len() as u64 * (1 + 1 + 2 * in_order + 1) + 1;
    assert!(objects > 512, "a PNG counts at least 512 objects");
    let instance = Node::new(NodeId(20), NodeKind::SymbolInstance { symbol: "S0".into(), xf: slant });
    assert_png_objects(&doc, &instance, false, objects, "a turned copy");
}

/// A step between a Repeater and a key of other proportions stretches the Repeater unevenly, so the blends in it
/// count the most steps there can be.
#[test]
fn pngs_count_the_most_steps_of_a_blend_in_a_repeater_that_a_step_stretches() {
    use vectorcraft_doc::{BlendSpacing, RepeatSpec};

    let doc = Clipboard::default().to_document();
    let source = blend(3, vec![small_square(1, 0.0), small_square(2, 200.0)], BlendSpacing::Distance(4.0));
    let boundary = path(4, shapes::rectangle(Rect::new(-200.0, -150.0, 400.0, 160.0)), vec![]);
    let spec = RepeatSpec::repeater(vec![Arc::new(source)], Arc::new(boundary));
    let copies = spec.instances(Some(&doc)) as u64;
    assert!(copies > 0);
    let wide = path(6, shapes::rectangle(Rect::new(1000.0, 0.0, 1700.0, 320.0)), vec![fill(Paint::solid(Color::BLACK))]);
    let keys = vec![Node::new(NodeId(5), NodeKind::Repeat(spec)), wide];
    // The Repeater, a group of the blend, its keys and its steps for each copy, and the boundary.
    let repeater = |steps: u64| 1 + copies * (1 + 3 + steps) + 1;
    let objects = 1 + repeater(49) + 1 + repeater(1000);
    assert_png_objects(&doc, &blend(7, keys, BlendSpacing::Steps(1)), true, objects, "stretched by a step");
}

/// A blend in a symbol counts the steps that Smooth Color makes in the colors that the instance gives its keys.
#[test]
fn pngs_count_the_steps_of_a_blend_in_the_colors_of_the_instance() {
    use super::budget::MAX_WAYS;
    use vectorcraft_doc::{BlendSpacing, SymbolOverride};

    // Bars 1 pt wide and 1,000 pt apart make 254 steps from black to white, half of them at half the
    // difference, and 999 in one color.
    let bar = |id: u64, x: f64, color: Color| path(id, shapes::rectangle(Rect::new(x, 0.0, x + 1.0, 10.0)), vec![fill(Paint::solid(color))]);
    let mut clip = doubling_symbols(1);
    clip.symbols[0].art = Arc::new(blend(3, vec![bar(1, 0.0, Color::BLACK), bar(2, 1000.0, Color::WHITE)], BlendSpacing::SmoothColor));
    let red = |level: f32| Color::Rgb { r: level, g: 0.0, b: 0.0 };
    let plain = Node::new(NodeId(20), NodeKind::SymbolInstance { symbol: "S0".into(), xf: Affine::IDENTITY });
    let stained = |color: Color, opacity: f32| {
        let mut stain = FillLayer::new(Paint::solid(color));
        stain.opacity = opacity;
        let mut instance = plain.clone();
        instance.appearance = Appearance { items: vec![AppearanceItem::Fill(stain)], ..Default::default() }.into();
        instance
    };
    let mut tinted = plain.clone();
    tinted.extras_mut().symbol_overrides = vec![SymbolOverride { fill: Some(Paint::solid(red(1.0))), tint: Some(1.0), ..Default::default() }];

    let doc = clip.to_document();
    for (what, instance, steps) in [("stained", stained(red(1.0), 1.0), 999), ("tinted", tinted, 999)] {
        // The instance, the blend, its keys and its steps.
        assert_png_objects(&doc, &instance, false, 4 + steps, what);
    }

    // Past the limit, the art counts the most steps that it can have in any colors.
    let past = 6;
    let instances = (0..MAX_WAYS + past).map(|k| Arc::new(stained(red(k as f32 / 100.0), 0.5))).collect();
    clip.symbols[1].art = Arc::new(Node::group(NodeId(11), instances));
    let (each, past) = (MAX_WAYS as u64, past as u64);
    // The outer instance, the group, and each instance in it as an object and as the art it shows.
    let objects = 2 + each + past + each * (4 + 127) + past * (4 + 999);
    assert_png_objects(&clip.to_document(), &clip.nodes[0], false, objects, "many stains");
}

/// Instances that a stain gives one color are spaced by distance as the keys of a blend, also in art with more
/// stains than are counted one by one.
#[test]
fn pngs_count_the_steps_between_instances_that_a_stain_gives_one_color() {
    use super::budget::MAX_WAYS;
    use vectorcraft_doc::blend::blend_steps;
    use vectorcraft_doc::{BlendSpacing, BlendSpec};

    let stained = |id: u64, symbol: &str, x: f64, color: Color| {
        let mut n = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::translate((x, 0.0)) });
        n.appearance = Appearance { items: vec![fill(Paint::solid(color))], ..Default::default() }.into();
        n
    };
    let keys = |colors: [Color; 2]| [stained(1, "S0", 0.0, colors[0]), stained(2, "S0", 10_000.0, colors[1])];
    let [apart, alike] = [[Color::BLACK, Color::WHITE], [Color::BLACK, Color::BLACK]]
        .map(|colors| blend_steps(&keys(colors).map(Arc::new), &BlendSpec { spacing: BlendSpacing::SmoothColor, ..BlendSpec::default() })[0]);
    assert!(alike > apart, "{alike} steps in one color and {apart} in two");

    let mut clip = doubling_symbols(2);
    clip.symbols[1].art = Arc::new(blend(3, keys([Color::BLACK, Color::WHITE]).to_vec(), BlendSpacing::SmoothColor));
    let each = MAX_WAYS as u64 + 6;
    let instances = (0..each).map(|k| Arc::new(stained(100 + k, "S1", 0.0, Color::Rgb { r: k as f32 / 100.0, g: 0.0, b: 0.0 }))).collect();
    clip.symbols[2].art = Arc::new(Node::group(NodeId(12), instances));
    // Each key and step is an instance that shows a group of a square.
    let drawn = 2 + alike as u64;
    // The outer instance and the group, and each instance in it with the group of its art, the blend, and the keys
    // and steps.
    let objects = 2 + each * (1 + 1 + 1 + 3 * drawn);
    assert_png_objects(&clip.to_document(), &clip.nodes[0], false, objects, "stained instances");
}

/// Each copy of a Repeater that places one source at a time counts the one that it draws, in any order of the
/// sources and whether or not one of them holds a blend.
#[test]
fn pngs_count_the_one_source_that_each_repeater_copy_draws() {
    use vectorcraft_doc::repeater::BackdropSample;
    use vectorcraft_doc::repeater_sources::SourceSelection;
    use vectorcraft_doc::{BlendSpacing, RepeatKind, RepeatSpec};

    let doc = Clipboard::default().to_document();
    let boundary = Arc::new(path(4, shapes::rectangle(Rect::new(-200.0, -150.0, 400.0, 160.0)), vec![]));
    let squares = Node::group(NodeId(3), (0..51_u32).map(|k| Arc::new(small_square(100 + u64::from(k), 4.0 * f64::from(k)))).collect());
    let blended = blend(3, vec![small_square(1, 0.0), small_square(2, 200.0)], BlendSpacing::Distance(4.0));
    // Black over the left half of the boundary, and white over the right one.
    let halves = Affine::translate((-200.0, -150.0)) * Affine::scale_non_uniform(300.0, 310.0);
    let sample = Arc::new(BackdropSample::new(2, 1, halves, vec![[0; 3], [255; 3]]).unwrap());
    let orders = [SourceSelection::Cycle, SourceSelection::Random, SourceSelection::Backdrop];
    for (art, large) in [("squares", squares), ("a blend", blended)] {
        for order in orders {
            let what = format!("{art}, {order:?}");
            let mut spec = RepeatSpec::repeater(vec![Arc::new(small_square(5, 0.0)), Arc::new(large.clone())], boundary.clone());
            let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
            grid.source_selection = order;
            grid.backdrop.sample = Some(sample.clone());
            let placements = spec.transforms_by_source(Some(&doc));
            let [small, large] = [0, 1].map(|index| placements.iter().filter(|(_, source)| *source == Some(index)).count() as u64);
            assert!(small > 0 && large > 0, "{what}: {small} and {large} copies");
            assert_eq!(small + large, placements.len() as u64, "{what}");
            // The blend counts as itself, two keys and 49 steps, and the group as itself and its members.
            let objects = 1 + small * (1 + 1) + large * (1 + 52) + 1;
            assert!(objects > 512, "a PNG counts at least 512 objects");
            assert_png_objects(&doc, &Node::new(NodeId(9002), NodeKind::Repeat(spec)), true, objects, &what);
        }
    }
}

/// Copies that a Repeater paints in one sampled color space the steps of a Smooth Color blend by distance,
/// also when the blend is in a symbol.
#[test]
fn pngs_count_the_steps_by_distance_of_a_blend_in_one_sampled_color() {
    use vectorcraft_doc::repeater::BackdropMode;
    use vectorcraft_doc::{BlendSpacing, RepeatKind, RepeatSpec};

    // Bars 1 pt wide and 1,000 pt apart make 254 steps from black to white, and 999 in one color.
    let bar = |id: u64, x: f64, color: Color| path(id, shapes::rectangle(Rect::new(x, 0.0, x + 1.0, 10.0)), vec![fill(Paint::solid(color))]);
    let source = blend(3, vec![bar(1, 0.0, Color::BLACK), bar(2, 1000.0, Color::WHITE)], BlendSpacing::SmoothColor);
    let mut clip = doubling_symbols(0);
    clip.symbols[0].art = Arc::new(source.clone());
    let mut instance = clip.nodes[0].clone();
    let doc = clip.to_document();
    let boundary = Arc::new(path(4, shapes::rectangle(Rect::new(-1200.0, -20.0, 2200.0, 30.0)), vec![]));
    let repeater = |source: &Node, content: f64, colorizer: BackdropMode| {
        let mut spec = RepeatSpec::repeater(vec![Arc::new(source.clone())], boundary.clone());
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.content = content;
        grid.backdrop.colorizer = colorizer;
        let copies = spec.transforms_by_source(Some(&doc)).len() as u64;
        assert!(copies > 0);
        (Node::new(NodeId(9002), NodeKind::Repeat(spec)), copies)
    };
    for (content, colorizer, steps) in
        [(100.0, BackdropMode::None, 254), (100.0, BackdropMode::BackdropContent, 999), (10.0, BackdropMode::BackdropContent, 999)]
    {
        let (n, copies) = repeater(&source, content, colorizer);
        // Each copy is a group of the blend, its keys and its steps. The boundary counts once.
        assert_png_objects(&doc, &n, true, 1 + copies * (1 + 3 + steps) + 1, &format!("{content} percent, {steps} steps"));
    }

    // Each copy shows the instance, the blend, its keys and its steps.
    let (n, copies) = repeater(&instance, 100.0, BackdropMode::BackdropContent);
    assert_png_objects(&doc, &n, false, copies * (4 + 999), "an instance in a Repeater");

    // An expanded copy keeps its color on the instance.
    instance.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));
    assert_png_objects(&doc, &instance, false, 4 + 999, "an instance with a sampled color");
}

/// Type "A" followed by an inline graphic of symbol "S0" at `size` points, placed by `xf`.
fn type_with_graphic(id: u64, doc: &vectorcraft_doc::Document, size: f64, xf: Affine) -> Node {
    let mut text = TextObject::point(Point::ZERO, "A", CharStyle::default());
    text.runs.push(TextRun::inline(vectorcraft_doc::InlineArt::new("S0"), CharStyle { size, ..CharStyle::default() }));
    text.xf = xf;
    assert!(doc.resolve_text_inline(&mut text));
    Node::new(NodeId(id), NodeKind::Text(Box::new(text)))
}

/// The steps of a blend in the symbol of an inline graphic count at the size and angle that the type and its
/// transform give the graphic.
#[test]
fn pngs_count_the_steps_of_a_blend_in_an_inline_graphic_at_its_size_in_the_type() {
    use vectorcraft_doc::BlendSpacing;

    // Keys 200 pt apart and 10 pt high.
    let mut clip = doubling_symbols(0);
    clip.symbols[0].art = Arc::new(blend(3, vec![small_square(1, 0.0), small_square(2, 200.0)], BlendSpacing::Distance(4.0)));
    let doc = clip.to_document();
    // A graphic is as high as its characters are large, so this one is 8 times its symbol's size.
    let text = type_with_graphic(9003, &doc, 80.0, Affine::scale(2.0));
    // The keys are 3,200 pt apart. With the group that holds the art, the blend and its two keys.
    assert_png_objects(&doc, &text, false, 4 + 799, "an inline graphic");

    clip.symbols[0].art = Arc::new(blend(3, vec![turned_bar(1, 0.0), turned_bar(2, 3000.0)], BlendSpacing::SmoothColor));
    let doc = clip.to_document();
    // The art is about 2,200 pt high, so the graphic is larger than its symbol.
    let text = type_with_graphic(9003, &doc, 80.0, craft_geom::rotate_deg(-45.0) * Affine::scale(100.0));
    assert_png_objects(&doc, &text, false, 4 + 1000, "an inline graphic in turned type");
}

/// Type in the keys of a blend is counted for the keys and for the steps on both sides of each, and is laid
/// out once for all of them.
#[test]
fn counting_a_blend_of_type_lays_out_each_key_once() {
    use super::budget::SymbolBudget;
    use vectorcraft_doc::BlendSpacing;

    let mut clip = doubling_symbols(0);
    clip.symbols[0].art = Arc::new(blend(3, vec![small_square(1, 0.0), small_square(2, 200.0)], BlendSpacing::Steps(2)));
    let doc = clip.to_document();
    let keys = (0..3_u32).map(|k| type_with_graphic(9010 + u64::from(k), &doc, 12.0, Affine::translate((0.0, 50.0 * f64::from(k))))).collect();
    let n = blend(9000, keys, BlendSpacing::Steps(2));
    let mut budget = SymbolBudget::default();
    // Each of the three keys and four steps shows a group, the blend in it and the two keys of that.
    assert_eq!(budget.room_for(&doc, &n), Ok(7 * 4));
    assert_eq!(budget.layouts, 3);
}

/// Repeaters in the keys of a blend are laid out once each for the sizes of their copies.
#[test]
fn counting_a_blend_of_repeaters_lays_out_each_key_once() {
    use super::budget::SymbolBudget;
    use vectorcraft_doc::{BlendSpacing, RepeatSpec};

    let doc = doubling_symbols(0).to_document();
    let instance = |id: u64, x: f64| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "S0".into(), xf: Affine::translate((x, 0.0)) });
    let boundary = Arc::new(path(4, shapes::rectangle(Rect::new(-30.0, -30.0, 80.0, 30.0)), vec![]));
    let source = Arc::new(blend(3, vec![instance(1, 0.0), instance(2, 50.0)], BlendSpacing::Steps(2)));
    let spec = RepeatSpec::repeater(vec![source], boundary);
    let copies = spec.instances(Some(&doc)) as u64;
    assert!(copies > 0);
    let keys = [9010, 9011, 9012].map(|id| Node::new(NodeId(id), NodeKind::Repeat(spec.clone()))).to_vec();
    let mut budget = SymbolBudget::default();
    // Three keys and four steps, each with the copies of two keys and two steps that show 2 objects.
    assert_eq!(budget.room_for(&doc, &blend(9000, keys, BlendSpacing::Steps(2))), Ok(7 * copies * 4 * 2));
    assert_eq!(budget.layouts, 3);
}

#[test]
fn counting_a_repeater_of_plain_blended_paths_skips_layout() {
    use super::budget::SymbolBudget;
    use vectorcraft_doc::{BlendSpacing, RepeatSpec};

    let doc = Clipboard::default().to_document();
    let source = Arc::new(blend(3, vec![small_square(1, 0.0), small_square(2, 50.0)], BlendSpacing::Steps(2)));
    let boundary = Arc::new(path(4, shapes::rectangle(Rect::new(-30.0, -30.0, 80.0, 30.0)), vec![]));
    let repeat = Node::new(NodeId(9000), NodeKind::Repeat(RepeatSpec::repeater(vec![source], boundary)));
    let mut budget = SymbolBudget::default();
    assert_eq!(budget.room_for(&doc, &repeat), Ok(0));
    assert_eq!(budget.layouts, 0);
}

/// Type that changes between two counts is laid out for each of them.
#[test]
fn the_graphics_of_changed_type_count_at_their_new_size() {
    use super::budget::SymbolBudget;
    use vectorcraft_doc::BlendSpacing;

    let mut clip = doubling_symbols(1);
    let instance = |id: u64, x: f64| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "S1".into(), xf: Affine::translate((x, 0.0)) });
    clip.symbols[1].art = Arc::new(small_square(1, 0.0));
    clip.symbols[0].art = Arc::new(blend(3, vec![instance(1, 0.0), instance(2, 200.0)], BlendSpacing::Distance(4.0)));
    let doc = clip.to_document();
    let mut text = type_with_graphic(9003, &doc, 10.0, Affine::IDENTITY);
    let mut kept = SymbolBudget::default();
    let small = kept.room_for(&doc, &text).unwrap();
    let NodeKind::Text(t) = &mut text.kind else { panic!("type") };
    t.runs.last_mut().unwrap().style.size = 80.0;
    let large = kept.room_for(&doc, &text).unwrap();
    assert!(small < large, "{small} objects, {large} when larger");
    let mut fresh = SymbolBudget::default();
    assert_eq!(fresh.room_for(&doc, &text), Ok(large));
}

/// A blend in a symbol placed larger than the scales a PNG counts by has the most steps its spacing can
/// make, also when it is in an instance that is small again.
#[test]
fn pngs_count_the_most_steps_of_a_blend_in_a_symbol_placed_past_the_largest_scale() {
    use vectorcraft_doc::BlendSpacing;

    // Keys a millionth of a point apart are 1,000 pt apart at this scale.
    let xf = Affine::scale(1e9);
    let mut clip = doubling_symbols(1);
    clip.symbols[0].art = Arc::new(blend(3, vec![small_square(1, 0.0), small_square(2, 1e-6)], BlendSpacing::Distance(1.0)));
    clip.nodes[0].kind = NodeKind::SymbolInstance { symbol: "S0".into(), xf };
    // The instance, the blend, its two keys and its steps.
    assert_png_objects(&clip.to_document(), &clip.nodes[0], false, 4 + 1000, "large");

    clip.symbols[1].art = Arc::new(Node::new(NodeId(11), NodeKind::SymbolInstance { symbol: "S0".into(), xf: Affine::scale(1e-9) }));
    clip.nodes[0].kind = NodeKind::SymbolInstance { symbol: "S1".into(), xf };
    // With both instances, the inner one also as an object of the art.
    assert_png_objects(&clip.to_document(), &clip.nodes[0], false, 6 + 1000, "small in large");
}

/// A shown member of an Intertwine group counts once more for each area where it is raised above the
/// others. In a PNG each raised part is a group of its area, with the anchor points that has, and a copy
/// of the member.
#[test]
fn the_symbol_art_limit_counts_the_raised_parts_of_intertwined_objects() {
    let clip = doubling_symbols(3);
    let area = |x: f64| shapes::rectangle(Rect::new(x, 0.0, x + 5.0, 5.0));
    let mut raised = clip.nodes[0].clone();
    raised.extras_mut().intertwine = Some(Box::new(area(0.0)));
    raised.extras_mut().intertwine_tiers = vec![area(10.0)];
    let mut hidden = raised.clone();
    hidden.visible = false;
    let n = Node::new(NodeId(9001), NodeKind::Intertwine { children: vec![Arc::new(raised), Arc::new(hidden)] });

    let mut budget = super::budget::SymbolBudget::with_room(u64::MAX);

    assert_eq!(budget.room_for(&clip.to_document(), &n), Ok(4 * S3_OBJECTS));

    let detailed = shapes::polygon(Point::new(5.0, 5.0), 5.0, 640, 0.0);
    for (what, area, objects) in [("raised squares", area(0.0), 1 + 200 * (1 + 3)), ("detailed areas", detailed, 1 + 200 * (1 + 3 + 640 / 32))] {
        let squares = (0..200).map(|i| {
            let mut square = small_square(i + 1, 0.0);
            square.extras_mut().intertwine = Some(Box::new(area.clone()));
            Arc::new(square)
        });
        let n = Node::new(NodeId(9001), NodeKind::Intertwine { children: squares.collect() });
        assert_png_objects(&clip.to_document(), &n, true, objects, what);
    }
}

/// PNG work excludes disabled masks, while retained symbol art includes them.
#[test]
fn disabled_masks_only_cost_room_when_retained() {
    use super::budget::{NoRoom, SymbolBudget};
    use vectorcraft_doc::{MAX_SYMBOL_NODES, OpacityMask};

    let mut clip = doubling_symbols(3);
    let mut masked = Node::group(NodeId(9001), vec![]);
    let mut mask = OpacityMask::new(clip.nodes[0].clone(), true);
    mask.disabled = true;
    masked.extras_mut().mask = Some(Box::new(mask));
    let doc = clip.to_document();
    let mut budget = SymbolBudget::with_room(S3_OBJECTS);
    assert_eq!(budget.room_for(&doc, &masked), Ok(S3_OBJECTS));
    // An exhausted PNG budget still accepts a disabled mask.
    budget.spend(S3_OBJECTS).unwrap();
    budget.give_back(MAX_SYMBOL_NODES);
    assert_eq!(budget.fallback(&doc, &masked, true, false), Ok(()));
    masked.extras_mut().mask.as_mut().unwrap().disabled = false;
    assert_eq!(budget.fallback(&doc, &masked, true, false), Err(NoRoom));

    let hidden = Node::group(NodeId(9002), vec![clip.symbols[0].art.clone(); 1024]);
    let mut mask = OpacityMask::new(hidden, true);
    mask.disabled = true;
    let mut art = (*clip.symbols[0].art).clone();
    art.extras_mut().mask = Some(Box::new(mask));
    clip.symbols[0].art = Arc::new(art);
    let doc = clip.to_document();
    let mut budget = SymbolBudget::with_room(MAX_SYMBOL_NODES - 512);
    budget.spend(MAX_SYMBOL_NODES - 512).unwrap();
    budget.give_back(MAX_SYMBOL_NODES - 512);
    budget.spend(MAX_SYMBOL_NODES - 512).unwrap();
    assert!(budget.room_for(&doc, &clip.nodes[0]).is_err());
    assert_eq!(budget.fallback(&doc, &clip.nodes[0], true, false), Ok(()));
    assert_eq!(budget.fallback(&doc, &clip.nodes[0], true, false), Err(NoRoom));
}

/// The copies of a Repeater are counted as the document lays them out, with the size of the art of
/// the symbols in it.
#[test]
fn the_symbol_art_limit_counts_repeater_placements_with_document_bounds() {
    use vectorcraft_doc::repeater::RepeaterGeometry;
    use vectorcraft_doc::repeater_template::{RepeaterTemplate, TemplateArea};
    use vectorcraft_doc::{RepeatKind, RepeatSpec};

    let mut clip = doubling_symbols(0);
    clip.symbols[0].art = Arc::new(path(1, line((0.0, 0.0), (10.0, 0.0)), vec![]));
    let doc = clip.to_document();
    let mut source = clip.nodes.pop().unwrap();
    source.name = Some("Tile".into());
    let bounds = Rect::new(-4.0, -4.0, 4.0, 4.0);
    let boundary = Arc::new(path(2, shapes::rectangle(bounds), vec![]));
    let mut spec = RepeatSpec::repeater(vec![Arc::new(source.clone())], boundary);
    let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    (grid.geometry, grid.clipped) = (RepeaterGeometry::Template, false);
    grid.template = RepeaterTemplate::new(vec![TemplateArea { name: "Tile".into(), bounds }]).map(Box::new);
    // The template fits the placeholder square. The symbol's line has no height to fit.
    let count = spec.instances(Some(&doc));
    assert_eq!((count, spec.instances(None)), (0, 1));
    let mut budget = super::budget::SymbolBudget::with_room(2);
    assert_eq!(budget.room_for(&doc, &source), Ok(2));
    let repeat = Node::new(NodeId(9002), NodeKind::Repeat(spec));
    assert_eq!(budget.room_for(&doc, &repeat), Ok(count as u64 * 2));
}

/// Finding out what images an object adds leaves the payload as it is, and counts each file that
/// the payload does not have yet once.
#[test]
fn measuring_the_images_of_an_object_adds_nothing_to_the_payload() {
    let mut clip = sample();
    let image = clip.nodes.pop().unwrap();
    let brand = Paint::Solid { color: Color::cmyk(0.1, 0.8, 0.6, 0.0), swatch: Some("Brand".into()), tint: 1.0 };
    let square = path(20, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), vec![fill(brand)]);
    let art = [square, image.clone(), image];
    clip.nodes.clear();
    let mut w = super::write::Writer::new(&clip, usize::MAX);

    for _ in 0..2 {
        assert_eq!(w.core_image_bytes(&art), Some(fixtures::PNG_2X2.len()));
        assert_eq!((w.images.len(), w.payload.swatches.len()), (0, 0));
    }

    let mut lost = vec![];
    let nodes: Vec<CoNode> = art.iter().filter_map(|n| w.node(n, false, super::write::Mode::Core, &mut lost)).collect();
    assert_eq!((nodes.len(), lost.len()), (3, 0));
    assert_eq!((w.images.len(), w.payload.swatches.len()), (1, 1));
    assert_eq!(w.core_image_bytes(&art), Some(0));
    assert_eq!((w.images.len(), w.payload.swatches.len()), (1, 1));

    let mut faded = art[0].clone();
    faded.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
    assert_eq!(w.core_image_bytes(&[faded]), None, "the core has no effects");
}

/// A 10 pt square at `x` painted with the global swatch "Brand", and one beside it that is black, or
/// with `lost` has a fill with a blending mode of its own, which the core cannot carry.
fn brand_and_black(id: u64, x: f64, lost: bool) -> [Node; 2] {
    let square = |id: u64, x: f64, item: AppearanceItem| path(id, shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), vec![item]);
    let brand = Paint::Solid { color: Color::rgb(0.9, 0.2, 0.1), swatch: Some("Brand".into()), tint: 1.0 };
    let mut black = FillLayer::new(Paint::solid(Color::BLACK));
    if lost {
        black.blend = BlendMode::Multiply;
    }
    [square(id, x, fill(brand)), square(id + 1, x + 15.0, AppearanceItem::Fill(black))]
}

fn brand_swatch() -> Swatch {
    Swatch { name: "Brand".into(), paint: Paint::solid(Color::rgb(0.9, 0.2, 0.1)), global: true, spot: false }
}

fn swatch_names(payload: &Payload) -> Vec<&str> {
    payload.swatches.iter().map(|s| s.name.as_str()).collect()
}

/// A Repeat of an image 10 pt wide and [`brand_and_black`], with the image and the square with the
/// swatch as objects of their own, the resources of them all, and the bytes of the image's file. The
/// format has no Repeats, so its members are in its fallback only.
fn repeat_of_image_and_squares(lost: bool) -> (Node, [Node; 2], Clipboard, Vec<u8>) {
    let source = noise_png(128);
    let blob = ImageBlob::png(source.clone());
    let key = blob.content_key();
    let image = |id: u64| {
        let xf = Affine::scale(10.0 / 128.0);
        let image = ImageObject { key: key.clone(), width: 128, height: 128, xf, link: None, placement: Default::default(), pixels: None };
        Node::new(NodeId(id), NodeKind::Image(Box::new(image)))
    };
    let [brand, black] = brand_and_black(2, 15.0, lost);
    let members = vec![Arc::new(image(1)), Arc::new(brand), Arc::new(black)];
    let repeat = Node::new(NodeId(4), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::radial(members, 3, Some(40.0))));
    let [brand, _] = brand_and_black(11, 15.0, lost);
    let own = [image(10), brand];
    let clip = Clipboard { images: [(key, blob)].into(), swatches: vec![brand_swatch()], ..Clipboard::default() };
    (repeat, own, clip, source)
}

/// The image and the swatch in the objects that Object › Expand makes of a Repeat are in the copy
/// while those objects are its fallback. When a PNG of the Repeat takes their place, only the PNG is.
#[test]
fn a_dropped_fallback_leaves_no_image_or_swatch_in_the_copy() {
    for lost in [false, true] {
        let (repeat, _, resources, source) = repeat_of_image_and_squares(lost);
        let payload = to_objects(&Clipboard { nodes: vec![repeat], ..resources });

        let [node] = &payload.nodes[..] else { panic!("one object: {:?}", payload.nodes) };
        assert_eq!(matches!(node.fallback, Some(Fallback::Image { .. })), lost, "lost {lost}");
        assert_eq!(payload.assets.len(), 1, "lost {lost}");
        assert_eq!(payload.assets.iter().filter(|(_, file)| file.bytes == source).count(), usize::from(!lost), "lost {lost}");
        assert_eq!(swatch_names(&payload), if lost { vec![] } else { vec!["Brand"] }, "lost {lost}");
    }
}

/// An image and a swatch that other objects use are in the copy once, and those objects refer to them,
/// whether they come before or after an object whose dropped fallback used the same ones. The files of
/// the color profiles come before those of the images.
#[test]
fn a_dropped_fallback_keeps_the_images_and_swatches_of_other_objects() {
    use vectorcraft_color::cms;

    for repeat_first in [false, true] {
        let (repeat, [image, brand], resources, source) = repeat_of_image_and_squares(true);
        let nodes = if repeat_first { vec![repeat, image, brand] } else { vec![image, brand, repeat] };
        let source_profiles = Some([cms::DISPLAY_P3.into(), cms::working_settings().cmyk]);
        let payload = to_objects(&Clipboard { nodes, source_profiles, ..resources });

        let profiles = payload.assets.iter().filter(|(_, file)| file.mime == "application/vnd.iccprofile").count();
        assert!(profiles > 0, "Repeat first: {repeat_first}");
        assert_eq!((payload.assets.len() - profiles, swatch_names(&payload)), (2, vec!["Brand"]), "Repeat first: {repeat_first}");
        let from_source = |asset| payload.assets.get(asset).unwrap().bytes == source;
        let mut seen = [0; 3];
        for node in &payload.nodes {
            match &node.kind {
                CoKind::Image(image) => {
                    seen[0] += 1;
                    assert!(from_source(image.asset), "Repeat first: {repeat_first}");
                }
                CoKind::Path(path) => {
                    seen[1] += 1;
                    let [CoPaint::Solid(solid)] = &path.fills[..] else { panic!("one color: {:?}", path.fills) };
                    let swatch = solid.swatch.map(|id| payload.swatches[id.0 as usize].name.as_str());
                    assert_eq!(swatch, Some("Brand"), "Repeat first: {repeat_first}");
                }
                _ => {
                    seen[2] += 1;
                    let Some(Fallback::Image { asset, .. }) = node.fallback else { panic!("a PNG: {:?}", node.fallback) };
                    assert!(!from_source(asset), "Repeat first: {repeat_first}");
                }
            }
        }
        assert_eq!(seen, [1, 1, 1], "Repeat first: {repeat_first}");
    }
}

/// The files of a dropped fallback do not count toward the size a copy can have, also when they are
/// larger than that on their own: the copy only needs room for the PNG that takes their place.
#[test]
fn a_dropped_fallback_takes_no_room_in_the_copy() {
    let (repeat, _, resources, source) = repeat_of_image_and_squares(true);
    let clip = Clipboard { nodes: vec![repeat], ..resources };
    let payload = to_objects(&clip);
    let Some(Fallback::Image { asset, .. }) = payload.nodes[0].fallback else { panic!("a PNG: {:?}", payload.nodes[0].fallback) };
    let png = payload.assets.get(asset).unwrap().bytes.len();
    assert!(source.len() > png, "the image has {} bytes and the PNG {png}", source.len());

    for (limit, fits) in [(source.len() + png - 1, true), (png, true), (png - 1, false)] {
        assert_eq!(super::to_objects_with_limit(&clip, limit).is_some(), fits, "{limit} bytes, with a PNG of {png}");
    }
}

/// A Repeat too large for a PNG copies as its members while their image fits. When it does not, the copy
/// goes without this format, so the members are never missing from what it holds.
#[test]
fn a_dropped_fallback_that_no_image_replaces_leaves_the_format_out() {
    let (mut repeat, _, resources, source) = repeat_of_image_and_squares(false);
    let NodeKind::Repeat(spec) = &mut repeat.kind else { panic!("a Repeat") };
    *spec = vectorcraft_doc::RepeatSpec::radial(spec.source.clone(), 3, Some(500_000.0));
    let clip = Clipboard { nodes: vec![repeat], ..resources };

    let payload = super::to_objects_with_limit(&clip, source.len()).expect("the image fits");
    assert!(matches!(payload.nodes[0].fallback, Some(Fallback::Nodes(_))), "{:?}", payload.nodes[0].fallback);
    assert!(super::to_objects_with_limit(&clip, source.len() - 1).is_none());
}

/// A Repeat of a distorted image that is too large for a PNG copies with the pictures of its members as
/// drawn while those fit. When they do not, the copy goes without this format, so the members are never
/// missing from what it holds.
#[test]
fn distorted_images_that_do_not_fit_and_no_image_replaces_leave_the_format_out() {
    let mut clip = group_with_distorted_images(&[Rect::new(0.0, 0.0, 100.0, 80.0)]);
    let image = clip.nodes[0].children().unwrap()[1].clone();
    assert!(image.is_distorted_image());
    let spec = vectorcraft_doc::RepeatSpec::radial(vec![image], 3, Some(500_000.0));
    clip.nodes = vec![Node::new(NodeId(9001), NodeKind::Repeat(spec))];

    let payload = to_objects(&clip);
    assert!(matches!(payload.nodes[0].fallback, Some(Fallback::Nodes(_))), "{:?}", payload.nodes[0].fallback);
    let size: usize = payload.assets.iter().map(|(_, asset)| asset.bytes.len()).sum();
    assert!(size > 0);

    for (limit, fits) in [(size, true), (size - 1, false), (0, false)] {
        assert_eq!(super::to_objects_with_limit(&clip, limit).is_some(), fits, "{limit} of {size} bytes");
    }
}

/// A group too large for a PNG, with an effect of its own, copies with the pictures of its distorted
/// images under that effect while those fit. When they do not, the copy goes without this format, so the
/// group never pastes without its effect.
#[test]
fn a_group_with_an_effect_whose_distorted_images_do_not_fit_leaves_the_format_out() {
    let mut clip = group_with_distorted_images(&[Rect::new(0.0, 0.0, 100.0, 80.0)]);
    let group = &mut clip.nodes[0];
    let far = path(3, shapes::rectangle(Rect::new(1_000_000.0, 0.0, 1_000_010.0, 10.0)), vec![fill(Paint::solid(Color::BLACK))]);
    group.children_mut().unwrap().push(Arc::new(far));
    group.appearance.items.clear();
    // Half the size, so the picture for the group is not the one that its member has as a fallback.
    group.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"scaleH": 50, "scaleV": 50}), visible: true });

    let payload = to_objects(&clip);
    assert!(matches!(payload.nodes[0].fallback, Some(Fallback::Nodes(_))), "{:?}", payload.nodes[0].fallback);
    let sizes: Vec<usize> = payload.assets.iter().map(|(_, asset)| asset.bytes.len()).collect();
    let [source, member, scaled] = sizes[..] else { panic!("three files: {sizes:?}") };

    let enough = source + member + scaled;
    for (limit, fits) in [(enough, true), (enough - 1, false), (source + member, false)] {
        assert_eq!(super::to_objects_with_limit(&clip, limit).is_some(), fits, "{limit} of {enough} bytes");
    }
}

/// The same when the distorted images are more than 16, or larger than their pictures may be: a group
/// with an effect of its own and a Repeat, both too large for a PNG, leave this format out. A group that
/// loses nothing without its fallback keeps it: a fill of its own paints none of its images.
#[test]
fn distorted_images_past_the_limits_on_their_pictures_leave_the_format_out() {
    let sized = |width: f64, height: f64| Rect::new(0.0, 0.0, width, height);
    for (what, boxes, fits) in [
        ("16 images", vec![sized(20.0, 10.0); 16], true),
        ("17 images", vec![sized(20.0, 10.0); 17], false),
        ("4000 pixels wide", vec![sized(2000.0, 10.0)], true),
        ("4200 pixels wide", vec![sized(2100.0, 10.0)], false),
        ("two of 4000 by 200 pixels", vec![sized(2000.0, 100.0); 2], true),
        ("two of 4000 by 2200 pixels", vec![sized(2000.0, 1100.0); 2], false),
    ] {
        let mut clip = group_with_distorted_images(&boxes);
        let group = &mut clip.nodes[0];
        let far = path(100, shapes::rectangle(Rect::new(1_000_000.0, 0.0, 1_000_010.0, 10.0)), vec![fill(Paint::solid(Color::BLACK))]);
        group.children_mut().unwrap().push(Arc::new(far));
        let mut painted = clip.clone();
        clip.nodes[0].appearance.items.clear();
        clip.nodes[0].appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true });

        let payload = super::to_objects_with_limit(&clip, usize::MAX);
        assert_eq!(payload.is_some(), fits, "{what} under an effect");
        assert!(payload.is_none_or(|p| matches!(p.nodes[0].fallback, Some(Fallback::Nodes(_)))), "{what} under an effect");

        painted.nodes[0].children_mut().unwrap().retain(|c| c.is_distorted_image());
        let mut away = (*painted.nodes[0].children().unwrap()[0]).clone();
        away.id = NodeId(101);
        away.transform(Affine::translate((1_000_000.0, 0.0)), true);
        painted.nodes[0].children_mut().unwrap().push(Arc::new(away));
        assert!(super::to_objects_with_limit(&painted, usize::MAX).is_some(), "{what} under a fill that paints none of them");
    }

    let small = group_with_distorted_images(&[sized(20.0, 10.0)]);
    let image = small.nodes[0].children().unwrap()[1].clone();
    for (copies, fits) in [(16, true), (17, false)] {
        let spec = vectorcraft_doc::RepeatSpec::radial(vec![image.clone()], copies, Some(500_000.0));
        let clip = Clipboard { nodes: vec![Node::new(NodeId(9001), NodeKind::Repeat(spec))], ..small.clone() };
        assert_eq!(super::to_objects_with_limit(&clip, usize::MAX).is_some(), fits, "a Repeat with {copies} copies");
    }
}

/// A path too large for a PNG, whose brush places an image along it, copies with the image while its file
/// fits. When it does not, the copy goes without this format, so the path never pastes without its
/// brush art.
#[test]
fn brush_images_that_do_not_fit_and_no_image_replaces_leave_the_format_out() {
    let (_, [mut image, _], resources, source) = repeat_of_image_and_squares(false);
    // 1000 pt wide, with 100,000 pt from one copy to the next.
    image.transform(Affine::scale(100.0), true);
    let scatter = vectorcraft_brush::Scatter { art: image, spacing: (10_000.0, 10_000.0), ..Default::default() };
    let brush = vectorcraft_brush::Brush { name: "Photos".into(), kind: vectorcraft_brush::BrushKind::Scatter(scatter) };
    let mut doc = vectorcraft_doc::Document::new(900.0, 900.0);
    doc.images = resources.images;
    vectorcraft_brush::append(&mut doc, &[brush]);
    let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
    stroke.brush = Some("Photos".into());
    let brushed = path(1, line((0.0, 0.0), (500_000.0, 0.0)), vec![AppearanceItem::Stroke(stroke)]);
    let clip = Clipboard::gather(&doc, vec![brushed]);

    let payload = super::to_objects_with_limit(&clip, source.len()).expect("the image fits");
    assert!(matches!(payload.nodes[0].fallback, Some(Fallback::Nodes(_))), "{:?}", payload.nodes[0].fallback);
    assert_eq!(payload.assets.len(), 1);
    assert!(super::to_objects_with_limit(&clip, source.len() - 1).is_none());
}

/// The swatch in an inline graphic of type on a perspective plane is in the copy while the type's
/// fallback holds the graphic's paths, and not when it is a PNG.
#[test]
fn a_dropped_fallback_on_a_perspective_plane_leaves_no_swatch_in_the_copy() {
    for lost in [false, true] {
        let (mut s, _, text) = in_perspective();
        s.execute("text.insertInline", &json!({"id": text.0, "at": 5, "symbol": "Box", "shift": 80})).unwrap();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let squares = brand_and_black(9000, 0.0, lost).map(Arc::new);
        d.symbols.iter_mut().find(|sym| sym.name == "Box").unwrap().art = Arc::new(Node::group(NodeId(9002), squares.into()));
        d.resolve_inline_art();
        let clip = Clipboard { swatches: vec![brand_swatch()], ..Clipboard::copy(s.doc().unwrap(), &[text], false) };

        let payload = to_objects(&clip);

        let [node] = &payload.nodes[..] else { panic!("one object: {:?}", payload.nodes) };
        assert_eq!(matches!(node.fallback, Some(Fallback::Image { .. })), lost, "lost {lost}");
        assert_eq!(swatch_names(&payload), if lost { vec![] } else { vec!["Brand"] }, "lost {lost}");
    }
}

/// The type and bytes that a copied image of one pixel is written with, whose file is `bytes` labeled `mime`.
fn copied_pixel(mime: &str, bytes: &[u8]) -> (String, Vec<u8>) {
    let image =
        ImageObject { key: "pic".into(), width: 1, height: 1, xf: Affine::scale(20.0), link: None, placement: Default::default(), pixels: None };
    let clip = Clipboard {
        nodes: vec![Node::new(NodeId(1), NodeKind::Image(Box::new(image)))],
        images: [("pic".into(), ImageBlob::new(mime, bytes.to_vec()))].into(),
        ..Clipboard::default()
    };
    let payload = to_objects(&clip);
    let CoKind::Image(copied) = &payload.nodes[0].kind else { panic!("{mime}: {:?}", payload.nodes[0].kind) };
    assert_eq!((copied.width, copied.height), (1, 1), "{mime}");
    let (_, asset) = payload.assets.iter().find(|(id, _)| *id == copied.asset).expect("the copied image");
    (asset.mime.clone(), asset.bytes.clone())
}

#[test]
fn a_bigtiff_labeled_png_or_jpeg_copies_as_png() {
    use tiff::encoder::{TiffEncoder, colortype::RGB8};

    let mut file = std::io::Cursor::new(Vec::new());
    TiffEncoder::new_big(&mut file).unwrap().new_image::<RGB8>(1, 1).unwrap().write_data(&[20, 40, 60]).unwrap();
    let bytes = file.into_inner();
    for label in ["image/png", "image/jpeg"] {
        let (mime, copied) = copied_pixel(label, &bytes);
        assert_eq!((mime.as_str(), image::guess_format(&copied).unwrap()), ("image/png", image::ImageFormat::Png), "{label}");
        assert_eq!(image::load_from_memory(&copied).unwrap().to_rgb8().get_pixel(0, 0).0, [20, 40, 60], "{label}");
    }
}

/// A PNG that is labeled as a JPEG keeps its bytes, and so its 16 bits, and a JPEG labeled as a PNG keeps its own.
#[test]
fn a_png_or_jpeg_labeled_as_the_other_copies_as_it_is() {
    let deep = image::DynamicImage::ImageRgb16(image::ImageBuffer::from_pixel(1, 1, image::Rgb([1000, 2001, 3002])));
    let flat = image::DynamicImage::ImageRgb8(image::ImageBuffer::from_pixel(1, 1, image::Rgb([20, 40, 60])));
    for (picture, format, own, label) in
        [(deep, image::ImageFormat::Png, "image/png", "image/jpeg"), (flat, image::ImageFormat::Jpeg, "image/jpeg", "image/png")]
    {
        let mut bytes = vec![];
        picture.write_to(&mut std::io::Cursor::new(&mut bytes), format).unwrap();
        assert_eq!(copied_pixel(label, &bytes), (own.to_string(), bytes), "{label}");
    }
}

/// A CMYK TIFF is copied as a PNG with the colors the canvas shows: those a fill of its inks has,
/// or in an RGB document those of the profile it embeds when the image shows through that one. The
/// metafile beside it follows the same rule.
#[test]
fn a_cmyk_image_is_copied_in_the_colors_the_canvas_shows() {
    use vectorcraft_color::cms;
    use vectorcraft_doc::{ColorMode, Document};
    let fogra = cms::icc_bytes(cms::FOGRA51_CMYK).unwrap();
    let inks = vectorcraft_doc::cmyk::Inks::new(1, 1, vec![0, 204, 51, 0]).unwrap();
    let blob = ImageBlob::cmyk_tiff_with_icc(&inks, Some(&fogra)).unwrap();
    let copy = |mode, embedded| {
        let mut d = Document::new(100.0, 100.0);
        d.color_mode = mode;
        d.images.insert("pic".into(), blob.clone());
        let image =
            ImageObject { key: "pic".into(), width: 1, height: 1, xf: Affine::scale(20.0), link: None, placement: Default::default(), pixels: None };
        let mut n = Node::new(NodeId(1), NodeKind::Image(Box::new(image)));
        n.extras_mut().embedded_profile = embedded;
        Clipboard::gather(&d, vec![n])
    };
    let copied = |mode, embedded| {
        let (back, _) = round_trip(&copy(mode, embedded));
        let image = back.images.values().next().expect("the image");
        assert_eq!(image.mime, "image/png");
        let (.., pixel) = image.rgba().unwrap();
        <[u8; 4]>::try_from(pixel).unwrap()
    };
    let near = |a: [u8; 4], b: [u8; 4]| (0..4).all(|i| a[i].abs_diff(b[i]) <= 2);
    cms::with_active(Arc::new(cms::Cms::default()), || {
        let fill = Color::cmyk(0.0, 0.8, 0.2, 0.0).to_rgba8(1.0);
        let [r, g, b] = cms::Cms::default().with_cmyk_icc(&fogra).unwrap().cmyk_to_srgb([0.0, 0.8, 0.2, 0.0], false);
        let own = Color::rgb(r, g, b).to_rgba8(1.0);
        assert!(!near(fill, own), "{fill:?} {own:?}");
        for (mode, embedded, want) in [(ColorMode::Rgb, false, fill), (ColorMode::Rgb, true, own), (ColorMode::Cmyk, true, fill)] {
            let got = copied(mode, embedded);
            assert!(near(got, want), "{mode:?}, embedded {embedded}: {got:?}, not {want:?}");
        }
        let emf = |mode, embedded| copy(mode, embedded).emf().unwrap().expect("a metafile").bytes;
        assert!(emf(ColorMode::Cmyk, true) == emf(ColorMode::Cmyk, false), "a CMYK document's own profile");
        assert!(emf(ColorMode::Rgb, true) != emf(ColorMode::Rgb, false), "the image's own profile");
    });
}

/// The PNG and the metafile of a copy show a CMYK image through the profile of the document it was
/// copied from, whichever document is in front. A copy without profiles follows the active one.
#[test]
fn pictures_of_a_copy_keep_the_profile_it_was_copied_with() {
    use vectorcraft_color::cms;
    let inks = vectorcraft_doc::cmyk::Inks::new(1, 1, vec![0, 204, 51, 0]).unwrap();
    let mut d = vectorcraft_doc::Document::new(100.0, 100.0);
    d.images.insert("pic".into(), ImageBlob::cmyk_tiff(&inks).unwrap());
    let image =
        ImageObject { key: "pic".into(), width: 1, height: 1, xf: Affine::scale(20.0), link: None, placement: Default::default(), pixels: None };
    let mut clip = Clipboard::gather(&d, vec![Node::new(NodeId(1), NodeKind::Image(Box::new(image)))]);
    clip.source_profiles = Some([cms::SRGB.into(), cms::GENERIC_CMYK.into()]);
    let own = cms::for_document(Some(cms::SRGB), Some(cms::GENERIC_CMYK));
    let front = cms::for_document(Some(cms::SRGB), Some(cms::FOGRA51_CMYK));
    let made = |clip: &Clipboard, active: &Arc<cms::Cms>| {
        cms::with_active(active.clone(), || (clip.png(1.0).unwrap().expect("a PNG").0, clip.emf().unwrap().expect("a metafile").bytes))
    };
    let (png, emf) = made(&clip, &front);
    let at_home = made(&clip, &own);
    assert!(at_home.0 == png && at_home.1 == emf, "the same with either document in front");
    let (.., pixels) = ImageBlob::png(png.clone()).rgba().unwrap();
    let middle: Vec<u8> = pixels[(10 * 20 + 10) * 4..][..4].to_vec();
    let fill = cms::with_active(own.clone(), || Color::cmyk(0.0, 0.8, 0.2, 0.0).to_rgba8(1.0));
    assert!((0..4).all(|i| middle[i].abs_diff(fill[i]) <= 2), "{middle:?}, a fill shows {fill:?}");
    clip.source_profiles = None;
    let followed = made(&clip, &front);
    assert!(followed.0 != png && followed.1 != emf, "without profiles the active one counts");
}
