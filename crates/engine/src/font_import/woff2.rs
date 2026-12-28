//! WOFF2 input for `document.importFontOutlines`. Before decoding, this module checks each table's
//! transform version and the table sizes the table directory declares. craft-font-store's bounded
//! decoder then checks the decompressed table data and the most bytes the rebuilt font can take
//! against the size limit before it rebuilds the font.

use craft_font_store::Woff2BoundedDecodeError;

const TOO_LARGE: &str = "Choose a WOFF2 font that expands to at most 32 MiB.";
const HEADER: usize = 48;

/// Decode WOFF2 `bytes` into a TrueType or CFF font of at most `max_bytes`. A font collection is
/// rejected before it is decoded, and a font that holds a table twice after it is decoded.
pub(super) fn decode(bytes: &[u8], max_bytes: usize) -> Result<Vec<u8>, String> {
    if bytes.get(4..8) == Some(&b"ttcf"[..]) {
        return Err(super::STANDALONE.into());
    }
    check_directory(bytes, max_bytes as u64)?;
    let font = craft_font_store::decode_woff2_bounded(bytes, max_bytes).map_err(|error| match error {
        Woff2BoundedDecodeError::TooLarge => TOO_LARGE.into(),
        error => error.to_string(),
    })?;
    if !tags_are_distinct(&font) {
        return Err(invalid());
    }
    Ok(font)
}

/// Whether every record in the font's table directory names a different table.
fn tags_are_distinct(font: &[u8]) -> bool {
    let Some(count) = font.get(4..6).map(|count| usize::from(u16::from_be_bytes([count[0], count[1]]))) else {
        return false;
    };
    let mut tags = std::collections::HashSet::with_capacity(count);
    (0..count).all(|index| font.get(12 + 16 * index..16 + 16 * index).is_some_and(|tag| tags.insert(tag)))
}

fn invalid() -> String {
    craft_font_store::Woff2DecodeError.to_string()
}

