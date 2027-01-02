//! A recovery folder can also be the Desktop. Never adopt an existing folder, and never infer
//! ownership of a file from its folder or name (#9667). Keep native document, JSON and image
//! formats unchanged. A missing or stale receipt makes a copy read-only, not disposable. Only a
//! file that was cut short or overwritten can go with a stale receipt ([`Entry::remove_damaged`]),
//! once the person has named its copy.

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};
use unicode_normalization::UnicodeNormalization as _;

use super::FolderStore;
use crate::store::{is_plain, open_plain, read_capped_plain};

pub(super) const MARK: &str = ".vectorcraft-recovery-area";
const MAGIC: &[u8] = b"VectorCraft Data Recovery v1\n";
const ID: usize = 16;
const AREA: usize = MAGIC.len() + ID + 32;
const RECEIPT: usize = 32 + 32 + 32;
/// How the name of a receipt begins. The key of its entry follows, as 64 hex digits.
const RECEIPT_NAME: &str = ".vc-";

fn create(path: &Path, bytes: &[u8]) -> Result<(), String> {
    vectorcraft_format::write_new_with(path, |f| f.write_all(bytes)).map_err(|e| FolderStore::file_error(path, &e))
}

/// Bind even a complete copy of an area in a different folder to its original location. This
/// distinguishes accidental copies, not deliberate forgery by someone who can write this folder.
fn identity(dir: &Path, id: &[u8]) -> Option<Vec<u8>> {
    let path = dir.canonicalize().ok()?;
    let tag = Sha256::new().chain_update(MAGIC).chain_update(id).chain_update(path.as_os_str().as_encoded_bytes()).finalize();
    Some([MAGIC, id, &tag].concat())
}

pub(super) fn mark_new(dir: &Path) -> Result<(), String> {
    let mut id = [0; ID];
    getrandom::fill(&mut id).map_err(|e| e.to_string())?;
    let bytes = identity(dir, &id).ok_or("could not identify the new recovery folder")?;
    create(&dir.join(MARK), &bytes)
}

/// Every marker check reads at most its fixed size plus one byte, without following a link.
pub(super) fn marker(dir: &Path) -> Option<Vec<u8>> {
    FolderStore::own_area(dir).ok()?;
    let bytes = read_capped_plain(&dir.join(MARK), AREA as u64).ok()?;
    let id = bytes.strip_prefix(MAGIC)?.get(..ID)?;
    (identity(dir, id)? == bytes).then_some(bytes)
}

/// Is the marker missing, or another one than this folder's? One that can't be read now is not.
fn marker_replaced(dir: &Path) -> bool {
    let path = dir.join(MARK);
    match fs::symlink_metadata(&path) {
        Err(e) => return FolderStore::is_gone(&e),
        Ok(m) if !is_plain(&m) || m.len() != AREA as u64 => return true,
        Ok(_) => {}
    }
    let Ok(bytes) = read_capped_plain(&path, AREA as u64) else { return false };
    match bytes.strip_prefix(MAGIC).and_then(|rest| rest.get(..ID)) {
        Some(id) => identity(dir, id).is_some_and(|own| own != bytes),
        None => true,
    }
}

/// Write the lock file of marked area `dir`. Another session can publish it first: that one is
/// this area's lock file too, and the caller locks it.
pub(super) fn create_lock(dir: &Path, path: &Path) -> Result<(), String> {
    let bytes = marker(dir).ok_or("not an owned recovery area")?;
    let digest = Sha256::digest(bytes);
    match vectorcraft_format::write_new_with(path, |f| f.write_all(&digest)) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(FolderStore::file_error(path, &e)),
        _ => Ok(()),
    }
}

/// What the lock file holds, at most one byte more than the store writes. Read through the locked
/// handle: Windows can refuse a second handle while it is locked.
fn lock_content(file: &fs::File) -> std::io::Result<Vec<u8>> {
    let mut bytes = [0; 33];
    #[cfg(unix)]
    let read = std::os::unix::fs::FileExt::read_at(file, &mut bytes, 0);
    #[cfg(windows)]
    let read = std::os::windows::fs::FileExt::seek_read(file, &mut bytes, 0);
    #[cfg(not(any(unix, windows)))]
    let read = std::io::Seek::rewind(&mut &*file).and_then(|_| (&*file).read(&mut bytes));
    read.map(|n| bytes.iter().take(n).copied().collect())
}

pub(super) fn lock_matches(dir: &Path, file: &fs::File) -> bool {
    let Some(mark) = marker(dir) else { return false };
    lock_content(file).is_ok_and(|bytes| bytes == Sha256::digest(mark)[..])
}

