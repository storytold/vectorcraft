//! CSS for objects (the CSS Properties panel): shapes give backgrounds, borders and corner radii,
//! type its font, gradients `linear-gradient()`/`radial-gradient()`, and every property both write
//! reads as SVG export writes it.

use craft_geom::shapes::{self, CornerKind};
use craft_geom::{Affine, Point, Rect};
use vectorcraft_color::{BlendMode, Color, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{
    Appearance, AppearanceItem, CharStyle, Document, Effect, FillLayer, Justify, LiveShape, MaskEdit, Node, NodeId, NodeKind, TextObject,
};
use vectorcraft_svg::{CssOptions, CssRule, CssUnits, ExportOptions, Styling, css_rules, css_rules_with, export};

fn doc() -> Document {
    Document::new(400.0, 300.0)
}

fn add(d: &mut Document, n: Node) -> NodeId {
    let (l, id) = (d.layers[0].id, n.id);
    d.insert(Some(l), usize::MAX, n).unwrap();
    id
}

/// A live rectangle at (x, y), `w` × `h`, with corner `radius`, filled red and stroked 2 pt blue.
fn rect(d: &mut Document, (x, y, w, h): (f64, f64, f64, f64), radius: f64) -> Node {
    let fill = Paint::solid(Color::rgb8(255, 0, 0));
    let r = Rect::new(0.0, 0.0, w, h);
    let mut n = Node::path(
        d.alloc_id(),
        shapes::rounded_rectangle(r, radius).transformed(Affine::translate((x, y))),
        Appearance::basic(fill, Paint::solid(Color::rgb8(0, 0, 255)), 2.0),
    );
    if let NodeKind::Path { live, .. } = &mut n.kind {
        *live = Some(Box::new(LiveShape::Rectangle {
            w,
            h,
            radii: [radius; 4],
            kinds: Default::default(),
            radii_relative: false,
            xf: Affine::translate((x, y)),
        }));
    }
    n
}

fn text(d: &mut Document, s: &str, st: CharStyle) -> Node {
    Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 40.0), s, st))))
}

fn prop<'a>(r: &'a CssRule, k: &str) -> Option<&'a str> {
    r.props.iter().find(|(p, _)| *p == k).map(|(_, v)| v.as_str())
}

fn one(d: &Document, id: NodeId, opts: &CssOptions) -> CssRule {
    let sheet = css_rules(d, &[id], opts);
    assert_eq!(sheet.rules.len(), 1, "{sheet:?}");
    sheet.rules.into_iter().next().unwrap()
}

#[test]
fn rectangle_gives_background_border_and_radius() {
    let mut d = doc();
    let mut n = rect(&mut d, (10.0, 20.0, 100.0, 50.0), 8.0);
    n.name = Some("Hero Card".into());
    let id = add(&mut d, n);
    let opts = CssOptions { position: true, ..CssOptions::default() };
    let r = one(&d, id, &opts);
    assert_eq!(r.selector, ".Hero_Card");
    assert_eq!(prop(&r, "background-color"), Some("#ff0000"));
    assert_eq!(prop(&r, "border"), Some("2px solid #0000ff"));
    assert_eq!(prop(&r, "border-radius"), Some("8px"));
    assert_eq!((prop(&r, "position"), prop(&r, "left"), prop(&r, "top")), (Some("absolute"), Some("10px"), Some("20px")));
    assert_eq!((prop(&r, "width"), prop(&r, "height")), (Some("100px"), Some("50px")));
    assert!(r.unsupported.is_none() && r.image.is_none());
    assert_eq!(
        r.text(),
        ".Hero_Card {\n  position: absolute;\n  left: 10px;\n  top: 20px;\n  width: 100px;\n  height: 50px;\n  background-color: #ff0000;\n  border: 2px solid #0000ff;\n  border-radius: 8px;\n}"
    );
}

/// An object centered on an artboard's right or bottom edge is positioned from that artboard's
/// top-left corner; on the edge two artboards share, away from its ends, from the one to the right
/// of it.
#[test]
fn position_is_from_the_artboard_whose_edge_holds_the_center() {
    let mut d = doc();
    // Artboard 2 is (500, 0) to (900, 300); artboard 3 starts at its right edge.
    for rect in [Rect::new(500.0, 0.0, 900.0, 300.0), Rect::new(900.0, 0.0, 1000.0, 300.0)] {
        let mut a = d.artboards[0].clone();
        a.rect = rect;
        d.artboards.push(a);
    }
    let opts = CssOptions { position: true, ..CssOptions::default() };
    for ((x, y), want) in [((980.0, 100.0), ("80px", "100px")), ((600.0, 280.0), ("100px", "280px")), ((880.0, 100.0), ("-20px", "100px"))] {
        let n = rect(&mut d, (x, y, 40.0, 40.0), 0.0);
        let id = add(&mut d, n);
        let r = one(&d, id, &opts);
        assert_eq!((prop(&r, "left"), prop(&r, "top")), (Some(want.0), Some(want.1)), "at ({x}, {y})");
    }
}

/// A rule written as a picture is positioned from the artboard that holds the center of the art
/// without brush art, also when the center of the picture is on another one.
#[test]
fn a_picture_is_positioned_from_the_artboard_of_its_object() {
    let mut d = doc();
    let mut second = d.artboards[0].clone();
    second.rect = Rect::new(400.0, 0.0, 800.0, 300.0);
    d.artboards.push(second);
    let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
    let line = Node::path(d.alloc_id(), shapes::line(Point::new(370.0, 100.0), Point::new(370.0, 140.0)), look);
    let id = add(&mut d, line);

    let opts = CssOptions { position: true, rasterize: true, ..CssOptions::default() };
    let picture = Rect::new(340.0, 100.0, 480.0, 140.0);
    // The second art is moved to the other artboard by an effect.
    for (art, left) in [(Rect::new(369.0, 100.0, 371.0, 140.0), "340px"), (Rect::new(469.0, 100.0, 471.0, 140.0), "-60px")] {
        let sheet = css_rules_with(&d, &[id], &opts, &|_| Some((picture, art)));
        let r = &sheet.rules[0];
        assert!(r.image.is_some(), "{r:?}");
        assert_eq!(prop(r, "left"), Some(left), "{art:?}");
    }
}

#[test]
fn live_corners_give_per_corner_radii_and_only_round_ones() {
    let mut d = doc();
    let mut n = rect(&mut d, (0.0, 0.0, 100.0, 50.0), 0.0);
    if let Some(LiveShape::Rectangle { radii, kinds, .. }) = n.live_shape_mut() {
        *radii = [0.0, 8.0, 0.0, 4.0];
        kinds[0] = CornerKind::Chamfer;
    }
    let id = add(&mut d, n);
    assert_eq!(prop(&one(&d, id, &CssOptions::default()), "border-radius"), Some("0 8px 0 4px"), "a square corner's kind doesn't matter");
    if let Some(LiveShape::Rectangle { kinds, .. }) = d.node_mut(id).and_then(|n| n.live_shape_mut()) {
        kinds[1] = CornerKind::InvertedRound;
    }
    assert!(prop(&one(&d, id, &CssOptions::default()), "border-radius").is_none(), "CSS can't cut a corner in");
    // A radius is drawn no larger than its neighbours leave room for, past half the shorter
    // side when they are small (#2332), and exported as drawn: 50 less the 4 below it.
    if let Some(LiveShape::Rectangle { radii, kinds, .. }) = d.node_mut(id).and_then(|n| n.live_shape_mut()) {
        *radii = [60.0, 8.0, 0.0, 4.0];
        *kinds = Default::default();
    }
    assert_eq!(prop(&one(&d, id, &CssOptions::default()), "border-radius"), Some("46px 8px 0 4px"));
}

