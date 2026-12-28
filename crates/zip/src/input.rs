//! The bytes of the archive that [`super::Archive`] reads: in memory, or read in parts.

use std::borrow::Cow;
use std::io;

/// The most bytes of the central directory read at a time, unless one record's name is longer.
const WINDOW: usize = 64 << 10;

/// Gives the `len` bytes at an offset of an archive, or `None` when it can't.
type ReadAt<'a> = dyn Fn(u64, usize) -> Option<Vec<u8>> + Send + Sync + 'a;

/// An archive's bytes.
pub(super) enum Input<'a> {
    /// An archive held in memory.
    Memory(
        /// The full archive bytes.
        &'a [u8],
    ),
    /// An archive read on demand.
    Parts {
        /// The total size of the archive in bytes.
        len: usize,
        /// Reads a range of archive bytes.
        read: Box<ReadAt<'a>>,
    },
}

impl Input<'_> {
    /// The total size of the archive in bytes.
    pub(super) fn len(&self) -> usize {
        match self {
            Self::Memory(bytes) => bytes.len(),
            Self::Parts { len, .. } => *len,
        }
    }

    /// The `len` bytes at `at`; `None` when the archive ends before them or they can't be read.
    pub(super) fn get(&self, at: usize, len: usize) -> Option<Cow<'_, [u8]>> {
        let end = at.checked_add(len).filter(|end| *end <= self.len())?;
        match self {
            Self::Memory(bytes) => bytes.get(at..end).map(Cow::Borrowed),
            Self::Parts { read, .. } => read(at as u64, len).filter(|bytes| bytes.len() == len).map(Cow::Owned),
        }
    }
}

/// Reads records that follow each other in an [`Input`] without a read of the archive for each.
pub(super) struct Records<'z> {
    /// The archive being read.
    input: &'z Input<'z>,
    /// The bytes read last.
    window: Cow<'z, [u8]>,
    /// The archive offset of the first byte in the window.
    at: usize,
}

impl<'z> Records<'z> {
    /// Starts reading records with an empty window.
    pub(super) fn new(input: &'z Input<'z>) -> Self {
        Self { input, window: Cow::Borrowed(&[]), at: 0 }
    }

    /// The `len` bytes at `at`, as [`Input::get`] gives them.
    pub(super) fn get(&mut self, at: usize, len: usize) -> Option<&[u8]> {
        let held = at >= self.at && at.checked_add(len)? <= self.at + self.window.len();
        if !held {
            let left = self.input.len().checked_sub(at).filter(|left| len <= *left)?;
            self.window = self.input.get(at, len.max(WINDOW).min(left))?;
            self.at = at;
        }
        let from = at - self.at;
        self.window.get(from..from + len)
    }
}

/// The bytes of an [`Input`] from `at` up to `end`, in order.
pub(super) struct Packed<'z> {
    /// The archive being read.
    pub(super) input: &'z Input<'z>,
    /// The offset of the next byte to read.
    pub(super) at: usize,
    /// The exclusive end offset.
    pub(super) end: usize,
}

impl io::Read for Packed<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = out.len().min(self.end.saturating_sub(self.at));
        let Some(out) = out.get_mut(..n).filter(|out| !out.is_empty()) else { return Ok(0) };
        out.copy_from_slice(&self.input.get(self.at, n).ok_or(io::ErrorKind::UnexpectedEof)?);
        self.at += n;
        Ok(n)
    }
}
