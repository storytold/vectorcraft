//! Targa layouts and alpha.

use super::load::{raster_image, tiff_profile};

/// A Targa header: no image id or color map, image type `kind`, `w` × `h` pixels of `depth` bits,
/// image descriptor `descriptor`.
fn targa_header(kind: u8, w: u16, h: u16, depth: u8, descriptor: u8) -> Vec<u8> {
    let mut f = vec![0, 0, kind, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    f.extend(w.to_le_bytes());
    f.extend(h.to_le_bytes());
    f.extend([depth, descriptor]);
    f
}

/// The limit the app has now decides what Open and Place read: 1,440,000 bytes as RGBA are more than
/// 1 MB and less than 2 MB. The message names both amounts.
#[test]
fn an_image_is_opened_within_the_current_limit() {
    let mut bmp = Vec::new();
    image::RgbImage::new(600, 600).write_to(&mut std::io::Cursor::new(&mut bmp), image::ImageFormat::Bmp).unwrap();
    let open = |max: u64| vectorcraft_doc::with_max_raster_alloc(max, || raster_image(&bmp).map(|i| (i.width, i.height)).map_err(|e| e.to_string()));
    assert_eq!(open(2 << 20), Ok((600, 600)));
    let refused = "an image of 600 × 600 pixels is too large to draw: it needs 2 MB of memory, and one image can use up to 1 MB";
    assert_eq!(open(1 << 20), Err(refused.into()));
}

/// The first page of a classic TIFF uses the file's ICC profile if present and returns `None` if it
/// is missing. A BigTIFF, a later page, or an unreadable first directory uses the decoder's profile.
#[test]
fn a_tiffs_profile_is_the_files_own_only_for_the_first_page_of_a_classic_tiff() {
    use tiff::encoder::{TiffEncoder, TiffKind, colortype::RGB8};
    use tiff::tags::Tag;
    /// Writes an image of one pixel for each NewSubfileType in `kinds`, all with one profile.
    fn write<K: TiffKind>(mut enc: TiffEncoder<&mut std::io::Cursor<Vec<u8>>, K>, kinds: &[u32]) {
        for &kind in kinds {
            let mut image = enc.new_image::<RGB8>(1, 1).unwrap();
            image.encoder().write_tag(Tag::NewSubfileType, kind).unwrap();
            image.encoder().write_tag(Tag::IccProfile, &[5u8; 9][..]).unwrap();
            image.write_data(&[1, 2, 3]).unwrap();
        }
    }
    let file = |big: bool, kinds: &[u32]| {
        let mut file = std::io::Cursor::new(Vec::new());
        if big {
            write(TiffEncoder::new_big(&mut file).unwrap(), kinds)
        } else {
            write(TiffEncoder::new(&mut file).unwrap(), kinds)
        }
        file.into_inner()
    };
    let decoded = Some(vec![7u8; 3]);
    let profile = |bytes: &[u8]| tiff_profile(bytes, decoded.clone());
    assert_eq!(profile(&file(false, &[0, 0])), Some(vec![5; 9]), "the first page");
    let big_endian_without_profile = [
        0x4d, 0x4d, 0, 42, 0, 0, 0, 8, // Classic TIFF header and first directory offset.
        0, 1, // One directory entry.
        1, 0, 0, 4, 0, 0, 0, 1, 0, 0, 0, 1, // ImageWidth, LONG, one value of 1.
        0, 0, 0, 0, // No next directory.
    ];
    assert_eq!(profile(&big_endian_without_profile), None, "the first page of a big-endian classic TIFF without a profile");
    assert_eq!(profile(&file(false, &[1, 0])), decoded, "a later page");
    assert_eq!(profile(&file(true, &[0])), decoded, "a BigTIFF");
    assert_eq!(profile(b"II*\0\x08\0\0\0"), decoded, "no directory");
}

/// A 64 × 64 RGB TIFF at 300 pixels per inch, with an ICC profile and optional layer data.
fn striped_tiff(rows: u32, layers: Option<&[u8]>, orientation: u16) -> Vec<u8> {
    use tiff::encoder::{Rational, TiffEncoder, colortype::RGB8};
    use tiff::tags::{ResolutionUnit, Tag};
    let img = image::RgbImage::from_fn(64, 64, |x, y| image::Rgb([(x * 4) as u8, (y * 4) as u8, ((x ^ y) * 3) as u8]));
    let icc = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::WIDE_GAMUT_RGB).unwrap();
    let mut file = std::io::Cursor::new(Vec::new());
    let mut encoder = TiffEncoder::new(&mut file).unwrap();
    let mut image = encoder.new_image::<RGB8>(64, 64).unwrap();
    image.rows_per_strip(rows).unwrap();
    image.resolution(ResolutionUnit::Inch, Rational { n: 300, d: 1 });
    image.encoder().write_tag(Tag::Orientation, orientation).unwrap();
    image.encoder().write_tag(Tag::IccProfile, &icc[..]).unwrap();
    if let Some(layers) = layers {
        image.encoder().write_tag(Tag::Unknown(37724), layers).unwrap();
    }
    image.write_data(img.as_raw()).unwrap();
    file.into_inner()
}

