//! Downloads of fonts into the font store the Craft apps share (craft-libs `craft-font-store`), one download at a time
//! on a thread of its own. A font is looked up in the store's font list, without a request, by its exact family and
//! style or by a PostScript name, including one split into family and style ([`find`]). The list is the one the Fonts
//! panel shows: the built-in one or a newer signed one, with the sources the person added.
//!
//! The store requests nothing until the person using a Craft app allowed downloads. [`Runtime::start`] allows them for
//! the person's own click ([`Caller::User`]) while no choice was made yet; once the person turned them off, only
//! [`Runtime::turn_on`] turns them on again. An agent, a script or a plug-in ([`Caller::Agent`]) downloads once they
//! are on, and never turns them on.

use std::collections::{HashMap, HashSet, hash_map::Entry};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

pub(crate) use craft::font_store::Caller;
use craft::font_store::{Cancel, Error, Face, Family, FontFile, FontStore, Index, Network, Trust, parse_style};

/// Why a download did not start: the font list now gives the font another file than the one that was asked for.
pub(crate) const OFFER_CHANGED: &str = "The font list changed. Check where the font comes from now, then download it again";
/// Why an agent can't turn downloads on.
pub(crate) const ONLY_THE_PERSON: &str =
    "Only you can turn on font downloads: click the button yourself. Agents can download fonts once they are on.";
/// Why nothing downloads after the person turned downloads off.
pub(crate) const TURNED_OFF: &str = "Font downloads are turned off";
/// Why nothing downloads when the choice to download was removed after the person last saw it.
pub(crate) const NOT_ON_NOW: &str = "Font downloads are no longer on. Press Download again to turn them on and download";
const NO_STORE: &str = "Fonts can't be downloaded here: there is no font store folder for this user";
pub(crate) const BUSY: &str = "Another font download is still running";
const NOT_READ: &str = "The list of fonts to download isn't read yet";
const NOTHING_ASKED: &str = "Name the fonts to download";
const ENDED: &str = "the download ended unexpectedly";

/// Set by [`use_font_store`].
static USE_FONT_STORE: AtomicBool = AtomicBool::new(false);

/// Have the apps this process opens download fonts into the Craft apps' shared font store (the desktop app calls it at
/// startup). Without it, no download is offered.
pub fn use_font_store() {
    USE_FONT_STORE.store(true, Ordering::Relaxed);
}

/// Whether [`use_font_store`] was called.
pub(crate) fn uses_font_store() -> bool {
    USE_FONT_STORE.load(Ordering::Relaxed)
}

/// Whether the store may download.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Access {
    /// The person allowed downloads.
    On,
    /// The person has not chosen yet: nothing downloads until they do.
    NotChosen,
    /// The person turned downloads off, or the setting can't be read.
    Off,
}

/// Where fonts are downloaded to: the font store, or a stand-in in tests.
pub(crate) trait Store: Send + Sync {
    /// Whether downloads are allowed, read from the setting on each call.
    fn access(&self) -> Access;
    /// Allows downloads, for every Craft app. Fails for an agent.
    fn turn_on(&self, caller: Caller) -> Result<(), Error>;
    /// The fonts that can be downloaded, with no request, or why there are none, in English.
    fn index(&self) -> Result<Index, String>;
    /// Downloads, checks and installs the file of `face`, calling `progress` with the bytes done. A file that is
    /// installed already is not requested.
    fn install(&self, caller: Caller, index: &Index, face: Face<'_>, cancel: &Cancel, progress: &mut dyn FnMut(u64)) -> Result<(), Error>;
}

/// The Craft apps' shared font store.
struct SharedStore {
    person: FontStore,
    agent: FontStore,
    /// The person's store with downloads on while no choice was made: off there means that the person chose so.
    chosen: FontStore,
}

impl SharedStore {
    /// `None` without a per-user font folder.
    fn open() -> Option<Self> {
        let env = craft::font_catalog::FontEnv::from_process();
        let catalog = vectorcraft_text::FontDb::global().catalog();
        Some(SharedStore {
            person: FontStore::for_user(&env)?.with_catalog(catalog.clone()),
            agent: FontStore::for_agent(&env)?.with_catalog(catalog.clone()),
            chosen: FontStore::for_user(&env)?.with_default_network(Network::On),
        })
    }

