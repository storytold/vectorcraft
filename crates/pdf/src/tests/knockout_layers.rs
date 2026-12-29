//! The sublayers of a layer whose members knock each other out, as PDF layers that a reader turns on
//! and off.

use std::collections::HashSet;
use std::sync::Arc;

use craft::pdf::syntax::Pdf;
use craft::pdf::syntax::object::{Dict, Object};
use craft_geom::{Rect, shapes};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{Appearance, Document, Knockout, LayerColor, Node};

use super::blend::warped_pieces;
use crate::*;

const RED: Color = Color::Rgb { r: 1.0, g: 0.0, b: 0.0 };
const GREEN: Color = Color::Rgb { r: 0.0, g: 1.0, b: 0.0 };
const BLUE: Color = Color::Rgb { r: 0.0, g: 0.0, b: 1.0 };

/// A 30 pt square with its left edge at `x`.
fn square(d: &mut Document, x: f64, color: Color) -> Node {
    let square = shapes::rectangle(Rect::new(x, 10.0, x + 30.0, 40.0));
    Node::path(d.alloc_id(), square, Appearance::basic(Paint::solid(color), Paint::None, 0.0))
}

fn layer(d: &mut Document, name: &str, visible: bool, children: Vec<Node>) -> Node {
    let mut layer = Node::layer(d.alloc_id(), name, LayerColor::Preset(0));
    layer.visible = visible;
    *layer.children_mut().unwrap() = children.into_iter().map(Arc::new).collect();
    layer
}

/// `d` with one layer that holds `sublayers` and has Knockout Group on, as a PDF with PDF layers. The
/// layer is PDF layer 0, and its sublayers follow from 1, bottom first.
fn exported(d: Document, sublayers: Vec<Node>) -> Vec<u8> {
    report(d, sublayers).bytes
}

/// [`exported`] with the warnings of the export.
fn report(d: Document, sublayers: Vec<Node>) -> ExportReport {
    report_with_isolation(d, sublayers, false)
}

fn report_with_isolation(mut d: Document, sublayers: Vec<Node>, isolate: bool) -> ExportReport {
    let mut main = layer(&mut d, "Main", true, sublayers);
    main.knockout = Knockout::On;
    main.isolate = isolate;
    d.layers = vec![main.into()];
    let mut options = PdfOptions::uncompressed();
    options.settings.create_layers = true;
    export_with_report(&d, &options).unwrap()
}

/// What a content stream draws, in order: for each form, the PDF layer it is marked as the content of.
type Drawn = Vec<Option<usize>>;

/// The content streams of `pdf` that draw forms of PDF layers: those of the art, and those of soft masks,
/// each once.
fn layer_content(pdf: &[u8]) -> [Vec<Drawn>; 2] {
    let text = String::from_utf8_lossy(pdf);
    let masks: HashSet<&str> = text.split("/S/Alpha/G ").skip(1).filter_map(|mask| mask.split(' ').next()).collect();
    let mut found = [vec![], vec![]];
    for o in Pdf::new(Arc::new(pdf.to_vec())).unwrap().objects() {
        let Object::Stream(s) = o else { continue };
        let Ok(content) = s.decoded() else { continue };
        let content = String::from_utf8_lossy(&content);
        let mut forms: Vec<&str> = content.split(" Do").collect();
        forms.pop();
        let drawn: Drawn = forms.iter().map(|form| form.split("/OC /VCoc").nth(1)?.split(' ').next()?.parse().ok()).collect();
        if drawn.iter().flatten().next().is_none() {
            continue;
        }
        let id = s.dict().obj_id().map(|id| id.obj_number.to_string()).unwrap_or_default();
        found[usize::from(masks.contains(id.as_str()))].push(drawn);
    }
    for streams in &mut found {
        streams.sort();
    }
    found[1].dedup();
    found
}

/// The name, visibility and number of members of each sublayer that `pdf` opens with.
fn sublayers(pdf: &[u8]) -> Vec<(String, bool, usize)> {
    let back = import(pdf).unwrap();
    let mut found = vec![];
    back.walk(|n| {
        if matches!(n.kind, vectorcraft_doc::NodeKind::Layer { .. }) && n.name.as_deref() != Some("Main") {
            found.push((n.name.clone().unwrap_or_default(), n.visible, n.children().map_or(0, |c| c.len())));
        }
    });
    found
}

