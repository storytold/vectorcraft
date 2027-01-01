//! Strokes on type in SVG: character stroke options on live text (and back), runs that differ
//! from the first, and the object's own strokes drawn over the glyph outlines.

use craft_geom::{Affine, Point};
use craft_svg::tree::usvg::roxmltree;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{AppearanceItem, CharStyle, Dash, Document, LineCap, LineJoin, Node, NodeKind, StrokeAlign, StrokeLayer, TextObject, TextRun};
use vectorcraft_svg::{ExportOptions, Profile, export, import};

fn text_doc(t: TextObject, items: Vec<AppearanceItem>) -> Document {
    let mut d = Document::new(300.0, 200.0);
    let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    n.appearance.items = items;
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

fn stroked() -> CharStyle {
    CharStyle {
        size: 40.0,
        stroke: Paint::solid(Color::BLACK),
        stroke_width: 2.0,
        stroke_cap: LineCap::Round,
        stroke_join: LineJoin::Round,
        stroke_dash: Some(Dash { pattern: vec![3.0, 1.0], ..Default::default() }),
        ..Default::default()
    }
}

#[test]
fn an_object_stroke_on_type_is_written_with_its_dashes() {
    let mut st = StrokeLayer::new(Paint::solid(Color::rgb8(255, 0, 0)), 3.0);
    st.dash = Some(Dash { pattern: vec![4.0, 2.0], ..Default::default() });
    st.opacity = 0.5;
    let t = TextObject::point(Point::new(20.0, 100.0), "Dashed", CharStyle { size: 40.0, ..Default::default() });
    for outline_text in [false, true] {
        let svg = export(&text_doc(t.clone(), vec![AppearanceItem::Stroke(st.clone())]), &ExportOptions { outline_text, ..Default::default() });
        assert!(svg.contains("stroke-dasharray=\"4 2\""), "{svg}");
        assert!(svg.contains("stroke-opacity=\"0.5\""), "{svg}");
        assert_eq!(svg.contains("<text"), !outline_text, "{svg}");
    }
}

/// The number in attribute `name` of the only `<filter>` in `svg`.
fn filter_attribute(svg: &str, name: &str) -> f64 {
    let xml = roxmltree::Document::parse_with_options(svg, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
    let filters: Vec<_> = xml.descendants().filter(|n| n.tag_name().name() == "filter").collect();
    assert_eq!(filters.len(), 1, "{svg}");
    filters[0].attribute(name).unwrap().parse().unwrap()
}

/// A filter region cuts off what is outside it, so the region of a shadow, and that of an SVG
/// filter that measures its region against the object, hold the miter spikes of character strokes:
/// of type, of type in a group, a symbol, a nested symbol and an inline graphic of other type, and
/// of type that clips a group.
#[test]
fn filter_regions_hold_the_miter_spikes_of_type() {
    use std::sync::Arc;
    use vectorcraft_doc::{Effect, InlineArt, Symbol};

    let shadow = Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({"x": 1, "y": 1, "blur": 0}), visible: true };
    let measured = r#"<filter id="m" filterUnits="userSpaceOnUse" x="0%" y="0%" width="100%" height="100%"><feOffset dx="0"/></filter>"#;
    let measured = Effect { id: "svg.filter".into(), params: serde_json::json!({ "xml": measured }), visible: true };
    let style = CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 8.0, stroke_miter_limit: 10.0, ..Default::default() };
    // The wedge's tip is at x = 110 and the spike's point at about x = 138.
    let t = vectorcraft_text::test_fonts::wedge_type(Point::new(40.0, 100.0), style).unwrap();
    for what in ["type", "group", "symbol", "nested symbol", "inline graphic", "clip group"] {
        for effect in [&shadow, &measured] {
            let mut d = text_doc(t.clone(), vec![]);
            let id = d.layers[0].children().unwrap()[0].id;
            let text = d.node(id).unwrap().clone();
            let mut n = match what {
                "group" => Node::group(d.alloc_id(), vec![Arc::new(text)]),
                "clip group" => {
                    let mut g = Node::group(d.alloc_id(), vec![Arc::new(text)]);
                    g.set_clips(true);
                    g
                }
                "symbol" | "nested symbol" => {
                    d.symbols.push(Symbol { dynamic: false, name: "Wedge".into(), art: Arc::new(text) });
                    let wedge = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Wedge".into(), xf: Affine::IDENTITY });
                    if what == "symbol" {
                        wedge
                    } else {
                        let outer = Node::group(d.alloc_id(), vec![Arc::new(wedge)]);
                        d.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(outer) });
                        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Outer".into(), xf: Affine::IDENTITY })
                    }
                }
                "inline graphic" => {
                    d.symbols.push(Symbol { dynamic: false, name: "Wedge".into(), art: Arc::new(text) });
                    // At its natural size the art's box, stroke weight included, starts at the type's origin.
                    let art = d.inline_art_bounds("Wedge").unwrap();
                    let mut host = TextObject::point(Point::new(art.x0, 100.0), "", CharStyle::default());
                    host.runs = vec![TextRun::inline(InlineArt::new("Wedge"), CharStyle { size: art.height(), ..Default::default() })];
                    assert!(d.resolve_text_inline(&mut host));
                    host.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &host).bounds);
                    Node::new(d.alloc_id(), NodeKind::Text(Box::new(host)))
                }
                _ => text,
            };
            n.id = id;
            n.appearance.effects.push(effect.clone());
            *d.node_mut(id).unwrap() = n;
            let svg = export(&d, &ExportOptions::default());
            let right = filter_attribute(&svg, "x") + filter_attribute(&svg, "width");
            assert!(right > 138.0, "{what}, {}: {right} in {svg}", effect.id);
            // The region measured against the object is as large as the canvas measures it.
            assert!(effect.id != "svg.filter" || right < 139.0, "{what}: {right} in {svg}");
        }
    }
}

