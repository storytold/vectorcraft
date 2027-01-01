//! Fonts a document uses from the files that came with it: the exact matches of the fonts it lacks,
//! found in the Fonts folder next to it (File › Package writes one) and used from where they are
//! while a document that needs them is open. They are loaded as the document opens
//! (`document.open`'s `loadDocumentFonts`, Preferences › Type › Load fonts from the document's Fonts
//! folder) or for the open document (`text.useDocumentFonts`), and listed by `text.documentFonts`.
//! Nothing is copied and nothing is registered with the operating system
//! ([`vectorcraft_text::FontDb::use_document_fonts`]).

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use vectorcraft_doc::Document;
use vectorcraft_text::{DocumentFont, DocumentFontFile, FontDb, FontFace, WantedFont, WantedFonts};

use super::findfiles::{self, Limits, Rules, Visitor};
use super::fontfiles::{self, FontFiles, MAX_FONT_FILE, TOO_LARGE};
use super::openfont::{self, UNREADABLE};
use super::{CommandSpec, EngineError, Result, Session, cmd, has_doc};
use crate::DocState;

/// The most bytes of font files read for a document at once.
const MAX_READ_BYTES: u64 = 1 << 30;
/// Reserve one extra byte in case a resource fork grows past the search limit.
const LOOK_BYTES: u64 = WantedFonts::SEARCH_READ + 1;
/// The caps on the search of a folder that came with a document. Every file read may be kept: which
/// ones are used is settled by path and version, not by the order they are listed in.
const LIMITS: Limits = Limits { seconds: 10.0, entries: 100_000, folders: 1_000, depth: 8, files: 2_000, per_item: 2_000, hits: 2_000 };
/// The most files named in the notes; the rest are counted.
const NAMED_FILES: usize = 10;
/// How often a search is looked at while it runs.
const LOOK_EVERY: Duration = Duration::from_millis(2);
/// Why `text.useDocumentFonts` has nowhere to look.
const NO_FOLDER: &str = "there is no Fonts folder next to the document";
/// The note of a search that ended at one of its [`LIMITS`].
const CUT_SHORT: &str = "the search of the document's Fonts folder stopped at its limit: some fonts may not have been found";
/// Why a file isn't loaded, besides what [`openfont::open`] says.
const TOO_LARGE_TO_SEARCH: &str = "its fonts are too large to search";
const TOO_MUCH: &str = "the document's font files come to more than 1 GB";

/// The seconds a folder is searched for when the read has no deadline: the most [`Limits::seconds`]
/// allows.
const NO_DEADLINE_SECONDS: f64 = 3600.0;

/// How [`Search::read`] measures the time it has taken, of the ten seconds it may take.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchClock {
    /// The real time since the read started.
    #[default]
    Wall,
    /// The same time at every check, whatever the real time: the read reaches its time limit only
    /// when this time does. The search of a folder still ends after an hour, the longest any may take.
    Fixed(Duration),
}

// Not carried: only tests set it.
thread_local! {
    /// The clock of the reads on this thread. This crate's unit tests start with one that stands still,
    /// so a busy machine doesn't cut their searches short.
    static CLOCK: Cell<SearchClock> = const { Cell::new(if cfg!(test) { SearchClock::Fixed(Duration::ZERO) } else { SearchClock::Wall }) };
}

/// Measure the time of the searches this thread runs from now on with `clock`. Tests set it.
pub fn set_search_clock(clock: SearchClock) {
    CLOCK.set(clock);
}

impl SearchClock {
    /// The real time after its start at which a read by this clock runs out of time; `None`: never.
    fn time_limit(self) -> Option<Duration> {
        let limit = Duration::from_secs_f64(LIMITS.seconds);
        match self {
            Self::Wall => Some(limit),
            Self::Fixed(elapsed) => (elapsed >= limit).then_some(Duration::ZERO),
        }
    }
}

/// Reserve half the remaining time to read the matches.
fn folder_limits(remaining: Option<Duration>) -> Limits {
    let seconds = remaining.map_or(NO_DEADLINE_SECONDS, |time| time.as_secs_f64() / 2.0);
    Limits { seconds, ..LIMITS }
}

/// Commands to load and list the active document's fonts.
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "text.useDocumentFonts",
            "Use Fonts for This Document",
            [],
            None,
            "{} look in the Fonts folder next to the active document's file (File › Package writes it) and in its subfolders for the fonts the document uses that aren't installed, and use the exact matches from where they are, in VectorCraft only, while a document that needs them is open: nothing is copied or installed. Type set in them redraws, without an undo step and without marking the document modified. Another open document whose type is drawn in one keeps it loaded, and closing the last such document releases it. An installed font always comes first. Of two documents' different files of one font, both stay loaded, and type that names no version is drawn from the one loaded first. Looks for at most 1000 fonts and for 10 seconds, reads at most 256 MB a file and 1 GB in all, and follows no links; a note tells of a limit reached. An error when there is no such folder, as on the web → {fonts, notes, warning?, warningDetails?} (fonts as text.documentFonts gives them; notes: search limits, files that weren't loaded and fonts drawn from another document's file; warnings as text.rescanFonts reports)",
            has_doc,
            use_fonts
        ),
        cmd!(
            query "text.documentFonts",
            "Document Fonts",
            [],
            None,
            "{} → {fonts: [{family, style, file, drawnFrom?}], looked} the fonts the active document uses from font files that came with it, by family and style (document.open's loadDocumentFonts, text.useDocumentFonts). drawnFrom: the file type that names no version is drawn from instead, when a different font of that name was loaded first or was installed since (null for a font without a file). looked: whether the last search that completed without being cut short by a search limit was in the current Fonts folder, even if no fonts matched. With automation read roots, a file outside them is given as its file name",
            has_doc,
            list
        ),
    ]
}

/// A document's use of the fonts from files that came with it. The copies of one open document
/// share it; when the last is dropped, the files no other document uses are released
/// ([`FontDb::release_document_fonts`]).
#[derive(Debug)]
pub struct DocumentFonts {
    /// The document's number in the font database.
    user: u64,
}

impl DocumentFonts {
    fn new() -> Arc<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Arc::new(Self { user: NEXT.fetch_add(1, Ordering::Relaxed) })
    }

    /// Replace the holder after sharing its existing faces and adding the new ones.
    fn extend(held: &mut Option<Arc<Self>>, add: impl FnOnce(&FontDb, u64)) {
        let db = FontDb::global();
        let next = Self::new();
        if let Some(old) = held.as_ref() {
            let ids = db.document_faces_of(old.user).iter().map(|f| f.id()).collect();
            db.share_document_fonts(old.user, next.user, &ids);
        }
        add(db, next.user);
        *held = Some(next);
    }
}

impl Drop for DocumentFonts {
    fn drop(&mut self) {
        if FontDb::global().release_document_fonts(self.user) {
            super::fonts::fonts_changed();
        }
    }
}

/// What [`Search::read`] read: the faces that provide the fonts the document lacks.
#[derive(Default)]
pub struct Found {
    faces: Vec<Arc<FontFace>>,
    /// The folder and targets of the search that completed within its limits.
    looked: Option<Arc<CompletedSearch>>,
    /// Search limits, folders that weren't searched and files that weren't loaded.
    notes: Vec<String>,
}

