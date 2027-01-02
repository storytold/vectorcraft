//! Image resolution metadata (pixels per inch) in the formats the image decoder reads: PNG `pHYs`,
//! JPEG JFIF density or EXIF, TIFF and WebP EXIF resolution tags, and BMP pixels per metre. An image
//! converted to PNG keeps it as a `pHYs` chunk ([`with_png_resolution`]).

const INCH_M: f64 = 0.0254;
const INCH_CM: f64 = 2.54;

/// Is `bytes` a PNG, JPEG, TIFF, WebP or BMP file, the formats [`resolution`] reads?
pub fn reads(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(&[0xff, 0xd8])
        || bytes.starts_with(b"II*\0")
        || bytes.starts_with(b"MM\0*")
        || is_big_tiff(bytes)
        || (bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
        || bytes.starts_with(b"BM")
}

/// The resolution a PNG, JPEG, TIFF, WebP or BMP file declares as (horizontal, vertical) ppi, each
/// from 1 to 100,000; `None` when it declares none (or only an aspect ratio), and for other files. A
/// TIFF's is that of the image it is shown as: the first with a size that is not a reduced copy or
/// a mask, or the first directory's when there is none. A JPEG's is its JFIF density, or that of its
/// EXIF block when the JFIF density is missing or out of that range.
pub fn resolution(bytes: &[u8]) -> Option<(f64, f64)> {
    let r = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        png(bytes)
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        jpeg(bytes)
    } else if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        match crate::tiff_page::later_shown_page(bytes) {
            Some(shown) => directory(&held(bytes), shown.ifd, false),
            None => tiff(bytes),
        }
    } else if is_big_tiff(bytes) {
        crate::tiff_page::shown_page(bytes).and_then(|shown| directory(&held(bytes), shown.ifd, true))
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        webp(bytes)
    } else if bytes.starts_with(b"BM") {
        bmp(bytes)
    } else {
        None
    };
    r.filter(in_range)
}

/// Whether both axes of a (horizontal, vertical) resolution are from 1 to 100,000 ppi, the range an
/// image's declared resolution is used in.
pub fn in_range(&(x, y): &(f64, f64)) -> bool {
    [x, y].iter().all(|v| (1.0..=100_000.0).contains(v))
}

/// `n` bytes at `at` (`None` past the end; offsets come from the file, so no overflow either).
fn slice(b: &[u8], at: usize, n: usize) -> Option<&[u8]> {
    b.get(at..at.checked_add(n)?)
}
fn bytes<const N: usize>(b: &[u8], at: usize) -> Option<[u8; N]> {
    slice(b, at, N)?.try_into().ok()
}
fn be16(b: &[u8], at: usize) -> Option<u16> {
    bytes(b, at).map(u16::from_be_bytes)
}
fn be32(b: &[u8], at: usize) -> Option<u32> {
    bytes(b, at).map(u32::from_be_bytes)
}
fn le32(b: &[u8], at: usize) -> Option<u32> {
    bytes(b, at).map(u32::from_le_bytes)
}

/// Pixels per inch from the whole pixels per metre PNG and BMP store: a whole number of ppi when
/// the metre value is that rounded (300 ppi is stored as 11811 per metre, 299.9994 ppi).
fn per_metre(ppm: u32) -> f64 {
    let v = ppm as f64 * INCH_M;
    let whole = v.round();
    if (v - whole).abs() <= INCH_M / 2.0 + 1e-9 { whole } else { v }
}

/// PNG chunks after the signature: (type, data).
pub fn png_chunks(b: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut at = 8;
    std::iter::from_fn(move || {
        let len = be32(b, at)? as usize;
        let ty = slice(b, at + 4, 4)?;
        let data = slice(b, at + 8, len)?;
        at = at.checked_add(12 + len)?;
        Some((ty, data))
    })
}

fn png(b: &[u8]) -> Option<(f64, f64)> {
    let (_, d) = png_chunks(b).take_while(|(ty, _)| *ty != b"IDAT").find(|(ty, _)| *ty == b"pHYs")?;
    // Unit 1 = metre; 0 only gives the pixel aspect ratio.
    (d.get(8) == Some(&1)).then(|| (per_metre(be32(d, 0).unwrap_or(0)), per_metre(be32(d, 4).unwrap_or(0))))
}

