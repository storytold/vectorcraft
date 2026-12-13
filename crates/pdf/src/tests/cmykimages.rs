//! CMYK images keep their CMYK samples from import to export (issue #320): a CMYK JPEG passes
//! through unchanged, other CMYK images keep their ink amounts, and only the Output settings
//! convert them.

use std::sync::Arc;

use craft::pdf::syntax::Pdf;
use craft::pdf::syntax::content::{TypedIter, ops::TypedInstruction};
use craft::pdf::syntax::object::{Array, Dict, Name, Object, Stream};
use craft::pdf::syntax::page::Resources;
use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::json;
use vectorcraft_color::cms::{self, DEVICE_CMYK, GENERIC_CMYK, SRGB};
use vectorcraft_color::{
    BlendMode, Color, Freeform, FreeformPoint, Gradient, GradientKind, GradientMethod, GradientPaint, GradientStop, Paint, Swatch,
};
use vectorcraft_doc::cmyk::Inks;
use vectorcraft_doc::{Appearance, ColorMode, Document, ImageBlob, ImageObject, Node, NodeKind};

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

/// An original four-pixel fixture with independent process and spot amounts.
fn native_separated_doc() -> Document {
    use vectorcraft_doc::separated::{InkPlate, Separated};
    let s = Separated::new(
        4,
        1,
        vec![
            InkPlate { name: "Black".into(), cmyk: [0.0; 4], data: vec![0, 255, 0, 255] },
            InkPlate { name: "SpotRed".into(), cmyk: [0.0, 1.0, 1.0, 0.0], data: vec![0, 0, 255, 255] },
        ],
    )
    .unwrap();
    let mut d = image_doc(ImageBlob::separated_tiff(&s, None, &[]).unwrap(), 4, 1);
    d.swatches.push(Swatch { name: "SpotRed".into(), paint: Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)), global: true, spot: true });
    d
}

const GRID_ALPHA: [u8; 4] = [255, 128, 0, 64];

#[test]
fn native_separated_print_obeys_each_composite_overprint_policy() {
    for policy in ["discard", "simulate", "preserve"] {
        let d = native_separated_doc();
        let settings = serde_json::from_value(json!({"advanced": {"overprints": policy}})).unwrap();
        let report = print(&d, &PrintOptions { settings, ..Default::default() }).unwrap();
        let (draws, _) = drawn_rasters(&report.bytes);
        assert_eq!(draws.len(), if policy == "preserve" { 2 } else { 1 }, "{policy}: {draws:?}");
        assert_eq!(draws[0].space, "DeviceCMYK", "{policy}: process base or composite");
        assert_eq!(draws[0].spot, None);
        assert!(!draws[0].overprint);
        if policy == "preserve" {
            assert_eq!(draws[1].spot.as_deref(), Some("SpotRed"));
            assert!(draws[1].overprint);
        }
    }
}

#[test]
fn native_separated_jpeg_override_is_reported_without_changing_plate_samples() {
    let d = native_separated_doc();
    for (kind, compression) in [("color", "jpeg"), ("color", "zip"), ("color", "auto"), ("gray", "jpeg")] {
        let report = export_with_report(&d, &opts(json!({"compression": {kind: {"compression": compression}}}))).unwrap();
        let (draws, _) = drawn_rasters(&report.bytes);
        assert_eq!(draws.len(), 2);
        assert_eq!(draws[1].samples, [0, 0, 255, 255]);
        assert_eq!(
            report.warnings.iter().any(|warning| warning.contains("JPEG")),
            kind == "color" && compression == "jpeg",
            "{kind} {compression}: {:?}",
            report.warnings
        );
    }
}

#[test]
fn native_separated_reports_unsupported_compression_choices() {
    let d = native_separated_doc();
    let mut missing = Vec::new();
    for (compression, warning) in [("none", "uncompressed images"), ("jpeg2000", "JPEG 2000 compression is not supported")] {
        let report = export_with_report(&d, &opts(json!({"compression": {"color": {"compression": compression}}}))).unwrap();
        let (draws, _) = drawn_rasters(&report.bytes);
        assert_eq!(draws.len(), 2);
        assert_eq!(draws[1].samples, [0, 0, 255, 255]);
        if !report.warnings.iter().any(|text| text.contains(warning)) {
            missing.push(compression);
        }
    }
    assert!(missing.is_empty(), "missing warnings for {missing:?}");
}

#[test]
fn native_separated_print_plans_stop_when_plate_decoding_is_canceled() {
    let stopped = [false, true].map(|postscript| {
        std::thread::spawn(move || {
            let d = native_separated_doc();
            let token = vectorcraft_doc::cancel::CancelToken::new();
            let cancel = token.clone();
            let sink: vectorcraft_doc::cancel::ProgressSink = std::rc::Rc::new(move |_, _, _| cancel.cancel());
            let settings = serde_json::from_value(json!({"output": {"mode": "separations"}})).unwrap();
            let opts = PrintOptions { settings, postscript, ..Default::default() };
            let result = vectorcraft_doc::cancel::scope(&token, Some(sink), || plan(&d, &opts));
            token.is_cancelled() && matches!(result, Err(PdfError::Cancelled))
        })
        .join()
        .unwrap()
    });
    assert_eq!(stopped, [true, true]);
}

#[test]
fn a_plate_preview_remains_available_inside_a_canceled_scope() {
    let d = native_separated_doc();
    let token = vectorcraft_doc::cancel::CancelToken::new();
    token.cancel();
    let preview = vectorcraft_doc::cancel::scope(&token, None, || crate::plate_document(&d, &Default::default(), "SpotRed"));
    assert_eq!(preview.color_mode, ColorMode::Rgb);
    let (width, height, rgba) = preview.images["img"].rgba().unwrap();
    assert_eq!((width, height), (4, 1));
    assert_eq!(rgba.as_chunks::<4>().0.iter().map(|pixel| pixel[0]).collect::<Vec<_>>(), [255, 255, 0, 0]);
}

