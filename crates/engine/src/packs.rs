//! Language packs (#4936, RFC-0011): the spelling dictionary, hyphenation patterns and licence
//! texts of a language other than English, published by storytold/craft-i18n and installed into the
//! Craft apps' shared font store (craft-libs `craft-font-store`, item kind `language-pack`), where
//! craft-proof reads them (`craft_proof::packs`). A pack installed by another Craft app is used
//! here too, since the apps share the store.
//!
//! The store downloads only while its download setting is on, which only the person using an app
//! turns on, with their own click. Nothing here turns it on: [`use_font_store`] opens the store as
//! an agent's, so `proof.installPack` from the CLI, MCP or a script installs only after the person
//! allowed downloads.
//!
//! The packs state is the process's, like craft-proof's: one backend ([`set_backend`]), one list of
//! installs running and one error per locale. In the desktop app installs run on a thread of their
//! own ([`run_in_background`]) and [`crate::Session::poll_language_packs`] lays out the documents
//! again when one ends; elsewhere they return once installed.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::Duration;

pub use craft_font_store::Cancel;
use vectorcraft_text::hyphen;

/// One pack the pack index lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pack {
    /// Lowercase BCP 47 tag (`nl`, `pt-br`), also the installed pack's folder name.
    pub locale: String,
    /// The language's own name (`Nederlands`).
    pub name: String,
    /// The download's size in bytes.
    pub size: u64,
    /// SPDX licence expression of the pack's data.
    pub licence: String,
    /// The licence class: `Embeddable` or `Download-only`.
    pub class: String,
    /// Whether it has a spelling dictionary.
    pub spelling: bool,
    /// Whether it has hyphenation patterns.
    pub hyphenation: bool,
}

impl Pack {
    /// Whether type in its language breaks at its hyphenation patterns once it is installed.
    pub fn hyphenates(&self) -> bool {
        self.hyphenation && hyphen::language_reads_pack_patterns(Some(&self.locale))
    }
}

/// Where packs come from and go to: the font store ([`use_font_store`]), or a stand-in in tests.
pub trait Backend: Send + Sync {
    /// The installed-packs folder craft-proof reads.
    fn packs_dir(&self) -> PathBuf;
    /// Whether the person allowed downloads.
    fn downloads_on(&self) -> bool;
    /// The packs of the index fetched last, with no request; empty before the first fetch.
    fn cached_index(&self) -> Vec<Pack>;
    /// Fetches the pinned pack index (needs downloads on).
    fn fetch_index(&self, cancel: &Cancel) -> Result<Vec<Pack>, String>;
    /// Downloads, checks and installs the pack for `locale`, which the index lists (needs downloads
    /// on), calling `progress(done, total)` in bytes.
    fn install(&self, locale: &str, cancel: &Cancel, progress: &mut dyn FnMut(u64, u64)) -> Result<(), String>;
    /// Removes the installed pack for `locale`.
    fn remove(&self, locale: &str) -> Result<(), String>;
    /// The test index used instead of the pinned one (`CRAFT_LANGUAGE_PACK_INDEX`), if any.
    fn index_override(&self) -> Option<String> {
        None
    }
    /// Turns downloading on. Only from the person's own click in the app (an Install or Refresh
    /// button, [`enable_downloads`]): no command calls it.
    fn enable_downloads(&self) -> Result<(), String> {
        Err(not_allowed())
    }
}

/// An install running.
struct Job {
    done: u64,
    total: u64,
    cancel: Cancel,
}

#[derive(Default)]
struct Jobs {
    installing: BTreeMap<String, Job>,
    /// A fetch of the index running.
    refreshing: Option<Cancel>,
    /// The last failure of each locale's install or removal, and of the index fetch (key `""`).
    errors: BTreeMap<String, String>,
}

impl Jobs {
    /// Whether an install or an index fetch is running.
    fn busy(&self) -> bool {
        !self.installing.is_empty() || self.refreshing.is_some()
    }
}

static BACKEND: RwLock<Option<Arc<dyn Backend>>> = RwLock::new(None);
static JOBS: Mutex<Jobs> = Mutex::new(Jobs { installing: BTreeMap::new(), refreshing: None, errors: BTreeMap::new() });
/// Notified each time an install or an index fetch ends ([`wait_until_idle`]).
static ENDED: Condvar = Condvar::new();
static BACKGROUND: AtomicBool = AtomicBool::new(false);
/// Goes up each time the installed packs change.
static GENERATION: AtomicU64 = AtomicU64::new(0);
/// Goes up each time a fetch of the index ends, done or failed ([`index_generation`]).
static INDEX_GENERATION: AtomicU64 = AtomicU64::new(0);