/// A hidden sublayer is written between the ones it is between, so it shows there when a reader turns it
/// on, and the file opens again with its art.
#[test]
fn a_hidden_sublayer_is_written_at_its_place_among_the_others() {
    let mut d = Document::new(100.0, 50.0);
    let members = [("A", true, 10.0, RED), ("B", false, 20.0, GREEN), ("C", true, 30.0, BLUE)].map(|(name, visible, x, color)| {
        let art = square(&mut d, x, color);
        layer(&mut d, name, visible, vec![art])
    });
    let pdf = exported(d, members.into());
    let [art, masks] = layer_content(&pdf);
    assert_eq!(art, [vec![Some(0)], vec![Some(1), Some(2), Some(3)]]);
    assert_eq!(masks, Vec::<Drawn>::new());
    assert_eq!(sublayers(&pdf), [("A".to_string(), true, 1), ("B".to_string(), false, 1), ("C".to_string(), true, 1)]);
}

/// Hidden sublayers below and above all the visible ones are written there, outside the PDF knockout
/// group of the visible ones.
#[test]
fn hidden_sublayers_at_the_ends_are_written_below_and_above_the_knockout_group() {
    let mut d = Document::new(100.0, 50.0);
    let members = [("A", false, 10.0, RED), ("B", true, 20.0, GREEN), ("C", true, 30.0, BLUE), ("D", false, 40.0, RED)];
    let members = members.map(|(name, visible, x, color)| {
        let art = square(&mut d, x, color);
        layer(&mut d, name, visible, vec![art])
    });
    let pdf = exported(d, members.into());
    let [art, masks] = layer_content(&pdf);
    assert_eq!(art, [vec![Some(0)], vec![Some(1), None, Some(4)], vec![Some(2), Some(3)]]);
    assert_eq!(masks, Vec::<Drawn>::new());
    let hidden: Vec<_> = sublayers(&pdf).into_iter().filter(|(_, visible, _)| !visible).collect();
    assert_eq!(hidden, [("A".to_string(), false, 1), ("D".to_string(), false, 1)]);
}

/// A hidden sublayer with blending stays inside the isolation of its knockout layer.
#[test]
fn a_hidden_blending_sublayer_stays_inside_the_isolation() {
    for isolate in [false, true] {
        let mut d = Document::new(100.0, 50.0);
        let shown = square(&mut d, 10.0, RED);
        let hidden = Node { blend: BlendMode::Multiply, ..square(&mut d, 20.0, BLUE) };
        let members = vec![layer(&mut d, "Shown", true, vec![shown]), layer(&mut d, "Hidden", false, vec![hidden])];
        let report = report_with_isolation(d, members, isolate);
        let pdf = Pdf::new(Arc::new(report.bytes)).unwrap();
        let mut streams = vec![];
        for object in pdf.objects() {
            let Object::Stream(s) = object else { continue };
            let Ok(content) = s.decoded() else { continue };
            let content = String::from_utf8_lossy(&content);
            if content.contains("/OC /VCoc2 BDC") {
                assert!(content.contains("/OC /VCoc1 BDC"));
                let dict = s.dict();
                let isolated = dict.get::<Dict<'_>>(b"Group").and_then(|g| g.get::<bool>(b"I")) == Some(true);
                let main = dict.get::<bool>(crate::forms::LAYER_FORM.as_bytes()) == Some(true);
                streams.push((isolated, main));
            }
        }
        assert_eq!(streams, [(isolate, !isolate)]);
        assert_eq!(report.warnings.iter().any(|w| w == crate::export::KNOCKOUT_ONE_LAYER), isolate);
    }
}

