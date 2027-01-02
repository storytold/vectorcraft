//! The commands that change the User Defined libraries of every kind: copy a loaded library into the
//! user library folder, rename a library and delete one ([`Commands`]).
//!
//! A library is its file, so renaming changes the file's name and, in a format that keeps a name
//! ([`LibraryFile::renamed`]), that name; the rest of the file stays as it is. Before a file changes,
//! the folder is read again: a file whose bytes are not the ones listed is left alone with
//! [`CHANGED_OUTSIDE`]. The ids of renamed and deleted libraries are remembered for the session
//! ([`UserLibraries`]), so that what refers to a library can follow it.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{
    DAMAGED_LIBRARY, Extra, Libraries, LibraryFile, LibraryInfo, SavedAs, extension, file_name, fileio, free_name, library_file_name, library_files,
    library_tab_name, log_skipped, read_file, shown_library_id, stem, write_new_file,
};
use crate::cmd::library::check_name;
use crate::cmd::{EngineError, Result, Session, bad, text_param};

/// The error for a library whose file no longer holds what was listed.
pub const CHANGED_OUTSIDE: &str =
    "the library's file was changed outside VectorCraft and has been read again. Look at what the library has now, then try again";

/// The error for copying a loaded library whose file no longer holds what was loaded.
pub const CHANGED_SINCE_LOADED: &str = "the library's file was changed since the library was loaded. Load it again, then copy it";

/// The error for renaming a library whose file is gone.
pub const FILE_GONE: &str = "the library's file is no longer in the user library folder";

/// The error for a file that is marked read-only.
pub const READ_ONLY: &str = "the file is read-only";

/// The error for a name with a line break or another control character.
pub const CONTROL_CHARACTER: &str = "`name` can't have line breaks or other control characters";

/// The most bytes of a file name made from a library's name. File systems take 255, and a number can
/// be added.
const MAX_FILE_NAME: usize = 240;

/// One rename or deletion of a User Defined library ([`UserLibraries::changes_since`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LibraryChange {
    /// The library with the id `from` has the id `to`.
    Renamed { from: String, to: String },
    /// The library with the id `id` is deleted.
    Deleted { id: String },
}

/// The User Defined libraries of one kind, whatever the kind is.
pub trait UserLibraries {
    /// The user library folder; `None` where there is none.
    fn folder(&self) -> Option<&str>;
    /// The User Defined libraries as last listed, each with the path of its file.
    fn user_files(&self) -> Vec<(&LibraryInfo, &str)>;
    /// The libraries renamed in this session: each former id and the id now. An id under which a library
    /// is listed again is not a former one.
    fn renames(&self) -> Vec<(&str, &str)>;
    /// The id that library `id` has now when it was renamed in this session.
    fn renamed_to(&self, id: &str) -> Option<&str>;
    /// Was library `id` deleted in this session? False when a library is listed under `id` again.
    fn was_deleted(&self, id: &str) -> bool;
    /// The ids of the libraries deleted in this session that no library is listed under again.
    fn deletions(&self) -> Vec<&str>;
    /// How many renames and deletions there were. While it stays the same, [`Self::renames`] and
    /// [`Self::deletions`] name nothing new.
    fn changes(&self) -> u64;
    /// The renames and deletions after the first `count`, in the order they were made. Each names the
    /// library by the id it had then, which another library can have now.
    fn changes_since(&self, count: u64) -> &[LibraryChange];
    /// The SHA-256 of the file of User Defined library `id` as last listed, in hexadecimal: the
    /// `sha256` with which the delete command deletes only that version.
    fn version(&self, id: &str) -> Option<String>;
}

