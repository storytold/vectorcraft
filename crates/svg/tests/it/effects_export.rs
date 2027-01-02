//! Live effects in SVG export: a fill or stroke's own raster effects become filters on that item's
//! element, and geometry effects on type are baked through its outlines.

use craft_geom::{Affine, Point, Rect, shapes};
use craft_svg::tree::usvg::roxmltree;
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, CharStyle, Document, Effect, ForeignAttribute, Node, NodeId, NodeKind, ObjectAttributes, RepeatSpec, TextObject};
use vectorcraft_svg::{ExportOptions, export};

fn doc_with(mut n: Node) -> Document {
    let mut d = Document::new(200.0, 200.0);
    n.id = d.alloc_id();
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

fn fx(id: &str) -> Effect {
    Effect { id: id.into(), params: json!({}), visible: true }
}

#[test]
fn revolve_caps_export_as_additional_vector_faces_and_leave_source_editable() {
    let path = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_svg("M100 30 L100 160").unwrap());
    let mut n = Node::path(NodeId(0), path, Appearance::basic(Paint::solid(Color::rgb(0.8, 0.2, 0.1)), Paint::None, 0.0));
    n.appearance.effects.push(Effect { params: json!({"offset":30,"rotationX":-35,"segments":16,"cap":false}), ..fx("threeD.revolve") });
    let mut d = doc_with(n);
    let open = export(&d, &ExportOptions::default());
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().appearance.effects[0].params["cap"] = json!(true);
    let before = d.clone();
    let capped = export(&d, &ExportOptions::default());
    assert_eq!(
        vectorcraft_testkit::svg_shapes(&capped),
        vectorcraft_testkit::svg_shapes(&open) + 2,
        "two continuous caps, each with a fill and rim stroke"
    );
    assert!(!capped.contains("<image"));
    assert_eq!(d, before);
}

#[test]
fn revolve_exports_shaded_vector_faces_and_keeps_the_source_live() {
    let bp = craft_geom::BezPath::from_svg("M100 30 L130 50 L130 140 L100 160").unwrap();
    let mut n =
        Node::path(NodeId(0), craft_geom::PathData::from_bezpath(&bp), Appearance::basic(Paint::solid(Color::rgb(0.8, 0.2, 0.1)), Paint::None, 0.0));
    n.appearance.effects.push(fx("threeD.revolve"));
    let d = doc_with(n);
    let before = d.clone();
    let svg = export(&d, &ExportOptions::default());
    assert!(vectorcraft_testkit::svg_shapes(&svg) > 50, "Revolve should export vector surfaces");
    assert!(!svg.contains("<image"), "no raster fallback");
    assert_eq!(d, before, "export leaves source editable");
}

#[test]
fn smooth_revolve_exports_vector_gradients_without_rasterizing_or_editing_the_source() {
    let bp = craft_geom::BezPath::from_svg("M100 30 C140 50 140 120 100 160").unwrap();
    let mut n =
        Node::path(NodeId(0), craft_geom::PathData::from_bezpath(&bp), Appearance::basic(Paint::solid(Color::rgb(0.2, 0.55, 0.9)), Paint::None, 0.0));
    n.appearance.effects.push(Effect { params: json!({"offset":20,"rotationX":-25,"cap":true,"segments":16}), ..fx("threeD.revolve") });
    let d = doc_with(n);
    let before = d.clone();
    let svg = export(&d, &ExportOptions::default());
    assert!(svg.matches("<linearGradient").count() > 50);
    assert!(svg.contains("gradientUnits=\"userSpaceOnUse\""));
    assert!(vectorcraft_testkit::svg_shapes(&svg) > 100);
    assert!(svg.matches("stroke-linejoin=\"round\"").count() > 100, "seam strokes keep bounded joins in SVG");
    assert!(!svg.contains("stroke-miterlimit"));
    assert!(!svg.contains("<image") && !svg.contains("<filter"));
    assert_eq!(d, before);
}

#[test]
fn a_strokes_own_glow_filters_the_stroke_element_only() {
    let mut n = Node::path(
        NodeId(0),
        shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)),
        Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 2.0),
    );
    n.appearance.items[1].effects_mut().push(fx("stylize.outerGlow"));
    let svg = export(&doc_with(n), &ExportOptions::default());
    assert_eq!(svg.matches("<filter ").count(), 1, "{svg}");
    // The filter group holds the stroke's path, and the fill's path comes before it, unfiltered.
    let open = svg.find("<g filter=\"url(#").expect("a filter group");
    let inside = &svg[open..svg[open..].find("</g>").map(|i| open + i).unwrap()];
    assert!(inside.contains("stroke=\"#000000\"") && !inside.contains("fill=\"#ffffff\""), "{inside}");
    assert!(svg[..open].contains("fill=\"#ffffff\""), "{svg}");
    // A hidden effect exports nothing.
    let mut n = Node::path(
        NodeId(0),
        shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)),
        Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 2.0),
    );
    n.appearance.items[1].effects_mut().push(Effect { visible: false, ..fx("stylize.outerGlow") });
    assert!(!export(&doc_with(n), &ExportOptions::default()).contains("<filter "));
}

/// Checks that the region of each filter of `art`, blurred in each of `holders` (by itself, in a group, in
/// a symbol or in a symbol that another one shows), holds all that `art` paints: nothing is cut off that a
/// region as large as the page keeps. The region still ends near the art. The document has a round brush
/// "Nib", `nib` points wide, and `symbols`.
fn assert_regions_hold(what: &str, art: &Node, holders: &[&str], nib: f64, symbols: &[vectorcraft_doc::Symbol]) {
    const SIZE: (u32, u32) = (300, 200);
    let nib = vectorcraft_brush::Calligraphic { size: nib, ..Default::default() };
    let nib = vectorcraft_brush::Brush { name: "Nib".into(), kind: vectorcraft_brush::BrushKind::Calligraphic(nib) };
    for holder in holders {
        let mut d = Document::new(f64::from(SIZE.0), f64::from(SIZE.1));
        vectorcraft_brush::store(&mut d, std::slice::from_ref(&nib));
        d.symbols.extend_from_slice(symbols);
        let mut n = Node { id: d.alloc_id(), ..art.clone() };
        if *holder == "a group" {
            n = Node::group(d.alloc_id(), vec![std::sync::Arc::new(n)]);
        }
        let around: &[&str] = match *holder {
            "a symbol" => &["Art"],
            "a symbol in a symbol" => &["Art", "Outer"],
            _ => &[],
        };
        for name in around {
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: (*name).into(), art: std::sync::Arc::new(n) });
            n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: (*name).into(), xf: Affine::IDENTITY });
        }
        n.appearance.effects.push(Effect { params: json!({"radius": 1}), ..fx("blur.gaussian") });
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        let svg = export(&d, &ExportOptions { outline_text: true, ..Default::default() });
        // The same file with every region as large as the page.
        let xml = roxmltree::Document::parse(&svg).unwrap();
        let mut open = svg.clone();
        let mut regions = std::collections::BTreeSet::new();
        for f in xml.descendants().filter(|n| n.has_tag_name(("http://www.w3.org/2000/svg", "filter"))) {
            let [x, y, w, h] = ["x", "y", "width", "height"].map(|a| f.attribute(a).unwrap());
            let page = Rect::new(0.0, 0.0, f64::from(SIZE.0), f64::from(SIZE.1));
            let area = w.parse::<f64>().unwrap() * h.parse::<f64>().unwrap();
            assert!(area < 0.8 * page.area(), "{what} in {holder}: a region of {w} by {h}");
            let region = format!("x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\"");
            if !regions.insert(region.clone()) {
                continue;
            }
            assert!(open.contains(&region), "{svg}");
            open = open.replace(&region, &format!("x=\"0\" y=\"0\" width=\"{}\" height=\"{}\"", SIZE.0, SIZE.1));
        }
        assert_ne!(svg, open, "{what} in {holder} is filtered");
        let (cut, whole) = (drawn(&svg, SIZE), drawn(&open, SIZE));
        assert!(whole.ink() > 500, "{what} in {holder} is drawn");
        let differ = vectorcraft_testkit::raster::perceptual_diff(&cut, &whole, 12.0).bad_pixels;
        assert_eq!(differ, 0, "{what} in {holder} is cut off: {svg}");
    }
}

