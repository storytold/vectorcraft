//! What another window of the app, or another program, changes in the library files. A file holds a whole
//! library, so each change from here first takes over what the file has ([`Libraries::take_changes`]), and a
//! save replaces only the file that was taken over or written here last ([`still_known`]). Windows that save at
//! the same moment do so one after the other ([`take_turn`]). Changes of different items all stay. An item that
//! was changed in both places keeps what the file has, and the command that would change it here is an error.

use std::cell::OnceCell;
use std::collections::HashMap;

use sha2::{Digest as _, Sha256};

use super::super::{EngineError, Result, Session, bad, fileio};
use super::{
    EditedItem, ItemKind, ItemRef, Libraries, Library, LibraryColor, LibraryGradient, LibraryPattern, LibraryStyle, LibraryTheme, ParsedLibrary,
    end_edits, library_bytes, open_to_edit, parse_library, parse_library_typed,
};
use crate::store::LockedFile;

/// What became of the documents of [`Changes::edited`], and what to do about it.
pub(super) const EDITED_THERE: &str = "items open for editing were changed or deleted in the library's file, which was read again: save their documents to files of their own to keep them";

/// The SHA-256 of a library's file.
pub(super) type FileHash = [u8; 32];

/// What changed in a library's file ([`read_changes`]).
pub(super) struct Changes {
    /// The library as it was here.
    pub(super) was: Library,
    /// The items with other art there, or gone from it, that documents were open to edit.
    pub(super) edited: Vec<EditedItem>,
}

impl Libraries {
    /// The library in the file of library `id`, and the file's hash; neither when the file is gone. A file that is
    /// there but can't be read is an error, since a save would write over what it has. What a save from here
    /// left of a file it could not write whole is no error: it has a hash and no library.
    pub(super) fn file_of(&self, id: &str) -> Result<(Option<Library>, Option<FileHash>)> {
        let Some(path) = self.path(id) else { return Ok((None, None)) };
        let bytes = library_bytes(&path);
        let hash: Option<FileHash> = bytes.as_ref().map(|bytes| Sha256::digest(bytes).into());
        let lib = bytes.and_then(|bytes| parse_library(&path, &bytes));
        let known = hash.is_some() && self.known.get(id) == hash.as_ref();
        if lib.is_none() && !known && !self.file_gone(id) {
            return Err(EngineError::Other(format!("{path}: the library's file can't be read, and a change would write over it")));
        }
        Ok((lib, hash))
    }

    /// Whether the file of library `id` is there, is read now, and holds something that is not a library: the one case
    /// where a deletion may go ahead after a read that failed. A file that can't be read, or that can't be parsed here
    /// for want of memory (the bytes are too large to read, or the library they hold too large to build), may hold a
    /// library that is still valid, so it is not one of those.
    pub(super) fn readable_non_library(&self, id: &str) -> bool {
        self.path(id)
            .is_some_and(|path| library_bytes(&path).is_some_and(|bytes| matches!(parse_library_typed(&path, &bytes), ParsedLibrary::Invalid)))
    }

    /// Library `id` is what its file has from now on, when the file is not the one that was taken over or written
    /// here last → the library as it was here, with the linked files that its graphics have there
    /// ([`Self::take_links`]). `None` when it was the same. A file that is gone is left to the next save, which
    /// makes it again.
    pub(super) fn take_changes(&mut self, id: &str) -> Result<Option<Library>> {
        let (file, hash) = self.file_of(id)?;
        let known = match hash {
            Some(hash) => self.known.insert(id.to_string(), hash),
            None => self.known.remove(id),
        };
        // The library here can differ from what its own file is read as, since that is made safe (`Library::sanitize`).
        let Some(file) = self.take_links(id, file).filter(|_| known != hash) else { return Ok(None) };
        let Some((_, here)) = self.libs.iter_mut().find(|(i, here)| i == id && *here != file) else { return Ok(None) };
        let was = std::mem::replace(here, file);
        self.changed();
        Ok(Some(was))
    }

    /// This window's turn ([`take_turn`]) to delete library `id` or write its linked files, even if its file is gone.
    pub(super) fn turn(&self, id: &str) -> Result<Option<LockedFile>> {
        self.path(id).map_or(Ok(None), |path| take_turn(&path))
    }
}

