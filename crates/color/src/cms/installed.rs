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
//! even if a reading leaves the profile out. A background pane renews its wait as it is drawn.
//! [`rescan`] reparses every bounded file, including unchanged invalid files; it does
//! not replace pinned bytes. Frame boundaries retry failed devices before reusing cached pixels.

use std::collections::{HashMap, HashSet, hash_map::Entry};
use std::io::{ErrorKind, Read};
use std::ops::ControlFlow::{self, Continue};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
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
/// At most this many profile candidates are considered per scan; described file aliases count once.
pub const MAX_FILES: usize = 1000;
/// Directory entries inspected across every configured root, including non-profile entries.
pub const MAX_ENTRIES: usize = 100_000;
/// A larger file is skipped without being read.
pub const MAX_BYTES: u64 = 32 << 20;
/// [`list`] reads the folders again when its listing is older than this. Only files that are new or
/// changed since are read.
const FRESH: Duration = Duration::from_secs(5);
const NO_DOCUMENT_RETRY: u64 = u64::MAX;
static DOCUMENT_RETRY_AT: AtomicU64 = AtomicU64::new(NO_DOCUMENT_RETRY);

fn retry_clock() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    u64::try_from(START.get_or_init(Instant::now).elapsed().as_nanos()).unwrap_or(NO_DOCUMENT_RETRY - 1)
}

#[derive(Clone, Copy, Debug)]
struct Limits {
    depth: usize,
    files: usize,
    entries: usize,
    bytes: u64,
}

const LIMITS: Limits = Limits { depth: MAX_DEPTH, files: MAX_FILES, entries: MAX_ENTRIES, bytes: MAX_BYTES };

/// A discovery diagnostic, with directory paths kept separate from translated text.
#[derive(Clone, Debug)]
pub enum ScanWarning {
    Io(String),
    FileLimit,
    IdentityLimit,
    EntryLimit { path: PathBuf, skipped_entries: bool },
}

impl ScanWarning {
    const IO: &str = "Could not read an installed color profile or folder ({detail})";
    const FILE_LIMIT: &str = "Installed color profile listing may be incomplete: profile file limit reached";
    const IDENTITY_LIMIT: &str = "Installed color profile listing may be incomplete because the file identity check limit was reached.";
    const ENTRY_LIMIT: &str = "{path}: installed color profile listing is incomplete: directory entry limit reached";
    const UNREAD_DIRECTORIES: &str = "{path}: installed color profile listing may be incomplete: directory entry limit reached";

    /// English templates for translation catalogs.
    pub const TRANSLATION_KEYS: [&'static str; 5] = [Self::IO, Self::FILE_LIMIT, Self::IDENTITY_LIMIT, Self::ENTRY_LIMIT, Self::UNREAD_DIRECTORIES];

    /// Translate the warning's English template, then insert its path as literal text.
    pub fn message(&self, translate: impl FnOnce(&str) -> String) -> String {
        match self {
            Self::Io(error) => translate(Self::IO).replace("{detail}", error),
            Self::FileLimit => translate(Self::FILE_LIMIT),
            Self::IdentityLimit => translate(Self::IDENTITY_LIMIT),
            Self::EntryLimit { path, skipped_entries } => {
                let key = if *skipped_entries { Self::ENTRY_LIMIT } else { Self::UNREAD_DIRECTORIES };
                translate(key).replace("{path}", &path.to_string_lossy())
            }
        }
    }
}

fn warning_messages(warnings: &[ScanWarning]) -> Vec<String> {
    warnings.iter().map(|warning| warning.message(str::to_owned)).collect()
}

/// A file as last read, including the target identity for paths that may be retargeted.
#[derive(Clone, PartialEq, Eq)]
struct Seen {
    identity: FileIdentity,
    len: u64,
    modified: Option<SystemTime>,
    /// The flag records whether the profile has a description or uses the file stem.
    profile: Option<(Installed, bool)>,
}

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
    /// Listed alias paths whose cached parse belongs to another path.
    alias_sources: HashMap<PathBuf, PathBuf>,
    listed: Arc<Vec<Installed>>,
    /// How many files have been read and parsed since [`use_folders`].
    parsed: usize,
    /// The folders and files the last reading could not read ([`warnings`]).
    warnings: Vec<ScanWarning>,
    /// The listed profiles [`load_kind`] could not read since the last reading, with the error.
    failed: HashMap<String, CmsError>,
    /// The names whose last load failed. The next load that succeeds changes
    /// [`super::profiles_generation`].
    load_failed: HashSet<String>,
    /// Names whose load failed and can trigger another reading, even if they are no longer listed.
    retry_names: HashSet<String>,
    /// Missing pane assignments and the reading in which a pane last asked for each one.
    pane_waits: HashMap<(String, ProfileKind), u64>,
    /// The current interactive proof device, cleared when proofing is disabled.
    proof_target: Option<(String, ProfileKind)>,
    document_targets: [Option<String>; 2],
    /// Reparse failed devices even if a later scan found invalid bytes with unchanged metadata.
    retry_paths: HashMap<String, HashSet<PathBuf>>,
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

    /// Whether the active document is assigned the profile `name`, or the proof simulates it.
    fn is_active_target(&self, name: &str) -> bool {
        self.document_targets.iter().flatten().any(|target| target == name) || self.proof_target.as_ref().is_some_and(|(target, _)| target == name)
    }

    fn retry_active_profile(&mut self, name: &str) {
        if self.folders.is_empty() || self.pinned(name).is_some() || !self.is_active_target(name) {
            return;
        }
        // A repair can leave the metadata of an invalid file or a wrong-model device unchanged.
        let mut paths: Vec<_> = self.seen.iter().filter(|(_, seen)| seen.profile.is_none()).map(|(path, _)| path.clone()).collect();
        if let Some(entry) = self.listed.iter().find(|entry| entry.name == name) {
            paths.push(entry.path.clone());
            paths.extend(self.alias_sources.get(&entry.path).cloned());
        }
        let mut changed = self.retry_names.insert(name.to_string());
        let retry = self.retry_paths.entry(name.to_string()).or_default();
        for path in paths {
            changed |= retry.insert(path);
        }
        if changed {
            self.epoch = self.epoch.wrapping_add(1);
        }
    }

    fn retire_unused_retry(&mut self, name: &str) {
        if !self.is_active_target(name) {
            self.retry_names.remove(name);
            self.retry_paths.remove(name);
            self.failed.remove(name);
        }
    }

    /// The profiles that are waited for and not in use yet, with the color model each one has to have:
    /// document and pane assignments, the proof device, and other names whose load failed.
    fn unresolved(&self) -> Vec<(String, Option<ProfileKind>)> {
        let [rgb, cmyk] = &self.document_targets;
        let assigned = [(rgb, ProfileKind::Rgb), (cmyk, ProfileKind::Cmyk)];
        let mut found: Vec<_> = assigned.into_iter().filter_map(|(name, kind)| Some((name.clone()?, Some(kind)))).collect();
        let proof = self.proof_target.iter().filter(|(name, _)| self.retry_names.contains(name));
        found.extend(proof.map(|(name, kind)| (name.clone(), Some(*kind))));
        found.extend(self.waiting_panes().map(|(name, kind)| (name.clone(), Some(*kind))));
        let others: Vec<_> = self.retry_names.iter().filter(|name| !found.iter().any(|(known, _)| known == *name)).cloned().collect();
        found.extend(others.into_iter().map(|name| (name, None)));
        found.retain(|(name, _)| self.pinned(name).is_none());
        found
    }

    /// The profiles that a pane drawn since the last reading could not use, with the color model each
    /// one has to have.
    fn waiting_panes(&self) -> impl Iterator<Item = &(String, ProfileKind)> {
        let readings = self.readings;
        self.pane_waits.iter().filter(move |&(_, &reading)| reading == readings).map(|(profile, _)| profile)
    }

    fn listing_is_stale(&self) -> bool {
        self.read_at.is_none_or(|t| self.now().saturating_duration_since(t) >= FRESH)
    }

    fn publish_document_retry(&self) {
        let deadline = if !self.folders.is_empty() && self.document_targets.iter().flatten().any(|name| self.pinned(name).is_none()) {
            let wait = self.read_at.map_or(Duration::ZERO, |last| FRESH.saturating_sub(self.now().saturating_duration_since(last)));
            retry_clock().saturating_add(wait.as_nanos() as u64).min(NO_DOCUMENT_RETRY - 1)
        } else {
            NO_DOCUMENT_RETRY
        };
        DOCUMENT_RETRY_AT.store(deadline, Ordering::Release);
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
        // Without folders nothing was listed, so no conversion changes.
        let listed = !st.folders.is_empty();
        st.stop_discovery();
        st.publish_document_retry();
        if listed {
            super::installed_changed();
        }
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
    *st = State {
        folders,
        folder_generation: st.folder_generation.wrapping_add(1),
        document_targets: std::mem::take(&mut st.document_targets),
        ..State::default()
    };
    st.publish_document_retry();
    super::installed_changed();
}

/// The folders [`use_folders`] named.
pub fn folders() -> Vec<PathBuf> {
    state().folders.clone()
}

/// The installed profiles sorted by name, reading the folders again when the listing is older than
/// a few seconds.
pub fn list() -> Arc<Vec<Installed>> {
    listing_details_with_retry().0
}

/// The installed profiles, reading the folders now.
pub fn rescan() -> Arc<Vec<Installed>> {
    listing(true)
}

fn listing(now: bool) -> Arc<Vec<Installed>> {
    listing_details(now).0
}

/// The installed profiles and [`warnings`] of one reading: [`rescan`] when `now`, else [`list`].
pub fn listing_and_warnings(now: bool) -> (Arc<Vec<Installed>>, Vec<String>) {
    let (profiles, warnings) = if now { listing_details(true) } else { listing_details_with_retry() };
    (profiles, warning_messages(&warnings))
}

/// [`listing_details`] when the listing is old. A listed profile whose last load failed is tried once
/// more after each reading, so that [`super::profiles_generation`] changes once it can be read.
fn listing_details_with_retry() -> (Arc<Vec<Installed>>, Vec<ScanWarning>) {
    let listing = listing_details(false);
    let failed: Vec<String> = {
        let st = state();
        let untried = |name: &&String| !st.failed.contains_key(*name) && listing.0.iter().any(|p| p.name == **name);
        st.load_failed.iter().filter(untried).cloned().collect()
    };
    for name in failed {
        // This attempt is not a use: a name nothing waited for stays that way when it fails again.
        let unused = not_waited_for([name.as_str()]);
        if matches!(candidate_using(&name, None, false), Some(Err(_))) {
            release_refused(&unused);
        }
    }
    listing
}

fn listing_details(now: bool) -> (Arc<Vec<Installed>>, Vec<ScanWarning>) {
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
        // A file whose size or time changed while its name and color model stayed changes no color: a
        // profile in use keeps the bytes first read. A failed load counts once it succeeds
        // ([`candidate_using`]).
        let changed = now || st.listed != snapshot.listed;
        *st = snapshot;
        st.epoch = st.epoch.wrapping_add(1);
        st.publish_document_retry();
        if changed {
            super::installed_changed();
        }
        return (st.listed.clone(), st.warnings.clone());
    }
}

/// Warnings from the last scan, including paths that could not be read and count limits reached.
/// A failed read omits the file unless a setting has already used its profile. Missing folders
/// are skipped silently.
pub fn warnings() -> Vec<String> {
    warning_messages(&state().warnings)
}

/// Warnings from the last scan, with paths available for localized display.
pub fn warning_details() -> Vec<ScanWarning> {
    state().warnings.clone()
}

