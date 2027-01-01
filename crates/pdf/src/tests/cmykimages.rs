//! CMYK images keep their CMYK samples from import to export (issue #320): a CMYK JPEG passes
//! through unchanged, other CMYK images keep their ink amounts, and only the Output settings
//! convert them.

use std::sync::Arc;

use craft::pdf::syntax::Pdf;
use craft::pdf::syntax::object::{Array, Name, Object, Stream};
use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::json;
use vectorcraft_color::cms::{self, DEVICE_CMYK, GENERIC_CMYK, SRGB};
use vectorcraft_color::{Color, Freeform, FreeformPoint, Gradient, GradientKind, GradientMethod, GradientPaint, GradientStop, Paint, Swatch};
use vectorcraft_doc::cmyk::Inks;
use vectorcraft_doc::{Appearance, ColorMode, Document, ImageBlob, ImageObject, Node, NodeKind};
use vectorcraft_testkit::icc::without_tables;

use crate::*;

/// `inks` (four bytes a pixel) as a CMYK JPEG: Adobe's inverted samples, with its marker.
fn cmyk_jpeg(inks: &[u8], w: u16, h: u16) -> Vec<u8> {
    let img = craft_image_codecs::Image::from_u8(u32::from(w), u32::from(h), craft_image_codecs::ChannelLayout::Cmyk, inks.to_vec()).unwrap();
    let opts = craft_image_codecs::EncodeOptions { jpeg_quality: 100, embed_icc: false, embed_metadata: false, ..Default::default() };
    craft_image_codecs::encode(&img, craft_image_codecs::Format::Jpeg, &opts).unwrap()
}

fn flat(inks: [u8; 4], n: usize) -> Vec<u8> {
    inks.repeat(n)
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut s = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    s.extend_from_slice(data);
    s.extend_from_slice(b"\nendstream");
    s
}

/// A 300 × 100 pt page with a CMYK rectangle and image XObjects `images` (dictionary entries
/// after the type, stream data), 50 pt wide each: objects 5…, then the `extra` objects.
fn pdf_with_images(images: &[(String, Vec<u8>)], extra: &[Vec<u8>]) -> Vec<u8> {
    pdf_with(images, extra, "", "")
}

/// [`pdf_with_images`] with `catalog` added to the catalog's entries and `resources` to the
/// page's resources.
fn pdf_with(images: &[(String, Vec<u8>)], extra: &[Vec<u8>], catalog: &str, resources: &str) -> Vec<u8> {
    let mut content = String::from("0 1 0.6 0.2 k 0 80 300 20 re f\n");
    for i in 0..images.len() {
        content.push_str(&format!("q 50 0 0 50 {} 10 cm /Im{i} Do Q\n", 10 + 60 * i));
    }
    pdf_with_content(images, extra, catalog, resources, &content, "")
}

/// [`pdf_with`] with explicit page content, for inline images and graphics-state changes.
fn pdf_with_content(
    images: &[(String, Vec<u8>)],
    extra: &[Vec<u8>],
    catalog: &str,
    resources: &str,
    content: &str,
    xobject_entries: &str,
) -> Vec<u8> {
    let xobjects: String = (0..images.len()).map(|i| format!("/Im{i} {} 0 R ", 5 + i)).collect();
    let mut objs = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog}>>").into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 100] /Resources << /XObject << {xobjects}{xobject_entries}>> {resources}>> /Contents 4 0 R >>")
            .into_bytes(),
        stream("", content.as_bytes()),
    ];
    for (dict, data) in images {
        objs.push(stream(&format!("/Type /XObject /Subtype /Image {dict}"), data));
    }
    objs.extend_from_slice(extra);
    pdf_of(&objs)
}

/// A PDF file of `objs`, numbered from 1, whose catalog is object 1.
fn pdf_of(objs: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut at = vec![];
    for (i, o) in objs.iter().enumerate() {
        at.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for a in at {
        out.extend_from_slice(format!("{a:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
    out
}

/// An image dictionary's entries: `w` × `h` CMYK pixels, with `more`.
fn cmyk_dict(w: u32, h: u32, more: &str) -> String {
    format!("/Width {w} /Height {h} /ColorSpace /DeviceCMYK /BitsPerComponent 8 {more}")
}

const INVERTED: &str = "/Decode [1 0 1 0 1 0 1 0]";

/// An image XObject of a written PDF: its colour space and the components and bytes of its ICC
/// profile, its Decode array, its filter, its stream data and whether it has a soft mask.
#[derive(Debug)]
struct Written {
    space: String,
    icc_n: Option<u8>,
    icc: Option<Vec<u8>>,
    decode: Vec<f32>,
    filter: Option<String>,
    data: Vec<u8>,
    width: u32,
    smask: bool,
}

fn written(pdf: &[u8]) -> Vec<Written> {
    let file = Pdf::new(Arc::new(pdf.to_vec())).unwrap();
    let mut out = vec![];
    for o in file.objects() {
        let Object::Stream(s) = o else { continue };
        let d = s.dict();
        if d.get::<Name<'_>>(b"Subtype").is_none_or(|n| n.as_ref() != b"Image") {
            continue;
        }
        let (space, icc_n, icc) = match (d.get::<Name<'_>>(b"ColorSpace"), d.get::<Array<'_>>(b"ColorSpace")) {
            (Some(n), _) => (n.as_str().to_string(), None, None),
            (_, Some(a)) => {
                let mut it = a.flex_iter();
                let name = it.next::<Name<'_>>().unwrap().as_str().to_string();
                let profile = it.next::<Stream<'_>>();
                let n = profile.as_ref().and_then(|s| s.dict().get::<u8>(b"N"));
                (name, n, profile.map(|s| s.decoded().unwrap().into_owned()))
            }
            _ => (String::new(), None, None),
        };
        out.push(Written {
            space,
            icc_n,
            icc,
            decode: d.get::<Array<'_>>(b"Decode").map(|a| a.iter::<f32>().collect()).unwrap_or_default(),
            filter: d.get::<Name<'_>>(b"Filter").map(|n| n.as_str().to_string()),
            data: s.raw_data().to_vec(),
            width: d.get::<u32>(b"Width").unwrap_or(0),
            smask: d.get::<Stream<'_>>(b"SMask").is_some(),
        });
    }
    out
}

/// The blob each image of `d` shows, in paint order.
fn blobs(d: &Document) -> Vec<&ImageBlob> {
    let NodeKind::Layer { children, .. } = &d.layers[0].kind else { panic!() };
    children
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Image(im) => d.images.get(&im.key),
            _ => None,
        })
        .collect()
}

/// Options with settings `s` (at their standard's version).
fn opts(s: serde_json::Value) -> PdfOptions {
    let settings: PdfSettings = serde_json::from_value(s).unwrap();
    let compatibility = if settings.standard == Standard::None { settings.compatibility } else { settings.standard.version() };
    PdfOptions { settings: PdfSettings { compatibility, ..settings }, created: Some(1_700_000_000), ..Default::default() }
}

fn close(a: &[u8], b: &[u8], tolerance: u8) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.abs_diff(*y) <= tolerance)
}

#[test]
fn a_cmyk_jpeg_passes_through_open_and_every_pdf_export() {
    // The issue's file: a DeviceCMYK JPEG (Adobe's inverted samples, Decode [1 0 …]) beside a
    // DeviceCMYK fill.
    let jpg = cmyk_jpeg(&flat([0, 102, 255, 0], 32 * 16), 32, 16);
    let source = pdf_with_images(&[(cmyk_dict(32, 16, &format!("/Filter /DCTDecode {INVERTED}")), jpg.clone())], &[]);
    let r = import_with_report(&source, &ImportOptions::default()).unwrap();
    assert_eq!(r.document.color_mode, ColorMode::Cmyk);
    let b = blobs(&r.document);
    assert_eq!(b.len(), 1);
    assert_eq!((b[0].mime.as_str(), b[0].bytes.as_slice()), ("image/jpeg", jpg.as_slice()), "the JPEG as it is");
    assert!(b[0].cmyk().unwrap().data.as_chunks::<4>().0.iter().all(|p| close(p, &[0, 102, 255, 0], 2)));
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);

    for (settings, space, icc_n) in [
        (json!({}), "DeviceCMYK", None),
        (json!({"output": {"conversion": "preserveNumbers"}}), "DeviceCMYK", None),
        (json!({"standard": "pdfX1a"}), "DeviceCMYK", None),
        // CMYK in the output intent's profile (the CMYK profile in effect) is DeviceCMYK.
        (json!({"standard": "pdfX3"}), "DeviceCMYK", None),
        (json!({"standard": "pdfX4"}), "DeviceCMYK", None),
        (json!({"output": {"profiles": "all"}}), "ICCBased", Some(4)),
    ] {
        let out = export_with_report(&r.document, &opts(settings.clone())).unwrap();
        let w = written(&out.bytes);
        assert_eq!(w.len(), 1, "{settings}: {w:?}");
        assert_eq!((w[0].space.as_str(), w[0].icc_n), (space, icc_n), "{settings}");
        assert_eq!(w[0].filter.as_deref(), Some("DCTDecode"), "{settings}");
        assert_eq!(w[0].decode, [1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0], "{settings}");
        assert!(w[0].data == jpg, "{settings}: the JPEG data unchanged");
        assert!(out.warnings.iter().all(|w| !w.contains("image")), "{settings}: {:?}", out.warnings);
        // And open again: the same JPEG, carrying the profile it was written in when it was
        // ICC-based.
        // ICC-based, or DeviceCMYK in a PDF/X file, whose output intent's profile it then carries.
        let back = import(&out.bytes).unwrap();
        let blob = blobs(&back)[0];
        let intent = settings.get("standard").is_some().then(|| cms::icc_bytes(&cms::active_settings().cmyk).unwrap().to_vec());
        if let Some(icc) = w[0].icc.clone().or(intent) {
            assert_eq!(blob.mime, "image/jpeg", "{settings}");
            assert_eq!(blob.cmyk(), b[0].cmyk(), "{settings}: the same samples");
            assert_eq!(blob.cmyk_icc_profile().as_deref(), Some(&*icc), "{settings}: the profile it was written in");
        } else {
            assert_eq!(blob.bytes.as_slice(), jpg.as_slice(), "{settings}");
        }
    }
}

#[test]
fn other_cmyk_images_keep_their_ink_amounts() {
    let inks: Vec<u8> = [[0, 0, 0, 0], [255, 0, 0, 0], [10, 20, 30, 40], [0, 102, 255, 0]].concat();
    let z = |data: &[u8]| crate::output::deflate(data).unwrap();
    let inverted: Vec<u8> = inks.iter().map(|v| 255 - v).collect();
    let wide: Vec<u8> = inks.iter().flat_map(|v| (*v as u16 * 257).to_be_bytes()).collect();
    let images = [
        (cmyk_dict(2, 2, "/Filter /FlateDecode"), z(&inks)),
        (cmyk_dict(2, 2, &format!("/Filter /FlateDecode {INVERTED}")), z(&inverted)),
        (cmyk_dict(2, 2, "/Filter /FlateDecode").replace("/BitsPerComponent 8", "/BitsPerComponent 16"), z(&wide)),
        // A CMYK JPEG holding the ink amounts themselves (no Decode array): not Adobe's convention.
        (cmyk_dict(2, 2, "/Filter /DCTDecode"), cmyk_jpeg(&inverted, 2, 2)),
        // ICC-based with four components (object 10: after the page's 4 objects and 5 images).
        (cmyk_dict(2, 2, "/Filter /FlateDecode").replace("/DeviceCMYK", "[/ICCBased 10 0 R]"), z(&inks)),
    ];
    let source = pdf_with_images(&images, &[stream("/N 4", b"")]);
    let r = import_with_report(&source, &ImportOptions::default()).unwrap();
    let b = blobs(&r.document);
    assert_eq!(b.len(), 5, "{:?}", r.warnings);
    for (i, blob) in b.iter().enumerate() {
        assert_eq!(blob.mime, "image/tiff", "image {i}");
        let got = blob.cmyk().unwrap();
        assert_eq!((got.width, got.height), (2, 2));
        let tolerance = if i == 3 { 3 } else { 0 };
        assert!(close(&got.data, &inks, tolerance), "image {i}: {:?}", got.data);
    }
    // Written as CMYK, losslessly: they open with the same ink amounts.
    let out = export_with_report(&r.document, &opts(json!({}))).unwrap();
    let w = written(&out.bytes);
    assert!(!w.is_empty() && w.iter().all(|w| w.space == "DeviceCMYK" && w.decode.is_empty()), "{w:?}");
    let back = import(&out.bytes).unwrap();
    for blob in blobs(&back) {
        assert!(close(&blob.cmyk().unwrap().data, &inks, 3));
    }
}

/// Images whose inks there isn't enough memory for open in RGB with the warning that their samples
/// couldn't be read: CMYK, Indexed over CMYK, a DeviceN of process plates, and one spot ink,
/// Indexed or not. With the memory each needs, they open without it.
#[test]
fn images_without_the_memory_for_their_inks_open_in_rgb_with_a_warning() {
    use crate::import_image::{UNREAD, UNREAD_TINTS};
    let tint = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 1 0] /N 1 >>";
    let gold = format!("[/Separation /Gold /DeviceCMYK {tint}]");
    let plates = "[/DeviceN [/Cyan /Black] /DeviceCMYK 6 0 R]";
    let transform = stream("/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]", b"{ 0 0 3 -1 roll }");
    // (color space, the samples of two pixels, the bytes of the largest buffer, the warning)
    let cases = [
        ("/DeviceCMYK".to_string(), vec![255, 0, 0, 0, 0, 255, 0, 0], 8, UNREAD),
        ("[/Indexed /DeviceCMYK 1 <00FF000000000080>]".to_string(), vec![1, 0], 8, UNREAD),
        (plates.to_string(), vec![255, 0, 0, 255], 8, UNREAD),
        (gold.clone(), vec![255, 0], 2, UNREAD_TINTS),
        (format!("[/Indexed {gold} 1 <00FF>]"), vec![1, 0], 2, UNREAD_TINTS),
    ];
    for (space, data, need, warning) in cases {
        let image = [(format!("/Width 2 /Height 1 /ColorSpace {space} /BitsPerComponent 8"), data)];
        let file = pdf_with_images(&image, std::slice::from_ref(&transform));
        // Read on this thread, which the room is set for.
        let read = |room| vectorcraft_doc::cmyk::with_image_room(room, || crate::import::read(&file, &ImportOptions::default())).unwrap();
        for room in [need - 1, 1] {
            let r = read(room);
            assert_eq!(blobs(&r.document).len(), 1, "{space}: {:?}", r.warnings);
            assert!(!blobs(&r.document)[0].is_cmyk(), "{space}: in RGB");
            assert!(r.warnings.iter().any(|w| w == warning), "{space}, {room} bytes: {:?}", r.warnings);
        }
        let r = read(need);
        assert!(!r.warnings.iter().any(|w| w == warning), "{space}: {:?}", r.warnings);
        assert_eq!(blobs(&r.document)[0].is_cmyk(), warning == UNREAD, "{space}: its inks, or the tints of one");
    }
}

#[test]
fn cmyk_images_with_odd_samples_open_in_rgb_with_a_warning() {
    let four_bits = cmyk_dict(2, 2, "").replace("/BitsPerComponent 8", "/BitsPerComponent 4");
    let r = import_with_report(&pdf_with_images(&[(four_bits, vec![0x0F; 8])], &[]), &ImportOptions::default()).unwrap();
    assert_eq!(blobs(&r.document)[0].mime, "image/png");
    assert!(r.warnings.iter().any(|w| w == crate::import_image::UNREAD), "{:?}", r.warnings);
}

/// An Indexed image whose palette is CMYK, or whose base is a DeviceN of process plates, opens in
/// CMYK with each pixel's palette entry: the palette in a string or a compressed stream with a
/// predictor, 8 bits a sample or packed in fewer, and a Decode array that runs the index
/// backwards. An ICC-based base's profile is kept. An Indexed image with an RGB palette still
/// opens in RGB.
#[test]
fn indexed_images_with_a_cmyk_or_process_palette_keep_their_inks() {
    let entries = [[255, 0, 0, 0], [0, 255, 255, 0], [0, 0, 0, 128], [51, 102, 0, 26]];
    let hex: String = entries.concat().iter().map(|v| format!("{v:02X}")).collect();
    let indexed = |space: &str, bpc: u8, more: &str| format!("/Width 2 /Height 2 /ColorSpace {space} /BitsPerComponent {bpc} {more}");
    // Objects 5 to 9 are the images; 10 the palette stream, 11 the profile, 12 the tint transform.
    let images = [
        (indexed(&format!("[/Indexed /DeviceCMYK 3 <{hex}>]"), 8, ""), vec![0, 1, 2, 3]),
        // Two pixels of 2 bits in each row's byte.
        (indexed("[/Indexed /DeviceCMYK 3 10 0 R]", 2, ""), vec![0b0001_0000, 0b1011_0000]),
        (indexed(&format!("[/Indexed [/ICCBased 11 0 R] 3 <{hex}>]"), 8, "/Decode [255 0]"), vec![255, 254, 253, 252]),
        // Cyan and Black; one bit a pixel: entries 1, 0, then 0, 1.
        (indexed("[/Indexed [/DeviceN [/Cyan /Black] /DeviceCMYK 12 0 R] 1 <FF000080>]", 1, ""), vec![0b1000_0000, 0b0100_0000]),
        (indexed("[/Indexed /DeviceRGB 1 <FF00000000FF>]", 8, ""), vec![0, 1, 1, 0]),
    ];
    let icc = cmyk_profile(|_| {});
    let tint = "{ 0 0 3 -1 roll }";
    // The palette stream compressed with a PNG predictor: a tag byte before each entry's four.
    let tagged: Vec<u8> = entries.iter().flat_map(|e| [0].into_iter().chain(*e)).collect();
    let lookup = stream("/Filter /FlateDecode /DecodeParms << /Predictor 12 /Columns 4 >>", &crate::output::deflate(&tagged).unwrap());
    let extra = [lookup, stream("/N 4", &icc), stream("/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]", tint.as_bytes())];
    let r = import_with_report(&pdf_with_images(&images, &extra), &ImportOptions::default()).unwrap();
    let b = blobs(&r.document);
    assert_eq!(b.len(), 5, "{:?}", r.warnings);
    let palette = entries.concat();
    for (i, want) in [
        (0, palette.clone()),
        (1, palette.clone()),
        (2, palette.clone()),
        (3, [[0, 0, 0, 128], [255, 0, 0, 0], [255, 0, 0, 0], [0, 0, 0, 128]].concat()),
    ] {
        assert_eq!(b[i].mime, "image/tiff", "image {i}: {:?}", r.warnings);
        assert_eq!(b[i].cmyk().unwrap().data, want, "image {i}");
    }
    assert_eq!(b[2].cmyk_icc_profile().as_deref(), Some(icc.as_slice()), "the ICC-based base's profile");
    assert_eq!(b[0].cmyk_icc_profile(), None, "DeviceCMYK without an output intent");
    assert_eq!(b[4].mime, "image/png", "an RGB palette");
    assert!(!r.warnings.iter().any(|w| w == crate::import_image::UNREAD), "{:?}", r.warnings);
    // Written as CMYK, they open with the same inks.
    let back = import(&export_with_report(&r.document, &opts(json!({}))).unwrap().bytes).unwrap();
    assert_eq!(blobs(&back)[0].cmyk().unwrap().data, palette);
}

/// An Indexed image over DeviceCMYK in a file with a PDF/X output intent of CMYK opens tagged with
/// the intent's profile, as a DeviceCMYK image does.
#[test]
fn an_indexed_device_cmyk_image_takes_the_output_intent() {
    let intent = cmyk_profile(|_| {});
    let image = [("/Width 2 /Height 1 /ColorSpace [/Indexed /DeviceCMYK 1 <00FF000000000080>] /BitsPerComponent 8".to_string(), vec![1, 0])];
    let pdfx = "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (Test) /DestOutputProfile 6 0 R >>] ";
    let d = import(&pdf_with(&image, &[stream("/N 4", &intent)], pdfx, "")).unwrap();
    let b = blobs(&d);
    assert_eq!(b[0].cmyk().unwrap().data, [0, 0, 0, 128, 0, 255, 0, 0]);
    assert_eq!(b[0].cmyk_icc_profile().as_deref(), Some(intent.as_slice()));
}

/// An Indexed image's index past `hival` takes the last entry, a fractional one rounds to the
/// nearest, and a lookup table longer than `hival` + 1 entries gives only its first ones.
#[test]
fn an_indexed_cmyk_image_clamps_and_rounds_its_indices() {
    // Two bits a sample, 0 to 3, read through Decode [0 2.4] as 0, 0.8, 1.6 and 2.4; hival is 1.
    let image = [(
        "/Width 4 /Height 1 /ColorSpace [/Indexed /DeviceCMYK 1 <FF00000000FF00000000FF00>] /BitsPerComponent 2 /Decode [0 2.4]".to_string(),
        vec![0b0001_1011],
    )];
    let r = import_with_report(&pdf_with_images(&image, &[]), &ImportOptions::default()).unwrap();
    let b = blobs(&r.document);
    assert_eq!(b[0].cmyk().unwrap().data, [[255, 0, 0, 0], [0, 255, 0, 0], [0, 255, 0, 0], [0, 255, 0, 0]].concat(), "{:?}", r.warnings);
}

/// An Indexed image over a CMYK base whose palette or samples can't be read as the format writes
/// them (a table, string or stream, shorter than its entries, a `hival` that isn't a number or
/// isn't an integer from 0 to 255, 16 bits a sample or a BitsPerComponent that isn't a small integer,
/// fewer samples than its rows) opens without its inks and with a warning.
#[test]
fn indexed_cmyk_images_that_cant_be_read_open_in_rgb_with_a_warning() {
    let palette = "<00FF000000000080>";
    let cases = [
        ("[/Indexed /DeviceCMYK 1 <00FF0000>]".to_string(), 8, 1, vec![1, 0]),
        (format!("[/Indexed /DeviceCMYK 1.5 {palette}]"), 8, 1, vec![1, 0]),
        ("[/Indexed /DeviceCMYK 300 <00FF0000>]".to_string(), 8, 1, vec![1, 0]),
        ("[/Indexed /DeviceCMYK 1 6 0 R]".to_string(), 8, 1, vec![1, 0]),
        (format!("[/Indexed /DeviceCMYK /One {palette}]"), 8, 1, vec![1, 0]),
        (format!("[/Indexed /DeviceCMYK 1 {palette}]"), 16, 1, vec![0, 1, 0, 0]),
        (format!("[/Indexed /DeviceCMYK 1 {palette}]"), 300, 1, vec![1, 0]),
        (format!("[/Indexed /DeviceCMYK 1 {palette}]"), 8, 2, vec![1, 0]),
        // Process plates whose palette is shorter than its two entries of two colorants.
        ("[/Indexed [/DeviceN [/Cyan /Black] /DeviceCMYK 7 0 R] 1 <FF00>]".to_string(), 8, 1, vec![1, 0]),
    ];
    // Object 6: a lookup stream of one entry where two are needed; 7: the tint transform.
    let extra = [stream("", &[0, 255, 0, 0]), stream("/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]", b"{ 0 0 3 -1 roll }")];
    for (space, bpc, height, data) in cases {
        let image = [(format!("/Width 2 /Height {height} /ColorSpace {space} /BitsPerComponent {bpc}"), data)];
        let r = import_with_report(&pdf_with_images(&image, &extra), &ImportOptions::default()).unwrap();
        assert!(blobs(&r.document).iter().all(|b| b.mime != "image/tiff"), "{space} {bpc} {height}");
        assert!(r.warnings.iter().any(|w| w == crate::import_image::UNREAD), "{space} {bpc} {height}: {:?}", r.warnings);
    }
}

/// An opacity mask's image: its blob and pixel size.
type MaskImage<'d> = (&'d ImageBlob, u32, u32);

/// The image nodes on the first layer: each one's blob and its opacity mask's image, if it has one.
fn masked(d: &Document) -> Vec<(&ImageBlob, Option<MaskImage<'_>>)> {
    let NodeKind::Layer { children, .. } = &d.layers[0].kind else { panic!() };
    children
        .iter()
        .filter_map(|n| {
            let NodeKind::Image(im) = &n.kind else { return None };
            let mask = n.extras().mask.as_ref().map(|m| match &m.art.kind {
                NodeKind::Image(a) => (&d.images[&a.key], a.width, a.height),
                other => panic!("mask art is an image: {other:?}"),
            });
            Some((&d.images[&im.key], mask))
        })
        .collect()
}

#[test]
fn masked_cmyk_images_keep_their_inks_and_carry_the_mask_as_an_opacity_mask() {
    let inks = flat([0, 102, 255, 0], 4);
    let z = |data: &[u8]| crate::output::deflate(data).unwrap();
    // Object 6 (the first after the two images): a soft mask; image 2 a colour key masking its
    // first two pixels.
    let smask = stream("/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8", &[255, 128, 255, 128]);
    let keyed: Vec<u8> = [[10, 20, 30, 40], [10, 20, 30, 40], [0, 102, 255, 0], [0, 102, 255, 0]].concat();
    let images = [
        (cmyk_dict(2, 2, "/SMask 7 0 R /Filter /FlateDecode"), z(&inks)),
        (cmyk_dict(2, 2, "/Mask [10 10 20 20 30 30 40 40] /Filter /FlateDecode"), z(&keyed)),
    ];
    let source = pdf_with_images(&images, &[smask]);
    let r = import_with_report(&source, &ImportOptions::default()).unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let m = masked(&r.document);
    assert_eq!(m.len(), 2);
    for ((blob, mask), (want, alpha)) in m.iter().zip([(&inks, [255, 128, 255, 128]), (&keyed, [0, 0, 255, 255])]) {
        assert_eq!(blob.mime, "image/tiff");
        assert!(close(&blob.cmyk().unwrap().data, want, 0), "the inks as they were");
        let (mblob, mw, mh) = mask.expect("an opacity mask");
        assert_eq!((mw, mh), (2, 2));
        let grey = craft_image_codecs::decode(&mblob.bytes)
            .map(|__cimg| {
                let (__w, __h) = __cimg.dimensions();
                match (__cimg.layout(), __cimg.sample_type()) {
                    (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                        image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                    }
                    (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                        image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                    }
                    (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                        image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                    }
                    _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
                }
            })
            .unwrap()
            .to_luma8();
        assert_eq!(grey.into_raw(), alpha, "the mask's values");
    }
    // The mask art covers the image exactly.
    let NodeKind::Layer { children, .. } = &r.document.layers[0].kind else { panic!() };
    let img = children.iter().find(|n| matches!(n.kind, NodeKind::Image(_))).unwrap();
    assert_eq!(img.geometric_bounds(), img.extras().mask.as_ref().unwrap().art.geometric_bounds());
    // Written as CMYK with the mask in grey; it opens with the same inks.
    let out = export_with_report(&r.document, &opts(json!({}))).unwrap();
    let w = written(&out.bytes);
    assert!(w.iter().filter(|w| w.space == "DeviceCMYK").count() == 2 && w.iter().any(|w| w.space == "DeviceGray"), "{w:?}");
    let back = import_with_report(&out.bytes, &ImportOptions::default()).unwrap();
    let inked: Vec<Vec<u8>> = all_images(&back.document).iter().filter_map(|b| b.cmyk()).map(|i| i.data).collect();
    assert!(inked.iter().any(|d| close(d, &inks, 3)) && inked.iter().any(|d| close(d, &keyed, 3)), "{:?}", back.warnings);
    // A mask that hides nothing adds none.
    let opaque = stream("/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8", &[255; 4]);
    let r = import_with_report(
        &pdf_with_images(&[(cmyk_dict(2, 2, "/SMask 6 0 R /Filter /FlateDecode"), z(&inks))], &[opaque]),
        &ImportOptions::default(),
    )
    .unwrap();
    assert!(masked(&r.document)[0].1.is_none());
}

/// A masked CMYK image drawn twice, at two sizes, carries its opacity mask both times: the same
/// mask image, fitted to each drawing. Drawn twice with a mask that hides nothing, it has no mask
/// either time.
#[test]
fn a_masked_cmyk_image_drawn_twice_keeps_its_mask_both_times() {
    let z = |data: &[u8]| crate::output::deflate(data).unwrap();
    let file = |mask: &[u8]| {
        let content = "q 50 0 0 50 10 10 cm /Im0 Do Q q 30 0 0 20 100 40 cm /Im0 Do Q";
        pdf_of(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 100] /Resources << /XObject << /Im0 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
            stream("", content.as_bytes()),
            stream(
                &format!("/Type /XObject /Subtype /Image {}", cmyk_dict(2, 2, "/SMask 6 0 R /Filter /FlateDecode")),
                &z(&flat([0, 102, 255, 0], 4)),
            ),
            stream("/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8", mask),
        ])
    };
    let images = |d: &Document| {
        let NodeKind::Layer { children, .. } = &d.layers[0].kind else { panic!() };
        children.iter().filter(|n| matches!(n.kind, NodeKind::Image(_))).cloned().collect::<Vec<_>>()
    };
    let r = import_with_report(&file(&[255, 128, 255, 128]), &ImportOptions::default()).unwrap();
    let drawn = images(&r.document);
    assert_eq!(drawn.len(), 2);
    let mut keys = vec![];
    for n in &drawn {
        let mask = n.extras().mask.as_ref().expect("an opacity mask on each drawing");
        let NodeKind::Image(a) = &mask.art.kind else { panic!("mask art is an image: {:?}", mask.art.kind) };
        assert_eq!((a.width, a.height), (2, 2));
        assert!(near(n.geometric_bounds(), mask.art.geometric_bounds()), "{:?} {:?}", n.geometric_bounds(), mask.art.geometric_bounds());
        keys.push(a.key.clone());
    }
    assert_eq!(keys[0], keys[1], "one mask image");
    assert!(drawn[0].geometric_bounds() != drawn[1].geometric_bounds(), "two sizes");
    let r = import_with_report(&file(&[255; 4]), &ImportOptions::default()).unwrap();
    let drawn = images(&r.document);
    assert_eq!(drawn.len(), 2);
    assert!(drawn.iter().all(|n| n.extras().mask.is_none()), "a mask that hides nothing adds none, either time");
}

fn near(a: Option<Rect>, b: Option<Rect>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 1e-6),
        _ => false,
    }
}

