//! A clip round all the art of a layer's sublayers opens as the clipping path of that layer, and other
//! clips round the art of several layers as clip groups.

use std::sync::Arc;

use craft_geom::{Rect, shapes};
use kurbo::Shape;
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, LayerColor, Node, NodeKind};
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with_catalog};

use crate::tests_import_fidelity::stream;
use crate::*;

const RED: Color = Color::Rgb { r: 1.0, g: 0.0, b: 0.0 };
const GREEN: Color = Color::Rgb { r: 0.0, g: 1.0, b: 0.0 };
const BLUE: Color = Color::Rgb { r: 0.0, g: 0.0, b: 1.0 };

fn color_name(paint: Option<&Paint>) -> &'static str {
    match paint.and_then(|p| p.color()) {
        Some(c) if c == RED => "red",
        Some(c) if c == GREEN => "green",
        Some(c) if c == BLUE => "blue",
        Some(_) => "other",
        None => "-",
    }
}

/// The rows of `nodes` in paint order, each with its depth: layers with their name and what is not the
/// default of them, clip groups, and paths with their fill and stroke.
fn rows(nodes: &[Arc<Node>], depth: usize, out: &mut Vec<String>) {
    for n in nodes {
        let look = &n.appearance;
        let paint = format!("{}/{}", color_name(look.fill().map(|f| &f.paint)), color_name(look.stroke().map(|s| &s.paint)));
        out.push(match &n.kind {
            NodeKind::Layer { clip, .. } => {
                let marks = [(*clip, " clipping"), (!n.visible, " hidden"), (n.locked, " locked")];
                let marks: String = marks.into_iter().filter(|(on, _)| *on).map(|(_, mark)| mark).collect();
                format!("{depth} {}{marks}", n.name.as_deref().unwrap_or_default())
            }
            NodeKind::Group { clip: true, .. } => format!("{depth} clip group"),
            NodeKind::Path { clipping: true, .. } => format!("{depth} clip {paint}"),
            _ => format!("{depth} {paint}"),
        });
        rows(n.children().map_or(&[], |c| c.as_slice()), depth + 1, out);
    }
}

fn layer_rows(d: &Document) -> Vec<String> {
    let mut out = vec![];
    rows(&d.layers, 0, &mut out);
    out
}

fn layer(d: &mut Document, name: &str, children: Vec<Node>) -> Node {
    let mut l = Node::layer(d.alloc_id(), name, LayerColor::Preset(0));
    if let NodeKind::Layer { children: c, .. } = &mut l.kind {
        c.extend(children.into_iter().map(Arc::new));
    }
    l
}

/// A layer that clips `children` to an oval in `bounds` with the look `look`.
fn clipping_layer(d: &mut Document, name: &str, bounds: Rect, look: Appearance, mut children: Vec<Node>) -> Node {
    let mut oval = Node::path(d.alloc_id(), shapes::ellipse(bounds), look);
    oval.set_clipping_path(true);
    children.insert(0, oval);
    let mut l = layer(d, name, children);
    if let NodeKind::Layer { clip, .. } = &mut l.kind {
        *clip = true;
    }
    l
}

fn square(d: &mut Document, x: f64, c: Color) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 10.0, x + 30.0, 40.0)), Appearance::basic(Paint::solid(c), Paint::None, 0.0))
}

/// The rows of a document of `main` alone, written with PDF layers and opened again.
fn reopened(mut d: Document, main: Node) -> Vec<String> {
    d.layers.push(main.into());
    let settings: PdfSettings = serde_json::from_value(json!({"createLayers": true})).unwrap();
    let r = export_with_report(&d, &PdfOptions { settings, ..Default::default() }).unwrap();
    layer_rows(&import(&r.bytes).unwrap())
}

fn empty() -> Document {
    let mut d = Document::new(200.0, 100.0);
    d.layers.clear();
    d
}

