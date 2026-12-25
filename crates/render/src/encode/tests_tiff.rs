//! TIFF export: byte order, LZW, colour models and samples, resolution, profile, strips.

use craft_tiff::Tiff;
use craft_tiff::tags;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::Appearance;

use super::jpeg::ColorModel;
use super::tiff::{self as t, ByteOrder, Compression, Image, Layout, Photometric, TiffOptions};
use super::*;

fn ifd0(file: &[u8]) -> craft_tiff::Ifd {
    Tiff::parse(file).expect("a TIFF").ifds.into_iter().next().expect("IFD0")
}

fn tag_u16_vec(ifd: &craft_tiff::Ifd, tag: u16) -> Option<Vec<u16>> {
    ifd.value(tag).map(|v| v.to_u64_vec().into_iter().map(|x| x as u16).collect())
}

fn tag_u32_vec(ifd: &craft_tiff::Ifd, tag: u16) -> Option<Vec<u32>> {
    ifd.value(tag).map(|v| v.to_u64_vec().into_iter().map(|x| x as u32).collect())
}

fn pixels(file: &[u8]) -> Vec<u8> {
    craft_image_codecs::decode_as(craft_image_codecs::Format::Tiff, file).expect("decodes").into_data()
}

/// Straight RGBA: flat areas (as art is) with a transparent corner when `clear`.
fn art(w: u32, h: u32, clear: bool) -> Vec<u8> {
    (0..w * h)
        .flat_map(|i| {
            let (x, y) = (i % w, i / w);
            match (x * 3 / w, y * 2 / h) {
                (0, 0) if clear => [0, 0, 0, 0],
                (0, _) => [200, 30, 40, 255],
                (1, _) => [20, 120, 220, 255],
                _ => [255, 255, 255, 255],
            }
        })
        .collect()
}

fn opts(model: ColorModel) -> TiffOptions {
    TiffOptions { color_model: model, embed_icc: false, ..TiffOptions::default() }
}

#[test]
fn byte_order_writes_an_ii_or_mm_header() {
    let px = art(20, 10, false);
    for (order, magic) in [(ByteOrder::Little, b"II*\0"), (ByteOrder::Big, b"MM\0*")] {
        let file = t::encode_samples(&px, 20, 10, 72.0, None, &TiffOptions { byte_order: order, ..opts(ColorModel::Rgb) }).unwrap();
        assert_eq!(&file[..4], magic);
        let rgb: Vec<u8> = px.chunks(4).flat_map(|p| &p[..3]).copied().collect();
        assert_eq!(pixels(&file), rgb, "{order:?}");
        assert_eq!(ifd0(&file).string(tags::SOFTWARE).as_deref(), Some("VectorCraft"));
    }
    for (s, o) in [("little", ByteOrder::Little), ("MM", ByteOrder::Big), ("mac", ByteOrder::Big), ("ii", ByteOrder::Little), ("big", ByteOrder::Big)]
    {
        assert_eq!(ByteOrder::from_id(s), Some(o), "{s}");
    }
    assert_eq!(ByteOrder::from_id("middle"), None);
}

#[test]
fn lzw_is_smaller_and_decodes_the_same() {
    let px = art(120, 90, true);
    let plain = t::encode_samples(&px, 120, 90, 72.0, None, &TiffOptions { lzw: false, ..opts(ColorModel::Rgb) }).unwrap();
    let lzw = t::encode_samples(&px, 120, 90, 72.0, None, &opts(ColorModel::Rgb)).unwrap();
    assert!(lzw.len() * 4 < plain.len(), "{} vs {}", lzw.len(), plain.len());
    assert_eq!(ifd0(&lzw).u16(tags::COMPRESSION), Some(5));
    assert_eq!(ifd0(&plain).u16(tags::COMPRESSION), Some(1));
    assert_eq!(pixels(&lzw), px, "transparency kept as an alpha channel");
    assert_eq!(pixels(&plain), px);
    let img = craft_image_codecs::decode_as(craft_image_codecs::Format::Tiff, &lzw).unwrap();
    assert_eq!(img.data(), px);
}

