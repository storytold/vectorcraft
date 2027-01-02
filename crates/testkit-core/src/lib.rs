//! VectorCraft test helpers that do not need `vectorcraft-engine`, so the tests of the crates below
//! the engine build without it. `vectorcraft-testkit` has the helpers that work on a session, and
//! exports everything here under the same paths.
//!
//! - [`fixtures`]: documents in known states, and a [`fixtures::DocBuilder`] for building documents
//!   directly (render tests).
//! - [`strategies`]: proptest strategies for geometry.
//! - [`invariants`]: structural checks for documents, and round-trip checks (`.vectorcraft`, SVG).
//! - [`raster`]: rendering helpers and image comparison with a perceptual tolerance.
//! - [`geom`]: geometry assertions (approximate equality, curve sampling, Hausdorff distance).
//! - [`pdf`]: hand-written PDF files (page boxes, colour spaces, encryption) for import tests.
//! - [`ai`]: hand-written Illustrator editing data, and the EPS and `.ai` files that carry it.
//! - [`ase`]: hand-written swatch exchange (`.ase`) files for swatch library tests.
//! - [`tiff`]: hand-written TIFF files, chunky or planar, or compressed with CCITT Group 3, for
//!   image import tests.
//! - [`fonts`]: font files made from the bundled fonts (a renamed family) for font tests.
//! - [`type1`]: a hand-written Type 1 font program, for files that carry their fonts.
//! - [`postscript`]: a syntax check of written PostScript.
//!
//! Only `vectorcraft-testkit` may use this crate as a normal dependency. Every other crate uses it as
//! a dev-dependency (enforced by `cargo xtask layers`).
// Test support only: a failed setup or assertion must panic, like `assert!`, so the shipped-code
// ban on panicking (AGENTS.md › Robustness) doesn't apply here.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod ai;
pub mod ase;
pub mod fixtures;
pub mod fonts;
pub mod geom;
pub mod invariants;
pub mod pdf;
pub mod postscript;
pub mod raster;
pub mod strategies;
pub mod tiff;
pub mod type1;

pub use serde_json::{Value, json};
pub use vectorcraft_doc::NodeId;
/// Re-exports so dependents without direct dependencies (e.g. app test crates) can use them.
pub use {vectorcraft_doc as doc, vectorcraft_format as format, vectorcraft_render as render, vectorcraft_svg as svg};

/// The folder of the crate whose test runs, for the files a test reads from the checkout:
/// `crate_dir(env!("CARGO_MANIFEST_DIR"))`. Cargo and nextest name the folder when they start a test. `built`,
/// the folder the test was compiled in, does not exist where a test archive of another machine runs, so it is
/// only for a test program that was started by hand.
pub fn crate_dir(built: &str) -> std::path::PathBuf {
    running_dir(std::env::var_os("CARGO_MANIFEST_DIR"), built)
}

/// [`crate_dir`] with the folder that Cargo or nextest named, `None` when neither started the test.
fn running_dir(named: Option<std::ffi::OsString>, built: &str) -> std::path::PathBuf {
    named.unwrap_or_else(|| built.into()).into()
}

/// The text of `path` for a comparison in a test, the same on every system: one `/` between two names. Windows
/// writes a path that was joined with `a/b.png` with both `\` and `/`. Two paths that are equal as [`Path`]s and
/// have their drive letter in one case have one text, so give both sides of the comparison to this function.
///
/// The function panics when the path is not valid Unicode.
///
/// [`Path`]: std::path::Path
pub fn portable_path(path: impl AsRef<std::path::Path>) -> String {
    use std::path::Component;
    let mut text = String::new();
    let mut after_name = false;
    // A `PathBuf` would read each name again: `a:stream` as a path on the drive `a:`, and `.` after `\\?\` as nothing.
    for component in path.as_ref().components() {
        let part = component.as_os_str().to_str().expect("a path that a test compares is valid Unicode");
        match component {
            Component::Prefix(_) => text.push_str(&part.replace(std::path::MAIN_SEPARATOR, "/")),
            Component::RootDir => text.push('/'),
            Component::CurDir | Component::ParentDir | Component::Normal(_) => {
                if after_name {
                    text.push('/');
                }
                text.push_str(part);
                after_name = true;
            }
        }
    }
    text
}

