//! The parts read of JPEG 2000, HEIF and AVIF files, from files made here.

use vectorcraft_doc::source::Source;

use super::boxparts::{jpeg2000, primary_image};
use super::jp2read::boxes;

const JP2: &[u8] = include_bytes!("../../engine/tests/fixtures/jpeg2000/checker.jp2");
const RAW: &[u8] = include_bytes!("../../engine/tests/fixtures/jpeg2000/checker-raw.j2k");

/// A box of `kind`.
fn bx(kind: &[u8; 4], body: &[&[u8]]) -> Vec<u8> {
    let body = body.concat();
    [&(body.len() as u32 + 8).to_be_bytes()[..], kind, &body].concat()
}

/// `value` as a big-endian number of `width` bytes.
fn number(value: u64, width: usize) -> Vec<u8> {
    value.to_be_bytes()[8 - width..].to_vec()
}

/// The data of item `id` of [`heif`]. Each item has other bytes.
fn data(id: u32) -> Vec<u8> {
    vec![id as u8; 900 + id as usize]
}

/// How [`heif`] writes the places of its items: the version of the `iloc` box, the widths of its base
/// offsets and offsets, and whether the `meta` box comes after the data.
#[derive(Clone, Copy, Debug)]
struct Shape {
    version: u8,
    base: usize,
    offset: usize,
    meta_last: bool,
}

const SHAPE: Shape = Shape { version: 1, base: 4, offset: 4, meta_last: false };

impl Shape {
    fn wide(self) -> bool {
        self.version == 2
    }

    /// The bytes of an item's entry before its base offset.
    fn entry_head(self) -> usize {
        (if self.wide() { 4 } else { 2 }) + (if self.version > 0 { 2 } else { 0 }) + 2
    }
}

/// A file whose primary item 1 is a grid of items 2 and 3, with EXIF data (5) and an alpha image (6).
/// Item 4 is its thumbnail and item 7 its depth map. `free` data comes before that of the items.
fn heif(shape: Shape) -> Vec<u8> {
    let ftyp = bx(b"ftyp", &[b"heic\0\0\0\0mif1heic"]);
    let free = bx(b"free", &[&[9; 5000]]);
    let mdat = bx(b"mdat", &[&(1..=7).flat_map(data).collect::<Vec<_>>()]);
    let meta = |first: u64| {
        let id_width = if shape.wide() { 4 } else { 2 };
        let mut places = vec![shape.version, 0, 0, 0, (shape.offset << 4 | 4) as u8, (shape.base << 4) as u8];
        places.extend(number(7, id_width));
        let mut at = first;
        for id in 1..=7 {
            // An offset counts from the base offset when the entry has both.
            let (base, offset) = if shape.base > 0 && shape.offset > 0 { (first, at - first) } else { (at, at) };
            places.extend(number(u64::from(id), id_width));
            places.extend(vec![0; shape.entry_head() - id_width]);
            places.extend(number(base, shape.base));
            places.extend([0, 1]);
            places.extend(number(offset, shape.offset));
            places.extend(number(data(id).len() as u64, 4));
            at += data(id).len() as u64;
        }
        let references = [
            bx(b"dimg", &[&[0, 1, 0, 2, 0, 2, 0, 3]]),
            bx(b"thmb", &[&[0, 4, 0, 1, 0, 1]]),
            bx(b"cdsc", &[&[0, 5, 0, 1, 0, 1]]),
            bx(b"auxl", &[&[0, 6, 0, 1, 0, 1]]),
            bx(b"auxl", &[&[0, 7, 0, 1, 0, 1]]),
        ];
        let properties = [
            bx(b"ispe", &[&[0; 12]]),
            bx(b"auxC", &[&[0; 4], b"urn:mpeg:hevc:2015:auxid:1\0"]),
            bx(b"auxC", &[&[0; 4], b"urn:mpeg:hevc:2015:auxid:2\0"]),
        ];
        // Items 6 and 7 have two properties each, both of them essential.
        let ipma = bx(b"ipma", &[&[0, 0, 0, 0, 0, 0, 0, 2], &[0, 6, 2, 0x81, 0x82], &[0, 7, 2, 0x81, 0x83]]);
        let tables = [
            bx(b"pitm", &[&[0, 0, 0, 0, 0, 1]]),
            bx(b"iloc", &[&places]),
            bx(b"iref", &[&[0; 4], &references.concat()]),
            bx(b"iprp", &[&bx(b"ipco", &[&properties.concat()]), &ipma]),
        ];
        bx(b"meta", &[&[0; 4], &tables.concat()])
    };
    let before = (ftyp.len() + free.len() + 8) as u64;
    if shape.meta_last { [ftyp, free, mdat, meta(before)].concat() } else { [ftyp, meta(before + meta(0).len() as u64), free, mdat].concat() }
}