    fn of(&self, caller: Caller) -> &FontStore {
        match caller {
            Caller::User => &self.person,
            Caller::Agent => &self.agent,
        }
    }
}

impl Store for SharedStore {
    fn access(&self) -> Access {
        match (self.person.network(), self.chosen.network()) {
            (Network::On, _) => Access::On,
            (Network::Off, Network::On) => Access::NotChosen,
            (Network::Off, Network::Off) => Access::Off,
        }
    }

    fn turn_on(&self, caller: Caller) -> Result<(), Error> {
        self.of(caller).enable_network()
    }

    fn index(&self) -> Result<Index, String> {
        // A source that can't be read is one of the index's problems, and the other sources are still there.
        let index = self.person.current_indexes(&Trust::compiled());
        match index.problems().first() {
            Some(problem) if index.families().is_empty() => Err(problem.error.clone()),
            _ => Ok(index),
        }
    }

    fn install(&self, caller: Caller, index: &Index, face: Face<'_>, cancel: &Cancel, progress: &mut dyn FnMut(u64)) -> Result<(), Error> {
        self.of(caller).install_face(index, face, cancel, &mut |p| progress(p.done)).map(|_| ())
    }
}

/// A font as a document names it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Font {
    pub family: String,
    pub style: String,
}

/// A file of the font list ([`file_key`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct FileKey {
    /// The source's ID.
    source: String,
    family: String,
    sha256: String,
}

/// What the font list says about a font that can be downloaded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Offer {
    /// Identifies the file by source, family, and SHA-256 digest.
    pub file: FileKey,
    /// The source's name.
    pub source: String,
    /// The person added the source: nobody reviewed its fonts, and it chose its name itself.
    pub added: bool,
    /// The license's SPDX identifier, or the list's own one when it has none.
    pub license: String,
    /// The file's size in bytes.
    pub size: u64,
}

/// The font index with a lookup table for normalized PostScript names.
pub(crate) struct FontList {
    index: Index,
    /// The first family and file positions for each name, or `None` if different families share it. A source the person
    /// added only gives names that no built-in source has.
    postscript: HashMap<String, Option<(usize, usize)>>,
}

impl FontList {
    fn new(index: Index) -> Self {
        let mut postscript = Self::names(&index, false);
        for (name, hit) in Self::names(&index, true) {
            postscript.entry(name).or_insert(hit);
        }
        Self { index, postscript }
    }

    /// The PostScript names in the sources the person `added`, or else in the built-in ones.
    fn names(index: &Index, added: bool) -> HashMap<String, Option<(usize, usize)>> {
        let mut postscript = HashMap::new();
        let families = index.families();
        for (family_pos, family) in families.iter().enumerate().filter(|(_, family)| is_added(index, family) == added) {
            for (file_pos, file) in family.files.iter().enumerate() {
                for name in &file.postscript {
                    let hit = postscript.entry(plain(name)).or_insert(Some((family_pos, file_pos)));
                    if let Some((first, _)) = *hit
                        && first != family_pos
                        && families.get(first).is_some_and(|other| !other.family.eq_ignore_ascii_case(&family.family))
                    {
                        *hit = None;
                    }
                }
            }
        }
        postscript
    }

    /// Looks up a normalized PostScript name shared by at most one family name.
    fn by_postscript(&self, name: &str) -> Option<Face<'_>> {
        let (family_pos, file_pos) = self.postscript.get(name).copied().flatten()?;
        let family = self.index.families().get(family_pos)?;
        let file = family.files.get(file_pos)?;
        Some(Face { family, file })
    }
}

