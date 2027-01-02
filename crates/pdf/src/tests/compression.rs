//! Image compression and downsampling: images above the threshold resolution are resampled to the
//! target, compressed with JPEG or ZIP as their kind (colour, greyscale, monochrome) asks, and the
//! codecs the writer lacks are written as ZIP with a warning. In files before PDF 1.5, 16-bit
//! images are written at 8 bits.

use std::io::Cursor;

use craft::pdf::syntax::object::{Array, Name, Object, Stream};
use craft_geom::{Affine, Point};
use image::{DynamicImage, ImageFormat};
use serde_json::{Value, json};
use vectorcraft_doc::{Document, ImageBlob, ImageObject, Node, NodeKind};

use crate::*;

fn encoded(img: DynamicImage, format: ImageFormat) -> Vec<u8> {
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), format).unwrap();
    out
}

/// A 600 × 600 colour photo-like image.
fn colour() -> DynamicImage {
    image::RgbImage::from_fn(600, 600, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, ((x * y) % 251) as u8])).into()
}

/// A document with image `bytes` (600 × 600 pixels) placed one inch wide: 600 ppi.
fn doc(bytes: Vec<u8>, mime: &str) -> Document {
    let mut d = Document::new(100.0, 100.0);
    place_image(&mut d, "img", ImageBlob::new(mime, bytes), (600, 600));
    d
}

fn place_image(d: &mut Document, key: &str, blob: ImageBlob, (width, height): (u32, u32)) {
    d.images.insert(key.into(), blob);
    let xf = Affine::scale(72.0 / f64::from(width));
    let n = Node::new(
        d.alloc_id(),
        NodeKind::Image(Box::new(ImageObject { key: key.into(), width, height, xf, link: None, placement: Default::default(), pixels: None })),
    );
    let l = d.layers[0].id;
    let index = d.layers[0].children().unwrap().len();
    d.insert(Some(l), index, n).unwrap();
}

/// The PDF of `d` with Compression options `compression` (content streams left readable) and its
/// warnings.
fn pdf(d: &Document, compression: Value) -> (String, Vec<String>) {
    let mut settings: PdfSettings = serde_json::from_value(json!({ "compression": compression })).unwrap();
    settings.compression.compress_text = false;
    let r = export_with_report(d, &PdfOptions { settings, ..Default::default() }).unwrap();
    (String::from_utf8_lossy(&r.bytes).into_owned(), r.warnings)
}

#[test]
fn images_above_the_threshold_are_resampled_to_the_target_resolution() {
    let d = doc(encoded(colour(), ImageFormat::Png), "image/png");
    for method in ["average", "subsample", "bicubic"] {
        let (text, warnings) = pdf(&d, json!({"color": {"downsample": method, "ppi": 150, "abovePpi": 225}}));
        assert!(text.contains("/Width 150") && text.contains("/Height 150"), "{method}");
        assert!(warnings.is_empty(), "{warnings:?}");
    }
    // Below the threshold, or without downsampling, the image keeps its pixels.
    for c in [json!({"color": {"downsample": "bicubic", "ppi": 150, "abovePpi": 700}}), json!({})] {
        assert!(pdf(&d, c.clone()).0.contains("/Width 600"), "{c}");
    }
    // Greyscale images take the greyscale settings.
    let grey = doc(encoded(colour().grayscale(), ImageFormat::Png), "image/png");
    let (text, _) = pdf(&grey, json!({"color": {"downsample": "bicubic", "ppi": 150}, "gray": {"downsample": "bicubic", "ppi": 100}}));
    assert!(text.contains("/Width 100") && text.contains("/DeviceGray"), "grey at 100 ppi");
}

#[test]
fn separated_psd_process_and_spot_images_share_the_color_downsampling_grid() {
    use vectorcraft_doc::separated::{InkPlate, Separated};

    let inks = vec![
        InkPlate { name: "Black".into(), cmyk: [0.0, 0.0, 0.0, 1.0], data: vec![64; 600 * 600] },
        InkPlate { name: "Varnish".into(), cmyk: [0.0; 4], data: vec![128; 600 * 600] },
    ];
    let separated = Separated::new(600, 600, inks).unwrap();
    let mut d = doc(vec![], "image/tiff");
    d.images.insert("img".into(), ImageBlob::psd_separated_tiff(&separated, None, None, None).unwrap());
    d.swatches.push(vectorcraft_color::Swatch {
        name: "Varnish".into(),
        paint: vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(0.0, 0.0, 0.0, 0.0)),
        global: true,
        spot: true,
    });

    for (compression, expected) in [
        (json!({}), vec![(600, 600); 2]),
        (
            json!({"color": {"downsample": "average", "ppi": 150, "abovePpi": 225}, "gray": {"downsample": "bicubic", "ppi": 72, "abovePpi": 144}}),
            vec![(150, 150); 2],
        ),
    ] {
        let settings = serde_json::from_value(json!({"compression": compression})).unwrap();
        let r = export_with_report(&d, &PdfOptions { settings, ..Default::default() }).unwrap();
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        assert!(r.bytes.windows(8).any(|w| w == b"/DeviceN"));
        assert_eq!(image_sizes(&r.bytes), expected);
    }
}

/// An image with clear pixels, resampled, keeps the color of its opaque pixels: the clear black
/// beside them does not darken them.
#[test]
fn resampled_images_keep_their_color_beside_clear_pixels() {
    let striped = image::RgbaImage::from_fn(600, 600, |x, _| if x % 2 == 0 { image::Rgba([200, 30, 30, 255]) } else { image::Rgba([0, 0, 0, 0]) });
    let d = doc(encoded(striped.into(), ImageFormat::Png), "image/png");
    for method in ["average", "bicubic"] {
        let mut settings: PdfSettings =
            serde_json::from_value(json!({"compression": {"color": {"downsample": method, "ppi": 150, "abovePpi": 225, "compression": "zip"}}}))
                .unwrap();
        settings.compression.compress_text = false;
        let bytes = export_with_report(&d, &PdfOptions { settings, ..Default::default() }).unwrap().bytes;
        let file = craft::pdf::syntax::Pdf::new(std::sync::Arc::new(bytes)).unwrap();
        let rgb = file
            .objects()
            .into_iter()
            .find_map(|o| match o {
                Object::Stream(s)
                    if s.dict().get::<Name<'_>>(b"Subtype").is_some_and(|n| n.as_ref() == b"Image") && s.dict().contains_key(b"SMask") =>
                {
                    Some(s.decoded().unwrap().into_owned())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("{method}: a color image with a soft mask"));
        assert_eq!(rgb.len(), 150 * 150 * 3, "{method}");
        for p in rgb.as_chunks::<3>().0 {
            assert!(p[0].abs_diff(200) <= 3 && p[1].abs_diff(30) <= 3 && p[2].abs_diff(30) <= 3, "{method}: {p:?}");
        }
    }
}

/// The width and height of each image XObject in `pdf`.
pub(super) fn image_sizes(pdf: &[u8]) -> Vec<(u32, u32)> {
    let file = craft::pdf::syntax::Pdf::new(std::sync::Arc::new(pdf.to_vec())).unwrap();
    file.objects()
        .into_iter()
        .filter_map(|o| match o {
            Object::Stream(s) if s.dict().get::<Name<'_>>(b"Subtype").is_some_and(|n| n.as_ref() == b"Image") => {
                Some((s.dict().get::<u32>(b"Width").unwrap_or(0), s.dict().get::<u32>(b"Height").unwrap_or(0)))
            }
            _ => None,
        })
        .collect()
}

/// A mesh warp that stretches the image across more toward its right side cuts it into pieces
/// placed at different widths. With downsampling on, every piece paints one image, resampled for
/// the widest piece; another placement of the image keeps its own resampling.
#[test]
fn a_warped_image_is_written_once_for_all_its_pieces() {
    let compression = json!({"color": {"downsample": "bicubic", "ppi": 150, "abovePpi": 225}});
    for masked in [false, true] {
        let mut d = doc(encoded(colour(), ImageFormat::Png), "image/png");
        let id = d.layers[0].children().unwrap()[0].id;
        let n = d.node(id).unwrap().clone();
        let NodeKind::Image(im) = &n.kind else { panic!("the image") };
        // 0.5 to 1.5 times as wide from left to right, within the page.
        let stretch = |p: Point| Point::new(p.x * (0.5 + p.x / 144.0), p.y);
        *d.node_mut(id).unwrap() = vectorcraft_doc::live::mesh_warp_image(&n, im, &stretch, 4, false, masked);
        let mut settings: PdfSettings = serde_json::from_value(json!({ "compression": compression })).unwrap();
        settings.compression.compress_text = false;
        let bytes = export_with_report(&d, &PdfOptions { settings: settings.clone(), ..Default::default() }).unwrap().bytes;
        let sizes = image_sizes(&bytes);
        assert_eq!(sizes.len(), 1, "masked {masked}: one image for 32 pieces, not {sizes:?}");
        // One inch high (150 pixels at 150 ppi), and wider than one inch at its widest.
        let (w, h) = sizes[0];
        assert!(h == 150 && w > 150 && w < 600, "masked {masked}: {w} × {h}");
        assert!(String::from_utf8_lossy(&bytes).matches(" Do").count() >= 32, "masked {masked}: every piece paints the image");

        // The image placed again, two inches wide and high, is resampled for that placement.
        let plain = Node::new(d.alloc_id(), NodeKind::Image(Box::new(ImageObject { xf: Affine::scale(144.0 / 600.0), ..(**im).clone() })));
        let l = d.layers[0].id;
        d.insert(Some(l), 1, plain).unwrap();
        let bytes = export_with_report(&d, &PdfOptions { settings, ..Default::default() }).unwrap().bytes;
        let mut sizes = image_sizes(&bytes);
        sizes.sort_unstable();
        assert_eq!(sizes, [(w, h), (300, 300)], "masked {masked}");
    }
}

/// The pieces of a warped image reach far enough past their triangles that a viewer that draws the
/// file at a pixel a point shows no page between them: an opaque image stays opaque, and a half
/// transparent one keeps its alpha but for a little on the pieces' antialiased edges, and does not
/// get darker where the pieces overlap.
#[test]
fn a_warped_images_pieces_are_drawn_without_seams() {
    for masked in [false, true] {
        for (alpha, darkest, lightest) in [(255, 0, 24), (128, 120, 150)] {
            let mut d = Document::new(100.0, 100.0);
            let black = image::RgbaImage::from_pixel(80, 80, image::Rgba([0, 0, 0, alpha]));
            place_image(&mut d, "img", ImageBlob::png(encoded(black.into(), ImageFormat::Png)), (80, 80));
            let mut n = (*d.layers[0].children().unwrap()[0]).clone();
            let NodeKind::Image(im) = &mut n.kind else { panic!("the image") };
            // Cells of 5 pt that meet in the middle of pixels.
            im.xf = Affine::translate((10.5, 10.5));
            let im = im.clone();
            *d.node_mut(n.id).unwrap() = vectorcraft_doc::live::mesh_warp_image(&n, &im, &|p| p, 16, false, masked);
            let back = crate::import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
            let drawn = vectorcraft_testkit::raster::render_artboard(&back);
            let mut off = vec![];
            for y in 12..88 {
                for x in 12..88 {
                    let [r, ..] = drawn.over_white(x, y);
                    if !(darkest..=lightest).contains(&r) && off.len() < 8 {
                        off.push((x, y, r));
                    }
                }
            }
            assert_eq!(off, vec![], "masked {masked}, alpha {alpha}");
        }
    }
}

/// Printed at a tenth of its size, a warped image's pieces still reach half a point past their
/// triangles on the paper.
#[test]
fn a_warped_images_pieces_overlap_as_far_on_a_sheet_printed_smaller() {
    let mut d = Document::new(1000.0, 1000.0);
    let black = image::RgbImage::from_pixel(80, 80, image::Rgb([0, 0, 0]));
    place_image(&mut d, "img", ImageBlob::png(encoded(black.into(), ImageFormat::Png)), (80, 80));
    let mut n = (*d.layers[0].children().unwrap()[0]).clone();
    let NodeKind::Image(im) = &mut n.kind else { panic!("the image") };
    im.xf = Affine::translate((100.0, 100.0)) * Affine::scale(10.0);
    let im = im.clone();
    *d.node_mut(n.id).unwrap() = vectorcraft_doc::live::mesh_warp_image(&n, &im, &|p| p, 16, false, false);
    let settings = serde_json::from_value(json!({"scaling": "custom", "scale": {"width": 10, "height": 10}})).unwrap();
    let sheet = print(&d, &PrintOptions { settings, created: Some(0), ..Default::default() }).unwrap();
    // The cells are 5 pt on the paper: a piece inside the image is 6 pt wide with its overlap.
    let mut wide = 0;
    crate::import(&sheet.bytes).unwrap().walk(|n| {
        if let NodeKind::Group { children, clip: true } = &n.kind
            && let Some(b) = children.first().and_then(|c| c.geometric_bounds())
            && b.width() > 5.9
            && b.width() < 6.3
        {
            wide += 1;
        }
    });
    assert_eq!(wide, 2 * 14 * 16, "the pieces that are not at the image's left and right edges");
}

/// An image changed by Perspective Distort is written as the pieces of its mesh, placed so that
/// its pixel rectangle's corners land on its corners: read back, each corner of the quad is a
/// corner of one of the pieces' images.
#[test]
fn a_distorted_image_is_written_with_its_corners_on_its_quad() {
    let mut d = doc(encoded(colour(), ImageFormat::Png), "image/png");
    let id = d.layers[0].children().unwrap()[0].id;
    let q = [(40.0, 10.0), (60.0, 10.0), (90.0, 90.0), (10.0, 90.0)].map(|(x, y)| Point::new(x, y));
    d.node_mut(id).unwrap().set_image_corners(q).unwrap();
    let bytes = export_with_report(&d, &PdfOptions::default()).unwrap().bytes;
    let back = crate::import(&bytes).unwrap();
    let (mut seen, mut pieces) = ([false; 4], 0);
    back.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            pieces += 1;
            let (w, h) = (f64::from(im.width), f64::from(im.height));
            for p in [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)] {
                let at = im.xf * Point::new(p.0, p.1);
                for (i, c) in q.iter().enumerate() {
                    seen[i] |= at.distance(*c) < 0.01;
                }
            }
        }
    });
    assert!(pieces > 2, "{pieces}");
    assert_eq!(seen, [true; 4]);
    // The pieces are clipped by the quad: a clipping path with its bounds and its area.
    let mut quad_clips = 0;
    back.walk(|n| {
        if let NodeKind::Group { children, clip: true } = &n.kind
            && let Some(p) = children.first().and_then(|c| c.path_data())
            && let Some(b) = p.bounds()
        {
            let area: f64 = p.subpaths.iter().map(|s| s.area()).sum::<f64>().abs();
            if [b.x0 - 10.0, b.y0 - 10.0, b.x1 - 90.0, b.y1 - 90.0].iter().all(|v| v.abs() < 0.01) && (area - 4000.0).abs() < 1.0 {
                quad_clips += 1;
            }
        }
    });
    assert!(quad_clips >= 1, "no clipping path on the quad");
}

/// A distorted image's own fill that Convert to Shape gives a shape is written with it.
#[test]
fn a_distorted_image_keeps_its_own_shaped_fill() {
    use vectorcraft_doc::{AppearanceItem, Effect, FillLayer, color::Color, color::Paint};
    let mut d = doc(encoded(colour(), ImageFormat::Png), "image/png");
    let id = d.layers[0].children().unwrap()[0].id;
    let q = [(40.0, 10.0), (60.0, 10.0), (90.0, 90.0), (10.0, 90.0)].map(|(x, y)| Point::new(x, y));
    let n = d.node_mut(id).unwrap();
    n.set_image_corners(q).unwrap();
    let mut fill = FillLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 0.0)));
    fill.effects = vec![Effect { id: "convertToShape.rectangle".into(), params: json!({"relative": true, "extraW": 0, "extraH": 0}), visible: true }];
    n.appearance.items.push(AppearanceItem::Fill(fill));
    let bytes = export_with_report(&d, &PdfOptions::default()).unwrap().bytes;
    let back = crate::import(&bytes).unwrap();
    let (mut green, mut pieces) = (false, 0);
    back.walk(|n| match &n.kind {
        NodeKind::Image(_) => pieces += 1,
        NodeKind::Path { .. } => {
            green |= n.appearance.fill().and_then(|f| f.paint.color()).is_some_and(|c| c.to_rgb()[1] > 0.9 && c.to_rgb()[0] < 0.1)
        }
        _ => {}
    });
    assert!(pieces > 2, "{pieces}");
    assert!(green, "the fill is written");
}

#[test]
fn jpeg_zip_and_automatic_compression() {
    let png = doc(encoded(colour(), ImageFormat::Png), "image/png");
    let jpeg = doc(encoded(colour(), ImageFormat::Jpeg), "image/jpeg");
    let dct = |d: &Document, c: Value| pdf(d, c).0.contains("/DCTDecode");
    assert!(dct(&png, json!({"color": {"compression": "jpeg", "quality": "low"}})), "JPEG compression");
    assert!(!dct(&png, json!({"color": {"compression": "zip"}})) && pdf(&png, json!({})).0.contains("/FlateDecode"), "ZIP");
    assert!(!dct(&png, json!({})), "automatic: lossless for a PNG");
    assert!(dct(&jpeg, json!({})) && dct(&jpeg, json!({"color": {"downsample": "average", "ppi": 150}})), "automatic: a JPEG stays JPEG");
    assert!(!dct(&jpeg, json!({"color": {"compression": "zip"}})), "ZIP re-encodes a JPEG losslessly");
    // JPEG has no transparency: an image with some stays lossless.
    let mut clear = colour().to_rgba8();
    clear.put_pixel(0, 0, image::Rgba([0, 0, 0, 0]));
    let clear = doc(encoded(clear.into(), ImageFormat::Png), "image/png");
    let (text, _) = pdf(&clear, json!({"color": {"compression": "jpeg"}}));
    assert!(!text.contains("/DCTDecode") && text.contains("/SMask"));
}

#[test]
fn sixteen_bit_images_are_written_at_8_bits_before_pdf_1_5() {
    let mut clear = colour().to_rgba8();
    clear.put_pixel(0, 0, image::Rgba([0, 0, 0, 0]));
    let clear = DynamicImage::from(clear);
    // 16-bit PNGs of RGB, gray and RGBA pixels, and the 8-bit pixels they hold.
    let images = [
        ("RGB", DynamicImage::ImageRgb16(colour().to_rgb16()), colour()),
        ("gray", DynamicImage::ImageLuma16(colour().grayscale().to_luma16()), colour().grayscale()),
        ("RGBA", DynamicImage::ImageRgba16(clear.to_rgba16()), clear),
    ];
    for (kind, deep, pixels) in images {
        let d = doc(encoded(deep, ImageFormat::Png), "image/png");
        // PDF/X-1a and PDF/X-3 files are PDF 1.3. A PDF 1.3 file has no soft masks: the app
        // flattens an image with transparency before it is written.
        let mut cases = vec![(json!({"compatibility": "1.4"}), 8), (json!({"compatibility": "1.5"}), 16), (json!({"compatibility": "1.7"}), 16)];
        if kind != "RGBA" {
            cases.extend([(json!({"compatibility": "1.3"}), 8), (json!({"standard": "pdfX3", "compatibility": "1.3"}), 8)]);
        }
        if kind == "gray" {
            cases.push((json!({"standard": "pdfX1a", "compatibility": "1.3"}), 8));
        }
        for (case, depth) in cases {
            let mut settings: PdfSettings = serde_json::from_value(case.clone()).unwrap();
            settings.compression.compress_text = false;
            let r = export_with_report(&d, &PdfOptions { settings, created: Some(0), ..Default::default() })
                .unwrap_or_else(|e| panic!("{kind}, {case}: {e}"));
            let text = String::from_utf8_lossy(&r.bytes);
            let other = if depth == 8 { 16 } else { 8 };
            assert!(
                text.contains(&format!("/BitsPerComponent {depth}")) && !text.contains(&format!("/BitsPerComponent {other}")),
                "{kind}, {case}: {depth} bits"
            );
            assert!(!r.warnings.iter().any(|w| w.contains("decoded")), "{kind}, {case}: {:?}", r.warnings);
            if depth == 8 {
                // The image reads back with the 8-bit pixels (within 1 for the PDF/X-3 file's RGB
                // image, which is tagged with the sRGB profile).
                let back = import(&r.bytes).unwrap();
                let got = image::load_from_memory(&back.images.values().next().unwrap().bytes).unwrap().to_rgba8();
                let close = got.dimensions() == (600, 600) && got.as_raw().iter().zip(pixels.to_rgba8().as_raw()).all(|(a, b)| a.abs_diff(*b) <= 1);
                assert!(back.images.len() == 1 && close, "{kind}, {case}: the pixels");
            }
        }
    }
    // A 16-bit PNG whose pixel data can't be decoded is left out with the note.
    let mut cut = encoded(DynamicImage::ImageRgb16(colour().to_rgb16()), ImageFormat::Png);
    let at = cut.windows(4).position(|w| w == b"IDAT").unwrap();
    cut.truncate(at + 10);
    let settings = serde_json::from_value(json!({"compatibility": "1.4"})).unwrap();
    let r = export_with_report(&doc(cut, "image/png"), &PdfOptions { settings, ..Default::default() }).unwrap();
    assert_eq!(r.warnings, ["an image couldn't be decoded and is missing from the picture"]);
}

