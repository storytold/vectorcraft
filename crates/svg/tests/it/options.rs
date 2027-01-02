//! SVG Options across each other: every styling, id mode and tspan mode reads back, and linked
//! images are named after their bytes (and are formats browsers show).

use std::sync::Arc;

use craft_geom::{Affine, FillRule, Point, Rect, shapes};
use craft_svg::tree::usvg::roxmltree;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{
    Appearance, AppearanceItem, CharStyle, Document, ImageBlob, ImageObject, Node, NodeKind, TextKind, TextObject, TextRun, Variable, VariableKind,
};
use vectorcraft_svg::{ExportOptions, ImageMode, ObjectIds, Styling, export, export_full, import};

/// A red rectangle with an awkward name, point type and area type of two paragraphs each.
fn doc() -> Document {
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    let red = Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::BLACK), 2.0);
    let mut a = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)), red);
    a.name = Some("A \"quoted\" & <odd> 100%".into());
    d.insert(Some(l), usize::MAX, a).unwrap();
    let st = CharStyle { size: 12.0, font_family: "Source Sans 3".into(), fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
    let mut t = TextObject::point(Point::new(20.0, 120.0), "", st.clone());
    t.runs = vec![TextRun { text: "one two\nthree".into(), style: st.clone(), inline: None }];
    let i = d.alloc_id();
    d.insert(Some(l), usize::MAX, Node::new(i, NodeKind::Text(Box::new(t.clone())))).unwrap();
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 60.0)) };
    t.xf = Affine::translate((20.0, 140.0));
    t.runs = vec![TextRun { text: "para one\npara two".into(), style: st, inline: None }];
    let i = d.alloc_id();
    d.insert(Some(l), usize::MAX, Node::new(i, NodeKind::Text(Box::new(t)))).unwrap();
    d
}

/// A text variable names the element of its type. Type without characters is not in the file, and its
/// variable names no element.
#[test]
fn a_variable_of_type_that_is_left_out_names_no_element() {
    let mut d = Document::new(300.0, 200.0);
    let layer = d.layers[0].id;
    for (name, text) in [("Empty", ""), ("Full", "Alice")] {
        let style = CharStyle { font_family: "Source Sans 3".into(), fill: Paint::None, ..CharStyle::default() };
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 120.0), text, style))));
        n.appearance = Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::BLACK), 2.0).into();
        let id = d.insert(Some(layer), usize::MAX, n).unwrap();
        d.variables.variables.push(Variable { name: name.into(), kind: VariableKind::Text });
        assert!(d.variables.bind(id, name));
    }
    let svg = export(&d, &ExportOptions { variable_data: true, ..Default::default() });
    let xml = roxmltree::Document::parse(&svg).unwrap();
    let variables = xml.descendants().filter(|n| n.tag_name().name() == "variable");
    let named: Vec<_> = variables.map(|n| (n.attribute("varName").unwrap(), n.attribute("docRef"))).collect();
    let [("Empty", None), ("Full", Some(element))] = named[..] else { panic!("{named:?}: {svg}") };
    let id = element.strip_prefix("id('").and_then(|id| id.strip_suffix("')")).unwrap();
    assert_eq!(xml.descendants().filter(|n| n.attribute("id") == Some(id)).count(), 1, "{element}: {svg}");
}

