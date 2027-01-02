//! Data Recovery: copies of modified documents kept in a recovery store, so a crash loses at most
//! the last few minutes of work.
//!
//! - `file.recovery.save` writes a copy of every modified document changed since its last copy
//!   (the app runs it every Preferences → File Handling → Data Recovery interval, in the
//!   background like Background Save: [`jobs`] snapshots, [`RecoveryJob::write`] encodes and
//!   stores, [`RecoveryJob::finish`] records the copy). While a dialog's live preview is on show,
//!   the copy holds the document without it, as a save does ([`DocState::confirmed_doc`]).
//! - A copy is removed when its document is saved, reverted or closed ([`forget`]), so copies
//!   left in the store after the app has quit are what a crash left behind:
//!   `file.recovery.list` lists them, `file.recovery.restore` opens them as
//!   "<name> [Recovered]" (modified, never saved, the original path remembered for Save As) and
//!   `file.recovery.discard` deletes them. The copy of a document whose save went without the flush of
//!   its folder stays until that folder has been flushed, and is not among them while the saved file is
//!   on disk ([`kept`]).
//!
//! Every running app (each browser tab) keeps its copies in an area of its own, `<area>/…`, and
//! holds it while it runs: a lock on the area for its lifetime where the store has locks (folders:
//! [`FolderStore`]), else a heartbeat it refreshes ([`heartbeat`]; browser storage) plus, where the
//! store can, an announcement that lasts as long as the app ([`RecoveryStore::announce`]: the
//! browser's Web Locks). Only areas nobody holds any more (their app is gone) are offered, and
//! while their copies are restored or discarded the area is held, so two apps launched together
//! never both take it. An area's lock file or folder can be removed while its app runs, so each
//! recovery save and heartbeat checks that the lock still holds the area, and locks it again or
//! takes a new area. The copies it had in the old area stay there until it has written them again
//! in the new one, and an entry `<new area>/keeps-<old area>` ([`mark_left`]) tells other apps
//! that those copies belong to a running app, so none of them offers or discards them meanwhile.
//!
//! A heartbeat alone can't tell a gone app from one whose timers stopped (a background tab), so
//! when unsure an area counts as held, and its app repairs what another app did meanwhile: each
//! heartbeat and each recovery save write again the copies missing from its area ([`repair`]), and
//! a heartbeat newer than the one another app wrote when taking the area over marks it running
//! again.
//!
//! Each copy is two entries: `<area>/<file>.vectorcraft` (the native document, written as a save
//! writes it, without its images) and `<area>/<file>.json` (its title, original path and format,
//! when it was written, and its images). The images are entries of their own, `<area>/img-…blob`,
//! named by their content and shared by the area's copies: a copy written again writes only the
//! images that changed, and the images no copy names any more go. Copies written before images
//! were kept apart (the images in the document entry) still restore. The store is a folder on the desktop ([`FolderStore`]: the `recoveryFolder`
//! preference, else the folder the app sets), browser storage on the web, or any
//! [`RecoveryStore`] the host installs (tests use [`MemoryStore`]).

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
#[cfg(not(target_arch = "wasm32"))]
use std::io::Read as _;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vectorcraft_doc::{Document, ImageBlob};
use vectorcraft_format::Damage;

use super::fileio::{self, SAVE_FORMATS, SaveJob, SaveMode, SavePlan};
use super::{CommandSpec, EngineError, Result, Session, bad, cmd, text_param};
use crate::DocState;
use crate::doc_state::{CONVERTED_MARK, RECOVERED_MARK};

/// Documents with more objects than this are complex: with Preferences → Turn off Data Recovery
/// for complex documents, they get no recovery copy.
pub const COMPLEX_OBJECTS: usize = 20_000;

/// The extension of a copy's document entry.
const DOC_EXT: &str = ".vectorcraft";
/// The extension of a copy's details entry.
const META_EXT: &str = ".json";
/// The extension of an image entry (see [`blob_name`]).
const BLOB_EXT: &str = ".blob";
/// The heartbeat entry of an area in a store without locks: when its app last said it runs (Unix
/// seconds, as text).
const BEAT: &str = "heartbeat";
/// The start of an entry `<area>/keeps-<left area>`: the app holding `<area>` still keeps the copies
/// it left in `<left area>` ([`mark_left`]).
const KEEPS: &str = "keeps-";

mod kept;
#[cfg(not(target_arch = "wasm32"))]
mod ownership;
pub(crate) use kept::{FileVersion, UnflushedFile, saved};
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use ownership::BEFORE_RECEIPT;

/// The least time without a heartbeat after which an area's app counts as gone (seconds); else
/// three Data Recovery intervals.
const MIN_STALE: i64 = 180;
/// How often a running app refreshes its heartbeat (seconds).
pub const HEARTBEAT_EVERY: f64 = 60.0;

/// Holds an area while it lives (dropping it releases the lock).
pub type Hold = Box<dyn std::any::Any + Send + Sync>;
type SharedHold = Arc<dyn std::any::Any + Send + Sync>;
type WeakHold = std::sync::Weak<dyn std::any::Any + Send + Sync>;

/// Run `f`, writes that belong together, to its end: canceling the work around it does not stop it.
fn uncancelable<T>(f: impl FnOnce() -> T) -> T {
    vectorcraft_doc::cancel::scope(&vectorcraft_doc::cancel::CancelToken::new(), None, f)
}

/// Finish retiring the same empty, previously owned directory after its lock has closed.
pub type AfterUnlock = Box<dyn FnOnce() -> std::result::Result<(), String>>;

/// What [`RecoveryStore::lock`] got.
pub enum Lock {
    /// The area is ours until the hold is dropped.
    Held(Hold),
    /// A running app holds it.
    Busy,
    /// The store has no locks: areas are held with heartbeats.
    Unsupported,
    /// The store can't prove it made the area, and the area has no lock file: no app holds it and
    /// none can. Its copies can be read, never changed.
    ReadOnly,
}

/// Where recovery copies are kept: named entries of bytes, `<area>/<name>`. Called from the UI
/// thread and the background worker.
pub trait RecoveryStore: Send + Sync {
    /// The names of the entries (`<area>/<name>`).
    fn list(&self) -> std::result::Result<Vec<String>, String>;
    fn read(&self, name: &str) -> std::result::Result<Vec<u8>, String>;
    /// Create or replace an entry (a failed write must not leave a damaged entry behind).
    fn write(&self, name: &str, bytes: &[u8]) -> std::result::Result<(), String>;
    /// Delete an entry (one that isn't there is no error).
    fn remove(&self, name: &str) -> std::result::Result<(), String>;
    /// Where the entries are, as the user knows it (a folder, "browser storage").
    fn location(&self) -> String;
    /// Is [`RecoveryStore::location`] a folder on this computer (default: no)?
    fn in_folder(&self) -> bool {
        false
    }
    /// The areas in the store (default: those with entries).
    fn areas(&self) -> std::result::Result<Vec<String>, String> {
        let names = self.list()?;
        let set: BTreeSet<String> = names.iter().filter_map(|n| n.split_once('/')).map(|(a, _)| a.to_string()).collect();
        Ok(set.into_iter().collect())
    }
    /// List one area strictly. Housekeeping must never reason from a partial list.
    fn list_area(&self, area: &str) -> std::result::Result<Vec<String>, String> {
        Ok(self.list()?.into_iter().filter(|n| n.split_once('/').is_some_and(|(a, _)| a == area)).collect())
    }
    /// Hold area `area` exclusively, if the store has locks (default: it hasn't).
    fn lock(&self, _area: &str) -> std::result::Result<Lock, String> {
        Ok(Lock::Unsupported)
    }
    /// Does `hold`, which [`RecoveryStore::lock`] gave for area `area`, still hold it? A lock on a
    /// file or folder that was removed or replaced since holds nothing; when that can't be told now,
    /// it does (default: it does).
    fn still_held(&self, _area: &str, _hold: &(dyn std::any::Any + Send + Sync)) -> bool {
        true
    }
    /// Is it certain that `hold` still holds area `area`? [`RecoveryStore::still_held`] keeps a hold
    /// that can't be checked now; writing or removing entries needs this one (default: the same).
    fn surely_held(&self, area: &str, hold: &(dyn std::any::Any + Send + Sync)) -> bool {
        self.still_held(area, hold)
    }
    /// Stores without locks: also hold area `area` in a way other apps can see that lasts exactly as
    /// long as this app runs, if the store has one (the browser's Web Locks) → it, until dropped.
    fn announce(&self, _area: &str) -> Option<Hold> {
        None
    }
    /// Stores without locks: does a running app hold area `area` by [`RecoveryStore::announce`]?
    /// `None`: the store can't tell (heartbeats alone decide). A store that can tell but isn't sure
    /// right now says `Some(true)`: a copy kept loses nothing, one deleted may.
    fn announced(&self, _area: &str) -> Option<bool> {
        None
    }
    /// Is this an app-owned area (default: yes for stores scoped to the application)? A folder
    /// without proof of ownership can only be read, never modified or tidied.
    fn made(&self, _area: &str) -> bool {
        true
    }
    /// Even in a store-made folder, a file can have been added or replaced by someone else.
    fn owns(&self, _name: &str) -> bool {
        true
    }
    /// Cheap receipt and metadata check for non-destructive reads. A mutation must still
    /// verify the bytes at the point of use.
    fn recorded(&self, name: &str) -> bool {
        self.owns(name)
    }
    /// Has this store written an entry of this name, whatever it holds by now (default: yes)? That
    /// alone never allows a change of it.
    fn wrote(&self, _name: &str) -> bool {
        true
    }
    /// When the entry was last written, in Unix seconds (default: not known).
    fn written(&self, _name: &str) -> Option<i64> {
        None
    }
    /// The damage of the document entry `name`, if it was cut short or overwritten.
    fn damage(&self, name: &str) -> Option<Damage> {
        vectorcraft_format::damage(&self.read(name).ok()?)
    }
    /// Delete an entry that this store wrote ([`RecoveryStore::wrote`]) if the bytes it holds are
    /// `damaged` → whether it is gone. Only for a copy the person named, in an area the caller holds.
    fn remove_damaged(&self, name: &str, damaged: &dyn Fn(&[u8]) -> bool) -> std::result::Result<bool, String> {
        if !damaged(&self.read(name)?) {
            return Ok(false);
        }
        self.remove(name).map(|()| true)
    }
    /// Delete the receipt that entry `name` left, which is gone itself (default: the store has no receipts).
    fn remove_receipt(&self, _name: &str) -> std::result::Result<(), String> {
        Ok(())
    }
    /// A receipt that is left in `area`, whether its entry is there or gone (default: the store has none).
    fn receipt_in(&self, _area: &str) -> std::result::Result<Option<String>, String> {
        Ok(None)
    }
    /// Is an unlisted image slot also clear of links and leftover receipts?
    fn free_entry(&self, _name: &str) -> bool {
        true
    }
    /// A new copy must have two unused names, including on case-insensitive file systems.
    fn available(&self, _stem: &str) -> bool {
        true
    }
    /// Retire an empty, owned area. The caller holds the area until this returns.
    fn retire(&self, area: &str, _hold: Option<&(dyn std::any::Any + Send + Sync)>) -> std::result::Result<Option<AfterUnlock>, String> {
        self.remove_area(area);
        Ok(None)
    }
    /// Release an empty area while it is held (stores that need no work after unlock).
    fn remove_area(&self, _area: &str) {}
    /// Remove area `area`'s folder if it is empty, after [`RecoveryStore::remove_area`] and after the
    /// caller let the area go. On some file systems a file that is open is removed only when it is
    /// closed, so `remove_area` leaves the folder there while the area is held.
    fn remove_empty_area(&self, _area: &str) {}
    /// The clock heartbeats are judged by (Unix seconds; `None`: none, so no area counts as gone).
    fn now(&self) -> Option<i64> {
        vectorcraft_doc::metadata::now_unix()
    }
}

/// A store in memory (tests, and hosts without storage). Areas are locked in memory, so sessions
/// sharing one store behave like apps sharing a folder; [`MemoryStore::without_locks`] uses
/// heartbeats like browser storage, judged by a clock tests set ([`MemoryStore::set_now`]), and
/// [`MemoryStore::announcing`] adds announcements like the browser's Web Locks.
pub struct MemoryStore {
    entries: Mutex<BTreeMap<String, Vec<u8>>>,
    held: Arc<Mutex<BTreeSet<String>>>,
    locks: bool,
    announces: bool,
    now: Mutex<Option<i64>>,
}

impl Default for MemoryStore {
    fn default() -> Self {
        Self { entries: Default::default(), held: Default::default(), locks: true, announces: false, now: Mutex::new(Some(1_000_000)) }
    }
}

impl MemoryStore {
    /// A store without locks: areas are held with heartbeats.
    pub fn without_locks() -> Self {
        Self { locks: false, ..Self::default() }
    }

    /// A store without locks whose apps also announce the areas they hold for as long as they run
    /// (as the browser's Web Locks do).
    pub fn announcing() -> Self {
        Self { announces: true, ..Self::without_locks() }
    }

    fn hold(&self, area: &str) -> Option<Hold> {
        if !self.held.lock().unwrap_or_else(|e| e.into_inner()).insert(area.to_string()) {
            return None;
        }
        Some(Box::new(MemoryHold { held: self.held.clone(), area: area.to_string() }))
    }

    /// Set the clock heartbeats are judged by.
    pub fn set_now(&self, t: i64) {
        *self.now.lock().unwrap_or_else(|e| e.into_inner()) = Some(t);
    }

