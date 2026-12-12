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
//! until [`use_folders`] (the next start). Later changes or removal do not change those pinned bytes.
//!
//! A folder or file that can't be read is named in [`warnings`]. It is left out of the listing
//! unless it is a file whose profile a setting has already used. The
//! next reading tries unreadable files again. If a listed profile fails to load for a setting, a
//! later use of its name reads the folders again once the listing is 5 seconds old. This continues
//! until the profile loads or [`use_folders`] resets the listing, even if a reading leaves the
//! profile out. [`rescan`] reparses every bounded file, including unchanged invalid files; it does
//! not replace pinned bytes. Frame boundaries retry failed devices before reusing cached pixels.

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

#[derive(Clone, Default)]
struct State {
    discovery_disabled: bool,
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
    /// Reparse failed devices even if a later scan found invalid bytes with unchanged metadata.
    retry_paths: HashMap<String, PathBuf>,
    /// How many times the folders have been read since [`use_folders`].
    readings: u64,
    epoch: u64,
    loaded: Vec<(Installed, Arc<IccProfile>)>,
}

impl State {
    fn pinned(&self, name: &str) -> Option<&Arc<IccProfile>> {
        self.loaded.iter().find(|(entry, _)| entry.name == name).map(|(_, profile)| profile)
    }