/// This window's turn to replace or delete the library file at `path`: a lock on `libraries.lock` in the folder of
/// that file, until the result is dropped. Where `path` is a link, that is the folder of the file it leads to. The
/// other windows wait for the turn to end, and a wait of a second is an error. A lock that can't be taken (the
/// folder is missing, a lock file can't be opened or made, or the volume has no locks) is an error: without the
/// turn, another window's save could be overwritten by this one, or the other way round, or a file that another
/// window makes meanwhile could be deleted. Nothing is changed then. A save makes its folder before it takes the
/// turn, so a folder that is missing here has been removed since.
#[cfg(not(target_arch = "wasm32"))]
fn take_turn(path: &str) -> Result<Option<LockedFile>> {
    let path = crate::file_access::unconfined(|| std::fs::canonicalize(path)).unwrap_or_else(|_| path.into());
    if !path.parent().is_some_and(std::path::Path::is_dir) {
        return Err(EngineError::Other(
            "the library's folder is missing, so this window can't take its turn to change the library and nothing was changed: make the folder again, then try again".into(),
        ));
    }
    crate::script::files::lock_store(&path.with_file_name("libraries")).map(Some).map_err(|e| EngineError::Other(no_turn(&e)))
}

/// Why [`take_turn`] got no turn and what to do about it, from the error `e` of the lock.
#[cfg(not(target_arch = "wasm32"))]
fn no_turn(e: &std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::TimedOut {
        return "another window is saving a library in the same folder: try again".into();
    }
    // The system has run out of locks, or a network volume has no lock service.
    #[cfg(unix)]
    if rustix::io::Errno::from_io_error(e) == Some(rustix::io::Errno::NOLCK) {
        return format!(
            "no file lock is available for the library's folder ({e}), so this window can't take its turn to change the library and nothing was changed: try again, and if the error stays, move the libraries to a volume with file locks"
        );
    }
    if has_no_locks(e) {
        return format!(
            "the volume of the library's folder has no file locks ({e}), so this window can't take its turn to change the library and nothing was changed: move the libraries to a volume with file locks, then try again"
        );
    }
    format!(
        "the library's folder can't be locked ({e}), so this window can't take its turn to change the library and nothing was changed: make the folder and its libraries.lock file writable, or close the program that holds them, and try again"
    )
}

/// Whether `e`, the error of a lock, says that the volume has no file locks. The system's own code is looked at too,
/// since [`std::io::ErrorKind`] has no kind for all of them.
#[cfg(not(target_arch = "wasm32"))]
fn has_no_locks(e: &std::io::Error) -> bool {
    #[cfg(unix)]
    let code = {
        use rustix::io::Errno;
        Errno::from_io_error(e).is_some_and(|code| [Errno::NOTSUP, Errno::OPNOTSUPP].contains(&code))
    };
    // ERROR_INVALID_FUNCTION and ERROR_NOT_SUPPORTED.
    #[cfg(not(unix))]
    let code = matches!(e.raw_os_error(), Some(1 | 50));
    code || e.kind() == std::io::ErrorKind::Unsupported
}

/// The web app has no library files, so there is no folder to lock.
#[cfg(target_arch = "wasm32")]
fn take_turn(_: &str) -> Result<Option<LockedFile>> {
    Ok(None)
}

/// An error unless the library file at `path` is the `known` one, or there is none when none is known: a save would
/// lose what another window or program put in it. The writer asks right before it replaces the file, and can ask more
/// than once. This window's `turn` ([`take_turn`]) begins the first time and lasts until the save drops it.
pub(super) fn still_known(path: &str, known: Option<FileHash>, turn: &OnceCell<Option<LockedFile>>) -> Result<()> {
    #[cfg(test)]
    if let Some(change) = super::BEFORE_FILE_CHECK.take() {
        change();
    }
    if turn.get().is_none() {
        // Empty until now, so it takes the value.
        let _ = turn.set(take_turn(path)?);
    }
    let still = match known {
        Some(known) => fileio::file_sha256(path) == Some(known),
        None => crate::file_access::unconfined(|| matches!(std::path::Path::new(path).try_exists(), Ok(false))),
    };
    if still { Ok(()) } else { Err(EngineError::Other("the library's file was changed outside this window while it was saved: try again".into())) }
}

/// The hash of the file at `path` after a save from here could not write it whole: the next save replaces it,
/// though it can't be read. `None` when it can be: another program has put a library there by then.
pub(super) fn damaged_hash(path: &str) -> Option<FileHash> {
    let bytes = library_bytes(path)?;
    matches!(parse_library_typed(path, &bytes), ParsedLibrary::Invalid).then(|| Sha256::digest(&bytes).into())
}