/// The soft mask that cuts a see-through sublayer's shape out of the one below holds the shape as content
/// of that sublayer, so a reader that turns the sublayer off shows the art below whole. It does so for art
/// in a plain sublayer and for a sublayer with an opacity of its own. The shape of a hidden sublayer is in
/// no mask.
#[test]
fn a_mask_holds_the_shape_of_a_sublayer_as_content_of_that_sublayer() {
    for (own_opacity, hidden_between) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut d = Document::new(100.0, 50.0);
        let below = square(&mut d, 10.0, RED);
        let mut members = vec![layer(&mut d, "Below", true, vec![below])];
        if hidden_between {
            let art = square(&mut d, 15.0, GREEN);
            members.push(layer(&mut d, "Hidden", false, vec![art]));
        }
        let mut art = square(&mut d, 20.0, BLUE);
        art.opacity = 0.5;
        members.push(if own_opacity {
            Node { opacity: 0.5, ..layer(&mut d, "Above", true, vec![art]) }
        } else {
            let group = Node { opacity: 0.5, ..Node::group(d.alloc_id(), vec![art.into()]) };
            layer(&mut d, "Above", true, vec![group])
        });
        let above = members.len();

        let [art, masks] = layer_content(&exported(d, members));
        let case = format!("own opacity: {own_opacity}, a hidden sublayer between: {hidden_between}");
        assert_eq!(masks, [[Some(above)]], "{case}");
        // The masked art of the lowest sublayer, then the sublayers above it.
        let main: Drawn = std::iter::once(None).chain((2..=above).map(Some)).collect();
        assert_eq!(art, [main, vec![Some(0)], vec![Some(1)]], "{case}");
    }
}

/// A hidden sublayer that a reader turns on does not cut its shape out of the art below it. The export
/// warns where that changes the picture: where a see-through one covers other art, or see-through art
/// covers it.
#[test]
fn a_hidden_sublayer_whose_knockout_would_show_warns() {
    // The opacity of the art in the visible sublayer and in the hidden one, whether the hidden one is
    // above, and where its art is.
    for (visible, hidden, above, x, warns) in [
        (1.0, 1.0, true, 20.0, false),
        (1.0, 0.5, true, 20.0, true),
        (1.0, 0.5, true, 60.0, false),
        (1.0, 0.5, false, 20.0, false),
        (0.5, 1.0, false, 20.0, true),
        (0.5, 1.0, true, 20.0, false),
    ] {
        let mut d = Document::new(100.0, 50.0);
        let shown = Node { opacity: visible, ..square(&mut d, 10.0, RED) };
        let off = Node { opacity: hidden, ..square(&mut d, x, BLUE) };
        let mut members = vec![layer(&mut d, "Shown", true, vec![shown]), layer(&mut d, "Hidden", false, vec![off])];
        if !above {
            members.reverse();
        }
        let report = report(d, members);
        let warned = report.warnings.iter().any(|w| w == crate::export::KNOCKOUT_HIDDEN);
        assert_eq!(warned, warns, "{visible}, {hidden}, above: {above}, at {x}: {:?}", report.warnings);
    }
}

/// A hidden sublayer between two visible ones is in the group of a layer that isolates blending, and the
/// export warns that the file does not open with it as a sublayer of its own.
#[test]
fn a_hidden_sublayer_between_others_in_an_isolated_layer_warns() {
    for isolate in [false, true] {
        let mut d = Document::new(100.0, 50.0);
        let members = [("A", true, 10.0, RED), ("B", false, 20.0, GREEN), ("C", true, 30.0, BLUE)].map(|(name, visible, x, color)| {
            let art = square(&mut d, x, color);
            layer(&mut d, name, visible, vec![art])
        });
        let report = report_with_isolation(d, members.into(), isolate);
        let warned = report.warnings.iter().any(|w| w == crate::export::KNOCKOUT_ONE_LAYER);
        assert_eq!(warned, isolate, "{:?}", report.warnings);
        let kept = sublayers(&report.bytes).contains(&("B".to_string(), false, 1));
        assert_eq!(kept, !isolate, "isolated: {isolate}");
    }
}

