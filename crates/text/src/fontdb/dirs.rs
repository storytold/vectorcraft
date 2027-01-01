use craft::font_catalog::{Catalog, FontEnv, Lister, font_dirs};
use vectorcraft_doc::process_setting::Setter;
#[cfg(not(target_arch = "wasm32"))]
use vectorcraft_doc::process_setting::{ProcessSetting, SavedSetting};

use super::{Arc, Path, PathBuf};

/// A font file holding `tables` (tag, data), sorted by tag as table directories are.
#[cfg(any(test, not(target_arch = "wasm32")))]
pub(crate) fn sfnt_of(tables: &[(&[u8; 4], &[u8])]) -> Option<Vec<u8>> {
    let mut tables = tables.to_vec();
    tables.sort_by_key(|t| *t.0);
    let n = u16::try_from(tables.len()).ok()?;
    let mut font = Vec::new();
    font.extend_from_slice(&0x0001_0000_u32.to_be_bytes());
    for v in [n, 0, 0, 0] {
        font.extend_from_slice(&v.to_be_bytes());
    }
    let mut offset = 12 + 16 * tables.len();
    for (tag, data) in &tables {
        font.extend_from_slice(*tag);
        for v in [0, u32::try_from(offset).ok()?, u32::try_from(data.len()).ok()?] {
            font.extend_from_slice(&v.to_be_bytes());
        }
        offset += data.len().next_multiple_of(4);
    }
    for (_, data) in &tables {
        font.extend_from_slice(data);
        font.resize(font.len().next_multiple_of(4), 0);
    }
    Some(font)
}

/// Lists the font files the platform's font service knows, for [`set_platform_font_files`].
pub type PlatformFontFiles = fn() -> Vec<String>;

/// What lists the platform's font files, set by the app ([`set_platform_font_files`]).
#[cfg(not(target_arch = "wasm32"))]
static PLATFORM_FONT_FILES: std::sync::OnceLock<PlatformFontFiles> = std::sync::OnceLock::new();

/// Have [`system_font_dirs`] and [`FontDb::global`]'s scan add the font files `list` gives (full
/// paths), asked again by each scan: fonts the platform knows that its font service, which the
/// scan asks itself, does not list. The desktop app lists on Windows the files of the families GDI
/// lists that DirectWrite's system collection doesn't name (#1258). Only the first call counts.
pub fn set_platform_font_files(list: PlatformFontFiles) {
    #[cfg(not(target_arch = "wasm32"))]
    // A second call keeps the first lister, as documented.
    let _ = PLATFORM_FONT_FILES.set(list);
    #[cfg(target_arch = "wasm32")]
    let _ = list;
}

/// [`set_platform_font_files`] for a lister that lists every font the platform's font service
/// lists. [`FontDb::global`]'s scan then reads the lister's files and does not also ask the font
/// service, which opens every installed face a second time. On macOS, font lists also leave out
/// the fonts in the font folders that the lister leaves out ([`FontDb::menu_family_list`]). Only
/// the first lister set counts.
pub fn set_platform_font_files_complete(list: PlatformFontFiles) {
    #[cfg(not(target_arch = "wasm32"))]
    if PLATFORM_FONT_FILES.set(list).is_ok() {
        LISTER_IS_COMPLETE.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    #[cfg(target_arch = "wasm32")]
    let _ = list;
}

/// Whether the lister was set with [`set_platform_font_files_complete`].
#[cfg(not(target_arch = "wasm32"))]
static LISTER_IS_COMPLETE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Platform font scans use at most this many unique absolute paths.
const MAX_PLATFORM_FILES: usize = 1 << 16;

/// This returns the paths from [`set_platform_font_files`]'s lister. The list is empty before
/// the lister is set and on wasm.
fn platform_font_files() -> Vec<PathBuf> {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(list) = PLATFORM_FONT_FILES.get() {
        return list().into_iter().map(PathBuf::from).collect();
    }
    Vec::new()
}

fn bounded_platform_files(files: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = files.into_iter().filter(|p| p.is_absolute()).collect();
    files.sort();
    files.dedup();
    files.truncate(MAX_PLATFORM_FILES);
    files
}

/// Whether [`system_catalog`] asks the platform's font service: not when the lister was set with
/// [`set_platform_font_files_complete`].
pub(crate) fn uses_font_service() -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    return !LISTER_IS_COMPLETE.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(target_arch = "wasm32")]
    true
}