/// The big-endian number `b`.
fn value(b: &[u8]) -> usize {
    b.iter().fold(0, |v, b| v << 8 | usize::from(*b))
}

/// The bytes of item `id` where the `iloc` box of `file` has them.
fn item(file: &[u8], shape: Shape, id: usize) -> &[u8] {
    let meta = boxes(file).find(|(kind, _)| *kind == b"meta").unwrap().1;
    let places = boxes(&meta[4..]).find(|(kind, _)| *kind == b"iloc").unwrap().1;
    let entry = shape.entry_head() + shape.base + 2 + shape.offset + 4;
    let entry = &places[if shape.wide() { 10 } else { 8 } + (id - 1) * entry..][..entry];
    let (base, rest) = entry[shape.entry_head()..].split_at(shape.base);
    let (offset, len) = rest[2..].split_at(shape.offset);
    &file[value(base) + value(offset)..][..value(len)]
}

/// The types and sizes of the boxes of `file`.
fn sizes(file: &[u8]) -> Vec<(&[u8], usize)> {
    boxes(file).map(|(kind, data)| (kind, data.len())).collect()
}

fn image_parts(file: &[u8]) -> Option<Vec<u8>> {
    primary_image(Source::Borrowed(file)).unwrap()
}

#[test]
fn the_primary_image_keeps_its_tiles_alpha_and_exif_and_leaves_out_other_data() {
    let shapes = [
        SHAPE,
        Shape { meta_last: true, ..SHAPE },
        Shape { version: 0, base: 0, ..SHAPE },
        Shape { version: 2, base: 8, offset: 8, meta_last: true },
        Shape { offset: 0, ..SHAPE },
    ];
    for shape in shapes {
        let file = heif(shape);
        let parts = image_parts(&file).unwrap();
        for id in [1, 2, 3, 5, 6] {
            assert_eq!(item(&parts, shape, id), data(id as u32), "item {id} of {shape:?}");
        }
        let meta = sizes(&file).into_iter().find(|(kind, _)| *kind == b"meta").unwrap();
        let mdat = (&b"mdat"[..], 901 + 902 + 903 + 905 + 906);
        let kept = if shape.meta_last { [mdat, meta] } else { [meta, mdat] };
        assert_eq!(sizes(&parts)[1..], kept, "{shape:?}");
        assert_eq!(sizes(&parts)[0], (&b"ftyp"[..], 16));
    }
}

/// `file` with the bytes at `at` after the type `kind` replaced.
fn changed(mut file: Vec<u8>, kind: &[u8; 4], at: usize, to: &[u8]) -> Vec<u8> {
    let start = file.windows(4).position(|w| w == kind).unwrap() + 4 + at;
    file[start..start + to.len()].copy_from_slice(to);
    file
}

#[test]
fn an_auxiliary_image_with_an_alpha_property_is_kept() {
    let file = changed(heif(SHAPE), b"ipma", 16, &[0x82]);
    let parts = image_parts(&file).unwrap();
    assert_eq!(item(&parts, SHAPE, 7), data(7));
}