/// In the turned or unevenly scaled user space of an SVG filter, the region grows by a miter spike on
/// the side the spike is on, and by the weight of the stroke on the opposite one.
#[test]
fn a_turned_filter_region_grows_by_a_miter_spike_on_one_side() {
    let style = CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 8.0, stroke_miter_limit: 10.0, ..Default::default() };
    let t = vectorcraft_text::test_fonts::wedge_type(Point::new(40.0, 100.0), style).unwrap();
    let xml = r#"<filter id="m" filterUnits="userSpaceOnUse" x="0%" y="0%" width="100%" height="100%"><feOffset dx="0"/></filter>"#;
    // The spike's point is at x = 138.3 in the document, and the type and its stroke start at x = 36.
    // The y axis of the first filter points left, and the x axis of the second counts 2 pt a unit.
    let turned = ([0.0, 1.0, -1.0, 0.0], ["y", "height"], -138.3, -36.0);
    let uneven = ([2.0, 0.0, 0.0, 1.0], ["x", "width"], 18.0, 69.15);
    for (axes, [at, size], from, to) in [turned, uneven] {
        let mut d = text_doc(t.clone(), vec![]);
        let id = d.layers[0].children().unwrap()[0].id;
        let params = serde_json::json!({ "xml": xml, "axes": axes });
        let effect = vectorcraft_doc::Effect { id: "svg.filter".into(), params, visible: true };
        d.node_mut(id).unwrap().appearance.effects.push(effect);
        let svg = export(&d, &ExportOptions::default());
        let start = filter_attribute(&svg, at);
        let end = start + filter_attribute(&svg, size);
        assert!((start - from).abs() < 0.5 && (end - to).abs() < 0.5, "{at} from {start} to {end}, not {from} to {to}, in {svg}");
    }
}

#[test]
fn character_stroke_options_round_trip_through_live_text() {
    let svg = export(&text_doc(TextObject::point(Point::new(20.0, 100.0), "Round", stroked()), vec![]), &ExportOptions::default());
    for attr in ["stroke-linecap=\"round\"", "stroke-linejoin=\"round\"", "stroke-dasharray=\"3 1\""] {
        assert!(svg.contains(attr), "{attr}: {svg}");
    }
    let back = import(&svg).unwrap();
    let mut found = None;
    back.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            found = Some(t.runs[0].style.clone());
        }
    });
    let st = found.expect("live text comes back");
    assert_eq!((st.stroke_cap, st.stroke_join), (LineCap::Round, LineJoin::Round));
    assert_eq!(st.stroke_dash.map(|d| d.pattern), Some(vec![3.0, 1.0]));
}

/// Characters with a see-through fill are text while their fills stay apart, and outlines where a reader
/// would fill the overlap twice. Type with a see-through stroke stays text, with a note where strokes meet.
#[test]
fn see_through_type_is_outlined_only_where_its_fills_overlap() {
    for (tracking, fill_opacity, stroke_opacity, stroke_width, live, noted) in [
        (100.0, 0.5, 1.0, 0.0, true, false),
        (-500.0, 0.5, 1.0, 0.0, false, true),
        (-500.0, 1.0, 1.0, 0.0, true, false),
        (100.0, 1.0, 0.5, 1.0, true, false),
        (100.0, 1.0, 0.5, 20.0, true, true),
    ] {
        let stroke = if stroke_width > 0.0 { Paint::solid(Color::BLACK) } else { Paint::None };
        let st = CharStyle { size: 40.0, tracking, fill_opacity, stroke, stroke_opacity, stroke_width, ..Default::default() };
        let d = text_doc(TextObject::point(Point::new(20.0, 100.0), "HHH", st), vec![]);
        let out = vectorcraft_svg::export_full(&d, &ExportOptions::default(), None);
        let what = format!("{tracking}, {fill_opacity}, {stroke_opacity}: {}", out.svg);
        assert_eq!(out.svg.contains("<text"), live, "{what}");
        assert_eq!(out.warnings.iter().any(|w| w.contains("see-through")), noted, "{:?} {what}", out.warnings);
        assert_eq!(out.svg.matches("fill-opacity=\"0.5\"").count(), usize::from(fill_opacity < 1.0), "{what}");
    }
}

/// A see-through fill paints the glyphs and decoration bars in one path.
#[test]
fn see_through_decorated_type_is_outlined() {
    for (underline, strikethrough) in [(true, false), (false, true)] {
        for fill_opacity in [0.5, 1.0] {
            let st = CharStyle { size: 40.0, fill_opacity, underline, strikethrough, ..Default::default() };
            let d = text_doc(TextObject::point(Point::new(20.0, 100.0), "Hg", st), vec![]);
            let out = vectorcraft_svg::export_full(&d, &ExportOptions::default(), None);
            let outlined = fill_opacity < 1.0;
            assert_eq!(out.svg.contains("<text"), !outlined, "{}", out.svg);
            assert_eq!(out.svg.matches("fill-opacity=\"0.5\"").count(), usize::from(outlined), "{}", out.svg);
            assert_eq!(out.warnings.iter().any(|w| w.contains("text decorations")), outlined, "{:?}", out.warnings);
        }
    }
}

