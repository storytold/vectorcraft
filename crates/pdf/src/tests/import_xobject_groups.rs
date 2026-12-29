//! Forms and images with an optional content group of their own (`/OC` in their dictionary): their art
//! prints as that group and the content round it say.

use vectorcraft_doc::{Document, source::Chunks};
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with_catalog};

use super::import_layer_nesting::{BLUE, GREEN, NESTED, RED, rows};
use crate::import_scan::{FontNames, Ocgs, scan_page};
use crate::tests_import_fidelity::stream;
use crate::*;

const NO_PRINT: &str = "/Usage << /Print << /PrintState /OFF >> >>";
const VIEW_OFF: &str = "/Usage << /View << /ViewState /OFF >> >>";
/// A group that doesn't print and one that does.
const NOTES_AND_CHILD: [(&str, &str); 2] = [("Notes", NO_PRINT), ("Child", "")];

/// A page drawing `content` with the groups `groups` (`/G0`, `/G1` … on the page) and the forms and
/// images `xobjects` (`/X0`, `/X1` …), and the default configuration `config`. `{0}`, `{1}` … stand
/// for the groups in `xobjects` and `config`, and `{x0}`, `{x1}` … for the forms and images.
fn file(groups: &[(&str, &str)], xobjects: &[String], content: &str, config: &str) -> Vec<u8> {
    let first = first_extra(1);
    let refs = |from: usize, count: usize| (from..from + count).map(|n| format!("{n} 0 R")).collect::<Vec<_>>();
    let (group_refs, xobject_refs) = (refs(first, groups.len()), refs(first + groups.len(), xobjects.len()));
    let fill = |s: &str| {
        let s = group_refs.iter().enumerate().fold(s.to_string(), |s, (i, r)| s.replace(&format!("{{{i}}}"), r));
        xobject_refs.iter().enumerate().fold(s, |s, (i, r)| s.replace(&format!("{{x{i}}}"), r))
    };
    let named = |prefix: &str, refs: &[String]| refs.iter().enumerate().map(|(i, r)| format!("/{prefix}{i} {r} ")).collect::<String>();
    let mut objects: Vec<String> = groups.iter().map(|(name, usage)| format!("<< /Type /OCG /Name ({name}) {usage} >>")).collect();
    objects.extend(xobjects.iter().map(|x| fill(x)));
    let resources =
        format!("/Properties << {} >> /XObject << {} >> /ExtGState << /Half << /ca 0.5 >> >>", named("G", &group_refs), named("X", &xobject_refs));
    let page = PdfPage { resources, ..PdfPage::new(100.0, 100.0, content) };
    let catalog = format!("/OCProperties << /OCGs [{}] /D << {} >> >> ", group_refs.join(" "), fill(config));
    let objects: Vec<&str> = objects.iter().map(String::as_str).collect();
    pdf_with_catalog(&[page], &objects, &catalog, None)
}

/// A form drawing `content`, with more entries `entries`.
fn form(entries: &str, content: &str) -> String {
    stream(&format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] {entries}"), content)
}

/// An image of one gray pixel, with more entries `entries`.
fn image(entries: &str) -> String {
    stream(&format!("/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 {entries}"), "g")
}

/// The rows of `bytes` as they open, with no warning of art that is on another layer or left out.
#[track_caller]
fn opened(bytes: &[u8]) -> Vec<String> {
    let r = import_with_report(bytes, &ImportOptions::default()).unwrap();
    assert!(!r.warnings.iter().any(|w| w.contains("layer")), "{:?}", r.warnings);
    rows(&r.document)
}

/// The rows of `bytes` as they open, with the one warning that art on a layer that doesn't print shares
/// a group that prints.
#[track_caller]
fn opened_printing_whole(bytes: &[u8]) -> Vec<String> {
    let r = import_with_report(bytes, &ImportOptions::default()).unwrap();
    let layers: Vec<&String> = r.warnings.iter().filter(|w| w.contains("layer")).collect();
    assert!(matches!(layers[..], [w] if w.as_str() == crate::import::WITHHELD_ART_PRINTS), "{:?}", r.warnings);
    rows(&r.document)
}

/// Draws the form `/X0`.
const DRAWN: &str = "q /X0 Do Q";
/// Draws the image `/X0` in the top right corner.
const DRAWN_IMAGE: &str = "q 20 0 0 20 70 70 cm /X0 Do Q";

