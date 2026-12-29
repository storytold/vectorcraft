//! Images past the memory one image may take: BMP, Targa, PCX and Pixar files read a band of rows at a
//! time, and TIFFs whose orientation turns them.
//!
//! The pictures are 20 × 13 pixels, 1,040 bytes as RGBA. With [`LIMIT`] bytes for one image they are read
//! in bands of three rows, the last one of one row, so a file stored from the bottom has bands that start
//! at its rows 0, 1, 4, 7 and 10.

use vectorcraft_doc::cancel::{CancelToken, scope};
use vectorcraft_doc::source::{HEAD, SPARE_MEMORY, Source, SourceError, with_free};
use vectorcraft_doc::with_max_raster_alloc;

use super::load::{RasterImage, raster_image};
use super::{EngineError, Result, in_order};

const W: u16 = 20;
const H: u16 = 13;
const PIXELS: usize = 20 * 13;

/// Three rows as RGBA.
const LIMIT: u64 = 20 * 4 * 3;

/// `file` opened with [`LIMIT`] bytes for one image and much free memory.
fn in_bands(file: &[u8]) -> Result<RasterImage> {
    with_free(Some(1 << 40), Some(1 << 40), || with_max_raster_alloc(LIMIT, || raster_image(file)))
}

fn pixels(img: &RasterImage) -> image::RgbaImage {
    image::load_from_memory(&img.blob.bytes).unwrap().to_rgba8()
}

/// Checks that `file` gives in bands the image it gives when it is read whole, and gives that image.
fn same_in_bands(file: &[u8], what: &str) -> image::RgbaImage {
    let whole = raster_image(file).unwrap_or_else(|e| panic!("{what}: {e}"));
    let refused = with_max_raster_alloc(LIMIT, || raster_image(file)).err().map(|e| e.to_string()).unwrap_or_default();
    assert!(refused.contains("too large to draw"), "{what}, free memory unknown: {refused}");
    let bands = in_bands(file).unwrap_or_else(|e| panic!("{what} in bands: {e}"));
    assert_eq!((bands.width, bands.height, bands.ppi), (whole.width, whole.height, whole.ppi), "{what}");
    let whole = pixels(&whole);
    assert!(pixels(&bands) == whole, "{what}: the pixels differ");
    whole
}

fn picture() -> image::RgbImage {
    image::RgbImage::from_fn(W.into(), H.into(), |x, y| image::Rgb([(x * 12) as u8, (y * 19) as u8, (x * y) as u8]))
}

fn encoded(img: &image::DynamicImage, format: image::ImageFormat) -> Vec<u8> {
    let mut out = std::io::Cursor::new(vec![]);
    img.write_to(&mut out, format).unwrap();
    out.into_inner()
}

/// A BMP file of 8-bit run-length encoded pixels, whose color `i` is (`i`, 255 - `i`, 7).
fn run_length_bmp(codes: &[u8]) -> Vec<u8> {
    let mut out = b"BM\0\0\0\0\0\0\0\0".to_vec();
    out.extend((54u32 + 1024).to_le_bytes());
    out.extend([40u32, W.into(), H.into()].map(u32::to_le_bytes).concat());
    out.extend([1u16, 8].map(u16::to_le_bytes).concat());
    out.extend([1u32, 0, 0, 0, 0, 0].map(u32::to_le_bytes).concat());
    out.extend((0..=255u8).flat_map(|i| [7, 255 - i, i, 0]));
    out.extend(codes);
    out
}

/// Rows with runs and single pixels, and codes that go to a later row: from row 2 to row 8, past the rows
/// 4 to 6 of a band, and from row 8 to row 9. Row 11 ends the image.
fn codes() -> Vec<u8> {
    [
        &[20, 5, 0, 0][..],
        &[3, 6, 0, 5, 1, 2, 3, 4, 5, 0, 0, 0],
        &[4, 9, 0, 2, 3, 6],
        &[2, 10, 0, 2, 0, 1],
        &[1, 11, 0, 0],
        &[20, 12, 0, 0],
        &[2, 13, 0, 1],
    ]
    .concat()
}

/// The picture of [`codes`], whose rows are counted from the bottom. The pixels that no code gives are
/// black.
fn picture_of_codes() -> image::RgbaImage {
    image::RgbaImage::from_fn(W.into(), H.into(), |x, y| {
        let index = match (u32::from(H) - 1 - y, x) {
            (0, _) => 5,
            (1, 0..3) => 6,
            (1, 3..8) => x as u8 - 2,
            (2, 0..4) => 9,
            (8, 7..9) => 10,
            (9, 9) => 11,
            (10, _) => 12,
            (11, 0..2) => 13,
            _ => return image::Rgba([0, 0, 0, 255]),
        };
        image::Rgba([index, 255 - index, 7, 255])
    })
}

