//! Groups listed under others in a PDF's layer order: art shows and prints as the groups that mark it
//! say, also where its layer is listed under one that is hidden or doesn't print.

use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, LayerColor, Node, NodeKind};
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with_catalog};

use crate::tests_import_fidelity::stream;
use crate::*;

pub(super) const RED: &str = "1 0 0 rg 10 10 20 20 re f";
pub(super) const GREEN: &str = "0 1 0 rg 40 40 20 20 re f";
pub(super) const BLUE: &str = "0 0 1 rg 70 70 20 20 re f";

/// A page drawing `content` in groups named and used as `groups` says (`/G0`, `/G1` … on the page), with
/// the default configuration `config`. `{0}`, `{1}` … stand for the groups in `config` and `extra`.
/// `extra` is a membership dictionary (`/M`) or a form (`/F`).
fn file(groups: &[(&str, &str)], extra: &str, content: &str, config: &str) -> Vec<u8> {
    let refs: Vec<String> = (0..groups.len()).map(|i| format!("{} 0 R", first_extra(1) + i)).collect();
    let fill = |s: &str| refs.iter().enumerate().fold(s.to_string(), |s, (i, r)| s.replace(&format!("{{{i}}}"), r));
    let mut objects: Vec<String> = groups.iter().map(|(name, usage)| format!("<< /Type /OCG /Name ({name}) {usage} >>")).collect();
    objects.push(if extra.is_empty() { "<< >>".into() } else { fill(extra) });
    let last = format!("{} 0 R", first_extra(1) + groups.len());
    let properties: String = refs.iter().enumerate().map(|(i, r)| format!("/G{i} {r} ")).collect();
    let page =
        PdfPage { resources: format!("/Properties << {properties}/M {last} >> /XObject << /F {last} >>"), ..PdfPage::new(100.0, 100.0, content) };
    let catalog = format!("/OCProperties << /OCGs [{}] /D << {} >> >> ", refs.join(" "), fill(config));
    let objects: Vec<&str> = objects.iter().map(String::as_str).collect();
    pdf_with_catalog(&[page], &objects, &catalog, None)
}

fn rows_of(nodes: &[std::sync::Arc<Node>], depth: usize, out: &mut Vec<String>) {
    for n in nodes {
        if let NodeKind::Layer { children, printable, .. } = &n.kind {
            let mut row = format!("{depth} {}", n.name.as_deref().unwrap_or_default());
            for (state, said) in [(!n.visible, " hidden"), (!printable, " withheld"), (n.locked, " locked")] {
                if state {
                    row += said;
                }
            }
            out.push(row);
            rows_of(children, depth + 1, out);
        } else {
            let color = n.appearance.fill().and_then(|f| f.paint.color());
            let names = [("red", Color::rgb(1.0, 0.0, 0.0)), ("green", Color::rgb(0.0, 1.0, 0.0)), ("blue", Color::rgb(0.0, 0.0, 1.0))];
            let name = names.iter().find(|(_, c)| color == Some(*c)).map_or("other", |(name, _)| name);
            out.push(format!("{depth} {name}"));
        }
    }
}

/// The layers and the art of `d` in paint order: the depth, a layer's name with its states, or the
/// color of the art.
pub(super) fn rows(d: &Document) -> Vec<String> {
    let mut out = vec![];
    rows_of(&d.layers, 0, &mut out);
    out
}

/// The rows of `bytes` as they open, and whether art of hidden layers was left out.
fn open(bytes: &[u8]) -> (Vec<String>, bool) {
    let r = import_with_report(bytes, &ImportOptions::default()).unwrap();
    (rows(&r.document), r.warnings.iter().any(|w| w.contains("hidden layers")))
}

pub(super) const NESTED: &str = "/Order [{0} [{1}]]";
const PARENT_AND_CHILD: [(&str, &str); 2] = [("Parent", ""), ("Child", "")];