#[test]
fn native_separated_nested_intertwine_keeps_the_warp_blend_decision() {
    for blend in [BlendMode::Normal, BlendMode::Multiply] {
        let mut d = native_separated_doc();
        let id = d.layers[0].children().unwrap()[0].id;
        let image = d.node_mut(id).unwrap();
        image.blend = blend;
        image.set_image_corners([(0.0, 0.0), (40.0, 0.0), (34.0, 10.0), (4.0, 10.0)].map(|(x, y)| Point::new(x, y))).unwrap();
        let image = Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().remove(0);
        let inner = Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![image] });
        let outer = Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(inner)] });
        Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(Arc::new(outer));
        let report = export_with_report(&d, &opts(json!({}))).unwrap();
        let (draws, _) = drawn_rasters(&report.bytes);
        assert!(!draws.is_empty());
        assert_eq!(draws.iter().any(|draw| draw.spot.is_some()), blend == BlendMode::Normal, "{blend:?}: {draws:?}");
        assert_eq!(report.warnings.iter().any(|warning| warning.contains("blend mode is not Normal")), blend == BlendMode::Multiply);
        if blend == BlendMode::Multiply {
            assert!(draws.iter().all(|draw| draw.under_isolated_blend), "the blend must apply to the assembled warp");
        }
    }
}

#[test]
fn native_separated_nested_warp_downsamples_with_its_grid_mask() {
    let mut d = native_separated_doc();
    let id = d.layers[0].children().unwrap()[0].id;
    let image = d.node_mut(id).unwrap();
    let NodeKind::Image(im) = &mut image.kind else { panic!("image fixture") };
    im.xf = Affine::scale(3.6);
    image.set_image_corners([(0.0, 0.0), (14.4, 0.0), (13.6, 3.6), (0.8, 3.6)].map(|(x, y)| Point::new(x, y))).unwrap();
    let mut art = image.clone();
    art.id = d.alloc_id();
    let NodeKind::Image(im) = &mut art.kind else { panic!("image mask") };
    im.key = "mask".into();
    d.images.insert("mask".into(), ImageBlob::png(png(image::GrayImage::from_raw(4, 1, vec![254, 0, 254, 0]).unwrap())));
    let mask = vectorcraft_doc::OpacityMask::new(art, true);
    d.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(mask));
    let image = Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().remove(0);
    let art = Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![image] });
    Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(Arc::new(art));
    let compression = json!({"color": {"downsample": "average", "ppi": 10.0, "abovePpi": 15.0, "compression": "zip"}});
    let report = export_with_report(&d, &opts(json!({"compression": compression}))).unwrap();
    let (draws, _) = drawn_rasters(&report.bytes);
    assert!(report.warnings.iter().any(|w| w.contains("alpha-weighted composite")), "{:?}", report.warnings);
    assert!(!draws.is_empty());
    for draw in draws {
        assert_eq!(draw.space, "DeviceCMYK");
        assert_eq!(draw.alpha.as_deref(), Some([127, 127].as_slice()));
        assert!(draw.samples.as_chunks::<4>().0.iter().all(|p| p[3] == 0), "hidden black must not contribute: {draw:?}");
    }
}

#[test]
fn native_separated_envelopes_keep_the_original_blend_and_restore_the_next_image() {
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
    for blend in [BlendMode::Normal, BlendMode::Multiply] {
        for nested in [false, true] {
            for masked in [false, true] {
                let mut d = native_separated_doc();
                let image = Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().remove(0);
                let mut image = (*image).clone();
                image.blend = blend;
                let envelope = |d: &mut Document, image: Node| {
                    Node::new(
                        d.alloc_id(),
                        NodeKind::Envelope {
                            content: vec![Arc::new(image)],
                            kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 15.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
                            fidelity: 10.0,
                            editing: false,
                            options: EnvelopeOptions {
                                preserve_shape: if masked {
                                    vectorcraft_doc::live::PreserveShape::Transparency
                                } else {
                                    vectorcraft_doc::live::PreserveShape::ClippingMask
                                },
                                ..EnvelopeOptions::NEW
                            },
                            frame: Box::new(Affine::IDENTITY),
                        },
                    )
                };
                let mut art = envelope(&mut d, image);
                if nested {
                    art = envelope(&mut d, art);
                }
                Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(Arc::new(art));
                let report = export_with_report(&d, &opts(json!({}))).unwrap();
                let (draws, _) = drawn_rasters(&report.bytes);
                assert!(!draws.is_empty());
                assert_eq!(draws.iter().any(|draw| draw.spot.is_some()), blend == BlendMode::Normal, "{blend:?}, nested={nested}, masked={masked}");
                assert_eq!(report.warnings.iter().any(|w| w.contains("blend mode is not Normal")), blend != BlendMode::Normal);
                // A sibling after the envelope must still retain its plates.
                let sibling = native_separated_doc().layers[0].children().unwrap()[0].clone();
                Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(sibling);
                let report = export_with_report(&d, &opts(json!({}))).unwrap();
                let (draws, _) = drawn_rasters(&report.bytes);
                assert!(draws.iter().any(|draw| draw.spot.is_some()));
            }
        }
    }
}