#[test]
fn a_bmp_past_the_limit_opens_a_band_of_rows_at_a_time() {
    let up = encoded(&picture().into(), image::ImageFormat::Bmp);
    let whole = same_in_bands(&up, "24 bits");
    assert!(whole == image::DynamicImage::from(picture()).to_rgba8(), "the colors it was made with");
    assert_eq!(whole.get_pixel(19, 12).0, [228, 228, 228, 255]);
    let mut down = up.clone();
    down[22..26].copy_from_slice(&(-i32::from(H)).to_le_bytes());
    let flipped = same_in_bands(&down, "stored from the top");
    assert!(flipped == image::imageops::flip_vertical(&whole));
    let gray = image::DynamicImage::from(picture()).to_luma8();
    same_in_bands(&encoded(&gray.into(), image::ImageFormat::Bmp), "8 bits with a palette");
}

#[test]
fn a_run_length_encoded_bmp_past_the_limit_keeps_the_places_its_codes_go_to() {
    let whole = same_in_bands(&run_length_bmp(&codes()), "runs");
    assert!(whole == picture_of_codes(), "the colors of its codes");
    // The rows are counted from the bottom, and the pixels that a code passes are black.
    let stored = |x, row| whole.get_pixel(x, u32::from(H) - 1 - row).0;
    assert_eq!([stored(19, 0), stored(7, 1), stored(3, 2)], [[5, 250, 7, 255], [5, 250, 7, 255], [9, 246, 7, 255]]);
    assert_eq!([stored(7, 8), stored(9, 9), stored(1, 11)], [[10, 245, 7, 255], [11, 244, 7, 255], [13, 242, 7, 255]]);
    assert_eq!([stored(4, 2), stored(0, 5), stored(6, 8), stored(8, 9), stored(0, 12)], [[0, 0, 0, 255]; 5]);
}

#[test]
fn a_four_bit_run_length_bmp_skips_absolute_run_padding_before_the_next_band() {
    // The first stored row ends the bottom band. Its five indices occupy three bytes and a pad byte.
    let mut file = run_length_bmp(&[0, 5, 0x12, 0x34, 0x50, 0xff, 0, 0, 20, 0x67, 0, 1]);
    file[28..30].copy_from_slice(&4u16.to_le_bytes());
    file[30..34].copy_from_slice(&2u32.to_le_bytes());
    let whole = same_in_bands(&file, "4-bit absolute run with padding");
    assert_eq!(whole.get_pixel(4, 12).0, [5, 250, 7, 255]);
    assert_eq!(whole.get_pixel(19, 11).0, [7, 248, 7, 255]);
}

#[test]
fn a_bmp_with_a_cut_palette_is_refused() {
    let mut file = run_length_bmp(&[]);
    // The declared image data starts inside the palette, whose only two bytes could be read as END.
    file[10..14].copy_from_slice(&54u32.to_le_bytes());
    file.truncate(54);
    file.extend([0, 1]);
    assert!(raster_image(&file).err().unwrap().to_string().starts_with("Bmp: malformed data"));
    assert!(in_bands(&file).err().unwrap().to_string().contains("too large to draw"));
}

#[test]
fn a_sparse_run_length_encoded_bmp_of_70_000_rows_opens() {
    let mut file = run_length_bmp(&[1, 1, 0, 1]);
    // Two palette entries and the same codes, with one pixel in the bottom row.
    file.drain(62..54 + 1024);
    file[10..14].copy_from_slice(&62u32.to_le_bytes());
    file[18..26].copy_from_slice(&[1u32, 70_000].map(u32::to_le_bytes).concat());
    file[46..50].copy_from_slice(&2u32.to_le_bytes());
    let read = with_free(Some(1 << 40), None, || raster_image(&file)).unwrap();
    assert_eq!((read.width, read.height), (1, 70_000));
    let shown = pixels(&read);
    assert_eq!(shown.dimensions(), (1, 70_000));
    assert_eq!(shown.get_pixel(0, 69_999).0, [1, 254, 7, 255]);
    let mut empty = shown.pixels().take(69_999);
    assert_eq!(empty.len(), 69_999);
    assert!(empty.all(|p| p.0 == [0, 0, 0, 255]));
}