/// Every image blob a document's art uses (mask art included).
fn all_images(d: &Document) -> Vec<&ImageBlob> {
    let mut keys = vec![];
    d.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            keys.push(im.key.clone());
        }
        if let Some(m) = &n.extras().mask {
            m.art.walk(&mut |a| {
                if let NodeKind::Image(im) = &a.kind {
                    keys.push(im.key.clone());
                }
            });
        }
    });
    keys.iter().filter_map(|k| d.images.get(k)).collect()
}

/// A document with CMYK image `blob` of `w` × `h` pixels placed 40 pt wide.
fn image_doc(blob: ImageBlob, w: u32, h: u32) -> Document {
    let mut d = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
    d.images.insert("img".into(), blob);
    let image = ImageObject {
        key: "img".into(),
        width: w,
        height: h,
        xf: Affine::scale(40.0 / w as f64),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

/// The colorants and samples of each DeviceN image in `pdf`.
fn device_n_images(pdf: &[u8]) -> Vec<(Vec<String>, Vec<u8>)> {
    let mut found = vec![];
    for o in Pdf::new(Arc::new(pdf.to_vec())).unwrap().objects() {
        let Object::Stream(s) = o else { continue };
        if s.dict().get::<Name<'_>>(b"Subtype").is_none_or(|n| n.as_ref() != b"Image") {
            continue;
        }
        let Some(space) = s.dict().get::<Array<'_>>(b"ColorSpace") else { continue };
        let mut entries = space.flex_iter();
        if entries.next::<Name<'_>>().is_some_and(|n| n.as_ref() == b"DeviceN") {
            let names = entries.next::<Array<'_>>().unwrap().iter::<Name<'_>>().map(|n| n.as_str().to_string()).collect();
            found.push((names, s.decoded().unwrap().into_owned()));
        }
    }
    found
}

/// A composite PDF file writes an image with spot plates in the process inks and the spot inks it
/// has. A plate without a spot swatch prints as its process equivalent. A PDF/A file, and one in
/// RGB, have the image's composite colors, with a warning when a spot ink is lost.
#[test]
fn a_composite_pdf_keeps_the_spot_plates_of_an_image() {
    use vectorcraft_doc::separated::{InkPlate, Separated};
    let plate = |name: &str, cmyk: [f32; 4], data: [u8; 2]| InkPlate { name: name.into(), cmyk, data: data.to_vec() };
    let plates = vec![
        plate("Cyan", [0.0; 4], [255, 0]),
        plate("Spot Orange", [0.0, 0.6, 1.0, 0.0], [128, 0]),
        plate("Spot Gray", [0.0, 0.0, 0.0, 1.0], [0, 255]),
    ];
    let mut d = image_doc(ImageBlob::separated_tiff(&Separated::new(2, 1, plates).unwrap(), None, &[]).unwrap(), 2, 1);
    // The DeviceN images, and whether a warning says that spot plates were left out.
    let written = |d: &Document, settings: serde_json::Value| {
        let out = export_with_report(d, &opts(settings)).unwrap();
        let warns = out.warnings.iter().any(|w| w.starts_with("the spot plates of images are written in their composite colors"));
        (device_n_images(&out.bytes), warns)
    };
    let without = [json!({"standard": "pdfA2b"}), json!({"output": {"conversion": "destination", "destination": SRGB}})];
    for settings in std::iter::once(&json!({})).chain(&without) {
        assert_eq!(written(&d, settings.clone()), (vec![], false), "no spot swatches: {settings}");
    }
    d.swatches.push(Swatch { name: "Spot Orange".into(), paint: Paint::solid(Color::cmyk(0.0, 0.6, 1.0, 0.0)), global: true, spot: true });
    let names = ["Cyan", "Black", "Spot Orange"].map(String::from).to_vec();
    assert_eq!(written(&d, json!({})), (vec![(names, vec![255, 0, 128, 0, 255, 0])], false));
    for settings in &without {
        assert_eq!(written(&d, settings.clone()), (vec![], true), "{settings}");
    }
}

/// An image with more inks than a DeviceN color space holds is written in its composite colors, with
/// a warning.
#[test]
fn a_composite_pdf_warns_of_an_image_with_too_many_spot_plates() {
    use vectorcraft_doc::separated::{InkPlate, Separated};
    for (count, kept) in [(32, true), (33, false)] {
        let name = |i: usize| format!("Ink {i}");
        let plates = (0..count).map(|i| InkPlate { name: name(i), cmyk: [0.0, 0.6, 1.0, 0.0], data: vec![128, 0] }).collect();
        let mut d = image_doc(ImageBlob::separated_tiff(&Separated::new(2, 1, plates).unwrap(), None, &[]).unwrap(), 2, 1);
        let paint = Paint::solid(Color::cmyk(0.0, 0.6, 1.0, 0.0));
        d.swatches.extend((0..count).map(|i| Swatch { name: name(i), paint: paint.clone(), global: true, spot: true }));
        let out = export_with_report(&d, &opts(json!({}))).unwrap();
        assert_eq!(device_n_images(&out.bytes).len(), usize::from(kept), "{count} spot plates");
        assert_eq!(out.warnings.iter().any(|w| w.contains("share a DeviceN color space")), !kept, "{count} spot plates: {:?}", out.warnings);
    }
}

/// An image whose inks take more bytes together than an image may is written in its composite colors,
/// with a warning. One at that limit keeps its spot plate.
#[test]
fn a_composite_pdf_warns_of_an_image_whose_spot_plates_are_too_large() {
    use crate::images::TEST_MAX_COLOR_BYTES;
    use vectorcraft_doc::separated::{InkPlate, Separated};
    let plate = |name: &str, cmyk: [f32; 4], data: [u8; 2]| InkPlate { name: name.into(), cmyk, data: data.to_vec() };
    let plates = vec![plate("Cyan", [1.0, 0.0, 0.0, 0.0], [255, 0]), plate("Ink", [0.0, 0.6, 1.0, 0.0], [128, 0])];
    let separated = Separated::new(2, 1, plates).unwrap();
    let mut d = image_doc(ImageBlob::separated_tiff(&separated, None, &[]).unwrap(), 2, 1);
    d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::cmyk(0.0, 0.6, 1.0, 0.0)), global: true, spot: true });
    // Two pixels of two inks take four bytes.
    for (bytes, space) in [(4, "DeviceN"), (3, "DeviceCMYK")] {
        let old = TEST_MAX_COLOR_BYTES.replace(bytes);
        let out = export_with_report(&d, &opts(json!({})));
        TEST_MAX_COLOR_BYTES.set(old);
        let out = out.unwrap();
        let images: Vec<_> = written(&out.bytes).into_iter().map(|w| (w.space, w.width)).collect();
        assert_eq!(images, [(space.to_string(), 2)], "{bytes} bytes");
        let lost = space == "DeviceCMYK";
        let warned = out.warnings.iter().any(|w| w.starts_with("the spot plates of an image") && w.contains("are too large"));
        assert_eq!(warned, lost, "{bytes} bytes: {:?}", out.warnings);
        if lost {
            let back = import(&out.bytes).unwrap();
            assert_eq!(blobs(&back)[0].cmyk().unwrap().data, separated.composite().data);
        }
    }
}

/// A separated image with a gray opacity mask on its pixel grid, with an unmasked copy when requested.
fn masked_spot_image_doc(data: [u8; 2], unmasked: bool) -> Document {
    use vectorcraft_doc::separated::{InkPlate, Separated};
    let cyan = InkPlate { name: "Cyan".into(), cmyk: [1.0, 0.0, 0.0, 0.0], data: vec![255, 0] };
    let ink = InkPlate { name: "Ink".into(), cmyk: [0.0, 0.6, 1.0, 0.0], data: data.to_vec() };
    let blob = ImageBlob::separated_tiff(&Separated::new(2, 1, vec![cyan, ink]).unwrap(), None, &[]).unwrap();
    let mut d = image_doc(blob, 2, 1);
    d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::cmyk(0.0, 0.6, 1.0, 0.0)), global: true, spot: true });
    d.images.insert("mask".into(), ImageBlob::png(png(image::GrayImage::from_raw(2, 1, vec![255, 128]).unwrap())));
    let NodeKind::Layer { children, .. } = &d.layers[0].kind else { panic!("a layer") };
    let id = children[0].id;
    let image = children[0].kind.clone();
    let mut art = image.clone();
    let NodeKind::Image(im) = &mut art else { panic!("an image") };
    im.key = "mask".into();
    let mask = vectorcraft_doc::OpacityMask::new(Node::new(d.alloc_id(), art), true);
    let n = Node::new(d.alloc_id(), image).with_mask(Some(Box::new(mask)));
    if !unmasked {
        d.remove(id).unwrap();
    }
    d.insert(d.default_layer(), usize::from(unmasked), n).unwrap();
    d
}

/// An image with an opacity mask of its own pixels keeps its spot plate, with the mask as its soft
/// mask, as the same image without the mask does. One whose plate has no ink is written in its process
/// inks.
#[test]
fn a_composite_pdf_keeps_the_spot_plate_of_a_masked_image() {
    for (data, inked) in [([128, 255], true), ([0, 0], false)] {
        let d = masked_spot_image_doc(data, true);
        let out = export_with_report(&d, &opts(json!({}))).unwrap();
        let space = if inked { "DeviceN" } else { "DeviceCMYK" };
        let images = written(&out.bytes);
        let mut masks: Vec<bool> = images.iter().filter(|w| w.space == space).map(|w| w.smask).collect();
        masks.sort_unstable();
        assert_eq!(masks, [false, true], "both images in {space}: {images:?}");
        let plated = (["Cyan", "Ink"].map(String::from).to_vec(), vec![255, 128, 0, 255]);
        assert_eq!(device_n_images(&out.bytes), vec![plated; if inked { 2 } else { 0 }]);
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    }
}

/// A masked image whose spot plates are too large keeps its soft mask and prints in process colors.
#[test]
fn a_composite_pdf_warns_of_a_masked_image_whose_spot_plates_are_too_large() {
    use crate::images::TEST_MAX_COLOR_BYTES;

    let d = masked_spot_image_doc([128, 255], false);
    let options = opts(json!({}));
    let old = TEST_MAX_COLOR_BYTES.replace(3);
    let out = export_with_report(&d, &options);
    TEST_MAX_COLOR_BYTES.set(old);
    let out = out.unwrap();
    let images: Vec<_> = written(&out.bytes).into_iter().filter(|w| w.space != "DeviceGray").map(|w| (w.space, w.smask)).collect();
    assert_eq!(images, [("DeviceCMYK".to_string(), true)]);
    assert_eq!(cmyk_smasks(&out.bytes), [Some(vec![255, 128])]);
    assert_eq!(
        out.warnings,
        ["the spot plates of an image that can't be read, are too large or don't share a DeviceN color space are written in process colors"]
    );
}

/// An opacity mask masks by the brightness of an image's composite colors, so an image in one has no spot
/// plate there, with or without an opacity mask of its own pixels. The same image on the page keeps its
/// plate, whichever is drawn first.
#[test]
fn an_image_with_a_spot_plate_is_in_its_composite_colors_in_an_opacity_mask() {
    use vectorcraft_doc::OpacityMask;
    use vectorcraft_doc::separated::{InkPlate, Separated};
    for (own_mask, masked_first) in [(false, false), (false, true), (true, false), (true, true)] {
        let ink = InkPlate { name: "Ink".into(), cmyk: [0.0, 0.6, 1.0, 0.0], data: vec![128, 255] };
        let blob = ImageBlob::separated_tiff(&Separated::new(2, 1, vec![ink]).unwrap(), None, &[]).unwrap();
        let mut d = image_doc(blob, 2, 1);
        d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::cmyk(0.0, 0.6, 1.0, 0.0)), global: true, spot: true });
        d.images.insert("mask".into(), ImageBlob::png(png(image::GrayImage::from_raw(2, 1, vec![255, 128]).unwrap())));
        let mut image = Node::clone(&d.layers[0].children().unwrap()[0]);
        if own_mask {
            let mut alpha = image.clone();
            let NodeKind::Image(im) = &mut alpha.kind else { panic!("an image") };
            im.key = "mask".into();
            image = image.with_mask(Some(Box::new(OpacityMask::new(alpha, true))));
        }
        let magenta = Appearance::basic(Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), Paint::None, 0.0);
        let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)), magenta);
        let masked = square.with_mask(Some(Box::new(OpacityMask::new(image.clone(), true))));
        let NodeKind::Layer { children, .. } = &mut Arc::make_mut(&mut d.layers[0]).kind else { panic!("a layer") };
        *children = if masked_first { [masked, image] } else { [image, masked] }.map(Arc::new).to_vec();

        let out = export_with_report(&d, &opts(json!({}))).unwrap();
        let colored = written(&out.bytes).into_iter().filter(|w| w.space != "DeviceGray");
        let mut found: Vec<(String, bool)> = colored.map(|w| (w.space, w.smask)).collect();
        found.sort_unstable();
        let case = format!("a mask of its own: {own_mask}, the masked object first: {masked_first}");
        assert_eq!(found, ["DeviceCMYK", "DeviceN"].map(|space| (space.to_string(), own_mask)), "{case}");
        assert!(out.warnings.is_empty(), "{case}: {:?}", out.warnings);
    }
}

#[test]
fn profiled_psd_print_separations_convert_process_inks_and_keep_named_spots() {
    use vectorcraft_color::cms::{Cms, ColorSettings, Intent, PROCESS_PLATES};
    use vectorcraft_doc::separated::{InkPlate, Separated};

    let fallback = [0.8, 0.6, 0.0, 0.1];
    let plate = |name: &str, cmyk, data| InkPlate { name: name.into(), cmyk, data };
    let s = Separated::new(
        4,
        1,
        vec![
            plate("Cyan", [0.0; 4], vec![255, 255, 0, 0]),
            plate("Process Spot", [0.0; 4], vec![255, 0, 255, 0]),
            plate("Named Ink", [0.0; 4], vec![0, 128, 0, 64]),
        ],
    )
    .unwrap()
    .with_psd_equivalents(vec![("Process Spot".into(), fallback), ("Named Ink".into(), [0.0; 4])]);
    let profile = cms::icc_bytes(GENERIC_CMYK).unwrap();
    let mut d = image_doc(ImageBlob::psd_separated_tiff(&s, None, None, Some(&profile)).unwrap(), 4, 1);
    d.color_profiles.cmyk = Some(DEVICE_CMYK.into());
    d.swatches.push(Swatch { name: "Named Ink".into(), paint: Paint::solid(Color::BLACK), global: true, spot: true });
    let source = Cms::new(&ColorSettings::default()).unwrap().with_cmyk_icc(&profile).unwrap();
    let dest = Cms::new(&ColorSettings { cmyk: cms::FOGRA52_CMYK.into(), ..Default::default() }).unwrap();
    let samples = |d: &Document, profile: &str, preserve_numbers| {
        let settings: PrintSettings =
            serde_json::from_value(json!({"output":{"mode":"separations"},"color":{"profile":profile,"preserveNumbers":preserve_numbers}})).unwrap();
        let plan = plan(d, &PrintOptions { settings, ..Default::default() }).unwrap();
        plan.sheets
            .iter()
            .map(|sheet| {
                let name = &sheet.ink.as_ref().unwrap().name;
                let image = plan.plates[sheet.plate.unwrap()].images["img"].coverage().unwrap();
                (name.clone(), image.2)
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let original = samples(&d, DEVICE_CMYK, true);
    // With no CMYK printer profile, a tagged PSD still separates into the document space.
    let explicit = samples(&d, DEVICE_CMYK, false);
    assert_ne!(explicit, original);
    assert_eq!(samples(&d, "", false), explicit);
    assert_eq!(samples(&d, cms::SRGB, false), explicit);
    assert_eq!(samples(&d, "", true), original);
    let equal_profile = samples(&d, GENERIC_CMYK, false);
    let converted = samples(&d, cms::FOGRA52_CMYK, false);
    let byte = |v: f32| (v * 255.0).round() as u8;
    for (index, name) in PROCESS_PLATES.iter().enumerate() {
        assert_eq!(original[*name], equal_profile[*name]);
        // Process and converted-spot coverage overlap in the first pixel and appear alone in the
        // next two. The last pixel has only the named spot and must stay clear on process plates.
        let mixed = [[1.0, 0.6, 0.0, 0.1], [1.0, 0.0, 0.0, 0.0], fallback, [0.0; 4]];
        for (pixel, [c, m, y, k]) in mixed.into_iter().enumerate() {
            assert_eq!(original[*name][pixel], byte(mixed[pixel][index]));
            let want = source.inks_in(&dest, &Color::cmyk(c, m, y, k), Intent::RelativeColorimetric);
            assert!(converted[*name][pixel].abs_diff(byte(want[index])) <= 10, "{name}, pixel {pixel}: {converted:?}");
        }
    }
    assert_ne!(converted, original);
    for samples in [original, equal_profile, converted] {
        assert_eq!(samples["Named Ink"], [0, 128, 0, 64]);
    }

    // When the PSD and document already share a profile, an RGB process swatch must still
    // separate in that profile before its coverage is combined with the PSD's process planes.
    d.color_profiles.cmyk = Some(GENERIC_CMYK.into());
    let color = Color::rgb(0.25, 0.5, 0.75);
    d.swatches.push(Swatch { name: "Process Spot".into(), paint: Paint::solid(color), global: false, spot: false });
    let preserved = samples(&d, cms::FOGRA52_CMYK, true);
    let document = Cms::new(&ColorSettings::default()).unwrap();
    for (i, ink) in PROCESS_PLATES.iter().enumerate() {
        assert_eq!(preserved[*ink][2], byte(document.to_cmyk(&color, Intent::RelativeColorimetric)[i]));
    }
}

#[test]
fn a_composite_pdf_warns_of_unreadable_image_plates_with_a_spot_swatch() {
    use vectorcraft_doc::separated::{InkPlate, Separated};
    let plate = InkPlate { name: "Ink".into(), cmyk: [0.0, 0.6, 1.0, 0.0], data: vec![128, 0] };
    let separated = Separated::new(2, 1, vec![plate]).unwrap();
    let whole = ImageBlob::separated_tiff(&separated, None, &[]).unwrap();
    let blob = ImageBlob::new("image/tiff", vectorcraft_testkit::tiff::with_damaged_strips(&whole.bytes, &[1]));
    assert_eq!(blob.spot_plates(), [(String::from("Ink"), [0.0, 0.6, 1.0, 0.0])]);
    assert!(blob.separated().is_none());
    assert_eq!(blob.cmyk().unwrap().data, separated.composite().data);

    let mut d = image_doc(blob, 2, 1);
    let warns = |d: &Document| {
        let out = export_with_report(d, &opts(json!({}))).unwrap();
        out.warnings.iter().any(|w| {
            w == "the spot plates of an image that can't be read, are too large or don't share a DeviceN color space are written in process colors"
        })
    };
    assert!(!warns(&d));
    d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::cmyk(0.0, 0.6, 1.0, 0.0)), global: true, spot: true });
    assert!(warns(&d));
}

#[test]
fn an_untagged_spot_psd_uses_the_print_destination_only_when_asked() {
    use vectorcraft_color::cms::PROCESS_PLATES;
    use vectorcraft_doc::separated::{InkPlate, Separated};

    let s = Separated::new(
        2,
        1,
        vec![
            InkPlate { name: "Cyan".into(), cmyk: [0.0; 4], data: vec![255, 0] },
            InkPlate { name: "Varnish".into(), cmyk: [0.0; 4], data: vec![140, 255] },
        ],
    )
    .unwrap();
    let mut d = image_doc(ImageBlob::psd_separated_tiff(&s, None, None, None).unwrap(), 2, 1);
    d.color_profiles.cmyk = Some(GENERIC_CMYK.into());
    d.swatches.push(Swatch { name: "Varnish".into(), paint: Paint::solid(Color::WHITE), global: true, spot: true });
    let samples = |profile: &str, preserve_numbers| {
        let settings = serde_json::from_value(json!({
            "output": {"mode": "separations"}, "color": {"profile": profile, "preserveNumbers": preserve_numbers}
        }))
        .unwrap();
        let p = plan(&d, &PrintOptions { settings, ..Default::default() }).unwrap();
        p.sheets
            .iter()
            .map(|sheet| {
                let name = &sheet.ink.as_ref().unwrap().name;
                let coverage = p.plates[sheet.plate.unwrap()].images["img"].coverage().unwrap().2;
                (name.clone(), coverage)
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let original = samples(GENERIC_CMYK, false);
    assert_eq!(samples(DEVICE_CMYK, true), original);
    let converted = samples(DEVICE_CMYK, false);
    assert_ne!(converted, original);
    assert_eq!(converted["Varnish"], [140, 255]);
    for name in PROCESS_PLATES {
        assert_eq!(converted[name][1], 0, "blank process pixel stays clear on {name}");
    }
}

/// An image placed from a DCS file prints each of its plates on its own ink: a spot plate on its
/// spot ink's plate, or as its process equivalent when spots print as process. Its composite, the
/// CMYK samples every other reader sees, never prints on a separation.
#[test]
fn a_dcs_image_prints_each_plate_on_its_own_ink() {
    use vectorcraft_doc::separated::{InkPlate, Separated};
    let plate = |name: &str, cmyk: [f32; 4], data: [u8; 2]| InkPlate { name: name.into(), cmyk, data: data.to_vec() };
    let s = Separated::new(2, 1, vec![plate("Cyan", [0.0; 4], [255, 0]), plate("Spot Orange", [0.0, 0.6, 1.0, 0.0], [128, 0])]).unwrap();
    let mut d = image_doc(ImageBlob::separated_tiff(&s, None, &[]).unwrap(), 2, 1);
    d.swatches.push(Swatch { name: "Spot Orange".into(), paint: Paint::solid(Color::cmyk(0.0, 0.6, 1.0, 0.0)), global: true, spot: true });
    let plates = |spots_to_process: bool| {
        let settings: PrintSettings = serde_json::from_value(json!({"output": {"mode": "separations", "spotsToProcess": spots_to_process}})).unwrap();
        let names: Vec<String> = print_inks(&d, &settings).0.into_iter().map(|i| i.name).collect();
        let job = plan(&d, &PrintOptions { settings, ..Default::default() }).unwrap();
        let coverage: Vec<Vec<u8>> = job
            .plates
            .iter()
            .map(|p| {
                let NodeKind::Image(im) = &p.layers[0].children().unwrap()[0].kind else { panic!("an image") };
                p.image_blob(im).and_then(|b| b.coverage()).unwrap().2
            })
            .collect();
        names.into_iter().zip(coverage).collect::<Vec<_>>()
    };
    let own = plates(false);
    let get = |all: &[(String, Vec<u8>)], name: &str| all.iter().find(|(n, _)| n == name).map(|(_, c)| c.clone());
    assert_eq!(get(&own, "Cyan"), Some(vec![255, 0]));
    assert_eq!(get(&own, "Magenta"), Some(vec![0, 0]), "the spot ink stays off the process plates");
    assert_eq!(get(&own, "Yellow"), Some(vec![0, 0]));
    assert_eq!(get(&own, "Spot Orange"), Some(vec![128, 0]));
    let process = plates(true);
    assert_eq!(get(&process, "Spot Orange"), None);
    assert_eq!(get(&process, "Magenta"), Some(vec![77, 0]), "60% of the spot plate's 50%");
    assert_eq!(get(&process, "Yellow"), Some(vec![128, 0]));
}

/// A DCS spot plate that prints as process prints as the document's swatch of its ink does (the
/// swatch kept in place of the plate's), not as the equivalent its file gives.
#[test]
fn a_dcs_spot_plate_printing_as_process_takes_the_documents_swatch() {
    use vectorcraft_doc::separated::{InkPlate, Separated};
    let plate = |name: &str, cmyk: [f32; 4], data: [u8; 2]| InkPlate { name: name.into(), cmyk, data: data.to_vec() };
    let s = Separated::new(2, 1, vec![plate("Cyan", [0.0; 4], [255, 0]), plate("Spot Orange", [0.0, 0.6, 1.0, 0.0], [0, 128])]).unwrap();
    let mut d = image_doc(ImageBlob::separated_tiff(&s, None, &[]).unwrap(), 2, 1);
    let plates = |d: &Document, spots_to_process: bool| {
        let settings: PrintSettings = serde_json::from_value(json!({"output": {"mode": "separations", "spotsToProcess": spots_to_process}})).unwrap();
        let names: Vec<String> = print_inks(d, &settings).0.into_iter().map(|i| i.name).collect();
        let job = plan(d, &PrintOptions { settings, ..Default::default() }).unwrap();
        let coverage = job.plates.iter().map(|p| {
            let NodeKind::Image(im) = &p.layers[0].children().unwrap()[0].kind else { panic!("an image") };
            p.image_blob(im).and_then(|b| b.coverage()).unwrap().2
        });
        names.into_iter().zip(coverage).collect::<Vec<_>>()
    };
    let get = |all: &[(String, Vec<u8>)], name: &str| all.iter().find(|(n, _)| n == name).map(|(_, c)| c.clone());
    // A spot swatch of the ink in another color.
    d.swatches.push(Swatch { name: "Spot Orange".into(), paint: Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), global: true, spot: true });
    let process = plates(&d, true);
    assert_eq!(get(&process, "Cyan"), Some(vec![255, 128]), "the swatch's cyan");
    assert_eq!(get(&process, "Magenta"), Some(vec![0, 0]), "not the file's magenta");
    assert_eq!(get(&process, "Yellow"), Some(vec![0, 0]));
    // A process swatch of the ink's name: the job prints no plate for it.
    d.swatches.retain(|w| w.name != "Spot Orange");
    d.swatches.push(Swatch { name: "Spot Orange".into(), paint: Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), global: true, spot: false });
    let own = plates(&d, false);
    assert_eq!(get(&own, "Spot Orange"), None);
    assert_eq!(get(&own, "Black"), Some(vec![0, 128]), "the swatch's black");
    assert_eq!(get(&own, "Yellow"), Some(vec![0, 0]));
}

/// A DCS image's spot plate converted to process on its own prints as the document's swatch of
/// its ink, while its other spot plate keeps printing on its ink.
#[test]
fn a_dcs_image_converts_only_the_spot_ink_chosen() {
    use vectorcraft_doc::separated::{InkPlate, Separated};
    let plate = |name: &str, cmyk: [f32; 4], data: [u8; 2]| InkPlate { name: name.into(), cmyk, data: data.to_vec() };
    let s = Separated::new(
        2,
        1,
        vec![
            plate("Cyan", [0.0; 4], [0, 0]),
            plate("Spot Orange", [0.0, 0.6, 1.0, 0.0], [128, 0]),
            plate("Spot Green", [0.0, 0.0, 1.0, 0.0], [0, 128]),
        ],
    )
    .unwrap();
    let mut d = image_doc(ImageBlob::separated_tiff(&s, None, &[]).unwrap(), 2, 1);
    d.swatches.push(Swatch { name: "Spot Orange".into(), paint: Paint::solid(Color::cmyk(0.0, 0.6, 1.0, 0.0)), global: true, spot: true });
    // The document's Spot Green is cyan, where its file says yellow.
    d.swatches.push(Swatch { name: "Spot Green".into(), paint: Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), global: true, spot: true });
    let settings: PrintSettings =
        serde_json::from_value(json!({"output": {"mode": "separations", "inks": [{"name": "Spot Green", "convertToProcess": true}]}})).unwrap();
    let names: Vec<String> = print_inks(&d, &settings).0.into_iter().map(|i| i.name).collect();
    assert_eq!(names, ["Cyan", "Magenta", "Yellow", "Black", "Spot Orange"]);
    let job = plan(&d, &PrintOptions { settings, ..Default::default() }).unwrap();
    let coverage = job.plates.iter().map(|p| {
        let NodeKind::Image(im) = &p.layers[0].children().unwrap()[0].kind else { panic!("an image") };
        p.image_blob(im).and_then(|b| b.coverage()).unwrap().2
    });
    let all: Vec<(String, Vec<u8>)> = names.into_iter().zip(coverage).collect();
    let get = |name: &str| all.iter().find(|(n, _)| n == name).map(|(_, c)| c.clone());
    assert_eq!(get("Cyan"), Some(vec![0, 128]), "the swatch's cyan");
    assert_eq!(get("Yellow"), Some(vec![0, 0]), "not the file's yellow");
    assert_eq!(get("Magenta"), Some(vec![0, 0]), "Spot Orange stays on its own plate");
    assert_eq!(get("Spot Orange"), Some(vec![128, 0]));
}

/// The composite PDF page of In-RIP Separations: without Preserve CMYK Numbers an untagged CMYK
/// image and one in the page's own profile take the inks that a fill of their color takes, while an
/// image that holds the plates of its file keeps its numbers.
#[test]
fn an_in_rip_pdf_page_separates_an_untagged_cmyk_image_as_it_does_a_fill() {
    use vectorcraft_doc::separated::{InkPlate, Separated};
    // Solid cyan, magenta and yellow without black, part of which separates into black.
    let ink = [255u8, 255, 255, 0];
    let settings = |preserve: bool, intent: &str| -> PrintSettings {
        let color = json!({"profile": GENERIC_CMYK, "preserveNumbers": preserve, "intent": intent});
        serde_json::from_value(json!({"color": color, "output": {"mode": "inRipSeparations"}})).unwrap()
    };
    let printed = |blob: ImageBlob, preserve: bool, intent: &str| {
        let report = print(&image_doc(blob, 2, 1), &PrintOptions { settings: settings(preserve, intent), ..Default::default() }).unwrap();
        let back = import(&report.bytes).unwrap();
        let images = all_images(&back);
        assert_eq!(images.len(), 1);
        images[0].cmyk().unwrap().data
    };
    let filled = |preserve: bool, intent: &str| {
        let mut d = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
        let paint = Paint::solid(Color::cmyk(1.0, 1.0, 1.0, 0.0));
        let square = shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0));
        let n = Node::path(d.alloc_id(), square, Appearance::basic(paint, Paint::None, 0.0));
        let n_id = n.id;
        d.insert(d.default_layer(), 0, n).unwrap();
        let job = plan(&d, &PrintOptions { settings: settings(preserve, intent), ..Default::default() }).unwrap();
        let Some(Color::Cmyk { c, m, y, k }) = job.doc.node(n_id).unwrap().appearance.fill_paint().color() else { panic!("a CMYK fill") };
        flat([c, m, y, k].map(|v| (v * 255.0).round() as u8), 2)
    };
    let untagged = || ImageBlob::cmyk_tiff(&Inks::new(2, 1, flat(ink, 2)).unwrap()).unwrap();
    for intent in ["relativeColorimetric", "perceptual"] {
        assert_eq!((printed(untagged(), true, intent), filled(true, intent)), (flat(ink, 2), flat(ink, 2)), "{intent}: the numbers are kept");
        let want = filled(false, intent);
        assert!(want[3] > 0, "{intent}: the fill is separated again: {want:?}");
        let got = printed(untagged(), false, intent);
        assert!(close(&got, &want, 1), "{intent}: {got:?} vs {want:?}");
    }
    let own = cmyk_tiff_with(ink, 2, 1, &cms::icc_bytes(GENERIC_CMYK).unwrap());
    let got = printed(own, false, "relativeColorimetric");
    let want = filled(false, "relativeColorimetric");
    assert!(close(&got, &want, 1), "in the page's own profile: {got:?} vs {want:?}");
    let plate = |name: &str| InkPlate { name: name.into(), cmyk: [0.0; 4], data: vec![255; 2] };
    let dcs = Separated::new(2, 1, ["Cyan", "Magenta", "Yellow"].map(plate).to_vec()).unwrap();
    let dcs = ImageBlob::separated_tiff(&dcs, None, &[]).unwrap();
    assert_eq!(printed(dcs, false, "relativeColorimetric"), flat(ink, 2), "its file's plates");
}