impl<L: LibraryFile> UserLibraries for Libraries<L> {
    fn folder(&self) -> Option<&str> {
        self.user_dir()
    }
    fn user_files(&self) -> Vec<(&LibraryInfo, &str)> {
        self.extra.iter().filter(|e| e.info.category == "user").filter_map(|e| Some((&e.info, e.path.as_deref()?))).collect()
    }
    fn renames(&self) -> Vec<(&str, &str)> {
        self.renamed.iter().filter(|(old, _)| !self.lists(old)).map(|(old, new)| (old.as_str(), new.as_str())).collect()
    }
    fn renamed_to(&self, id: &str) -> Option<&str> {
        self.renamed.iter().find(|(old, _)| old == id && !self.lists(id)).map(|(_, new)| new.as_str())
    }
    fn was_deleted(&self, id: &str) -> bool {
        self.deleted.contains(id) && !self.lists(id)
    }
    fn deletions(&self) -> Vec<&str> {
        self.deleted.iter().filter(|id| !self.lists(id)).map(String::as_str).collect()
    }
    fn changes(&self) -> u64 {
        self.changes.len() as u64
    }
    fn changes_since(&self, count: u64) -> &[LibraryChange] {
        usize::try_from(count).ok().and_then(|count| self.changes.get(count..)).unwrap_or_default()
    }
    fn version(&self, id: &str) -> Option<String> {
        let hash = self.user_entry(id)?.file_hash?;
        Some(hash.iter().map(|b| format!("{b:02x}")).collect())
    }
}

/// A library that was looked up, with its info.
type Found<L> = Option<(LibraryInfo, Arc<L>)>;

/// The commands for the User Defined libraries of one kind.
pub(crate) struct Commands<L: 'static> {
    pub(crate) rename: &'static str,
    pub(crate) delete: &'static str,
    /// The command that lists the libraries, which errors name.
    pub(crate) list: &'static str,
    /// What errors call a library, such as "swatch library".
    pub(crate) noun: &'static str,
    /// The session's libraries of the kind.
    pub(crate) of: fn(&mut Session) -> &mut Libraries<L>,
    /// Every library of the kind, the built-in ones included.
    pub(crate) all: fn(&Session) -> Vec<LibraryInfo>,
    /// The library with an id or a name.
    pub(crate) find: fn(&Session, &str) -> Found<L>,
}