/// Gradient alpha counts for overlapping letters and decoration bars.
#[test]
fn see_through_gradient_fills_outline_overlaps_and_decorations() {
    use vectorcraft_color::{Gradient, GradientPaint};
    for (tracking, underline, overlap) in [(100.0, false, false), (-500.0, false, true), (100.0, true, true)] {
        for (first, last, fill_opacity) in [(0.5, 1.0, 1.0), (1.0, 1.0, 1.0), (0.0, 0.0, 1.0), (0.0, 0.0, 0.5)] {
            let mut gradient = Gradient::default();
            gradient.stops[0].opacity = first;
            gradient.stops[1].opacity = last;
            let fill = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
            let st = CharStyle { size: 40.0, tracking, underline, fill, fill_opacity, ..Default::default() };
            let d = text_doc(TextObject::point(Point::new(20.0, 100.0), "HHH", st), vec![]);
            let out = vectorcraft_svg::export_full(&d, &ExportOptions::default(), None);
            let outlined = overlap && first == 0.5;
            assert_eq!(out.svg.contains("<text"), !outlined, "{}", out.svg);
            assert_eq!(out.warnings.iter().any(|w| w.contains("see-through fill")), outlined, "{:?}", out.warnings);
        }
    }
}

/// Only live character strokes warn about overlapping translucent strokes.
#[test]
fn translucent_aligned_strokes_do_not_warn_about_overlap() {
    for stroke_align in [StrokeAlign::Center, StrokeAlign::Inside, StrokeAlign::Outside] {
        let st = CharStyle { tracking: 100.0, stroke_align, stroke_width: 20.0, stroke_opacity: 0.5, stroke_dash: None, ..stroked() };
        let d = text_doc(TextObject::point(Point::new(20.0, 100.0), "HHH", st), vec![]);
        let out = vectorcraft_svg::export_full(&d, &ExportOptions::default(), None);
        assert!(out.svg.contains("<text"), "{}", out.svg);
        assert_eq!(out.warnings.iter().any(|w| w.contains("see-through stroke")), stroke_align == StrokeAlign::Center, "{:?}", out.warnings);
    }
}

/// A `url(#…)` paint that comes down to one color keeps the alpha of that color, and a rule for paths has no
/// part in it.
#[test]
fn a_paint_server_that_is_one_color_keeps_its_alpha_on_type() {
    for rule in ["", "<style>path { fill-opacity: 0.5 !important }</style>", "<style>path:not([id]) { fill-opacity: 0.5 !important }</style>"] {
        for fill in ["url(#one)", "url(#missing) rgba(255, 0, 0, 0.4)"] {
            let input = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 320 100">{rule}<defs><linearGradient id="one">
                <stop stop-color="red" stop-opacity="0.4"/></linearGradient></defs>
                <text x="20" y="45" font-size="24" fill="{fill}" fill-opacity="0.5">Aa</text></svg>"##
            );
            let runs = live_runs(&import(&input).unwrap());
            let [(_, st, _)] = runs.as_slice() else { panic!("expected one run, got {runs:?}") };
            assert_eq!(st.fill, Paint::solid(Color::rgb8(255, 0, 0)), "{fill} {rule}");
            assert!((st.fill_opacity - 0.2).abs() < 2e-3, "{fill} {rule}: {}", st.fill_opacity);
        }
    }
}

/// Stroke-first type keeps the paint server's alpha on the stroke below the characters.
#[test]
fn a_single_color_paint_server_keeps_alpha_on_the_stroke_under_text() {
    let input = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 320 100">
        <defs><linearGradient id="one"><stop stop-color="red" stop-opacity="0.4"/></linearGradient></defs>
        <text x="20" y="45" font-size="24" fill="blue" stroke="url(#one)" stroke-width="4" stroke-opacity="0.5" paint-order="stroke">Aa</text>
        </svg>"##;
    let d = import(input).unwrap();
    let mut texts = vec![];
    d.walk(|n| {
        if matches!(&n.kind, NodeKind::Text(_)) {
            texts.push(n.id);
        }
    });
    let [id] = texts.as_slice() else { panic!("expected one text, got {texts:?}") };
    let n = d.node(*id).unwrap();
    let (below, above) = n.appearance.split_contents();
    let [AppearanceItem::Stroke(stroke)] = below else { panic!("expected one stroke below the characters, got {below:?}") };
    assert!(above.is_empty());
    assert_eq!(stroke.paint, Paint::solid(Color::rgb8(255, 0, 0)));
    assert!((stroke.opacity - 0.2).abs() < 2e-3, "{}", stroke.opacity);
    assert!(live_runs(&d).iter().all(|(_, st, _)| !st.has_stroke()));
}

/// The text, the style and the object's opacity of each run of live type in `doc`.
fn live_runs(doc: &Document) -> Vec<(String, CharStyle, f32)> {
    let mut runs = Vec::new();
    doc.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            runs.extend(t.runs.iter().map(|r| (r.text.clone(), r.style.clone(), n.opacity)));
        }
    });
    runs
}

