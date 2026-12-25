//! The text boxes of a Word 97-2003 document's main text, and those of its headers and footers, read
//! as \[MS-DOC\] describes the textbox document (§2.3.6,
//! <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/f87b3560-2c23-4d10-9751-ff141d307308>)
//! and the header textbox document (§2.3.7,
//! <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/73923196-74e1-4e69-88b8-d2cc9ac8093b>).
//!
//! - The main text's text boxes follow the endnotes in the pieces, `ccpTxbx` characters long, and
//!   the headers' and footers' follow those, `ccpHdrTxbx` long. The PlcftxbxTxt (§2.8.32) and the
//!   PlcfHdrtxbxTxt (§2.8.23) give each text box its characters and its FTXBXS (§2.9.106), which
//!   names its shape. A reusable FTXBXS and the last one are no text boxes.
//! - The text boxes are read in the order of their anchors in the text to place, which a PlcfSpa
//!   (§2.8.27) for each kind lists by shape; text boxes with no anchor there (in a group) follow in
//!   the order they are listed, and so do those whose anchor can't be read.

use std::ops::Range;

use super::{Char, Fib, Piece, Result, main_text, text, too_long, u16_at, u32_at};

/// The FibRgFcLcb97 pairs of the shape anchors and of the text boxes of the main text, and of the
/// headers and footers.
const PLCS: [(usize, usize); 2] = [(40, 56), (41, 58)];
/// The place of the main text's text boxes in [`Fib::stories`]; the headers' and footers' are next.
const STORY: usize = 4;
/// The sizes of a CP, an SPA and an FTXBXS.
const CP: usize = 4;
const SPA: usize = 26;
const FTXBXS: usize = 22;
/// The place of a text box whose anchor the text to place does not have.
const NO_ANCHOR: usize = usize::MAX;

/// Whose text boxes to read: the kinds, as they index the reader's lists.
#[derive(Clone, Copy)]
pub(super) enum Owner {
    MainText = 0,
    Headers = 1,
}

/// Where an entry of a PlcfSpa anchors its shape. Of several entries for one shape, the least one
/// counts: the first anchor in the text to place, else one in a header or footer that is not placed.
/// An entry without an anchor counts only when the shape has no other.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Anchor {
    /// At this place in the text to place.
    At(usize),
    /// In a header or footer that is not placed.
    LeftOut,
    /// Where no anchor is.
    Unread,
}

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
    /// Its anchor is in a cell that a merged cell covers.
    pub(super) covered: bool,
    /// Its anchor could not be read, so whether it is in text that is left out isn't known.
    pub(super) unread_anchor: bool,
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

/// Marks the text boxes of `boxes` (ordered by anchor) anchored at `at` as in a covered cell.
pub(super) fn cover(boxes: &mut [Start], at: usize) {
    let first = boxes.partition_point(|b| b.anchor < at);
    for b in boxes.iter_mut().skip(first).take_while(|b| b.anchor == at) {
        b.covered = true;
    }
}

/// The shape anchors (U+0008) of `text`, the story of `owner`: each one's character position, and
/// its place in `text`. Empty when `owner` has no text boxes, as nothing asks for them then.
pub(super) fn anchor_places(text: &[Char], owner: Owner, fib: &Fib) -> Vec<(u32, Option<usize>)> {
    let mut cp = 0u32;
    let mut places = vec![];
    if fib.stories.get(STORY + owner as usize).is_none_or(|len| *len == 0) {
        return places;
    }
    for (at, ch) in text.iter().enumerate() {
        if ch.0 == '\u{8}' {
            places.push((cp, Some(at)));
        }
        cp = cp.saturating_add(ch.0.len_utf16() as u32);
    }
    places
}

