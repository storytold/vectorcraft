use craft_geom::{Point, shapes};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, CharStyle, Node, NodeId, NodeKind, TextObject};

use super::png::{PngOptions, encode, pixels_per_metre};
use super::*;

#[test]
fn slice_measurement_restores_brush_cut_count() {
    use vectorcraft_brush::{restore_strokes_cut, strokes_cut};

    let doc = Document::new(100.0, 100.0);
    let original = strokes_cut();
    let before = original + 1;
    restore_strokes_cut(before);
    let rect = doc.artboards[0].rect;
    let measured = measured_for_slices(&doc, |_| {
        restore_strokes_cut(strokes_cut() + 1);
        Some(rect)
    });
    let after = strokes_cut();
    restore_strokes_cut(original);
    assert_eq!(after, before);
    assert_eq!(measured, Some(rect));
}

/// A chunk's data by type (first match).
fn chunk_data<'a>(file: &'a [u8], ty: &[u8; 4]) -> Option<&'a [u8]> {
    let mut i = 8;
    while i + 8 <= file.len() {
        let len = u32::from_be_bytes(file[i..i + 4].try_into().unwrap()) as usize;
        if &file[i + 4..i + 8] == ty {
            return Some(&file[i + 8..i + 8 + len]);
        }
        i += 12 + len;
    }
    None
}

/// Deterministic straight-alpha noise with some fully transparent and some opaque pixels.
fn noise(w: u32, h: u32, opaque: bool) -> Vec<u8> {
    let mut x: u32 = 0x1234_5678;
    (0..w * h * 4)
        .map(|i| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            if i % 4 == 3 && opaque { 255 } else { (x >> 24) as u8 }
        })
        .collect()
}

fn decode(png: &[u8]) -> Vec<u8> {
    craft_image_codecs::decode_as(craft_image_codecs::Format::Png, png)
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
        .expect("decodes")
        .to_rgba8()
        .into_raw()
}

#[test]
fn png_round_trips_plain_and_interlaced_at_odd_sizes() {
    for (w, h) in [(1, 1), (3, 5), (9, 9), (17, 2), (8, 8), (33, 31)] {
        for opaque in [false, true] {
            let px = noise(w, h, opaque);
            for interlaced in [false, true] {
                let file = encode(&px, w, h, &PngOptions { ppi: None, interlaced }).unwrap();
                assert_eq!(&file[..8], b"\x89PNG\r\n\x1a\n");
                assert_eq!(file[28], u8::from(interlaced), "IHDR interlace method");
                assert_eq!(file[25], if opaque { 2 } else { 6 }, "opaque images are written as RGB");
                assert_eq!(decode(&file), px, "{w}×{h} opaque={opaque} interlaced={interlaced}");
                assert!(chunk_data(&file, b"pHYs").is_none());
            }
        }
    }
}

#[test]
fn phys_holds_pixels_per_metre() {
    let file = encode(&noise(2, 2, true), 2, 2, &PngOptions { ppi: Some(300.0), interlaced: false }).unwrap();
    let phys = chunk_data(&file, b"pHYs").expect("pHYs");
    let ppm = (300.0f64 / 0.0254).round() as u32;
    assert_eq!(ppm, pixels_per_metre(300.0));
    assert_eq!(phys, [ppm.to_be_bytes().as_slice(), ppm.to_be_bytes().as_slice(), &[1]].concat());
}

#[test]
fn png_refuses_a_buffer_of_the_wrong_size() {
    assert!(encode(&[0; 12], 2, 2, &PngOptions::default()).is_err());
    assert!(encode(&[], 0, 0, &PngOptions::default()).is_err());
}

/// Object › Rasterize's Grayscale and Bitmap images (#6969): a grey PNG of one channel when
/// opaque and grey and alpha otherwise; Bitmap's black and white as a 1-bit TIFF when opaque,
/// else as a grey PNG with alpha. Odd widths keep each row on a byte.
#[test]
fn gray_and_bilevel_images_store_gray() {
    let header = |file: &[u8]| (file[24], file[25]);
    let gray = |file: &[u8]| {
        craft_image_codecs::decode(file)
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
            .to_luma_alpha8()
            .into_raw()
    };
    // 3 × 2, premultiplied: black, red, light grey; white, mid grey, almost black.
    let mut img = Rendered {
        width: 3,
        height: 2,
        pixels: [[0, 0, 0], [255, 0, 0], [200; 3], [255; 3], [128; 3], [127; 3]].iter().flat_map(|&[r, g, b]| [r, g, b, 255]).collect(),
    };
    let levels: Vec<u8> = [0u8, 54, 200, 255, 128, 127].iter().flat_map(|&g| [g, 255]).collect();
    let file = img.to_gray_png().unwrap();
    assert_eq!(header(&file), (8, 0), "8-bit grey");
    assert_eq!(gray(&file), levels);
    let (mime, file) = img.to_bilevel(150.0).unwrap();
    assert_eq!(mime, "image/tiff");
    let tiff = craft_tiff::Tiff::parse(&file).unwrap();
    let ifd = &tiff.ifds[0];
    assert_eq!(ifd.u16(craft_tiff::tags::SAMPLES_PER_PIXEL), Some(1));
    assert_eq!(ifd.value(craft_tiff::tags::BITS_PER_SAMPLE).unwrap().to_u64_vec(), vec![1]);
    let bw: Vec<u8> = [0u8, 0, 255, 255, 255, 0].iter().flat_map(|&g| [g, 255]).collect();
    assert_eq!(gray(&file), bw, "from 128 up is white");
    // Half-covered white over the light grey; a clear pixel is white.
    img.pixels[8..12].copy_from_slice(&[100, 100, 100, 100]);
    img.pixels[20..24].copy_from_slice(&[0; 4]);
    let file = img.to_gray_png().unwrap();
    assert_eq!(header(&file), (8, 4), "grey and alpha");
    assert_eq!(gray(&file), [0, 255, 54, 255, 255, 100, 255, 255, 128, 255, 255, 0]);
    let (mime, file) = img.to_bilevel(150.0).unwrap();
    assert_eq!((mime, header(&file)), ("image/png", (8, 4)), "no 1-bit grey with alpha");
    assert_eq!(gray(&file), [0, 255, 0, 255, 255, 100, 255, 255, 255, 255, 255, 0], "still black and white");
    assert!(super::png::encode_gray(&levels[..10], 3, 2, &PngOptions::default()).is_err());
}

/// A 40×30 pt document with a black circle off the pixel grid.
fn circle_doc() -> Document {
    let mut d = Document::new(40.0, 30.0);
    let id = d.alloc_id();
    let n = Node::path(id, shapes::ellipse(Rect::new(5.3, 4.7, 31.1, 26.2)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

fn export(d: &Document, format: RasterFormat, o: &RasterExportOptions) -> image::RgbaImage {
    let bytes = Renderer::new().export_region(d, d.artboards[0].rect, format, o).unwrap();
    craft_image_codecs::decode(&bytes)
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
        .to_rgba8()
}

#[test]
fn resolution_sets_the_pixel_size_and_is_stored() {
    let d = circle_doc();
    assert_eq!(export(&d, RasterFormat::Png, &RasterExportOptions::default()).dimensions(), (40, 30));
    let o = RasterExportOptions { ppi: 144.0, ..Default::default() };
    assert_eq!(export(&d, RasterFormat::Png, &o).dimensions(), (80, 60), "144 ppi doubles the size");
    let png = Renderer::new().export_region(&d, d.artboards[0].rect, RasterFormat::Png, &o).unwrap();
    assert_eq!(&chunk_data(&png, b"pHYs").unwrap()[..4], pixels_per_metre(144.0).to_be_bytes());
    let jpg = Renderer::new().export_region(&d, d.artboards[0].rect, RasterFormat::Jpeg, &o).unwrap();
    // JFIF APP0: units 1 (dots per inch), then the x and y density.
    let app0 = jpg.windows(5).position(|w| w == b"JFIF\0").unwrap();
    assert_eq!(&jpg[app0 + 7..app0 + 12], [1, 0, 144, 0, 144]);
}

#[test]
fn backgrounds_are_opaque_or_transparent() {
    let d = circle_doc();
    let transparent = export(&d, RasterFormat::Png, &RasterExportOptions::default());
    assert_eq!(transparent.get_pixel(0, 0)[3], 0);
    for (bg, want) in [([255, 255, 255], [255, 255, 255, 255]), ([0, 0, 0], [0, 0, 0, 255]), ([30, 120, 200], [30, 120, 200, 255])] {
        let img = export(&d, RasterFormat::Png, &RasterExportOptions { background: Some(bg), ..Default::default() });
        assert_eq!(img.pixels().len(), 40 * 30);
        assert!(img.pixels().all(|p| p[3] == 255), "no alpha below 255 on {bg:?}");
        assert_eq!(img.get_pixel(0, 0).0, want);
    }
    let webp = export(&d, RasterFormat::WebP, &RasterExportOptions { background: Some([0, 0, 0]), ..Default::default() });
    assert_eq!(webp.get_pixel(0, 0).0, [0, 0, 0, 255]);
}

/// The chunk types of RIFF WebP file `file`, in order.
fn webp_chunks(file: &[u8]) -> Vec<[u8; 4]> {
    assert_eq!((&file[..4], &file[8..12]), (&b"RIFF"[..], &b"WEBP"[..]));
    let mut chunks = Vec::new();
    let mut at = 12;
    while at + 8 <= file.len() {
        let len = u32::from_le_bytes([file[at + 4], file[at + 5], file[at + 6], file[at + 7]]) as usize;
        chunks.push([file[at], file[at + 1], file[at + 2], file[at + 3]]);
        at += 8 + len + len % 2;
    }
    chunks
}

/// Lossy WebP is a `VP8 ` picture; transparent pixels stay transparent through an `ALPH` chunk
/// in a `VP8X` file, and opaque art stays opaque.
#[test]
fn lossy_webp_keeps_transparent_pixels_transparent() {
    let d = circle_doc();
    let no_icc = RasterExportOptions { webp_embed_icc: false, ..Default::default() };
    let lossless = Renderer::new().export_region(&d, d.artboards[0].rect, RasterFormat::WebP, &no_icc).unwrap();
    assert_eq!(webp_chunks(&lossless), [*b"VP8L"], "lossless by default");
    let o = RasterExportOptions { webp_lossless: false, quality: 75, ..no_icc };
    let file = Renderer::new().export_region(&d, d.artboards[0].rect, RasterFormat::WebP, &o).unwrap();
    assert_eq!(webp_chunks(&file), [*b"VP8X", *b"ALPH", *b"VP8 "]);
    let img = export(&d, RasterFormat::WebP, &o);
    assert_eq!(img.dimensions(), (40, 30));
    assert_eq!(img.get_pixel(0, 0)[3], 0, "a corner outside the circle");
    let middle = img.get_pixel(20, 15);
    assert!(middle[3] == 255 && middle[0] < 24, "{middle:?}");
    // Opaque art on a background is a plain `VP8 ` file.
    let opaque = RasterExportOptions { background: Some([255; 3]), ..o };
    let file = Renderer::new().export_region(&d, d.artboards[0].rect, RasterFormat::WebP, &opaque).unwrap();
    assert_eq!(webp_chunks(&file), [*b"VP8 "]);
}

/// The payload of the first chunk of type `ty` in RIFF WebP `file`.
fn webp_chunk<'a>(file: &'a [u8], ty: &[u8; 4]) -> &'a [u8] {
    let at = chunk_offset(file, ty);
    let len = u32::from_le_bytes(file[at + 4..at + 8].try_into().unwrap()) as usize;
    &file[at + 8..at + 8 + len]
}

/// By default a WebP file, lossless or lossy, holds the sRGB profile in an `ICCP` chunk that its
/// `VP8X` header flags, and a decoder reads the profile back; with `webp_embed_icc` off it holds
/// none.
#[test]
fn webp_embeds_the_srgb_profile_unless_told_not_to() {
    let d = circle_doc();
    let srgb = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::SRGB).unwrap();
    for lossless in [true, false] {
        let o = RasterExportOptions { webp_lossless: lossless, ..Default::default() };
        let file = Renderer::new().export_region(&d, d.artboards[0].rect, RasterFormat::WebP, &o).unwrap();
        let chunks = webp_chunks(&file);
        assert_eq!(chunks[..2], [*b"VP8X", *b"ICCP"], "lossless {lossless}: {chunks:?}");
        assert_ne!(webp_chunk(&file, b"VP8X")[0] & 0x20, 0, "lossless {lossless}: the VP8X ICC flag");
        assert_eq!(webp_chunk(&file, b"ICCP"), &*srgb, "lossless {lossless}");
        let mut dec = image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(&file)).unwrap();
        assert_eq!(image::ImageDecoder::icc_profile(&mut dec).unwrap().as_deref(), Some(&*srgb), "lossless {lossless}");
        let off = RasterExportOptions { webp_embed_icc: false, ..o };
        let file = Renderer::new().export_region(&d, d.artboards[0].rect, RasterFormat::WebP, &off).unwrap();
        assert!(!webp_chunks(&file).contains(b"ICCP"), "lossless {lossless}");
    }
}

/// JPEG, TIFF and WebP exports store the XMP packet in every color model and coding, the ones drawn
/// as ink amounts included, and a WebP flags it in its `VP8X` header. Without one they hold none.
#[test]
fn raster_exports_store_the_xmp_packet() {
    let d = circle_doc();
    let packet = "<x>Zo\u{eb}</x>";
    let cmyk = RasterExportOptions {
        jpeg: jpeg::JpegOptions { color_model: jpeg::ColorModel::Cmyk, ..Default::default() },
        tiff: tiff::TiffOptions { color_model: jpeg::ColorModel::Cmyk, ..Default::default() },
        ..Default::default()
    };
    let rgb = RasterExportOptions::default();
    let bare = RasterExportOptions { webp_embed_icc: false, ..Default::default() };
    let lossy = RasterExportOptions { webp_lossless: false, ..Default::default() };
    for (format, o) in [
        (RasterFormat::Jpeg, &rgb),
        (RasterFormat::Jpeg, &cmyk),
        (RasterFormat::Tiff, &rgb),
        (RasterFormat::Tiff, &cmyk),
        (RasterFormat::WebP, &rgb),
        (RasterFormat::WebP, &bare),
        (RasterFormat::WebP, &lossy),
    ] {
        for xmp in [None, Some(packet.to_string())] {
            let o = RasterExportOptions { xmp: xmp.clone(), ..o.clone() };
            let file = Renderer::new().export_region(&d, d.artboards[0].rect, format, &o).unwrap();
            assert_eq!(craft_image_codecs::decode(&file).unwrap().meta.xmp, xmp, "{format:?}");
            if format == RasterFormat::WebP && xmp.is_some() {
                assert_ne!(webp_chunk(&file, b"VP8X")[0] & 0x04, 0, "the VP8X XMP flag");
            }
        }
    }
}

