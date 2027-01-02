//! Writing small OpenType files: the tables the subsetter leaves out and the file around them.
//! Shared by the exported subsets ([`crate::embed`]) and, `#[path]`-included, by `build.rs` for the
//! face that draws the language names on the web, so it has no dependencies.

use std::borrow::Cow;

const HEAD: [u8; 4] = *b"head";

/// `os2`, a face's `OS/2` table, with its first and last character fitted to `map`'s (sorted).
pub(crate) fn os2_for(os2: &[u8], map: &[(u32, u16)]) -> Vec<u8> {
    let mut out = os2.to_vec();
    let bmp = |c: u32| u16::try_from(c).unwrap_or(u16::MAX).to_be_bytes();
    if let (Some(first), Some(last), Some(slot)) = (map.first(), map.last(), out.get_mut(64..68)) {
        slot[..2].copy_from_slice(&bmp(first.0));
        slot[2..].copy_from_slice(&bmp(last.0));
    }
    out
}

/// Runs of consecutive characters mapped to consecutive glyphs: (first char, last char, first
/// glyph).
fn runs(map: &[(u32, u16)]) -> Vec<(u32, u32, u16)> {
    let mut out: Vec<(u32, u32, u16)> = Vec::new();
    for &(c, g) in map {
        match out.last_mut() {
            Some((start, end, g0)) if c == *end + 1 && u32::from(g) == u32::from(*g0) + (c - *start) => *end = c,
            _ => out.push((c, c, g)),
        }
    }
    out
}

/// A `cmap` table mapping `map`'s characters (sorted, unique) to their glyphs: a format 4
/// subtable for the Basic Multilingual Plane and, when characters lie beyond it (or it would be
/// too long), a format 12 one for all of them. `variations` is a format 14 subtable of variation sequences
/// to add. `None` when there is neither a character to map nor such a subtable.
pub(crate) fn cmap(map: &[(u32, u16)], variations: Option<Vec<u8>>) -> Option<Vec<u8>> {
    if map.is_empty() && variations.is_none() {
        return None;
    }
    let all = runs(map);
    let last = all.last().map_or(0, |run| run.1);
    let mut bmp: Vec<(u32, u32, u16)> = runs(&map.iter().copied().filter(|(c, _)| *c < 0xffff).collect::<Vec<_>>());
    // The closing segment every format 4 subtable ends with.
    bmp.push((0xffff, 0xffff, 0));
    let f4_len = 16 + 8 * bmp.len();
    let f4 = f4_len <= usize::from(u16::MAX);
    let f12 = !f4 || last >= 0xffff;
    // Each with its platform and encoding, in the order of those.
    let mut subtables: Vec<([u16; 2], Vec<u8>)> = Vec::new();
    if let Some(variations) = variations {
        subtables.push(([0, 5], variations));
    }
    if f4 {
        let seg_x2 = u16::try_from(bmp.len() * 2).ok()?;
        let sel = bmp.len().ilog2() as u16;
        let range = 2u16.checked_pow(u32::from(sel))?.checked_mul(2)?;
        let mut s = Vec::with_capacity(f4_len);
        for v in [4, u16::try_from(f4_len).ok()?, 0, seg_x2, range, sel, seg_x2 - range] {
            s.extend(v.to_be_bytes());
        }
        let u = |c: u32| u16::try_from(c).unwrap_or(u16::MAX);
        s.extend(bmp.iter().flat_map(|(_, end, _)| u(*end).to_be_bytes()));
        s.extend(0u16.to_be_bytes());
        s.extend(bmp.iter().flat_map(|(start, _, _)| u(*start).to_be_bytes()));
        // The closing segment maps to glyph 0: 0xffff + 1.
        s.extend(bmp.iter().flat_map(|(start, end, g)| if *end == 0xffff { 1u16 } else { g.wrapping_sub(u(*start)) }.to_be_bytes()));
        s.extend(bmp.iter().flat_map(|_| 0u16.to_be_bytes()));
        subtables.push(([3, 1], s));
    }
    if f12 {
        let n = u32::try_from(all.len()).ok()?;
        let mut s = Vec::with_capacity(16 + 12 * all.len());
        s.extend(12u16.to_be_bytes());
        s.extend(0u16.to_be_bytes());
        for v in [16 + 12 * n, 0, n] {
            s.extend(v.to_be_bytes());
        }
        for (start, end, g) in &all {
            for v in [*start, *end, u32::from(*g)] {
                s.extend(v.to_be_bytes());
            }
        }
        subtables.push(([3, 10], s));
    }
    // Header and encoding records (Unicode platform: 5 = variation sequences; Windows platform:
    // 1 = BMP, 10 = full repertoire).
    let mut out = Vec::new();
    out.extend(0u16.to_be_bytes());
    out.extend(u16::try_from(subtables.len()).ok()?.to_be_bytes());
    let mut offset = 4 + 8 * subtables.len();
    for ([platform, encoding], s) in &subtables {
        out.extend(platform.to_be_bytes());
        out.extend(encoding.to_be_bytes());
        out.extend(u32::try_from(offset).ok()?.to_be_bytes());
        offset += s.len();
    }
    for (_, s) in subtables {
        out.extend(s);
    }
    Some(out)
}