/// The fill and the stroke of the clipping path come back on it, and nested, hidden and locked sublayers
/// as they were, without clip groups.
#[test]
fn a_clipping_layer_with_sublayers_opens_clipping() {
    let looks = [
        (Appearance::default(), "1 clip -/-"),
        (Appearance::basic(Paint::solid(GREEN), Paint::None, 0.0), "1 clip green/-"),
        (Appearance::basic(Paint::None, Paint::solid(RED), 2.0), "1 clip -/red"),
        (Appearance::basic(Paint::solid(GREEN), Paint::solid(RED), 2.0), "1 clip green/red"),
    ];
    for (look, clip) in looks {
        let mut d = empty();
        let art = vec![square(&mut d, 40.0, BLUE)];
        let deep = layer(&mut d, "Deep", art);
        let below = vec![square(&mut d, 15.0, RED), deep];
        let below = layer(&mut d, "Below", below);
        let art = vec![square(&mut d, 60.0, BLUE)];
        let mut hidden = layer(&mut d, "Hidden", art);
        hidden.visible = false;
        let art = vec![square(&mut d, 80.0, GREEN)];
        let mut locked = layer(&mut d, "Locked", art);
        locked.locked = true;
        let main = clipping_layer(&mut d, "Main", Rect::new(20.0, 5.0, 100.0, 45.0), look, vec![below, hidden, locked]);
        let expected =
            ["0 Main clipping", clip, "1 Below", "2 red/-", "2 Deep", "3 blue/-", "1 Hidden hidden", "2 blue/-", "1 Locked locked", "2 green/-"];
        assert_eq!(reopened(d, main), expected, "{clip}");
    }
}

/// A clipping layer in another one, and art of the outer layer itself in its clip.
#[test]
fn a_clipping_layer_in_a_clipping_layer_opens_clipping_too() {
    let mut d = empty();
    let art = vec![square(&mut d, 15.0, RED)];
    let a = layer(&mut d, "A", art);
    let art = vec![square(&mut d, 60.0, BLUE)];
    let b = layer(&mut d, "B", art);
    let inner = clipping_layer(&mut d, "Inner", Rect::new(20.0, 5.0, 80.0, 45.0), Appearance::default(), vec![a, b]);
    let own = square(&mut d, 100.0, GREEN);
    let outer = clipping_layer(&mut d, "Outer", Rect::new(10.0, 8.0, 120.0, 42.0), Appearance::default(), vec![own, inner]);
    let expected = ["0 Outer clipping", "1 clip -/-", "1 green/-", "1 Inner clipping", "2 clip -/-", "2 A", "3 red/-", "2 B", "3 blue/-"];
    assert_eq!(reopened(d, outer), expected);
}

/// A page that draws `content` with the gradient `/Sh` and the groups "P", "A" and "B" as `/MC0`, `/MC1`
/// and `/MC2`, listed as `order`, where `{0}`, `{1}` and `{2}` stand for them. The state `/Half` halves
/// the opacity of the form `/Outline`, a transparency group that strokes [`TRIANGLE`] in green.
fn page_document(content: &str, order: &str) -> Document {
    page_with_groups(content, order, "")
}

/// [`page_document`] where `/Knockout` is a knockout group that draws `/Plain` alone, a transparency group
/// that draws `plain`.
fn page_with_groups(content: &str, order: &str, plain: &str) -> Document {
    let refs = [0, 1, 2].map(|i| format!("{} 0 R", first_extra(1) + i));
    let order = refs.iter().enumerate().fold(order.to_string(), |s, (i, r)| s.replace(&format!("{{{i}}}"), r));
    let objs = ["P", "A", "B"].map(|name| format!("<< /Type /OCG /Name ({name}) >>"));
    let shading = "/Shading << /Sh << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Extend [true true] \
                   /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >>";
    let [outline, knockout, plain_group] = [3, 4, 5].map(|i| format!("{} 0 R", first_extra(1) + i));
    let forms = format!("/Outline {outline} /Knockout {knockout} /Plain {plain_group}");
    let states = format!("/ExtGState << /Half << /ca 0.5 >> >> /XObject << {forms} >>");
    let resources = format!("/Properties << /MC0 {} /MC1 {} /MC2 {} >> {shading} {states}", refs[0], refs[1], refs[2]);
    let drawn = format!("0 1 0 RG {TRIANGLE} S");
    let outline = format!(
        "<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency >> /Length {} >>\nstream\n{drawn}\nendstream",
        drawn.len()
    );
    let group = |flags: &str, content: &str| {
        let dict = format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency {flags} >>");
        stream(&format!("{dict} /Resources << {resources} >>"), content)
    };
    let (knockout, plain) = (group("/K true", "/Plain Do"), group("", plain));
    let catalog = format!("/OCProperties << /OCGs [{}] /D << /Order {order} >> >> ", refs.join(" "));
    let page = PdfPage { resources, ..PdfPage::new(100.0, 100.0, content) };
    import(&pdf_with_catalog(&[page], &[&objs[0], &objs[1], &objs[2], &outline, &knockout, &plain], &catalog, None)).unwrap()
}