/// A lossy frame's tag (RFC 6386 §9.1) holds its first partition's size in 19 bits. A frame whose
/// size field is at that limit may hold a larger partition, so it is refused; frames below it
/// decode with another decoder at every quality, a 1 × 1 image and transparent pixels included.
#[test]
fn lossy_webp_refuses_a_first_partition_at_the_size_limit() {
    let circle = circle_doc();
    let dot = Document::new(1.0, 1.0);
    for (d, background) in [(&circle, None), (&circle, Some([255; 3])), (&dot, Some([40, 80, 120]))] {
        for quality in [0, 50, 100] {
            let o = RasterExportOptions { webp_lossless: false, quality, background, ..Default::default() };
            let mut file = Renderer::new().export_region(d, d.artboards[0].rect, RasterFormat::WebP, &o).unwrap();
            let decoded = image::load_from_memory_with_format(&file, image::ImageFormat::WebP).unwrap();
            let rect = d.artboards[0].rect;
            assert_eq!((decoded.width(), decoded.height()), (rect.width() as u32, rect.height() as u32), "quality {quality}");
            assert!(!vp8_partition_at_limit(&file), "quality {quality}");
            let vp8 = chunk_offset(&file, b"VP8 ") + 8;
            let tag = u32::from(file[vp8]) | (u32::from(file[vp8 + 1]) << 8) | (u32::from(file[vp8 + 2]) << 16);
            let len = u32::from_le_bytes(file[vp8 - 4..vp8].try_into().unwrap());
            assert_eq!((tag & 1, &file[vp8 + 3..vp8 + 6]), (0, &[0x9d, 0x01, 0x2a][..]), "a key frame with its start code");
            assert!((tag >> 5) + 10 <= len, "the first partition fits in the chunk");
            // The size field at its limit.
            let at_limit = (tag & 0x1f) | (VP8_FIRST_PARTITION_LIMIT << 5);
            file[vp8..vp8 + 3].copy_from_slice(&at_limit.to_le_bytes()[..3]);
            assert!(vp8_partition_at_limit(&file), "quality {quality}");
        }
    }
    let lossless = Renderer::new().export_region(&circle, circle.artboards[0].rect, RasterFormat::WebP, &RasterExportOptions::default()).unwrap();
    assert!(!vp8_partition_at_limit(&lossless));
    // Cut short or with a chunk length past the end, the scan stops without a frame.
    for bad in [&b"RIFF\0\0\0\0WEBP"[..], b"RIFF\0\0\0\0WEBPVP8 ", b"RIFF\0\0\0\0WEBPXXXX\xff\xff\xff\xffVP8 \x04\0\0\0\xff\xff\xff\0", b""] {
        assert!(!vp8_partition_at_limit(bad), "{bad:?}");
    }
}

/// The offset of the first chunk of type `ty` in RIFF WebP `file`.
fn chunk_offset(file: &[u8], ty: &[u8; 4]) -> usize {
    let mut at = 12;
    while &file[at..at + 4] != ty {
        let len = u32::from_le_bytes(file[at + 4..at + 8].try_into().unwrap()) as usize;
        at += 8 + len + len % 2;
    }
    at
}

/// #787: translucent art over opaque art (or a background) stays exactly opaque, its anti-aliased
/// edges too, so the file is written as RGB.
#[test]
fn translucent_edges_over_opaque_art_stay_opaque() {
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    let under = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    let mut over =
        Node::path(d.alloc_id(), shapes::ellipse(Rect::new(10.0, 10.0, 90.0, 90.0)), Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
    over.opacity = 0.5;
    let only_over = {
        let mut d = d.clone();
        d.insert(Some(l), 0, over.clone()).unwrap();
        d
    };
    d.insert(Some(l), 0, under).unwrap();
    d.insert(Some(l), 1, over).unwrap();
    // Over a black background at 72 ppi, and over an opaque rectangle at a scale that puts the
    // edges on fractions of a pixel.
    for (doc, o) in [
        (&only_over, RasterExportOptions { background: Some([0, 0, 0]), ..Default::default() }),
        (&d, RasterExportOptions { ppi: 72.0 * 0.3515625, ..Default::default() }),
    ] {
        let png = Renderer::new().export_region(doc, doc.artboards[0].rect, RasterFormat::Png, &o).unwrap();
        let img = craft_image_codecs::decode(&png)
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
        let below: Vec<_> = img.pixels().filter(|p| p[3] < 255).collect();
        assert!(below.is_empty(), "ppi {}: {} pixels below alpha 255, e.g. {:?}", o.ppi, below.len(), below.first());
        assert_eq!(png[25], 2, "IHDR colour type: RGB");
    }
    // The inside is half white over black.
    let img = export(&only_over, RasterFormat::Png, &RasterExportOptions { background: Some([0, 0, 0]), ..Default::default() });
    // test-lint: allow all-unguarded a pixel always has three color channels
    assert!(img.get_pixel(50, 50).0[..3].iter().all(|c| (127..=128).contains(c)), "{:?}", img.get_pixel(50, 50));
}

#[test]
fn interlaced_export_decodes_to_the_same_pixels() {
    let d = circle_doc();
    let plain = Renderer::new().export_region(&d, d.artboards[0].rect, RasterFormat::Png, &RasterExportOptions::default()).unwrap();
    let o = RasterExportOptions { interlaced: true, ..Default::default() };
    let laced = Renderer::new().export_region(&d, d.artboards[0].rect, RasterFormat::Png, &o).unwrap();
    assert_eq!((plain[28], laced[28]), (0, 1));
    assert_eq!(decode(&plain), decode(&laced));
}

#[test]
fn anti_alias_none_paints_whole_pixels() {
    let d = circle_doc();
    let soft = export(&d, RasterFormat::Png, &RasterExportOptions::default());
    assert!(soft.pixels().any(|p| p[3] != 0 && p[3] != 255), "art anti-aliasing has partial edge pixels");
    let hard = export(&d, RasterFormat::Png, &RasterExportOptions { anti_alias: AntiAlias::None, ..Default::default() });
    assert!(hard.pixels().all(|p| p[3] == 0 || p[3] == 255), "no anti-aliasing: every alpha is 0 or 255");
    let covered = |img: &image::RgbaImage| img.pixels().filter(|p| p[3] >= 128).count() as i64;
    assert!((covered(&hard) - covered(&soft)).abs() <= 8, "the same shape, only harder edges");
}

#[test]
fn type_anti_aliasing_snaps_text_to_pixels() {
    let mut d = Document::new(80.0, 30.0);
    let id = d.alloc_id();
    let t = TextObject::point(Point::new(4.37, 18.61), "Hill", CharStyle { size: 12.0, ..CharStyle::default() });
    let n = Node::new(id, NodeKind::Text(Box::new(t)));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let art = export(&d, RasterFormat::Png, &RasterExportOptions::default());
    let typ = export(&d, RasterFormat::Png, &RasterExportOptions { anti_alias: AntiAlias::Type, ..Default::default() });
    assert!(art.pixels().any(|p| p[3] > 0), "the text is drawn");
    assert_ne!(art, typ, "type moves to whole pixels");
    // Snapping moves glyphs by under a pixel: the ink stays where it was.
    let ink = |img: &image::RgbaImage| img.pixels().map(|p| p[3] as u64).sum::<u64>() as f64;
    assert!((ink(&typ) / ink(&art) - 1.0).abs() < 0.1);
}

#[test]
fn anti_alias_none_is_the_same_on_every_thread_count() {
    // Glows are filtered offscreen when the renderer is multithreaded: their clip must be hard too.
    let mut d = Document::new(80.0, 80.0);
    let id = d.alloc_id();
    let mut n = Node::path(id, shapes::rectangle(Rect::new(20.5, 20.3, 60.4, 59.6)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let glow = serde_json::json!({"color": "#ffffff", "mode": "normal", "opacity": 100, "blur": 4});
    n.appearance.effects = vec![vectorcraft_doc::Effect { id: "stylize.innerGlow".into(), params: glow, visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let opts = RenderOptions { anti_alias: AntiAlias::None, ..Default::default() };
    let render = |threads: u16| {
        let mut r = Renderer::new();
        r.threads = threads;
        r.render_region_with(&d, d.artboards[0].rect, 1.0, &opts)
    };
    let (st, mt) = (render(0), render(3));
    for img in [&st, &mt] {
        assert_eq!(img.to_straight().as_chunks::<4>().0.len(), 80 * 80);
        assert!(img.to_straight().as_chunks::<4>().0.iter().all(|p| p[3] == 0 || p[3] == 255), "hard edges");
    }
    let worst = st.pixels.iter().zip(&mt.pixels).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
    assert!(worst <= 4, "max channel difference {worst}");
}

#[test]
fn art_bounds_cover_visible_art_only() {
    let mut d = circle_doc();
    let l = d.layers[0].id;
    let hidden = {
        let id = d.alloc_id();
        let mut n =
            Node::path(id, shapes::rectangle(Rect::new(100.0, 100.0, 120.0, 120.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        n.visible = false;
        n
    };
    d.insert(Some(l), 1, hidden).unwrap();
    let b = art_bounds(&d).unwrap();
    assert!((b.x0 - 5.3).abs() < 1e-6 && (b.x1 - 31.1).abs() < 1e-6 && (b.y1 - 26.2).abs() < 1e-6, "{b:?}");
    let empty = Document::new(10.0, 10.0);
    assert_eq!(art_bounds(&empty), None);
}

#[test]
fn art_bounds_take_in_the_effects_in_a_symbols_art() {
    // A symbol's art, (0, 0) to (10, 10), with a drop shadow 8 pt to the right, drawn from (20, 20).
    let mut d = Document::new(100.0, 100.0);
    let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), black);
    let shadow = vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({"x": 8, "y": 0, "blur": 0}), visible: true };
    art.appearance.effects.push(shadow);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Box".into(), art: std::sync::Arc::new(art) });
    let (id, l) = (d.alloc_id(), d.layers[0].id);
    let xf = craft_geom::Affine::translate((20.0, 20.0));
    d.insert(Some(l), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Box".into(), xf })).unwrap();
    let b = art_bounds(&d).unwrap();
    assert!(b.x0 <= 20.0 && b.x1 >= 38.0, "the art from x 20 and its shadow to x 38: {b:?}");
}

/// A drop shadow 8 pt to the right, without blur.
fn shadow_right() -> vectorcraft_doc::Effect {
    vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({"x": 8, "y": 0, "blur": 0}), visible: true }
}

#[test]
fn art_bounds_take_in_the_effects_of_groups_type_and_images() {
    let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let mut d = Document::new(100.0, 100.0);
    let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0)), black);
    let group = Node::group(d.alloc_id(), vec![std::sync::Arc::new(square)]);
    let t = TextObject::point(Point::new(10.0, 40.0), "Hill", CharStyle { size: 12.0, ..CharStyle::default() });
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let im = vectorcraft_doc::ImageObject {
        key: "image".into(),
        width: 30,
        height: 30,
        xf: craft_geom::Affine::translate((20.0, 50.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let image = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    let cut_off: Vec<_> = [("group", group), ("type", text), ("image", image)]
        .into_iter()
        .filter_map(|(what, mut n)| {
            let bounds = |n: Node| {
                let mut d = d.clone();
                let l = d.layers[0].id;
                d.insert(Some(l), 0, n).unwrap();
                art_bounds(&d).unwrap()
            };
            let plain = bounds(n.clone());
            n.appearance.effects.push(shadow_right());
            let b = bounds(n);
            (b.x0 > plain.x0 || b.x1 < plain.x1 + 8.0).then(|| format!("{what}: {b:?}, the shadow 8 pt right of {plain:?}"))
        })
        .collect();
    assert!(cut_off.is_empty(), "{cut_off:?}");
}

#[test]
fn art_bounds_leave_out_the_hidden_members_of_a_group_with_effects() {
    let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let mut d = Document::new(100.0, 100.0);
    let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0)), black.clone());
    let mut hidden = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(200.0, 10.0, 220.0, 20.0)), black.clone());
    hidden.visible = false;
    let mut guide = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-300.0, 10.0, -200.0, 20.0)), black);
    if let NodeKind::Path { guide: g, .. } = &mut guide.kind {
        *g = true;
    }
    let mut group = Node::group(d.alloc_id(), [square, hidden, guide].map(std::sync::Arc::new).to_vec());
    // A geometry effect on the group's own fill that is turned off.
    group.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
    group.appearance.effects.push(shadow_right());
    let off = vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"scaleH": 50}), visible: false };
    group.appearance.fill_mut().unwrap().effects.push(off);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, group).unwrap();
    let b = art_bounds(&d).unwrap();
    assert!(b.x0 >= 0.0 && (28.0..50.0).contains(&b.x1), "the square and its shadow, not the hidden square or the guide: {b:?}");
}

/// The fill of a group that holds an open path carries the effect that leaves the open subpaths out
/// while Document Setup's Don't Fill Open Paths is on. It draws nothing for a hidden member.
#[test]
fn art_bounds_leave_out_the_hidden_members_of_a_group_that_fills_only_closed_paths() {
    let black = || Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let mut d = Document::new(100.0, 100.0);
    let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0)), black());
    let open = craft_geom::SubPath::polyline(&[Point::new(10.0, 30.0), Point::new(20.0, 30.0), Point::new(20.0, 40.0)], false);
    let open = Node::path(d.alloc_id(), craft_geom::PathData::new(vec![open]), black());
    let mut hidden = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(200.0, 10.0, 220.0, 20.0)), black());
    hidden.visible = false;
    let mut group = Node::group(d.alloc_id(), [square, open, hidden].map(std::sync::Arc::new).to_vec());
    group.appearance = black().into();
    let l = d.layers[0].id;
    d.insert(Some(l), 0, group).unwrap();
    for on in [false, true] {
        d.setup.dont_fill_open_paths = on;
        let b = art_bounds(&d.with_open_fills_hidden()).unwrap();
        assert!(b.x1 < 200.0 && b.y1 >= 40.0, "setting: {on}, {b:?}");
    }
}

#[test]
fn art_bounds_hold_a_groups_geometry_effect_measured_with_its_hidden_members() {
    // The Transform effect halves the group's width about the center of all its members, the
    // hidden one too: the visible rectangle is drawn from x 30 to x 80.
    let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let mut d = Document::new(200.0, 100.0);
    let shown = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 10.0, 100.0, 20.0)), black.clone());
    let mut hidden = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(110.0, 10.0, 120.0, 20.0)), black);
    hidden.visible = false;
    let mut group = Node::group(d.alloc_id(), [shown, hidden].map(std::sync::Arc::new).to_vec());
    let half = serde_json::json!({"scaleH": 50, "scaleV": 100});
    group.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: half, visible: true });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, group).unwrap();
    let b = art_bounds(&d).unwrap();
    assert!(b.x0 <= 30.0 && b.x1 >= 80.0, "{b:?}");
    let img = Renderer::new().render_region(&d, Rect::new(0.0, 0.0, 200.0, 100.0), 1.0, false);
    let drawn = |x: u32| (0..100).any(|y| img.pixels[((y * 200 + x) * 4 + 3) as usize] > 0);
    assert!(drawn(31) && drawn(78) && !drawn(28) && !drawn(82), "the rectangle is drawn from x 30 to x 80");
}

/// A black path round `r` in the first layer of `d`, made a guide when `guide`.
fn add_rect(d: &mut Document, r: Rect, guide: bool) {
    let id = d.alloc_id();
    let mut n = Node::path(id, shapes::rectangle(r), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    if let NodeKind::Path { guide: g, .. } = &mut n.kind {
        *g = guide;
    }
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
}

#[test]
fn guides_dont_count_in_the_arts_bounds() {
    let mut d = circle_doc();
    add_rect(&mut d, Rect::new(0.0, 15.0, 400.0, 15.0), true);
    let b = art_bounds(&d).unwrap();
    assert!((b.x0 - 5.3).abs() < 1e-6 && (b.x1 - 31.1).abs() < 1e-6, "the guide doesn't count: {b:?}");
}

/// A 200 × 100 document whose 3 pt. Round brush paints with a 20 pt nib.
fn nib_doc() -> Document {
    let mut d = Document::new(200.0, 100.0);
    let mut lib = vectorcraft_brush::library(&d);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
        panic!("the 3 pt. Round brush")
    };
    c.size = 20.0;
    vectorcraft_brush::store(&mut d, &lib);
    d
}

/// A line from (50, 40) to (50, 60) with a brushed 1 pt stroke in `paint`: the nib of [`nib_doc`]
/// paints it from (40, 30) to (60, 70).
fn nib_line(d: &mut Document, paint: Paint) -> Node {
    let mut look = Appearance::basic(Paint::None, paint, 1.0);
    look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    Node::path(d.alloc_id(), shapes::line(Point::new(50.0, 40.0), Point::new(50.0, 60.0)), look)
}

