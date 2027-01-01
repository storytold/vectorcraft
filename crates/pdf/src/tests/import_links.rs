//! The web links of a PDF come in as the URLs of the objects they cover, or as rectangles without paint where
//! they cover no object of their own, and go out as links again.

use std::sync::Arc;

use craft::pdf::write::backend as krilla;
use craft_geom::{Affine, Rect, shapes};
use krilla::action::LinkAction;
use krilla::annotation::{LinkAnnotation, Target};
use krilla::geom::Point as KPoint;
use krilla::page::PageSettings;
use krilla::text::{Font, TextDirection};
use vectorcraft_color::Color;
use vectorcraft_doc::{Document, LayerColor, Node, NodeId, NodeKind};
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with, pdf_with_catalog};

use super::links::{linked, links, near};
use super::live_text::SOURCE_SANS;
use super::{add, close, doc, rect_node, roundtrip};
use crate::import::{LINK_NAME, LINKS_LAYER, LINKS_LEFT_OUT};
use crate::*;

const RED: Color = Color::Rgb { r: 1.0, g: 0.0, b: 0.0 };
const BLUE: Color = Color::Rgb { r: 0.0, g: 0.0, b: 1.0 };

/// A 200 × 100 pt page with a red square in x 20 to 60 and a blue one in x 100 to 140, both 50 to 80 pt above
/// the bottom of the page, and the link annotations `annotations`.
fn squares(annotations: &str) -> PdfPage {
    let content = "1 0 0 rg 20 50 40 30 re f 0 0 1 rg 100 50 40 30 re f";
    PdfPage { entries: format!("/Annots [{annotations}]"), ..PdfPage::new(200.0, 100.0, content) }
}

/// The rectangles of the red square and of the blue one on the page of [`squares`].
const OVER_RED: [f64; 4] = [20.0, 50.0, 60.0, 80.0];
const OVER_BLUE: [f64; 4] = [100.0, 50.0, 140.0, 80.0];

/// A link annotation over `rect`, y up, that opens the page `name` of a site, with more `entries`.
fn link([x0, y0, x1, y1]: [f64; 4], name: &str, entries: &str) -> String {
    format!("<< /Type /Annot /Subtype /Link /Rect [{x0} {y0} {x1} {y1}] /A << /S /URI /URI ({}) >> {entries} >> ", address(name))
}

fn address(name: &str) -> String {
    format!("https://example.com/{name}")
}

fn open(page: PdfPage) -> Document {
    import(&pdf_with(&[page], &[], None)).unwrap()
}

/// The objects of `d` with a URL, bottom first.
fn with_urls(d: &Document) -> Vec<&Node> {
    let mut found = vec![];
    d.walk(|n| {
        if n.url().is_some() {
            found.push(n);
        }
    });
    found
}

/// Whether `n` is the rectangle of a link, and its address.
fn kind(n: &Node) -> (bool, String) {
    (n.name.as_deref() == Some(LINK_NAME), n.url().unwrap().to_string())
}

fn kinds(d: &Document) -> Vec<(bool, String)> {
    with_urls(d).into_iter().map(kind).collect()
}

/// The boxes of the objects of `d` with a URL.
fn boxes(d: &Document) -> Vec<Rect> {
    with_urls(d).into_iter().map(|n| n.visual_bounds().unwrap()).collect()
}

fn assert_boxes(d: &Document, expected: &[Rect], what: &str) {
    let found = boxes(d);
    assert_eq!(found.len(), expected.len(), "{what}: {found:?}");
    for (found, expected) in found.into_iter().zip(expected) {
        assert!(close(found, *expected, 0.01), "{what}: {found:?}, not {expected:?}");
    }
}

/// The address and the rectangle of each link annotation that the page of an uncompressed file lists, read
/// from the text of the file and not with the PDF reader of the import.
fn written(pdf: &[u8]) -> Vec<(String, [f32; 4])> {
    let text = String::from_utf8_lossy(pdf);
    let between = |s: &str, key: &str, open: char, close: char| {
        let (_, value) = s.split_once(key)?;
        let (value, _) = value.split_once(open)?.1.split_once(close)?;
        Some(value.to_string())
    };
    between(&text, "/Annots", '[', ']')
        .unwrap_or_default()
        .split('R')
        .filter_map(|reference| reference.split_whitespace().next())
        .map(|number| {
            let (_, object) = text.split_once(&format!("\n{number} 0 obj")).unwrap();
            let (object, _) = object.split_once("endobj").unwrap();
            assert!(object.split_whitespace().collect::<String>().contains("/Subtype/Link"), "{object}");
            let rect: Vec<f32> = between(object, "/Rect", '[', ']').unwrap().split_whitespace().map(|n| n.parse().unwrap()).collect();
            (between(object, "/URI", '(', ')').unwrap(), rect.try_into().unwrap())
        })
        .collect()
}

/// Where `r` is on a page `height` pt high, y up.
fn on_page(r: Rect, height: f64) -> [f32; 4] {
    [r.x0, height - r.y1, r.x1, height - r.y0].map(|v| v as f32)
}

/// `d` exported, with every object that has a URL moved by 30 pt to the right and 10 pt down. Checks that the
/// links in the file are those objects, where they are now.
fn check_moved_links(mut d: Document, height: f64) {
    d.edit_nodes_where(|n| n.url().is_some(), |n| n.transform(Affine::translate((30.0, 10.0)), false));
    let expected: Vec<(String, [f32; 4])> =
        with_urls(&d).into_iter().map(|n| (n.url().unwrap().to_string(), on_page(n.visual_bounds().unwrap(), height))).collect();
    let pdf = export(&d, &PdfOptions::uncompressed()).unwrap();
    for found in [written(&pdf), links(&pdf).concat()] {
        assert_eq!(found.len(), expected.len(), "{found:?}");
        for ((address, rect), (expected, at)) in found.iter().zip(&expected) {
            assert_eq!(address, expected);
            assert!(near(*rect, *at), "{address}: {rect:?}, not {at:?}");
        }
    }
}

