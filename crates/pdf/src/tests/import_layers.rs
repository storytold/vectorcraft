//! Optional content groups become layers: name, visibility (the default configuration's or the
//! view state's), print state, lock and nesting; art that is off comes in as a hidden layer, and
//! art past what is read of a huge page never shows or prints a hidden layer.

use vectorcraft_color::Color;
use vectorcraft_doc::{Document, Node, NodeKind};
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with_catalog};

use super::reshaped_file_fonts::pages_with_catalog;
use crate::tests::actual_text::stream as font_pdf_stream;
use crate::tests_import_fidelity::stream;
use crate::*;

/// Groups "Shapes" and "Hidden" (not printed) as the first extra objects of a file of `pages`
/// pages, the catalog entries listing them with `config` (where `{A}` and `{B}` stand for them)
/// as the default configuration, and their object numbers.
fn groups(pages: usize, config: &str) -> ([String; 2], String, [usize; 2]) {
    let (a, b) = (first_extra(pages), first_extra(pages) + 1);
    let objs = [
        "<< /Type /OCG /Name (Shapes) >>".to_string(),
        "<< /Type /OCG /Name <FEFF00480069006400640065006E> /Usage << /Print << /PrintState /OFF >> >> >>".to_string(),
    ];
    let catalog = format!(
        "/OCProperties << /OCGs [{a} 0 R {b} 0 R] /D << /Order [{a} 0 R {b} 0 R] {} >> >> ",
        config.replace("{A}", &format!("{a} 0 R")).replace("{B}", &format!("{b} 0 R"))
    );
    (objs, catalog, [a, b])
}

/// A page drawing red in "Shapes", blue in "Hidden" and green outside any group.
fn page(ids: [usize; 2]) -> PdfPage {
    PdfPage {
        resources: format!("/Properties << /MC0 {} 0 R /MC1 {} 0 R >>", ids[0], ids[1]),
        ..PdfPage::new(100.0, 100.0, "/OC /MC0 BDC 1 0 0 rg 10 10 30 30 re f EMC /OC /MC1 BDC 0 0 1 rg 50 50 30 30 re f EMC 0 1 0 rg 0 0 5 5 re f")
    }
}

fn file(config: &str) -> Vec<u8> {
    let (objs, catalog, ids) = groups(1, config);
    pdf_with_catalog(&[page(ids)], &[&objs[0], &objs[1]], &catalog, None)
}

fn names(d: &Document) -> Vec<String> {
    d.layers.iter().map(|l| l.name.clone().unwrap_or_default()).collect()
}

/// The fill colours of a layer's art.
fn colors(l: &Node) -> Vec<Color> {
    l.children().unwrap().iter().filter_map(|n| n.appearance.fill().and_then(|f| f.paint.color())).collect()
}

fn printable(l: &Node) -> bool {
    matches!(l.kind, NodeKind::Layer { printable: true, .. })
}

#[test]
fn optional_content_groups_become_layers_and_off_art_a_hidden_layer() {
    let d = import(&file("/OFF [{B}]")).unwrap();
    // In paint order (bottom first): the groups, then the art outside them.
    assert_eq!(names(&d), ["Shapes", "Hidden", "Page 1"]);
    let [shapes, hidden, rest] = [0, 1, 2].map(|i| d.layers[i].clone());
    assert!(shapes.visible && printable(&shapes) && !shapes.locked);
    assert_eq!(colors(&shapes), [Color::rgb(1.0, 0.0, 0.0)]);
    // The group that is off is a hidden layer that still has its art; it doesn't print.
    assert!(!hidden.visible && !printable(&hidden));
    assert_eq!(colors(&hidden), [Color::rgb(0.0, 0.0, 1.0)]);
    assert_eq!(colors(&rest), [Color::rgb(0.0, 1.0, 0.0)]);
}

#[test]
fn the_second_reading_keeps_the_visibility_walks_group_names() {
    let catalog = "/OCProperties << /OCGs [10 0 R] /D << /OFF [10 0 R] >> >>";
    // The missing group takes the first generated name.
    let resources = "/Properties << /Hidden 10 0 R /Missing 14 0 R /Red 12 0 R /Blue 11 0 R >> /XObject << /Form 13 0 R >>";
    // The empty blue tag in the hidden form registers only when the form draws.
    let form =
        font_pdf_stream("/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Resources << /Properties << /Blue 11 0 R >> >>", b"/OC /Blue BDC EMC");
    let art = "\
        /OC /Hidden BDC /Form Do 0 1 0 rg 10 10 20 20 re f EMC
        /OC /Missing BDC EMC
        /OC /Red BDC 1 0 0 rg 40 10 20 20 re f EMC
        /OC /Blue BDC 0 0 1 rg 70 10 20 20 re f EMC";
    let unnamed = b"<< /Type /OCG >>".to_vec();
    let objects = vec![b"<< /Type /OCG /Name (Hidden) >>".to_vec(), unnamed.clone(), unnamed, form];
    let bytes = pages_with_catalog(&["aa"], art, resources, objects, 1, catalog);
    let before = imports_of(&bytes);
    let report = crate::import::read(&bytes, &ImportOptions { text_as: TextAs::Text, ..Default::default() }).unwrap();
    assert_eq!(imports_of(&bytes) - before, 2);
    let layer = |name| report.document.layers.iter().find(|layer| layer.name.as_deref() == Some(name)).unwrap();
    let hidden = layer("Hidden");
    assert!(!hidden.visible);
    assert_eq!(colors(hidden), [Color::rgb(0.0, 1.0, 0.0)]);
    assert_eq!(colors(layer("Layer 3")), [Color::rgb(1.0, 0.0, 0.0)]);
    assert_eq!(colors(layer("Layer 4")), [Color::rgb(0.0, 0.0, 1.0)]);
}

/// The pages are read again for a font whose type draws something else, and the note about the hidden layers
/// left out stays, once. The shown content that is on because the group is off keeps the file from being read
/// with that group on.
#[test]
fn the_second_reading_keeps_the_note_about_hidden_layers() {
    let catalog = "/OCProperties << /OCGs [10 0 R] /D << /OFF [10 0 R] >> >>";
    let resources = "/Properties << /Hidden 10 0 R /Without 11 0 R >>";
    let art = "/OC /Hidden BDC 0 1 0 rg 10 10 20 20 re f EMC /OC /Without BDC 1 0 0 rg 40 10 20 20 re f EMC";
    let objects = vec![b"<< /Type /OCG /Name (Hidden) >>".to_vec(), b"<< /Type /OCMD /OCGs [10 0 R] /P /AnyOff >>".to_vec()];
    let bytes = pages_with_catalog(&["aa"], art, resources, objects, 1, catalog);
    let before = imports_of(&bytes);
    let report = crate::import::read(&bytes, &ImportOptions { text_as: TextAs::Text, ..Default::default() }).unwrap();
    assert_eq!(imports_of(&bytes) - before, 2);
    let notes: Vec<&String> = report.warnings.iter().filter(|w| w.contains("hidden layers")).collect();
    assert_eq!(notes.len(), 1, "{:?}", report.warnings);
    let red = report.document.layers.iter().filter(|layer| layer.visible && colors(layer).contains(&Color::rgb(1.0, 0.0, 0.0))).count();
    assert_eq!(red, 1, "the shown content opens");
}

/// A stroke in one group along the fill of another goes to its own layer, also in a pattern, whose cell is
/// read between the two. In the group of the fill it is one object with it.
#[test]
fn a_stroke_joins_a_fill_of_its_outline_only_in_the_same_group() {
    let (objs, catalog, ids) = groups(1, "");
    let pattern = first_extra(1) + 2;
    let tile = stream("/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 5 5] /XStep 5 /YStep 5 /Resources << >>", "0 1 0 rg 0 0 5 5 re f");
    for paint in ["1 0 0 RG", "/Pattern CS /P SCN"] {
        for (group, objects) in [("/MC0", [1, 0]), ("/MC1", [1, 1])] {
            let content = format!("/OC /MC0 BDC 0 0 1 rg 10 10 50 50 re f EMC /OC {group} BDC {paint} 4 w 10 10 50 50 re S EMC");
            let page = PdfPage {
                resources: format!("/Properties << /MC0 {} 0 R /MC1 {} 0 R >> /Pattern << /P {pattern} 0 R >>", ids[0], ids[1]),
                ..PdfPage::new(100.0, 100.0, &content)
            };
            let d = import(&pdf_with_catalog(&[page], &[&objs[0], &objs[1], &tile], &catalog, None)).unwrap();
            let on =
                |name: &str| d.layers.iter().filter(|l| l.name.as_deref() == Some(name)).map(|l| l.children().map_or(0, Vec::len)).sum::<usize>();
            assert_eq!([on("Shapes"), on("Hidden")], objects, "{paint} in {group}");
        }
    }
}

#[test]
fn base_state_on_lists_and_locks_are_read() {
    let d = import(&file("/BaseState /OFF /ON [{A}] /Locked [{A}]")).unwrap();
    assert_eq!(names(&d), ["Shapes", "Hidden", "Page 1"]);
    assert!(d.layers[0].visible && d.layers[0].locked);
    assert!(!d.layers[1].visible && !d.layers[1].locked);
}

#[test]
fn without_layers_each_page_is_one_layer_of_what_shows() {
    let r = import_with_report(&file("/OFF [{B}]"), &ImportOptions { layers: false, ..Default::default() }).unwrap();
    assert_eq!(names(&r.document), ["Page 1"]);
    assert_eq!(colors(&r.document.layers[0]), [Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 1.0, 0.0)]);
}

#[test]
fn pages_share_the_layers_of_their_groups() {
    let (objs, catalog, ids) = groups(2, "/OFF [{B}]");
    let bytes = pdf_with_catalog(&[page(ids), page(ids)], &[&objs[0], &objs[1]], &catalog, None);
    let d = import(&bytes).unwrap();
    assert_eq!(names(&d), ["Shapes", "Hidden", "Page 1", "Page 2"]);
    assert_eq!(colors(&d.layers[0]).len(), 2, "both pages' art");
    assert_eq!(colors(&d.layers[1]).len(), 2);
    // The second page's art sits on its artboard.
    let x = d.layers[0].children().unwrap()[1].geometric_bounds().unwrap().x0;
    assert!(x > d.artboards[1].rect.x0, "{x}");
}

#[test]
fn groups_marked_inside_forms_and_clips_reach_their_layers() {
    let (objs, catalog, ids) = groups(1, "/OFF [{B}]");
    let form_no = first_extra(1) + 2;
    let form = stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /Properties << /MC1 {} 0 R >> >>", ids[1]),
        "/OC /MC1 BDC 0 0 1 rg 50 50 30 30 re f EMC",
    );
    let page = PdfPage {
        resources: format!("/Properties << /MC0 {} 0 R >> /XObject << /X0 {form_no} 0 R >>", ids[0]),
        ..PdfPage::new(100.0, 100.0, "q 0 0 25 25 re W n /OC /MC0 BDC 1 0 0 rg 10 10 30 30 re f EMC Q /X0 Do")
    };
    let d = import(&pdf_with_catalog(&[page], &[&objs[0], &objs[1], &form], &catalog, None)).unwrap();
    assert_eq!(names(&d), ["Shapes", "Hidden"]);
    let shapes = &d.layers[0].children().unwrap()[0];
    assert!(matches!(shapes.kind, NodeKind::Group { clip: true, .. }), "the clip group goes with its art");
    assert!(!d.layers[1].visible);
    assert_eq!(colors(&d.layers[1]), [Color::rgb(0.0, 0.0, 1.0)]);
}

/// The fill colours of the art of `nodes`, in painting order, each with whether `is` holds for it
/// and everything it is in (`all`: for what `nodes` are in).
fn colors_where(nodes: &[std::sync::Arc<Node>], is: fn(&Node) -> bool, all: bool, out: &mut Vec<(Color, bool)>) {
    for n in nodes {
        let all = all && is(n);
        out.extend(n.appearance.fill().and_then(|f| f.paint.color()).map(|c| (c, all)));
        colors_where(n.children().map_or(&[], |c| c.as_slice()), is, all, out);
    }
}

/// The fill colours of the art of `d`, in painting order, each with whether it shows and prints.
fn colors_by_print(d: &Document) -> Vec<(Color, bool)> {
    let mut art = vec![];
    colors_where(&d.layers, |n| n.visible && !matches!(n.kind, NodeKind::Layer { printable: false, .. }), true, &mut art);
    art
}