/// `d` with `n` in its first layer.
fn holding(mut d: Document, n: Node) -> Document {
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

/// The bounds an export crops to hold the brush art of a path, of a path in a group and in a symbol
/// instance, and brush art that a Transform effect moves. [`art_bounds`] leaves the brush art out: it
/// measures the 1 pt stroke, with up to 5 pt a side for its miter limit on a path with a geometry effect.
#[test]
fn output_bounds_hold_brush_art() {
    let black = || Paint::solid(Color::BLACK);
    let mut d = nib_doc();
    let line = nib_line(&mut d, black());
    let plain = holding(d, line);

    let mut d = nib_doc();
    let line = nib_line(&mut d, black());
    let group = Node::group(d.alloc_id(), vec![Arc::new(line)]);
    let grouped = holding(d, group);

    let mut d = nib_doc();
    let line = nib_line(&mut d, black());
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(line) });
    let xf = craft_geom::Affine::translate((30.0, 0.0));
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Nib".into(), xf });
    let placed = holding(d, instance);

    let mut d = nib_doc();
    let mut line = nib_line(&mut d, black());
    let params = serde_json::json!({"moveH": 30});
    line.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    let moved = holding(d, line);

    for (what, d, x) in [("a path", plain, 40.0), ("a group", grouped, 40.0), ("an instance", placed, 70.0), ("a moved path", moved, 70.0)] {
        let b = output_bounds(&d).unwrap();
        let off = [b.x0 - x, b.y0 - 30.0, b.x1 - (x + 20.0), b.y1 - 70.0];
        assert!(off.iter().all(|o| o.abs() < 0.5), "{what}: {b:?}");
        let stroke = art_bounds(&d).unwrap();
        // The brush art starts at `x` and ends at `x + 20`.
        assert!(stroke.x0 > x + 4.0 && stroke.x1 < x + 16.0, "{what}: the stroke without its brush art, {stroke:?}");
    }
}

/// The bounds Rasterize makes its image over hold the brush art along the path a Transform effect
/// of the object or of its stroke makes, and leave out where the path was before the effect.
#[test]
fn rasterize_bounds_hold_brush_art_only_where_an_effect_moves_it() {
    let params = serde_json::json!({"moveH": 30});
    let moves = vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true };
    for (what, on_stroke) in [("the object's effect", false), ("the stroke's effect", true)] {
        let mut d = nib_doc();
        let mut line = nib_line(&mut d, Paint::solid(Color::BLACK));
        let effects = if on_stroke { &mut line.appearance.stroke_mut().unwrap().effects } else { &mut line.appearance.effects };
        effects.push(moves.clone());
        for (measure, b) in [("drawn", crate::drawn_bounds(&d, &line)), ("with brush art", crate::drawn_bounds_with_brush_art(&d, &line))] {
            let b = b.unwrap();
            let off = [b.x0 - 70.0, b.y0 - 30.0, b.x1 - 90.0, b.y1 - 70.0];
            assert!(off.iter().fold(0.0, |a: f64, o| a.max(o.abs())) < 0.5, "{what}, {measure}: {b:?}");
        }
    }
}

/// The bounds with brush art of a filled open path leave out the shadow of its fill while Don't Fill
/// Open Paths is on, and hold it while it is off. A shadow takes as much room on every side as on its
/// farthest.
#[test]
fn bounds_with_brush_art_leave_out_the_fill_an_open_path_does_not_draw() {
    // The fill has the line's box, (50, 40) to (50, 60), and the nib reaches 10 pt past the line.
    for (on, expected) in [(false, Rect::new(-50.0, -60.0, 150.0, 160.0)), (true, Rect::new(40.0, 30.0, 60.0, 70.0))] {
        let mut d = nib_doc();
        d.setup.dont_fill_open_paths = on;
        let mut line = nib_line(&mut d, Paint::solid(Color::BLACK));
        let fill = line.appearance.fill_mut().unwrap();
        fill.paint = Paint::solid(Color::BLACK);
        let params = serde_json::json!({"x": 100, "y": 0, "blur": 0});
        fill.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true });
        let b = crate::drawn_bounds_with_brush_art(&d, &line).unwrap();
        let off = [b.x0 - expected.x0, b.y0 - expected.y0, b.x1 - expected.x1, b.y1 - expected.y1];
        assert!(off.iter().all(|o| o.abs() < 0.5), "setting on: {on}, {b:?} instead of {expected:?}");
    }
}

/// A clipping path with a brush and no paint in symbol art draws its brush art only in the dynamic
/// instance whose override paints its stroke.
#[test]
fn output_bounds_hold_the_brush_art_of_a_clipping_path_an_instance_paints() {
    let mut d = nib_doc();
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let shown = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 40.0, 10.0, 60.0)), look);
    let mut look = Appearance::basic(Paint::None, Paint::None, 1.0);
    look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    let mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 40.0, 110.0, 60.0)), look);
    let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask)], clip: true });
    let art = Node::group(d.alloc_id(), vec![Arc::new(shown), Arc::new(clip)]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Masked".into(), art: Arc::new(art) });
    let plain = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Masked".into(), xf: craft_geom::Affine::IDENTITY });
    let mut painted = plain.clone();
    painted.extras_mut().symbol_overrides =
        vec![vectorcraft_doc::SymbolOverride { path: vec![1, 0], stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];

    let unpainted = holding(d.clone(), plain);
    assert_eq!(output_bounds(&unpainted), art_bounds(&unpainted), "without the override");
    // The 20 pt nib paints 10 pt past the clipping path on each side.
    let b = output_bounds(&holding(d, painted)).unwrap();
    let off = [b.x0, b.y0 - 30.0, b.x1 - 120.0, b.y1 - 70.0];
    assert!(off.iter().all(|o| o.abs() < 0.5), "with the override: {b:?}");
}

/// Inline graphics draw their symbol's brush art at the size of the type.
#[test]
fn output_bounds_hold_brush_art_of_inline_type() {
    let bounds = |brushed: bool| {
        let mut d = wide_nib_doc();
        let mut line = nib_line(&mut d, Paint::solid(Color::BLACK));
        if !brushed {
            line.appearance.stroke_mut().unwrap().brush = None;
        }
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(line) });
        let style = CharStyle { size: 20.0, ..Default::default() };
        let mut t = TextObject::point(Point::new(100.0, 100.0), "A", style.clone());
        t.runs.push(vectorcraft_doc::text::TextRun::inline(vectorcraft_doc::text::InlineArt::new("Nib"), style));
        let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        let mut d = holding(d, n);
        d.resolve_inline_art();
        output_bounds(&d).unwrap()
    };
    let (plain, b) = (bounds(false), bounds(true));
    // The nib paints 50 pt past the ends of the line, whose plain stroke is 1 pt wide.
    assert!(b.x1 > plain.x1 + 49.0 && b.y0 < plain.y0 - 49.0, "the inline's brush art: {b:?}, plain: {plain:?}");
}

/// The nib in an inline graphic is measured at the size of the type alone: art drawn at twice its
/// size in symbol space fills the same room in the type, with a nib half as wide.
#[test]
fn inline_brush_art_is_measured_without_the_natural_size_of_its_symbol() {
    let mut d = nib_doc();
    let line = nib_line(&mut d, Paint::solid(Color::BLACK));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(line) });
    let style = CharStyle { size: 20.0, ..Default::default() };
    let mut t = TextObject::point(Point::new(100.0, 60.0), "", style.clone());
    t.runs = vec![vectorcraft_doc::text::TextRun::inline(vectorcraft_doc::text::InlineArt::new("Nib"), style)];
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let width = |d: &Document| fx::brush_art_bounds(&d.symbol_boxes(), &n).unwrap().width();
    let as_drawn = width(&d);
    d.unknown.insert(vectorcraft_doc::SYMBOL_SIZES.into(), serde_json::json!({ "Nib": [40.0, 40.0] }));
    let twice = width(&d);
    assert!((0.4..0.6).contains(&(twice / as_drawn)), "{twice} beside {as_drawn}");
}

/// The brush art in an inline graphic scales with the type alone, not with the stretch from the
/// symbol's art to its natural size (here a tenth), also past the first 4,096 placements.
#[test]
fn output_bounds_hold_inline_brush_art_of_a_symbol_with_a_natural_size() {
    for placements in [0, 4096] {
        let mut d = wide_nib_doc();
        let line = nib_line(&mut d, Paint::solid(Color::BLACK));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(line.clone()) });
        let side = 0.2 * vectorcraft_doc::SYMBOL_HALF;
        d.unknown.insert(vectorcraft_doc::SYMBOL_SIZES.into(), serde_json::json!({ "Nib": [side, side] }));
        let style = CharStyle { size: 20.0, ..Default::default() };
        let mut t = TextObject::point(Point::new(5000.0, 5000.0), "A", style.clone());
        t.runs.push(vectorcraft_doc::text::TextRun::inline(vectorcraft_doc::text::InlineArt::new("Nib"), style));
        let id = d.alloc_id();
        let xf = craft_geom::Affine::IDENTITY;
        let instance = Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Nib".into(), xf }));
        let mut children = vec![instance; placements];
        children.push(Arc::new(Node::new(id, NodeKind::Text(Box::new(t)))));
        let group = Node::group(d.alloc_id(), children);
        let mut d = holding(d, group);
        d.resolve_inline_art();

        let NodeKind::Text(t) = &d.node(id).unwrap().kind else { panic!("the type") };
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        let mut drawn = line;
        d.inline_placement("Nib", t.xf * layout.inlines[0].xf).place(&mut drawn);
        let want = crate::bounds::output_bounds(&d.symbol_boxes(), &drawn).unwrap();
        let b = output_bounds(&d).unwrap().inflate(0.5, 0.5);
        assert!(b.contains_rect(want), "{placements} placements first: {b:?} holds the drawn brush art {want:?}");
    }
}

/// A 100 pt nib paints past the estimated stroke reach of a live repeat.
#[test]
fn output_bounds_hold_brush_art_of_a_repeat() {
    let mut d = wide_nib_doc();
    let line = nib_line(&mut d, Paint::solid(Color::BLACK));
    let spec = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(line)], 100.0, 100.0);
    let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
    let b = output_bounds(&holding(d, repeat)).unwrap();
    assert!(b.x0 <= 0.5, "the first copy's brush art: {b:?}");
}

/// [`nib_line`]s at x 50 and 60 of [`nib_doc`], whose brush art fills (40, 30) to (70, 70).
fn nib_lines(d: &mut Document) -> Vec<Arc<Node>> {
    let line = nib_line(d, Paint::solid(Color::BLACK));
    let mut second = nib_line(d, Paint::solid(Color::BLACK));
    second.transform(craft_geom::Affine::translate((10.0, 0.0)), false);
    vec![Arc::new(line), Arc::new(second)]
}

/// The bounds of a live object, and of a symbol instance, end with brush art that is narrower than the 5 pt
/// a 1 pt stroke may reach with a miter limit of 10. A line whose brush the document lacks draws as a plain
/// stroke, so the room for its miters stays.
#[test]
fn bounds_of_live_objects_leave_no_miter_room_around_brush_art() {
    type Make = fn(&mut Document) -> Node;
    let repeat: Make = |d| {
        let lines = nib_lines(d);
        nib_grid(d, lines, 1)
    };
    let unknown: Make = |d| {
        let mut lines = nib_lines(d);
        Arc::make_mut(&mut lines[0]).appearance.stroke_mut().unwrap().brush = Some("Not in the library".into());
        nib_grid(d, lines, 1)
    };
    // The 3 pt nib paints the lines at x 50 and 60 from 48.5 to 61.5.
    let drawn = Rect::new(48.5, 38.5, 61.5, 61.5);
    for (what, make, want) in [
        ("a blend", nib_blend as Make, drawn),
        ("a repeat", repeat, drawn),
        ("an envelope", nib_envelope, drawn),
        ("a symbol instance", nib_lines_instance, drawn),
        ("a repeat with a brush that is not in the library", unknown, Rect::new(45.0, 35.0, 65.0, 65.0)),
    ] {
        let mut d = Document::new(200.0, 100.0);
        let n = make(&mut d);
        let d = holding(d, n.clone());
        for (measure, b) in [("the object", crate::drawn_bounds_with_brush_art(&d, &n)), ("the page", output_bounds(&d))] {
            let b = b.unwrap();
            assert!(is_box(b, want), "{what}, {measure}: {b:?}");
        }
    }
}

/// A blend of [`nib_lines`].
fn nib_blend(d: &mut Document) -> Node {
    let children = nib_lines(d);
    Node::new(d.alloc_id(), NodeKind::Blend { children, spec: Box::default() })
}

/// An envelope of [`nib_lines`] that does not bend them.
fn nib_envelope(d: &mut Document) -> Node {
    let kind = vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
    let envelope = NodeKind::Envelope {
        content: nib_lines(d),
        kind: Box::new(kind),
        fidelity: 50.0,
        editing: false,
        options: Default::default(),
        frame: Box::new(craft_geom::Affine::IDENTITY),
    };
    Node::new(d.alloc_id(), envelope)
}

/// An instance, where its art is, of a symbol of [`nib_lines`].
fn nib_lines_instance(d: &mut Document) -> Node {
    let lines = nib_lines(d);
    let art = Node::group(d.alloc_id(), lines);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Lines".into(), art: Arc::new(art) });
    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Lines".into(), xf: craft_geom::Affine::IDENTITY })
}

/// A grid repeat of `source` with `side` rows and columns, 10 pt apart.
fn nib_grid(d: &mut Document, source: Vec<Arc<Node>>, side: u32) -> Node {
    let mut spec = vectorcraft_doc::RepeatSpec::grid(source, 10.0, 10.0);
    let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("a grid") };
    (*rows, *cols) = (side, side);
    Node::new(d.alloc_id(), NodeKind::Repeat(spec))
}

/// The brushed line in a repeat is only in an inline graphic of its type. The bounds end with the
/// letters and that brush art.
#[test]
fn drawn_bounds_of_a_repeat_end_with_the_letters_and_inline_brush_art() {
    let mut d = nib_doc();
    let line = nib_line(&mut d, Paint::solid(Color::BLACK));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(line) });
    let style = CharStyle { size: 20.0, ..Default::default() };
    let mut t = TextObject::point(Point::new(100.0, 60.0), "A", style.clone());
    t.runs.push(vectorcraft_doc::text::TextRun::inline(vectorcraft_doc::text::InlineArt::new("Nib"), style));
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let repeat = nib_grid(&mut d, vec![Arc::new(text)], 2);
    let (drawn, brush) = {
        let symbols = d.symbol_boxes();
        (drawn_bounds(&symbols, &repeat).unwrap(), fx::brush_art_bounds(&symbols, &repeat).unwrap())
    };
    Arc::make_mut(&mut d.symbols[0].art).appearance.stroke_mut().unwrap().brush = None;
    let plain = drawn_bounds(&d.symbol_boxes(), &repeat).unwrap();
    let want = brush.union(plain);
    assert!(drawn.inflate(1e-6, 1e-6).contains_rect(want), "{drawn:?} holds the letters and brush art: {want:?}");
    assert!(want.inflate(0.999, 0.999).contains_rect(drawn), "{drawn:?} ends with the letters and brush art: {want:?}");
}

/// Is `b` the box `want`, to within half a point?
fn is_box(b: Rect, want: Rect) -> bool {
    [b.x0 - want.x0, b.y0 - want.y0, b.x1 - want.x1, b.y1 - want.y1].into_iter().fold(0.0, |most: f64, off| most.max(off.abs())) < 0.5
}

