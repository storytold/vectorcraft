//! The files a person picks for one run of a plug-in ([`vectorcraft_plugins::picked`]).
//!
//! The app opens each file as it is picked ([`Session::open_plugin_file`]), and hands the open files
//! to the run a person's OK starts ([`Session::hand_plugin_files`]). No command and no parameter
//! names a file for a plug-in: a run nobody picked files for is given none.
//!
//! A file is refused when it is a link or no plain file, when it is VectorCraft's own (its settings
//! folder, its plug-ins, its recovery copies), when it is outside the read roots in force, and when
//! the host can't tell which file it opened.

use std::path::Path;
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
use std::sync::Arc;

use vectorcraft_plugins::Plugin;
use vectorcraft_plugins::picked::{PickedFile, PickedFiles};

use crate::Session;

/// Why a picked file isn't given to a plug-in.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PickError {
    #[error("only a plain file can be chosen, not a folder, a link or a device")]
    NotPlain,
    #[error("it is one of VectorCraft's own files, which plug-ins can't read")]
    OwnData,
    /// The host can't tell which file it opened, or what is in its own folders.
    #[error("it can't be checked: {0}")]
    Unverified(String),
    /// It is outside the read roots in force ([`crate::file_access`]).
    #[error("{0}")]
    Access(String),
    #[error("{0}")]
    Io(String),
    /// Plug-ins read no files here (the web build).
    #[error("plug-ins can't read files here")]
    Unsupported,
}

/// The files picked for the next run of `command` ([`Session::hand_plugin_files`]).
pub(crate) struct Handed {
    command: String,
    files: Arc<PickedFiles>,
}

impl Session {
    /// Hands `files` to the next run of `command` (`plugin.run`, or a plug-in command's id) by the
    /// plug-in they were picked for, which spends them whatever it does. Call it only when a person
    /// confirmed that run, just before it, and [`Session::clear_plugin_files`] after it.
    pub fn hand_plugin_files(&mut self, command: &str, files: Arc<PickedFiles>) {
        self.plugin_files = Some(Handed { command: command.to_string(), files });
    }

    /// Drops files that no run has spent.
    pub fn clear_plugin_files(&mut self) {
        self.plugin_files = None;
    }

    /// The files handed over for a run of `plugin` by `command`.
    pub(crate) fn handed_plugin_files(&self, plugin: &Plugin, command: &str) -> Option<Arc<PickedFiles>> {
        let handed = self.plugin_files.as_ref()?;
        (handed.command == command && handed.files.serial() == plugin.serial()).then(|| Arc::clone(&handed.files))
    }