fn jpeg(b: &[u8]) -> Option<(f64, f64)> {
    let (mut jfif, mut exif) = (None, None);
    let mut at = 2;
    while at + 4 <= b.len() && b[at] == 0xff {
        let marker = b[at + 1];
        // 0xff fill bytes pad between segments.
        if marker == 0xff {
            at += 1;
            continue;
        }
        if marker == 0xd8 || marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            at += 2;
            continue;
        }
        // Start of scan or end of image: no more metadata.
        if marker == 0xda || marker == 0xd9 {
            break;
        }
        let len = be16(b, at + 2)? as usize;
        let seg = slice(b, at + 4, len.checked_sub(2)?)?;
        match marker {
            0xe0 if seg.starts_with(b"JFIF\0") && seg.len() >= 12 => {
                let (x, y) = (be16(seg, 8)? as f64, be16(seg, 10)? as f64);
                jfif = match seg[7] {
                    1 => Some((x, y)),
                    2 => Some((x * INCH_CM, y * INCH_CM)),
                    _ => None,
                };
            }
            0xe1 if seg.starts_with(b"Exif\0\0") => exif = tiff(&seg[6..]),
            _ => {}
        }
        at += 2 + len;
    }
    jfif.filter(in_range).or(exif)
}

/// TIFF (or EXIF) IFD0 XResolution / YResolution / ResolutionUnit, as (horizontal, vertical) ppi
/// in the stored pixels' axes, unchecked; `None` without an absolute unit.
pub fn tiff(b: &[u8]) -> Option<(f64, f64)> {
    tiff_at(&held(b))
}

/// Fills a buffer with a TIFF's bytes from an offset on. `false` when the TIFF ends before that.
type ReadAt<'a> = &'a dyn Fn(usize, &mut [u8]) -> bool;

/// The reader of a TIFF that is held whole.
fn held(b: &[u8]) -> impl Fn(usize, &mut [u8]) -> bool {
    move |at, out| slice(b, at, out.len()).map(|from| out.copy_from_slice(from)).is_some()
}

/// [`tiff`] of a TIFF that `read` gives a few bytes of at a time: its header, the entries of its
/// first directory, and the resolution's values.
pub fn tiff_at(read: ReadAt<'_>) -> Option<(f64, f64)> {
    let mut head = [0; 8];
    if !read(0, &mut head) {
        return None;
    }
    let ifd = if head.starts_with(b"II") { le32(&head, 4) } else { be32(&head, 4) }?;
    directory(read, ifd as usize, false)
}

/// Is `b` a BigTIFF, whose directories count with 8 bytes and have entries of 20 bytes?
pub(crate) fn is_big_tiff(b: &[u8]) -> bool {
    b.starts_with(b"II+\0") || b.starts_with(b"MM\0+")
}

/// Reads the resolution from the directory at `ifd` using the BigTIFF layout when `big` is true
/// and the classic TIFF layout otherwise.
fn directory(read: ReadAt<'_>, ifd: usize, big: bool) -> Option<(f64, f64)> {
    fn array<const N: usize>(read: ReadAt<'_>, at: usize) -> Option<[u8; N]> {
        let mut out = [0; N];
        read(at, &mut out).then_some(out)
    }
    let le = array(read, 0)? == *b"II";
    let u16_at = |at: usize| array(read, at).map(if le { u16::from_le_bytes } else { u16::from_be_bytes });
    let u32_at = |at: usize| array(read, at).map(if le { u32::from_le_bytes } else { u32::from_be_bytes });
    let u64_at = |at: usize| array(read, at).map(if le { u64::from_le_bytes } else { u64::from_be_bytes });
    let count = if big { usize::try_from(u64_at(ifd)?).ok()? } else { usize::from(u16_at(ifd)?) };
    let (head, entry_len, value) = if big { (8, 20, 12) } else { (2, 12, 8) };
    let (mut x, mut y, mut unit) = (None, None, 2);
    for i in 0..count {
        let e = ifd.checked_add(i.checked_mul(entry_len)?.checked_add(head)?)?;
        let value_at = |field_type: u16| {
            if big && (u16_at(e.checked_add(2)?)? != field_type || u64_at(e.checked_add(4)?)? != 1) {
                return None;
            }
            e.checked_add(value)
        };
        // The 8 bytes of a RATIONAL are in a BigTIFF's entry; a TIFF's entry points to them. They are
        // read once all the entries are, so that a file on disk is read in order.
        let rational_at = || {
            let at = value_at(5)?;
            if big { Some(at) } else { Some(u32_at(at)? as usize) }
        };
        match u16_at(e)? {
            282 => x = rational_at(),
            283 => y = rational_at(),
            296 => unit = u16_at(value_at(3)?)?,
            _ => {}
        }
    }
    let k = match unit {
        2 => 1.0,
        3 => INCH_CM,
        _ => return None,
    };
    let rational = |at: usize| {
        let (n, d) = (u32_at(at)?, u32_at(at.checked_add(4)?)?);
        (d != 0).then_some(n as f64 / d as f64)
    };
    let x = x.and_then(rational)?;
    Some((x * k, y.and_then(rational).unwrap_or(x) * k))
}