impl<L: LibraryFile + 'static> Commands<L> {
    /// The library that `p`'s `library` names. A name that several libraries have is an error, which
    /// lists their ids.
    pub(super) fn library(&self, s: &Session, p: &Value, cmd: &str) -> Result<(LibraryInfo, Arc<L>)> {
        let key = text_param(p, "library", cmd)?.ok_or_else(|| bad(cmd, format!("missing `library` (see {})", self.list)))?;
        let found = (self.find)(s, key).ok_or_else(|| bad(cmd, format!("no {} `{key}` (see {})", self.noun, self.list)))?;
        let has_name = |l: &LibraryInfo| l.name.eq_ignore_ascii_case(key);
        // A library that an id finds, a former one included, is the one meant, whatever others are named.
        if found.0.id != key && has_name(&found.0) {
            let named: Vec<String> = (self.all)(s).iter().filter(|l| has_name(l)).map(|l| shown_library_id(s, &l.id)).collect();
            if named.len() > 1 {
                return Err(bad(cmd, format!("more than one {} is named `{key}`. Give the id of one: {}", self.noun, named.join(", "))));
            }
        }
        Ok(found)
    }

    /// The User Defined library that `p`'s `library` names. For any other library, the error says what
    /// kind it is.
    fn user_library(&self, s: &Session, p: &Value, cmd: &str) -> Result<LibraryInfo> {
        let (info, _) = self.library(s, p, cmd)?;
        match info.category {
            "user" => Ok(info),
            "loaded" => Err(bad(cmd, format!("`{}` is a loaded library: only a User Defined library can be renamed or deleted", info.name))),
            _ => Err(bad(cmd, format!("`{}` is a built-in library: only a User Defined library can be renamed or deleted", info.name))),
        }
    }

    /// Rename a User Defined library: `{library, name}` → `{library, name, renamed, path?}`.
    pub(crate) fn rename(&self, s: &mut Session, p: &Value) -> Result<Value> {
        let cmd = self.rename;
        let info = self.user_library(s, p, cmd)?;
        let name = text_param(p, "name", cmd)?.map(str::trim).filter(|n| !n.is_empty()).ok_or_else(|| bad(cmd, "missing `name`"))?;
        check_name(name, cmd)?;
        if name.chars().any(char::is_control) {
            return Err(bad(cmd, CONTROL_CHARACTER));
        }
        let built_in: Vec<String> = (self.all)(s).into_iter().filter(|l| !matches!(l.category, "user" | "loaded")).map(|l| l.name).collect();
        let libraries = (self.of)(s);
        let now = libraries.rename_user(&info, name, &built_in, cmd)?;
        let renamed = now.is_some();
        let now = now.unwrap_or(info);
        let mut out = json!({"library": now.id, "name": now.name, "renamed": renamed});
        if let Some(path) = libraries.shown_path(&now.id) {
            out["path"] = json!(path);
        }
        Ok(out)
    }

    /// Delete a User Defined library and its file: `{library, sha256?}` → `{library, name, deleted}`.
    /// With `sha256` ([`UserLibraries::version`]), a library listed with other bytes stays.
    pub(crate) fn delete(&self, s: &mut Session, p: &Value) -> Result<Value> {
        let cmd = self.delete;
        let info = self.user_library(s, p, cmd)?;
        let version = text_param(p, "sha256", cmd)?;
        if version.is_some_and(|v| v.len() != 64 || !v.bytes().all(|b| b.is_ascii_hexdigit())) {
            return Err(bad(cmd, "`sha256` must be 64 hexadecimal digits"));
        }
        let libraries = (self.of)(s);
        if version.is_some_and(|v| libraries.version(&info.id).is_none_or(|now| !now.eq_ignore_ascii_case(v))) {
            return Err(bad(cmd, CHANGED_OUTSIDE));
        }
        let deleted = libraries.delete_user(&info, cmd)?;
        Ok(json!({"library": info.id, "name": info.name, "deleted": deleted}))
    }

    /// Copy a loaded library into the user library folder as command `cmd`
    /// ([`Libraries::copy_to_user`]): `{library}` → `{library, name, copied, path?}`.
    pub(crate) fn copy(&self, s: &mut Session, p: &Value, cmd: &str, ext: &str, encode: impl FnOnce(&L) -> Result<Vec<u8>>) -> Result<Value> {
        let (info, _) = self.library(s, p, cmd)?;
        let libraries = (self.of)(s);
        let (info, copied) = match info.category {
            "loaded" => {
                let (info, _, copied) = libraries.copy_to_user(&info.id, ext, encode, cmd)?;
                (info, copied)
            }
            "user" => (info, false),
            _ => return Err(bad(cmd, format!("`{}` is built in and always listed", info.name))),
        };
        let mut out = json!({"library": info.id, "name": info.name, "copied": copied});
        if let Some(path) = libraries.shown_path(&info.id) {
            out["path"] = json!(path);
        }
        Ok(out)
    }
}

/// There is a user library folder in `libraries` (the desktop app sets one).
pub(crate) fn has_folder<L: LibraryFile>(libraries: &Libraries<L>) -> std::result::Result<(), String> {
    libraries.user_dir().map(|_| ()).ok_or_else(|| "no user library folder here".into())
}

impl<L: LibraryFile> Libraries<L> {
    /// Is a library listed under `id` itself?
    pub(super) fn lists(&self, id: &str) -> bool {
        self.extra.iter().any(|e| e.info.id == id)
    }

    /// The entry of User Defined library `id`.
    fn user_entry(&self, id: &str) -> Option<&Extra<L>> {
        self.extra.iter().find(|e| e.info.category == "user" && e.info.id == id)
    }

    /// Forget the former ids that libraries are listed under again.
    pub(super) fn drop_listed_ids(&mut self) {
        let listed: HashSet<&str> = self.extra.iter().map(|e| e.info.id.as_str()).collect();
        self.renamed.retain(|(old, _)| !listed.contains(old.as_str()));
        self.deleted.retain(|id| !listed.contains(id.as_str()));
    }