    /// Keeps plug-ins from reading what is in `dir`, a folder of the app's own data such as its
    /// settings folder ([`PickError::OwnData`]). The folders the session keeps plug-ins and recovery
    /// copies in are kept from them without this.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn keep_from_plugins(&mut self, dir: PathBuf) {
        if !self.own_dirs.contains(&dir) {
            self.own_dirs.push(dir);
        }
    }

    /// Opens the file at `path`, which a person picked for a plug-in, for reading.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn open_plugin_file(&self, path: &Path) -> Result<PickedFile, PickError> {
        own::open(self, path)
    }

    /// Plug-ins read no files on the web.
    #[cfg(target_arch = "wasm32")]
    pub fn open_plugin_file(&self, _: &Path) -> Result<PickedFile, PickError> {
        Err(PickError::Unsupported)
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod own {
    use std::fs::{File, Metadata};
    use std::io::ErrorKind;
    use std::path::{Path, PathBuf};

    use vectorcraft_plugins::picked::PickedFile;
    use vectorcraft_plugins::registry;

    use super::PickError;
    use crate::Session;
    use crate::cmd::recovery;
    use crate::store::{is_plain, open_no_link};

    /// Most files and folders read in the app's own folders to look for another name of a file.
    const MAX_ENTRIES: usize = 20_000;

    #[cfg(test)]
    thread_local! {
        /// Tests: runs once in the next open on this thread, between the check of the path and the open.
        pub(super) static BEFORE_OPEN: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    }

    /// [`Session::open_plugin_file`]: everything is checked on the open file, so a file put in its
    /// place meanwhile is the one that is checked.
    pub(super) fn open(s: &Session, path: &Path) -> Result<PickedFile, PickError> {
        let plain = |m: Metadata| if is_plain(&m) { Ok(()) } else { Err(PickError::NotPlain) };
        plain(std::fs::symlink_metadata(path).map_err(io)?)?;
        #[cfg(test)]
        if let Some(hook) = BEFORE_OPEN.with(|h| h.borrow_mut().take()) {
            hook();
        }
        let file = open_no_link(path).map_err(|e| match std::fs::symlink_metadata(path) {
            Ok(m) if !is_plain(&m) => PickError::NotPlain,
            _ => io(e),
        })?;
        plain(file.metadata().map_err(io)?)?;
        let real = real_path(&file, path)?;
        #[cfg(any(unix, windows))]
        crate::file_access::check_read_real(&real).map_err(PickError::Access)?;
        refuse_own(&own_folders(s)?, &file, &real, MAX_ENTRIES)?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        PickedFile::new(&name, file).map_err(io)
    }

    fn io(e: std::io::Error) -> PickError {
        PickError::Io(e.to_string())
    }

    fn unverified(e: impl std::fmt::Display) -> PickError {
        PickError::Unverified(e.to_string())
    }

    /// The real path of `file`, opened as `path`, as [`registry::opened_path`] gives it. It must still
    /// name that very file.
    fn real_path(file: &File, path: &Path) -> Result<PathBuf, PickError> {
        let real = registry::opened_path(file, path).map_err(unverified)?;
        if recovery::FolderStore::still_named(file, &real) { Ok(real) } else { Err(unverified("the file was moved or replaced")) }
    }

    /// The folders of the app's own data: the ones [`Session::keep_from_plugins`] named, the plug-in
    /// store and the recovery copies.
    fn own_folders(s: &Session) -> Result<Vec<PathBuf>, PickError> {
        let mut dirs = s.own_dirs.clone();
        dirs.extend(s.plugin_dir.clone());
        dirs.extend(recovery::own_folders(s).map_err(PickError::Unverified)?);
        Ok(dirs)
    }

    /// Refuses `file`, whose real path is `real`, when it is in one of the folders `own`, under that
    /// name or another one. The folders are compared by what they are and not by name, so neither a
    /// link nor the case of a name hides one. A file with several names may have another one in them:
    /// they are searched for it, and past `max` entries it is refused.
    pub(super) fn refuse_own(own: &[PathBuf], file: &File, real: &Path, max: usize) -> Result<(), PickError> {
        let mut folders = Vec::with_capacity(own.len());
        for dir in own {
            match identity(dir) {
                Ok(id) => folders.push((dir, id)),
                // Not made yet, so nothing is in it.
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(unverified(format!("{}: {e}", dir.display()))),
            }
        }
        for parent in real.ancestors().skip(1) {
            // A folder that can't be looked at is none of `folders`, which all could be.
            if identity(parent).is_ok_and(|id| folders.iter().any(|(_, own)| *own == id)) {
                return Err(PickError::OwnData);
            }
        }
        if names(file).map_err(unverified)? < 2 {
            return Ok(());
        }
        let (wanted, mut left) = (identity_of(file).map_err(unverified)?, max);
        let mut folders: Vec<PathBuf> = folders.into_iter().map(|(dir, _)| dir.clone()).collect();
        while let Some(dir) = folders.pop() {
            for entry in std::fs::read_dir(&dir).map_err(unverified)? {
                left = left.checked_sub(1).ok_or_else(|| unverified("it has other names, and VectorCraft's folders hold too much to search"))?;
                let entry = entry.map_err(unverified)?;
                let kind = entry.file_type().map_err(unverified)?;
                if kind.is_dir() {
                    folders.push(entry.path());
                } else if kind.is_file() {
                    match identity(&entry.path()) {
                        Ok(id) if id == wanted => return Err(PickError::OwnData),
                        Ok(_) => {}
                        // Removed since it was listed.
                        Err(e) if e.kind() == ErrorKind::NotFound => {}
                        Err(e) => return Err(unverified(e)),
                    }
                }
            }
        }
        Ok(())
    }

    /// Which file or folder it is: its device and inode.
    #[cfg(unix)]
    type Identity = (u64, u64);

    #[cfg(unix)]
    fn of(m: &Metadata) -> Identity {
        use std::os::unix::fs::MetadataExt as _;
        (m.dev(), m.ino())
    }

    #[cfg(unix)]
    fn identity(path: &Path) -> std::io::Result<Identity> {
        std::fs::metadata(path).map(|m| of(&m))
    }

    #[cfg(unix)]
    fn identity_of(file: &File) -> std::io::Result<Identity> {
        file.metadata().map(|m| of(&m))
    }

    /// How many names the file has.
    #[cfg(unix)]
    fn names(file: &File) -> std::io::Result<u64> {
        use std::os::unix::fs::MetadataExt as _;
        file.metadata().map(|m| m.nlink())
    }

    /// Which file or folder it is: its volume serial number and file index.
    #[cfg(windows)]
    type Identity = same_file::Handle;

    #[cfg(windows)]
    fn identity(path: &Path) -> std::io::Result<Identity> {
        same_file::Handle::from_path(path)
    }

    #[cfg(windows)]
    fn identity_of(file: &File) -> std::io::Result<Identity> {
        file.try_clone().and_then(same_file::Handle::from_file)
    }

    #[cfg(windows)]
    fn names(file: &File) -> std::io::Result<u64> {
        winapi_util::file::information(file).map(|i| i.number_of_links())
    }

    #[cfg(not(any(unix, windows)))]
    type Identity = ();

    #[cfg(not(any(unix, windows)))]
    fn identity(_: &Path) -> std::io::Result<Identity> {
        Err(ErrorKind::Unsupported.into())
    }

    #[cfg(not(any(unix, windows)))]
    fn identity_of(_: &File) -> std::io::Result<Identity> {
        Err(ErrorKind::Unsupported.into())
    }

    #[cfg(not(any(unix, windows)))]
    fn names(_: &File) -> std::io::Result<u64> {
        Err(ErrorKind::Unsupported.into())
    }
}

#[cfg(test)]
#[cfg(any(unix, windows))]
mod tests {
    use std::fs::File;
    use std::path::PathBuf;

    use super::*;

    include!("../tests/support/cmd/plugin_files/tests.rs");
    // Only the test with a symbolic link asks for a refusal here.
    #[cfg(unix)]
    include!("../tests/support/cmd/plugin_files/tests_refused.rs");

    /// A link is refused, also one put in the file's place once its path was checked.
    #[cfg(unix)]
    #[test]
    fn links_are_refused_before_and_after_the_check() {
        let dir = Dir::new("links");
        let (art, link) = (dir.file("art.bin"), dir.0.join("link.bin"));
        std::os::unix::fs::symlink(&art, &link).unwrap();
        let s = Session::new();
        assert_eq!(refused(&s, &link), Some(PickError::NotPlain));
        let (swapped, target) = (dir.file("swapped.bin"), art);
        let at = swapped.clone();
        own::BEFORE_OPEN.with(|h| {
            *h.borrow_mut() = Some(Box::new(move || {
                std::fs::remove_file(&at).unwrap();
                std::os::unix::fs::symlink(&target, &at).unwrap();
            }));
        });
        assert_eq!(refused(&s, &swapped), Some(PickError::NotPlain));
    }

    /// A file with several names is refused when the search for one in the app's folders can't end.
    #[test]
    fn a_search_that_is_too_long_refuses_the_file() {
        let dir = Dir::new("search");
        let (own, art) = (dir.file("settings/a").parent().unwrap().to_path_buf(), dir.file("art.bin"));
        dir.file("settings/b");
        let real = std::fs::canonicalize(&art).unwrap();
        let ask = |max| own::refuse_own(std::slice::from_ref(&own), &File::open(&art).unwrap(), &real, max);
        assert_eq!(ask(0), Ok(()), "a file with one name needs no search");
        std::fs::hard_link(&art, dir.0.join("art 2.bin")).unwrap();
        assert!(matches!(ask(1), Err(PickError::Unverified(_))));
        assert_eq!(ask(2), Ok(()));
    }
}