/// A page drawing `content`, with page dictionary `entries`, in a file with the layers of
/// [`groups`] by `config`, of which `/MC1` marks the one numbered `layer`. `/X0` draws a form of the
/// page's size with content `form`, and `/X1` one with `inner`.
fn with_forms(content: &str, entries: &str, [form, inner]: [&str; 2], config: &str, layer: usize) -> Vec<u8> {
    let (objs, catalog, ids) = groups(1, config);
    let first = first_extra(1) + 2;
    let resources = format!("/Properties << /MC1 {} 0 R >> /XObject << /X0 {first} 0 R /X1 {} 0 R >>", ids[layer], first + 1);
    let xobject = |data: &str| stream(&format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << {resources} >>"), data);
    let page = PdfPage { resources: resources.clone(), entries: entries.into(), ..PdfPage::new(100.0, 100.0, content) };
    pdf_with_catalog(&[page], &[&objs[0], &objs[1], &xobject(form), &xobject(inner)], &catalog, None)
}

/// A page drawing, at `opacity`, a form that is a transparency group, with box `bbox`, group entries
/// `entries` and content `content`. `/MC0` marks the first layer of [`groups`], or the one defined by
/// `layer`, and `/MC1` the one that doesn't print.
fn with_group(layer: Option<&str>, opacity: f32, bbox: &str, entries: &str, content: &str) -> Vec<u8> {
    let (objs, catalog, [a, b]) = groups(1, "");
    let font = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";
    let dict = format!(
        "/Type /XObject /Subtype /Form /BBox [{bbox}] /Group << /S /Transparency {entries} >> /Resources << {font} /Properties << /MC0 {a} 0 R /MC1 {b} 0 R >> >>"
    );
    let resources = format!("/ExtGState << /H << /ca {opacity} >> >> /XObject << /X0 {} 0 R >>", first_extra(1) + 2);
    let page = PdfPage { resources, ..PdfPage::new(100.0, 100.0, "/H gs /X0 Do") };
    pdf_with_catalog(&[page], &[layer.unwrap_or(&objs[0]), &objs[1], &stream(&dict, content)], &catalog, None)
}

/// Art outside every group stays visible when a form or clip round it holds a hidden layer's art
/// too, whichever comes first, in nested forms and when the clip ends inside the layer's content.
/// When the layer is on, the art keeps its place among the layer's (#14497).
#[test]
fn art_outside_the_groups_in_a_form_with_a_hidden_layer_stays_visible() {
    let (red, green, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 1.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    let layer = "/OC /MC1 BDC 0 0 1 rg 50 50 30 30 re f EMC";
    let (one, two) = ("1 0 0 rg 40 40 30 30 re f", "0 1 0 rg 60 60 30 30 re f");
    // The clip cuts its art, and `Q` comes before the end of the layer's content.
    let straddling = "q 45 45 40 40 re W n 1 0 0 rg 40 40 30 30 re f /OC /MC1 BDC Q 0 0 1 rg 50 50 30 30 re f EMC";
    let open_box = "-5 -5 m 105 -5 l 105 105 l -5 105 l W n";
    let twice = format!("q {open_box} q {open_box} {layer} {one} Q Q");
    // The page, its form, the form in that one, and the colours of the art as painted.
    let cases = [
        ("/X0 Do", format!("{layer} {one}"), "", vec![blue, red]),
        ("/X0 Do", format!("{one} {layer} {two}"), "", vec![red, blue, green]),
        ("/X0 Do", format!("{one} /X1 Do {two}"), layer, vec![red, blue, green]),
        ("/X0 Do", format!("{layer} /X1 Do"), one, vec![blue, red]),
        (straddling, String::new(), "", vec![red, blue]),
        // A clip larger than the artboard of a `.ai`.
        ("q -5 -5 110 110 re W n 1 0 0 rg 40 40 30 30 re f /OC /MC1 BDC Q 0 0 1 rg 50 50 30 30 re f EMC", String::new(), AI, vec![red, blue]),
        // Such a clip set twice, its path left open.
        (twice.as_str(), String::new(), AI, vec![blue, red]),
    ];
    for (content, form, inner, painted) in cases {
        let (inner, entries) = if inner == AI { ("", AI) } else { (inner, "") };
        for off in [true, false] {
            // The layer that is on prints too.
            let (config, marked) = if off { ("/OFF [{B}]", 1) } else { ("", 0) };
            let d = import(&with_forms(content, entries, [&form, inner], config, marked)).unwrap();
            let mut art = vec![];
            colors_where(&d.layers, |n| n.visible, true, &mut art);
            let shown: Vec<Color> = art.iter().filter(|(_, visible)| *visible).map(|(c, _)| *c).collect();
            let expected: Vec<Color> = painted.iter().copied().filter(|c| !off || *c != blue).collect();
            assert_eq!(shown, expected, "{content} | {form} | {inner}, off: {off}");
            assert_eq!(art.contains(&(blue, false)), off, "{content} | {form} | {inner}, off: {off}");
        }
    }
}

/// A triangle that cuts the art drawn after it, down to the `Q` that ends it.
const TRIANGLE: &str = "q 0 0 m 100 0 l 50 100 l h W n";

/// The art of several layers in one clip opens on its own layers, each in a clip group of its own, in the
/// order it was drawn. A layer that is off, by the default configuration or by its view state, stays hidden.
#[test]
fn art_of_several_layers_in_one_clip_stays_on_its_layers() {
    let (red, green, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 1.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    let content = format!(
        "{TRIANGLE} /OC /MC0 BDC 1 0 0 rg 10 0 10 10 re f 30 0 10 10 re f EMC /OC /MC1 BDC 0 0 1 rg 50 0 10 10 re f EMC \
         /OC /MC0 BDC 0 1 0 rg 70 0 10 10 re f EMC Q"
    );
    let view_off = "/Usage << /View << /ViewState /OFF >> >>";
    for (config, usage, shown) in [("", "", true), ("/OFF [{B}]", "", false), ("", view_off, false)] {
        let (_, catalog, ids) = groups(1, config);
        let page = PdfPage { resources: page(ids).resources, ..PdfPage::new(100.0, 100.0, &content) };
        let bytes = pdf_with_catalog(&[page], &[&ocg("Under", ""), &ocg("Over", usage)], &catalog, None);
        let r = import_with_report(&bytes, &ImportOptions::default()).unwrap();
        let d = &r.document;
        assert_eq!(names(d), ["Under", "Over"], "{config}{usage}");
        assert_eq!(visibility(&d.layers), [true, shown], "{config}{usage}");
        assert_eq!(clip_groups(&d.layers[0]), [((100.0, 100.0), 2), ((100.0, 100.0), 1)], "{config}{usage}");
        assert_eq!(clip_groups(&d.layers[1]), [((100.0, 100.0), 1)], "{config}{usage}");
        let mut art = vec![];
        colors_where(&d.layers, |n| n.visible, true, &mut art);
        assert_eq!(art, [(red, true), (red, true), (green, true), (blue, shown)], "{config}{usage}");
        assert!(!r.warnings.iter().any(|w| w.contains("hidden layers")), "{config}{usage}: {:?}", r.warnings);
    }
}

/// A clip round the art of one layer is one clip group on that layer, also when an empty tag of
/// another layer comes first. A gradient that is all the art of its layer in a clip is one path there.
#[test]
fn a_clip_goes_to_the_layer_of_its_art_not_of_an_empty_tag() {
    let (objs, catalog, ids) = groups(1, "");
    let shading = "/Shading << /Sh << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Extend [true true] \
                   /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >>";
    let blue = "/OC /MC1 BDC 0 0 1 rg 50 0 10 10 re f 70 0 10 10 re f EMC";
    // How many objects "Shapes" holds, and its clip groups.
    let mut found = vec![];
    for first in ["/OC /MC0 BDC EMC", "/OC /MC0 BDC /Sh sh EMC"] {
        let page = PdfPage {
            resources: format!("{} {shading}", page(ids).resources),
            ..PdfPage::new(100.0, 100.0, &format!("{TRIANGLE} {first} {blue} Q"))
        };
        let d = import(&pdf_with_catalog(&[page], &[&objs[0], &objs[1]], &catalog, None)).unwrap();
        assert_eq!(names(&d), ["Shapes", "Hidden"]);
        assert_eq!(clip_groups(&d.layers[1]), [((100.0, 100.0), 2)], "{first}");
        found.push((d.layers[0].children().map_or(0, |c| c.len()), clip_groups(&d.layers[0]).len()));
    }
    assert_eq!(found, [(0, 0), (1, 0)]);
}

/// A see-through transparency group composites its art together, so a clip in it stays one clip group,
/// on one layer. Then the art of a layer that is off is left out, with a warning. A form that is no
/// transparency group keeps the art on its layers.
#[test]
fn a_clip_in_a_transparency_group_stays_one_group() {
    let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    let form_no = first_extra(1) + 2;
    let content = format!("{TRIANGLE} /OC /MC0 BDC 1 0 0 rg 10 0 10 10 re f EMC /OC /MC1 BDC 0 0 1 rg 50 0 10 10 re f EMC Q");
    for (group, sizes) in [("/Group << /S /Transparency >>", vec![2]), ("", vec![1, 1])] {
        for off in [false, true] {
            let (objs, catalog, ids) = groups(1, if off { "/OFF [{B}]" } else { "" });
            let form =
                stream(&format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] {group} /Resources << {} >>", page(ids).resources), &content);
            let page = PdfPage {
                resources: format!("/XObject << /X0 {form_no} 0 R >> /ExtGState << /GS << /ca 0.5 >> >>"),
                ..PdfPage::new(100.0, 100.0, "/GS gs /X0 Do")
            };
            let r = import_with_report(&pdf_with_catalog(&[page], &[&objs[0], &objs[1], &form], &catalog, None), &Default::default()).unwrap();
            let left_out = off && !group.is_empty();
            let counts: Vec<usize> = document_clips(&r.document).into_iter().map(|(_, n)| n).collect();
            assert_eq!(counts, if left_out { vec![1] } else { sizes.clone() }, "{group}, off: {off}");
            let mut art = vec![];
            colors_where(&r.document.layers, |n| n.visible, true, &mut art);
            let expected = if left_out { vec![(red, true)] } else { vec![(red, true), (blue, !off)] };
            assert_eq!(art, expected, "{group}, off: {off}");
            assert_eq!(r.warnings.iter().any(|w| w.contains("the art of hidden layers was left out")), left_out, "{:?}", r.warnings);
        }
    }
}

/// A knockout group that holds one plain group adds nothing to the page and goes, whether the objects of the
/// plain group are see-through and overlap or are opaque and apart. A clip in it, in the plain group or round it,
/// then keeps the art of each layer on that layer, also in another clip, and the art of a layer that is off stays
/// hidden there. Next to another object of the knockout group, invisible text too, the clip stays one clip group,
/// and the art of a layer that is off is left out.
#[test]
fn a_clip_in_a_knockout_group_that_goes_keeps_its_art_on_its_layers() {
    let overlapping = "/GS gs /OC /MC0 BDC 1 0 0 rg 30 10 30 10 re f EMC /OC /MC1 BDC 0 0 1 rg 45 10 30 10 re f EMC";
    let apart = "/OC /MC0 BDC 1 0 0 rg 30 10 10 10 re f EMC /OC /MC1 BDC 0 0 1 rg 60 10 10 10 re f EMC";
    for art in [overlapping, apart] {
        clips_of_a_lone_group_keep_their_layers(art);
    }
}

/// The cases of [`a_clip_in_a_knockout_group_that_goes_keeps_its_art_on_its_layers`] for `art`, which is red on the
/// first layer and blue on the second.
fn clips_of_a_lone_group_keep_their_layers(art: &str) {
    let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    // The second one reaches past the box of the forms, which then clips it too.
    let (around, outside) = ("q 0 0 m 100 0 l 100 40 l 70 100 l 30 100 l 0 40 l h W n", "q -20 0 m 120 0 l 50 130 l h W n");
    let form_no = first_extra(1) + 2;
    let (in_plain, round_plain) = (format!("{TRIANGLE} {art} Q"), format!("{TRIANGLE} /X1 Do Q"));
    let (square, unseen) = ("0 1 0 rg 90 90 5 5 re f", "BT /F 8 Tf 3 Tr 5 90 Td (A) Tj ET");
    // One open path as two clips with nothing in them opens as a path that isn't painted.
    let unpainted = "q 80 80 m 95 80 l 95 95 l W n q 80 80 m 95 80 l 95 95 l W n Q Q";
    for (outer, inner, clips) in [
        ("/X1 Do".to_string(), in_plain.clone(), 1),
        (round_plain.clone(), art.to_string(), 1),
        ("/X1 Do".to_string(), format!("{around} {in_plain} Q"), 2),
        (format!("{around} {round_plain} Q"), art.to_string(), 2),
        ("/X1 Do".to_string(), format!("{outside} {in_plain} Q"), 3),
        (format!("{outside} {round_plain} Q"), art.to_string(), 3),
    ] {
        for (beside, config) in
            [("", ""), ("", "/OFF [{B}]"), (square, ""), (square, "/OFF [{B}]"), (unseen, "/OFF [{B}]"), (unpainted, "/OFF [{B}]")]
        {
            let (_, catalog, ids) = groups(1, config);
            let resources = format!(
                "{} /XObject << /X1 {} 0 R >> /ExtGState << /GS << /ca 0.5 >> >> \
                 /Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>",
                page(ids).resources,
                form_no + 1
            );
            let form = |flags: &str, content: &str| {
                let dict = "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency";
                stream(&format!("{dict} {flags} >> /Resources << {resources} >>"), content)
            };
            let (knockout, plain) = (form("/K true", &format!("{outer} {beside}")), form("", &inner));
            let page = PdfPage { resources: format!("/XObject << /X0 {form_no} 0 R >>"), ..PdfPage::new(100.0, 100.0, "/X0 Do") };
            let layers = [ocg("Under", ""), ocg("Over", "")];
            let bytes = pdf_with_catalog(&[page], &[&layers[0], &layers[1], &knockout, &plain], &catalog, None);
            let r = import_with_report(&bytes, &ImportOptions::default()).unwrap();
            let (d, off) = (r.document, !config.is_empty());
            let what = format!("{outer} | {inner} | {beside} | {config}");
            let left_out = r.warnings.iter().any(|w| w.contains("the art of hidden layers was left out"));
            assert_eq!(left_out, off && !beside.is_empty(), "{what}: {:?}", r.warnings);
            // The colors on the layer with this name, in the order drawn.
            let on = |name: &str| {
                let mut art = vec![];
                let layers: Vec<_> = d.layers.iter().filter(|l| l.name.as_deref() == Some(name)).cloned().collect();
                colors_where(&layers, |_| true, true, &mut art);
                art.into_iter().map(|(color, _)| color).collect::<Vec<_>>()
            };
            let cut = d.layers.iter().map(|l| clip_groups(l).len()).collect::<Vec<_>>();
            if beside.is_empty() {
                assert_eq!((on("Under"), on("Over")), (vec![red], vec![blue]), "{what}");
                assert_eq!(cut, [clips, clips], "{what}");
                assert_eq!(visibility(&d.layers), [true, config.is_empty()], "{what}");
                let mut art = vec![];
                colors_where(&d.layers, |n| n.visible, true, &mut art);
                assert_eq!(art, [(red, true), (blue, config.is_empty())], "{what}");
            } else {
                assert_eq!(on("Under").first(), Some(&red), "{what}");
                assert_eq!(on("Over").len(), 0, "the art is in one knockout group: {what}");
                let mut art = vec![];
                colors_where(&d.layers, |_| true, true, &mut art);
                assert_eq!(art.iter().any(|(color, _)| *color == blue), !off, "{what}: {art:?}");
            }
        }
    }
}

/// The art of a hidden layer in a knockout group round one plain group stays on its layer while the clips round
/// it can be cut by layer. In more nested clips it is left out, with a warning.
#[test]
fn deeply_nested_clips_in_a_lone_group_leave_out_the_art_of_a_hidden_layer() {
    let art = "/OC /MC0 BDC 1 0 0 rg 30 10 10 10 re f EMC /OC /MC1 BDC 0 0 1 rg 60 10 10 10 re f EMC";
    let form_no = first_extra(1) + 2;
    // A clip with nothing in it beside the plain group adds no object.
    let empty = format!("{TRIANGLE} Q");
    let most = crate::import_scan::MAX_NESTING;
    for (nested, left_out) in [(4, false), (most, false), (most + 2, true)] {
        // Each clip is a triangle of its own, round all of the art.
        let clips: String = (0..nested).map(|i| format!("0 0 m 100 0 l 50 {} l h W n ", 100 - i)).collect();
        let (_, catalog, ids) = groups(1, "/OFF [{B}]");
        let resources = format!("{} /XObject << /X1 {} 0 R >>", page(ids).resources, form_no + 1);
        let form = |flags: &str, content: &str| {
            let dict = "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency";
            stream(&format!("{dict} {flags} >> /Resources << {resources} >>"), content)
        };
        let (knockout, plain) = (form("/K true", &format!("{empty} /X1 Do {empty}")), form("", &format!("q {clips} {art} Q")));
        let page = PdfPage { resources: format!("/XObject << /X0 {form_no} 0 R >>"), ..PdfPage::new(100.0, 100.0, "/X0 Do") };
        let bytes = pdf_with_catalog(&[page], &[&ocg("Under", ""), &ocg("Over", ""), &knockout, &plain], &catalog, None);
        let r = import_with_report(&bytes, &ImportOptions::default()).unwrap();
        let mut found = vec![];
        colors_where(&r.document.layers, |n| n.visible, true, &mut found);
        let blue = Color::rgb(0.0, 0.0, 1.0);
        let shown: Vec<bool> = found.iter().filter(|(color, _)| *color == blue).map(|(_, visible)| *visible).collect();
        assert_eq!(shown, if left_out { vec![] } else { vec![false] }, "{nested} clips: {found:?}");
        assert!(found.contains(&(Color::rgb(1.0, 0.0, 0.0), true)), "{nested} clips: {found:?}");
        assert_eq!(r.warnings.iter().any(|w| w.contains("the art of hidden layers was left out")), left_out, "{nested} clips: {:?}", r.warnings);
    }
}

/// A transparency group that shows as its art does without it isn't kept as one group, so the art in it stays
/// on its layers, that of a hidden one too. One that isolates, knocks out, or is composited see-through, in
/// a blend mode or with a soft mask goes to one layer, and the art of the hidden one is left out.
#[test]
fn an_opaque_transparency_group_keeps_the_art_of_a_hidden_layer() {
    let both = "/OC /MC0 BDC 1 0 0 rg 10 10 10 10 re f EMC /OC /MC1 BDC 0 0 1 rg 50 10 10 10 re f EMC";
    // The tag of the shown layer is the first one in the form, and the art is that of the hidden layer.
    let hidden = "/OC /MC0 BDC EMC /OC /MC1 BDC 0 0 1 rg 50 10 10 10 re f EMC";
    let in_hidden = "/OC /MC1 BDC /X1 Do EMC";
    let first = first_extra(1) + 2;
    let states = format!(
        "/ExtGState << /H << /ca 0.5 >> /M << /BM /Multiply >> /L << /BM [/Compatible /Multiply] >> /S << /SMask << /S /Alpha /G {} 0 R >> >> \
         /N << /ca 1 /BM /Normal /SMask /None >> /F << /BM [/Unknown /Normal /Multiply] >> /U << /BM /Unknown >> >>",
        first + 2
    );
    let deep = format!("{}/M gs Q Q Q Q /X0 Do", "q ".repeat(4100));
    // Multiply is set in 4000 saved states and restored. With 600 clips before, the states can take more
    // bytes than are kept.
    let clipped = |clips: usize| {
        let clips = "0 0 100 100 re W n ".repeat(clips);
        format!("q {clips}Q {}/M gs {}/X0 Do", "q ".repeat(4000), "Q ".repeat(4000))
    };
    let (few, many) = (clipped(500), clipped(600));
    for (page_content, outer, content, entries, left_out) in [
        ("/X0 Do", "", both, "", false),
        ("/X0 Do", "", both, "/I false /K false", false),
        ("/X0 Do", "", both, "/I true", true),
        ("/X0 Do", "", both, "/K true", true),
        ("/H gs /X0 Do", "", both, "", true),
        ("/M gs /X0 Do", "", both, "", true),
        ("/L gs /X0 Do", "", both, "", true),
        ("/F gs /X0 Do", "", both, "", false),
        ("/M gs /U gs /X0 Do", "", both, "", false),
        ("/S gs /X0 Do", "", both, "", true),
        ("q /H gs /M gs /S gs Q /X0 Do", "", both, "", false),
        ("/H gs /M gs /S gs /N gs /X0 Do", "", both, "", false),
        ("/M gs /X1 Do", "/X0 Do", both, "", true),
        (in_hidden, "/X0 Do", hidden, "", false),
        (in_hidden, "/X0 Do", hidden, "/I true", true),
        (in_hidden, "/X0 Do", hidden, "/K true", true),
        (in_hidden, "/H gs /X0 Do", hidden, "", true),
        (in_hidden, "/S gs /X0 Do", hidden, "", true),
        (in_hidden, "/M gs /X0 Do", hidden, "", true),
        (in_hidden, "q /M gs Q /X0 Do", hidden, "", false),
        ("/M gs /OC /MC1 BDC /X1 Do EMC", "/X0 Do", hidden, "", true),
        // The four restores leave Multiply active when the form draws.
        (deep.as_str(), "", both, "", true),
        (in_hidden, deep.as_str(), hidden, "", true),
        (few.as_str(), "", both, "", false),
        (many.as_str(), "", both, "", true),
        (in_hidden, few.as_str(), hidden, "", false),
        (in_hidden, many.as_str(), hidden, "", true),
    ] {
        let case = format!("{page_content:.60} | {outer:.60} | {entries}");
        let (objs, catalog, ids) = groups(1, "/OFF [{B}]");
        let resources = format!("{} /XObject << /X0 {first} 0 R /X1 {} 0 R >> {states}", page(ids).resources, first + 1);
        let form = |group: &str, data: &str| {
            stream(&format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] {group} /Resources << {resources} >>"), data)
        };
        let group = form(&format!("/Group << /S /Transparency {entries} >>"), content);
        let mask = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency >>", "0 g 0 0 100 100 re f");
        let page = PdfPage { resources: resources.clone(), ..PdfPage::new(100.0, 100.0, page_content) };
        let bytes = pdf_with_catalog(&[page], &[&objs[0], &objs[1], &group, &form("", outer), &mask], &catalog, None);
        let r = import_with_report(&bytes, &ImportOptions::default()).unwrap();
        let mut art = vec![];
        colors_where(&r.document.layers, |n| n.visible, true, &mut art);
        art.retain(|(color, _)| *color == Color::rgb(0.0, 0.0, 1.0));
        assert_eq!(art.iter().map(|(_, shown)| *shown).collect::<Vec<_>>(), if left_out { vec![] } else { vec![false] }, "{case}");
        assert_eq!(r.warnings.iter().any(|w| w.contains("the art of hidden layers was left out")), left_out, "{case}: {:?}", r.warnings);
    }
}

/// The blend mode that a transparency group is drawn in isn't that of the groups in it. One that starts with
/// an empty tag of a hidden layer keeps its shown art on its layer there, unless it blends itself.
#[test]
fn a_group_in_a_blended_group_is_composited_by_the_state_in_it() {
    let red = "/OC /MC0 BDC 1 0 0 rg 10 10 10 10 re f EMC";
    let first = first_extra(1) + 2;
    for (before, left_out) in [("", false), ("/M gs", true)] {
        let (objs, catalog, ids) = groups(1, "/OFF [{B}]");
        let resources =
            format!("{} /XObject << /X0 {first} 0 R /X1 {} 0 R >> /ExtGState << /M << /BM /Multiply >> >>", page(ids).resources, first + 1);
        let group = |content: &str| {
            let dict = "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency >>";
            stream(&format!("{dict} /Resources << {resources} >>"), content)
        };
        let (outer, inner) = (group(&format!("{red} {before} /X1 Do")), group("/OC /MC1 BDC EMC /OC /MC0 BDC 0 1 0 rg 30 10 10 10 re f EMC"));
        let content = "/OC /MC1 BDC 0 0 1 rg 50 10 10 10 re f EMC /M gs /X0 Do";
        let page = PdfPage { resources: resources.clone(), ..PdfPage::new(100.0, 100.0, content) };
        let r = import_with_report(&pdf_with_catalog(&[page], &[&objs[0], &objs[1], &outer, &inner], &catalog, None), &Default::default()).unwrap();
        let mut art = vec![];
        colors_where(&r.document.layers, |n| n.visible, true, &mut art);
        let (red, green, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 1.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
        for (color, shown) in [(red, vec![true]), (green, vec![true]), (blue, if left_out { vec![] } else { vec![false] })] {
            assert_eq!(art.iter().filter(|(c, _)| *c == color).map(|(_, shown)| *shown).collect::<Vec<_>>(), shown, "{before}: {color:?}");
        }
        assert_eq!(r.warnings.iter().any(|w| w.contains("the art of hidden layers was left out")), left_out, "{before}: {:?}", r.warnings);
    }
}

/// The page content of a visible layer that doesn't print, which draws blue, and of art outside the
/// layers: red, and green.
const NOTE: &str = "/OC /MC1 BDC 0 0 1 rg 50 50 30 30 re f EMC";
const ONE: &str = "1 0 0 rg 40 40 30 30 re f";
const TWO: &str = "0 1 0 rg 60 60 30 30 re f";
/// A clip that cuts the art of [`ONE`] and [`TWO`].
const CLIP: &str = "45 45 40 40 re W n";
/// Part of the warning that art of a layer that doesn't print went to one that does.
const PRINTS: &str = "went to that art's layer, which prints";

/// Art outside every group prints when a form or clip round it holds the art of a visible layer that
/// doesn't print too, and that layer's art stays off prints.
#[test]
fn art_outside_the_groups_beside_a_layer_that_does_not_print_prints() {
    let (red, green, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 1.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    let open_box = "45 45 m 85 45 l 85 85 l 45 85 l W n";
    let both = vec![(blue, false), (red, true)];
    let all = vec![(blue, false), (red, true), (green, true)];
    // The page, its dictionary's entries, its form, the form in that one, and the art with whether
    // it prints: the art of the layer that doesn't print, then the rest as painted.
    let cases = [
        ("/X0 Do".to_string(), "", format!("{NOTE} {ONE}"), "", &both),
        ("/X0 Do".into(), "", format!("{ONE} {NOTE} {TWO}"), "", &all),
        ("/X0 Do".into(), "", format!("{ONE} /X1 Do {TWO}"), NOTE, &all),
        ("/X0 Do".into(), "", format!("{NOTE} /X1 Do"), ONE, &both),
        // The clip ends inside the layer's content.
        (format!("q {CLIP} {ONE} /OC /MC1 BDC Q 0 0 1 rg 50 50 30 30 re f EMC"), "", String::new(), "", &both),
        // The clip cuts its art, on its own, in another clip, and set twice with its path left open.
        (format!("q {CLIP} {NOTE} {ONE} Q"), "", String::new(), "", &both),
        (format!("q {CLIP} {ONE} {NOTE} {TWO} Q"), "", String::new(), "", &all),
        (format!("q 42 42 45 45 re W n q {CLIP} {NOTE} {ONE} Q {TWO} Q"), "", String::new(), "", &all),
        (format!("q {open_box} q {open_box} {NOTE} {ONE} Q Q"), "", String::new(), "", &both),
        // A clip larger than the artboard of a `.ai`.
        (format!("q -5 -5 110 110 re W n {NOTE} {ONE} Q"), AI, String::new(), "", &both),
    ];
    for (content, entries, form, inner, expected) in cases {
        let d = import(&with_forms(&content, entries, [&form, inner], "", 1)).unwrap();
        let mut art = colors_by_print(&d);
        art.sort_by_key(|(_, prints)| *prints);
        assert_eq!(&art, expected, "{content} | {form} | {inner}");
        assert!(!d.layers.is_empty() && d.layers.iter().all(|l| l.visible), "{content} | {form} | {inner}");
    }
}

/// A layer that prints, nested in one that doesn't, doesn't print either: art outside the layers
/// doesn't go to it. The art of the sublayer is inside the content of the layer round it, which keeps it
/// there: on its own it would print, on a layer outside that one.
#[test]
fn art_outside_the_groups_beside_a_sublayer_of_a_layer_that_does_not_print_prints() {
    let (objs, catalog, [a, b]) = groups(1, "");
    let catalog = catalog.replace(&format!("/Order [{a} 0 R {b} 0 R]"), &format!("/Order [{b} 0 R [{a} 0 R]]"));
    let page = PdfPage {
        resources: format!("/Properties << /MC1 {a} 0 R /MC2 {b} 0 R >>"),
        ..PdfPage::new(100.0, 100.0, &format!("q {CLIP} /OC /MC2 BDC {NOTE} EMC {ONE} Q"))
    };
    let d = import(&pdf_with_catalog(&[page], &[&objs[0], &objs[1]], &catalog, None)).unwrap();
    let parent = d.layers.iter().find(|l| l.name.as_deref() == Some("Hidden")).unwrap();
    assert!(parent.children().unwrap().iter().any(|l| l.name.as_deref() == Some("Shapes") && printable(l)), "{parent:?}");
    let mut art = colors_by_print(&d);
    art.sort_by_key(|(_, prints)| *prints);
    assert_eq!(art, [(Color::rgb(0.0, 0.0, 1.0), false), (Color::rgb(1.0, 0.0, 0.0), true)]);
}

/// A clip that cuts the art of a layer that doesn't print and art outside the layers becomes a clip
/// group on each layer, with ids of their own, however often the art changes between them. Past the
/// import's objects it stays one group, which prints, with a warning.
#[test]
fn a_clip_round_a_layer_that_does_not_print_is_split_by_layer() {
    let bytes = with_forms(&format!("q {CLIP} {NOTE} {ONE} {NOTE} {TWO} Q"), "", ["", ""], "", 1);
    let read = |limit: usize| {
        let old = crate::import::TEST_MAX_OBJECTS.replace(limit);
        let r = crate::import::read(&bytes, &ImportOptions::default());
        crate::import::TEST_MAX_OBJECTS.set(old);
        let r = r.unwrap();
        (r.document, r.warnings.iter().any(|w| w.contains(PRINTS)))
    };
    let clips =
        |d: &Document, name: &str| d.layers.iter().filter(|l| l.name.as_deref() == Some(name)).flat_map(|l| clip_groups(l)).collect::<Vec<_>>();
    // The four objects drawn, and the clip group and clipping path that the split adds.
    let (split, warned) = read(6);
    assert!(!warned);
    assert_eq!(clips(&split, "Hidden"), [((40.0, 40.0), 2)]);
    assert_eq!(clips(&split, "Page 1"), [((40.0, 40.0), 2)]);
    let mut ids = vec![];
    split.walk(|n| ids.push(n.id));
    let count = ids.len();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), count, "each object has its own id");
    let (whole, warned) = read(5);
    assert!(warned);
    assert_eq!((clips(&whole, "Hidden"), clips(&whole, "Page 1")), (vec![], vec![((40.0, 40.0), 4)]));
}

/// A transparency group that stays one object goes to the layer that doesn't print only when all of
/// its art is on it, and else prints whole, with a warning. A clip beside other art in a knockout
/// group stays one element of it. A clip around all of its art goes on the group, whose objects are
/// then its elements. A clip in a group that adds nothing and goes is split by layer.
#[test]
fn a_transparency_group_with_art_outside_the_groups_prints_whole() {
    // The layer of each object on the page, how many objects it holds and its clip groups, and
    // whether the import warns.
    let open = |opacity: f32, bbox: &str, knockout: &str, content: &str| {
        let r = import_with_report(&with_group(None, opacity, bbox, knockout, content), &ImportOptions::default()).unwrap();
        let mut found = vec![];
        for l in &r.document.layers {
            for g in l.children().unwrap().iter() {
                found.push((l.name.clone().unwrap_or_default(), g.children().map_or(0, |c| c.len()), clip_groups(g)));
            }
        }
        (found, r.warnings.iter().any(|w| w.contains(PRINTS)))
    };
    let (page, whole_page) = ("Page 1".to_string(), "0 0 100 100");
    assert_eq!(open(0.5, whole_page, "", &format!("{NOTE} {ONE}")), (vec![(page.clone(), 2, vec![])], true));
    assert_eq!(open(0.5, whole_page, "", &format!("{NOTE} {NOTE}")), (vec![("Hidden".into(), 2, vec![])], false));
    let clipped = format!("q {CLIP} {NOTE} {ONE} Q");
    // In a form as large as the page, and in a smaller one, whose box holds all of its art.
    for bbox in [whole_page, "10 10 95 95"] {
        let element = (page.clone(), 2, vec![((40.0, 40.0), 2)]);
        assert_eq!(open(1.0, bbox, "/K true", &format!("{TWO} {clipped}")), (vec![element], true), "{bbox}");
        // Each clip group holds its clip and one object: the knockout group, or the art of one layer.
        let clip = |layer: &str| (layer.to_string(), 2, vec![((40.0, 40.0), 1)]);
        assert_eq!(open(1.0, bbox, "/K true", &clipped), (vec![clip("Page 1")], true), "{bbox}");
        assert_eq!(open(1.0, bbox, "", &clipped), (vec![clip("Hidden"), clip("Page 1")], false), "{bbox}");
    }
}

/// The art of a hidden layer stays hidden, and the other art in one transparency or clip group with
/// it stays visible: on the layer that doesn't print when all of it is on that layer. A clip leaves
/// the hidden art on its own layer; a transparency group takes it along, with a warning.
#[test]
fn art_of_a_hidden_layer_stays_hidden_in_one_group_with_other_art() {
    let hidden = ocg("Off", "/Usage << /View << /ViewState /OFF >> >>");
    let off = "/OC /MC0 BDC 0 1 1 rg 40 60 30 30 re f EMC";
    let (red, green, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 1.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    // The group's opacity and art, the art that shows, how much of its end prints, and whether the
    // import warns that art of the layer that doesn't print does.
    let cases = [
        (0.5, format!("{off} {ONE}"), vec![red], 1, false),
        (0.5, format!("{ONE} {off}"), vec![red], 1, false),
        (0.5, format!("{off} {NOTE}"), vec![blue], 0, false),
        (0.5, format!("{off} {NOTE} {ONE}"), vec![blue, red], 2, true),
        (0.5, format!("{TWO} q {CLIP} {off} {ONE} Q"), vec![green, red], 2, false),
        // A group at full opacity goes, so its clip reaches the page.
        (1.0, format!("q {CLIP} {off} {ONE} Q"), vec![red], 1, false),
        (1.0, format!("q {CLIP} {off} {NOTE} Q"), vec![blue], 0, false),
        (1.0, format!("q {CLIP} {off} {NOTE} {ONE} Q"), vec![blue, red], 1, false),
    ];
    for (opacity, content, shows, prints, warns) in cases {
        let r = import_with_report(&with_group(Some(&hidden), opacity, "0 0 100 100", "", &content), &ImportOptions::default()).unwrap();
        let mut art = vec![];
        colors_where(&r.document.layers, |n| n.visible, true, &mut art);
        assert_eq!(art.iter().filter(|(_, shown)| !shown).map(|(c, _)| *c).collect::<Vec<_>>(), [Color::rgb(0.0, 1.0, 1.0)], "{content}");
        assert_eq!(art.iter().filter(|(_, shown)| *shown).map(|(c, _)| *c).collect::<Vec<_>>(), shows, "{content}");
        let printed: Vec<Color> = colors_by_print(&r.document).into_iter().filter(|(_, prints)| *prints).map(|(c, _)| c).collect();
        assert_eq!(printed, shows[shows.len() - prints..], "{content}");
        assert_eq!(r.warnings.iter().any(|w| w.contains(PRINTS)), warns, "{content}");
        let moved = r.warnings.iter().any(|w| w == crate::import::HIDDEN_ART_MOVED);
        assert_eq!(moved, opacity < 1.0, "{content}");
        let own = r.document.layers.iter().find(|l| l.name.as_deref() == Some("Off")).map_or(vec![], |l| clip_groups(l));
        assert_eq!(own, if opacity < 1.0 { vec![] } else { vec![((40.0, 40.0), 1)] }, "{content}");
    }
}

/// A line of type of a hidden layer doesn't become one object with the visible line set like it above
/// or below it in the same transparency group.
#[test]
fn a_hidden_line_of_type_stays_apart_from_a_visible_one() {
    let hidden = ocg("Off", "/Usage << /View << /ViewState /OFF >> >>");
    let line = |y: f64, text: &str| format!("BT /F1 12 Tf 10 {y} Td ({text}) Tj ET");
    let off = |line: String| format!("/OC /MC0 BDC {line} EMC");
    let (one, two) = (line(50.0, "One"), line(36.0, "Two"));
    for (content, expected) in [
        (format!("{} {two}", off(one.clone())), [("One", false), ("Two", true)]),
        (format!("{one} {}", off(two.clone())), [("One", true), ("Two", false)]),
    ] {
        let d = import(&with_group(Some(&hidden), 0.5, "0 0 100 100", "", &content)).unwrap();
        let mut lines = vec![];
        d.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                lines.push((t.plain_text(), n.visible));
            }
        });
        assert_eq!(lines, expected.map(|(text, visible)| (text.to_string(), visible)), "{content}");
    }
}

/// Clips nested as deep as groups can be are split by layer, and so are deeper ones: each clip is
/// split as it ends, so none of the art prints that is on the layer that doesn't.
#[test]
fn clips_nested_deeper_than_groups_are_split_by_layer() {
    let printed = |levels: usize| {
        // Each clip cuts the left edge of the one in it.
        let clips: String = (0..levels).rev().map(|i| format!("q {} 45 40 40 re W n ", 45.0 + 0.1 * i as f64)).collect();
        let r =
            import_with_report(&with_forms(&format!("{clips}{NOTE} {ONE} {}", "Q ".repeat(levels)), "", ["", ""], "", 1), &ImportOptions::default())
                .unwrap();
        let mut art = colors_by_print(&r.document);
        art.sort_by_key(|(_, prints)| *prints);
        (art, r.warnings.iter().any(|w| w.contains(PRINTS)))
    };
    let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    let deepest = crate::import_scan::MAX_NESTING + 1;
    assert_eq!(printed(deepest), (vec![(blue, false), (red, true)], false));
    assert_eq!(printed(deepest + 1), (vec![(blue, false), (red, true)], false));
}

#[test]
fn a_form_hidden_by_its_own_group_stays_hidden() {
    let (objs, catalog, ids) = groups(1, "/OFF [{B}]");
    let form_no = first_extra(1) + 2;
    let form = stream(&format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /OC {} 0 R", ids[1]), "0 0 1 rg 50 50 30 30 re f");
    let page = PdfPage { resources: format!("/XObject << /X0 {form_no} 0 R >>"), ..PdfPage::new(100.0, 100.0, "1 0 0 rg 10 10 30 30 re f /X0 Do") };
    let r = import_with_report(&pdf_with_catalog(&[page], &[&objs[0], &objs[1], &form], &catalog, None), &ImportOptions::default()).unwrap();
    assert_eq!(names(&r.document), ["Page 1"]);
    assert_eq!(colors(&r.document.layers[0]), [Color::rgb(1.0, 0.0, 0.0)], "the hidden form isn't shown");
    assert!(r.warnings.iter().any(|w| w.contains("hidden layers")), "{:?}", r.warnings);
}

#[test]
fn view_usage_keeps_xobject_images_hidden_with_layers_enabled() {
    let group = first_extra(1);
    let (image, form, pattern) = (group + 1, group + 2, group + 3);
    let catalog =
        format!("/OCProperties << /OCGs [{group} 0 R] /D << /ON [{group} 0 R] /AS [<< /Event /View /Category [/View] /OCGs [{group} 0 R] >>] >> >>");
    let picture = stream(&format!("/Subtype /Image /OC {group} 0 R /Width 1 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8"), "rgb");
    let wrapper = stream("/Subtype /Form /BBox [0 0 1 1]", "/Im Do");
    let tile = stream(
        &format!(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 /Resources << /XObject << /Im {image} 0 R >> >>"
        ),
        "/Im Do",
    );
    let mut results = Vec::new();
    for draw in ["/Im Do", "/Form Do", "/Pattern cs /Tile scn 5 5 10 10 re f"] {
        let page = PdfPage {
            resources: format!("/XObject << /Im {image} 0 R /Form {form} 0 R >> /Pattern << /Tile {pattern} 0 R >>"),
            ..PdfPage::new(20.0, 20.0, &format!("1 0 0 rg 0 0 2 2 re f {draw}"))
        };
        for (view, hidden) in [("OFF", true), ("ON", false)] {
            let ocg = format!("<< /Type /OCG /Name (Image layer) /Usage << /View << /ViewState /{view} >> >> >>");
            let bytes = pdf_with_catalog(std::slice::from_ref(&page), &[&ocg, &picture, &wrapper, &tile], &catalog, None);
            let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
            assert_eq!(colors(&report.document.layers[0]).first(), Some(&Color::rgb(1.0, 0.0, 0.0)));
            results.push((draw, hidden, report.document.images.is_empty(), report.warnings.iter().any(|w| w.contains("hidden layers"))));
        }
    }
    assert_eq!(results.len(), 6, "{results:?}");
    assert!(results.iter().all(|(_, hidden, empty, warned)| empty == hidden && warned == hidden), "{results:?}");
}

/// An explicit View override turns off a group whose default state is on.
fn view_off_group(group: usize) -> (String, String) {
    (
        "<< /Type /OCG /Name (Hidden) /Usage << /View << /ViewState /OFF >> >> >>".into(),
        format!("/OCProperties << /OCGs [{group} 0 R] /D << /ON [{group} 0 R] /AS [<< /Event /View /Category [/View] /OCGs [{group} 0 R] >>] >> >>"),
    )
}

#[test]
fn layer_reopen_preserves_marked_content_memberships() {
    let a = first_extra(1);
    let (b, member, form) = (a + 1, a + 2, a + 3);
    let (hidden, _) = view_off_group(b);
    let catalog = format!("/OCProperties << /OCGs [{a} 0 R {b} 0 R] /D << /AS [<< /Event /View /Category [/View] /OCGs [{b} 0 R] >>] >> >>");
    let shown = "<< /Type /OCG /Name (Shown) >>";
    let resources = format!("/Properties << /M {member} 0 R /B {b} 0 R >> /XObject << /Form {form} 0 R >>");
    let mut results = Vec::new();
    for (first, second, policy, enclosed, visible, blocked) in [
        (a, b, "AllOn", false, false, true),
        (a, b, "AnyOff", false, true, true),
        (b, a, "AnyOn", false, true, false),
        (a, b, "AnyOn", false, true, false),
        (a, b, "AnyOn", true, false, true),
    ] {
        let membership = format!("<< /Type /OCMD /OCGs [{first} 0 R {second} 0 R] /P /{policy} >>");
        for inside_form in [false, true] {
            let marked = "/OC /M BDC 1 0 0 rg 5 5 4 4 re f EMC";
            let marked = if enclosed { format!("/OC /B BDC {marked} EMC") } else { marked.to_owned() };
            let wrapper = stream("/Subtype /Form /BBox [0 0 20 20]", &marked);
            let draw = if inside_form { "/Form Do" } else { &marked };
            let page =
                PdfPage { resources: resources.clone(), ..PdfPage::new(20.0, 20.0, &format!("{draw} /OC /B BDC 0 0 1 rg 10 10 4 4 re f EMC")) };
            let bytes = pdf_with_catalog(&[page], &[shown, &hidden, &membership, &wrapper], &catalog, None);
            let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
            let red = report.document.layers.iter().any(|layer| layer.visible && colors(layer).contains(&Color::rgb(1.0, 0.0, 0.0)));
            let blue = report.document.layers.iter().any(|layer| !layer.visible && colors(layer).contains(&Color::rgb(0.0, 0.0, 1.0)));
            let warned = report.warnings.iter().any(|w| w.contains("hidden layers"));
            results.push((policy, inside_form, enclosed, red == visible, blue != blocked, warned == blocked));
        }
    }
    assert_eq!(results.len(), 10, "{results:?}");
    assert!(results.iter().all(|(_, _, _, visible, recovered, warned)| *visible && *recovered && *warned), "{results:?}");
}

#[test]
fn layer_reopen_keeps_nested_plain_group_art_hidden() {
    let a = first_extra(1);
    let (b, form) = (a + 1, a + 2);
    let (hidden, _) = view_off_group(b);
    let catalog = format!("/OCProperties << /OCGs [{a} 0 R {b} 0 R] /D << /AS [<< /Event /View /Category [/View] /OCGs [{b} 0 R] >>] >> >>");
    let shown = "<< /Type /OCG /Name (Shown) >>";
    let resources = format!("/Properties << /A {a} 0 R /B {b} 0 R >> /XObject << /Form {form} 0 R >>");
    let marked = "/OC /B BDC /OC /A BDC 1 0 0 rg 5 5 4 4 re f EMC EMC";
    let wrapper = stream("/Subtype /Form /BBox [0 0 20 20]", marked);
    let mut results = Vec::new();
    for (draw, inside_form) in [(marked, false), ("/Form Do", true)] {
        let page = PdfPage {
            resources: resources.clone(),
            ..PdfPage::new(20.0, 20.0, &format!("0 1 0 rg 0 0 4 4 re f {draw} /OC /B BDC 0 0 1 rg 10 10 4 4 re f EMC"))
        };
        let bytes = pdf_with_catalog(&[page], &[shown, &hidden, &wrapper], &catalog, None);
        let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
        let mut red_visible = false;
        for layer in report.document.layers.iter().filter(|layer| layer.visible) {
            layer.walk(&mut |node| red_visible |= node.appearance.fill_paint().color() == Some(Color::rgb(1.0, 0.0, 0.0)));
        }
        let warned = report.warnings.iter().any(|w| w.contains("the art of hidden layers was left out"));
        results.push((inside_form, red_visible, warned));
    }
    assert_eq!(results.len(), 2, "{results:?}");
    assert!(results.iter().all(|(_, red_visible, warned)| !red_visible && *warned), "{results:?}");
}

/// Hidden art blocks reopening when it routes to a visible layer directly, including through a
/// form. A clip round hidden and visible art does not: each keeps its layer, whichever layer the
/// clip is first claimed for.
#[test]
fn layer_reopen_checks_hidden_art_where_it_is_drawn() {
    let a = first_extra(1);
    let (b, form, member, unrouted_member) = (a + 1, a + 2, a + 3, a + 4);
    let (hidden, _) = view_off_group(b);
    let catalog = format!("/OCProperties << /OCGs [{a} 0 R {b} 0 R] /D << /AS [<< /Event /View /Category [/View] /OCGs [{b} 0 R] >>] >> >>");
    let shown = "<< /Type /OCG /Name (Shown) >>";
    let membership = format!("<< /Type /OCMD /OCGs [{a} 0 R] /P /AllOff >>");
    let unrouted_membership = "<< /Type /OCMD /OCGs [] /P /AllOn >>";
    let resources = format!(
        "/Properties << /A {a} 0 R /B {b} 0 R /M {member} 0 R /Unrouted {unrouted_member} 0 R >> \
         /XObject << /Form {form} 0 R >> /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> \
         /T3 << /Type /Font /Subtype /Type3 >> >>"
    );
    let blue = "0 0 1 rg 10 10 4 4 re f";
    let clip = "0 0 12 12 re W n";
    let visible_clip = format!("EMC q 0 0 20 20 re W n /OC /A BDC 0 1 0 rg 0 10 2 2 re f EMC /OC /B BDC {blue} EMC Q /OC /B BDC");
    let unrouted_form = format!("/OC /Unrouted BDC {blue} EMC");
    let mut results = Vec::new();
    for (draw, form_content, blocked) in [
        // An empty visible tag, and one that only sets a color.
        (format!("/OC /A BDC EMC {blue}"), "", false),
        (format!("/OC /A BDC 1 0 0 rg EMC {blue}"), "", false),
        // Text operators that show no glyphs, in a form drawn in the visible group.
        (format!("/OC /A BDC /Form Do EMC {blue}"), "BT () Tj [-250] TJ ET", false),
        // A form drawn in the hidden content, with art in the visible group or without any.
        (format!("/Form Do {blue}"), "/OC /A BDC 1 0 0 rg 5 5 4 4 re f EMC", true),
        (format!("/Form Do {blue}"), "/OC /A BDC EMC", false),
        ("/Form Do".into(), unrouted_form.as_str(), false),
        // Text that only clips in the form. The glyphs of a Type 3 font can paint in that mode, and so
        // can those of a font that the resources lack.
        (format!("/Form Do {blue}"), "BT /F1 12 Tf 7 Tr 9 8 Td (H) Tj ET", false),
        (format!("/Form Do {blue}"), "BT /T3 12 Tf 7 Tr 9 8 Td (H) Tj ET", true),
        (format!("/Form Do {blue}"), "BT /Lost 12 Tf 7 Tr 9 8 Td (H) Tj ET", true),
        // A shading that the resources lack draws nothing in the visible group.
        (format!("/Form Do {blue}"), "/OC /A BDC /Lost sh EMC", false),
        // A clip that cuts through hidden art, claimed first by an empty visible tag, by a
        // membership that hides it in an all-on copy too, or by the hidden art itself.
        (format!("q {clip} /OC /A BDC EMC {blue} Q"), "", false),
        (format!("q {clip} /OC /M BDC EMC {blue} Q"), "", false),
        (format!("q {clip} {blue} /OC /A BDC EMC Q"), "", false),
        // A clip that covers the page.
        (visible_clip.clone(), "", false),
        // A clip that cuts through hidden art and is first claimed in visible content, with and
        // without an empty visible tag before the hidden art.
        (format!("EMC q {clip} /OC /A BDC 0 1 0 rg 0 10 2 2 re f EMC /OC /B BDC /OC /A BDC EMC {blue} EMC Q /OC /B BDC"), "", false),
        (format!("EMC q {clip} /OC /A BDC 0 1 0 rg 0 10 2 2 re f EMC /OC /B BDC {blue} EMC Q /OC /B BDC"), "", false),
        // A clip first claimed by hidden art, with visible art drawn in it later, with and without
        // an empty visible tag in the hidden content.
        (format!("EMC q {clip} /OC /B BDC {blue} /OC /A BDC EMC EMC /OC /A BDC 0 1 0 rg 0 10 2 2 re f EMC Q /OC /B BDC"), "", false),
        (format!("EMC q {clip} /OC /B BDC {blue} EMC /OC /A BDC 0 1 0 rg 0 10 2 2 re f EMC Q /OC /B BDC"), "", false),
        // The glyph clips the blue rectangle, and the empty visible tag claims the clip.
        (format!("q BT /F1 12 Tf 7 Tr 9 8 Td (H) Tj ET /OC /A BDC EMC {blue} Q"), "", false),
        // These operators can leave the enclosing clip open and unclaimed.
        (format!("q {clip} q 0 0 20 20 re W n /OC /A BDC EMC Q {blue} Q"), "", false),
        (format!("q {clip} q BT 7 Tr ET /OC /A BDC EMC Q {blue} Q"), "", false),
        (format!("q {clip} S /OC /A BDC EMC {blue} Q"), "", false),
        // A clip ended by a paint operator: the paint is outside the clip, so it does not claim it.
        (format!("q 1 1 0 rg 0 0 12 12 re W f /OC /A BDC EMC {blue} Q"), "", false),
        (format!("q 0 0 12 12 re W S /OC /A BDC EMC {blue} Q"), "", false),
        ("/Form Do".into(), "q 1 1 0 rg 0 0 12 12 re W f /OC /A BDC EMC 0 0 1 rg 10 10 4 4 re f Q", false),
    ] {
        let wrapper = stream("/Subtype /Form /BBox [0 0 20 20]", form_content);
        let page = PdfPage { resources: resources.clone(), ..PdfPage::new(20.0, 20.0, &format!("0 1 0 rg 0 0 4 4 re f /OC /B BDC {draw} EMC")) };
        let bytes = pdf_with_catalog(&[page], &[shown, &hidden, &wrapper, &membership, unrouted_membership], &catalog, None);
        let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
        if draw == visible_clip {
            assert!(
                report
                    .document
                    .layers
                    .iter()
                    .any(|layer| { layer.visible && layer.name.as_deref() == Some("Shown") && colors(layer) == [Color::rgb(0.0, 1.0, 0.0)] })
            );
        }
        // Whether red or blue is on a visible layer or green on a hidden one, and whether blue is
        // on a hidden one.
        let (mut shows_hidden_art, mut recovered) = (false, false);
        for layer in &report.document.layers {
            layer.walk(&mut |node| {
                let color = node.appearance.fill_paint().color();
                shows_hidden_art |= layer.visible && (color == Some(Color::rgb(1.0, 0.0, 0.0)) || color == Some(Color::rgb(0.0, 0.0, 1.0)));
                shows_hidden_art |= !layer.visible && color == Some(Color::rgb(0.0, 1.0, 0.0));
                recovered |= !layer.visible && color == Some(Color::rgb(0.0, 0.0, 1.0));
            });
        }
        let warned = report.warnings.iter().any(|w| w.contains("the art of hidden layers was left out"));
        results.push((draw, form_content, shows_hidden_art, recovered != blocked, warned == blocked));
    }
    assert_eq!(results.len(), 25, "{results:?}");
    assert!(results.iter().all(|(_, _, shows_hidden_art, recovered, warned)| !shows_hidden_art && *recovered && *warned), "{results:?}");
}

#[test]
fn layer_reopen_preserves_visible_xobject_memberships() {
    let group = first_extra(1);
    let (membership, image, form) = (group + 1, group + 2, group + 3);
    let (ocg, catalog) = view_off_group(group);
    let mut results = Vec::new();
    // With the catalog removed, /VE has no known groups and the policy decides.
    for (policy, blocked) in [("/P /AnyOff", true), ("/P /AllOff", true), ("/P /AnyOn /VE [/Not GROUP]", false)] {
        let policy = policy.replace("GROUP", &format!("{group} 0 R"));
        let member = format!("<< /Type /OCMD /OCGs [{group} 0 R] {policy} >>");
        for form_owns_membership in [false, true] {
            let attach = |owns| if owns { format!("/OC {membership} 0 R") } else { String::new() };
            let picture = stream(
                &format!("/Subtype /Image {} /Width 1 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8", attach(!form_owns_membership)),
                "rgb",
            );
            let wrapper = stream(&format!("/Subtype /Form /BBox [0 0 1 1] {}", attach(form_owns_membership)), "/Im Do");
            let page = PdfPage {
                resources: format!("/Properties << /G {group} 0 R >> /XObject << /Im {image} 0 R /Fm {form} 0 R >>"),
                ..PdfPage::new(20.0, 20.0, "/Fm Do /OC /G BDC 0 0 1 rg 5 5 10 10 re f EMC")
            };
            let bytes = pdf_with_catalog(&[page], &[&ocg, &member, &picture, &wrapper], &catalog, None);
            let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
            let recovered = report.document.layers.iter().any(|layer| !layer.visible && colors(layer) == [Color::rgb(0.0, 0.0, 1.0)]);
            results.push((
                policy.clone(),
                form_owns_membership,
                blocked,
                !report.document.images.is_empty(),
                recovered,
                report.warnings.iter().any(|w| w.contains("hidden layers")),
            ));
        }
    }
    assert_eq!(results.len(), 6, "{results:?}");
    assert!(results.iter().all(|(_, _, blocked, visible, recovered, warned)| *visible && *recovered != *blocked && warned == blocked), "{results:?}");
}

#[test]
fn layer_reopen_preserves_visible_inline_image_membership() {
    let group = first_extra(1);
    let (ocg, catalog) = view_off_group(group);
    let page = PdfPage {
        resources: format!("/Properties << /G {group} 0 R >>"),
        ..PdfPage::new(
            20.0,
            20.0,
            &format!(
                "/OC /G BDC 0 0 1 rg 5 5 10 10 re f EMC BI /W 1 /H 1 /CS /RGB /BPC 8 /F /AHx /OC << /Type /OCMD /OCGs [{group} 0 R] /P /AnyOff >> ID FF0000> EI"
            ),
        )
    };
    let bytes = pdf_with_catalog(&[page], &[&ocg], &catalog, None);
    let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
    assert!(!report.document.images.is_empty());
    assert!(report.warnings.iter().any(|w| w.contains("hidden layers")), "{:?}", report.warnings);
}

#[test]
fn layer_reopen_preserves_visibility_inside_painted_patterns() {
    let group = first_extra(1);
    let (pattern, form) = (group + 1, group + 2);
    let (ocg, catalog) = view_off_group(group);
    let marked = "/OC /G BDC /Span BMC 0 0 1 rg 0 0 1 1 re f EMC EMC";
    let props = format!("/Properties << /G {group} 0 R >>");
    let wrapper = stream(&format!("/Subtype /Form /BBox [0 0 1 1] /Resources << {props} >>"), marked);
    let mut results = Vec::new();
    for (content, in_form) in [(marked, false), ("/Fm Do", true)] {
        let tile = stream(
            &format!(
                "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 2 2] /XStep 2 /YStep 2 /Resources << {props} /XObject << /Fm {form} 0 R >> >>"
            ),
            &format!("1 0 0 rg 1 1 1 1 re f {content}"),
        );
        for draw in [
            "/Pattern cs /P scn q 1 g Q 2 2 10 10 re f",
            "/Pattern CS /P SCN 2 2 10 10 re S",
            "/Pattern CS /P SCN 2 2 10 10 re B",
            "/Pattern cs /P scn BT /F 10 Tf (A) Tj ET",
        ] {
            let page = PdfPage {
                resources: format!("{props} /Pattern << /P {pattern} 0 R >> /Font << /F << /Subtype /Type1 /BaseFont /Helvetica >> >>"),
                ..PdfPage::new(20.0, 20.0, draw)
            };
            let bytes = pdf_with_catalog(&[page], &[&ocg, &tile, &wrapper], &catalog, None);
            let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
            let art = &report.document.patterns[0].art;
            let has_hidden = art.iter().any(|node| node.appearance.fill().and_then(|f| f.paint.color()) == Some(Color::rgb(0.0, 0.0, 1.0)));
            results.push((in_form, draw, has_hidden, report.warnings.iter().any(|w| w.contains("hidden layers"))));
        }
    }
    assert_eq!(results.len(), 8, "{results:?}");
    assert!(results.iter().all(|(_, _, has_hidden, warned)| !has_hidden && *warned), "{results:?}");
}

#[test]
fn layer_reopen_ignores_unpainted_pattern_selections() {
    let group = first_extra(1);
    let (image, pattern, outer) = (group + 1, group + 2, group + 3);
    let (ocg, catalog) = view_off_group(group);
    let picture = stream(&format!("/Subtype /Image /OC {group} 0 R /Width 1 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8"), "rgb");
    let pattern_dict = "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1";
    let tile = stream(&format!("{pattern_dict} /Resources << /XObject << /Im {image} 0 R >> >>"), "/Im Do");
    let wrapper = stream(&format!("{pattern_dict} /Resources << /Pattern << /P {pattern} 0 R >> >>"), "q /Pattern cs /P scn Q 1 0 0 rg 0 0 1 1 re f");
    let mut results = Vec::new();
    for draw in [
        "q /Pattern cs /P scn Q 0 0 2 2 re f",
        "/Pattern cs /P scn 1 g 0 0 2 2 re f",
        "/Pattern cs /P scn /DeviceRGB cs 0 0 2 2 re f",
        "/Pattern cs /P scn 0 sc 0 0 2 2 re f",
        "/Pattern cs /P scn 0 scn 0 0 2 2 re f",
        "/Pattern cs /P scn q 0 0 2 2 re W n f Q",
        "/Pattern CS /P SCN 0 0 2 2 re f",
        "/Pattern cs /Outer scn 0 0 2 2 re f",
    ] {
        let page = PdfPage {
            resources: format!("/Properties << /G {group} 0 R >> /Pattern << /P {pattern} 0 R /Outer {outer} 0 R >>"),
            ..PdfPage::new(20.0, 20.0, &format!("{draw} /OC /G BDC 0 0 1 rg 5 5 10 10 re f EMC"))
        };
        let bytes = pdf_with_catalog(&[page], &[&ocg, &picture, &tile, &wrapper], &catalog, None);
        let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
        let recovered = report.document.layers.iter().any(|layer| !layer.visible && colors(layer) == [Color::rgb(0.0, 0.0, 1.0)]);
        results.push((draw, recovered, report.warnings.iter().any(|w| w.contains("hidden layers"))));
    }
    assert_eq!(results.len(), 8, "{results:?}");
    assert!(results.iter().all(|(_, recovered, warned)| *recovered && !warned), "{results:?}");
}

#[test]
fn layer_reopen_preserves_visibility_in_masks_and_type3_glyphs() {
    let group = first_extra(1);
    let (image, mask, glyph, font, hidden_mask) = (group + 1, group + 2, group + 3, group + 4, group + 5);
    let (ocg, catalog) = view_off_group(group);
    let resources = format!("/Properties << /G {group} 0 R >> /XObject << /Im {image} 0 R >>");
    let picture = stream("/Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8", "rgb");
    let artwork = "1 g 0 0 5 5 re f /OC /G BDC 10 0 0 10 0 0 cm /Im Do EMC";
    let mask_stream =
        stream(&format!("/Subtype /Form /BBox [0 0 10 10] /Group << /S /Transparency /CS /DeviceRGB >> /Resources << {resources} >>"), artwork);
    let hidden_mask_stream = stream(
        &format!("/Subtype /Form /BBox [0 0 10 10] /Group << /S /Transparency /CS /DeviceRGB >> /OC {group} 0 R /Resources << {resources} >>"),
        "10 0 0 10 0 0 cm /Im Do",
    );
    let glyph_stream = stream("", &format!("1000 0 d0 {artwork}"));
    let font_dict = format!(
        "<< /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] /Resources << {resources} >> /CharProcs << /A {glyph} 0 R >> /Encoding << /Differences [65 /A] >> /FirstChar 65 /LastChar 65 /Widths [10] >>"
    );
    for (mask, draw) in [(mask, "/GS gs 1 0 0 rg 0 0 10 10 re f"), (hidden_mask, "/GS gs 1 0 0 rg 0 0 10 10 re f"), (mask, "BT /F 10 Tf (A) Tj ET")] {
        let page = PdfPage {
            resources: format!("/Font << /F {font} 0 R >> /ExtGState << /GS << /SMask << /S /Luminosity /G {mask} 0 R >> >> >>"),
            ..PdfPage::new(20.0, 20.0, draw)
        };
        let bytes = pdf_with_catalog(&[page], &[&ocg, &picture, &mask_stream, &glyph_stream, &font_dict, &hidden_mask_stream], &catalog, None);
        let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
        assert!(report.document.images.is_empty(), "{mask}: {draw}");
        assert!(report.warnings.iter().any(|w| w.contains("hidden layers")), "{mask}: {draw}: {:?}", report.warnings);
    }
}

#[test]
fn layer_reopen_checks_the_mask_at_transparency_form_entry() {
    let group = first_extra(1);
    let (mask, form, outer, outer_mask) = (group + 1, group + 2, group + 3, group + 4);
    let (ocg, catalog) = view_off_group(group);
    let mask_stream =
        stream("/Subtype /Form /BBox [0 0 20 20] /Group << /S /Transparency /CS /DeviceRGB >>", "1 g 0 0 5 5 re f /OC /G BDC 5 5 10 10 re f EMC");
    let wrapper = stream("/Subtype /Form /BBox [0 0 20 20]", "/Form Do");
    let mask_wrapper = stream("/Subtype /Form /BBox [0 0 20 20] /Group << /S /Transparency >>", "/GS gs /Form Do");
    let mut results = Vec::new();
    for (group_dict, masked) in [("", false), ("/Group << /S /Transparency /I true >>", true), ("/Group << /S /Transparency >>", true)] {
        let inner = stream(&format!("/Subtype /Form /BBox [0 0 20 20] {group_dict}"), "/Clear gs 1 0 0 rg 0 0 20 20 re f");
        for draw in ["/GS gs /Form Do", "/GS gs /Outer Do", "/UseOuter gs 1 0 0 rg 0 0 20 20 re f"] {
            let page = PdfPage {
                resources: format!(
                    "/Properties << /G {group} 0 R >> /XObject << /Form {form} 0 R /Outer {outer} 0 R >> /ExtGState << /GS << /SMask << /S /Luminosity /G {mask} 0 R >> >> /Clear << /SMask /None >> /UseOuter << /SMask << /S /Alpha /G {outer_mask} 0 R >> >> >>"
                ),
                ..PdfPage::new(20.0, 20.0, &format!("q {draw} Q /OC /G BDC 0 0 1 rg 10 10 4 4 re f EMC"))
            };
            let bytes = pdf_with_catalog(&[page], &[&ocg, &mask_stream, &inner, &wrapper, &mask_wrapper], &catalog, None);
            let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
            let recovered = report.document.layers.iter().any(|layer| !layer.visible && colors(layer).contains(&Color::rgb(0.0, 0.0, 1.0)));
            results.push((group_dict, draw, masked, recovered, report.warnings.iter().any(|w| w.contains("hidden layers"))));
        }
    }
    assert_eq!(results.len(), 9, "{results:?}");
    assert!(results.iter().all(|(_, _, masked, recovered, warned)| recovered != masked && warned == masked), "{results:?}");
}

#[test]
fn layer_reopen_requires_complete_mask_and_type3_visibility_reads() {
    use crate::import_scan::TEST_MAX_NESTED_CONTENT;

    let group = first_extra(1);
    let (nested, font, image, in_data, masked, own_mask) = (group + 1, group + 2, group + 3, group + 4, group + 5, group + 6);
    let (ocg, catalog) = view_off_group(group);
    let font_dict = format!(
        "<< /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] /CharProcs << /A {nested} 0 R >> /Encoding << /Differences [65 /A] >> /FirstChar 65 /LastChar 65 /Widths [10] >>"
    );
    let mut results = Vec::new();
    let mask_attrs = "/Subtype /Form /BBox [0 0 20 20] /Group << /S /Transparency >>";
    let rgb = |entries: &str| stream(&format!("/Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8 {entries}"), "rgb");
    let pictures = [rgb("/Mask [0 0 0 0 0 0]"), rgb("/SMaskInData 1"), rgb(&format!("/SMask {own_mask} 0 R"))];
    let own = stream("/Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", "g");
    for (attrs, prefix, draw, paints) in [
        ("", "1000 0 d0 ", "BT /F 10 Tf (A) Tj ET", true),
        (mask_attrs, "", "q /GS gs 1 0 0 rg 0 0 20 20 re f Q", true),
        (mask_attrs, "", "q /GS gs f Q", false),
        // Only a mask of the image itself replaces the mask of the graphics state.
        (mask_attrs, "", "q /GS gs /Im Do Q", true),
        (mask_attrs, "", "q /GS gs /InData Do Q", true),
        (mask_attrs, "", "q /GS gs /Masked Do Q", false),
    ] {
        let page = PdfPage {
            resources: format!(
                "/Properties << /G {group} 0 R >> /Font << /F {font} 0 R >> /XObject << /Im {image} 0 R /InData {in_data} 0 R /Masked {masked} 0 R >> /ExtGState << /GS << /SMask << /S /Alpha /G {nested} 0 R >> >> >>"
            ),
            ..PdfPage::new(20.0, 20.0, &format!("{draw} /OC /G BDC 0 0 1 rg 10 10 4 4 re f EMC"))
        };
        for (tail, changes) in [("5 5 10 10 re f", false), ("/OC /G BDC 5 5 10 10 re f EMC", true)] {
            let artwork = format!("{prefix}1 g 0 0 5 5 re f {tail}");
            let nested_stream = stream(attrs, &artwork);
            let [key, data, soft] = &pictures;
            let bytes = pdf_with_catalog(std::slice::from_ref(&page), &[&ocg, &nested_stream, &font_dict, key, data, soft, &own], &catalog, None);
            for (budget, blocked) in [(0, true), (artwork.len() - 1, true), (artwork.len(), changes)] {
                let blocked = paints && blocked;
                let old = TEST_MAX_NESTED_CONTENT.replace(budget);
                let report = crate::import::read(&bytes, &ImportOptions::default());
                TEST_MAX_NESTED_CONTENT.set(old);
                let report = report.unwrap();
                let recovered = report.document.layers.iter().any(|layer| !layer.visible && colors(layer).contains(&Color::rgb(0.0, 0.0, 1.0)));
                results.push((draw, tail, budget, blocked, recovered, report.warnings.iter().any(|w| w.contains("hidden layers"))));
            }
        }
    }
    assert_eq!(results.len(), 36, "{results:?}");
    assert!(results.iter().all(|(_, _, _, blocked, recovered, warned)| recovered != blocked && warned == blocked), "{results:?}");
}

#[test]
fn layer_reopen_checks_shared_masks_and_glyphs_in_each_property_scope() {
    let a = first_extra(1);
    let (b, mask, gs, glyph, font, first, second) = (a + 1, a + 2, a + 3, a + 4, a + 5, a + 6, a + 7);
    let (hidden, _) = view_off_group(b);
    let catalog = format!("/OCProperties << /OCGs [{a} 0 R {b} 0 R] /D << /AS [<< /Event /View /Category [/View] /OCGs [{b} 0 R] >>] >> >>");
    let marked = "1 g 0 0 5 5 re f /OC /Mark BDC 5 5 10 10 re f EMC";
    let mask_stream = stream("/Subtype /Form /BBox [0 0 20 20] /Group << /S /Transparency >>", marked);
    let gs_dict = format!("<< /SMask << /S /Alpha /G {mask} 0 R >> >>");
    let glyph_stream = stream("", &format!("1000 0 d0 {marked}"));
    let font_dict = format!(
        "<< /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] /CharProcs << /A {glyph} 0 R >> /Encoding << /Differences [65 /A] >> /FirstChar 65 /LastChar 65 /Widths [10] >>"
    );
    let page = PdfPage {
        resources: format!("/Properties << /B {b} 0 R >> /XObject << /First {first} 0 R /Second {second} 0 R >>"),
        ..PdfPage::new(20.0, 20.0, "/First Do /Second Do /OC /B BDC 0 0 1 rg 10 10 4 4 re f EMC")
    };
    let mut results = Vec::new();
    for draw in ["/GS gs 1 0 0 rg 0 0 20 20 re f", "BT /F 10 Tf (A) Tj ET"] {
        let wrapper = |group| {
            stream(
                &format!(
                    "/Subtype /Form /BBox [0 0 20 20] /Resources << /Properties << /Mark {group} 0 R >> /ExtGState << /GS {gs} 0 R >> /Font << /F {font} 0 R >> >>"
                ),
                draw,
            )
        };
        for (second_group, blocked) in [(a, false), (b, true)] {
            let bytes = pdf_with_catalog(
                std::slice::from_ref(&page),
                &["<< /Type /OCG /Name (Shown) >>", &hidden, &mask_stream, &gs_dict, &glyph_stream, &font_dict, &wrapper(a), &wrapper(second_group)],
                &catalog,
                None,
            );
            let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
            results.push((draw, blocked, report.warnings.iter().any(|w| w.contains("hidden layers"))));
        }
    }
    assert_eq!(results.len(), 4, "{results:?}");
    assert!(results.iter().all(|(_, blocked, warned)| blocked == warned), "{results:?}");
}

#[test]
fn layer_reopen_requires_a_complete_encoding_for_painted_type3_procedures() {
    let group = first_extra(1);
    let (glyph, font) = (group + 1, group + 2);
    let (ocg, catalog) = view_off_group(group);
    let glyph_stream = stream("", "1000 0 d0 1 g 0 0 5 5 re f /OC /G BDC 5 5 10 10 re f EMC");
    let resources = format!("/Properties << /G {group} 0 R >> /Font << /F {font} 0 R >>");
    let mut results = Vec::new();
    for (prefix, paint, blocked) in [(0, true, true), (1024, true, true), (1024, false, false)] {
        let differences = "65 ".repeat(prefix);
        let font_dict = format!(
            "<< /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] /CharProcs << /A {glyph} 0 R >> /Encoding << /Differences [{differences}65 /A] >> /FirstChar 65 /LastChar 65 /Widths [10] >>"
        );
        let text = if paint { "BT /F 10 Tf (A) Tj ET" } else { "BT /F 10 Tf ET" };
        let page = PdfPage { resources: resources.clone(), ..PdfPage::new(20.0, 20.0, &format!("{text} /OC /G BDC 0 0 1 rg 10 10 4 4 re f EMC")) };
        let bytes = pdf_with_catalog(&[page], &[&ocg, &glyph_stream, &font_dict], &catalog, None);
        let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
        results.push((prefix, paint, blocked, report.warnings.iter().any(|w| w.contains("hidden layers"))));
    }
    assert_eq!(results.len(), 3, "{results:?}");
    assert!(results.iter().all(|(_, _, blocked, warned)| blocked == warned), "{results:?}");
}

#[test]
fn view_usage_scan_reads_only_the_bounded_array_prefixes() {
    use std::sync::Arc;

    use craft::pdf::syntax::Pdf;

    let group = first_extra(1);
    let ocg = "<< /Type /OCG /Name (Hidden) /Usage << /View << /ViewState /OFF >> >> >>";
    let page = PdfPage::new(10.0, 10.0, "");
    let group_ref = format!("{group} 0 R");
    let application = format!("<< /Event /View /Category [/View] /OCGs [{group_ref}] >>");
    // The structural reader can skip this external stream, but it cannot read it as an item.
    // Exercise the bounded evaluator directly. The public importer still validates the whole file.
    let unreadable = "<< /F (x) >> stream";
    let applications = [
        format!("{} {application} {unreadable}", "null ".repeat(255)),
        format!("<< /Event /View /Category [{} /View {unreadable}] /OCGs [{group_ref}] >>", "/Print ".repeat(15)),
        format!("<< /Event /View /Category [/View] /OCGs [{} {group_ref} {unreadable}] >>", "null ".repeat(4095)),
    ];
    let mut observed = Vec::new();
    for (applications, hides) in applications.into_iter().map(|apps| (apps, true)).chain([
        (format!("{} {application}", "null ".repeat(256)), false),
        (format!("<< /Event /View /Category [{} /View] /OCGs [{group_ref}] >>", "/Print ".repeat(16)), false),
        (format!("<< /Event /View /Category [/View] /OCGs [{} {group_ref}] >>", "null ".repeat(4096)), false),
    ]) {
        let catalog = format!("/OCProperties << /OCGs [{group_ref}] /D << /ON [{group_ref}] /AS [{applications}] >> >>");
        let bytes = pdf_with_catalog(std::slice::from_ref(&page), &[ocg], &catalog, None);
        let pdf = Pdf::new(Arc::new(bytes)).unwrap();
        let ocgs = crate::import_scan::Ocgs::read(&pdf);
        observed.push((ocgs.skips_any(), hides));
    }
    assert_eq!(observed.len(), 6, "{observed:?}");
    assert!(observed.iter().all(|(actual, expected)| actual == expected), "{observed:?}");
}

#[test]
fn an_encrypted_file_keeps_its_hidden_layers() {
    let (objs, catalog, ids) = groups(1, "/OFF [{B}]");
    let bytes = pdf_with_catalog(&[page(ids)], &[&objs[0], &objs[1]], &catalog, Some("pw"));
    let r = import_with_report(&bytes, &ImportOptions { password: Some("pw".into()), ..Default::default() }).unwrap();
    let d = r.document;
    assert_eq!(d.layers.len(), 3, "{:?}", r.warnings);
    assert!(d.layers[0].visible && !d.layers[1].visible);
    assert_eq!(colors(&d.layers[1]), [Color::rgb(0.0, 0.0, 1.0)]);
}

/// A page drawing `before`, white and red squares in "Shapes", then `after`; `ai`: with an
/// editor's private data (a PDF-compatible `.ai`).
fn page_fill(before: &str, after: &str, ai: bool) -> Document {
    let (objs, catalog, ids) = groups(1, "");
    let page = PdfPage {
        resources: format!(
            "/Properties << /MC0 {} 0 R >> /ExtGState << /GS0 << /ca 0.5 >> >> /ColorSpace << /W [/Separation /White /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 0] /N 1 >>] >>",
            ids[0]
        ),
        entries: if ai { "/PieceInfo << /Illustrator << /Private << /AIPrivateData1 7 /NumBlock 1 >> >> >>".into() } else { String::new() },
        ..PdfPage::new(200.0, 100.0, &format!("{before} /OC /MC0 BDC 1 1 1 rg 20 20 60 60 re f 1 0 0 rg 120 20 60 60 re f EMC {after}"))
    };
    import(&pdf_with_catalog(&[page], &[&objs[0], &objs[1]], &catalog, None)).unwrap()
}

/// A file with an editor's private data says that art off its artboards isn't in the part read
/// (#472); a plain PDF has nothing to say.
#[test]
fn an_ai_file_notes_that_its_art_off_the_artboards_is_not_read() {
    for ai in [false, true] {
        let page = PdfPage {
            entries: if ai { "/PieceInfo << /Illustrator << /Private << /AIPrivateData1 7 /NumBlock 1 >> >> >>".into() } else { String::new() },
            ..PdfPage::new(100.0, 100.0, "1 0 0 rg 10 10 30 30 re f")
        };
        let r = import_with_report(&pdf_with_catalog(&[page], &[], "", None), &ImportOptions::default()).unwrap();
        assert_eq!(r.warnings, if ai { vec![crate::import::OFF_ARTBOARD_NOTE.to_string()] } else { vec![] });
    }
}

fn path_count(d: &Document) -> usize {
    let mut n = 0;
    d.walk(|c| n += usize::from(matches!(c.kind, NodeKind::Path { .. })));
    n
}

#[test]
fn an_ai_files_white_page_outside_its_layers_is_not_art() {
    // RGB, grey and CMYK white, the rectangle drawn either way round.
    for fill in ["1 1 1 rg 0 0 200 100 re f", "1 g 0 100 200 -100 re f", "0 0 0 0 k 0 0 200 100 re f"] {
        let d = page_fill(fill, "", true);
        assert_eq!(names(&d), ["Shapes"], "{fill}");
        assert_eq!(path_count(&d), 2, "{fill}");
        assert_eq!(colors(&d.layers[0]), [Color::rgb(1.0, 1.0, 1.0), Color::rgb(1.0, 0.0, 0.0)], "{fill}");
    }
}

#[test]
fn a_page_fill_that_is_art_stays() {
    // A plain PDF's white background is art, as are an .ai's fills that aren't a plain white
    // page under its layers: grey, smaller or larger than the page, stroked, translucent or a
    // white ink.
    let page = "1 1 1 rg 0 0 200 100 re f";
    let kept = [
        (page, false),
        ("0.9 g 0 0 200 100 re f", true),
        ("1 g 10 10 180 80 re f", true),
        ("1 g -20 -20 240 140 re f", true),
        ("1 g 0 G 0 0 200 100 re B", true),
        ("/GS0 gs 1 g 0 0 200 100 re f", true),
        ("/W cs 1 scn 0 0 200 100 re f", true),
    ];
    for (fill, ai) in kept {
        let d = page_fill(fill, "", ai);
        assert_eq!(names(&d), ["Page 1", "Shapes"], "{fill}");
        assert_eq!(path_count(&d), 3, "{fill}");
    }
    // Stroked under a matrix that stretches: the fill, then the outline of its line.
    let d = page_fill("q 1 g 0 G 2 w 2 0 0 1 0 0 cm 0 0 100 100 re B Q", "", true);
    assert_eq!(names(&d), ["Page 1", "Shapes"]);
    assert_eq!(path_count(&d), 4);
    // Painted over the layers.
    let d = page_fill("", page, true);
    assert_eq!(names(&d), ["Shapes", "Page 1"]);
    assert_eq!(path_count(&d), 3);
    // With a blend mode, in an isolated group.
    let (objs, catalog, ids) = groups(1, "");
    let form = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 200 100] /Group << /S /Transparency /I true >> /Resources << /ExtGState << /Mul << /BM /Multiply >> >> >>",
        &format!("/Mul gs {page}"),
    );
    let file = PdfPage {
        resources: format!("/Properties << /MC0 {} 0 R >> /XObject << /X {} 0 R >>", ids[0], first_extra(1) + 2),
        entries: "/PieceInfo << /Illustrator << /Private << /AIPrivateData1 7 /NumBlock 1 >> >> >>".into(),
        ..PdfPage::new(200.0, 100.0, "/X Do /OC /MC0 BDC 1 0 0 rg 120 20 60 60 re f EMC")
    };
    let d = import(&pdf_with_catalog(&[file], &[&objs[0], &objs[1], &form], &catalog, None)).unwrap();
    assert_eq!(names(&d), ["Page 1", "Shapes"]);
    assert_eq!(path_count(&d), 2);
}