/// The bounds of Fit to Artwork Bounds and of an export end where the brush art in a blend, repeat or
/// envelope does, nested, under effects and in a symbol too. The bounds that decide what is drawn, and
/// the frame of a placed file, keep 24 pt past the 1 pt strokes.
#[test]
fn drawn_bounds_of_live_objects_end_with_their_brush_art() {
    type Make = fn(&mut Document) -> Node;
    let repeat: Make = |d| {
        let lines = nib_lines(d);
        nib_grid(d, lines, 1)
    };
    let nested: Make = |d| {
        let blend = nib_blend(d);
        nib_grid(d, vec![Arc::new(blend)], 1)
    };
    let shadowed: Make = |d| {
        let mut n = nib_blend(d);
        let params = serde_json::json!({"x": 20, "y": 0, "blur": 0});
        n.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true });
        n
    };
    let moved: Make = |d| {
        let blend = nib_blend(d);
        let mut n = Node::group(d.alloc_id(), vec![Arc::new(blend)]);
        let params = serde_json::json!({"moveH": 30});
        n.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
        n
    };
    let placed: Make = |d| {
        let blend = nib_blend(d);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Blend".into(), art: Arc::new(blend) });
        let xf = craft_geom::Affine::translate((30.0, 0.0));
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Blend".into(), xf })
    };
    let (drawn, right) = (Rect::new(40.0, 30.0, 70.0, 70.0), Rect::new(70.0, 30.0, 100.0, 70.0));
    let cases: [(&str, Make, Rect); 7] = [
        ("a blend", nib_blend, drawn),
        ("a repeat", repeat, drawn),
        ("an envelope", nib_envelope, drawn),
        ("a blend in a repeat", nested, drawn),
        // The reach of a shadow counts on every side.
        ("a blend with a shadow", shadowed, Rect::new(20.0, 10.0, 90.0, 90.0)),
        ("a blend in a moved group", moved, right),
        ("a symbol of a blend", placed, right),
    ];
    for (what, make, want) in cases {
        let mut d = nib_doc();
        let n = make(&mut d);
        let d = holding(d, n.clone());
        let page = Rect::new(0.0, 0.0, 200.0, 100.0);
        for (measure, b) in [("the art", art_bounds(&d)), ("the page", output_bounds(&d)), ("the artboard's art", art_bounds_on(&d, page))] {
            let b = b.unwrap();
            assert!(is_box(b, want), "{what}, {measure}: {b:?}");
        }
        if ["a blend", "a repeat", "an envelope"].contains(&what) {
            let symbols = d.symbol_boxes();
            let bounds = [("culling", fx::cull_bounds(&symbols, &n)), ("a placed file", drawn_layout_bounds(&symbols, &n))];
            for (measure, b) in bounds {
                let b = b.unwrap();
                assert!(b.x0 < 27.0 && b.y0 < 17.0 && b.x1 > 83.0 && b.y1 > 83.0, "{what}, {measure}: {b:?}");
            }
        }
    }
}

/// The drawn bounds of a live object keep the 24 pt culling leaves past its brushed 1 pt strokes when
/// its brush art is not made, here in repeats of more objects than one measurement makes, and when
/// Rasterize paints a background over a box that has that room.
#[test]
fn drawn_bounds_of_live_objects_keep_the_room_of_brush_art_they_do_not_measure() {
    // A copy counts twice, as a group and its line. One grid of 40 × 40 copies is below the limit of
    // 4,096 objects, and two of them or one of 46 × 46 copies are past it. The brush art starts at x 40,
    // and at 70 in the grid moved by 30 pt. Past the limit the room is on top of the 5 pt a 1 pt stroke
    // may reach with a miter limit of 10: 29 pt from the line at x 50.
    for (what, side, grids, moved, left) in [
        ("below the limit", 40, 1, false, 39.5..40.5),
        ("two grids past the limit", 40, 2, false, 20.5..21.5),
        ("a grid past the limit", 46, 1, false, 20.5..21.5),
        ("a moved grid past the limit", 65, 1, true, 20.0..60.0),
    ] {
        let mut d = nib_doc();
        for _ in 0..grids {
            let line = nib_line(&mut d, Paint::solid(Color::BLACK));
            let mut grid = nib_grid(&mut d, vec![Arc::new(line)], side);
            if moved {
                let params = serde_json::json!({"moveH": 30});
                grid.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
            }
            d = holding(d, grid);
        }
        let b = art_bounds(&d).unwrap();
        assert!(left.contains(&b.x0), "{what}: {b:?}");
    }

    let mut d = nib_doc();
    let mut blend = nib_blend(&mut d);
    let NodeKind::Blend { children, .. } = &mut blend.kind else { panic!("a blend") };
    let params = serde_json::json!({"background": "white"});
    let rasterize = vectorcraft_doc::Effect { id: "rasterize".into(), params, visible: true };
    Arc::make_mut(&mut children[0]).appearance.effects.push(rasterize);
    let b = art_bounds(&holding(d, blend)).unwrap();
    assert!(b.x0 < 27.0 && b.x1 > 83.0, "a rasterized key: {b:?}");
}

/// Two grids of 40 × 40 copies, each below the limit of 4,096 objects and together past it, measure the
/// same with a new renderer and with one that keeps the bounds of either grid: the first one measured
/// ends with its brush art, at x 40, and the second one keeps the room, whichever comes first: 24 pt
/// and the 5 pt of the stroke's miter limit from the line at x 50.
#[test]
fn drawn_bounds_of_live_objects_do_not_depend_on_the_kept_ones() {
    let mut d = nib_doc();
    let grids = [0, 1].map(|_| {
        let line = nib_line(&mut d, Paint::solid(Color::BLACK));
        Arc::new(nib_grid(&mut d, vec![Arc::new(line)], 40))
    });
    let symbols = d.symbol_boxes();
    let measure = |order: &[usize], r: &mut crate::Renderer| -> Vec<f64> {
        let left = |i: &usize| drawn_bounds_as(&symbols, &grids[*i], Some(&grids[*i]), Some(&mut *r), true, false).unwrap().x0;
        fx::sharing_live_brushes(|| order.iter().map(left).collect())
    };
    for order in [[0, 1], [1, 0]] {
        for kept in [None, Some(0), Some(1)] {
            let mut r = crate::Renderer::new();
            if let Some(i) = kept {
                let alone = measure(&[i], &mut r);
                assert!((alone[0] - 40.0).abs() < 0.5, "grid {i} alone: {alone:?}");
            }
            let left = measure(&order, &mut r);
            assert!((left[0] - 40.0).abs() < 0.5, "the first of {order:?} with {kept:?} kept: {left:?}");
            assert!((left[1] - 21.0).abs() < 0.5, "the second of {order:?} with {kept:?} kept: {left:?}");
        }
    }
}

/// Two 40 × 40 grids share the plain group's budget of 4,096 objects. The left edge ends at
/// the first grid's brush art, and the right edge keeps room past the second grid's brush art.
#[test]
fn drawn_bounds_of_a_plain_group_share_the_live_brush_budget() {
    let mut d = nib_doc();
    let first_line = nib_line(&mut d, Paint::solid(Color::BLACK));
    let mut second_line = nib_line(&mut d, Paint::solid(Color::BLACK));
    second_line.transform(craft_geom::Affine::translate((100.0, 0.0)), false);
    let first = Arc::new(nib_grid(&mut d, vec![Arc::new(first_line)], 40));
    let second = Arc::new(nib_grid(&mut d, vec![Arc::new(second_line)], 40));
    let group = Node::group(d.alloc_id(), vec![first, Arc::clone(&second)]);

    let symbols = d.symbol_boxes();
    let alone = drawn_bounds(&symbols, &second).unwrap();
    let b = drawn_bounds(&symbols, &group).unwrap();
    assert!((b.x0 - 40.0).abs() < 0.5, "the left edge ends at the first grid's brush art: {b:?}");
    assert!(b.x1 > alone.x1 + 10.0, "the right edge keeps room past the second grid's brush art: {b:?}, second grid alone: {alone:?}");
}

/// The image of Object › Rasterize, the picture of copied objects and a thumbnail end where the brush art
/// of a blend, a repeat, an envelope or a symbol instance does, in a group too. An area beside that art
/// holds none of it. A key of the blend with a Rasterize effect, which paints a background over its box,
/// keeps the room.
#[test]
fn image_bounds_of_live_objects_end_with_their_brush_art() {
    type Make = fn(&mut Document) -> Node;
    let repeat: Make = |d| {
        let lines = nib_lines(d);
        nib_grid(d, lines, 1)
    };
    let grouped: Make = |d| {
        let blend = nib_blend(d);
        Node::group(d.alloc_id(), vec![Arc::new(blend)])
    };
    let measured = |d: &Document, n: &Node| {
        [
            ("rasterize", crate::rasterize_bounds(d, n).unwrap()),
            ("a picture", crate::drawn_bounds_with_brush_art(d, n).unwrap()),
            ("a thumbnail", crate::painted_extent(d, n).unwrap()),
        ]
    };
    let grouped_instance: Make = |d| {
        let instance = nib_lines_instance(d);
        Node::group(d.alloc_id(), vec![Arc::new(instance)])
    };
    let cases: [(&str, Make); 6] = [
        ("a blend", nib_blend),
        ("a repeat", repeat),
        ("an envelope", nib_envelope),
        ("a blend in a group", grouped),
        ("a symbol instance", nib_lines_instance),
        ("a symbol instance in a group", grouped_instance),
    ];
    for (what, make) in cases {
        let mut d = nib_doc();
        let n = make(&mut d);
        for (measure, b) in measured(&d, &n) {
            assert!(is_box(b, Rect::new(40.0, 30.0, 70.0, 70.0)), "{what}, {measure}: {b:?}");
        }
        assert!(!crate::rasterizes_in(&d, &n, Rect::new(28.0, 40.0, 38.0, 60.0)), "{what}: beside its brush art");
        assert!(crate::rasterizes_in(&d, &n, Rect::new(28.0, 40.0, 42.0, 60.0)), "{what}: on its brush art");
    }

    let mut d = nib_doc();
    let mut blend = nib_blend(&mut d);
    let NodeKind::Blend { children, .. } = &mut blend.kind else { panic!("a blend") };
    let params = serde_json::json!({"background": "white"});
    Arc::make_mut(&mut children[0]).appearance.effects.push(vectorcraft_doc::Effect { id: "rasterize".into(), params, visible: true });
    for (measure, b) in measured(&d, &blend) {
        assert!(b.x0 < 30.0 && b.x1 > 80.0, "a rasterized key, {measure}: {b:?}");
    }
}

/// The bounds of a layer that count its template layers hold the brush art in one, beside a symbol instance
/// or a repeat of brushed lines. The bounds without template layers leave it out.
#[test]
fn bounds_with_template_layers_hold_their_brush_art_beside_live_objects() {
    type Make = fn(&mut Document) -> Node;
    let repeat: Make = |d| {
        let lines = nib_lines(d);
        nib_grid(d, lines, 1)
    };
    for (what, make) in [("a symbol instance", nib_lines_instance as Make), ("a repeat", repeat)] {
        let mut d = nib_doc();
        let n = make(&mut d);
        let mut line = nib_line(&mut d, Paint::solid(Color::BLACK));
        line.transform(craft_geom::Affine::translate((100.0, 0.0)), false);
        let mut notes = Node::layer(d.alloc_id(), "Notes", vectorcraft_doc::LayerColor::Preset(1));
        if let NodeKind::Layer { children, template, .. } = &mut notes.kind {
            *template = true;
            children.push(Arc::new(line));
        }
        let d = holding(holding(d, n), notes);
        let layer = &d.layers[0];
        // The nib paints the line at x 150 from 140 to 160.
        let counted = crate::drawn_bounds_without_guides_with(&d.symbol_boxes(), layer).unwrap();
        assert!(counted.x1 > 159.5, "{what}, with the template layer: {counted:?}");
        let left_out = crate::rasterize_bounds(&d, layer).unwrap();
        assert!(is_box(left_out, Rect::new(40.0, 30.0, 70.0, 70.0)), "{what}, without the template layer: {left_out:?}");
    }
}

/// Repeats that lie off the artboard take nothing from the 4,096 objects that one measurement makes
/// brush art of: the repeat on the artboard ends with its brush art, whether they are above or below it.
#[test]
fn artboard_bounds_do_not_count_brushed_repeats_on_other_artboards() {
    let mut d = nib_doc();
    let line = nib_line(&mut d, Paint::solid(Color::BLACK));
    let near = nib_grid(&mut d, vec![Arc::new(line)], 10);
    // 45 × 45 copies and their groups leave 44 of the 4,096 objects, and the 10 × 10 copies need 202.
    let [below, above] = [0, 1].map(|_| {
        let mut line = nib_line(&mut d, Paint::solid(Color::BLACK));
        line.transform(craft_geom::Affine::translate((5000.0, 0.0)), false);
        nib_grid(&mut d, vec![Arc::new(line)], 45)
    });
    let d = [below, near, above].into_iter().fold(d, holding);

    let board = Rect::new(0.0, 0.0, 400.0, 400.0);
    let b = art_bounds_on(&d, board).unwrap();
    assert!((b.x0 - 40.0).abs() < 0.5 && (b.y0 - 30.0).abs() < 0.5, "the repeat ends with its brush art: {b:?}");
    let mut renderer = Renderer::new();
    let empty = Rect::new(1000.0, 0.0, 1400.0, 400.0);
    assert_eq!([empty, board].map(|board| renderer.art_bounds_on(&d, board)), [None, Some(b)], "through a renderer");
}

/// The steps of a blend between a thin brushed line and a thick plain one draw the brush with a stroke up
/// to nearly half as wide as the thick one's: they count on an artboard that no brush art of a key reaches.
#[test]
fn artboard_bounds_hold_the_steps_of_a_blend_past_the_brush_art_of_its_keys() {
    let mut d = nib_doc();
    // Round joins on both keys leave no room for miter spikes in the box that culling uses.
    let mut thin = nib_line(&mut d, Paint::solid(Color::BLACK));
    thin.appearance.stroke_mut().unwrap().join = vectorcraft_doc::LineJoin::Round;
    let mut thick = nib_line(&mut d, Paint::solid(Color::BLACK));
    let stroke = thick.appearance.stroke_mut().unwrap();
    (stroke.brush, stroke.width, stroke.join) = (None, 301.0, vectorcraft_doc::LineJoin::Round);
    let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(9), ..Default::default() };
    let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: vec![Arc::new(thin), Arc::new(thick)], spec: Box::new(spec) });
    let symbols = d.symbol_boxes();
    assert!(!fx::brush_room_holds(&symbols, &blend), "the room for the keys does not hold the steps");
    let grid = nib_grid_of_a_line();
    assert!(fx::brush_room_holds(&grid.0.symbol_boxes(), &grid.1), "the room for a line holds its copies");
    let board = Rect::new(800.0, 0.0, 900.0, 100.0);
    let room = crate::brush_fx::cull_bounds(&symbols, &blend);
    assert!(room.is_some_and(|b| b.x1 < board.x0), "the box that culling uses ends before the artboard: {room:?}");
    drop(symbols);
    // The widest step that has the brush is at least 91 pt wide, and its 20 pt nib is as many times larger.
    let b = art_bounds_on(&holding(d, blend), board);
    assert!(b.is_some_and(|b| b.x1 > board.x1), "the steps are on the artboard: {b:?}");
}

/// A document and a 2 × 2 repeat of a brushed line in it.
fn nib_grid_of_a_line() -> (Document, Node) {
    let mut d = nib_doc();
    let line = nib_line(&mut d, Paint::solid(Color::BLACK));
    let grid = nib_grid(&mut d, vec![Arc::new(line)], 2);
    (d, grid)
}