    fn entries(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Vec<u8>>> {
        self.entries.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// An area of a [`MemoryStore`] held until dropped.
struct MemoryHold {
    held: Arc<Mutex<BTreeSet<String>>>,
    area: String,
}

impl Drop for MemoryHold {
    fn drop(&mut self) {
        self.held.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.area);
    }
}

impl RecoveryStore for MemoryStore {
    fn list(&self) -> std::result::Result<Vec<String>, String> {
        Ok(self.entries().keys().cloned().collect())
    }
    fn read(&self, name: &str) -> std::result::Result<Vec<u8>, String> {
        self.entries().get(name).cloned().ok_or_else(|| format!("{name}: no such recovery entry"))
    }
    fn write(&self, name: &str, bytes: &[u8]) -> std::result::Result<(), String> {
        self.entries().insert(name.to_string(), bytes.to_vec());
        Ok(())
    }
    fn remove(&self, name: &str) -> std::result::Result<(), String> {
        self.entries().remove(name);
        Ok(())
    }
    fn location(&self) -> String {
        "memory".into()
    }
    fn lock(&self, area: &str) -> std::result::Result<Lock, String> {
        if !self.locks {
            return Ok(Lock::Unsupported);
        }
        Ok(self.hold(area).map_or(Lock::Busy, Lock::Held))
    }
    fn announce(&self, area: &str) -> Option<Hold> {
        if !self.announces {
            return None;
        }
        self.hold(area)
    }
    fn announced(&self, area: &str) -> Option<bool> {
        self.announces.then(|| self.held.lock().unwrap_or_else(|e| e.into_inner()).contains(area))
    }
    fn now(&self) -> Option<i64> {
        *self.now.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A folder of files (desktop): an area is a sub-folder whose `.lock` file its app keeps locked
/// while it runs. Created when the first copy is written.
#[cfg(not(target_arch = "wasm32"))]
pub struct FolderStore(std::path::PathBuf);

/// The lock file of a [`FolderStore`] area.
#[cfg(not(target_arch = "wasm32"))]
const LOCK_FILE: &str = ".lock";

/// The size up to which [`FolderStore`] checks a file for damage without a look at the free memory.
#[cfg(not(target_arch = "wasm32"))]
const CHECKED_FREELY: u64 = 256 << 20;

#[cfg(not(target_arch = "wasm32"))]
impl FolderStore {
    pub fn new(folder: impl Into<std::path::PathBuf>) -> Self {
        Self(folder.into())
    }

    /// Is `part` a plain file or folder name (no separators, not hidden)?
    fn plain(part: &str) -> bool {
        !part.starts_with('.') && std::path::Path::new(part).file_name().is_some_and(|f| f == part)
    }

    /// Is `name` an area's name as [`claim`] makes them (`<digits>-<digits>`)? Other folders in the
    /// recovery folder are no areas.
    fn area_name(name: &str) -> bool {
        let digits = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
        name.split_once('-').is_some_and(|(a, b)| digits(a) && digits(b))
    }

    /// Is `stem` a copy's file name, without extension, as older versions made them
    /// (`<title>-<number>`)?
    fn old_copy_stem(stem: &str) -> bool {
        stem.rsplit_once('-').is_some_and(|(_, n)| n == "x" || !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    }

    fn marked(dir: &std::path::Path) -> bool {
        ownership::marker(dir).is_some()
    }

    /// Is there room to read a file of `len` bytes to look for damage?
    fn room_to_check(len: u64) -> bool {
        len <= CHECKED_FREELY || vectorcraft_doc::source::need_memory(len).is_ok()
    }

    /// Read the open file for a damage check if it fits in memory and its length matches the read.
    fn read_for_damage(file: &std::fs::File) -> std::io::Result<Option<Vec<u8>>> {
        let len = file.metadata()?.len();
        if !Self::room_to_check(len) {
            return Ok(None);
        }
        Self::read_if_length(file, len)
    }

    /// Read at most one byte beyond `len` to detect whether the length still matches. The memory for
    /// them is taken at once, since a buffer that grows takes up to twice as much.
    pub(crate) fn read_if_length(file: &std::fs::File, len: u64) -> std::io::Result<Option<Vec<u8>>> {
        let most = len.saturating_add(1);
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(usize::try_from(most).map_err(std::io::Error::other)?)?;
        file.take(most).read_to_end(&mut bytes)?;
        Ok((bytes.len() as u64 == len).then_some(bytes))
    }

    /// Make area folder `dir` (and the store's folder) unless it is there, marked as made by this
    /// store (`ownership::marker`). A folder that is there already stays as it is.
    fn make_area(&self, dir: &std::path::Path) -> std::result::Result<(), String> {
        Self::create_area(&self.0)?;
        let mut builder = std::fs::DirBuilder::new();
        // Not recursive: whether this call made the folder tells whether it is the store's.
        builder.recursive(false);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        match builder.create(dir) {
            // A folder left without its mark would stay there for good.
            Ok(()) => uncancelable(|| ownership::mark_new(dir)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
            Err(e) => Err(Self::folder_error(dir, &e, true)),
        }
    }

    /// The folder of area `area`.
    fn area(&self, area: &str) -> std::result::Result<std::path::PathBuf, String> {
        if !Self::plain(area) {
            return Err(format!("`{area}` is no recovery area name"));
        }
        Ok(self.0.join(area))
    }

    /// The file of entry `name` (`<area>/<file>`: anything else is refused).
    fn file(&self, name: &str) -> std::result::Result<std::path::PathBuf, String> {
        match name.split_once('/') {
            Some((area, file)) if Self::plain(file) => Ok(self.area(area)?.join(file)),
            _ => Err(format!("`{name}` is no recovery entry name")),
        }
    }

    /// Create area folder `dir`, and the store's folder when it is missing. On Unix every folder
    /// made here is owner-only (`0o700`): the copies are unsaved documents, and with the default
    /// mode other accounts on the machine could read them. A store folder that already exists
    /// keeps its mode, since it can be one the user picked in Preferences.
    fn create_area(dir: &std::path::Path) -> std::result::Result<(), String> {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(dir).map_err(|e| Self::folder_error(dir, &e, true))
    }

    /// The first folder on the way to `dir` (`dir` included), from the top down, that is not a
    /// folder (`true`) or is missing (`false`). None when every one of them is a folder or one of
    /// them can't be checked.
    fn in_the_way(dir: &std::path::Path) -> Option<(&std::path::Path, bool)> {
        let mut way: Vec<&std::path::Path> = dir.ancestors().filter(|p| !p.as_os_str().is_empty()).collect();
        way.reverse();
        for p in way {
            match std::fs::metadata(p) {
                Ok(m) if m.is_dir() => {}
                Ok(_) => return Some((p, true)),
                Err(m) if m.kind() == std::io::ErrorKind::NotFound => return Some((p, false)),
                Err(_) => return None,
            }
        }
        None
    }

    /// The message for error `e` on folder `dir`, which was being made (`making`) or read. It
    /// names the first folder on the way to `dir` that is not a folder, or is missing (when
    /// `making`, the one that couldn't be made), and otherwise `dir`.
    fn folder_error(dir: &std::path::Path, e: &std::io::Error, making: bool) -> String {
        match Self::in_the_way(dir) {
            Some((p, true)) => format!("{} is not a folder: {e}", p.display()),
            Some((p, false)) if making => format!("couldn't make {}: {e}", p.display()),
            Some((p, false)) if p != dir => format!("{} is missing", p.display()),
            _ => format!("{}: {e}", dir.display()),
        }
    }

    /// The message for error `e` on file `f`. It names the first folder on the way to `f` that is
    /// not a folder or is missing, and otherwise `f`.
    fn file_error(f: &std::path::Path, e: &std::io::Error) -> String {
        match f.parent().and_then(Self::in_the_way) {
            Some((p, true)) => format!("{} is not a folder: {e}", p.display()),
            Some((p, false)) => format!("{} is missing", p.display()),
            None => format!("{}: {e}", f.display()),
        }
    }

    /// The outcome `r` of removing file `f`. A file that is not there counts as removed, unless a
    /// file is on the way to it: Windows reports that as a missing file, and it is named as for a
    /// listing.
    pub(crate) fn removed(f: &std::path::Path, r: std::io::Result<()>) -> std::result::Result<(), String> {
        match r {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => match f.parent().and_then(Self::in_the_way) {
                Some((p, true)) => Err(format!("{} is not a folder: {e}", p.display())),
                _ => Ok(()),
            },
            Err(e) => Err(Self::file_error(f, &e)),
            Ok(()) => Ok(()),
        }
    }

    /// Refuse area folder `dir` unless it is a folder itself, not a link to one, and (on Unix)
    /// belongs to this account. Listing areas leaves links out, so a name another account had
    /// linked to a folder of its own in a shared recovery folder looked free, and claiming it
    /// wrote the copies through the link.
    fn own_area(dir: &std::path::Path) -> std::result::Result<(), String> {
        let m = std::fs::symlink_metadata(dir).map_err(|e| Self::folder_error(dir, &e, false))?;
        Self::not_own(&m).map_or(Ok(()), |why| Err(format!("{}: {why}", dir.display())))
    }

    /// Why the folder with metadata `m`, read without following a link, can't be an area of this
    /// account ([`Self::own_area`]), if it can't.
    fn not_own(m: &std::fs::Metadata) -> Option<&'static str> {
        if !m.is_dir() || crate::store::is_link_entry(m) {
            return Some("not a folder of its own");
        }
        #[cfg(unix)]
        if std::os::unix::fs::MetadataExt::uid(m) != rustix::process::geteuid().as_raw() {
            return Some("belongs to another account");
        }
        None
    }

    /// Does error `e` on reading a file or folder show that it is not there (on Unix also that a
    /// file took the place of its folder)? Any other error says nothing about it.
    fn is_gone(e: &std::io::Error) -> bool {
        matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory)
    }

    /// The plain names of the files (or, `dirs`, folders) in `dir`; none when it doesn't exist.
    /// A file on the way to `dir` is an error: Windows reports such a folder as missing.
    fn names(dir: &std::path::Path, dirs: bool) -> std::result::Result<Vec<String>, String> {
        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return match Self::in_the_way(dir) {
                    Some((p, true)) => Err(format!("{} is not a folder: {e}", p.display())),
                    _ => Ok(vec![]),
                };
            }
            Err(e) => return Err(Self::folder_error(dir, &e, false)),
        };
        let mut names = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| Self::folder_error(dir, &e, false))?;
            let kind = entry.file_type().map_err(|e| Self::file_error(&entry.path(), &e))?;
            // Leave out lock files and files left by an interrupted atomic write.
            if (if dirs { kind.is_dir() } else { kind.is_file() })
                && let Some(name) = entry.file_name().to_str().filter(|n| Self::plain(n))
            {
                names.push(name.to_string());
            }
        }
        Ok(names)
    }

    /// Lock area folder `dir`, which was just made. Another app tidies an empty area away
    /// (`tidy`) by removing its lock file and folder while it holds the lock. So when the folder
    /// or the lock file is gone by now, or the lock taken is on a lock file the folder no longer
    /// has, that app had the area: it is [`Lock::Busy`], and the caller tries another one.
    pub(crate) fn lock_area(dir: &std::path::Path) -> std::result::Result<Lock, String> {
        if let Err(e) = Self::own_area(dir) {
            let gone = std::fs::symlink_metadata(dir).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
            return if gone { Ok(Lock::Busy) } else { Err(e) };
        }
        let path = dir.join(LOCK_FILE);
        if Self::marked(dir) {
            ownership::create_lock(dir, &path)?;
            // Another session can have made it first, or something else can be there by now.
            match std::fs::symlink_metadata(&path) {
                Ok(m) if !crate::store::is_plain(&m) => Ok(Lock::Busy),
                _ => Self::open_lock(&path),
            }
        } else if std::fs::symlink_metadata(&path).is_ok_and(|m| crate::store::is_plain(&m)) {
            Self::open_lock(&path)
        } else {
            Err(format!("{}: not an owned recovery area", dir.display()))
        }
    }

    fn open_lock(path: &std::path::Path) -> std::result::Result<Lock, String> {
        match std::fs::OpenOptions::new().read(true).write(true).open(path) {
            Ok(file) => Self::take(file, path),
            Err(e) => Self::open_failed(e, path),
        }
    }

    /// Opening lock file `path` failed with `e`. When the folder is gone by now, another app had the
    /// area: it is [`Lock::Busy`]. So it is when the lock file is there but can't be opened: some
    /// file systems keep a removed file that another app still has open until that app closes it,
    /// and refuse to open it meanwhile. A lock file that can't be made is an error.
    pub(crate) fn open_failed(e: std::io::Error, path: &std::path::Path) -> std::result::Result<Lock, String> {
        match e.kind() {
            std::io::ErrorKind::NotFound => Ok(Lock::Busy),
            std::io::ErrorKind::PermissionDenied if std::fs::symlink_metadata(path).is_ok() => Ok(Lock::Busy),
            _ => Err(Self::file_error(path, &e)),
        }
    }

    /// Lock `file`, opened as lock file `path`. The lock holds the area only while `path` still
    /// names that file.
    pub(crate) fn take(file: std::fs::File, path: &std::path::Path) -> std::result::Result<Lock, String> {
        match file.try_lock() {
            Ok(()) if Self::still_named(&file, path) => Ok(Lock::Held(Box::new(crate::store::LockedFile::new(file)))),
            Ok(()) | Err(std::fs::TryLockError::WouldBlock) => Ok(Lock::Busy),
            // The lock file was removed meanwhile, and locking it failed instead.
            Err(std::fs::TryLockError::Error(_)) if !Self::still_named(&file, path) => Ok(Lock::Busy),
            Err(std::fs::TryLockError::Error(e)) => Err(Self::file_error(path, &e)),
        }
    }

