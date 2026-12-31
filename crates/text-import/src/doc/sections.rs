//! The sections of a Word 97-2003 document's main text, read as \[MS-DOC\] describes the PlcfSed
//! (§2.8.26,
//! <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/68a959a6-11e0-4f3e-9a99-76ca8cc4dddc>)
//! and the section properties (§2.6.4,
//! <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/46c3ec54-53ff-4c0a-b0d6-07ad15d2546e>).
//!
//! - A section's first page has its own header and footer when `sprmSFTitlePage` says so.
//! - `sprmSNfcFtnRef` and `sprmSNfcEdnRef` give the format of the numbers of its footnotes and of its
//!   endnotes, and `sprmSRncFtn` and `sprmSRncEdn` where they restart. In a section whose numbers
//!   don't restart, `sprmSNFtn` and `sprmSNEdn`, minus one, are added to them; in others these two are
//!   ignored.
//! - `sprmSBkc` gives the type of a section's break (§2.9.235,
//!   <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/b8f8ff91-a8b8-4024-a924-8b15ee2fb312>).
//!   §2.6.4 calls it the break that ends the section, and in a `.docx` document the type of a section is
//!   how it starts (ECMA-376 Part 1 §17.6.22). A section is known to start a page only when its own type
//!   and that of the section before it both do ([`Sections::pages`]).

use super::boxes::entries;
use super::numbers::{DEFAULTS, Numbers, Restart};
use super::{Fib, Result, bytes_at, each_prl, limits, spend_spare, u16_at, u32_at};

/// The FibRgFcLcb97 pair of the sections.
const PLCF_SED: usize = 6;
/// The sizes of a CP and of a Sed.
const CP: usize = 4;
const SED: usize = 12;
/// `Sed.fcSepx` of a section with the default properties.
const NO_SEPX: u32 = u32::MAX;
/// The most sections read for each chunk of the file.
const MAX_SECTIONS: usize = 100_000;
/// The largest value of `sprmSNFtn` and `sprmSNEdn`.
const MAX_START: u16 = 16_383;

/// The sections of the main text.
pub(super) struct Sections {
    /// The CP each one starts at; None when they don't rise from 0 to the main text's end or past it.
    pub(super) starts: Option<Vec<u32>>,
    /// Their properties; None when nothing needs them, they can't be read or there isn't the memory for them.
    pub(super) list: Option<Vec<Section>>,
}

impl Sections {
    /// For each of the first `n` sections, the last one up to it that is known to start a page: nothing of
    /// an earlier one is on a page of it. The first section, when none is known to.
    pub(super) fn pages(&self, n: usize) -> Vec<usize> {
        let list = self.list.as_deref().unwrap_or_default();
        let on_new_page = |i: usize| i.checked_sub(1).and_then(|before| list.get(before..=i)).is_some_and(|both| both.iter().all(|s| s.new_page));
        let mut page = 0;
        (0..n)
            .map(|i| {
                if on_new_page(i) {
                    page = i;
                }
                page
            })
            .collect()
    }
}

/// What needs the sections' properties. When nothing does, only where the sections start is read.
#[derive(Clone, Copy)]
pub(super) struct Needed {
    /// The numbers of the notes, which the properties that can be read still give when others can't,
    /// but not without the places of the sections.
    pub(super) notes: bool,
    /// The headers and footers, which can't be read without all of the properties.
    pub(super) headers: bool,
    /// Only a warning, about notes whose numbers restart on each page: it is right about more documents
    /// when it is known which sections start a page. The document places without them, and they take
    /// nothing from the limit on properties.
    pub(super) pages: bool,
}

/// The properties of a section.
pub(super) struct Section {
    /// Its first page has its own header and footer.
    pub(super) title_page: bool,
    /// How its footnotes and its endnotes are numbered.
    pub(super) numbers: [Numbers; 2],
    /// Its break is one to a new page, an even one or an odd one.
    new_page: bool,
    /// Its properties lie outside the file, or one of them is cut short: that one and the ones after it
    /// aren't read.
    pub(super) cut_short: bool,
}

impl Default for Section {
    fn default() -> Self {
        Self { title_page: false, numbers: DEFAULTS, new_page: true, cut_short: false }
    }
}