    fn stop_discovery(&mut self) {
        if !self.discovery_disabled {
            *self = Self {
                discovery_disabled: true,
                folder_generation: self.folder_generation.wrapping_add(1),
                loaded: std::mem::take(&mut self.loaded),
                ..Self::default()
            };
        }
    }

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

/// Serialize the transition with filesystem I/O already initiated by discovery.
static DISCOVERY_IO: std::sync::RwLock<()> = std::sync::RwLock::new(());

/// Disable OS profile discovery for the rest of this process, including later windows.
/// Already loaded ICC data remains in memory for drawing and export. Call before creating a
/// confined automation session.
pub fn disable_for_process() {
    let _discovery = DISCOVERY_IO.write().unwrap_or_else(|e| e.into_inner());
    let mut st = state();
    if !st.discovery_disabled {
        st.stop_discovery();
        super::installed_changed();
    }
}

pub(super) fn disabled_for_process() -> bool {
    state().discovery_disabled
}

/// Identify a previously pinned profile without discovering or reopening its file.
pub(super) fn pinned_kind(name: &str) -> Option<ProfileKind> {
    state().pinned(name).map(|p| p.kind)
}

/// Whether the current installed catalog names this profile, without discovery or file I/O.
pub(super) fn contains_name(name: &str) -> bool {
    let st = state();
    st.pinned(name).is_some() || st.listed.iter().any(|entry| entry.name == name)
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
    if st.discovery_disabled {
        return;
    }
    *st = State { folders, folder_generation: st.folder_generation.wrapping_add(1), ..State::default() };
    super::installed_changed();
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
    loop {
        let mut snapshot = {
            let st = state();
            if st.folders.is_empty() || (!now && !st.listing_is_stale()) {
                return (st.listed.clone(), st.warnings.clone());
            }
            st.clone()
        };
        {
            let _discovery = DISCOVERY_IO.read().unwrap_or_else(|e| e.into_inner());
            if disabled_for_process() {
                continue;
            }
            read_using(&mut snapshot, LIMITS, now, read_one);
        }
        let mut st = state();
        if st.folder_generation != snapshot.folder_generation || st.epoch != snapshot.epoch {
            continue;
        }
        let changed = now || st.listed != snapshot.listed || st.seen != snapshot.seen || !st.failed.is_empty();
        *st = snapshot;
        st.epoch = st.epoch.wrapping_add(1);
        if changed {
            super::installed_changed();
        }
        return (st.listed.clone(), st.warnings.clone());
    }
}

/// The folders and files the last reading of the folders could not read, each with the error.
/// They are left out of the listing unless a setting has already used the
/// file's profile. A folder that does not exist is not one of them.
pub fn warnings() -> Vec<String> {
    state().warnings.clone()
}

/// Retry failed devices at a frame boundary, before looking up cached artwork or pixels.
/// Fresh errors do no I/O. Successful profiles remain pinned until `use_folders`.
pub fn refresh_failed() {
    let names: Vec<String> = {
        let st = state();
        if !st.listing_is_stale() {
            return;
        }
        st.retry_names.iter().cloned().collect()
    };
    for name in names {
        let _ = load(&name);
    }
}

/// When a canvas should next check for recovery while it would otherwise be idle.
pub fn retry_after() -> Option<Duration> {
    let st = state();
    if st.retry_names.is_empty() {
        return None;
    }
    Some(st.read_at.map_or(FRESH, |last| FRESH.saturating_sub(st.now().saturating_duration_since(last))))
}

/// Read the folders: parse the files that are new or changed since the last reading, and list the
/// profiles. A profile already read from its file ([`load`]) stays listed under its name as it was.
#[cfg(test)]
fn read(st: &mut State, limits: Limits) {
    read_using(st, limits, false, read_one);
}

/// Read the folders with `read_file` giving the profile a file holds. With `open_listed`, every file is
/// reparsed even when its metadata is unchanged, including files previously found invalid.
fn read_using(st: &mut State, limits: Limits, open_listed: bool, read_file: impl Fn(&Path, u64, u64) -> Result<Option<Installed>, String>) {
    let mut files = Vec::new();
    let mut warnings = Vec::new();
    for folder in &st.folders {
        walk(folder, 0, limits, &mut files, &mut warnings);
    }
    let mut seen = HashMap::with_capacity(files.len());
    let retry_paths: HashSet<_> = st.retry_paths.values().collect();
    for (path, len, modified) in files {
        let entry = match st.seen.remove(&path) {
            Some(s) if !open_listed && !retry_paths.contains(&path) && s.0 == len && s.1 == modified => s,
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
    st.failed.clear();
    let kept: Vec<Installed> = st.loaded.iter().map(|(entry, _)| entry.clone()).collect();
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
    Ok(parse_installed(path, &bytes).map(|(entry, _)| entry))
}

/// Parse and validate the same identity for both listing and effective use. Never override the
/// description with the requested name before checking it.
fn parse_installed(path: &Path, bytes: &[u8]) -> Option<(Installed, IccProfile)> {
    let mut p = IccProfile::from_bytes(None, bytes).ok()?;
    if p.kind == ProfileKind::Gray || !p.device_or_color_space() || !p.usable() {
        return None;
    }
    let name = if p.described() {
        p.name.clone()
    } else {
        let stem = path.file_stem()?;
        stem.to_string_lossy().trim().to_string()
    };
    if name.is_empty() || builtin_name(&name) {
        return None;
    }
    p.name = name.clone();
    Some((Installed { name, kind: p.kind, path: path.to_path_buf() }, p))
}

/// Whether a built-in profile has the name `name`, now or in an earlier version.
fn builtin_name(name: &str) -> bool {
    canonical_name(name) != name
        || BUILTIN_RGB.contains(&name)
        || BUILTIN_CMYK.contains(&name)
        || name == GRAY
        || super::document_profile_name(name).is_some()
}

/// The installed profile `name`, read from its file the first time and then kept until
/// [`use_folders`]: `None` when none is listed under that name, an error when its file can't be
/// read or no longer holds a profile of the listed kind. A cached error is given again without
/// reading the file until the next reading. A lookup that previously failed or is absent from the
/// listing refreshes it after [`FRESH`]. Clearing a cached error changes
/// [`super::profiles_generation`] so that conversions made without the profile are made again.
pub(super) fn load(name: &str) -> Option<Result<Arc<IccProfile>, CmsError>> {
    loop {
        let refresh = {
            let st = state();
            !st.folders.is_empty()
                && st.listing_is_stale()
                && st.pinned(name).is_none()
                && (st.retry_names.contains(name) || !st.listed.iter().any(|entry| entry.name == name))
        };
        if refresh {
            listing_and_warnings(false);
        }
        let (entry, folder_generation, epoch) = {
            let mut st = state();
            if let Some(p) = st.pinned(name) {
                return Some(Ok(p.clone()));
            }
            if let Some(e) = st.failed.get(name) {
                return Some(Err(e.clone()));
            }
            let entry = st.listed.iter().find(|p| p.name == name)?.clone();
            if st.retry_names.insert(name.to_string()) {
                st.epoch = st.epoch.wrapping_add(1);
            }
            (entry, st.folder_generation, st.epoch)
        };
        let read = {
            let _discovery = DISCOVERY_IO.read().unwrap_or_else(|e| e.into_inner());
            if disabled_for_process() {
                continue;
            }
            read_bytes(&entry.path, MAX_BYTES).and_then(|b| {
                parse_installed(&entry.path, &b).filter(|(actual, _)| *actual == entry).map(|(_, p)| Arc::new(p)).ok_or_else(|| {
                    CmsError::BadProfile(format!("{}: no longer the {:?} profile listed as {}", entry.path.display(), entry.kind, name))
                })
            })
        };
        #[cfg(test)]
        if tests::RESCAN_AFTER_LOAD_READ.replace(false) {
            rescan();
        }
        #[cfg(test)]
        if let Some(change) = tests::AFTER_LOAD_READ.with(|h| h.borrow_mut().take()) {
            change();
        }
        let mut st = state();
        if st.folder_generation != folder_generation || st.epoch != epoch {
            continue;
        }
        match &read {
            Ok(p) => {
                st.retry_names.remove(name);
                st.retry_paths.remove(name);
                st.loaded.push((entry, p.clone()));
            }
            Err(e) => {
                st.retry_names.insert(name.to_string());
                st.failed.insert(name.to_string(), e.clone());
                st.seen.remove(&entry.path);
                st.retry_paths.insert(name.to_string(), entry.path);
            }
        }
        st.epoch = st.epoch.wrapping_add(1);
        return Some(read);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cms::{self, ColorSettings, icc_bytes};

    std::thread_local! {
        pub(super) static RESCAN_AFTER_LOAD_READ: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        pub(super) static AFTER_LOAD_READ: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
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

    #[test]
    fn opting_out_preserves_pinned_profiles_and_clears_discovery_state() {
        let rgb = described(cms::DISPLAY_P3, "Pinned RGB");
        let cmyk = described(cms::GENERIC_CMYK, "Pinned CMYK");
        let rgb_path = PathBuf::from("rgb.icc");
        let cmyk_path = PathBuf::from("cmyk.icc");
        let (rgb_entry, rgb_profile) = parse_installed(&rgb_path, &rgb).unwrap();
        let (cmyk_entry, cmyk_profile) = parse_installed(&cmyk_path, &cmyk).unwrap();
        let rgb_profile = Arc::new(rgb_profile);
        let cmyk_profile = Arc::new(cmyk_profile);
        let mut state = State {
            folders: vec![PathBuf::from("synthetic")],
            folder_generation: 1,
            listed: Arc::new(vec![rgb_entry.clone(), cmyk_entry.clone()]),
            retry_paths: HashMap::from([("Unresolved RGB".into(), PathBuf::from("unresolved.icc"))]),
            loaded: vec![(rgb_entry, rgb_profile.clone()), (cmyk_entry, cmyk_profile.clone())],
            ..State::default()
        };

        state.stop_discovery();
        state.stop_discovery();

        assert!(state.discovery_disabled);
        assert_eq!(state.folder_generation, 2);
        assert!(state.folders.is_empty());
        assert!(state.listed.is_empty());
        assert!(state.retry_paths.is_empty());
        assert_eq!(state.loaded.len(), 2);
        assert!(Arc::ptr_eq(&state.loaded[0].1, &rgb_profile));
        assert!(Arc::ptr_eq(&state.loaded[1].1, &cmyk_profile));
        assert_eq!(state.pinned("Pinned RGB").map(|p| p.kind), Some(ProfileKind::Rgb));
        assert_eq!(state.pinned("Pinned CMYK").map(|p| p.kind), Some(ProfileKind::Cmyk));
        assert!(state.pinned("Unresolved RGB").is_none());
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
    fn a_new_profile_is_resolved_by_name_after_the_listing_expires() {
        let f = Folders::new("new-by-name");
        use_folders(vec![f.dir.clone()]);
        assert!(list().is_empty());
        set_listing_age(Duration::ZERO);
        let name = "Test New ICC RGB";
        let path = f.dir.join("screen.icc");
        std::fs::write(&path, described(cms::DISPLAY_P3, name)).unwrap();
        assert!(load(name).is_none(), "an unexpired miss does not refresh the listing");
        assert_eq!(state().readings, 1);

        set_listing_age(FRESH);
        let loaded = load(name).expect("a stale miss refreshes the listing by name").unwrap();
        assert_eq!(state().readings, 2);

        std::fs::remove_file(path).unwrap();
        set_listing_age(FRESH);
        assert!(Arc::ptr_eq(&load(name).unwrap().unwrap(), &loaded));
        assert_eq!(state().readings, 2, "a pinned profile needs no refresh");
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
        assert!(load(name).is_none(), "the outdated read is discarded after the scan removes its entry");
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

    #[test]
    fn manual_scan_reparses_unchanged_metadata_including_invalid_content() {
        let f = Folders::new("manual-content");
        let path = f.dir.join("screen.icc");
        let bytes = described(cms::DISPLAY_P3, "Test Manual A");
        let other = described(cms::DISPLAY_P3, "Test Manual B");
        assert_eq!(bytes.len(), other.len());
        std::fs::write(&path, vec![0; bytes.len()]).unwrap();
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        use_folders(vec![f.dir.clone()]);
        assert!(rescan().is_empty());
        let replace = |bytes: &[u8]| {
            std::fs::write(&path, bytes).unwrap();
            std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
        };
        replace(&bytes);
        assert_eq!(names(&rescan()), [("Test Manual A", ProfileKind::Rgb)]);
        replace(&other);
        assert!(matches!(load("Test Manual A"), Some(Err(_))), "a new description cannot be loaded under the stale name");
        assert_eq!(names(&rescan()), [("Test Manual B", ProfileKind::Rgb)]);
        replace(&bytes);
        assert_eq!(names(&rescan()), [("Test Manual A", ProfileKind::Rgb)], "unchanged valid entries are reparsed too");
    }

    #[test]
    fn an_in_flight_success_cannot_restore_a_reset_configuration() {
        let f = Folders::new("reset-during-load");
        let name = "Test Reset RGB";
        let a = f.dir.join("a");
        let b = f.dir.join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let old = described(cms::DISPLAY_P3, name);
        let new = described(cms::PROPHOTO_RGB, name);
        std::fs::write(a.join("screen.icc"), &old).unwrap();
        std::fs::write(b.join("screen.icc"), &new).unwrap();
        use_folders(vec![a]);
        rescan();
        AFTER_LOAD_READ.with(|h| *h.borrow_mut() = Some(Box::new(move || use_folders(vec![b]))));
        let p = load(name).unwrap().unwrap();
        assert_eq!(p.bytes().unwrap(), new);
        assert_eq!(state().loaded.len(), 1);
        assert_eq!(cms::icc_bytes(name).unwrap().as_ref(), new.as_slice());
    }

    #[test]
    fn failed_document_assignment_recovers_at_a_frame_boundary() {
        const CHILD: &str = "VC_COLOR_DOCUMENT_RECOVERY_CHILD";
        const TEST: &str = "cms::installed::tests::failed_document_assignment_recovers_at_a_frame_boundary";
        if std::env::var_os(CHILD).is_none() {
            // The active color context is process-wide, including outside the installed tests.
            let child = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", TEST]).env(CHILD, "1").output().unwrap();
            let stdout = String::from_utf8_lossy(&child.stdout);
            assert!(child.status.success() && stdout.contains("1 passed"), "{stdout}\n{}", String::from_utf8_lossy(&child.stderr));
            return;
        }
        let f = Folders::new("document-recovery");
        let rgb_name = "Test Front Document RGB";
        let cmyk_name = "Test Front Document CMYK";
        let rgb_path = f.dir.join("screen.icc");
        let cmyk_path = f.dir.join("press.icc");
        let rgb_bytes = described(cms::DISPLAY_P3, rgb_name);
        let cmyk_bytes = described(cms::GENERIC_CMYK, cmyk_name);
        std::fs::write(&rgb_path, &rgb_bytes).unwrap();
        std::fs::write(&cmyk_path, &cmyk_bytes).unwrap();
        use_folders(vec![f.dir.clone()]);
        assert_eq!(names(&rescan()), [(cmyk_name, ProfileKind::Cmyk), (rgb_name, ProfileKind::Rgb)]);
        set_listing_age(Duration::ZERO);
        std::fs::remove_file(&rgb_path).unwrap();
        std::fs::remove_file(&cmyk_path).unwrap();

        let working = ColorSettings { cmyk: cms::DEVICE_CMYK.into(), ..ColorSettings::default() };
        cms::set_active(&working).unwrap();
        cms::use_document_profiles(Some(rgb_name), Some(cmyk_name));
        let before = cms::active();
        assert_eq!(before.settings(), &working);
        let rgb = crate::Color::rgb(0.6, 0.3, 0.2);
        let cmyk = crate::Color::cmyk(1.0, 0.0, 0.0, 0.0);
        let fallback_rgb = rgb.to_rgb();
        let fallback_cmyk = cmyk.to_rgb();
        assert_eq!(fallback_rgb, rgb.to_rgb_uncalibrated());
        assert_eq!(fallback_cmyk, cmyk.to_rgb_uncalibrated());

        std::fs::write(&rgb_path, rgb_bytes).unwrap();
        set_listing_age(FRESH);
        refresh_failed();
        let recovered_rgb = rgb.to_rgb();
        assert_ne!(recovered_rgb, fallback_rgb);
        let rgb_context = cms::active();
        assert_eq!(rgb_context.settings().rgb, rgb_name);
        assert_eq!(rgb_context.settings().cmyk, working.cmyk);
        assert_eq!(recovered_rgb, rgb_context.display_rgb(&rgb));

        std::fs::write(&cmyk_path, cmyk_bytes).unwrap();
        rescan();
        RESCAN_AFTER_LOAD_READ.set(true);
        let generation = cms::profiles_generation();
        cms::with_active(before, || {
            assert_eq!(rgb.to_rgb(), fallback_rgb);
            assert_eq!(cmyk.to_rgb(), fallback_cmyk);
        });
        assert_eq!(cms::profiles_generation(), generation);
        let recovered_cmyk = cmyk.to_rgb();
        assert_ne!(recovered_cmyk, fallback_cmyk);
        assert!(cms::profiles_generation() > generation);
        let cmyk_context = cms::active();
        assert_eq!(cmyk_context.settings().cmyk, cmyk_name);
        assert_eq!(recovered_cmyk, cmyk_context.display_rgb(&cmyk));

        cms::use_document_profiles(None, None);
    }

    #[test]
    fn failed_proof_recovers_at_a_frame_boundary_without_an_explicit_scan() {
        let f = Folders::new("proof-redraw");
        let name = "Test Redraw CMYK";
        let path = f.dir.join("press.icc");
        let bytes = described(cms::GENERIC_CMYK, name);
        std::fs::write(&path, &bytes).unwrap();
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        use_folders(vec![f.dir.clone()]);
        rescan();
        std::fs::write(&path, vec![0u8; bytes.len()]).unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
        let c = cms::Cms::new(&ColorSettings::default()).unwrap();
        let proof = cms::ProofSetup { target: cms::ProofTarget::Cmyk(name.into()), ..Default::default() };
        let before = c.proof_lut(&proof);
        assert!(rescan().is_empty());
        let generation = cms::profiles_generation();
        std::fs::write(&path, bytes).unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
        set_listing_age(FRESH);
        refresh_failed();
        assert!(cms::profiles_generation() > generation, "invalidate pixels before looking up the proof table");
        let after = c.proof_lut(&proof);
        assert!(!Arc::ptr_eq(&before, &after));
        assert_ne!(before.apply([1.0, 0.0, 0.0]), after.apply([1.0, 0.0, 0.0]));
    }

    #[test]
    fn a_rescan_during_a_successful_load_retries_the_current_listing() {
        let f = Folders::new("rescan-success");
        let path = f.dir.join("screen.icc");
        let name = "Test Rescan RGB";
        std::fs::write(&path, described(cms::DISPLAY_P3, name)).unwrap();
        use_folders(vec![f.dir.clone()]);
        rescan();
        let new = described(cms::PROPHOTO_RGB, name);
        let replacement = new.clone();
        AFTER_LOAD_READ.with(|h| {
            *h.borrow_mut() = Some(Box::new(move || {
                std::fs::write(path, replacement).unwrap();
                rescan();
            }))
        });
        assert_eq!(load(name).unwrap().unwrap().bytes().unwrap(), new);
    }

    #[test]
    fn an_in_flight_error_cannot_populate_a_reset_state() {
        let f = Folders::new("reset-error");
        let path = f.dir.join("screen.icc");
        let name = "Test Reset Error RGB";
        std::fs::write(&path, described(cms::DISPLAY_P3, name)).unwrap();
        use_folders(vec![f.dir.clone()]);
        rescan();
        std::fs::remove_file(path).unwrap();
        AFTER_LOAD_READ.with(|h| *h.borrow_mut() = Some(Box::new(|| use_folders(Vec::new()))));
        assert!(load(name).is_none());
        let st = state();
        assert!(st.loaded.is_empty() && st.failed.is_empty() && st.retry_names.is_empty());
    }
    #[test]
    fn active_assignments_retry_only_after_the_failed_listing_expires() {
        let f = Folders::new("active-retry");
        let name = "Retry Active RGB";
        let path = f.dir.join("rgb.icc");
        let bytes = described(cms::DISPLAY_P3, name);
        std::fs::write(&path, &bytes).unwrap();
        use_folders(vec![f.dir.clone()]);
        rescan();
        std::fs::remove_file(&path).unwrap();
        cms::set_active(&cms::ColorSettings::default()).unwrap();
        cms::use_document_profiles(Some(name), Some(cms::DEVICE_CMYK));
        assert_eq!(cms::active().settings().rgb, cms::SRGB);
        std::fs::write(&path, b"invalid").unwrap();
        set_listing_age(FRESH + Duration::from_secs(1));
        assert_eq!(cms::active().settings().rgb, cms::SRGB, "a failed retry keeps the working space");
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(cms::active().settings().rgb, cms::SRGB, "a fresh failure remains cached");
        set_listing_age(FRESH + Duration::from_secs(1));
        let sample = [0.3, 0.5, 0.7];
        let expected = cms::Cms::new(&cms::ColorSettings { rgb: cms::DISPLAY_P3.into(), ..Default::default() }).unwrap().rgb_to_srgb(sample);
        assert_eq!(crate::Color::rgb(sample[0], sample[1], sample[2]).to_rgb(), expected, "implicit conversions retry pending assignments too");
        assert_eq!(cms::active().settings().rgb, name, "headless conversion retries without an explicit rescan");
        assert_eq!(cms::active().settings().cmyk, cms::DEVICE_CMYK);
        let new_name = "New Active RGB";
        cms::use_document_profiles(Some(new_name), None);
        assert_eq!(cms::active().settings().rgb, cms::SRGB);
        std::fs::write(f.dir.join("new.icc"), described(cms::DISPLAY_P3, new_name)).unwrap();
        set_listing_age(FRESH + Duration::from_secs(1));
        assert_eq!(cms::active().settings().rgb, new_name, "an assignment absent from the original catalog can recover too");
        cms::set_active(&cms::ColorSettings::default()).unwrap();
        let readings = state().readings;
        set_listing_age(FRESH + Duration::from_secs(1));
        cms::active();
        assert_eq!(state().readings, readings, "contexts without pending assignments keep the fast path");
    }

    #[test]
    fn assignment_selection_restarts_when_a_profile_recovers_during_construction() {
        let f = Folders::new("selection-generation");
        let name = "Recovered Selection RGB";
        let path = f.dir.join("rgb.icc");
        let bytes = described(cms::DISPLAY_P3, name);
        std::fs::write(&path, &bytes).unwrap();
        use_folders(vec![f.dir.clone()]);
        rescan();
        std::fs::remove_file(&path).unwrap();
        cms::set_active(&cms::ColorSettings::default()).unwrap();
        let mut repaired = false;
        let context = cms::document_context_selecting(Some(name), Some(cms::DEVICE_CMYK), || {
            if !repaired {
                repaired = true;
                std::fs::write(&path, &bytes).unwrap();
                rescan();
            }
        });
        assert_eq!(context.settings().rgb, name, "retry the requested name instead of the selected fallback");
        assert_eq!(context.settings().cmyk, cms::DEVICE_CMYK);
        assert_eq!(context.generation, cms::profiles_generation());
        assert_eq!(cms::document_context(Some("Unavailable RGB"), Some(cms::DEVICE_CMYK)).settings().rgb, cms::SRGB);
        cms::set_active(&cms::ColorSettings::default()).unwrap();
    }

    #[test]
    fn carried_profiles_live_only_while_an_owner_or_context_needs_them() {
        let _f = Folders::new("carried-lifetime");
        let name = "Carried Lifetime RGB";
        let bytes = described(cms::DISPLAY_P3, name);
        assert!(cms::register_document_icc(b"invalid", name).is_err());
        let (info, owner) = cms::register_document_icc(&bytes, name).unwrap();
        let owner = owner.unwrap();
        assert!(!cms::unregister_icc(&info.name), "live carried registrations belong to their owners");
        let (_, duplicate) = cms::register_document_icc(&bytes, name).unwrap();
        let other_bytes = described(cms::WIDE_GAMUT_RGB, name);
        let different = cms::register_document_icc(&other_bytes, name);
        assert!(different.is_ok(), "different carried bytes keep independent identities");
        let (other, other_owner) = different.unwrap();
        assert_ne!(info.name, other.name);
        assert_eq!(cms::icc_bytes(&other.name).unwrap().as_ref(), other_bytes);
        assert!(cms::register_document_icc(&bytes, &other.name).is_err(), "an identity cannot name different carried bytes");
        drop(other_owner);
        assert!(cms::profile(&other.name).is_none());
        let snapshot = owner.clone();
        drop(owner);
        drop(snapshot);
        assert_eq!(cms::icc_bytes(&info.name).unwrap().as_ref(), bytes, "a second registration owns the same bytes");
        let context = cms::for_document(Some(&info.name), None);
        assert_eq!(context.settings().rgb, info.name);
        drop(duplicate);
        assert!(cms::profile(&info.name).is_some(), "a live context owns its source profile");
        drop(context);
        assert!(cms::profile(&info.name).is_none(), "the registry does not own carried bytes");
        assert!(cms::icc_bytes(&info.name).is_err());
        assert!(!cms::unregister_icc(&info.name), "expired registry entries are not registered profiles");
    }

    #[test]
    fn carried_profile_release_invalidates_proof_tables_after_the_last_snapshot() {
        let _f = Folders::new("carried-proof-release");
        let name = "Expired Proof Device RGB";
        let bytes = described(cms::DISPLAY_P3, name);
        let (_, owner) = cms::register_document_icc(&bytes, name).unwrap();
        let snapshot = owner.clone();
        let context = cms::Cms::default();
        let proof = cms::ProofSetup { target: cms::ProofTarget::Rgb(name.into()), preserve_numbers: true, ..Default::default() };
        let before = context.proof_lut(&proof);
        drop(owner);
        assert!(Arc::ptr_eq(&before, &context.proof_lut(&proof)), "a live snapshot keeps the same device");
        let gray = cms::icc_bytes(cms::GRAY).unwrap();
        assert!(cms::register_document_icc(&gray, "Invalid Carried RGB").is_err());
        assert!(Arc::ptr_eq(&before, &context.proof_lut(&proof)), "a rejected profile does not invalidate the device");
        drop(snapshot);
        assert!(cms::profile(name).is_none(), "numeric tables do not keep profile bytes alive");
        let after = context.proof_lut(&proof);
        assert!(!Arc::ptr_eq(&before, &after), "the expired device invalidates cached proof tables");
        assert_ne!(before.apply([0.3, 0.5, 0.7]), after.apply([0.3, 0.5, 0.7]));
    }

    #[test]
    fn carried_profiles_stay_separate_from_an_unreadable_installed_name() {
        let f = Folders::new("carried-unreadable-name");
        let name = "Unavailable Installed RGB";
        let path = f.dir.join("rgb.icc");
        std::fs::write(&path, described(cms::DISPLAY_P3, name)).unwrap();
        use_folders(vec![f.dir.clone()]);
        rescan();
        set_listing_age(Duration::ZERO);
        std::fs::remove_file(&path).unwrap();
        let bytes = described(cms::WIDE_GAMUT_RGB, name);
        let (info, owner) = cms::register_document_icc(&bytes, name).unwrap();
        assert_ne!(info.name, name, "a listed but unreadable installed name stays separate");
        assert!(cms::profile(name).unwrap().system);
        assert!(cms::validate_profile(name, ProfileKind::Rgb).is_err());
        assert_eq!(cms::icc_bytes(&info.name).unwrap().as_ref(), bytes);
        drop(owner);
        assert!(cms::profile(&info.name).is_none());
    }
}
