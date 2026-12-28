//! ZIP archives: several exported files as one download. [`store`] writes them uncompressed, and
//! [`deflate`] deflates each file that gets smaller and stores the others.
//!
//! [`Archive`] reads the files of a ZIP archive, stored or deflated, as PKWARE's APPNOTE.TXT
//! describes the format (<https://pkware.cachefly.net/webdocs/casestudies/APPNOTE.TXT>), with the
//! 64-bit (ZIP64) records of an archive over 4 GiB or with more files than 16 bits count.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

use std::collections::HashMap;
use std::io::{Read as _, Write as _};

use flate2::Crc;

mod input;
mod zip64;

use input::{Input, Packed, Records};
use zip64::Directory;
#[cfg(any(test, feature = "test-access"))]
pub use zip64::with_zip64_records;

/// The DOS date of every entry: 1980-01-01, the earliest a ZIP date can say (no clock on the web,
/// and a fixed date keeps archives of the same files identical).
const DOS_DATE: u16 = (1 << 5) | 1;
/// The MS-DOS time and date [`store`] gives every entry: midnight on `DOS_DATE`.
pub const FIXED_TIME: (u16, u16) = (0, DOS_DATE);
/// General purpose flag: file names are UTF-8.
const UTF8_NAMES: u16 = 1 << 11;
/// Version needed to extract: 2.0.
const VERSION: u16 = 20;
/// How many bytes of a file [`deflate`] compresses between two calls of its `stop`: 1 MiB.
pub const DEFLATE_CHUNK: usize = 1 << 20;

/// The archive of `files` (`(name, bytes)`; `/` separates folders in a name), stored without
/// compression. Fails past the limits of a ZIP without its 64-bit extension (65534 files, 4 GB; 65535 is the ZIP64 marker).
pub fn store<N: AsRef<str>, B: AsRef<[u8]>>(files: &[(N, B)]) -> Result<Vec<u8>, String> {
    store_aligned(files, 1)
}

/// [`store`], with each file's data starting at a multiple of `align` bytes from the start of the
/// archive (USDZ asks for 64): a padding block in the local header's extra field (header id
/// 0x1986) moves it there.
pub fn store_aligned<N: AsRef<str>, B: AsRef<[u8]>>(files: &[(N, B)], align: usize) -> Result<Vec<u8>, String> {
    let too_big = || "too much to zip: at most 65534 files and 4 GB".to_string();
    let count = u16::try_from(files.len()).ok().filter(|&c| c != u16::MAX).ok_or_else(too_big)?;
    let mut out = Vec::with_capacity(files.iter().map(|(n, b)| 76 + 2 * n.as_ref().len() + b.as_ref().len()).sum::<usize>() + 22);
    let mut central = Vec::new();
    for (name, bytes) in files {
        let (name, bytes) = (name.as_ref().as_bytes(), bytes.as_ref());
        let offset = u32::try_from(out.len()).map_err(|_| too_big())?;
        let size = u32::try_from(bytes.len()).map_err(|_| too_big())?;
        let name_len = u16::try_from(name.len()).map_err(|_| format!("file name too long to zip: {}", String::from_utf8_lossy(name)))?;
        let mut crc = Crc::new();
        crc.update(bytes);
        // The fields both headers share: flags, method (0: stored), time, date, CRC, sizes, name length.
        let mut shared = Vec::with_capacity(26);
        for v in [UTF8_NAMES, 0, 0, DOS_DATE] {
            shared.extend_from_slice(&v.to_le_bytes());
        }
        for v in [crc.sum(), size, size] {
            shared.extend_from_slice(&v.to_le_bytes());
        }
        shared.extend_from_slice(&name_len.to_le_bytes());
        // Local file header.
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&shared);
        // The data would start after the header (30 bytes) and the name; a padding block of at
        // least its own 4-byte header moves it to the boundary.
        let start = out.len() + 2 + name.len();
        let mut pad = if align > 1 { (align - start % align) % align } else { 0 };
        if pad > 0 && pad < 4 {
            pad += align;
        }
        let pad_len = u16::try_from(pad).map_err(|_| format!("cannot align zip entries to {align} bytes"))?;
        out.extend_from_slice(&pad_len.to_le_bytes()); // extra field length
        out.extend_from_slice(name);
        if pad > 0 {
            out.extend_from_slice(&0x1986u16.to_le_bytes());
            out.extend_from_slice(&(pad_len - 4).to_le_bytes());
            out.resize(out.len() + pad - 4, 0);
        }
        out.extend_from_slice(bytes);
        // Central directory record.
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&VERSION.to_le_bytes()); // made by
        central.extend_from_slice(&VERSION.to_le_bytes()); // needed to extract
        central.extend_from_slice(&shared);
        // Extra and comment lengths, disk number, internal and external attributes.
        central.extend_from_slice(&[0; 2 + 2 + 2 + 2 + 4]);
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name);
    }
    let start = u32::try_from(out.len()).map_err(|_| too_big())?;
    let central_len = u32::try_from(central.len()).map_err(|_| too_big())?;
    out.extend_from_slice(&central);
    // End of central directory.
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]); // this disk, the directory's disk
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&central_len.to_le_bytes());
    out.extend_from_slice(&start.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment length
    Ok(out)
}