/// Checks the table directory of a WOFF2 file that is not a collection. glyf and loca use
/// transform version 0 for the transform and 3 for none, hmtx defines version 1, and every other
/// table only version 0; any other version is rejected
/// (<https://www.w3.org/TR/WOFF2/#table_dir_format>). Fails with the size message when the table
/// sizes the directory declares, with the font's own table directory, pass `max`.
fn check_directory(bytes: &[u8], max: u64) -> Result<(), String> {
    let count = bytes.get(12..14).map(|count| usize::from(u16::from_be_bytes([count[0], count[1]]))).ok_or_else(invalid)?;
    let mut at = HEADER;
    let mut declared = 12 + 16 * count as u64;
    for _ in 0..count {
        let flags = *bytes.get(at).ok_or_else(invalid)?;
        at += 1;
        // Flag values 3, 10 and 11 name hmtx, glyf and loca; 63 means the tag follows.
        let tag = match flags & 63 {
            63 => {
                let tag = bytes.get(at..at + 4).ok_or_else(invalid)?;
                at += 4;
                [tag[0], tag[1], tag[2], tag[3]]
            }
            3 => *b"hmtx",
            10 => *b"glyf",
            11 => *b"loca",
            _ => [0; 4],
        };
        let transformed = match (&tag, flags >> 6) {
            (b"glyf" | b"loca", 0) | (b"hmtx", 1) => true,
            (b"glyf" | b"loca", 3) => false,
            (b"glyf" | b"loca", _) => return Err(invalid()),
            (_, 0) => false,
            _ => return Err(invalid()),
        };
        let original = base128(bytes, &mut at).ok_or_else(invalid)?;
        if transformed {
            base128(bytes, &mut at).ok_or_else(invalid)?;
        }
        declared = declared.saturating_add(u64::from(original).next_multiple_of(4));
    }
    if declared > max { Err(TOO_LARGE.into()) } else { Ok(()) }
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
    fn the_size_limit_covers_the_decoded_font() -> Result<(), String> {
        let ttf = export(&letters(), "Web Font", "", "ttf")?;
        let woff2 = write::woff2(&ttf)?;
        for tag in [b"glyf", b"loca", b"hmtx"] {
            assert!(write::transforms(&woff2, tag), "{}", String::from_utf8_lossy(tag));
        }
        let font = decode(&woff2, super::super::MAX_FONT_IMPORT_BYTES)?;
        assert_eq!(decode(&woff2, font.len() - 1), Err(TOO_LARGE.into()));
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
        // The glyf entry's transformed length passes the limit while the table data stays the
        // same, so the size check fails before the data is decompressed. Under a larger limit the
        // decompressed data does not match the declared length and the file is reported damaged.
        let (changed, length) = with_largest_glyf_length(&woff2)?;
        assert_eq!(decode(&changed, length as usize - 1), Err(TOO_LARGE.into()));
        assert_eq!(decode(&changed, super::super::MAX_FONT_IMPORT_BYTES), Err(invalid()));
        Ok(())
    }

    /// `woff2` with its glyf entry's transformed length replaced by the largest value that takes
    /// the same number of bytes, so the rest of the file keeps its offsets, and that value.
    fn with_largest_glyf_length(woff2: &[u8]) -> Result<(Vec<u8>, u32), String> {
        let mut at = woff2.windows(4).position(|window| window == b"glyf").ok_or("glyf entry")? + 4;
        base128(woff2, &mut at).ok_or("glyf length")?;
        let start = at;
        let stored = base128(woff2, &mut at).ok_or("glyf length")?;
        let width = at - start;
        let value = u32::try_from((1_u64 << (7 * width)) - 1).map_err(|_| "glyf length width")?;
        assert!(value > stored, "{value} <= {stored}");
        let mut changed = woff2.to_vec();
        changed[start..at].fill(0xff);
        changed[at - 1] = 0x7f;
        Ok((changed, value))
    }

    #[test]
    fn a_repeated_table_is_rejected() -> Result<(), String> {
        let ttf = export(&letters(), "Web Font", "", "ttf")?;
        let woff2 = write::woff2(&ttf)?;
        assert!(decode(&woff2, usize::MAX).is_ok());
        let mut repeated = woff2.clone();
        let name = repeated[48..].windows(4).position(|window| window == b"name").ok_or("name entry")? + 48;
        repeated[name..name + 4].copy_from_slice(b"cmap");
        assert_eq!(decode(&repeated, usize::MAX), Err(invalid()));
        Ok(())
    }

    /// A WOFF2 header and table directory with one entry: `flags`, an optional literal tag and
    /// the entry's lengths, each written as a one-byte UIntBase128 value or as given.
    fn directory(flags: u8, tag: Option<&[u8; 4]>, lengths: &[&[u8]]) -> Vec<u8> {
        let mut file = vec![0; HEADER];
        file[..4].copy_from_slice(b"wOF2");
        file[4..8].copy_from_slice(&[0, 1, 0, 0]);
        file[12..14].copy_from_slice(&1_u16.to_be_bytes());
        file.push(flags);
        file.extend_from_slice(tag.map_or(&[][..], |tag| &tag[..]));
        for length in lengths {
            file.extend_from_slice(length);
        }
        file
    }

    #[test]
    fn undefined_transform_versions_are_rejected() {
        // Flag values 10, 11, 3 and 5 name glyf, loca, hmtx and name. A stored glyf or loca table
        // (version 3) and an untransformed hmtx or name table (version 0) have one length; a
        // transformed table has two.
        for (index, tag) in [(10, b"glyf"), (11, b"loca"), (3, b"hmtx"), (5, b"name")] {
            for version in 0..4_u8 {
                let ok = match (tag, version) {
                    (b"glyf" | b"loca", 0) | (b"hmtx", 1) => Some(true),
                    (b"glyf" | b"loca", 3) | (b"hmtx" | b"name", 0) => Some(false),
                    _ => None,
                };
                // Each undefined version is checked with one length and with two, so the result
                // does not depend on how the entry's lengths are read.
                let counts: &[usize] = match ok {
                    Some(true) => &[2],
                    Some(false) => &[1],
                    None => &[1, 2],
                };
                for &count in counts {
                    let lengths = [&[8_u8][..], &[4][..]][..count].to_vec();
                    for literal in [false, true] {
                        let file =
                            if literal { directory(version << 6 | 63, Some(tag), &lengths) } else { directory(version << 6 | index, None, &lengths) };
                        let expected = if ok.is_some() { Ok(()) } else { Err(invalid()) };
                        assert_eq!(check_directory(&file, u64::MAX), expected, "{} {version} {literal}", String::from_utf8_lossy(tag));
                    }
                }
            }
        }
    }

    #[test]
    fn declared_table_sizes_pass_the_limit_before_decoding() {
        // A stored glyf table that declares 16 MiB (UIntBase128 0x88 0x80 0x80 0x00).
        let file = directory(3 << 6 | 10, None, &[&[0x88, 0x80, 0x80, 0x00]]);
        let size = 12 + 16 + 0x0100_0000;
        assert_eq!(check_directory(&file, size), Ok(()));
        assert_eq!(check_directory(&file, size - 1), Err(TOO_LARGE.into()));
        assert_eq!(decode(&file, size as usize - 1), Err(TOO_LARGE.into()));
        let mut leading_zero = file.clone();
        leading_zero[HEADER + 1] = 0x80;
        assert_eq!(check_directory(&leading_zero, u64::MAX), Err(invalid()));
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
        Ok(())
    }
}