impl Section {
    /// The section with the properties `grpprl`.
    fn of(grpprl: &[u8]) -> Self {
        let Self { mut title_page, numbers: [mut footnotes, mut endnotes], mut new_page, .. } = Self::default();
        let whole = each_prl(grpprl, |sprm, op| {
            let byte = op.first().copied().unwrap_or_default();
            let word = u16_at(op, 0).unwrap_or_default();
            match sprm {
                // sprmSBkc: 0 is a continuous break and 1 one to a new column.
                0x3009 => new_page = matches!(byte, 2..=4),
                // sprmSFTitlePage.
                0x300A => title_page = byte != 0,
                // sprmSRncFtn and sprmSRncEdn.
                0x303C => footnotes.restart = Restart::of(byte).unwrap_or(footnotes.restart),
                0x303E => endnotes.restart = Restart::of(byte).unwrap_or(endnotes.restart),
                // sprmSNFtn and sprmSNEdn.
                0x503F if word <= MAX_START => footnotes.start = word,
                0x5041 if word <= MAX_START => endnotes.start = word,
                // sprmSNfcFtnRef and sprmSNfcEdnRef.
                0x5040 => footnotes.format = word,
                0x5042 => endnotes.format = word,
                _ => {}
            }
        });
        let numbers = [footnotes, endnotes].map(|n| if n.restart == Restart::Never { n } else { Numbers { start: 1, ..n } });
        // The type of the break can be among the properties cut off.
        Self { title_page, numbers, new_page: new_page && whole, cut_short: !whole }
    }
}

/// Whether the document whose tables are in the stream `table` lists its sections, readable or not.
pub(super) fn has_list(table: &[u8], fib: &Fib, cmd: &str) -> bool {
    !matches!(fib.part(table, PLCF_SED, cmd), Ok(None))
}

/// How many sections the list of the document whose tables are in the stream `table` has; None when
/// there is no list, its size is wrong, or it has more than [`MAX_SECTIONS`] for each chunk whose memory is
/// free.
pub(super) fn count(table: &[u8], fib: &Fib, cmd: &str) -> Option<usize> {
    entries(fib.part(table, PLCF_SED, cmd).ok()??, SED).filter(|n| !limits::left_out(*n, MAX_SECTIONS))
}

/// The sections of the document of the WordDocument stream `wd`, whose tables are in the stream
/// `table`; their properties, when more than a warning `needed` them, are taken from `prl_left`. None
/// when there is no list of them, it is damaged, or there are more than [`count`] allows.
pub(super) fn read((wd, table): (&[u8], &[u8]), fib: &Fib, needed: Needed, prl_left: &mut usize, cmd: &str) -> Result<Option<Sections>> {
    let Ok(Some(plc)) = fib.part(table, PLCF_SED, cmd) else { return Ok(None) };
    let Some(n) = count(table, fib, cmd) else { return Ok(None) };
    // The last CP is at the end of the main text or past it, and starts no section.
    let cps = (0..=n).map(|i| u32_at(plc, CP * i)).collect::<Option<Vec<_>>>();
    let covers = |cps: &Vec<u32>| cps.first() == Some(&0) && cps.is_sorted_by(|a, b| a < b) && cps.last().is_some_and(|end| *end >= fib.ccp_text);
    let mut starts = cps.filter(covers);
    if let Some(cps) = &mut starts {
        cps.pop();
    }
    let by_notes = needed.notes && starts.is_some();
    let list = if by_notes || needed.headers {
        properties(wd, plc, n, by_notes, prl_left, cmd)?
    } else if needed.pages && starts.is_some() {
        let mut left = *prl_left;
        properties(wd, plc, n, true, &mut left, cmd).ok().flatten()
    } else {
        None
    };
    Ok(Some(Sections { starts, list }))
}

