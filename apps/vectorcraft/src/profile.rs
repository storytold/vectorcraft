//! Native profile paths. Isolated profiles never migrate preferences from a user's old profile.
//!
//! In order:
//! 0. The profile root a nightly launch selected ([`install_data_root`]): the Launcher's private
//!    folder, which every one of the app's settings, logs, recovery copies, plug-ins, caches and
//!    single-instance records then follows, with no legacy migration.
//! 1. `VECTORCRAFT_CONFIG_DIR`, when set (tests, agents, custom setups).
//! 2. **Portable mode** (#1366), as in PhotoCraft: a marker file ([`PORTABLE_MARKERS`]) in the
//!    install folder puts the settings in `VectorCraftData` beside it, so a portable copy leaves
//!    nothing in `%APPDATA%`. The install folder is the executable's; on macOS the one holding
//!    `VectorCraft.app` (nothing is written inside a signed bundle), for an AppImage the one holding
//!    the `.AppImage` file (`$APPIMAGE`; the executable runs from a read-only mount). The Windows
//!    portable zip ships with `portable.txt`; the MSI doesn't. When `VectorCraftData` is created
//!    or has nothing saved in it yet, the settings in the user's profile are copied into it, so a
//!    portable zip that gains the marker keeps its users' settings. A later start copies what is left,
//!    without replacing anything saved since. If the folder can't be written (read-only medium,
//!    Program Files), a warning is logged and the platform folder is used. A portable copy never
//!    reads the old DrawCraft profile, and a run without preferences (`VECTORCRAFT_NO_PREFS`) never
//!    looks for the marker.
//! 3. The platform convention.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use vectorcraft_engine::cmd::recovery::FolderStore;

/// Files in the install folder that switch on portable mode (either one; contents are ignored).
pub const PORTABLE_MARKERS: [&str; 2] = ["portable.txt", "VectorCraft.portable"];
/// The settings folder created in the install folder in portable mode.
pub const PORTABLE_DATA_DIR: &str = "VectorCraftData";

/// The profile root this process was launched with, if any: a nightly launch's private folder.
static DATA_ROOT: OnceLock<PathBuf> = OnceLock::new();

/// Makes `root` this process's settings folder and everything under it, once, before anything reads
/// a path. The desktop calls it from `prepare_launch` with the root it validated; the command line
/// tool never does, so it keeps resolving the user's own folder.
// The desktop installs it from `prepare_launch`; `vectorcraft-cli` includes this file and never does.
#[allow(dead_code)]
pub(crate) fn install_data_root(root: PathBuf) -> Result<(), String> {
    if !root.is_absolute() {
        return Err("the data root must be absolute".to_string());
    }
    DATA_ROOT.set(root).map_err(|_| "the data root was already installed".to_string())
}

/// The installed profile root, if this launch has one.
pub(crate) fn data_root() -> Option<&'static Path> {
    DATA_ROOT.get().map(PathBuf::as_path)
}

/// The settings folder of VectorCraft, or of DrawCraft (`legacy`).
pub fn prefs_dir(legacy: bool) -> Option<PathBuf> {
    prefs_dir_with(std::env::consts::OS, legacy, |key| std::env::var_os(key), portable_dir, data_root())
}

/// `portable` is the portable settings folder, if any: only asked for when neither the launch's
/// profile nor an override is set and preferences are in use.
fn prefs_dir_with(
    os: &str,
    legacy: bool,
    env: impl Fn(&str) -> Option<OsString>,
    portable: impl FnOnce() -> Option<PathBuf>,
    root: Option<&Path>,
) -> Option<PathBuf> {
    // A nightly launch's private profile wins over everything, and a run of DrawCraft's legacy
    // folder is never read into it.
    if let Some(root) = root {
        return (!legacy).then(|| root.to_path_buf());
    }
    if let Some(root) = env("VECTORCRAFT_CONFIG_DIR") {
        // Never fall back to DrawCraft's real profile when the isolated file does not exist.
        return (!legacy && !root.is_empty()).then(|| PathBuf::from(root));
    }
    // A run without preferences reads and writes nothing, so it must not create the portable folder.
    if env("VECTORCRAFT_NO_PREFS").is_none()
        && let Some(dir) = portable()
    {
        // A portable copy is self-contained: DrawCraft's old profile is not read into it.
        return (!legacy).then_some(dir);
    }
    platform_dir(os, legacy, &env)
}

/// The platform's settings folder of VectorCraft when [`prefs_dir`] selected it for this launch.
/// `None` under a nightly profile, a `VECTORCRAFT_CONFIG_DIR` override or a portable copy, even when
/// that folder is the platform's.
// The desktop's window placement asks for it; `vectorcraft-cli` includes this file and never does.
#[allow(dead_code)]
pub(crate) fn selected_platform_prefs_dir() -> Option<PathBuf> {
    selected_platform_dir_with(std::env::consts::OS, |key| std::env::var_os(key), portable_dir, data_root())
}

/// [`selected_platform_prefs_dir`] with [`prefs_dir_with`]'s inputs.
fn selected_platform_dir_with(
    os: &str,
    env: impl Fn(&str) -> Option<OsString>,
    portable: impl FnOnce() -> Option<PathBuf>,
    root: Option<&Path>,
) -> Option<PathBuf> {
    if root.is_some() || env("VECTORCRAFT_CONFIG_DIR").is_some() {
        return None;
    }
    if env("VECTORCRAFT_NO_PREFS").is_none() && portable().is_some() {
        return None;
    }
    platform_dir(os, false, &env)
}

/// The folder for what VectorCraft can make again on this computer: the settings folder when a
/// nightly profile, `VECTORCRAFT_CONFIG_DIR` or a portable copy chose it, else the platform's cache
/// folder (`~/Library/Caches/VectorCraft` on macOS, `%LOCALAPPDATA%\VectorCraft` on Windows,
/// `$XDG_CACHE_HOME/vectorcraft` or `~/.cache/vectorcraft` elsewhere), which does not follow the user
/// to other computers as `%APPDATA%` can. None in a run without preferences (`VECTORCRAFT_NO_PREFS`),
/// which keeps nothing.
pub(crate) fn cache_dir() -> Option<PathBuf> {
    cache_dir_with(std::env::consts::OS, |key| std::env::var_os(key), portable_dir, data_root())
}

/// [`cache_dir`] with [`prefs_dir_with`]'s inputs.
fn cache_dir_with(os: &str, env: impl Fn(&str) -> Option<OsString>, portable: impl Fn() -> Option<PathBuf>, root: Option<&Path>) -> Option<PathBuf> {
    if env("VECTORCRAFT_NO_PREFS").is_some() {
        return None;
    }
    let settings = prefs_dir_with(os, false, &env, &portable, root);
    if settings.is_some() && selected_platform_dir_with(os, &env, &portable, root).is_none() {
        return settings;
    }
    // An override set to nothing keeps nothing, as in `prefs_dir_with`.
    if env("VECTORCRAFT_CONFIG_DIR").is_some() {
        return None;
    }
    platform_cache_dir(os, &env)
}

/// The platform's cache folder of VectorCraft. A path without a root in a variable is not used:
/// the folder would be inside the one the program was started in.
fn platform_cache_dir(os: &str, env: &impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let rooted = |key: &str| env(key).map(PathBuf::from).filter(|path| path.has_root());
    match os {
        "macos" => rooted("HOME").map(|home| home.join("Library/Caches/VectorCraft")),
        "windows" => rooted("LOCALAPPDATA").map(|local| local.join("VectorCraft")),
        _ => rooted("XDG_CACHE_HOME").or_else(|| rooted("HOME").map(|home| home.join(".cache"))).map(|cache| cache.join("vectorcraft")),
    }
}

/// The platform's settings folder of VectorCraft, or of DrawCraft (`legacy`).
fn platform_dir(os: &str, legacy: bool, env: &impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let (name, lower) = if legacy { ("DrawCraft", "drawcraft") } else { ("VectorCraft", "vectorcraft") };
    match os {
        "macos" => env("HOME").map(|p| PathBuf::from(p).join("Library/Application Support").join(name)),
        "windows" => env("APPDATA").map(|p| PathBuf::from(p).join(name)),
        _ => env("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| env("HOME").map(|p| PathBuf::from(p).join(".config"))).map(|p| p.join(lower)),
    }
}

/// The portable settings folder of this copy, looked for once per process (it probes the disk, and
/// the settings path is asked for many times).
fn portable_dir() -> Option<PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let os = std::env::consts::OS;
        let env = |key: &str| std::env::var_os(key);
        let install = install_dir(os, &std::env::current_exe().ok()?, &env)?;
        portable_dir_in(&install, platform_dir(os, false, &env).as_deref()).unwrap_or_else(|warning| {
            // Only the log: `eprintln!` panics when standard error is a closed pipe, and the logger
            // keeps early records for the log file.
            log::warn!("{warning}");
            None
        })
    })
    .clone()
}

/// The folder the user sees the app in, where the portable marker is looked for: the executable's;
/// on macOS the one holding `VectorCraft.app` when the executable sits in its `Contents/MacOS` (a
/// signed bundle is never written into); on Linux the one holding the `.AppImage` file when
/// `$APPIMAGE` names it (the executable itself runs from a read-only mount).
fn install_dir(os: &str, exe: &Path, env: &impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let exe_dir = exe.parent()?;
    let dir = match os {
        "macos" => app_bundle_parent(exe_dir).unwrap_or(exe_dir).to_path_buf(),
        "windows" => exe_dir.to_path_buf(),
        _ => {
            let appimage = env("APPIMAGE").map(PathBuf::from);
            let beside = appimage.as_deref().and_then(Path::parent).filter(|p| !p.as_os_str().is_empty());
            beside.unwrap_or(exe_dir).to_path_buf()
        }
    };
    Some(dir)
}

/// The folder holding `X.app` when `exe_dir` is `X.app/Contents/MacOS`.
fn app_bundle_parent(exe_dir: &Path) -> Option<&Path> {
    let contents = exe_dir.parent().filter(|_| exe_dir.file_name() == Some("MacOS".as_ref()))?;
    let bundle = contents.parent().filter(|_| contents.file_name() == Some("Contents".as_ref()))?;
    bundle.extension().filter(|ext| *ext == "app").and(bundle.parent())
}

/// `<install_dir>/VectorCraftData` when a portable marker sits in `install_dir`, created if missing;
/// `None` without a marker, and the warning to log when there is one but that folder can't be
/// written. When the folder is created or has nothing saved in it yet, the settings in `previous`
/// (the user's profile folder, when it exists) are copied into it, so a portable zip that gains the
/// marker keeps its users' settings. `previous` is never changed. What can't be copied is logged
/// and recorded. A later start retries the recorded files and keeps any files the portable copy
/// has saved in the meantime. While another start is copying, this one copies nothing.
fn portable_dir_in(install_dir: &Path, previous: Option<&Path>) -> Result<Option<PathBuf>, String> {
    portable_dir_copying(install_dir, previous, &|from, to| std::fs::copy(from, to))
}

/// [`portable_dir_in`] with the function that copies one file.
fn portable_dir_copying(install_dir: &Path, previous: Option<&Path>, copy: &CopyFile<'_>) -> Result<Option<PathBuf>, String> {
    let Some(marker) = PORTABLE_MARKERS.iter().map(|m| install_dir.join(m)).find(|p| p.is_file()) else { return Ok(None) };
    let data = install_dir.join(PORTABLE_DATA_DIR);
    let previous = previous.filter(|p| p.is_dir());
    let ready = ensure_writable(&data).and_then(|()| previous.map_or(Ok(None), |previous| begin_copy(previous, &data)));
    let lock = ready.map_err(|e| {
        format!(
            "portable mode ({} found) but {} isn't writable ({e}); settings are kept in the user's settings folder instead",
            marker.display(),
            data.display()
        )
    })?;
    if let (Some(previous), Some(lock)) = (previous, lock) {
        copy_settings(previous, &data, copy, &lock);
    }
    Ok(Some(data))
}