#[test]
fn art_of_a_group_that_does_not_print_opens_on_its_layer() {
    let blue = form("/OC {0}", BLUE);
    let picture = image("/OC {0}");
    for (xobject, drawn, row) in [(blue, DRAWN, "1 blue"), (picture, DRAWN_IMAGE, "1 other")] {
        let xobjects = [xobject];
        let on_the_page = opened(&file(&NOTES_AND_CHILD, &xobjects, &format!("{RED} {drawn}"), ""));
        assert_eq!(on_the_page, ["0 Page 1", "1 red", "0 Notes withheld", row]);
        let in_a_tag = opened(&file(&NOTES_AND_CHILD, &xobjects, &format!("/OC /G1 BDC {RED} {drawn} EMC"), ""));
        assert_eq!(in_a_tag, ["0 Child", "1 red", "0 Notes withheld", row]);
    }
}

/// No configuration turns the group off, so its art is drawn. Its layer opens hidden, as it does for a tag.
#[test]
fn art_of_a_group_whose_view_state_is_off_opens_on_its_hidden_layer() {
    let groups = [("Draft", VIEW_OFF)];
    let opened = |xobject: String, drawn: &str| opened(&file(&groups, &[xobject], &format!("{RED} {drawn}"), ""));
    assert_eq!(opened(form("/OC {0}", BLUE), DRAWN), ["0 Page 1", "1 red", "0 Draft hidden", "1 blue"]);
    assert_eq!(opened(image("/OC {0}"), DRAWN_IMAGE), ["0 Page 1", "1 red", "0 Draft hidden", "1 other"]);
    // With a membership dictionary it stays on the layer of the art round it.
    let member = "/OC << /Type /OCMD /OCGs {0} >>";
    assert_eq!(opened(form(member, BLUE), DRAWN), ["0 Page 1", "1 red", "1 blue"]);
    assert_eq!(opened(image(member), DRAWN_IMAGE), ["0 Page 1", "1 red", "1 other"]);
}

/// The tag's group is listed under the one that doesn't print, and its art outside the form prints.
#[test]
fn art_of_a_parent_that_does_not_print_leaves_the_child_it_is_drawn_in() {
    let groups = [("Parent", NO_PRINT), ("Child", "")];
    let content = format!("/OC /G1 BDC {RED} {DRAWN} EMC");
    let rows = opened(&file(&groups, &[form("/OC {0}", BLUE)], &content, NESTED));
    assert_eq!(rows, ["0 Child", "1 red", "0 Parent withheld", "1 blue"]);
}

/// The membership dictionary needs a group that doesn't print, and names one that does first.
#[test]
fn a_membership_dictionary_of_a_form_decides_as_that_of_a_tag_does() {
    let both = "/OC << /Type /OCMD /OCGs [{1} {0}] /P /AllOn >>";
    let any = "/OC << /Type /OCMD /OCGs [{0} {1}] >>";
    let file = |entries: &str| file(&NOTES_AND_CHILD, &[form(entries, BLUE)], DRAWN, "");
    assert_eq!(opened(&file(both)), ["0 Child withheld", "1 blue"]);
    // Art that prints as the page's does stays on the page's layer.
    assert_eq!(opened(&file(any)), ["0 Page 1", "1 blue"]);
}

/// The first group of the membership dictionary is off, so the one that shows the form takes its art.
#[test]
fn a_membership_dictionary_puts_a_form_on_the_layer_of_a_group_that_is_on() {
    let groups = [("Draft", ""), ("Notes", NO_PRINT)];
    let any = form("/OC << /Type /OCMD /OCGs [{0} {1}] >>", BLUE);
    assert_eq!(opened(&file(&groups, &[any], DRAWN, "/OFF [{0}]")), ["0 Notes withheld", "1 blue"]);
}

#[test]
fn a_membership_dictionary_uses_the_print_state_of_a_group_outside_the_catalog() {
    let off = first_extra(1);
    let (loose, member, xobject) = (off + 1, off + 2, off + 3);
    let catalog = format!("/OCProperties << /OCGs [{off} 0 R] /D << /OFF [{off} 0 R] >> >>");
    let loose_group = format!("<< /Type /OCG /Name (Loose) {NO_PRINT} >>");
    let membership = format!("<< /Type /OCMD /OCGs [{off} 0 R {loose} 0 R] >>");
    let blue = form(&format!("/OC {member} 0 R"), BLUE);
    let objects = ["<< /Type /OCG /Name (Off) >>", &loose_group, &membership, &blue];
    let resources = format!("/Properties << /M {member} 0 R >> /XObject << /X0 {xobject} 0 R >>");
    for drawn in [format!("/OC /M BDC {BLUE} EMC"), DRAWN.to_owned()] {
        let page = PdfPage { resources: resources.clone(), ..PdfPage::new(100.0, 100.0, &format!("{RED} {drawn}")) };
        let bytes = pdf_with_catalog(&[page], &objects, &catalog, None);
        assert_eq!(opened(&bytes), ["0 Page 1", "1 red", "0 Loose withheld", "1 blue"]);

        // Check the first walk, when only the catalog groups are known.
        let pdf = craft::pdf::syntax::Pdf::new(bytes).unwrap();
        let mut groups = Ocgs::read(&pdf);
        let most = pdf.decode_limits().max_decoded_stream();
        let scan = scan_page(&pdf.pages()[0], &mut groups, false, &mut FontNames::new(), most, Chunks::default()).unwrap();
        let layer = scan.tags.iter().find_map(|&(_, layer)| layer).unwrap();
        assert_eq!(groups.list[layer].name, "Loose");
        assert!(scan.withheld.contains(&layer));
    }
}