    /// Does `path` still name `file`? On Unix the two must be the same file (device and inode); on
    /// Windows they must be the same file (volume serial number and file index); elsewhere `path`
    /// must exist. A link at `path` is not followed, so it names the link and not `file`. When
    /// either file can't be read, it does not.
    pub(crate) fn still_named(file: &std::fs::File, path: &std::path::Path) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            match (file.metadata(), std::fs::symlink_metadata(path)) {
                (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
                _ => false,
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt as _;
            // FILE_FLAG_OPEN_REPARSE_POINT opens a link itself rather than its target, and
            // FILE_FLAG_BACKUP_SEMANTICS lets a folder be opened, as `same_file::Handle::from_path`
            // opens one.
            const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
            const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
            let opened = file.try_clone().and_then(same_file::Handle::from_file);
            let named = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
                .open(path)
                .and_then(same_file::Handle::from_file);
            match (opened, named) {
                (Ok(a), Ok(b)) => a == b,
                _ => false,
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = file;
            std::fs::symlink_metadata(path).is_ok()
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl RecoveryStore for FolderStore {
    fn list(&self) -> std::result::Result<Vec<String>, String> {
        let mut out = vec![];
        for area in self.areas()? {
            out.extend(self.list_area(&area)?);
        }
        Ok(out)
    }
    fn list_area(&self, area: &str) -> std::result::Result<Vec<String>, String> {
        let mut out = vec![];
        let dir = self.area(area)?;
        match std::fs::symlink_metadata(&dir) {
            Ok(m) if Self::not_own(&m).is_none() => {}
            // A link or another account's folder is no area.
            Ok(_) => return Ok(out),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(Self::folder_error(&dir, &e, false)),
        }
        let lock = dir.join(LOCK_FILE);
        let (old_lock, no_lock) = match std::fs::symlink_metadata(&lock) {
            Ok(m) => (crate::store::is_plain(&m), false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (false, true),
            Err(e) => return Err(Self::file_error(&lock, &e)),
        };
        let marked = Self::marked(&dir);
        if no_lock && !marked {
            // An older version's area whose lock file was removed. With neither sign of an area,
            // only a document named as that version named its copies, with its details beside it,
            // is a copy.
            let names: BTreeSet<String> = Self::names(&dir, false)?.into_iter().collect();
            for stem in names.iter().filter_map(|n| n.strip_suffix(DOC_EXT)).filter(|stem| Self::old_copy_stem(stem)) {
                let details = format!("{stem}{META_EXT}");
                if names.contains(&details) {
                    out.push(format!("{area}/{stem}{DOC_EXT}"));
                    out.push(format!("{area}/{details}"));
                }
            }
        } else if old_lock || marked {
            // Older versions used <title>-<number>. Keep even a missing sidecar recoverable,
            // but an ordinary native file beside an unrelated .lock is not a crash copy.
            let names = Self::names(&dir, false)?;
            for name in names {
                if let Some(stem) = name.strip_suffix(DOC_EXT)
                    && !Self::old_copy_stem(stem)
                    && !marked
                {
                    continue;
                }
                out.push(format!("{area}/{name}"));
            }
        }
        Ok(out)
    }
    fn read(&self, name: &str) -> std::result::Result<Vec<u8>, String> {
        let f = self.file(name)?;
        // Entry names come from the copy's metadata: refuse a link (or a folder another account
        // owns) that would read a file from outside the store.
        if let Some(dir) = f.parent() {
            Self::own_area(dir)?;
        }
        let m = std::fs::symlink_metadata(&f).map_err(|e| Self::file_error(&f, &e))?;
        if !crate::store::is_plain(&m) {
            return Err(format!("{}: not a plain file", f.display()));
        }
        // Metadata can be anywhere in a shared folder. Bound the work on the startup thread.
        let cap = if name.ends_with(META_EXT) { 16 * 1024 * 1024 } else { m.len().min(u64::MAX - 1) };
        crate::store::read_capped_plain(&f, cap).map_err(|e| format!("{}: {e}", f.display()))
    }
    fn write(&self, name: &str, bytes: &[u8]) -> std::result::Result<(), String> {
        let f = self.file(name)?;
        if let Some(dir) = f.parent() {
            self.make_area(dir)?;
        }
        ownership::Entry::new(&f).ok_or_else(|| format!("{}: not an app-owned recovery area", f.display()))?.write(bytes)
    }
    fn remove(&self, name: &str) -> std::result::Result<(), String> {
        let f = self.file(name)?;
        if let Err(e) = std::fs::symlink_metadata(&f) {
            return Self::removed(&f, Err(e));
        }
        ownership::Entry::new(&f).ok_or_else(|| format!("{}: not an app-owned recovery entry", f.display()))?.remove()
    }
    fn owns(&self, name: &str) -> bool {
        self.file(name).is_ok_and(|f| ownership::Entry::new(&f).is_some_and(|entry| entry.owned()))
    }
    fn recorded(&self, name: &str) -> bool {
        self.file(name).is_ok_and(|f| ownership::Entry::new(&f).is_some_and(|entry| entry.current()))
    }
    fn wrote(&self, name: &str) -> bool {
        self.file(name).is_ok_and(|f| ownership::Entry::new(&f).is_some_and(|entry| entry.has_receipt()))
    }
    fn written(&self, name: &str) -> Option<i64> {
        let modified = std::fs::symlink_metadata(self.file(name).ok()?).ok()?.modified().ok()?;
        i64::try_from(modified.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs()).ok()
    }
    fn damage(&self, name: &str) -> Option<Damage> {
        let path = self.file(name).ok()?;
        if let Some(dir) = path.parent() {
            Self::own_area(dir).ok()?;
        }
        let file = crate::store::open_plain(&path).ok()?;
        let bytes = Self::read_for_damage(&file).ok()??;
        vectorcraft_format::damage(&bytes)
    }
    fn remove_damaged(&self, name: &str, damaged: &dyn Fn(&[u8]) -> bool) -> std::result::Result<bool, String> {
        let f = self.file(name)?;
        ownership::Entry::new(&f).ok_or_else(|| format!("{}: not an app-owned recovery entry", f.display()))?.remove_damaged(damaged)
    }
    fn remove_receipt(&self, name: &str) -> std::result::Result<(), String> {
        let f = self.file(name)?;
        ownership::Entry::new(&f).map_or(Ok(()), |entry| entry.remove_receipt())
    }
    fn receipt_in(&self, area: &str) -> std::result::Result<Option<String>, String> {
        let dir = self.area(area)?;
        ownership::receipt_in(&dir).map_err(|e| Self::folder_error(&dir, &e, false))
    }
    fn free_entry(&self, name: &str) -> bool {
        self.file(name).is_ok_and(|f| ownership::Entry::new(&f).is_some_and(|entry| entry.available()))
    }
    fn available(&self, stem: &str) -> bool {
        [DOC_EXT, META_EXT].iter().all(|ext| self.free_entry(&format!("{stem}{ext}")))
    }
    fn location(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
    fn in_folder(&self) -> bool {
        true
    }
    fn areas(&self) -> std::result::Result<Vec<String>, String> {
        let mut areas: Vec<_> = Self::names(&self.0, true)?.into_iter().filter(|n| Self::area_name(n)).collect();
        areas.sort();
        Ok(areas)
    }
    fn lock(&self, area: &str) -> std::result::Result<Lock, String> {
        let dir = self.area(area)?;
        self.make_area(&dir)?;
        let path = dir.join(LOCK_FILE);
        match std::fs::symlink_metadata(&path) {
            Ok(m) if crate::store::is_plain(&m) => {
                Self::own_area(&dir)?;
                Self::open_lock(&path)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if Self::marked(&dir) {
                    Self::lock_area(&dir)
                } else {
                    Ok(if Self::own_area(&dir).is_ok() { Lock::ReadOnly } else { Lock::Busy })
                }
            }
            _ => Ok(Lock::Busy),
        }
    }
    fn made(&self, area: &str) -> bool {
        self.area(area).is_ok_and(|dir| Self::marked(&dir))
    }
    fn still_held(&self, area: &str, hold: &(dyn std::any::Any + Send + Sync)) -> bool {
        let (Some(file), Ok(dir)) = (hold.downcast_ref::<crate::store::LockedFile>().map(crate::store::LockedFile::file), self.area(area)) else {
            return false;
        };
        let path = dir.join(LOCK_FILE);
        // Only a lock file, marker or folder that is gone, or another one in its place, ends the
        // hold. One that can't be read now (a network folder that doesn't answer) still counts as
        // held.
        match std::fs::symlink_metadata(&path) {
            Ok(_) => {
                let folder = std::fs::symlink_metadata(&dir).map_or_else(|e| !Self::is_gone(&e), |m| Self::not_own(&m).is_none());
                folder && Self::still_named(file, &path) && !ownership::replaced(&dir, file)
            }
            Err(e) => !Self::is_gone(&e),
        }
    }
    fn surely_held(&self, area: &str, hold: &(dyn std::any::Any + Send + Sync)) -> bool {
        let (Some(file), Ok(dir)) = (hold.downcast_ref::<crate::store::LockedFile>().map(crate::store::LockedFile::file), self.area(area)) else {
            return false;
        };
        Self::still_named(file, &dir.join(LOCK_FILE)) && ownership::lock_matches(&dir, file)
    }
    fn retire(&self, area: &str, hold: Option<&(dyn std::any::Any + Send + Sync)>) -> std::result::Result<Option<AfterUnlock>, String> {
        let dir = self.area(area)?;
        if require_mutable(self, area, hold).is_err() {
            return Ok(None);
        }
        // Scan only this area, including hidden entries. A failed or partial listing is not empty.
        // If a payload (or an unexpected entry) survived cleanup, keep the marker and lock intact.
        let entries = std::fs::read_dir(&dir).map_err(|e| Self::folder_error(&dir, &e, false))?;
        for entry in entries {
            let name = entry.map_err(|e| Self::folder_error(&dir, &e, false))?.file_name();
            if name != ownership::MARK && name != LOCK_FILE {
                return Ok(None);
            }
        }
        // A Windows lock can stay present until its handle closes; keep a handle to this empty
        // directory so the post-unlock step cannot remove a different directory of the same name.
        #[cfg(windows)]
        let identity = same_file::Handle::from_path(&dir).map_err(|e| Self::folder_error(&dir, &e, false))?;
        let lock = dir.join(LOCK_FILE);
        require_mutable(self, area, hold)?;
        Self::removed(&lock, std::fs::remove_file(&lock))?;
        let mark = dir.join(ownership::MARK);
        if !Self::marked(&dir) {
            return Ok(None);
        }
        Self::removed(&mark, std::fs::remove_file(&mark))?;
        let remove_empty = move || match std::fs::remove_dir(&dir) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(Self::folder_error(&dir, &e, false)),
        };
        #[cfg(not(windows))]
        {
            remove_empty()?;
            Ok(None)
        }
        #[cfg(windows)]
        {
            let path = self.area(area)?;
            Ok(Some(Box::new(move || {
                if same_file::Handle::from_path(path).is_ok_and(|dir| dir == identity) {
                    remove_empty()?;
                }
                Ok(())
            })))
        }
    }
}

/// The area this session keeps its copies in, while it holds it.
struct Own {
    /// The store it is in (copies are removed from there even after the preference moves on).
    store: Arc<dyn RecoveryStore>,
    area: String,
    /// What holds the area for the session's lifetime: its lock, else its announcement (stores
    /// without locks that have them).
    hold: Option<SharedHold>,
    /// Held with a heartbeat (stores without locks).
    beats: bool,
}

/// The session's recovery store settings and its own area ([`crate::Session::recovery`]).
#[derive(Default)]
pub struct Recovery {
    /// A store the host installed (the web's browser storage, tests): wins over folders.
    store: Option<Arc<dyn RecoveryStore>>,
    /// The folder the desktop app keeps copies in when the `recoveryFolder` preference is empty.
    default_folder: Option<String>,
    own: Option<Own>,
    /// Gone apps' areas this session took over by heartbeat (stores without locks), with the
    /// heartbeat it wrote there: that one doesn't make them look running, a newer one does (their
    /// app was only paused and came back).
    adopted: BTreeMap<String, i64>,
    /// Copies in an area this session had to leave (`keep_hold`), by document uid, with their
    /// store: each stays until its document has a copy in the new area, or needs none. They are
    /// still this session's: never offered or discarded as a crash's here.
    left: BTreeMap<u64, (Arc<dyn RecoveryStore>, String)>,
    /// The `<own area>/keeps-<left area>` entries this session wrote in its area ([`mark_left`]).
    marked: BTreeSet<String>,
    /// The copies whose jobs are not done yet.
    slots: Vec<Weak<CopySlot>>,
    /// The saves whose folder is not known to be flushed, with the copies kept for them.
    unflushed: Vec<kept::UnflushedSave>,
    /// A look at saved files that has no answer yet holds a clone of it ([`kept::is_kept`]).
    looking: Arc<()>,
}

/// A copy that jobs still have to write or finish. Its name is taken although the store may not have it yet, and an
/// older job never writes over what a newer one stored.
struct CopySlot {
    /// The document's [`DocState::uid`].
    uid: u64,
    /// The copy's name in the store (`<area>/<name>`).
    file: String,
    /// [`RecoveryStore::location`] of its store.
    location: String,
    /// The number of the last job made for it.
    made: AtomicU64,
    /// The number of the last job that stored it.
    stored: AtomicU64,
    /// The document needs the copy no more ([`kept::retire`]). Its jobs then write nothing more, and a newer
    /// job writes a copy with another name.
    retired: AtomicBool,
}

impl Recovery {
    /// Keep copies in `store` (instead of a folder).
    pub fn set_store(&mut self, store: Arc<dyn RecoveryStore>) {
        self.store = Some(store);
    }

    /// The installed host's clock, also available when the system clock is unavailable in WebAssembly.
    pub(crate) fn host_time(&self) -> Option<i64> {
        self.store.as_deref().and_then(RecoveryStore::now)
    }

    /// The folder copies go to while the `recoveryFolder` preference is empty (desktop; `None`:
    /// none, so Data Recovery is off until the preference names one).
    pub fn set_default_folder(&mut self, folder: Option<String>) {
        self.default_folder = folder;
    }

    /// The folder copies go to while the `recoveryFolder` preference is empty, if the app set one.
    pub fn default_folder(&self) -> Option<&str> {
        self.default_folder.as_deref()
    }

    /// This session's area, once it has written a copy.
    pub fn own_area(&self) -> Option<&str> {
        self.own.as_ref().map(|o| o.area.as_str())
    }
}

/// The store copies go to now (see [`Recovery`]), if any.
pub fn store(s: &Session) -> Option<Arc<dyn RecoveryStore>> {
    if let Some(st) = &s.recovery.store {
        return Some(st.clone());
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        folder(s).map(|(f, _)| Arc::new(FolderStore::new(f)) as Arc<dyn RecoveryStore>)
    }
    #[cfg(target_arch = "wasm32")]
    None
}

/// The folder copies go to now, and whether the `recoveryFolder` preference names it (else it is
/// the folder the app sets). `None` when they go to a store the host installed (browser storage)
/// or nowhere.
pub fn folder(s: &Session) -> Option<(String, bool)> {
    if s.recovery.store.is_some() || cfg!(target_arch = "wasm32") {
        return None;
    }
    match s.prefs.recovery_folder.trim() {
        "" => s.recovery.default_folder.clone().map(|f| (f, false)),
        set => Some((set.to_string(), true)),
    }
}

/// The folders that hold recovery copies: the app's own folder, or the one a store the host
/// installed writes to, whole, and in the folder the `recoveryFolder` preference names, which may
/// hold the user's files too, each area.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn own_folders(s: &Session) -> std::result::Result<Vec<std::path::PathBuf>, String> {
    let installed = s.recovery.store.as_ref().filter(|store| store.in_folder()).map(|store| store.location());
    let mut out: Vec<_> = s.recovery.default_folder.iter().cloned().chain(installed).map(std::path::PathBuf::from).collect();
    if let Some((chosen, true)) = folder(s) {
        let store = FolderStore::new(chosen);
        for area in store.areas()? {
            out.push(store.area(&area)?);
        }
    }
    Ok(out)
}

fn has_store(s: &Session) -> std::result::Result<(), String> {
    match store(s) {
        Some(_) => Ok(()),
        None => Err("Data Recovery has nowhere to keep copies: set Preferences → File Handling → Data Recovery → Folder (recoveryFolder)".into()),
    }
}

fn need_store(s: &Session, cmd: &str) -> Result<Arc<dyn RecoveryStore>> {
    store(s).ok_or_else(|| bad(cmd, has_store(s).err().unwrap_or_default()))
}

/// Seconds without a heartbeat after which an area's app counts as gone: three Data Recovery
/// intervals, at least [`MIN_STALE`].
fn stale_after(s: &Session) -> i64 {
    (i64::from(s.prefs.autosave_interval.max(1)) * 180).max(MIN_STALE)
}

/// Record that `area`'s app runs (stores without locks) → the heartbeat written.
fn beat(store: &dyn RecoveryStore, area: &str) -> std::result::Result<i64, String> {
    let now = store.now().ok_or("no clock to keep a heartbeat by")?;
    store.write(&format!("{area}/{BEAT}"), now.to_string().as_bytes())?;
    Ok(now)
}

/// Has `area`'s app said it runs within `stale` seconds (stores without locks)? `mine`: the
/// heartbeat this session wrote there itself when taking the area over, which doesn't count.
/// Without a clock every app counts as running.
fn beating(store: &dyn RecoveryStore, area: &str, stale: i64, mine: Option<i64>) -> bool {
    let Some(now) = store.now() else { return true };
    let at = store.read(&format!("{area}/{BEAT}")).ok().and_then(|b| String::from_utf8(b).ok()).and_then(|t| t.trim().parse::<i64>().ok());
    at.is_some_and(|t| now.saturating_sub(t) <= stale && Some(t) != mine)
}

/// Refresh this session's hold on its area (the app does this every [`HEARTBEAT_EVERY`] seconds,
/// so also on its first frame after its timers were paused): its heartbeat in a store without
/// locks, and its copies ([`repair`]) → the documents whose copies went missing (write them now),
/// and those whose only copy is in an area the session left (`keep_hold`). Best effort: a missed
/// beat only lets another app offer the copies once three intervals have passed. The copies kept for
/// saves whose folder has been flushed since go ([`kept::settle`]).
pub fn heartbeat(s: &mut Session) -> Vec<u64> {
    let mut lost = keep_hold(s);
    kept::settle(s);
    // An entry that couldn't be written before, or that was removed since (by the user, a
    // cleaner), is written now.
    if let Some(own) = &s.recovery.own
        && !s.recovery.marked.is_empty()
        && let Ok(names) = own.store.list()
    {
        s.recovery.marked.retain(|n| names.contains(n));
    }
    mark_left(s);
    if let Some(own) = s.recovery.own.as_ref().filter(|o| o.beats) {
        let _ = beat(own.store.as_ref(), &own.area);
    }
    // A copy that was being written when the session left its area finished there. A document
    // that gets no copy now (a complex one) keeps the copy it has.
    lost.extend(
        s.recovery
            .left
            .keys()
            .filter(|&&uid| s.documents().iter().any(|d| d.uid == uid && d.recovery.is_none() && skip_reason(s, d).is_none()))
            .copied(),
    );
    lost.extend(repair(s));
    lost.sort_unstable();
    lost.dedup();
    lost
}

/// Check that this session's lock still holds its area (stores with locks). The area's lock file,
/// or the whole area, can be removed while the app runs (by the user, a cleaner, another program),
/// and then another app can lock the area and offer or delete this session's copies as a crash's.
/// The area is locked again, made again first if it went (its copies are then written again).
/// When another app holds it now, the session takes a new area, and each copy left in the old one
/// stays until its document has a copy in the new one. → the documents whose copies must be
/// written again.
fn keep_hold(s: &mut Session) -> Vec<u64> {
    drop_left_done(s);
    let Some(own) = &mut s.recovery.own else { return vec![] };
    if own.beats || own.hold.as_deref().map_or(!own.store.in_folder(), |h| own.store.still_held(&own.area, h)) {
        return vec![];
    }
    let (store, area) = (own.store.clone(), own.area.clone());
    // The lock held is on a file the area no longer has, so it holds nothing: it goes first (a
    // removed file this app still has open can keep a new lock file from being made).
    own.hold = None;
    if let Ok(Lock::Held(h)) = store.lock(&area)
        && require_mutable(store.as_ref(), &area, Some(h.as_ref())).is_ok()
    {
        own.hold = Some(Arc::from(h));
        return repair(s);
    }
    let mut lost = vec![];
    for st in &mut s.docs {
        if let Some(c) = st.recovery.take() {
            s.recovery.left.insert(st.uid, (store.clone(), c.file));
            lost.push(st.uid);
        }
    }
    s.recovery.own = None;
    // test-lint: allow dropped-edit when no area can be taken now, the next recovery save says why
    let _ = claim(s, &store);
    lost
}

/// The copies left in an area this session left whose documents were saved, reverted or closed
/// since go.
fn drop_left_done(s: &mut Session) {
    let waits = |uid: u64| s.documents().iter().any(|d| d.uid == uid && d.has_unsaved_work() && d.recovery.is_none());
    let done: Vec<u64> = s.recovery.left.keys().copied().filter(|&uid| !waits(uid)).collect();
    for uid in done {
        drop_left(s, uid);
    }
}

/// Document `uid`'s copy in an area this session left goes ([`kept::retire`]). A copy that can't be
/// removed now stays this session's, and a later heartbeat removes it.
fn drop_left(s: &mut Session, uid: u64) {
    let Some((store, file)) = s.recovery.left.get(&uid).cloned() else { return };
    if kept::retire(s, uid, &store, &file).is_ok() {
        s.recovery.left.remove(&uid);
        mark_left(s);
    }
}

/// The slot of copy `file` of `store`, while a job for it is not done yet.
fn slot_of(s: &Session, store: &dyn RecoveryStore, file: &str) -> Option<Arc<CopySlot>> {
    let location = store.location();
    s.recovery.slots.iter().filter_map(Weak::upgrade).find(|slot| slot.file == file && slot.location == location)
}

/// A copy may have been left because another instance took the lock. Retry after it lets go.
fn remove_left_copy(store: &dyn RecoveryStore, file: &str) -> std::result::Result<(), String> {
    holding_left(store, file, || remove_copy_files(store, file))
}

/// Runs `work` on copy `file` of `store` while this session holds its area: its own one, or another one
/// that it locks for that.
fn holding<T>(
    s: &Session,
    store: &dyn RecoveryStore,
    file: &str,
    work: impl FnOnce() -> std::result::Result<T, String>,
) -> std::result::Result<T, String> {
    let own = s.recovery.own.as_ref().filter(|own| own.store.location() == store.location());
    let Some(own) = own.filter(|own| file.split_once('/').is_some_and(|(area, _)| own.area == area)) else {
        return holding_left(store, file, work);
    };
    require_mutable(store, &own.area, own.hold.as_deref())?;
    work()
}

/// [`holding`] for an area that is not this session's.
fn holding_left<T>(store: &dyn RecoveryStore, file: &str, work: impl FnOnce() -> std::result::Result<T, String>) -> std::result::Result<T, String> {
    if !store.in_folder() {
        return work();
    }
    let (area, _) = file.split_once('/').ok_or("not a recovery copy name")?;
    if !store.made(area) {
        return Err(format!("`{area}` is not an owned recovery area"));
    }
    let Lock::Held(hold) = store.lock(area)? else { return Err(format!("`{area}` is still held")) };
    require_mutable(store, area, Some(hold.as_ref()))?;
    work()
}

/// Record in this session's area each area it left that still holds copies of its documents: an
/// entry `<own area>/keeps-<left area>`, so another app leaves those copies alone while this one
/// runs ([`keeper`]). The entries of areas that hold none of its copies any more go. Best effort:
/// an entry not written or removed now is written or removed at the next heartbeat.
fn mark_left(s: &mut Session) {
    let Some(own) = &s.recovery.own else { return };
    let (store, area) = (own.store.clone(), own.area.clone());
    if require_mutable(store.as_ref(), &area, own.hold.as_deref()).is_err() {
        return;
    }
    let want: BTreeSet<String> = s
        .recovery
        .left
        .values()
        .filter(|(st, _)| st.location() == store.location())
        .filter_map(|(_, f)| f.split_once('/').map(|(a, _)| a))
        .filter(|a| *a != area)
        .map(|a| format!("{area}/{KEEPS}{a}"))
        .collect();
    let gone: Vec<String> = s.recovery.marked.difference(&want).cloned().collect();
    for n in gone {
        if store.remove(&n).is_ok() {
            s.recovery.marked.remove(&n);
        }
    }
    for n in want {
        if !s.recovery.marked.contains(&n) && store.write(&n, b"").is_ok() {
            s.recovery.marked.insert(n);
        }
    }
}

/// Forget this session's copies that are missing from its area, so the next recovery save writes
/// them again → their documents' uids. Another app removes them only when it took this one for
/// gone (its heartbeat stopped while its timers were paused, as browsers do to background tabs); a
/// copy it restored is its own now, so both are kept. A store that can't be listed changes nothing.
pub fn repair(s: &mut Session) -> Vec<u64> {
    let Some(names) = s.recovery.own.as_ref().and_then(|o| o.store.list().ok()) else { return vec![] };
    let mut lost = vec![];
    for st in &mut s.docs {
        if st.recovery.as_ref().is_some_and(|c| !names.iter().any(|n| n.strip_suffix(DOC_EXT) == Some(c.file.as_str()))) {
            st.recovery = None;
            lost.push(st.uid);
        }
    }
    lost
}

/// This session's area in `store`, taken now if it has none there yet: a fresh area, held for the
/// session's lifetime (locked, or with a heartbeat and an announcement where the store has them).
pub fn claim(s: &mut Session, store: &Arc<dyn RecoveryStore>) -> Result<String> {
    if s.recovery.own.as_ref().is_some_and(|o| o.store.location() == store.location()) {
        // Documents whose copies went are left without one, so the caller writes them again.
        keep_hold(s);
        if let Some(own) = &s.recovery.own {
            return Ok(own.area.clone());
        }
    } else if let Some(own) = &s.recovery.own {
        // A new recovery folder is not a request to discard copies in the old one. Leave them
        // recoverable even if a write to the new location fails; the next copy starts there.
        if own.store.in_folder() {
            let old = own.store.location();
            s.recovery.left.retain(|_, (store, _)| store.location() != old);
            leave(s);
        } else {
            release(s);
        }
    }
    let taken = store.areas().map_err(EngineError::Other)?;
    let base = store.now().unwrap_or(0);
    for n in 1..=1000 {
        let area = format!("{base}-{n}");
        if taken.contains(&area) {
            continue;
        }
        let (hold, beats) = match store.lock(&area).map_err(EngineError::Other)? {
            Lock::Held(h) if require_mutable(store.as_ref(), &area, Some(h.as_ref())).is_ok() => (Some(Arc::from(h)), false),
            Lock::Held(_) | Lock::Busy | Lock::ReadOnly => continue,
            Lock::Unsupported => {
                beat(store.as_ref(), &area).map_err(EngineError::Other)?;
                (store.announce(&area).map(Arc::from), true)
            }
        };
        s.recovery.own = Some(Own { store: store.clone(), area: area.clone(), hold, beats });
        // The entries written before are in the area this session had (released or left).
        s.recovery.marked.clear();
        mark_left(s);
        return Ok(area);
    }
    Err(EngineError::Other("no free recovery area".into()))
}

/// Give up this session's area: its copies, heartbeat and lock go (quitting with nothing unsaved). The
/// copies of saves whose folder is not known to be flushed stay there ([`kept`]).
pub fn release(s: &mut Session) {
    // Copies left in an area this session had to leave go too.
    let left: Vec<u64> = s.recovery.left.keys().copied().collect();
    for uid in left {
        drop_left(s, uid);
    }
    let unflushed: Vec<u64> = s.documents().iter().map(|st| st.uid).filter(|&uid| kept::waits_for_flush(s, uid)).collect();
    for uid in unflushed {
        retire_own(s, uid);
    }
    for st in &mut s.docs {
        st.recovery = None;
    }
    kept::settle_within(s, kept::QUIT_WAIT);
    let Some(Own { store, area, hold, beats }) = s.recovery.own.take() else { return };
    // Its `keeps-` entries go with the area's other entries.
    s.recovery.marked.clear();
    let kept = kept::kept_in(s, store.as_ref(), &area);
    if beats && !kept.is_empty() {
        // Best effort, as in `leave`.
        let _ = store.remove(&format!("{area}/{BEAT}"));
    }
    if let Err(e) = clear_own_area(store.as_ref(), &area, hold, &kept) {
        // Closing or switching recovery folders must not hide/remove copies we couldn't clean up.
        log::warn!("Could not clean up recovery area {area}: {e}");
    }
}

/// Remove documents before any of their metadata or shared blobs. If a listing or a document
/// removal fails, no sidecar or blob that a surviving document needs has been removed. The copies
/// `kept` stay.
fn clear_own_area(store: &dyn RecoveryStore, area: &str, hold: Option<SharedHold>, kept: &[String]) -> std::result::Result<(), String> {
    let _turn = WRITES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    require_mutable(store, area, hold.as_deref())?;
    let names = store.list_area(area)?;
    let mine = || names.iter();
    let mut remaining = false;
    for file in mine().filter_map(|n| n.strip_suffix(DOC_EXT)) {
        if !kept.iter().any(|k| k == file) && owns_copy(store, file) {
            remove_copy_files(store, file)?;
        } else {
            // Its details and shared images may still be needed, even if they have receipts.
            remaining = true;
        }
    }
    if remaining {
        return Ok(());
    }
    for n in mine().filter(|n| !n.ends_with(DOC_EXT) && store.owns(n)) {
        store.remove(n)?;
    }
    require_mutable(store, area, hold.as_deref())?;
    let after_unlock = store.retire(area, hold.as_deref())?;
    drop(hold);
    if let Some(finish) = after_unlock {
        finish()?;
    }
    store.remove_empty_area(area);
    Ok(())
}

/// Desktop ownership is positive evidence from the marker plus a current exclusive hold. Other
/// stores are already scoped to recovery and keep their heartbeat/announcement contract.
fn require_mutable(store: &dyn RecoveryStore, area: &str, hold: Option<&(dyn std::any::Any + Send + Sync)>) -> std::result::Result<(), String> {
    if store.made(area) && (!store.in_folder() || hold.is_some_and(|h| store.surely_held(area, h))) {
        Ok(())
    } else {
        Err(format!("`{area}` is not an owned and held recovery area"))
    }
}

/// Let go of this session's area but leave its copies, as a crash would, so the next app started
/// offers them at once instead of waiting for the heartbeat to go stale: for an app that can't go
/// on (the web page lost its graphics and has to be reloaded). Its documents keep no copies.
pub fn leave(s: &mut Session) {
    for st in &mut s.docs {
        st.recovery = None;
    }
    let Some(Own { store, area, hold, beats }) = s.recovery.own.take() else { return };
    if beats {
        // Best effort: if the heartbeat stays, the copies are offered once it is stale.
        let _ = store.remove(&format!("{area}/{BEAT}"));
    }
    // The lock or announcement goes too.
    drop(hold);
}

/// A document's recovery copy: its entry and the document it holds.
#[derive(Clone, Debug)]
pub struct RecoveryCopy {
    /// The copy's name in the store (`<area>/<name>`, without extension).
    pub file: String,
    /// The document as last copied. No new copy is needed while this and `details` are unchanged.
    pub doc: Arc<Document>,
    /// What the copy's details entry says about the document ([`details_of`]).
    details: Meta,
}

/// What a copy's details entry says.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Meta {
    title: String,
    /// The name in `title`, without a file extension or a mark ([`DocState::name_stem`]). Older
    /// copies did not record it.
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    /// The document's file when it was copied, if it had one.
    path: Option<String>,
    /// The format Save writes for it ([`SAVE_FORMATS`]).
    format: String,
    /// A document's own native PDF choice before the recovery copy omits its PDF. None keeps
    /// inheritance from the current application preference. Older copies did not record a choice.
    #[serde(skip_serializing_if = "Option::is_none")]
    native_pdf_compatible: Option<bool>,
    /// A document's own native preview choice before the recovery copy omits its preview, kept as
    /// [`Meta::native_pdf_compatible`] is.
    #[serde(skip_serializing_if = "Option::is_none")]
    native_preview: Option<bool>,
    /// When the copy was written (Unix seconds; none without a clock).
    saved: Option<i64>,
    /// The file it was read from when that import left things out of the document, and what
    /// (see [`crate::DocState::import_losses`]): a restored copy still refuses to replace it.
    imported_from: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    also_imported_from: Vec<String>,
    import_losses: Vec<String>,
    /// The other files it was read from ([`crate::DocState::other_losses`]). A copy without them
    /// has none, and a version that does not know them reads the one file above.
    #[serde(skip_serializing_if = "fileio::OtherLosses::is_empty")]
    other_losses: fileio::OtherLosses,
    /// The file the links' relative paths name places from, for a copy without `path` (see
    /// [`crate::DocState::links_from`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    links_from: Option<String>,
    /// The id of that file's format ([`crate::DocState::links_format`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    links_format: Option<String>,
    /// The file it was converted from, for a copy without `path`
    /// ([`crate::DocState::source_file`]): opening that file brings the restored document to the
    /// front.
    #[serde(skip_serializing_if = "Option::is_none")]
    source_file: Option<crate::SourceFile>,
    /// The font names the copy has as the document's file gave them, still to be looked up
    /// ([`Document::unresolved_fonts`]): it was written before the installed fonts had been read.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    unresolved_fonts: BTreeSet<(String, String)>,
    /// The copy has type that may be laid out without the installed fonts, still being read as it
    /// was made ([`DocState::awaits_fonts`]): the restored document is laid out again, with the
    /// Repeater backdrops sampled from such type.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    before_installed_fonts: bool,
    /// The `textAs` the document's file opened with, when it is not the default, and whether it
    /// was read from a PDF's content ([`crate::DocState::opened_text_as`],
    /// [`crate::DocState::opened_from_pdf_content`]): File › Revert reads the file again with it.
    #[serde(skip_serializing_if = "Option::is_none")]
    text_as: Option<vectorcraft_pdf::TextAs>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    from_pdf_content: bool,
    /// The document's images by key, in entries of the area (none in copies written before
    /// images were kept apart: the document entry holds them).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    images: BTreeMap<String, ImageRef>,
    /// A command a script ran opened or changed the document since the person last saved it
    /// ([`crate::DocState::by_script`]): the commands scripts run treat the restored document as
    /// one a script opened.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    by_script: bool,
    /// The tab used Standard SVG Open sizing; older copies keep Legacy sizing.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    svg_open_standard_sizing: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    svg_open_restored: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    svg_open_physical: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    svg_save_options: Option<serde_json::Map<String, Value>>,
    /// The files of the save for which the copy is kept, in folders that were not flushed ([`kept`]). While
    /// they are on disk as they were saved, the copy has nothing to recover.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    saved_files: Vec<FileVersion>,
}

/// What a copy of document `st` says about it besides its content, for the restored document. What
/// belongs to the copy itself stays empty: when it was written, the fonts its type was laid out in,
/// its images and the files of a save that it is kept for.
fn details_of(st: &DocState) -> Meta {
    let native = matches!(st.format, "vectorcraft" | "template");
    let native_choice = |key: &str| st.save_options.get(key).and_then(Value::as_bool).filter(|_| native);
    // The title that a dialog only previews is not the document's.
    let confirmed = st.confirmed_doc();
    Meta {
        title: st.title_with(confirmed),
        name: Some(st.name_stem_with(confirmed)),
        path: st.path.clone(),
        format: st.format.to_string(),
        native_pdf_compatible: native_choice("pdfCompatible"),
        native_preview: native_choice("preview"),
        saved: None,
        imported_from: st.imported_from.clone(),
        also_imported_from: st.also_imported_from.clone(),
        import_losses: st.import_losses.clone(),
        other_losses: st.other_losses.clone(),
        links_from: st.links_from.clone().filter(|_| st.path.is_none()),
        links_format: st.links_format.filter(|_| st.path.is_none()).map(str::to_string),
        source_file: st.converted_from().cloned(),
        unresolved_fonts: BTreeSet::new(),
        before_installed_fonts: false,
        text_as: Some(st.opened_text_as).filter(|t| *t != vectorcraft_pdf::TextAs::default()),
        from_pdf_content: st.opened_from_pdf_content,
        images: BTreeMap::new(),
        by_script: st.by_script.is_some(),
        svg_open_standard_sizing: st.svg_open_sizing == vectorcraft_svg::ImportSizing::Standard,
        svg_open_restored: st.svg_open_restored,
        svg_open_physical: st.svg_open_physical,
        svg_save_options: matches!(st.format, "svg" | "svgz").then(|| super::fileio::remembered_save_options(st)),
        // Named once a save leaves the document without unsaved work.
        saved_files: Vec::new(),
    }
}

/// One of a copy's images: its entry in the copy's area.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct ImageRef {
    mime: String,
    /// The entry's name in the area ([`blob_name`]).
    blob: String,
    /// A linked image's preview, as a save writes it ([`ImageBlob::proxy`]).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    proxy: bool,
}

/// Writes of image entries and their sweeping ([`sweep`]) take turns, in this app (the background
/// worker and the UI thread), so an image is never swept between being written and named.
static WRITES: Mutex<()> = Mutex::new(());

/// How often [`turn_within`] looks whether the turn is free.
const TURN_POLL: Duration = Duration::from_millis(5);

/// The turn to write ([`WRITES`]), or an error when another writer still has it after about `wait`.
fn turn_within(wait: Duration) -> std::result::Result<MutexGuard<'static, ()>, String> {
    let mut waited = Duration::ZERO;
    loop {
        match WRITES.try_lock() {
            Ok(turn) => return Ok(turn),
            Err(TryLockError::Poisoned(e)) => return Ok(e.into_inner()),
            Err(TryLockError::WouldBlock) if waited >= wait => return Err("an earlier recovery copy is still being written".into()),
            Err(TryLockError::WouldBlock) => {
                std::thread::sleep(TURN_POLL);
                waited += TURN_POLL;
            }
        }
    }
}

/// Image bytes and the name of their entry ([`blob_name`]).
type Named = (Weak<Vec<u8>>, String);

/// The entry names of image bytes already hashed ([`blob_name`]), so an image is hashed once,
/// not at every interval, keyed by the bytes' address. Bytes behind a live `Weak` never change
/// (`Arc::make_mut` copies them).
static NAMES: Mutex<Names> = Mutex::new(Names { by_address: None, live_after_sweep: 0 });

struct Names {
    by_address: Option<std::collections::HashMap<usize, Named>>,
    /// How many entries were live at the last sweep of dead ones: the next sweep waits until there
    /// are twice as many, so sweeping costs a constant per name, not a pass over all of them.
    live_after_sweep: usize,
}

/// The name of the entry holding `bytes`: from their content (128 bits of hash and the length), so
/// identical images share one entry and one written before isn't written again.
fn blob_name(bytes: &Arc<Vec<u8>>) -> String {
    let mut guard = NAMES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let Names { by_address, live_after_sweep } = &mut *guard;
    let names = by_address.get_or_insert_with(Default::default);
    let address = Arc::as_ptr(bytes) as usize;
    // A dead entry at this address named other bytes that were freed there before.
    if let Some((w, name)) = names.get(&address)
        && w.strong_count() > 0
        && std::ptr::eq(w.as_ptr(), Arc::as_ptr(bytes))
    {
        return name.clone();
    }
    if names.len() >= (*live_after_sweep * 2).max(64) {
        names.retain(|_, (w, _)| w.strong_count() > 0);
        *live_after_sweep = names.len();
    }
    let hash = |seed: u8| {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        seed.hash(&mut h);
        bytes.as_slice().hash(&mut h);
        h.finish()
    };
    let name = format!("img-{:016x}{:016x}-{}{BLOB_EXT}", hash(1), hash(2), bytes.len());
    names.insert(address, (Arc::downgrade(bytes), name.clone()));
    name
}

/// Write each distinct image once under the held area's write lock. A crash or error between
/// publishing an image and its receipt must not make *every future save* fail. Never adopt the
/// uncertain bytes: choose another slot for that image and name it in the new details instead.
fn store_images(
    store: &dyn RecoveryStore,
    area: &str,
    meta: &mut Meta,
    images: &BTreeMap<String, &Arc<Vec<u8>>>,
) -> std::result::Result<usize, String> {
    if images.is_empty() {
        return Ok(0);
    }
    let mut have: BTreeSet<_> = store.list_area(area)?.into_iter().collect();
    let mut renamed = BTreeMap::new();
    let mut total = 0;
    for (blob, data) in images {
        let slot = (0..=1024).find_map(|i| {
            let slot = if i == 0 { blob.clone() } else { format!("{i}-{blob}") };
            let name = format!("{area}/{slot}");
            let present = have.contains(&name);
            // The name says what the bytes were when the store wrote them. Check that they still are
            // those: the file can have been replaced with its size and time kept.
            let usable = if present { store.owns(&name) } else { store.free_entry(&name) };
            usable.then_some((slot, name, present))
        });
        let Some((slot, name, present)) = slot else { return Err("no free recovery image name".into()) };
        if !present {
            store.write(&name, data)?;
            have.insert(name);
            total += data.len();
        }
        if slot != *blob {
            renamed.insert(blob, slot);
        }
    }
    for image in meta.images.values_mut() {
        if let Some(slot) = renamed.get(&image.blob) {
            image.blob.clone_from(slot);
        }
    }
    Ok(total)
}

/// The MIME type of a linked image's preview (JPEG or PNG), as a save names it.
fn proxy_mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0xff, 0xd8]) { "image/jpeg" } else { vectorcraft_doc::links::PROXY_MIME }
}

