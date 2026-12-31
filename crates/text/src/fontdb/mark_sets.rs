//! A limit on the mark glyph sets of a font's `GDEF` table, which the shaper reads when a face is made.

use skrifa::raw::TableProvider;
use skrifa::raw::tables::layout::CoverageTable;

/// The most glyphs the mark glyph sets of a font may list in all, a glyph counted once for each set
/// and each range it is in. The shaper reads every set's coverage table glyph by glyph for each
/// face, a font's named instances included, and many sets can point at one large table. Fonts have
/// a few dozen sets of a few hundred glyphs.
const MAX_MARK_SET_GLYPHS: u64 = 1 << 20;

/// Are the mark glyph sets of `font` within [`MAX_MARK_SET_GLYPHS`]? Yes for a font without any.
pub(super) fn mark_sets_within_limit(font: &skrifa::FontRef<'_>) -> bool {
    let Ok(gdef) = font.gdef() else { return true };
    let Some(Ok(sets)) = gdef.mark_glyph_sets_def() else { return true };
    let mut glyphs = 0u64;
    for coverage in sets.coverages().iter().flatten() {
        match coverage {
            CoverageTable::Format1(list) => glyphs += u64::from(list.glyph_count()),
            CoverageTable::Format2(list) => {
                for range in list.range_records() {
                    let (start, end) = (u64::from(range.start_glyph_id().to_u32()), u64::from(range.end_glyph_id().to_u32()));
                    glyphs += end.saturating_sub(start) + 1;
                    if glyphs > MAX_MARK_SET_GLYPHS {
                        return false;
                    }
                }
            }
        }
        if glyphs > MAX_MARK_SET_GLYPHS {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::face::{FontBytes, Shaping};
    use crate::FontDb;
    use crate::test_fonts::{limited_font, with_tables};

    /// A format 1 coverage table of `count` glyphs.
    fn glyph_list(count: u16) -> Vec<u8> {
        [1, count].into_iter().chain(0..count).flat_map(u16::to_be_bytes).collect()
    }

    /// A format 2 coverage table of `count` ranges that all span glyphs 0 to 511.
    fn range_list(count: u16) -> Vec<u8> {
        [2, count].into_iter().chain((0..count).flat_map(|i| [0, 511, i])).flat_map(u16::to_be_bytes).collect()
    }

    /// A font whose `GDEF` table has `sets` mark glyph sets that all point at the one table `coverage`.
    fn with_mark_sets(sets: u16, coverage: &[u8]) -> Vec<u8> {
        // Version 1.2, the offsets of four absent tables, and that of the mark glyph sets.
        let mut gdef: Vec<u8> = [1u16, 2, 0, 0, 0, 0, 14, 1, sets].into_iter().flat_map(u16::to_be_bytes).collect();
        for _ in 0..sets {
            gdef.extend((4 + 4 * u32::from(sets)).to_be_bytes());
        }
        gdef.extend(coverage);
        let font = limited_font("Mark Sets", "MarkSets-Regular", "A").unwrap();
        with_tables(&font, &[(b"GDEF", Some(gdef))]).unwrap()
    }

    #[test]
    fn a_font_whose_mark_sets_repeat_a_large_table_is_not_added() {
        let glyphs = glyph_list(u16::MAX);
        for (font, faces, case) in [
            (with_mark_sets(4, &glyphs), 1, "a few large sets"),
            (with_mark_sets(400, &glyphs), 0, "400 sets with one list of glyphs"),
            (with_mark_sets(1, &range_list(8)), 1, "a few ranges"),
            (with_mark_sets(1, &range_list(u16::MAX)), 0, "one set of ranges over the same glyphs"),
        ] {
            assert!(font.len() < 2 << 20, "{case}: the file is small");
            assert_eq!(Shaping::of(&FontBytes::Owned(Arc::new(font.clone())), 0, &[]).is_some(), faces != 0, "{case}");
            assert_eq!(FontDb::with_font_dirs(vec![]).add_font(font), faces, "{case}");
        }
    }

    #[test]
    fn a_refused_font_is_not_listed() {
        let db = FontDb::empty();
        let glyphs = glyph_list(u16::MAX);
        assert_eq!(db.add_session_font(with_mark_sets(400, &glyphs)).unwrap(), 0);
        assert!(db.catalog().styles("Mark Sets").is_empty());
        assert_eq!(db.add_session_font(with_mark_sets(4, &glyphs)).unwrap(), 1);
        assert_eq!(db.catalog().styles("Mark Sets").len(), 1);
    }
}
