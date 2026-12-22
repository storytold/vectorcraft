//! Crash log entries at the next launch. The panic hook (`logging`) appends each panic, with its
//! backtrace, to `logs/crash-<days since 1970>.log` as an entry headed `=== VectorCraft <version>
//! (unix <seconds>)`. At launch the app reads the entries that no earlier launch reported
//! ([`find_previous`]) and logs that there were some. Once its window is up it says so in the status
//! bar and marks them reported ([`mark_reported`]). Help › Copy Troubleshooting Info copies them
//! with the entries this session writes ([`troubleshooting`]).
//!
//! Where the reported entries end is kept in [`MARK_FILE`] in the log folder as a day file and a
//! length in it ([`Cursor`]). With no such file, the files of the last [`FIRST_LOOK_DAYS`] days
//! count. A panic the app caught and showed as an error is in the crash log too, so the notice says
//! an internal error was recorded, not that the app closed. A crash that ends the process without a
//! panic (a fault in a graphics driver) is not in the crash log.
//!
//! The reader takes up to the last [`MAX_TAIL_BYTES`] of each of at most [`MAX_FILES`] files.
//! If the limit cuts into unread text, the reader keeps any text before the first header as a
//! partial entry and marks its missing start. The report keeps the newest entries within
//! [`MAX_TEXT_BYTES`] of entry text. Panic messages in the crash log have the text they quoted
//! left out (`craft_platform::logs::crash`).

use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// The file in the log folder that holds the [`Cursor`] after the newest crash log entry reported,
/// as `<day> <length>`.
pub const MARK_FILE: &str = "crash-reported.txt";
/// Without [`MARK_FILE`], the crash logs of the launch's day and this many days before it count.
pub const FIRST_LOOK_DAYS: u64 = 7;
/// At most this many crash log files, the newest, are read.
const MAX_FILES: usize = 8;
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
/// first `offset` bytes of the file of `day`. The hook only appends to a file.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cursor {
    /// The day in the file's name, `crash-<day>.log`.
    pub day: u64,
    /// A length in that file. A file shorter than this was replaced, and is read from its start.
    pub offset: u64,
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

/// The day number in a crash log file's name, `crash-<day>.log`.
fn day_of(name: &str) -> Option<u64> {
    let day = name.strip_prefix("crash-")?.strip_suffix(".log")?;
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

/// Reads from `from` in the file at `path`, or from the beginning if the file is shorter.
/// Returns the text, the file length, and whether the [`MAX_TAIL_BYTES`] limit skipped unread
/// bytes. Returns `None` if the file cannot be read.
fn read_from(path: &Path, from: u64) -> Option<(String, u64, bool)> {
    let mut file = File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if metadata.is_dir() {
        return None;
    }
    let len = metadata.len();
    let from = if from > len { 0 } else { from };
    let start = from.max(len.saturating_sub(MAX_TAIL_BYTES));
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.take(len - start).read_to_end(&mut bytes).ok()?;
    Some((String::from_utf8_lossy(&bytes).into_owned(), len, start > from))
}

/// The crash log entries in `dir` after `after`, oldest first, with the cursor after the newest;
/// `None` when there are none. Files from days before `after` are not read.
/// Reading stops at the first file that cannot be read, leaving it and later files for a later launch.
fn collect(dir: &Path, after: Cursor) -> Option<(String, Cursor)> {
    let mut files: Vec<(u64, std::path::PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .take(MAX_SCANNED_ENTRIES)
        .filter_map(Result::ok)
        .filter_map(|e| Some((day_of(e.file_name().to_str()?)?, e.path())))
        .filter(|(day, _)| *day >= after.day)
        .collect();
    files.sort();
    let skip = files.len().saturating_sub(MAX_FILES);
    let mut found = Vec::new();
    let mut newest = after;
    for (day, path) in files.iter().skip(skip) {
        let from = if *day == after.day { after.offset } else { 0 };
        let Some((text, len, cut_start)) = read_from(path, from) else { break };
        found.extend(entries(&text, cut_start));
        newest = Cursor { day: *day, offset: len };
    }
    // The newest entries that fit; an entry that alone is too large is cut at its end.
    let mut kept = Vec::new();
    let mut size = 0;
    for entry in found.into_iter().rev() {
        if size + entry.len() > MAX_TEXT_BYTES {
            if kept.is_empty() {
                let mut end = MAX_TEXT_BYTES;
                while !entry.is_char_boundary(end) {
                    end -= 1;
                }
                kept.push(format!("{}\n[cut at {MAX_TEXT_BYTES} bytes]\n", &entry[..end]));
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

/// The cursor [`MARK_FILE`] in `dir` holds; `None` when it is missing, too large or not two numbers.
fn read_mark(dir: &Path) -> Option<Cursor> {
    let mut file = File::open(dir.join(MARK_FILE)).ok()?;
    if file.metadata().ok()?.len() > MAX_MARK_BYTES {
        return None;
    }
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    let (day, offset) = text.trim().split_once(' ')?;
    Some(Cursor { day: day.parse().ok()?, offset: offset.parse().ok()? })
}

/// At launch, `now` seconds after 1970: the crash log entries in `dir` that no earlier launch
/// reported. Nothing is written: [`mark_reported`] does that once the user was told.
pub fn find_previous(dir: &Path, now: u64) -> Previous {
    let mark = read_mark(dir);
    let since = mark.unwrap_or(Cursor { day: (now / DAY_SECS).saturating_sub(FIRST_LOOK_DAYS), offset: 0 });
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
    let text = format!("{} {}\n", previous.newest.day, previous.newest.offset);
    if let Err(e) = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(dir.join(MARK_FILE), text)) {
        log::warn!("couldn't write {MARK_FILE}: {e}");
    }
}

/// [`find_previous`] at launch, at `now`, for the log folder `dir`, and a line in the log when it
/// found entries. Without a log folder there is no crash log, and nothing is read.
pub fn at_launch(dir: Option<&Path>, now: SystemTime) -> Previous {
    let now = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let Some(dir) = dir else {
        let since = Cursor { day: now / DAY_SECS, offset: 0 };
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
