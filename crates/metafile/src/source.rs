//! Metafiles as their readers take them: a slice of a file in memory, one record at a time of a file
//! on disk.

use std::io::{self, Read, Seek, SeekFrom};
use std::num::NonZeroUsize;

use craft_metafile::{Blended, Cgm, CgmError, Error, Kind, Limits, PartReader, Picture, UnitFacts};
use vectorcraft_doc::source::{Chunks, Source, SourceError, free_memory, need_memory};

/// Why a metafile gives no document.
#[derive(Debug)]
pub enum ReadError {
    /// The file can't be read, was changed meanwhile, there is not enough memory for its objects, or the
    /// caller canceled the read.
    Source(SourceError),
    /// The file is not a metafile of the format, or is damaged.
    Metafile(String),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Source(e) => e.fmt(f),
            Self::Metafile(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for ReadError {}

impl From<io::Error> for ReadError {
    fn from(e: io::Error) -> Self {
        Self::Source(e.into())
    }
}

impl From<SourceError> for ReadError {
    fn from(e: SourceError) -> Self {
        Self::Source(e)
    }
}

impl From<String> for ReadError {
    fn from(e: String) -> Self {
        Self::Metafile(e)
    }
}

/// A metafile and the readers of `craft_metafile`: those that take a slice for a file in memory, and
/// those that take one record at a time for a file on disk. The outer error of a method that parses is a
/// failed read, or no memory for what the file holds; the inner one is a file that is damaged or of another
/// format.
pub(crate) enum Metafile<'a> {
    /// The file's bytes and the reader's limits.
    Memory(&'a [u8], Limits),
    /// A disk reader with its limits set.
    Disk(PartReader<Seekable<'a>>),
}

/// The reader's limits for a file of so many `chunks`, with a check of the free memory for what it holds past
/// the first 256 MiB. They are those of one chunk where the free memory isn't known.
fn limits_of(chunks: Chunks) -> Limits {
    match NonZeroUsize::new(chunks.count(1)) {
        Some(chunks) if free_memory().is_some() => Limits::for_chunks(chunks).with_room(|bytes| need_memory(bytes).is_ok()),
        _ => Limits::default(),
    }
}

impl<'a> Metafile<'a> {
    /// Opens the metafile in `source`. The reader's limits apply to each chunk if the amount of free
    /// memory is known. Otherwise, they apply to the whole file.
    pub(crate) fn new(source: Source<'a>, chunks: Chunks) -> io::Result<Self> {
        let limits = limits_of(chunks);
        match source {
            Source::File(_) => Ok(Self::Disk(PartReader::new(Seekable { source, at: 0 })?.with_limits(limits))),
            memory => Ok(Self::Memory(memory.head(), limits)),
        }
    }

    pub(crate) fn sniff(&self) -> Option<Kind> {
        match self {
            Self::Memory(bytes, _) => craft_metafile::sniff(bytes),
            Self::Disk(file) => file.sniff(),
        }
    }

    pub(crate) fn parse(&mut self) -> io::Result<Result<Picture, Error>> {
        match self {
            Self::Memory(bytes, limits) => limits.parse(bytes),
            Self::Disk(file) => file.parse(),
        }
    }

    pub(crate) fn unit_facts(&mut self) -> io::Result<Option<UnitFacts>> {
        match self {
            Self::Memory(bytes, _) => Ok(craft_metafile::unit_facts(bytes)),
            Self::Disk(file) => file.unit_facts(),
        }
    }

    pub(crate) fn ends_early(&mut self, kind: Kind) -> io::Result<bool> {
        match self {
            Self::Memory(bytes, _) => Ok(craft_metafile::ends_early(bytes, kind)),
            Self::Disk(file) => file.ends_early(kind),
        }
    }

    pub(crate) fn parse_pict_blended(&mut self) -> io::Result<Result<Blended, Error>> {
        match self {
            Self::Memory(bytes, limits) => limits.parse_pict_blended(bytes),
            Self::Disk(file) => file.parse_pict_blended(),
        }
    }

    pub(crate) fn parse_cgm(&mut self, side: f64) -> io::Result<Result<Cgm, CgmError>> {
        match self {
            Self::Memory(bytes, limits) => limits.parse_cgm(bytes, side),
            Self::Disk(file) => file.parse_cgm(side),
        }
    }
}

/// What a reader made of `source`, or the error of a file that changed meanwhile. A file that changed
/// can look damaged, so this is checked after a failure too.
pub(crate) fn finished<T>(source: Source<'_>, read: Result<T, ReadError>) -> Result<T, ReadError> {
    source.finish().map_err(ReadError::Source)?;
    read
}

/// A [`Source`] with a position.
pub(crate) struct Seekable<'a> {
    source: Source<'a>,
    at: u64,
}

impl Read for Seekable<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let head = self.source.head();
        let n = if self.at < head.len() as u64 {
            let rest = &head[self.at as usize..];
            let n = out.len().min(rest.len());
            out[..n].copy_from_slice(&rest[..n]);
            n
        } else {
            self.source.reader(self.at).read(out)?
        };
        self.at += n as u64;
        Ok(n)
    }
}

impl Seek for Seekable<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => self.source.len().checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = at.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seek_before_the_start_leaves_the_position() {
        let mut file = Seekable { source: Source::Borrowed(b"metafile"), at: 0 };
        assert_eq!(file.seek(SeekFrom::End(-4)).unwrap(), 4);
        for to in [SeekFrom::End(-9), SeekFrom::Current(-5)] {
            assert_eq!(file.seek(to).unwrap_err().kind(), io::ErrorKind::InvalidInput, "{to:?}");
        }
        assert_eq!(file.seek(SeekFrom::Current(1)).unwrap(), 5);
        let mut rest = String::new();
        file.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "ile");
    }

    /// A damaged file and one that can't be read are told apart.
    #[test]
    fn the_error_of_an_import_says_what_failed() {
        let damaged = [&1u32.to_le_bytes()[..], &[0; 36], b" EMF", &[0; 60]].concat();
        assert!(craft_metafile::sniff(&damaged).is_some());
        let error = crate::import_from(Source::Borrowed(&damaged)).unwrap_err();
        assert!(matches!(&error, ReadError::Metafile(why) if *why == error.to_string()), "{error:?}");

        let canceled: ReadError = io::Error::other(SourceError::Cancelled).into();
        assert!(matches!(canceled, ReadError::Source(SourceError::Cancelled)), "{canceled:?}");
        assert_eq!(canceled.to_string(), SourceError::Cancelled.to_string());
    }
}