/// Files often keep the array of a page's annotations and the annotations as objects of their own.
#[test]
fn a_link_over_an_object_moves_and_exports_with_it() {
    let n = first_extra(1);
    let (array, red) = (format!("[null {} 0 R]", n + 1), link(OVER_RED, "red", ""));
    let page = PdfPage { entries: format!("/Annots {n} 0 R"), ..squares("") };
    let d = import(&pdf_with(&[page], &[&array, &red], None)).unwrap();

    assert_eq!(kinds(&d), [(false, address("red"))]);
    assert_boxes(&d, &[Rect::new(20.0, 20.0, 60.0, 50.0)], "the red square");
    check_moved_links(d, 100.0);
}

/// A 300 × 200 pt page with one line of type, and links to the addresses over their areas, y down.
fn line(links: &[(&str, Rect)]) -> Vec<u8> {
    let mut pdf = krilla::Document::new();
    let mut page = pdf.start_page_with(PageSettings::from_wh(300.0, 200.0).unwrap());
    let mut surface = page.surface();
    let font = Font::new(SOURCE_SANS.into(), 0).unwrap();
    surface.draw_text(KPoint::from_xy(20.0, 50.0), font, 24.0, "Visit our site", false, TextDirection::Auto);
    surface.finish();
    for (address, area) in links {
        let area = krilla::geom::Rect::from_ltrb(area.x0 as f32, area.y0 as f32, area.x1 as f32, area.y1 as f32).unwrap();
        let target = Target::Action(LinkAction::new((*address).to_string()).into());
        page.add_annotation(LinkAnnotation::new(area, target).into());
    }
    page.finish();
    pdf.finish().unwrap()
}

#[test]
fn a_link_on_a_line_of_type_is_kept_and_so_is_one_on_a_part_of_it() {
    let plain = import(&line(&[])).unwrap();
    let mut type_boxes = vec![];
    plain.walk(|n| {
        if matches!(n.kind, NodeKind::Text(_)) {
            type_boxes.push(n.visual_bounds().unwrap());
        }
    });
    let [whole] = type_boxes.as_slice() else { panic!("one line of type: {type_boxes:?}") };
    let word = Rect::new(whole.x0, whole.y0, whole.x0 + whole.width() / 3.0, whole.y1);

    let (site, page) = (address("site"), address("page"));
    // A link can be taller than the type measures here, and the same link can be there twice.
    for area in [*whole, whole.inflate(0.0, 0.2 * whole.height())] {
        for count in [1, 2] {
            let on_line = import(&line(&vec![(site.as_str(), area); count])).unwrap();
            assert_eq!(kinds(&on_line), [(false, site.clone())], "{count} over {area:?}");
            assert!(matches!(with_urls(&on_line)[0].kind, NodeKind::Text(_)));
            check_moved_links(on_line, 200.0);
        }
    }

    let on_word = import(&line(&[(page.as_str(), word)])).unwrap();
    assert_eq!(kinds(&on_word), [(true, page.clone())]);
    assert_boxes(&on_word, &[word], "the word");
    assert!(with_urls(&on_word)[0].appearance.items.is_empty(), "nothing is painted");
    check_moved_links(on_word, 200.0);

    // A link on a word of a line that is a link too stays over it.
    let on_both = import(&line(&[(site.as_str(), *whole), (page.as_str(), word)])).unwrap();
    assert_eq!(kinds(&on_both), [(false, site), (true, page)]);
    check_moved_links(on_both, 200.0);
}

#[test]
fn links_are_on_the_art_of_turned_cropped_and_scaled_pages() {
    let page = squares(&[link(OVER_RED, "red", ""), link(OVER_BLUE, "blue", "")].concat());
    for (what, second) in [
        ("turned to the right", PdfPage { rotate: 90, ..page.clone() }),
        ("upside down", PdfPage { rotate: 180, crop: Some([10.0, 0.0, 200.0, 90.0]), ..page.clone() }),
        ("turned to the left", PdfPage { rotate: 270, ..page.clone() }),
        ("cropped through both squares", PdfPage { crop: Some([40.0, 0.0, 120.0, 100.0]), ..page.clone() }),
        ("in units of 2 pt", PdfPage { entries: format!("{} /UserUnit 2", page.entries), ..page.clone() }),
    ] {
        let d = import(&pdf_with(&[squares(""), second], &[], None)).unwrap();
        let found: Vec<(bool, String, Option<Color>)> = with_urls(&d)
            .into_iter()
            .map(|n| {
                let (rectangle, address) = kind(n);
                (rectangle, address, n.appearance.fill().and_then(|f| f.paint.color()))
            })
            .collect();
        assert_eq!(found, [(false, address("red"), Some(RED)), (false, address("blue"), Some(BLUE))], "{what}");
    }
}

/// A link over a small object is on the object when it misses the edges by a little. One that covers much less than
/// the object, or much more, keeps its area.
#[test]
fn a_link_much_smaller_or_larger_than_an_object_keeps_its_area() {
    for (rect, rectangle) in
        [([20.5, 50.5, 27.5, 57.5], false), ([19.5, 49.5, 28.5, 58.5], false), ([22.0, 52.0, 26.0, 56.0], true), ([18.0, 48.0, 30.0, 60.0], true)]
    {
        let entries = format!("/Annots [{}]", link(rect, "icon", ""));
        let d = open(PdfPage { entries, ..PdfPage::new(200.0, 100.0, "1 0 0 rg 20 50 8 8 re f") });
        assert_eq!(kinds(&d), [(rectangle, address("icon"))], "{rect:?}");
        let [x0, y0, x1, y1] = if rectangle { rect } else { [20.0, 50.0, 28.0, 58.0] };
        assert_boxes(&d, &[Rect::new(x0, 100.0 - y1, x1, 100.0 - y0)], &format!("{rect:?}"));
    }
}