#[test]
fn native_separated_export_reports_only_page_progress_and_still_cancels() {
    use std::{cell::RefCell, rc::Rc};
    use vectorcraft_doc::cancel::{self, CancelToken, ProgressSink};
    let mut d = native_separated_doc();
    let mut second = d.artboards[0].clone();
    second.id += 1;
    d.artboards.push(second);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let sink: ProgressSink = {
        let seen = seen.clone();
        Rc::new(move |done, total, _| seen.borrow_mut().push((done, total)))
    };
    let report = cancel::scope(&CancelToken::new(), Some(sink), || export_with_report(&d, &opts(json!({})))).unwrap();
    assert_eq!(*seen.borrow(), [(1, 2), (2, 2)]);
    assert_eq!(Pdf::new(Arc::new(report.bytes)).unwrap().pages().len(), 2);
    let token = CancelToken::new();
    let stop = token.clone();
    let sink: ProgressSink = Rc::new(move |_, _, _| stop.cancel());
    let result = cancel::scope(&token, Some(sink), || export_with_report(&d, &opts(json!({}))));
    assert!(matches!(result, Err(PdfError::Cancelled)));
    assert_eq!(Pdf::new(Arc::new(export(&d, &opts(json!({}))).unwrap())).unwrap().pages().len(), 2);
}

#[test]
fn raster_walker_resets_explicit_soft_masks_and_inherits_only_missing_keys() {
    let resources = b"<< /XObject << /Im 5 0 R >> /ExtGState << /Lum << /SMask << /S /Luminosity /G 6 0 R >> >> /None << /SMask /None >> /Alpha << /SMask << /S /Alpha /G 6 0 R >> >> /HalfAlpha << /SMask << /S /Alpha /G 7 0 R >> >> /UnknownAlpha << /SMask << /S /Alpha /G 8 0 R >> >> /Keep << /ca 1 >> >> >>";
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        [b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources ".as_slice(), resources, b" >>"].concat(),
        stream("", b"/Lum gs /Im Do /Keep gs /Im Do q /None gs /Im Do Q /Im Do /Alpha gs /Im Do /HalfAlpha gs /Im Do /UnknownAlpha gs /Im Do"),
        stream("/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", &[0]),
        stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << >>", b"1 g 0 0 100 100 re f"),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /ExtGState << /Half << /ca 0.5 >> >> >>",
            b"/Half gs 1 g 0 0 100 100 re f",
        ),
        stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << /Im 5 0 R >> >>", b"/Im Do"),
    ];
    let (draws, masks) = drawn_rasters(&pdf_of(&objects));
    assert_eq!(masks, 4);
    assert_eq!(draws.len(), 7);
    assert!(draws[0].mask.is_some());
    assert_eq!(draws[1].mask, draws[0].mask);
    assert_eq!(draws[2].mask, None);
    assert_eq!(draws[3].mask, draws[0].mask);
    assert!(matches!(draws[0].mask, Some((_, _, MaskKind::Luminosity))));
    assert!(matches!(draws[4].mask, Some((_, _, MaskKind::Alpha { opaque_page: true }))));
    assert!(matches!(draws[5].mask, Some((_, _, MaskKind::Alpha { opaque_page: false }))));
    assert!(matches!(draws[6].mask, Some((_, _, MaskKind::Alpha { opaque_page: false }))));
}

fn mask_native_separated(d: &mut Document, id: vectorcraft_doc::NodeId) {
    d.images.insert("mask".into(), ImageBlob::png(png(image::GrayImage::from_raw(4, 1, GRID_ALPHA.to_vec()).unwrap())));
    let NodeKind::Image(im) = &d.node(id).unwrap().kind else { panic!("image") };
    let mut mask_image = (**im).clone();
    mask_image.key = "mask".into();
    let mask_node = Node::new(d.alloc_id(), NodeKind::Image(Box::new(mask_image)));
    d.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask_node, true)));
}

#[test]
fn a_native_separated_image_exports_its_independent_ink_samples() {
    let mut d = native_separated_doc();
    let id = d.layers[0].children().unwrap()[0].id;
    // Draw the separated raster over process and spot backdrops, with and without an outer mask.
    let spot = Paint::Solid { color: Color::cmyk(0.0, 1.0, 1.0, 0.0), swatch: Some("SpotRed".into()), tint: 1.0 };
    for (index, (y, paint)) in [(0.0, Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))), (5.0, spot)].into_iter().enumerate() {
        let backdrop = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, y, 40.0, y + 5.0)), Appearance::basic(paint, Paint::None, 0.0));
        d.insert(Some(d.layers[0].id), index, backdrop).unwrap();
    }
    for masked in [false, true] {
        if masked {
            mask_native_separated(&mut d, id);
            let mut extras = d.node_mut(id).unwrap().extras_mut();
            let mask = extras.mask.as_mut().unwrap();
            let NodeKind::Image(im) = &mut Arc::make_mut(&mut mask.art).kind else { panic!("image mask") };
            im.xf = Affine::translate((1.0, 0.0)) * im.xf;
        }
        let out = export_with_report(&d, &opts(json!({}))).unwrap();
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        let (draws, masks) = drawn_rasters(&out.bytes);
        let [base, spot] = draws.as_slice() else { panic!("expected an ordered process/spot pair: {draws:?}") };
        assert_eq!(base.space, "DeviceCMYK");
        assert_eq!(base.samples, [0, 0, 0, 0, 0, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 255]);
        assert_eq!((spot.space.as_str(), spot.spot.as_deref()), ("DeviceN", Some("SpotRed")));
        assert_eq!(spot.samples, [0, 0, 255, 255]);
        assert!(base.alpha.is_none() && spot.alpha.is_none(), "opaque base and ink amounts independent of opacity");
        assert!(!base.interpolated && !spot.interpolated, "native ink samples must stay aligned");
        assert!(!base.overprint && spot.overprint && spot.depth > base.depth, "only the spot draws through an overprint form");
        assert!(!base.multiply && spot.multiply, "spot alternates should combine with the process base");
        assert_eq!(masks, usize::from(masked));
        if masked {
            let Some((1, mask_depth, MaskKind::Luminosity)) = base.mask else { panic!("process base should be under the outer mask") };
            assert!(mask_depth < base.depth && spot.mask == base.mask, "one masked form contains both draws");
        } else {
            assert_eq!((base.mask, spot.mask), (None, None));
        }
    }
}

