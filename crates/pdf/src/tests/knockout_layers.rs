//! The sublayers of a layer whose members knock each other out, as PDF layers that a reader turns on
//! and off.

use std::collections::HashSet;
use std::sync::Arc;

use craft::pdf::syntax::Pdf;
use craft::pdf::syntax::object::{Dict, Object};
use craft_geom::{Rect, shapes};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Knockout, LayerColor, Node, NodeKind, StrokeLayer};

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
    main.isolate = isolate;
    report_of(d, main)
}

/// `d` with the layer `main`, with Knockout Group on, as a PDF with PDF layers.
fn report_of(mut d: Document, mut main: Node) -> ExportReport {
    main.knockout = Knockout::On;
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
        // The masked art of the sublayers below, that of the hidden one included, then the one above them.
        let main: Drawn = (1..above).map(|_| None).chain([Some(above)]).collect();
        let sublayers = (0..above).map(|i| vec![Some(i)]);
        assert_eq!(art, std::iter::once(main).chain(sublayers).collect::<Vec<_>>(), "{case}");
    }
}

/// A hidden sublayer that a reader turns on does not cut its shape out of the art below it. The export
/// warns where that changes the picture: where a see-through one covers other art. See-through art that
/// covers it is cut out of it with a soft mask.
#[test]
fn a_hidden_sublayer_whose_knockout_would_show_warns() {
    // The opacity of the art in the visible sublayer and in the hidden one, whether the hidden one is
    // above, and where its art is.
    for (visible, hidden, above, x, warns) in [
        (1.0, 1.0, true, 20.0, false),
        (1.0, 0.5, true, 20.0, true),
        (1.0, 0.5, true, 60.0, false),
        (1.0, 0.5, false, 20.0, false),
        (0.5, 1.0, false, 20.0, false),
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

/// A hidden sublayer between two visible ones is in the group of a layer that isolates blending. When art
/// in the group blends, the export warns that the file does not open with it as a sublayer of its own.
#[test]
fn a_hidden_sublayer_between_others_in_an_isolated_layer_warns() {
    for (isolate, lowest, warns) in [(false, BlendMode::Normal, false), (true, BlendMode::Normal, false), (true, BlendMode::Multiply, true)] {
        let mut d = Document::new(100.0, 50.0);
        let mut members = vec![];
        for (name, visible, x, color, blend) in
            [("A", true, 10.0, RED, lowest), ("B", false, 20.0, GREEN, BlendMode::Normal), ("C", true, 30.0, BLUE, BlendMode::Normal)]
        {
            let art = Node { blend, ..square(&mut d, x, color) };
            members.push(layer(&mut d, name, visible, vec![art]));
        }
        let report = report_with_isolation(d, members, isolate);
        let warned = report.warnings.iter().any(|w| w == crate::export::KNOCKOUT_ONE_LAYER);
        assert_eq!(warned, warns, "isolated: {isolate}, {lowest:?}: {:?}", report.warnings);
        let kept = sublayers(&report.bytes).contains(&("B".to_string(), false, 1));
        assert_eq!(kept, !warns, "isolated: {isolate}, {lowest:?}");
    }
}

/// A hidden sublayer that is alone in an isolated layer holds a sublayer in a clip group. The file does not
/// open with that one as a layer of its own, and the export warns.
#[test]
fn a_sublayer_in_a_clip_group_of_a_hidden_blending_one_warns() {
    let mut d = Document::new(100.0, 50.0);
    let art = Node { blend: BlendMode::Multiply, ..square(&mut d, 10.0, BLUE) };
    let inner = square(&mut d, 50.0, RED);
    let inner = layer(&mut d, "Inner", true, vec![inner]);
    let mut clip = square(&mut d, 50.0, GREEN);
    clip.set_clipping_path(true);
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(inner)]);
    group.set_clips(true);
    let hidden = layer(&mut d, "Hidden", false, vec![art, group]);
    let report = report_with_isolation(d, vec![hidden], true);
    assert!(report.warnings.iter().any(|w| w == crate::export::KNOCKOUT_ONE_LAYER), "{:?}", report.warnings);
}

/// Hidden sublayers with blending art in an isolated layer that shows nothing are written in its group.
/// One alone is still a sublayer when the file is opened again. Two are not, and the export warns.
#[test]
fn hidden_blending_sublayers_alone_in_an_isolated_layer_warn_when_the_file_opens_without_one() {
    for count in [1, 2] {
        let mut d = Document::new(100.0, 50.0);
        let members = (0..count).map(|i| {
            let art = Node { blend: BlendMode::Multiply, ..square(&mut d, 10.0 + 40.0 * f64::from(i), BLUE) };
            layer(&mut d, &format!("Hidden {i}"), false, vec![art])
        });
        let members = members.collect();
        let report = report_with_isolation(d, members, true);
        let warned = report.warnings.iter().any(|w| w == crate::export::KNOCKOUT_ONE_LAYER);
        assert_eq!(warned, count > 1, "{count}: {:?}", report.warnings);
        let with_art = sublayers(&report.bytes).into_iter().filter(|(_, visible, members)| !visible && *members > 0).count();
        assert_eq!(with_art, 1, "{count}");
    }
}