/// The opacity of a text's fill or stroke is that of its characters, and is written back on them.
#[test]
fn text_fill_and_halo_stroke_opacities_round_trip() {
    for (attrs, fill, stroke, expected_attr) in [
        (r##"fill="#ffffff" fill-opacity="0.3" stroke="none""##, Some(0.3), None, r#"fill-opacity="0.3""#),
        (r##"fill="none" stroke="#ffffff" stroke-width="4" stroke-opacity="30%""##, None, Some(0.3), r#"stroke-opacity="0.3""#),
    ] {
        let painted =
            |st: &CharStyle| ((!st.fill.is_none()).then_some(st.fill_layer().opacity), (!st.stroke.is_none()).then_some(st.stroke_layer().opacity));
        let input =
            format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 320 100"><text x="160" y="45" font-size="24" {attrs}>Aa</text></svg>"#);
        let doc = import(&input).unwrap();
        let runs = live_runs(&doc);
        assert_eq!(runs.len(), 1);
        let (text, st, opacity) = &runs[0];
        assert_eq!(text, "Aa");
        assert_eq!(painted(st), (fill, stroke));
        assert_eq!(*opacity, 1.0);

        let svg = export(&doc, &ExportOptions::default());
        assert!(svg.contains("<text") && svg.contains(expected_attr), "{svg}");
        let back = live_runs(&import(&svg).unwrap());
        assert_eq!(back.len(), 1);
        assert_eq!((back[0].0.as_str(), painted(&back[0].1), back[0].2), ("Aa", (fill, stroke), 1.0));
    }
}

/// Characters inherit each paint opacity, a `<tspan>` can set its own, and the color's alpha counts too.
#[test]
fn text_paint_opacities_inherit_and_reset_independently() {
    let input = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 320 100">
        <g fill-opacity="0.5" stroke-opacity="30%">
            <text x="20" y="45" font-size="24" fill="#ffffff80" stroke="#ffffff" opacity="0.6">A<tspan
                fill="#fff" style="fill-opacity:200%;stroke-opacity:-0.1">B</tspan>C</text>
        </g>
    </svg>"##;
    let doc = import(input).unwrap();
    let runs = live_runs(&doc);
    let [a, b, c] = runs.as_slice() else { panic!("expected three editable runs, got {runs:?}") };
    assert_eq!((a.0.as_str(), b.0.as_str(), c.0.as_str()), ("A", "B", "C"));
    for (_, st, opacity) in [a, c] {
        assert!((st.fill_layer().opacity - 64.0 / 255.0).abs() < 1e-6);
        assert_eq!(st.stroke_layer().opacity, 0.3);
        assert_eq!(*opacity, 0.6);
    }
    assert_eq!((b.1.fill_layer().opacity, b.1.stroke_layer().opacity, b.2), (1.0, 0.0, 0.6));

    let svg = export(&doc, &ExportOptions::default());
    for attr in [r#"fill-opacity="0.251""#, r#"fill-opacity="1""#, r#"stroke-opacity="0.3""#, r#"stroke-opacity="0""#, r#"opacity="0.6""#] {
        assert!(svg.contains(attr), "{attr}: {svg}");
    }
    let back = live_runs(&import(&svg).unwrap());
    assert_eq!(back.iter().map(|r| r.0.as_str()).collect::<String>(), "ABC");
    let reset = back.iter().find(|r| r.0 == "B").unwrap();
    assert_eq!((reset.1.fill_opacity, reset.1.stroke_opacity, reset.2), (1.0, 0.0, 0.6));
}

/// A rule for paths changes the paths of the file, and no text with a gradient.
#[test]
fn author_path_opacity_does_not_leak_into_text_paint_servers() {
    let input = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 320 100">
        <style>path { fill-opacity: 0.5 !important } text { stroke-opacity: 40% !important }</style>
        <defs><linearGradient id="g"><stop stop-color="white" stop-opacity="0.5"/>
            <stop offset="1" stop-color="black"/></linearGradient></defs>
        <path id="authored" d="M0 0h10v10H0z" style="fill-opacity:1"/>
        <text x="20" y="45" font-size="24" fill="url(#g)" fill-opacity="30%" stroke="url(#g)" style="stroke-opacity:0.8">Aa</text>
    </svg>"##;
    let doc = import(input).unwrap();
    let mut authored_opacity = None;
    doc.walk(|n| {
        if n.name.as_deref() == Some("authored") {
            authored_opacity = n.appearance.fill().map(|f| f.opacity);
        }
    });
    assert_eq!(authored_opacity, Some(0.5));
    let runs = live_runs(&doc);
    assert_eq!(runs.len(), 1);
    let st = &runs[0].1;
    for paint in [&st.fill, &st.stroke] {
        let Paint::Gradient(g) = paint else { panic!("expected a gradient, got {paint:?}") };
        assert_eq!(g.gradient.stops[0].opacity, 0.5);
    }
    assert_eq!((st.fill_opacity, st.stroke_opacity), (0.3, 0.4));
    let svg = export(&doc, &ExportOptions::default());
    for attr in [r#"fill-opacity="0.3""#, r#"stroke-opacity="0.4""#, r#"stop-opacity="0.5""#] {
        assert!(svg.contains(attr), "{attr}: {svg}");
    }
}

#[test]
fn outlined_type_scales_the_glyphs_and_their_strokes_together() {
    for (outline_text, stroke_align) in [(true, StrokeAlign::Center), (true, StrokeAlign::Outside), (false, StrokeAlign::Outside)] {
        let style = CharStyle { stroke_width: 8.0, stroke_align, stroke_dash: None, ..stroked() };
        let bounds = |xf| {
            let mut t = TextObject::point(Point::new(20.0, 40.0), "H", style.clone());
            t.xf = xf * t.xf;
            let svg = export(&text_doc(t, vec![]), &ExportOptions { outline_text, ..Default::default() });
            assert_eq!(svg.contains("<text"), !outline_text, "{svg}");
            let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).unwrap();
            tree.root().abs_stroke_bounding_box()
        };
        let base = bounds(Affine::IDENTITY);
        assert!(base.width() > 8.0 && base.height() > 8.0, "{base:?}");
        for (x, y) in [(2.0, 2.0), (3.0, 0.5)] {
            let scaled = bounds(Affine::scale_non_uniform(f64::from(x), f64::from(y)));
            assert!((scaled.width() - base.width() * x).abs() < 0.05, "{stroke_align:?}: {base:?} at {x}x: {scaled:?}");
            assert!((scaled.height() - base.height() * y).abs() < 0.05, "{stroke_align:?}: {base:?} at {y}x: {scaled:?}");
        }
    }
}

#[test]
fn stretched_character_strokes_keep_their_shape_when_reopened() {
    for (outline_text, stroke_align) in [(true, StrokeAlign::Center), (true, StrokeAlign::Outside), (false, StrokeAlign::Outside)] {
        let style = CharStyle { fill: Paint::None, stroke_width: 8.0, stroke_align, stroke_dash: None, ..stroked() };
        let mut text = TextObject::point(Point::new(20.0, 100.0), "H", style);
        text.xf = Affine::scale_non_uniform(3.0, 0.5) * text.xf;
        let svg = export(&text_doc(text, vec![]), &ExportOptions { outline_text, ..Default::default() });
        let reopened = export(&import(&svg).unwrap(), &ExportOptions::default());
        let bounds = |svg: &str| usvg::Tree::from_str(svg, &usvg::Options::default()).unwrap().root().abs_stroke_bounding_box();
        let (before, after) = (bounds(&svg), bounds(&reopened));
        assert!((before.width() - after.width()).abs() < 0.05, "{stroke_align:?}: {before:?} -> {after:?}");
        assert!((before.height() - after.height()).abs() < 0.05, "{stroke_align:?}: {before:?} -> {after:?}");
    }
}

#[test]
fn art_sized_svg_contains_stroked_type() {
    use kurbo::Shape;
    for (outline_text, stroke_align) in [(true, StrokeAlign::Center), (true, StrokeAlign::Outside), (false, StrokeAlign::Outside)] {
        for x in [0.5, 3.0] {
            let style = CharStyle { fill: Paint::None, stroke_width: 8.0, stroke_align, stroke_dash: None, ..stroked() };
            let mut text = TextObject::point(Point::new(20.0, 100.0), "H", style);
            let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text);
            text.cached_bounds = Some(layout.glyphs.first().unwrap().outline.bounding_box());
            text.xf = Affine::scale_non_uniform(x, 0.5) * text.xf;
            let svg = export(&text_doc(text, vec![]), &ExportOptions { artboard: None, outline_text, ..Default::default() });
            let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).unwrap();
            let (art, size) = (tree.root().abs_stroke_bounding_box(), tree.size());
            assert!(art.left() >= -0.05 && art.right() <= size.width() + 0.05, "{stroke_align:?} at {x}x: {art:?}, {size:?}");
            assert!(art.top() >= -0.05 && art.bottom() <= size.height() + 0.05, "{stroke_align:?} at {x}x: {art:?}, {size:?}");
        }
    }
}