/// The limit holds for each strip: with 8,000 bytes for one image, a TIFF of 16,384 as RGBA opens with
/// the pixels, profile and resolution it has within a larger limit when its strips take 1,536 each, and
/// not when they take 12,288.
#[test]
fn a_tiff_past_the_limit_opens_a_group_of_strips_at_a_time() {
    use vectorcraft_doc::source::with_free;
    let striped = striped_tiff(8, None, 1);
    let open = |file: &[u8], free: Option<u64>| with_free(free, None, || vectorcraft_doc::with_max_raster_alloc(8_000, || raster_image(file)));
    let whole = raster_image(&striped).unwrap();
    let parts = open(&striped, Some(1 << 40)).unwrap();
    assert_eq!((parts.width, parts.height, parts.ppi, parts.icc_left_out), (64, 64, whole.ppi, false));
    assert_eq!(parts.ppi, Some((300.0, 300.0)));
    let read = |img: &super::load::RasterImage| {
        let mut decoder = image::codecs::png::PngDecoder::new(std::io::Cursor::new(img.blob.bytes.as_slice())).unwrap();
        let icc = image::ImageDecoder::icc_profile(&mut decoder).unwrap();
        (icc, image::DynamicImage::from_decoder(decoder).unwrap())
    };
    let (parts, whole) = (read(&parts), read(&whole));
    assert!(parts.0.is_some() && parts == whole, "the same pixels and profile");
    let large = "an image of 64 × 64 pixels is too large to draw";
    let refused = |file: &[u8], free| open(file, free).err().map(|e| e.to_string()).unwrap_or_default();
    assert!(refused(&striped_tiff(64, None, 1), Some(1 << 40)).starts_with(large), "one strip past the limit");
    assert!(refused(&striped, None).starts_with(large), "free memory unknown");
    assert_eq!(refused(&striped, Some(0)), vectorcraft_doc::source::SourceError::Memory.to_string());
    // The table of the eight strips' offsets, 1,536 bytes apart, with the last one past the file's end.
    let offsets = |at: usize| striped[at..at + 32].as_chunks::<4>().0.iter().map(|v| u32::from_le_bytes(*v)).collect::<Vec<_>>();
    let table = (0..striped.len() - 32).find(|&at| offsets(at).windows(2).all(|o| o[1].checked_sub(o[0]) == Some(1536))).unwrap();
    let mut cut = striped.clone();
    cut[table + 28..table + 32].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(open(&cut, Some(1 << 40)).unwrap().note.as_deref(), Some(super::large_tiff::CUT_SHORT));
    assert_eq!(raster_image(&cut).unwrap().note.as_deref(), Some(super::large_tiff::CUT_SHORT), "within the limit");
    assert_eq!(raster_image(&striped).unwrap().note, None);
    let layered = open(&striped_tiff(8, Some(b"layers"), 1), Some(1 << 40)).unwrap();
    assert_eq!(layered.note.as_deref(), Some(super::large_tiff::LAYERS_LEFT_OUT));
}