#[test]
fn codecs_the_writer_lacks_are_zip_with_a_warning() {
    let png = doc(encoded(colour(), ImageFormat::Png), "image/png");
    let (text, warnings) = pdf(&png, json!({"color": {"compression": "jpeg2000"}}));
    assert!(!text.contains("/JPXDecode") && text.contains("/FlateDecode"));
    assert!(warnings.len() == 1 && warnings[0].contains("JPEG 2000"), "{warnings:?}");
    // Black-and-white images are monochrome: their settings apply, CCITT becomes ZIP.
    let bw = image::GrayImage::from_fn(600, 600, |x, y| image::Luma([if (x / 7 + y / 5) % 2 == 0 { 0 } else { 255 }]));
    let bw = doc(encoded(bw.into(), ImageFormat::Png), "image/png");
    let (text, warnings) = pdf(&bw, json!({"mono": {"downsample": "bicubic", "ppi": 300, "abovePpi": 450, "compression": "ccittG4"}}));
    assert!(text.contains("/Width 300") && !text.contains("/CCITTFaxDecode"));
    assert!(warnings.len() == 1 && warnings[0].contains("CCITT"), "{warnings:?}");
    // The codecs of other kinds of images say nothing.
    assert!(pdf(&png, json!({"mono": {"compression": "ccittG4"}})).1.is_empty());
}

/// A PNG whose header declares `w` × `h` grey pixels and whose data holds a few: what a file can
/// declare, not what it holds.
fn declared_png(w: u32, h: u32) -> Vec<u8> {
    let chunk = |kind: &[u8], data: &[u8]| {
        let mut crc = flate2::Crc::new();
        crc.update(kind);
        crc.update(data);
        [&(data.len() as u32).to_be_bytes()[..], kind, data, &crc.sum().to_be_bytes()].concat()
    };
    let ihdr = [&w.to_be_bytes()[..], &h.to_be_bytes(), &[8, 0, 0, 0, 0]].concat();
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    std::io::Write::write_all(&mut z, &[0; 64]).unwrap();
    let idat = z.finish().unwrap();
    [&b"\x89PNG\r\n\x1a\n"[..], &chunk(b"IHDR", &ihdr), &chunk(b"IDAT", &idat), &chunk(b"IEND", &[])].concat()
}

/// Images a document holds are decoded within the decode allowance: a header declaring billions of
/// pixels is refused before they are allocated, as an opacity mask and when recoded.
#[test]
fn images_declaring_more_than_the_allowance_are_not_decoded() {
    let blob = ImageBlob::new("image/png", declared_png(60_000, 60_000));
    assert_eq!(crate::images::mask_alpha(&blob, 60_000, 60_000, false), None);
    assert_eq!(crate::images::mask_alpha(&blob, 2, 2, false), None, "another size is not decoded at all");
    let c: CompressionSettings = serde_json::from_value(json!({"gray": {"downsample": "bicubic", "ppi": 72, "abovePpi": 100}})).unwrap();
    let r = crate::images::recode(
        &blob.bytes,
        (10.0, 10.0),
        &c,
        false,
        None,
        crate::images::ImageOutput { profiles: crate::images::SourceProfiles::Keep, to_srgb: None, sixteen_bit: true, keeps_rgb: false },
    );
    assert!(r.image.is_none() && r.budget_refused.is_some(), "the declared raster exceeds the budget");
}

fn export_with_image_limits(d: &Document, settings: Value, pixels: u64, bytes: u64) -> ExportReport {
    use crate::images::{TEST_MAX_EMBED_PIXELS, TEST_RECODE_BYTES};
    let mut settings: PdfSettings = serde_json::from_value(settings).unwrap();
    settings.compression.compress_text = false;
    let old_pixels = TEST_MAX_EMBED_PIXELS.replace(pixels);
    let old_bytes = TEST_RECODE_BYTES.replace(bytes);
    let report = export_with_report(d, &PdfOptions { settings, ..Default::default() });
    TEST_RECODE_BYTES.set(old_bytes);
    TEST_MAX_EMBED_PIXELS.set(old_pixels);
    report.unwrap()
}

fn rgb_image(side: u32, format: ImageFormat) -> Vec<u8> {
    encoded(image::RgbImage::from_pixel(side, side, image::Rgb([60, 120, 200])).into(), format)
}

fn image_doc(bytes: Vec<u8>, mime: &str, dims: (u32, u32)) -> Document {
    let mut d = Document::new(100.0, 100.0);
    place_image(&mut d, "img", ImageBlob::new(mime, bytes), dims);
    d
}

fn has_budget_warning(report: &ExportReport, size: &str) -> bool {
    report.warnings.iter().any(|w| w.contains(size) && w.contains("memory budget") && w.contains("missing from the picture"))
}

#[test]
fn fitting_checks_the_combined_source_and_resize_allocation() {
    let source = (64, 64);
    let fitted = (32, 32);
    let budget = 14_000;
    let bpp = u64::from(image::ColorType::Rgb8.bytes_per_pixel());
    let decoded = crate::images::raster_bytes(source, bpp).unwrap();
    let output = crate::images::raster_bytes(fitted, bpp).unwrap();
    assert!(decoded <= budget && output <= budget && decoded + output > budget);
    let d = image_doc(rgb_image(source.0, ImageFormat::Jpeg), "image/jpeg", source);
    let decodes = crate::images::TEST_RECODE_DECODES.get();
    let report = export_with_image_limits(&d, json!({}), 1024, budget);
    assert_eq!(crate::images::TEST_RECODE_DECODES.get(), decodes);
    assert!(image_sizes(&report.bytes).is_empty());
    assert!(has_budget_warning(&report, "64 × 64"), "{:?}", report.warnings);
    // The decoded source exceeds half this budget, but source plus fitted output fits.
    let written = export_with_image_limits(&d, json!({}), 1024, 20_000);
    assert_eq!(image_sizes(&written.bytes), [(32, 32)], "{:?}", written.warnings);
}

#[test]
fn budget_refusal_does_not_embed_the_original() {
    let d = image_doc(rgb_image(12, ImageFormat::Png), "image/png", (12, 12));
    let settings = json!({"compression": {"color": {"compression": "jpeg"}}});
    // The PNG is within the PDF pixel limit, so the original would be written if retried.
    let report = export_with_image_limits(&d, settings, 144, 600);
    assert!(image_sizes(&report.bytes).is_empty());
    assert!(has_budget_warning(&report, "12 × 12"), "{:?}", report.warnings);
}

#[test]
fn a_grey_image_with_clear_pixels_scaled_down_to_fit_stays_grey() {
    let gray = image::GrayAlphaImage::from_fn(8, 8, |_, y| image::LumaA([90, if y < 4 { 0 } else { 255 }]));
    let png = tagged(&gray.into(), &gray_profile(&[0x01CD]), ImageFormat::Png);
    let settings = json!({"output": {"conversion": "destination", "destination": vectorcraft_color::cms::SRGB}});
    let d = image_doc(png, "image/png", (8, 8));
    let report = export_with_image_limits(&d, settings, 16, 1 << 20);
    let images = image_spaces(&report.bytes);
    assert!(images.len() == 1 && images[0].space == "DeviceGray" && images[0].smask, "{images:?}, {:?}", report.warnings);
    let profile = vectorcraft_color::cms::IccProfile::from_bytes(None, &gray_profile(&[0x01CD])).unwrap();
    let mut expected = [0.0f32; 3];
    profile.to_srgb_pixels(&[90.0 / 255.0], &mut expected, vectorcraft_color::cms::Intent::RelativeColorimetric).unwrap();
    let expected = (expected.iter().sum::<f32>() / 3.0 * 255.0).round() as u8;
    assert!(expected.abs_diff(90) > 2);
    let samples = image_samples(&report.bytes);
    assert_eq!(samples.len(), 1);
    assert!(samples[0][12..].iter().all(|v| v.abs_diff(expected) <= 1), "{:?}, expected {expected}", samples[0]);
    let sizes = image_sizes(&report.bytes);
    assert!(!sizes.is_empty() && sizes.iter().all(|&size| size == (4, 4)), "{sizes:?}");
}

#[test]
fn a_fitted_image_survives_a_profile_transform_failure() {
    use vectorcraft_color::cms::{DISPLAY_P3, IccProfile, Intent, SRGB, icc_bytes};
    let gray = DynamicImage::ImageLuma8(image::GrayImage::from_pixel(8, 8, image::Luma([90])));
    let rgb = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(8, 8, image::Rgb([60, 120, 200])));
    for (pixels, mut profile) in [(gray, gray_profile(&[0x01CD])), (rgb, icc_bytes(DISPLAY_P3).unwrap().to_vec())] {
        // A profile with no transform tags can be parsed, but cannot convert samples.
        profile[128..132].copy_from_slice(&0u32.to_be_bytes());
        let parsed = IccProfile::from_bytes(None, &profile).unwrap();
        let source = if pixels.color().has_color() { vec![60.0 / 255.0, 120.0 / 255.0, 200.0 / 255.0] } else { vec![90.0 / 255.0] };
        assert!(parsed.to_srgb_pixels(&source, &mut [0.0; 3], Intent::RelativeColorimetric).is_none());
        let d = image_doc(tagged(&pixels, &profile, ImageFormat::Png), "image/png", (8, 8));
        for profiles in ["none", "all"] {
            let settings = json!({"output": {"conversion": "destination", "destination": SRGB, "profiles": profiles}});
            let written = export_with_image_limits(&d, settings.clone(), 16, 1 << 20);
            assert_eq!(image_sizes(&written.bytes), [(4, 4)], "{:?}", written.warnings);
            let spaces = image_spaces(&written.bytes);
            assert!(spaces.len() == 1 && spaces[0].icc.as_deref() != Some(profile.as_slice()), "{spaces:?}");
            if profiles == "none" {
                assert!(spaces[0].icc.is_none(), "{spaces:?}");
            }
            let expected: Vec<u8> = source.iter().map(|v| (v * 255.0).round() as u8).cycle().take(16 * source.len()).collect();
            assert_eq!(image_samples(&written.bytes), [expected]);
            assert!(written.warnings.iter().any(|w| w.contains("scaled down")));
            assert!(written.warnings.iter().any(|w| w.contains("not converted to sRGB")));
            assert!(written.warnings.iter().all(|w| !w.contains("missing from the picture") && !w.contains("keeps it")));
            // At the pixel limit the existing fallback keeps the original pixels and profile policy.
            let kept = export_with_image_limits(&d, settings.clone(), 64, 1 << 20);
            assert_eq!(image_sizes(&kept.bytes), [(8, 8)]);
            assert!(kept.warnings.iter().any(|w| w.contains("not converted to sRGB")));
            assert!(kept.warnings.iter().all(|w| !w.contains("scaled down")));
            let refused = export_with_image_limits(&d, settings, 16, 600);
            assert!(image_sizes(&refused.bytes).is_empty());
            assert!(has_budget_warning(&refused, "8 × 8"));
        }
        let mut cut = tagged(&pixels, &profile, ImageFormat::Png);
        let at = cut.windows(4).position(|w| w == b"IDAT").unwrap();
        cut.truncate(at + 10);
        let broken = export_with_image_limits(
            &image_doc(cut, "image/png", (8, 8)),
            json!({"output": {"conversion": "destination", "destination": SRGB}}),
            16,
            1 << 20,
        );
        assert!(image_sizes(&broken.bytes).is_empty());
        assert!(broken.warnings.iter().any(|w| w.contains("missing from the picture")));
        assert!(broken.warnings.iter().all(|w| !w.contains("scaled down")));
    }
}

#[test]
fn oversize_png_and_jpeg_are_fitted_and_images_at_the_limit_are_kept() {
    for (format, mime, filter) in [(ImageFormat::Png, "image/png", "FlateDecode"), (ImageFormat::Jpeg, "image/jpeg", "DCTDecode")] {
        let d = image_doc(rgb_image(12, format), mime, (12, 12));
        // A JPEG at the limit is written with its data unchanged, without a decoder or a budget.
        // The writer decodes a PNG's pixels, so a PNG kept as it is is decoded within the budget.
        let at_limit = export_with_image_limits(&d, json!({}), 144, 1);
        if format == ImageFormat::Png {
            assert!(image_sizes(&at_limit.bytes).is_empty(), "{mime}");
            assert!(has_budget_warning(&at_limit, "12 × 12"), "{mime}: {:?}", at_limit.warnings);
            assert!(at_limit.warnings.iter().all(|w| !w.contains("couldn't be decoded")), "{mime}: {:?}", at_limit.warnings);
            let at_limit = export_with_image_limits(&d, json!({}), 144, 1 << 20);
            assert_eq!(image_sizes(&at_limit.bytes), [(12, 12)], "{mime}");
            assert!(at_limit.warnings.is_empty(), "{mime}: {:?}", at_limit.warnings);
        } else {
            assert_eq!(image_sizes(&at_limit.bytes), [(12, 12)], "{mime}");
            assert!(at_limit.warnings.is_empty(), "{mime}: {:?}", at_limit.warnings);
        }

        let fitted = export_with_image_limits(&d, json!({}), 64, 1 << 20);
        assert_eq!(image_sizes(&fitted.bytes), [(8, 8)], "{mime}");
        let images = image_spaces(&fitted.bytes);
        assert!(images.len() == 1 && images[0].filter == filter, "{mime}: {images:?}");
        assert!(
            fitted.warnings.iter().any(|w| w.contains("scaled down") && w.contains("12 × 12") && w.contains("8 × 8")),
            "{mime}: {:?}",
            fitted.warnings
        );
    }
}

#[test]
fn a_sixteen_bit_png_kept_as_it_is_is_decoded_within_the_budget() {
    let pixels = image::ImageBuffer::from_fn(8, 8, |x, y| image::Rgba([x as u16 * 8000, y as u16 * 8000, 30_000, if x == 0 { 0 } else { 65_535 }]));
    let d = image_doc(encoded(DynamicImage::ImageRgba16(pixels), ImageFormat::Png), "image/png", (8, 8));
    let settings = json!({"compatibility": "1.7"});
    // The decoded raster alone is 512 bytes, so this budget refuses it before the writer decodes it.
    let refused = export_with_image_limits(&d, settings.clone(), 1 << 20, 256);
    assert!(image_sizes(&refused.bytes).is_empty());
    assert!(has_budget_warning(&refused, "8 × 8"), "{:?}", refused.warnings);
    assert!(refused.warnings.iter().all(|w| !w.contains("couldn't be decoded")), "{:?}", refused.warnings);
    let written = export_with_image_limits(&d, settings, 1 << 20, 1 << 20);
    // The color samples and their soft mask.
    assert_eq!(image_sizes(&written.bytes), [(8, 8), (8, 8)], "{:?}", written.warnings);
    assert!(written.warnings.is_empty(), "{:?}", written.warnings);
    let spaces = image_spaces(&written.bytes);
    assert!(spaces.iter().any(|s| s.bits == 16 && s.smask), "{spaces:?}");
}

#[test]
fn converted_pixels_that_are_resampled_reserve_no_native_packing() {
    use vectorcraft_color::cms::{DISPLAY_P3, SRGB, icc_bytes};
    let pixels = DynamicImage::ImageRgba16(image::ImageBuffer::from_fn(512, 512, |x, y| {
        image::Rgba([x as u16 * 100, y as u16 * 100, 30_000, if y == 0 { 0 } else { 65_535 }])
    }));
    let d = image_doc(tagged(&pixels, &icc_bytes(DISPLAY_P3).unwrap(), ImageFormat::Png), "image/png", (512, 512));
    let output = json!({"conversion": "destination", "destination": SRGB});
    // Converted, resampled to 150 pixels and written: the 16-bit raster is never packed at its own
    // size, so the 4 MiB that packing would hold isn't reserved.
    let resampled =
        json!({"compatibility": "1.7", "output": output, "compression": {"color": {"downsample": "bicubic", "ppi": 150, "abovePpi": 225}}});
    let budget = 3_600_000;
    let written = export_with_image_limits(&d, resampled, 1 << 20, budget);
    assert_eq!(image_sizes(&written.bytes), [(150, 150), (150, 150)], "{:?}", written.warnings);
    // Kept at its size and depth, the converted raster is packed, and the same budget refuses it.
    let kept = json!({"compatibility": "1.7", "output": output, "compression": {"color": {"downsample": "none", "compression": "zip"}}});
    let refused = export_with_image_limits(&d, kept.clone(), 1 << 20, budget);
    assert!(has_budget_warning(&refused, "512 × 512"), "{:?}", refused.warnings);
    let written = export_with_image_limits(&d, kept, 1 << 20, 8 << 20);
    assert_eq!(image_sizes(&written.bytes), [(512, 512), (512, 512)], "{:?}", written.warnings);
}

#[test]
fn fitting_an_extreme_aspect_ratio_keeps_one_pixel_on_the_short_side() {
    use crate::images::fit_size;
    assert_eq!(fit_size((100_000, 1), 90_000), (65_535, 1));
    assert_eq!(fit_size((1, 100_000), 16), (1, 16));
}

#[test]
fn decoded_byte_count_rejects_overflow() {
    let side = 1 << 31;
    assert_eq!(crate::images::raster_bytes((side, side), 4), None);
}

#[test]
fn budget_refusal_releases_the_source_reservation_for_the_next_image() {
    let mut d = image_doc(rgb_image(512, ImageFormat::Png), "image/png", (512, 512));
    place_image(&mut d, "small", ImageBlob::png(rgb_image(10, ImageFormat::Png)), (10, 10));
    // The raster fits, but its reservation leaves too little room for the PNG decoder.
    // If that reservation leaks, the following small image cannot reserve its decoder either.
    let report = export_with_image_limits(&d, json!({}), 64, 900 << 10);
    assert!(has_budget_warning(&report, "512 × 512"), "{:?}", report.warnings);
    assert_eq!(image_sizes(&report.bytes), [(8, 8)]);
    assert!(report.warnings.iter().any(|w| w.contains("10 × 10") && w.contains("scaled down")), "{:?}", report.warnings);
}

#[test]
fn compressed_jpeg_output_is_charged_to_the_same_budget() {
    let d = image_doc(rgb_image(512, ImageFormat::Png), "image/png", (512, 512));
    let settings = json!({"compression": {"color": {"compression": "jpeg"}}});
    let report = export_with_image_limits(&d, settings, 512 * 512, 512 * 512 * 7 + 500);
    assert!(image_sizes(&report.bytes).is_empty());
    assert!(has_budget_warning(&report, "512 × 512"), "{:?}", report.warnings);
}

#[test]
fn a_progressive_jpeg_is_charged_for_its_decoder_coefficients() {
    let jpeg = |progressive: bool| {
        let pixels: Vec<u8> = (0..16 * 16).flat_map(|i| [60, (i % 256) as u8, 200]).collect();
        let mut out = Vec::new();
        let mut encoder = jpeg_encoder::Encoder::new(&mut out, 90);
        encoder.set_progressive(progressive);
        encoder.encode(&pixels, 16, 16, jpeg_encoder::ColorType::Rgb).unwrap();
        out
    };
    let settings = json!({"compression": {"color": {"compression": "zip"}}});
    // The baseline frame fits; the progressive one's coefficients (16 blocks × 3 × 136 bytes) don't.
    let baseline = export_with_image_limits(&image_doc(jpeg(false), "image/jpeg", (16, 16)), settings.clone(), 1 << 20, 4096);
    assert_eq!(image_sizes(&baseline.bytes), [(16, 16)], "{:?}", baseline.warnings);
    let decodes = crate::images::TEST_RECODE_DECODES.get();
    let progressive = export_with_image_limits(&image_doc(jpeg(true), "image/jpeg", (16, 16)), settings, 1 << 20, 4096);
    assert_eq!(crate::images::TEST_RECODE_DECODES.get(), decodes);
    assert!(image_sizes(&progressive.bytes).is_empty());
    assert!(has_budget_warning(&progressive, "16 × 16"), "{:?}", progressive.warnings);
}

#[test]
fn compatibility_decodes_share_the_budget_and_keep_depth_and_alpha() {
    let deep =
        DynamicImage::ImageRgba16(image::ImageBuffer::from_fn(512, 512, |_, y| image::Rgba([12000, 24000, 40000, if y == 0 { 0 } else { 65535 }])));
    let png = encoded(deep.clone(), ImageFormat::Png);
    let tagged = tagged(&deep, &vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::DISPLAY_P3).unwrap(), ImageFormat::Png);
    let cases = [
        (png, json!({"compatibility": "1.4"}), 8, 3_000_000, 4 << 20),
        (tagged, json!({"compatibility": "1.7", "output": {"profiles": "none"}}), 16, 3_600_000, 5 << 20),
    ];
    for (png, settings, bits, short, budget) in cases {
        let d = image_doc(png.clone(), "image/png", (512, 512));
        let before = crate::images::TEST_RECODE_CONSTRUCTS.get();
        let refused = export_with_image_limits(&d, settings.clone(), 512 * 512, short);
        assert!(has_budget_warning(&refused, "512 × 512"));
        assert!(image_sizes(&refused.bytes).is_empty());
        assert_eq!(crate::images::TEST_RECODE_CONSTRUCTS.get(), before);
        let written = export_with_image_limits(&d, settings.clone(), 512 * 512, budget);
        let spaces = image_spaces(&written.bytes);
        assert!(spaces.len() == 1 && spaces[0].bits == bits && spaces[0].smask && spaces[0].icc.is_none(), "{spaces:?}");
        assert!(written.warnings.is_empty(), "{:?}", written.warnings);
        // Kept as it is at 16 bits, the PNG is still decoded for the writer within the budget.
        let retained = export_with_image_limits(&d, json!({"compatibility": "1.5"}), 512 * 512, 1);
        assert!(has_budget_warning(&retained, "512 × 512"), "{:?}", retained.warnings);
        assert!(image_sizes(&retained.bytes).is_empty());
        let retained = export_with_image_limits(&d, json!({"compatibility": "1.5"}), 512 * 512, 6 << 20);
        let spaces = image_spaces(&retained.bytes);
        assert!(spaces.len() == 1 && spaces[0].bits == 16 && spaces[0].smask, "{spaces:?}");
        let mut cut = png;
        let at = cut.windows(4).position(|w| w == b"IDAT").unwrap();
        cut.truncate(at + 10);
        let broken = export_with_image_limits(&image_doc(cut, "image/png", (512, 512)), settings, 512 * 512, budget);
        assert!(image_sizes(&broken.bytes).is_empty());
        assert!(broken.warnings.iter().any(|w| w.contains("couldn't be decoded")));
    }
}