    /// Read the folder again before the file of User Defined library `info` changes → the path of the
    /// file, and the hash of its bytes, when they are still the listed ones. `None` when the file is
    /// gone, and the library has then left the list. A file that can't be read is an error, and its
    /// library stays listed. So is a folder that can't be read, and all its libraries stay listed.
    fn check_listed(&mut self, info: &LibraryInfo, cmd: &str) -> Result<Option<(String, [u8; 32])>> {
        if let Some(why) = self.user_dir().and_then(unreadable_folder) {
            return Err(bad(cmd, format!("the user library folder can't be read: {why}")));
        }
        let listed = self.user_entry(&info.id).and_then(|e| Some((e.path.clone()?, e.file_hash?, e.lib.clone(), e.notes.clone())));
        let (path, hash, lib, notes) = listed.ok_or_else(|| bad(cmd, format!("`{}` isn't a User Defined library", info.name)))?;
        let skipped = self.rescan_files();
        log_skipped(&skipped);
        if let Some(now) = self.user_entry(&info.id) {
            return if now.file_hash == Some(hash) { Ok(Some((path, hash))) } else { Err(bad(cmd, CHANGED_OUTSIDE)) };
        }
        let file = file_name(&path);
        let Some((_, why)) = skipped.into_iter().find(|(skipped, _)| *skipped == file) else { return Ok(None) };
        if why == DAMAGED_LIBRARY {
            return Err(bad(cmd, CHANGED_OUTSIDE));
        }
        let after = |e: &Extra<L>| e.info.category == "user" && e.path.as_ref().is_some_and(|p| p.to_lowercase() > path.to_lowercase());
        let place = self.extra.iter().position(after).unwrap_or(self.extra.len());
        self.extra.insert(place, Extra { info: info.clone(), path: Some(path), file_hash: Some(hash), lib, notes });
        Err(bad(cmd, format!("`{file}` can't be read: {why}")))
    }

    /// Delete the file of User Defined library `info`, which leaves the list. → whether there was a
    /// file to delete: one that is gone already is no error.
    fn delete_user(&mut self, info: &LibraryInfo, cmd: &str) -> Result<bool> {
        let file = self.check_listed(info, cmd)?;
        if let Some((path, hash)) = &file
            && let Err(e) = remove(path, Some(*hash))
        {
            self.rescan();
            return Err(bad(cmd, format!("`{}` can't be deleted: {}", file_name(path), e.replace(path.as_str(), &file_name(path)))));
        }
        let id = info.id.as_str();
        // Every id that found the library is one of a deleted library now.
        let (gone, kept) = std::mem::take(&mut self.renamed).into_iter().partition::<Vec<_>, _>(|(_, now)| now == id);
        self.renamed = kept;
        let copies = self.copied.extract_if(.., |(_, user)| user == id);
        let ids: Vec<String> = gone.into_iter().chain(copies).map(|(other, _)| other).chain([id.to_string()]).collect();
        self.saved_as.remove(&id.to_lowercase());
        self.pattern_docs.remove(id);
        self.extra.retain(|e| e.info.id != id);
        for id in ids {
            // A library loaded again after it was copied is listed itself, and stays.
            if !self.lists(&id) {
                self.changes.push(LibraryChange::Deleted { id: id.clone() });
            }
            self.deleted.insert(id);
        }
        self.rescan();
        Ok(file.is_some())
    }