/// Retry failed devices at a frame boundary, before looking up cached artwork or pixels.
/// Fresh errors do no I/O. Successful profiles remain pinned until `use_folders`.
pub fn refresh_failed() {
    let unresolved = {
        let st = state();
        if !st.listing_is_stale() {
            return;
        }
        st.unresolved()
    };
    if unresolved.is_empty() {
        return;
    }
    // Whatever the lookups below find, the next check is due after another interval.
    listing_details(false);
    for (name, expected) in unresolved {
        // Recovery may belong to a rejected request or a different color model. A consumer
        // must accept the candidate before its bytes become pinned.
        let unused = not_waited_for([name.as_str()]);
        if matches!(candidate_kind(&name, expected), Some(Err(_))) {
            release_refused(&unused);
        }
    }
    let _ = super::installed();
}

pub(super) fn refresh_document_if_due() {
    let deadline = DOCUMENT_RETRY_AT.load(Ordering::Acquire);
    if deadline != NO_DOCUMENT_RETRY && retry_clock() >= deadline {
        refresh_failed();
    }
}

/// Update the interactive proof device and release retries belonging to its previous target.
pub fn track_proof_target(target: Option<(&str, ProfileKind)>) {
    let mut st = state();
    if st.proof_target.as_ref().map(|(name, kind)| (name.as_str(), *kind)) != target {
        if let Some((previous, _)) = st.proof_target.take() {
            st.retire_unused_retry(&previous);
        }
        st.proof_target = target.map(|(name, kind)| (name.to_owned(), kind));
        st.epoch = st.epoch.wrapping_add(1);
    }
}

pub(super) fn track_document_assignments(requested: [Option<&str>; 2]) {
    let mut st = state();
    if st.document_targets.each_ref().map(|name| name.as_deref()) != requested {
        let previous = std::mem::replace(&mut st.document_targets, requested.map(|name| name.map(str::to_owned)));
        for name in previous.into_iter().flatten() {
            st.retire_unused_retry(&name);
        }
        for name in requested.into_iter().flatten() {
            st.retry_active_profile(name);
        }
        st.publish_document_retry();
        st.epoch = st.epoch.wrapping_add(1);
    }
}

/// When a canvas should next check for recovery while it would otherwise be idle.
pub fn retry_after() -> Option<Duration> {
    let st = state();
    let mut pending = st.retry_names.iter().chain(st.document_targets.iter().flatten()).chain(st.waiting_panes().map(|(name, _)| name));
    if st.folders.is_empty() || !pending.any(|name| st.pinned(name).is_none()) {
        return None;
    }
    Some(st.read_at.map_or(FRESH, |last| FRESH.saturating_sub(st.now().saturating_duration_since(last))))
}

/// Read the folders: parse the files that are new or changed since the last reading, and list the
/// profiles. A profile already read from its file ([`load_kind`]) stays listed under its name as it was.
#[cfg(test)]
fn read(st: &mut State, limits: Limits) {
    read_using(st, limits, false, read_one);
}

/// Read the folders with `read_file` giving the profile a file holds. With `open_listed`, every file is
/// reparsed even when its metadata is unchanged, including files previously found invalid.
fn read_using(
    st: &mut State,
    limits: Limits,
    open_listed: bool,
    read_file: impl Fn(&Path, u64, Option<SystemTime>, &FileIdentity, u64) -> Result<Option<(Installed, bool)>, String>,
) {
    let mut warnings = Vec::new();
    let mut entries = DirectoryBudget {
        remaining: limits.entries,
        warned: false,
        #[cfg(windows)]
        windows_identity_probes: limits.files.saturating_mul(2),
        #[cfg(windows)]
        identity_warning: false,
    };
    let mut seen = HashMap::new();
    let mut retry_paths: HashSet<PathBuf> = st.retry_paths.values().flatten().cloned().collect();
    let panes: Vec<&str> = st.waiting_panes().map(|(name, _)| name.as_str()).filter(|name| st.pinned(name).is_none()).collect();
    if !panes.is_empty() {
        retry_paths.extend(st.seen.iter().filter(|(_, seen)| seen.profile.is_none()).map(|(path, _)| path.clone()));
    }
    for entry in st.listed.iter().filter(|entry| panes.contains(&entry.name.as_str())) {
        retry_paths.insert(entry.path.clone());
        retry_paths.extend(st.alias_sources.get(&entry.path).cloned());
    }
    // Group paths by file identity so aliases share their admission slot.
    // A missing value records a file already counted, whose first path could not be read.
    // A successful read, including a parse with no usable profile, applies to all aliases.
    let mut aliases = HashMap::<FileIdentity, Option<ScannedFile>>::new();
    let mut unreadable_paths = HashSet::new();
    let mut files_left = limits.files;
    let mut visit = |(path, len, modified, identity): FileEntry, warnings: &mut Vec<ScanWarning>| {
        if unreadable_paths.contains(&path) {
            return Continue(());
        }
        let (slot, progress) = match aliases.entry(identity.clone()) {
            Entry::Occupied(slot) => (slot.into_mut(), Continue(())),
            Entry::Vacant(slot) => {
                if files_left == 0 {
                    return Continue(());
                }
                files_left -= 1;
                (slot.insert(None), Continue(()))
            }
        };
        if let Some(ScannedFile { profile, paths }) = slot {
            let Some((profile, described)) = profile else { return Continue(()) };
            let name = if *described { profile.name.clone() } else { file_stem(&path) };
            if !available_name(&name) {
                return Continue(());
            }
            match paths.entry(name) {
                // Overlapping roots can expose an earlier path after a later alias. Keep the path
                // that would win the duplicate-name comparison, including for equal file stems.
                Entry::Occupied(mut winner) if path < *winner.get() => {
                    winner.insert(path);
                }
                Entry::Occupied(_) => {}
                Entry::Vacant(slot) => {
                    if files_left != 0 {
                        files_left -= 1;
                        slot.insert(path);
                    }
                    return Continue(());
                }
            }
            return Continue(());
        }
        let entry = match st.seen.remove(&path) {
            Some(s)
                if !open_listed
                    && !retry_paths.contains(&path)
                    && identity.reusable()
                    && s.identity == identity
                    && s.len == len
                    && s.modified == modified =>
            {
                s
            }
            _ => {
                st.parsed += 1;
                match read_file(&path, len, modified, &identity, limits.bytes) {
                    Ok(profile) => Seen { identity, len, modified, profile },
                    // Another path can still reach this file, now or on the next scan.
                    Err(e) => {
                        warnings.push(ScanWarning::Io(e));
                        unreadable_paths.insert(path);
                        return progress;
                    }
                }
            }
        };
        let paths = entry.profile.iter().map(|(profile, _)| (profile.name.clone(), path.clone())).collect();
        *slot = Some(ScannedFile { profile: entry.profile.clone(), paths });
        seen.insert(path, entry);
        progress
    };
    let mut folders: Vec<_> = st.folders.iter().collect();
    folders.sort_unstable();
    for folder in folders {
        if !entries.can_open(folder, &mut warnings) {
            break;
        }
        if walk(folder, 0, limits, &mut entries, &mut warnings, &mut visit).is_break() {
            warnings.push(ScanWarning::FileLimit);
            break;
        }
    }
    if files_left == 0 {
        warnings.push(ScanWarning::FileLimit);
    }
    st.warnings = warnings;
    // Keep this reading's requests so a pane can renew a wait even if the profile drops out of the
    // listing. They no longer schedule a retry until renewed.
    st.pane_waits.retain(|_, reading| *reading == st.readings);
    st.readings += 1;
    // The next load of each name that failed reads its file again.
    st.failed.clear();
    let kept: Vec<Installed> = st.loaded.iter().map(|(entry, _)| entry.clone()).collect();
    let mut listed = Vec::new();
    let mut alias_sources = HashMap::new();
    for ScannedFile { profile, paths } in aliases.into_values().flatten() {
        let Some((profile, _)) = profile else { continue };
        for (name, path) in paths {
            if path != profile.path {
                alias_sources.insert(path.clone(), profile.path.clone());
            }
            listed.push(Installed { name, kind: profile.kind, path });
        }
    }
    listed.sort_by(by_name);
    let mut names: HashSet<String> = kept.iter().map(|p| p.name.clone()).collect();
    listed.retain(|p| available_name(&p.name) && names.insert(p.name.clone()));
    listed.extend(kept);
    listed.sort_by(by_name);
    // Paths absent from the parse cache will be read again anyway.
    st.retry_paths.retain(|_, paths| {
        paths.retain(|path| seen.contains_key(path));
        !paths.is_empty()
    });
    st.seen = seen;
    st.alias_sources = alias_sources;
    st.read_at = Some(st.now());
    if *st.listed != listed {
        st.listed = Arc::new(listed);
    }
}

/// The listing's order: by name ignoring case, then by name, then by file.
fn by_name(a: &Installed, b: &Installed) -> std::cmp::Ordering {
    a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.name.cmp(&b.name)).then_with(|| a.path.cmp(&b.path))
}

#[derive(Clone, Hash, PartialEq, Eq)]
enum FileIdentity {
    #[cfg(windows)]
    Windows { volume: u64, index: u64, created: Option<u64> },
    #[cfg(unix)]
    Inode(u64, u64),
    #[cfg(not(unix))]
    Path(PathBuf),
}

impl FileIdentity {
    /// A path alone groups repeat visits within a scan but cannot identify its previous target.
    fn reusable(&self) -> bool {
        #[cfg(not(unix))]
        {
            !matches!(self, Self::Path(_))
        }
        #[cfg(unix)]
        {
            true
        }
    }
}

#[cfg(not(windows))]
fn file_identity(path: &Path, metadata: &std::fs::Metadata) -> FileIdentity {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        FileIdentity::Inode(metadata.dev(), metadata.ino())
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        FileIdentity::Path(path.into())
    }
}

type FileEntry = (PathBuf, u64, Option<SystemTime>, FileIdentity);

struct ScannedFile {
    profile: Option<(Installed, bool)>,
    paths: HashMap<String, PathBuf>,
}

struct DirectoryBudget {
    remaining: usize,
    warned: bool,
    #[cfg(windows)]
    windows_identity_probes: usize,
    #[cfg(windows)]
    identity_warning: bool,
}

impl DirectoryBudget {
    #[cfg(windows)]
    fn file_identity(&mut self, path: &Path, warnings: &mut Vec<ScanWarning>) -> FileIdentity {
        if self.windows_identity_probes == 0 {
            if !std::mem::replace(&mut self.identity_warning, true) {
                warnings.push(ScanWarning::IdentityLimit);
            }
            return FileIdentity::Path(path.into());
        }
        self.windows_identity_probes -= 1;
        if let Ok(handle) = winapi_util::Handle::from_path(path)
            && let Ok(info) = winapi_util::file::information(&handle)
        {
            return FileIdentity::Windows { volume: info.volume_serial_number(), index: info.file_index(), created: info.creation_time() };
        }
        FileIdentity::Path(path.into())
    }

    fn can_open(&mut self, path: &Path, warnings: &mut Vec<ScanWarning>) -> bool {
        if self.remaining != 0 {
            return true;
        }
        self.warn(path, false, warnings);
        false
    }

    fn warn(&mut self, path: &Path, skipped_entries: bool, warnings: &mut Vec<ScanWarning>) {
        if !self.warned {
            warnings.push(ScanWarning::EntryLimit { path: path.to_owned(), skipped_entries });
            self.warned = true;
        }
    }
}