/// The archive of `files` (`(name, bytes)`; `/` separates folders in a name), each deflated, or
/// stored when deflating doesn't make it smaller, every entry dated `(time, date)` (MS-DOS format).
/// Fails past the same limits as [`store`]. `stop` is asked before each [`DEFLATE_CHUNK`] bytes are
/// deflated; when it answers true, the archive is dropped and an error returned.
pub fn deflate<N: AsRef<str>, B: AsRef<[u8]>>(files: &[(N, B)], (time, date): (u16, u16), stop: impl Fn() -> bool) -> Result<Vec<u8>, String> {
    let too_big = || "too much to zip: at most 65534 files and 4 GB".to_string();
    let (mut out, mut central) = (Vec::new(), Vec::new());
    for (name, bytes) in files {
        let (name, bytes) = (name.as_ref(), bytes.as_ref());
        let mut crc = Crc::new();
        crc.update(bytes);
        let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        for chunk in bytes.chunks(DEFLATE_CHUNK) {
            if stop() {
                return Err("stopped before the archive was finished".into());
            }
            enc.write_all(chunk).map_err(|e| e.to_string())?;
        }
        let deflated = enc.finish().map_err(|e| e.to_string())?;
        let (method, data): (u16, &[u8]) = if deflated.len() < bytes.len() { (8, &deflated) } else { (0, bytes) };
        let offset = u32::try_from(out.len()).map_err(|_| too_big())?;
        let (packed, size) = (u32::try_from(data.len()).map_err(|_| too_big())?, u32::try_from(bytes.len()).map_err(|_| too_big())?);
        let name_len = u16::try_from(name.len()).map_err(|_| format!("file name too long to zip: {name}"))?;
        // Version 2.0, UTF-8 names, method, time, date, CRC-32, sizes, name length, no extra field.
        let common =
            [&VERSION.to_le_bytes()[..], &UTF8_NAMES.to_le_bytes(), &method.to_le_bytes(), &time.to_le_bytes(), &date.to_le_bytes()].concat();
        let sums = [crc.sum().to_le_bytes(), packed.to_le_bytes(), size.to_le_bytes()].concat();
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&common);
        out.extend_from_slice(&sums);
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&VERSION.to_le_bytes());
        central.extend_from_slice(&common);
        central.extend_from_slice(&sums);
        central.extend_from_slice(&name_len.to_le_bytes());
        // No extra field or comment, disk 0, no attributes.
        central.extend_from_slice(&[0; 12]);
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let count = u16::try_from(files.len()).ok().filter(|&c| c != u16::MAX).ok_or_else(too_big)?;
    let (start, len) = (u32::try_from(out.len()).map_err(|_| too_big())?, u32::try_from(central.len()).map_err(|_| too_big())?);
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&start.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    Ok(out)
}

/// Does `bytes` start with a ZIP archive's first local file header?
pub fn is_zip(bytes: &[u8]) -> bool {
    bytes.starts_with(&0x0403_4b50u32.to_le_bytes())
}