fn jobs() -> MutexGuard<'static, Jobs> {
    JOBS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Use `backend` for packs (`None`: none), and have craft-proof read its installed packs.
pub fn set_backend(backend: Option<Arc<dyn Backend>>) {
    let dir = backend.as_ref().map(|b| b.packs_dir());
    *BACKEND.write().unwrap_or_else(PoisonError::into_inner) = backend;
    changed(|| craft_proof::packs::set_packs_dir(dir));
}

/// The backend [`set_backend`] set.
pub fn backend() -> Option<Arc<dyn Backend>> {
    BACKEND.read().unwrap_or_else(PoisonError::into_inner).clone()
}

/// Use the Craft apps' shared font store for packs, as an agent's store (it can't turn downloads
/// on): the desktop app and `vectorcraft-cli` call it at startup. Without a per-user folder there
/// are no packs.
pub fn use_font_store() {
    let env = craft_font_catalog::FontEnv::from_process();
    set_backend(craft_font_store::FontStore::for_agent(&env).map(|store| Arc::new(FontStoreBackend::new(store)) as Arc<dyn Backend>));
}

/// Run installs and index fetches on a thread of their own (the desktop app, so its window keeps
/// working) instead of returning once they are done.
pub fn run_in_background(on: bool) {
    BACKGROUND.store(on, Ordering::Relaxed);
}

/// Whether installs run on a thread of their own ([`run_in_background`]).
pub(crate) fn runs_in_background() -> bool {
    BACKGROUND.load(Ordering::Relaxed)
}

/// Goes up each time the installed packs change ([`crate::Session::poll_language_packs`]).
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

/// Goes up each time a fetch of the index ends, done or failed: what [`available`] lists may have changed (a window
/// that keeps the list keys it on this).
pub fn index_generation() -> u64 {
    INDEX_GENERATION.load(Ordering::Relaxed)
}

/// `r`, a fetch of the index that ended, counted in [`index_generation`].
fn fetched<T>(r: T) -> T {
    INDEX_GENERATION.fetch_add(1, Ordering::Relaxed);
    r
}

/// Runs `read`, which has craft-proof read the packs folder again: spelling and hyphenation in its
/// languages change, and what was laid out before is laid out again. Type measured before may break
/// its lines elsewhere, so it is measured again as after a change of the fonts
/// ([`crate::Session::poll_fonts`]).
fn changed(read: impl FnOnce()) {
    hyphen::change_language_packs(read);
    GENERATION.fetch_add(1, Ordering::Relaxed);
    crate::cmd::fonts::packs_changed();
}

/// Whether an install or an index fetch is running.
pub fn busy() -> bool {
    jobs().busy()
}

/// Waits until no install or index fetch runs, for at most `limit` → whether none runs.
pub fn wait_until_idle(limit: Duration) -> bool {
    let (j, _) = ENDED.wait_timeout_while(jobs(), limit, |j| j.busy()).unwrap_or_else(PoisonError::into_inner);
    !j.busy()
}

/// `raw` as a pack locale: trimmed, lower case, `_` read as `-` (`pt_BR` is `pt-br`); a language
/// tag of letters and digits, at most 35 bytes, in parts of at most 8.
pub fn parse_locale(raw: &str) -> Result<String, String> {
    let l = raw.trim().to_ascii_lowercase().replace('_', "-");
    let ok = !l.is_empty()
        && l.len() <= 35
        && l.split('-').all(|p| !p.is_empty() && p.len() <= 8 && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()));
    if ok { Ok(l) } else { Err(format!("{:?} is not a language tag like nl or pt-br", raw.chars().take(40).collect::<String>())) }
}

fn no_backend() -> String {
    "Language packs aren't available: there is no font store folder for this user".into()
}

fn downloads_off() -> String {
    "downloading is turned off; only the person using a Craft app can turn it on, by installing a Language pack there".into()
}

fn not_allowed() -> String {
    "only the person using the app can turn on downloading, with their own click".into()
}

/// Turns the font store's downloading on, for every Craft app. The app calls it only for the
/// person's own click on Install or Refresh (never for input the control channel injected), and no
/// command calls it (RFC-0011): an agent can install once the person has turned it on.
pub fn enable_downloads() -> Result<(), String> {
    backend().ok_or_else(no_backend)?.enable_downloads()
}

/// An installed pack, as spelling and hyphenation read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    /// The pack's locale (`nl`).
    pub locale: String,
    /// The language's own name, from the pack.
    pub name: String,
    /// SPDX licence expression of the pack's data.
    pub licence: String,
}