#[test]
fn a_run_length_encoded_bmp_clips_only_overlong_repeated_8_bit_runs() {
    let file = run_length_bmp(&[21, 5, 0, 2, 0, 0, 0, 1]);
    let whole = same_in_bands(&file, "overlong 8-bit run");
    assert_eq!(whole.get_pixel(19, 12).0, [5, 250, 7, 255]);
    assert_eq!(whole.get_pixel(19, 11).0, [0, 0, 0, 255]);

    let mut four = file;
    four[28..30].copy_from_slice(&4u16.to_le_bytes());
    four[30..34].copy_from_slice(&2u32.to_le_bytes());
    let absolute = run_length_bmp(&[vec![0, 21], vec![5; 22], vec![0, 1]].concat());
    for invalid in [four, absolute] {
        assert!(raster_image(&invalid).err().unwrap().to_string().contains("Corrupt RLE data"));
        assert_eq!(in_bands(&invalid).err().unwrap().to_string(), super::bmpread::BAD_DATA);
    }
}

#[test]
fn a_run_length_encoded_bmp_with_damaged_data_is_an_error_in_bands() {
    let codes = codes();
    // The last code goes past the last row, a row has more pixels than the image is wide before a code goes
    // to a later one, and the data ends in a band.
    let past_the_end = [&codes[..codes.len() - 2], &[0, 2, 0, 2]].concat();
    let too_wide = [&[20, 5, 1, 5, 0, 2, 0, 4][..], &[0, 1]].concat();
    for damaged in [&past_the_end[..], &too_wide[..], &codes[..20]] {
        let file = run_length_bmp(damaged);
        assert!(raster_image(&file).is_err(), "{damaged:?}, whole");
        assert!(in_bands(&file).is_err(), "{damaged:?}, in bands");
    }
}

/// A Targa header for 16-bit pixels with one attribute bit, or 8-bit indices of 16-bit colors.
fn targa(kind: u8, depth: u8, descriptor: u8) -> Vec<u8> {
    let mapped = matches!(kind, 1 | 9);
    // An identification of three bytes, and 32 colors of 16 bits.
    let mut out = vec![3, mapped.into(), kind, 0, 0, if mapped { 32 } else { 0 }, 0, if mapped { 16 } else { 0 }, 0, 0, 0, 0];
    out.extend([W, H].map(u16::to_le_bytes).concat());
    out.extend([depth, descriptor]);
    out.extend(b"art");
    if mapped {
        out.extend((0..32).flat_map(|i| color(i * 5)));
    }
    out
}

/// A 16-bit color whose attribute bit is clear in every third one.
fn color(i: usize) -> [u8; 2] {
    (((i as u16 * 97) & 0x7fff) | if i.is_multiple_of(3) { 0 } else { 0x8000 }).to_le_bytes()
}

/// Run-length encoded pixels whose packets go on in the next rows, also from one band to the next: runs of
/// 50 and 128 pixels, and 37 and 45 pixels of their own.
fn packets(pixel: impl Fn(usize) -> Vec<u8>) -> Vec<u8> {
    let own = |from: usize, len: usize| [vec![len as u8 - 1], (from..from + len).flat_map(&pixel).collect()].concat();
    let run = |of: usize, len: usize| [vec![0x80 | (len - 1) as u8], pixel(of)].concat();
    assert_eq!(50 + 37 + 128 + 45, PIXELS);
    [run(1, 50), own(2, 37), run(4, 128), own(40, 45)].concat()
}

/// Which pixel [`packets`] stores as pixel `i` of the file.
fn in_packets(i: usize) -> usize {
    match i {
        0..50 => 1,
        50..87 => i - 50 + 2,
        87..215 => 4,
        _ => i - 215 + 40,
    }
}

/// [`color`] `i` with 8 bits a channel, each the nearest to its 5 bits.
fn shown_color(i: usize) -> [u8; 4] {
    let bits = (i as u32 * 97) & 0x7fff;
    let level = |shift: u32| (f64::from((bits >> shift) & 31) * 255.0 / 31.0).round() as u8;
    [level(10), level(5), level(0), if i.is_multiple_of(3) { 0 } else { 255 }]
}

/// The picture of a Targa file whose pixel `i`, in the order of the file, is `pixel(i)`. Bit 5 of
/// `descriptor` stores the rows from the top and bit 4 the pixels of a row from the right.
fn targa_picture(descriptor: u8, pixel: impl Fn(usize) -> [u8; 4]) -> image::RgbaImage {
    let (w, h) = (u32::from(W), u32::from(H));
    image::RgbaImage::from_fn(w, h, |x, y| {
        let row = if descriptor & 0x20 != 0 { y } else { h - 1 - y };
        let column = if descriptor & 0x10 != 0 { w - 1 - x } else { x };
        image::Rgba(pixel((row * w + column) as usize))
    })
}