/// How the name of the file that [`ensure_writable`] writes starts; the process id follows.
const WRITE_PROBE: &str = ".write-test-";

/// Create `dir` and prove a file can be written in it (a folder can exist yet be read-only). The
/// nightly profile validator wires this same probe in ([`crate::profile_root`]).
pub(crate) fn ensure_writable(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let probe = dir.join(format!("{WRITE_PROBE}{}", std::process::id()));
    std::fs::write(&probe, b"")?;
    // A leftover probe is harmless; don't give up portable mode over it.
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

/// The folder in `VectorCraftData` that exists while settings are still to be copied into it, with
/// the [`COPY_RECORD`].
const COPY_DIR: &str = ".settings-copy";
/// The file in [`COPY_DIR`] that says what is still to be copied ([`write_copy_record`]).
const COPY_RECORD: &str = "pending.json";
/// The file in `VectorCraftData` that a start holds locked while it copies ([`CopyLock`]), empty
/// until the first copy is over. It is beside [`COPY_DIR`] and never removed: two starts could each
/// lock a file of this name if one removed it.
const COPY_LOCK: &str = ".settings-copy.lock";
/// The name of a file while it is being copied, in the folder it is copied into, so that the rename
/// to its own name stays on one volume. Only the start that holds the [`CopyLock`] uses it.
const COPY_PART: &str = ".settings-copy.part";
/// The longest [`COPY_RECORD`] that is written or read.
const MAX_COPY_RECORD: u64 = 4 * 1024 * 1024;

/// The file in the settings folder that says how later launches find the running app (`single_instance`).
pub(crate) const INSTANCE_FILE: &str = "instance.json";
/// The file in the settings folder that a launch holds locked while it looks for a running app and
/// becomes the one that later launches find (`single_instance`).
pub(crate) const INSTANCE_LOCK: &str = "instance.lock";
/// The folder in the settings folder for the Data Recovery copies, unless the `recoveryFolder` preference names another one.
pub(crate) const RECOVERY_DIR: &str = "Data Recovery";
/// The file that a running app holds locked in the folder of its Data Recovery copies.
const AREA_LOCK: &str = ".lock";
/// The file that marks such a folder (`vectorcraft_engine::cmd::recovery`).
const AREA_MARK: &str = ".vectorcraft-recovery-area";

/// Whether `name`, in the settings folder itself, is a file about the app that is running there:
/// [`INSTANCE_FILE`], the temporary file `instance.<process id>.tmp` it is written to first, or
/// [`INSTANCE_LOCK`].
fn of_running_app(name: &std::ffi::OsStr) -> bool {
    let temporary = |name: &str| {
        name.strip_prefix("instance.")
            .and_then(|rest| rest.strip_suffix(".tmp"))
            .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
    };
    name == INSTANCE_FILE || name == INSTANCE_LOCK || name.to_str().is_some_and(temporary)
}

/// Whether a running app holds the [`AREA_LOCK`] of the folder `entry` of the settings folder `from`: the Data Recovery
/// copies in it are of documents that are open there, or a crash left them and that app looks at them for a moment, which
/// the lock doesn't tell. Such a folder has the [`AREA_MARK`], or it is in the
/// [`RECOVERY_DIR`] and has an area's name ([`FolderStore::area_name`]): versions before the mark made areas with the lock
/// file alone. Any other folder is not held, and neither is one whose lock file is missing or can't be tried.
fn held_by_running_app(from: &Path, entry: &Path) -> bool {
    let folder = from.join(entry);
    let is_file = |name: &str| matches!(look_up(&folder.join(name)), Ok(Some(found)) if found.is_file());
    let named =
        || entry.parent() == Some(Path::new(RECOVERY_DIR)) && entry.file_name().and_then(|name| name.to_str()).is_some_and(FolderStore::area_name);
    if !(is_file(AREA_MARK) || named()) || !is_file(AREA_LOCK) {
        return false;
    }
    let Ok(file) = std::fs::File::open(folder.join(AREA_LOCK)) else { return false };
    // A shared lock can't be had while the app holds its own. An exclusive one needs a file that is open for writing on a
    // Linux network drive.
    match file.try_lock_shared() {
        Ok(()) => {
            // Also when a child process that is just starting still has a copy of the file's handle.
            let _ = file.unlock();
            false
        }
        Err(e) => matches!(e, std::fs::TryLockError::WouldBlock),
    }
}

/// Whether nothing has been saved in `data` and no copy into it is over or recorded: it isn't there,
/// or a start ended before it had recorded what to copy. [`INSTANCE_LOCK`], which each start makes and
/// leaves there, is not a setting.
fn unused(data: &Path) -> bool {
    let entries = match std::fs::read_dir(data) {
        Ok(entries) => entries,
        Err(e) => return e.kind() == std::io::ErrorKind::NotFound,
    };
    entries.into_iter().all(|entry| {
        entry.is_ok_and(|entry| {
            let name = entry.file_name();
            if name == COPY_DIR {
                matches!(look_up(&entry.path().join(COPY_RECORD)), Ok(None))
            } else if name == COPY_LOCK {
                !std::fs::metadata(entry.path()).is_ok_and(|found| found.is_file() && found.len() > 0)
            } else {
                name == INSTANCE_LOCK || name.to_string_lossy().starts_with(WRITE_PROBE)
            }
        })
    })
}

/// The right to copy settings into a data folder, from reading its record until that is updated:
/// a start with an older list could otherwise bring back what the user has deleted since another
/// start copied it.
struct CopyLock(std::fs::File);

impl CopyLock {
    /// Lock `data`'s [`COPY_LOCK`]; `None` when another start holds it.
    fn take(data: &Path) -> std::io::Result<Option<Self>> {
        let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(data.join(COPY_LOCK))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self(file))),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(e)) => Err(e),
        }
    }

    /// Note in the file that the first copy is over, so that no later start takes the folder for an
    /// [`unused`] one when every setting was skipped or has been deleted.
    fn first_copy_over(&self) -> std::io::Result<()> {
        use std::io::Write as _;
        (&self.0).write_all(b"copied\n")
    }
}

impl Drop for CopyLock {
    /// Unlocks also when a child process that is just starting still has a copy of the file's handle.
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Take the lock to copy what `data` still lacks of `previous`, all of it when nothing has been
/// saved in `data` yet; `None` when there is nothing to copy now or another start is copying. Fails
/// when a first copy can't be locked or recorded.
fn begin_copy(previous: &Path, data: &Path) -> std::io::Result<Option<CopyLock>> {
    let first_start = unused(data);
    if !first_start && matches!(look_up(&data.join(COPY_DIR).join(COPY_RECORD)), Ok(None)) {
        return Ok(None);
    }
    let lock = match CopyLock::take(data) {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            log::info!("portable mode: another start is copying the settings to {}", data.display());
            return Ok(None);
        }
        Err(e) if first_start => return Err(e),
        Err(e) => {
            log::warn!("portable mode: the settings left to copy to {} can't be locked: {e}", data.display());
            return Ok(None);
        }
    };
    // Looked at again: another start may have copied everything before this one had the lock.
    if unused(data) {
        // Recorded before the copy, so a copy that is cut short goes on at the next start.
        write_copy_record(data, previous, None)?;
    }
    Ok(Some(lock))
}

/// Copy into `data` what its record lists of the settings in `previous`. What can't be copied is
/// logged and recorded for the next start. `copy` copies one file ([`std::fs::copy`]). The caller
/// holds the `lock` until this returns.
fn copy_settings(previous: &Path, data: &Path, copy: &CopyFile<'_>, lock: &CopyLock) {
    let only = match read_copy_record(data, previous) {
        Ok(Some(pending)) => pending.0,
        Ok(None) => return,
        Err(e) => {
            log::warn!("portable mode: the settings left to copy can't be read in {}: {e}", data.display());
            return;
        }
    };
    let copied = copy_dir(previous, data, only.as_deref(), copy);
    match &copied.first {
        None if copied.again.is_empty() => log::info!("portable mode: copied the settings from {} to {}", previous.display(), data.display()),
        None => log::info!(
            "portable mode: copied the settings from {} to {}, without the Data Recovery copies that a running app holds ({}), which the next start looks at again",
            previous.display(),
            data.display(),
            copied.again.len()
        ),
        Some(why) => log::warn!(
            "portable mode: the settings in {} were only partly copied to {}: {} skipped, the first because {why}; {} to be tried again at the next start",
            previous.display(),
            data.display(),
            copied.skipped,
            copied.again.len()
        ),
    }
    let noted = lock.first_copy_over();
    if let Err(e) = &noted {
        log::warn!("portable mode: the end of the first copy can't be noted in {}: {e}", data.display());
    }
    if let Err(e) = record_copied(previous, data, &copied.again, noted.is_ok()) {
        log::warn!("portable mode: the record of the settings left to copy can't be updated in {}: {e}", data.display());
    }
}

/// Record what a copy has `left` for a later start. When the lock file doesn't tell that the first
/// copy is over (`noted`), a record with an empty list does, so that no later start takes a folder
/// for an [`unused`] one after the user has deleted everything in it.
fn record_copied(previous: &Path, data: &Path, left: &[PathBuf], noted: bool) -> std::io::Result<()> {
    let write = |left: &[PathBuf]| write_copy_record(data, previous, Some(left));
    if !noted && left.is_empty() {
        return write(left).or_else(|_| remove_copy_record(data));
    }
    update_copy_record(left, write, || remove_copy_record(data))
}

/// Make the record list only what is `left`, or `remove` it when nothing is. When one fails the
/// other is tried: with the old record still there, the next start would copy again what the user
/// has deleted from the portable copy. Without a record, what is left is not tried again.
fn update_copy_record(
    left: &[PathBuf],
    write: impl FnOnce(&[PathBuf]) -> std::io::Result<()>,
    remove: impl FnOnce() -> std::io::Result<()>,
) -> std::io::Result<()> {
    if left.is_empty() {
        return remove().or_else(|_| write(left));
    }
    write(left).or_else(|e| {
        remove()?;
        log::warn!("portable mode: {} settings that were not copied will not be tried again", left.len());
        Err(e)
    })
}

/// Remove [`COPY_DIR`] from `data`, the record in it first.
fn remove_copy_record(data: &Path) -> std::io::Result<()> {
    let gone = |removed: std::io::Result<()>| removed.or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) });
    let dir = data.join(COPY_DIR);
    gone(std::fs::remove_file(dir.join(COPY_RECORD)))?;
    gone(std::fs::remove_dir_all(dir))
}

/// What a [`COPY_RECORD`] lists: paths in the previous settings folder, or `None` for all of it.
#[derive(Debug, PartialEq)]
struct Pending(Option<Vec<PathBuf>>);

/// Record in `data` that `entries` of `previous` (`None`: everything in it) are still to be copied.
/// Paths that aren't Unicode are left out, and so are those that make the record longer than
/// [`MAX_COPY_RECORD`], which is logged: recording everything instead would bring back what the user
/// has deleted from the portable copy.
fn write_copy_record(data: &Path, previous: &Path, entries: Option<&[PathBuf]>) -> std::io::Result<()> {
    let made = made_at(previous);
    let record = |entries: Option<Vec<&str>>| serde_json::json!({ "from": previous.to_string_lossy(), "made": made, "entries": entries }).to_string();
    let mut length = record(Some(Vec::new())).len() as u64;
    let mut too_many = 0_usize;
    let listed = entries.map(|entries| {
        let mut listed = Vec::new();
        for path in entries.iter().filter_map(|path| path.to_str()) {
            // The path as JSON text and the comma after it.
            let with_path = length + serde_json::Value::from(path).to_string().len() as u64 + 1;
            if with_path > MAX_COPY_RECORD {
                too_many += 1;
            } else {
                length = with_path;
                listed.push(path);
            }
        }
        listed
    });
    if too_many > 0 {
        log::warn!("portable mode: {too_many} settings that were not copied don't fit in the record and will not be tried again");
    }
    let text = record(listed);
    let dir = data.join(COPY_DIR);
    private_dir(&dir)?;
    vectorcraft_format::write_atomic(&dir.join(COPY_RECORD), text.as_bytes())
}