/// A CMYK image prints on the plates of Separations the inks it has on the composite PDF page of
/// In-RIP Separations: its own amounts with Preserve CMYK Numbers, those separated again without,
/// and those converted from another CMYK profile that it carries.
#[test]
fn a_cmyk_image_prints_its_ink_amounts_on_the_plates_of_separations() {
    let ink = [200u8, 30, 90, 40];
    let settings = |mode: &str, preserve: bool| -> PrintSettings {
        serde_json::from_value(json!({"color": {"profile": GENERIC_CMYK, "preserveNumbers": preserve}, "output": {"mode": mode}})).unwrap()
    };
    let plate = |d: &Document, preserve: bool, name: &str| {
        let d = plate_document(d, &settings("separations", preserve), name);
        let gray = image::load_from_memory(&d.images["img"].bytes).unwrap().into_luma8().into_raw();
        assert_eq!((gray.len(), gray[0]), (2, gray[1]), "{name}: two pixels alike");
        255 - gray[0]
    };
    let plates = |d: &Document, preserve: bool| cms::PROCESS_PLATES.map(|name| plate(d, preserve, name)).repeat(2);
    let page = |d: &Document, preserve: bool| {
        let report = print(d, &PrintOptions { settings: settings("inRipSeparations", preserve), ..Default::default() }).unwrap();
        all_images(&import(&report.bytes).unwrap())[0].cmyk().unwrap().data
    };
    let untagged = image_doc(ImageBlob::cmyk_tiff(&Inks::new(2, 1, flat(ink, 2)).unwrap()).unwrap(), 2, 1);
    assert_eq!(plates(&untagged, true), flat(ink, 2), "the amounts are kept");
    assert_eq!(plate(&untagged, true, "Gold"), 0, "no other ink prints it");
    let other = image_doc(cmyk_tiff_with(ink, 2, 1, &cms::icc_bytes(cms::FOGRA52_CMYK).unwrap()), 2, 1);
    for (what, d, preserve) in [("separated again", &untagged, false), ("converted", &other, true), ("converted once", &other, false)] {
        let (got, want) = (plates(d, preserve), page(d, preserve));
        assert_ne!(got, flat(ink, 2), "{what}");
        assert!(close(&got, &want, 1), "{what}: {got:?} vs {want:?}");
    }
    // A profile that can't be used keeps the amounts, with one warning for the plates.
    let mut broken = image_doc(cmyk_tiff_with(ink, 2, 1, &cmyk_profile(|_| {})), 2, 1);
    assert_eq!(plates(&broken, false), plates(&broken, true));
    let warnings = |d: &Document| {
        let warnings = plan(d, &PrintOptions { settings: settings("separations", true), ..Default::default() }).unwrap().warnings;
        warnings.iter().filter(|w| *w == crate::output::CMYK_PROFILE_UNUSED).count()
    };
    assert_eq!(warnings(&broken), 1);
    Arc::make_mut(&mut broken.layers[0]).visible = false;
    assert_eq!(warnings(&broken), 0, "the image's layer doesn't print");
}

/// A one-row TIFF of `pixels`: CMYK, an unspecified extra sample and an associated alpha, 8 bits each.
fn cmyk_tiff_with_late_alpha(pixels: &[[u8; 6]]) -> ImageBlob {
    let entries = 10u32;
    let depths = 8 + 2 + entries * 12 + 4;
    let data: Vec<u8> = pixels.concat();
    let mut bytes = b"II\x2a\0\x08\0\0\0".to_vec();
    bytes.extend((entries as u16).to_le_bytes());
    for (tag, kind, count, value) in [
        (256u16, 4u16, 1u32, pixels.len() as u32),
        (257, 4, 1, 1),
        (258, 3, 6, depths),
        (259, 3, 1, 1),
        (262, 3, 1, 5),
        (273, 4, 1, depths + 12),
        (277, 3, 1, 6),
        (278, 4, 1, 1),
        (279, 4, 1, data.len() as u32),
        (338, 3, 2, 1 << 16), // ExtraSamples 0, then 1.
    ] {
        bytes.extend(tag.to_le_bytes());
        bytes.extend(kind.to_le_bytes());
        bytes.extend(count.to_le_bytes());
        bytes.extend(value.to_le_bytes());
    }
    bytes.extend(0u32.to_le_bytes());
    bytes.extend([8, 0].repeat(6));
    bytes.extend(data);
    ImageBlob::new("image/tiff", bytes)
}

#[test]
fn a_cmyk_image_with_alpha_stays_clear_on_the_plates_of_separations() {
    let blob = cmyk_tiff_with_late_alpha(&[[0, 0, 0, 255, 9, 255], [0, 0, 0, 0, 9, 0]]);
    assert!(blob.is_cmyk() && blob.cmyk().is_some(), "its inks are read without the alpha");
    let settings: PrintSettings = serde_json::from_value(json!({"output": {"mode": "separations"}})).unwrap();
    let plate = plate_document(&image_doc(blob, 2, 1), &settings, "Black");
    let pixels = image::load_from_memory(&plate.images["img"].bytes).unwrap().into_rgba8();
    assert_eq!((pixels.get_pixel(0, 0)[3], pixels.get_pixel(1, 0)[3]), (255, 0));
}

/// The CMYK images of an opacity mask keep their ink amounts on the composite PDF page of In-RIP
/// Separations, although the same image on the page is separated again: other amounts would hide
/// other parts of the masked object.
#[test]
fn an_in_rip_pdf_page_keeps_the_inks_of_an_opacity_mask_image() {
    let ink = [255u8, 255, 255, 0];
    let mut d = image_doc(ImageBlob::cmyk_tiff(&Inks::new(2, 1, flat(ink, 2)).unwrap()).unwrap(), 2, 1);
    let NodeKind::Layer { children, .. } = &d.layers[0].kind else { panic!("a layer") };
    let image = children[0].kind.clone();
    let art = Node::new(d.alloc_id(), image);
    let paint = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 15.0));
    let mask = vectorcraft_doc::OpacityMask::new(art, true);
    let n = Node::path(d.alloc_id(), square, Appearance::basic(paint, Paint::None, 0.0)).with_mask(Some(Box::new(mask)));
    d.insert(d.default_layer(), 1, n).unwrap();
    let color = json!({"profile": GENERIC_CMYK, "preserveNumbers": false});
    let settings: PrintSettings = serde_json::from_value(json!({"color": color, "output": {"mode": "inRipSeparations"}})).unwrap();
    let report = print(&d, &PrintOptions { settings, ..Default::default() }).unwrap();
    let file = Pdf::new(Arc::new(report.bytes)).unwrap();
    let mut images: Vec<Vec<u8>> = file
        .objects()
        .into_iter()
        .filter_map(|o| match o {
            Object::Stream(s) if s.dict().get::<Name<'_>>(b"Subtype").is_some_and(|n| n.as_ref() == b"Image") => {
                Some(s.decoded().unwrap().into_owned())
            }
            _ => None,
        })
        .collect();
    assert_eq!(images.len(), 2, "one on the page and one in the mask");
    images.retain(|data| *data != flat(ink, 2));
    assert_eq!(images.len(), 1, "the mask's keeps its amounts");
    assert!(images[0][3] > 0, "the page's is separated again: {:?}", images[0]);
}

#[test]
fn the_output_settings_convert_cmyk_images_and_compression_recompresses_them_in_cmyk() {
    let ink = [0u8, 102, 255, 0];
    let tiff = ImageBlob::cmyk_tiff(&Inks::new(4, 4, flat(ink, 16)).unwrap()).unwrap();
    let d = image_doc(tiff, 4, 4);
    let first = |s: serde_json::Value| {
        let out = export_with_report(&d, &opts(s.clone())).unwrap();
        let w = written(&out.bytes);
        assert_eq!(w.len(), 1, "{s}");
        let back = import(&out.bytes).unwrap();
        let blob = blobs(&back)[0].clone();
        (w.into_iter().next().unwrap(), blob, out.warnings)
    };
    // Kept: its numbers.
    for s in [json!({}), json!({"output": {"conversion": "preserveNumbers", "destination": DEVICE_CMYK}})] {
        let (w, blob, warnings) = first(s.clone());
        assert_eq!(w.space, "DeviceCMYK", "{s}");
        assert_eq!(blob.cmyk().unwrap().data, flat(ink, 16), "{s}");
        assert!(warnings.is_empty(), "{s}: {warnings:?}");
    }
    // To another CMYK profile: other numbers, still CMYK.
    let (w, blob, _) = first(json!({"output": {"conversion": "destination", "destination": DEVICE_CMYK}}));
    assert_eq!(w.space, "DeviceCMYK");
    let converted = blob.cmyk().unwrap().data;
    assert_ne!(converted, flat(ink, 16));
    let source = cms::active();
    let dest = cms::Cms::new(&cms::ColorSettings { cmyk: DEVICE_CMYK.into(), ..source.settings().clone() }).unwrap();
    let want = dest.lab_to_cmyk(source.cmyk_display_lab(ink.map(|v| v as f32 / 255.0)), source.settings().intent).map(|v| (v * 255.0).round() as u8);
    assert!(close(&converted[..4], &want, 3), "{converted:?} vs {want:?}");
    // To RGB: the colour shown on screen.
    let (w, blob, _) = first(json!({"output": {"conversion": "destination", "destination": SRGB}}));
    assert_eq!(w.space, "DeviceRGB");
    let shown = source.cmyk_to_srgb(ink.map(|v| v as f32 / 255.0), false).map(|v| (v * 255.0).round() as u8);
    let px = craft_image_codecs::decode(&blob.bytes)
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap()
        .to_rgb8()
        .get_pixel(0, 0)
        .0;
    assert!(close(&px, &shown, 3), "{px:?} vs {shown:?}");
    // JPEG compression: a CMYK JPEG (Adobe's inverted samples, undone by the Decode array).
    let (w, blob, warnings) = first(json!({"compression": {"color": {"compression": "jpeg", "quality": "maximum"}}}));
    assert_eq!((w.space.as_str(), w.filter.as_deref()), ("DeviceCMYK", Some("DCTDecode")));
    assert_eq!(w.decode, [1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0]);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(blob.cmyk().unwrap().data.as_chunks::<4>().0.iter().all(|p| close(p, &ink, 3)));
    // Resampled: fewer pixels, the same inks.
    let jpg = ImageBlob::new("image/jpeg", cmyk_jpeg(&flat(ink, 64 * 64), 64, 64));
    let d = image_doc(jpg, 64, 64);
    let s = json!({"compression": {"color": {"downsample": "bicubic", "ppi": 72.0, "abovePpi": 100.0}}});
    let out = export_with_report(&d, &opts(s)).unwrap();
    let w = written(&out.bytes);
    assert_eq!((w[0].space.as_str(), w[0].width), ("DeviceCMYK", 40), "{w:?}");
    assert!(blobs(&import(&out.bytes).unwrap())[0].cmyk().unwrap().data.as_chunks::<4>().0.iter().all(|p| close(p, &ink, 3)));
    // And PDF/X-1a keeps the numbers of a CMYK image (no conversion through RGB).
    let (w, blob, _) = first(json!({"standard": "pdfX1a", "output": {"destination": GENERIC_CMYK}}));
    assert_eq!(w.space, "DeviceCMYK");
    assert_eq!(blob.cmyk().unwrap().data, flat(ink, 16));
}

/// A CMYK image prints like the solid colors of its document: with its own numbers, tagged with the
/// document's CMYK profile or untagged, or in sRGB.
#[test]
fn a_cmyk_image_prints_as_document_colors_says() {
    let ink = [74u8, 255, 250, 102];
    let d = image_doc(ImageBlob::cmyk_tiff(&Inks::new(4, 4, flat(ink, 16)).unwrap()).unwrap(), 4, 4);
    let printed = |colors| {
        let bytes = print(&d, &PrintOptions { created: Some(1_700_000_000), colors, ..Default::default() }).unwrap().bytes;
        let mut w = written(&bytes);
        assert_eq!(w.len(), 1, "{colors:?}");
        (w.remove(0), all_images(&import(&bytes).unwrap())[0].clone())
    };
    let (tagged, blob) = printed(DocumentColors::Profile);
    assert_eq!((tagged.space.as_str(), tagged.icc_n), ("ICCBased", Some(4)));
    assert_eq!(blob.cmyk().unwrap().data, flat(ink, 16));
    let (device, blob) = printed(DocumentColors::Device);
    assert_eq!(device.space, "DeviceCMYK");
    assert_eq!(blob.cmyk().unwrap().data, flat(ink, 16));
    let (srgb, blob) = printed(DocumentColors::Srgb);
    assert_eq!(srgb.space, "DeviceRGB");
    assert!(!blob.is_cmyk());
}

/// A version 2.1 output profile of CMYK colors with a one-tag table (`cprt`), its header and table
/// consistent with its size; `edit` changes it after it is made.
fn cmyk_profile(edit: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut icc = vec![0u8; 156];
    icc[0..4].copy_from_slice(&156u32.to_be_bytes());
    icc[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
    icc[12..16].copy_from_slice(b"prtr");
    icc[16..20].copy_from_slice(b"CMYK");
    icc[20..24].copy_from_slice(b"Lab ");
    icc[36..40].copy_from_slice(b"acsp");
    icc[128..132].copy_from_slice(&1u32.to_be_bytes());
    icc[132..136].copy_from_slice(b"cprt");
    icc[136..140].copy_from_slice(&144u32.to_be_bytes());
    icc[140..144].copy_from_slice(&12u32.to_be_bytes());
    icc[144..156].copy_from_slice(b"text\0\0\0\0VC\0\0");
    edit(&mut icc);
    icc
}

/// `inks` (four bytes a pixel) as a CMYK JPEG carrying `icc` in its `ICC_PROFILE` segments.
fn cmyk_jpeg_with(inks: &[u8], w: u16, h: u16, icc: &[u8]) -> Vec<u8> {
    let mut img = craft_image_codecs::Image::from_u8(u32::from(w), u32::from(h), craft_image_codecs::ChannelLayout::Cmyk, inks.to_vec()).unwrap();
    img.icc = Some(icc.to_vec());
    let opts = craft_image_codecs::EncodeOptions { jpeg_quality: 100, embed_icc: true, embed_metadata: false, ..Default::default() };
    craft_image_codecs::encode(&img, craft_image_codecs::Format::Jpeg, &opts).unwrap()
}

/// A CMYK TIFF of `w` × `h` pixels of `ink` carrying `icc` as its tag 34675 (written as Open
/// stores a CMYK JPEG that carries one).
fn cmyk_tiff_with(ink: [u8; 4], w: u16, h: u16, icc: &[u8]) -> ImageBlob {
    let jpg = cmyk_jpeg_with(&flat(ink, usize::from(w) * usize::from(h)), w, h, icc);
    let (tiff, _) = vectorcraft_doc::cmyk::turned_cmyk(&jpg, image::metadata::Orientation::NoTransforms, None).unwrap().unwrap();
    let blob = ImageBlob::new("image/tiff", tiff);
    assert_eq!(blob.cmyk_icc_profile().as_deref(), Some(icc), "the TIFF carries the profile");
    blob
}

/// A CMYK image whose numbers are kept is written in an ICC-based space of the CMYK profile it
/// carries, byte for byte, when the Profiles setting or the standard includes source profiles:
/// a TIFF written again, a JPEG kept as it is or compressed again, and an image with its mask as
/// its soft mask. Its inks are those it had. Without source profiles it is DeviceCMYK, and a
/// converted image never carries the profile its old numbers were in.
#[test]
fn a_cmyk_image_that_keeps_its_numbers_carries_its_cmyk_profile() {
    let ink = [0u8, 102, 255, 0];
    let icc = cmyk_profile(|_| {});
    let tiff = cmyk_tiff_with(ink, 4, 4, &icc);
    let tiff_inks = tiff.cmyk().unwrap().data;
    let d = image_doc(tiff, 4, 4);
    let export = |d: &Document, s: serde_json::Value| {
        let out = export_with_report(d, &opts(s.clone())).unwrap_or_else(|e| panic!("{s}: {e}"));
        let w: Vec<Written> = written(&out.bytes).into_iter().filter(|w| w.space != "DeviceGray").collect();
        assert_eq!(w.len(), 1, "{s}: {w:?}");
        (w.into_iter().next().unwrap(), out.bytes)
    };
    let tagged = |w: &Written, s: &serde_json::Value| {
        assert_eq!((w.space.as_str(), w.icc_n), ("ICCBased", Some(4)), "{s}");
        assert!(w.icc.as_deref() == Some(icc.as_slice()), "{s}: the image's own profile, byte for byte");
    };
    for s in [
        json!({"output": {"profiles": "all"}}),
        json!({"output": {"profiles": "taggedSource"}}),
        json!({"standard": "pdfX4"}),
        json!({"standard": "pdfX3"}),
        json!({"output": {"profiles": "all", "conversion": "preserveNumbers", "destination": DEVICE_CMYK}}),
    ] {
        let (w, bytes) = export(&d, s.clone());
        tagged(&w, &s);
        assert_eq!(blobs(&import(&bytes).unwrap())[0].cmyk().unwrap().data, tiff_inks, "{s}: the inks as they were");
    }
    // Without source profiles, untagged; PDF/X-1a images are always DeviceCMYK.
    for s in [json!({}), json!({"output": {"profiles": "destination"}}), json!({"standard": "pdfX1a", "output": {"profiles": "all"}})] {
        let (w, _) = export(&d, s.clone());
        assert!(w.icc.as_deref() != Some(icc.as_slice()), "{s}: {w:?}");
    }
    let (w, _) = export(&d, json!({"standard": "pdfX1a", "output": {"profiles": "all"}}));
    assert_eq!(w.space, "DeviceCMYK");
    // Converted to another CMYK profile: its new numbers aren't in the old profile.
    let (w, _) = export(&d, json!({"output": {"profiles": "all", "conversion": "destination", "destination": DEVICE_CMYK}}));
    assert!(w.icc.as_deref() != Some(icc.as_slice()), "{w:?}");

    // A CMYK JPEG kept as it is carries the profile only when source profiles are included, and
    // PDF/X-1a writes it untagged.
    let jpg = cmyk_jpeg_with(&flat(ink, 64 * 64), 64, 64, &icc);
    let d = image_doc(ImageBlob::new("image/jpeg", jpg.clone()), 64, 64);
    let s = json!({"output": {"profiles": "all"}});
    let (w, _) = export(&d, s.clone());
    tagged(&w, &s);
    assert!(w.data == jpg, "the JPEG data unchanged");
    for s in [json!({"standard": "pdfX1a"}), json!({})] {
        let (w, _) = export(&d, s.clone());
        assert_eq!((w.space.as_str(), w.filter.as_deref()), ("DeviceCMYK", Some("DCTDecode")), "{s}");
        assert!(w.data == jpg, "{s}: the JPEG data unchanged");
    }
    // Resampled and compressed again, it keeps the profile.
    let s = json!({"output": {"profiles": "all"}, "compression": {"color": {"downsample": "bicubic", "ppi": 72.0, "abovePpi": 100.0}}});
    let (w, bytes) = export(&d, s.clone());
    tagged(&w, &s);
    assert_eq!((w.width, w.filter.as_deref()), (40, Some("DCTDecode")), "{s}");
    assert!(blobs(&import(&bytes).unwrap())[0].cmyk().unwrap().data.as_chunks::<4>().0.iter().all(|p| close(p, &ink, 3)));

    // With its mask as its soft mask.
    let mut d = masked_doc(png(image::GrayImage::from_raw(2, 2, vec![255, 128, 0, 64]).unwrap()), true, false);
    d.images.insert("img".into(), cmyk_tiff_with(ink, 2, 2, &icc));
    let s = json!({"output": {"profiles": "all"}});
    let (w, bytes) = export(&d, s.clone());
    tagged(&w, &s);
    assert!(w.smask, "{w:?}");
    assert!(!String::from_utf8_lossy(&bytes).contains("/S/Luminosity"), "no luminosity soft mask");
}

/// Built-in press `icc` as another version of the app might write it: the same tables in a file
/// that differs.
fn by_another_version(icc: &[u8]) -> Vec<u8> {
    let mut icc = icc.to_vec();
    // The creator signature, in the header.
    icc[80] ^= 1;
    icc
}

/// An image in the output intent's press is DeviceCMYK in PDF/X-1a and PDF/X-3 with its inks as
/// they were, whichever version of the app wrote the press's profile. Black must stay K alone.
#[test]
fn an_image_in_the_output_intents_press_is_device_cmyk_whichever_version_tagged_it() {
    let black = [0, 0, 0, 255];
    let icc = cms::icc_bytes(cms::FOGRA51_CMYK).unwrap();
    for standard in ["pdfX1a", "pdfX3"] {
        for icc in [icc.to_vec(), by_another_version(&icc)] {
            let mut d = image_doc(cmyk_tiff_with(black, 4, 4, &icc), 4, 4);
            d.color_profiles.cmyk = Some(cms::FOGRA51_CMYK.into());
            let s = opts(json!({"standard": standard, "output": {"outputIntent": cms::FOGRA51_CMYK}}));
            let out = export_with_report(&d, &s).unwrap();
            let images = written(&out.bytes);
            assert_eq!(images.len(), 1, "{standard}");
            assert_eq!(images[0].space, "DeviceCMYK", "{standard}");
            assert_eq!(all_images(&import(&out.bytes).unwrap())[0].cmyk().unwrap().data, flat(black, 16), "{standard}");
        }
    }
}

/// With Preserve Numbers to a CMYK destination, a CMYK image that carries a CMYK profile other than
/// the destination's is converted from that profile to the destination, masked or not, and is not
/// tagged with the profile its old numbers were in. An untagged image and one that carries the
/// destination's profile keep their numbers, and so does one whose profile the color engine can't
/// use, with a warning.
#[test]
fn preserve_numbers_converts_a_cmyk_image_that_carries_another_profile() {
    let ink = [0u8, 102, 255, 0];
    let own = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let dest = cms::icc_bytes(cms::FOGRA51_CMYK).unwrap();
    let source = cms::active();
    let from = source.with_cmyk_icc(&own).unwrap();
    let to = source.with_cmyk_icc(&dest).unwrap();
    let units = |v: [u8; 4]| v.map(|v| f32::from(v) / 255.0);
    let convert = |v: [u8; 4]| {
        let [c, m, y, k] = units(v);
        let Color::Cmyk { c, m, y, k } = from.convert_into(&to, &Color::Cmyk { c, m, y, k }, source.settings().intent) else {
            panic!("a CMYK color converts to CMYK");
        };
        [c, m, y, k].map(|v| (v * 255.0).round() as u8)
    };
    let want = convert(ink);
    assert!(!close(&want, &ink, 3), "the two profiles give other numbers: {want:?}");
    let export = |d: &Document, profiles: &str| {
        let s = json!({"output": {"conversion": "preserveNumbers", "destination": cms::FOGRA51_CMYK, "profiles": profiles}});
        let out = export_with_report(d, &opts(s.clone())).unwrap_or_else(|e| panic!("{s}: {e}"));
        let w: Vec<Written> = written(&out.bytes).into_iter().filter(|w| w.space != "DeviceGray").collect();
        assert_eq!(w.len(), 1, "{s}: {w:?}");
        let back = import(&out.bytes).unwrap();
        let inks: Vec<Vec<u8>> = all_images(&back).iter().filter_map(|b| b.cmyk()).map(|i| i.data).collect();
        assert_eq!(inks.len(), 1, "{s}");
        (w.into_iter().next().unwrap(), inks.into_iter().next().unwrap(), out.warnings)
    };
    for profiles in ["default", "all"] {
        let (w, inks, warnings) = export(&image_doc(cmyk_tiff_with(ink, 4, 4, &own), 4, 4), profiles);
        assert_eq!(inks.len(), 64, "{profiles}");
        assert!(inks.as_chunks::<4>().0.iter().all(|p| close(p, &want, 3)), "{profiles}: {:?} vs {want:?}", &inks[..4]);
        assert!(w.icc.as_deref() != Some(&*own), "{profiles}: not tagged with the profile it left");
        assert!(warnings.is_empty(), "{profiles}: {warnings:?}");
        // Masked, it is converted the same way.
        let mut d = masked_doc(png(image::GrayImage::from_raw(2, 2, vec![255, 128, 0, 64]).unwrap()), true, false);
        d.images.insert("img".into(), cmyk_tiff_with(ink, 2, 2, &own));
        let (w, inks, _) = export(&d, profiles);
        assert!(w.smask, "{profiles}: {w:?}");
        assert_eq!(inks.len(), 16, "{profiles}");
        assert!(inks.as_chunks::<4>().0.iter().all(|p| close(p, &want, 3)), "{profiles}, masked: {inks:?} vs {want:?}");
        // Untagged, or in the destination's profile: the numbers as they were.
        let untagged = ImageBlob::cmyk_tiff(&Inks::new(4, 4, flat(ink, 16)).unwrap()).unwrap();
        for blob in [untagged, cmyk_tiff_with(ink, 4, 4, &dest), cmyk_tiff_with(ink, 4, 4, &by_another_version(&dest))] {
            let (_, inks, _) = export(&image_doc(blob, 4, 4), profiles);
            assert_eq!(inks, flat(ink, 16), "{profiles}");
        }
        // A profile the color engine can't use: the numbers as they were, with a warning.
        let (_, inks, warnings) = export(&image_doc(cmyk_tiff_with(ink, 4, 4, &cmyk_profile(|_| {})), 4, 4), profiles);
        assert_eq!(inks, flat(ink, 16), "{profiles}");
        assert_eq!(warnings, [crate::output::CMYK_PROFILE_UNUSED], "{profiles}");
        // So does a malformed one, which tags nothing.
        let broken = cmyk_profile(|i| i[136..140].copy_from_slice(&150u32.to_be_bytes()));
        let jpg = ImageBlob::new("image/jpeg", cmyk_jpeg_with(&flat(ink, 16), 4, 4, &broken));
        assert!(jpg.cmyk_icc_profile().is_some() && crate::images::cmyk_icc(&jpg).is_none());
        let (_, inks, warnings) = export(&image_doc(jpg, 4, 4), profiles);
        assert!(close(&inks, &flat(ink, 16), 3), "{profiles}: {inks:?}");
        assert_eq!(warnings, [crate::output::CMYK_PROFILE_UNUSED], "{profiles}");
    }
    // The converted inks look in the destination as the image's inks did in its own profile: a
    // color both profiles print, compared in Lab.
    let soft = [51u8, 38, 38, 13];
    let (_, inks, _) = export(&image_doc(cmyk_tiff_with(soft, 4, 4, &own), 4, 4), "default");
    let got = inks.get(..4).and_then(|p| <[u8; 4]>::try_from(p).ok()).unwrap();
    assert!(!close(&got, &soft, 0), "converted: {got:?}");
    let de = cms::lab::delta_e2000(from.cmyk_to_lab(units(soft)), to.cmyk_to_lab(units(got)));
    assert!(de < 2.0, "ΔE2000 {de} for {soft:?} → {got:?}");

    let x1a = opts(json!({"standard": "pdfX1a", "output": {"outputIntent": cms::FOGRA51_CMYK}}));
    let out = export_with_report(&image_doc(cmyk_tiff_with(ink, 4, 4, &own), 4, 4), &x1a).unwrap();
    let images = written(&out.bytes);
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].space, "DeviceCMYK");
    let back = import(&out.bytes).unwrap();
    let inks = all_images(&back)[0].cmyk().unwrap().data;
    assert!(inks.as_chunks::<4>().0.iter().all(|p| close(p, &want, 3)), "PDF/X-1a: {inks:?} vs {want:?}");
}

#[test]
fn preserve_numbers_converts_the_psd_base_like_a_cmyk_tiff() {
    use vectorcraft_color::cms::PROCESS_PLATES;
    use vectorcraft_doc::separated::{InkPlate, Separated};

    let ink = [0, 102, 255, 0];
    let profile = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let mut plates: Vec<_> =
        PROCESS_PLATES.into_iter().zip(ink).map(|(name, sample)| InkPlate { name: name.into(), cmyk: [0.0; 4], data: vec![sample] }).collect();
    plates.push(InkPlate { name: "Press Violet".into(), cmyk: [0.5, 0.6, 0.0, 0.0], data: vec![180] });
    let separated = Separated::new(1, 1, plates).unwrap().with_psd_equivalents(vec![("Press Violet".into(), [0.5, 0.6, 0.0, 0.0])]);
    let mut spot = image_doc(ImageBlob::psd_separated_tiff(&separated, None, None, Some(&profile)).unwrap(), 1, 1);
    spot.swatches.push(Swatch { name: "Press Violet".into(), paint: Paint::solid(Color::cmyk(0.5, 0.6, 0.0, 0.0)), spot: true, global: true });
    let mut plain = image_doc(cmyk_tiff_with(ink, 1, 1, &profile), 1, 1);
    let settings = opts(json!({"output":{"conversion":"preserveNumbers","destination":cms::FOGRA51_CMYK,"profiles":"taggedSource"}}));
    let export = |d: &Document| import(&export_with_report(d, &settings).unwrap().bytes).unwrap();
    let base = |d: &Document| all_images(d).into_iter().find_map(|blob| blob.cmyk()).unwrap().data;
    for document_profile in [cms::DEVICE_CMYK, cms::FOGRA52_CMYK] {
        spot.color_profiles.cmyk = Some(document_profile.into());
        plain.color_profiles.cmyk = Some(document_profile.into());
        let tiff_base = base(&export(&plain));
        let exported = export(&spot);
        assert_ne!(tiff_base, ink, "the destination uses different ink numbers");
        assert_eq!(base(&exported), tiff_base, "the two base images use the same destination ink numbers with {document_profile}");
        assert!(exported.swatch("Press Violet").is_some_and(|swatch| swatch.spot));
    }
}