/// The properties of the `n` sections that the PlcfSed `plc` lists. Unless `all` are wanted whatever
/// they are, None when those of one lie outside the stream `wd` or are cut short; the ones after it
/// aren't read then. None too when they are past the limit of one chunk and there isn't the memory for
/// more: the document opens without them, and they take nothing from `prl_left`.
fn properties(wd: &[u8], plc: &[u8], n: usize, all: bool, prl_left: &mut usize, cmd: &str) -> Result<Option<Vec<Section>>> {
    let before = *prl_left;
    let mut list = Vec::with_capacity(n);
    for i in 0..n {
        let Some(fc) = u32_at(plc, CP * (n + 1) + SED * i + 2) else { return Ok(None) };
        if fc == NO_SEPX {
            list.push(Section::default());
            continue;
        }
        // A Sepx: the size of its Prls, a signed integer, then the Prls.
        let at = fc as usize;
        let grpprl = u16_at(wd, at).filter(|cb| *cb <= 0x7FFF).and_then(|cb| bytes_at(wd, at + 2, usize::from(cb)));
        if !spend_spare(prl_left, grpprl.map_or(0, <[u8]>::len), cmd)? {
            *prl_left = before;
            return Ok(None);
        }
        let section = grpprl.map_or_else(|| Section { new_page: false, cut_short: true, ..Section::default() }, Section::of);
        if section.cut_short && !all {
            return Ok(None);
        }
        list.push(section);
    }
    Ok(Some(list))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file of two chunks may list the sections of two, when there is the memory for them. Without it the
    /// document opens without them.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn more_sections_than_one_chunk_has_need_free_memory() {
        use vectorcraft_doc::source::with_free;

        use crate::text::MAX_TEXT;

        let read = |n: usize, free: u64| {
            let table = vec![0u8; CP * (n + 1) + SED * n];
            let mut fc_lcb = vec![(0, 0); PLCF_SED + 1];
            fc_lcb[PLCF_SED] = (0, table.len() as u32);
            let fib = Fib { nfib: 0x00C1, table_one: false, ccp_text: 0, stories: [0; 6], fc_lcb };
            with_free(Some(free), None, || limits::reading(MAX_TEXT as u64 + 1, || Ok(count(&table, &fib, "test")))).map_err(|e| e.to_string())
        };
        assert_eq!(read(MAX_SECTIONS, 0), Ok(Some(MAX_SECTIONS)), "one chunk's sections ask for none");
        assert_eq!(read(MAX_SECTIONS + 1, 0), Ok(None));
        assert_eq!(read(MAX_SECTIONS + 1, 1 << 40), Ok(Some(MAX_SECTIONS + 1)));
        assert_eq!(read(2 * MAX_SECTIONS + 1, 1 << 40), Ok(None));
    }

    /// Section properties past those of one chunk are left out when there isn't the memory for more. The
    /// properties of the text are still read then, and have the whole limit.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn section_properties_without_memory_are_left_out() {
        use vectorcraft_doc::source::with_free;

        use super::super::{MAX_PRL_BYTES, spend};
        use crate::text::MAX_TEXT;

        /// The bytes of the properties that all the sections share, the most a Sepx can have.
        const EACH: usize = 0x7FFF;
        let wd = [&(EACH as u16).to_le_bytes()[..], &[0; EACH]].concat();
        let read = |n: usize, free: u64| {
            let mut table: Vec<u8> = (0..=n as u32).flat_map(u32::to_le_bytes).collect();
            table.resize(table.len() + SED * n, 0);
            let mut fc_lcb = vec![(0, 0); PLCF_SED + 1];
            fc_lcb[PLCF_SED] = (0, table.len() as u32);
            let fib = Fib { nfib: 0x00C1, table_one: false, ccp_text: 0, stories: [0; 6], fc_lcb };
            with_free(Some(free), None, || {
                limits::reading(MAX_TEXT as u64 + 1, || {
                    let most = limits::count(MAX_PRL_BYTES);
                    let mut left = most;
                    let sections = super::read((&wd, &table), &fib, Needed { notes: true, headers: true, pages: false }, &mut left, "test")?;
                    spend(&mut left, EACH, "test")?;
                    let sections = sections.map(|s| (s.starts.map(|starts| starts.len()), s.list.map(|list| list.len())));
                    Ok((sections, most - left))
                })
            })
            .map_err(|e| e.to_string())
        };
        let most = MAX_PRL_BYTES / EACH;
        assert_eq!(read(most - 1, 0), Ok((Some((Some(most - 1), Some(most - 1))), most * EACH)), "one chunk's properties ask for none");
        assert_eq!(read(most + 1, 0), Ok((Some((Some(most + 1), None)), EACH)));
        assert_eq!(read(most + 1, 1 << 40), Ok((Some((Some(most + 1), Some(most + 1))), (most + 2) * EACH)));
        let refused = read(2 * most + 2, 1 << 40).unwrap_err();
        assert!(refused.contains("more than 32 MB of formatting properties"), "{refused}");
    }
}
