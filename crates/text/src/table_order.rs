//! Font files whose table directory lists the tables out of order. It must be sorted by tag. The
//! reader of outlines and names goes through the whole list of such a file, but the shaper and the
//! subsetter find tables with a binary search, which misses the ones out of place (#16037). They
//! are given a copy with the directory in order.

use std::ops::Range;

use skrifa::raw::{TableProvider, TableRecord};

use crate::fontdb::MAX_FACES;

/// The bytes of a table directory before its records.
const HEADER_LEN: usize = 12;

/// The bytes of one record in a table directory. The first four are the table's tag.
const RECORD_LEN: usize = size_of::<TableRecord>();

/// Whether the table directory of `font` is in order.
pub(crate) fn in_order(font: &skrifa::FontRef<'_>) -> bool {
    font.table_directory.table_records().is_sorted_by_key(|record| record.tag())
}

/// The bytes at the start of the font file `data` that belong to no face: a collection's header, the
/// places of its faces and, in version 2, the three fields of its signature.
fn collection_header_len(data: &[u8]) -> usize {
    let word = |at: usize| data.get(at..).and_then(|rest| rest.first_chunk()).map_or(0, |bytes| u32::from_be_bytes(*bytes));
    if !data.starts_with(b"ttcf") {
        return 0;
    }
    let signature = if word(4) >= 0x0002_0000 { 12 } else { 0 };
    (word(8) as usize).saturating_mul(4).saturating_add(12 + signature)
}

/// Puts the table directories that are out of order in the font file `data` in order in `copy`, a
/// copy of it. The tables stay where they are. A damaged entry of a collection can lead to the data
/// of another face, and the bytes there can pass for a directory: `GPOS` and `head` start with the
/// version number a font does. So a directory is only sorted when its face has a readable `cmap`
/// table and its records lie outside the collection's own header and the directories and tables of
/// all such faces.
pub(crate) fn sort(copy: &mut [u8], data: &[u8]) {
    let faces = || skrifa::FontRef::fonts(data).take(MAX_FACES as usize).flatten().filter(|font| font.cmap().is_ok());
    // Each directory, its header included, and whether it is in order. Faces may share one.
    let mut directories: Vec<(Range<usize>, bool)> = faces()
        .filter_map(|font| {
            // `records` borrows from `data`, so its place there is its place in the copy.
            let records = font.table_directory.table_records();
            let start = records.as_ptr().addr().checked_sub(data.as_ptr().addr())?;
            Some((start.checked_sub(HEADER_LEN)?..start + size_of_val(records), in_order(&font)))
        })
        .collect();
    directories.sort_unstable_by_key(|(place, _)| place.start);
    directories.dedup();
    let header = collection_header_len(data);
    // The records to sort: apart from each other, by their place.
    let mut unsorted: Vec<Range<usize>> = Vec::new();
    for (place, _) in directories.iter().filter(|(_, in_order)| !in_order) {
        let records = place.start + HEADER_LEN..place.end;
        if records.start >= header && !directories.iter().any(|(other, _)| other != place && other.start < records.end && records.start < other.end) {
            unsorted.push(records);
        }
    }
    for font in faces() {
        if unsorted.is_empty() {
            return;
        }
        for table in font.table_directory.table_records() {
            let start = table.offset() as usize;
            let end = start.saturating_add(table.length() as usize);
            // A table without bytes, or not all in the file: the reader has none of it.
            if start == end || end > data.len() {
                continue;
            }
            let first = unsorted.partition_point(|records| records.end <= start);
            let last = unsorted.partition_point(|records| records.start < end);
            if first < last {
                unsorted.drain(first..last);
            }
        }
    }
    for place in unsorted {
        let Some(records) = copy.get_mut(place) else { continue };
        records.as_chunks_mut::<RECORD_LEN>().0.sort_by_key(|record| record.first_chunk::<4>().copied());
    }
}
