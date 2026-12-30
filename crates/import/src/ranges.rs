//! A shared [`Source`] as the Affinity and `.pcraft` readers take it.

use std::io::{self, Read as _};
use std::sync::{Mutex, PoisonError};

use craft_doc::ByteSource;
use vectorcraft_doc::cancel;
use vectorcraft_doc::source::{Source, SourceError};

use crate::affinity::MemoryCheck;

/// The ranges of a [`Source`]. When one can't be read, the reader that asked for it gives an error of
/// its own, and [`Ranges::check`] the source's.
pub(crate) struct Ranges<'a> {
    source: Source<'a>,
    /// Why the source could not be read, the first time it failed.
    failed: Mutex<Option<SourceError>>,
    /// Tracks free memory for reads and reader allocations when enabled.
    memory: Option<MemoryCheck>,
}

impl<'a> Ranges<'a> {
    /// The ranges of `source`, of which none has been read or has failed.
    pub(crate) fn new(source: Source<'a>) -> Self {
        Self::checked(source, None)
    }

    /// [`Self::new`] whose reads fail when `memory` finds that the free memory ran out.
    pub(crate) fn checked(source: Source<'a>, memory: Option<MemoryCheck>) -> Self {
        Self { source, failed: Mutex::new(None), memory }
    }

    /// Fails when the source could not be read since the last call.
    pub(crate) fn check(&self) -> Result<(), SourceError> {
        self.failed.lock().unwrap_or_else(PoisonError::into_inner).take().map_or(Ok(()), Err)
    }

    fn fill(&self, offset: u64, out: &mut [u8]) -> Result<(), SourceError> {
        cancel::check()?;
        if offset.checked_add(out.len() as u64).is_none_or(|end| end > self.source.len()) {
            return Err(SourceError::Io(io::ErrorKind::UnexpectedEof.into()));
        }
        if let Some(memory) = &self.memory {
            // The reader has the memory for `out` by now.
            memory.take(out.len() as u64, 0)?;
        }
        Ok(self.source.reader(offset).read_exact(out)?)
    }

    fn remember_error(&self, error: SourceError) -> io::Error {
        let kind = match &error {
            SourceError::Io(error) => error.kind(),
            SourceError::Memory => io::ErrorKind::OutOfMemory,
            _ => io::ErrorKind::Other,
        };
        let message = error.to_string();
        self.failed.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert(error);
        io::Error::new(kind, message)
    }
}

impl ByteSource for Ranges<'_> {
    fn len(&self) -> u64 {
        self.source.len()
    }

    fn read_at(&self, offset: u64, out: &mut [u8]) -> io::Result<()> {
        self.fill(offset, out).map_err(|error| self.remember_error(error))
    }

    fn check_memory(&self, bytes: usize) -> io::Result<()> {
        let Some(memory) = &self.memory else { return Ok(()) };
        memory.take(bytes as u64, bytes as u64).map_err(|error| self.remember_error(error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_doc::cancel::{CancelToken, scope};

    #[test]
    fn the_ranges_of_a_source_keep_why_it_could_not_be_read() {
        let ranges = Ranges::new(Source::Borrowed(b"abcdef"));
        assert_eq!(ByteSource::len(&ranges), 6);
        assert!(ranges.check_memory(usize::MAX).is_ok());
        let mut out = [0; 3];
        ranges.read_at(2, &mut out).unwrap();
        assert_eq!(&out, b"cde");
        ranges.check().unwrap();

        for (offset, out) in [(4, out.as_mut_slice()), (7, &mut [][..])] {
            let error = ranges.read_at(offset, out).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
            assert!(matches!(ranges.check(), Err(SourceError::Io(e)) if e.kind() == io::ErrorKind::UnexpectedEof));
        }

        let token = CancelToken::new();
        token.cancel();
        scope(&token, None, || ranges.read_at(0, &mut out)).unwrap_err();
        // A later failure does not take the place of the first.
        ranges.read_at(4, &mut out).unwrap_err();
        assert!(matches!(ranges.check(), Err(SourceError::Cancelled)));
    }

    #[test]
    fn a_checked_read_keeps_the_memory_error() {
        use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

        let ranges = Ranges::checked(Source::Borrowed(b"a"), Some(MemoryCheck::due()));
        let error = with_free(Some(SPARE_MEMORY - 1), None, || ranges.read_at(0, &mut [0])).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::OutOfMemory);
        assert!(matches!(ranges.check(), Err(SourceError::Memory)));
    }

    #[test]
    fn a_checked_allocation_keeps_the_memory_error() {
        use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

        let ranges = Ranges::checked(Source::Borrowed(b"a"), Some(MemoryCheck::due()));
        let error = with_free(Some(SPARE_MEMORY), None, || ranges.check_memory(1)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::OutOfMemory);
        assert!(matches!(ranges.check(), Err(SourceError::Memory)));
    }
}
