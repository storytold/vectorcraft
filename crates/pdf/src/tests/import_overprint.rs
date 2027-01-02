//! Overprint on import (#1388): the graphics state's `/OP` (strokes), `/op` (fills, `/OP` when
//! absent) and `/OPM` (ISO 32000-1 §8.6.7, Table 58) become the fills' and strokes' overprint.
//! Every file here is written by hand from the specification.

use vectorcraft_doc::{Document, Node, NodeKind};
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};

use crate::tests_import_fidelity::stream;
use crate::*;

const ON: &str = "/ExtGState << /Off << /OP false /op false /OPM 0 >> /On << /OP true /op true /OPM 1 >> /Stroke << /OP true /op false /OPM 1 >> /Both << /OP true /OPM 1 >> /Zero << /OP true >> /Round << /LC 1 >> /Butt << /LC 0 >> >>";

fn open(content: &str, resources: &str, extra: &[&str]) -> ImportReport {
    let page = PdfPage { resources: format!("{ON} {resources}"), ..PdfPage::new(400.0, 400.0, content) };
    import_with_report(&pdf_with(&[page], extra, None), &ImportOptions::default()).unwrap()
}

/// Each painted object in paint order: whether its fill and its stroke overprint (`None`: it has
/// none), type by its first run.
fn overprints(d: &Document) -> Vec<(Option<bool>, Option<bool>)> {
    let mut out = vec![];
    d.walk(|n: &Node| {
        if let NodeKind::Text(t) = &n.kind {
            out.extend(t.runs.first().map(|r| (Some(r.style.overprint_fill), (!r.style.stroke.is_none()).then_some(r.style.overprint_stroke))));
        } else if !n.appearance.items.is_empty() {
            out.push((n.appearance.fill().map(|f| f.overprint), n.appearance.stroke().map(|s| s.overprint)));
        }
    });
    out
}

fn about_overprint(r: &ImportReport) -> Vec<&String> {
    r.warnings.iter().filter(|w| w.contains("overprint")).collect()
}

const SPOT: &str = "/ColorSpace << /CS0 [/Separation /Spot1 /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>] >>";

#[test]
fn a_spot_colour_overprinting_a_process_colour_stays_overprinting_through_export() {
    // The file of the report: a cyan square that knocks out, under a spot square that overprints.
    let r = open("/Off gs 1 0 0 0 k 50 50 200 200 re f /On gs /CS0 cs 1 scn 150 150 200 200 re f", SPOT, &[]);
    assert_eq!(overprints(&r.document), [(Some(false), None), (Some(true), None)]);
    assert!(about_overprint(&r).is_empty(), "{:?}", r.warnings);
    let spot = r.document.layers[0].children().unwrap().iter().find(|n| n.appearance.fill().is_some_and(|f| f.overprint)).unwrap();
    assert!(format!("{:?}", spot.appearance.fill().unwrap().paint).contains("Spot1"), "the spot square is the one that overprints");
    // Written again it overprints, and comes back the same.
    let out = export(&r.document, &PdfOptions::uncompressed()).unwrap();
    assert!(String::from_utf8_lossy(&out).contains("/OP true/op true/OPM 1"));
    let again = import_with_report(&out, &ImportOptions::default()).unwrap();
    assert_eq!(overprints(&again.document).iter().filter(|o| o.0 == Some(true)).count(), 1);
    assert_eq!(overprints(&again.document).iter().filter(|o| o.0 == Some(false)).count(), 1);
}

#[test]
fn op_sets_strokes_and_fills_unless_the_state_has_its_own_fill_entry() {
    // `/OP` alone is both; with `/op false` only strokes; `B` is one object with both paints.
    let r = open("1 0 0 RG 0 0 1 rg /Both gs 10 10 50 50 re B /Stroke gs 100 10 50 50 re B 200 10 50 50 re f 200 100 50 50 re S", "", &[]);
    assert_eq!(overprints(&r.document), [(Some(true), Some(true)), (Some(false), Some(true)), (Some(false), None), (None, Some(true))]);
    assert!(about_overprint(&r).is_empty(), "{:?}", r.warnings);
}

