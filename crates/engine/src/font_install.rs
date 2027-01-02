//! Installs a font drawn on artboards into the font store the Craft apps share (craft-libs `craft-font-store`), updates
//! it there and removes it: Create Font and the `document.installFont` and `document.removeInstalledFont` commands.
//!
//! The store keeps a family under this app's own source. A drawing holds one style, so an update keeps the family's
//! other installed styles, and a removal takes out one style.

use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use craft_font_catalog::{Catalog, FontEnv, Source};
pub use craft_font_store::{Caller, Cancel};
use craft_font_store::{Error, FontStore, InstalledFamily, InstalledFile, OwnFontError, OwnInstallError, own_source, sha256_hex};
use serde_json::{Value, json};

use crate::cmd::{CommandSpec, always, bad, cmd, has_doc};
use crate::font_design::{postscript_name, validate_family};
use crate::font_export::{FontOptions, KEY, Letters, Style, collect_with_metrics, export, parse_font_options};
use crate::{EngineError, Session};

pub const INSTALL: &str = "document.installFont";
pub const REMOVE: &str = "document.removeInstalledFont";

/// The name this app's families have in the store ([`own_source`]).
const APP: &str = "vectorcraft";

const NO_STORE: &str = "Fonts can't be installed here: there is no font store folder for this user.";
const NAME_IN_USE: &str = "Another installed font uses this family name. Choose a different family name.";
/// The error of [`OwnFonts::remove`] when the store does not have the font, for one because another app removed it.
pub const NOT_INSTALLED: &str = "This font is not installed.";
/// Said after an agent's install of a font that has copies for other programs ([`OwnFonts::copies_are_behind`]).
pub const COPIES_BEHIND: &str =
    "The font is installed, but other programs still have an earlier copy. Click Update in Create Font yourself to update it.";
const CHANGED_STYLE: &str = "The file of another installed style of this family was changed. Install or remove that style first.";
const ONLY_THE_PERSON: &str =
    "This font is also available to other programs, so only you can remove it: click Remove Installed Font in Create Font yourself.";

/// A font built with the checks of the export, ready to install.
#[derive(Clone, Debug)]
pub struct Build {
    family: String,
    style: Style,
    format: &'static str,
    bytes: Vec<u8>,
}

impl Build {
    /// Builds the font of `letters`: an OTF when the drawing turns TrueType bearings off, otherwise a TTF.
    pub fn new(letters: &Letters, family: &str, pairs: &str, style: Style, true_type_bearings: Option<bool>) -> Result<Self, String> {
        let format = format_of(true_type_bearings);
        let bytes = export(letters, family, pairs, format)?;
        Ok(Self { family: family.trim().to_owned(), style, format, bytes })
    }

    /// What two builds of one drawing have in common, at whatever time they were made.
    pub fn fingerprint(&self) -> Option<String> {
        fingerprint(&self.bytes)
    }
}

fn fingerprint(font: &[u8]) -> Option<String> {
    without_times(font).map(|font| sha256_hex(&font))
}

/// What a build may be written over.
#[derive(Clone, Copy)]
pub enum Over<'a> {
    /// Any build of the style, or none.
    Anything,
    /// The installed build of the style with this [`Build::fingerprint`], for an update that nobody asked for: a font
    /// removed meanwhile, also by another app, stays removed, and another build is left alone.
    Installed(&'a str),
}

/// The installed style of a family, read at one moment ([`OwnFonts::compare`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Compared {
    /// The installed font is the build, at whatever time either was made.
    pub same: bool,
    /// The [`OwnFonts::checksums`] of the files that were compared.
    pub checksums: Vec<String>,
}

/// The format an installed font has.
pub fn format_of(true_type_bearings: Option<bool>) -> &'static str {
    if true_type_bearings == Some(false) { "otf" } else { "ttf" }
}

/// What [`OwnFonts::install`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Installed {
    /// The store has the new build.
    Changed,
    /// The installed font already matches the build, so nothing was written.
    Unchanged,
    /// The build was canceled before anything was written.
    Canceled,
    /// There was no installed font for [`Over::Installed`], or another build of it, and the store is left as it is.
    Gone,
}

/// The person's store and an agent's store, both in one folder.
struct Stores {
    person: FontStore,
    agent: FontStore,
}

/// The fonts this app made in the font store.
pub struct OwnFonts {
    /// The folder of the store; `None` for the one the Craft apps share.
    dir: Option<PathBuf>,
    stores: OnceLock<Option<Stores>>,
    /// Installs and removals take turns, so two styles of one family installed at once are both kept. Other processes
    /// wait for [`lock`].
    turn: Mutex<()>,
    /// Goes up with each install and removal.
    generation: AtomicU64,
}

impl std::fmt::Debug for OwnFonts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OwnFonts").field("dir", &self.dir).finish_non_exhaustive()
    }
}

impl OwnFonts {
    /// The font store the Craft apps share. It opens on first use.
    pub fn shared() -> Self {
        Self::at(None)
    }

    /// A store in `dir`, without copies in the system's font folder.
    pub fn in_dir(dir: PathBuf) -> Self {
        Self::at(Some(dir))
    }

