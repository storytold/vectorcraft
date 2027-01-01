//! The parts of a TIFF or BigTIFF on disk that the image it is shown as needs. The directories give
//! the offset of each strip and tile, so the pixels of the other images in the file, such as pages,
//! reduced copies and masks, are not read.

use std::collections::HashSet;
use std::io::Read as _;
use std::ops::Range;

use crate::cmyk::{chunk_tables_fit, zeroed};
use crate::source::{Source, SourceError};
use crate::tiff_page::shown_page;

/// Most bytes of Photoshop layers (tag 37724) used to restore transparency. Larger layer data is
/// unnecessary and is left out by [`shown_parts`].
pub const MAX_LAYER_DATA: usize = 16 << 20;

/// The fewest bytes in a row that are left out. Shorter runs are read with what is around them.
const LEAST_GAP: u64 = 64 << 10;

/// Most entries that the directories of a file read in parts have together. 10,000 images of 100
/// entries have fewer.
const MOST_ENTRIES: usize = 1 << 20;

/// Most directories a file read in parts has, those of the main chain and the ones its entries point
/// to together.
const MAX_DIRECTORIES: usize = 10_000;
/// Most entries a directory may have.
const MAX_ENTRIES: u64 = u16::MAX as u64;
/// Most directories one entry may point to.
const MAX_SUB_IFDS: u64 = 256;

const PHOTOSHOP_LAYERS: u16 = 37724;
/// The tags of the horizontal and the vertical resolution.
const RESOLUTIONS: [u16; 2] = [282, 283];
/// The tags that point to other directories: SubIFDs, Exif, GPS and Interoperability.
const POINTERS: [u16; 4] = [330, 34665, 34853, 40965];
/// The tags whose values [`shown_page`] picks the image by: the two subfile types, the width, the height
/// and SubIFDs.
const SEARCHED: [u16; 5] = [254, 255, 256, 257, 330];

/// Offsets in the file.
type Span = Range<u64>;

/// Why [`shown_parts`] gives no parts.
enum Stop {
    /// The file has to be read whole.
    Whole,
    Failed(SourceError),
}

impl From<SourceError> for Stop {
    fn from(e: SourceError) -> Self {
        Self::Failed(e)
    }
}

/// TIFF or BigTIFF `source` on disk in a buffer of its size, with every byte at its own offset, for
/// readers of the image it is shown as. The pixels of its other images are left out: their bytes are 0.
/// So are Photoshop layers past [`MAX_LAYER_DATA`], whose entry then says that it has no values.
/// Pixel runs of one image shorter than [`LEAST_GAP`] and bytes shared with data that is read are kept.
/// Pixels of other images with damaged strip or tile tables are read.
///
/// Returns `None` for a file that has to be read whole. This includes files in memory, files shown as
/// a CMYK image, which a document can keep as it is, files with unreadable directories or damaged strip
/// or tile tables for the shown image, files with a resolution of an unusual type, and files with nothing
/// to leave out.
pub fn shown_parts(source: Source<'_>) -> Result<Option<Vec<u8>>, SourceError> {
    if !matches!(source, Source::File(_)) {
        return Ok(None);
    }
    match parts(source) {
        Ok(parts) => Ok(Some(parts)),
        Err(Stop::Whole) => Ok(None),
        Err(Stop::Failed(e)) => Err(e),
    }
}

fn parts(source: Source<'_>) -> Result<Vec<u8>, Stop> {
    let mut tables = Tables::of(source).ok_or(Stop::Whole)?;
    let directories = tables.directories()?;
    let len = usize::try_from(source.len()).map_err(|_| SourceError::Memory)?;
    let mut file = zeroed::<u8>(len).map_err(|_| SourceError::Memory)?;
    // The search for the image shown reads the header, the directories and the values of these entries.
    let end = source.len();
    let mut searched = vec![];
    for directory in &directories {
        searched.push(directory.table.clone());
        searched.extend(directory.entries.iter().filter(|entry| SEARCHED.contains(&entry.tag)).map(|entry| entry.values.clone()));
    }
    // A BigTIFF has a header of 16 bytes, and any other TIFF one of 8.
    searched.push(0..tables.word as u64 * 2);
    if searched.iter().any(|span| span.end > end) {
        return Err(Stop::Whole);
    }
    fill(source, &mut file, &joined(searched))?;
    let shown = shown_page(&file).ok_or(Stop::Whole)?.ifd as u64;
    let shown = directories.iter().find(|directory| directory.at == shown).ok_or(Stop::Whole)?;
    if tables.needs_whole_file(shown)? {
        return Err(Stop::Whole);
    }
    let pixels = joined(tables.pixels(shown)?.ok_or(Stop::Whole)?);
    if pixels.is_empty() {
        return Err(Stop::Whole);
    }

    let word = tables.word as u64;
    let counts = joined(
        directories
            .iter()
            .flat_map(|d| &d.entries)
            .filter(|entry| tables.is_large_layers(entry))
            .map(|entry| entry.count_at..entry.count_at + word)
            .collect(),
    );
    if counts.iter().any(|count| overlaps(&pixels, count)) {
        return Err(Stop::Whole);
    }
    if !counts.is_empty() {
        // A layer count may be part of another directory.
        let mut spans: Vec<_> = directories.iter().map(|directory| &directory.table).collect();
        spans.sort_unstable_by_key(|span| span.start);
        if spans.windows(2).any(|pair| pair[1].start < pair[0].end) {
            return Err(Stop::Whole);
        }
    }

    // What is read, and what is left out unless it is read too.
    let (mut kept, mut others) = (pixels, vec![]);
    for directory in &directories {
        kept.push(directory.table.clone());
        for entry in &directory.entries {
            if entry.values.end - entry.values.start > word && overlaps(&counts, &entry.values) {
                return Err(Stop::Whole);
            }
            let spans = if tables.is_large_layers(entry) { &mut others } else { &mut kept };
            spans.push(entry.values.clone());
        }
        if directory.at != shown.at {
            // Keep only runs long enough to skip.
            others.extend(wide(joined(tables.pixels(directory)?.unwrap_or_default())));
        }
    }
    let left_out = wide(without(&joined(others), &joined(kept)));
    if left_out.is_empty() && counts.is_empty() {
        return Err(Stop::Whole);
    }
    let all = 0..end;
    fill(source, &mut file, &without(std::slice::from_ref(&all), &left_out))?;

    for count in counts {
        file.get_mut(count.start as usize..count.end as usize).ok_or(Stop::Whole)?.fill(0);
    }
    Ok(file)
}