/// The packs installed in the store (by this app or another), the ones spelling and hyphenation use.
pub fn installed() -> Vec<Installed> {
    craft_proof::packs::installed().into_iter().map(|i| Installed { locale: i.locale, name: i.name, licence: i.licence }).collect()
}

/// The packs the index fetched last lists.
pub fn available() -> Vec<Pack> {
    backend().map(|b| b.cached_index()).unwrap_or_default()
}

/// What `proof.packs` reports about the jobs.
pub struct Status {
    /// The installs running, as (locale, bytes done, bytes in all).
    pub installing: Vec<(String, u64, u64)>,
    /// Whether the index is being fetched.
    pub refreshing: bool,
    /// The last error of each locale (`""`: the index fetch).
    pub errors: BTreeMap<String, String>,
}

/// The jobs running and the last errors.
pub fn status() -> Status {
    let j = jobs();
    Status {
        installing: j.installing.iter().map(|(l, job)| (l.clone(), job.done, job.total)).collect(),
        refreshing: j.refreshing.is_some(),
        errors: j.errors.clone(),
    }
}

/// What an install or a fetch did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Done.
    Done,
    /// Running in the background ([`run_in_background`]).
    Started,
}

/// Runs `job` on a thread of its own in the background, else here and gives its own result (never
/// another call's, which the shared errors also hold). `undo` takes the job's entry back when its
/// thread can't start.
fn run(job: impl FnOnce() -> Result<(), String> + Send + 'static, undo: impl FnOnce()) -> Result<Outcome, String> {
    if !BACKGROUND.load(Ordering::Relaxed) {
        return job().map(|()| Outcome::Done);
    }
    match std::thread::Builder::new().name("language-pack".into()).spawn(move || {
        // The result is kept in the shared errors for `proof.packs`.
        let _ = job();
    }) {
        Ok(_) => Ok(Outcome::Started),
        Err(e) => {
            undo();
            Err(format!("couldn't start the download: {e}"))
        }
    }
}

/// Fetches the pinned pack index again. Needs downloads on.
pub fn refresh() -> Result<Outcome, String> {
    let b = backend().ok_or_else(no_backend)?;
    if !b.downloads_on() {
        return Err(downloads_off());
    }
    let cancel = {
        let mut j = jobs();
        if j.refreshing.is_some() {
            return Ok(Outcome::Started);
        }
        let cancel = Cancel::new();
        j.refreshing = Some(cancel.clone());
        j.errors.remove("");
        cancel
    };
    run(
        move || {
            let r = b.fetch_index(&cancel).map(|_| ());
            INDEX_GENERATION.fetch_add(1, Ordering::Relaxed);
            let mut j = jobs();
            j.refreshing = None;
            if let Err(e) = &r {
                j.errors.insert(String::new(), e.clone());
            }
            ENDED.notify_all();
            r
        },
        || {
            jobs().refreshing = None;
            ENDED.notify_all();
        },
    )
}

/// Installs the pack for `locale` (fetching the index first when it doesn't list it). Needs
/// downloads on. Spelling in that language uses it once it is installed, and so does hyphenation
/// where [`Pack::hyphenates`] says so.
pub fn install(locale: &str) -> Result<Outcome, String> {
    let b = backend().ok_or_else(no_backend)?;
    if !b.downloads_on() {
        return Err(downloads_off());
    }
    let locale = locale.to_string();
    let cancel = {
        let mut j = jobs();
        if j.installing.contains_key(&locale) {
            return Ok(Outcome::Started);
        }
        let cancel = Cancel::new();
        j.installing.insert(locale.clone(), Job { done: 0, total: 0, cancel: cancel.clone() });
        j.errors.remove(&locale);
        cancel
    };
    let l = locale.clone();
    run(
        move || {
            let r = install_now(&*b, &l, &cancel);
            // craft-proof reads the new pack before the job ends, so a caller that sees no
            // install running sees the pack installed (`proof.packs`, `busy`).
            if r.is_ok() {
                changed(craft_proof::packs::reload);
            }
            let mut j = jobs();
            j.installing.remove(&l);
            if let Err(e) = &r {
                j.errors.insert(l, e.clone());
            }
            ENDED.notify_all();
            r
        },
        || {
            jobs().installing.remove(&locale);
            ENDED.notify_all();
        },
    )
}