/// The catalog of [`FontDb::global`]: the platform's font folders, the platform's font service
/// ([`uses_font_service`]), the font store, the added folders ([`UserFontDirs::app_dirs`]) and the files
/// [`set_platform_font_files`] lists. On Windows the scan reads the fonts the registry lists, and
/// the change check compares them, also when the font service is off ([`Catalog::with_registry`]).
/// On macOS, font lists leave out the fonts in the font folders that the lister leaves out
/// ([`lister_hides_unlisted`]). The scan keeps its list of fonts in the folder of
/// [`set_saved_font_list_dir`]; a test program without one uses a folder in `VECTORCRAFT_TEST_FONT_LISTS`.
pub(super) fn system_catalog() -> Catalog {
    // Read once, so the font service and the lister's kind agree.
    let service = uses_font_service();
    let catalog = Catalog::new(FontEnv::from_process()).with_font_service(service).with_registry(true);
    let catalog = with_platform_lister(catalog, Arc::new(platform_font_files), lister_hides_unlisted(service));
    #[cfg(not(target_arch = "wasm32"))]
    {
        USER_FONT_DIRS.read().unwrap_or_else(std::sync::PoisonError::into_inner).get().apply(&catalog);
        let dir = SAVED_FONT_LIST_DIR.get().cloned();
        #[cfg(any(test, feature = "test-fonts"))]
        let dir = list_dir_in_tests(dir, std::env::var_os(TEST_FONT_LISTS_VAR), std::env::current_exe().ok());
        catalog.set_saved_list_dir(dir);
    }
    catalog
}

/// `catalog` reading the files `lister` names. With `complete`, the lister names every font the
/// platform lists as available: the system fonts in the font folders that it leaves out are left
/// out of font lists ([`Catalog::listed_families`]), while documents that name them still find
/// them ([`Catalog::with_complete_lister`]). A scan hides no font when the lister names no file
/// or exceeds [`MAX_PLATFORM_FILES`] unique absolute paths.
pub(super) fn with_platform_lister(catalog: Catalog, lister: Lister, complete: bool) -> Catalog {
    if !complete {
        return catalog.with_lister(Arc::new(move || bounded_platform_files(lister())));
    }
    let complete_files = Arc::new(std::sync::Mutex::new(Vec::new()));
    let listed = complete_files.clone();
    let supplemental: Lister = Arc::new(move || {
        let mut files: Vec<_> = lister().into_iter().filter(|p| p.is_absolute()).collect();
        files.sort();
        files.dedup();
        let complete = files.len() <= MAX_PLATFORM_FILES;
        files.truncate(MAX_PLATFORM_FILES);
        *listed.lock().unwrap_or_else(|e| e.into_inner()) = if complete { files.clone() } else { Vec::new() };
        files
    });
    catalog.with_lister(supplemental).with_complete_lister(Arc::new(move || complete_files.lock().unwrap_or_else(|e| e.into_inner()).clone()))
}

/// Whether [`system_catalog`] hides the system fonts the lister leaves out: on macOS, when the
/// lister was set with [`set_platform_font_files_complete`], so the scan does not ask the font
/// service (`service` is false). CoreText's list of available fonts leaves out the fonts macOS
/// keeps for documents only and the fonts the user turned off in Font Book.
fn lister_hides_unlisted(service: bool) -> bool {
    cfg!(target_os = "macos") && !service
}

/// Folders the user adds to the font scan (Preferences › Type › Additional Fonts Folder, #683),
/// read with their subfolders after the platform's. The lock is held while they are handed to
/// [`FontDb::global`]'s catalog, so of two changes the last one stays.
#[cfg(not(target_arch = "wasm32"))]
static USER_FONT_DIRS: std::sync::RwLock<ProcessSetting<UserFontDirs>> =
    std::sync::RwLock::new(ProcessSetting::new(UserFontDirs { dirs: Vec::new(), confined: false, real: Vec::new(), place: Vec::new() }));