fn assert_table_limit(accepted: Vec<u8>, rejected: Vec<u8>) {
    let primary = bx(b"pitm", &[&[0, 0, 0, 0, 0, 1]]);
    let file = |table: &[u8]| bx(b"meta", &[&[0; 4], &primary, table]);
    let accepted = file(&accepted);
    assert_eq!(image_parts(&accepted), Some(accepted.clone()));
    assert_eq!(image_parts(&file(&rejected)), None);
}

#[test]
fn iloc_entry_limit() {
    let table = |count: u32| {
        let mut entries = Vec::new();
        for id in 1..=count {
            entries.extend(id.to_be_bytes());
            entries.extend([0; 6]);
        }
        bx(b"iloc", &[&[2, 0, 0, 0, 0, 0], &count.to_be_bytes(), &entries])
    };
    assert_table_limit(table(65_536), table(65_537));
}

#[test]
fn iloc_extent_limit() {
    let table = |last_count: u16| {
        // The two entries have 65,535 and `last_count` extents with zero-width fields.
        bx(b"iloc", &[&[0, 0, 0, 0, 0, 0, 0, 2], &[0, 2, 0, 0, 255, 255], &[0, 3, 0, 0], &last_count.to_be_bytes()])
    };
    assert_table_limit(table(1), table(2));
}

#[test]
fn iref_reference_limit() {
    let table = |count: u16| {
        let targets = [0, 1].repeat(usize::from(count));
        let first = bx(b"thmb", &[&2u16.to_be_bytes(), &count.to_be_bytes(), &targets]);
        let last = bx(b"thmb", &[&[0, 3, 0, 1, 0, 1]]);
        bx(b"iref", &[&[0; 4], &first, &last])
    };
    // Each reference box counts once in addition to its targets.
    assert_table_limit(table(65_533), table(65_534));
}

#[test]
fn ipco_property_limit() {
    let property = bx(b"ispe", &[&[0; 4], &1u32.to_be_bytes(), &1u32.to_be_bytes()]);
    let table = |count| bx(b"iprp", &[&bx(b"ipco", &[&property.repeat(count)])]);
    assert_table_limit(table(65_535), table(65_536));
}

#[test]
fn too_many_property_associations_leave_the_file_to_be_read_whole() {
    let mut entries = Vec::new();
    for id in 1..=257_u16 {
        entries.extend(id.to_be_bytes());
        entries.push(255);
        entries.extend([1; 255]);
    }
    // The first table has 65,535 associations.
    let first = bx(b"ipma", &[&[0; 4], &257_u32.to_be_bytes(), &entries]);
    let properties = bx(b"ipco", &[&bx(b"ispe", &[&[0; 12]])]);
    let primary = bx(b"pitm", &[&[0, 0, 0, 0, 0, 1]]);
    let file = |count: u8| {
        let last = bx(b"ipma", &[&[0; 4], &1_u32.to_be_bytes(), &[1, 2, count], &vec![1; usize::from(count)]]);
        bx(b"meta", &[&[0; 4], &primary, &bx(b"iprp", &[&properties, &first, &last])])
    };
    assert!(image_parts(&file(1)).is_some());
    assert_eq!(image_parts(&file(2)), None);
}

#[test]
fn tables_that_are_not_understood_leave_the_file_to_be_read_whole() {
    let file = heif(SHAPE);
    let cases = [
        ("the file as it is", file.clone(), true),
        ("a later version", changed(file.clone(), b"iloc", 0, &[3]), false),
        ("a base offset of 9 bytes", changed(file.clone(), b"iloc", 5, &[0x90]), false),
        ("more entries than there are", changed(file.clone(), b"iloc", 6, &[1, 0]), false),
        ("more references than there are", changed(file.clone(), b"dimg", 2, &[1, 0]), false),
        ("more properties than there are", changed(file.clone(), b"ipma", 6, &[1, 0]), false),
        ("data in another item", changed(file.clone(), b"iloc", 11, &[2]), false),
        ("data in the meta box", changed(file.clone(), b"iloc", 11, &[1]), true),
    ];
    for (what, file, reads) in cases {
        assert_eq!(image_parts(&file).is_some(), reads, "{what}");
    }
    // The table of the primary item, 14 bytes long, becomes a box that is passed over.
    let at = file.windows(4).position(|w| w == b"pitm").unwrap();
    let unnamed = [&file[..at], b"free", &file[at + 4..]].concat();
    assert_eq!(image_parts(&unnamed), None, "no primary item");
}