/// Why [`Archive`] can't read an archive or one of its files.
#[derive(Debug, PartialEq)]
pub enum ReadError {
    /// Not a ZIP archive: no end of central directory record.
    NotZip,
    /// More files than the reader was asked to accept.
    TooManyFiles,
    /// The file is encrypted.
    Encrypted(String),
    /// The file is compressed with a method other than stored (0) or deflated (8).
    Method(String, u16),
    /// The file unpacks to more bytes than the reader was asked to accept.
    TooLarge(String),
    /// The archive (empty name) or the file is truncated, inconsistent or fails its CRC.
    Damaged(String),
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    bytes.get(at..)?.first_chunk().copied().map(u16::from_le_bytes)
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    bytes.get(at..)?.first_chunk().copied().map(u32::from_le_bytes)
}

fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    bytes.get(at..)?.first_chunk().copied().map(u64::from_le_bytes)
}

/// One file of an archive, as its central directory record describes it.
struct Entry {
    name: String,
    flags: u16,
    method: u16,
    crc: u32,
    packed: usize,
    size: usize,
    local: usize,
}

/// A ZIP archive's files, listed from its central directory.
pub struct Archive<'a> {
    zip: Input<'a>,
    entries: Vec<Entry>,
    /// The number in `entries` of the first file of each name, in ASCII lowercase.
    names: HashMap<String, usize>,
    /// The bytes of the central directory's file records, when the directory ends at its end record.
    directory: Option<usize>,
}

impl<'a> Archive<'a> {
    /// The archive `zip`, with at most `max_files` files.
    pub fn open(zip: &'a [u8], max_files: usize) -> Result<Self, ReadError> {
        Self::open_checked(zip, max_files, |_, _| Ok(()))
    }

    /// [`Self::open`], checking the entry count and estimated index bytes before allocating it.
    pub fn open_checked(zip: &'a [u8], max_files: usize, check: impl FnOnce(usize, u64) -> Result<(), ReadError>) -> Result<Self, ReadError> {
        Self::list(Input::Memory(zip), max_files, check)
    }

    /// The archive of `len` bytes that `read` gives in parts, with at most `max_files` files: `read`
    /// is asked for the bytes at an offset, by their number, and gives `None` when it can't read them.
    /// What it can't read counts as damaged, so a caller that wants the reason keeps it.
    /// Opening reads the end of the archive (up to 64 KiB plus the fixed end record), its ZIP64 end
    /// record when it needs one, and its list of files. These reads can include bytes of files that weren't requested.
    pub fn open_parts(len: u64, read: impl Fn(u64, usize) -> Option<Vec<u8>> + Send + Sync + 'a, max_files: usize) -> Result<Self, ReadError> {
        Self::open_parts_checked(len, read, max_files, |_, _| Ok(()))
    }

    /// [`Self::open_parts`], with the index check of [`Self::open_checked`].
    pub fn open_parts_checked(
        len: u64,
        read: impl Fn(u64, usize) -> Option<Vec<u8>> + Send + Sync + 'a,
        max_files: usize,
        check: impl FnOnce(usize, u64) -> Result<(), ReadError>,
    ) -> Result<Self, ReadError> {
        let len = usize::try_from(len).map_err(|_| ReadError::Damaged(String::new()))?;
        Self::list(Input::Parts { len, read: Box::new(read) }, max_files, check)
    }