/// Takes over what changed in the file of library `id` ([`Libraries::take_changes`]); `None` when nothing did.
/// Documents opened to edit an item that has other art there, or is gone, save to it no more, since they would
/// put the old art back.
pub(super) fn read_changes(s: &mut Session, id: &str) -> Result<Option<Changes>> {
    let Some(was) = s.libraries.take_changes(id)? else { return Ok(None) };
    let libraries = &s.libraries;
    // A graphic that only has another name keeps its document: it has that name here too.
    let differs = |at: &&EditedItem| at.library == id && was.stored(&at.item).map(|(_, art)| art) != libraries.stored(at).map(|(_, art)| art);
    let differ: Vec<EditedItem> = libraries.edits.values().flatten().filter(differs).cloned().collect();
    let (edited, closed): (Vec<_>, Vec<_>) = differ.into_iter().partition(|item| open_to_edit(s, item));
    for item in edited.iter().chain(&closed) {
        end_edits(s, id, Some(&item.item));
    }
    Ok(Some(Changes { was, edited }))
}

/// [`read_changes`] before a command changes library `id` → the library as it was here, when its file has changed.
/// An error when an item open for editing was changed or deleted there; the next try starts from what the file has.
pub(super) fn read_to_change(s: &mut Session, id: &str) -> Result<Option<Library>> {
    match read_changes(s, id)? {
        Some(changes) if !changes.edited.is_empty() => Err(EngineError::Other(format!("{EDITED_THERE}, and try again"))),
        changes => Ok(changes.map(|changes| changes.was)),
    }
}

/// [`read_changes`] before the document open to edit item `at` is saved to it. An error when that item has another
/// name or other art in the file, or is gone from it: the document is one without an item from then on. What
/// happened to the documents of other items goes into `warnings`.
pub(super) fn read_to_save(s: &mut Session, at: &EditedItem, warnings: &mut Vec<String>, cmd: &str) -> Result<()> {
    let unread = |e: EngineError| EngineError::Other(format!("{e}: save the document to a file of its own to keep your changes"));
    let Some(Changes { was, edited }) = read_changes(s, &at.library).map_err(unread)? else { return Ok(()) };
    let others = edited.iter().any(|item| item != at);
    if was.stored(&at.item) == s.libraries.stored(at) {
        warnings.extend(others.then(|| EDITED_THERE.to_string()));
        return Ok(());
    }
    end_edits(s, &at.library, Some(&at.item));
    Err(if others {
        bad(
            cmd,
            "the item was changed or deleted in the library's file: save the document to a file of its own to keep it. Other items open for editing were changed or deleted there too",
        )
    } else {
        bad(cmd, "the item was changed or deleted in the library's file: save the document to a file of its own to keep it")
    })
}

/// The items `wanted` names, after [`read_to_change`], and whether the library was read again for them. Each is
/// looked up in the library as it was shown, since a graphic added in another window can have the id or the name of
/// one that was deleted or renamed there, and then in the file, which may have one that was not shown. An item
/// that was changed or deleted in the file is an error.
pub(super) fn items_to_change(s: &mut Session, id: &str, wanted: &[(ItemKind, &str)], cmd: &str) -> Result<(Vec<ItemRef>, bool)> {
    let was = read_to_change(s, id)?;
    let lib = s.libraries.get(id).ok_or_else(|| bad(cmd, format!("no library `{id}`")))?;
    let Some(was) = was else { return Ok((Library::item_refs(&[lib], wanted, cmd)?, false)) };
    let refs = Library::item_refs(&[&was, lib], wanted, cmd).map_err(after_reading)?;
    let (before, now) = (was.contents(), lib.contents());
    let stays = |r: &ItemRef| {
        let key = (r.kind, r.item.as_str());
        now.get(&key).is_some_and(|now| before.get(&key).is_none_or(|before| before == now))
    };
    if let Some(other) = refs.iter().find(|r| !stays(r)) {
        let shown = was.items().find(|(kind, key, _)| *kind == other.kind && *key == other.item);
        let name = shown.map_or(other.item.as_str(), |(_, _, name)| name);
        return Err(after_reading(EngineError::Other(format!(
            "`{name}` was changed or deleted there. Look at what the library has now, then try again"
        ))));
    }
    Ok((refs, true))
}

/// Change library `id` with `f` and save it ([`Libraries::change`]), as its file has it now ([`read_to_change`]).
pub(super) fn change<T>(s: &mut Session, id: &str, f: impl FnOnce(&mut Library) -> Result<T>) -> Result<T> {
    let read = read_to_change(s, id)?.is_some();
    change_read(s, id, read, f)
}

/// [`change`], with the items `wanted` names for `f` ([`items_to_change`]).
pub(super) fn change_items<T>(
    s: &mut Session,
    id: &str,
    wanted: &[(ItemKind, &str)],
    cmd: &str,
    f: impl FnOnce(&mut Library, Vec<ItemRef>) -> Result<T>,
) -> Result<T> {
    let (refs, read) = items_to_change(s, id, wanted, cmd)?;
    change_read(s, id, read, |lib| f(lib, refs))
}

