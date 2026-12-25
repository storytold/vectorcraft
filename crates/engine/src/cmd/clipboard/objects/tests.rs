use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, Point, Rect, shapes};
use craft_objects::model::{
    Anchor, CharAttrs, Colour, ColourSpace, Fallback, Feature, Font, FontId, Frame, Generator, Node as CoNode, NodeId as CoId, NodeKind as CoKind,
    Paint as CoPaint, Paragraph, Run, Solid, Story, StoryId, SubPath, Text,
};
use craft_objects::{Decoded, Limits, Payload, Report, bundle, fixtures};
use serde_json::json;
use vectorcraft_color::{Color, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint, Swatch};
use vectorcraft_doc::appearance::{Arrowhead, Dash, FillLayer, StrokeLayer};
use vectorcraft_doc::text::{AreaOptions, FirstBaseline, Justify, VerticalAlign};
use vectorcraft_doc::{
    Appearance, AppearanceItem, CharStyle, Effect, ImageBlob, ImageObject, Node, NodeId, NodeKind, ParaStyle, TextKind, TextObject, TextRun,
};

use super::super::Clipboard;
use super::{Requirement, from_objects, requirement, to_objects};

const ARTBOARD: Rect = Rect::new(100.0, 50.0, 700.0, 850.0);

#[test]
fn requirement_recognizes_the_clipboard_writers_names() {
    assert_eq!(requirement("vectorcraft_effects"), Some(Requirement::Effects));
    assert_eq!(requirement("outer_glow"), None);
}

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
    let NodeKind::Group { children: was, .. } = &clip.nodes[2].kind else { panic!("{:?}", clip.nodes[2].kind) };
    for (i, (stops, geom)) in gradients.into_iter().enumerate() {
        let Paint::Gradient(g) = was[1].appearance.items[i].paint() else { panic!("item {i} is not a gradient") };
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

/// A character stroke's weight pastes within the range the style commands take.
#[test]
fn a_pasted_character_strokes_weight_is_kept_in_range() {
    let max = vectorcraft_doc::MAX_COORD;
    for (weight, want) in [(2.0, 2.0), (2.0 * max, max), (-3.0, 0.0)] {
        let mut attrs = CharAttrs::new(FontId(0), 12.0);
        attrs.stroke_width = weight;
        let mut payload = Payload::new(Generator { app: "Test".into(), version: "1".into() });
        payload.fonts = vec![Font::new(CharStyle::default().font_family, "Regular")];
        payload.stories =
            vec![Story { text: "Ink".into(), paragraphs: vec![Paragraph::default()], runs: vec![Run::new(3, attrs)], frames: vec![CoId(1)] }];
        let corners = [(0.0, 0.0), (80.0, 0.0), (80.0, 40.0), (0.0, 40.0)];
        let path = vec![SubPath::new(corners.iter().map(|&(x, y)| Anchor::corner(Point::new(x, y))).collect(), true)];
        payload.nodes = vec![CoNode::new(CoId(1), CoKind::Text(Text::new(StoryId(0), Frame::Area { path })))];
        let bytes = bundle::encode(&payload, &Limits::DEFAULT).unwrap();
        let (clip, _) = from_objects(bundle::decode(&bytes, &Limits::DEFAULT).unwrap());
        let mut styles = vec![];
        for n in &clip.nodes {
            n.walk(&mut |c| {
                if let NodeKind::Text(t) = &c.kind {
                    styles.extend(t.runs.iter().map(|r| r.style.clone()));
                }
            });
        }
        let [style] = &styles[..] else { panic!("one run: {styles:?}") };
        assert_eq!(style.stroke_width, want);
        assert_eq!(style.check_ranges(|key| key == "stroke_width"), Ok(()), "{weight}");
    }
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

/// A frame of two 40 pt columns, a one-line paragraph, then an inline table `height` high,
/// pasted: the bounds of the table's cells.
fn inline_table_in_columns(height: f64) -> Rect {
    use craft_objects::model::{CellFormat, CellFormatId, Table, TableRow};
    let text = "Heading\n\u{FFFC}";
    let mut payload = Payload::new(Generator { app: "Test".into(), version: "1".into() });
    payload.fonts = vec![Font::new(CharStyle::default().font_family, "Regular")];
    let anchor = Paragraph { table: Some(CoId(5)), ..Paragraph::default() };
    payload.stories = vec![Story {
        text: text.into(),
        paragraphs: vec![Paragraph::default(), anchor],
        runs: vec![Run::new(text.len(), CharAttrs::new(FontId(0), 12.0))],
        frames: vec![CoId(1)],
    }];
    let mut table = Table::new(vec![80.0], vec![TableRow::new(height)]);
    let black = Colour { space: ColourSpace::Gray, components: vec![0.0], profile: None, spot: None };
    table.formats =
        vec![CellFormat { fills: vec![CoPaint::Solid(Solid { colour: black, opacity: 1.0, swatch: None, tint: None })], ..CellFormat::default() }];
    if let Some(cell) = table.cell_mut(0, 0) {
        cell.format = Some(CellFormatId(0));
    }
    let mut node = CoNode::new(CoId(5), CoKind::Table(table));
    node.name = "Table".into();
    payload.inline_tables.push(node);
    let path = SubPath::from_geom(&shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 40.0)));
    let mut frame = Text::new(StoryId(0), Frame::Area { path });
    (frame.columns, frame.gutter) = (std::num::NonZeroU32::new(2).unwrap(), 10.0);
    let mut n = CoNode::new(CoId(1), CoKind::Text(frame));
    n.transform = Some(Affine::translate((100.0, 300.0)));
    payload.nodes = vec![n];
    let bytes = bundle::encode(&payload, &Limits::DEFAULT).unwrap();
    let (clip, _) = from_objects(bundle::decode(&bytes, &Limits::DEFAULT).unwrap());
    let mut bounds = None;
    for n in &clip.nodes {
        n.walk(&mut |c| {
            if c.name.as_deref() == Some("Table") {
                bounds = c.geometric_bounds();
            }
        });
    }
    bounds.expect("the table pastes as a group named after it")
}