    fn list(zip: Input<'a>, max_files: usize, check: impl FnOnce(usize, u64) -> Result<(), ReadError>) -> Result<Self, ReadError> {
        let damaged = || ReadError::Damaged(String::new());
        // The end record is 22 bytes followed by a comment of at most 65535 bytes: the signature
        // whose comment ends the archive, else the last signature (the archive has bytes after it).
        let last = zip.len().checked_sub(22).ok_or(ReadError::NotZip)?;
        let tail_at = last.saturating_sub(0xFFFF);
        let tail = zip.get(tail_at, zip.len() - tail_at).ok_or_else(damaged)?;
        let last = last - tail_at;
        let candidates = || (0..=last).rev().filter(|&at| u32_at(&tail, at) == Some(0x0605_4b50));
        let end = candidates()
            .find(|&at| u16_at(&tail, at + 20).map(usize::from) == Some(last - at))
            .or_else(|| candidates().next())
            .ok_or(ReadError::NotZip)?;
        let directory = tail.get(end..).and_then(|record| Directory::read(&zip, record, tail_at + end)).ok_or_else(damaged)?;
        drop(tail);
        let count = usize::try_from(directory.count).ok().filter(|count| *count <= max_files).ok_or(ReadError::TooManyFiles)?;
        let start = usize::try_from(directory.start).map_err(|_| damaged())?;
        let mut at = start;
        // A record takes at least 46 bytes, so the rest of the archive bounds how many there can be.
        let rest = zip.len().saturating_sub(at);
        if count > rest / 46 {
            return Err(damaged());
        }
        check(count, index_bytes(count, rest))?;
        let mut entries = Vec::with_capacity(count);
        let mut records = Records::new(&zip);
        for _ in 0..count {
            let record = records.get(at, 46).filter(|record| u32_at(record, 0) == Some(0x0201_4b50)).ok_or_else(damaged)?;
            let short = |off: usize| u16_at(record, off).ok_or_else(damaged);
            let long = |off: usize| u32_at(record, off).ok_or_else(damaged);
            let (name_len, extra, comment) = (usize::from(short(28)?), usize::from(short(30)?), usize::from(short(32)?));
            let (flags, method, crc) = (short(8)?, short(10)?, long(16)?);
            let fields = [long(24)?, long(20)?, long(42)?];
            let name_at = at.checked_add(46).ok_or_else(damaged)?;
            let name = String::from_utf8_lossy(records.get(name_at, name_len).ok_or_else(damaged)?).into_owned();
            // The extra fields are read only for a value that the record has no room for.
            let extra_len = if fields.contains(&u32::MAX) { extra } else { 0 };
            let held = records.get(name_at + name_len, extra_len).ok_or_else(damaged)?;
            // A value past what this device can address is past the archive too, and reading the file fails.
            let [size, packed, local] = zip64::values(held, fields).map(|value| usize::try_from(value).unwrap_or(usize::MAX));
            entries.push(Entry { name, flags, method, crc, packed, size, local });
            at = name_at.checked_add(name_len + extra + comment).ok_or_else(damaged)?;
        }
        // A count of 65,535 can also be one that a damaged ZIP64 record was to give: a file more is listed then.
        if count == usize::from(u16::MAX)
            && directory.start.checked_add(directory.size).is_some_and(|end| (at as u64) < end)
            // A record that can't be read may be that file.
            && records.get(at, 4).is_none_or(|record| u32_at(record, 0) == Some(0x0201_4b50))
        {
            return Err(damaged());
        }
        let mut names = HashMap::with_capacity(count);
        for (i, e) in entries.iter().enumerate() {
            names.entry(e.name.to_ascii_lowercase()).or_insert(i);
        }
        let joined = directory.start.checked_add(directory.size) == Some(directory.end as u64);
        Ok(Self { zip, entries, names, directory: joined.then_some(at - start) })
    }

    /// The bytes of the records that list the archive's files: what listing the archive again
    /// goes through. `None` when the archive says that its list of files doesn't end where its end
    /// record starts: another reader may then find another list.
    pub fn directory_size(&self) -> Option<usize> {
        self.directory
    }

    /// The bytes by which the archive's files are larger packed than unpacked, added up to at most
    /// [`u64::MAX`].
    pub fn padding(&self) -> u64 {
        self.entries.iter().fold(0, |padding, e| padding.saturating_add(e.packed.saturating_sub(e.size) as u64))
    }

    /// The file `name`, matched in any ASCII case.
    fn entry(&self, name: &str) -> Option<&Entry> {
        self.entries.get(*self.names.get(&name.to_ascii_lowercase())?)
    }

    /// Does the archive hold the file `name` (in any ASCII case)?
    pub fn contains(&self, name: &str) -> bool {
        self.entry(name).is_some()
    }