/// The region of a filter holds all that its object paints, not only its outline.
#[test]
fn a_filter_region_holds_what_its_object_paints() {
    let effect = |id: &str, params: serde_json::Value| Effect { params, ..fx(id) };
    let shadow = || effect("stylize.dropShadow", json!({"x": 30, "y": 30, "blur": 4}));
    let square = |effects: Vec<Effect>| {
        let mut n = Node::path(
            NodeId(0),
            shapes::rectangle(Rect::new(80.0, 60.0, 130.0, 110.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        n.appearance.effects = effects;
        n
    };
    // Letters on top of an arch, and in front of where it starts.
    let arch = || craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_svg("M80 150C80 70 220 70 220 150").unwrap());
    let type_on_path = || {
        let mut t = TextObject::point(Point::ZERO, "Type on a path", CharStyle { size: 30.0, ..Default::default() });
        t.kind = vectorcraft_doc::TextKind::OnPath { path: arch(), start: 0.0, end: None };
        Node::new(NodeId(0), NodeKind::Text(Box::new(t)))
    };
    let brushed = || {
        let mut n = Node::path(NodeId(0), arch(), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
        n.appearance.stroke_mut().unwrap().brush = Some("Nib".into());
        n
    };
    for (what, art) in [("type on a path", type_on_path()), ("a brushed stroke", brushed()), ("a shadowed square", square(vec![shadow()]))] {
        assert_regions_hold(what, &art, &["itself", "a group", "a symbol"], 24.0, &[]);
    }
}

/// The region holds the brush art of type too: along its letters with the shadow of that stroke, along
/// its type path or frame, and in its inline graphics.
#[test]
fn a_filter_region_holds_the_brush_art_of_type() {
    let look = || {
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some("Nib".into());
        look
    };
    let typed = |text: &str, size: f64| TextObject::point(Point::new(110.0, 110.0), text, CharStyle { size, ..Default::default() });
    let node = |t: TextObject| Node::new(NodeId(0), NodeKind::Text(Box::new(t)));

    // In a symbol, letters get room for the sharpest corner a brush can turn at: more than this page has.
    let mut letters = node(typed("HIT", 40.0));
    letters.appearance = look().into();
    let mut shadowed = letters.clone();
    let shadow = Effect { params: json!({"x": 30, "y": 30, "blur": 4}), ..fx("stylize.dropShadow") };
    shadowed.appearance.stroke_mut().unwrap().effects.push(shadow);
    for (what, art) in [("letters with a brush", letters), ("letters with a brush that has a shadow", shadowed)] {
        assert_regions_hold(what, &art, &["itself", "a group"], 48.0, &[]);
    }

    // Letters much smaller than the brush: they give the region room past the path too.
    let mut on_path = TextObject::point(Point::ZERO, "On a path", CharStyle { size: 8.0, ..Default::default() });
    let arch = craft_geom::BezPath::from_svg("M80 150C80 70 220 70 220 150").unwrap();
    on_path.kind = vectorcraft_doc::TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&arch), start: 0.0, end: None };
    on_path.type_path_paint = Some(Box::new(look()));
    let mut in_frame = TextObject::point(Point::ZERO, "Area", CharStyle::default());
    in_frame.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(110.0, 70.0, 180.0, 120.0)) };
    in_frame.type_path_paint = Some(Box::new(look()));
    // The type leaves room for the square with the weight of its stroke, not for the brush.
    let badge = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), look());
    let badge = vectorcraft_doc::Symbol { dynamic: false, name: "Badge".into(), art: std::sync::Arc::new(badge) };
    let mut with_graphic = typed("", 40.0);
    with_graphic.runs =
        vec![vectorcraft_doc::text::TextRun::inline(vectorcraft_doc::text::InlineArt::new("Badge"), CharStyle { size: 40.0, ..Default::default() })];
    for (what, t, nib, holders) in [
        ("type on a path with a brush", on_path, 48.0, &["itself", "a group", "a symbol"][..]),
        ("type in a frame with a brush", in_frame, 40.0, &["itself", "a group", "a symbol"]),
        ("an inline graphic with a brush", with_graphic, 40.0, &["itself", "a group", "a symbol", "a symbol in a symbol"]),
    ] {
        assert_regions_hold(what, &node(t), holders, nib, std::slice::from_ref(&badge));
    }
}

/// Hidden type with a brush takes room in the region of a filter only where the file keeps hidden art.
#[test]
fn a_filter_region_holds_the_brush_art_of_hidden_type_that_the_file_keeps() {
    let width = |hidden_layers: bool| {
        let mut d = Document::new(300.0, 200.0);
        // Hidden type gets the room that plain type needs also where the file leaves it out. The nib reaches past it.
        let nib = vectorcraft_brush::Calligraphic { size: 96.0, ..Default::default() };
        let nib = vectorcraft_brush::Brush { name: "Nib".into(), kind: vectorcraft_brush::BrushKind::Calligraphic(nib) };
        vectorcraft_brush::store(&mut d, std::slice::from_ref(&nib));
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some("Nib".into());
        let t = TextObject::point(Point::new(110.0, 110.0), "HIT", CharStyle { size: 40.0, ..Default::default() });
        let hidden = Node { visible: false, appearance: look.into(), ..Node::new(d.alloc_id(), NodeKind::Text(Box::new(t))) };
        // Around the letters on the right, and as far left as they start.
        let filled = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let shown = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(110.0, 70.0, 250.0, 120.0)), filled);
        let mut group = Node::group(d.alloc_id(), vec![std::sync::Arc::new(shown), std::sync::Arc::new(hidden)]);
        group.appearance.effects.push(Effect { params: json!({"radius": 1}), ..fx("blur.gaussian") });
        d.insert(Some(d.layers[0].id), 0, group).unwrap();
        let svg = export(&d, &ExportOptions { outline_text: true, hidden_layers, ..Default::default() });
        let xml = roxmltree::Document::parse(&svg).unwrap();
        let filter = xml.descendants().find(|n| n.has_tag_name(("http://www.w3.org/2000/svg", "filter")));
        filter.and_then(|f| f.attribute("width")).and_then(|w| w.parse::<f64>().ok()).unwrap_or_else(|| panic!("no region in {svg}"))
    };
    let (left_out, kept) = (width(false), width(true));
    assert!(kept > left_out + 10.0, "the brush reaches 48 pt past the letters: {kept} {left_out}");
}