#[test]
fn tiff_decoder_storage_shares_the_budget_while_fitting() {
    let pixels = image::RgbImage::from_pixel(256, 256, image::Rgb([60, 120, 200])).into_raw();
    let raster = pixels.len() as u64;
    for compression in [Some(1), None] {
        let bytes = rgb_tiff_strip(compression, &pixels);
        assert_eq!(vectorcraft_doc::cmyk::tiff_uncompressed_chunk_bytes(&bytes), Some(raster));
        let d = image_doc(bytes, "image/tiff", (256, 256));
        // TIFF holds its private output and the destination raster, plus the fitted output.
        let refused = export_with_image_limits(&d, json!({}), 64, 2 * raster - 1);
        assert!(has_budget_warning(&refused, "256 × 256"));
        assert!(image_sizes(&refused.bytes).is_empty());
        let written = export_with_image_limits(&d, json!({}), 64, 2 * raster + 1_024);
        assert_eq!(image_sizes(&written.bytes), [(8, 8)], "{:?}", written.warnings);
        assert!(written.warnings.iter().any(|w| w.contains("scaled down")));
    }
}

/// A 256 × 256 RGB TIFF with one strip and sample depths immediately after the directory.
fn rgb_tiff_strip(compression: Option<u16>, data: &[u8]) -> Vec<u8> {
    rgb_tiff_strip_with_tables(compression, data, &[])
}

/// [`rgb_tiff_strip`] with JPEGTables `tables` (when there are any) between the depths and the strip.
fn rgb_tiff_strip_with_tables(compression: Option<u16>, data: &[u8], tables: &[u8]) -> Vec<u8> {
    let entries = 9 + u32::from(compression.is_some()) + u32::from(!tables.is_empty());
    let depths = 8 + 2 + entries * 12 + 4;
    let table_at = depths + 6;
    let strip = table_at + tables.len() as u32;
    let mut bytes = b"II\x2a\0\x08\0\0\0".to_vec();
    bytes.extend((entries as u16).to_le_bytes());
    for (tag, kind, count, value) in [
        (256u16, 4u16, 1u32, 256u32),
        (257, 4, 1, 256),
        (258, 3, 3, depths),
        (259, 3, 1, u32::from(compression.unwrap_or(1))),
        (262, 3, 1, 2),
        (273, 4, 1, strip),
        (277, 3, 1, 3),
        (278, 4, 1, u32::MAX), // One strip, however many rows the image has.
        (279, 4, 1, data.len() as u32),
        (284, 3, 1, 1),
        (347, 7, tables.len() as u32, table_at),
    ]
    .into_iter()
    .filter(|(tag, ..)| (*tag != 259 || compression.is_some()) && (*tag != 347 || !tables.is_empty()))
    {
        bytes.extend(tag.to_le_bytes());
        bytes.extend(kind.to_le_bytes());
        bytes.extend(count.to_le_bytes());
        bytes.extend(value.to_le_bytes());
    }
    bytes.extend(0u32.to_le_bytes());
    bytes.extend([8, 0, 8, 0, 8, 0]);
    bytes.extend_from_slice(tables);
    bytes.extend_from_slice(data);
    bytes
}

#[test]
fn tiff_jpeg_strip_storage_shares_the_budget_while_fitting() {
    let jpeg = rgb_image(256, ImageFormat::Jpeg);
    let mut bytes = rgb_tiff_strip(Some(7), &jpeg);
    assert!(image::load_from_memory(&bytes).is_ok());
    let raster = 256 * 256 * 3;
    assert_eq!(vectorcraft_doc::cmyk::tiff_jpeg_chunk_bytes(&bytes), Some((raster, jpeg.len() as u64)));
    assert_eq!(vectorcraft_doc::cmyk::tiff_jpeg_chunk_bytes(&rgb_image(256, ImageFormat::Tiff)), Some((0, 0)));
    // A progressive strip, and one whose first scan carries fewer components than its frame, also
    // hold the coefficients of the three components of the whole strip: 136 bytes a block of 64 in a
    // progressive frame, and 256 in a sequential one.
    let blocks = 256 * 256 / 64 * 3;
    let segment = |marker: u8| {
        let mut at = 2;
        while jpeg[at + 1] != marker {
            at += 2 + usize::from(u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]));
        }
        at
    };
    let mut progressive = jpeg.clone();
    progressive[segment(0xc0) + 1] = 0xc2;
    let chunks = vectorcraft_doc::cmyk::tiff_jpeg_chunk_bytes(&rgb_tiff_strip(Some(7), &progressive));
    assert_eq!(chunks, Some((raster + blocks * 136, jpeg.len() as u64)));
    let mut separate = jpeg.clone();
    let scan = segment(0xda);
    assert_eq!(separate[scan + 4], 3);
    separate[scan + 4] = 1;
    let chunks = vectorcraft_doc::cmyk::tiff_jpeg_chunk_bytes(&rgb_tiff_strip(Some(7), &separate));
    assert_eq!(chunks, Some((raster + blocks * 256, jpeg.len() as u64)));
    // Sizes past 64 bits are refused.
    assert_eq!(vectorcraft_doc::cmyk::jpeg_coefficient_bytes((u32::MAX, u32::MAX), 255, false), None);
    // With JPEGTables holding the headers before the scan, the frame read from the tables counts.
    let split = |jpeg: &[u8]| {
        let scan = segment(0xda);
        let tables: Vec<u8> = jpeg[..scan].iter().copied().chain([0xff, 0xd9]).collect();
        let strip: Vec<u8> = [0xff, 0xd8].into_iter().chain(jpeg[scan..].iter().copied()).collect();
        let len = (tables.len() + strip.len()) as u64;
        (rgb_tiff_strip_with_tables(Some(7), &strip, &tables), len)
    };
    let (baseline, len) = split(&jpeg);
    assert_eq!(vectorcraft_doc::cmyk::tiff_jpeg_chunk_bytes(&baseline), Some((raster, len)));
    let (mut shared, len) = split(&progressive);
    assert_eq!(vectorcraft_doc::cmyk::tiff_jpeg_chunk_bytes(&shared), Some((raster + blocks * 136, len)));
    // Tables that run past the end of the file can't be read.
    let tables_count = 8 + 2 + 10 * 12 + 4;
    let past = shared.len() as u32;
    shared[tables_count..tables_count + 4].copy_from_slice(&past.to_le_bytes());
    assert_eq!(vectorcraft_doc::cmyk::tiff_jpeg_chunk_bytes(&shared), None);
    let d = image_doc(bytes.clone(), "image/tiff", (256, 256));
    // image 0.25.10 reserves a private raster before giving tiff 0.11.3 the intermediate limit.
    // The plain TIFF needs two rasters and its fitted output; JPEG adds decoded and compressed chunks.
    let refusal_budget = 2 * raster + 1_024;
    assert!(refusal_budget < 2 * raster + jpeg.len() as u64);
    let plain = image_doc(rgb_image(256, ImageFormat::Tiff), "image/tiff", (256, 256));
    let control = export_with_image_limits(&plain, json!({}), 64, refusal_budget);
    assert_eq!(image_sizes(&control.bytes), [(8, 8)], "{:?}", control.warnings);
    let before = crate::images::TEST_RECODE_CONSTRUCTS.get();
    let refused = export_with_image_limits(&d, json!({}), 64, refusal_budget);
    assert_eq!(crate::images::TEST_RECODE_CONSTRUCTS.get(), before);
    assert!(has_budget_warning(&refused, "256 × 256"));
    assert!(image_sizes(&refused.bytes).is_empty());
    let written = export_with_image_limits(&d, json!({}), 64, 1_000_000);
    assert_eq!(image_sizes(&written.bytes), [(8, 8)], "{:?}", written.warnings);
    assert!(written.warnings.iter().any(|w| w.contains("scaled down")));

    // Padding after the JPEG end marker is part of the compressed strip's declared length;
    // its retained doubling buffer needs twice that length in the budget.
    let compressed = jpeg.len() as u32 + 200_000;
    let count_offset = 8 + 2 + 8 * 12 + 8;
    bytes[count_offset..count_offset + 4].copy_from_slice(&compressed.to_le_bytes());
    bytes.extend(std::iter::repeat_n(0, 200_000));
    assert_eq!(vectorcraft_doc::cmyk::tiff_jpeg_chunk_bytes(&bytes), Some((raster, u64::from(compressed))));
    let budget = 2 * raster + raster + 2 * u64::from(compressed) + 1_024;
    assert!(budget < 3 * raster + 3 * u64::from(compressed));
    let padded = image_doc(bytes, "image/tiff", (256, 256));
    let refused = export_with_image_limits(&padded, json!({}), 64, budget - u64::from(compressed));
    assert!(has_budget_warning(&refused, "256 × 256"));
    assert!(image_sizes(&refused.bytes).is_empty());
    let written = export_with_image_limits(&padded, json!({}), 64, budget);
    assert_eq!(image_sizes(&written.bytes), [(8, 8)], "{:?}", written.warnings);
    assert!(written.warnings.iter().any(|w| w.contains("scaled down")));
}

#[test]
fn gray_zip_uses_one_sample_and_no_alpha_in_its_budget() {
    let gray = image::GrayImage::from_pixel(64, 64, image::Luma([90]));
    let d = image_doc(encoded(gray.into(), ImageFormat::Jpeg), "image/jpeg", (64, 64));
    let settings = json!({"compression": {"gray": {"compression": "zip"}}});
    let written = export_with_image_limits(&d, settings.clone(), 4096, 4096 * 5);
    assert_eq!(image_sizes(&written.bytes), [(64, 64)], "{:?}", written.warnings);
    let spaces = image_spaces(&written.bytes);
    assert!(spaces.len() == 1 && spaces[0].space == "DeviceGray" && !spaces[0].smask, "{spaces:?}");
    let refused = export_with_image_limits(&d, settings, 4096, 4096 * 5 - 1);
    assert!(has_budget_warning(&refused, "64 × 64"));
    assert!(image_sizes(&refused.bytes).is_empty());
}

// Destination setup and real 16-bit PNG/PDF serialization exercise retained profiles and masks.
#[test]
fn gray_pass_through_applies_the_destination_policy_before_probing_profiles() {
    use vectorcraft_color::cms::{GENERIC_CMYK, SRGB, WIDE_GAMUT_RGB};
    let pixels = DynamicImage::ImageLumaA16(image::ImageBuffer::from_pixel(64, 64, image::LumaA([23_000u16, 40_000])));
    let bytes = tagged(&pixels, &gray_profile(&[0x01CD]), ImageFormat::Png);
    let d = image_doc(bytes, "image/png", (64, 64));
    let settings = json!({"output": {"conversion": "preserveNumbers", "destination": WIDE_GAMUT_RGB}});
    // Kept as it is, the PNG is decoded once, for the writer, within a budget that holds its
    // decoder's inflate scratch; the profile is read from its chunk without a decoder.
    let before = crate::images::TEST_RECODE_CONSTRUCTS.get();
    let written = export_with_image_limits(&d, settings.clone(), 4096, 1 << 20);
    assert_eq!(image_sizes(&written.bytes), [(64, 64), (64, 64)]);
    assert!(written.warnings.is_empty(), "{:?}", written.warnings);
    assert_eq!(crate::images::TEST_RECODE_CONSTRUCTS.get(), before + 1);
    let spaces = image_spaces(&written.bytes);
    assert!(spaces.iter().any(|s| s.bits == 16 && s.smask && s.icc.is_some()), "{spaces:?}");
    let mut cmyk = settings.clone();
    cmyk["output"]["destination"] = json!(GENERIC_CMYK);
    let written = export_with_image_limits(&d, cmyk, 4096, 1 << 20);
    assert_eq!(image_sizes(&written.bytes), [(64, 64), (64, 64)]);
    assert!(written.warnings.is_empty(), "{:?}", written.warnings);
    for change in ["conversion", "compression", "compatibility"] {
        let mut settings = settings.clone();
        match change {
            "conversion" => settings["output"]["destination"] = json!(SRGB),
            "compression" => settings["compression"] = json!({"gray": {"compression": "jpeg"}}),
            _ => settings["compatibility"] = json!("1.3"),
        }
        let refused = export_with_image_limits(&d, settings, 4096, 100_000);
        assert!(has_budget_warning(&refused, "64 × 64"), "{change}: {:?}", refused.warnings);
        assert!(image_sizes(&refused.bytes).is_empty());
    }
}

// Real JPEG encoding and PDF serialization distinguish retained data from ZIP output and bad scans.
#[test]
fn gray_jpeg_classification_reserves_only_the_selected_encoding_path() {
    let settings =
        json!({"compression": {"gray": {"compression": "auto", "downsample": "none"}, "mono": {"compression": "zip", "downsample": "none"}}});
    for level in [90, 0] {
        let pixels = DynamicImage::ImageLuma8(image::GrayImage::from_pixel(64, 64, image::Luma([level])));
        let bytes = encoded(pixels, ImageFormat::Jpeg);
        let d = image_doc(bytes.clone(), "image/jpeg", (64, 64));
        let report = export_with_image_limits(&d, settings.clone(), 4096, 18_000);
        if level == 90 {
            assert_eq!(image_sizes(&report.bytes), [(64, 64)], "{:?}", report.warnings);
            assert_eq!(image_data(&report.bytes), [bytes]);
            assert_eq!(image_spaces(&report.bytes)[0].filter, "DCTDecode");
            assert!(report.warnings.is_empty());
        } else {
            assert!(has_budget_warning(&report, "64 × 64"), "{:?}", report.warnings);
            assert!(image_sizes(&report.bytes).is_empty());
            let fits = export_with_image_limits(&d, settings.clone(), 4096, 30_000);
            assert_eq!(image_sizes(&fits.bytes), [(64, 64)]);
            assert_eq!(image_spaces(&fits.bytes)[0].filter, "FlateDecode");
        }
        let refused = export_with_image_limits(&d, settings.clone(), 4096, 10_000);
        assert!(has_budget_warning(&refused, "64 × 64"));
        assert!(image_sizes(&refused.bytes).is_empty());
    }
    // A bad scan reaches the decoder after classification storage was reserved.
    let mut broken = encoded(image::GrayImage::from_pixel(64, 64, image::Luma([90])).into(), ImageFormat::Jpeg);
    let scan = broken.windows(2).position(|w| w == [0xff, 0xda]).unwrap();
    broken[scan + 5] = 2; // The scan refers to a component absent from the gray frame.
    assert!(image::load_from_memory(&broken).is_err());
    let settings: PdfSettings = serde_json::from_value(settings).unwrap();
    let old_budget = crate::images::TEST_RECODE_BYTES.replace(18_000);
    let result = crate::images::recode(
        &broken.into(),
        (64.0, 64.0),
        &settings.compression,
        false,
        None,
        crate::images::ImageOutput { profiles: crate::images::SourceProfiles::Keep, to_srgb: None, sixteen_bit: true, keeps_rgb: false },
    );
    let remaining = crate::images::TEST_RECODE_BYTES.replace(old_budget);
    assert!(result.image.is_none() && result.budget_refused.is_none());
    assert_eq!(remaining, 18_000, "failed decoding releases the classification reservation");
}

// A 512 × 512 tagged raster makes the competing resize workspace exceed native conversion storage.
#[test]
fn converted_gray_pixels_do_not_reserve_the_unused_monochrome_resize() {
    use vectorcraft_color::cms::SRGB;
    let pixels = DynamicImage::ImageLuma8(image::GrayImage::from_pixel(512, 512, image::Luma([90])));
    let d = image_doc(tagged(&pixels, &gray_profile(&[0x01CD]), ImageFormat::Png), "image/png", (512, 512));
    let settings = json!({
        "output": {"conversion": "destination", "destination": SRGB},
        "compression": {"mono": {"downsample": "bicubic", "ppi": 72, "abovePpi": 100}}
    });
    let written = export_with_image_limits(&d, settings.clone(), 512 * 512, 1_000_000);
    assert_eq!(image_sizes(&written.bytes), [(512, 512)], "{:?}", written.warnings);
    assert!(written.warnings.is_empty());
    let samples = image_samples(&written.bytes);
    assert!(samples.len() == 1 && samples[0].len() == 512 * 512 && samples[0].iter().all(|&sample| sample != 90));
    let refused = export_with_image_limits(&d, settings, 512 * 512, 800_000);
    assert!(has_budget_warning(&refused, "512 × 512"));
    assert!(image_sizes(&refused.bytes).is_empty());
}

// A tagged JPEG exercises profile conversion followed by encoding, rather than native packing.
#[test]
fn profile_conversion_does_not_charge_a_moved_rgba_buffer_twice() {
    use vectorcraft_color::cms::{DISPLAY_P3, SRGB, icc_bytes};
    let pixels = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(512, 512, image::Rgb([60, 120, 200])));
    let source = tagged(&pixels, &icc_bytes(DISPLAY_P3).unwrap(), ImageFormat::Jpeg);
    let d = image_doc(source.clone(), "image/jpeg", (512, 512));
    let settings = json!({"output": {"conversion": "destination", "destination": SRGB}});
    let written = export_with_image_limits(&d, settings.clone(), 512 * 512, 2_000_000);
    assert_eq!(image_sizes(&written.bytes), [(512, 512)], "{:?}", written.warnings);
    assert!(written.warnings.is_empty());
    let spaces = image_spaces(&written.bytes);
    assert!(spaces.len() == 1 && spaces[0].space == "DeviceRGB" && spaces[0].filter == "DCTDecode", "{spaces:?}");
    assert_ne!(image_data(&written.bytes), [source]);
    let refused = export_with_image_limits(&d, settings, 512 * 512, 1_800_000);
    assert!(has_budget_warning(&refused, "512 × 512"));
    assert!(image_sizes(&refused.bytes).is_empty());
}

#[test]
fn bicubic_resize_does_not_charge_an_rgba_copy_for_opaque_or_rgba8_pixels() {
    use vectorcraft_color::cms::{DISPLAY_P3, SRGB, icc_bytes};
    // Input RGBA8, vertical float scratch, output RGBA8 and filter weights at 150 ppi.
    let peak = 512 * 512 * 4 + 512 * 150 * 16 + 150 * 150 * 4 + 512 * 12;
    for opaque in [true, false] {
        let pixels = if opaque {
            DynamicImage::ImageRgb8(image::RgbImage::from_pixel(512, 512, image::Rgb([60, 120, 200])))
        } else {
            DynamicImage::ImageRgba8(image::RgbaImage::from_fn(512, 512, |x, _| {
                image::Rgba(if x < 256 { [60, 120, 200, 255] } else { [0, 0, 0, 0] })
            }))
        };
        let source = if opaque { tagged(&pixels, &icc_bytes(DISPLAY_P3).unwrap(), ImageFormat::Png) } else { encoded(pixels, ImageFormat::Png) };
        let d = image_doc(source, "image/png", (512, 512));
        let mut settings = json!({"compression": {"color": {"downsample": "bicubic", "ppi": 150, "abovePpi": 225, "compression": "zip"}}});
        if opaque {
            settings["output"] = json!({"conversion": "destination", "destination": SRGB});
        }
        // Leave room for profile storage, but not another full RGBA8 source buffer.
        let written = export_with_image_limits(&d, settings.clone(), 512 * 512, peak + (128 << 10));
        assert!(written.warnings.is_empty(), "{opaque}: {:?}", written.warnings);
        assert_eq!(image_sizes(&written.bytes), vec![(150, 150); if opaque { 1 } else { 2 }]);
        let spaces = image_spaces(&written.bytes);
        assert!(spaces.iter().any(|s| s.space == "DeviceRGB" && s.smask == !opaque), "{spaces:?}");
        let refused = export_with_image_limits(&d, settings, 512 * 512, peak - (64 << 10));
        assert!(has_budget_warning(&refused, "512 × 512"), "{opaque}: {:?}", refused.warnings);
        assert!(image_sizes(&refused.bytes).is_empty());
    }
}