    fn at(dir: Option<PathBuf>) -> Self {
        Self { dir, stores: OnceLock::new(), turn: Mutex::new(()), generation: AtomicU64::new(0) }
    }

    fn stores(&self) -> Option<&Stores> {
        let open = || {
            let catalog = catalog();
            let (person, agent) = match &self.dir {
                Some(dir) => (FontStore::new(dir.clone(), Caller::User), FontStore::new(dir.clone(), Caller::Agent)),
                None => {
                    let env = FontEnv::from_process();
                    (FontStore::for_user(&env)?, FontStore::for_agent(&env)?)
                }
            };
            Some(Stores { person: person.with_catalog(catalog.clone()), agent: agent.with_catalog(catalog.clone()) })
        };
        self.stores.get_or_init(open).as_ref()
    }

    fn store(&self, caller: Caller) -> Result<&FontStore, String> {
        let stores = self.stores().ok_or(NO_STORE)?;
        Ok(match caller {
            Caller::User => &stores.person,
            Caller::Agent => &stores.agent,
        })
    }

    /// Whether there is a store folder to install into.
    pub fn available(&self) -> bool {
        self.stores().is_some()
    }

    /// Goes up with each install and removal by this process.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// Whether this app installed `style` of `family`. Reads the store's list.
    pub fn installed(&self, family: &str, style: Style) -> bool {
        let Ok(store) = self.store(Caller::User) else { return false };
        own_family(store, family).ok().flatten().is_some_and(|installed| !files_of(&installed, family, style).is_empty())
    }

    /// The checksums of the files that hold the installed `style` of the family, which change with each new build of it,
    /// also one that another process installs. Reads the store's list.
    pub fn checksums(&self, family: &str, style: Style) -> Vec<String> {
        let Ok(store) = self.store(Caller::User) else { return vec![] };
        let Ok(Some(mut installed)) = own_family(store, family) else { return vec![] };
        let names = files_of(&installed, family, style);
        installed.files.retain(|file| names.contains(&file.name));
        installed.files.into_iter().map(|file| file.sha256).collect()
    }

    /// Compares the installed style of the family with `build`. Reads the store's list and the installed file.
    pub fn compare(&self, build: &Build) -> Compared {
        self.compare_with(build, |path| std::fs::read(path).ok())
    }

    /// [`Self::compare`] with `read` for the files. Another process can replace the font between the read of the list and
    /// that of the file, so a file counts only with the checksum that the list gives, and otherwise both are read again. A
    /// file that still differs after [`READS`] was changed outside the store, and is no build.
    fn compare_with(&self, build: &Build, mut read: impl FnMut(&Path) -> Option<Vec<u8>>) -> Compared {
        let built = build.fingerprint();
        let mut compared = Compared::default();
        let Ok(store) = self.store(Caller::User) else { return compared };
        for _ in 0..READS {
            let Ok(Some(mut installed)) = own_family(store, &build.family) else { return Compared::default() };
            let names = files_of(&installed, &build.family, build.style);
            installed.files.retain(|file| names.contains(&file.name));
            let folder = store.dir().join(&installed.dir);
            let listed = |file: &InstalledFile| read(&folder.join(&file.name)).filter(|bytes| sha256_hex(bytes) == file.sha256);
            let fonts: Vec<Vec<u8>> = installed.files.iter().filter_map(listed).collect();
            let all_read = fonts.len() == installed.files.len();
            let same = built.is_some() && fonts.iter().any(|bytes| fingerprint(bytes) == built);
            compared = Compared { same, checksums: installed.files.into_iter().map(|file| file.sha256).collect() };
            if all_read {
                break;
            }
        }
        compared
    }

    /// The names of the styles that the installed `style` of the family gives: its own, and those of the named instances
    /// of a variable font. Reads the installed file.
    pub fn styles(&self, family: &str, style: Style) -> Vec<String> {
        use skrifa::MetadataProvider as _;
        let mut names = vec![style.label().to_owned()];
        for bytes in self.read(family, style) {
            let Ok(font) = skrifa::FontRef::new(&bytes) else { continue };
            let instances = font.named_instances();
            let labels = instances.iter().filter_map(|instance| font.localized_strings(instance.subfamily_name_id()).english_or_first());
            names.extend(labels.map(|label| label.to_string()));
        }
        names
    }

    /// The bytes of the files that hold the installed `style` of the family.
    fn read(&self, family: &str, style: Style) -> Vec<Vec<u8>> {
        let Ok(store) = self.store(Caller::User) else { return vec![] };
        let Ok(Some(installed)) = own_family(store, family) else { return vec![] };
        let folder = store.dir().join(&installed.dir);
        files_of(&installed, family, style).iter().filter_map(|name| std::fs::read(folder.join(name)).ok()).collect()
    }

    /// Keeps the other installs and removals of this process waiting until the guard is dropped.
    pub fn take_turn(&self) -> MutexGuard<'_, ()> {
        self.turn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Installs `build`, or replaces the installed build of the same family and style. `cancel` stops it until the store
    /// begins to write the build, also while another process keeps the store locked. It blocks, so windows call it on
    /// another thread.
    pub fn install(&self, caller: Caller, build: &Build, cancel: &Cancel) -> Result<Installed, String> {
        self.put(caller, build, cancel, Over::Anything).0
    }