/// The region of a filter doesn't grow by brush art that a clip hides, wherever the clipping path is
/// among the members, and a symbol in a group doesn't give the brushed paths next to it more room than
/// their art takes.
#[test]
fn a_filter_region_leaves_out_brush_art_that_is_not_drawn_there() {
    let shape = |r: Rect| Node::path(NodeId(0), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let brushed = |x0: f64, x1: f64| {
        let line = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_svg(&format!("M{x0} 100H{x1}")).unwrap());
        let mut n = Node::path(NodeId(0), line, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0));
        n.appearance.stroke_mut().unwrap().brush = Some("Nib".into());
        n
    };
    // The width of the only filter's region around `members` in a blurred group that clips or not.
    let width_as = |members: Vec<Node>, clip: bool, options: &ExportOptions| {
        let mut d = Document::new(400.0, 200.0);
        let nib = vectorcraft_brush::Calligraphic { size: 2.0, ..Default::default() };
        let nib = vectorcraft_brush::Brush { name: "Nib".into(), kind: vectorcraft_brush::BrushKind::Calligraphic(nib) };
        vectorcraft_brush::store(&mut d, std::slice::from_ref(&nib));
        let art = std::sync::Arc::new(shape(Rect::new(0.0, 0.0, 10.0, 10.0)));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Dot".into(), art });
        let children = members.into_iter().map(|n| std::sync::Arc::new(Node { id: d.alloc_id(), ..n })).collect();
        let mut g = Node::new(d.alloc_id(), NodeKind::Group { children, clip });
        g.appearance.effects.push(Effect { params: json!({"radius": 1}), ..fx("blur.gaussian") });
        d.insert(Some(d.layers[0].id), 0, g).unwrap();
        let svg = export(&d, options);
        let xml = roxmltree::Document::parse(&svg).unwrap();
        let filters: Vec<_> = xml.descendants().filter(|n| n.has_tag_name(("http://www.w3.org/2000/svg", "filter"))).collect();
        assert_eq!(filters.len(), 1, "{svg}");
        filters[0].attribute("width").unwrap().parse::<f64>().unwrap()
    };
    let width = |members: Vec<Node>, clip: bool| width_as(members, clip, &ExportOptions::default());
    let mut frame = shape(Rect::new(20.0, 80.0, 60.0, 120.0));
    if let NodeKind::Path { clipping, .. } = &mut frame.kind {
        *clipping = true;
    }
    let clipped = width(vec![frame.clone(), brushed(30.0, 380.0)], true);
    assert!(clipped < 80.0, "the clip is 40 pt wide, the region {clipped}");
    let on_top = width(vec![brushed(30.0, 380.0), frame.clone()], true);
    assert!((on_top - clipped).abs() < 1e-6, "the region with the clipping path on top: {on_top} {clipped}");
    // A clipping path with a stroke paints past the clip, and its brush paints past the stroke.
    frame.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0).into();
    let stroked = width(vec![frame.clone(), brushed(30.0, 380.0)], true);
    frame.appearance.stroke_mut().unwrap().brush = Some("Nib".into());
    let first = width(vec![frame.clone(), brushed(30.0, 380.0)], true);
    let on_top = width(vec![brushed(30.0, 380.0), frame.clone()], true);
    assert!(first > stroked + 5.0, "the brush of the clipping path is twice as wide as its stroke: {first} {stroked}");
    assert!((on_top - first).abs() < 1e-6, "the region with the brushed clipping path on top: {on_top} {first}");
    let hidden = || vec![brushed(30.0, 380.0), Node { visible: false, ..frame.clone() }];
    let left_out = width(hidden(), true);
    assert!(left_out < first - 5.0, "the brush of a hidden clipping path is not drawn: {left_out} {first}");
    let kept = width_as(hidden(), true, &ExportOptions { hidden_layers: true, ..Default::default() });
    assert!((kept - first).abs() < 1e-6, "the file keeps the brush of the hidden clipping path: {kept} {first}");
    // The frame of area type paints outside the letters that clip.
    let area = |brush: Option<&str>| {
        let mut t = TextObject::point(Point::ZERO, "Area", CharStyle::default());
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(20.0, 80.0, 60.0, 120.0)) };
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 60.0);
        let stroke = look.stroke_mut().unwrap();
        stroke.join = vectorcraft_doc::LineJoin::Round;
        stroke.brush = brush.map(Into::into);
        t.type_path_paint = Some(Box::new(look));
        let mut n = Node::new(NodeId(0), NodeKind::Text(Box::new(t)));
        n.set_clipping_path(true);
        vec![brushed(30.0, 50.0), n]
    };
    let (plain, with_brush) = (width(area(None), true), width(area(Some("Nib")), true));
    assert!(with_brush > plain + 5.0, "the brush of the frame is twice as wide as its stroke: {with_brush} {plain}");
    // A group clips by its members and paints none of them.
    frame.set_clipping_path(false);
    let mut mask = Node::group(NodeId(0), vec![std::sync::Arc::new(frame)]);
    mask.set_clipping_path(true);
    let grouped = width(vec![brushed(30.0, 380.0), mask], true);
    assert!(grouped < stroked, "the brush of a group that clips is not drawn: {grouped} {stroked}");
    // The brush reaches past the ends of a line whose stroke stops there.
    let beside_hidden = || vec![shape(Rect::new(150.0, 80.0, 250.0, 120.0)), Node { visible: false, ..brushed(150.0, 250.0) }];
    let left_out = width(beside_hidden(), false);
    let kept = width_as(beside_hidden(), false, &ExportOptions { hidden_layers: true, ..Default::default() });
    assert!(kept > left_out + 5.0, "the brush of a hidden member counts where the file keeps it: {kept} {left_out}");
    let dot = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::translate((200.0, 95.0)) });
    let (alone, beside) = (width(vec![brushed(150.0, 250.0)], false), width(vec![brushed(150.0, 250.0), dot], false));
    assert!((alone - beside).abs() < 1e-6, "a symbol inside the brush's box adds nothing: {alone} {beside}");
}

/// The region of a live SVG filter given in percentages of the object's box is measured against what
/// the brushes of the object draw, wider or narrower than the strokes, in every user space.
#[test]
fn a_live_filters_region_is_measured_against_brush_art() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Calligraphic};

    let xml = r#"<filter id="m" filterUnits="userSpaceOnUse" x="0%" y="0%" width="100%" height="100%"><feOffset dx="0"/></filter>"#;
    let brushed = |path: &str, weight: f64| {
        let path = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_svg(path).unwrap());
        let mut n = Node::path(NodeId(0), path, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), weight));
        n.appearance.stroke_mut().unwrap().brush = Some("Nib".into());
        n
    };
    let nib = |size| BrushKind::Calligraphic(Calligraphic { size, ..Default::default() });
    // Measure the region written for `n` with the given brush in the user space along `axes`.
    let region = |n: Node, kind: BrushKind, axes: Option<[f64; 4]>| {
        let mut d = Document::new(400.0, 400.0);
        vectorcraft_brush::store(&mut d, &[Brush { name: "Nib".into(), kind }]);
        for (name, weight) in [("Thin", 1.0), ("Thick", 10.0)] {
            let art = std::sync::Arc::new(brushed("M50 100H150", weight));
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art });
        }
        let mut n = Node { id: d.alloc_id(), ..n };
        let mut params = json!({ "xml": xml });
        if let Some(axes) = axes {
            params["axes"] = json!(axes);
        }
        n.appearance.effects.push(Effect { params, ..fx("svg.filter") });
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        let svg = export(&d, &ExportOptions::default());
        let xml = roxmltree::Document::parse(&svg).unwrap();
        let filters: Vec<_> = xml.descendants().filter(|n| n.has_tag_name(("http://www.w3.org/2000/svg", "filter"))).collect();
        assert_eq!(filters.len(), 1, "{svg}");
        ["x", "y", "width", "height"].map(|a| filters[0].attribute(a).unwrap().parse::<f64>().unwrap())
    };
    let group = |members: Vec<Node>, clip: bool| {
        let children = members.into_iter().enumerate().map(|(i, n)| std::sync::Arc::new(Node { id: NodeId(1000 + i as u64), ..n })).collect();
        Node::new(NodeId(0), NodeKind::Group { children, clip })
    };
    let line = |weight: f64| brushed("M50 100H150", weight);
    let mut frame = brushed("M50 60H150V140H50Z", 1.0);
    frame.set_clipping_path(true);
    let inside =
        Node::path(NodeId(0), shapes::rectangle(Rect::new(60.0, 70.0, 90.0, 90.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let instance = |symbol: &str| Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
    // The nib draws half its size, times the weight of the stroke, past the line on every side.
    let wide = [38.0, 88.0, 124.0, 24.0];
    let half = std::f64::consts::FRAC_1_SQRT_2;
    let diagonal = Some([half, half, -half, half]);
    // Along the diagonals the line goes from (150, 50) to (250, -50), divided by the root of 2.
    let turned = [150.0 * half - 12.0, -50.0 * half - 12.0, 100.0 * half + 24.0, 100.0 * half + 24.0];
    let framed = [38.0, 48.0, 124.0, 104.0];
    let rectangle = "M50 60H150V140H50Z";
    let mut zero_width = brushed(rectangle, 0.0);
    zero_width.appearance.fill_mut().unwrap().paint = Paint::solid(Color::BLACK);
    let mut zero_opacity = brushed(rectangle, 10.0);
    zero_opacity.appearance.stroke_mut().unwrap().opacity = 0.0;
    let mut text = TextObject::point(Point::ZERO, "Hi", CharStyle { size: 12.0, ..Default::default() });
    text.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(50.0, 60.0, 150.0, 140.0)) };
    text.type_path_paint = Some(Box::new((*brushed(rectangle, 10.0).appearance).clone()));
    let area_type = Node::new(NodeId(0), NodeKind::Text(Box::new(text)));
    let hidden = Node { visible: false, ..brushed("M50 300H350", 1.0) };
    let transparent = Node { opacity: 0.0, ..brushed("M200 350H350", 1.0) };
    let group_with_invisible_members = group(vec![line(1.0), hidden, transparent], false);
    for (what, n, size, axes, expected) in [
        ("a wide nib", line(1.0), 24.0, None, wide),
        ("a narrow nib", line(10.0), 0.5, None, [47.5, 97.5, 105.0, 5.0]),
        ("a wide nib in a group", group(vec![line(1.0)], false), 24.0, None, wide),
        ("a narrow nib in a group", group(vec![line(10.0)], false), 0.5, None, [47.5, 97.5, 105.0, 5.0]),
        ("a wide nib in a symbol", instance("Thin"), 24.0, None, wide),
        ("a narrow nib in a symbol", instance("Thick"), 0.5, None, [47.5, 97.5, 105.0, 5.0]),
        ("a clipping path", group(vec![inside.clone(), frame.clone()], true), 24.0, None, framed),
        ("a wide nib, turned", line(1.0), 24.0, diagonal, turned),
        ("a wide nib in a symbol, turned", instance("Thin"), 24.0, diagonal, turned),
        ("a wide nib in a group, turned", group(vec![line(1.0)], false), 24.0, diagonal, turned),
        ("a group with hidden and transparent brush lines, turned", group_with_invisible_members.clone(), 24.0, diagonal, turned),
        ("a group with hidden and transparent brush lines", group_with_invisible_members, 24.0, None, wide),
        (
            "a filled rectangle with a zero-width brush stroke, turned",
            zero_width,
            24.0,
            diagonal,
            [110.0 * half, -90.0 * half, 180.0 * half, 180.0 * half],
        ),
        ("a rectangle with a transparent brush stroke", zero_opacity, 24.0, None, [50.0, 60.0, 100.0, 80.0]),
        ("an area type frame with a narrow nib", area_type.clone(), 0.5, None, [47.5, 57.5, 105.0, 85.0]),
        // The frame's corners at (50, 60) and (150, 140) give the box along the diagonals.
        (
            "an area type frame with a narrow nib, turned",
            area_type,
            0.5,
            diagonal,
            [110.0 * half - 2.5, -90.0 * half - 2.5, 180.0 * half + 5.0, 180.0 * half + 5.0],
        ),
    ] {
        let found = region(n, nib(size), axes);
        assert!(largest_difference(found, expected) < 0.5, "{what}: {found:?}, not {expected:?}");
    }
    // The frame's corners at (50, 60) and (150, 140) give the box along the diagonals.
    let [x, _, width, _] = region(group(vec![inside, frame], true), nib(24.0), diagonal);
    let (from, to) = (110.0 * half - 12.0, 290.0 * half + 12.0);
    assert!((x - from).abs() < 0.5 && (x + width - to).abs() < 0.5, "a clipping path, turned: {x} and {width}, not {from} to {to}");

    let rect = |bounds, fill| Node::path(NodeId(0), shapes::rectangle(bounds), Appearance::basic(fill, Paint::None, 0.0));
    let frame = rect(Rect::new(0.0, 0.0, 100.0, 40.0), Paint::None);
    let ink = rect(Rect::new(25.0, 15.0, 75.0, 25.0), Paint::solid(Color::BLACK));
    let mut transparent = group(vec![rect(Rect::new(5.0, 5.0, 95.0, 35.0), Paint::solid(Color::BLACK))], false);
    transparent.opacity = 0.0;
    let art = group(vec![frame.clone(), ink.clone(), transparent], false);
    let found = region(line(1.0), BrushKind::Art(ArtBrush { art, ..Default::default() }), diagonal);
    // The ink spans (75, 95) to (125, 105) on the horizontal line.
    let expected = [170.0 * half, -30.0 * half, 60.0 * half, 60.0 * half];
    assert!(largest_difference(found, expected) < 0.5, "an Art brush with an unpainted frame, turned: {found:?}, not {expected:?}");

    let mut ink = ink;
    ink.appearance.effects.push(Effect { params: json!({"offset": 5.0}), ..fx("path.offsetPath") });
    let art = group(vec![frame, ink], false);
    let [x, y, w, h] = region(line(1.0), BrushKind::Art(ArtBrush { art, ..Default::default() }), diagonal);
    // The offset grows the ink to span (70, 90) to (130, 110) in document space.
    let expected = Rect::new(160.0 * half, -40.0 * half, 240.0 * half, 40.0 * half);
    assert!(
        x <= expected.x0 + 0.5 && y <= expected.y0 + 0.5 && x + w >= expected.x1 - 0.5 && y + h >= expected.y1 - 0.5,
        "an Art brush with an offset effect, turned: {:?} should enclose {expected:?}",
        Rect::new(x, y, x + w, y + h)
    );
}