#[test]
fn ellipses_round_fully_and_options_change_units_and_names() {
    let mut d = doc();
    let mut e =
        Node::path(d.alloc_id(), shapes::ellipse(Rect::new(0.0, 0.0, 72.0, 36.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    if let NodeKind::Path { live, .. } = &mut e.kind {
        *live = Some(Box::new(LiveShape::Ellipse { w: 72.0, h: 36.0, pie: (0.0, 360.0), xf: Affine::IDENTITY, anchors: 4 }));
    }
    let e = add(&mut d, e);
    let a = rect(&mut d, (0.0, 0.0, 10.0, 10.0), 0.0);
    let a = add(&mut d, a);
    let b = rect(&mut d, (20.0, 0.0, 10.0, 10.0), 0.0);
    let b = add(&mut d, b);
    let opts = CssOptions { units: CssUnits::In, ..CssOptions::default() };
    let sheet = css_rules(&d, &[e, a, b], &opts);
    let sel: Vec<&str> = sheet.rules.iter().map(|r| r.selector.as_str()).collect();
    assert_eq!(sel, [".ellipse", ".rectangle", ".rectangle-2"], "unnamed objects are named after their kind, uniquely");
    assert_eq!(prop(&sheet.rules[0], "border-radius"), Some("50%"));
    assert_eq!((prop(&sheet.rules[0], "width"), prop(&sheet.rules[0], "height")), (Some("1in"), Some("0.5in")));
    assert!(prop(&sheet.rules[1], "border-radius").is_none(), "square corners");
    // Named objects only: the unnamed ones are counted, not written.
    let named = css_rules(&d, &[e, a, b], &CssOptions { unnamed: false, ..CssOptions::default() });
    assert!(named.rules.is_empty());
    assert_eq!(named.skipped, 3);
    // No dimensions: no width or height.
    let r = one(&d, a, &CssOptions { dimensions: false, ..CssOptions::default() });
    assert!(prop(&r, "width").is_none() && prop(&r, "height").is_none());
}

/// A live ellipse of more than 4 anchors is a border radius of 50%, as one of 4 is. The curves of 3
/// anchors stray from the ellipse that draws, so it is art CSS can't draw.
#[test]
fn a_live_ellipse_of_few_anchors_is_no_border_radius() {
    for (anchors, round) in [(3, false), (8, true)] {
        let mut d = doc();
        let shape = LiveShape::Ellipse { w: 72.0, h: 36.0, pie: (0.0, 360.0), xf: Affine::IDENTITY, anchors };
        let mut e = Node::path(d.alloc_id(), shape.to_path(), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        if let NodeKind::Path { live, .. } = &mut e.kind {
            *live = Some(Box::new(shape));
        }
        let e = add(&mut d, e);
        let r = one(&d, e, &CssOptions::default());
        assert_eq!((prop(&r, "border-radius"), r.unsupported.is_none()), (round.then_some("50%"), round), "{anchors}: {r:?}");
    }
}

/// Type whose font size measures the cap height gives the em size it is drawn at: 14 pt measuring
/// a 0.7 em cap height is `font-size: 20px`, and its Auto leading is not written.
#[test]
fn type_gives_the_font_size_it_is_drawn_at() {
    use vectorcraft_text::test_fonts::{HEIGHT_FAMILY, height_font};
    vectorcraft_text::FontDb::global().add_font(height_font(true).unwrap());
    let mut d = doc();
    let st = CharStyle {
        font_family: HEIGHT_FAMILY.into(),
        size: 14.0,
        font_height_reference: vectorcraft_doc::FontHeightReference::CapHeight,
        ..CharStyle::default()
    };
    let n = text(&mut d, "Hello", st);
    let id = add(&mut d, n);
    let r = one(&d, id, &CssOptions::default());
    assert_eq!(prop(&r, "font-size"), Some("20px"));
    assert!(prop(&r, "line-height").is_none());
}

#[test]
fn type_gives_font_properties() {
    let mut d = doc();
    let st = CharStyle {
        font_family: "Source Sans 3".into(),
        font_style: "Bold Italic".into(),
        size: 18.0,
        tracking: 50.0,
        leading: Some(24.0),
        underline: true,
        fill: Paint::solid(Color::rgb8(0x33, 0x66, 0x99)),
        ..CharStyle::default()
    };
    let mut n = text(&mut d, "Hello", st);
    if let NodeKind::Text(t) = &mut n.kind {
        t.para.justify = Justify::Center;
    }
    let id = add(&mut d, n);
    let r = one(&d, id, &CssOptions::default());
    assert_eq!(r.selector, ".type");
    assert_eq!(prop(&r, "font-family"), Some("'Source Sans 3', sans-serif"));
    assert_eq!(prop(&r, "font-size"), Some("18px"));
    assert_eq!(prop(&r, "font-weight"), Some("bold"));
    assert_eq!(prop(&r, "font-style"), Some("italic"));
    assert_eq!(prop(&r, "color"), Some("#336699"));
    assert_eq!(prop(&r, "letter-spacing"), Some("0.9px"));
    assert_eq!(prop(&r, "line-height"), Some("24px"));
    assert_eq!(prop(&r, "text-decoration"), Some("underline"));
    // The font's underline is 50 of its 1000 units thick, its top edge 50 below the baseline.
    assert_eq!((prop(&r, "text-decoration-thickness"), prop(&r, "text-underline-offset")), (Some("max(5%, 0.5px)"), Some("5%")));
    assert_eq!(prop(&r, "text-align"), Some("center"));
    assert!(prop(&r, "background-color").is_none() && r.unsupported.is_none());
}

/// CSS for turned characters omits underline thickness and position.
#[test]
fn turned_type_gives_no_thickness_or_place_of_its_line() {
    for (rotation, given) in [(0.0, true), (30.0, false)] {
        let mut d = doc();
        let st = CharStyle { font_family: "Source Sans 3".into(), size: 18.0, underline: true, rotation, ..CharStyle::default() };
        let n = text(&mut d, "Hello", st);
        let id = add(&mut d, n);
        let r = one(&d, id, &CssOptions::default());
        assert_eq!(prop(&r, "text-decoration"), Some("underline"), "{r:?}");
        let lines = ["text-decoration-thickness", "text-underline-offset"].map(|k| prop(&r, k).is_some());
        assert_eq!(lines, [given, given], "{rotation}: {r:?}");
    }
}

/// The opacity of a character fill and stroke is in the colors CSS gives them.
#[test]
fn see_through_characters_give_see_through_colors() {
    let mut d = doc();
    let [red, blue] = [Color::rgb8(255, 0, 0), Color::rgb8(0, 0, 255)].map(Paint::solid);
    let st = CharStyle { fill: red, fill_opacity: 0.5, stroke: blue, stroke_opacity: 0.25, stroke_width: 2.0, ..CharStyle::default() };
    let n = text(&mut d, "Halo", st);
    let id = add(&mut d, n);
    let r = one(&d, id, &CssOptions::default());
    assert_eq!(prop(&r, "color"), Some("rgba(255, 0, 0, 0.5)"), "{r:?}");
    assert_eq!(prop(&r, "-webkit-text-stroke"), Some("2px rgba(0, 0, 255, 0.25)"), "{r:?}");
}

/// Area type that Shrink Text to Fit scales down gives the size, spacing and leading it draws at.
#[test]
fn shrunk_area_type_gives_the_size_it_draws_at() {
    let mut d = doc();
    let st = CharStyle { size: 18.0, tracking: 50.0, leading: Some(24.0), fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
    let mut n = text(&mut d, "Area type that is too long for its frame", st);
    let mut fit = 1.0;
    if let NodeKind::Text(t) = &mut n.kind {
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 40.0)) };
        t.area.fit = vectorcraft_doc::AreaFit::ShrinkText { min_percent: 10.0 };
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        assert!(!lay.overflow && lay.fit_scale < 0.9, "the text is shrunk to fit: {}", lay.fit_scale);
        fit = lay.fit_scale;
    }
    let id = add(&mut d, n);
    let r = one(&d, id, &CssOptions::default());
    let px = |v: f64| format!("{}px", vectorcraft_svg::fmt_num(v, 3));
    assert_eq!(prop(&r, "font-size"), Some(px(18.0 * fit).as_str()), "{r:?}");
    assert_eq!(prop(&r, "letter-spacing"), Some(px(0.9 * fit).as_str()), "{r:?}");
    assert_eq!(prop(&r, "line-height"), Some(px(24.0 * fit).as_str()), "{r:?}");
}

#[test]
fn shared_properties_read_as_svg_export_writes_them() {
    let mut d = doc();
    let st = CharStyle {
        font_family: "Source Sans 3".into(),
        font_style: "Bold".into(),
        size: 18.0,
        kerning: Some(20.0),
        features: vec!["dlig".into(), "-liga".into()],
        strikethrough: true,
        fill: Paint::solid(Color::BLACK),
        ..CharStyle::default()
    };
    let mut n = text(&mut d, "Hello", st);
    n.opacity = 0.5;
    n.blend = BlendMode::Multiply;
    let id = add(&mut d, n);
    let r = one(&d, id, &CssOptions::default());
    let svg = export(&d, &ExportOptions { styling: Styling::InternalCss, ..ExportOptions::default() });
    let style = &svg[svg.find("<style>").unwrap()..svg.find("</style>").unwrap()];
    for k in ["font-family", "font-weight", "font-kerning", "font-feature-settings", "text-decoration", "opacity", "mix-blend-mode"] {
        let v = prop(&r, k).unwrap_or_else(|| panic!("{k} is written: {r:?}"));
        // The SVG sheet escapes quotes as XML.
        let decl = format!("{k}:{v}").replace('"', "&quot;").replace('\'', "&apos;");
        assert!(style.contains(&decl), "{decl} as in SVG export: {style}");
    }
    // Lengths are the same, with units: CSS takes a bare number only for 0, and a browser drops
    // `font-size:18`, leaving the type at its default size (#3209). Presentation attributes take
    // bare numbers (`text_layout`).
    let spacing = prop(&r, "letter-spacing").unwrap_or_default();
    assert!(prop(&r, "font-size") == Some("18px") && spacing.ends_with("px"), "{r:?}");
    for decl in ["font-size:18px".to_string(), format!("letter-spacing:{spacing}")] {
        assert!(style.contains(&decl), "{decl} as in SVG export: {style}");
    }
    let inline = export(&d, &ExportOptions { styling: Styling::InlineStyle, ..ExportOptions::default() });
    assert!(inline.contains("font-size:18px") && inline.contains(&format!("letter-spacing:{spacing}")), "{inline}");
}

#[test]
fn gradients_give_css_gradients() {
    let mut d = doc();
    let mut n = rect(&mut d, (0.0, 0.0, 200.0, 100.0), 0.0);
    n.appearance = Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(Gradient::default()))), Paint::None, 0.0).into();
    let id = add(&mut d, n);
    let r = one(&d, id, &CssOptions::default());
    assert_eq!(prop(&r, "background-image"), Some("linear-gradient(90deg, #ffffff 0%, #000000 100%)"));
    // Placed top to bottom over the upper half: the stops sit on the vertical gradient line.
    let mut g = GradientPaint::new(Gradient::default());
    g.geom = Some(GradientGeom { start: Point::new(100.0, 0.0), end: Point::new(100.0, 50.0), aspect: 1.0, focal: None });
    let mut n = rect(&mut d, (0.0, 0.0, 200.0, 100.0), 0.0);
    n.appearance = Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0).into();
    let id = add(&mut d, n);
    assert_eq!(prop(&one(&d, id, &CssOptions::default()), "background-image"), Some("linear-gradient(180deg, #ffffff 0%, #000000 50%)"));
    // Radial: a circle at the box's centre.
    let radial = GradientPaint::new(Gradient { kind: GradientKind::Radial, ..Gradient::default() });
    let mut n = rect(&mut d, (0.0, 0.0, 100.0, 100.0), 0.0);
    n.appearance = Appearance::basic(Paint::Gradient(Box::new(radial)), Paint::None, 0.0).into();
    let id = add(&mut d, n);
    let bg = one(&d, id, &CssOptions::default()).props.into_iter().find(|(k, _)| *k == "background-image").unwrap().1;
    assert!(bg.starts_with("radial-gradient(circle ") && bg.contains(" at 50px 50px, #ffffff 0%, #000000 100%)"), "{bg}");
}