    /// [`Self::install`] that writes only over what `over` says. → what it did, and the [`Self::generation`] right after
    /// it: a later install or removal by this process has another one.
    pub fn put(&self, caller: Caller, build: &Build, cancel: &Cancel, over: Over<'_>) -> (Result<Installed, String>, u64) {
        let _turn = self.take_turn();
        let installed = self.write(caller, build, cancel, over);
        (installed, self.generation())
    }

    /// Whether the family's copies for other programs are older than its installed files. Only a person's install
    /// writes those copies.
    pub fn copies_are_behind(&self, family: &str) -> bool {
        let pending = |store: &FontStore| source().is_ok_and(|source| !store.pending_files(&source, family.trim()).is_empty());
        self.store(Caller::User).is_ok_and(pending)
    }

    /// [`Self::put`] in its turn.
    fn write(&self, caller: Caller, build: &Build, cancel: &Cancel, over: Over<'_>) -> Result<Installed, String> {
        let store = self.store(caller)?;
        // An update makes no folder for a store that is gone.
        if matches!(over, Over::Installed(_)) && !store.dir().is_dir() {
            return Ok(Installed::Gone);
        }
        let Some(_lock) = lock(store.dir(), cancel).map_err(|error| format!("The font could not be installed.\n{error}"))? else {
            return Ok(Installed::Canceled);
        };
        // Another app can change the family after it was read, also only its other styles: then it is read again.
        for _ in 0..READS {
            if let Some(installed) = self.write_as_read(store, caller, build, cancel, over)? {
                return Ok(installed);
            }
        }
        Err("The font could not be installed. Another app is changing the installed fonts of this family.".to_owned())
    }

    /// Reads the installed family and writes it with `build`. → `None` as for [`Self::store_family`].
    fn write_as_read(&self, store: &FontStore, caller: Caller, build: &Build, cancel: &Cancel, over: Over<'_>) -> Result<Option<Installed>, String> {
        let before = own_family(store, &build.family)?;
        if matches!(over, Over::Installed(_)) && before.as_ref().is_none_or(|family| files_of(family, &build.family, build.style).is_empty()) {
            return Ok(Some(Installed::Gone));
        }
        if before.is_none() && name_is_taken(catalog(), store, &build.family) {
            return Err(format!("{NAME_IN_USE}\n{}", build.family));
        }
        let mut others = Vec::new();
        let mut installed = None;
        if let Some(family) = &before {
            let replaced = files_of(family, &build.family, build.style);
            for file in &family.files {
                let path = store.dir().join(&family.dir).join(&file.name);
                let replaces = replaced.contains(&file.name);
                // A file that is gone can't be kept.
                let bytes = match std::fs::read(&path) {
                    Ok(bytes) if sha256_hex(&bytes) == file.sha256 => bytes,
                    Ok(_) if replaces => continue,
                    Ok(_) => return Err(format!("{CHANGED_STYLE}\n{}", path.display())),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(format!("An installed style of this family could not be read.\n{}: {error}", path.display())),
                };
                if replaces {
                    installed = Some(bytes);
                } else {
                    others.push(bytes);
                }
            }
        }
        if let Over::Installed(last) = over
            && installed.as_deref().and_then(fingerprint).as_deref() != Some(last)
        {
            return Ok(Some(Installed::Gone));
        }
        let same = installed.filter(|bytes| without_times(bytes).is_some_and(|old| without_times(&build.bytes) == Some(old)));
        if cancel.is_cancelled() {
            return Ok(Some(Installed::Canceled));
        }
        if same.is_some() && (caller == Caller::Agent || store.pending_files(&source()?, &build.family).is_empty()) {
            return Ok(Some(Installed::Unchanged));
        }
        // The installed bytes again bring the copies for other programs up to date without a new build.
        let unchanged = same.is_some();
        let font = same.unwrap_or_else(|| build.bytes.clone());
        let files: Vec<&[u8]> = others.iter().map(Vec::as_slice).chain([font.as_slice()]).collect();
        let installed = self.store_family(store, before.as_ref(), &files, cancel, over)?;
        Ok(installed.map(|installed| if unchanged && installed == Installed::Changed { Installed::Unchanged } else { installed }))
    }

    /// Writes `files`, the whole family. With [`Over::Installed`] it writes them only over `before`, the family as it was
    /// read: the store compares the two while it is locked. → `None` when another app has installed other files of the
    /// family since, and nothing is written.
    fn store_family(
        &self,
        store: &FontStore,
        before: Option<&InstalledFamily>,
        files: &[&[u8]],
        cancel: &Cancel,
        over: Over<'_>,
    ) -> Result<Option<Installed>, String> {
        let result = match (over, before) {
            (Over::Installed(_), Some(before)) => store.replace_own_family(before, files, cancel),
            (Over::Installed(_), None) => return Ok(Some(Installed::Gone)),
            (Over::Anything, _) => store.install_own_family_with_cancel(APP, files, cancel),
        };
        let installed = match result {
            Err(OwnInstallError::Store(Error::Cancelled)) => return Ok(Some(Installed::Canceled)),
            Err(OwnInstallError::Refused(OwnFontError::Changed(_))) => return Ok(None),
            Err(OwnInstallError::Refused(OwnFontError::Gone(_))) => Ok(Some(Installed::Gone)),
            Ok(_) => Ok(Some(Installed::Changed)),
            Err(error) => Err(install_error(error)),
        };
        // Also for a font that is gone: another app can have removed it right after the store wrote it.
        self.generation.fetch_add(1, Ordering::AcqRel);
        installed
    }