#[test]
fn saved_states_and_forms_keep_their_own_overprint() {
    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 400 400]", "200 10 50 50 re f /Off gs 200 100 50 50 re f");
    let x = first_extra(1);
    let r = open(
        "0 0 1 rg q /On gs 10 10 50 50 re f Q 100 10 50 50 re f /On gs /X0 Do 300 10 50 50 re f",
        &format!("/XObject << /X0 {x} 0 R >>"),
        &[&form],
    );
    // In `q … Q`; after it; in the form (the page's state, then its own); after the form.
    assert_eq!(overprints(&r.document).iter().map(|o| o.0).collect::<Vec<_>>(), [true, false, true, false, true].map(Some));
}

/// Past the most states kept, the saves of a form end with it, whether its content balances them or
/// not, and a `Q` in it with no `q` before it restores none of the page's.
#[test]
fn forms_past_the_most_saved_states_leave_the_saves_of_the_page() {
    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 400 400]", "Q Q Q Q Q Q q q 200 10 50 50 re f");
    // The page's state and the first are kept too, so two saves are not. The state kept last overprints.
    let saves = "q ".repeat(crate::import_scan::MAX_STATES);
    let r = open(
        &format!("0 0 1 rg {saves} /On gs /X0 Do /X0 Do Q Q 10 10 50 50 re f Q 100 10 50 50 re f"),
        &format!("/XObject << /X0 {} 0 R >>", first_extra(1)),
        &[&form],
    );
    assert_eq!(overprints(&r.document).iter().map(|o| o.0).collect::<Vec<_>>(), [true, true, true, false].map(Some));
}

#[test]
fn overprint_mode_0_is_reported() {
    // No `/OPM`: mode 0, where a DeviceCMYK colour's zero components knock out.
    let r = open("/Zero gs 0 0 0 1 k 10 10 50 50 re f", "", &[]);
    assert_eq!(overprints(&r.document), [(Some(true), None)]);
    assert_eq!(about_overprint(&r).len(), 1, "{:?}", r.warnings);
    assert!(about_overprint(&r)[0].contains("/OPM 0"));
    // Nothing overprints: nothing to say.
    assert!(about_overprint(&open("0 0 0 1 k 10 10 50 50 re f", "", &[])).is_empty());
}

const FONT: &str = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";

#[test]
fn text_overprints_as_its_graphics_state_says() {
    // Type or its outlines, as the fonts of the machine allow.
    let r = open("0 0 1 rg 10 300 50 50 re f /On gs BT /F1 36 Tf 40 200 Td (Ink) Tj ET /Off gs 100 300 50 50 re f", FONT, &[]);
    assert_eq!(overprints(&r.document).iter().map(|o| o.0).collect::<Vec<_>>(), [false, true, false].map(Some), "{:?}", r.warnings);
    assert!(about_overprint(&r).is_empty(), "{:?}", r.warnings);
}

#[test]
fn text_of_two_overprint_states_between_two_paths_knocks_out_with_a_warning() {
    let r = open("0 0 1 rg BT /F1 36 Tf 40 200 Td /On gs (Ink) Tj /Off gs 0 -50 Td (Paper) Tj ET", FONT, &[]);
    assert!(overprints(&r.document).iter().all(|o| o.0 == Some(false)), "{:?}", overprints(&r.document));
    assert_eq!(about_overprint(&r).len(), 1, "{:?}", r.warnings);
}

/// An operator that shows no glyph paints in no overprint state.
#[test]
fn text_overprints_with_an_empty_operator_of_another_state_after_it() {
    let r = open("0 0 1 rg BT /F1 36 Tf 40 200 Td /On gs (Ink) Tj /Off gs () Tj ET", FONT, &[]);
    let fills: Vec<_> = overprints(&r.document).iter().map(|o| o.0).collect();
    assert_eq!(fills, [Some(true)], "{:?}", r.warnings);
    assert!(about_overprint(&r).is_empty(), "{:?}", r.warnings);
}

