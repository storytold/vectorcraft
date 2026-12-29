//! Builders of the picture and font files that `cases.rs` lists, each given the number of parts it
//! repeats.

use std::fmt::Write as _;
use std::ops::Range;

use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType};
use vectorcraft_engine::cmd::fileio;

use crate::files::list;

/// `n` pseudorandom bytes, the same ones each time.
pub fn noise(n: usize) -> Vec<u8> {
    let mut seed = 1u32;
    let next = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 24) as u8
    };
    std::iter::repeat_with(next).take(n).collect()
}

/// An encoded RGB picture of [`noise`], `width` pixels wide and `rows` high.
fn picture(width: usize, rows: usize, format: Format) -> Vec<u8> {
    let image = Image::from_raw(width as u32, rows as u32, ChannelLayout::Rgb, SampleType::U8, noise(width * rows * 3)).unwrap();
    craft_image_codecs::encode(&image, format, &EncodeOptions::default()).unwrap()
}

// The pictures of these builders are 256 pixels wide and `n` high.

pub fn png_rows(n: usize) -> Vec<u8> {
    picture(256, n, Format::Png)
}

pub fn jpeg_rows(n: usize) -> Vec<u8> {
    picture(256, n, Format::Jpeg)
}

pub fn tiff_rows(n: usize) -> Vec<u8> {
    picture(256, n, Format::Tiff)
}

pub fn bmp_rows(n: usize) -> Vec<u8> {
    picture(256, n, Format::Bmp)
}

pub fn gif_rows(n: usize) -> Vec<u8> {
    picture(256, n, Format::Gif)
}

/// A picture 1024 pixels wide: a WebP picture has at most 16,383 rows.
pub fn webp_rows(n: usize) -> Vec<u8> {
    picture(1024, n, Format::WebP)
}

pub fn tga_rows(n: usize) -> Vec<u8> {
    picture(256, n, Format::Tga)
}

/// The number of pixels in each row of [`tga_wide_rows`].
pub const WIDE: usize = 8192;
/// The number of pixels in each run of one color in [`tga_wide_rows`].
pub const RUN: usize = 128;