/// The dictionary names its groups in a visibility expression alone.
#[test]
fn a_visibility_expression_puts_a_form_or_an_image_on_the_layer_of_its_group() {
    let groups = [("Draft", ""), ("Notes", NO_PRINT)];
    let member = "/OC << /Type /OCMD /VE [/And [/Not {0}] {1}] >>";
    for (xobject, drawn, row) in [(form(member, BLUE), DRAWN, "1 blue"), (image(member), DRAWN_IMAGE, "1 other")] {
        let rows = opened(&file(&groups, &[xobject], &format!("{RED} {drawn}"), "/OFF [{0}]"));
        assert_eq!(rows, ["0 Page 1", "1 red", "0 Notes withheld", row]);
    }
    // The expression takes precedence over the group in `/OCGs`, which is on too.
    let groups = [("Draft", ""), ("Off", ""), ("Notes", NO_PRINT)];
    let member = "/OC << /Type /OCMD /OCGs [{0}] /VE [/Or [/And {0} {1}] {2}] >>";
    let rows = opened(&file(&groups, &[form(member, BLUE)], &format!("{RED} {DRAWN}"), "/OFF [{1}]"));
    assert_eq!(rows, ["0 Page 1", "1 red", "0 Notes withheld", "1 blue"]);
}

#[test]
fn a_form_drawn_in_two_tags_has_a_layer_for_each() {
    let groups = [("Notes", NO_PRINT), ("Child", ""), ("Proof", NO_PRINT)];
    let content = format!("/OC /G1 BDC {RED} {DRAWN} EMC /OC /G2 BDC {DRAWN} EMC");
    let rows = opened(&file(&groups, &[form("/OC {0}", BLUE)], &content, ""));
    assert_eq!(rows, ["0 Child", "1 red", "0 Notes withheld", "1 blue", "0 Proof withheld", "1 blue"]);
}

#[test]
fn an_image_that_does_not_print_leaves_the_form_round_it() {
    let nested = "/Resources << /XObject << /X0 {x1} >> >>";
    let outer = |entries: &str| form(&format!("{nested} {entries}"), &format!("{RED} {DRAWN_IMAGE}"));
    let printing = file(&NOTES_AND_CHILD, &[outer("/OC {1}"), image("/OC {0}")], DRAWN, "");
    assert_eq!(opened(&printing), ["0 Page 1", "1 red", "0 Notes withheld", "1 other"]);
    // What is drawn in the content of a form that doesn't print stays on that form's layer.
    let withheld = file(&NOTES_AND_CHILD, &[outer("/OC {0}"), image("/OC {1}")], DRAWN, "");
    assert_eq!(opened(&withheld), ["0 Notes withheld", "1 red", "1 other"]);
}

/// A transparency group is one object on one layer. With art that prints in it, all of it does, with a
/// warning.
#[test]
fn a_transparency_group_prints_unless_all_of_it_does_not() {
    let entries = "/Group << /S /Transparency >> /Resources << /XObject << /X0 {x1} >> >>";
    let content = format!("/Half gs {DRAWN}");
    let around = form(entries, &format!("{DRAWN_IMAGE} {RED}"));
    let rows = opened_printing_whole(&file(&NOTES_AND_CHILD, &[around, image("/OC {0}")], &content, ""));
    assert_eq!(rows, ["0 Page 1", "1 other", "0 Notes withheld"]);
    // A tag of another group that doesn't print comes before the art that does.
    let groups = [("Notes", NO_PRINT), ("Proof", NO_PRINT)];
    let entries = "/Group << /S /Transparency >> /Resources << /XObject << /X0 {x1} >> /Properties << /G1 {1} >> >>";
    let around = form(entries, &format!("{DRAWN_IMAGE} /OC /G1 BDC {GREEN} EMC {RED}"));
    let rows = opened_printing_whole(&file(&groups, &[around, image("/OC {0}")], &content, ""));
    assert_eq!(rows, ["0 Page 1", "1 other", "0 Notes withheld", "0 Proof withheld"]);
    let own = form("/Group << /S /Transparency >> /OC {0}", &format!("{RED} {GREEN}"));
    let rows = opened(&file(&NOTES_AND_CHILD, &[own], &content, ""));
    assert_eq!(rows, ["0 Notes withheld", "1 other"]);
}