/// The stops of a written CSS gradient after its first argument: red, green and blue (0..=255),
/// opacity and position (0..=1).
fn css_stops(css: &str) -> Vec<([f64; 3], f64, f64)> {
    let (_, list) = css.split_once(", ").unwrap();
    let read = |stop: &str| {
        let (color, at) = stop.trim_start_matches(", ").rsplit_once(' ').unwrap();
        let (rgb, opacity) = if let Some(hex) = color.strip_prefix('#') {
            (std::array::from_fn(|i| f64::from(u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())), 1.0)
        } else {
            let list = color.strip_prefix("rgba(").unwrap().strip_suffix(')').unwrap();
            let v: Vec<f64> = list.split(", ").map(|n| n.parse().unwrap()).collect();
            ([v[0], v[1], v[2]], v[3])
        };
        (rgb, opacity, at.parse::<f64>().unwrap() / 100.0)
    };
    list.strip_suffix(')').unwrap().split_terminator('%').map(read).collect()
}

/// Compare a written red to clear blue fade with the canvas at each span's midpoint.
fn check_premultiplied_fade(css: &str, fill: f64, offset: impl Fn(f64) -> f64) {
    let stops = css_stops(css);
    assert!(stops.len() > 2, "{css}");
    for w in stops.windows(2) {
        let ((c0, a0, p0), (c1, a1, p1)) = (w[0], w[1]);
        if p0 == p1 {
            continue;
        }
        let halfway = (p0 + p1) / 2.0;
        let t = offset(halfway);
        let opacity = (1.0 - t) * fill;
        for (k, want) in [255.0 * (1.0 - t), 0.0, 255.0 * t].into_iter().enumerate() {
            let shown = (c0[k] * a0 + c1[k] * a1) / 2.0;
            assert!((shown - want * opacity).abs() < 1.5, "at {halfway}: {css}");
        }
    }
}

