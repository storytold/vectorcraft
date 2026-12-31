//! The part of a PDF file on disk that an import of some of its pages reads ([`excerpt`]).
//!
//! The cross-reference sections at the end of a file say where its objects are, so the file is read by
//! ranges: the sections, the start of each object, then the objects to keep. The excerpt is a PDF of
//! its own with every object the file has in use under its own number. What it leaves out is the data
//! of the images that no page asked for reaches, and what the file no longer uses, such as the
//! objects of earlier revisions and those that a later revision frees. The dictionaries of those
//! images stay, because the import looks for inks and color profiles in all of the file.
//!
//! Only a file that keeps to the rules is read this way. For any other one, the caller reads the whole
//! file, which the reader can repair.

use std::borrow::Borrow;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Read as _;
use std::rc::Rc;

use vectorcraft_doc::cancel;
use vectorcraft_doc::source::{Source, SourceError};

use crate::encrypt::{Lexer, Obj, Tok, int};
use crate::lab_spot::rfind;
use crate::streams::MAX_DECODED;

#[cfg(test)]
mod tests;

/// A shorter file is read whole: the pieces of it would take as long.
const MIN_FILE: u64 = 1 << 20;

/// An image with less data than this stays in the excerpt.
const MIN_LEFT_OUT: u64 = 1 << 10;

/// The end of the file that holds its last `startxref`.
const TAIL: u64 = 1 << 10;

/// The bytes read first of an object or a section. More are read when it doesn't end within them.
/// Few, because they are read of every image, also of those left out.
const HEAD: u64 = 1 << 10;

/// The most bytes that a cross-reference table, or an object without its stream data, may take.
const MAX_HEAD: u64 = 32 << 20;

/// The most cross-reference sections followed.
const MAX_SECTIONS: usize = 256;

/// The most rows all cross-reference sections may declare, including free entries.
const MAX_ENTRIES: usize = 1 << 20;

/// The rows read between two looks at whether the read is canceled.
const ROW_CHECK_INTERVAL: usize = 4096;

/// The deepest page tree read.
const MAX_TREE_DEPTH: usize = 64;

/// The most pages and nodes of a page tree. The reader gives up on a tree of 100,000 and looks for pages
/// another way.
const MAX_TREE: usize = 50_000;

/// The length of an entry of a cross-reference table.
const ROW: usize = 20;

/// Why there is no excerpt.
#[derive(Debug)]
enum Stop {
    /// The file has to be read whole.
    Whole,
    /// The file can't be read.
    Source(SourceError),
}

impl From<SourceError> for Stop {
    fn from(e: SourceError) -> Self {
        Self::Source(e)
    }
}

impl From<cancel::Cancelled> for Stop {
    fn from(e: cancel::Cancelled) -> Self {
        Self::Source(e.into())
    }
}

type Step<T> = Result<T, Stop>;

/// The part of the PDF `file` that an import of the pages `pick` gives reads, as a PDF of its own with
/// all the pages. `pick` takes the page count and gives the zero-based indexes to import.
///
/// `Ok(None)` requests a whole-file read when `pick` returns `None` or an index past the last page,
/// the file is encrypted, damaged or short, or the excerpt would leave out less than an eighth.
/// `Err` reports a source error and should be returned to the caller.
/// The caller calls [`Source::finish`] before using the bytes to check whether the file changed.
pub fn excerpt(file: Source<'_>, pick: impl FnOnce(usize) -> Option<Vec<usize>>) -> Result<Option<Vec<u8>>, SourceError> {
    let excerpt = match read(file, pick) {
        Ok(bytes) => Some(bytes),
        Err(Stop::Whole) => None,
        Err(Stop::Source(e)) => return Err(e),
    };
    cancel::check()?;
    Ok(excerpt)
}

fn read(file: Source<'_>, pick: impl FnOnce(usize) -> Option<Vec<usize>>) -> Step<Vec<u8>> {
    let version = version(file).filter(|_| file.len() >= MIN_FILE).ok_or(Stop::Whole)?;
    let table = Table::read(file, MAX_ENTRIES)?;
    let (mut objects, mut bodies) = (HashMap::new(), vec![]);
    for (&number, &place) in &table.places {
        let Place::At { offset, generation } = place else { continue };
        let (object, body, limit) = Body::at(file, &table, (number, generation), offset)?;
        objects.insert(number, object);
        bodies.push((body, limit));
    }
    unpack(file, &table, &bodies, &mut objects)?;
    let mut kept = vec![];
    let images = images_drawn(&table, &objects, pick)?;
    for (row, (body, limit)) in bodies.into_iter().enumerate() {
        check_row(row)?;
        let end = body.end(file, limit, &table, &objects)?;
        let left_out = match body.stream {
            Some(stream) if stream.image && !images.contains(&body.number) && stream.length(&table, &objects)? >= MIN_LEFT_OUT => Some(stream),
            _ => None,
        };
        kept.push(Kept { number: body.number, start: body.start, end, left_out });
    }
    kept.sort_by_key(|k| k.start);
    write(file, version, &table, &kept, &objects)
}

/// Counts the pages of a PDF by reading its cross-reference table, catalog, and page tree.
/// Returns `Ok(None)` if the file is encrypted or its structure cannot be read.
/// The caller checks for changes with [`Source::finish`] before using the count.
pub fn page_count(file: Source<'_>) -> Result<Option<usize>, SourceError> {
    let count = match count_pages(file) {
        Ok(count) => Some(count),
        Err(Stop::Whole) => None,
        Err(Stop::Source(e)) => return Err(e),
    };
    cancel::check()?;
    Ok(count)
}

/// Reads the header bytes that identify a PDF and give its version.
fn version(file: Source<'_>) -> Option<&[u8]> {
    file.head().get(..8).filter(|head| head.starts_with(b"%PDF-"))
}

fn count_pages(file: Source<'_>) -> Step<usize> {
    version(file).ok_or(Stop::Whole)?;
    let table = Table::read(file, MAX_ENTRIES)?;
    let mut objects = PageObjects { file, table: &table, packs: HashMap::new(), room: MAX_DECODED, list_room: MAX_DECODED };
    let catalog = objects.get(table.root)?;
    let (tree, 0) = catalog.pages.ok_or(Stop::Whole)? else { return Err(Stop::Whole) };
    Ok(pages(tree, |number| objects.get((number, 0)).map(|object| object.kind))?.len())
}