/// A large palette should create one class per distinct declaration, preserving first-use
/// numbers even when earlier styles recur after hundreds of others.
#[test]
fn many_css_styles_preserve_first_use_numbers() {
    let mut d = Document::new(300.0, 10.0);
    let layer = d.layers[0].id;
    let colors = (0u16..256).chain([0, 128, 255]);
    for (x, color) in colors.enumerate() {
        let x = x as f64;
        let appearance = Appearance::basic(Paint::solid(Color::rgb8(color as u8, 31, 63)), Paint::None, 0.0);
        let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 0.5, 1.0)), appearance);
        d.insert(Some(layer), usize::MAX, n).unwrap();
    }

    for (styling, definition_marker) in [(Styling::InternalCss, ".cls-"), (Styling::StyleEntities, "<!ENTITY st")] {
        let svg = export(&d, &ExportOptions { styling, ..Default::default() });
        let paths: Vec<_> = svg.lines().filter(|line| line.contains("<rect ")).collect();
        assert_eq!(paths.len(), 259, "{styling:?}");
        for (i, path) in paths.iter().enumerate() {
            let number = if i < 256 { i + 1 } else { [1, 129, 256][i - 256] };
            let expected = if styling == Styling::InternalCss { format!("class=\"cls-{number}\"") } else { format!("style=\"&st{number};\"") };
            assert!(path.contains(&expected), "path {i} should reference {expected}: {path}");
        }
        assert_eq!(svg.matches(definition_marker).count(), 256, "{styling:?}");
    }
}

#[test]
fn every_combination_reads_back() {
    let d = doc();
    for styling in [Styling::PresentationAttributes, Styling::InlineStyle, Styling::StyleEntities, Styling::InternalCss] {
        for object_ids in [ObjectIds::LayerNames, ObjectIds::Minimal, ObjectIds::Unique] {
            for (fewer_tspans, minify) in [(false, false), (true, true)] {
                let o = ExportOptions { styling, object_ids, fewer_tspans, minify, ..Default::default() };
                let s = export(&d, &o);
                let back = import(&s).unwrap_or_else(|e| panic!("{o:?}: {e}\n{s}"));
                let mut red = false;
                back.walk(|n| {
                    red |= n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if f.paint == Paint::solid(Color::rgb8(255, 0, 0))));
                });
                assert!(red, "{o:?}: the fill came back\n{s}");
                // Paragraph breaks are new lines, never characters in a line.
                assert!(!s.contains("\n</tspan>") && !s.contains("two\n"), "{o:?}\n{s}");
            }
        }
    }
}