/// The box of the only underline or strikethrough bar of `t`, in the document.
#[track_caller]
fn bar(t: &TextObject) -> craft_geom::Rect {
    use kurbo::Shape;
    let db = vectorcraft_text::FontDb::global();
    let bars = vectorcraft_text::decorations(&vectorcraft_text::layout(db, t), db, t);
    let [(_, bar)] = &bars[..] else { panic!("{} bars", bars.len()) };
    t.xf.transform_rect_bbox(bar.bounding_box())
}

/// Check the colors of points of `d` on the canvas and in its SVG and SVG Tiny exports, with type
/// as outlines.
#[track_caller]
fn assert_drawn_and_written(d: &Document, points: &[(Point, [u8; 4])]) {
    use craft_svg::tree::draw::resvg;
    use vectorcraft_testkit::raster::{Image, channel_diff, render_region};
    let written = |profile| {
        let opts = ExportOptions { profile, outline_text: true, artboard: Some(0), ..Default::default() };
        let tree = resvg::usvg::Tree::from_str(&export(d, &opts), &resvg::usvg::Options::default()).unwrap();
        let mut pixmap = resvg::tiny_skia::Pixmap::new(1200, 800).unwrap();
        resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(4.0, 4.0), &mut pixmap.as_mut());
        Image { width: 1200, height: 800, rgba: pixmap.data().to_vec() }
    };
    let canvas = render_region(d, craft_geom::Rect::new(0.0, 0.0, 300.0, 200.0), 4.0);
    for (name, img) in [("canvas", canvas), ("SVG", written(Profile::Svg11)), ("SVG Tiny", written(Profile::Tiny12))] {
        for (p, want) in points {
            let got = img.pixel((p.x * 4.0) as u32, (p.y * 4.0) as u32);
            assert!(channel_diff(got, *want) < 24, "{name} at {p:?}: {got:?}, want {want:?}");
        }
    }
}

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

/// Where a strikethrough crosses a letter, a stroke outside the type leaves the fill clear, as on
/// the canvas: a stroke of the characters and one of the type object itself.
#[test]
fn an_outside_stroke_stays_off_where_a_strikethrough_crosses_a_letter() {
    let blue = Paint::solid(Color::rgb8(0, 0, 255));
    let fill = CharStyle { size: 120.0, fill: Paint::solid(Color::rgb8(255, 0, 0)), strikethrough: true, ..Default::default() };
    let characters = CharStyle { stroke: blue.clone(), stroke_width: 6.0, stroke_align: StrokeAlign::Outside, ..fill.clone() };
    let object = StrokeLayer { align: StrokeAlign::Outside, ..StrokeLayer::new(blue, 6.0) };
    for (style, items) in [(characters, vec![]), (fill, vec![AppearanceItem::Stroke(object)])] {
        let t = TextObject::point(Point::new(60.0, 150.0), "I", style);
        // The middle of the bar is in the stem of the letter, and the stroke runs around its end.
        let bar = bar(&t);
        let (crossing, beside) = (bar.center(), Point::new(bar.x0 - 3.0, bar.center().y));
        assert_drawn_and_written(&text_doc(t, items), &[(crossing, RED), (beside, BLUE)]);
    }
}