/// The user's font folders ([`set_user_font_dirs`]).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
struct UserFontDirs {
    dirs: Vec<PathBuf>,
    /// They were chosen by a confined caller ([`set_user_font_dirs_confined`]).
    confined: bool,
    /// Where `dirs` were when they were set, when they are confined (else empty): their real
    /// paths, through the nearest existing folder for one that doesn't exist yet ([`real_place`]).
    real: Vec<PathBuf>,
    /// Where each of `dirs` itself was then, when they are confined (else empty): its name in the
    /// real path of its parent ([`own_place`]), which differs from its real path when it was given
    /// as a link.
    place: Vec<PathBuf>,
}

#[cfg(not(target_arch = "wasm32"))]
impl UserFontDirs {
    /// `dirs`, confined ones found where they are now (ordinary ones aren't looked up on disk);
    /// `confined` as [`set_user_font_dirs_confined`] takes it.
    fn new(dirs: Vec<PathBuf>, confined: bool) -> Self {
        let (real, place) = if confined {
            (dirs.iter().map(|dir| real_place(dir)).collect(), dirs.iter().map(|dir| own_place(dir)).collect())
        } else {
            (vec![], vec![])
        };
        Self { dirs, confined, real, place }
    }

    /// The folders, each with its real path when it was set when it is confined: the Type 1 search
    /// ([`type1_roots`]) skips a confined one whose real path is another now.
    fn type1_roots(&self) -> Vec<(PathBuf, Option<PathBuf>)> {
        if !self.confined {
            return self.dirs.iter().map(|dir| (dir.clone(), None)).collect();
        }
        self.dirs.iter().zip(&self.real).map(|(dir, real)| (dir.clone(), Some(real.clone()))).collect()
    }

    /// The confined folders, each as given, with its real path and its own place when it was set.
    fn confined_places(&self) -> Vec<Confined<'_>> {
        if !self.confined {
            return vec![];
        }
        self.dirs.iter().zip(&self.real).zip(&self.place).map(|((given, real), place)| Confined { given, real, place }).collect()
    }

    /// These folders without the confined ones that are elsewhere now than when they were set, as when
    /// a link took the place of one: the catalog would read the folder that the link leads to.
    fn still_there(self) -> Self {
        if !self.confined {
            return self;
        }
        let mut kept = Self { dirs: vec![], confined: true, real: vec![], place: vec![] };
        for ((dir, real), place) in self.dirs.into_iter().zip(self.real).zip(self.place) {
            if real_place(&dir) == real && own_place(&dir) == place {
                kept.dirs.push(dir);
                kept.real.push(real);
                kept.place.push(place);
            }
        }
        kept
    }

    /// The folders VectorCraft adds to the platform's: its own Fonts folder ([`set_app_font_dir`]),
    /// then these.
    fn app_dirs(&self) -> Vec<PathBuf> {
        app_font_dir().map(Path::to_path_buf).into_iter().chain(self.dirs.iter().cloned()).collect()
    }

    /// The folders the scan reads only the inside of, one that doesn't exist yet included.
    fn confined_dirs(&self) -> Vec<PathBuf> {
        if self.confined { self.dirs.clone() } else { vec![] }
    }

    /// Hands the folders to `catalog`, which finds where the confined ones are now
    /// ([`Catalog::set_confined_dirs`]). One that is then elsewhere than when it was set is not handed
    /// over. The catalog's scans may run meanwhile, so the folders it had are taken out before their
    /// confinement goes, and these are added once theirs is set.
    fn apply(&self, catalog: &Catalog) {
        self.apply_steps(catalog, |_| {});
    }

    /// [`Self::apply`], calling `between` wherever a scan on another thread could run.
    fn apply_steps(&self, catalog: &Catalog, mut between: impl FnMut(&Catalog)) {
        catalog.set_app_dirs(app_font_dir().map(Path::to_path_buf).into_iter().collect());
        between(catalog);
        let mut handed = self.clone();
        // Looked up after the catalog has: a link that took the place of a folder before the catalog
        // followed it is still there now. Each time round leaves out at least one folder.
        loop {
            catalog.set_confined_dirs(handed.confined_dirs());
            let before = handed.dirs.len();
            handed = handed.still_there();
            if handed.dirs.len() == before {
                break;
            }
            log::warn!("an Additional Fonts Folder is not read: it is now a link to another folder, or elsewhere");
        }
        between(catalog);
        catalog.set_app_dirs(handed.app_dirs());
    }
}