/// The parent draws red. Its child draws blue, outside the parent's content.
fn apart() -> String {
    format!("/OC /G0 BDC {RED} EMC /OC /G1 BDC {BLUE} EMC")
}

/// The parent draws red, and the child blue in the parent's content.
fn inside() -> String {
    format!("/OC /G0 BDC {RED} /OC /G1 BDC {BLUE} EMC EMC")
}

#[test]
fn art_of_a_group_listed_under_a_hidden_one_opens_as_a_viewer_shows_it() {
    let hidden = format!("/OFF [{{0}}] {NESTED}");
    let opened = open(&file(&PARENT_AND_CHILD, "", &format!("{} {GREEN}", apart()), &hidden));
    let shown = ["0 Parent hidden", "1 red", "0 Child", "1 blue", "0 Page 1", "1 green"].map(String::from);
    assert_eq!(opened, (shown.to_vec(), false));
    // The parent's content hides what is in it.
    let nested = ["0 Parent hidden", "1 red", "1 Child", "2 blue"].map(String::from);
    assert_eq!(open(&file(&PARENT_AND_CHILD, "", &inside(), &hidden)), (nested.to_vec(), false));
    // A view state that is off hides the parent's layer too.
    let view_off = [("Parent", "/Usage << /View << /ViewState /OFF >> >>"), ("Child", "")];
    let shown = ["0 Parent hidden", "1 red", "0 Child", "1 blue"].map(String::from);
    assert_eq!(open(&file(&view_off, "", &apart(), NESTED)), (shown.to_vec(), false));
    assert_eq!(open(&file(&view_off, "", &inside(), NESTED)), (nested.to_vec(), false));
}

/// A group that draws both in its parent's content and outside it has a layer for each.
#[test]
fn a_group_shown_in_part_has_a_layer_that_shows_and_one_that_is_hidden() {
    let content = format!("/OC /G1 BDC {RED} EMC /OC /G0 BDC /OC /G1 BDC {BLUE} EMC EMC /OC /G1 BDC {GREEN} EMC");
    let opened = open(&file(&PARENT_AND_CHILD, "", &content, &format!("/OFF [{{0}}] {NESTED}")));
    let expected = ["0 Child", "1 red", "1 green", "0 Parent hidden", "1 Child", "2 blue"].map(String::from);
    assert_eq!(opened, (expected.to_vec(), false));
}

/// Art that needs both groups on is hidden, so it is left out as before. The child's own art shows.
#[test]
fn a_membership_that_needs_a_hidden_parent_stays_hidden() {
    let content = format!("/OC /G1 BDC {RED} EMC /OC /M BDC {BLUE} EMC");
    let both = "<< /Type /OCMD /OCGs [{1} {0}] /P /AllOn >>";
    let opened = open(&file(&PARENT_AND_CHILD, both, &content, &format!("/OFF [{{0}}] {NESTED}")));
    assert_eq!(opened, (["0 Child", "1 red", "0 Parent hidden"].map(String::from).to_vec(), true));
}

#[test]
fn only_the_hidden_layers_of_a_deeper_order_are_left() {
    let groups = [("Top", ""), ("Mid", ""), ("Low", "")];
    let content = format!("/OC /G0 BDC {RED} EMC /OC /G1 BDC {BLUE} EMC /OC /G2 BDC {GREEN} EMC");
    let opened = |off: &str| open(&file(&groups, "", &content, &format!("/OFF [{off}] /Order [{{0}} [{{1}} [{{2}}]]]")));
    let mid_off = ["0 Top", "1 red", "1 Mid hidden", "2 blue", "1 Low", "2 green"].map(String::from);
    assert_eq!(opened("{1}"), (mid_off.to_vec(), false));
    let top_off = ["0 Top hidden", "1 red", "0 Mid", "1 blue", "1 Low", "2 green"].map(String::from);
    assert_eq!(opened("{0}"), (top_off.to_vec(), false));
    let low_off = ["0 Top", "1 red", "1 Mid", "2 blue", "2 Low hidden", "3 green"].map(String::from);
    assert_eq!(opened("{2}"), (low_off.to_vec(), false));
}