fn webp(b: &[u8]) -> Option<(f64, f64)> {
    let mut at = 12;
    while at + 8 <= b.len() {
        let len = le32(b, at + 4)? as usize;
        let data = slice(b, at + 8, len)?;
        if &b[at..at + 4] == b"EXIF" {
            return tiff(data.strip_prefix(b"Exif\0\0").unwrap_or(data));
        }
        at += 8 + len + (len & 1);
    }
    None
}

fn bmp(b: &[u8]) -> Option<(f64, f64)> {
    let (x, y) = craft_image_codecs::bmp_probe::pixels_per_meter(b)?;
    Some((per_metre(x.unsigned_abs()), per_metre(y.unsigned_abs())))
}

/// Pixels per metre for a resolution in pixels per inch (the unit `pHYs` stores).
pub fn pixels_per_metre(ppi: f64) -> u32 {
    (ppi / INCH_M).round().clamp(1.0, u32::MAX as f64) as u32
}

/// PNG CRC-32 (the polynomial ZIP uses) of `parts` read one after another.
pub(crate) fn crc32(parts: &[&[u8]]) -> u32 {
    let mut crc = !0u32;
    for &b in parts.iter().flat_map(|p| p.iter()) {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & u32::from(crc & 1 != 0).wrapping_neg());
        }
    }
    !crc
}

/// A whole `pHYs` chunk (length, type, data, CRC) declaring `x` × `y` pixels per inch.
pub fn phys_chunk(x: f64, y: f64) -> Vec<u8> {
    let ppm = (pixels_per_metre(x).max(1), pixels_per_metre(y).max(1));
    craft_image_codecs::raw_metadata::png_pixels_per_meter_chunk(ppm).map_or_else(|_| Vec::new(), |chunk| chunk.to_vec())
}

