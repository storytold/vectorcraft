//! ICC profiles installed in the operating system (#11164): the `.icc` and `.icm` files in its color
//! profile folders, which [`super::profiles`] lists by their description after the built-in and
//! loaded profiles.
//!
//! The app names the folders with [`use_folders`] ([`os_folders`] for the operating system's own);
//! until it does, no folder is read. A file is listed when it holds an input, display, output or
//! color space profile in RGB or CMYK that converts to and from sRGB. Gray, device link, abstract and
//! named color profiles are not listed, and neither is a profile with the name of a built-in one or of
//! another installed profile earlier in the listing. The file is not copied: a setting that names the
//! profile reads it when the setting is first used, and that profile is kept as read and stays listed
//! until [`use_folders`] (the next start). A file changed or removed after that is used as it then is.
//!
//! A folder or file that can't be read is named in [`warnings`]. It is left out of the listing
//! unless it is a file whose profile a setting has already used. The
//! next reading tries unreadable files again. If a listed profile fails to load for a setting, a
//! later use of its name reads the folders again once the listing is 5 seconds old. This continues
//! until the profile loads or [`use_folders`] resets the listing, even if a reading leaves the
//! profile out. [`rescan`] also opens each unchanged file of a listed profile.

use std::collections::{HashMap, HashSet};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use super::{BUILTIN_CMYK, BUILTIN_RGB, CmsError, GRAY, IccProfile, ProfileKind, canonical_name};

/// A profile installed in the operating system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    /// The profile's description, or the file's name without its extension when it has none.
    pub name: String,
    pub kind: ProfileKind,
    /// The file.
    pub path: PathBuf,
}

/// Subfolders are read down to this many levels below a folder [`use_folders`] names.
pub const MAX_DEPTH: usize = 3;
/// At most this many `.icc` and `.icm` files are looked at in one reading of the folders.
pub const MAX_FILES: usize = 1000;
/// A larger file is skipped without being read.
pub const MAX_BYTES: u64 = 32 << 20;
/// [`list`] reads the folders again when its listing is older than this. Only files that are new or
/// changed since are read.
const FRESH: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug)]
struct Limits {
    depth: usize,
    files: usize,
    bytes: u64,
}

const LIMITS: Limits = Limits { depth: MAX_DEPTH, files: MAX_FILES, bytes: MAX_BYTES };

/// A file as it was last read: its size, its modification time and the profile it holds (`None`
/// when it is not one that is listed).
type Seen = (u64, Option<SystemTime>, Option<Installed>);

#[derive(Default)]
struct State {
    folders: Vec<PathBuf>,
    /// How many times the folder configuration has been reset.
    folder_generation: u64,
    /// When the folders were last read: `None` before the first time.
    read_at: Option<Instant>,
    #[cfg(test)]
    test_now: Option<Instant>,
    seen: HashMap<PathBuf, Seen>,
    listed: Arc<Vec<Installed>>,
    /// How many files have been read and parsed since [`use_folders`].
    parsed: usize,
    /// The folders and files the last reading could not read ([`warnings`]).
    warnings: Vec<String>,
    /// The listed profiles [`load`] could not read since the last reading, with the error.
    failed: HashMap<String, CmsError>,
    /// Names whose load failed and can trigger another reading, even if they are no longer listed.
    retry_names: HashSet<String>,
    /// How many times the folders have been read since [`use_folders`].
    readings: u64,
}

impl State {
    fn now(&self) -> Instant {
        #[cfg(test)]
        if let Some(now) = self.test_now {
            return now;
        }
        Instant::now()
    }

    fn listing_is_stale(&self) -> bool {
        self.read_at.is_none_or(|t| self.now().saturating_duration_since(t) >= FRESH)
    }
}

fn state() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// The profiles read from their files since [`use_folders`], each with its listing entry. Every
/// conversion and export uses the profile as it was read, also when its file changes later.
static LOADED: Mutex<Vec<(Installed, Arc<IccProfile>)>> = Mutex::new(Vec::new());

fn loaded() -> MutexGuard<'static, Vec<(Installed, Arc<IccProfile>)>> {
    LOADED.lock().unwrap_or_else(|e| e.into_inner())
}