fn install_now(b: &dyn Backend, locale: &str, cancel: &Cancel) -> Result<(), String> {
    let listed = |packs: &[Pack]| packs.iter().any(|p| p.locale == locale);
    if !listed(&b.cached_index()) && !listed(&fetched(b.fetch_index(cancel))?) {
        return Err(format!("there is no Language pack for {locale}"));
    }
    b.install(locale, cancel, &mut |done, total| {
        if let Some(job) = jobs().installing.get_mut(locale) {
            (job.done, job.total) = (done, total);
        }
    })
}

/// Stops the install of `locale` (or the index fetch, for `""`) if one is running.
pub fn cancel(locale: &str) {
    let j = jobs();
    let c = if locale.is_empty() { j.refreshing.as_ref() } else { j.installing.get(locale).map(|job| &job.cancel) };
    if let Some(c) = c {
        c.cancel();
    }
}

/// Removes the installed pack for `locale`; not while it is installing.
pub fn remove(locale: &str) -> Result<(), String> {
    let b = backend().ok_or_else(no_backend)?;
    if jobs().installing.contains_key(locale) {
        return Err(format!("the {locale} pack is still installing"));
    }
    let r = b.remove(locale);
    changed(craft_proof::packs::reload);
    let mut j = jobs();
    match &r {
        Ok(()) => j.errors.remove(locale),
        Err(e) => j.errors.insert(locale.to_string(), e.clone()),
    };
    r
}

/// Most languages [`missing`] reports for one document.
const MAX_MISSING: usize = 16;

/// A language the document's type is in that has no spelling dictionary yet, or only the pack of another
/// region: what the missing-pack bar offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Missing {
    /// The type's language tag (`hi`, `sr-Latn`).
    pub tag: String,
    /// The pack the index lists for it; `None` before the index is first fetched, when whether
    /// there is one isn't known yet.
    pub pack: Option<Pack>,
    /// Whether hyphenation needs the pack too ([`needs_pack_to_hyphenate`]), not only spelling.
    pub hyphenation: bool,
    /// Whether an installed pack spells the type now, which `pack` matches better and would replace.
    pub replaces_pack: bool,
}

/// Whether type in the language `tag` hyphenates only once a Language pack is installed: it has
/// no break points of its own in this build, and `pack` gives it some. With no `pack`, before the
/// index is first fetched, that is only known of the languages whose pack is known to have patterns.
pub fn needs_pack_to_hyphenate(tag: &str, pack: Option<&Pack>) -> bool {
    // The type's tag decides: `spa` breaks at the patterns of the `es` pack, and `es` at the bundled ones.
    let from_pack = |p: &Pack| p.hyphenation && hyphen::language_reads_pack_patterns(Some(tag));
    !hyphen::language_has_patterns(Some(tag)) && pack.map_or_else(|| hyphen::language_pack_has_patterns(Some(tag)), from_pack)
}

/// Where the installed languages read their spelling from now.
struct SpelledFrom {
    installed: Vec<craft_proof::packs::InstalledPack>,
    /// The dictionary of each language that is not read as a pack's locale, looked up on first use: the
    /// lookup reads the dictionary folders of every one of them.
    built_in: OnceCell<Vec<(craft_proof::ProofLang, Option<PathBuf>)>>,
}

impl SpelledFrom {
    fn now() -> Self {
        SpelledFrom { installed: craft_proof::packs::installed(), built_in: OnceCell::new() }
    }

    /// The locale of the installed pack that `lang` is spelled from; `None` when its dictionary is
    /// the system's or built in.
    fn pack_of(&self, lang: craft_proof::ProofLang) -> Option<&str> {
        let file = craft_proof::pack_dictionary_file(lang).or_else(|| {
            let files = self.built_in.get_or_init(craft_proof::installed_dictionaries);
            files.iter().find(|(l, _)| *l == lang).and_then(|(_, file)| file.clone())
        })?;
        self.installed.iter().find(|p| Some(p.path.as_path()) == file.parent()).map(|p| p.locale.as_str())
    }

