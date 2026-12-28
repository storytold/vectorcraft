//! The 64-bit (ZIP64) records of an archive over 4 GiB or with more files than 16 bits count.
//!
//! A 16-bit or 32-bit field with all its bits set can mean that a ZIP64 record holds the value
//! (APPNOTE.TXT 4.3.14, 4.3.15 and 4.5.3). Without that record, the field's own value holds.

use super::input::Input;
use super::{u16_at, u32_at, u64_at};

/// The bytes of a ZIP64 end record without its extensible data.
const END: usize = 56;
/// The bytes of the locator, which comes right before the end record.
const LOCATOR: usize = 20;
/// The header id of the extra field that holds a file's 64-bit sizes and offset.
const EXTRA_ID: u16 = 1;

/// Where an archive's central directory is, as its end records give it.
pub(super) struct Directory {
    /// The number of files.
    pub(super) count: u64,
    /// The bytes of the directory.
    pub(super) size: u64,
    /// The offset of the directory.
    pub(super) start: u64,
    /// The offset of the end record that comes after the directory: the ZIP64 one when it is used.
    pub(super) end: usize,
}

impl Directory {
    /// The directory that the end record `record`, at `end` in `zip`, gives. Each value that the
    /// record has no room for comes from the ZIP64 end record. `None` when a record is cut short,
    /// can't be read, isn't where the locator says, or gives a length that doesn't fit before it, when
    /// the ZIP64 records that a size or an offset needs are missing, and when they are those of an archive
    /// split over several disks.
    pub(super) fn read(zip: &Input<'_>, record: &[u8], end: usize) -> Option<Self> {
        let (count, size, start) = (u16_at(record, 10)?, u32_at(record, 12)?, u32_at(record, 16)?);
        let mut directory = Self { count: count.into(), size: size.into(), start: start.into(), end };
        if count != u16::MAX && size != u32::MAX && start != u32::MAX {
            return Some(directory);
        }
        // Without ZIP64 records, a size or an offset of 4 GiB less a byte is the archive's own only when the
        // directory fits before its end record.
        let own = |directory: Self| {
            let fits = directory.start.checked_add(directory.size).is_some_and(|after| after <= end as u64);
            (fits || (size != u32::MAX && start != u32::MAX)).then_some(directory)
        };
        let Some(locator_at) = end.checked_sub(LOCATOR) else { return own(directory) };
        // A directory that goes past the place of the locator leaves no room for ZIP64 records: the bytes
        // there are its own, and its count is one of 65,535 files.
        if size != u32::MAX && start != u32::MAX && u64::from(start) + u64::from(size) > locator_at as u64 {
            return Some(directory);
        }
        let locator = zip.get(locator_at, LOCATOR)?;
        if u32_at(&locator, 0) != Some(0x0706_4b50) {
            return own(directory);
        }
        // The disk of the ZIP64 end record and the number of disks: in a split archive, offsets count
        // from the start of a disk.
        if u32_at(&locator, 4)? != 0 || u32_at(&locator, 16)? > 1 {
            return None;
        }
        directory.end = usize::try_from(u64_at(&locator, 8)?).ok()?;
        // The record's length counts what follows its first 12 bytes, and the locator comes after it.
        let room = locator_at.checked_sub(directory.end)?.checked_sub(12)? as u64;
        let record = zip
            .get(directory.end, END)
            .filter(|record| u32_at(record, 0) == Some(0x0606_4b50))
            .filter(|record| u64_at(record, 4).is_some_and(|len| (END as u64 - 12..=room).contains(&len)))?;
        // This disk and the one that the directory starts on.
        if u32_at(&record, 16)? != 0 || u32_at(&record, 20)? != 0 {
            return None;
        }
        if count == u16::MAX {
            directory.count = u64_at(&record, 32)?;
            // The files on this disk are all there are.
            if u64_at(&record, 24)? != directory.count {
                return None;
            }
        }
        if size == u32::MAX {
            directory.size = u64_at(&record, 40)?;
        }
        if start == u32::MAX {
            directory.start = u64_at(&record, 48)?;
        }
        Some(directory)
    }
}