/// See-through art of a hidden sublayer between two objects that it does not touch does not warn.
#[test]
fn a_hidden_sublayer_beside_the_art_below_it_does_not_warn() {
    for (x, warns) in [(80.0, false), (30.0, true), (130.0, true)] {
        let mut d = Document::new(200.0, 50.0);
        let shown = vec![square(&mut d, 10.0, RED), square(&mut d, 150.0, GREEN)];
        let off = Node { opacity: 0.5, ..square(&mut d, x, BLUE) };
        let members = vec![layer(&mut d, "Shown", true, shown), layer(&mut d, "Hidden", false, vec![off])];
        let report = report(d, members);
        let warned = report.warnings.iter().any(|w| w == crate::export::KNOCKOUT_HIDDEN);
        assert_eq!(warned, warns, "at {x}: {:?}", report.warnings);
    }
}

/// A soft mask holds the shape of a sublayer with an opacity of its own whole: that of a hidden sublayer
/// in it is content of the hidden one.
#[test]
fn a_mask_holds_a_hidden_sublayer_of_a_see_through_one_as_content_of_its_layer() {
    let mut d = Document::new(100.0, 50.0);
    let below = square(&mut d, 10.0, RED);
    let below = layer(&mut d, "Below", true, vec![below]);
    let off = square(&mut d, 30.0, GREEN);
    let inner = layer(&mut d, "Inner", false, vec![off]);
    let art = Node { opacity: 0.5, ..square(&mut d, 20.0, BLUE) };
    let above = Node { opacity: 0.5, ..layer(&mut d, "Above", true, vec![art, inner]) };
    let [art, masks] = layer_content(&exported(d, vec![below, above]));
    assert_eq!(masks, [[Some(2)]]);
    // The page has the art of the hidden sublayer once, and what the mask draws has it too.
    let inner = art.iter().filter(|drawn| drawn.contains(&Some(3))).count();
    assert!(inner > 1, "{art:?}");
}

/// A 30 pt square with its left edge at `x` and a brushed stroke, which no soft mask of a knockout group
/// draws.
fn brushed_square(d: &mut Document, x: f64, stroke_opacity: f32) -> Node {
    let mut art = square(d, x, GREEN);
    let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
    stroke.brush = Some("3 pt. Round".into());
    stroke.opacity = stroke_opacity;
    art.appearance.items.push(AppearanceItem::Stroke(stroke));
    art
}

/// A hidden sublayer between two that a PDF knockout group holds, because of a brushed stroke, is in the
/// group at its place, and the export warns that the file does not open with it as a sublayer, and that the
/// see-through one above does not knock it out.
#[test]
fn a_hidden_sublayer_in_a_pdf_knockout_group_warns() {
    let mut d = Document::new(100.0, 50.0);
    let arts = [square(&mut d, 10.0, RED), square(&mut d, 20.0, BLUE), Node { opacity: 0.5, ..brushed_square(&mut d, 30.0, 1.0) }];
    let members =
        [("A", true), ("B", false), ("C", true)].into_iter().zip(arts).map(|((name, visible), art)| layer(&mut d, name, visible, vec![art]));
    let members = members.collect();
    let report = report(d, members);
    for warning in [crate::export::KNOCKOUT_BRUSHES, crate::export::KNOCKOUT_ONE_LAYER, crate::export::KNOCKOUT_HIDDEN] {
        assert!(report.warnings.iter().any(|w| w == warning), "{warning}: {:?}", report.warnings);
    }
    let [art, _] = layer_content(&report.bytes);
    // The hidden sublayer is one element of the group, in a form that its mark is in.
    assert!(art.contains(&vec![Some(1), None, Some(3)]) && art.contains(&vec![Some(2)]), "{art:?}");
    let sublayers = sublayers(&report.bytes);
    assert!(!sublayers.contains(&("B".to_string(), false, 1)), "{sublayers:?}");
}