/// The rows of [`page_document`].
fn opened(content: &str, order: &str) -> Vec<String> {
    layer_rows(&page_document(content, order))
}

/// A triangle, and the operators that clip to it and to one inside it.
const TRIANGLE: &str = "10 10 m 90 10 l 50 90 l h";
const CLIP: &str = "q 10 10 m 90 10 l 50 90 l h W n";
const INNER_CLIP: &str = "q 30 10 m 70 10 l 50 60 l h W n";
const RED_ON_A: &str = "/OC /MC1 BDC 1 0 0 rg 10 5 30 30 re f EMC";
const BLUE_ON_B: &str = "/OC /MC2 BDC 0 0 1 rg 50 5 30 30 re f EMC";
const SUBLAYERS: &str = "[{0} [{1} {2}]]";

/// The clip of a layer's sublayers can start in the marked content of that layer or outside all of it.
#[test]
fn one_clip_round_the_sublayers_of_a_layer_is_its_clipping_path() {
    let expected = ["0 P clipping", "1 clip -/-", "1 A", "2 red/-", "1 B", "2 blue/-"];
    assert_eq!(opened(&format!("/OC /MC0 BDC {CLIP} {RED_ON_A} {BLUE_ON_B} Q EMC"), SUBLAYERS), expected, "in the layer");
    assert_eq!(opened(&format!("{CLIP} {RED_ON_A} {BLUE_ON_B} Q"), SUBLAYERS), expected, "outside every layer");
    let stroked = opened(&format!("/OC /MC0 BDC {CLIP} {RED_ON_A} {BLUE_ON_B} Q 0 1 0 RG {TRIANGLE} S EMC"), SUBLAYERS);
    assert_eq!(stroked, ["0 P clipping", "1 clip -/green", "1 A", "2 red/-", "1 B", "2 blue/-"], "with a stroke over it");
}

/// A knockout group that holds one plain group, whose see-through objects overlap, adds nothing to the page and
/// goes. A clip of its layer round the art of one sublayer or of two is the clipping path of the layer too.
#[test]
fn a_clip_of_a_knockout_group_that_goes_is_the_clipping_path_of_its_layer() {
    let both_on_a = "/OC /MC1 BDC 1 0 0 rg 10 5 30 30 re f 0 0 1 rg 30 5 30 30 re f EMC";
    let blue_on_b = "/OC /MC2 BDC 0 0 1 rg 30 5 30 30 re f EMC";
    let one = ["0 P clipping", "1 clip -/-", "1 A", "2 red/-", "2 blue/-"];
    let two = ["0 P clipping", "1 clip -/-", "1 A", "2 red/-", "1 B", "2 blue/-"];
    for (art, order, expected) in [(both_on_a.to_string(), "[{0} [{1}]]", &one[..]), (format!("{RED_ON_A} {blue_on_b}"), SUBLAYERS, &two[..])] {
        let plain = format!("/Half gs {CLIP} {art} Q");
        let d = page_with_groups("/OC /MC0 BDC /Knockout Do EMC", order, &plain);
        assert_eq!(layer_rows(&d), expected, "{art}");
    }
}

/// A layer with a sublayer between its own overlapping art, in one clip round all of it, opens clipping
/// with that art below and above the sublayer. The fill and the stroke of the clip's outline, the lowest
/// and the topmost art of the layer, go on the clipping path.
#[test]
fn a_clipping_layer_with_a_sublayer_between_its_own_art_opens_clipping() {
    let blue_on_a = "/OC /MC1 BDC 0 0 1 rg 40 10 30 30 re f EMC";
    let (red, green) = ("1 0 0 rg 20 10 30 30 re f", "0 1 0 rg 60 10 30 30 re f");
    let page =
        |below: &str, above: &str, stroke: &str| opened(&format!("/OC /MC0 BDC {CLIP} {below} {blue_on_a} {above} Q {stroke} EMC"), "[{0} [{1}]]");
    let expected = ["0 P clipping", "1 clip -/-", "1 red/-", "1 A", "2 blue/-", "1 green/-"];
    assert_eq!(page(red, green, ""), expected, "own art below and above the sublayer");
    let filled = format!("0 1 0 rg {TRIANGLE} f");
    let stroked = format!("0 1 0 RG {TRIANGLE} S");
    let expected = ["0 P clipping", "1 clip green/green", "1 A", "2 blue/-", "1 red/-"];
    assert_eq!(page(&filled, red, &stroked), expected, "the outline of the clip filled below the sublayer and stroked over it");
}

