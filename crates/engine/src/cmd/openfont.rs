//! Opening the font files that come with a document. Each file is opened once: what was opened is
//! checked and read, so a link, a pipe or another file put at the path after the check is not read
//! in its place.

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
    let (file, real) = open_checked(path)?;
    Ok(match resource_fork(path, &file)? {
        // The fork is opened by its path, so its own real path is the one the fonts are read from.
        Some((fork, real)) => OpenedFont { path: path.to_path_buf(), real, file, fork: Some(fork) },
        None => OpenedFont { path: path.to_path_buf(), real, file, fork: None },
    })
}

/// The web has no files.
#[cfg(target_arch = "wasm32")]
pub(crate) fn open(_: &Path) -> Result<OpenedFont, &'static str> {
    Err(UNREADABLE)
}

/// An open file and its real path, when the system names it.
#[cfg(not(target_arch = "wasm32"))]
type Checked = (std::fs::File, Option<std::path::PathBuf>);

/// The plain file at `path`, open, with its real path when the system names it; both are allowed by
/// the caller's read scope.
#[cfg(not(target_arch = "wasm32"))]
fn open_checked(path: &Path) -> Result<Checked, &'static str> {
    use crate::file_access::{check_read_real, check_read_unnamed};

    let file = crate::store::open_plain(path).map_err(|e| if e == crate::store::NOT_PLAIN { NOT_A_FILE } else { UNREADABLE })?;
    let real = match vectorcraft_plugins::registry::opened_path(&file) {
        Ok(Some(real)) => {
            check_read_real(&real).map_err(|_| OUTSIDE)?;
            Some(real)
        }
        Ok(None) => None,
        Err(_) => {
            check_read_unnamed().map_err(|_| OUTSIDE)?;
            None
        }
    };
    Ok((file, real))
}

/// The open resource fork of the suitcase font `file`, opened by `path`; `None` for any other file.
/// The fork is checked as [`open_checked`] checks a file.
#[cfg(target_os = "macos")]
fn resource_fork(path: &Path, file: &std::fs::File) -> Result<Option<Checked>, &'static str> {
    let fork = path.join("..namedfork/rsrc");
    let is_suitcase = file.metadata().is_ok_and(|m| m.len() == 0) && std::fs::symlink_metadata(&fork).is_ok_and(|m| m.len() > 0);
    if is_suitcase { open_checked(&fork).map(Some) } else { Ok(None) }
}

#[cfg(not(any(target_os = "macos", target_arch = "wasm32")))]
fn resource_fork(_: &Path, _: &std::fs::File) -> Result<Option<Checked>, &'static str> {
    Ok(None)
}

/// Whether the caller may be given the bytes read earlier from the file opened by `path`, whose
/// real path was `real` ([`OpenedFont::real`]). What is at `path` now doesn't matter when the real
/// path is known.
pub(crate) fn may_give(path: &Path, real: Option<&Path>) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Some(real) = real {
            return crate::file_access::check_read_real(real).is_ok();
        }
        // Without a real path here, the system failed to name the file.
        let names_files = cfg!(any(target_os = "linux", target_os = "android", target_vendor = "apple", windows));
        if names_files && crate::file_access::check_read_unnamed().is_err() {
            return false;
        }
    }
    let _ = real;
    !path.as_os_str().is_empty() && crate::file_access::check_read(&path.to_string_lossy()).is_ok()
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