#[test]
fn a_targa_file_past_the_limit_opens_a_band_of_rows_at_a_time() {
    let index = |i: usize| vec![(i % 32) as u8];
    // From the bottom, from the top, and from the top right.
    for order in [0x01, 0x21, 0x31] {
        let raw: Vec<u8> = (0..PIXELS).flat_map(color).collect();
        let whole = same_in_bands(&[targa(2, 16, order), raw].concat(), "16 bits");
        assert_eq!(whole.pixels().filter(|p| p.0[3] == 0).count(), PIXELS.div_ceil(3), "{order}: every third pixel is clear");
        assert!(whole == targa_picture(order, shown_color), "{order}, 16 bits");
        let whole = same_in_bands(&[targa(10, 16, order), packets(|i| color(i).to_vec())].concat(), "16 bits, packets");
        assert!(whole == targa_picture(order, |i| shown_color(in_packets(i))), "{order}, 16 bits, packets");
        let whole = same_in_bands(&[targa(1, 8, order), (0..PIXELS).flat_map(index).collect()].concat(), "colors of a map");
        assert!(whole == targa_picture(order, |i| shown_color(i % 32 * 5)), "{order}, colors of a map");
        let whole = same_in_bands(&[targa(9, 8, order), packets(index)].concat(), "colors of a map, packets");
        assert!(whole == targa_picture(order, |i| shown_color(in_packets(i) % 32 * 5)), "{order}, colors of a map, packets");
    }
    let cut = [targa(10, 16, 1), packets(|i| color(i).to_vec())].concat();
    assert!(in_bands(&cut[..cut.len() - 20]).is_err(), "the last packet is cut short");
}

/// The extension area at the end of the file says that the colors are multiplied by the alpha.
#[test]
fn a_targa_file_past_the_limit_is_shown_with_the_attributes_type_at_its_end() {
    let mut file = targa(2, 32, 0x28);
    file.extend([51, 0, 51, 51].repeat(PIXELS));
    let at = file.len() as u32;
    let mut area = vec![0; 495];
    area[..2].copy_from_slice(&495u16.to_le_bytes());
    area[494] = 4;
    file.extend(area);
    file.extend(at.to_le_bytes());
    file.extend([0; 4]);
    file.extend(b"TRUEVISION-XFILE.\0");
    assert_eq!(same_in_bands(&file, "premultiplied").get_pixel(19, 12).0, [255, 0, 255, 51]);
}

/// A PCX file of 8-bit pixels in runs of seven, which go on in the next lines, with a palette at its end
/// or gray levels.
fn pcx(palette: bool) -> Vec<u8> {
    let mut out = vec![0x0a, 5, 1, 8, 0, 0, 0, 0];
    out.extend([W - 1, H - 1, 72, 72].map(u16::to_le_bytes).concat());
    out.resize(128, 0);
    out[65..68].copy_from_slice(&[1, W as u8, 0]);
    out.extend((0..PIXELS.div_ceil(7)).flat_map(|run| [0xc0 | (PIXELS - run * 7).min(7) as u8, run as u8 * 5]));
    if palette {
        out.push(0x0c);
        out.extend((0..=255u8).flat_map(|i| [i, 255 - i, 9]));
    }
    out
}

/// The picture of [`pcx`].
fn pcx_picture(palette: bool) -> image::RgbaImage {
    image::RgbaImage::from_fn(W.into(), H.into(), |x, y| {
        let v = ((y * u32::from(W) + x) / 7 * 5) as u8;
        image::Rgba(if palette { [v, 255 - v, 9, 255] } else { [v, v, v, 255] })
    })
}

#[test]
fn a_pcx_file_past_the_limit_opens_a_band_of_rows_at_a_time() {
    let [colors, grays] = [true, false].map(|palette| {
        let whole = same_in_bands(&pcx(palette), "PCX");
        assert!(whole == pcx_picture(palette), "the colors of its runs, with a palette: {palette}");
        // The last pixel is in run 37.
        whole.get_pixel(19, 12).0
    });
    assert_eq!([colors, grays], [[185, 70, 9, 255], [185, 185, 185, 255]]);
    let file = pcx(true);
    assert!(in_bands(&file[..file.len() - 1]).is_err(), "the palette is cut short");
}

#[test]
fn an_in_memory_pcx_can_be_canceled_after_its_first_band() {
    let file = pcx(false);
    let whole = same_in_bands(&file, "PCX");
    let mut bands = super::pcxread::Bands::new(Source::Borrowed(&file)).unwrap();
    let mut out = [0; LIMIT as usize];
    let token = CancelToken::new();
    scope(&token, None, || {
        bands.read(&mut out).unwrap();
        assert_eq!(&out, &whole.as_raw()[..out.len()]);
        token.cancel();
        assert!(matches!(bands.read(&mut out), Err(EngineError::Cancelled)));
    });
}

