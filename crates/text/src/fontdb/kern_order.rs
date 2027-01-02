//! Fonts whose `kern` table lists its pairs out of order (#13847). The table's pairs must be sorted,
//! and a binary search of an unsorted table misses some of them. Which ones depends on how the
//! search is written, and the type in `.ai` files is set with the pairs that one certain search
//! finds ([`is_found`], #15995). Such a font is shaped from a copy of its file ([`for_shaping`]).
//! The copy has its pairs sorted, so that the shaper finds them all, and has the value 0 for the
//! pairs that the search of the unsorted table misses.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use craft::font_catalog::FaceData;
use skrifa::raw::TableProvider;
use skrifa::raw::tables::kern::{Subtable0Pair, SubtableKind};

use super::face::FontBytes;
use super::scan::MAX_FACES;
use crate::table_order;

/// The bytes of one pair in the table: its two glyphs and its value.
const PAIR_LEN: usize = size_of::<Subtable0Pair>();

/// A copy of a font file with the unsorted `kern` pair lists of its faces sorted and the pairs a
/// search of the unsorted list misses set to 0.
pub(super) struct SortedKern {
    /// The file copied. Held so that its address names this file alone while the copy is in use.
    file: FontBytes,
    data: Arc<Vec<u8>>,
}

impl SortedKern {
    /// Face `index` of the copy, which shares its bytes.
    pub(super) fn face_data(&self, index: u32) -> FaceData {
        FaceData::from_owned(self.data.clone(), index)
    }
}

/// The copies in use: the faces of a collection and the instances of a variable font share their
/// file's.
static COPIES: Mutex<Vec<Weak<SortedKern>>> = Mutex::new(Vec::new());

/// The copy of the font file `bytes` to shape its face `font` from, or `None` when the face's tables
/// ([`table_order`]) and `kern` pairs are in order (or it has no pairs) and the file itself serves.
/// A `GPOS` table makes no difference: the shaper can still kern text in a script `GPOS` does not
/// kern by the `kern` table.
pub(super) fn for_shaping(bytes: &FontBytes, font: &skrifa::FontRef<'_>) -> Option<Arc<SortedKern>> {
    if table_order::in_order(font) && unsorted_pairs(font).next().is_none() {
        return None;
    }
    let kept =
        |copies: &[Weak<SortedKern>]| copies.iter().filter_map(Weak::upgrade).find(|copy| std::ptr::eq(copy.file.as_slice(), bytes.as_slice()));
    if let Some(copy) = kept(&COPIES.lock().unwrap_or_else(PoisonError::into_inner)) {
        return Some(copy);
    }
    // Made without the lock held: other threads keep loading fonts meanwhile.
    let mut data = with_sorted_pairs(bytes.as_slice());
    table_order::sort(&mut data, bytes.as_slice());
    let copy = Arc::new(SortedKern { file: bytes.clone(), data: Arc::new(data) });
    let mut copies = COPIES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(made) = kept(&copies) {
        return Some(made);
    }
    copies.retain(|copy| copy.strong_count() > 0);
    copies.push(Arc::downgrade(&copy));
    Some(copy)
}

/// The two glyphs of a pair, by which the pairs are in order.
fn glyphs(pair: &Subtable0Pair) -> (u16, u16) {
    (pair.left().to_u16(), pair.right().to_u16())
}

/// The pair lists of `font`'s `kern` table that a binary search cannot be used on: out of order, or
/// with two values for one pair. A list the table is too short for is left out: the shaper reads
/// none of it.
fn unsorted_pairs<'a>(font: &skrifa::FontRef<'a>) -> impl Iterator<Item = &'a [Subtable0Pair]> + use<'a> {
    font.kern()
        .into_iter()
        .flat_map(|kern| kern.subtables())
        .filter_map(|subtable| match subtable.ok()?.kind().ok()? {
            SubtableKind::Format0(table) => Some(table.pairs()),
            _ => None,
        })
        .filter(|pairs| !pairs.is_sorted_by(|a, b| glyphs(a) < glyphs(b) || (glyphs(a) == glyphs(b) && a.value() == b.value())))
}

/// Whether a binary search of `pairs`, which are out of order, comes upon the pair `wanted`. The
/// pages in `.ai` files kern the pairs this search finds and leave the others alone. Searches that
/// halve the list in another way find other pairs, the standard library's among them.
fn is_found(pairs: &[Subtable0Pair], wanted: (u16, u16)) -> bool {
    let (mut low, mut end) = (0, pairs.len());
    while low < end {
        let middle = usize::midpoint(low, end - 1);
        match pairs.get(middle).map(|pair| glyphs(pair).cmp(&wanted)) {
            Some(Ordering::Less) => low = middle + 1,
            Some(Ordering::Greater) => end = middle,
            Some(Ordering::Equal) => return true,
            None => return false,
        }
    }
    false
}

/// The font file `data` with each unsorted pair list of its faces sorted. A pair that a search of
/// the unsorted list misses ([`is_found`]) gets the value 0. Any other pair listed more than once
/// takes the first of its values in the file, wherever a search meets it.
fn with_sorted_pairs(data: &[u8]) -> Vec<u8> {
    let mut copy = data.to_vec();
    let mut sorted_at = HashSet::new();
    for font in skrifa::FontRef::fonts(data).take(MAX_FACES as usize).flatten() {
        for pairs in unsorted_pairs(&font) {
            // `pairs` borrows from `data`, so its place there is its place in the copy.
            let Some(start) = pairs.as_ptr().addr().checked_sub(data.as_ptr().addr()) else { continue };
            // The faces of a collection may share one table.
            if !sorted_at.insert(start) {
                continue;
            }
            let Some(slots) = copy.get_mut(start..start + size_of_val(pairs)) else { continue };
            let mut sorted: Vec<_> = pairs.iter().map(|pair| (glyphs(pair), if is_found(pairs, glyphs(pair)) { pair.value() } else { 0 })).collect();
            sorted.sort_by_key(|(glyphs, _)| *glyphs);
            let mut last = None;
            for (slot, (glyphs, value)) in slots.as_chunks_mut::<PAIR_LEN>().0.iter_mut().zip(sorted) {
                let value = last.filter(|(before, _)| *before == glyphs).map_or(value, |(_, first)| first);
                last = Some((glyphs, value));
                let words = [glyphs.0.to_be_bytes(), glyphs.1.to_be_bytes(), value.to_be_bytes()];
                slot.copy_from_slice(words.as_flattened());
            }
        }
    }
    copy
}