/// A document with one embedded image under `key`.
fn image_doc(key: &str, bytes: Vec<u8>) -> Document {
    let mut d = Document::new(100.0, 100.0);
    d.images.insert(key.into(), ImageBlob::new("image/png", bytes));
    let l = d.layers[0].id;
    let im = ImageObject { key: key.into(), width: 2, height: 2, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    let n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    d.insert(Some(l), usize::MAX, n).unwrap();
    d
}

/// The decimals limit where a photo is placed, not how large it is: 3000 pixels scaled down to
/// 100 pt stay 100 pt wide.
#[test]
fn a_scaled_down_photo_keeps_its_size_with_few_decimals() {
    let mut d = image_doc("photo", vec![1, 2, 3]);
    let id = d.layers[0].children().unwrap()[0].id;
    let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind else { panic!() };
    (im.width, im.height, im.xf) = (3000, 2000, Affine::translate((20.0, 10.0)) * Affine::rotate(0.3) * Affine::scale(100.0 / 3000.0));
    for decimals in 1..=3 {
        let s = export(&d, &ExportOptions { decimals, ..Default::default() });
        let m = s.split_once("matrix(").and_then(|(_, m)| m.split_once(')')).unwrap().0;
        let m: Vec<f64> = m.split(' ').map(|v| v.parse().unwrap()).collect();
        let width = 3000.0 * m[0].hypot(m[1]);
        assert!((width - 100.0).abs() <= 10f64.powi(-i32::from(decimals)), "{decimals} decimals: {width} pt wide\n{s}");
    }
}

#[test]
fn linked_images_are_named_after_their_bytes() {
    let link = ExportOptions { images: ImageMode::Link, ..Default::default() };
    // Keys such as "raster-1" repeat across documents: two exports into one folder must not clash.
    let a = export_full(&image_doc("raster-1", vec![1, 2, 3]), &link, None);
    let b = export_full(&image_doc("raster-1", vec![4, 5, 6]), &link, None);
    assert_eq!((a.linked.len(), b.linked.len()), (1, 1));
    assert_ne!(a.linked[0].name, b.linked[0].name);
    assert!(a.linked[0].name.ends_with(".png") && a.svg.contains(&format!("href=\"{}\"", a.linked[0].name)), "{}", a.svg);
    // The same bytes under another key are the same file.
    assert_eq!(export_full(&image_doc("other", vec![1, 2, 3]), &link, None).linked[0].name, a.linked[0].name);
}

#[test]
fn cmyk_tiffs_are_written_as_png() {
    let inks = vectorcraft_doc::cmyk::Inks::new(2, 2, [0u8, 0, 0, 0].repeat(4)).unwrap();
    let mut d = image_doc("cmyk", vec![]);
    d.images.insert("cmyk".into(), ImageBlob::cmyk_tiff(&inks).unwrap());
    // Browsers don't show TIFF: embedded and linked images are PNG.
    assert!(export(&d, &ExportOptions::default()).contains("href=\"data:image/png;base64,"));
    let linked = export_full(&d, &ExportOptions { images: ImageMode::Link, ..Default::default() }, None);
    assert!(linked.linked[0].name.ends_with(".png"), "{}", linked.linked[0].name);
}

/// Internal CSS also writes the fill and stroke as presentation attributes, which the style rules
/// override: a reader that skips `<style>` leaves an unfilled shape and a hole unpainted, draws
/// strokes, and paints a filled shape in its color and opacity, not in the initial opaque black
/// fill. The opacity of a stroke written as a group (a line with its arrowhead, brush art) and of
/// an object stays too, and kept hidden art stays hidden. A reader of the style sheet draws what
/// presentation attributes draw (#10564).
#[test]
fn internal_css_paint_reads_without_the_style_sheet() {
    use craft_svg::tree::draw::resvg;
    use vectorcraft_doc::{Arrowhead, FillLayer, StrokeLayer};
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    let stroke = StrokeLayer { opacity: 0.5, ..StrokeLayer::new(Paint::solid(Color::rgb8(0, 0, 255)), 6.0) };
    let outline = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() };
    let filled = |color: Color, opacity: f32| {
        let fill = FillLayer { opacity, ..FillLayer::new(Paint::solid(color)) };
        Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() }
    };
    // The stroke is under the fill, which covers its inner half (`paint-order`).
    let mut red = filled(Color::rgb8(255, 0, 0), 1.0);
    red.items.insert(0, AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::rgb8(0, 0, 255)), 6.0)));
    let faded = filled(Color::rgb8(255, 0, 0), 0.25);
    for (r, a) in [(Rect::new(10.0, 10.0, 60.0, 60.0), outline), (Rect::new(70.0, 70.0, 90.0, 90.0), red), (Rect::new(70.0, 10.0, 90.0, 30.0), faded)]
    {
        let n = Node::path(d.alloc_id(), shapes::rectangle(r), a);
        d.insert(Some(l), usize::MAX, n).unwrap();
    }
    // A green frame: both rectangles run the same way, so only the even-odd rule leaves the hole.
    let children = [Rect::new(10.0, 70.0, 40.0, 95.0), Rect::new(18.0, 76.0, 32.0, 89.0)]
        .map(|r| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::default())));
    let mut frame = Node::new(d.alloc_id(), NodeKind::Compound { children: children.to_vec(), rule: FillRule::EvenOdd });
    frame.appearance = filled(Color::rgb8(0, 255, 0), 1.0).into();
    d.insert(Some(l), usize::MAX, frame).unwrap();
    // Faded strokes written as groups: a line with its arrowhead, and brush art.
    let faded_line = |width: f64| StrokeLayer { opacity: 0.5, ..StrokeLayer::new(Paint::solid(Color::rgb8(0, 0, 255)), width) };
    let arrow = StrokeLayer { end_arrow: Some(Arrowhead::Triangle), ..faded_line(4.0) };
    let brush = StrokeLayer { brush: Some("Tapered Stroke".into()), ..faded_line(4.0) };
    for (stroke, from, to) in [(arrow, (68.0, 50.0), (92.0, 50.0)), (brush, (5.0, 3.0), (95.0, 3.0))] {
        let line = shapes::line(Point::new(from.0, from.1), Point::new(to.0, to.1));
        let n = Node::path(d.alloc_id(), line, Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() });
        d.insert(Some(l), usize::MAX, n).unwrap();
    }
    // A black object at half opacity, and a hidden one inside the unfilled shape.
    let black = |id, r| Node::path(id, shapes::rectangle(r), filled(Color::rgb8(0, 0, 0), 1.0));
    let mut half = black(d.alloc_id(), Rect::new(45.0, 70.0, 60.0, 95.0));
    half.opacity = 0.5;
    d.insert(Some(l), usize::MAX, half).unwrap();
    let mut hidden = black(d.alloc_id(), Rect::new(18.0, 18.0, 28.0, 28.0));
    hidden.visible = false;
    d.insert(Some(l), usize::MAX, hidden).unwrap();
    let render = |svg: &str| {
        let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).expect("parse");
        let mut pm = resvg::tiny_skia::Pixmap::new(100, 100).unwrap();
        pm.fill(resvg::tiny_skia::Color::WHITE);
        resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pm.as_mut());
        pm
    };
    let at = |pm: &resvg::tiny_skia::Pixmap, x: u32, y: u32| pm.pixel(x, y).map(|p| [p.red(), p.green(), p.blue()]).unwrap();
    let css = export(&d, &ExportOptions { styling: Styling::InternalCss, hidden_layers: true, ..Default::default() });
    let (start, end) = (css.find("<style").expect("a style sheet"), css.find("</style>").expect("its end") + "</style>".len());
    let bare = render(&format!("{}{}", &css[..start], &css[end..]));
    let [r, g, b] = at(&bare, 35, 35);
    assert!(r > 240 && g > 240 && b > 240, "the unfilled shape stays unpainted: {:?}", [r, g, b]);
    let [r, g, b] = at(&bare, 80, 80);
    assert!(r > 200 && g < 60 && b < 60, "the filled shape keeps its color: {:?}", [r, g, b]);
    let [r, g, b] = at(&bare, 80, 20);
    assert!(r > 200 && g > 150 && b > 150, "the faded fill keeps its opacity: {:?}", [r, g, b]);
    let [r, g, b] = at(&bare, 14, 82);
    assert!(r < 60 && g > 200 && b < 60, "the frame keeps its color: {:?}", [r, g, b]);
    let [r, g, b] = at(&bare, 25, 82);
    assert!(r > 240 && g > 240 && b > 240, "the frame's hole stays unpainted: {:?}", [r, g, b]);
    let [r, g, b] = at(&bare, 10, 35);
    assert!(b > 240 && r > 90 && r < 165 && g > 90 && g < 165, "the faded stroke is drawn: {:?}", [r, g, b]);
    let [r, g, b] = at(&bare, 73, 50);
    assert!(b > 240 && r > 90 && r < 165 && g > 90 && g < 165, "the line with an arrowhead keeps its opacity: {:?}", [r, g, b]);
    let [r, g, b] = at(&bare, 52, 82);
    assert!(r > 90 && r < 165 && g == r && b == r, "the object keeps its opacity: {:?}", [r, g, b]);
    let [r, g, b] = at(&bare, 23, 23);
    assert!(r > 240 && g > 240 && b > 240, "the hidden object stays hidden: {:?}", [r, g, b]);
    let plain = render(&export(&d, &ExportOptions { hidden_layers: true, ..Default::default() }));
    assert!(bare.data() == plain.data(), "without the style sheet, the picture presentation attributes give");
    assert!(render(&css).data() == plain.data(), "with the style sheet, the picture presentation attributes give");
}