#[test]
fn a_large_tiff_keeps_both_layer_and_extra_channel_notes() {
    use tiff::encoder::{TiffEncoder, colortype::RGB8};
    use tiff::tags::{ExtraSamples, Tag};
    use vectorcraft_doc::source::with_free;

    let mut file = std::io::Cursor::new(Vec::new());
    let mut encoder = TiffEncoder::new(&mut file).unwrap();
    let mut image = encoder.new_image::<RGB8>(64, 64).unwrap();
    image.rows_per_strip(8).unwrap();
    image.extra_samples(&[ExtraSamples::Unspecified]).unwrap();
    image.encoder().write_tag(Tag::Unknown(37724), &b"layers"[..]).unwrap();
    image.write_data(&[64, 96, 128, 32].repeat(64 * 64)).unwrap();
    let file = file.into_inner();
    let opened = with_free(Some(1 << 40), None, || vectorcraft_doc::with_max_raster_alloc(8_000, || raster_image(&file))).unwrap();
    let expected = format!("{}. an extra channel of this TIFF image isn't shown", super::large_tiff::LAYERS_LEFT_OUT);
    assert_eq!(opened.note.as_deref(), Some(expected.as_str()));
}

/// A cancel stops a TIFF read a group of strips at a time.
#[test]
fn a_canceled_read_of_a_tiff_past_the_limit_is_a_cancel() {
    use vectorcraft_doc::{cancel, decode, source::with_free};
    let token = cancel::CancelToken::new();
    token.cancel();
    let striped = striped_tiff(8, None, 1);
    let before = decode::decodes();
    let read =
        cancel::scope(&token, None, || with_free(Some(1 << 40), None, || vectorcraft_doc::with_max_raster_alloc(8_000, || raster_image(&striped))));
    assert!(matches!(read, Err(super::EngineError::Cancelled)), "{:?}", read.err());
    assert_eq!(decode::decodes(), before);
}

/// A CMYK TIFF past the limit is placed as it is, with its inks, when each of its strips is within the
/// limit, and shown in tiles; a cancel while its inks are checked is a cancel.
#[test]
fn a_cmyk_tiff_past_the_limit_is_placed_as_it_is() {
    use tiff::encoder::{TiffEncoder, colortype::CMYK8};
    use vectorcraft_doc::cancel;

    for strip_rows in [8, 24] {
        let mut file = std::io::Cursor::new(Vec::new());
        let mut encoder = TiffEncoder::new(&mut file).unwrap();
        let mut image = encoder.new_image::<CMYK8>(64, 64).unwrap();
        image.rows_per_strip(strip_rows).unwrap();
        image.write_data(&[64, 96, 128, 32].repeat(64 * 64)).unwrap();
        let file = file.into_inner();
        vectorcraft_doc::with_max_raster_alloc(8_000, || {
            let rows = vectorcraft_doc::cmyk::InkRows::open(&file).unwrap();
            assert!(rows.held() <= 7_000);
            if strip_rows == 24 {
                assert!(rows.pixels_at_once() < 64 * u64::from(strip_rows));
            }
            let (w, h) = vectorcraft_render::reduced_size(&file).unwrap();
            assert!(w < 64 && h < 64);
        });
        let open = || vectorcraft_doc::with_max_raster_alloc(8_000, || raster_image(&file).map(|image| (image, super::load::size_note(&file))));
        let (placed, note) = open().unwrap();
        assert_eq!((placed.width, placed.height, placed.blob.is_cmyk(), note), (64, 64, true, None));
        assert_eq!(placed.blob.bytes.as_slice(), file);
        let token = cancel::CancelToken::new();
        token.cancel();
        assert!(matches!(cancel::scope(&token, None, open), Err(super::EngineError::Cancelled)));
    }
}

#[test]
fn a_large_tiff_needs_room_for_its_metadata_copies() {
    use vectorcraft_doc::source::{SPARE_MEMORY, SourceError, with_free};

    let room = 5 << 20;
    let file = striped_tiff(8, Some(&vec![51; room + 1]), 1);
    let open = |room| with_free(Some(SPARE_MEMORY + room), None, || vectorcraft_doc::with_max_raster_alloc(8_000, || raster_image(&file)));
    assert_eq!(open(room as u64).err().unwrap().to_string(), SourceError::Memory.to_string());
    assert_eq!(open(8 << 20).unwrap().note.as_deref(), Some(super::large_tiff::LAYERS_LEFT_OUT));
}