/// [`image_doc`] in RGB, whose image shows through the CMYK profile it embeds.
fn own_profile_doc(blob: ImageBlob) -> Document {
    let mut d = image_doc(blob, 4, 4);
    d.color_mode = ColorMode::Rgb;
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().extras_mut().embedded_profile = true;
    d
}

/// The first pixel of each image of `d` exported with the Output settings `output`, which convert
/// them to RGB.
fn exported_rgb(d: &Document, output: serde_json::Value) -> Vec<[u8; 3]> {
    let out = export_with_report(d, &opts(json!({"output": output}))).unwrap();
    assert!(!out.warnings.iter().any(|w| w == crate::output::CMYK_PROFILE_UNUSED), "{output}: no numbers were kept: {:?}", out.warnings);
    let back = import(&out.bytes).unwrap();
    let first = |b: &ImageBlob| {
        assert!(!b.is_cmyk(), "{output}");
        let (.., px) = b.rgba().unwrap();
        [px[0], px[1], px[2]]
    };
    all_images(&back).into_iter().map(first).collect()
}

/// An RGB destination gives a CMYK image the color the canvas shows: through the profile the image
/// embeds where its object says so in an RGB document, and through the document's otherwise, for
/// two objects of one image too. A profile that can't be used shows as the document's.
#[test]
fn an_rgb_destination_converts_a_cmyk_image_through_the_profile_it_shows_through() {
    let ink = [0u8, 255, 255, 0];
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let source = cms::active();
    let shown = |c: &cms::Cms| c.cmyk_to_srgb(ink.map(|v| f32::from(v) / 255.0), false).map(|v| (v * 255.0).round() as u8);
    let (own, document) = (shown(&source.with_cmyk_icc(&icc).unwrap()), shown(&source));
    assert!(!close(&own, &document, 10), "the profiles show other colors: {own:?}, {document:?}");
    let blob = || cmyk_tiff_with(ink, 4, 4, &icc);
    for output in [
        json!({"conversion": "destination", "destination": SRGB}),
        json!({"conversion": "preserveNumbers", "destination": SRGB}),
        // Tagged as sRGB: the sRGB equivalents of the destination's colors.
        json!({"conversion": "destination", "destination": cms::DISPLAY_P3, "profiles": "all"}),
    ] {
        let first = |d: &Document| exported_rgb(d, output.clone())[0];
        let mut d = own_profile_doc(blob());
        assert!(close(&first(&d), &own, 3), "{output}: {:?} vs {own:?}", first(&d));

        // Another object of the image, which shows through the document's profile.
        let layer = d.layers[0].id;
        let mut other = Node::clone(&d.layers[0].children().unwrap()[0]);
        other.id = d.alloc_id();
        other.extras_mut().embedded_profile = false;
        d.insert(Some(layer), 1, other).unwrap();
        let both = exported_rgb(&d, output.clone());
        assert_eq!(both.len(), 2, "{output}: {both:?}");
        for want in [own, document] {
            assert!(both.iter().any(|c| close(c, &want, 3)), "{output}: {both:?} holds {want:?}");
        }

        // With a mask written into it.
        let mut masked = masked_doc(png(image::GrayImage::from_raw(2, 2, vec![255, 128, 0, 64]).unwrap()), true, false);
        masked.color_mode = ColorMode::Rgb;
        masked.images.insert("img".into(), cmyk_tiff_with(ink, 2, 2, &icc));
        assert!(close(&first(&masked), &document, 3), "{output}, masked: {:?} vs {document:?}", first(&masked));
        let id = masked.layers[0].children().unwrap()[0].id;
        masked.node_mut(id).unwrap().extras_mut().embedded_profile = true;
        assert!(close(&first(&masked), &own, 3), "{output}, masked: {:?} vs {own:?}", first(&masked));

        // A CMYK document shows every image through its own profile.
        let mut cmyk = own_profile_doc(blob());
        cmyk.color_mode = ColorMode::Cmyk;
        assert!(close(&first(&cmyk), &document, 3), "{output}, CMYK document: {:?} vs {document:?}", first(&cmyk));

        // Bytes after the profile keep it out of a written file, not from the canvas.
        let padded = [&icc[..], &[0; 4]].concat();
        let jpeg = ImageBlob::new("image/jpeg", cmyk_jpeg_with(&flat(ink, 16), 4, 4, &padded));
        assert!(jpeg.cmyk_icc_profile().is_some() && crate::images::cmyk_icc(&jpeg).is_none());
        let padded = own_profile_doc(jpeg);
        assert!(close(&first(&padded), &own, 4), "{output}, padded profile: {:?} vs {own:?}", first(&padded));

        let unusable = own_profile_doc(cmyk_tiff_with(ink, 4, 4, &cmyk_profile(|_| {})));
        assert!(close(&first(&unusable), &document, 3), "{output}, unusable profile: {:?} vs {document:?}", first(&unusable));
    }
}

/// Convert to Destination with another CMYK profile converts an image shown through its own profile
/// from that one, and keeps its inks when that is the destination's.
#[test]
fn a_cmyk_destination_converts_a_cmyk_image_from_the_profile_it_shows_through() {
    let ink = [0u8, 255, 255, 0];
    let icc = |name: &str| cms::icc_bytes(name).unwrap();
    let source = cms::active();
    let from = source.with_cmyk_icc(&icc(cms::FOGRA52_CMYK)).unwrap();
    let to = source.with_cmyk_icc(&icc(cms::FOGRA51_CMYK)).unwrap();
    let Color::Cmyk { c, m, y, k } = from.convert_into(&to, &Color::cmyk(0.0, 1.0, 1.0, 0.0), source.settings().intent) else {
        panic!("a CMYK color converts to CMYK");
    };
    let want = [c, m, y, k].map(|v| (v * 255.0).round() as u8);
    let inks = |d: &Document| {
        let s = opts(json!({"output": {"conversion": "destination", "destination": cms::FOGRA51_CMYK}}));
        let out = export_with_report(d, &s).unwrap();
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        all_images(&import(&out.bytes).unwrap())[0].cmyk().unwrap().data[..4].to_vec()
    };
    let plain = |mut d: Document| {
        let id = d.layers[0].children().unwrap()[0].id;
        d.node_mut(id).unwrap().extras_mut().embedded_profile = false;
        d
    };
    let d = own_profile_doc(cmyk_tiff_with(ink, 4, 4, &icc(cms::FOGRA52_CMYK)));
    assert!(close(&inks(&d), &want, 3), "{:?} vs {want:?}", inks(&d));
    assert!(!close(&inks(&plain(d)), &want, 10), "the document's profile gives other inks than {want:?}");
    let d = own_profile_doc(cmyk_tiff_with(ink, 4, 4, &icc(cms::FOGRA51_CMYK)));
    assert_eq!(inks(&d), ink, "in the destination's profile already");
    assert_ne!(inks(&plain(d)), ink, "read in the document's profile");

    // A profile with a table for the colorimetric intents alone converts from the colors it shows.
    let relative_only = without_tables(&icc(cms::FOGRA52_CMYK), &[b"A2B0", b"A2B2"]);
    let intent = cms::Intent::Saturation;
    let settings = cms::ColorSettings { intent, ..cms::ColorSettings::default() };
    let dest = cms::Cms::new(&cms::ColorSettings { cmyk: cms::FOGRA51_CMYK.into(), ..settings.clone() }).unwrap();
    let context = Arc::new(cms::Cms::new(&settings).unwrap());
    let from = context.with_cmyk_icc(&relative_only).unwrap();
    let want = dest.lab_to_cmyk(from.cmyk_display_lab([0.0, 1.0, 1.0, 0.0]), intent).map(|v| (v * 255.0).round() as u8);
    let d = own_profile_doc(cmyk_tiff_with(ink, 4, 4, &relative_only));
    let got = cms::with_active(context.clone(), || inks(&d));
    assert!(close(&got, &want, 3), "{got:?} vs {want:?}");
    let got = cms::with_active(context, || inks(&plain(d)));
    assert!(!close(&got, &want, 10), "the document's profile gives other inks than {want:?}: {got:?}");
}

/// Convert to Destination leaves out a CMYK TIFF whose inks can't be read, which would be written
/// in RGB, also when it shows through the destination's own profile and needs no conversion.
#[test]
fn an_unreadable_cmyk_tiff_in_the_destinations_profile_is_unconverted() {
    let s = opts(json!({"output": {"conversion": "destination", "destination": cms::FOGRA51_CMYK}})).settings;
    let recoded = |blob: ImageBlob| {
        let d = own_profile_doc(blob);
        let out = crate::output::ColorOut::new(&d, &s).unwrap();
        let reading = crate::output::InkReading { own_profile: true, ..Default::default() };
        out.recode_cmyk_image(&d.images["img"], (40.0, 40.0), &s.compression, true, None, reading)
    };
    let tiff = cmyk_tiff_with([0, 255, 255, 0], 4, 4, &cms::icc_bytes(cms::FOGRA51_CMYK).unwrap());
    let read = recoded(tiff.clone());
    assert!(read.image.is_some() && !read.unconverted, "readable inks are written");

    // Its strip offset (tag 273) is past its end.
    let mut bytes = tiff.bytes.to_vec();
    let ifd = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    let entries = usize::from(u16::from_le_bytes([bytes[ifd], bytes[ifd + 1]]));
    let offset = (0..entries).map(|i| ifd + 2 + i * 12).find(|&e| u16::from_le_bytes([bytes[e], bytes[e + 1]]) == 273).unwrap();
    let past = u32::try_from(bytes.len()).unwrap() + 1024;
    bytes[offset + 8..offset + 12].copy_from_slice(&past.to_le_bytes());
    let blob = ImageBlob::new("image/tiff", bytes);
    assert!(blob.is_cmyk() && blob.cmyk().is_none() && blob.cmyk_icc_profile().is_some());
    let unread = recoded(blob);
    assert!(unread.image.is_none() && unread.unconverted);
}

/// A declared but malformed profile must be reported, even if the CMYK profile reader filters
/// it out. Keep the original ink values in both the JPEG and TIFF export paths.
#[test]
fn preserve_numbers_warns_about_malformed_cmyk_profile_metadata() {
    let ink = [0, 102, 255, 0];
    let jpeg = cmyk_jpeg_with(&flat(ink, 4), 2, 2, &[0; 64]);
    let mut incomplete = jpeg.clone();
    let marker = incomplete.windows(12).position(|bytes| bytes == b"ICC_PROFILE\0").unwrap();
    incomplete[marker + 13] = 2; // Only the first of the two declared APP2 segments is present.
    let icc = cmyk_profile(|_| {});
    let mut tiff = cmyk_tiff_with(ink, 2, 2, &icc);
    // The fixture writer emits a little-endian TIFF. Edit the ICC entry's field type in IFD0.
    let mut unknown_type = tiff.clone();
    let bytes = Arc::make_mut(&mut unknown_type.bytes);
    assert_eq!(&bytes[..4], b"II*\0");
    let ifd = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    let count = usize::from(u16::from_le_bytes(bytes[ifd..ifd + 2].try_into().unwrap()));
    let first = ifd + 2;
    let (entries, _) = bytes[first..first + 12 * count].as_chunks_mut::<12>();
    let entry = entries.iter_mut().find(|entry| entry[..2] == 34675u16.to_le_bytes()).unwrap();
    entry[2..4].copy_from_slice(&u16::MAX.to_le_bytes());
    let start = tiff.bytes.windows(icc.len()).position(|bytes| bytes == icc).unwrap();
    Arc::make_mut(&mut tiff.bytes)[start + 16..start + 20].copy_from_slice(b"RGB ");
    let untagged_tiff = ImageBlob::cmyk_tiff(&tiff.cmyk().unwrap()).unwrap();
    let cases = [
        ("invalid JPEG profile", ImageBlob::new("image/jpeg", jpeg), true),
        ("incomplete JPEG profile", ImageBlob::new("image/jpeg", incomplete), true),
        ("wrong TIFF profile color space", tiff, true),
        ("unknown TIFF ICC field type", unknown_type, true),
        ("untagged JPEG", ImageBlob::new("image/jpeg", cmyk_jpeg(&flat(ink, 4), 2, 2)), false),
        ("untagged TIFF", untagged_tiff, false),
    ];
    let options = opts(json!({"output": {"conversion": "preserveNumbers", "destination": cms::FOGRA51_CMYK, "profiles": "all"}}));
    let destination = cms::icc_bytes(cms::FOGRA51_CMYK).unwrap();
    for (case, blob, warns) in cases {
        assert!(blob.cmyk_icc_profile().is_none(), "case {case}");
        let original = blob.cmyk().unwrap().data;
        let out = export_with_report(&image_doc(blob, 2, 2), &options).unwrap();
        let expected = if warns { &[crate::output::CMYK_PROFILE_UNUSED][..] } else { &[] };
        assert_eq!(out.warnings, expected, "case {case}");
        let images = written(&out.bytes);
        assert_eq!(images.len(), 1, "case {case}");
        assert!(images[0].icc.as_deref() == Some(&*destination), "case {case} should use the destination profile");
        assert!(!images[0].data.windows(12).any(|bytes| bytes == b"ICC_PROFILE\0"), "case {case}");
        let back = import(&out.bytes).unwrap();
        assert_eq!(all_images(&back)[0].cmyk().unwrap().data, original, "case {case}");
    }
}

#[test]
fn cmyk_jpeg_reports_zip_when_it_cannot_strip_the_profile_in_place() {
    let inks = [0, 102, 255, 0, 32, 90, 200, 8, 16, 70, 180, 10, 5, 130, 220, 2];
    let mut jpeg = cmyk_jpeg_with(&inks, 2, 2, &[0; 64]);
    let marker = jpeg.windows(12).position(|bytes| bytes == b"ICC_PROFILE\0").unwrap();
    jpeg[marker + 13] = 2; // The second declared ICC segment is missing.
    let mut padded = jpeg.clone();
    padded.splice(marker - 4..marker - 4, [0, 0, 0]);
    let mut after_scan = jpeg.clone();
    let length = usize::from(u16::from_be_bytes(jpeg[marker - 2..marker].try_into().unwrap()));
    let segment = after_scan.drain(marker - 4..marker - 2 + length).collect::<Vec<_>>();
    let eoi = after_scan.len() - 2;
    assert_eq!(after_scan[eoi..], [0xff, 0xd9]);
    after_scan.splice(eoi..eoi, segment);

    for (bytes, codec, preserve, filter, warns_zip) in [
        (&padded, "jpeg", true, "FlateDecode", true),
        (&padded, "auto", true, "FlateDecode", true),
        (&padded, "jpeg", false, "FlateDecode", true),
        (&padded, "zip", true, "FlateDecode", false),
        (&after_scan, "jpeg", false, "FlateDecode", true),
        (&jpeg, "jpeg", true, "DCTDecode", false),
    ] {
        let blob = ImageBlob::new("image/jpeg", bytes.clone());
        let original = blob.cmyk().unwrap().data;
        let output = if preserve {
            json!({"conversion": "preserveNumbers", "destination": cms::FOGRA51_CMYK, "profiles": "all"})
        } else {
            json!({"conversion": "none", "profiles": "none"})
        };
        let options = opts(json!({"compression": {"color": {"compression": codec}}, "output": output}));
        let out = export_with_report(&image_doc(blob, 2, 2), &options).unwrap();
        let images = written(&out.bytes);
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].filter.as_deref(), Some(filter));
        assert!(!images[0].data.windows(12).any(|bytes| bytes == b"ICC_PROFILE\0"));
        let back = import(&out.bytes).unwrap();
        assert_eq!(all_images(&back)[0].cmyk().unwrap().data, original);
        let zip_warning = out.warnings.iter().any(|w| w.contains("ZIP instead of JPEG"));
        let profile_warning = out.warnings.iter().any(|w| w == crate::output::CMYK_PROFILE_UNUSED);
        assert_eq!(zip_warning, warns_zip, "{codec}, {output}: {:?}", out.warnings);
        assert_eq!(profile_warning, preserve, "{codec}, {output}: {:?}", out.warnings);
        assert_eq!(out.warnings.len(), usize::from(warns_zip) + usize::from(preserve), "{codec}, {output}: {:?}", out.warnings);
    }
}

#[test]
fn untagged_padded_cmyk_jpeg_keeps_its_original_dct_data() {
    let mut jpeg = cmyk_jpeg(&flat([0, 102, 255, 0], 4), 2, 2);
    let sof = jpeg.windows(2).position(|w| w == [0xff, 0xc0]).unwrap();
    jpeg.splice(sof..sof, [0, 0, 0]);
    let blob = ImageBlob::new("image/jpeg", jpeg.clone());
    assert!(blob.cmyk().is_some());
    let options = opts(json!({"output": {"profiles": "none"}}));
    let out = export_with_report(&image_doc(blob, 2, 2), &options).unwrap();
    let images = written(&out.bytes);
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].filter.as_deref(), Some("DCTDecode"));
    assert_eq!(images[0].data, jpeg);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

/// A profile that works for Relative Colorimetric can still lack a Saturation transform: it has
/// neither a table for that intent nor a perceptual one. Both image paths keep the source numbers and
/// warn in that case, and convert them with the perceptual table alone.
#[test]
fn preserve_numbers_keeps_cmyk_inks_when_the_selected_intent_is_unavailable() {
    let ink = [0, 102, 255, 0];
    let full = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let relative_only = without_tables(&full, &[b"A2B0", b"A2B2"]);
    let no_saturation = without_tables(&full, &[b"A2B2"]);
    // PDF 1.5 supports embedding the fixture's ICC version as an image profile.
    let options = opts(json!({
        "compatibility": "1.5",
        "output": {"conversion": "preserveNumbers", "destination": cms::FOGRA51_CMYK, "profiles": "all"}
    }));
    let destination = cms::icc_bytes(cms::FOGRA51_CMYK).unwrap();
    for (profile, intent, converts) in [
        (&*relative_only, cms::Intent::Saturation, false),
        (&*relative_only, cms::Intent::RelativeColorimetric, true),
        (&*no_saturation, cms::Intent::Saturation, true),
        (&*full, cms::Intent::Saturation, true),
    ] {
        for masked in [false, true] {
            let blob = cmyk_tiff_with(ink, 2, 2, profile);
            let original = blob.cmyk().unwrap().data;
            let d = if masked {
                let mut d = masked_doc(png(image::GrayImage::from_raw(2, 2, vec![255, 128, 0, 64]).unwrap()), true, false);
                d.images.insert("img".into(), blob);
                d
            } else {
                image_doc(blob, 2, 2)
            };
            let context = cms::Cms::new(&cms::ColorSettings { intent, ..cms::ColorSettings::default() }).unwrap();
            let out = cms::with_active(Arc::new(context), || export_with_report(&d, &options)).unwrap();
            let back = import(&out.bytes).unwrap();
            let inks = all_images(&back).iter().find_map(|blob| blob.cmyk()).unwrap();
            let images = written(&out.bytes);
            let image = images.iter().find(|w| w.space != "DeviceGray").unwrap();
            assert_eq!(image.smask, masked, "{intent:?}");
            if converts {
                assert_ne!(inks.data, original, "{intent:?}, masked {masked}");
                assert!(image.icc.as_deref() == Some(&*destination), "{intent:?}, masked {masked} should use the destination profile");
                assert!(out.warnings.is_empty(), "{intent:?}, masked {masked}: {:?}", out.warnings);
            } else {
                assert_eq!(out.warnings, [crate::output::CMYK_PROFILE_UNUSED], "{intent:?}, masked {masked}");
                assert_eq!(inks.data, original, "{intent:?}, masked {masked}");
                assert!(image.icc.as_deref() == Some(profile), "{intent:?}, masked {masked} should keep the original profile");
            }
        }
    }
}

/// Preserve Numbers must report profile loss if the selected intent is unavailable
/// and the output PDF version cannot embed the original profile.
#[test]
fn preserve_numbers_warns_when_pdf_version_cannot_embed_the_failed_source_profile() {
    let ink = [0, 102, 255, 0];
    let profile = without_tables(&cms::icc_bytes(cms::FOGRA52_CMYK).unwrap(), &[b"A2B0", b"A2B2"]);
    assert_eq!(profile[8], 4);
    let options = opts(json!({
        "compatibility": "1.4",
        "output": {"conversion": "preserveNumbers", "destination": cms::FOGRA51_CMYK, "profiles": "all"}
    }));
    let blob = ImageBlob::new("image/jpeg", cmyk_jpeg_with(&flat(ink, 4), 2, 2, &profile));
    let original = blob.cmyk().unwrap().data;
    let context = cms::Cms::new(&cms::ColorSettings { intent: cms::Intent::Saturation, ..cms::ColorSettings::default() }).unwrap();
    let context = Arc::new(context);
    let destination = cms::icc_bytes(cms::FOGRA51_CMYK).unwrap();
    for masked in [false, true] {
        let d = if masked {
            let mut d = masked_doc(png(image::GrayImage::from_raw(2, 2, vec![255, 128, 0, 64]).unwrap()), true, false);
            d.images.insert("img".into(), blob.clone());
            d
        } else {
            image_doc(blob.clone(), 2, 2)
        };
        let out = cms::with_active(context.clone(), || export_with_report(&d, &options)).unwrap();
        let images = written(&out.bytes);
        let image = images.iter().find(|w| w.space != "DeviceGray").unwrap();
        assert_eq!(image.smask, masked);
        assert!(image.icc.as_deref() == Some(&*destination));
        let back = import(&out.bytes).unwrap();
        assert_eq!(all_images(&back).iter().find_map(|blob| blob.cmyk()).unwrap().data, original);
        assert!(out.warnings.iter().any(|warning| warning.contains("source profile was omitted")), "{:?}", out.warnings);
        assert!(!image.data.windows(12).any(|bytes| bytes == b"ICC_PROFILE\0"));
    }
}

#[test]
fn preserve_numbers_omits_cmyk_jpeg_when_its_profile_cannot_be_removed() {
    let profile = without_tables(&cms::icc_bytes(cms::FOGRA52_CMYK).unwrap(), &[b"A2B0", b"A2B2"]);
    let mut frame = cmyk_jpeg(&flat([0, 102, 255, 0], 4), 2, 2);
    // Above the CMYK decoder's pixel limit and below the PDF writer's passthrough limit.
    let sof = frame.windows(2).position(|w| w == [0xff, 0xc0]).unwrap();
    frame[sof + 5..sof + 9].copy_from_slice(&[0x20, 0x08, 0x20, 0x08]);
    let mut jpeg = vectorcraft_doc::cmyk::jpeg_with_icc(&frame, &profile).unwrap();
    let marker = jpeg.windows(12).position(|bytes| bytes == b"ICC_PROFILE\0").unwrap();
    jpeg.splice(marker - 4..marker - 4, [0, 0, 0]);
    let blob = ImageBlob::new("image/jpeg", jpeg.clone());
    assert!(blob.cmyk_icc_profile().as_deref() == Some(profile.as_slice()));
    assert!(blob.is_cmyk() && blob.cmyk().is_none());
    let doc = image_doc(blob, 2, 2);
    let context = Arc::new(cms::Cms::new(&cms::ColorSettings { intent: cms::Intent::Saturation, ..cms::ColorSettings::default() }).unwrap());
    let export = |compatibility| {
        let settings = opts(json!({
            "compatibility": compatibility,
            "output": {"conversion": "preserveNumbers", "destination": cms::FOGRA51_CMYK, "profiles": "all"}
        }));
        cms::with_active(context.clone(), || export_with_report(&doc, &settings)).unwrap()
    };
    let kept = export("1.5");
    let images = written(&kept.bytes);
    assert_eq!(images.len(), 1);
    assert!(images[0].data == jpeg);
    assert_eq!(kept.warnings, [crate::output::CMYK_PROFILE_UNUSED]);

    let omitted = export("1.4");
    assert!(written(&omitted.bytes).is_empty(), "{:?}", omitted.warnings);
    assert_eq!(omitted.warnings, ["an image couldn't be decoded and is missing from the picture"]);

    // Requesting ZIP forces the retry. With only the destination profile requested, the DCT
    // stream is eligible for passthrough but the PDF image must use the destination color space.
    let destination_only = opts(json!({
        "compatibility": "1.5",
        "compression": {"color": {"compression": "zip"}},
        "output": {"conversion": "preserveNumbers", "destination": cms::FOGRA51_CMYK, "profiles": "destination"}
    }));
    let untagged = cms::with_active(context.clone(), || export_with_report(&doc, &destination_only)).unwrap();
    let images = written(&untagged.bytes);
    assert_eq!(images.len(), 1);
    assert!(images[0].data == jpeg);
    assert!(images[0].icc.as_deref() == Some(&*cms::icc_bytes(cms::FOGRA51_CMYK).unwrap()));
}

/// The warnings that name the profile `name`, of those in `warnings`.
fn naming(name: &str, warnings: Vec<String>) -> Vec<String> {
    warnings.into_iter().filter(|w| w.contains(name)).collect()
}

/// The warning that the CMYK output profile `name` lacks the tables `tables`.
fn incomplete(name: &str, tables: &str) -> String {
    format!("the CMYK profile “{name}” has no {tables} table, which an output profile needs for the colorimetric intents")
}

/// `doc` with another CMYK image, which embeds `icc` too.
fn with_second_image(mut doc: Document, icc: &[u8]) -> Document {
    doc.images.insert("second".into(), cmyk_tiff_with([9, 0, 0, 90], 4, 4, icc));
    let mut second = Node::clone(&doc.layers[0].children().unwrap()[0]);
    second.id = doc.alloc_id();
    let NodeKind::Image(im) = &mut second.kind else { panic!("an image") };
    im.key = "second".into();
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 1, second).unwrap();
    doc
}

/// An image of a PSD with process plates and the spot plate "Press Violet", which embeds `icc`. The
/// plate's swatch is a spot color with `spot`, else a process color, in whose inks the plate is written.
fn spot_psd_doc(icc: Option<&[u8]>, spot: bool) -> Document {
    use vectorcraft_doc::separated::{InkPlate, Separated};

    let plate = |name: &str, cmyk, sample| InkPlate { name: name.into(), cmyk, data: vec![sample; 16] };
    let violet = [0.5, 0.6, 0.0, 0.0];
    let mut plates: Vec<_> = cms::PROCESS_PLATES.into_iter().zip([0, 102, 255, 0]).map(|(name, sample)| plate(name, [0.0; 4], sample)).collect();
    plates.push(plate("Press Violet", violet, 180));
    let separated = Separated::new(4, 4, plates).unwrap().with_psd_equivalents(vec![("Press Violet".into(), violet)]);
    let mut d = image_doc(ImageBlob::psd_separated_tiff(&separated, None, None, icc).unwrap(), 4, 4);
    let [c, m, y, k] = violet;
    d.swatches.push(Swatch { name: "Press Violet".into(), paint: Paint::solid(Color::cmyk(c, m, y, k)), spot, global: true });
    d
}

/// [`spot_psd_doc`] with a gradient in the swatch of its spot plate. That is no color, so the plate is
/// written in the process inks that the image holds for it.
fn gradient_psd_doc(icc: &[u8]) -> Document {
    let mut d = spot_psd_doc(Some(icc), false);
    d.swatches.last_mut().unwrap().paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, cyan_to_black()))));
    d
}

/// A PSD whose solid and gradient swatches both print in process inks. A profile that cannot take
/// the solid swatch's color leaves the image and both spot equivalents in the document's CMYK space.
#[test]
fn a_psd_with_a_rejected_profile_mixes_both_spot_plates_in_document_inks() {
    use vectorcraft_doc::separated::{InkPlate, Separated};

    let full = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let one_way = without_tables(&full, &[b"B2A0", b"B2A1", b"B2A2"]);
    let mut doc = gradient_psd_doc(&one_way);
    doc.color_profiles.cmyk = Some(GENERIC_CMYK.into());
    let mut plates = doc.images["img"].separated().unwrap().plates.clone();
    plates.last_mut().unwrap().cmyk = [0.15, 0.0, 0.0, 0.7];
    let solid_inks = [0.0, 0.5, 0.0, 0.0];
    let [c, m, y, k] = solid_inks;
    plates.push(InkPlate { name: "Rose".into(), cmyk: solid_inks, data: vec![185; 16] });
    doc.swatches.push(Swatch { name: "Rose".into(), paint: Paint::solid(Color::cmyk(c, m, y, k)), spot: false, global: true });
    let separated = Separated::new(4, 4, plates).unwrap();
    let embedded_space = separated.clone().with_psd_equivalents(vec![("Press Violet".into(), [0.9, 0.0, 0.0, 0.0]), ("Rose".into(), solid_inks)]);
    let mut untagged = doc.clone();
    untagged.images.insert("img".into(), ImageBlob::psd_separated_tiff(&separated, None, None, None).unwrap());
    doc.images.insert("img".into(), ImageBlob::psd_separated_tiff(&embedded_space, None, None, Some(&one_way)).unwrap());

    let export = |doc: &Document| {
        let out = export_with_report(doc, &opts(json!({"output": {"profiles": "all"}}))).unwrap();
        let imported = import(&out.bytes).unwrap();
        let inks = all_images(&imported).into_iter().find_map(|blob| blob.cmyk()).unwrap().data;
        (inks, out.warnings.iter().any(|w| w == crate::output::PSD_PROFILE_UNUSED))
    };
    assert_eq!(export(&doc), (export(&untagged).0, true));

    let process = |doc: &Document, preserve: bool| {
        let settings = serde_json::from_value(json!({"output": {"mode": "separations"}, "color": {"preserveNumbers": preserve}})).unwrap();
        let job = plan(doc, &PrintOptions { settings, ..Default::default() }).unwrap();
        let samples: Vec<_> = job.plates.iter().map(|plate| plate.images["img"].coverage().unwrap().2).collect();
        assert_eq!(samples.len(), 4);
        (samples, job.warnings.iter().any(|w| w == crate::output::PSD_PROFILE_UNUSED))
    };
    for preserve in [false, true] {
        assert_eq!(process(&doc, preserve), (process(&untagged, preserve).0, true), "preserve numbers: {preserve}");
    }
}

