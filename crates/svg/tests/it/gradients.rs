//! Gradient defs: text gradients span the laid-out text, stroke gradients the stroked area,
//! identical gradients share a def named after their swatch, and midpoints survive re-import.

use craft_geom::{Affine, PathData, Point, Rect, SubPath, shapes};
use vectorcraft_color::{
    Color, ContourGradient, Gradient, GradientKind, GradientMethod, GradientPaint, GradientSpread, GradientStop, MidpointCurve, Paint, Swatch,
};
use vectorcraft_doc::pattern::pattern_paint;
use vectorcraft_doc::{Appearance, CharStyle, ColorMode, Document, Node, NodeId, NodeKind, OpacityMask, PatternDef, Symbol, TextObject};
use vectorcraft_svg::{ExportOptions, base64_encode, export, import};
use vectorcraft_testkit::raster::{channel_diff, render_artboard};

fn black_to_white() -> GradientPaint {
    GradientPaint::new(Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]))
}

fn doc_with(nodes: impl FnOnce(&mut Document) -> Vec<Node>) -> Document {
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    for n in nodes(&mut d) {
        d.insert(Some(l), usize::MAX, n).unwrap();
    }
    d
}

/// A page filled with a gradient of `kind` from the spot ink "Warm" to `to`, "Cool" (a spot ink) or
/// "Plain" (a process color), in a document of `mode`.
fn from_warm_ink(kind: GradientKind, to: &str, mode: ColorMode, midpoint: f32) -> Document {
    let mut d = Document::new_with_mode(120.0, 80.0, mode);
    let color = |rgb: Color, cmyk: Color| if mode == ColorMode::Cmyk { cmyk } else { rgb };
    let warm = color(Color::rgb8(240, 90, 0), Color::cmyk(0.0, 0.7, 1.0, 0.0));
    let cool = color(Color::rgb8(16, 32, 96), Color::cmyk(1.0, 0.8, 0.0, 0.4));
    for (name, color, spot) in [("Warm", warm, true), ("Cool", cool, true), ("Plain", cool, false)] {
        d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot });
    }
    let stop = |at, color, name: &str| GradientStop { swatch: Some(name.into()), midpoint, ..GradientStop::new(at, color) };
    let g = Gradient { midpoints: MidpointCurve::Smooth, ..Gradient::new(kind, vec![stop(0.0, warm, "Warm"), stop(1.0, cool, to)]) };
    let paint = Paint::Gradient(Box::new(GradientPaint::new(g)));
    let page = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 120.0, 80.0)), Appearance::basic(paint, Paint::None, 0.0));
    d.insert(d.default_layer(), 0, page).unwrap();
    d
}

/// The value of `name` on the first element whose tag starts with `tag`.
fn attr(svg: &str, tag: &str, name: &str) -> f64 {
    let el = &svg[svg.find(tag).unwrap_or_else(|| panic!("no {tag}: {svg}"))..];
    let el = &el[..el.find('>').unwrap()];
    let k = format!(" {name}=\"");
    let i = el.find(&k).unwrap_or_else(|| panic!("no {name} in {el}")) + k.len();
    el[i..i + el[i..].find('"').unwrap()].parse().unwrap()
}

#[test]
fn gradient_text_spans_its_layout() {
    let st = CharStyle { size: 24.0, fill: Paint::Gradient(Box::new(black_to_white())), ..CharStyle::default() };
    let t = TextObject::point(Point::new(30.0, 100.0), "Gradient", st);
    let bounds = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds;
    let d = doc_with(|d| vec![Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))]);
    let svg = export(&d, &ExportOptions::default());
    assert!(svg.contains("fill=\"url(#linear-gradient-1)\""), "{svg}");
    // Text space is the <text> element's user space: the gradient runs across the glyphs.
    assert!((attr(&svg, "<linearGradient", "x1") - bounds.x0).abs() < 0.01, "{svg}");
    assert!((attr(&svg, "<linearGradient", "x2") - bounds.x1).abs() < 0.01, "{svg}");
    // Outlined, the same gradient sits on the outlines.
    let outlined = export(&d, &ExportOptions { outline_text: true, ..Default::default() });
    assert!((attr(&outlined, "<linearGradient", "x1") - (30.0 + bounds.x0)).abs() < 0.01, "{outlined}");
}

#[test]
fn stroke_gradients_span_the_stroke() {
    let d = doc_with(|d| {
        vec![Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(10.0, 20.0, 110.0, 70.0)),
            Appearance::basic(Paint::None, Paint::Gradient(Box::new(black_to_white())), 10.0),
        )]
    });
    let svg = export(&d, &ExportOptions::default());
    assert!(svg.contains("stroke=\"url(#"), "{svg}");
    assert_eq!(attr(&svg, "<linearGradient", "x1"), 5.0, "bounds less half the width");
    assert_eq!(attr(&svg, "<linearGradient", "x2"), 115.0);
}

#[test]
fn identical_gradients_share_a_def_named_after_the_swatch() {
    let mut g = black_to_white();
    g.swatch = Some("Night Fade".into());
    let fill = Appearance::basic(Paint::Gradient(Box::new(g.clone())), Paint::None, 0.0);
    let d = doc_with(|d| {
        let mut nodes = vec![];
        for _ in 0..3 {
            nodes.push(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)), fill.clone()));
        }
        // Elsewhere, the gradient fits other bounds: a def of its own.
        nodes.push(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 10.0, 200.0, 60.0)), fill.clone()));
        nodes
    });
    let svg = export(&d, &ExportOptions::default());
    assert_eq!(svg.matches("<linearGradient").count(), 2, "{svg}");
    assert_eq!(svg.matches("url(#Night_Fade)").count(), 3, "{svg}");
    assert!(svg.contains("id=\"Night_Fade-2\""), "{svg}");
}

/// The colors of two spot inks printed over each other lie on a curve, which SVG follows with stops.
#[test]
fn a_gradient_between_two_spot_inks_looks_as_on_the_canvas() {
    for mode in [ColorMode::Rgb, ColorMode::Cmyk] {
        for kind in [GradientKind::Linear, GradientKind::Radial, GradientKind::Conic, GradientKind::Diamond] {
            for midpoint in [0.5, 0.8] {
                let d = from_warm_ink(kind, "Cool", mode, midpoint);
                let svg = export(&d, &ExportOptions::default());
                assert!(!svg.contains("<image"), "{mode:?} {kind:?}: {svg}");
                let (canvas, written) = (render_artboard(&d), render_artboard(&import(&svg).unwrap()));
                // Away from the edges, the center and a conic gradient's seam.
                for (x, y) in (4..56).step_by(4).chain(64..118).flat_map(|x| [(x, 12), (x, 30), (x, 66)]) {
                    let (want, got) = (canvas.pixel(x, y), written.pixel(x, y));
                    assert!(channel_diff(want, got) <= 6, "{mode:?} {kind:?} at midpoint {midpoint}: {got:?} at {x}, {y}, not {want:?}");
                }
            }
        }
    }
}

/// A gradient along a stroke with corners is written as slices, whose ends show the overprint too.
#[test]
fn a_gradient_along_a_stroke_between_two_spot_inks_looks_as_on_the_canvas() {
    let mut d = from_warm_ink(GradientKind::Linear, "Cool", ColorMode::Rgb, 0.5);
    let paint = d.layers[0].children().unwrap()[0].appearance.fill_paint();
    let mut look = Appearance::basic(Paint::None, paint, 10.0);
    look.stroke_mut().unwrap().gradient_mode = vectorcraft_doc::StrokeGradientMode::Along;
    let corners = [(10.0, 20.0), (40.0, 60.0), (80.0, 60.0), (110.0, 20.0)].map(|(x, y)| Point::new(x, y));
    let line = Node::path(d.alloc_id(), PathData::single(SubPath::polyline(&corners, false)), look);
    d.insert(d.default_layer(), usize::MAX, line).unwrap();
    let (canvas, written) = (render_artboard(&d), render_artboard(&import(&export(&d, &ExportOptions::default())).unwrap()));
    for side in corners.windows(2) {
        for way in [0.3, 0.5, 0.7] {
            let p = side[0].lerp(side[1], way);
            let (x, y) = (p.x as u32, p.y as u32);
            let (want, got) = (canvas.pixel(x, y), written.pixel(x, y));
            assert!(channel_diff(want, got) <= 6, "{got:?} at {x}, {y}, not {want:?}");
        }
    }
}

/// The slices of a gradient along a stroke are clipped to the line and its arrowhead, also where the line
/// is too complex to unite with the head.
#[test]
fn a_dense_gradient_stroke_keeps_its_line_beside_its_arrowhead() {
    use vectorcraft_doc::stroke_geometry::{WrittenShape, for_writer};
    let line = SubPath::polyline(&[Point::new(20.0, 100.0), Point::new(180.0, 100.0)], false);
    let path = PathData::new(vec![line; 1200]);
    let mut dark = black_to_white();
    dark.gradient.stops[1].color = Color::rgb(0.0, 0.0, 0.5);
    let mut look = Appearance::basic(Paint::None, Paint::Gradient(Box::new(dark)), 4.0);
    let stroke = look.stroke_mut().unwrap();
    stroke.gradient_mode = vectorcraft_doc::StrokeGradientMode::Along;
    stroke.profile = Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
    stroke.end_arrow = Some(vectorcraft_doc::Arrowhead::Triangle);
    let WrittenShape::Fill(outlines) = for_writer(&path.to_bezpath(), craft_geom::FillRule::NonZero, stroke).shape else {
        panic!("a stroke with a width profile is written as outlines")
    };
    assert_eq!(outlines.len(), 2, "the line is not united with its head");
    let head = craft_geom::kurbo::Shape::bounding_box(&outlines[1]).center();

    let d = doc_with(|d| vec![Node::path(d.alloc_id(), path, look)]);
    let svg = export(&d, &ExportOptions::default());
    let (_, def) = svg.split_once("<clipPath ").expect("the slices are clipped");
    let (_, data) = def.split_once("<path d=\"").expect("the clip is a path");
    let (data, _) = data.split_once('"').expect("the path data ends");
    let clip = craft_geom::kurbo::BezPath::from_svg(data).expect("the clip is valid path data");
    let shown = render_artboard(&import(&svg).unwrap());
    let red = |p: Point| shown.over_white(p.x as u32, p.y as u32)[0];
    for (part, p) in [("line", Point::new(30.0, 100.0)), ("line", Point::new(100.0, 100.0)), ("head", head)] {
        assert!(craft_geom::kurbo::Shape::contains(&clip, p), "the clip holds the {part} at {p:?}");
        assert!(red(p) < 100, "the {part} is painted at {p:?}");
    }
    let beside = Point::new(100.0, 110.0);
    assert!(!craft_geom::kurbo::Shape::contains(&clip, beside) && red(beside) == 255, "nothing is painted beside the line");
}

