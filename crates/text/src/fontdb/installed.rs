//! Installed faces that nothing has loaded yet, read for one search without adding them to the
//! database (Retype's matching, `vectorcraft_text::retype`).

#[cfg(not(target_arch = "wasm32"))]
use craft::font_catalog::Catalog;
use craft::font_catalog::FaceInfo;

#[cfg(not(target_arch = "wasm32"))]
use super::Path;
#[cfg(not(target_arch = "wasm32"))]
use super::build::make_face;
use super::face::VariationAxis;
#[cfg(not(target_arch = "wasm32"))]
use super::face::{FileStamp, FontBytes, file_stamp};
#[cfg(not(target_arch = "wasm32"))]
use super::scan::{cataloged_fonts, enumerate_faces};
use super::{Arc, FontDb, FontFace, PathBuf};

/// One style of an installed family that is not loaded: no loaded face has its family and style.
#[derive(Clone, Debug, PartialEq)]
pub struct InstalledFace {
    pub family: String,
    pub style: String,
    /// The font file holding it (a suitcase font's file, whose fonts are in its resource fork).
    pub path: PathBuf,
    /// The file's length in bytes (a suitcase font's resource fork's), when the scan read it.
    pub len: u64,
    /// The cataloged face, which the file is read through ([`FontDb::read_unloaded_faces`]).
    #[cfg(not(target_arch = "wasm32"))]
    info: FaceInfo,
}

impl FontDb {
    /// The installed faces no loaded face has the family and style of, by family name and then
    /// style, as the font scan cataloged them. Reading the list reads no font file. Empty on wasm,
    /// where no fonts are installed.
    pub fn unloaded_installed_faces(&self) -> Vec<InstalledFace> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            // The catalog first: the first scan takes the faces' lock, which a guard held here would block.
            // The bundled faces have no file to read. The catalog lists a bundled face ahead of an
            // installed file of the same face, so each face's file is its first installed version.
            let catalog = self.lookup_catalog();
            let cataloged: Vec<(String, String, PathBuf, FaceInfo)> = catalog
                .faces()
                .iter()
                .filter_map(|f| {
                    let (path, info) = catalog
                        .versions(f)
                        .into_iter()
                        .filter(|v| v.source != craft::font_catalog::Source::Bundled)
                        .find_map(|v| Some((v.path.clone()?, v)))?;
                    Some((f.family.clone(), f.style.clone(), path, info))
                })
                .collect();
            let unloaded: Vec<(String, String, PathBuf, FaceInfo)> = {
                let loaded = self.read_faces();
                let is_loaded =
                    |family: &str, style: &str| loaded.iter().any(|f| f.family.eq_ignore_ascii_case(family) && f.style.eq_ignore_ascii_case(style));
                cataloged.into_iter().filter(|(family, style, ..)| !is_loaded(family, style)).collect()
            };
            let mut out: Vec<InstalledFace> =
                unloaded.into_iter().map(|(family, style, path, info)| InstalledFace { family, style, len: file_len(&path), path, info }).collect();
            out.sort_by(|a, b| {
                a.family
                    .to_lowercase()
                    .cmp(&b.family.to_lowercase())
                    .then_with(|| a.style.to_lowercase().cmp(&b.style.to_lowercase()))
                    .then(a.path.cmp(&b.path))
            });
            out
        }
        #[cfg(target_arch = "wasm32")]
        {
            vec![]
        }
    }

    /// The faces in the font file that holds `faces`, faces [`Self::unloaded_installed_faces`]
    /// listed with one path, read for one search and not added to the database, with the bytes
    /// read: no faces when the file, or a suitcase font's resource fork, is longer than `max_len`
    /// bytes ([`UnloadedFile::too_long`]) or holds no font, or when the file was found in a confined
    /// folder ([`super::set_user_font_dirs_confined`]) and is now outside it. Of a suitcase font,
    /// only the fonts `faces` are in are read. Each face read has an id of its own, which no loaded
    /// face has, and the path of `faces`. Empty on wasm.
    pub fn read_unloaded_faces(&self, faces: &[InstalledFace], max_len: u64) -> UnloadedFile {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let Some(path) = faces.first().map(|f| f.path.as_path()) else { return UnloadedFile::default() };
            let infos: Vec<FaceInfo> = faces.iter().filter(|f| f.path == path).map(|f| f.info.clone()).collect();
            read_faces_of(self.catalog(), path, &infos, max_len)
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (faces, max_len);
            UnloadedFile::default()
        }
    }

    /// The Variable Font axes of the fonts in the file that holds `face`, a face of
    /// [`Self::catalog`], each with its index in the catalog: read as [`Self::read_unloaded_faces`]
    /// reads the file, of a suitcase font only the font `face` is in. Empty on wasm.
    pub(super) fn read_file_axes(&self, face: &FaceInfo, max_len: u64) -> Vec<(u32, Vec<VariationAxis>)> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let Some(path) = face.path.as_deref() else { return vec![] };
            let read = read_faces_of(self.catalog(), path, std::slice::from_ref(face), max_len);
            // A suitcase font's index is its place in the fork, and each font read from there is a file of its own.
            let suitcase = crate::suitcase::is_suitcase(path);
            read.faces.iter().map(|f| (if suitcase { face.index } else { f.index }, f.axes())).collect()
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (face, max_len);
            vec![]
        }
    }

    /// Tests: [`Self::read_unloaded_faces`] for every face of the font file at `path`, whether or
    /// not this database's scan reads it.
    #[cfg(all(any(test, feature = "test-fonts"), not(target_arch = "wasm32")))]
    pub fn read_unloaded_file(&self, path: &Path, max_len: u64) -> UnloadedFile {
        let catalog = super::db::font_dirs_catalog(vec![path.to_path_buf()]);
        read_faces_of(&catalog, path, &catalog.faces(), max_len)
    }
}