/// A stroke of an empty path, or without round caps one of subpaths that stay at a point, draws
/// nothing: the paths after it keep their own overprint.
#[test]
fn a_stroke_that_draws_nothing_leaves_the_overprint_of_the_paths_after_it() {
    let nothing = [
        "S",
        "s",
        "1 J S",
        "200 200 l S",
        "200 200 m h S",
        "200 200 m s",
        "2 J 200 200 m 200 200 l S",
        "200 200 m 200 200 200 200 200 200 c 200 200 0 0 re S",
        "/Round gs /Butt gs 200 200 m h S",
        "q 1 J Q 200 200 m h S",
        "200 200 0 0 re B",
    ];
    let drawn = [
        "200 200 m 220 200 l S",
        "200 200 m h 200 200 l 220 200 l S",
        "200 200 m 220 200 l 200 200 m h S",
        "200 200 m 200 200 200 220 200 200 c S",
        "200 200 20 0 re S",
        "1 J 200 200 m h S",
        "/Round gs 200 200 m 200 200 l S",
        "200 200 m S",
        "200 200 20 20 re b",
        // A `Q` with no `q` before it changes nothing.
        "1 J Q 200 200 m h S",
    ];
    for stroke in nothing.into_iter().chain(drawn) {
        let r = open(&format!("0 0 1 rg /On gs {stroke} 10 10 50 50 re f /Off gs 100 10 50 50 re f"), "", &[]);
        let fills: Vec<_> = overprints(&r.document).iter().filter_map(|o| o.0).collect();
        assert!(fills.ends_with(&[true, false]), "{stroke}: {fills:?} {:?}", r.warnings);
        assert!(about_overprint(&r).is_empty(), "{stroke}: {:?}", r.warnings);
    }
    // A form starts without the path begun before it, and its own ends with it.
    for (before, form) in [("200 200 m 220 200 l", "q Q"), ("", "200 200 m 220 200 l")] {
        let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 400 400]", form);
        let r = open(
            &format!("0 0 1 rg /On gs {before} /X0 Do S 10 10 50 50 re f /Off gs 100 10 50 50 re f"),
            &format!("/XObject << /X0 {} 0 R >>", first_extra(1)),
            &[&form],
        );
        assert_eq!(overprints(&r.document).iter().filter_map(|o| o.0).collect::<Vec<_>>(), [true, false], "{before}: {:?}", r.warnings);
        assert_eq!(overprints(&r.document).iter().filter(|o| o.1.is_some()).count(), 0, "{before}");
        assert!(about_overprint(&r).is_empty(), "{before}: {:?}", r.warnings);
    }
}

#[test]
fn a_page_whose_paths_cant_be_counted_knocks_out_with_a_warning() {
    // A shading the interpreter can't read draws nothing: the paths after it would take the
    // overprint of the ones before them.
    let r = open("0 0 1 rg /Sh0 sh /On gs 10 10 50 50 re f /Off gs 100 10 50 50 re f", "/Shading << /Sh0 << /ShadingType 99 >> >>", &[]);
    assert_eq!(overprints(&r.document), [(Some(false), None), (Some(false), None)]);
    assert_eq!(about_overprint(&r).len(), 1, "{:?}", r.warnings);
}