/// A pattern or symbol whose gradient mixes two spot inks, or an ink and a process color, is defined
/// twice in a CMYK document when it is used inside and outside an opacity mask, and once in an RGB
/// document, where both look alike.
#[test]
fn a_definition_with_mixed_inks_serves_a_mask_or_the_page() {
    for (mode, to, expected) in
        [(ColorMode::Cmyk, "Cool", 2), (ColorMode::Cmyk, "Plain", 2), (ColorMode::Rgb, "Cool", 1), (ColorMode::Rgb, "Plain", 1)]
    {
        for (tag, name) in [("<pattern ", "Tile"), ("<symbol ", "Mark")] {
            let mut d = from_warm_ink(GradientKind::Linear, to, mode, 0.5);
            let art = d.layers[0].children().unwrap()[0].clone();
            d.remove(art.id).unwrap();
            let page = Rect::new(0.0, 0.0, 120.0, 80.0);
            let user = if name == "Tile" {
                let mut def = PatternDef::new(name, vec![art]);
                def.tile = page;
                d.patterns.push(def);
                let paint = Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY };
                Node::path(NodeId(0), shapes::rectangle(page), Appearance::basic(paint, Paint::None, 0.0))
            } else {
                d.symbols.push(Symbol { dynamic: false, name: name.into(), art });
                Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY })
            };
            let mut on_page = user.clone();
            on_page.id = d.alloc_id();
            d.insert(d.default_layer(), usize::MAX, on_page).unwrap();
            let masked = masked_by(&mut d, page, user);
            d.insert(d.default_layer(), usize::MAX, masked).unwrap();
            let svg = export(&d, &ExportOptions::default());
            assert_eq!(svg.matches(tag).count(), expected, "{mode:?} to {to}, {name}: {svg}");
        }
    }
}

/// Ink stops closer than six decimal places still have distinct written offsets.
#[test]
fn very_close_spot_ink_stops_keep_their_offsets_apart() {
    let mut d = from_warm_ink(GradientKind::Linear, "Cool", ColorMode::Rgb, 0.5);
    let id = d.layers[0].children().unwrap()[0].id;
    let Paint::Gradient(mut g) = d.node(id).unwrap().appearance.fill_paint() else { panic!("a gradient") };
    (g.gradient.stops[0].offset, g.gradient.stops[1].offset) = (0.100_000_1, 0.100_000_4);
    d.node_mut(id).unwrap().appearance.set_fill(Paint::Gradient(g));
    let svg = export(&d, &ExportOptions::default());
    let offsets: Vec<f64> = svg.split("<stop offset=\"").skip(1).map(|s| s.split('"').next().unwrap().parse().unwrap()).collect();
    assert!(offsets.len() > 2 && offsets.windows(2).all(|w| w[0] < w[1]), "{offsets:?}");
}

/// A CMYK document writes the whole ramp in its inks' colors. A midpoint outside the two inks still
/// reads back as a midpoint where the inks there show as a straight mix of display colors.
#[test]
fn a_midpoint_beside_two_spot_inks_comes_back() {
    for mode in [ColorMode::Rgb, ColorMode::Cmyk] {
        let mut d = from_warm_ink(GradientKind::Linear, "Cool", mode, 0.5);
        let id = d.layers[0].children().unwrap()[0].id;
        let Paint::Gradient(mut g) = d.node(id).unwrap().appearance.fill_paint() else { panic!("a gradient") };
        g.gradient.midpoints = MidpointCurve::default();
        (g.gradient.stops[1].offset, g.gradient.stops[1].midpoint) = (0.5, 0.7);
        // The inks to white would need stops of their own in a CMYK document, and a fade doesn't.
        let last = if mode == ColorMode::Cmyk {
            GradientStop { opacity: 0.4, ..GradientStop::new(1.0, g.gradient.stops[1].color) }
        } else {
            GradientStop::new(1.0, Color::WHITE)
        };
        g.gradient.stops.push(last);
        d.node_mut(id).unwrap().appearance.set_fill(Paint::Gradient(g));
        let svg = export(&d, &ExportOptions::default());
        assert_eq!(svg.matches("data-vc-midpoint=\"0.7\"").count(), 1, "{mode:?}: {svg}");
        let back = import(&svg).unwrap();
        let Paint::Gradient(read) = back.layers[0].children().unwrap()[0].appearance.fill_paint() else { panic!("a gradient") };
        let stops = &read.gradient.stops;
        let beside = &stops[stops.len() - 2];
        assert!((beside.offset - 0.5).abs() < 1e-4 && (beside.midpoint - 0.7).abs() < 1e-4, "{mode:?}: {beside:?}");
    }
}

/// So does a midpoint between an ink and a global process swatch, whose colors mix as plain ones do.
#[test]
fn a_midpoint_between_an_ink_and_a_process_swatch_comes_back() {
    let mut d = from_warm_ink(GradientKind::Linear, "Cool", ColorMode::Rgb, 0.5);
    let process = Color::rgb(0.2, 0.7, 0.3);
    d.swatches.push(Swatch { name: "Leaf".into(), paint: Paint::solid(process), global: true, spot: false });
    let id = d.layers[0].children().unwrap()[0].id;
    let Paint::Gradient(mut g) = d.node(id).unwrap().appearance.fill_paint() else { panic!("a gradient") };
    g.gradient.midpoints = MidpointCurve::default();
    (g.gradient.stops[1].offset, g.gradient.stops[1].midpoint) = (0.5, 0.7);
    g.gradient.stops.push(GradientStop { swatch: Some("Leaf".into()), ..GradientStop::new(1.0, process) });
    d.node_mut(id).unwrap().appearance.set_fill(Paint::Gradient(g));
    let svg = export(&d, &ExportOptions::default());
    assert_eq!(svg.matches("data-vc-midpoint=\"0.7\"").count(), 1, "{svg}");
}

/// A CMYK document with the RGB spot inks "Ember" and "Harbor", and a gradient of `kind` between them
/// over the page.
fn rgb_inks_in_cmyk(kind: GradientKind, dither: bool) -> (Document, Paint) {
    let mut d = Document::new_with_mode(120.0, 80.0, ColorMode::Cmyk);
    let stops = [("Ember", 0.0, Color::rgb8(255, 0, 0)), ("Harbor", 1.0, Color::rgb8(0, 160, 255))].map(|(name, at, color)| {
        assert!(d.swatch(name).is_none(), "a link to {name} finds the default swatch first");
        d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true });
        GradientStop { swatch: Some(name.into()), ..GradientStop::new(at, color) }
    });
    let mut g = GradientPaint::new(Gradient { dither, ..Gradient::new(kind, stops.to_vec()) });
    g.contour = (kind == GradientKind::Contour).then_some(ContourGradient { distance: 40.0, ..Default::default() });
    (d, Paint::Gradient(Box::new(g)))
}

/// A rectangle over `area` of the page.
fn area(d: &mut Document, area: Rect, fill: Paint) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(area), Appearance::basic(fill, Paint::None, 0.0))
}

/// A black rectangle over `at`, with `art` as its opacity mask.
fn masked_by(d: &mut Document, at: Rect, art: Node) -> Node {
    let mut n = area(d, at, Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)));
    n.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
    n
}

/// Asserts that the SVG of `d`, opened again, looks as `d` does in the middle rows.
fn assert_as_on_canvas(d: &Document, what: &str) {
    let svg = export(d, &ExportOptions::default());
    let (canvas, written) = (render_artboard(d), render_artboard(&import(&svg).unwrap()));
    for (x, y) in (4..54).step_by(5).chain((66..118).step_by(5)).flat_map(|x| [(x, 14), (x, 30), (x, 66)]) {
        let (want, got) = (canvas.pixel(x, y), written.pixel(x, y));
        assert!(channel_diff(want, got) <= 8, "{what}: {got:?} at {x}, {y}, not {want:?}");
    }
}

/// The stops for two inks whose own stops lie close together are written apart.
#[test]
fn stops_between_close_spot_inks_keep_places_of_their_own() {
    let mut d = from_warm_ink(GradientKind::Linear, "Cool", ColorMode::Rgb, 0.5);
    let id = d.layers[0].children().unwrap()[0].id;
    let look = &mut d.node_mut(id).unwrap().appearance;
    let Paint::Gradient(mut g) = look.fill_paint() else { panic!("a gradient") };
    (g.gradient.stops[0].offset, g.gradient.stops[1].offset) = (0.5, 0.5001);
    *look = Appearance::basic(Paint::Gradient(g), Paint::None, 0.0).into();
    let svg = export(&d, &ExportOptions::default());
    let offsets: Vec<f64> = svg.split("<stop offset=\"").skip(1).map(|s| s.split('"').next().unwrap().parse().unwrap()).collect();
    assert!(offsets.len() > 3 && offsets.windows(2).all(|w| w[0] < w[1]), "{offsets:?}");
    // The gradient's own stops keep their places and colors.
    assert_eq!((offsets.first(), offsets.last()), (Some(&0.5), Some(&0.5001)));
    assert!(svg.contains("offset=\"0.5\" stop-color=\"#f05a00\"") && svg.contains("offset=\"0.5001\" stop-color=\"#102060\""), "{svg}");
}

/// The canvas takes an opacity mask from the colors on screen, so two spot inks in its art mix in them
/// in a CMYK document too, and in inks again after it.
#[test]
fn two_spot_inks_in_the_mask_of_a_cmyk_document_mix_on_screen() {
    let page = Rect::new(0.0, 0.0, 120.0, 80.0);
    for (kind, dither) in [
        (GradientKind::Linear, false),
        (GradientKind::Radial, false),
        (GradientKind::Conic, false),
        (GradientKind::Diamond, false),
        (GradientKind::Linear, true),
        (GradientKind::Contour, false),
    ] {
        let (mut d, paint) = rgb_inks_in_cmyk(kind, dither);
        let art = area(&mut d, page, paint);
        let masked = masked_by(&mut d, page, art);
        d.insert(d.default_layer(), 0, masked).unwrap();
        assert_as_on_canvas(&d, &format!("{kind:?}, dither {dither}"));
    }
    let (mut d, paint) = rgb_inks_in_cmyk(GradientKind::Linear, false);
    let mut look = Appearance::basic(Paint::None, paint.clone(), 80.0);
    look.stroke_mut().unwrap().gradient_mode = vectorcraft_doc::StrokeGradientMode::Along;
    let corners = [(0.0, 40.0), (40.0, 40.0), (120.0, 40.0)].map(|(x, y)| Point::new(x, y));
    let line = Node::path(d.alloc_id(), PathData::single(SubPath::polyline(&corners, false)), look);
    let masked = masked_by(&mut d, page, line);
    d.insert(d.default_layer(), 0, masked).unwrap();
    assert_as_on_canvas(&d, "along a stroke");
}

