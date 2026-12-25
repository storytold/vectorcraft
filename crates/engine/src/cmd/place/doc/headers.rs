//! The headers and footers of a Word 97-2003 document, read as \[MS-DOC\] describes the header
//! document (§2.3.3,
//! <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/8465bee7-6c79-45a9-812e-58b0c5fd6cdc>).
//!
//! - Their text follows the footnotes' in the pieces, `ccpHdd` characters long. The Plcfhdd (§2.8.22)
//!   gives each story its characters: six separators and notices of the notes, which are not read,
//!   then six stories for each section of the main text.
//! - A section's stories are its headers and footers for even pages, for odd pages (for every page
//!   when even pages have none of their own) and for the first page. An empty one stands for the
//!   story of its kind in the section before. A story with text ends with a paragraph mark that
//!   guards it and is not part of its content.
//! - The even pages have their own when the document says so (`fFacingPages` of the Dop, §2.7.2), and
//!   a section's first page when the section does (`sprmSFTitlePage`, §2.6.4). The PlcfSed (§2.8.26)
//!   locates the sections' properties.

use super::boxes::{Owner, anchor_places, clipped, entries};
use super::notes::places;
use super::{Char, Fib, Piece, Result, bytes_at, each_prl, main_text, spend, text, too_long, u16_at, u32_at};

/// The FibRgFcLcb97 pairs of the sections, the header document's stories and the document's
/// properties.
const PLCF_SED: usize = 6;
const PLCF_HDD: usize = 11;
const DOP: usize = 31;
/// The sizes of a CP and of a Sed.
const CP: usize = 4;
const SED: usize = 12;
/// `Sed.fcSepx` of a section with the default properties.
const NO_SEPX: u32 = u32::MAX;
/// `sprmSFTitlePage`: the section's first page has its own header and footer.
const TITLE_PAGE: u16 = 0x300A;
/// The stories before the first section's, and the stories of each section.
const GROUP: usize = 6;
/// The most sections whose headers and footers are read.
const MAX_SECTIONS: usize = 100_000;
/// The order a section's stories are placed in: the headers of its first page, odd pages and even
/// pages, then its footers.
const ORDER: [usize; GROUP] = [4, 1, 0, 5, 3, 2];

/// The headers and footers in the text to place.
#[derive(Default)]
pub(super) struct Headers {
    /// Where each one's text starts; it ends where the next one or the text does.
    pub(super) starts: Vec<usize>,
    /// The shape anchors of the header document: each one's CP there and its place in the text, or
    /// None when it is in a story that is not placed. Empty when the document has no text boxes in
    /// headers and footers.
    pub(super) anchors: Vec<(u32, Option<usize>)>,
    /// The document holds headers or footers with text that no section uses.
    pub(super) unused: bool,
    /// The characters (UTF-16 code units) of the header document that are not in the text, which
    /// count toward [`text::MAX_TEXT`] all the same.
    pub(super) left_out: usize,
}

/// Adds the text of each header and footer the sections use to `text`, once: section after section,
/// each one where its own text is stored. The WordDocument stream is `wd`, and the tables are in the
/// stream `table`; the sections' properties are taken from `prl_left`. None, and `text` as it was,
/// when the headers and footers are damaged or the document has more than [`MAX_SECTIONS`] sections.
/// The characters of `text` and the header document together may be [`text::MAX_TEXT`].
pub(super) fn append(
    text: &mut Vec<Char>,
    (wd, table): (&[u8], &[u8]),
    pieces: &[Piece],
    fib: &Fib,
    prl_left: &mut usize,
    cmd: &str,
) -> Result<Option<Headers>> {
    let [footnotes, len, ..] = fib.stories;
    if len == 0 {
        return Ok(Some(Headers::default()));
    }
    let Ok(Some(plc)) = fib.part(table, PLCF_SED, cmd) else { return Ok(None) };
    let Some(sections) = entries(plc, SED).filter(|n| *n <= MAX_SECTIONS) else { return Ok(None) };
    let Some(cps) = listed(table, len, sections, fib, cmd) else { return Ok(None) };
    let end = cps.last().copied().unwrap_or_default();
    let Some(title_pages) = title_pages(wd, plc, sections, prl_left, cmd)? else { return Ok(None) };
    let facing = match fib.part(table, DOP, cmd) {
        Ok(dop) => dop.and_then(|dop| dop.first()).is_some_and(|b| b & 1 != 0),
        Err(_) => return Ok(None),
    };
    if end == 0 {
        return Ok(Some(Headers::default()));
    }
    let start = fib.ccp_text.checked_add(footnotes).filter(|s| s.checked_add(len).is_some_and(|e| pieces.last().is_some_and(|p| p.end >= e)));
    let Some(start) = start else { return Ok(None) };
    let used: usize = text.iter().map(|c| c.0.len_utf16()).sum();
    if used.saturating_add(end as usize) > text::MAX_TEXT {
        return Err(too_long(cmd));
    }
    let Ok(chars) = main_text(wd, &clipped(pieces, &(start..start + end)), end, cmd) else { return Ok(None) };
    let Some(stories) = stories(&chars, &cps) else { return Ok(None) };

    let mut out = Headers { left_out: end as usize, ..Headers::default() };
    // The stories placed: where each starts in the header document and in the text, and its length.
    let mut placed: Vec<(usize, usize, usize)> = vec![];
    let shown = shown(&stories, &title_pages, facing);
    for section in 1..=title_pages.len() {
        for slot in ORDER {
            let i = GROUP * section + slot;
            let Some(story) = stories.get(i).and_then(|&(from, to)| chars.get(from..to)).filter(|s| !s.is_empty()) else { continue };
            if shown.get(i) == Some(&true) {
                placed.push((stories.get(i).map_or(0, |s| s.0), text.len(), story.len()));
                out.starts.push(text.len());
                out.left_out -= story.iter().map(|c| c.0.len_utf16()).sum::<usize>();
                text.extend_from_slice(story);
            } else {
                out.unused |= story.iter().any(|c| !c.0.is_whitespace());
            }
        }
    }
    placed.sort_unstable();
    out.anchors = anchor_places(&chars, Owner::Headers, fib);
    for (_, place) in &mut out.anchors {
        *place = place.and_then(|at| {
            let story = placed.partition_point(|p| p.0 <= at).checked_sub(1)?;
            let &(from, to, len) = placed.get(story)?;
            (at - from < len).then_some(to + (at - from))
        });
    }
    Ok(Some(out))
}