/// `len` bytes at `at`.
fn bytes_at(file: Source<'_>, at: u64, len: u64) -> Step<Vec<u8>> {
    file.read_at(at, len)?.ok_or(Stop::Whole)
}

/// Stops a canceled read, at every [`ROW_CHECK_INTERVAL`]th row.
fn check_row(row: usize) -> Step<()> {
    if row.is_multiple_of(ROW_CHECK_INTERVAL) {
        cancel::check()?;
    }
    Ok(())
}

/// What `parse` makes of the bytes from `at` on, given more of them, up to `limit`, until it is `Some`.
fn grown<T>(file: Source<'_>, at: u64, limit: u64, parse: impl Fn(&[u8]) -> Option<Step<T>>) -> Step<T> {
    let room = limit.checked_sub(at).ok_or(Stop::Whole)?.min(MAX_HEAD);
    let mut size = HEAD.min(room);
    loop {
        if let Some(found) = parse(&bytes_at(file, at, size)?) {
            return found;
        }
        if size == room {
            return Err(Stop::Whole);
        }
        size = size.saturating_mul(8).min(room);
    }
}

/// Where an object is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// In the file.
    At { offset: u64, generation: u16 },
    /// In an object stream, by its index there.
    In { stream: u32, index: u32 },
}

/// An object's number and generation.
type Id = (u32, u16);

/// The entries of a trailer that are used.
#[derive(Clone, Copy)]
struct Trailer {
    root: Id,
    info: Option<Id>,
    previous: Option<u64>,
}

impl Trailer {
    /// `None` for one that is damaged, and for that of an encrypted file or of one whose table has a
    /// stream beside it.
    fn of(dict: &Obj<'_>) -> Option<Self> {
        if repeats(dict, &[b"Root", b"Info", b"Prev", b"Encrypt", b"XRefStm", b"Size"])
            || dict.get(b"Encrypt").is_some()
            || dict.get(b"XRefStm").is_some()
        {
            return None;
        }
        let info = match dict.get(b"Info") {
            Some(_) => Some(reference(dict, b"Info")?),
            None => None,
        };
        let previous = match dict.get(b"Prev") {
            Some(Obj::Int { value, .. }) => Some(u64::try_from(*value).ok()?),
            Some(_) => return None,
            None => None,
        };
        Some(Self { root: reference(dict, b"Root")?, info, previous })
    }
}

/// The object that the entry `key` of `dict` refers to.
fn reference(dict: &Obj<'_>, key: &[u8]) -> Option<Id> {
    match dict.get(key) {
        Some(Obj::Ref(number, generation)) => Some((*number, *generation)),
        _ => None,
    }
}

/// Whether `dict` repeats or escapes any of `keys`. Readers differ on which value counts.
fn repeats(dict: &Obj<'_>, keys: &[&[u8]]) -> bool {
    let Obj::Dict { entries, .. } = dict else { return false };
    keys.iter().any(|key| entries.iter().filter(|(k, _)| k == key).count() > 1)
        || entries.iter().any(|(key, _)| key.contains(&b'#') && unescape_key(key).is_some_and(|key| keys.contains(&key.as_slice())))
}

/// The bytes of a dictionary key after decoding its hexadecimal name escapes.
fn unescape_key(mut key: &[u8]) -> Option<Vec<u8>> {
    let mut decoded = Vec::new();
    while let Some((&byte, rest)) = key.split_first() {
        if byte == b'#' {
            let [high, low, rest @ ..] = rest else { return None };
            let high = char::from(*high).to_digit(16)? as u8;
            let low = char::from(*low).to_digit(16)? as u8;
            decoded.push((high << 4) | low);
            key = rest;
        } else {
            decoded.push(byte);
            key = rest;
        }
    }
    Some(decoded)
}

/// One cross-reference section: the objects in use it places, those it frees, and its trailer.
struct Section {
    places: Vec<(u32, Place)>,
    /// The numbers that are free from this section on, whatever the older ones say.
    free: Vec<u32>,
    trailer: Trailer,
    /// The rows that the older sections may still have.
    rows_left: usize,
}

/// The cross-reference sections of a file as one.
struct Table {
    places: BTreeMap<u32, Place>,
    /// Where the objects and the sections start, and where the file ends.
    bounds: BTreeSet<u64>,
    root: Id,
    info: Option<Id>,
}

impl Table {
    fn read(file: Source<'_>, mut rows_left: usize) -> Step<Self> {
        let len = file.len();
        let mut at = last_section(file)?;
        let (mut places, mut bounds) = (BTreeMap::new(), BTreeSet::from([len]));
        let mut newest = None;
        // The numbers that a section read so far frees. An older section places them in vain.
        let mut freed = HashSet::new();
        for _ in 0..MAX_SECTIONS {
            if at >= len || !bounds.insert(at) {
                return Err(Stop::Whole);
            }
            let Section { places: own, free, trailer, rows_left: remaining } = section(file, at, rows_left)?;
            rows_left = remaining;
            let mut listed = HashSet::new();
            for (row, (number, place)) in own.into_iter().enumerate() {
                check_row(row)?;
                // Readers differ on which entry of a number counts.
                if !listed.insert(number) {
                    return Err(Stop::Whole);
                }
                if freed.contains(&number) {
                    continue;
                }
                let known = *places.entry(number).or_insert(place);
                // The reader takes two generations of one number for two objects.
                if generation(known) != generation(place) {
                    return Err(Stop::Whole);
                }
            }
            freed.extend(free.into_iter().filter(|number| !places.contains_key(number)));
            let Trailer { root, info, .. } = *newest.get_or_insert(trailer);
            let Some(previous) = trailer.previous else {
                let offsets = places.values().filter_map(|place| match place {
                    Place::At { offset, .. } => Some(*offset),
                    Place::In { .. } => None,
                });
                bounds.extend(offsets);
                // An offset past the end of the file.
                if bounds.last() != Some(&len) {
                    return Err(Stop::Whole);
                }
                return Ok(Self { places, bounds, root, info });
            };
            at = previous;
        }
        Err(Stop::Whole)
    }

