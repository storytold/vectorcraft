//! Art that overlaps keeps the order the pages paint it in when they paint the layers in turns, or the
//! import warns.

use vectorcraft_color::Color;
use vectorcraft_doc::{Node, NodeKind};
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with_catalog};

use crate::*;

/// The page entries of a PDF-compatible `.ai`.
const AI: &str = "/PieceInfo << /Illustrator << /Private << /AIPrivateData1 7 /NumBlock 1 >> >> >>";

/// A square of 30 points in red, blue or green, its left edge at `x`, in the group `/MC0` or `/MC1`, or
/// outside them.
fn square(group: &str, color: char, x: i32) -> String {
    let rgb = match color {
        'r' => "1 0 0",
        'g' => "0 1 0",
        _ => "0 0 1",
    };
    in_group(group, &format!("{rgb} rg {x} 10 30 30 re f"))
}

/// `content` in the group `/MC0` or `/MC1`, or outside them.
fn in_group(group: &str, content: &str) -> String {
    match group {
        "" => format!("{content} "),
        _ => format!("/OC /{group} BDC {content} EMC "),
    }
}

/// A file of pages with these contents, 200 points wide, whose groups "A" (`/MC0`), "B" (`/MC1`) and "C",
/// which paints nothing, the catalog lists with the default configuration `config`. There `{0}` to `{2}`
/// stand for the groups. `entries`: more entries of the pages.
fn file(contents: &[&str], config: &str, entries: &str) -> Vec<u8> {
    let refs = [0, 1, 2].map(|i| format!("{} 0 R", first_extra(contents.len()) + i));
    let config = refs.iter().enumerate().fold(config.to_string(), |s, (i, r)| s.replace(&format!("{{{i}}}"), r));
    let page = |content: &&str| PdfPage {
        resources: format!("/Properties << /MC0 {} /MC1 {} >>", refs[0], refs[1]),
        entries: entries.into(),
        ..PdfPage::new(200.0, 100.0, content)
    };
    let pages: Vec<PdfPage> = contents.iter().map(page).collect();
    let groups = ["A", "B", "C"].map(|name| format!("<< /Type /OCG /Name ({name}) >>"));
    let catalog = format!("/OCProperties << /OCGs [{}] /D << {config} >> >> ", refs.join(" "));
    pdf_with_catalog(&pages, &groups.each_ref().map(String::as_str), &catalog, None)
}

/// The objects of `r`'s document in drawing order: the name of the layer of each and its color. Then the
/// warnings on the order of the layers.
fn drawn(r: &ImportReport) -> (Vec<String>, Vec<&str>) {
    fn walk(nodes: &[std::sync::Arc<Node>], layer: &str, out: &mut Vec<String>) {
        for n in nodes {
            let layer = if matches!(n.kind, NodeKind::Layer { .. }) { n.name.as_deref().unwrap_or_default() } else { layer };
            let fill = n.appearance.fill().and_then(|f| f.paint.color());
            let color = fill.or_else(|| n.appearance.stroke().and_then(|s| s.paint.color()));
            for (letter, c) in [("r", Color::rgb(1.0, 0.0, 0.0)), ("g", Color::rgb(0.0, 1.0, 0.0)), ("b", Color::rgb(0.0, 0.0, 1.0))] {
                if color == Some(c) {
                    out.push(format!("{layer} {letter}"));
                }
            }
            walk(n.children().map_or(&[], |c| c.as_slice()), layer, out);
        }
    }
    let mut out = vec![];
    walk(&r.document.layers, "", &mut out);
    (out, r.warnings.iter().map(String::as_str).filter(|w| is_layer_order_note(w)).collect())
}

fn open(bytes: &[u8]) -> ImportReport {
    import_with_report(bytes, &ImportOptions::default()).unwrap()
}

/// A page that paints A, then B over it, then A over B: no order of the two layers does that. They stay
/// as they are, and one warning names them, also in a `.ai`. On one layer the page's order is kept.
#[test]
fn a_layer_painted_below_and_above_another_warns() {
    let content = [square("MC0", 'r', 10), square("MC1", 'b', 30), square("MC0", 'g', 50)].concat();
    for entries in ["", AI] {
        let bytes = file(&[&content], "", entries);
        let r = open(&bytes);
        let (art, notes) = drawn(&r);
        assert_eq!(art, ["A r", "A g", "B b"], "{entries}");
        assert_eq!(notes.len(), 1, "{entries}: {notes:?}");
        assert!(notes[0].ends_with(" `A`, `B`"), "{entries}: {notes:?}");
        let r = import_with_report(&bytes, &ImportOptions { layers: false, ..Default::default() }).unwrap();
        assert_eq!(drawn(&r), (["Page 1 r", "Page 1 b", "Page 1 g"].map(String::from).to_vec(), vec![]), "{entries}");
    }
}