/// `png` with a `pHYs` chunk declaring `ppi` right after the header (any existing one is replaced).
pub fn with_png_resolution(png: &[u8], (x, y): (f64, f64)) -> Vec<u8> {
    let resolution = (pixels_per_metre(x), pixels_per_metre(y));
    craft_image_codecs::raw_metadata::with_png_pixels_per_meter(png, resolution, png.len().saturating_add(21)).unwrap_or_else(|_| png.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_of(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbaImage::new(w, h).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    /// The `pHYs` chunk carries the CRC a PNG reader checks, and replaces the one already there.
    #[test]
    fn a_png_takes_its_resolution_and_still_decodes() {
        let png = png_of(4, 3);
        assert_eq!(resolution(&png), None);
        let tagged = with_png_resolution(&png, (300.0, 150.0));
        assert_eq!(resolution(&tagged), Some((300.0, 150.0)));
        let again = with_png_resolution(&tagged, (72.0, 72.0));
        assert_eq!(resolution(&again), Some((72.0, 72.0)), "replaced, not duplicated");
        assert_eq!(again.len(), tagged.len());
        let img = image::load_from_memory(&again).unwrap();
        assert_eq!((img.width(), img.height()), (4, 3));
        // Every PNG ends with this IEND chunk CRC.
        assert_eq!(crc32(&[b"IEND"]), 0xAE42_6082);
    }

    #[test]
    fn jpeg_resolution_uses_exif_when_jfif_density_is_unusable() {
        // Synthetic JPEG metadata: JFIF APP0 and an EXIF APP1 with two IFD0 rational densities.
        // No compressed image data is needed by the header-only resolution reader.
        let jpeg = |unit: u8, x: u16, y: u16, exif_x: u32| {
            let mut file = vec![0xff, 0xd8, 0xff, 0xe0, 0, 16];
            file.extend_from_slice(b"JFIF\0");
            file.extend_from_slice(&[1, 2, unit]);
            file.extend_from_slice(&x.to_be_bytes());
            file.extend_from_slice(&y.to_be_bytes());
            file.extend_from_slice(&[0, 0]);
            let mut tiff = b"II*\0".to_vec();
            tiff.extend_from_slice(&8u32.to_le_bytes());
            tiff.extend_from_slice(&3u16.to_le_bytes());
            for (tag, ty, value) in [(282u16, 5u16, 50u32), (283, 5, 58), (296, 3, 2)] {
                tiff.extend_from_slice(&tag.to_le_bytes());
                tiff.extend_from_slice(&ty.to_le_bytes());
                tiff.extend_from_slice(&1u32.to_le_bytes());
                tiff.extend_from_slice(&value.to_le_bytes());
            }
            tiff.extend_from_slice(&0u32.to_le_bytes());
            for value in [exif_x, 1, 150, 1] {
                tiff.extend_from_slice(&value.to_le_bytes());
            }
            file.extend_from_slice(&[0xff, 0xe1]);
            file.extend_from_slice(&(u16::try_from(tiff.len() + 8).unwrap()).to_be_bytes());
            file.extend_from_slice(b"Exif\0\0");
            file.extend(tiff);
            file.extend_from_slice(&[0xff, 0xd9]);
            file
        };
        // Both density axes must be usable. 65535 per centimetre is above the ppi limit.
        for (unit, x, y) in [(1, 0, 72), (1, 72, 0), (2, 65535, 100), (0, 1, 1)] {
            assert_eq!(resolution(&jpeg(unit, x, y, 300)), Some((300.0, 150.0)), "JFIF {unit}: {x} x {y}");
        }
        // A usable absolute JFIF density retains priority, even when EXIF is present.
        assert_eq!(resolution(&jpeg(1, 96, 72, 300)), Some((96.0, 72.0)));
        assert_eq!(resolution(&jpeg(1, 0, 72, 0)), None);
    }

    #[test]
    fn bmp_resolution_keeps_fractional_axes_and_rounds_near_whole_ppi() {
        let bmp = bmp_resolution_header(108, 6001, 11811);
        let (horizontal, vertical) = resolution(&bmp).expect("recorded physical resolution");
        assert!((horizontal - 152.4254).abs() < 1e-9);
        assert_eq!(vertical, 300.0);
    }

    #[test]
    fn bmp_resolution_requires_complete_positive_density_in_range() {
        let bmp = bmp_resolution_header(40, 3937008, 6001);
        assert_eq!(resolution(&bmp).map(|(x, _)| x), Some(100_000.0));
        for len in 0..bmp.len() {
            assert_eq!(resolution(&bmp[..len]), None, "only {len} header bytes");
        }
        for (dib_size, x, y) in [(12, 11811, 11811), (40, -1, 11811), (40, 11811, 0), (40, 1, 11811), (40, 11811, 3937009)] {
            assert_eq!(resolution(&bmp_resolution_header(dib_size, x, y)), None, "DIB {dib_size}, density {x} by {y}");
        }
    }

    /// A BigTIFF's resolution is that of the image it is shown as, in both byte orders and in either
    /// unit.
    #[test]
    fn a_bigtiffs_resolution_is_read_from_the_image_it_shows() {
        for le in [true, false] {
            let num = |v: u64, n: usize| if le { v.to_le_bytes()[..n].to_vec() } else { v.to_be_bytes()[8 - n..].to_vec() };
            // A directory of NewSubfileType `kind`, 2 × 1 pixels, `x` by `y` to the unit `unit`.
            let directory = |kind: u64, (x, y): (u64, u64), unit: u64, next: u64| {
                let long = |v: u64| [num(v, 4), vec![0; 4]].concat();
                let rational = |v: u64| [num(v, 4), num(1, 4)].concat();
                let entries = [
                    (254, 4, long(kind)),
                    (256, 4, long(2)),
                    (257, 4, long(1)),
                    (282, 5, rational(x)),
                    (283, 5, rational(y)),
                    (296, 3, [num(unit, 2), vec![0; 6]].concat()),
                ];
                let mut dir = num(entries.len() as u64, 8);
                for (tag, ty, value) in entries {
                    dir.extend([num(tag, 2), num(ty, 2), num(1, 8), value].concat());
                }
                dir.extend(num(next, 8));
                dir
            };
            let head = [if le { b"II".to_vec() } else { b"MM".to_vec() }, num(43, 2), num(8, 2), num(0, 2), num(16, 8)].concat();
            let copy = directory(1, (72, 72), 2, 16 + 136);
            assert_eq!(copy.len(), 136);
            let inch = [head.clone(), copy.clone(), directory(0, (300, 150), 2, 0)].concat();
            assert!(reads(&inch));
            assert_eq!(resolution(&inch), Some((300.0, 150.0)), "little-endian {le}");
            let cm = [head.clone(), copy, directory(0, (100, 50), 3, 0)].concat();
            assert_eq!(resolution(&cm), Some((254.0, 127.0)), "little-endian {le}");
            let mut first = [head.clone(), directory(0, (300, 150), 2, 0)].concat();
            assert_eq!(resolution(&first), Some((300.0, 150.0)), "little-endian {le}");
            // XResolution is the fourth entry, with its count after the tag and type.
            let x_count = head.len() + 8 + 3 * 20 + 4;
            first[x_count..x_count + 8].copy_from_slice(&num(2, 8));
            assert_eq!(resolution(&first), None, "XResolution count 2, little-endian {le}");
            // Without a YResolution, the fifth entry, the XResolution is that of both axes.
            let mut one_axis = [head.clone(), directory(0, (300, 150), 2, 0)].concat();
            let y_tag = head.len() + 8 + 4 * 20;
            one_axis[y_tag..y_tag + 2].copy_from_slice(&num(284, 2));
            assert_eq!(resolution(&one_axis), Some((300.0, 300.0)), "XResolution alone, little-endian {le}");
            let unitless = [head, directory(0, (300, 150), 1, 0)].concat();
            assert_eq!(resolution(&unitless), None, "little-endian {le}");
        }
    }

    fn bmp_resolution_header(dib_size: u32, x: i32, y: i32) -> [u8; 46] {
        let mut header = [0; 46];
        header[..2].copy_from_slice(b"BM");
        header[14..18].copy_from_slice(&dib_size.to_le_bytes());
        header[38..42].copy_from_slice(&x.to_le_bytes());
        header[42..46].copy_from_slice(&y.to_le_bytes());
        header
    }

    /// RIFF chunk `ty` holding `data`, padded to an even length.
    fn riff_chunk(ty: &[u8; 4], len: u32, data: &[u8]) -> Vec<u8> {
        let mut out = [ty.as_slice(), &len.to_le_bytes(), data].concat();
        if data.len() % 2 == 1 {
            out.push(0);
        }
        out
    }

    fn webp_of(chunks: &[Vec<u8>]) -> Vec<u8> {
        let body = chunks.concat();
        let size = u32::try_from(body.len() + 4).unwrap();
        [b"RIFF".as_slice(), &size.to_le_bytes(), b"WEBP", &body].concat()
    }

    /// A WebP's EXIF chunk is found past an odd-length chunk and its padding byte, and a chunk whose
    /// length runs past the end of the file (up to `u32::MAX`, more than a 32-bit `usize` can add to
    /// an offset) gives no resolution.
    #[test]
    fn a_webp_reads_its_exif_and_rejects_a_chunk_past_the_end() {
        // Little-endian TIFF: two IFD0 entries, XResolution 300/1 at offset 38 and ResolutionUnit inch.
        let mut tiff = b"II*\0".to_vec();
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
        for (tag, ty, value) in [(282u16, 5u16, 38u32), (296, 3, 2)] {
            tiff.extend_from_slice(&tag.to_le_bytes());
            tiff.extend_from_slice(&ty.to_le_bytes());
            tiff.extend_from_slice(&1u32.to_le_bytes());
            tiff.extend_from_slice(&value.to_le_bytes());
        }
        tiff.extend_from_slice(&0u32.to_le_bytes());
        tiff.extend_from_slice(&300u32.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        let exif = [b"Exif\0\0".as_slice(), &tiff].concat();
        let exif_len = u32::try_from(exif.len()).unwrap();
        let ok = webp_of(&[riff_chunk(b"VP8X", 3, &[0, 0, 0]), riff_chunk(b"EXIF", exif_len, &exif)]);
        assert_eq!(resolution(&ok), Some((300.0, 300.0)));

        for len in [u32::MAX, u32::MAX - 7, 1_000] {
            let bad = webp_of(&[riff_chunk(b"VP8X", len, &[0; 10])]);
            assert_eq!(resolution(&bad), None, "chunk length {len}");
        }
    }
}