    /// Whether the object `id` is in the table.
    fn has(&self, (number, own): Id) -> bool {
        self.places.get(&number).is_some_and(|place| generation(*place) == own)
    }
}

fn generation(place: Place) -> u16 {
    match place {
        Place::At { generation, .. } => generation,
        Place::In { .. } => 0,
    }
}

/// The offset of the newest section, which the last `startxref` gives. Nothing but `%%EOF` may follow.
fn last_section(file: Source<'_>) -> Step<u64> {
    let len = file.len().min(TAIL);
    let tail = bytes_at(file, file.len() - len, len)?;
    let read = || {
        let mut lx = Lexer::at(&tail, rfind(&tail, b"startxref")? + 9);
        let Some((Tok::Word(at), _, end)) = lx.next() else { return None };
        let end_mark = tail.get(end..)?.trim_ascii() == b"%%EOF";
        u64::try_from(int(at)?).ok().filter(|_| end_mark)
    };
    read().ok_or(Stop::Whole)
}

/// The section at `at`: a table, or a stream.
fn section(file: Source<'_>, at: u64, rows_left: usize) -> Step<Section> {
    let len = file.len();
    if bytes_at(file, at, 4.min(len - at))? == b"xref" {
        return grown(file, at, len, |bytes| table_section(bytes, rows_left));
    }
    let (layout, data, length, coding) = grown(file, at, len, |bytes| {
        let mut lx = Lexer::at(bytes, 0);
        lx.header()?;
        let dict = lx.object(0)?;
        let stream = StreamAt::read(bytes, &mut lx, &dict, at)?;
        // The dictionary is complete, so more bytes change nothing about it.
        let parts = || {
            let Length::Is(length) = stream.length else { return None };
            Some((Layout::of(&dict)?, stream.data, length, Coding::of(&dict)?))
        };
        Some(parts().ok_or(Stop::Whole))
    })?;
    let remaining = layout.rows_left(rows_left)?;
    let limit = layout.decoded_limit(coding, rows_left - remaining)?;
    layout.section(&coding.decoded(file, data, length, limit)?, remaining)
}

/// The cross-reference table that starts `bytes`, whose entries take [`ROW`] bytes each.
/// `None` when more bytes are needed.
fn table_section(bytes: &[u8], mut rows_left: usize) -> Option<Step<Section>> {
    let mut lx = Lexer::at(bytes, 4);
    let number = |lx: &mut Lexer<'_>| match lx.next()? {
        (Tok::Word(w), start, end) => Some((u64::try_from(int(w)?).ok()?, start, end - start)),
        _ => None,
    };
    let (mut places, mut free) = (vec![], vec![]);
    let mut listed_end = 0;
    loop {
        let mut look = lx.clone();
        if let (Tok::Word(b"trailer"), ..) = look.next()? {
            let dict = look.object(0)?;
            let trailer =
                dict.get(b"Size").and_then(whole_number).filter(|size| *size > 0 && u64::from(*size) >= listed_end).and_then(|_| Trailer::of(&dict));
            return Some(trailer.map(|trailer| Section { places, free, trailer, rows_left }).ok_or(Stop::Whole));
        }
        let (first, count) = (number(&mut lx)?.0, number(&mut lx)?.0);
        let Some(remaining) = usize::try_from(count).ok().and_then(|count| rows_left.checked_sub(count)) else {
            return Some(Err(Stop::Whole));
        };
        rows_left = remaining;
        listed_end = listed_end.max(first.saturating_add(count));
        let mut row = None;
        for (index, i) in (0..count).enumerate() {
            if let Err(e) = check_row(index) {
                return Some(Err(e));
            }
            let (offset, start, digits) = number(&mut lx)?;
            let (own, _, own_digits) = number(&mut lx)?;
            if (digits, own_digits) != (10, 5) || row.is_some_and(|row| row != start) {
                // A number is only cut short in an entry that the bytes don't hold in full.
                return (start + ROW <= bytes.len()).then_some(Err(Stop::Whole));
            }
            row = Some(start + ROW);
            match lx.next()?.0 {
                Tok::Word(b"n") => {
                    let number = u32::try_from(first.checked_add(i)?).ok()?;
                    places.push((number, Place::At { offset, generation: u16::try_from(own).ok()? }));
                }
                // A number past the largest one is no object's.
                Tok::Word(b"f") => free.extend(first.checked_add(i).and_then(|number| u32::try_from(number).ok())),
                _ => return None,
            }
        }
    }
}

/// How the data of a cross-reference stream is laid out, with its trailer.
struct Layout {
    widths: [usize; 3],
    /// The first number and the count of each run of objects.
    runs: Vec<(u32, u32)>,
    trailer: Trailer,
}

impl Layout {
    fn of(dict: &Obj<'_>) -> Option<Self> {
        if !is_named(dict, b"Type", b"XRef") || repeats(dict, &[b"Type", b"Length", b"W", b"Index"]) {
            return None;
        }
        let numbers = |key: &[u8]| match dict.get(key) {
            Some(Obj::Array(items)) => items.iter().map(whole_number).collect::<Option<Vec<u32>>>(),
            _ => None,
        };
        let widths = numbers(b"W")?.into_iter().map(|w| usize::try_from(w).ok().filter(|w| *w <= 4)).collect::<Option<Vec<_>>>()?;
        let size = dict.get(b"Size").and_then(whole_number).filter(|size| *size > 0)?;
        let runs = match dict.get(b"Index") {
            Some(_) => {
                let index = numbers(b"Index")?;
                let (pairs, rest) = index.as_chunks::<2>();
                if !rest.is_empty() {
                    return None;
                }
                pairs.iter().map(|&[first, count]| (first, count)).collect()
            }
            None => vec![(0, size)],
        };
        if runs.iter().any(|&(first, count)| first.checked_add(count).is_none_or(|end| end > size)) {
            return None;
        }
        Some(Self { widths: widths.try_into().ok()?, runs, trailer: Trailer::of(dict)? })
    }