    /// The pack of `index` for type tagged `tag` that names a region and is spelled from the installed
    /// pack of another one: the best of its [`pack_locales`] that would spell it once installed. `None`
    /// where none would, and where the pack in use is a better match for the tag (`de-at` for `de-AT`,
    /// though craft-proof reads `de` before it). Spain's `es` and Germany's `de` are offered only for the types
    /// that craft-proof looks for them by name to spell, so `es-PE` spelled from `es-co` is not offered `es`.
    /// Plain Portuguese is spelled from either pack, so it has none.
    fn region_pack<'a>(&self, tag: &str, index: &'a [Pack]) -> Option<&'a Pack> {
        let locale = tag.trim().split(['.', '@']).next().unwrap_or("");
        if region_of(locale).is_none() || is_plain_portuguese(tag) {
            return None;
        }
        let lang = craft_proof::ProofLang::from_tag(Some(tag));
        let named = read_first(lang);
        let suits = |p: &&Pack| {
            let region = pack_region(&p.locale);
            region == p.locale || named.iter().any(|n| n == region)
        };
        let lists = |locale: &String| index.iter().find(|p| p.spelling && p.locale == *locale).filter(suits);
        let not_installed = |p: &&Pack| !self.installed.iter().any(|i| i.locale == p.locale);
        let read_before = |p: &Pack, other: &str| read_rank(&named, &p.locale) < read_rank(&named, other);
        // Only an installed pack of the language that is read later can be the one to replace.
        let language = |locale: &str| locale.split('-').next().map(str::to_string);
        let replaces_one = |p: &&Pack| self.installed.iter().any(|i| language(&i.locale) == language(&p.locale) && read_before(p, &i.locale));
        let locales = pack_locales(tag);
        if !locales.iter().filter_map(lists).filter(not_installed).any(|p| replaces_one(&p)) {
            return None;
        }
        let used = self.pack_of(lang)?;
        let better = locales.iter().take_while(|locale| locale.as_str() != used);
        better.filter_map(lists).filter(not_installed).find(|p| read_before(p, used))
    }
}

/// The pack locales that craft-proof looks for by name to spell `lang`, best first. It reads the
/// language's other packs after them, in the order of their locales.
fn read_first(lang: craft_proof::ProofLang) -> Vec<String> {
    use craft_proof::ProofLang;

    let locales: &[&str] = match lang {
        ProofLang::Pack(_) => return pack_candidates(&lang.tag()),
        ProofLang::De => &["de-de"],
        ProofLang::Es => &["es-es"],
        ProofLang::EsMx => &["es-mx", "es-419"],
        ProofLang::Es419 => &["es-419", "es-us", "es-mx", "es-ar"],
        ProofLang::EsUy => &["es-uy", "es-ar", "es-419"],
        ProofLang::Pt => &["pt-br", "pt"],
        ProofLang::It => &["it-it", "it-ch", "it"],
        ProofLang::Pl => &["pl-pl", "pl"],
        ProofLang::Bg => &["bg-bg", "bg"],
        ProofLang::Hr => &["hr-hr", "hr"],
        ProofLang::Tr => &["tr-tr", "tr"],
        ProofLang::Ru => &["ru-ru", "ru"],
        ProofLang::Cs => &["cs-cz", "cs"],
        ProofLang::Id => &["id-id", "id"],
        ProofLang::Gu => &["gu-in", "gu"],
        ProofLang::Hi => &["hi-in", "hi"],
        ProofLang::En | ProofLang::EnGb | ProofLang::EnAu | ProofLang::EnCa | ProofLang::Other => &[],
    };
    locales.iter().map(ToString::to_string).collect()
}

/// The locale that the pack `locale` stands for: the packs `es` and `de` are Spain's and Germany's.
fn pack_region(locale: &str) -> &str {
    match locale {
        "es" => "es-es",
        "de" => "de-de",
        other => other,
    }
}

/// Where the pack `locale` stands in the order craft-proof reads packs in, after the `named` ones of
/// [`read_first`].
fn read_rank<'a>(named: &[String], locale: &'a str) -> (usize, &'a str) {
    let region = pack_region(locale);
    (named.iter().position(|n| n == region).unwrap_or(named.len()), locale)
}