/// Viewers show more of these pages than their artboards take, so the right of the first page lies over the
/// second page. A link there goes to no object of the second page, and its rectangle stays on the first one.
#[test]
fn links_stay_on_the_page_that_has_them() {
    // The artboards are 80 pt wide and 36 pt apart, so a place on the first page is 116 pt to the left on the
    // second one.
    let page = |content: &str, annotations: &str| PdfPage {
        entries: format!("/ArtBox [60 0 140 100] /Annots [{annotations}]"),
        ..PdfPage::new(200.0, 100.0, content)
    };
    let (across, past) = (link([130.0, 50.0, 196.0, 80.0], "across", ""), link([180.0, 10.0, 196.0, 30.0], "past", ""));
    let pages = [page("", &format!("{across}{past}")), page("0 0 1 rg 14 50 66 30 re f 64 10 16 20 re f", "")];
    let opts = ImportOptions { crop: CropTo::Art, ..Default::default() };
    let d = import_with_report(&pdf_with(&pages, &[], None), &opts).unwrap().document;
    assert_eq!(d.artboards.iter().map(|a| a.rect.x0).collect::<Vec<_>>(), [0.0, 116.0]);
    assert_eq!(kinds(&d), [(true, address("across"))]);
    assert_boxes(&d, &[Rect::new(70.0, 20.0, 80.0, 50.0)], "the part on the first artboard");
    let pages: Vec<usize> = links(&export(&d, &PdfOptions::uncompressed()).unwrap()).iter().map(Vec::len).collect();
    assert_eq!(pages, [1, 0]);
}

/// An artboard on the bounds of the art cuts the links as it does the page.
#[test]
fn links_are_cut_to_an_artboard_on_the_art() {
    let page = squares(&[link([0.0, 0.0, 200.0, 100.0], "page", ""), link([10.0, 5.0, 50.0, 25.0], "outside", "")].concat());
    let opts = ImportOptions { crop: CropTo::Bounding, ..Default::default() };
    let d = import_with_report(&pdf_with(&[page], &[], None), &opts).unwrap().document;
    assert_eq!(kinds(&d), [(true, address("page"))]);
    assert_boxes(&d, &[d.artboards[0].rect], "the link of the page");
}

#[test]
fn only_web_links_that_show_come_in() {
    let (off, catalog) = (first_extra(1), |n: usize| format!("/OCProperties << /OCGs [{n} 0 R] /D << /OFF [{n} 0 R] >> >> "));
    let over = "/Rect [20 50 60 80]";
    let web = "/A << /S /URI /URI (https://example.com/no) >>";
    let annotations = [
        // Hidden, not shown on a screen, and in a group that is off.
        link(OVER_RED, "no", "/F 2"),
        link(OVER_RED, "no", "/F 36"),
        link(OVER_RED, "no", &format!("/OC {off} 0 R")),
        // Another kind of annotation, action or address.
        format!("<< /Subtype /Square {over} {web} >>"),
        format!("<< /Subtype /Link {over} /A << /S /JavaScript /JS (app.alert\\(1\\)) >> >>"),
        format!("<< /Subtype /Link {over} /A << /S /URI /URI (javascript:alert\\(1\\)) >> >>"),
        format!("<< /Subtype /Link {over} /A << /S /URI /URI (file:///etc/hosts) >> >>"),
        format!("<< /Subtype /Link {over} /A << /S /URI /URI (page.html) >> >>"),
        format!("<< /Subtype /Link {over} /Dest [3 0 R /Fit] >>"),
        // No area on the page.
        format!("<< /Subtype /Link {web} >>"),
        link([20.0, 50.0, 20.0, 80.0], "no", ""),
        link([300.0, 50.0, 340.0, 80.0], "no", ""),
        // No annotations.
        "null 7 (text) [1 2] 99 0 R ".into(),
        // One that shows and prints.
        link(OVER_BLUE, "yes", "/F 4"),
    ]
    .concat();
    let d = import(&pdf_with_catalog(&[squares(&annotations)], &["<< /Type /OCG /Name (Notes) >>"], &catalog(off), None)).unwrap();
    assert_eq!(kinds(&d), [(false, address("yes"))]);
}

/// A link on lines of type covers the box of each of its quadrilaterals that has an area, also one that reaches a
/// little out of its rectangle. One whose quadrilaterals are cut short, too many, farther out or not all numbers
/// covers the rectangle.
#[test]
fn a_link_covers_its_quadrilaterals() {
    let (lines, whole) = ([Rect::new(10.0, 68.0, 90.0, 78.0), Rect::new(10.0, 80.0, 50.0, 90.0)], [Rect::new(10.0, 68.0, 90.0, 90.0)]);
    let rounded = [Rect::new(9.5, 68.0, 90.0, 78.0)];
    let too_many = "10 32 90 32 10 22 90 22 ".repeat(65);
    for (quads, expected) in [
        ("10 32 90 32 10 22 90 22 10 20 50 20 10 10 50 10", &lines[..]),
        ("10 22 90 22 90 32 10 32 10 10 50 10 50 20 10 20", &lines[..]),
        ("10 32 90 32 10 22 90 22 10 20 50 20 10 20 50 20", &lines[..1]),
        ("9.5 32 90 32 9.5 22 90 22", &rounded[..]),
        (too_many.as_str(), &whole[..]),
        ("10 32 90 32 10 22 90", &whole[..]),
        ("10 32 90 32 10 22 90 22 /Bad 10 20 50 20 10 10 50 10", &whole[..]),
        ("10 32 90 32 10 22 90 22 10 20 50 20 10 0 50 0", &whole[..]),
        ("", &whole[..]),
    ] {
        let d = open(squares(&link([10.0, 10.0, 90.0, 32.0], "lines", &format!("/QuadPoints [{quads}]"))));
        assert_boxes(&d, expected, quads);
        assert_eq!(kinds(&d), vec![(true, address("lines")); expected.len()], "{quads}");
    }
}

/// Of links over one another the top one opens, so its rectangle stays over the others. Links that repeat one under
/// them are left out, also where they overlap each other.
#[test]
fn links_over_other_links_stay_on_top() {
    let annotations = [
        link(OVER_RED, "square", ""),
        link(OVER_RED, "top", ""),
        link([10.0, 10.0, 90.0, 40.0], "wide", ""),
        link([20.0, 15.0, 50.0, 35.0], "wide", ""),
        link([40.0, 15.0, 70.0, 35.0], "wide", ""),
        link([60.0, 15.0, 80.0, 35.0], "small", ""),
    ];
    let d = open(squares(&annotations.concat()));
    assert_eq!(kinds(&d), [(false, address("square")), (true, address("top")), (true, address("wide")), (true, address("small"))]);
    check_moved_links(d, 100.0);
}