// A full tagged raster makes an unused gray resize cost more than the selected native output.
#[test]
fn profiled_monochrome_that_stays_monochrome_does_not_reserve_gray_resize() {
    let pixels = DynamicImage::ImageLuma8(image::GrayImage::from_pixel(512, 512, image::Luma([0])));
    let d = image_doc(tagged(&pixels, &gray_profile(&[0x01CD]), ImageFormat::Png), "image/png", (512, 512));
    let settings = json!({
        "output": {"conversion": "destination", "destination": vectorcraft_color::cms::SRGB},
        "compression": {"gray": {"downsample": "bicubic", "ppi": 72, "abovePpi": 100}}
    });
    let written = export_with_image_limits(&d, settings, 512 * 512, 1_200_000);
    assert_eq!(image_sizes(&written.bytes), [(512, 512)], "{:?}", written.warnings);
    assert!(written.warnings.is_empty());
    let samples = image_samples(&written.bytes);
    assert!(samples.len() == 1 && samples[0].len() == 512 * 512 && samples[0].iter().all(|&sample| sample == 0));
}

// The profile moves black into gray, selecting a resize whose workspace exceeds native packing.
#[test]
fn converted_monochrome_levels_reserve_the_selected_gray_resize() {
    let pixels = DynamicImage::ImageLuma8(image::GrayImage::from_pixel(512, 512, image::Luma([0])));
    let profile = gray_profile(&[16_384, 49_151]);
    let parsed = vectorcraft_color::cms::IccProfile::from_bytes(None, &profile).unwrap();
    let mut converted = [0.0; 3];
    parsed.to_srgb_pixels(&[0.0], &mut converted, vectorcraft_color::cms::Intent::RelativeColorimetric).unwrap();
    assert!(converted.iter().all(|&v| v > 0.0 && v < 1.0), "{converted:?}");
    let d = image_doc(tagged(&pixels, &profile, ImageFormat::Png), "image/png", (512, 512));
    let settings = json!({
        "output": {"conversion": "destination", "destination": vectorcraft_color::cms::SRGB},
        "compression": {"gray": {"downsample": "bicubic", "ppi": 72, "abovePpi": 100}}
    });
    let refused = export_with_image_limits(&d, settings.clone(), 512 * 512, 1_100_000);
    assert!(has_budget_warning(&refused, "512 × 512"), "{:?}", refused.warnings);
    assert!(!refused.warnings.iter().any(|w| w.contains("couldn't be decoded")), "{:?}", refused.warnings);
    assert!(image_sizes(&refused.bytes).is_empty());
    let written = export_with_image_limits(&d, settings, 512 * 512, 4_000_000);
    let sizes = image_sizes(&written.bytes);
    assert!(sizes.len() == 1 && sizes[0].0 < 512 && sizes[0].1 < 512, "{sizes:?}");
    let expected = (converted.iter().sum::<f32>() / 3.0 * 255.0).round() as u8;
    let samples = image_samples(&written.bytes);
    assert!(samples.len() == 1 && samples[0].len() == (sizes[0].0 * sizes[0].1) as usize && samples[0].iter().all(|v| v.abs_diff(expected) <= 1));
    assert!(written.warnings.is_empty(), "{:?}", written.warnings);
}

#[test]
fn native_profile_output_does_not_reserve_rgba_encoding() {
    let gray = DynamicImage::ImageLuma8(image::GrayImage::from_pixel(512, 512, image::Luma([90])));
    let rgb = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(512, 512, image::Rgb([60, 120, 200])));
    let cases = [
        (gray, gray_profile(&[0x01CD]), "DeviceGray", 1_200_000, 800_000),
        (rgb, vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::DISPLAY_P3).unwrap().to_vec(), "DeviceRGB", 2_000_000, 1_500_000),
    ];
    for (pixels, profile, space, budget, short) in cases {
        let original = if space == "DeviceGray" { pixels.to_luma8().into_raw() } else { pixels.to_rgb8().into_raw() };
        let png = tagged(&pixels, &profile, ImageFormat::Png);
        let d = image_doc(png.clone(), "image/png", (512, 512));
        let settings = json!({"output": {"conversion": "destination", "destination": vectorcraft_color::cms::SRGB}});
        let written = export_with_image_limits(&d, settings.clone(), 512 * 512, budget);
        let spaces = image_spaces(&written.bytes);
        assert!(spaces.len() == 1 && spaces[0].space == space && spaces[0].bits == 8 && !spaces[0].smask, "{spaces:?}");
        assert!(written.warnings.is_empty(), "{:?}", written.warnings);
        let samples = image_samples(&written.bytes);
        assert!(samples.len() == 1 && samples[0].len() == original.len());
        assert_ne!(samples[0], original);
        let refused = export_with_image_limits(&d, settings.clone(), 512 * 512, short);
        assert!(has_budget_warning(&refused, "512 × 512"));
        assert!(image_sizes(&refused.bytes).is_empty());
        let mut cut = png;
        let at = cut.windows(4).position(|w| w == b"IDAT").unwrap();
        cut.truncate(at + 10);
        let broken = export_with_image_limits(&image_doc(cut, "image/png", (512, 512)), settings, 512 * 512, budget);
        assert!(image_sizes(&broken.bytes).is_empty());
        assert!(broken.warnings.iter().any(|w| w.contains("couldn't be decoded")));
    }
}

#[test]
fn jpeg_copy_is_reserved_before_decoder_construction() {
    for profile in [false, true] {
        let pixels = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(16, 16, image::Rgb([60, 120, 200])));
        let mut jpeg = if profile {
            tagged(&pixels, &vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::SRGB).unwrap(), ImageFormat::Jpeg)
        } else {
            encoded(pixels, ImageFormat::Jpeg)
        };
        jpeg.extend_from_slice(&[0; 8192]);
        let settings = json!({"compression": {"color": {"compression": "zip"}}, "output": {"conversion": "destination", "destination": vectorcraft_color::cms::SRGB}});
        let d = image_doc(jpeg.clone(), "image/jpeg", (16, 16));
        let before = crate::images::TEST_RECODE_CONSTRUCTS.get();
        let refused = export_with_image_limits(&d, settings.clone(), 256, 4096);
        assert_eq!(crate::images::TEST_RECODE_CONSTRUCTS.get(), before);
        assert!(has_budget_warning(&refused, "16 × 16"));
        let written = export_with_image_limits(&d, settings, 256, 256 << 10);
        assert_eq!(image_sizes(&written.bytes), [(16, 16)], "{:?}", written.warnings);
        let kept = export_with_image_limits(&d, json!({}), 256, 1);
        assert!(kept.warnings.is_empty());
        assert_eq!(image_data(&kept.bytes), [jpeg]);
    }
}

// Profile extraction is observed separately from pixel decoding so a late refusal cannot pass.
#[test]
fn tiff_profile_storage_is_reserved_before_extraction() {
    use crate::images::{SourceProfiles, TEST_RECODE_BYTES, TEST_RECODE_PROFILE_READS, decoded_image};
    let pixels = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(16, 16, image::Rgb([60, 120, 200])));
    for len in [600, 1 << 20] {
        let profile = icc_profile(b"RGB ", len);
        let bytes = tagged(&pixels, &profile, ImageFormat::Tiff);
        assert_eq!(vectorcraft_doc::cmyk::tiff_icc_profile_len(&bytes), Some(len as u64));
        let d = image_doc(bytes.clone(), "image/tiff", (16, 16));
        let before = TEST_RECODE_PROFILE_READS.get();
        let report = export_with_image_limits(&d, json!({}), 256, 512 << 10);
        if len > 512 << 10 {
            assert!(has_budget_warning(&report, "16 × 16"));
            assert_eq!(TEST_RECODE_PROFILE_READS.get(), before);
        } else {
            assert_eq!(image_spaces(&report.bytes)[0].icc.as_deref(), Some(profile.as_slice()));
        }
        let before = TEST_RECODE_PROFILE_READS.get();
        let old = TEST_RECODE_BYTES.replace(512 << 10);
        let fallback = decoded_image(&bytes, false, true, SourceProfiles::Keep);
        let remaining = TEST_RECODE_BYTES.replace(old);
        assert_eq!(remaining, 512 << 10);
        assert_eq!(fallback.is_some(), len < 512 << 10);
        if len > 512 << 10 {
            assert_eq!(TEST_RECODE_PROFILE_READS.get(), before);
        }
    }
    // Missing and malformed profiles leave the pixels writable without retaining a profile.
    for bytes in [encoded(pixels.clone(), ImageFormat::Tiff), tagged(&pixels, &[0; 32], ImageFormat::Tiff)] {
        let report = export_with_image_limits(&image_doc(bytes, "image/tiff", (16, 16)), json!({}), 256, 512 << 10);
        assert_eq!(image_sizes(&report.bytes), [(16, 16)]);
        assert!(image_spaces(&report.bytes)[0].icc.is_none());
    }
}

#[test]
fn discarded_profiles_are_not_extracted_unless_conversion_needs_them() {
    let pixels = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(16, 16, image::Rgb([60, 120, 200])));
    let profile = icc_profile(b"RGB ", 1 << 20);
    let d = image_doc(tagged(&pixels, &profile, ImageFormat::Png), "image/png", (16, 16));
    for output in [
        json!({"profiles": "none"}),
        json!({"profiles": "none", "conversion": "destination", "destination": vectorcraft_color::cms::SRGB}),
        json!({}),
    ] {
        let converts = output.get("conversion").is_some();
        let retains = output.get("profiles").is_none();
        let settings = json!({"output": output, "compression": {"color": {"compression": "zip"}}});
        let report = export_with_image_limits(&d, settings.clone(), 64, 600 << 10);
        if converts || retains {
            assert!(has_budget_warning(&report, "16 × 16"));
        } else {
            assert_eq!(image_sizes(&report.bytes), [(8, 8)]);
            assert_eq!(image_samples(&report.bytes), [[60, 120, 200].repeat(8 * 8)]);
            assert!(image_spaces(&report.bytes)[0].icc.is_none());
        }
        let fits = export_with_image_limits(&d, settings, 64, 16 << 20);
        assert_eq!(image_sizes(&fits.bytes), [(8, 8)]);
    }
}

#[test]
fn destination_conversion_does_not_reserve_native_packing() {
    let pixels = DynamicImage::ImageRgb16(image::ImageBuffer::from_pixel(512, 512, image::Rgb([16000, 32000, 50000])));
    let d = image_doc(tagged(&pixels, &icc_profile(b"GRAY", 600), ImageFormat::Png), "image/png", (512, 512));
    let settings = |conversion: bool| json!({"compatibility": "1.7", "output": {"profiles": "none", "conversion": if conversion { "destination" } else { "none" }, "destination": vectorcraft_color::cms::WIDE_GAMUT_RGB}, "compression": {"color": {"compression": "zip", "downsample": "none"}}});
    let converted = export_with_image_limits(&d, settings(true), 512 * 512, 3_000_000);
    assert_eq!(image_sizes(&converted.bytes), [(512, 512)], "{:?}", converted.warnings);
    assert_eq!(image_spaces(&converted.bytes)[0].bits, 8);
    let native = export_with_image_limits(&d, settings(false), 512 * 512, 3_000_000);
    assert!(has_budget_warning(&native, "512 × 512"));
    let fits = export_with_image_limits(&d, settings(false), 512 * 512, 5_000_000);
    assert_eq!(image_spaces(&fits.bytes)[0].bits, 16);
    let refused = export_with_image_limits(&d, settings(true), 512 * 512, 2_000_000);
    assert!(has_budget_warning(&refused, "512 × 512"));
}

#[test]
fn jpeg_metadata_is_reserved_before_decoder_construction() {
    use crate::images::{SourceProfiles, TEST_RECODE_BYTES, TEST_RECODE_CONSTRUCTS, decoded_image};
    let pixels = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(16, 16, image::Rgb([60, 120, 200])));
    for prefix in [b"Exif\0\0".as_slice(), b"http://ns.adobe.com/xap/1.0/\0".as_slice()] {
        let plain = encoded(pixels.clone(), ImageFormat::Jpeg);
        let mut bytes = plain[..2].to_vec();
        let mut payload = prefix.to_vec();
        payload.resize(60 << 10, 0);
        bytes.extend_from_slice(&[0xff, 0xe1]);
        bytes.extend_from_slice(&u16::try_from(payload.len() + 2).unwrap().to_be_bytes());
        bytes.extend_from_slice(&payload);
        bytes.extend_from_slice(&plain[2..]);
        let d = image_doc(bytes.clone(), "image/jpeg", (16, 16));
        let settings = json!({"compression": {"color": {"compression": "zip"}}});
        let before = TEST_RECODE_CONSTRUCTS.get();
        let budget = bytes.len() as u64 + 4096;
        let refused = export_with_image_limits(&d, settings.clone(), 256, budget);
        assert!(has_budget_warning(&refused, "16 × 16"));
        assert_eq!(TEST_RECODE_CONSTRUCTS.get(), before);
        let old = TEST_RECODE_BYTES.replace(budget);
        assert!(decoded_image(&bytes, false, true, SourceProfiles::Keep).is_none());
        assert_eq!(TEST_RECODE_BYTES.replace(old), budget);
        assert_eq!(TEST_RECODE_CONSTRUCTS.get(), before);
        let fits = export_with_image_limits(&d, settings, 256, 512 << 10);
        assert_eq!(image_sizes(&fits.bytes), [(16, 16)]);
        let kept = export_with_image_limits(&d, json!({}), 256, 1);
        assert_eq!(image_data(&kept.bytes), [bytes.clone()]);
        // A valid metadata payload does not turn a bad scan into a successful decode.
        let scan = bytes.windows(2).position(|w| w == [0xff, 0xda]).unwrap();
        bytes[scan + 5] = 9;
        assert!(image::load_from_memory(&bytes).is_err());
        let old = TEST_RECODE_BYTES.replace(512 << 10);
        assert!(decoded_image(&bytes, false, true, SourceProfiles::Keep).is_none());
        assert_eq!(TEST_RECODE_BYTES.replace(old), 512 << 10);
    }
}

#[test]
fn jpeg_metadata_between_progressive_scans_shares_the_budget() {
    use crate::images::TEST_RECODE_CONSTRUCTS;
    let pixels = [60, 120, 200].repeat(16 * 16);
    let mut jpeg = Vec::new();
    let mut encoder = jpeg_encoder::Encoder::new(&mut jpeg, 90);
    encoder.set_progressive(true);
    encoder.encode(&pixels, 16, 16, jpeg_encoder::ColorType::Rgb).unwrap();
    let second_scan = jpeg.windows(2).enumerate().filter(|(_, w)| *w == [0xff, 0xda]).nth(1).unwrap().0;
    let mut metadata = vec![0xff, 0xe1];
    metadata.extend_from_slice(&(60u16 << 10).to_be_bytes());
    metadata.extend_from_slice(b"Exif\0\0");
    metadata.resize(2 + (60 << 10), 0);
    jpeg.splice(second_scan..second_scan, metadata);
    assert!(image::load_from_memory(&jpeg).is_ok());
    let settings = json!({"compression": {"color": {"compression": "zip"}}});
    let d = image_doc(jpeg.clone(), "image/jpeg", (16, 16));
    let before = TEST_RECODE_CONSTRUCTS.get();
    let refused = export_with_image_limits(&d, settings.clone(), 256, jpeg.len() as u64 + 16_000);
    assert!(has_budget_warning(&refused, "16 × 16"));
    assert_eq!(TEST_RECODE_CONSTRUCTS.get(), before);
    let fits = export_with_image_limits(&d, settings.clone(), 256, 512 << 10);
    assert_eq!(image_sizes(&fits.bytes), [(16, 16)]);
    // A file that ends in the segment between the scans has the picture of its first scan: the
    // brightness, 0.299 × 60 + 0.587 × 120 + 0.114 × 200 = 111, without the color differences.
    jpeg.truncate(second_scan + 8);
    let partial = export_with_image_limits(&image_doc(jpeg.clone(), "image/jpeg", (16, 16)), settings.clone(), 256, 512 << 10);
    assert_eq!(image_sizes(&partial.bytes), [(16, 16)], "{:?}", partial.warnings);
    let samples = image_samples(&partial.bytes);
    assert_eq!(samples.iter().map(Vec::len).collect::<Vec<_>>(), [16 * 16], "one gray picture");
    assert!(samples[0].iter().all(|v| v.abs_diff(111) <= 2), "{:?}", samples[0]);
    // A file that ends in the header of its first scan has no picture, and the budget is not why.
    let first_scan = jpeg.windows(2).position(|w| w == [0xff, 0xda]).unwrap();
    jpeg.truncate(first_scan + 5);
    let broken = export_with_image_limits(&image_doc(jpeg, "image/jpeg", (16, 16)), settings, 256, 512 << 10);
    assert!(image_sizes(&broken.bytes).is_empty());
    assert!(!has_budget_warning(&broken, "16 × 16"), "{:?}", broken.warnings);
}

#[test]
fn png_scanline_storage_is_reserved_before_decoder_construction() {
    let mut png = declared_png(400_000_000, 1);
    png[25] = 2;
    let mut crc = flate2::Crc::new();
    crc.update(&png[12..29]);
    png[29..33].copy_from_slice(&crc.sum().to_be_bytes());
    let d = image_doc(png, "image/png", (400_000_000, 1));
    let before = crate::images::TEST_RECODE_CONSTRUCTS.get();
    let refused = export_with_image_limits(&d, json!({}), 64, 2 << 30);
    assert_eq!(crate::images::TEST_RECODE_CONSTRUCTS.get(), before);
    assert!(has_budget_warning(&refused, "400000000 × 1"));
    assert!(image_sizes(&refused.bytes).is_empty());
    let small = image_doc(rgb_image(16, ImageFormat::Png), "image/png", (16, 16));
    let written = export_with_image_limits(&small, json!({}), 64, 1 << 20);
    assert_eq!(image_sizes(&written.bytes), [(8, 8)], "{:?}", written.warnings);
}

#[test]
fn corrupt_optional_png_profiles_do_not_skip_image_processing() {
    let pixels = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(16, 16, image::Rgb([60, 120, 200])));
    let plain = encoded(pixels.clone(), ImageFormat::Png);
    for corruption in ["header", "zlib checksum", "chunk CRC"] {
        let mut png = tagged(&pixels, &icc_profile(b"RGB ", 600), ImageFormat::Png);
        let kind = png.windows(4).position(|w| w == b"iCCP").unwrap();
        let len = u32::from_be_bytes(png[kind - 4..kind].try_into().unwrap()) as usize;
        let end = kind + 4 + len;
        let name = png[kind + 4..end].iter().position(|&b| b == 0).unwrap();
        if corruption == "zlib checksum" {
            png[end - 1] ^= 1; // A bad zlib checksum after otherwise valid profile bytes.
        } else if corruption == "header" {
            png[kind + 4 + name + 2] = 0; // An invalid zlib header.
        }
        let mut crc = flate2::Crc::new();
        crc.update(&png[kind..end]);
        png[end..end + 4].copy_from_slice(&crc.sum().to_be_bytes());
        if corruption == "chunk CRC" {
            png[end] ^= 1;
        }
        assert!(image::load_from_memory(&png).is_ok(), "pixels remain decodable");
        assert!(crate::images::decoded_image(&png, false, true, crate::images::SourceProfiles::Keep).is_some(), "fallback decoding");
        let corrupt = image_doc(png, "image/png", (16, 16));
        let untagged = image_doc(plain.clone(), "image/png", (16, 16));
        for (settings, limit) in [
            (json!({"compression": {"color": {"compression": "jpeg"}}}), 256),
            (json!({"compression": {"color": {"downsample": "bicubic", "ppi": 9, "abovePpi": 12, "compression": "zip"}}}), 256),
            (json!({}), 64),
        ] {
            let expected = export_with_image_limits(&untagged, settings.clone(), limit, 1 << 20);
            let actual = export_with_image_limits(&corrupt, settings, limit, 1 << 20);
            assert_eq!(image_sizes(&actual.bytes), image_sizes(&expected.bytes), "corruption={corruption}, limit={limit}: {:?}", actual.warnings);
            assert_eq!(image_spaces(&actual.bytes), image_spaces(&expected.bytes));
            assert_eq!(image_data(&actual.bytes), image_data(&expected.bytes));
        }
    }
}

#[test]
fn png_transparency_preflight_ignores_chunks_with_bad_crcs() {
    for valid in [true, false] {
        let pixels = image::RgbImage::from_fn(8, 8, |_, y| image::Rgb([if y < 4 { 60 } else { 70 }, 120, 200]));
        let mut png = encoded(pixels.into(), ImageFormat::Png);
        let mut chunk = Vec::from(6u32.to_be_bytes());
        chunk.extend_from_slice(b"tRNS");
        chunk.extend_from_slice(&[0, 60, 0, 120, 0, 200]);
        let mut crc = flate2::Crc::new();
        crc.update(&chunk[4..]);
        chunk.extend_from_slice(&(crc.sum() ^ u32::from(!valid)).to_be_bytes());
        png.splice(33..33, chunk);
        assert_eq!(image::load_from_memory(&png).unwrap().color().has_alpha(), valid);
        let report = export_with_image_limits(&image_doc(png, "image/png", (8, 8)), json!({}), 16, 1 << 20);
        let spaces = image_spaces(&report.bytes);
        assert!(spaces.len() == 1 && spaces[0].space == "DeviceRGB", "{spaces:?}");
        assert_eq!(spaces[0].smask, valid);
        // A valid transparency chunk writes both color samples and a soft-mask image.
        let expected = if valid { vec![(4, 4), (4, 4)] } else { vec![(4, 4)] };
        assert_eq!(image_sizes(&report.bytes), expected);
        assert!(!has_budget_warning(&report, "8 × 8"));
    }
}