    /// The size the file `name` (in any ASCII case) unpacks to, as the archive gives it.
    pub fn size(&self, name: &str) -> Option<usize> {
        self.entry(name).map(|e| e.size)
    }

    /// The size the first file named exactly `name` unpacks to, as the archive gives it.
    pub fn exact_size(&self, name: &str) -> Option<usize> {
        self.entries.iter().find(|e| e.name == name).map(|e| e.size)
    }

    /// The most bytes that reading the file `name` (in any ASCII case) goes through, packed or
    /// unpacked, when it unpacks to the size the archive gives it.
    pub fn work(&self, name: &str) -> Option<usize> {
        self.entry(name).map(|e| e.size.max(e.packed))
    }

    /// The bytes of the file `name` (matched in any ASCII case; None: the archive has no such
    /// file), when it unpacks to at most `max` bytes and passes its CRC.
    pub fn read(&self, name: &str, max: usize) -> Result<Option<Vec<u8>>, ReadError> {
        let Some(e) = self.entry(name) else { return Ok(None) };
        let damaged = || ReadError::Damaged(e.name.clone());
        if e.flags & 1 != 0 {
            return Err(ReadError::Encrypted(e.name.clone()));
        }
        if e.size > max {
            return Err(ReadError::TooLarge(e.name.clone()));
        }
        // The local header: its signature, then its name and extra field lengths at 26 and 28.
        let header = self.zip.get(e.local, 30).ok_or_else(damaged)?;
        if u32_at(&header, 0) != Some(0x0403_4b50) {
            return Err(damaged());
        }
        let len = |at: usize| u16_at(&header, at).map(usize::from).ok_or_else(damaged);
        let start = e.local.checked_add(30 + len(26)? + len(28)?).ok_or_else(damaged)?;
        let end = start.checked_add(e.packed).filter(|end| *end <= self.zip.len()).ok_or_else(damaged)?;
        let bytes = match e.method {
            0 if e.packed != e.size => return Err(damaged()),
            0 => self.zip.get(start, e.packed).ok_or_else(damaged)?.into_owned(),
            8 => {
                // Deflated data unpacks to at most 1,032 times its size, whatever the archive says
                // (<https://zlib.net/zlib_tech.html>).
                let mut out = Vec::with_capacity(e.size.min(e.packed.saturating_mul(1032)));
                let packed = Packed { input: &self.zip, at: start, end };
                flate2::read::DeflateDecoder::new(packed).take((max as u64).saturating_add(1)).read_to_end(&mut out).map_err(|_| damaged())?;
                if out.len() > max {
                    return Err(ReadError::TooLarge(e.name.clone()));
                }
                out
            }
            m => return Err(ReadError::Method(e.name.clone(), m)),
        };
        let mut crc = Crc::new();
        crc.update(&bytes);
        if bytes.len() != e.size || crc.sum() != e.crc {
            return Err(damaged());
        }
        Ok(Some(bytes))
    }
}

/// Estimates room for the entries, hash table, and both copies of the names after UTF-8 decoding.
fn index_bytes(count: usize, directory: usize) -> u64 {
    let names = directory.saturating_sub(count.saturating_mul(46)).min(count.saturating_mul(u16::MAX as usize));
    let entry = size_of::<Entry>() + 3 * (size_of::<(String, usize)>() + 1);
    (count as u64).saturating_mul(entry as u64).saturating_add((names as u64).saturating_mul(8))
}