/// The operating system's color profile folders: `%SystemRoot%\System32\spool\drivers\color` on
/// Windows; `/System/Library/ColorSync/Profiles`, `/Library/ColorSync/Profiles` and
/// `~/Library/ColorSync/Profiles` on macOS; `/usr/share/color/icc`, `/usr/local/share/color/icc`,
/// `~/.local/share/icc` and `~/.color/icc` elsewhere. None in the web build.
pub fn os_folders() -> Vec<PathBuf> {
    if cfg!(target_arch = "wasm32") {
        return Vec::new();
    }
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from);
    if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").or_else(|| std::env::var_os("windir")).filter(|r| !r.is_empty());
        vec![root.map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from).join(r"System32\spool\drivers\color")]
    } else if cfg!(target_os = "macos") {
        let mut v = vec![PathBuf::from("/System/Library/ColorSync/Profiles"), PathBuf::from("/Library/ColorSync/Profiles")];
        v.extend(home.map(|h| h.join("Library/ColorSync/Profiles")));
        v
    } else {
        let mut v = vec![PathBuf::from("/usr/share/color/icc"), PathBuf::from("/usr/local/share/color/icc")];
        if let Some(h) = home {
            v.push(h.join(".local/share/icc"));
            v.push(h.join(".color/icc"));
        }
        v
    }
}

/// List the profiles in `folders` from now on, read again at the next [`list`], and forget the
/// profiles read from their files. An empty list stops listing installed profiles. The app calls it
/// once, at its start, before anything names a profile.
pub fn use_folders(folders: Vec<PathBuf>) {
    let mut st = state();
    let had = !st.listed.is_empty();
    *st = State { folders, folder_generation: st.folder_generation.wrapping_add(1), ..State::default() };
    drop(st);
    let forgot = {
        let mut l = loaded();
        let any = !l.is_empty();
        l.clear();
        any
    };
    if had || forgot {
        super::installed_changed();
    }
}

/// The folders [`use_folders`] named.
pub fn folders() -> Vec<PathBuf> {
    state().folders.clone()
}

/// The installed profiles sorted by name, reading the folders again when the listing is older than
/// a few seconds.
pub fn list() -> Arc<Vec<Installed>> {
    listing(false)
}

/// The installed profiles, reading the folders now.
pub fn rescan() -> Arc<Vec<Installed>> {
    listing(true)
}

fn listing(now: bool) -> Arc<Vec<Installed>> {
    listing_and_warnings(now).0
}

/// The installed profiles and [`warnings`] of one reading: [`rescan`] when `now`, else [`list`].
pub fn listing_and_warnings(now: bool) -> (Arc<Vec<Installed>>, Vec<String>) {
    let mut st = state();
    if !st.folders.is_empty() && now {
        read_using(&mut st, LIMITS, true, read_one);
    } else if !st.folders.is_empty() && st.listing_is_stale() {
        read(&mut st, LIMITS);
    }
    (st.listed.clone(), st.warnings.clone())
}

/// The folders and files the last reading of the folders could not read, each with the error.
/// They are left out of the listing unless a setting has already used the
/// file's profile. A folder that does not exist is not one of them.
pub fn warnings() -> Vec<String> {
    state().warnings.clone()
}

/// Read the folders: parse the files that are new or changed since the last reading, and list the
/// profiles. A profile already read from its file ([`load`]) stays listed under its name as it was.
fn read(st: &mut State, limits: Limits) {
    read_using(st, limits, false, read_one);
}

