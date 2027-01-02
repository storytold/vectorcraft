//! The preferences file: opened before the window, sampled while the app runs and saved on exit.

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use craft::atomic::{NewFilePermissions, WriteOptions};
use craft::settings::recovery::backup_path;
use craft::settings::store::CONFIG_FILE;
use craft::settings::{
    DiskFiles, LegacyFile, LoadReport, Location, OpenOptions, ReadOnlyReason, SaveStatus, SectionError, SettingsError, SettingsFiles, SettingsStore,
    SharedSettings, Source,
};
use craft::window::restore::{FILE_NAME as PLACEMENT_FILE, Store};
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::{AppSettings, Services, from_app, opening, parse_legacy, start_notices};

use super::{VectorcraftApp, prefs_dir};

/// The file the settings were kept in before `config.toml`.
const LEGACY_FILE: &str = "ui.json";

/// The DrawCraft folder (the project's former name), read once if there are no VectorCraft
/// preferences yet, so settings survive the rename.
fn legacy_dir() -> Option<PathBuf> {
    prefs_dir::profile::prefs_dir(true)
}

/// Parses the one `ui.json` slot of a legacy import: its bytes, or why it could not be read.
fn parse_legacy_slot(slots: &[Result<Option<&[u8]>, &std::io::Error>]) -> Result<(AppSettings, Vec<SectionError>), String> {
    match slots.first() {
        Some(Ok(Some(bytes))) => parse_legacy(bytes),
        Some(Err(e)) => Err(e.to_string()),
        _ => Err("the preferences file is missing".to_string()),
    }
}

/// Where the log files live: `logs` in the preferences folder (see `logging`).
pub(crate) fn log_dir() -> Option<PathBuf> {
    Some(prefs_dir::prefs_dir()?.join("logs"))
}

/// Runs without preferences (`VECTORCRAFT_NO_PREFS`, agents' test runs) neither read nor write them.
pub(crate) fn prefs_enabled() -> bool {
    std::env::var_os("VECTORCRAFT_NO_PREFS").is_none()
}

/// The saved window placement (the framework's `window.json`) of a launch without a nightly
/// profile: beside `config.toml` in `profile.rs`'s folder, so a portable copy keeps it in its
/// `VectorCraftData` folder. A run without preferences keeps it in memory.
pub(crate) fn placement_store() -> Store {
    let dir = prefs_dir::prefs_dir().filter(|_| prefs_enabled());
    let old = dir.as_deref().and_then(|dir| old_placement_file(dir, prefs_dir::profile::selected_platform_prefs_dir().as_deref()));
    placement_store_in(dir, old)
}

/// Where earlier builds kept the window placement of the platform's settings folder `dir`: in a
/// `vectorcraft` folder in the same parent. `platform` is that folder only when this launch selected
/// it, so `None` for any other folder (portable, `VECTORCRAFT_CONFIG_DIR`, even one naming the same
/// path), whose placement was already kept in it, and when the two names are one folder (Linux).
fn old_placement_file(dir: &Path, platform: Option<&Path>) -> Option<PathBuf> {
    let old = dir.with_file_name("vectorcraft");
    (platform == Some(dir) && old != dir).then(|| old.join(PLACEMENT_FILE))
}

/// [`placement_store`] for the preferences folder `dir`, or in memory without one. A store with no
/// saved windows takes the ones in `old`, the file an earlier build kept them in, when there is one
/// (a case-sensitive volume, where `vectorcraft` and `VectorCraft` are two folders).
fn placement_store_in(dir: Option<PathBuf>, old: Option<PathBuf>) -> Store {
    let Some(dir) = dir else { return Store::in_memory() };
    let mut store = Store::at(&dir.join(PLACEMENT_FILE));
    if store.keys().next().is_none()
        && let Some(old) = old.filter(|old| old.is_file())
    {
        let old = Store::at(&old);
        for key in old.keys() {
            if let Some(placement) = old.get(key) {
                store.set(key, &placement);
            }
        }
    }
    store
}

/// The saved preferences, opened before the window (they hold its size and position). The folder is
/// `profile.rs`'s; the old `ui.json` files are read once when there is no `config.toml` yet. A run
/// without preferences keeps them in memory. The last value is the copy [`keep_original`] made.
pub(crate) fn open_store() -> (SharedSettings<AppSettings>, LoadReport, Option<PathBuf>) {
    let (location, legacy) = match prefs_dir::prefs_dir().filter(|_| prefs_enabled()) {
        Some(dir) => {
            let file = |dir: PathBuf| LegacyFile { paths: vec![dir.join(LEGACY_FILE)], parse: parse_legacy_slot };
            let legacy = std::iter::once(file(dir.clone())).chain(legacy_dir().map(file)).collect();
            (Location::Dir(dir), legacy)
        }
        None => (Location::Memory, Vec::new()),
    };
    let (store, report, files) = open_reading(OpenOptions::new(location).legacy(legacy));
    let original = keep_original(&report, &files);
    (SharedSettings::new(store), report, original)
}

/// Writes a text to a new file in a folder, at a time in seconds after the Unix epoch: [`copy_original`].
type CopyText = fn(&Path, u64, &str) -> io::Result<PathBuf>;

/// The files of a settings store. While the store opens, they keep the text of `config.toml` and of its backup, each as
/// the store last read it. A text with a part that could not be read is copied before any save, and no save writes
/// `config.toml` or its backup until that worked.
struct ReadTexts {
    texts: Mutex<Texts>,
    copy: CopyText,
}

#[derive(Default)]
struct Texts {
    /// The bytes read, by the name of the file.
    read: BTreeMap<OsString, Vec<u8>>,
    /// The store is open, so later reads are not kept.
    opened: bool,
    original: Original,
}

/// The text with the parts that could not be read.
#[derive(Default)]
enum Original {
    /// Everything was read.
    #[default]
    Whole,
    /// The text, which has no copy yet.
    Waiting(String),
    /// The copy.
    Kept(PathBuf),
}

impl Texts {
    /// Copies the waiting text to `dir` with `copy`, and returns the copy made now or before.
    fn keep(&mut self, dir: &Path, copy: CopyText) -> io::Result<Option<PathBuf>> {
        if let Original::Waiting(text) = &self.original {
            let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
            let kept = copy(dir, seconds, text)?;
            log::info!("the preferences file with unread settings is kept as {}", file_name(&kept));
            self.original = Original::Kept(kept);
        }
        Ok(if let Original::Kept(kept) = &self.original { Some(kept.clone()) } else { None })
    }
}

impl ReadTexts {
    fn new(copy: CopyText) -> Self {
        Self { texts: Mutex::default(), copy }
    }

    fn texts(&self) -> MutexGuard<'_, Texts> {
        self.texts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The store is open and loaded the file with the name of `path`. `unread`: a part of it could not be read.
    fn opened(&self, path: &Path, unread: bool) {
        let mut texts = self.texts();
        texts.opened = true;
        let mut read = std::mem::take(&mut texts.read);
        if unread
            && matches!(texts.original, Original::Whole)
            && let Some(text) = path.file_name().and_then(|name| read.remove(name)).and_then(|bytes| String::from_utf8(bytes).ok())
        {
            texts.original = Original::Waiting(text);
        }
    }

    /// Copies the text with unread parts before a save replaces the `config.toml` at `path` or its backup. An error
    /// stops that save. A store that is still opening saves only what it restored from the backup.
    fn before_save(&self, path: &Path) -> io::Result<()> {
        let mut texts = self.texts();
        if !texts.opened
            && matches!(texts.original, Original::Whole)
            && let Some(backup) = backup_path(path).file_name().and_then(|name| texts.read.get(name))
            && let Ok(backup) = std::str::from_utf8(backup)
            && has_unread(backup)
        {
            texts.original = Original::Waiting(backup.to_string());
        }
        texts.keep(path.parent().unwrap_or(Path::new(".")), self.copy).map(|_| ()).map_err(|_| io::Error::other(COPY_FIRST))
    }
}

/// Whether a part of the settings file `text` cannot be read.
fn has_unread(text: &str) -> bool {
    craft::settings::document::parse(text).is_ok_and(|doc| {
        let (settings, errors) = craft::settings::document::deserialize_sections::<AppSettings>(&doc);
        settings.unread_actions || !errors.is_empty()
    })
}

impl SettingsFiles for ReadTexts {
    fn read_bytes(&self, path: &Path) -> io::Result<Option<Vec<u8>>> {
        let bytes = DiskFiles.read_bytes(path)?;
        if let Some(bytes) = &bytes
            && let Some(name) = path.file_name().filter(|name| name.to_string_lossy().starts_with(CONFIG_FILE))
        {
            let mut texts = self.texts();
            if !texts.opened {
                texts.read.insert(name.to_os_string(), bytes.clone());
            }
        }
        Ok(bytes)
    }

    fn write(&self, path: &Path, text: &str) -> io::Result<()> {
        self.before_save(path)?;
        DiskFiles.write(path, text)
    }

    fn move_aside(&self, path: &Path) -> io::Result<PathBuf> {
        DiskFiles.move_aside(path)
    }

    // The trait's own version moves the damaged file away first, so a write that fails would leave no file.
    fn replace_damaged(&self, path: &Path, text: &str) -> io::Result<PathBuf> {
        self.before_save(path)?;
        DiskFiles.replace_damaged(path, text)
    }

    fn write_backup(&self, path: &Path, text: &str) -> io::Result<()> {
        self.before_save(path)?;
        DiskFiles.write_backup(path, text)
    }

    fn create_dir(&self, dir: &Path) -> io::Result<()> {
        DiskFiles.create_dir(dir)
    }

    fn check_writable(&self, dir: &Path) -> io::Result<()> {
        DiskFiles.check_writable(dir)
    }

    fn lock(&self, path: &Path) -> Option<Box<dyn Any + Send>> {
        DiskFiles.lock(path)
    }
}

/// The section of the load report that stands for the parts of saved actions that could not be read. The store has no
/// error for them, because the rest of the actions is read.
const ACTIONS: &str = "ui.action_sets";

/// Opens the store and returns its files too. Adds [`ACTIONS`] to the section errors of the report when a part of the
/// saved actions could not be read.
fn open_reading(options: OpenOptions<AppSettings>) -> (SettingsStore<AppSettings>, LoadReport, Arc<ReadTexts>) {
    open_copying(options, copy_original)
}

/// [`open_reading`] with `copy` for the copy of a file with unread parts.
fn open_copying(options: OpenOptions<AppSettings>, copy: CopyText) -> (SettingsStore<AppSettings>, LoadReport, Arc<ReadTexts>) {
    let files = Arc::new(ReadTexts::new(copy));
    let (store, mut report) = SettingsStore::<AppSettings>::open_with(options.files(files.clone()));
    if store.get().unread_actions {
        report.section_errors.push(SectionError { section: ACTIONS.into(), message: "a part could not be read and was left out".into() });
    }
    files.opened(report.restored_from.as_deref().unwrap_or(Path::new(CONFIG_FILE)), needs_copy(&report));
    (store, report, files)
}

/// Whether the load replaced some settings of `config.toml`, or of the backup used for it, by their defaults or left out
/// a part of the saved actions, in a store that writes the file.
fn needs_copy(report: &LoadReport) -> bool {
    report.source == Source::File && !report.section_errors.is_empty() && report.read_only.is_none()
}

/// Copies the text that was loaded when it [`needs_copy`], and returns the copy. The next save writes what was read into
/// the file, and the save after that into its backup. When the copy fails, each save tries it again and writes nothing
/// until it works. Another window can have saved the file since it was loaded.
fn keep_original(report: &LoadReport, files: &ReadTexts) -> Option<PathBuf> {
    let copied = files.texts().keep(report.dir.as_deref()?, files.copy);
    copied.inspect_err(|e| log::warn!("the preferences file with unread settings could not be copied ({})", e.kind())).ok()?
}