/// A pattern tile and a symbol that mix two spot inks are written once for mask art and once for
/// other art, whichever comes first.
#[test]
fn a_tile_or_symbol_in_a_mask_and_outside_it_has_the_colors_of_each() {
    let page = Rect::new(0.0, 0.0, 120.0, 80.0);
    let (left, right) = (Rect::new(0.0, 0.0, 60.0, 80.0), Rect::new(60.0, 0.0, 120.0, 80.0));
    for symbol in [false, true] {
        for mask_first in [false, true] {
            let (mut d, paint) = rgb_inks_in_cmyk(GradientKind::Linear, false);
            let art = std::sync::Arc::new(area(&mut d, page, paint));
            if symbol {
                d.symbols.push(Symbol { dynamic: false, name: "Fade".into(), art });
            } else {
                d.patterns.push(PatternDef::new("Fade", vec![art]));
            }
            let show = |d: &mut Document, at: Rect| {
                if symbol {
                    let xf = Affine::scale_non_uniform(at.width() / page.width(), 1.0);
                    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Fade".into(), xf })
                } else {
                    area(d, at, pattern_paint("Fade"))
                }
            };
            let plain = show(&mut d, left);
            let mask = show(&mut d, page);
            let masked = masked_by(&mut d, right, mask);
            let nodes = if mask_first { [masked, plain] } else { [plain, masked] };
            for n in nodes {
                d.insert(d.default_layer(), usize::MAX, n).unwrap();
            }
            assert_as_on_canvas(&d, &format!("symbol {symbol}, mask first {mask_first}"));
        }
    }
}

/// The tints of an ink defined in RGB go to white otherwise in mask art of a CMYK document than on the
/// page, so a tile with them is written for each, whichever comes first.
#[test]
fn a_tile_with_the_tints_of_an_rgb_ink_serves_a_mask_or_the_page() {
    let page = Rect::new(0.0, 0.0, 120.0, 80.0);
    for mask_first in [false, true] {
        let mut d = from_warm_ink(GradientKind::Linear, "Cool", ColorMode::Cmyk, 0.5);
        let art = d.layers[0].children().unwrap()[0].clone();
        d.remove(art.id).unwrap();
        assert!(d.set_tint_source("Warm", Color::rgb8(240, 90, 0)));
        let Paint::Gradient(mut g) = art.appearance.fill_paint() else { panic!("a gradient") };
        g.gradient.stops[1] = GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 0.0, 0.0));
        assert!(d.source_stops(&mut g.gradient));
        let tile = area(&mut d, page, Paint::Gradient(g));
        d.patterns.push(PatternDef::new("Fade", vec![tile.into()]));
        let plain = area(&mut d, page, pattern_paint("Fade"));
        let mask = area(&mut d, page, pattern_paint("Fade"));
        let masked = masked_by(&mut d, page, mask);
        for n in if mask_first { [masked, plain] } else { [plain, masked] } {
            d.insert(d.default_layer(), usize::MAX, n).unwrap();
        }
        let svg = export(&d, &ExportOptions::default());
        assert_eq!(svg.matches("<pattern ").count(), 2, "mask first {mask_first}: {svg}");
    }
}

/// A CMYK document with a gradient of `kind` through `stops` over the page.
fn cmyk_page(kind: GradientKind, stops: Vec<GradientStop>, change: impl FnOnce(&mut GradientPaint)) -> Document {
    let mut d = Document::new_with_mode(120.0, 80.0, ColorMode::Cmyk);
    let mut g = GradientPaint::new(Gradient::new(kind, stops));
    change(&mut g);
    let page = area(&mut d, Rect::new(0.0, 0.0, 120.0, 80.0), Paint::Gradient(Box::new(g)));
    d.insert(d.default_layer(), 0, page).unwrap();
    d
}

const ORANGE: Color = Color::Cmyk { c: 0.0, m: 0.7, y: 1.0, k: 0.0 };
const GREEN: Color = Color::Cmyk { c: 0.8, m: 0.0, y: 0.9, k: 0.2 };
const PAPER: Color = Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k: 0.0 };

/// The canvas of a CMYK document mixes the inks of any two colors, which SVG follows with stops.
#[test]
fn a_gradient_in_a_cmyk_document_looks_as_on_the_canvas() {
    let rich = Color::cmyk(0.6, 0.5, 0.4, 1.0);
    let pairs = [
        ("process", ORANGE, GREEN),
        ("to white", GREEN, PAPER),
        ("a tint", ORANGE, Color::cmyk(0.0, 0.14, 0.2, 0.0)),
        ("gray", Color::gray(0.1), Color::gray(0.9)),
        ("rich black", rich, PAPER),
        ("RGB", ORANGE, Color::rgb8(40, 90, 160)),
    ];
    for (what, from, to) in pairs {
        for midpoint in [0.5, 0.8] {
            for kind in [GradientKind::Linear, GradientKind::Radial, GradientKind::Conic, GradientKind::Diamond] {
                let stops = vec![GradientStop { midpoint, ..GradientStop::new(0.0, from) }, GradientStop::new(1.0, to)];
                assert_as_on_canvas(&cmyk_page(kind, stops, |_| ()), &format!("{what}, {kind:?}, midpoint {midpoint}"));
            }
        }
    }
    // The middle, where a mix of the display colors is farthest off.
    let d = cmyk_page(GradientKind::Linear, vec![GradientStop::new(0.0, ORANGE), GradientStop::new(1.0, GREEN)], |_| ());
    let (canvas, written) = (render_artboard(&d), render_artboard(&import(&export(&d, &ExportOptions::default())).unwrap()));
    for x in 40..80 {
        let (want, got) = (canvas.pixel(x, 40), written.pixel(x, 40));
        assert!(channel_diff(want, got) <= 3, "{got:?} at {x}, not {want:?}");
    }
    for kind in [GradientKind::Linear, GradientKind::Radial, GradientKind::Conic] {
        assert_as_on_canvas(&from_warm_ink(kind, "Plain", ColorMode::Cmyk, 0.5), &format!("an ink to a process color, {kind:?}"));
    }
}

/// So do the gradients that are written as images: other methods, dither and contour gradients.
#[test]
fn an_image_of_a_gradient_in_a_cmyk_document_looks_as_on_the_canvas() {
    let ends = || vec![GradientStop::new(0.0, ORANGE), GradientStop::new(1.0, GREEN)];
    for method in [GradientMethod::Perceptual, GradientMethod::HueClockwise, GradientMethod::HueCounterclockwise] {
        assert_as_on_canvas(&cmyk_page(GradientKind::Linear, ends(), |g| g.gradient.method = method), &format!("{method:?}"));
    }
    assert_as_on_canvas(&cmyk_page(GradientKind::Radial, ends(), |g| g.gradient.dither = true), "dither");
    let contour = |g: &mut GradientPaint| g.contour = Some(ContourGradient { distance: 40.0, ..Default::default() });
    assert_as_on_canvas(&cmyk_page(GradientKind::Contour, ends(), contour), "contour");
}

/// A gradient along or across a stroke mixes the inks within each of its slices.
#[test]
fn a_stroke_gradient_in_a_cmyk_document_looks_as_on_the_canvas() {
    use vectorcraft_doc::StrokeGradientMode::{Across, Along};
    for mode in [Along, Across] {
        for (inks, midpoint) in [("Plain", 0.5), ("Plain", 0.8), ("Cool", 0.5)] {
            let mut d = from_warm_ink(GradientKind::Linear, inks, ColorMode::Cmyk, midpoint);
            let id = d.layers[0].children().unwrap()[0].id;
            let paint = d.node(id).unwrap().appearance.fill_paint();
            d.remove(id).unwrap();
            let mut look = Appearance::basic(Paint::None, paint, 80.0);
            look.stroke_mut().unwrap().gradient_mode = mode;
            let ends = [Point::new(0.0, 40.0), Point::new(120.0, 40.0)];
            let line = Node::path(d.alloc_id(), PathData::single(SubPath::polyline(&ends, false)), look);
            d.insert(d.default_layer(), 0, line).unwrap();
            assert_as_on_canvas(&d, &format!("{mode:?} to {inks}, midpoint {midpoint}"));
        }
    }
}

/// The canvas takes an opacity mask from the colors on screen, so its gradients keep their two stops.
#[test]
fn a_gradient_in_the_mask_of_a_cmyk_document_mixes_on_screen() {
    let page = Rect::new(0.0, 0.0, 120.0, 80.0);
    let stops = vec![GradientStop::new(0.0, ORANGE), GradientStop::new(1.0, PAPER)];
    let mut d = Document::new_with_mode(120.0, 80.0, ColorMode::Cmyk);
    let art = area(&mut d, page, Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops)))));
    let masked = masked_by(&mut d, page, art);
    d.insert(d.default_layer(), 0, masked).unwrap();
    assert_eq!(export(&d, &ExportOptions::default()).matches("<stop ").count(), 2);
}

/// Inks that show as a straight mix of display colors need no stops, and a midpoint between them comes
/// back. An RGB document mixes display colors, whatever model its colors are in.
#[test]
fn a_straight_mix_of_inks_keeps_its_stops_and_midpoint() {
    let near = Color::cmyk(0.0, 0.66, 0.95, 0.0);
    let mut rgb = cmyk_page(GradientKind::Linear, vec![GradientStop::new(0.0, ORANGE), GradientStop::new(1.0, GREEN)], |_| ());
    rgb.color_mode = ColorMode::Rgb;
    assert_eq!(export(&rgb, &ExportOptions::default()).matches("<stop ").count(), 2);
    let stops = vec![GradientStop { midpoint: 0.7, ..GradientStop::new(0.0, ORANGE) }, GradientStop::new(1.0, near)];
    let svg = export(&cmyk_page(GradientKind::Linear, stops, |_| ()), &ExportOptions::default());
    assert!(svg.matches("<stop ").count() == 3 && svg.contains("data-vc-midpoint=\"0.7\""), "{svg}");
}

/// A fade of one RGB color has another color in the inks of a CMYK document, but needs no stops for them, so
/// its midpoint comes back.
#[test]
fn a_midpoint_between_recolored_stops_comes_back() {
    let bright = Color::rgb(0.0, 1.0, 0.0);
    let stops =
        vec![GradientStop { midpoint: 0.7, ..GradientStop::new(0.0, bright) }, GradientStop { opacity: 0.4, ..GradientStop::new(1.0, bright) }];
    let svg = export(&cmyk_page(GradientKind::Linear, stops, |_| ()), &ExportOptions::default());
    assert!(!svg.contains("stop-color=\"#00ff00\""), "in the color of the inks: {svg}");
    assert_eq!((svg.matches("<stop ").count(), svg.matches("data-vc-midpoint=\"0.7\"").count()), (3, 1), "{svg}");
    let back = import(&svg).unwrap();
    let Paint::Gradient(read) = back.layers[0].children().unwrap()[0].appearance.fill_paint() else { panic!("a gradient") };
    assert_eq!(read.gradient.stops.len(), 2);
    assert!((read.gradient.stops[0].midpoint - 0.7).abs() < 1e-4, "{:?}", read.gradient.stops);
}