/// Visit profile candidates within the shared directory entry budget, following links to files.
/// The entry budget also bounds traversal after profile admission stops.
fn walk(
    dir: &Path,
    depth: usize,
    limits: Limits,
    budget: &mut DirectoryBudget,
    warnings: &mut Vec<ScanWarning>,
    visit: &mut impl FnMut(FileEntry, &mut Vec<ScanWarning>) -> ControlFlow<()>,
) -> ControlFlow<()> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            if e.kind() == ErrorKind::NotFound && std::fs::symlink_metadata(dir).is_err_and(|err| err.kind() == ErrorKind::NotFound) {
                return Continue(());
            }
            warnings.push(ScanWarning::Io(format!("{}: {e}", dir.display())));
            return Continue(());
        }
    };
    let mut listed = Vec::new();
    for e in entries {
        if budget.remaining == 0 {
            budget.warn(dir, true, warnings);
            break;
        }
        budget.remaining -= 1;
        match e {
            Ok(e) => listed.push(e),
            Err(e) => warnings.push(ScanWarning::Io(format!("{}: {e}", dir.display()))),
        }
    }
    listed.sort_by_cached_key(|e| e.file_name());
    for e in listed {
        let path = e.path();
        let ft = match e.file_type() {
            Ok(ft) => ft,
            Err(err) => {
                warnings.push(ScanWarning::Io(format!("{}: {err}", path.display())));
                continue;
            }
        };
        if ft.is_dir() {
            if depth < limits.depth && budget.can_open(&path, warnings) {
                walk(&path, depth + 1, limits, budget, warnings, visit)?;
            }
            continue;
        }
        let profile = path.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("icc") || x.eq_ignore_ascii_case("icm"));
        if !profile {
            continue;
        }
        match std::fs::metadata(&path) {
            Ok(m) if m.is_file() => {
                #[cfg(windows)]
                let identity = budget.file_identity(&path, warnings);
                #[cfg(not(windows))]
                let identity = file_identity(&path, &m);
                visit((path, m.len(), m.modified().ok(), identity), warnings)?;
            }
            Ok(_) => {}
            Err(err) if err.kind() == ErrorKind::NotFound && !ft.is_symlink() => {}
            Err(err) => warnings.push(ScanWarning::Io(format!("{}: {err}", path.display()))),
        }
    }
    Continue(())
}

fn open_profile_file(path: &Path) -> std::io::Result<std::fs::File> {
    let mut open = std::fs::OpenOptions::new();
    open.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut open, (rustix::fs::OFlags::NONBLOCK | rustix::fs::OFlags::NOCTTY).bits() as i32);
    let file = open.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(ErrorKind::InvalidInput, "not a regular file"));
    }
    Ok(file)
}

/// The file's bytes, when it holds at most `max`.
fn read_bytes(path: &Path, max: u64) -> Result<Vec<u8>, CmsError> {
    open_profile_file(path).and_then(|file| read_profile_bytes(&file, max)).map_err(|e| CmsError::Io(format!("{}: {e}", path.display())))
}

fn read_profile_bytes(file: &std::fs::File, max: u64) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(std::io::Error::new(ErrorKind::InvalidData, format!("larger than {} MB", max >> 20)));
    }
    Ok(bytes)
}

/// The profile the file at `path` (`len` bytes) holds, when it is one that is listed: `Ok(None)` when
/// it holds none, an error when the file can't be read.
fn read_one(path: &Path, len: u64, modified: Option<SystemTime>, identity: &FileIdentity, max: u64) -> Result<Option<(Installed, bool)>, String> {
    if len > max {
        return Ok(None);
    }
    let file = open_profile_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let metadata = file.metadata().map_err(|e| format!("{}: {e}", path.display()))?;
    let matches_metadata = |metadata: &std::fs::Metadata| metadata.len() == len && metadata.modified().ok() == modified;
    let changed = || format!("{}: the file changed during the profile scan", path.display());
    if !matches_metadata(&metadata) {
        return Err(changed());
    }
    if identity.reusable() {
        #[cfg(windows)]
        let actual = {
            let info = winapi_util::file::information(winapi_util::HandleRef::from_file(&file)).map_err(|e| format!("{}: {e}", path.display()))?;
            FileIdentity::Windows { volume: info.volume_serial_number(), index: info.file_index(), created: info.creation_time() }
        };
        #[cfg(not(windows))]
        let actual = file_identity(path, &metadata);
        if actual != *identity {
            return Err(changed());
        }
    }
    let bytes = read_profile_bytes(&file, max).map_err(|e| format!("{}: {e}", path.display()))?;
    let metadata = file.metadata().map_err(|e| format!("{}: {e}", path.display()))?;
    if !matches_metadata(&metadata) {
        return Err(changed());
    }
    Ok(parse_file(path, &bytes, true).map(|(entry, profile)| (entry, profile.described())))
}

/// Parse and validate the same identity for both listing and effective use. Never override the
/// description with the requested name before checking it.
fn parse_installed(path: &Path, bytes: &[u8]) -> Option<(Installed, IccProfile)> {
    parse_file(path, bytes, false)
}

fn parse_file(path: &Path, bytes: &[u8], scanning: bool) -> Option<(Installed, IccProfile)> {
    let mut p = IccProfile::from_bytes(None, bytes).ok()?;
    if p.kind == ProfileKind::Gray || !p.device_or_color_space() || !p.usable() {
        return None;
    }
    let name = if p.described() { p.name.clone() } else { file_stem(path) };
    if (!scanning || p.described()) && !available_name(&name) {
        return None;
    }
    p.name = name.clone();
    Some((Installed { name, kind: p.kind, path: path.to_path_buf() }, p))
}

fn file_stem(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().trim().to_string()
}

/// Installed profiles need a name distinct from built-ins and document identities.
fn available_name(name: &str) -> bool {
    !name.is_empty()
        && canonical_name(name) == name
        && !BUILTIN_RGB.contains(&name)
        && !BUILTIN_CMYK.contains(&name)
        && name != GRAY
        && super::document_profile_name(name).is_none()
}

#[cfg(test)]
fn load(name: &str) -> Option<Result<Arc<IccProfile>, CmsError>> {
    load_kind(name, None)
}

/// The installed profile `name`, read from its file the first time and then kept until
/// [`use_folders`]: `None` when none is listed under that name, an error when its file can't be
/// read or no longer holds a profile of the listed kind. A cached error is given again without
/// reading the file until the next reading. A lookup that previously failed or is absent from the
/// listing refreshes it after [`FRESH`]. A load that succeeds after one that failed changes
/// [`super::profiles_generation`] so that conversions made without the profile are made again.
pub(super) fn load_kind(name: &str, expected: Option<ProfileKind>) -> Option<Result<Arc<IccProfile>, CmsError>> {
    loop {
        let candidate = match candidate_kind(name, expected)? {
            Ok(candidate) => candidate,
            Err(e) => return Some(Err(e)),
        };
        if try_commit(std::slice::from_ref(&candidate)) {
            return Some(Ok(candidate.profile));
        }
    }
}

/// A read validated without pinning. Commit only after the whole request has been accepted.
pub(super) struct Candidate {
    entry: Installed,
    folder_generation: u64,
    readings: u64,
    pub(super) profile: Arc<IccProfile>,
}

/// Pin the entire selection if it is still current. A conflict calls for staging it again.
pub(super) fn try_commit(candidates: &[Candidate]) -> bool {
    #[cfg(test)]
    if let Some(change) = tests::BEFORE_COMMIT.with_borrow_mut(Option::take) {
        change();
    }
    let mut st = state();
    for candidate in candidates {
        if st.folder_generation != candidate.folder_generation
            || match st.pinned(&candidate.entry.name) {
                Some(p) => !Arc::ptr_eq(p, &candidate.profile),
                None => st.readings != candidate.readings || !st.listed.contains(&candidate.entry),
            }
        {
            return false;
        }
    }
    for candidate in candidates {
        if st.pinned(&candidate.entry.name).is_none() {
            st.loaded.push((candidate.entry.clone(), candidate.profile.clone()));
            st.retry_names.remove(&candidate.entry.name);
            st.retry_paths.remove(&candidate.entry.name);
            st.epoch = st.epoch.wrapping_add(1);
        }
    }
    st.publish_document_retry();
    true
}

/// Those of `names` that no drawing or conversion waits for.
pub(super) fn not_waited_for<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let st = state();
    names.into_iter().filter(|name| !st.retry_names.contains(*name)).collect()
}

/// Renew the waits for assignments a pane could not resolve while drawing.
pub(super) fn wait_for_failed(name: &str, kind: ProfileKind) {
    let mut st = state();
    if st.folders.is_empty() || st.pinned(name).is_some() {
        return;
    }
    let readings = st.readings;
    let profile = (name.to_owned(), kind);
    let known = st.load_failed.contains(name)
        || st.pane_waits.contains_key(&profile)
        || st.listed.iter().any(|entry| entry.name == name && entry.kind != kind);
    if known && st.pane_waits.insert(profile, readings) != Some(readings) {
        st.epoch = st.epoch.wrapping_add(1);
    }
}

/// Stop looking again for `names`, which a refused request asked for, except those the active
/// document is assigned and the proof device.
pub(super) fn release_refused(names: &[&str]) {
    let mut st = state();
    for name in names {
        if st.is_active_target(name) {
            continue;
        }
        st.retry_paths.remove(*name);
        if st.retry_names.remove(*name) {
            st.epoch = st.epoch.wrapping_add(1);
        }
    }
}

pub(super) fn candidate(name: &str) -> Option<Result<Candidate, CmsError>> {
    candidate_kind(name, None)
}

pub(super) fn wrong_kind(name: &str, expected: ProfileKind) -> CmsError {
    CmsError::Unsupported(format!("{name} is not {} profile", if expected == ProfileKind::Rgb { "an RGB" } else { "a CMYK" }))
}

pub(super) fn catalog_revision() -> (u64, u64) {
    let st = state();
    (st.folder_generation, st.readings)
}

/// Refresh a stale catalog before staging any of the profiles in a selection that needs it.
pub(super) fn refresh_for<'a>(profiles: impl IntoIterator<Item = (&'a str, Option<ProfileKind>)>) {
    let refresh = {
        let st = state();
        !st.folders.is_empty()
            && st.listing_is_stale()
            && profiles.into_iter().any(|(name, expected)| {
                st.pinned(name).is_none()
                    && (st.retry_names.contains(name)
                        || st.failed.contains_key(name)
                        || st.listed.iter().find(|entry| entry.name == name).is_none_or(|entry| expected.is_some_and(|kind| entry.kind != kind)))
            })
    };
    if refresh {
        listing_details(false);
    }
}

pub(super) fn candidate_in_listing(name: &str, kind: ProfileKind) -> Option<Result<Candidate, CmsError>> {
    candidate_using(name, Some(kind), false)
}

pub(super) fn candidate_kind(name: &str, expected: Option<ProfileKind>) -> Option<Result<Candidate, CmsError>> {
    candidate_using(name, expected, true)
}