/// Of the language tags `tags` (a document's type's, in order, repeats allowed), those with no
/// dictionary: each with the pack the index lists for it, or, before the index is first fetched,
/// with none. A tag that names a region and is spelled from the installed pack of another region is
/// listed too, with a pack the index lists for its own that would replace it (`pt-PT` while only
/// `pt-br` is installed).
/// A language the fetched index has no pack for is left out, and so is any language
/// while there is no store to install into ([`crate::cmd::packs::missing`] reads the tags). At most
/// [`MAX_MISSING`] are listed. When plain Portuguese is one of them, a region of Portuguese that comes
/// after the last is listed too, and the plain one makes room.
pub fn missing_of<'a>(tags: impl IntoIterator<Item = &'a str>) -> Vec<Missing> {
    if backend().is_none() {
        return Vec::new();
    }
    let index = available();
    let spelled_from = SpelledFrom::now();
    let mut out: Vec<Missing> = Vec::new();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for tag in tags {
        // A full list is read on only for the region that goes before plain Portuguese.
        if out.len() >= MAX_MISSING && !names_portuguese_region(tag) {
            continue;
        }
        if !seen.insert(tag) {
            continue;
        }
        // English spells from built-in data; a tag that is no language (`und`, `zxx`) has none.
        let lang = craft_proof::ProofLang::from_tag(Some(tag));
        if lang == craft_proof::ProofLang::Other || lang.is_english() {
            continue;
        }
        let missing = craft_proof::missing_dictionary(Some(tag)).is_some();
        let found = if missing { pack_for_tag(tag, &index) } else { spelled_from.region_pack(tag, &index) };
        let pack = found.cloned();
        if pack.is_none() && !(missing && index.is_empty()) {
            continue;
        }
        // Two tags of one pack (`nl`, `nl-BE`) offer it once.
        if pack.is_some()
            && let Some(at) = out.iter().position(|m| m.pack == pack)
        {
            if is_plain_portuguese(tag) || !out.get(at).is_some_and(|m| is_plain_portuguese(&m.tag)) {
                continue;
            }
            // The offer for `pt` becomes the one for `pt-BR`, after the regions that come before it.
            out.remove(at);
        }
        let hyphenation = needs_pack_to_hyphenate(tag, pack.as_ref());
        out.push(Missing { tag: tag.to_string(), pack, hyphenation, replaces_pack: !missing });
        // Once this many keep their place, no later tag changes the list.
        if out.iter().filter(|m| !is_plain_portuguese(&m.tag)).count() >= MAX_MISSING {
            break;
        }
    }
    regions_before_plain_portuguese(&mut out);
    out.truncate(MAX_MISSING);
    out
}

/// Whether `tag` is Portuguese that names neither Brazil nor a region that writes as Portugal does.
/// A POSIX tail (`pt.UTF-8`, `pt@br`) names no region.
fn is_plain_portuguese(tag: &str) -> bool {
    let locale = tag.trim().split(['.', '@']).next().unwrap_or("");
    craft_proof::ProofLang::from_tag(Some(tag)) == craft_proof::ProofLang::Pt && region_of(locale).is_none_or(|r| !r.eq_ignore_ascii_case("br"))
}

/// Whether `tag` is Portuguese of Brazil or of a region that writes as Portugal does.
fn names_portuguese_region(tag: &str) -> bool {
    let primary = tag.trim().split(['-', '_', '.', '@']).next().unwrap_or("");
    (primary.eq_ignore_ascii_case("pt") || primary.eq_ignore_ascii_case("por")) && !is_plain_portuguese(tag)
}

/// Moves the offers for plain Portuguese behind those for Portuguese of a region. Either pack serves
/// plain Portuguese, so the one installed for the region ends both offers.
fn regions_before_plain_portuguese(offers: &mut [Missing]) {
    let last = offers.iter().rposition(|m| names_portuguese_region(&m.tag));
    if let Some(up_to_region) = last.and_then(|last| offers.get_mut(..=last)) {
        up_to_region.sort_by_key(|m| is_plain_portuguese(&m.tag));
    }
}

/// The pack that spell-checks a language tag: the whole tag's (`pt-pt`), else each shorter prefix's
/// (`sr-latn` for `sr-Latn-RS`, `nl` for `nl-NL`), the first `packs` lists. A variant after the
/// region is tried without the region before the region alone (`ca-ES-valencia` is the
/// `ca-valencia` pack's). A tag in its language's default script
/// ([`vectorcraft_doc::setup::default_script`]) tries the same fallbacks without the script after
/// the ones with it (`sa-deva-in`, `sa-deva`, `sa-in`, `sa`). A tag in another script keeps it
/// (`ks-Deva-IN` tries `ks-deva-in` and `ks-deva`), and one without a script tries the default one
/// last (`sr-cyrl` for `sr`). With no known default, the usual prefixes apply. An extended language
/// before the script is left out after the prefixes with it (`zh-yue-Hant-HK` tries `zh-yue-hant-hk`,
/// `zh-yue-hant`, `zh-hant-hk` and `zh-hant`).
/// `None` for English and for a tag no pack with a dictionary is for.
pub fn pack_for_tag<'a>(tag: &str, packs: &'a [Pack]) -> Option<&'a Pack> {
    pack_locales(tag).iter().find_map(|c| packs.iter().find(|p| p.spelling && &p.locale == c))
}