#[test]
fn native_separated_spots_use_the_composite_in_pdf_formats_that_restrict_spot_blending() {
    for settings in [
        json!({"compatibility": "1.3"}),
        json!({"standard": "pdfX1a", "compatibility": "1.3"}),
        json!({"standard": "pdfX3", "compatibility": "1.3"}),
        json!({"standard": "pdfA2b", "compatibility": "1.7"}),
    ] {
        let report = export_with_report(&native_separated_doc(), &opts(settings.clone())).unwrap_or_else(|e| panic!("{settings}: {e}"));
        assert!(report.warnings.iter().any(|w| w.contains("preserve compatibility with this PDF format")), "{settings}: {:?}", report.warnings);
        let (draws, masks) = drawn_rasters(&report.bytes);
        assert_eq!(masks, 0, "{settings}");
        let [image] = draws.as_slice() else { panic!("{settings}: expected one composite image: {draws:?}") };
        assert!(image.spot.is_none() && !image.multiply && !image.overprint, "{settings}: {image:?}");
    }
}

/// A source-grid mask weights ink samples before reduction, including shared warp resources.
#[test]
fn native_separated_downsampling_weights_grid_masks_before_averaging_inks() {
    for distorted in [false, true] {
        for case in ["masked reduced", "masked full", "unmasked reduced", "disabled mask", "masked blend"] {
            let mut d = native_separated_doc();
            let id = d.layers[0].children().unwrap()[0].id;
            let n = d.node_mut(id).unwrap();
            let NodeKind::Image(im) = &mut n.kind else { panic!("image fixture") };
            im.xf = Affine::scale(3.6);
            if distorted {
                n.set_image_corners([(0.0, 0.0), (14.4, 0.0), (13.6, 3.6), (0.8, 3.6)].map(|(x, y)| Point::new(x, y))).unwrap();
            }
            if case != "unmasked reduced" {
                let mut art = d.node(id).unwrap().clone();
                art.id = d.alloc_id();
                let NodeKind::Image(im) = &mut art.kind else { panic!("image mask") };
                im.key = "mask".into();
                d.images.insert("mask".into(), ImageBlob::png(png(image::GrayImage::from_raw(4, 1, vec![254, 0, 254, 0]).unwrap())));
                let mut mask = vectorcraft_doc::OpacityMask::new(art, true);
                mask.disabled = case == "disabled mask";
                d.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(mask));
            }
            if case == "masked blend" {
                d.node_mut(id).unwrap().blend = BlendMode::Multiply;
            }
            let compression = if case == "masked full" {
                json!({})
            } else {
                json!({"color": {"downsample": "average", "ppi": 10.0, "abovePpi": 15.0, "compression": "zip"}})
            };
            let out = export_with_report(&d, &opts(json!({"compression": compression}))).unwrap();
            let (draws, _) = drawn_rasters(&out.bytes);
            assert!(!draws.is_empty(), "{case}, distorted={distorted}");
            if case == "masked full" {
                assert!(out.warnings.iter().any(|w| w.contains("image-level soft mask")), "{:?}", out.warnings);
                for draw in &draws {
                    assert_eq!(draw.spot, None);
                    assert_eq!(draw.space, "DeviceCMYK");
                    assert_eq!(draw.samples.len(), 16);
                    assert_eq!(draw.alpha.as_deref(), Some([254, 0, 254, 0].as_slice()));
                }
            } else if matches!(case, "masked reduced" | "masked blend") {
                let warning = if case == "masked blend" { "blend mode is not Normal" } else { "alpha-weighted composite" };
                assert!(out.warnings.iter().any(|w| w.contains(warning)), "{case}: {:?}", out.warnings);
                for draw in &draws {
                    assert_eq!(draw.spot, None);
                    assert_eq!(draw.space, "DeviceCMYK");
                    assert!(!draw.overprint);
                    assert_eq!(draw.multiply, case == "masked blend");
                    assert_eq!(draw.samples.len(), 8);
                    assert!(draw.samples.as_chunks::<4>().0.iter().all(|p| p[3] == 0), "hidden black must not contribute: {draw:?}");
                    assert_eq!(draw.alpha.as_deref(), Some([127, 127].as_slice()));
                }
            } else {
                assert!(draws.iter().any(|draw| draw.spot.as_deref() == Some("SpotRed")), "{case}: {draws:?}");
                assert!(!out.warnings.iter().any(|w| w.contains("alpha-weighted composite")));
            }
        }
    }
}

