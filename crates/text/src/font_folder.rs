//! The font folder that desktop builds install beside the program: the craft-fonts faces
//! ([`crate::CRAFT_FONTS`]) and the `assets/fonts` faces other than Source Sans 3 Regular, which
//! desktop builds do not compile in. `build.rs` assembles it in `OUT_DIR/font-folder` and writes
//! its tables; the packages install it as `fonts` beside the executable (Windows, the macOS CLI
//! zip), as `Contents/Resources/fonts` (macOS app bundle), or as `share/vectorcraft/fonts` beside
//! `bin` (Linux and FreeBSD).
//!
//! The folder is found once, the first time a face is wanted: `VECTORCRAFT_FONTS_DIR` when it is
//! set, else the first of those places (and then the build's own folder) that holds a listed file.
//! `VECTORCRAFT_PACKAGED=1`, or a nonempty `VECTORCRAFT_BUILD_SHA` when `VECTORCRAFT_PACKAGED` is
//! unset, makes a packaged build and omits the build's own folder from lookup outside unit tests.
//! Any other explicit `VECTORCRAFT_PACKAGED` value, including `0`, keeps the build's own folder in lookup.
//! On first use, files in the installed folders are memory-mapped, and files in the build's own
//! folder or the folder selected by `VECTORCRAFT_FONTS_DIR` are read into memory. Missing files,
//! files that can't be opened, files of the wrong size, and unreadable faces are skipped with a
//! warning, and text falls back to the other fonts. A build made with `VECTORCRAFT_EMBED_FONTS=1`
//! lists no files here: it compiles every face in.

use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

use craft_fonts_build::{EmbeddedFace, ServedFace};
use fontique::{Blob, SourceCache, SourceId, SourceInfo, SourceKind};

#[allow(dead_code)] // build.rs and xtask use the rest
#[path = "../build/font_folder.rs"]
pub(crate) mod list;

/// The craft-fonts faces the folder holds, at their paths in it (empty unless built with
/// `CRAFT_FONTS_DIR`).
static FACES: &[ServedFace] = include!(concat!(env!("OUT_DIR"), "/craft_fonts_folder.rs"));

/// Manifest roles by family, style, and face index.
static ROLES: &[(&str, &str, u32, &str)] = include!(concat!(env!("OUT_DIR"), "/craft_fonts_folder_roles.rs"));

/// The `assets/fonts` faces the folder holds: their paths in it and their sizes.
static BUNDLED: &[(&str, u64)] = include!(concat!(env!("OUT_DIR"), "/font_folder_bundled.rs"));

/// The marked font folder id the packagers find in the program.
static ID: &str = include!(concat!(env!("OUT_DIR"), "/font_folder_id.rs"));

/// Set once [`FOLDER`] has looked for the folder.
static RESOLVED: AtomicBool = AtomicBool::new(false);

/// The folder the program reads.
pub(crate) static FOLDER: LazyLock<Folder> = LazyLock::new(|| {
    let id = std::hint::black_box(ID);
    #[cfg(font_folder_packaged)]
    let id = id.rsplit_once(':').map_or(id, |(id, _)| id);
    let expected = id.get(list::ID_MARKER.len()..);
    let files = folder_files(FACES, cfg!(feature = "bundled-fonts"));
    if files.is_empty() {
        return Folder::new(None, files);
    }
    let override_dir = std::env::var_os(list::DIR_VAR).filter(|d| !d.is_empty()).map(PathBuf::from);
    let user_managed = override_dir.is_some();
    #[cfg(not(all(font_folder_packaged, not(test))))]
    let build_folder = Some(Path::new(env!("OUT_DIR")).join(list::BUILD_DIR));
    #[cfg(all(font_folder_packaged, not(test)))]
    let build_folder: Option<PathBuf> = None;
    let candidates = candidates(override_dir, build_folder.as_deref());
    let dir = find(&candidates, &files);
    // Builds and users can rewrite files in these folders in place.
    let read = user_managed || dir.as_deref().is_some_and(|path| path.ends_with(list::BUILD_DIR));
    let folder = Folder::new(dir, files).reading(read);
    if let Some(dir) = &folder.dir {
        if let Some(expected) = expected
            && let Some(warning) = id_warning(dir, expected)
        {
            folder.warn(warning);
        }
    } else {
        let looked: Vec<String> = candidates.iter().map(|c| c.display().to_string()).collect();
        folder.warn(format!("font folder not found (looked in {}); text uses the other fonts", looked.join(", ")));
    }
    RESOLVED.store(true, Ordering::Release);
    folder
});