/// An inline table goes in the column its paragraph ends in, below that paragraph, and whole to
/// the top of the next column when the room left there is too short for it.
#[test]
fn an_inline_table_goes_to_the_next_column_when_it_does_not_fit() {
    let fits = inline_table_in_columns(10.0);
    assert!((fits.x0 - 100.0).abs() < 1e-6 && fits.y0 > 305.0 && fits.y1 <= 340.0, "{fits:?}");
    let moved = inline_table_in_columns(30.0);
    assert!((moved.x0 - 205.0).abs() < 1e-6 && (moved.y0 - 300.0).abs() < 1e-6, "{moved:?}");
}

/// A table cell like DesignCraft's tightest (a 16.5 pt row, insets 4 at the top and bottom and 6
/// at the sides, 8.5 pt text on 11 pt leading) pastes as type that shows its line where the
/// cell's insets put it. Its exploded frame has no bottom inset, so the frame's inset is 0 and
/// its other sides move in by their insets.
#[test]
fn a_tight_table_cell_pastes_with_its_text_shown_at_its_insets() {
    use craft_objects::model::{CellFormat, CellFormatId, Insets, Leading, Table, TableRow};
    let text = "Ink Plum";
    let mut payload = Payload::new(Generator { app: "Test".into(), version: "1".into() });
    payload.fonts = vec![Font::new(CharStyle::default().font_family, "Regular")];
    let attrs = CharAttrs { leading: Leading::Points(11.0), ..CharAttrs::new(FontId(0), 8.5) };
    payload.stories =
        vec![Story { text: text.into(), paragraphs: vec![Paragraph::default()], runs: vec![Run::new(text.len(), attrs)], frames: vec![] }];
    let mut table = Table::new(vec![80.0], vec![TableRow::new(16.5)]);
    table.formats = vec![CellFormat { insets: Insets { top: 4.0, right: 6.0, bottom: 4.0, left: 6.0 }, ..CellFormat::default() }];
    if let Some(cell) = table.cell_mut(0, 0) {
        (cell.format, cell.story) = (Some(CellFormatId(0)), Some(StoryId(0)));
    }
    payload.nodes = vec![CoNode::new(CoId(1), CoKind::Table(table))];
    let bytes = bundle::encode(&payload, &Limits::DEFAULT).unwrap();
    let (clip, report) = from_objects(bundle::decode(&bytes, &Limits::DEFAULT).unwrap());
    assert!(!report.dropped().contains(&Feature::TextInsets), "{:?}", report.dropped());
    let mut texts = vec![];
    for n in &clip.nodes {
        n.walk(&mut |c| {
            if let NodeKind::Text(t) = &c.kind {
                texts.push((**t).clone());
            }
        });
    }
    let [t] = texts.as_slice() else { panic!("one cell's type: {texts:?}") };
    assert_eq!(t.plain_text(), text);
    assert!(t.area.inset.abs() < 1e-9, "{}", t.area.inset);
    let TextKind::Area { frame } = &t.kind else { panic!("area type: {:?}", t.kind) };
    let bounds = frame.bounds().unwrap();
    let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
    assert!(near(bounds.x0, 6.0) && near(bounds.x1, 74.0) && near(bounds.y0, 4.0) && near(bounds.y1, 16.5), "{bounds:?}");
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    assert!(!layout.overflow && layout.lines.len() == 1, "overset: {} lines, overflow {}", layout.lines.len(), layout.overflow);
}

