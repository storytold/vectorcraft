//! The panic hook (`logging`) appends each panic and its backtrace to `logs/crash-<days since
//! 1970>.log` as an entry headed `=== VectorCraft <version> (unix <seconds>)`. At launch, the app
//! reads previously unreported entries ([`find_previous`]) and logs that it found them. Once its
//! window is up, it shows a status notice and marks the entries reported ([`mark_reported`]). Help ›
//! Copy Troubleshooting Info copies those entries and the ones this session writes
//! ([`troubleshooting`]).
//!
//! When an entry would take the current file past 512 KiB, the hook renames it to
//! `crash-<days since 1970>.1.log`, replacing the previous rotated file. Files over the limit can
//! also be cut down to their latest entries. A file can grow past 512 KiB while another instance
//! renames or shortens a crash log. The reader checks both files and discards the older snapshot
//! if a rotation between reads yields two snapshots of the same file.
//!
//! [`MARK_FILE`] stores the day, file offset and fingerprint of the last reported entry
//! ([`Cursor`]). If a mark has no fingerprint and the read limit hides its offset in either file,
//! the day is reported again. With no mark, today's files and the preceding [`FIRST_LOOK_DAYS`]
//! days count. The notice reports recorded internal errors, including panics the app caught.
//! Crashes that end the process without a panic, such as some graphics driver faults, are absent.
//!
//! The reader takes up to the last [`MAX_TAIL_BYTES`] of each file of at most [`MAX_DAYS`] days.
//! If the limit cuts into unread text, the reader keeps any text before the first header as a
//! partial entry and marks its missing start. The report keeps the newest entries within
//! [`MAX_TEXT_BYTES`] of entry text. Panic messages in the crash log have the text they quoted
//! left out (`craft_platform::logs::crash`).

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{ErrorKind, Read as _, Seek as _, SeekFrom};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// The file in the log folder that holds the [`Cursor`] after the newest crash log entry reported,
/// as decimal `<day> <offset> <fingerprint>`, or `<day> <offset>` when there is no fingerprint.
pub const MARK_FILE: &str = "crash-reported.txt";
/// Without [`MARK_FILE`], the crash logs of the launch's day and this many days before it count.
pub const FIRST_LOOK_DAYS: u64 = 7;
/// The crash log files of at most this many days, the newest, are read.
const MAX_DAYS: usize = 8;
/// At most this many entries of the log folder are looked at for crash log files.
const MAX_SCANNED_ENTRIES: usize = 1024;
/// Of each crash log file, only this many bytes at its end are read.
pub const MAX_TAIL_BYTES: u64 = 256 * 1024;
/// The entries kept are cut to the newest ones that fit in this many bytes.
pub const MAX_TEXT_BYTES: usize = 64 * 1024;
/// The mark file is not read when it is larger than this.
const MAX_MARK_BYTES: u64 = 64;
/// Seconds in a day: crash log files are named by the day of their entries.
const DAY_SECS: u64 = 86_400;

/// A place in the crash log: the entries before it are those in the files of earlier days and the
/// ones up to an entry of `day`. The file with that entry can be renamed or cut later ([`place`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cursor {
    /// The day in the file's name, `crash-<day>.log` or `crash-<day>.1.log`.
    pub day: u64,
    /// Where the entry ended in its file; 0 is the start of the day.
    pub offset: u64,
    /// The fingerprint of the whole entry. `None` at the start of a day, in an older mark, or
    /// when the entry's header was before the bytes read.
    pub entry: Option<u64>,
}

/// What [`find_previous`] found at launch.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Previous {
    /// The entries after this were not reported by an earlier launch.
    pub since: Cursor,
    /// Those entries, oldest first; `None` when there are none.
    pub text: Option<String>,
    /// The cursor after the newest of them; [`MARK_FILE`] should hold it once they are reported.
    pub newest: Cursor,
    /// Whether [`MARK_FILE`] already holds [`Previous::newest`].
    marked: bool,
}

/// The day number in a crash log file's name, `crash-<day>.log` or `crash-<day>.1.log`.
fn day_of(name: &str) -> Option<u64> {
    let day = name.strip_prefix("crash-")?.strip_suffix(".log")?;
    let day = day.strip_suffix(".1").unwrap_or(day);
    if day.is_empty() || !day.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    day.parse().ok()
}

