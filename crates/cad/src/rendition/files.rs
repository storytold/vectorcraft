//! The temporary files of large [`super::Rendition`]s. An import of a drawing with many large DWG references
//! keeps a rendition for each of them, and the system limits how many files a program has open (256 by
//! default for an app on macOS), so past [`MAX_FILES`] files renditions share the open ones.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

/// How many temporary files are open before renditions share them. Another one is opened past that only when
/// a rendition is being written in each of them.
const MAX_FILES: usize = 16;

/// The temporary files of the program.
static FILES: Files = Files::new();

/// Open temporary files.
#[derive(Debug)]
struct Files(Mutex<Vec<Weak<Shared>>>);

impl Files {
    const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    /// An empty part to write to, in a file of its own while fewer than [`MAX_FILES`] are open, else in the
    /// open one with the fewest bytes. A dropped rendition takes disk space until those after it in its file
    /// are dropped, so a large one is followed by another only when every file is as large.
    fn part(&self) -> io::Result<Part> {
        let mut open = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        open.retain(|file| file.strong_count() > 0);
        let free = |file: &Arc<Shared>| !file.state().writing;
        if open.len() >= MAX_FILES
            && let Some(file) = open.iter().filter_map(Weak::upgrade).filter(free).min_by_key(|file| file.state().end())
        {
            let start = {
                let mut state = file.state();
                state.writing = true;
                state.end()
            };
            return Ok(Part { file, start, len: 0, writing: true });
        }
        let file = Arc::new(Shared(Mutex::new(State { file: tempfile::tempfile()?, ends: vec![], writing: true })));
        open.push(Arc::downgrade(&file));
        Ok(Part { file, start: 0, len: 0, writing: true })
    }
}

/// A temporary file without a name, which the system removes once it is closed. It holds renditions one
/// after another, and is closed when the last of them is dropped.
#[derive(Debug)]
struct Shared(Mutex<State>);

#[derive(Debug)]
struct State {
    file: File,
    /// Where each finished rendition in the file ends.
    ends: Vec<u64>,
    /// Whether a rendition is being written after those. No other one is placed in the file meanwhile.
    writing: bool,
}

impl State {
    /// Where the finished renditions end.
    fn end(&self) -> u64 {
        self.ends.iter().copied().max().unwrap_or(0)
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The bytes of one rendition in a temporary file.
#[derive(Debug)]
pub(super) struct Part {
    file: Arc<Shared>,
    /// Where they start in the file.
    start: u64,
    /// How many there are.
    len: u64,
    /// Whether more can be written ([`Self::finish`]).
    writing: bool,
}

impl Part {
    /// An empty one to write to.
    pub fn new() -> io::Result<Self> {
        FILES.part()
    }

    /// Where the bytes end in the file.
    fn end(&self) -> u64 {
        self.start.saturating_add(self.len)
    }

    /// Adds `bytes` at the end.
    pub fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        if !self.writing {
            return Err(io::Error::other("the temporary file is already written"));
        }
        let mut state = self.file.state();
        // A read of another rendition in the file moves its place.
        state.file.seek(SeekFrom::Start(self.end()))?;
        state.file.write_all(bytes)?;
        self.len = self.len.saturating_add(bytes.len() as u64);
        Ok(())
    }

    /// Lets other renditions follow this one in its file. Nothing more can be written to this one.
    pub fn finish(&mut self) {
        if std::mem::take(&mut self.writing) {
            let mut state = self.file.state();
            state.ends.push(self.end());
            state.writing = false;
        }
    }

    /// Fills the start of `out` with the bytes at `at` and returns how many it filled: 0 only at the end, or
    /// when `out` is empty.
    pub fn read_from(&self, at: u64, out: &mut [u8]) -> io::Result<usize> {
        let left = usize::try_from(self.len.saturating_sub(at)).unwrap_or(usize::MAX);
        let n = out.len().min(left);
        let Some(out) = out.get_mut(..n).filter(|out| !out.is_empty()) else { return Ok(0) };
        // The place is set and read under one lock, so readers of one file don't move each other.
        let mut state = self.file.state();
        state.file.seek(SeekFrom::Start(self.start.saturating_add(at)))?;
        state.file.read(out)
    }

    /// Whether both are in one file.
    #[cfg(test)]
    pub fn shares_file_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.file, &other.file)
    }
}

