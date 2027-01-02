use craft_geom::shapes;
use vectorcraft_color::cms::{self, IccProfile, ProfileKind};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Node};

use super::jpeg::{self, ColorModel, JpegOptions, Method};
use super::*;

/// The segments before the image data: (marker, payload).
fn segments(file: &[u8]) -> Vec<(u8, &[u8])> {
    let mut out = vec![];
    let mut i = 2;
    while i + 4 <= file.len() && file[i] == 0xFF {
        let marker = file[i + 1];
        let len = u16::from_be_bytes([file[i + 2], file[i + 3]]) as usize;
        out.push((marker, &file[i + 4..i + 2 + len]));
        if marker == 0xDA {
            break;
        }
        i += 2 + len;
    }
    out
}

/// The frame header (SOF0/SOF2…): (marker, component count).
fn frame(file: &[u8]) -> (u8, u8) {
    let (m, p) = segments(file).into_iter().find(|(m, _)| (0xC0..=0xC2).contains(m)).expect("SOF");
    (m, p[5])
}

/// Every APP2 ICC chunk joined in order.
fn icc(file: &[u8]) -> Option<Vec<u8>> {
    let chunks: Vec<&[u8]> =
        segments(file).into_iter().filter(|(m, p)| *m == 0xE2 && p.starts_with(b"ICC_PROFILE\0")).map(|(_, p)| &p[14..]).collect();
    (!chunks.is_empty()).then(|| chunks.concat())
}

fn noise(w: u32, h: u32, channels: usize) -> Vec<u8> {
    let mut x: u32 = 0x9e37_79b9;
    (0..w as usize * h as usize * channels)
        .map(|i| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            // Smooth ramps plus a little noise, as photos and gradients are.
            ((i / channels) as u32 % w * 255 / w) as u8 ^ (x >> 29) as u8
        })
        .collect()
}

/// JFIF describes one- and three-component images, so its APP0 segment must not head a CMYK
/// frame: the file would say two different things about its colours and a strict reader rejects
/// it. A CMYK JPEG carries the Adobe APP14 marker instead, as Adobe's own do (#3084).
#[test]
fn a_cmyk_jpeg_is_not_labelled_jfif() {
    let px = noise(16, 16, 4);
    let o = JpegOptions { color_model: ColorModel::Cmyk, ..Default::default() };
    let file = jpeg::encode(&px, 16, 16, 90, Some(300.0), &o).unwrap();
    let markers: Vec<u8> = segments(&file).into_iter().map(|(m, _)| m).collect();
    assert_eq!(frame(&file).1, 4, "four components");
    assert!(!markers.contains(&0xE0), "no APP0/JFIF: {markers:02x?}");
    assert!(markers.contains(&0xEE), "the Adobe APP14 marker names the colours: {markers:02x?}");
    assert!(icc(&file).is_some(), "the CMYK profile is still embedded");
    assert_eq!(&file[..2], &[0xFF, 0xD8], "the file still starts at SOI");
    // The resolution JFIF carried moves to EXIF, where a reader looks when there is no JFIF.
    let exif = segments(&file).into_iter().find(|(m, _)| *m == 0xE1).expect("APP1/EXIF").1;
    assert!(exif.starts_with(b"Exif\0\0"), "{:02x?}", &exif[..8.min(exif.len())]);
    // Big-endian TIFF with XResolution (282), YResolution (283) and ResolutionUnit (296).
    assert_eq!(&exif[6..10], b"MM\0*");
    // "Exif\0\0" then the TIFF header (8 bytes) and the entry count (2), so entries start at 16.
    let tags: Vec<u16> = (0..3).map(|i| u16::from_be_bytes([exif[16 + i * 12], exif[17 + i * 12]])).collect();
    assert_eq!(tags, [282, 283, 296], "{tags:?}");
    // No resolution asked for: nothing stands in for the dropped segment.
    let plain = jpeg::encode(&px, 16, 16, 90, None, &o).unwrap();
    let markers: Vec<u8> = segments(&plain).into_iter().map(|(m, _)| m).collect();
    assert!(!markers.contains(&0xE0) && !markers.contains(&0xE1), "{markers:02x?}");

    // Three- and one-component files keep JFIF, which is what it is for, and their resolution.
    for (model, channels) in [(ColorModel::Rgb, 3), (ColorModel::Gray, 1)] {
        let px = noise(16, 16, channels);
        let o = JpegOptions { color_model: model, ..Default::default() };
        let file = jpeg::encode(&px, 16, 16, 90, Some(300.0), &o).unwrap();
        let markers: Vec<u8> = segments(&file).into_iter().map(|(m, _)| m).collect();
        assert!(markers.contains(&0xE0), "{model:?} keeps JFIF: {markers:02x?}");
        assert_eq!(frame(&file).1, channels as u8);
    }
}