    /// Give User Defined library `info` the name `name`, which no library of the kind may have yet
    /// (compared without case; `built_in` are the names of the built-in ones). Its file is named after
    /// it ([`library_file_name`]), cut to what a file's name can hold. No file is replaced: a name that
    /// is taken gets a number when the file holds the library's name, and is an error when the file's
    /// name is the library's name. → the library as it is now, or `None` when it has that name already.
    fn rename_user(&mut self, info: &LibraryInfo, name: &str, built_in: &[String], cmd: &str) -> Result<Option<LibraryInfo>> {
        let Some((path, hash)) = self.check_listed(info, cmd)? else {
            self.rescan();
            return Err(bad(cmd, FILE_GONE));
        };
        if info.name == name {
            return Ok(None);
        }
        let old_file = file_name(&path);
        let fail = |why: String| bad(cmd, format!("`{old_file}` can't be renamed: {}", why.replace(&path, &old_file)));
        let bytes = crate::file_access::unconfined(|| read_file(&path)).map_err(|e| fail(e.to_string()))?;
        if <[u8; 32]>::from(Sha256::digest(&bytes)) != hash {
            return Err(bad(cmd, CHANGED_OUTSIDE));
        }
        let dir = self.user_dir().unwrap_or_default().to_string();
        let inner = L::renamed(&bytes, name);
        let mut file = shortened(&library_file_name(name, &extension(&old_file)));
        let mut taken: HashSet<String> =
            library_files(&dir, L::EXTS).iter().map(|p| file_name(p)).filter(|f| *f != old_file).map(|f| f.to_lowercase()).collect();
        if inner.is_some() {
            file = free_name(&file, &mut taken);
        }
        // What the list will show: the name the file holds, or the file's own name.
        let wanted = if inner.is_some() { name } else { stem(&file) }.to_string();
        let same = |other: &str| other.to_lowercase() == wanted.to_lowercase();
        let others = self.extra.iter().filter(|e| e.info.id != info.id).map(|e| &e.info.name);
        if let Some(other) = built_in.iter().chain(others).find(|other| same(other)) {
            return Err(bad(cmd, format!("another library is named `{other}`")));
        }
        if inner.is_none() && taken.contains(&file.to_lowercase()) {
            return Err(bad(cmd, format!("the user library folder already has a file `{file}`")));
        }
        let new_bytes = inner.as_deref().unwrap_or(&bytes);
        let read = || L::read(new_bytes, stem(&file)).ok().map(|(lib, _)| library_tab_name(&file, lib.name()));
        if crate::guard::catch_panic(read).ok().flatten().as_ref() != Some(&wanted) {
            return Err(fail("the name it holds can't be changed".into()));
        }
        let new_path = Path::new(&dir).join(&file).to_string_lossy().to_string();
        if new_path == path && new_bytes == bytes.as_slice() {
            return Ok(None);
        }
        if let Err(why) = replace(&path, &new_path, (new_bytes != bytes.as_slice()).then_some(new_bytes), &bytes) {
            self.rescan();
            return Err(fail(why.replace(&new_path, &file)));
        }
        let id = format!("user/{file}");
        self.saved_as.remove(&info.id.to_lowercase());
        self.saved_as.insert(id.to_lowercase(), SavedAs { name: name.to_string(), hash: Sha256::digest(new_bytes).into() });
        self.follow_rename(&info.id, &id);
        self.rescan();
        let now = self.user_entry(&id).map(|e| e.info.clone());
        now.map(Some).ok_or_else(|| bad(cmd, format!("`{file}` can't be read as a library")))
    }

    /// Every id that finds library `old` finds it as `new`.
    fn follow_rename(&mut self, old: &str, new: &str) {
        if old == new {
            return;
        }
        for (_, now) in self.renamed.iter_mut().chain(&mut self.copied).filter(|(_, now)| now == old) {
            *now = new.to_string();
        }
        self.renamed.retain(|(was, _)| was != new);
        self.renamed.push((old.to_string(), new.to_string()));
        self.deleted.remove(new);
        self.changes.push(LibraryChange::Renamed { from: old.to_string(), to: new.to_string() });
        if let Some(doc) = self.pattern_docs.remove(old) {
            self.pattern_docs.insert(new.to_string(), doc);
        }
    }
}

/// `file` with its stem cut so that it has at most about [`MAX_FILE_NAME`] bytes. What is left of the
/// stem is made a safe name again ([`library_file_name`]): the cut can leave a Windows device name.
fn shortened(file: &str) -> String {
    let Some((stem, ext)) = file.rsplit_once('.').filter(|_| file.len() > MAX_FILE_NAME) else { return file.to_string() };
    let end = stem.floor_char_boundary(MAX_FILE_NAME.saturating_sub(ext.len() + 1));
    library_file_name(stem.get(..end).unwrap_or(stem), ext)
}