/// A Pixar picture of 7 × 5 RGBA tiles, whose rows are not those of the bands, stored in the opposite order
/// to that of the picture. The tile in the middle isn't stored.
fn pixar(dumped: bool) -> Vec<u8> {
    let tile = |n: usize| -> Vec<u8> {
        let px = |i: usize| [(n * 20) as u8, (i * 7) as u8, i as u8, 255 - n as u8];
        if dumped {
            return (0..35).flat_map(px).collect();
        }
        // Seven pixels of their own in every other line, and a run of seven in the others.
        let line = |y: usize| match y % 2 {
            0 => [0x1006u16.to_le_bytes().to_vec(), (y * 7..y * 7 + 7).flat_map(px).collect()].concat(),
            _ => [0x2000u16.to_le_bytes().to_vec(), vec![6], px(y).to_vec()].concat(),
        };
        (0..5).flat_map(line).collect()
    };
    let mut out = vec![0x80, 0xe8, 0, 0];
    out.resize(416, 0);
    out.extend([H, W, 5, 7, 15, if dumped { 2 } else { 0 }, 0, 1].map(u16::to_le_bytes).concat());
    out.resize(512, 0);
    let (mut table, mut data) = (vec![0; 9 * 8], vec![]);
    for n in (0..9).rev().filter(|n| *n != 4) {
        let at = (512 + table.len() + data.len()) as u32;
        let tile = tile(n);
        table[n * 8..n * 8 + 8].copy_from_slice(&[at, tile.len() as u32].map(u32::to_le_bytes).concat());
        data.extend(tile);
    }
    [out, table, data].concat()
}

/// The picture of [`pixar`].
fn pixar_picture(dumped: bool) -> image::RgbaImage {
    image::RgbaImage::from_fn(W.into(), H.into(), |x, y| {
        let (n, line) = (y / 5 * 3 + x / 7, y % 5);
        // A line that is a run has the color of its number.
        let i = if dumped || line % 2 == 0 { line * 7 + x % 7 } else { line };
        image::Rgba(if n == 4 { [0; 4] } else { [n * 20, i * 7, i, 255 - n].map(|v| v as u8) })
    })
}

#[test]
fn a_pixar_picture_past_the_limit_opens_a_band_of_rows_at_a_time() {
    for dumped in [true, false] {
        let whole = same_in_bands(&pixar(dumped), "Pixar");
        assert!(whole == pixar_picture(dumped), "the colors of its tiles, dumped: {dumped}");
        assert_eq!(whole.get_pixel(8, 6).0, [0; 4], "a tile that isn't stored");
        // Pixel 1 of line 1 of tile 8, whose lines of runs have the color of their line's number.
        let i = if dumped { 8 } else { 1 };
        assert_eq!(whole.get_pixel(15, 11).0, [160, i * 7, i, 247]);
        // Pixel 1 of line 2 of the same tile.
        assert_eq!(whole.get_pixel(15, 12).0, [160, 105, 15, 247]);
    }
    let file = pixar(false);
    assert!(in_bands(&file[..file.len() - 1]).is_err(), "the last tile is cut short");
}

#[test]
fn a_pixar_tile_resumes_at_a_disk_block_marker_after_a_band() {
    let mut file = vec![0x80, 0xe8, 0, 0];
    file.resize(416, 0);
    file.extend([H, W, H, W, 15, 0, 64, 1].map(u16::to_le_bytes).concat());
    file.resize(512, 0);
    file.extend([520u32, 56 + 7 * u32::from(H - 3)].map(u32::to_le_bytes).concat());
    for row in 0..H as u8 {
        if row == 3 {
            file.extend([0, 0]);
            file.resize(576, 0xff);
        }
        file.extend([0, 0x20, (W - 1) as u8, row, 7, 9, 255]);
    }
    let whole = same_in_bands(&file, "Pixar with a disk block marker");
    assert_eq!([whole.get_pixel(19, 2).0, whole.get_pixel(19, 3).0], [[2, 7, 9, 255], [3, 7, 9, 255]]);
}

#[test]
fn a_pixar_picture_with_a_zero_tile_side_has_a_damaged_header() {
    for at in [420, 422] {
        let mut file = pixar(true);
        file[at..at + 2].fill(0);
        let damaged = super::pxrread::DAMAGED;
        assert_eq!(raster_image(&file).err().unwrap().to_string(), damaged);
        let read = with_free(Some(0), None, || with_max_raster_alloc(LIMIT, || raster_image(&file)));
        assert_eq!(read.err().unwrap().to_string(), damaged);
        let bands = with_free(Some(0), None, || super::pxrread::Bands::new(Source::Borrowed(&file)));
        assert_eq!(bands.err().unwrap().to_string(), damaged);
    }
}