/// The files the folder holds for `faces` (path in the folder, size), and the `assets/fonts` faces
/// when `bundled_fonts` is set.
fn folder_files(faces: &[ServedFace], bundled_fonts: bool) -> Vec<(&'static str, u64)> {
    let bundled = if bundled_fonts { BUNDLED } else { &[] };
    faces.iter().map(|f| (f.url, f.size)).chain(bundled.iter().copied()).collect()
}

/// The warnings [`FOLDER`] recorded; empty until it has looked for the folder, which asking does not
/// make it do.
pub(crate) fn warnings() -> Vec<String> {
    if RESOLVED.load(Ordering::Acquire) { FOLDER.warnings.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone() } else { Vec::new() }
}

/// The number of warnings recorded without looking for the folder or locking its warning list.
pub(crate) fn warning_count() -> usize {
    if RESOLVED.load(Ordering::Acquire) { FOLDER.warning_count.load(Ordering::Acquire) } else { 0 }
}

/// The warning for a folder whose id is unavailable or differs from the build's.
fn id_warning(dir: &Path, expected: &str) -> Option<String> {
    let path = dir.join(list::ID_FILE);
    let mut id = String::new();
    let actual = if std::fs::metadata(&path).is_ok_and(|metadata| metadata.is_file()) {
        File::open(&path).and_then(|file| file.take(64).read_to_string(&mut id)).ok().map(|_| id.trim())
    } else {
        None
    };
    (actual != Some(expected)).then(|| {
        let actual = actual.unwrap_or("<missing or unreadable>");
        format!("font folder: {} has id {actual}, expected {expected}", dir.display())
    })
}