/// A per-process temporary directory for test output (created on first use). It is made with
/// `create_dir` (owner-only on Unix), and a directory that already exists is reused only when it is
/// a real directory, not a link, with no access for others and owned by this user: one pre-made in
/// a shared temp folder is refused.
/// The first call for a `tag` in a process empties a directory left by an earlier process of the
/// same id (Windows reuses ids soon); later calls share it.
pub fn temp_dir(tag: &str) -> std::path::PathBuf {
    static SEEN: std::sync::Mutex<std::collections::BTreeSet<String>> = std::sync::Mutex::new(std::collections::BTreeSet::new());
    // Held to the end: another thread's first files must not land before the emptying.
    let mut seen = SEEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let first = seen.insert(tag.to_string());
    let dir = std::env::temp_dir().join(format!("vectorcraft-testkit-{tag}-{}", std::process::id()));
    // Unix sets the mode on it; elsewhere it stays as made.
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut b = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    if let Err(e) = b.create(&dir) {
        let m = std::fs::symlink_metadata(&dir).expect("temp dir");
        assert!(e.kind() == std::io::ErrorKind::AlreadyExists && m.is_dir(), "create temp dir: {e}");
        #[cfg(unix)]
        assert!(std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o077 == 0, "{}: not private", dir.display());
        // A directory made by another user may pass the mode check now and be opened up later: a
        // probe file made new (never through a link left in its place) is this user's, and the
        // directory must belong to the same user.
        // Named for this call: tests running alongside probe the same directory.
        static PROBES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let probe = dir.join(format!(".probe-{}", PROBES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let made = std::fs::OpenOptions::new().write(true).create_new(true).open(&probe).and_then(|f| f.metadata());
        let _ = std::fs::remove_file(&probe);
        let made = made.unwrap_or_else(|e| panic!("{}: not owned by this user ({e})", dir.display()));
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::MetadataExt::uid(&made), std::os::unix::fs::MetadataExt::uid(&m), "{}: not owned by this user", dir.display());
        #[cfg(not(unix))]
        let _ = made;
        if first {
            for entry in std::fs::read_dir(&dir).expect("temp dir").flatten() {
                let path = entry.path();
                let gone = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
                assert!(gone.is_ok(), "{}: left by an earlier run", path.display());
            }
        }
    }
    dir
}

/// A test's own temporary directory, removed with everything in it when dropped, also when the
/// test panics. [`temp_dir`] makes it, with the same checks, under a tag no other `TempDir` in this
/// process uses, so tests running alongside never share one. A removal that fails (a file still
/// held open) is ignored; the next process with the same id empties the directory before use.
pub struct TempDir(std::path::PathBuf);

impl TempDir {
    /// A new empty directory `vectorcraft-testkit-<tag>-<n>-<process id>` in the system temporary
    /// folder, where `n` counts the `TempDir`s made in this process.
    pub fn new(tag: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self(temp_dir(&format!("{tag}-{n}")))
    }
}

impl std::ops::Deref for TempDir {
    type Target = std::path::PathBuf;
    fn deref(&self) -> &std::path::PathBuf {
        &self.0
    }
}

impl AsRef<std::path::Path> for TempDir {
    fn as_ref(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs `change`, which changes the file at `path`, until the file has another change time, one million
/// times at most. Returns whether it got one. The system's clock for change times can move less often than
/// `change` runs.
#[cfg(unix)]
#[must_use]
pub fn edit_until_change_time_moves(path: &std::path::Path, mut change: impl FnMut()) -> bool {
    use std::os::unix::fs::MetadataExt as _;

    let change_time = || std::fs::metadata(path).map(|file| (file.ctime(), file.ctime_nsec()));
    let Ok(before) = change_time() else { return false };
    for _ in 0..1_000_000 {
        change();
        let Ok(after) = change_time() else { return false };
        if after != before {
            return true;
        }
    }
    false
}

/// How many shapes an SVG draws: its `<path>` elements and the basic shapes SVG export writes
/// simple shapes as (`<rect>`, `<circle>`, `<ellipse>`, `<line>`, `<polyline>`, `<polygon>`).
pub fn svg_shapes(svg: &str) -> usize {
    ["<path", "<rect", "<circle", "<ellipse", "<line ", "<polyline", "<polygon"].iter().map(|t| svg.matches(t).count()).sum()
}

/// Run `f` on a thread with a stack of `bytes`, and give what it returns. A test of input nested
/// hundreds of levels deep then has the same room on every runner, and an overflow ends the run on
/// every one. A panic in `f` goes on to the caller.
pub fn with_stack<T: Send>(bytes: usize, f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| {
        let thread = std::thread::Builder::new().stack_size(bytes).spawn_scoped(s, f).unwrap();
        thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// How long [`wait_until`] waits: longer than the time limits of a plug-in's load, a connection and a
/// call, so that their own errors come first.
const WAIT_LIMIT: std::time::Duration = std::time::Duration::from_secs(120);

/// Wait until `done` gives true, letting other threads run in between. `done` may do the test's own
/// part of the work, such as polling a job. Panics with `what` when it is still false after two
/// minutes, so a test that waits for something that never happens fails instead of hanging.
#[track_caller]
pub fn wait_until(what: &str, done: impl FnMut() -> bool) {
    wait_within(WAIT_LIMIT, what, done);
}

#[track_caller]
fn wait_within(limit: std::time::Duration, what: &str, mut done: impl FnMut() -> bool) {
    let start = std::time::Instant::now();
    while !done() {
        if start.elapsed() >= limit {
            panic!("waited {} s for {what}", limit.as_secs());
        }
        std::thread::yield_now();
    }
}

thread_local! {
    static QUIET: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `f`, catching a panic without printing it (other threads' panics still print). Returns the
/// panic message on panic.
pub fn catch_quiet<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    static HOOK: std::sync::Once = std::sync::Once::new();
    HOOK.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if !QUIET.with(|q| q.get()) {
                prev(info);
            }
        }));
    });
    QUIET.with(|q| q.set(true));
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    QUIET.with(|q| q.set(false));
    r.map_err(|p| p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_else(|| "panic".into()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_test_reads_the_checkout_it_runs_in_and_not_the_one_it_was_built_in() {
        let built = "/home/builder/checkout/crates/a";
        assert_eq!(super::running_dir(Some("/other/checkout/crates/a".into()), built), std::path::Path::new("/other/checkout/crates/a"));
        assert_eq!(super::running_dir(None, built), std::path::Path::new(built));
        let own = super::crate_dir(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        assert!(std::fs::read_to_string(&own).unwrap().contains("vectorcraft-testkit-core"), "{}", own.display());
    }

    /// The expected texts are written out: the same on every system, whichever separators the path was joined with.
    #[test]
    fn the_text_of_a_path_has_one_separator_on_every_system() {
        let root = std::path::Path::new("out");
        for path in [root.join("Links/blue.png"), root.join("Links").join("blue.png"), root.join("Links//./blue.png"), root.join("Links/blue.png/")] {
            assert_eq!(super::portable_path(&path), "out/Links/blue.png", "{}", path.display());
        }
        assert_eq!(super::portable_path("/"), "/");
        assert_eq!(super::portable_path(""), "");
        assert_eq!(super::portable_path("../bücher/a b.png"), "../bücher/a b.png");
        assert_ne!(super::portable_path("out/a.png"), super::portable_path("out/A.png"), "the letter case stays");
        // On Linux and macOS `\` is a character of a name.
        let drive = if cfg!(windows) { "C:/out/a.png" } else { "C:\\out\\a.png" };
        assert_eq!(super::portable_path("C:\\out\\a.png"), drive);
        for (path, on_windows) in [
            (r"\\?\C:\out\.\a.png", "//?/C:/out/./a.png"),
            (r"\\?\C:\out\..\a.png", "//?/C:/out/../a.png"),
            (r"\\?\C:\out\a.png", "//?/C:/out/a.png"),
            (r"C:\one\a:stream", "C:/one/a:stream"),
            (r"C:\two\a:stream", "C:/two/a:stream"),
            (r"\\server\share\a.png", "//server/share/a.png"),
            (r"C:a.png", "C:a.png"),
        ] {
            assert_eq!(super::portable_path(path), if cfg!(windows) { on_windows } else { path });
        }
    }

    #[test]
    fn a_temp_dir_starts_empty_in_a_process_and_stays_for_later_calls() {
        let tag = "fresh-temp-dir";
        let left = std::env::temp_dir().join(format!("vectorcraft-testkit-{tag}-{}", std::process::id()));
        // Made private, as `temp_dir` makes it: a directory others can reach is refused, not reused.
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(left.join("nested")).unwrap();
        std::fs::write(left.join("left.txt"), b"an earlier process").unwrap();
        let dir = super::temp_dir(tag);
        assert_eq!(dir, left);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "what an earlier process of this id left is gone");
        std::fs::write(dir.join("mine.txt"), b"this process").unwrap();
        assert!(super::temp_dir(tag).join("mine.txt").is_file(), "a later call keeps this process's files");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_test_dir_is_removed_with_its_contents_when_dropped() {
        let dir = super::TempDir::new("dropped");
        let path = dir.to_path_buf();
        std::fs::create_dir_all(path.join("nested")).unwrap();
        std::fs::write(path.join("nested").join("a.txt"), b"a").unwrap();
        drop(dir);
        assert!(!path.exists(), "{} is left", path.display());
    }

    #[test]
    fn a_test_dir_is_removed_when_its_test_panics() {
        let mut path = None;
        let r = super::catch_quiet::<()>(|| {
            let dir = super::TempDir::new("panicked");
            std::fs::write(dir.join("a.txt"), b"a").unwrap();
            path = Some(dir.to_path_buf());
            panic!("the test fails");
        });
        assert_eq!(r.err().as_deref(), Some("the test fails"));
        let path = path.unwrap();
        assert!(!path.exists(), "{} is left", path.display());
    }

    #[test]
    fn a_wait_ends_when_its_condition_holds() {
        let mut polls = 0;
        super::wait_until("the third poll", || {
            polls += 1;
            polls == 3
        });
        assert_eq!(polls, 3);
    }

    #[test]
    fn a_wait_past_its_limit_panics_with_what_it_waited_for() {
        let r = super::catch_quiet(|| super::wait_within(std::time::Duration::ZERO, "the export to be written", || false));
        assert_eq!(r.err().as_deref(), Some("waited 0 s for the export to be written"));
    }

    #[test]
    fn test_dirs_with_one_tag_are_separate_and_private() {
        let (a, b) = (super::TempDir::new("shared-tag"), super::TempDir::new("shared-tag"));
        assert_ne!(*a, *b);
        std::fs::write(a.join("a.txt"), b"a").unwrap();
        assert_eq!(std::fs::read_dir(&*b).unwrap().count(), 0, "one test's files are not in another's directory");
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&*a).unwrap().permissions()) & 0o777, 0o700);
        drop(a);
        assert!(b.is_dir(), "dropping one leaves the other");
    }
}