/// Reads `spans` of `source` into `file`, each at its own offset.
fn fill(source: Source<'_>, file: &mut [u8], spans: &[Span]) -> Result<(), SourceError> {
    for span in spans {
        let range = usize::try_from(span.start).ok().zip(usize::try_from(span.end).ok());
        let out = range.and_then(|(start, end)| file.get_mut(start..end)).ok_or(SourceError::Memory)?;
        source.reader(span.start).read_exact(out)?;
    }
    Ok(())
}

/// One entry of a directory whose field type is known.
struct Entry {
    tag: u16,
    ty: u16,
    count: u64,
    /// Where the number of its values is.
    count_at: u64,
    /// Where its values are: in the entry when they fit there, otherwise where it points.
    values: Span,
}

struct Directory {
    at: u64,
    /// The bytes of the directory, up to the offset of the next one and with it.
    table: Span,
    entries: Vec<Entry>,
    /// The offset of the next directory, 0 at the end.
    next: u64,
}

impl Directory {
    /// The entry of `tag`. A directory with more than one is unusual: readers differ in the one they
    /// take.
    fn entry(&self, tag: u16) -> Result<Option<&Entry>, Stop> {
        let mut found = self.entries.iter().filter(|entry| entry.tag == tag);
        let entry = found.next();
        if found.next().is_some() { Err(Stop::Whole) } else { Ok(entry) }
    }
}

/// Reads the directories of a file and the tables of their entries.
struct Tables<'a> {
    source: Source<'a>,
    little: bool,
    /// The bytes an offset or a count takes: 8 in a BigTIFF, otherwise 4.
    word: usize,
    /// The offset of the first directory.
    first: u64,
    /// How many more bytes may be read. Tables that don't overlap have no more than the file, and a few
    /// values inside entries are read twice.
    left: u64,
}

impl<'a> Tables<'a> {
    fn of(source: Source<'a>) -> Option<Self> {
        let head = source.head();
        let (little, word) = match head.get(..4)? {
            b"II*\0" => (true, 4),
            b"MM\0*" => (false, 4),
            b"II+\0" => (true, 8),
            b"MM\0+" => (false, 8),
            _ => return None,
        };
        let mut tables = Self { source, little, word, first: 0, left: source.len().saturating_add(LEAST_GAP) };
        tables.first = tables.uint(head.get(word..word * 2)?);
        Some(tables)
    }

    /// The unsigned integer of up to 8 bytes that `bytes` are.
    fn uint(&self, bytes: &[u8]) -> u64 {
        let add = |value: u64, &byte: &u8| (value << 8) | u64::from(byte);
        if self.little { bytes.iter().rev().fold(0, add) } else { bytes.iter().fold(0, add) }
    }

    /// The `len` bytes at `at`.
    fn read(&mut self, at: u64, len: u64) -> Result<Vec<u8>, Stop> {
        self.left = self.left.checked_sub(len).ok_or(Stop::Whole)?;
        self.source.read_at(at, len)?.ok_or(Stop::Whole)
    }

    /// The values of `entry`, unsigned integers, when it has no more than `most`.
    fn values(&mut self, entry: &Entry, most: u64) -> Result<Vec<u64>, Stop> {
        let size = match entry.ty {
            3 => 2,
            4 | 13 => 4,
            16 | 18 => 8,
            _ => return Err(Stop::Whole),
        };
        if entry.count > most {
            return Err(Stop::Whole);
        }
        let bytes = self.read(entry.values.start, entry.values.end - entry.values.start)?;
        Ok(bytes.chunks_exact(size).map(|value| self.uint(value)).collect())
    }