/// The region of a live SVG filter given in percentages of the object's box holds what the raster effects
/// of the object's fills, strokes and members paint, each on the side where it paints, in every user
/// space, and follows the brush art of brushed strokes.
#[test]
fn a_live_filters_region_holds_the_raster_effects_inside_the_object() {
    use vectorcraft_brush::{Brush, BrushKind, Calligraphic};

    let shadow = |x: f64, y: f64| Effect { params: json!({ "x": x, "y": y, "blur": 0.0 }), ..fx("stylize.dropShadow") };
    let line = || {
        let path = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_svg("M50 100H150").unwrap());
        let mut n = Node::path(NodeId(0), path, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
        n.appearance.stroke_mut().unwrap().brush = Some("Nib".into());
        n
    };
    let line_with = |effect: Effect| {
        let mut n = line();
        n.appearance.stroke_mut().unwrap().effects.push(effect);
        n
    };
    // Measure the region written for `n` in the user space with `space` among its parameters.
    let region = |n: Node, space: serde_json::Value| {
        let mut d = Document::new(400.0, 400.0);
        let nib = BrushKind::Calligraphic(Calligraphic { size: 24.0, ..Default::default() });
        vectorcraft_brush::store(&mut d, &[Brush { name: "Nib".into(), kind: nib }]);
        let art = std::sync::Arc::new(line_with(shadow(30.0, 0.0)));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Shadowed".into(), art });
        live_filter_region(d, n, space)
    };
    let group = |members: Vec<Node>, clip: bool| {
        let children = members.into_iter().enumerate().map(|(i, n)| std::sync::Arc::new(Node { id: NodeId(1000 + i as u64), ..n })).collect();
        Node::new(NodeId(0), NodeKind::Group { children, clip })
    };
    let square = || {
        let path = shapes::rectangle(Rect::new(100.0, 100.0, 150.0, 150.0));
        Node::path(NodeId(0), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
    };
    let filled = |effect: Effect| {
        let mut n = square();
        n.appearance.fill_mut().unwrap().effects.push(effect);
        n
    };
    let outlined = |effect: Effect| {
        let path = shapes::rectangle(Rect::new(100.0, 100.0, 150.0, 150.0));
        let mut n = Node::path(NodeId(0), path, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0));
        n.appearance.stroke_mut().unwrap().effects.push(effect);
        n
    };
    let member = |mut n: Node, effect: Effect| {
        n.appearance.effects.push(effect);
        group(vec![n], false)
    };
    let mut frame = line_with(shadow(0.0, 40.0));
    let NodeKind::Path { path, .. } = &mut frame.kind else { panic!("a line is a path") };
    *path = shapes::rectangle(Rect::new(50.0, 60.0, 150.0, 140.0));
    frame.set_clipping_path(true);
    let shadowed = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Shadowed".into(), xf: Affine::IDENTITY });
    let mut text = TextObject::point(Point::ZERO, "Hi", CharStyle { size: 12.0, ..Default::default() });
    text.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(50.0, 60.0, 150.0, 140.0)) };
    text.type_path_paint = Some(Box::new((*line_with(shadow(0.0, 40.0)).appearance).clone()));
    let area_type = Node::new(NodeId(0), NodeKind::Text(Box::new(text)));
    let blur = Effect { params: json!({ "radius": 10.0 }), ..fx("blur.gaussian") };
    let hidden = Effect { visible: false, ..shadow(30.0, 0.0) };
    let h = std::f64::consts::FRAC_1_SQRT_2;
    let (page, diagonal) = (json!({}), json!({ "axes": [h, h, -h, h] }));
    for (what, n, space, expected) in [
        ("a fill's shadow", filled(shadow(30.0, 0.0)), &page, [100.0, 100.0, 80.0, 50.0]),
        ("a fill's hidden shadow", filled(hidden), &page, [100.0, 100.0, 50.0, 50.0]),
        ("a stroke's shadow", outlined(shadow(0.0, 20.0)), &page, [95.0, 95.0, 60.0, 80.0]),
        // The canvas draws a blur one and a half times its radius past the art.
        ("a blurred member", member(square(), blur), &page, [85.0, 85.0, 80.0, 80.0]),
        // Along the diagonals the square goes from (200, -50) to (300, 50), and its shadow 60 further
        // along the first one, all divided by the root of 2.
        ("a fill's shadow, turned", filled(shadow(30.0, 30.0)), &diagonal, [200.0 * h, -50.0 * h, 160.0 * h, 100.0 * h]),
        // The nib draws 12 past the line on every side.
        ("a brushed stroke's shadow", line_with(shadow(0.0, 40.0)), &page, [38.0, 88.0, 124.0, 64.0]),
        ("a brushed member's shadow", member(line(), shadow(0.0, 40.0)), &page, [38.0, 88.0, 124.0, 64.0]),
        ("a brushed symbol's shadow", shadowed, &page, [38.0, 88.0, 154.0, 24.0]),
        ("a brushed clipping path's shadow", group(vec![square(), frame], true), &page, [38.0, 48.0, 124.0, 144.0]),
        (
            "a brushed stroke's shadow, turned",
            line_with(shadow(0.0, 40.0)),
            &diagonal,
            [150.0 * h - 12.0, -50.0 * h - 12.0, 140.0 * h + 24.0, 140.0 * h + 24.0],
        ),
        // The frame goes from (110, -90) to (290, 90) along the diagonals, divided by the root of 2.
        (
            "the shadow of an area type frame's brushed stroke, turned",
            area_type,
            &diagonal,
            [110.0 * h - 12.0, -90.0 * h - 12.0, 220.0 * h + 24.0, 220.0 * h + 24.0],
        ),
    ] {
        let found = region(n, space.clone());
        assert!(largest_difference(found, expected) < 0.5, "{what}: {found:?}, not {expected:?}");
    }
    // A brushed line that a geometry effect reshapes counts whole, with its shadow, and only as far as a
    // clip around it shows.
    let reshaped = || {
        let mut n = line();
        n.appearance.effects.extend([Effect { params: json!({ "offset": 5.0 }), ..fx("path.offsetPath") }, shadow(0.0, 80.0)]);
        n
    };
    let [_, y, _, height] = region(group(vec![reshaped()], false), json!({}));
    assert!((88.0 - 5.0 - 6.0..=88.5).contains(&y) && y + height >= 191.5, "a reshaped brushed member's shadow: {y} and {height}");
    let mut plain = Node::path(NodeId(0), shapes::rectangle(Rect::new(50.0, 60.0, 150.0, 140.0)), Appearance::default());
    plain.set_clipping_path(true);
    let clipped = region(group(vec![reshaped(), plain], true), json!({}));
    assert!(largest_difference(clipped, [50.0, 60.0, 100.0, 80.0]) < 0.5, "a clipped brushed member: {clipped:?}");
    // In a skewed space, a point (x, y) of the document is at (x - y, y).
    let skewed = region(filled(shadow(30.0, 30.0)), json!({ "axes": [1.0, 0.0, 1.0, 1.0] }));
    assert!(largest_difference(skewed, [-50.0, 100.0, 100.0, 80.0]) < 0.5, "a fill's shadow, skewed: {skewed:?}");
    // The file leaves out template layers.
    let layer = |id: u64, members: Vec<Node>, is_template: bool| {
        let mut layer = Node::layer(NodeId(id), "Layer", vectorcraft_doc::LayerColor::Preset(0));
        let NodeKind::Layer { children, template, .. } = &mut layer.kind else { panic!("a layer is a layer") };
        *children = members.into_iter().map(std::sync::Arc::new).collect();
        *template = is_template;
        layer
    };
    let traced = Node { id: NodeId(1002), ..filled(shadow(200.0, 0.0)) };
    let art = Node { id: NodeId(1003), ..square() };
    let template = layer(1001, vec![traced], true);
    let nested = Node::group(NodeId(1004), vec![std::sync::Arc::new(template.clone())]);
    for omitted in [template.clone(), nested] {
        let found = region(layer(1000, vec![omitted, art.clone()], false), json!({}));
        assert!(largest_difference(found, [100.0, 100.0, 50.0, 50.0]) < 0.5, "a layer with a template layer: {found:?}");
    }
    let mut d = Document::new(400.0, 400.0);
    let symbol_art = std::sync::Arc::new(layer(1005, vec![template, art], false));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Traced".into(), art: symbol_art });
    let instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Traced".into(), xf: Affine::IDENTITY });
    let found = live_filter_region(d, instance, json!({}));
    assert!(largest_difference(found, [100.0, 100.0, 50.0, 50.0]) < 0.5, "a symbol with a template layer: {found:?}");
    // A user space with units twice as large has half the numbers, the stroke's weight included.
    let once = region(outlined(shadow(30.0, 30.0)), diagonal);
    let twice = region(outlined(shadow(30.0, 30.0)), json!({ "axes": [h, h, -h, h], "scale": 2.0 }));
    assert!(largest_difference(twice.map(|v| 2.0 * v), once) < 0.1, "{twice:?} is not half of {once:?}");
}