/// Adds the text of each text box of `owner` to `text`, which holds the owner's own text; where each
/// one is. The WordDocument stream is `wd`, and the tables are in the stream `table`. `places` are
/// the owner's anchors, by character position: their places in `text`, or None for one in a header
/// or footer that is not placed, whose text box is not placed either. None, and `text` as it was,
/// when the text boxes are damaged. The characters of the text boxes are added to `stored`, which may
/// be [`text::MAX_TEXT`].
pub(super) fn append(
    text: &mut Vec<Char>,
    (owner, places): (Owner, &[(u32, Option<usize>)]),
    (wd, table): (&[u8], &[u8]),
    pieces: &[Piece],
    fib: &Fib,
    stored: &mut usize,
    cmd: &str,
) -> Result<Option<Vec<Start>>> {
    let Some(boxes) = listed(owner, table, pieces, fib, cmd) else { return Ok(None) };
    if boxes.is_empty() {
        return Ok(Some(vec![]));
    }
    *stored = boxes.iter().fold(*stored, |n, b| n.saturating_add((b.cps.end - b.cps.start) as usize));
    if *stored > text::MAX_TEXT {
        return Err(too_long(cmd));
    }
    let anchors = anchors(owner, places, &boxes, table, fib, cmd);
    let mut ordered = Vec::with_capacity(boxes.len());
    for b in boxes {
        // A shape that the list doesn't name has no anchor. Without a list, every shape has one that
        // can't be read.
        let anchor = match &anchors {
            Some(anchors) => anchors.binary_search_by_key(&b.shape, |a| a.0).ok().and_then(|i| anchors.get(i)?.1),
            None => Some(Anchor::Unread),
        };
        let at = if let Some(Anchor::At(at)) = anchor { at } else { NO_ANCHOR };
        ordered.push((at, anchor, b.cps));
    }
    ordered.sort_by_key(|(at, ..)| *at);
    // One text box is decoded at a time, so the text is the only copy of them all.
    let before = text.len();
    let mut out = Vec::with_capacity(ordered.len());
    for (at, anchor, cps) in ordered {
        let Ok(chars) = main_text(wd, &clipped(pieces, &cps), cps.end - cps.start, cmd) else {
            text.truncate(before);
            return Ok(None);
        };
        // One in a header or footer that is not placed is read only to find damage.
        if anchor == Some(Anchor::LeftOut) {
            continue;
        }
        let unread_anchor = anchor == Some(Anchor::Unread);
        out.push(Start { at: text.len(), anchor: at, shown: at == NO_ANCHOR, covered: false, unread_anchor });
        text.extend(chars);
    }
    Ok(Some(out))
}

/// The text boxes the PlcftxbxTxt or PlcfHdrtxbxTxt of `owner` lists, in its order; None when it is
/// missing or damaged, or when the pieces don't cover the text boxes' text.
fn listed(owner: Owner, table: &[u8], pieces: &[Piece], fib: &Fib, cmd: &str) -> Option<Vec<TextBox>> {
    let story = STORY + owner as usize;
    let len = *fib.stories.get(story)?;
    if len == 0 {
        return Some(vec![]);
    }
    let start = fib.stories.iter().take(story).try_fold(fib.ccp_text, |n, len| n.checked_add(*len))?;
    let end = start.checked_add(len)?;
    pieces.last().filter(|p| p.end >= end)?;
    let plc = fib.part(table, PLCS.get(owner as usize)?.1, cmd).ok()??;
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

/// The shapes of `boxes`, ordered by their identifiers: each one's anchor among `places`, or None
/// when the PlcfSpa of `owner` doesn't name the shape (`Spa.lid`). An entry whose character position
/// holds no anchor gives its shape [`Anchor::Unread`]. None when the PlcfSpa has a wrong size, or is
/// missing or empty though the text has anchors.
fn anchors(
    owner: Owner,
    places: &[(u32, Option<usize>)],
    boxes: &[TextBox],
    table: &[u8],
    fib: &Fib,
    cmd: &str,
) -> Option<Vec<(u32, Option<Anchor>)>> {
    let plc = match fib.part(table, PLCS.get(owner as usize)?.0, cmd).ok()? {
        // Any size but the one of a list with no entries, a single CP.
        Some(plc) if plc.len() != CP => plc,
        // No list, or one with no entries.
        _ if places.is_empty() => return Some(vec![]),
        _ => return None,
    };
    let n = entries(plc, SPA)?;
    // Only the shapes of text boxes are kept, however many the list names.
    let mut out: Vec<(u32, Option<Anchor>)> = boxes.iter().map(|b| (b.shape, None)).collect();
    out.sort_unstable();
    out.dedup();
    for i in 0..n {
        let (cp, shape) = (u32_at(plc, CP * i)?, u32_at(plc, CP * (n + 1) + SPA * i)?);
        let Some((_, first)) = out.binary_search_by_key(&shape, |a| a.0).ok().and_then(|at| out.get_mut(at)) else { continue };
        let place = places.binary_search_by_key(&cp, |p| p.0).ok().and_then(|at| places.get(at));
        let anchor = place.map_or(Anchor::Unread, |p| p.1.map_or(Anchor::LeftOut, Anchor::At));
        // A shape listed twice has the least of its anchors.
        *first = Some(first.map_or(anchor, |other| other.min(anchor)));
    }
    Some(out)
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