/// The form begins a marked-content sequence and doesn't end it.
#[test]
fn an_open_sequence_ends_with_its_form() {
    let xobjects = [form("/OC {0}", &format!("/Span BMC {BLUE}"))];
    let rows = opened(&file(&NOTES_AND_CHILD, &xobjects, &format!("{DRAWN} {RED}"), ""));
    assert_eq!(rows, ["0 Notes withheld", "1 blue", "0 Page 1", "1 red"]);
}

/// An `EMC` in a form does not end a sequence of the page.
#[test]
fn an_emc_of_a_form_ends_no_sequence_of_the_page() {
    let xobjects = [form("", &format!("EMC {BLUE}"))];
    let rows = opened(&file(&NOTES_AND_CHILD, &xobjects, &format!("/OC /G0 BDC {DRAWN} {RED} EMC {GREEN}"), ""));
    assert_eq!(rows, ["0 Notes withheld", "1 blue", "1 red", "0 Page 1", "1 green"]);
}

/// A path that waits to become a clip cuts nothing beyond the form or the page part that began it.
#[test]
fn a_clip_left_unfinished_stays_in_its_content_stream() {
    // With the red square as a clip, the last form would have no room and its mark would be passed over.
    let after = format!("{RED} 70 70 20 20 re W n {DRAWN}");
    for (form_end, page_start) in [("0 0 1 1 re W", ""), ("", "0 0 1 1 re W")] {
        let xobjects = [form("/OC {0}", &format!("{BLUE} {form_end}"))];
        let rows = opened(&file(&NOTES_AND_CHILD, &xobjects, &format!("{page_start} {DRAWN} {after}"), ""));
        assert_eq!(rows.iter().filter(|row| row.as_str() == "1 red").count(), 1, "{rows:?}");
        assert_eq!(rows.iter().filter(|row| row.ends_with("blue")).count(), 2, "{rows:?}");
    }
}

/// The form leaves two sequences of a group that is off open. Both end with the form, and the `EMC` after it ends none.
#[test]
fn sequences_left_open_by_a_form_hide_no_art_after_it() {
    let groups = [("Draft", ""), ("Notes", NO_PRINT)];
    let xobjects = [form("/OC {1}", &format!("/OC /G0 BDC /OC /G0 BDC {BLUE}"))];
    let rows = opened(&file(&groups, &xobjects, &format!("{DRAWN} {RED} EMC {GREEN}"), "/OFF [{0}]"));
    assert!(rows.windows(3).any(|art| *art == ["0 Page 1", "1 red", "1 green"]), "{rows:?}");
    assert!(rows.windows(2).any(|art| *art == ["0 Draft hidden", "1 blue"]), "{rows:?}");
}

/// An image without a width draws nothing. The art of the tags after it keeps its layers.
#[test]
fn an_image_that_cannot_be_read_moves_no_other_art() {
    let empty = stream("/Subtype /Image /Width 0 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /OC {0}", "g");
    let content = format!("{DRAWN_IMAGE} /OC /G1 BDC {RED} EMC");
    assert_eq!(opened(&file(&NOTES_AND_CHILD, &[empty], &content, "")), ["0 Notes withheld", "0 Child", "1 red"]);
}

#[test]
fn saved_art_that_does_not_print_reopens_on_its_layer() {
    let save = |d: &Document| {
        let settings: PdfSettings = serde_json::from_value(serde_json::json!({ "createLayers": true })).unwrap();
        export_with_report(d, &PdfOptions { settings, ..Default::default() }).unwrap().bytes
    };
    let groups = [("Parent", NO_PRINT), ("Child", "")];
    for (xobject, drawn, row) in [(form("/OC {0}", BLUE), DRAWN, "1 blue"), (image("/OC {0}"), DRAWN_IMAGE, "1 other")] {
        let content = format!("/OC /G1 BDC {RED} {drawn} EMC");
        let mut d = import(&file(&groups, &[xobject], &content, NESTED)).unwrap();
        for _ in 0..2 {
            d = import(&save(&d)).unwrap();
            assert_eq!(rows(&d), ["0 Child", "1 red", "0 Parent withheld", row]);
        }
    }
}