    /// Removes the installed `style` of `family`; the family's other styles stay. It blocks.
    pub fn remove(&self, caller: Caller, family: &str, style: Style) -> Result<(), String> {
        self.remove_with_cancel(caller, family, style, &Cancel::new()).map(|_| ())
    }

    /// [`Self::remove`] that `cancel` stops until the store is asked to take the font out: a wait for another app that
    /// keeps the store locked is part of the removal then. → whether the font was removed.
    pub fn remove_with_cancel(&self, caller: Caller, family: &str, style: Style, cancel: &Cancel) -> Result<bool, String> {
        let store = self.store(caller)?;
        let _turn = self.take_turn();
        if !store.dir().is_dir() {
            return Err(NOT_INSTALLED.to_owned());
        }
        let Some(_lock) = lock(store.dir(), cancel).map_err(|error| format!("The font could not be removed.\n{error}"))? else {
            return Ok(false);
        };
        let files = own_family(store, family)?.map(|installed| files_of(&installed, family, style)).unwrap_or_default();
        if files.is_empty() {
            return Err(NOT_INSTALLED.to_owned());
        }
        let source = source()?;
        if !cancel.begin_commit() {
            return Ok(false);
        }
        let result = store.remove_files(&source, family.trim(), &files);
        self.generation.fetch_add(1, Ordering::AcqRel);
        result.map(|()| true).map_err(|error| match error {
            Error::NotInstalled(_) => NOT_INSTALLED.to_owned(),
            Error::NotAllowed => ONLY_THE_PERSON.to_owned(),
            error => format!("The font could not be removed.\n{error}"),
        })
    }
}

/// How often [`OwnFonts::compare`] reads the store until its list and its files agree, and [`OwnFonts::put`] until the
/// family it read is still the installed one.
const READS: usize = 3;

/// The file in the store folder that this app locks while it installs or removes a font of its own.
const LOCK: &str = ".vectorcraft.lock";

/// How long [`lock`] waits, and how often it looks.
const LOCK_WAIT: Duration = Duration::from_secs(3);
const LOCK_POLL: Duration = Duration::from_millis(20);

/// Waits for another process of this app that installs or removes a font: an install reads the family's other styles and
/// writes them back, and must not leave out one that was installed between. The lock lasts until the file is dropped. A
/// file system without locks gets none. A process that keeps the lock longer than [`LOCK_WAIT`] is an error, so that
/// quitting, which waits for an install, always ends. → `None` when `cancel` stopped the wait.
fn lock(dir: &Path, cancel: &Cancel) -> std::io::Result<Option<File>> {
    std::fs::create_dir_all(dir)?;
    let file = File::options().create(true).truncate(false).read(true).write(true).open(dir.join(LOCK))?;
    let start = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(TryLockError::Error(error)) if error.kind() == std::io::ErrorKind::Unsupported => return Ok(Some(file)),
            Err(TryLockError::Error(error)) => return Err(error),
            Err(TryLockError::WouldBlock) if cancel.is_cancelled() => return Ok(None),
            Err(TryLockError::WouldBlock) if start.elapsed() < LOCK_WAIT => std::thread::sleep(LOCK_POLL),
            Err(TryLockError::WouldBlock) => return Err(std::io::Error::other("another VectorCraft is changing the installed fonts")),
        }
    }
}

fn catalog() -> &'static Arc<Catalog> {
    vectorcraft_text::FontDb::global().catalog()
}

fn source() -> Result<String, String> {
    own_source(APP).map_err(|error| error.to_string())
}

fn own_family(store: &FontStore, family: &str) -> Result<Option<InstalledFamily>, String> {
    Ok(store.installed_family(&source()?, family.trim()))
}

/// The files of `installed` that hold `style`, by their names in the family's folder.
fn files_of(installed: &InstalledFamily, family: &str, style: Style) -> Vec<String> {
    let name = postscript_name(family.trim(), style);
    let holds = |postscript: &Vec<String>| postscript.iter().any(|p| p.eq_ignore_ascii_case(&name));
    installed.files.iter().filter(|file| holds(&file.postscript)).map(|file| file.name.clone()).collect()
}

