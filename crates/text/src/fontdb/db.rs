use craft::font_catalog::{Catalog, FaceData, FontEnv, FontFileError, Os, Source};

use super::build::make_face;
use super::cache::{CanonicalNames, GlyphCache};
use super::demand::DemandFaces;
#[cfg(not(target_arch = "wasm32"))]
use super::dirs::confined_font_dirs;
use super::dirs::system_catalog;
#[cfg(test)]
use super::dirs::with_platform_lister;
#[cfg(not(target_arch = "wasm32"))]
use super::face::file_stamp;
use super::face::{BUNDLED, FileStamp, FontBytes, FontFace, Instances, stamp_current};
#[cfg(not(target_arch = "wasm32"))]
use super::names::SysFallback;
use super::names::{name, pick_native_label};
use super::scan::{enumerate_faces, enumerate_faces_with_status};
#[cfg(test)]
use super::traits::faces_published;
use super::{Arc, AtomicU64, FontDb, HashMap, Mutex, Ordering, Path, PathBuf, RwLock, StringId};
use crate::craft_fonts::{StaticFont, font_of};

/// The next [`FontDb::id`].
static NEXT_ID: AtomicU64 = AtomicU64::new(0);

/// [`FontDb::global`].
static GLOBAL: std::sync::OnceLock<FontDb> = std::sync::OnceLock::new();

/// The fonts a database starts with: the bundled fonts first, then explicitly supplied craft-fonts
/// faces: Japanese (Mincho first), Arabic, Thai, then remaining faces in manifest order. Existing
/// script fallback priorities stay ahead of the additional families users can now pick by name.
fn bundled_fonts() -> impl Iterator<Item = StaticFont> {
    let craft = crate::craft_fonts::document_fonts().into_iter().map(font_of);
    BUNDLED.iter().copied().chain(craft)
}