/// Put the library file at `path` at `new_path`, with `content` in place of its bytes `old` when
/// there is a new content. The two paths can be one file under names that differ in case, or the same
/// path. Otherwise the new file is complete before the old one is removed, and is removed again when
/// the old one can't be. A file at `path` with other bytes than `old` stays ([`CHANGED_OUTSIDE`]).
fn replace(path: &str, new_path: &str, content: Option<&[u8]>, old: &[u8]) -> std::result::Result<(), String> {
    let hash = Sha256::digest(old).into();
    let listed = Some(hash);
    check_changeable(path, listed)?;
    if path == new_path {
        return content.map_or(Ok(()), |bytes| write_over(path, bytes, hash));
    }
    if fileio::same_file(path, new_path) {
        move_file(path, new_path)?;
        return content.map_or(Ok(()), |bytes| write_over(new_path, bytes, hash)).inspect_err(|_| {
            // Best effort: the file keeps its bytes when a write fails, and gets its name back.
            let _ = move_file(new_path, path);
        });
    }
    crate::file_access::unconfined(|| write_new_file(new_path, content.unwrap_or(old))).map_err(|e| e.to_string())?;
    remove(path, listed).inspect_err(|_| {
        // Best effort: the library is still in its old file. A new file that another program changed stays.
        let _ = remove(new_path, Some(Sha256::digest(content.unwrap_or(old)).into()));
    })
}

/// Replace the content of the library file at `path` with `bytes`. The file is checked again right
/// before it is replaced: one that is read-only, is gone or has another hash than `listed` by then
/// stays as it is.
fn write_over(path: &str, bytes: &[u8], listed: [u8; 32]) -> std::result::Result<(), String> {
    let replaceable = |now: &str| {
        #[cfg(test)]
        if let Some(change) = crate::cmd::library::BEFORE_FILE_CHECK.take() {
            change();
        }
        check_changeable(now, None).map_err(EngineError::Other)?;
        if fileio::file_sha256(now) == Some(listed) { Ok(()) } else { Err(EngineError::ChangedOnDisk) }
    };
    crate::file_access::unconfined(|| fileio::write_file_leaving(path, bytes, Some(&replaceable))).map_err(|failed| match failed.error {
        EngineError::ChangedOnDisk => CHANGED_OUTSIDE.to_string(),
        error => error.to_string(),
    })
}

/// Why folder `dir` can't be read. `None` when it can, and when there is no such folder.
#[cfg(not(target_arch = "wasm32"))]
fn unreadable_folder(dir: &str) -> Option<String> {
    if let Err(e) = crate::file_access::unconfined(|| fileio::may_read(dir)) {
        return Some(e.to_string());
    }
    std::fs::read_dir(dir).err().filter(|e| e.kind() != std::io::ErrorKind::NotFound).map(|e| e.to_string())
}

/// An error when the file at `path` may not be changed, is marked read-only or, with `listed`, holds
/// bytes of another hash. The folder is the app's own: no root applies, but the script gate and the
/// write guard do.
#[cfg(not(target_arch = "wasm32"))]
fn check_changeable(path: &str, listed: Option<[u8; 32]>) -> std::result::Result<(), String> {
    crate::file_access::unconfined(|| crate::file_access::check_write_unrecorded(path))?;
    let Ok(file) = std::fs::metadata(path) else { return Ok(()) };
    if file.permissions().readonly() {
        return Err(READ_ONLY.into());
    }
    if listed.is_some() && crate::file_access::unconfined(|| fileio::file_sha256(path)) != listed {
        return Err(CHANGED_OUTSIDE.into());
    }
    Ok(())
}