/// Remove the image entries of `area` no copy's details name any more. Best effort: an entry left
/// behind goes at the next sweep, or with the area.
fn sweep(store: &dyn RecoveryStore, area: &str) {
    let Ok(names) = store.list_area(area) else { return };
    let in_area = |n: &&String| n.split_once('/').is_some_and(|(a, _)| a == area);
    let mut named = BTreeSet::new();
    for file in names.iter().filter(in_area).filter_map(|n| n.strip_suffix(DOC_EXT)) {
        let sidecar = format!("{file}{META_EXT}");
        if !store.owns(&sidecar) {
            return;
        }
        let Some(meta) = store.read(&sidecar).ok().and_then(|b| serde_json::from_slice::<Meta>(&b).ok()) else { return };
        named.extend(meta.images.into_values().map(|r| r.blob));
    }
    for n in names.iter().filter(in_area).filter(|n| n.ends_with(BLOB_EXT)) {
        if n.split_once('/').is_some_and(|(_, b)| !named.contains(b)) && store.owns(n) {
            let _ = store.remove(n);
        }
    }
}

/// The document's file `path` as a reply names it: under automation read roots, only inside them.
fn shown_path(path: Option<String>) -> Option<String> {
    path.filter(|p| crate::file_access::check_read(p).is_ok())
}