#[test]
fn colour_models_write_their_samples() {
    let px = art(9, 6, true);
    let rgba = t::encode_samples(&px, 9, 6, 72.0, None, &opts(ColorModel::Rgb)).unwrap();
    let rgba_ifd = ifd0(&rgba);
    assert_eq!(rgba_ifd.u16(tags::PHOTOMETRIC), Some(2));
    assert_eq!(rgba_ifd.u16(tags::SAMPLES_PER_PIXEL), Some(4));
    assert_eq!(tag_u16_vec(&rgba_ifd, tags::BITS_PER_SAMPLE).as_deref(), Some([8, 8, 8, 8].as_slice()));
    assert_eq!(tag_u16_vec(&rgba_ifd, tags::EXTRA_SAMPLES).as_deref(), Some([2].as_slice()), "unassociated alpha");
    let opaque = art(9, 6, false);
    let rgb = t::encode_samples(&opaque, 9, 6, 72.0, None, &opts(ColorModel::Rgb)).unwrap();
    let rgb_ifd = ifd0(&rgb);
    assert_eq!(rgb_ifd.u16(tags::PHOTOMETRIC), Some(2));
    assert_eq!(rgb_ifd.u16(tags::SAMPLES_PER_PIXEL), Some(3));
    assert!(rgb_ifd.value(tags::EXTRA_SAMPLES).is_none());

    let gray = t::encode_samples(&opaque, 9, 6, 72.0, None, &opts(ColorModel::Gray)).unwrap();
    let gray_ifd = ifd0(&gray);
    assert_eq!(gray_ifd.u16(tags::SAMPLES_PER_PIXEL), Some(1));
    assert_eq!(tag_u16_vec(&gray_ifd, tags::BITS_PER_SAMPLE).as_deref(), Some([8].as_slice()));
    assert_eq!(gray_ifd.u16(tags::PHOTOMETRIC), Some(1), "black is zero");
    let g = pixels(&gray);
    assert_eq!((g[0], g[8]), (super::jpeg::to_gray()([200, 30, 40]), 255), "lightness; white stays white");
    let on_white = t::encode_samples(&px, 9, 6, 72.0, None, &opts(ColorModel::Gray)).unwrap();
    let on_white_ifd = ifd0(&on_white);
    assert_eq!(on_white_ifd.u16(tags::SAMPLES_PER_PIXEL), Some(1), "grey has no alpha: few readers take it");
    assert_eq!(pixels(&on_white)[0], 255, "the transparent corner is white");

    // CMYK: four samples a pixel, ink amounts as given.
    let inks: Vec<u8> = (0..9 * 6 * 4).map(|i| (i * 7 % 256) as u8).collect();
    let cmyk = t::encode_samples(&inks, 9, 6, 72.0, None, &opts(ColorModel::Cmyk)).unwrap();
    let d = ifd0(&cmyk);
    assert_eq!(d.u16(tags::SAMPLES_PER_PIXEL), Some(4));
    assert_eq!(d.u16(tags::PHOTOMETRIC), Some(5), "separated");
    assert_eq!(d.u16(332), Some(1), "CMYK inks");
    let cmyk_img = craft_image_codecs::decode_as(craft_image_codecs::Format::Tiff, &cmyk).unwrap();
    assert_eq!(cmyk_img.data(), inks);
}

#[test]
fn resolution_tags_and_the_profile() {
    let px = art(4, 4, false);
    for (ppi, rational) in [(300.0, (300, 1)), (72.5, (7250, 100))] {
        let file = t::encode_samples(&px, 4, 4, ppi, None, &opts(ColorModel::Rgb)).unwrap();
        let d = ifd0(&file);
        for tag in [tags::X_RESOLUTION, tags::Y_RESOLUTION] {
            let Some(craft_tiff::Value::Rational(v)) = d.value(tag) else { panic!("rational") };
            assert_eq!(v.as_slice(), &[rational]);
        }
        assert_eq!(d.u16(tags::RESOLUTION_UNIT), Some(2), "inches");
    }
    for model in ColorModel::ALL {
        let src = if model == ColorModel::Cmyk { vec![0; 64] } else { px.clone() };
        let file = t::encode_samples(&src, 4, 4, 72.0, None, &TiffOptions { embed_icc: true, ..opts(model) }).unwrap();
        let ifd = ifd0(&file);
        let icc = ifd.bytes(tags::ICC_PROFILE).unwrap();
        assert_eq!(&icc[36..40], b"acsp", "{model:?}: an ICC profile");
        let space: &[u8; 4] = match model {
            ColorModel::Rgb => b"RGB ",
            ColorModel::Cmyk => b"CMYK",
            ColorModel::Gray => b"GRAY",
        };
        assert_eq!(&icc[16..20], space, "{model:?}");
    }
    let file = t::encode_samples(&px, 4, 4, 72.0, None, &opts(ColorModel::Rgb)).unwrap();
    assert!(ifd0(&file).value(tags::ICC_PROFILE).is_none());
}

