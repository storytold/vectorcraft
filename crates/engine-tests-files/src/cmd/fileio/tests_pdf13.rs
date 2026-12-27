//! `document.exportPdf {compatibility: "1.3", flattenerPreset?, flattener?}`: a PDF 1.3 file has
//! no transparency (no soft masks, blend modes, constant opacity or transparency groups): it is
//! flattened with the chosen preset, and reads back looking like the canvas.

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_render::{Rendered, Renderer};

use super::*;

include!("../../../../engine/src/tests/support/cmd/fileio/tests_pdf13.rs");

fn render(d: &vectorcraft_doc::Document) -> Rendered {
    Renderer::new().render_region(d, Rect::new(0.0, 0.0, 200.0, 160.0), 1.0, true)
}

/// Mean difference of the colour channels of two renders, as a share of full scale.
fn mean_diff(a: &Rendered, b: &Rendered) -> f64 {
    let sum: u64 = a.pixels.iter().zip(&b.pixels).map(|(x, y)| x.abs_diff(*y) as u64).sum();
    sum as f64 / a.pixels.len() as f64 / 255.0
}

#[test]
fn pdf_1_3_flattens_all_transparency_and_looks_the_same() {
    let mut s = session();
    let before = s.doc().unwrap().doc.clone();
    // The same document at PDF 1.4 has transparency.
    let (pdf, _) = export(&mut s, json!({"compatibility": "1.4", "compression": {"compressText": false}, "preserveEditing": false}));
    assert!(transparency(&pdf).len() >= 3, "{:?}", transparency(&pdf));
    let (pdf, warnings) = export(&mut s, json!({"compatibility": "1.3", "compression": {"compressText": false}, "preserveEditing": false}));
    assert!(pdf.starts_with(b"%PDF-1.3"));
    assert!(String::from_utf8_lossy(&pdf).contains("<pdf:PDFVersion>1.3<"), "the metadata says 1.3 too");
    assert_eq!(transparency(&pdf), Vec::<&str>::new());
    assert!(warnings.iter().any(|w| w.contains("flattened") && w.contains("PDF 1.3")), "{warnings:?}");
    // It reads back looking like the canvas.
    let canvas = render(&before);
    let diff = mean_diff(&canvas, &render(&vectorcraft_pdf::import(&pdf).unwrap()));
    assert!(diff < 0.02, "read back {:.2}% off", diff * 100.0);
    // The document itself is untouched.
    assert_eq!(s.doc().unwrap().doc, before);
    // The writer refuses a document that isn't flat; a flat one with isolated page blending gets
    // no page group.
    let opts = vectorcraft_pdf::PdfOptions { settings: serde_json::from_value(json!({"compatibility": "1.3"})).unwrap(), ..Default::default() };
    let e = vectorcraft_pdf::export(&before, &opts).unwrap_err();
    assert!(matches!(&e, vectorcraft_pdf::PdfError::Unsupported(m) if m.contains("PDF 1.3")), "{e}");
    let mut flat = vectorcraft_doc::Document::new(100.0, 100.0);
    flat.page_isolate = true;
    let l = flat.default_layer().unwrap();
    let id = flat.alloc_id();
    let rect = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 50.0, 50.0));
    let paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
    flat.insert(Some(l), 0, vectorcraft_doc::Node::path(id, rect, vectorcraft_doc::Appearance::basic(paint, vectorcraft_color::Paint::None, 0.0)))
        .unwrap();
    assert!(transparency(&vectorcraft_pdf::export(&flat, &opts).unwrap()).is_empty());
}