/// The XMP packet and the text tags are copied when the file opens too.
#[test]
fn a_large_tiff_needs_room_for_its_xmp_and_text_copies() {
    use tiff::encoder::{TiffEncoder, colortype::RGB8};
    use tiff::tags::Tag;
    use vectorcraft_doc::source::{SPARE_MEMORY, SourceError, with_free};

    let room = 5 << 20;
    for tag in [Tag::Unknown(700), Tag::Artist, Tag::Copyright] {
        let mut file = std::io::Cursor::new(Vec::new());
        let mut encoder = TiffEncoder::new(&mut file).unwrap();
        let mut image = encoder.new_image::<RGB8>(64, 64).unwrap();
        image.rows_per_strip(8).unwrap();
        image.encoder().write_tag(tag, "x".repeat(room).as_str()).unwrap();
        image.write_data(&[64, 96, 128].repeat(64 * 64)).unwrap();
        let file = file.into_inner();
        let open = |room| with_free(Some(SPARE_MEMORY + room), None, || vectorcraft_doc::with_max_raster_alloc(8_000, || raster_image(&file)));
        assert_eq!(open(room as u64).err().unwrap().to_string(), SourceError::Memory.to_string(), "{tag:?}");
        let opened = open(8 << 20).unwrap();
        assert_eq!((opened.width, opened.height, opened.note), (64, 64, None), "{tag:?}");
    }
}

#[test]
fn a_large_tiff_needs_room_for_the_png_writer_before_decoding() {
    use vectorcraft_doc::decode::decodes;
    use vectorcraft_doc::source::{SPARE_MEMORY, SourceError, with_free};

    let file = striped_tiff(8, None, 1);
    let before = decodes();
    // The first output part and the decoded group fit, but the pending PNG rows do not.
    let room = (4 << 20) + (256 << 10);
    let open = with_free(Some(SPARE_MEMORY + room), None, || vectorcraft_doc::with_max_raster_alloc(8_000, || raster_image(&file)));
    assert_eq!(open.err().unwrap().to_string(), SourceError::Memory.to_string());
    assert_eq!(decodes(), before);
}

#[test]
fn a_large_tiff_needs_room_for_its_finished_png() {
    use craft_image_codecs::{Limits, TiffBands};
    use tiff::encoder::{TiffEncoder, colortype::RGB8};
    use vectorcraft_doc::source::{SPARE_MEMORY, SourceError, with_free};

    let allowance = 100_000;
    let mut state = 1u32;
    let pixels: Vec<_> = (0..1024 * 2048 * 3)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        })
        .collect();
    let mut file = std::io::Cursor::new(Vec::new());
    let mut encoder = TiffEncoder::new(&mut file).unwrap();
    let mut image = encoder.new_image::<RGB8>(1024, 2048).unwrap();
    image.rows_per_strip(32).unwrap();
    image.write_data(&pixels).unwrap();
    let file = file.into_inner();
    let open = |room| with_free(Some(SPARE_MEMORY + room), None, || vectorcraft_doc::with_max_raster_alloc(allowance, || raster_image(&file)));
    let png = open(16 << 20).unwrap().blob.bytes;
    let bands = TiffBands::open(&file, None, &Limits { max_alloc: allowance, ..Limits::default() }).unwrap();
    let room = 5 << 20;
    let working = 4 * bands.group_bytes().unwrap() as u64 + bands.decode_scratch_bytes() + vectorcraft_doc::png_rows::band_writer_buffer_bytes();
    assert!(working <= room);
    assert!(png.len() as u64 > room);
    let before = vectorcraft_doc::decode::decodes();
    assert_eq!(open(room).err().unwrap().to_string(), SourceError::Memory.to_string());
    assert_eq!(vectorcraft_doc::decode::decodes(), before + 1);
}