/// A link that repeats one under it stays where a link to another address lies between the two and overlaps it, also
/// when both of them fit the same object. It is left out where the link between them only meets it.
#[test]
fn a_repeated_link_stays_over_a_link_to_another_address() {
    let (corner, in_red, beside) = ([50.0, 70.0, 90.0, 90.0], [21.0, 51.0, 59.0, 79.0], [60.0, 50.0, 90.0, 80.0]);
    let (blank, part, inner) = ([10.0, 10.0, 90.0, 40.0], [20.0, 15.0, 50.0, 35.0], [30.0, 20.0, 60.0, 30.0]);
    for (what, areas, expected) in [
        ("over a corner of the square", [OVER_RED, corner, in_red], &[(false, "page"), (true, "other"), (true, "page")][..]),
        ("at the edge of the square", [OVER_RED, beside, OVER_RED], &[(false, "page"), (true, "other")][..]),
        ("on a blank area", [blank, part, inner], &[(true, "page"), (true, "other"), (true, "page")][..]),
    ] {
        let [first, between, again] = areas;
        let d = open(squares(&[link(first, "page", ""), link(between, "other", ""), link(again, "page", "")].concat()));
        let expected: Vec<(bool, String)> = expected.iter().map(|&(rectangle, name)| (rectangle, address(name))).collect();
        assert_eq!(kinds(&d), expected, "{what}");
        check_moved_links(d, 100.0);
    }
}

/// Where two links meet, the one that opened there opens there in an export too, however little they share. A link
/// over an object that lies under the other link, or under its object, gets a rectangle for that.
#[test]
fn links_that_meet_keep_their_order() {
    // The blue square covers the right edge of the red one.
    let content = "1 0 0 rg 20 50 40 30 re f 0 0 1 rg 54 50 40 30 re f";
    let (red, blue) = (link([20.0, 50.0, 60.0, 80.0], "red", ""), link([54.0, 50.0, 94.0, 80.0], "blue", ""));
    let corner = link([88.0, 30.0, 190.0, 54.0], "corner", "");
    for (annotations, expected) in [
        (format!("{red}{blue}"), [(false, address("red")), (false, address("blue"))]),
        (format!("{blue}{red}"), [(false, address("blue")), (true, address("red"))]),
        (format!("{blue}{corner}"), [(false, address("blue")), (true, address("corner"))]),
        (format!("{corner}{blue}"), [(true, address("corner")), (true, address("blue"))]),
    ] {
        let d = open(PdfPage { entries: format!("/Annots [{annotations}]"), ..PdfPage::new(200.0, 100.0, content) });
        assert_eq!(kinds(&d), expected);
        let order: Vec<String> = written(&export(&d, &PdfOptions::uncompressed()).unwrap()).into_iter().map(|(address, _)| address).collect();
        assert_eq!(order, expected.map(|(_, address)| address));
    }
}

/// A link on a line thinner than what two links that meet can share overlaps the link under it all the same.
#[test]
fn a_narrow_link_stays_above_the_link_it_overlaps() {
    let annotations = [link([10.0, 50.0, 40.0, 80.0], "wide", ""), link([20.0, 50.0, 20.08, 80.0], "narrow", "")];
    let page = PdfPage { entries: format!("/Annots [{}]", annotations.concat()), ..PdfPage::new(200.0, 100.0, "20 50 0.08 30 re f") };
    let d = open(page);
    assert_eq!(kinds(&d), [(true, address("wide")), (true, address("narrow"))]);
    assert_boxes(&d, &[Rect::new(10.0, 20.0, 40.0, 50.0), Rect::new(20.0, 20.0, 20.08, 50.0)], "wide and narrow links");
}

/// The boxes of two objects can overlap where their links do not. Both keep their links unless one of them would
/// take much of the other link's area.
#[test]
fn links_keep_their_areas_when_an_object_would_cover_too_much() {
    let narrow = "1 0 0 rg 20 50 40 30 re f 0 0 1 rg 58 50 40 30 re f";
    // The link of the blue square leaves out the 3.5 pt at its left that cover a third of the red one.
    let wide = "1 0 0 rg 20 50 11 12 re f 0 0 1 rg 27.5 50 16 16 re f";
    for (content, red, blue, red_box, blue_box, spill) in [
        (narrow, OVER_RED, [60.0, 50.0, 98.0, 80.0], Rect::new(20.0, 20.0, 60.0, 50.0), Rect::new(58.0, 20.0, 98.0, 50.0), false),
        (wide, [20.0, 50.0, 31.0, 62.0], [31.0, 50.0, 43.5, 66.0], Rect::new(20.0, 38.0, 31.0, 50.0), Rect::new(27.5, 34.0, 43.5, 50.0), true),
    ] {
        for blue_first in [false, true] {
            let (red_link, blue_link) = (link(red, "red", ""), link(blue, "blue", ""));
            let annotations = if blue_first { [blue_link, red_link] } else { [red_link, blue_link] };
            let d = open(PdfPage { entries: format!("/Annots [{}]", annotations.concat()), ..PdfPage::new(200.0, 100.0, content) });
            let (expected, areas) = match (spill, blue_first) {
                (false, _) => ([(false, address("red")), (false, address("blue"))], [red_box, blue_box]),
                (true, false) => ([(false, address("red")), (true, address("blue"))], [red_box, Rect::new(31.0, 34.0, 43.5, 50.0)]),
                (true, true) => ([(false, address("blue")), (true, address("red"))], [blue_box, red_box]),
            };
            assert_eq!(kinds(&d), expected, "{content}, blue first: {blue_first}");
            assert_boxes(&d, &areas, "linked objects and rectangles");
        }
    }
}