/// The curve gets the stops that it needs, not all those the canvas draws with, and an even mix gets none.
#[test]
fn a_gradient_from_a_spot_ink_has_few_stops() {
    let stops = |to: &str| export(&from_warm_ink(GradientKind::Linear, to, ColorMode::Rgb, 0.5), &ExportOptions::default()).matches("<stop ").count();
    let d = from_warm_ink(GradientKind::Linear, "Cool", ColorMode::Rgb, 0.5);
    let Paint::Gradient(g) = d.layers[0].children().unwrap()[0].appearance.fill_paint() else { panic!("a gradient") };
    let drawn = vectorcraft_doc::inks::shown_gradient(&d, &g.gradient).unwrap().stops.len();
    assert!((3..=drawn * 2 / 3).contains(&stops("Cool")), "{} stops, the canvas draws {drawn}", stops("Cool"));
    assert_eq!(stops("Plain"), 2);
    let ends = vec![GradientStop::new(0.0, ORANGE), GradientStop::new(1.0, GREEN)];
    let d = cmyk_page(GradientKind::Linear, ends, |_| ());
    let Paint::Gradient(g) = d.layers[0].children().unwrap()[0].appearance.fill_paint() else { panic!("a gradient") };
    let drawn = vectorcraft_doc::inks::ink_ramp(&d, &g.gradient).unwrap().stops.len();
    let in_inks = export(&d, &ExportOptions::default()).matches("<stop ").count();
    assert!((3..=drawn * 2 / 3).contains(&in_inks), "{in_inks} stops between two process colors, the inks' curve has {drawn}");
}

#[test]
fn midpoints_come_back() {
    let mut g = black_to_white();
    g.gradient.stops[0].midpoint = 0.25;
    let d = doc_with(|d| {
        vec![Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
            Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0),
        )]
    });
    let svg = export(&d, &ExportOptions::default());
    assert_eq!(svg.matches("<stop ").count(), 3, "the midpoint as a stop for other viewers: {svg}");
    assert!(svg.contains("offset=\"0.25\"") && svg.contains("data-vc-midpoint=\"0.25\""), "{svg}");
    let back = import(&svg).unwrap();
    let n = &back.layers[0].children().unwrap()[0];
    let Paint::Gradient(g) = n.appearance.fill_paint() else { panic!("{svg}") };
    assert_eq!(g.gradient.stops.len(), 2);
    assert!((g.gradient.stops[0].midpoint - 0.25).abs() < 1e-6);
    assert!((g.gradient.stops[1].midpoint - 0.5).abs() < 1e-6);

    // A mark that is not a number names no midpoint: its stop is read as an ordinary one.
    let marked = svg.replace("data-vc-midpoint=\"0.25\"", "data-vc-midpoint=\"NaN\"");
    let read = imported_gradients(&marked);
    assert_eq!(read.len(), 1, "{marked}");
    let stops: Vec<(f32, f32)> = read[0].stops.iter().map(|s| (s.offset, s.midpoint)).collect();
    assert_eq!(stops, [(0.0, 0.5), (0.25, 0.5), (1.0, 0.5)], "{marked}");
}

/// Between stops close together, a Smooth curve's stops would round to the same written offsets,
/// which viewers and our import drop, and the marks after them would count for the wrong stops.
#[test]
fn a_smooth_midpoint_between_close_stops_comes_back() {
    let stop = |offset: f32, color: Color, midpoint: f32| GradientStop { midpoint, ..GradientStop::new(offset, color) };
    // The second pair is one step of four decimals apart.
    for (a, b) in [(0.3, 0.302), (0.3, 0.3001)] {
        let mut g = black_to_white();
        g.gradient.stops = vec![stop(a, Color::BLACK, 0.87), stop(b, Color::WHITE, 0.5), stop(b, Color::BLACK, 0.5), stop(1.0, Color::WHITE, 0.5)];
        g.gradient.midpoints = vectorcraft_color::MidpointCurve::Smooth;
        let d = doc_with(|d| {
            vec![Node::path(
                d.alloc_id(),
                shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
                Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0),
            )]
        });
        let svg = export(&d, &ExportOptions::default());
        let read = imported_gradients(&svg);
        assert_eq!((read[0].midpoints, read[0].stops.len()), (vectorcraft_color::MidpointCurve::Smooth, 4), "{svg}");
        assert!((read[0].stops[0].midpoint - 0.87).abs() < 1e-6, "{b}: {:?}", read[0].stops);
    }
}

/// Between close stops with the midpoint near one of them, the offsets have as many decimals as the
/// steep end of the curve needs, so viewers show the curve there.
#[test]
fn a_steep_smooth_curve_keeps_its_colors() {
    let mut g = black_to_white();
    let first = GradientStop { midpoint: 0.99, ..GradientStop::new(0.3, Color::BLACK) };
    g.gradient.stops = vec![first, GradientStop::new(0.3001, Color::WHITE), GradientStop::new(1.0, Color::WHITE)];
    g.gradient.midpoints = vectorcraft_color::MidpointCurve::Smooth;
    let want = g.gradient.clone();
    let d = doc_with(|d| {
        vec![Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
            Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0),
        )]
    });
    let svg = export(&d, &ExportOptions::default());
    let read = imported_gradients(&svg);
    assert_eq!((read[0].midpoints, read[0].stops.len()), (want.midpoints, 3), "{svg}");
    assert!((read[0].stops[0].midpoint - 0.99).abs() < 1e-6);
    // With marks it does not read, the import shows what other viewers do.
    let plain = imported_gradients(&svg.replace("0.99 smooth", "0.99 later"));
    for t in [0.300_099, 0.300_099_5] {
        let (shown, own) = (plain[0].sample(t).0.to_rgb()[0], want.sample(t).0.to_rgb()[0]);
        assert!((shown - own).abs() < 0.015, "at {t}: {shown} is not {own}: {svg}");
    }
}

/// Between stops so close that a steep curve changes by most of its range within a few steps of
/// single precision, every step is written, and the midpoints and the stops come back.
#[test]
fn a_smooth_curve_steeper_than_offsets_can_hold_comes_back() {
    let stop = |offset: f32, color: Color, midpoint: f32| GradientStop { midpoint, ..GradientStop::new(offset, color) };
    let (black, white) = (Color::BLACK, Color::WHITE);
    let steep = stop(0.3, black, 0.99);
    let last = stop(1.0, white, 0.5);
    let cases = [
        ("plain", vec![steep.clone(), stop(0.300_01, white, 0.5), last.clone()]),
        ("a sharp step at the steep end", vec![steep.clone(), stop(0.300_01, white, 0.5), stop(0.300_01, black, 0.5), last]),
        ("closer", vec![stop(0.3, black, 0.99), stop(0.300_001, white, 0.5), stop(1.0, white, 0.5)]),
        ("closest", vec![stop(0.3, black, 0.8), stop(0.300_000_6, white, 0.5), stop(1.0, white, 0.5)]),
        ("steep on both sides of a stop", vec![steep, stop(0.300_01, white, 0.01), stop(0.300_02, black, 0.5)]),
    ];
    for (what, stops) in cases {
        let mut g = black_to_white();
        g.gradient.stops = stops;
        g.gradient.midpoints = vectorcraft_color::MidpointCurve::Smooth;
        let want = g.gradient.clone();
        let d = doc_with(|d| {
            vec![Node::path(
                d.alloc_id(),
                shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
                Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0),
            )]
        });
        let svg = export(&d, &ExportOptions::default());
        if what == "plain" {
            let grays: Vec<u8> = svg.split("stop-color=\"#").skip(1).map(|s| u8::from_str_radix(&s[..2], 16).expect("a hexadecimal color")).collect();
            assert!(grays.len() > 4 && grays.windows(2).all(|w| w[1].abs_diff(w[0]) < 64), "a jump in {grays:?}: {svg}");
        }
        let read = imported_gradients(&svg);
        assert_eq!((read[0].midpoints, read[0].stops.len()), (want.midpoints, want.stops.len()), "{what}: {svg}");
        for (got, own) in read[0].stops.iter().zip(&want.stops) {
            assert!((got.midpoint - own.midpoint).abs() < 1e-6, "{what}: {:?}", read[0].stops);
            assert!((got.offset - own.offset).abs() < 1e-8, "{what}: {:?}", read[0].stops);
            assert_eq!(got.color.to_rgb(), own.color.to_rgb(), "{what}: {:?}", read[0].stops);
        }
    }
}

/// Between two stops closer than a marked stop's place on a curve can be told, the marked stop stays
/// an ordinary one: here it is white halfway between two white and black stops, on no curve.
#[test]
fn a_marked_stop_between_stops_too_close_to_check_keeps_its_color() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
  <defs><linearGradient id="g"><stop offset="0.3" stop-color="#000"/>
    <stop offset="0.3000005" stop-color="#fff" data-vc-midpoint="0.8 smooth"/><stop offset="0.300001" stop-color="#fff"/></linearGradient></defs>
  <rect width="100" height="100" fill="url(#g)"/></svg>"##;
    let read = imported_gradients(svg);
    assert_eq!((read[0].midpoints, read[0].stops.len()), (vectorcraft_color::MidpointCurve::Straight, 3), "{:?}", read[0].stops);
    assert_eq!(read[0].stops[1].color.to_rgb(), Color::WHITE.to_rgb());
}

/// Objects that share a gradient in units of their boxes, which usvg copies for them, all get its
/// Smooth midpoint back.
#[test]
fn every_user_of_a_shared_gradient_gets_its_smooth_midpoint() {
    let (black, white) = (GradientStop { midpoint: 0.8, ..GradientStop::new(0.0, Color::BLACK) }, GradientStop::new(1.0, Color::WHITE));
    let curve: String = vectorcraft_color::MidpointCurve::Smooth
        .stops_between(&black, &white)
        .into_iter()
        .map(|(offset, v)| {
            let gray = (255.0 * v).round() as u8;
            format!("<stop offset=\"{offset:.6}\" stop-color=\"#{gray:02x}{gray:02x}{gray:02x}\" data-vc-midpoint=\"0.8 smooth\"/>")
        })
        .collect();
    let defs = format!(r##"<linearGradient id="g"><stop stop-color="#000"/>{curve}<stop offset="1" stop-color="#fff"/></linearGradient>"##);
    let users = [r##"<rect width="50" height="50" fill="url(#g)"/>"##, r##"<rect x="60" width="80" height="50" fill="url(#g)"/>"##];
    for count in [1, 2] {
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><defs>{defs}</defs>{}</svg>"#, users[..count].concat());
        let read: Vec<_> = imported_gradients(&svg).iter().map(|g| (g.midpoints, g.stops.len(), g.stops[0].midpoint)).collect();
        assert_eq!(read, vec![(vectorcraft_color::MidpointCurve::Smooth, 2, 0.8); count]);
    }
}

/// Runs with more Smooth midpoints between two swatches than one gradient draws Smooth keep their
/// curves in the slices of a stroke, whose colors are those on screen.
#[test]
fn a_repeating_gradient_along_a_stroke_keeps_its_smooth_midpoints() {
    let mut g = black_to_white();
    g.gradient.stops = (0..4u8)
        .map(|i| {
            let (name, color) = if i.is_multiple_of(2) { ("Coal", Color::BLACK) } else { ("Snow", Color::WHITE) };
            GradientStop { midpoint: 0.8, swatch: Some(name.into()), ..GradientStop::new(f32::from(i) / 3.0, color) }
        })
        .collect();
    (g.gradient.midpoints, g.gradient.spread) = (vectorcraft_color::MidpointCurve::Smooth, vectorcraft_color::GradientSpread::Repeat);
    g.gradient.repeats = 100;
    let mut look = Appearance::basic(Paint::None, Paint::Gradient(Box::new(g)), 8.0);
    look.stroke_mut().unwrap().gradient_mode = vectorcraft_doc::StrokeGradientMode::Along;
    let d = doc_with(|d| vec![Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 120.0, 120.0)), look)]);
    let svg = export(&d, &ExportOptions::default());
    // Each of the 300 spans has one stop beside its two ends when it is Straight.
    let stops = svg.matches("<stop ").count();
    assert!(stops > 1500, "{stops}");
}