/// CSS mixes colors premultiplied by their opacity
/// (https://www.w3.org/TR/css-images-3/#coloring-gradient-line) and the canvas mixes the two each on
/// its own: a gradient from red to a clear blue is written with stops between which the premultiplied
/// mix shows the canvas's colors, at the opacity of the fill and over a narrow part of the gradient
/// too.
#[test]
fn a_gradient_with_translucent_stops_looks_like_the_canvas_when_css_premultiplies() {
    let turned = GradientGeom { start: Point::new(50.0, 25.0), end: Point::new(100.0, 25.0), aspect: -1.0, focal: None };
    let kinds = [(GradientKind::Linear, None), (GradientKind::Radial, None), (GradientKind::Conic, None), (GradientKind::Conic, Some(turned))];
    for (kind, geom) in kinds {
        for (fill, from, to) in [(1.0, 0.0, 1.0), (0.5, 0.0, 1.0), (1.0, 0.5, 0.5014), (1.0, 0.5, 0.500_02)] {
            let (red, blue) = (Color::rgb8(255, 0, 0), Color::rgb8(0, 0, 255));
            let ends = vec![GradientStop::new(from, red), GradientStop { opacity: 0.0, ..GradientStop::new(to, blue) }];
            let paint = Paint::Gradient(Box::new(GradientPaint { geom, ..GradientPaint::new(Gradient::new(kind, ends)) }));
            let look =
                Appearance { items: vec![AppearanceItem::Fill(FillLayer { opacity: fill, ..FillLayer::new(paint) })], ..Appearance::default() };
            let mut d = doc();
            let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), look);
            let id = add(&mut d, n);
            let r = one(&d, id, &CssOptions::default());
            let css = prop(&r, "background-image").unwrap();
            check_premultiplied_fade(css, f64::from(fill), |halfway| {
                let offset = if geom.is_some() { 1.0 - halfway } else { halfway };
                (offset - f64::from(from)) / f64::from(to - from)
            });
        }
    }
}

/// CSS moves a position before an earlier stop's up to it. A gradient with stops out of order is written with
/// stops in order, and the opacity on both sides of the jump between them is that of the canvas, also on the
/// turn of a mirrored conic gradient.
#[test]
fn a_gradient_with_stops_out_of_order_keeps_its_opacity() {
    let stop = |at: f32, color: Color, opacity: f32| GradientStop { opacity, ..GradientStop::new(at, color) };
    let stops = vec![stop(0.0, Color::BLACK, 1.0), stop(0.6, Color::WHITE, 0.0), stop(0.2, Color::BLACK, 1.0), stop(1.0, Color::WHITE, 0.0)];
    // With its midpoint at a quarter, the second fade is half over at 0.4, which the first one covers.
    let centered = [(0.1, 5.0 / 6.0), (0.55, 1.0 / 12.0), (0.65, 0.4375), (0.7, 0.375), (0.9, 0.125)];
    let moved = [(0.1, 5.0 / 6.0), (0.55, 1.0 / 12.0), (0.65, 7.0 / 24.0), (0.7, 0.25), (0.9, 1.0 / 12.0)];
    for (kind, aspect, midpoint, opacities) in [
        (GradientKind::Conic, -1.0, 0.5, centered),
        (GradientKind::Conic, 1.0, 0.5, centered),
        (GradientKind::Radial, 1.0, 0.5, centered),
        (GradientKind::Conic, -1.0, 0.25, moved),
        (GradientKind::Radial, 1.0, 0.25, moved),
    ] {
        let geom = GradientGeom { start: Point::new(50.0, 25.0), end: Point::new(100.0, 25.0), aspect, focal: None };
        let mut gradient = Gradient::new(kind, stops.clone());
        gradient.stops[2].midpoint = midpoint;
        gradient.midpoints = vectorcraft_color::MidpointCurve::Straight;
        let paint = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..GradientPaint::new(gradient.clone()) }));
        let mut d = doc();
        let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), Appearance::basic(paint, Paint::None, 0.0));
        let id = add(&mut d, n);
        let r = one(&d, id, &CssOptions::default());
        let css = prop(&r, "background-image").unwrap();
        let mut reached = 0.0;
        let placed = css_stops(css).into_iter().map(|(_, opacity, at)| {
            reached = at.max(reached);
            (reached, opacity)
        });
        let placed: Vec<(f64, f64)> = placed.collect();
        for (t, drawn) in opacities {
            assert!((f64::from(gradient.sample(t).1) - drawn).abs() < 1e-3, "setup: {midpoint}, {t}");
            let place = if aspect < 0.0 { 1.0 - f64::from(t) } else { f64::from(t) };
            let at = placed.windows(2).find(|w| w[0].0 <= place && place < w[1].0).unwrap();
            let shown = at[0].1 + (at[1].1 - at[0].1) * (place - at[0].0) / (at[1].0 - at[0].0);
            assert!((shown - drawn).abs() < 0.01, "{kind:?}, {aspect}, {midpoint}, {t}: {shown} for {drawn}: {css}");
        }
    }
}

/// A reflected stroke fade matches the canvas in the first run and its mirror.
#[test]
fn a_reflected_gradient_border_matches_the_canvas_when_css_premultiplies() {
    let (red, blue) = (Color::rgb8(255, 0, 0), Color::rgb8(0, 0, 255));
    let ends = vec![GradientStop::new(0.0, red), GradientStop { opacity: 0.0, ..GradientStop::new(1.0, blue) }];
    let gradient = Gradient { spread: vectorcraft_color::GradientSpread::Reflect, repeats: 2, ..Gradient::new(GradientKind::Linear, ends) };
    let spread = gradient.spreader();
    let stroke = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
    let mut d = doc();
    let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), Appearance::basic(Paint::None, stroke, 2.0));
    let id = add(&mut d, n);
    let r = one(&d, id, &CssOptions::default());
    let css = prop(&r, "border-image").unwrap().strip_suffix(" 1").unwrap();
    assert!(css.starts_with("repeating-linear-gradient(90deg, #ff0000 0%,") && css.ends_with("#ff0000 100%)"), "{css}");
    check_premultiplied_fade(css, 1.0, spread);
}