/// A skewed filter region encloses the corners of a butt stroke and its shadow.
#[test]
fn a_skewed_live_filter_region_encloses_butt_stroke_corners() {
    let path = shapes::line(Point::new(50.0, 100.0), Point::new(150.0, 100.0));
    let mut line = Node::path(NodeId(0), path, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0));
    let stroke = line.appearance.stroke_mut().unwrap();
    stroke.cap = vectorcraft_doc::LineCap::Butt;
    stroke.effects.push(Effect { params: json!({"x": 0.0, "y": 40.0, "blur": 0.0}), ..fx("stylize.dropShadow") });

    let [x, y, w, h] = live_filter_region(Document::new(400.0, 400.0), line, json!({"axes": [1.0, 0.0, 1.0, 1.0]}));
    let found = Rect::new(x, y, x + w, y + h);
    // The shadow's lower left corner and the stroke's upper right corner set the x limits.
    let expected = Rect::new(50.0 - 145.0, 95.0, 150.0 - 95.0, 145.0);
    assert!(
        found.x0 <= expected.x0 + 0.01 && found.y0 <= expected.y0 + 0.01 && found.x1 >= expected.x1 - 0.01 && found.y1 >= expected.y1 - 0.01,
        "{found:?} should enclose {expected:?}"
    );
}

/// An inline graphic's shadow widens the enclosing live filter region even inside nested groups.
#[test]
fn a_live_filter_region_holds_an_inline_graphics_shadow() {
    use std::sync::Arc;
    use vectorcraft_doc::{InlineArt, Symbol, TextRun};

    let offset = 120.0;
    let region = |visible| {
        let mut d = Document::new(400.0, 400.0);
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0));
        let mut square = Node::path(NodeId(1000), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        square.appearance.effects.push(Effect { visible, params: json!({"x": offset, "y": 0.0, "blur": 0.0}), ..fx("stylize.dropShadow") });
        d.symbols.push(Symbol { name: "Square".into(), dynamic: false, art: Arc::new(square) });

        let style = CharStyle { size: 40.0, ..Default::default() };
        let mut t = TextObject::point(Point::new(20.0, 80.0), "", style.clone());
        t.runs = vec![TextRun::inline(InlineArt::new("Square"), style)];
        t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &d.inline_resolved(&t)).bounds);
        let text = Node::new(NodeId(1001), NodeKind::Text(Box::new(t)));
        let inner = Node::group(NodeId(1002), vec![Arc::new(text)]);
        let outer = Node::group(NodeId(0), vec![Arc::new(inner)]);
        live_filter_region(d, outer, json!({}))
    };
    let hidden = region(false);
    let shown = region(true);
    assert_eq!([shown[0], shown[1], shown[3]], [hidden[0], hidden[1], hidden[3]], "the shadow falls to the right only");
    // The box of the type can go a little past the graphic.
    let wider = shown[2] - hidden[2];
    assert!((offset - 20.0..offset + 0.5).contains(&wider), "wider by {wider}, not {offset}");
}

/// In a turned filter space, the region encloses reshaped Art brush artwork and its stroke's shadow.
#[test]
fn a_turned_live_filter_region_encloses_art_brush_effects() {
    use std::sync::Arc;
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind};

    let rect = |bounds, fill| Node::path(NodeId(0), shapes::rectangle(bounds), Appearance::basic(fill, Paint::None, 0.0));
    let frame = rect(Rect::new(0.0, 0.0, 100.0, 40.0), Paint::None);
    let mut ink = rect(Rect::new(25.0, 15.0, 75.0, 25.0), Paint::solid(Color::BLACK));
    ink.appearance.effects.push(Effect { params: json!({"offset": 5.0}), ..fx("path.offsetPath") });
    let art = Node::group(NodeId(0), vec![Arc::new(frame), Arc::new(ink)]);
    let mut d = Document::new(400.0, 400.0);
    vectorcraft_brush::store(&mut d, &[Brush { name: "Art".into(), kind: BrushKind::Art(ArtBrush { art, ..Default::default() }) }]);

    let path = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_svg("M50 100H150").unwrap());
    let mut line = Node::path(NodeId(1000), path, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
    let stroke = line.appearance.stroke_mut().unwrap();
    stroke.brush = Some("Art".into());
    stroke.effects.push(Effect { params: json!({"x": 0.0, "y": 40.0, "blur": 0.0}), ..fx("stylize.dropShadow") });
    let h = std::f64::consts::FRAC_1_SQRT_2;
    let [x, y, w, height] = live_filter_region(d, line, json!({"axes": [h, h, -h, h]}));
    // The ink spans (70, 90) to (130, 110) before its shadow falls 40 pt down.
    let expected = Rect::new(160.0 * h, -40.0 * h, 280.0 * h, 80.0 * h);
    let found = Rect::new(x, y, x + w, y + height);
    assert!(
        found.x0 <= expected.x0 + 0.5 && found.y0 <= expected.y0 + 0.5 && found.x1 >= expected.x1 - 0.5 && found.y1 >= expected.y1 - 0.5,
        "{found:?} should enclose {expected:?}"
    );
}