/// Have [`system_font_dirs`] also read `dirs` (#683), so the fonts in them are listed and used as
/// if installed. The next check for installed fonts ([`FontDb::installed_fonts_changed`]) then
/// reports the change, and a scan catalogs them.
pub fn set_user_font_dirs(dirs: Vec<PathBuf>) {
    set_user_font_dirs_confined(dirs, false, None);
}

/// [`set_user_font_dirs`]; `confined` when a caller confined to some folders (automation) chose
/// them: the scan then reads only what is inside them, not files or folders that links in them
/// lead to elsewhere, since the caller could plant such a link. Where the folders are is found by
/// this call: a link that takes the place of one of them later is not followed out of it, one that
/// does so during this call leaves the folder out, and a folder that doesn't exist yet is confined
/// to where it is made. `setter` can take them back ([`take_back_user_font_dirs`]).
pub fn set_user_font_dirs_confined(dirs: Vec<PathBuf>, confined: bool, setter: Option<Setter>) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        // Made before the folders change, so that its catalog finds now where confined ones are, and
        // a database being made on another thread takes these folders too. Making it scans nothing.
        let db = super::FontDb::global();
        // Found on disk before the lock is taken.
        let dirs = UserFontDirs::new(dirs, confined);
        let mut user = USER_FONT_DIRS.write().unwrap_or_else(std::sync::PoisonError::into_inner);
        user.set(dirs, setter);
        user_font_dirs_changed(user.get(), &db.catalog);
    }
    #[cfg(target_arch = "wasm32")]
    let _ = (dirs, confined, setter);
}

/// Hands the folders `user`, which are in force from now on and still locked, to `catalog`.
#[cfg(not(target_arch = "wasm32"))]
fn user_font_dirs_changed(user: &UserFontDirs, catalog: &Catalog) {
    FONT_DIRS_CHANGES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // Its next check for installed fonts ([`FontDb::installed_fonts_changed`]) reports the change.
    user.apply(catalog);
}

/// A time that the user's font folders can be taken back to ([`save_user_font_dirs`]).
pub struct SavedFontDirs {
    #[cfg(not(target_arch = "wasm32"))]
    saved: SavedSetting,
}

/// This time, for [`take_back_user_font_dirs`] of the folders that `setter` sets from now on.
pub fn save_user_font_dirs(setter: Setter) -> SavedFontDirs {
    #[cfg(target_arch = "wasm32")]
    let _ = setter;
    SavedFontDirs {
        #[cfg(not(target_arch = "wasm32"))]
        saved: USER_FONT_DIRS
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .save(setter, |saved| USER_FONT_DIRS.write().unwrap_or_else(std::sync::PoisonError::into_inner).close(saved)),
    }
}

/// Takes back the folders that the setter of `saved` set since ([`ProcessSetting::take_back`]) → whether
/// others are in force now. Those have the confinement they were set with, and a confined folder that is
/// elsewhere now is not read ([`UserFontDirs::apply`]). `false` on wasm.
pub fn take_back_user_font_dirs(saved: &SavedFontDirs) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        // Checked first: the global database is not made for a rollback with nothing to take back.
        if !USER_FONT_DIRS.read().unwrap_or_else(std::sync::PoisonError::into_inner).is_set_since(&saved.saved) {
            return false;
        }
        let db = super::FontDb::global();
        let mut user = USER_FONT_DIRS.write().unwrap_or_else(std::sync::PoisonError::into_inner);
        let changed = user.take_back(&saved.saved);
        if changed {
            user_font_dirs_changed(user.get(), &db.catalog);
        }
        changed
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = saved;
        false
    }
}