/// Art that doesn't overlap can be drawn in any order: also where it only touches, where a clip cuts off
/// what would overlap, and under a layer that is hidden.
#[test]
fn layers_painted_in_turns_without_overlap_stay_as_they_are() {
    let apart = [square("MC0", 'r', 0), square("MC1", 'b', 40), square("MC0", 'g', 80)].concat();
    let touching = [square("MC0", 'r', 0), square("MC1", 'b', 30), square("MC0", 'g', 60)].concat();
    let blue = "q 40 10 5 30 re W n 0 0 1 rg 40 10 60 30 re f Q";
    let clipped = [square("MC0", 'r', 0), in_group("MC1", blue), square("MC0", 'g', 60)].concat();
    let over = [square("MC0", 'r', 10), square("MC1", 'b', 30), square("MC0", 'g', 50)].concat();
    for (content, config) in [(apart, ""), (touching, ""), (clipped, ""), (over, "/OFF [{1}]")] {
        let r = open(&file(&[&content], config, ""));
        assert_eq!(drawn(&r), (["A r", "A g", "B b"].map(String::from).to_vec(), vec![]), "{content}");
    }
}

/// Where one order of the layers draws all art that overlaps as the page does, they stack in that order:
/// also when only the width of a stroke overlaps, and for the layer of the art outside the groups.
#[test]
fn layers_stack_in_the_order_that_overlapping_art_needs() {
    let stroke = in_group("MC0", "0 1 0 RG 20 w 76 10 m 76 40 l S");
    for (first, last, layer) in [
        (square("MC0", 'r', 0), square("MC0", 'g', 60), "A"),
        (square("MC0", 'r', 0), stroke, "A"),
        (square("", 'r', 0), square("", 'g', 60), "Page 1"),
    ] {
        let content = [first, square("MC1", 'b', 40), last].concat();
        let r = open(&file(&[&content], "", ""));
        assert_eq!(drawn(&r), (vec!["B b".to_string(), format!("{layer} r"), format!("{layer} g")], vec![]), "{content}");
    }
}

/// Art outside the groups that a page paints below and above a layer: its layer stays below, and the
/// warning names it.
#[test]
fn art_outside_the_layers_below_and_above_one_warns() {
    let content = [square("", 'r', 10), square("MC0", 'b', 30), square("", 'g', 50)].concat();
    let r = open(&file(&[&content], "", ""));
    let (art, notes) = drawn(&r);
    assert_eq!(art, ["Page 1 r", "Page 1 g", "A b"]);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].ends_with(" `Page 1`, `A`"), "{notes:?}");
}

/// A sublayer goes between the art of its layer that is below it and above it, and sublayers of one layer
/// stack as the layers of the document do. Without overlap, a layer's own art stays together.
#[test]
fn a_sublayer_goes_between_the_art_of_its_layer() {
    let between = [square("MC0", 'r', 10), square("MC1", 'b', 30), square("MC0", 'g', 50)].concat();
    let apart = [square("MC0", 'r', 0), square("MC1", 'b', 40), square("MC0", 'g', 80)].concat();
    let over = [square("MC0", 'r', 0), square("MC1", 'b', 40), square("MC0", 'g', 60)].concat();
    for (content, order, art) in [
        (&between, "/Order [{0} [{1}]]", ["A r", "B b", "A g"]),
        (&apart, "/Order [{0} [{1}]]", ["A r", "A g", "B b"]),
        (&over, "/Order [{2} [{0} {1}]]", ["B b", "A r", "A g"]),
    ] {
        let r = open(&file(&[content], order, ""));
        assert_eq!(r.document.layers.len(), 1, "{order}: one layer holds the art");
        assert_eq!(drawn(&r), (art.map(String::from).to_vec(), vec![]), "{order} {content}");
    }
}

/// The layers of several pages stack so that the overlapping art of each page is right, or warn when
/// the pages need different orders.
#[test]
fn the_layers_of_several_pages_stack_as_all_of_them_need() {
    let second = [square("MC1", 'b', 10), square("MC0", 'g', 30)].concat();
    let apart = [square("MC0", 'r', 0), square("MC1", 'b', 40)].concat();
    let r = open(&file(&[&apart, &second], "", ""));
    assert_eq!(drawn(&r), (["B b", "B b", "A r", "A g"].map(String::from).to_vec(), vec![]));
    let over = [square("MC0", 'r', 10), square("MC1", 'b', 30)].concat();
    let r = open(&file(&[&over, &second], "", ""));
    let (art, notes) = drawn(&r);
    assert_eq!(art, ["A r", "A g", "B b", "B b"]);
    assert_eq!(notes.len(), 1, "{notes:?}");
}

/// Past the limit on the boxes compared, the layers stay as they are and the import warns.
#[test]
fn too_many_objects_to_compare_warn() {
    let content = [square("MC0", 'r', 0), square("MC1", 'b', 40), square("MC0", 'g', 60)].concat();
    let bytes = file(&[&content], "", "");
    let old = crate::import::TEST_MAX_COMPARISONS.replace(3);
    let r = crate::import::read(&bytes, &ImportOptions::default());
    crate::import::TEST_MAX_COMPARISONS.set(old);
    let r = r.unwrap();
    let (art, notes) = drawn(&r);
    assert_eq!(art, ["A r", "A g", "B b"]);
    assert_eq!(notes.len(), 1, "{notes:?}");
}