/// [`read`], with `read_file` giving the profile a file holds. With `open_listed`, an unchanged file
/// that holds a listed profile is opened to check that it can still be read.
fn read_using(st: &mut State, limits: Limits, open_listed: bool, read_file: impl Fn(&Path, u64, u64) -> Result<Option<Installed>, String>) {
    let mut files = Vec::new();
    let mut warnings = Vec::new();
    for folder in &st.folders {
        walk(folder, 0, limits, &mut files, &mut warnings);
    }
    let mut seen = HashMap::with_capacity(files.len());
    for (path, len, modified) in files {
        let entry = match st.seen.remove(&path) {
            Some(s) if s.0 == len && s.1 == modified => {
                if open_listed
                    && s.2.is_some()
                    && let Err(e) = std::fs::File::open(&path)
                {
                    // Not kept: the next reading reads the file again.
                    warnings.push(format!("{}: {e}", path.display()));
                    continue;
                }
                s
            }
            _ => {
                st.parsed += 1;
                match read_file(&path, len, limits.bytes) {
                    Ok(found) => (len, modified, found),
                    // Not kept: the next reading reads the file again.
                    Err(e) => {
                        warnings.push(e);
                        continue;
                    }
                }
            }
        };
        seen.insert(path, entry);
    }
    st.warnings = warnings;
    st.readings += 1;
    // Invalidate cached conversions after a load error.
    let had_failures = !st.failed.is_empty();
    st.failed.clear();
    let kept: Vec<Installed> = loaded().iter().map(|(entry, _)| entry.clone()).collect();
    let mut listed: Vec<Installed> = seen.values().filter_map(|s| s.2.clone()).collect();
    listed.sort_by(by_name);
    let mut names: HashSet<String> = kept.iter().map(|p| p.name.clone()).collect();
    listed.retain(|p| names.insert(p.name.clone()));
    listed.extend(kept);
    listed.sort_by(by_name);
    st.seen = seen;
    st.read_at = Some(st.now());
    if *st.listed != listed {
        st.listed = Arc::new(listed);
        super::installed_changed();
    } else if had_failures {
        super::installed_changed();
    }
}

/// The listing's order: by name ignoring case, then by name, then by file.
fn by_name(a: &Installed, b: &Installed) -> std::cmp::Ordering {
    a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.name.cmp(&b.name)).then_with(|| a.path.cmp(&b.path))
}

/// Add the `.icc` and `.icm` files under `dir` (with their size and modification time) to `files`,
/// down to `limits.depth` levels of subfolders and up to `limits.files` files. A link is followed
/// to a file, never to a folder. A folder or file that can't be read is added to `warnings`, except
/// one that does not exist.
fn walk(dir: &Path, depth: usize, limits: Limits, files: &mut Vec<(PathBuf, u64, Option<SystemTime>)>, warnings: &mut Vec<String>) {
    if depth > limits.depth || files.len() >= limits.files {
        return;
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            if e.kind() == ErrorKind::NotFound && std::fs::symlink_metadata(dir).is_err_and(|err| err.kind() == ErrorKind::NotFound) {
                return;
            }
            warnings.push(format!("{}: {e}", dir.display()));
            return;
        }
    };
    let mut listed = Vec::new();
    for e in entries {
        match e {
            Ok(e) => listed.push(e),
            Err(e) => warnings.push(format!("{}: {e}", dir.display())),
        }
    }
    listed.sort_by_key(|e| e.file_name());
    for e in listed {
        if files.len() >= limits.files {
            return;
        }
        let path = e.path();
        let ft = match e.file_type() {
            Ok(ft) => ft,
            Err(err) => {
                warnings.push(format!("{}: {err}", path.display()));
                continue;
            }
        };
        if ft.is_dir() {
            walk(&path, depth + 1, limits, files, warnings);
            continue;
        }
        let profile = path.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("icc") || x.eq_ignore_ascii_case("icm"));
        if !profile {
            continue;
        }
        match std::fs::metadata(&path) {
            Ok(m) if m.is_file() => files.push((path, m.len(), m.modified().ok())),
            Ok(_) => {}
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => warnings.push(format!("{}: {err}", path.display())),
        }
    }
}

/// The file's bytes, when it holds at most `max`.
fn read_bytes(path: &Path, max: u64) -> Result<Vec<u8>, CmsError> {
    let mut bytes = Vec::new();
    std::fs::File::open(path).and_then(|f| f.take(max + 1).read_to_end(&mut bytes)).map_err(|e| CmsError::Io(format!("{}: {e}", path.display())))?;
    if bytes.len() as u64 > max {
        return Err(CmsError::Io(format!("{}: larger than {} MB", path.display(), max >> 20)));
    }
    Ok(bytes)
}