/// A link that repeats one under it is left out where its address still opens on most of its area without it. The
/// objects of other links can cover more than those links, and the object of the lower link can be smaller than it.
#[test]
fn a_repeated_link_stays_where_objects_would_change_what_opens() {
    // Two squares lie over a red panel, a blue one at its right edge and a green one above that. The links of the
    // squares leave out the 3.5 pt at the left of the blue one and at the bottom of the green one.
    let content = "1 0 0 rg 20 20 120 60 re f 0 0 1 rg 136.5 40 16 16 re f 0 1 0 rg 122.5 52.5 16 16 re f";
    let panel = link([20.0, 20.0, 140.0, 80.0], "panel", "");
    let (edge, upper) = (link([140.0, 40.0, 152.5, 56.0], "edge", ""), link([122.5, 56.0, 138.5, 68.5], "upper", ""));
    let red = ("panel", Rect::new(20.0, 20.0, 140.0, 80.0));
    let (at_edge, above) = (("edge", Rect::new(136.5, 44.0, 152.5, 60.0)), ("upper", Rect::new(122.5, 31.5, 138.5, 47.5)));
    // The blue square covers more than half of the narrow link. Each of the two covers a fifth of the wide one.
    let (narrow, wide) = (link([134.0, 40.0, 140.0, 56.0], "panel", ""), link([122.5, 40.0, 140.0, 56.0], "panel", ""));
    let narrow_area = ("panel", Rect::new(134.0, 44.0, 140.0, 60.0));
    for (what, annotations, objects, rectangle) in [
        ("narrow, last", vec![&panel, &edge, &narrow], vec![red, at_edge], Some(narrow_area)),
        ("narrow, over the panel", vec![&edge, &panel, &narrow], vec![red, at_edge], Some(narrow_area)),
        ("narrow, under the edge", vec![&panel, &narrow, &edge], vec![red], Some(("edge", Rect::new(140.0, 44.0, 152.5, 60.0)))),
        ("wide, last", vec![&panel, &edge, &wide], vec![red, at_edge], None),
        ("wide, under the edge", vec![&panel, &wide, &edge], vec![red, at_edge], None),
        ("wide, over the edge twice", vec![&panel, &edge, &edge, &wide], vec![red, at_edge], None),
        (
            "wide, over both squares",
            vec![&panel, &edge, &upper, &wide],
            vec![red, at_edge, above],
            Some(("panel", Rect::new(122.5, 44.0, 140.0, 60.0))),
        ),
    ] {
        let entries = format!("/Annots [{}]", annotations.into_iter().map(String::as_str).collect::<String>());
        let d = open(PdfPage { entries, ..PdfPage::new(200.0, 100.0, content) });
        let objects = objects.into_iter().map(|(name, area)| ((false, address(name)), area));
        let (expected, areas): (Vec<_>, Vec<_>) = objects.chain(rectangle.map(|(name, area)| ((true, address(name)), area))).unzip();
        assert_eq!(kinds(&d), expected, "{what}");
        assert_boxes(&d, &areas, what);
    }

    // The link of the red square reaches 3.5 pt past it, where most of the other link is.
    let d = open(squares(&[link([20.0, 50.0, 63.5, 80.0], "red", ""), link([59.0, 50.0, 63.5, 80.0], "red", "")].concat()));
    assert_eq!(kinds(&d), [(false, address("red")), (true, address("red"))]);
    assert_boxes(&d, &[Rect::new(20.0, 20.0, 60.0, 50.0), Rect::new(59.0, 20.0, 63.5, 50.0)], "past the red square");

    // Each link to the red box fits it. The blue box in front reaches 3.9 pt past its own link over that box: a fifth of
    // the first link, and more than a quarter of a link that is 15 pt wide, but not of one of 14.5 pt.
    let content = "1 0 0 rg 10 50 18 20 re f 0 0 1 rg 21.1 50 29.9 20 re f";
    let (first, beside) = (link([10.0, 50.0, 28.0, 70.0], "red", ""), link([25.0, 50.0, 51.0, 70.0], "blue", ""));
    for (right, stays) in [(25.0, true), (24.5, false)] {
        let entries = format!("/Annots [{first}{beside}{}]", link([10.0, 50.0, right, 70.0], "red", ""));
        let d = open(PdfPage { entries, ..PdfPage::new(200.0, 100.0, content) });
        let drawn = [(false, address("red")), (false, address("blue")), (true, address("red"))];
        let areas = [Rect::new(10.0, 30.0, 28.0, 50.0), Rect::new(21.1, 30.0, 51.0, 50.0), Rect::new(10.0, 30.0, right, 50.0)];
        let links = if stays { 3 } else { 2 };
        assert_eq!(kinds(&d), drawn[..links], "the last link ends at {right}");
        assert_boxes(&d, &areas[..links], "the links to two boxes");
    }
}

/// A link that repeats another one can stick out of it by less than two edges in the same place are apart. Links that
/// each stick out of the one before do not add up: the last one of these is too far from the first.
#[test]
fn links_that_each_stick_out_a_little_do_not_add_up() {
    let areas = [[10.0, 10.0, 60.0, 30.0], [10.09, 10.0, 60.09, 30.0], [10.18, 10.0, 60.18, 30.0]];
    let d = open(squares(&areas.map(|area| link(area, "area", "")).concat()));
    assert_eq!(kinds(&d), [(true, address("area")), (true, address("area"))]);
    assert_boxes(&d, &[Rect::new(10.0, 70.0, 60.0, 90.0), Rect::new(10.18, 70.0, 60.18, 90.0)], "the first link and the last");
}

/// `bytes` as a PDF string in hexadecimal.
fn hex(bytes: &[u8]) -> String {
    format!("<{}>", bytes.iter().map(|b| format!("{b:02X}")).collect::<String>())
}

#[test]
fn addresses_are_read_in_the_encodings_that_files_use() {
    let utf16: Vec<u8> = "\u{feff}https://example.com/é".encode_utf16().flat_map(u16::to_be_bytes).collect();
    for (string, expected) in [
        ("( https://example.com/a%20b )".to_string(), "https://example.com/a%20b"),
        (hex(&utf16), "https://example.com/é"),
        // The app's Browser button takes no control character.
        ("(https://example.com/a\\tb)".to_string(), "https://example.com/a%09b"),
        (hex("https://example.com/é".as_bytes()), "https://example.com/é"),
        // In an encoding of one byte for each letter.
        (hex(b"https://example.com/\xE9"), "https://example.com/%E9"),
    ] {
        let d = open(squares(&format!("<< /Subtype /Link /Rect [10 10 60 30] /A << /S /URI /URI {string} >> >>")));
        assert_eq!(kinds(&d), [(true, expected.to_string())], "{string}");
    }
}

