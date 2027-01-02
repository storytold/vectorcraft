//! The faces that answer to a PostScript name, and whether another one can be missing among them.

#[cfg(not(target_arch = "wasm32"))]
use std::collections::HashMap;

#[cfg(not(target_arch = "wasm32"))]
use craft::font_catalog::Catalog;
use craft::font_catalog::FaceInfo;

#[cfg(not(target_arch = "wasm32"))]
use super::PathBuf;
use super::face::FontFace;
use super::names::norm;
#[cfg(not(target_arch = "wasm32"))]
use super::scan::cataloged_aliases;
use super::{Arc, FontDb};

/// The most bytes [`PostscriptCandidates::is_complete`] reads of one font file.
#[cfg(not(target_arch = "wasm32"))]
const MAX_ALIAS_BYTES: u64 = 512 << 10;

/// The faces [`FontDb::postscript_faces`] gives for a name, with what tells whether they are all
/// the faces that answer to it.
pub struct PostscriptCandidates {
    faces: Vec<Arc<FontFace>>,
    /// The search reached a limit, or the installed fonts were not known yet.
    incomplete: bool,
    /// The name, as [`norm`] gives it.
    key: String,
    /// The families searched.
    #[cfg(not(target_arch = "wasm32"))]
    families: Vec<String>,
}

impl PostscriptCandidates {
    /// The faces, as [`FontDb::postscript_faces`] gives them.
    pub fn faces(&self) -> &[Arc<FontFace>] {
        &self.faces
    }

    /// Whether the search in `db` covered all loaded faces and document faces of the name and
    /// all installed files that the catalog's families and PostScript names lead to. False when
    /// the search reached a limit, a face of the name was loaded or added by a document since the
    /// search, or an installed file can still hold another match. This can read the names of up to
    /// [`FontDb::MAX_POSTSCRIPT_FACES`] files on native targets.
    pub fn is_complete(&self, db: &FontDb) -> bool {
        if self.incomplete {
            return false;
        }
        #[cfg(not(target_arch = "wasm32"))]
        let catalog = db.lookup_catalog();
        let loaded = db.read_faces().clone();
        let documents = db.document_faces();
        let covered = !loaded
            .iter()
            .chain(&documents)
            .any(|face| face.keys.postscript.contains(&self.key) && !self.faces.iter().any(|candidate| candidate.id == face.id));
        #[cfg(not(target_arch = "wasm32"))]
        {
            covered && self.files_hold_no_other(catalog, &loaded)
        }
        #[cfg(target_arch = "wasm32")]
        {
            covered
        }
    }

    /// Whether the unread files from the families searched and the variable fonts
    /// [`Self::variable_files`] gives are covered by the candidates.
    #[cfg(not(target_arch = "wasm32"))]
    fn files_hold_no_other(&self, catalog: &Catalog, loaded: &[Arc<FontFace>]) -> bool {
        // The faces of a file are loaded together, so a file one came from has no other.
        let unread = |file: &FaceInfo| !loaded.iter().any(|f| f.path.is_some() && f.path == file.path);
        let Some(variable) = self.variable_files(catalog, unread) else { return false };
        let Some(unloaded) = self.family_files(catalog, unread) else { return false };
        let mut files: HashMap<&PathBuf, &FaceInfo> = unloaded.iter().collect();
        files.extend(&variable);
        files.len() <= FontDb::MAX_POSTSCRIPT_FACES
            && files.into_iter().all(|(path, file)| {
                // The faces of an unloaded file were all loaded from elsewhere, or one is missing.
                let elsewhere = unloaded.contains_key(path).then_some(loaded);
                self.file_holds_no_other(catalog, file, elsewhere)
            })
    }

    /// The `unread` files of the variable fonts that can answer to the name by their default instance, whose
    /// name (the font's prefix and the instance's style) the catalog doesn't list. This checks
    /// each version's variable flag because the catalog's first face can be static. `None` when one
    /// is in a collection past its first face, or there are more than
    /// [`FontDb::MAX_POSTSCRIPT_FACES`].
    #[cfg(not(target_arch = "wasm32"))]
    fn variable_files(&self, catalog: &Catalog, unread: impl Fn(&FaceInfo) -> bool) -> Option<HashMap<PathBuf, FaceInfo>> {
        let begins_name = |s: &str| {
            let s = norm(s);
            !s.is_empty() && self.key.starts_with(&s)
        };
        let can_answer = |face: &&FaceInfo| {
            let prefix = face.postscript_name.as_deref().map(|ps| ps.rsplit_once('-').map_or(ps, |(prefix, _)| prefix));
            !face.family.starts_with('.') && (begins_name(&face.family) || prefix.is_some_and(begins_name))
        };
        let faces = catalog.faces();
        first_faces(faces.iter().filter(can_answer).flat_map(|face| catalog.versions(face)).filter(|file| file.variable && unread(file)))
    }