/// The profile the file at `path` (`len` bytes) holds, when it is one that is listed: `Ok(None)` when
/// it holds none, an error when the file can't be read.
fn read_one(path: &Path, len: u64, max: u64) -> Result<Option<Installed>, String> {
    if len > max {
        return Ok(None);
    }
    let bytes = match read_bytes(path, max) {
        Ok(bytes) => bytes,
        Err(CmsError::Io(e)) => return Err(e),
        Err(e) => return Err(e.to_string()),
    };
    let Ok(p) = IccProfile::from_bytes(None, &bytes) else { return Ok(None) };
    if p.kind == ProfileKind::Gray || !p.device_or_color_space() || !p.usable() {
        return Ok(None);
    }
    let name = if p.described() {
        p.name.clone()
    } else {
        let Some(stem) = path.file_stem() else { return Ok(None) };
        stem.to_string_lossy().trim().to_string()
    };
    Ok((!name.is_empty() && !builtin_name(&name)).then(|| Installed { name, kind: p.kind, path: path.to_path_buf() }))
}

/// Whether a built-in profile has the name `name`, now or in an earlier version.
fn builtin_name(name: &str) -> bool {
    canonical_name(name) != name || BUILTIN_RGB.contains(&name) || BUILTIN_CMYK.contains(&name) || name == GRAY
}