#[test]
fn repeated_item_tables_leave_the_file_to_be_read_whole() {
    let primary = bx(b"pitm", &[&[0, 0, 0, 0, 0, 1]]);
    let places = bx(b"iloc", &[&[0; 8]]);
    let references = bx(b"iref", &[&[0; 4]]);
    let list = bx(b"ipco", &[]);
    let properties = bx(b"iprp", &[&list]);
    let meta = |tables: &[&[u8]]| bx(b"meta", &[&[0; 4], &tables.concat()]);
    let single = meta(&[&primary, &places, &references, &properties]);
    assert_eq!(image_parts(&single), Some(single.clone()));
    for table in [&primary, &places, &references, &properties] {
        let repeated = meta(&[&primary, &places, &references, &properties, table]);
        assert_eq!(image_parts(&repeated), None, "{:?}", &table[4..8]);
    }
    let repeated_list = bx(b"iprp", &[&list, &list]);
    assert_eq!(image_parts(&meta(&[&primary, &places, &references, &repeated_list])), None);
}

#[test]
fn short_uuid_types_leave_the_file_to_be_read_whole() {
    let ftyp = bx(b"ftyp", &[b"avif\0\0\0\0avif"]);
    let uuid = bx(b"uuid", &[&[0; 16]]);
    assert_eq!(image_parts(&[&ftyp[..], &uuid].concat()), Some(ftyp.clone()));
    let short = bx(b"uuid", &[&[0; 15]]);
    assert_eq!(image_parts(&[&ftyp[..], &short].concat()), None);
    assert_eq!(image_parts(&[&ftyp[..], &uuid[..uuid.len() - 1]].concat()), None);
}

#[test]
fn too_many_top_level_boxes_leave_the_file_to_be_read_whole() {
    let empty = bx(b"free", &[]);
    let mut file = empty.repeat((1 << 16) - 1);
    assert_eq!(image_parts(&file), Some(vec![]));
    assert_eq!(jpeg2000(Source::Borrowed(&file)).unwrap(), Some(file.clone()));
    file.extend(empty);
    assert_eq!(image_parts(&file), None);
    assert_eq!(jpeg2000(Source::Borrowed(&file)).unwrap(), None);
}

#[test]
fn both_extents_of_an_item_move_past_the_bytes_left_out() {
    let primary = bx(b"pitm", &[&[0, 0, 0, 0, 0, 1]]);
    let meta = |base: u64, first: u64, second: u64| {
        let places = bx(
            b"iloc",
            &[
                &[0, 0, 0, 0, 0x84, 0x80, 0, 1, 0, 1, 0, 0],
                &base.to_be_bytes(),
                &[0, 2],
                &first.to_be_bytes(),
                &3u32.to_be_bytes(),
                &second.to_be_bytes(),
                &3u32.to_be_bytes(),
            ],
        );
        bx(b"meta", &[&[0; 4], &primary, &places])
    };
    let base = (meta(0, 0, 0).len() + 8) as u64;
    let payload = bx(b"mdat", &[b"---abc---def"]);
    let file = [meta(base, 3, 9), payload.clone()].concat();
    let packed = [meta(base, 0, 3), bx(b"mdat", &[b"abcdef"])].concat();
    assert_eq!(image_parts(&file), Some(packed));
    let touching = [meta(base, 3, 6), payload.clone()].concat();
    let packed = [meta(base, 0, 3), bx(b"mdat", &[b"abc---"])].concat();
    assert_eq!(image_parts(&touching), Some(packed));
    let overlapping = [meta(base, 5, 3), payload.clone()].concat();
    assert_eq!(image_parts(&overlapping), None);
    assert_eq!(image_parts(&[meta(base, 3, u64::MAX), payload].concat()), None);
}