/// A page drawing a red, a blue and a green square in groups `defs` (as `/MC0`–`/MC2`), the
/// catalog listing them with default configuration `config`, plus `more` objects; in `config` and
/// `more`, `{0}`–`{2}` stand for the groups.
fn three_groups(defs: [&str; 3], more: &[&str], config: &str) -> Vec<u8> {
    let refs = [0, 1, 2].map(|i| format!("{} 0 R", first_extra(1) + i));
    let fill = |s: &str| (0..3).fold(s.to_string(), |s, i| s.replace(&format!("{{{i}}}"), &refs[i]));
    let content = "/OC /MC0 BDC 1 0 0 rg 10 10 20 20 re f EMC /OC /MC1 BDC 0 0 1 rg 40 40 20 20 re f EMC /OC /MC2 BDC 0 1 0 rg 70 70 20 20 re f EMC";
    let page = PdfPage { resources: fill("/Properties << /MC0 {0} /MC1 {1} /MC2 {2} >>"), ..PdfPage::new(100.0, 100.0, content) };
    let catalog = format!("/OCProperties << /OCGs [{}] /D << {} >> >> ", refs.join(" "), fill(config));
    let more: Vec<String> = more.iter().map(|m| fill(m)).collect();
    let objs: Vec<&str> = defs.iter().copied().chain(more.iter().map(String::as_str)).collect();
    pdf_with_catalog(&[page], &objs, &catalog, None)
}