/// The bounds that an export crops to end with the brush art of a repeat in a group, which is made once
/// for them. The nib paints the first line from (40, 30).
#[test]
fn output_bounds_make_the_brush_art_of_a_repeat_once() {
    let (mut d, grid) = nib_grid_of_a_line();
    let group = Node::group(d.alloc_id(), vec![Arc::new(grid)]);
    let d = holding(d, group);
    let symbols = d.symbol_boxes();
    let made = |measure: &dyn Fn() -> Option<Rect>| {
        let before = fx::LIVE_OBJECTS_MEASURED.get();
        let b = measure().unwrap();
        assert!((b.x0 - 40.0).abs() < 0.5 && (b.y0 - 30.0).abs() < 0.5, "{b:?}");
        fx::LIVE_OBJECTS_MEASURED.get() - before
    };
    assert_eq!(made(&|| output_bounds(&d)), 1, "a document");
    assert_eq!(made(&|| output_bounds_of(&symbols, &d.layers)), 1, "a list of objects");
    assert_eq!(made(&|| crate::bounds::output_bounds(&symbols, &d.layers[0])), 1, "one object");
    assert_eq!(made(&|| crate::bounds::output_bounds(&symbols, &d.layers[0])), 1, "the same object again");
}

/// The brush art of a repeat in a group with a Drop Shadow is made once for the bounds that an export crops
/// to, also when a hidden object is in the group, which the bounds leave out.
#[test]
fn output_bounds_make_the_brush_art_beside_a_hidden_object_once() {
    let (mut d, grid) = nib_grid_of_a_line();
    let mut hidden = nib_line(&mut d, Paint::solid(Color::BLACK));
    hidden.transform(craft_geom::Affine::translate((1000.0, 0.0)), false);
    hidden.visible = false;
    let mut alone = Node::group(d.alloc_id(), vec![Arc::new(grid)]);
    alone.appearance.effects.push(shadow_right());
    let mut beside = alone.clone();
    beside.children_mut().unwrap().push(Arc::new(hidden));
    let made = |group: Node| {
        let d = holding(d.clone(), group);
        let symbols = d.symbol_boxes();
        let counted = |measure: &dyn Fn() -> Option<Rect>| {
            let before = fx::LIVE_OBJECTS_MEASURED.get();
            let b = measure().unwrap();
            (b, fx::LIVE_OBJECTS_MEASURED.get() - before)
        };
        [counted(&|| output_bounds(&d)), counted(&|| output_bounds_of(&symbols, &d.layers))]
    };
    let (alone, beside) = (made(alone), made(beside));
    assert_eq!(alone.map(|(_, times)| times), [1, 1], "a document and a list of objects");
    assert_eq!(beside, alone, "with a hidden object");
}

/// The brush art bounds that a renderer keeps for the next artboards do not hold for an artboard that
/// has another part of the limit left. A 45 × 45 repeat on the first artboard takes most of it, so the
/// repeat above it, on both artboards, keeps the room there and ends with its brush art on the second.
#[test]
fn kept_brush_art_bounds_do_not_depend_on_the_artboards_measured_before() {
    let mut d = nib_doc();
    let line = nib_line(&mut d, Paint::solid(Color::BLACK));
    let both = nib_grid(&mut d, vec![Arc::new(line)], 10);
    let mut line = nib_line(&mut d, Paint::solid(Color::BLACK));
    line.transform(craft_geom::Affine::translate((-5000.0, 0.0)), false);
    let first = nib_grid(&mut d, vec![Arc::new(line)], 45);
    let d = [both, first].into_iter().fold(d, holding);

    let boards = [Rect::new(-5100.0, 0.0, 400.0, 400.0), Rect::new(0.0, 0.0, 400.0, 400.0)];
    let fresh = boards.map(|board| art_bounds_on(&d, board));
    assert!(fresh[1].is_some_and(|b| (b.x0 - 40.0).abs() < 0.5), "the second artboard alone: {fresh:?}");
    let mut renderer = Renderer::new();
    assert_eq!(boards.map(|board| renderer.art_bounds_on(&d, board)), fresh);
}

/// Copied pictures of several objects share one limit of 4,096 objects: of two 40 × 40 repeats, the first
/// one measured ends with its brush art and the second one keeps the room.
#[test]
fn pictures_of_several_repeats_share_the_limit_on_brush_art() {
    let mut d = nib_doc();
    let grids = [0, 1].map(|_| {
        let line = nib_line(&mut d, Paint::solid(Color::BLACK));
        nib_grid(&mut d, vec![Arc::new(line)], 40)
    });
    let left = crate::drawn_bounds_with_brush_art_each(&d.symbol_boxes(), |measure| [&grids[0], &grids[1]].map(|n| measure(n).unwrap().x0));
    assert!((left[0] - 40.0).abs() < 0.5, "the first repeat: {left:?}");
    assert!(left[1] < 39.0, "the second repeat: {left:?}");
    let symbols = d.symbol_boxes();
    let apart = crate::drawn_bounds_with_brush_art_apart(|measure| [&grids[0], &grids[1]].map(|n| measure(&symbols, n).unwrap().x0));
    assert!(apart[0] > 39.5 && apart[1] > 39.5, "each repeat with a limit of its own: {apart:?}");
}

/// The shadow in the art of a scatter brush paints past the room that the brush takes without it. Culling
/// leaves room for the shadow, and a repeat drawn with the brush counts on the artboard that only the shadow
/// reaches.
#[test]
fn artboard_bounds_hold_the_shadow_in_the_art_of_a_repeats_brush() {
    let measured = |shadow: bool| {
        let mut d = with_brush_kind(nib_doc(), |kind| {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let mut art = Node::path(vectorcraft_doc::NodeId(0), shapes::rectangle(Rect::new(-4.0, -4.0, 4.0, 4.0)), look);
            let params = serde_json::json!({"x": 100, "y": 0, "blur": 0});
            art.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: shadow });
            *kind = vectorcraft_brush::BrushKind::Scatter(vectorcraft_brush::Scatter { art, ..Default::default() });
        });
        let line = nib_line(&mut d, Paint::solid(Color::BLACK));
        let repeat = nib_grid(&mut d, vec![Arc::new(line)], 1);
        let culled = crate::brush_fx::cull_bounds(&d.symbol_boxes(), &repeat).unwrap();
        (culled.x1, art_bounds_on(&holding(d, repeat), Rect::new(120.0, 0.0, 200.0, 100.0)))
    };
    let (culled, b) = measured(false);
    assert!(culled < 120.0 && b.is_none(), "without the shadow, the brush ends before the artboard: {culled}, {b:?}");
    let (culled, b) = measured(true);
    assert!(b.is_some_and(|b| b.x1 > 145.0 && b.x1 <= culled), "the shadow is on the artboard and in the room: {culled}, {b:?}");
}

fn wide_nib_doc() -> Document {
    let mut d = nib_doc();
    let mut lib = vectorcraft_brush::library(&d);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
        panic!("the 3 pt. Round brush")
    };
    c.size = 100.0;
    vectorcraft_brush::store(&mut d, &lib);
    d
}

/// Symbol instances past the first 4,096, which are measured by their symbol's brush art, count as
/// far as that brush art paints: one moved, one scaled down whose strokes keep their weight, and one
/// nested in another symbol whose strokes scale up. A dynamic instance paints an otherwise
/// unpainted brushed stroke. An instance with a Transform effect paints its brush art at the moved
/// position. A scaled-down symbol with a wide brushed stroke inside its art keeps the brush weight.
/// A grid repeat beyond the placement budget includes its source's brush reach.
#[test]
fn output_bounds_hold_brush_art_after_the_placement_budget() {
    let mut d = wide_nib_doc();
    let line = nib_line(&mut d, Paint::solid(Color::BLACK));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(line) });
    let mut instances: Vec<_> = (0..=4096)
        .map(|i| {
            let xf = craft_geom::Affine::translate((if i == 4096 { 1000.0 } else { 0.0 }, 0.0));
            Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Nib".into(), xf }))
        })
        .collect();
    let xf = craft_geom::Affine::translate((-1000.0, 0.0)) * craft_geom::Affine::scale(0.1);
    instances.push(Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Nib".into(), xf })));

    let xf = craft_geom::Affine::scale(0.2);
    let mut inner = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Nib".into(), xf });
    inner.scale_art_strokes(2.0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nested".into(), art: Arc::new(inner) });
    let xf = craft_geom::Affine::translate((0.0, 1000.0)) * craft_geom::Affine::scale(0.1);
    let mut outer = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Nested".into(), xf });
    outer.scale_art_strokes(1.5);
    instances.push(Arc::new(outer));

    let unpainted = nib_line(&mut d, Paint::None);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Dynamic".into(), art: Arc::new(unpainted) });
    let plain = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dynamic".into(), xf: craft_geom::Affine::IDENTITY });
    instances.push(Arc::new(plain));
    let xf = craft_geom::Affine::translate((0.0, -2000.0));
    let mut painted = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dynamic".into(), xf });
    painted.extras_mut().symbol_overrides.push(vectorcraft_doc::SymbolOverride { stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() });
    instances.push(Arc::new(painted));

    let group = Node::group(d.alloc_id(), instances.clone());
    let b = output_bounds(&holding(d.clone(), group)).unwrap();
    assert!(b.x1 >= 1099.5, "the translated instance's brush art: {b:?}");
    assert!(b.y0 <= -2009.5, "the dynamic instance paints its brushed stroke: {b:?}");
    assert!(b.x0 <= -1044.0, "the scaled-down instance keeps its brush weight: {b:?}");
    assert!(b.y1 >= 1150.0, "nested instances multiply their brush weights: {b:?}");

    let mut moved = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Nib".into(), xf: craft_geom::Affine::IDENTITY });
    let params = serde_json::json!({"moveH": 3000});
    moved.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    instances.push(Arc::new(moved));

    let rect = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(-10.0, -20.0, 110.0, 120.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    let line = nib_line(&mut d, Paint::solid(Color::BLACK));
    let art = Node::group(d.alloc_id(), vec![Arc::new(rect), Arc::new(line)]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Framed Nib".into(), art: Arc::new(art) });
    let xf = craft_geom::Affine::translate((-4000.0, 0.0)) * craft_geom::Affine::scale(0.1);
    instances.push(Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Framed Nib".into(), xf })));
    let group = Node::group(d.alloc_id(), instances);
    let b = output_bounds(&holding(d, group)).unwrap();
    assert!(b.x1 >= 3099.5, "the instance's Transform effect moves its brush art: {b:?}");
    assert!(b.x0 <= -4044.5, "the framed nib keeps its brush weight: {b:?}");

    let mut d = wide_nib_doc();
    let line = nib_line(&mut d, Paint::solid(Color::BLACK));
    let mut spec = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(line)], 100.0, 100.0);
    let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("a grid repeat") };
    (*rows, *cols) = (65, 65);
    let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
    let b = output_bounds(&holding(d, repeat)).unwrap();
    assert!(b.x0 <= 0.5, "the repeat's brush art after the placement budget: {b:?}");
}

/// The bounds of `n` with a Transform effect of `params` in `d` ([`wide_nib_doc`]): measured by itself,
/// and past the first 4,096 placements, which instances of the symbol Nib take. With `on_stroke` the
/// effect is on a stroke of `n`.
fn transformed_bounds(mut d: Document, mut n: Node, params: serde_json::Value, on_stroke: bool) -> (Rect, Rect) {
    let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true };
    if on_stroke {
        n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
        n.appearance.stroke_mut().unwrap().effects.push(effect);
    } else {
        n.appearance.effects.push(effect);
    }
    let alone = output_bounds(&holding(d.clone(), n.clone())).unwrap();
    let plain = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Nib".into(), xf: craft_geom::Affine::IDENTITY });
    let plain = Arc::new(plain);
    let mut children = vec![plain; 4096];
    children.push(Arc::new(n));
    let group = Node::group(d.alloc_id(), children);
    (alone, output_bounds(&holding(d, group)).unwrap())
}

/// [`wide_nib_doc`] with its line as the symbol Nib, and an instance of it.
fn nib_instance() -> (Document, Node) {
    let mut d = wide_nib_doc();
    let art = nib_line(&mut d, Paint::solid(Color::BLACK));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(art) });
    let n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Nib".into(), xf: craft_geom::Affine::IDENTITY });
    (d, n)
}

/// The layers of a document share the 4,096 placements: an instance past them is estimated in a second
/// layer as it is in the layer of the others, with more room than its brush art takes by itself.
#[test]
fn output_bounds_share_the_placement_budget_between_layers() {
    let (mut d, n) = nib_instance();
    let xf = craft_geom::Affine::translate((1000.0, 0.0));
    let far = Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Nib".into(), xf }));
    let alone = output_bounds(&holding(d.clone(), far.as_ref().clone())).unwrap();

    let near = Arc::new(n);
    let mut members = vec![near; 4096];
    let first = Node::group(d.alloc_id(), members.clone());
    members.push(far.clone());
    let all = Node::group(d.alloc_id(), members);
    let together = output_bounds(&holding(d.clone(), all)).unwrap();

    let mut apart = holding(d, first);
    let mut second = Node::layer(apart.alloc_id(), "Second", vectorcraft_doc::LayerColor::Preset(1));
    if let NodeKind::Layer { children, .. } = &mut second.kind {
        children.push(far);
    }
    apart.layers.push(Arc::new(second));
    // The brush art reaches the nib's 50 pt past the line. An estimate is the box the instance is culled
    // by: the line, half its 1 pt stroke and the room its brush's definition asks for, 8 pt more than
    // the nib's 50.
    assert!(together.x1 >= alone.x1 + 8.0, "{together:?} is estimated, {alone:?} is not");
    assert_eq!(output_bounds(&apart).unwrap(), together);
}

/// Past the first 4,096 placements, a symbol instance and a repeat whose Transform effect scales their
/// strokes, once or in copies or on the instance's stroke, have the room their brush art takes when it
/// is measured by itself.
#[test]
fn output_bounds_hold_the_brush_art_a_transform_effect_scales_after_the_placement_budget() {
    let scaled = serde_json::json!({"scaleH": 500, "scaleV": 500, "strokes": true});
    let copied = serde_json::json!({"scaleH": 300, "scaleV": 300, "strokes": true, "copies": 2});
    for (what, params) in [("an instance", &scaled), ("copies", &copied), ("a repeat", &scaled), ("a stroke of an instance", &scaled)] {
        let (mut d, mut n) = nib_instance();
        if what == "a repeat" {
            let line = nib_line(&mut d, Paint::solid(Color::BLACK));
            n = Node::new(d.alloc_id(), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(line)], 100.0, 100.0)));
        }
        let (alone, b) = transformed_bounds(d, n, params.clone(), what == "a stroke of an instance");
        // The nib's 50 pt reach grows 5 times, or 9 times in the second copy.
        assert!(alone.width() >= 490.0, "{what} by itself: {alone:?}");
        let held = b.x0 <= alone.x0 + 0.5 && b.y0 <= alone.y0 + 0.5 && b.x1 >= alone.x1 - 0.5 && b.y1 >= alone.y1 - 0.5;
        assert!(held, "{what}: {b:?} leaves out part of {alone:?}");
    }
}

/// Past the first 4,096 placements, a symbol instance whose Transform effect keeps the stroke weights
/// has room for an art brush with Scale Proportionately, which widens as its path gets longer. The
/// scale is the brush's or the stroke's own.
#[test]
fn output_bounds_hold_a_proportional_art_brush_a_transform_effect_widens_after_the_placement_budget() {
    use vectorcraft_brush::ArtScale;
    for (scale, own) in [(ArtScale::Proportional, None), (ArtScale::default(), Some(ArtScale::Proportional))] {
        let (mut d, n) = nib_instance();
        let (black, clear) = (Paint::solid(Color::BLACK), Paint::None);
        let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, -50.0, 10.0, 50.0)), Appearance::basic(black, clear, 0.0));
        let art = vectorcraft_brush::ArtBrush { art: square, scale, ..Default::default() };
        let mut lib = vectorcraft_brush::library(&d);
        lib.push(vectorcraft_brush::Brush { name: "Grows".into(), kind: vectorcraft_brush::BrushKind::Art(art) });
        vectorcraft_brush::store(&mut d, &lib);
        let stroke = Arc::make_mut(&mut d.symbols[0].art).appearance.stroke_mut().unwrap();
        stroke.brush = Some("Grows".into());
        if let Some(own) = own {
            stroke.brush_options.insert(vectorcraft_brush::ART_SCALE.into(), serde_json::json!(own));
        }
        let (alone, b) = transformed_bounds(d, n, serde_json::json!({"scaleH": 500, "scaleV": 500}), false);
        // The art is 200 pt wide on the 20 pt line, and 1,000 pt wide on the 100 pt line the effect draws.
        assert!(alone.width() >= 990.0, "{own:?} by itself: {alone:?}");
        assert!(b.x0 <= alone.x0 + 0.5 && b.x1 >= alone.x1 - 0.5, "{own:?}: {b:?} leaves out part of {alone:?}");
    }
}