/// A group listed above moved art that has no layer with art or sublayers of its own opens as an empty layer.
#[test]
fn skipped_ancestors_without_art_keep_their_layers() {
    let groups = [("Top", ""), ("Mid", ""), ("Low", "")];
    let content = format!("/OC /G2 BDC {RED} EMC");
    let opened = |off: &str| open(&file(&groups, "", &content, &format!("/OFF [{off}] /Order [{{0}} [{{1}} [{{2}}]]]")));
    let mid_off = ["0 Top", "1 Low", "2 red", "1 Mid hidden"].map(String::from);
    assert_eq!(opened("{1}"), (mid_off.to_vec(), false));
    let top_off = ["0 Top hidden", "0 Mid", "1 Low", "2 red"].map(String::from);
    assert_eq!(opened("{0}"), (top_off.to_vec(), false));
}

/// A group whose art is on a copy of its layer gets no empty layer beside it, and the empty layer of a
/// group listed under it goes in the copy.
#[test]
fn skipped_ancestors_with_a_layer_get_no_empty_one() {
    const NO_PRINT: &str = "/Usage << /Print << /PrintState /OFF >> >>";
    let parent = [("Parent", NO_PRINT), ("Child", "")];
    let any = "<< /Type /OCMD /OCGs [{0} {1}] >>";
    let content = format!("/OC /M BDC {BLUE} EMC /OC /G1 BDC {RED} EMC");
    let opened = open(&file(&parent, any, &content, NESTED));
    assert_eq!(opened, (["0 Parent", "1 blue", "0 Child", "1 red"].map(String::from).to_vec(), false));

    let withheld = [("Top", ""), ("Mid", NO_PRINT), ("Low", "")];
    let content = format!("/OC /G0 BDC {RED} EMC /OC /G1 BDC {BLUE} EMC /OC /G2 BDC {GREEN} EMC");
    let opened = open(&file(&withheld, "", &content, "/OFF [{0}] /Order [{0} [{1} [{2}]]]"));
    let expected = ["0 Top hidden", "1 red", "0 Mid withheld", "1 blue", "0 Low", "1 green"].map(String::from);
    assert_eq!(opened, (expected.to_vec(), false));

    let hidden_twice = [("Top", ""), ("A", ""), ("B", ""), ("C", "")];
    let content = format!("/OC /G1 BDC {RED} EMC /OC /G3 BDC {BLUE} EMC");
    let opened = open(&file(&hidden_twice, "", &content, "/OFF [{0} {2}] /Order [{0} [{1} [{2} [{3}]]]]"));
    let expected = ["0 Top hidden", "0 A", "1 red", "1 C", "2 blue", "1 B hidden"].map(String::from);
    assert_eq!(opened, (expected.to_vec(), false));

    let hidden_in_withheld = [("Parent", NO_PRINT), ("Mid", ""), ("Low", "")];
    let any = "<< /Type /OCMD /OCGs [{0} {2}] >>";
    let content = format!("/OC /M BDC {BLUE} EMC /OC /G2 BDC {RED} EMC");
    let opened = open(&file(&hidden_in_withheld, any, &content, "/OFF [{1}] /Order [{0} [{1} [{2}]]]"));
    let expected = ["0 Parent", "1 blue", "1 Mid hidden", "0 Low", "1 red"].map(String::from);
    assert_eq!(opened, (expected.to_vec(), false));
}