/// The font files of any size: one too large to load is named in the notes, not passed over.
struct AnySize {
    fonts: FontFiles,
    /// The bytes read so far, of [`MAX_READ_BYTES`].
    bytes: AtomicU64,
    /// Whether a file was passed over because no more may be read.
    spent: AtomicBool,
    /// The files that couldn't be searched and why.
    failures: Mutex<Vec<(PathBuf, &'static str)>>,
}

impl AnySize {
    fn new(wanted: &[WantedFont], bytes: u64) -> Self {
        Self { fonts: FontFiles::new(wanted), bytes: AtomicU64::new(bytes), spent: AtomicBool::new(false), failures: Mutex::default() }
    }

    fn failures(&self) -> MutexGuard<'_, Vec<(PathBuf, &'static str)>> {
        self.failures.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Visitor for AnySize {
    fn wants(&self, name: &str) -> bool {
        // A hidden file is no font of the document's: `._Name.ttf` holds what macOS keeps beside
        // Name.ttf on other disks.
        !name.starts_with('.') && self.fonts.wants(name)
    }
    fn worth_reading(&self, path: &Path) -> bool {
        vectorcraft_text::is_font_file(path) || vectorcraft_text::is_suitcase(path)
    }
    fn items(&self, path: &Path) -> Vec<usize> {
        // As much as one look may read is set aside first, so files read at once stay within the most.
        let room = |bytes: u64| bytes.checked_add(LOOK_BYTES).filter(|b| *b <= MAX_READ_BYTES);
        if self.bytes.try_update(Ordering::Relaxed, Ordering::Relaxed, room).is_err() {
            self.spent.store(true, Ordering::Relaxed);
            return vec![];
        }
        let look = match self.fonts.open(path) {
            Ok(font) => self.fonts.wanted.look_at_opened(&font),
            Err(why) => {
                self.bytes.fetch_sub(LOOK_BYTES, Ordering::Relaxed);
                self.failures().push((path.to_path_buf(), why));
                return vec![];
            }
        };
        self.bytes.fetch_sub(LOOK_BYTES.saturating_sub(look.bytes), Ordering::Relaxed);
        if look.too_long {
            self.failures().push((path.to_path_buf(), TOO_LARGE_TO_SEARCH));
        } else if !look.readable {
            self.failures().push((path.to_path_buf(), UNREADABLE));
        }
        look.fonts
    }
}

/// Where to look for the fonts a document lacks. It needs no session, so an app reads the files on
/// another thread and hands what it found to [`apply`].
pub struct Search {
    wanted: Vec<WantedFont>,
    /// Whether more missing family/style pairs were found than can be searched for.
    truncated: bool,
    /// For each wanted font, the versions its type names, and `None` for type that names none.
    versions: Vec<BTreeSet<Option<String>>>,
    places: Vec<PathBuf>,
    rules: Option<Rules>,
}

/// What a completed search looked for in its folder.
#[derive(Debug)]
pub(crate) struct CompletedSearch {
    folder: PathBuf,
    wanted: Vec<WantedFont>,
    versions: Vec<BTreeSet<Option<String>>>,
}

type FolderFiles = (Vec<(PathBuf, Vec<usize>)>, bool, u64);

/// How far the search for one font is.
struct Need {
    /// The versions still looked for (`None`: any).
    versions: BTreeSet<Option<String>>,
    /// The first face found in a version type doesn't name, used when none of those is found.
    spare: Option<Arc<FontFace>>,
    met: bool,
}

impl Need {
    /// Take `face`, which provides the font, when type asks for its version → whether it did.
    fn take(&mut self, face: &Arc<FontFace>) -> bool {
        let asked = self.versions.remove(&Some(face.version.clone())) | self.versions.remove(&None);
        self.met |= asked;
        if !asked && self.spare.is_none() {
            self.spare = Some(face.clone());
        }
        asked
    }
}

/// The folder to search for the open document's fonts, next to its file or the file it was read
/// from when it has none of its own.
pub fn folder_for(st: &DocState) -> Option<PathBuf> {
    fonts_folder(st.path.as_deref().or(st.links_from.as_deref()))
}

/// Whether a search completed for the document's current Fonts folder.
pub fn looked_in_current_folder(st: &DocState) -> bool {
    st.looked_for_document_fonts.as_ref().is_some_and(|looked| folder_for(st).as_ref() == Some(&looked.folder))
}

/// Whether the current folder can be searched for missing fonts or versions.
pub fn can_search_current_folder(st: &DocState) -> bool {
    let Some(folder) = folder_for(st) else { return false };
    let Some(looked) = st.looked_for_document_fonts.as_ref().filter(|looked| looked.folder == folder) else { return true };
    let search = Search::new(&st.doc, folder, None);
    search.truncated
        || search.wanted.iter().zip(&search.versions).any(|(font, versions)| {
            !looked.wanted.iter().zip(&looked.versions).any(|(old_font, old_versions)| font == old_font && versions.is_subset(old_versions))
        })
}

/// The Fonts folder next to the file `beside`, absolute: a folder, not a link to one, that may be
/// read. None on the web.
fn fonts_folder(beside: Option<&str>) -> Option<PathBuf> {
    let folder = Path::new(beside?).parent()?.join("Fonts");
    let folder = super::fileio::absolute_path(&folder.to_string_lossy());
    let here = crate::file_access::check_read(&folder).is_ok() && std::fs::symlink_metadata(&folder).is_ok_and(|m| m.is_dir());
    here.then(|| PathBuf::from(folder))
}

/// The fonts (family, style, version) the type of `d` is set in, its composite fonts' parts
/// included.
pub(crate) fn used_fonts(d: &Document) -> BTreeSet<super::fonts::UsedFont> {
    let _composites = FontDb::global().lend_document_composite_fonts(&d.composite_fonts);
    super::fonts::used_fonts(d)
}

impl Search {
    /// Search `folder` for the fonts `d` lacks, using this computer's rules when `rules` is `None`.
    fn new(d: &Document, folder: PathBuf, rules: Option<Rules>) -> Self {
        let db = FontDb::global();
        // The document in front can have a composite font named like one of these fonts.
        let _composites = db.lend_document_composite_fonts(&d.composite_fonts);
        let mut used: BTreeMap<(String, String), BTreeSet<Option<String>>> = BTreeMap::new();
        for (family, style, version) in used_fonts(d) {
            if fontfiles::is_listed(&family, &style) {
                used.entry((family, style)).or_default().insert(version);
            }
        }
        let mut missing = used.into_iter().filter_map(|((family, style), versions)| Some((db.wanted_font(&family, &style)?, versions)));
        let (wanted, versions) = missing.by_ref().take(fontfiles::MAX_FONTS).unzip();
        let truncated = missing.next().is_some();
        // Another source, such as the user's font library folders, is another folder here.
        Self { wanted, truncated, versions, places: vec![folder], rules }
    }

    /// [`Search::new`] for the open document `st`: next to its file, or next to the file it was read
    /// from when it has none of its own.
    pub fn of(st: &DocState, rules: Option<Rules>) -> Option<Self> {
        Some(Self::new(&st.doc, folder_for(st)?, rules))
    }

    /// Whether both searches look for the same fonts and versions in the same folders.
    pub fn same_target(&self, other: &Self) -> bool {
        self.wanted == other.wanted && self.versions == other.versions && self.places == other.places && self.truncated == other.truncated
    }

    /// Look in the folders and read the files found. Of several files with a font, the first by
    /// path that can be read is taken, and the first with each version its type names; without one of
    /// those, the first in another version. Nothing is loaded yet. A canceled read finds nothing.
    pub fn read(&self) -> Found {
        // The web has no clock here and no folder to search.
        let limit = if cfg!(target_arch = "wasm32") { None } else { CLOCK.get().time_limit() };
        self.read_until(limit.map(|limit| Instant::now() + limit), 0)
    }

    /// [`Self::read`], ending at `deadline` with the fonts read so far. `bytes` counts prior reads.
    fn read_until(&self, deadline: Option<Instant>, mut bytes: u64) -> Found {
        let mut found = Found::default();
        if self.truncated {
            found.notes.push(format!("only the first {} fonts the document lacks were looked for in its Fonts folder", fontfiles::MAX_FONTS));
        }
        let mut needs: Vec<Need> = self.versions.iter().map(|v| Need { versions: v.clone(), spare: None, met: false }).collect();
        let mut failed: Vec<(PathBuf, String)> = vec![];
        let mut searched = None;
        let mut unreadable = 0;
        let mut cut_short = false;
        'folders: for folder in &self.places {
            if needs.iter().all(|need| need.versions.is_empty()) {
                break;
            }
            if vectorcraft_doc::cancel::is_cancelled() {
                return Found::default();
            }
            let limits = folder_limits(deadline.map(|end| end.saturating_duration_since(Instant::now())));
            if limits.seconds == 0.0 {
                cut_short = true;
                break;
            }
            let files = match self.files_in(folder, limits, &mut bytes, &mut failed) {
                Ok((files, whole, unread)) => {
                    unreadable += unread;
                    if vectorcraft_doc::cancel::is_cancelled() {
                        return Found::default();
                    }
                    searched = Some(folder);
                    cut_short |= !whole;
                    files
                }
                Err(why) => {
                    found.notes.push(format!("the document's Fonts folder wasn't searched: {why}"));
                    continue;
                }
            };
            for (path, items) in files {
                if vectorcraft_doc::cancel::is_cancelled() {
                    return Found::default();
                }
                let items: Vec<usize> = items.into_iter().filter(|i| needs.get(*i).is_some_and(|need| !need.versions.is_empty())).collect();
                if items.is_empty() {
                    continue;
                }
                if deadline.is_some_and(|end| Instant::now() >= end) {
                    cut_short = true;
                    break 'folders;
                }
                match self.faces_of(&path, &items, &mut bytes) {
                    Ok(faces) => {
                        for (i, face) in faces {
                            if needs.get_mut(i).is_some_and(|need| need.take(&face)) {
                                found.add(face);
                            }
                        }
                    }
                    Err(why) => {
                        cut_short |= why == TOO_MUCH;
                        failed.push((path, why));
                    }
                }
            }
        }
        if cut_short {
            found.notes.push(CUT_SHORT.into());
        }
        if unreadable > 0 {
            found.notes.push(format!("unreadable entries in the document's Fonts folder: {unreadable}"));
        }
        if !cut_short && !self.truncated && unreadable == 0 {
            found.looked = searched
                .map(|folder| Arc::new(CompletedSearch { folder: folder.clone(), wanted: self.wanted.clone(), versions: self.versions.clone() }));
        }
        failed.sort();
        for (path, why) in failed.iter().take(NAMED_FILES) {
            found.notes.push(format!("the document's font file {} wasn't loaded: {why}", fontfiles::shown(path)));
        }
        match failed.len().saturating_sub(NAMED_FILES) {
            0 => {}
            1 => found.notes.push("1 more of the document's font files wasn't loaded".into()),
            n => found.notes.push(format!("{n} more of the document's font files weren't loaded")),
        }
        for face in needs.into_iter().filter(|need| !need.met).filter_map(|need| need.spare) {
            found.add(face);
        }
        if vectorcraft_doc::cancel::is_cancelled() { Found::default() } else { found }
    }

    /// The font files in `folder` and its subfolders that provide wanted fonts, by path, each with
    /// the indexes of those fonts, whether the search finished within its limits, and the number of
    /// unreadable entries. An error gives the reason the search failed.
    /// `bytes`: what was read so far. The files that couldn't be searched go to `failed`.
    fn files_in(
        &self,
        folder: &Path,
        limits: Limits,
        bytes: &mut u64,
        failed: &mut Vec<(PathBuf, String)>,
    ) -> std::result::Result<FolderFiles, String> {
        let visitor = Arc::new(AnySize::new(&self.wanted, *bytes));
        // One item more than is looked for: the search then goes through the whole folder, so the
        // files taken don't depend on the order they are listed in.
        let search = findfiles::start(folder.to_path_buf(), self.rules.clone(), limits, 1, self.wanted.len() + 1, visitor.clone())?;
        let progress = loop {
            let progress = search.progress();
            if progress.end.is_some() {
                break progress;
            }
            if vectorcraft_doc::cancel::is_cancelled() {
                return Ok((vec![], true, 0));
            }
            std::thread::sleep(LOOK_EVERY);
        };
        if let Some(why) = progress.failure() {
            return Err(why.into());
        }
        *bytes = visitor.bytes.load(Ordering::Relaxed);
        failed.extend(std::mem::take(&mut *visitor.failures()).into_iter().map(|(path, why)| (findfiles::plain(path), why.to_string())));
        let whole = progress.stopped().is_none() && progress.deep == 0 && !visitor.spent.load(Ordering::Relaxed);
        let mut files = progress.hits;
        files.sort();
        Ok((files, whole, progress.unreadable))
    }

    /// The faces of the file at `path` that provide the fonts `items`, each with the font it
    /// provides; or why the file isn't used. `bytes`: what was read so far.
    fn faces_of(&self, path: &Path, items: &[usize], bytes: &mut u64) -> std::result::Result<Vec<(usize, Arc<FontFace>)>, String> {
        // Checked again as it is opened: the file may have been replaced since it was listed.
        let font = openfont::open(path)?;
        let len = font.file.metadata().map_err(|_| UNREADABLE)?.len();
        // Before the bytes are read.
        if len > MAX_FONT_FILE {
            return Err(TOO_LARGE.into());
        }
        let room = MAX_READ_BYTES.saturating_sub(*bytes);
        if len > room {
            return Err(TOO_MUCH.into());
        }
        let file = FontDb::global().read_opened_file(&font, MAX_FONT_FILE.min(room));
        *bytes += file.bytes;
        if file.too_long {
            // A suitcase font's length is known only as it is read.
            return Err(if room < MAX_FONT_FILE { TOO_MUCH } else { TOO_LARGE }.into());
        }
        let mut faces = vec![];
        for i in items {
            let Some(font) = self.wanted.get(*i) else { continue };
            let wanted = WantedFonts::new(std::slice::from_ref(font));
            faces.extend(file.faces.iter().filter(|f| wanted.wants_face(f)).map(|f| (*i, f.clone())));
        }
        if faces.is_empty() { Err(UNREADABLE.into()) } else { Ok(faces) }
    }
}

impl Found {
    /// Add `face`, once.
    fn add(&mut self, face: Arc<FontFace>) {
        if self.faces.iter().all(|f| f.id() != face.id()) {
            self.faces.push(face);
        }
    }
}

/// Use `faces` for a document whose use so far is `held`.
fn hold(held: &mut Option<Arc<DocumentFonts>>, faces: Vec<Arc<FontFace>>) {
    if faces.is_empty() {
        return;
    }
    DocumentFonts::extend(held, |db, user| {
        if db.use_document_fonts(user, faces) {
            super::fonts::fonts_changed();
        }
    });
}

/// What [`load`] gives: the document's use of the fonts loaded, the completed search,
/// and notes on files that weren't loaded and fonts drawn from another file.
pub(crate) type Loaded = (Option<Arc<DocumentFonts>>, Option<Arc<CompletedSearch>>, Vec<String>);

/// Load the fonts `d`, read from the file `beside` and not open yet, lacks. It may run on another
/// thread; open documents are laid out again at the next [`Session::poll_fonts`].
/// Returns `None` when there is no available Fonts folder to search.
pub(crate) fn load(d: &Document, beside: Option<&str>) -> Option<Loaded> {
    let folder = fonts_folder(beside)?;
    // A font still being looked for among the installed ones is not lacking.
    let _wait = vectorcraft_text::FontWait::current().waiting().enter();
    let search = Search::new(d, folder, None);
    let found = search.read();
    let (mut held, mut notes) = (None, found.notes);
    hold(&mut held, found.faces);
    notes.extend(drawn_elsewhere(held.as_ref()));
    Some((held, found.looked, notes))
}

/// Use what `found` holds for the open document with [`DocState::uid`] `uid` →
/// `text.useDocumentFonts`'s answer. Lay out all open documents without an undo step and keep
/// the active Type selection if it still fits in one editable frame.
pub fn apply(s: &mut Session, uid: u64, found: Found) -> Result<Value> {
    // Fonts loaded for a background document can also change the active document's layout.
    let before = super::font_reflow_selection(s);
    let st = s.docs.iter_mut().find(|d| d.uid == uid).ok_or_else(|| EngineError::Other("the document was closed".into()))?;
    if found.looked.is_some() {
        st.looked_for_document_fonts = found.looked;
    }
    hold(&mut st.document_fonts, found.faces);
    let mut notes = found.notes;
    notes.extend(drawn_elsewhere(st.document_fonts.as_ref()));
    let mut out = json!({ "fonts": rows(st.document_fonts.as_ref()), "notes": notes });
    super::fonts::include_reflow_warnings(&mut out, &super::fonts::measure_again(s, before));
    Ok(out)
}

/// The open document `docs[closing]` is about to close: another whose type is drawn in a font of its
/// files uses that font from now on, unless it has a file of its own for the font and its type
/// doesn't name the version that leaves.
pub(crate) fn hand_over(docs: &mut [DocState], closing: usize) {
    let db = FontDb::global();
    let Some(from) = docs.get(closing).and_then(|st| st.document_fonts.clone()) else { return };
    let ids: HashSet<u32> = db.document_faces_of(from.user).iter().map(|f| f.id()).collect();
    for (i, st) in docs.iter_mut().enumerate() {
        if i == closing || ids.is_empty() {
            continue;
        }
        let drawn = drawn_document_faces(st, true, |id| ids.contains(&id));
        if !drawn.is_empty() {
            DocumentFonts::extend(&mut st.document_fonts, |db, to| db.share_document_fonts(from.user, to, &drawn));
        }
    }
}

/// Keep the document's own faces and any other documents' faces its type needs.
pub(crate) fn snapshot_fonts(st: &DocState) -> Option<Arc<DocumentFonts>> {
    let mut held = st.document_fonts.clone();
    let db = FontDb::global();
    if db.has_document_faces() {
        let drawn = drawn_document_faces(st, false, |id| db.is_document_face(id));
        if !drawn.is_empty() {
            share_with_snapshot(&mut held, &drawn);
        }
    }
    held
}

/// Let the snapshot `held` keep the faces `ids`, by copies of their files the caller may read where
/// there are any: the snapshot may still give out those once the documents that use them close.
fn share_with_snapshot(held: &mut Option<Arc<DocumentFonts>>, ids: &HashSet<u32>) {
    let allowed = |file: &DocumentFontFile| openfont::may_give(&file.path, file.real.as_deref());
    DocumentFonts::extend(held, |db, to| db.share_snapshot_fonts(to, ids, allowed));
}

/// Keep the faces of every open document, for work that also reads the documents `st` places: their
/// type may be drawn in any of them.
pub(crate) fn snapshot_every_font(st: &DocState) -> Option<Arc<DocumentFonts>> {
    let mut held = st.document_fonts.clone();
    let ids = FontDb::global().document_face_ids();
    if !ids.is_empty() {
        share_with_snapshot(&mut held, &ids);
    }
    held
}

/// The eligible faces drawn by the document that it does not hold by ID. When `prefer_own` is
/// set, a face of the same family and style suffices unless the type names the drawn version.
fn drawn_document_faces(st: &DocState, prefer_own: bool, eligible: impl Fn(u32) -> bool) -> HashSet<u32> {
    let db = FontDb::global();
    // A document in the back is drawn in its own composite fonts, not in those of the one in front.
    let _composites = db.lend_document_composite_fonts(&st.doc.composite_fonts);
    let own = st.document_fonts.as_ref().map(|held| db.document_faces_of(held.user)).unwrap_or_default();
    let has_own = |face: &FontFace| own.iter().any(|f| f.family.eq_ignore_ascii_case(&face.family) && f.style.eq_ignore_ascii_case(&face.style));
    used_fonts(&st.doc)
        .iter()
        .filter_map(|(family, style, version)| {
            let face = db.face_version(family, style, version.as_deref())?;
            let id = face.id();
            let named = version.as_ref() == Some(&face.version);
            (eligible(id) && (!prefer_own || named || !has_own(&face)) && own.iter().all(|f| f.id() != id)).then_some(id)
        })
        .collect()
}

/// The fonts `held` uses.
fn fonts_of(held: Option<&Arc<DocumentFonts>>) -> Vec<DocumentFont> {
    held.map(|held| FontDb::global().document_fonts(held.user)).unwrap_or_default()
}

/// A note for each font of `held` that is drawn from another file.
fn drawn_elsewhere(held: Option<&Arc<DocumentFonts>>) -> Vec<String> {
    let note = |f: DocumentFont| {
        let from = match f.drawn_from? {
            Some(path) => format!("from {}", fontfiles::shown(&path)),
            None => "in a font of that name loaded before it".into(),
        };
        Some(format!(
            "{} {} is drawn {from}, not from the document's own {}, until that font is released, except where type names the version",
            f.family,
            f.style,
            fontfiles::shown(&f.file)
        ))
    };
    fonts_of(held).into_iter().filter_map(note).collect()
}

/// `text.documentFonts`'s rows for the fonts of `held`.
pub(crate) fn rows(held: Option<&Arc<DocumentFonts>>) -> Vec<Value> {
    fonts_of(held)
        .into_iter()
        .map(|f| {
            let mut row = json!({ "family": f.family, "style": f.style, "file": fontfiles::shown(&f.file) });
            if let Some(from) = f.drawn_from {
                row["drawnFrom"] = json!(from.map(|p| fontfiles::shown(&p)));
            }
            row
        })
        .collect()
}

fn use_fonts(s: &mut Session, _: &Value) -> Result<Value> {
    let rules = s.search_rules.clone();
    let st = s.doc()?;
    let uid = st.uid;
    let found = Search::of(st, rules).ok_or_else(|| EngineError::Other(NO_FOLDER.into()))?.read();
    vectorcraft_doc::cancel::check()?;
    apply(s, uid, found)
}

fn list(s: &mut Session, _: &Value) -> Result<Value> {
    let st = s.doc()?;
    Ok(json!({ "fonts": rows(st.document_fonts.as_ref()), "looked": looked_in_current_folder(st) }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_doc::NodeKind;

    #[test]
    fn graph_design_type_loads_and_keeps_document_fonts() {
        use vectorcraft_doc::{CharStyle, GraphDesign, Node, NodeId, TextObject};

        if !crate::tests::in_own_process("cmd::documentfonts::tests::graph_design_type_loads_and_keeps_document_fonts") {
            return;
        }
        let dir = vectorcraft_testkit::TempDir::new("document-font-graph-design");
        std::fs::create_dir(dir.join("Fonts")).unwrap();
        let family = "Beside Graph Design Sans";
        let bytes = vectorcraft_text::test_fonts::named_copy(false, (family, "Regular", "Version 1.000", "BesideGraphDesign-Regular")).unwrap();
        std::fs::write(dir.join("Fonts").join("Design.ttf"), bytes).unwrap();
        let path = dir.join("doc.vectorcraft");

        let mut s = Session::new();
        let style = CharStyle { font_family: family.into(), ..Default::default() };
        let text = TextObject::point(craft_geom::Point::new(10.0, 40.0), "Label", style);
        let design = GraphDesign { name: "Label".into(), art: Arc::new(Node::new(NodeId(100), NodeKind::Text(Box::new(text)))) };
        s.execute("file.new", &json!({})).unwrap();
        let first = s.doc_mut().unwrap();
        Arc::make_mut(&mut first.doc).graph_designs.push(design.clone());
        let (held, _, _) = load(&first.doc, path.to_str()).unwrap();
        first.document_fonts = held;
        assert_eq!(rows(first.document_fonts.as_ref())[0]["family"], family);

        s.execute("file.new", &json!({})).unwrap();
        Arc::make_mut(&mut s.doc_mut().unwrap().doc).graph_designs.push(design);
        let snapshot = s.doc().unwrap().document_fonts();
        assert!(s.doc().unwrap().document_fonts.is_none());
        assert!(s.close_document(0));
        let result = s.execute("text.documentFonts", &json!({})).unwrap();
        assert_eq!(result["fonts"][0]["family"], family);
        assert!(s.close_document(0));
        assert!(FontDb::global().has_family(family), "the snapshot still uses the font");
        drop(snapshot);
        assert!(!FontDb::global().has_family(family), "the snapshot released the font");
    }

    /// A prepared export of 3D assets still draws in the font next to its document after that document closes.
    #[test]
    fn a_prepared_3d_export_keeps_the_fonts_of_a_closed_document() {
        if !crate::tests::in_own_process("cmd::documentfonts::tests::a_prepared_3d_export_keeps_the_fonts_of_a_closed_document") {
            return;
        }
        let dir = vectorcraft_testkit::TempDir::new("document-font-3d-export");
        std::fs::create_dir(dir.join("Fonts")).unwrap();
        let family = "Beside Extruded Sans";
        let bytes = vectorcraft_text::test_fonts::named_copy(false, (family, "Regular", "Version 1.000", "BesideExtruded-Regular")).unwrap();
        std::fs::write(dir.join("Fonts").join("Solid.ttf"), bytes).unwrap();
        let path = dir.join("doc.vectorcraft");

        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("text.create", &json!({"x": 10, "y": 40, "text": "H", "font": family})).unwrap();
        s.execute("effect.apply", &json!({"effect": "threeD.extrude", "params": {"depth": 20.0}})).unwrap();
        s.execute("assets.add3D", &json!({})).unwrap();
        let st = s.doc_mut().unwrap();
        let (held, _, _) = load(&st.doc, path.to_str()).unwrap();
        st.document_fonts = held;
        assert_eq!(rows(st.document_fonts.as_ref())[0]["family"], family);

        let export = s.prepare_mesh_export(&json!({})).unwrap();
        assert!(s.close_document(0));
        assert!(FontDb::global().has_family(family), "the export still uses the font");
        drop(export);
        assert!(!FontDb::global().has_family(family), "the export released the font");
    }

    /// The document in front can have a composite font named like the font next to another document:
    /// that document still finds its font, lists it as its own, and keeps it when the document it
    /// came with closes.
    #[test]
    fn a_composite_font_of_the_document_in_front_leaves_the_others_their_fonts() {
        if !crate::tests::in_own_process("cmd::documentfonts::tests::a_composite_font_of_the_document_in_front_leaves_the_others_their_fonts") {
            return;
        }
        let dir = vectorcraft_testkit::TempDir::new("document-font-composite-name");
        std::fs::create_dir(dir.join("Fonts")).unwrap();
        let family = "Beside Composite Name Sans";
        let names = (family, "Regular", "Version 1.000", "BesideCompositeName-Regular");
        std::fs::write(dir.join("Fonts").join("Name.ttf"), vectorcraft_text::test_fonts::named_copy(false, names).unwrap()).unwrap();
        let path = dir.join("doc.vectorcraft");
        let mut s = Session::new();
        for _ in 0..2 {
            s.execute("file.new", &json!({})).unwrap();
            s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Type", "font": family})).unwrap();
        }
        s.execute("file.new", &json!({})).unwrap();
        let composite = json!({"name": family, "parts": {"kanji": {"font": "Source Sans 3"}}});
        s.execute("type.compositeFonts.set", &json!({"fonts": [composite]})).unwrap();
        assert!(FontDb::global().composite_font(family).is_some(), "CONTROL: the composite font is in use");

        let (held, _, notes) = load(&s.docs[0].doc, path.to_str()).unwrap();
        assert_eq!(notes, Vec::<String>::new());
        let listed = |held: Option<&Arc<DocumentFonts>>| -> Vec<_> {
            fonts_of(held).into_iter().map(|f| (f.family, f.file.file_name().map(|n| n.to_os_string()), f.drawn_from)).collect()
        };
        let own = [(family.to_string(), Some("Name.ttf".into()), None)];
        assert_eq!(listed(held.as_ref()), own, "found next to the document and drawn from there");
        s.docs[0].document_fonts = held;

        assert!(s.docs[1].document_fonts.is_none());
        assert!(s.close_document(0));
        assert_eq!(listed(s.docs[0].document_fonts.as_ref()), own, "kept by the document in the back that is drawn in it");
    }

    #[test]
    fn a_search_reports_when_it_omits_missing_families_at_the_limit() {
        use vectorcraft_doc::text::{CharStyle, TextRun};

        let dir = vectorcraft_testkit::TempDir::new("document-font-cap");
        std::fs::create_dir(dir.join("Fonts")).unwrap();
        let path = dir.join("doc.vectorcraft");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
        s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Type"})).unwrap();
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        for count in [fontfiles::MAX_FONTS, fontfiles::MAX_FONTS + 1] {
            doc.edit_nodes_where(
                |n| matches!(&n.kind, NodeKind::Text(_)),
                |n| {
                    if let NodeKind::Text(t) = &mut n.kind {
                        t.runs = (0..count)
                            .map(|i| TextRun::new("a", CharStyle { font_family: format!("Beside Cap Fixture {i}"), ..Default::default() }))
                            .collect();
                    }
                },
            );
            let (_, looked, notes) = load(doc, path.to_str()).unwrap();
            assert_eq!(notes.iter().any(|note| note.contains("the first 1000 fonts")), count > fontfiles::MAX_FONTS, "{notes:?}");
            assert_eq!(looked.is_some(), count == fontfiles::MAX_FONTS);
        }
    }

    #[test]
    fn looking_at_files_counts_toward_the_most_bytes_read() {
        let path = vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/SourceSans3-Regular.ttf");
        let wanted = [WantedFont { family: "Source Sans 3".into(), style: "Regular".into(), installed: None }];
        let last = MAX_READ_BYTES - LOOK_BYTES;
        let files = AnySize::new(&wanted, last);
        assert_eq!(files.items(&path), [0]);
        let read = files.bytes.load(Ordering::Relaxed) - last;
        assert_eq!(read, files.fonts.wanted.look_at(&path).bytes, "what the look read, not all it may read");
        assert!(read > 0 && !files.spent.load(Ordering::Relaxed));
        // Less is left than one look may read.
        assert_eq!(files.items(&path), [0; 0]);
        assert!(files.spent.load(Ordering::Relaxed) && files.failures().is_empty());
    }

    #[test]
    fn a_folder_search_reserves_half_the_remaining_time_for_reads() {
        for seconds in [LIMITS.seconds, 3.5] {
            let limits = folder_limits(Some(Duration::from_secs_f64(seconds)));
            assert_eq!(limits.seconds, seconds / 2.0);
        }
        assert!(folder_limits(None).seconds > LIMITS.seconds, "a read without a deadline isn't held to the time limit");
    }

    #[test]
    fn a_read_by_the_real_time_has_ten_seconds() {
        assert_eq!(SearchClock::Wall.time_limit(), Some(Duration::from_secs(10)));
    }

    #[test]
    fn a_read_is_cut_short_only_when_its_clock_reaches_the_time_limit() {
        let dir = vectorcraft_testkit::TempDir::new("document-font-clock");
        let name = ("Beside Clock Sans", "Regular", "Version 1.000", "BesideClockSans-Regular");
        std::fs::write(dir.join("a.ttf"), vectorcraft_text::test_fonts::named_copy(false, name).unwrap()).unwrap();
        let search = Search {
            wanted: vec![WantedFont { family: name.0.into(), style: name.1.into(), installed: None }],
            truncated: false,
            versions: vec![BTreeSet::from([None])],
            places: vec![dir.to_path_buf()],
            rules: None,
        };
        let limit = Duration::from_secs(10);
        set_search_clock(SearchClock::Fixed(limit));
        let late = search.read();
        assert_eq!((late.faces.len(), late.notes, late.looked.is_some()), (0, vec![CUT_SHORT.to_string()], false));
        set_search_clock(SearchClock::Fixed(limit - Duration::from_millis(1)));
        let whole = search.read();
        assert_eq!((whole.faces.len(), whole.notes, whole.looked.is_some()), (1, vec![], true));
    }

    #[test]
    fn a_search_that_cannot_start_keeps_the_folder_available_to_search() {
        use crate::file_access::{AutomationRoots, confine};

        let dir = vectorcraft_testkit::TempDir::new("document-font-denied");
        std::fs::create_dir(dir.join("Fonts")).unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Type", "font": "Beside Denied Sans"})).unwrap();
        let st = s.doc_mut().unwrap();
        st.path = Some(dir.join("doc.vectorcraft").to_string_lossy().into_owned());
        let uid = st.uid;
        let search = Search::of(st, None).unwrap();
        let found = confine(Some(&AutomationRoots::none()), || search.read_until(None, 0));
        let result = apply(&mut s, uid, found).unwrap();
        assert!(result["notes"][0].as_str().unwrap().contains("wasn't searched"));
        assert!(!looked_in_current_folder(s.doc().unwrap()));
    }

    #[test]
    fn a_new_version_offers_to_search_the_same_folder_again() {
        let dir = vectorcraft_testkit::TempDir::new("document-font-new-version");
        std::fs::create_dir(dir.join("Fonts")).unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Type", "font": "Beside Version Search"})).unwrap();
        let st = s.doc_mut().unwrap();
        st.path = Some(dir.join("doc.vectorcraft").to_string_lossy().into_owned());
        let uid = st.uid;
        let found = Search::of(st, None).unwrap().read_until(None, 0);
        apply(&mut s, uid, found).unwrap();
        assert!(!can_search_current_folder(s.doc().unwrap()));

        let st = s.doc_mut().unwrap();
        Arc::make_mut(&mut st.doc).edit_nodes_where(
            |n| matches!(&n.kind, NodeKind::Text(_)),
            |n| {
                if let NodeKind::Text(t) = &mut n.kind {
                    t.runs[0].style.font_version = Some("Version 2.000".into());
                }
            },
        );
        assert!(looked_in_current_folder(st));
        assert!(can_search_current_folder(st));
        let found = Search::of(st, None).unwrap().read_until(None, 0);
        apply(&mut s, uid, found).unwrap();
        assert!(!can_search_current_folder(s.doc().unwrap()));
    }

    /// A folder `allowed` with a font in `Fonts/a.ttf`, a font of the same name in `outside/a.ttf`,
    /// read roots that hold only `allowed`, and a search for the font.
    #[cfg(unix)]
    struct Swapped {
        dir: PathBuf,
        path: PathBuf,
        roots: Arc<crate::file_access::AutomationRoots>,
        search: Search,
        _temp: vectorcraft_testkit::TempDir,
    }

    #[cfg(unix)]
    impl Swapped {
        fn new(label: &str, family: &str) -> Self {
            let temp = vectorcraft_testkit::TempDir::new(label);
            let dir = temp.canonicalize().unwrap();
            for (folder, version) in [("allowed/Fonts", "Version 1.000"), ("outside", "Version 2.000")] {
                std::fs::create_dir_all(dir.join(folder)).unwrap();
                let name = (family, "Regular", version, "BesideSwappedSans-Regular");
                std::fs::write(dir.join(folder).join("a.ttf"), vectorcraft_text::test_fonts::named_copy(false, name).unwrap()).unwrap();
            }
            let roots = crate::file_access::AutomationRoots::new(&[&dir.join("allowed")], &[]).unwrap().unwrap();
            let search = Search {
                wanted: vec![WantedFont { family: family.into(), style: "Regular".into(), installed: None }],
                truncated: false,
                versions: vec![BTreeSet::from([None])],
                places: vec![dir.join("allowed/Fonts")],
                rules: None,
            };
            Self { path: dir.join("allowed/Fonts/a.ttf"), dir, roots, search, _temp: temp }
        }

        /// Why the file isn't used when `swap` runs between the check of its path and its opening:
        /// as it is looked at in the folder, and as its faces are read. `reset` runs in between.
        fn refusals(&self, swap: fn(&Path), reset: fn(&Path)) -> [Option<String>; 2] {
            use super::openfont::tests::before_next_open;
            crate::file_access::confine(Some(&self.roots), || {
                let files = AnySize::new(&self.search.wanted, 0);
                assert_eq!(files.items(&self.path), [0]);
                files.bytes.store(0, Ordering::Relaxed);
                let dir = self.dir.clone();
                before_next_open(move || swap(&dir));
                assert_eq!(files.items(&self.path), [0; 0]);
                assert_eq!(files.bytes.load(Ordering::Relaxed), 0);
                let looked = files.failures().pop().map(|(_, why)| why.to_string());
                reset(&self.dir);
                assert_eq!(self.search.faces_of(&self.path, &[0], &mut 0).unwrap().len(), 1);
                let dir = self.dir.clone();
                before_next_open(move || swap(&dir));
                [looked, self.search.faces_of(&self.path, &[0], &mut 0).err()]
            })
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_put_in_place_of_a_checked_font_is_not_read() {
        let swapped = Swapped::new("document-font-link", "Beside Link Swap Sans");
        let swap = |dir: &Path| {
            std::fs::rename(dir.join("allowed/Fonts/a.ttf"), dir.join("kept.ttf")).unwrap();
            std::os::unix::fs::symlink(dir.join("outside/a.ttf"), dir.join("allowed/Fonts/a.ttf")).unwrap();
        };
        let reset = |dir: &Path| std::fs::rename(dir.join("kept.ttf"), dir.join("allowed/Fonts/a.ttf")).unwrap();
        assert_eq!(swapped.refusals(swap, reset).map(Option::unwrap), [fontfiles::NOT_A_FILE; 2]);
    }

    /// Opening a pipe the usual way waits until something writes to it.
    #[cfg(unix)]
    #[test]
    fn a_pipe_put_in_place_of_a_checked_font_does_not_hold_the_search() {
        let swapped = Swapped::new("document-font-pipe", "Beside Pipe Swap Sans");
        let swap = |dir: &Path| {
            let path = dir.join("allowed/Fonts/a.ttf");
            std::fs::rename(&path, dir.join("kept.ttf")).unwrap();
            assert!(std::process::Command::new("mkfifo").arg(&path).status().unwrap().success());
        };
        let reset = |dir: &Path| std::fs::rename(dir.join("kept.ttf"), dir.join("allowed/Fonts/a.ttf")).unwrap();
        assert_eq!(swapped.refusals(swap, reset).map(Option::unwrap), [fontfiles::NOT_A_FILE; 2]);
    }

    /// The file opened is a plain one, so its real path tells that it is outside the read roots.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_folder_replaced_with_a_link_out_of_the_read_roots_gives_no_font() {
        let swapped = Swapped::new("document-font-folder", "Beside Folder Swap Sans");
        let swap = |dir: &Path| {
            std::fs::rename(dir.join("allowed/Fonts"), dir.join("kept")).unwrap();
            std::os::unix::fs::symlink(dir.join("outside"), dir.join("allowed/Fonts")).unwrap();
        };
        let reset = |dir: &Path| {
            std::fs::remove_file(dir.join("allowed/Fonts")).unwrap();
            std::fs::rename(dir.join("kept"), dir.join("allowed/Fonts")).unwrap();
        };
        assert_eq!(swapped.refusals(swap, reset).map(Option::unwrap), [openfont::OUTSIDE; 2]);
    }

    /// The bytes given out are those of the file that was read, not of what is at its path now.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_font_read_outside_the_read_roots_is_not_given_out_once_a_file_inside_takes_its_path() {
        use crate::file_access::confine;

        if !crate::tests::in_own_process(
            "cmd::documentfonts::tests::a_font_read_outside_the_read_roots_is_not_given_out_once_a_file_inside_takes_its_path",
        ) {
            return;
        }
        let swapped = Swapped::new("document-font-given", "Beside Given Sans");
        let (dir, fonts) = (&swapped.dir, swapped.dir.join("allowed/Fonts"));
        std::fs::rename(&fonts, dir.join("kept")).unwrap();
        std::os::unix::fs::symlink(dir.join("outside"), &fonts).unwrap();
        let read = swapped.search.faces_of(&swapped.path, &[0], &mut 0).unwrap();
        let face = read[0].1.clone();
        let mut held = None;
        hold(&mut held, vec![face.clone()]);
        std::fs::remove_file(&fonts).unwrap();
        std::fs::rename(dir.join("kept"), &fonts).unwrap();

        assert!(confine(Some(&swapped.roots), || crate::file_access::check_read(&swapped.path.to_string_lossy())).is_ok());
        assert!(!confine(Some(&swapped.roots), || fontfiles::may_copy(&face)));
        assert!(fontfiles::may_copy(&face));
        let inside = swapped.search.faces_of(&swapped.path, &[0], &mut 0).unwrap();
        assert!(confine(Some(&swapped.roots), || fontfiles::may_copy(&inside[0].1)));
    }

    /// A document's use of the font file at `path` of `swapped`.
    #[cfg(unix)]
    fn use_file(swapped: &Swapped, path: &Path) -> Arc<DocumentFonts> {
        let mut held = None;
        hold(&mut held, vec![swapped.search.faces_of(path, &[0], &mut 0).unwrap()[0].1.clone()]);
        held.unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn a_snapshot_keeps_the_copy_its_caller_may_read_when_that_document_closes() {
        use crate::file_access::confine;

        if !crate::tests::in_own_process("cmd::documentfonts::tests::a_snapshot_keeps_the_copy_its_caller_may_read_when_that_document_closes") {
            return;
        }
        let swapped = Swapped::new("document-font-snapshot", "Beside Snapshot Copy Sans");
        let outside = swapped.dir.join("outside/a.ttf");
        std::fs::copy(&swapped.path, &outside).unwrap();
        // The copy outside the read roots is the first in use.
        let (first, second) = (use_file(&swapped, &outside), use_file(&swapped, &swapped.path));
        let face = FontDb::global().document_faces_of(first.user)[0].clone();
        let mut snapshot = Some(first.clone());
        confine(Some(&swapped.roots), || share_with_snapshot(&mut snapshot, &HashSet::from([face.id()])));
        drop(second);
        assert!(confine(Some(&swapped.roots), || fontfiles::may_copy(&face)));
        drop(snapshot);
        assert!(!confine(Some(&swapped.roots), || fontfiles::may_copy(&face)));
    }

    #[cfg(unix)]
    #[test]
    fn a_closed_documents_copy_inside_the_read_roots_does_not_give_out_anothers_outside() {
        use crate::file_access::confine;

        if !crate::tests::in_own_process(
            "cmd::documentfonts::tests::a_closed_documents_copy_inside_the_read_roots_does_not_give_out_anothers_outside",
        ) {
            return;
        }
        let swapped = Swapped::new("document-font-released", "Beside Released Copy Sans");
        let outside = swapped.dir.join("outside/a.ttf");
        std::fs::copy(&swapped.path, &outside).unwrap();
        let (first, second) = (use_file(&swapped, &swapped.path), use_file(&swapped, &outside));
        let face = FontDb::global().document_faces_of(second.user)[0].clone();
        assert_eq!(face.path(), Some(swapped.path.as_path()), "the documents share the face of the first file");
        assert!(confine(Some(&swapped.roots), || fontfiles::may_copy(&face)));
        drop(first);
        assert!(!confine(Some(&swapped.roots), || fontfiles::may_copy(&face)));
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_entries_leave_the_folder_search_incomplete() {
        use std::os::unix::fs::PermissionsExt;

        let dir = vectorcraft_testkit::TempDir::new("document-font-unreadable");
        let locked = dir.join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let search = Search {
            wanted: vec![WantedFont { family: "Beside Unreadable Sans".into(), style: "Regular".into(), installed: None }],
            truncated: false,
            versions: vec![BTreeSet::from([None])],
            places: vec![dir.to_path_buf()],
            rules: None,
        };
        let enforced = std::fs::read_dir(&locked).is_err();
        let found = search.read_until(None, 0);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        if enforced {
            assert!(found.looked.is_none());
            assert_eq!(found.notes, ["unreadable entries in the document's Fonts folder: 1"]);
        } else {
            assert_eq!(found.looked.as_ref().map(|looked| looked.folder.as_path()), Some(dir.to_path_buf().as_path()));
        }
    }

    /// A subfolder below the depth limit isn't searched, and a note says that the search was cut
    /// short. A hidden one is left out at any depth, which leaves the search complete.
    #[test]
    fn a_subfolder_too_deep_to_search_leaves_the_search_incomplete() {
        let dir = vectorcraft_testkit::TempDir::new("document-font-depth");
        let deepest = (0..LIMITS.depth).fold(dir.to_path_buf(), |folder, _| folder.join("sub"));
        std::fs::create_dir_all(deepest.join(".hidden")).unwrap();
        let search = Search {
            wanted: vec![WantedFont { family: "Beside Deep Sans".into(), style: "Regular".into(), installed: None }],
            truncated: false,
            versions: vec![BTreeSet::from([None])],
            places: vec![dir.to_path_buf()],
            rules: None,
        };
        let whole = search.read_until(None, 0);
        assert!(whole.looked.is_some() && whole.notes.is_empty(), "{:?}", whole.notes);

        std::fs::create_dir(deepest.join("sub")).unwrap();
        let cut = search.read_until(None, 0);
        assert!(cut.looked.is_none());
        assert_eq!(cut.notes, [CUT_SHORT]);
    }

    #[test]
    fn a_canceled_search_discards_notes_even_with_no_folders_left() {
        use vectorcraft_doc::cancel::{CancelToken, scope};

        let search = Search { wanted: vec![], truncated: true, versions: vec![], places: vec![], rules: None };
        let token = CancelToken::new();
        token.cancel();
        let found = scope(&token, None, || search.read_until(None, 0));
        assert!(found.notes.is_empty() && found.faces.is_empty() && found.looked.is_none());
    }

    #[test]
    fn a_read_past_its_deadline_says_that_it_was_cut_short() {
        let dir = vectorcraft_testkit::TempDir::new("document-font-deadline");
        let name = ("Beside Deadline Sans", "Regular", "Version 1.000", "BesideDeadlineSans-Regular");
        std::fs::write(dir.join("a.ttf"), vectorcraft_text::test_fonts::named_copy(false, name).unwrap()).unwrap();
        let search = Search {
            wanted: vec![WantedFont { family: name.0.into(), style: name.1.into(), installed: None }],
            truncated: false,
            versions: vec![BTreeSet::from([None])],
            places: vec![dir.to_path_buf()],
            rules: None,
        };
        let late = search.read_until(Some(Instant::now()), 0);
        assert_eq!((late.faces.len(), late.notes), (0, vec![CUT_SHORT.to_string()]));
        assert!(late.looked.is_none());
        let whole = search.read_until(None, 0);
        assert_eq!((whole.faces.len(), whole.notes), (1, vec![]));
        assert_eq!(whole.looked.as_ref().map(|looked| looked.folder.as_path()), Some(dir.to_path_buf().as_path()));
    }

    #[test]
    fn a_matching_file_over_the_remaining_read_limit_leaves_the_search_incomplete() {
        let dir = vectorcraft_testkit::TempDir::new("document-font-read-limit");
        let path = dir.join("a.ttf");
        let name = ("Beside Read Limit Sans", "Regular", "Version 1.000", "BesideReadLimitSans-Regular");
        std::fs::write(&path, vectorcraft_text::test_fonts::named_copy(false, name).unwrap()).unwrap();
        std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(WantedFonts::SEARCH_READ + 1).unwrap();
        let search = Search {
            wanted: vec![WantedFont { family: name.0.into(), style: name.1.into(), installed: None }],
            truncated: false,
            versions: vec![BTreeSet::from([None])],
            places: vec![dir.to_path_buf()],
            rules: None,
        };
        let found = search.read_until(None, MAX_READ_BYTES - LOOK_BYTES);
        let note = format!("a.ttf wasn't loaded: {TOO_MUCH}");
        assert!(found.notes.iter().any(|warning| warning.ends_with(&note)), "{:?}", found.notes);
        assert!(found.looked.is_none());
    }

    // test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
    #[cfg(target_os = "macos")]
    #[test]
    fn an_oversized_resource_fork_costs_no_bytes_to_scan() {
        let dir = vectorcraft_testkit::TempDir::new("document-font-fork");
        let path = dir.join("Suitcase");
        std::fs::write(&path, b"").unwrap();
        std::fs::write(path.join("..namedfork/rsrc"), [0u8; 2]).unwrap();
        let search = Search { wanted: vec![], truncated: false, versions: vec![], places: vec![dir.to_path_buf()], rules: None };
        let mut bytes = MAX_READ_BYTES - 1;
        assert_eq!(search.faces_of(&path, &[], &mut bytes).err().as_deref(), Some(TOO_MUCH));
        assert_eq!(bytes, MAX_READ_BYTES + 1);

        std::fs::write(path.join("..namedfork/rsrc"), vec![0u8; WantedFonts::SEARCH_READ as usize + 1]).unwrap();
        let visitor = AnySize::new(&[], 0);
        assert!(visitor.items(&path).is_empty());
        assert_eq!(visitor.failures().as_slice(), &[(path, TOO_LARGE_TO_SEARCH)]);
        assert_eq!(visitor.bytes.load(Ordering::Relaxed), 0);
    }
}