/// A Smooth midpoint is written as the stops along its curve, for other viewers, and reads back as
/// one editable midpoint on the same curve. Another viewer's edit that leaves a mark this version
/// does not have reads every stop as an ordinary one.
#[test]
fn smooth_midpoints_come_back() {
    let mut g = black_to_white();
    g.gradient.stops[0].midpoint = 0.8;
    g.gradient.midpoints = vectorcraft_color::MidpointCurve::Smooth;
    let want = g.gradient.clone();
    let d = doc_with(|d| {
        vec![Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
            Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0),
        )]
    });
    let svg = export(&d, &ExportOptions::default());
    let written = svg.matches("<stop ").count();
    assert!(written > 6 && svg.matches("data-vc-midpoint=\"0.8 smooth\"").count() == written - 2, "{svg}");
    let read = imported_gradients(&svg);
    assert_eq!((read[0].midpoints, read[0].stops.len()), (want.midpoints, 2), "{svg}");
    assert!((read[0].stops[0].midpoint - 0.8).abs() < 1e-6);
    let plain = imported_gradients(&svg.replace("0.8 smooth", "0.8 later"));
    assert_eq!((plain[0].midpoints, plain[0].stops.len()), (vectorcraft_color::MidpointCurve::Straight, written));
    let (shown, own) = (plain[0].sample(0.5).0.to_rgb()[0], want.sample(0.5).0.to_rgb()[0]);
    assert!((shown - own).abs() < 0.01 && (own - 0.1161).abs() < 0.002, "{shown} is not {own}");
    // One stop with such a mark leaves the others without a whole curve: they stay ordinary too.
    let one = imported_gradients(&svg.replacen("0.8 smooth", "0.8 later", 1));
    assert_eq!((one[0].midpoints, one[0].stops.len()), (vectorcraft_color::MidpointCurve::Straight, written));
    let (shown, own) = (one[0].sample(0.9).0.to_rgb()[0], want.sample(0.9).0.to_rgb()[0]);
    assert!((shown - own).abs() < 0.01 && (own - 0.72).abs() < 0.01, "{shown} is not {own}");
    // A stop an editor adds on the curve splits its marks in two groups. The one after it no longer
    // follows the midpoint's curve between the stops around it, so it stays as stops.
    let place = |line: &str| line.split("offset=\"").nth(1).and_then(|l| l.split('"').next()).and_then(|v| v.parse::<f32>().ok());
    let mut lines: Vec<&str> = svg.lines().collect();
    let after = lines.iter().position(|l| place(l).is_some_and(|o| o > 0.4512)).expect("a stop past 0.4512");
    lines.insert(after, "<stop offset=\"0.4512\" stop-color=\"#161616\"/>");
    let split = imported_gradients(&lines.join("\n"));
    assert!(split[0].stops.len() > 4, "the stops after the added one: {:?}", split[0].stops);
    for t in [0.3, 0.4, 0.6, 0.75, 0.9] {
        let (shown, own) = (split[0].sample(t).0.to_rgb()[0], want.sample(t).0.to_rgb()[0]);
        assert!((shown - own).abs() < 0.01, "at {t}: {shown} is not {own}");
    }
    // Without the stops on either side of the midpoint's own, the file shows two straight mixes.
    let few: Vec<&str> = svg.lines().filter(|l| !l.contains("0.8 smooth") || l.contains("offset=\"0.8\"")).collect();
    let few = imported_gradients(&few.join("\n"));
    assert_eq!((few[0].midpoints, few[0].stops.len()), (vectorcraft_color::MidpointCurve::Straight, 3));
    let shown = few[0].sample(0.5).0.to_rgb()[0];
    assert!((shown - 0.3137).abs() < 0.01, "{shown}");
}

/// Beside a Smooth midpoint, the stop of a Straight one an edited file has stays a stop: folded, it
/// would take the gradient's Smooth curve.
#[test]
fn a_straight_midpoint_beside_a_smooth_one_keeps_its_look() {
    let (white, black) = (GradientStop { midpoint: 0.8, ..GradientStop::new(0.5, Color::WHITE) }, GradientStop::new(1.0, Color::BLACK));
    let curve: String = vectorcraft_color::MidpointCurve::Smooth
        .stops_between(&white, &black)
        .into_iter()
        .map(|(offset, v)| {
            let gray = (255.0 * (1.0 - v)).round() as u8;
            format!("<stop offset=\"{offset:.6}\" stop-color=\"#{gray:02x}{gray:02x}{gray:02x}\" data-vc-midpoint=\"0.8 smooth\"/>")
        })
        .collect();
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
  <defs><linearGradient id="g"><stop stop-color="#000"/><stop offset="0.4" stop-color="#808080" data-vc-midpoint="0.8"/>
    <stop offset="0.5" stop-color="#fff"/>{curve}<stop offset="1" stop-color="#000"/></linearGradient></defs>
  <rect width="100" height="100" fill="url(#g)"/></svg>"##
    );
    let read = imported_gradients(&svg);
    assert_eq!(read.len(), 1);
    let stops: Vec<(f32, f32)> = read[0].stops.iter().map(|s| (s.offset, s.midpoint)).collect();
    assert_eq!(stops, [(0.0, 0.5), (0.4, 0.5), (0.5, 0.8), (1.0, 0.5)]);
    assert_eq!(read[0].midpoints, vectorcraft_color::MidpointCurve::Smooth);
}
/// The gradient fills of every path `svg` imports to, in order.
fn imported_gradients(svg: &str) -> Vec<Gradient> {
    fn walk(n: &Node, out: &mut Vec<Gradient>) {
        if let Paint::Gradient(g) = n.appearance.fill_paint() {
            out.push(g.gradient.clone());
        }
        for c in n.children().into_iter().flatten() {
            walk(c, out);
        }
    }
    let d = import(svg).unwrap();
    let mut out = vec![];
    for l in &d.layers {
        walk(l, &mut out);
    }
    out
}

/// A file with a gradient, pattern or filter that links into a circle of links it isn't part of opens,
/// with the stops and content the links lead to.
#[test]
fn links_into_a_circle_of_links_end() {
    let circle = |tag: &str, attrs: &str, content: &str| {
        format!("<{tag} id='a' href='#b'/><{tag} id='b' href='#c' {attrs}>{content}</{tag}><{tag} id='c' href='#b'/>")
    };
    let svg = |defs: &str, paint: &str| {
        format!("<svg xmlns='http://www.w3.org/2000/svg' width='20' height='20'>{defs}<rect width='10' height='10' {paint}/></svg>")
    };
    // None of them has a `gradientUnits`, which is looked for along the whole circle.
    for tag in ["linearGradient", "radialGradient"] {
        let stops = "<stop stop-color='#f00'/><stop offset='1' stop-color='#00f'/>";
        for id in ["a", "b", "c"] {
            let read = imported_gradients(&svg(&circle(tag, "", stops), &format!("fill='url(#{id})'")));
            assert_eq!(read.len(), 1, "{tag} {id}");
            let offsets: Vec<f32> = read[0].stops.iter().map(|s| s.offset).collect();
            assert_eq!(offsets, [0.0, 1.0], "{tag} {id}");
        }
    }
    let fill = |svg: &str| {
        let d = import(svg).unwrap();
        d.layers[0].children().unwrap()[0].appearance.fill_paint().clone()
    };
    let tile = circle("pattern", "width='5' height='5' patternUnits='userSpaceOnUse'", "<rect width='2' height='2' fill='#0f0'/>");
    let pattern = fill(&svg(&tile, "fill='url(#a)'"));
    assert!(matches!(pattern, Paint::Pattern { .. }), "{pattern:?}");
    let blur = circle("filter", "", "<feGaussianBlur stdDeviation='2'/>");
    let d = import(&svg(&blur, "fill='#0f0' filter='url(#a)'")).unwrap();
    assert_eq!(d.layers[0].children().unwrap().len(), 1);
}

/// A circle of links that only an element import doesn't read links into keeps its links: `b` takes
/// its spread from `c`, and `c` its stops from `b`, which has its id written twice.
#[test]
fn circles_nothing_read_links_into_keep_their_links() {
    for holder in ["foreignObject", "text", "use"] {
        for id in ["b", "c"] {
            let svg = format!(
                "<svg xmlns='http://www.w3.org/2000/svg' width='20' height='20'><defs>\
                 <{holder}><linearGradient id='a' href='#b'/></{holder}>\
                 <linearGradient id='b' xml:id='b' href='#c'><stop stop-color='#f00'/><stop offset='1' stop-color='#00f'/></linearGradient>\
                 <linearGradient id='c' href='#b' spreadMethod='reflect'/></defs><rect width='10' height='10' fill='url(#{id})'/></svg>"
            );
            let read = imported_gradients(&svg);
            assert_eq!(read.len(), 1, "{holder} {id}");
            assert_eq!((read[0].stops.len(), read[0].spread), (2, GradientSpread::Reflect), "{holder} {id}");
        }
    }
}

/// An id given twice refers to the last element that has it. The link of the first `x` closes no
/// circle, so `y` keeps its own, and takes its stops and spread from `q` through the second `x`.
#[test]
fn links_to_an_id_given_twice_lead_to_the_last() {
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='20' height='20'><defs><linearGradient id='x' href='#y'/>\
               <linearGradient id='x' href='#q'/><linearGradient id='y' href='#x'/><linearGradient id='q' spreadMethod='reflect'>\
               <stop stop-color='#f00'/><stop offset='1' stop-color='#00f'/></linearGradient></defs><rect width='10' height='10' fill='url(#y)'/></svg>";
    let read = imported_gradients(svg);
    assert_eq!(read.len(), 1);
    assert_eq!((read[0].stops.len(), read[0].spread), (2, GradientSpread::Reflect));
}

/// A pattern on a circle of links that `a` links into: `b` has the tile and takes its size from `c`, also
/// once the link between them is left out.
#[test]
fn a_pattern_on_an_opened_circle_keeps_the_size_it_takes_from_the_others() {
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='20' height='20'><defs><pattern id='a' href='#b'/>\
               <pattern id='b' href='#c'><rect width='2' height='2' fill='#0f0'/></pattern>\
               <pattern id='c' href='#b' width='5' height='5' patternUnits='userSpaceOnUse'/></defs>\
               <rect width='10' height='10' fill='url(#a)'/><rect width='10' height='10' fill='url(#b)'/></svg>";
    let d = import(svg).unwrap();
    let paints: Vec<_> = d.layers[0].children().unwrap().iter().map(|n| n.appearance.fill_paint().clone()).collect();
    assert!(matches!(paints[..], [Paint::Pattern { .. }, Paint::Pattern { .. }]), "{paints:?}");
}