/// An empty layer, of a group marked before the others or one that art was moved out of, leaves the other
/// layers where they are among the art outside the groups.
#[test]
fn empty_layers_do_not_move_the_others() {
    let content = format!("/OC /G0 BDC EMC /OC /G1 BDC {RED} EMC {GREEN}");
    let marked = ["0 Parent", "0 Child", "1 red", "0 Page 1", "1 green"].map(String::from);
    assert_eq!(open(&file(&PARENT_AND_CHILD, "", &content, "")), (marked.to_vec(), false));
    let left_out = ["0 Parent hidden", "0 Child", "1 red", "0 Page 1", "1 green"].map(String::from);
    let content = format!("/OC /G1 BDC {RED} EMC {GREEN}");
    assert_eq!(open(&file(&PARENT_AND_CHILD, "", &content, &format!("/OFF [{{0}}] {NESTED}"))), (left_out.to_vec(), false));
}

/// Tags that draw nothing add no second layer to a group whose art is on another one.
#[test]
fn an_empty_tag_adds_no_layer_to_a_group_with_art() {
    let hidden = format!("/OFF [{{0}}] {NESTED}");
    let content = format!("/OC /G1 BDC EMC {}", inside());
    let opened = open(&file(&PARENT_AND_CHILD, "", &content, &hidden));
    assert_eq!(opened, (["0 Parent hidden", "1 red", "1 Child", "2 blue"].map(String::from).to_vec(), false));
    let content = format!("/OC /G1 BDC {RED} EMC /OC /G0 BDC /OC /G1 BDC EMC EMC");
    let opened = open(&file(&PARENT_AND_CHILD, "", &content, &hidden));
    assert_eq!(opened, (["0 Child", "1 red", "0 Parent hidden"].map(String::from).to_vec(), false));
}

/// An empty tag of a top-level group opens that group's empty layer with its own print state, whatever the
/// content round the tag does. One of a group listed under another opens an empty sublayer in the layer of
/// that group, which opens too when it has none yet.
#[test]
fn a_group_without_art_opens_with_its_own_states() {
    let notes = [("Child", ""), ("Notes", "/Usage << /Print << /PrintState /OFF >> >>")];
    let content = format!("{GREEN} /OC /G1 BDC /OC /G0 BDC EMC EMC");
    let expected = ["0 Page 1", "1 green", "0 Notes withheld", "0 Child"].map(String::from);
    assert_eq!(open(&file(&notes, "", &content, "")), (expected.to_vec(), false));
    let content = format!("{GREEN} /OC /G1 BDC EMC");
    let expected = ["0 Page 1", "1 green", "0 Parent hidden", "1 Child"].map(String::from);
    assert_eq!(open(&file(&PARENT_AND_CHILD, "", &content, &format!("/OFF [{{0}}] {NESTED}"))), (expected.to_vec(), false));
    let expected = ["0 Page 1", "1 green", "0 Parent", "1 Child"].map(String::from);
    assert_eq!(open(&file(&PARENT_AND_CHILD, "", &content, NESTED)), (expected.to_vec(), false));
    let content = format!("/OC /G0 BDC {RED} EMC /OC /G1 BDC EMC");
    let expected = ["0 Parent", "1 red", "1 Child"].map(String::from);
    assert_eq!(open(&file(&PARENT_AND_CHILD, "", &content, NESTED)), (expected.to_vec(), false));
}