/// The entries of an archive written by [`store`] or [`deflate`] (read through its central
/// directory, checking every CRC and size) → `(name, bytes)`.
#[cfg(any(test, feature = "test-access"))]
pub fn entries(zip: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let u16_at = |at: usize| zip.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]])).ok_or("truncated");
    let u32_at = |at: usize| zip.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).ok_or("truncated");
    let end = zip.len().checked_sub(22).ok_or("no end record")?;
    if u32_at(end)? != 0x0605_4b50 {
        return Err("no end record".into());
    }
    let count = u16_at(end + 10)? as usize;
    let mut at = u32_at(end + 16)? as usize;
    let mut out = vec![];
    for _ in 0..count {
        let method = u16_at(at + 10)?;
        if u32_at(at)? != 0x0201_4b50 || (method != 0 && method != 8) {
            return Err("not a stored or deflated central record".into());
        }
        let (crc, packed, name_len) = (u32_at(at + 16)?, u32_at(at + 20)? as usize, u16_at(at + 28)? as usize);
        let size = u32_at(at + 24)? as usize;
        let extra = u16_at(at + 30)? as usize + u16_at(at + 32)? as usize;
        let local = u32_at(at + 42)? as usize;
        let name = String::from_utf8(zip.get(at + 46..at + 46 + name_len).ok_or("truncated")?.to_vec()).map_err(|e| e.to_string())?;
        if u32_at(local)? != 0x0403_4b50 {
            return Err(format!("{name}: no local header"));
        }
        let data = local + 30 + u16_at(local + 26)? as usize + u16_at(local + 28)? as usize;
        let data = zip.get(data..data + packed).ok_or("truncated")?;
        let bytes = if method == 8 {
            let mut inflated = Vec::new();
            flate2::read::DeflateDecoder::new(data).read_to_end(&mut inflated).map_err(|e| format!("{name}: {e}"))?;
            inflated
        } else {
            data.to_vec()
        };
        let mut c = Crc::new();
        c.update(&bytes);
        if c.sum() != crc || bytes.len() != size {
            return Err(format!("{name}: CRC or size mismatch"));
        }
        out.push((name, bytes));
        at += 46 + name_len + extra;
    }
    Ok(out)
}