/// Bars 0.0004 pt thick that cross in the middle of a 100 pt tile, stroked outside: the pattern "Tile".
fn crossed_bars() -> vectorcraft_doc::PatternDef {
    use craft_geom::{Rect, shapes};
    let mut cross = shapes::rectangle(Rect::new(0.0, 49.9998, 100.0, 50.0002));
    cross.subpaths.extend(shapes::rectangle(Rect::new(49.9998, 0.0, 50.0002, 100.0)).subpaths);
    let mut look = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.01);
    look.stroke_mut().unwrap().align = StrokeAlign::Outside;
    let art = Node::path(vectorcraft_doc::NodeId(0), cross, look);
    let mut tile = vectorcraft_doc::PatternDef::new("Tile", vec![std::sync::Arc::new(art)]);
    tile.tile = Rect::new(0.0, 0.0, 100.0, 100.0);
    tile
}

/// A pattern inside another is written again where SVG Tiny draws it larger than before, for its clips
/// outside strokes to be exact there. A smaller one uses what is written, and so does one past the
/// eighth size.
#[test]
fn a_tiny_pattern_in_a_pattern_is_written_again_where_it_is_larger() {
    use craft_geom::{Rect, shapes};
    let many: Vec<f64> = (1..=12).map(f64::from).collect();
    for (scales, patterns, inexact) in
        [(vec![1.0, 100.0], 4, true), (vec![100.0, 1.0], 3, false), (vec![100.0, 100.0], 2, false), (many, 12 + 8, true)]
    {
        let mut d = Document::new(80.0, 80.0);
        d.patterns.push(crossed_bars());
        let tiled = |pattern: &str, side: f64, xf: Affine| {
            let fill = vectorcraft_doc::Appearance::basic(Paint::Pattern { pattern: pattern.into(), xf }, Paint::None, 0.0);
            Node::path(vectorcraft_doc::NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, side, side)), fill)
        };
        d.patterns.push(vectorcraft_doc::PatternDef::new("Outer", vec![std::sync::Arc::new(tiled("Tile", 100.0, Affine::IDENTITY))]));
        for &scale in &scales {
            let mut square = tiled("Outer", 80.0, Affine::scale(scale));
            square.id = d.alloc_id();
            d.insert(d.default_layer(), usize::MAX, square).unwrap();
        }
        let opts = ExportOptions { profile: Profile::Tiny12, artboard: Some(0), ..Default::default() };
        let out = vectorcraft_svg::export_full(&d, &opts, None);
        assert_eq!(out.svg.matches("<pattern ").count(), patterns, "drawn {scales:?} times as large");
        let warned = out.warnings.iter().any(|w| w == vectorcraft_doc::stroke_geometry::OUTSIDE_CLIP_INEXACT);
        assert_eq!(warned, inexact, "drawn {scales:?} times as large");
    }
}

/// The clip outside parts too thin to unite at their own size is exact in SVG Tiny when a pattern or
/// the type's transform enlarges them.
#[test]
fn a_tiny_clip_outside_a_shape_is_as_fine_as_its_size_on_the_page() {
    use craft_geom::{Rect, shapes};
    let inexact = |d: &Document, outline_text: bool| {
        let opts = ExportOptions { profile: Profile::Tiny12, outline_text, artboard: Some(0), ..Default::default() };
        let out = vectorcraft_svg::export_full(d, &opts, None);
        assert!(out.svg.contains("clip-rule=\"evenodd\""), "a clip outside the shape");
        out.warnings.iter().any(|w| w == vectorcraft_doc::stroke_geometry::OUTSIDE_CLIP_INEXACT)
    };
    for (scale, want) in [(1.0, true), (100.0, false)] {
        let mut d = Document::new(80.0, 80.0);
        d.patterns.push(crossed_bars());
        let xf = Affine::translate((40.0, 40.0)) * Affine::scale(scale) * Affine::translate((-50.0, -50.0));
        let fill = vectorcraft_doc::Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf }, Paint::None, 0.0);
        let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 80.0)), fill);
        d.insert(d.default_layer(), 0, square).unwrap();
        assert_eq!(inexact(&d, false), want, "a tile drawn {scale} times as large");
    }
    for (scale, want) in [(1.0, true), (200.0, false)] {
        // A strikethrough 0.0005 pt thick crosses two letters 100 pt apart.
        let style = CharStyle {
            size: 0.01,
            tracking: 1e7,
            strikethrough: true,
            stroke: Paint::solid(Color::BLACK),
            stroke_width: 0.001,
            stroke_align: StrokeAlign::Outside,
            ..Default::default()
        };
        let mut t = TextObject::point(Point::new(60.0, 150.0), "II", style);
        t.xf *= Affine::scale(scale);
        let d = text_doc(t, vec![]);
        for outline_text in [false, true] {
            assert_eq!(inexact(&d, outline_text), want, "type drawn {scale} times as large, outlined: {outline_text}");
        }
    }
}