/// CSS limits added stops and warns for a written gradient that needs more.
/// Contour gradients skip this warning.
#[test]
fn css_warns_when_translucent_stops_need_more_stops_than_a_gradient_gets() {
    let sheet = |kind, count: u16| {
        let stops = (0..count).map(|i| {
            let (color, opacity) = if i.is_multiple_of(2) { (Color::BLACK, 1.0) } else { (Color::WHITE, 0.0) };
            GradientStop { opacity, ..GradientStop::new(f32::from(i) / f32::from(count - 1), color) }
        });
        let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(kind, stops.collect()))));
        let mut d = doc();
        let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), Appearance::basic(paint, Paint::None, 0.0));
        let id = add(&mut d, n);
        css_rules(&d, &[id], &CssOptions::default())
    };
    let warns = |warnings: &[String]| warnings.iter().any(|w| w.contains("color and opacity both change"));
    assert!(sheet(GradientKind::Linear, 10).warnings.is_empty());
    let limited = sheet(GradientKind::Linear, 3000);
    assert!(warns(&limited.warnings), "{:?}", limited.warnings);
    let written = css_stops(prop(&limited.rules[0], "background-image").unwrap()).len();
    assert!((3001..=vectorcraft_color::gradient::MAX_SPREAD_STOPS).contains(&written), "{written} stops");
    let contour = sheet(GradientKind::Contour, 3000);
    assert!(!warns(&contour.warnings), "{:?}", contour.warnings);
}

/// A conic gradient is written with its runs repeated around the turn, and CSS warns when they
/// need more stops than a gradient gets. A star's picture shows them all, so it gives no warning.
#[test]
fn css_warns_when_the_runs_of_a_conic_gradient_lose_stops() {
    let losses = |sheet: &vectorcraft_svg::CssSheet| sheet.warnings.iter().filter(|w| w.contains("conic gradient that repeats")).count();
    for (count, warned) in [(20_u16, false), (200, true)] {
        let stops = (0..count).map(|i| {
            let color = if i.is_multiple_of(2) { Color::BLACK } else { Color::WHITE };
            GradientStop::new(f32::from(i) / f32::from(count - 1), color)
        });
        let g = Gradient { spread: vectorcraft_color::GradientSpread::Repeat, repeats: 100, ..Gradient::new(GradientKind::Conic, stops.collect()) };
        let paint = Paint::Gradient(Box::new(GradientPaint::new(g)));
        let mut d = doc();
        let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::basic(paint.clone(), Paint::None, 0.0));
        let id = add(&mut d, n);
        let sheet = css_rules(&d, &[id], &CssOptions::default());
        assert_eq!(losses(&sheet), usize::from(warned), "{:?}", sheet.warnings);
        let star = Node::path(d.alloc_id(), shapes::polygon(Point::new(50.0, 50.0), 30.0, 5, 0.0), Appearance::basic(paint, Paint::None, 0.0));
        let star = add(&mut d, star);
        let opts = CssOptions { rasterize: true, ..CssOptions::default() };
        let sheet = css_rules(&d, &[star], &opts);
        assert_eq!((losses(&sheet), sheet.rules[0].image.as_deref()), (0, Some("path.png")), "{:?}", sheet.warnings);
        let sheet = css_rules_with(&d, &[star], &opts, &|_| None);
        assert_eq!(sheet.warnings, [vectorcraft_svg::WITHOUT_PICTURE]);
        let sheet = css_rules(&d, &[id, star], &opts);
        assert_eq!(losses(&sheet), usize::from(warned), "{:?}", sheet.warnings);
    }
}

/// Two spot inks print over each other between their stops, which CSS follows with stops of its own.
#[test]
fn a_gradient_between_two_spot_inks_gives_stops_for_the_overprint() {
    let mut d = doc();
    let stops = [("Warm", 0.0, Color::rgb8(240, 90, 0)), ("Cool", 1.0, Color::rgb8(16, 32, 96))].map(|(name, at, color)| {
        d.swatches.push(vectorcraft_color::Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true });
        GradientStop { swatch: Some(name.into()), ..GradientStop::new(at, color) }
    });
    let g = Gradient::new(GradientKind::Linear, stops.to_vec());
    let paint = Paint::Gradient(Box::new(GradientPaint::new(g)));
    let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), Appearance::basic(paint, Paint::None, 0.0));
    let id = add(&mut d, n);
    let r = one(&d, id, &CssOptions::default());
    let css = prop(&r, "background-image").unwrap();
    assert!(css.matches("%").count() > 2, "{css}");
}

/// The inks of two process colors mix in a CMYK document, which CSS follows with stops of its own.
#[test]
fn a_gradient_in_a_cmyk_document_gives_stops_for_its_inks() {
    for (mode, more) in [(vectorcraft_doc::ColorMode::Cmyk, true), (vectorcraft_doc::ColorMode::Rgb, false)] {
        let mut d = doc();
        d.color_mode = mode;
        let stops = vec![GradientStop::new(0.0, Color::cmyk(0.0, 0.7, 1.0, 0.0)), GradientStop::new(1.0, Color::cmyk(0.8, 0.0, 0.9, 0.2))];
        let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), Appearance::basic(paint, Paint::None, 0.0));
        let id = add(&mut d, n);
        let r = one(&d, id, &CssOptions::default());
        let css = prop(&r, "background-image").unwrap();
        assert_eq!(css.matches("%").count() > 2, more, "{mode:?}: {css}");
    }
}

/// The Gray and RGB colors of a CMYK document are written as its inks show them, in every property that
/// takes a color.
#[test]
fn solid_colors_in_a_cmyk_document_are_those_of_their_inks() {
    let mut d = doc();
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let shown = |c: Color| c.separated().to_hex();
    let (red, blue, gray) = (Color::rgb8(255, 0, 0), Color::rgb8(0, 0, 255), Color::gray(0.5));
    assert!(shown(red) != "#ff0000" && shown(blue) != "#0000ff" && shown(gray) != "#808080", "setup: the inks show other colors");
    let mut n = rect(&mut d, (0.0, 0.0, 50.0, 50.0), 0.0);
    let effect = |id: &str| Effect {
        id: id.into(),
        params: serde_json::json!({"x": 2, "y": 3, "blur": 4, "opacity": 100, "color": "#0000ff"}),
        visible: true,
    };
    n.appearance.effects = vec![effect("stylize.innerGlow"), effect("stylize.dropShadow"), effect("stylize.outerGlow")];
    let id = add(&mut d, n);
    let r = one(&d, id, &CssOptions::default());
    assert_eq!(prop(&r, "background-color"), Some(shown(red).as_str()));
    assert_eq!(prop(&r, "border"), Some(format!("2px solid {}", shown(blue)).as_str()));
    let shadows = prop(&r, "box-shadow").unwrap();
    assert_eq!(shadows.matches(&shown(blue)).count(), 3, "{shadows}");

    let style = CharStyle { fill: Paint::solid(gray), stroke: Paint::solid(blue), stroke_width: 1.0, ..CharStyle::default() };
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 100.0), "Ink", style))));
    let id = add(&mut d, text);
    let r = one(&d, id, &CssOptions::default());
    assert_eq!(prop(&r, "color"), Some(shown(gray).as_str()));
    assert_eq!(prop(&r, "-webkit-text-stroke"), Some(format!("1px {}", shown(blue)).as_str()));
}