/// A 35 × 33 grayscale image stored in nine 16 × 16 tiles.
fn tiled_tiff() -> Vec<u8> {
    use tiff::{encoder::TiffEncoder, tags::Tag};

    let mut file = std::io::Cursor::new(Vec::new());
    let mut encoder = TiffEncoder::new(&mut file).unwrap();
    let mut dir = encoder.image_directory().unwrap();
    let offsets: Vec<_> = (0..9)
        .map(|tile| {
            let pixels: Vec<u8> = (0..256)
                .map(|i| {
                    let (x, y) = (16 * (tile % 3) + i % 16, 16 * (tile / 3) + i / 16);
                    if x < 35 && y < 33 { (x + 5 * y) as u8 } else { 255 }
                })
                .collect();
            dir.write_data(pixels.as_slice()).unwrap() as u32
        })
        .collect();
    for (tag, value) in [(Tag::ImageWidth, 35u32), (Tag::ImageLength, 33), (Tag::TileWidth, 16), (Tag::TileLength, 16)] {
        dir.write_tag(tag, value).unwrap();
    }
    for (tag, value) in [(Tag::BitsPerSample, 8u16), (Tag::Compression, 1), (Tag::PhotometricInterpretation, 1), (Tag::SamplesPerPixel, 1)] {
        dir.write_tag(tag, value).unwrap();
    }
    dir.write_tag(Tag::TileOffsets, offsets.as_slice()).unwrap();
    dir.write_tag(Tag::TileByteCounts, &[256u32; 9][..]).unwrap();
    dir.finish().unwrap();
    file.into_inner()
}

#[test]
fn a_tiled_tiff_reads_partial_edges_within_the_limit_for_a_row_of_tiles() {
    let file = tiled_tiff();
    let open = |allowance| {
        vectorcraft_doc::source::with_free(Some(1 << 40), None, || vectorcraft_doc::with_max_raster_alloc(allowance, || raster_image(&file)))
    };
    let read = |img: super::load::RasterImage| image::load_from_memory(&img.blob.bytes).unwrap().to_luma8();
    let whole = read(open(8_000).unwrap());
    // A tile row has 35 × 16 decoded bytes. The whole image takes 4,620 bytes as RGBA.
    assert_eq!(read(open(560).unwrap()), whole);
    assert_eq!(whole.dimensions(), (35, 33));
    assert_eq!(whole.get_pixel(34, 32).0, [194]);
    assert!(open(559).err().unwrap().to_string().contains("an image of 35 × 33 pixels is too large to draw"));
}

#[test]
fn a_large_tiff_with_a_damaged_strip_gives_an_error_after_admission() {
    use tiff::encoder::{Compression, DeflateLevel, TiffEncoder, colortype::RGB8};
    use tiff::tags::Tag;
    use vectorcraft_doc::decode::decodes;

    let mut file = std::io::Cursor::new(Vec::new());
    let mut encoder = TiffEncoder::new(&mut file).unwrap().with_compression(Compression::Deflate(DeflateLevel::Fast));
    let mut image = encoder.new_image::<RGB8>(64, 64).unwrap();
    image.rows_per_strip(8).unwrap();
    image.write_data(&[90; 64 * 64 * 3]).unwrap();
    let mut file = file.into_inner();
    let offsets = tiff::decoder::Decoder::new(std::io::Cursor::new(&file)).unwrap().get_tag_u64_vec(Tag::StripOffsets).unwrap();
    let last = *offsets.last().unwrap() as usize;
    file[last..last + 2].fill(0);
    let before = decodes();
    let opened = vectorcraft_doc::source::with_free(Some(1 << 40), None, || vectorcraft_doc::with_max_raster_alloc(8_000, || raster_image(&file)));
    assert!(opened.is_err());
    assert_eq!(decodes(), before + 1);
}

#[test]
fn a_tiff_read_with_a_finite_byte_budget_requires_the_whole_image() {
    let file = striped_tiff(8, None, 1);
    vectorcraft_doc::source::with_free(Some(1 << 40), None, || {
        vectorcraft_doc::with_max_raster_alloc(8_000, || {
            assert_eq!(raster_image(&file).unwrap().note, None);
        });
        vectorcraft_doc::with_max_raster_alloc(32_000, || {
            let refused = super::load::read_raster(&file, None, 8_000).err().unwrap().to_string();
            assert!(refused.contains("an image of 64 × 64 pixels is too large to draw"));
        });
    });
}

