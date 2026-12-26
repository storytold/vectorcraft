const ALPHA: &[u8] = include_bytes!("../../../../../tests/fixtures/avif/quadrants-alpha.avif");

const TEN_BIT: &[u8] = include_bytes!("../../../../../tests/fixtures/avif/quadrants-10bit.avif");

const LOSSY_420: &[u8] = include_bytes!("../../../../../tests/fixtures/avif/quadrants-420.avif");

const GRID: &[u8] = include_bytes!("../../../../../tests/fixtures/avif/quadrants-grid.avif");

const PPI300: &[u8] = include_bytes!("../../../../../tests/fixtures/avif/quadrants-300ppi.avif");

const ROTATED_300X150: &[u8] = include_bytes!("../../../../../tests/fixtures/avif/wide-rotated-300x150.avif");

const MIRRORED: &[u8] = include_bytes!("../../../../../tests/fixtures/avif/wide-mirrored.avif");

const TONES: &[u8] = include_bytes!("../../../../../tests/fixtures/avif/tones.avif");

const TONES_P3_NCLX: &[u8] = include_bytes!("../../../../../tests/fixtures/avif/tones-p3-nclx.avif");

const TONES_BT2020_NCLX: &[u8] = include_bytes!("../../../../../tests/fixtures/avif/tones-bt2020-nclx.avif");

const SEQUENCE: &[u8] = include_bytes!("../../../../../tests/fixtures/avif/sequence.avif");

#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
fn decoded(bytes: &[u8]) -> image::RgbaImage {
    let raster = load::raster_image(bytes).unwrap();
    image::load_from_memory(&raster.blob.bytes).unwrap().to_rgba8()
}

/// What [`tones`] writes round the AV1 picture of `tones.avif`.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
#[derive(Default)]
struct Parts<'a> {
    /// An `nclx` box: color primaries and transfer characteristics (the matrix stays identity).
    nclx: Option<(u16, u16)>,
    icc: Option<&'a [u8]>,
    /// EXIF XResolution and YResolution, as numerator and denominator, in pixels per inch.
    ppi: Option<[(u32, u32); 2]>,
}

/// The version and flags of a full box, all zero.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
const FULL: [u8; 4] = [0; 4];

/// A box of `kind`.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
fn bx(kind: &[u8; 4], body: &[&[u8]]) -> Vec<u8> {
    let body = body.concat();
    [&(body.len() as u32 + 8).to_be_bytes()[..], kind, &body].concat()
}

/// An `ispe` box.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
fn ispe(w: u32, h: u32) -> Vec<u8> {
    bx(b"ispe", &[&FULL, &w.to_be_bytes(), &h.to_be_bytes()])
}

/// The AV1 data of the 32 × 32 lossless picture of `tones.avif`.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
fn picture() -> &'static [u8] {
    super::jp2read::boxes(TONES).find(|(kind, _)| *kind == b"mdat").unwrap().1
}

/// An item of [`container`]: its id, type, data and properties, counted from 1.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
type Item<'a> = (u16, &'a [u8; 4], &'a [u8], &'a [u8]);

/// An AVIF file whose primary item is 1, with the items' data in `idat`, and references between
/// items: a type, the item that refers and the items it refers to.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
fn container(items: &[Item], properties: &[Vec<u8>], references: &[(&[u8; 4], u16, &[u16])]) -> Vec<u8> {
    let count = (items.len() as u16).to_be_bytes();
    let (mut infos, mut places, mut data, mut associations) = (vec![], vec![], vec![], vec![]);
    for (id, kind, bytes, props) in items {
        infos.extend(bx(b"infe", &[&[2, 0, 0, 0], &id.to_be_bytes(), &[0, 0], *kind, &[0]]));
        // Construction method 1 (`idat`), data reference 0, one extent.
        places.extend([&id.to_be_bytes()[..], &[0, 1, 0, 0, 0, 1], &(data.len() as u32).to_be_bytes(), &(bytes.len() as u32).to_be_bytes()].concat());
        data.extend_from_slice(bytes);
        associations.extend([&id.to_be_bytes()[..], &[props.len() as u8], props].concat());
    }
    let mut refs = vec![];
    for (kind, from, to) in references {
        let to_ids: Vec<u8> = to.iter().flat_map(|id| id.to_be_bytes()).collect();
        refs.extend(bx(kind, &[&from.to_be_bytes(), &(to.len() as u16).to_be_bytes(), &to_ids]));
    }
    let ipma = bx(b"ipma", &[&FULL, &(items.len() as u32).to_be_bytes(), &associations]);
    let meta = [
        bx(b"hdlr", &[&FULL, b"\0\0\0\0pict", &[0; 13]]),
        bx(b"pitm", &[&FULL, &[0, 1]]),
        bx(b"iloc", &[&[1, 0, 0, 0, 0x44, 0], &count, &places]),
        bx(b"iinf", &[&FULL, &count, &infos]),
        bx(b"iref", &[&FULL, &refs]),
        bx(b"iprp", &[&bx(b"ipco", &[&properties.concat()]), &ipma]),
        bx(b"idat", &[&data]),
    ];
    [bx(b"ftyp", &[b"avif\0\0\0\0avifmif1miaf"]), bx(b"meta", &[&FULL, &meta.concat()])].concat()
}

/// An AVIF file with the 32 × 32 lossless picture of `tones.avif` and `parts`.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
fn tones(parts: &Parts) -> Vec<u8> {
    let mut properties = vec![ispe(32, 32), bx(b"av1C", &[&[0x81, 0x20, 0, 0]])];
    if let Some((primaries, transfer)) = parts.nclx {
        properties.push(bx(b"colr", &[b"nclx", &primaries.to_be_bytes(), &transfer.to_be_bytes(), &[0, 0, 0x80]]));
    }
    if let Some(icc) = parts.icc {
        properties.push(bx(b"colr", &[b"prof", icc]));
    }
    let associations: Vec<u8> = (1..=properties.len() as u8).collect();
    let mut exif = vec![];
    if let Some([x, y]) = parts.ppi {
        // The offset of the TIFF structure, then one IFD of three entries and the two rationals.
        exif.extend([0; 4]);
        exif.extend(b"II*\0");
        exif.extend(8u32.to_le_bytes());
        exif.extend(3u16.to_le_bytes());
        for (tag, kind, value) in [(282u16, 5u16, 50u32), (283, 5, 58), (296, 3, 2)] {
            exif.extend(tag.to_le_bytes());
            exif.extend(kind.to_le_bytes());
            exif.extend(1u32.to_le_bytes());
            exif.extend(value.to_le_bytes());
        }
        exif.extend(0u32.to_le_bytes());
        for value in [x.0, x.1, y.0, y.1] {
            exif.extend(value.to_le_bytes());
        }
    }
    let mut items: Vec<Item> = vec![(1, b"av01", picture(), &associations)];
    if exif.is_empty() {
        return container(&items, &properties, &[]);
    }
    items.push((2, b"Exif", &exif, &[]));
    container(&items, &properties, &[(b"cdsc", 2, &[1])])
}
