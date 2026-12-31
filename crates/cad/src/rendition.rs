//! The bytes the DXF and DWG readers read: a drawing's file through the shared source
//! ([`Source`]), and the DXF a DWG drawing converts to ([`Rendition`]), which is in memory while it
//! is small and in a temporary file once it is large ([`files`]). [`Reader`] reads either from any place.

use std::io::{self, Read, Seek, SeekFrom, Write};

use vectorcraft_doc::cancel;
use vectorcraft_doc::source::Source;
#[cfg(not(target_family = "wasm"))]
use vectorcraft_doc::source::need_disk;

#[cfg(not(target_family = "wasm"))]
mod files;

/// The largest [`Rendition`] that stays in memory (64 MiB).
const IN_MEMORY: usize = 64 << 20;

/// How many bytes further the disk is asked for room each time a [`Rendition`] in a file has used the room
/// it asked for (16 MiB).
#[cfg(not(target_family = "wasm"))]
const DISK_STEP: u64 = 16 << 20;

/// Bytes that can be read from any place.
pub(crate) trait ReadFrom {
    /// How many bytes there are.
    fn size(&self) -> u64;
    /// Fills the start of `out` with the bytes at `at` and returns how many it filled: 0 only at the
    /// end, or when `out` is empty.
    fn read_from(&self, at: u64, out: &mut [u8]) -> io::Result<usize>;
}

/// The progress the source reports for its bytes is dropped, because the drawing's readers go
/// through the file several times and report their own steps.
impl ReadFrom for Source<'_> {
    fn size(&self) -> u64 {
        self.len()
    }

    fn read_from(&self, at: u64, out: &mut [u8]) -> io::Result<usize> {
        cancel::quiet(|| self.reader(at).read(out))
    }
}

/// Reads `of` from any place.
pub(crate) struct Reader<T> {
    of: T,
    at: u64,
}

impl<T: ReadFrom> Reader<T> {
    /// A reader at the start of `of`.
    pub fn new(of: T) -> Self {
        Self { of, at: 0 }
    }
}

impl<T: ReadFrom> Read for Reader<T> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = self.of.read_from(self.at, out)?;
        self.at = self.at.saturating_add(n as u64);
        Ok(n)
    }
}

impl<T: ReadFrom> Seek for Reader<T> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let place = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => self.of.size().checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = place.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

/// The DXF a DWG drawing converts to, as it was written.
#[derive(Debug)]
pub(crate) struct Rendition {
    kept: Kept,
    len: u64,
    /// The most bytes that stay in memory.
    in_memory: usize,
    /// How many bytes the disk had room for when it was last asked ([`DISK_STEP`]).
    on_disk: u64,
}

/// Where the bytes of a [`Rendition`] are.
#[derive(Debug)]
enum Kept {
    Memory(Vec<u8>),
    /// In a temporary file.
    #[cfg(not(target_family = "wasm"))]
    File(files::Part),
}

#[cfg(all(test, not(target_family = "wasm")))]
thread_local! {
    /// Whether new renditions on this thread go straight to disk.
    static FORCE_DISK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Sends renditions created by `f` to disk.
#[cfg(all(test, not(any(target_family = "wasm", all(target_os = "freebsd", target_arch = "aarch64")))))]
pub(crate) fn on_disk<T>(f: impl FnOnce() -> T) -> T {
    /// Restores the previous rendition setting.
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            FORCE_DISK.set(self.0);
        }
    }
    let _restore = Restore(FORCE_DISK.replace(true));
    f()
}

impl Rendition {
    /// An empty one to write to.
    pub fn new() -> Self {
        #[cfg(all(test, not(target_family = "wasm")))]
        if FORCE_DISK.get() {
            return Self::within(0);
        }
        Self::within(IN_MEMORY)
    }

    /// An empty one that keeps at most `in_memory` bytes in memory.
    pub fn within(in_memory: usize) -> Self {
        Self { kept: Kept::Memory(Vec::new()), len: 0, in_memory, on_disk: 0 }
    }

    /// How many bytes were written.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// The whole of it, for when the caller has written everything. Other renditions can then share its
    /// temporary file when it is in one, and a write to that file fails.
    pub fn finished(self) -> Self {
        #[cfg(not(target_family = "wasm"))]
        {
            let mut whole = self;
            if let Kept::File(file) = &mut whole.kept {
                file.finish();
            }
            whole
        }
        #[cfg(target_family = "wasm")]
        self
    }

    /// Whether both are in one temporary file.
    #[cfg(all(test, not(any(target_family = "wasm", all(target_os = "freebsd", target_arch = "aarch64")))))]
    pub fn shares_file_with(&self, other: &Self) -> bool {
        matches!((&self.kept, &other.kept), (Kept::File(one), Kept::File(two)) if one.shares_file_with(two))
    }