    /// Every directory of the file, unless the first is shown and needs the whole file.
    fn directories(&mut self) -> Result<Vec<Directory>, Stop> {
        let (mut found, mut seen, mut ahead) = (vec![], HashSet::new(), vec![self.first]);
        let mut entries = 0;
        while let Some(at) = ahead.pop() {
            if at == 0 || !seen.insert(at) {
                continue;
            }
            if found.len() >= MAX_DIRECTORIES {
                return Err(Stop::Whole);
            }
            let directory = self.directory(at)?;
            entries += directory.entries.len();
            if entries > MOST_ENTRIES || (found.is_empty() && self.is_page(&directory)? && self.needs_whole_file(&directory)?) {
                return Err(Stop::Whole);
            }
            ahead.push(directory.next);
            for entry in directory.entries.iter().filter(|entry| POINTERS.contains(&entry.tag)) {
                ahead.extend(self.values(entry, MAX_SUB_IFDS)?);
            }
            found.push(directory);
        }
        Ok(found)
    }

    fn directory(&mut self, at: u64) -> Result<Directory, Stop> {
        let (count_len, entry_len) = if self.word == 8 { (8, 20) } else { (2, 12) };
        let count = self.read(at, count_len)?;
        let count = Some(self.uint(&count)).filter(|count| *count <= MAX_ENTRIES).ok_or(Stop::Whole)?;
        let (first, len) = (at + count_len, count * entry_len + self.word as u64);
        let table = self.read(first, len)?;
        let (entries, next) = table.split_at_checked(table.len() - self.word).ok_or(Stop::Whole)?;
        let entries = entries.chunks_exact(entry_len as usize).zip(0..);
        let entries = entries.filter_map(|(entry, i)| self.entry(entry, first + i * entry_len).transpose());
        Ok(Directory { at, table: at..first + len, entries: entries.collect::<Result<_, _>>()?, next: self.uint(next) })
    }

    /// The entry `bytes`, which are at `at`; `None` for one of an unknown field type, which readers
    /// pass over.
    fn entry(&self, bytes: &[u8], at: u64) -> Result<Option<Entry>, Stop> {
        let part = |start: usize, len: usize| bytes.get(start..start + len).map(|part| self.uint(part)).ok_or(Stop::Whole);
        // Two bytes each.
        let (tag, ty) = (part(0, 2)? as u16, part(2, 2)? as u16);
        let count = part(4, self.word)?;
        let len = type_size(ty).map(|size| count.checked_mul(size).ok_or(Stop::Whole)).transpose()?;
        // The resolution of a TIFF is read from the 8 bytes its entry points to, whatever its type says
        // ([`crate::ppi`]).
        if self.word == 4 && RESOLUTIONS.contains(&tag) && len.is_none_or(|len| len < 8) {
            return Err(Stop::Whole);
        }
        let Some(len) = len else { return Ok(None) };
        let word = self.word as u64;
        let start = if len <= word { at + 4 + word } else { part(4 + self.word, self.word)? };
        let values = start..start.checked_add(len).ok_or(Stop::Whole)?;
        Ok(Some(Entry { tag, ty, count, count_at: at + 4, values }))
    }

    /// Whether `entry` holds Photoshop layers that no reader of the file takes.
    fn is_large_layers(&self, entry: &Entry) -> bool {
        let bytes = matches!(entry.ty, 1 | 2 | 6 | 7);
        entry.tag == PHOTOSHOP_LAYERS && bytes && entry.count > MAX_LAYER_DATA as u64 && entry.values.end <= self.source.len()
    }

    /// Where the nonempty strips or tiles are. `None` if the tables don't tell or a span extends
    /// past the end of the file. Empty strips and tiles may point anywhere.
    fn pixels(&mut self, directory: &Directory) -> Result<Option<Vec<Span>>, Stop> {
        let table = |tag| directory.entry(tag);
        let (offsets, lengths) = match [table(273)?, table(279)?, table(324)?, table(325)?] {
            [Some(offsets), Some(lengths), None, None] | [None, None, Some(offsets), Some(lengths)] => (offsets, lengths),
            _ => return Ok(None),
        };
        if offsets.count != lengths.count {
            return Ok(None);
        }
        if !chunk_tables_fit(offsets.count) {
            return Err(Stop::Whole);
        }
        let (offsets, lengths) = (self.values(offsets, offsets.count)?, self.values(lengths, lengths.count)?);
        let end = self.source.len();
        let mut spans = Vec::new();
        for (at, len) in offsets.into_iter().zip(lengths).filter(|&(_, len)| len != 0) {
            let Some(stop) = at.checked_add(len).filter(|&stop| stop <= end) else { return Ok(None) };
            spans.push(at..stop);
        }
        Ok(Some(spans))
    }