/// An XMP packet goes in an APP1 segment right after the JFIF segment, or the EXIF one of a CMYK
/// file, and leaves the rest of the file as it was.
#[test]
fn an_xmp_packet_follows_the_jfif_or_exif_segment() {
    let packet = "<x>Zo\u{eb}</x>";
    for (model, first) in [(ColorModel::Rgb, 0xE0), (ColorModel::Cmyk, 0xE1)] {
        let o = JpegOptions { color_model: model, ..Default::default() };
        let plain = jpeg::encode(&noise(16, 8, model.channels()), 16, 8, 90, Some(300.0), &o).unwrap();
        let file = jpeg::with_xmp(plain.clone(), packet).unwrap();
        let (with, mut without) = (segments(&file), segments(&plain));
        assert_eq!((with[0].0, with[1].0), (first, 0xE1), "{model:?}");
        assert!(with[1].1.ends_with(packet.as_bytes()), "{model:?}");
        without.insert(1, with[1]);
        assert_eq!(with, without, "{model:?}: the other segments are as they were");
        let image = craft_image_codecs::decode(&file).unwrap();
        assert_eq!((image.dimensions(), image.meta.xmp.as_deref()), ((16, 8), Some(packet)), "{model:?}");
    }
}

/// A packet that fills its segment is written; one a byte longer, or a file that is not a JPEG, is
/// refused.
#[test]
fn an_xmp_packet_too_long_for_its_segment_is_refused() {
    let plain = jpeg::encode(&noise(8, 8, 3), 8, 8, 90, Some(72.0), &JpegOptions::default()).unwrap();
    let longest = "x".repeat(jpeg::MAX_XMP);
    let file = jpeg::with_xmp(plain.clone(), &longest).unwrap();
    assert_eq!(craft_image_codecs::decode(&file).unwrap().meta.xmp.as_deref(), Some(longest.as_str()));
    assert!(jpeg::with_xmp(plain, &format!("{longest}x")).is_err());
    assert!(jpeg::with_xmp(b"GIF89a".to_vec(), "<x/>").is_err());
}

#[test]
fn size_falls_with_quality() {
    let px = noise(64, 48, 3);
    let size = |q| jpeg::encode(&px, 64, 48, q, None, &JpegOptions::default()).unwrap().len();
    assert!(size(10) < size(50) && size(50) < size(95), "{} {} {}", size(10), size(50), size(95));
    assert_eq!(size(0), size(1), "quality 0 is the lowest the coder has");
}

#[test]
fn methods_write_baseline_or_progressive_frames() {
    let px = noise(40, 30, 3);
    let enc = |method, scans| jpeg::encode(&px, 40, 30, 80, None, &JpegOptions { method, scans, ..Default::default() }).unwrap();
    let sos = |f: &[u8]| f.windows(2).filter(|w| w == &[0xFF, 0xDA]).count();
    let base = enc(Method::Baseline, 3);
    assert_eq!((frame(&base).0, sos(&base)), (0xC0, 1));
    let opt = enc(Method::Optimized, 3);
    assert_eq!(frame(&opt).0, 0xC0, "optimized tables are still baseline");
    assert!(opt.len() < base.len(), "optimized tables are smaller");
    let (p3, p5) = (enc(Method::Progressive, 3), enc(Method::Progressive, 5));
    assert_eq!(frame(&p3).0, 0xC2, "SOF2");
    assert!(sos(&p3) > 1 && sos(&p5) > sos(&p3), "more scans: {} {}", sos(&p3), sos(&p5));
    for f in [&base, &p3, &p5] {
        let back = craft_image_codecs::decode(f)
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
            .unwrap();
        assert_eq!((back.width(), back.height()), (40, 30));
    }
}

/// Brightness, blue difference and red difference vary from square to square.
const RGB_SQUARES: [[u8; 3]; 8] =
    [[208, 48, 48], [48, 160, 64], [48, 80, 208], [232, 232, 232], [24, 24, 24], [232, 200, 40], [160, 64, 176], [80, 176, 200]];