/// Whether a font from outside the store has the name `family`: one installed in the system, one in a folder the app
/// reads, or one bundled with the app. The store itself refuses the names of its other sources. A font that only an
/// open document carries takes no name.
fn name_is_taken(catalog: &Catalog, store: &FontStore, family: &str) -> bool {
    let same = |name: &str| name.trim().eq_ignore_ascii_case(family);
    catalog.faces_with_versions().iter().any(|face| {
        (same(&face.family) || face.legacy_family.as_deref().is_some_and(same))
            && !matches!(face.source, Source::Document | Source::Store)
            && !face.path.as_deref().is_some_and(|path| path.starts_with(store.dir()))
    })
}

/// Whether the font lists may lack the installed `build`: another process can install it, or put it back, after the last
/// font scan. Reads the metadata of the font files.
pub fn lists_are_behind(build: &Build) -> bool {
    let db = vectorcraft_text::FontDb::global();
    !db.has_family(&build.family) || db.installed_fonts_changed()
}

fn install_error(error: OwnInstallError) -> String {
    match error {
        OwnInstallError::Refused(OwnFontError::NameInUse { family, .. }) => format!("{NAME_IN_USE}\n{family}"),
        OwnInstallError::Copies(error) => {
            format!("The font is installed, but its copy for other programs could not be updated.\n{error}")
        }
        error => format!("The font could not be installed.\n{error}"),
    }
}

/// `font` with the checksums and the created and modified times of its `head` table cleared: two builds of one drawing
/// differ only in those. `None` when the font has no complete `head` table.
fn without_times(font: &[u8]) -> Option<Vec<u8>> {
    let mut font = font.to_vec();
    let count = usize::from(u16::from_be_bytes(font.get(4..6)?.try_into().ok()?));
    let row = (0..count).map(|index| 12 + 16 * index).find(|&at| font.get(at..at + 4) == Some(b"head".as_slice()))?;
    let head = u32::from_be_bytes(font.get(row + 8..row + 12)?.try_into().ok()?) as usize;
    for (at, length) in [(row + 4, 4), (head.checked_add(8)?, 4), (head.checked_add(20)?, 16)] {
        font.get_mut(at..at.checked_add(length)?)?.fill(0);
    }
    Some(font)
}

/// The commands that install and remove the font of a drawing.
pub(crate) fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "document.installFont",
            "Install Font",
            [],
            None,
            "{family?, sequence?, baseline?, pairs?, autoSpace?, margin?, features?} builds the font as document.exportFont does and installs it in the font store the Craft apps share, so it is in the font lists at once. Omitted settings use saved values. The family is required unless saved. The font is a TTF, or an OTF when trueTypeBearings is false in the features. Installing again replaces the installed font of the same family and style and keeps the family's other styles; another family name or style installs another font. A font that cannot be built changes nothing, and the font installed before stays. A family name that another installed font has is refused. Type set in the font is laid out again without an undo step. In a command.batch it installs the drawing as the earlier steps left it, and the font stays installed when a later step fails. Refused under automation roots (the store is outside them) and in scripts. Needs no download setting → {family, style, format, glyphs, changed: bool (false: the installed font already matches), families?, faces? (as text.rescanFonts reports, when the fonts were scanned again), warning? (the scan's, or that a font the person made available to other programs has an earlier copy there, which only the person's own Update replaces), warningDetails? (when the scan gives both warnings)}",
            has_doc,
            install_command
        ),
        cmd!(
            query "document.removeInstalledFont",
            "Remove Installed Font",
            [],
            None,
            "{family?, style?: regular|italic|bold|boldItalic} removes a font that document.installFont or Create Font installed from the font store the Craft apps share; the family's other styles stay. An omitted family is the saved one, and an omitted style is the saved one for the saved family and regular for another family. Type set in the font is laid out again without an undo step. Refused under automation roots (the store is outside them), in scripts, and for a font the person made available to other programs → {family, style, installed: false, families, faces, warning?, warningDetails?}",
            always,
            remove_command
        ),
    ]
}

/// Refuses `command` for a caller confined to automation roots, which the font store is outside of.
fn not_confined(command: &str) -> crate::Result<()> {
    if crate::file_access::current().is_some() {
        return Err(EngineError::Other(format!(
            "automation path rejected: {command} writes into the font store the Craft apps share, outside the automation roots"
        )));
    }
    Ok(())
}

fn own_fonts(session: &Session, command: &str) -> crate::Result<Arc<OwnFonts>> {
    session.own_fonts.clone().filter(|fonts| fonts.available()).ok_or_else(|| bad(command, NO_STORE))
}

/// Refuses options that `document.installFont` does not have.
fn check_option_names(p: &Value) -> crate::Result<()> {
    const ALLOWED: [&str; 7] = ["family", "sequence", "baseline", "pairs", "autoSpace", "margin", "features"];
    let params = p.as_object().ok_or_else(|| bad(INSTALL, "Specify font settings."))?;
    match params.keys().find(|key| !ALLOWED.contains(&key.as_str())) {
        Some(key) => Err(bad(INSTALL, format!("Unknown font install option {key}."))),
        None => Ok(()),
    }
}

/// Checks the `document.installFont` params that do not depend on the document.
pub(crate) fn check_explicit_options(p: &Value) -> crate::Result<()> {
    check_option_names(p)?;
    crate::font_export::check_font_option_syntax(&parse_font_options(p, None, INSTALL, false, false)?, INSTALL)
}

