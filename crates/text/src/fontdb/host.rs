//! Fonts a host supplies (storytold/craft-contrib RFC-0034): the font indexes a host gives
//! ([`FontDb::set_host_indexes`]), the faces of them type asks for, and their arrival
//! ([`FontDb::settle`]).
//!
//! A host's family is listed at once ([`FontDb::host_families`]), but it is no available family
//! until a face of it arrives (section 5.1). Only type set in it asks for a face
//! ([`FontDb::style_face`]): the file the index's `Family::face` finds for its style (section 2.2).
//! Every other lookup asks for nothing (section 2.3). The host takes the faces asked for
//! ([`FontDb::take_face_requests`]), fetches them and hands each back to [`FontDb::settle`], which
//! checks it against its entry before adding it to the faces type draws in (section 3).
//!
//! A face is its family and its file's path and sha256, whichever index lists it: bytes that pass
//! the check against the entry the host's indexes list now are that face, however they were
//! fetched.

use craft_font_store as store;

use super::names::norm;
use super::{Arc, FontDb, FontFace, HashMap};

/// A face of a host's font index for the host to fetch, built from the index as it is when the
/// host takes it ([`FontDb::take_face_requests`]). The host fetches it from one of `urls` (the best
/// first) and hands the bytes to [`FontDb::settle`]. Until then type set in it draws in the face
/// the database gives meanwhile: the family's nearest loaded style, else the fallback face.
#[derive(Clone, Debug, PartialEq)]
pub struct FaceRequest {
    /// The family, as the index names it.
    pub family: String,
    /// The style type asked for it in.
    pub style: String,
    /// The index's entry for the file: its path, size, sha256, weight and slant.
    pub file: store::FontFile,
    /// Where the file is, the best first (`Index::file_urls`).
    pub urls: Vec<String>,
    /// Which take of the face this is: only the latest can fail it.
    take: u64,
}

impl FaceRequest {
    fn key(&self) -> FaceKey {
        FaceKey::new(&self.family, &self.file)
    }
}

/// How [`FontDb::settle`] ended a face the host fetched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Settled {
    /// Its file passed its checks and was added: how many faces it added.
    Added(usize),
    /// It couldn't be fetched, or its file failed its checks: why.
    Refused(Refusal),
    /// The host's indexes don't list it any longer, it was added already, or it is the failure of
    /// a fetch type doesn't wait on now (a new set forgot the face, or it was taken again since,
    /// or this take was settled already): nothing changes.
    Stale,
}

/// Why [`FontDb::settle`] refused a face, for an interface to say in its own language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The host couldn't fetch it: the host's own reason.
    Fetch(String),
    /// Its file isn't the one its index lists (section 3).
    Mismatch(store::VerifyError),
}

mod retry;

pub use retry::HostFaceState;

/// Why [`FontDb::set_host_indexes`] refused a set of indexes: it changes nothing.
#[derive(Debug, thiserror::Error)]
pub enum HostIndexError {
    /// The index of this ID failed the font store's checks.
    #[error("font index {id} failed its checks")]
    Index {
        id: String,
        #[source]
        error: store::IndexError,
    },
    /// This ID is given twice.
    #[error("font index {id} is given twice")]
    Duplicate { id: String },
}

/// A face of a host's font index: its family by [`family_key`], and its file's path and sha256 (an
/// index may list the same bytes under two paths, each entry claiming its own style).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct FaceKey {
    family: String,
    path: String,
    sha256: String,
}

impl FaceKey {
    fn new(family: &str, file: &store::FontFile) -> Self {
        FaceKey { family: family_key(family), path: file.path.clone(), sha256: file.sha256.clone() }
    }
}

/// The one key every lookup of a host's family goes by: its letters and digits, lowercased, as the
/// font store's `verify_face` matches a fetched file's family to its entry. Two families whose
/// names differ only so are one: the first the host's indexes list (Google Fonts lists both `Noto
/// Sans N Ko` and `Noto Sans NKo`). A name with no letters or digits is its own key.
fn family_key(family: &str) -> String {
    let key = norm(family);
    if key.is_empty() { family.to_string() } else { key }
}

/// Where a face type asked for is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Type asked for it; the host hasn't taken it yet.
    Queued,
    /// The host took it and is fetching it: its take ([`FaceRequest::take`]).
    Fetching(u64),
    /// Its file arrived, passed its checks and was added.
    Loaded,
    /// Its fetch failed, or its file failed its checks: asked for again once the host gives its
    /// indexes again (section 5.3).
    Failed,
}