/// A path left out for its points once the import's objects are spent still takes its turn in the page's
/// paint count: the art kept before it keeps its overprint, with no overprint warning.
#[test]
fn a_path_left_out_for_its_points_keeps_the_rest_overprinting() {
    // A square, then long paths of 321 elements, which take 21 objects each. The limit is this thread's.
    let long: String = (0..320).map(|i| format!("{} {} l ", 100 + i % 20, 100 + i / 20)).collect();
    let content = format!("0 0 1 rg /On gs 10 10 50 50 re f {}", format!("100 100 m {long}f ").repeat(10));
    let page = PdfPage { resources: ON.into(), ..PdfPage::new(400.0, 400.0, &content) };
    let bytes = pdf_with(&[page], &[], None);
    let old = crate::import::TEST_MAX_OBJECTS.replace(50);
    let r = crate::import::read(&bytes, &ImportOptions::default());
    crate::import::TEST_MAX_OBJECTS.set(old);
    let r = r.unwrap();
    assert_eq!(overprints(&r.document), [(Some(true), None); 3]);
    assert!(about_overprint(&r).is_empty(), "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w == crate::import::TOO_MANY_OBJECTS), "{:?}", r.warnings);
}

#[test]
fn hidden_optional_content_and_pattern_cells_dont_shift_the_count() {
    let ocg = "<< /Type /OCG /Name (Hidden) >>";
    let cell = stream(
        "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >>",
        "1 0 0 rg 0 0 5 5 re f 5 5 5 5 re f",
    );
    let x = first_extra(1);
    let page = PdfPage {
        resources: format!("{ON} /Properties << /MC0 {x} 0 R >> /Pattern << /P0 {} 0 R >>", x + 1),
        ..PdfPage::new(
            400.0,
            400.0,
            "/OC /MC0 BDC 0 0 1 rg 10 10 50 50 re f EMC /Pattern cs /P0 scn 100 10 50 50 re f /On gs 0 0 1 rg 200 10 50 50 re f",
        )
    };
    let catalog = format!("/OCProperties << /OCGs [{x} 0 R] /D << /OFF [{x} 0 R] >> >>");
    let bytes = vectorcraft_testkit::pdf::pdf_with_catalog(&[page], &[ocg, &cell], &catalog, None);
    for layers in [false, true] {
        let r = import_with_report(&bytes, &ImportOptions { layers, ..Default::default() }).unwrap();
        let on: Vec<_> = overprints(&r.document).into_iter().filter(|o| o.0 == Some(true)).collect();
        assert_eq!(on.len(), 1, "layers {layers}: {:?} {:?}", overprints(&r.document), r.warnings);
        assert!(about_overprint(&r).is_empty(), "layers {layers}: {:?}", r.warnings);
    }
}

/// A 2 × 1 image in the spot ink `Spot1` (a Separation space): it opens colorized by the ink.
const SPOT_IMAGE: &str = "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace [/Separation /Spot1 /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>] /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 5 >>\nstream\nFF00>\nendstream";

/// An 8 × 1 image mask: it opens colorized by the color that paints it.
const MASK: &str = "<< /Type /XObject /Subtype /Image /Width 8 /Height 1 /ImageMask true /BitsPerComponent 1 /Filter /ASCIIHexDecode /Length 3 >>\nstream\nC3>\nendstream";

/// A page drawing `image` as `/Im1` with `content`, then the `extra` objects after it.
fn open_image(content: &str, image: &str, extra: &[&str]) -> ImportReport {
    let mut objects = vec![image];
    objects.extend_from_slice(extra);
    open(content, &format!("{SPOT} /XObject << /Im1 {} 0 R /X0 {} 0 R >>", first_extra(1), first_extra(1) + 1), &objects)
}

/// Each colorized image in paint order: whether its color overprints.
fn image_overprints(d: &Document) -> Vec<bool> {
    let mut out = vec![];
    d.walk(|n: &Node| {
        if matches!(n.kind, NodeKind::Image(_)) && n.extras().colorize.is_some() {
            out.push(n.colorize_overprints());
        }
    });
    out
}

/// One placement of `/Im1`, `i` steps down the page.
fn draw(i: u32) -> String {
    format!("q 80 0 0 10 10 {} cm /Im1 Do Q", 10 + 20 * i)
}

#[test]
fn a_spot_image_overprints_as_its_fill_does() {
    // `/op` is the fill's; `/OP` alone is both; a stroke's `/OP` beside `/op false` is not the image's.
    let content = format!("/On gs {} /Off gs {} /Stroke gs {} /Both gs {}", draw(0), draw(1), draw(2), draw(3));
    let r = open_image(&content, SPOT_IMAGE, &[]);
    assert_eq!(image_overprints(&r.document), [true, false, false, true], "{:?}", r.warnings);
    assert!(about_overprint(&r).is_empty(), "{:?}", r.warnings);
    // Written with its overprint and read again, each keeps it.
    let back = import_with_report(&export(&r.document, &PdfOptions::uncompressed()).unwrap(), &ImportOptions::default()).unwrap();
    assert_eq!(image_overprints(&back.document), [true, false, false, true], "{:?}", back.warnings);
}

#[test]
fn an_image_mask_overprints_as_its_fill_does() {
    let r = open_image(&format!("/CS0 cs 1 scn /On gs {} /Off gs {}", draw(0), draw(1)), MASK, &[]);
    assert_eq!(image_overprints(&r.document), [true, false], "{:?}", r.warnings);
    assert!(about_overprint(&r).is_empty(), "{:?}", r.warnings);
    // Overprint mode 0 changes nothing for a spot color; a process color's zero tints would knock out.
    let r = open_image(&format!("/Zero gs /CS0 cs 1 scn {}", draw(0)), MASK, &[]);
    assert_eq!(image_overprints(&r.document), [true]);
    assert!(about_overprint(&r).is_empty(), "{:?}", r.warnings);
    let r = open_image(&format!("/Zero gs 0 0 0 1 k {}", draw(0)), MASK, &[]);
    assert_eq!(image_overprints(&r.document), [true]);
    assert_eq!(about_overprint(&r).len(), 1, "{:?}", r.warnings);
    assert!(about_overprint(&r)[0].contains("/OPM 0"));
}

/// Where an overprinting gradient paints, it replaces the background of its shading (ISO 32000-1, 8.7.4.3
/// and 11.6.7). Both print over a spot ink below them. So it is in a path, a stroke and an image mask.
#[test]
fn an_overprinting_gradient_replaces_the_background_of_its_shading() {
    use vectorcraft_testkit::raster::{assert_rgb, render_artboard_overprints};
    // Cyan from x = 100 to 300, and yellow beside it.
    let resources = format!(
        "{SPOT} /Pattern << /P0 << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [100 0 300 0] \
         /Background [0 0 1 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0.5 0 0 0] /N 1 >> >> >> >>"
    );
    let stencil = "q 300 0 0 300 50 50 cm BI /W 1 /H 1 /IM true /BPC 1 /F /AHx ID 00> EI Q";
    for area in ["50 50 300 300 re f", "60 w 50 200 m 350 200 l S", stencil] {
        let drawn = |below: &str| {
            ["On", "Off"].map(|state| {
                let r = open(&format!("{below} /{state} gs /Pattern cs /P0 scn /Pattern CS /P0 SCN {area}"), &resources, &[]);
                render_artboard_overprints(&r.document)
            })
        };
        let [over, out] = drawn("");
        for x in [75, 125, 200, 275, 325] {
            assert_rgb(&over, x, 200, out.over_white(x, 200), 2);
        }
        let [over, out] = drawn("/CS0 cs 1 scn 0 0 400 400 re f");
        for x in [75, 200, 325] {
            assert_ne!(over.over_white(x, 200), out.over_white(x, 200), "{area}: the spot ink below at {x}");
        }
    }
}

#[test]
fn an_image_in_a_form_overprints_as_the_form_sets_it() {
    // The page's state, then the form's own.
    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 400 400]", &format!("{} /Off gs {}", draw(0), draw(1)));
    let r = open_image("/On gs /X0 Do", SPOT_IMAGE, &[&form]);
    assert_eq!(image_overprints(&r.document), [true, false], "{:?}", r.warnings);
}