/// The active drawing `st` that a command installs or removes the font of. Not what a dialog previews or a discarded
/// batch changed: that may still be canceled, and the store has no undo. A batch that is kept also holds an interaction
/// open, and its earlier steps count.
fn kept_drawing<'a>(session: &Session, st: &'a crate::DocState) -> &'a vectorcraft_doc::Document {
    if session.batch_stash.is_some() && !session.previewing { &st.doc } else { st.history_document() }
}

fn install_command(session: &mut Session, p: &Value) -> crate::Result<Value> {
    check_option_names(p)?;
    not_confined(INSTALL)?;
    let fonts = own_fonts(session, INSTALL)?;
    let doc = kept_drawing(session, session.doc()?);
    let FontOptions { family, sequence, pairs, baseline, auto_space, margin, features, .. } =
        parse_font_options(p, doc.unknown.get(KEY), INSTALL, false, false)?;
    let family = family.filter(|name| !name.trim().is_empty()).ok_or_else(|| bad(INSTALL, "Specify a font family."))?;
    let (style, bearings) = (features.style, features.true_type_bearings);
    let (build, glyphs) = (|| {
        let mut letters = collect_with_metrics(doc, sequence, baseline, auto_space, margin, &features, format_of(bearings))?;
        features.apply(&mut letters)?;
        let glyphs = letters.len() + letters.named_glyphs.len();
        Ok((Build::new(&letters, family, pairs, style, bearings)?, glyphs))
    })()
    .map_err(|error: String| bad(INSTALL, error))?;
    let before = fonts.generation();
    let installed = fonts.install(Caller::Agent, &build, &Cancel::new());
    let mut report = json!({
        "family": build.family, "style": style, "format": build.format, "glyphs": glyphs, "changed": installed == Ok(Installed::Changed),
    });
    // A failed update can still have changed the store, for one when only the copies for other programs failed.
    let mut reflow = vec![];
    if fonts.generation() != before || (installed.is_ok() && lists_are_behind(&build)) {
        reflow = take_up_fonts(session, &mut report);
    }
    if fonts.copies_are_behind(&build.family) {
        let scan = report["warning"].as_str().map(|warning| format!("\n{warning}")).unwrap_or_default();
        report["warning"] = json!(format!("{COPIES_BEHIND}{scan}"));
        if let Some(details) = report.get_mut("warningDetails").and_then(Value::as_array_mut) {
            details.insert(0, json!(COPIES_BEHIND));
        }
    }
    install_reply(session, installed, report, &reflow)
}