/// Do the marker or the locked file show that the area is not this store's any more? A file that
/// can't be read now shows nothing.
pub(super) fn replaced(dir: &Path, file: &fs::File) -> bool {
    marker_replaced(dir) || marker(dir).is_some_and(|mark| lock_content(file).is_ok_and(|bytes| bytes != Sha256::digest(mark)[..]))
}

#[cfg(test)]
thread_local! {
    /// Tests: runs once on this thread when an entry's bytes are in place and its receipt is not.
    pub(crate) static BEFORE_RECEIPT: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

/// The name of a receipt in area folder `dir`, if it holds one. The receipt's file can be gone.
pub(super) fn receipt_in(dir: &Path) -> std::io::Result<Option<String>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if FolderStore::is_gone(&e) => return Ok(None),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let name = entry?.file_name();
        let key = name.to_str().and_then(|name| name.strip_prefix(RECEIPT_NAME));
        if key.is_some_and(|key| key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit())) {
            return Ok(name.to_str().map(str::to_string));
        }
    }
    Ok(None)
}

/// The hidden receipt is beside its file. Its name is short even at the component length limit.
/// Neither an unrelated receipt nor an unrelated file at the original name grants ownership.
pub(super) struct Entry<'a> {
    file: &'a Path,
    receipt: PathBuf,
    key: [u8; 32],
}

impl<'a> Entry<'a> {
    pub(super) fn new(file: &'a Path) -> Option<Self> {
        let dir = file.parent()?;
        let area = marker(dir)?;
        let name: String = file.file_name()?.to_str()?.nfc().collect();
        let key: [u8; 32] = Sha256::new().chain_update(area).chain_update(name).finalize().into();
        Some(Self { file, receipt: dir.join(format!("{RECEIPT_NAME}{}", vectorcraft_engine_base::to_hex(&key))), key })
    }