/// 128 × 64 pixels: two rows of four squares, 32 pixels wide and high, in these colors.
fn squares<const N: usize>(colors: [[u8; N]; 8]) -> Vec<u8> {
    (0..128 * 64).flat_map(|i| colors[i / 128 / 32 * 4 + i % 128 / 32]).collect()
}

/// Checks that `file`, a picture of [`squares`] in these colors, is read with the color of each square at its center.
fn assert_squares<const N: usize>(file: &[u8], colors: [[u8; N]; 8], what: &str) {
    let image = craft_image_codecs::decode(file).unwrap_or_else(|e| panic!("{what}: {e}"));
    assert_eq!((image.dimensions(), image.layout().channels()), ((128, 64), N), "{what}");
    let pixels = image.into_data();
    for (i, want) in colors.iter().enumerate() {
        let center = (i / 4 * 32 + 16) * 128 + i % 4 * 32 + 16;
        let got = &pixels[center * N..][..N];
        for (got_one, want_one) in got.iter().zip(want) {
            assert!(got_one.abs_diff(*want_one) <= 8, "{what}, square {i}: {got:?} for {want:?}");
        }
    }
}

/// A file of each color model, method and quality opens with the colors it was written with. One with optimized tables has
/// a scan for each component, and one below quality 90 has fewer samples of some components.
#[test]
fn a_file_opens_with_the_colors_it_was_written_with() {
    let inks = [
        [200, 30, 30, 10],
        [30, 180, 160, 0],
        [20, 30, 200, 40],
        [0, 0, 0, 230],
        [0, 0, 0, 0],
        [120, 90, 0, 60],
        [250, 200, 0, 20],
        [10, 120, 60, 130],
    ];
    let grays = [[10], [40], [80], [120], [160], [200], [230], [255]];
    for method in [Method::Baseline, Method::Optimized, Method::Progressive] {
        for quality in [80, 90] {
            let encode = |px: &[u8], color_model| {
                let o = JpegOptions { color_model, method, ..Default::default() };
                jpeg::encode(px, 128, 64, quality, None, &o).unwrap()
            };
            let what = |model: &str| format!("{model}, {method:?}, quality {quality}");
            assert_squares(&encode(&squares(RGB_SQUARES), ColorModel::Rgb), RGB_SQUARES, &what("RGB"));
            assert_squares(&encode(&squares(inks), ColorModel::Cmyk), inks, &what("CMYK"));
            assert_squares(&encode(&squares(grays), ColorModel::Gray), grays, &what("gray"));
        }
    }
}

/// The squares of [`RGB_SQUARES`] as a baseline file with one scan, whose MCUs hold `h` × `v` blocks of the brightness and
/// one of each color difference. Each block is flat, so its first coefficient describes it.
fn one_scan(h: usize, v: usize) -> Vec<u8> {
    let (wide, high) = (8 * h, 8 * v);
    let mut bits = String::new();
    let mut last = [0; 3];
    for (top, left) in (0..64 / high).flat_map(|row| (0..128 / wide).map(move |column| (row * high, column * wide))) {
        let [r, g, b] = RGB_SQUARES[top / 32 * 4 + left / 32].map(f64::from);
        let samples = [0.299 * r + 0.587 * g + 0.114 * b - 128.0, -0.1687 * r - 0.3313 * g + 0.5 * b, 0.5 * r - 0.4187 * g - 0.0813 * b];
        for (component, blocks) in [h * v, 1, 1].into_iter().enumerate() {
            for _ in 0..blocks {
                let value = samples[component].round() as i32;
                let step = value - std::mem::replace(&mut last[component], value);
                let size = (u32::BITS - step.unsigned_abs().leading_zeros()) as usize;
                bits += &format!("{size:04b}");
                if size > 0 {
                    bits += &format!("{:0size$b}", if step < 0 { step + (1 << size) - 1 } else { step });
                }
                // The end of the block.
                bits.push('0');
            }
        }
    }
    bits += &"1".repeat(bits.len().next_multiple_of(8) - bits.len());
    let huffman = |class: u8, length: usize, values: &[u8]| {
        let mut codes = [0; 16];
        codes[length - 1] = values.len() as u8;
        [&[0xFF, 0xC4, 0, 19 + values.len() as u8, class << 4][..], &codes, values].concat()
    };
    let mut file = [&b"\xFF\xD8\xFF\xDB\0\x43\0"[..], &[8; 64]].concat();
    file.extend([0xFF, 0xC0, 0, 17, 8, 0, 64, 0, 128, 3, 1, ((h << 4) | v) as u8, 0, 2, 0x11, 0, 3, 0x11, 0]);
    file.extend(huffman(0, 4, &[0, 1, 2, 3, 4, 5, 6, 7, 8]));
    file.extend(huffman(1, 1, &[0]));
    file.extend(*b"\xFF\xDA\0\x0C\x03\x01\0\x02\0\x03\0\0\x3F\0");
    for digits in bits.as_bytes().chunks(8) {
        let byte = digits.iter().fold(0, |value, digit| (value << 1) | (digit - b'0'));
        file.push(byte);
        if byte == 0xFF {
            file.push(0);
        }
    }
    file.extend([0xFF, 0xD9]);
    file
}