/// The time in an entry's header line, `=== <app> <version> (unix <seconds>)`.
fn header_secs(line: &str) -> Option<u64> {
    let rest = line.strip_prefix("=== ")?;
    let secs = rest.trim_end().strip_suffix(')')?.rsplit_once("(unix ")?.1;
    if secs.is_empty() || !secs.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    secs.parse().ok()
}

/// A stable 64-bit FNV-1a fingerprint of the entry bytes.
fn fingerprint(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3))
}

/// Returns the entries in file order. When `cut_start` is true, any text before the first header
/// becomes a marked partial entry. Otherwise, the parser skips that text.
fn entries(text: &str, cut_start: bool) -> Vec<String> {
    let mut found = Vec::new();
    let mut current: Option<String> = None;
    for (index, line) in text.split_inclusive('\n').enumerate() {
        if header_secs(line).is_some() {
            found.extend(current.take());
            current = Some(String::new());
        } else if cut_start && index == 0 {
            current = Some(String::from("[start cut: crash log read limit]\n"));
        }
        if let Some(entry) = &mut current {
            entry.push_str(line);
        }
    }
    found.extend(current);
    found
}

/// The last [`MAX_TAIL_BYTES`] of a crash log file.
struct Tail {
    bytes: Vec<u8>,
    /// Where `bytes` starts in the file.
    start: u64,
    /// The start index of each header line in `bytes`.
    headers: Vec<usize>,
}

impl Tail {
    fn new(bytes: Vec<u8>, start: u64) -> Self {
        let mut headers = Vec::new();
        let mut at = 0;
        for line in bytes.split_inclusive(|b| *b == b'\n') {
            if std::str::from_utf8(line).ok().and_then(header_secs).is_some() {
                headers.push(at);
            }
            at += line.len();
        }
        Self { bytes, start, headers }
    }

    /// The length of the file.
    fn len(&self) -> u64 {
        self.start + self.bytes.len() as u64
    }

    /// Whether the entry before `after` can end at its offset. With a fingerprint, compare the
    /// bytes from the preceding header to the offset. A header before the tail can still match.
    /// Without a fingerprint, accept a header start or the end of the file.
    fn ends_at(&self, after: Cursor) -> bool {
        let Some(offset) = after.offset.checked_sub(self.start).and_then(|n| usize::try_from(n).ok()) else {
            return false;
        };
        if offset > self.bytes.len() {
            return false;
        }
        let Some(entry) = after.entry else {
            return offset == self.bytes.len() || self.headers.contains(&offset);
        };
        let Some(&start) = self.headers.iter().rev().find(|&&at| at < offset) else {
            return self.start > 0;
        };
        self.bytes.get(start..offset).is_some_and(|bytes| fingerprint(bytes) == entry)
    }

    /// Where the last entry matching `after`'s fingerprint ends after the file's start was cut.
    fn end_after_cut(&self, after: Cursor) -> Option<u64> {
        let entry = after.entry?;
        let mut end = self.bytes.len();
        for &start in self.headers.iter().rev() {
            if self.bytes.get(start..end).is_some_and(|bytes| fingerprint(bytes) == entry) {
                return Some(self.start + end as u64);
            }
            end = start;
        }
        None
    }

    /// The bytes from a file offset within the tail.
    fn bytes_from(&self, offset: u64) -> Option<&[u8]> {
        let index = usize::try_from(offset.checked_sub(self.start)?).ok()?;
        self.bytes.get(index..)
    }

    /// The entries from `from` in the file. The first one is marked when the tail starts after `from`.
    fn entries_from(&self, from: u64) -> Vec<String> {
        let unread = self.bytes_from(from.max(self.start)).unwrap_or_default();
        entries(&String::from_utf8_lossy(unread), self.start > from)
    }
}

/// Reads the tail of the file at `path`; `None` when there is no such file.
fn read_tail(path: &Path) -> std::io::Result<Option<Tail>> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let metadata = file.metadata()?;
    if metadata.is_dir() {
        return Err(ErrorKind::IsADirectory.into());
    }
    let start = metadata.len().saturating_sub(MAX_TAIL_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(metadata.len() - start).read_to_end(&mut bytes)?;
    Ok(Some(Tail::new(bytes, start)))
}