#[cfg(test)]
mod limit_tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    /// Names match in any ASCII case, and the first of two files with one name is read.
    #[test]
    fn the_first_file_of_a_name_is_read_in_any_ascii_case() {
        let zip = store(&[("a/File.xml", "first"), ("A/file.XML", "second"), ("a/Ü.xml", "third")]).unwrap();
        let archive = Archive::open(&zip, 8).unwrap();
        for name in ["a/File.xml", "A/FILE.XML", "a/file.xml"] {
            assert_eq!(archive.read(name, 8), Ok(Some(b"first".to_vec())), "{name}");
        }
        assert_eq!(archive.size("A/Ü.XML"), Some(5));
        assert!(!archive.contains("a/ü.xml"));
    }

    /// Reading in parts matches reading in memory and skips unrelated data outside the listing reads.
    #[test]
    fn an_archive_read_in_parts_reads_the_files_asked_for() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Archive<'static>>();

        let text = "words ".repeat(20_000);
        let unread = vec![7; 1 << 20];
        // Enough files that their list is read in several parts.
        let many: Vec<_> = (0..2_000).map(|i| (format!("a folder with a long name/file {i}.txt"), i.to_string().into_bytes())).collect();
        let mut files = vec![("text.txt".to_string(), text.clone().into_bytes()), ("unread.bin".to_string(), unread.clone())];
        files.extend(many);
        let deflated = deflate(&files[..1], FIXED_TIME, || false).unwrap();
        assert!(deflated.len() < text.len());
        for (zip, count) in [(store(&files).unwrap(), files.len()), (deflated, 1)] {
            let read = Mutex::new(vec![]);
            let part = |at: u64, len: usize| {
                read.lock().unwrap().push(at as usize..at as usize + len);
                zip.get(at as usize..at as usize + len).map(<[u8]>::to_vec)
            };
            let parts = Archive::open_parts(zip.len() as u64, part, count).unwrap();
            let memory = Archive::open(&zip, count).unwrap();
            assert_eq!(parts.directory_size(), memory.directory_size());
            assert_eq!(parts.read("TEXT.txt", text.len()).unwrap().as_deref(), Some(text.as_bytes()));
            assert_eq!(parts.read("text.txt", 9), Err(ReadError::TooLarge("text.txt".into())));
            let last = files[count - 1].0.as_str();
            assert_eq!(parts.read(last, text.len()), memory.read(last, text.len()));
            if let Some(start) = zip.windows(64).position(|w| w == [7; 64]) {
                assert!(count > 2, "only the stored archive has the file");
                let ranges = read.lock().unwrap();
                assert!(!ranges.iter().any(|r| r.start < start + unread.len() && start < r.end), "{ranges:?}");
            }
        }
    }

    #[test]
    fn a_part_of_an_archive_that_cant_be_read_is_damage() {
        let zip = store(&[("a.txt", "first"), ("b.txt", "second")]).unwrap();
        let failing = AtomicBool::new(false);
        let part = |at: u64, len: usize| {
            if failing.load(Ordering::Relaxed) { None } else { zip.get(at as usize..at as usize + len).map(<[u8]>::to_vec) }
        };
        let archive = Archive::open_parts(zip.len() as u64, part, 8).unwrap();
        failing.store(true, Ordering::Relaxed);
        assert_eq!(archive.read("b.txt", 8), Err(ReadError::Damaged("b.txt".into())));
        assert_eq!(Archive::open_parts(zip.len() as u64, part, 8).err(), Some(ReadError::Damaged(String::new())));
        assert_eq!(Archive::open_parts(zip.len() as u64 + 9, |_, _| Some(vec![]), 8).err(), Some(ReadError::Damaged(String::new())));
    }

    #[test]
    fn an_unreadable_directory_is_damage() {
        let zip = store(&[("a.txt", "first")]).unwrap();
        let directory = u32_at(&zip, zip.len() - 6).unwrap() as usize;
        let part = |at: u64, len: usize| {
            let at = at as usize;
            if at == directory { None } else { zip.get(at..at + len).map(<[u8]>::to_vec) }
        };
        assert_eq!(Archive::open_parts(zip.len() as u64, part, 8).err(), Some(ReadError::Damaged(String::new())));
    }

    #[test]
    fn unreadable_file_data_is_damage() {
        let name = "a.txt";
        let bytes = [b'a'; 128];
        let files = [(name, bytes)];
        for (zip, method) in [(store(&files).unwrap(), 0), (deflate(&files, FIXED_TIME, || false).unwrap(), 8)] {
            let failing = AtomicBool::new(false);
            let data_at = 30 + name.len();
            let part = |at: u64, len: usize| {
                let at = at as usize;
                if failing.load(Ordering::Relaxed) && at + len > data_at { None } else { zip.get(at..at + len).map(<[u8]>::to_vec) }
            };
            let archive = Archive::open_parts(zip.len() as u64, part, 8).unwrap();
            assert_eq!(archive.entry(name).unwrap().method, method);
            failing.store(true, Ordering::Relaxed);
            assert_eq!(archive.read(name, bytes.len()), Err(ReadError::Damaged(name.into())), "method {method}");
        }
    }

    /// The directory's size is the one the archive's end record gives, 10 bytes from its end.
    #[test]
    fn the_directory_size_is_the_one_the_archive_records() {
        for files in [&[("a.txt", "first")][..], &[("a.txt", "first"), ("a longer name.txt", "")], &[]] {
            let zip = store(files).unwrap();
            let recorded = zip.last_chunk::<10>().and_then(|end| end.first_chunk::<4>()).copied().map(u32::from_le_bytes);
            assert_eq!(Archive::open(&zip, 8).unwrap().directory_size(), Some(recorded.unwrap() as usize));
        }
        // A byte between the list and the end record.
        let mut zip = store(&[("a.txt", "first")]).unwrap();
        zip.insert(zip.len() - 22, 0);
        assert_eq!(Archive::open(&zip, 8).unwrap().directory_size(), None);
    }

    /// Only what a file is larger packed than unpacked counts, for each file.
    #[test]
    fn the_padding_is_what_files_are_larger_packed() {
        assert_eq!(Archive::open(&store(&[("a", "first"), ("b", "second")]).unwrap(), 8).unwrap().padding(), 0);
        let mut zip = deflate(&[("a", &[0; 100][..]), ("b", b"second")], FIXED_TIME, || false).unwrap();
        assert_eq!(Archive::open(&zip, 8).unwrap().padding(), 0, "a file that packs smaller takes nothing off");
        // The size of the last file, 24 bytes into its record: a 46-byte header and a 1-byte name.
        let at = zip.len() - 22 - 47 + 24;
        zip[at..at + 4].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(Archive::open(&zip, 8).unwrap().padding(), 4);
    }
}