/// Past the first 4,096 placements, a Transform effect that leaves the strokes of a symbol instance at
/// their weight adds little room: one without Scale Strokes & Effects, and one whose copies stretch as
/// much as they shrink.
#[test]
fn a_transform_effect_that_keeps_the_strokes_adds_little_room_after_the_placement_budget() {
    let stretched = serde_json::json!({"scaleH": 200, "scaleV": 50, "strokes": true, "copies": 10});
    for (what, params) in [("strokes kept", serde_json::json!({"scaleH": 500, "scaleV": 500})), ("stretched copies", stretched)] {
        let (d, n) = nib_instance();
        let (alone, b) = transformed_bounds(d, n, params, false);
        let extra = b.height() - alone.height();
        // Five times the nib's 50 pt reach would add 400 pt.
        assert!(extra <= 380.0, "{what}: {b:?} is {extra} pt taller than {alone:?}");
    }
}

/// The brush art in a template sublayer counts for a file that writes template layers when an effect of
/// the layer around it, or of an instance of a symbol with that layer, reads the sublayer, and not when
/// the layer has no effect or only a shadow. A file without template layers leaves it out.
#[test]
fn output_bounds_hold_the_brush_art_of_a_template_sublayer_an_effect_reads() {
    let transform = Some("distort.transform");
    for (look, reads, placed) in [(None, false, false), (Some("stylize.dropShadow"), false, false), (transform, true, false), (transform, true, true)]
    {
        let mut d = nib_doc();
        let square = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(100.0, 45.0, 110.0, 55.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let line = nib_line(&mut d, Paint::solid(Color::BLACK));
        let mut notes = Node::layer(d.alloc_id(), "Notes", vectorcraft_doc::LayerColor::Preset(1));
        if let NodeKind::Layer { children, template, .. } = &mut notes.kind {
            *template = true;
            children.push(Arc::new(line));
        }
        let mut d = holding(holding(d, square), notes);
        if let Some(id) = look {
            let mut dressed = d.layers[0].id;
            if placed {
                let art = std::mem::replace(&mut d.layers[0], Arc::new(Node::layer(dressed, "Art", vectorcraft_doc::LayerColor::Preset(0))));
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Art".into(), art });
                let kind = NodeKind::SymbolInstance { symbol: "Art".into(), xf: craft_geom::Affine::IDENTITY };
                let instance = Node::new(d.alloc_id(), kind);
                dressed = instance.id;
                d = holding(d, instance);
            }
            let params = serde_json::json!({"moveV": 200});
            d.node_mut(dressed).unwrap().appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params, visible: true });
        }
        let held = output_bounds_as_held(&d).unwrap();
        // The nib paints from x 40, and a shadow of the square starts past x 60.
        assert_eq!(held.x0 < 41.0, reads, "{look:?}, placed: {placed}: {held:?}");
        assert!(output_bounds(&d).unwrap().x0 > 60.0, "{look:?}, placed: {placed}: a file without template layers");
    }
}

/// Past the first 4,096 placements, a blend between two hidden keys counts the brush art of the
/// step it draws between them.
#[test]
fn output_bounds_hold_the_brush_art_of_hidden_blend_keys_after_the_placement_budget() {
    let mut d = wide_nib_doc();
    let art = nib_line(&mut d, Paint::solid(Color::BLACK));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(art) });
    let mut key = |x: f64| {
        let mut n = nib_line(&mut d, Paint::solid(Color::BLACK));
        n.transform(craft_geom::Affine::translate((x, 0.0)), false);
        n.visible = false;
        Arc::new(n)
    };
    let keys = vec![key(0.0), key(100.0)];
    let spec = vectorcraft_doc::live::BlendSpec { spacing: vectorcraft_doc::live::BlendSpacing::Steps(1), ..Default::default() };
    let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: keys, spec: Box::new(spec) });
    // The instances take the placement budget, and their brush art starts 990 points down.
    let xf = craft_geom::Affine::translate((0.0, 1000.0));
    let instance = Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Nib".into(), xf }));
    let mut children = vec![instance; 4096];
    children.push(Arc::new(blend));
    let group = Node::group(d.alloc_id(), children);
    let d = holding(d, group);
    let (b, plain) = (output_bounds(&d).unwrap(), art_bounds(&d).unwrap());
    assert!(b.y0 <= -9.5, "the step's 100 pt nib paints 50 pt above y 40: {b:?}");
    // Both bounds hold the step's brush art as it is made. The measure of brush art alone does not make it
    // past the budget: it estimates the step's reach, with more room than the art takes.
    let estimate = fx::brush_art_bounds(&d.symbol_boxes(), &d.layers[0]).unwrap();
    assert!(estimate.y0 < plain.y0 - 1.0, "the step's reach is counted: {estimate:?}, {plain:?}");
}

/// Past the first 4,096 placements, a blend counts the brush art of the step nearer a key at 0%
/// opacity, or whose brushed stroke is at 0% opacity or 0 pt: the step takes that key's brush, and
/// its opacity and weight lie between the keys'.
#[test]
fn output_bounds_hold_the_brush_art_of_transparent_blend_keys_after_the_placement_budget() {
    let object: fn(&mut Node) = |n| n.opacity = 0.0;
    let stroke: fn(&mut Node) = |n| n.appearance.stroke_mut().unwrap().opacity = 0.0;
    let weight: fn(&mut Node) = |n| n.appearance.stroke_mut().unwrap().width = 0.0;
    for (what, fade) in [("an object at 0%", object), ("a stroke at 0%", stroke), ("a stroke of 0 pt", weight)] {
        let mut d = wide_nib_doc();
        let art = nib_line(&mut d, Paint::solid(Color::BLACK));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(art) });
        let mut faded = nib_line(&mut d, Paint::solid(Color::BLACK));
        fade(&mut faded);
        // The other key has a plain 3 pt stroke, so the first of the two steps draws at least 1 pt.
        let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 3.0);
        let plain = Node::path(d.alloc_id(), shapes::line(Point::new(150.0, 40.0), Point::new(150.0, 60.0)), look);
        let spec = vectorcraft_doc::live::BlendSpec { spacing: vectorcraft_doc::live::BlendSpacing::Steps(2), ..Default::default() };
        let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: vec![Arc::new(faded), Arc::new(plain)], spec: Box::new(spec) });
        // The instances take the placement budget, and their brush art starts 990 points down.
        let xf = craft_geom::Affine::translate((0.0, 1000.0));
        let instance = Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Nib".into(), xf }));
        let mut children = vec![instance; 4096];
        children.push(Arc::new(blend));
        let group = Node::group(d.alloc_id(), children);
        let b = output_bounds(&holding(d, group)).unwrap();
        assert!(b.y0 <= -9.5, "{what}: the step's 100 pt nib paints 50 pt above y 40: {b:?}");
    }
}

/// Past the first 4,096 placements, a blend between painted keys counts the brush art of the step
/// that draws one key's brush at a weight between the keys': a 34 pt step of a 1 pt brushed key and a
/// plain 100 pt key paints a nib 34 times as wide as its key's. The brushed path can be a key or a
/// member of a group key, and the blend can be inside a symbol or a hidden key of another blend.
#[test]
fn output_bounds_hold_the_brush_art_of_the_steps_of_painted_blend_keys_after_the_placement_budget() {
    for what in ["path keys", "group keys", "a blend in a symbol", "a blend in a hidden key"] {
        let (grouped, in_symbol, nested) = (what == "group keys", what == "a blend in a symbol", what == "a blend in a hidden key");
        let mut d = wide_nib_doc();
        let art = nib_line(&mut d, Paint::solid(Color::BLACK));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(art) });
        let mut brushed = nib_line(&mut d, Paint::solid(Color::BLACK));
        let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 100.0);
        let mut plain = Node::path(d.alloc_id(), shapes::line(Point::new(150.0, 40.0), Point::new(150.0, 60.0)), look);
        if grouped {
            brushed = Node::group(d.alloc_id(), vec![Arc::new(brushed)]);
            plain = Node::group(d.alloc_id(), vec![Arc::new(plain)]);
        }
        let spec = vectorcraft_doc::live::BlendSpec { spacing: vectorcraft_doc::live::BlendSpacing::Steps(2), ..Default::default() };
        let mut blend = Node::new(d.alloc_id(), NodeKind::Blend { children: vec![Arc::new(brushed), Arc::new(plain)], spec: Box::new(spec.clone()) });
        if in_symbol {
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Blend".into(), art: Arc::new(blend) });
            let xf = craft_geom::Affine::IDENTITY;
            blend = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Blend".into(), xf });
        }
        if nested {
            // A group and a clipping group don't pair, so the outer blend's first step copies the
            // hidden group, which shows its blend.
            let mut hidden = Node::group(d.alloc_id(), vec![Arc::new(blend)]);
            hidden.visible = false;
            let look = Appearance::basic(Paint::None, Paint::None, 0.0);
            let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(140.0, 40.0, 160.0, 60.0)), look);
            if let NodeKind::Path { clipping, .. } = &mut clip.kind {
                *clipping = true;
            }
            let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip)], clip: true });
            let keys = vec![Arc::new(hidden), Arc::new(clipped)];
            blend = Node::new(d.alloc_id(), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        }
        // The instances take the placement budget, and their brush art starts 9990 points down.
        let xf = craft_geom::Affine::translate((0.0, 10000.0));
        let instance = Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Nib".into(), xf }));
        let mut children = vec![instance; 4096];
        children.push(Arc::new(blend));
        let group = Node::group(d.alloc_id(), children);
        let b = output_bounds(&holding(d, group)).unwrap();
        assert!(b.y0 <= -1650.0, "{what}: the step's 3400 pt nib paints 1700 pt above y 40: {b:?}");
    }
}

/// Past the first 4,096 placements, a blend leaves out the brush art of a hidden key that none of
/// its steps draw: a group and a clipping group don't pair, so the one step copies the clipping
/// group, which has no brushed stroke.
#[test]
fn output_bounds_leave_out_the_brush_art_of_a_hidden_blend_key_no_step_copies() {
    let mut d = wide_nib_doc();
    let art = nib_line(&mut d, Paint::solid(Color::BLACK));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(art) });
    let line = nib_line(&mut d, Paint::solid(Color::BLACK));
    let mut hidden = Node::group(d.alloc_id(), vec![Arc::new(line)]);
    hidden.visible = false;
    let mut rect = |look: Appearance| Node::path(d.alloc_id(), shapes::rectangle(Rect::new(140.0, 40.0, 160.0, 60.0)), look);
    let mut clip = rect(Appearance::basic(Paint::None, Paint::None, 0.0));
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let filled = rect(Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(filled)], clip: true });
    let spec = vectorcraft_doc::live::BlendSpec { spacing: vectorcraft_doc::live::BlendSpacing::Steps(1), ..Default::default() };
    let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: vec![Arc::new(hidden), Arc::new(clipped)], spec: Box::new(spec) });
    // The instances take the placement budget, and their brush art starts 990 points down.
    let xf = craft_geom::Affine::translate((0.0, 1000.0));
    let instance = Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Nib".into(), xf }));
    let mut children = vec![instance; 4096];
    children.push(Arc::new(blend));
    let group = Node::group(d.alloc_id(), children);
    let d = holding(d, group);
    let (b, plain) = (output_bounds(&d).unwrap(), art_bounds(&d).unwrap());
    // The plain bounds hold the room that culling leaves for the brushes of the keys, hidden ones too.
    // The reach of the hidden nib would come on top of it.
    assert_eq!(b.y0, plain.y0, "no step draws the hidden key's 100 pt nib: {b:?}, {plain:?}");
}

/// Each placement of a brush with random values draws values of its own. A symbol instance past the
/// first 4,096 counts as far as the brush can reach with any of them, not only as far as the ones the
/// symbol's art draws where it lies.
#[test]
fn output_bounds_hold_any_random_brush_art_after_the_placement_budget() {
    use vectorcraft_brush::{BrushKind, Scatter};
    type SetKind = fn(&mut BrushKind);
    let calligraphic = |kind: &mut BrushKind| {
        let BrushKind::Calligraphic(c) = kind else { panic!("the 3 pt. Round brush") };
        (c.size, c.variation, c.modes) = (1000.0, [0.0, 0.0, 1000.0], None);
    };
    let scatter = |kind: &mut BrushKind| {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let art = Node::path(vectorcraft_doc::NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 40.0)), look);
        *kind = BrushKind::Scatter(Scatter { art, scatter: (-1000.0, 1000.0), ..Default::default() });
    };
    // How far each paints past the path at most: half the largest nib, and the largest offset with
    // half the artwork's width.
    let kinds: [(&str, SetKind, f64); 2] = [("calligraphic", calligraphic, 1000.0), ("scatter", scatter, 402.0)];
    for (what, kind, most) in kinds {
        let mut d = with_brush_kind(nib_doc(), kind);
        let line = nib_line(&mut d, Paint::solid(Color::BLACK));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(line) });
        let instances = (0..=4096)
            .map(|i| {
                let xf = craft_geom::Affine::translate((if i == 4096 { 5000.0 } else { 0.0 }, 0.0));
                Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Nib".into(), xf }))
            })
            .collect();
        let group = Node::group(d.alloc_id(), instances);
        let b = output_bounds(&holding(d, group)).unwrap();
        assert!(b.x1 >= 5050.0 + most, "{what}: {b:?}");
    }
}

/// Brushed strokes that draw no brush art leave the bounds an export crops to as they are: a hidden
/// path, a stroke without a paint, a fully transparent stroke or object, a brush the document has
/// not, and a member of a clipping group.
#[test]
fn output_bounds_leave_out_brush_art_that_is_not_drawn() {
    let black = || Paint::solid(Color::BLACK);
    let doc = |n: Option<&dyn Fn(&mut Document) -> Node>| {
        let mut d = nib_doc();
        add_rect(&mut d, Rect::new(46.0, 45.0, 54.0, 55.0), false);
        let n = n.map(|make| make(&mut d));
        match n {
            Some(n) => holding(d, n),
            None => d,
        }
    };
    let hidden = |d: &mut Document| {
        let mut n = nib_line(d, black());
        n.visible = false;
        n
    };
    assert_eq!(output_bounds(&doc(Some(&hidden))), output_bounds(&doc(None)), "a hidden path");
    let unpainted = |d: &mut Document| nib_line(d, Paint::None);
    assert_eq!(output_bounds(&doc(Some(&unpainted))), art_bounds(&doc(Some(&unpainted))), "a stroke without a paint");
    let transparent_stroke = |d: &mut Document| {
        let mut n = nib_line(d, black());
        n.appearance.stroke_mut().unwrap().opacity = 0.0;
        n
    };
    let d = doc(Some(&transparent_stroke));
    assert_eq!(output_bounds(&d), art_bounds(&d), "a fully transparent stroke");
    let transparent_instances = |d: &mut Document| {
        let line = transparent_stroke(d);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(line) });
        let instances = (0..=4096)
            .map(|_| Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Nib".into(), xf: craft_geom::Affine::IDENTITY })))
            .collect();
        Node::group(d.alloc_id(), instances)
    };
    let d = doc(Some(&transparent_instances));
    assert_eq!(output_bounds(&d), art_bounds(&d), "fully transparent symbol strokes after the placement budget");
    let transparent_object = |d: &mut Document| {
        let mut n = nib_line(d, black());
        n.opacity = 0.0;
        n
    };
    let d = doc(Some(&transparent_object));
    assert_eq!(output_bounds(&d), art_bounds(&d), "a fully transparent object");
    let unknown = |d: &mut Document| {
        let mut n = nib_line(d, black());
        n.appearance.stroke_mut().unwrap().brush = Some("No Such Brush".into());
        n
    };
    assert_eq!(output_bounds(&doc(Some(&unknown))), art_bounds(&doc(Some(&unknown))), "an unknown brush");
    let clipped = |d: &mut Document| {
        let look = Appearance::basic(Paint::None, Paint::None, 0.0);
        let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(46.0, 45.0, 54.0, 55.0)), look);
        if let NodeKind::Path { clipping, .. } = &mut clip.kind {
            *clipping = true;
        }
        let member = nib_line(d, black());
        Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true })
    };
    assert_eq!(output_bounds(&doc(Some(&clipped))), Some(Rect::new(46.0, 45.0, 54.0, 55.0)), "a clipped member");
}