/// Writes `text` to a new file beside the `config.toml` in `dir`, which only its owner can read. The name is the one the
/// settings store gives a file damaged at `seconds` after the Unix epoch.
fn copy_original(dir: &Path, seconds: u64, text: &str) -> io::Result<PathBuf> {
    let names = std::iter::once(format!("config.broken-{seconds}.toml")).chain((1..1000).map(|n| format!("config.broken-{seconds}-{n}.toml")));
    let private = WriteOptions::default().with_new_file_permissions(NewFilePermissions::Private);
    for path in names.map(|name| dir.join(name)) {
        match private.write_new_no_follow(&path, text.as_bytes()) {
            Err(e) if craft::atomic::written_but_not_flushed(&e) => return Ok(path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            written => return written.map(|()| path),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// With `Some(store)`, the app restores the saved preferences.
/// With `None`, the app starts with the default preferences.
pub(crate) fn start_app(session: Session, services: Services, store: Option<&SharedSettings<AppSettings>>) -> Box<VectorcraftApp> {
    let mut app = VectorcraftApp::boxed(session, services);
    if let Some(store) = store {
        let ui = store.lock().get().ui.clone();
        app.ui = ui.sanitized();
        vectorcraft_ui_egui::prefs_dialog::restore(&mut app);
        vectorcraft_ui_egui::workspaces::sync_options(&mut app);
    }
    app
}

/// The status message when none of the saved preferences could be read.
const NONE_READ: &str = "The saved preferences could not be read, so the defaults are used";

/// The status message when the settings file was empty or damaged and its backup was read.
const BACKUP_USED: &str = "The saved preferences could not be read, so their backup is used";

/// The status message when a still older [`LEGACY_FILE`] was imported because the first one could not be read.
const OLDER_READ: &str = "The saved preferences could not be read, so older ones are used";

/// What to tell the user about saved settings the start replaced by their defaults or left out. A store that does
/// not write the file resets nothing in it, and [`Unsaved`] tells why, so only the actions that play without a part are
/// told. `original` is the copy of the file [`keep_original`] made.
fn reset_notice(report: &LoadReport, original: Option<&Path>) -> Option<String> {
    let (files, settings) = unread(report);
    if report.read_only.is_some() {
        return split_actions(settings).0.then(|| ACTIONS_LEFT_OUT.to_string());
    }
    let restored = report.restored_from.is_some();
    if restored || report.broken_moved_to.is_some() {
        let mut notice = if restored { BACKUP_USED } else { NONE_READ }.to_string();
        if let Some(kept) = &report.broken_moved_to {
            notice.push_str(&format!(". The damaged file is kept as {}", file_name(kept)));
        }
        if restored && !report.section_errors.is_empty() {
            notice.push_str(". ");
            notice.push_str(&some_reset(settings, original));
        }
        return Some(notice);
    }
    if report.section_errors.is_empty() {
        return None;
    }
    Some(match report.source {
        Source::Defaults => NONE_READ.to_string(),
        Source::Legacy(_) if !files.is_empty() && settings.is_empty() => OLDER_READ.to_string(),
        Source::Legacy(_) if !files.is_empty() => format!("{OLDER_READ}. {}", not_read(settings)),
        // The old file stays as it is.
        Source::Legacy(_) => not_read(settings),
        Source::File => some_reset(settings, original),
    })
}

/// What the status message says about the `settings` of `config.toml` or its backup that could not be read
/// ([`not_read`]), and about the copy of that file.
fn some_reset(settings: Vec<&SectionError>, original: Option<&Path>) -> String {
    let some_read = not_read(settings);
    match original {
        Some(original) => format!("{some_read}. The original file is kept as {}", file_name(original)),
        None => format!("{some_read}. {NOT_KEPT}"),
    }
}

/// The start of the status message when some of the saved preferences could not be read. The settings follow.
const SOME_READ: &str = "Some saved preferences could not be read, so their defaults are used";

/// The status message when a part of the saved actions could not be read.
const ACTIONS_LEFT_OUT: &str = "Some saved actions could not be read completely, so the unreadable parts are left out";

/// What the status message says about the `settings` that could not be read: their names ([`some_read`]), and
/// [`ACTIONS_LEFT_OUT`] for [`ACTIONS`].
fn not_read(settings: Vec<&SectionError>) -> String {
    let (actions, reset) = split_actions(settings);
    let reset = (!reset.is_empty()).then(|| some_read(&setting_names(reset)));
    reset.into_iter().chain(actions.then(|| ACTIONS_LEFT_OUT.to_string())).collect::<Vec<_>>().join(". ")
}

/// Whether [`ACTIONS`] is among `settings`, and the others, whose defaults are used.
fn split_actions(mut settings: Vec<&SectionError>) -> (bool, Vec<&SectionError>) {
    let all = settings.len();
    settings.retain(|e| e.section != ACTIONS);
    (settings.len() < all, settings)
}

/// The end of the status message about unread settings when [`keep_original`] could not copy the file.
const NOT_KEPT: &str = "The original file could not be copied, so changes to the preferences are not saved until it is";

/// What replaces [`NOT_KEPT`] in the status bar once a save made the copy.
const KEPT_LATER: &str = "The original file is copied now, and changes to the preferences are saved";

/// Why a save writes nothing while the file with unread settings has no copy ([`ReadTexts::before_save`]).
const COPY_FIRST: &str = "the original file with unread settings could not be copied";

/// The most settings a status message names.
const NAMES_SHOWN: usize = 3;

/// [`SOME_READ`] with the first [`NAMES_SHOWN`] of `names` and the number of the others. The log lists all of them.
fn some_read(names: &BTreeSet<String>) -> String {
    let shown = names.iter().take(NAMES_SHOWN).map(String::as_str).collect::<Vec<_>>().join(", ");
    match names.len().saturating_sub(NAMES_SHOWN) {
        0 => format!("{SOME_READ}: {shown}"),
        n => format!("{SOME_READ}: {shown} and {n} more"),
    }
}

/// The errors of `report` about an old [`LEGACY_FILE`] that could not be imported at all, and the ones about single
/// settings.
fn unread(report: &LoadReport) -> (Vec<&SectionError>, Vec<&SectionError>) {
    let import = report.source != Source::File;
    report.section_errors.iter().partition(|e| import && Path::new(&e.section).ends_with(LEGACY_FILE))
}

/// Shows what the start reset ([`reset_notice`]) before the notices the status bar shows now. `original` is the copy
/// [`open_store`] returned with `report`: without one, the notice about unread settings says that the copy failed.
pub(crate) fn tell_reset(app: &mut VectorcraftApp, report: &LoadReport, original: Option<&Path>) {
    if let Some(notice) = reset_notice(report, original) {
        app.status_first(notice);
    }
}

/// The log's account of a load that went wrong. It has no folders, saved values or keys the user made up, such as the
/// paths of recent files.
pub(crate) fn load_problems(report: &LoadReport) -> String {
    let mut problems = Vec::new();
    if report.restored_from.is_some() {
        problems.push("the backup of the settings file is used".to_string());
    }
    if let Some(kept) = &report.broken_moved_to {
        problems.push(format!("the damaged file is kept as {}", file_name(kept)));
    }
    let (files, settings) = unread(report);
    if !files.is_empty() {
        problems.push(format!("an old {LEGACY_FILE} could not be read"));
    }
    let (actions, reset) = split_actions(settings);
    if !reset.is_empty() {
        problems.push(format!("defaults used for: {}", all_names(reset)));
    }
    if actions {
        problems.push(format!("unreadable parts left out of: {ACTIONS}"));
    }
    if let Some(why) = &report.read_only {
        let why = match why {
            ReadOnlyReason::DirUnavailable(e) => format!("the settings folder cannot be created ({})", e.kind()),
            ReadOnlyReason::DirNotWritable(e) => format!("the settings folder is not writable ({})", e.kind()),
            ReadOnlyReason::Unreadable(e) => format!("the file cannot be read ({})", e.kind()),
            ReadOnlyReason::CannotMoveAside(e) => format!("the damaged file cannot be moved aside ({})", e.kind()),
            why @ (ReadOnlyReason::NewerSchema { .. } | ReadOnlyReason::Migration(_)) => why.to_string(),
        };
        problems.push(format!("changes are not saved: {why}"));
    }
    problems.join("; ")
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// The settings `errors` are about, each once, without their messages: those quote the saved value.
fn setting_names<'a>(errors: impl IntoIterator<Item = &'a SectionError>) -> BTreeSet<String> {
    let defaults = serde_json::to_value(AppSettings::default().ui).unwrap_or_default();
    errors.into_iter().map(|e| setting_name(&defaults, &e.section)).collect()
}

/// [`setting_names`] as one list.
fn all_names<'a>(errors: impl IntoIterator<Item = &'a SectionError>) -> String {
    setting_names(errors).into_iter().collect::<Vec<_>>().join(", ")
}

/// The part of the key path `section` that VectorCraft named: the field of the UI state, then the keys `defaults` (the
/// default UI state) has below it. A path in `config.toml` starts with `ui`; one of an imported [`LEGACY_FILE`] starts
/// with the field.
fn setting_name(defaults: &serde_json::Value, section: &str) -> String {
    let keys: Vec<&str> = section.split('.').collect();
    let field = usize::from(keys[0] == "ui");
    let mut end = keys.len().min(field + 1);
    let mut value = keys.get(field).and_then(|key| defaults.get(key));
    while let Some(below) = value.and_then(|value| value.get(keys.get(end)?)) {
        value = Some(below);
        end += 1;
    }
    keys[..end].join(".")
}

/// Logs the names of damaged copies kept during saves and returns the same message.
fn moved_aside(store: &mut SettingsStore<AppSettings>) -> Option<String> {
    let kept = store.take_moved_aside();
    if kept.is_empty() {
        return None;
    }
    let names = kept.iter().map(|path| file_name(path)).collect::<Vec<_>>().join(", ");
    let notice = format!("The preferences file was damaged, so it is kept as {names}");
    log::warn!("{notice}");
    Some(notice)
}

/// Shows the message of [`moved_aside`] before the one in the status bar. Says whether it did. It waits while work may
/// still replace its own line there, and File › Exit's "quit" stays, as in [`Unsaved::show`].
fn tell_moved_aside(app: &mut VectorcraftApp, store: &mut SettingsStore<AppSettings>) -> bool {
    if app.ui.status == "quit" || start_notices::at_work(app) || opening::long_operation_busy(app) {
        return false;
    }
    let Some(notice) = moved_aside(store) else { return false };
    app.status_first(notice);
    true
}

/// Tells the user in the status bar that the preferences file does not take their changes.
#[derive(Default)]
pub(crate) struct Unsaved {
    /// The message, while changes are not being saved.
    message: Option<String>,
    /// The status write count when the failure was shown or a notice was added before it.
    shown: Option<u64>,
    /// When [`save_tick`] last sampled the settings.
    sampled: Option<Instant>,
    /// The last accepted local snapshot, kept separate from values merged from other windows.
    local: Option<AppSettings>,
    /// The last rejected local snapshot, kept until a later sample is accepted.
    rejected: Option<AppSettings>,
    /// The last write failure, separate from a newer sample that could not be submitted.
    write_error: Option<String>,
}

impl Unsaved {
    /// For the store that opened with `report`.
    pub(crate) fn new(report: &LoadReport) -> Self {
        let message = report.read_only.as_ref().map(|why| match why {
            ReadOnlyReason::NewerSchema { .. } => {
                "A newer version of VectorCraft saved these preferences, so changes to them are not saved".to_string()
            }
            why => Self::because(&why.to_string()),
        });
        Self { message, ..Self::default() }
    }

    /// [`Self::new`] for the store [`open_store`] returned with `original`. Without a copy that the file needs, changes
    /// are not saved from the start. The notice of [`reset_notice`] tells it first, so the first failed save is no news.
    pub(crate) fn at_start(report: &LoadReport, original: Option<&Path>) -> Self {
        let mut unsaved = Self::new(report);
        if needs_copy(report) && original.is_none() {
            unsaved.message = Some(Self::because(COPY_FIRST));
        }
        unsaved
    }

    fn because(why: &str) -> String {
        format!("Changes to the preferences are not being saved: {why}")
    }

    fn error_message(e: &SettingsError) -> String {
        let why = match e {
            SettingsError::ReadOnly(why) | SettingsError::Serialize(why) => why.clone(),
            SettingsError::Io(e) => e.to_string(),
        };
        Self::because(&why)
    }

    /// A save that begins to fail is news, shown at once.
    fn failed(&mut self, message: String) -> bool {
        if self.message.as_ref() == Some(&message) {
            return false;
        }
        log::warn!("{message}");
        self.message = Some(message);
        true
    }

    /// Clear the displayed failure and keep any notice before it. After a write (`written`), which makes the copy of the
    /// original file that it needs, the notice of the start tells of that copy.
    fn clear(&mut self, app: &mut VectorcraftApp, written: bool) -> bool {
        let shown = self.shown.take().is_some_and(|sets| sets == app.ui.status_sets);
        // That notice still tells the other things it is about, also before the message of a file that the start opened.
        let reworded = written && start_notices::reword(app, NOT_KEPT, KEPT_LATER);
        let Some(message) = self.message.take().filter(|_| shown) else { return reworded };
        let remaining = if app.ui.status == message {
            ""
        } else {
            let Some(prefix) = app.ui.status.strip_suffix(&message).and_then(|prefix| prefix.strip_suffix("; ")) else { return reworded };
            prefix
        };
        app.status(remaining.to_owned());
        true
    }

    /// Whether, while changes are not being saved, `sample` holds a setting the user changed since `last`.
    fn changed(&self, last: &AppSettings, sample: &AppSettings) -> bool {
        self.message.is_some() && chosen_settings(last) != chosen_settings(sample)
    }

    /// Shows the message when a change was made that is not saved (`now`), or once when the status
    /// bar is free. Says whether it did. File › Exit's "quit" stays: the status carries it to the
    /// window.
    fn show(&mut self, app: &mut VectorcraftApp, now: bool) -> bool {
        let wanted = app.ui.status != "quit" && (now || (self.shown.is_none() && app.ui.status.is_empty()));
        let Some(message) = self.message.as_ref().filter(|_| wanted) else { return false };
        app.status(message.clone());
        self.shown = Some(app.ui.status_sets);
        true
    }
}

/// The saved settings without histories recorded while working. Clear fields by their schema
/// locations so user-named workspace records and arbitrary command parameters remain intact.
fn chosen_settings(settings: &AppSettings) -> Option<serde_json::Value> {
    let mut settings = settings.clone();
    let ui = &mut settings.ui;
    ui.recent_files.clear();
    ui.recent_keys.clear();
    ui.last_folders.clear();
    ui.recent_fonts.clear();
    ui.recent_commands.clear();
    ui.command_uses = Default::default();
    ui.learn_progress = Default::default();
    ui.group_tool.clear();
    ui.tools_last_used = Default::default();
    ui.glyphs_panel.recent.clear();
    if let Some(prefs) = ui.engine_prefs.as_object_mut() {
        prefs.remove("recentNewDocs");
    }
    for toolbar in &mut ui.custom_toolbars {
        toolbar.last_used = Default::default();
    }
    for record in ui.workspaces.records.values_mut().chain(ui.workspaces.edited.values_mut()) {
        record.tools_last_used = Default::default();
        for toolbar in &mut record.toolbars {
            toolbar.last_used = Default::default();
        }
    }
    serde_json::to_value(settings).ok()
}

/// How often [`save_tick`] samples the UI state for changes.
const SAVE_EVERY: Duration = Duration::from_secs(2);

/// Once per frame: hand the store the current settings when a preference was confirmed (#1747) or
/// every [`SAVE_EVERY`] (the workspace, panels, toolbars and the other UI settings change without
/// the dialog, #4625), then let the store write what it holds. The store decides when to write and
/// merges another window's changes; an unchanged local sample submits no changes. A file that does
/// not take the changes is reported in the status bar ([`Unsaved`]). Returns when the next frame is
/// due: `now` to draw that report, later to sample preferences or write what waits in the store.
pub(crate) fn save_tick(app: &mut VectorcraftApp, store: &SharedSettings<AppSettings>, unsaved: &mut Unsaved, now: Instant) -> Option<Instant> {
    let confirmed = app.take_prefs_changed();
    let sample = confirmed || unsaved.sampled.is_none_or(|t| now.duration_since(t) >= SAVE_EVERY);
    if sample {
        unsaved.sampled = Some(now);
    }
    let mut store = store.lock();
    let mut changed = confirmed;
    let mut redraw = false;
    if sample && store.is_persistent() {
        let settings = from_app(app);
        // Compare local observations, including rejected ones, rather than merged store values.
        changed |= unsaved.rejected.as_ref().or(unsaved.local.as_ref()).is_some_and(|last| unsaved.changed(last, &settings));
        if let Err(e) = submit(&mut store, &mut unsaved.local, &settings) {
            unsaved.rejected = Some(settings);
            changed |= unsaved.failed(Unsaved::error_message(&e));
        } else if unsaved.rejected.take().is_some() {
            // A corrected sample exposes the accepted write's outstanding error, if any.
            if let Some(message) = unsaved.write_error.clone() {
                changed |= unsaved.failed(message);
            } else if !store.is_read_only() {
                redraw = unsaved.clear(app, false);
            }
        }
    }
    // Even a rejected sample must leave older accepted changes able to retry.
    let tick = store.tick(now);
    match tick.status {
        SaveStatus::Saved => {
            unsaved.write_error = None;
            redraw |= unsaved.rejected.is_none() && unsaved.clear(app, true);
        }
        SaveStatus::Failed(e) => {
            let message = Unsaved::error_message(&e);
            unsaved.write_error = Some(message.clone());
            if unsaved.rejected.is_none() {
                changed |= unsaved.failed(message);
            }
        }
        SaveStatus::Idle | SaveStatus::Pending => {}
    }
    redraw |= unsaved.show(app, changed);
    let status_sets = app.ui.status_sets;
    if tell_moved_aside(app, &mut store) {
        if unsaved.shown == Some(status_sets) {
            unsaved.shown = Some(app.ui.status_sets);
        }
        redraw = true;
    }
    let sample_due = unsaved.sampled.unwrap_or(now) + SAVE_EVERY;
    if redraw { Some(now) } else { Some(tick.next_deadline.map_or(sample_due, |due| due.min(sample_due))) }
}

/// Submits only changes since the last local snapshot, preserving merged values even when
/// the window still displays its old values. Keep the prior snapshot on failure so the next sample retries.
fn submit(store: &mut SettingsStore<AppSettings>, local: &mut Option<AppSettings>, sample: &AppSettings) -> Result<(), SettingsError> {
    if local.as_ref() == Some(sample) {
        return Ok(());
    }
    // These edits stay in memory; the known read-only reason still explains why they cannot save.
    if store.is_read_only() {
        store.set(sample.clone());
        *local = Some(sample.clone());
        return Ok(());
    }
    use craft::settings::document::{deserialize_sections, merge_changes, merge_into, new_document};
    let document = |settings: &AppSettings| {
        let mut doc = new_document(<AppSettings as craft::settings::Settings>::SCHEMA_VERSION);
        merge_into(&mut doc, settings).map_err(|e| SettingsError::Serialize(e.to_string()))?;
        Ok::<_, SettingsError>(doc)
    };
    // Validate the first writable snapshot too, before it can replace the store's readable value.
    let sample_document = document(sample)?;
    let next = if let Some(last) = local.as_ref() {
        let mut merged = document(store.get())?;
        merge_changes::<AppSettings>(&document(last)?, &sample_document, &mut merged);
        let (next, errors) = deserialize_sections::<AppSettings>(&merged);
        if !errors.is_empty() {
            return Err(SettingsError::Serialize(format!("these settings cannot be read back: {}", all_names(&errors))));
        }
        next
    } else {
        sample.clone()
    };
    store.set(next);
    *local = Some(sample.clone());
    Ok(())
}

/// On exit: save the preferences ([`flush`]) and the window placement. The frames of `ctx` write a
/// changed placement at most once a second, on a thread the end of the process cuts off, so the last
/// move or resize may not be in the file yet. Not when the window has not `started_up`: its size and
/// state may not have settled, and the app may start again on another graphics adapter, which reads
/// the file.
pub(crate) fn save_at_exit(ctx: &egui::Context, started_up: bool, app: &VectorcraftApp, store: &SharedSettings<AppSettings>, unsaved: &mut Unsaved) {
    flush(app, store, unsaved);
    if started_up {
        craft::ui::runtime::windows::finish_placement_writes(ctx);
    }
}

/// Submit the final sample, then save accepted changes even if that sample was rejected.
fn flush(app: &VectorcraftApp, store: &SharedSettings<AppSettings>, unsaved: &mut Unsaved) {
    let mut store = store.lock();
    if !store.is_persistent() {
        return;
    }
    // Preferences are best effort: a failed write is logged, never fatal at exit.
    if let Err(e) = submit(&mut store, &mut unsaved.local, &from_app(app)) {
        log::warn!("the final preferences sample was rejected: {e}");
        if !store.is_dirty() {
            moved_aside(&mut store);
            return;
        }
    }
    if let Err(e) = store.flush() {
        log::warn!("the preferences were not saved: {e}");
    }
    moved_aside(&mut store);
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    /// One VectorCraft window: its store over the folder and its app, as loaded from it.
    struct Window {
        store: SettingsStore<AppSettings>,
        app: VectorcraftApp,
    }

    impl Window {
        fn open(dir: &Path) -> Self {
            let (store, _) = SettingsStore::<AppSettings>::open_at(dir);
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.ui = *store.get().ui.clone();
            Window { store, app }
        }

        fn save(&mut self) {
            self.store.set(from_app(&self.app));
            self.store.flush().unwrap();
        }

        fn set_sets(&mut self, names: &[&str]) {
            self.app.ui.actions = craft::automation::actions::ActionList::new();
            for name in names {
                self.app.ui.actions.new_set(name).unwrap();
            }
        }
    }

    /// A sampling clock that moves only when the test advances it. Its origin is also late enough
    /// for tests to seed a store write without relying on how long fixture setup takes.
    struct SampleClock(Instant);

    impl SampleClock {
        fn new() -> Self {
            Self(Instant::now() + Duration::from_secs(3600))
        }

        fn now(&self) -> Instant {
            self.0
        }

        fn advance(&mut self, by: Duration) {
            self.0 += by;
        }
    }

    fn temp() -> tempfile::TempDir {
        tempfile::Builder::new().prefix("vc-prefs-").tempdir().unwrap()
    }

    fn saved(dir: &Path) -> AppSettings {
        SettingsStore::<AppSettings>::open_at(dir).0.get().clone()
    }

    fn set_names(settings: &AppSettings) -> Vec<String> {
        settings.ui.actions.sets().into_iter().map(str::to_string).collect()
    }

    /// Opens `config` in a new folder and returns the report and status after [`tell_reset`] puts its notice before `shown`.
    fn start_with(config: &str, shown: &str) -> (tempfile::TempDir, LoadReport, String) {
        let dir = temp();
        let (report, status) = start_in(dir.path(), config, shown);
        (dir, report, status)
    }

    /// [`start_with`] in the folder `dir`.
    fn start_in(dir: &Path, config: &str, shown: &str) -> (LoadReport, String) {
        std::fs::write(dir.join("config.toml"), config).unwrap();
        let (_, report, files) = open_reading(OpenOptions::new(Location::Dir(dir.into())));
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.ui.status = shown.into();
        let original = keep_original(&report, &files);
        tell_reset(&mut app, &report, original.as_deref());
        (report, app.ui.status)
    }

    /// The copies of damaged or partly read settings files in `dir`.
    fn kept_files(dir: &Path) -> Vec<PathBuf> {
        let files = std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path());
        files.filter(|path| file_name(path).starts_with("config.broken-")).collect()
    }

    /// A file with settings that could not be read is copied as it was, and the notice names the settings and the copy.
    /// The copy is still there once two saves have replaced the file and its backup.
    #[test]
    fn a_file_with_unread_settings_is_kept_and_named_with_them() {
        let config = "# mine\nschema_version = 1\n[ui]\nhelp_bar = \"Client\"\n";
        let (dir, _, status) = start_with(config, "");
        let kept = kept_files(dir.path());
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(status, format!("{SOME_READ}: ui.help_bar. The original file is kept as {}", file_name(&kept[0])));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(std::fs::metadata(&kept[0]).unwrap().permissions().mode() & 0o777, 0o600, "only the owner reads it");
        }
        let mut window = Window::open(dir.path());
        for name in ["One", "Two"] {
            window.set_sets(&[name]);
            window.save();
        }
        for file in ["config.toml", "config.toml.bak"] {
            assert!(!std::fs::read_to_string(dir.path().join(file)).unwrap().contains("Client"), "{file}");
        }
        assert_eq!(std::fs::read_to_string(&kept[0]).unwrap(), config);
    }

    /// A malformed action is told in the status bar and the log, without its contents, and the file is copied as it was.
    /// The first sample saves the file without the action, so the next start has nothing to tell and makes no other copy.
    #[test]
    fn a_malformed_action_is_told_once_and_the_file_with_it_is_kept() {
        let config = r#"schema_version = 1
[ui]
action_sets = [{ name = "Mine", actions = [{ name = 7, steps = [["client.secret"]] }, { name = "Whole", steps = [["edit.undo"]] }] }]
"#;
        let (dir, report, status) = start_with(config, "");
        let kept = kept_files(dir.path());
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(status, format!("{ACTIONS_LEFT_OUT}. The original file is kept as {}", file_name(&kept[0])));
        assert_eq!(std::fs::read_to_string(&kept[0]).unwrap(), config);
        assert_eq!(load_problems(&report), "unreadable parts left out of: ui.action_sets");

        let (store, report) = SettingsStore::<AppSettings>::open_at(dir.path());
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.ui = (*store.get().ui).clone();
        let (store, mut unsaved) = (SharedSettings::new(store), Unsaved::new(&report));
        flush(&app, &store, &mut unsaved);
        let text = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(text.contains("Whole") && !text.contains("client.secret"), "{text}");
        let (_, report, _) = open_reading(OpenOptions::new(Location::Dir(dir.path().into())));
        assert!(!report.has_problems(), "{report:?}");
    }

    /// The notice and the log tell unread actions apart from the settings that got their defaults.
    #[test]
    fn unread_actions_are_told_after_the_settings_that_were_reset() {
        let config = "schema_version = 1\n[ui]\nhelp_bar = \"Client\"\naction_sets = 7\n";
        let (_dir, report, status) = start_with(config, "");
        assert!(status.starts_with(&format!("{SOME_READ}: ui.help_bar. {ACTIONS_LEFT_OUT}. ")), "{status}");
        assert_eq!(load_problems(&report), "defaults used for: ui.help_bar; unreadable parts left out of: ui.action_sets");
    }

    /// Actions of an imported `ui.json` that could not be read are told too, also when it is the older file and the first
    /// one could not be read at all. The old file stays, so no copy is made.
    #[test]
    fn a_malformed_action_of_an_import_is_told() {
        for (first, notice) in [(None, ACTIONS_LEFT_OUT.to_string()), (Some("{"), format!("{OLDER_READ}. {ACTIONS_LEFT_OUT}"))] {
            let (dir, older) = (temp(), temp());
            let files = [dir.path().join(LEGACY_FILE), older.path().join(LEGACY_FILE)];
            if let Some(text) = first {
                std::fs::write(&files[0], text).unwrap();
            }
            std::fs::write(&files[1], r#"{"action_sets": [{"name": "Mine", "actions": [7]}]}"#).unwrap();
            let legacy = files.map(|path| LegacyFile { paths: vec![path], parse: parse_legacy_slot }).into();
            let (_, report, files) = open_reading(OpenOptions::new(Location::Dir(dir.path().into())).legacy(legacy));
            assert_eq!(keep_original(&report, &files), None);
            assert!(kept_files(dir.path()).is_empty());
            assert_eq!(reset_notice(&report, None), Some(notice));
        }
    }

    /// Two copies made in one second have two names, and neither replaces the other.
    #[test]
    fn a_second_copy_of_the_settings_replaces_no_earlier_one() {
        let dir = temp();
        // A link that leads to no file has a name in use too.
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.path().join("missing"), dir.path().join("config.broken-7-1.toml")).unwrap();
        #[cfg(not(unix))]
        std::fs::write(dir.path().join("config.broken-7-1.toml"), "earlier").unwrap();
        let copies = ["one", "two"].map(|text| copy_original(dir.path(), 7, text).unwrap());
        assert_eq!(copies.each_ref().map(|path| file_name(path)), ["config.broken-7.toml", "config.broken-7-2.toml"]);
        assert_eq!(copies.map(|path| std::fs::read_to_string(path).unwrap()), ["one", "two"]);
    }

    /// The status bar names a few settings and counts the others.
    #[test]
    fn a_notice_names_the_first_settings_and_counts_the_others() {
        let notice = |names: &[&str]| some_read(&names.iter().map(|name| name.to_string()).collect());
        assert_eq!(notice(&["ui.a", "ui.b", "ui.c"]), format!("{SOME_READ}: ui.a, ui.b, ui.c"));
        assert_eq!(notice(&["ui.a", "ui.b", "ui.c", "ui.d", "ui.e"]), format!("{SOME_READ}: ui.a, ui.b, ui.c and 2 more"));
    }

    /// The notice says so when the file with the unread settings could not be copied.
    #[test]
    fn a_failed_copy_of_the_settings_is_told() {
        let dir = temp();
        std::fs::write(dir.path().join("config.toml"), "schema_version = 1\n[ui]\nhelp_bar = \"Client\"\n").unwrap();
        let (_, report, files) = open_reading(OpenOptions::new(Location::Dir(dir.path().into())));
        std::fs::remove_dir_all(dir.path()).unwrap();
        assert_eq!(keep_original(&report, &files), None);
        assert_eq!(reset_notice(&report, None).unwrap(), format!("{SOME_READ}: ui.help_bar. {NOT_KEPT}"));
    }

    /// [`copy_original`], which fails while the folder has a file named `full`.
    fn copy_unless_full(dir: &Path, seconds: u64, text: &str) -> io::Result<PathBuf> {
        if dir.join("full").exists() { Err(io::ErrorKind::StorageFull.into()) } else { copy_original(dir, seconds, text) }
    }

    /// While the file with unread settings or actions cannot be copied, no save replaces it or its backup, and the
    /// status bar says that changes are not saved. The first save after that makes the copy and writes the changes.
    #[test]
    fn a_file_that_cannot_be_copied_is_not_replaced() {
        for unread in ["help_bar = \"Client\"", r#"action_sets = [{ name = "Mine", actions = [{ name = 7, steps = [["Client"]] }] }]"#] {
            let dir = temp();
            let read = |file: &str| std::fs::read_to_string(dir.path().join(file)).unwrap();
            let (config, earlier) = (format!("schema_version = 1\n[ui]\n{unread}\n"), "schema_version = 1\n");
            for (file, text) in [("config.toml", config.as_str()), ("config.toml.bak", earlier), ("full", "")] {
                std::fs::write(dir.path().join(file), text).unwrap();
            }
            let (store, report, files) = open_copying(OpenOptions::new(Location::Dir(dir.path().into())), copy_unless_full);
            let original = keep_original(&report, &files);
            assert_eq!(original, None, "{unread}");
            let (store, mut unsaved) = (SharedSettings::new(store), Unsaved::at_start(&report, original.as_deref()));
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.ui = (*store.lock().get().ui).clone();
            app.ui.status.clear();
            let mut clock = SampleClock::new();
            for save in 1..=2 {
                app.ui.help_bar = !app.ui.help_bar;
                clock.advance(Duration::from_secs(3600));
                save_tick(&mut app, &store, &mut unsaved, clock.now());
                assert_eq!(app.ui.status, Unsaved::because(COPY_FIRST), "{unread}: save {save}");
                assert_eq!([read("config.toml"), read("config.toml.bak")], [config.as_str(), earlier], "{unread}: save {save}");
            }
            flush(&app, &store, &mut unsaved);
            assert_eq!([read("config.toml"), read("config.toml.bak")], [config.as_str(), earlier], "{unread}: at exit");

            std::fs::remove_file(dir.path().join("full")).unwrap();
            app.ui.help_bar = !app.ui.help_bar;
            clock.advance(Duration::from_secs(3600));
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            assert_eq!(app.ui.status, "", "{unread}: the changes are saved");
            let kept = kept_files(dir.path());
            assert_eq!(kept.len(), 1, "{unread}: {kept:?}");
            assert_eq!(std::fs::read_to_string(&kept[0]).unwrap(), config);
            assert!(!read("config.toml").contains("Client"), "{unread}");
            assert_eq!(saved(dir.path()).ui.help_bar, app.ui.help_bar, "{unread}");
        }
    }

    /// The notice of the start stays after a save that fails for the reason it tells, and no longer says so once a later
    /// save made the copy, also when the message of a file that the start opened follows it. That message stays.
    #[test]
    fn the_notice_about_a_failed_copy_changes_once_the_copy_is_made() {
        const OPENED: &str = "Opened drawing.svg";

        for opened in [false, true] {
            let dir = temp();
            for (file, text) in [("config.toml", "schema_version = 1\n[ui]\nhelp_bar = \"Client\"\n"), ("full", "")] {
                std::fs::write(dir.path().join(file), text).unwrap();
            }
            let (store, report, files) = open_copying(OpenOptions::new(Location::Dir(dir.path().into())), copy_unless_full);
            let original = keep_original(&report, &files);
            let (store, mut unsaved) = (SharedSettings::new(store), Unsaved::at_start(&report, original.as_deref()));
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.ui = (*store.lock().get().ui).clone();
            app.ui.status = "Safe Mode".into();
            tell_reset(&mut app, &report, original.as_deref());
            let mut clock = SampleClock::new();
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            assert_eq!(app.ui.status, format!("{SOME_READ}: ui.help_bar. {NOT_KEPT}; Safe Mode"));
            if opened {
                start_notices::keep(&mut app);
                app.status(OPENED);
            }
            std::fs::remove_file(dir.path().join("full")).unwrap();
            clock.advance(Duration::from_secs(3600));
            let due = save_tick(&mut app, &store, &mut unsaved, clock.now());
            assert_eq!(due, Some(clock.now()), "the changed notice is drawn at once");
            let status = if opened { OPENED.to_owned() } else { format!("{SOME_READ}: ui.help_bar. {KEPT_LATER}; Safe Mode") };
            assert_eq!(app.ui.status, status);
            assert!(!start_notices::reword(&mut app, NOT_KEPT, NOT_KEPT), "no notice says so any more");
            assert!(start_notices::reword(&mut app, KEPT_LATER, KEPT_LATER), "the notice tells of the copy");
            assert_eq!(kept_files(dir.path()).len(), 1);
        }
    }

    /// Corrected settings that still cannot be written, because the original file cannot be copied, leave the notice of
    /// the start as it is. It tells of the copy once a write has made it.
    #[test]
    fn a_corrected_sample_does_not_tell_of_a_copy_before_it_is_made() {
        let dir = temp();
        for (file, text) in [("config.toml", "schema_version = 1\n[ui]\nhelp_bar = \"Client\"\n"), ("full", "")] {
            std::fs::write(dir.path().join(file), text).unwrap();
        }
        let (store, report, files) = open_copying(OpenOptions::new(Location::Dir(dir.path().into())), copy_unless_full);
        let original = keep_original(&report, &files);
        let (store, mut unsaved) = (SharedSettings::new(store), Unsaved::at_start(&report, original.as_deref()));
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.ui = (*store.lock().get().ui).clone();
        tell_reset(&mut app, &report, original.as_deref());
        start_notices::keep(&mut app);
        let mut clock = SampleClock::new();
        // TOML integers cannot hold an unsigned value above i64::MAX.
        app.session.prefs.tool_settings.insert("pen".into(), serde_json::json!({"size": u64::MAX}).as_object().unwrap().clone());
        save_tick(&mut app, &store, &mut unsaved, clock.now());
        assert!(unsaved.rejected.is_some(), "the settings cannot be written");

        app.session.prefs.tool_settings.remove("pen");
        app.ui.help_bar = !app.ui.help_bar;
        clock.advance(SAVE_EVERY);
        save_tick(&mut app, &store, &mut unsaved, clock.now());
        assert!(unsaved.rejected.is_none(), "the corrected settings are accepted");
        assert!(kept_files(dir.path()).is_empty(), "there is no copy");
        assert!(!start_notices::reword(&mut app, KEPT_LATER, KEPT_LATER), "no notice tells of one");
        assert!(start_notices::reword(&mut app, NOT_KEPT, NOT_KEPT), "the notice says that there is none");

        std::fs::remove_file(dir.path().join("full")).unwrap();
        clock.advance(Duration::from_secs(3600));
        save_tick(&mut app, &store, &mut unsaved, clock.now());
        assert_eq!(kept_files(dir.path()).len(), 1);
        assert!(start_notices::reword(&mut app, KEPT_LATER, KEPT_LATER), "the notice tells of the copy");
    }

    /// An empty or damaged file stays while the backup used for it has unread settings and cannot be copied. So the next
    /// start reads that backup again, copies it and then writes the file.
    #[test]
    fn a_backup_that_cannot_be_copied_is_read_again_at_the_next_start() {
        for damaged in ["", "[ui\n"] {
            let dir = temp();
            let backup = "schema_version = 1\n[ui]\nhelp_bar = \"Client\"\n";
            for (file, text) in [("config.toml", damaged), ("config.toml.bak", backup), ("full", "")] {
                std::fs::write(dir.path().join(file), text).unwrap();
            }
            let read = |file: &str| std::fs::read_to_string(dir.path().join(file)).unwrap();
            let open = || {
                let (_, report, files) = open_copying(OpenOptions::new(Location::Dir(dir.path().into())), copy_unless_full);
                let original = keep_original(&report, &files);
                (report, original)
            };
            let (report, original) = open();
            assert_eq!(original, None, "{damaged:?}");
            assert_eq!(reset_notice(&report, None), Some(format!("{BACKUP_USED}. {SOME_READ}: ui.help_bar. {NOT_KEPT}")));
            assert_eq!([read("config.toml"), read("config.toml.bak")], [damaged, backup], "{damaged:?}");

            std::fs::remove_file(dir.path().join("full")).unwrap();
            let (report, original) = open();
            assert_eq!(std::fs::read_to_string(original.unwrap()).unwrap(), backup, "{damaged:?}");
            assert_eq!(report.broken_moved_to.is_some(), !damaged.is_empty(), "{damaged:?}");
            assert!(!read("config.toml").contains("Client") && read("config.toml") != damaged, "{damaged:?}");
        }
    }

    /// The copy has the text that was loaded, also when another window saved the file before the copy is made.
    #[test]
    fn the_copy_of_the_settings_has_the_text_that_was_loaded() {
        let dir = temp();
        let (file, config) = (dir.path().join("config.toml"), "schema_version = 1\n[ui]\nhelp_bar = \"Client\"\n");
        std::fs::write(&file, config).unwrap();
        let (_, report, files) = open_reading(OpenOptions::new(Location::Dir(dir.path().into())));
        std::fs::write(&file, "schema_version = 1\n").unwrap();
        let kept = keep_original(&report, &files).unwrap();
        assert_eq!(std::fs::read_to_string(kept).unwrap(), config);
    }

    /// A saved value the start cannot read is told in the status bar, before the notices already there. The log names
    /// the setting, without a key the user's files gave it and without the saved value.
    #[test]
    fn a_reset_setting_is_told_and_logged_without_file_names() {
        let config = "schema_version = 1\n[ui]\nhelp_bar = \"Client\"\n[ui.recent_keys]\n\"/Users/jane/Secret.ai\" = 7\n";
        let (dir, report, status) = start_with(config, "Safe Mode");
        let kept = file_name(&kept_files(dir.path())[0]);
        assert_eq!(status, format!("{SOME_READ}: ui.help_bar, ui.recent_keys. The original file is kept as {kept}; Safe Mode"));
        assert_eq!(load_problems(&report), "defaults used for: ui.help_bar, ui.recent_keys");
        let (dir, report, status) = start_with("schema_version = 1\n[ui]\nhelp_bar = true\n", "Safe Mode");
        assert!(!report.has_problems(), "{report:?}");
        assert_eq!(status, "Safe Mode", "a readable file has nothing to tell");
        assert!(kept_files(dir.path()).is_empty(), "and is not copied");
    }

    /// A damaged file is told with the name it is kept under, and the log leaves out its folder.
    #[test]
    fn a_damaged_file_is_told_with_the_name_it_is_kept_under() {
        let (dir, report, status) = start_with("[ui\n", "");
        let kept = file_name(report.broken_moved_to.as_ref().unwrap());
        assert_eq!(std::fs::read_to_string(dir.path().join(&kept)).unwrap(), "[ui\n");
        assert_eq!(status, format!("{NONE_READ}. The damaged file is kept as {kept}"));
        assert_eq!(load_problems(&report), format!("the damaged file is kept as {kept}"));
    }

    /// An empty or damaged file is restored from its backup, and the status bar and the log say so. A damaged file is
    /// told with the name it is kept under.
    #[test]
    fn a_file_restored_from_its_backup_is_told() {
        for damaged in ["", "[ui\n"] {
            let dir = temp();
            let file = dir.path().join("config.toml");
            std::fs::write(&file, damaged).unwrap();
            let good = "schema_version = 1\n[ui]\nhelp_bar = false\n";
            std::fs::write(dir.path().join("config.toml.bak"), good).unwrap();
            let (store, report) = SettingsStore::<AppSettings>::open_at(dir.path());
            assert!(!store.get().ui.help_bar, "{damaged:?}: the backup's value");
            let (mut notice, mut log) = (BACKUP_USED.to_string(), "the backup of the settings file is used".to_string());
            if !damaged.is_empty() {
                let kept = file_name(report.broken_moved_to.as_ref().unwrap());
                notice.push_str(&format!(". The damaged file is kept as {kept}"));
                log.push_str(&format!("; the damaged file is kept as {kept}"));
            }
            assert_eq!(reset_notice(&report, None), Some(notice), "{damaged:?}");
            assert_eq!(load_problems(&report), log, "{damaged:?}");
        }
    }

    /// A backup with a value that cannot be read: the notice tells the backup and the reset setting. The copy has the
    /// text of the backup, which holds that value, and not that of the empty or damaged file.
    #[test]
    fn a_backup_with_an_unreadable_setting_tells_both() {
        for damaged in ["", "[ui\n"] {
            let dir = temp();
            let backup = "schema_version = 1\n[ui]\nhelp_bar = \"Client\"\n";
            std::fs::write(dir.path().join("config.toml"), damaged).unwrap();
            std::fs::write(dir.path().join("config.toml.bak"), backup).unwrap();
            let (_, report, files) = open_reading(OpenOptions::new(Location::Dir(dir.path().into())));
            let kept = keep_original(&report, &files).unwrap();
            assert_eq!(std::fs::read_to_string(&kept).unwrap(), backup, "{damaged:?}");
            let damaged_file = report.broken_moved_to.as_ref().map(|path| format!(". The damaged file is kept as {}", file_name(path)));
            assert_eq!(damaged_file.is_some(), !damaged.is_empty(), "{damaged:?}");
            let mut notice = format!("{BACKUP_USED}{}. {SOME_READ}: ui.help_bar", damaged_file.unwrap_or_default());
            notice.push_str(&format!(". The original file is kept as {}", file_name(&kept)));
            assert_eq!(reset_notice(&report, Some(&kept)), Some(notice), "{damaged:?}");
            assert!(load_problems(&report).ends_with("defaults used for: ui.help_bar"), "{damaged:?}");
        }
        let dir = temp();
        std::fs::write(dir.path().join("config.toml"), "").unwrap();
        std::fs::write(dir.path().join("config.toml.bak"), "schema_version = 1\n[ui]\nhelp_bar = \"Client\"\n").unwrap();
        let (_, report) = SettingsStore::<AppSettings>::open_at(dir.path());
        assert_eq!(reset_notice(&report, None), Some(format!("{BACKUP_USED}. {SOME_READ}: ui.help_bar. {NOT_KEPT}")));
        assert_eq!(load_problems(&report), "the backup of the settings file is used; defaults used for: ui.help_bar");
    }

    /// A malformed action of the backup used for an empty or damaged file is told too, and the copy has the text of the
    /// backup.
    #[test]
    fn a_malformed_action_of_a_backup_is_told_and_kept() {
        for damaged in ["", "[ui\n"] {
            let dir = temp();
            let backup = "schema_version = 1\n[ui]\naction_sets = [{ name = \"Mine\", actions = [7] }]\n";
            std::fs::write(dir.path().join("config.toml.bak"), backup).unwrap();
            let (report, status) = start_in(dir.path(), damaged, "");
            let moved = report.broken_moved_to.as_ref().map(|path| file_name(path));
            assert_eq!(moved.is_some(), !damaged.is_empty(), "{damaged:?}");
            let kept: Vec<_> = kept_files(dir.path()).into_iter().filter(|path| moved.as_ref() != Some(&file_name(path))).collect();
            assert_eq!(kept.len(), 1, "{damaged:?}: {kept:?}");
            assert_eq!(std::fs::read_to_string(&kept[0]).unwrap(), backup, "{damaged:?}");
            let told = |the: &str| moved.as_ref().map(|name| format!("{the} damaged file is kept as {name}")).unwrap_or_default();
            let copy = format!("{ACTIONS_LEFT_OUT}. The original file is kept as {}", file_name(&kept[0]));
            assert_eq!(status, format!("{BACKUP_USED}{}. {copy}", told(". The")), "{damaged:?}");
            let left_out = "unreadable parts left out of: ui.action_sets";
            assert_eq!(load_problems(&report), format!("the backup of the settings file is used{}; {left_out}", told("; the")), "{damaged:?}");
        }
    }

    /// A file of a newer version keeps its values, so only the notice that changes are not saved applies.
    #[test]
    fn a_file_that_is_not_written_has_no_reset_notice() {
        let (dir, report, status) = start_with("schema_version = 999\n[ui]\nhelp_bar = \"new\"\n", "");
        assert_eq!(report.section_errors.len(), 1);
        assert_eq!(status, "");
        assert!(kept_files(dir.path()).is_empty(), "the file itself stays as it is");
        let log = load_problems(&report);
        assert!(log.starts_with("defaults used for: ui.help_bar; changes are not saved: "), "{log}");
    }

    /// The actions of a file that is not written play without their unreadable parts too, so the start tells it.
    #[test]
    fn unread_actions_of_a_file_that_is_not_written_are_told() {
        let (dir, _, status) = start_with("schema_version = 999\n[ui]\naction_sets = [7]\n", "");
        assert_eq!(status, ACTIONS_LEFT_OUT);
        assert!(kept_files(dir.path()).is_empty(), "the file itself stays as it is");
    }

    #[test]
    fn read_only_io_problems_log_the_error_kind_without_the_path() {
        let error = || std::io::Error::new(std::io::ErrorKind::PermissionDenied, "/Users/jane/x");
        let rows = [
            (ReadOnlyReason::DirUnavailable(error()), "changes are not saved: the settings folder cannot be created (permission denied)"),
            (ReadOnlyReason::DirNotWritable(error()), "changes are not saved: the settings folder is not writable (permission denied)"),
            (ReadOnlyReason::Unreadable(error()), "changes are not saved: the file cannot be read (permission denied)"),
            (ReadOnlyReason::CannotMoveAside(error()), "changes are not saved: the damaged file cannot be moved aside (permission denied)"),
        ];
        let (_, mut report) = SettingsStore::<AppSettings>::open(Location::Memory);
        for (reason, expected) in rows {
            report.read_only = Some(reason);
            assert_eq!(load_problems(&report), expected);
        }
    }

    /// An old `ui.json` that cannot be read at all: the notice says whether the defaults or the still older file's
    /// preferences are used, and the log names the file without its folder.
    #[test]
    fn an_unreadable_import_is_told_and_logged_without_its_folder() {
        for (older, notice) in [(None, NONE_READ), (Some("{}"), OLDER_READ)] {
            // A folder with the start of a key path in its name.
            let dir = tempfile::Builder::new().prefix("ui.Jane-").tempdir().unwrap();
            let files = [dir.path().join(LEGACY_FILE), dir.path().join("older").join(LEGACY_FILE)];
            std::fs::write(&files[0], "{").unwrap();
            if let Some(text) = older {
                std::fs::create_dir(files[1].parent().unwrap()).unwrap();
                std::fs::write(&files[1], text).unwrap();
            }
            let legacy = files.map(|path| LegacyFile { paths: vec![path], parse: parse_legacy_slot }).into();
            let (_, report, files) = open_reading(OpenOptions::new(Location::Dir(dir.path().into())).legacy(legacy));
            assert!(matches!(files.texts().original, Original::Whole), "no text waits for a copy");
            assert_eq!(keep_original(&report, &files), None, "the old file is not changed");
            assert!(kept_files(dir.path()).is_empty());
            assert_eq!(reset_notice(&report, None).as_deref(), Some(notice));
            assert_eq!(load_problems(&report), "an old ui.json could not be read");
        }
    }

    /// The log's name of a setting: keys the defaults have are kept, keys the user made up are cut, also when they
    /// hold dots. A path of the old file's import has no `ui` before it.
    #[test]
    fn a_setting_is_named_by_the_keys_the_defaults_have() {
        let defaults = serde_json::json!({"color_panel": {"options": {}}, "recent_keys": {}});
        let name = |section| setting_name(&defaults, section);
        assert_eq!(name("ui.color_panel.options.Jane.ai"), "ui.color_panel.options");
        assert_eq!(name("ui.recent_keys./Users/jane/ui.json"), "ui.recent_keys");
        assert_eq!(name("ui.not_in_defaults.Jane"), "ui.not_in_defaults");
        assert_eq!(name("color_panel.options.Jane"), "color_panel.options");
        assert_eq!(name("docking"), "docking");
        assert_eq!(name("ui"), "ui");
    }

    /// The stack size of the thread the window runs on in the test below. This limit is well under the 1 MB that a
    /// Windows program reserves for its first thread by default and far under the 8 MB the app reserves. It holds with the
    /// interface crate optimized, as in the dev and release profiles. Without optimization the Layers panel needs more.
    const WINDOW_STACK: usize = 640 << 10;

    /// The window starts, draws a document with its usual panels, saves the preferences and reads them again on a small
    /// stack. An overflow ends the process of the test.
    #[test]
    fn the_window_draws_and_saves_the_preferences_on_a_small_stack() {
        use vectorcraft_ui_egui::testing::{app_frame, window_context};

        assert!(std::mem::size_of::<crate::App>() < std::mem::size_of::<VectorcraftApp>(), "The window keeps the app in a box.");

        let dir = temp();
        let start = || {
            let (store, report) = SettingsStore::<AppSettings>::open_at(dir.path());
            let store = SharedSettings::new(store);
            let app = start_app(Session::new(), Services::default(), Some(&store));
            (store, Unsaved::new(&report), app)
        };
        let window = || {
            let ctx = window_context();
            let (store, mut unsaved, mut app) = start();
            let frames = |app: &mut VectorcraftApp| {
                for _ in 0..3 {
                    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0));
                    app_frame(app, &ctx, egui::RawInput { focused: true, screen_rect: Some(screen), ..Default::default() });
                }
            };
            frames(&mut app);
            app.run("file.new", serde_json::json!({"width": 600, "height": 400})).unwrap();
            app.run("shape.rectangle", serde_json::json!({"x": 20, "y": 20, "width": 100, "height": 80})).unwrap();
            frames(&mut app);
            for panel in ["color", "swatches", "stroke", "character", "layers", "properties"] {
                app.run("window.panel", serde_json::json!({ "panel": panel })).unwrap();
                frames(&mut app);
            }
            let mut clock = SampleClock::new();
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            app.ui.help_bar = !app.ui.help_bar;
            for _ in 0..2 {
                clock.advance(Duration::from_secs(60));
                save_tick(&mut app, &store, &mut unsaved, clock.now());
            }
            let (_, _, again) = start();
            assert_eq!(again.ui.help_bar, app.ui.help_bar, "the next start reads the change");
            assert_ne!(again.ui.help_bar, AppSettings::default().ui.help_bar);
            let without_store = start_app(Session::new(), Services::default(), None);
            assert_eq!(without_store.ui.help_bar, AppSettings::default().ui.help_bar);
        };
        std::thread::scope(|s| std::thread::Builder::new().stack_size(WINDOW_STACK).spawn_scoped(s, window).unwrap().join().unwrap());
    }

    /// Another program damages the file while the app runs: the save that finds it tells the name it is kept under.
    /// The message waits for background work, whose line stays, and File › Exit's "quit" stays too.
    #[test]
    fn a_file_damaged_while_the_app_runs_is_told_at_the_next_save() {
        for before in ["Opened", "Saving…", "quit"] {
            let dir = temp();
            Window::open(dir.path()).save();
            let (store, report) = SettingsStore::<AppSettings>::open_at(dir.path());
            let (store, mut unsaved) = (SharedSettings::new(store), Unsaved::new(&report));
            let mut app = Window::open(dir.path()).app;
            let mut clock = SampleClock::new();
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            std::fs::write(dir.path().join("config.toml"), "[ui\n").unwrap();
            app.ui.help_bar = !app.ui.help_bar;
            app.services.write_shared = Some(std::sync::Arc::new(|_: &str, _: &[u8]| Err("no files are written here".into())));
            let held = (before == "Saving…").then(|| vectorcraft_ui_egui::testing::clipboard::hold_worker(&mut app, "Saving"));
            app.ui.status = before.into();
            clock.advance(SAVE_EVERY);
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            clock.advance(Duration::from_secs(3600));
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            assert_eq!(saved(dir.path()).ui.help_bar, app.ui.help_bar);
            if let Some(held) = held {
                assert_eq!(app.ui.status, before);
                drop(held);
                vectorcraft_ui_egui::background::wait_until(&mut app, |_| false);
                save_tick(&mut app, &store, &mut unsaved, clock.now());
            }
            if before == "quit" {
                assert_eq!(app.ui.status, before);
                assert_eq!(store.lock().take_moved_aside().len(), 1, "the message is still to come");
            } else {
                assert!(app.ui.status.starts_with("The preferences file was damaged, so it is kept as config.broken-"), "{}", app.ui.status);
                if before == "Opened" {
                    assert!(app.ui.status.ends_with(before), "{}", app.ui.status);
                }
                assert!(store.lock().take_moved_aside().is_empty());
            }
        }
    }

    #[test]
    fn a_moved_aside_file_is_reported_while_a_save_failure_is_pending() {
        for replace_status in [false, true] {
            let dir = temp();
            let mut window = Window::open(dir.path());
            window.save();
            let damaged = ["[ui\n", "[tools\n"];
            for text in damaged {
                std::fs::write(dir.path().join("config.toml"), text).unwrap();
                window.app.ui.help_bar = !window.app.ui.help_bar;
                window.save();
            }

            // Present the queued names and a write failure together.
            let Window { store, mut app } = window;
            let store = SharedSettings::new(store);
            let now = SampleClock::new().now();
            let mut unsaved = Unsaved { sampled: Some(now), ..Unsaved::default() };
            let failure = Unsaved::because("disk full");
            unsaved.failed(failure.clone());
            app.status("");
            assert_eq!(save_tick(&mut app, &store, &mut unsaved, now), Some(now));
            let (notice, shown_failure) = app.ui.status.split_once("; ").unwrap();
            let kept = notice.strip_prefix("The preferences file was damaged, so it is kept as ").unwrap();
            let contents: Vec<_> = kept.split(", ").map(|name| std::fs::read_to_string(dir.path().join(name)).unwrap()).collect();
            assert_eq!(contents, damaged);
            assert_eq!(shown_failure, failure);
            let notice = notice.to_owned();

            if replace_status {
                app.status("Opened");
            }
            assert_eq!(unsaved.clear(&mut app, true), !replace_status);
            assert_eq!(app.ui.status, if replace_status { "Opened" } else { &notice });
        }
    }

    /// Preferences a newer version saved: the window says changes are not saved, at start and on
    /// each change to a preference, and leaves the file as it was.
    #[test]
    fn preferences_a_newer_version_saved_say_that_changes_are_not_saved() {
        let dir = temp();
        let file = dir.path().join("config.toml");
        let text = "schema_version = 999\n";
        std::fs::write(&file, text).unwrap();
        let (store, report) = SettingsStore::<AppSettings>::open_at(dir.path());
        let (store, mut unsaved) = (SharedSettings::new(store), Unsaved::new(&report));
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let mut now = Instant::now();
        app.ui.status.clear();
        assert!(save_tick(&mut app, &store, &mut unsaved, now).is_some(), "a frame draws the notice");
        let notice = std::mem::take(&mut app.ui.status);
        assert!(notice.contains("not saved"), "{notice}");
        now += SAVE_EVERY;
        save_tick(&mut app, &store, &mut unsaved, now);
        assert!(app.ui.status.is_empty(), "nothing changed");
        app.run("prefs.set", serde_json::json!({"key": "showToolTips", "value": false})).unwrap();
        app.ui.status = "Saved".to_string();
        now += SAVE_EVERY;
        save_tick(&mut app, &store, &mut unsaved, now);
        assert_eq!(app.ui.status, notice);
        let prefs = app.session.prefs.clone();
        app.session.prefs.tool_settings.insert("pen".into(), serde_json::json!({"size": u64::MAX}).as_object().unwrap().clone());
        app.ui.status = "Saved".into();
        now += SAVE_EVERY;
        save_tick(&mut app, &store, &mut unsaved, now);
        assert_eq!(app.ui.status, notice, "the known read-only reason survives an unserializable in-memory edit");
        app.session.prefs = prefs;
        app.run("prefs.set", serde_json::json!({"key": "showToolTips", "value": true})).unwrap();
        app.ui.status = "quit".to_string();
        now += SAVE_EVERY;
        save_tick(&mut app, &store, &mut unsaved, now);
        assert_eq!(app.ui.status, "quit", "File › Exit still ends the app");
        flush(&app, &store, &mut unsaved);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text, "the newer file is left as it was");
    }

    /// A preferences file that stops taking changes while the window is open is reported once, and
    /// a file that takes them is not.
    #[test]
    fn a_save_that_fails_while_the_app_runs_is_reported() {
        let dir = temp();
        let (store, report) = SettingsStore::<AppSettings>::open_at(dir.path());
        let (store, mut unsaved) = (SharedSettings::new(store), Unsaved::new(&report));
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.ui.status.clear();
        // Each tick is past the store's quiet period, which it counts from the real time.
        let later = |now: Instant| now + Duration::from_secs(3600);
        let mut now = later(Instant::now());
        save_tick(&mut app, &store, &mut unsaved, now);
        assert!(dir.path().join("config.toml").is_file(), "the file takes the settings");
        assert!(app.ui.status.is_empty(), "{}", app.ui.status);
        std::fs::write(dir.path().join("config.toml"), "schema_version = 999\n").unwrap();
        app.ui.status_bar = !app.ui.status_bar;
        app.ui.status = "Saved".to_string();
        now = later(now);
        save_tick(&mut app, &store, &mut unsaved, now);
        assert!(app.ui.status.contains("not being saved"), "{}", app.ui.status);
        app.ui.status = "Saved".to_string();
        now = later(now);
        save_tick(&mut app, &store, &mut unsaved, now);
        assert_eq!(app.ui.status, "Saved", "reported once");
    }

    /// A setting outside the engine preferences brings the notice back when it changes; a recent file or
    /// glyph does not.
    #[test]
    fn a_changed_interface_setting_says_that_changes_are_not_saved() {
        let dir = temp();
        std::fs::write(dir.path().join("config.toml"), "schema_version = 999\n").unwrap();
        let (store, report) = SettingsStore::<AppSettings>::open_at(dir.path());
        let (store, mut unsaved) = (SharedSettings::new(store), Unsaved::new(&report));
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let mut now = Instant::now();
        app.ui.status.clear();
        save_tick(&mut app, &store, &mut unsaved, now);
        let notice = app.ui.status.clone();
        assert!(notice.contains("not saved"), "{notice}");
        app.ui.recent_files.push("drawing.svg".to_string());
        app.ui.status = "Opened".to_string();
        now += SAVE_EVERY;
        save_tick(&mut app, &store, &mut unsaved, now);
        assert_eq!(app.ui.status, "Opened", "a recent file is not a preference");
        app.ui.glyphs_panel.recent.push("A".into());
        now += SAVE_EVERY;
        save_tick(&mut app, &store, &mut unsaved, now);
        assert_eq!(app.ui.status, "Opened", "a recent glyph is not a preference");
        app.run("window.helpBar", serde_json::Value::Null).unwrap();
        app.ui.status = "Opened".to_string();
        now += SAVE_EVERY;
        save_tick(&mut app, &store, &mut unsaved, now);
        assert_eq!(app.ui.status, notice);
    }

    /// Overwriting a named workspace changes a preference even when its name matches a history field.
    #[test]
    fn user_named_workspace_settings_are_not_filtered_out() {
        let dir = temp();
        std::fs::write(dir.path().join("config.toml"), "schema_version = 999\n").unwrap();
        let (store, report) = SettingsStore::<AppSettings>::open_at(dir.path());
        let (store, mut unsaved) = (SharedSettings::new(store), Unsaved::new(&report));
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let mut now = Instant::now();
        for name in [
            "recent_files",
            "recentNewDocs",
            "last_folders",
            "recent_fonts",
            "recent",
            "recent_commands",
            "command_uses",
            "learn_progress",
            "group_tool",
            "tools_last_used",
            "toolsLastUsed",
            "last_used",
            "mine",
        ] {
            vectorcraft_ui_egui::workspaces::save_as(&mut app.ui, name).unwrap();
            app.ui.help_bar = !app.ui.help_bar;
            now += SAVE_EVERY;
            save_tick(&mut app, &store, &mut unsaved, now);
            app.ui.status = "Opened".into();
            vectorcraft_ui_egui::workspaces::save_as(&mut app.ui, name).unwrap();
            now += SAVE_EVERY;
            save_tick(&mut app, &store, &mut unsaved, now);
            assert!(app.ui.status.contains("not saved"), "{name}: {}", app.ui.status);
            app.ui.status = "Opened".into();
            now += SAVE_EVERY;
            save_tick(&mut app, &store, &mut unsaved, now);
            assert_eq!(app.ui.status, "Opened", "unchanged workspace {name}");
        }
    }

    /// History field names inside tool settings remain preferences; histories at schema paths do not.
    #[test]
    fn history_names_inside_tool_settings_are_preserved() {
        let app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let mut before = from_app(&app);
        before.ui.engine_prefs["toolSettings"] = serde_json::json!({"pen": {"last_used": true}});
        let mut after = before.clone();
        after.ui.engine_prefs["toolSettings"]["pen"]["last_used"] = serde_json::json!(false);
        assert_ne!(chosen_settings(&before), chosen_settings(&after));
        after = before.clone();
        after.ui.recent_files.push("drawing.svg".into());
        after.ui.recent_keys.insert("drawing.svg".into(), "/drawings/drawing.svg".into());
        after.ui.glyphs_panel.recent.push("A".into());
        after.ui.engine_prefs["recentNewDocs"] = serde_json::json!([{"name": "Drawing"}]);
        assert_eq!(chosen_settings(&before), chosen_settings(&after), "histories at their schema paths do not count");
    }

    /// Tool histories in both saved and remembered workspaces are excluded without dropping their settings.
    #[test]
    fn workspace_and_toolbar_histories_do_not_count_as_choices() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.ui.custom_toolbars.push(serde_json::from_value(serde_json::json!({"id": 1, "name": "Tools", "slots": [["pen", "curvature"]]})).unwrap());
        vectorcraft_ui_egui::workspaces::save_as(&mut app.ui, "recent").unwrap();
        let record = app.ui.workspaces.records["recent"].clone();
        app.ui.workspaces.edited.insert("recent".into(), record);
        let before = from_app(&app);
        let mut after = before.clone();
        let slot = 0;
        after.ui.custom_toolbars[0].last_used.set(slot, "curvature".into());
        for record in after.ui.workspaces.records.values_mut().chain(after.ui.workspaces.edited.values_mut()) {
            record.tools_last_used.set(slot, "curvature".into());
            record.toolbars[0].last_used.set(slot, "curvature".into());
        }
        assert_eq!(chosen_settings(&before), chosen_settings(&after), "remembered tool choices are history");
        after.ui.custom_toolbars[0].name = "Drawing".into();
        assert_ne!(chosen_settings(&before), chosen_settings(&after), "a renamed toolbar is a preference");
        after = before.clone();
        after.ui.workspaces.edited.get_mut("recent").unwrap().help_bar = !before.ui.workspaces.edited["recent"].help_bar;
        assert_ne!(chosen_settings(&before), chosen_settings(&after), "remembered workspace settings remain preferences");
    }

    /// A deferred UI preference change wakes an idle window even when the read-only store has no write due.
    #[test]
    fn the_next_sample_wakes_an_idle_read_only_window() {
        let dir = temp();
        std::fs::write(dir.path().join("config.toml"), "schema_version = 999\n").unwrap();
        let (store, report) = SettingsStore::<AppSettings>::open_at(dir.path());
        let (store, mut unsaved) = (SharedSettings::new(store), Unsaved::new(&report));
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let mut clock = SampleClock::new();
        let now = clock.now();
        app.ui.status.clear();
        assert_eq!(save_tick(&mut app, &store, &mut unsaved, now), Some(now), "draw the startup notice now");
        app.ui.status = "Opened".into();
        app.run("window.helpBar", serde_json::Value::Null).unwrap();
        app.ui.status = "Opened".into();
        clock.advance(Duration::from_millis(100));
        let due = save_tick(&mut app, &store, &mut unsaved, clock.now()).unwrap();
        assert!(due > clock.now() && due <= now + SAVE_EVERY, "the next sample has a deadline");
        assert_eq!(app.ui.status, "Opened", "not sampled early");
        clock.advance(due.duration_since(clock.now()));
        assert_eq!(save_tick(&mut app, &store, &mut unsaved, clock.now()), Some(clock.now()), "draw the changed-preference notice now");
        assert!(app.ui.status.contains("not saved"), "{}", app.ui.status);
        app.ui.status = "Opened".into();
        clock.advance(SAVE_EVERY);
        let next = save_tick(&mut app, &store, &mut unsaved, clock.now()).unwrap();
        assert!(next > clock.now(), "unchanged settings schedule another sample without a redraw loop");
        assert_eq!(app.ui.status, "Opened");
    }

    /// The first preference changed after a save began to fail brings the message back.
    #[test]
    fn the_first_change_after_a_failed_save_is_reported() {
        let dir = temp();
        let (store, report) = SettingsStore::<AppSettings>::open_at(dir.path());
        let (store, mut unsaved) = (SharedSettings::new(store), Unsaved::new(&report));
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.ui.status.clear();
        let later = |now: Instant| now + Duration::from_secs(3600);
        let mut now = later(Instant::now());
        save_tick(&mut app, &store, &mut unsaved, now);
        std::fs::write(dir.path().join("config.toml"), "schema_version = 999\n").unwrap();
        app.ui.status_bar = !app.ui.status_bar;
        now = later(now);
        save_tick(&mut app, &store, &mut unsaved, now);
        let notice = std::mem::take(&mut app.ui.status);
        assert!(notice.contains("not being saved"), "{notice}");
        app.run("prefs.set", serde_json::json!({"key": "showToolTips", "value": false})).unwrap();
        app.ui.status = "Saved".to_string();
        now = later(now);
        save_tick(&mut app, &store, &mut unsaved, now);
        assert_eq!(app.ui.status, notice);
    }

    /// A change that waits in the store for its quiet period asks for the frame that writes it.
    #[test]
    fn a_change_that_waits_to_be_saved_asks_for_a_frame() {
        let dir = temp();
        let (store, report) = SettingsStore::<AppSettings>::open_at(dir.path());
        let (store, mut unsaved) = (SharedSettings::new(store), Unsaved::new(&report));
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let clock = SampleClock::new();
        let now = clock.now();
        store.lock().update_at(now, |settings| *settings = from_app(&app));
        let due = save_tick(&mut app, &store, &mut unsaved, now).unwrap();
        let write_due = store.lock().tick(now).next_deadline.unwrap();
        assert_eq!(due, write_due, "keep the earlier pending-write deadline");
        assert!(due < now + SAVE_EVERY);
        assert!(!dir.path().join("config.toml").exists(), "the change waits");
    }

    /// Recovery clears its own notice immediately and preserves a newer status message.
    #[test]
    fn a_save_that_works_again_takes_the_message_away() {
        for replace_notice in [false, true] {
            let dir = temp();
            let (store, report) = SettingsStore::<AppSettings>::open_at(dir.path());
            // A folder in the file's place.
            let in_the_way = dir.path().join("config.toml");
            std::fs::create_dir(&in_the_way).unwrap();
            let (store, mut unsaved) = (SharedSettings::new(store), Unsaved::new(&report));
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.ui.status.clear();
            let mut clock = SampleClock::new();
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            assert!(app.ui.status.contains("not being saved"), "{}", app.ui.status);
            if replace_notice {
                app.ui.status = "Opened".into();
            }
            std::fs::remove_dir(&in_the_way).unwrap();
            clock.advance(Duration::from_secs(3600));
            let due = save_tick(&mut app, &store, &mut unsaved, clock.now()).unwrap();
            if replace_notice {
                assert_eq!(app.ui.status, "Opened", "recovery preserves the newer message");
                assert!(due > clock.now(), "no status redraw is needed");
            } else {
                assert_eq!(due, clock.now(), "draw the cleared notice immediately");
                assert!(app.ui.status.is_empty(), "{}", app.ui.status);
            }
        }
    }

    /// A save that fails for another reason than the last one: the message gives the new reason.
    #[test]
    fn a_save_that_fails_for_a_different_reason_updates_the_message() {
        let dir = temp();
        let (store, report) = SettingsStore::<AppSettings>::open_at(dir.path());
        let file = dir.path().join("config.toml");
        std::fs::create_dir(&file).unwrap();
        let (store, mut unsaved) = (SharedSettings::new(store), Unsaved::new(&report));
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.ui.status.clear();
        let mut now = Instant::now() + Duration::from_secs(3600);
        save_tick(&mut app, &store, &mut unsaved, now);
        assert!(app.ui.status.contains("not being saved"), "{}", app.ui.status);
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&file, "schema_version = 999\n").unwrap();
        now += Duration::from_secs(3600);
        save_tick(&mut app, &store, &mut unsaved, now);
        assert!(app.ui.status.contains("schema version 999"), "{}", app.ui.status);
    }

    /// Real files exercise merging, failed writes and retries across two windows. Idle samples,
    /// later edits and exit must preserve the other window's settings.
    #[test]
    fn local_samples_preserve_merged_preferences() {
        for fail_write in [false, true] {
            let dir = temp();
            Window::open(dir.path()).save();
            let (store, report) = SettingsStore::<AppSettings>::open_at(dir.path());
            let mut app = Window::open(dir.path()).app;
            let (store, mut unsaved) = (SharedSettings::new(store), Unsaved::new(&report));
            let mut clock = SampleClock::new();
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            let mut other = Window::open(dir.path());
            other.app.ui.status_bar = !app.ui.status_bar;
            other.save();
            app.ui.help_bar = !app.ui.help_bar;
            clock.advance(SAVE_EVERY);
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            assert_eq!(saved(dir.path()).ui.status_bar, other.app.ui.status_bar, "the first write merges the other window's edit");
            clock.advance(SAVE_EVERY);
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            assert!(!store.lock().is_dirty(), "an idle sample does not resubmit stale values");
            assert_eq!(saved(dir.path()).ui.status_bar, other.app.ui.status_bar);
            let file = dir.path().join("config.toml");
            if fail_write {
                std::fs::remove_file(&file).unwrap();
                std::fs::create_dir(&file).unwrap();
            }
            app.ui.help_bar = !app.ui.help_bar;
            clock.advance(SAVE_EVERY);
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            if fail_write {
                assert!(app.ui.status.contains("not being saved"), "{}", app.ui.status);
                assert!(store.lock().is_dirty(), "the failed change waits for retry");
                std::fs::remove_dir(&file).unwrap();
                clock.advance(SAVE_EVERY);
                save_tick(&mut app, &store, &mut unsaved, clock.now());
            }
            let back = saved(dir.path());
            assert_eq!(back.ui.help_bar, app.ui.help_bar, "later local edits are saved");
            assert_eq!(back.ui.status_bar, other.app.ui.status_bar, "later local edits preserve merged values");
            app.ui.help_bar = !app.ui.help_bar;
            flush(&app, &store, &mut unsaved);
            let back = saved(dir.path());
            assert_eq!(back.ui.help_bar, app.ui.help_bar, "exit saves unsampled local edits");
            assert_eq!(back.ui.status_bar, other.app.ui.status_bar, "exit preserves merged values");
        }
    }

    /// Real files exercise rejection and write recovery in one lifecycle. A rejected snapshot
    /// preserves the stored settings and baseline; correcting it still saves the local edits.
    #[test]
    fn an_invalid_local_sample_keeps_the_baseline_for_retry() {
        for (reject_first, keep_edit) in [(false, true), (false, false), (true, true)] {
            let dir = temp();
            Window::open(dir.path()).save();
            let (store, report) = SettingsStore::<AppSettings>::open_at(dir.path());
            let (store, mut unsaved) = (SharedSettings::new(store), Unsaved::new(&report));
            let mut app = Window::open(dir.path()).app;
            let mut clock = SampleClock::new();
            if !reject_first {
                save_tick(&mut app, &store, &mut unsaved, clock.now());
            }
            let baseline = unsaved.local.clone();
            let file = dir.path().join("config.toml");
            let original = std::fs::read_to_string(&file).unwrap();
            // TOML integers cannot hold an unsigned value above i64::MAX.
            app.session.prefs.tool_settings.insert("pen".into(), serde_json::json!({"size": u64::MAX}).as_object().unwrap().clone());
            app.ui.help_bar = !app.ui.help_bar;
            clock.advance(SAVE_EVERY);
            assert_eq!(save_tick(&mut app, &store, &mut unsaved, clock.now()), Some(clock.now()));
            assert!(app.ui.status.contains("not being saved"), "{}", app.ui.status);
            assert_eq!(unsaved.local, baseline, "a rejected sample does not advance the baseline");
            app.ui.status = "Opened".into();
            clock.advance(SAVE_EVERY);
            let due = save_tick(&mut app, &store, &mut unsaved, clock.now()).unwrap();
            assert!(due > clock.now(), "a repeated serialization failure waits before retrying");
            assert_eq!(app.ui.status, "Opened", "an unchanged rejected sample does not repeat the notice");
            app.session.prefs.tool_settings.get_mut("pen").unwrap().insert("size".into(), serde_json::json!(u64::MAX - 1));
            clock.advance(SAVE_EVERY);
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            assert!(app.ui.status.contains("not being saved"), "a changed rejected sample brings the notice back");
            app.ui.status = "quit".into();
            clock.advance(SAVE_EVERY);
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            assert_eq!(app.ui.status, "quit", "a serialization failure does not prevent exit");
            flush(&app, &store, &mut unsaved);
            assert_eq!(std::fs::read_to_string(&file).unwrap(), original, "exit also preserves the file on failure");
            app.session.prefs.tool_settings.remove("pen");
            if !keep_edit {
                app.ui.help_bar = !app.ui.help_bar;
            }
            app.ui.status = unsaved.message.clone().unwrap();
            clock.advance(SAVE_EVERY);
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            assert!(app.ui.status.is_empty(), "correcting or reverting the rejected edit clears its notice");
            assert_eq!(saved(dir.path()).ui.help_bar, app.ui.help_bar, "the corrected sample retries the local edit");
            assert!(unsaved.message.is_none(), "a successful retry clears the failure");
            std::fs::remove_file(&file).unwrap();
            std::fs::create_dir(&file).unwrap();
            app.ui.help_bar = !app.ui.help_bar;
            clock.advance(SAVE_EVERY);
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            assert!(app.ui.status.contains("not being saved"), "a later write failure is reported");
            app.ui.status = "Opened".into();
            clock.advance(SAVE_EVERY);
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            assert_eq!(app.ui.status, "Opened", "the earlier rejected sample no longer counts as a local change");
        }
    }

    /// Saving an older valid snapshot cannot dismiss a newer rejection. Only correcting or
    /// reverting the rejected edit clears the notice, including after another write failure.
    #[test]
    fn saving_an_older_snapshot_keeps_the_rejection_notice() {
        for keep_edit in [false, true] {
            let dir = temp();
            let (store, report) = SettingsStore::<AppSettings>::open_at(dir.path());
            let (store, mut unsaved) = (SharedSettings::new(store), Unsaved::new(&report));
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            let mut clock = SampleClock::new();
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            let file = dir.path().join("config.toml");
            std::fs::remove_file(&file).unwrap();
            std::fs::create_dir(&file).unwrap();
            app.ui.help_bar = !app.ui.help_bar;
            clock.advance(SAVE_EVERY);
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            assert!(store.lock().is_dirty(), "the valid snapshot waits for retry");
            app.session.prefs.tool_settings.insert("pen".into(), serde_json::json!({"size": u64::MAX}).as_object().unwrap().clone());
            clock.advance(SAVE_EVERY);
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            assert!(unsaved.rejected.is_some(), "the newer snapshot cannot be serialized");
            let notice = app.ui.status.clone();
            assert!(notice.contains("not being saved"), "{notice}");
            std::fs::remove_dir(&file).unwrap();
            clock.advance(Duration::from_millis(1));
            let retry = save_tick(&mut app, &store, &mut unsaved, clock.now()).unwrap();
            assert!(store.lock().is_dirty(), "the sampling retry started a new backoff period");
            assert!(retry > clock.now(), "the pending write has a future deadline");
            assert_eq!(app.ui.status, notice, "waiting for retry preserves the rejection");
            clock.advance(retry.duration_since(clock.now()));
            let due = save_tick(&mut app, &store, &mut unsaved, clock.now()).unwrap();
            assert!(!store.lock().is_dirty(), "the older valid snapshot was saved");
            assert_eq!(app.ui.status, notice, "saving older settings does not dismiss the rejection");
            assert_eq!(unsaved.message.as_ref(), Some(&notice));
            assert!(due > clock.now(), "no redraw is needed while the notice stays up");
            assert_eq!(saved(dir.path()).ui.help_bar, app.ui.help_bar);
            assert!(!saved_prefs(dir.path()).tool_settings.contains_key("pen"), "the rejected setting was not saved");
            app.session.prefs.tool_settings.remove("pen");
            if keep_edit {
                app.ui.help_bar = !app.ui.help_bar;
                // The corrected snapshot must also survive a failed write before recovery.
                std::fs::remove_file(&file).unwrap();
                std::fs::create_dir(&file).unwrap();
            }
            clock.advance(SAVE_EVERY);
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            assert!(unsaved.rejected.is_none(), "the corrected or reverted sample is accepted");
            if keep_edit {
                assert!(app.ui.status.contains("not being saved"), "a failed corrected write keeps a notice");
                assert!(store.lock().is_dirty());
                std::fs::remove_dir(&file).unwrap();
                clock.advance(SAVE_EVERY);
                save_tick(&mut app, &store, &mut unsaved, clock.now());
            }
            assert!(app.ui.status.is_empty(), "recovery dismisses the notice");
            assert!(unsaved.message.is_none());
            assert_eq!(saved(dir.path()).ui.help_bar, app.ui.help_bar, "the accepted settings reach disk");
        }
    }

    /// Rejected samples retain the earlier write deadline and allow both failed and successful
    /// retries of accepted settings. Repeated sampling alone must also make progress.
    #[test]
    fn rejected_samples_keep_accepted_writes_running() {
        let dir = temp();
        Window::open(dir.path()).save();
        let (store, report) =
            SettingsStore::<AppSettings>::open_with(OpenOptions::new(Location::Dir(dir.path().into())).debounce(SAVE_EVERY + Duration::from_secs(1)));
        let (store, mut unsaved) = (SharedSettings::new(store), Unsaved::new(&report));
        let mut app = Window::open(dir.path()).app;
        let mut clock = SampleClock::new();
        save_tick(&mut app, &store, &mut unsaved, clock.now());
        app.ui.help_bar = !app.ui.help_bar;
        clock.advance(SAVE_EVERY);
        store.lock().update_at(clock.now(), |settings| *settings = from_app(&app));
        let file = dir.path().join("config.toml");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        app.session.prefs.tool_settings.insert("pen".into(), serde_json::json!({"size": u64::MAX}).as_object().unwrap().clone());
        save_tick(&mut app, &store, &mut unsaved, clock.now());
        let notice = app.ui.status.clone();
        clock.advance(SAVE_EVERY);
        let due = save_tick(&mut app, &store, &mut unsaved, clock.now()).unwrap();
        assert!(due > clock.now() && due < clock.now() + SAVE_EVERY, "keep the earlier accepted-write deadline");
        clock.advance(due.duration_since(clock.now()));
        save_tick(&mut app, &store, &mut unsaved, clock.now());
        assert!(store.lock().is_dirty(), "the failed write remains pending");
        assert_eq!(app.ui.status, notice, "an older write failure cannot replace the rejection");
        std::fs::remove_dir(&file).unwrap();
        clock.advance(SAVE_EVERY);
        save_tick(&mut app, &store, &mut unsaved, clock.now());
        assert!(!store.lock().is_dirty(), "a sampling frame retries the accepted write");
        assert_eq!(app.ui.status, notice, "saving older settings preserves the rejection");
        assert_eq!(saved(dir.path()).ui.help_bar, app.ui.help_bar);
        assert!(!saved_prefs(dir.path()).tool_settings.contains_key("pen"));
        app.session.prefs.tool_settings.remove("pen");
        clock.advance(SAVE_EVERY);
        save_tick(&mut app, &store, &mut unsaved, clock.now());
        assert!(app.ui.status.is_empty(), "correction after write recovery clears the rejection");
        assert!(unsaved.write_error.is_none(), "the recovered write leaves no stale error");
    }

    /// A newer rejection takes precedence over write failures, including repeated retries. A
    /// correction before the next retry must immediately reveal the outstanding write error.
    #[test]
    fn correcting_a_rejection_restores_the_pending_write_error() {
        for becomes_read_only in [false, true] {
            let dir = temp();
            let (store, report) = SettingsStore::<AppSettings>::open_at(dir.path());
            let (store, mut unsaved) = (SharedSettings::new(store), Unsaved::new(&report));
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            let mut clock = SampleClock::new();
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            let file = dir.path().join("config.toml");
            std::fs::remove_file(&file).unwrap();
            std::fs::create_dir(&file).unwrap();
            app.ui.help_bar = !app.ui.help_bar;
            clock.advance(SAVE_EVERY);
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            let write_notice = app.ui.status.clone();
            app.session.prefs.tool_settings.insert("pen".into(), serde_json::json!({"size": u64::MAX}).as_object().unwrap().clone());
            clock.advance(SAVE_EVERY);
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            let rejection = app.ui.status.clone();
            assert_ne!(rejection, write_notice, "serialization and write failures have different reasons");
            if becomes_read_only {
                std::fs::remove_dir(&file).unwrap();
                std::fs::write(&file, "schema_version = 999\n").unwrap();
            }
            clock.advance(Duration::from_millis(1));
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            assert_eq!(app.ui.status, rejection, "a nonsampling write retry preserves the rejection reason");
            clock.advance(SAVE_EVERY);
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            assert_eq!(app.ui.status, rejection, "repeated rejected samples do not alternate reasons");
            let outstanding = unsaved.write_error.clone().unwrap();
            if becomes_read_only {
                assert!(outstanding.contains("schema version 999"), "the accepted write discovers the new read-only reason");
            } else {
                assert_eq!(outstanding, write_notice);
            }
            app.session.prefs.tool_settings.remove("pen");
            clock.advance(SAVE_EVERY);
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            assert!(unsaved.rejected.is_none());
            assert!(store.lock().is_dirty(), "the corrected snapshot still awaits a write");
            assert_eq!(app.ui.status, outstanding, "the outstanding write error is shown after correction");
            if becomes_read_only {
                assert_eq!(std::fs::read_to_string(&file).unwrap(), "schema_version = 999\n", "the newer file is preserved");
                continue;
            }
            std::fs::remove_dir(&file).unwrap();
            clock.advance(Duration::from_secs(3600));
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            assert!(app.ui.status.is_empty(), "write recovery clears its own notice");
            assert_eq!(saved(dir.path()).ui.help_bar, app.ui.help_bar);
        }
    }

    /// Exit flushes accepted edits even if the final sample is rejected. A clean store stays
    /// untouched, and an obstructed dirty store retains its accepted snapshot for another attempt.
    #[test]
    fn exit_with_a_rejected_sample_preserves_accepted_settings() {
        for (dirty, blocked) in [(false, false), (true, false), (true, true)] {
            let dir = temp();
            Window::open(dir.path()).save();
            let file = dir.path().join("config.toml");
            let original = std::fs::read_to_string(&file).unwrap();
            let (store, report) = SettingsStore::<AppSettings>::open_at(dir.path());
            let (store, mut unsaved) = (SharedSettings::new(store), Unsaved::new(&report));
            let mut app = Window::open(dir.path()).app;
            let mut clock = SampleClock::new();
            save_tick(&mut app, &store, &mut unsaved, clock.now());
            if dirty {
                std::fs::remove_file(&file).unwrap();
                std::fs::create_dir(&file).unwrap();
                app.ui.help_bar = !app.ui.help_bar;
                clock.advance(SAVE_EVERY);
                save_tick(&mut app, &store, &mut unsaved, clock.now());
                assert!(store.lock().is_dirty());
                if !blocked {
                    std::fs::remove_dir(&file).unwrap();
                }
            } else {
                // No accepted changes: even a now-missing file must not be recreated on rejection.
                std::fs::remove_file(&file).unwrap();
            }
            app.session.prefs.tool_settings.insert("pen".into(), serde_json::json!({"size": u64::MAX}).as_object().unwrap().clone());
            flush(&app, &store, &mut unsaved);
            if !dirty {
                assert!(!file.exists(), "a rejected sample without accepted edits writes nothing");
                std::fs::write(&file, &original).unwrap();
                flush(&app, &store, &mut unsaved);
                assert_eq!(std::fs::read_to_string(&file).unwrap(), original, "an existing clean file is untouched too");
                continue;
            }
            if blocked {
                assert!(file.is_dir(), "a failed exit write preserves the obstruction");
                assert!(store.lock().is_dirty(), "accepted settings survive the failed exit write");
                std::fs::remove_dir(&file).unwrap();
                flush(&app, &store, &mut unsaved);
            }
            assert!(!store.lock().is_dirty(), "exit saved the accepted snapshot");
            assert_eq!(saved(dir.path()).ui.help_bar, app.ui.help_bar);
            assert!(!saved_prefs(dir.path()).tool_settings.contains_key("pen"), "rejected data never reaches disk");
        }
    }

    #[test]
    fn exit_with_a_rejected_sample_drains_damage_notices_from_a_clean_store() {
        let dir = temp();
        let mut window = Window::open(dir.path());
        window.save();
        std::fs::write(dir.path().join("config.toml"), "[ui\n").unwrap();
        window.app.ui.help_bar = !window.app.ui.help_bar;
        window.save();
        assert!(!window.store.is_dirty());

        let Window { store, mut app } = window;
        app.session.prefs.tool_settings.insert("pen".into(), serde_json::json!({"size": u64::MAX}).as_object().unwrap().clone());
        let store = SharedSettings::new(store);
        flush(&app, &store, &mut Unsaved::default());
        assert!(store.lock().take_moved_aside().is_empty());
    }

    /// The status line and open palette reset at start: a window that has them up neither saves
    /// them nor writes over another window's setting it did not change.
    #[test]
    fn what_a_start_resets_is_left_out() {
        let dir = temp();
        Window::open(dir.path()).save();
        let (mut first, mut second) = (Window::open(dir.path()), Window::open(dir.path()));
        second.store.update(|s| s.ui.status_bar = false);
        second.store.flush().unwrap();
        first.app.ui.status = "Saved".to_string();
        first.app.ui.palette_query = "find".to_string();
        first.save();
        let back = saved(dir.path());
        assert!(!back.ui.status_bar, "the other window's setting survives");
        assert!(back.ui.status.is_empty() && back.ui.palette_query.is_empty(), "nothing a start resets is written");
    }

    /// The current Actions set is saved by name: another window inserting a set before it does not
    /// make a different set current.
    #[test]
    fn the_current_action_set_follows_its_set_in_the_merged_list() {
        let dir = temp();
        let mut base = Window::open(dir.path());
        base.set_sets(&["A", "B", "C"]);
        base.save();
        let (mut chooser, mut inserter) = (Window::open(dir.path()), Window::open(dir.path()));
        chooser.app.ui.action_set = Some("C".to_string());
        chooser.save();
        inserter.set_sets(&["Z", "A", "B", "C"]);
        inserter.save();
        let back = saved(dir.path());
        assert_eq!(back.ui.action_set.as_deref(), Some("C"));
        assert_eq!(set_names(&back), ["Z", "A", "B", "C"]);
    }

    /// The engine preferences as the saved file holds them.
    fn saved_prefs(dir: &Path) -> vectorcraft_engine::Prefs {
        serde_json::from_value(saved(dir).ui.engine_prefs).unwrap()
    }

    /// The folder preferences that keep a record of who chose the folder, with the record's key.
    const RECORDED: [(&str, &str); 2] = [("fontsFolder", "fontsFolderConfined"), ("pluginsFolder", "pluginsFolderConfined")];

    /// Sets the folders in [`RECORDED`] to `folder` as a client confined to `root` does.
    fn set_confined(app: &mut VectorcraftApp, root: &Path, folder: &Path) {
        let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[root], &[]).unwrap();
        vectorcraft_engine::file_access::confine(roots.as_ref(), || set_folders(app, folder));
    }

    fn set_folders(app: &mut VectorcraftApp, folder: &Path) {
        for (key, _) in RECORDED {
            app.run("prefs.set", serde_json::json!({"key": key, "value": folder})).unwrap();
        }
    }

    /// A window that clears and sets its own folder again, between two samples, does not free the
    /// folder a confined client set in another window meanwhile.
    #[test]
    fn a_window_does_not_lift_the_record_of_another_windows_folder() {
        let (dir, work) = (temp(), temp());
        let (first, second) = (work.path().join("first"), work.path().join("second"));
        for folder in [&first, &second] {
            std::fs::create_dir(folder).unwrap();
        }
        let mut start = Window::open(dir.path());
        set_confined(&mut start.app, work.path(), &first);
        start.save();
        let open = || {
            let mut window = Window::open(dir.path());
            vectorcraft_ui_egui::prefs_dialog::restore(&mut window.app);
            window
        };
        let (mut older, mut newer) = (open(), open());
        let mut local = None;
        submit(&mut older.store, &mut local, &from_app(&older.app)).unwrap();
        set_confined(&mut newer.app, work.path(), &second);
        newer.save();
        set_folders(&mut older.app, Path::new(""));
        set_folders(&mut older.app, &first);
        submit(&mut older.store, &mut local, &from_app(&older.app)).unwrap();
        older.store.flush().unwrap();

        let mut back = open();
        let prefs = back.app.session.prefs.to_json();
        for (key, record) in RECORDED {
            assert_eq!(prefs[key], serde_json::json!(second), "the newer window's {key}");
            assert_eq!(prefs[record], serde_json::json!({"folder": second, "real": ""}), "{record} is not lifted, and its place is not known");
        }
        set_folders(&mut back.app, Path::new(""));
    }

    /// Save for Web's settings, whose unset sizes and artboard are nulls in JSON, are saved and
    /// read back, and the preferences save after them (#11310).
    #[test]
    fn save_for_web_settings_are_saved() {
        let dir = temp();
        let mut window = Window::open(dir.path());
        let web = vectorcraft_engine::cmd::webexport::WebSettings { quality: 42, ..Default::default() };
        window.app.session.prefs.web_export_settings = Some(web.clone());
        window.save();
        assert_eq!(saved_prefs(dir.path()).web_export_settings, Some(web));
    }

    /// A null inside a saved value leaves its key out of the file, and an array holding one leaves
    /// the array out, so it reads as its default; a non-finite number, a null in JSON, too (#11310).
    #[test]
    fn nulls_inside_saved_values_leave_their_keys_out() {
        let dir = temp();
        let mut window = Window::open(dir.path());
        let pen = serde_json::json!({"gone": null, "kept": 2, "list": [1, null], "inner": {"gone": null, "kept": true}});
        window.app.session.prefs.tool_settings.insert("pen".into(), pen.as_object().unwrap().clone());
        window.app.session.prefs.keyboard_increment = f64::NAN;
        window.app.ui.svg_options = serde_json::json!({"gone": null, "kept": "a", "rows": [{"gone": null}]});
        window.save();
        let prefs = saved_prefs(dir.path());
        assert_eq!(serde_json::Value::Object(prefs.tool_settings["pen"].clone()), serde_json::json!({"kept": 2, "inner": {"kept": true}}));
        assert_eq!(prefs.keyboard_increment, vectorcraft_engine::Prefs::default().keyboard_increment);
        assert_eq!(saved(dir.path()).ui.svg_options, serde_json::json!({"kept": "a", "rows": [{}]}));
    }

    /// An action step without params, or with nulls among them, is saved and reads back as it was
    /// (#11310).
    #[test]
    fn action_steps_with_nulls_are_saved() {
        use craft::automation::actions::{Action, ActionStep};
        let dir = temp();
        let mut window = Window::open(dir.path());
        window.set_sets(&["Set"]);
        let with_nulls = serde_json::json!({"design": null, "angles": [null, 45]});
        let steps = vec![ActionStep::new("view.zoomIn", serde_json::Value::Null), ActionStep::new("graph.marker", with_nulls.clone())];
        let mut action = Action::new("Nulls", steps);
        action.set = Some("Set".to_string());
        window.app.ui.actions.push(action).unwrap();
        window.save();
        let back = saved(dir.path());
        let action = back.ui.actions.action(0).unwrap();
        assert_eq!(action.steps[0].params, serde_json::Value::Null);
        assert_eq!(action.steps[1].params, with_nulls);
    }

    /// A window saved through the store at 640 × 480 points.
    fn placed() -> craft::behavior::placement::Placement {
        craft::behavior::placement::Placement::new([640.0, 480.0], 1.0)
    }

    /// The window placement is kept in the preferences folder it is given, a portable copy's
    /// `VectorCraftData` included, and not in the platform's settings folder (#11249).
    #[test]
    fn the_window_placement_is_kept_in_the_preferences_folder() {
        let dir = temp();
        let portable = dir.path().join(crate::prefs_dir::profile::PORTABLE_DATA_DIR);
        let mut store = placement_store_in(Some(portable.clone()), None);
        assert_eq!(store.path(), Some(portable.join(PLACEMENT_FILE).as_path()));
        store.set(craft::window::restore::MAIN, &placed());
        assert!(store.save().unwrap());
        let back = placement_store_in(Some(portable), None);
        assert_eq!(back.get(craft::window::restore::MAIN), Some(placed()));
    }

    /// A run without preferences reads and writes no window placement.
    #[test]
    fn a_run_without_preferences_keeps_the_placement_in_memory() {
        let mut store = placement_store_in(None, None);
        assert_eq!(store.path(), None);
        store.set(craft::window::restore::MAIN, &placed());
        assert!(!store.save().unwrap(), "nothing is written");
    }

    /// Quitting right after a resize saves the window's last size: one the frames still held back,
    /// and one made while the write of an earlier size may still run. A window that ends while it is
    /// starting up saves none.
    #[test]
    fn quitting_right_after_a_resize_saves_the_windows_size() {
        use std::sync::{Arc, Mutex};

        let dir = temp();
        let placement = Arc::new(Mutex::new(placement_store_in(Some(dir.path().to_path_buf()), None)));
        let ctx = egui::Context::default();
        let system = Arc::new(craft::window::system::NoWindows);
        let spec = craft::ui::InstallSpec::new(craft::host::target::ShellInfo::default(), system).placement(placement.clone());
        craft::ui::install(&ctx, spec).unwrap();
        let resized = |time: f64, width: f32| {
            let rect = egui::Rect::from_min_size(egui::pos2(120.0, 80.0), egui::vec2(width, 700.0));
            let info =
                egui::ViewportInfo { inner_rect: Some(rect), outer_rect: Some(rect), native_pixels_per_point: Some(1.0), ..Default::default() };
            let raw = egui::RawInput { time: Some(time), viewports: std::iter::once((egui::ViewportId::ROOT, info)).collect(), ..Default::default() };
            ctx.run_ui(raw, |_| {}).drop_without_applying_deltas();
        };
        let (settings, _) = SettingsStore::<AppSettings>::open_at(dir.path());
        let settings = SharedSettings::new(settings);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.ui.actions.new_set("Kept").unwrap();
        let mut unsaved = Unsaved::default();
        let saved_width = || Store::at(&dir.path().join(PLACEMENT_FILE)).get(craft::window::restore::MAIN).map(|saved| saved.normal.size[0]);

        // Within the first second no write has started.
        resized(0.5, 900.0);
        assert_eq!(saved_width(), None, "the frames hold the change back");
        save_at_exit(&ctx, false, &app, &settings, &mut unsaved);
        assert_eq!(saved_width(), None, "a window still starting up leaves the saved placement alone");
        assert!(set_names(&saved(dir.path())).contains(&"Kept".to_string()), "its preferences are saved");
        save_at_exit(&ctx, true, &app, &settings, &mut unsaved);
        assert_eq!(saved_width(), Some(900.0));

        // The frame at 5 s starts a write; the next resize comes too soon for another.
        resized(5.0, 1000.0);
        resized(5.1, 1100.0);
        save_at_exit(&ctx, true, &app, &settings, &mut unsaved);
        assert_eq!(saved_width(), Some(1100.0));
        assert!(!placement.lock().unwrap().is_dirty(), "nothing is left to write");
    }

    /// Only the platform's own settings folder looks for an earlier build's placement, beside it in
    /// `vectorcraft`; a portable or `VECTORCRAFT_CONFIG_DIR` folder does not, even one named `VectorCraft`.
    #[test]
    fn only_the_platform_folder_looks_for_the_old_placement() {
        let platform = Path::new("/home/Application Support/VectorCraft");
        assert_eq!(old_placement_file(platform, Some(platform)), Some(PathBuf::from("/home/Application Support/vectorcraft").join(PLACEMENT_FILE)));
        let chosen = Path::new("/elsewhere/VectorCraft");
        assert_eq!(old_placement_file(chosen, Some(platform)), None);
        let linux = Path::new("/home/.config/vectorcraft");
        assert_eq!(old_placement_file(linux, Some(linux)), None, "one folder");
    }

    /// The placement an earlier build saved in the old file is taken when the preferences folder has
    /// none, and written to the preferences folder with the next save.
    #[test]
    fn the_placement_in_the_old_folder_is_taken_when_there_is_none() {
        let dir = temp();
        let old = dir.path().join("old").join(PLACEMENT_FILE);
        let mut earlier = Store::at(&old);
        earlier.set(craft::window::restore::MAIN, &placed());
        earlier.save().unwrap();
        let prefs = dir.path().join("VectorCraft");
        let mut store = placement_store_in(Some(prefs.clone()), Some(old));
        assert_eq!(store.get(craft::window::restore::MAIN), Some(placed()));
        assert!(store.save().unwrap(), "the taken placement is written to the preferences folder");
        assert!(prefs.join(PLACEMENT_FILE).is_file());
    }

    /// A placement already saved in the preferences folder is kept over the old file's.
    #[test]
    fn a_saved_placement_is_not_replaced_by_the_old_folders() {
        let dir = temp();
        let old = dir.path().join("old").join(PLACEMENT_FILE);
        let mut earlier = Store::at(&old);
        earlier.set(craft::window::restore::MAIN, &placed());
        earlier.save().unwrap();
        let prefs = dir.path().join("VectorCraft");
        let mut saved = placement_store_in(Some(prefs.clone()), None);
        let mine = craft::behavior::placement::Placement::new([800.0, 600.0], 2.0);
        saved.set(craft::window::restore::MAIN, &mine);
        saved.save().unwrap();
        assert_eq!(placement_store_in(Some(prefs), Some(old)).get(craft::window::restore::MAIN), Some(mine));
    }

    /// The window that did not choose keeps the other's choice, still by name after it deleted the
    /// set before it.
    #[test]
    fn the_other_windows_current_action_set_follows_its_set() {
        let dir = temp();
        let mut base = Window::open(dir.path());
        base.set_sets(&["A", "B", "C"]);
        base.save();
        let (mut chooser, mut deleter) = (Window::open(dir.path()), Window::open(dir.path()));
        deleter.set_sets(&["B", "C"]);
        deleter.save();
        chooser.app.ui.action_set = Some("C".to_string());
        chooser.save();
        let back = saved(dir.path());
        assert_eq!(back.ui.action_set.as_deref(), Some("C"));
        assert_eq!(set_names(&back), ["B", "C"]);
    }

    /// Two windows that are open together each save a workspace, an action set and a New Document preset. Whichever
    /// closes first, the next start has those of both, and two workspaces whose names give one id are told apart.
    #[test]
    fn two_windows_keep_each_others_workspaces_and_presets() {
        for first in [0, 1] {
            let dir = temp();
            let mut windows = [Window::open(dir.path()), Window::open(dir.path())];
            for (window, name) in windows.iter_mut().zip(["Type A", "Type-A"]) {
                vectorcraft_ui_egui::prefs_dialog::restore(&mut window.app);
                vectorcraft_ui_egui::workspaces::save_as(&mut window.app.ui, name).unwrap();
                window.set_sets(&[name]);
                window.app.session.execute("file.newPresets.save", &serde_json::json!({ "name": name })).unwrap();
            }
            windows[first].save();
            windows[1 - first].save();

            let back = saved(dir.path());
            let both = ["Type A".to_string(), "Type-A".to_string()];
            let sorted = |mut names: Vec<String>| {
                names.sort();
                names
            };
            assert_eq!(sorted(set_names(&back)), both);
            let presets = back.ui.engine_prefs["newDocPresets"].as_array().unwrap();
            assert_eq!(sorted(presets.iter().map(|preset| preset["name"].as_str().unwrap().to_string()).collect()), both);
            let workspaces = back.ui.sanitized().workspaces;
            assert_eq!(sorted(workspaces.set.saved.iter().map(|workspace| workspace.name.clone()).collect()), both);
            assert_ne!(workspaces.set.saved[0].id, workspaces.set.saved[1].id);
            assert_eq!(workspaces.records.len(), 2);
            // The workspace of the window that saved last is current.
            let current = workspaces.set.find(&workspaces.set.current).unwrap();
            assert_eq!(current.name, both[1 - first]);
        }
    }

    /// A window that has saved beside another one and saves again keeps what the other window saved, which its own lists
    /// do not show, and a workspace that it deletes stays deleted.
    #[test]
    fn a_window_that_saves_again_keeps_the_lists_of_the_other() {
        let dir = temp();
        let mut windows = [(Window::open(dir.path()), None), (Window::open(dir.path()), None)];
        for (window, local) in &mut windows {
            vectorcraft_ui_egui::prefs_dialog::restore(&mut window.app);
            submit(&mut window.store, local, &from_app(&window.app)).unwrap();
        }
        // The window at 1 saves twice, and then the window at 0 saves again.
        for (at, name, deleted) in [(0, "First", None), (1, "Second", None), (1, "Third", Some("Second")), (0, "Fourth", None)] {
            let (window, local) = &mut windows[at];
            vectorcraft_ui_egui::workspaces::save_as(&mut window.app.ui, name).unwrap();
            if let Some(deleted) = deleted {
                vectorcraft_ui_egui::workspaces::delete(&mut window.app.ui, deleted).unwrap();
            }
            window.app.session.execute("file.newPresets.save", &serde_json::json!({ "name": name })).unwrap();
            submit(&mut window.store, local, &from_app(&window.app)).unwrap();
            window.store.flush().unwrap();
        }

        let back = saved(dir.path());
        let mut workspaces: Vec<&str> = back.ui.workspaces.set.saved.iter().map(|workspace| workspace.name.as_str()).collect();
        workspaces.sort_unstable();
        assert_eq!(workspaces, ["First", "Fourth", "Third"]);
        let mut presets: Vec<&str> =
            back.ui.engine_prefs["newDocPresets"].as_array().unwrap().iter().map(|preset| preset["name"].as_str().unwrap()).collect();
        presets.sort_unstable();
        assert_eq!(presets, ["First", "Fourth", "Second", "Third"]);
    }
}