#[test]
fn native_separated_downsampling_keeps_plates_under_non_grid_masks() {
    for distorted in [false, true] {
        for case in [
            "path",
            "group",
            "transform",
            "width",
            "height",
            "invert",
            "opacity",
            "blend",
            "nested",
            "effect",
            "corners",
            "RGB",
            "CMYK",
            "raster width",
            "raster height",
            "unreadable",
        ] {
            let mut d = native_separated_doc();
            let id = d.layers[0].children().unwrap()[0].id;
            let n = d.node_mut(id).unwrap();
            let NodeKind::Image(im) = &mut n.kind else { panic!("image fixture") };
            im.xf = Affine::scale(3.6);
            if distorted {
                n.set_image_corners([(0.0, 0.0), (14.4, 0.0), (13.6, 3.6), (0.8, 3.6)].map(|(x, y)| Point::new(x, y))).unwrap();
            }
            mask_native_separated(&mut d, id);
            // Copy the corners too, so each case isolates one eligibility condition.
            let corners = d.node(id).unwrap().image_quad();
            let mut extras = d.node_mut(id).unwrap().extras_mut();
            let mask = extras.mask.as_mut().unwrap();
            let art = Arc::make_mut(&mut mask.art);
            if let Some(q) = corners {
                art.set_image_corners(q).unwrap();
            }
            match case {
                "path" | "group" => {
                    let path = Node::path(
                        art.id,
                        shapes::rectangle(Rect::new(0.0, 0.0, 14.4, 3.6)),
                        Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0),
                    );
                    *art = if case == "path" { path } else { Node::group(art.id, vec![Arc::new(path)]) };
                }
                "RGB" | "CMYK" | "raster width" | "raster height" | "unreadable" => {}
                "invert" => mask.invert = true,
                "opacity" => art.opacity = 0.5,
                "blend" => art.blend = BlendMode::Multiply,
                "nested" => art.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art.clone(), true))),
                "effect" => art.appearance.effects.push(vectorcraft_doc::Effect {
                    id: "distort.transform".into(),
                    params: json!({"moveH": 1.0}),
                    visible: true,
                }),
                "corners" => {
                    art.set_image_corners([(0.0, 0.0), (14.4, 0.0), (12.0, 3.6), (0.8, 3.6)].map(|(x, y)| Point::new(x, y))).unwrap();
                }
                _ => {
                    let NodeKind::Image(im) = &mut art.kind else { panic!("mask fixture") };
                    match case {
                        "transform" => im.xf *= Affine::translate((1.0, 0.0)),
                        "width" => im.width += 1,
                        "height" => im.height += 1,
                        _ => panic!("unknown mask case: {case}"),
                    }
                }
            }
            drop(extras);
            // Object geometry still matches; these pixels cannot supply source-grid alpha.
            let replacement = match case {
                "RGB" => Some(ImageBlob::png(png(image::RgbImage::from_pixel(4, 1, image::Rgb([255, 0, 0]))))),
                "CMYK" => Some(ImageBlob::new("image/jpeg", cmyk_jpeg(&flat([0, 255, 255, 0], 4), 4, 1))),
                "raster width" => Some(ImageBlob::png(png(image::GrayImage::from_pixel(3, 1, image::Luma([128]))))),
                "raster height" => Some(ImageBlob::png(png(image::GrayImage::from_pixel(4, 2, image::Luma([128]))))),
                "unreadable" => Some(ImageBlob::new("image/png", b"unreadable mask".to_vec())),
                _ => None,
            };
            if let Some(blob) = replacement {
                d.images.insert("mask".into(), blob);
            }
            let out = export_with_report(
                &d,
                &opts(json!({"compression": {"color": {"downsample": "average", "ppi": 10.0, "abovePpi": 15.0, "compression": "zip"}}})),
            )
            .unwrap();
            let (draws, _) = drawn_rasters(&out.bytes);
            if case == "unreadable" {
                // An undecodable outer mask omits its art; preparation is checked separately.
                assert!(draws.is_empty(), "{case}, distorted={distorted}: {draws:?}");
                assert!(out.warnings.iter().any(|w| w.contains("couldn't be decoded")), "{:?}", out.warnings);
            } else {
                assert!(draws.iter().any(|draw| draw.spot.as_deref() == Some("SpotRed")), "{case}, distorted={distorted}: {draws:?}");
            }
            assert!(
                draws.iter().filter(|draw| draw.spot.is_some()).all(|draw| draw.overprint && draw.mask.is_some()),
                "{case}, distorted={distorted}: {draws:?}"
            );
            assert!(!out.warnings.iter().any(|w| w.contains("alpha-weighted composite")), "{case}, distorted={distorted}: {:?}", out.warnings);
        }
    }
}