    /// Whether the subfile types mark this as a page.
    fn is_page(&mut self, directory: &Directory) -> Result<bool, Stop> {
        let mut first = |tag| {
            let entry = directory.entries.iter().find(|entry| entry.tag == tag);
            let Some(entry) = entry.filter(|entry| entry.count > 0) else { return Ok(None) };
            let size = match entry.ty {
                1 => 1,
                3 => 2,
                4 | 13 => 4,
                16 | 18 => 8,
                _ => return Ok(None),
            };
            let bytes = self.read(entry.values.start, size)?;
            Ok::<_, Stop>(Some(self.uint(&bytes)))
        };
        Ok(first(254)?.unwrap_or(0) & 0b101 == 0 && first(255)? != Some(2))
    }

    /// Whether a document may keep the file for the image of `directory`, or readers may take pixels
    /// that its tables of strips and tiles don't list: a CMYK image, one that doesn't say what its
    /// colors are, and one of the old kind of JPEG compression.
    fn needs_whole_file(&mut self, directory: &Directory) -> Result<bool, Stop> {
        let mut single = |tag| match directory.entry(tag)? {
            Some(entry) if entry.count == 1 => Ok(self.values(entry, 1)?.first().copied()),
            Some(_) => Err(Stop::Whole),
            None => Ok(None),
        };
        let (photometric, compression) = (single(262)?, single(259)?);
        Ok(photometric.is_none_or(|kind| kind == 5) || compression == Some(6))
    }
}

/// `spans` in order, with those that overlap or touch as one, and without empty ones.
fn joined(mut spans: Vec<Span>) -> Vec<Span> {
    spans.retain(|span| !span.is_empty());
    spans.sort_unstable_by_key(|span| span.start);
    spans.dedup_by(|next, last| {
        let touches = next.start <= last.end;
        if touches {
            last.end = last.end.max(next.end);
        }
        touches
    });
    spans
}

/// The parts of `spans` that are in none of `taken`. Both are [`joined`], and so is the result.
fn without(spans: &[Span], taken: &[Span]) -> Vec<Span> {
    let mut left = vec![];
    let mut taken = taken.iter().peekable();
    for span in spans {
        let mut at = span.start;
        while let Some(next) = taken.peek().copied().filter(|next| next.start < span.end) {
            if next.start > at {
                left.push(at..next.start);
            }
            at = at.max(next.end);
            if next.end > span.end {
                // It may reach into the next one too.
                break;
            }
            taken.next();
        }
        if at < span.end {
            left.push(at..span.end);
        }
    }
    left
}

/// The bytes one value of field type `ty` takes; `None` for unknown types.
fn type_size(ty: u16) -> Option<u64> {
    match ty {
        1 | 2 | 6 | 7 => Some(1),
        3 | 8 => Some(2),
        4 | 9 | 11 | 13 => Some(4),
        5 | 10 | 12 | 16..=18 => Some(8),
        _ => None,
    }
}

/// Whether `span` has a byte of `spans`, which are [`joined`].
fn overlaps(spans: &[Span], span: &Span) -> bool {
    let next = spans.partition_point(|taken| taken.end <= span.start);
    spans.get(next).is_some_and(|taken| taken.start < span.end)
}