/// The reply of an installation: `report`, or the error of a failed one. An error can't tell of the type that was laid
/// out again meanwhile, so its warnings `reflow` wait in the session.
fn install_reply(session: &mut Session, installed: Result<Installed, String>, report: Value, reflow: &[&'static str]) -> crate::Result<Value> {
    installed.map(|_| report).map_err(|error| {
        session.keep_reflow_warnings(reflow);
        bad(INSTALL, error)
    })
}

fn remove_command(session: &mut Session, p: &Value) -> crate::Result<Value> {
    not_confined(REMOVE)?;
    let fonts = own_fonts(session, REMOVE)?;
    let drawing = session.active().map(|st| kept_drawing(session, st)).filter(|doc| doc.unknown.contains_key(KEY));
    let family = crate::cmd::text_param(p, "family", REMOVE)?.map(|name| name.trim().to_owned());
    let style = match p.get("style").filter(|style| !style.is_null()) {
        Some(style) => {
            Some(serde_json::from_value(style.clone()).map_err(|_| bad(REMOVE, "Use regular, italic, bold or boldItalic for the style."))?)
        }
        None => None,
    };
    let saved = match drawing.map(|doc| (doc, crate::font_export::saved_family_style(doc))) {
        None => None,
        Some((_, Ok(saved))) => Some(saved),
        Some((doc, Err(error))) => {
            // The saved style applies only to the saved family.
            let same = |name: &String| crate::font_export::saved_family(doc).is_some_and(|saved| saved.eq_ignore_ascii_case(name));
            if family.is_none() || (style.is_none() && family.as_ref().is_some_and(same)) {
                return Err(bad(REMOVE, error));
            }
            None
        }
    };
    let (family, style) = match (family, saved) {
        (None, None) => return Err(bad(REMOVE, "Specify a font family.")),
        (None, Some((name, saved_style))) => (name, style.unwrap_or(saved_style)),
        (Some(name), Some((saved_name, saved_style))) if name.eq_ignore_ascii_case(&saved_name) => (name, style.unwrap_or(saved_style)),
        (Some(name), _) => (name, style.unwrap_or_default()),
    };
    validate_family(&family).map_err(|error| bad(REMOVE, error))?;
    fonts.remove(Caller::Agent, &family, style).map_err(|error| bad(REMOVE, error))?;
    let mut report = json!({ "family": family, "style": style, "installed": false });
    take_up_fonts(session, &mut report);
    Ok(report)
}

/// Scans the fonts again, as Refresh Font List does: the lists take up the change, and type set in the font is laid out
/// again without an undo step. → the warnings about that type, which `report` holds too.
fn take_up_fonts(session: &mut Session, report: &mut Value) -> Vec<&'static str> {
    let (mut scan, warnings) = crate::cmd::fonts::scan_again(session);
    crate::cmd::fonts::include_reflow_warnings(&mut scan, &warnings);
    crate::cmd::fontfiles::include_rescan_result(report, &scan);
    warnings
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use craft_geom::{Rect, Shape as _};

    use super::*;
    use crate::font_export::Features;

    /// Type can be set in the named instances of an installed variable font, so they are styles it gives too.
    #[test]
    fn a_variable_font_gives_its_named_instances() {
        let rect = |width: f64| (Rect::new(20., 0., width, 650.).to_path(0.1), 600);
        let mut letters = Letters::from([('A', rect(180.)), ('B', rect(340.))]);
        let features = Features { weight_masters: "A=B".into(), weight_instances: BTreeMap::from([(900, "Black".into())]), ..Default::default() };
        features.apply(&mut letters).unwrap();
        let dir = vectorcraft_testkit::TempDir::new("font-install-styles");
        let fonts = OwnFonts::in_dir(dir.to_path_buf());
        let build = Build::new(&letters, "Instance Proof", "", Style::Regular, None).unwrap();
        assert_eq!(fonts.install(Caller::User, &build, &Cancel::new()), Ok(Installed::Changed));
        assert!(fonts.styles("Instance Proof", Style::Regular).contains(&"Black".to_owned()));
        assert_eq!(fonts.styles("Instance Proof", Style::Bold), ["Bold"], "a style that is not installed");
    }

    /// The warnings about type that a failed installation laid out again wait in the session, each for where the window
    /// looks for it. The report of a successful one holds them.
    #[test]
    fn a_failed_installation_keeps_the_warnings_about_reflowed_type() {
        use crate::{FONT_REFLOW_SELECTION_WARNING, KEPT_SHAPES};

        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let reflow = [FONT_REFLOW_SELECTION_WARNING, KEPT_SHAPES];
        let report = json!({"warningDetails": reflow});
        for (installed, waiting) in [(Ok(Installed::Changed), [None, None]), (Err("no room".to_owned()), reflow.map(Some))] {
            let reply = install_reply(&mut s, installed.clone(), report.clone(), &reflow);
            assert_eq!(reply.ok(), installed.is_ok().then(|| report.clone()), "{installed:?}");
            assert_eq!([s.poll_fonts_with_warning().1, s.take_type_wrap_warning()], waiting, "{installed:?}");
        }
    }

    /// A build of the letter A, `width` wide.
    fn proof(style: Style, width: f64) -> Build {
        let mut letters = Letters::from([('A', (Rect::new(20., 0., width, 650.).to_path(0.1), 600))]);
        // The font names its style, which the store tells the faces of a family apart by.
        Features { style, ..Default::default() }.apply(&mut letters).unwrap();
        Build::new(&letters, "Store Proof", "", style, None).unwrap()
    }

    /// Each write comes with the generation it left, so its caller can tell a later write from its own.
    #[test]
    fn a_write_gives_its_own_generation() {
        let dir = vectorcraft_testkit::TempDir::new("font-install-generation");
        let fonts = OwnFonts::in_dir(dir.to_path_buf());
        let start = fonts.generation();
        let put = |build: &Build, cancel: &Cancel, over: Over<'_>| fonts.put(Caller::User, build, cancel, over);
        let (go_on, canceled) = (Cancel::new(), canceled());
        let regular = proof(Style::Regular, 180.);
        assert_eq!(put(&regular, &go_on, Over::Anything), (Ok(Installed::Changed), start + 1));
        assert_eq!(put(&proof(Style::Bold, 340.), &go_on, Over::Anything), (Ok(Installed::Changed), start + 2));
        assert_eq!(put(&regular, &go_on, Over::Anything), (Ok(Installed::Unchanged), start + 2));
        assert_eq!(put(&proof(Style::Regular, 200.), &canceled, Over::Anything), (Ok(Installed::Canceled), start + 2));
        assert_eq!(put(&regular, &go_on, Over::Installed("another build")), (Ok(Installed::Gone), start + 2));
        let newer = proof(Style::Regular, 200.);
        assert_eq!(put(&newer, &go_on, Over::Installed(&regular.fingerprint().unwrap())), (Ok(Installed::Changed), start + 3));
        assert!(fonts.installed("Store Proof", Style::Bold), "an update keeps the other styles");
    }

    fn canceled() -> Cancel {
        let cancel = Cancel::new();
        cancel.cancel();
        cancel
    }

    /// The family as an update reads it, before another app changes it.
    fn read(fonts: &OwnFonts) -> InstalledFamily {
        own_family(fonts.store(Caller::User).unwrap(), "Store Proof").unwrap().unwrap()
    }

    /// Another app changes the family after an update read it: the store sees that, and the update writes nothing.
    #[test]
    fn an_update_writes_only_over_the_family_it_read() {
        let dir = vectorcraft_testkit::TempDir::new("font-install-over");
        let (fonts, elsewhere) = (OwnFonts::in_dir(dir.to_path_buf()), OwnFonts::in_dir(dir.to_path_buf()));
        let (regular, newer) = (proof(Style::Regular, 180.), proof(Style::Regular, 200.));
        assert_eq!(fonts.install(Caller::User, &regular, &Cancel::new()), Ok(Installed::Changed));
        let store = fonts.store(Caller::User).unwrap();
        let write = |before: &InstalledFamily, over: Over<'_>| fonts.store_family(store, Some(before), &[&newer.bytes], &Cancel::new(), over);

        let before = read(&fonts);
        let start = fonts.generation();
        assert_eq!(elsewhere.install(Caller::User, &proof(Style::Regular, 340.), &Cancel::new()), Ok(Installed::Changed));
        let other = fonts.checksums("Store Proof", Style::Regular);
        assert_eq!(write(&before, Over::Installed("")), Ok(None));
        assert_eq!((fonts.checksums("Store Proof", Style::Regular), fonts.generation()), (other, start), "the other build stays");

        let before = read(&fonts);
        elsewhere.remove(Caller::User, "Store Proof", Style::Regular).unwrap();
        assert_eq!(write(&before, Over::Installed("")), Ok(Some(Installed::Gone)));
        assert!(!fonts.installed("Store Proof", Style::Regular), "a removed font stays removed");
        assert_eq!(write(&before, Over::Anything), Ok(Some(Installed::Changed)), "an install that was asked for");
        assert!(fonts.installed("Store Proof", Style::Regular));
    }

    /// An update does not make the folder of a store that was deleted.
    #[test]
    fn an_update_of_a_deleted_store_makes_no_folder() {
        let dir = vectorcraft_testkit::TempDir::new("font-install-deleted");
        let store = dir.join("store");
        let fonts = OwnFonts::in_dir(store.clone());
        assert_eq!(fonts.put(Caller::User, &proof(Style::Regular, 180.), &Cancel::new(), Over::Installed("")).0, Ok(Installed::Gone));
        assert!(!store.exists());
    }

    /// A cancel that comes after the family was read, as while another app keeps the store locked, still stops the write.
    #[test]
    fn a_cancel_after_the_read_stops_the_write() {
        let dir = vectorcraft_testkit::TempDir::new("font-install-cancel");
        let fonts = OwnFonts::in_dir(dir.to_path_buf());
        assert_eq!(fonts.install(Caller::User, &proof(Style::Regular, 180.), &Cancel::new()), Ok(Installed::Changed));
        let installed = (fonts.checksums("Store Proof", Style::Regular), fonts.generation());
        let (before, newer) = (read(&fonts), proof(Style::Regular, 200.));
        for over in [Over::Anything, Over::Installed("")] {
            let written = fonts.store_family(fonts.store(Caller::User).unwrap(), Some(&before), &[&newer.bytes], &canceled(), over);
            assert_eq!(written, Ok(Some(Installed::Canceled)));
            assert_eq!((fonts.checksums("Store Proof", Style::Regular), fonts.generation()), installed);
        }
    }

    /// Cancel also ends the wait for another VectorCraft that installs or removes a font.
    #[test]
    fn a_cancel_ends_the_wait_for_another_process() {
        let dir = vectorcraft_testkit::TempDir::new("font-install-wait");
        let fonts = OwnFonts::in_dir(dir.to_path_buf());
        let held = lock(&dir, &Cancel::new()).unwrap().unwrap();
        assert_eq!(fonts.install(Caller::User, &proof(Style::Regular, 180.), &canceled()), Ok(Installed::Canceled));
        drop(held);
        assert!(!fonts.installed("Store Proof", Style::Regular));
    }

    /// Another app replaces the installed font and puts it back while a comparison reads the store: the checksums of one
    /// build do not go with the bytes of the other.
    #[test]
    fn a_font_replaced_during_a_comparison_is_read_again() {
        let dir = vectorcraft_testkit::TempDir::new("font-install-compare");
        let fonts = OwnFonts::in_dir(dir.to_path_buf());
        let (installed, other) = (proof(Style::Regular, 180.), proof(Style::Regular, 340.));
        assert_eq!(fonts.install(Caller::User, &installed, &Cancel::new()), Ok(Installed::Changed));
        let checksums = fonts.checksums("Store Proof", Style::Regular);
        assert_eq!(checksums.len(), 1);
        // The first read finds the other build, and the later ones the installed font.
        let during = |build: &Build| {
            let mut replaced = Some(other.bytes.clone());
            fonts.compare_with(build, |path| replaced.take().or_else(|| std::fs::read(path).ok()))
        };
        assert_eq!(during(&other), Compared { same: false, checksums: checksums.clone() });
        assert_eq!(during(&installed), Compared { same: true, checksums: checksums.clone() });
        // A file that was changed outside the store is not read forever.
        let changed = fonts.compare_with(&other, |_| Some(other.bytes.clone()));
        assert_eq!(changed, Compared { same: false, checksums });
        assert_eq!(fonts.compare(&proof(Style::Bold, 340.)), Compared::default(), "a style that is not installed");
    }
}