impl FontDb {
    /// A database holding the bundled fonts, whose system font scan reads `font_dirs` (folders,
    /// read with their subfolders, and font files) and nothing else.
    pub fn with_font_dirs(font_dirs: Vec<PathBuf>) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        return Self { type1_dirs: Some(font_dirs.clone()), ..Self::new(font_dirs_catalog(font_dirs)) };
        #[cfg(target_arch = "wasm32")]
        Self::new(font_dirs_catalog(font_dirs))
    }

    /// A database with no bundled fonts and no system font directories, for tests that control
    /// every face present.
    #[cfg(test)]
    pub(crate) fn empty() -> Self {
        let db = Self::with_font_dirs(vec![]);
        let _ = db.bundled.set(());
        db
    }

    /// [`FontDb::with_font_dirs`] whose every scan also calls `lister` before it reads a folder,
    /// for tests that hold a scan until they let it go on.
    #[cfg(any(test, feature = "test-fonts"))]
    pub(crate) fn with_font_dirs_and_lister(font_dirs: Vec<PathBuf>, lister: craft::font_catalog::Lister) -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            type1_dirs: Some(font_dirs.clone()),
            ..Self::new(font_dirs_catalog(font_dirs).with_lister(lister))
        }
    }

    /// A database with the ordinary bundled faces and the selected web craft fonts.
    #[cfg(test)]
    pub(crate) fn with_craft_fonts_for_test(fonts: Vec<StaticFont>) -> Self {
        let mut db = Self::new(font_dirs_catalog(vec![]));
        db.test_craft_fonts = Some(fonts);
        db
    }

    /// Same scan paths as [`FontDb::global`] (platform lister and font folders), for tests.
    #[cfg(test)]
    pub(crate) fn for_system_scan_test() -> Self {
        Self::new(system_catalog())
    }

    /// A database whose catalog scans the platform folders of `env` and reads the files `lister`
    /// names, as [`FontDb::global`]'s does, with the lister complete or not; for tests.
    #[cfg(test)]
    pub(crate) fn for_platform_lister_test(env: FontEnv, lister: craft::font_catalog::Lister, complete: bool) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        let dirs = craft::font_catalog::font_dirs(&env);
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            type1_dirs: Some(dirs),
            ..Self::new(with_platform_lister(Catalog::new(env).with_font_service(false), lister, complete))
        }
    }

    fn new(catalog: Catalog) -> Self {
        Self {
            faces: RwLock::new(Vec::new()),
            bundled: std::sync::OnceLock::new(),
            demand: DemandFaces::of_this_build(),
            #[cfg(test)]
            test_craft_fonts: None,
            outlines: Mutex::new(HashMap::new()),
            kept_glyphs: Default::default(),
            images: Mutex::new(GlyphCache::default()),
            colours: Mutex::new(GlyphCache::default()),
            catalog: Arc::new(catalog),
            no_installed: std::sync::OnceLock::new(),
            stood_in: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            scan_asked: Default::default(),
            documents: RwLock::new(Vec::new()),
            file_faces: RwLock::new(super::FileFaces::default()),
            canonical_cache: Mutex::new(CanonicalNames::new()),
            file_axes: Mutex::new(Default::default()),
            #[cfg(not(target_arch = "wasm32"))]
            version_scanned: RwLock::new(std::collections::HashSet::new()),
            family_cache: Mutex::new(None),
            menu_cache: Mutex::new(None),
            generation: AtomicU64::new(0),
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            #[cfg(not(target_arch = "wasm32"))]
            sys: Mutex::new(SysFallback { enabled: true, ..Default::default() }),
            instances: Mutex::new(Instances::default()),
            composites: RwLock::new(HashMap::new()),
            custom_classes: Mutex::new(HashMap::new()),
            host: Default::default(),
            host_families_given: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            type1_dirs: None,
            #[cfg(not(target_arch = "wasm32"))]
            type1_cache: Mutex::new(None),
        }
    }

    /// Enable or disable the lazy system-font fallback for characters the loaded fonts lack
    /// (native only; on by default).
    pub fn set_system_fallback(&self, on: bool) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.sys.lock().unwrap_or_else(|e| e.into_inner()).enabled = on;
        }
        #[cfg(target_arch = "wasm32")]
        let _ = on;
    }

    /// Is the lazy system-font fallback on ([`Self::set_system_fallback`])?
    pub(crate) fn system_fallback_on(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.sys.lock().unwrap_or_else(|e| e.into_inner()).enabled
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }

    /// Process-wide database: the bundled fonts, then the installed system fonts, cataloged the
    /// first time a lookup by family name needs them (or ahead of time by
    /// [`FontDb::scan_in_background`]).
    pub fn global() -> &'static FontDb {
        GLOBAL.get_or_init(|| FontDb::new(system_catalog()))
    }

    /// Make `db` the process's [`FontDb::global`]. Whether it is: not when one has been made.
    #[cfg(any(test, feature = "test-fonts"))]
    pub(crate) fn make_global(db: FontDb) -> bool {
        GLOBAL.set(db).is_ok()
    }

    /// [`FontDb::global`] when it has been made, without making it.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn global_if_made() -> Option<&'static FontDb> {
        GLOBAL.get()
    }

    /// The installed fonts this database finds by name, shared with the framework's font menus and
    /// pickers. Its lookups wait for its first scan ([`FontDb::scan_in_background`]).
    ///
    /// It holds the bundled fonts as [`Source::Bundled`] faces, so font pickers list them. It reads
    /// them from the binary or the font folder in place, or from the one copy a packed font is
    /// unpacked to when its data is asked for.
    pub fn catalog(&self) -> &Arc<Catalog> {
        self.load_bundled();
        &self.catalog
    }

    pub(super) fn read_faces(&self) -> std::sync::RwLockReadGuard<'_, Vec<Arc<FontFace>>> {
        self.load_bundled();
        self.faces.read().unwrap_or_else(|e| e.into_inner())
    }

    /// The loaded faces to change, with the built-in ones already among them.
    pub(crate) fn write_faces(&self) -> std::sync::RwLockWriteGuard<'_, Vec<Arc<FontFace>>> {
        self.load_bundled();
        self.faces.write().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Set up the bundled faces only when something reads or changes the font lists.
    fn load_bundled(&self) {
        self.bundled.get_or_init(|| {
            let mut faces = Vec::new();
            #[cfg(test)]
            match &self.test_craft_fonts {
                Some(craft) => self.load_bundled_files(BUNDLED.iter().copied().chain(craft.iter().copied()), &mut faces),
                None => self.load_bundled_files(bundled_fonts(), &mut faces),
            }
            #[cfg(not(test))]
            self.load_bundled_files(bundled_fonts(), &mut faces);
            *self.faces.write().unwrap_or_else(std::sync::PoisonError::into_inner) = faces;
        });
    }

    fn load_bundled_files(&self, files: impl IntoIterator<Item = StaticFont>, faces: &mut Vec<Arc<FontFace>>) {
        for font in files {
            self.load_bundled_file(
                font,
                faces,
                #[cfg(not(target_arch = "wasm32"))]
                &crate::font_folder::FOLDER,
            );
        }
    }

    /// Loads document faces and registers the file in the catalog for font pickers. A packed font is not
    /// unpacked for either.
    pub(crate) fn load_bundled_file(
        &self,
        font: StaticFont,
        faces: &mut Vec<Arc<FontFace>>,
        #[cfg(not(target_arch = "wasm32"))] folder: &crate::font_folder::Folder,
    ) {
        let (styles, mut unreadable) = enumerate_faces_with_status(font.metadata());
        for (i, spec) in styles {
            if let Some(f) = make_face(FontBytes::Static(font, i), spec, None) {
                faces.push(Arc::new(f));
            } else {
                unreadable = true;
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if unreadable {
            folder.warn_unreadable(font.metadata());
        }
        #[cfg(target_arch = "wasm32")]
        let _ = unreadable;
        let added = match font {
            StaticFont::File(bytes) => self.catalog.add_static(bytes, Source::Bundled),
            StaticFont::Packed(packed) => self.catalog.add_unpacked_later(packed.metadata(), move || packed.bytes().ok(), Source::Bundled),
        };
        if let Err(e) = added {
            log::warn!("a bundled font is not in the font catalog: {e}");
        }
    }

    /// Fonts were added or the catalog changed: cached family lists and [`FontDb::canonical`]'s
    /// answers are stale.
    pub(super) fn changed(&self) {
        *self.family_cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.canonical_cache.lock().unwrap_or_else(|e| e.into_inner()).clear();
        *self.file_axes.lock().unwrap_or_else(|e| e.into_inner()) = Default::default();
        self.generation.fetch_add(1, Ordering::Relaxed);
    }

    /// A number that changes whenever the available fonts do (fonts added, system fonts
    /// rescanned, here or by the catalog's own watch), and when a host gives its font indexes, so
    /// type set in their families is laid out again ([`FontDb::set_host_indexes`]): lists built from [`FontDb::family_list`] are
    /// current while it doesn't. While a guard of this thread lends composite fonts other than the
    /// ones the database holds ([`FontDb::lend_composite_fonts`]), it is a number of its own for
    /// those definitions.
    pub fn generation(&self) -> u64 {
        self.lent_generation(self.own_generation())
    }

    /// [`FontDb::generation`] without a loan's: the database's count, its catalog's and
    /// [`FontDb::late_scans`].
    pub(crate) fn own_generation(&self) -> u64 {
        // Each counts up from 0, so their sum moves whenever one does.
        let changes = self.generation.load(Ordering::Relaxed).wrapping_add(self.catalog.generation()).wrapping_add(self.late_scans());
        // A thread that waits for the scan doesn't take what others made without the installed fonts.
        if self.stands_in() && !self.answers_without_installed() { changes ^ (1 << 63) } else { changes }
    }

    /// A number no other database made in this process has: with [`FontDb::generation`], it tells
    /// what a list built from a database was built from.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Family names available (loaded, installed on the system or used from a document's own file),
    /// sorted and deduplicated.
    pub fn families(&self) -> Vec<String> {
        self.family_list().to_vec()
    }

    /// [`FontDb::families`], shared: cheap to call every frame.
    pub fn family_list(&self) -> Arc<[String]> {
        // The catalog's list is the same `Arc` until it rescans (here or in its watch).
        let installed = self.lookup_catalog().families();
        let mut cache = self.family_cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((from, list)) = cache.as_ref()
            && Arc::ptr_eq(from, &installed)
        {
            return list.clone();
        }
        let mut v: Vec<String> = self.read_faces().iter().map(|f| f.family.clone()).collect();
        v.extend(installed.iter().cloned());
        v.extend(self.document_faces().iter().map(|f| f.family.clone()));
        v.sort_by_key(|a| a.to_lowercase());
        v.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        let list: Arc<[String]> = v.into();
        *cache = Some((installed, list.clone()));
        list
    }

    /// The families font menus and lists show: [`FontDb::family_list`] without the system's hidden
    /// families. Those are the families whose names start with "." (macOS keeps ".SF NS",
    /// ".LastResort" and others for its own interface, and Mac apps don't list them), and the
    /// installed families the catalog leaves out of [`Catalog::listed_families`] (on macOS, fonts
    /// the system keeps for documents only and fonts the user turned off). A loaded family the
    /// catalog does not hold, such as a font added from bytes, is listed. Hidden families still
    /// resolve by name, for documents and fallbacks that name them. The composite fonts
    /// ([`FontDb::composite_font_names`]) come first, and an installed family of the same name (in
    /// any case) is not listed again: the name means the composite font. While a guard of this
    /// thread lends composite fonts ([`FontDb::lend_composite_fonts`]), those are listed and not the
    /// database's, and the list is built at each call. Otherwise it is cheap to call every frame.
    pub fn menu_family_list(&self) -> Arc<[String]> {
        let all = self.family_list();
        if self.lends() {
            return self.menu_families_of(&all);
        }
        let mut cache = self.menu_cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((from, list)) = cache.as_ref()
            && Arc::ptr_eq(from, &all)
        {
            return list.clone();
        }
        // A rescan that changes which families the catalog lists also gives `all` a new list, so the
        // cache is rebuilt then.
        let list = self.menu_families_of(&all);
        *cache = Some((all, list.clone()));
        list
    }

    /// [`FontDb::menu_family_list`] built from `all`, the families [`FontDb::family_list`] gives.
    fn menu_families_of(&self, all: &[String]) -> Arc<[String]> {
        let key = |f: &str| f.to_ascii_lowercase();
        let catalog = self.lookup_catalog();
        let cataloged: std::collections::HashSet<String> = catalog.families().iter().map(|f| key(f)).collect();
        let listed: std::collections::HashSet<String> = catalog.listed_families().iter().map(|f| key(f)).collect();
        let shown = |f: &&String| !f.starts_with('.') && (listed.contains(&key(f)) || !cataloged.contains(&key(f)));
        composites_first(self.composite_names_in_use(), all.iter().filter(shown).cloned())
    }

    /// Whether the installed fonts are cataloged, so lookups by family name no longer wait for
    /// the scan. Always true on wasm, which has no installed fonts.
    pub fn installed_fonts_ready(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.catalog.is_ready()
        }
        #[cfg(target_arch = "wasm32")]
        true
    }

    /// [`FontDb::menu_family_list`] without waiting for the installed fonts' scan: until it ends,
    /// the families already loaded (the bundled fonts and any loaded meanwhile), sorted, without
    /// the families whose names start with "." (which other families the system hides is known
    /// once the scan ends). For what is built every frame, such as the menu bar's Type › Font, so the
    /// window's first frame doesn't wait for the scan of a large font library (#5483).
    /// [`FontDb::generation`] changes when the scan ends.
    pub fn menu_family_list_now(&self) -> Arc<[String]> {
        if self.installed_fonts_ready() {
            return self.menu_family_list();
        }
        let documents = self.document_faces();
        let mut v: Vec<String> = self.read_faces().iter().chain(&documents).map(|f| f.family.clone()).filter(|f| !f.starts_with('.')).collect();
        v.sort_by_key(|a| a.to_lowercase());
        v.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        composites_first(self.composite_names_in_use(), v.into_iter())
    }

    /// How a font menu labels `family`: the English name when `native` is `None` (Preferences ›
    /// Type › Show Font Names in English, the default), else the font's native-language name when it
    /// has one. Of names in several languages it takes the one in the interface language `native`
    /// (a code such as `ja` or `zh-hant`), else the first the font lists. The document and commands
    /// still use the English family ([`Self::canonical`]). A composite font has its own name, also
    /// when an installed family shares it.
    pub fn family_display_name(&self, family: &str, native: Option<&str>) -> String {
        if let Some(composite) = self.composite_font(family) {
            return composite.name.clone();
        }
        let (family, _) = self.canonical(family, "");
        let Some(language) = native else { return family };
        let names_of = |faces: &[Arc<FontFace>]| faces.iter().find(|f| f.family.eq_ignore_ascii_case(&family)).map(|f| f.family_names.clone());
        // An installed family's names first, which the catalog reads in more encodings than a loaded
        // face has them, so that the label stays the same once a face is loaded (every face of a
        // family has the same names: one is enough). `resolve` can also find another family, by a
        // legacy or full name.
        let installed = self.lookup_catalog().resolve(&family, "").filter(|(f, _)| f.family.eq_ignore_ascii_case(&family));
        let mut names = installed.map(|(f, _)| f.localized_families).unwrap_or_default();
        let loaded = names_of(&self.read_faces());
        names.extend(loaded.iter().flat_map(|names| names.iter().cloned()));
        let label = pick_native_label(&family, language, &names);
        let label = label.or_else(|| pick_native_label(&family, language, &names_of(&self.document_faces())?));
        label.unwrap_or(family)
    }

    /// Style names available for `family`: upright styles by weight, then italics. A composite font
    /// has none, also when an installed family shares its name: its parts name their own styles.
    pub fn styles(&self, family: &str) -> Vec<String> {
        if self.composite_font(family).is_some() {
            return Vec::new();
        }
        let (family, _) = self.canonical(family, "");
        let family = family.as_str();
        let mut v: Vec<(bool, f32, String)> = Vec::new();
        // Each style once, as its first loaded version describes it (versions can disagree on weight).
        for f in self.read_faces().iter().filter(|f| f.family.eq_ignore_ascii_case(family)) {
            if !v.iter().any(|(_, _, s)| s.eq_ignore_ascii_case(&f.style)) {
                v.push((f.italic, f.weight, f.style.clone()));
            }
        }
        for f in self.lookup_catalog().styles(family) {
            if !v.iter().any(|(_, _, s)| s.eq_ignore_ascii_case(&f.style)) {
                v.push((f.italic, f.weight, f.style));
            }
        }
        for f in self.document_faces().iter().filter(|f| f.family.eq_ignore_ascii_case(family)) {
            if !v.iter().any(|(_, _, s)| s.eq_ignore_ascii_case(&f.style)) {
                v.push((f.italic, f.weight, f.style.clone()));
            }
        }
        v.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
        v.dedup_by(|a, b| a.2 == b.2);
        v.into_iter().map(|t| t.2).collect()
    }

    /// The style a style-less request gets for `family`: its face nearest an upright Regular of
    /// normal width ([`super::build::StyleAsked`]), by the
    /// catalog's or the loaded faces' metadata. Unlike [`FontDb::face`] it reads no font files, so
    /// the closest styles of many families cost little. A composite font has none, as in
    /// [`FontDb::styles`].
    pub fn closest_style(&self, family: &str) -> Option<String> {
        if self.composite_font(family).is_some() {
            return None;
        }
        let (family, _) = self.canonical(family, "");
        let family = family.as_str();
        let asked = super::build::StyleAsked::new("");
        let mut best: Option<(super::build::StyleRank, String)> = None;
        let mut consider = |rank: super::build::StyleRank, style: &str| {
            if best.as_ref().is_none_or(|(b, _)| super::build::rank_order(&rank, b).is_lt()) {
                best = Some((rank, style.to_string()));
            }
        };
        let mut loaded = std::collections::HashSet::new();
        for f in self.read_faces().iter().filter(|f| f.family.eq_ignore_ascii_case(family)) {
            consider(asked.face_rank(f), &f.style);
            loaded.insert(super::names::norm(&f.style));
        }
        // A cataloged face whose style is loaded is left to the loaded face, as a lookup leaves it
        // when it decides whether to load the family ([`FontDb::nearer_unloaded`]).
        for f in self.lookup_catalog().styles(family).into_iter().filter(|f| !loaded.contains(&super::names::norm(&f.style))) {
            consider(asked.rank(f.width, f.weight, f.italic, &f.style), &f.style);
        }
        // A document's own face answers as in a lookup ([`FontDb::face`]): for a family with no other
        // face, or where its style is an exact match and the nearest other face's isn't.
        let own = best.map(|(_, style)| style);
        if own.as_ref().is_some_and(|style| super::build::answers_style(style, "")) {
            return own;
        }
        match super::document::find_in(&self.document_faces(), family, "") {
            Some(f) if own.is_none() || super::document::names_style(&f, "") => Some(f.style.clone()),
            _ => own,
        }
    }

    /// Add a user font (TTF/OTF/TTC bytes). Returns the number of faces added (0 if unparseable or
    /// every face was already present).
    pub fn add_font(&self, bytes: Vec<u8>) -> usize {
        self.add_font_from(bytes, None, None)
    }

    /// [`FontDb::add_font`] for a file that the web build fetches. Its faces also join a loaded face of the same family,
    /// style and version that lacks some of their characters, such as a subset that the user added.
    pub fn add_served_font(&self, bytes: Vec<u8>) -> usize {
        self.add_fonts_unless([(bytes, None, None)], FontFace::covers_font)
    }

    /// Add user-supplied bytes for this session to both the catalog used by font pickers and
    /// the loaded faces used to draw documents. Both share the catalog's file data.
    pub fn add_session_font(&self, bytes: Vec<u8>) -> Result<usize, FontFileError> {
        let candidates = enumerate_faces(&bytes);
        #[cfg(any(test, feature = "test-fonts"))]
        let _change = (!candidates.is_empty()).then(crate::test_fonts::font_change);
        let catalog = self.catalog();
        let mut faces = self.write_faces();
        let mut candidates = candidates;
        candidates.retain(|(index, spec)| {
            let Ok(font) = skrifa::FontRef::from_index(&bytes, *index) else { return false };
            let supported = [b"glyf", b"CFF ", b"CFF2", b"VARC"].iter().any(|tag| font.table_data(skrifa::Tag::new(tag)).is_some())
                || crate::bitmap::has_colour_bitmaps(&font);
            let version = name(&font, &[StringId::VERSION_STRING]).unwrap_or_default();
            supported
                && harfrust::FontRef::from_index(&bytes, *index).is_ok()
                && !faces.iter().any(|face| {
                    face.family.eq_ignore_ascii_case(&spec.family) && face.style.eq_ignore_ascii_case(&spec.style) && face.version == version
                })
        });
        if candidates.is_empty() {
            return Ok(0);
        }
        let entries = catalog.add_bytes_with_color_bitmaps(bytes, Source::User, &craft::font_catalog::Limits::default())?;
        let Some(entry) = entries.first() else { return Ok(0) };
        let data = catalog.load(entry)?;
        let before = faces.len();
        for (index, spec) in candidates {
            if entries.iter().any(|entry| entry.index == index)
                && let Some(face) = make_face(FontBytes::Catalog(FaceData::from_shared(data.bytes.clone(), index)), spec, None)
                && !faces
                    .iter()
                    .any(|f| f.family.eq_ignore_ascii_case(&face.family) && f.style.eq_ignore_ascii_case(&face.style) && f.version == face.version)
            {
                faces.push(Arc::new(face));
            }
        }
        let added = faces.len() - before;
        drop(faces);
        self.changed();
        Ok(added)
    }

    /// [`FontDb::add_font`] for the bytes of the file at `path` (when known), with the file's size
    /// and modification time from just before they were read ([`FontFace::file_stamp`]).
    pub(super) fn add_font_from(&self, bytes: Vec<u8>, path: Option<&Path>, stamp: Option<FileStamp>) -> usize {
        self.add_fonts([(bytes, path.map(Path::to_path_buf), stamp)])
    }

    /// Add the faces of `files` (each file's bytes, the file when known, and its size and
    /// modification time from just before the bytes were read) all at once: a lookup
    /// on another thread finds all of them or none, never a family with only some of its styles
    /// loaded, whose nearest style it would take instead (Arial Bold Italic, the first of Arial's
    /// files, for upright Regular text). None of them are added when one of the files now has
    /// another size or modification time than its stamp, or its metadata can no longer be read.
    /// Returns the number of faces added.
    pub(super) fn add_fonts(&self, files: impl IntoIterator<Item = (Vec<u8>, Option<PathBuf>, Option<FileStamp>)>) -> usize {
        self.add_fonts_unless(files, |_, _| true)
    }

    /// [`FontDb::add_fonts`], where a face with the family, style and version of another one is left out only when
    /// `stands_for` holds for that other face and the new one's font.
    fn add_fonts_unless(
        &self,
        files: impl IntoIterator<Item = (Vec<u8>, Option<PathBuf>, Option<FileStamp>)>,
        stands_for: impl Fn(&FontFace, &skrifa::FontRef<'_>) -> bool,
    ) -> usize {
        // Another version of a family and style is kept: a document may name it (the first one
        // loaded stays the one the family and style alone resolve to).
        let same = |f: &FontFace, family: &str, style: &str, version: &str| {
            f.family.eq_ignore_ascii_case(family) && f.style.eq_ignore_ascii_case(style) && f.version == version
        };
        let mut made: Vec<FontFace> = Vec::new();
        let mut stamps = std::collections::HashSet::new();
        for (bytes, path, stamp) in files {
            let data = Arc::new(bytes);
            for (i, spec) in enumerate_faces(&data) {
                let font = skrifa::FontRef::from_index(&data, i).ok();
                let version = font.as_ref().and_then(|font| name(font, &[StringId::VERSION_STRING])).unwrap_or_default();
                let present = |f: &FontFace| same(f, &spec.family, &spec.style, &version) && font.as_ref().is_none_or(|font| stands_for(f, font));
                if self.read_faces().iter().any(|f| present(f)) || made.iter().any(present) {
                    continue;
                }
                if let Some(mut f) = make_face(FontBytes::Catalog(FaceData::from_owned(data.clone(), i)), spec, path.clone()) {
                    f.file_stamp = stamp.filter(|_| path.is_some());
                    made.push(f);
                }
            }
            stamps.insert((path, stamp));
        }
        #[cfg(any(test, feature = "test-fonts"))]
        let _change = (!made.is_empty()).then(crate::test_fonts::font_change);
        let mut faces = self.write_faces();
        // A file written again since its stamp was taken: none of the faces join, and the next
        // lookup reads the files as they are now.
        let mut stale = false;
        for (path, stamp) in stamps {
            stale |= !stamp_current(path.as_deref(), stamp);
        }
        if stale {
            made.clear();
        }
        let before = faces.len();
        for f in made {
            // Another thread may have added the same face meanwhile.
            let present = |g: &FontFace| same(g, &f.family, &f.style, &f.version) && f.metadata().is_none_or(|font| stands_for(g, &font));
            if !faces.iter().any(|g| present(g)) {
                faces.push(Arc::new(f));
            }
        }
        let added = faces.len() - before;
        drop(faces);
        #[cfg(test)]
        faces_published();
        if stale {
            // The generation changes: a change guard as for faces added, when none is held yet.
            #[cfg(any(test, feature = "test-fonts"))]
            let _change = crate::test_fonts::font_change();
            self.files_written_again();
        }
        if added > 0 {
            self.changed();
        }
        added
    }

    /// A font file was written again while a lookup read it: the families whose other versions were
    /// looked for, and the characters no font covered, are looked for again at the next lookup, as
    /// after a rescan ([`FontDb::load_system_fonts`]), and [`FontDb::generation`] changes, so type
    /// laid out without the file's faces is laid out again. The count of searches of every
    /// installed file for a character is kept; the next rescan resets it.
    fn files_written_again(&self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            // The count moves before the record is cleared: a family recorded as read meanwhile
            // either is cleared or sees the new count ([`FontDb::load_family_for_style`] checks it
            // under the record's lock, taking `sys` inside it, so `sys` is released first here).
            {
                self.sys.lock().unwrap_or_else(|e| e.into_inner()).forget_misses();
            }
            self.version_scanned.write().unwrap_or_else(|e| e.into_inner()).clear();
        }
        self.changed();
    }

    /// Catalog the installed fonts unless that has been done: the first caller scans the font
    /// folders, any other waits for that scan to finish, as every catalog lookup does.
    #[cfg(any(test, feature = "test-fonts"))]
    pub(crate) fn ensure_catalog(&self) {
        let _ = self.catalog().families();
    }

    /// Catalog the installed fonts on a background thread, so the first lookup by family name
    /// (opening a file, the font menus) doesn't wait for the scan. A no-op once this or a lookup
    /// that doesn't wait has started it, and on wasm.
    pub fn scan_in_background(&'static self) {
        // A failed spawn leaves the scan to the first lookup that waits for it.
        self.start_first_scan();
    }

    /// Scan the font folders again (fonts installed or removed since), cataloging the faces
    /// found (native only). Font data is loaded when a cataloged family is first resolved. Faces
    /// loaded from files the scan no longer finds, and from files written again since they were
    /// read (another size or modification time), are dropped; the next lookup loads the file as it
    /// is now. All cached file coverage is cleared because a replacement may have the same stamp.
    /// Returns the number of installed faces cataloged.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load_system_fonts(&self) -> usize {
        // The first scan waits for nothing: a guard is made only for a database already cataloged.
        #[cfg(any(test, feature = "test-fonts"))]
        let _change = self.catalog.is_ready().then(crate::test_fonts::font_change);
        // The first scan, or a rescan once it is done (never both at once). The count is of the installed faces: the
        // catalog's less the bundled faces no installed file also has.
        let catalog = self.catalog();
        let cataloged = catalog.rescan();
        let bundled_only = catalog.faces().iter().filter(|f| f.source == Source::Bundled && catalog.versions(f).len() == 1).count();
        let n = cataloged.saturating_sub(bundled_only);
        // Files may have been installed since: other versions are looked for again, in the catalog
        // the rescan published. A version lookup made during the scan read the previous one.
        self.version_scanned.write().unwrap_or_else(|e| e.into_inner()).clear();
        let installed: std::collections::HashSet<PathBuf> = catalog.faces().iter().flat_map(|f| catalog.versions(f)).filter_map(|f| f.path).collect();
        // Faces loaded from a file this scan did not catalog, as a face or a version of one (the font was removed, or its folder
        // is no longer read) are dropped with their outlines. A family with no face left and no
        // cataloged file leaves the lists, and type set in it resolves to the fallback font. A face
        // without a file (bundled, or added as bytes) stays. Faces whose file now has another size
        // or modification time than when it was read (a font exported again under the same name),
        // or whose file's metadata can no longer be read, are dropped too: the next lookup of the
        // family loads the file as it is now. So are faces read when the file's metadata could not
        // be read, once it can: loaded again, they carry the file's stamp.
        let mut stamps: HashMap<PathBuf, Option<FileStamp>> = HashMap::new();
        let mut dropped = std::collections::HashSet::new();
        self.write_faces().retain(|f| {
            let keep =
                f.path.as_ref().is_none_or(|p| installed.contains(p) && *stamps.entry(p.clone()).or_insert_with(|| file_stamp(p)) == f.file_stamp);
            if !keep {
                dropped.insert(f.id);
            }
            keep
        });
        if !dropped.is_empty() {
            log::debug!("dropped {} font faces whose files are no longer installed or were written again", dropped.len());
            self.forget_faces(dropped);
            // A face of a host's index that arrived while an installed file drew it may be gone.
            self.forget_host_faces_loaded();
        }
        // A font installed since may cover the characters no font did: they are looked for again.
        {
            let mut sys = self.sys.lock().unwrap_or_else(|e| e.into_inner());
            sys.forget_misses();
            sys.coverage.clear();
            sys.file_searches = 0;
            sys.shaping_searches = 0;
        }
        self.changed();
        n
    }

    /// Drop what was made from the faces with the ids `dropped`, which the database no longer holds:
    /// the faces instanced from them at other axis settings, the faces instanced from those in turn,
    /// and the outlines of all of them. Instances of faces that stay are kept.
    pub(super) fn forget_faces(&self, mut dropped: std::collections::HashSet<u32>) {
        {
            let mut inst = self.instances.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                let instanced: Vec<u32> = inst.recipes.iter().filter(|(_, (base, _))| dropped.contains(base)).map(|(id, _)| *id).collect();
                if instanced.is_empty() {
                    break;
                }
                for id in instanced {
                    inst.recipes.remove(&id);
                    inst.live.remove(&id);
                    dropped.insert(id);
                }
            }
            inst.ids.retain(|(base, _), _| !dropped.contains(base));
        }
        self.outlines.lock().unwrap_or_else(|e| e.into_inner()).retain(|(id, _), _| !dropped.contains(id));
    }

    /// Whether fonts were installed, removed or written again since the last scan (a font folder
    /// it read changed, a new one is to be read, or a font file it read has another size or
    /// modification time), for [`FontDb::load_system_fonts`] to catalog them. Costs a look at the
    /// metadata of each folder the scan read and of up to 8,192 of its font files, not a scan.
    /// `false` before the first scan and on wasm.
    pub fn installed_fonts_changed(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.catalog.installed_fonts_changed()
        }
        #[cfg(target_arch = "wasm32")]
        false
    }
}