/// When folder `dir` was made, in milliseconds since 1970, where the system keeps that. It tells the
/// settings folders of two computers apart when their users have the same name; without it the path
/// alone does.
fn made_at(dir: &Path) -> Option<u64> {
    let made = std::fs::metadata(dir).and_then(|found| found.created()).ok()?;
    u64::try_from(made.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis()).ok()
}

/// What an earlier start left to copy from `previous` into `data`; `None` when nothing is, or when
/// it is left in another settings folder (the portable copy is on another computer now).
fn read_copy_record(data: &Path, previous: &Path) -> Result<Option<Pending>, String> {
    use std::io::Read as _;
    let file = match std::fs::File::open(data.join(COPY_DIR).join(COPY_RECORD)) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let mut text = String::new();
    file.take(MAX_COPY_RECORD + 1).read_to_string(&mut text).map_err(|e| e.to_string())?;
    if text.len() as u64 > MAX_COPY_RECORD {
        return Err(format!("{COPY_RECORD} is longer than {MAX_COPY_RECORD} bytes"));
    }
    let record: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("{COPY_RECORD}: {e}"))?;
    let from = record.get("from").and_then(serde_json::Value::as_str).ok_or_else(|| format!("{COPY_RECORD} has no `from`"))?;
    let made = match record.get("made") {
        None | Some(serde_json::Value::Null) => None,
        Some(made) => Some(made.as_u64().ok_or_else(|| format!("{COPY_RECORD} has an invalid `made`"))?),
    };
    if from != previous.to_string_lossy() || made != made_at(previous) {
        return Ok(None);
    }
    let entries = match record.get("entries") {
        Some(serde_json::Value::Null) => return Ok(Some(Pending(None))),
        Some(serde_json::Value::Array(entries)) => entries,
        _ => return Err(format!("{COPY_RECORD} has no list of `entries`")),
    };
    // Only names inside the folder: the record can't lead out of it.
    let inside = |path: &Path| path.components().all(|part| matches!(part, std::path::Component::Normal(_)));
    let paths: Option<Vec<PathBuf>> =
        entries.iter().map(|entry| entry.as_str().filter(|name| !name.contains('\0')).map(PathBuf::from).filter(|path| inside(path))).collect();
    let paths = paths.ok_or_else(|| format!("{COPY_RECORD} lists something other than paths in the folder"))?;
    // An empty path means the source root could not be listed.
    if paths.iter().any(|path| path.as_os_str().is_empty()) {
        return Ok(Some(Pending(None)));
    }
    Ok(Some(Pending(Some(paths))))
}

/// Copies one file to a path where there is none, as [`std::fs::copy`] does.
type CopyFile<'a> = dyn Fn(&Path, &Path) -> std::io::Result<u64> + 'a;

/// Copy the contents of `from` (`only` these paths in it, when given) into `to` (which exists),
/// going on past entries that can't be copied. A file that `to` has already stays as it is.
fn copy_dir(from: &Path, to: &Path, only: Option<&[PathBuf]>, copy: &CopyFile<'_>) -> SettingsCopy {
    let mut run = CopyRun { from, to, copy, done: SettingsCopy::default() };
    match only {
        None => {
            run.remove_parts();
            run.contents(Path::new(""));
        }
        Some(entries) => run.left(entries),
    }
    run.done
}

/// How a [`copy_dir`] went.
#[derive(Default)]
struct SettingsCopy {
    /// How many entries were skipped.
    skipped: usize,
    /// Why the first one was.
    first: Option<String>,
    /// The entries that a later start may be able to copy: skipped ones, and what a running app holds
    /// ([`held_by_running_app`]).
    again: Vec<PathBuf>,
}

/// Why an entry isn't copied.
#[derive(Debug)]
enum Skip {
    /// It may work later: a locked file, a full disk.
    Now(std::io::Error),
    /// It won't: the entry can't be copied as it is, or isn't there anymore.
    Always(String),
}

impl From<std::io::Error> for Skip {
    fn from(e: std::io::Error) -> Self {
        Self::Now(e)
    }
}

/// `path` looked up without following a link there; `None` when there is nothing.
fn look_up(path: &Path) -> std::io::Result<Option<std::fs::Metadata>> {
    match std::fs::symlink_metadata(path) {
        Ok(found) => Ok(Some(found)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Rename the file `staged` to `dst` with `rename_no_replace`, or leave it when the portable copy has
/// saved a file there in the meantime. Where the system (FreeBSD) or the volume (a network folder) has
/// no such rename, `link` gives the file `dst` as a second name, which fails when that is taken, and
/// the caller removes the first one. A volume with neither doesn't get the file: a copy straight to
/// `dst` that is cut short could not be told from a file that the portable copy saved.
fn place_new(
    staged: &Path,
    dst: &Path,
    rename_no_replace: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
    link: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), Skip> {
    use std::io::ErrorKind;
    let renamed = rename_no_replace(staged, dst);
    // Linux reports a volume without it as an invalid argument.
    let linked = matches!(&renamed, Err(e) if matches!(e.kind(), ErrorKind::Unsupported | ErrorKind::InvalidInput));
    match if linked { link(staged, dst) } else { renamed } {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(e) if linked && e.kind() == ErrorKind::Unsupported => {
            Err(Skip::Always(format!("the volume has neither a rename that keeps an existing file nor hard links ({e})")))
        }
        // Linux reports some volumes without links like a folder or a sandbox that refuses one: that is tried again.
        Err(e) => Err(e.into()),
    }
}

/// The folders that `entry`, a path in the settings folder, is in there, the innermost first.
fn folders_of(entry: &Path) -> impl Iterator<Item = &Path> {
    entry.ancestors().skip(1).filter(|folder| !folder.as_os_str().is_empty())
}

/// A [`copy_dir`] at work. Entries are named by their path in `from`.
struct CopyRun<'a> {
    from: &'a Path,
    to: &'a Path,
    copy: &'a CopyFile<'a>,
    done: SettingsCopy,
}

impl CopyRun<'_> {
    /// Leaves `entry` to a later start. The record holds text: a path that isn't Unicode has this one try.
    fn leave(&mut self, entry: &Path) {
        if entry.to_str().is_some() {
            self.done.again.push(entry.to_path_buf());
        }
    }

    fn skip(&mut self, entry: &Path, why: Skip) {
        let why = match why {
            Skip::Now(e) => {
                self.leave(entry);
                e.to_string()
            }
            Skip::Always(why) => why,
        };
        self.done.skipped += 1;
        self.done.first.get_or_insert_with(|| format!("{}: {why}", self.from.join(entry).display()));
    }

    /// Copies everything in `folder`, which `to` has.
    fn contents(&mut self, folder: &Path) {
        self.remove_part(folder);
        match std::fs::read_dir(self.from.join(folder)) {
            Ok(entries) => self.listed(folder, entries.map(|entry| entry.map(|entry| entry.file_name()))),
            Err(e) => self.skip(folder, e.into()),
        }
    }

    /// Copies the entries `names` of `folder`. Nothing is copied when the list breaks off: the whole
    /// folder is then left for a later start, which must not find files in it that were copied and
    /// that the user has deleted since. The files of a copy into the source itself are left out, and
    /// so are those of an app that is running there ([`of_running_app`]).
    fn listed(&mut self, folder: &Path, names: impl Iterator<Item = std::io::Result<OsString>>) {
        let names: Vec<OsString> = match names.collect() {
            Ok(names) => names,
            Err(e) => return self.skip(folder, e.into()),
        };
        let at_root = folder.as_os_str().is_empty();
        for name in names {
            let of_a_copy = name == COPY_PART || (at_root && (name == COPY_DIR || name == COPY_LOCK));
            if !of_a_copy && !(at_root && of_running_app(&name)) {
                self.entry(&folder.join(name));
            }
        }
    }

    fn entry(&mut self, entry: &Path) {
        let copied = match look_up(&self.from.join(entry)) {
            Ok(Some(found)) if found.is_dir() => self.folder(entry),
            Ok(Some(_)) => self.file(entry),
            Ok(None) => Err(Skip::Always("it isn't there anymore".into())),
            Err(e) => Err(e.into()),
        };
        if let Err(why) = copied {
            self.skip(entry, why);
        }
    }

    /// The copy keeps the folder's permissions (a private recovery folder stays private):
    /// owner-only while it fills, then the source's. A folder of Data Recovery copies that a running
    /// app holds is left to a later start: the copy would offer documents that are open there.
    fn folder(&mut self, entry: &Path) -> Result<(), Skip> {
        if held_by_running_app(self.from, entry) {
            self.leave(entry);
            return Ok(());
        }
        let dst = self.to.join(entry);
        Self::copy_folder_exists(&dst)?;
        private_dir(&dst)?;
        let before = self.done.again.len();
        self.contents(entry);
        // With something left to copy into it, the folder stays writable.
        if self.done.again.len() == before { self.keep_permissions(entry) } else { Ok(()) }
    }

    fn keep_permissions(&self, folder: &Path) -> Result<(), Skip> {
        // Only restore permissions on folders that still exist and stay inside the copy.
        if !matches!(Self::in_folders(self.to, folder), Ok(true)) {
            return Ok(());
        }
        std::fs::metadata(self.from.join(folder))
            .and_then(|source| std::fs::set_permissions(self.to.join(folder), source.permissions()))
            .map_err(|e| Skip::Always(format!("its permissions could not be kept: {e}")))
    }

    fn copy_folder_exists(path: &Path) -> Result<bool, Skip> {
        match look_up(path)? {
            None => Ok(false),
            Some(_) if path.is_dir() => Ok(true),
            Some(_) => Err(Skip::Always("a file has the folder's name in the copy".into())),
        }
    }

    fn check_left_folders(&self, folder: &Path) -> Result<(), Skip> {
        if !Self::in_folders(self.from, folder)? {
            return Err(Skip::Always("its folder isn't one anymore".into()));
        }
        let mut path = self.to.to_path_buf();
        for component in folder.components() {
            path.push(component.as_os_str());
            if !Self::copy_folder_exists(&path)? {
                break;
            }
        }
        Ok(())
    }

    /// Copies the `entries` an earlier start left. A folder with nothing left to copy into it then
    /// gets its source's permissions. The files about an app that is running in the source are left
    /// out, and the Data Recovery copies that such an app holds are left again, as in a first copy.
    fn left(&mut self, entries: &[PathBuf]) {
        for entry in entries {
            let folder = entry.parent().unwrap_or(Path::new(""));
            self.remove_part(folder);
            if of_running_app(entry.as_os_str()) {
                continue;
            }
            if folders_of(entry).any(|folder| held_by_running_app(self.from, folder)) {
                self.leave(entry);
                continue;
            }
            match self.check_left_folders(folder) {
                Ok(()) => self.entry(entry),
                Err(why) => self.skip(entry, why),
            }
        }
        let waiting: BTreeSet<PathBuf> = self.done.again.iter().flat_map(|entry| folders_of(entry)).map(Path::to_path_buf).collect();
        let filled: BTreeSet<&Path> = entries.iter().flat_map(|entry| folders_of(entry)).filter(|folder| !waiting.contains(*folder)).collect();
        for folder in filled {
            if self.from.join(folder).is_dir()
                && let Err(why) = self.keep_permissions(folder)
            {
                self.skip(folder, why);
            }
        }
    }

    /// Whether every component of the relative `folder` under `root` is a directory without
    /// following links.
    fn in_folders(root: &Path, folder: &Path) -> std::io::Result<bool> {
        let mut path = root.to_path_buf();
        for component in folder.components() {
            path.push(component.as_os_str());
            if !look_up(&path)?.is_some_and(|found| found.is_dir()) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Remove the [`COPY_PART`] of every folder of the copy, also of one that the source has no
    /// longer. Links to folders are not followed.
    fn remove_parts(&self) {
        let mut folders = vec![PathBuf::new()];
        while let Some(folder) = folders.pop() {
            self.remove_part(&folder);
            let Ok(entries) = std::fs::read_dir(self.to.join(&folder)) else { continue };
            let inside = entries.flatten().filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()));
            folders.extend(inside.map(|entry| folder.join(entry.file_name())));
        }
    }

    /// Remove the [`COPY_PART`] in `folder` of the copy: that of a file that failed, or that a start
    /// left which ended while it was copying. Best effort: nothing reads it as a setting.
    fn remove_part(&self, folder: &Path) {
        let part = self.to.join(folder).join(COPY_PART);
        // Some Windows volumes (FAT, exFAT) remove no read-only file: the copy of one gets the
        // permissions of the lock file, which can be written.
        if std::fs::remove_file(&part).is_err_and(|e| cfg!(windows) && e.kind() == std::io::ErrorKind::PermissionDenied) {
            let _ = std::fs::metadata(self.to.join(COPY_LOCK))
                .and_then(|lock| std::fs::set_permissions(&part, lock.permissions()))
                .and_then(|()| std::fs::remove_file(&part));
        }
    }

    /// A symbolic link is copied as what it points to, or skipped when that isn't a file. The file
    /// is copied to the [`COPY_PART`] in its folder and then put in place ([`place_new`]), so a copy
    /// that is cut short never passes for a setting that the portable copy has saved.
    fn file(&self, entry: &Path) -> Result<(), Skip> {
        let (src, dst) = (self.from.join(entry), self.to.join(entry));
        if look_up(&dst)?.is_some() {
            return Ok(());
        }
        match std::fs::metadata(&src) {
            Ok(found) if found.is_file() => {}
            Ok(_) => return Err(Skip::Always("it isn't a file".into())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Skip::Always("the link leads nowhere".into())),
            Err(e) => return Err(e.into()),
        }
        let folder = entry.parent().unwrap_or(Path::new(""));
        private_dir(&self.to.join(folder))?;
        let staged = self.to.join(folder).join(COPY_PART);
        // One that could not be removed can be a second name of a setting that is in place.
        if look_up(&staged)?.is_some() {
            return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists).into());
        }
        let copied = (self.copy)(&src, &staged).map_err(Skip::from);
        let link = |staged: &Path, dst: &Path| std::fs::hard_link(staged, dst);
        let placed = copied.and_then(|_| place_new(&staged, &dst, vectorcraft_format::rename_no_replace, link));
        // Gone already when it was renamed.
        self.remove_part(folder);
        placed
    }
}