/// A run-length encoded picture [`WIDE`] pixels wide, whose samples take 96 times the bytes of its
/// file: 32 MiB of them are 1,366 rows. Each run of [`RUN`] pixels has the next color of [`noise`].
pub fn tga_wide_rows(n: usize) -> Vec<u8> {
    // Type 10 is run-length encoded true color, and descriptor 0x20 starts at the top.
    let mut out = vec![0, 0, 10, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    out.extend([(WIDE as u16).to_le_bytes(), (n as u16).to_le_bytes(), [24, 0x20]].concat());
    for color in noise(n * WIDE / RUN * 3).as_chunks::<3>().0 {
        // The top bit marks a run, and the others hold its length less one.
        out.push(0x80 | (RUN - 1) as u8);
        out.extend(color);
    }
    out
}

/// A binary glTF file of one material, whose base color map has `n` rows, and of `n` named nodes.
pub fn glb_material(n: usize) -> Vec<u8> {
    let png = png_rows(n);
    let mut nodes = list(n, |i| format!(r#"{{"name":"Node {i}","translation":[{i},0,0]}},"#));
    nodes.pop();
    let mut json = format!(
        r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":[{nodes}],"materials":[{{"name":"M","pbrMetallicRoughness":{{"baseColorTexture":{{"index":0}}}}}}],"textures":[{{"source":0}}],"images":[{{"bufferView":0,"mimeType":"image/png"}}],"bufferViews":[{{"buffer":0,"byteLength":{len}}}],"buffers":[{{"byteLength":{len}}}]}}"#,
        len = png.len()
    )
    .into_bytes();
    // Each chunk is padded to four bytes: the JSON with spaces, the pixels with zeros.
    json.resize(json.len().next_multiple_of(4), b' ');
    let mut pixels = png;
    pixels.resize(pixels.len().next_multiple_of(4), 0);
    let length = |n: usize| (n as u32).to_le_bytes();
    let head = [&b"glTF"[..], &length(2), &length(28 + json.len() + pixels.len()), &length(json.len()), b"JSON"].concat();
    [head, json, length(pixels.len()).to_vec(), b"BIN\0".to_vec(), pixels].concat()
}

/// A zipped MaterialX file whose base color map has `n` rows, and which has `n` nodes that the
/// material doesn't use.
pub fn materialx_material(n: usize) -> Vec<u8> {
    let nodes =
        list(n, |i| format!("<constant name=\"C{i}\" type=\"color3\"><input name=\"value\" type=\"color3\" value=\"0.5,0.25,0.75\"/></constant>\n"));
    let xml = format!(
        r#"<materialx version="1.38">
{nodes}<image name="Color" type="color3"><input name="file" type="filename" value="color.png" colorspace="srgb_texture"/></image>
<standard_surface name="Surface" type="surfaceshader"><input name="base_color" type="color3" nodename="Color"/></standard_surface>
<surfacematerial name="M" type="material"><input name="surfaceshader" type="surfaceshader" nodename="Surface"/></surfacematerial>
</materialx>"#
    );
    fileio::zip::store(&[("material.mtlx", xml.into_bytes()), ("color.png", png_rows(n))]).unwrap()
}

/// A PNG with `n` short text chunks before its pixels.
pub fn png_text_chunks(n: usize) -> Vec<u8> {
    let png = png_rows(4);
    // The signature and the IHDR chunk are the first 33 bytes.
    let (head, rest) = png.split_at(33);
    let mut out = head.to_vec();
    for i in 0..n {
        let body = [&b"tEXt"[..], format!("Key{i}\0value").as_bytes()].concat();
        let mut crc = flate2::Crc::new();
        crc.update(&body);
        out.extend((body.len() as u32 - 4).to_be_bytes());
        out.extend(&body);
        out.extend(crc.sum().to_be_bytes());
    }
    out.extend(rest);
    out
}

/// A JPEG with `n` comments before its pixels.
pub fn jpeg_comments(n: usize) -> Vec<u8> {
    let jpeg = jpeg_rows(4);
    let mut out = jpeg[..2].to_vec();
    (0..n).for_each(|_| out.extend(b"\xff\xfe\x00\x0acomment!"));
    out.extend(&jpeg[2..]);
    out
}

/// A lossless JPEG XL picture, 256 pixels wide.
pub fn jxl_rows(n: usize) -> Vec<u8> {
    use craft_jxl::{EncodeOptions, ImageRef, Layout, Metadata, Samples};
    let pixels = noise(256 * n * 3);
    let image = ImageRef { width: 256, height: n as u32, layout: Layout::Rgb, samples: Samples::U8(&pixels) };
    craft_jxl::encode(&image, EncodeOptions { lossless: true, ..EncodeOptions::default() }, &Metadata::default()).unwrap()
}

/// A run-length encoded PCX picture of 24-bit color, 256 pixels wide.
pub fn pcx_rows(n: usize) -> Vec<u8> {
    // Version 5, encoded, 8 bits in each of three planes, from (0, 0) to the last pixel.
    let mut b = vec![0x0a, 5, 1, 8, 0, 0, 0, 0, 255, 0];
    b.extend((n as u16 - 1).to_le_bytes());
    b.resize(65, 0);
    b.extend([3, 0, 1, 1, 0]);
    b.resize(128, 0);
    for v in noise(256 * n * 3) {
        // A byte with its two top bits set is written as a run of one.
        b.extend((v >= 0xc0).then_some(0xc1));
        b.push(v);
    }
    b
}

/// A Pixar picture of one uncompressed RGB tile, 256 pixels wide.
pub fn pxr_rows(n: usize) -> Vec<u8> {
    let data = noise(256 * n * 3);
    let rows = n as u16;
    let mut b = vec![0x80, 0xe8, 0, 0];
    b.resize(416, 0);
    // The sizes of the picture and of a tile, the RGB channels, 8-bit samples as they are, no
    // blocks, and straight alpha.
    [rows, 256, rows, 256, 0b1110, 2, 0, 1].iter().for_each(|v| b.extend(v.to_le_bytes()));
    b.resize(512, 0);
    b.extend(520u32.to_le_bytes());
    b.extend((data.len() as u32).to_le_bytes());
    b.extend(data);
    b
}

/// A gray JPEG 2000 codestream of `n` rows of four 64 × 64 tiles, each of one code block.
pub fn jp2_tiles(n: usize) -> Vec<u8> {
    const BLOCK: usize = 1000;
    let mut b = b"\xff\x4f\xff\x51\0\x29\0\0".to_vec();
    // The picture's size and origin, and the tiles'.
    [256, 64 * n as u32, 0, 0, 64, 64, 0, 0].iter().for_each(|v| b.extend(v.to_be_bytes()));
    // One component of 8 bits.
    b.extend([0, 1, 7, 1, 1]);
    // One layer, no wavelet levels, code blocks of 64 × 64, the reversible transform.
    b.extend(b"\xff\x52\0\x0c\0\0\0\x01\0\0\x04\x04\0\x01");
    // No quantization, two guard bits and an exponent of 8: nine bit planes.
    b.extend(b"\xff\x5c\0\x04\x40\x40");
    for (i, block) in noise(4 * n * BLOCK).chunks(BLOCK).enumerate() {
        b.extend(b"\xff\x90\0\x0a");
        b.extend((i as u16).to_be_bytes());
        // This header, the marker of the data, the packet's header and its block.
        b.extend((12 + 2 + 4 + BLOCK as u32).to_be_bytes());
        b.extend(b"\0\x01\xff\x93");
        // The packet's header in bits: a packet that isn't empty (1), its block is in it (1), one
        // bit plane of zeros (01), 22 passes (1111 10000), three more bits for a length (1110), and
        // the length, 1000, in ten bits.
        b.extend([0b1101_1111, 0b1000_0111, 0b0111_1101, 0]);
        // Any bytes decode to some pixels. None is 0xff, which could start a marker.
        b.extend(block.iter().map(|v| v & 0x7f));
    }
    b.extend(b"\xff\xd9");
    b
}

/// A box of an AVIF or HEIF file.
fn iso_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    [&(8 + body.len() as u32).to_be_bytes()[..], kind, body].concat()
}

/// A box with a `version` and no flags.
fn full_box(kind: &[u8; 4], version: u8, body: &[u8]) -> Vec<u8> {
    iso_box(kind, &[&[version, 0, 0, 0][..], body].concat())
}

/// The first box of `kind` in `file`.
fn box_of<'a>(file: &'a [u8], kind: &[u8; 4]) -> &'a [u8] {
    let at = file.windows(4).position(|w| w == kind).unwrap() - 4;
    let len = u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) as usize;
    &file[at..at + len]
}