/// The decoder takes a BMP file stored from the bottom of at most 65,535 rows.
#[test]
fn a_bmp_of_more_rows_than_the_decoder_takes_opens() {
    let img = image::RgbImage::from_fn(1, 66_000, |_, y| image::Rgb([(y % 251) as u8, (y >> 8) as u8, 9]));
    let mut file = encoded(&img.clone().into(), image::ImageFormat::Bmp);
    assert!(raster_image(&file).is_err(), "free memory unknown");
    let read = with_free(Some(1 << 40), None, || raster_image(&file)).unwrap();
    assert_eq!((read.width, read.height), (1, 66_000));
    let whole = image::DynamicImage::from(img).to_rgba8();
    assert!(pixels(&read) == whole);

    file[22..26].copy_from_slice(&(-66_000i32).to_le_bytes());
    let flipped = image::imageops::flip_vertical(&whole);
    let read = raster_image(&file).unwrap();
    assert!(pixels(&read) == flipped, "free memory unknown");
    let read = with_free(Some(SPARE_MEMORY), None, || raster_image(&file)).unwrap();
    assert!(pixels(&read) == flipped, "only the memory reserve is free");
}

/// The scan lines hold 100 bytes for the 20 pixels of a row, so the image fits the limit as RGBA only.
#[test]
fn a_pcx_file_whose_scan_lines_are_past_the_limit_opens() {
    let mut file = pcx(false);
    file[66] = 100;
    file.truncate(128);
    file.extend((0..1_300).map(|i| (i % 191) as u8));
    let whole = raster_image(&file).unwrap();
    let read = with_free(Some(1 << 40), None, || with_max_raster_alloc(1_100, || raster_image(&file))).unwrap();
    assert!(pixels(&read) == pixels(&whole));
    assert_eq!(pixels(&read).get_pixel(3, 2).0, [12, 12, 12, 255], "sample 203");
}

/// `file` with [`HEAD`] bytes more at `at`: `fill`, repeated.
fn longer(mut file: Vec<u8>, at: usize, fill: [u8; 2]) -> Vec<u8> {
    file.splice(at..at, fill.repeat(HEAD / 2));
    file
}