/// A web address that is too long, or not valid in the encoding that its byte order mark names, is left out as a
/// whole.
#[test]
fn an_address_that_cannot_be_kept_is_left_out_with_a_warning() {
    let utf16: Vec<u8> = "\u{feff}https://example.com/".encode_utf16().flat_map(u16::to_be_bytes).collect();
    for (case, string) in [
        ("too many letters", format!("({})", address(&"x".repeat(40_000)))),
        ("too many bytes after percent encoding", hex(address(&"é".repeat(11_000)).as_bytes())),
        ("cut before the last letter", format!("({})", address(&format!("a{}b", " ".repeat(70_000))))),
        ("odd UTF-16 length", hex(&[utf16.as_slice(), &[0]].concat())),
        ("unpaired UTF-16 surrogate", hex(&[utf16.as_slice(), &[0xD8, 0x00]].concat())),
        ("invalid marked UTF-8", hex(b"\xEF\xBB\xBFhttps://example.com/\xFF")),
    ] {
        let [x0, y0, x1, y1] = OVER_BLUE;
        let bad = format!("<< /Subtype /Link /Rect [{x0} {y0} {x1} {y1}] /A << /S /URI /URI {string} >> >>");
        let page = squares(&[bad, link(OVER_RED, "red", "")].concat());
        let report = import_with_report(&pdf_with(&[page], &[], None), &ImportOptions::default()).unwrap();
        assert_eq!(kinds(&report.document), [(false, address("red"))], "{case}");
        assert_eq!(report.warnings, [LINKS_LEFT_OUT], "{case}");
    }
}

/// A link annotation over the red square of [`squares`] whose address is the PDF string `string`.
fn link_to(string: &str) -> String {
    let [x0, y0, x1, y1] = OVER_RED;
    format!("<< /Subtype /Link /Rect [{x0} {y0} {x1} {y1}] /A << /S /URI /URI {string} >> >> ")
}

/// The import of a page with the link annotations `annotations`, in a file with the entries `catalog` in its catalog.
fn open_with_catalog(catalog: &str, annotations: &str) -> ImportReport {
    let pdf = pdf_with_catalog(&[squares(annotations)], &["<< /Base (http://a/b/c/d;p?q) >>"], catalog, None);
    import_with_report(&pdf, &ImportOptions::default()).unwrap()
}

/// The base address and most of the relative ones, with what they give, are the examples of RFC 3986 §5.4.
#[test]
fn a_relative_address_is_resolved_against_the_base_address_of_the_file() {
    let direct = "/URI << /Base (http://a/b/c/d;p?q) >> ".to_string();
    let utf16: Vec<u8> = "\u{feff}é".encode_utf16().flat_map(u16::to_be_bytes).collect();
    for (string, expected) in [
        ("(g)".to_string(), "http://a/b/c/g"),
        ("( g/ )".to_string(), "http://a/b/c/g/"),
        ("(/g)".to_string(), "http://a/g"),
        ("(../../g)".to_string(), "http://a/g"),
        ("(../../../g)".to_string(), "http://a/g"),
        ("(?y)".to_string(), "http://a/b/c/d;p?y"),
        ("(#s)".to_string(), "http://a/b/c/d;p?q#s"),
        ("()".to_string(), "http://a/b/c/d;p?q"),
        ("(./g:h)".to_string(), "http://a/b/c/g:h"),
        ("(//example.com/g)".to_string(), "http://example.com/g"),
        (hex(&utf16), "http://a/b/c/%C3%A9"),
        ("(a\\tb\\nc)".to_string(), "http://a/b/c/a%09b%0Ac"),
        // A scheme has no tab in it.
        ("(java\\tscript:x)".to_string(), "http://a/b/c/java%09script:x"),
        // An address that is whole stays as it is.
        ("(HTTPS://example.com/../g)".to_string(), "HTTPS://example.com/../g"),
    ] {
        for catalog in [direct.clone(), format!("/URI {} 0 R ", first_extra(1))] {
            let report = open_with_catalog(&catalog, &link_to(&string));
            assert_eq!(kinds(&report.document), [(false, expected.to_string())], "{string}, {catalog}");
            assert!(report.warnings.is_empty(), "{string}, {catalog}: {:?}", report.warnings);
        }
    }
    let report = open_with_catalog("/URI << /Base ( http://a/b\\tc/ ) >> ", &link_to("(g)"));
    assert_eq!(kinds(&report.document), [(false, "http://a/b%09c/g".to_string())], "a tab in the base address");
    let report = open_with_catalog(&direct, &link_to("(g)"));
    check_moved_links(report.document, 100.0);
}

/// Two links to the same address repeat each other, also when the file has only one of them in percent encoding or
/// relative to its base address.
#[test]
fn a_link_repeats_one_whose_address_is_written_in_another_way() {
    let (whole, encoded, relative) = (hex("http://a/é".as_bytes()), "(http://a/%C3%A9)".to_string(), hex("é".as_bytes()));
    for (first, second, kept) in [(&whole, &relative, "http://a/é"), (&relative, &whole, "http://a/%C3%A9"), (&encoded, &whole, "http://a/%C3%A9")] {
        let report = open_with_catalog("/URI << /Base (http://a/) >> ", &[link_to(first), link_to(second)].concat());
        assert_eq!(kinds(&report.document), [(false, kept.to_string())], "{first}, {second}");
    }
}

/// A relative address in a file that has no web address as its base is left out with the warning. An address of
/// another kind is no web link, so it gives none, and neither does an empty one without a base.
#[test]
fn a_relative_address_without_a_base_address_is_left_out_with_a_warning() {
    let base = |string: &str| format!("/URI << /Base {string} >> ");
    let web = base("(http://a/b/)");
    let too_long = base(&format!("(http://a/{}/)", "x".repeat(70_000)));
    let cut = base(&hex(&[0xFE, 0xFF, 0x00]));
    for (catalog, string, warned) in [
        (String::new(), "(page.html)", true),
        ("/URI << >> ".into(), "(page.html)", true),
        ("/URI (http://a/b/) ".into(), "(page.html)", true),
        (base("(www.example.com/)"), "(page.html)", true),
        (base("(file:///a/)"), "(page.html)", true),
        (base("(mailto:a@example.com)"), "(page.html)", true),
        (too_long, "(page.html)", true),
        (cut, "(page.html)", true),
        (web.clone(), "(//)", true),
        (web.clone(), "(javascript:x)", false),
        (web, "(file:///a/page.html)", false),
        (String::new(), "(javascript:x)", false),
        (String::new(), "()", false),
        // Half a letter after the byte order mark.
        (String::new(), "<FEFF00>", true),
    ] {
        let case = format!("{string}, {catalog:.60}");
        let [x0, y0, x1, y1] = OVER_BLUE;
        let report = open_with_catalog(&catalog, &[link_to(string), link([x0, y0, x1, y1], "blue", "")].concat());
        assert_eq!(kinds(&report.document), [(false, address("blue"))], "{case}");
        let expected: &[&str] = if warned { &[LINKS_LEFT_OUT] } else { &[] };
        assert_eq!(report.warnings, expected, "{case}");
    }
}