/// The empty sublayers of a layer are in the order the page marks their groups, among those with art. A
/// group that isn't marked opens when an empty one is listed under it.
#[test]
fn empty_sublayers_open_in_the_order_the_page_marks_them() {
    let opened = |groups: &[(&str, &str)], extra: &str, content: &str, config: &str| open(&file(groups, extra, content, config));
    let siblings = [("Parent", ""), ("Low", ""), ("Mid", ""), ("High", "")];
    let order = "/Order [{0} [{3} {2} {1}]]";
    let content = format!("/OC /G0 BDC {RED} EMC /OC /G1 BDC {GREEN} EMC /OC /G2 BDC EMC /OC /G3 BDC {BLUE} EMC");
    let between = ["0 Parent", "1 red", "1 Low", "2 green", "1 Mid", "1 High", "2 blue"].map(String::from);
    assert_eq!(opened(&siblings, "", &content, order), (between.to_vec(), false));
    let content = format!("{GREEN} /OC /G1 BDC EMC /OC /G2 BDC EMC /OC /G3 BDC EMC");
    let all_empty = ["0 Page 1", "1 green", "0 Parent", "1 Low", "1 Mid", "1 High"].map(String::from);
    assert_eq!(opened(&siblings, "", &content, order), (all_empty.to_vec(), false));

    let deeper = [("Top", ""), ("Mid", ""), ("Low", "")];
    let content = format!("{GREEN} /OC /G2 BDC EMC");
    let unmarked = ["0 Page 1", "1 green", "0 Top", "1 Mid", "2 Low"].map(String::from);
    assert_eq!(opened(&deeper, "", &content, "/Order [{0} [{1} [{2}]]]"), (unmarked.to_vec(), false));
    // It goes where the first of those listed under it is marked.
    let branch = [("Parent", ""), ("Branch", ""), ("One", ""), ("Two", ""), ("Other", "")];
    let content = format!("/OC /G2 BDC EMC /OC /G4 BDC {BLUE} EMC /OC /G3 BDC EMC");
    let first_mark = ["0 Parent", "1 Branch", "2 One", "2 Two", "1 Other", "2 blue"].map(String::from);
    assert_eq!(opened(&branch, "", &content, "/Order [{0} [{4} {1} [{3} {2}]]]"), (first_mark.to_vec(), false));

    // A group after it can have two layers there: one for its art in content that doesn't print is first.
    let twice = [("Parent", ""), ("Empty", ""), ("Child", ""), ("Notes", "/Usage << /Print << /PrintState /OFF >> >>")];
    let content = format!("/OC /G1 BDC EMC /OC /G3 BDC /OC /G2 BDC {BLUE} EMC EMC /OC /G2 BDC {RED} EMC");
    let below_both = ["0 Parent", "1 Empty", "1 Child withheld", "2 blue", "1 Child", "2 red", "0 Notes withheld"].map(String::from);
    assert_eq!(opened(&twice, "", &content, "/Order [{3} {0} [{2} {1}]]"), (below_both.to_vec(), false));

    // The parent's layer is a copy, which prints.
    let withheld = [("Parent", "/Usage << /Print << /PrintState /OFF >> >>"), ("Child", "")];
    let any = "<< /Type /OCMD /OCGs [{0} {1}] >>";
    let content = format!("/OC /M BDC {BLUE} EMC /OC /G1 BDC EMC");
    let in_copy = ["0 Parent", "1 blue", "1 Child"].map(String::from);
    assert_eq!(opened(&withheld, any, &content, NESTED), (in_copy.to_vec(), false));
}

/// Empty layers are in the order the page marks their groups, each below the groups marked after it, also
/// where the layers of those groups stack in another order than they are first marked in, because their art
/// overlaps. So are the empty sublayers of a layer.
#[test]
fn empty_layers_keep_their_order_among_layers_drawn_in_another_order() {
    let over_blue = "1 0 0 rg 60 60 20 20 re f";
    let content = format!("/OC /G1 BDC EMC /OC /G2 BDC EMC /OC /G3 BDC EMC /OC /G4 BDC {BLUE} EMC /OC /G2 BDC {over_blue} EMC");
    let groups = [("Parent", ""), ("One", ""), ("Later", ""), ("Two", ""), ("Earlier", "")];
    for (order, expected) in [
        ("", vec!["0 One", "0 Two", "0 Earlier", "1 blue", "0 Later", "1 red"]),
        ("/Order [{0} [{1} {2} {3} {4}]]", vec!["0 Parent", "1 One", "1 Two", "1 Earlier", "2 blue", "1 Later", "2 red"]),
    ] {
        let expected: Vec<String> = expected.into_iter().map(String::from).collect();
        assert_eq!(open(&file(&groups, "", &content, order)), (expected, false), "{order}");
    }
}