/// Where `store` keeps its copies, as a reply names it: a recovery folder outside the automation
/// read roots is `null`.
fn shown_location(store: &dyn RecoveryStore) -> Value {
    let location = store.location();
    if store.in_folder() && crate::file_access::check_read(&location).is_err() {
        return Value::Null;
    }
    json!(location)
}

fn read_meta(store: &dyn RecoveryStore, file: &str) -> Meta {
    try_read_meta(store, file).unwrap_or_default()
}

fn try_read_meta(store: &dyn RecoveryStore, file: &str) -> Option<Meta> {
    store.read(&format!("{file}{META_EXT}")).ok().and_then(|b| serde_json::from_slice(&b).ok())
}

/// A copy of one document, snapshotted and ready to encode and store anywhere (the background
/// worker too): [`jobs`], then [`RecoveryJob::write`], then [`RecoveryJob::finish`].
#[derive(Clone)]
pub struct RecoveryJob {
    /// The document's [`DocState::uid`].
    pub uid: u64,
    /// The copy's name in the store (`<area>/<name>`).
    pub file: String,
    /// The document's title (status messages).
    pub title: String,
    meta: Meta,
    save: SaveJob,
    /// The store the copy goes to (the preference can name another folder before it is finished).
    store: Arc<dyn RecoveryStore>,
    /// A background job must not write into a directory after its session loses the hold.
    hold: Option<WeakHold>,
    /// The copy it writes, shared with the document's other jobs that are not done.
    slot: Arc<CopySlot>,
    /// Its number among the slot's jobs.
    order: u64,
}

impl RecoveryJob {
    /// Has a job made later stored the copy already, or does the document need it no more?
    fn superseded(&self) -> bool {
        self.slot.retired.load(Ordering::SeqCst) || self.slot.stored.load(Ordering::SeqCst) > self.order
    }

    /// Encode the snapshot and store it with its details and the images the area doesn't have
    /// yet, in the store the job was made for → `{file, title, bytes (the document's), imageBytes
    /// (images written now)}`. When a job made later has stored the copy already, or the document was
    /// saved or closed since, the copy stays as it is → `{file, title, superseded: true}`.
    pub fn write(&self) -> std::result::Result<Value, String> {
        self.write_in(|| Ok(WRITES.lock().unwrap_or_else(PoisonError::into_inner)))
    }

    /// [`Self::write`] once `turn` gives the turn to write; its error writes nothing.
    fn write_in(&self, turn: impl FnOnce() -> std::result::Result<MutexGuard<'static, ()>, String>) -> std::result::Result<Value, String> {
        let store = self.store.as_ref();
        let doc = &*super::links::with_previews_apart(self.save.doc());
        // A linked image keeps its preview, as a save writes it (the images in the stored brushes'
        // art counted too).
        let linked = super::links::with_brush_art(doc).linked_only_images();
        let mut lean = Document::clone(doc);
        let blobs = std::mem::take(&mut lean.images);
        let enc = self.save.encode_doc(&lean).map_err(|e| e.to_string())?;
        let bytes = enc.files.first().map(|f| f.1.as_slice()).ok_or("nothing encoded")?;
        let mut meta = self.meta.clone();
        let mut images = BTreeMap::new();
        for (key, b) in &blobs {
            let (mime, data, proxy) = match b.proxy.as_ref().filter(|_| linked.contains(key)) {
                Some(p) => (proxy_mime(p), p, true),
                None => (b.mime.as_str(), &b.bytes, false),
            };
            let blob = blob_name(data);
            meta.images.insert(key.clone(), ImageRef { mime: mime.into(), blob: blob.clone(), proxy });
            images.insert(blob, data);
        }
        let area = self.file.split_once('/').map_or("", |(a, _)| a);
        let _turn = turn()?;
        let hold = self.hold.as_ref().and_then(WeakHold::upgrade);
        require_mutable(store, area, hold.as_deref())?;
        // Canceled work stops here. A copy that was started is finished: the session would not know
        // of half a copy, and nothing would replace or remove it.
        vectorcraft_doc::cancel::check().map_err(|e| e.to_string())?;
        if self.superseded() {
            return Ok(json!({ "file": self.file, "title": self.title, "superseded": true }));
        }
        let stored = uncancelable(|| self.store_copy(store, area, meta, &images, bytes))?;
        self.slot.stored.store(self.order, Ordering::SeqCst);
        Ok(stored)
    }

    /// Store the encoded document `bytes` with its details `meta` and `images`, in the held area
    /// `area`.
    fn store_copy(
        &self,
        store: &dyn RecoveryStore,
        area: &str,
        mut meta: Meta,
        images: &BTreeMap<String, &Arc<Vec<u8>>>,
        bytes: &[u8],
    ) -> std::result::Result<Value, String> {
        let image_bytes = store_images(store, area, &mut meta, images)?;
        let meta_bytes = serde_json::to_vec_pretty(&meta).map_err(|e| e.to_string())?;
        let meta_name = format!("{}{META_EXT}", self.file);
        // The details name the images, so a crash between writing the document and its details
        // would pair the new document with the old copy's images: when the new document has
        // images the old details don't name, they name both until the new document is in. Likewise
        // when a script's command changed the document since the old details: they say so first.
        let old_meta = read_meta(store, &self.file);
        let old = old_meta.images;
        if (meta.by_script && !old_meta.by_script) || meta.images.iter().any(|(k, r)| old.get(k).is_none_or(|o| o.blob != r.blob)) {
            let mut both = meta.clone();
            both.by_script |= old_meta.by_script;
            for (k, r) in old {
                both.images.entry(k).or_insert(r);
            }
            store.write(&meta_name, &serde_json::to_vec_pretty(&both).map_err(|e| e.to_string())?)?;
        }
        store.write(&format!("{}{DOC_EXT}", self.file), bytes)?;
        store.write(&meta_name, &meta_bytes)?;
        // Images this copy no longer shows, nor any other.
        sweep(store, area);
        Ok(json!({ "file": self.file, "title": self.title, "bytes": bytes.len(), "imageBytes": image_bytes }))
    }

    /// Once stored: the document (if still open) remembers the copy, so it isn't written again
    /// while unchanged and goes when the document is saved or closed. A document saved or closed
    /// meanwhile has nothing left to recover: its copy goes at once, or is kept for a save whose folder
    /// is not known to be flushed ([`kept::retire`]). So does a copy written in an
    /// area the session left meanwhile (`keep_hold`), and its document gets a new one. The copy of a job
    /// made later stays as that job left it.
    pub fn finish(self, s: &mut Session) {
        if self.slot.retired.load(Ordering::SeqCst) {
            let stored = self.slot.stored.load(Ordering::SeqCst) == self.order;
            // The job is done with the copy.
            drop(self.slot);
            if stored {
                kept::finish_retired(s, &self.store, &self.file);
            }
            return;
        }
        if self.superseded() {
            return;
        }
        // If a valid write finished just before the folder changed, don't delete that old-root
        // copy when the completion arrives. The live document will be copied to the new root.
        if self.store.in_folder() && store(s).is_none_or(|now| now.location() != self.store.location()) {
            return;
        }
        let snapshot = self.save.snapshot().clone();
        // As they were when the job was made: a save that finished since can have changed them.
        let details = Meta { saved: None, unresolved_fonts: BTreeSet::new(), before_installed_fonts: false, ..self.meta };
        let copy = RecoveryCopy { file: self.file.clone(), doc: snapshot, details };
        let area = self.file.split_once('/').map(|(a, _)| a);
        let current = s.recovery.own.as_ref().is_some_and(|o| o.store.location() == self.store.location() && Some(o.area.as_str()) == area);
        match s.document_mut(self.uid).filter(|st| st.has_unsaved_work()) {
            Some(st) if current => {
                st.recovery = Some(copy);
                drop_left(s, self.uid);
            }
            // Written in an area left meanwhile: kept, in place of the copy left there before,
            // until the document has a copy in the new area.
            Some(st) if st.recovery.is_none() => {
                let before = s.recovery.left.insert(self.uid, (self.store.clone(), self.file.clone()));
                // The copy left there before, unless this one was written over it. Best effort,
                // as in `retire_own`.
                if let Some((store, file)) = before.filter(|(old, f)| old.location() != self.store.location() || *f != self.file)
                    && let Err(e) = remove_left_copy(store.as_ref(), &file)
                {
                    log::warn!("Could not clean up superseded recovery copy {file}: {e}");
                }
                mark_left(s);
            }
            // Best effort, as in `retire_own`.
            _ => {
                // The newer copy first: a save that needs one keeps that one.
                if let Err(e) = kept::retire(s, self.uid, &self.store, &self.file) {
                    log::warn!("Could not clean up recovery copy {}: {e}", self.file);
                }
                drop_left(s, self.uid);
                // An earlier copy of the document under the same name went with it. The document
                // forgets it, so that Redo does not find its changes copied.
                if current && let Some(st) = s.document_mut(self.uid).filter(|st| st.recovery.as_ref().is_some_and(|c| c.file == self.file)) {
                    st.recovery = None;
                }
            }
        }
    }
}

/// How many objects `doc` has (its complexity).
fn object_count(doc: &Document) -> usize {
    doc.layers.iter().map(|l| l.count()).sum()
}

/// Whether document `st`'s last recovery copy holds its confirmed content now
/// ([`DocState::confirmed_doc`]) and its details. A save can change only the details: Save a Copy
/// over the file the document was read from changes what is known of that file, and Save As gives
/// the document another file while newer edits stay unsaved.
fn copy_is_current(st: &DocState) -> bool {
    st.recovery.as_ref().is_some_and(|c| st.confirmed_same_content(&c.doc) && c.details == details_of(st))
}

/// Whether a crash now would lose none of document `st`'s confirmed work: it has no unsaved
/// changes, or its recovery copy holds them.
pub fn nothing_to_lose(st: &DocState) -> bool {
    !st.has_unsaved_work() || copy_is_current(st)
}

/// Why document `st` gets no recovery copy now, if it doesn't: unchanged since its last copy (or
/// never changed), or complex while the preference turns Data Recovery off for those. What only a
/// dialog's live preview shows is not a change.
pub fn skip_reason(s: &Session, st: &DocState) -> Option<&'static str> {
    if !st.has_unsaved_work() {
        return Some("no unsaved changes");
    }
    if copy_is_current(st) {
        return Some("unchanged since its last recovery copy");
    }
    if s.prefs.recovery_off_for_complex && object_count(st.confirmed_doc()) > COMPLEX_OBJECTS {
        return Some(COMPLEX_SKIP);
    }
    None
}