/// A circle of links stays while nothing drawn leads into it, so a rule that selects by the link still
/// matches, also when another circle in the file is opened.
#[test]
fn a_circle_nothing_drawn_leads_into_keeps_its_links() {
    let gradient = |defs: &str| {
        let svg = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='20' height='20'><style>linearGradient[href='#c'] &gt; stop {{ stop-color: #f00 }}</style>\
             <defs>{defs}<linearGradient id='b' href='#c'><stop/><stop offset='1'/></linearGradient><linearGradient id='c' href='#b'/></defs>\
             <rect width='10' height='10' fill='url(#b)'/><rect width='5' height='5' fill='url(#t)'/></svg>"
        );
        imported_gradients(&svg)
    };
    let nothing_leads = gradient("");
    assert_eq!(nothing_leads.len(), 1);
    assert_eq!(nothing_leads[0].stops[0].color, Color::rgb8(255, 0, 0));
    let leads = "<linearGradient id='a' href='#b'/>";
    assert_eq!(gradient(leads), nothing_leads);
    let drawn = "<pattern id='t' href='#u'/><pattern id='u' href='#v' width='2' height='2' patternUnits='userSpaceOnUse'>\
                 <rect width='1' height='1'/></pattern><pattern id='v' href='#u'/>";
    assert_eq!(gradient(&format!("{leads}{drawn}")), nothing_leads);
}

/// Whether or not a later element with the id that a gradient has ends the links to that id, `a` takes
/// its stops from `y` and its spread from `z`. What stands for a `<text>` when usvg reads the file has its id, but not those
/// inside it. An object with an empty `id` in another namespace before its `xml:id` gets another id.
/// Without the id the gradients link in a circle that `a` links into: the link of `y`, which has the
/// stops, is left out, and the spread is written on `y`.
#[test]
fn a_gradient_keeps_its_spread_whether_or_not_a_later_element_ends_the_links() {
    for last in [
        "<rect xml:id='x'/>",
        "<circle xml:id='x' r='1'/>",
        "<text id='x'>t</text>",
        "<use id='x'/>",
        "<text><tspan id='x'>t</tspan></text>",
        "<circle q:id='' xml:id='x' r='1' xmlns:q='urn:test'/>",
    ] {
        let svg = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='20' height='20'><defs><linearGradient id='a' href='#y'/><linearGradient id='x' href='#y'/>\
             <linearGradient id='y' href='#z'><stop stop-color='#f00'/><stop offset='1' stop-color='#00f'/></linearGradient>\
             <linearGradient id='z' href='#x' spreadMethod='reflect'/>{last}</defs><rect width='10' height='10' fill='url(#a)'/></svg>"
        );
        let read = imported_gradients(&svg);
        assert_eq!(read.len(), 1, "{last}");
        assert_eq!((read[0].stops.len(), read[0].spread), (2, GradientSpread::Reflect), "{last}");
    }
}

/// SVG 1.1 §11.7.1 (https://www.w3.org/TR/SVG11/painting.html#ColorInterpolationProperty):
/// `color-interpolation="linearRGB"` mixes a gradient's stops in linear light (#5878).
#[test]
fn linear_rgb_gradients_mix_in_linear_light() {
    let svg = |interp: &str| {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200">
  <defs><linearGradient id="g" color-interpolation="{interp}"><stop stop-color="black"/><stop offset="1" stop-color="white"/></linearGradient></defs>
  <rect width="200" height="200" fill="url(#g)"/></svg>"#
        )
    };
    let mid = |g: &Gradient| g.sample(0.5).0.to_rgb()[0] * 255.0;
    let linear = imported_gradients(&svg("linearRGB"));
    assert_eq!(linear.len(), 1);
    assert!(linear[0].stops.len() > 2);
    // A balanced linear-light mix of black and white encodes to about 188/255.
    assert!((mid(&linear[0]) - 188.0).abs() < 1.0, "{}", mid(&linear[0]));
    let srgb = imported_gradients(&svg("sRGB"));
    assert_eq!(srgb[0].stops.len(), 2);
    assert!((mid(&srgb[0]) - 127.5).abs() < 1.0, "{}", mid(&srgb[0]));
}

/// A stop marked as a midpoint is one of the stops a linearRGB gradient mixes between: black to
/// #808080 in linear light shows about 92/255 halfway.
#[test]
fn linear_rgb_gradients_mix_between_their_midpoint_stops() {
    for mark in ["0.502", "0.502 smooth"] {
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200">
  <defs><linearGradient id="g" color-interpolation="linearRGB"><stop stop-color="black"/>
    <stop offset="0.502" stop-color="#808080" data-vc-midpoint="{mark}"/><stop offset="1" stop-color="white"/></linearGradient></defs>
  <rect width="200" height="200" fill="url(#g)"/></svg>"##
        );
        let read = imported_gradients(&svg);
        assert_eq!(read.len(), 1, "{mark}");
        let shown = read[0].sample(0.251).0.to_rgb()[0];
        assert!((shown - 0.362).abs() < 0.005, "{mark}: {shown}");
        assert!(read[0].stops.iter().all(|s| s.midpoint == 0.5), "{mark}: every midpoint is a stop: {:?}", read[0].stops);
        assert!(read[0].stops.len() > 3, "{mark}: {} stops", read[0].stops.len());
    }
}

/// The property inherits and cascades; a gradient several objects share (which usvg copies) is
/// mixed in linear light on every one of them, and one asking for sRGB with the same stops isn't.
#[test]
fn linear_rgb_inherits_cascades_and_holds_for_every_user() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="100">
  <style>.lin { color-interpolation: linearRGB }</style>
  <defs style="color-interpolation: linearRGB">
    <linearGradient id="a"><stop stop-color="black"/><stop offset="1" stop-color="white"/></linearGradient>
    <linearGradient id="b" color-interpolation="sRGB"><stop stop-color="red"/><stop offset="1" stop-color="blue"/></linearGradient>
  </defs>
  <linearGradient id="c" class="lin"><stop stop-color="red"/><stop offset="1" stop-color="lime"/></linearGradient>
  <rect width="50" height="50" fill="url(#a)"/><rect x="60" width="80" height="50" fill="url(#a)"/>
  <rect x="150" width="80" height="50" fill="url(#a)"/><rect x="240" width="50" height="50" fill="url(#b)"/>
  <rect x="300" width="50" height="50" fill="url(#c)"/></svg>"#;
    let counts: Vec<usize> = imported_gradients(svg).iter().map(|g| g.stops.len()).collect();
    assert_eq!(counts.len(), 5);
    assert!(counts[..3].iter().all(|&n| n > 2), "{counts:?}");
    assert_eq!(counts[3], 2, "{counts:?}");
    assert!(counts[4] > 2, "{counts:?}");
}

/// Two viewports of one width and another height, and two of another width.
const VIEWPORTS: [[(u32, u32); 2]; 2] = [[(200, 100), (200, 200)], [(200, 100), (400, 100)]];