/// [`spot_psd_doc`] whose image holds no process inks for its spot plate in its profile, which its
/// plates don't use then.
fn bare_psd_doc(icc: &[u8]) -> Document {
    use vectorcraft_doc::separated::Separated;

    let mut d = spot_psd_doc(Some(icc), true);
    let plates = d.images["img"].separated().unwrap().plates.clone();
    let bare = Separated::new(4, 4, plates).unwrap();
    d.images.insert("img".into(), ImageBlob::psd_separated_tiff(&bare, None, None, Some(icc)).unwrap());
    d
}

/// An export uses the CMYK output profile that an image embeds without the table which reads its inks
/// for the colorimetric intents, and names the profile and the tables it lacks once. An image that
/// isn't written, one that doesn't use its profile and one whose profile has that table give no such
/// warning. Neither does an input profile, which needs its perceptual table only. A PSD image whose spot
/// plate is written in the process inks of its swatch needs the table that gives those inks too.
#[test]
fn an_export_names_the_cmyk_output_profile_of_an_image_without_a_colorimetric_table() {
    let ink = [0u8, 102, 255, 0];
    let full = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let name = cms::IccProfile::from_bytes(None, &full).unwrap().name;
    let both = without_tables(&full, &[b"A2B1", b"B2A1"]);
    let mut input = both.clone();
    input[12..16].copy_from_slice(b"scnr");
    let cmyk = |icc: &[u8]| image_doc(cmyk_tiff_with(ink, 4, 4, icc), 4, 4);
    let own = own_profile_doc(cmyk_tiff_with(ink, 4, 4, &both));
    let mut documents = own.clone();
    let id = documents.layers[0].children().unwrap()[0].id;
    documents.node_mut(id).unwrap().extras_mut().embedded_profile = false;
    let mut hidden = cmyk(&both);
    Arc::make_mut(&mut hidden.layers[0]).visible = false;
    let mut masked = masked_doc(png(image::GrayImage::from_raw(2, 2, vec![255, 128, 0, 64]).unwrap()), true, false);
    masked.images.insert("img".into(), cmyk_tiff_with(ink, 2, 2, &both));
    let two = with_second_image(cmyk(&both), &both);
    const PRESS: &str = "Export Test PSD in the Document Profile";
    cms::register_icc(&both, Some(PRESS.into())).unwrap();
    let psd = spot_psd_doc(Some(&both), true);
    let mut psd_in_document_profile = own_profile_doc(psd.images["img"].clone());
    psd_in_document_profile.swatches = psd.swatches;
    psd_in_document_profile.color_profiles.cmyk = Some(PRESS.into());

    let kept = json!({"compatibility": "1.5", "output": {"profiles": "all"}});
    let untagged = json!({"output": {"profiles": "none"}});
    let to = |conversion: &str| json!({"output": {"conversion": conversion, "destination": cms::FOGRA51_CMYK}});
    let (preserved, converted) = (to("preserveNumbers"), to("destination"));
    let tables = Some("A2B1 or B2A1");
    let no_inks = without_tables(&full, &[b"B2A1"]);
    for (what, doc, settings, want) in [
        ("tagged with its profile", cmyk(&both), &kept, tables),
        ("two images with one profile", two, &kept, tables),
        ("converted from its profile", cmyk(&both), &preserved, tables),
        ("with an opacity mask", masked, &preserved, tables),
        ("of an RGB document, shown through its profile", own, &converted, tables),
        ("of an RGB document, shown through the document's", documents, &converted, None),
        ("without profiles", cmyk(&both), &untagged, None),
        ("on a hidden layer", hidden, &kept, None),
        ("without the A2B1 table alone", cmyk(&without_tables(&full, &[b"A2B1"])), &kept, Some("A2B1")),
        ("without the B2A1 table alone", cmyk(&no_inks), &kept, None),
        ("with both tables", cmyk(&full), &kept, None),
        ("with an input profile", cmyk(&input), &kept, None),
        ("of a PSD with a spot ink, tagged with its profile", spot_psd_doc(Some(&both), true), &kept, tables),
        ("of a PSD with a spot ink, converted from its profile", spot_psd_doc(Some(&both), true), &converted, tables),
        ("of a PSD shown in its own profile matching the document's, tagged", psd_in_document_profile.clone(), &kept, tables),
        ("of a PSD shown in its own profile matching the document's, converted", psd_in_document_profile, &converted, tables),
        ("of a PSD with a spot ink, without profiles", spot_psd_doc(Some(&both), true), &untagged, None),
        ("of a PSD with a spot ink, without the B2A1 table alone", spot_psd_doc(Some(&no_inks), true), &kept, None),
        ("of a PSD in process inks, without the B2A1 table alone", spot_psd_doc(Some(&no_inks), false), &untagged, Some("B2A1")),
        ("of a PSD whose swatch is a gradient, without the B2A1 table alone", gradient_psd_doc(&no_inks), &kept, None),
    ] {
        let out = export_with_report(&doc, &opts(settings.clone())).unwrap();
        assert_eq!(naming(&name, out.warnings), Vec::from_iter(want.map(|tables| incomplete(&name, tables))), "{what}");
    }
    assert!(cms::unregister_icc(PRESS));
}

/// A CMYK image whose numbers stay the same uses its ICC profile only when the PDF can tag it.
#[test]
fn an_export_names_an_incomplete_image_profile_only_when_its_tag_is_written() {
    let full = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let mut icc = without_tables(&full, &[b"A2B1"]);
    icc[8] = 4;
    icc[9] = 0x20;
    let name = cms::IccProfile::from_bytes(None, &icc).unwrap().name;
    let plain = image_doc(cmyk_tiff_with([0, 102, 255, 0], 4, 4, &icc), 4, 4);
    let psd = spot_psd_doc(Some(&icc), true);
    for (version, tagged) in [("1.4", false), ("1.7", true)] {
        let settings = opts(json!({"compatibility": version, "output": {"profiles": "all"}}));
        for doc in [&plain, &psd] {
            let out = export_with_report(doc, &settings).unwrap();
            assert_eq!(written(&out.bytes).iter().any(|image| image.icc.as_deref() == Some(icc.as_slice())), tagged, "{version}");
            let want = tagged.then(|| incomplete(&name, "A2B1"));
            assert_eq!(naming(&name, out.warnings), Vec::from_iter(want), "{version}");
        }
    }
}

/// An export writes the process plates of a PSD image with the profile that the image embeds, though no
/// color separates into it, when the spot plate is written as a spot ink. The swatch of a plate in
/// process inks separates into the profile with relative colorimetric when it has no other table, and
/// with a profile that takes no colors the inks are the document's, with a warning.
#[test]
fn an_export_keeps_the_profile_of_a_psd_that_takes_the_color_of_its_spot_ink() {
    let full = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let relative_only = without_tables(&full, &[b"B2A0", b"B2A2"]);
    let one_way = without_tables(&full, &[b"B2A0", b"B2A1", b"B2A2"]);
    let options = opts(json!({"compatibility": "1.5", "output": {"profiles": "all"}}));
    let settings = cms::ColorSettings { intent: cms::Intent::Saturation, ..cms::ColorSettings::default() };
    let context = Arc::new(cms::Cms::new(&settings).unwrap());
    for (what, icc, spot, kept) in [
        ("a spot ink, and a profile that takes no colors", &one_way, true, true),
        ("process inks, and a profile that takes colors with one intent", &relative_only, false, true),
        ("process inks, and a profile that takes no colors", &one_way, false, false),
    ] {
        let doc = spot_psd_doc(Some(icc), spot);
        let out = cms::with_active(context.clone(), || export_with_report(&doc, &options)).unwrap();
        let tagged = written(&out.bytes).iter().any(|image| image.icc.as_deref() == Some(icc.as_slice()));
        let unused = out.warnings.iter().filter(|w| *w == crate::output::PSD_PROFILE_UNUSED).count();
        assert_eq!((tagged, unused), (kept, usize::from(!kept)), "{what}");
    }
}

/// Plates, PostScript and a composite PDF of an image whose inks they read through the CMYK output
/// profile it embeds name that profile once when it lacks the table for it. Composite PostScript reads
/// an image of an RGB document through the profile that the document shows it through. The preview of
/// plates and PostScript names the same profiles.
#[test]
fn a_print_job_names_the_cmyk_output_profile_of_an_image_without_a_colorimetric_table() {
    let ink = [0u8, 102, 255, 0];
    let full = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let name = cms::IccProfile::from_bytes(None, &full).unwrap().name;
    let both = without_tables(&full, &[b"A2B1", b"B2A1"]);
    let cmyk = |icc: &[u8]| image_doc(cmyk_tiff_with(ink, 4, 4, icc), 4, 4);
    let own = own_profile_doc(cmyk_tiff_with(ink, 4, 4, &both));
    let mut documents = own.clone();
    let id = documents.layers[0].children().unwrap()[0].id;
    documents.node_mut(id).unwrap().extras_mut().embedded_profile = false;
    let mut hidden = cmyk(&both);
    Arc::make_mut(&mut hidden.layers[0]).visible = false;
    let two = with_second_image(cmyk(&both), &both);
    // The PDF of a print job takes image profiles up to version 4.2, and the others here have a later version.
    let mut taggable = both.clone();
    (taggable[8], taggable[9]) = (4, 0x20);
    let no_inks = without_tables(&full, &[b"B2A1"]);
    let saturation_only = without_tables(&full, &[b"B2A0", b"B2A1"]);
    let tables = Some("A2B1 or B2A1");
    let [plates, in_rip, composite] = ["separations", "inRipSeparations", "composite"].map(|mode| json!({"output": {"mode": mode}}));
    let [level_two, level_three] = ["2", "3"].map(|level| json!({"output": {"mode": "composite"}, "graphics": {"postscript": level}}));
    let separated_again = json!({"output": {"mode": "separations"}, "color": {"preserveNumbers": false}});
    let mut spot_only = separated_again.clone();
    spot_only["output"]["inks"] = json!(cms::PROCESS_PLATES.map(|name| json!({"name": name, "print": false})));
    let saturation = json!({"output": {"mode": "separations"}, "color": {"intent": "saturation"}});
    for (what, doc, settings, postscript, want) in [
        ("plates", &cmyk(&both), &plates, false, tables),
        ("plates of two images with one profile", &two, &plates, false, tables),
        ("PostScript plates", &cmyk(&both), &plates, true, tables),
        ("plates of the output device", &cmyk(&both), &in_rip, true, tables),
        ("native PSD plates of the output device", &spot_psd_doc(Some(&both), true), &in_rip, true, None),
        ("native PSD spot plates in composite PostScript level 3", &spot_psd_doc(Some(&both), true), &level_three, true, None),
        ("a PSD with a spot ink in composite PostScript level 2", &spot_psd_doc(Some(&both), true), &level_two, true, tables),
        ("a PSD in process inks in composite PostScript", &spot_psd_doc(Some(&both), false), &level_three, true, tables),
        ("a composite PDF", &cmyk(&taggable), &composite, false, tables),
        ("a composite PDF that can't name the profile as the image's own", &cmyk(&both), &composite, false, None),
        ("composite PostScript", &cmyk(&both), &composite, true, tables),
        ("composite PostScript of an RGB document", &own, &composite, true, tables),
        ("the same with the document's profile", &documents, &composite, true, None),
        ("plates of that document", &documents, &plates, true, tables),
        ("plates without the layer of the image", &hidden, &plates, false, None),
        ("plates of an image whose profile has the table", &cmyk(&no_inks), &plates, false, None),
        ("plates of a PSD with a spot ink", &spot_psd_doc(Some(&both), true), &separated_again, false, tables),
        ("only the spot plate of that PSD", &spot_psd_doc(Some(&both), true), &spot_only, false, None),
        ("the same without the B2A1 table alone", &spot_psd_doc(Some(&no_inks), true), &separated_again, false, None),
        ("the amounts of a PSD with a spot ink", &spot_psd_doc(Some(&both), true), &plates, false, None),
        ("the amounts of a PSD in process inks", &spot_psd_doc(Some(&no_inks), false), &plates, false, Some("B2A1")),
        ("a PSD swatch separated with its saturation table alone", &spot_psd_doc(Some(&saturation_only), false), &saturation, false, Some("B2A1")),
        ("the amounts of a PSD whose swatch is a gradient", &gradient_psd_doc(&no_inks), &plates, false, None),
        ("plates of a PSD without process inks for its spot ink", &bare_psd_doc(&both), &separated_again, false, None),
    ] {
        let settings: PrintSettings = serde_json::from_value(settings.clone()).unwrap();
        let want = Vec::from_iter(want.map(|tables| incomplete(&name, tables)));
        // The writer of a composite PDF gives the warnings for its images, so its preview has none.
        if postscript || settings.output.mode.separates() {
            let preview = preview_for_output(doc, &settings, postscript).unwrap();
            assert_eq!(naming(&name, preview.warnings), want, "the preview of {what}");
        }
        let options = PrintOptions { settings, postscript, ..Default::default() };
        let warnings = if postscript { plan(doc, &options).unwrap().warnings } else { print(doc, &options).unwrap().warnings };
        assert_eq!(naming(&name, warnings), want, "{what}");
    }
}

/// A black square in an RGB document, whose opacity mask is CMYK image `blob`, shown through the profile
/// it embeds.
fn image_as_mask_doc(blob: ImageBlob) -> Document {
    let mut d = own_profile_doc(blob);
    let mut mask = Node::clone(&d.layers[0].children().unwrap()[0]);
    let id = mask.id;
    mask.id = d.alloc_id();
    let look = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 0.0)), Paint::None, 0.0);
    let square = Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), look);
    *d.node_mut(id).unwrap() = square.with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true))));
    d
}

/// A print job and its preview name the incomplete profile of an image in an opacity mask when the
/// output reads the inks through it. PostScript does where the document shows the image in that profile,
/// also for a PSD whose plates print as they are outside a mask. The composite PDF page for an output
/// device that separates converts each such image. The plates of a PDF hold the amounts as they are.
#[test]
fn a_print_job_names_the_incomplete_profile_of_an_image_in_an_opacity_mask() {
    let full = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let name = cms::IccProfile::from_bytes(None, &full).unwrap().name;
    let icc = without_tables(&full, &[b"A2B1", b"B2A1"]);
    let masked = image_as_mask_doc(cmyk_tiff_with([0, 102, 255, 0], 4, 4, &icc));
    let complete = image_as_mask_doc(cmyk_tiff_with([0, 102, 255, 0], 4, 4, &full));
    let psd = image_as_mask_doc(spot_psd_doc(Some(&icc), true).images["img"].clone());
    let change = |edit: &dyn Fn(&mut vectorcraft_doc::OpacityMask)| {
        let mut d = masked.clone();
        let id = d.layers[0].children().unwrap()[0].id;
        edit(d.node_mut(id).unwrap().extras_mut().mask.as_deref_mut().unwrap());
        d
    };
    let disabled = change(&|mask| mask.disabled = true);
    let in_document_profile = change(&|mask| Arc::make_mut(&mut mask.art).extras_mut().embedded_profile = false);
    for (what, doc, mode, postscript, named) in [
        ("PostScript plates", &masked, "separations", true, true),
        ("PostScript for an output device that separates", &masked, "inRipSeparations", true, true),
        ("a PSD in such a page", &psd, "inRipSeparations", true, true),
        ("a PDF page for an output device that separates", &masked, "inRipSeparations", false, true),
        ("plates in a PDF", &masked, "separations", false, false),
        ("a disabled mask", &disabled, "inRipSeparations", false, false),
        ("PostScript plates of a disabled mask", &disabled, "separations", true, false),
        ("PostScript plates of an image in the document's profile", &in_document_profile, "separations", true, false),
        ("a PDF page with an image in the document's profile", &in_document_profile, "inRipSeparations", false, true),
        ("PostScript plates with a complete profile", &complete, "separations", true, false),
    ] {
        let settings: PrintSettings = serde_json::from_value(json!({"output": {"mode": mode}})).unwrap();
        let want = Vec::from_iter(named.then(|| incomplete(&name, "A2B1 or B2A1")));
        assert_eq!(naming(&name, preview_for_output(doc, &settings, postscript).unwrap().warnings), want, "the preview of {what}");
        let options = PrintOptions { settings, postscript, ..Default::default() };
        let warnings = if postscript { plan(doc, &options).unwrap().warnings } else { print(doc, &options).unwrap().warnings };
        assert_eq!(naming(&name, warnings), want, "{what}");
    }
}

/// Plates of a PSD image whose spot plate prints in the process inks of its swatch separate that color
/// into the profile of the image with the job's intent, or with relative colorimetric when the profile
/// takes colors only with that one. With a profile that takes none they are those of the image without
/// a profile, and the job says so once.
#[test]
fn plates_of_a_psd_mix_its_spot_ink_into_a_profile_that_takes_colors() {
    let full = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let plates = |d: &Document, intent: &str, printer: &str, preserve: bool| {
        let color = json!({"profile": printer, "intent": intent, "preserveNumbers": preserve});
        let settings = serde_json::from_value(json!({"output": {"mode": "separations"}, "color": color})).unwrap();
        let plan = plan(d, &PrintOptions { settings, ..Default::default() }).unwrap();
        let named = plan.sheets.iter().map(|sheet| {
            let samples = plan.plates[sheet.plate.unwrap()].images["img"].coverage().unwrap().2;
            (sheet.ink.as_ref().unwrap().name.clone(), samples)
        });
        let samples: std::collections::BTreeMap<String, Vec<u8>> = named.collect();
        (samples, plan.warnings.iter().filter(|w| *w == crate::output::PSD_PROFILE_UNUSED).count())
    };
    let untagged = spot_psd_doc(None, false);

    // The image keeps its amounts with Preserve CMYK Numbers, so only the color of the swatch separates.
    let relative_only = spot_psd_doc(Some(&without_tables(&full, &[b"B2A0", b"B2A2"])), false);
    let (own, warnings) = plates(&relative_only, "relativeColorimetric", "", true);
    assert_eq!((own.len(), warnings), (4, 0));
    assert_ne!(own, plates(&untagged, "relativeColorimetric", "", true).0);
    for intent in ["perceptual", "saturation"] {
        assert_eq!(plates(&relative_only, intent, "", true), (own.clone(), 0), "{intent}");
    }

    let icc = without_tables(&full, &[b"B2A0", b"B2A1", b"B2A2"]);
    let one_way = spot_psd_doc(Some(&icc), false);
    for (printer, preserve) in [("", false), ("", true), (cms::FOGRA51_CMYK, false), (cms::FOGRA51_CMYK, true)] {
        let (documents, warnings) = plates(&untagged, "saturation", printer, preserve);
        assert_eq!(warnings, 0, "{printer}, {preserve}");
        assert_eq!(plates(&one_way, "saturation", printer, preserve), (documents, 1), "{printer}, {preserve}");
    }

    // A spot ink with a plate of its own takes no process inks, so that profile reads the other plates.
    let (own, warnings) = plates(&spot_psd_doc(Some(&icc), true), "saturation", "", false);
    assert_eq!((own.len(), warnings), (5, 0));
    assert_eq!(own["Press Violet"], [180; 16]);
    assert_ne!(own, plates(&spot_psd_doc(None, true), "saturation", "", false).0);
    let source = cms::active().with_cmyk_icc(&icc).unwrap();
    let want = source.inks_in(&cms::active(), &Color::cmyk(0.0, 0.4, 1.0, 0.0), cms::Intent::Saturation);
    for (ink, want) in cms::PROCESS_PLATES.into_iter().zip(want) {
        let (sample, want) = (own[ink][0], (want * 255.0).round() as u8);
        assert!(sample.abs_diff(want) <= 10, "{ink}: {sample}, not {want}");
    }
}

/// When CMYK colors are DeviceCMYK in the output intent's profile, a CMYK image that carries that
/// profile is DeviceCMYK too, and with `none` so is one that carries another profile; elsewhere
/// it keeps its own (#1954).
#[test]
fn a_cmyk_image_in_the_output_intents_profile_is_device_cmyk() {
    let ink = [0u8, 102, 255, 0];
    let working = cms::icc_bytes(&cms::active_settings().cmyk).unwrap();
    let other = cmyk_profile(|_| {});
    let export = |icc: &[u8], s: serde_json::Value| {
        let tiff = cmyk_tiff_with(ink, 4, 4, icc);
        let inks = tiff.cmyk().unwrap().data;
        let d = image_doc(tiff, 4, 4);
        let out = export_with_report(&d, &opts(s.clone())).unwrap_or_else(|e| panic!("{s}: {e}"));
        let w: Vec<Written> = written(&out.bytes).into_iter().filter(|w| w.space != "DeviceGray").collect();
        assert_eq!(w.len(), 1, "{s}: {w:?}");
        assert_eq!(blobs(&import(&out.bytes).unwrap())[0].cmyk().unwrap().data, inks, "{s}: the inks as they were");
        w.into_iter().next().unwrap()
    };
    for s in [json!({"standard": "pdfX4"}), json!({"standard": "pdfX3"}), json!({"standard": "pdfX4", "output": {"profiles": "none"}})] {
        let w = export(&working, s.clone());
        assert_eq!((w.space.as_str(), w.icc_n), ("DeviceCMYK", None), "{s}: the output intent's profile");
    }
    let w = export(&other, json!({"standard": "pdfX4"}));
    assert!((w.space.as_str(), w.icc.as_deref()) == ("ICCBased", Some(other.as_slice())), "another profile is kept: {w:?}");
    let w = export(&other, json!({"standard": "pdfX4", "output": {"profiles": "none"}}));
    assert_eq!((w.space.as_str(), w.icc_n), ("DeviceCMYK", None), "with none: {w:?}");
    // Without an output intent, the image keeps the profile it carries.
    let w = export(&working, json!({"output": {"profiles": "all"}}));
    assert!(w.space == "ICCBased" && w.icc.as_deref() == Some(&*working), "{w:?}");
}

/// A DeviceCMYK image in a file with a PDF/X output intent of CMYK opens tagged with the intent's
/// profile, so a CMYK image written as DeviceCMYK in that profile opens with it again. Without an
/// output intent it opens untagged.
#[test]
fn a_device_cmyk_image_opens_with_the_pdfx_output_intents_profile() {
    let ink = [0u8, 102, 255, 0];
    let working = cms::icc_bytes(&cms::active_settings().cmyk).unwrap();
    for (s, tagged) in [(json!({"standard": "pdfX4"}), true), (json!({"standard": "pdfX3"}), true), (json!({}), false)] {
        let d = image_doc(cmyk_tiff_with(ink, 4, 4, &working), 4, 4);
        let out = export_with_report(&d, &opts(s.clone())).unwrap_or_else(|e| panic!("{s}: {e}"));
        let w: Vec<Written> = written(&out.bytes).into_iter().filter(|w| w.space != "DeviceGray").collect();
        assert!(w.len() == 1 && w[0].space == "DeviceCMYK", "{s}: {w:?}");
        let opened = import(&out.bytes).unwrap();
        let icc = blobs(&opened)[0].cmyk_icc_profile();
        assert_eq!(icc.as_deref(), tagged.then_some(&*working), "{s}");
    }
}

/// In a file whose catalog has a CMYK `/GTS_PDFX` output intent, a DeviceCMYK image opens tagged
/// with the intent's profile; another kind of output intent tags nothing, and neither does the
/// intent on a page whose resources replace DeviceCMYK with a `/DefaultCMYK`.
#[test]
fn a_device_cmyk_image_takes_the_output_intent_unless_a_default_cmyk_replaces_it() {
    let (intent, other) = (cmyk_profile(|_| {}), cms::icc_bytes(&cms::active_settings().cmyk).unwrap().to_vec());
    assert_ne!(intent, other);
    let image = [(cmyk_dict(2, 2, ""), flat([0, 102, 255, 0], 4))];
    let profiles = [stream("/N 4", &intent), stream("/N 4", &other)];
    let pdfx = "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (Test) /DestOutputProfile 6 0 R >>] ";
    let pdfa = "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFA1 /OutputConditionIdentifier (Test) /DestOutputProfile 6 0 R >>] ";
    let default_cmyk = "/ColorSpace << /DefaultCMYK [/ICCBased 7 0 R] >> ";
    for (catalog, resources, expected) in [(pdfx, "", Some(&intent)), ("", "", None), (pdfa, "", None), (pdfx, default_cmyk, None)] {
        let d = import(&pdf_with(&image, &profiles, catalog, resources)).unwrap();
        let b = blobs(&d);
        assert_eq!(b.len(), 1, "{catalog} {resources}");
        assert_eq!(b[0].cmyk().unwrap().data, flat([0, 102, 255, 0], 4), "{catalog} {resources}: the inks as they were");
        assert_eq!(b[0].cmyk_icc_profile().as_deref(), expected.map(Vec::as_slice), "{catalog} {resources}");
    }
}

/// A `/DefaultCMYK` stops the output intent from tagging a DeviceCMYK image only where it is in
/// scope: on the page's own image when only a form on the page has one, the image keeps the
/// intent's profile; drawn inside that form, it opens untagged; and the same image drawn on a page
/// with a `/DefaultCMYK` and then on a page without one opens untagged on the first and tagged on
/// the second.
#[test]
fn the_output_intent_tags_a_device_cmyk_image_only_where_no_default_cmyk_is_in_scope() {
    let (intent, other) = (cmyk_profile(|_| {}), cms::icc_bytes(&cms::active_settings().cmyk).unwrap().to_vec());
    let default = "/ColorSpace << /DefaultCMYK [/ICCBased 8 0 R] >>";
    // Objects: 1 catalog, 2 pages, 3 and 4 the pages, 5 their content, 6 the image, 7 and 8 the
    // profiles, 9 a form with a `/DefaultCMYK`.
    let file = |pages: &[&str], content: &str, form: &str| {
        let kids: String = (0..pages.len()).map(|i| format!("{} 0 R ", 3 + i)).collect();
        let page = |res: &str| format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 100] /Resources << {res} >> /Contents 5 0 R >>").into_bytes();
        let form_dict = format!("/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << /XObject << /Im0 6 0 R >> {default} >>");
        pdf_of(&[
            b"<< /Type /Catalog /Pages 2 0 R /OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (Test) /DestOutputProfile 7 0 R >>] >>".to_vec(),
            format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", pages.len()).into_bytes(),
            page(pages[0]),
            page(pages.get(1).copied().unwrap_or("")),
            stream("", content.as_bytes()),
            stream(&format!("/Type /XObject /Subtype /Image {}", cmyk_dict(2, 2, "")), &flat([0, 102, 255, 0], 4)),
            stream("/N 4", &intent),
            stream("/N 4", &other),
            stream(&form_dict, form.as_bytes()),
        ])
    };
    let image = "q 50 0 0 50 10 10 cm /Im0 Do Q ";
    let form = "q 50 0 0 50 80 10 cm /Fm0 Do Q ";
    let cases = [
        (file(&["/XObject << /Im0 6 0 R /Fm0 9 0 R >>"], &format!("{image}{form}"), "0 0 0 1 k 0 0 1 1 re f"), vec![Some(&intent)]),
        (file(&["/XObject << /Fm0 9 0 R >>"], form, "/Im0 Do"), vec![None]),
        (file(&[&format!("/XObject << /Im0 6 0 R >> {default}"), "/XObject << /Im0 6 0 R >>"], image, ""), vec![None, Some(&intent)]),
    ];
    for (i, (bytes, expected)) in cases.into_iter().enumerate() {
        let d = import(&bytes).unwrap();
        let profiles: Vec<Option<Vec<u8>>> = all_images(&d).iter().map(|b| b.cmyk_icc_profile().map(|p| p.to_vec())).collect();
        assert_eq!(profiles, expected.into_iter().map(|p| p.cloned()).collect::<Vec<_>>(), "case {i}");
    }
}

/// With Don't Include Profiles set, a CMYK JPEG kept as it is is DeviceCMYK without its own
/// `ICC_PROFILE` segments, its compressed inks unchanged; one resampled and compressed again is
/// written without a profile too. Left unset, the JPEG data stays as it is.
#[test]
fn a_set_dont_include_profiles_takes_a_cmyk_jpegs_profile_out() {
    let ink = [0u8, 102, 255, 0];
    let icc = cmyk_profile(|_| {});
    let jpg = cmyk_jpeg_with(&flat(ink, 64 * 64), 64, 64, &icc);
    let d = image_doc(ImageBlob::new("image/jpeg", jpg.clone()), 64, 64);
    let export = |s: serde_json::Value| {
        let out = export_with_report(&d, &opts(s.clone())).unwrap_or_else(|e| panic!("{s}: {e}"));
        let w: Vec<Written> = written(&out.bytes).into_iter().filter(|w| w.space != "DeviceGray").collect();
        assert_eq!(w.len(), 1, "{s}: {w:?}");
        (w.into_iter().next().unwrap(), out.bytes)
    };
    let segment = |data: &[u8]| data.windows(12).any(|w| w == b"ICC_PROFILE\0");
    let (w, _) = export(json!({}));
    assert!(w.data == jpg && segment(&w.data), "unset: the JPEG data unchanged");
    let s = json!({"output": {"profiles": "none"}});
    let (w, bytes) = export(s.clone());
    assert_eq!((w.space.as_str(), w.filter.as_deref()), ("DeviceCMYK", Some("DCTDecode")), "{s}");
    assert!(!segment(&w.data) && w.data.len() < jpg.len(), "{s}: no ICC_PROFILE segment is left");
    assert!(w.data == vectorcraft_doc::cmyk::jpeg_without_icc(&jpg).unwrap(), "{s}: the other segments and the scan unchanged");
    assert_eq!(blobs(&import(&bytes).unwrap())[0].cmyk().unwrap().data, ImageBlob::new("image/jpeg", jpg.clone()).cmyk().unwrap().data);
    let s = json!({"output": {"profiles": "none"}, "compression": {"color": {"downsample": "bicubic", "ppi": 72.0, "abovePpi": 100.0}}});
    let (w, _) = export(s.clone());
    assert!(w.icc.is_none() && !segment(&w.data), "{s}: {w:?}");
    // A PDF/X file whose CMYK colors are DeviceCMYK takes the profile out of a JPEG it untags.
    let s = json!({"standard": "pdfX4", "output": {"profiles": "none"}});
    let (w, _) = export(s.clone());
    assert!(w.space == "DeviceCMYK" && w.data == vectorcraft_doc::cmyk::jpeg_without_icc(&jpg).unwrap(), "{s}: {w:?}");
    let working = cms::icc_bytes(&cms::active_settings().cmyk).unwrap();
    let own = cmyk_jpeg_with(&flat(ink, 64 * 64), 64, 64, &working);
    let d = image_doc(ImageBlob::new("image/jpeg", own.clone()), 64, 64);
    let out = export_with_report(&d, &opts(json!({"standard": "pdfX4"}))).unwrap();
    let w: Vec<Written> = written(&out.bytes).into_iter().filter(|w| w.space != "DeviceGray").collect();
    assert!(w.len() == 1 && w[0].space == "DeviceCMYK" && w[0].data == vectorcraft_doc::cmyk::jpeg_without_icc(&own).unwrap(), "{w:?}");
}