/// Whether document `st` needs a recovery copy and has type that may be laid out without the
/// installed fonts, still being read ([`DocState::awaits_fonts`]): [`round_jobs`] leaves it out once.
pub fn waits_for_fonts(s: &Session, st: &DocState) -> bool {
    skip_reason(s, st).is_none() && st.awaits_fonts()
}

/// Why a complex document with unsaved changes gets no copy.
const COMPLEX_SKIP: &str = "complex document (Data Recovery is off for complex documents)";

/// A file name part from a name without an extension: letters, digits, `-`, `_` and spaces (others as `-`).
fn safe_stem(name: &str) -> String {
    let stem: String = name.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | ' ') { c } else { '-' }).collect();
    let stem = stem.trim().chars().take(60).collect::<String>();
    if stem.is_empty() { "Untitled".into() } else { stem }
}

/// The copies among store entries `names`, each once, as `(area, "<area>/<name>")`.
fn copies_in(names: &[String]) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> =
        names.iter().filter_map(|n| n.strip_suffix(DOC_EXT)).filter_map(|f| f.split_once('/').map(|(a, _)| (a.to_string(), f.to_string()))).collect();
    v.sort();
    v.dedup();
    v
}

fn recorded_copy(store: &dyn RecoveryStore, file: &str) -> bool {
    store.recorded(&format!("{file}{DOC_EXT}")) && store.recorded(&format!("{file}{META_EXT}"))
}

/// Are the images `meta` names, of a copy in `area`, recorded as the store's own?
fn recorded_images(store: &dyn RecoveryStore, area: &str, meta: &Meta) -> bool {
    meta.images.values().all(|r| store.recorded(&format!("{area}/{}", r.blob)))
}

/// What can be done with a gone app's copy. Listing and a discard that names a copy ask the same
/// ([`Standing::of`]), so Discard is offered only where it works.
#[derive(Clone, Copy, Default)]
struct Standing {
    /// Restore opens it as a copy and leaves its files, and a discard of every copy leaves it.
    copy_only: bool,
    /// Its document can't be opened.
    damaged: bool,
    /// A discard that names it deletes it.
    discardable: bool,
}

impl Standing {
    /// Is copy `file` of area `area` only to be opened as a copy? `mutable`: the area can be changed
    /// ([`require_mutable`]). `owned`: the document is the store's own.
    fn copy_only(store: &dyn RecoveryStore, area: &str, file: &str, meta: &Meta, mutable: bool, owned: bool) -> bool {
        !(mutable && owned && store.owns(&format!("{file}{META_EXT}")) && recorded_images(store, area, meta))
    }

    /// The standing of copy `file` of gone app's area `area`, held by `hold`. A document that is not
    /// known to be the store's own can be someone's work, so it is discardable only when it is damaged
    /// and the store has written one of that name.
    fn of(store: &dyn RecoveryStore, area: &str, file: &str, meta: &Meta, hold: &[Hold]) -> Self {
        let document = format!("{file}{DOC_EXT}");
        let mutable = require_mutable(store, area, hold.first().map(|h| h.as_ref())).is_ok();
        let owned = store.owns(&document);
        let copy_only = Self::copy_only(store, area, file, meta, mutable, owned);
        // In a folder, an owned document holds the bytes that were written.
        let damage = if owned && store.in_folder() { None } else { store.damage(&document) };
        let damaged = damage.is_some_and(|d| d != Damage::Incomplete);
        let removable = owned || remains_of_document(damage) && store.wrote(&document);
        Self { copy_only, damaged, discardable: mutable && removable }
    }
}

/// Is a file with this `damage` what is left of a document? Another kind of file in its place can be
/// someone's own.
fn remains_of_document(damage: Option<Damage>) -> bool {
    damage.is_some_and(|d| d != Damage::Replaced)
}

/// Are `bytes` what is left of a copy's details, which the store writes as a JSON object?
fn remains_of_details(bytes: &[u8]) -> bool {
    let begins = bytes.first().is_none_or(|b| *b == b'{') || bytes.iter().all(|b| *b == 0);
    begins && serde_json::from_slice::<serde::de::IgnoredAny>(bytes).is_err()
}

/// Only a verified pair is retired without being named; an interrupted write is a read-only draft.
fn owns_copy(store: &dyn RecoveryStore, file: &str) -> bool {
    store.owns(&format!("{file}{DOC_EXT}")) && store.owns(&format!("{file}{META_EXT}"))
}

/// Avoid both halves of a copy, including a lone sidecar and names that differ only by case.
fn fresh_name(store: &dyn RecoveryStore, area: &str, stem: &str, taken: &[String]) -> Result<String> {
    (1..=10_000)
        .map(|n| format!("{area}/{stem}-{n}"))
        .find(|f| !taken.contains(f) && store.available(f))
        .ok_or_else(|| EngineError::Other("no free recovery copy name".into()))
}

/// The jobs for every document that needs a copy now, in this session's area of `store` (taken
/// when it has none and a copy is needed) → (jobs, skipped: `[{title, reason}]` for modified
/// documents that get none).
pub fn jobs(s: &mut Session, store: &Arc<dyn RecoveryStore>) -> Result<(Vec<RecoveryJob>, Vec<Value>)> {
    jobs_skipping(s, store, &skip_reason)
}

/// [`jobs`] for a round of the app's timer, which leaves out the documents that [`waits_for_fonts`],
/// except the `overdue` ones (by uid), which an earlier round left out or whose copy is gone: the app
/// copies the others once the fonts have been read. A copy made as the app closes leaves out none.
pub fn round_jobs(s: &mut Session, store: &Arc<dyn RecoveryStore>, overdue: &[u64]) -> Result<(Vec<RecoveryJob>, Vec<Value>)> {
    let waits = |st: &DocState| !overdue.contains(&st.uid) && st.awaits_fonts();
    jobs_skipping(s, store, &|s, st| skip_reason(s, st).or_else(|| waits(st).then_some("the installed fonts are still being read")))
}

/// [`jobs`] for the documents that `skip` gives no reason to leave out.
fn jobs_skipping(
    s: &mut Session,
    store: &Arc<dyn RecoveryStore>,
    skip: &dyn Fn(&Session, &DocState) -> Option<&'static str>,
) -> Result<(Vec<RecoveryJob>, Vec<Value>)> {
    // A lost lock is taken again first: copies that go with it are written again, even of
    // documents unchanged since.
    if s.recovery.own.as_ref().is_some_and(|o| o.store.location() == store.location()) {
        keep_hold(s);
    }
    // Copies another app removed are written again.
    repair(s);
    let skipped: Vec<Value> = s
        .documents()
        .iter()
        .filter(|st| st.has_unsaved_work())
        .filter_map(|st| skip(s, st).map(|why| json!({ "title": st.title(), "reason": why })))
        .collect();
    if s.documents().iter().all(|st| skip(s, st).is_some()) {
        return Ok((vec![], skipped));
    }
    let area = claim(s, store)?;
    let mut taken: Vec<String> =
        copies_in(&store.list_area(&area).map_err(EngineError::Other)?).into_iter().filter(|(a, _)| *a == area).map(|(_, f)| f).collect();
    taken.extend(s.documents().iter().filter_map(|d| d.recovery.as_ref()).map(|c| c.file.clone()));
    // A flush removes the copies kept for saves by their names, also when their files are gone by now.
    taken.extend(kept::kept_in(s, store.as_ref(), &area));
    let location = store.location();
    s.recovery.slots.retain(|slot| slot.strong_count() > 0);
    // The copies the jobs not done yet write to this area.
    let mut slots: Vec<Arc<CopySlot>> = s.recovery.slots.iter().filter_map(Weak::upgrade).collect();
    slots.retain(|slot| slot.location == location && slot.file.split_once('/').is_some_and(|(a, _)| a == area));
    taken.extend(slots.iter().map(|slot| slot.file.clone()));
    let native = fileio::format("vectorcraft").ok_or_else(|| EngineError::Other("no native format".into()))?;
    let saved = store.now();
    let mut out = vec![];
    for st in s.documents().iter().filter(|st| skip(s, st).is_none()) {
        let title = st.title();
        let file = match &st.recovery {
            // The write checks the bytes too, and refuses a replaced file. Reusing its name would
            // fail again at every later save.
            Some(c) if owns_copy(store.as_ref(), &c.file) => c.file.clone(),
            _ => {
                let usable = |slot: &&Arc<CopySlot>| {
                    slot.uid == st.uid
                        && !slot.retired.load(Ordering::SeqCst)
                        && (owns_copy(store.as_ref(), &slot.file) || store.available(&slot.file))
                };
                match slots.iter().rev().find(usable) {
                    Some(slot) => slot.file.clone(),
                    None => {
                        let f = fresh_name(store.as_ref(), &area, &safe_stem(&st.save_stem()), &taken)?;
                        taken.push(f.clone());
                        f
                    }
                }
            }
        };
        let slot = slots.iter().find(|slot| slot.uid == st.uid && slot.file == file).cloned().unwrap_or_else(|| {
            let (made, stored, retired) = Default::default();
            Arc::new(CopySlot { uid: st.uid, file: file.clone(), location: location.clone(), made, stored, retired })
        });
        let order = slot.made.fetch_add(1, Ordering::SeqCst) + 1;
        // Written as a save writes it, links relative to the document's own file.
        let plan = SavePlan {
            mode: SaveMode::Copy,
            path: st.path.clone(),
            path_given: false,
            format: native,
            // A recovery copy is never shown by a file browser: it carries no preview.
            options: serde_json::Map::from_iter([("pdfCompatible".into(), json!(false)), ("preview".into(), json!(false))]),
            use_remembered_options: true,
            remember_compression: true,
            name: format!("{file}{DOC_EXT}"),
            folder: None,
            modified: None,
            notes: Vec::new(),
            lossy_source: None,
            kept: serde_json::Map::new(),
        };
        // Read before the copy is laid out: the fonts may be read meanwhile.
        let before_installed_fonts = st.awaits_fonts();
        let save = fileio::job_for(s, st, plan)?;
        // The images are filled in as the copy is written.
        let meta = Meta { saved, unresolved_fonts: save.doc().unresolved_fonts.clone(), before_installed_fonts, ..details_of(st) };
        let hold = s.recovery.own.as_ref().and_then(|own| own.hold.as_ref()).map(Arc::downgrade);
        out.push(RecoveryJob { uid: st.uid, file, title, meta, save, store: store.clone(), hold, slot, order });
    }
    s.recovery.slots.extend(out.iter().map(|job| Arc::downgrade(&job.slot)));
    Ok((out, skipped))
}

/// Keep the sidecar if unlinking its document fails.
fn remove_copy_files(store: &dyn RecoveryStore, file: &str) -> std::result::Result<(), String> {
    // Check the companion before unlinking the document. FolderStore::remove verifies the
    // document's full bytes at unlink, so don't re-stream them here.
    if !store.owns(&format!("{file}{META_EXT}")) {
        return Err(format!("`{file}` is not an owned recovery copy"));
    }
    store.remove(&format!("{file}{DOC_EXT}"))?;
    store.remove(&format!("{file}{META_EXT}"))
}

/// The error for entry `name`, which a discard leaves because the store can't tell that the bytes are its own.
fn stays(name: &str) -> std::result::Result<(), String> {
    Err(format!("{name}: not known to be an app-owned recovery entry"))
}

/// Remove copy `file` of area `area` for a discard. One that the person `named` goes also when its
/// document or its details are damaged ([`Standing::discardable`]). Once its document is gone the copy is
/// discarded, and a receipt, details or an image that stays is a warning.
fn discard_copy(store: &dyn RecoveryStore, area: &str, file: &str, named: bool, warnings: &mut Vec<String>) -> std::result::Result<(), String> {
    let (document, details) = (format!("{file}{DOC_EXT}"), format!("{file}{META_EXT}"));
    let owned = store.owns(&details);
    if !(owned || named) {
        return Err(format!("`{file}` is not an owned recovery copy"));
    }
    let meta = read_meta(store, file);
    let gone = || store.list_area(area).is_ok_and(|entries| !entries.contains(&document));
    if let Err(error) = store.remove(&document) {
        if gone() {
            cleanup::<()>(Err(error), warnings);
        } else if named {
            match store.remove_damaged(&document, &|bytes| remains_of_document(vectorcraft_format::damage(bytes))) {
                Ok(true) => {}
                Ok(false) => return Err(error),
                Err(e) if gone() => cleanup::<()>(Err(e), warnings),
                Err(e) => return Err(e),
            }
        } else {
            return Err(error);
        }
    }
    let removed = if owned { store.remove(&details).map(|()| true) } else { store.remove_damaged(&details, &remains_of_details) };
    cleanup(removed.and_then(|removed| if removed { Ok(()) } else { stays(&details) }), warnings);
    if !meta.images.is_empty() {
        cleanup(check_discarded_images(store, area, &meta, warnings), warnings);
    }
    Ok(())
}

/// Warn about replaced images even when [`tidy`] leaves the area in use. Remove a missing image's
/// receipt only when the remaining copies' details show that none uses it.
fn check_discarded_images(store: &dyn RecoveryStore, area: &str, meta: &Meta, warnings: &mut Vec<String>) -> std::result::Result<(), String> {
    let entries = store.list_area(area)?;
    let mut missing = BTreeSet::new();
    let blobs: BTreeSet<_> = meta.images.values().map(|r| r.blob.as_str()).collect();
    for blob in blobs {
        let image = format!("{area}/{blob}");
        if !entries.contains(&image) {
            missing.insert(blob);
        } else if !store.owns(&image) {
            cleanup(stays(&image), warnings);
        }
    }
    for (_, copy) in copies_in(&entries) {
        if missing.is_empty() {
            break;
        }
        let Some(meta) = try_read_meta(store, &copy) else { return Ok(()) };
        for image in meta.images.values() {
            missing.remove(image.blob.as_str());
        }
    }
    for blob in missing {
        cleanup(store.remove_receipt(&format!("{area}/{blob}")), warnings);
    }
    Ok(())
}

/// Document `uid` needs its copy `file` in this session's area no more ([`kept::retire`]). Best effort: a
/// copy that can't be removed is offered again after the next launch, which loses nothing.
fn retire_in_own(s: &mut Session, uid: u64, file: &str) {
    let Some(own) = s.recovery.own.as_ref().filter(|own| file.split_once('/').is_some_and(|(area, _)| own.area == area)) else { return };
    let store = own.store.clone();
    if let Err(e) = kept::retire(s, uid, &store, file) {
        log::warn!("Could not clean up recovery copy {file}: {e}");
    }
}

/// [`retire_in_own`] for the copy that open document `uid` has, if it has one.
fn retire_own(s: &mut Session, uid: u64) {
    if let Some(copy) = s.document_mut(uid).and_then(|st| st.recovery.take()) {
        retire_in_own(s, uid, &copy.file);
    }
}

/// Closed document `st`'s recovery copy goes, unless it is kept for a save whose folder is not known to be
/// flushed ([`kept::retire`]).
pub(crate) fn forget_closed(s: &mut Session, st: &crate::DocState) {
    if let Some(copy) = &st.recovery {
        retire_in_own(s, st.uid, &copy.file);
    }
}

/// Writes a copy of every document that needs one now. An error when a document with unsaved
/// changes would be left without a current copy.
pub(crate) fn save_copies(s: &mut Session) -> Result<()> {
    let store = need_store(s, "script.run")?;
    let (jobs, _) = jobs(s, &store)?;
    let uncopied = s.documents().iter().any(|st| skip_reason(s, st) == Some(COMPLEX_SKIP));
    if uncopied {
        return Err(EngineError::Other("a document with unsaved changes has no recovery copy".into()));
    }
    for j in jobs {
        j.write().map_err(EngineError::Other)?;
        j.finish(s);
    }
    Ok(())
}