    pub(super) fn available(&self) -> bool {
        [self.file, &self.receipt].iter().all(|p| fs::symlink_metadata(p).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound))
    }

    /// Fast rejection for an ordinary replacement, including an identical copy on a new inode.
    /// This hint alone never authorizes removing or replacing a file.
    fn stamp(meta: &fs::Metadata) -> Option<[u8; 32]> {
        let modified = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
        let mut hash = Sha256::new().chain_update(meta.len().to_le_bytes()).chain_update(modified.as_nanos().to_le_bytes());
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            hash.update(meta.ino().to_le_bytes());
            hash.update(meta.dev().to_le_bytes());
        }
        #[cfg(windows)]
        hash.update(std::os::windows::fs::MetadataExt::creation_time(meta).to_le_bytes());
        Some(hash.finalize().into())
    }

    /// The bytes of the receipt, if it is whole and this entry's. Its stamp and digest can be stale.
    fn read_receipt(&self) -> Option<Vec<u8>> {
        let proof = read_capped_plain(&self.receipt, RECEIPT as u64).ok()?;
        (proof.len() == RECEIPT && proof.starts_with(&self.key)).then_some(proof)
    }

    fn recorded(&self, meta: &fs::Metadata) -> Option<Vec<u8>> {
        let proof = self.read_receipt()?;
        (is_plain(meta) && proof.get(32..64)? == Self::stamp(meta)?).then_some(proof)
    }

    pub(super) fn current(&self) -> bool {
        fs::symlink_metadata(self.file).is_ok_and(|m| self.recorded(&m).is_some())
    }

    /// Check the short receipt before opening the payload. Stream, don't allocate a second
    /// document. Also cap the stream if the file grows during verification.
    fn verified(&self) -> Option<Vec<u8>> {
        let meta = fs::symlink_metadata(self.file).ok()?;
        let proof = self.recorded(&meta)?;
        let size = meta.len();
        let f = crate::store::open_no_link(self.file).ok()?;
        if !is_plain(&f.metadata().ok()?) {
            return None;
        }
        let mut hash = Sha256::new();
        let mut reader = (&f).take(size.saturating_add(1));
        let mut buf = [0; 16384];
        loop {
            let n = reader.read(&mut buf).ok()?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
        }
        (reader.limit() == 1 && proof.ends_with(&hash.finalize()) && FolderStore::still_named(&f, self.file)).then_some(proof)
    }

    pub(super) fn owned(&self) -> bool {
        self.verified().is_some()
    }

    /// Write the entry and its receipt. Canceled work stops before the entry, never between the
    /// two: without its receipt the entry could not be replaced or removed again.
    pub(super) fn write(&self, bytes: &[u8]) -> Result<(), String> {
        vectorcraft_doc::cancel::check().map_err(|e| e.to_string())?;
        super::uncancelable(|| self.write_both(bytes))
    }

    fn write_both(&self, bytes: &[u8]) -> Result<(), String> {
        let digest = Sha256::digest(bytes);
        let previous = read_capped_plain(&self.receipt, RECEIPT as u64).ok();
        if fs::symlink_metadata(self.file).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
            // A cleaner may have removed just the payload. Only reuse a receipt for the exact
            // bytes we are recreating (e.g. the empty keeps- entry). Never adopt a collision.
            if let Some(proof) = &previous {
                if proof.len() != RECEIPT || !proof.starts_with(&self.key) || !proof.ends_with(&digest) {
                    return Err(self.foreign());
                }
            } else if !self.available() {
                return Err(self.foreign());
            }
            create(self.file, bytes)?;
        } else {
            let proof = self.verified().ok_or_else(|| self.foreign())?;
            if proof.ends_with(&digest) {
                return Ok(());
            }
            vectorcraft_format::write_atomic(self.file, bytes).map_err(|e| FolderStore::file_error(self.file, &e))?;
        }
        #[cfg(test)]
        if let Some(run) = BEFORE_RECEIPT.take() {
            run();
        }
        // Publish the receipt last. An interruption leaves readable bytes with no authority to
        // replace or delete them. The next recovery save must choose another stem in that case.
        let meta = fs::symlink_metadata(self.file).map_err(|e| FolderStore::file_error(self.file, &e))?;
        let stamp = Self::stamp(&meta).ok_or_else(|| self.foreign())?;
        let next = [&self.key[..], &stamp, &digest].concat();
        match previous {
            None => create(&self.receipt, &next),
            Some(proof) if self.matches(&proof) => {
                vectorcraft_format::write_atomic(&self.receipt, &next).map_err(|e| FolderStore::file_error(&self.receipt, &e))
            }
            Some(_) => Err(self.foreign()),
        }
    }

    pub(super) fn remove(&self) -> Result<(), String> {
        let proof = self.verified().ok_or_else(|| self.foreign())?;
        FolderStore::removed(self.file, fs::remove_file(self.file))?;
        if !self.matches(&proof) {
            return Err(self.foreign());
        }
        FolderStore::removed(&self.receipt, fs::remove_file(&self.receipt))
    }

    /// Has this store written the entry, whatever the file holds by now?
    pub(super) fn has_receipt(&self) -> bool {
        self.read_receipt().is_some()
    }

    /// Remove the receipt of an entry whose file is gone.
    pub(super) fn remove_receipt(&self) -> Result<(), String> {
        if !self.has_receipt() {
            return Ok(());
        }
        if !fs::symlink_metadata(self.file).is_err_and(|e| FolderStore::is_gone(&e)) {
            return Err(self.foreign());
        }
        FolderStore::removed(&self.receipt, fs::remove_file(&self.receipt))
    }

    /// Remove the file and its receipt if its bytes satisfy `damaged`. Returns whether the file is gone.
    /// A file without a receipt, one that is too large to check, or one whose length changes stays.
    pub(super) fn remove_damaged(&self, damaged: &dyn Fn(&[u8]) -> bool) -> Result<bool, String> {
        if !self.has_receipt() {
            return Ok(fs::symlink_metadata(self.file).is_err_and(|e| FolderStore::is_gone(&e)));
        }
        match open_plain(self.file) {
            Ok(file) => {
                let failed = |e: std::io::Error| FolderStore::file_error(self.file, &e);
                let Some(bytes) = FolderStore::read_for_damage(&file).map_err(failed)? else {
                    return Ok(false);
                };
                if !(damaged(&bytes) && FolderStore::still_named(&file, self.file)) {
                    return Ok(false);
                }
                drop(file);
                FolderStore::removed(self.file, fs::remove_file(self.file))?;
            }
            Err(_) if fs::symlink_metadata(self.file).is_err_and(|e| FolderStore::is_gone(&e)) => {}
            Err(e) => return Err(format!("{}: {e}", self.file.display())),
        }
        FolderStore::removed(&self.receipt, fs::remove_file(&self.receipt)).map(|()| true)
    }

    fn matches(&self, proof: &[u8]) -> bool {
        read_capped_plain(&self.receipt, RECEIPT as u64).is_ok_and(|b| b == proof)
    }

    fn foreign(&self) -> String {
        format!("{}: not an app-owned recovery entry", self.file.display())
    }
}