/// Composite fallbacks keep same-grid alpha directly on each drawn CMYK image (#2159).
#[test]
fn native_separated_composite_fallback_keeps_its_grid_mask_on_the_drawn_image() {
    for (case, warning, space) in [
        ("RGB", "cannot retain their ink amounts", "DeviceCMYK"),
        ("convert RGB", "cannot retain their ink amounts", "DeviceRGB"),
        ("convert CMYK", "cannot retain their ink amounts", "DeviceCMYK"),
        ("blend", "blend mode is not Normal", "DeviceCMYK"),
        ("warp blend", "blend mode is not Normal", "DeviceCMYK"),
        ("bad plates", "image-level soft mask", "DeviceCMYK"),
        ("unparseable plates", "image-level soft mask", "DeviceCMYK"),
    ] {
        let mut d = native_separated_doc();
        let id = d.layers[0].children().unwrap()[0].id;
        mask_native_separated(&mut d, id);
        let settings = match case {
            "RGB" => {
                d.color_mode = ColorMode::Rgb;
                json!({})
            }
            "convert RGB" => json!({"output": {"conversion": "destination", "destination": SRGB, "profiles": "none"}}),
            "convert CMYK" => {
                d.color_profiles.cmyk = Some(DEVICE_CMYK.into());
                json!({"output": {"conversion": "destination", "destination": GENERIC_CMYK, "profiles": "none"}})
            }
            "blend" | "warp blend" => {
                let n = d.node_mut(id).unwrap();
                n.blend = BlendMode::Multiply;
                if case == "warp blend" {
                    let q = [(0.0, 0.0), (40.0, 0.0), (34.0, 10.0), (4.0, 10.0)].map(|(x, y)| Point::new(x, y));
                    n.set_image_corners(q).unwrap();
                    Arc::make_mut(&mut n.extras_mut().mask.as_mut().unwrap().art).set_image_corners(q).unwrap();
                }
                json!({})
            }
            "bad plates" | "unparseable plates" => {
                let mut blob = d.images["img"].clone();
                // An out-of-range spot equivalent leaves the TIFF composite and plate marker
                // readable, but prevents the native planes from being prepared.
                let bytes = Arc::make_mut(&mut blob.bytes);
                let marker = b"VectorCraft plate 0 1 1 0 ";
                let start = bytes.windows(marker.len()).position(|s| s == marker).unwrap();
                bytes[start + b"VectorCraft plate 0 ".len()] = if case == "bad plates" { b'2' } else { b'x' };
                assert!(blob.is_separated() && blob.separated().is_none() && blob.cmyk().is_some());
                d.images.insert("img".into(), blob);
                json!({})
            }
            _ => panic!("unknown fixture {case}"),
        };
        let out = export_with_report(&d, &opts(settings)).unwrap();
        assert!(out.warnings.iter().any(|w| w.contains(warning)), "{case}: {:?}", out.warnings);
        let (draws, masks) = drawn_rasters(&out.bytes);
        if case == "warp blend" {
            assert!(draws.len() > 1, "the warp has multiple draws: {draws:?}");
        } else {
            assert_eq!(draws.len(), 1, "{case}: {draws:?}");
        }
        for composite in draws {
            assert_eq!(composite.space, space, "{case}");
            assert_eq!(composite.alpha.as_deref(), Some(GRID_ALPHA.as_slice()), "{case}");
            assert_eq!(composite.multiply, matches!(case, "blend" | "warp blend"), "{case}");
            assert!(!composite.overprint, "{case}");
            if matches!(case, "blend" | "warp blend") {
                assert!(composite.under_opaque_page_mask, "{case}: the page wrapper must cover the page at full opacity");
            } else {
                assert_eq!(composite.mask, None, "{case}: no outer mask");
            }
        }
        if case == "warp blend" {
            assert!(masks > 1, "translucent warp pieces also use seam masks");
        } else {
            assert_eq!(masks, usize::from(case == "blend"), "{case}: only the pass-through page wrapper adds a mask");
        }
        if matches!(case, "bad plates" | "unparseable plates") {
            d.node_mut(id).unwrap().extras_mut().mask = None;
            let unmasked = export_with_report(&d, &opts(json!({}))).unwrap();
            assert!(unmasked.warnings.iter().any(|w| w.contains("plates could not be read")), "{case}: {:?}", unmasked.warnings);
        }
    }
}