fn candidate_using(name: &str, expected: Option<ProfileKind>, refresh: bool) -> Option<Result<Candidate, CmsError>> {
    loop {
        if refresh {
            refresh_for([(name, expected)]);
        }
        let (entry, folder_generation, readings, epoch) = {
            let mut st = state();
            if let Some(p) = st.pinned(name) {
                if let Some(kind) = expected.filter(|kind| *kind != p.kind) {
                    return Some(Err(wrong_kind(name, kind)));
                }
                let entry = st.loaded.iter().find(|(entry, _)| entry.name == name)?.0.clone();
                return Some(Ok(Candidate { entry, folder_generation: st.folder_generation, readings: st.readings, profile: p.clone() }));
            }
            if let Some(e) = st.failed.get(name) {
                return Some(Err(e.clone()));
            }
            let Some(entry) = st.listed.iter().find(|p| p.name == name).cloned() else {
                st.retry_active_profile(name);
                return None;
            };
            if let Some(kind) = expected.filter(|kind| *kind != entry.kind) {
                st.retry_active_profile(name);
                return Some(Err(wrong_kind(name, kind)));
            }
            if st.retry_names.insert(name.to_string()) {
                st.epoch = st.epoch.wrapping_add(1);
            }
            (entry, st.folder_generation, st.readings, st.epoch)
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
        let recovered = read.is_ok() && st.load_failed.remove(name);
        if read.is_ok() {
            st.retry_names.remove(name);
            st.retry_paths.remove(name);
            st.pane_waits.retain(|(name, kind), _| name != &entry.name || *kind != entry.kind);
        }
        if let Err(e) = &read {
            st.load_failed.insert(name.to_string());
            st.retry_names.insert(name.to_string());
            st.failed.insert(name.to_string(), e.clone());
            // A failed alias load can leave an invalid parse cached under a different path.
            let paths = std::iter::once(entry.path.clone()).chain(st.alias_sources.get(&entry.path).cloned());
            for path in paths {
                st.seen.remove(&path);
                st.retry_paths.entry(name.to_string()).or_default().insert(path);
            }
        }
        st.epoch = st.epoch.wrapping_add(1);
        drop(st);
        if recovered {
            super::installed_changed();
        }
        return Some(read.map(|profile| Candidate { entry, folder_generation, readings, profile }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cms::{self, ColorSettings, icc_bytes};

    std::thread_local! {
        pub(super) static RESCAN_AFTER_LOAD_READ: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        pub(super) static AFTER_LOAD_READ: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
        pub(super) static BEFORE_COMMIT: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    }

    fn in_own_process(name: &str) -> bool {
        let full = format!("cms::installed::tests::{name}");
        if std::env::var("VC_INSTALLED_EXACT_TEST").as_deref() == Ok(full.as_str()) {
            return true;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &full, "--nocapture"])
            .env("VC_INSTALLED_EXACT_TEST", &full)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.lines().any(|line| line.starts_with("test result: ok. 1 passed; 0 failed;")),
            "{full}: expected exactly one passing child test\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        false
    }

    #[test]
    #[should_panic(expected = "expected exactly one passing child test")]
    fn isolated_icc_tests_reject_an_unmatched_selector() {
        in_own_process("renamed_or_missing_test");
    }

    #[cfg(unix)]
    #[test]
    fn an_icc_file_is_opened_without_waiting_for_a_writer() {
        let f = Folders::new("nonblocking-profile-file");
        let path = f.dir.join("profile.icc");
        std::fs::write(&path, b"test").unwrap();
        let file = open_profile_file(&path).unwrap();
        assert!(rustix::fs::fcntl_getfl(&file).unwrap().contains(rustix::fs::OFlags::NONBLOCK));
        drop(file);
        std::fs::remove_file(&path).unwrap();
        assert!(std::process::Command::new("mkfifo").arg(&path).status().unwrap().success());
        assert_eq!(open_profile_file(&path).unwrap_err().kind(), ErrorKind::InvalidInput);
    }

    #[test]
    fn equivalent_contexts_share_a_proof_table() {
        if !in_own_process("equivalent_contexts_share_a_proof_table") {
            return;
        }
        let proof = cms::ProofSetup { target: cms::ProofTarget::WorkingCmyk, ..Default::default() };
        let a = cms::Cms::default().proof_lut(&proof);
        let b = cms::Cms::default().proof_lut(&proof);
        assert!(Arc::ptr_eq(&a, &b));
        let coated = cms::Cms::new(&ColorSettings { cmyk: cms::FOGRA51_CMYK.into(), ..Default::default() }).unwrap();
        assert!(!Arc::ptr_eq(&a, &coated.proof_lut(&proof)));
    }

    #[test]
    fn io_warnings_translate_a_template() {
        let warning = ScanWarning::Io("proof.icc: access denied".into());
        let message = warning.message(|key| {
            assert!(key.contains("{detail}"));
            assert!(!key.contains("proof.icc"));
            "Profile unavailable ({detail})".into()
        });
        assert_eq!(message, "Profile unavailable (proof.icc: access denied)");
    }

    #[test]
    fn a_document_assignment_missing_from_the_catalog_recovers_after_installation() {
        if !in_own_process("a_document_assignment_missing_from_the_catalog_recovers_after_installation") {
            return;
        }
        let folder = Folders::new("missing-document-profile");
        let name = "Test Missing Document RGB";
        use_folders(vec![folder.dir.clone()]);
        cms::use_document_profiles(Some(name), None);
        assert!(retry_after().is_some());

        let path = folder.dir.join("installed.icc");
        let bytes = described(cms::DISPLAY_P3, name);
        std::fs::write(&path, vec![0; bytes.len()]).unwrap();
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        set_listing_age(FRESH);
        refresh_failed();
        assert_ne!(cms::active().settings().rgb, name);
        std::fs::write(&path, bytes).unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
        let readings = state().readings;
        assert!(cms::rgb_is_srgb());
        assert_eq!(state().readings, readings, "conversions reuse the fallback while the listing is fresh");
        set_listing_age(FRESH);
        refresh_failed();
        assert_eq!(cms::active().settings().rgb, name);
        cms::use_document_profiles(None, None);
        assert!(retry_after().is_none());

        let next = "Test Document ICC Recovered on Sync";
        cms::use_document_profiles(Some(next), None);
        std::fs::write(folder.dir.join("later.icc"), described(cms::PROPHOTO_RGB, next)).unwrap();
        set_listing_age(FRESH);
        assert!(cms::use_document_profiles(Some(next), None));
        assert_eq!(cms::active().settings().rgb, next);
        assert!(retry_after().is_none());

        let removed = "Test Document ICC Removed Before Use";
        let path = folder.dir.join("removed.icc");
        std::fs::write(&path, described(cms::DISPLAY_P3, removed)).unwrap();
        rescan();
        std::fs::remove_file(path).unwrap();
        track_proof_target(Some((removed, ProfileKind::Rgb)));
        cms::use_document_profiles(Some(removed), None);
        assert!(retry_after().is_some());
        cms::use_document_profiles(None, None);
        assert!(retry_after().is_some(), "the proof device still needs the profile");
        track_proof_target(None);
        assert!(retry_after().is_none());
    }

    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[cfg(windows)]
    #[test]
    fn windows_identity_probes_have_a_separate_limit() {
        let folder = Folders::new("identity-probes");
        let path = folder.dir.join("profile.icc");
        std::fs::write(&path, []).unwrap();
        let mut budget = DirectoryBudget { remaining: 10, warned: false, windows_identity_probes: 1, identity_warning: false };
        let mut warnings = Vec::new();
        budget.file_identity(&path, &mut warnings);
        assert!(warnings.is_empty());
        for _ in 0..2 {
            assert!(matches!(budget.file_identity(&path, &mut warnings), FileIdentity::Path(_)));
        }
        assert!(matches!(warnings.as_slice(), [ScanWarning::IdentityLimit]));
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
        let mut p = craft_cms::Profile::parse(&icc_bytes(builtin).unwrap()).unwrap();
        p.description = name.into();
        super::super::icc::encode(&p.with_encoded_bytes())
    }

    #[test]
    fn opting_out_preserves_pinned_profiles_and_clears_discovery_state() {
        if !in_own_process("opting_out_preserves_pinned_profiles_and_clears_discovery_state") {
            return;
        }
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
            retry_paths: HashMap::from([("Unresolved RGB".into(), HashSet::from([PathBuf::from("unresolved.icc")]))]),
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
        st.publish_document_retry();
    }

    #[test]
    fn lists_rgb_and_cmyk_profiles_and_skips_the_rest() {
        if !in_own_process("lists_rgb_and_cmyk_profiles_and_skips_the_rest") {
            return;
        }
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
        if !in_own_process("a_new_profile_is_resolved_by_name_after_the_listing_expires") {
            return;
        }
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
        if !in_own_process("a_profile_without_a_description_is_named_by_its_file") {
            return;
        }
        let f = Folders::new("stem");
        let mut p = craft_cms::Profile::parse(&icc_bytes(cms::DISPLAY_P3).unwrap()).unwrap();
        p.description.clear();
        std::fs::write(f.dir.join("Studio Monitor.icc"), super::super::icc::encode(&p.with_encoded_bytes())).unwrap();
        use_folders(vec![f.dir.clone()]);
        assert_eq!(names(&rescan()), [("Studio Monitor", ProfileKind::Rgb)]);
    }

    #[test]
    fn the_limits_stop_the_reading() {
        if !in_own_process("the_limits_stop_the_reading") {
            return;
        }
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
        let all = Limits { depth: 3, files: 10, entries: MAX_ENTRIES, bytes: MAX_BYTES };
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
        if !in_own_process("a_second_reading_parses_only_new_and_changed_files") {
            return;
        }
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
        if !in_own_process("a_file_that_could_not_be_read_is_read_again_and_named_in_the_warnings") {
            return;
        }
        let f = Folders::new("retry");
        let path = f.dir.join("press.icc");
        std::fs::write(&path, described(cms::GENERIC_CMYK, "Test Retry CMYK")).unwrap();
        std::fs::write(f.dir.join("broken.icc"), b"not a profile").unwrap();
        let mut st = State { folders: vec![f.dir.clone()], ..State::default() };
        let fail = std::cell::Cell::new(true);
        let denied = format!("{}: denied", path.display());
        let reader = |p: &Path, len, modified, identity: &FileIdentity, max| {
            if fail.get() && p == path.as_path() { Err(denied.clone()) } else { read_one(p, len, modified, identity, max) }
        };
        read_using(&mut st, LIMITS, false, reader);
        assert!(st.listed.is_empty());
        assert_eq!(warning_messages(&st.warnings), [format!("Could not read an installed color profile or folder ({denied})")]);
        // Access comes back without the file changing.
        fail.set(false);
        read_using(&mut st, LIMITS, false, reader);
        assert_eq!(names(&st.listed), [("Test Retry CMYK", ProfileKind::Cmyk)]);
        assert!(st.warnings.is_empty(), "{:?}", st.warnings);
        assert_eq!(st.parsed, 3, "the file that could not be read is read again, the one holding no profile is not");
    }

    #[test]
    fn a_folder_that_cannot_be_read_is_named_in_the_warnings() {
        if !in_own_process("a_folder_that_cannot_be_read_is_named_in_the_warnings") {
            return;
        }
        let f = Folders::new("warn");
        let file = f.dir.join("not-a-folder");
        std::fs::write(&file, b"x").unwrap();
        use_folders(vec![f.dir.join("missing"), file.clone()]);
        assert!(rescan().is_empty());
        let w = warnings();
        assert_eq!(w.len(), 1, "a folder that does not exist is not named: {w:?}");
        assert!(w[0].contains(&format!("{}: ", file.display())), "{w:?}");
    }

    #[test]
    fn a_listed_profile_that_cannot_be_read_is_read_again_after_the_next_reading() {
        if !in_own_process("a_listed_profile_that_cannot_be_read_is_read_again_after_the_next_reading") {
            return;
        }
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
        if !in_own_process("a_failed_load_during_a_reading_can_be_retried") {
            return;
        }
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
        if !in_own_process("a_profile_that_could_not_be_read_for_a_setting_is_checked_at_the_next_reading") {
            return;
        }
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
        if !in_own_process("a_profile_that_could_not_be_read_is_tried_again_once_the_listing_is_old") {
            return;
        }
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
        if !in_own_process("a_profile_left_out_after_a_failed_load_is_listed_and_loaded_when_it_returns") {
            return;
        }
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
        if !in_own_process("of_two_profiles_with_one_name_the_first_by_path_is_listed") {
            return;
        }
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
        if !in_own_process("installed_profiles_are_listed_and_used_by_name_and_a_loaded_one_wins") {
            return;
        }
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
        if !in_own_process("without_folders_nothing_is_listed") {
            return;
        }
        let _f = Folders::new("none");
        use_folders(Vec::new());
        assert!(rescan().is_empty());
        assert!(cms::profiles().iter().all(|p| !p.system));
    }

    #[test]
    fn manual_scan_reparses_unchanged_metadata_including_invalid_content() {
        if !in_own_process("manual_scan_reparses_unchanged_metadata_including_invalid_content") {
            return;
        }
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
        if !in_own_process("an_in_flight_success_cannot_restore_a_reset_configuration") {
            return;
        }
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
        if !in_own_process("failed_proof_recovers_at_a_frame_boundary_without_an_explicit_scan") {
            return;
        }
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
        if !in_own_process("a_rescan_during_a_successful_load_retries_the_current_listing") {
            return;
        }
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
        if !in_own_process("an_in_flight_error_cannot_populate_a_reset_state") {
            return;
        }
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
    fn a_document_can_replace_one_space_after_the_working_catalog_is_reset() {
        if !in_own_process("a_document_can_replace_one_space_after_the_working_catalog_is_reset") {
            return;
        }
        let f = Folders::new("retained-working-space");
        let name = "Retained Working CMYK";
        let bytes = described(cms::GENERIC_CMYK, name);
        std::fs::write(f.dir.join("working.icc"), &bytes).unwrap();
        use_folders(vec![f.dir.clone()]);
        cms::set_active(&ColorSettings { cmyk: name.into(), ..Default::default() }).unwrap();
        use_folders(Vec::new());

        let document = cms::for_document(Some(cms::DISPLAY_P3), None);
        assert_eq!(document.settings().rgb, cms::DISPLAY_P3);
        assert_eq!(document.settings().cmyk, name);
        assert_eq!(document.cmyk_icc_bytes().unwrap().as_ref(), bytes);
    }

    #[test]
    fn activating_a_profile_retries_a_moved_file_after_the_listing_expires() {
        if !in_own_process("activating_a_profile_retries_a_moved_file_after_the_listing_expires") {
            return;
        }
        let f = Folders::new("moved-profile");
        let name = "Moved Installed RGB";
        let old = f.dir.join("before.icc");
        let new = f.dir.join("after.icc");
        std::fs::write(&old, described(cms::DISPLAY_P3, name)).unwrap();
        use_folders(vec![f.dir.clone()]);
        assert_eq!(list()[0].path, old);
        std::fs::rename(old, &new).unwrap();
        set_listing_age(FRESH);

        let settings = ColorSettings { rgb: name.into(), ..Default::default() };
        assert_eq!(cms::Cms::new(&settings).unwrap().settings(), &settings);
        assert_eq!(list()[0].path, new);
    }

    #[test]
    fn active_assignments_retry_only_after_the_failed_listing_expires() {
        if !in_own_process("active_assignments_retry_only_after_the_failed_listing_expires") {
            return;
        }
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
        if !in_own_process("assignment_selection_restarts_when_a_profile_recovers_during_construction") {
            return;
        }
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
        if !in_own_process("carried_profiles_live_only_while_an_owner_or_context_needs_them") {
            return;
        }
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
        if !in_own_process("carried_profile_release_invalidates_proof_tables_after_the_last_snapshot") {
            return;
        }
        let _f = Folders::new("carried-proof-release");
        let name = "Expired Proof Device RGB";
        let bytes = described(cms::DISPLAY_P3, name);
        let (info, owner) = cms::register_document_icc(&bytes, name).unwrap();
        let snapshot = owner.clone();
        let context = cms::Cms::default();
        let proof = cms::ProofSetup { target: cms::ProofTarget::Rgb(info.name.clone()), preserve_numbers: true, ..Default::default() };
        let before = context.proof_lut(&proof);
        drop(owner);
        assert!(Arc::ptr_eq(&before, &context.proof_lut(&proof)), "a live snapshot keeps the same device");
        let gray = cms::icc_bytes(cms::GRAY).unwrap();
        assert!(cms::register_document_icc(&gray, "Invalid Carried RGB").is_err());
        assert!(Arc::ptr_eq(&before, &context.proof_lut(&proof)), "a rejected profile does not invalidate the device");
        drop(snapshot);
        assert!(cms::profile(&info.name).is_none(), "numeric tables do not keep profile bytes alive");
        let after = context.proof_lut(&proof);
        assert!(!Arc::ptr_eq(&before, &after), "the expired device invalidates cached proof tables");
        assert_ne!(before.apply([0.3, 0.5, 0.7]), after.apply([0.3, 0.5, 0.7]));
    }

    #[test]
    fn carried_profiles_stay_separate_from_an_unreadable_installed_name() {
        if !in_own_process("carried_profiles_stay_separate_from_an_unreadable_installed_name") {
            return;
        }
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

    #[test]
    fn a_listed_profile_with_unreadable_bytes_is_not_retained() {
        if !in_own_process("a_listed_profile_with_unreadable_bytes_is_not_retained") {
            return;
        }
        let f = Folders::new("retain-unreadable");
        let name = "Unreadable Printer RGB";
        let path = f.dir.join("rgb.icc");
        std::fs::write(&path, described(cms::DISPLAY_P3, name)).unwrap();
        use_folders(vec![f.dir.clone()]);
        rescan();
        set_listing_age(Duration::ZERO);
        std::fs::remove_file(&path).unwrap();

        assert!(cms::profile(name).unwrap().system);
        assert!(cms::RetainedProfile::resolve(name).is_none());
    }

    #[test]
    fn carried_comparisons_do_not_pin_different_installed_bytes() {
        if !in_own_process("carried_comparisons_do_not_pin_different_installed_bytes") {
            return;
        }
        let f = Folders::new("rejected-pins");
        let name = "Unselected RGB";
        let path = f.dir.join("rgb.icc");
        let original = described(cms::DISPLAY_P3, name);
        let replacement = described(cms::WIDE_GAMUT_RGB, name);
        std::fs::write(&path, &original).unwrap();
        use_folders(vec![f.dir.clone()]);
        rescan();
        let (carried, owner) = cms::register_document_icc(&replacement, name).unwrap();
        assert_ne!(carried.name, name);
        assert!(state().loaded.is_empty(), "comparing different embedded bytes must not pin the installed file");
        set_listing_age(FRESH);
        refresh_failed();
        assert!(state().loaded.is_empty(), "an idle recovery pass must not pin an unselected profile");
        std::fs::write(&path, &replacement).unwrap();
        rescan();
        cms::validate_profiles(&[(name, ProfileKind::Rgb), (cms::DEVICE_CMYK, ProfileKind::Cmyk)]).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(cms::icc_bytes(name).unwrap().as_ref(), replacement);
        assert_eq!(cms::icc_bytes(&carried.name).unwrap().as_ref(), replacement);
        drop(owner);
        use_folders(vec![f.dir.clone()]);
        std::fs::write(&path, &original).unwrap();
        rescan();
        let (same, owner) = cms::register_document_icc(&original, name).unwrap();
        assert!(same.system && owner.is_none(), "matching carried bytes select the installed profile");
        std::fs::remove_file(&path).unwrap();
        assert_eq!(cms::icc_bytes(name).unwrap().as_ref(), original, "an accepted matching registration pins its bytes");
    }

    #[test]
    fn prepared_profiles_reject_a_reset_or_conflicting_pin() {
        if !in_own_process("prepared_profiles_reject_a_reset_or_conflicting_pin") {
            return;
        }
        let f = Folders::new("prepared-generation");
        let name = "Prepared RGB";
        let path = f.dir.join("rgb.icc");
        std::fs::write(&path, described(cms::DISPLAY_P3, name)).unwrap();
        use_folders(vec![f.dir.clone()]);
        rescan();
        let candidate = candidate(name).unwrap().unwrap();
        use_folders(vec![f.dir.clone()]);
        rescan();
        assert!(!try_commit(&[candidate]));
        assert!(state().loaded.is_empty());
        let removed = super::candidate(name).unwrap().unwrap();
        std::fs::remove_file(&path).unwrap();
        rescan();
        assert!(!try_commit(&[removed]), "a candidate omitted by a concurrent scan cannot be committed");
        assert!(state().loaded.is_empty());
        std::fs::write(&path, described(cms::DISPLAY_P3, name)).unwrap();
        rescan();
        let before_rescan = super::candidate(name).unwrap().unwrap();
        std::fs::write(&path, described(cms::WIDE_GAMUT_RGB, name)).unwrap();
        rescan();
        assert!(!try_commit(&[before_rescan]), "a rescan of the same path and name invalidates an unpinned read");
        assert!(state().loaded.is_empty());
        let candidate = super::candidate(name).unwrap().unwrap();
        std::fs::write(&path, described(cms::DISPLAY_P3, name)).unwrap();
        load(name).unwrap().unwrap();
        assert!(!try_commit(&[candidate]));
        assert_eq!(cms::icc_bytes(name).unwrap().as_ref(), described(cms::DISPLAY_P3, name));
    }

    #[test]
    fn rejected_working_context_leaves_the_other_profile_unpinned() {
        if !in_own_process("rejected_working_context_leaves_the_other_profile_unpinned") {
            return;
        }
        let f = Folders::new("working-context-validation");
        let name = "Working RGB Selection";
        let path = f.dir.join("rgb.icc");
        std::fs::write(&path, described(cms::DISPLAY_P3, name)).unwrap();
        use_folders(vec![f.dir.clone()]);
        rescan();

        let settings = ColorSettings { rgb: name.into(), cmyk: "Missing Working CMYK".into(), ..Default::default() };
        assert!(cms::Cms::new(&settings).is_err());
        assert!(state().loaded.is_empty(), "a rejected working context cannot keep earlier bytes");

        let replacement = described(cms::WIDE_GAMUT_RGB, name);
        std::fs::write(&path, &replacement).unwrap();
        rescan();
        let chosen = ColorSettings { cmyk: cms::DEVICE_CMYK.into(), ..settings };
        cms::Cms::new(&chosen).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(cms::icc_bytes(name).unwrap().as_ref(), replacement);
    }

    #[test]
    fn working_profiles_use_the_same_catalog_after_a_refresh() {
        if !in_own_process("working_profiles_use_the_same_catalog_after_a_refresh") {
            return;
        }
        let f = Folders::new("working-refresh");
        let rgb = "Working Refresh RGB";
        let cmyk = "Working Refresh CMYK";
        let rgb_path = f.dir.join("rgb.icc");
        let cmyk_path = f.dir.join("cmyk.icc");
        std::fs::write(&rgb_path, described(cms::DISPLAY_P3, rgb)).unwrap();
        use_folders(vec![f.dir.clone()]);
        assert_eq!(names(&rescan()), [(rgb, ProfileKind::Rgb)]);
        let replacement = described(cms::WIDE_GAMUT_RGB, rgb);
        std::fs::write(&rgb_path, &replacement).unwrap();
        std::fs::write(&cmyk_path, described(cms::GENERIC_CMYK, cmyk)).unwrap();
        let settings = ColorSettings { rgb: rgb.into(), cmyk: cmyk.into(), ..Default::default() };

        set_listing_age(Duration::ZERO);
        assert!(cms::Cms::new(&settings).is_err(), "a fresh listing still defers a miss");
        assert!(state().loaded.is_empty(), "the rejected selection pins neither profile");
        set_listing_age(FRESH);
        let resolved = cms::Cms::new(&settings).expect("both profiles resolve in the first request after expiry");
        assert_eq!(resolved.settings(), &settings);
        assert_eq!(state().readings, 2, "the miss triggers one refresh");
        std::fs::remove_file(&rgb_path).unwrap();
        std::fs::remove_file(&cmyk_path).unwrap();
        assert_eq!(cms::icc_bytes(rgb).unwrap().as_ref(), replacement);
        assert_eq!(cms::icc_bytes(cmyk).unwrap().as_ref(), described(cms::GENERIC_CMYK, cmyk));
    }

    #[test]
    fn profile_selection_retries_a_competing_pin() {
        if !in_own_process("profile_selection_retries_a_competing_pin") {
            return;
        }
        let f = Folders::new("selection-pin");
        let name = "Competing Selection RGB";
        let path = f.dir.join("rgb.icc");
        let bytes = described(cms::DISPLAY_P3, name);
        std::fs::write(&path, &bytes).unwrap();
        use_folders(vec![f.dir.clone()]);
        rescan();
        BEFORE_COMMIT.with_borrow_mut(|hook| {
            *hook = Some(Box::new(move || {
                load(name).unwrap().unwrap();
                std::fs::remove_file(path).unwrap();
            }))
        });

        cms::validate_profile(name, ProfileKind::Rgb).expect("assignment should accept the profile already pinned by another consumer");
        assert_eq!(cms::icc_bytes(name).unwrap().as_ref(), bytes);
    }

    #[test]
    fn working_profiles_restage_together_after_a_concurrent_scan() {
        if !in_own_process("working_profiles_restage_together_after_a_concurrent_scan") {
            return;
        }
        let f = Folders::new("selection-rescan");
        let rgb = "Concurrent Scan RGB";
        let cmyk = "Concurrent Scan CMYK";
        let rgb_path = f.dir.join("rgb.icc");
        let cmyk_path = f.dir.join("cmyk.icc");
        let cmyk_bytes = described(cms::GENERIC_CMYK, cmyk);
        std::fs::write(&rgb_path, described(cms::DISPLAY_P3, rgb)).unwrap();
        std::fs::write(&cmyk_path, &cmyk_bytes).unwrap();
        use_folders(vec![f.dir.clone()]);
        let listing = rescan();
        let replacement = described(cms::WIDE_GAMUT_RGB, rgb);
        let replace_with = replacement.clone();
        BEFORE_COMMIT.with_borrow_mut(|hook| {
            *hook = Some(Box::new(move || {
                std::fs::write(rgb_path, replace_with).unwrap();
                assert_eq!(rescan(), listing, "a rescan can keep the same names and paths while the bytes change");
            }))
        });

        let settings = ColorSettings { rgb: rgb.into(), cmyk: cmyk.into(), ..Default::default() };
        let resolved = cms::Cms::new(&settings).expect("a concurrent scan should restage both working profiles");
        assert_eq!(resolved.settings(), &settings);
        std::fs::remove_file(f.dir.join("rgb.icc")).unwrap();
        std::fs::remove_file(cmyk_path).unwrap();
        assert_eq!(cms::icc_bytes(rgb).unwrap().as_ref(), replacement);
        assert_eq!(cms::icc_bytes(cmyk).unwrap().as_ref(), cmyk_bytes);
    }

    #[test]
    fn matching_carried_profile_retries_a_competing_pin() {
        if !in_own_process("matching_carried_profile_retries_a_competing_pin") {
            return;
        }
        let f = Folders::new("carried-pin");
        let name = "Concurrent Carried RGB";
        let bytes = described(cms::DISPLAY_P3, name);
        std::fs::write(f.dir.join("rgb.icc"), &bytes).unwrap();
        use_folders(vec![f.dir.clone()]);
        rescan();
        BEFORE_COMMIT.with_borrow_mut(|hook| {
            *hook = Some(Box::new(move || {
                load(name).unwrap().unwrap();
            }))
        });

        let (profile, owner) = cms::register_document_icc(&bytes, name).unwrap();
        assert!(profile.system && owner.is_none(), "the embedded bytes already match the installed profile");
        assert_eq!(profile.name, name);
    }

    #[test]
    fn a_listing_at_the_file_cap_warns_of_possible_omissions() {
        if !in_own_process("a_listing_at_the_file_cap_warns_of_possible_omissions") {
            return;
        }
        let f = Folders::new("exact-file-cap");
        let name = "Only ICC Candidate";
        std::fs::write(f.dir.join("only.icc"), described(cms::DISPLAY_P3, name)).unwrap();
        let mut st = State { folders: vec![f.dir.clone()], ..State::default() };
        read(&mut st, Limits { files: 1, ..LIMITS });
        assert_eq!(names(&st.listed), [(name, ProfileKind::Rgb)]);
        assert!(
            warning_messages(&st.warnings).iter().any(|w| w.contains("may be incomplete") && w.contains("profile file limit")),
            "the cap alone does not prove any candidates were omitted: {:?}",
            st.warnings
        );
    }

    #[test]
    fn file_budget_rejects_new_identities_in_later_roots() {
        if !in_own_process("file_budget_rejects_new_identities_in_later_roots") {
            return;
        }
        let f = Folders::new("file-budget-roots");
        let first = f.dir.join("a");
        let nested = first.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("a.icc"), described(cms::DISPLAY_P3, "Within File Budget")).unwrap();
        let later = f.dir.join("b");
        std::fs::create_dir(&later).unwrap();
        std::fs::write(later.join("b.icc"), described(cms::DISPLAY_P3, "Beyond File Budget")).unwrap();
        let unreadable_root = f.dir.join("z-file");
        std::fs::write(&unreadable_root, []).unwrap();
        let mut st = State { folders: vec![first, later, unreadable_root.clone()], ..State::default() };

        read(&mut st, Limits { files: 1, ..LIMITS });
        assert_eq!(names(&st.listed), [("Within File Budget", ProfileKind::Rgb)]);
        assert!(st.warnings.iter().any(|w| matches!(w, ScanWarning::FileLimit)));
        assert!(st.warnings.iter().any(|w| matches!(w, ScanWarning::Io(_))), "the entry-bounded walk continues through later roots");
        assert!(warning_messages(&st.warnings).iter().any(|w| w.contains("profile file limit")));

        read(&mut st, LIMITS);
        assert_eq!(st.listed.len(), 2);
        assert!(warning_messages(&st.warnings).iter().any(|w| w.contains(unreadable_root.to_str().unwrap())));
    }

    #[test]
    fn directory_entry_budget_is_shared_and_reports_incomplete_scans() {
        if !in_own_process("directory_entry_budget_is_shared_and_reports_incomplete_scans") {
            return;
        }
        let f = Folders::new("entry-budget");
        for i in 0..6 {
            std::fs::write(f.dir.join(format!("{i}.txt")), b"not a profile").unwrap();
        }
        let mut st = State { folders: vec![f.dir.clone()], ..State::default() };
        read(&mut st, Limits { entries: 2, ..LIMITS });
        assert!(warning_messages(&st.warnings).iter().any(|w| w.contains("incomplete") && w.contains("directory entry")));
        assert_eq!(st.parsed, 0);
        read(&mut st, Limits { entries: 6, ..LIMITS });
        assert!(st.warnings.is_empty(), "using the full budget still gives a complete listing when nothing was skipped");
        let first = f.dir.join("first");
        let second = f.dir.join("second");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        std::fs::write(first.join("a.icc"), described(cms::DISPLAY_P3, "Entry First RGB")).unwrap();
        std::fs::write(second.join("b.icc"), described(cms::WIDE_GAMUT_RGB, "Entry Second RGB")).unwrap();
        st.folders = vec![first, second];
        read(&mut st, Limits { entries: 1, ..LIMITS });
        let limited = st.listed.len();
        assert!(warning_messages(&st.warnings).iter().any(|w| w.contains("incomplete")));
        read(&mut st, LIMITS);
        assert!(st.warnings.is_empty() && st.listed.len() > limited, "the budget is shared across roots");

        let nested = f.dir.join("nested");
        let subfolder = nested.join("press");
        std::fs::create_dir_all(&subfolder).unwrap();
        std::fs::write(subfolder.join("press.icc"), described(cms::DISPLAY_P3, "Nested Press RGB")).unwrap();
        st.folders = vec![nested];
        read(&mut st, Limits { entries: 1, ..LIMITS });
        assert!(st.listed.is_empty() && warning_messages(&st.warnings).iter().any(|w| w.contains("incomplete")));
        read(&mut st, Limits { entries: 2, ..LIMITS });
        assert!(st.warnings.is_empty() && names(&st.listed) == [("Nested Press RGB", ProfileKind::Rgb)]);
        st.folders = vec![f.dir.join("0.txt")];
        read(&mut st, LIMITS);
        assert!(!st.warnings.is_empty(), "enumeration errors also mark an incomplete result");
    }

    #[test]
    fn entry_budget_warning_translates_before_inserting_the_directory() {
        if !in_own_process("entry_budget_warning_translates_before_inserting_the_directory") {
            return;
        }
        let f = Folders::new("entry-budget-translation");
        let key = "{path}: installed color profile listing is incomplete: directory entry limit reached";
        for name in ["first", "second {path}"] {
            let root = f.dir.join(name);
            std::fs::create_dir(&root).unwrap();
            std::fs::write(root.join("one.txt"), []).unwrap();
            std::fs::write(root.join("two.txt"), []).unwrap();
            let mut st = State { folders: vec![root.clone()], ..State::default() };
            read(&mut st, Limits { entries: 1, ..LIMITS });
            assert_eq!(st.warnings.len(), 1);
            let translated = st.warnings[0].message(|template| {
                assert_eq!(template, key, "the lookup key is independent of the directory");
                "Limite atteinte dans {path}".into()
            });
            assert_eq!(translated, format!("Limite atteinte dans {}", root.display()));
        }
    }

    #[test]
    fn entry_budget_skips_subdirectories_and_later_roots_but_keeps_collected_profiles() {
        if !in_own_process("entry_budget_skips_subdirectories_and_later_roots_but_keeps_collected_profiles") {
            return;
        }
        let f = Folders::new("entry-budget-traversal");
        let root = f.dir.join("a");
        for name in ["a-nested", "c-nested"] {
            let nested = root.join(name);
            std::fs::create_dir_all(&nested).unwrap();
            std::fs::write(nested.join("extra.txt"), []).unwrap();
        }
        let profile = root.join("b.icc");
        std::fs::write(&profile, []).unwrap();
        let later = f.dir.join("z-file");
        std::fs::write(&later, []).unwrap();
        let mut st = State { folders: vec![root, later], ..State::default() };
        let reader = |path: &Path, _, _, _: &FileIdentity, _| {
            Ok(Some((Installed { name: "Within Entry Budget".into(), kind: ProfileKind::Rgb, path: path.into() }, true)))
        };

        read_using(&mut st, Limits { entries: 3, ..LIMITS }, false, reader);
        assert_eq!(names(&st.listed), [("Within Entry Budget", ProfileKind::Rgb)]);
        assert_eq!(st.warnings.len(), 1, "only the exhausted budget is reported: {:?}", st.warnings);
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn an_unreadable_icc_path_does_not_hide_a_readable_alias() {
        if !in_own_process("an_unreadable_icc_path_does_not_hide_a_readable_alias") {
            return;
        }
        for first_disappears in [true, false] {
            let f = Folders::new("readable-alias");
            let first = f.dir.join("a.icc");
            let alias = f.dir.join("b.icc");
            std::fs::write(&first, []).unwrap();
            std::fs::hard_link(&first, &alias).unwrap();
            let mut st = State { folders: vec![f.dir.clone(), f.dir.clone()], ..State::default() };
            let reader = |path: &Path, _, _, _: &FileIdentity, _| {
                if path == first {
                    if first_disappears {
                        std::fs::remove_file(&first).unwrap();
                    }
                    Err("the first path could not be opened".into())
                } else {
                    Ok(Some((Installed { name: "Readable ICC Alias".into(), kind: ProfileKind::Rgb, path: path.into() }, true)))
                }
            };

            read_using(&mut st, Limits { files: 1, ..LIMITS }, false, reader);
            assert_eq!(names(&st.listed), [("Readable ICC Alias", ProfileKind::Rgb)]);
            assert_eq!(st.listed[0].path, alias, "overlapping roots must not select the unreadable path");
            assert_eq!(st.warnings.iter().filter(|w| matches!(w, ScanWarning::Io(_))).count(), 1);
            assert!(st.warnings.iter().any(|w| matches!(w, ScanWarning::FileLimit)));
        }
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn file_aliases_do_not_use_the_described_profile_budget() {
        if !in_own_process("file_aliases_do_not_use_the_described_profile_budget") {
            return;
        }
        let f = Folders::new("alias-budget");
        let path = f.dir.join("a.icc");
        std::fs::write(&path, described(cms::DISPLAY_P3, "Aliased RGB")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&path, f.dir.join("b.icc")).unwrap();
        #[cfg(windows)]
        std::fs::hard_link(&path, f.dir.join("b.icc")).unwrap();
        std::fs::hard_link(&path, f.dir.join("c.icc")).unwrap();
        std::fs::write(f.dir.join("z.icc"), described(cms::WIDE_GAMUT_RGB, "Other RGB")).unwrap();
        let mut st = State { folders: vec![f.dir.clone()], ..State::default() };
        read(&mut st, Limits { files: 2, ..LIMITS });
        assert_eq!(st.parsed, 2, "aliases are parsed once before the file budget is charged");
        assert_eq!(st.listed.len(), 2);
        read(&mut st, Limits { files: 2, ..LIMITS });
        assert_eq!(st.parsed, 2, "aliased profiles reuse their unchanged files");
        std::fs::hard_link(&path, f.dir.join("a.icm")).unwrap();
        let mut profile = craft_cms::Profile::parse(&icc_bytes(cms::DISPLAY_P3).unwrap()).unwrap();
        profile.description.clear();
        std::fs::write(&path, super::super::icc::encode(&profile.with_encoded_bytes())).unwrap();
        st.seen.clear();
        st.parsed = 0;
        read(&mut st, Limits { files: 3, ..LIMITS });
        assert_eq!(names(&st.listed), [("a", ProfileKind::Rgb), ("b", ProfileKind::Rgb), ("c", ProfileKind::Rgb)]);
        assert_eq!(st.parsed, 1, "undescribed aliases keep names without reparsing");
        let reserved = f.dir.join(format!("{}.icc", cms::DISPLAY_P3));
        std::fs::hard_link(&path, &reserved).unwrap();
        std::fs::hard_link(&path, f.dir.join(" .icc")).unwrap();
        st.seen.clear();
        read(&mut st, LIMITS);
        assert!(
            st.listed.iter().any(|p| p.name == "a") && !st.listed.iter().any(|p| p.name == cms::DISPLAY_P3),
            "an excluded first filename cannot suppress valid undescribed aliases"
        );
        std::fs::write(&path, b"invalid profile").unwrap();
        st.seen.clear();
        st.parsed = 0;
        read(&mut st, LIMITS);
        assert_eq!(st.parsed, 2, "invalid aliases are also parsed only once");
        assert_eq!(st.listed.len(), 1);
        std::fs::remove_file(&path).unwrap();
        st.seen.clear();
        read(&mut st, LIMITS);
        assert!(st.listed.iter().any(|p| p.name == "Other RGB"), "a dangling alias cannot hide a later profile");
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn replaced_icc_file_during_a_scan_is_not_cached_under_its_old_identity() {
        let f = Folders::new("replace-during-scan");
        let path = f.dir.join("a.icc");
        let replaced = f.dir.join("previous");
        std::fs::write(&path, described(cms::DISPLAY_P3, "First Scan Target")).unwrap();
        let mut st = State { folders: vec![f.dir.clone()], ..State::default() };
        let reader = |file: &Path, len, modified: Option<SystemTime>, identity: &FileIdentity, max| {
            std::fs::rename(file, &replaced).unwrap();
            std::fs::write(file, described(cms::DISPLAY_P3, "Other Scan Target")).unwrap();
            std::fs::File::options().write(true).open(file).unwrap().set_modified(modified.unwrap()).unwrap();
            let profile = read_one(file, len, modified, identity, max);
            std::fs::remove_file(file).unwrap();
            std::fs::rename(&replaced, file).unwrap();
            profile
        };
        read_using(&mut st, LIMITS, false, reader);
        assert!(st.listed.is_empty());
        assert!(!st.seen.contains_key(&path));
        read(&mut st, LIMITS);
        assert_eq!(names(&st.listed), [("First Scan Target", ProfileKind::Rgb)]);
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_icc_symlink_reports_its_path() {
        let f = Folders::new("dangling-profile");
        let dangling = f.dir.join("press.icc");
        std::os::unix::fs::symlink(f.dir.join("missing.icc"), &dangling).unwrap();
        let mut st = State { folders: vec![f.dir.clone(), f.dir.join("missing")], ..State::default() };
        read(&mut st, LIMITS);
        assert!(matches!(&st.warnings[..], [ScanWarning::Io(message)] if message.starts_with(dangling.to_str().unwrap())));
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn retargeted_icc_alias_does_not_reuse_the_previous_targets_parse() {
        if in_own_process("retargeted_icc_alias_does_not_reuse_the_previous_targets_parse") {
            let folders = Folders::new("alias-retarget");
            let alias = folders.dir.join("a.icc");
            let original = folders.dir.join("b.icc");
            let replacement = folders.dir.join("c.icc");
            let first = described(cms::DISPLAY_P3, "First Alias Target");
            let second = described(cms::DISPLAY_P3, "Other Alias Target");
            assert_eq!(first.len(), second.len(), "the cache must distinguish targets with equal sizes");
            std::fs::write(&original, first).unwrap();
            std::fs::write(&replacement, second).unwrap();
            let modified = std::fs::metadata(&original).unwrap().modified().unwrap();
            std::fs::File::options().write(true).open(&replacement).unwrap().set_modified(modified).unwrap();
            let link = |target: &Path| {
                #[cfg(unix)]
                std::os::unix::fs::symlink(target, &alias).unwrap();
                #[cfg(windows)]
                std::fs::hard_link(target, &alias).unwrap();
            };
            link(&original);
            use_folders(vec![folders.dir.clone()]);
            let expected = [("First Alias Target", ProfileKind::Rgb), ("Other Alias Target", ProfileKind::Rgb)];
            assert_eq!(names(&list()), expected);

            std::fs::remove_file(&alias).unwrap();
            link(&replacement);
            set_listing_age(FRESH);
            let listed = list();
            assert_eq!(names(&listed), expected, "both physical profiles remain listed after retargeting");
            assert_eq!(listed[0].path, original);
            assert_eq!(listed[1].path, alias);
            let parsed = state().parsed;
            set_listing_age(FRESH);
            assert_eq!(names(&list()), expected);
            assert_eq!(state().parsed, parsed, "unchanged targets still reuse cached parses");
            assert!(load("Other Alias Target").unwrap().is_ok(), "the replacement is available through an ordinary lookup");
        }
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn aliases_keep_the_earliest_path_for_a_duplicate_profile_name() {
        if !in_own_process("aliases_keep_the_earliest_path_for_a_duplicate_profile_name") {
            return;
        }
        let f = Folders::new("alias-precedence");
        let [a, b, z] = ["a", "b", "z"].map(|root| f.dir.join(root));
        for root in [&a, &b, &z] {
            std::fs::create_dir(root).unwrap();
        }
        let name = "Alias Precedence RGB";
        // The parent is visited first. The earliest alias is too deep for that walk and is only
        // reached when `a` is visited as its own root.
        let deep = a.join("one/two/three");
        std::fs::create_dir_all(&deep).unwrap();
        let first = deep.join("press.icc");
        let other = b.join("press.icc");
        let last = z.join("press.icc");
        let bytes = described(cms::DISPLAY_P3, name);
        std::fs::write(&last, &bytes).unwrap();
        std::fs::hard_link(&last, &first).unwrap();
        std::fs::write(&other, described(cms::WIDE_GAMUT_RGB, name)).unwrap();
        use_folders(vec![z, b, a, f.dir.clone()]);

        assert_eq!(rescan()[0].path, first, "an earlier alias outranks a distinct file of the same name");
        assert_eq!(state().parsed, 2, "both files are parsed once");
        let modified = std::fs::metadata(&first).unwrap().modified().unwrap();
        std::fs::write(&first, vec![0; bytes.len()]).unwrap();
        std::fs::OpenOptions::new().write(true).open(&first).unwrap().set_times(std::fs::FileTimes::new().set_modified(modified)).unwrap();
        assert!(load(name).unwrap().is_err(), "the preferred alias has invalid bytes");
        set_listing_age(FRESH);
        assert_eq!(list()[0].path, other, "a failed alias read expires the cached parse even with unchanged metadata");
        std::fs::write(&first, &bytes).unwrap();
        assert_eq!(rescan()[0].path, first);
        assert_eq!(cms::icc_bytes(name).unwrap().as_ref(), bytes);

        // With no descriptions, the same precedence applies to equal stems of aliased files.
        for (path, builtin) in [(&last, cms::DISPLAY_P3), (&other, cms::WIDE_GAMUT_RGB)] {
            let mut profile = craft_cms::Profile::parse(&icc_bytes(builtin).unwrap()).unwrap();
            profile.description.clear();
            std::fs::write(path, super::super::icc::encode(&profile.with_encoded_bytes())).unwrap();
        }
        assert_eq!(rescan().iter().find(|p| p.name == "press").unwrap().path, first);
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn a_repaired_icc_alias_recovers_with_unchanged_metadata() {
        if !in_own_process("a_repaired_icc_alias_recovers_with_unchanged_metadata") {
            return;
        }
        let f = Folders::new("alias-repair");
        let original = f.dir.join("first.icc");
        let alias = f.dir.join("screen.icc");
        let mut profile = craft_cms::Profile::parse(&icc_bytes(cms::DISPLAY_P3).unwrap()).unwrap();
        profile.description.clear();
        let bytes = super::super::icc::encode(&profile.with_encoded_bytes());
        std::fs::write(&original, &bytes).unwrap();
        std::fs::hard_link(&original, &alias).unwrap();
        let modified = std::fs::metadata(&alias).unwrap().modified().unwrap();
        let replace = |contents: &[u8]| {
            std::fs::write(&alias, contents).unwrap();
            std::fs::File::options().write(true).open(&alias).unwrap().set_modified(modified).unwrap();
        };
        use_folders(vec![f.dir.clone()]);
        assert_eq!(names(&rescan()), [("first", ProfileKind::Rgb), ("screen", ProfileKind::Rgb)]);

        replace(&vec![0; bytes.len()]);
        assert!(load("screen").unwrap().is_err());
        set_listing_age(FRESH);
        assert!(list().is_empty(), "the retry scan finds the invalid profile");
        replace(&bytes);
        set_listing_age(FRESH);
        refresh_failed();

        let profile = load("screen").expect("the ordinary retry scan should recover the alias").unwrap();
        assert_eq!(profile.bytes().unwrap(), bytes);
    }

    #[test]
    fn clearing_pending_assignments_publishes_conversion_flags_first() {
        if !in_own_process("clearing_pending_assignments_publishes_conversion_flags_first") {
            return;
        }
        let _f = Folders::new("publish-flags");
        cms::set_active(&ColorSettings::default()).unwrap();
        cms::use_document_profiles(Some("Missing Publication RGB"), None);
        assert!(cms::rgb_is_srgb());
        cms::AFTER_ACTIVE_PUBLISH.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(|| {
                assert!(!cms::rgb_is_srgb(), "readers must see the new RGB flags");
                assert!(cms::cmyk_is_device(), "the same publication includes the CMYK flags");
            }))
        });
        cms::use_document_profiles(Some(cms::DISPLAY_P3), Some(cms::DEVICE_CMYK));
        assert!(!cms::rgb_is_srgb());
    }

    #[test]
    fn wrong_model_document_assignments_do_not_pin_the_rejected_file() {
        if !in_own_process("wrong_model_document_assignments_do_not_pin_the_rejected_file") {
            return;
        }
        let f = Folders::new("wrong-model-pin");
        let name = "Wrong Model Device";
        let path = f.dir.join("device.icc");
        std::fs::write(&path, described(cms::GENERIC_CMYK, name)).unwrap();
        use_folders(vec![f.dir.clone()]);
        rescan();
        assert!(cms::validate_profile(name, ProfileKind::Gray).is_err());
        assert!(state().loaded.is_empty(), "unsupported working models do no pinning");
        assert_eq!(cms::for_document(Some(name), None).settings().rgb, cms::working_settings().rgb);
        assert!(state().loaded.is_empty(), "document fallback must not pin the rejected CMYK device");
        assert!(cms::validate_profile(name, ProfileKind::Rgb).is_err());
        assert!(state().loaded.is_empty());
        std::fs::write(&path, described(cms::DISPLAY_P3, name)).unwrap();
        rescan();
        assert_eq!(cms::for_document(Some(name), None).settings().rgb, name);
        std::fs::remove_file(&path).unwrap();
        assert!(cms::validate_profile(name, ProfileKind::Rgb).is_ok(), "a matching source is pinned");
        cms::use_document_profiles(None, Some(name));
        assert!(retry_after().is_none(), "a pinned RGB profile cannot recover as a CMYK assignment");

        let shadowed = "Shadowed Document Profile";
        std::fs::write(&path, described(cms::DISPLAY_P3, shadowed)).unwrap();
        rescan();
        cms::register_icc(&described(cms::GENERIC_CMYK, shadowed), None).unwrap();
        cms::use_document_profiles(Some(shadowed), None);
        assert!(retry_after().is_none(), "the explicitly loaded profile keeps its name");
        assert!(cms::unregister_icc(shadowed));
        assert_eq!(cms::active().settings().rgb, shadowed);
    }

    #[test]
    fn missing_proof_devices_rescan_and_stop_retrying_when_abandoned() {
        if !in_own_process("missing_proof_devices_rescan_and_stop_retrying_when_abandoned") {
            return;
        }
        let f = Folders::new("missing-proof");
        let name = "Later Proof RGB";
        std::fs::write(f.dir.join("other.icc"), described(cms::DISPLAY_P3, "Other Installed RGB")).unwrap();
        use_folders(vec![f.dir.clone()]);
        rescan();
        assert!(candidate(name).is_none());
        assert!(retry_after().is_none(), "ordinary catalog queries do not schedule proof retries");
        track_proof_target(Some((name, ProfileKind::Rgb)));
        assert!(candidate(name).is_none());
        assert!(retry_after().is_some(), "an active missing device wakes an idle canvas");
        let path = f.dir.join("later.icc");
        let rgb = described(cms::DISPLAY_P3, name);
        std::fs::write(&path, vec![0; rgb.len()]).unwrap();
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        set_listing_age(FRESH);
        refresh_failed();
        assert!(retry_after().is_some(), "an invalid device keeps recovery pending");
        let parsed = state().parsed;
        std::fs::write(&path, &rgb).unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
        set_listing_age(FRESH);
        refresh_failed();
        assert!(
            candidate_kind(name, Some(ProfileKind::Rgb)).is_some_and(|profile| profile.is_ok()),
            "missing-name retries reparse unchanged invalid metadata"
        );
        assert_eq!(state().parsed, parsed + 1, "unchanged valid profiles keep their cached parses");
        std::fs::write(&path, described(cms::GENERIC_CMYK, name)).unwrap();
        rescan();
        assert!(candidate_kind(name, Some(ProfileKind::Rgb)).unwrap().is_err());
        set_listing_age(FRESH);
        refresh_failed();
        assert!(retry_after().is_some(), "a wrong-model replacement is still unresolved");
        std::fs::write(&path, described(cms::DISPLAY_P3, name)).unwrap();
        set_listing_age(FRESH);
        refresh_failed();
        assert!(candidate(name).unwrap().is_ok(), "recovery rescans an absent catalog name");
        assert!(retry_after().is_none());
        std::fs::remove_file(path).unwrap();
        rescan();
        assert!(candidate(name).is_none());
        track_proof_target(Some(("Other Proof RGB", ProfileKind::Rgb)));
        assert!(retry_after().is_none(), "changing the target releases its missing-name retry");
        assert!(candidate("Other Proof RGB").is_none());
        assert!(retry_after().is_some());
        track_proof_target(None);
        assert!(retry_after().is_none(), "disabling proofing releases its retry");
        use_folders(Vec::new());
        track_proof_target(Some((name, ProfileKind::Rgb)));
        assert!(candidate(name).is_none());
        assert!(retry_after().is_none(), "confined discovery schedules no retries");
    }

    #[test]
    fn carried_profiles_do_not_hide_profiles_installed_later() {
        if !in_own_process("carried_profiles_do_not_hide_profiles_installed_later") {
            return;
        }
        let f = Folders::new("later-installed");
        let name = "Later Installed RGB";
        use_folders(vec![f.dir.clone()]);
        let bytes = described(cms::DISPLAY_P3, name);
        let (info, owner) = cms::register_document_icc(&bytes, name).unwrap();
        assert_ne!(info.name, name, "carried bytes always have a document identity");
        let replacement = described(cms::WIDE_GAMUT_RGB, name);
        std::fs::write(f.dir.join("later.icc"), &replacement).unwrap();
        rescan();
        let profiles = cms::profiles();
        assert!(profiles.iter().any(|p| p.name == name && p.system));
        assert!(cms::profile(&info.name).is_some_and(|p| !p.system));
        assert_eq!(cms::icc_bytes(&info.name).unwrap().as_ref(), bytes);
        assert_eq!(cms::icc_bytes(name).unwrap().as_ref(), replacement);
        let (same, no_owner) = cms::register_document_icc(&replacement, name).unwrap();
        assert!(same.system && no_owner.is_none(), "identical installed bytes still reuse the installed profile");
        drop(owner);
        assert!(cms::profile(&info.name).is_none());
        assert!(cms::register_document_icc(b"invalid", name).is_err());
    }

    /// Readings that list the same profiles leave the generation alone while a file fails to load. It
    /// changes once when the file loads again, and when a profile is added.
    #[test]
    fn a_failing_profile_changes_the_generation_only_when_it_loads_again() {
        if !in_own_process("a_failing_profile_changes_the_generation_only_when_it_loads_again") {
            return;
        }
        let f = Folders::new("generation");
        let (name, path) = ("Test Generation CMYK", f.dir.join("press.icc"));
        let bytes = described(cms::GENERIC_CMYK, name);
        std::fs::write(&path, &bytes).unwrap();
        use_folders(vec![f.dir.clone()]);
        assert_eq!(names(&list()), [(name, ProfileKind::Cmyk)]);
        let generation = cms::profiles_generation();
        for round in 0..2 {
            std::fs::remove_file(&path).unwrap();
            assert!(matches!(load(name), Some(Err(_))), "round {round}");
            std::fs::write(&path, &bytes).unwrap();
            set_listing_age(FRESH);
            assert_eq!(names(&listing_details(false).0), [(name, ProfileKind::Cmyk)]);
            assert_eq!(cms::profiles_generation(), generation, "round {round}: the same listing");
        }
        assert_eq!(names(&list()), [(name, ProfileKind::Cmyk)]);
        let recovered = cms::profiles_generation();
        assert!(recovered > generation, "the listing tries the failed file again");
        assert!(matches!(load(name), Some(Ok(_))));
        set_listing_age(FRESH);
        list();
        assert_eq!(cms::profiles_generation(), recovered);

        std::fs::write(f.dir.join("second.icc"), described(cms::DISPLAY_P3, "Test Generation RGB")).unwrap();
        set_listing_age(FRESH);
        assert_eq!(list().len(), 2);
        assert!(cms::profiles_generation() > recovered, "a new profile");
    }

    /// A document profile that is installed with the other color model is looked for again after each
    /// interval, and not at every frame.
    #[test]
    fn a_wrong_model_assignment_waits_for_the_next_interval() {
        if !in_own_process("a_wrong_model_assignment_waits_for_the_next_interval") {
            return;
        }
        let f = Folders::new("wrong-model-wait");
        let name = "Test Wrong Model RGB";
        std::fs::write(f.dir.join("screen.icc"), described(cms::DISPLAY_P3, name)).unwrap();
        use_folders(vec![f.dir.clone()]);
        list();
        cms::use_document_profiles(None, Some(name));
        for _ in 0..2 {
            set_listing_age(FRESH);
            assert_eq!(retry_after(), Some(Duration::ZERO), "a check is due");
            refresh_failed();
            assert_eq!(retry_after(), Some(FRESH));
        }
        cms::use_document_profiles(None, None);
        assert_eq!(retry_after(), None);
    }

    /// A refused choice leaves no retry of its own. A drawn pane waits for its assigned color model
    /// and stops renewing that wait when hidden.
    #[test]
    fn a_refused_profile_is_waited_for_only_by_its_document() {
        if !in_own_process("a_refused_profile_is_waited_for_only_by_its_document") {
            return;
        }
        let f = Folders::new("refused-wait");
        let (name, path) = ("Test Refused RGB", f.dir.join("screen.icc"));
        let bytes = described(cms::DISPLAY_P3, name);
        std::fs::write(&path, &bytes).unwrap();
        use_folders(vec![f.dir.clone()]);
        assert_eq!(list().len(), 1);
        set_listing_age(Duration::ZERO);
        std::fs::remove_file(&path).unwrap();
        assert!(cms::validate_profile(name, ProfileKind::Rgb).is_err());
        assert!(cms::check_profile(name, ProfileKind::Rgb).is_err());
        assert!(cms::validate_profiles(&[(cms::DEVICE_CMYK, ProfileKind::Cmyk), (name, ProfileKind::Rgb)]).is_err());
        cms::for_document(Some("Never Listed RGB"), None);
        assert_eq!(retry_after(), None, "nothing uses the refused profile");

        cms::for_document(Some(name), None);
        assert!(retry_after().is_some(), "a document that is not in front needs it");
        assert!(cms::validate_profile(name, ProfileKind::Rgb).is_err());
        assert!(retry_after().is_some(), "the refused choice leaves the document waiting");

        set_listing_age(FRESH);
        refresh_failed();
        assert_eq!(retry_after(), None, "the pane is no longer drawn");
        let readings = state().readings;
        set_listing_age(FRESH);
        refresh_failed();
        assert_eq!(state().readings, readings, "a hidden pane schedules no further reading");

        cms::use_document_profiles(Some(name), None);
        assert!(cms::validate_profile(name, ProfileKind::Rgb).is_err());
        assert!(retry_after().is_some(), "the document in front needs it");
        cms::use_document_profiles(None, None);
        assert_eq!(retry_after(), None);
        assert!(cms::validate_profile(name, ProfileKind::Rgb).is_err());
        assert_eq!(retry_after(), None, "no document is left that needs it");

        cms::for_document(Some(name), None);
        assert!(retry_after().is_some(), "a drawn pane renews the wait even after the profile drops out of the listing");
        std::fs::write(&path, described(cms::GENERIC_CMYK, name)).unwrap();
        set_listing_age(FRESH);
        refresh_failed();
        assert_eq!(names(&listing_details(false).0), [(name, ProfileKind::Cmyk)]);
        assert_ne!(cms::for_document(Some(name), None).settings().rgb, name);
        assert!(retry_after().is_some(), "a same-named CMYK profile leaves the pane waiting for RGB");

        std::fs::write(&path, &bytes).unwrap();
        set_listing_age(FRESH);
        refresh_failed();
        assert_eq!(names(&listing_details(false).0), [(name, ProfileKind::Rgb)]);
        assert_eq!(cms::for_document(Some(name), None).settings().rgb, name);
        assert_eq!(retry_after(), None, "the matching profile ends the pane's wait");
    }

    /// A built-in name is found without reading the folders.
    #[test]
    fn a_built_in_name_reads_no_folder() {
        if !in_own_process("a_built_in_name_reads_no_folder") {
            return;
        }
        let f = Folders::new("no-reading");
        std::fs::write(f.dir.join("screen.icc"), described(cms::DISPLAY_P3, "Test No Reading RGB")).unwrap();
        use_folders(vec![f.dir.clone()]);
        assert!(cms::profile(cms::SRGB).is_some_and(|p| p.builtin && !p.system));
        assert_eq!(state().readings, 0);
        assert!(cms::profile("Test No Reading RGB").is_some_and(|p| p.system && p.kind == ProfileKind::Rgb));
        assert_eq!(state().readings, 1);
    }

    #[test]
    fn local_scan_fixtures_preserve_the_calling_catalog() {
        if !in_own_process("local_scan_fixtures_preserve_the_calling_catalog") {
            return;
        }
        let scans: [(&str, fn()); 3] = [
            ("translated entry warnings", entry_budget_warning_translates_before_inserting_the_directory),
            ("entry-limited traversal", entry_budget_skips_subdirectories_and_later_roots_but_keeps_collected_profiles),
            ("readable aliases", an_unreadable_icc_path_does_not_hide_a_readable_alias),
        ];
        for (name, scan) in scans {
            let generation = cms::profiles_generation();
            scan();
            assert_eq!(cms::profiles_generation(), generation, "{name}: fixture cleanup must stay in its child process");
        }
    }
}