/// An underline reaches under trailing spaces, past the type's bounds: a stroke outside the type is
/// drawn around it there, and leaves its fill clear.
#[test]
fn an_outside_stroke_reaches_an_underline_under_trailing_spaces() {
    let style = CharStyle {
        size: 60.0,
        fill: Paint::solid(Color::rgb8(255, 0, 0)),
        stroke: Paint::solid(Color::rgb8(0, 0, 255)),
        stroke_width: 6.0,
        stroke_align: StrokeAlign::Outside,
        stroke_join: LineJoin::Round,
        underline: true,
        ..Default::default()
    };
    let t = TextObject::point(Point::new(20.0, 100.0), "I        ", style);
    let bar = bar(&t);
    let type_box = t.xf.transform_rect_bbox(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds);
    assert!(type_box.x1 + 20.0 < bar.x1, "the underline passes the type's bounds: {bar:?}, {type_box:?}");
    let (inside, below) = (Point::new(bar.x1 - 10.0, bar.center().y), Point::new(bar.x1 - 10.0, bar.y1 + 3.0));
    assert_drawn_and_written(&text_doc(t, vec![]), &[(inside, RED), (below, BLUE)]);
}

#[test]
fn outlined_tiny_type_keeps_document_space_precision() {
    let style = CharStyle { size: 0.014, stroke_width: 0.001, stroke_dash: None, ..stroked() };
    let mut text = TextObject::point(Point::new(0.02, 0.08), "H", style);
    text.xf = Affine::scale(1000.0) * text.xf;
    let opts = ExportOptions { outline_text: true, ..Default::default() };
    let svg = export(&text_doc(text.clone(), vec![]), &opts);
    text.runs[0].style.stroke = Paint::None;
    let fill_only = export(&text_doc(text, vec![]), &opts);
    let geometry = |svg: &str| usvg::Tree::from_str(svg, &usvg::Options::default()).unwrap().root().abs_bounding_box();
    let (stroked, fill) = (geometry(&svg), geometry(&fill_only));
    assert!((stroked.width() - fill.width()).abs() < 0.01, "{stroked:?} vs {fill:?}");
    assert!((stroked.height() - fill.height()).abs() < 0.01, "{stroked:?} vs {fill:?}");
}

/// `glyph` set at `size` with a stroke of 0.15 times its size, dashed by `dash` (in sizes, fitted to
/// corners), and shown `width` by `height` times larger: the exported outlines.
fn enlarged_glyph(glyph: &str, size: f64, dash: Option<[f64; 2]>, (width, height): (f64, f64)) -> String {
    let stroke_dash = dash.map(|d| Dash { pattern: d.map(|v| v * size).to_vec(), offset: 0.0, align_corners: true });
    let style = CharStyle { size, fill: Paint::None, stroke_width: size * 0.15, stroke_cap: LineCap::Butt, stroke_dash, ..stroked() };
    let mut text = TextObject::point(Point::new(60.0, 80.0), glyph, style);
    text.xf *= Affine::scale_non_uniform(width / size, height / size);
    export(&text_doc(text, vec![]), &ExportOptions { outline_text: true, ..Default::default() })
}

/// The pixels `svg` paints.
fn painted(svg: &str) -> Vec<bool> {
    use craft_svg::tree::draw::resvg;
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).unwrap();
    let mut pixels = resvg::tiny_skia::Pixmap::new(150, 110).unwrap();
    resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixels.as_mut());
    pixels.pixels().iter().map(|p| p.alpha() >= 128).collect()
}

/// Assert that `a` and `b` paint the same pixels, but for 2 in 100.
fn assert_paints_alike(a: &str, b: &str) {
    let (a, b) = (painted(a), painted(b));
    let union = a.iter().zip(&b).filter(|(a, b)| **a || **b).count();
    let difference = a.iter().zip(&b).filter(|(a, b)| a != b).count();
    assert!(union > 100 && difference * 100 < union * 2, "{difference} pixels differ out of {union}");
}

#[test]
fn a_stretched_small_glyph_keeps_the_curves_of_its_stroke() {
    let shown = |size| enlarged_glyph("O", size, None, (42.0, 14.0));
    assert_paints_alike(&shown(0.014), &shown(14.0));
}

#[test]
fn an_evenly_enlarged_small_glyph_keeps_its_fitted_dashes() {
    let shown = |size| enlarged_glyph("O", size, Some([0.3, 0.4]), (56.0, 56.0));
    assert_paints_alike(&shown(0.014), &shown(14.0));
}

/// The canvas draws a dash pattern too fine for the type's own size as a solid line.
#[test]
fn a_stretched_small_glyph_with_too_fine_dashes_has_a_solid_stroke() {
    // Dashes of 0.0000007 pt and gaps of 0.00000098 pt in text space, 0.042 and 0.059 pt as shown.
    let dashed = enlarged_glyph("H", 0.0014, Some([5e-4, 7e-4]), (84.0, 56.0));
    assert_paints_alike(&dashed, &enlarged_glyph("H", 0.0014, None, (84.0, 56.0)));
}

#[test]
fn a_run_without_the_first_runs_stroke_resets_it() {
    let mut t = TextObject::point(Point::new(20.0, 100.0), "Ab", stroked());
    t.runs.push(TextRun { text: "cd".into(), style: CharStyle { size: 40.0, ..Default::default() }, inline: None });
    let svg = export(&text_doc(t, vec![]), &ExportOptions::default());
    let second = svg.split("<tspan").nth(2).expect("a tspan per run");
    assert!(
        second.contains("stroke=\"none\"") && second.contains("stroke-linejoin=\"miter\"") && second.contains("stroke-dasharray=\"none\""),
        "{svg}"
    );
    // Outlined, each run's glyphs carry their own stroke options.
    let svg = export(
        &text_doc(TextObject::point(Point::new(20.0, 100.0), "Ab", stroked()), vec![]),
        &ExportOptions { outline_text: true, ..Default::default() },
    );
    assert!(svg.contains("stroke-linejoin=\"round\"") && svg.contains("stroke-dasharray=\"3 1\""), "{svg}");
}