/// Is `family` from a source the person added?
fn is_added(index: &Index, family: &Family) -> bool {
    index.source_of(family).is_some_and(|source| source.user_url.is_some())
}

/// Letters and digits only, in lowercase.
fn plain(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The style name of a weight as fonts write it, plain.
fn weight_name(weight: u16) -> Option<&'static str> {
    Some(match weight {
        100 => "thin",
        200 => "extralight",
        300 => "light",
        400 => "regular",
        500 => "medium",
        600 => "semibold",
        700 => "bold",
        800 => "extrabold",
        900 => "black",
        _ => return None,
    })
}

/// The plain style that a PostScript name gives a file of the plain `family`, from the name's parts before and after the
/// hyphen. A slant or weight after the family belongs to the style: `AlbertSansItalic-Regular` is Italic,
/// `AlbertSansItalic-Bold` is Bold Italic and `FiraSansLight-Italic` is Light Italic. A family's name can also hold the
/// hyphen: `PTSans-NarrowBold` is PT Sans Narrow Bold.
fn suffix_style(family: &str, prefix: &str, suffix: &str) -> String {
    let (prefix, suffix) = (plain(prefix), plain(suffix));
    if let Some(style) = family.strip_prefix(&prefix).and_then(|rest| suffix.strip_prefix(rest)) {
        return style.to_string();
    }
    let qualifier = prefix.strip_prefix(family).unwrap_or_default();
    // `RobotoSerifNormalItalic-Bold` is Bold Italic.
    let qualifier = ["normal", "regular", "roman"].iter().find_map(|upright| qualifier.strip_prefix(upright)).unwrap_or(qualifier);
    let Some((weight, italic)) = parse_style(qualifier) else { return suffix };
    let names_weight = weight_name(weight).is_some_and(|name| name != "regular");
    if !(italic || names_weight) || suffix.is_empty() || suffix.contains(qualifier) {
        suffix
    } else if suffix == "regular" {
        qualifier.to_string()
    } else if italic {
        format!("{suffix}{qualifier}")
    } else {
        format!("{qualifier}{suffix}")
    }
}

/// Matches a PostScript style suffix or a named instance. For static files of normal width without a PostScript
/// style suffix, matches the conventional style name for the file's weight and italic flag. A file whose PostScript
/// name is the family's name can have any width, as `PTSans-Narrow` does.
fn names_style(family: &Family, file: &FontFile, style: &str) -> bool {
    let wanted = if style.trim().is_empty() { "regular".to_string() } else { plain(style) };
    if wanted.is_empty() {
        return false;
    }
    let mut has_style_suffix = false;
    // A PostScript name that is the whole family name (`Fjord-One` of Fjord One) has no style suffix.
    let family = plain(&family.family);
    let named_as_family = file.postscript.iter().any(|name| plain(name) == family);
    let styled = file.postscript.iter().filter(|name| plain(name) != family);
    for name in styled {
        // Prefer a separator after the entire family, including any internal hyphens.
        // If the name uses a different PostScript family, keep accepting its style suffix.
        let split = name
            .match_indices('-')
            .find(|(i, _)| plain(&name[..*i]) == family)
            .map(|(i, _)| (&name[..i], &name[i + 1..]))
            .or_else(|| name.split_once('-'));
        let Some((prefix, suffix)) = split else { continue };
        let suffix = suffix_style(&family, prefix, suffix);
        if suffix == wanted {
            return true;
        }
        has_style_suffix |= !suffix.is_empty();
    }
    if file.instances.iter().any(|instance| plain(&instance.name) == wanted) {
        return true;
    }
    if has_style_suffix || file.is_variable() || !(named_as_family || file.has_normal_width()) {
        return false;
    }
    let Some((weight, italic)) = parse_style(style) else { return false };
    let name = match (weight_name(weight), italic) {
        (Some(name), false) => name.to_string(),
        (Some("regular"), true) => "italic".to_string(),
        (Some(name), true) => format!("{name}italic"),
        (None, _) => return false,
    };
    name == wanted && file.weight == weight && file.is_italic() == italic
}