/// One file of each format, whose image data starts after the first [`HEAD`] bytes, which are read when a
/// file on disk is opened, and the picture it was made to show.
fn files_with_data_far_in() -> [(&'static str, Vec<u8>, image::RgbaImage); 5] {
    let bmp = |mut file: Vec<u8>| {
        let at = usize::from(u16::from_le_bytes([file[10], file[11]]));
        file[10..14].copy_from_slice(&((at + HEAD) as u32).to_le_bytes());
        longer(file, at, [0; 2])
    };
    // 32,768 colors more than the pixels use.
    let mut targa = [targa(9, 8, 1), packets(|i| vec![(i % 32) as u8])].concat();
    targa[5..7].copy_from_slice(&((32 + HEAD / 2) as u16).to_le_bytes());
    let mut pixar = pixar(false);
    for tile in pixar[512..584].as_chunks_mut::<8>().0 {
        let at = u32::from_le_bytes([tile[0], tile[1], tile[2], tile[3]]);
        if at > 0 {
            tile[..4].copy_from_slice(&(at + HEAD as u32).to_le_bytes());
        }
    }
    [
        ("BMP", bmp(encoded(&picture().into(), image::ImageFormat::Bmp)), image::DynamicImage::from(picture()).to_rgba8()),
        ("run-length encoded BMP", bmp(run_length_bmp(&codes())), picture_of_codes()),
        ("Targa", longer(targa, 18 + 3 + 64, [0; 2]), targa_picture(1, |i| shown_color(in_packets(i) % 32 * 5))),
        // Runs of no pixels.
        ("PCX", longer(pcx(true), 128, [0xc0, 0]), pcx_picture(true)),
        ("Pixar", longer(pixar, 584, [0; 2]), pixar_picture(false)),
    ]
}

/// One file of each format.
fn files() -> [(&'static str, Vec<u8>); 5] {
    [
        ("BMP", encoded(&picture().into(), image::ImageFormat::Bmp)),
        ("run-length encoded BMP", run_length_bmp(&codes())),
        ("Targa", [targa(10, 16, 1), packets(|i| color(i).to_vec())].concat()),
        ("PCX", pcx(true)),
        ("Pixar", pixar(true)),
    ]
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_file_on_disk_past_the_limit_is_not_held() {
    let dir = tempfile::tempdir().unwrap();
    for (what, bytes, made) in files_with_data_far_in() {
        let path = dir.path().join("art.bin");
        std::fs::write(&path, &bytes).unwrap();
        let file = vectorcraft_doc::source::OpenFile::open(&path).unwrap();
        let read = with_free(Some(1 << 40), None, || with_max_raster_alloc(LIMIT, || in_order::image(Source::File(&file)))).unwrap();
        assert!(!file.is_held_whole(), "{what}");
        let shown = pixels(&read);
        assert!(shown == pixels(&raster_image(&bytes).unwrap()), "{what}");
        assert!(shown == made, "{what}: the colors it was made with");
        // The packets of the Targa file repeat colors: its pixels (0, 0) and (19, 12) have the same one.
        assert_ne!(shown.get_pixel(0, 1), shown.get_pixel(19, 12), "{what}: more than one color");
    }
}

#[test]
fn a_read_in_bands_can_be_canceled_and_needs_the_memory_for_a_band() {
    for (what, bytes) in files() {
        let token = CancelToken::new();
        token.cancel();
        let canceled = scope(&token, None, || in_bands(&bytes));
        assert!(matches!(canceled, Err(EngineError::Cancelled)), "{what}: {:?}", canceled.err());
        let small = with_free(Some(SPARE_MEMORY), None, || with_max_raster_alloc(LIMIT, || raster_image(&bytes)));
        assert_eq!(small.err().unwrap().to_string(), SourceError::Memory.to_string(), "{what}");
    }
}

/// The data of this file ends in its first row, which the search for the bands finds. Without the memory
/// for a band, the file is refused before that search.
#[test]
fn a_file_is_not_searched_for_bands_without_the_memory_for_one() {
    let file = run_length_bmp(&[20, 5]);
    let refused = |free| with_free(Some(free), None, || with_max_raster_alloc(LIMIT, || raster_image(&file))).err().unwrap().to_string();
    let no_memory = SourceError::Memory.to_string();
    assert_ne!(refused(1 << 40), no_memory);
    assert_eq!(refused(SPARE_MEMORY), no_memory);
}

/// The parts of a file are found before the first band is read, and the read can be canceled then too.
#[test]
fn finding_the_bands_of_a_file_can_be_canceled() {
    let token = CancelToken::new();
    token.cancel();
    let (palette, tiles) = (pcx(true), pixar(true));
    let bmp = run_length_bmp(&[0, 1]);
    let targa = [targa(10, 16, 1), packets(|i| color(i).to_vec())].concat();
    let size = (u32::from(W), u32::from(H));
    let bands: Vec<_> = super::by_rows::bands(size.1, 3).collect();
    let canceled = |e: Option<EngineError>| assert!(matches!(e, Some(EngineError::Cancelled)), "{e:?}");
    scope(&token, None, || {
        with_free(Some(1 << 40), None, || {
            canceled(super::bmpread::Bands::new(Source::Borrowed(&bmp), size, &bands).err());
            canceled(super::tgaread::Bands::new(Source::Borrowed(&targa), size, &bands).err());
            canceled(super::pcxread::Bands::new(Source::Borrowed(&palette)).err());
            canceled(super::pxrread::Bands::new(Source::Borrowed(&tiles)).err());
        });
    });
}

#[test]
fn an_image_with_a_row_past_the_limit_is_refused() {
    let limit = u64::from(W) * 4 - 1;
    for (what, file) in files() {
        let read = with_free(Some(1 << 40), None, || with_max_raster_alloc(limit, || raster_image(&file)));
        assert!(read.err().unwrap().to_string().starts_with("an image of 20 × 13 pixels is too large to draw"), "{what}");
    }
}

/// An image read for its pixels within a number of bytes has to be whole, and so does one whose file is
/// too short for the size it declares.
#[test]
fn a_finite_budget_or_a_short_file_still_refuses_the_image() {
    let refused = |read: Result<RasterImage>| read.err().unwrap().to_string();
    for (what, bytes) in files() {
        let within = with_free(Some(1 << 40), None, || super::load::read_raster(&bytes, None, LIMIT));
        assert!(refused(within).contains("too large to draw"), "{what}");
    }
    // One tile that isn't stored, 65,535 pixels high. A row of 65,535 pixels is past the limit; one of 20
    // fits, but the file is too short for that many rows.
    for width in [65_535, W] {
        let mut file = vec![0x80, 0xe8, 0, 0];
        file.resize(416, 0);
        file.extend([65_535, width, 65_535, width, 15, 2, 0, 1].map(u16::to_le_bytes).concat());
        file.resize(520, 0);
        assert!(refused(in_bands(&file)).contains("too large to draw"), "{width} pixels wide");
    }
}

/// An RGB TIFF in strips of eight rows, with a different resolution across than down.
fn turned_tiff(width: u32, height: u32, orientation: u16) -> Vec<u8> {
    use tiff::encoder::{Rational, TiffEncoder, colortype::RGB8};
    use tiff::tags::{ResolutionUnit, Tag};
    let img = image::RgbImage::from_fn(width, height, |x, y| image::Rgb([(x * 6) as u8, (y * 10) as u8, (x + y) as u8]));
    let mut file = std::io::Cursor::new(Vec::new());
    let mut encoder = TiffEncoder::new(&mut file).unwrap();
    let mut image = encoder.new_image::<RGB8>(width, height).unwrap();
    image.rows_per_strip(8).unwrap();
    image.resolution_unit(ResolutionUnit::Inch);
    image.x_resolution(Rational { n: 300, d: 1 });
    image.y_resolution(Rational { n: 150, d: 1 });
    image.encoder().write_tag(Tag::Orientation, orientation).unwrap();
    image.write_data(img.as_raw()).unwrap();
    file.into_inner()
}

/// A strip takes 960 bytes, and the image 3,840 as RGBA.
#[test]
fn a_turned_tiff_past_the_limit_is_stored_as_it_is_shown() {
    let open = |file: &[u8], disk| with_free(Some(1 << 40), Some(disk), || with_max_raster_alloc(1_000, || raster_image(file)));
    for orientation in 1..=8 {
        let file = turned_tiff(40, 24, orientation);
        let (parts, whole) = (open(&file, 1 << 40).unwrap(), raster_image(&file).unwrap());
        let (size, ppi) = if orientation < 5 { ((40, 24), (300.0, 150.0)) } else { ((24, 40), (150.0, 300.0)) };
        assert_eq!((parts.width, parts.height, parts.ppi), (size.0, size.1, Some(ppi)), "orientation {orientation}");
        assert!(pixels(&parts) == pixels(&whole), "orientation {orientation}");
        // The rows of an image that is upright or mirrored left to right are in order.
        let full = open(&file, 2_879).err().map(|e| e.to_string());
        assert_eq!(full, (orientation > 2).then(|| SourceError::Disk.to_string()), "orientation {orientation}");
    }
}

#[test]
fn a_tiff_whose_turned_row_is_past_the_limit_is_refused_before_using_disk() {
    // Each strip takes up to 96 bytes, and a turned row takes 300.
    let upright = same_in_bands(&turned_tiff(4, 100, 1), "TIFF with narrow strips");
    let file = turned_tiff(4, 100, 6);
    let whole = pixels(&raster_image(&file).unwrap());
    assert_eq!(whole.get_pixel(99, 3).0, [18, 0, 3, 255]);
    assert_eq!(whole, image::imageops::rotate90(&upright));
    let refused = with_free(Some(1 << 40), Some(0), || with_max_raster_alloc(LIMIT, || raster_image(&file)));
    assert_eq!(refused.err().unwrap().to_string(), vectorcraft_doc::too_large_to_draw(4, 100, 3, LIMIT));
}

/// The last eight rows of a TIFF turned clockwise are the leftmost eight columns of its image.
#[test]
fn a_turned_tiff_past_the_limit_leaves_its_missing_strip_empty() {
    let mut file = turned_tiff(40, 24, 6);
    let whole = pixels(&raster_image(&file).unwrap());
    let mut decoder = tiff::decoder::Decoder::new(std::io::Cursor::new(file.as_slice())).unwrap();
    let offsets = decoder.get_tag_u32_vec(tiff::tags::Tag::StripOffsets).unwrap();
    assert_eq!(offsets.len(), 3);
    let table = offsets.iter().flat_map(|at| at.to_le_bytes()).collect::<Vec<_>>();
    let at = file.windows(table.len()).position(|bytes| bytes == table.as_slice()).unwrap() + 8;
    file[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());

    let read = with_free(Some(1 << 40), Some(1 << 40), || with_max_raster_alloc(1_000, || raster_image(&file))).unwrap();
    assert_eq!(read.note.as_deref(), Some(super::large_tiff::CUT_SHORT));
    let shown = pixels(&read);
    assert_eq!(shown.dimensions(), (24, 40));
    let expected = image::RgbaImage::from_fn(24, 40, |x, y| if x < 8 { image::Rgba([0, 0, 0, 255]) } else { *whole.get_pixel(x, y) });
    assert_ne!(whole.get_pixel(0, 0), expected.get_pixel(0, 0));
    assert!(shown == expected);
}