/// The tiles in a row of [`grid`].
const GRID_COLUMNS: usize = 8;

/// A picture of `rows` rows of [`GRID_COLUMNS`] tiles of 64 × 64 pixels, coded as the tiles of the
/// grid in `file`: `coding` is their item type and the box of their decoder's settings, and `tile`
/// gives the data of each.
fn grid(file: &[u8], coding: (&[u8; 4], &[u8; 4]), rows: usize, tile: impl Fn(usize) -> Vec<u8>) -> Vec<u8> {
    let tiles = rows * GRID_COLUMNS;
    let (width, height) = (GRID_COLUMNS as u32 * 64, rows as u32 * 64);
    // Item 1 is the grid, and the tiles follow it.
    let shape = [0, 0, u8::try_from(rows - 1).unwrap(), (GRID_COLUMNS - 1) as u8];
    let mut items = vec![[&shape[..], &(width as u16).to_be_bytes(), &(height as u16).to_be_bytes()].concat()];
    items.extend((0..tiles).map(tile));
    let numbered = |entry: &dyn Fn(u16) -> Vec<u8>| (1..=items.len() as u16).flat_map(entry).collect::<Vec<u8>>();
    let count = (items.len() as u16).to_be_bytes();

    let kind = |id: u16| if id == 1 { b"grid" } else { coding.0 };
    let infos = numbered(&|id| full_box(b"infe", 2, &[&id.to_be_bytes()[..], &[0, 0], kind(id), &[0]].concat()));
    let tile_ids: Vec<u8> = (2..=items.len() as u16).flat_map(u16::to_be_bytes).collect();
    let refs = iso_box(b"dimg", &[&1u16.to_be_bytes()[..], &(tiles as u16).to_be_bytes(), &tile_ids].concat());

    let size = |w: u32, h: u32| full_box(b"ispe", 0, &[w.to_be_bytes(), h.to_be_bytes()].concat());
    let properties = [&size(width, height)[..], box_of(file, b"pixi"), box_of(file, b"colr"), &size(64, 64), box_of(file, coding.1)].concat();
    // Each item's properties by number. The decoder's settings must be understood (the top bit).
    let uses = numbered(&|id| {
        let of: &[u8] = if id == 1 { &[1, 2, 3] } else { &[4, 2, 3, 0x85] };
        [&id.to_be_bytes()[..], &[of.len() as u8], of].concat()
    });
    let uses = full_box(b"ipma", 0, &[&(items.len() as u32).to_be_bytes()[..], &uses].concat());
    let properties = iso_box(b"iprp", &[iso_box(b"ipco", &properties), uses].concat());

    let head = box_of(file, b"ftyp");
    let meta = |data_at: usize| {
        let mut at = data_at;
        // Offsets and lengths of four bytes, and one extent for each item.
        let mut places = [&[0x44, 0][..], &count].concat();
        for (id, item) in (1u16..).zip(&items) {
            places.extend([&id.to_be_bytes()[..], &[0, 0, 0, 1], &(at as u32).to_be_bytes(), &(item.len() as u32).to_be_bytes()].concat());
            at += item.len();
        }
        let boxes = [
            box_of(file, b"hdlr").to_vec(),
            full_box(b"pitm", 0, &1u16.to_be_bytes()),
            full_box(b"iloc", 0, &places),
            full_box(b"iinf", 0, &[&count[..], &infos].concat()),
            full_box(b"iref", 0, &refs),
            properties.clone(),
        ];
        full_box(b"meta", 0, &boxes.concat())
    };
    let data_at = head.len() + meta(0).len() + 8;
    [head, &meta(data_at), &iso_box(b"mdat", &items.concat())].concat()
}