/// Flattening divides a linked see-through square and the art under it into pieces. The file has one
/// link, over the square.
#[test]
fn a_flattened_object_keeps_one_link_in_pdf_1_3() {
    let mut s = Session::new();
    let run = |s: &mut Session, id: &str, p: Value| s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"));
    run(&mut s, "file.new", json!({"width": 200, "height": 160}));
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 60, "height": 60}));
    run(&mut s, "paint.setFill", json!({"color": "#2060e0"}));
    run(&mut s, "shape.rectangle", json!({"x": 40, "y": 30, "width": 60, "height": 50}));
    run(&mut s, "paint.setFill", json!({"color": "#f02010"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    run(&mut s, "attributes.set", json!({"url": "https://example.com/button"}));

    let (pdf, warnings) = export(&mut s, json!({"compatibility": "1.3", "compression": {"compressText": false}, "preserveEditing": false}));

    assert!(warnings.iter().any(|w| w.contains("flattened")), "{warnings:?}");
    assert_eq!(transparency(&pdf), Vec::<&str>::new());
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(text.split_whitespace().collect::<String>().matches("/Subtype/Link").count(), 1);
    let (_, rect) = text.split_once("/Rect").unwrap();
    let rect = rect.trim_start().strip_prefix('[').unwrap().split_once(']').unwrap().0;
    let rect: Vec<f64> = rect.split_whitespace().map(|v| v.parse().unwrap()).collect();
    // The square's left, bottom, right and top, from the bottom of the page: 160 − 80 to 160 − 30.
    assert_eq!(rect.len(), 4);
    for (side, expected) in rect.iter().zip([40.0, 80.0, 100.0, 130.0]) {
        assert!((side - expected).abs() < 0.01, "{rect:?}");
    }
}

#[test]
fn a_selected_pdf13_page_keeps_the_flattener_raster_fringe() {
    use vectorcraft_render::effects::stroke::with_trim_inner_lobes;

    for (x, trim, writes_image) in [(100.5, false, true), (100.5, true, true), (130.0, true, false)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        s.execute("shape.rectangle", &json!({"x": x, "y": 30, "width": 12, "height": 12})).unwrap();
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#406080"})).unwrap();
        s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
        let (pdf, _) = with_trim_inner_lobes(trim, || {
            export(
                &mut s,
                json!({"artboard": 0, "compatibility": "1.3", "preserveEditing": false,
                       "flattener": {"balance": 0, "lineArtPpi": 72, "gradientPpi": 72}}),
            )
        });
        assert_eq!(String::from_utf8_lossy(&pdf).contains("/Subtype/Image"), writes_image, "source x={x}, trim={trim}");
    }
}

/// A line's fill has no area, so there is nothing to divide into regions and nothing to draw: the
/// file has no image, and the square away from the line stays.
#[test]
fn a_half_opaque_fill_without_an_area_leaves_no_soft_mask() {
    use craft_geom::{PathData, Point, SubPath, shapes};

    let square = shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0));
    let line = PathData::single(SubPath::polyline(&[Point::new(200.0, 200.0), Point::new(300.0, 260.0)], false));
    let mut s = see_through_over(vec![square, line], false);
    let (pdf, _) = export(&mut s, json!({"compatibility": "1.3", "preserveEditing": false, "flattener": {"lineArtPpi": 72}}));
    assert_eq!(transparency(&pdf), Vec::<&str>::new());
    assert!(!String::from_utf8_lossy(&pdf).contains("/Subtype/Image"));
    let read = vectorcraft_pdf::import(&pdf).unwrap();
    assert!(render(&read).pixel(30, 30)[..3].iter().max().is_some_and(|v| *v < 60), "the square stays");
}

#[test]
fn pdf_1_3_files_flatten_without_alpha_whatever_the_options() {
    let mut s = session();
    let p = json!({"compatibility": "1.3", "preserveEditing": false, "flattener": {"balance": 0, "preserveAlpha": true}});
    let (pdf, _) = export(&mut s, p);
    assert!(pdf.starts_with(b"%PDF-1.3") && transparency(&pdf).is_empty());
}