fn ocg(name: &str, usage: &str) -> String {
    format!("<< /Type /OCG /Name ({name}) {usage} >>")
}

fn visibility(layers: &[std::sync::Arc<Node>]) -> Vec<bool> {
    layers.iter().map(|l| l.visible).collect()
}

/// A group name without a byte order mark is PDFDocEncoding (ISO 32000-1 Annex D, Table D.2),
/// which differs from Latin-1 at 0x18 to 0x1F and 0x80 to 0xA0.
#[test]
fn layer_names_without_a_byte_order_mark_are_pdf_doc_encoding() {
    let bytes = three_groups([&ocg(r"Art\205final", ""), &ocg(r"\215Caf\351\216 \240", ""), &ocg("Plain", "")], &[], "");
    assert_eq!(names(&import(&bytes).unwrap()), ["Art\u{2013}final", "\u{201C}Caf\u{E9}\u{201D} \u{20AC}", "Plain"]);
}

#[test]
fn a_view_state_that_is_off_hides_the_layer_with_its_art() {
    let off = ocg("Off", "/Usage << /View << /ViewState /OFF >> >>");
    // With an /AS entry for viewing, the view state wins over the default configuration.
    let on = ocg("On", "/Usage << /View << /ViewState /ON >> >>");
    let bytes = three_groups([&ocg("Plain", ""), &off, &on], &[], "/OFF [{2}] /AS [<< /Event /View /Category [/View] /OCGs [{1} {2}] >>]");
    let d = import(&bytes).unwrap();
    assert_eq!(names(&d), ["Plain", "Off", "On"]);
    assert_eq!(visibility(&d.layers), [true, false, true]);
    assert_eq!(colors(&d.layers[1]), [Color::rgb(0.0, 0.0, 1.0)]);
    assert_eq!(colors(&d.layers[2]), [Color::rgb(0.0, 1.0, 0.0)], "the art the default configuration hides is read");
    // Without one, a view state that is off still hides the layer.
    let d = import(&three_groups([&ocg("Plain", ""), &off, &ocg("Other", "")], &[], "")).unwrap();
    assert_eq!(visibility(&d.layers), [true, false, true]);
    assert_eq!(colors(&d.layers[1]), [Color::rgb(0.0, 0.0, 1.0)]);
}

