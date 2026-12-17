//! WOFF2 input for `document.importFontOutlines`. craft-font-store decodes the container. Before
//! it runs, this module limits the decompressed table data, the table sizes the directory
//! declares, and the most bytes the transformed `glyf`, `loca` and `hmtx` tables can rebuild to.
//! The header's totalSfntSize is not used: the format treats it as advisory
//! (<https://www.w3.org/TR/WOFF2/#woff20Header>).

use std::io::Read;

const TOO_LARGE: &str = "Choose a WOFF2 font that expands to at most 32 MiB.";
const HEADER: usize = 48;
const GLYF_HEADER: usize = 36;

/// The tags of flag values 0 to 62 in a table directory entry
/// (<https://www.w3.org/TR/WOFF2/#table_dir_format>).
const KNOWN_TAGS: [[u8; 4]; 63] = [
    *b"cmap", *b"head", *b"hhea", *b"hmtx", *b"maxp", *b"name", *b"OS/2", *b"post", *b"cvt ", *b"fpgm", *b"glyf", *b"loca", *b"prep", *b"CFF ",
    *b"VORG", *b"EBDT", *b"EBLC", *b"gasp", *b"hdmx", *b"kern", *b"LTSH", *b"PCLT", *b"VDMX", *b"vhea", *b"vmtx", *b"BASE", *b"GDEF", *b"GPOS",
    *b"GSUB", *b"EBSC", *b"JSTF", *b"MATH", *b"CBDT", *b"CBLC", *b"COLR", *b"CPAL", *b"SVG ", *b"sbix", *b"acnt", *b"avar", *b"bdat", *b"bloc",
    *b"bsln", *b"cvar", *b"fdsc", *b"feat", *b"fmtx", *b"fvar", *b"gvar", *b"hsty", *b"just", *b"lcar", *b"mort", *b"morx", *b"opbd", *b"prop",
    *b"trak", *b"Zapf", *b"Silf", *b"Glat", *b"Gloc", *b"Feat", *b"Sill",
];

/// Decode WOFF2 `bytes` into a TrueType or CFF font of at most `max_bytes`.
pub(super) fn decode(bytes: &[u8], max_bytes: usize) -> Result<Vec<u8>, String> {
    let max = max_bytes as u64;
    let (size, rebuilt_loca) = bound(bytes, max)?;
    if size > max {
        return Err(TOO_LARGE.into());
    }
    let font = craft_font_store::decode_woff2(bytes).map_err(|error| error.to_string())?;
    if font.len() > max_bytes {
        return Err(TOO_LARGE.into());
    }
    if rebuilt_loca && !loca_ends_at_glyf_end(&font) {
        return Err(invalid());
    }
    Ok(font)
}

/// Whether the rebuilt `loca` table's last offset is the end of the `glyf` table. The decoder pads
/// each rebuilt glyph to four bytes, so in a font with short offsets (half the byte offset in 16
/// bits) a `glyf` table that grows past 131,070 bytes wraps its offsets and fails this check.
fn loca_ends_at_glyf_end(font: &[u8]) -> bool {
    let u16_at = |at: usize| font.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
    let u32_at = |at: usize| font.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let table = |tag: &[u8; 4]| {
        (0..usize::from(u16_at(4)?)).map(|index| 12 + 16 * index).find(|row| font.get(*row..row + 4) == Some(tag)).and_then(|row| {
            let (offset, length) = (u32_at(row + 8)?, u32_at(row + 12)?);
            font.get(offset..offset.checked_add(length)?)
        })
    };
    let (Some(head), Some(loca), Some(glyf)) = (table(b"head"), table(b"loca"), table(b"glyf")) else {
        return false;
    };
    let Some(long) = head.get(50..52).map(|format| format != [0, 0]) else {
        return false;
    };
    let width = if long { 4 } else { 2 };
    let offsets: Vec<usize> = loca
        .chunks_exact(width)
        .map(|offset| {
            if long {
                u32::from_be_bytes([offset[0], offset[1], offset[2], offset[3]]) as usize
            } else {
                2 * usize::from(u16::from_be_bytes([offset[0], offset[1]]))
            }
        })
        .collect();
    offsets.is_sorted() && offsets.last() == Some(&glyf.len())
}