/// A member's Radial Blur grows past its box, and its Outer Glow reaches farther at coarser resolution.
#[test]
fn a_live_filter_region_holds_a_members_radial_blur_and_outer_glow() {
    let region = |effect, ppi| {
        let mut d = Document::new(400.0, 400.0);
        d.raster_effects_ppi = ppi;
        let path = shapes::rectangle(Rect::new(100.0, 100.0, 150.0, 150.0));
        let mut square = Node::path(NodeId(1000), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        square.appearance.effects.push(effect);
        let group = Node::group(NodeId(0), vec![std::sync::Arc::new(square)]);
        live_filter_region(d, group, json!({}))
    };
    let radial = Effect { params: json!({"method": "zoom", "amount": 100, "quality": "draft"}), ..fx("blur.radial") };
    let [x, y, w, h] = region(radial, 72.0);
    assert!(x < 100.0 && y < 100.0 && x + w > 150.0 && y + h > 150.0, "a radial blur: {x}, {y}, {w}, {h}");

    let glow = Effect { params: json!({"blur": 8.0, "opacity": 100.0, "mode": "normal"}), ..fx("stylize.outerGlow") };
    let [_, _, coarse_w, coarse_h] = region(glow.clone(), 72.0);
    let [_, _, fine_w, fine_h] = region(glow, 300.0);
    // A quarter of a raster pixel per edge gives a difference of less than a point across the box.
    assert!((0.01..1.0).contains(&(coarse_w - fine_w)), "glow widths: {coarse_w}, {fine_w}");
    assert!((0.01..1.0).contains(&(coarse_h - fine_h)), "glow heights: {coarse_h}, {fine_h}");
}

/// The region of a live SVG filter that uses the whole box of `n` in its user space.
fn live_filter_region(mut d: Document, mut n: Node, mut params: serde_json::Value) -> [f64; 4] {
    // The color matrix identifies this filter among those written for shadows, glows and blurs.
    let xml = r#"<filter id="m" filterUnits="userSpaceOnUse" x="0%" y="0%" width="100%" height="100%"><feColorMatrix type="saturate" values="1"/></filter>"#;
    n.id = d.alloc_id();
    params["xml"] = json!(xml);
    n.appearance.effects.push(Effect { params, ..fx("svg.filter") });
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let svg = export(&d, &ExportOptions::default());
    let xml = roxmltree::Document::parse(&svg).unwrap();
    let measured = xml.descendants().find(|n| {
        n.has_tag_name(("http://www.w3.org/2000/svg", "filter"))
            && n.children().any(|c| c.has_tag_name(("http://www.w3.org/2000/svg", "feColorMatrix")))
    });
    let filter = measured.unwrap_or_else(|| panic!("no live filter in {svg}"));
    ["x", "y", "width", "height"].map(|a| filter.attribute(a).unwrap().parse::<f64>().unwrap())
}

/// The largest difference between a number of `a` and the one of `b` in its place.
fn largest_difference(a: [f64; 4], b: [f64; 4]) -> f64 {
    a.iter().zip(b).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max)
}

/// `svg` drawn on white at 1 px/pt.
fn drawn(svg: &str, (width, height): (u32, u32)) -> vectorcraft_testkit::raster::Image {
    use craft_svg::tree::draw::resvg;
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).unwrap();
    let mut pm = resvg::tiny_skia::Pixmap::new(width, height).unwrap();
    pm.fill(resvg::tiny_skia::Color::WHITE);
    resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pm.as_mut());
    vectorcraft_testkit::raster::Image { width, height, rgba: pm.data().to_vec() }
}

/// A visible stack filter on a type frame encloses the frame's path and leaves the characters outside it.
#[test]
fn a_type_path_stack_filter_is_exported_around_its_frame() {
    let mut t = TextObject::point(Point::ZERO, "Area", CharStyle::default());
    t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(20.0, 20.0, 160.0, 100.0)) };
    let mut ap = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
    ap.effects.push(Effect {
        id: "svg.filter".into(),
        params: json!({ "xml": r#"<filter id="frame"><feGaussianBlur stdDeviation="3"/></filter>"# }),
        visible: true,
    });
    t.type_path_paint = Some(Box::new(ap));
    let svg = export(&doc_with(Node::new(NodeId(0), NodeKind::Text(Box::new(t)))), &ExportOptions::default());
    assert!(svg.contains("<feGaussianBlur"), "{svg}");
    let open = svg.find("<g filter=\"url(#").expect("the frame has a filter group");
    let close = open + svg[open..].find("</g>").expect("the filter group closes");
    let inside = &svg[open..close];
    assert!(inside.contains("<path") || inside.contains("<rect"), "{inside}");
    assert!(inside.contains("fill=\"#ffffff\""), "{inside}");
    assert!(!inside.contains("<text"), "the filter belongs only to the frame");
    assert!(svg[close..].contains("<text"), "the characters follow the filtered frame");
}

/// Separating a named frame from its characters must not reuse their exported IDs.
#[test]
fn named_baked_type_frames_have_unique_svg_ids() {
    for on_path in [false, true] {
        for row in [false, true] {
            let mut t = TextObject::point(Point::ZERO, "Type", CharStyle::default());
            let path = shapes::rectangle(Rect::new(20.0, 20.0, 160.0, 100.0));
            t.kind = if on_path {
                vectorcraft_doc::TextKind::OnPath { path, start: 0.0, end: None }
            } else {
                vectorcraft_doc::TextKind::Area { frame: path }
            };
            let mut ap = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
            let effect = Effect { params: json!({"offset": 5.0}), ..fx("path.offsetPath") };
            if row {
                ap.items[0].effects_mut().push(effect);
            } else {
                ap.effects.push(effect);
            }
            t.type_path_paint = Some(Box::new(ap));
            let mut n = Node::new(NodeId(0), NodeKind::Text(Box::new(t)));
            n.name = Some("NamedType".into());
            let d = doc_with(n);
            let before = d.clone();
            let svg = export(&d, &ExportOptions::default());
            assert!(svg.contains("<text"), "characters stay text: {svg}");
            assert!(vectorcraft_testkit::svg_shapes(&svg) > 0, "frame artwork is exported");
            assert!(svg.contains("id=\"NamedType\""), "the source name survives: {svg}");
            let mut ids = std::collections::HashSet::new();
            for attr in svg.split(" id=\"").skip(1) {
                let id = attr.split('"').next().unwrap();
                assert!(ids.insert(id), "duplicate SVG id {id}; on_path={on_path}, row={row}: {svg}");
            }
            let baked = vectorcraft_effects::bake_document(&d).unwrap();
            let mut ids = std::collections::HashSet::new();
            baked.walk(|n| assert!(ids.insert(n.id), "duplicate baked node id {}", n.id));
            assert_eq!(d, before, "export and baking preserve the source");
        }
    }
}

#[test]
fn a_clipping_paths_transform_effect_moves_the_written_clip_path() {
    // A clip group whose clipping path covers x 0 to 50; `effect` moves it 50 pt right.
    let clipped = |x0: f64, effect: bool| {
        let mut clip =
            Node::path(NodeId(0), shapes::rectangle(Rect::new(x0, 0.0, x0 + 50.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
        if let NodeKind::Path { clipping, .. } = &mut clip.kind {
            *clipping = true;
        }
        if effect {
            clip.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 50}), visible: true });
        }
        let art = Node::path(
            NodeId(0),
            shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let mut d = Document::new(200.0, 200.0);
        let (clip, art) = (Node { id: d.alloc_id(), ..clip }, Node { id: d.alloc_id(), ..art });
        let g = Node::new(d.alloc_id(), NodeKind::Group { children: vec![std::sync::Arc::new(clip), std::sync::Arc::new(art)], clip: true });
        let l = d.layers[0].id;
        d.insert(Some(l), 0, g).unwrap();
        let svg = export(&d, &ExportOptions::default());
        let open = svg.find("<clipPath").expect("a clip path");
        let body = &svg[open..open + svg[open..].find("</clipPath>").expect("its end")];
        body[body.find('>').unwrap()..].to_string()
    };
    assert_eq!(clipped(0.0, true), clipped(50.0, false), "the clip path is written where the effect moves it");
    assert_ne!(clipped(0.0, true), clipped(0.0, false));
}

#[test]
fn geometry_effects_on_type_export_as_its_reshaped_outlines() {
    let style = CharStyle { size: 40.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let mut n = Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 60.0), "Hi", style))));
    let plain = export(&doc_with(n.clone()), &ExportOptions::default());
    assert!(plain.contains("<text"), "{plain}");
    n.appearance.effects =
        vec![Effect { id: "distort.roughen".into(), params: json!({"size": 3, "relative": false}), visible: true }, fx("stylize.dropShadow")];
    let svg = export(&doc_with(n), &ExportOptions::default());
    assert!(!svg.contains("<text") && svg.contains("<path"), "{svg}");
    assert!(svg.contains("<filter "), "the shadow stays a filter: {svg}");
}