#[test]
fn an_empty_sublayer_precedes_art_moved_out_of_a_skipped_ancestor() {
    let groups = [("Parent", ""), ("Empty", ""), ("Hidden", ""), ("Low", ""), ("Other", "")];
    let content = format!("/OC /G1 BDC EMC /OC /G3 BDC {RED} EMC /OC /G4 BDC {BLUE} EMC");
    let opened = open(&file(&groups, "", &content, "/OFF [{2}] /Order [{0} [{1} {2} [{3}] {4}]]"));
    let expected = ["0 Parent", "1 Empty", "1 Low", "2 red", "1 Hidden hidden", "1 Other", "2 blue"].map(String::from);
    assert_eq!(opened, (expected.to_vec(), false));
}

/// A sublayer that is empty on every page is below the one that a later page marks after it, also when that
/// page marks a group of another layer between them.
#[test]
fn a_later_page_places_an_empty_sublayer_among_the_others() {
    let [parent, low, high, other] = [0, 1, 2, 3].map(|i| first_extra(2) + i);
    let resources = format!("/Properties << /Low {low} 0 R /High {high} 0 R /Other {other} 0 R >>");
    let page = |content: &str| PdfPage { resources: resources.clone(), ..PdfPage::new(100.0, 100.0, content) };
    let pages = [
        page(&format!("/OC /High BDC {BLUE} EMC /OC /Other BDC EMC")),
        page(&format!("/OC /Low BDC EMC /OC /Other BDC EMC /OC /High BDC {RED} EMC")),
    ];
    let groups = ["Parent", "Low", "High", "Other"].map(|name| format!("<< /Type /OCG /Name ({name}) >>"));
    let refs = format!("{parent} 0 R {low} 0 R {high} 0 R {other} 0 R");
    let catalog = format!("/OCProperties << /OCGs [{refs}] /D << /Order [{other} 0 R {parent} 0 R [{high} 0 R {low} 0 R]] >> >> ");
    let bytes = pdf_with_catalog(&pages, &groups.each_ref().map(String::as_str), &catalog, None);
    let expected = ["0 Parent", "1 Low", "1 High", "2 blue", "2 red", "0 Other"].map(String::from);
    assert_eq!(open(&bytes), (expected.to_vec(), false));
}

/// Content that shows because of a group that is on goes to the layer of that group, whichever group its
/// membership dictionary names first, and also when only a visibility expression names one.
#[test]
fn a_membership_puts_shown_content_on_the_layer_of_a_group_that_is_on() {
    const NO_PRINT: &str = "/Usage << /Print << /PrintState /OFF >> >>";
    let groups = [("Off", ""), ("Notes", NO_PRINT)];
    let content = format!("{GREEN} /OC /M BDC {BLUE} EMC");
    let opened = |member: &str| open(&file(&groups, &format!("<< /Type /OCMD {member} >>"), &content, "/OFF [{0}]"));
    let on_notes = ["0 Page 1", "1 green", "0 Notes withheld", "1 blue"].map(String::from);
    for member in ["/OCGs [{0} {1}]", "/VE [/Or {0} {1}]", "/OCGs {0} /VE [/And [/Not {0}] {1}]", "/VE [/Not [/Not {1}]]"] {
        assert_eq!(opened(member), (on_notes.to_vec(), false), "{member}");
    }
    // A part of the expression that is false doesn't show the content, though one of its groups is on.
    let groups = [("Off", ""), ("Notes", NO_PRINT), ("Other", "")];
    let member = "<< /Type /OCMD /VE [/Or [/And {2} {0}] {1}] >>";
    assert_eq!(open(&file(&groups, member, &content, "/OFF [{0}]")), (on_notes.to_vec(), false));
    // The content shows because the group is off, so it belongs to none that is on.
    let on_the_page = ["0 Page 1", "1 green", "1 blue"].map(String::from);
    assert_eq!(opened("/VE [/Not {0}]"), (on_the_page.to_vec(), false));
}