/// The folders that every database's scan reads only the inside of
/// ([`set_user_font_dirs_confined`]).
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn confined_font_dirs() -> Vec<PathBuf> {
    USER_FONT_DIRS.read().unwrap_or_else(std::sync::PoisonError::into_inner).get().confined_dirs()
}

/// The real path of `path`, as the font catalog finds a confined folder's: the parts that don't
/// exist yet are kept as they are written after the real path of the nearest folder that does.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn real_place(path: &Path) -> PathBuf {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut missing = Vec::new();
    let mut at = path.as_path();
    loop {
        if let Ok(real) = std::fs::canonicalize(at) {
            return missing.into_iter().rev().fold(real, |real, name: &std::ffi::OsStr| real.join(name));
        }
        match (at.parent(), at.file_name()) {
            (Some(parent), Some(name)) => {
                missing.push(name);
                at = parent;
            }
            _ => return path.clone(),
        }
    }
}

/// What the Type 1 search reads (the `type1` module), as [`system_font_dirs`] lists it: each folder
/// or file, with the real path it had when it was set for a folder from [`confined_font_dirs`].
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn type1_roots() -> Vec<(PathBuf, Option<PathBuf>)> {
    let env = FontEnv::from_process();
    // The user's own font folders (`~/.fonts`, `~/.local/share/fonts`) before the system's.
    let (mut platform, system): (Vec<PathBuf>, Vec<PathBuf>) =
        font_dirs(&env).into_iter().partition(|dir| env.home.as_deref().is_some_and(|home| dir.starts_with(home)));
    platform.extend(system);
    // Only Type 1 files of the platform's list are read, so only they count towards its bound.
    platform.extend(bounded_platform_files(platform_font_files().into_iter().filter(|file| super::type1::is_type1_file(file)).collect()));
    // Copied out, so the folders are looked up on disk without the lock.
    let user = USER_FONT_DIRS.read().unwrap_or_else(std::sync::PoisonError::into_inner).get().clone();
    type1_roots_of(platform, app_font_dir().map(Path::to_path_buf), &user)
}

/// [`type1_roots`] of the platform's font folders and files `platform`, VectorCraft's own Fonts
/// folder `app` and the user's folders `user`. VectorCraft's folder and the user's come first, as
/// all share the search's limits, so a large platform tree (a TeX install) can't use them up
/// before. A folder or file that is a confined folder of `user`, or is inside one, gets the real
/// path it had when that folder was set ([`confined_real`]), also when the platform lists it
/// (`~/.fonts` picked as the Additional Fonts Folder).
#[cfg(not(target_arch = "wasm32"))]
fn type1_roots_of(platform: Vec<PathBuf>, app: Option<PathBuf>, user: &UserFontDirs) -> Vec<(PathBuf, Option<PathBuf>)> {
    let mut roots: Vec<(PathBuf, Option<PathBuf>)> = app.into_iter().map(|dir| (dir, None)).collect();
    roots.extend(user.type1_roots());
    roots.extend(platform.into_iter().map(|path| (path, None)));
    let confined = user.confined_places();
    for (path, real) in &mut roots {
        if real.is_none() {
            *real = confined_real(path, &confined).or_else(|| linked_confined_real(path, &confined));
        }
    }
    roots
}