/// One-colorant images retain the native model's 64 planes without hitting the backend's
/// 32-colorant-per-image ceiling or silently converting higher-numbered spot plates.
#[test]
fn a_native_separated_image_exports_all_sixty_four_spot_planes() {
    use vectorcraft_doc::separated::{InkPlate, Separated};
    let plates: Vec<_> = (0..64u8).map(|i| InkPlate { name: format!("Ink{i:02}"), cmyk: [0.0, 1.0, 1.0, 0.0], data: vec![i, 255 - i] }).collect();
    let s = Separated::new(2, 1, plates).unwrap();
    let mut d = image_doc(ImageBlob::separated_tiff(&s, None, &[]).unwrap(), 2, 1);
    for p in &s.plates {
        d.swatches.push(Swatch { name: p.name.clone(), paint: Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)), global: true, spot: true });
    }
    let out = export_with_report(&d, &opts(json!({}))).unwrap();
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let (draws, masks) = drawn_rasters(&out.bytes);
    let [base, spots @ ..] = draws.as_slice() else { panic!("expected the process base and 64 spots") };
    assert_eq!(base.space, "DeviceCMYK");
    assert!(!base.overprint && base.alpha.is_none());
    assert_eq!(masks, 0);
    assert_eq!(spots.len(), 64);
    let mut found: Vec<_> = spots
        .iter()
        .map(|image| {
            assert!(image.overprint && image.depth > base.depth && image.alpha.is_none(), "{image:?}");
            (image.spot.clone().unwrap(), image.samples.clone())
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(found, s.plates.iter().map(|p| (p.name.clone(), p.data.clone())).collect::<Vec<_>>());
    d.color_mode = ColorMode::Rgb;
    let out = export_with_report(&d, &opts(json!({}))).unwrap();
    let (draws, masks) = drawn_rasters(&out.bytes);
    let [composite] = draws.as_slice() else { panic!("expected one composite draw: {draws:?}") };
    assert_eq!((composite.space.as_str(), composite.overprint, masks), ("DeviceCMYK", false, 0));
    assert!(out.warnings.iter().any(|w| w.contains("cannot retain their ink amounts")), "{:?}", out.warnings);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MaskKind {
    Luminosity,
    Alpha { opaque_page: bool },
}

#[derive(Debug)]
struct DrawnRaster {
    space: String,
    spot: Option<String>,
    samples: Vec<u8>,
    alpha: Option<Vec<u8>>,
    interpolated: bool,
    overprint: bool,
    multiply: bool,
    mask: Option<(usize, usize, MaskKind)>,
    under_opaque_page_mask: bool,
    under_isolated_blend: bool,
    depth: usize,
}

/// Recognize a single opaque rectangle covering the page. Unsupported mask art is not
/// accepted as the constant alpha mask used for pass-through page blending.
fn opaque_page_mask(source: &Stream<'_>, parent: &Resources<'_>, page: Rect) -> bool {
    let Ok(data) = source.decoded() else { return false };
    let dict = source.dict();
    let Some(bounds) = dict.get::<craft::pdf::syntax::object::Rect>(b"BBox") else { return false };
    if dict.contains_key(b"Matrix") || bounds.x0 > page.x0 || bounds.y0 > page.y0 || bounds.x1 < page.x1 || bounds.y1 < page.y1 {
        return false;
    }
    let resources = Resources::for_form(dict.get::<Dict<'_>>(b"Resources"), parent.clone());
    let mut xf = Affine::IDENTITY;
    let mut opacity = 1.0f32;
    let mut saved = Vec::new();
    let mut points = Vec::new();
    let (mut closed, mut filled) = (false, false);
    let mut ops = TypedIter::new(&data);
    while let Some(op) = ops.next() {
        match op {
            TypedInstruction::SaveState(_) => saved.push((xf, opacity)),
            TypedInstruction::RestoreState(_) => {
                let Some(state) = saved.pop() else { return false };
                (xf, opacity) = state;
            }
            TypedInstruction::Transform(m) => xf *= Affine::new([m.0, m.1, m.2, m.3, m.4, m.5].map(|n| f64::from(n.as_f32()))),
            TypedInstruction::SetGraphicsState(gs) => {
                let Some(state) = resources.get_ext_g_state(gs.0) else { return false };
                if state.contains_key(b"SMask") {
                    return false;
                }
                opacity = state.get::<f32>(b"ca").unwrap_or(opacity);
            }
            TypedInstruction::MoveTo(p) if points.is_empty() => points.push(xf * Point::new(f64::from(p.0.as_f32()), f64::from(p.1.as_f32()))),
            TypedInstruction::LineTo(p) => points.push(xf * Point::new(f64::from(p.0.as_f32()), f64::from(p.1.as_f32()))),
            TypedInstruction::RectPath(r) if points.is_empty() => {
                let [x, y, w, h] = [r.0, r.1, r.2, r.3].map(|n| f64::from(n.as_f32()));
                points.extend([(x, y), (x + w, y), (x + w, y + h), (x, y + h)].map(|(x, y)| xf * Point::new(x, y)));
                closed = true;
            }
            TypedInstruction::ClosePath(_) => closed = true,
            TypedInstruction::FillPathNonZero(_) => {
                if filled || !closed || points.len() != 4 || (opacity - 1.0).abs() > 1e-6 {
                    return false;
                }
                let bounds = points.iter().fold(Rect::new(f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY), |r, p| {
                    Rect::new(r.x0.min(p.x), r.y0.min(p.y), r.x1.max(p.x), r.y1.max(p.y))
                });
                let corners = [(bounds.x0, bounds.y0), (bounds.x1, bounds.y0), (bounds.x1, bounds.y1), (bounds.x0, bounds.y1)];
                if !corners.iter().all(|&(x, y)| points.iter().any(|p| p.distance_squared(Point::new(x, y)) < 1e-6))
                    || !points.iter().zip(points.iter().cycle().skip(1)).take(4).all(|(a, b)| (a.x - b.x).abs() < 1e-6 || (a.y - b.y).abs() < 1e-6)
                    || bounds.x0 > page.x0
                    || bounds.y0 > page.y0
                    || bounds.x1 < page.x1
                    || bounds.y1 < page.y1
                {
                    return false;
                }
                filled = true;
            }
            TypedInstruction::NonStrokeColorDeviceRgb(_) | TypedInstruction::NonStrokeColorDeviceGray(_) => {}
            _ => return false,
        }
    }
    filled && saved.is_empty()
}

/// Follow the page's draws through forms and their active states. Mask source streams are
/// intentionally outside this walk: their images supply opacity to the enclosing draw.
fn drawn_rasters(bytes: &[u8]) -> (Vec<DrawnRaster>, usize) {
    #[derive(Clone, Copy, Default)]
    struct State {
        op: bool,
        stroke_op: bool,
        multiply: bool,
        mask: Option<(usize, usize, MaskKind)>,
        under_opaque_page_mask: bool,
        under_isolated_blend: bool,
        page: Rect,
    }
    impl State {
        fn under_opaque_page_mask(self) -> bool {
            self.under_opaque_page_mask || matches!(self.mask, Some((_, _, MaskKind::Alpha { opaque_page: true })))
        }
    }
    fn walk(mut ops: TypedIter<'_>, resources: &Resources<'_>, mut state: State, depth: usize, draws: &mut Vec<DrawnRaster>, masks: &mut usize) {
        assert!(depth < 32);
        let mut saved = Vec::new();
        while let Some(op) = ops.next() {
            match op {
                TypedInstruction::SaveState(_) => saved.push(state),
                TypedInstruction::RestoreState(_) => state = saved.pop().unwrap(),
                TypedInstruction::SetGraphicsState(gs) => {
                    let dict = resources.get_ext_g_state(gs.0).unwrap();
                    let stroke = dict.get::<bool>(b"OP");
                    let fill = dict.get::<bool>(b"op");
                    if stroke == Some(true) || fill == Some(true) {
                        assert_eq!((stroke, fill), (Some(true), Some(true)));
                    }
                    state.stroke_op = stroke.unwrap_or(state.stroke_op);
                    state.op = fill.or(stroke).unwrap_or(state.op);
                    if let Some(blend) = dict.get::<Name<'_>>(b"BM") {
                        state.multiply = blend.as_ref() == b"Multiply";
                    }
                    if dict.contains_key(b"SMask") {
                        state.mask = None;
                    }
                    if let Some(mask) = dict.get::<Dict<'_>>(b"SMask")
                        && let Some(kind) = mask.get::<Name<'_>>(b"S")
                    {
                        *masks += 1;
                        let source = mask.get::<Stream<'_>>(b"G").expect("a mask source form");
                        let kind = match kind.as_ref() {
                            b"Luminosity" => MaskKind::Luminosity,
                            b"Alpha" => MaskKind::Alpha { opaque_page: opaque_page_mask(&source, resources, state.page) },
                            other => panic!("unknown mask subtype: {other:?}"),
                        };
                        state.mask = Some((*masks, depth, kind));
                    }
                }
                TypedInstruction::XObject(op) => {
                    let stream = resources.get_x_object(op.0).unwrap();
                    let dict = stream.dict();
                    let subtype = dict.get::<Name<'_>>(b"Subtype").unwrap();
                    if subtype.as_ref() == b"Form" {
                        let local = Resources::for_form(dict.get::<Dict<'_>>(b"Resources"), resources.clone());
                        let content = stream.decoded().unwrap();
                        let isolated_blend =
                            state.multiply && dict.get::<Dict<'_>>(b"Group").is_some_and(|group| group.get::<bool>(b"I") == Some(true));
                        let form_state = State {
                            under_opaque_page_mask: state.under_opaque_page_mask(),
                            under_isolated_blend: state.under_isolated_blend || isolated_blend,
                            ..state
                        };
                        walk(TypedIter::new(&content), &local, form_state, depth + 1, draws, masks);
                    } else if subtype.as_ref() == b"Image" {
                        let (space, spot) = if let Some(space) = dict.get::<Name<'_>>(b"ColorSpace") {
                            (space.as_str().to_owned(), None)
                        } else {
                            let array = dict.get::<Array<'_>>(b"ColorSpace").unwrap();
                            let mut items = array.flex_iter();
                            let space = items.next::<Name<'_>>().unwrap().as_str().to_owned();
                            let spot = (space == "DeviceN").then(|| {
                                let names = items.next::<Array<'_>>().unwrap();
                                let name = names.iter::<Name<'_>>().map(|n| n.as_str().to_owned()).collect::<Vec<_>>();
                                let [name] = name.as_slice() else { panic!("expected a one-colorant image: {name:?}") };
                                name.clone()
                            });
                            (space, spot)
                        };
                        assert_eq!(state.op, state.stroke_op, "paired overprint state for these draws");
                        let alpha = dict.get::<Stream<'_>>(b"SMask").map(|mask| mask.decoded().unwrap().into_owned());
                        draws.push(DrawnRaster {
                            space,
                            spot,
                            samples: stream.decoded().unwrap().into_owned(),
                            alpha,
                            interpolated: dict.get::<bool>(b"Interpolate").unwrap_or(false),
                            overprint: state.op,
                            multiply: state.multiply,
                            mask: state.mask,
                            under_opaque_page_mask: state.under_opaque_page_mask(),
                            under_isolated_blend: state.under_isolated_blend,
                            depth,
                        });
                    }
                }
                _ => {}
            }
        }
    }
    let pdf = Pdf::new(Arc::new(bytes.to_vec())).unwrap();
    let page = &pdf.pages()[0];
    let mut draws = Vec::new();
    let mut masks = 0;
    let area = page.media_box();
    let state = State { page: Rect::new(area.x0, area.y0, area.x1, area.y1), ..Default::default() };
    walk(page.typed_operations(), page.resources(), state, 0, &mut draws, &mut masks);
    (draws, masks)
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
    let (tiff, _) = vectorcraft_doc::cmyk::turned_cmyk(&jpg, image::metadata::Orientation::NoTransforms, None).unwrap();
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
/// standard.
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
    let file = Pdf::new(Arc::new(out.bytes.clone())).unwrap();
    let smasks = file
        .objects()
        .into_iter()
        .filter_map(|o| match o {
            Object::Stream(s) if s.dict().get::<Name<'_>>(b"ColorSpace").is_some_and(|n| n.as_ref() == b"DeviceCMYK") => Some(s),
            _ => None,
        })
        .map(|s| s.dict().get::<Stream<'_>>(b"SMask").map(|m| m.decoded().unwrap().into_owned()))
        .collect();
    (out.bytes, smasks)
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

/// A stop in another model, or linked to a spot swatch, keeps the RGB image.
#[test]
fn gradients_with_a_stop_that_is_not_process_cmyk_stay_rgb_images() {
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
    // A stop of a spot swatch whose color is CMYK: a dithered fill is an RGB image with a warning.
    let gold = Color::cmyk(0.0, 0.2, 0.8, 0.1);
    let mut stop = GradientStop::new(1.0, gold);
    stop.swatch = Some("Gold".into());
    let mut d = gradient_doc(ColorMode::Cmyk, drawn_as_pixels(GradientKind::Linear, vec![cyan(), stop.clone()], true));
    d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(gold), global: true, spot: true });
    let out = export_with_report(&d, &opts(json!({}))).unwrap();
    let w = written(&out.bytes);
    assert_eq!(w.len(), 1, "{w:?}");
    assert_eq!(w[0].space, "DeviceRGB");
    assert!(out.warnings.iter().any(|m| m.contains("written in process colors")), "{:?}", out.warnings);
    // A stop of a global process swatch is written as its CMYK color.
    let mut d = gradient_doc(ColorMode::Cmyk, drawn_as_pixels(GradientKind::Linear, vec![cyan(), stop], true));
    d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(gold), global: true, spot: false });
    let w = written(&export_with_report(&d, &opts(json!({}))).unwrap().bytes);
    assert_eq!(w[0].space, "DeviceCMYK", "{w:?}");
}

/// A stop linked to a spot swatch that prints no ink (it colors only clear stretches, sits out of
/// order where it colors nothing, or has a tint of 0 and no process plates) leaves a dithered
/// gradient of CMYK stops a CMYK image without the spot warning; a drawn stop with process plates
/// at a tint of 0 still prints, so its gradient stays an RGB image with the warning.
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
        let space = if prints { "DeviceRGB" } else { "DeviceCMYK" };
        assert!(w.iter().any(|i| i.space == space), "{name}: {w:?}");
        assert!(!w.iter().any(|i| i.space == if prints { "DeviceCMYK" } else { "DeviceRGB" }), "{name}: {w:?}");
        assert_eq!(warned, prints, "{name}: {:?}", out.warnings);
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