/// A file opens with its colors when it has fewer samples of the color differences in either direction, one scan or a
/// scan for each component, and when its components are red, green and blue.
#[test]
fn a_file_of_each_layout_opens_with_its_colors() {
    use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
    for (h, v) in [(1, 1), (2, 1), (1, 2), (2, 2), (4, 1)] {
        assert_squares(&one_scan(h, v), RGB_SQUARES, &format!("{h} × {v}, one scan"));
    }
    let encode = |sampling, separate, ty| {
        let mut file = Vec::new();
        let mut encoder = Encoder::new(&mut file, 90);
        encoder.set_sampling_factor(sampling);
        encoder.set_optimized_huffman_tables(separate);
        encoder.encode(&squares(RGB_SQUARES), 128, 64, ty).unwrap();
        let scans = file.windows(2).filter(|w| w == b"\xFF\xDA").count();
        assert_eq!(scans, if separate { 3 } else { 1 }, "the scans of {sampling:?}");
        file
    };
    for sampling in [SamplingFactor::R_4_4_4, SamplingFactor::R_4_2_2, SamplingFactor::R_4_4_0, SamplingFactor::R_4_2_0, SamplingFactor::R_4_1_1] {
        assert_squares(&encode(sampling, true, ColorType::Rgb), RGB_SQUARES, &format!("{sampling:?}, a scan for each component"));
    }
    for separate in [false, true] {
        // The APP14 marker with the transform 0, in place of the JFIF segment, says that the components are the colors.
        let mut file = encode(SamplingFactor::R_4_4_4, separate, ColorType::Ycbcr);
        let jfif = 2..4 + usize::from(u16::from_be_bytes([file[4], file[5]]));
        file.splice(jfif, *b"\xFF\xEE\0\x0EAdobe\0\x64\0\0\0\0\0");
        assert_squares(&file, RGB_SQUARES, &format!("red, green and blue, a scan for each component: {separate}"));
    }
}

#[test]
fn colour_models_write_their_components_and_profiles() {
    for (model, comps, kind) in
        [(ColorModel::Rgb, 3, ProfileKind::Rgb), (ColorModel::Cmyk, 4, ProfileKind::Cmyk), (ColorModel::Gray, 1, ProfileKind::Gray)]
    {
        let o = JpegOptions { color_model: model, ..Default::default() };
        let file = jpeg::encode(&noise(16, 8, model.channels()), 16, 8, 90, Some(150.0), &o).unwrap();
        assert_eq!(frame(&file).1, comps, "{model:?}");
        let p = IccProfile::from_bytes(None, &icc(&file).expect("APP2 ICC")).unwrap();
        assert_eq!(p.kind, kind, "{model:?}");
        // JFIF describes one- and three-component images, so a CMYK file says its resolution in
        // EXIF instead (see `a_cmyk_jpeg_is_not_labelled_jfif`).
        if model == ColorModel::Cmyk {
            let exif = segments(&file).into_iter().find(|(m, _)| *m == 0xE1).expect("APP1/EXIF").1;
            assert!(exif.starts_with(b"Exif\0\0"));
            // "Exif\0\0" (6) + TIFF header (8) + count (2) + three entries (36) + next IFD (4).
            assert_eq!(&exif[56..64], &[0, 0, 0, 150, 0, 0, 0, 1], "150 dots per inch, as a rational");
        } else {
            let app0 = segments(&file).into_iter().find(|(m, _)| *m == 0xE0).unwrap().1;
            assert_eq!(&app0[..5], b"JFIF\0");
            assert_eq!(app0[7..12], [1, 0, 150, 0, 150], "dots per inch");
        }
        let none = jpeg::encode(&noise(16, 8, model.channels()), 16, 8, 90, None, &JpegOptions { embed_icc: false, ..o }).unwrap();
        assert!(icc(&none).is_none());
    }
    // The CMYK file carries the working CMYK space's profile.
    let o = JpegOptions { color_model: ColorModel::Cmyk, ..Default::default() };
    let file = jpeg::encode(&[0; 4], 1, 1, 90, None, &o).unwrap();
    assert_eq!(&icc(&file).unwrap()[..], &cms::icc_bytes(&cms::active_settings().cmyk).unwrap()[..]);
    assert!(jpeg::encode(&[0; 3], 70_000, 1, 90, None, &JpegOptions::default()).is_err(), "too wide");
    assert!(jpeg::encode(&[0; 2], 1, 1, 90, None, &JpegOptions::default()).is_err(), "short buffer");
}