/// The font indexes a host gave, where each family is, and the faces type asked of them.
#[derive(Debug, Default)]
pub(super) struct HostFonts {
    indexes: Vec<store::Index>,
    /// Each family, by [`family_key`]: its index and its place in that index's families. The first
    /// index that lists a family owns it.
    by_family: HashMap<String, (usize, usize)>,
    /// The families, as the owning indexes name them, sorted.
    names: Arc<[String]>,
    /// The faces type asked for, each with the style it asked in.
    faces: HashMap<FaceKey, (State, String)>,
    /// The faces queued for the host, in the order type asked for them.
    queue: std::collections::VecDeque<FaceKey>,
    /// The takes so far: the next take's number.
    takes: u64,
    /// How often a face was asked for, failed or arrived ([`FontDb::host_face_changes`]).
    states_changed: u64,
}

impl HostFonts {
    /// The owning family's entry for the face `key`, and its index.
    fn entry(&self, key: &FaceKey) -> Option<(&store::Index, &store::Family, &store::FontFile)> {
        let &(i, f) = self.by_family.get(&key.family)?;
        let index = &self.indexes[i];
        let family = &index.families()[f];
        Some((index, family, family.files.iter().find(|f| f.path == key.path && f.sha256 == key.sha256)?))
    }

    /// The face type set in `family` and `style` draws: in the index that owns the family, the file
    /// its `Family::face` finds for the style. A style the index has no file of has none: no nearer
    /// style is fetched in its place (section 2.2).
    fn key_for(&self, family: &str, style: &str) -> Option<FaceKey> {
        let &(i, f) = self.by_family.get(&family_key(family))?;
        let family = &self.indexes[i].families()[f];
        family.face(style).ok().map(|file| FaceKey::new(&family.family, file))
    }
}

impl FontDb {
    fn host(&self) -> std::sync::MutexGuard<'_, HostFonts> {
        self.host.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The font indexes a host gives (RFC-0034), in place of every index it gave before: each
    /// `(id, bytes)` an index in craft-font-index format (JSON or gzipped JSON), read as the source
    /// `host:<id>` (each ID once) and checked by the font store's rules (`Index::from_host_bytes`).
    /// Each set is the host's whole set: a host adds an index by giving its set again with it
    /// (section 1.3). All or nothing: a set refused changes nothing.
    ///
    /// Faces added stay for the session. Every other face asked for is forgotten, a failed one (a
    /// source the host adds again replaces the failed one, section 5.3) and one being fetched (a
    /// fetch the host lost is asked for again; one that arrives is still added while the set lists
    /// its file): type is laid out again ([`FontDb::generation`] changes), and type set in a family
    /// the set lists asks for its face. Not an edit. Returns the
    /// families the indexes list, each once, sorted.
    pub fn set_host_indexes(&self, list: Vec<(String, Vec<u8>)>) -> Result<Vec<String>, HostIndexError> {
        let mut indexes = Vec::with_capacity(list.len());
        let mut ids = std::collections::HashSet::new();
        for (id, bytes) in list {
            if !ids.insert(id.clone()) {
                return Err(HostIndexError::Duplicate { id });
            }
            match store::Index::from_host_bytes(&bytes, &id) {
                Ok(index) => indexes.push(index),
                Err(error) => return Err(HostIndexError::Index { id, error }),
            }
        }
        let mut by_family = HashMap::new();
        let mut names = vec![];
        for (i, index) in indexes.iter().enumerate() {
            for (f, family) in index.families().iter().enumerate() {
                if let std::collections::hash_map::Entry::Vacant(e) = by_family.entry(family_key(&family.family)) {
                    e.insert((i, f));
                    names.push(family.family.clone());
                }
            }
        }
        names.sort_by_cached_key(|n| n.to_lowercase());
        #[cfg(any(test, feature = "test-fonts"))]
        let _change = crate::test_fonts::font_change();
        {
            let host = &mut *self.host();
            self.host_families_given.store(!by_family.is_empty(), std::sync::atomic::Ordering::Release);
            (host.indexes, host.by_family, host.names) = (indexes, by_family, names.clone().into());
            host.queue.clear();
            let faces = std::mem::take(&mut host.faces);
            host.faces = faces.into_iter().filter(|(_, (state, _))| *state == State::Loaded).collect();
        }
        self.changed();
        Ok(names)
    }

    /// The families the host's indexes list, sorted, as the indexes name them. Not available
    /// families ([`FontDb::family_list`]) until a face of them arrives.
    pub fn host_families(&self) -> Arc<[String]> {
        self.host().names.clone()
    }