/// A listed file of a folder: its path in the folder, its size, and its bytes once tried.
type ListedFile = (&'static str, u64, OnceLock<Option<Blob<u8>>>);

/// A font folder whose files are mapped (or read) on first use.
pub(crate) struct Folder {
    dir: Option<PathBuf>,
    files: Vec<ListedFile>,
    read: bool,
    mapped: AtomicUsize,
    warnings: Mutex<Vec<String>>,
    warning_count: AtomicUsize,
}

impl Folder {
    /// The folder at `dir` (`None`: no folder), holding `files` (path in the folder, size).
    pub(crate) fn new(dir: Option<PathBuf>, files: Vec<(&'static str, u64)>) -> Self {
        let files = files.into_iter().map(|(path, size)| (path, size, OnceLock::new())).collect();
        Folder { dir, files, read: false, mapped: AtomicUsize::new(0), warnings: Mutex::new(Vec::new()), warning_count: AtomicUsize::new(0) }
    }

    /// The folder with its files read into memory instead of mapped when `read` is set.
    fn reading(self, read: bool) -> Self {
        Folder { read, ..self }
    }

    /// Logs `message` and records it, once.
    fn warn(&self, message: String) {
        let mut warnings = self.warnings.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if warnings.contains(&message) {
            return;
        }
        warnings.push(message.clone());
        self.warning_count.store(warnings.len(), Ordering::Release);
        drop(warnings);
        log::warn!("{message}");
    }

    /// Warns when the database skips a face from a file this folder loaded.
    pub(crate) fn warn_unreadable(&self, data: &[u8]) {
        let Some(dir) = &self.dir else { return };
        let file = self.files.iter().find(|(_, _, cell)| cell.get().and_then(Option::as_ref).is_some_and(|blob| std::ptr::eq(blob.data(), data)));
        if let Some((path, ..)) = file {
            self.warn(format!("font folder: {} has unreadable font data", dir.join(path).display()));
        }
    }

    #[cfg(test)]
    fn warnings(&self) -> Vec<String> {
        self.warnings.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    /// The bytes of the listed file at `path`, mapped the first time; `None` when it is not listed,
    /// missing, can't be mapped, or has another size than listed.
    pub(crate) fn file(&'static self, path: &str) -> Option<&'static [u8]> {
        let (path, size, cell) = self.files.iter().find(|(p, ..)| *p == path)?;
        cell.get_or_init(|| self.map(path, *size)).as_ref().map(Blob::data)
    }

    /// The bytes of the listed file at `path` when its face `index` has the tables the interface's
    /// font stack reads; a file whose face lacks them is skipped with a warning.
    pub(crate) fn face(&'static self, path: &str, index: u32) -> Option<&'static [u8]> {
        let bytes = self.file(path)?;
        if face_is_readable(bytes, index) {
            Some(bytes)
        } else {
            self.warn_unreadable(bytes);
            None
        }
    }

    fn map(&self, path: &str, size: u64) -> Option<Blob<u8>> {
        let file = self.dir.as_ref()?.join(path);
        self.mapped.fetch_add(1, Ordering::Relaxed);
        let blob = if !std::fs::metadata(&file).is_ok_and(|metadata| metadata.is_file()) {
            None
        } else if self.read {
            match File::open(&file).and_then(|input| input.metadata().map(|metadata| (input, metadata.len()))) {
                Ok((_, len)) if len != size => {
                    self.warn(format!("font folder: {} has {len} bytes, not {size}; skipping its fonts", file.display()));
                    return None;
                }
                Ok((input, _)) => read_at_most(input, size).map(Blob::from),
                Err(_) => None,
            }
        } else {
            SourceCache::default().get(&SourceInfo::new(SourceId::new(), SourceKind::Path(Arc::from(file.as_path()))))
        };
        match blob {
            None => {
                self.warn(format!("font folder: can't open {}; skipping its fonts", file.display()));
                None
            }
            Some(blob) if u64::try_from(blob.len()).ok() != Some(size) => {
                self.warn(format!("font folder: {} has {} bytes, not {size}; skipping its fonts", file.display(), blob.len()));
                None
            }
            Some(blob) => Some(blob),
        }
    }

    /// How many files have been mapped (or tried).
    #[cfg(test)]
    pub(crate) fn mapped(&self) -> usize {
        self.mapped.load(Ordering::Relaxed)
    }

    /// The craft-fonts faces whose files this folder holds, in manifest order.
    pub(crate) fn craft_faces(&'static self) -> Vec<EmbeddedFace> {
        self.craft_faces_of(FACES, ROLES)
    }

    fn craft_faces_of(&'static self, faces: &[ServedFace], roles: &[(&str, &str, u32, &'static str)]) -> Vec<EmbeddedFace> {
        faces
            .iter()
            .filter_map(|f| {
                let bytes = self.face(f.url, f.index)?;
                let role = roles
                    .iter()
                    .find(|&&(family, style, index, _)| (family, style, index) == (f.family, f.style, f.index))
                    .map(|&(_, _, _, role)| role);
                Some(EmbeddedFace { family: f.family, style: f.style, scripts: f.scripts, index: f.index, bytes, role })
            })
            .collect()
    }

    /// The bytes of the `assets/fonts` file `name` (one of [`list::BUNDLED_FONTS`]) when its face can
    /// be read (see [`Folder::face`]).
    #[cfg_attr(not(feature = "bundled-fonts"), allow(dead_code))]
    pub(crate) fn bundled(&'static self, name: &str) -> Option<&'static [u8]> {
        self.face(&list::bundled_path(name), 0)
    }
}

/// Whether face `index` of `bytes` parses, has the tables egui reads (`head`, `hhea`, `maxp`,
/// `cmap`) and maps at least one character; egui panics on a face it can't parse.
fn face_is_readable(bytes: &[u8], index: u32) -> bool {
    use skrifa::MetadataProvider as _;
    use skrifa::raw::TableProvider as _;
    skrifa::FontRef::from_index(bytes, index).is_ok_and(|font| {
        font.head().is_ok() && font.hhea().is_ok() && font.maxp().is_ok() && font.cmap().is_ok() && font.charmap().mappings().next().is_some()
    })
}

/// The bytes of `input`, at most `size` + 1 of them: a longer input, or one that never ends, gives
/// `size` + 1 bytes. `None` when reading fails.
fn read_at_most(input: impl std::io::Read, size: u64) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    input.take(size.saturating_add(1)).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// Where the folder may be, in order: `VECTORCRAFT_FONTS_DIR` alone when it is set; else beside the
/// executable, in the macOS bundle's `Resources`, under `share/vectorcraft` beside `bin`, and the
/// relocated test build folder and the original build folder when supplied.
fn candidates(override_dir: Option<PathBuf>, build_folder: Option<&Path>) -> Vec<PathBuf> {
    if let Some(dir) = override_dir {
        return vec![dir];
    }
    let mut out = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        let resolved = exe.canonicalize().ok();
        let exes = [Some(exe), resolved];
        for exe in exes.iter().flatten() {
            if let Some(dir) = exe.parent() {
                for c in beside(dir) {
                    if !out.contains(&c) {
                        out.push(c);
                    }
                }
            }
        }
        if let Some(build_folder) = build_folder {
            for exe in exes.iter().flatten() {
                if let Some(path) = relocated_build_folder(exe, build_folder)
                    && path != build_folder
                    && !out.contains(&path)
                {
                    out.push(path);
                }
            }
        }
    }
    out.extend(build_folder.map(Path::to_path_buf));
    out
}

/// A test archive moves the Cargo build directory, while the compiled text crate still carries its
/// original OUT_DIR. Keep the exact package/hash suffix in the directory containing the test binary.
fn relocated_build_folder(exe: &Path, build_folder: &Path) -> Option<PathBuf> {
    let original = build_folder.ancestors().find(|path| path.file_name().is_some_and(|name| name == "build"))?;
    let suffix = build_folder.strip_prefix(original).ok()?;
    let dir = exe.parent()?;
    let runtime = match dir.file_name()?.to_str()? {
        "deps" => dir.parent()?.join("build"),
        "out" => dir.ancestors().find(|path| path.file_name().is_some_and(|name| name == "build"))?.to_path_buf(),
        _ => return None,
    };
    Some(runtime.join(suffix))
}

/// The places beside an executable in `dir` that the packages install the folder to.
fn beside(dir: &Path) -> [PathBuf; 3] {
    [dir.join(list::NAME), dir.join("../Resources").join(list::NAME), dir.join("../share/vectorcraft").join(list::NAME)]
}

/// The first of `candidates` that holds any of `files`.
fn find(candidates: &[PathBuf], files: &[(&str, u64)]) -> Option<PathBuf> {
    candidates.iter().find(|c| files.iter().any(|(path, _)| c.join(path).is_file())).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A font the interface's font stack can read.
    const FONT: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");

    fn leak(folder: Folder) -> &'static Folder {
        Box::leak(Box::new(folder))
    }

    /// A folder in a new temporary directory holding `files` (path, bytes).
    fn temp_folder(name: &str, files: &[(&str, &[u8])]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vectorcraft-font-folder-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (path, bytes) in files {
            let file = dir.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, bytes).unwrap();
        }
        dir
    }

    #[test]
    fn a_missing_folder_gives_no_fonts_and_does_not_panic() {
        let folder = leak(Folder::new(None, vec![("bundled/Inter-Regular.ttf", 10)]));
        assert_eq!(folder.bundled("Inter-Regular.ttf"), None);
        let gone = leak(Folder::new(Some(std::env::temp_dir().join("vectorcraft-no-such-font-folder")), vec![("a/A.ttf", 10)]));
        assert_eq!(gone.file("a/A.ttf"), None);
        static SERVED: &[ServedFace] =
            &[ServedFace { family: "A", style: "Regular", scripts: &["Latn"], index: 0, url: "a/A.ttf", size: 10, integrity: "", coverage: &[] }];
        assert!(gone.craft_faces_of(SERVED, &[]).is_empty());
        assert!(find(&[std::env::temp_dir().join("vectorcraft-no-such-font-folder")], &[("a/A.ttf", 10)]).is_none());
    }

    #[test]
    fn folder_faces_keep_their_manifest_roles() {
        let dir = temp_folder("roles", &[("a/A.ttf", FONT), ("b/B.ttf", FONT)]);
        let size = FONT.len() as u64;
        let folder = leak(Folder::new(Some(dir.clone()), vec![("a/A.ttf", size), ("b/B.ttf", size)]).reading(true));
        let served = [
            ServedFace { family: "A", style: "Regular", scripts: &["Latn"], index: 0, url: "a/A.ttf", size, integrity: "", coverage: &[] },
            ServedFace { family: "B", style: "Regular", scripts: &["Latn"], index: 0, url: "b/B.ttf", size, integrity: "", coverage: &[] },
        ];
        let faces = folder.craft_faces_of(&served, &[("A", "Regular", 0, "mono")]);
        assert_eq!(faces.iter().map(|face| face.role).collect::<Vec<_>>(), [Some("mono"), None]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_face_of_the_listed_size_that_does_not_parse_is_skipped_with_a_warning() {
        let zeros = vec![0; FONT.len()];
        let dir = temp_folder("zeros", &[("a/A.ttf", zeros.as_slice()), ("b/B.ttf", FONT)]);
        let size = FONT.len() as u64;
        let folder = leak(Folder::new(Some(dir.clone()), vec![("a/A.ttf", size), ("b/B.ttf", size)]).reading(true));
        let served = [
            ServedFace { family: "A", style: "Regular", scripts: &["Latn"], index: 0, url: "a/A.ttf", size, integrity: "", coverage: &[] },
            ServedFace { family: "B", style: "Regular", scripts: &["Latn"], index: 0, url: "b/B.ttf", size, integrity: "", coverage: &[] },
        ];
        let faces = folder.craft_faces_of(&served, &[]);
        assert_eq!(faces.iter().map(|face| face.family).collect::<Vec<_>>(), ["B"]);
        assert_eq!(folder.face("b/B.ttf", 1), None, "a face index the file lacks");
        assert_eq!(folder.warnings().first(), Some(&format!("font folder: {} has unreadable font data", dir.join("a/A.ttf").display())));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// [`FONT`] with its `cmap` table replaced by `cmap`.
    fn font_with_cmap(cmap: &[u8]) -> Vec<u8> {
        use write_fonts::types::Tag;
        let font = skrifa::FontRef::new(FONT).unwrap();
        let mut builder = write_fonts::FontBuilder::new();
        builder.add_raw(Tag::new(b"cmap"), cmap.to_vec());
        for record in font.table_directory.table_records() {
            let tag = Tag::new(&record.tag().to_be_bytes());
            if !builder.contains(tag) {
                builder.add_raw(tag, font.table_data(record.tag()).unwrap().as_bytes().to_vec());
            }
        }
        builder.build()
    }

    #[test]
    fn a_face_whose_character_map_does_not_parse_is_skipped_with_a_warning() {
        // A `cmap` header with one Windows Unicode record whose format 4 subtable is cut short.
        let cmap = [0, 0, 0, 1, 0, 3, 0, 1, 0, 0, 0, 12, 0, 4, 0, 0xff, 0, 0];
        let broken = font_with_cmap(&cmap);
        assert!(skrifa::FontRef::new(&broken).is_ok_and(|font| skrifa::raw::TableProvider::cmap(&font).is_ok()), "the table header parses");
        let dir = temp_folder("cmap", &[("a/A.ttf", broken.as_slice())]);
        let size = broken.len() as u64;
        let folder = leak(Folder::new(Some(dir.clone()), vec![("a/A.ttf", size)]).reading(true));
        assert!(folder.face("a/A.ttf", 0).is_none(), "a face that maps no character is skipped");
        assert_eq!(folder.warnings(), [format!("font folder: {} has unreadable font data", dir.join("a/A.ttf").display())]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_bundled_face_that_does_not_parse_is_skipped_with_a_warning() {
        let path = list::bundled_path("SourceSerif4-Regular.ttf");
        let broken = font_with_cmap(&[0, 0, 0, 1, 0, 3, 0, 1, 0, 0, 0, 12, 0, 4, 0, 0xff, 0, 0]);
        let dir = temp_folder("bundled-cmap", &[(path.as_str(), broken.as_slice())]);
        let folder = leak(Folder::new(Some(dir.clone()), vec![(Box::leak(path.clone().into_boxed_str()), broken.len() as u64)]).reading(true));
        assert!(folder.bundled("SourceSerif4-Regular.ttf").is_none(), "the document fonts leave out a face that can't be read");
        assert_eq!(folder.warnings(), [format!("font folder: {} has unreadable font data", dir.join(&path).display())]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn files_are_mapped_on_first_use_only_and_once() {
        let dir = temp_folder("lazy", &[("a/A.ttf", b"0123456789"), ("b/B.ttf", b"abcde")]);
        let folder = leak(Folder::new(Some(dir.clone()), vec![("a/A.ttf", 10), ("b/B.ttf", 5)]));
        assert_eq!(folder.mapped(), 0, "nothing is mapped before a face is wanted");
        assert_eq!(folder.file("a/A.ttf"), Some(&b"0123456789"[..]));
        assert_eq!(folder.mapped(), 1, "only the wanted file is mapped");
        let first = folder.file("a/A.ttf").map(<[u8]>::as_ptr);
        assert_eq!(folder.file("a/A.ttf").map(<[u8]>::as_ptr), first, "the same mapping every time");
        assert_eq!(folder.mapped(), 1);
        assert_eq!(folder.file("b/B.ttf"), Some(&b"abcde"[..]));
        assert_eq!(folder.mapped(), 2);
        assert_eq!(folder.file("c/C.ttf"), None, "a file the tables don't list");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_missing_listed_file_records_one_warning() {
        let dir = temp_folder("missing-file", &[("b/B.ttf", b"b")]);
        let folder = leak(Folder::new(Some(dir.clone()), vec![("a/A.ttf", 10), ("b/B.ttf", 1)]));
        assert_eq!(folder.file("a/A.ttf"), None);
        let warnings = [format!("font folder: can't open {}; skipping its fonts", dir.join("a/A.ttf").display())];
        assert_eq!(folder.warnings(), warnings);
        assert_eq!(folder.file("a/A.ttf"), None);
        assert_eq!(folder.warnings(), warnings);
        assert_eq!(folder.warning_count.load(Ordering::Acquire), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unreadable_font_data_records_one_warning_per_file() {
        let path = "a/A.ttf";
        let bytes = b"not a font";
        let dir = temp_folder("unreadable-font", &[(path, bytes)]);
        let folder = leak(Folder::new(Some(dir.clone()), vec![(path, bytes.len() as u64)]).reading(true));
        let data = folder.file(path).unwrap();
        let mut faces = Vec::new();
        for _ in 0..2 {
            let db = crate::FontDb::with_font_dirs(Vec::new());
            db.load_bundled_file(crate::craft_fonts::StaticFont::File(data), &mut faces, folder);
        }
        assert!(faces.is_empty());
        assert_eq!(folder.warnings(), [format!("font folder: {} has unreadable font data", dir.join(path).display())]);
        assert_eq!(folder.warning_count.load(Ordering::Acquire), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn named_pipes_are_skipped_with_warnings() {
        let dir = temp_folder("named-pipes", &[("b/B.ttf", b"b")]);
        let path = "A.ttf";
        let fifo = dir.join(path);
        let id_fifo = dir.join(list::ID_FILE);
        assert!(std::process::Command::new("mkfifo").arg(&id_fifo).arg(&fifo).status().unwrap().success());
        // Each pipe stays open for reading and writing here, so opening it does not block, and the
        // id pipe holds 64 bytes, so reading it does not block either.
        let mut id_pipe = File::options().read(true).write(true).open(&id_fifo).unwrap();
        std::io::Write::write_all(&mut id_pipe, &[b'0'; 64]).unwrap();
        let font_pipe = File::options().read(true).write(true).open(&fifo).unwrap();

        let expected = "0123456789abcdef";
        let id_message = format!("font folder: {} has id <missing or unreadable>, expected {expected}", dir.display());
        assert_eq!(id_warning(&dir, expected), Some(id_message));
        for read in [false, true] {
            let folder = leak(Folder::new(Some(dir.clone()), vec![(path, 1)]).reading(read));
            assert_eq!(folder.file(path), None);
            assert_eq!(folder.warnings(), [format!("font folder: can't open {}; skipping its fonts", fifo.display())]);
        }
        drop((id_pipe, font_pipe));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_repeated_warning_is_recorded_and_counted_once() {
        let folder = Folder::new(None, Vec::new());
        folder.warn("first".into());
        folder.warn("first".into());
        folder.warn("second".into());
        assert_eq!(folder.warnings(), ["first", "second"]);
        assert_eq!(folder.warning_count.load(Ordering::Acquire), 2);
    }

    #[test]
    fn a_file_of_another_size_is_skipped_with_a_warning() {
        let dir = temp_folder("size", &[("a/A.ttf", b"short")]);
        let folder = leak(Folder::new(Some(dir.clone()), vec![("a/A.ttf", 10)]));
        assert_eq!(folder.file("a/A.ttf"), None);
        assert_eq!(folder.warnings(), [format!("font folder: {} has 5 bytes, not 10; skipping its fonts", dir.join("a/A.ttf").display())]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn candidates_find_the_same_build_folder_in_a_relocated_test_archive() {
        let exe = std::env::current_exe().unwrap();
        let dir = exe.parent().unwrap();
        let runtime_build = if dir.file_name().is_some_and(|name| name == "deps") {
            dir.parent().unwrap().join("build")
        } else {
            dir.ancestors().find(|p| p.file_name().is_some_and(|name| name == "build")).unwrap().to_path_buf()
        };
        let suffix = Path::new("vectorcraft-text").join("0123456789abcdef").join("out").join(list::BUILD_DIR);
        let baked = std::env::temp_dir().join("original-cargo-build").join("target").join("debug").join("build").join(&suffix);
        let relocated = runtime_build.join(suffix);
        assert!(candidates(None, Some(&baked)).contains(&relocated));
        assert!(!candidates(None, None).contains(&relocated), "packaged lookup does not search a build directory");
        assert_eq!(candidates(Some(PathBuf::from("chosen-fonts")), Some(&baked)), vec![PathBuf::from("chosen-fonts")]);
    }

    #[test]
    fn relocating_both_cargo_test_binary_layouts_keeps_the_exact_text_build_suffix() {
        let old = Path::new("original/target/debug/build/vectorcraft-text-abc/out/font-folder");
        let modern = Path::new("original/target/debug/build/vectorcraft-text/abc/out/font-folder");
        assert_eq!(
            relocated_build_folder(Path::new("archive/target/debug/deps/vectorcraft_engine-def"), old),
            Some(PathBuf::from("archive/target/debug/build/vectorcraft-text-abc/out/font-folder"))
        );
        assert_eq!(
            relocated_build_folder(Path::new("archive/target/debug/build/vectorcraft-engine/def/out/vectorcraft_engine-def"), modern),
            Some(PathBuf::from("archive/target/debug/build/vectorcraft-text/abc/out/font-folder"))
        );
        assert_eq!(relocated_build_folder(Path::new("installed/bin/vectorcraft"), modern), None);
    }

    #[test]
    fn candidates_append_only_a_supplied_build_folder() {
        let build_folder = PathBuf::from(list::BUILD_DIR);
        let exe = std::env::current_exe().unwrap();
        let dir = exe.parent().unwrap();
        let installed = [dir.join(list::NAME), dir.join("../Resources").join(list::NAME), dir.join("../share/vectorcraft").join(list::NAME)];
        let without_build_folder = candidates(None, None);
        assert!(without_build_folder.starts_with(&installed));
        assert!(!without_build_folder.contains(&build_folder));

        let mut with_build_folder = candidates(None, Some(&build_folder));
        assert_eq!(with_build_folder.pop(), Some(build_folder));
        assert_eq!(with_build_folder, without_build_folder);
    }

    #[test]
    fn the_folder_is_found_where_the_packages_put_it() {
        let root =
            temp_folder("find", &[("app/bin/vectorcraft", b"x"), ("app/share/vectorcraft/fonts/b/B.ttf", b"x"), ("other/fonts/readme.txt", b"x")]);
        // The first listed file is missing; the folder is still found by the second.
        let files = [("a/A.ttf", 1), ("b/B.ttf", 1)];
        // A `fonts` folder without the listed files is passed over.
        let candidates: Vec<PathBuf> = beside(&root.join("other")).into_iter().chain(beside(&root.join("app/bin"))).collect();
        assert_eq!(find(&candidates, &files), Some(root.join("app/bin/../share/vectorcraft/fonts")));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_read_folder_gives_the_same_bytes_as_a_mapped_one() {
        let dir = temp_folder("read", &[("a/A.ttf", b"0123456789")]);
        let folder = leak(Folder::new(Some(dir.clone()), vec![("a/A.ttf", 10)]).reading(true));
        assert_eq!(folder.file("a/A.ttf"), Some(&b"0123456789"[..]));
        let short = leak(Folder::new(Some(dir.clone()), vec![("a/A.ttf", 11)]).reading(true));
        assert_eq!(short.file("a/A.ttf"), None, "the size check applies to read files too");
        let long = leak(Folder::new(Some(dir.clone()), vec![("a/A.ttf", 9)]).reading(true));
        assert_eq!(long.file("a/A.ttf"), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_read_stops_one_byte_past_the_listed_size() {
        /// Zeros without end; the test fails when more than `limit` bytes are asked for.
        struct Endless {
            produced: usize,
            limit: usize,
        }
        impl std::io::Read for Endless {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.produced += buf.len();
                assert!(self.produced <= self.limit, "{} bytes asked for, of an input listed at 10 bytes", self.produced);
                buf.fill(0);
                Ok(buf.len())
            }
        }
        assert_eq!(read_at_most(Endless { produced: 0, limit: 11 }, 10).map(|bytes| bytes.len()), Some(11));
        assert_eq!(read_at_most(&b"0123456789"[..], 10).as_deref(), Some(&b"0123456789"[..]));
    }

    #[test]
    fn a_folder_warns_when_its_id_differs_or_is_missing() {
        let expected = "0123456789abcdef";
        let dir = temp_folder("id", &[(list::ID_FILE, b"0123456789abcdef\n")]);
        assert_eq!(id_warning(&dir, expected), None);
        assert!(id_warning(&dir, "fedcba9876543210").is_some());
        std::fs::remove_file(dir.join(list::ID_FILE)).unwrap();
        assert!(id_warning(&dir, expected).is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(not(embedded_fonts))]
    #[test]
    fn folder_files_include_bundled_faces_only_when_enabled() {
        let face = ServedFace { family: "A", style: "Regular", scripts: &["Latn"], index: 0, url: "A.ttf", size: 10, integrity: "", coverage: &[] };
        assert!(folder_files(&[], false).is_empty());
        assert_eq!(folder_files(std::slice::from_ref(&face), false), [("A.ttf", 10)]);
        assert!(folder_files(&[face], true).len() > 1);
    }

    #[cfg(not(embedded_fonts))]
    #[test]
    fn the_build_folder_holds_every_listed_file() {
        let dir = std::env::var_os("OUT_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env!("OUT_DIR"))).join(list::BUILD_DIR);
        let id = std::fs::read_to_string(dir.join(list::ID_FILE)).unwrap();
        let marked_id = format!("{}{}", list::ID_MARKER, id.trim());
        if cfg!(font_folder_packaged) {
            assert_eq!(ID, format!("{marked_id}:{}", list::PACKAGED_ID_TAG));
        } else {
            assert_eq!(ID, marked_id);
        }
        let files = folder_files(FACES, cfg!(feature = "bundled-fonts"));
        if cfg!(feature = "bundled-fonts") {
            assert_eq!(files.len() - FACES.len(), list::BUNDLED_FONTS.len());
        }
        let folder = leak(Folder::new(Some(dir), files.clone()));
        for (path, _) in &files {
            assert!(folder.file(path).is_some(), "{path}");
        }
        assert_eq!(folder.craft_faces().len(), FACES.len());
    }
}