/// Finds `font` in the built-in sources, and in those the person added only when no built-in one has it.
fn find<'a>(list: &'a FontList, font: &Font) -> Option<Face<'a>> {
    [false, true].into_iter().find_map(|added| find_in(list, font, added))
}

/// Finds the exact family and style in the sources the person `added` or else in the built-in ones, preferring a static
/// file over a variable file in that family. Of sources that have the family under the same name, the first in the
/// list's order with the style gives it.
/// Then tries the family and style joined as in `FontDb::canonical_alias`. If the family was
/// found, the joined name must belong to that same family. Only unknown families can use the
/// family alone as a PostScript name.
fn find_in<'a>(list: &'a FontList, font: &Font, added: bool) -> Option<Face<'a>> {
    let mut family_found = false;
    for family in list.index.families_named(&font.family) {
        let here = is_added(&list.index, family) == added;
        // A family of a built-in source is known to the added ones.
        family_found |= here || added;
        if !here {
            continue;
        }
        let mut named = family.files.iter().filter(|file| names_style(family, file, &font.style));
        let first = named.next();
        if let Some(file) = first.filter(|file| !file.is_variable()).or_else(|| named.find(|file| !file.is_variable())).or(first) {
            return Some(Face { family, file });
        }
    }
    let family = plain(&font.family);
    let style = plain(&font.style);
    let by_postscript = |name: &str| list.by_postscript(name).filter(|face| is_added(&list.index, face.family) == added);
    if !style.is_empty()
        && let Some(face) = by_postscript(&format!("{family}{style}"))
        && (!family_found || face.family.family.eq_ignore_ascii_case(&font.family))
    {
        return Some(face);
    }
    if family_found {
        return None;
    }
    // A PostScript name that is also its family's name, written another way, gives only the style asked for.
    by_postscript(&family).filter(|face| plain(&face.family.family) != family || names_style(face.family, face.file, &font.style))
}

/// What the font list offers for `font`.
pub(crate) fn offer(list: &FontList, font: &Font) -> Option<Offer> {
    let Face { family, file } = find(list, font)?;
    let license = match (&family.license_spdx, family.license.as_str()) {
        (Some(spdx), _) => spdx.clone(),
        (None, "OFL") => "OFL-1.1".to_string(),
        (None, "APACHE2") => "Apache-2.0".to_string(),
        (None, other) => other.to_string(),
    };
    let source = list.index.source_of(family).map_or_else(|| family.source.clone(), |source| source.name.clone());
    Some(Offer { file: file_key(Face { family, file }), source, added: is_added(&list.index, family), license, size: file.size })
}

/// Why a font did not download, in English.
fn failure(error: &Error) -> String {
    match error {
        Error::NetworkOff => TURNED_OFF.to_string(),
        Error::NotAllowed => ONLY_THE_PERSON.to_string(),
        Error::Download { .. } => "the download failed: check your internet connection".to_string(),
        Error::Verify { .. } => "the downloaded file isn't the font the list describes, so it was not installed".to_string(),
        other => other.to_string(),
    }
}

/// A thread of this module, or what it left once joined.
enum Worker<T> {
    Running(JoinHandle<T>),
    #[cfg(test)]
    Joined(Box<std::thread::Result<T>>),
}