#[test]
fn art_on_the_mask_edit_layer_shows_its_own_colors_in_css() {
    let mut d = doc();
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let gray = Color::gray(0.5);
    let inks = gray.separated().to_hex();
    assert_ne!(inks, "#808080", "the inks show another gray");
    let bounds = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0));
    let shape = |d: &mut Document, paint| Node::path(d.alloc_id(), bounds.clone(), Appearance::basic(paint, Paint::None, 0.0));
    let page = shape(&mut d, Paint::solid(gray));
    let page_id = add(&mut d, page);
    let layer = d.add_layer(Some("Mask"));
    let mask = shape(&mut d, Paint::solid(gray));
    let mask_id = d.insert(Some(layer), 0, mask).unwrap();
    let stops = vec![GradientStop::new(0.0, gray), GradientStop::new(1.0, Color::WHITE)];
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let ramp = shape(&mut d, paint);
    let ramp_id = d.insert(Some(layer), 1, ramp).unwrap();
    d.mask_edit = Some(MaskEdit { object: page_id, layer });

    let sheet = css_rules(&d, &[mask_id, page_id, ramp_id], &CssOptions::default());
    let [mask, page, ramp] = sheet.rules.as_slice() else { panic!("{sheet:?}") };
    assert_eq!(prop(mask, "background-color"), Some("#808080"));
    assert_eq!(prop(page, "background-color"), Some(inks.as_str()));
    let css = prop(ramp, "background-image").unwrap();
    assert!(css.contains("#808080 "), "{css}");
}

/// Close ink stops keep distinct CSS percentages for linear, radial and conic gradients.
#[test]
fn very_close_spot_ink_stops_keep_distinct_css_percentages() {
    let mut d = doc();
    let stops = [("Warm", 0.100_000_1, Color::rgb8(240, 90, 0)), ("Cool", 0.100_000_4, Color::rgb8(16, 32, 96))].map(|(name, at, color)| {
        d.swatches.push(vectorcraft_color::Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true });
        GradientStop { swatch: Some(name.into()), ..GradientStop::new(at, color) }
    });
    for (kind, mirrored) in [(GradientKind::Linear, false), (GradientKind::Radial, false), (GradientKind::Conic, false), (GradientKind::Conic, true)]
    {
        let mut stops = stops.to_vec();
        if mirrored {
            // Both positions round to the same f32 when subtracted from 1.
            stops[0].offset = 0.100_000_12;
            stops[1].offset = 0.100_000_16;
        }
        let mut g = GradientPaint::new(Gradient::new(kind, stops));
        if mirrored {
            g.geom = Some(GradientGeom { start: Point::new(50.0, 25.0), end: Point::new(100.0, 25.0), aspect: -1.0, focal: None });
        }
        let paint = Paint::Gradient(Box::new(g));
        let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), Appearance::basic(paint, Paint::None, 0.0));
        let id = add(&mut d, n);
        let r = one(&d, id, &CssOptions::default());
        let css = prop(&r, "background-image").unwrap();
        let positions: Vec<f64> =
            css.strip_suffix(')').unwrap().split_terminator('%').map(|part| part.split_whitespace().last().unwrap().parse().unwrap()).collect();
        assert!(positions.len() > 2 && positions.windows(2).all(|w| w[0] < w[1]), "{css}");
        if mirrored {
            assert!(css.starts_with("conic-gradient(") && positions[0] > 80.0, "{css}");
        }
    }
}

/// A conic gradient is a CSS conic gradient (CSS turns clockwise from straight up): from where
/// the vector points, at the center. A mirrored one has its stops mirrored about the seam, and an
/// elliptical one is written circular, with a warning.
#[test]
fn conic_gradients_give_css_conic_gradients() {
    let mut d = doc();
    let conic = |geom: Option<GradientGeom>| {
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Conic, ..Gradient::default() });
        g.geom = geom;
        Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0)
    };
    let mut n = rect(&mut d, (0.0, 0.0, 100.0, 60.0), 0.0);
    n.appearance = conic(None).into();
    let id = add(&mut d, n);
    assert_eq!(
        prop(&one(&d, id, &CssOptions::default()), "background-image"),
        Some("conic-gradient(from 90deg at 50px 30px, #ffffff 0%, #000000 100%)")
    );
    // Pointing straight up and mirrored: it sweeps counterclockwise, so black comes first clockwise.
    let mut n = rect(&mut d, (0.0, 0.0, 100.0, 60.0), 0.0);
    n.appearance = conic(Some(GradientGeom { start: Point::new(40.0, 30.0), end: Point::new(40.0, 0.0), aspect: -1.0, focal: None })).into();
    let id = add(&mut d, n);
    assert_eq!(
        prop(&one(&d, id, &CssOptions::default()), "background-image"),
        Some("conic-gradient(from 0deg at 40px 30px, #000000 0%, #ffffff 100%)")
    );
    let mut n = rect(&mut d, (0.0, 0.0, 100.0, 60.0), 0.0);
    n.appearance = conic(Some(GradientGeom { start: Point::new(40.0, 30.0), end: Point::new(70.0, 30.0), aspect: 0.5, focal: None })).into();
    let id = add(&mut d, n);
    let sheet = css_rules(&d, &[id], &CssOptions::default());
    assert!(sheet.warnings.iter().any(|w| w.contains("conic gradients are written circular")), "{:?}", sheet.warnings);
}

/// CSS has no diamond gradient: a diamond is the radial gradient through its square's corners (its
/// vector, and the aspect across it), at its center, with a warning.
#[test]
fn diamond_gradients_give_css_radial_gradients_through_their_corners() {
    let mut d = doc();
    let mut g = GradientPaint::new(Gradient { kind: GradientKind::Diamond, ..Gradient::default() });
    g.geom = Some(GradientGeom { start: Point::new(40.0, 30.0), end: Point::new(70.0, 30.0), aspect: 0.5, focal: None });
    let mut n = rect(&mut d, (0.0, 0.0, 100.0, 60.0), 0.0);
    n.appearance = Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0).into();
    let id = add(&mut d, n);
    let sheet = css_rules(&d, &[id], &CssOptions::default());
    assert!(sheet.warnings.iter().any(|w| w.contains("diamond gradients are written as radial gradients")), "{:?}", sheet.warnings);
    assert_eq!(
        prop(&one(&d, id, &CssOptions::default()), "background-image"),
        Some("radial-gradient(ellipse 30px 15px at 40px 30px, #ffffff 0%, #000000 100%)")
    );
}