#[test]
fn model_and_method_ids_round_trip() {
    // Saved options name a model or a method by id or label, in any case.
    assert_eq!(ColorModel::from_id("cmyk"), Some(ColorModel::Cmyk));
    assert_eq!(ColorModel::from_id("RGB"), Some(ColorModel::Rgb));
    assert_eq!(ColorModel::from_id("gray"), Some(ColorModel::Gray));
    assert_eq!(ColorModel::from_id("Grayscale"), Some(ColorModel::Gray));
    assert_eq!(ColorModel::from_id("grey"), Some(ColorModel::Gray));
    assert_eq!(ColorModel::from_id("lab"), None);
    assert_eq!(Method::from_id("optimized"), Some(Method::Optimized));
    assert_eq!(Method::from_id("baseline optimized"), Some(Method::Optimized));
    assert_eq!(Method::from_id("Progressive"), Some(Method::Progressive));
    assert_eq!(Method::from_id("bogus"), None);
    assert_eq!(Method::from_id(""), None);
}

/// A 20×10 pt document: a black-ink rectangle on the left half, an RGB red one on the right.
fn ink_doc() -> Document {
    let mut d = Document::new(20.0, 10.0);
    let l = d.layers[0].id;
    let black = Paint::solid(Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k: 1.0 });
    let red = Paint::solid(Color::Rgb { r: 1.0, g: 0.0, b: 0.0 });
    for (rect, paint) in [(Rect::new(0.0, 0.0, 10.0, 10.0), black), (Rect::new(10.0, 0.0, 20.0, 10.0), red)] {
        let id = d.alloc_id();
        d.insert(Some(l), 0, Node::path(id, shapes::rectangle(rect), Appearance::basic(paint, Paint::None, 0.0))).unwrap();
    }
    d
}

#[test]
fn cmyk_exports_keep_the_inks_of_cmyk_colours() {
    let d = ink_doc();
    let o = RasterExportOptions { jpeg: JpegOptions { color_model: ColorModel::Cmyk, ..Default::default() }, ..Default::default() };
    let inks = Renderer::new().render_region_inks(&d, d.artboards[0].rect, 1.0, &o.render_options(RasterFormat::Jpeg));
    assert_eq!(inks.len(), 20 * 10 * 4);
    let at = |x: usize, y: usize| &inks[(y * 20 + x) * 4..][..4];
    assert_eq!(at(3, 5), [0, 0, 0, 255], "black ink alone, not a rich black");
    let red = at(15, 5);
    assert!(red[1] > 200 && red[2] > 200 && red[0] < 40, "RGB red separates to magenta and yellow: {red:?}");
    let file = Renderer::new().export_region(&d, d.artboards[0].rect, RasterFormat::Jpeg, &o).unwrap();
    assert_eq!(frame(&file).1, 4, "4 components");
    let back = craft_image_codecs::decode(&file)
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
        .to_rgb8();
    // test-lint: allow all-unguarded a pixel is always three channels
    assert!(back.get_pixel(3, 5).0.iter().all(|v| *v < 60), "black reads back dark: {:?}", back.get_pixel(3, 5));
    let r = back.get_pixel(15, 5).0;
    assert!(r[0] > 180 && r[1] < 90, "red reads back red: {r:?}");
}

#[test]
fn gray_exports_keep_the_lightness() {
    let d = ink_doc();
    let o = RasterExportOptions { jpeg: JpegOptions { color_model: ColorModel::Gray, ..Default::default() }, ..Default::default() };
    let file = Renderer::new().export_region(&d, d.artboards[0].rect, RasterFormat::Jpeg, &o).unwrap();
    assert_eq!(frame(&file).1, 1);
    let back = craft_image_codecs::decode(&file)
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
    let red = back.get_pixel(15, 5)[0];
    // sRGB red's relative luminance 0.2126, encoded: about 127.
    assert!((115..=140).contains(&red), "{red}");
}