/// A CMYK JPEG kept as it is whose header declares far more pixels than the app reads is left out
/// with a warning, as other images that large are.
#[test]
fn a_kept_cmyk_jpeg_declaring_too_many_pixels_is_left_out() {
    let mut jpg = cmyk_jpeg_with(&flat([0, 102, 255, 0], 4), 2, 2, &cmyk_profile(|_| {}));
    // Height and width of the SOF0 segment (after its marker, length and precision): 16384 × 16384.
    let sof = jpg.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
    jpg[sof + 5..sof + 9].copy_from_slice(&[0x40, 0, 0x40, 0]);
    assert_eq!(ImageBlob::new("image/jpeg", jpg.clone()).header_size(), Some((16384, 16384)));
    let d = image_doc(ImageBlob::new("image/jpeg", jpg), 2, 2);
    for s in [
        json!({"compression": {"color": {"downsample": "none"}}}),
        json!({"output": {"profiles": "all"}, "compression": {"color": {"downsample": "none"}}}),
    ] {
        let out = export_with_report(&d, &opts(s.clone())).unwrap();
        assert!(written(&out.bytes).is_empty(), "{s}");
        assert!(out.warnings.iter().any(|w| w.contains("couldn't be decoded")), "{s}: {:?}", out.warnings);
    }
}

/// A CMYK JPEG whose inks can't be read (it declares more pixels than CMYK images are decoded
/// with, though fewer than the writer embeds) is written with its own numbers only when they are
/// kept: when the Output settings convert its colors it is left out with a warning, in every
/// standard. A print job in sRGB prints it as it is, with a warning.
#[test]
fn a_cmyk_jpeg_whose_inks_cant_be_read_is_left_out_when_its_colors_are_converted() {
    let mut jpg = cmyk_jpeg(&flat([0, 102, 255, 0], 4), 2, 2);
    // Height and width of the SOF0 segment (after its marker, length and precision): 8200 × 8200.
    let sof = jpg.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
    jpg[sof + 5..sof + 9].copy_from_slice(&[0x20, 0x08, 0x20, 0x08]);
    let blob = ImageBlob::new("image/jpeg", jpg);
    assert!(blob.is_cmyk() && blob.cmyk().is_none());
    let d = image_doc(blob, 2, 2);
    let out = export_with_report(&d, &opts(json!({}))).unwrap();
    let kept = written(&out.bytes);
    assert!(kept.len() == 1 && kept[0].space == "DeviceCMYK", "kept as it is: {kept:?}");
    let unconverted = "an image couldn't be converted to the Output destination and is missing from the picture";
    for s in [
        json!({"output": {"conversion": "destination", "destination": DEVICE_CMYK}}),
        json!({"output": {"conversion": "destination", "destination": SRGB}}),
        json!({"standard": "pdfX1a", "output": {"conversion": "destination", "destination": DEVICE_CMYK}}),
        json!({"standard": "pdfX4", "output": {"conversion": "destination", "destination": DEVICE_CMYK}}),
        json!({"standard": "pdfA2b", "output": {"conversion": "destination", "destination": DEVICE_CMYK}}),
    ] {
        let out = export_with_report(&d, &opts(s.clone())).unwrap_or_else(|e| panic!("{s}: {e}"));
        assert!(written(&out.bytes).is_empty(), "{s}");
        assert!(out.warnings.iter().any(|w| w == unconverted), "{s}: {:?}", out.warnings);
        let other = out.warnings.iter().any(|w| w.contains("couldn't be decoded") || w.contains("written as it is"));
        assert!(!other, "{s}: {:?}", out.warnings);
    }
    let job = print(&d, &PrintOptions { created: Some(1_700_000_000), colors: DocumentColors::Srgb, ..Default::default() }).unwrap();
    let kept = written(&job.bytes);
    assert!(kept.len() == 1 && kept[0].space == "DeviceCMYK", "printed as it is: {kept:?}");
    assert_eq!(job.warnings, ["an image couldn't be converted to sRGB: it prints in its own colors"]);
}

/// Without the memory for a CMYK image's inks the export's warning names it: a JPEG is written as it
/// is instead of resampled, a TIFF in RGB, and an image whose colors the Output settings convert is
/// left out. With the memory each is written without the warning.
#[test]
fn an_export_without_the_memory_for_an_images_inks_says_so() {
    use crate::images::{CMYK_KEPT_NO_MEMORY, CMYK_RGB_NO_MEMORY};
    use vectorcraft_doc::cmyk::with_image_room;
    let inks = flat([0, 102, 255, 0], 16);
    let tiff = ImageBlob::cmyk_tiff(&Inks::new(4, 4, inks.clone()).unwrap()).unwrap();
    let jpeg = ImageBlob::new("image/jpeg", cmyk_jpeg(&inks, 4, 4));
    let left_out = "there isn't enough memory to convert the inks of a CMYK image to the Output destination: it is missing from the picture";
    // The JPEG is compressed with ZIP, so its inks are read.
    let zip = json!({"compression": {"color": {"downsample": "none", "compression": "zip"}}});
    let converted = json!({"output": {"conversion": "destination", "destination": SRGB}});
    // (.., whether the image is written in CMYK, if at all)
    for (what, blob, settings, warning, cmyk) in [
        ("tiff", &tiff, &json!({}), CMYK_RGB_NO_MEMORY, Some(false)),
        ("jpeg", &jpeg, &zip, CMYK_KEPT_NO_MEMORY, Some(true)),
        ("converted", &tiff, &converted, left_out, None),
    ] {
        let d = image_doc(blob.clone(), 4, 4);
        let export = |room| with_image_room(room, || export_with_report(&d, &opts(settings.clone()))).unwrap();
        let out = export(63);
        assert!(out.warnings.iter().any(|w| w == warning), "{what}: {:?}", out.warnings);
        let images = written(&out.bytes);
        assert_eq!(images.first().map(|w| w.space == "DeviceCMYK"), cmyk, "{what}: {images:?}");
        let out = export(64);
        assert!(!out.warnings.iter().any(|w| w.contains("memory")), "{what}: {:?}", out.warnings);
        assert_eq!(written(&out.bytes).len(), 1, "{what}");
    }
}

/// Separations of an image that holds its own plates are refused without the memory for one of
/// them: they aren't printed from its composite instead. An image on a layer that doesn't print
/// stops nothing.
#[test]
fn a_separation_without_the_memory_for_an_images_plates_is_refused() {
    use vectorcraft_doc::cmyk::with_image_room;
    use vectorcraft_doc::separated::{InkPlate, Separated};
    let plate = InkPlate { name: "Cyan".into(), cmyk: [0.0; 4], data: vec![255, 0] };
    let s = Separated::new(2, 1, vec![plate]).unwrap();
    let mut d = image_doc(ImageBlob::separated_tiff(&s, None, &[]).unwrap(), 2, 1);
    let settings: PrintSettings = serde_json::from_value(json!({"output": {"mode": "separations"}})).unwrap();
    let options = PrintOptions { settings, ..Default::default() };
    let planned = |d: &Document, room| with_image_room(room, || plan(d, &options).map(|p| p.plates.len()));
    assert!(matches!(planned(&d, 1), Err(PdfError::NoPlateMemory)));
    Arc::make_mut(&mut d.layers[0]).visible = false;
    assert_eq!(planned(&d, 1).unwrap(), 4, "nothing prints the image");
    Arc::make_mut(&mut d.layers[0]).visible = true;
    assert_eq!(planned(&d, 2).unwrap(), 4);
}

/// Separations of a CMYK image are refused without the memory for its ink amounts: its plates aren't
/// made from its RGB preview instead. An image on a layer that doesn't print stops nothing.
#[test]
fn a_separation_without_the_memory_for_a_cmyk_images_inks_is_refused() {
    use vectorcraft_doc::cmyk::with_image_room;
    let inks = Inks::new(4, 4, flat([0, 102, 255, 0], 16)).unwrap();
    let mut d = image_doc(ImageBlob::cmyk_tiff(&inks).unwrap(), 4, 4);
    let settings: PrintSettings = serde_json::from_value(json!({"output": {"mode": "separations"}})).unwrap();
    let options = PrintOptions { settings, ..Default::default() };
    let planned = |d: &Document, room| with_image_room(room, || plan(d, &options).map(|p| p.plates.len()));
    assert!(matches!(planned(&d, 63), Err(PdfError::NoPlateMemory)));
    Arc::make_mut(&mut d.layers[0]).visible = false;
    assert_eq!(planned(&d, 63).unwrap(), 4, "nothing prints the image");
    Arc::make_mut(&mut d.layers[0]).visible = true;
    assert_eq!(planned(&d, 64).unwrap(), 4);
    // One with alpha needs the memory for its RGB pixels.
    let d = image_doc(cmyk_tiff_with_late_alpha(&[[200, 0, 0, 0, 9, 255], [0, 0, 0, 0, 9, 0]]), 2, 1);
    assert!(matches!(planned(&d, 1), Err(PdfError::NoPlateMemory)));
    assert_eq!(planned(&d, usize::MAX).unwrap(), 4);
}

/// The composite PDF page of In-RIP Separations is refused without the memory for the ink amounts of
/// a CMYK image, with and without Preserve CMYK Numbers: the image is neither left out nor written
/// in RGB. A composite print is made without them.
#[test]
fn an_in_rip_pdf_page_without_the_memory_for_a_cmyk_images_inks_is_refused() {
    use vectorcraft_doc::cmyk::with_image_room;
    let inks = Inks::new(4, 4, flat([0, 102, 255, 0], 16)).unwrap();
    let d = image_doc(ImageBlob::cmyk_tiff(&inks).unwrap(), 4, 4);
    let printed = |mode: &str, preserve: bool, room| {
        let color = json!({"profile": GENERIC_CMYK, "preserveNumbers": preserve});
        let settings: PrintSettings = serde_json::from_value(json!({"color": color, "output": {"mode": mode}})).unwrap();
        with_image_room(room, || print(&d, &PrintOptions { settings, ..Default::default() }).map(|r| r.pages))
    };
    for preserve in [true, false] {
        assert!(matches!(printed("inRipSeparations", preserve, 63), Err(PdfError::NoPlateMemory)), "preserve: {preserve}");
        assert_eq!(printed("inRipSeparations", preserve, usize::MAX).unwrap(), 1, "preserve: {preserve}");
        assert_eq!(printed("composite", preserve, 63).unwrap(), 1, "preserve: {preserve}");
    }
}

/// Only an image that prints refuses the separations for want of memory: a hidden one, one in a
/// symbol, pattern or brush that nothing shown draws with, and the pixels under a color mask stop
/// nothing.
#[test]
fn a_cmyk_image_that_does_not_print_refuses_no_separation() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_doc::cmyk::with_image_room;
    use vectorcraft_doc::color_mask::{ColorMask, MaskBackground, MaskMatch};
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    use vectorcraft_doc::{NodeId, Symbol};
    let inks = Inks::new(4, 4, flat([0, 102, 255, 0], 16)).unwrap();
    let direct = image_doc(ImageBlob::cmyk_tiff(&inks).unwrap(), 4, 4);
    let settings: PrintSettings = serde_json::from_value(json!({"output": {"mode": "separations"}})).unwrap();
    let options = PrintOptions { settings, ..Default::default() };
    let refused = |d: &Document| match with_image_room(63, || plan(d, &options).map(|p| p.plates.len())) {
        Err(PdfError::NoPlateMemory) => true,
        plates => {
            assert_eq!(plates.unwrap(), 4);
            false
        }
    };
    let image = direct.layers[0].children().unwrap()[0].clone();
    let mut bare = direct.clone();
    Arc::make_mut(&mut bare.layers[0]).children_mut().unwrap().clear();
    // `doc` with `n` in its layer.
    let with = |doc: &Document, n: &Node| {
        let mut d = doc.clone();
        let n = Node { id: d.alloc_id(), ..n.clone() };
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        d
    };
    let hidden = |n: &Node| Node { visible: false, ..n.clone() };

    let mut symbol = bare.clone();
    symbol.symbols.push(Symbol { name: "Stamp".into(), dynamic: false, art: image.clone() });
    // The art of a symbol draws when it is hidden itself.
    let mut hidden_art = symbol.clone();
    hidden_art.symbols[0].art = Arc::new(hidden(&image));
    let instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Stamp".into(), xf: Affine::IDENTITY });

    let mut pattern = bare.clone();
    pattern.patterns.push(PatternDef::new("Tile", vec![image.clone()]));
    let square = shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0));
    let filled = Node::path(NodeId(0), square, Appearance::basic(pattern_paint("Tile"), Paint::None, 0.0));

    let mut brush = bare.clone();
    let kind = BrushKind::Scatter(Scatter { art: Node::clone(&image), ..Default::default() });
    vectorcraft_brush::store(&mut brush, &[Brush { name: "Leaves".into(), kind }]);
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), 1.0);
    look.stroke_mut().unwrap().brush = Some("Leaves".into());
    let stroked = Node::path(NodeId(0), shapes::line((10.0, 50.0).into(), (90.0, 50.0).into()), look);

    for (what, doc, art) in [
        ("image", &bare, &*image),
        ("symbol", &symbol, &instance),
        ("hidden symbol art", &hidden_art, &instance),
        ("pattern", &pattern, &filled),
        ("brush", &brush, &stroked),
    ] {
        assert!(refused(&with(doc, art)), "{what}: the image prints");
        assert!(!refused(&with(doc, &hidden(art))), "{what}: hidden art prints no image");
        assert!(!refused(&with(doc, &Node::group(NodeId(0), vec![Arc::new(hidden(art))]))), "{what}: nor does it in a group");
        assert!(!refused(doc), "{what}: nothing draws the image");
    }

    // Opacity masks and colorized images draw from the source pixels, also in a brush.
    let mut colorized = Node::clone(&image);
    colorized.extras_mut().colorize = Some(Box::new(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))));
    let mut dimmed = Node::path(
        NodeId(0),
        shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)),
        Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    dimmed.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(Node::clone(&image), true)));
    for (what, art) in [("colorized image", colorized), ("opacity mask", dimmed)] {
        assert!(!refused(&with(&bare, &art)), "{what}");
        let mut brush = bare.clone();
        let kind = BrushKind::Scatter(Scatter { art, ..Default::default() });
        vectorcraft_brush::store(&mut brush, &[Brush { name: "Leaves".into(), kind }]);
        assert!(!refused(&with(&brush, &stroked)), "{what} in a brush");
    }

    let mut masked = Node::clone(&image);
    masked.extras_mut().color_mask = Some(Box::new(ColorMask {
        key: "masked".into(),
        from: "img".into(),
        background: MaskBackground::Colors,
        colors: vec![[255, 255, 255]],
        contiguous: false,
        measure: MaskMatch::Distance,
        tolerance: 10.0,
        softness: 0.0,
    }));
    let mut shown = with(&bare, &masked);
    assert!(refused(&shown), "without its masked pixels the image prints its own");
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 0])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    shown.images.insert("masked".into(), ImageBlob::png(png.into_inner()));
    assert!(!refused(&shown), "the masked pixels print instead");
}

/// The profile each transparency group of written PDF `bytes` blends in: its ICC-based space's
/// profile, or `None` for DeviceCMYK.
fn group_profiles(bytes: &[u8]) -> Vec<Option<Vec<u8>>> {
    let text = String::from_utf8_lossy(bytes);
    let file = Pdf::new(Arc::new(bytes.to_vec())).unwrap();
    let groups: Vec<&str> = text.split("/Group<<").skip(1).filter(|g| g.contains("/S/Transparency")).collect();
    assert!(!groups.is_empty(), "{text}");
    groups
        .into_iter()
        .map(|group| {
            let cs = group.split("/CS").nth(1).unwrap();
            if cs.starts_with("/DeviceCMYK") {
                return None;
            }
            let cs: i32 = cs.trim_start().split(' ').next().unwrap().parse().unwrap();
            let space = text.split(&format!("\n{cs} 0 obj\n")).nth(1).unwrap();
            let stream: i32 = space.strip_prefix("[/ICCBased ").unwrap().split(' ').next().unwrap().parse().unwrap();
            let profile = file.xref().get::<Stream<'_>>(craft::pdf::syntax::object::ObjectIdentifier::new(stream, 0)).unwrap();
            Some(profile.decoded().unwrap().into_owned())
        })
        .collect()
}

/// Transparency in a tagged CMYK document blends in the document's CMYK profile space, not in the
/// space of the profile a CMYK image carries, whichever the file holds first.
#[test]
fn tagged_cmyk_documents_blend_in_their_own_profile_beside_an_image_profile() {
    let icc = cmyk_profile(|_| {});
    let document = cms::icc_bytes(&cms::active_settings().cmyk).unwrap().to_vec();
    // A transparent CMYK rectangle over the image, and the image itself transparent.
    let mut d = image_doc(cmyk_tiff_with([0, 102, 255, 0], 4, 4, &icc), 4, 4);
    let mut n = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)),
        Appearance::basic(Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    n.opacity = 0.5;
    let l = d.layers[0].id;
    d.insert(Some(l), 1, n).unwrap();
    let mut alone = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
    alone.images.insert("img".into(), cmyk_tiff_with([0, 102, 255, 0], 4, 4, &icc));
    let image =
        ImageObject { key: "img".into(), width: 4, height: 4, xf: Affine::scale(10.0), link: None, placement: Default::default(), pixels: None };
    let mut n = Node::new(alone.alloc_id(), NodeKind::Image(Box::new(image)));
    n.opacity = 0.5;
    let l = alone.layers[0].id;
    alone.insert(Some(l), 0, n).unwrap();
    for d in [d, alone] {
        let out = export_with_report(&d, &opts(json!({"output": {"profiles": "all"}}))).unwrap();
        let w = written(&out.bytes);
        assert!(w.iter().any(|w| w.icc.as_deref() == Some(icc.as_slice())), "the image's own profile: {w:?}");
        for profile in group_profiles(&out.bytes) {
            assert!(profile.as_ref().is_none_or(|p| *p == document), "the group blends in the document's CMYK profile or DeviceCMYK");
        }
    }
}

/// Only a well-formed CMYK profile tags an image: one whose size, signature, class, colour space
/// or tag table is wrong leaves it untagged.
#[test]
fn a_cmyk_image_with_a_malformed_profile_is_written_untagged() {
    let tag = |icc: Vec<u8>| crate::images::cmyk_icc(&ImageBlob::new("image/jpeg", cmyk_jpeg_with(&flat([0, 102, 255, 0], 4), 2, 2, &icc)));
    let good = cmyk_profile(|_| {});
    assert_eq!(tag(good.clone()), Some(good));
    let bad: [(&str, Vec<u8>); 7] = [
        ("declared size", cmyk_profile(|i| i[0..4].copy_from_slice(&200u32.to_be_bytes()))),
        ("signature", cmyk_profile(|i| i[36..40].copy_from_slice(b"xxxx"))),
        ("device link class", cmyk_profile(|i| i[12..16].copy_from_slice(b"link"))),
        ("RGB colour space", cmyk_profile(|i| i[16..20].copy_from_slice(b"RGB "))),
        ("tag beyond the end", cmyk_profile(|i| i[136..140].copy_from_slice(&150u32.to_be_bytes()))),
        ("table beyond the end", cmyk_profile(|i| i[128..132].copy_from_slice(&3u32.to_be_bytes()))),
        ("header only", cmyk_profile(|i| i.truncate(100))),
    ];
    for (what, icc) in bad {
        assert_eq!(tag(icc), None, "{what}");
    }
    // And the image is written untagged.
    let icc = cmyk_profile(|i| i[36..40].copy_from_slice(b"xxxx"));
    let d = image_doc(cmyk_tiff_with([0, 102, 255, 0], 4, 4, &icc), 4, 4);
    let out = export_with_report(&d, &opts(json!({"output": {"profiles": "taggedSource"}}))).unwrap();
    let w = written(&out.bytes);
    assert_eq!((w.len(), w[0].space.as_str()), (1, "DeviceCMYK"), "{w:?}");
}

/// An ICC-based CMYK image opens with the profile its color space holds, byte for byte, beside its
/// ink amounts: stored as a CMYK TIFF carrying it whatever its Decode array and depth, and a CMYK
/// JPEG kept with its samples as they are, carrying that profile in place of its own. An export
/// with source profiles writes the image in that profile. DeviceCMYK and process-plate DeviceN
/// images have no profile of their own and stay untagged.
#[test]
fn an_icc_based_cmyk_image_opens_with_its_profile() {
    let ink = [0u8, 102, 255, 0];
    let inks: Vec<u8> = [[0, 0, 0, 0], [255, 0, 0, 0], [10, 20, 30, 40], [0, 102, 255, 0]].concat();
    let z = |data: &[u8]| crate::output::deflate(data).unwrap();
    let inverted: Vec<u8> = inks.iter().map(|v| 255 - v).collect();
    let wide: Vec<u8> = inks.iter().flat_map(|v| (*v as u16 * 257).to_be_bytes()).collect();
    let icc = cmyk_profile(|_| {});
    let other = cmyk_profile(|i| i[152] = b'X');
    let jpg = |icc: Option<&[u8]>| match icc {
        Some(icc) => cmyk_jpeg_with(&flat(ink, 4), 2, 2, icc),
        None => cmyk_jpeg(&flat(ink, 4), 2, 2),
    };
    let jpeg_inks = ImageBlob::new("image/jpeg", jpg(None)).cmyk().unwrap().data;
    let iccbased = |more: &str| cmyk_dict(2, 2, more).replace("/DeviceCMYK", "[/ICCBased @icc 0 R]");
    // At most five images fit the page. The profile and a type 4 function follow them.
    let open = |images: &[(String, Vec<u8>)]| {
        let n = images.len();
        let images: Vec<(String, Vec<u8>)> =
            images.iter().map(|(d, data)| (d.replace("@icc", &(5 + n).to_string()).replace("@fn", &(6 + n).to_string()), data.clone())).collect();
        let function = stream("/FunctionType 4 /Domain [0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]", b"{ }");
        let r = import_with_report(&pdf_with_images(&images, &[stream("/N 4 /Filter /FlateDecode", &z(&icc)), function]), &ImportOptions::default())
            .unwrap();
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        assert_eq!(blobs(&r.document).len(), n);
        r.document
    };
    let tiffs = open(&[
        (iccbased("/Filter /FlateDecode"), z(&inks)),
        (iccbased(&format!("/Filter /FlateDecode {INVERTED}")), z(&inverted)),
        (iccbased("/Filter /FlateDecode").replace("/BitsPerComponent 8", "/BitsPerComponent 16"), z(&wide)),
        (cmyk_dict(2, 2, "/Filter /FlateDecode"), z(&inks)),
        (cmyk_dict(2, 2, "/Filter /FlateDecode").replace("/DeviceCMYK", "[/DeviceN [/Cyan /Magenta /Yellow /Black] /DeviceCMYK @fn 0 R]"), z(&inks)),
    ]);
    for (i, blob) in blobs(&tiffs).iter().enumerate() {
        let profile = (i < 3).then_some(icc.as_slice());
        assert_eq!(
            (blob.mime.as_str(), blob.cmyk().unwrap().data, blob.cmyk_icc_profile().as_deref()),
            ("image/tiff", inks.clone(), profile),
            "image {i}"
        );
    }
    // A JPEG without a profile, with the same one and with another.
    let jpegs = open(&[
        (iccbased(&format!("/Filter /DCTDecode {INVERTED}")), jpg(None)),
        (iccbased(&format!("/Filter /DCTDecode {INVERTED}")), jpg(Some(&icc))),
        (iccbased(&format!("/Filter /DCTDecode {INVERTED}")), jpg(Some(&other))),
    ]);
    for (i, blob) in blobs(&jpegs).iter().enumerate() {
        assert_eq!(
            (blob.mime.as_str(), blob.cmyk().unwrap().data, blob.cmyk_icc_profile().as_deref()),
            ("image/jpeg", jpeg_inks.clone(), Some(icc.as_slice())),
            "image {i}"
        );
    }
    assert!(*blobs(&jpegs)[1].bytes == jpg(Some(&icc)), "the JPEG carrying the same profile, as it is");

    // Images written the same way are written once: some are tagged, and only the TIFFs have
    // untagged ones (the DeviceCMYK and DeviceN images, in the document's profile).
    for (d, untagged) in [(tiffs, true), (jpegs, false)] {
        let out = export_with_report(&d, &opts(json!({"output": {"profiles": "all"}}))).unwrap();
        let w: Vec<Written> = written(&out.bytes).into_iter().filter(|w| w.width == 2).collect();
        let tagged = w.iter().filter(|w| w.icc.as_deref() == Some(icc.as_slice())).count();
        assert!(
            tagged > 0 && (w.len() > tagged) == untagged,
            "{tagged} of {} tagged: {:?}",
            w.len(),
            w.iter().map(|w| (&w.space, &w.filter, w.icc.as_ref().map(|i| i.len()))).collect::<Vec<_>>()
        );
    }
}

/// A profile an image can't be tagged with (malformed, of RGB colors, or over 16 MiB) leaves the
/// ICC-based image's inks as they are, untagged and without a warning; a profile of 16 MiB exactly
/// is kept.
#[test]
fn an_icc_based_cmyk_image_with_a_profile_it_cant_carry_opens_untagged() {
    let inks: Vec<u8> = [[0, 0, 0, 0], [255, 0, 0, 0], [10, 20, 30, 40], [0, 102, 255, 0]].concat();
    let z = |data: &[u8]| crate::output::deflate(data).unwrap();
    let sized = |len: usize| {
        cmyk_profile(|i| {
            i.resize(len, 0);
            i[0..4].copy_from_slice(&u32::try_from(len).unwrap().to_be_bytes());
        })
    };
    let limit = crate::images::MAX_ICC;
    let jpeg = cmyk_jpeg(&flat([0, 102, 255, 0], 4), 2, 2);
    for (what, icc, kept) in [
        ("signature", cmyk_profile(|i| i[36..40].copy_from_slice(b"xxxx")), false),
        ("RGB color space", cmyk_profile(|i| i[16..20].copy_from_slice(b"RGB ")), false),
        ("declared size", cmyk_profile(|i| i[0..4].copy_from_slice(&200u32.to_be_bytes())), false),
        ("empty", vec![], false),
        ("over 16 MiB", sized(limit + 1), false),
        ("16 MiB", sized(limit), true),
    ] {
        let profile = stream("/N 4 /Filter /FlateDecode", &z(&icc));
        let images = [
            (cmyk_dict(2, 2, "/Filter /FlateDecode").replace("/DeviceCMYK", "[/ICCBased 7 0 R]"), z(&inks)),
            (cmyk_dict(2, 2, &format!("/Filter /DCTDecode {INVERTED}")).replace("/DeviceCMYK", "[/ICCBased 7 0 R]"), jpeg.clone()),
        ];
        let r = import_with_report(&pdf_with_images(&images, &[profile]), &ImportOptions::default()).unwrap();
        assert!(r.warnings.is_empty(), "{what}: {:?}", r.warnings);
        let b = blobs(&r.document);
        assert_eq!(b.len(), 2, "{what}");
        assert_eq!((b[0].mime.as_str(), b[0].cmyk().unwrap().data), ("image/tiff", inks.clone()), "{what}: the inks as they were");
        assert_eq!(b[0].cmyk_icc_profile().is_some_and(|p| p == icc), kept, "{what}");
        if kept {
            assert_eq!(b[1].cmyk_icc_profile().is_some_and(|p| p == icc), kept, "{what}");
        } else {
            assert!(b[1].mime == "image/jpeg" && *b[1].bytes == jpeg, "{what}: the JPEG as it is");
        }
    }
}

/// A Press Quality export of a 2 × 2 CMYK image masked by PNG `mask` on its own pixel grid
/// (`clip`, `invert`): the file, and the decoded soft mask of each CMYK image (`None`: it has none).
fn export_masked(mask: Vec<u8>, clip: bool, invert: bool) -> (Vec<u8>, Vec<Option<Vec<u8>>>) {
    export_smasks(&masked_doc(mask, clip, invert))
}

/// A document of a 2 × 2 CMYK image masked by PNG `mask` (key `alpha`) on its own pixel grid.
fn masked_doc(mask: Vec<u8>, clip: bool, invert: bool) -> Document {
    let ink = [0u8, 102, 255, 0];
    let mut d = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
    d.images.insert("img".into(), ImageBlob::cmyk_tiff(&Inks::new(2, 2, flat(ink, 4)).unwrap()).unwrap());
    d.images.insert("alpha".into(), ImageBlob::new("image/png", mask));
    let image = |key: &str| {
        NodeKind::Image(Box::new(ImageObject {
            key: key.into(),
            width: 2,
            height: 2,
            xf: Affine::scale(20.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        }))
    };
    let mut mask = vectorcraft_doc::OpacityMask::new(Node::new(d.alloc_id(), image("alpha")), clip);
    mask.invert = invert;
    let n = Node::new(d.alloc_id(), image("img")).with_mask(Some(Box::new(mask)));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

/// A Press Quality export of `d`: the file, and the decoded soft mask of each CMYK image (`None`:
/// it has none).
fn export_smasks(d: &Document) -> (Vec<u8>, Vec<Option<Vec<u8>>>) {
    let press = builtin_presets(APP).into_iter().find(|p| p.name == "Press Quality").unwrap().settings;
    let out = export_with_report(d, &PdfOptions { settings: press, created: Some(1_700_000_000), ..Default::default() }).unwrap();
    let smasks = cmyk_smasks(&out.bytes);
    (out.bytes, smasks)
}

/// The decoded soft mask of each DeviceCMYK image in `pdf`.
fn cmyk_smasks(pdf: &[u8]) -> Vec<Option<Vec<u8>>> {
    let file = Pdf::new(Arc::new(pdf.to_vec())).unwrap();
    file.objects()
        .into_iter()
        .filter_map(|o| match o {
            Object::Stream(s) if s.dict().get::<Name<'_>>(b"ColorSpace").is_some_and(|n| n.as_ref() == b"DeviceCMYK") => Some(s),
            _ => None,
        })
        .map(|s| s.dict().get::<Stream<'_>>(b"SMask").map(|m| m.decoded().unwrap().into_owned()))
        .collect()
}

fn png(img: impl Into<image::DynamicImage>) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let __dyn: image::DynamicImage = img.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| out.extend_from_slice(&__b))
    }
    .unwrap();
    out
}