/// The spans of at least [`LEAST_GAP`] bytes.
fn wide(mut spans: Vec<Span>) -> Vec<Span> {
    spans.retain(|span| span.end - span.start >= LEAST_GAP);
    spans
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use super::*;
    use crate::cancel::{CancelToken, ProgressSink, scope};
    use crate::cmyk::{MAX_TIFF_CHUNKS, with_image_room};
    use crate::source::{OpenFile, with_free};

    /// One image of a [`tiff`]: its size, its kind (NewSubfileType), its PhotometricInterpretation
    /// and more entries of bytes.
    struct Page {
        side: u32,
        kind: u32,
        photometric: u32,
        more: Vec<(u16, Vec<u8>)>,
    }

    impl Page {
        fn gray(side: u32, kind: u32) -> Self {
            Self { side, kind, photometric: 1, more: vec![] }
        }

        fn len(&self) -> usize {
            (self.side * self.side) as usize
        }
    }

    /// A TIFF, or a BigTIFF, of square images of one strip and 8-bit samples. Image `i` has only the
    /// value `i + 1`. The strips come first, then the values and directories. Each image but the first
    /// is a SubIFD of the first one when `nested`, and otherwise the next one in the chain.
    fn tiff(pages: &[Page], big: bool, nested: bool) -> Vec<u8> {
        tiff_with_layout(pages, big, nested, true, false)
    }

    fn tiff_with_layout(pages: &[Page], big: bool, nested: bool, little: bool, tiled: bool) -> Vec<u8> {
        let short = |v: u16| if little { v.to_le_bytes() } else { v.to_be_bytes() };
        let long_bytes = |v: u32| if little { v.to_le_bytes() } else { v.to_be_bytes() };
        let word = |v: usize| match (big, little) {
            (false, _) => long_bytes(v as u32).to_vec(),
            (true, true) => (v as u64).to_le_bytes().to_vec(),
            (true, false) => (v as u64).to_be_bytes().to_vec(),
        };
        let header = match (big, little) {
            (false, true) => b"II*\0".to_vec(),
            (false, false) => b"MM\0*".to_vec(),
            (true, true) => b"II+\0\x08\0\0\0".to_vec(),
            (true, false) => b"MM\0+\0\x08\0\0".to_vec(),
        };
        let first_at = header.len();
        let mut file = [header, word(0)].concat();
        let mut strips = vec![];
        for (page, value) in pages.iter().zip(1u8..) {
            strips.push(file.len());
            file.resize(file.len() + page.len(), value);
        }
        let mut directories: Vec<usize> = vec![];
        // The last one first, so that the ones before can point to it.
        for (i, page) in pages.iter().enumerate().rev() {
            let long = |v: usize| (4u16, 1usize, long_bytes(v as u32).to_vec());
            let mut entries = vec![
                (254, long(page.kind as usize)),
                (256, long(page.side as usize)),
                (257, long(page.side as usize)),
                (258, long(8)),
                (259, long(1)),
                (262, long(page.photometric as usize)),
            ];
            if tiled {
                entries.extend([
                    (277, long(1)),
                    (322, long(page.side as usize)),
                    (323, long(page.side as usize)),
                    (324, long(strips[i])),
                    (325, long(page.len())),
                ]);
            } else {
                entries.extend([(273, long(strips[i])), (277, long(1)), (278, long(page.side as usize)), (279, long(page.len()))]);
            }
            if nested && i == 0 {
                let subs: Vec<u8> = directories.iter().rev().flat_map(|&at| long_bytes(at as u32)).collect();
                entries.push((330, (4, subs.len() / 4, subs)));
            }
            entries.extend(page.more.iter().map(|(tag, bytes)| (*tag, (7, bytes.len(), bytes.clone()))));
            let mut table = if big { word(entries.len()) } else { short(entries.len() as u16).to_vec() };
            for (tag, (ty, count, bytes)) in entries {
                table.extend([short(tag), short(ty)].concat());
                table.extend(word(count));
                let mut value = if bytes.len() <= word(0).len() { bytes } else { word(file.len()).into_iter().chain(bytes).collect() };
                let inline = value.len().min(word(0).len());
                file.extend(value.split_off(inline));
                value.resize(word(0).len(), 0);
                table.extend(value);
            }
            let next = if nested { 0 } else { directories.last().copied().unwrap_or(0) };
            table.extend(word(next));
            directories.push(file.len());
            file.extend(table);
        }
        let first = word(directories.last().copied().unwrap());
        file[first_at..first_at + first.len()].copy_from_slice(&first);
        file
    }

    /// [`shown_parts`] of a file on disk that has `bytes`.
    fn parts_of(bytes: &[u8]) -> Option<Vec<u8>> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("art.tif");
        std::fs::write(&path, bytes).unwrap();
        let file = OpenFile::open(&path).unwrap();
        let parts = shown_parts(Source::File(&file)).unwrap();
        assert!(!file.is_held_whole());
        parts
    }

    /// How many bytes of `parts` have the value that image `i` is made of.
    fn pixels_of(parts: &[u8], i: u8) -> usize {
        parts.iter().filter(|&&byte| byte == i + 1).count()
    }

    const SIDE: u32 = 400;

    #[test]
    fn file_backed_parts_require_memory_for_strip_tables_past_one_chunk() {
        let strips = (MAX_TIFF_CHUNKS + 1) as u32;
        let reduced = Page::gray(SIDE, 1);
        let omitted = 9..9 + reduced.len();
        let mut bytes = tiff(&[Page::gray(1, 0), reduced], false, false);
        let mut tables = Tables::of(Source::Borrowed(&bytes)).unwrap();
        let Ok(first) = tables.directory(tables.first) else { panic!("the first directory can't be read") };
        let Ok(Some(height)) = first.entry(257) else { panic!("missing image height") };
        let at = height.values.start as usize;
        bytes[at..at + 4].copy_from_slice(&strips.to_le_bytes());

        // Only the first strip is populated. The SHORT tables keep the fixture small.
        for (tag, first_value) in [(273, 8u16), (279, 1)] {
            let Ok(Some(entry)) = first.entry(tag) else { panic!("missing strip table {tag}") };
            let pointer = (bytes.len() as u32).to_le_bytes();
            let at = entry.count_at as usize;
            bytes[at - 2..at].copy_from_slice(&3u16.to_le_bytes());
            bytes[at..at + 4].copy_from_slice(&strips.to_le_bytes());
            bytes[at + 4..at + 8].copy_from_slice(&pointer);
            bytes.extend(first_value.to_le_bytes());
            bytes.resize(bytes.len() + 2 * (strips as usize - 1), 0);
        }

        assert!(with_free(Some(0), None, || parts_of(&bytes)).is_none());
        let parts = with_free(Some(u64::MAX), None, || parts_of(&bytes)).unwrap();
        bytes[omitted].fill(0);
        assert!(parts == bytes);
    }

    #[test]
    fn tiled_and_big_endian_files_leave_out_other_images() {
        let pages = [Page::gray(384, 0), Page::gray(384, 0)];
        let len = pages[0].len();
        for (little, tiled) in [(true, true), (false, false)] {
            let mut bytes = tiff_with_layout(&pages, false, false, little, tiled);
            let parts = parts_of(&bytes).unwrap();
            bytes[8 + len..8 + 2 * len].fill(0);
            assert_eq!(parts, bytes, "little endian: {little}, tiled: {tiled}");
        }
    }

    #[test]
    fn the_pixels_of_images_that_are_not_shown_are_left_out() {
        let len = (SIDE * SIDE) as usize;
        for (big, nested) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut bytes = tiff(&[Page::gray(SIDE, 0), Page::gray(SIDE, 1), Page::gray(SIDE, 0)], big, nested);
            let parts = parts_of(&bytes).unwrap();
            let shown = Tables::of(Source::Borrowed(&bytes)).unwrap().word * 2..;
            assert_eq!(parts.len(), bytes.len());
            assert_eq!(parts[shown.clone()][..len], bytes[shown.clone()][..len], "{big} {nested}: the image shown");
            assert!(parts[shown.start + len..][..2 * len].iter().all(|&byte| byte == 0), "{big} {nested}: the other images");
            // The rest of the file is the same.
            bytes[shown.start + len..][..2 * len].fill(0);
            assert!(parts == bytes, "{big} {nested}");
        }
    }

    #[test]
    fn a_reduced_copy_before_the_image_shown_is_left_out() {
        let bytes = tiff(&[Page::gray(SIDE, 1), Page::gray(SIDE, 0)], false, false);
        let parts = parts_of(&bytes).unwrap();
        assert_eq!(shown_page(&parts), shown_page(&bytes));
        assert!(pixels_of(&parts, 0) < 100, "{}", pixels_of(&parts, 0));
        assert!(pixels_of(&parts, 1) >= (SIDE * SIDE) as usize);
    }

    /// The parts of a TIFF keep the color space of the image shown after a reduced copy.
    #[test]
    fn the_parts_keep_the_exif_color_space_of_the_image_shown() {
        use crate::named_space::{NamedSpace, named_rgb_space};

        const EXIF: u16 = 34_665;
        for (reduced, shown) in [(1u16, 0xffff), (0xffff, 1)] {
            let pages = [1, 0].map(|kind| Page { more: vec![(EXIF, vec![0; 4])], ..Page::gray(SIDE, kind) });
            let mut bytes = tiff(&pages, false, false);
            let mut tables = Tables::of(Source::Borrowed(&bytes)).unwrap();
            let first = tables.directory(tables.first).ok().unwrap();
            let second = tables.directory(first.next).ok().unwrap();
            for (page, space) in [(first, reduced), (second, shown)] {
                let at = page.entry(EXIF).ok().flatten().unwrap().count_at as usize;
                let offset = bytes.len() as u32;
                bytes[at - 2..at].copy_from_slice(&4u16.to_le_bytes());
                bytes[at..at + 4].copy_from_slice(&1u32.to_le_bytes());
                bytes[at + 4..at + 8].copy_from_slice(&offset.to_le_bytes());
                bytes.extend(1u16.to_le_bytes());
                bytes.extend(40_961u16.to_le_bytes());
                bytes.extend(3u16.to_le_bytes());
                bytes.extend(1u32.to_le_bytes());
                bytes.extend(u32::from(space).to_le_bytes());
                bytes.extend(0u32.to_le_bytes());
            }
            let expected = (shown == 1).then_some(NamedSpace::Srgb);
            assert_eq!(named_rgb_space(&bytes), expected);
            assert_eq!(named_rgb_space(&parts_of(&bytes).unwrap()), expected);
        }
    }

    #[test]
    fn a_reduced_cmyk_copy_before_a_gray_image_is_left_out() {
        let cmyk = Page { photometric: 5, ..Page::gray(SIDE, 1) };
        let len = cmyk.len();
        let mut bytes = tiff(&[cmyk, Page::gray(SIDE, 0)], false, false);
        let parts = parts_of(&bytes).unwrap();
        bytes[8..8 + len].fill(0);
        assert!(parts == bytes);
    }

    #[test]
    fn small_images_and_a_file_of_one_image_are_read_in_full() {
        for pages in [vec![Page::gray(SIDE, 0)], vec![Page::gray(SIDE, 0), Page::gray(20, 1)]] {
            let bytes = tiff(&pages, false, false);
            assert_eq!(parts_of(&bytes), None);
        }
    }

    #[test]
    fn layers_past_the_limit_are_left_out_with_their_count() {
        let layered = |len: usize| {
            let page = Page { more: vec![(PHOTOSHOP_LAYERS, vec![200; len]), (37510, vec![0; 8])], ..Page::gray(SIDE, 0) };
            tiff(&[page], false, false)
        };
        let within = layered(MAX_LAYER_DATA);
        assert_eq!(parts_of(&within), None);

        let mut past = layered(MAX_LAYER_DATA + 1);
        let parts = parts_of(&past).unwrap();
        assert!(!parts.contains(&200));
        let mut tables = Tables::of(Source::Borrowed(&parts)).unwrap();
        let Ok(directories) = tables.directories() else { panic!("the directories can't be read") };
        let Ok(Some(layers)) = directories[0].entry(PHOTOSHOP_LAYERS) else { panic!("the entry is gone") };
        assert_eq!(layers.count, 0);
        let (image, _) = crate::decode::decode_image(craft_image_codecs::Format::Tiff, &parts, u64::MAX).unwrap();
        assert_eq!((image.width(), image.as_bytes()[0]), (SIDE, 1));

        // An out-of-line comment points to the layer count.
        let Ok(Some(comment)) = directories[0].entry(37510) else { panic!("the comment entry is gone") };
        let at = comment.count_at as usize + 4;
        let pointer: [u8; 4] = past[at..at + 4].try_into().unwrap();
        past[at..at + 4].copy_from_slice(&(layers.count_at as u32).to_le_bytes());
        assert_eq!(parts_of(&past), None);
        past[at..at + 4].copy_from_slice(&pointer);

        // The strip of a damaged file ends with the directory, whose count can't be changed then.
        let strip = (past.len() as u32 - SIDE * SIDE).to_le_bytes();
        let Ok(Some(offsets)) = directories[0].entry(273) else { panic!("the strip has no offset") };
        let at = offsets.values.start as usize;
        past[at..at + 4].copy_from_slice(&strip);
        assert_eq!(parts_of(&past), None);
    }

    #[test]
    fn a_layer_count_in_another_directory_is_read_whole() {
        let page = Page { more: vec![(PHOTOSHOP_LAYERS, vec![0; MAX_LAYER_DATA + 1])], ..Page::gray(20, 0) };
        let mut bytes = tiff(&[page], false, false);
        let next = bytes.len() - 4;
        let count = (next - 8) as u32;
        // The layer count starts a one-entry directory whose next offset is zero.
        bytes[next..next + 4].copy_from_slice(&count.to_le_bytes());
        bytes.extend([0; 6]);
        assert_eq!(parts_of(&bytes), None);
    }

    #[test]
    fn cmyk_files_damaged_files_and_files_in_memory_are_read_whole() {
        let cmyk = || Page { photometric: 5, ..Page::gray(SIDE, 0) };
        assert_eq!(parts_of(&tiff(&[cmyk(), Page::gray(SIDE, 0)], false, false)), None);
        assert_eq!(parts_of(&tiff(&[Page::gray(SIDE, 1), cmyk()], false, false)), None);
        let good = tiff(&[Page::gray(SIDE, 0), Page::gray(SIDE, 0)], false, false);
        assert_eq!(shown_parts(Source::Borrowed(&good)).unwrap(), None, "in memory");
        // The file ends in the first directory.
        assert_eq!(parts_of(&good[..good.len() - 8]), None);
        // The first directory is the last thing in the file, and its last word is the next offset.
        let mut lost = good.clone();
        let end = lost.len();
        lost[end - 4..].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(parts_of(&lost), None, "the next directory is past the end");
        assert_eq!(parts_of(b"II*\0"), None);
    }

    #[test]
    fn damaged_or_unusual_shown_image_entries_make_the_file_read_whole() {
        let good = tiff(&[Page::gray(SIDE, 0), Page::gray(SIDE, 0)], false, false);
        let mut tables = Tables::of(Source::Borrowed(&good)).unwrap();
        let Ok(first) = tables.directory(tables.first) else { panic!("the first directory can't be read") };
        let cases: [(_, _, _, &[u8]); 5] = [
            ("duplicate strip offsets", 278, 0, &273u16.to_le_bytes()),
            ("different table counts", 279, 4, &2u32.to_le_bytes()),
            ("no photometric interpretation", 262, 0, &263u16.to_le_bytes()),
            ("old JPEG compression", 259, 8, &6u32.to_le_bytes()),
            ("strip past the end", 279, 8, &(good.len() as u32 - 7).to_le_bytes()),
        ];
        assert_eq!(parts_of(&good).unwrap()[8 + (SIDE * SIDE) as usize], 0);
        for (name, tag, field, value) in cases {
            let Ok(Some(entry)) = first.entry(tag) else { panic!("missing tag {tag}") };
            let at = entry.count_at as usize - 4 + field;
            let mut bytes = good.clone();
            bytes[at..at + value.len()].copy_from_slice(value);
            assert_eq!(parts_of(&bytes), None, "{name}");
        }
    }

    #[test]
    fn an_unshown_image_with_a_strip_past_the_end_is_read_in_full() {
        let mut bytes = tiff(&[Page::gray(SIDE, 0), Page::gray(SIDE, 0)], false, false);
        let mut tables = Tables::of(Source::Borrowed(&bytes)).unwrap();
        let Ok(first) = tables.directory(tables.first) else { panic!("the first directory can't be read") };
        let Ok(second) = tables.directory(first.next) else { panic!("the second directory can't be read") };
        let Ok(Some(lengths)) = second.entry(279) else { panic!("the strip has no length") };
        let len = lengths.values.start as usize;
        bytes[len..len + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(parts_of(&bytes), None);

        let Ok(Some(offsets)) = second.entry(273) else { panic!("the strip has no offset") };
        let at = offsets.values.start as usize;
        bytes[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        bytes[len..len + 4].fill(0);
        let mut tables = Tables::of(Source::Borrowed(&bytes)).unwrap();
        assert_eq!(tables.pixels(&second).ok(), Some(Some(vec![])));
    }

    /// The resolution is read from where its entry points, here into the pixels of the second image.
    /// They are left out, but for the 8 bytes of an entry with the right type.
    #[test]
    fn a_resolution_of_an_unusual_type_makes_the_file_read_whole() {
        let mut page = Page::gray(SIDE, 0);
        page.more.push((282, vec![0; 4]));
        let mut bytes = tiff(&[page, Page::gray(SIDE, 0)], false, false);
        let mut tables = Tables::of(Source::Borrowed(&bytes)).unwrap();
        // Written as four bytes of no type, which is unusual too.
        assert!(matches!(tables.directory(tables.first), Err(Stop::Whole)));
        let mut entry = 282u16.to_le_bytes().to_vec();
        entry.extend([7, 0, 4, 0, 0, 0]);
        let at = bytes.windows(8).position(|word| word == entry).unwrap();
        let second = 8 + (SIDE * SIDE) as usize;
        // RATIONAL, LONG, and a type that no reader knows.
        for (ty, whole) in [(5u8, false), (4, true), (99, true)] {
            bytes[at + 2] = ty;
            bytes[at + 4..at + 8].copy_from_slice(&1u32.to_le_bytes());
            bytes[at + 8..at + 12].copy_from_slice(&(second as u32).to_le_bytes());
            let parts = parts_of(&bytes);
            let kept = parts.map(|parts| parts[second..second + 9].to_vec());
            assert_eq!(kept, (!whole).then(|| vec![2, 2, 2, 2, 2, 2, 2, 2, 0]), "type {ty}");
        }
    }

    /// Pixels that two images share, and a directory inside another image's pixels, are read.
    #[test]
    fn what_the_image_shown_shares_with_another_one_is_read() {
        let mut bytes = tiff(&[Page::gray(SIDE, 0), Page::gray(SIDE, 0)], false, false);
        // The second strip starts with the first and ends at the end of the file.
        let second = 8 + SIDE * SIDE;
        let at = bytes.windows(4).position(|word| word == second.to_le_bytes()).unwrap();
        bytes[at..at + 4].copy_from_slice(&8u32.to_le_bytes());
        // Its length is three entries of 12 bytes further on.
        let len = at + 36;
        assert_eq!(bytes[len..len + 4], (SIDE * SIDE).to_le_bytes());
        let length = bytes.len() as u32 - 8;
        bytes[len..len + 4].copy_from_slice(&length.to_le_bytes());
        let parts = parts_of(&bytes).unwrap();
        bytes[second as usize..(second + SIDE * SIDE) as usize].fill(0);
        assert!(parts == bytes);
    }

    #[test]
    fn a_buffer_allocation_failure_is_reported() {
        let bytes = tiff(&[Page::gray(20, 0)], false, false);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("art.tif");
        std::fs::write(&path, &bytes).unwrap();
        let file = OpenFile::open(&path).unwrap();
        let read = with_image_room(bytes.len() - 1, || shown_parts(Source::File(&file)));
        assert!(matches!(read, Err(SourceError::Memory)));
    }

    #[test]
    fn cancellation_and_file_changes_are_reported_during_a_read() {
        let bytes = tiff(&[Page::gray(2048, 0), Page::gray(SIDE, 0)], false, false);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("art.tif");
        std::fs::write(&path, &bytes).unwrap();

        let file = OpenFile::open(&path).unwrap();
        let token = CancelToken::new();
        let raised = token.clone();
        let sink: ProgressSink = std::rc::Rc::new(move |_, _, _| raised.cancel());
        let read = scope(&token, Some(sink), || shown_parts(Source::File(&file)));
        assert!(matches!(read, Err(SourceError::Cancelled)));

        let file = OpenFile::open(&path).unwrap();
        let source = Source::File(&file);
        let sink: ProgressSink = std::rc::Rc::new(move |_, _, _| {
            std::fs::File::options().write(true).open(&path).unwrap().set_len(2 << 20).unwrap();
        });
        let read = scope(&CancelToken::new(), Some(sink), || shown_parts(source));
        let result = read.and_then(|_| source.finish());
        assert!(matches!(result, Err(SourceError::Changed)));
    }

    #[test]
    fn spans_are_joined_and_taken_out_of_each_other() {
        assert_eq!(joined(vec![7..9, 0..2, 5..5, 2..4, 3..4, 8..12]), [0..4, 7..12]);
        assert_eq!(without(&[0..10, 20..30], &[2..4, 8..22, 25..26, 29..40]), [0..2, 4..8, 22..25, 26..29]);
        assert_eq!(without(&[5..10, 12..14], &[]), [5..10, 12..14]);
        assert_eq!(without(&[5..10, 12..14, 20..21], &[0..13, 20..30]), std::slice::from_ref(&(13..14)));
    }
}
