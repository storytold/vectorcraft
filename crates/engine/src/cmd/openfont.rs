//! Opening the font files a command reads. Each file is opened once: what was opened is checked and
//! read, so a link, a pipe or another file put at the path after the check is not read in its place.

use std::path::Path;

use vectorcraft_text::OpenedFont;

#[cfg(not(target_arch = "wasm32"))]
use super::fontfiles::NOT_A_FILE;

/// Why a font file isn't opened, besides [`super::fontfiles::NOT_A_FILE`].
pub(crate) const UNREADABLE: &str = "the file can't be read as a font";
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const OUTSIDE: &str = "it is outside the allowed read scope";

/// The font file at `path`, open, or why it can't be read. The caller's read scope is asked about
/// `path`, and again about the real path of the open file; a link at `path` itself isn't followed.
/// On a system that doesn't name open files only `path` is asked about.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn open(path: &Path) -> Result<OpenedFont, &'static str> {
    crate::file_access::check_read(&path.to_string_lossy()).map_err(|_| OUTSIDE)?;
    #[cfg(test)]
    tests::run_before_open();
    let file = open_checked(path)?;
    let fork = resource_fork(path, &file)?;
    Ok(OpenedFont { path: path.to_path_buf(), file, fork })
}

/// The web has no files.
#[cfg(target_arch = "wasm32")]
pub(crate) fn open(_: &Path) -> Result<OpenedFont, &'static str> {
    Err(UNREADABLE)
}

/// The plain file at `path`, open, once the caller's read scope allows its real path.
#[cfg(not(target_arch = "wasm32"))]
fn open_checked(path: &Path) -> Result<std::fs::File, &'static str> {
    use crate::file_access::{check_read_real, check_read_unnamed};

    let file = match crate::store::open_plain(path) {
        Ok(file) => file,
        Err(e) if e == crate::store::NOT_PLAIN => open_tagged(path).ok_or(NOT_A_FILE)?,
        Err(_) => return Err(UNREADABLE),
    };
    match vectorcraft_plugins::registry::opened_path(&file) {
        Ok(Some(real)) => check_read_real(&real).map_err(|_| OUTSIDE)?,
        Ok(None) => {}
        Err(_) => check_read_unnamed().map_err(|_| OUTSIDE)?,
    }
    Ok(file)
}

/// The file at `path`, open, when Windows marks it with a reparse point that isn't a link, as it can
/// mark the files a cloud storage program keeps in sync. Its content is read through that mark, and
/// a link followed in its place is refused, as it leads to another real path.
#[cfg(windows)]
fn open_tagged(path: &Path) -> Option<std::fs::File> {
    let regular = |f: &std::fs::File| f.metadata().is_ok_and(|m| m.is_file());
    let real = |f: &std::fs::File| vectorcraft_plugins::registry::opened_path(f).ok().flatten();
    let marked = crate::store::open_no_link(path).ok().filter(regular)?;
    let file = std::fs::File::open(path).ok().filter(regular)?;
    let same = real(&marked).is_some_and(|m| real(&file) == Some(m));
    same.then_some(file)
}

#[cfg(not(any(windows, target_arch = "wasm32")))]
fn open_tagged(_: &Path) -> Option<std::fs::File> {
    None
}

/// The open resource fork of the suitcase font `file`, opened by `path`; `None` for any other file.
/// The fork is checked as [`open_checked`] checks a file, and refused when `path` names another
/// file than `file` once the fork is open.
#[cfg(target_os = "macos")]
fn resource_fork(path: &Path, file: &std::fs::File) -> Result<Option<std::fs::File>, &'static str> {
    use std::os::unix::fs::MetadataExt;
    let fork = path.join("..namedfork/rsrc");
    let opened = file.metadata().map_err(|_| UNREADABLE)?;
    if opened.len() != 0 || !std::fs::symlink_metadata(&fork).is_ok_and(|m| m.len() > 0) {
        return Ok(None);
    }
    let fork = open_checked(&fork)?;
    let same = std::fs::symlink_metadata(path).is_ok_and(|m| (m.dev(), m.ino()) == (opened.dev(), opened.ino()));
    if same { Ok(Some(fork)) } else { Err(UNREADABLE) }
}

#[cfg(not(any(target_os = "macos", target_arch = "wasm32")))]
fn resource_fork(_: &Path, _: &std::fs::File) -> Result<Option<std::fs::File>, &'static str> {
    Ok(None)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::RefCell;

    thread_local! {
        static BEFORE_OPEN: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    }

    /// Runs the step [`before_next_open`] set, once.
    pub(super) fn run_before_open() {
        let step = BEFORE_OPEN.with(|b| b.borrow_mut().take());
        if let Some(step) = step {
            step();
        }
    }

    /// Runs `step` in this thread's next [`super::open`], between the check of the path and the
    /// opening of the file.
    #[cfg(unix)]
    pub(crate) fn before_next_open(step: impl FnOnce() + 'static) {
        BEFORE_OPEN.with(|b| *b.borrow_mut() = Some(Box::new(step)));
    }
}