/// An AVIF grid of `n` rows with a green last tile and red tiles elsewhere.
pub fn avif_tiles(n: usize) -> Vec<u8> {
    const FILE: &[u8] = include_bytes!("../fixtures/avif/quadrants-grid.avif");
    // The fixture's iloc box gives the ranges for items 2 and 3.
    const RED: Range<usize> = 0x20a..0x231;
    const GREEN: Range<usize> = 0x231..0x258;
    grid(FILE, (b"av01", b"av1C"), n, |i| {
        let tile = if i + 1 == n * GRID_COLUMNS { GREEN } else { RED };
        // A padding unit makes each tile's bytes unique so the decoder reads each one.
        [&FILE[tile], &[0x7a, 5], &(i as u32).to_be_bytes(), &[0x80]].concat()
    })
}

/// A HEIF grid of `n` rows with a green last tile and red tiles elsewhere.
pub fn heif_tiles(n: usize) -> Vec<u8> {
    const FILE: &[u8] = include_bytes!("../fixtures/heif/quadrants-grid.heic");
    // The fixture's iloc box gives the ranges for items 2 and 3.
    const RED: Range<usize> = 0x27f..0x29e;
    const GREEN: Range<usize> = 0x29e..0x2bd;
    grid(FILE, (b"hvc1", b"hvcC"), n, |i| {
        let tile = if i + 1 == n * GRID_COLUMNS { GREEN } else { RED };
        FILE[tile].to_vec()
    })
}