/// A valid visibility expression decides which group shows the content, whichever groups `/OCGs` names.
/// Content that shows because a group is off stays on the layer round it.
#[test]
fn a_membership_puts_no_content_on_the_layer_of_a_group_that_does_not_show_it() {
    let groups = [("A", ""), ("Off", ""), ("C", "")];
    let content = format!("{GREEN} /OC /M BDC {BLUE} EMC");
    let on = |layer: &str| vec!["0 Page 1".to_string(), "1 green".into(), format!("0 {layer}"), "1 blue".into()];
    let on_the_page = ["0 Page 1", "1 green", "1 blue"].map(String::from).to_vec();
    for (member, want) in [
        ("/OCGs [{0}] /VE [/Or [/And {0} {1}] {2}]", on("C")),
        ("/OCGs [{0}] /VE [/Not {1}]", on_the_page.clone()),
        ("/VE [/Or [/Not {0}] [/Not {1}]]", on_the_page.clone()),
        ("/OCGs [{0} {1}] /P /AnyOff", on_the_page.clone()),
        ("/OCGs [{1} {0}] /P /AnyOff", on_the_page.clone()),
        ("/OCGs [{1}] /P /AllOff", on_the_page),
        // A `/Not` takes one operand, so the policy decides.
        ("/OCGs [{0}] /VE [/Not {1} {2}]", on("A")),
    ] {
        let opened = open(&file(&groups, &format!("<< /Type /OCMD {member} >>"), &content, "/OFF [{1}]"));
        assert_eq!(opened.0, want, "{member}");
    }
}

/// A group that the catalog doesn't list is on, so content that shows because of it goes to its layer.
#[test]
fn a_membership_puts_content_on_the_layer_of_a_group_the_catalog_does_not_list() {
    let [off, loose, listed, member] = [0, 1, 2, 3].map(|i| first_extra(1) + i);
    let mut objects: Vec<String> = ["Off", "Loose", "Listed"].iter().map(|name| format!("<< /Type /OCG /Name ({name}) >>")).collect();
    objects.push(format!("<< /Type /OCMD /OCGs [{off} 0 R {loose} 0 R {listed} 0 R] >>"));
    let resources = format!("/Properties << /M {member} 0 R >>");
    let page = PdfPage { resources, ..PdfPage::new(100.0, 100.0, &format!("/OC /M BDC {BLUE} EMC")) };
    let catalog = format!("/OCProperties << /OCGs [{off} 0 R {listed} 0 R] /D << /OFF [{off} 0 R] >> >> ");
    let objects: Vec<&str> = objects.iter().map(String::as_str).collect();
    let opened = open(&pdf_with_catalog(&[page], &objects, &catalog, None));
    assert_eq!(opened, (["0 Loose", "1 blue"].map(String::from).to_vec(), false));
}

/// Print states follow the content like the visibility. A lock only keeps a viewer's user from changing
/// a group's state, so it moves no layer.
#[test]
fn print_states_follow_the_content_and_locks_the_order() {
    let withheld = [("Parent", "/Usage << /Print << /PrintState /OFF >> >>"), ("Child", "")];
    let opened = |groups: &[(&str, &str)], extra: &str, content: &str, config: &str| open(&file(groups, extra, content, config)).0;
    assert_eq!(opened(&withheld, "", &apart(), NESTED), ["0 Parent withheld", "1 red", "0 Child", "1 blue"]);
    assert_eq!(opened(&withheld, "", &inside(), NESTED), ["0 Parent withheld", "1 red", "1 Child", "2 blue"]);
    // A membership that needs both groups prints only where the parent does.
    let both = "<< /Type /OCMD /OCGs [{1} {0}] /P /AllOn >>";
    let content = format!("/OC /M BDC {BLUE} EMC");
    assert_eq!(opened(&withheld, both, &content, NESTED), ["0 Parent withheld", "1 Child", "2 blue"]);
    // A visibility expression decides before the policy, which any of the groups would satisfy.
    let both = "<< /Type /OCMD /OCGs [{1} {0}] /VE [/And {1} {0}] >>";
    assert_eq!(opened(&withheld, both, &content, NESTED), ["0 Parent withheld", "1 Child", "2 blue"]);
    // One that needs any of them prints with the child, also when it names the parent first.
    let any = "<< /Type /OCMD /OCGs [{0} {1}] >>";
    assert_eq!(opened(&withheld, any, &content, NESTED), ["0 Parent", "1 blue"]);
    // The content of a form that is the parent's prints only where the parent does.
    let form = stream("/Subtype /Form /BBox [0 0 100 100] /OC {0}", &format!("/OC /G1 BDC {BLUE} EMC"));
    assert_eq!(opened(&withheld, &form, "/F Do", NESTED), ["0 Parent withheld", "1 Child", "2 blue"]);
    let locked = format!("/Locked [{{0}}] {NESTED}");
    assert_eq!(opened(&PARENT_AND_CHILD, "", &apart(), &locked), ["0 Parent locked", "1 red", "1 Child", "2 blue"]);
}