fn invalid() -> String {
    craft_font_store::Woff2DecodeError.to_string()
}

struct Table {
    tag: [u8; 4],
    transformed: bool,
    original: u64,
    stored: u64,
}

/// The most bytes the decoded font can hold, from the table directory and the transformed `glyf`
/// table's header, and whether the decoder rebuilds the `loca` table. Fails with the size message
/// as soon as a declared size passes `max`.
fn bound(bytes: &[u8], max: u64) -> Result<(u64, bool), String> {
    let header = bytes.get(..HEADER).ok_or_else(invalid)?;
    if !header.starts_with(b"wOF2") {
        return Err(invalid());
    }
    if &header[4..8] == b"ttcf" {
        return Err(super::STANDALONE.into());
    }
    let count = usize::from(u16::from_be_bytes([header[12], header[13]]));
    let compressed = u32::from_be_bytes([header[20], header[21], header[22], header[23]]) as usize;
    if count == 0 {
        return Err(invalid());
    }
    let mut at = HEADER;
    let mut tables = Vec::with_capacity(count);
    let mut tags = std::collections::HashSet::with_capacity(count);
    for _ in 0..count {
        let flags = *bytes.get(at).ok_or_else(invalid)?;
        at += 1;
        let tag = match usize::from(flags & 63) {
            63 => {
                let tag = bytes.get(at..at + 4).ok_or_else(invalid)?;
                at += 4;
                [tag[0], tag[1], tag[2], tag[3]]
            }
            known => KNOWN_TAGS[known],
        };
        // A font holds each table once, so a repeated tag is damage.
        if !tags.insert(tag) {
            return Err(invalid());
        }
        // glyf and loca use version 0 for the transform and 3 for none, hmtx defines version 1,
        // and every other table only version 0. A file with any other version is rejected
        // (<https://www.w3.org/TR/WOFF2/#table_dir_format>).
        let transformed = match (&tag, flags >> 6) {
            (b"glyf" | b"loca", 0) | (b"hmtx", 1) => true,
            (b"glyf" | b"loca", 3) => false,
            (b"glyf" | b"loca", _) => return Err(invalid()),
            (_, 0) => false,
            _ => return Err(invalid()),
        };
        let original = u64::from(base128(bytes, &mut at).ok_or_else(invalid)?);
        let stored = if transformed { u64::from(base128(bytes, &mut at).ok_or_else(invalid)?) } else { original };
        tables.push(Table { tag, transformed, original, stored });
    }
    let directory = 12 + 16 * count as u64;
    let declared = tables.iter().fold(directory, |sum, table| sum.saturating_add(table.original.next_multiple_of(4)));
    let stream = tables.iter().fold(0_u64, |sum, table| sum.saturating_add(table.stored));
    if declared > max || stream > max {
        return Err(TOO_LARGE.into());
    }
    let compressed = bytes.get(at..at.checked_add(compressed).ok_or_else(invalid)?).ok_or_else(invalid)?;
    let mut offset = 0;
    let mut glyf = None;
    for table in &tables {
        if &table.tag == b"glyf" && table.transformed {
            glyf = Some(glyf_header(compressed, offset, table.stored)?);
            break;
        }
        offset += table.stored;
    }
    let glyphs = || glyf.map(|(glyphs, _)| u64::from(glyphs)).ok_or_else(invalid);
    let mut total = directory;
    for table in &tables {
        let rebuilt = match (&table.tag, table.transformed) {
            (_, false) => table.stored,
            (b"glyf", true) => glyf.map_or(0, |(_, size)| size),
            (b"loca", true) => 4 * (glyphs()? + 1),
            // The decoder rebuilds left side bearings from a transformed glyf table only, so a
            // transformed hmtx table beside a stored glyf table is not decoded.
            (b"hmtx", true) => 4 * glyphs()?,
            _ => return Err(invalid()),
        };
        total = total.saturating_add(rebuilt.saturating_add(3) & !3);
    }
    Ok((total, glyf.is_some()))
}