/// A font menu's families: `composites`, then those of `installed` that no composite font's name
/// (in any case) hides.
fn composites_first(composites: Vec<String>, installed: impl Iterator<Item = String>) -> Arc<[String]> {
    let hidden: std::collections::HashSet<String> = composites.iter().map(|name| name.to_lowercase()).collect();
    composites.into_iter().chain(installed.filter(|family| !hidden.contains(&family.to_lowercase()))).collect()
}

/// [`FontDb::with_font_dirs`]'s catalog: it reads `font_dirs` (folders with their subfolders, and
/// font files) and no platform folders, font store or font service.
pub(super) fn font_dirs_catalog(font_dirs: Vec<PathBuf>) -> Catalog {
    let catalog = Catalog::new(FontEnv { os: Os::None, ..FontEnv::default() }).with_font_service(false);
    // A path that isn't a folder is a font file named by itself, read whatever its name (font
    // services keep fonts in files without an extension); one that becomes a folder is read as one.
    let (folders, files): (Vec<PathBuf>, Vec<PathBuf>) = font_dirs.into_iter().partition(|p| p.is_dir());
    let catalog = catalog.with_lister(Arc::new(move || files.clone()));
    #[cfg(not(target_arch = "wasm32"))]
    catalog.set_confined_dirs(confined_font_dirs());
    catalog.set_app_dirs(folders);
    catalog
}