/// A `.pcraft` document of one layer, whose `n` tiles are one above another and share their pixels.
/// It has no preview, so it opens only when its layer is read.
pub fn pcraft_tiles(n: usize) -> Vec<u8> {
    // A tile of 256 × 256 RGBA pixels of 128: a zstd frame (its size, then two blocks that each
    // repeat one byte 131,072 times), named by the BLAKE3 hash of its samples.
    const TILE: &[u8] = b"\x28\xb5\x2f\xfd\xa0\x00\x00\x04\x00\x02\x00\x10\x80\x03\x00\x10\x80";
    const HASH: &str = "35279805f2762d7ec270e30492b2005fae8dce0b82b00ee801a429270dfbcfd8";
    let mut tiles = list(n, |i| format!(r#"{{"tx":0,"ty":{i},"hash":"{HASH}"}},"#));
    tiles.pop();
    let surface = format!(r#"{{"format":{{"mode":"Rgb","sample":"U8","alpha":true}},"default":"00000000","tiles":[{tiles}]}}"#);
    let mut layer = r#"{"id":1,"name":"L","visible":true,"locks":{},"blend":"Normal","opacity":1.0,"fill_opacity":1.0,"clipped":false,"#.to_string();
    layer.push_str(r#""mask":null,"effects":{"enabled":true,"items":[],"psd_raw":null},"label":"None","psd_blocks":[],"psd_id":null,"#);
    write!(layer, r#""fill_cache":null,"content":{{"kind":"raster","surface":{surface}}}}}"#).unwrap();
    let mut document = format!(r#"{{"id":1,"name":"Untitled","size":{{"width":256,"height":{}}},"resolution_dpi":72.0,"#, 256 * n);
    write!(document, r#""mode":"Rgb","depth":"U8","icc_profile":null,"layers":[{layer}],"channels":[],"guides":{{}},"#).unwrap();
    document.push_str(r#""selection":null,"metadata":{},"global_light":{}}"#);
    let manifest = format!(r#"{{"format_version":1,"generator":"test 0.1.0","document":{document},"thumbnail":null,"composite":null}}"#);
    fileio::zip::store(&[("manifest.json".to_string(), manifest.as_bytes()), (format!("tiles/{HASH}.zst"), TILE)]).unwrap()
}

/// The style name of face `i` of [`font_faces`].
pub fn face_style(i: usize) -> String {
    format!("Style {i}")
}

/// The family of the faces of [`font_faces`].
pub const FACES: &str = "Many Faces";

/// A font collection of `n` faces. Each has its own names and its own four lists of 10,000 kerning
/// pairs, which are out of order, so that the reader sorts them.
pub fn font_faces(n: usize) -> Vec<u8> {
    const LISTS: usize = 4;
    const BASE: &[u8] = include_bytes!("../../../../assets/fonts/SourceSans3-Regular.ttf");
    const SHARED: [&[u8; 4]; 9] = [b"OS/2", b"cmap", b"glyf", b"head", b"hhea", b"hmtx", b"loca", b"maxp", b"post"];
    let number = |at: usize| u32::from_be_bytes(BASE[at..at + 4].try_into().unwrap()) as usize;
    // The bundled font's table directory: 16 bytes for each table, from byte 12.
    let table = |tag: &[u8; 4]| {
        let entry = (12..).step_by(16).find(|at| BASE[*at..].starts_with(tag)).unwrap();
        &BASE[number(entry + 8)..][..number(entry + 12)]
    };
    let words = |v: &[u16]| v.iter().flat_map(|w| w.to_be_bytes()).collect::<Vec<u8>>();
    let tables = SHARED.len() + 2;
    let mut heads = [&b"ttcf\0\x01\0\0"[..], &(n as u32).to_be_bytes()].concat();
    let directories_at = heads.len() + 4 * n;
    let directory = 12 + 16 * tables;
    (0..n).for_each(|i| heads.extend(((directories_at + i * directory) as u32).to_be_bytes()));

    let data_at = directories_at + n * directory;
    let mut data: Vec<u8> = vec![];
    // Adds a table and gives its tag, a checksum that isn't read, its place and its length.
    let mut add = |tag: &[u8; 4], body: &[u8]| {
        let entry = [&tag[..], &[0; 4], &((data_at + data.len()) as u32).to_be_bytes(), &(body.len() as u32).to_be_bytes()].concat();
        data.extend(body);
        data.resize(data.len().next_multiple_of(4), 0);
        entry
    };
    let shared = SHARED.map(|tag| add(tag, table(tag)));
    for i in 0..n {
        let style = face_style(i);
        let (full, postscript) = (format!("{FACES} {style}"), format!("ManyFaces-Style{i}"));
        let name =
            vectorcraft_text::test_fonts::name_table(&[(1, FACES), (2, style.as_str()), (4, full.as_str()), (6, postscript.as_str())]).unwrap();
        // Each list of pairs: its version, length and form, then the count and three numbers a search
        // may use.
        let pairs = (0..10_000u16).rev().flat_map(|k| [k / 100, k % 100, (k + i as u16) % 90]);
        let pair_list: Vec<u16> = [0, 14 + 60_000, 1, 10_000, 0, 0, 0].into_iter().chain(pairs).collect();
        let kern = [vec![0, LISTS as u16], pair_list.repeat(LISTS)].concat();
        let mut entries = [&shared[..], &[add(b"kern", &words(&kern)), add(b"name", &name)]].concat();
        entries.sort();
        heads.extend(words(&[1, 0, tables as u16, 0, 0, 0]));
        heads.extend(entries.concat());
    }
    [heads, data].concat()
}