#[test]
fn an_oversized_optional_png_profile_is_discarded_without_refusing_pixels() {
    let pixels = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(8, 8, image::Rgb([60, 120, 200])));
    let profile = icc_profile(b"RGB ", crate::images::MAX_ICC + 1);
    let d = image_doc(tagged(&pixels, &profile, ImageFormat::Png), "image/png", (8, 8));
    let plain = image_doc(encoded(pixels, ImageFormat::Png), "image/png", (8, 8));
    for profiles in ["all", "none"] {
        let settings = json!({"output": {"profiles": profiles}});
        // Equality must classify MAX_ICC, rather than the budget, as the limiting cap.
        for budget in [2 << 20, 4 * crate::images::MAX_ICC as u64 + 8 * 8 * 3, 80 << 20] {
            let expected = export_with_image_limits(&plain, settings.clone(), 16, budget);
            let actual = export_with_image_limits(&d, settings.clone(), 16, budget);
            assert_eq!(image_sizes(&actual.bytes), [(4, 4)], "{:?}", actual.warnings);
            assert_eq!(image_spaces(&actual.bytes), image_spaces(&expected.bytes));
            assert_eq!(image_data(&actual.bytes), image_data(&expected.bytes));
            assert!(!has_budget_warning(&actual, "8 × 8"));
        }
    }
}

/// `img` with an ICC profile in the file's own storage: a TIFF tag, a WebP chunk or a GIF
/// application extension.
fn stored_profile(img: &DynamicImage, icc: &[u8], format: ImageFormat) -> Vec<u8> {
    match format {
        ImageFormat::WebP => {
            use image::ImageEncoder as _;
            let mut out = Vec::new();
            let mut enc = image::codecs::webp::WebPEncoder::new_lossless(&mut out);
            enc.set_icc_profile(icc.to_vec()).unwrap();
            img.write_with_encoder(enc).unwrap();
            out
        }
        ImageFormat::Gif => {
            let mut out = encoded(img.to_rgba8().into(), format);
            let palette = if out[10] & 0x80 == 0 { 0 } else { 3 << ((out[10] & 7) + 1) };
            let blocks = icc.chunks(255).flat_map(|c| [&[c.len() as u8], c].concat());
            let extension: Vec<u8> = b"\x21\xff\x0bICCRGBG1012".iter().copied().chain(blocks).chain([0]).collect();
            out.splice(13 + palette..13 + palette, extension);
            out
        }
        _ => tagged(img, icc, format),
    }
}

#[test]
fn stored_profiles_are_reserved_before_they_are_read() {
    use crate::images::{SourceProfiles, TEST_RECODE_BYTES, TEST_RECODE_CONSTRUCTS, decoded_image, source_icc};
    let pixels = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(8, 8, image::Rgb([60, 120, 200])));
    let profile = icc_profile(b"RGB ", 1 << 20);
    for (format, mime) in [(ImageFormat::Tiff, "image/tiff"), (ImageFormat::WebP, "image/webp"), (ImageFormat::Gif, "image/gif")] {
        let bytes = stored_profile(&pixels, &profile, format);
        assert_eq!(source_icc(&bytes).as_ref(), Some(&profile), "{mime}");
        let d = image_doc(bytes.clone(), mime, (8, 8));
        let before = TEST_RECODE_CONSTRUCTS.get();
        let refused = export_with_image_limits(&d, json!({}), 16, 512 << 10);
        assert!(has_budget_warning(&refused, "8 × 8"), "{mime}: {:?}", refused.warnings);
        let old = TEST_RECODE_BYTES.replace(512 << 10);
        let fallback = decoded_image(&bytes, false, true, SourceProfiles::Keep);
        assert_eq!(TEST_RECODE_BYTES.replace(old), 512 << 10, "{mime}: the reservations are released");
        assert!(fallback.is_none(), "{mime}");
        assert_eq!(TEST_RECODE_CONSTRUCTS.get(), before, "{mime}: the profile is not read");

        let written = export_with_image_limits(&d, json!({}), 16, 8 << 20);
        let spaces = image_spaces(&written.bytes);
        assert!(spaces.len() == 1 && spaces[0].icc.as_ref() == Some(&profile), "{mime}: {:?}", written.warnings);
        let old = TEST_RECODE_BYTES.replace(8 << 20);
        let fallback = decoded_image(&bytes, false, true, SourceProfiles::Keep);
        TEST_RECODE_BYTES.set(old);
        assert!(fallback.is_some(), "{mime}");
    }
    // A TIFF tag that declares more bytes than the file holds takes no room from the pixels.
    let mut tiff = tagged(&pixels, &icc_profile(b"RGB ", 600), ImageFormat::Tiff);
    let entry = tiff.windows(8).position(|w| w[..2] == 34_675u16.to_le_bytes() && w[4..] == 600u32.to_le_bytes()).unwrap();
    assert_eq!(vectorcraft_doc::cmyk::tiff_icc_profile_len(&tiff), Some(600));
    tiff[entry + 4..entry + 8].copy_from_slice(&(8u32 << 20).to_le_bytes());
    let written = export_with_image_limits(&image_doc(tiff, "image/tiff", (8, 8)), json!({}), 16, 512 << 10);
    let spaces = image_spaces(&written.bytes);
    assert!(spaces.len() == 1 && spaces[0].icc.is_none() && !has_budget_warning(&written, "8 × 8"), "{:?}", written.warnings);
}

#[test]
fn a_profile_the_export_does_not_use_is_not_read() {
    use vectorcraft_color::cms::SRGB;
    let pixels = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(8, 8, image::Rgb([60, 120, 200])));
    let profile = icc_profile(b"RGB ", 1 << 20);
    let mime = "image/tiff";
    let d = image_doc(tagged(&pixels, &profile, ImageFormat::Tiff), mime, (8, 8));
    // The limits leave room for the pixels but not for the profile.
    let removed = json!({"output": {"profiles": "none"}, "compression": {"color": {"downsample": "average", "ppi": 36, "abovePpi": 40}}});
    for limit in [64, 16] {
        let written = export_with_image_limits(&d, removed.clone(), limit, 600 << 10);
        let spaces = image_spaces(&written.bytes);
        assert!(spaces.len() == 1 && spaces[0].icc.is_none(), "{mime}, {limit}: {:?}", written.warnings);
        assert!(!has_budget_warning(&written, "8 × 8"));
    }
    // Kept, or converted from, the profile is read within the budget, whether or not it is written.
    for output in [json!({"profiles": "all"}), json!({"profiles": "none", "conversion": "destination", "destination": SRGB})] {
        let refused = export_with_image_limits(&d, json!({"output": output}), 16, 600 << 10);
        assert!(has_budget_warning(&refused, "8 × 8"), "{mime}, {output}: {:?}", refused.warnings);
        assert!(image_sizes(&refused.bytes).is_empty());
    }
    // A profile of another color space is not used either, and takes no room from the pixels.
    let d = image_doc(tagged(&pixels, &icc_profile(b"GRAY", 1 << 20), ImageFormat::Tiff), "image/tiff", (8, 8));
    let written = export_with_image_limits(&d, json!({}), 16, (2 << 20) + 2048);
    let spaces = image_spaces(&written.bytes);
    assert!(spaces.len() == 1 && spaces[0].icc.is_none(), "{:?}", written.warnings);
}

/// The text, EXIF and compressed profile a PNG carries are buffered by its decoder within the
/// image's budget: larger than the decoder's own storage, they don't leave the pixels out.
#[test]
fn png_metadata_shares_the_budget_without_refusing_pixels() {
    let plain = rgb_image(8, ImageFormat::Png);
    let settings = json!({"compression": {"color": {"compression": "jpeg"}}});
    let expected = export_with_image_limits(&image_doc(plain.clone(), "image/png", (8, 8)), settings.clone(), 64, 1 << 20);
    let chunks = [(b"tEXt", "Comment\0"), (b"zTXt", "Comment\0\0"), (b"iTXt", "Comment\0\0\0\0\0"), (b"eXIf", "MM\0*"), (b"iCCP", "icc\0\0")];
    for (kind, start) in chunks {
        let mut data = start.as_bytes().to_vec();
        data.resize(1 << 20, b'a');
        let mut chunk = (data.len() as u32).to_be_bytes().to_vec();
        chunk.extend_from_slice(kind);
        chunk.extend_from_slice(&data);
        let mut crc = flate2::Crc::new();
        crc.update(&chunk[4..]);
        chunk.extend_from_slice(&crc.sum().to_be_bytes());
        let mut png = plain.clone();
        png.splice(33..33, chunk);
        let what = String::from_utf8_lossy(kind);
        let d = image_doc(png, "image/png", (8, 8));
        let written = export_with_image_limits(&d, settings.clone(), 64, 16 << 20);
        assert_eq!(image_data(&written.bytes), image_data(&expected.bytes), "{what}: {:?}", written.warnings);
        assert_eq!(image_sizes(&written.bytes), [(8, 8)], "{what}");
        let before = crate::images::TEST_RECODE_CONSTRUCTS.get();
        let refused = export_with_image_limits(&d, settings.clone(), 64, 2 << 20);
        assert!(has_budget_warning(&refused, "8 × 8"), "{what}: {:?}", refused.warnings);
        assert_eq!(crate::images::TEST_RECODE_CONSTRUCTS.get(), before, "{what}");
    }
}

/// The lossless decoder holds opaque pixels as RGBA besides its RGB output, and its transforms:
/// 300,000 bytes for 100,000 pixels, and 500,000 more. Pixels with alpha are written in place.
#[test]
fn webp_decoder_pixels_are_reserved_before_decoding() {
    let settings = json!({"compression": {"color": {"downsample": "average", "ppi": 72, "abovePpi": 72}}});
    let opaque = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(400, 250, image::Rgb([60, 120, 200])));
    let clear = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(400, 250, image::Rgba([60, 120, 200, 90])));
    for (pixels, short, budget) in [(opaque, 750_000, 900_000), (clear, 450_000, 650_000)] {
        let d = image_doc(encoded(pixels, ImageFormat::WebP), "image/webp", (400, 250));
        let decodes = crate::images::TEST_RECODE_DECODES.get();
        let refused = export_with_image_limits(&d, settings.clone(), 100_000, short);
        assert!(has_budget_warning(&refused, "400 × 250"), "{short}: {:?}", refused.warnings);
        assert_eq!(crate::images::TEST_RECODE_DECODES.get(), decodes, "{short}");
        let written = export_with_image_limits(&d, settings.clone(), 100_000, budget);
        assert_eq!(image_spaces(&written.bytes).len(), 1, "{budget}: {:?}", written.warnings);
        assert_eq!(image_sizes(&written.bytes)[0].0, 72, "{budget}");
        assert!(written.warnings.is_empty(), "{budget}: {:?}", written.warnings);
    }
}

/// A wide, low image makes the decoder's rows of MCUs cost more than its pixels.
#[test]
fn jpeg_row_buffers_are_reserved_before_decoder_construction() {
    use jpeg_encoder::SamplingFactor;
    let settings = json!({"compression": {"color": {"compression": "zip"}}});
    // Two bytes a sample: three block rows of 4096 samples; with 2 × 2 sampling more, for the
    // rows it enlarges.
    for (sampling, rows) in [(SamplingFactor::F_1_1, 196_608), (SamplingFactor::F_2_2, 1_015_808)] {
        let mut jpeg = Vec::new();
        let mut encoder = jpeg_encoder::Encoder::new(&mut jpeg, 90);
        encoder.set_sampling_factor(sampling);
        encoder.encode(&[60, 120, 200].repeat(4096), 4096, 1, jpeg_encoder::ColorType::Rgb).unwrap();
        let d = image_doc(jpeg, "image/jpeg", (4096, 1));
        let before = crate::images::TEST_RECODE_CONSTRUCTS.get();
        let refused = export_with_image_limits(&d, settings.clone(), 4096, rows);
        assert!(has_budget_warning(&refused, "4096 × 1"), "{rows}: {:?}", refused.warnings);
        assert_eq!(crate::images::TEST_RECODE_CONSTRUCTS.get(), before);
        let written = export_with_image_limits(&d, settings.clone(), 4096, rows + (128 << 10));
        assert_eq!(image_sizes(&written.bytes), [(4096, 1)], "{rows}: {:?}", written.warnings);
    }
}

#[test]
fn jpeg_metadata_copies_are_reserved_before_decoder_construction() {
    let jpeg = |progressive: bool| {
        let mut out = Vec::new();
        let mut encoder = jpeg_encoder::Encoder::new(&mut out, 90);
        encoder.set_progressive(progressive);
        encoder.encode(&[60, 120, 200].repeat(16 * 16), 16, 16, jpeg_encoder::ColorType::Rgb).unwrap();
        out
    };
    // `jpeg` with a 60,000-byte segment of `marker` that starts with `prefix`, at `at`.
    let with_segment = |mut jpeg: Vec<u8>, at: usize, marker: u8, prefix: &[u8]| {
        let mut segment = vec![0xff, marker];
        segment.extend_from_slice(&60_002u16.to_be_bytes());
        segment.extend_from_slice(prefix);
        segment.resize(60_004, 1);
        jpeg.splice(at..at, segment);
        assert!(image::load_from_memory(&jpeg).is_ok());
        jpeg
    };
    let settings = json!({"compression": {"color": {"compression": "zip"}}});
    let first_scan = |jpeg: &[u8]| jpeg.windows(2).position(|w| w == [0xff, 0xda]).unwrap();
    let second_scan = |jpeg: &[u8]| jpeg.windows(2).rposition(|w| w == [0xff, 0xda]).unwrap();
    // One copy of each, two of an extended XMP part, and none of a segment the decoder skips.
    let plain = jpeg(false);
    let progressive = jpeg(true);
    assert!(second_scan(&progressive) > first_scan(&progressive));
    let cases = [
        ("EXIF", with_segment(plain.clone(), 2, 0xe1, b"Exif\0\0"), 1),
        ("XMP", with_segment(plain.clone(), 2, 0xe1, b"http://ns.adobe.com/xap/1.0/\0"), 1),
        ("extended XMP", with_segment(plain.clone(), 2, 0xe1, b"http://ns.adobe.com/xmp/extension/\0"), 2),
        ("gain map", with_segment(plain.clone(), 2, 0xe2, b"urn:iso:std:iso:ts:21496:-1\0"), 1),
        ("multi-picture", with_segment(plain.clone(), 2, 0xe2, b"MPF\0"), 1),
        ("Photoshop", with_segment(plain.clone(), 2, 0xed, b"Photoshop 3.0\0"), 1),
        ("unknown APP1", with_segment(plain.clone(), 2, 0xe1, b"other"), 0),
        ("unknown APP13", with_segment(plain.clone(), 2, 0xed, b"other"), 0),
        // Each EXIF segment replaces the last, so two are held at most; gain maps are all kept.
        ("four EXIF", (0..4).fold(plain.clone(), |jpeg, _| with_segment(jpeg, 2, 0xe1, b"Exif\0\0")), 2),
        ("four gain maps", (0..4).fold(plain.clone(), |jpeg, _| with_segment(jpeg, 2, 0xe2, b"urn:iso:std:iso:ts:21496:-1\0")), 4),
        ("after the frame", with_segment(plain.clone(), first_scan(&plain), 0xe1, b"Exif\0\0"), 1),
        ("between scans", with_segment(progressive.clone(), second_scan(&progressive), 0xe1, b"Exif\0\0"), 1),
    ];
    for (what, bytes, copies) in cases {
        let coefficients = if what == "between scans" { 16 * 3 * 136 } else { 0 };
        let base = bytes.len() as u64 + coefficients + 4096;
        let d = image_doc(bytes.clone(), "image/jpeg", (16, 16));
        if copies > 0 {
            let before = crate::images::TEST_RECODE_CONSTRUCTS.get();
            let refused = export_with_image_limits(&d, settings.clone(), 256, base + 60_000 * (copies - 1));
            assert!(has_budget_warning(&refused, "16 × 16"), "{what}: {:?}", refused.warnings);
            assert!(image_sizes(&refused.bytes).is_empty());
            assert_eq!(crate::images::TEST_RECODE_CONSTRUCTS.get(), before, "{what}");
        }
        let written = export_with_image_limits(&d, settings.clone(), 256, base + 60_000 * copies);
        assert_eq!(image_sizes(&written.bytes), [(16, 16)], "{what}: {:?}", written.warnings);
        // Compressed pass-through needs no decoder.
        let kept = export_with_image_limits(&d, json!({}), 256, 1);
        assert!(kept.warnings.is_empty() && image_data(&kept.bytes) == [bytes], "{what}");
    }
}

#[test]
fn sequential_jpeg_scans_share_the_coefficient_budget() {
    let mut jpeg = Vec::new();
    let mut encoder = jpeg_encoder::Encoder::new(&mut jpeg, 90);
    encoder.set_sampling_factor(jpeg_encoder::SamplingFactor::F_4_1);
    encoder.encode(&[60, 120, 200].repeat(16 * 16), 16, 16, jpeg_encoder::ColorType::Rgb).unwrap();
    let scan = jpeg.windows(2).position(|w| w == [0xff, 0xda]).unwrap();
    assert!(jpeg[scan + 4] < 3, "the first scan does not contain every component");
    assert!(image::load_from_memory(&jpeg).is_ok());
    let settings = json!({"compression": {"color": {"compression": "zip"}}});
    let d = image_doc(jpeg.clone(), "image/jpeg", (16, 16));
    // The coefficients take 16 blocks × 3 × 256 bytes, which is four bytes a coefficient. The second
    // budget has room for two bytes a coefficient beside the pixels and the row buffers.
    for budget in [4096, jpeg.len() as u64 + 14_000] {
        let before = crate::images::TEST_RECODE_CONSTRUCTS.get();
        let refused = export_with_image_limits(&d, settings.clone(), 256, budget);
        assert!(has_budget_warning(&refused, "16 × 16"), "{budget}: {:?}", refused.warnings);
        assert!(image_sizes(&refused.bytes).is_empty(), "{budget}");
        assert_eq!(crate::images::TEST_RECODE_CONSTRUCTS.get(), before, "{budget}");
    }
    let written = export_with_image_limits(&d, settings.clone(), 256, 32 << 10);
    assert_eq!(image_sizes(&written.bytes), [(16, 16)], "{:?}", written.warnings);
    jpeg.truncate(scan + 5);
    let broken = export_with_image_limits(&image_doc(jpeg, "image/jpeg", (16, 16)), settings, 64, 32 << 10);
    assert!(image_sizes(&broken.bytes).is_empty());
    assert!(!has_budget_warning(&broken, "16 × 16"));
    assert!(!broken.warnings.is_empty());
}

#[test]
fn a_fitted_unreadable_profile_does_not_claim_to_be_retained() {
    let png =
        tagged(&DynamicImage::ImageRgb8(image::RgbImage::from_pixel(8, 8, image::Rgb([60, 120, 200]))), &icc_profile(b"RGB ", 600), ImageFormat::Png);
    let d = image_doc(png, "image/png", (8, 8));
    for profiles in ["none", "all"] {
        let settings = json!({"output": {"conversion": "destination", "destination": vectorcraft_color::cms::SRGB, "profiles": profiles}});
        let written = export_with_image_limits(&d, settings, 16, 1 << 20);
        assert_eq!(image_sizes(&written.bytes), [(4, 4)], "{:?}", written.warnings);
        assert!(written.warnings.iter().any(|w| w.contains("not converted to sRGB")));
        assert!(written.warnings.iter().all(|w| !w.contains("keeps it")));
        if profiles == "none" {
            let spaces = image_spaces(&written.bytes);
            assert!(spaces.len() == 1 && spaces[0].icc.is_none(), "{spaces:?}");
        }
    }
    // Profile storage shares the allowance, rather than imposing a fixed metadata cap.
    let profile = icc_profile(b"RGB ", 1 << 20);
    let pixels = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(8, 8, image::Rgb([60, 120, 200])));
    let settings = json!({"output": {"conversion": "destination", "destination": vectorcraft_color::cms::SRGB, "profiles": "none"}});
    for (format, mime, budget) in [(ImageFormat::Png, "image/png", 1 << 20), (ImageFormat::Jpeg, "image/jpeg", 2 << 20)] {
        let d = image_doc(tagged(&pixels, &profile, format), mime, (8, 8));
        let before = crate::images::TEST_RECODE_CONSTRUCTS.get();
        let refused = export_with_image_limits(&d, settings.clone(), 16, budget);
        assert!(has_budget_warning(&refused, "8 × 8"));
        assert_eq!(crate::images::TEST_RECODE_CONSTRUCTS.get(), before);
        let decodes = crate::images::TEST_RECODE_DECODES.get();
        let packed_profile = export_with_image_limits(&d, settings.clone(), 16, 7 << 19);
        assert!(has_budget_warning(&packed_profile, "8 × 8"));
        assert_eq!(crate::images::TEST_RECODE_DECODES.get(), decodes);
        let written = export_with_image_limits(&d, settings.clone(), 16, 8 << 20);
        assert_eq!(image_sizes(&written.bytes), [(4, 4)], "{:?}", written.warnings);
        assert!(written.warnings.iter().any(|w| w.contains("not converted to sRGB")));
    }
}

