use craft_geom::{Point, shapes};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, CharStyle, Node, NodeKind, TextObject};

use super::png::{PngOptions, encode, pixels_per_metre};
use super::*;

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
            let mut d = d.clone();
            let plain = n.visual_bounds().unwrap();
            n.appearance.effects.push(shadow_right());
            let l = d.layers[0].id;
            d.insert(Some(l), 0, n).unwrap();
            let b = art_bounds(&d).unwrap();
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
