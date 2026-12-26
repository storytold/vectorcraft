//! Fonts used from the files that came with an open document, for as long as a document uses them
//! (Preferences › Type › Load fonts from the document's Fonts folder). They are kept apart from the
//! loaded faces: a lookup by name takes one only when no loaded or installed font answers exactly,
//! and the characters a font lacks are never drawn in one. Each face counts its users, and leaves
//! with the last of them. Nothing is copied or registered with the operating system.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use super::build::{StyleAsked, answers_style, rank_order};
use super::names::norm;
use super::traits::Alias;
use super::wanted::WantedFont;
use super::{Arc, FontDb, FontFace, FontMatch};

/// A face of a font file that documents use.
pub(super) struct DocumentFace {
    face: Arc<FontFace>,
    /// The file each document uses, by document number.
    users: BTreeMap<u64, DocumentFontFile>,
}

/// A font file a document uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentFontFile {
    /// The path it was opened by.
    pub path: PathBuf,
    /// The real path it was read from ([`FontFace::real_path`]).
    pub real: Option<PathBuf>,
}

/// A font a document uses from a file of its own ([`FontDb::document_fonts`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentFont {
    /// The font's family name.
    pub family: String,
    /// The face's style name within the family.
    pub style: String,
    /// The file the font is in.
    pub file: PathBuf,
    /// The file type that names no version of the font is drawn from now, when it is another one: a
    /// different font of the same name that another document loaded first, or one installed since.
    /// The path is `None` for a font without a file.
    pub drawn_from: Option<Option<PathBuf>>,
}

/// The face of `family` in `faces` for `style`: the first with that style name, then the first with
/// it among its other style names, then the nearest ([`StyleAsked`]).
pub(super) fn find_in(faces: &[Arc<FontFace>], family: &str, style: &str) -> Option<Arc<FontFace>> {
    let cands: Vec<&Arc<FontFace>> = faces.iter().filter(|f| f.family.eq_ignore_ascii_case(family)).collect();
    if cands.is_empty() {
        return None;
    }
    let ns = norm(style);
    if let Some(f) = cands.iter().find(|f| norm(&f.style) == ns) {
        return Some((*f).clone());
    }
    // Another of a face's style names: in another language, or a variable font's default
    // instance's name.
    if let Some(f) = cands.iter().find(|f| f.keys.styles.contains(&ns)) {
        return Some((*f).clone());
    }
    // The nearest face: a family's regular face is often named otherwise (Book), and which of its
    // faces loaded first doesn't decide between faces of the same weight.
    let asked = StyleAsked::new(style);
    cands.iter().min_by(|a, b| rank_order(&asked.face_rank(a), &asked.face_rank(b))).map(|f| (*f).clone())
}

/// Whether `f` is an exact match for `style`: the style answers it ([`answers_style`]: Book for
/// Regular), or `style` is another of the style's names.
pub(super) fn names_style(f: &FontFace, style: &str) -> bool {
    answers_style(&f.style, style) || f.keys.styles.contains(&norm(style))
}

/// Whether `a` and `b` are the same face of files with the same bytes.
fn same_face(a: &FontFace, b: &FontFace) -> bool {
    a.index == b.index && a.family == b.family && a.style == b.style && a.data() == b.data()
}

impl FontDb {
    fn read_documents(&self) -> std::sync::RwLockReadGuard<'_, Vec<DocumentFace>> {
        self.documents.read().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn write_documents(&self) -> std::sync::RwLockWriteGuard<'_, Vec<DocumentFace>> {
        self.documents.write().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The faces documents use from files of their own, in the order they came.
    pub(super) fn document_faces(&self) -> Vec<Arc<FontFace>> {
        self.read_documents().iter().map(|held| held.face.clone()).collect()
    }

    /// The document face with [`FontFace::id`] `id`, if present.
    pub(super) fn document_face_by_id(&self, id: u32) -> Option<Arc<FontFace>> {
        self.read_documents().iter().find(|held| held.face.id == id).map(|held| held.face.clone())
    }

    /// Is the face with [`FontFace::id`] `id` one a document uses from a file of its own?
    pub fn is_document_face(&self, id: u32) -> bool {
        self.read_documents().iter().any(|held| held.face.id == id)
    }