#[test]
fn an_isolated_form_holding_only_an_overprinting_image_stays_isolated() {
    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 400 400] /Group << /S /Transparency /I true >>", &draw(0));
    let r = open_image("/On gs /X0 Do", SPOT_IMAGE, &[&form]);
    let mut groups = vec![];
    r.document.walk(|n: &Node| {
        if matches!(n.kind, NodeKind::Group { .. }) {
            groups.push(n.isolate);
        }
    });
    assert_eq!(image_overprints(&r.document), [true]);
    assert!(groups.contains(&true), "{groups:?}");
}

#[test]
fn an_image_in_a_pattern_cell_knocks_out_as_the_cells_paths_do() {
    let (x, cell) = (first_extra(1), first_extra(1) + 1);
    let cell_stream = stream(
        &format!(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << {ON} /XObject << /Im1 {x} 0 R >> >>"
        ),
        "/On gs 0 0 1 rg 0 0 5 5 re f q 10 0 0 10 0 0 cm /Im1 Do Q",
    );
    let r = open("/On gs /Pattern cs /P0 scn 0 0 100 100 re f", &format!("/Pattern << /P0 {cell} 0 R >>"), &[SPOT_IMAGE, &cell_stream]);
    let mut art = vec![];
    for p in r.document.patterns.iter() {
        for a in &p.art {
            a.walk(&mut |n: &Node| {
                if matches!(n.kind, NodeKind::Image(_)) {
                    art.push(n.colorize_overprints());
                }
            });
        }
    }
    assert_eq!(art, [false], "{:?}", r.warnings);
}

#[test]
fn an_image_keeps_its_overprint_on_a_page_whose_paths_cant_be_counted() {
    // The paths' overprint is dropped (see above); the image's comes from the interpreter.
    let content = format!("0 0 1 rg /Sh0 sh /On gs 10 10 50 50 re f {}", draw(4));
    let page = PdfPage {
        resources: format!("{ON} /Shading << /Sh0 << /ShadingType 99 >> >> /XObject << /Im1 {} 0 R >>", first_extra(1)),
        ..PdfPage::new(400.0, 400.0, &content)
    };
    let r = import_with_report(&pdf_with(&[page], &[SPOT_IMAGE], None), &ImportOptions::default()).unwrap();
    assert_eq!(overprints(&r.document), [(Some(false), None)]);
    assert_eq!(image_overprints(&r.document), [true]);
    assert_eq!(about_overprint(&r).len(), 1, "{:?}", r.warnings);
}
