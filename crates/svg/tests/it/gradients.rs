//! Gradient defs: text gradients span the laid-out text, stroke gradients the stroked area,
//! identical gradients share a def named after their swatch, and midpoints survive re-import.

use craft_geom::{Point, Rect, shapes};
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientSpread, GradientStop, Paint};
use vectorcraft_doc::{Appearance, CharStyle, Document, Node, NodeKind, TextObject};
use vectorcraft_svg::{ExportOptions, export, import};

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

/// A later element with the `xml:id` that a gradient has ends the links to that id, so `y` takes its
/// spread from `z`. An object with an empty `id` in another namespace before it gets another id on
/// import: the gradients then link in a circle that `a` links into, and `y`, which has the stops,
/// takes no spread.
#[test]
fn a_later_xml_id_ends_the_links_while_the_element_keeps_it() {
    for (last, spread) in [
        ("<rect xml:id='x'/>", GradientSpread::Reflect),
        ("<circle xml:id='x' r='1'/>", GradientSpread::Reflect),
        ("<circle q:id='' xml:id='x' r='1' xmlns:q='urn:test'/>", GradientSpread::Pad),
    ] {
        let svg = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='20' height='20'><defs><linearGradient id='a' href='#y'/><linearGradient id='x' href='#y'/>\
             <linearGradient id='y' href='#z'><stop stop-color='#f00'/><stop offset='1' stop-color='#00f'/></linearGradient>\
             <linearGradient id='z' href='#x' spreadMethod='reflect'/>{last}</defs><rect width='10' height='10' fill='url(#y)'/></svg>"
        );
        let read = imported_gradients(&svg);
        assert_eq!(read.len(), 1, "{last}");
        assert_eq!((read[0].stops.len(), read[0].spread), (2, spread), "{last}");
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