/// A linear or radial gradient that repeats or reflects is a repeating CSS gradient of one cycle (a
/// run, or for Reflect a run and its mirror); a conic one has its stops repeated around the turn.
#[test]
fn spread_gradients_give_repeating_css_gradients() {
    use vectorcraft_color::GradientSpread;
    let mut d = doc();
    let mut css = |kind, spread, geom: GradientGeom| {
        let mut g = GradientPaint::new(Gradient { kind, spread, repeats: 4, ..Gradient::default() });
        g.geom = Some(geom);
        let mut n = rect(&mut d, (0.0, 0.0, 100.0, 60.0), 0.0);
        n.appearance = Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0).into();
        let id = add(&mut d, n);
        prop(&one(&d, id, &CssOptions::default()), "background-image").map(str::to_string)
    };
    // Left to right across the box: a run is a quarter of it.
    let across = GradientGeom { start: Point::new(0.0, 30.0), end: Point::new(100.0, 30.0), aspect: 1.0, focal: None };
    assert_eq!(
        css(GradientKind::Linear, GradientSpread::Repeat, across).as_deref(),
        Some("repeating-linear-gradient(90deg, #ffffff 0%, #000000 25%)")
    );
    assert_eq!(
        css(GradientKind::Linear, GradientSpread::Reflect, across).as_deref(),
        Some("repeating-linear-gradient(90deg, #ffffff 0%, #000000 25%, #000000 25%, #ffffff 50%)")
    );
    // A period that is not a whole hundredth of the box keeps four decimals, so it does not drift
    // across the box.
    let short = GradientGeom { end: Point::new(10.3452, 30.0), ..across };
    assert_eq!(
        css(GradientKind::Linear, GradientSpread::Repeat, short).as_deref(),
        Some("repeating-linear-gradient(90deg, #ffffff 0%, #000000 2.5863%)")
    );
    // About 1,000 periods across the box: six decimals, so their rounding adds up to at most a
    // hundredth of a period at the far side (with four, `0.1%` would be almost half a period out
    // there).
    let tiny = GradientGeom { end: Point::new(0.400196, 30.0), ..across };
    assert_eq!(
        css(GradientKind::Linear, GradientSpread::Repeat, tiny).as_deref(),
        Some("repeating-linear-gradient(90deg, #ffffff 0%, #000000 0.100049%)")
    );
    // A radial period of 0.03085 px out to a corner 67 px away: its radius keeps the decimals that
    // hold the periods in place there.
    let dot = GradientGeom { start: Point::new(40.0, 30.0), end: Point::new(40.1234, 30.0), aspect: 1.0, focal: None };
    assert_eq!(
        css(GradientKind::Radial, GradientSpread::Repeat, dot).as_deref(),
        Some("repeating-radial-gradient(circle 0.03085px at 40px 30px, #ffffff 0%, #000000 100%)")
    );
    let ring = GradientGeom { start: Point::new(40.0, 30.0), end: Point::new(80.0, 30.0), aspect: 1.0, focal: None };
    assert_eq!(
        css(GradientKind::Radial, GradientSpread::Reflect, ring).as_deref(),
        Some("repeating-radial-gradient(circle 20px at 40px 30px, #ffffff 0%, #000000 50%, #000000 50%, #ffffff 100%)")
    );
    // A diamond's stand-in, the ellipse through its corners, repeats with each run of squares.
    assert_eq!(
        css(GradientKind::Diamond, GradientSpread::Repeat, ring).as_deref(),
        Some("repeating-radial-gradient(circle 10px at 40px 30px, #ffffff 0%, #000000 100%)")
    );
    let conic = css(GradientKind::Conic, GradientSpread::Repeat, ring).unwrap();
    assert!(conic.starts_with("conic-gradient(from 90deg at 40px 30px, #ffffff 0%, #000000 25%, #ffffff 25%"), "{conic}");
    assert!(conic.ends_with("#000000 100%)"), "{conic}");
}

/// A reflected cycle with more Smooth midpoints than one gradient draws Smooth has stops along
/// their curves, between stops of two process swatches too: CSS holds colors only.
#[test]
fn reflected_smooth_midpoints_between_swatches_keep_their_curves_in_css() {
    let stops = (0..=129u8).map(|i| {
        let (name, color) = if i.is_multiple_of(2) { ("Ink", Color::BLACK) } else { ("Snow", Color::rgb(0.9, 0.9, 0.9)) };
        GradientStop { midpoint: 0.8, swatch: Some(name.into()), ..GradientStop::new(f32::from(i) / 129.0, color) }
    });
    let mut d = doc();
    let g = Gradient {
        spread: vectorcraft_color::GradientSpread::Reflect,
        repeats: 2,
        midpoints: vectorcraft_color::MidpointCurve::Smooth,
        ..Gradient::new(GradientKind::Linear, stops.collect())
    };
    let mut n = rect(&mut d, (0.0, 0.0, 100.0, 60.0), 0.0);
    n.appearance = Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(g))), Paint::None, 0.0).into();
    let id = add(&mut d, n);
    let css = prop(&one(&d, id, &CssOptions::default()), "background-image").map(str::to_string).unwrap();
    // One stop for each midpoint would make 260 stops and 258 midpoints.
    let written = css.matches('#').count();
    assert!(css.starts_with("repeating-linear-gradient(") && written > 4 * 258, "{written} stops");
}

#[test]
fn shadows_and_unsupported_art() {
    let mut d = doc();
    let mut n = rect(&mut d, (0.0, 0.0, 50.0, 50.0), 0.0);
    n.appearance.effects.push(Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({"x": 2, "y": 3, "blur": 4, "opacity": 50}),
        visible: true,
    });
    let id = add(&mut d, n);
    let r = one(&d, id, &CssOptions::default());
    assert_eq!(prop(&r, "box-shadow"), Some("2px 3px 4px rgba(0, 0, 0, 0.5)"));
    // A shadow with Darkness takes the object's own colors, which a CSS shadow can't.
    let mut n = rect(&mut d, (0.0, 0.0, 50.0, 50.0), 0.0);
    n.appearance.effects.push(Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({"x": 2, "y": 3, "blur": 4, "opacity": 50, "shade": "darkness"}),
        visible: true,
    });
    let shaded = add(&mut d, n);
    let r = one(&d, shaded, &CssOptions::default());
    assert!(prop(&r, "box-shadow").is_none() && r.unsupported.is_some(), "{r:?}");
    // A star is no box: described as its box, or with rasterize as its picture.
    let star = Node::path(
        d.alloc_id(),
        shapes::polygon(Point::new(50.0, 50.0), 30.0, 5, 0.0),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    let star = add(&mut d, star);
    let boxed = css_rules(&d, &[star], &CssOptions::default());
    let r = &boxed.rules[0];
    assert!(r.unsupported.is_some() && r.image.is_none() && prop(r, "background-color") == Some("#000000"));
    assert!(!boxed.warnings.is_empty());
    let r = one(&d, star, &CssOptions { rasterize: true, ..CssOptions::default() });
    assert_eq!(r.image.as_deref(), Some("path.png"));
    assert_eq!(prop(&r, "background-image"), Some("url(path.png)"));
    assert!(prop(&r, "background-color").is_none());
}