    /// At most `max` of the faces type has asked for, in the order it asked, for the host to fetch
    /// and hand to [`FontDb::settle`]; each is taken once, until a new set asks for it again
    /// ([`FontDb::set_host_indexes`]). The host settles each, also one it
    /// couldn't fetch, with its reason: until then type doesn't ask for it again.
    pub fn take_face_requests(&self, max: usize) -> Vec<FaceRequest> {
        let host = &mut *self.host();
        let mut out = vec![];
        while out.len() < max
            && let Some(key) = host.queue.pop_front()
        {
            let (Some((index, family, file)), Some((State::Queued, style))) = (host.entry(&key), host.faces.get(&key)) else { continue };
            let take = host.takes;
            let req =
                FaceRequest { family: family.family.clone(), style: style.clone(), file: file.clone(), urls: index.file_urls(family, file), take };
            host.takes += 1;
            host.faces.insert(key, (State::Fetching(take), req.style.clone()));
            out.push(req);
        }
        out
    }

    /// The host is done with the face `req`: `fetched` its file's bytes, or why it couldn't be
    /// fetched. Bytes are added only when the font store's `verify_face` passes against the entry
    /// the host's indexes list now (its size and sha256, a font with outlines, the family, style and
    /// PostScript name the entry claims: section 3), also from a fetch the host took before its
    /// last set. Otherwise, as for a fetch that failed, the face is [`Settled::Refused`], and type
    /// doesn't ask for it again until the host gives its indexes again; only the fetch type waits
    /// on fails it. A face the indexes don't list, added already, or a failure of an earlier fetch,
    /// is [`Settled::Stale`]. The arrival is no edit (section 4): a face added lays type out again
    /// as any font added does.
    pub fn settle(&self, req: &FaceRequest, fetched: Result<Vec<u8>, String>) -> Settled {
        let key = req.key();
        #[cfg(any(test, feature = "test-fonts"))]
        let _change = crate::test_fonts::font_change();
        let mut host = self.host();
        let state = host.faces.get(&key).map(|(state, _)| *state);
        let Some((_, family, file)) = host.entry(&key).filter(|_| state != Some(State::Loaded)) else { return Settled::Stale };
        let refusal = match fetched.map(|bytes| store::verify_face(family, file, &bytes).map(|()| bytes)) {
            Ok(Ok(bytes)) => {
                let added = self.add_font(bytes);
                host.faces.insert(key, (State::Loaded, req.style.clone()));
                host.states_changed += 1;
                return Settled::Added(added);
            }
            Ok(Err(why)) => Refusal::Mismatch(why),
            Err(why) => Refusal::Fetch(why),
        };
        if state != Some(State::Fetching(req.take)) {
            return Settled::Stale;
        }
        host.faces.insert(key, (State::Failed, req.style.clone()));
        host.states_changed += 1;
        Settled::Refused(refusal)
    }

    /// Forgets which faces of the host's indexes were added, for type to ask again for any it no
    /// longer draws: a face whose bytes arrived while an installed file had the same face added
    /// nothing of its own, and goes when that file does ([`FontDb::load_system_fonts`]).
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn forget_host_faces_loaded(&self) {
        self.host().faces.retain(|_, (state, _)| *state != State::Loaded);
    }

    /// Type set in `family` and `style` is drawn in `drawn` (`None` when the database has no face):
    /// when that isn't the face named, and a host's index lists the family and a file for the style,
    /// that face is asked for, once ([`FontDb::style_face`], the one place type takes its face). A
    /// composite font of the name is the document's own, never a host's family (section 6). Every
    /// layout asks: cheap when no index is given and when `drawn` is the face named.
    pub(super) fn request_host_face(&self, family: &str, style: &str, drawn: Option<&FontFace>) {
        if !self.host_families_given.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        // As `family_key` compares, without building either key.
        let same = |a: &str, b: &str| {
            use super::names::norm_chars;
            if norm_chars(a).next().is_none() { a == b } else { norm_chars(a).eq(norm_chars(b)) }
        };
        let named = |d: &FontFace| same(&d.family, family) && same(&d.style, style);
        if drawn.is_some_and(named) || self.composite_font(family).is_some() {
            return;
        }
        let host = &mut *self.host();
        let Some(key) = host.key_for(family, style) else { return };
        if let std::collections::hash_map::Entry::Vacant(e) = host.faces.entry(key.clone()) {
            e.insert((State::Queued, style.to_string()));
            host.queue.push_back(key);
            host.states_changed += 1;
        }
    }
}

#[cfg(test)]
mod tests;
