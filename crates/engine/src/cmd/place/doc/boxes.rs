//! The text boxes of a Word 97-2003 document's main text, read as \[MS-DOC\] describes the textbox
//! document (§2.3.6,
//! <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/f87b3560-2c23-4d10-9751-ff141d307308>).
//!
//! - The text boxes' text follows the endnotes' in the pieces, `ccpTxbx` characters long. The
//!   PlcftxbxTxt (§2.8.32) gives each text box its characters and its FTXBXS (§2.9.106), which names
//!   its shape. A reusable FTXBXS and the last one are no text boxes.
//! - The text boxes are read in the order of their anchors in the main text, which the PlcfSpa
//!   (§2.8.27) lists by shape; text boxes with no anchor there (in a group) follow in the order the
//!   PlcftxbxTxt lists them.

use std::ops::Range;

use super::{Char, Fib, Piece, Result, main_text, text, too_long, u16_at, u32_at};

/// The FibRgFcLcb97 pairs of the main text's shape anchors and of its text boxes.
const PLC_SPA_MOM: usize = 40;
const PLCF_TXBX_TXT: usize = 56;
/// The sizes of a CP, an SPA and an FTXBXS.
const CP: usize = 4;
const SPA: usize = 26;
const FTXBXS: usize = 22;
/// The place of a text box whose anchor the main text does not have.
const NO_ANCHOR: usize = usize::MAX;

/// A text box: its characters, and its shape's identifier (`FTXBXS.lid`).
struct TextBox {
    cps: Range<u32>,
    shape: u32,
}

/// A text box in the text to place.
pub(super) struct Start {
    /// Where its text starts.
    pub(super) at: usize,
    /// Where its anchor is, or [`NO_ANCHOR`].
    anchor: usize,
    /// Its anchor has been read, in text that is placed, or it has none.
    pub(super) shown: bool,
}

/// Marks the text boxes of `boxes` (ordered by anchor) anchored at `at` as shown; false when there
/// are none.
pub(super) fn show(boxes: &mut [Start], at: usize) -> bool {
    let first = boxes.partition_point(|b| b.anchor < at);
    let mut any = false;
    for b in boxes.iter_mut().skip(first).take_while(|b| b.anchor == at) {
        b.shown = true;
        any = true;
    }
    any
}

/// Adds the text of each text box to `text`, the main text of the WordDocument stream `wd`, whose
/// tables are in the stream `table`; where each one is. None, and `text` as it was, when the text
/// boxes are damaged. The main text and the text boxes together may hold [`text::MAX_TEXT`]
/// characters.
pub(super) fn append(text: &mut Vec<Char>, wd: &[u8], table: &[u8], pieces: &[Piece], fib: &Fib, cmd: &str) -> Result<Option<Vec<Start>>> {
    let Some(boxes) = listed(table, pieces, fib, cmd) else { return Ok(None) };
    let total = boxes.iter().fold(u64::from(fib.ccp_text), |n, b| n + u64::from(b.cps.end - b.cps.start));
    if total > text::MAX_TEXT as u64 {
        return Err(too_long(cmd));
    }
    let anchors = anchors(text, table, fib, cmd);
    let mut read = Vec::with_capacity(boxes.len());
    for b in &boxes {
        let Ok(chars) = main_text(wd, &clipped(pieces, &b.cps), b.cps.end - b.cps.start, cmd) else { return Ok(None) };
        let anchor = anchors.binary_search_by_key(&b.shape, |a| a.0).ok().and_then(|i| anchors.get(i)).map_or(NO_ANCHOR, |a| a.1);
        read.push((anchor, chars));
    }
    read.sort_by_key(|(anchor, _)| *anchor);
    let mut out = Vec::with_capacity(read.len());
    for (anchor, chars) in read {
        out.push(Start { at: text.len(), anchor, shown: anchor == NO_ANCHOR });
        text.extend(chars);
    }
    Ok(Some(out))
}