/// The gradients of the fill and the stroke of a rectangle in each of the two `viewports`, painted with a
/// gradient of the kind `tag` that has percentages of the viewport, the attributes `attrs` and `stops`.
fn in_viewports(viewports: [(u32, u32); 2], tag: &str, attrs: &str, stops: &str) -> Vec<Gradient> {
    let shown = viewports.map(|(w, h)| {
        format!(r##"<svg width="{w}" height="{h}"><rect width="{w}" height="{h}" fill="url(#g)" stroke="url(#g)" stroke-width="4"/></svg>"##)
    });
    let gradient = format!(r#"<{tag} id="g" gradientUnits="userSpaceOnUse" y1="50%" y2="50%" {attrs}>{stops}</{tag}>"#);
    let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="200"><defs>{gradient}</defs>{}</svg>"#, shown.concat());
    let mut found = vec![];
    import(&svg).unwrap().walk(|n| {
        for paint in [n.appearance.fill_paint(), n.appearance.stroke_paint()] {
            if let Paint::Gradient(g) = paint {
                found.push(g.gradient);
            }
        }
    });
    found
}

/// A gradient with percentages of the viewport mixes in linear light in each viewport it is used in, also
/// where its lengths are others.
#[test]
fn a_linear_rgb_gradient_mixes_in_linear_light_in_every_viewport() {
    let stops = r#"<stop stop-color="black"/><stop offset="1" stop-color="white"/>"#;
    for viewports in VIEWPORTS {
        for tag in ["linearGradient", "radialGradient"] {
            let read = in_viewports(viewports, tag, r#"color-interpolation="linearRGB""#, stops);
            let middles: Vec<f32> = read.iter().map(|g| g.sample(0.5).0.to_rgb()[0] * 255.0).collect();
            assert_eq!(middles.len(), 4, "{tag} {viewports:?}");
            assert!(middles.iter().all(|m| (m - 188.0).abs() < 1.0), "{tag} {viewports:?}: {middles:?}");
        }
    }
}

/// A moved midpoint comes back in each viewport its gradient is used in.
#[test]
fn a_midpoint_comes_back_in_every_viewport() {
    let stops =
        r##"<stop stop-color="#000"/><stop offset="0.25" stop-color="#808080" data-vc-midpoint="0.25"/><stop offset="1" stop-color="#fff"/>"##;
    for viewports in VIEWPORTS {
        for tag in ["linearGradient", "radialGradient"] {
            let read = in_viewports(viewports, tag, "", stops);
            let read: Vec<Vec<_>> = read.iter().map(|g| g.stops.iter().map(|s| (s.offset, s.midpoint)).collect()).collect();
            assert_eq!(read, vec![vec![(0.0, 0.25), (1.0, 0.5)]; 4], "{tag} {viewports:?}");
        }
    }
}

/// A gradient mixes as its own element says, also where usvg gives it another id, and where another
/// gradient has its stops or its id.
#[test]
fn each_gradient_mixes_as_its_own_element_says() {
    const LINEAR: &str = r#"color-interpolation="linearRGB""#;
    const LIME: &str = r#"<stop offset="1" stop-color="lime"/>"#;
    let gradient = |id: &str, attrs: &str| format!(r#"<linearGradient id="{id}" {attrs}><stop stop-color="red"/>{LIME}</linearGradient>"#);
    // `b` has the stops of `a`.
    let linked = |attrs: &str| format!(r##"<linearGradient id="b" href="#a" gradientUnits="userSpaceOnUse" {LINEAR} {attrs}/>"##);
    let rect = |id: &str| format!(r##"<rect width="20" height="20" fill="url(#{id})"/>"##);
    let image = |body: &str| {
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20">{body}</svg>"#);
        format!(r#"<image width="20" height="20" href="data:image/svg+xml;base64,{}"/>"#, base64_encode(svg.as_bytes()))
    };
    // usvg makes the paint of a `<use>` first, and no object in its tree has that one.
    let shown = |id: &str| {
        format!(r##"<defs><svg id="s"><rect width="20" height="20"/></svg></defs><use href="#s" width="20" height="20" fill="url(#{id})"/>"##)
    };
    let used = |attrs: &str, stops: &str| {
        format!(r#"<linearGradient id="g" gradientUnits="userSpaceOnUse" {LINEAR} {attrs}>{stops}{LIME}</linearGradient>{}"#, shown("g"))
    };
    let used_red = used("", r#"<stop stop-color="red"/>"#);
    let unused = |stops: &str| format!(r#"<linearGradient id="unused"><stop stop-color="red"/>{stops}</linearGradient>"#);
    let (a, b) = (rect("a"), rect("b"));
    // `art` in two viewports.
    let twice = |art: &str| format!(r#"<svg width="100" height="20">{art}</svg><svg width="200" height="20">{art}</svg>"#);
    let both = twice(&b);
    let boxed = gradient("a", "");
    let moved_b = r##"<rect x="30" width="20" height="20" fill="url(#b)"/>"##;
    let pixels = gradient("a", r#"gradientUnits="userSpaceOnUse" x2="100""#);
    let centered = gradient("a", r#"gradientUnits="userSpaceOnUse" x2="50" transform-origin="center""#);
    let through_radial = format!(r##"<radialGradient id="m" href="#a"/><linearGradient id="b" href="#m" gradientUnits="userSpaceOnUse" {LINEAR}/>"##);
    let context = r##"<defs><g id="t"><rect width="20" height="20" fill="context-fill"/></g></defs><use href="#t" fill="url(#b)"/>"##;
    let (plain, light) = (gradient("g", "") + &rect("g"), gradient("g", LINEAR) + &rect("g"));
    let document = |body: &str| format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200">{body}</svg>"#);
    // Halfway from red to lime, linear light has more of both.
    let is_light = |g: &Gradient| g.sample(0.5).0.to_rgb()[0] > 0.6;
    for (body, want) in [
        (used_red.clone(), vec![true]),
        // The other gradient has one more color, another offset or another opacity.
        (used_red.clone() + &unused(&format!(r#"<stop offset="0.5" stop-color="blue"/>{LIME}"#)), vec![true]),
        (used_red.clone() + &unused(r#"<stop offset="75%" stop-color="lime"/>"#), vec![true]),
        (used_red.clone() + &unused(r#"<stop offset="1" stop-color="lime" stop-opacity="50%"/>"#), vec![true]),
        (format!(r#"<g stop-color="red">{}</g>"#, used(r#"stop-color="inherit""#, r#"<stop stop-color="inherit"/>"#)), vec![true]),
        (used(r#"stop-opacity="73.2%""#, r##"<stop stop-color="#ff000080" stop-opacity="inherit"/>"##), vec![true]),
        (used("", r#"<stop style="stop-color:currentColor" color="red"/>"#), vec![true]),
        (
            "<style>stop{color:red!important}</style>".to_string() + &used("", r#"<stop style="stop-color:currentColor;color:blue!important"/>"#),
            vec![true],
        ),
        // usvg leaves out the blue stop, and moves the second red one a little.
        (used("", r#"<stop stop-color="red"/><stop stop-color="blue"/><stop stop-color="red"/>"#), vec![true]),
        // usvg moves the third stop up to the second, and the second one down a little.
        (used("", r#"<stop stop-color="red"/><stop offset="0.9" stop-color="lime"/><stop offset="0.65" stop-color="lime"/>"#), vec![true]),
        (boxed.clone() + &linked("") + &a + &a + &both, vec![false, false, true, true]),
        // In the second viewport `b` has the lengths of `a`.
        (pixels.clone() + &linked(r#"x2="50%""#) + &a + &both, vec![false, true, true]),
        // The gradients of the first two objects look the same, and the first one has a made-up id.
        (gradient("a", LINEAR) + r##"<linearGradient id="b" href="#a"/>"## + &b + &a + moved_b, vec![false, true, false]),
        // The gradient of the first object could be one of `b` too, by its lengths and transform.
        (boxed.clone() + &linked("") + r##"<rect width="1" height="1" fill="url(#a)"/>"## + &a + &b, vec![false, false, true]),
        (boxed + &linked("") + &shown("a") + &b, vec![false, true]),
        (pixels.clone() + &linked("") + &shown("b"), vec![true]),
        (pixels.clone() + &through_radial + &a + &both, vec![false, true, true]),
        // usvg makes another one of the same length for the second viewport, or for an object in a `<use>`.
        (centered + &linked("") + &twice(&format!("{a}{b}")), vec![false, true, false, true]),
        (pixels.clone() + &linked(r#"x2="50" transform-origin="center""#) + &both, vec![true, true]),
        (pixels + &linked(r#"x2="50""#) + &a + context, vec![false, true]),
        // An SVG image has gradients of its own.
        (light.clone() + &image(&plain), vec![true, false]),
        (plain.clone() + &image(&light), vec![false, true]),
        (used_red + &image(&plain), vec![true, false]),
    ] {
        let mixed: Vec<bool> = imported_gradients(&document(&body)).iter().map(is_light).collect();
        assert_eq!(mixed, want, "{body}");
    }
    // So does the image in each copy of a pattern, which usvg fits to the box of each object.
    let pattern = format!(r#"<pattern id="p" width="1" height="1">{}</pattern>"#, image(&light));
    let d = import(&document(&(pattern + &rect("p") + &rect("p")))).unwrap();
    let mut mixed = vec![];
    for art in d.patterns.iter().flat_map(|p| &p.art) {
        art.walk(&mut |n: &Node| {
            if let Paint::Gradient(g) = n.appearance.fill_paint() {
                mixed.push(is_light(&g.gradient));
            }
        });
    }
    assert_eq!(mixed, [true, true]);
}

/// The fill of the first object `body` imports to.
fn first_fill(body: &str) -> Paint {
    let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="200" height="200">{body}</svg>"#);
    import(&svg).unwrap().layers[0].children().unwrap()[0].appearance.fill_paint().clone()
}

/// A gradient takes over the `gradientTransform` of the one it links to, along any number of links,
/// unless it has one of its own (SVG 1.1 §13.2.2, https://www.w3.org/TR/SVG11/pservers.html).
#[test]
fn a_linked_gradient_takes_the_transform_over() {
    const STOPS: &str = r##"<stop stop-color="#ff0"/><stop offset="1" stop-color="#00f"/>"##;
    const LINE: &str = r#"gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="0" y2="100""#;
    const DOWN: &str = r#"gradientTransform="translate(0 100)""#;
    let fill = |defs: &str| first_fill(&format!(r#"<defs>{defs}</defs><rect width="200" height="200" fill="url(#b)"/>"#));
    let b = |attrs: &str| fill(&format!(r#"<linearGradient id="b" {LINE} {attrs}>{STOPS}</linearGradient>"#));
    let (moved, unmoved) = (b(DOWN), b(""));
    assert_ne!(moved, unmoved);
    // `a` with attributes `attrs`, then `rest`.
    let linked = |attrs: &str, rest: &str| fill(&format!(r#"<linearGradient id="a" {LINE} {attrs}>{STOPS}</linearGradient>{rest}"#));
    for rest in [
        r##"<linearGradient id="b" href="#a"/>"##,
        r##"<linearGradient id="b" xlink:href="#a"/>"##,
        r##"<linearGradient id="b" xlink:href="#none" href="#a"/>"##,
        r##"<linearGradient id="b" href="#m"/><linearGradient id="m" xlink:href="#n"/><linearGradient id="n" href="#a"/>"##,
        // Browsers read these as no transform of its own.
        r##"<linearGradient id="b" href="#a" gradientTransform=""/>"##,
        r##"<linearGradient id="b" href="#a" gradientTransform="none"/>"##,
        r##"<linearGradient id="b" href="#a" gradientTransform="translate(5"/>"##,
    ] {
        assert_eq!(linked(DOWN, rest), moved, "{rest}");
    }
    // Of two elements with one id, the transform comes from the one the stops come from.
    let twice = format!(r##"<linearGradient id="a" gradientTransform="scale(3)"/><linearGradient id="a" {LINE} {DOWN}>{STOPS}</linearGradient>"##);
    assert_eq!(fill(&format!(r##"{twice}<linearGradient id="b" href="#a"/>"##)), moved);
    // An element usvg doesn't read isn't linked to.
    for unread in [
        r#"<x:note xmlns:x="urn:x" id="a"/>"#,
        r#"<metadata id="a"/>"#,
        r#"<metadata><linearGradient id="a" gradientTransform="scale(3)"/></metadata>"#,
        r#"<foreignObject><g><linearGradient id="a" gradientTransform="scale(3)"/></g></foreignObject>"#,
        r#"<linearGradient xmlns:x="urn:x" x:id="a" gradientTransform="scale(3)"/>"#,
    ] {
        assert_eq!(linked(DOWN, &format!(r##"<linearGradient id="b" href="#a"/>{unread}"##)), moved, "{unread}");
    }
    // Nor are attributes in other applications' namespaces its own.
    let other = r##"<linearGradient xmlns:x="urn:x" id="b" href="#a" x:gradientTransform="scale(3)" x:href="#none"/>"##;
    assert_eq!(linked(DOWN, other), moved);
    let other = format!(r##"<linearGradient xmlns:x="urn:x" id="b" x:href="#a" {LINE}>{STOPS}</linearGradient>"##);
    assert_eq!(linked(DOWN, &other), unmoved);
    // Style rules match what they match in the file, where `b` has no transform: also in CDATA after
    // a line break, and in a file with many rules and elements.
    let rule = "linearGradient[gradientTransform] stop{stop-color:red}";
    let many = format!("<style>{rule}{}</style>{}", "circle[missing]{fill:red}".repeat(1001), "<g/>".repeat(1000));
    for rules in [format!("<style>{rule}</style>"), format!("<style>\n<![CDATA[{rule}]]></style>"), many] {
        let own_stops = linked(DOWN, &format!(r##"{rules}<linearGradient id="b" href="#a">{STOPS}</linearGradient>"##));
        assert!(own_stops == moved, "{}", &rules[..80]);
        let red = linked(DOWN, &format!(r##"{rules}<linearGradient id="b" href="#a"/>"##));
        assert!(red != moved, "`a` has one: {}", &rules[..80]);
    }
    // Only attribute selectors are changed, not the same word elsewhere in a sheet.
    let word = first_fill(&format!(
        r##"<style>linearGradient[gradientTransform]{{color:red}} rect{{fill:url(#gradientTransform)}}</style><linearGradient id="a" {DOWN} {LINE}>{STOPS}</linearGradient><linearGradient id="gradientTransform" href="#a"/><rect width="200" height="200"/>"##
    ));
    assert_eq!(word, moved);
    // A file that has an attribute of the name the selectors get opens too.
    let taken = first_fill(&format!(
        r##"<style>linearGradient[gradientTransform]{{color:red}}</style><linearGradient id="a" {DOWN} vectorcraft-gradientTransform="keep" {LINE}>{STOPS}</linearGradient><linearGradient id="b" href="#a"/><rect width="200" height="200" fill="url(#b)"/>"##
    ));
    assert_eq!(taken, moved);
    // The value a rule asks for is the one in the file.
    let rule = r#"<style>linearGradient[gradientTransform="translate(0 100)"] stop{stop-color:red}</style>"#;
    assert_ne!(linked(DOWN, &format!(r##"{rule}<linearGradient id="b" href="#a"/>"##)), moved);
    // Links in a circle.
    assert_eq!(linked(&format!(r##"href="#b" {DOWN}"##), r##"<linearGradient id="b" href="#a"/>"##), moved);
    assert_eq!(linked(r##"href="#b""##, r##"<linearGradient id="b" href="#a"/>"##), unmoved);
    // Its own transform wins, the identity too, and so does the nearest one along the links.
    let (own, identity) = (r#"gradientTransform="translate(0 30)""#, r#"gradientTransform="matrix(1 0 0 1 0 0)""#);
    assert_eq!(linked(DOWN, &format!(r##"<linearGradient id="b" href="#a" {own}/>"##)), b(own));
    assert_eq!(linked(DOWN, &format!(r##"<linearGradient id="b" href="#a" {identity}/>"##)), unmoved);
    assert_eq!(linked(DOWN, &format!(r##"<linearGradient id="m" href="#a" {own}/><linearGradient id="b" href="#m"/>"##)), b(own));
    // Nothing to take over: a link to another file, to nothing or to a pattern.
    for href in ["other.svg#a", "#none", "#p"] {
        let rest = format!(r#"<pattern id="p" patternTransform="scale(3)"/><linearGradient id="b" href="{href}" {LINE}>{STOPS}</linearGradient>"#);
        assert_eq!(linked(DOWN, &rest), unmoved, "{href}");
    }
    // Radial gradients, and between a linear and a radial one, either way.
    let circle = r#"gradientUnits="userSpaceOnUse" cx="50" cy="50" r="50""#;
    let radial = |attrs: &str| fill(&format!(r#"<radialGradient id="b" {circle} {attrs}>{STOPS}</radialGradient>"#));
    assert_eq!(linked(DOWN, &format!(r##"<radialGradient id="b" href="#a" {circle}/>"##)), radial(DOWN));
    for own in ["", r#"gradientTransform="""#, r#"gradientTransform="translate(5""#] {
        let rest = format!(r##"<radialGradient id="a" {circle} {DOWN}>{STOPS}</radialGradient><radialGradient id="b" href="#a" {own}/>"##);
        assert_eq!(fill(&rest), radial(DOWN), "{own}");
    }
    let line = format!(r##"<radialGradient id="a" {circle} {DOWN}>{STOPS}</radialGradient><linearGradient id="b" href="#a" {LINE}/>"##);
    assert_eq!(fill(&line), moved);
}

/// A pattern takes over the `patternTransform` of the one it links to (SVG 1.1 §13.3).
#[test]
fn a_linked_pattern_takes_the_transform_over() {
    const TILE: &str = r#"patternUnits="userSpaceOnUse" width="10" height="10""#;
    const DOT: &str = r#"<rect width="5" height="5"/>"#;
    let fill = |defs: &str| first_fill(&format!(r#"<defs>{defs}</defs><rect width="200" height="200" fill="url(#b)"/>"#));
    let expected = fill(&format!(r#"<pattern id="b" {TILE} patternTransform="rotate(30) scale(2)">{DOT}</pattern>"#));
    assert!(matches!(expected, Paint::Pattern { .. }), "{expected:?}");
    for own in ["", r#"patternTransform="""#, r#"patternTransform="translate(5""#, r#"xmlns:x="urn:x" x:patternTransform="scale(3)""#] {
        let linked = format!(r##"<pattern id="a" {TILE} patternTransform="rotate(30) scale(2)">{DOT}</pattern><pattern id="b" href="#a" {own}/>"##);
        assert_eq!(fill(&linked), expected, "{own}");
    }
    // Type in a pattern takes the style rules that match it in the file.
    let text = |own: &str| {
        let d = import(&format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200"><style>pattern[patternTransform] text{{fill:red}}</style><pattern id="a" {TILE} patternTransform="scale(2)">{DOT}</pattern><pattern id="b" href="#a" {own}><text y="8" font-size="8">x</text></pattern><rect width="200" height="200" fill="url(#b)"/></svg>"##
        ))
        .unwrap();
        let mut fills = vec![];
        for n in &d.patterns.iter().find(|p| p.name == "b").unwrap().art {
            n.walk(&mut |n: &Node| {
                if let NodeKind::Text(t) = &n.kind {
                    fills.push(t.runs[0].style.fill.clone());
                }
            });
        }
        fills
    };
    assert_eq!(text(""), [Paint::solid(Color::BLACK)]);
    assert_eq!(text(r#"patternTransform="scale(3)""#), [Paint::solid(Color::rgb8(255, 0, 0))]);
}

/// The transform is taken over in an SVG shown as an image too.
#[test]
fn a_linked_gradient_in_an_svg_image_takes_the_transform_over() {
    let image = |rules: &str, b: &str, stops: &str| {
        let inner = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200"><style>{rules}</style><linearGradient id="a" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="0" y2="100" gradientTransform="translate(0 100)"><stop stop-color="#ff0"/><stop offset="1" stop-color="#00f"/></linearGradient><linearGradient id="b" href="#a" {b}>{stops}</linearGradient><rect width="200" height="200" fill="url(#b)"/></svg>"##
        );
        let href = format!("data:image/svg+xml,{}", inner.replace('%', "%25").replace('#', "%23").replace('"', "&quot;").replace('<', "&lt;"));
        let svg =
            format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200"><image width="200" height="200" href="{href}"/></svg>"#);
        let d = import(&svg).unwrap();
        let mut fills = vec![];
        d.walk(|n| fills.push(n.appearance.fill_paint().clone()));
        fills.into_iter().find(|p| matches!(p, Paint::Gradient(_))).unwrap_or_else(|| panic!("no gradient in {svg}"))
    };
    let moved = image("", r#"gradientTransform="translate(0 100)""#, "");
    assert_eq!(image("", "", ""), moved);
    assert_ne!(image("", r#"gradientTransform="scale(1)""#, ""), moved);
    // Style rules match what they match in the file, as outside an image.
    let stops = r##"<stop stop-color="#ff0"/><stop offset="1" stop-color="#00f"/>"##;
    assert_eq!(image("linearGradient[gradientTransform] stop{stop-color:red}", "", stops), moved);
}

/// Gradients that entities hold take the transform over too, and the quotes written there don't end
/// the entity. Style rules match them as in the file.
#[test]
fn a_linked_gradient_in_an_entity_takes_the_transform_over() {
    const STOPS: &str = "<stop stop-color='#ff0'/><stop offset='1' stop-color='#00f'/>";
    let fill = |entities: &str, body: &str| {
        let svg = format!(
            r#"<!DOCTYPE svg [{entities}]><svg xmlns="http://www.w3.org/2000/svg" width="200" height="200"><style>[gradientTransform] stop{{stop-color:red}}</style>{body}<rect width="200" height="200" fill="url(#b)"/></svg>"#
        );
        import(&svg).unwrap().layers[0].children().unwrap()[0].appearance.fill_paint().clone()
    };
    let a = format!("<linearGradient id='a' gradientTransform='rotate(30)'>{STOPS}</linearGradient>");
    let b = format!("<linearGradient id='b' href='#a'>{STOPS}</linearGradient>");
    let plain = fill("", &format!("{a}{b}"));
    assert_eq!(fill(&format!(r#"<!ENTITY a "{a}"><!ENTITY b "{b}">"#), "&a;&b;"), plain);
    assert_eq!(fill(&format!(r#"<!ENTITY b "{b}">"#), &format!("{a}&b;&b;")), plain, "used twice");
    // A sheet in an entity used twice, and one that an entity spells: no rule sees a written transform.
    let rule = "[gradientTransform] stop{stop-color:red}";
    assert_eq!(fill(&format!(r#"<!ENTITY s "<style>{rule}</style>">"#), &format!("&s;&s;{a}{b}")), plain);
    let unmoved = fill(&format!(r#"<!ENTITY r "{rule}">"#), &format!("<style>&r;</style>{a}{b}"));
    let (Paint::Gradient(unmoved), Paint::Gradient(plain_stops)) = (unmoved, &plain) else { panic!("gradients") };
    assert_eq!(unmoved.gradient.stops, plain_stops.gradient.stops);
    let double = |s: &str| s.replace('\'', "\"");
    assert_eq!(fill(&format!("<!ENTITY a '{}'><!ENTITY b '{}'>", double(&a), double(&b)), "&a;&b;"), plain);
}

/// A file without the SVG namespace is read all the same.
#[test]
fn a_linked_gradient_without_the_svg_namespace_takes_the_transform_over() {
    let geom = |own: &str| {
        let svg = format!(
            r##"<svg width="200" height="200"><linearGradient id="a" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="0" y2="100" gradientTransform="translate(0 100)"><stop stop-color="#ff0"/><stop offset="1" stop-color="#00f"/></linearGradient><linearGradient id="b" href="#a" {own}/><rect width="200" height="200" fill="url(#b)"/></svg>"##
        );
        import(&svg).unwrap().layers[0].children().unwrap()[0].appearance.fill_paint().clone()
    };
    assert_eq!(geom(""), geom(r#"gradientTransform="translate(0 100)""#));
    assert_ne!(geom(""), geom(r#"gradientTransform="scale(1)""#));
}

/// Custom properties are worked out before the transforms are taken over: rules that select by the
/// attribute match what they match in the file with both, wherever the properties leave the rules.
#[test]
fn a_linked_gradient_takes_the_transform_over_beside_custom_properties() {
    const LINE: &str = r#"gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="0" y2="100""#;
    let fill = |rules: &str, own: &str, stops: &str| {
        first_fill(&format!(
            r##"<style>:root{{--first:#ff0}}{rules}</style><linearGradient id="a" {LINE} gradientTransform="translate(0 100)"><stop stop-color="#ff0"/><stop offset="1" stop-color="#00f"/></linearGradient><linearGradient id="b" href="#a" {own}>{stops}</linearGradient><rect width="200" height="200" fill="url(#b)"/>"##
        ))
    };
    let stops = r##"<stop stop-color="var(--first)"/><stop offset="1" style="stop-color:var(--none, #00f)"/>"##;
    let moved = fill("", r#"gradientTransform="translate(0 100)""#, stops);
    assert_ne!(fill("", r#"gradientTransform="scale(1)""#, stops), moved);
    for rules in [
        "",
        "linearGradient[gradientTransform] stop{stop-color:red}",
        // A rule on an attribute the properties are written in has the rules moved to the elements.
        "linearGradient[gradientTransform] stop{stop-color:red} circle[style]{fill:red}",
        // usvg reads no `:root`, so what this sets is moved too.
        ":root linearGradient[gradientTransform] stop{stop-color:red}",
    ] {
        assert_eq!(fill(rules, "", stops), moved, "{rules}");
        // Browsers read no `var()` in the attribute, so it counts as missing.
        assert_eq!(fill(rules, r#"gradientTransform="var(--first)""#, "").eq(&moved), rules.is_empty(), "{rules}");
    }
}