/// The sum of `data` as big-endian 32-bit words (zero-padded), as table directories record it.
fn checksum(data: &[u8]) -> u32 {
    let (words, rest) = data.as_chunks::<4>();
    let mut last = [0u8; 4];
    last[..rest.len()].copy_from_slice(rest);
    words.iter().chain([&last]).fold(0u32, |s, w| s.wrapping_add(u32::from_be_bytes(*w)))
}

/// The most bytes of a font file written.
const MAX_FONT_BYTES: usize = 256 << 20;

/// An OpenType file of `tables` (unique tags) with checksums and the `head` checksum adjustment.
pub(crate) fn sfnt(version: u32, mut tables: Vec<([u8; 4], Cow<'_, [u8]>)>) -> Option<Vec<u8>> {
    tables.sort_by_key(|t| t.0);
    tables.dedup_by_key(|t| t.0);
    let n = u16::try_from(tables.len()).ok().filter(|n| *n > 0)?;
    let sel = n.ilog2() as u16;
    let range = 2u16.checked_pow(u32::from(sel))?.checked_mul(16)?;
    // Tables may alias one range of the input: the file is no larger than a font file may be.
    let size = tables.iter().try_fold(12 + 16 * tables.len(), |sum, t| sum.checked_add(t.1.len().checked_add(3)?))?;
    if size > MAX_FONT_BYTES {
        return None;
    }
    let mut out = Vec::with_capacity(size);
    out.extend(version.to_be_bytes());
    for v in [n, range, sel, n.checked_mul(16)? - range] {
        out.extend(v.to_be_bytes());
    }
    let mut offset = 12 + 16 * tables.len();
    let mut head_at = None;
    for (tag, data) in &mut tables {
        if *tag == HEAD {
            // The adjustment is summed as zero; it is set once the whole file is written.
            data.to_mut().get_mut(8..12)?.fill(0);
            head_at = Some(offset + 8);
        }
        out.extend(*tag);
        out.extend(checksum(data).to_be_bytes());
        out.extend(u32::try_from(offset).ok()?.to_be_bytes());
        out.extend(u32::try_from(data.len()).ok()?.to_be_bytes());
        offset += data.len().next_multiple_of(4);
    }
    for (_, data) in &tables {
        out.extend_from_slice(data);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    if let Some(at) = head_at {
        let adjust = 0xb1b0_afba_u32.wrapping_sub(checksum(&out));
        out.get_mut(at..at + 4)?.copy_from_slice(&adjust.to_be_bytes());
    }
    Some(out)
}