/// The glyph count of a transformed `glyf` table that starts `offset` bytes into the decompressed
/// table data, and the most bytes its glyphs rebuild to. A rebuilt glyph has a 12-byte header
/// (contour count, bounds and instruction length) and up to 3 bytes of padding. Each contour
/// takes at least 1 byte of the point-count stream and adds a 2-byte end point. Each point takes a
/// byte of the flag stream and rebuilds to at most a flag and two 2-byte coordinates. Component
/// records and instructions are copied.
fn glyf_header(compressed: &[u8], offset: u64, stored: u64) -> Result<(u16, u64), String> {
    let mut data = brotli::Decompressor::new(compressed, 4096);
    std::io::copy(&mut (&mut data).take(offset), &mut std::io::sink()).map_err(|_| invalid())?;
    let mut header = [0; GLYF_HEADER];
    data.read_exact(&mut header).map_err(|_| invalid())?;
    let glyphs = u16::from_be_bytes([header[4], header[5]]);
    let streams: Vec<u64> = header[8..].as_chunks::<4>().0.iter().map(|size| u64::from(u32::from_be_bytes(*size))).collect();
    if streams.iter().sum::<u64>() + GLYF_HEADER as u64 > stored {
        return Err(invalid());
    }
    let [_, points, flags, _, components, _, instructions] = streams[..] else {
        return Err(invalid());
    };
    Ok((glyphs, 15 * u64::from(glyphs) + 2 * points + 5 * flags + components + instructions))
}

/// A UIntBase128 value (<https://www.w3.org/TR/WOFF2/#DataTypes>).
fn base128(bytes: &[u8], at: &mut usize) -> Option<u32> {
    let mut value = 0_u32;
    for index in 0..5 {
        let byte = *bytes.get(*at)?;
        *at += 1;
        if (index == 0 && byte == 0x80) || value >> 25 != 0 {
            return None;
        }
        value = value << 7 | u32::from(byte & 127);
        if byte & 128 == 0 {
            return Some(value);
        }
    }
    None
}