/// One clipping path has one opacity, so a fill of another opacity than the stroke stays art under it.
#[test]
fn a_fill_and_a_stroke_of_two_opacities_are_not_both_on_the_clipping_path() {
    let page = |stroke: &str| format!("/OC /MC0 BDC {CLIP} 0 0 1 rg {TRIANGLE} f {RED_ON_A} {BLUE_ON_B} Q {stroke} EMC");
    let d = page_document(&page("/Outline Do"), SUBLAYERS);
    assert_eq!(layer_rows(&d), ["0 P clipping", "1 clip blue/green", "1 A", "2 red/-", "1 B", "2 blue/-"], "one opacity");
    let d = page_document(&page("/Half gs /Outline Do"), SUBLAYERS);
    assert_eq!(layer_rows(&d), ["0 P clipping", "1 clip -/green", "1 blue/-", "1 A", "2 red/-", "1 B", "2 blue/-"], "two opacities");
    let opacities: Vec<f32> = d.layers[0].children().unwrap().iter().take(2).map(|n| n.opacity).collect();
    assert_eq!(opacities, [0.5, 1.0]);
}

/// Gradients that fill the clip of the sublayers are rectangles under the clipping path of the layer, and
/// each is a path in the shape of the clip where the layer does not open clipping.
#[test]
fn gradients_that_fill_the_clip_of_the_sublayers_stay_under_it() {
    let filled = "/OC /MC1 BDC /Sh sh EMC /OC /MC2 BDC /Sh sh EMC";
    // How much of its box each gradient fills.
    let shares = |d: &Document| {
        let mut shares = vec![];
        d.walk(|n| {
            if let (Some(Paint::Gradient(_)), Some(path)) = (n.appearance.fill().map(|f| &f.paint), n.path_data()) {
                let path = path.to_bezpath();
                shares.push((path.area().abs() / path.bounding_box().area() * 100.0).round());
            }
        });
        shares
    };
    let d = page_document(&format!("/OC /MC0 BDC {CLIP} {filled} Q EMC"), SUBLAYERS);
    assert_eq!(layer_rows(&d), ["0 P clipping", "1 clip -/-", "1 A", "2 -/-", "1 B", "2 -/-"]);
    assert_eq!(shares(&d), [100.0, 100.0]);
    let d = page_document(&format!("{CLIP} {filled} Q"), "[{0} [{1}] {2}]");
    assert_eq!(layer_rows(&d), ["0 P", "1 A", "2 -/-", "0 B", "1 -/-"]);
    assert_eq!(shares(&d), [50.0, 50.0]);

    let d = page_document(&format!("/OC /MC0 BDC {CLIP} /Sh sh {RED_ON_A} {BLUE_ON_B} Q EMC"), SUBLAYERS);
    assert_eq!(layer_rows(&d), ["0 P clipping", "1 clip -/-", "1 -/-", "1 A", "2 red/-", "1 B", "2 blue/-"]);
    assert!(d.layers[0].children().unwrap()[0].appearance.items.is_empty());
    assert_eq!(shares(&d), [100.0]);

    // The sides and bottom of the rectangular clip cut the sublayers' art.
    let d = page_document(&format!("/OC /MC0 BDC q 20 10 50 80 re W n /Sh sh {RED_ON_A} {BLUE_ON_B} Q EMC"), SUBLAYERS);
    assert_eq!(layer_rows(&d), ["0 P clipping", "1 clip -/-", "1 A", "2 red/-", "1 B", "2 blue/-"]);
    assert_eq!(shares(&d), [100.0]);
}