impl<T: Send + 'static> Worker<T> {
    fn spawn(name: &str, work: impl FnOnce() -> T + Send + 'static) -> Result<Self, String> {
        std::thread::Builder::new().name(name.to_string()).spawn(work).map(Worker::Running).map_err(|e| e.to_string())
    }

    fn is_finished(&self) -> bool {
        match self {
            Worker::Running(thread) => thread.is_finished(),
            #[cfg(test)]
            Worker::Joined(_) => true,
        }
    }

    /// What the thread returned, or `None` when it panicked. Waits for a thread that still runs.
    fn end(self) -> Option<T> {
        match self {
            Worker::Running(thread) => thread.join().ok(),
            #[cfg(test)]
            Worker::Joined(end) => (*end).ok(),
        }
    }

    /// The same worker once its thread ended.
    #[cfg(test)]
    fn joined(self) -> Self {
        match self {
            Worker::Running(thread) => Worker::Joined(Box::new(thread.join())),
            joined => joined,
        }
    }
}

/// The font list, read once asked for.
#[derive(Default)]
enum List {
    #[default]
    NotRead,
    Reading(Worker<Result<FontList, String>>),
    Read(Arc<FontList>),
    Failed(String),
}

/// What a running download has done.
#[derive(Default)]
struct Shared {
    done: u64,
    /// One for each font that was tried, in the order asked.
    results: Vec<Result<(), String>>,
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Job {
    id: u64,
    fonts: Vec<Font>,
    total: u64,
    cancel: Cancel,
    shared: Arc<Mutex<Shared>>,
    worker: Worker<()>,
}

/// A download running, as shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Progress {
    pub id: u64,
    pub done: u64,
    pub total: u64,
    /// It was asked to stop.
    pub stopping: bool,
}

/// How a download ended.
#[derive(Debug)]
pub(crate) struct End {
    pub id: u64,
    /// The fonts tried, each with why it failed. A font installed already counts as downloaded.
    pub fonts: Vec<(Font, Result<(), String>)>,
    /// It was stopped before it tried every font.
    pub stopped: bool,
}

/// An app's font downloads.
#[derive(Default)]
pub struct Runtime {
    /// The store, opened when first needed; `Some(None)` when there is none.
    store: Option<Option<Arc<dyn Store>>>,
    last_access: Option<Access>,
    list: List,
    /// How many times the font list changed ([`Runtime::list_changed`]).
    list_version: u64,
    job: Option<Job>,
    last_id: u64,
}

impl Runtime {
    fn init_store(&mut self) {
        self.store.get_or_insert_with(|| {
            if !USE_FONT_STORE.load(Ordering::Relaxed) {
                return None;
            }
            SharedStore::open().map(|store| Arc::new(store) as Arc<dyn Store>)
        });
    }

    fn store(&mut self) -> Option<Arc<dyn Store>> {
        self.init_store();
        self.store.as_ref().and_then(Option::as_ref).cloned()
    }

    /// Whether downloads are allowed; `None` without a store.
    pub(crate) fn access(&mut self) -> Option<Access> {
        self.last_access = self.store().map(|store| store.access());
        self.last_access
    }

    /// The last observed setting, shared by the dialog and the panel.
    pub(crate) fn last_access(&self) -> Option<Access> {
        self.last_access
    }

    /// The font list and its PostScript lookup table. The first call starts preparing them on a worker.
    /// Returns `Ok(None)` while the worker runs or when there is no store.
    pub(crate) fn index(&mut self) -> Result<Option<Arc<FontList>>, String> {
        if matches!(self.list, List::NotRead) {
            let Some(store) = self.store() else { return Ok(None) };
            self.list = match Worker::spawn("font-list", move || store.index().map(FontList::new)) {
                Ok(worker) => List::Reading(worker),
                Err(e) => List::Failed(e),
            };
        }
        self.list = match std::mem::take(&mut self.list) {
            List::Reading(worker) if worker.is_finished() => match worker.end() {
                Some(Ok(list)) => List::Read(Arc::new(list)),
                Some(Err(e)) => List::Failed(e),
                None => List::Failed(ENDED.to_string()),
            },
            list => list,
        };
        match &self.list {
            List::Read(list) => Ok(Some(list.clone())),
            List::Failed(e) => Err(e.clone()),
            List::NotRead | List::Reading(_) => Ok(None),
        }
    }