/// See-through art in a hidden sublayer of a hidden sublayer counts for the warning.
#[test]
fn a_hidden_sublayer_in_a_hidden_one_whose_knockout_would_show_warns() {
    for (opacity, warns) in [(0.5, true), (1.0, false)] {
        let mut d = Document::new(100.0, 50.0);
        let shown = square(&mut d, 10.0, RED);
        let art = Node { opacity, ..square(&mut d, 20.0, BLUE) };
        let inner = layer(&mut d, "Inner", false, vec![art]);
        let members = vec![layer(&mut d, "Shown", true, vec![shown]), layer(&mut d, "Hidden", false, vec![inner])];
        let report = report(d, members);
        let warned = report.warnings.iter().any(|w| w == crate::export::KNOCKOUT_HIDDEN);
        assert_eq!(warned, warns, "opacity {opacity}: {:?}", report.warnings);
    }
}

/// The pieces of a see-through mesh-warped image knock out the art below them in their whole outlines, so
/// a hidden sublayer with them over other art, or over another copy of the image, warns. Those of an
/// opaque image do not, nor do pieces over the other pieces of their image, with other art far away.
#[test]
fn a_hidden_sublayer_with_a_warped_image_whose_knockout_would_show_warns() {
    for (alpha, below, warns) in [(128, "square", true), (255, "square", false), (128, "copy", true), (255, "copy", false), (128, "piece", false)] {
        let mut d = Document::new(100.0, 50.0);
        let pixels = image::RgbaImage::from_pixel(20, 20, image::Rgba([0, 0, 200, alpha]));
        let mut pieces = warped_pieces(&mut d, &pixels, false);
        let shown = match below {
            "square" => vec![square(&mut d, 10.0, RED)],
            "copy" => warped_pieces(&mut d, &pixels, false),
            _ => vec![pieces.remove(0), square(&mut d, 60.0, RED)],
        };
        let members = vec![layer(&mut d, "Shown", true, shown), layer(&mut d, "Hidden", false, pieces)];
        let report = report(d, members);
        let warned = report.warnings.iter().any(|w| w == crate::export::KNOCKOUT_HIDDEN);
        assert_eq!(warned, warns, "alpha {alpha}, over a {below}: {:?}", report.warnings);
    }
}

/// Two hidden sublayers that a reader turns on together warn too, in a layer that shows nothing.
#[test]
fn hidden_sublayers_over_each_other_whose_knockout_would_show_warn() {
    for (x, warns) in [(20.0, true), (60.0, false)] {
        let mut d = Document::new(100.0, 50.0);
        let below = square(&mut d, 10.0, RED);
        let above = Node { opacity: 0.5, ..square(&mut d, x, BLUE) };
        let members = vec![layer(&mut d, "Below", false, vec![below]), layer(&mut d, "Above", false, vec![above])];
        let report = report(d, members);
        let [art, _] = layer_content(&report.bytes);
        assert_eq!(art, [vec![Some(0)], vec![Some(1), Some(2)]]);
        let warned = report.warnings.iter().any(|w| w == crate::export::KNOCKOUT_HIDDEN);
        assert_eq!(warned, warns, "at {x}: {:?}", report.warnings);
    }
}

/// The pieces of a mesh-warped image in a plain sublayer are content of the sublayer, in one run. A piece
/// of another sublayer that is cut out of them is content of its own sublayer in their mask.
#[test]
fn the_pieces_of_a_warped_image_are_content_of_their_sublayer() {
    for (alpha, apart) in [(255, false), (128, false), (128, true)] {
        let mut d = Document::new(20.0, 20.0);
        let mut below = warped_pieces(&mut d, &image::RgbaImage::from_pixel(20, 20, image::Rgba([0, 0, 200, alpha])), false);
        let above = if apart { below.split_off(1) } else { vec![] };
        let mut members = vec![layer(&mut d, "Below", true, below)];
        if apart {
            members.push(layer(&mut d, "Above", true, above));
        }
        let [art, masks] = layer_content(&exported(d, members));
        let case = format!("alpha {alpha}, in two sublayers: {apart}");
        let main: Drawn = if apart { vec![Some(1), Some(2)] } else { vec![Some(1)] };
        assert_eq!(art, [vec![Some(0)], main], "{case}");
        let shapes: Vec<Drawn> = if apart { vec![vec![Some(2)]] } else { vec![] };
        assert_eq!(masks, shapes, "{case}");
    }
}