/// A shadow before a blur is a `box-shadow`, which the filter blurs, and one after it is cast from the
/// blurred art by the filter. An Inner Glow after a blur follows the blurred edge, which CSS can't.
#[test]
fn effects_are_written_in_the_listed_order() {
    let blur = || Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 6}), visible: true };
    let shadow = || Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({"x": 2, "y": 3, "blur": 4, "opacity": 50}), visible: true };
    let glow = || Effect { id: "stylize.innerGlow".into(), params: serde_json::json!({"blur": 4, "opacity": 100}), visible: true };
    let rule = |effects: Vec<Effect>| {
        let mut d = doc();
        let mut n = rect(&mut d, (0.0, 0.0, 50.0, 50.0), 0.0);
        n.appearance.effects = effects;
        let id = add(&mut d, n);
        one(&d, id, &CssOptions::default())
    };
    let boxed = Some("2px 3px 4px rgba(0, 0, 0, 0.5)");
    let cast = "drop-shadow(2px 3px 2px rgba(0, 0, 0, 0.5))";
    let r = rule(vec![shadow(), blur()]);
    assert_eq!((prop(&r, "box-shadow"), prop(&r, "filter")), (boxed, Some("blur(3px)")));
    let r = rule(vec![blur(), shadow()]);
    assert_eq!((prop(&r, "box-shadow"), prop(&r, "filter")), (None, Some(format!("blur(3px) {cast}").as_str())));
    let mut zero_blur = blur();
    zero_blur.params["radius"] = 0.into();
    let r = rule(vec![zero_blur, shadow()]);
    assert_eq!((prop(&r, "box-shadow"), prop(&r, "filter")), (boxed, Some("blur(0)")));
    assert!(r.unsupported.is_none(), "{r:?}");
    let r = rule(vec![shadow(), blur(), shadow(), blur()]);
    assert_eq!((prop(&r, "box-shadow"), prop(&r, "filter")), (boxed, Some(format!("blur(3px) {cast} blur(3px)").as_str())));
    assert!(r.unsupported.is_none(), "{r:?}");
    // The glow starts at the path in the middle of the stroke, and an inset shadow inside the border.
    for stroked in [true, false] {
        let mut d = doc();
        let mut n = rect(&mut d, (0.0, 0.0, 50.0, 50.0), 0.0);
        n.appearance.effects = vec![glow(), blur()];
        if !stroked {
            n.appearance.stroke_mut().unwrap().paint = Paint::None;
        }
        let id = add(&mut d, n);
        let r = one(&d, id, &CssOptions::default());
        assert!(prop(&r, "box-shadow").is_some_and(|s| s.starts_with("inset ")), "{r:?}");
        assert_eq!((prop(&r, "border").is_some(), r.unsupported.is_some()), (stroked, stroked), "{r:?}");
    }
    let r = rule(vec![blur(), glow()]);
    assert!(prop(&r, "box-shadow").is_none() && r.unsupported.is_some(), "{r:?}");
    let mut clear = glow();
    clear.params["opacity"] = 0.into();
    let r = rule(vec![blur(), clear]);
    assert_eq!(prop(&r, "filter"), Some("blur(3px)"));
    assert!(prop(&r, "box-shadow").is_none() && r.unsupported.is_none(), "{r:?}");
    // An Outer Glow falls from the whole shape of blurred art, which `drop-shadow()` does not.
    let outer =
        || Effect { id: "stylize.outerGlow".into(), params: serde_json::json!({"color": "#ff0000", "blur": 4, "opacity": 100}), visible: true };
    let r = rule(vec![blur(), outer()]);
    assert!(prop(&r, "filter").is_some_and(|f| f.contains("drop-shadow(0 0 2px")) && r.unsupported.is_some(), "{r:?}");
    assert!(rule(vec![outer(), blur()]).unsupported.is_none());
    let mut clear = outer();
    clear.params["opacity"] = 0.into();
    assert!(rule(vec![blur(), clear]).unsupported.is_none(), "a glow that paints nothing");
}

/// The rule of a rasterized symbol instance has the box of its symbol's art.
#[test]
fn a_rasterized_symbol_instance_has_the_box_of_its_art() {
    let mut d = doc();
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 40.0)), look);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Card".into(), art: std::sync::Arc::new(art) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Card".into(), xf: Affine::translate((100.0, 50.0)) });
    let id = add(&mut d, instance);
    let r = one(&d, id, &CssOptions { position: true, rasterize: true, ..CssOptions::default() });
    assert!(r.image.is_some(), "{r:?}");
    let shown = ["left", "top", "width", "height"].map(|k| prop(&r, k));
    assert_eq!(shown, [Some("100px"), Some("50px"), Some("60px"), Some("40px")]);
}

#[test]
fn groups_stand_for_their_objects_and_hidden_ones_are_left_out() {
    let mut d = doc();
    let a = rect(&mut d, (0.0, 0.0, 10.0, 10.0), 0.0);
    let mut b = rect(&mut d, (20.0, 0.0, 10.0, 10.0), 0.0);
    b.visible = false;
    let g = Node::group(d.alloc_id(), vec![std::sync::Arc::new(a), std::sync::Arc::new(b)]);
    let g = add(&mut d, g);
    let sheet = css_rules(&d, &[g, d.layers[0].id], &CssOptions::default());
    assert_eq!(sheet.rules.len(), 1, "one visible rectangle, once: {sheet:?}");
    assert_eq!(sheet.text(), sheet.rules[0].text());
}

#[test]
fn font_family_ends_with_a_generic_family_for_viewers_without_the_font() {
    let family = |name: &str| {
        let mut d = doc();
        let st = CharStyle { font_family: name.into(), size: 18.0, ..CharStyle::default() };
        let n = text(&mut d, "Hello", st);
        let id = add(&mut d, n);
        prop(&one(&d, id, &CssOptions::default()), "font-family").map(str::to_string)
    };
    // Source Sans 3 is a sans face; an unknown family gets the same default; a generic family stands alone.
    assert_eq!(family("Source Sans 3").as_deref(), Some("'Source Sans 3', sans-serif"));
    assert_eq!(family("No Such Font").as_deref(), Some("'No Such Font', sans-serif"));
    assert_eq!(family("serif").as_deref(), Some("serif"));
}

#[test]
fn font_family_with_quote_or_backslash_is_escaped() {
    for (family, want) in
        [("Bob's Font", r"'Bob\'s Font', sans-serif"), (r"Back\slash Font", r"'Back\\slash Font', sans-serif"), ("Bob's", r"'Bob\'s', sans-serif")]
    {
        let mut d = doc();
        let st = CharStyle { font_family: family.into(), size: 18.0, ..CharStyle::default() };
        let n = text(&mut d, "Hello", st);
        let id = add(&mut d, n);
        let r = one(&d, id, &CssOptions::default());
        assert_eq!(prop(&r, "font-family"), Some(want));
    }
}