/// An area frame of `corners` (closed, straight) with `insets`, pasted: its frame's bounds, its
/// inset and whether the insets were reported as dropped.
fn pasted_area_frame(corners: &[(f64, f64)], insets: craft_objects::model::Insets) -> (Rect, f64, bool) {
    let text = "Ink";
    let mut payload = Payload::new(Generator { app: "Test".into(), version: "1".into() });
    payload.fonts = vec![Font::new(CharStyle::default().font_family, "Regular")];
    payload.stories = vec![Story {
        text: text.into(),
        paragraphs: vec![Paragraph::default()],
        runs: vec![Run::new(text.len(), CharAttrs::new(FontId(0), 12.0))],
        frames: vec![CoId(1)],
    }];
    let path = vec![SubPath::new(corners.iter().map(|&(x, y)| Anchor::corner(Point::new(x, y))).collect(), true)];
    let mut frame = Text::new(StoryId(0), Frame::Area { path });
    frame.insets = insets;
    payload.nodes = vec![CoNode::new(CoId(1), CoKind::Text(frame))];
    let bytes = bundle::encode(&payload, &Limits::DEFAULT).unwrap();
    let (clip, report) = from_objects(bundle::decode(&bytes, &Limits::DEFAULT).unwrap());
    let mut found = None;
    for n in &clip.nodes {
        n.walk(&mut |c| {
            if let NodeKind::Text(t) = &c.kind
                && let TextKind::Area { frame } = &t.kind
            {
                found = Some((frame.bounds().unwrap(), t.area.inset));
            }
        });
    }
    let (bounds, inset) = found.expect("one area type");
    (bounds, inset, report.dropped().contains(&Feature::TextInsets))
}

/// Unequal insets move only a true rectangle's sides, and only when the smallest is not
/// negative: a negative inset, or a path that retraces its sides, keeps its frame and the top
/// inset and reports the rest.
#[test]
fn unequal_insets_keep_the_frame_unless_it_is_a_rectangle_with_no_negative_inset() {
    use craft_objects::model::Insets;
    let rect = [(0.0, 0.0), (80.0, 0.0), (80.0, 40.0), (0.0, 40.0)];
    let (bounds, inset, dropped) = pasted_area_frame(&rect, Insets { top: 4.0, right: 6.0, bottom: 2.0, left: 6.0 });
    assert!(!dropped && (inset - 2.0).abs() < 1e-9 && bounds == Rect::new(4.0, 2.0, 76.0, 40.0), "{bounds:?} {inset}");
    let (bounds, inset, dropped) = pasted_area_frame(&rect, Insets { top: 4.0, right: 6.0, bottom: -2.0, left: 6.0 });
    assert!(dropped && (inset - 4.0).abs() < 1e-9 && bounds == Rect::new(0.0, 0.0, 80.0, 40.0), "{bounds:?} {inset}");
    let retraced = [(0.0, 0.0), (80.0, 0.0), (80.0, 40.0), (80.0, 0.0)];
    let (_, inset, dropped) = pasted_area_frame(&retraced, Insets { top: 4.0, right: 6.0, bottom: 2.0, left: 6.0 });
    assert!(dropped && (inset - 4.0).abs() < 1e-9, "{inset}");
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
        let NodeKind::Group { children, clip: true } = &back.nodes[0].kind else {
            panic!("expected a clip group");
        };
        // The type in the clipping path is written without its perspective.
        assert!(!report.dropped().contains(&Feature::Other("vectorcraft_perspective".into())), "grouped {grouped}: {:?}", report.dropped());
        let mask = &children[0];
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
    let NodeKind::Group { children, clip: true } = &group.kind else { panic!("expected a clip group: {:?}", group.kind) };
    assert_eq!(children.len(), 2);
    vectorcraft_render::effects::clip_outline(&children[0]).map_or((Rect::ZERO, 0.0), |(outline, _)| (outline.bounding_box(), outline.area().abs()))
}

/// Is `p` in the region clip group `group` clips to?
fn clips_at(group: &Node, p: Point) -> bool {
    use craft_geom::kurbo::Shape;
    vectorcraft_render::effects::clip_outline(&group.children().unwrap()[0]).is_some_and(|(outline, rule)| match rule {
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
    let mask = &back.nodes[0].children().unwrap()[0];
    let mut painted = 0;
    mask.children().unwrap()[1].walk(&mut |c| painted += usize::from(c.appearance.items.iter().any(|i| !i.paint().is_none())));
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

/// Brush art too large for a picture of all of it leaves the picture the size of the strokes.
#[test]
fn an_object_with_brush_art_too_large_for_a_picture_pastes_at_the_size_of_its_strokes() {
    // 1296 × 400 pt wide, which the smallest scale brings to more than 4096 pixels.
    let (doc, stroke) = nib(1296.0, 400.0);
    let (picture, _) = pasted_picture("a huge nib", &doc, clipped_by_stroked_square(stroke));
    assert_bounds_near(picture, Rect::new(140.0, 140.0, 560.0, 560.0), 0.5);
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
    assert!(super::to_objects_with_limit(&clip, png.len() - 1).is_none());
}