/// Finds the mark among a day's `files` (oldest first). Renaming preserves the offset, while
/// cutting the start can leave only the fingerprint to match. When both files match, prefer the
/// older file so unread entries are kept. Return `None` if no file matches, or if the mark lacks a
/// fingerprint and its offset is before a readable tail.
fn place(files: &[std::io::Result<Option<Tail>>], after: Cursor) -> Option<(usize, u64)> {
    let tails = || files.iter().enumerate().filter_map(|(i, file)| Some((i, file.as_ref().ok()?.as_ref()?)));
    if after.entry.is_none() && tails().any(|(_, tail)| tail.start > after.offset) {
        return None;
    }
    let same_offset = tails().find(|(_, tail)| tail.ends_at(after)).map(|(i, _)| (i, after.offset));
    same_offset.or_else(|| tails().find_map(|(i, tail)| Some((i, tail.end_after_cut(after)?))))
}

/// Whether to discard the current snapshot after a rotation between reads. Starting at the
/// later tail offset, a nonempty suffix of the current tail must prefix the rotated tail.
/// An empty current snapshot can always be discarded.
fn superseded(current: &Tail, earlier: Option<&Tail>) -> bool {
    current.bytes.is_empty()
        || earlier.is_some_and(|earlier| {
            let start = current.start.max(earlier.start);
            current
                .bytes_from(start)
                .zip(earlier.bytes_from(start))
                .is_some_and(|(current, earlier)| !current.is_empty() && earlier.starts_with(current))
        })
}

/// The files of `after`'s day that have entries after it, oldest first, each with where those
/// start, and whether every file of the day could be read. The files from the first unreadable one
/// on are left out, and so are all of them when `after` can be in the unreadable one.
fn unread_of_day(dir: &Path, after: Cursor) -> (Vec<(Tail, u64)>, bool) {
    // Read the active file first so its entries are still seen if it rotates between reads.
    let current = read_tail(&dir.join(format!("crash-{}.log", after.day)));
    let earlier = read_tail(&dir.join(format!("crash-{}.1.log", after.day)));
    let current = match current {
        Ok(Some(tail)) if superseded(&tail, earlier.as_ref().ok().and_then(Option::as_ref)) => Ok(None),
        current => current,
    };
    let files = [earlier, current];
    let (first, from) = match place(&files, after) {
        _ if after.offset == 0 => (0, 0),
        Some(place) => place,
        None if files.iter().any(Result::is_err) => return (Vec::new(), false),
        None => (0, 0),
    };
    let mut unread = Vec::new();
    for (i, file) in files.into_iter().enumerate().skip(first) {
        match file {
            Ok(Some(tail)) => unread.push((tail, if i == first { from } else { 0 })),
            Ok(None) => {}
            Err(_) => return (unread, false),
        }
    }
    (unread, true)
}

/// The crash log entries in `dir` after `after`, oldest first, with the cursor after the newest.
/// Returns `None` when there are no entries. Reading stops at the first unreadable file, leaving
/// it and later files for another launch.
fn collect(dir: &Path, after: Cursor) -> Option<(String, Cursor)> {
    let days: BTreeSet<u64> = std::fs::read_dir(dir)
        .ok()?
        .take(MAX_SCANNED_ENTRIES)
        .filter_map(Result::ok)
        .filter_map(|e| day_of(e.file_name().to_str()?))
        .filter(|day| *day >= after.day)
        .collect();
    let skip = days.len().saturating_sub(MAX_DAYS);
    let mut found = Vec::new();
    let mut newest = after;
    for day in days.into_iter().skip(skip) {
        let start = if day == after.day { after } else { Cursor { day, ..Cursor::default() } };
        let (unread, complete) = unread_of_day(dir, start);
        for (tail, from) in &unread {
            let entries = tail.entries_from(*from);
            if entries.is_empty() {
                continue;
            }
            found.extend(entries);
            let entry = tail.headers.last().and_then(|&start| tail.bytes.get(start..)).map(fingerprint);
            newest = Cursor { day, offset: tail.len(), entry };
        }
        if !complete {
            break;
        }
    }
    // The newest entries that fit; an entry that alone is too large is cut at its end.
    let mut kept = Vec::new();
    let mut size = 0;
    for entry in found.into_iter().rev() {
        if size + entry.len() > MAX_TEXT_BYTES {
            if kept.is_empty() {
                let end = entry.floor_char_boundary(MAX_TEXT_BYTES);
                kept.push(format!("{}\n[cut at {MAX_TEXT_BYTES} bytes]\n", entry.get(..end)?));
            }
            break;
        }
        size += entry.len();
        kept.push(entry);
    }
    if kept.is_empty() {
        return None;
    }
    kept.reverse();
    Some((kept.concat(), newest))
}