/// The miter limit and weight of a path's stroke and of a text's come in within the ranges the
/// Stroke panel takes, measured at the scale they are drawn at.
#[test]
fn imported_stroke_numbers_are_kept_in_range() {
    let svg = |limit: &str, width: &str, scale: &str| {
        let stroke = format!(r#"stroke="black" stroke-width="{width}" stroke-miterlimit="{limit}" transform="scale({scale})""#);
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="200"><path d="M10 10H90V90" fill="none" {stroke}/><text x="20" y="100" {stroke}>Type</text></svg>"#
        )
    };
    let strokes = |limit: &str, width: &str, scale: &str| {
        let (mut path, mut text) = (None, None);
        import(&svg(limit, width, scale)).unwrap().walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                text = Some((t.runs[0].style.stroke_miter_limit, t.runs[0].style.stroke_width));
            } else if let Some(s) = n.appearance.stroke() {
                path = Some((s.miter_limit, s.width));
            }
        });
        (path.expect("a stroked path"), text.expect("stroked type"))
    };
    let max = vectorcraft_doc::MAX_COORD;
    let (path, text) = strokes("7", "2", "1");
    assert_eq!((path.0, text.0), (7.0, 7.0));
    let near = 0.5..=5.0;
    assert!(near.contains(&path.1) && near.contains(&text.1), "{path:?} {text:?}");
    for (width, scale) in [("90000000", "1"), ("3900000", "4")] {
        let (path, text) = strokes("100000", width, scale);
        assert_eq!((path, text), ((500.0, max), (500.0, max)), "{width} at {scale}");
    }
    // Beyond the range before it is scaled down, and within it as drawn.
    let (path, text) = strokes("100000", "8000000", "0.1");
    let drawn = 5e5..=1e6;
    assert!(drawn.contains(&path.1) && drawn.contains(&text.1), "{path:?} {text:?}");
}

/// Align Stroke on live type: the text stays live (filled, without the stroke) and the aligned
/// stroke is drawn on the glyph outlines, twice as wide and clipped (inside) or masked (outside),
/// as aligned strokes on paths are; outlined type carries it on its glyphs.
#[test]
fn an_aligned_character_stroke_keeps_the_text_live() {
    for (align, side) in [(StrokeAlign::Outside, "mask=\"url(#"), (StrokeAlign::Inside, "clip-path=\"url(#")] {
        let style = CharStyle { size: 40.0, stroke: Paint::solid(Color::BLACK), stroke_width: 2.0, stroke_align: align, ..Default::default() };
        let mut t = TextObject::point(Point::new(20.0, 100.0), "Live", style);
        t.runs.push(TextRun { text: " plain".into(), style: CharStyle { size: 40.0, ..stroked() }, inline: None });
        for outline_text in [false, true] {
            let svg = export(&text_doc(t.clone(), vec![]), &ExportOptions { outline_text, ..Default::default() });
            assert_eq!(svg.contains("<text"), !outline_text, "{svg}");
            assert!(svg.contains("stroke-width=\"4\"") && svg.contains(side), "{align:?} {outline_text}: {svg}");
            if !outline_text {
                let text = &svg[svg.find("<text").unwrap()..svg.find("</text>").unwrap()];
                assert!(!text.contains("stroke-width=\"4\""), "the live text doesn't stroke the aligned run: {text}");
                assert!(text.contains("stroke-width=\"2\""), "a centred run keeps its stroke on the text: {text}");
                assert!(svg[svg.find("</text>").unwrap()..].contains("stroke-width=\"4\""), "the aligned stroke lies over the text");
            }
        }
    }
}

/// The aligned stroke over live type follows the outside of a letter whose contours overlap: the
/// path it is drawn on, and the one that keeps it on its side, hold one contour.
#[test]
fn an_aligned_character_stroke_follows_the_outside_of_overlapping_contours() {
    for stroke_align in [StrokeAlign::Inside, StrokeAlign::Outside] {
        let style = CharStyle { size: 40.0, stroke: Paint::solid(Color::BLACK), stroke_width: 2.0, stroke_align, ..Default::default() };
        let t = vectorcraft_text::test_fonts::overlap_type(Point::new(20.0, 100.0), "H", style).unwrap();
        let svg = export(&text_doc(t, vec![]), &ExportOptions::default());
        assert!(svg.contains("<text"), "{svg}");
        let xml = roxmltree::Document::parse_with_options(&svg, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
        let contours: Vec<usize> = xml.descendants().filter_map(|n| n.attribute("d")).map(|d| d.matches(['M', 'm']).count()).collect();
        assert_eq!(contours, [1, 1], "{stroke_align:?}: {svg}");
    }
}

/// Type written as outlines is one path with its fill and stroke. Where a letter runs against one
/// whose contours overlap, the fill is a path of the contours of the font, under a path with the
/// stroke.
#[test]
fn an_outlined_fill_has_a_path_of_its_own_only_where_opposite_letters_overlap() {
    let style = CharStyle { size: 40.0, stroke: Paint::solid(Color::BLACK), stroke_width: 2.0, ..Default::default() };
    for (text, expected) in [("HO", vec![3]), ("Hx", vec![4, 2])] {
        let t = vectorcraft_text::test_fonts::overlap_type(Point::new(20.0, 100.0), text, style.clone()).unwrap();
        let svg = export(&text_doc(t, vec![]), &ExportOptions { outline_text: true, ..Default::default() });
        let xml = roxmltree::Document::parse_with_options(&svg, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
        let contours: Vec<usize> = xml.descendants().filter_map(|n| n.attribute("d")).map(|d| d.matches(['M', 'm']).count()).collect();
        assert_eq!(contours, expected, "{text}: {svg}");
    }
}