    /// The row budget left after counting the rows of this stream.
    fn rows_left(&self, mut rows_left: usize) -> Step<usize> {
        for (row, &(_, count)) in self.runs.iter().enumerate() {
            check_row(row)?;
            let count = usize::try_from(count).map_err(|_| Stop::Whole)?;
            rows_left = rows_left.checked_sub(count).ok_or(Stop::Whole)?;
        }
        Ok(rows_left)
    }

    /// The bytes the declared rows need before removing any predictor bytes.
    fn decoded_limit(&self, coding: Coding, rows: usize) -> Step<usize> {
        let width: usize = self.widths.iter().sum();
        if width == 0 || coding.row.is_some_and(|row| row != width) {
            return Err(Stop::Whole);
        }
        rows.checked_mul(width + usize::from(coding.row.is_some())).ok_or(Stop::Whole)
    }

    /// The section that `data` holds, decoded.
    fn section(self, mut data: &[u8], rows_left: usize) -> Step<Section> {
        let Self { widths: [kind_width, second_width, third_width], runs, trailer } = self;
        let (mut places, mut free) = (vec![], vec![]);
        for (first, count) in runs {
            for (row, i) in (0..count).enumerate() {
                check_row(row)?;
                let mut field = |width: usize| -> Step<u32> {
                    let (own, rest) = data.split_at_checked(width).ok_or(Stop::Whole)?;
                    data = rest;
                    Ok(own.iter().fold(0u32, |v, b| (v << 8) | u32::from(*b)))
                };
                let [kind, second, third] = [field(kind_width)?, field(second_width)?, field(third_width)?];
                let number = first.checked_add(i).ok_or(Stop::Whole)?;
                match if kind_width == 0 { 1 } else { kind } {
                    0 => free.push(number),
                    1 => places.push((number, Place::At { offset: second.into(), generation: u16::try_from(third).map_err(|_| Stop::Whole)? })),
                    2 => places.push((number, Place::In { stream: second, index: third })),
                    _ => return Err(Stop::Whole),
                }
            }
        }
        if !data.is_empty() {
            return Err(Stop::Whole);
        }
        Ok(Section { places, free, trailer, rows_left })
    }
}

/// Whether the entry `key` of `dict` is the name `name`.
fn is_named(dict: &Obj<'_>, key: &[u8], name: &[u8]) -> bool {
    dict.name(key) == Some(name)
}

/// `value` when it is a whole number that is not negative.
fn whole_number(value: &Obj<'_>) -> Option<u32> {
    match value {
        Obj::Int { value, .. } => u32::try_from(*value).ok(),
        _ => None,
    }
}

/// How a stream that the file's structure needs is encoded.
#[derive(Clone, Copy)]
struct Coding {
    flate: bool,
    /// The bytes of a row, when a PNG predictor was applied to each.
    row: Option<usize>,
}

impl Coding {
    /// `None` for an encoding that isn't read here.
    fn of(dict: &Obj<'_>) -> Option<Self> {
        if repeats(dict, &[b"Filter", b"DecodeParms", b"F", b"DP"]) || dict.get(b"F").is_some() || dict.get(b"DP").is_some() {
            return None;
        }
        let flate = is_named(dict, b"Filter", b"FlateDecode");
        if !flate && dict.get(b"Filter").is_some() {
            return None;
        }
        let row = match dict.get(b"DecodeParms") {
            None => None,
            Some(parms @ Obj::Dict { .. }) if !repeats(parms, &[b"Predictor", b"Colors", b"BitsPerComponent", b"Columns"]) => {
                let number = |key: &[u8], default| parms.get(key).map_or(Some(default), whole_number);
                match (number(b"Predictor", 1)?, number(b"Colors", 1)?, number(b"BitsPerComponent", 8)?) {
                    (1, ..) => None,
                    (10..=15, 1, 8) => Some(usize::try_from(number(b"Columns", 1)?).ok().filter(|n| *n > 0)?),
                    _ => return None,
                }
            }
            Some(_) => return None,
        };
        Some(Self { flate, row }).filter(|coding| coding.flate || coding.row.is_none())
    }

    /// The `len` bytes of stream data at `at`, decoded within `limit` bytes.
    fn decoded(self, file: Source<'_>, at: u64, len: u64, limit: usize) -> Step<Vec<u8>> {
        if len > MAX_DECODED as u64 || (!self.flate && len > limit as u64) {
            return Err(Stop::Whole);
        }
        let data = bytes_at(file, at, len)?;
        cancel::check()?;
        if !self.flate {
            return Ok(data);
        }
        let out = inflate(&data, limit)?;
        match self.row {
            Some(row) => without_predictor(&out, row),
            None => Ok(out),
        }
    }
}

/// Inflates a complete zlib stream in chunks, up to `limit` bytes.
fn inflate(data: &[u8], limit: usize) -> Step<Vec<u8>> {
    let mut decoder = flate2::Decompress::new(true);
    let mut chunk = [0; 32 << 10];
    let mut out = vec![];
    loop {
        let used = decoder.total_in() as usize;
        let input = data.get(used..used.saturating_add(chunk.len()).min(data.len())).ok_or(Stop::Whole)?;
        // With no room left, the decoder can still finish reading the trailer.
        let room = limit.saturating_sub(out.len()).min(chunk.len());
        let output = chunk.get_mut(..room).ok_or(Stop::Whole)?;
        let status = decoder.decompress(input, output, flate2::FlushDecompress::None);
        cancel::check()?;
        let status = status.map_err(|_| Stop::Whole)?;
        let end = decoder.total_out() as usize;
        let written = output.get(..end.saturating_sub(out.len())).ok_or(Stop::Whole)?;
        out.extend_from_slice(written);
        if status == flate2::Status::StreamEnd {
            return Ok(out);
        }
        if written.is_empty() && used == decoder.total_in() as usize {
            return Err(Stop::Whole);
        }
    }
}