    /// Is the font list being read?
    pub(crate) fn reading(&self) -> bool {
        matches!(self.list, List::Reading(_))
    }

    /// Forgets the font list, which takes tens of megabytes, until it is asked for again.
    pub(crate) fn release_list(&mut self) {
        if !matches!(&self.list, List::Reading(worker) if !worker.is_finished()) {
            self.list = List::NotRead;
        }
    }

    /// The Fonts panel updated the font list, or a source was added or removed: the list is read again when next asked
    /// for, also when it is being read now.
    pub(crate) fn list_changed(&mut self) {
        self.list = List::NotRead;
        self.list_version += 1;
    }

    /// Which font list [`Self::index`] gives: another number once the list changed, so what was looked up before is old.
    pub(crate) fn list_version(&self) -> u64 {
        self.list_version
    }

    /// Allows downloads, for every Craft app.
    pub(crate) fn turn_on(&mut self, caller: Caller) -> Result<(), String> {
        if caller == Caller::Agent {
            return Err(ONLY_THE_PERSON.to_string());
        }
        let store = self.store().ok_or(NO_STORE)?;
        store.turn_on(caller).map_err(|e| failure(&e))?;
        self.last_access = Some(Access::On);
        Ok(())
    }

    fn ready_store(&self) -> Result<&Arc<dyn Store>, String> {
        if self.job.is_some() {
            return Err(BUSY.to_string());
        }
        self.store.as_ref().and_then(Option::as_ref).ok_or_else(|| NO_STORE.to_string())
    }

    /// Checks a download from the dialog, which opens the store before offering any fonts.
    pub(crate) fn check_start(&self, caller: Caller, shown: Option<Access>) -> Result<(), String> {
        Self::check_access(self.ready_store()?.access(), caller, shown).map(|_| ())
    }

    /// Checks the current setting and returns whether the person's click needs to turn downloads on.
    fn check_access(access: Access, caller: Caller, shown: Option<Access>) -> Result<bool, String> {
        match access {
            Access::On => Ok(false),
            Access::Off => Err(TURNED_OFF.to_string()),
            Access::NotChosen if caller == Caller::Agent => Err(ONLY_THE_PERSON.to_string()),
            Access::NotChosen if shown != Some(Access::NotChosen) => Err(NOT_ON_NOW.to_string()),
            Access::NotChosen => Ok(true),
        }
    }

    /// Downloads the fonts `asked` for, each with the offer it was chosen by, off the UI thread → the download's id.
    /// Every refusal comes before the first request, also the one of a font the list now offers otherwise. The
    /// person's own click allows downloads when no choice was made yet and `shown`, the access the person saw as they
    /// clicked, said so.
    pub(crate) fn start(&mut self, caller: Caller, shown: Option<Access>, asked: Vec<(Font, Offer)>) -> Result<u64, String> {
        self.init_store();
        let store = self.ready_store()?.clone();
        let list = self.index()?.ok_or(NOT_READ)?;
        let mut fonts: Vec<Font> = Vec::with_capacity(asked.len());
        for (font, chosen) in asked {
            if offer(&list, &font).is_some_and(|now| now != chosen) {
                return Err(OFFER_CHANGED.to_string());
            }
            if !fonts.contains(&font) {
                fonts.push(font);
            }
        }
        if fonts.is_empty() {
            return Err(NOTHING_ASKED.to_string());
        }
        // Styles in one family can share a file. The store installs a copy for each family.
        let mut files = HashSet::new();
        let mut total = 0;
        for font in &fonts {
            let Some(face) = find(&list, font) else {
                return Err(crate::i18n::fmt("{family} {style} can't be downloaded", &[("family", &font.family), ("style", &font.style)]));
            };
            if files.insert(file_key(face)) {
                total += face.file.size;
            }
        }
        if Self::check_access(store.access(), caller, shown)? {
            self.turn_on(caller)?;
        }
        let (cancel, shared) = (Cancel::new(), Arc::new(Mutex::new(Shared::default())));
        let worker = {
            let (fonts, cancel, shared) = (fonts.clone(), cancel.clone(), shared.clone());
            Worker::spawn("font-download", move || download(&*store, caller, &list, &fonts, &cancel, &shared))?
        };
        self.last_id += 1;
        self.job = Some(Job { id: self.last_id, fonts, total, cancel, shared, worker });
        Ok(self.last_id)
    }