/// Fit to Artwork Bounds measures the brush art of a path, of a path in a group and of a symbol
/// instance, on an artboard the 1 pt stroke misses too, and an artboard past the brush art has none.
#[test]
fn artboard_bounds_hold_brush_art() {
    let black = || Paint::solid(Color::BLACK);
    let mut d = nib_doc();
    let line = nib_line(&mut d, black());
    let plain = holding(d, line);

    let mut d = nib_doc();
    let line = nib_line(&mut d, black());
    let group = Node::group(d.alloc_id(), vec![Arc::new(line)]);
    let grouped = holding(d, group);

    let mut d = nib_doc();
    let line = nib_line(&mut d, black());
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(line) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Nib".into(), xf: craft_geom::Affine::IDENTITY });
    let placed = holding(d, instance);

    for (what, d) in [("a path", plain), ("a group", grouped), ("an instance", placed)] {
        let mut renderer = Renderer::new();
        for board in [Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(30.0, 40.0, 45.0, 60.0)] {
            let b = art_bounds_on(&d, board).unwrap();
            let off = [b.x0 - 40.0, b.y0 - 30.0, b.x1 - 60.0, b.y1 - 70.0].iter().fold(0.0, |most: f64, o| most.max(o.abs()));
            assert!(off < 0.5, "{what} on {board:?}: {b:?}");
            assert_eq!(renderer.art_bounds_on(&d, board), Some(b), "{what} on {board:?}, through a renderer");
            assert!(has_art_on_any(&d, [board]), "{what} on {board:?}");
        }
        let past = Rect::new(0.0, 40.0, 35.0, 60.0);
        assert_eq!(art_bounds_on(&d, past), None, "{what} past its brush art");
        assert_eq!(renderer.art_bounds_on(&d, past), None, "{what} past its brush art, through a renderer");
        assert!(!has_art_on_any(&d, [past]), "{what} past its brush art");
        assert!(has_art_on_any(&d, [past, Rect::new(30.0, 40.0, 45.0, 60.0)]), "{what} on the second artboard");
    }
}

/// A renderer measures an object's brush art once for a pass over artboards.
#[test]
fn a_renderer_keeps_brush_art_bounds_for_the_next_artboard() {
    let mut d = nib_doc();
    let line = nib_line(&mut d, Paint::solid(Color::BLACK));
    let id = line.id;
    let mut d = holding(d, line);
    let board = Rect::new(0.0, 0.0, 100.0, 100.0);
    let mut renderer = Renderer::new();
    assert_eq!(renderer.art_bounds_on(&d, Rect::new(150.0, 0.0, 200.0, 100.0)), None);
    assert_eq!(renderer.pass_brushes.len(), 1, "the line's brush art, measured for an artboard without it");
    let first = renderer.art_bounds_on(&d, board).unwrap();
    assert_eq!(renderer.pass_brushes.len(), 1, "one entry for both artboards");
    // The kept entry holds the line, so an edit makes a new object, which is measured.
    d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().brush = None;
    let plain = renderer.art_bounds_on(&d, board).unwrap();
    assert!(plain.width() < first.width() - 15.0, "without the brush: {plain:?}, with it: {first:?}");
    renderer.let_go_of_measured();
    assert!(renderer.pass_brushes.is_empty(), "the brush art bounds go with the pass");
}

/// The art on each of several artboards is what each one alone has, and the objects of a layer are measured once
/// for all of them, except an object with brush art, which shares a limit with the others on its artboard.
#[test]
fn the_objects_of_a_layer_are_measured_once_for_several_artboards() {
    let board = |i: u32| Rect::new(f64::from(i) * 100.0, 0.0, f64::from(i) * 100.0 + 100.0, 100.0);
    let mut d = nib_doc();
    let square = |d: &mut Document, x: f64| {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 20.0, x + 20.0, 40.0)), look)
    };
    let mut nodes = vec![];
    for i in (0..12).filter(|i| ![2, 5, 7].contains(i)) {
        nodes.extend([20.0, 60.0].map(|x| square(&mut d, board(i).x0 + x)));
    }
    // The nib paints from 185 to 205 pt, onto the artboard at index 2.
    let mut line = nib_line(&mut d, Paint::solid(Color::BLACK));
    line.transform(craft_geom::Affine::translate((145.0, 0.0)), false);
    let mut hidden = square(&mut d, 520.0);
    hidden.visible = false;
    let touching = square(&mut d, 680.0);
    let across = [380.0, 410.0].map(|x| Arc::new(square(&mut d, x)));
    let across = Node::group(d.alloc_id(), across.to_vec());
    let mut sublayer = Node::layer(d.alloc_id(), "Sublayer", vectorcraft_doc::LayerColor::Preset(1));
    sublayer.children_mut().unwrap().push(Arc::new(square(&mut d, 940.0)));
    nodes.extend([line, hidden, touching, across, sublayer]);
    let objects = nodes.len();
    let d = nodes.into_iter().fold(d, holding);

    let boards: Vec<Rect> = (0..12).map(board).collect();
    let alone: Vec<Option<Rect>> = boards.iter().map(|b| art_bounds_on(&d, *b)).collect();
    let empty: Vec<usize> = (0..12).filter(|i| alone[*i].is_none()).collect();
    assert_eq!(empty, [5, 7], "hidden art, and art that only touches the edge");
    OBJECTS_LOOKED_AT.set(0);
    let mut renderer = Renderer::new();
    // The bounds kept with another stroke trimming are let go when the pass begins.
    renderer.trim_key = crate::effects::stroke::trim_key() ^ 1;
    assert_eq!(renderer.art_bounds_on_each(&d, &boards), alone);
    let looked = OBJECTS_LOOKED_AT.get();
    assert!(looked <= objects + boards.len(), "{looked} measures of {objects} objects on {} artboards", boards.len());
    assert!(renderer.pass_layers.is_none(), "the boxes of the objects go with the pass");
    assert!(!has_art_on_any(&d, [boards[5], boards[7]]));
    let in_sublayer = Rect::new(942.0, 0.0, 958.0, 100.0);
    assert!(has_art_on_any(&d, [boards[5], boards[7], in_sublayer]), "the sublayer's square, between two others");
    for (b, art) in boards.iter().zip(&alone) {
        assert_eq!(has_art_on_any(&d, [*b]), art.is_some(), "{b:?}");
    }
}

/// A renderer measures brush art again once a plug-in that only the brush's art uses is installed:
/// that of an object, and that of the objects a layer's Pathfinder and Transform effects draw.
#[test]
fn a_renderer_measures_brush_art_again_when_a_plugin_in_the_brush_is_installed() {
    use craft_geom::{PathData, SubPath};
    use vectorcraft_plugins::wat as tpl;

    let board = Rect::new(0.0, 0.0, 200.0, 100.0);
    let triangle = PathData::single(SubPath::polyline(&[Point::new(5.0, 5.0), Point::new(180.0, 5.0), Point::new(5.0, 95.0)], true));
    let output = serde_json::json!({"objects": [{"path": triangle}]}).to_string();
    for (what, id, layer_effects) in [
        ("an object", "test.render.pass-brush-art", &[][..]),
        ("a layer's evaluated art", "test.render.pass-brush-pieces", &["pathfinder.add", "distort.transform"][..]),
    ] {
        let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
        let mut d = with_brush_kind(nib_doc(), |kind| {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let mut art = Node::path(vectorcraft_doc::NodeId(0), shapes::rectangle(Rect::new(-4.0, -4.0, 4.0, 4.0)), look);
            art.appearance.effects.push(effect(&format!("plugin.{id}"), serde_json::json!({})));
            *kind = vectorcraft_brush::BrushKind::Scatter(vectorcraft_brush::Scatter { art, ..Default::default() });
        });
        let mut look = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
        let rect = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(60.0, 40.0, 80.0, 60.0)), look);
        let mut d = holding(d, rect);
        let layer = Arc::make_mut(&mut d.layers[0]);
        layer.appearance.effects.extend(layer_effects.iter().map(|id| effect(id, serde_json::json!({"moveH": 5}))));

        let mut renderer = Renderer::new();
        let before = renderer.art_bounds_on(&d, board);
        assert_eq!(before, art_bounds_on(&d, board), "{what} before the plug-in is installed");
        let module = wat::parse_str(tpl::returning(&tpl::manifest(id, "effect", "{}"), &output)).unwrap();
        vectorcraft_plugins::registry::install_bytes(&module).unwrap();
        let after = renderer.art_bounds_on(&d, board);
        let fresh = art_bounds_on(&d, board);
        assert!(vectorcraft_plugins::registry::remove(id), "the plug-in was installed");
        assert_ne!(fresh, before, "the plug-in changes the brush art of {what}");
        assert_eq!(after, fresh, "{what} once the plug-in is installed");
    }
}

/// Brush art that is not drawn takes no part in Fit to Artwork Bounds: a member of a clipping group,
/// a transparent object, and an object that a layer's Pathfinder effect takes. The pieces that the
/// effect makes count with theirs.
#[test]
fn artboard_bounds_hold_only_the_brush_art_that_is_drawn() {
    let board = Rect::new(0.0, 0.0, 200.0, 100.0);
    let shape = Rect::new(46.0, 45.0, 54.0, 55.0);
    let mut d = nib_doc();
    let mut clip = Node::path(d.alloc_id(), shapes::rectangle(shape), Appearance::basic(Paint::None, Paint::None, 0.0));
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let member = nib_line(&mut d, Paint::solid(Color::BLACK));
    let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true });
    let d = holding(d, group);
    assert_eq!(art_bounds_on(&d, board), Some(shape), "a clipped member");

    let mut d = nib_doc();
    let mut line = nib_line(&mut d, Paint::solid(Color::BLACK));
    line.opacity = 0.0;
    let d = holding(d, line);
    assert_eq!(output_bounds(&d), art_bounds_on(&d, board), "a transparent object");

    // Unite paints its piece as the frontmost object, so the brush art of the other one goes.
    for brush_in_front in [false, true] {
        let mut d = nib_doc();
        let l = d.layers[0].id;
        for (i, brushed) in [!brush_in_front, brush_in_front].into_iter().enumerate() {
            let mut look = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0);
            look.stroke_mut().unwrap().brush = brushed.then(|| "3 pt. Round".into());
            let rect = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(50.0, 40.0, 70.0, 60.0)), look);
            d.insert(Some(l), i, rect).unwrap();
        }
        let params = serde_json::json!({});
        let layer = Arc::make_mut(&mut d.layers[0]);
        layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params, visible: true });
        let b = art_bounds_on(&d, board).unwrap();
        let left = if brush_in_front { 40.0 } else { 49.5 };
        assert!((b.x0 - left).abs() < 0.6, "the brushed object in front: {brush_in_front}, {b:?}");
        assert_eq!(Renderer::new().art_bounds_on(&d, board), Some(b), "the brushed object in front: {brush_in_front}");
    }

    // A group that clips paints none of its members' strokes.
    let [plain, brushed] = [false, true].map(|brushed| {
        let mut d = nib_doc();
        let mut line = nib_line(&mut d, Paint::solid(Color::BLACK));
        if !brushed {
            line.appearance.stroke_mut().unwrap().brush = None;
        }
        let clip = Node::group(d.alloc_id(), vec![Arc::new(line)]);
        let member = Node::path(d.alloc_id(), shapes::rectangle(shape), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true });
        holding(d, group)
    });
    assert_eq!(art_bounds_on(&brushed, board), art_bounds_on(&plain, board), "a clipping group's member");
    assert_eq!(output_bounds(&brushed), output_bounds(&plain), "a clipping group's member in an export");
}

/// `d` with its brush made `kind`.
fn with_brush_kind(mut d: Document, kind: impl FnOnce(&mut vectorcraft_brush::BrushKind)) -> Document {
    let mut lib = vectorcraft_brush::library(&d);
    kind(&mut lib.iter_mut().find(|b| b.name == "3 pt. Round").unwrap().kind);
    vectorcraft_brush::store(&mut d, &lib);
    d
}

/// The random values of a brush come from the whole path. Each contour of a Pathfinder piece counts
/// alone, with the brush art it has in the whole piece, and an artboard between them has no art.
#[test]
fn artboard_bounds_measure_each_contour_of_a_randomly_brushed_piece() {
    use vectorcraft_brush::{Bristle, BrushKind, Scatter};
    type SetKind = fn(&mut BrushKind);
    let calligraphic = |kind: &mut BrushKind| {
        let BrushKind::Calligraphic(c) = kind else { panic!("the 3 pt. Round brush") };
        (c.variation, c.modes) = ([0.0, 0.0, 10.0], None);
    };
    let scatter = |kind: &mut BrushKind| {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let art = Node::path(vectorcraft_doc::NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 4.0)), look);
        *kind = BrushKind::Scatter(Scatter { art, size: (50.0, 150.0), scatter: (-200.0, 200.0), ..Default::default() });
    };
    let bristle = |kind: &mut BrushKind| *kind = BrushKind::Bristle(Bristle { size: 10.0, ..Default::default() });
    let kinds: [(&str, SetKind); 3] = [("calligraphic", calligraphic), ("scatter", scatter), ("bristle", bristle)];
    for (what, kind) in kinds {
        let mut d = with_brush_kind(nib_doc(), kind);
        let l = d.layers[0].id;
        for (i, x) in [30.0, 120.0].into_iter().enumerate() {
            let mut look = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0);
            look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
            let rect = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 40.0, x + 20.0, 60.0)), look);
            d.insert(Some(l), i, rect).unwrap();
        }
        let params = serde_json::json!({});
        let layer = Arc::make_mut(&mut d.layers[0]);
        layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params, visible: true });
        let on = |x0: f64, x1: f64| art_bounds_on(&d, Rect::new(x0, 0.0, x1, 100.0));
        let (left, right) = (on(0.0, 60.0).unwrap(), on(110.0, 200.0).unwrap());
        assert!(left.x1 < 84.0 && right.x0 > 86.0, "{what}, each contour alone: {left:?}, {right:?}");
        let (parts, whole) = (left.union(right), output_bounds(&d).unwrap());
        let off =
            [parts.x0 - whole.x0, parts.y0 - whole.y0, parts.x1 - whole.x1, parts.y1 - whole.y1].iter().fold(0.0, |most: f64, o| most.max(o.abs()));
        assert!(off < 1e-6, "{what}, the contours as the whole piece draws them: {parts:?}, {whole:?}");
        assert_eq!(on(84.5, 85.5), None, "{what}, between the contours");
    }
}