/// A CMYK image whose opacity mask is a grey image on its own pixel grid (an image's soft mask
/// as it opens) is written with the mask as its `/SMask`, as an RGBA image is: CoreGraphics draws
/// CMYK images through luminosity soft masks on black boxes (#2159).
#[test]
fn a_cmyk_image_masked_by_a_grey_image_of_its_grid_writes_it_as_its_smask() {
    let (bytes, smasks) = export_masked(png(image::GrayImage::from_raw(2, 2, vec![255, 128, 0, 64]).unwrap()), true, false);
    assert_eq!(smasks, [Some(vec![255, 128, 0, 64])], "the CMYK image, its alpha the mask's greys");
    assert!(!String::from_utf8_lossy(&bytes).contains("/S/Luminosity"), "no luminosity soft mask");
    assert!(written(&bytes).iter().any(|w| w.space == "DeviceCMYK"), "the inks stay CMYK");
    // A mask that doesn't clip shows white where its image is transparent: lum · a + 255 · (1 − a).
    let la = image::GrayAlphaImage::from_raw(2, 2, vec![200, 128, 0, 0, 100, 255, 255, 64]).unwrap();
    let (_, smasks) = export_masked(png(la), false, false);
    assert_eq!(smasks, [Some(vec![227, 255, 100, 255])]);
    // An inverted mask stays a luminosity soft mask.
    let (bytes, smasks) = export_masked(png(image::GrayImage::from_raw(2, 2, vec![255, 128, 0, 64]).unwrap()), true, true);
    assert_eq!(smasks, [None]);
    assert!(String::from_utf8_lossy(&bytes).contains("/S/Luminosity"), "a luminosity soft mask");
}

/// A distorted CMYK image whose mask is a gray image distorted to the same corners keeps the
/// mask on its pixel grid: every piece of its mesh draws the image with the mask as its `/SMask`,
/// with a color mask on the image too.
#[test]
fn a_distorted_cmyk_image_and_its_grid_mask_with_the_same_corners_write_it_as_its_smask() {
    for color_masked in [false, true] {
        let mut d = masked_doc(png(image::GrayImage::from_raw(2, 2, vec![255, 128, 0, 64]).unwrap()), true, false);
        let q = [(16.0, 0.0), (24.0, 0.0), (40.0, 40.0), (0.0, 40.0)].map(|(x, y)| Point::new(x, y));
        let id = d.layers[0].children().unwrap()[0].id;
        let mut mask = d.node(id).unwrap().extras().mask.clone().unwrap();
        Arc::make_mut(&mut mask.art).set_image_corners(q).unwrap();
        if color_masked {
            d.images.insert("shown".into(), ImageBlob::new("image/png", png(image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 90, 200, 255])))));
        }
        let n = d.node_mut(id).unwrap();
        n.extras_mut().mask = Some(mask);
        if color_masked {
            n.extras_mut().color_mask = Some(Box::new(vectorcraft_doc::color_mask::ColorMask {
                key: "shown".into(),
                from: "img".into(),
                background: vectorcraft_doc::color_mask::MaskBackground::Colors,
                colors: vec![[255, 255, 255]],
                contiguous: false,
                measure: vectorcraft_doc::color_mask::MaskMatch::Distance,
                tolerance: 0.0,
                softness: 0.0,
            }));
        }
        n.set_image_corners(q).unwrap();
        let (bytes, smasks) = export_smasks(&d);
        // The mask's alpha (and a color mask's shown pixels) is less than opaque where the pieces
        // overlap, so each piece knocks out the pieces below it through a luminosity mask of their
        // triangles instead of darkening them there; the mask's alpha still goes to the image's
        // own `/SMask`.
        assert!(String::from_utf8_lossy(&bytes).contains("/S/Luminosity"), "{color_masked}: the pieces knock each other out");
        assert!(!smasks.is_empty() && smasks.iter().all(|m| m.as_deref() == Some(&[255, 128, 0, 64][..])), "{color_masked}: {smasks:?}");
    }
}

/// The pieces of a distorted CMYK image whose grid mask is opaque everywhere overlap without
/// showing it, so they are drawn one over another without knockout masks, as an unmasked opaque
/// image's are.
#[test]
fn a_distorted_cmyk_image_under_an_opaque_grid_mask_draws_its_pieces_without_knockout_masks() {
    for (mask, knocked_out) in [(vec![255, 255, 255, 255], false), (vec![255, 255, 255, 254], true)] {
        let mut d = masked_doc(png(image::GrayImage::from_raw(2, 2, mask.clone()).unwrap()), true, false);
        let q = [(16.0, 0.0), (24.0, 0.0), (40.0, 40.0), (0.0, 40.0)].map(|(x, y)| Point::new(x, y));
        let id = d.layers[0].children().unwrap()[0].id;
        let mut m = d.node(id).unwrap().extras().mask.clone().unwrap();
        Arc::make_mut(&mut m.art).set_image_corners(q).unwrap();
        let n = d.node_mut(id).unwrap();
        n.extras_mut().mask = Some(m);
        n.set_image_corners(q).unwrap();
        let (bytes, smasks) = export_smasks(&d);
        assert_eq!(String::from_utf8_lossy(&bytes).contains("/S/Luminosity"), knocked_out, "{mask:?}");
        assert!(!smasks.is_empty() && smasks.iter().all(|s| s.as_deref() == Some(&mask[..])), "{mask:?}: {smasks:?}");
    }
}

/// The pieces of a distorted CMYK image knock each other out near overlaps with clear samples in
/// the written soft mask. Downsampling can remove those samples.
#[test]
fn a_distorted_cmyk_image_under_a_grid_mask_knocks_out_its_pieces_only_near_its_clear_pixels() {
    let side = 64u32;
    let masks = |at: &dyn Fn(u32, u32) -> u8, downsample: &str, above: f64| {
        let mut d = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
        let inks = Inks::new(side, side, flat([0u8, 102, 255, 0], (side * side) as usize)).unwrap();
        d.images.insert("img".into(), ImageBlob::cmyk_tiff(&inks).unwrap());
        let alpha = image::GrayImage::from_fn(side, side, |x, y| image::Luma([at(x, y)]));
        d.images.insert("alpha".into(), ImageBlob::new("image/png", png(alpha)));
        let image = |key: &str| {
            NodeKind::Image(Box::new(ImageObject {
                key: key.into(),
                width: side,
                height: side,
                xf: Affine::scale(2.5),
                link: None,
                placement: Default::default(),
                pixels: None,
            }))
        };
        let q = [(16.0, 0.0), (24.0, 0.0), (40.0, 40.0), (0.0, 40.0)].map(|(x, y)| Point::new(x, y));
        let mut art = Node::new(d.alloc_id(), image("alpha"));
        art.set_image_corners(q).unwrap();
        let mut n = Node::new(d.alloc_id(), image("img")).with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true))));
        n.set_image_corners(q).unwrap();
        let l = d.layers[0].id;
        d.insert(Some(l), 0, n).unwrap();
        let s = json!({"compression": {"color": {"downsample": downsample, "ppi": 72.0, "abovePpi": above}}});
        let out = export_with_report(&d, &opts(s)).unwrap();
        String::from_utf8_lossy(&out.bytes).matches("/S/Luminosity").count()
    };
    // 64 px over 40 pt is about 115 ppi: resampled above 100 ppi, kept above 1,000 ppi.
    let clear_pixel = |x, y| if (x, y) == (32, 60) { 0 } else { 255 };
    for above in [100.0, 1000.0] {
        let (one, all) = (masks(&clear_pixel, "bicubic", above), masks(&|_, _| 254, "bicubic", above));
        assert!(one > 0 && one < all / 2, "above {above}: {one} of {all}");
    }

    // Column 33 is within two source pixels of the seam at x = 32. At 40 pixels wide, nearest
    // neighbor sampling picks source columns 32 and 34 on either side of it.
    let clear_column = |x, _| if x == 33 { 0 } else { 255 };
    assert!(masks(&clear_column, "subsample", 1000.0) > 0, "the source column makes overlaps translucent");
    assert_eq!(masks(&clear_column, "subsample", 100.0), 0, "subsampling drops the clear column");
}

/// A distorted CMYK image masked on its pixel grid is resampled for the size its mesh's pieces
/// share, as it is without the mask, and not for the smaller size its transform places it at:
/// every piece draws the one image, so a smaller one would lower the resolution of every piece.
#[test]
fn a_distorted_cmyk_image_with_its_grid_mask_is_resampled_for_the_size_of_its_pieces() {
    let side = 400u32;
    let cmyk_widths = |masked: bool| {
        let mut d = Document::new_with_mode(400.0, 400.0, ColorMode::Cmyk);
        let inks = Inks::new(side, side, flat([0u8, 102, 255, 0], (side * side) as usize)).unwrap();
        d.images.insert("img".into(), ImageBlob::cmyk_tiff(&inks).unwrap());
        let alpha = image::GrayImage::from_fn(side, side, |x, y| image::Luma([((x + y) % 256) as u8]));
        d.images.insert("alpha".into(), ImageBlob::new("image/png", png(alpha)));
        let image = |key: &str| {
            NodeKind::Image(Box::new(ImageObject {
                key: key.into(),
                width: side,
                height: side,
                // 50 pt: smaller than the corners below.
                xf: Affine::scale(0.125),
                link: None,
                placement: Default::default(),
                pixels: None,
            }))
        };
        let q = [(0.0, 0.0), (150.0, 0.0), (125.0, 150.0), (25.0, 150.0)].map(|(x, y)| Point::new(x, y));
        let mut n = Node::new(d.alloc_id(), image("img"));
        if masked {
            let mut art = Node::new(d.alloc_id(), image("alpha"));
            art.set_image_corners(q).unwrap();
            n = n.with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true))));
        }
        n.set_image_corners(q).unwrap();
        let l = d.layers[0].id;
        d.insert(Some(l), 0, n).unwrap();
        let s = json!({"compression": {"color": {"downsample": "bicubic", "ppi": 72.0, "abovePpi": 100.0}}});
        let out = export_with_report(&d, &opts(s)).unwrap();
        let w = written(&out.bytes);
        assert_eq!(w.iter().filter(|w| w.space == "DeviceCMYK" && w.smask).count(), usize::from(masked), "{w:?}");
        w.iter().filter(|w| w.space == "DeviceCMYK").map(|w| w.width).collect::<Vec<_>>()
    };
    let plain = cmyk_widths(false);
    assert_eq!(plain.len(), 1, "one image for every piece: {plain:?}");
    assert!(plain[0] > 100 && plain[0] < side, "resampled for the pieces, not for the transform's 50 pt: {plain:?}");
    assert_eq!(cmyk_widths(true), plain);
}

/// A color-masked CMYK image with a gray mask of its grid keeps its inks and its hidden colors
/// hidden: the image's `/SMask` is the mask's alpha times the alpha of the pixels the color mask
/// shows, so a hidden pixel stays clear where the mask's alpha is not zero, for a distorted image
/// too.
#[test]
fn a_color_masked_cmyk_image_with_a_grid_mask_keeps_its_hidden_colors_hidden() {
    for distorted in [false, true] {
        let mut d = masked_doc(png(image::GrayImage::from_raw(2, 2, vec![255, 128, 0, 64]).unwrap()), true, false);
        // The first pixel hidden, where the mask is fully opaque, and the last half shown.
        let alpha = [0, 255, 255, 128];
        let shown = image::RgbaImage::from_fn(2, 2, |x, y| image::Rgba([0, 90, 200, alpha[(y * 2 + x) as usize]]));
        d.images.insert("shown".into(), ImageBlob::new("image/png", png(shown)));
        let id = d.layers[0].children().unwrap()[0].id;
        let q = [(16.0, 0.0), (24.0, 0.0), (40.0, 40.0), (0.0, 40.0)].map(|(x, y)| Point::new(x, y));
        let mut mask = d.node(id).unwrap().extras().mask.clone().unwrap();
        if distorted {
            Arc::make_mut(&mut mask.art).set_image_corners(q).unwrap();
        }
        let n = d.node_mut(id).unwrap();
        n.extras_mut().mask = Some(mask);
        n.extras_mut().color_mask = Some(Box::new(vectorcraft_doc::color_mask::ColorMask {
            key: "shown".into(),
            from: "img".into(),
            background: vectorcraft_doc::color_mask::MaskBackground::Colors,
            colors: vec![[255, 255, 255]],
            contiguous: false,
            measure: vectorcraft_doc::color_mask::MaskMatch::Distance,
            tolerance: 0.0,
            softness: 0.0,
        }));
        if distorted {
            n.set_image_corners(q).unwrap();
        }
        let (bytes, smasks) = export_smasks(&d);
        assert!(!smasks.is_empty() && smasks.iter().all(|m| m.as_deref() == Some(&[0, 128, 0, 32][..])), "{distorted}: {smasks:?}");
        assert!(distorted || !String::from_utf8_lossy(&bytes).contains("/S/Luminosity"), "no luminosity soft mask");
    }
}

/// Without the memory for its inks, a color-masked CMYK image with a gray mask of its grid is made
/// from the RGB pixels it shows. The export says so, for a TIFF and a JPEG, and an In-RIP page is
/// refused, unless the image is colorized and so drawn from those pixels anyway.
#[test]
fn a_color_masked_cmyk_image_with_a_grid_mask_reports_the_memory_its_inks_lack() {
    use crate::images::CMYK_SHOWN_NO_MEMORY;
    use vectorcraft_doc::cmyk::with_image_room;
    let ink = flat([0, 102, 255, 0], 4);
    let tiff = ImageBlob::cmyk_tiff(&Inks::new(2, 2, ink.clone()).unwrap()).unwrap();
    for (what, blob) in [("tiff", tiff), ("jpeg", ImageBlob::new("image/jpeg", cmyk_jpeg(&ink, 2, 2)))] {
        let mut d = masked_doc(png(image::GrayImage::from_raw(2, 2, vec![255, 128, 0, 64]).unwrap()), true, false);
        d.images.insert("img".into(), blob);
        let shown = image::RgbaImage::from_fn(2, 2, |x, _| image::Rgba([0, 90, 200, if x == 0 { 0 } else { 255 }]));
        d.images.insert("shown".into(), ImageBlob::new("image/png", png(shown)));
        let id = d.layers[0].children().unwrap()[0].id;
        d.node_mut(id).unwrap().extras_mut().color_mask = Some(Box::new(vectorcraft_doc::color_mask::ColorMask {
            key: "shown".into(),
            from: "img".into(),
            background: vectorcraft_doc::color_mask::MaskBackground::Colors,
            colors: vec![[255, 255, 255]],
            contiguous: false,
            measure: vectorcraft_doc::color_mask::MaskMatch::Distance,
            tolerance: 0.0,
            softness: 0.0,
        }));
        // Whether the export says that the shown RGB pixels are used, and whether each image with
        // clear pixels is written in CMYK.
        let exported = |room| {
            let out = with_image_room(room, || export_with_report(&d, &opts(json!({})))).unwrap();
            let cmyk: Vec<bool> = written(&out.bytes).iter().filter(|w| w.smask).map(|w| w.space == "DeviceCMYK").collect();
            (out.warnings.iter().any(|w| w == CMYK_SHOWN_NO_MEMORY), cmyk)
        };
        assert_eq!(exported(15), (true, vec![false]), "{what}");
        assert_eq!(exported(usize::MAX), (false, vec![true]), "{what}");
        let settings: PrintSettings = serde_json::from_value(json!({"output": {"mode": "inRipSeparations"}})).unwrap();
        let options = PrintOptions { settings, ..Default::default() };
        let printed = |d: &Document, room| with_image_room(room, || print(d, &options).map(|r| r.pages));
        assert!(matches!(printed(&d, 15), Err(PdfError::NoPlateMemory)), "{what}");
        assert_eq!(printed(&d, usize::MAX).unwrap(), 1, "{what}");
        d.node_mut(id).unwrap().extras_mut().colorize = Some(Box::new(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))));
        assert_eq!(printed(&d, 15).unwrap(), 1, "{what}, colorized");
    }
}

/// A grey mask image with a color mask masks the CMYK image with the pixels it shows: its hidden
/// pixels are clear in the image's `/SMask`.
#[test]
fn a_color_masked_grid_mask_image_writes_the_pixels_it_shows_as_the_smask() {
    let mut d = masked_doc(png(image::GrayImage::from_raw(2, 2, vec![255, 128, 0, 64]).unwrap()), true, false);
    // The last pixel hidden.
    d.images.insert(
        "shown".into(),
        ImageBlob::new("image/png", png(image::GrayAlphaImage::from_raw(2, 2, vec![255, 255, 128, 255, 0, 255, 64, 0]).unwrap())),
    );
    let id = d.layers[0].children().unwrap()[0].id;
    let mut mask = d.node(id).unwrap().extras().mask.clone().unwrap();
    let art = std::sync::Arc::make_mut(&mut mask.art);
    art.extras_mut().color_mask = Some(Box::new(vectorcraft_doc::color_mask::ColorMask {
        key: "shown".into(),
        from: "alpha".into(),
        background: vectorcraft_doc::color_mask::MaskBackground::Colors,
        colors: vec![[64, 64, 64]],
        contiguous: false,
        measure: vectorcraft_doc::color_mask::MaskMatch::Distance,
        tolerance: 0.0,
        softness: 0.0,
    }));
    d.node_mut(id).unwrap().extras_mut().mask = Some(mask);
    let (_, smasks) = export_smasks(&d);
    assert_eq!(smasks, [Some(vec![255, 128, 0, 0])]);
}

/// A pixelated CMYK image (an envelope's with Anti-Alias off) masked by a grey image of its grid
/// is written without /Interpolate, as one without a mask is.
#[test]
fn a_pixelated_cmyk_image_with_its_grid_mask_asks_viewers_not_to_smooth_it() {
    for pixelated in [false, true] {
        let mut d = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
        d.images.insert("img".into(), ImageBlob::cmyk_tiff(&Inks::new(2, 2, flat([0u8, 102, 255, 0], 4)).unwrap()).unwrap());
        d.images.insert("alpha".into(), ImageBlob::new("image/png", png(image::GrayImage::from_raw(2, 2, vec![255, 128, 0, 64]).unwrap())));
        let image = |key: &str| {
            let im = ImageObject {
                key: key.into(),
                width: 2,
                height: 2,
                xf: Affine::scale(20.0),
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            NodeKind::Image(Box::new(im))
        };
        let mask = vectorcraft_doc::OpacityMask::new(Node::new(d.alloc_id(), image("alpha")), true);
        let mut n = Node::new(d.alloc_id(), image("img")).with_mask(Some(Box::new(mask)));
        n.extras_mut().pixelated = pixelated;
        let l = d.layers[0].id;
        d.insert(Some(l), 0, n).unwrap();
        let out = export_with_report(&d, &PdfOptions { created: Some(1_700_000_000), ..PdfOptions::uncompressed() }).unwrap().bytes;
        let text = String::from_utf8_lossy(&out);
        assert!(!text.contains("/S/Luminosity"), "the mask is the image's /SMask");
        assert_eq!(text.contains("/Interpolate"), !pixelated, "pixelated: {pixelated}");
    }
}

/// A 100 × 100 pt document of `mode` whose square has a freeform fill of `a` on the left and `b`
/// on the right, with those points at `opacity`.
fn freeform_doc(mode: ColorMode, a: Color, b: Color, opacity: f32) -> Document {
    let p = |x, c| FreeformPoint { opacity, ..FreeformPoint::new(Point::new(x, 50.0), c) };
    let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
    g.freeform = Some(Freeform { points: vec![p(20.0, a), p(80.0, b)], ..Default::default() });
    let mut d = Document::new_with_mode(100.0, 100.0, mode);
    let square = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
        Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0),
    );
    let l = d.layers[0].id;
    d.insert(Some(l), 0, square).unwrap();
    d
}

#[test]
fn freeform_gradients_of_cmyk_points_are_written_as_cmyk_images() {
    let (cyan, black) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
    for mode in [ColorMode::Cmyk, ColorMode::Rgb] {
        let d = freeform_doc(mode, cyan, black, 1.0);
        let out = export_with_report(&d, &opts(json!({}))).unwrap();
        let w = written(&out.bytes);
        assert_eq!(w.len(), 1, "{mode:?}: opaque, no soft mask: {w:?}");
        assert_eq!(w[0].space, "DeviceCMYK", "{mode:?}");
        let back = import(&out.bytes).unwrap();
        let inks = all_images(&back)[0].cmyk().unwrap();
        let at = (inks.height as usize / 2 * inks.width as usize + inks.width as usize / 2) * 4;
        assert!(close(&inks.data[at..at + 4], &[128, 0, 0, 128], 6), "{mode:?}: {:?}", &inks.data[at..at + 4]);
    }
    // Opacity goes in a soft mask, and the inks stay.
    let w = written(&export_with_report(&freeform_doc(ColorMode::Cmyk, cyan, black, 0.5), &opts(json!({}))).unwrap().bytes);
    assert_eq!(w.len(), 2, "the image and its soft mask: {w:?}");
    assert!(w.iter().any(|i| i.space == "DeviceCMYK") && w.iter().any(|i| i.space == "DeviceGray"), "{w:?}");
    // The Output settings convert the inks like any CMYK image's.
    let d = freeform_doc(ColorMode::Cmyk, cyan, black, 1.0);
    let w = written(&export_with_report(&d, &opts(json!({"output": {"conversion": "destination", "destination": SRGB}}))).unwrap().bytes);
    assert_eq!(w.len(), 1, "{w:?}");
    assert_ne!(w[0].space, "DeviceCMYK", "converted to RGB");
}

/// A 100 × 100 pt document of `mode` whose square is filled with `g`, at one pixel a point.
fn gradient_doc(mode: ColorMode, g: Gradient) -> Document {
    let mut d = Document::new_with_mode(100.0, 100.0, mode);
    d.raster_effects_ppi = 72.0;
    let square = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
        Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(g))), Paint::None, 0.0),
    );
    let l = d.layers[0].id;
    d.insert(Some(l), 0, square).unwrap();
    d
}

/// A gradient of `stops`, dithered or Perceptual.
fn drawn_as_pixels(kind: GradientKind, stops: Vec<GradientStop>, dither: bool) -> Gradient {
    let method = if dither { GradientMethod::Classic } else { GradientMethod::Perceptual };
    Gradient { dither, method, ..Gradient::new(kind, stops) }
}

fn cyan_to_black() -> Vec<GradientStop> {
    vec![GradientStop::new(0.0, Color::cmyk(1.0, 0.0, 0.0, 0.0)), GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 0.0, 1.0))]
}

#[test]
fn dithered_and_perceptual_gradients_of_cmyk_stops_are_written_as_cmyk_images() {
    for mode in [ColorMode::Cmyk, ColorMode::Rgb] {
        for kind in [GradientKind::Linear, GradientKind::Radial] {
            for dither in [true, false] {
                let d = gradient_doc(mode, drawn_as_pixels(kind, cyan_to_black(), dither));
                let out = export_with_report(&d, &opts(json!({}))).unwrap();
                let w = written(&out.bytes);
                assert_eq!(w.len(), 1, "{mode:?} {kind:?} dither {dither}: opaque, no soft mask: {w:?}");
                assert_eq!(w[0].space, "DeviceCMYK", "{mode:?} {kind:?} dither {dither}");
                let back = import(&out.bytes).unwrap();
                let inks = all_images(&back)[0].cmyk().unwrap();
                assert_eq!((inks.width, inks.height), (100, 100));
                assert!(inks.data.chunks(4).all(|p| p[1] == 0 && p[2] == 0), "{mode:?} {kind:?} dither {dither}: only cyan and black");
                if kind == GradientKind::Linear {
                    let row = &inks.data[50 * 400..51 * 400];
                    assert!(close(&row[..4], &[254, 0, 0, 1], 3), "{mode:?} dither {dither}: {:?}", &row[..4]);
                    assert!(close(&row[396..], &[1, 0, 0, 254], 3), "{mode:?} dither {dither}: {:?}", &row[396..]);
                    if dither {
                        assert!(close(&row[50 * 4..50 * 4 + 4], &[127, 0, 0, 128], 3), "{mode:?}: {:?}", &row[50 * 4..50 * 4 + 4]);
                    }
                }
            }
        }
    }
    // Opacity goes in a soft mask, and the inks stay.
    let mut stops = cyan_to_black();
    stops[1].opacity = 0.5;
    let w = written(
        &export_with_report(&gradient_doc(ColorMode::Cmyk, drawn_as_pixels(GradientKind::Linear, stops, true)), &opts(json!({}))).unwrap().bytes,
    );
    assert_eq!(w.len(), 2, "the image and its soft mask: {w:?}");
    assert!(w.iter().any(|i| i.space == "DeviceCMYK") && w.iter().any(|i| i.space == "DeviceGray"), "{w:?}");
    // The Output settings convert the inks like any CMYK image's.
    let d = gradient_doc(ColorMode::Cmyk, drawn_as_pixels(GradientKind::Linear, cyan_to_black(), true));
    let w = written(&export_with_report(&d, &opts(json!({"output": {"conversion": "destination", "destination": SRGB}}))).unwrap().bytes);
    assert_eq!(w.len(), 1, "{w:?}");
    assert_ne!(w[0].space, "DeviceCMYK", "converted to RGB");
}

/// The image in process colors of a gradient between two spot inks (a dithered one in a PDF/A file,
/// a contour one in any) shows them printed over each other, as the canvas draws it; with a process
/// color at one end the two mix evenly.
#[test]
fn an_image_of_a_gradient_between_two_spot_inks_prints_them_over_each_other() {
    let colors = [("Warm", Color::rgb(1.0, 0.3, 0.0)), ("Ink", Color::BLACK)];
    let halfway = |kind: GradientKind, spot: bool| {
        let stops = colors.iter().zip([0.0, 1.0]).map(|((name, c), at)| GradientStop { swatch: Some((*name).into()), ..GradientStop::new(at, *c) });
        let mut d = gradient_doc(ColorMode::Rgb, Gradient { dither: kind == GradientKind::Linear, ..Gradient::new(kind, stops.collect()) });
        d.raster_effects_ppi = 144.0;
        for (name, color) in colors {
            d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: spot || name == "Warm" });
        }
        let settings = if kind == GradientKind::Contour { json!({}) } else { json!({"standard": "pdfA2b"}) };
        let back = import(&export_with_report(&d, &opts(settings)).unwrap().bytes).unwrap();
        let image = craft_image_codecs::decode(&all_images(&back)[0].bytes).unwrap();
        let (w, h) = (image.width() as usize, image.height() as usize);
        assert_eq!((w, h), (200, 200), "{kind:?}");
        // Halfway across, or halfway from the edge to the contour's 12 points.
        let x = if kind == GradientKind::Contour { 12 } else { w / 2 };
        image.to_rgba8()[(h / 2 * w + x) * 4..][..3].to_vec()
    };
    for kind in [GradientKind::Linear, GradientKind::Contour] {
        // Half of each ink lets half of the red through, 0.65 × 0.5 of the green and 0.5 × 0.5 of
        // the blue.
        let (over, even) = (halfway(kind, true), halfway(kind, false));
        assert!(close(&over, &[128, 83, 64], 8), "{kind:?} between spot inks: {over:?}");
        assert!(close(&even, &[128, 38, 0], 8), "{kind:?} to a process color: {even:?}");
    }
}

/// The colors between two stops mixed around the hue wheel are not mixes of the stops' inks: a
/// gradient of CMYK stops mixed that way is an RGB image, in a linear, radial, conic or diamond
/// gradient.
#[test]
fn hue_wheel_gradients_of_cmyk_stops_are_written_as_rgb_images() {
    for method in [GradientMethod::HueClockwise, GradientMethod::HueCounterclockwise] {
        for mode in [ColorMode::Cmyk, ColorMode::Rgb] {
            for kind in [GradientKind::Linear, GradientKind::Radial, GradientKind::Conic, GradientKind::Diamond] {
                let stops = vec![GradientStop::new(0.0, Color::cmyk(0.0, 1.0, 1.0, 0.0)), GradientStop::new(1.0, Color::cmyk(1.0, 1.0, 0.0, 0.0))];
                let d = gradient_doc(mode, Gradient { method, ..Gradient::new(kind, stops) });
                let out = export_with_report(&d, &opts(json!({}))).unwrap();
                let w = written(&out.bytes);
                assert_eq!(w.len(), 1, "{method:?} {mode:?} {kind:?}: one opaque image: {w:?}");
                assert_eq!(w[0].space, "DeviceRGB", "{method:?} {mode:?} {kind:?}");
                assert!(out.warnings.iter().any(|m| m.contains("exported as images")), "{method:?} {mode:?} {kind:?}: {:?}", out.warnings);
            }
        }
    }
}