/// The text boxes the PlcftxbxTxt lists, in its order; None when it is missing or damaged, or
/// when the pieces don't cover the text boxes' text.
fn listed(table: &[u8], pieces: &[Piece], fib: &Fib, cmd: &str) -> Option<Vec<TextBox>> {
    let [footnotes, headers, comments, endnotes, len, _] = fib.stories;
    if len == 0 {
        return Some(vec![]);
    }
    let start = [footnotes, headers, comments, endnotes].into_iter().try_fold(fib.ccp_text, u32::checked_add)?;
    let end = start.checked_add(len)?;
    pieces.last().filter(|p| p.end >= end)?;
    let plc = fib.part(table, PLCF_TXBX_TXT, cmd).ok()??;
    let n = entries(plc, FTXBXS)?;
    // The list covers the text boxes' text, from its first character to its last or the one before.
    if n < 2 || u32_at(plc, 0)? != 0 || u32_at(plc, CP * n)?.saturating_add(1) < len {
        return None;
    }
    let mut out = vec![];
    // The last FTXBXS is a reusable one whatever its flag says, and its text is ignored.
    for i in 0..n - 1 {
        let (from, to) = (u32_at(plc, CP * i)?, u32_at(plc, CP * (i + 1))?);
        if from >= to || to > len {
            return None;
        }
        let ftxbxs = CP * (n + 1) + FTXBXS * i;
        // fReusable: a spare structure, not a text box.
        if u16_at(plc, ftxbxs + 8)? == 0 {
            out.push(TextBox { cps: start + from..start + to, shape: u32_at(plc, ftxbxs + 14)? });
        }
    }
    Some(out)
}

/// The shape anchors (U+0008) of the main text `text`, as each shape's identifier (`Spa.lid`) and
/// its anchor's place in `text`, ordered by shape; none when the PlcfSpa is missing or damaged.
fn anchors(text: &[Char], table: &[u8], fib: &Fib, cmd: &str) -> Vec<(u32, usize)> {
    let Ok(Some(plc)) = fib.part(table, PLC_SPA_MOM, cmd) else { return vec![] };
    let Some(n) = entries(plc, SPA) else { return vec![] };
    // The places of the main text's anchors by character position.
    let mut cp = 0u32;
    let mut places = vec![];
    for (at, ch) in text.iter().enumerate() {
        if ch.0 == '\u{8}' {
            places.push((cp, at));
        }
        cp = cp.saturating_add(ch.0.len_utf16() as u32);
    }
    let anchor = |i: usize| {
        let place = places.binary_search_by_key(&u32_at(plc, CP * i)?, |p| p.0).ok()?;
        Some((u32_at(plc, CP * (n + 1) + SPA * i)?, places.get(place)?.1))
    };
    let mut out: Vec<(u32, usize)> = (0..n).filter_map(anchor).collect();
    out.sort_unstable();
    // A shape listed twice has its first anchor.
    out.dedup_by_key(|a| a.0);
    out
}

/// The number of entries of the PLC `plc` whose entries take `size` bytes: n + 1 CPs, then n
/// entries; None when its size fits no number of them.
pub(super) fn entries(plc: &[u8], size: usize) -> Option<usize> {
    let entries = plc.len().checked_sub(CP).filter(|bytes| bytes.is_multiple_of(CP + size))? / (CP + size);
    (entries > 0).then_some(entries)
}

/// The parts of `pieces` that hold characters `cps`, with their characters counted from the first
/// of `cps`.
pub(super) fn clipped(pieces: &[Piece], cps: &Range<u32>) -> Vec<Piece> {
    let first = pieces.partition_point(|p| p.end <= cps.start);
    let held = pieces.iter().skip(first).take_while(|p| p.cp < cps.end);
    held.map(|p| {
        let from = p.cp.max(cps.start);
        let width = if p.compressed { 1 } else { 2 };
        // A position past the largest one is outside every stream.
        let fc = p.fc.saturating_add((from - p.cp).saturating_mul(width));
        Piece { cp: from - cps.start, end: p.end.min(cps.end) - cps.start, fc, ..*p }
    })
    .collect()
}