#[test]
fn nested_groups_become_sublayers_and_hidden_ones_keep_their_art() {
    // The order as an object of its own (as Illustrator writes it): "Top" holds "Sub", which is
    // off; a label's groups stay at the level of the label.
    let order = first_extra(1) + 3;
    let bytes = three_groups(
        [&ocg("Top", ""), &ocg("Sub", ""), &ocg("Other", "")],
        &["[{0} [{1}] [(Label) {2}]]"],
        &format!("/OFF [{{1}}] /Order {order} 0 R"),
    );
    let d = import(&bytes).unwrap();
    assert_eq!(names(&d), ["Top", "Other"]);
    assert_eq!(visibility(&d.layers), [true, true]);
    let top = d.layers[0].children().unwrap();
    assert_eq!(top.len(), 2, "its art, then its sublayer");
    assert_eq!(top[0].appearance.fill().and_then(|f| f.paint.color()), Some(Color::rgb(1.0, 0.0, 0.0)));
    let sub = &top[1];
    assert!(matches!(sub.kind, NodeKind::Layer { .. }) && sub.name.as_deref() == Some("Sub"));
    assert!(!sub.visible, "the sublayer that is off is hidden");
    assert_eq!(colors(sub), [Color::rgb(0.0, 0.0, 1.0)], "with its art");
    assert_eq!(d.layer_color(sub.id), d.layer_color(d.layers[0].id), "a sublayer takes its layer's colour");
    assert_eq!(colors(&d.layers[1]), [Color::rgb(0.0, 1.0, 0.0)]);
}

#[test]
fn a_sublayer_that_paints_first_brings_its_parent_layer() {
    // "Sub" paints first; "Top", its parent, paints its own art last.
    let bytes = three_groups([&ocg("Sub", ""), &ocg("Other", ""), &ocg("Top", "")], &[], "/Order [{2} [{0}] {1}]");
    let d = import(&bytes).unwrap();
    assert_eq!(names(&d), ["Top", "Other"]);
    let top = d.layers[0].children().unwrap();
    assert_eq!(top.len(), 2);
    assert_eq!(top[0].name.as_deref(), Some("Sub"));
    assert_eq!(colors(&top[0]), [Color::rgb(1.0, 0.0, 0.0)]);
    assert_eq!(top[1].appearance.fill().and_then(|f| f.paint.color()), Some(Color::rgb(0.0, 1.0, 0.0)));
}

#[test]
fn hostile_layer_orders_stay_bounded() {
    // A group listed twice, under itself, and an order nested far deeper than layers go.
    let deep = format!("{}{{2}}{}", "[".repeat(40), "]".repeat(40));
    let order = format!("[{{0}} [{{0}} {{1}}] {{1}} [{{0}}] {deep}]");
    let d = import(&three_groups([&ocg("A", ""), &ocg("B", ""), &ocg("C", "")], &[], &format!("/Order {order}"))).unwrap();
    assert_eq!(names(&d), ["A", "C"], "C, listed too deep, stays a top-level layer");
    assert_eq!(d.layers[0].children().unwrap()[1].name.as_deref(), Some("B"));
    let mut count = 0;
    d.walk(|n| count += usize::from(matches!(n.kind, NodeKind::Layer { .. })));
    assert_eq!(count, 3, "each group is one layer");
}

#[test]
fn thousands_of_layers_hidden_ones_included_all_come_in() {
    const N: usize = 3000;
    let first = first_extra(1);
    let objs: Vec<String> = (0..N).map(|i| ocg(&format!("L{i}"), "")).collect();
    let refs: Vec<String> = (0..N).map(|i| format!("{} 0 R", first + i)).collect();
    let props: String = refs.iter().enumerate().map(|(i, r)| format!("/M{i} {r} ")).collect();
    let content: String = (0..N).map(|i| format!("/OC /M{i} BDC {} {} 1 1 re f EMC ", i % 100, i / 100)).collect();
    let off: Vec<&str> = refs.iter().step_by(2).map(String::as_str).collect();
    let catalog = format!("/OCProperties << /OCGs [{}] /D << /OFF [{}] >> >> ", refs.join(" "), off.join(" "));
    let page = PdfPage { resources: format!("/Properties << {props}>>"), ..PdfPage::new(100.0, 100.0, &content) };
    let objs: Vec<&str> = objs.iter().map(String::as_str).collect();
    let d = import(&pdf_with_catalog(&[page], &objs, &catalog, None)).unwrap();
    assert_eq!(d.layers.len(), N);
    assert!(d.layers.iter().enumerate().all(|(i, l)| l.visible == (i % 2 == 1) && l.children().is_some_and(|c| c.len() == 1)));
}