/// The limit on the length of an address is that of the whole one.
#[test]
fn a_relative_address_can_be_as_long_as_the_whole_one_may_be() {
    let base = "http://a/b/";
    let longest = 32_767 - base.len();
    for (length, kept) in [(longest, true), (longest + 1, false)] {
        let name = "x".repeat(length);
        let report = open_with_catalog(&format!("/URI << /Base ({base}) >> "), &link_to(&format!("({name})")));
        let (links, warnings): (Vec<_>, &[&str]) = if kept { (vec![(false, format!("{base}{name}"))], &[]) } else { (vec![], &[LINKS_LEFT_OUT]) };
        assert!(kinds(&report.document) == links, "{length} letters");
        assert_eq!(report.warnings, warnings, "{length} letters");
    }
}

/// A link over a lower one to another address becomes a rectangle when the box of its object is smaller and would
/// leave a part of its area to the box of the lower link's object.
#[test]
fn a_link_keeps_its_area_where_its_object_would_uncover_a_lower_link() {
    // The sides of the red box, which is 30 pt high, its link, and the blue box and its link above them.
    let (wide, over_wide) = ([10.0, 60.0], [10.0, 50.0, 60.0, 80.0]);
    let top = [40.0, 50.0, 80.0, 80.0];
    for (what, red, over_red, blue, over_blue, rectangle) in [
        ("the left of the link is open", wide, over_wide, [43.0, 50.0, 80.0, 80.0], top, true),
        ("the bottom of the link is open", wide, over_wide, [40.0, 53.0, 80.0, 80.0], top, true),
        ("only the lower box reaches the open part", wide, [10.0, 53.0, 60.0, 80.0], [40.0, 53.0, 80.0, 80.0], top, true),
        ("the box has the link's edges, but for rounding", wide, over_wide, [40.05, 50.0, 80.0, 80.0], top, false),
        ("the box is larger", wide, over_wide, [38.0, 50.0, 80.0, 80.0], top, false),
        ("the open part is beside the lower link", wide, over_wide, [40.0, 50.0, 77.0, 80.0], top, false),
        (
            "the lower box does not reach the open part",
            [10.0, 40.0],
            [10.0, 50.0, 43.0, 80.0],
            [44.0, 50.0, 80.0, 80.0],
            [41.0, 50.0, 80.0, 80.0],
            false,
        ),
    ] {
        let [x0, y0, x1, y1] = blue;
        let content = format!("1 0 0 rg {} 50 {} 30 re f 0 0 1 rg {x0} {y0} {} {} re f", red[0], red[1] - red[0], x1 - x0, y1 - y0);
        let annotations = [link(over_red, "red", ""), link(over_blue, "blue", "")].concat();
        let d = open(PdfPage { entries: format!("/Annots [{annotations}]"), ..PdfPage::new(200.0, 100.0, &content) });
        assert_eq!(kinds(&d), [(false, address("red")), (rectangle, address("blue"))], "{what}");
        let [x0, y0, x1, y1] = if rectangle { over_blue } else { blue };
        assert_boxes(&d, &[Rect::new(red[0], 20.0, red[1], 50.0), Rect::new(x0, 100.0 - y1, x1, 100.0 - y0)], what);
        check_moved_links(d, 100.0);
    }
}

/// The rectangles of links count as objects of the import, also those that the caller adds to the document.
#[test]
fn rectangles_of_links_count_toward_the_objects_of_an_import() {
    let annotations =
        [link([10.0, 10.0, 20.0, 30.0], "first", ""), link([30.0, 10.0, 40.0, 30.0], "second", ""), link([50.0, 10.0, 60.0, 30.0], "third", "")];
    let pdf = pdf_with(&[squares(&annotations.concat())], &[], None);
    let expected = [(true, address("first")), (true, address("second"))];
    // The two squares count as an object each, and the layer of the page does not count.
    for (limit, rectangles) in [(3, 1), (4, 2)] {
        for links in [true, false] {
            let old = crate::import::TEST_MAX_OBJECTS.replace(limit);
            let result = crate::import::read(&pdf, &ImportOptions { links, ..Default::default() });
            crate::import::TEST_MAX_OBJECTS.set(old);
            let mut report = result.unwrap();
            if !links {
                assert!(kinds(&report.document).is_empty());
                assert!(report.warnings.is_empty(), "no link is in the document yet: {:?}", report.warnings);
                report.links.add_to(&mut report.document, &mut report.warnings);
            }
            assert_eq!(report.warnings, [LINKS_LEFT_OUT]);
            assert_eq!(kinds(&report.document), expected[..rectangles]);
            let art = report.document.layers[0].children().unwrap();
            assert_eq!(art.len(), 2 + rectangles);
            for (node, bounds) in art.iter().zip([Rect::new(20.0, 20.0, 60.0, 50.0), Rect::new(100.0, 20.0, 140.0, 50.0)]) {
                assert!(close(node.visual_bounds().unwrap(), bounds, 0.01));
            }
        }
    }
}

/// A linked square, a linked group and a linked area without paint, written and read again twice.
#[test]
fn exported_links_come_in_where_they_were() {
    let mut d = doc(200.0, 100.0);
    add(&mut d, linked(Rect::new(10.0, 10.0, 50.0, 30.0), &address("square")));
    let pair = [Rect::new(100.0, 10.0, 120.0, 30.0), Rect::new(130.0, 10.0, 150.0, 40.0)];
    let mut group = Node::group(NodeId(0), pair.map(|r| Arc::new(rect_node(r, BLUE))).to_vec());
    group.edit_attrs(|a| a.url = address("group"));
    let group = d.reid(&group);
    add(&mut d, group);
    let mut area = Node::path(NodeId(0), shapes::rectangle(Rect::new(10.0, 60.0, 90.0, 90.0)), Default::default());
    area.edit_attrs(|a| a.url = address("area"));
    add(&mut d, area);
    let places = boxes(&d);

    for trip in ["the first trip", "the second trip"] {
        d = roundtrip(&d);
        assert_eq!(kinds(&d), [(false, address("square")), (true, address("group")), (true, address("area"))], "{trip}");
        assert_boxes(&d, &places, trip);
    }
}