    /// Moves the bytes to a temporary file when `more` bytes would take them past what stays in memory, and
    /// fails with [`io::ErrorKind::StorageFull`] when the disk has no room for them. The web build has no
    /// files, and keeps them in memory.
    fn make_room(&mut self, more: usize) -> io::Result<()> {
        #[cfg(not(target_family = "wasm"))]
        {
            let written = match &self.kept {
                Kept::Memory(bytes) if bytes.len().saturating_add(more) <= self.in_memory => return Ok(()),
                Kept::Memory(_) => 0,
                Kept::File(_) => self.len,
            };
            let needed = self.len.saturating_add(more as u64);
            if needed > self.on_disk {
                let ahead = needed.saturating_add(DISK_STEP);
                let room_to = |end: u64| need_disk(&std::env::temp_dir(), end.saturating_sub(written));
                // Near a full disk, each write asks for the room it needs.
                self.on_disk = if room_to(ahead).is_ok() {
                    ahead
                } else {
                    room_to(needed).map_err(|_| io::ErrorKind::StorageFull)?;
                    needed
                };
            }
            if let Kept::Memory(bytes) = &self.kept {
                let mut file = files::Part::new()?;
                file.write_all(bytes)?;
                self.kept = Kept::File(file);
            }
        }
        #[cfg(target_family = "wasm")]
        let _ = (more, self.in_memory, self.on_disk);
        Ok(())
    }
}

impl Write for Rendition {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.make_room(bytes.len())?;
        match &mut self.kept {
            Kept::Memory(kept) => {
                kept.try_reserve(bytes.len()).map_err(|_| io::ErrorKind::OutOfMemory)?;
                kept.extend_from_slice(bytes);
            }
            #[cfg(not(target_family = "wasm"))]
            Kept::File(file) => file.write_all(bytes)?,
        }
        self.len = self.len.saturating_add(bytes.len() as u64);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl ReadFrom for &Rendition {
    fn size(&self) -> u64 {
        self.len
    }

    fn read_from(&self, at: u64, out: &mut [u8]) -> io::Result<usize> {
        match &self.kept {
            Kept::Memory(bytes) => {
                let left = usize::try_from(at).ok().and_then(|at| bytes.get(at..)).unwrap_or_default();
                let n = left.len().min(out.len());
                if let (Some(out), Some(bytes)) = (out.get_mut(..n), left.get(..n)) {
                    out.copy_from_slice(bytes);
                }
                Ok(n)
            }
            #[cfg(not(target_family = "wasm"))]
            Kept::File(file) => file.read_from(at, out),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All that `reader` reads from where it is, five bytes at a time.
    fn rest(reader: &mut impl Read) -> Vec<u8> {
        let mut all = Vec::new();
        let mut part = [0; 5];
        loop {
            match reader.read(&mut part).unwrap() {
                0 => return all,
                n => all.extend_from_slice(&part[..n]),
            }
        }
    }

    #[test]
    fn a_rendition_past_its_room_in_memory_goes_on_in_a_file() {
        let mut dxf = Rendition::within(8);
        dxf.write_all(b"0\nSECT").unwrap();
        assert!(matches!(dxf.kept, Kept::Memory(_)));
        dxf.write_all(b"ION\n0\n").unwrap();
        dxf.write_all(b"EOF\n").unwrap();
        #[cfg(not(target_family = "wasm"))]
        assert!(matches!(dxf.kept, Kept::File(_)));
        let whole = b"0\nSECTION\n0\nEOF\n";
        assert_eq!((dxf.len(), rest(&mut Reader::new(&dxf))), (whole.len() as u64, whole.to_vec()));
        // Two readers keep places of their own.
        let (mut one, mut two) = (Reader::new(&dxf), Reader::new(&dxf));
        assert_eq!(one.seek(SeekFrom::End(-4)).unwrap(), whole.len() as u64 - 4);
        two.seek(SeekFrom::Start(2)).unwrap();
        let mut word = [0; 3];
        one.read_exact(&mut word).unwrap();
        assert_eq!(&word, b"EOF");
        two.read_exact(&mut word).unwrap();
        assert_eq!(&word, b"SEC");
        two.seek(SeekFrom::Current(-3)).unwrap();
        assert_eq!(rest(&mut two), whole[2..]);
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_rendition_the_disk_has_no_room_for_stops_before_it_is_full() {
        use vectorcraft_doc::source::with_free;

        let mut dxf = Rendition::within(8);
        let full = |r: io::Result<()>| r.unwrap_err().kind() == io::ErrorKind::StorageFull;
        // Bytes that stay in memory need no disk.
        with_free(None, Some(0), || dxf.write_all(b"0\nSECT").unwrap());
        assert!(with_free(None, Some(9), || full(dxf.write_all(b"ION\n"))));
        assert!(matches!(dxf.kept, Kept::Memory(_)), "no file was made");
        with_free(None, Some(DISK_STEP + 10), || dxf.write_all(b"ION\n").unwrap());
        // The disk is asked again once the room it had is used.
        let step = vec![b'0'; DISK_STEP as usize];
        with_free(None, Some(0), || {
            dxf.write_all(&step).unwrap();
            assert!(full(dxf.write_all(b"0")));
        });
        // A write that fits is not refused for the step past it.
        with_free(None, Some(1), || dxf.write_all(b"0").unwrap());
        assert!(with_free(None, Some(1), || full(dxf.write_all(b"\nE"))));
    }

    #[test]
    fn a_reader_past_the_end_reads_nothing_and_none_starts_before_the_file() {
        let mut reader = Reader::new(Source::Borrowed(b"0\nEOF\n"));
        assert_eq!(reader.seek(SeekFrom::End(3)).unwrap(), 9);
        assert_eq!(rest(&mut reader), [0; 0]);
        assert!(reader.seek(SeekFrom::Current(-10)).is_err());
        reader.seek(SeekFrom::Start(2)).unwrap();
        assert_eq!(rest(&mut reader), b"EOF\n");
    }
}