/// The crash log entries in `dir` after `after`, oldest first; `None` when there are none.
pub fn entries_since(dir: &Path, after: Cursor) -> Option<String> {
    collect(dir, after).map(|(text, _)| text)
}

/// The part of Help › Copy Troubleshooting Info about the crash log: the entries in `dir` after
/// `after`, which are the ones the launch found and the ones this session wrote.
pub fn troubleshooting(dir: Option<&Path>, after: Cursor) -> String {
    let found = dir.and_then(|dir| entries_since(dir, after));
    format!("\nCrash log entries from earlier sessions not reported before, and from this session:\n{}", found.as_deref().unwrap_or("none\n"))
}

/// The cursor [`MARK_FILE`] in `dir` holds; `None` when it is missing, too large or not two or three
/// numbers. Older marks have no fingerprint.
fn read_mark(dir: &Path) -> Option<Cursor> {
    let mut file = File::open(dir.join(MARK_FILE)).ok()?;
    if file.metadata().ok()?.len() > MAX_MARK_BYTES {
        return None;
    }
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    let numbers: Vec<u64> = text.split_whitespace().map(|number| number.parse().ok()).collect::<Option<_>>()?;
    match numbers[..] {
        [day, offset] => Some(Cursor { day, offset, entry: None }),
        [day, offset, entry] => Some(Cursor { day, offset, entry: Some(entry) }),
        _ => None,
    }
}

/// At launch, `now` seconds after 1970: the crash log entries in `dir` that no earlier launch
/// reported. Nothing is written: [`mark_reported`] does that once the user was told.
pub fn find_previous(dir: &Path, now: u64) -> Previous {
    let mark = read_mark(dir);
    let since = mark.unwrap_or(Cursor { day: (now / DAY_SECS).saturating_sub(FIRST_LOOK_DAYS), ..Cursor::default() });
    match collect(dir, since) {
        Some((text, newest)) => Previous { since, text: Some(text), newest, marked: mark == Some(newest) },
        None => Previous { since, text: None, newest: since, marked: mark.is_some() },
    }
}

/// Write `previous`'s newest cursor to [`MARK_FILE`] in `dir`, so later launches do not report its
/// entries again; a failure to write it goes to the log.
pub fn mark_reported(dir: &Path, previous: &Previous) {
    if previous.marked {
        return;
    }
    let Cursor { day, offset, entry } = previous.newest;
    let text = entry.map_or_else(|| format!("{day} {offset}\n"), |entry| format!("{day} {offset} {entry}\n"));
    if let Err(e) = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(dir.join(MARK_FILE), text)) {
        log::warn!("couldn't write {MARK_FILE}: {e}");
    }
}

/// [`find_previous`] at launch, at `now`, for the log folder `dir`, and a line in the log when it
/// found entries. Without a log folder there is no crash log, and nothing is read.
pub fn at_launch(dir: Option<&Path>, now: SystemTime) -> Previous {
    let now = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let Some(dir) = dir else {
        let since = Cursor { day: now / DAY_SECS, ..Cursor::default() };
        return Previous { since, text: None, newest: since, marked: true };
    };
    let previous = find_previous(dir, now);
    if previous.text.is_some() {
        log::warn!("the crash log has entries no earlier launch reported; Help › Copy Troubleshooting Info copies them");
    }
    previous
}

#[cfg(test)]
mod tests;