/// `data` without the PNG predictor of its rows of `row` bytes, each after a byte that names its filter.
fn without_predictor(data: &[u8], row: usize) -> Step<Vec<u8>> {
    if data.len() <= row {
        return Err(Stop::Whole);
    }
    let mut above = vec![0u8; row];
    let mut out = Vec::with_capacity(data.len());
    for (index, line) in data.chunks(row + 1).enumerate() {
        check_row(index)?;
        let (filter, line) = line.split_first().ok_or(Stop::Whole)?;
        if line.len() != row {
            return Err(Stop::Whole);
        }
        let (mut left, mut corner) = (0u8, 0u8);
        for (byte, up) in line.iter().zip(&mut above) {
            let guess = match filter {
                0 => 0,
                1 => left,
                2 => *up,
                3 => left.midpoint(*up),
                4 => paeth(left, *up, corner),
                _ => return Err(Stop::Whole),
            };
            corner = *up;
            left = byte.wrapping_add(guess);
            *up = left;
        }
        out.extend_from_slice(&above);
    }
    Ok(out)
}

/// The Paeth predictor of PNG: whichever of the three is nearest to `left + up - corner`.
fn paeth(left: u8, up: u8, corner: u8) -> u8 {
    let [a, b, c] = [left, up, corner].map(i32::from);
    let near = |v: i32| (a + b - c - v).abs();
    if near(a) <= near(b) && near(a) <= near(c) {
        left
    } else if near(b) <= near(c) {
        up
    } else {
        corner
    }
}

/// What an object is for the walk of the file.
#[derive(Clone, Debug)]
enum Kind {
    Page,
    /// A node of the page tree and the pages or nodes under it.
    Tree(Rc<[u32]>),
    Number(u64),
    Other,
}

/// An object as the walk of the file needs it. Copies share its lists.
#[derive(Clone, Debug)]
struct Object {
    kind: Kind,
    /// What its `Pages` refers to: the root of the page tree, for the catalog.
    pages: Option<Id>,
    /// The objects it refers to.
    refs: Rc<[u32]>,
}

impl Object {
    /// `None` for a dictionary whose meaning isn't clear.
    fn of(value: &Obj<'_>) -> Option<Self> {
        if repeats(value, &[b"Type", b"Subtype", b"Pages", b"Kids", b"Length"]) {
            return None;
        }
        let kind = match (value, value.name(b"Type")) {
            (Obj::Int { value, .. }, _) => u64::try_from(*value).map_or(Kind::Other, Kind::Number),
            (_, Some(b"Page")) => Kind::Page,
            (_, Some(b"Pages")) => {
                let Some(Obj::Array(kids)) = value.get(b"Kids") else { return None };
                let kid = |kid: &Obj<'_>| match kid {
                    Obj::Ref(number, 0) => Some(*number),
                    _ => None,
                };
                Kind::Tree(kids.iter().map(kid).collect::<Option<_>>()?)
            }
            _ => Kind::Other,
        };
        let mut refs = vec![];
        value.refs(&[], &mut refs);
        Some(Self { kind, pages: reference(value, b"Pages"), refs: refs.into() })
    }

    /// The bytes of its lists.
    fn list_bytes(&self) -> usize {
        let kids = if let Kind::Tree(kids) = &self.kind { size_of_val(&**kids) } else { 0 };
        size_of_val(&*self.refs).saturating_add(kids)
    }
}

type Objects = HashMap<u32, Object>;

/// The references of `objects`, each list once: the objects at one offset of an object stream share theirs.
fn reference_lists(objects: &Objects) -> impl Iterator<Item = &[u32]> {
    let mut seen = HashSet::new();
    objects.values().map(|object| &*object.refs).filter(move |refs| seen.insert(refs.as_ptr()))
}

/// The objects read from an object stream, by their offsets in it.
type AtOffsets = HashMap<usize, Object>;

/// The length of a stream, or the object that gives it.
#[derive(Clone, Copy)]
enum Length {
    Is(u64),
    Of(Id),
}

/// A stream in the file, by offsets from the start of the file.
#[derive(Clone, Copy)]
struct StreamAt {
    length: Length,
    /// Where the value of the dictionary's `Length` is.
    length_at: (u64, u64),
    /// Where the dictionary ends.
    dict_end: u64,
    data: u64,
    image: bool,
}

impl StreamAt {
    /// The stream whose dictionary `dict` the lexer `lx` has just read from `bytes`, which start at
    /// `base`. `None` when no stream follows.
    fn read(bytes: &[u8], lx: &mut Lexer<'_>, dict: &Obj<'_>, base: u64) -> Option<Self> {
        let Obj::Dict { start, end: dict_end, .. } = dict else { return None };
        let Some((Tok::Word(b"stream"), _, end)) = lx.next() else { return None };
        let data = match bytes.get(end..)? {
            [b'\n', ..] => end + 1,
            [b'\r', b'\n', ..] => end + 2,
            _ => return None,
        };
        let length = match dict.get(b"Length")? {
            Obj::Int { value, .. } => Length::Is(u64::try_from(*value).ok()?),
            Obj::Ref(number, generation) => Length::Of((*number, *generation)),
            _ => return None,
        };
        let (from, to) = value_span(bytes, *start, b"Length")?;
        let at = |offset: usize| base.checked_add(offset as u64);
        Some(Self { length, length_at: (at(from)?, at(to)?), dict_end: at(*dict_end)?, data: at(data)?, image: is_named(dict, b"Subtype", b"Image") })
    }

    fn length(&self, table: &Table, objects: &Objects) -> Step<u64> {
        match self.length {
            Length::Is(length) => Ok(length),
            Length::Of(id) if table.has(id) => match objects.get(&id.0) {
                Some(Object { kind: Kind::Number(length), .. }) => Ok(*length),
                _ => Err(Stop::Whole),
            },
            Length::Of(_) => Err(Stop::Whole),
        }
    }

    /// Checks the closing keywords at the end of the stream and returns the end of the object.
    fn end(&self, file: Source<'_>, limit: u64, length: u64) -> Step<u64> {
        let end = self.data.checked_add(length).filter(|end| *end < limit).ok_or(Stop::Whole)?;
        let after = bytes_at(file, end, (limit - end).min(64))?;
        let mut lx = Lexer::at(&after, 0);
        match (lx.next(), lx.next()) {
            (Some((Tok::Word(b"endstream"), ..)), Some((Tok::Word(b"endobj"), _, len))) => Ok(end + len as u64),
            _ => Err(Stop::Whole),
        }
    }
}