/// Art that a group draws in the content of one that doesn't print stays out of prints, also where the
/// order doesn't list the one under the other. The rest of the group's art prints.
#[test]
fn content_that_does_not_print_keeps_other_groups_in_it_from_printing() {
    let groups = [("Parent", ""), ("Child", ""), ("Notes", "/Usage << /Print << /PrintState /OFF >> >>")];
    let content = format!("/OC /G1 BDC {RED} EMC /OC /G2 BDC /OC /G1 BDC {BLUE} EMC EMC");
    let expected: &[&str] = &["0 Child", "1 red", "0 Notes withheld", "0 Child withheld", "1 blue"];
    let with_parent: &[&str] = &["0 Parent hidden", "0 Child", "1 red", "0 Notes withheld", "0 Child withheld", "1 blue"];
    for (config, expected) in [(String::new(), expected), (format!("/OFF [{{0}}] {NESTED}"), with_parent)] {
        let (opened, skipped) = open(&file(&groups, "", &content, &config));
        assert_eq!(opened, expected, "{config}");
        assert!(!skipped, "{config}");
    }
}

/// Export draws a sublayer in its layer's content, so a hidden layer keeps its sublayers, and layers
/// that opened apart stay so.
#[test]
fn saved_layers_reopen_as_they_were() {
    let mut d = Document::new(100.0, 100.0);
    d.layers.clear();
    let mut layer = |name: &str, x: f64, color: Color| {
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 10.0, x + 20.0, 30.0));
        let art = Node::path(d.alloc_id(), square, Appearance::basic(Paint::solid(color), Paint::None, 0.0));
        let mut layer = Node::layer(d.alloc_id(), name, LayerColor::Preset(0));
        layer.children_mut().unwrap().push(art.into());
        layer
    };
    let mut parent = layer("Parent", 10.0, Color::rgb(1.0, 0.0, 0.0));
    let child = layer("Child", 40.0, Color::rgb(0.0, 0.0, 1.0));
    parent.visible = false;
    parent.children_mut().unwrap().push(child.into());
    d.layers.push(parent.into());
    let save = |d: &Document| {
        let settings: PdfSettings = serde_json::from_value(serde_json::json!({ "createLayers": true })).unwrap();
        export_with_report(d, &PdfOptions { settings, ..Default::default() }).unwrap().bytes
    };
    let nested = ["0 Parent hidden", "1 red", "1 Child", "2 blue"];
    let apart = import(&file(&PARENT_AND_CHILD, "", &apart(), &format!("/OFF [{{0}}] {NESTED}"))).unwrap();
    for (mut d, expected) in [(d, nested), (apart, ["0 Parent hidden", "1 red", "0 Child", "1 blue"])] {
        for _ in 0..2 {
            d = import(&save(&d)).unwrap();
            assert_eq!(rows(&d), expected);
        }
    }
}