#[test]
fn two_needed_items_can_share_file_bytes() {
    // Give item 2 the same extent as item 1.
    let extent = [0u32.to_be_bytes(), 901u32.to_be_bytes()].concat();
    let file = changed(heif(SHAPE), b"iloc", 40, &extent);
    let parts = image_parts(&file).unwrap();
    assert_eq!(item(&parts, SHAPE, 1), data(1));
    assert_eq!(item(&parts, SHAPE, 2), data(1));
}

/// A decoder refuses a box that runs past the end of the file, so what is missing stays missing.
#[test]
fn a_file_cut_short_stays_as_much_too_short() {
    let file = heif(SHAPE);
    let parts = image_parts(&file[..file.len() - 100]).unwrap();
    let at = parts.windows(4).position(|w| w == b"mdat").unwrap() - 4;
    assert_eq!(at + value(&parts[at..at + 4]), parts.len() + 100);

    let short = &JP2[..JP2.len() - 5];
    assert_eq!(jpeg2000(Source::Borrowed(short)).unwrap().unwrap(), short);
    // What follows the boxes and is no box is kept as well.
    let ended = [&heif(SHAPE)[..], &[1, 2, 3]].concat();
    assert_eq!(image_parts(&ended).unwrap(), [image_parts(&heif(SHAPE)).unwrap(), vec![1, 2, 3]].concat());
}

#[test]
fn an_image_sequence_without_items_keeps_the_header_that_tells_it() {
    let ftyp = bx(b"ftyp", &[b"avis\0\0\0\0avis"]);
    let file = [ftyp.clone(), bx(b"moov", &[&[7; 3000]]), bx(b"mdat", &[&[8; 3000]])].concat();
    assert_eq!(image_parts(&file).unwrap(), [ftyp, bx(b"moov", &[])].concat());
}

#[test]
fn jpeg_2000_files_keep_the_boxes_their_decoder_uses() {
    let codestream = JP2.windows(4).position(|w| w == b"jp2c").unwrap() - 4;
    let (header, picture) = JP2.split_at(codestream);
    let xml = bx(b"xml ", &[&[b' '; 5000]]);
    let parts = |file: &[u8]| jpeg2000(Source::Borrowed(file)).unwrap();
    assert_eq!(parts(&[header, &xml, picture, &xml].concat()).unwrap(), JP2);
    // The decoder refuses a file with a second codestream by its header.
    let second = bx(b"jp2c", &[&[3; 4000]]);
    assert_eq!(parts(&[JP2, &second, &xml].concat()).unwrap(), [JP2, &bx(b"jp2c", &[])].concat());
    // A codestream that goes on to the end of the file, and one with a size of 64 bits.
    let open = [&[0; 4][..], &picture[4..]].concat();
    assert_eq!(parts(&[header, &xml, &open].concat()).unwrap(), [header, &open].concat());
    let large = [&[0, 0, 0, 1][..], b"jp2c", &number(picture.len() as u64 + 8, 8), &picture[8..]].concat();
    assert_eq!(parts(&[header, &xml, &large].concat()).unwrap(), [header, &large].concat());
    // A bare codestream has no boxes to leave out.
    assert_eq!(parts(RAW), None);
}

#[test]
fn jpeg_2000_keeps_the_header_of_a_box_before_the_file_type() {
    let (signature, rest) = JP2.split_at(12);
    let free = bx(b"free", &[&[9; 5000]]);
    let file = [signature, &free, rest].concat();
    let expected = [signature, &bx(b"free", &[]), rest].concat();
    assert_eq!(jpeg2000(Source::Borrowed(&file)).unwrap(), Some(expected));
}