/// [`confined_real`] of `path` with its links followed one at a time, the first link in it each
/// time (at most 8), when that leads to a confined folder or inside one: `~/.fonts` made a link
/// to the Additional Fonts Folder or a folder in it, with `path` that link or a folder below it,
/// keeps to the folder once a link takes its place.
#[cfg(not(target_arch = "wasm32"))]
fn linked_confined_real(path: &Path, confined: &[Confined<'_>]) -> Option<PathBuf> {
    if confined.is_empty() {
        return None;
    }
    let mut at = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    for _ in 0..8 {
        let parts: Vec<std::path::Component<'_>> = at.components().collect();
        let mut prefix = PathBuf::new();
        let mut followed = None;
        for (i, part) in parts.iter().enumerate() {
            prefix.push(part);
            if let Ok(target) = std::fs::read_link(&prefix) {
                let led = prefix.parent().map_or_else(|| target.clone(), |parent| parent.join(&target));
                followed = Some(parts[i + 1..].iter().fold(led, |led, part| led.join(part)));
                break;
            }
        }
        at = followed?;
        if let Some(real) = confined_real(&at, confined) {
            return Some(real);
        }
    }
    None
}

/// A confined folder as it was set ([`UserFontDirs::confined_places`]).
#[cfg(not(target_arch = "wasm32"))]
struct Confined<'a> {
    /// The path given.
    given: &'a PathBuf,
    /// Its real path then.
    real: &'a PathBuf,
    /// Where the folder itself was then ([`own_place`]).
    place: &'a PathBuf,
}

/// Where `path` itself is: its name in the real path of the folder holding it. Unlike its real
/// path, it stays when a link takes the place of `path`, and it is the link's own place when
/// `path` is a link.
#[cfg(not(target_arch = "wasm32"))]
fn own_place(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => real_place(parent).join(name),
        _ => real_place(path),
    }
}

/// The real path `path` had when the confined folders `confined` were set, when it is one of them
/// or is inside one: by its path as written below the folder's, or by where one of the folders
/// holding it is itself ([`own_place`]) being the folder's real path or own place then, as the
/// font catalog finds a confined folder however a path spells it, a folder given as a link
/// included. `..` is taken as leaving the name before it. `None` without confined folders,
/// without a look at the disk.
#[cfg(not(target_arch = "wasm32"))]
fn confined_real(path: &Path, confined: &[Confined<'_>]) -> Option<PathBuf> {
    if confined.is_empty() {
        return None;
    }
    let flat = |p: &Path| {
        let mut out = PathBuf::new();
        for part in std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()).components() {
            if part == std::path::Component::ParentDir {
                out.pop();
            } else {
                out.push(part);
            }
        }
        out
    };
    let (raw, written) = (std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()), flat(path));
    confined.iter().find_map(|dir| {
        if let Ok(rest) = written.strip_prefix(flat(dir.given)) {
            return Some(dir.real.join(rest));
        }
        // The folders holding `path` as written, up to a `..` (the folder before it needn't hold
        // what follows), then with each `..` taken as leaving the name before it.
        let by_place = |base: &Path| {
            base.ancestors().take_while(|at| at.file_name().is_some()).find_map(|at| {
                let place = own_place(at);
                if place != *dir.real && place != *dir.place {
                    return None;
                }
                Some(dir.real.join(base.strip_prefix(at).ok()?))
            })
        };
        by_place(&raw).or_else(|| by_place(&written))
    })
}

/// Counts the changes of the folders VectorCraft adds to the platform's ([`set_user_font_dirs`],
/// [`set_app_font_dir`]), which a cached Type 1 search is keyed by.
#[cfg(not(target_arch = "wasm32"))]
static FONT_DIRS_CHANGES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// [`FONT_DIRS_CHANGES`] now.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn font_dirs_changes() -> u64 {
    FONT_DIRS_CHANGES.load(std::sync::atomic::Ordering::Relaxed)
}

/// The folders [`set_user_font_dirs`] added (none on wasm).
pub fn user_font_dirs() -> Vec<PathBuf> {
    #[cfg(not(target_arch = "wasm32"))]
    return USER_FONT_DIRS.read().unwrap_or_else(std::sync::PoisonError::into_inner).get().dirs.clone();
    #[cfg(target_arch = "wasm32")]
    Vec::new()
}