/// When the Output settings convert colors, a color image beyond the decode allowance can't be
/// kept as it is: it is unconverted, and so is one whose header can't be read. A color image
/// whose pixel data can't be read (tagged with an ICC profile it is converted from or not) can't
/// be written in its own colors either, and is kept as it is, as is a grey one, whose pixels
/// aren't converted, and any image without a conversion.
#[test]
fn a_color_image_beyond_the_allowance_for_a_conversion_is_unconverted() {
    use vectorcraft_color::cms::{DISPLAY_P3, GENERIC_CMYK, icc_bytes};
    let d = doc(encoded(colour(), ImageFormat::Png), "image/png");
    let settings: PdfSettings = serde_json::from_value(json!({"output": {"conversion": "destination", "destination": GENERIC_CMYK}})).unwrap();
    let out = crate::output::ColorOut::new(&d, &settings).unwrap();
    assert!(out.pixels().is_some());
    let then = out.converts_tagged_pixels().then_some(&out);
    let grey = out.converts_grey_images();
    let to_srgb = out.image_srgb_intent().map(|intent| crate::images::ToSrgb { intent, sixteen_bit: false, then, grey });
    assert!(to_srgb.is_some());
    let c: CompressionSettings = serde_json::from_value(json!({})).unwrap();
    let half = |mut bytes: Vec<u8>| {
        bytes.truncate(bytes.len() / 2);
        bytes
    };
    let cut = |img: DynamicImage| half(encoded(img, ImageFormat::Png));
    let mut p3 = icc_bytes(DISPLAY_P3).unwrap().to_vec();
    p3[8..12].copy_from_slice(&[4, 0x20, 0, 0]);
    // `declared_png`'s header declaring RGB pixels (color type 2), with the IHDR chunk's CRC
    // written again.
    let mut rgb_declared = declared_png(60_000, 60_000);
    rgb_declared[25] = 2;
    let mut crc = flate2::Crc::new();
    crc.update(&rgb_declared[12..29]);
    rgb_declared[29..33].copy_from_slice(&crc.sum().to_be_bytes());
    let cases = [
        ("RGB declaring more than the allowance", rgb_declared, true),
        ("RGB", cut(colour()), false),
        ("tagged RGB", half(tagged(&colour(), &p3, ImageFormat::Png)), false),
        ("unreadable", vec![1, 2, 3], true),
        ("grey", cut(colour().grayscale()), false),
        ("grey declaring more than the allowance", declared_png(60_000, 60_000), false),
    ];
    for (what, bytes, unconverted) in cases {
        let bytes: std::sync::Arc<Vec<u8>> = bytes.into();
        let r = crate::images::recode(
            &bytes,
            (72.0, 72.0),
            &c,
            false,
            out.pixels(),
            crate::images::ImageOutput { profiles: crate::images::SourceProfiles::Keep, to_srgb, sixteen_bit: true, keeps_rgb: false },
        );
        assert!(r.image.is_none(), "{what}");
        assert_eq!(r.unconverted, unconverted, "{what}");
        assert!(
            !crate::images::recode(
                &bytes,
                (72.0, 72.0),
                &c,
                false,
                None,
                crate::images::ImageOutput { profiles: crate::images::SourceProfiles::Keep, to_srgb: None, sixteen_bit: true, keeps_rgb: false }
            )
            .unconverted,
            "{what}, no conversion"
        );
    }
}