/// Writes a copy of every document that needs one now, for an app that is about to close: a copy that
/// another thread is writing holds it for about `wait` at most, and then this is an error. A copy that
/// can't be written leaves the other documents theirs, and the first such error comes back.
pub fn save_within(s: &mut Session, wait: Duration) -> std::result::Result<(), String> {
    let store = store(s).ok_or("no recovery store")?;
    // Nothing is asked of a store that does not answer the other writer.
    drop(turn_within(wait)?);
    let (jobs, _) = jobs(s, &store).map_err(|e| e.to_string())?;
    let (mut result, mut held) = (Ok(()), false);
    for job in jobs {
        let written = job.write_in(|| turn_within(wait).inspect_err(|_| held = true));
        if held {
            return written.map(|_| ());
        }
        match written {
            Ok(_) => job.finish(s),
            Err(e) => result = result.and(Err(format!("{}: {e}", job.title))),
        }
    }
    forget_clean(s);
    result
}

/// Document `uid` was saved, reverted or closed: its recovery copy goes, or is kept for a save whose
/// folder is not known to be flushed ([`kept::retire`]). While a script runs the run's commit settles
/// that.
pub fn forget(s: &mut Session, uid: u64) {
    if s.script_in_run {
        return;
    }
    // So does a copy of it left in an area this session left.
    drop_left(s, uid);
    retire_own(s, uid);
}

/// Quitting with nothing unsaved: the copies of every open document go, with this session's area
/// ([`release`]).
pub fn forget_all(s: &mut Session) {
    release(s);
}

/// The copies of documents with no unsaved changes left (undone back to the saved state) go, the
/// copies left in an area this session left of documents closed since, and those kept for a save whose
/// folder has been flushed since.
pub fn forget_clean(s: &mut Session) {
    let uids: Vec<u64> = s.documents().iter().filter(|d| !d.has_unsaved_work() && d.recovery.is_some()).map(|d| d.uid).collect();
    for uid in uids {
        forget(s, uid);
    }
    if !s.script_in_run {
        drop_left_done(s);
    }
    kept::settle(s);
}

fn save(s: &mut Session, _: &Value) -> Result<Value> {
    let store = need_store(s, "file.recovery.save")?;
    let (jobs, skipped) = jobs(s, &store)?;
    let mut saved = vec![];
    for j in jobs {
        saved.push(j.write().map_err(EngineError::Other)?);
        j.finish(s);
    }
    forget_clean(s);
    heartbeat(s);
    Ok(json!({ "saved": saved, "skipped": skipped, "location": shown_location(store.as_ref()) }))
}

/// Who an area of the store belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Owner {
    /// This session.
    Mine,
    /// Another app that is running.
    Running,
    /// An app that is gone (crashed): its copies are offered.
    Gone,
}

/// Whose `area` of `store` is. A gone app's area is held by the caller (its lock in `hold` until
/// dropped) and, with `take` in a store without locks, taken over with a fresh heartbeat, so
/// another app leaves it alone meanwhile. In a store without locks an area is gone only when
/// nothing says its app runs: no announcement (or the store can't tell) and no heartbeat for three
/// intervals but the one this session wrote taking it over. `held` names the gone apps' areas the
/// caller already holds.
fn owner(s: &mut Session, store: &dyn RecoveryStore, area: &str, hold: &mut Vec<Hold>, take: bool, held: &[&str]) -> Owner {
    if s.recovery.own.as_ref().is_some_and(|o| o.area == area && o.store.location() == store.location()) {
        return Owner::Mine;
    }
    match store.lock(area) {
        Ok(Lock::Held(h)) => {
            // Copies an app left here when it had to leave the area stay its own while it runs.
            if let Some(who) = keeper(s, store, area, held) {
                return who;
            }
            hold.push(h);
            Owner::Gone
        }
        // Without a hold, its copies are only read.
        Ok(Lock::ReadOnly) => keeper(s, store, area, held).unwrap_or(Owner::Gone),
        Ok(Lock::Busy) | Err(_) => Owner::Running,
        Ok(Lock::Unsupported) => {
            if store.announced(area).unwrap_or(false) || beating(store, area, stale_after(s), s.recovery.adopted.get(area).copied()) {
                return Owner::Running;
            }
            if let Some(who) = keeper(s, store, area, held) {
                return who;
            }
            // Best effort: without it another app might offer the copies too, which loses nothing.
            if take && let Ok(t) = beat(store, area) {
                s.recovery.adopted.insert(area.to_string(), t);
            }
            Owner::Gone
        }
    }
}

/// Who keeps the copies left in `area` by an app that had to leave it, from the entries
/// `<its area>/keeps-<area>` ([`mark_left`]): this session, or another app that is running. `None`:
/// no app that runs keeps them. An entry counts only in an area this account can lock or tell is
/// held ([`holder`]), so an entry in a folder of another account, or in one whose lock can't be
/// checked, keeps nothing. So does an entry in one of the gone apps' areas the caller holds
/// (`held`), whose lock this session would otherwise find taken. A store that can't be listed now
/// keeps them (a copy kept loses nothing).
fn keeper(s: &Session, store: &dyn RecoveryStore, area: &str, held: &[&str]) -> Option<Owner> {
    let mark = format!("/{KEEPS}{area}");
    let names = match store.list() {
        Ok(names) => names,
        Err(_) => {
            // An unlistable area may have a keeps- marker. Only discount it if we know its
            // owner is gone. Never touch or tidy a directory we failed to inspect.
            let Ok(areas) = store.areas() else { return Some(Owner::Running) };
            let mut names = Vec::new();
            for k in areas.iter().filter(|k| k.as_str() != area && !held.contains(&k.as_str())) {
                match store.list_area(k) {
                    Ok(entries) => names.extend(entries),
                    Err(_) if store.in_folder() && matches!(store.lock(k), Ok(Lock::Held(_))) => {}
                    Err(_) => return Some(Owner::Running),
                }
            }
            names
        }
    };
    let mut who = None;
    for k in names.iter().filter_map(|n| n.strip_suffix(mark.as_str())).filter(|k| *k != area && !held.contains(k)) {
        match holder(s, store, k) {
            Owner::Mine => return Some(Owner::Mine),
            Owner::Running => who = Some(Owner::Running),
            Owner::Gone => {}
        }
    }
    who
}

/// Whose area `area` is, without taking it over: this session's, a running app's, or nobody's (a
/// lock taken to tell goes at once). An area whose lock fails (not a recovery area of this
/// account, a lock file that can't be opened) is nobody's.
fn holder(s: &Session, store: &dyn RecoveryStore, area: &str) -> Owner {
    if s.recovery.own.as_ref().is_some_and(|o| o.area == area && o.store.location() == store.location()) {
        return Owner::Mine;
    }
    match store.lock(area) {
        Ok(Lock::Held(_) | Lock::ReadOnly) | Err(_) => Owner::Gone,
        Ok(Lock::Busy) => Owner::Running,
        Ok(Lock::Unsupported) => {
            let runs = store.announced(area).unwrap_or(false) || beating(store, area, stale_after(s), s.recovery.adopted.get(area).copied());
            if runs { Owner::Running } else { Owner::Gone }
        }
    }
}

/// Tidy away a gone app's area `area` once no copies are left in it, then let it go (`hold`). The
/// area is removed while it is still held, so an app taking a new area of that name meanwhile
/// finds it held or gone and takes the next name. Returns an entry that stays although the store
/// wrote it, since its bytes are other ones now, or a receipt that stays.
fn tidy(store: &dyn RecoveryStore, area: &str, hold: Vec<Hold>) -> std::result::Result<Option<String>, String> {
    tidy_in(|| Ok(WRITES.lock().unwrap_or_else(PoisonError::into_inner)), store, area, hold)
}

/// [`tidy`] once `turn` gives the turn to write; its error removes nothing.
fn tidy_in(
    turn: impl FnOnce() -> std::result::Result<MutexGuard<'static, ()>, String>,
    store: &dyn RecoveryStore,
    area: &str,
    hold: Vec<Hold>,
) -> std::result::Result<Option<String>, String> {
    let held = hold.first().map(|h| h.as_ref());
    if require_mutable(store, area, held).is_err() {
        return Ok(None);
    }
    let _turn = turn()?;
    let mine = store.list_area(area)?;
    // A folder the store can't prove it made (one the user keeps in the recovery folder) keeps
    // whatever is in it.
    if mine.iter().any(|n| n.ends_with(DOC_EXT)) {
        return Ok(None);
    }
    require_mutable(store, area, held)?;
    let (owned, others): (Vec<_>, Vec<_>) = mine.into_iter().partition(|n| store.owns(n));
    for n in &owned {
        store.remove(n)?;
    }
    let stays = match others.into_iter().find(|n| store.wrote(n)) {
        Some(name) => Some(name),
        None => store.receipt_in(area)?,
    };
    let after_unlock = store.retire(area, held)?;
    drop(hold);
    if let Some(finish) = after_unlock {
        finish()?;
    }
    store.remove_empty_area(area);
    Ok(stays)
}

/// [`tidy`] for the area of copy `file`, which was removed from `store`, when its app is gone. Nobody waits for
/// another copy that is being written: the next [`list`] tidies an area that stays here.
fn tidy_after_removal(s: &mut Session, store: &dyn RecoveryStore, file: &str) {
    let Some((area, _)) = file.split_once('/') else { return };
    let mut hold = vec![];
    if owner(s, store, area, &mut hold, false, &[]) == Owner::Gone
        && let Err(e) = tidy_in(|| turn_within(Duration::ZERO), store, area, hold)
    {
        log::warn!("Could not clean up recovery data: {e}");
    }
}

/// The copies of documents open now in this session.
fn open_copies(s: &Session) -> Vec<String> {
    s.documents().iter().filter_map(|d| d.recovery.as_ref()).map(|c| c.file.clone()).collect()
}

/// The copies of documents open now in this session that are in an area it left, in `store`.
fn left_copies(s: &Session, store: &dyn RecoveryStore) -> Vec<String> {
    s.recovery.left.values().filter(|(st, _)| st.location() == store.location()).map(|(_, f)| f.clone()).collect()
}

/// Housekeeping is best effort. A failure must not hide another area's drafts, or tell the
/// user that an already committed Restore failed. Keep paths out of automation replies.
fn cleanup<T>(result: std::result::Result<T, String>, warnings: &mut Vec<String>) {
    if let Err(e) = result {
        log::warn!("Could not clean up recovery data: {e}");
        warn_once(warnings, "Could not clean up some recovery data. Older copies may be offered again.");
    }
}

/// Add `message` to `warnings` unless it is there.
fn warn_once(warnings: &mut Vec<String>, message: &str) {
    if !warnings.iter().any(|w| w == message) {
        warnings.push(message.into());
    }
}

/// Only discovery can skip an unreadable area. Housekeeping and save use strict listings.
fn discover(store: &dyn RecoveryStore, area: &str, warnings: &mut Vec<String>) -> Option<Vec<String>> {
    match store.list_area(area) {
        Ok(names) => Some(names),
        Err(e) => {
            log::warn!("Could not inspect a recovery area: {e}");
            warn_once(warnings, "Some recovery data could not be checked. Check access to the Data Recovery folder.");
            None
        }
    }
}

fn list(s: &mut Session, _: &Value) -> Result<Value> {
    let store = need_store(s, "file.recovery.list")?;
    let open = open_copies(s);
    let left = left_copies(s, store.as_ref());
    let mut wait = kept::LOOK_WAIT;
    let mut warnings = vec![];
    let mut rows = vec![];
    for area in store.areas().map_err(EngineError::Other)? {
        let Some(names) = discover(store.as_ref(), &area, &mut warnings) else { continue };
        let copies = copies_in(&names);
        if copies.is_empty() && !store.made(&area) {
            continue;
        }
        let mut hold = vec![];
        let who = owner(s, store.as_ref(), &area, &mut hold, false, &[]);
        for (_, f) in &copies {
            let meta = read_meta(store.as_ref(), f);
            if kept::is_kept(s, &store, f, &meta, who, &mut wait) {
                continue;
            }
            let standing = if who == Owner::Gone {
                Standing::of(store.as_ref(), &area, f, &meta, &hold)
            } else {
                let copy_only = !recorded_copy(store.as_ref(), f) || !recorded_images(store.as_ref(), &area, &meta);
                Standing { copy_only, ..Standing::default() }
            };
            if standing.damaged && !standing.discardable {
                let file = format!("{f}{DOC_EXT}");
                let message = format!(
                    "The file {file} in the Data Recovery folder can't be opened. Move it to another folder, or delete it if you don't need it."
                );
                warn_once(&mut warnings, &message);
            }
            let title = if meta.title.is_empty() { f.rsplit('/').next().unwrap_or(f).to_string() } else { meta.title };
            let saved = meta.saved.or_else(|| store.written(&format!("{f}{DOC_EXT}")));
            rows.push(json!({
                "file": f, "title": title, "path": shown_path(meta.path), "format": meta.format, "saved": saved,
                "open": (who == Owner::Mine && open.contains(f)) || left.contains(f), "running": who == Owner::Running,
                "copyOnly": standing.copy_only, "damaged": standing.damaged, "discardable": standing.discardable,
            }));
        }
        // A gone app's empty area is tidied away.
        if who == Owner::Gone && copies.is_empty() {
            cleanup(tidy(store.as_ref(), &area, hold), &mut warnings);
        }
    }
    kept::settle(s);
    Ok(json!({ "copies": rows, "location": shown_location(store.as_ref()), "warnings": warnings }))
}

/// A gone app's area to act on: its name, the copies to act on, and its lock.
type Target = (String, Vec<String>, Vec<Hold>);

/// Does a discard delete copy `file`, with the details `meta`, of gone app's area `area`, held by `hold`? One of every
/// copy leaves a copy-only one and does not look for damage in it. When the person `named` the copy, an error says why
/// it stays.
fn discards(store: &dyn RecoveryStore, cmd: &str, area: &str, file: &str, meta: &Meta, named: bool, hold: &[Hold]) -> Result<bool> {
    if !named {
        let mutable = require_mutable(store, area, hold.first().map(|h| h.as_ref())).is_ok();
        let owned = mutable && store.owns(&format!("{file}{DOC_EXT}"));
        return Ok(!Standing::copy_only(store, area, file, meta, mutable, owned));
    }
    let standing = Standing::of(store, area, file, meta, hold);
    if standing.discardable {
        return Ok(true);
    }
    Err(if standing.damaged {
        bad(cmd, format!("`{file}` is damaged but cannot be discarded"))
    } else {
        bad(cmd, format!("`{file}` can be recovered as a copy but cannot be discarded"))
    })
}

/// The copies a command acts on, by gone app's area, each area held until its hold is dropped:
/// `file` (a copy a crash left behind), or every one when `p` leaves `file` out ([`text_param`]
/// refuses a value of another type). Every one does not include those that [`list`] leaves out.
fn targets(s: &mut Session, shared: &Arc<dyn RecoveryStore>, cmd: &str, p: &Value, discard: bool, warnings: &mut Vec<String>) -> Result<Vec<Target>> {
    let store = shared.as_ref();
    let mut wait = kept::LOOK_WAIT;
    let file = text_param(p, "file", cmd)?;
    let mut copies = vec![];
    for area in store.areas().map_err(EngineError::Other)? {
        if let Some(names) = discover(store, &area, warnings) {
            copies.extend(copies_in(&names));
        }
    }
    if let Some(f) = file
        && !copies.iter().any(|(_, c)| c == f)
    {
        return Err(bad(cmd, format!("no recovery copy `{f}` (see file.recovery.list)")));
    }
    // A copy this session left in an area it had to leave is still its own.
    let left = left_copies(s, store);
    if let Some(f) = file
        && left.iter().any(|c| c == f)
    {
        return Err(bad(cmd, format!("`{f}` is the copy of a document open now")));
    }
    let picked = |c: &str| file.is_none_or(|f| f == c) && !left.iter().any(|l| l == c);
    let areas: BTreeSet<&str> = copies.iter().filter(|(_, c)| picked(c)).map(|(a, _)| a.as_str()).collect();
    let mut out: Vec<Target> = vec![];
    for area in areas {
        let mut hold = vec![];
        let held: Vec<&str> = out.iter().map(|(a, _, _)| a.as_str()).collect();
        match (owner(s, store, area, &mut hold, true, &held), file) {
            (Owner::Gone, _) => {
                let mut files = vec![];
                for (_, f) in copies.iter().filter(|(a, c)| a == area && picked(c)) {
                    let meta = read_meta(store, f);
                    if file.is_none() && kept::is_kept(s, shared, f, &meta, Owner::Gone, &mut wait) {
                        continue;
                    }
                    if !discard || discards(store, cmd, area, f, &meta, file.is_some(), &hold)? {
                        files.push(f.clone());
                    }
                }
                if !files.is_empty() {
                    out.push((area.to_string(), files, hold));
                }
            }
            (Owner::Mine, Some(f)) => return Err(bad(cmd, format!("`{f}` is the copy of a document open now"))),
            (Owner::Running, Some(f)) => return Err(bad(cmd, format!("`{f}` belongs to a VectorCraft that is running"))),
            _ => {}
        }
    }
    Ok(out)
}