/// The XMP packet is tag 700 as bytes, in either byte order and beside the alpha channel and the
/// profile, whose tags go before and after it; the pixels are as without it.
#[test]
fn an_xmp_packet_is_tag_700() {
    let px = art(9, 6, true);
    let packet = "<x>Zo\u{eb}</x>";
    for byte_order in ByteOrder::ALL {
        let file = t::encode_samples(&px, 9, 6, 72.0, Some(packet), &TiffOptions { byte_order, ..TiffOptions::default() }).unwrap();
        let ifd = ifd0(&file);
        assert!(matches!(ifd.value(700), Some(craft_tiff::Value::Byte(b)) if b.as_slice() == packet.as_bytes()), "{byte_order:?}");
        let count = usize::from(if byte_order == ByteOrder::Little {
            u16::from_le_bytes([file[8], file[9]])
        } else {
            u16::from_be_bytes([file[8], file[9]])
        });
        let tags: Vec<u16> = (0..count)
            .map(|i| [file[10 + i * 12], file[11 + i * 12]])
            .map(|b| if byte_order == ByteOrder::Little { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
            .collect();
        assert!(tags.is_sorted() && tags.contains(&tags::EXTRA_SAMPLES) && tags.contains(&tags::ICC_PROFILE), "{tags:?}");
        let img = craft_image_codecs::decode_as(craft_image_codecs::Format::Tiff, &file).unwrap();
        assert_eq!(img.meta.xmp.as_deref(), Some(packet), "{byte_order:?}");
        assert_eq!(img.data(), px, "{byte_order:?}");
    }
    let file = t::encode_samples(&px, 9, 6, 72.0, None, &opts(ColorModel::Rgb)).unwrap();
    assert!(ifd0(&file).value(700).is_none());
}

#[test]
fn big_images_take_several_strips_in_either_order() {
    let (w, h) = (300, 100);
    let px = art(w, h, false);
    for order in ByteOrder::ALL {
        for lzw in [false, true] {
            let file = t::encode_samples(&px, w, h, 72.0, None, &TiffOptions { lzw, byte_order: order, ..opts(ColorModel::Gray) }).unwrap();
            let d = ifd0(&file);
            let offsets = tag_u32_vec(&d, tags::STRIP_OFFSETS).unwrap();
            // 300 bytes a row: 27 rows a strip.
            assert_eq!(d.u32(tags::ROWS_PER_STRIP), Some(27));
            assert_eq!(offsets.len(), 4);
            assert!(offsets.iter().all(|o| o % 2 == 0), "strips start on a word");
            assert_eq!(pixels(&file).len(), (w * h) as usize, "{order:?} lzw {lzw}");
        }
    }
}

/// A 45 × 150 pt document with a black ellipse over most of it, off the pixel grid.
fn tall_doc() -> Document {
    let mut d = Document::new(45.0, 150.0);
    let id = d.alloc_id();
    let ellipse = craft_geom::shapes::ellipse(Rect::new(4.3, 6.7, 38.1, 141.2));
    let n = Node::path(id, ellipse, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

/// A grey TIFF drawn in tiles shows what the page drawn in one piece shows, also where tiles meet.
#[test]
fn a_tiled_gray_file_matches_the_page_drawn_whole() {
    let d = tall_doc();
    let region = d.artboards[0].rect;
    for (lzw, order) in [(true, ByteOrder::Little), (false, ByteOrder::Big)] {
        let tiff = TiffOptions { lzw, byte_order: order, embed_icc: true, color_model: ColorModel::Gray };
        let o = RasterExportOptions { ppi: 144.0, tiff, ..Default::default() };
        let ro = RenderOptions { supersample: false, ..o.render_options(RasterFormat::Tiff) };
        let whole = Renderer::new().render_region_with(&d, region, o.scale(), &ro);
        let whole = pixels(&t::encode(&whole, o.ppi, None, &o.tiff).unwrap());
        let file = t::export_gray_tiles(&mut Renderer::new(), &d, region, &o, 40).unwrap();
        let ifd = ifd0(&file);
        assert_eq!((ifd.u32(tags::IMAGE_WIDTH), ifd.u32(tags::IMAGE_LENGTH)), (Some(90), Some(300)));
        assert_eq!(ifd.u16(tags::SAMPLES_PER_PIXEL), Some(1));
        assert_eq!(&ifd.bytes(tags::ICC_PROFILE).unwrap()[16..20], b"GRAY");
        // 90 bytes a row: 91 rows a strip.
        assert_eq!(ifd.u32(tags::ROWS_PER_STRIP), Some(91));
        assert_eq!(tag_u32_vec(&ifd, tags::STRIP_OFFSETS).unwrap().len(), 4);
        let tiled = pixels(&file);
        assert_eq!(tiled.len(), whole.len());
        assert!(whole.contains(&0) && whole.contains(&255), "the page has black and white pixels");
        let off = tiled.iter().zip(&whole).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(off <= Some(3), "a pixel is {off:?} levels off");
    }
}

#[test]
fn a_canceled_tiled_file_is_an_error() {
    let d = tall_doc();
    let tiff = opts(ColorModel::Gray);
    let o = RasterExportOptions { tiff, ..Default::default() };
    let token = vectorcraft_doc::cancel::CancelToken::new();
    let export = || vectorcraft_doc::cancel::scope(&token, None, || t::export_gray(&mut Renderer::new(), &d, d.artboards[0].rect, &o));
    assert!(export().is_ok());
    token.cancel();
    assert_eq!(export(), Err("cancelled".to_string()));
}

/// The rows of a file written as they come fill whole strips and are all there, and pixels stored
/// as they are are refused before any is drawn when they pass the 4 GiB of a TIFF.
#[test]
fn a_file_written_in_rows_refuses_what_it_cannot_store() {
    let layout = |compression| Layout { byte_order: ByteOrder::Little, compression, ppi: 72.0, icc: None, xmp: None };
    let writer = |w, h, compression| t::GrayWriter::new(w, h, layout(compression));
    // 4,096 bytes a row: two rows a strip.
    let mut file = writer(4096, 5, Compression::Lzw).unwrap();
    assert_eq!(file.rows_per_strip(), 2);
    assert!(file.add(&[0; 100]).is_err(), "part of a row");
    assert!(file.add(&[0; 4096]).is_err(), "part of a strip");
    assert!(file.add(&[0; 6 * 4096]).is_err(), "more rows than the image has");
    file.add(&[10; 4 * 4096]).unwrap();
    file.add(&[20; 4096]).unwrap();
    let px = pixels(&file.finish().unwrap());
    assert_eq!((px.len(), px[4 * 4096 - 1], px[4 * 4096]), (5 * 4096, 10, 20));

    let mut short = writer(4096, 5, Compression::Lzw).unwrap();
    short.add(&[0; 2 * 4096]).unwrap();
    assert!(short.finish().is_err(), "three rows are missing");

    assert!(writer(0, 5, Compression::Lzw).is_err());
    let e = writer(65_536, 65_536, Compression::None).err().expect("refused");
    assert!(e.contains("too large for TIFF"), "{e}");
    assert!(writer(65_536, 65_536, Compression::Lzw).is_ok(), "the compressed size is known once it is written");
    // The pixels alone fit in 4 GiB; with the list of the strips they don't. Known before drawing.
    let check = |lzw| t::check_gray_size(65_535, 65_536, &TiffOptions { lzw, ..opts(ColorModel::Gray) });
    assert!(check(false).unwrap_err().contains("too large for TIFF"));
    assert_eq!(check(true), Ok(()));
}

#[test]
fn packbits_and_bilevel_images_decode() {
    // 10 × 3 at one bit a pixel: two bytes a row, WhiteIsZero.
    let rows = [0b1010_1010u8, 0b1100_0000, 0xFF, 0xC0, 0, 0];
    let image = Image { width: 10, height: 3, data: &rows, photometric: Photometric::WhiteIsZero, samples: 1, bits: 1, alpha: false };
    let file = t::write(&image, &Layout { byte_order: ByteOrder::Big, compression: Compression::PackBits, ppi: 72.0, icc: None, xmp: None }).unwrap();
    let d = ifd0(&file);
    assert_eq!(d.u16(tags::SAMPLES_PER_PIXEL), Some(1));
    assert_eq!(tag_u16_vec(&d, tags::BITS_PER_SAMPLE).as_deref(), Some([1].as_slice()));
    assert_eq!(d.u16(tags::COMPRESSION), Some(32773));
    // The decoder turns WhiteIsZero into black-is-zero.
    let dec = craft_image_codecs::decode_as(craft_image_codecs::Format::Tiff, &file).unwrap();
    assert_eq!(dec.width(), 10);
    assert_eq!(dec.height(), 3);
    assert_eq!(
        dec.data(),
        [0, 255, 0, 255, 0, 255, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
        "WhiteIsZero samples are inverted and row padding is ignored"
    );
    // A buffer that doesn't match the size is refused, not written.
    let short = Image { data: &rows[..5], ..image };
    assert!(t::write(&short, &Layout { byte_order: ByteOrder::Little, compression: Compression::None, ppi: 72.0, icc: None, xmp: None }).is_err());
}

#[test]
fn packbits_round_trips() {
    for data in [vec![], vec![7], vec![1, 1, 1, 1, 2, 3, 3, 4, 4, 4], (0..400).map(|i| (i / 3 % 7) as u8).collect(), vec![9; 300]] {
        let mut packed = vec![];
        t::packbits(&data, &mut packed);
        let mut out = vec![];
        let mut i = 0;
        while i < packed.len() {
            let n = packed[i] as i8;
            if n >= 0 {
                out.extend(&packed[i + 1..i + 2 + n as usize]);
                i += 2 + n as usize;
            } else {
                out.extend(std::iter::repeat_n(packed[i + 1], (1 - n as i32) as usize));
                i += 2;
            }
        }
        assert_eq!(out, data);
    }
}

/// TIFF's LZW strips through craft-stream-codecs (#778) read back as the strip they were made of
/// with weezl, the writer before them, and take no more bytes than weezl's: the same bytes until
/// the code table first fills, after which the two clear it at different codes.
#[test]
fn lzw_strips_read_back_as_weezl_reads_them() {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut noise = |n: usize, spread: u64| {
        (0..n)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed % spread) as u8
            })
            .collect::<Vec<u8>>()
    };
    let strips =
        [vec![], vec![7], vec![0; 70_000], noise(8_192, 256), noise(65_536, 4), noise(200_000, 256), (0..=255).cycle().take(30_000).collect()];
    for strip in &strips {
        let weezl = weezl::encode::Encoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8).encode(strip).unwrap();
        let craft = craft_stream_codecs::lzw::encode(strip, true);
        let back = weezl::decode::Decoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8).decode(&craft).unwrap();
        assert!(back == *strip, "{} bytes read back", strip.len());
        assert!(craft.len() <= weezl.len(), "{} bytes: {} against {}", strip.len(), craft.len(), weezl.len());
        // Up to the first table reset (4,093 codes of at most 12 bits) the codes are the same.
        let same = craft.iter().zip(&weezl).take_while(|(a, b)| a == b).count();
        assert!(same >= weezl.len().min(4_300), "{} bytes: the same for {same}", strip.len());
    }
}

#[test]
fn shared_packbits_preserves_packet_bytes_and_append_contract() {
    let mut out = vec![42];
    t::packbits(b"aabbccc", &mut out);
    assert_eq!(out, [42, 3, b'a', b'a', b'b', b'b', 254, b'c']);
    let before = out.clone();
    t::packbits(&[], &mut out);
    assert_eq!(out, before);
    let mut run = vec![];
    t::packbits(&[7; 129], &mut run);
    assert_eq!(run, [129, 7, 0, 7]);
}