    /// The ids of the faces documents use from files of their own.
    pub fn document_face_ids(&self) -> HashSet<u32> {
        self.read_documents().iter().map(|held| held.face.id).collect()
    }

    /// The copies documents use for face `id`, if it is a document face or was instanced from one
    /// ([`Self::instance`]).
    pub fn document_face_files(&self, id: u32) -> Option<Vec<DocumentFontFile>> {
        let mut base = id;
        {
            let instances = self.instances.lock().unwrap_or_else(|e| e.into_inner());
            while let Some((from, _)) = instances.recipes.get(&base) {
                base = *from;
            }
        }
        self.read_documents().iter().find(|held| held.face.id == base).map(|held| held.users.values().cloned().collect())
    }

    /// Whether any document faces are available.
    pub fn has_document_faces(&self) -> bool {
        !self.read_documents().is_empty()
    }

    /// The family and style that a name given in a document ([`FontDb::canonical`]) has among the
    /// documents' own fonts, where no loaded or installed font has the name. `None` when none of
    /// them has it either.
    pub(super) fn document_canonical(&self, family: &str, style: &str) -> Option<(String, String)> {
        let faces = self.document_faces();
        if faces.iter().any(|f| f.family.eq_ignore_ascii_case(family)) {
            return Some((family.to_string(), style.to_string()));
        }
        let (key, ns) = (norm(family), norm(style));
        let aliases: Vec<(String, Alias)> = faces.iter().flat_map(|f| Alias::of(&f.family, &f.style, &f.keys)).collect();
        let found: Vec<&Alias> = aliases.iter().filter(|(k, _)| *k == key).map(|(_, a)| a).collect();
        // As for the installed fonts: a family name keeps the style asked for; a legacy pair, a full
        // name or a PostScript name its face; a legacy family name alone its family.
        if let Some(a) = found.iter().find(|a| a.style.is_none()) {
            return Some((a.family.clone(), style.to_string()));
        }
        if let Some(a) = found.iter().find(|a| a.paired.as_ref().is_none_or(|p| *p == ns)) {
            return Some((a.family.clone(), a.style.clone().unwrap_or_else(|| style.to_string())));
        }
        if let Some(a) = found.first() {
            return Some((a.family.clone(), style.to_string()));
        }
        // A family and style split from a PostScript name by an importer that didn't have the font.
        let joined = format!("{key}{ns}");
        let named = |a: &Alias| a.paired.is_none() && a.style.is_some();
        let (_, a) = aliases.iter().find(|(k, a)| !ns.is_empty() && *k == joined && named(a))?;
        Some((a.family.clone(), a.style.clone().unwrap_or_else(|| style.to_string())))
    }

    /// What to look for in font files for the font a document names `family` and `style`: `None`
    /// when a loaded or installed font answers exactly. A font that only another document's own file
    /// provides is looked for, so that each document has its own.
    pub fn wanted_font(&self, family: &str, style: &str) -> Option<WantedFont> {
        let found = self.resolve(family, style);
        if let Some((f, FontMatch::Exact)) = &found
            && !self.is_document_face(f.id)
        {
            return None;
        }
        let installed = match found {
            Some((f, FontMatch::Style)) if !self.is_document_face(f.id) => Some(f.family.clone()),
            // Another document's file has the font or a style near it: the family may be installed too.
            Some((f, FontMatch::Exact | FontMatch::Style)) if self.has_installed_family(&f.family) => Some(f.family.clone()),
            _ => None,
        };
        Some(WantedFont { family: family.to_string(), style: style.to_string(), installed })
    }