/// An image read in tiles where it is enlarged has no note; one whose file is too short for its size
/// is shown at reduced size.
#[test]
fn an_image_drawn_in_tiles_has_no_size_note() {
    let mut png = Vec::new();
    image::GrayImage::new(2000, 2000).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    // 16,000,000 bytes as RGBA. The header alone, 33 bytes, can't stand for 4,000,000 pixels.
    let note = |file: &[u8]| vectorcraft_doc::with_max_raster_alloc(8_000_000, || super::load::size_note(file));
    assert_eq!(note(&png), None);
    assert_eq!(note(&png[..33]).as_deref(), Some("an image of 2000 × 2000 pixels is shown at reduced size"));
}

/// With 4 GB for one image, an interlaced image of 3.6 billion bytes as RGBA is not too large to
/// draw. A file too short to hold it keeps the usual 2 GB.
#[test]
fn a_larger_limit_applies_to_a_file_long_enough_for_its_size() {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    png.extend([30_000u32.to_be_bytes(), 30_000u32.to_be_bytes()].concat());
    png.extend([8, 6, 0, 0, 1, 0, 0, 0, 0]);
    let note = |file: &[u8], max: u64| vectorcraft_doc::with_max_raster_alloc(max, || super::load::too_large_note(file));
    let refused = "an image of 30000 × 30000 pixels is too large to draw: it needs 3.4 GB of memory, and one image can use up to 2 GB";
    assert_eq!(note(&png, 4 << 30).as_deref(), Some(refused), "the header alone");
    png.resize(1_000_000, 0);
    assert_eq!(note(&png, 4 << 30), None);
    assert_eq!(note(&png, 2 << 30).as_deref(), Some(refused));
    // 70,000 × 10,000 pixels fit 4 GB, but one side is past what is drawn in one piece: the usual
    // limit holds, and an interlaced image can't be read at reduced size.
    png[16..24].copy_from_slice(&[70_000u32.to_be_bytes(), 10_000u32.to_be_bytes()].concat());
    let long = vectorcraft_doc::with_max_raster_alloc(4 << 30, || super::load::size_note(&png));
    assert_eq!(
        long.as_deref(),
        Some("an image of 70000 × 10000 pixels is too large to draw: it needs 2.7 GB of memory, and one image can use up to 2 GB")
    );
}