/// The faces in the font file at `path` that holds `infos`, faces of `catalog`
/// ([`FontDb::read_unloaded_faces`]).
#[cfg(not(target_arch = "wasm32"))]
fn read_faces_of(catalog: &Catalog, path: &Path, infos: &[FaceInfo], max_len: u64) -> UnloadedFile {
    // Read before the bytes, so a face loaded from them ([`FontDb::load_read_face`]) leaves at the
    // next rescan once the file is written again ([`FontDb::load_system_fonts`]).
    let stamp = file_stamp(path);
    let read = cataloged_fonts(catalog, infos, max_len);
    unloaded((read.fonts, read.bytes, read.too_long), path, None, stamp)
}

/// What [`FontDb::read_unloaded_faces`] read from one font file.
#[derive(Default)]
pub struct UnloadedFile {
    /// The faces read, not loaded.
    pub faces: Vec<Arc<FontFace>>,
    /// The bytes read from the file, those of a file longer than the limit included (at most one
    /// past it). A suitcase font's fork counts once for each font looked for in it.
    pub bytes: u64,
    /// The file, or the fork read once for each font, is longer than the limit: no face was read.
    pub too_long: bool,
}

impl FontDb {
    /// Load `face`, a face [`Self::read_unloaded_faces`] read, without reading its file again or
    /// the family's other files: it joins the loaded faces, unless a face of its family, style and
    /// version is loaded already, which is returned instead, or `None` when that face's file has
    /// changed since it was loaded. `None`, with nothing loaded or returned, when the file `face`
    /// was read from now has another size or modification time than then, or its metadata can no
    /// longer be read: the next read of the file reads it as it is now. A face read without a
    /// stamp joins, and the next rescan checks it ([`FontDb::load_system_fonts`]).
    pub fn load_read_face(&self, face: Arc<FontFace>) -> Option<Arc<FontFace>> {
        let mut faces = self.write_faces();
        if !face.file_unchanged() {
            return None;
        }
        if let Some(f) = faces.iter().find(|f| same_names(f, &face)) {
            return f.file_unchanged().then(|| f.clone());
        }
        faces.push(face.clone());
        drop(faces);
        self.changed();
        Some(face)
    }