/// Remove the library file at `path`, with `listed` only while its bytes have that hash. One that is
/// gone already is no error.
#[cfg(not(target_arch = "wasm32"))]
fn remove(path: &str, listed: Option<[u8; 32]>) -> std::result::Result<(), String> {
    check_changeable(path, listed)?;
    crate::file_access::unconfined(|| crate::file_access::check_write_unrecorded(path))?;
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// Give the file at `from` the path `to`, another spelling of it.
#[cfg(not(target_arch = "wasm32"))]
fn move_file(from: &str, to: &str) -> std::result::Result<(), String> {
    crate::file_access::unconfined(|| {
        crate::file_access::check_write_unrecorded(from).and_then(|()| crate::file_access::check_write_unrecorded(to))
    })?;
    std::fs::rename(from, to).map_err(|e| e.to_string())
}

/// The browser has no user library folder.
#[cfg(target_arch = "wasm32")]
fn unreadable_folder(_: &str) -> Option<String> {
    None
}

#[cfg(target_arch = "wasm32")]
fn check_changeable(_: &str, _: Option<[u8; 32]>) -> std::result::Result<(), String> {
    Err(FILE_GONE.into())
}

#[cfg(target_arch = "wasm32")]
fn remove(_: &str, _: Option<[u8; 32]>) -> std::result::Result<(), String> {
    Err(FILE_GONE.into())
}

#[cfg(target_arch = "wasm32")]
fn move_file(_: &str, _: &str) -> std::result::Result<(), String> {
    Err(FILE_GONE.into())
}

/// The bytes of JSON library file `bytes` with the string `name` as the value of its top-level
/// `name`, and every other byte as it was. `None` when it isn't an object. Bytes that are not UTF-8 are
/// read as the library readers read them, as replacement characters, and stay in the file.
pub(crate) fn json_renamed(bytes: &[u8], name: &str) -> Option<Vec<u8>> {
    let text = &*String::from_utf8_lossy(bytes);
    let blank = |c: char| c == '\u{feff}' || c.is_whitespace();
    let open = text.len() - text.trim_start_matches(blank).len();
    text.get(open..)?.strip_prefix('{')?;
    let skip = |at: usize| text.get(at..).map(|rest| at + rest.len() - rest.trim_start().len());
    let name = Value::from(name).to_string();
    let first = open + 1;
    let mut at = skip(first)?;
    let mut value = None;
    while !text.get(at..)?.starts_with('}') {
        let (key, end) = json_value::<String>(text, at)?;
        let start = skip(end)?;
        text.get(start..)?.strip_prefix(':')?;
        let start = skip(start + 1)?;
        let (_, end) = json_value::<serde::de::IgnoredAny>(text, start)?;
        if key == "name" {
            value = Some((start, end));
        }
        at = skip(end)?;
        if text.get(at..)?.starts_with(',') {
            at = skip(at + 1)?;
        }
    }
    let (start, end, put) = match value {
        Some((start, end)) => (start, end, name),
        None if skip(first)? == at => (first, first, format!("\"name\":{name}")),
        None => (first, first, format!("\"name\":{name},")),
    };
    Some([bytes.get(..lossy_offset(bytes, start))?, put.as_bytes(), bytes.get(lossy_offset(bytes, end)..)?].concat())
}

/// Where byte `at` of the text that [`String::from_utf8_lossy`] reads from `bytes` is in `bytes`.
/// `at` is not inside a replacement character.
fn lossy_offset(bytes: &[u8], at: usize) -> usize {
    let (mut text, mut raw) = (0, 0);
    for chunk in bytes.utf8_chunks() {
        let valid = chunk.valid().len();
        if at <= text + valid {
            return raw + at - text;
        }
        text += valid + char::REPLACEMENT_CHARACTER.len_utf8();
        raw += valid + chunk.invalid().len();
    }
    raw
}

/// The JSON value of `text` at byte `at`, and where it ends.
fn json_value<T: serde::de::DeserializeOwned>(text: &str, at: usize) -> Option<(T, usize)> {
    let mut values = serde_json::Deserializer::from_str(text.get(at..)?).into_iter::<T>();
    let value = values.next()?.ok()?;
    Some((value, at + values.byte_offset()))
}

/// The bytes of palette file `bytes` (`.gpl`) with `name` as the title on the `Name:` line that names
/// it, and every other byte as it was. A file without such a line gets one after its first line.
pub(super) fn gpl_renamed(bytes: &[u8], name: &str) -> Vec<u8> {
    const KEY: &str = "Name:";
    let mut at = 0;
    let mut header_end = None;
    // Where the title is, and what goes before the new one.
    let mut title: Option<(usize, usize, &str)> = None;
    for line in bytes.split_inclusive(|b| *b == b'\n') {
        let end = at + line.len();
        let text = String::from_utf8_lossy(line);
        let text = text.trim();
        if header_end.is_none() {
            header_end = (!text.trim_start_matches('\u{feff}').trim_start().is_empty()).then_some(end);
        } else if text.starts_with(KEY)
            && let Some(key) = line.windows(KEY.len()).position(|part| part == KEY.as_bytes())
        {
            let start = at + key + KEY.len();
            let value = String::from_utf8_lossy(bytes.get(start..end).unwrap_or_default());
            if !value.trim().is_empty() {
                let before = value.len() - value.trim_start().len();
                let after = value.len() - value.trim_end().len();
                title = Some((start + before, end - after, ""));
            } else if title.is_none() {
                let blank = value.trim_end_matches('\n').trim_end_matches('\r').len();
                title = Some((start + blank, start + blank, if blank == 0 { " " } else { "" }));
            }
        }
        at = end;
    }
    if let Some((start, end, space)) = title {
        return [bytes.get(..start).unwrap_or_default(), space.as_bytes(), name.as_bytes(), bytes.get(end..).unwrap_or_default()].concat();
    }
    let (header, rest) = bytes.split_at(header_end.unwrap_or(at).min(bytes.len()));
    let line_end: &[u8] = if header.ends_with(b"\r\n") { b"\r\n" } else { b"\n" };
    let joined: &[u8] = if header.is_empty() || header.ends_with(b"\n") { b"" } else { b"\n" };
    [header, joined, KEY.as_bytes(), b" ", name.as_bytes(), line_end, rest].concat()
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::{CHANGED_OUTSIDE, Digest, Sha256, library_file_name, remove, replace, shortened};
    use crate::cmd::library::BEFORE_FILE_CHECK;

    #[test]
    fn a_name_cut_to_a_device_name_is_made_safe() {
        let name = format!("CON{}X", " ".repeat(238));
        assert_eq!(shortened(&library_file_name(&name, "gpl")), "CON-.gpl");
        assert_eq!(shortened("Inks.gpl"), "Inks.gpl");
    }

    /// A file that another program wrote after it was read is neither removed nor moved, and the new
    /// file of a rename goes again.
    #[test]
    fn a_file_with_other_bytes_than_those_read_stays() {
        let dir = vectorcraft_testkit::temp_dir("user-library-changed");
        let [old, new] = ["Old.gpl", "New.gpl"].map(|file| dir.join(file).to_string_lossy().into_owned());
        std::fs::write(&old, "saved by another program").unwrap();

        let listed = Some(Sha256::digest("read before").into());
        assert_eq!(remove(&old, listed), Err(CHANGED_OUTSIDE.to_string()));
        for to in [&new, &old] {
            assert_eq!(replace(&old, to, Some(b"renamed"), b"read before"), Err(CHANGED_OUTSIDE.to_string()));
        }
        assert_eq!(std::fs::read(&old).unwrap(), b"saved by another program");
        assert!(!std::path::Path::new(&new).exists());

        replace(&old, &new, None, b"saved by another program").unwrap();
        assert_eq!(std::fs::read(&new).unwrap(), b"saved by another program");
        assert!(!std::path::Path::new(&old).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Another program saves or deletes the file while the new content is written beside it. A file
    /// that it saved keeps its bytes, and one that it deleted does not come back.
    #[test]
    fn a_file_changed_while_its_new_content_is_written_stays() {
        let dir = vectorcraft_testkit::temp_dir("user-library-changed-late");
        let path = dir.join("Inks.gpl");
        let file = path.to_string_lossy().into_owned();
        for saved in [Some("saved by another program"), None] {
            std::fs::write(&path, "read before").unwrap();
            let there = path.clone();
            let change = move || match saved {
                Some(text) => std::fs::write(there, text).unwrap(),
                None => std::fs::remove_file(there).unwrap(),
            };
            BEFORE_FILE_CHECK.set(Some(Box::new(change)));
            assert_eq!(replace(&file, &file, Some(b"renamed"), b"read before"), Err(CHANGED_OUTSIDE.to_string()), "{saved:?}");
            assert_eq!(std::fs::read_to_string(&path).ok().as_deref(), saved);
        }

        std::fs::write(&path, "read before").unwrap();
        replace(&file, &file, Some(b"renamed"), b"read before").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"renamed");
        let _ = std::fs::remove_dir_all(dir);
    }
}