/// Targa pixels in every layout: run-length encoded rows stored top down (as the `image` crate
/// writes them), a 16-bit file whose one attribute bit per pixel is its alpha, with runs, stored
/// right to left and top down, 32-bit files with no attribute bits (opaque), with eight, and with
/// each Attributes Type in an extension area, and color-mapped files whose 16-bit entries carry the
/// attribute bit.
#[test]
fn targa_layouts_and_alpha_read() {
    let src = image::RgbaImage::from_fn(3, 2, |x, y| image::Rgba([x as u8 * 100, y as u8 * 200, 50, if x == 1 { 128 } else { 255 }]));
    let mut rle = Vec::new();
    src.write_to(&mut std::io::Cursor::new(&mut rle), image::ImageFormat::Tga).unwrap();
    assert_eq!((rle[2], rle[17] & 0x20), (10, 0x20), "run-length encoded true color, stored top down");
    assert_eq!(raster_image(&rle).map(|r| image::load_from_memory(&r.blob.bytes).unwrap().to_rgba8()).unwrap(), src);

    // 3 × 2, 5-5-5 color and an attribute bit, right to left (bit 4), top down (bit 5): a raw
    // packet of red, blue and a clear pixel for the first row, then a run of green.
    let mut f = targa_header(10, 3, 2, 16, 0x31);
    f.push(0x02);
    f.extend([0xfc00u16, 0x801f, 0x0000].iter().flat_map(|v| v.to_le_bytes()));
    f.push(0x82);
    f.extend(0x83e0u16.to_le_bytes());
    let img = image::load_from_memory(&raster_image(&f).unwrap().blob.bytes).unwrap().to_rgba8();
    let px = |x, y| img.get_pixel(x, y).0;
    assert_eq!((px(2, 0), px(1, 0), px(0, 0)[3]), ([255, 0, 0, 255], [0, 0, 255, 255], 0), "the first row, right to left");
    assert!((0..3).all(|x| px(x, 1) == [0, 255, 0, 255]), "the run");

    // 2 × 1 at 32 bits with no attribute bits: the fourth byte isn't alpha, whatever it holds.
    for fourth in [[0, 0], [0, 255]] {
        let mut f = targa_header(2, 2, 1, 32, 0x20);
        f.extend([10, 20, 30, fourth[0], 40, 50, 60, fourth[1]]);
        let img = image::load_from_memory(&raster_image(&f).unwrap().blob.bytes).unwrap().to_rgba8();
        assert_eq!((img.get_pixel(0, 0).0, img.get_pixel(1, 0).0), ([30, 20, 10, 255], [60, 50, 40, 255]), "{fourth:?}");
    }
    // The same with eight attribute bits: the fourth byte is alpha, also when it is 0 everywhere.
    let mut f = targa_header(2, 2, 1, 32, 0x28);
    f.extend([10, 20, 30, 0, 40, 50, 60, 0]);
    let img = image::load_from_memory(&raster_image(&f).unwrap().blob.bytes).unwrap().to_rgba8();
    assert!(img.pixels().all(|p| p.0[3] == 0));
    // The extension area's Attributes Type: undefined data (1, 2) isn't alpha, premultiplied colors
    // (4) are divided by their alpha, and alpha (3) or 0, the field left unset, keeps it.
    for (kind, want) in [(0, [50, 50, 50, 128]), (1, [50, 50, 50, 255]), (2, [50, 50, 50, 255]), (3, [50, 50, 50, 128]), (4, [100, 100, 100, 128])] {
        let mut f = targa_header(2, 1, 1, 32, 0x28);
        f.extend([50, 50, 50, 128]);
        let mut area = vec![0; 495];
        area[..2].copy_from_slice(&495u16.to_le_bytes());
        area[494] = kind;
        let at = f.len() as u32;
        f.extend(area);
        f.extend(at.to_le_bytes());
        f.extend([0; 4]);
        f.extend(b"TRUEVISION-XFILE.\0");
        let img = image::load_from_memory(&raster_image(&f).unwrap().blob.bytes).unwrap().to_rgba8();
        assert_eq!(img.get_pixel(0, 0).0, want, "Attributes Type {kind}");
    }

    // Color-mapped, one attribute bit, top down: 16-bit entries 5 (clear black) and 6 (red), as a
    // raw row of 8-bit indices and as runs.
    for (kind, data) in [(1, vec![6, 5, 6]), (9, vec![0x80, 6, 0x00, 5, 0x80, 6])] {
        let mut f = vec![0, 1, kind, 5, 0, 2, 0, 16, 0, 0, 0, 0, 3, 0, 1, 0, 8, 0x21];
        f.extend([0x0000u16, 0xfc00].iter().flat_map(|v| v.to_le_bytes()));
        f.extend(data);
        let img = image::load_from_memory(&raster_image(&f).unwrap().blob.bytes).unwrap().to_rgba8();
        let row: Vec<[u8; 4]> = (0..3).map(|x| img.get_pixel(x, 0).0).collect();
        assert_eq!(row, [[255, 0, 0, 255], [0, 0, 0, 0], [255, 0, 0, 255]], "image type {kind}");
    }

    // A grayscale image the decoder could hold whose RGBA pixels pass the allowance is refused from
    // its header.
    let huge = targa_header(11, 32768, 32768, 8, 0);
    let e = raster_image(&huge).err().expect("refused");
    assert_eq!(e.to_string(), "an image of 32768 × 32768 pixels is too large to draw: it needs 4 GB of memory, and one image can use up to 2 GB");

    // Headers with values the specification doesn't define aren't Targa files.
    for bad in [targa_header(2, 0, 1, 24, 0), targa_header(1, 1, 1, 8, 0), targa_header(2, 1, 1, 12, 0), targa_header(2, 1, 1, 24, 0xc0)] {
        assert!(!super::tgaread::is_targa(&bad), "{bad:?}");
    }
    assert!(raster_image(b"nothing an image reader knows").is_err());
}