    /// Load `faces` together under one write lock. Each face comes from [`Self::read_unloaded_faces`]
    /// or [`Self::read_face_as_loaded`]. Each entry in `read` is the original installed face for the
    /// corresponding entry in `faces`. If an entry in `read` is missing, use the face from `faces`.
    /// Under the same lock, check both files for changes in size or modification time and for
    /// unreadable metadata. Also check for a different face of the same family, style and version
    /// already loaded or earlier in `faces`, and that a face used in place of the one in `read` is still
    /// loaded. If any check fails, return the affected indices in `faces` without loading any faces.
    /// Faces that are already loaded stay loaded.
    pub fn load_faces_as_read(&self, faces: &[Arc<FontFace>], read: &[Arc<FontFace>]) -> Result<(), Vec<usize>> {
        let mut loaded = self.write_faces();
        let mut stale = vec![];
        for (at, face) in faces.iter().enumerate() {
            let read = read.get(at).unwrap_or(face);
            // A loaded face used in place of the one read must still be loaded: a rescan can have dropped it.
            let read_changed = !Arc::ptr_eq(read, face) && (!read.file_unchanged() || !loaded.iter().any(|f| Arc::ptr_eq(f, face)));
            let other = |f: &&Arc<FontFace>| !Arc::ptr_eq(f, face) && same_names(f, face);
            if read_changed || !face.file_unchanged() || loaded.iter().chain(&faces[..at]).any(|f| other(&f)) {
                stale.push(at);
            }
        }
        if !stale.is_empty() {
            return Err(stale);
        }
        let before = loaded.len();
        for face in faces {
            if !loaded.iter().any(|f| Arc::ptr_eq(f, face)) {
                loaded.push(face.clone());
            }
        }
        let added = loaded.len() > before;
        drop(loaded);
        if added {
            self.changed();
        }
        Ok(())
    }

    /// The face [`Self::load_read_face`] would give for `face` now, without loading it: `None`
    /// when it would give none.
    pub fn read_face_as_loaded(&self, face: &Arc<FontFace>) -> Option<Arc<FontFace>> {
        let loaded = self.read_faces();
        if !face.file_unchanged() {
            return None;
        }
        match loaded.iter().find(|f| same_names(f, face)) {
            Some(f) => f.file_unchanged().then(|| f.clone()),
            None => Some(face.clone()),
        }
    }
}

/// Whether `f` and `g` have the same family, style and version.
fn same_names(f: &FontFace, g: &FontFace) -> bool {
    f.family.eq_ignore_ascii_case(&g.family) && f.style.eq_ignore_ascii_case(&g.style) && f.version == g.version
}

/// The length of the font file at `path`, or of its resource fork for a suitcase font; 0 when it
/// cannot be read.
#[cfg(not(target_arch = "wasm32"))]
fn file_len(path: &Path) -> u64 {
    match std::fs::metadata(path) {
        Ok(m) if m.len() == 0 => crate::suitcase::fork_len(path),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}

/// The font files read from one file, the bytes read, and whether it is longer than the limit (then
/// no font files).
#[cfg(not(target_arch = "wasm32"))]
type FilesRead = (Vec<Vec<u8>>, u64, bool);

/// The open file `file` from its start, read no further than one byte past `max_len`. No font files
/// and no bytes when it cannot be read.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn file_within(mut file: &std::fs::File, max_len: u64) -> FilesRead {
    use std::io::{Read, Seek};
    let mut data = Vec::new();
    if file.rewind().and_then(|()| file.take(max_len.saturating_add(1)).read_to_end(&mut data)).is_err() {
        return FilesRead::default();
    }
    let n = data.len() as u64;
    if n > max_len { (vec![], n, true) } else { (vec![data], n, false) }
}

