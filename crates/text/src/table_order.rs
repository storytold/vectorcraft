//! Font files whose table directory lists the tables out of order. It must be sorted by tag. The
//! reader of outlines and names goes through the whole list of such a file, but the shaper and the
//! subsetter find tables with a binary search, which misses the ones out of place (#16037). They
//! are given a copy with the directory in order.

use crate::fontdb::MAX_FACES;

/// The bytes of a table directory before its records: its version, count and search fields.
const HEADER_LEN: usize = 12;

/// The bytes of one record: the table's tag, checksum, offset and length.
const RECORD_LEN: usize = 16;

/// Whether the table directory of `font` is in order.
pub(crate) fn in_order(font: &skrifa::FontRef<'_>) -> bool {
    font.table_directory.table_records().is_sorted_by_key(|record| record.tag())
}

/// Puts the table directory of each face of the font file `data` in order. The tables stay where
/// they are. Directories that `data` is too short for are left alone.
pub(crate) fn sort(data: &mut [u8]) {
    let word = |data: &[u8], at: usize| Some(u32::from_be_bytes(*data.get(at..)?.first_chunk()?));
    if !data.starts_with(b"ttcf") {
        sort_directory(data, 0);
        return;
    }
    // A collection: its version, the number of faces and where each one's directory starts.
    let faces = word(data, 8).unwrap_or(0).min(MAX_FACES) as usize;
    for face in 0..faces {
        let Some(start) = word(data, HEADER_LEN + 4 * face) else { break };
        sort_directory(data, start as usize);
    }
}

/// Puts the table directory at `start` in `data` in order.
fn sort_directory(data: &mut [u8], start: usize) {
    let Some(directory) = data.get_mut(start..) else { return };
    let Some((header, records)) = directory.split_at_mut_checked(HEADER_LEN) else { return };
    let count = usize::from(u16::from_be_bytes([header[4], header[5]]));
    let Some(records) = records.get_mut(..count * RECORD_LEN) else { return };
    records.as_chunks_mut::<RECORD_LEN>().0.sort_by_key(|record| record.first_chunk::<4>().copied());
}