/// [`Libraries::change`], with an error that says so when the library was `read` again for it.
pub(super) fn change_read<T>(s: &mut Session, id: &str, read: bool, f: impl FnOnce(&mut Library) -> Result<T>) -> Result<T> {
    s.libraries.change(id, f).map_err(|e| if read { after_reading(e) } else { e })
}

/// `e`, the error of a command whose library was read again: what the command names may have been there before.
fn after_reading(e: EngineError) -> EngineError {
    match e {
        EngineError::Cancelled => e,
        e => EngineError::Other(format!("the library was changed outside this window and has been read again: {e}")),
    }
}

/// What an item holds, to compare it with the same one in another state of its library.
#[derive(PartialEq)]
enum Contents<'a> {
    Color(&'a LibraryColor),
    Theme(&'a LibraryTheme),
    Gradient(&'a LibraryGradient),
    Pattern(&'a LibraryPattern),
    Style(&'a LibraryStyle),
    /// A graphic's or text item's name and art. Its size and thumbnail come from the art.
    Art(&'a str, &'a str),
}

impl Library {
    /// What every item holds, by its kind and key.
    fn contents(&self) -> HashMap<(ItemKind, &str), Contents<'_>> {
        fn styles(kind: ItemKind, list: &[LibraryStyle]) -> impl Iterator<Item = ((ItemKind, &str), Contents<'_>)> {
            list.iter().map(move |t| ((kind, t.def.name.as_str()), Contents::Style(t)))
        }
        self.colors
            .iter()
            .map(|c| ((ItemKind::Color, c.name.as_str()), Contents::Color(c)))
            .chain(self.color_themes.iter().map(|t| ((ItemKind::ColorTheme, t.name.as_str()), Contents::Theme(t))))
            .chain(self.gradients.iter().map(|g| ((ItemKind::Gradient, g.name.as_str()), Contents::Gradient(g))))
            .chain(self.patterns.iter().map(|p| ((ItemKind::Pattern, p.name.as_str()), Contents::Pattern(p))))
            .chain(styles(ItemKind::CharStyle, &self.char_styles))
            .chain(styles(ItemKind::ParaStyle, &self.para_styles))
            .chain(self.texts.iter().map(|t| ((ItemKind::Text, t.name.as_str()), Contents::Art(&t.name, &t.data))))
            .chain(self.graphics.iter().map(|g| ((ItemKind::Graphic, g.id.as_str()), Contents::Art(&g.name, &g.data))))
            .collect()
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    /// A library that another program puts back right after a save from here damaged its file is not taken for what
    /// that save left.
    #[test]
    fn a_library_put_back_after_a_damaged_save_is_not_known() {
        let dir = vectorcraft_testkit::TempDir::new("library-damaged-hash");
        let path = dir.join("Brand.vclibrary").to_string_lossy().into_owned();
        for (text, damaged) in [(r#"{"name": "Bra"#, true), (r#"{"name": "Brand"}"#, false)] {
            std::fs::write(&path, text).unwrap();
            let hash: FileHash = Sha256::digest(text).into();
            assert_eq!(damaged_hash(&path), damaged.then_some(hash), "{text}");
        }
    }

    /// The error of a volume without file locks asks to move the libraries, and the error of a lock file that can't be
    /// opened asks to make it writable. Without a free lock, the error asks to try again first. A lock that another
    /// window holds is none of these.
    #[test]
    fn a_volume_without_file_locks_has_a_message_of_its_own() {
        use std::io::{Error, ErrorKind};
        #[cfg(unix)]
        let codes = [rustix::io::Errno::NOTSUP, rustix::io::Errno::OPNOTSUPP].map(Error::from);
        #[cfg(not(unix))]
        let codes = [1, 50].map(Error::from_raw_os_error);
        let (to_move, to_open) = ("move the libraries to a volume with file locks", "libraries.lock file writable");
        for e in codes.into_iter().chain([ErrorKind::Unsupported.into()]) {
            let why = no_turn(&e);
            assert!(why.contains(to_move) && !why.contains(to_open), "{e:?}: {why}");
        }
        #[cfg(unix)]
        {
            let none_left = no_turn(&rustix::io::Errno::NOLCK.into());
            assert!(none_left.contains("try again, and if the error stays") && !none_left.contains(to_open), "{none_left}");
        }
        let denied = no_turn(&ErrorKind::PermissionDenied.into());
        assert!(denied.contains(to_open) && !denied.contains(to_move), "{denied}");
        let held = no_turn(&ErrorKind::TimedOut.into());
        assert!(held.contains("another window is saving") && !held.contains(to_open) && !held.contains(to_move), "{held}");
    }
}