/// Test helpers that write a TrueType font as WOFF2 with transformed `glyf`, `loca` and `hmtx`
/// tables (<https://www.w3.org/TR/WOFF2/#glyf_table_format>), or a CFF font with every table
/// stored as it is.
#[cfg(test)]
pub(super) mod write {
    fn u16_at(data: &[u8], at: usize) -> Result<u16, String> {
        data.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]])).ok_or_else(|| "Truncated font".into())
    }

    fn u32_at(data: &[u8], at: usize) -> Result<u32, String> {
        data.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]])).ok_or_else(|| "Truncated font".into())
    }

    fn uint255(out: &mut Vec<u8>, value: u16) {
        if value < 253 {
            out.push(value as u8);
        } else {
            out.push(253);
            out.extend_from_slice(&value.to_be_bytes());
        }
    }

    fn base128(out: &mut Vec<u8>, value: u32) {
        for shift in [28, 21, 14, 7, 0] {
            if shift == 0 || value >> shift != 0 {
                out.push(((value >> shift) & 127) as u8 | if shift == 0 { 0 } else { 128 });
            }
        }
    }

    /// One simple glyph's contour end points, instructions and points (x, y, on curve).
    type Simple = (Vec<u16>, Vec<u8>, Vec<(i32, i32, bool)>);

    fn simple(glyph: &[u8]) -> Result<Simple, String> {
        let contours = usize::from(u16_at(glyph, 0)?);
        if contours >= 0x8000 {
            return Err("The test writer reads simple glyphs only".into());
        }
        let ends = (0..contours).map(|index| u16_at(glyph, 10 + 2 * index)).collect::<Result<Vec<_>, _>>()?;
        let count = ends.last().map_or(0, |end| usize::from(*end) + 1);
        let mut at = 10 + 2 * contours;
        let length = usize::from(u16_at(glyph, at)?);
        let instructions = glyph.get(at + 2..at + 2 + length).ok_or("Truncated instructions")?.to_vec();
        at += 2 + length;
        let mut flags = Vec::with_capacity(count);
        while flags.len() < count {
            let flag = *glyph.get(at).ok_or("Truncated flags")?;
            at += 1;
            flags.push(flag);
            if flag & 8 != 0 {
                let repeat = *glyph.get(at).ok_or("Truncated flags")?;
                at += 1;
                flags.extend(std::iter::repeat_n(flag, usize::from(repeat)));
            }
        }
        let mut read = |short: u8, same: u8| -> Result<Vec<i32>, String> {
            let mut value = 0;
            let mut values = Vec::with_capacity(count);
            for flag in &flags[..count] {
                if flag & short != 0 {
                    let delta = i32::from(*glyph.get(at).ok_or("Truncated coordinates")?);
                    at += 1;
                    value += if flag & same != 0 { delta } else { -delta };
                } else if flag & same == 0 {
                    value += i32::from(u16_at(glyph, at)? as i16);
                    at += 2;
                }
                values.push(value);
            }
            Ok(values)
        };
        let xs = read(2, 16)?;
        let ys = read(4, 32)?;
        let points = (0..count).map(|index| (xs[index], ys[index], flags[index] & 1 != 0)).collect();
        Ok((ends, instructions, points))
    }

    /// The transformed `glyf` table, the glyph count and each glyph's x minimum.
    fn glyf(glyf: &[u8], loca: &[u8], long: bool, glyphs: u16) -> Result<(Vec<u8>, Vec<i16>), String> {
        let offset = |index: usize| -> Result<usize, String> {
            Ok(if long { u32_at(loca, 4 * index)? as usize } else { 2 * usize::from(u16_at(loca, 2 * index)?) })
        };
        let mut streams: [Vec<u8>; 7] = Default::default();
        let mut x_mins = Vec::new();
        let bitmap = usize::from(glyphs).div_ceil(32) * 4;
        streams[5].resize(bitmap, 0);
        for index in 0..usize::from(glyphs) {
            let glyph = glyf.get(offset(index)?..offset(index + 1)?).ok_or("Truncated glyf")?;
            if glyph.is_empty() {
                streams[0].extend_from_slice(&0_u16.to_be_bytes());
                x_mins.push(0);
                continue;
            }
            let (ends, instructions, points) = simple(glyph)?;
            streams[0].extend_from_slice(&u16_at(glyph, 0)?.to_be_bytes());
            let mut previous = -1;
            for end in ends {
                uint255(&mut streams[1], (i32::from(end) - previous) as u16);
                previous = i32::from(end);
            }
            let (mut x, mut y) = (0, 0);
            for (px, py, on_curve) in &points {
                let (dx, dy) = (px - x, py - y);
                (x, y) = (*px, *py);
                streams[2].push(124 | u8::from(dx >= 0) | u8::from(dy >= 0) << 1 | if *on_curve { 0 } else { 128 });
                streams[3].extend_from_slice(&(dx.unsigned_abs() as u16).to_be_bytes());
                streams[3].extend_from_slice(&(dy.unsigned_abs() as u16).to_be_bytes());
            }
            uint255(&mut streams[3], instructions.len() as u16);
            streams[6].extend_from_slice(&instructions);
            x_mins.push(points.iter().map(|point| point.0).min().unwrap_or(0) as i16);
        }
        let mut out = vec![0, 0, 0, 0];
        out.extend_from_slice(&glyphs.to_be_bytes());
        out.extend_from_slice(&u16::from(long).to_be_bytes());
        for stream in &streams {
            out.extend_from_slice(&(stream.len() as u32).to_be_bytes());
        }
        for stream in &streams {
            out.extend_from_slice(stream);
        }
        Ok((out, x_mins))
    }

    /// The transformed `hmtx` table when every left side bearing equals its glyph's x minimum.
    fn hmtx(hmtx: &[u8], metrics: usize, x_mins: &[i16]) -> Result<Option<Vec<u8>>, String> {
        let mut out = vec![3];
        for (index, x_min) in x_mins.iter().enumerate() {
            let bearing = if index < metrics {
                out.extend_from_slice(&u16_at(hmtx, 4 * index)?.to_be_bytes());
                u16_at(hmtx, 4 * index + 2)?
            } else {
                u16_at(hmtx, 4 * metrics + 2 * (index - metrics))?
            };
            if bearing as i16 != *x_min {
                return Ok(None);
            }
        }
        Ok(Some(out))
    }

    /// Write `font` (a TrueType or CFF font) as WOFF2.
    pub(crate) fn woff2(font: &[u8]) -> Result<Vec<u8>, String> {
        let count = usize::from(u16_at(font, 4)?);
        let mut records = Vec::with_capacity(count);
        for index in 0..count {
            let row = 12 + 16 * index;
            let tag: [u8; 4] = font.get(row..row + 4).ok_or("Truncated directory")?.try_into().map_err(|_| "Bad tag")?;
            let (offset, length) = (u32_at(font, row + 8)? as usize, u32_at(font, row + 12)? as usize);
            records.push((tag, font.get(offset..offset + length).ok_or("Truncated table")?));
        }
        let table = |tag: &[u8; 4]| records.iter().find(|record| &record.0 == tag).map(|record| record.1);
        // Each entry: tag, original length, stored data, whether the table is transformed.
        let mut entries: Vec<([u8; 4], u32, Vec<u8>, bool)> = Vec::new();
        let mut transformed_hmtx = None;
        if let (Some(glyf_table), Some(loca), Some(head), Some(maxp), Some(hhea), Some(hmtx_table)) =
            (table(b"glyf"), table(b"loca"), table(b"head"), table(b"maxp"), table(b"hhea"), table(b"hmtx"))
        {
            let long = u16_at(head, 50)? != 0;
            let glyphs = u16_at(maxp, 4)?;
            let (transformed, x_mins) = glyf(glyf_table, loca, long, glyphs)?;
            entries.push((*b"glyf", glyf_table.len() as u32, transformed, true));
            entries.push((*b"loca", loca.len() as u32, Vec::new(), true));
            transformed_hmtx = hmtx(hmtx_table, usize::from(u16_at(hhea, 34)?), &x_mins)?.map(|data| (hmtx_table.len() as u32, data));
        }
        for (tag, data) in &records {
            if entries.iter().any(|entry| &entry.0 == tag) {
                continue;
            }
            match (&transformed_hmtx, tag) {
                (Some((original, data)), b"hmtx") => entries.push((*tag, *original, data.clone(), true)),
                _ => entries.push((*tag, data.len() as u32, data.to_vec(), false)),
            }
        }
        let mut out = vec![0; 48];
        out[..4].copy_from_slice(b"wOF2");
        out[4..8].copy_from_slice(&font[..4]);
        out[12..14].copy_from_slice(&(count as u16).to_be_bytes());
        out[16..20].copy_from_slice(&(font.len() as u32).to_be_bytes());
        out[24..26].copy_from_slice(&1_u16.to_be_bytes());
        let mut stream = Vec::new();
        for (tag, original, data, transformed) in &entries {
            let version = match (tag, transformed) {
                (b"glyf" | b"loca", true) => 0,
                (b"glyf" | b"loca", false) => 3 << 6,
                (_, true) => 1 << 6,
                (_, false) => 0,
            };
            out.push(version | 63);
            out.extend_from_slice(tag);
            base128(&mut out, *original);
            if *transformed {
                base128(&mut out, data.len() as u32);
            }
            stream.extend_from_slice(data);
        }
        let start = out.len();
        let params = brotli::enc::BrotliEncoderParams { quality: 5, ..Default::default() };
        brotli::BrotliCompress(&mut stream.as_slice(), &mut out, &params).map_err(|error| error.to_string())?;
        let compressed = (out.len() - start) as u32;
        out[20..24].copy_from_slice(&compressed.to_be_bytes());
        out.resize(out.len().next_multiple_of(4), 0);
        let length = out.len() as u32;
        out[8..12].copy_from_slice(&length.to_be_bytes());
        Ok(out)
    }

    /// Whether `woff2` (written by [`woff2`]) transforms the named table.
    pub(crate) fn transforms(woff2: &[u8], tag: &[u8; 4]) -> bool {
        let count = usize::from(u16::from_be_bytes([woff2[12], woff2[13]]));
        let mut at = 48;
        for _ in 0..count {
            let flags = woff2[at];
            let entry_tag = &woff2[at + 1..at + 5];
            at += 5;
            let mut fields = 1;
            let transformed = if matches!(entry_tag, b"glyf" | b"loca") { flags >> 6 == 0 } else { flags >> 6 != 0 };
            if transformed {
                fields += 1;
            }
            for _ in 0..fields {
                while woff2[at] & 128 != 0 {
                    at += 1;
                }
                at += 1;
            }
            if entry_tag == tag {
                return transformed;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font_export::{Letters, export};
    use craft_geom::{Rect, Shape};

    fn letters() -> Letters {
        let mut ring = Rect::new(30., -100., 320., 600.).to_path(0.1);
        ring.extend(Rect::new(90., 0., 260., 500.).to_path(0.1).reverse_subpaths());
        let mut curve = craft_geom::BezPath::new();
        curve.move_to((40., 0.));
        curve.quad_to((200., 700.), (360., 0.));
        curve.close_path();
        Letters::from([('A', (ring, 530)), ('B', (curve, 600))])
    }

    #[test]
    fn the_bound_covers_the_decoded_font() -> Result<(), String> {
        let ttf = export(&letters(), "Web Font", "", "ttf")?;
        let woff2 = write::woff2(&ttf)?;
        for tag in [b"glyf", b"loca", b"hmtx"] {
            assert!(write::transforms(&woff2, tag), "{}", String::from_utf8_lossy(tag));
        }
        let (limit, rebuilt_loca) = bound(&woff2, u64::MAX)?;
        assert!(rebuilt_loca);
        let font = decode(&woff2, limit as usize)?;
        assert!(loca_ends_at_glyf_end(&font));
        assert!(font.len() as u64 <= limit, "{} > {limit}", font.len());
        assert_eq!(decode(&woff2, limit as usize - 1), Err(TOO_LARGE.into()));
        Ok(())
    }

    #[test]
    fn declared_table_sizes_and_the_decompressed_data_are_limited() -> Result<(), String> {
        let otf = export(&letters(), "Web Font", "", "otf")?;
        let woff2 = write::woff2(&otf)?;
        let font = decode(&woff2, otf.len())?;
        assert_eq!(font.len(), otf.len());
        // A CFF font rebuilds to its declared tables, so one byte less is too large.
        assert_eq!(decode(&woff2, otf.len() - 1), Err(TOO_LARGE.into()));

        let ttf = export(&letters(), "Web Font", "", "ttf")?;
        let woff2 = write::woff2(&ttf)?;
        let limit = 0x0100_0000;
        assert!(bound(&woff2, limit)?.0 <= limit);
        // The glyf entry's original length (field 0) or transformed length (field 1) passes the
        // limit while the table data stays the same.
        for field in [0, 1] {
            let changed = with_glyf_length(&woff2, field, 0x0100_0000)?;
            assert_eq!(bound(&changed, limit), Err(TOO_LARGE.into()), "{field}");
        }
        Ok(())
    }

    /// `woff2` with a length field of its glyf entry replaced by `value`.
    fn with_glyf_length(woff2: &[u8], field: usize, value: u32) -> Result<Vec<u8>, String> {
        let mut at = woff2.windows(4).position(|window| window == b"glyf").ok_or("glyf entry")? + 4;
        for _ in 0..field {
            base128(woff2, &mut at).ok_or("glyf length")?;
        }
        let start = at;
        base128(woff2, &mut at).ok_or("glyf length")?;
        let mut encoded = Vec::new();
        for shift in [28, 21, 14, 7, 0] {
            if shift == 0 || value >> shift != 0 {
                encoded.push(((value >> shift) & 127) as u8 | if shift == 0 { 0 } else { 128 });
            }
        }
        let mut changed = woff2.to_vec();
        changed.splice(start..at, encoded);
        Ok(changed)
    }

    #[test]
    fn a_repeated_table_is_rejected() -> Result<(), String> {
        let ttf = export(&letters(), "Web Font", "", "ttf")?;
        let woff2 = write::woff2(&ttf)?;
        assert!(bound(&woff2, u64::MAX).is_ok());
        let mut repeated = woff2.clone();
        let name = repeated[48..].windows(4).position(|window| window == b"name").ok_or("name entry")? + 48;
        repeated[name..name + 4].copy_from_slice(b"cmap");
        assert_eq!(bound(&repeated, u64::MAX), Err(invalid()));
        assert_eq!(decode(&repeated, usize::MAX), Err(invalid()));
        Ok(())
    }

    #[test]
    fn undefined_transform_versions_are_rejected() -> Result<(), String> {
        let ttf = export(&letters(), "Web Font", "", "ttf")?;
        let woff2 = write::woff2(&ttf)?;
        let entry = |tag: &[u8; 4]| woff2[48..].windows(4).position(|window| window == tag).map(|at| at + 47).ok_or("entry");
        // Versions 1 and 2 are undefined for glyf and loca, 2 and 3 for hmtx, and 1 to 3 for name.
        for (tag, versions) in [(b"glyf", [1, 2, 2]), (b"loca", [1, 2, 2]), (b"hmtx", [2, 3, 3]), (b"name", [1, 2, 3])] {
            for version in versions {
                let mut changed = woff2.clone();
                let flags = entry(tag)?;
                changed[flags] = version << 6 | 63;
                assert_eq!(bound(&changed, u64::MAX), Err(invalid()), "{} {version}", String::from_utf8_lossy(tag));
            }
        }
        Ok(())
    }

    /// A font file holding `tables` in order, without checksums.
    fn sfnt(tables: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut font = vec![0, 1, 0, 0];
        font.extend_from_slice(&(tables.len() as u16).to_be_bytes());
        font.extend_from_slice(&[0; 6]);
        let mut offset = 12 + 16 * tables.len();
        for (tag, data) in tables {
            font.extend_from_slice(*tag);
            font.extend_from_slice(&[0; 4]);
            font.extend_from_slice(&(offset as u32).to_be_bytes());
            font.extend_from_slice(&(data.len() as u32).to_be_bytes());
            offset += data.len();
        }
        for (_, data) in tables {
            font.extend_from_slice(data);
        }
        font
    }

    #[test]
    fn short_loca_offsets_that_wrap_are_rejected() {
        let head = |long: bool| {
            let mut head = vec![0; 54];
            head[51] = u8::from(long);
            head
        };
        let short = |offsets: &[u16]| offsets.iter().flat_map(|offset| offset.to_be_bytes()).collect::<Vec<u8>>();
        let long = |offsets: &[u32]| offsets.iter().flat_map(|offset| offset.to_be_bytes()).collect::<Vec<u8>>();
        let fits = sfnt(&[(b"glyf", vec![0; 8]), (b"head", head(false)), (b"loca", short(&[0, 2, 4]))]);
        assert!(loca_ends_at_glyf_end(&fits));
        // A first glyph of 131,072 bytes stores its end as 65,536, which wraps to 0 in 16 bits.
        let wrapped = sfnt(&[(b"glyf", vec![0; 131_076]), (b"head", head(false)), (b"loca", short(&[0, 0, 2]))]);
        assert!(!loca_ends_at_glyf_end(&wrapped));
        let long_offsets = sfnt(&[(b"glyf", vec![0; 131_076]), (b"head", head(true)), (b"loca", long(&[0, 131_072, 131_076]))]);
        assert!(loca_ends_at_glyf_end(&long_offsets));
        let descending = sfnt(&[(b"glyf", vec![0; 8]), (b"head", head(false)), (b"loca", short(&[0, 4, 2, 4]))]);
        assert!(!loca_ends_at_glyf_end(&descending));
    }

    #[test]
    fn the_advisory_sfnt_size_does_not_change_the_result() -> Result<(), String> {
        let ttf = export(&letters(), "Web Font", "", "ttf")?;
        let woff2 = write::woff2(&ttf)?;
        let expected = decode(&woff2, usize::MAX)?;
        for size in [1_u32, u32::MAX] {
            let mut changed = woff2.clone();
            changed[16..20].copy_from_slice(&size.to_be_bytes());
            assert_eq!(decode(&changed, usize::MAX)?, expected);
        }
        Ok(())
    }

    #[test]
    fn collections_and_damaged_files_are_rejected() -> Result<(), String> {
        let ttf = export(&letters(), "Web Font", "", "ttf")?;
        let woff2 = write::woff2(&ttf)?;
        let mut collection = woff2.clone();
        collection[4..8].copy_from_slice(b"ttcf");
        assert_eq!(decode(&collection, usize::MAX), Err(super::super::STANDALONE.into()));
        for end in [0, 20, 47, 60, woff2.len() - 4] {
            assert_eq!(decode(&woff2[..end], usize::MAX), Err(invalid()), "{end}");
        }
        let mut zero = vec![0x80];
        assert_eq!(base128(&zero, &mut 0), None);
        zero = vec![0x8f, 0xff, 0xff, 0xff, 0x7f];
        assert_eq!(base128(&zero, &mut 0), Some(u32::MAX));
        zero = vec![0x90, 0x80, 0x80, 0x80, 0x00];
        assert_eq!(base128(&zero, &mut 0), None);
        Ok(())
    }
}