/// The pack locales [`pack_for_tag`] tries for `tag`, best first: its [`pack_candidates`], and the
/// locale that craft-proof reads the tag as, whose pack it spells and hyphenates the type with. That
/// is `pt-br` for Portuguese with no region (`pt`; `pt-pt` where that is not listed), `pt-pt` for the
/// regions that write as Portugal does (`pt-AO`), `de-ch` for Liechtenstein (`de-LI`) and the tag with
/// the two-letter code for a language named with three (`es-mx` for `spa-MX`). None for English.
fn pack_locales(tag: &str) -> Vec<String> {
    use craft_proof::ProofLang;

    let mut out = pack_candidates(tag);
    let Some(whole) = out.first().cloned() else { return out };
    let lang = ProofLang::from_tag(Some(&whole));
    if lang.is_english() {
        return Vec::new();
    }
    if matches!(lang, ProofLang::Pack(_)) {
        // The locales of the tag that craft-proof reads it as (`sv-se` and `sv` for `swe-SE`) come before
        // the one of the language alone.
        let mut read_as = pack_candidates(&lang.tag());
        read_as.retain(|locale| !out.contains(locale));
        out.splice(1..1, read_as);
        return out;
    }
    // An encoding or a modifier (`de_AT.UTF-8`) is no part of a pack's locale.
    let locale = whole.split(['.', '@']).next().unwrap_or("");
    if locale != whole {
        out = pack_candidates(locale);
    }
    let code = lang.code();
    let (primary, rest) = locale.split_at(locale.find('-').unwrap_or(locale.len()));
    if !code.is_empty() && primary != code {
        out.extend(pack_candidates(&format!("{code}{rest}")));
    }
    // The locales of the tag's region or variant come before those of its script or language alone, under both codes.
    let general = |c: &String| region_of(c).is_none() && !names_variant(c);
    out.sort_by_key(general);
    // The region counts wherever the tag has it, also after a script (`es-Latn-MX`), and after the variant
    // (`es-latn-tradnl` for `es-Latn-AR-tradnl`).
    if let Some(regional) = region_of(locale).map(|region| format!("{code}-{region}")).filter(|r| !out.contains(r)) {
        let at = out.iter().position(general).unwrap_or(out.len());
        out.insert(at, regional);
    }
    if lang == ProofLang::Pt {
        out.push("pt-br".to_string());
        // Portugal's pack serves plain Portuguese too, so it is offered where Brazil's is not listed.
        if is_plain_portuguese(locale) {
            out.push("pt-pt".to_string());
        }
    }
    out
}

/// The region that a tag without its POSIX tail names: the first region subtag after the language and
/// before a singleton (`x` for private use, `u` and the other extensions).
fn region_of(locale: &str) -> Option<&str> {
    locale.split(['-', '_']).skip(1).take_while(|subtag| subtag.len() != 1).find(|subtag| is_region(subtag))
}

/// Whether a tag without its POSIX tail names a variant (`valencia`, `1996`) before a singleton: a subtag of five or
/// more characters, or of four that start with a digit.
fn names_variant(locale: &str) -> bool {
    let is_variant = |s: &str| s.len() > 4 || (s.len() == 4 && s.starts_with(|c: char| c.is_ascii_digit()));
    locale.split(['-', '_']).skip(1).take_while(|subtag| subtag.len() != 1).any(is_variant)
}

/// Whether `subtag`, after a tag's language (and script), is a region: two letters or three digits.
fn is_region(subtag: &str) -> bool {
    (subtag.len() == 2 && subtag.bytes().all(|b| b.is_ascii_alphabetic())) || (subtag.len() == 3 && subtag.bytes().all(|b| b.is_ascii_digit()))
}

/// The pack locales that the subtags of `tag` name, best first.
fn pack_candidates(tag: &str) -> Vec<String> {
    // A tag is a handful of short subtags; anything longer is junk and only its start is read.
    let tag: String = tag.trim().chars().take(64).collect::<String>().replace('_', "-").to_ascii_lowercase();
    let mut parts: Vec<&str> = tag.split('-').collect();
    let base = parts.first().copied().unwrap_or("");
    if base.is_empty() || base == "en" {
        return Vec::new();
    }
    let script = vectorcraft_doc::setup::script_index(&parts);
    let default_script = vectorcraft_doc::setup::default_script(base);
    let mut out: Vec<String> = Vec::new();
    let mut add_prefixes = |parts: &[&str], min_len: usize| {
        for n in (min_len..=parts.len()).rev() {
            let prefix = parts.get(..n).unwrap_or_default();
            // The prefix, then without its regions: the variant's pack before the region alone.
            let stripped: Vec<&str> = prefix.iter().enumerate().filter(|(i, p)| *i == 0 || !is_region(p)).map(|(_, p)| *p).collect();
            for c in [prefix.join("-"), stripped.join("-")] {
                if !out.contains(&c) {
                    out.push(c);
                }
            }
        }
    };
    match (script, default_script) {
        (Some(at), Some(default)) => {
            add_prefixes(&parts, at + 1);
            // The language and the script without the extended language between them.
            let plain: Vec<&str> = std::iter::once(base).chain(parts.iter().skip(at).copied()).collect();
            add_prefixes(&plain, 2);
            if parts.get(at) == Some(&default) {
                parts.remove(at);
                add_prefixes(&parts, 1);
            }
        }
        (None, Some(default)) => {
            add_prefixes(&parts, 1);
            out.push(format!("{base}-{default}"));
        }
        (_, None) => add_prefixes(&parts, 1),
    }
    out
}