    /// Let the document numbered `user` use `faces`, taken from font files
    /// ([`FontDb::read_opened_file`]). A face that a document already uses, from a file with the same
    /// bytes, is shared with it. → whether the available fonts changed.
    pub fn use_document_fonts(&self, user: u64, faces: Vec<Arc<FontFace>>) -> bool {
        #[cfg(any(test, feature = "test-fonts"))]
        let _change = (!faces.is_empty()).then(crate::test_fonts::font_change);
        let mut added = false;
        {
            let mut documents = self.write_documents();
            for face in faces {
                let file =
                    DocumentFontFile { path: face.path().map(Path::to_path_buf).unwrap_or_default(), real: face.real_path().map(Path::to_path_buf) };
                if let Some(held) = documents.iter_mut().find(|held| same_face(&held.face, &face)) {
                    held.users.insert(user, file);
                } else {
                    // Drawn from its stored points, as a font embedded in a document is. Nothing has drawn the face yet.
                    let _ = face.programs.set(craft::font_instructions::FontPrograms::default());
                    documents.push(DocumentFace { face, users: BTreeMap::from([(user, file)]) });
                    added = true;
                }
            }
        }
        if added {
            self.changed();
        }
        added
    }

    /// Let the document numbered `to` also use the faces `ids` of the document numbered `from`: its
    /// type is drawn in them, and they stay when `from` closes. The available fonts don't change.
    pub fn share_document_fonts(&self, from: u64, to: u64, ids: &HashSet<u32>) {
        for held in self.write_documents().iter_mut().filter(|held| ids.contains(&held.face.id)) {
            if !held.users.contains_key(&to)
                && let Some(file) = held.users.get(&from).cloned()
            {
                held.users.insert(to, file);
            }
        }
    }

    /// Keep the document faces `ids` available for the snapshot numbered `to`, regardless of who
    /// loaded them. Of the copies documents use of a face, the snapshot keeps the first that `allowed`
    /// accepts, its own before the others', or else any. `allowed` must not call the font database.
    pub fn share_snapshot_fonts(&self, to: u64, ids: &HashSet<u32>, allowed: impl Fn(&DocumentFontFile) -> bool) {
        for held in self.write_documents().iter_mut().filter(|held| ids.contains(&held.face.id)) {
            let mut copies = held.users.get(&to).into_iter().chain(held.users.values());
            let any = copies.clone().next();
            if let Some(file) = copies.find(|file| allowed(file)).or(any).cloned() {
                held.users.insert(to, file);
            }
        }
    }

    /// The document numbered `user` no longer uses fonts from files of its own: the faces no other
    /// document uses leave, with everything made from them. → whether the available fonts changed.
    pub fn release_document_fonts(&self, user: u64) -> bool {
        if !self.read_documents().iter().any(|held| held.users.contains_key(&user)) {
            return false;
        }
        #[cfg(any(test, feature = "test-fonts"))]
        let _change = crate::test_fonts::font_change();
        let mut dropped = HashSet::new();
        self.write_documents().retain_mut(|held| {
            held.users.remove(&user);
            if held.users.is_empty() {
                dropped.insert(held.face.id);
            }
            !held.users.is_empty()
        });
        if dropped.is_empty() {
            return false;
        }
        self.forget_faces(dropped);
        self.changed();
        true
    }

    /// The faces the document numbered `user` uses from files of its own, in the order they came.
    pub fn document_faces_of(&self, user: u64) -> Vec<Arc<FontFace>> {
        self.read_documents().iter().filter(|held| held.users.contains_key(&user)).map(|held| held.face.clone()).collect()
    }