/// Where the value of `key` is in the dictionary that starts at `at`.
fn value_span(bytes: &[u8], at: usize, key: &[u8]) -> Option<(usize, usize)> {
    let mut lx = Lexer::at(bytes, at);
    let (Tok::DictOpen, ..) = lx.next()? else { return None };
    loop {
        let (Tok::Name(name), ..) = lx.next()? else { return None };
        let start = lx.clone().next()?.1;
        lx.object(1)?;
        if name == key {
            return Some((start, lx.pos()));
        }
    }
}

/// How the objects in an object stream are found.
#[derive(Clone, Copy)]
struct Pack {
    count: usize,
    first: usize,
    coding: Coding,
}

impl Pack {
    fn of(dict: &Obj<'_>) -> Option<Self> {
        if !is_named(dict, b"Type", b"ObjStm") || repeats(dict, &[b"N", b"First"]) {
            return None;
        }
        let number = |key: &[u8]| dict.get(key).and_then(whole_number).and_then(|n| usize::try_from(n).ok());
        Some(Self { count: number(b"N")?, first: number(b"First")?, coding: Coding::of(dict)? })
    }

    /// Reads the object numbers and offsets from the decoded stream.
    fn index(self, data: &[u8]) -> Step<Vec<(i64, usize)>> {
        let mut lx = Lexer::at(data.get(..self.first).ok_or(Stop::Whole)?, 0);
        let mut word = || match lx.next()? {
            (Tok::Word(w), ..) => int(w),
            _ => None,
        };
        let mut index = vec![];
        for row in 0..self.count {
            check_row(row)?;
            let number = word().ok_or(Stop::Whole)?;
            let offset = word().and_then(|offset| usize::try_from(offset).ok()).ok_or(Stop::Whole)?;
            index.push((number, offset));
        }
        Ok(index)
    }

    /// Reads one object at its index and verifies its number. An offset that `read` holds isn't read again,
    /// however many numbers name it. One whose lists take more than the `room` left isn't held: every number
    /// can have an offset of its own that leads to one long object.
    fn object(self, data: &[u8], index: &[(i64, usize)], number: u32, at: u32, (read, room): (&mut AtOffsets, &mut usize)) -> Option<Object> {
        let &(own, offset) = index.get(usize::try_from(at).ok()?)?;
        if own != i64::from(number) {
            return None;
        }
        if let Some(object) = read.get(&offset) {
            return Some(object.clone());
        }
        let object = Object::of(&Lexer::at(data, self.first.checked_add(offset)?).object(0)?)?;
        if let Some(left) = room.checked_sub(object.list_bytes()) {
            *room = left;
            read.insert(offset, object.clone());
        }
        Some(object)
    }

    /// Reads the objects `wanted`, by number and index, from the decoded stream.
    fn objects(self, data: &[u8], wanted: &[(u32, u32)]) -> Step<Vec<(u32, Object)>> {
        let index = self.index(data)?;
        // The caller keeps all of these objects.
        let (mut read, mut room) = (AtOffsets::new(), usize::MAX);
        wanted
            .iter()
            .enumerate()
            .map(|(row, &(number, at))| {
                check_row(row)?;
                self.object(data, &index, number, at, (&mut read, &mut room)).map(|object| (number, object)).ok_or(Stop::Whole)
            })
            .collect()
    }
}

/// An object of its own in the file, as its first bytes show it.
struct Body {
    number: u32,
    generation: u16,
    start: u64,
    /// The end of an object without a stream.
    end: Option<u64>,
    stream: Option<StreamAt>,
    pack: Option<Pack>,
}

impl Body {
    /// Reads an object at its cross-reference offset and verifies its identity.
    fn at(file: Source<'_>, table: &Table, id: Id, offset: u64) -> Step<(Object, Self, u64)> {
        let limit = table.bounds.range(offset.saturating_add(1)..).next().copied().ok_or(Stop::Whole)?;
        let (object, body) = grown(file, offset, limit, |bytes| Self::read(bytes, offset))?;
        if (body.number, body.generation) != id {
            return Err(Stop::Whole);
        }
        Ok((object, body, limit))
    }

    /// The object that starts `bytes`, which are those at `start`. `None` when more of them are needed.
    fn read(bytes: &[u8], start: u64) -> Option<Step<(Object, Self)>> {
        let mut lx = Lexer::at(bytes, 0);
        let (number, generation) = lx.header()?;
        let value = lx.object(0)?;
        let next = lx.clone().next()?;
        let Some(object) = Object::of(&value) else { return Some(Err(Stop::Whole)) };
        let body = Self { number, generation, start, end: None, stream: None, pack: None };
        if let (Tok::Word(b"endobj"), _, end) = next {
            return Some(Ok((object, Self { end: Some(start.checked_add(end as u64)?), ..body })));
        }
        let stream = StreamAt::read(bytes, &mut lx, &value, start)?;
        Some(Ok((object, Self { stream: Some(stream), pack: Pack::of(&value), ..body })))
    }

    /// Where the object ends, at most at `limit`: after its `endobj`, which has to be where the length of
    /// its stream says.
    fn end(&self, file: Source<'_>, limit: u64, table: &Table, objects: &Objects) -> Step<u64> {
        let Some(stream) = &self.stream else { return self.end.ok_or(Stop::Whole) };
        stream.end(file, limit, stream.length(table, objects)?)
    }
}

/// A decoded object stream and its index for later lookups.
struct DecodedPack {
    pack: Pack,
    data: Vec<u8>,
    index: Vec<(i64, usize)>,
    /// The objects looked up so far.
    read: AtOffsets,
}

impl DecodedPack {
    fn object(&mut self, number: u32, at: u32, room: &mut usize) -> Option<Object> {
        self.pack.object(&self.data, &self.index, number, at, (&mut self.read, room))
    }
}