/// The unpacked size, packed size and local header offset of a file, whose directory record has the
/// extra fields `extra` and gives them as `fields`. The ZIP64 field has only the values that the
/// record has no room for, in this order. A value that it lacks stays as the record gives it.
pub(super) fn values(extra: &[u8], fields: [u32; 3]) -> [u64; 3] {
    let mut held = extra_field(extra).unwrap_or_default();
    fields.map(|field| {
        if field == u32::MAX
            && let Some((value, rest)) = held.split_first_chunk()
        {
            held = rest;
            return u64::from_le_bytes(*value);
        }
        field.into()
    })
}

/// The data of the ZIP64 field among the extra fields `extra`.
fn extra_field(mut extra: &[u8]) -> Option<&[u8]> {
    loop {
        let (id, len) = (u16_at(extra, 0)?, usize::from(u16_at(extra, 2)?));
        let (data, rest) = extra.get(4..)?.split_at_checked(len)?;
        if id == EXTRA_ID {
            return Some(data);
        }
        extra = rest;
    }
}

/// The archive `zip`, as [`super::store`] or [`super::deflate`] writes it, with every size, offset
/// and count in ZIP64 records. They count `before` more bytes in front of the archive than it has.
/// `None` when the directory of `zip` isn't a list of file records up to a 22-byte end record, or an
/// offset doesn't fit in 64 bits.
#[cfg(any(test, feature = "test-access"))]
pub fn with_zip64_records(zip: &[u8], before: u64) -> Option<Vec<u8>> {
    let end = zip.len().checked_sub(22)?;
    let start = u32_at(zip, end + 16)? as usize;
    let mut out = zip.get(..start)?.to_vec();
    let (mut at, mut count) = (start, 0_u64);
    while at < end {
        let next = at + 46 + usize::from(u16_at(zip, at + 28)?);
        let mut record = zip.get(at..next).filter(|record| next <= end && u32_at(record, 0) == Some(0x0201_4b50))?.to_vec();
        record.get_mut(30..32)?.copy_from_slice(&28_u16.to_le_bytes());
        let mut extra = [EXTRA_ID, 24].map(u16::to_le_bytes).concat();
        for (field, added) in [(24, 0), (20, 0), (42, before)] {
            extra.extend(u64::from(u32_at(&record, field)?).checked_add(added)?.to_le_bytes());
            record.get_mut(field..field + 4)?.fill(0xFF);
        }
        out.extend(record);
        out.extend(extra);
        at = next;
        count += 1;
    }
    let size = (out.len() - start) as u64;
    let record_at = before.checked_add(out.len() as u64)?;
    out.extend(0x0606_4b50_u32.to_le_bytes());
    out.extend((END as u64 - 12).to_le_bytes());
    // Version 4.5 made it and is needed; this disk and the directory's disk.
    out.extend([45_u16; 2].map(u16::to_le_bytes).concat());
    out.extend([0; 8]);
    for value in [count, count, size, before + start as u64] {
        out.extend(value.to_le_bytes());
    }
    // The locator: the disk and the offset of the record, and the number of disks.
    out.extend(0x0706_4b50_u32.to_le_bytes());
    out.extend([0; 4]);
    out.extend(record_at.to_le_bytes());
    out.extend(1_u32.to_le_bytes());
    out.extend(0x0605_4b50_u32.to_le_bytes());
    out.extend([0; 4]);
    out.extend([0xFF; 12]);
    out.extend([0; 2]);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::super::{Archive, ReadError, store};
    use super::*;

    /// An archive that lists its one file `count` times. Its end record gives the count, or
    /// 65,535 when it is more.
    fn listed(count: usize) -> Vec<u8> {
        let mut zip = store(&[("a", "first")]).unwrap();
        let end = zip.split_off(zip.len() - 22);
        let start = u32_at(&end, 16).unwrap() as usize;
        let directory = zip.split_off(start).repeat(count);
        let size = u32::try_from(directory.len()).unwrap().to_le_bytes();
        let count = u16::try_from(count).unwrap_or(u16::MAX).to_le_bytes();
        [&zip[..], &directory, &end[..8], &count, &count, &size, &end[16..]].concat()
    }

    /// The files after the first 5 GiB of an archive are read.
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn an_archive_over_4_gib_is_read_through_its_zip64_records() {
        const BEFORE: u64 = 5 << 30;
        let words = "words ".repeat(100);
        let zip = super::super::deflate(&[("a.txt", "first"), ("b.txt", words.as_str())], super::super::FIXED_TIME, || false).unwrap();
        let after = with_zip64_records(&zip, BEFORE).unwrap();
        // Zeros, then the bytes of `after`.
        let byte = |at: u64| at.checked_sub(BEFORE).map_or(0, |at| after[at as usize]);
        let read = |at: u64, len: usize| Some((at..at + len as u64).map(byte).collect());
        let open = |max_files| Archive::open_parts(BEFORE + after.len() as u64, read, max_files);
        let archive = open(2).unwrap();
        assert_eq!(archive.size("b.txt"), Some(words.len()));
        assert_eq!(archive.read("a.txt", 5), Ok(Some(b"first".to_vec())));
        assert_eq!(archive.read("b.txt", words.len()), Ok(Some(words.clone().into_bytes())));
        // Two 46-byte records, each with a name of 5 bytes and a 28-byte field, end at the ZIP64 end record.
        assert_eq!(archive.directory_size(), Some(2 * (46 + 5 + 28)));
        assert_eq!(open(1).err(), Some(ReadError::TooManyFiles));
    }

    /// 65,535 files fit in the end record, whose count is then also the one that means ZIP64.
    #[test]
    fn an_archive_of_more_than_65_534_files_is_listed() {
        for (zip, count) in [(listed(65_535), 65_535), (with_zip64_records(&listed(65_536), 0).unwrap(), 65_536)] {
            let archive = Archive::open(&zip, count).unwrap();
            assert_eq!(archive.entries.len(), count);
            assert_eq!(archive.read("a", 5), Ok(Some(b"first".to_vec())), "{count}");
            assert_eq!(Archive::open(&zip, count - 1).err(), Some(ReadError::TooManyFiles));
        }
        // Without the ZIP64 records that count them, 65,536 files are not taken for 65,535.
        assert_eq!(Archive::open(&listed(65_536), 65_536).err(), Some(ReadError::Damaged(String::new())));
    }

    /// A 65,536th record that can't be read is not taken for the end of the list.
    #[test]
    fn a_file_past_the_count_that_cannot_be_read_is_damage() {
        let mut zip = listed(65_536);
        let end = zip.len();
        // The records of 46 bytes and a name of 1 end at the end record, whose longest comment keeps them out
        // of the first read. The comment of the record before the last keeps the last out of its read.
        let last = end - 22 - 47;
        let comment = usize::from(u16::MAX);
        zip[end - 2..].copy_from_slice(&u16::MAX.to_le_bytes());
        zip.resize(end + comment, 0);
        zip[last - 47 + 32..last - 47 + 34].copy_from_slice(&u16::MAX.to_le_bytes());
        zip.splice(last..last, vec![0; comment]);
        let last = last + comment;
        let size = u32_at(&zip, end + comment - 22 + 12).unwrap() + comment as u32;
        zip[end + comment - 22 + 12..end + comment - 22 + 16].copy_from_slice(&size.to_le_bytes());
        let open = |unread: bool| {
            let part = |at: u64, len: usize| {
                let at = at as usize;
                if unread && at < last + 47 && at + len > last { None } else { zip.get(at..at + len).map(<[u8]>::to_vec) }
            };
            Archive::open_parts(zip.len() as u64, part, 65_536).err()
        };
        for unread in [false, true] {
            assert_eq!(open(unread), Some(ReadError::Damaged(String::new())), "unread: {unread}");
        }
    }

    /// A size or an offset that needs ZIP64 records is damage without them.
    #[test]
    fn a_directory_that_does_not_fit_is_damage_without_zip64_records() {
        let zip = store(&[("a", "first")]).unwrap();
        for field in [zip.len() - 10, zip.len() - 6] {
            let mut zip = zip.clone();
            zip[field..field + 4].fill(0xFF);
            assert_eq!(Archive::open(&zip, 1).err(), Some(ReadError::Damaged(String::new())), "{field}");
        }
    }

    /// The comment of the last of 65,535 files can hold the bytes of a ZIP64 locator. They are no locator
    /// inside the directory.
    #[test]
    fn a_file_comment_like_a_zip64_locator_is_a_comment() {
        let mut zip = listed(65_535);
        let end = zip.len() - 22;
        let size = u32_at(&zip, end + 12).unwrap() + LOCATOR as u32;
        zip[end + 12..end + 16].copy_from_slice(&size.to_le_bytes());
        // The last record, of 46 bytes and a name of 1, gets the comment.
        zip[end - 47 + 32..end - 47 + 34].copy_from_slice(&(LOCATOR as u16).to_le_bytes());
        let comment = [&0x0706_4b50_u32.to_le_bytes()[..], &[0; 12], &1_u32.to_le_bytes()].concat();
        zip.splice(end..end, comment);
        let archive = Archive::open(&zip, 65_535).unwrap();
        assert_eq!(archive.entries.len(), 65_535);
        assert_eq!(archive.read("a", 5), Ok(Some(b"first".to_vec())));
    }

    /// The end record's own values hold where it has room for them, whatever the ZIP64 record says.
    #[test]
    fn only_values_without_room_come_from_the_zip64_end_record() {
        let zip = store(&[("a", "first")]).unwrap();
        let mut wide = with_zip64_records(&zip, 0).unwrap();
        let end = wide.len() - 22;
        let record = end - LOCATOR - END;
        wide[end + 8..end + 12].copy_from_slice(&[1, 0, 1, 0]);
        wide[record + 32..record + 40].fill(7);
        assert_eq!(Archive::open(&wide, 1).unwrap().read("a", 5), Ok(Some(b"first".to_vec())));
    }

    #[test]
    fn a_zip64_end_record_that_is_not_where_the_locator_says_is_damage() {
        let zip = with_zip64_records(&store(&[("a", "first")]).unwrap(), 0).unwrap();
        let offset = zip.len() - 22 - LOCATOR + 8;
        for wrong in [0, zip.len() as u64, u64::MAX] {
            let mut zip = zip.clone();
            zip[offset..offset + 8].copy_from_slice(&wrong.to_le_bytes());
            assert_eq!(Archive::open(&zip, 1).err(), Some(ReadError::Damaged(String::new())), "{wrong}");
        }
    }

    /// The end record's own values don't take the place of ZIP64 records that can't be read.
    #[test]
    fn zip64_records_that_cannot_be_read_are_damage() {
        let mut zip = with_zip64_records(&store(&[("a", "first")]).unwrap(), 0).unwrap();
        let end = zip.len();
        let locator = end - 22 - LOCATOR;
        // A maximum-length comment keeps the ZIP64 records outside the initial tail read.
        zip[end - 2..].copy_from_slice(&u16::MAX.to_le_bytes());
        zip.resize(end + usize::from(u16::MAX), 0);
        let open = |unread: Option<std::ops::Range<usize>>| {
            let part = |at: u64, len: usize| {
                let at = at as usize;
                if unread.as_ref().is_some_and(|r| at.max(r.start) < (at + len).min(r.end)) {
                    return None;
                }
                zip.get(at..at + len).map(<[u8]>::to_vec)
            };
            Archive::open_parts(zip.len() as u64, part, 1).err()
        };
        assert_eq!(open(None), None);
        for unread in [locator..locator + LOCATOR, locator - END..locator] {
            assert_eq!(open(Some(unread.clone())), Some(ReadError::Damaged(String::new())), "{unread:?}");
        }
    }

    #[test]
    fn a_split_zip64_archive_is_refused() {
        let zip = with_zip64_records(&store(&[("a", "first")]).unwrap(), 0).unwrap();
        let locator = zip.len() - 22 - LOCATOR;
        let record = locator - END;
        for (at, value, refused) in [
            // The disk of the ZIP64 end record, and the number of disks, which some writers leave at 0.
            (locator + 4, 1, true),
            (locator + 16, 2, true),
            (locator + 16, 0, false),
            // In the ZIP64 end record, its disk, the directory's disk and the number of files on its disk.
            (record + 16, 1, true),
            (record + 20, 1, true),
            (record + 24, 0, true),
        ] {
            let mut zip = zip.clone();
            zip[at] = value;
            assert_eq!(Archive::open(&zip, 1).err(), refused.then(|| ReadError::Damaged(String::new())), "{} {value}", at - record);
        }
        // The number of files on the disk counts only where the one in all comes from this record.
        let mut own = zip;
        let end = own.len() - 22;
        own[end + 8..end + 12].copy_from_slice(&[1, 0, 1, 0]);
        own[record + 24] = 7;
        assert_eq!(Archive::open(&own, 1).err(), None);
    }

    /// Data can follow the fixed part of the ZIP64 end record, up to the locator.
    #[test]
    fn a_zip64_end_record_fits_before_its_locator() {
        let zip = with_zip64_records(&store(&[("a", "first")]).unwrap(), 0).unwrap();
        let locator = zip.len() - 22 - LOCATOR;
        let with_length = |data: usize, len: u64| {
            let mut zip = zip.clone();
            zip.splice(locator..locator, vec![0; data]);
            zip[locator - END + 4..locator - END + 12].copy_from_slice(&len.to_le_bytes());
            Archive::open(&zip, 1).err()
        };
        assert_eq!(with_length(0, 44), None);
        assert_eq!(with_length(8, 52), None);
        for (data, len) in [(0, 43), (0, 45), (8, 53), (0, u64::MAX)] {
            assert_eq!(with_length(data, len), Some(ReadError::Damaged(String::new())), "{data} {len}");
        }
    }

    /// Nothing is set aside for more files than the archive has room to list, nor for more bytes than
    /// deflated data can unpack to.
    #[test]
    fn a_count_or_size_that_the_archive_cannot_hold_is_damage() {
        let words = "words ".repeat(100);
        let deflated = super::super::deflate(&[("a", words.as_str())], super::super::FIXED_TIME, || false).unwrap();
        let mut zip = with_zip64_records(&deflated, 0).unwrap();
        let record = zip.len() - 22 - LOCATOR - END;
        // The unpacked size: the first value of the field at the end of the only directory record.
        zip[record - 24..record - 16].fill(0xFF);
        assert_eq!(Archive::open(&zip, 1).unwrap().read("a", usize::MAX), Err(ReadError::Damaged("a".into())));
        // The number of files on this disk and in all.
        zip[record + 24..record + 40].copy_from_slice(&[1_u64 << 30; 2].map(u64::to_le_bytes).concat());
        let checked = Archive::open_checked(&zip, usize::MAX, |count, _| panic!("{count} files asked for memory"));
        assert_eq!(checked.err(), Some(ReadError::Damaged(String::new())));
    }

    /// A file that can't be as large as its record says doesn't keep the others from being read.
    #[test]
    fn sizes_past_the_archive_are_an_error_for_their_file_only() {
        let mut zip = with_zip64_records(&store(&[("a", "first"), ("b", "second")]).unwrap(), 0).unwrap();
        // The records of 46 bytes with a name of 1 byte and a field of 28: the packed size of each.
        let directory = zip.len() - 22 - LOCATOR - END - 2 * 75;
        for at in [directory, directory + 75] {
            zip[at + 47 + 4 + 8..at + 47 + 4 + 16].fill(0xFF);
        }
        let archive = Archive::open(&zip, 2).unwrap();
        assert_eq!(archive.read("a", 5), Err(ReadError::Damaged("a".into())));
        // What the two files are larger packed, 5 and 6 bytes less than the most there can be.
        assert_eq!(archive.padding(), ((usize::MAX - 5) as u64).saturating_add((usize::MAX - 6) as u64));
        drop(archive);
        zip[directory + 59..directory + 67].copy_from_slice(&5_u64.to_le_bytes());
        assert_eq!(Archive::open(&zip, 2).unwrap().read("a", 5), Ok(Some(b"first".to_vec())));
    }

    #[test]
    fn the_extra_field_gives_the_values_a_record_has_no_room_for() {
        const WIDE: u32 = u32::MAX;
        let field = |id: u16, values: &[u64]| {
            let data = values.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
            [&id.to_le_bytes()[..], &(data.len() as u16).to_le_bytes(), &data].concat()
        };
        let big = 6 << 32;
        assert_eq!(values(&field(1, &[big, 8, 9]), [WIDE; 3]), [big, 8, 9]);
        assert_eq!(values(&field(1, &[big]), [3, 4, WIDE]), [3, 4, big], "only the offset");
        assert_eq!(values(&field(1, &[big, 9]), [WIDE, 4, WIDE]), [big, 4, 9]);
        assert_eq!(values(&[field(0x5455, &[7]), field(1, &[big])].concat(), [3, WIDE, 5]), [3, big, 5], "after another field");
        let own = u64::from(WIDE);
        assert_eq!(values(&field(1, &[big]), [WIDE, WIDE, 5]), [big, own, 5], "a field with one value for two");
        assert_eq!(values(&field(0x5455, &[7]), [WIDE, 4, 5]), [own, 4, 5], "no ZIP64 field");
        assert_eq!(values(&field(1, &[big])[..9], [WIDE, 4, 5]), [own, 4, 5], "a field cut short");
    }
}
