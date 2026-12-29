//! Art that overlaps keeps the order the pages paint it in when they paint the layers in turns, or the
//! import warns.

use vectorcraft_color::Color;
use vectorcraft_doc::{Node, NodeKind};
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with_catalog};

use crate::*;

/// The page entries of a PDF-compatible `.ai`.
const AI: &str = "/PieceInfo << /Illustrator << /Private << /AIPrivateData1 7 /NumBlock 1 >> >> >>";

/// The font `/F1` of the pages.
const FONT: &str = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";

/// A square of 30 points in red, blue or green, its left edge at `x`, in `group` ([`in_group`]).
fn square(group: &str, color: char, x: i32) -> String {
    let rgb = match color {
        'r' => "1 0 0",
        'g' => "0 1 0",
        _ => "0 0 1",
    };
    in_group(group, &format!("{rgb} rg {x} 10 30 30 re f"))
}

/// `content` in the group `/MC0`, `/MC1` or `/MC2`, or outside them for "".
fn in_group(group: &str, content: &str) -> String {
    match group {
        "" => format!("{content} "),
        _ => format!("/OC /{group} BDC {content} EMC "),
    }
}

/// A file of pages with these contents, 200 points wide, whose groups "A" (`/MC0`), "B" (`/MC1`) and "C"
/// (`/MC2`) the catalog lists with the default configuration `config`. There `{0}` to `{2}`
/// stand for the groups. `entries`: more entries of the pages.
fn file(contents: &[&str], config: &str, entries: &str) -> Vec<u8> {
    let refs = [0, 1, 2].map(|i| format!("{} 0 R", first_extra(contents.len()) + i));
    let config = refs.iter().enumerate().fold(config.to_string(), |s, (i, r)| s.replace(&format!("{{{i}}}"), r));
    let page = |content: &&str| PdfPage {
        resources: format!("/Properties << /MC0 {} /MC1 {} /MC2 {} >> {FONT}", refs[0], refs[1], refs[2]),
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

/// Where shown layers restack, the art of a hidden layer keeps its order too, so that it is right once
/// the layer is shown. Where no order does that for all art, the shown layers alone decide, without a
/// warning, and so they do past the limit on the boxes compared.
#[test]
fn a_hidden_layer_keeps_its_order_where_the_shown_ones_allow() {
    let below = [square("MC0", 'r', 20), square("MC2", 'b', 0), square("MC1", 'b', 70)].concat();
    let shown = square("MC0", 'g', 90);
    let over_hidden = [shown.clone(), square("MC0", 'r', 25)].concat();
    for (over, limit, order) in [
        (&shown, 1000, vec!["B b", "A r", "A g", "C b"]),
        (&over_hidden, 1000, vec!["C b", "B b", "A r", "A g", "A r"]),
        // The shown layers take 37 with their one pair of boxes that overlap, and all layers 72 more.
        (&shown, 37, vec!["C b", "B b", "A r", "A g"]),
        (&shown, 108, vec!["C b", "B b", "A r", "A g"]),
        (&shown, 109, vec!["B b", "A r", "A g", "C b"]),
    ] {
        let content = format!("{below}{over}");
        let bytes = file(&[&content], "/OFF [{2}]", "");
        let old = crate::import::TEST_MAX_COMPARISONS.replace(limit);
        let r = crate::import::read(&bytes, &ImportOptions::default());
        crate::import::TEST_MAX_COMPARISONS.set(old);
        let r = r.unwrap();
        let (art, notes) = drawn(&r);
        assert_eq!(art, order, "{limit}: {content}");
        assert_eq!(notes.len(), 0, "{limit}: {notes:?}");
    }
}

/// A page without a hidden layer is compared once: the limit left for the hidden layers goes to the pages
/// that have one.
#[test]
fn a_page_without_a_hidden_layer_is_compared_once() {
    let (red, blue, green) = (square("MC0", 'r', 20), square("MC1", 'b', 70), square("MC0", 'g', 90));
    let without = [red.as_str(), &blue, &green].concat();
    let with = [red.as_str(), &square("MC2", 'b', 0), &blue, &green].concat();
    let bytes = file(&[&with, &without], "/OFF [{2}]", "");
    // The shown layers take 37 on each page, and all layers of the first page 72 more.
    let shown_alone = ["C b", "B b", "B b", "A r", "A g", "A r", "A g"];
    let with_hidden = ["B b", "B b", "A r", "A g", "A r", "A g", "C b"];
    for (limit, order) in [(145, shown_alone), (146, with_hidden)] {
        let old = crate::import::TEST_MAX_COMPARISONS.replace(limit);
        let r = crate::import::read(&bytes, &ImportOptions::default());
        crate::import::TEST_MAX_COMPARISONS.set(old);
        let r = r.unwrap();
        assert_eq!(drawn(&r), (order.map(String::from).to_vec(), vec![]), "{limit}");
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

/// Invisible text over a layer, as a scanned page's recognized text, paints nothing: the layers stay as
/// the page marks them, without a warning. Visible text there restacks them or warns.
#[test]
fn invisible_text_over_a_layer_does_not_count_as_overlapping() {
    let marked = ["Page 1 r", "A b"];
    for (x, mode, order, warned) in [(20, 3, marked, 0), (0, 3, marked, 0), (20, 0, marked, 1), (0, 0, ["A b", "Page 1 r"], 0)] {
        let text = format!("BT 0 0 0 rg /F1 10 Tf {mode} Tr 45 20 Td (Scan) Tj ET");
        let content = [square("", 'r', x), square("MC0", 'b', 40), text].concat();
        let r = open(&file(&[&content], "", ""));
        let mut texts = 0;
        r.document.walk(|n| texts += usize::from(matches!(n.kind, NodeKind::Text(_))));
        assert_eq!(texts, 1, "{content}: the text is type");
        let (art, notes) = drawn(&r);
        assert_eq!(art, order, "{content}");
        assert_eq!(notes.len(), warned, "{content}: {notes:?}");
    }
}

/// An object that a page paints and the import leaves out, the white page of a `.ai` or art beside the
/// page of a file with several, doesn't count in the turns of its layer: the art over the other layer
/// is still told from the art below it.
#[test]
fn objects_left_out_of_a_page_do_not_shift_its_turns() {
    let page = "1 1 1 rg 0 0 200 100 re f ".to_string();
    let white = [page, square("", 'r', 10), square("MC0", 'b', 30), square("", 'g', 50)].concat();
    let beside = [square("MC0", 'r', 260), square("MC0", 'r', 10), square("MC1", 'b', 30), square("MC0", 'g', 50)].concat();
    for (contents, entries, order, layers) in [
        (vec![white.as_str()], AI, ["Page 1 r", "Page 1 g", "A b"], " `Page 1`, `A`"),
        (vec![beside.as_str(), ""], "", ["A r", "A g", "B b"], " `A`, `B`"),
    ] {
        let r = open(&file(&contents, "", entries));
        let below = r.document.layers.iter().find(|l| l.name.as_deref().is_some_and(|n| order[0].starts_with(n)));
        assert_eq!(below.and_then(|l| l.children()).map(|c| c.len()), Some(2), "{layers}: one object is left out");
        let (art, notes) = drawn(&r);
        assert_eq!(art, order, "{layers}");
        assert_eq!(notes.len(), 1, "{layers}: {notes:?}");
        assert!(notes[0].ends_with(layers), "{layers}: {notes:?}");
    }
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

/// Where the boxes of whole turns allow no order, objects are compared one by one, and paths by the areas
/// they paint: art in the hole of a ring or in a frame doesn't overlap it, and art on its side does.
#[test]
fn art_in_the_hole_of_another_layers_ring_does_not_overlap_it() {
    let below = square("MC1", 'b', 100);
    // A ring from 0 to 80 around a hole from 10 to 70, which the red square is in.
    let ring = in_group("MC1", "0 0 1 rg 0 0 80 80 re 10 5 60 70 re f*");
    let frame = in_group("MC1", "0 0 1 RG 4 w 5 3 70 75 re S");
    for (over, red, warnings) in [(&ring, 20, 0), (&frame, 20, 0), (&ring, 5, 1), (&frame, 5, 1)] {
        // B has to be below A for the green square, and by the boxes of the red one above it. Where no order
        // is right, B stays below A, as the layer that is painted first.
        let content = [below.as_str(), &square("MC0", 'r', red), over, &square("MC0", 'g', 110)].concat();
        let r = open(&file(&[&content], "", ""));
        let (art, notes) = drawn(&r);
        assert_eq!(art, ["B b", "B b", "A r", "A g"], "{content}");
        assert_eq!(notes.len(), warnings, "{content}: {notes:?}");
    }
}

/// The art of a hidden layer is compared after that of the shown ones, which keep their order where no steps
/// are left for it.
#[test]
fn a_hidden_layer_past_the_limit_on_areas_keeps_the_order_of_the_shown_ones() {
    let ring = in_group("MC1", "0 0 1 rg 0 0 80 80 re 10 5 60 70 re f*");
    let shown = [square("MC1", 'b', 100), square("MC0", 'r', 20), ring, square("MC0", 'g', 110)].concat();
    let hidden = [shown.as_str(), &square("MC2", 'b', 160)].concat();
    let [shown, hidden] = [shown, hidden].map(|content| file(&[&content], "/OFF [{2}]", ""));
    let read = |bytes: &[u8], limit: usize| {
        let old = crate::import::TEST_MAX_WORK.replace(limit);
        let r = crate::import::read(bytes, &ImportOptions::default());
        crate::import::TEST_MAX_WORK.set(old);
        r.unwrap()
    };
    // The fewest steps that tell the red square from the ring round it.
    let limits: Vec<usize> = (0..10_000).collect();
    let fewest = limits.partition_point(|limit| !drawn(&read(&shown, *limit)).1.is_empty());
    assert!((1..limits.len()).contains(&fewest), "{fewest}");
    let r = read(&hidden, fewest);
    let (mut art, notes) = drawn(&r);
    assert_eq!(art.len(), 5, "the hidden square is read: {art:?}");
    art.retain(|object| object != "C b");
    assert_eq!(art, ["B b", "B b", "A r", "A g"]);
    assert_eq!(notes.len(), 0, "{notes:?}");
}

/// The art that a layer paints in one turn is split around its sublayer where its objects need that.
#[test]
fn a_sublayer_goes_between_objects_painted_in_one_turn() {
    // The green square is over the first blue one, and the second blue one over the red square.
    let split = [square("MC1", 'b', 100), square("MC0", 'r', 10), square("MC0", 'g', 110), square("MC1", 'b', 20)].concat();
    // The red square is over the first blue one too: the sublayer, which is painted first, stays below.
    let stuck = [square("MC1", 'b', 25), square("MC0", 'r', 10), square("MC0", 'g', 110), square("MC1", 'b', 20)].concat();
    for (content, art, warnings) in [(&split, ["A r", "B b", "B b", "A g"], 0), (&stuck, ["B b", "B b", "A r", "A g"], 1)] {
        let r = open(&file(&[content], "/Order [{0} [{1}]]", ""));
        assert_eq!(r.document.layers.len(), 1, "{content}: one layer holds the art");
        let (drawn, notes) = drawn(&r);
        assert_eq!(drawn, art, "{content}");
        assert_eq!(notes.len(), warnings, "{content}: {notes:?}");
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