/// Reads the objects requested by the page tree walk and caches their decoded streams.
struct PageObjects<'a, 't> {
    file: Source<'a>,
    table: &'t Table,
    packs: HashMap<u32, DecodedPack>,
    /// This limits how many more decoded stream bytes the cache can hold.
    room: usize,
    /// The bytes that the lists of the objects held for all the streams may still take.
    list_room: usize,
}

impl PageObjects<'_, '_> {
    fn get(&mut self, (number, own): Id) -> Step<Object> {
        match self.table.places.get(&number).copied() {
            Some(Place::At { offset, generation }) if generation == own => self.plain((number, own), offset),
            Some(Place::In { stream, index }) if own == 0 => self.packed(stream, number, index),
            _ => Err(Stop::Whole),
        }
    }

    /// Reads an object that has no stream data.
    fn plain(&self, id: Id, offset: u64) -> Step<Object> {
        let (object, body, _) = Body::at(self.file, self.table, id, offset)?;
        body.end.map(|_| object).ok_or(Stop::Whole)
    }

    fn packed(&mut self, stream: u32, number: u32, index: u32) -> Step<Object> {
        let decoded = match self.packs.entry(stream) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let decoded = Self::decode(self.file, self.table, stream, self.room)?;
                self.room -= decoded.data.len();
                entry.insert(decoded)
            }
        };
        decoded.object(number, index, &mut self.list_room).ok_or(Stop::Whole)
    }

    /// Reads the stream and its length object when the length is indirect.
    fn decode(file: Source<'_>, table: &Table, number: u32, room: usize) -> Step<DecodedPack> {
        let Some(&Place::At { offset, generation: 0 }) = table.places.get(&number) else { return Err(Stop::Whole) };
        let (_, body, limit) = Body::at(file, table, (number, 0), offset)?;
        let (Some(stream), Some(pack)) = (body.stream, body.pack) else { return Err(Stop::Whole) };
        let length = match stream.length {
            Length::Is(length) => length,
            Length::Of(id) => Self::pack_length(file, table, id)?,
        };
        stream.end(file, limit, length)?;
        let data = pack.coding.decoded(file, stream.data, length, room)?;
        let index = pack.index(&data)?;
        Ok(DecodedPack { pack, data, index, read: AtOffsets::new() })
    }

    /// Reads the integer object that gives an object stream's length.
    fn pack_length(file: Source<'_>, table: &Table, (number, own): Id) -> Step<u64> {
        let Some(&Place::At { offset, generation }) = table.places.get(&number) else { return Err(Stop::Whole) };
        if generation != own {
            return Err(Stop::Whole);
        }
        let (object, body, _) = Body::at(file, table, (number, own), offset)?;
        match (object.kind, body.end) {
            (Kind::Number(length), Some(_)) => Ok(length),
            _ => Err(Stop::Whole),
        }
    }
}

/// Adds the objects of the object streams among `bodies` to `objects`.
fn unpack(file: Source<'_>, table: &Table, bodies: &[(Body, u64)], objects: &mut Objects) -> Step<()> {
    let mut packed: BTreeMap<u32, Vec<(u32, u32)>> = BTreeMap::new();
    for (row, (&number, &place)) in table.places.iter().enumerate() {
        check_row(row)?;
        if let Place::In { stream, index } = place {
            packed.entry(stream).or_default().push((number, index));
        }
    }
    for (row, (body, limit)) in bodies.iter().enumerate() {
        check_row(row)?;
        let Some(wanted) = packed.remove(&body.number) else { continue };
        let (Some(stream), Some(pack), 0) = (&body.stream, body.pack, body.generation) else { return Err(Stop::Whole) };
        let length = stream.length(table, objects)?;
        if length > limit.saturating_sub(stream.data) {
            return Err(Stop::Whole);
        }
        let data = pack.coding.decoded(file, stream.data, length, MAX_DECODED)?;
        for (row, (number, object)) in pack.objects(&data, &wanted)?.into_iter().enumerate() {
            check_row(row)?;
            objects.insert(number, object);
        }
    }
    // An object stream that is not in the file.
    if packed.is_empty() { Ok(()) } else { Err(Stop::Whole) }
}

/// The objects reached from the catalog and the file's information without the pages that `pick` leaves
/// out: every image that is not among them is drawn by none of the pages picked.
fn images_drawn(table: &Table, objects: &Objects, pick: impl FnOnce(usize) -> Option<Vec<usize>>) -> Step<HashSet<u32>> {
    if ![Some(table.root), table.info].into_iter().flatten().all(|id| table.has(id)) {
        return Err(Stop::Whole);
    }
    let (tree, 0) = objects.get(&table.root.0).and_then(|object| object.pages).ok_or(Stop::Whole)? else { return Err(Stop::Whole) };
    let pages = pages(tree, |number| objects.get(&number).filter(|_| table.has((number, 0))).map(|object| &object.kind).ok_or(Stop::Whole))?;
    let picked = pick(pages.len()).ok_or(Stop::Whole)?;
    let mut selected = HashSet::new();
    for (row, index) in picked.into_iter().enumerate() {
        check_row(row)?;
        selected.insert(*pages.get(index).ok_or(Stop::Whole)?);
    }
    let mut left_out = HashSet::new();
    for (row, page) in pages.into_iter().enumerate() {
        check_row(row)?;
        if !selected.contains(&page) {
            left_out.insert(page);
        }
    }
    // The objects at one offset of an object stream share their references, which are followed once.
    let (mut reached, mut followed) = (HashSet::new(), HashSet::new());
    let mut next: Vec<u32> = [Some(table.root), table.info].into_iter().flatten().map(|(number, _)| number).collect();
    let mut row = 0;
    while let Some(number) = next.pop() {
        check_row(row)?;
        row += 1;
        if left_out.contains(&number) || !reached.insert(number) {
            continue;
        }
        if let Some(object) = objects.get(&number)
            && followed.insert(object.refs.as_ptr())
        {
            for refs in object.refs.chunks(ROW_CHECK_INTERVAL) {
                cancel::check()?;
                next.extend_from_slice(refs);
            }
        }
    }
    Ok(reached)
}