/// A stop in another model keeps the RGB image, and one linked to a spot swatch makes it an image
/// in the inks.
#[test]
fn gradients_with_a_stop_that_is_not_process_cmyk_are_not_cmyk_images() {
    let cyan = || GradientStop::new(0.0, Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let others = [Color::rgb(1.0, 0.0, 0.0), Color::gray(0.5), Color::lab(50.0, 10.0, 10.0)];
    for mode in [ColorMode::Cmyk, ColorMode::Rgb] {
        for other in others {
            for dither in [true, false] {
                let d = gradient_doc(mode, drawn_as_pixels(GradientKind::Linear, vec![cyan(), GradientStop::new(1.0, other)], dither));
                let w = written(&export_with_report(&d, &opts(json!({}))).unwrap().bytes);
                assert_eq!(w.len(), 1, "{mode:?} {other:?}: {w:?}");
                assert_eq!(w[0].space, "DeviceRGB", "{mode:?} {other:?} dither {dither}");
            }
        }
    }
    // A stop of a spot swatch: a dithered fill is an image in the inks, without a warning.
    let gold = Color::cmyk(0.0, 0.2, 0.8, 0.1);
    let mut stop = GradientStop::new(1.0, gold);
    stop.swatch = Some("Gold".into());
    let mut d = gradient_doc(ColorMode::Cmyk, drawn_as_pixels(GradientKind::Linear, vec![cyan(), stop.clone()], true));
    d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(gold), global: true, spot: true });
    let out = export_with_report(&d, &opts(json!({}))).unwrap();
    let w = written(&out.bytes);
    assert_eq!(w.len(), 1, "{w:?}");
    assert_eq!(w[0].space, "DeviceN");
    // test-lint: allow copied-message several warnings have these words, and the test is that none of them is given
    assert!(!out.warnings.iter().any(|m| m.contains("written in process colors")), "{:?}", out.warnings);
    // A stop of a global process swatch is written as its CMYK color.
    let mut d = gradient_doc(ColorMode::Cmyk, drawn_as_pixels(GradientKind::Linear, vec![cyan(), stop], true));
    d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(gold), global: true, spot: false });
    let w = written(&export_with_report(&d, &opts(json!({}))).unwrap().bytes);
    assert_eq!(w[0].space, "DeviceCMYK", "{w:?}");
}

/// A stop linked to a spot swatch that prints no ink (it colors only clear stretches, sits out of
/// order where it colors nothing, or has a tint of 0 and no process plates) leaves a dithered
/// gradient of CMYK stops a CMYK image; a drawn stop with process plates at a tint of 0 still
/// prints, so its gradient is an image in its inks. Neither gets the spot warning.
#[test]
fn gradients_whose_spot_stops_print_nothing_stay_cmyk_images() {
    let gold = Color::cmyk(0.0, 0.2, 0.8, 0.1);
    let stop = |offset: f32, color: Color, opacity: f32| GradientStop { opacity, ..GradientStop::new(offset, color) };
    let spot = |offset: f32, opacity: f32| GradientStop { swatch: Some("Gold".into()), ..stop(offset, gold, opacity) };
    let (cyan, black) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let clear = vec![stop(0.0, cyan, 1.0), stop(0.5, black, 1.0), stop(0.6, black, 0.0), spot(0.8, 0.0), stop(1.0, black, 0.0)];
    let out_of_order = vec![stop(0.0, cyan, 1.0), stop(0.6, black, 1.0), spot(0.3, 1.0), stop(0.6, black, 1.0), stop(1.0, black, 1.0)];
    let no_tint = vec![stop(0.0, cyan, 1.0), GradientStop { tint: 0.0, ..spot(1.0, 1.0) }];
    let plates = vec![stop(0.0, cyan, 1.0), GradientStop { tint: 0.0, plates: Some([0.0, 0.0, 0.0, 0.5]), ..spot(1.0, 1.0) }];
    for (name, stops, prints) in
        [("clear", clear, false), ("out of order", out_of_order, false), ("tint 0", no_tint, false), ("plates", plates, true)]
    {
        let mut d = gradient_doc(ColorMode::Cmyk, drawn_as_pixels(GradientKind::Linear, stops, true));
        d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(gold), global: true, spot: true });
        let out = export_with_report(&d, &opts(json!({}))).unwrap();
        let w = written(&out.bytes);
        let warned = out.warnings.iter().any(|m| m.contains("written in process colors"));
        let (space, other) = if prints { ("DeviceN", "DeviceCMYK") } else { ("DeviceCMYK", "DeviceN") };
        assert!(w.iter().any(|i| i.space == space), "{name}: {w:?}");
        assert!(!w.iter().any(|i| i.space == other || i.space == "DeviceRGB"), "{name}: {w:?}");
        assert!(!warned, "{name}: {:?}", out.warnings);
    }
}

#[test]
fn freeform_gradients_of_lab_points_are_written_as_their_lab_mix() {
    let d = freeform_doc(ColorMode::Rgb, Color::lab(90.0, -60.0, 40.0), Color::lab(30.0, 60.0, -40.0), 1.0);
    let out = export_with_report(&d, &opts(json!({}))).unwrap();
    assert_eq!(written(&out.bytes)[0].space, "DeviceRGB");
    let back = import(&out.bytes).unwrap();
    let px = craft_image_codecs::decode(&all_images(&back)[0].bytes)
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap()
        .to_rgba8();
    let got = px.get_pixel(px.width() / 2, px.height() / 2).0;
    let want = Color::lab(60.0, 0.0, 0.0).to_rgba8(1.0);
    assert!(close(&got, &want, 6), "{got:?} vs {want:?}");
}

#[test]
fn gray_freeform_points_are_written_as_black_ink_in_a_cmyk_document() {
    let (a, b) = (Color::gray(0.2), Color::gray(0.8));
    let out = export_with_report(&freeform_doc(ColorMode::Cmyk, a, b, 1.0), &opts(json!({}))).unwrap();
    let w = written(&out.bytes);
    assert_eq!(w[0].space, "DeviceCMYK", "{w:?}");
    let back = import(&out.bytes).unwrap();
    let inks = all_images(&back)[0].cmyk().unwrap();
    let at = (inks.height as usize / 2 * inks.width as usize + inks.width as usize / 2) * 4;
    assert!(close(&inks.data[at..at + 4], &[0, 0, 0, 128], 6), "{:?}", &inks.data[at..at + 4]);
    // An RGB document writes them as an image in RGB.
    let w = written(&export_with_report(&freeform_doc(ColorMode::Rgb, a, b, 1.0), &opts(json!({}))).unwrap().bytes);
    assert_ne!(w[0].space, "DeviceCMYK", "{w:?}");
}

/// #2950: Press Quality converts to the document's profile with its numbers kept, so in a CMYK
/// document an RGB image comes out CMYK, as the press needs; with no conversion (the default
/// preset) it stays RGB, as before.
#[test]
fn press_quality_writes_an_rgb_image_in_a_cmyk_document_as_cmyk() {
    let rgb = image::RgbImage::from_fn(4, 4, |x, y| image::Rgb([(x * 60) as u8, (y * 60) as u8, 128]));
    let blob = ImageBlob { mime: "image/png".into(), bytes: Arc::new(png(rgb)), proxy: None, file_font: Default::default() };
    let d = image_doc(blob, 4, 4);
    let press = builtin_presets(APP).into_iter().find(|p| p.name == "Press Quality").unwrap().settings;
    assert_eq!(press.output.conversion, ColorConversion::PreserveNumbers);
    let options = PdfOptions { settings: press, created: Some(1_700_000_000), ..Default::default() };
    let w = written(&export_with_report(&d, &options).unwrap().bytes);
    assert_eq!(w.len(), 1, "{w:?}");
    assert_eq!((w[0].space.as_str(), w[0].icc_n), ("DeviceCMYK", None), "Press Quality");
    let w = written(&export_with_report(&d, &opts(json!({}))).unwrap().bytes);
    assert_eq!(w[0].space, "DeviceRGB", "no conversion");
}

/// #3012 review: in an RGB document Press Quality converts to Document CMYK too, the CMYK
/// profile in effect: a CMYK image keeps its inks (not converted to RGB), and an RGB image comes
/// out CMYK.
#[test]
fn press_quality_writes_cmyk_in_an_rgb_document_too() {
    let press =
        || PdfOptions { settings: builtin_preset("Press Quality", APP).unwrap().settings, created: Some(1_700_000_000), ..Default::default() };
    assert_eq!(press().settings.output.destination, DOCUMENT_CMYK);
    let ink = [0u8, 102, 255, 0];
    let tiff = ImageBlob::cmyk_tiff(&Inks::new(4, 4, flat(ink, 16)).unwrap()).unwrap();
    let rgb = image::RgbImage::from_fn(4, 4, |x, y| image::Rgb([(x * 60) as u8, (y * 60) as u8, 128]));
    let png_blob = ImageBlob { mime: "image/png".into(), bytes: Arc::new(png(rgb)), proxy: None, file_font: Default::default() };
    for (what, blob) in [("CMYK image", tiff), ("RGB image", png_blob)] {
        let mut d = image_doc(blob, 4, 4);
        d.color_mode = ColorMode::Rgb;
        let out = export_with_report(&d, &press()).unwrap();
        let w = written(&out.bytes);
        assert_eq!(w.len(), 1, "{what}: {w:?}");
        assert_eq!(w[0].space, "DeviceCMYK", "{what} in an RGB document");
        // Preserve Numbers: the CMYK image comes back with the inks it had.
        if what == "CMYK image" {
            let back = import(&out.bytes).unwrap();
            assert_eq!(all_images(&back)[0].cmyk().unwrap().data, flat(ink, 16), "{what} inks");
        }
    }
}

/// Image blobs at every group depth and on every imported page, in paint order.
fn indexed_blobs(d: &Document) -> Vec<ImageBlob> {
    let mut out = vec![];
    for layer in &d.layers {
        layer.walk(&mut |n| {
            if let NodeKind::Image(im) = &n.kind {
                out.push(d.images[&im.key].clone());
            }
        });
    }
    out
}

/// Resource names and inline abbreviations reach the same palette reader as explicit arrays.
/// Short named palettes still warn.
#[test]
fn indexed_named_palettes_keep_their_inks_and_reject_short_tables() {
    let bases = [
        ("/DeviceCMYK", "FF00000000FF0000", "FF000000"),
        ("[/DeviceN [/Cyan /Magenta] /DeviceCMYK 6 0 R]", "FF0000FF", "FF00"),
        ("[/Separation /TestInk /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>]", "0080", "00"),
        ("[/DeviceN [/TestInk] /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>]", "0080", "00"),
    ];
    for (base, palette, short) in bases {
        for inline in [false, true] {
            let read = |table: &str, named: bool| {
                let space = format!("[/Indexed {base} 1 <{table}>]");
                let cs = if named { "/CS0" } else { &space };
                let resources = format!("/ColorSpace << /CS0 {space} >>");
                let images = [(format!("/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace {cs}"), vec![0, 1])];
                let content = if inline {
                    format!("q 50 0 0 50 10 10 cm BI /W 2 /H 1 /BPC 8 /CS {cs} /F /AHx ID 0001> EI Q")
                } else {
                    "q 50 0 0 50 10 10 cm /Im0 Do Q".to_string()
                };
                import_with_report(
                    &pdf_with_content(
                        &images,
                        &[stream("/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]", b"{ 0 0 }")],
                        "",
                        &resources,
                        &content,
                        "",
                    ),
                    &ImportOptions::default(),
                )
                .unwrap()
            };
            let explicit = read(palette, false);
            let named = read(palette, true);
            let (want, got) = (indexed_blobs(&explicit.document), indexed_blobs(&named.document));
            assert_eq!(got.len(), 1, "{base} inline={inline}: {:?}", named.warnings);
            assert_eq!(got[0].bytes, want[0].bytes, "{base} inline={inline}");
            assert!(!named.warnings.iter().any(|w| w == crate::import_image::INCOMPLETE_INDEXED));
            let colored = |d: &Document| {
                let mut paints = vec![];
                for layer in &d.layers {
                    layer.walk(&mut |n| {
                        if matches!(n.kind, NodeKind::Image(_)) {
                            paints.push(n.extras().colorize.clone());
                        }
                    });
                }
                paints
            };
            assert_eq!(colored(&named.document), colored(&explicit.document));
            assert!(got[0].is_cmyk() || colored(&named.document).iter().all(Option::is_some));
            let bad = read(short, true);
            assert!(!indexed_blobs(&bad.document)[0].is_cmyk());
            assert!(colored(&bad.document).iter().all(Option::is_none));
            assert!(bad.warnings.iter().any(|w| w == crate::import_image::UNREAD || w == crate::import_image::UNREAD_TINTS), "{:?}", bad.warnings);
        }
    }
}

/// Inverting transfers apply to each Indexed draw, including repeated images and form content.
#[test]
fn indexed_transfer_functions_decode_each_draw_without_reusing_inks() {
    let spot = "[/Separation /TestInk /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>]";
    let spaces = [
        "[/Indexed /DeviceCMYK 1 <19000000004C0000>]".to_string(),
        "[/Indexed [/DeviceN [/Cyan /Magenta] /DeviceCMYK 7 0 R] 1 <1900004C>]".to_string(),
        format!("[/Indexed {spot} 1 <194C>]"),
        "[/Indexed [/DeviceN [/TestInk] /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>] 1 <194C>]".to_string(),
    ];
    for space in spaces {
        for tr in ["TR", "TR2"] {
            for nested in [false, true] {
                for inline in [false, true] {
                    let images = [(format!("/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace {space}"), vec![0, 1])];
                    let lower_priority = if tr == "TR2" { "/TR /Identity" } else { "" };
                    let resources = format!(
                        "/ColorSpace << /CS0 {space} >> /ExtGState << /Invert << /{tr} << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >> {lower_priority} >> >>"
                    );
                    let draw = if inline { "BI /W 2 /H 1 /BPC 8 /CS /CS0 /F /AHx ID 0001> EI" } else { "/Im0 Do" };
                    let content =
                        format!("q 50 0 0 50 10 10 cm /Invert gs {draw} Q q 50 0 0 50 70 10 cm {draw} Q q 50 0 0 50 130 10 cm /Invert gs {draw} Q");
                    let extra = [
                        stream(
                            &format!("/Type /XObject /Subtype /Form /BBox [0 0 300 100] /Resources << /XObject << /Im0 5 0 R >> {resources} >>"),
                            content.as_bytes(),
                        ),
                        stream("/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]", b"{ 0 0 }"),
                    ];
                    let pdf = pdf_with_content(
                        &images,
                        &extra,
                        "",
                        &resources,
                        if nested { "/Form Do" } else { &content },
                        if nested { "/Form 6 0 R" } else { "" },
                    );
                    let d = import(&pdf).unwrap();
                    let b = indexed_blobs(&d);
                    assert_eq!(b.len(), 3, "{space} {tr} nested={nested} inline={inline}");
                    assert!(b.iter().all(|b| !b.is_cmyk()));
                    let mut colored = false;
                    for layer in &d.layers {
                        layer.walk(&mut |n| colored |= n.extras().colorize.is_some());
                    }
                    assert!(!colored);
                    let rgba = |i: usize| craft_image_codecs::decode(&b[i].bytes).unwrap().to_rgba8();
                    let expected: Vec<_> = rgba(1).as_chunks::<4>().0.iter().flat_map(|p| [255 - p[0], 255 - p[1], 255 - p[2], p[3]]).collect();
                    assert_eq!(rgba(0), expected, "{space} {tr} nested={nested} inline={inline}");
                    assert_eq!(rgba(0), rgba(2));
                }
            }
        }
    }
}

/// A shared name may have different palettes on different pages or in form resource scopes.
/// Conflicting scopes decode each draw instead of reusing another scope's inks or pixels.
#[test]
fn indexed_named_palettes_do_not_cross_resource_scopes() {
    for (pages, same) in [(true, false), (false, false), (false, true)] {
        let palettes = [
            "[/Indexed /DeviceCMYK 1 <FF00000000800000>]",
            if same { "[/Indexed /DeviceCMYK 1 <FF00000000800000>]" } else { "[/Indexed /DeviceCMYK 1 <0000FF0000000080>]" },
        ];
        let resources = |space: &str| format!("/ColorSpace << /CS0 {space} >>");
        let draw = "q 50 0 0 50 10 10 cm BI /W 2 /H 1 /BPC 8 /CS /CS0 /F /AHx ID 0001> EI Q";
        let page = |space: &str, content: u32| {
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 100] /Resources << {} >> /Contents {content} 0 R >>", resources(space))
                .into_bytes()
        };
        let page0 = if pages {
            page(palettes[0], 5)
        } else {
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 100] /Resources << /XObject << /F0 8 0 R /F1 9 0 R >> >> /Contents 5 0 R >>".to_vec()
        };
        let objects = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            if pages { b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec() } else { b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec() },
            page0,
            page(palettes[1], 6),
            stream("", if pages { draw.as_bytes() } else { b"/F0 Do q 1 0 0 1 60 0 cm /F1 Do Q q 1 0 0 1 120 0 cm /F0 Do Q" }),
            stream("", draw.as_bytes()),
            b"null".to_vec(),
            stream(&format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << {} >>", resources(palettes[0])), draw.as_bytes()),
            stream(&format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << {} >>", resources(palettes[1])), draw.as_bytes()),
        ];
        let report = import_with_report(&pdf_of(&objects), &ImportOptions::default()).unwrap();
        let b = indexed_blobs(&report.document);
        assert_eq!(b.len(), if pages { 2 } else { 3 }, "pages={pages} same={same}: {:?}", report.warnings);
        if pages || same {
            assert!(b.iter().all(|b| b.is_cmyk()));
            assert_eq!(b[0].cmyk().unwrap().data, [255, 0, 0, 0, 0, 128, 0, 0]);
            if pages {
                assert_eq!(b[1].cmyk().unwrap().data, [0, 0, 255, 0, 0, 0, 0, 128]);
            } else {
                assert_eq!(b[0].bytes, b[2].bytes);
            }
        } else {
            assert!(b.iter().all(|b| !b.is_cmyk()));
            let rgba = |i: usize| craft_image_codecs::decode(&b[i].bytes).unwrap().to_rgba8();
            assert_ne!(rgba(0), rgba(1));
            assert_eq!(rgba(0), rgba(2));
            assert!(report.warnings.iter().any(|w| w.contains("conflicting resource color space")));
        }
    }
}

/// Codec-backed Indexed streams are routed to the interpreter before reading any palette
/// samples. These empty synthetic streams test dispatch without invoking the codecs.
#[test]
fn indexed_codec_filters_are_left_to_the_interpreter() {
    for base in ["/DeviceCMYK", "[/Separation /TestInk /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>]"] {
        for filter in ["DCTDecode", "JPXDecode", "JBIG2Decode", "CCITTFaxDecode"] {
            let source = pdf_with_images(
                &[(format!("/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace [/Indexed {base} 1 <00000000FFFFFFFF>] /Filter /{filter}"), vec![])],
                &[],
            );
            let pdf = Pdf::new(Arc::new(source)).unwrap();
            let st = pdf
                .objects()
                .into_iter()
                .find_map(|o| match o {
                    Object::Stream(st) if st.dict().get::<Name<'_>>(b"Subtype").is_some_and(|n| n.as_ref() == b"Image") => Some(st),
                    _ => None,
                })
                .unwrap();
            let cs = st.dict().get::<Object<'_>>(b"ColorSpace");
            assert!(crate::import_image::cmyk(&st, cs.as_ref(), 2, 1, None).unwrap().is_none(), "{base} {filter}");
            assert!(crate::import_image::one_ink_space(&st, cs.as_ref()).is_none(), "{base} {filter}");
        }
    }
}

/// The transfer fallback is specific to Indexed images; direct process and one-ink images
/// keep their existing handling on pages that have transfers.
#[test]
fn indexed_transfer_guard_keeps_direct_ink_images_unchanged() {
    for (space, data) in [
        ("/DeviceCMYK", vec![25, 0, 0, 0, 0, 76, 0, 0]),
        ("[/DeviceN [/Cyan /Magenta] /DeviceCMYK 6 0 R]", vec![25, 0, 0, 76]),
        ("[/Separation /TestInk /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>]", vec![25, 76]),
    ] {
        let images = [(format!("/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace {space}"), data)];
        let extra = [stream("/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]", b"{ 0 0 }")];
        let resources = "/ExtGState << /Invert << /TR << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >> >> >>";
        let read = |content| import(&pdf_with_content(&images, &extra, "", resources, content, "")).unwrap();
        let normal = read("q 50 0 0 50 10 10 cm /Im0 Do Q");
        let transfer = read("/Invert gs q 50 0 0 50 10 10 cm /Im0 Do Q");
        let (normal, transfer) = (indexed_blobs(&normal), indexed_blobs(&transfer));
        assert_eq!(normal.len(), 1);
        assert_eq!(transfer.len(), 1);
        assert_eq!(normal[0].bytes, transfer[0].bytes, "{space}");
    }
}

/// Distinct image objects may share every dictionary entry but paint different indices.
#[test]
fn indexed_xobjects_with_identical_dictionaries_keep_their_own_samples() {
    let dict = "/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace [/Indexed /DeviceCMYK 1 <FF00000000800000>]";
    let images = [(dict.to_string(), vec![0, 1]), (dict.to_string(), vec![1, 0])];
    let d = import(&pdf_with_images(&images, &[])).unwrap();
    let b = indexed_blobs(&d);
    assert_eq!(b.len(), images.len());
    let (first, second) = (b[0].cmyk().unwrap(), b[1].cmyk().unwrap());
    assert_ne!(first.data, second.data);
    assert_eq!(first.data.as_chunks::<4>().0.iter().rev().copied().collect::<Vec<_>>(), second.data.as_chunks::<4>().0);
}

/// A non-Indexed named space stays on the decoded path. A missing resource uses the
/// interpreter's default gray space, with a warning that its color space could not be resolved.
#[test]
fn indexed_resource_resolution_failure_warns_without_preserving_inks() {
    let content = "q 50 0 0 50 10 10 cm BI /W 2 /H 1 /BPC 8 /CS /CS0 /F /AHx ID 1020> EI Q";
    let mut previous = None;
    for resources in ["/ColorSpace << /CS0 /DeviceGray >>", ""] {
        let source = pdf_with_content(&[], &[], "", resources, content, "");
        let report = import_with_report(&source, &ImportOptions::default()).unwrap();
        let images = indexed_blobs(&report.document);
        assert_eq!(images.len(), 1, "{:?}", report.warnings);
        assert!(!images[0].is_cmyk());
        if let Some(bytes) = previous {
            assert_eq!(images[0].bytes, bytes);
        }
        previous = Some(images[0].bytes.clone());
        assert_eq!(report.warnings.iter().any(|w| w.contains("unresolved or conflicting resource color space")), resources.is_empty());
    }
}

/// Pattern cells are interpreted without the page scan. A named sRGB ICC space there is not
/// an unresolved ink space, and its pixels match a direct RGB image.
#[test]
fn named_rgb_images_in_pattern_cells_import_without_ink_warnings() {
    let read = |space| {
        let pattern = stream(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << /ColorSpace << /CS0 [/ICCBased 6 0 R] >> >>",
            format!("q 10 0 0 10 0 0 cm BI /W 2 /H 1 /BPC 8 /CS {space} /F /AHx ID FF00000000FF> EI Q").as_bytes(),
        );
        let source = pdf_with_content(
            &[],
            &[pattern, stream("/N 3", &cms::icc_bytes(SRGB).unwrap())],
            "",
            "/ColorSpace << /CS0 [/ICCBased 6 0 R] >> /Pattern << /P0 5 0 R >>",
            "/Pattern cs /P0 scn 0 0 100 100 re f",
            "",
        );
        import_with_report(&source, &ImportOptions::default()).unwrap()
    };
    let explicit = read("/DeviceRGB");
    let named = read("/CS0");
    assert!(
        !named.warnings.iter().any(|w| w.contains("unresolved or conflicting resource color space")),
        "a named RGB image in a pattern cell should not warn about inks: {:?}",
        named.warnings
    );
    assert_eq!(named.document.images.len(), 1, "the pattern's image must be imported");
    assert_eq!(explicit.document.images.len(), 1);
    assert_eq!(named.document.images.values().next().unwrap().bytes, explicit.document.images.values().next().unwrap().bytes);
}

/// Missing palette definitions can prevent the interpreter from reporting an image at all.
/// The preflight scan reports those definitions, whether direct or named, even with no pixels.
#[test]
fn indexed_missing_palette_definitions_warn_before_image_dispatch() {
    let spot = "[/Separation /TestInk /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>]";
    let device_n = "[/DeviceN [/TestInk] /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>]";
    for base in ["/DeviceCMYK", spot, device_n] {
        for named in [false, true] {
            let space = format!("[/Indexed {base} 2]");
            let cs = if named { "/CS0" } else { &space };
            let content = format!("q 50 0 0 50 10 10 cm BI /W 2 /H 1 /BPC 8 /CS {cs} /F /AHx ID 0001> EI Q");
            let resources = format!("/ColorSpace << /CS0 {space} >>");
            let source = pdf_with_content(&[], &[], "", &resources, &content, "");
            let report = import_with_report(&source, &ImportOptions::default()).unwrap();
            assert!(indexed_blobs(&report.document).is_empty(), "{base} named={named}");
            assert!(report.warnings.iter().any(|w| w == crate::import_image::INCOMPLETE_INDEXED), "{base} named={named}: {:?}", report.warnings);
            assert!(!report.document.swatches.iter().any(|s| s.spot));
        }
    }
}

/// Preblended Indexed palettes must use decoded colors, while ordinary soft masks keep inks.
/// Repeated draws must retain both their alpha and their choice of decoded or native colors.
#[test]
fn indexed_matte_masks_decode_colors_but_ordinary_masks_keep_inks() {
    let bases = [
        ("/DeviceCMYK", "8000000000400000", "0 0 0 0"),
        ("[/DeviceN [/Cyan /Magenta] /DeviceCMYK 7 0 R]", "80000040", "0 0"),
        ("[/Separation /TestInk /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>]", "4080", "0"),
        ("[/DeviceN [/TestInk] /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>]", "4080", "0"),
    ];
    for (base, table, matte) in bases {
        for named in [false, true] {
            for mask in ["none", "ordinary", "matte"] {
                let space = format!("[/Indexed {base} 1 <{table}>]");
                let cs = if named { "/CS0" } else { &space };
                let smask = if mask == "none" { "" } else { "/SMask 6 0 R" };
                let matte = if mask == "matte" { format!("/Matte [{matte}]") } else { String::new() };
                let images = [(format!("/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace {cs} {smask}"), vec![0, 1])];
                let extra = [
                    stream(
                        &format!("/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray {matte}"),
                        &[128, 128],
                    ),
                    stream("/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]", b"{ 0 0 }"),
                ];
                let content = "q 50 0 0 50 10 10 cm /Im0 Do Q q 50 0 0 50 70 10 cm /Im0 Do Q";
                let report = import_with_report(
                    &pdf_with_content(&images, &extra, "", &format!("/ColorSpace << /CS0 {space} >>"), content, ""),
                    &ImportOptions::default(),
                )
                .unwrap();
                let blobs = indexed_blobs(&report.document);
                assert_eq!(blobs.len(), 2, "{base} named={named} mask={mask}: {:?}", report.warnings);
                assert_eq!(blobs[0].bytes, blobs[1].bytes);
                let mut colorized = vec![];
                for layer in &report.document.layers {
                    layer.walk(&mut |n| {
                        if matches!(n.kind, NodeKind::Image(_)) {
                            colorized.push(n.extras().colorize.is_some());
                        }
                    });
                }
                assert_eq!(colorized.len(), blobs.len());
                if mask == "matte" {
                    assert!(blobs.iter().all(|b| !b.is_cmyk()), "{base} named={named}");
                    assert!(colorized.iter().all(|c| !c), "{base} named={named}");
                    let rgba = craft_image_codecs::decode(&blobs[0].bytes).unwrap().to_rgba8();
                    assert_eq!(rgba.len(), 8);
                    assert!(rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 128), "{base}: {rgba:?}");
                } else {
                    assert!(blobs.iter().all(ImageBlob::is_cmyk) || colorized.iter().all(|c| *c), "{base} named={named} mask={mask}");
                }
            }
        }
    }
}

/// A Matte fallback whose samples cannot be decoded must report the skipped image.
#[test]
fn indexed_matte_images_with_unreadable_samples_warn_and_are_skipped() {
    for base in ["/DeviceCMYK", "[/Separation /TestInk /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>]"] {
        let images = [(
            format!("/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace [/Indexed {base} 1 <00000000FFFFFFFF>] /SMask 6 0 R /Filter /DCTDecode"),
            b"invalid JPEG".to_vec(),
        )];
        let mask = stream("/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Matte [0]", &[128, 128]);
        let report = import_with_report(&pdf_with_images(&images, &[mask]), &ImportOptions::default()).unwrap();
        assert!(indexed_blobs(&report.document).is_empty(), "{base}");
        assert!(report.warnings.iter().any(|w| w == "an image could not be decoded and was skipped"), "{base}: {:?}", report.warnings);
        assert!(!report.document.swatches.iter().any(|s| s.spot));
    }
}

/// Direct process and single-ink samples can be preblended too; extracting only mask alpha
/// must not retain those samples as native inks. Ordinary masks still preserve them.
#[test]
fn direct_matte_masks_decode_colors_but_ordinary_masks_keep_inks() {
    for (space, samples, matte) in [
        ("/DeviceCMYK", vec![128, 0, 0, 0, 0, 64, 0, 0], "0 0 0 0"),
        ("[/DeviceN [/Cyan /Magenta] /DeviceCMYK 7 0 R]", vec![128, 0, 0, 64], "0 0"),
        ("[/Separation /TestInk /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>]", vec![64, 128], "0"),
        ("[/DeviceN [/TestInk] /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>]", vec![64, 128], "0"),
    ] {
        for preblended in [false, true] {
            let images = [(format!("/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace {space} /SMask 6 0 R"), samples.clone())];
            let matte = if preblended { format!("/Matte [{matte}]") } else { String::new() };
            let extra = [
                stream(
                    &format!("/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray {matte}"),
                    &[128, 128],
                ),
                stream("/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]", b"{ 0 0 }"),
            ];
            let d = import(&pdf_with_images(&images, &extra)).unwrap();
            let blobs = indexed_blobs(&d);
            assert_eq!(blobs.len(), 1, "{space} matte={preblended}");
            let mut colorized = false;
            for layer in &d.layers {
                layer.walk(&mut |n| colorized |= n.extras().colorize.is_some());
            }
            if preblended {
                assert!(!blobs[0].is_cmyk(), "{space}");
                assert!(!colorized, "{space}");
                let rgba = craft_image_codecs::decode(&blobs[0].bytes).unwrap().to_rgba8();
                assert_eq!(rgba.len(), 8);
                assert!(rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 128), "{space}: {rgba:?}");
            } else {
                assert!(blobs[0].is_cmyk() || colorized, "{space}");
            }
        }
    }
}