/// The region of an opacity mask covers the art of a brush that follows its stroke's width points.
#[test]
fn a_masks_region_covers_a_widened_calligraphic_stroke() {
    let path = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_svg("M60 100 L140 100").unwrap());
    let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    let stroke = ap.stroke_mut().unwrap();
    stroke.brush = Some("10 pt. Oval".into());
    stroke.set_width_profile(Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 40.0, 40.0), (1.0, 40.0, 40.0)] }));
    let stroke = stroke.clone();
    let mut n = Node::path(NodeId(0), path.clone(), ap);
    let shape =
        Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 95.0, 200.0, 105.0)), Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
    n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(shape, true)));
    let doc = doc_with(n);
    let brush = vectorcraft_brush::find(&doc, "10 pt. Oval").unwrap();
    let drawn = vectorcraft_brush::stroke_pieces(&doc, &brush, &path.to_bezpath(), &stroke)[0].geometric_bounds().unwrap().height();
    let svg = export(&doc, &ExportOptions::default());
    let xml = roxmltree::Document::parse(&svg).unwrap();
    let mask = xml.descendants().find(|e| e.has_tag_name("mask")).expect("a mask");
    let height: f64 = mask.attribute("height").unwrap().parse().unwrap();
    assert!(height >= drawn, "the region is {height} high, the brush art {drawn}");
}

/// The region of an opacity mask covers what live effects in a brush's art add to it, a shadow included.
#[test]
fn a_masks_region_covers_the_live_effects_in_brush_art() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    let square = |r: Rect| Node::path(NodeId(2), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
    let region = |effects: Vec<Effect>| {
        let mut art = square(Rect::new(0.0, 0.0, 20.0, 20.0));
        art.appearance.effects = effects;
        let line = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_svg("M80 100H120").unwrap());
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        ap.stroke_mut().unwrap().brush = Some("Stamps".into());
        let mut n = Node::path(NodeId(0), line, ap);
        n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(square(Rect::new(80.0, 95.0, 120.0, 105.0)), true)));
        let mut doc = doc_with(n);
        vectorcraft_brush::store(&mut doc, &[Brush { name: "Stamps".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        let svg = export(&doc, &ExportOptions::default());
        let xml = roxmltree::Document::parse(&svg).unwrap();
        let mask = xml.descendants().find(|e| e.has_tag_name("mask")).expect("a mask");
        let [y, height] = ["y", "height"].map(|name| mask.attribute(name).unwrap().parse::<f64>().unwrap());
        (y, y + height)
    };
    let offset = || Effect { id: "path.offsetPath".into(), params: json!({"offset": 60}), visible: true };
    let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"x": 0, "y": 40, "blur": 0}), visible: true };
    let plain = region(vec![]);
    assert!(plain.0 > 30.0 && plain.1 < 170.0, "{plain:?}");
    let grown = region(vec![offset()]);
    assert!(grown.0 <= 30.0 && grown.1 >= 170.0, "{grown:?}");
    let shaded = region(vec![offset(), shadow]);
    assert!(shaded.1 >= 210.0, "{shaded:?}");
}

/// What `n` paints, in paint order, with consecutive repeats dropped: 'b' for a blue fill, 'r' for a
/// red fill and 'g' for a green stroke, each with whether a clip group clips it. Clipping paths
/// themselves are left out.
fn painted_order(n: &Node, clipped: bool, out: &mut Vec<(char, bool)>) {
    use vectorcraft_doc::AppearanceItem;
    let solid = |p: &Paint, r: f32, g: f32, b: f32| matches!(p, Paint::Solid { color, .. } if *color == Color::rgb(r, g, b));
    for i in &n.appearance.items {
        let mark = match i {
            AppearanceItem::Fill(f) if solid(&f.paint, 0.0, 0.0, 1.0) => 'b',
            AppearanceItem::Fill(f) if solid(&f.paint, 1.0, 0.0, 0.0) => 'r',
            AppearanceItem::Stroke(s) if s.width > 0.0 && solid(&s.paint, 0.0, 1.0, 0.0) => 'g',
            _ => continue,
        };
        if out.last() != Some(&(mark, clipped)) {
            out.push((mark, clipped));
        }
    }
    let clips = matches!(n.kind, NodeKind::Group { clip: true, .. });
    for c in n.children().into_iter().flatten().skip(usize::from(clips)) {
        painted_order(c, clipped || clips, out);
    }
}

#[test]
fn painted_clipping_type_exports_with_group_effect() {
    // Type filled blue and stroked green clips a red square in a group with an Offset Path effect:
    // the SVG paints the type's fill inside the clip behind the square, and its stroke over the
    // clipped art, outside the clip.
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
    let style = CharStyle { size: 40.0, fill: blue, stroke: green, stroke_width: 2.0, ..Default::default() };
    let mut d = Document::new(200.0, 200.0);
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(5.0, 60.0), "IIII", style))));
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), red);
    let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![std::sync::Arc::new(text), std::sync::Arc::new(square)], clip: true });
    let mut outer = Node::group(d.alloc_id(), vec![std::sync::Arc::new(clip)]);
    outer.appearance.effects.push(Effect { params: json!({"offset": 1}), ..fx("path.offsetPath") });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, outer).unwrap();
    let svg = export(&d, &ExportOptions::default());
    let back = vectorcraft_svg::import(&svg).unwrap_or_else(|e| panic!("{e}: {svg}"));
    let mut order = vec![];
    for layer in &back.layers {
        painted_order(layer, false, &mut order);
    }
    assert_eq!(order, [('b', true), ('r', true), ('g', false)], "{svg}");
}

/// A URL, an SVG id, a class, data, an event and another application's attribute.
fn attributes() -> ObjectAttributes {
    ObjectAttributes {
        url: "https://example.com/badge".into(),
        svg_id: Some("badge".into()),
        classes: vec!["mark".into()],
        data: vec![("part".into(), "7".into())],
        events: vec![("onclick".into(), "pick()".into())],
        foreign: vec![ForeignAttribute { ns: "urn:plotter".into(), prefix: "plotter".into(), name: "pen".into(), value: "2".into() }],
        ..Default::default()
    }
}

/// Asserts that one element of `svg` has all of [`attributes`], with `id` as its id, that no id
/// repeats, and that its URL links `links` elements, that one among them.
fn assert_attributes_once(svg: &str, id: &str, links: usize, what: &str) {
    let xml = roxmltree::Document::parse(svg).unwrap_or_else(|e| panic!("{what}: {e}: {svg}"));
    let holders: Vec<_> = xml.descendants().filter(|e| e.attribute("data-part").is_some()).collect();
    let [holder] = holders.as_slice() else { panic!("{what}: {} elements have the data: {svg}", holders.len()) };
    assert_eq!(holder.attribute("data-part"), Some("7"), "{what}: {svg}");
    assert_eq!(holder.attribute("id"), Some(id), "{what}: {svg}");
    let mut ids = std::collections::HashSet::new();
    for id in xml.descendants().filter_map(|e| e.attribute("id")) {
        assert!(ids.insert(id), "{what}: duplicate id {id}: {svg}");
    }
    assert_eq!(holder.attribute("class"), Some("mark"), "{what}: {svg}");
    assert_eq!(holder.attribute("onclick"), Some("pick()"), "{what}: {svg}");
    assert_eq!(holder.attribute(("urn:plotter", "pen")), Some("2"), "{what}: {svg}");
    let link = |e: &roxmltree::Node<'_, '_>| e.attribute(("http://www.w3.org/1999/xlink", "href")) == Some("https://example.com/badge");
    assert!(holder.ancestors().any(|e| e.has_tag_name(("http://www.w3.org/2000/svg", "a")) && link(&e)), "{what}: {svg}");
    assert_eq!(xml.descendants().filter(link).count(), links, "{what}: {svg}");
    assert_eq!(svg.matches("onclick=").count(), 1, "{what}: {svg}");
}