/// The pages in order. Requests a whole-file read when the page tree is invalid.
fn pages<K: Borrow<Kind>>(tree: u32, mut kind: impl FnMut(u32) -> Step<K>) -> Step<Vec<u32>> {
    let (mut pages, mut seen) = (vec![], HashSet::from([tree]));
    let mut open = vec![vec![tree]];
    let mut row = 0;
    while let Some(level) = open.last_mut() {
        let Some(number) = level.pop() else {
            open.pop();
            continue;
        };
        check_row(row)?;
        row += 1;
        match kind(number)?.borrow() {
            Kind::Page if number != tree => pages.push(number),
            Kind::Tree(kids) if open.len() < MAX_TREE_DEPTH && kids.len() <= MAX_TREE - seen.len() => {
                let mut level = Vec::with_capacity(kids.len());
                for (row, &kid) in kids.iter().rev().enumerate() {
                    check_row(row)?;
                    if !seen.insert(kid) {
                        return Err(Stop::Whole);
                    }
                    level.push(kid);
                }
                open.push(level);
            }
            _ => return Err(Stop::Whole),
        }
    }
    (!pages.is_empty()).then_some(pages).ok_or(Stop::Whole)
}

/// An object of the excerpt, by its offsets in the file.
struct Kept {
    number: u32,
    start: u64,
    end: u64,
    /// The stream whose data stays out.
    left_out: Option<StreamAt>,
}

/// What stands for the data of a stream that is left out, after its dictionary.
const NO_DATA: &[u8] = b"\nstream\n\nendstream\nendobj";

impl Kept {
    /// The bytes it takes in the excerpt.
    fn len(&self) -> u64 {
        let own = match &self.left_out {
            // `0` stands for the length.
            Some(s) => (s.dict_end - self.start) - (s.length_at.1 - s.length_at.0) + 1 + NO_DATA.len() as u64,
            None => self.end.saturating_sub(self.start),
        };
        own.saturating_add(1)
    }
}

/// The excerpt with the objects `kept`, using at least PDF 1.5 for its cross-reference stream.
fn write(file: Source<'_>, version: &[u8], table: &Table, kept: &[Kept], objects: &Objects) -> Step<Vec<u8>> {
    let version = if matches!(version, [b'%', b'P', b'D', b'F', b'-', b'1', b'.', b'0'..=b'4']) { &b"%PDF-1.5"[..] } else { version };
    let marker = b"\n%\xE2\xE3\xCF\xD3\n";
    let mut start = (version.len() + marker.len()) as u64;
    let mut offsets = HashMap::new();
    // The reader takes 32-bit offsets from a cross-reference stream.
    for (row, object) in kept.iter().enumerate() {
        check_row(row)?;
        offsets.insert(object.number, u32::try_from(start).map_err(|_| Stop::Whole)?);
        start = start.saturating_add(object.len());
    }
    let tail = write_table(table, offsets, objects, u32::try_from(start).map_err(|_| Stop::Whole)?).ok_or(Stop::Whole)?;
    let size = start + tail.len() as u64;
    let len = file.len();
    if size > len - len / 8 {
        return Err(Stop::Whole);
    }
    let mut out = Vec::new();
    let room = usize::try_from(size).map_err(|_| Stop::Whole)?;
    out.try_reserve_exact(room).map_err(|_| SourceError::Memory)?;
    out.extend_from_slice(version);
    out.extend_from_slice(marker);
    for object in kept {
        match &object.left_out {
            Some(stream) => {
                copy(file, object.start, stream.length_at.0, &mut out)?;
                out.push(b'0');
                copy(file, stream.length_at.1, stream.dict_end, &mut out)?;
                out.extend_from_slice(NO_DATA);
            }
            None => copy(file, object.start, object.end, &mut out)?,
        }
        out.push(b'\n');
    }
    out.extend_from_slice(&tail);
    Ok(out)
}

/// Adds the bytes `from..to` of `file` to `out`.
fn copy(file: Source<'_>, from: u64, to: u64, out: &mut Vec<u8>) -> Step<()> {
    let len = to.checked_sub(from).ok_or(Stop::Whole)?;
    let read = file.reader(from).take(len).read_to_end(out).map_err(SourceError::from)?;
    if read as u64 == len { Ok(()) } else { Err(Stop::Whole) }
}

/// The excerpt's cross-reference stream at `start`, with its objects at `offsets`.
fn write_table(table: &Table, mut offsets: HashMap<u32, u32>, objects: &Objects, start: u32) -> Option<Vec<u8>> {
    let refs = reference_lists(objects).flatten().copied();
    let own = refs.chain(table.places.keys().next_back().copied()).max()?.checked_add(1)?;
    let size = own.checked_add(1).filter(|size| i32::try_from(*size).is_ok())?;
    offsets.insert(own, start);
    let mut places = table.places.clone();
    places.insert(own, Place::At { offset: 0, generation: 0 });
    let (mut rows, mut runs): (Vec<u8>, Vec<(u32, u32)>) = (vec![], vec![]);
    for (number, place) in places {
        let (kind, second, third) = match place {
            Place::At { generation, .. } => (1, *offsets.get(&number)?, u32::from(generation)),
            Place::In { stream, index } => (2, stream, index),
        };
        rows.push(kind);
        rows.extend_from_slice(&second.to_be_bytes());
        rows.extend_from_slice(&third.to_be_bytes());
        match runs.last_mut() {
            Some((first, count)) if first.checked_add(*count) == Some(number) => *count += 1,
            _ => runs.push((number, 1)),
        }
    }
    let index = runs.iter().map(|(first, count)| format!("{first} {count}")).collect::<Vec<_>>().join(" ");
    let info = table.info.map_or_else(String::new, |(number, generation)| format!("/Info {number} {generation} R"));
    let (root, root_generation) = table.root;
    let len = rows.len();
    let mut out =
        format!("{own} 0 obj\n<</Type/XRef/Size {size}/W[1 4 4]/Index[{index}]/Root {root} {root_generation} R{info}/Length {len}>>\nstream\n")
            .into_bytes();
    out.extend_from_slice(&rows);
    out.extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{start}\n%%EOF\n").as_bytes());
    Some(out)
}