/// Import `bytes` with the limit on groups that get a layer of their own lowered to `n`.
fn import_with_max_groups(bytes: &[u8], n: usize) -> ImportReport {
    let old = crate::import_scan::TEST_MAX_GROUPS.replace(n);
    // (On this thread: the limit is this thread's.)
    let r = crate::import::read(bytes, &ImportOptions::default());
    crate::import_scan::TEST_MAX_GROUPS.set(old);
    r.unwrap()
}

/// Whether the art of `d` in `color` shows, and whether it prints.
fn shows_and_prints(d: &Document, color: Color) -> (bool, bool) {
    let mut shown = vec![];
    colors_where(&d.layers, |n| n.visible, true, &mut shown);
    let of = |art: &[(Color, bool)]| art.iter().find(|(c, _)| *c == color).unwrap().1;
    (of(&shown), of(&colors_by_print(d)))
}

/// Art shows and prints as its group does when a membership dictionary before it takes the last layers that
/// groups get of their own.
#[test]
fn art_of_groups_past_the_limit_shows_and_prints_as_its_group_does() {
    let state_off = |category: &str| ocg("Late", &format!("/Usage << /{category} << /{category}State /OFF >> >>"));
    let (plain, unprinted, unseen) = (ocg("Late", ""), state_off("Print"), state_off("View"));
    let object = |n: usize| format!("{} 0 R", first_extra(1) + n);
    let catalog = format!("/OCProperties << /OCGs [{}] /D << >> >> ", object(0));
    let members = |ids: &[usize]| format!("<< /Type /OCMD /OCGs [{}] >>", ids.iter().map(|&n| object(n)).collect::<Vec<_>>().join(" "));
    let form = stream(&format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /OC {}", object(4)), "0 0 1 rg 40 40 20 20 re f");
    let [red, green, blue] = [Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 1.0, 0.0), Color::rgb(0.0, 0.0, 1.0)];
    let tagged = |name: &str| format!("/OC /{name} BDC 0 0 1 rg 40 40 20 20 re f EMC");
    for (case, draw, late, expected) in [
        ("a group that doesn't print", tagged("Late"), [&unprinted, &plain], (true, false)),
        ("a hidden group", tagged("Late"), [&unseen, &plain], (false, false)),
        ("a group that shows and prints", tagged("Late"), [&plain, &plain], (true, true)),
        ("two groups that don't print", tagged("Both"), [&unprinted, &unprinted], (true, false)),
        ("two groups of which one prints", tagged("Both"), [&unprinted, &plain], (true, true)),
        ("a form of a group that doesn't print", "/Form Do".into(), [&unprinted, &plain], (true, false)),
    ] {
        let page = PdfPage {
            resources: format!("/Properties << /All {} /Late {} /Both {} >> /XObject << /Form {} >>", object(3), object(4), object(6), object(7)),
            ..PdfPage::new(100.0, 100.0, &format!("/OC /All BDC 1 0 0 rg 10 10 20 20 re f EMC {draw} 0 1 0 rg 70 70 20 20 re f"))
        };
        let objs = [&ocg("A", ""), &ocg("B", ""), &ocg("C", ""), &members(&[0, 1, 2]), late[0], late[1], &members(&[4, 5]), &form];
        let bytes = pdf_with_catalog(&[page], &objs.map(String::as_str), &catalog, None);
        let d = import_with_max_groups(&bytes, 3).document;
        assert_eq!([red, green, blue].map(|c| shows_and_prints(&d, c)), [(true, true), (true, true), expected], "{case}");
        let withheld = d.layers.iter().filter(|l| !l.visible || !printable(l)).count();
        assert_eq!(withheld, usize::from(expected != (true, true)), "{case}: groups past the limit share a layer");
    }
}

/// Hidden art in a hidden group past the limit opens on a hidden layer, so the hidden layers of the file can
/// be read with their art.
#[test]
fn hidden_art_of_a_hidden_group_past_the_limit_opens_on_a_hidden_layer() {
    let object = |n: usize| format!("{} 0 R", first_extra(1) + n);
    let catalog = format!("/OCProperties << /OCGs [{0}] /D << /OFF [{0}] >> >> ", object(0));
    let form = stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /Properties << /Late {} >> >>", object(1)),
        "/OC /Late BDC 0 0 1 rg 40 40 20 20 re f EMC",
    );
    let page = PdfPage {
        resources: format!("/Properties << /Off {} >> /XObject << /Form {} >>", object(0), object(2)),
        ..PdfPage::new(100.0, 100.0, "1 0 0 rg 10 10 20 20 re f /OC /Off BDC /Form Do EMC")
    };
    let objs = [&ocg("Off", ""), &ocg("Late", "/Usage << /View << /ViewState /OFF >> >>"), &form];
    let report = import_with_max_groups(&pdf_with_catalog(&[page], &objs.map(String::as_str), &catalog, None), 1);
    let [red, blue] = [Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0)];
    assert_eq!([red, blue].map(|c| shows_and_prints(&report.document, c)), [(true, true), (false, false)]);
    assert!(!report.warnings.iter().any(|w| w.contains("hidden layers")), "{:?}", report.warnings);
}

/// The layer that groups past the limit share is in no other layer, also when the layer order lists one of
/// them under a group with a layer of its own.
#[test]
fn the_shared_layer_of_groups_past_the_limit_is_a_top_level_layer() {
    let unprinted = ocg("Late", "/Usage << /Print << /PrintState /OFF >> >>");
    let bytes = three_groups([&ocg("Own", ""), &unprinted, &unprinted], &[], "/Order [{0} [{1}] {2}]");
    let d = import_with_max_groups(&bytes, 1).document;
    assert_eq!(names(&d), ["Own", "Layer 2"]);
    assert_eq!(d.layers.iter().map(|l| (colors(l).len(), printable(l))).collect::<Vec<_>>(), [(1, true), (2, false)]);
}

/// Art in a visibility expression does not print where a member of it does not, with a member past the limit
/// that shows and prints.
#[test]
fn an_expression_with_a_group_past_the_limit_prints_as_its_members_do() {
    let object = |n: usize| format!("{} 0 R", first_extra(1) + n);
    let unprinted = ocg("Unprinted", "/Usage << /Print << /PrintState /OFF >> >>");
    let all = format!("<< /Type /OCMD /VE [/And {} {}] >>", object(1), object(2));
    let objs = [&ocg("First", ""), &ocg("Late", ""), &unprinted, &all];
    let catalog = format!("/OCProperties << /OCGs [{} {} {}] /D << >> >> ", object(0), object(1), object(2));
    let page = PdfPage {
        resources: format!("/Properties << /All {} >>", object(3)),
        ..PdfPage::new(100.0, 100.0, "1 0 0 rg 10 10 20 20 re f /OC /All BDC 0 0 1 rg 40 40 20 20 re f EMC")
    };
    let d = import_with_max_groups(&pdf_with_catalog(&[page], &objs.map(String::as_str), &catalog, None), 1).document;
    let [red, blue] = [Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0)];
    assert_eq!([red, blue].map(|c| shows_and_prints(&d, c)), [(true, true), (true, false)]);
}

/// A group past the limit is hidden when the file's configuration turns it off: by the state that all groups
/// begin with, in a list that is longer than the limit, or alone. Its art is still there.
#[test]
fn a_group_past_the_limit_has_the_state_that_the_configuration_gives_it() {
    const GROUPS: usize = 10_002;
    let refs: Vec<String> = (0..GROUPS).map(|i| format!("{} 0 R", first_extra(1) + i)).collect();
    let (first, others) = refs.split_first().unwrap();
    let last = others.last().unwrap();
    let group = ocg("Group", "");
    for (case, states) in [
        ("all off but the first", format!("/BaseState /OFF /ON [{first}]")),
        ("a list of all but the first", format!("/OFF [{}]", others.join(" "))),
        ("the last one off", format!("/OFF [{last}]")),
    ] {
        let catalog = format!("/OCProperties << /OCGs [{}] /D << {states} >> >> ", refs.join(" "));
        let page = PdfPage {
            resources: format!("/Properties << /First {first} /Last {last} >>"),
            ..PdfPage::new(100.0, 100.0, "/OC /First BDC 1 0 0 rg 10 10 20 20 re f EMC /OC /Last BDC 0 0 1 rg 40 40 20 20 re f EMC")
        };
        let d = import(&pdf_with_catalog(&[page], &vec![group.as_str(); GROUPS], &catalog, None)).unwrap();
        let [red, blue] = [Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0)];
        assert_eq!([red, blue].map(|c| shows_and_prints(&d, c)), [(true, true), (false, false)], "{case}");
    }
}

/// The members of a membership dictionary are looked up once, however often its art is tagged.
#[test]
fn a_membership_dictionary_used_again_looks_up_only_its_first_member() {
    const MEMBERS: usize = 1000;
    let refs: Vec<String> = (0..MEMBERS).map(|i| format!("{} 0 R", first_extra(1) + i)).collect();
    let all = format!("<< /Type /OCMD /OCGs [{}] >>", refs.join(" "));
    let group = ocg("Group", "");
    let objs: Vec<&str> = std::iter::repeat_n(group.as_str(), MEMBERS).chain([all.as_str()]).collect();
    let catalog = format!("/OCProperties << /OCGs [{}] /D << >> >> ", refs[0]);
    let lookups = |uses: usize| {
        let page = PdfPage {
            resources: format!("/Properties << /All {} 0 R >>", first_extra(1) + MEMBERS),
            ..PdfPage::new(100.0, 100.0, &"/OC /All BDC 1 0 0 rg 10 10 20 20 re f EMC ".repeat(uses))
        };
        crate::import_scan::TEST_MEMBER_LOOKUPS.set(0);
        // (On this thread: the count is this thread's.)
        let report = crate::import::read(&pdf_with_catalog(&[page], &objs, &catalog, None), &ImportOptions::default()).unwrap();
        assert_eq!(colors(&report.document.layers[0]).len(), uses);
        crate::import_scan::TEST_MEMBER_LOOKUPS.get()
    };
    let (one, many) = (lookups(1), lookups(50));
    assert!(one >= MEMBERS && many < 2 * one, "{one} for one use, {many} for 50");
}

/// Import `bytes` with the scan's operator limit for a small page lowered to `n`.
fn import_with_max_ops(bytes: &[u8], n: usize) -> Result<ImportReport, PdfError> {
    let old = crate::import_scan::TEST_MAX_OPS.replace(n);
    // (On this thread: the limit is this thread's.)
    let r = crate::import::read(bytes, &ImportOptions::default());
    crate::import_scan::TEST_MAX_OPS.set(old);
    r
}

/// A page whose "Shapes" draws `filler` before its square, then "Hidden" (not printed) its own,
/// then a square outside the groups. `/X0` is a form of 100 operators that draw nothing.
fn filled_page(config: &str, filler: &str) -> Vec<u8> {
    let (objs, catalog, ids) = groups(1, config);
    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100]", &"q Q ".repeat(50));
    let page = PdfPage {
        resources: format!("/Properties << /MC0 {} 0 R /MC1 {} 0 R >> /XObject << /X0 {} 0 R >>", ids[0], ids[1], ids[1] + 1),
        ..PdfPage::new(
            100.0,
            100.0,
            &format!("/OC /MC0 BDC {filler} 1 0 0 rg 10 10 30 30 re f EMC /OC /MC1 BDC 0 0 1 rg 50 50 30 30 re f EMC 0 1 0 rg 0 0 5 5 re f"),
        )
    };
    pdf_with_catalog(&[page], &[&objs[0], &objs[1], &form], &catalog, None)
}

/// With a hidden layer (which a first walk of the page looks for) and without one.
const LAYER_CONFIGS: [&str; 2] = ["/OFF [{B}]", ""];

#[test]
fn art_past_the_scan_limit_is_rejected() {
    for config in LAYER_CONFIGS {
        // A small file drawing far more operators than it has bytes.
        let bytes = filled_page(config, &"/X0 Do ".repeat(200));
        assert!(bytes.len() < 200 * 100, "{} bytes", bytes.len());
        // Within the limit, every group is told apart.
        assert_eq!(names(&import(&bytes).unwrap()), ["Shapes", "Hidden", "Page 1"], "{config}");
        // The page has fewer bytes than the limit, so they don't raise it.
        assert!(bytes.len() < 10_000, "{} bytes", bytes.len());
        let error = import_with_max_ops(&bytes, 10_000).unwrap_err().to_string();
        assert!(error.contains("a page draws with more than 10000 operators"), "{config}: {error}");
        assert!(error.contains("no document was imported"), "{config}: {error}");
    }
}

/// A page with more operators than the limit opens when its content is large enough to have them
/// all written out. The operators of its forms keep the limit.
#[cfg(target_pointer_width = "64")]
#[test]
fn the_scan_limit_follows_the_length_of_a_large_page_for_its_own_operators() {
    let filler = "q Q ".repeat(500);
    for config in LAYER_CONFIGS {
        let report = import_with_max_ops(&filled_page(config, &filler), 60).unwrap();
        assert_eq!(names(&report.document), ["Shapes", "Hidden", "Page 1"], "{config}");
        assert_eq!(colors(&report.document.layers[0]), [Color::rgb(1.0, 0.0, 0.0)], "{config}");
        // The form has 100 operators: drawn once it is within the limit, drawn twice it isn't.
        assert!(import_with_max_ops(&filled_page(config, &format!("{filler}/X0 Do")), 150).is_ok(), "{config}");
        let error = import_with_max_ops(&filled_page(config, &format!("{filler}/X0 Do /X0 Do")), 150).unwrap_err().to_string();
        assert!(error.contains("the forms a page draws have more than 150 operators"), "{config}: {error}");
    }
}

/// Art reaching past the page keeps a clip to it in a plain PDF (as viewers show it), but not in
/// a PDF-compatible `.ai`, whose art crossing the artboard edge opens whole and editable (#646).
#[test]
fn art_past_the_page_is_clipped_in_a_pdf_but_not_in_an_ai_file() {
    for ai in [false, true] {
        let page = PdfPage {
            entries: if ai { "/PieceInfo << /Illustrator << /Private << /AIPrivateData1 7 /NumBlock 1 >> >> >>".into() } else { String::new() },
            ..PdfPage::new(100.0, 100.0, "0 0 100 100 re W n 1 0 0 rg 50 50 200 200 re f")
        };
        let r = import_with_report(&pdf_with_catalog(&[page], &[], "", None), &ImportOptions::default()).unwrap();
        let mut clips = 0;
        r.document.walk(|n| clips += usize::from(matches!(n.kind, NodeKind::Group { clip: true, .. })));
        let past = r.warnings.iter().any(|w| w == crate::import::PAST_PAGE_NOTE);
        assert_eq!((clips, past), if ai { (0, false) } else { (1, true) }, "ai: {ai}: {:?}", r.warnings);
        let art = r.document.art_bounds().unwrap();
        assert_eq!(art.x1 > 100.5, ai, "ai: {ai}: {art:?}");
    }
}

/// The page entries of a PDF-compatible `.ai`.
const AI: &str = "/PieceInfo << /Illustrator << /Private << /AIPrivateData1 7 /NumBlock 1 >> >> >>";

/// A 100 × 100 pt page of a `.ai` drawing `content`.
fn ai_page(content: &str) -> PdfPage {
    PdfPage { entries: AI.into(), ..PdfPage::new(100.0, 100.0, content) }
}

/// #951: a blank page of a `.ai` adds no layer to those of the file, whether they show or not. A `.ai` whose
/// pages are all blank or that opens without its layers, and a plain PDF, have a layer for each blank page.
#[test]
fn a_blank_page_of_an_ai_file_adds_no_layer() {
    for (config, visible) in [("", true), ("/OFF [{A}]", false)] {
        let (objs, catalog, [shapes, _]) = groups(3, config);
        let art = |page: PdfPage| PdfPage { resources: format!("/Properties << /MC0 {shapes} 0 R >>"), ..page };
        let content = "/OC /MC0 BDC 1 0 0 rg 10 10 30 30 re f EMC";
        let open = |pages: &[PdfPage]| import(&pdf_with_catalog(pages, &[&objs[0], &objs[1]], &catalog, None)).unwrap();

        let ai = open(&[art(ai_page(content)), ai_page(""), art(ai_page(content))]);
        assert_eq!((names(&ai), ai.artboards.len()), (vec!["Shapes".to_string()], 3), "{config}");
        assert_eq!((ai.layers[0].visible, colors(&ai.layers[0]).len()), (visible, 2), "{config}");

        let pages = ["Page 1", "Page 2", "Page 3"];
        assert_eq!(names(&open(&[ai_page(""), ai_page(""), ai_page("")])), pages);
        let bytes = pdf_with_catalog(&[art(ai_page(content)), ai_page(""), ai_page("")], &[&objs[0], &objs[1]], &catalog, None);
        let without_layers = ImportOptions { layers: false, ..Default::default() };
        assert_eq!(names(&import_with_report(&bytes, &without_layers).unwrap().document), pages, "{config}");
        let plain = |content: &str| PdfPage::new(100.0, 100.0, content);
        assert_eq!(names(&open(&[art(plain(content)), plain(""), art(plain(content))])), ["Shapes", "Page 2"], "{config}");
    }
}

/// `pages` opened with their trim boxes as the artboards, `extra` objects and `catalog` entries.
fn open_trimmed(pages: &[PdfPage], extra: &[&str], catalog: &str) -> Document {
    let options = ImportOptions { crop: CropTo::Trim, ..Default::default() };
    import_with_report(&pdf_with_catalog(pages, extra, catalog, None), &options).unwrap().document
}

/// Each clip group under `n`: the size of its clip, and how many objects it clips.
fn clip_groups(n: &Node) -> Vec<((f64, f64), usize)> {
    let mut found = vec![];
    if let NodeKind::Group { children, clip: true } = &n.kind {
        let b = children[0].geometric_bounds().unwrap();
        found.push(((b.width().round(), b.height().round()), children.len() - 1));
    }
    found.extend(n.children().into_iter().flatten().flat_map(|c| clip_groups(c)));
    found
}

fn document_clips(d: &Document) -> Vec<((f64, f64), usize)> {
    d.layers.iter().flat_map(|l| clip_groups(l)).collect()
}

/// A clipping path larger than the artboard still cuts the art reaching past it, in a form or on
/// the page itself, and leaves the art drawn after it alone (#14127). A plain PDF clips to its page.
#[test]
fn an_ai_file_keeps_a_clip_larger_than_its_artboard() {
    let art = "q -5 -5 110 110 re W n 1 0 0 rg -40 -40 180 180 re f Q";
    let after = "0 0 1 rg 125 45 10 10 re f";
    let form = stream("/Type /XObject /Subtype /Form /BBox [-50 -50 150 150]", art);
    let resources = format!("/XObject << /Bg {} 0 R >>", first_extra(1));
    for content in [format!("q /Bg Do Q {after}"), format!("{art} {after}")] {
        let page = PdfPage { resources: resources.clone(), ..ai_page(&content) };
        let d = open_trimmed(std::slice::from_ref(&page), &[&form], "");
        assert_eq!(document_clips(&d), [((110.0, 110.0), 1)], "{content}");
        assert_eq!(d.art_bounds().unwrap().x1.round(), 135.0, "the square past the clip shows: {content}");

        let plain = open_trimmed(&[PdfPage { entries: String::new(), ..page }], &[&form], "");
        let mut sizes: Vec<_> = document_clips(&plain).into_iter().map(|(size, _)| size).collect();
        sizes.dedup();
        assert_eq!(sizes, [(100.0, 100.0)], "clipped to the page alone: {content}");
    }
}

/// The clip a `.ai` page states for itself, to any of its boxes, isn't art, also when it is rounded
/// up: what reaches past it opens unclipped, and what it splits in the file stays one object.
#[test]
fn an_ai_pages_clip_to_one_of_its_boxes_makes_no_clip_group() {
    let content = |clip: &str| format!("q {clip} re W n 1 0 0 rg 20 20 150 30 re f Q q {clip} re W n 0 0 1 RG 20 20 150 30 re S Q");
    let open = |clip: &str| {
        let page = PdfPage { bleed: Some([10.0, 10.0, 90.0, 90.0]), trim: Some([15.0, 15.0, 85.0, 85.0]), ..ai_page(&content(clip)) };
        open_trimmed(&[page], &[], "")
    };
    for clip in ["0 0 100 100", "10 10 80 80", "15 15 70 70", "0 0 100.7 100.7"] {
        let d = open(clip);
        assert_eq!(document_clips(&d), [], "{clip}");
        let art = d.layers[0].children().unwrap();
        assert!(matches!(art.as_slice(), [one] if one.appearance.fill().is_some() && one.appearance.stroke().is_some()), "{clip}: {art:?}");
    }
    assert_eq!(document_clips(&open("5 5 90 90")).len(), 2, "a clip between the boxes is art's");
}