/// A version 2.1 display ICC profile for colour space `space` (`RGB ` or `GRAY`), `len` bytes in
/// all, with an empty tag table, every byte after the tag count different from its neighbors.
fn icc_profile(space: &[u8; 4], len: usize) -> Vec<u8> {
    let mut icc: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
    icc[..4].copy_from_slice(&u32::try_from(len).unwrap().to_be_bytes());
    icc[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
    icc[12..16].copy_from_slice(b"mntr");
    icc[16..20].copy_from_slice(space);
    icc[36..40].copy_from_slice(b"acsp");
    icc[128..132].copy_from_slice(&0u32.to_be_bytes());
    icc
}

/// `img` encoded as `format` carrying ICC profile `icc`.
fn tagged(img: &DynamicImage, icc: &[u8], format: ImageFormat) -> Vec<u8> {
    use image::ImageEncoder as _;
    let mut out = Vec::new();
    match format {
        ImageFormat::Tiff => {
            let mut enc = image::codecs::tiff::TiffEncoder::new(Cursor::new(&mut out));
            enc.set_icc_profile(icc.to_vec()).unwrap();
            img.write_with_encoder(enc).unwrap();
        }
        ImageFormat::Jpeg => {
            let mut enc = image::codecs::jpeg::JpegEncoder::new(&mut out);
            enc.set_icc_profile(icc.to_vec()).unwrap();
            img.write_with_encoder(enc).unwrap();
        }
        _ => {
            let mut enc = image::codecs::png::PngEncoder::new(&mut out);
            enc.set_icc_profile(icc.to_vec()).unwrap();
            img.write_with_encoder(enc).unwrap();
        }
    }
    out
}

/// An image XObject as it is written.
#[derive(Debug, PartialEq)]
struct Written {
    /// Its colour space's name: `ICCBased` for an ICC-based one.
    space: String,
    /// The profile an ICC-based colour space holds.
    icc: Option<Vec<u8>>,
    bits: u8,
    filter: String,
    smask: bool,
}

/// Each image XObject of `pdf` other than soft masks.
fn image_spaces(pdf: &[u8]) -> Vec<Written> {
    let file = craft::pdf::syntax::Pdf::new(std::sync::Arc::new(pdf.to_vec())).unwrap();
    let images: Vec<Stream<'_>> = file
        .objects()
        .into_iter()
        .filter_map(|o| match o {
            Object::Stream(s) if s.dict().get::<Name<'_>>(b"Subtype").is_some_and(|n| n.as_ref() == b"Image") => Some(s),
            _ => None,
        })
        .collect();
    let masks: Vec<Vec<u8>> = images.iter().filter_map(|s| s.dict().get::<Stream<'_>>(b"SMask")).map(|m| m.raw_data().to_vec()).collect();
    let mut out = vec![];
    for s in images.iter().filter(|s| !masks.contains(&s.raw_data().to_vec())) {
        let d = s.dict();
        let (space, icc) = match (d.get::<Name<'_>>(b"ColorSpace"), d.get::<Array<'_>>(b"ColorSpace")) {
            (Some(n), _) => (n.as_str().to_string(), None),
            (_, Some(a)) => {
                let mut it = a.flex_iter();
                let name = it.next::<Name<'_>>().unwrap().as_str().to_string();
                (name, it.next::<Stream<'_>>().map(|s| s.decoded().unwrap().into_owned()))
            }
            _ => (String::new(), None),
        };
        let filter = d.get::<Name<'_>>(b"Filter").map(|n| n.as_str().to_string()).unwrap_or_default();
        let (bits, smask) = (d.get::<u8>(b"BitsPerComponent").unwrap_or(0), d.get::<Stream<'_>>(b"SMask").is_some());
        out.push(Written { space, icc, bits, filter, smask });
    }
    out
}

/// The decoded samples of each image XObject of `pdf` other than soft masks.
fn image_samples(pdf: &[u8]) -> Vec<Vec<u8>> {
    let file = craft::pdf::syntax::Pdf::new(std::sync::Arc::new(pdf.to_vec())).unwrap();
    let images: Vec<Stream<'_>> = file
        .objects()
        .into_iter()
        .filter_map(|o| match o {
            Object::Stream(s) if s.dict().get::<Name<'_>>(b"Subtype").is_some_and(|n| n.as_ref() == b"Image") => Some(s),
            _ => None,
        })
        .collect();
    let masks: Vec<Vec<u8>> = images.iter().filter_map(|s| s.dict().get::<Stream<'_>>(b"SMask")).map(|m| m.raw_data().to_vec()).collect();
    images.iter().filter(|s| !masks.contains(&s.raw_data().to_vec())).map(|s| s.decoded().unwrap().into_owned()).collect()
}

/// The raw (still encoded) data of each image XObject of `pdf`.
fn image_data(pdf: &[u8]) -> Vec<Vec<u8>> {
    let file = craft::pdf::syntax::Pdf::new(std::sync::Arc::new(pdf.to_vec())).unwrap();
    file.objects()
        .into_iter()
        .filter_map(|o| match o {
            Object::Stream(s) if s.dict().get::<Name<'_>>(b"Subtype").is_some_and(|n| n.as_ref() == b"Image") => Some(s.raw_data().to_vec()),
            _ => None,
        })
        .collect()
}

/// A PNG or JPEG embedded as it is whose gray or RGB profile is malformed is written without it,
/// the JPEG with its JPEG data unchanged: a profile whose header declares another size, one without
/// the `acsp` signature, one whose tag table runs past its end, and one cut short after 64 bytes.
#[test]
fn a_malformed_profile_is_left_out_of_a_png_or_jpeg_kept_as_it_is() {
    for (space, img, device) in [(b"RGB ", colour(), "DeviceRGB"), (b"GRAY", colour().grayscale(), "DeviceGray")] {
        let mut malformed = [icc_profile(space, 600), icc_profile(space, 600), icc_profile(space, 600), icc_profile(space, 600)];
        malformed[0][..4].copy_from_slice(&601u32.to_be_bytes());
        malformed[1][36..40].copy_from_slice(b"xxxx");
        malformed[2][128..132].copy_from_slice(&100u32.to_be_bytes());
        malformed[3].truncate(64);
        malformed[3][..4].copy_from_slice(&64u32.to_be_bytes());
        for (i, icc) in malformed.iter().enumerate() {
            for (format, mime, filter) in [(ImageFormat::Png, "image/png", "FlateDecode"), (ImageFormat::Jpeg, "image/jpeg", "DCTDecode")] {
                let what = format!("{device}, {format:?}, malformed profile {i}");
                let bytes = tagged(&img, icc, format);
                let mut settings = PdfSettings::default();
                settings.compression.compress_text = false;
                let pdf = export_with_report(&doc(bytes.clone(), mime), &PdfOptions { settings, ..Default::default() }).unwrap().bytes;
                let spaces = image_spaces(&pdf);
                let plain = spaces.len() == 1 && spaces[0].space == device && spaces[0].icc.is_none() && spaces[0].filter == filter;
                assert!(plain, "{what}: {spaces:?}");
                if format == ImageFormat::Jpeg {
                    assert!(image_data(&pdf) == [bytes], "{what}: the JPEG data unchanged");
                }
            }
        }
    }
}

/// In PDF/X-1a a tagged gray JPEG kept as JPEG is written with its JPEG data, without its profile.
#[test]
fn pdf_x1a_keeps_a_tagged_gray_jpeg_as_jpeg() {
    let jpeg = tagged(&colour().grayscale(), &icc_profile(b"GRAY", 300), ImageFormat::Jpeg);
    let d = doc(jpeg.clone(), "image/jpeg");
    for compression in [json!({}), json!({"gray": {"compression": "jpeg"}})] {
        let mut settings: PdfSettings =
            serde_json::from_value(json!({"standard": "pdfX1a", "compatibility": "1.3", "compression": compression.clone()})).unwrap();
        settings.compression.compress_text = false;
        let bytes = export_with_report(&d, &PdfOptions { settings, ..Default::default() }).unwrap().bytes;
        crate::pdfx::verify(&bytes, Standard::PdfX1a).unwrap_or_else(|e| panic!("{compression}: {e}"));
        let spaces = image_spaces(&bytes);
        let dct = spaces.len() == 1 && spaces[0].space == "DeviceGray" && spaces[0].icc.is_none() && spaces[0].filter == "DCTDecode";
        assert!(dct, "{compression}: {spaces:?}");
        assert!(image_data(&bytes) == [jpeg.clone()], "{compression}: the JPEG data unchanged");
    }
}

/// With Don't Include Profiles set, a gray or RGB image is written without the ICC profile it
/// carries: a PNG, JPEG or TIFF embedded as it is, resampled or compressed with JPEG, with alpha and
/// at 16 bits. A JPEG kept as it is loses its `ICC_PROFILE` segments, its compressed samples
/// unchanged. Left unset, or `null`, the setting keeps the profiles. PDF/X-4 files keep them
/// whatever the setting says.
#[test]
fn a_set_dont_include_profiles_removes_image_profiles() {
    let (rgb, gray) = (icc_profile(b"RGB ", 600), icc_profile(b"GRAY", 300));
    let mut clear = colour().to_rgba8();
    clear.put_pixel(0, 0, image::Rgba([10, 20, 30, 0]));
    let deep = DynamicImage::ImageRgb16(colour().to_rgb16());
    let export = |d: &Document, settings: Value| {
        let mut settings: PdfSettings = serde_json::from_value(settings).unwrap();
        settings.compression.compress_text = false;
        export_with_report(d, &PdfOptions { settings, ..Default::default() }).unwrap()
    };
    let resampled =
        json!({"color": {"downsample": "bicubic", "ppi": 150, "abovePpi": 225}, "gray": {"downsample": "bicubic", "ppi": 150, "abovePpi": 225}});
    let jpeg = json!({"color": {"compression": "jpeg"}, "gray": {"compression": "jpeg"}});
    let cases = [
        ("RGB PNG", tagged(&colour(), &rgb, ImageFormat::Png), "image/png", json!({}), "DeviceRGB"),
        ("gray PNG", tagged(&colour().grayscale(), &gray, ImageFormat::Png), "image/png", json!({}), "DeviceGray"),
        ("RGB JPEG", tagged(&colour(), &rgb, ImageFormat::Jpeg), "image/jpeg", json!({}), "DeviceRGB"),
        ("gray JPEG", tagged(&colour().grayscale(), &gray, ImageFormat::Jpeg), "image/jpeg", json!({}), "DeviceGray"),
        ("RGB TIFF", tagged(&colour(), &rgb, ImageFormat::Tiff), "image/tiff", json!({}), "DeviceRGB"),
        ("gray TIFF", tagged(&colour().grayscale(), &gray, ImageFormat::Tiff), "image/tiff", json!({}), "DeviceGray"),
        ("RGBA TIFF", tagged(&clear.into(), &rgb, ImageFormat::Tiff), "image/tiff", json!({}), "DeviceRGB"),
        ("16-bit TIFF", tagged(&deep, &rgb, ImageFormat::Tiff), "image/tiff", json!({}), "DeviceRGB"),
        ("RGB PNG, resampled", tagged(&colour(), &rgb, ImageFormat::Png), "image/png", resampled.clone(), "DeviceRGB"),
        ("gray JPEG, resampled", tagged(&colour().grayscale(), &gray, ImageFormat::Jpeg), "image/jpeg", resampled, "DeviceGray"),
        ("RGB TIFF as JPEG", tagged(&colour(), &rgb, ImageFormat::Tiff), "image/tiff", jpeg.clone(), "DeviceRGB"),
        ("gray TIFF as JPEG", tagged(&colour().grayscale(), &gray, ImageFormat::Tiff), "image/tiff", jpeg, "DeviceGray"),
    ];
    for (what, bytes, mime, compression, device) in cases {
        let d = doc(bytes.clone(), mime);
        // Left unset, or null, the image keeps its profile.
        for profiles in [json!({}), json!({"profiles": null})] {
            let r = export(&d, json!({"compression": compression.clone(), "output": profiles}));
            let spaces = image_spaces(&r.bytes);
            assert!(spaces.len() == 1 && spaces[0].space == "ICCBased" && spaces[0].icc.is_some(), "{what}, {profiles}: {spaces:?}");
        }
        let none = export(&d, json!({"compression": compression.clone(), "output": {"profiles": "none"}}));
        assert!(none.warnings.is_empty(), "{what}: {:?}", none.warnings);
        let spaces = image_spaces(&none.bytes);
        assert!(spaces.len() == 1 && spaces[0].space == device && spaces[0].icc.is_none(), "{what}: {spaces:?}");
        let data = image_data(&none.bytes);
        assert!(data.iter().all(|d| !d.windows(12).any(|w| w == b"ICC_PROFILE\0")), "{what}: no ICC_PROFILE segment is left");
        if mime == "image/jpeg" && compression == json!({}) {
            // The JPEG data without its profile segments: the image decoder reads the same pixels
            // from it, and no profile.
            assert!(data.len() == 1 && data[0].len() < bytes.len(), "{what}: the JPEG data kept");
            let decode = |b: &[u8]| image::load_from_memory_with_format(b, ImageFormat::Jpeg).unwrap();
            assert!(decode(&data[0]) == decode(&bytes), "{what}: the same pixels");
            assert!(crate::images::source_icc(&data[0]).is_none() && crate::images::source_icc(&bytes).is_some(), "{what}");
        }
        // PDF/X-4 tags every colour: the image keeps its profile.
        let x4 = export(&d, json!({"standard": "pdfX4", "compatibility": "1.6", "compression": compression, "output": {"profiles": "none"}}));
        let spaces = image_spaces(&x4.bytes);
        assert!(spaces.len() == 1 && spaces[0].space == "ICCBased", "{what}, PDF/X-4: {spaces:?}");
    }
    // A JPEG whose `ICC_PROFILE` segments don't make up a profile (the first of two, the second
    // missing) loses them too.
    let plain = encoded(colour(), ImageFormat::Jpeg);
    let mut part = vec![0xFF, 0xD8, 0xFF, 0xE2, 0, 30];
    part.extend_from_slice(b"ICC_PROFILE\0");
    part.extend_from_slice(&[1, 2]);
    part.extend_from_slice(&rgb[..14]);
    part.extend_from_slice(&plain[2..]);
    assert!(crate::images::source_icc(&part).is_none(), "the decoder reads no profile");
    let none = export(&doc(part, "image/jpeg"), json!({"output": {"profiles": "none"}}));
    let data = image_data(&none.bytes);
    assert!(data == [plain], "an unreadable profile: the JPEG data without its segments");
}

/// A gray or RGB TIFF that carries an ICC profile of its colour space is written in an ICC-based
/// colour space holding the same profile, at 16 bits a sample from PDF 1.5 on, with its alpha as
/// a soft mask; and so is a tagged TIFF or PNG that is resampled or compressed with JPEG. Pixels
/// the Output settings convert, and a profile of another colour space, are written without it.
#[test]
fn tagged_tiffs_keep_their_icc_profile() {
    let (rgb, gray) = (icc_profile(b"RGB ", 600), icc_profile(b"GRAY", 300));
    let mut clear = colour().to_rgba8();
    clear.put_pixel(0, 0, image::Rgba([10, 20, 30, 0]));
    let tiff = |img: &DynamicImage, icc: &[u8]| doc(tagged(img, icc, ImageFormat::Tiff), "image/tiff");
    let export = |d: &Document, settings: Value| {
        let mut settings: PdfSettings = serde_json::from_value(settings).unwrap();
        settings.compression.compress_text = false;
        let r = export_with_report(d, &PdfOptions { settings, ..Default::default() }).unwrap();
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        image_spaces(&r.bytes)
    };
    let icc_based = |icc: &[u8], bits: u8, filter: &str, smask: bool| {
        vec![Written { space: "ICCBased".into(), icc: Some(icc.to_vec()), bits, filter: filter.into(), smask }]
    };
    let flate = "FlateDecode";
    let cases = [
        ("RGB", tiff(&colour(), &rgb), json!({}), icc_based(&rgb, 8, flate, false)),
        ("gray", tiff(&colour().grayscale(), &gray), json!({}), icc_based(&gray, 8, flate, false)),
        (
            "RGB, 16 bits",
            tiff(&DynamicImage::ImageRgb16(colour().to_rgb16()), &rgb),
            json!({"compatibility": "1.7"}),
            icc_based(&rgb, 16, flate, false),
        ),
        (
            "RGB, 16 bits, PDF 1.4",
            tiff(&DynamicImage::ImageRgb16(colour().to_rgb16()), &rgb),
            json!({"compatibility": "1.4"}),
            icc_based(&rgb, 8, flate, false),
        ),
        ("RGBA", tiff(&clear.clone().into(), &rgb), json!({}), icc_based(&rgb, 8, flate, true)),
        (
            "RGB, resampled",
            tiff(&colour(), &rgb),
            json!({"compression": {"color": {"downsample": "bicubic", "ppi": 150, "abovePpi": 225}}}),
            icc_based(&rgb, 8, flate, false),
        ),
        (
            "gray, resampled",
            tiff(&colour().grayscale(), &gray),
            json!({"compression": {"gray": {"downsample": "bicubic", "ppi": 150, "abovePpi": 225}}}),
            icc_based(&gray, 8, flate, false),
        ),
        ("RGB, JPEG", tiff(&colour(), &rgb), json!({"compression": {"color": {"compression": "jpeg"}}}), icc_based(&rgb, 8, "DCTDecode", false)),
        (
            "gray, JPEG",
            tiff(&colour().grayscale(), &gray),
            json!({"compression": {"gray": {"compression": "jpeg"}}}),
            icc_based(&gray, 8, "DCTDecode", false),
        ),
        (
            "PNG, resampled",
            doc(tagged(&colour(), &rgb, ImageFormat::Png), "image/png"),
            json!({"compression": {"color": {"downsample": "bicubic", "ppi": 150, "abovePpi": 225}}}),
            icc_based(&rgb, 8, flate, false),
        ),
    ];
    for (what, d, settings, want) in cases {
        assert_eq!(export(&d, settings), want, "{what}");
    }
    // 16-bit samples are written big-endian from PDF 1.5 on, and reduced to 8 bits before it.
    // Their high and low bytes differ, so a swapped or truncated stream does not match.
    let deep = DynamicImage::ImageRgb16(image::ImageBuffer::from_fn(600, 600, |x, y| {
        image::Rgb([((x * 109 + y) % 65_521) as u16, ((y * 257 + 3) ^ 0x5a) as u16, ((x * y) % 65_521) as u16])
    }));
    let sixteen: Vec<u8> = deep.to_rgb16().iter().flat_map(|v| v.to_be_bytes()).collect();
    for (compatibility, want) in [("1.7", sixteen), ("1.4", deep.to_rgb8().into_raw())] {
        let mut settings: PdfSettings = serde_json::from_value(json!({ "compatibility": compatibility })).unwrap();
        settings.compression.compress_text = false;
        let r = export_with_report(&tiff(&deep, &rgb), &PdfOptions { settings, ..Default::default() }).unwrap();
        assert!(image_samples(&r.bytes) == [want], "16-bit samples, PDF {compatibility}");
    }
    // A gray image in an RGB profile stays RGB to keep it, resampled too.
    let neutral = tiff(&DynamicImage::ImageRgb8(colour().grayscale().to_rgb8()), &rgb);
    for settings in [json!({}), json!({"compression": {"color": {"downsample": "bicubic", "ppi": 150, "abovePpi": 225}}})] {
        assert_eq!(export(&neutral, settings.clone()), icc_based(&rgb, 8, flate, false), "neutral RGB, {settings}");
    }
    // A profile of another colour space is left out.
    let spaces = export(&tiff(&colour(), &gray), json!({}));
    assert!(spaces.len() == 1 && spaces[0].space == "DeviceRGB" && spaces[0].icc.is_none(), "RGB in a gray profile: {spaces:?}");
    // A malformed profile is left out, the image kept as it is, resampled or compressed with JPEG:
    // one whose header declares another size, one without the `acsp` signature, and one whose tag
    // table runs past its end.
    let mut malformed = [rgb.clone(), rgb.clone(), rgb.clone()];
    malformed[0][..4].copy_from_slice(&601u32.to_be_bytes());
    malformed[1][36..40].copy_from_slice(b"xxxx");
    malformed[2][128..132].copy_from_slice(&100u32.to_be_bytes());
    let compressions =
        [json!({}), json!({"color": {"downsample": "bicubic", "ppi": 150, "abovePpi": 225}}), json!({"color": {"compression": "jpeg"}})];
    for (i, icc) in malformed.iter().enumerate() {
        for compression in &compressions {
            let spaces = export(&tiff(&colour(), icc), json!({ "compression": compression }));
            assert!(
                spaces.len() == 1 && spaces[0].space == "DeviceRGB" && spaces[0].icc.is_none(),
                "malformed profile {i}, {compression}: {spaces:?}"
            );
        }
    }
    // Converted pixels are in the destination's colours, not the image's profile, which the CMS
    // can't read (it has no tags): they are converted as sRGB ones, with a warning.
    for destination in [vectorcraft_color::cms::DISPLAY_P3, vectorcraft_color::cms::GENERIC_CMYK] {
        let mut settings: PdfSettings = serde_json::from_value(json!({"output": {"conversion": "destination", "destination": destination}})).unwrap();
        settings.compression.compress_text = false;
        let r = export_with_report(&tiff(&colour(), &rgb), &PdfOptions { settings, ..Default::default() }).unwrap();
        assert!(r.warnings.len() == 1 && r.warnings[0].contains("converted to the destination as sRGB"), "{destination}: {:?}", r.warnings);
        let spaces = image_spaces(&r.bytes);
        assert!(spaces.len() == 1 && spaces[0].icc.as_deref() != Some(rgb.as_slice()), "converted to {destination}: {spaces:?}");
    }
    // PDF/X-1a allows no ICC-based color spaces: a tagged gray TIFF (8 or 16 bits), PNG or JPEG is
    // written in DeviceGray, kept as it is, resampled or compressed with JPEG, and the file passes
    // the PDF/X-1a check.
    let compressions = [json!({}), json!({"gray": {"downsample": "bicubic", "ppi": 150, "abovePpi": 225}}), json!({"gray": {"compression": "jpeg"}})];
    let tiff16 = tiff(&DynamicImage::ImageLuma16(colour().to_luma16()), &gray);
    let png = doc(tagged(&colour().grayscale(), &gray, ImageFormat::Png), "image/png");
    let jpeg = doc(tagged(&colour().grayscale(), &gray, ImageFormat::Jpeg), "image/jpeg");
    for (format, d) in [("TIFF", tiff(&colour().grayscale(), &gray)), ("TIFF, 16 bits", tiff16), ("PNG", png), ("JPEG", jpeg)] {
        for compression in &compressions {
            let mut settings: PdfSettings =
                serde_json::from_value(json!({"standard": "pdfX1a", "compatibility": "1.3", "compression": compression.clone()})).unwrap();
            settings.compression.compress_text = false;
            let r = export_with_report(&d, &PdfOptions { settings, ..Default::default() });
            let bytes = r.unwrap_or_else(|e| panic!("PDF/X-1a, {format}, {compression}: {e}")).bytes;
            crate::pdfx::verify(&bytes, Standard::PdfX1a).unwrap_or_else(|e| panic!("PDF/X-1a, {format}, {compression}: {e}"));
            let spaces = image_spaces(&bytes);
            let gray = spaces.len() == 1 && spaces[0].space == "DeviceGray" && spaces[0].icc.is_none();
            assert!(gray, "PDF/X-1a, {format}, {compression}: {spaces:?}");
        }
    }
}

/// A gray ICC profile (version 2.1, display class) with a D50 white point whose tone curve is `trc`:
/// one entry, a gamma (u8Fixed8), or two, the ends of a table. 192 bytes.
fn gray_profile(trc: &[u16]) -> Vec<u8> {
    let mut icc = vec![0u8; 192];
    icc[..4].copy_from_slice(&192u32.to_be_bytes());
    icc[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
    icc[12..16].copy_from_slice(b"mntr");
    icc[16..20].copy_from_slice(b"GRAY");
    icc[20..24].copy_from_slice(b"XYZ ");
    icc[36..40].copy_from_slice(b"acsp");
    let d50 = [0x0000_F6D6u32, 0x0001_0000, 0x0000_D32D];
    for (i, v) in d50.iter().enumerate() {
        icc[68 + i * 4..72 + i * 4].copy_from_slice(&v.to_be_bytes());
    }
    icc[128..132].copy_from_slice(&2u32.to_be_bytes());
    let curve_len = 12 + 2 * trc.len() as u32;
    for (i, (sig, at, len)) in [(b"kTRC", 156u32, curve_len), (b"wtpt", 172, 20)].into_iter().enumerate() {
        let e = 132 + i * 12;
        icc[e..e + 4].copy_from_slice(sig);
        icc[e + 4..e + 8].copy_from_slice(&at.to_be_bytes());
        icc[e + 8..e + 12].copy_from_slice(&len.to_be_bytes());
    }
    icc[156..160].copy_from_slice(b"curv");
    icc[164..168].copy_from_slice(&(trc.len() as u32).to_be_bytes());
    for (i, v) in trc.iter().enumerate() {
        icc[168 + i * 2..170 + i * 2].copy_from_slice(&v.to_be_bytes());
    }
    icc[172..176].copy_from_slice(b"XYZ ");
    for (i, v) in d50.iter().enumerate() {
        icc[180 + i * 4..184 + i * 4].copy_from_slice(&v.to_be_bytes());
    }
    icc
}

/// The samples of `img` converted from ICC profile `icc` to sRGB with `intent`, as an image
/// XObject holds them: RGB (or grey, the mean of the sRGB values, when `img` is grey) at 8 bits a
/// sample, or at 16 big-endian with `deep`.
fn srgb_samples(img: &DynamicImage, icc: &[u8], intent: vectorcraft_color::cms::Intent, deep: bool) -> Vec<u8> {
    let p = vectorcraft_color::cms::IccProfile::from_bytes(None, icc).unwrap();
    let (max, n) = (if deep { 65_535.0 } else { 255.0 }, if img.color().has_color() { 3 } else { 1 });
    let values: Vec<f32> = match (n, deep) {
        (3, true) => img.to_rgb16().into_raw().into_iter().map(f32::from).collect(),
        (3, false) => img.to_rgb8().into_raw().into_iter().map(f32::from).collect(),
        (_, true) => img.to_luma16().into_raw().into_iter().map(f32::from).collect(),
        _ => img.to_luma8().into_raw().into_iter().map(f32::from).collect(),
    };
    let mut out = vec![];
    for px in values.chunks(n) {
        let v: Vec<f32> = px.iter().map(|v| v / max).collect();
        let rgb = p.to_srgb(&v, intent).unwrap();
        let rgb = if n == 1 { vec![rgb.iter().sum::<f32>() / 3.0] } else { rgb.to_vec() };
        for c in rgb {
            let s = (c * max).round();
            if deep { out.extend_from_slice(&(s as u16).to_be_bytes()) } else { out.push(s as u8) }
        }
    }
    out
}

/// Do samples `a` and `b` (8 bits each, or 16 big-endian with `deep`) differ by at most `tolerance`?
fn samples_close(a: &[u8], b: &[u8], deep: bool, tolerance: i32) -> bool {
    let values = |s: &[u8]| -> Vec<i32> {
        if deep { s.chunks(2).map(|v| i32::from(u16::from_be_bytes([v[0], v[1]]))).collect() } else { s.iter().map(|v| i32::from(*v)).collect() }
    };
    let (a, b) = (values(a), values(b));
    a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| (a - b).abs() <= tolerance)
}

/// The image XObjects of `d` exported with `settings`, which add no warning, and the file.
fn export_images(d: &Document, settings: Value) -> (Vec<Written>, Vec<u8>) {
    let mut settings: PdfSettings = serde_json::from_value(settings).unwrap();
    settings.compression.compress_text = false;
    let r = export_with_report(d, &PdfOptions { settings, ..Default::default() }).unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    (image_spaces(&r.bytes), r.bytes)
}

/// With Convert to Destination and an sRGB destination, a gray or RGB image that carries an ICC
/// profile is converted from it to sRGB and written without it: an 8-bit TIFF, a 16-bit one (at
/// 16 bits a sample from PDF 1.5 on, else at 8), a PNG, a gray TIFF, a resampled image and a JPEG
/// kept as JPEG. Without conversion each keeps its profile. An image in an sRGB profile keeps its
/// samples (a JPEG its JPEG data), and a black-and-white image converted to grays stays gray.
#[test]
fn convert_to_srgb_converts_tagged_images_from_their_profile() {
    use vectorcraft_color::cms::{DISPLAY_P3, Intent, SRGB, icc_bytes};
    // Marked version 4.2: PDF 1.7 holds ICC profiles up to that version.
    let mut p3 = icc_bytes(DISPLAY_P3).unwrap().to_vec();
    p3[8..12].copy_from_slice(&[4, 0x20, 0, 0]);
    // Gamma 1.8.
    let gray = gray_profile(&[0x01CD]);
    let to_srgb = |more: Value| {
        let mut s = json!({"output": {"conversion": "destination", "destination": SRGB}});
        s.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        s
    };
    let device = |space: &str, bits: u8, filter: &str| vec![Written { space: space.into(), icc: None, bits, filter: filter.into(), smask: false }];
    let flate = "FlateDecode";
    let deep = DynamicImage::ImageRgb16(image::ImageBuffer::from_fn(600, 600, |x, y| {
        image::Rgb([((x * 109 + y) % 65_521) as u16, ((y * 257 + 3) ^ 0x5a) as u16, ((x * y) % 65_521) as u16])
    }));
    let cases = [
        ("RGB TIFF", colour(), tagged(&colour(), &p3, ImageFormat::Tiff), "image/tiff", &p3, json!({}), device("DeviceRGB", 8, flate), false),
        ("RGB PNG", colour(), tagged(&colour(), &p3, ImageFormat::Png), "image/png", &p3, json!({}), device("DeviceRGB", 8, flate), false),
        (
            "16-bit RGB TIFF",
            deep.clone(),
            tagged(&deep, &p3, ImageFormat::Tiff),
            "image/tiff",
            &p3,
            json!({"compatibility": "1.7"}),
            device("DeviceRGB", 16, flate),
            true,
        ),
        (
            "16-bit RGB TIFF, PDF 1.4",
            deep.clone(),
            tagged(&deep, &p3, ImageFormat::Tiff),
            "image/tiff",
            &p3,
            json!({"compatibility": "1.4"}),
            device("DeviceRGB", 8, flate),
            false,
        ),
        (
            "gray TIFF",
            colour().grayscale(),
            tagged(&colour().grayscale(), &gray, ImageFormat::Tiff),
            "image/tiff",
            &gray,
            json!({}),
            device("DeviceGray", 8, flate),
            false,
        ),
    ];
    for (what, img, bytes, mime, icc, more, want, sixteen) in cases {
        let d = doc(bytes, mime);
        let (spaces, pdf) = export_images(&d, to_srgb(more.clone()));
        assert_eq!(spaces, want, "{what}");
        let samples = image_samples(&pdf);
        // 16-bit samples are converted, then reduced to 8 bits before PDF 1.5.
        let deep_source = matches!(img, DynamicImage::ImageRgb16(_));
        let want = srgb_samples(&img, icc, Intent::RelativeColorimetric, deep_source);
        let want: Vec<u8> = if deep_source && !sixteen {
            want.chunks(2).map(|v| (f32::from(u16::from_be_bytes([v[0], v[1]])) / 257.0).round() as u8).collect()
        } else {
            want
        };
        assert!(samples.len() == 1 && samples_close(&samples[0], &want, sixteen, if sixteen { 2 } else { 1 }), "{what}: converted samples");
        let unconverted: Vec<u8> = match &img {
            DynamicImage::ImageRgb16(s) if sixteen => s.iter().flat_map(|v| v.to_be_bytes()).collect(),
            s if s.color().has_color() => s.to_rgb8().into_raw(),
            s => s.to_luma8().into_raw(),
        };
        assert!(!samples_close(&samples[0], &unconverted, sixteen, 0), "{what}: the samples changed");
        // Without conversion the image keeps its profile (a version 4 profile from PDF 1.5 on).
        let mut plain = more;
        plain["compatibility"] = json!("1.7");
        let (spaces, _) = export_images(&d, plain);
        assert!(
            spaces.len() == 1 && spaces[0].space == "ICCBased" && spaces[0].icc.as_deref() == Some(icc.as_slice()),
            "{what}, no conversion: {spaces:?}"
        );
    }
    // Resampled, or kept as a JPEG: converted and written without the profile.
    let resampled = to_srgb(json!({"compression": {"color": {"downsample": "bicubic", "ppi": 150, "abovePpi": 225}}}));
    let (spaces, _) = export_images(&doc(tagged(&colour(), &p3, ImageFormat::Tiff), "image/tiff"), resampled);
    assert_eq!(spaces, device("DeviceRGB", 8, flate), "resampled");
    let (spaces, _) = export_images(&doc(tagged(&colour(), &p3, ImageFormat::Jpeg), "image/jpeg"), to_srgb(json!({})));
    assert_eq!(spaces, device("DeviceRGB", 8, "DCTDecode"), "JPEG");
    // An image in an sRGB profile keeps its samples, and a JPEG its JPEG data, written without the
    // profile; so does an image whose samples the conversion leaves unchanged (black in P3).
    let srgb = icc_bytes(SRGB).unwrap().to_vec();
    let (spaces, pdf) = export_images(&doc(tagged(&colour(), &srgb, ImageFormat::Png), "image/png"), to_srgb(json!({"compatibility": "1.7"})));
    assert_eq!(spaces, device("DeviceRGB", 8, flate), "sRGB PNG");
    assert!(image_samples(&pdf) == [colour().to_rgb8().into_raw()], "sRGB PNG: the samples unchanged");
    let jpeg = tagged(&colour(), &srgb, ImageFormat::Jpeg);
    let (spaces, pdf) = export_images(&doc(jpeg.clone(), "image/jpeg"), to_srgb(json!({"compatibility": "1.7"})));
    assert_eq!(spaces, device("DeviceRGB", 8, "DCTDecode"), "sRGB JPEG");
    assert!(image_data(&pdf) == [jpeg], "sRGB JPEG: the JPEG data unchanged");
    let black = DynamicImage::ImageRgb8(image::RgbImage::new(600, 600));
    let (spaces, _) = export_images(&doc(tagged(&black, &p3, ImageFormat::Png), "image/png"), to_srgb(json!({"compatibility": "1.7"})));
    assert_eq!(spaces, device("DeviceRGB", 8, flate), "black P3 PNG");
    // A black-and-white image whose profile makes black a gray is written in those grays, not
    // thresholded back to black and white when it is resampled.
    let bilevel =
        DynamicImage::ImageLuma8(image::GrayImage::from_fn(600, 600, |x, y| image::Luma([if (x / 10 + y / 10) % 2 == 0 { 0 } else { 255 }])));
    let lifted = gray_profile(&[0x3333, 0xFFFF]);
    let resample = json!({"downsample": "bicubic", "ppi": 150, "abovePpi": 225});
    let (spaces, pdf) = export_images(
        &doc(tagged(&bilevel, &lifted, ImageFormat::Tiff), "image/tiff"),
        to_srgb(json!({"compression": {"gray": resample.clone(), "mono": resample}})),
    );
    assert_eq!(spaces, device("DeviceGray", 8, flate), "lifted black and white");
    let samples = image_samples(&pdf);
    assert!(samples.len() == 1 && samples[0].iter().all(|v| *v > 0) && samples[0].iter().any(|v| *v > 200), "lifted black and white: grays kept");
    // A well-formed profile the CMS can't read (no tags) is kept, with a warning.
    let unread = icc_profile(b"RGB ", 600);
    let mut settings: PdfSettings = serde_json::from_value(to_srgb(json!({}))).unwrap();
    settings.compression.compress_text = false;
    let r = export_with_report(&doc(tagged(&colour(), &unread, ImageFormat::Tiff), "image/tiff"), &PdfOptions { settings, ..Default::default() })
        .unwrap();
    assert!(r.warnings.iter().any(|w| w == "an image's ICC profile couldn't be used: the image is not converted to sRGB"), "{:?}", r.warnings);
    let spaces = image_spaces(&r.bytes);
    assert!(spaces.len() == 1 && spaces[0].icc.as_deref() == Some(unread.as_slice()), "unread profile: {spaces:?}");
    // A tagged image whose header declares more pixels than the decoding allowance is kept as it
    // is, with a warning when it was to be converted.
    let declared = |img: &DynamicImage, icc: &[u8]| {
        let mut png = tagged(img, icc, ImageFormat::Png);
        png[16..24].copy_from_slice(&[0, 0, 0x75, 0x30, 0, 0, 0x75, 0x30]);
        let mut crc = flate2::Crc::new();
        crc.update(&png[12..29]);
        png[29..33].copy_from_slice(&crc.sum().to_be_bytes());
        png
    };
    let c: CompressionSettings = serde_json::from_value(json!({})).unwrap();
    let srgb_out = Some(crate::images::ToSrgb { intent: Intent::RelativeColorimetric, sixteen_bit: true, then: None, grey: true });
    for (what, png) in [("RGB", declared(&colour(), &p3)), ("gray", declared(&colour().grayscale(), &gray))] {
        let keep = crate::images::SourceProfiles::Keep;
        let bytes: std::sync::Arc<Vec<u8>> = png.clone().into();
        let r = crate::images::recode(
            &bytes,
            (100.0, 100.0),
            &c,
            false,
            None,
            crate::images::ImageOutput { profiles: keep, to_srgb: srgb_out, sixteen_bit: true, keeps_rgb: false },
        );
        assert!(r.image.is_none() && r.warning.is_some_and(|w| w.contains("not converted to sRGB")), "{what}: {:?}", r.warning);
        let r = crate::images::recode(
            &bytes,
            (100.0, 100.0),
            &c,
            false,
            None,
            crate::images::ImageOutput { profiles: keep, to_srgb: None, sixteen_bit: true, keeps_rgb: false },
        );
        assert!(r.image.is_none() && r.warning.is_none(), "{what}, no conversion: {:?}", r.warning);
        // Too large to embed as it is too: the export leaves it out, and says only that.
        let mut settings: PdfSettings = serde_json::from_value(to_srgb(json!({}))).unwrap();
        settings.compression.compress_text = false;
        let r = export_with_report(&doc(png, "image/png"), &PdfOptions { settings, ..Default::default() }).unwrap();
        assert!(r.warnings.len() == 1 && r.warnings[0].contains("missing from the picture"), "{what}, exported: {:?}", r.warnings);
    }
}

/// An RGB ICC profile (version 2.1, display class, XYZ connection space) of two lookup tables of
/// two grid points each: the colorimetric one (`A2B1`) maps device RGB linearly onto sRGB's
/// primaries adapted to D50, the perceptual one (`A2B0`) onto half of them. 436 bytes.
fn rgb_two_intents() -> Vec<u8> {
    let mut icc = vec![0u8; 436];
    icc[..4].copy_from_slice(&436u32.to_be_bytes());
    icc[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
    icc[12..16].copy_from_slice(b"mntr");
    icc[16..20].copy_from_slice(b"RGB ");
    icc[20..24].copy_from_slice(b"XYZ ");
    icc[36..40].copy_from_slice(b"acsp");
    let d50 = [0x0000_F6D6u32, 0x0001_0000, 0x0000_D32D];
    for (i, v) in d50.iter().enumerate() {
        icc[68 + i * 4..72 + i * 4].copy_from_slice(&v.to_be_bytes());
    }
    icc[128..132].copy_from_slice(&3u32.to_be_bytes());
    for (i, (sig, at, len)) in [(b"A2B0", 168u32, 124u32), (b"A2B1", 292, 124), (b"wtpt", 416, 20)].into_iter().enumerate() {
        let e = 132 + i * 12;
        icc[e..e + 4].copy_from_slice(sig);
        icc[e + 4..e + 8].copy_from_slice(&at.to_be_bytes());
        icc[e + 8..e + 12].copy_from_slice(&len.to_be_bytes());
    }
    let primaries = [[0.4361f32, 0.2225, 0.0139], [0.3851, 0.7169, 0.0971], [0.1431, 0.0606, 0.7141]];
    for (at, scale) in [(168usize, 0.5f32), (292, 1.0)] {
        let mut lut = vec![];
        lut.extend_from_slice(b"mft2");
        lut.extend_from_slice(&[0, 0, 0, 0, 3, 3, 2, 0]);
        // The identity matrix, as s15Fixed16 numbers.
        for v in [1u32, 0, 0, 0, 1, 0, 0, 0, 1] {
            lut.extend_from_slice(&(v << 16).to_be_bytes());
        }
        lut.extend_from_slice(&2u16.to_be_bytes());
        lut.extend_from_slice(&2u16.to_be_bytes());
        for _ in 0..3 {
            lut.extend_from_slice(&[0, 0, 0xFF, 0xFF]);
        }
        for corner in 0..8u32 {
            let on = [corner >> 2 & 1, corner >> 1 & 1, corner & 1].map(|b| b as f32);
            let xyz = primaries.iter().zip(on).fold([0.0f32; 3], |sum, (p, o)| [sum[0] + o * p[0], sum[1] + o * p[1], sum[2] + o * p[2]]);
            for v in xyz {
                lut.extend_from_slice(&((v * scale * 32_768.0).round() as u16).to_be_bytes());
            }
        }
        for _ in 0..3 {
            lut.extend_from_slice(&[0, 0, 0xFF, 0xFF]);
        }
        icc[at..at + 124].copy_from_slice(&lut);
    }
    icc[416..420].copy_from_slice(b"XYZ ");
    for (i, v) in d50.iter().enumerate() {
        icc[424 + i * 4..428 + i * 4].copy_from_slice(&v.to_be_bytes());
    }
    icc
}

/// The conversion of a tagged image to an sRGB destination uses the colour settings' intent: an
/// RGB profile with a perceptual table and a colorimetric one converts with the table the intent
/// picks.
#[test]
fn convert_to_srgb_converts_images_with_the_color_settings_intent() {
    use vectorcraft_color::cms::{self, ColorSettings, Intent, SRGB};
    let icc = rgb_two_intents();
    let img = colour();
    let d = doc(tagged(&img, &icc, ImageFormat::Tiff), "image/tiff");
    let settings = json!({"output": {"conversion": "destination", "destination": SRGB}});
    let mut seen = vec![];
    for intent in [Intent::RelativeColorimetric, Intent::Perceptual] {
        let active = std::sync::Arc::new(cms::Cms::new(&ColorSettings { intent, ..ColorSettings::default() }).unwrap());
        let samples = image_samples(&cms::with_active(active, || export_images(&d, settings.clone())).1);
        let want = srgb_samples(&img, &icc, intent, false);
        assert!(samples.len() == 1 && samples_close(&samples[0], &want, false, 1), "{intent:?}: converted samples");
        seen.push(samples[0].clone());
    }
    assert!(seen[0] != seen[1], "the two intents give different samples");
}

/// A 600 × 600 image of sixteen blocks of colour, saturated ones (the primaries and secondaries)
/// among them.
fn colour_blocks() -> DynamicImage {
    const LEVELS: [u8; 4] = [0, 90, 200, 255];
    image::RgbImage::from_fn(600, 600, |x, y| {
        let (i, j) = ((x / 150) as usize, (y / 150) as usize);
        image::Rgb([LEVELS[i], LEVELS[j], LEVELS[(i + 2 * j) % 4]])
    })
    .into()
}

/// The samples (8 bits each) of `img`'s pixels as `convert` gives each one's: each distinct
/// colour converts once.
fn converted_samples(img: &DynamicImage, convert: impl Fn([u8; 3]) -> Vec<u8>) -> Vec<u8> {
    let mut seen: std::collections::HashMap<[u8; 3], Vec<u8>> = std::collections::HashMap::new();
    let mut out = vec![];
    for p in img.to_rgb8().pixels() {
        out.extend_from_slice(seen.entry(p.0).or_insert_with(|| convert(p.0)));
    }
    out
}

/// The largest difference between samples `a` and `b` (8 bits each) and where it is: (difference,
/// sample index, the two samples), or the two lengths when they differ.
fn max_diff(a: &[u8], b: &[u8]) -> String {
    if a.len() != b.len() {
        return format!("lengths {} and {}", a.len(), b.len());
    }
    let worst = a.iter().zip(b).enumerate().max_by_key(|(_, (a, b))| a.abs_diff(**b));
    worst.map_or_else(String::new, |(i, (x, y))| format!("largest difference {} at sample {i}: {x} vs {y}", x.abs_diff(*y)))
}

/// With Convert to Destination and a CMYK destination, or an RGB one other than sRGB, a colour
/// image that carries an ICC profile is converted from that profile (to sRGB, then to the
/// destination) rather than from its numbers read as sRGB ones; an untagged image is converted
/// from sRGB as before. A gray image keeps its profile (gray stays gray), and an RGB profile the
/// CMS can't read leaves the numbers converted as sRGB ones, with a warning. An RGB destination
/// other than sRGB that is the document's own RGB profile leaves RGB images as they are, so the image keeps its
/// profile.
#[test]
fn convert_to_destination_converts_tagged_images_from_their_profile() {
    use vectorcraft_color::cms::{self, ColorSettings, DISPLAY_P3, GENERIC_CMYK, Intent, WIDE_GAMUT_RGB, icc_bytes};
    let intent = Intent::RelativeColorimetric;
    let active = std::sync::Arc::new(cms::Cms::new(&ColorSettings { intent, ..ColorSettings::default() }).unwrap());
    let mut p3 = icc_bytes(DISPLAY_P3).unwrap().to_vec();
    p3[8..12].copy_from_slice(&[4, 0x20, 0, 0]);
    let p3_profile = cms::IccProfile::from_bytes(None, &p3).unwrap();
    // A P3 pixel's sRGB samples.
    let from_p3 = |rgb: [u8; 3]| p3_profile.to_srgb(&rgb.map(|v| f32::from(v) / 255.0), intent).unwrap().map(|v| (v * 255.0).round() as u8);
    let img = colour_blocks();
    let tagged_png = doc(tagged(&img, &p3, ImageFormat::Png), "image/png");
    let untagged_png = doc(encoded(img.clone(), ImageFormat::Png), "image/png");
    let device = |space: &str| vec![Written { space: space.into(), icc: None, bits: 8, filter: "FlateDecode".into(), smask: false }];
    // Each destination: the space images are written in, and how an sRGB pixel's samples convert
    // to it (the tables the export builds from the destination's color settings).
    let cmyk = cms::Cms::new(&ColorSettings { intent, cmyk: GENERIC_CMYK.into(), ..ColorSettings::default() }).unwrap();
    let wide = cms::Cms::new(&ColorSettings { intent, rgb: WIDE_GAMUT_RGB.into(), ..ColorSettings::default() }).unwrap();
    let cmy = cms::ProofLut::build(|rgb| {
        let v = cmyk.srgb_to_cmyk(rgb, intent);
        [v[0], v[1], v[2]]
    });
    let black = cms::ProofLut::build(|rgb| [cmyk.srgb_to_cmyk(rgb, intent)[3], 0.0, 0.0]);
    let wide_lut = cms::ProofLut::build(|rgb| wide.srgb_to_rgb(rgb));
    let to_cmyk = |rgb: [u8; 3]| [cmy.apply8(rgb).as_slice(), &black.apply8(rgb)[..1]].concat();
    let to_wide = |rgb: [u8; 3]| wide_lut.apply8(rgb).to_vec();
    type ToDest<'a> = &'a dyn Fn([u8; 3]) -> Vec<u8>;
    let destinations: [(&str, &str, ToDest<'_>); 2] = [(GENERIC_CMYK, "DeviceCMYK", &to_cmyk), (WIDE_GAMUT_RGB, "DeviceRGB", &to_wide)];
    for (name, space, to_dest) in destinations {
        let settings = json!({"output": {"conversion": "destination", "destination": name}});
        let export = |d: &Document| cms::with_active(active.clone(), || export_images(d, settings.clone()));
        let (spaces, pdf) = export(&tagged_png);
        assert_eq!(spaces, device(space), "{name}: tagged");
        let samples = image_samples(&pdf);
        let want = converted_samples(&img, |rgb| to_dest(from_p3(rgb)));
        let as_srgb = converted_samples(&img, to_dest);
        assert!(
            samples.len() == 1 && samples_close(&samples[0], &want, false, 1),
            "{name}: converted from the profile, {}",
            max_diff(&samples[0], &want)
        );
        assert!(!samples_close(&samples[0], &as_srgb, false, 8), "{name}: not converted as sRGB");
        // An untagged image is converted from sRGB, as before.
        let (spaces, pdf) = export(&untagged_png);
        assert_eq!(spaces, device(space), "{name}: untagged");
        let samples = image_samples(&pdf);
        assert!(
            samples.len() == 1 && samples_close(&samples[0], &as_srgb, false, 1),
            "{name}: untagged converted as sRGB, {}",
            max_diff(&samples[0], &as_srgb)
        );
    }
    // A destination that is the document's own RGB profile leaves RGB images as they are: the
    // image keeps its profile, as untagged images keep their numbers.
    let own = std::sync::Arc::new(cms::Cms::new(&ColorSettings { intent, rgb: WIDE_GAMUT_RGB.into(), ..ColorSettings::default() }).unwrap());
    let settings = json!({"compatibility": "1.7", "output": {"conversion": "destination", "destination": WIDE_GAMUT_RGB}});
    let (spaces, _) = cms::with_active(own, || export_images(&tagged_png, settings));
    assert!(spaces.len() == 1 && spaces[0].space == "ICCBased" && spaces[0].icc.as_deref() == Some(p3.as_slice()), "own RGB profile: {spaces:?}");
    // A gray image keeps its gray profile in a CMYK destination.
    let gray = gray_profile(&[0x01CD]);
    let settings = json!({"output": {"conversion": "destination", "destination": GENERIC_CMYK}});
    let gray_doc = doc(tagged(&colour().grayscale(), &gray, ImageFormat::Tiff), "image/tiff");
    let (spaces, _) = cms::with_active(active.clone(), || export_images(&gray_doc, settings.clone()));
    assert!(spaces.len() == 1 && spaces[0].space == "ICCBased" && spaces[0].icc.as_deref() == Some(gray.as_slice()), "gray: {spaces:?}");
    // A profile the CMS can't read: converted as sRGB, with a warning.
    let unread = icc_profile(b"RGB ", 600);
    let mut s: PdfSettings = serde_json::from_value(settings).unwrap();
    s.compression.compress_text = false;
    let unread_doc = doc(tagged(&img, &unread, ImageFormat::Png), "image/png");
    let r = cms::with_active(active, || export_with_report(&unread_doc, &PdfOptions { settings: s, ..Default::default() })).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("converted to the destination as sRGB")), "{:?}", r.warnings);
    assert_eq!(image_spaces(&r.bytes), device("DeviceCMYK"), "unread profile");
    let as_srgb = converted_samples(&img, to_cmyk);
    assert!(image_samples(&r.bytes).first().is_some_and(|s| samples_close(s, &as_srgb, false, 1)), "unread profile: converted as sRGB");
}

/// With Preserve Numbers, an RGB image that carries an ICC profile is converted from that profile
/// whatever the destination, while an untagged one keeps its numbers in an RGB destination (and
/// converts from sRGB to a CMYK one, as before): to Generic CMYK, sRGB, Wide Gamut RGB, and Wide
/// Gamut RGB that is also the document's RGB profile, and in PDF/X-1a, which converts the same way.
/// A gray image keeps its profile, except in an sRGB destination, where it is converted to sRGB
/// grays. An RGB profile the CMS can't read leaves the image as it is in an RGB destination, and
/// its numbers converted as sRGB ones to a CMYK destination, with a warning.
#[test]
fn preserve_numbers_converts_tagged_images_from_their_profile() {
    use vectorcraft_color::cms::{self, ColorSettings, DISPLAY_P3, GENERIC_CMYK, Intent, SRGB, WIDE_GAMUT_RGB, icc_bytes};
    let intent = Intent::RelativeColorimetric;
    let settings_with =
        |rgb: &str| std::sync::Arc::new(cms::Cms::new(&ColorSettings { intent, rgb: rgb.into(), ..ColorSettings::default() }).unwrap());
    let (active, own) = (settings_with(SRGB), settings_with(WIDE_GAMUT_RGB));
    let mut p3 = icc_bytes(DISPLAY_P3).unwrap().to_vec();
    p3[8..12].copy_from_slice(&[4, 0x20, 0, 0]);
    let p3_profile = cms::IccProfile::from_bytes(None, &p3).unwrap();
    let from_p3 = |rgb: [u8; 3]| p3_profile.to_srgb(&rgb.map(|v| f32::from(v) / 255.0), intent).unwrap().map(|v| (v * 255.0).round() as u8);
    let img = colour_blocks();
    let tagged_png = doc(tagged(&img, &p3, ImageFormat::Png), "image/png");
    let untagged_png = doc(encoded(img.clone(), ImageFormat::Png), "image/png");
    let device = |space: &str| vec![Written { space: space.into(), icc: None, bits: 8, filter: "FlateDecode".into(), smask: false }];
    let cmyk = cms::Cms::new(&ColorSettings { intent, cmyk: GENERIC_CMYK.into(), ..ColorSettings::default() }).unwrap();
    let cmy = cms::ProofLut::build(|rgb| {
        let v = cmyk.srgb_to_cmyk(rgb, intent);
        [v[0], v[1], v[2]]
    });
    let black = cms::ProofLut::build(|rgb| [cmyk.srgb_to_cmyk(rgb, intent)[3], 0.0, 0.0]);
    let wide_lut = cms::ProofLut::build(|rgb| own.srgb_to_rgb(rgb));
    let to_cmyk = |rgb: [u8; 3]| [cmy.apply8(rgb).as_slice(), &black.apply8(rgb)[..1]].concat();
    let to_wide = |rgb: [u8; 3]| wide_lut.apply8(rgb).to_vec();
    let to_srgb = |rgb: [u8; 3]| rgb.to_vec();
    type ToDest<'a> = &'a dyn Fn([u8; 3]) -> Vec<u8>;
    // Each case: what, the color settings, the export settings, the space images are written in,
    // how an sRGB pixel converts to the destination, and whether untagged images keep their numbers.
    type Case<'a> = (&'a str, &'a std::sync::Arc<cms::Cms>, Value, &'a str, ToDest<'a>, bool);
    let cases: [Case<'_>; 5] = [
        ("CMYK", &active, json!({"output": {"conversion": "preserveNumbers", "destination": GENERIC_CMYK}}), "DeviceCMYK", &to_cmyk, false),
        ("sRGB", &active, json!({"output": {"conversion": "preserveNumbers", "destination": SRGB}}), "DeviceRGB", &to_srgb, true),
        ("Wide Gamut", &active, json!({"output": {"conversion": "preserveNumbers", "destination": WIDE_GAMUT_RGB}}), "DeviceRGB", &to_wide, true),
        ("own RGB", &own, json!({"output": {"conversion": "preserveNumbers", "destination": WIDE_GAMUT_RGB}}), "DeviceRGB", &to_wide, true),
        (
            "PDF/X-1a",
            &active,
            json!({"standard": "pdfX1a", "compatibility": "1.3", "output": {"destination": GENERIC_CMYK}}),
            "DeviceCMYK",
            &to_cmyk,
            false,
        ),
    ];
    for (what, color, settings, space, to_dest, keeps) in cases {
        let export = |d: &Document| {
            let mut s: PdfSettings = serde_json::from_value(settings.clone()).unwrap();
            s.compression.compress_text = false;
            let r = cms::with_active((*color).clone(), || export_with_report(d, &PdfOptions { settings: s, ..Default::default() })).unwrap();
            assert!(r.warnings.is_empty(), "{what}: {:?}", r.warnings);
            if what == "PDF/X-1a" {
                crate::pdfx::verify(&r.bytes, Standard::PdfX1a).unwrap_or_else(|e| panic!("{what}: {e}"));
            }
            (image_spaces(&r.bytes), image_samples(&r.bytes))
        };
        let (spaces, samples) = export(&tagged_png);
        assert_eq!(spaces, device(space), "{what}: tagged");
        let want = converted_samples(&img, |rgb| to_dest(from_p3(rgb)));
        let as_numbers = converted_samples(&img, to_dest);
        assert!(
            samples.len() == 1 && samples_close(&samples[0], &want, false, 1),
            "{what}: converted from the profile, {}",
            max_diff(&samples[0], &want)
        );
        assert!(!samples_close(&samples[0], &as_numbers, false, 8), "{what}: not converted as its numbers");
        let (spaces, samples) = export(&untagged_png);
        assert_eq!(spaces, device(space), "{what}: untagged");
        let untagged = if keeps { img.to_rgb8().into_raw() } else { as_numbers };
        assert!(samples.len() == 1 && samples_close(&samples[0], &untagged, false, 1), "{what}: untagged, {}", max_diff(&samples[0], &untagged));
    }
    // With RGB colours ICC-tagged as sRGB, the tagged image is written as its sRGB samples, in an
    // ICC-based colour space with the sRGB profile.
    let settings = json!({"output": {"conversion": "preserveNumbers", "destination": WIDE_GAMUT_RGB, "profiles": "all"}});
    let (spaces, pdf) = cms::with_active(active.clone(), || export_images(&tagged_png, settings));
    let is_srgb = |icc: &[u8]| {
        let p = cms::IccProfile::from_bytes(None, icc).unwrap();
        [[0.2, 0.5, 0.9], [0.9, 0.1, 0.4]].iter().all(|v| p.to_srgb(v, intent).unwrap().iter().zip(v).all(|(a, b)| (a - b).abs() < 0.01))
    };
    assert!(spaces.len() == 1 && spaces[0].space == "ICCBased" && spaces[0].icc.as_deref().is_some_and(is_srgb), "tagged as sRGB: {spaces:?}");
    let samples = image_samples(&pdf);
    let want = converted_samples(&img, |rgb| from_p3(rgb).to_vec());
    assert!(samples.len() == 1 && samples_close(&samples[0], &want, false, 1), "tagged as sRGB, {}", max_diff(&samples[0], &want));
    // A gray image keeps its gray profile, in a CMYK and in an RGB destination, and in an RGB one
    // with RGB colours ICC-tagged as sRGB (`all` profiles, PDF/A-2b).
    let gray = gray_profile(&[0x01CD]);
    let gray_doc = doc(tagged(&colour().grayscale(), &gray, ImageFormat::Tiff), "image/tiff");
    for (what, settings) in [
        (GENERIC_CMYK, json!({"output": {"conversion": "preserveNumbers", "destination": GENERIC_CMYK}})),
        (WIDE_GAMUT_RGB, json!({"output": {"conversion": "preserveNumbers", "destination": WIDE_GAMUT_RGB}})),
        ("all profiles", json!({"output": {"conversion": "preserveNumbers", "destination": WIDE_GAMUT_RGB, "profiles": "all"}})),
        ("PDF/A-2b", json!({"standard": "pdfA2b", "output": {"conversion": "preserveNumbers", "destination": WIDE_GAMUT_RGB}})),
    ] {
        let (spaces, _) = cms::with_active(active.clone(), || export_images(&gray_doc, settings));
        assert!(spaces.len() == 1 && spaces[0].space == "ICCBased" && spaces[0].icc.as_deref() == Some(gray.as_slice()), "gray, {what}: {spaces:?}");
    }
    // In an sRGB destination it is converted to sRGB grays and written without it.
    let settings = json!({"output": {"conversion": "preserveNumbers", "destination": SRGB}});
    let (spaces, _) = cms::with_active(active.clone(), || export_images(&gray_doc, settings));
    assert!(spaces.len() == 1 && spaces[0].space == "DeviceGray" && spaces[0].icc.is_none(), "gray, sRGB: {spaces:?}");
    // A profile the CMS can't read: the image keeps it and its numbers in an RGB destination, and
    // its numbers are converted as sRGB ones to a CMYK destination, with a warning each.
    let unread = icc_profile(b"RGB ", 600);
    let unread_doc = doc(tagged(&img, &unread, ImageFormat::Png), "image/png");
    let unread_export = |destination: &str| {
        let mut s: PdfSettings = serde_json::from_value(json!({"output": {"conversion": "preserveNumbers", "destination": destination}})).unwrap();
        s.compression.compress_text = false;
        cms::with_active(active.clone(), || export_with_report(&unread_doc, &PdfOptions { settings: s, ..Default::default() })).unwrap()
    };
    let r = unread_export(WIDE_GAMUT_RGB);
    assert!(r.warnings.iter().any(|w| w.contains("not converted to sRGB")), "{:?}", r.warnings);
    let spaces = image_spaces(&r.bytes);
    assert!(spaces.len() == 1 && spaces[0].space == "ICCBased" && spaces[0].icc.as_deref() == Some(unread.as_slice()), "unread profile: {spaces:?}");
    let r = unread_export(GENERIC_CMYK);
    assert!(r.warnings.iter().any(|w| w.contains("converted to the destination as sRGB")), "{:?}", r.warnings);
    let as_srgb = converted_samples(&img, to_cmyk);
    assert!(image_samples(&r.bytes).first().is_some_and(|s| samples_close(s, &as_srgb, false, 1)), "unread profile, CMYK: converted as sRGB");
}
