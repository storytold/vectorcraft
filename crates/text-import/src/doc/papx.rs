//! The paragraph properties of a Word 97-2003 document that don't fit in a property page.
//!
//! - A page then holds `sprmPHugePapx` alone, which says where in the `Data` stream the properties are: a
//!   PrcData (\[MS-DOC\] §2.9.210,
//!   <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/473fd992-c824-4655-8880-3186bd432f80>),
//!   the size of a list of properties and the list (§2.6.2,
//!   <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/484822ee-a9d9-4af4-8423-29fda67a6a58>).
//!   The list can start with another `sprmPHugePapx`, which gives the list to read instead.
//!   Only the first property of a list counts as one.
//! - The page's own style is 0, and `sprmPIstd` in the list gives the paragraph's. It replaces the
//!   formatting listed before it, apart from what puts the paragraph in a table.
//! - The older specification of the format
//!   (<https://download.microsoft.com/download/0/b/e/0be8bdd7-e5e8-422a-abfd-4342ed7ad886/word97-2007binaryfileformat(doc)specification.pdf>)
//!   has 0x6645 for `sprmPHugePapx`, which is read as 0x6646 is.
//!
//! These rules are VectorCraft's own: a paragraph whose list can't be read, or is more than [`MAX_LISTS`]
//! lists away, has the formatting of style 0, with a warning.

use std::borrow::Cow;

use craft_cfb::CompoundFile;

use super::{Fkp, Result, Run, each_prl, each_prl_at, incremented, runs, spend, style_given, u16_at, u32_at};

/// The most lists read to find the properties of one paragraph.
const MAX_LISTS: usize = 8;
/// The most bytes of the properties of a PrcData.
const MAX_LIST_BYTES: u16 = 0x3FA2;

/// The runs of paragraph properties that the bin table `plc` points to in the WordDocument stream `wd`,
/// with those that are in the `Data` stream of `file`, and whether some can't be read there. Runs with
/// unreadable lists use style 0. The bytes read are taken from `prl_left`.
pub(super) fn read<'a>((wd, plc): (&'a [u8], &[u8]), file: &CompoundFile<'_>, prl_left: &mut usize, cmd: &str) -> Result<(Vec<Run<'a>>, bool)> {
    let mut out = runs(wd, plc, Fkp::Papx, prl_left, cmd)?;
    let mut unread = false;
    for run in &mut out {
        let Some(at) = elsewhere(&run.grpprl) else { continue };
        let list = list(file, at, prl_left, cmd)?;
        unread |= list.is_none();
        let (istd, grpprl) = list.map_or_else(|| (0, Vec::new()), |grpprl| styled(run.istd, grpprl));
        (run.istd, run.grpprl) = (istd, Cow::Owned(grpprl));
    }
    Ok((out, unread))
}

/// The place in the `Data` stream of the properties that stand for those of `grpprl`, when it starts with
/// `sprmPHugePapx`. One that is cut short gives the last place there is, where nothing can be read.
fn elsewhere(grpprl: &[u8]) -> Option<u32> {
    u16_at(grpprl, 0).filter(|sprm| matches!(sprm, 0x6645 | 0x6646)).map(|_| u32_at(grpprl, 2).unwrap_or(u32::MAX))
}

/// The properties at `at` in the `Data` stream of `file`, or at the place that these give instead. None:
/// they can't be read, or the last one is cut short.
fn list(file: &CompoundFile<'_>, mut at: u32, prl_left: &mut usize, cmd: &str) -> Result<Option<Vec<u8>>> {
    let Ok(data) = file.find("Data") else { return Ok(None) };
    let bytes = |at: u64, len: u16| {
        let mut out = vec![];
        file.copy_stream_range(data, at, u64::from(len), &mut out).ok().map(|()| out)
    };
    for _ in 0..MAX_LISTS {
        let Some(size) = bytes(u64::from(at), 2).and_then(|b| u16_at(&b, 0)).filter(|size| *size <= MAX_LIST_BYTES) else {
            return Ok(None);
        };
        spend(prl_left, usize::from(size), cmd)?;
        let Some(grpprl) = bytes(u64::from(at) + 2, size) else { return Ok(None) };
        match elsewhere(&grpprl) {
            Some(next) => at = next,
            None => return Ok(Some(grpprl).filter(|grpprl| each_prl(grpprl, |_, _| ()))),
        }
    }
    Ok(None)
}

/// The style that the properties `grpprl` give a paragraph in style `istd`, and the properties that apply
/// over it.
fn styled(istd: u16, grpprl: Vec<u8>) -> (u16, Vec<u8>) {
    // The bytes of the properties up to the last style given, which that style replaces.
    let (mut to, mut replaced) = (istd, 0);
    each_prl_at(&grpprl, |at, sprm, op| {
        if let Some(style) = style_given(sprm, op, to) {
            (to, replaced) = (style, at.end);
        } else if sprm == 0x2602 {
            to = incremented(op, to);
        }
    });
    if replaced == 0 {
        return (to, grpprl);
    }
    let mut kept = vec![];
    each_prl_at(&grpprl, |at, sprm, _| {
        if at.end <= replaced && of_table(sprm) {
            kept.extend_from_slice(grpprl.get(at).unwrap_or_default());
        }
    });
    kept.extend_from_slice(grpprl.get(replaced..).unwrap_or_default());
    (to, kept)
}

/// Does `sprm` say how the paragraph is in a table (`sprmPFInTable`, `sprmPFTtp`, `sprmPItap`, `sprmPDtap`,
/// `sprmPFInnerTableCell` and `sprmPFInnerTtp`), or is it a property of a table (its `sgc` is 5)?
fn of_table(sprm: u16) -> bool {
    matches!(sprm, 0x2416 | 0x2417 | 0x6649 | 0x664A | 0x244B | 0x244C) || (sprm >> 10) & 7 == 5
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A style replaces the properties before it, but not those of tables, and an increment of the style keeps
    /// them all.
    #[test]
    fn a_style_in_a_list_replaces_the_formatting_before_it() {
        // Centered, in a table, a sprmTInsert and 36 pt from the start.
        let (centered, in_table, insert, indent) = ([0x03, 0x24, 1], [0x16, 0x24, 1], [0x21, 0x76, 0, 1, 0xE8, 0x03], [0x5E, 0x84, 0xD0, 0x02]);
        let (style, increment) = ([0x00, 0x46, 4, 0], [0x02, 0x26, 2]);
        let before = [&centered[..], &in_table, &insert].concat();
        let given = [&before[..], &style, &indent].concat();
        assert_eq!(styled(0, given), (4, [&in_table[..], &insert, &indent].concat()));
        let raised = [&before[..], &increment].concat();
        assert_eq!(styled(3, raised.clone()), (5, raised.clone()));
        assert_eq!(styled(0, raised.clone()), (0, raised), "only heading styles are incremented");
    }
}