/// A larger clip is told from the page's boxes where the page shows them: turned, and scaled by
/// its unit.
#[test]
fn an_ai_files_larger_clip_is_kept_on_a_turned_and_scaled_page() {
    let open = |clip: &str| {
        let page = PdfPage {
            media: [0.0, 0.0, 100.0, 60.0],
            rotate: 90,
            entries: format!("{AI} /UserUnit 2"),
            ..PdfPage::new(100.0, 60.0, &format!("q {clip} re W n 1 0 0 rg -40 -40 180 140 re f Q"))
        };
        open_trimmed(&[page], &[], "")
    };
    assert_eq!(document_clips(&open("-5 -5 110 70")), [((140.0, 220.0), 1)]);
    assert_eq!(document_clips(&open("0 0 100 60")), []);
}

/// Each artboard of a `.ai` keeps its own larger clip.
#[test]
fn each_artboard_of_an_ai_file_keeps_its_larger_clip() {
    let page = ai_page("q -5 -5 110 110 re W n 1 0 0 rg -40 -40 180 180 re f Q");
    let d = open_trimmed(&[page.clone(), page], &[], "");
    assert_eq!(document_clips(&d), [((110.0, 110.0), 1); 2]);
}

/// A larger clip that cuts none of its art makes no group: the box of a form, whether it reaches
/// a little past the artboard or over all the file can draw.
#[test]
fn a_clip_of_an_ai_file_round_all_of_its_art_makes_no_group() {
    for bbox in ["-50 -50 150 150", "-32767 -32767 32767 32767"] {
        let form = stream(&format!("/Type /XObject /Subtype /Form /BBox [{bbox}]"), "1 0 0 rg 20 20 100 30 re f");
        let page = PdfPage { resources: format!("/XObject << /Bg {} 0 R >>", first_extra(1)), ..ai_page("/Bg Do") };
        let d = open_trimmed(&[page], &[&form], "");
        assert_eq!(document_clips(&d), [], "{bbox}");
        assert_eq!(d.art_bounds().unwrap().x1.round(), 120.0, "{bbox}");
    }
}

/// A page's art box is the extent of its art: a clip of that size is still art's.
#[test]
fn an_ai_files_clip_the_size_of_its_art_box_is_kept() {
    let page = PdfPage {
        media: [-10.0, -10.0, 110.0, 110.0],
        trim: Some([0.0, 0.0, 100.0, 100.0]),
        art: Some([-5.0, -5.0, 105.0, 105.0]),
        ..ai_page("q -5 -5 110 110 re W n 1 0 0 rg -40 -40 180 180 re f Q")
    };
    assert_eq!(document_clips(&open_trimmed(&[page], &[], "")), [((110.0, 110.0), 1)]);
}

/// Two artboards draw one clip round both and all of its art: art the clip cuts opens once, on the
/// artboard it lies on, and its clip reaches no farther than it, which leaves the artboards where
/// they are.
#[test]
fn a_clip_round_two_artboards_of_an_ai_file_brings_each_object_in_once() {
    let art = "q -5 -5 310 110 re W n 1 0 0 rg -40 20 60 30 re f 220 20 30 30 re f Q";
    let d = open_trimmed(&[ai_page(art), ai_page(&format!("1 0 0 1 -200 0 cm {art}"))], &[], "");
    let mut drawn = 0;
    d.walk(|n| drawn += usize::from(matches!(n.kind, NodeKind::Path { clipping: false, .. })));
    assert_eq!((drawn, document_clips(&d)), (2, vec![((25.0, 30.0), 1)]));
    let gap = d.artboards[1].rect.x0 - d.artboards[0].rect.x1;
    assert!(gap < 100.0, "{gap}");
    // So does art in two clips to one open path.
    let open = "-5 -5 m 305 -5 l 305 105 l -5 105 l W n";
    let art = format!("q {open} {open} {art} Q");
    let d = open_trimmed(&[ai_page(&art), ai_page(&format!("1 0 0 1 -200 0 cm {art}"))], &[], "");
    let mut drawn = 0;
    d.walk(|n| drawn += usize::from(matches!(n.kind, NodeKind::Path { clipping: false, .. })));
    assert_eq!((drawn, document_clips(&d)), (2, vec![((25.0, 30.0), 1)]));
}

/// Two clips to one open path round the page hold an unpainted path only when nothing is drawn in
/// them: text after the inner clip, before the outer one ends, is art of the outer one.
#[test]
fn text_after_the_inner_of_two_open_clips_to_the_page_leaves_no_unpainted_path() {
    let resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";
    let open = "0 0 m 100 0 l 100 100 l 0 100 l W n";
    let unpainted = |drawn: &str| {
        let page = PdfPage { resources: resources.into(), ..ai_page(&format!("q {open} q {open} Q {drawn} Q 1 0 0 rg 20 20 10 10 re f")) };
        let d = open_trimmed(&[page], &[], "");
        let mut found = 0;
        d.walk(|n| found += usize::from(matches!(n.kind, NodeKind::Path { clipping: false, .. }) && n.appearance.items.is_empty()));
        found
    };
    assert_eq!(unpainted(""), 1, "nothing drawn in the clips");
    assert_eq!(unpainted("BT /F1 10 Tf 10 50 Td (Hi) Tj ET"), 0, "text drawn between the ends of the clips");
}

/// A shape past the artboard filled with a gradient keeps its size on each of several artboards:
/// only `sh`, which fills what the clip leaves, is cut to the artboard.
#[test]
fn a_gradient_filled_shape_past_an_ai_files_artboard_keeps_its_size() {
    let resources = "/Pattern << /P0 << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] \
         /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >> >>";
    // On its own, and in a clip of its own size.
    for content in ["/Pattern cs /P0 scn 20 20 110 30 re f", "q -5 -5 110 110 re W n /Pattern cs /P0 scn -5 -5 110 110 re f Q"] {
        let page = PdfPage { resources: resources.into(), ..ai_page(content) };
        let mut widths = vec![];
        open_trimmed(&[page.clone(), page], &[], "").walk(|n| {
            if matches!(n.kind, NodeKind::Path { .. }) {
                assert!(n.appearance.has_drawn_fill(), "{content}: the gradient fills the shape");
                widths.push(n.geometric_bounds().unwrap().width().round());
            }
        });
        assert_eq!(widths, [110.0, 110.0], "{content}");
    }
}

/// Type whose stroke alone reaches an artboard belongs to it: it stays in the clip group, whose
/// clip leaves the stroke whole there.
#[test]
fn type_with_only_its_stroke_on_an_ai_files_artboard_stays_in_the_clip() {
    let resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";
    let art = "q -5 -5 310 110 re W n BT /F1 20 Tf 2 Tr 60 w 1 0 0 RG -20 40 Td (I) Tj ET Q";
    let page = |content: &str| PdfPage { resources: resources.into(), ..ai_page(content) };
    let d = open_trimmed(&[page(art), page("20 20 10 10 re f")], &[], "");
    let clips = document_clips(&d);
    let [((width, _), _)] = clips.as_slice() else { panic!("one clip group: {clips:?}") };
    assert!(*width > 5.0, "the clip takes in the stroke on the artboard: {clips:?}");

    // Glyphs within the clip, and a stroke past it. The square after it: a page of type alone reads
    // as the notice of a file saved without a PDF.
    let cut = "q -5 -5 110 110 re W n BT /F1 20 Tf 2 Tr 60 w 1 0 0 RG 85 40 Td (I) Tj ET Q 20 20 10 10 re f";
    assert_eq!(document_clips(&open_trimmed(&[page(cut)], &[], "")).len(), 1, "the clip cuts the stroke");

    let skewed = "q -5 -5 310 110 re W n BT /F1 20 Tf 1 Tr 60 w 1 0 0 RG 0.4 1 -0.6 0.5 -30 40 Tm (I) Tj ET Q";
    let d = open_trimmed(&[page(skewed), page("20 20 10 10 re f")], &[], "");
    let clips = document_clips(&d);
    let [((width, _), _)] = clips.as_slice() else { panic!("the partial round stroke needs a page clip: {clips:?}") };
    assert!(*width > 1.0, "the clip keeps the round stroke");
}

/// The elements of a knockout group stay its elements when a larger clip cuts them.
#[test]
fn a_knockout_group_cut_by_a_larger_clip_of_an_ai_file_keeps_its_elements() {
    let art = "1 0 0 rg -40 20 100 30 re f 0 0 1 rg 50 20 100 30 re f";
    // Cut by the form's own box, and by a clip inside it.
    for (bbox, content) in [("-5 -5 105 105", art.to_string()), ("-50 -50 150 150", format!("q -5 -5 110 110 re W n {art} Q"))] {
        let form = stream(&format!("/Type /XObject /Subtype /Form /BBox [{bbox}] /Group << /S /Transparency /I true /K true >>"), &content);
        let page = PdfPage { resources: format!("/XObject << /G {} 0 R >>", first_extra(1)), ..ai_page("/G Do") };
        let d = open_trimmed(&[page], &[&form], "");
        let mut elements = vec![];
        d.walk(|n| {
            if n.knockout == vectorcraft_doc::Knockout::On {
                elements.push(n.children().unwrap().len());
            }
        });
        assert_eq!(elements, [2], "{bbox}");
        assert_eq!(document_clips(&d), [((110.0, 110.0), 1); 2], "{bbox}");
    }
}

/// A soft mask of one alpha is opacity, also when its form's box is larger than the artboard and
/// cuts the rectangle it fills.
#[test]
fn a_constant_mask_with_a_larger_box_in_an_ai_file_is_opacity() {
    let mask = stream(
        "/Type /XObject /Subtype /Form /BBox [-5 -5 105 105] /Group << /S /Transparency /CS /DeviceGray >> /Resources << /ExtGState << /H << /ca 0.5 >> >> >>",
        "/H gs -40 -40 180 180 re f",
    );
    let resources = format!("/ExtGState << /M << /SMask << /S /Alpha /G {} 0 R >> >> >>", first_extra(1));
    let page = PdfPage { resources, ..ai_page("/M gs 1 0 0 rg 20 20 30 30 re f") };
    let d = open_trimmed(&[page], &[&mask], "");
    let art = d.layers[0].children().unwrap();
    assert!(matches!(art.as_slice(), [one] if one.extras().mask.is_none() && (one.opacity - 0.5).abs() < 0.01), "{art:?}");
}

/// A rectangle filled with a gradient in a soft mask keeps its size far past the artboard: only an
/// `sh` with no clip stops there.
#[test]
fn a_wide_gradient_rectangle_in_a_mask_of_an_ai_file_keeps_its_size() {
    let mask = stream(
        "/Type /XObject /Subtype /Form /BBox [-9000 -9000 9000 9000] /Group << /S /Transparency /CS /DeviceGray >> \
         /Resources << /Pattern << /P0 << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 100 0] \
         /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >> >> >>",
        "/Pattern cs /P0 scn -5000 40 10100 20 re f",
    );
    let resources = format!("/ExtGState << /M << /SMask << /S /Luminosity /G {} 0 R >> >> >>", first_extra(1));
    let page = PdfPage { resources, ..ai_page("/M gs 1 0 0 rg 20 20 60 60 re f") };
    let mut filled = vec![];
    open_trimmed(&[page], &[&mask], "").walk(|n| {
        if let Some(mask) = &n.extras().mask {
            mask.art.walk(&mut |m| {
                if matches!(m.kind, NodeKind::Path { clipping: false, .. })
                    && m.appearance.fill().is_some_and(|f| matches!(f.paint, vectorcraft_color::Paint::Gradient(_)))
                {
                    let b = m.geometric_bounds().unwrap();
                    filled.push([b.x0, b.y0, b.x1, b.y1].map(f64::round));
                }
            });
        }
    });
    assert_eq!(filled, [[-5000.0, 40.0, 5100.0, 60.0]]);
}

/// A line of type is cut by where the file draws its glyphs, which are wider here than its own
/// bounds estimate. The lines next to it, which can be one paragraph with it, stay with it.
#[test]
fn type_reaching_past_a_larger_clip_of_an_ai_file_is_clipped() {
    let long = "W".repeat(20);
    // The square after it: a page of type alone reads as the notice of a file saved without a PDF.
    let content = format!("q -5 -5 150 110 re W n BT /F1 10 Tf 0 80 Td (Up) Tj 0 -30 Td ({long}) Tj 0 -30 Td (Down) Tj ET Q 60 5 5 5 re f");
    let resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";
    let d = open_trimmed(&[PdfPage { resources: resources.into(), ..ai_page(&content) }], &[], "");
    assert_eq!(document_clips(&d).iter().map(|(size, _)| *size).collect::<Vec<_>>(), [(150.0, 110.0)]);
    let mut kept = String::new();
    d.layers[0].children().unwrap()[0].walk(&mut |n| {
        if let NodeKind::Text(t) = &n.kind {
            kept += &t.plain_text();
        }
    });
    assert!(["Up", &long, "Down"].iter().all(|line| kept.contains(line)), "{kept}");

    // Also in a group with other art.
    let group = stream(
        "/Type /XObject /Subtype /Form /BBox [-500 -500 500 500] /Group << /S /Transparency >>",
        &format!("0 0 5 5 re f BT /F1 10 Tf 0 50 Td ({long}) Tj ET"),
    );
    let form = first_extra(1);
    let page = PdfPage {
        resources: format!("{resources} /ExtGState << /H << /ca 0.5 >> >> /XObject << /X0 {form} 0 R >>"),
        ..ai_page("q -5 -5 150 110 re W n /H gs /X0 Do Q")
    };
    let grouped = document_clips(&open_trimmed(&[page], &[&group], ""));
    assert_eq!(grouped, [((150.0, 110.0), 1)]);
}

/// The box of a form this app wrote for a layer makes no clip group. The box of another form in optional
/// content does, and so does a clip put before the layer's form.
#[test]
fn only_the_box_of_a_layers_own_form_is_passed_over() {
    let clips = |entry: &str, content: &str| {
        let (group, form) = (first_extra(1), first_extra(1) + 1);
        let dict = format!("/Type /XObject /Subtype /Form /BBox [20 10 40 40]{entry}");
        // Red reaches past both sides of the box, inside the page.
        let form_stream = stream(&dict, "1 0 0 rg 5 10 60 30 re f 0 0 1 rg 25 15 10 10 re f");
        let page = PdfPage {
            resources: format!(
                "/Properties << /MC0 {group} 0 R >> /XObject << /X0 {form} 0 R >> \
                 /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>"
            ),
            ..PdfPage::new(100.0, 100.0, content)
        };
        let catalog = format!("/OCProperties << /OCGs [{group} 0 R] /D << /Order [{group} 0 R] >> >>");
        let bytes = pdf_with_catalog(&[page], &["<< /Type /OCG /Name (Art) >>", &form_stream], &catalog, None);
        document_clips(&import(&bytes).unwrap()).len()
    };
    let (plain, artifact) = ("/OC /MC0 BDC /X0 Do EMC", "/OC /MC0 BDC /Artifact BMC /X0 Do EMC EMC");
    assert_eq!(clips(" /VCLayer true", plain), 0);
    assert_eq!(clips(" /VCLayer true", artifact), 0);
    assert!(clips("", plain) > 0, "another form");
    assert!(clips(" /VCLayer true", "/OC /MC0 BDC q 0 0 30 100 re W n /X0 Do Q EMC") > 0, "a clip before the form");
    assert!(clips(" /VCLayer true", "q 0 0 30 100 re W /OC /MC0 BDC n /X0 Do EMC Q") > 0, "a clip that the layer's content ends");
    let glyph_clip = "/OC /MC0 BDC q BT /F1 44 Tf 7 Tr 9 10 Td (H) Tj ET /X0 Do Q EMC";
    let both = clips("", glyph_clip);
    assert!(both > 0, "the glyphs clip");
    assert_eq!(clips(" /VCLayer true", glyph_clip), both, "a glyph clip before the form");
}

/// Artboards on the bounds of the art stop where the art in a larger clip does.
#[test]
fn an_artboard_on_the_art_of_an_ai_file_is_no_larger_than_what_its_clip_shows() {
    let artboard = |content: &str| {
        // The content as a group too.
        let form = stream("/Type /XObject /Subtype /Form /BBox [-6000 -6000 6000 6000] /Group << /S /Transparency >>", content);
        let resources = format!("/ExtGState << /H << /ca 0.5 >> >> /XObject << /X0 {} 0 R >>", first_extra(1));
        let options = ImportOptions { crop: CropTo::Bounding, ..Default::default() };
        let [drawn, grouped] = [content, "/H gs /X0 Do"].map(|content| {
            let page = PdfPage { resources: resources.clone(), ..ai_page(content) };
            import_with_report(&pdf_with_catalog(&[page], &[&form], "", None), &options).unwrap().document.artboards[0].rect
        });
        assert_eq!(drawn, grouped, "{content}");
        drawn
    };
    let cut = artboard("q -5 -5 5000 5000 re W n 1 0 0 rg -40 -40 180 180 re f Q");
    assert_eq!((cut.width().round(), cut.height().round()), (145.0, 145.0));
    let hidden = artboard("q -5 -5 110 110 re W n 1 0 0 rg 500 20 50 30 re f Q 20 20 30 30 re f");
    assert_eq!((hidden.width().round(), hidden.height().round()), (30.0, 30.0), "art wholly past the clip");
}

/// A group the file draws opens whole on one of several artboards, also the art in it that a larger
/// clip cuts past the artboard.
#[test]
fn a_group_of_an_ai_file_keeps_what_a_larger_clip_cuts_past_its_artboard() {
    let form =
        stream("/Type /XObject /Subtype /Form /BBox [-50 -50 150 150] /Group << /S /Transparency >>", "1 0 0 rg 20 20 60 30 re f 110 20 60 30 re f");
    let resources = format!("/ExtGState << /H << /ca 0.5 >> >> /XObject << /X0 {} 0 R >>", first_extra(2));
    let page = PdfPage { resources, ..ai_page("/H gs /X0 Do") };
    let d = open_trimmed(&[page, ai_page("")], &[&form], "");
    let mut drawn = 0;
    d.walk(|n| drawn += usize::from(matches!(n.kind, NodeKind::Path { clipping: false, .. })));
    assert_eq!(drawn, 2);
}

/// The clip groups made for a larger clip count against the import's objects.
#[test]
fn clip_groups_of_an_ai_files_larger_clip_count_as_objects() {
    let page = ai_page("q -5 -5 110 110 re W n 1 0 0 rg -40 -40 180 180 re f Q");
    let bytes = pdf_with_catalog(&[page], &[], "", None);
    let left_out = |limit: usize| {
        let old = crate::import::TEST_MAX_OBJECTS.replace(limit);
        let r = crate::import::read(&bytes, &ImportOptions::default());
        crate::import::TEST_MAX_OBJECTS.set(old);
        let r = r.unwrap();
        let drawn = r.document.layers[0].children().map_or(0, |c| c.len());
        (drawn, r.warnings.iter().any(|w| w.contains("opened unclipped")))
    };
    assert_eq!((left_out(1), left_out(2)), ((1, true), (1, false)), "past the limit the art stays and its clip goes");
}

/// A larger clip round two layers and art outside them leaves each on its own layer, in a clip
/// group where the clip cuts it.
#[test]
fn a_larger_clip_of_an_ai_file_keeps_art_on_its_layers() {
    let (objs, catalog, ids) = groups(1, "");
    let page = PdfPage {
        resources: page(ids).resources,
        ..ai_page(
            "q -5 -5 110 110 re W n 0 1 0 rg 0 0 5 5 re f \
             /OC /MC0 BDC 1 0 0 rg 10 10 200 30 re f 20 20 200 30 re f EMC /OC /MC1 BDC 0 0 1 rg 50 50 30 30 re f EMC Q",
        )
    };
    let d = open_trimmed(&[page], &[&objs[0], &objs[1]], &catalog);
    let layer = |name: &str| d.layers.iter().find(|l| l.name.as_deref() == Some(name)).unwrap();
    assert_eq!(clip_groups(layer("Shapes")), [((110.0, 110.0), 2)]);
    assert_eq!((clip_groups(layer("Hidden")), colors(layer("Hidden"))), (vec![], vec![Color::rgb(0.0, 0.0, 1.0)]));
    assert_eq!((clip_groups(layer("Page 1")), colors(layer("Page 1"))), (vec![], vec![Color::rgb(0.0, 1.0, 0.0)]));
}