/// The installed profile `name`, read from its file the first time and then kept until
/// [`use_folders`]: `None` when none is listed under that name, an error when its file can't be
/// read or no longer holds a profile of the listed kind. A cached error is given again without
/// reading the file until the next reading. Later lookups can start another reading after
/// [`FRESH`], even if the profile was left out. Clearing a cached error changes
/// [`super::profiles_generation`] so that conversions made without the profile are made again.
pub(super) fn load(name: &str) -> Option<Result<Arc<IccProfile>, CmsError>> {
    if let Some((_, p)) = loaded().iter().find(|(entry, _)| entry.name == name) {
        return Some(Ok(p.clone()));
    }
    let (entry, folder_generation, readings) = {
        let mut st = state();
        if !st.folders.is_empty() && (st.read_at.is_none() || (st.retry_names.contains(name) && st.listing_is_stale())) {
            read(&mut st, LIMITS);
        }
        if let Some(e) = st.failed.get(name) {
            return Some(Err(e.clone()));
        }
        (st.listed.iter().find(|p| p.name == name)?.clone(), st.folder_generation, st.readings)
    };
    let read = read_bytes(&entry.path, MAX_BYTES).and_then(|b| IccProfile::from_bytes(Some(name.to_string()), &b)).and_then(|p| {
        if p.kind == entry.kind && p.device_or_color_space() && p.usable() {
            Ok(Arc::new(p))
        } else {
            Err(CmsError::BadProfile(format!("{}: no longer the {:?} profile listed", entry.path.display(), entry.kind)))
        }
    });
    #[cfg(test)]
    if tests::RESCAN_AFTER_LOAD_READ.replace(false) {
        rescan();
    }
    let mut st = state();
    let mut l = loaded();
    if let Some((_, p)) = l.iter().find(|(e, _)| e.name == name) {
        return Some(Ok(p.clone()));
    }
    match &read {
        Ok(p) => {
            st.retry_names.remove(name);
            l.push((entry, p.clone()));
        }
        Err(e) if st.folder_generation == folder_generation => {
            st.retry_names.insert(name.to_string());
            // Cache the error if the folders have not been read since the lookup started.
            if st.readings == readings {
                st.failed.insert(name.to_string(), e.clone());
                st.seen.remove(&entry.path);
            }
        }
        Err(_) => {}
    }
    Some(read)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cms::{self, ColorSettings, icc_bytes};

    std::thread_local! {
        pub(super) static RESCAN_AFTER_LOAD_READ: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// A folder of the test's own. One test at a time uses the process-wide folders, and none are
    /// used again when it ends.
    struct Folders {
        _one: MutexGuard<'static, ()>,
        dir: PathBuf,
    }

    impl Folders {
        fn new(tag: &str) -> Folders {
            static ONE: Mutex<()> = Mutex::new(());
            let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
            let dir = std::env::temp_dir().join(format!("vc-installed-icc-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Folders { _one, dir }
        }
    }

    impl Drop for Folders {
        fn drop(&mut self) {
            use_folders(Vec::new());
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// The ICC file of built-in profile `builtin` described as `name`.
    fn described(builtin: &str, name: &str) -> Vec<u8> {
        let mut p = moxcms::ColorProfile::new_from_slice(&icc_bytes(builtin).unwrap()).unwrap();
        p.description = Some(moxcms::ProfileText::Localizable(vec![moxcms::LocalizableString::new("en".into(), "US".into(), name.into())]));
        super::super::icc::encode(&p).unwrap()
    }

    fn with_class(mut bytes: Vec<u8>, class: &[u8; 4]) -> Vec<u8> {
        bytes[12..16].copy_from_slice(class);
        bytes
    }

    fn names(list: &[Installed]) -> Vec<(&str, ProfileKind)> {
        list.iter().map(|p| (p.name.as_str(), p.kind)).collect()
    }

    fn set_listing_age(age: Duration) {
        let mut st = state();
        st.test_now = Some(st.read_at.unwrap() + age);
    }

    #[test]
    fn lists_rgb_and_cmyk_profiles_and_skips_the_rest() {
        let f = Folders::new("kinds");
        let deep = f.dir.join("Vendor").join("Press");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(f.dir.join("press.ICM"), described(cms::GENERIC_CMYK, "Test Press CMYK")).unwrap();
        std::fs::write(deep.join("screen.icc"), described(cms::DISPLAY_P3, "Test Screen RGB")).unwrap();
        std::fs::write(f.dir.join("gray.icc"), &*icc_bytes(cms::GRAY).unwrap()).unwrap();
        std::fs::write(f.dir.join("link.icc"), with_class(described(cms::DISPLAY_P3, "Test Link"), b"link")).unwrap();
        std::fs::write(f.dir.join("abstract.icc"), with_class(described(cms::DISPLAY_P3, "Test Abstract"), b"abst")).unwrap();
        std::fs::write(f.dir.join("named.icc"), with_class(described(cms::DISPLAY_P3, "Test Named"), b"nmcl")).unwrap();
        std::fs::write(f.dir.join("broken.icc"), b"not a profile").unwrap();
        std::fs::write(f.dir.join("empty.icc"), b"").unwrap();
        std::fs::write(f.dir.join("builtin.icc"), &*icc_bytes(cms::DISPLAY_P3).unwrap()).unwrap();
        std::fs::write(f.dir.join("notes.txt"), described(cms::DISPLAY_P3, "Test Not An ICC File")).unwrap();
        use_folders(vec![f.dir.clone(), f.dir.join("missing")]);
        let list = rescan();
        assert_eq!(names(&list), [("Test Press CMYK", ProfileKind::Cmyk), ("Test Screen RGB", ProfileKind::Rgb)]);
        assert!(list[1].path.ends_with("Vendor/Press/screen.icc"), "{:?}", list[1].path);
    }

    #[test]
    fn a_profile_without_a_description_is_named_by_its_file() {
        let f = Folders::new("stem");
        let mut p = moxcms::ColorProfile::new_from_slice(&icc_bytes(cms::DISPLAY_P3).unwrap()).unwrap();
        p.description = None;
        std::fs::write(f.dir.join("Studio Monitor.icc"), super::super::icc::encode(&p).unwrap()).unwrap();
        use_folders(vec![f.dir.clone()]);
        assert_eq!(names(&rescan()), [("Studio Monitor", ProfileKind::Rgb)]);
    }

    #[test]
    fn the_limits_stop_the_reading() {
        let f = Folders::new("limits");
        let bytes = described(cms::DISPLAY_P3, "Test Limits RGB");
        let mut dir = f.dir.clone();
        for level in 0..3 {
            dir = dir.join(format!("level{level}"));
            std::fs::create_dir_all(&dir).unwrap();
        }
        std::fs::write(dir.join("deep.icc"), &bytes).unwrap();
        std::fs::write(f.dir.join("a.icc"), &bytes).unwrap();
        std::fs::write(f.dir.join("b.icc"), described(cms::DISPLAY_P3, "Test Limits Other")).unwrap();
        let read_with = |limits: Limits| {
            let mut st = State { folders: vec![f.dir.clone()], ..State::default() };
            read(&mut st, limits);
            (st.seen.len(), st.parsed, st.listed)
        };
        let all = Limits { depth: 3, files: 10, bytes: MAX_BYTES };
        assert_eq!(read_with(all).0, 3);
        // Three levels down is past a depth of 2.
        assert_eq!(read_with(Limits { depth: 2, ..all }).0, 2);
        // Only the first file by name is looked at.
        let (seen, parsed, listed) = read_with(Limits { files: 1, ..all });
        assert_eq!((seen, parsed), (1, 1));
        assert_eq!(listed[0].path, f.dir.join("a.icc"));
        // A file over the size limit is skipped without being parsed as a profile.
        let (seen, _, listed) = read_with(Limits { bytes: bytes.len() as u64 - 1, ..all });
        assert_eq!((seen, listed.len()), (3, 0));
    }

    #[test]
    fn a_second_reading_parses_only_new_and_changed_files() {
        let f = Folders::new("reread");
        let path = f.dir.join("press.icc");
        std::fs::write(&path, described(cms::GENERIC_CMYK, "Test Reread CMYK")).unwrap();
        let mut st = State { folders: vec![f.dir.clone()], ..State::default() };
        read(&mut st, LIMITS);
        read(&mut st, LIMITS);
        assert_eq!(st.parsed, 1, "an unchanged file is not parsed again");
        std::fs::write(f.dir.join("screen.icc"), described(cms::DISPLAY_P3, "Test Reread RGB")).unwrap();
        read(&mut st, LIMITS);
        assert_eq!(st.parsed, 2);
        assert_eq!(names(&st.listed), [("Test Reread CMYK", ProfileKind::Cmyk), ("Test Reread RGB", ProfileKind::Rgb)]);
        std::fs::remove_file(&path).unwrap();
        read(&mut st, LIMITS);
        assert_eq!(names(&st.listed), [("Test Reread RGB", ProfileKind::Rgb)]);
    }

    #[test]
    fn a_file_that_could_not_be_read_is_read_again_and_named_in_the_warnings() {
        let f = Folders::new("retry");
        let path = f.dir.join("press.icc");
        std::fs::write(&path, described(cms::GENERIC_CMYK, "Test Retry CMYK")).unwrap();
        std::fs::write(f.dir.join("broken.icc"), b"not a profile").unwrap();
        let mut st = State { folders: vec![f.dir.clone()], ..State::default() };
        let fail = std::cell::Cell::new(true);
        let denied = format!("{}: denied", path.display());
        let reader = |p: &Path, len: u64, max: u64| if fail.get() && p == path.as_path() { Err(denied.clone()) } else { read_one(p, len, max) };
        read_using(&mut st, LIMITS, false, reader);
        assert!(st.listed.is_empty());
        assert_eq!(st.warnings, std::slice::from_ref(&denied));
        // Access comes back without the file changing.
        fail.set(false);
        read_using(&mut st, LIMITS, false, reader);
        assert_eq!(names(&st.listed), [("Test Retry CMYK", ProfileKind::Cmyk)]);
        assert!(st.warnings.is_empty(), "{:?}", st.warnings);
        assert_eq!(st.parsed, 3, "the file that could not be read is read again, the one holding no profile is not");
    }

    #[test]
    fn a_folder_that_cannot_be_read_is_named_in_the_warnings() {
        let f = Folders::new("warn");
        let file = f.dir.join("not-a-folder");
        std::fs::write(&file, b"x").unwrap();
        use_folders(vec![f.dir.join("missing"), file.clone()]);
        assert!(rescan().is_empty());
        let w = warnings();
        assert_eq!(w.len(), 1, "a folder that does not exist is not named: {w:?}");
        assert!(w[0].starts_with(&format!("{}: ", file.display())), "{w:?}");
    }

    #[test]
    fn a_listed_profile_that_cannot_be_read_is_read_again_after_the_next_reading() {
        let f = Folders::new("load-fail");
        let file = f.dir.join("press.icc");
        let name = "Test Load Fail CMYK";
        let bytes = described(cms::GENERIC_CMYK, name);
        std::fs::write(&file, &bytes).unwrap();
        use_folders(vec![f.dir.clone()]);
        assert_eq!(names(&rescan()), [(name, ProfileKind::Cmyk)]);
        set_listing_age(Duration::ZERO);
        // The file no longer holds the profile, while the listing still has it.
        std::fs::write(&file, b"not a profile").unwrap();
        assert!(matches!(load(name), Some(Err(_))));
        let proof = cms::ProofSetup { target: cms::ProofTarget::Cmyk(name.into()), ..cms::ProofSetup::default() };
        let c = cms::Cms::new(&ColorSettings::default()).unwrap();
        let red = [1.0, 0.0, 0.0];
        let off = |a: [f32; 3]| a.iter().zip(red).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max);
        assert!(off(c.proof_lut(&proof).apply(red)) < 1e-4, "unproofed while the profile can't be read");
        // Until the folders are read again, the error comes back without the file being read.
        std::fs::write(&file, &bytes).unwrap();
        assert!(matches!(load(name), Some(Err(_))));
        rescan();
        assert!(off(c.proof_lut(&proof).apply(red)) > 0.01, "proofed once the profile is read");
        assert!(matches!(load(name), Some(Ok(_))));
    }

    #[test]
    fn a_failed_load_during_a_reading_can_be_retried() {
        let f = Folders::new("load-during-reading");
        let file = f.dir.join("press.icc");
        let name = "Test Load During Reading CMYK";
        std::fs::write(&file, described(cms::GENERIC_CMYK, name)).unwrap();
        use_folders(vec![f.dir.clone()]);
        assert_eq!(names(&rescan()), [(name, ProfileKind::Cmyk)]);
        std::fs::remove_file(&file).unwrap();

        RESCAN_AFTER_LOAD_READ.set(true);
        assert!(matches!(load(name), Some(Err(_))));
        let st = state();
        assert!(st.listed.is_empty());
        assert!(st.retry_names.contains(name));
        assert!(!st.failed.contains_key(name));
        drop(st);

        std::fs::write(&file, described(cms::GENERIC_CMYK, name)).unwrap();
        set_listing_age(FRESH + Duration::from_secs(1));
        assert!(matches!(load(name), Some(Ok(_))));
    }

    #[test]
    fn a_profile_that_could_not_be_read_for_a_setting_is_checked_at_the_next_reading() {
        let f = Folders::new("load-recheck");
        let file = f.dir.join("press.icc");
        let name = "Test Load Recheck CMYK";
        let bytes = described(cms::GENERIC_CMYK, name);
        std::fs::write(&file, &bytes).unwrap();
        let modified = std::fs::metadata(&file).unwrap().modified().unwrap();
        use_folders(vec![f.dir.clone()]);
        assert_eq!(names(&rescan()), [(name, ProfileKind::Cmyk)]);
        // The file stops holding a profile with its size and modification time as they were.
        std::fs::write(&file, vec![0u8; bytes.len()]).unwrap();
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(modified).unwrap();
        assert!(matches!(load(name), Some(Err(_))));
        let generation = cms::profiles_generation();
        assert!(rescan().is_empty(), "read again and left out");
        assert!(cms::profiles_generation() > generation);
    }

    #[test]
    fn a_profile_that_could_not_be_read_is_tried_again_once_the_listing_is_old() {
        let f = Folders::new("load-again");
        let file = f.dir.join("press.icc");
        let name = "Test Load Again CMYK";
        let bytes = described(cms::GENERIC_CMYK, name);
        std::fs::write(&file, &bytes).unwrap();
        use_folders(vec![f.dir.clone()]);
        assert_eq!(names(&rescan()), [(name, ProfileKind::Cmyk)]);
        set_listing_age(Duration::ZERO);
        std::fs::write(&file, b"not a profile").unwrap();
        assert!(matches!(load(name), Some(Err(_))));
        std::fs::write(&file, &bytes).unwrap();
        assert!(matches!(load(name), Some(Err(_))), "the error comes back while the listing is fresh");
        // The listing ages past the interval without anything listing the profiles.
        set_listing_age(FRESH);
        assert!(matches!(load(name), Some(Ok(_))));
    }

    #[test]
    fn a_profile_left_out_after_a_failed_load_is_listed_and_loaded_when_it_returns() {
        let f = Folders::new("load-return");
        let file = f.dir.join("press.icc");
        let moved = f.dir.join("press.bak");
        let name = "Test Load Return CMYK";
        std::fs::write(&file, described(cms::GENERIC_CMYK, name)).unwrap();
        use_folders(vec![f.dir.clone()]);
        assert_eq!(names(&rescan()), [(name, ProfileKind::Cmyk)]);
        set_listing_age(Duration::ZERO);
        std::fs::rename(&file, &moved).unwrap();
        assert!(matches!(load(name), Some(Err(_))));
        set_listing_age(FRESH);
        assert!(load(name).is_none());
        assert!(state().listed.is_empty());
        let readings = state().readings;
        assert!(load(name).is_none());
        assert_eq!(state().readings, readings);
        std::fs::rename(&moved, &file).unwrap();
        assert!(load(name).is_none());
        assert_eq!(state().readings, readings);

        set_listing_age(FRESH);
        assert!(matches!(load(name), Some(Ok(_))));
        assert_eq!(names(&state().listed), [(name, ProfileKind::Cmyk)]);
    }

    #[test]
    fn of_two_profiles_with_one_name_the_first_by_path_is_listed() {
        let f = Folders::new("same-name");
        std::fs::write(f.dir.join("b.icc"), described(cms::DISPLAY_P3, "Test Same Name")).unwrap();
        std::fs::write(f.dir.join("a.icc"), described(cms::PROPHOTO_RGB, "Test Same Name")).unwrap();
        use_folders(vec![f.dir.clone()]);
        let list = rescan();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].path, f.dir.join("a.icc"));
    }

    #[test]
    fn installed_profiles_are_listed_and_used_by_name_and_a_loaded_one_wins() {
        let f = Folders::new("use");
        let file = f.dir.join("press.icc");
        let bytes = described(cms::GENERIC_CMYK, "Test Installed Press");
        std::fs::write(&file, &bytes).unwrap();
        use_folders(vec![f.dir.clone()]);
        let info = cms::profile("Test Installed Press").unwrap();
        assert_eq!((info.kind, info.builtin, info.system), (ProfileKind::Cmyk, false, true));
        assert!(!cms::profiles().iter().any(|p| p.system && p.kind == ProfileKind::Rgb));
        // A setting names it, and an export embeds the file as it is.
        let cms = cms::Cms::new(&ColorSettings { cmyk: "Test Installed Press".into(), ..ColorSettings::default() }).unwrap();
        assert_eq!(cms.settings().cmyk, "Test Installed Press");
        assert_eq!(&*icc_bytes("Test Installed Press").unwrap(), &bytes[..]);

        // A profile loaded under the same name takes its place; removing it lists the installed one again.
        cms::register_icc(&described(cms::GENERIC_CMYK, "Test Installed Press"), None).unwrap();
        let shown: Vec<_> = cms::profiles().into_iter().filter(|p| p.name == "Test Installed Press").collect();
        assert_eq!(shown.len(), 1);
        assert!(!shown[0].system);
        assert!(cms::unregister_icc("Test Installed Press"));
        assert!(cms::profile("Test Installed Press").is_some_and(|p| p.system));

        // A profile in use stays as it was read while the file changes or goes, for conversions and
        // exports alike; from the next start the file that is gone no longer resolves.
        std::fs::write(&file, described(cms::FOGRA52_CMYK, "Test Installed Press")).unwrap();
        rescan();
        assert_eq!(&*icc_bytes("Test Installed Press").unwrap(), &bytes[..]);
        std::fs::remove_file(&file).unwrap();
        rescan();
        assert!(cms::profile("Test Installed Press").is_some_and(|p| p.system));
        assert_eq!(&*icc_bytes("Test Installed Press").unwrap(), &bytes[..]);
        use_folders(vec![f.dir.clone()]);
        assert!(cms::profile("Test Installed Press").is_none());
        assert!(matches!(
            cms::Cms::new(&ColorSettings { cmyk: "Test Installed Press".into(), ..ColorSettings::default() }),
            Err(CmsError::UnknownProfile(_))
        ));
    }

    #[test]
    fn without_folders_nothing_is_listed() {
        let _f = Folders::new("none");
        use_folders(Vec::new());
        assert!(rescan().is_empty());
        assert!(cms::profiles().iter().all(|p| !p.system));
    }
}