#[test]
fn a_clip_that_is_not_round_just_the_sublayers_of_a_layer_stays_in_clip_groups() {
    let a = ["1 A", "2 clip group", "3 clip -/-", "3 red/-"];
    let b = ["1 B", "2 clip group", "3 clip -/-", "3 blue/-"];
    let both = [&["0 P"][..], &a, &b].concat();
    let cases = [
        (
            "round one sublayer of two",
            format!("/OC /MC0 BDC {CLIP} {RED_ON_A} Q {BLUE_ON_B} EMC"),
            SUBLAYERS,
            [&["0 P"][..], &a, &["1 B", "2 blue/-"]].concat(),
        ),
        ("one clip for each sublayer", format!("/OC /MC0 BDC {CLIP} {RED_ON_A} Q {INNER_CLIP} {BLUE_ON_B} Q EMC"), SUBLAYERS, both.clone()),
        (
            "art of the layer outside the clip",
            format!("/OC /MC0 BDC {CLIP} {RED_ON_A} {BLUE_ON_B} Q 0 1 0 rg 40 60 5 5 re f EMC"),
            SUBLAYERS,
            [&both[..], &["1 green/-"]].concat(),
        ),
        (
            "the outline of the clip stroked under its art",
            format!("/OC /MC0 BDC 0 1 0 RG {TRIANGLE} S {CLIP} {RED_ON_A} {BLUE_ON_B} Q EMC"),
            SUBLAYERS,
            [&["0 P", "1 -/green"][..], &a, &b].concat(),
        ),
        (
            "another outline than the clip's stroked over it",
            format!("/OC /MC0 BDC {CLIP} {RED_ON_A} {BLUE_ON_B} Q 0 1 0 RG 40 60 m 45 60 l 42 65 l h S EMC"),
            SUBLAYERS,
            [&both[..], &["1 -/green"]].concat(),
        ),
        (
            "an outline a little beside the clip's stroked over it",
            format!("/OC /MC0 BDC {CLIP} {RED_ON_A} {BLUE_ON_B} Q 0 1 0 RG 10.01 10 m 90 10 l 50 90 l h S EMC"),
            SUBLAYERS,
            [&both[..], &["1 -/green"]].concat(),
        ),
        (
            "the outline of the clip stroked over it in a sublayer",
            format!("/OC /MC0 BDC {CLIP} {RED_ON_A} {BLUE_ON_B} Q /OC /MC2 BDC 0 1 0 RG {TRIANGLE} S EMC EMC"),
            SUBLAYERS,
            [&both[..], &["2 -/green"]].concat(),
        ),
        (
            "two clips round both sublayers, one in the other",
            format!("/OC /MC0 BDC {CLIP} {INNER_CLIP} {RED_ON_A} {BLUE_ON_B} Q Q EMC"),
            SUBLAYERS,
            vec![
                "0 P",
                "1 A",
                "2 clip group",
                "3 clip -/-",
                "3 clip group",
                "4 clip -/-",
                "4 red/-",
                "1 B",
                "2 clip group",
                "3 clip -/-",
                "3 clip group",
                "4 clip -/-",
                "4 blue/-",
            ],
        ),
        (
            "a clip round one sublayer in the clip round both",
            format!("/OC /MC0 BDC {CLIP} {RED_ON_A} {INNER_CLIP} {BLUE_ON_B} Q Q EMC"),
            SUBLAYERS,
            [&["0 P"][..], &a, &["1 B", "2 clip group", "3 clip -/-", "3 clip group", "4 clip -/-", "4 blue/-"]].concat(),
        ),
        (
            "from one sublayer's content into the other's",
            format!("/OC /MC0 BDC /OC /MC1 BDC {CLIP} 1 0 0 rg 10 5 30 30 re f EMC /OC /MC2 BDC 0 0 1 rg 50 5 30 30 re f Q EMC EMC"),
            SUBLAYERS,
            both.clone(),
        ),
        (
            "from the layer's own content into a sublayer's",
            format!("/OC /MC0 BDC {CLIP} {RED_ON_A} /OC /MC2 BDC 0 0 1 rg 50 5 30 30 re f Q EMC EMC"),
            SUBLAYERS,
            both,
        ),
        (
            "round art of another layer too",
            format!("{CLIP} {RED_ON_A} {BLUE_ON_B} Q"),
            "[{0} [{1}] {2}]",
            [&["0 P"][..], &a, &["0 B", "1 clip group", "2 clip -/-", "2 blue/-"]].concat(),
        ),
    ];
    for (what, content, order, expected) in cases {
        assert_eq!(opened(&content, order), expected, "{what}");
    }
}