/// The first layer tagged in a larger clip is the first of the clip group round it too, also when
/// that tag draws nothing: art outside the layers stays with it, not on a hidden layer tagged later.
#[test]
fn a_layer_tagged_first_in_a_larger_clip_of_an_ai_file_takes_the_group_round_it() {
    let (objs, catalog, ids) = groups(1, "/OFF [{B}]");
    let page = PdfPage {
        resources: page(ids).resources,
        ..ai_page(
            "/OC /MC1 BDC 0 0 1 rg 50 50 30 30 re f EMC \
             q -20 0 60 100 re W n q -5 -5 110 110 re W n /OC /MC0 BDC EMC 1 0 0 rg 10 10 80 30 re f Q /OC /MC1 BDC EMC Q",
        )
    };
    let d = open_trimmed(&[page], &[&objs[0], &objs[1]], &catalog);
    let layer = |name: &str| d.layers.iter().find(|l| l.name.as_deref() == Some(name)).unwrap();
    assert!(!layer("Hidden").visible);
    assert_eq!((clip_groups(layer("Hidden")), colors(layer("Hidden"))), (vec![], vec![Color::rgb(0.0, 0.0, 1.0)]));
    assert_eq!(clip_groups(layer("Shapes")), [((60.0, 100.0), 1)]);
}

/// Art outside the layers in a clip that a hidden layer is tagged in first stays visible: directly
/// in the clip, and in a larger clip inside it.
#[test]
fn art_clipped_after_a_layer_left_off_in_an_ai_file_stays_visible() {
    let (objs, catalog, ids) = groups(1, "/OFF [{B}]");
    let art = "/OC /MC1 BDC 0 0 1 rg 50 50 30 30 re f EMC 1 0 0 rg 10 10 80 30 re f";
    for content in [art.to_string(), format!("q -5 -5 110 110 re W n {art} Q")] {
        let page = PdfPage { resources: page(ids).resources, ..ai_page(&format!("q -20 0 60 100 re W n {content} Q")) };
        let d = open_trimmed(&[page], &[&objs[0], &objs[1]], &catalog);
        let shown: Vec<_> = d.layers.iter().filter(|l| l.visible).flat_map(|l| clip_groups(l)).collect();
        assert_eq!(shown, [((60.0, 100.0), 1)], "{content}");
    }
}

/// A gradient drawn with `sh` in a `.ai` fills the clip it is drawn in, past the artboard too, and
/// the artboard when it has none.
#[test]
fn an_ai_files_sh_gradient_fills_its_clip_or_the_artboard() {
    let resources = "/Shading << /S0 << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Extend [true true] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >>";
    let open = |clip: &str| {
        let page = PdfPage { resources: resources.into(), ..ai_page(&format!("q {clip} /S0 sh Q")) };
        open_trimmed(&[page], &[], "")
    };
    // Sides the clip leaves open stop at the artboard's.
    let mut widest = 0.0f64;
    open("-20000 20 40000 30 re W n").walk(|n| {
        if matches!(n.kind, NodeKind::Path { clipping: false, .. }) {
            widest = widest.max(n.geometric_bounds().unwrap().width());
        }
    });
    assert_eq!(widest.round(), 100.0);
    let cases = [
        ("-5 -5 110 110 re W n", (110.0, 110.0)),
        ("60 20 80 30 re W n", (80.0, 30.0)),
        ("6000 20 1000 30 re W n", (1000.0, 30.0)),
        ("-5000 -5000 10100 10100 re W n", (10100.0, 10100.0)),
        // Past the artboard, and open on the far side.
        ("200 -20000 40000 40000 re W n", (100.0, 100.0)),
        ("", (100.0, 100.0)),
    ];
    for (clip, size) in cases {
        let d = open(clip);
        assert_eq!(document_clips(&d), [], "{clip}");
        let b = d.art_bounds().unwrap();
        assert_eq!((b.width().round(), b.height().round()), size, "{clip}");
    }

    // Drawn in a form alone, it fills the form's box, also when it stops at its ends. A box with no
    // extent of its own leaves it the artboard, also scaled down.
    let short = resources.replace("/Extend [true true]", "");
    for (bbox, draw, size) in [("-5 -5 105 105", "/X0 Do", 110.0), ("-32767 -32767 32767 32767", "0.4 0 0 0.4 0 0 cm /X0 Do", 100.0)] {
        let form = stream(&format!("/Type /XObject /Subtype /Form /BBox [{bbox}]"), "/S0 sh");
        let page = PdfPage { resources: format!("{short} /XObject << /X0 {} 0 R >>", first_extra(1)), ..ai_page(draw) };
        let mut sizes = vec![];
        open_trimmed(&[page], &[&form], "").walk(|n| {
            if matches!(n.kind, NodeKind::Path { clipping: false, .. }) {
                assert!(n.appearance.has_drawn_fill(), "{bbox}: the gradient fills the box");
                let b = n.geometric_bounds().unwrap();
                sizes.push((b.width().round(), b.height().round()));
            }
        });
        assert_eq!(sizes, [(size, size)], "{bbox}");
    }

    // Two artboards inside one clip each draw the gradient again: each takes its own part.
    // Also after a stroke of no path, which draws nothing.
    for before in ["", "S"] {
        let draw = format!("q -5 -5 310 110 re W n {before} /S0 sh Q");
        let pages = [draw.clone(), format!("1 0 0 1 -200 0 cm {draw}")].map(|c| PdfPage { resources: resources.into(), ..ai_page(&c) });
        let mut widths = vec![];
        open_trimmed(&pages, &[], "").walk(|n| {
            if matches!(n.kind, NodeKind::Path { .. }) {
                assert!(n.appearance.has_drawn_fill(), "{before:?}: the gradient fills the artboard's part");
                widths.push(n.geometric_bounds().unwrap().width().round());
            }
        });
        assert_eq!(widths, [100.0, 100.0], "{before:?}");
    }
}

/// The editor's private data of a `.ai` is its `AIPrivateData` streams, joined in order.
#[test]
fn an_ai_files_private_data_is_its_streams_joined() {
    let (a, b) = (first_extra(1), first_extra(1) + 1);
    let page = |ai: bool| PdfPage {
        entries: if ai {
            format!("/PieceInfo << /Illustrator << /Private << /AIPrivateData1 {a} 0 R /AIPrivateData2 {b} 0 R /NumBlock 2 >> >> >>")
        } else {
            String::new()
        },
        ..PdfPage::new(100.0, 100.0, "1 0 0 rg 10 10 30 30 re f")
    };
    let (one, two) = (stream("", "%AI24_ZStandard_Data first "), stream("", "second"));
    let ai = pdf_with_catalog(&[page(true)], &[&one, &two], "", None);
    assert_eq!(illustrator_data(&ai, None).unwrap(), b"%AI24_ZStandard_Data first second");
    // A PDF without them has none; neither has bytes that aren't a PDF.
    assert!(illustrator_data(&pdf_with_catalog(&[page(false)], &[&one, &two], "", None), None).is_none());
    assert!(illustrator_data(b"not a pdf", None).is_none());
    // Only a plain or a deflated stream is read: a chain of filters is refused, not run unbounded.
    let chained = stream("/Filter [/ASCIIHexDecode /ASCIIHexDecode]", "61>");
    assert!(illustrator_data(&pdf_with_catalog(&[page(true)], &[&chained, &two], "", None), None).is_none());
}

/// A PDF saved with the editing data has its streams under `AIPDFPrivateData` keys instead (#868);
/// a file with both kinds is read from its `AIPrivateData` streams.
#[test]
fn a_pdfs_private_data_is_its_pdf_streams_joined() {
    let (a, b, c) = (first_extra(1), first_extra(1) + 1, first_extra(1) + 2);
    let page = |keys: String| PdfPage {
        entries: format!("/PieceInfo << /Illustrator << /Private << {keys} /NumBlock 2 >> >> >>"),
        ..PdfPage::new(100.0, 100.0, "1 0 0 rg 10 10 30 30 re f")
    };
    let (one, two, other) = (stream("", "%AI24_ZStandard_Data first "), stream("", "second"), stream("", "%AI24_ZStandard_Data other"));
    let pdf = pdf_with_catalog(&[page(format!("/AIPDFPrivateData1 {a} 0 R /AIPDFPrivateData2 {b} 0 R"))], &[&one, &two], "", None);
    assert_eq!(illustrator_data(&pdf, None).unwrap(), b"%AI24_ZStandard_Data first second");
    let both = format!("/AIPDFPrivateData1 {a} 0 R /AIPDFPrivateData2 {b} 0 R /AIPrivateData1 {c} 0 R");
    assert_eq!(illustrator_data(&pdf_with_catalog(&[page(both)], &[&one, &two, &other], "", None), None).unwrap(), b"%AI24_ZStandard_Data other");
}

/// The private data of a file whose other objects the import refuses (#4366) is read without its
/// PDF part, and only then; a private data stream under a filter the reader doesn't know, or with
/// decode parameters, is read neither way.
#[test]
fn private_data_reads_without_a_pdf_part_that_cant_be_read() {
    let (a, b) = (first_extra(1), first_extra(1) + 1);
    let page = PdfPage {
        entries: format!("/PieceInfo << /Illustrator << /Private << /AIPrivateData1 {a} 0 R /AIPrivateData2 {b} 0 R /NumBlock 2 >> >> >>"),
        ..PdfPage::new(100.0, 100.0, "1 0 0 rg 10 10 30 30 re f")
    };
    let (one, two) = (stream("", "%AI24_ZStandard_Data first "), stream("", "second"));
    let refused = stream("/DecodeParms << /Predictor 12 /Columns 0 >>", "x");
    let pdf = pdf_with_catalog(std::slice::from_ref(&page), &[&one, &two, &refused], "", None);
    assert!(illustrator_data(&pdf, None).is_none());
    let read = illustrator_data_without_pdf_part(&pdf, None).unwrap();
    assert_eq!((read.data.as_slice(), read.user_unit, read.trim), (&b"%AI24_ZStandard_Data first second"[..], 1.0, (100.0, 100.0)));
    let whole = pdf_with_catalog(std::slice::from_ref(&page), &[&one, &two], "", None);
    assert_eq!(illustrator_data_without_pdf_part(&whole, None).map(|p| p.data), illustrator_data(&whole, None));
    // The trim box in points, as the page shows it.
    let large = PdfPage { entries: format!("{} /UserUnit 10 /TrimBox [10 10 60 30] /Rotate 90", page.entries), ..page.clone() };
    let read = illustrator_data_without_pdf_part(&pdf_with_catalog(&[large], &[&one, &two, &refused], "", None), None).unwrap();
    assert_eq!((read.user_unit, read.trim), (10.0, (200.0, 500.0)));
    assert!(illustrator_data_without_pdf_part(b"not a pdf", None).is_none());
    for odd in ["/Filter /Bogus", "/Filter [/Bogus]", "/DP << /Predictor 2 >>", "/Filter /FlateDecode /DecodeParms [<< /Predictor 2 >>]", "/Filter 5"]
    {
        let first = stream(odd, "%AI24_ZStandard_Data first ");
        let pdf = pdf_with_catalog(std::slice::from_ref(&page), &[&first, &two], "", None);
        assert!(illustrator_data(&pdf, None).is_none(), "{odd}");
        assert!(illustrator_data_without_pdf_part(&pdf, None).is_none(), "{odd}");
        let why = read_illustrator_data_without_pdf_part(&pdf, None);
        assert_eq!(why, Err("it is stored in a form that isn't read".to_string()), "{odd}");
    }
    // Damaged zlib data, and a file without private data or that isn't a PDF.
    let damaged = stream("/Filter /FlateDecode", "not zlib");
    let pdf = pdf_with_catalog(std::slice::from_ref(&page), &[&damaged, &two], "", None);
    assert_eq!(read_illustrator_data_without_pdf_part(&pdf, None), Err("its zlib compression is damaged".to_string()));
    let bare = pdf_with_catalog(&[PdfPage::new(100.0, 100.0, "")], &[], "", None);
    assert_eq!(read_illustrator_data_without_pdf_part(&bare, None), Ok(None));
    assert_eq!(read_illustrator_data_without_pdf_part(b"not a pdf", None), Ok(None));
}

/// The reader holds a shared file itself while its private data is read, and lets it go after that, also
/// when the file can't be opened or the data can't be read.
#[test]
fn private_data_of_a_shared_file_is_read_without_a_copy_of_it() {
    use std::sync::Arc;
    let page = PdfPage {
        entries: format!("/PieceInfo << /Illustrator << /Private << /AIPrivateData1 {} 0 R /NumBlock 1 >> >> >>", first_extra(1)),
        ..PdfPage::new(100.0, 100.0, "1 0 0 rg 10 10 30 30 re f")
    };
    let file = |data: &str| Arc::new(pdf_with_catalog(std::slice::from_ref(&page), &[data], "", None));
    let whole = file(&stream("", "%AI24_ZStandard_Data all"));
    let read = read_shared_illustrator_data_without_pdf_part_with(&whole, None, |r| {
        let mut data = vec![];
        r.read_to_end(&mut data).unwrap();
        (data, Arc::strong_count(&whole))
    });
    let (data, holders) = read.unwrap().unwrap().data;
    assert_eq!(data, b"%AI24_ZStandard_Data all");
    assert!(holders > 1, "the reader holds the file itself");
    assert_eq!(Arc::strong_count(&whole), 1);
    for (bytes, want) in [
        (file(&stream("/Filter /Bogus", "x")), Err("it is stored in a form that isn't read".to_string())),
        (Arc::new(b"not a pdf".to_vec()), Ok(None)),
    ] {
        assert_eq!(read_shared_illustrator_data_without_pdf_part_with(&bytes, None, |_| ()), want);
        assert_eq!(Arc::strong_count(&bytes), 1);
    }
}

/// The private data streams read one after the other, each decoded as it is reached, give what
/// joining them gives, with the same refusals: a stream in a form that isn't read, or with damaged
/// zlib data, stops the read with why (also after the streams before it were read), and streams
/// that hold nothing are no private data.
#[test]
fn private_data_streams_read_one_after_the_other_as_when_joined() {
    let (a, b) = (first_extra(1), first_extra(1) + 1);
    let page = PdfPage {
        entries: format!("/PieceInfo << /Illustrator << /Private << /AIPrivateData1 {a} 0 R /AIPrivateData2 {b} 0 R /NumBlock 2 >> >> >>"),
        ..PdfPage::new(100.0, 100.0, "1 0 0 rg 10 10 30 30 re f")
    };
    let file = |streams: &[&str]| pdf_with_catalog(std::slice::from_ref(&page), streams, "", None);
    let read_all = |r: &mut dyn std::io::Read| {
        let mut data = vec![];
        r.read_to_end(&mut data).map(|_| data).map_err(|e| e.to_string())
    };
    let streamed = |pdf: &[u8]| read_illustrator_data_without_pdf_part_with(pdf, None, read_all);
    // (A file the import refuses has no PDF part to read the data of.)
    let opened = |pdf: &[u8]| open_pdf(pdf, None).ok().and_then(|o| o.read_illustrator_data(read_all));
    let (one, two) = (stream("", "%AI24_ZStandard_Data first "), stream("", "second"));
    let whole = file(&[&one, &two]);
    let joined = b"%AI24_ZStandard_Data first second".to_vec();
    assert_eq!(streamed(&whole), Ok(Some(IllustratorData { data: Ok(joined.clone()), user_unit: 1.0, trim: (100.0, 100.0) })));
    assert_eq!(opened(&whole), Some(Ok(joined)));
    assert_eq!(streamed(b"not a pdf"), Ok(None));
    for odd in ["/Filter /Bogus", "/DecodeParms << /Predictor 12 /Columns 0 >>"] {
        let pdf = file(&[&one, &stream(odd, "second")]);
        assert_eq!(streamed(&pdf), Err("it is stored in a form that isn't read".to_string()), "{odd}");
        assert_eq!(opened(&pdf), None, "{odd}");
    }
    let damaged = file(&[&one, &stream("/Filter /FlateDecode", "not zlib")]);
    assert_eq!(streamed(&damaged), Err("its zlib compression is damaged".to_string()));
    assert_eq!(opened(&damaged), None);
    let empty = file(&[&stream("", ""), &stream("", "")]);
    assert_eq!((illustrator_data(&empty, None), streamed(&empty), opened(&empty)), (None, Ok(None), None));
}

/// Art in ordinary tags nested inside a layer's sequence goes to that layer; the group is kept
/// with each level, not searched for through the tags for each object.
#[test]
fn art_deep_in_tags_inside_a_layer_reaches_it() {
    let (objs, catalog, ids) = groups(1, "/OFF [{B}]");
    let content = format!("/OC /MC0 BDC {} 1 0 0 rg 10 10 30 30 re f {} EMC 0 1 0 rg 0 0 5 5 re f", "/Span BMC ".repeat(200), "EMC ".repeat(200));
    let page = PdfPage { resources: format!("/Properties << /MC0 {} 0 R /MC1 {} 0 R >>", ids[0], ids[1]), ..PdfPage::new(100.0, 100.0, &content) };
    let d = import(&pdf_with_catalog(&[page], &[&objs[0], &objs[1]], &catalog, None)).unwrap();
    let shapes = d.layers.iter().find(|l| l.name.as_deref() == Some("Shapes")).unwrap();
    assert_eq!(colors(shapes), [Color::rgb(1.0, 0.0, 0.0)]);
}

/// Art marked with a membership dictionary is skipped by its policy over its groups, by the page's
/// walk as by the interpreter, so each shown path keeps the ink the walk found it painted in: with
/// "Shapes" on and "Hidden" off, AllOn and AllOff over both are hidden, AnyOff and the default
/// AnyOn show. Groups named by a single reference, not an array, count the same: AllOff over
/// "Hidden" alone shows and AllOff over "Shapes" alone is hidden.
#[test]
fn membership_dictionaries_show_art_by_their_policy() {
    let (objs, catalog, [a, b]) = groups(1, "/OFF [{B}]");
    let both = format!("[{a} 0 R {b} 0 R]");
    let runs = [
        ("AllOn", format!("{both} /P /AllOn")),
        ("AnyOff", format!("{both} /P /AnyOff")),
        ("AllOff", format!("{both} /P /AllOff")),
        ("AnyOn", both.clone()),
        ("OffAlone", format!("{b} 0 R /P /AllOff")),
        ("OnAlone", format!("{a} 0 R /P /AllOff")),
    ];
    let memberships: Vec<String> = runs.iter().map(|(_, m)| format!("<< /Type /OCMD /OCGs {m} >>")).collect();
    let first = first_extra(1) + 2;
    // Every ink has the same tint transform: only the walk tells the interpreter's paths apart.
    let tint = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 1 0] /N 1 >>";
    let mut content = String::new();
    let (mut props, mut spaces) = (String::new(), String::new());
    for (i, (ink, _)) in runs.iter().enumerate() {
        content += &format!("/OC /M{i} BDC /CS{i} cs 1 scn {} 10 5 5 re f EMC ", 10 * i);
        props += &format!("/M{i} {} 0 R ", first + i);
        spaces += &format!("/CS{i} [/Separation /{ink} /DeviceCMYK {tint}] ");
    }
    let page = PdfPage { resources: format!("/Properties << {props}>> /ColorSpace << {spaces}>>"), ..PdfPage::new(100.0, 100.0, &content) };
    let mut extra: Vec<&str> = vec![&objs[0], &objs[1]];
    extra.extend(memberships.iter().map(String::as_str));
    let options = ImportOptions { layers: false, ..Default::default() };
    let r = import_with_report(&pdf_with_catalog(&[page], &extra, &catalog, None), &options).unwrap();
    assert_eq!(names(&r.document), ["Page 1"]);
    let inks: Vec<Option<String>> = r.document.layers[0]
        .children()
        .unwrap()
        .iter()
        .map(|n| match n.appearance.fill().map(|f| &f.paint) {
            Some(vectorcraft_color::Paint::Solid { swatch, .. }) => swatch.clone(),
            _ => None,
        })
        .collect();
    let shown = ["AnyOff", "AnyOn", "OffAlone"].map(|s| Some(s.to_string()));
    assert_eq!(inks, shown, "{:?}", r.warnings);
}