    /// The download running, if any.
    pub(crate) fn progress(&self) -> Option<Progress> {
        self.job.as_ref().map(|job| Progress {
            id: job.id,
            done: lock(&job.shared).done.min(job.total),
            total: job.total,
            stopping: job.cancel.is_cancelled(),
        })
    }

    /// Asks the running download to stop. The fonts it installed stay.
    pub(crate) fn stop(&mut self) {
        if let Some(job) = &self.job {
            job.cancel.cancel();
        }
    }

    /// Whether the ended download installed a font, or `None` if no ended download is pending.
    pub(crate) fn ended(&self) -> Option<bool> {
        let job = self.job.as_ref().filter(|job| job.worker.is_finished())?;
        Some(lock(&job.shared).results.iter().any(Result::is_ok))
    }

    /// The download that ended since the last call.
    pub(crate) fn take_end(&mut self) -> Option<End> {
        let Job { id, fonts, shared, worker, .. } = self.job.take_if(|job| job.worker.is_finished())?;
        let ended = worker.end().is_some();
        let mut results = std::mem::take(&mut lock(&shared).results);
        if !ended {
            results.resize(fonts.len(), Err(ENDED.to_string()));
        }
        Some(End { id, stopped: results.len() < fonts.len(), fonts: fonts.into_iter().zip(results).collect() })
    }

    /// Downloads go to `store` instead of the shared font store.
    #[cfg(test)]
    pub(crate) fn set_store(&mut self, store: Arc<dyn Store>) {
        self.store = Some(Some(store));
        self.list = List::NotRead;
    }

    /// Waits for the threads running to end; the next [`Self::index`] and [`Self::take_end`] take what they left.
    #[cfg(test)]
    pub(crate) fn join(&mut self) {
        self.join_list();
        self.job = self.job.take().map(|job| Job { worker: job.worker.joined(), ..job });
    }

    /// Waits only for the font list being read, not for a download, which a test may be holding.
    #[cfg(test)]
    pub(crate) fn join_list(&mut self) {
        self.list = match std::mem::take(&mut self.list) {
            List::Reading(worker) => List::Reading(worker.joined()),
            list => list,
        };
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Identifies a file as installed in the store, where each source's family has its own copy.
fn file_key(face: Face<'_>) -> FileKey {
    FileKey { source: face.family.source.clone(), family: face.family.family.clone(), sha256: face.file.sha256.clone() }
}

/// Attempts each family's file once and records its outcome for each requested font in order.
fn download(store: &dyn Store, caller: Caller, list: &FontList, fonts: &[Font], cancel: &Cancel, shared: &Mutex<Shared>) {
    let mut before = 0;
    let mut files = HashMap::new();
    for font in fonts {
        if cancel.is_cancelled() {
            return;
        }
        let Some(face) = find(list, font) else {
            lock(shared).results.push(Err(ENDED.to_string()));
            continue;
        };
        let file = face.file;
        let result = match files.entry(file_key(face)) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let result = store.install(caller, &list.index, face, cancel, &mut |done| {
                    lock(shared).done = before + done.min(file.size);
                });
                if matches!(result, Err(Error::Cancelled)) {
                    return;
                }
                before += file.size;
                entry.insert(result.map_err(|e| failure(&e)))
            }
        };
        let mut shared = lock(shared);
        shared.done = before;
        shared.results.push(result.clone());
    }
}

#[cfg(test)]
pub(crate) mod tests;