    /// The `unread` files of the families searched. Such a file gave no face, as its faces were
    /// loaded already from bytes or another file, or as it couldn't be read. `None` as for
    /// [`Self::variable_files`].
    #[cfg(not(target_arch = "wasm32"))]
    fn family_files(&self, catalog: &Catalog, unread: impl Fn(&FaceInfo) -> bool) -> Option<HashMap<PathBuf, FaceInfo>> {
        let styles = self.families.iter().flat_map(|family| catalog.styles(family));
        first_faces(styles.flat_map(|face| catalog.versions(&face)).filter(unread))
    }

    /// Whether every face of the name in `file` is among the candidates. False when its names
    /// can't be read, when the catalog lists it as variable and its `fvar` table can't be read,
    /// or when one of its faces is missing from the faces loaded `elsewhere`, if given.
    #[cfg(not(target_arch = "wasm32"))]
    fn file_holds_no_other(&self, catalog: &Catalog, file: &FaceInfo, elsewhere: Option<&[Arc<FontFace>]>) -> bool {
        let Some((version, styles)) = cataloged_aliases(catalog, file, MAX_ALIAS_BYTES) else { return false };
        if styles.is_empty() || (file.variable && !styles.iter().any(|s| s.traits.variable)) {
            return false;
        }
        styles.iter().all(|s| {
            let among = |faces: &[Arc<FontFace>]| {
                faces.iter().any(|f| f.family.eq_ignore_ascii_case(&s.family) && f.style.eq_ignore_ascii_case(&s.style) && f.version == version)
            };
            elsewhere.is_none_or(among) && (!s.keys.postscript.contains(&self.key) || among(&self.faces))
        })
    }
}

/// The files of `faces`, each with its face. `None` when a face is in a collection past its first
/// one, or there are more than [`FontDb::MAX_POSTSCRIPT_FACES`] files.
#[cfg(not(target_arch = "wasm32"))]
fn first_faces(faces: impl Iterator<Item = FaceInfo>) -> Option<HashMap<PathBuf, FaceInfo>> {
    let mut files = HashMap::new();
    for face in faces {
        let Some(path) = face.path.clone() else { continue };
        if face.index != 0 {
            return None;
        }
        files.insert(path, face);
        if files.len() > FontDb::MAX_POSTSCRIPT_FACES {
            return None;
        }
    }
    Some(files)
}

impl FontDb {
    /// The most faces [`Self::postscript_faces`] gives, and the most families it loads.
    pub const MAX_POSTSCRIPT_FACES: usize = 16;

    /// [`Self::postscript_faces`] of `name`, with what tells whether they are all of them
    /// ([`PostscriptCandidates::is_complete`]). There are none when no face has the name.
    pub fn postscript_candidates(&self, name: &str) -> PostscriptCandidates {
        let key = norm(name);
        if key.is_empty() {
            return PostscriptCandidates {
                faces: vec![],
                incomplete: false,
                key,
                #[cfg(not(target_arch = "wasm32"))]
                families: vec![],
            };
        }
        // Work canceled while it waits for the installed fonts does not see their faces either.
        let without_installed = self.lacks_installed();
        let first = self.find_postscript(name).filter(|f| !self.is_document_face(f.id));
        let mut families: Vec<String> = first.iter().map(|f| f.family.clone()).collect();
        let named = |f: &&FaceInfo| f.postscript_name.as_deref().is_some_and(|p| norm(p) == key);
        for f in self.lookup_catalog().faces().iter().filter(named) {
            if families.len() < Self::MAX_POSTSCRIPT_FACES && !families.iter().any(|known| known.eq_ignore_ascii_case(&f.family)) {
                families.push(f.family.clone());
            }
        }
        for family in &families {
            self.load_family_files(family);
        }
        let named = |f: &Arc<FontFace>| f.keys.postscript.contains(&key);
        let loaded = self.read_faces();
        let others = loaded.iter().filter(|f| first.as_ref().is_none_or(|first| f.id != first.id)).cloned();
        let mut faces: Vec<_> = first.iter().cloned().chain(others.filter(named)).take(Self::MAX_POSTSCRIPT_FACES).collect();
        drop(loaded);
        if faces.len() < Self::MAX_POSTSCRIPT_FACES {
            faces.extend(self.document_faces().into_iter().filter(named).take(Self::MAX_POSTSCRIPT_FACES - faces.len()));
        }
        PostscriptCandidates {
            incomplete: without_installed || families.len() == Self::MAX_POSTSCRIPT_FACES || faces.len() == Self::MAX_POSTSCRIPT_FACES,
            faces,
            key,
            #[cfg(not(target_arch = "wasm32"))]
            families,
        }
    }
}