impl Drop for Part {
    /// Gives the disk space after the renditions left in the file back.
    fn drop(&mut self) {
        let end = self.end();
        let mut state = self.file.state();
        if self.writing {
            state.writing = false;
        } else if let Some(own) = state.ends.iter().position(|e| *e == end) {
            state.ends.swap_remove(own);
        }
        if !state.writing {
            let left = state.end();
            // When the file can't be cut, the next rendition is written over the bytes past `left`.
            let _ = state.file.set_len(left);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(files: &Files, bytes: &[u8]) -> Part {
        let mut part = files.part().unwrap();
        part.write_all(bytes).unwrap();
        part
    }

    fn finished(files: &Files, bytes: &[u8]) -> Part {
        let mut part = part(files, bytes);
        part.finish();
        part
    }

    fn bytes_of(part: &Part) -> Vec<u8> {
        let mut out = vec![0; part.len as usize + 9];
        let mut n = 0;
        loop {
            match part.read_from(n as u64, &mut out[n..]).unwrap() {
                0 => break,
                more => n += more,
            }
        }
        out.truncate(n);
        out
    }

    /// How many files `parts` are in.
    fn count(parts: &[Part]) -> usize {
        let first = |(i, part): &(usize, &Part)| !parts[..*i].iter().any(|before| before.shares_file_with(part));
        parts.iter().enumerate().filter(first).count()
    }

    #[test]
    fn finished_parts_past_the_most_files_share_them() {
        let files = Files::new();
        let texts: Vec<Vec<u8>> = (0..MAX_FILES * 3).map(|i| format!("part {i}").repeat(i + 1).into_bytes()).collect();
        let mut parts: Vec<Part> = vec![];
        for text in &texts {
            let (start, rest) = text.split_at(4);
            let mut part = part(&files, start);
            // Reads of the others don't move where it goes on.
            parts.iter().for_each(|before| assert_eq!(before.read_from(0, &mut [0; 4]).unwrap(), 4));
            part.write_all(rest).unwrap();
            part.finish();
            assert!(part.write_all(b"?").is_err(), "written after it was finished");
            parts.push(part);
        }
        assert_eq!(count(&parts), MAX_FILES);
        for (part, text) in parts.iter().zip(&texts) {
            assert_eq!(bytes_of(part), *text);
        }
        // Those left keep their bytes when others in their files are dropped and new ones take the room.
        let kept: Vec<(Part, Vec<u8>)> = parts.into_iter().zip(texts).step_by(5).collect();
        let more: Vec<Part> = (0..MAX_FILES * 2).map(|_| finished(&files, &[b'x'; 5000])).collect();
        for (part, text) in &kept {
            assert_eq!(bytes_of(part), *text);
        }
        for part in &more {
            assert_eq!(bytes_of(part), [b'x'; 5000]);
        }
    }

    #[test]
    fn a_part_shares_the_file_with_the_fewest_bytes() {
        let files = Files::new();
        let mut parts: Vec<Part> = (0..MAX_FILES).map(|i| finished(&files, &vec![b'x'; if i == 5 { 10 } else { 1000 }])).collect();
        parts.extend((0..3).map(|_| finished(&files, b"small")));
        assert!(parts[MAX_FILES..].iter().all(|small| small.shares_file_with(&parts[5])));
        assert_eq!(parts.len(), MAX_FILES + 3);
    }

    #[test]
    fn no_other_part_is_placed_after_one_that_is_being_written() {
        let files = Files::new();
        let writing: Vec<Part> = (0..MAX_FILES + 2).map(|_| part(&files, b"open")).collect();
        assert_eq!(count(&writing), writing.len());
    }

    #[test]
    fn dropped_parts_give_their_room_back_in_any_order() {
        let files = Files::new();
        let others: Vec<Part> = (1..MAX_FILES).map(|_| part(&files, b"")).collect();
        // The other files are being written, so all that follow are in one.
        let first = finished(&files, b"first");
        let len = || first.file.state().file.metadata().unwrap().len();
        // One that is dropped before it is finished, as when a conversion fails, here after a write that wrote
        // only some of its bytes.
        let failed = part(&files, b"failed");
        failed.file.state().file.write_all(b"some").unwrap();
        assert_eq!(len(), 15);
        drop(failed);
        assert_eq!((len(), bytes_of(&first)), (5, b"first".to_vec()));
        let [second, third] = [&b"second"[..], b"third"].map(|bytes| finished(&files, bytes));
        assert!(others.iter().all(|other| !other.shares_file_with(&first)) && third.shares_file_with(&first));
        assert_eq!(len(), 16);
        drop(second);
        assert_eq!((len(), bytes_of(&third)), (16, b"third".to_vec()));
        // While one is written after it, a dropped one leaves the file as it is.
        let mut fourth = part(&files, b"fourth");
        drop(third);
        fourth.write_all(b"!").unwrap();
        fourth.finish();
        assert_eq!((len(), bytes_of(&fourth)), (23, b"fourth!".to_vec()));
        drop(fourth);
        assert_eq!((len(), bytes_of(&first)), (5, b"first".to_vec()));
    }
}