/// The CPs of the header document's stories, and the one the last story ends at, from the Plcfhdd
/// of a header document of `len` characters in a document of `sections` sections; None when it is
/// missing or damaged.
fn listed(table: &[u8], len: u32, sections: usize, fib: &Fib, cmd: &str) -> Option<Vec<u32>> {
    let plc = fib.part(table, PLCF_HDD, cmd).ok()??;
    // Six stories for each section, after the separators; then a CP that only ends the last story,
    // and one that is ignored.
    let n = GROUP * (sections + 1) + 1;
    if plc.len() != CP * (n + 1) {
        return None;
    }
    let cps = (0..n).map(|i| u32_at(plc, CP * i)).collect::<Option<Vec<_>>>()?;
    let end = *cps.last()?;
    // The stories cover the header document, from its first character to its last or the one before.
    (cps.first() == Some(&0) && cps.is_sorted() && end <= len && end.saturating_add(1) >= len).then_some(cps)
}

/// Whether the first page of each of the `n` sections the PlcfSed `plc` lists has its own header and
/// footer; None when the sections can't be read.
fn title_pages(wd: &[u8], plc: &[u8], n: usize, prl_left: &mut usize, cmd: &str) -> Result<Option<Vec<bool>>> {
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let Some(fc) = u32_at(plc, CP * (n + 1) + SED * i + 2) else { return Ok(None) };
        let mut title_page = false;
        if fc != NO_SEPX {
            // A Sepx: the size of its Prls, a signed integer, then the Prls.
            let at = fc as usize;
            let grpprl = u16_at(wd, at).filter(|cb| *cb <= 0x7FFF).and_then(|cb| bytes_at(wd, at + 2, usize::from(cb)));
            let Some(grpprl) = grpprl else { return Ok(None) };
            spend(prl_left, grpprl.len(), cmd)?;
            let whole = each_prl(grpprl, |sprm, op| {
                if sprm == TITLE_PAGE {
                    title_page = op.first().is_some_and(|b| *b != 0);
                }
            });
            if !whole {
                return Ok(None);
            }
        }
        out.push(title_page);
    }
    Ok(Some(out))
}

/// Where each story starts and ends in `chars`, the text of the header document, from the stories'
/// `cps`; None when a story starts inside a surrogate pair.
fn stories(chars: &[Char], cps: &[u32]) -> Option<Vec<(usize, usize)>> {
    // The places of the CPs a story with text starts at.
    let mut starts: Vec<u32> = cps.to_vec();
    starts.dedup();
    let end = starts.pop()?;
    let places = places(chars, &starts)?;
    let place = |cp: &u32| if *cp == end { Some(chars.len()) } else { places.get(starts.binary_search(cp).ok()?).copied() };
    cps.iter().zip(cps.iter().skip(1)).map(|(from, to)| Some((place(from)?, place(to)?))).collect()
}

/// Which of `stories` a page of the document can show, in sections whose first pages have their own
/// headers and footers when `title_pages` says so; `facing`: even pages have their own.
fn shown(stories: &[(usize, usize)], title_pages: &[bool], facing: bool) -> Vec<bool> {
    let mut out = vec![false; stories.len()];
    for slot in 0..GROUP {
        // The story of this kind the section has: its own, or that of a section before it.
        let mut story = None;
        for (section, title_page) in title_pages.iter().enumerate() {
            let own = GROUP * (section + 1) + slot;
            if stories.get(own).is_some_and(|(from, to)| from < to) {
                story = Some(own);
            }
            let on = match slot {
                0 | 2 => facing,
                4 | 5 => *title_page,
                _ => true,
            };
            if on && let Some(flag) = story.and_then(|i| out.get_mut(i)) {
                *flag = true;
            }
        }
    }
    out
}