/// The file ID is base64 that changes with the export time, so it can spell `/BM`; the check
/// reads the file's dictionaries only, not its strings or its XMP packet.
#[test]
fn the_transparency_check_skips_strings_and_metadata() {
    let pdf = b"%PDF-1.3\n5 0 obj\n<</Title(a/BM/SMask/CA 0.5)>>\nendobj\n6 0 obj\n<</Type/Metadata>>\nstream\n<?xpacket begin=\"\"?><x>q/BMx/S/Transparency</x><?xpacket end=\"r\"?>\nendstream\nendobj\ntrailer\n<</ID[(hIX/BMcE)(hIX/BMcE)]>>\n";
    assert_eq!(transparency(pdf), Vec::<&str>::new());
    assert_eq!(transparency(b"<</ExtGState<</G<</BM/Multiply/CA 0.5>>>>>>"), vec!["blend modes", "opacity"]);
    // A `(` in image data starts no string, and nested and escaped parentheses end where the
    // string does.
    let pdf = b"<</Length 3>>\nstream\n(\x00(\nendstream\n<</T(a(b)c\\)d)/SMask 9 0 R>>\n<</S/Transparency>>";
    assert_eq!(transparency(pdf), vec!["soft masks", "transparency groups"]);
    // Stream data is skipped by its length, even when it holds `endstream` itself.
    let pdf = b"1 0 obj\n<</Length 15>>\nstream\nendstream (/BM\nendstream\nendobj\n<</BM/Multiply>>";
    assert_eq!(transparency(pdf), vec!["blend modes"]);
    let pdf = b"1 0 obj\n<</Length 13>>\nstream\nendstream /BM\nendstream\nendobj\n";
    assert_eq!(transparency(pdf), Vec::<&str>::new());
    let pdf = b"1 0 obj\n<</Length 3>>\nstream\nabc\r\nendstream\nendobj\n<</SMask 9 0 R>>";
    assert_eq!(transparency(pdf), vec!["soft masks"]);
    let pdf = b"1 0 obj\n<</Length 3>>\nstream\nabcendstream\nendobj\n<</BM/Multiply>>";
    assert_eq!(transparency(pdf), vec!["blend modes"]);
    let pdf = b"1 0 obj\n<</Length 2 0 R>>\nstream\nabc\nendstream\nendobj\n<</SMask 9 0 R>>";
    assert_eq!(transparency(pdf), vec!["soft masks"]);
    // Only the stream dictionary's own `/Length` counts, not one in a nested dictionary.
    let pdf = b"1 0 obj\n<</Length 4/DecodeParms<</Length 1>>>>\nstream\n/BM \nendstream\nendobj\n";
    assert_eq!(transparency(pdf), Vec::<&str>::new());
    // `stream` inside a name is not the keyword.
    let pdf = b"1 0 obj\n<</Type/Upstream\n/BM/Multiply>>\nendobj\n";
    assert_eq!(transparency(pdf), vec!["blend modes"]);
    let pdf = b"1 0 obj\n<</Type/stream\n/SMask 9 0 R>>\nendobj\n";
    assert_eq!(transparency(pdf), vec!["soft masks"]);
    // An indirect length is read from its object, so `endstream` in the data does not end it.
    let pdf = b"1 0 obj\n<</Length 2 0 R>>\nstream\nendstream /BM\nendstream\nendobj\n2 0 obj\n13\nendobj\n";
    assert_eq!(transparency(pdf), Vec::<&str>::new());
    let payload = b"2 0 obj\n13\nendobj\nendstream /BM";
    let mut pdf = b"%PDF-1.3\n".to_vec();
    let stream_at = pdf.len();
    pdf.extend_from_slice(b"1 0 obj\n<</Length 2 0 R>>\nstream\n");
    pdf.extend_from_slice(payload);
    pdf.extend_from_slice(b"\nendstream\nendobj\n");
    let length_at = pdf.len();
    pdf.extend_from_slice(format!("2 0 obj\n{}\nendobj\n", payload.len()).as_bytes());
    let catalog_at = pdf.len();
    pdf.extend_from_slice(b"3 0 obj\n<</Type/Catalog/Pages 4 0 R>>\nendobj\n");
    let pages_at = pdf.len();
    pdf.extend_from_slice(b"4 0 obj\n<</Type/Pages/Kids[]/Count 0>>\nendobj\n");
    let xref_at = pdf.len();
    pdf.extend_from_slice(b"xref\n0 5\n0000000000 65535 f\r\n");
    for at in [stream_at, length_at, catalog_at, pages_at] {
        pdf.extend_from_slice(format!("{at:010} 00000 n\r\n").as_bytes());
    }
    pdf.extend_from_slice(format!("trailer\n<</Size 5/Root 3 0 R>>\nstartxref\n{xref_at}\n%%EOF\n").as_bytes());
    assert_eq!(transparency(&pdf), Vec::<&str>::new());
    // A stream with no length and no `endstream` fails rather than hiding the rest of the file.
    let pdf = b"1 0 obj\n<<>>\nstream\nabc\n<</SMask 9 0 R>>";
    assert!(std::panic::catch_unwind(|| transparency(pdf)).is_err());
    for length in [2, 20, 999, usize::MAX] {
        let pdf = format!("1 0 obj\n<</Length {length}>>\nstream\nabc\nendstream\nendobj\n<</SMask 9 0 R/BM/Multiply>>");
        let panic = std::panic::catch_unwind(|| transparency(pdf.as_bytes())).expect_err("an inconsistent stream /Length must panic");
        let message = panic.downcast_ref::<&str>().copied().or_else(|| panic.downcast_ref::<String>().map(String::as_str));
        assert_eq!(message, Some("stream /Length is inconsistent with endstream"), "length {length}");
    }
}

/// A name that ends in `obj`, such as `/Tag/obj`, is not the object's `obj` keyword, so the
/// stream's `/Length` is still read from the outer dictionary.
#[test]
fn the_stream_length_skips_names_that_end_in_obj() {
    let text = b"1 0 obj\n<</Length 5/Tag/obj>>\nstream\n";
    assert_eq!(stream_length(text, text), Some(5));
    // NUL is PDF white space, so it may separate the generation number from `obj`.
    let text = b"1 0 obj\n<</Length 9>>\nstream\nabc\nendstream\nendobj\n2 0\0obj\n<</Length 5>>\nstream\n";
    assert_eq!(stream_length(text, text), Some(5));
    let pdf = b"1 0 obj\n<</Length 13/Tag/obj>>\nstream\nendstream /BM\nendstream\nendobj\n";
    assert_eq!(transparency(pdf), Vec::<&str>::new());
}