/// See-through art of a hidden sublayer over the fill of the layer's clipping path warns also when the layer shows no
/// see-through art, and the fill is drawn before the group. Opaque art doesn't, nor does art over a hidden fill.
#[test]
fn a_hidden_sublayer_over_a_painted_clipping_path_fill_warns() {
    for (opacity, filled, warns) in [(0.5, true, true), (1.0, true, false), (0.5, false, false)] {
        let mut d = Document::new(100.0, 50.0);
        let fill = if filled { Paint::solid(RED) } else { Paint::None };
        let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(5.0, 5.0, 95.0, 45.0)), Appearance::basic(fill, Paint::None, 0.0));
        clip.set_clipping_path(true);
        let shown = square(&mut d, 10.0, GREEN);
        let shown = layer(&mut d, "Shown", true, vec![shown]);
        let off = Node { opacity, ..square(&mut d, 60.0, BLUE) };
        let off = layer(&mut d, "Hidden", false, vec![off]);
        let mut main = layer(&mut d, "Main", true, vec![clip, shown, off]);
        if let NodeKind::Layer { clip, .. } = &mut main.kind {
            *clip = true;
        }
        let report = report_of(d, main);
        let warned = report.warnings.iter().any(|w| w == crate::export::KNOCKOUT_HIDDEN);
        assert_eq!(warned, warns, "opacity {opacity}, filled {filled}: {:?}", report.warnings);
    }
}

/// A hidden sublayer of a layer with a filled clipping path is written over the fill and below the
/// sublayer above it, where both are cut out with soft masks and where the fill is written below the group.
#[test]
fn a_hidden_sublayer_over_a_clipping_path_fill_is_written_at_its_place() {
    let masked: Drawn = vec![None, None, Some(2)];
    let below: Drawn = vec![Some(1), Some(2), Some(3)];
    for (brushed, want) in [(false, masked), (true, below)] {
        let mut d = Document::new(100.0, 50.0);
        let mut clip =
            Node::path(d.alloc_id(), shapes::rectangle(Rect::new(5.0, 5.0, 95.0, 45.0)), Appearance::basic(Paint::solid(RED), Paint::None, 0.0));
        clip.set_clipping_path(true);
        let mut children = vec![clip];
        let see_through = Node { opacity: 0.5, ..square(&mut d, 30.0, BLUE) };
        let see_through = layer(&mut d, "See-through", true, vec![see_through]);
        let off = square(&mut d, 20.0, GREEN);
        let off = layer(&mut d, "Hidden", false, vec![off]);
        if brushed {
            let top = brushed_square(&mut d, 50.0, 0.5);
            let top = layer(&mut d, "Brushed", true, vec![top]);
            children.extend([see_through, off, top]);
        } else {
            children.extend([off, see_through]);
        }
        let mut main = layer(&mut d, "Main", true, children);
        if let NodeKind::Layer { clip, .. } = &mut main.kind {
            *clip = true;
        }
        let report = report_of(d, main);
        let warned = report.warnings.iter().any(|w| w == crate::export::KNOCKOUT_FILL);
        assert_eq!(warned, brushed, "{:?}", report.warnings);
        let [art, _] = layer_content(&report.bytes);
        assert!(art.contains(&want), "brushed: {brushed}: {art:?}");
        // Drawn through a mask, the hidden sublayer is alone in a form.
        assert_eq!(art.contains(&vec![Some(1)]), !brushed, "brushed: {brushed}: {art:?}");
    }
}

/// A hidden sublayer between the sublayers of two pieces of a mesh-warped image is written between them.
/// With a blending piece all three are in a PDF knockout group, and the export warns that the file does
/// not open with the hidden one as a sublayer.
#[test]
fn a_hidden_sublayer_between_the_pieces_of_an_image_is_written_between_them() {
    for blends in [false, true] {
        let mut d = Document::new(50.0, 50.0);
        let mut below = warped_pieces(&mut d, &image::RgbaImage::from_pixel(20, 20, image::Rgba([0, 0, 200, 255])), false);
        let mut above = below.split_off(1);
        if blends {
            above[0].blend = BlendMode::Multiply;
        }
        let off = square(&mut d, 5.0, GREEN);
        let members = vec![layer(&mut d, "Below", true, below), layer(&mut d, "Hidden", false, vec![off]), layer(&mut d, "Above", true, above)];
        let report = report(d, members);
        let warned = report.warnings.iter().any(|w| w == crate::export::KNOCKOUT_ONE_LAYER);
        assert_eq!(warned, blends, "{:?}", report.warnings);
        let [art, _] = layer_content(&report.bytes);
        // In the PDF knockout group the hidden sublayer is one element, in a form that its mark is in.
        let hidden = if blends { None } else { Some(2) };
        assert!(art.contains(&vec![Some(1), hidden, Some(3)]), "blends: {blends}: {art:?}");
        let kept = sublayers(&report.bytes).contains(&("Hidden".to_string(), false, 1));
        assert_eq!(kept, !blends, "blends: {blends}");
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