/// Type, an image, symbol instances and a repeat of a named square reshaped by a geometry effect,
/// copied with a drop shadow, copied and recolored by a color adjustment, or in a group with a
/// geometry effect (type), keep their attributes on one element, with their SVG id or, without one,
/// their layer name as its id.
#[test]
fn objects_drawn_through_their_outlines_keep_their_attributes() {
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let offset = || Effect { params: json!({"offset": 2}), ..fx("path.offsetPath") };
    let copied = || vec![fx("stylize.dropShadow"), Effect { params: json!({"moveH": 60, "copies": 2}), ..fx("distort.transform") }];
    let image = vectorcraft_doc::ImageObject {
        key: "photo".into(),
        width: 20,
        height: 20,
        xf: Affine::translate((20.0, 20.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut leaf = Node::path(NodeId(1001), shapes::rectangle(Rect::new(20.0, 20.0, 30.0, 30.0)), red.clone());
    leaf.name = Some("Leaf".into());
    let kinds = [
        ("repeat", NodeKind::Repeat(RepeatSpec::grid(vec![std::sync::Arc::new(leaf)], 5.0, 5.0))),
        ("type", NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 60.0), "Hi", CharStyle { size: 40.0, ..Default::default() })))),
        ("image", NodeKind::Image(Box::new(image))),
        ("symbol instance", NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY }),
        ("instance of two squares", NodeKind::SymbolInstance { symbol: "Pair".into(), xf: Affine::IDENTITY }),
    ];
    for (kind, node) in kinds {
        let levels = || Effect { params: json!({"outputBlack": 40}), ..fx("adjust.levels") };
        let mut cases =
            vec![("reshaped", vec![offset()]), ("copied", copied()), ("copied and recolored", copied().into_iter().chain([levels()]).collect())];
        if matches!(node, NodeKind::SymbolInstance { .. }) {
            cases.push(("copied without a shadow and recolored", copied().into_iter().skip(1).chain([levels()]).collect()));
        }
        for (case, effects) in cases {
            let mut n = Node::new(NodeId(0), node.clone());
            n.appearance.effects = effects;
            n.extras_mut().attrs = Some(Box::new(attributes()));
            let mut d = doc_with(n);
            d.images.insert("photo".into(), vectorcraft_doc::ImageBlob::new("image/png", vec![1, 2, 3]));
            let mut square = |x| std::sync::Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 20.0, x + 20.0, 40.0)), red.clone()));
            let (mark, squares) = (square(20.0), vec![square(20.0), square(45.0)]);
            let pair = std::sync::Arc::new(Node::group(d.alloc_id(), squares));
            for (name, art) in [("Mark", mark), ("Pair", pair)] {
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art });
            }
            assert_attributes_once(&export(&d, &ExportOptions::default()), "badge", 1, &format!("{case} {kind}"));
            let id = d.layers[0].children().unwrap()[0].id;
            let n = d.node_mut(id).unwrap();
            n.name = Some("Badge mark".into());
            n.edit_attrs(|a| a.svg_id = None);
            assert_attributes_once(&export(&d, &ExportOptions::default()), "Badge_mark", 1, &format!("{case} named {kind}"));
        }
        if kind == "type" {
            let mut n = Node::new(NodeId(1000), node);
            n.extras_mut().attrs = Some(Box::new(attributes()));
            let mut group = Node::group(NodeId(0), vec![std::sync::Arc::new(n)]);
            group.appearance.effects.push(offset());
            assert_attributes_once(&export(&doc_with(group), &ExportOptions::default()), "badge", 1, "type in a reshaped group");
        }
    }
}

/// A live effect or a compound shape in a pattern's tile or in an opacity mask is written as what it
/// draws: as in the document that holds that art as plain paths. SVG Tiny leaves masks out.
#[test]
fn live_art_in_tiles_and_masks_is_written_as_it_draws() {
    use vectorcraft_testkit::fixtures::{live_art, masked, tiled};
    let tiny = ExportOptions { profile: vectorcraft_svg::Profile::Tiny12, ..Default::default() };
    for (what, art) in live_art() {
        let mut scratch = Document::new(200.0, 200.0);
        scratch.raise_next_id(10_000);
        let drawn = vectorcraft_effects::bake_art(&mut scratch, &art).unwrap_or_else(|| panic!("{what} is live"));
        let drawn = std::sync::Arc::new(drawn);
        let (tiles, mask) = (tiled(art.clone()), masked(art));
        let mut plain_tiles = tiles.clone();
        plain_tiles.patterns[0].art = vec![drawn.clone()];
        let mut plain_mask = mask.clone();
        let square = mask.layers[0].children().unwrap()[0].id;
        plain_mask.node_mut(square).unwrap().extras_mut().mask.as_mut().unwrap().art = drawn;
        for (place, def, live, plain) in [("a tile", "<pattern ", tiles, plain_tiles), ("a mask", "<mask ", mask, plain_mask)] {
            let svg = export(&live, &ExportOptions::default());
            assert!(svg.contains(def), "{what} in {place}: {svg}");
            assert_eq!(svg, export(&plain, &ExportOptions::default()), "{what} in {place}");
            assert_eq!(export(&live, &tiny), export(&plain, &tiny), "{what} in {place}, SVG Tiny");
        }
    }
}

/// The live effects in a brush's art are written as what they draw in each copy the brush makes: as in
/// the document that holds those copies as objects.
#[test]
fn live_art_in_brushes_is_written_as_it_draws() {
    use vectorcraft_testkit::fixtures::{brushed, live_brush_art};
    // The elements that draw, without their ids.
    let shapes = |d: &Document, o: &ExportOptions| -> Vec<String> {
        let svg = export(d, o);
        let draws =
            |line: &&str| ["<path ", "<polygon ", "<polyline ", "<rect ", "<line ", "<ellipse ", "<circle "].iter().any(|tag| line.starts_with(tag));
        let without_id =
            |line: &str| line.split_once(" id=\"").and_then(|(a, rest)| Some(format!("{a}{}", rest.split_once('"')?.1))).unwrap_or(line.into());
        let found: Vec<String> = svg.lines().map(str::trim_start).filter(draws).map(without_id).collect();
        assert!(!found.is_empty(), "{svg}");
        found
    };
    let tiny = ExportOptions { profile: vectorcraft_svg::Profile::Tiny12, ..Default::default() };
    for (what, art) in live_brush_art() {
        for (kind, live, pieces) in brushed(&art) {
            for o in [&ExportOptions::default(), &tiny] {
                assert_eq!(shapes(&live, o), shapes(&pieces, o), "{what} in a {kind} brush, {:?}", o.profile);
            }
        }
    }
}

/// Clipping type with a geometry effect, filled and stroked: its fill and its stroke link to the
/// URL, and only the fill has the other attributes, whether the effect is the type's or its
/// group's.
#[test]
fn reshaped_clipping_type_writes_its_attributes_once() {
    for own in [true, false] {
        let offset = Effect { params: json!({"offset": 1}), ..fx("path.offsetPath") };
        let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
        let style = CharStyle { size: 40.0, stroke: green, stroke_width: 2.0, ..Default::default() };
        let mut text = Node::new(NodeId(1000), NodeKind::Text(Box::new(TextObject::point(Point::new(5.0, 60.0), "II", style))));
        text.extras_mut().attrs = Some(Box::new(attributes()));
        if own {
            text.appearance.effects.push(offset.clone());
        }
        let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
        let square = Node::path(NodeId(1001), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), red);
        let mut clip = Node::group(NodeId(0), vec![std::sync::Arc::new(text), std::sync::Arc::new(square)]);
        clip.set_clips(true);
        if !own {
            clip.appearance.effects.push(offset);
        }
        assert_attributes_once(&export(&doc_with(clip), &ExportOptions::default()), "badge", 2, if own { "type" } else { "group" });
    }
}