    /// The fonts the document numbered `user` uses from files of its own, by family, style and file.
    pub fn document_fonts(&self, user: u64) -> Vec<DocumentFont> {
        let own: Vec<_> =
            self.read_documents().iter().filter_map(|held| held.users.get(&user).map(|file| (held.face.clone(), file.path.clone()))).collect();
        let mut out: Vec<DocumentFont> = own
            .iter()
            .map(|(f, file)| {
                // Another version of the font that is the document's own too is no other document's. A
                // composite font of the name is not a file the font is drawn from.
                let drawn = self.installed_face(&f.family, &f.style).filter(|d| own.iter().all(|(o, _)| o.id != d.id));
                DocumentFont {
                    family: f.family.clone(),
                    style: f.style.clone(),
                    file: file.clone(),
                    drawn_from: drawn.map(|d| d.path().map(Path::to_path_buf)),
                }
            })
            .collect();
        out.sort_by(|a, b| (&a.family, &a.style, &a.file).cmp(&(&b.family, &b.style, &b.file)));
        out
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use super::*;
    use crate::WantedFonts;
    use crate::test_fonts::named_copy;

    /// A folder removed when dropped.
    struct Folder(PathBuf);

    impl Folder {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("vc-document-fonts-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        /// A font file `file` whose face has `names` (family, style, version, PostScript name).
        fn font(&self, file: &str, names: (&str, &str, &str, &str)) -> PathBuf {
            let path = self.0.join(file);
            std::fs::write(&path, named_copy(false, names).unwrap()).unwrap();
            path
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn read(db: &FontDb, path: &Path) -> Vec<Arc<FontFace>> {
        let file = db.read_unloaded_file(path, u64::MAX);
        assert!(!file.faces.is_empty(), "{} holds a font", path.display());
        file.faces
    }

    fn file_of(db: &FontDb, family: &str, style: &str) -> Option<PathBuf> {
        db.resolve(family, style).filter(|(_, m)| *m == FontMatch::Exact).and_then(|(f, _)| f.path().map(Path::to_path_buf))
    }

    #[test]
    fn a_documents_font_answers_by_its_names_until_its_last_user_leaves() {
        let dir = Folder::new("users");
        let path = dir.font("a.ttf", ("Doc Sans A", "Regular", "Version 1.000", "DocSansA-Regular"));
        let db = FontDb::with_font_dirs(vec![]);
        assert_eq!(db.resolve("Doc Sans A", "Regular").unwrap().1, FontMatch::Missing);
        assert!(db.use_document_fonts(1, read(&db, &path)));
        let id = db.face("Doc Sans A", "Regular").unwrap().id();
        // Another document with a file of the same bytes shares the one loaded.
        let copy = dir.font("copy.ttf", ("Doc Sans A", "Regular", "Version 1.000", "DocSansA-Regular"));
        assert!(!db.use_document_fonts(2, read(&db, &copy)), "no font was added");
        db.share_document_fonts(1, 2, &HashSet::from([id]));
        let fonts = |user| db.document_fonts(user).into_iter().map(|f| (f.file, f.drawn_from)).collect::<Vec<_>>();
        assert_eq!(fonts(1), [(path.clone(), None)]);
        assert_eq!(fonts(2), [(copy.clone(), None)]);
        assert_eq!(file_of(&db, "Doc Sans A", "Regular"), Some(path.clone()));
        assert_eq!(file_of(&db, "DocSansA-Regular", "Bold"), Some(path), "its PostScript name");
        assert!(db.family_list().iter().any(|f| f == "Doc Sans A"));
        assert_eq!(db.styles("Doc Sans A"), ["Regular"]);
        assert!(db.has_family("Doc Sans A") && !db.has_installed_family("Doc Sans A"));

        let before = db.generation();
        assert!(!db.release_document_fonts(1), "the second document still uses it");
        assert_eq!((db.face_by_id(id).map(|f| f.id()), db.generation()), (Some(id), before));
        assert_eq!(fonts(2), [(copy, None)]);
        assert!(db.release_document_fonts(2));
        assert!(db.face_by_id(id).is_none());
        assert_ne!(db.generation(), before, "type is laid out again");
        assert_eq!(db.resolve("Doc Sans A", "Regular").unwrap().1, FontMatch::Missing);
        assert_eq!(db.resolve("DocSansA-Regular", "Bold").unwrap().1, FontMatch::Missing);
        assert!(!db.family_list().iter().any(|f| f == "Doc Sans A"));
        assert!(!db.release_document_fonts(2), "nothing left to release");
    }

    #[test]
    fn a_documents_font_never_answers_for_an_installed_one() {
        let (fonts, dir) = (Folder::new("installed"), Folder::new("beside"));
        let own = fonts.font("own.ttf", ("Doc Sans B", "Regular", "Version 1.000", "DocSansB-Regular"));
        let theirs = dir.font("theirs.ttf", ("Doc Sans B", "Regular", "Version 9.000", "DocSansB-Regular"));
        let bold = dir.font("bold.ttf", ("Doc Sans B", "Bold", "Version 9.000", "DocSansB-Bold"));
        // A family of the document's named like the installed face's PostScript name.
        let alias = dir.font("alias.ttf", ("DocSansB-Regular", "Regular", "Version 9.000", "Other-Regular"));
        let db = FontDb::with_font_dirs(vec![fonts.0.clone()]);
        assert!(db.wanted_font("Doc Sans B", "Regular").is_none(), "installed: not looked for");
        let wanted = db.wanted_font("Doc Sans B", "Bold").expect("only the family is installed");
        assert_eq!(wanted.installed.as_deref(), Some("Doc Sans B"));
        db.use_document_fonts(1, [read(&db, &theirs), read(&db, &bold), read(&db, &alias)].concat());
        assert_eq!(file_of(&db, "Doc Sans B", "Regular"), Some(own.clone()));
        let face = db.face("Doc Sans B", "Regular").unwrap();
        assert_eq!(db.face_version("Doc Sans B", "Regular", Some("Version 9.000")).unwrap().id, face.id);
        assert_eq!(db.versions(&face).iter().map(|f| f.id).collect::<Vec<_>>(), [face.id]);
        assert_eq!(file_of(&db, "DocSansB-Regular", "Regular"), Some(own.clone()));
        assert_eq!(db.find_postscript("DocSansB-Regular").and_then(|f| f.path().map(Path::to_path_buf)), Some(own.clone()));
        assert_eq!(file_of(&db, "Doc Sans B", "Bold"), Some(bold), "a style the installed family lacks");
        let shadowed = db.document_fonts(1).into_iter().find(|f| f.file == theirs).unwrap();
        assert_eq!(shadowed.drawn_from, Some(Some(own)));
    }

    #[test]
    fn a_documents_font_answers_by_postscript_name_for_a_removed_installed_file() {
        let (fonts, dir) = (Folder::new("removed"), Folder::new("removed-beside"));
        let names = ("Doc Sans Removed", "Regular", "Version 1.000", "DocSansRemoved-Regular");
        let (own, theirs) = (fonts.font("own.ttf", names), dir.font("theirs.ttf", names));
        let db = FontDb::with_font_dirs(vec![fonts.0.clone()]);
        assert!(db.by_postscript_name(names.3).is_some(), "the scan found the installed file");
        std::fs::remove_file(own).unwrap();
        assert!(db.find_postscript(names.3).is_none());
        db.use_document_fonts(1, read(&db, &theirs));
        assert_eq!(db.find_postscript(names.3).and_then(|f| f.path().map(Path::to_path_buf)), Some(theirs));
    }

    #[test]
    fn a_documents_font_does_not_fill_in_for_characters_other_fonts_lack() {
        use crate::{FileFontInfo, FileGlyph, build_file_font};
        use kurbo::Shape;
        let dir = Folder::new("fallback");
        let pua = '\u{E124}';
        let info = FileFontInfo { family: "Doc Fallback".into(), style: "Regular".into(), ..Default::default() };
        let glyph = FileGlyph { ch: pua, outline: kurbo::Rect::new(0.0, 0.0, 500.0, 700.0).to_path(0.1), advance: 600.0 };
        let path = dir.0.join("pua.ttf");
        std::fs::write(&path, build_file_font(&info, &[glyph]).unwrap()).unwrap();
        let db = FontDb::with_font_dirs(vec![]);
        db.use_document_fonts(1, read(&db, &path));
        assert!(db.face("Doc Fallback", "Regular").unwrap().covers(pua));
        assert!(db.face_covering(pua).is_none_or(|f| f.family != "Doc Fallback"), "another document's type is not drawn in it");
    }

    #[test]
    fn two_files_of_one_name_are_told_apart_by_version_and_the_first_loaded_draws_the_rest() {
        let dir = Folder::new("versions");
        let first = dir.font("first.ttf", ("Doc Sans C", "Regular", "Version 1.000", "DocSansC-Regular"));
        let second = dir.font("second.ttf", ("Doc Sans C", "Regular", "Version 2.000", "DocSansC-Regular"));
        let db = FontDb::with_font_dirs(vec![]);
        db.use_document_fonts(1, read(&db, &first));
        // The second document's own file is looked for though the first's answers to the name.
        let wanted = db.wanted_font("Doc Sans C", "Regular").expect("only another document has it");
        assert_eq!(wanted.installed, None);
        assert_eq!(WantedFonts::new(&[wanted]).provided_by(&second), [0]);
        assert!(db.use_document_fonts(2, read(&db, &second)));
        let version = |v: Option<&str>| db.face_version("Doc Sans C", "Regular", v).and_then(|f| f.path().map(Path::to_path_buf));
        assert_eq!(version(None), Some(first.clone()));
        assert_eq!(version(Some("Version 2.000")), Some(second.clone()));
        let face = db.face("Doc Sans C", "Regular").unwrap();
        let versions = db.versions(&face);
        assert_eq!(versions.iter().filter_map(|f| f.path()).collect::<Vec<_>>(), [first.as_path(), second.as_path()]);
        assert_eq!(db.document_fonts(2)[0].drawn_from, Some(Some(first.clone())), "the file used instead is named");
        assert_eq!(db.document_fonts(1)[0].drawn_from, None);
        // The first document's file leaves with it, and the second document's draws its type.
        assert!(db.release_document_fonts(1));
        assert_eq!(version(None), Some(second));
        assert_eq!(db.document_fonts(2)[0].drawn_from, None);
    }

    #[test]
    fn a_font_another_document_took_up_stays_when_the_first_closes() {
        let dir = Folder::new("share");
        let path = dir.font("a.ttf", ("Doc Sans D", "Regular", "Version 1.000", "DocSansD-Regular"));
        let other = dir.font("b.ttf", ("Doc Sans E", "Regular", "Version 1.000", "DocSansE-Regular"));
        let db = FontDb::with_font_dirs(vec![]);
        db.use_document_fonts(1, [read(&db, &path), read(&db, &other)].concat());
        let id = db.face("Doc Sans D", "Regular").unwrap().id();
        db.share_document_fonts(1, 2, &HashSet::from([id]));
        db.share_document_fonts(2, 3, &HashSet::from([id]));
        let before = db.generation();
        assert!(!db.release_document_fonts(2), "all of its faces are shared");
        assert_eq!(db.generation(), before);
        assert!(db.release_document_fonts(1), "the other file leaves");
        assert_eq!(db.face("Doc Sans D", "Regular").map(|f| f.id()), Some(id));
        assert_eq!(db.resolve("Doc Sans E", "Regular").unwrap().1, FontMatch::Missing);
        assert!(db.release_document_fonts(3));
        assert!(db.face_by_id(id).is_none());
    }

    /// Two documents that use different faces of one collection each hold their own face only.
    #[test]
    fn the_faces_of_a_collection_are_held_one_by_one() {
        let dir = Folder::new("collection");
        let fonts = ["G", "H"].map(|n| {
            let family = format!("Doc Sans {n}");
            named_copy(false, (&family, "Regular", "Version 1.000", &format!("DocSans{n}-Regular"))).unwrap()
        });
        let path = dir.0.join("both.ttc");
        std::fs::write(&path, crate::tests::sysfonts::collection(&fonts)).unwrap();
        let db = FontDb::with_font_dirs(vec![]);
        let face = |family: &str| read(&db, &path).into_iter().filter(|f| f.family == family).collect::<Vec<_>>();
        assert!(db.use_document_fonts(1, face("Doc Sans G")));
        assert!(db.use_document_fonts(2, face("Doc Sans H")));
        assert_eq!(db.document_fonts(2).iter().map(|f| f.family.as_str()).collect::<Vec<_>>(), ["Doc Sans H"]);
        assert!(db.release_document_fonts(1), "no other document uses its face");
        assert_eq!(db.resolve("Doc Sans G", "Regular").unwrap().1, FontMatch::Missing);
        assert_eq!(file_of(&db, "Doc Sans H", "Regular"), Some(path));
    }

    #[test]
    fn a_rescan_keeps_the_fonts_documents_use() {
        let dir = Folder::new("rescan");
        let path = dir.font("a.ttf", ("Doc Sans F", "Regular", "Version 1.000", "DocSansF-Regular"));
        let db = FontDb::with_font_dirs(vec![]);
        db.use_document_fonts(1, read(&db, &path));
        let id = db.face("Doc Sans F", "Regular").unwrap().id();
        db.load_system_fonts();
        assert_eq!(db.face("Doc Sans F", "Regular").map(|f| f.id()), Some(id));
    }

    #[test]
    fn an_instance_of_a_released_font_is_released_with_it() {
        let Some(data) = crate::test_fonts::variable_font() else { return };
        let dir = Folder::new("instance");
        let path = dir.0.join("variable.ttf");
        std::fs::write(&path, data).unwrap();
        let db = FontDb::with_font_dirs(vec![]);
        let faces = read(&db, &path);
        let base = faces[0].clone();
        db.use_document_fonts(1, faces);
        let axis = base.axes().into_iter().next().expect("the font has an axis");
        let far = if axis.max > axis.default { axis.max } else { axis.min };
        let tag = String::from_utf8(axis.tag.to_vec()).unwrap();
        let made = db.instance(&base, &std::collections::BTreeMap::from([(tag, f64::from(far))]));
        assert_ne!(made.id(), base.id());
        assert!(db.face_by_id(made.id()).is_some());
        assert_eq!(db.document_face_files(made.id()), Some(vec![DocumentFontFile { path, real: None }]));
        assert!(db.release_document_fonts(1));
        assert!(db.face_by_id(made.id()).is_none());
        assert_eq!(db.document_face_files(made.id()), None);
    }

    #[test]
    fn postscript_matches_include_document_faces_after_loaded_faces() {
        let db = FontDb::with_font_dirs(vec![]);
        let dir = Folder::new("postscript");
        let name = "DocumentPostScriptFixture-Regular";
        let first = dir.font("first.ttf", ("PostScript First Fixture", "Regular", "Version 1.000", name));
        let second = dir.font("second.ttf", ("PostScript Second Fixture", "Regular", "Version 1.000", name));
        assert!(db.use_document_fonts(1, read(&db, &first)));
        assert!(db.use_document_fonts(2, read(&db, &second)));
        let families = || db.postscript_faces(name).into_iter().map(|f| f.family.clone()).collect::<Vec<_>>();
        assert_eq!(families(), ["PostScript First Fixture", "PostScript Second Fixture"]);

        let loaded = named_copy(true, ("PostScript Loaded Fixture", "Regular", "Version 1.000", name)).unwrap();
        assert_eq!(db.add_font(loaded), 1);
        assert_eq!(families(), ["PostScript Loaded Fixture", "PostScript First Fixture", "PostScript Second Fixture"]);
    }

    const CSS_FAMILY: &str = "Css Doc Sans";

    /// A font file of [`CSS_FAMILY`] in `style`, with its legacy family and style, PostScript name and
    /// weight.
    fn css_font(style: &str, legacy: (&str, &str), postscript: &str, weight: u16) -> Vec<u8> {
        use crate::test_fonts::{FamilyStyle, family_style};
        family_style(CSS_FAMILY, FamilyStyle { style, legacy, postscript, weight, italic: false }).unwrap()
    }

    fn css_named(db: &FontDb, name: &str, weight: u16) -> Option<(String, String)> {
        db.css_named_face(name, weight, false, &BTreeMap::new())
    }

    fn css_styled(style: &str) -> vectorcraft_doc::CharStyle {
        vectorcraft_doc::CharStyle { font_family: CSS_FAMILY.into(), font_style: style.into(), ..Default::default() }
    }

    /// An installed face and a document's bold share a legacy family name: the weight tells them apart.
    #[test]
    fn css_finds_a_documents_bold_by_the_legacy_family_an_installed_face_shares() {
        let dir = Folder::new("css-shared");
        let path = dir.0.join("bold.ttf");
        std::fs::write(&path, css_font("Narrow Bold", ("Css Doc Tight", "Bold"), "CssDocSans-NarrowBold", 700)).unwrap();
        let db = FontDb::with_font_dirs(vec![]);
        assert_eq!(db.add_font(css_font("Narrow", ("Css Doc Tight", "Regular"), "CssDocSans-Narrow", 400)), 1);
        assert!(db.use_document_fonts(1, read(&db, &path)));
        for (weight, style) in [(700, "Narrow Bold"), (400, "Narrow")] {
            assert_eq!(css_named(&db, "Css Doc Tight", weight), Some((CSS_FAMILY.to_string(), style.to_string())));
        }
        let named = db.css_face(&css_styled("Narrow Bold"), 700, false);
        assert_eq!((named.names, named.gap), (vec!["Css Doc Tight".to_string(), "CssDocSans-NarrowBold".into()], None));
    }

    /// The PostScript name of a document's face reads as the name of an installed family.
    #[test]
    fn css_finds_a_documents_face_by_a_postscript_name_that_reads_as_another_family() {
        let dir = Folder::new("css-alike");
        let path = dir.0.join("inline.ttf");
        std::fs::write(&path, css_font("Inline", ("Css Doc Engraved", "Regular"), "CssDocSans-Inline", 400)).unwrap();
        let db = FontDb::with_font_dirs(vec![]);
        assert_eq!(db.add_font(named_copy(false, ("Css Doc Sans Inline", "Regular", "Version 1.000", "CssOther-Regular")).unwrap()), 1);
        assert!(db.use_document_fonts(1, read(&db, &path)));
        assert_eq!(css_named(&db, "CssDocSans-Inline", 400), Some((CSS_FAMILY.to_string(), "Inline".to_string())));
    }

    /// An installed face and a document's have one PostScript name, which reads as the name of the
    /// document's face's family: it gives the installed face.
    #[test]
    fn css_gives_an_installed_face_before_a_documents_of_the_same_postscript_name() {
        let dir = Folder::new("css-first");
        let theirs = dir.font("theirs.ttf", ("Css Doc Sans Inline", "Display", "Version 1.000", "CssDocSans-Inline"));
        let db = FontDb::with_font_dirs(vec![]);
        assert_eq!(db.add_font(named_copy(false, ("Css Doc Sans Inline", "Regular", "Version 1.000", "CssOther-Regular")).unwrap()), 1);
        assert_eq!(db.add_font(css_font("Inline", ("Css Doc Engraved", "Regular"), "CssDocSans-Inline", 400)), 1);
        assert!(db.use_document_fonts(1, read(&db, &theirs)));
        assert_eq!(css_named(&db, "CssDocSans-Inline", 400), Some((CSS_FAMILY.to_string(), "Inline".to_string())));
    }

    /// CSS names a document's Skinny face apart from the family's Regular of the same weight, whether
    /// that is another of the document's fonts or an installed one, and the names find it again.
    #[test]
    fn css_names_tell_a_documents_faces_apart() {
        let regular = css_font("Regular", (CSS_FAMILY, "Regular"), "CssDocSans-Regular", 400);
        let skinny = css_font("Skinny", ("Css Doc Thinnest", "Regular"), "CssDocSans-Skinny", 400);
        for installed in [false, true] {
            let dir = Folder::new(if installed { "css-installed" } else { "css-beside" });
            let db = FontDb::with_font_dirs(vec![]);
            let mut own = vec!["skinny.ttf"];
            std::fs::write(dir.0.join("skinny.ttf"), &skinny).unwrap();
            if installed {
                assert_eq!(db.add_font(regular.clone()), 1);
            } else {
                std::fs::write(dir.0.join("regular.ttf"), &regular).unwrap();
                own.push("regular.ttf");
            }
            let faces: Vec<_> = own.iter().flat_map(|file| read(&db, &dir.0.join(file))).collect();
            assert!(db.use_document_fonts(1, faces));

            let named = db.css_face(&css_styled("Skinny"), 400, false);
            assert_eq!((named.names, named.gap), (vec!["Css Doc Thinnest".to_string(), "CssDocSans-Skinny".into()], None), "installed: {installed}");
            for name in ["Css Doc Thinnest", "CssDocSans-Skinny"] {
                assert_eq!(css_named(&db, name, 400), Some((CSS_FAMILY.to_string(), "Skinny".to_string())), "installed: {installed}, {name}");
            }
            if installed {
                let named = db.css_face(&css_styled("Regular"), 400, false);
                assert!(named.names.is_empty() && named.gap.is_none(), "a document's font doesn't change how an installed one is named");
            }
        }
    }
}