/// Names a copy that opens without its original file or has an empty title. Keeps a nonblank
/// File Info title. If File Info has no title, it can inherit the replaced title ([`fileio::is_own_title`]).
/// `file` is the copy's name in the store.
fn name_restored(doc: &mut Document, meta: &mut Meta, file: &str) {
    if meta.path.is_none() || doc.title.is_empty() {
        let name = recovered_name(meta, &doc.title, file);
        let own = std::mem::replace(&mut doc.title, name);
        let no_info_title = doc.metadata.title.as_deref().is_none_or(|t| t.trim().is_empty());
        if no_info_title && own != doc.title && fileio::is_own_title(&own) {
            doc.metadata.title = Some(own);
        }
    }
    // The restored copy's details give the next prompt the name the document opens with now.
    if meta.path.is_none() {
        meta.title = format!("{}{RECOVERED_MARK}", doc.title);
        meta.name = Some(doc.title.clone());
    }
}

/// The name a restored document takes: the one its copy's details record. An older copy's details
/// have only the tab's title, which loses the mark a recovered or converted document's tab had, else
/// its file extension. A copy whose details are missing uses `own`, the title stored in it, without
/// a known extension. A copy without any title is named after `file`, the copy itself.
fn recovered_name(meta: &Meta, own: &str, file: &str) -> String {
    let marked = |title: &str| [RECOVERED_MARK, CONVERTED_MARK].iter().find_map(|mark| title.strip_suffix(mark)).map(str::to_string);
    // A mark the stored title ends in too is part of the name. The tab showed any other marked name
    // without an extension already.
    let from_title = |title: &str| marked(title).filter(|_| title != own).unwrap_or_else(|| fileio::title_stem(title));
    let recorded = meta.name.clone().unwrap_or_else(|| from_title(&meta.title));
    [recorded, fileio::title_stem(own)].into_iter().find(|name| !name.is_empty()).unwrap_or_else(|| file.to_string())
}

/// Opens `file` as a modified document named "<name> [Recovered]". A draft that moves into this
/// session's area keeps its original path for Save As. A draft left in its source area opens
/// without that save target.
fn restore_one(s: &mut Session, store: &Arc<dyn RecoveryStore>, file: &str, from: &str, hold: &[Hold]) -> Result<Value> {
    vectorcraft_doc::cancel::check()?;
    let bytes = store.read(&format!("{file}{DOC_EXT}")).map_err(EngineError::Other)?;
    vectorcraft_doc::cancel::check()?;
    // A details entry that is missing or can't be parsed does not say whether a script's command
    // changed the document: the copy restores as one a script opened, and the details written for
    // it say so.
    let read = try_read_meta(store.as_ref(), file);
    let missing_details = read.is_none();
    let mut meta = read.unwrap_or_else(|| Meta { by_script: true, ..Meta::default() });
    // The restored document is unsaved work, whatever the files on disk hold.
    meta.saved_files.clear();
    let (mut doc, _, mut warnings) = fileio::decode_native_file(&bytes).map_err(|e| EngineError::Other(format!("recovery copy `{file}`: {e}")))?;
    // A frame whose first paragraph continues from the frame before draws it without the
    // paragraph's first-line indent and list marker.
    super::threads::mark_continued(&mut doc);
    if store.in_folder() && missing_details {
        warnings.push(
            "The recovery details were missing or unreadable. Images kept separately may be missing; the original draft was left in place.".into(),
        );
    }
    // The images, from the entries of the copy's area.
    let mut copy_only = require_mutable(store.as_ref(), from, hold.first().map(|h| h.as_ref())).is_err()
        || !owns_copy(store.as_ref(), file)
        || (store.in_folder() && missing_details);
    let mut blobs: BTreeMap<String, Arc<Vec<u8>>> = BTreeMap::new();
    for (key, r) in &meta.images {
        vectorcraft_doc::cancel::check()?;
        // Keys sharing an entry share its bytes: each entry is read (and written again) once.
        let read = match blobs.get(&r.blob) {
            Some(data) => Ok(data.clone()),
            None => {
                let name = format!("{from}/{}", r.blob);
                copy_only |= !store.owns(&name);
                store.read(&name).map(Arc::new)
            }
        };
        match read {
            Ok(data) => {
                let mut blob = ImageBlob { mime: r.mime.clone(), bytes: data, proxy: None, file_font: Default::default() };
                // Until the linked file is read, the preview stands in for it.
                if r.proxy {
                    blob.proxy = Some(blob.bytes.clone());
                }
                blobs.insert(r.blob.clone(), blob.bytes.clone());
                doc.images.insert(key.clone(), blob);
            }
            Err(e) => {
                copy_only |= store.in_folder();
                warnings.push(format!("the image “{key}” of the recovered document couldn't be read: {e}"));
            }
        }
    }
    if copy_only {
        // Keep relative links, but never direct a regular Save back to an unverified original.
        meta.links_from = meta.path.take().or(meta.links_from);
        // The original opens from its file, not as an unverified copy.
        meta.source_file = None;
        // The format is not verified either: without it, no link to that file may be written.
        meta.links_format = None;
        // Unverified metadata must not choose arbitrary entry names in a different, owned area.
        let mut safe = BTreeMap::new();
        meta.images.retain(|_, r| {
            let Some(data) = blobs.get(&r.blob) else { return false };
            r.blob = blob_name(data);
            safe.insert(r.blob.clone(), data.clone());
            true
        });
        blobs = safe;
    }
    // Linked files are looked for from the document's own folder, else from the file it was read from.
    let links_from = meta.path.clone().or_else(|| meta.links_from.clone());
    let base = super::links::LinkBase::file(links_from.as_deref());
    let links = super::links::resolve_in_own_colors(&mut doc, base, s.prefs.update_links == "automatically", s.prefs.low_res_proxy_eps);
    vectorcraft_doc::cancel::check()?;
    // Read before measuring: type the fonts change under as the copy opens is laid out again. A copy
    // made before the installed fonts had been read is too ([`Session::poll_fonts`]): no count of
    // changes gets to `u64::MAX`.
    doc.type_measured.set(if meta.before_installed_fonts { u64::MAX } else { super::fonts::generation() });
    doc.unresolved_fonts.clone_from(&meta.unresolved_fonts);
    Session::resolve_fonts_if_read(&mut doc);
    let (fonts, looked, font_notes) =
        if s.prefs.load_document_fonts { super::documentfonts::load(&doc, links_from.as_deref()).unwrap_or_default() } else { Default::default() };
    vectorcraft_doc::cancel::check()?;
    let area = claim(s, store)?;
    let mut taken: Vec<String> = copies_in(&store.list_area(&area).map_err(EngineError::Other)?).into_iter().map(|(_, f)| f).collect();
    taken.extend(open_copies(s));
    let stem = file.rsplit('/').next().unwrap_or(file);
    name_restored(&mut doc, &mut meta, stem);
    let preferred = format!("{area}/{stem}");
    let mine = if copy_only || taken.contains(&preferred) || !store.available(&preferred) {
        fresh_name(store.as_ref(), &area, &safe_stem(stem), &taken)?
    } else {
        preferred
    };
    {
        let _turn = WRITES.lock().unwrap_or_else(|e| e.into_inner());
        // A cancellation before publication leaves the source available. Once the first destination
        // write starts, finish the copy and report its outcome instead of returning Cancelled.
        vectorcraft_doc::cancel::check()?;
        let dest = s.recovery.own.as_ref().and_then(|own| own.hold.as_deref());
        require_mutable(store.as_ref(), &area, dest).map_err(EngineError::Other)?;
        let images = blobs.iter().map(|(key, data)| (key.clone(), data)).collect();
        uncancelable(|| {
            store_images(store.as_ref(), &area, &mut meta, &images)?;
            let meta_bytes = serde_json::to_vec_pretty(&meta).map_err(|e| e.to_string())?;
            // The details go first: a crash in between leaves no copy without them (a copy is its
            // document entry), and the copy in the old area stays whole.
            store.write(&format!("{mine}{META_EXT}"), &meta_bytes)?;
            store.write(&format!("{mine}{DOC_EXT}"), &bytes)
        })
        .map_err(EngineError::Other)?;
    }
    // The copy's images in an owned old area go with that area once no copy is left there.
    if !copy_only {
        let result = require_mutable(store.as_ref(), from, hold.first().map(|h| h.as_ref())).and_then(|()| remove_copy_files(store.as_ref(), file));
        cleanup(result, &mut warnings);
    }
    // Bind only after the copy's external resources and linked files have been restored.
    warnings.extend(Session::refresh_text_bounds_after_font_load(&mut doc, fonts.is_some()));
    warnings.extend(font_notes);
    warnings.extend(links.warnings.iter().cloned());
    let index = s.add_document(doc, meta.path.clone());
    let st = s.doc_mut()?;
    st.mark_recovered();
    st.links_from = links_from;
    st.links_format = meta.links_format.as_deref().and_then(fileio::format).map(|f| f.id);
    st.source_file = meta.source_file.clone();
    st.document_fonts = fonts;
    st.looked_for_document_fonts = looked;
    st.imported_from = meta.imported_from.clone();
    st.also_imported_from = meta.also_imported_from.clone();
    st.import_losses = meta.import_losses.clone();
    st.other_losses = meta.other_losses.clone().limited();
    st.opened_text_as = meta.text_as.unwrap_or_default();
    st.opened_from_pdf_content = meta.from_pdf_content;
    st.format = SAVE_FORMATS.iter().copied().find(|f| *f == meta.format).unwrap_or("vectorcraft");
    if meta.svg_open_standard_sizing {
        st.svg_open_sizing = vectorcraft_svg::ImportSizing::Standard;
    }
    st.svg_open_restored = meta.svg_open_restored;
    st.svg_open_physical = meta.svg_open_physical;
    if matches!(st.format, "svg" | "svgz")
        && let Some(options) = meta.svg_save_options
    {
        st.save_options = options;
        st.save_artboards = st.doc.artboards.iter().map(|artboard| artboard.id).collect();
    }
    if meta.by_script {
        st.by_script = Some(crate::doc_state::ByScript::Opened);
    }
    if let Some(pdf) = meta.native_pdf_compatible {
        st.save_options.insert("pdfCompatible".into(), json!(pdf));
    }
    if let Some(preview) = meta.native_preview {
        st.save_options.insert("preview".into(), json!(preview));
    }
    st.mark_unsaved();
    // The copy stays until the document is saved or closed.
    st.recovery = Some(RecoveryCopy { file: mine.clone(), doc: st.doc.clone(), details: details_of(st) });
    let title = st.title();
    Ok(super::fileio::merge(
        json!({ "index": index, "title": title, "file": mine, "path": shown_path(meta.path), "warnings": warnings }),
        links.to_json(),
    ))
}

/// `file.recovery.restore`.
pub(crate) fn restore(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "file.recovery.restore";
    let store = need_store(s, C)?;
    let one = text_param(p, "file", C)?.is_some();
    let (mut restored, mut failed, mut warnings) = (vec![], vec![], vec![]);
    for (area, files, hold) in targets(s, &store, C, p, false, &mut warnings)? {
        for f in files {
            match restore_one(s, &store, &f, &area, &hold) {
                Ok(r) => restored.push(r),
                Err(EngineError::Cancelled) => {
                    cleanup(tidy(store.as_ref(), &area, hold), &mut warnings);
                    if restored.is_empty() {
                        return Err(EngineError::Cancelled);
                    }
                    return Ok(json!({ "restored": restored, "failed": failed, "warnings": warnings, "cancelled": true }));
                }
                Err(e) if one => return Err(e),
                // A damaged copy doesn't hold the others back.
                Err(e) => failed.push(json!({ "file": f, "error": e.to_string() })),
            }
        }
        cleanup(tidy(store.as_ref(), &area, hold), &mut warnings);
    }
    kept::settle(s);
    Ok(json!({ "restored": restored, "failed": failed, "warnings": warnings }))
}

fn discard(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "file.recovery.discard";
    let store = need_store(s, C)?;
    let named = text_param(p, "file", C)?.is_some();
    let mut discarded = vec![];
    let mut warnings = vec![];
    for (area, files, hold) in targets(s, &store, C, p, true, &mut warnings)? {
        for f in files {
            require_mutable(store.as_ref(), &area, hold.first().map(|h| h.as_ref())).map_err(EngineError::Other)?;
            discard_copy(store.as_ref(), &area, &f, named, &mut warnings).map_err(EngineError::Other)?;
            discarded.push(f);
        }
        let left = tidy(store.as_ref(), &area, hold);
        cleanup(left.and_then(|name| name.map_or(Ok(()), |name| stays(&name))), &mut warnings);
    }
    kept::settle(s);
    Ok(json!({ "discarded": discarded, "warnings": warnings }))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "file.recovery.save",
            "Save Recovery Data",
            [],
            None,
            "{} write a recovery copy of every modified document whose content, own file or source files changed since its last copy, in this app's own area of the store (the app does this every autosaveInterval minutes while autosaveRecovery is on; documents of more than 20000 objects are skipped while recoveryOffForComplex is on). An open dialog's live preview is neither copied nor counted as a change. Images are stored apart, each once while unchanged. A copy goes when its document is saved, reverted or closed; when the folder of the saved file did not answer in time, the copy stays until that folder has been flushed → {saved: [{file, title, bytes, imageBytes (images written this time)}], skipped: [{title, reason}], location} (location: the recovery folder, or browser storage on the web; null under automation read roots when the folder is outside them)",
            has_store,
            save
        ),
        cmd!(
            query "file.recovery.list",
            "Recovery Data",
            [],
            None,
            "{} the recovery copies in the store → {copies: [{file (\"<area>/<name>\"), title, path (the document's file, if it had one), format, saved (Unix seconds or null; the time of its file when its details can't be read), open (the copy of a document open here), running (kept by another VectorCraft that is running), copyOnly (not known to be written whole by this app; Restore opens a copy of it and its files stay), damaged (its file was cut short or overwritten and can't be opened), discardable (file.recovery.discard deletes it when file names it)}], location, warnings}; copies neither open nor running were left behind by a crash; a copy that stays only until the folder of a saved file has been flushed is left out while that file can be read and is as it was saved; under automation read roots, path is null when the document's file is outside them, and location when the recovery folder is",
            has_store,
            list
        ),
        cmd!(
            "file.recovery.restore",
            "Restore Recovered Documents",
            [],
            None,
            "{file?} open a copy left behind by a crash (default: every one that file.recovery.list names; a running VectorCraft's copies are never taken) as a new document titled \"<name> [Recovered]\": modified, and Save asks where to save it (suggesting its original file) → {restored: [{index, title, file, path, warnings, missingLinks, modifiedLinks, updatedLinks}], failed: [{file, error}] (damaged copies, when restoring every one; a named one fails the command), warnings}; under automation read roots, path is null when the original file is outside them. Inks of a linked file that are converted to RGB, such as those of a CMYK image with transparency, go through the CMYK profile the file embeds when it is usable, else through the restored document's CMYK space, with the black point compensation of Color Settings both times (the profile of a JPEG 2000 file is used without it). When cancellation stops a batch after at least one copy opens, the engine result includes those copies and cancelled: true. An MCP request canceled by the client receives no reply. A copy stays in this app's area until saved or closed. A copyOnly source is never moved or deleted",
            has_store,
            restore
        ),
        cmd!(
            "file.recovery.discard",
            "Discard Recovered Documents",
            [],
            None,
            "{file?} delete a copy left behind by a crash (default: every one that file.recovery.list names and does not mark copyOnly; file can also name a copyOnly one that is marked discardable, such as a damaged one; copies of open documents and running VectorCraft apps stay) → {discarded: [file…], warnings}",
            has_store,
            discard
        ),
    ]
}
