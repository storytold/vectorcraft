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

use std::collections::{HashMap, HashSet};
use std::io::Read;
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
    /// When the folders were last read: `None` before the first time.
    read_at: Option<Instant>,
    seen: HashMap<PathBuf, Seen>,
    listed: Arc<Vec<Installed>>,
    /// How many files have been read and parsed since [`use_folders`].
    parsed: usize,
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
    *st = State { folders, ..State::default() };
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
    let mut st = state();
    if !st.folders.is_empty() && (now || st.read_at.is_none_or(|t| t.elapsed() >= FRESH)) {
        read(&mut st, LIMITS);
    }
    st.listed.clone()
}

/// The listing as last read (read now when it never was), for looking a profile up by name.
fn current() -> Arc<Vec<Installed>> {
    let mut st = state();
    if !st.folders.is_empty() && st.read_at.is_none() {
        read(&mut st, LIMITS);
    }
    st.listed.clone()
}

/// Read the folders: parse the files that are new or changed since the last reading, and list the
/// profiles. A profile already read from its file ([`load`]) stays listed under its name as it was.
fn read(st: &mut State, limits: Limits) {
    let mut files = Vec::new();
    for folder in &st.folders {
        walk(folder, 0, limits, &mut files);
    }
    let mut seen = HashMap::with_capacity(files.len());
    for (path, len, modified) in files {
        let entry = match st.seen.remove(&path) {
            Some(s) if s.0 == len && s.1 == modified => s,
            _ => {
                st.parsed += 1;
                (len, modified, read_one(&path, len, limits.bytes))
            }
        };
        seen.insert(path, entry);
    }
    let kept: Vec<Installed> = loaded().iter().map(|(entry, _)| entry.clone()).collect();
    let mut listed: Vec<Installed> = seen.values().filter_map(|s| s.2.clone()).collect();
    listed.sort_by(by_name);
    let mut names: HashSet<String> = kept.iter().map(|p| p.name.clone()).collect();
    listed.retain(|p| names.insert(p.name.clone()));
    listed.extend(kept);
    listed.sort_by(by_name);
    st.seen = seen;
    st.read_at = Some(Instant::now());
    if *st.listed != listed {
        st.listed = Arc::new(listed);
        super::installed_changed();
    }
}

/// The listing's order: by name ignoring case, then by name, then by file.
fn by_name(a: &Installed, b: &Installed) -> std::cmp::Ordering {
    a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.name.cmp(&b.name)).then_with(|| a.path.cmp(&b.path))
}

/// Add the `.icc` and `.icm` files under `dir` (with their size and modification time) to `files`,
/// down to `limits.depth` levels of subfolders and up to `limits.files` files. A link is followed
/// to a file, never to a folder.
fn walk(dir: &Path, depth: usize, limits: Limits, files: &mut Vec<(PathBuf, u64, Option<SystemTime>)>) {
    if depth > limits.depth || files.len() >= limits.files {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        if files.len() >= limits.files {
            return;
        }
        let path = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            walk(&path, depth + 1, limits, files);
            continue;
        }
        let profile = path.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("icc") || x.eq_ignore_ascii_case("icm"));
        if let Some(m) = std::fs::metadata(&path).ok().filter(|m| profile && m.is_file()) {
            files.push((path, m.len(), m.modified().ok()));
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

/// The profile the file at `path` (`len` bytes) holds, when it is one that is listed.
fn read_one(path: &Path, len: u64, max: u64) -> Option<Installed> {
    if len > max {
        return None;
    }
    let p = IccProfile::from_bytes(None, &read_bytes(path, max).ok()?).ok()?;
    if p.kind == ProfileKind::Gray || !p.device_or_color_space() || !p.usable() {
        return None;
    }
    let name = if p.described() { p.name.clone() } else { path.file_stem()?.to_string_lossy().trim().to_string() };
    (!name.is_empty() && !builtin_name(&name)).then(|| Installed { name, kind: p.kind, path: path.to_path_buf() })
}

/// Whether a built-in profile has the name `name`, now or in an earlier version.
fn builtin_name(name: &str) -> bool {
    canonical_name(name) != name || BUILTIN_RGB.contains(&name) || BUILTIN_CMYK.contains(&name) || name == GRAY
}

/// The installed profile `name`, read from its file the first time and then kept until
/// [`use_folders`]: `None` when none is listed under that name, an error when its file can't be
/// read or no longer holds a profile of the listed kind.
pub(super) fn load(name: &str) -> Option<Result<Arc<IccProfile>, CmsError>> {
    if let Some((_, p)) = loaded().iter().find(|(entry, _)| entry.name == name) {
        return Some(Ok(p.clone()));
    }
    let listed = current();
    let entry = listed.iter().find(|p| p.name == name)?;
    let read = read_bytes(&entry.path, MAX_BYTES).and_then(|b| IccProfile::from_bytes(Some(name.to_string()), &b)).and_then(|p| {
        if p.kind == entry.kind && p.device_or_color_space() && p.usable() {
            Ok(Arc::new(p))
        } else {
            Err(CmsError::BadProfile(format!("{}: no longer the {:?} profile listed", entry.path.display(), entry.kind)))
        }
    });
    let mut l = loaded();
    if let Some((_, p)) = l.iter().find(|(e, _)| e.name == name) {
        return Some(Ok(p.clone()));
    }
    if let Ok(p) = &read {
        l.push((entry.clone(), p.clone()));
    }
    Some(read)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cms::{self, ColorSettings, icc_bytes};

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
