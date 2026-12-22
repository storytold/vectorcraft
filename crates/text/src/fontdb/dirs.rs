use craft::font_catalog::{Catalog, FontEnv, Lister, font_dirs};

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
/// ([`uses_font_service`]), the font store, VectorCraft's own folders ([`app_dirs`]) and the files
/// [`set_platform_font_files`] lists. On Windows the scan reads the fonts the registry lists, and
/// the change check compares them, also when the font service is off ([`Catalog::with_registry`]).
/// On macOS, font lists leave out the fonts in the font folders that the lister leaves out
/// ([`lister_hides_unlisted`]).
pub(super) fn system_catalog() -> Catalog {
    // Read once, so the font service and the lister's kind agree.
    let service = uses_font_service();
    let catalog = Catalog::new(FontEnv::from_process()).with_font_service(service).with_registry(true);
    let catalog = with_platform_lister(catalog, Arc::new(platform_font_files), lister_hides_unlisted(service));
    catalog.set_app_dirs(app_dirs());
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

/// The folders VectorCraft adds to the platform's: its own Fonts folder ([`set_app_font_dir`]),
/// then the user's ([`set_user_font_dirs`]).
fn app_dirs() -> Vec<PathBuf> {
    app_font_dir().map(Path::to_path_buf).into_iter().chain(user_font_dirs()).collect()
}

/// Hands [`app_dirs`] and [`confined_font_dirs`] to [`FontDb::global`]'s catalog when it has been
/// made; one made later reads them itself. Its next check for installed fonts
/// ([`FontDb::installed_fonts_changed`]) reports the change.
#[cfg(not(target_arch = "wasm32"))]
fn follow_app_dirs() {
    if let Some(db) = super::FontDb::global_if_made() {
        db.catalog.set_app_dirs(app_dirs());
        db.catalog.set_confined_dirs(confined_font_dirs());
    }
}

/// Folders the user adds to the font scan (Preferences › Type › Additional Fonts Folder, #683),
/// read with their subfolders after the platform's.
#[cfg(not(target_arch = "wasm32"))]
static USER_FONT_DIRS: std::sync::RwLock<Vec<PathBuf>> = std::sync::RwLock::new(Vec::new());

/// Have [`system_font_dirs`] also read `dirs` (#683), so the fonts in them are listed and used as
/// if installed. The next check for installed fonts ([`FontDb::installed_fonts_changed`]) then
/// reports the change, and a scan catalogs them.
pub fn set_user_font_dirs(dirs: Vec<PathBuf>) {
    set_user_font_dirs_confined(dirs, false);
}

/// [`set_user_font_dirs`]; `confined` when a caller confined to some folders (automation) chose
/// them: the scan then reads only what is inside them, not files or folders that links in them
/// lead to elsewhere, since the caller could plant such a link.
pub fn set_user_font_dirs_confined(dirs: Vec<PathBuf>, confined: bool) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        *USER_FONT_DIRS.write().unwrap_or_else(std::sync::PoisonError::into_inner) = dirs;
        USER_FONT_DIRS_CONFINED.store(confined, std::sync::atomic::Ordering::Relaxed);
        follow_app_dirs();
    }
    #[cfg(target_arch = "wasm32")]
    let _ = (dirs, confined);
}

/// Whether [`USER_FONT_DIRS`] were chosen by a confined caller ([`set_user_font_dirs_confined`]).
#[cfg(not(target_arch = "wasm32"))]
static USER_FONT_DIRS_CONFINED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The folders, as found on disk, that the scan reads only the inside of
/// ([`set_user_font_dirs_confined`]).
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn confined_font_dirs() -> Vec<PathBuf> {
    if !USER_FONT_DIRS_CONFINED.load(std::sync::atomic::Ordering::Relaxed) {
        return vec![];
    }
    user_font_dirs().iter().filter_map(|d| std::fs::canonicalize(d).ok()).collect()
}

/// Open the font file at `path` for reading. A file the catalog found in a folder a confined caller
/// chose ([`set_user_font_dirs_confined`]) is opened only if the path still leads inside such a
/// folder when it is read, not just when the scan listed it: a link planted in the folder since
/// then, or one a folder on the way was swapped for, is refused, and a file that changed under
/// the check is too. Any other path opens as `File::open` does.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn open_font_file(path: &Path) -> std::io::Result<std::fs::File> {
    let confined = confined_font_dirs();
    if confined.is_empty() {
        return std::fs::File::open(path);
    }
    let denied = || std::io::Error::new(std::io::ErrorKind::PermissionDenied, "a font file outside the folders it was confined to");
    let inside = |p: &Path| confined.iter().any(|dir| p.starts_with(dir));
    let chosen = user_font_dirs();
    let resolved = std::fs::canonicalize(path);
    let listed_inside = chosen.iter().any(|dir| path.starts_with(dir)) || inside(path) || resolved.as_deref().is_ok_and(inside);
    if !listed_inside {
        return std::fs::File::open(path);
    }
    let resolved = resolved?;
    if !inside(&resolved) {
        return Err(denied());
    }
    let file = std::fs::File::open(&resolved)?;
    // What was opened is still what the path leads to, and it is a file, not a device or pipe.
    let (opened, now) = (file.metadata()?, std::fs::metadata(&resolved)?);
    if !opened.is_file() || std::fs::canonicalize(path)? != resolved || !same_file(&opened, &now) {
        return Err(denied());
    }
    Ok(file)
}

/// Whether `a` and `b` describe one file.
#[cfg(all(unix, not(target_arch = "wasm32")))]
fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

#[cfg(all(not(unix), not(target_arch = "wasm32")))]
fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    a.len() == b.len() && a.modified().ok() == b.modified().ok()
}

/// The folders [`set_user_font_dirs`] added (none on wasm).
pub fn user_font_dirs() -> Vec<PathBuf> {
    #[cfg(not(target_arch = "wasm32"))]
    return USER_FONT_DIRS.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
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
        follow_app_dirs();
    }
    #[cfg(target_arch = "wasm32")]
    let _ = dir;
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

#[cfg(all(test, unix))]
mod open_tests {
    use super::*;

    /// A confined caller's folder is read through files that stay inside it: a link planted in it
    /// to a font elsewhere is refused when the bytes are read, not only when the scan lists it.
    #[test]
    fn a_confined_folder_reads_no_file_a_link_leads_out_for() {
        static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _lock = ONE_AT_A_TIME.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let root = std::env::temp_dir().join(format!("vc-open-font-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (inside, outside) = (root.join("inside"), root.join("outside"));
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(inside.join("ok.ttf"), b"in").unwrap();
        std::fs::write(outside.join("secret.ttf"), b"out").unwrap();
        std::os::unix::fs::symlink(outside.join("secret.ttf"), inside.join("file.ttf")).unwrap();
        std::os::unix::fs::symlink(&outside, inside.join("dir")).unwrap();
        set_user_font_dirs_confined(vec![inside.clone()], true);
        let opened = |p: std::path::PathBuf| open_font_file(&p).is_ok();
        let results = (opened(inside.join("ok.ttf")), opened(inside.join("file.ttf")), opened(inside.join("dir/secret.ttf")));
        set_user_font_dirs_confined(vec![], false);
        // Not confined, a link is followed as it always was.
        let free = opened(inside.join("file.ttf"));
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(results, (true, false, false));
        assert!(free);
    }
}