/// The mask of a clipping layer with a Pathfinder effect, kept past the budget of Add or clipping under
/// Trap, is one object with its brush art, also on an artboard that only the art to the side of the
/// mask overlaps.
#[test]
fn artboard_bounds_hold_a_kept_mask_with_its_brush_art() {
    for trap in [false, true] {
        kept_mask_with_brush_art(trap);
    }
}

fn kept_mask_with_brush_art(trap: bool) {
    let mut d = with_brush_kind(nib_doc(), |kind| {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let art = Node::path(vectorcraft_doc::NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 4.0)), look);
        // Each copy lies 40 pt to one side of the path.
        *kind = vectorcraft_brush::BrushKind::Scatter(vectorcraft_brush::Scatter { art, scatter: (1000.0, 1000.0), ..Default::default() });
    });
    let l = d.layers[0].id;
    let mask = nib_line(&mut d, Paint::solid(Color::BLACK));
    d.insert(Some(l), 0, mask).unwrap();
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let member = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(150.0, 40.0, 160.0, 60.0)), look);
    d.insert(Some(l), 1, member).unwrap();
    let layer = Arc::make_mut(&mut d.layers[0]);
    if let NodeKind::Layer { clip, .. } = &mut layer.kind {
        *clip = true;
    }
    if trap {
        let params = serde_json::json!({});
        layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params, visible: true });
    } else {
        crate::tests::add_past_its_budget(layer);
    }
    let on = |x0: f64, x1: f64| art_bounds_on(&d, Rect::new(x0, 0.0, x1, 100.0));
    let whole = on(0.0, 100.0).unwrap();
    assert!(whole.width() > 40.0, "the line and the copies beside it: {whole:?}");
    assert_eq!(on(45.0, 55.0), Some(whole), "an artboard with the line");
    let beside = [on(5.0, 15.0), on(85.0, 95.0)];
    assert_eq!(beside.iter().flatten().collect::<Vec<_>>(), [&whole], "an artboard with the copies: {beside:?}");
}

/// A document whose clipping paths make too many copies is sized with them open. An unpainted path adds
/// nothing itself, and one that paints counts with its copies.
#[test]
fn a_size_with_open_clips_holds_the_members_and_the_painted_copies() {
    let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let copies = vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 15, "copies": 2}), visible: true };
    for (look, picked, want) in [
        (Appearance::default(), false, Rect::new(20.0, 0.0, 30.0, 10.0)),
        (Appearance::default(), true, Rect::new(0.0, 0.0, 40.0, 10.0)),
        (black.clone(), false, Rect::new(0.0, 0.0, 40.0, 10.0)),
    ] {
        let mut d = Document::new(200.0, 200.0);
        let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
        clip.appearance.effects.push(copies.clone());
        clip.set_clipping_path(true);
        let member = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 0.0, 30.0, 10.0)), black.clone());
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(member)]);
        group.set_clips(true);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, group).unwrap();
        assert!(opened_for_size(&d, &d.layers, &|_| picked).is_none(), "the copies fit");
        assert_eq!(shown_art_bounds(&with_clips_opened(&d, &d.layers, &|_| picked, 100)), Some(want), "picked: {picked}");
    }
}

#[test]
fn a_size_with_open_clips_keeps_the_copies_that_the_holder_paints() {
    let stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
    for layer in [false, true] {
        let mut d = Document::new(200.0, 200.0);
        let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        clip.appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: serde_json::json!({"moveH": 15, "copies": 2}),
            visible: true,
        });
        let member = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(12.0, 0.0, 20.0, 10.0)), Appearance::default_art());
        let children = vec![Arc::new(clip), Arc::new(member)];
        let holder = if layer {
            let holder = Arc::make_mut(&mut d.layers[0]);
            *holder.children_mut().unwrap() = children;
            holder
        } else {
            let group = Arc::new(Node::group(d.alloc_id(), children));
            let children = Arc::make_mut(&mut d.layers[0]).children_mut().unwrap();
            children.push(group);
            Arc::make_mut(children.last_mut().unwrap())
        };
        holder.appearance = stroke.clone().into();
        holder.set_clips(true);
        let opened = with_clips_opened(&d, &d.layers, &|_| false, 100);
        let bounds = shown_art_bounds(&opened).unwrap();
        assert!(bounds.x0 < 1.0 && bounds.x1 > 39.0, "{bounds:?}");
    }
}

/// The fill of a group around a clip group paints the shape of its path, shown or hidden, so the size holds
/// the copies of that path.
#[test]
fn a_size_with_open_clips_keeps_the_shape_that_a_group_around_it_paints() {
    let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    for visible in [true, false] {
        let mut d = Document::new(200.0, 200.0);
        let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        clip.appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: serde_json::json!({"moveH": 15, "copies": 2}),
            visible: true,
        });
        clip.set_clipping_path(true);
        clip.visible = visible;
        let member = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(12.0, 0.0, 20.0, 10.0)), Appearance::default());
        let mut clipped = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(member)]);
        clipped.set_clips(true);
        let within = Node::group(d.alloc_id(), vec![Arc::new(clipped)]);
        let mut around = Node::group(d.alloc_id(), vec![Arc::new(within)]);
        around.appearance = black.clone().into();
        d.insert(Some(d.layers[0].id), 0, around).unwrap();
        for drawn in [&d, &with_clips_opened(&d, &d.layers, &|_| false, 100)] {
            let bounds = shown_art_bounds(drawn).unwrap();
            assert!((bounds.x0 - 0.0).abs() < 1e-6 && (bounds.x1 - 40.0).abs() < 1e-6, "visible: {visible}, {bounds:?}");
        }
    }
}

#[test]
fn a_picked_unpainted_clip_is_measured_by_its_region() {
    let mut d = Document::new(200.0, 200.0);
    let stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
    let mut square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), stroke);
    square.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveH": 15, "copies": 2}),
        visible: true,
    });
    let mut clip = Node::group(d.alloc_id(), vec![Arc::new(square)]);
    clip.set_clipping_path(true);
    let id = clip.id;
    let mut holder = Node::group(d.alloc_id(), vec![Arc::new(clip)]);
    holder.set_clips(true);
    d.insert(Some(d.layers[0].id), 0, holder).unwrap();

    let opened = with_clips_opened(&d, &d.layers, &|n| n.id == id, 100);
    let bounds = shown_art_bounds(&opened).unwrap();
    assert!((bounds.x0 - 0.0).abs() < 1e-6 && (bounds.x1 - 40.0).abs() < 1e-6, "{bounds:?}");
}

/// A clipping path that clips to where its members overlap, picked for a size, counts by that region.
#[test]
fn a_size_with_open_clips_holds_the_overlap_of_a_picked_path() {
    let copies = vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 5, "copies": 1}), visible: true };
    let mut d = Document::new(200.0, 200.0);
    let mut square = |x| Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 50.0, 10.0)), Appearance::default());
    let (mut first, second, member) = (square(0.0), square(40.0), square(45.0));
    first.appearance.effects.push(copies);
    let mut clip = Node::group(d.alloc_id(), vec![Arc::new(first), Arc::new(second)]);
    clip.extras_mut().clip_intersect = true;
    clip.set_clipping_path(true);
    let picked = clip.id;
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(member)]);
    group.set_clips(true);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, group).unwrap();
    let opened = with_clips_opened(&d, &d.layers, &|n| n.id == picked, 100);
    let region = opened.node(picked).and_then(|n| n.geometric_bounds()).unwrap();
    assert!((region.x0 - 40.0).abs() < 1e-6 && (region.x1 - 55.0).abs() < 1e-6, "{region:?}");
}

/// A group in an open clipping path that clips to where its members overlap counts by that region, and the
/// member beside it keeps its paint.
#[test]
fn an_open_clipping_path_holds_the_overlap_of_a_group_in_it() {
    let square = |id, x| {
        let stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 50.0, 10.0)), stroke))
    };
    let mut overlap = Node::group(NodeId(903), vec![square(901, 0.0), square(902, 40.0)]);
    overlap.extras_mut().clip_intersect = true;
    let clip = Node::group(NodeId(905), vec![Arc::new(overlap), square(904, 100.0)]);
    let drawn = crate::effects::drawn_clip(true, &clip).unwrap();
    let [region, beside] = drawn.children().unwrap().as_slice() else { panic!("the group and the member beside it") };
    let b = region.geometric_bounds().unwrap();
    assert!((b.x0 - 40.0).abs() < 1e-6 && (b.x1 - 50.0).abs() < 1e-6, "{b:?}");
    assert_eq!(*beside, square(904, 100.0));
}

/// The picked clipping paths share the room for their copies: one that does not fit after the first is
/// measured without them, but what a path or its holder paints keeps its copies.
#[test]
fn the_picked_paths_of_a_size_with_open_clips_share_the_room_for_copies() {
    let copies = vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 15, "copies": 2}), visible: true };
    let square = |id, look| {
        let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
        n.appearance.effects.push(copies.clone());
        n.set_clipping_path(true);
        n
    };
    let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let mut d = Document::new(200.0, 200.0);
    for (i, (look, holder)) in [
        (Appearance::default(), Appearance::default()),
        (Appearance::default(), Appearance::default()),
        (black.clone(), Appearance::default()),
        (Appearance::default(), black),
    ]
    .into_iter()
    .enumerate()
    {
        let mut group = Node::group(NodeId(800 + i as u64), vec![Arc::new(square(700 + i as u64, look))]);
        group.appearance = holder.into();
        group.set_clips(true);
        d.insert(Some(d.layers[0].id), i, group).unwrap();
    }
    // Each path makes three squares, and the first of them holds its copies in any room.
    for (room, second) in [(1, 10.0), (5, 10.0), (6, 40.0)] {
        let opened = with_clips_opened(&d, &d.layers, &|_| true, room);
        let clip = |id| opened.node(NodeId(id)).unwrap();
        let width = |id| clip(id).geometric_bounds().unwrap().width().round();
        assert_eq!([width(700), width(701)], [40.0, second], "room for {room}");
        for id in [702, 703] {
            assert_eq!(clip(id).appearance.effects, std::slice::from_ref(&copies), "{id}, room for {room}");
        }
    }
}

/// Below an effect that places art by its box, a group whose clipping path makes copies is measured where it
/// draws while the outlines have room: showing all its members would move the art.
#[test]
fn sizes_below_an_effect_placed_by_its_box_keep_the_clip_of_copies() {
    let fx = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let clipped = |id: u64| {
        let mut clip = Node::path(NodeId(id + 1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        clip.appearance.effects.push(fx("distort.transform", serde_json::json!({"moveH": 10, "copies": 1})));
        let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let art = Node::path(NodeId(id + 2), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 10.0)), black);
        let mut n = Node::group(NodeId(id), vec![Arc::new(clip), Arc::new(art)]);
        n.set_clips(true);
        n
    };
    let half = || fx("distort.transform", serde_json::json!({"scaleH": 50}));
    let warp = || fx("warp.arc", serde_json::json!({"bend": 50}));
    let with = |mut n: Node, effect| {
        n.appearance.effects.push(effect);
        n
    };
    let doc = |n: Node| {
        let mut d = Document::new(200.0, 200.0);
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        d
    };
    let around = || Node::group(NodeId(710), vec![Arc::new(clipped(700))]);
    let instance = Node::new(NodeId(711), NodeKind::SymbolInstance { symbol: "Clipped".into(), xf: craft_geom::Affine::IDENTITY });
    let mut shown = doc(with(instance, half()));
    shown.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Clipped".into(), art: Arc::new(clipped(700)) });
    let size = |d: &Document| shown_art_bounds(d).unwrap();
    let cases = [
        ("the group", doc(with(clipped(700), half()))),
        ("a group around it", doc(with(around(), half()))),
        ("a warp", doc(with(around(), warp()))),
        ("an instance", shown),
    ];
    for (what, d) in cases {
        let (want, got) = (size(&d), size(&with_clips_opened(&d, &d.layers, &|_| false, 100)));
        let far = [want.x0 - got.x0, want.y0 - got.y0, want.x1 - got.x1, want.y1 - got.y1].into_iter().fold(0.0, |far: f64, by| far.max(by.abs()));
        assert!(far < 1e-6, "{what}: {got:?}, not {want:?}");
    }

    // An effect that only moves the art does not need its box, so the group opens.
    let moved = doc(with(clipped(700), fx("distort.transform", serde_json::json!({"moveH": 30}))));
    assert_eq!(size(&with_clips_opened(&moved, &moved.layers, &|_| false, 100)).width().round(), 100.0);
    // Two outlines of two squares share the room for copies.
    let mut two = doc(with(clipped(700), half()));
    two.insert(Some(two.layers[0].id), 1, with(clipped(720), half())).unwrap();
    for (room, clips) in [(4, [true, true]), (3, [true, false])] {
        let opened = with_clips_opened(&two, &two.layers, &|_| false, room);
        assert_eq!([700, 720].map(|id| opened.node(NodeId(id)).unwrap().clips()), clips, "room for {room}");
    }
    // Measuring the same group again takes no more of it.
    let room = crate::effects::ClipRoom::new(4);
    for id in [700, 700, 720] {
        let clip = two.node(NodeId(id)).unwrap().clipping_path().unwrap();
        assert_eq!(room.region(clip).unwrap().geometric_bounds(), Some(Rect::new(0.0, 0.0, 20.0, 10.0)), "{id}");
    }
    // The art of a symbol shows when it is hidden itself.
    let instance = Node::new(NodeId(711), NodeKind::SymbolInstance { symbol: "Hidden".into(), xf: craft_geom::Affine::IDENTITY });
    let mut root = doc(with(instance, half()));
    let art = Arc::new(Node { visible: false, ..clipped(700) });
    root.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Hidden".into(), art });
    assert!(with_clips_opened(&root, &root.layers, &|_| false, 100).symbols[0].art.clips());
    // One that is hidden takes none of it, nor does one in a symbol that nothing shows.
    let mut hidden = doc(Node { visible: false, ..with(clipped(700), half()) });
    hidden.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Unused".into(), art: Arc::new(with(clipped(740), half())) });
    hidden.insert(Some(hidden.layers[0].id), 1, with(clipped(720), half())).unwrap();
    let opened = with_clips_opened(&hidden, &hidden.layers, &|_| false, 2);
    assert_eq!([700, 720].map(|id| opened.node(NodeId(id)).unwrap().clips()), [false, true]);
    assert!(!opened.symbols[0].art.clips());
}

/// The original shapes that a Shaper group keeps are not drawn, so a clipping path in them that makes copies
/// makes no size approximate.
#[test]
fn copied_clips_in_the_original_shapes_of_a_shaper_group_are_not_shown() {
    let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
    let mut clip = square(701);
    let params = serde_json::json!({"moveH": 10, "copies": 1});
    clip.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    let mut source = Node::group(NodeId(700), vec![Arc::new(clip), Arc::new(square(702))]);
    source.set_clips(true);
    let mut group = Node::group(NodeId(703), vec![Arc::new(source), Arc::new(square(704))]);
    let d = Document::new(200.0, 200.0);
    assert!(shows_copied_clip(&d, vec![Arc::new(group.clone())]));
    group.extras_mut().shaper = Some(Box::default());
    assert!(!shows_copied_clip(&d, vec![Arc::new(group)]));
}

#[test]
fn art_bounds_end_at_a_clipping_layers_clip() {
    let mut d = Document::new(40.0, 30.0);
    // The layer clips its art to its first object (added last): what lies beyond isn't drawn.
    add_rect(&mut d, Rect::new(-100.0, -100.0, 200.0, 200.0), false);
    add_rect(&mut d, Rect::new(2.0, 3.0, 20.0, 10.0), false);
    let layer = std::sync::Arc::make_mut(&mut d.layers[0]);
    if let NodeKind::Layer { clip, .. } = &mut layer.kind {
        *clip = true;
    }
    assert_eq!(art_bounds(&d), Some(Rect::new(2.0, 3.0, 20.0, 10.0)));
}