/// The faces of the font files `read` from the file at `path`, whose real path was `real` and whose
/// stamp was `stamp` when it was read.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn unloaded((files, bytes, too_long): FilesRead, path: &Path, real: Option<&Path>, stamp: Option<FileStamp>) -> UnloadedFile {
    let mut faces = vec![];
    for data in files {
        let data = Arc::new(data);
        for (i, spec) in enumerate_faces(&data) {
            if let Some(mut f) = make_face(FontBytes::Owned(data.clone()), i, spec, Some(path.to_path_buf())) {
                f.file_stamp = stamp;
                f.real_path = real.map(Path::to_path_buf);
                faces.push(Arc::new(f));
            }
        }
    }
    UnloadedFile { faces, bytes, too_long }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use super::*;

    /// A database whose catalog holds the bundled font files, with Inter's faces dropped from the
    /// loaded ones: Inter is installed and not loaded.
    fn inter_unloaded() -> FontDb {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
        let db = FontDb::with_font_dirs(vec![dir]);
        db.write_faces().retain(|f| f.family != "Inter");
        db
    }

    #[test]
    fn installed_faces_not_loaded_are_listed_and_read_without_loading_them() {
        let db = inter_unloaded();
        let list = db.unloaded_installed_faces();
        let inter: Vec<&InstalledFace> = list.iter().filter(|f| f.family == "Inter").collect();
        assert!(inter.iter().any(|f| f.style == "Regular"), "{list:?}");
        // The loaded families are not listed.
        assert!(!list.iter().any(|f| f.family == "Source Sans 3"), "{list:?}");
        let regular = inter.iter().find(|f| f.style == "Regular").unwrap();
        assert_eq!(regular.len, std::fs::metadata(&regular.path).unwrap().len());
        let before = db.loaded_faces().len();
        let file = db.read_unloaded_file(&regular.path, regular.len);
        assert_eq!((file.bytes, file.too_long), (regular.len, false));
        let read = file.faces;
        assert!(read.iter().any(|f| f.family == "Inter" && f.style == "Regular"), "the file's face is read");
        assert!(read.iter().all(|f| f.path() == Some(regular.path.as_path())));
        // Read for the search only: the database does not hold it, and no loaded face has its id.
        assert_eq!(db.loaded_faces().len(), before);
        assert!(read.iter().all(|f| db.face_by_id(f.id()).is_none()));
        assert!(db.unloaded_installed_faces().iter().any(|f| f.family == "Inter"), "still not loaded");
        // A file longer than the limit is not read past one byte over it, and says so.
        let long = db.read_unloaded_file(&regular.path, regular.len - 1);
        assert!(long.faces.is_empty());
        assert_eq!((long.bytes, long.too_long), (regular.len, true));
        let missing = db.read_unloaded_file(&regular.path.with_extension("missing"), u64::MAX);
        assert!(missing.faces.is_empty());
        assert_eq!((missing.bytes, missing.too_long), (0, false));
        // Once loaded, the family is no longer listed.
        assert!(db.face("Inter", "Regular").is_some_and(|f| f.family == "Inter"));
        assert!(!db.unloaded_installed_faces().iter().any(|f| f.family == "Inter" && f.style == "Regular"));
    }

    /// A loaded face stands in for the one read from the same file only while it is loaded. One that a rescan dropped
    /// is reported, and is not loaded again.
    #[test]
    fn a_stand_in_dropped_by_a_rescan_is_not_loaded_again() {
        let db = inter_unloaded();
        let list = db.unloaded_installed_faces();
        let regular = list.iter().find(|f| f.family == "Inter" && f.style == "Regular").expect("Inter is installed");
        let read = db.read_unloaded_file(&regular.path, regular.len).faces;
        let read = read.iter().find(|f| f.style == "Regular").expect("the file has the face").clone();
        let loaded = db.face("Inter", "Regular").expect("Inter Regular loads from its file");
        assert!(!Arc::ptr_eq(&loaded, &read));
        let load = || db.load_faces_as_read(std::slice::from_ref(&loaded), std::slice::from_ref(&read));
        assert_eq!(load(), Ok(()));
        db.write_faces().retain(|f| !Arc::ptr_eq(f, &loaded));
        assert_eq!(load(), Err(vec![0]));
        assert!(!db.loaded_faces().iter().any(|f| Arc::ptr_eq(f, &loaded)));
    }

    /// A face read from a file whose size and modification time could not be read then is loaded
    /// again at the next rescan that can read them, this time with the file's stamp, so a later
    /// rewrite of the file is seen. A face loaded with the stamp stays while the file is unchanged.
    #[test]
    fn a_face_loaded_without_a_file_stamp_is_loaded_again_with_one() {
        let db = inter_unloaded();
        let path = db.face("Inter", "Regular").and_then(|f| f.path.clone()).expect("Inter Regular loads from its file");
        // Loaded again from the same file as if its metadata could not be read before the read.
        db.write_faces().retain(|f| f.path.as_ref() != Some(&path));
        assert!(db.add_font_from(std::fs::read(&path).unwrap(), Some(&path), None) > 0);
        let unstamped = db.face("Inter", "Regular").unwrap();
        assert_eq!((unstamped.path.as_ref(), unstamped.file_stamp), (Some(&path), None));

        db.load_system_fonts();
        assert!(db.face_by_id(unstamped.id()).is_none(), "the face without a stamp is dropped");
        let stamped = db.face("Inter", "Regular").unwrap();
        assert_ne!(stamped.id(), unstamped.id());
        assert!(stamped.file_stamp.is_some(), "loaded again with the file's stamp");

        db.load_system_fonts();
        assert_eq!(db.face("Inter", "Regular").map(|f| f.id()), Some(stamped.id()), "an unchanged file keeps its face");
    }

    const STAMP_COPY: crate::test_fonts::CopyNames<'static> = ("Stamp Copy", "Regular", "Version 1.000", "StampCopy-Regular");

    /// A folder of its own holding one font file, Stamp Copy Regular with Source Sans 3's glyphs,
    /// and a database whose scan reads that folder and has cataloged it.
    fn stamp_copy(tag: &str) -> (FontDb, PathBuf) {
        let dir = std::env::temp_dir().join(format!("vc-installed-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("StampCopy-Regular.ttf");
        std::fs::write(&file, crate::test_fonts::named_copy(false, STAMP_COPY).unwrap()).unwrap();
        let db = FontDb::with_font_dirs(vec![dir]);
        assert_eq!(db.load_system_fonts(), 1);
        (db, file)
    }

    /// Writes Inter's glyphs under the same names over `file` and moves its modification time on
    /// by two seconds (a font exported again under the same name), asserting that its stamp changed.
    fn write_inter_over(file: &Path) {
        let before = file_stamp(file).unwrap();
        let modified = std::fs::metadata(file).unwrap().modified().unwrap();
        std::fs::write(file, crate::test_fonts::named_copy(true, STAMP_COPY).unwrap()).unwrap();
        std::fs::File::options().write(true).open(file).unwrap().set_modified(modified + std::time::Duration::from_secs(2)).unwrap();
        assert_ne!(file_stamp(file).unwrap(), before);
    }

    /// The advance of R in `face`: Source Sans 3's and Inter's differ.
    fn r_advance(face: &FontFace) -> f64 {
        face.advance(face.glyph_for('R'))
    }

    /// A face read for a search whose file is written again, and the folders scanned again, before
    /// the face is loaded is not loaded: the rescan compared the file's stamp before the face
    /// joined, and no later rescan sees the change. The family then loads the file as it is now.
    #[test]
    fn a_read_face_whose_file_was_written_again_before_it_loads_is_not_loaded() {
        let inter = {
            let db = FontDb::with_font_dirs(vec![]);
            r_advance(&db.face("Inter", "Regular").unwrap())
        };
        let (db, file) = stamp_copy("read-stale");
        let read = db.read_unloaded_file(&file, u64::MAX).faces.into_iter().next().unwrap();
        assert_ne!(r_advance(&read), inter, "read with Source Sans 3's glyphs");
        write_inter_over(&file);
        db.load_system_fonts();
        assert!(db.load_read_face(read.clone()).is_none(), "the old bytes are not loaded");
        assert!(db.face_by_id(read.id()).is_none());
        let now = db.face("Stamp Copy", "Regular").unwrap();
        assert_ne!(now.id(), read.id());
        assert_eq!(r_advance(&now), inter, "the family loads the file as it is now");
        assert_eq!(now.file_stamp, file_stamp(&file));
    }

    /// A face read twice and loaded once is not given to the second load once its file has been
    /// written again: the loaded face holds the old bytes.
    #[test]
    fn a_loaded_face_whose_file_was_written_again_is_not_given_for_another_read() {
        let (db, file) = stamp_copy("read-twice");
        let first = db.read_unloaded_file(&file, u64::MAX).faces.into_iter().next().unwrap();
        let second = db.read_unloaded_file(&file, u64::MAX).faces.into_iter().next().unwrap();
        assert_eq!(db.load_read_face(first.clone()).map(|f| f.id()), Some(first.id()));
        write_inter_over(&file);
        assert!(db.load_read_face(second.clone()).is_none(), "the face loaded from the old bytes is not given");
        assert!(db.face_by_id(second.id()).is_none());

        // A face of the same names loaded from bytes is not given for a read whose file changed.
        let (db, file) = stamp_copy("read-changed-duplicate");
        let read = db.read_unloaded_file(&file, u64::MAX).faces.into_iter().next().unwrap();
        assert_eq!(db.add_font(std::fs::read(&file).unwrap()), 1);
        write_inter_over(&file);
        assert!(db.load_read_face(read.clone()).is_none(), "the read face's file changed");
        assert!(db.face_by_id(read.id()).is_none());
    }

    /// A face read from a file that is unchanged when it loads joins the loaded faces as it was
    /// read, and keeps its id across a rescan. A face read without a stamp joins too.
    #[test]
    fn a_read_face_whose_file_is_unchanged_loads_and_stays() {
        let (db, file) = stamp_copy("read-current");
        let read = db.read_unloaded_file(&file, u64::MAX).faces.into_iter().next().unwrap();
        assert!(read.file_stamp.is_some());
        assert_eq!(db.load_read_face(read.clone()).map(|f| f.id()), Some(read.id()));
        db.load_system_fonts();
        assert_eq!(db.face("Stamp Copy", "Regular").map(|f| f.id()), Some(read.id()), "an unchanged file keeps its face");

        let (db, file) = stamp_copy("read-unstamped");
        let mut unstamped = db.read_unloaded_file(&file, u64::MAX).faces.into_iter().next().unwrap();
        Arc::get_mut(&mut unstamped).unwrap().file_stamp = None;
        let id = unstamped.id();
        assert_eq!(db.load_read_face(unstamped).map(|f| f.id()), Some(id));
        assert_eq!(db.face_by_id(id).map(|f| f.id()), Some(id));
    }

    /// Faces added from a file's bytes with the stamp it had before they were read are not added
    /// once the file has been written again: a rescan that ran in between compared the file's
    /// stamp before they joined. With the stamp the file has now they are.
    #[test]
    fn faces_added_with_a_stamp_from_before_the_file_was_written_again_are_not_added() {
        let (db, file) = stamp_copy("add-stale");
        let stamp = file_stamp(&file);
        let bytes = std::fs::read(&file).unwrap();
        write_inter_over(&file);
        db.load_system_fonts();
        // What lookups made since the rescan noted: a family whose versions were looked for, and a
        // character no font covered.
        db.version_scanned.write().unwrap().insert("stamp copy".to_string());
        let scans = {
            let mut sys = db.sys.lock().unwrap();
            sys.misses.insert('\u{F0002}');
            sys.scans
        };
        let generation = db.generation();
        assert_eq!(db.add_font_from(bytes.clone(), Some(&file), stamp), 0, "the old bytes are not added");
        assert!(!db.loaded_faces().iter().any(|f| f.family == "Stamp Copy"));
        assert_ne!(db.generation(), generation);
        // Looked for again, and a miss found from the old bytes is not kept.
        assert_eq!(db.version_scanned.read().unwrap().len(), 0);
        let sys = db.sys.lock().unwrap();
        assert_eq!((sys.scans, sys.misses.len()), (scans.wrapping_add(1), 0));
        drop(sys);
        // The bytes read now, with the stamp from just before.
        let now = file_stamp(&file);
        assert_eq!(db.add_font_from(std::fs::read(&file).unwrap(), Some(&file), now), 1);
        let face = db.loaded_faces().into_iter().find(|f| f.family == "Stamp Copy").unwrap();
        assert_eq!(face.file_stamp, now);
        db.load_system_fonts();
        assert_eq!(db.face_by_id(face.id()).map(|f| f.id()), Some(face.id()), "an unchanged file keeps its face");
    }

    /// A file written again since its stamp was taken stops every face of the batch from joining,
    /// also when its own faces are loaded already, and the lookups made since are made again.
    #[test]
    fn a_stale_file_with_a_face_already_loaded_rejects_all_files() {
        let (db, file) = stamp_copy("add-stale-duplicate");
        let stamp = file_stamp(&file);
        let bytes = std::fs::read(&file).unwrap();
        assert_eq!(db.add_font(bytes.clone()), 1);
        let original = db.face("Stamp Copy", "Regular").unwrap();
        write_inter_over(&file);
        let new = crate::test_fonts::named_copy(false, ("Other Stamp Copy", "Regular", "Version 1.000", "OtherStampCopy-Regular")).unwrap();
        db.version_scanned.write().unwrap().insert("stamp copy".to_string());
        db.sys.lock().unwrap().misses.insert('\u{F0002}');

        assert_eq!(db.add_fonts([(bytes, Some(file), stamp), (new, None, None)]), 0);
        assert_eq!(db.face_by_id(original.id()).map(|f| f.id()), Some(original.id()));
        assert!(!db.loaded_faces().iter().any(|f| f.family == "Other Stamp Copy"));
        assert!(db.version_scanned.read().unwrap().is_empty());
        assert!(db.sys.lock().unwrap().misses.is_empty());
    }

    /// A family file removed after a lookup of the family's versions took its stamp, and before it
    /// read it, stops the family's other files from joining, and the versions are looked for again:
    /// once the file is back, the next lookup loads every style.
    #[test]
    fn a_family_file_removed_before_it_is_read_is_looked_for_again() {
        let (db, regular) = stamp_copy("family-removed");
        let bold = regular.with_file_name("StampCopy-Bold.ttf");
        let bold_bytes = crate::test_fonts::named_copy(false, ("Stamp Copy", "Bold", "Version 1.000", "StampCopy-Bold")).unwrap();
        std::fs::write(&bold, &bold_bytes).unwrap();
        assert_eq!(db.load_system_fonts(), 2);
        let read = db.read_unloaded_file(&regular, u64::MAX).faces.into_iter().next().unwrap();
        let removed = bold.clone();
        super::super::traits::on_file_stamped(Some(Box::new(move |p: &Path| {
            if p == removed.as_path() {
                std::fs::remove_file(p).unwrap();
            }
        })));
        db.versions(&read);
        super::super::traits::on_file_stamped(None);
        let styles = |db: &FontDb| {
            let mut v: Vec<String> = db.loaded_faces().iter().filter(|f| f.family == "Stamp Copy").map(|f| f.style.clone()).collect();
            v.sort();
            v
        };
        assert!(!bold.exists());
        assert_eq!(styles(&db), Vec::<String>::new(), "no face of the family joins");
        assert!(db.version_scanned.read().unwrap().is_empty(), "the family's versions are looked for again");

        std::fs::write(&bold, &bold_bytes).unwrap();
        db.versions(&read);
        assert_eq!(styles(&db), ["Bold", "Regular"]);
    }
}