/// Make folder `dir`, owner-only on Unix.
fn private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDir(tempfile::TempDir);

    impl std::ops::Deref for TestDir {
        type Target = Path;

        fn deref(&self) -> &Self::Target {
            self.0.path()
        }
    }

    impl AsRef<Path> for TestDir {
        fn as_ref(&self) -> &Path {
            self.0.path()
        }
    }

    fn environment(key: &str) -> Option<OsString> {
        match key {
            "HOME" => Some("/user".into()),
            "APPDATA" => Some("/roaming".into()),
            "XDG_CONFIG_HOME" => Some("/xdg-config".into()),
            _ => None,
        }
    }

    /// No portable marker in the install folder.
    fn installed() -> Option<PathBuf> {
        None
    }

    #[test]
    fn isolated_profile_has_no_legacy_fallback_on_any_platform() {
        for os in ["macos", "windows", "linux"] {
            let env = |key: &str| {
                if key == "VECTORCRAFT_CONFIG_DIR" { Some("/isolated".into()) } else { environment(key) }
            };
            assert_eq!(prefs_dir_with(os, false, env, installed, None), Some("/isolated".into()));
            assert_eq!(prefs_dir_with(os, true, env, installed, None), None);
        }
    }

    #[test]
    fn only_a_launch_that_selected_the_platform_folder_reports_it() {
        let platform = "/user/Library/Application Support/VectorCraft";
        assert_eq!(selected_platform_dir_with("macos", environment, installed, None), Some(platform.into()));
        // An override that names the platform's own folder is still an override.
        let env = |key: &str| if key == "VECTORCRAFT_CONFIG_DIR" { Some(platform.into()) } else { environment(key) };
        assert_eq!(selected_platform_dir_with("macos", env, installed, None), None);
        let portable = || Some(PathBuf::from("/usb/VectorCraft/VectorCraftData"));
        assert_eq!(selected_platform_dir_with("macos", environment, portable, None), None);
        assert_eq!(selected_platform_dir_with("macos", environment, installed, Some(Path::new(platform))), None);
    }

    #[test]
    fn empty_override_does_not_fall_back_to_user_files() {
        let env = |key: &str| if key == "VECTORCRAFT_CONFIG_DIR" { Some(OsString::new()) } else { environment(key) };
        assert_eq!(prefs_dir_with("macos", false, env, installed, None), None);
        assert_eq!(prefs_dir_with("macos", true, env, installed, None), None);
    }

    #[test]
    fn unset_override_keeps_platform_paths_and_legacy_migration() {
        assert_eq!(prefs_dir_with("macos", false, environment, installed, None), Some("/user/Library/Application Support/VectorCraft".into()));
        assert_eq!(prefs_dir_with("macos", true, environment, installed, None), Some("/user/Library/Application Support/DrawCraft".into()));
        assert_eq!(prefs_dir_with("windows", false, environment, installed, None), Some("/roaming/VectorCraft".into()));
        assert_eq!(prefs_dir_with("linux", false, environment, installed, None), Some("/xdg-config/vectorcraft".into()));
        assert_eq!(
            prefs_dir_with("linux", true, |key| if key == "HOME" { environment(key) } else { None }, installed, None),
            Some("/user/.config/drawcraft".into())
        );
    }

    #[test]
    fn portable_mode_keeps_the_settings_beside_the_executable_and_skips_the_drawcraft_profile() {
        let portable = || Some(PathBuf::from("/usb/VectorCraft/VectorCraftData"));
        for os in ["macos", "windows", "linux"] {
            assert_eq!(prefs_dir_with(os, false, environment, portable, None), Some("/usb/VectorCraft/VectorCraftData".into()), "{os}");
            // A portable copy is self-contained: the one-time read of DrawCraft's old settings is skipped.
            assert_eq!(prefs_dir_with(os, true, environment, portable, None), None, "{os}");
        }
    }

    #[test]
    fn the_config_dir_override_wins_over_portable_mode_without_probing_it() {
        let env = |key: &str| if key == "VECTORCRAFT_CONFIG_DIR" { Some("/isolated".into()) } else { environment(key) };
        let portable = || -> Option<PathBuf> { panic!("the portable folder is not looked for under VECTORCRAFT_CONFIG_DIR") };
        assert_eq!(prefs_dir_with("windows", false, env, portable, None), Some("/isolated".into()));
        assert_eq!(prefs_dir_with("windows", true, env, portable, None), None);
    }

    #[test]
    fn a_run_without_preferences_never_looks_for_the_portable_folder() {
        let env = |key: &str| if key == "VECTORCRAFT_NO_PREFS" { Some("1".into()) } else { environment(key) };
        let portable = || -> Option<PathBuf> { panic!("the portable folder is not looked for under VECTORCRAFT_NO_PREFS") };
        assert_eq!(prefs_dir_with("windows", false, env, portable, None), Some("/roaming/VectorCraft".into()));
        assert_eq!(prefs_dir_with("windows", true, env, portable, None), Some("/roaming/DrawCraft".into()));
    }

    /// `%APPDATA%` can follow the user to other computers, so an installed copy's caches are in the
    /// platform's cache folder.
    #[test]
    fn an_installed_copy_keeps_its_caches_in_the_platforms_cache_folder() {
        let env = |key: &str| match key {
            "LOCALAPPDATA" => Some("/local".into()),
            "XDG_CACHE_HOME" => Some("/xdg-cache".into()),
            _ => environment(key),
        };
        assert_eq!(cache_dir_with("macos", env, installed, None), Some("/user/Library/Caches/VectorCraft".into()));
        assert_eq!(cache_dir_with("windows", env, installed, None), Some("/local/VectorCraft".into()));
        assert_eq!(cache_dir_with("linux", env, installed, None), Some("/xdg-cache/vectorcraft".into()));
        assert_eq!(cache_dir_with("linux", environment, installed, None), Some("/user/.cache/vectorcraft".into()));
        // A relative path is not used, and without `%LOCALAPPDATA%` there is no folder.
        let relative = |key: &str| if key == "XDG_CACHE_HOME" { Some("cache".into()) } else { environment(key) };
        assert_eq!(cache_dir_with("linux", relative, installed, None), Some("/user/.cache/vectorcraft".into()));
        assert_eq!(cache_dir_with("windows", environment, installed, None), None);
    }

    #[test]
    fn caches_follow_a_settings_folder_of_the_copys_own() {
        let portable = || Some(PathBuf::from("/usb/VectorCraft/VectorCraftData"));
        let isolated = |key: &str| if key == "VECTORCRAFT_CONFIG_DIR" { Some("/isolated".into()) } else { environment(key) };
        for os in ["macos", "windows", "linux"] {
            assert_eq!(cache_dir_with(os, environment, portable, None), Some("/usb/VectorCraft/VectorCraftData".into()), "{os}");
            assert_eq!(cache_dir_with(os, isolated, installed, None), Some("/isolated".into()), "{os}");
            assert_eq!(cache_dir_with(os, environment, installed, Some(Path::new("/nightly"))), Some("/nightly".into()), "{os}");
        }
    }

    #[test]
    fn a_run_that_keeps_nothing_has_no_cache_folder() {
        let set = |name: &'static str, value: &'static str| move |key: &str| if key == name { Some(value.into()) } else { environment(key) };
        let portable = || -> Option<PathBuf> { panic!("the portable folder is not looked for") };
        assert_eq!(cache_dir_with("linux", set("VECTORCRAFT_NO_PREFS", "1"), portable, None), None);
        assert_eq!(cache_dir_with("linux", set("VECTORCRAFT_CONFIG_DIR", ""), portable, None), None);
    }

    #[test]
    fn on_macos_the_marker_is_looked_for_beside_the_app_bundle() {
        let bundled = Path::new("/Apps/VectorCraft.app/Contents/MacOS/vectorcraft");
        assert_eq!(install_dir("macos", bundled, &environment), Some("/Apps".into()));
        // A bare executable (the CLI zip) and other platforms: the executable's own folder.
        assert_eq!(install_dir("macos", Path::new("/Apps/vectorcraft-cli"), &environment), Some("/Apps".into()));
        assert_eq!(install_dir("windows", bundled, &environment), Some("/Apps/VectorCraft.app/Contents/MacOS".into()));
        assert_eq!(install_dir("linux", bundled, &environment), Some("/Apps/VectorCraft.app/Contents/MacOS".into()));
    }

    #[test]
    fn an_appimage_looks_for_the_marker_beside_the_appimage_file() {
        let mounted = Path::new("/tmp/.mount_vc/usr/bin/vectorcraft");
        let appimage = |key: &str| if key == "APPIMAGE" { Some("/home/user/Apps/VectorCraft.AppImage".into()) } else { environment(key) };
        assert_eq!(install_dir("linux", mounted, &appimage), Some("/home/user/Apps".into()));
        assert_eq!(install_dir("linux", mounted, &environment), Some("/tmp/.mount_vc/usr/bin".into()));
        let empty = |key: &str| if key == "APPIMAGE" { Some(OsString::new()) } else { environment(key) };
        assert_eq!(install_dir("linux", mounted, &empty), Some("/tmp/.mount_vc/usr/bin".into()));
        // The variable means nothing on other platforms.
        assert_eq!(install_dir("windows", mounted, &appimage), Some("/tmp/.mount_vc/usr/bin".into()));
        assert_eq!(install_dir("macos", mounted, &appimage), Some("/tmp/.mount_vc/usr/bin".into()));
    }

    fn temp(tag: &str) -> TestDir {
        TestDir(tempfile::Builder::new().prefix(&format!("vectorcraft-profile-{tag}-")).tempdir().unwrap())
    }

    #[test]
    fn either_marker_beside_the_executable_makes_a_writable_data_folder() {
        for marker in PORTABLE_MARKERS {
            let exe = temp("portable");
            std::fs::write(exe.join(marker), b"").unwrap();
            let dir = portable_dir_in(&exe, None).unwrap().unwrap();
            assert_eq!(dir, exe.join(PORTABLE_DATA_DIR), "{marker}");
            assert!(dir.is_dir(), "the data folder is created");
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "the write probe is removed");
            let _ = std::fs::remove_dir_all(&exe);
        }
    }

    #[test]
    fn a_fake_app_bundle_keeps_the_marker_and_the_data_outside_the_bundle() {
        let folder = temp("bundle");
        let exe = folder.join("VectorCraft.app/Contents/MacOS/vectorcraft");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(folder.join("portable.txt"), b"").unwrap();
        let install = install_dir("macos", &exe, &environment).unwrap();
        assert_eq!(portable_dir_in(&install, None), Ok(Some(folder.join(PORTABLE_DATA_DIR))));
        assert!(!exe.parent().unwrap().join(PORTABLE_DATA_DIR).exists(), "nothing is written inside the bundle");
        // A marker dropped inside the bundle is not looked at.
        std::fs::remove_file(folder.join("portable.txt")).unwrap();
        std::fs::write(exe.parent().unwrap().join("portable.txt"), b"").unwrap();
        let _ = std::fs::remove_dir_all(folder.join(PORTABLE_DATA_DIR));
        assert_eq!(portable_dir_in(&install, None), Ok(None));
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn an_unwritable_portable_folder_is_reported_instead_of_used() {
        let exe = temp("unwritable");
        std::fs::write(exe.join("portable.txt"), b"").unwrap();
        // A file where the data folder should go: it can't be created, on every platform.
        std::fs::write(exe.join(PORTABLE_DATA_DIR), b"in the way").unwrap();
        let warning = portable_dir_in(&exe, None).unwrap_err();
        assert!(warning.contains("portable") && warning.contains(PORTABLE_DATA_DIR), "{warning}");
        let _ = std::fs::remove_dir_all(&exe);
    }

    #[test]
    fn the_first_start_copies_the_user_profile_into_the_data_folder_once() {
        let exe = temp("upgrade");
        std::fs::write(exe.join("portable.txt"), b"").unwrap();
        let previous = temp("previous-profile");
        std::fs::write(previous.join("ui.json"), b"{\"theme\":\"dark\"}").unwrap();
        std::fs::create_dir_all(previous.join("Swatches/Mine")).unwrap();
        std::fs::write(previous.join("Swatches/Mine/warm.ase"), b"ase").unwrap();

        let data = portable_dir_in(&exe, Some(&previous)).unwrap().unwrap();
        assert_eq!(data, exe.join(PORTABLE_DATA_DIR));
        assert_eq!(std::fs::read(data.join("ui.json")).unwrap(), b"{\"theme\":\"dark\"}", "the settings file is copied");
        assert_eq!(std::fs::read(data.join("Swatches/Mine/warm.ase")).unwrap(), b"ase", "nested folders are copied");
        assert_eq!(std::fs::read(previous.join("ui.json")).unwrap(), b"{\"theme\":\"dark\"}", "the source is left as it is");
        assert!(previous.join("Swatches/Mine/warm.ase").is_file(), "the source is left as it is");

        // A second start finds the folder and copies nothing, whatever changed on either side.
        std::fs::write(data.join("ui.json"), b"{\"theme\":\"light\"}").unwrap();
        std::fs::write(previous.join("ui.json"), b"{\"theme\":\"newer\"}").unwrap();
        std::fs::write(previous.join("later.txt"), b"").unwrap();
        assert_eq!(portable_dir_in(&exe, Some(&previous)), Ok(Some(data.clone())));
        assert_eq!(std::fs::read(data.join("ui.json")).unwrap(), b"{\"theme\":\"light\"}", "the portable settings are not overwritten");
        assert!(!data.join("later.txt").exists(), "nothing is copied after the first start");
        assert!(!data.join(COPY_DIR).exists(), "a whole copy leaves no record");

        let _ = std::fs::remove_dir_all(&exe);
        let _ = std::fs::remove_dir_all(&previous);
    }

    fn plain_copy(from: &Path, to: &Path) -> std::io::Result<u64> {
        std::fs::copy(from, to)
    }

    #[test]
    fn a_full_copy_leaves_out_the_source_copy_state() {
        let exe = temp("copy-state-install");
        let previous = temp("copy-state-source");
        let state = previous.join(COPY_DIR);
        std::fs::write(exe.join("portable.txt"), b"").unwrap();
        write_copy_record(&previous, &exe, None).unwrap();
        std::fs::create_dir(previous.join("Swatches")).unwrap();
        for part in [COPY_LOCK.into(), COPY_PART.into(), Path::new("Swatches").join(COPY_PART)] {
            std::fs::write(previous.join(part), b"unfinished").unwrap();
        }
        std::fs::write(previous.join("ui.json"), b"previous").unwrap();

        let data = portable_dir_copying(&exe, Some(&previous), &|from, to| {
            assert_eq!(from, previous.join("ui.json"));
            plain_copy(from, to)
        })
        .unwrap()
        .unwrap();
        assert_eq!(std::fs::read(data.join("ui.json")).unwrap(), b"previous");
        assert!(!data.join(COPY_DIR).exists());
        assert!(state.join(COPY_RECORD).is_file());
    }

    #[test]
    fn a_copy_leaves_out_what_belongs_to_an_app_running_in_the_source() {
        let exe = temp("running-install");
        let previous = temp("running-source");
        std::fs::write(exe.join("portable.txt"), b"").unwrap();
        let (running, crashed) = (previous.join("Data Recovery/20-1"), previous.join("Data Recovery/10-1"));
        for area in [&running, &crashed] {
            std::fs::create_dir_all(area).unwrap();
            std::fs::write(area.join(AREA_LOCK), b"").unwrap();
            std::fs::write(area.join(AREA_MARK), b"").unwrap();
            std::fs::write(area.join("art.json"), b"copy").unwrap();
        }
        for name in [INSTANCE_FILE, INSTANCE_LOCK, "instance.4711.tmp", "instance.notes.tmp", "ui.json"] {
            std::fs::write(previous.join(name), b"previous").unwrap();
        }
        std::fs::create_dir(previous.join("Scripts")).unwrap();
        std::fs::write(previous.join("Scripts").join(INSTANCE_FILE), b"previous").unwrap();
        let held = std::fs::File::open(running.join(AREA_LOCK)).unwrap();
        held.try_lock().unwrap();
        // Another start that looks at the same time is no running app.
        let looks = std::fs::File::open(crashed.join(AREA_LOCK)).unwrap();
        looks.try_lock_shared().unwrap();
        // Another program's lock says nothing about Data Recovery.
        std::fs::write(previous.join("Scripts").join(AREA_LOCK), b"").unwrap();
        let other = std::fs::File::open(previous.join("Scripts").join(AREA_LOCK)).unwrap();
        other.try_lock_shared().unwrap();

        let data = portable_dir_in(&exe, Some(&previous)).unwrap().unwrap();
        let there = |names: &[&str]| -> Vec<bool> { names.iter().map(|name| data.join(name).exists()).collect() };
        let apps_own = [INSTANCE_FILE, INSTANCE_LOCK, "instance.4711.tmp", "Data Recovery/20-1"];
        assert_eq!(there(&apps_own), [false; 4]);
        // The user's own files stay, and so do the copies that an app which is gone left.
        assert_eq!(there(&["ui.json", "instance.notes.tmp", "Scripts/instance.json", "Data Recovery/10-1/art.json"]), [true; 4]);
        let left = |entry: &str| assert_eq!(read_copy_record(&data, &previous), Ok(Some(Pending(Some(vec![entry.into()])))), "{entry}");
        left("Data Recovery/20-1");

        // A start that goes on with a recorded list leaves the same files out. Only what the app holds stays in the list.
        std::fs::write(previous.join("late.json"), b"previous").unwrap();
        for entry in ["Data Recovery/20-1/art.json", "Data Recovery/20-1"] {
            let recorded = [INSTANCE_FILE, INSTANCE_LOCK, "instance.4711.tmp", entry, "late.json"].map(PathBuf::from);
            write_copy_record(&data, &previous, Some(&recorded)).unwrap();
            portable_dir_in(&exe, Some(&previous)).unwrap();
            assert_eq!(there(&apps_own), [false; 4], "{entry}");
            left(entry);
        }
        assert_eq!(std::fs::read(data.join("late.json")).unwrap(), b"previous");
        looks.unlock().unwrap();
        held.unlock().unwrap();
    }

    /// An app that lists the copies of a crash locks their folder for that moment. A start at that moment leaves the folder,
    /// and the next one copies it.
    #[test]
    fn a_later_start_copies_the_recovery_copies_that_another_app_looked_at() {
        let exe = temp("looked-at-install");
        let previous = temp("looked-at-source");
        std::fs::write(exe.join("portable.txt"), b"").unwrap();
        let area = previous.join("Data Recovery/10-1");
        std::fs::create_dir_all(&area).unwrap();
        for name in [AREA_LOCK, AREA_MARK, "art.json"] {
            std::fs::write(area.join(name), b"copy").unwrap();
        }
        let looks = std::fs::File::open(area.join(AREA_LOCK)).unwrap();
        looks.try_lock().unwrap();
        let data = portable_dir_in(&exe, Some(&previous)).unwrap().unwrap();
        assert!(!data.join("Data Recovery/10-1").exists());
        looks.unlock().unwrap();

        portable_dir_in(&exe, Some(&previous)).unwrap();
        assert_eq!(std::fs::read(data.join("Data Recovery/10-1/art.json")).unwrap(), b"copy");
        assert!(!data.join(COPY_DIR).exists(), "nothing is left for a later start");
    }

    /// An area of a version that made no mark is held by its lock alone. Another folder with a locked file of that name is
    /// not, also when it is named like an area, so it is copied.
    #[test]
    fn a_running_app_holds_its_recovery_area_with_and_without_the_mark() {
        let root = temp("held-areas");
        // (the folder, with the mark, with the lock file, the file is locked, the folder is held)
        for (name, mark, lock, locked, held) in [
            ("Data Recovery/20-1", true, true, true, true),
            ("Data Recovery/21-1", false, true, true, true),
            ("Other Copies/20-1", true, true, true, true),
            ("Scripts", false, true, true, false),
            ("Scripts/2026-12", false, true, true, false),
            ("Scripts/Data Recovery/20-1", false, true, true, false),
            ("Data Recovery/2026-Art", false, true, true, false),
            ("Data Recovery/22-1", false, true, false, false),
            ("Data Recovery/23-1", true, true, false, false),
            ("Data Recovery/24-1", false, false, false, false),
        ] {
            let folder = root.join(name);
            std::fs::create_dir_all(&folder).unwrap();
            for (file, there) in [(AREA_MARK, mark), (AREA_LOCK, lock)] {
                if there {
                    std::fs::write(folder.join(file), b"").unwrap();
                }
            }
            let holder = locked.then(|| std::fs::File::open(folder.join(AREA_LOCK)).unwrap());
            if let Some(file) = &holder {
                file.try_lock().unwrap();
            }
            assert_eq!(held_by_running_app(&root, Path::new(name)), held, "{name}");
            if let Some(file) = &holder {
                file.unlock().unwrap();
            }
        }
    }

    /// Copies a file, except one whose name starts with `locked`: another program holds it open.
    fn copy_but_locked(from: &Path, to: &Path) -> std::io::Result<u64> {
        let locked = from.file_name().is_some_and(|name| name.to_string_lossy().starts_with("locked"));
        if locked { Err(std::io::ErrorKind::PermissionDenied.into()) } else { std::fs::copy(from, to) }
    }

    /// A portable copy whose first start could not copy the `locked` files of a user profile → its
    /// install folder, the profile and the data folder.
    fn partly_copied() -> (TestDir, TestDir, PathBuf) {
        let exe = temp("retry");
        std::fs::write(exe.join("portable.txt"), b"").unwrap();
        let previous = temp("retry-profile");
        std::fs::create_dir(previous.join("Swatches")).unwrap();
        for name in ["ui.json", "locked.json", "locked-too.json", "Swatches/locked.ase", "Swatches/warm.ase"] {
            std::fs::write(previous.join(name), b"previous").unwrap();
        }
        let data = portable_dir_copying(&exe, Some(&previous), &copy_but_locked).unwrap().unwrap();
        assert_eq!(std::fs::read(data.join("ui.json")).unwrap(), b"previous");
        assert_eq!(std::fs::read(data.join("Swatches/warm.ase")).unwrap(), b"previous");
        for name in ["locked.json", "locked-too.json", "Swatches/locked.ase"] {
            assert!(!data.join(name).exists(), "{name}");
        }
        (exe, previous, data)
    }

    #[test]
    fn a_later_start_copies_what_the_first_one_could_not_and_replaces_nothing() {
        let (exe, previous, data) = partly_copied();
        // The portable copy saves its own settings, and removes a swatch library it was given.
        std::fs::write(data.join("ui.json"), b"portable").unwrap();
        std::fs::write(data.join("locked-too.json"), b"portable").unwrap();
        std::fs::remove_file(data.join("Swatches/warm.ase")).unwrap();
        std::fs::write(previous.join("later.txt"), b"").unwrap();

        // Still locked at the second start, free at the third.
        portable_dir_copying(&exe, Some(&previous), &copy_but_locked).unwrap();
        assert!(!data.join("locked.json").exists());
        portable_dir_in(&exe, Some(&previous)).unwrap();
        assert_eq!(std::fs::read(data.join("locked.json")).unwrap(), b"previous");
        assert_eq!(std::fs::read(data.join("Swatches/locked.ase")).unwrap(), b"previous");
        assert_eq!(std::fs::read(data.join("ui.json")).unwrap(), b"portable");
        assert_eq!(std::fs::read(data.join("locked-too.json")).unwrap(), b"portable", "a newer portable file stays");
        assert!(!data.join("Swatches/warm.ase").exists(), "a file that was copied and then removed stays removed");
        assert!(!data.join("later.txt").exists(), "only what was left is copied");
        assert!(!data.join(COPY_DIR).exists(), "nothing is left to copy");
        assert_eq!(std::fs::read(previous.join("locked-too.json")).unwrap(), b"previous", "the source is left as it is");
    }

    #[test]
    fn a_first_copy_that_was_cut_short_goes_on_at_the_next_start() {
        let (exe, previous, data) = partly_copied();
        // What the disk holds when the program ends during the first copy.
        write_copy_record(&data, &previous, None).unwrap();
        let parts = [data.join(COPY_PART), data.join("Swatches").join(COPY_PART)];
        for part in &parts {
            std::fs::write(part, b"prev").unwrap();
        }
        portable_dir_in(&exe, Some(&previous)).unwrap();
        assert_eq!(std::fs::read(data.join("locked.json")).unwrap(), b"previous");
        for part in &parts {
            assert!(!part.exists(), "{}", part.display());
        }
        assert!(!data.join(COPY_DIR).exists());
    }

    #[test]
    fn a_file_left_unfinished_goes_and_a_saved_part_of_the_old_one_stays() {
        let (exe, previous, data) = partly_copied();
        // What a later start leaves that ended while it was copying.
        let parts = [data.join(COPY_PART), data.join("Swatches").join(COPY_PART)];
        for part in &parts {
            std::fs::write(part, b"previous").unwrap();
        }
        // The copy of a read-only file is read-only.
        let mut permissions = std::fs::metadata(&parts[0]).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&parts[0], permissions).unwrap();
        // The portable copy then saves a shorter version of one file, and the old profile loses the other.
        std::fs::write(data.join("locked.json"), b"prev").unwrap();
        std::fs::remove_dir_all(previous.join("Swatches")).unwrap();

        portable_dir_in(&exe, Some(&previous)).unwrap();
        assert_eq!(std::fs::read(data.join("locked.json")).unwrap(), b"prev");
        assert_eq!(std::fs::read(data.join("locked-too.json")).unwrap(), b"previous");
        assert!(!data.join("Swatches/locked.ase").exists());
        for part in &parts {
            assert!(!part.exists(), "{}", part.display());
        }
        assert!(!data.join(COPY_DIR).exists());
    }

    #[test]
    fn a_start_during_another_ones_copy_copies_nothing() {
        let (exe, previous, data) = partly_copied();
        let first = temp("two-starts");
        std::fs::write(first.join("portable.txt"), b"").unwrap();
        // A later start, and a first one: a second start could copy what the first one can't.
        for install in [&exe, &first] {
            let copy = |from: &Path, to: &Path| {
                portable_dir_in(install, Some(&previous)).unwrap();
                copy_but_locked(from, to)
            };
            let data = portable_dir_copying(install, Some(&previous), &copy).unwrap().unwrap();
            assert_eq!(std::fs::read(data.join("ui.json")).unwrap(), b"previous");
            for name in ["locked.json", "locked-too.json", "Swatches/locked.ase"] {
                assert!(!data.join(name).exists(), "{name} in {}", data.display());
            }
        }
        // With one list for both, a file that was copied and then removed stays removed.
        portable_dir_in(&exe, Some(&previous)).unwrap();
        std::fs::remove_file(data.join("locked.json")).unwrap();
        portable_dir_in(&exe, Some(&previous)).unwrap();
        assert!(!data.join("locked.json").exists());
    }

    #[test]
    fn a_file_left_unfinished_goes_when_its_source_folder_is_gone() {
        let exe = temp("part-without-source");
        std::fs::write(exe.join("portable.txt"), b"").unwrap();
        let previous = temp("part-without-source-profile");
        std::fs::write(previous.join("ui.json"), b"previous").unwrap();
        let data = exe.join(PORTABLE_DATA_DIR);
        // A first copy that was cut short in a folder that the old profile has lost since.
        let part = data.join("Swatches").join(COPY_PART);
        std::fs::create_dir_all(data.join("Swatches")).unwrap();
        std::fs::write(&part, b"prev").unwrap();
        write_copy_record(&data, &previous, None).unwrap();

        portable_dir_in(&exe, Some(&previous)).unwrap();
        assert_eq!(std::fs::read(data.join("ui.json")).unwrap(), b"previous");
        assert!(!part.exists());
        assert!(!data.join(COPY_DIR).exists());
    }

    #[test]
    fn a_first_copy_that_the_lock_file_cannot_note_is_not_done_again() {
        let exe = temp("not-noted");
        std::fs::write(exe.join("portable.txt"), b"").unwrap();
        let previous = temp("not-noted-profile");
        std::fs::write(previous.join("ui.json"), b"previous").unwrap();
        let data = exe.join(PORTABLE_DATA_DIR);
        std::fs::create_dir(&data).unwrap();
        // The state after a copy whose lock file stayed empty, once the user has deleted every setting.
        std::fs::write(data.join(COPY_LOCK), b"").unwrap();
        write_copy_record(&data, &previous, None).unwrap();
        record_copied(&previous, &data, &[], false).unwrap();
        assert_eq!(read_copy_record(&data, &previous), Ok(Some(Pending(Some(vec![])))));

        // The next start notes it and removes the record; a later one still copies nothing.
        for _ in 0..2 {
            portable_dir_in(&exe, Some(&previous)).unwrap();
            assert!(!data.join("ui.json").exists());
            assert!(!data.join(COPY_DIR).exists());
        }
    }

    #[test]
    fn a_first_copy_that_is_over_is_not_done_again_in_an_empty_folder() {
        let exe = temp("copied-once");
        std::fs::write(exe.join("portable.txt"), b"").unwrap();
        let previous = temp("copied-once-profile");
        std::fs::write(previous.join("ui.json"), b"previous").unwrap();
        let data = portable_dir_in(&exe, Some(&previous)).unwrap().unwrap();
        assert_eq!(std::fs::read(data.join("ui.json")).unwrap(), b"previous");
        // As when every setting was skipped for good.
        std::fs::remove_file(data.join("ui.json")).unwrap();
        portable_dir_in(&exe, Some(&previous)).unwrap();
        assert!(!data.join("ui.json").exists());
        assert!(!data.join(COPY_DIR).exists());
    }

    #[test]
    fn a_first_start_waits_for_no_lock_and_copies_nothing_without_it() {
        let exe = temp("lock-held");
        std::fs::write(exe.join("portable.txt"), b"").unwrap();
        let previous = temp("lock-held-profile");
        std::fs::write(previous.join("ui.json"), b"previous").unwrap();
        let data = exe.join(PORTABLE_DATA_DIR);
        std::fs::create_dir(&data).unwrap();

        let held = CopyLock::take(&data).unwrap().unwrap();
        assert_eq!(portable_dir_in(&exe, Some(&previous)), Ok(Some(data.clone())));
        assert!(!data.join("ui.json").exists());
        assert!(!data.join(COPY_DIR).exists(), "the start with the lock records what to copy");
        drop(held);
        portable_dir_in(&exe, Some(&previous)).unwrap();
        assert_eq!(std::fs::read(data.join("ui.json")).unwrap(), b"previous");
    }

    #[test]
    fn a_lock_that_cannot_be_used_stops_only_a_first_start() {
        let exe = temp("no-lock");
        std::fs::write(exe.join("portable.txt"), b"").unwrap();
        let previous = temp("no-lock-profile");
        std::fs::write(previous.join("ui.json"), b"previous").unwrap();
        let data = exe.join(PORTABLE_DATA_DIR);
        // A folder where the lock file should be: it can't be opened, on every platform.
        std::fs::create_dir_all(data.join(COPY_LOCK)).unwrap();
        let warning = portable_dir_in(&exe, Some(&previous)).unwrap_err();
        assert!(warning.contains(PORTABLE_DATA_DIR), "{warning}");
        assert!(!data.join("ui.json").exists());

        write_copy_record(&data, &previous, None).unwrap();
        assert_eq!(portable_dir_in(&exe, Some(&previous)), Ok(Some(data.clone())));
        assert!(!data.join("ui.json").exists());
        assert_eq!(read_copy_record(&data, &previous), Ok(Some(Pending(None))), "a later start can still copy it");
    }

    #[test]
    fn a_partial_file_is_only_put_in_place_after_a_successful_copy() {
        let exe = temp("partial-file");
        std::fs::write(exe.join("portable.txt"), b"").unwrap();
        let previous = temp("partial-file-profile");
        let entry = PathBuf::from("ui.json");
        std::fs::write(previous.join(&entry), b"previous").unwrap();
        let part = exe.join(PORTABLE_DATA_DIR).join(COPY_PART);
        let partial_copy = |_: &Path, staged: &Path| -> std::io::Result<u64> {
            assert_eq!(staged, part);
            std::fs::write(staged, b"prev")?;
            Err(std::io::ErrorKind::WriteZero.into())
        };

        let data = portable_dir_copying(&exe, Some(&previous), &partial_copy).unwrap().unwrap();
        assert!(!data.join(&entry).exists());
        assert!(!part.exists());
        assert_eq!(read_copy_record(&data, &previous), Ok(Some(Pending(Some(vec![entry.clone()])))));

        portable_dir_in(&exe, Some(&previous)).unwrap();
        assert_eq!(std::fs::read(data.join(&entry)).unwrap(), b"previous");
        assert!(!data.join(COPY_DIR).exists());
    }

    #[test]
    fn settings_left_to_copy_wait_for_the_profile_they_are_in() {
        let (exe, previous, data) = partly_copied();
        let other = temp("other-profile");
        std::fs::write(other.join("locked.json"), b"somebody else's").unwrap();
        portable_dir_in(&exe, Some(&other)).unwrap();
        portable_dir_in(&exe, None).unwrap();
        assert!(!data.join("locked.json").exists());
        // A folder at the same path that was made at another time is another computer's.
        let record = data.join(COPY_DIR).join(COPY_RECORD);
        let kept = std::fs::read_to_string(&record).unwrap();
        let mut elsewhere: serde_json::Value = serde_json::from_str(&kept).unwrap();
        elsewhere["made"] = serde_json::json!(1);
        std::fs::write(&record, elsewhere.to_string()).unwrap();
        portable_dir_in(&exe, Some(&previous)).unwrap();
        assert!(!data.join("locked.json").exists());
        std::fs::write(&record, kept).unwrap();
        portable_dir_in(&exe, Some(&previous)).unwrap();
        assert_eq!(std::fs::read(data.join("locked.json")).unwrap(), b"previous");
    }

    #[test]
    fn a_file_saved_while_it_is_being_copied_stays() {
        let (exe, previous, data) = partly_copied();
        let saved = data.join("locked.json");
        let copy = |from: &Path, to: &Path| {
            if from.ends_with("locked.json") {
                std::fs::write(&saved, b"portable")?;
            }
            std::fs::copy(from, to)
        };
        portable_dir_copying(&exe, Some(&previous), &copy).unwrap();
        assert_eq!(std::fs::read(&saved).unwrap(), b"portable");
        assert_eq!(std::fs::read(data.join("Swatches/locked.ase")).unwrap(), b"previous");
        assert!(!data.join(COPY_DIR).exists());
    }

    /// With the rename that replaces nothing, and with a link where the system or the volume has none.
    #[test]
    fn a_file_is_put_in_place_and_replaces_none() {
        use std::io::ErrorKind;
        let folder = temp("place-file");
        let (staged, dst) = (folder.join("staged"), folder.join("ui.json"));
        for lacks_rename in [None, Some(ErrorKind::Unsupported), Some(ErrorKind::InvalidInput)] {
            let rename =
                |from: &Path, to: &Path| lacks_rename.map_or_else(|| vectorcraft_format::rename_no_replace(from, to), |kind| Err(kind.into()));
            let place = || place_new(&staged, &dst, rename, |from, to| std::fs::hard_link(from, to));
            std::fs::write(&staged, b"previous").unwrap();
            place().unwrap_or_else(|e| panic!("{lacks_rename:?}: {e:?}"));
            assert_eq!(std::fs::read(&dst).unwrap(), b"previous", "{lacks_rename:?}");
            let _ = std::fs::remove_file(&staged);

            std::fs::write(&dst, b"portable").unwrap();
            std::fs::write(&staged, b"previous").unwrap();
            place().unwrap_or_else(|e| panic!("{lacks_rename:?}: {e:?}"));
            assert_eq!(std::fs::read(&dst).unwrap(), b"portable", "{lacks_rename:?}");
            std::fs::remove_file(&dst).unwrap();
        }
    }

    #[test]
    fn a_file_that_is_not_put_in_place_is_tried_again_unless_the_volume_has_no_way() {
        use std::io::{Error, ErrorKind};
        let folder = temp("no-place-file");
        let (staged, dst) = (folder.join("staged"), folder.join("ui.json"));
        std::fs::write(&staged, b"previous").unwrap();
        // Whether a later start tries again. A folder that allows no link may allow one then.
        let not_permitted = || Error::from_raw_os_error(1);
        let cases: [(Error, Error, bool); 5] = [
            (ErrorKind::Unsupported.into(), ErrorKind::Unsupported.into(), false),
            (ErrorKind::InvalidInput.into(), not_permitted(), true),
            (ErrorKind::Unsupported.into(), ErrorKind::PermissionDenied.into(), true),
            (ErrorKind::Unsupported.into(), ErrorKind::StorageFull.into(), true),
            (ErrorKind::StorageFull.into(), ErrorKind::Unsupported.into(), true),
        ];
        for (rename, link, again) in cases {
            let what = format!("{rename}, {link}");
            let placed = place_new(&staged, &dst, |_, _| Err(rename), |_, _| Err(link));
            assert!(!dst.exists(), "{what}");
            assert!(if again { matches!(placed, Err(Skip::Now(_))) } else { matches!(placed, Err(Skip::Always(_))) }, "{what}");
        }
    }

    /// A start that ends right after a setting got its name through a link leaves the other name.
    #[test]
    fn a_setting_is_not_written_through_its_second_name() {
        let (from, to) = (temp("second-name-profile"), temp("second-name"));
        std::fs::write(from.join("warm.ase"), b"previous").unwrap();
        std::fs::write(to.join("ui.json"), b"portable").unwrap();
        std::fs::hard_link(to.join("ui.json"), to.join(COPY_PART)).unwrap();
        let run = CopyRun { from: &from, to: &to, copy: &plain_copy, done: SettingsCopy::default() };
        let Err(Skip::Now(e)) = run.file(Path::new("warm.ase")) else { panic!("the file was copied, or is not tried again") };
        assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists, "{e}");
        assert_eq!(std::fs::read(to.join("ui.json")).unwrap(), b"portable");

        run.remove_part(Path::new(""));
        run.file(Path::new("warm.ase")).unwrap();
        assert_eq!(std::fs::read(to.join("warm.ase")).unwrap(), b"previous");
        assert_eq!(std::fs::read(to.join("ui.json")).unwrap(), b"portable");
    }

    /// `/dev/shm` is a volume of its own, so no rename leads there from the data folder.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_file_is_copied_into_a_folder_that_links_to_another_volume() {
        use std::os::unix::fs::PermissionsExt as _;
        let (exe, previous, data) = partly_copied();
        let other = TestDir(tempfile::Builder::new().prefix("vectorcraft-profile-volume-").tempdir_in("/dev/shm").unwrap());
        std::fs::set_permissions(previous.join("Swatches/locked.ase"), std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::remove_dir_all(data.join("Swatches")).unwrap();
        std::os::unix::fs::symlink(&other.0, data.join("Swatches")).unwrap();

        portable_dir_in(&exe, Some(&previous)).unwrap();
        assert_eq!(std::fs::read(other.join("locked.ase")).unwrap(), b"previous");
        assert_eq!(std::fs::metadata(other.join("locked.ase")).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(!data.join(COPY_DIR).exists(), "nothing is left to copy");
    }

    #[test]
    fn a_record_that_cannot_be_updated_brings_no_deleted_file_back() {
        let failed = || -> std::io::Result<()> { Err(std::io::ErrorKind::StorageFull.into()) };
        let (exe, previous, data) = partly_copied();
        // The record of a first start whose copy is over.
        write_copy_record(&data, &previous, None).unwrap();
        let left = [PathBuf::from("locked.json")];
        let error = update_copy_record(&left, |_| failed(), || remove_copy_record(&data)).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::StorageFull);
        std::fs::remove_file(data.join("Swatches/warm.ase")).unwrap();
        portable_dir_in(&exe, Some(&previous)).unwrap();
        assert!(!data.join("Swatches/warm.ase").exists());

        // With nothing left, a record that can't be removed lists nothing.
        write_copy_record(&data, &previous, None).unwrap();
        update_copy_record(&[], |left| write_copy_record(&data, &previous, Some(left)), failed).unwrap();
        assert_eq!(read_copy_record(&data, &previous), Ok(Some(Pending(Some(Vec::new())))));
        portable_dir_in(&exe, Some(&previous)).unwrap();
        assert!(!data.join("Swatches/warm.ase").exists());
        assert!(!data.join(COPY_DIR).exists());
    }

    #[test]
    fn a_folder_whose_list_breaks_off_is_left_whole_for_a_later_start() {
        let from = temp("list-from");
        let to = temp("list-to");
        std::fs::create_dir(from.join("Swatches")).unwrap();
        std::fs::write(from.join("Swatches/warm.ase"), b"previous").unwrap();
        let mut run = CopyRun { from: &from, to: &to, copy: &plain_copy, done: SettingsCopy::default() };
        let names = [Ok(OsString::from("warm.ase")), Err(std::io::ErrorKind::Interrupted.into())];
        run.listed(Path::new("Swatches"), names.into_iter());
        assert_eq!(run.done.again, [PathBuf::from("Swatches")]);
        assert!(!to.join("Swatches/warm.ase").exists(), "a file that was copied would be copied again");
    }

    #[test]
    fn a_start_that_ended_before_it_recorded_what_to_copy_is_followed_by_a_first_one() {
        let exe = temp("no-record");
        std::fs::write(exe.join("portable.txt"), b"").unwrap();
        let previous = temp("no-record-profile");
        std::fs::write(previous.join("ui.json"), b"previous").unwrap();
        let data = exe.join(PORTABLE_DATA_DIR);
        assert!(unused(&data));
        std::fs::create_dir_all(data.join(COPY_DIR)).unwrap();
        std::fs::write(data.join(".write-test-1"), b"").unwrap();
        // The lock file that a start leaves, also one that ended before it saved a setting.
        std::fs::write(data.join(INSTANCE_LOCK), b"").unwrap();
        portable_dir_in(&exe, Some(&previous)).unwrap();
        assert_eq!(std::fs::read(data.join("ui.json")).unwrap(), b"previous");
        assert!(!unused(&data));
    }

    #[test]
    fn a_record_that_cannot_be_read_or_written_leaves_the_settings_alone() {
        let exe = temp("record-in-the-way");
        std::fs::write(exe.join("portable.txt"), b"").unwrap();
        let previous = temp("record-in-the-way-profile");
        std::fs::write(previous.join("ui.json"), b"previous").unwrap();
        let data = exe.join(PORTABLE_DATA_DIR);
        // A folder where the record should be: it can't be read, on every platform.
        std::fs::create_dir_all(data.join(COPY_DIR).join(COPY_RECORD)).unwrap();
        assert!(!unused(&data));
        assert_eq!(portable_dir_in(&exe, Some(&previous)), Ok(Some(data.clone())));
        assert!(!data.join("ui.json").exists());
        // A file where the record's folder should be: it can't be written.
        let blocked = temp("record-blocked");
        std::fs::write(blocked.join(COPY_DIR), b"in the way").unwrap();
        assert!(write_copy_record(&blocked, &previous, None).is_err());
        assert_eq!(std::fs::read(blocked.join(COPY_DIR)).unwrap(), b"in the way");
    }

    #[cfg(unix)]
    #[test]
    fn a_read_only_folder_gets_its_permissions_once_it_is_whole() {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let from = temp("copy-read-only-from");
        let to = temp("copy-read-only-to");
        std::fs::create_dir(from.join("Swatches")).unwrap();
        std::fs::write(from.join("Swatches/locked.ase"), b"previous").unwrap();
        std::fs::set_permissions(from.join("Swatches"), std::fs::Permissions::from_mode(0o555)).unwrap();
        let first = copy_dir(&from, &to, None, &copy_but_locked);
        assert_eq!(first.again, [PathBuf::from("Swatches/locked.ase")]);
        assert_eq!(mode(&to.join("Swatches")), 0o700);
        let second = copy_dir(&from, &to, Some(&first.again), &plain_copy);
        assert_eq!(second.skipped, 0);
        assert_eq!(std::fs::read(to.join("Swatches/locked.ase")).unwrap(), b"previous");
        assert_eq!(mode(&to.join("Swatches")), 0o555);
        // The test folders can be removed again.
        for folder in [&from, &to] {
            std::fs::set_permissions(folder.join("Swatches"), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_destination_link_is_followed_for_the_file_but_not_for_folder_permissions() {
        use std::os::unix::fs::PermissionsExt as _;
        let from = temp("copy-link-mode-from");
        let to = temp("copy-link-mode-to");
        let outside = temp("copy-link-mode-outside");
        std::fs::create_dir_all(from.join("Swatches/Nested")).unwrap();
        for folder in ["Swatches", "Swatches/Nested"] {
            std::fs::set_permissions(from.join(folder), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::write(from.join("Swatches/Nested/locked.ase"), b"previous").unwrap();
        let first = copy_dir(&from, &to, None, &copy_but_locked);
        assert_eq!(first.again, [PathBuf::from("Swatches/Nested/locked.ase")]);

        std::fs::create_dir(outside.join("Nested")).unwrap();
        for folder in [&*outside, &outside.join("Nested")] {
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        std::fs::remove_dir_all(to.join("Swatches")).unwrap();
        std::os::unix::fs::symlink(&outside.0, to.join("Swatches")).unwrap();

        let second = copy_dir(&from, &to, Some(&first.again), &plain_copy);
        assert_eq!(second.skipped, 0);
        assert_eq!(std::fs::read(outside.join("Nested/locked.ase")).unwrap(), b"previous");
        let listed = copy_dir(&from, &to, Some(&[PathBuf::from("Swatches")]), &plain_copy);
        assert_eq!(listed.skipped, 0);
        for folder in [&*outside, &outside.join("Nested")] {
            assert_eq!(std::fs::metadata(folder).unwrap().permissions().mode() & 0o777, 0o700, "{}", folder.display());
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_entry_whose_folder_became_a_link_is_not_followed() {
        let (exe, previous, data) = partly_copied();
        let outside = temp("retry-outside");
        std::fs::write(outside.join("locked.ase"), b"outside").unwrap();
        std::fs::remove_dir_all(previous.join("Swatches")).unwrap();
        std::os::unix::fs::symlink(&outside.0, previous.join("Swatches")).unwrap();
        portable_dir_in(&exe, Some(&previous)).unwrap();
        assert!(!data.join("Swatches/locked.ase").exists());
        assert!(!data.join(COPY_DIR).exists());
    }

    #[test]
    fn an_entry_that_is_gone_from_the_profile_is_not_tried_again() {
        let (exe, previous, data) = partly_copied();
        for name in ["locked.json", "locked-too.json", "Swatches/locked.ase"] {
            std::fs::remove_file(previous.join(name)).unwrap();
        }
        portable_dir_in(&exe, Some(&previous)).unwrap();
        assert!(!data.join(COPY_DIR).exists());
    }

    #[test]
    fn an_entry_whose_folder_in_the_copy_became_a_file_is_not_tried_again() {
        let (exe, previous, data) = partly_copied();
        let folder = data.join("Swatches");
        std::fs::remove_dir_all(&folder).unwrap();
        std::fs::write(&folder, b"portable").unwrap();

        portable_dir_in(&exe, Some(&previous)).unwrap();
        assert_eq!(std::fs::read(&folder).unwrap(), b"portable");
        assert_eq!(std::fs::read(data.join("locked.json")).unwrap(), b"previous");
        assert!(!data.join(COPY_DIR).exists());
    }

    #[test]
    fn a_damaged_copy_record_leaves_the_portable_settings_in_use() {
        let (exe, previous, data) = partly_copied();
        let record = data.join(COPY_DIR).join(COPY_RECORD);
        std::fs::write(&record, "{").unwrap();
        std::fs::write(data.join("ui.json"), b"portable").unwrap();

        assert_eq!(portable_dir_in(&exe, Some(&previous)), Ok(Some(data.clone())));
        assert_eq!(std::fs::read_to_string(&record).unwrap(), "{");
        assert_eq!(std::fs::read(data.join("ui.json")).unwrap(), b"portable");
        assert!(!data.join("locked.json").exists());
    }

    #[test]
    fn a_damaged_copy_record_is_refused() {
        let (_exe, previous, data) = partly_copied();
        let (from, made) = (previous.to_string_lossy(), made_at(&previous));
        let too_long = " ".repeat(usize::try_from(MAX_COPY_RECORD).unwrap() + 1);
        for text in [
            "{".to_string(),
            serde_json::json!({ "entries": null }).to_string(),
            serde_json::json!({ "from": from, "made": made }).to_string(),
            serde_json::json!({ "from": from, "made": -1, "entries": null }).to_string(),
            serde_json::json!({ "from": from, "made": made, "entries": [1] }).to_string(),
            serde_json::json!({ "from": from, "made": made, "entries": ["ui\0.json"] }).to_string(),
            serde_json::json!({ "from": from, "made": made, "entries": ["../outside.json"] }).to_string(),
            serde_json::json!({ "from": from, "made": made, "entries": ["/outside.json"] }).to_string(),
            too_long,
        ] {
            std::fs::write(data.join(COPY_DIR).join(COPY_RECORD), &text).unwrap();
            assert!(read_copy_record(&data, &previous).is_err(), "{}", text.trim());
        }
    }

    #[test]
    fn an_empty_path_in_the_record_means_everything() {
        let (_exe, previous, data) = partly_copied();
        write_copy_record(&data, &previous, Some(&[PathBuf::from("ui.json"), PathBuf::new()])).unwrap();
        assert_eq!(read_copy_record(&data, &previous), Ok(Some(Pending(None))));
    }

    #[test]
    fn a_list_too_long_for_the_record_keeps_the_paths_that_fit() {
        let (exe, previous, data) = partly_copied();
        let long = PathBuf::from("x".repeat(usize::try_from(MAX_COPY_RECORD).unwrap()));
        let short = PathBuf::from("Swatches").join("locked.ase");
        write_copy_record(&data, &previous, Some(&[long, short.clone()])).unwrap();
        assert_eq!(read_copy_record(&data, &previous), Ok(Some(Pending(Some(vec![short.clone()])))));
        std::fs::remove_file(data.join("Swatches/warm.ase")).unwrap();
        portable_dir_in(&exe, Some(&previous)).unwrap();
        assert_eq!(std::fs::read(data.join(&short)).unwrap(), b"previous");
        assert!(!data.join("Swatches/warm.ase").exists(), "a file that was copied and then removed stays removed");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_folder_or_to_nothing_is_skipped_for_good() {
        let from = temp("copy-link-from");
        let to = temp("copy-link-to");
        std::os::unix::fs::symlink(&to.0, from.join("folder")).unwrap();
        std::os::unix::fs::symlink(from.join("nothing"), from.join("dangling")).unwrap();
        let copied = copy_dir(&from, &to, None, &plain_copy);
        assert_eq!(copied.skipped, 2);
        assert_eq!(copied.again, Vec::<PathBuf>::new());
    }

    #[test]
    fn a_copy_that_fails_halfway_reports_what_it_skipped_and_keeps_the_rest() {
        let from = temp("copy-from");
        let to = temp("copy-to");
        std::fs::write(from.join("kept.txt"), b"kept").unwrap();
        std::fs::create_dir_all(from.join("blocked")).unwrap();
        std::fs::write(from.join("blocked/inner.txt"), b"").unwrap();
        // A file where the sub-folder should go: that entry can't be copied, the others can.
        std::fs::write(to.join("blocked"), b"in the way").unwrap();
        let copied = copy_dir(&from, &to, None, &plain_copy);
        assert_eq!(copied.skipped, 1);
        assert!(copied.first.is_some_and(|why| why.contains("blocked")));
        assert_eq!(copied.again, Vec::<PathBuf>::new(), "a later start would find the same file in the way");
        assert_eq!(std::fs::read(to.join("kept.txt")).unwrap(), b"kept");
        let _ = std::fs::remove_dir_all(&from);
        let _ = std::fs::remove_dir_all(&to);
    }

    #[cfg(unix)]
    #[test]
    fn a_copied_folder_keeps_its_permissions() {
        use std::os::unix::fs::PermissionsExt as _;
        let from = temp("copy-mode-from");
        let to = temp("copy-mode-to");
        std::fs::create_dir_all(from.join("recovery")).unwrap();
        std::fs::write(from.join("recovery/copy.vectorcraft"), b"unsaved").unwrap();
        std::fs::set_permissions(from.join("recovery"), std::fs::Permissions::from_mode(0o750)).unwrap();
        assert_eq!(copy_dir(&from, &to, None, &plain_copy).skipped, 0);
        assert_eq!(std::fs::metadata(to.join("recovery")).unwrap().permissions().mode() & 0o777, 0o750);
        let _ = std::fs::remove_dir_all(&from);
        let _ = std::fs::remove_dir_all(&to);
    }

    #[test]
    fn the_launch_profile_root_wins_over_every_other_rule_without_touching_the_disk() {
        let root = Path::new("/launcher/profiles/vectorcraft");
        let portable = || -> Option<PathBuf> { panic!("the portable folder is not looked for under a profile root") };
        for os in ["macos", "windows", "linux"] {
            for override_dir in [None, Some("/isolated")] {
                let env = |key: &str| if key == "VECTORCRAFT_CONFIG_DIR" { override_dir.map(OsString::from) } else { environment(key) };
                assert_eq!(prefs_dir_with(os, false, env, portable, Some(root)), Some(root.to_path_buf()), "{os}");
                // A nightly profile never takes DrawCraft's old settings over.
                assert_eq!(prefs_dir_with(os, true, env, portable, Some(root)), None, "{os}");
            }
        }
    }

    /// Runs the test `name` of this module again in a child process of the test binary → whether
    /// this is that child. For a test that installs the process-wide root, which every test running
    /// beside it would then read as the settings folder.
    fn in_own_process(name: &str) -> bool {
        const CHILD: &str = "VECTORCRAFT_TEST_OWN_PROCESS";
        if std::env::var_os(CHILD).is_some() {
            return true;
        }
        // The test's path without the crate's name: the desktop app and `vectorcraft-cli` both build this file.
        let module = module_path!().split_once("::").map_or(module_path!(), |(_, path)| path);
        let path = format!("{module}::{name}");
        let output =
            std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", &path, "--nocapture"]).env(CHILD, "1").output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed; 0 failed;"),
            "{path} failed in its own process:\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr),
        );
        false
    }

    /// Installs the process-wide root, which a `OnceLock` holds once per process, so the test runs in
    /// a process of its own.
    #[test]
    fn the_installed_root_is_used_once_and_must_be_absolute() {
        if !in_own_process("the_installed_root_is_used_once_and_must_be_absolute") {
            return;
        }
        let dir = temp("installed-root");
        assert!(install_data_root(PathBuf::from("relative/root")).is_err(), "a relative root is refused");
        install_data_root(dir.to_path_buf()).unwrap();
        assert_eq!(data_root(), Some(&*dir));
        assert_eq!(prefs_dir(false), Some(dir.to_path_buf()));
        assert!(install_data_root(PathBuf::from("/elsewhere")).is_err(), "a second install is refused");
        assert_eq!(data_root(), Some(&*dir), "the first root stays");
    }
}