/// The pack index this build trusts: craft-i18n's Language pack release `language-packs-2` (75
/// packs), pinned by the sha256 of its `index.json`. The font store reads
/// `CRAFT_LANGUAGE_PACK_INDEX` itself, to try packs from a test index (testing only).
pub const PACK_INDEX: craft_font_store::PackIndexPin = craft_font_store::PackIndexPin {
    url: "https://github.com/storytold/craft-i18n/releases/download/language-packs-2/index.json",
    sha256: "b35c7aef0591177f18233b551da16035dcd615549ff874e169ffd19f16fea74b",
};

/// The font store as the packs [`Backend`].
struct FontStoreBackend {
    store: craft_font_store::FontStore,
    /// The index read or fetched last: an install takes its entry (URL, size, sha256) from it.
    index: Mutex<Option<craft_font_store::PackIndex>>,
}

impl FontStoreBackend {
    fn new(store: craft_font_store::FontStore) -> Self {
        Self { store, index: Mutex::new(None) }
    }

    fn keep(&self, index: craft_font_store::PackIndex) -> Vec<Pack> {
        let packs = index
            .packs
            .iter()
            .map(|e| Pack {
                locale: e.locale.clone(),
                name: e.name.clone(),
                size: e.size,
                licence: e.licence.clone(),
                class: e.class.clone(),
                spelling: e.spelling,
                hyphenation: e.hyphenation,
            })
            .collect();
        *self.index.lock().unwrap_or_else(PoisonError::into_inner) = Some(index);
        packs
    }
}

impl Backend for FontStoreBackend {
    fn packs_dir(&self) -> PathBuf {
        self.store.language_packs_dir()
    }

    fn downloads_on(&self) -> bool {
        self.store.network() == craft_font_store::Network::On
    }

    fn cached_index(&self) -> Vec<Pack> {
        self.store.cached_language_pack_index(&PACK_INDEX).map(|i| self.keep(i)).unwrap_or_default()
    }

    fn fetch_index(&self, cancel: &Cancel) -> Result<Vec<Pack>, String> {
        let index = self.store.fetch_language_pack_index(&PACK_INDEX, cancel).map_err(|e| e.to_string())?;
        Ok(self.keep(index))
    }

    fn install(&self, locale: &str, cancel: &Cancel, progress: &mut dyn FnMut(u64, u64)) -> Result<(), String> {
        let held = self.index.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let index = held.or_else(|| self.store.cached_language_pack_index(&PACK_INDEX)).ok_or("the list of Language packs hasn't been fetched")?;
        let entry = index.pack(locale).ok_or_else(|| format!("there is no Language pack for {locale}"))?.clone();
        self.store.install_language_pack(&index, &entry, cancel, &mut |p| progress(p.done, p.total)).map(|_| ()).map_err(|e| e.to_string())
    }

    fn remove(&self, locale: &str) -> Result<(), String> {
        self.store.remove_language_pack(locale).map_err(|e| e.to_string())
    }

    fn index_override(&self) -> Option<String> {
        craft_font_store::language_pack_index_overridden()
    }

    fn enable_downloads(&self) -> Result<(), String> {
        // The store is opened as an agent's, which can't turn downloading on: the same folder,
        // opened as the person's, does (the setting is a file in it, read on each use).
        craft_font_store::FontStore::new(self.store.dir().to_path_buf(), craft_font_store::Caller::User).enable_network().map_err(|e| e.to_string())
    }
}

/// The font store backend in `dir`, for tests that need the real store without a request.
#[cfg(test)]
pub(crate) fn font_store_in(dir: PathBuf) -> Arc<dyn Backend> {
    Arc::new(FontStoreBackend::new(craft_font_store::FontStore::new(dir, craft_font_store::Caller::Agent)))
}