/// VectorCraft's own Fonts folder, set by the app ([`set_app_font_dir`]).
#[cfg(not(target_arch = "wasm32"))]
static APP_FONT_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Have [`system_font_dirs`] read `dir` with its subfolders: VectorCraft's own Fonts folder, which
/// `text.addFontFiles` copies font files into. The desktop app and `vectorcraft-cli` set it before
/// the first scan, as they install [`set_platform_font_files`]. A folder that doesn't exist yet is
/// read once it does. Only the first call counts. Ignored on wasm.
pub fn set_app_font_dir(dir: PathBuf) {
    // A second call keeps the first folder, as documented.
    #[cfg(not(target_arch = "wasm32"))]
    if APP_FONT_DIR.set(dir).is_ok() {
        FONT_DIRS_CHANGES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // The user's folders keep the confinement they were set with ([`set_user_font_dirs_confined`]), and one that the
        // catalog was not handed is looked up again ([`UserFontDirs::apply`]).
        let user = USER_FONT_DIRS.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(db) = super::FontDb::global_if_made() {
            user.get().apply(&db.catalog);
        }
    }
    #[cfg(target_arch = "wasm32")]
    let _ = dir;
}

/// The folder of the saved font list, set by the app ([`set_saved_font_list_dir`]).
#[cfg(not(target_arch = "wasm32"))]
static SAVED_FONT_LIST_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Have the scans of [`FontDb::global`](super::FontDb::global) keep a list of the installed fonts in
/// `dir`, so the first scan of the next launch reads only new and changed font files
/// ([`Catalog::set_saved_list_dir`]). The folder is made when the list is first written. Each program
/// needs a folder of its own, because a list made by another program file is not used. The list holds
/// the fonts' paths, so `dir` is a folder of the user's own on this computer. The app calls this as it
/// starts: only the first call counts, and one after the global database was made has no effect.
/// Ignored on wasm.
pub fn set_saved_font_list_dir(dir: PathBuf) {
    // A second call keeps the first folder, as documented.
    #[cfg(not(target_arch = "wasm32"))]
    let _ = SAVED_FONT_LIST_DIR.set(dir);
    #[cfg(target_arch = "wasm32")]
    let _ = dir;
}

/// The environment variable with the folder for the saved font lists of test programs, an absolute path. Only
/// builds with the `test-fonts` feature and this crate's unit tests read it.
#[cfg(all(any(test, feature = "test-fonts"), not(target_arch = "wasm32")))]
const TEST_FONT_LISTS_VAR: &str = "VECTORCRAFT_TEST_FONT_LISTS";

/// The folder of the saved font list in a build for tests: `set`, the folder the program chose
/// ([`set_saved_font_list_dir`]), otherwise a folder in `lists` ([`TEST_FONT_LISTS_VAR`]) with the name of the
/// file `program`, because a list made by another program file is not used. None without either, or when
/// `lists` is not an absolute path.
#[cfg(all(any(test, feature = "test-fonts"), not(target_arch = "wasm32")))]
fn list_dir_in_tests(set: Option<PathBuf>, lists: Option<std::ffi::OsString>, program: Option<PathBuf>) -> Option<PathBuf> {
    set.or_else(|| {
        let lists = lists.map(PathBuf::from).filter(|lists| lists.is_absolute())?;
        Some(lists.join(program?.file_name()?))
    })
}

/// The folder [`set_app_font_dir`] set: none before that, and none on wasm.
pub fn app_font_dir() -> Option<&'static Path> {
    #[cfg(not(target_arch = "wasm32"))]
    return APP_FONT_DIR.get().map(PathBuf::as_path);
    #[cfg(target_arch = "wasm32")]
    None
}

/// The platform's font folders (the system's and the user's, [`font_dirs`]), VectorCraft's own
/// Fonts folder ([`set_app_font_dir`]), the font files [`set_platform_font_files`] lists and the
/// folders the user added ([`set_user_font_dirs`]), scanned by [`FontDb::global`] with the files
/// the platform's font service and, on Windows, the registry list. None on wasm.
pub fn system_font_dirs() -> Vec<PathBuf> {
    if cfg!(target_arch = "wasm32") {
        return Vec::new();
    }
    let mut dirs = font_dirs(&FontEnv::from_process());
    dirs.extend(app_font_dir().map(Path::to_path_buf));
    dirs.extend(bounded_platform_files(platform_font_files()));
    dirs.extend(user_font_dirs());
    dirs
}

#[cfg(test)]
#[cfg(unix)]
#[path = "confined_tests.rs"]
mod confined_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "saved_list_tests.rs"]
mod saved_list_tests;