/// In a file with layers, the rectangles of links go on one layer above the others, also when the file was
/// written with that layer.
#[test]
fn rectangles_of_links_have_a_layer_in_a_file_with_layers() {
    let mut d = doc(200.0, 100.0);
    add(&mut d, rect_node(Rect::new(100.0, 10.0, 120.0, 30.0), BLUE));
    let mut area = Node::path(NodeId(0), shapes::rectangle(Rect::new(10.0, 60.0, 90.0, 90.0)), Default::default());
    area.edit_attrs(|a| a.url = address("area"));
    add(&mut d, area);
    let own = d.layers[0].name.clone().unwrap();
    let settings: PdfSettings = serde_json::from_value(serde_json::json!({"createLayers": true})).unwrap();
    for trip in ["the first trip", "the second trip"] {
        d = import(&export(&d, &PdfOptions { settings: settings.clone(), ..Default::default() }).unwrap()).unwrap();
        let names: Vec<&str> = d.layers.iter().filter_map(|l| l.name.as_deref()).collect();
        assert_eq!(names, [own.as_str(), LINKS_LAYER], "{trip}");
        assert_eq!(d.layers[1].children().map(Vec::len), Some(1), "{trip}");
        assert_eq!(kinds(&d), [(true, address("area"))], "{trip}");
    }
}

/// With [`ImportOptions::links`] off, the links are only in the report, and so is the warning for one that was left
/// out. On the document of the import, they go to its objects as they do with the option on, and the warning comes with
/// them, once.
#[test]
fn links_left_in_the_report_go_to_the_objects_of_its_document() {
    let too_long = link(OVER_BLUE, &"x".repeat(40_000), "");
    let annotations = [link(OVER_RED, "red", ""), link([10.0, 10.0, 60.0, 30.0], "area", ""), too_long].concat();
    let pdf = pdf_with(&[squares(&annotations)], &[], None);
    let mut report = import_with_report(&pdf, &ImportOptions { links: false, ..Default::default() }).unwrap();
    assert!(with_urls(&report.document).is_empty(), "no object has the URL of a link yet");
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);

    let mut already_warned = vec![LINKS_LEFT_OUT.to_string()];
    report.links.clone().add_to(&mut report.document.clone(), &mut already_warned);
    assert_eq!(already_warned, [LINKS_LEFT_OUT]);

    report.links.add_to(&mut report.document, &mut report.warnings);
    let with_links = import_with_report(&pdf, &ImportOptions::default()).unwrap();
    for (d, warnings) in [(report.document, report.warnings), (with_links.document, with_links.warnings)] {
        assert_eq!(kinds(&d), [(false, address("red")), (true, address("area"))]);
        assert_boxes(&d, &[Rect::new(20.0, 20.0, 60.0, 50.0), Rect::new(10.0, 70.0, 60.0, 90.0)], "the red square and the area");
        assert_eq!(warnings, [LINKS_LEFT_OUT]);
    }
}

/// On a document made of the import, a link whose object is not there gets a rectangle too. The rectangles are where
/// the artboards are, above the layers of the document.
#[test]
fn link_areas_follow_the_artboards_of_the_document_they_go_on() {
    let page = |name: &str| squares(&[link(OVER_RED, "red", ""), link([10.0, 10.0, 60.0, 30.0], name, "")].concat());
    let pdf = pdf_with(&[page("first"), page("second")], &[], None);
    let report = import_with_report(&pdf, &ImportOptions { links: false, ..Default::default() }).unwrap();

    let mut other = report.document;
    let art = other.reid(&Node::layer(NodeId(0), "Art", LayerColor::Preset(0)));
    other.layers = vec![Arc::new(art)];
    other.artboards[0].rect = Rect::new(0.0, 500.0, 200.0, 600.0);
    other.artboards[1].rect = Rect::new(900.0, 0.0, 1100.0, 100.0);
    let mut warnings = report.warnings;
    report.links.add_to(&mut other, &mut warnings);
    assert!(warnings.is_empty(), "no link was left out: {warnings:?}");
    assert_eq!(kinds(&other), ["red", "red", "first", "second"].map(|name| (true, address(name))));
    let (red, areas) = (
        [Rect::new(20.0, 520.0, 60.0, 550.0), Rect::new(920.0, 20.0, 960.0, 50.0)],
        [Rect::new(10.0, 570.0, 60.0, 590.0), Rect::new(910.0, 70.0, 960.0, 90.0)],
    );
    assert_boxes(&other, &[red, areas].concat(), "on the artboards");
    let names: Vec<&str> = other.layers.iter().filter_map(|l| l.name.as_deref()).collect();
    assert_eq!(names, ["Art", LINKS_LAYER]);
}

/// Where the document does not have the object of a link, the links above it on the page get rectangles too, as its
/// own rectangle would cover their objects. The links of another page go to their objects.
#[test]
fn links_stay_above_one_whose_object_is_not_there() {
    let annotations = [link([20.0, 20.0, 140.0, 80.0], "panel", ""), link([60.0, 40.0, 100.0, 60.0], "icon", "")].concat();
    let content = "1 0 0 rg 20 20 120 60 re f 0 0 1 rg 60 40 40 20 re f";
    let page = || PdfPage { entries: format!("/Annots [{annotations}]"), ..PdfPage::new(200.0, 100.0, content) };
    let pdf = pdf_with(&[page(), page()], &[], None);
    let report = import_with_report(&pdf, &ImportOptions { links: false, ..Default::default() }).unwrap();

    let mut d = report.document;
    // The panel of the first page.
    Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().remove(0);
    report.links.add_to(&mut d, &mut vec![]);
    let both = |rectangles: bool| ["panel", "icon"].map(|name| (rectangles, address(name)));
    assert_eq!(kinds(&d), [both(true), both(false)].concat());
    let (panel, icon) = (Rect::new(20.0, 20.0, 140.0, 80.0), Rect::new(60.0, 40.0, 100.0, 60.0));
    let second = d.artboards[1].rect.origin() - d.artboards[0].rect.origin();
    assert_boxes(&d, &[panel, icon, panel + second, icon + second], "on both pages");
}
