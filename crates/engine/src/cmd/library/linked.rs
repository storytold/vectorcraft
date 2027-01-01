//! Graphics placed linked (`library.use` with `place: "linked"`). The first time a graphic is placed
//! that way its art is written to a file of its own in the [`LINKED_DIR`] folder of the library
//! folder, and the document gets a placed document linked to that file: the Links panel, exports
//! and Package treat it as any other one. The graphic keeps the file's name, so the file follows
//! it when it is renamed or moved to another library (also onto a graphic there with the same art), and a save of the graphic
//! (`library.editGraphic`) writes it again. Deleting the graphic deletes the file, and the links to
//! it are missing from then on. Graphic ids are used again once they are free, so a link never
//! relies on one.
//!
//! Another window of the app can link, move or delete a graphic too. So the library files say which files
//! a graphic has: every change of a library first takes them from its file ([`Libraries::refresh_links`]),
//! and a linked file that any library file names is not deleted.
//!
//! A library file copied in the folder names the linked files too. They stay with the library they belong
//! to: each library file with links has that library's id ([`Library::links_owner`]), and in a copy it is
//! not the copy's own.
//!
//! A move writes the destination library first, recording the source and a count above all claims to each
//! linked file ([`Library::links_moved`]). A claim gives way if its source still claims the file with a lower
//! count. The highest remaining claim wins, and a copy can keep the file only when no library claims it.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{Value, json};
use vectorcraft_doc::NodeId;

use super::super::{EngineError, Result, Session, bad, fileio, str_param};
use super::{
    EditedItem, Imported, ItemKind, ItemRef, Libraries, Library, LibraryGraphic, LinkMove, Received, WriteFailed, end_edits, file_stem_for,
    in_one_step, item_param, library_paths, open_to_edit, place_center, read_library, remove_file, stem_of,
};
use crate::SourceStamp;

/// The folder of the linked graphics' files, in the library folder.
const LINKED_DIR: &str = "Linked Graphics";
/// What a linked graphic's file name ends in.
const SUFFIX: &str = ".vectorcraft";
/// The characters of a graphic's name that its file's name starts with: at 4 bytes each they leave
/// room for the rest of a file name.
const NAME_PART: usize = 40;

/// Whether `file` is a file name as [`new_file_name`] makes them: a library file can name any file,
/// and this one is written and deleted.
pub(super) fn is_linked_file(file: &str) -> bool {
    file.len() <= 255 && file.strip_suffix(SUFFIX).is_some_and(|stem| file_stem_for(stem) == stem)
}

/// A file name for the graphic called `name` that no other graphic had, not even a deleted one: a
/// link to that one would show this graphic.
fn new_file_name(name: &str) -> Result<String> {
    let start: String = file_stem_for(name).chars().take(NAME_PART).collect();
    let mut mark = [0; 16];
    getrandom::fill(&mut mark).map_err(|e| EngineError::Other(format!("the linked file can't be named: no random numbers ({e})")))?;
    Ok(format!("{}-{:032x}{SUFFIX}", start.trim_end(), u128::from_be_bytes(mark)))
}

/// How a library file names a linked file, including copies that have no claim.
#[derive(Clone, Debug)]
pub(super) struct LinkClaim {
    library: String,
    owned: bool,
    movement: Option<LinkMove>,
}

impl LinkClaim {
    fn count(&self) -> Option<u32> {
        self.owned.then(|| self.movement.as_ref().map_or(0, |m| m.count))
    }
}

/// The claims to each linked file, by its name in lowercase.
type FileClaims = HashMap<String, Vec<LinkClaim>>;

/// The linked files that library files name, by library id, each with its file's stamp from before it was read.
pub(super) type KnownClaims = HashMap<String, (SourceStamp, FileClaims)>;

struct BestClaim {
    index: usize,
    tied: bool,
}

/// The first highest claim after excluding unfinished moves, or the first copy if no library claims the file.
fn best_claim(claims: &[LinkClaim]) -> Option<BestClaim> {
    if claims.len() == 1 {
        return Some(BestClaim { index: 0, tied: false });
    }
    let counts: HashMap<_, _> = claims.iter().filter_map(|claim| Some((claim.library.as_str(), claim.count()?))).collect();
    let mut best: Option<BestClaim> = None;
    let mut highest = None;
    for (index, claim) in claims.iter().enumerate() {
        let count = claim.count();
        if let (Some(count), Some(movement)) = (count, &claim.movement)
            && counts.get(movement.from.as_str()).is_some_and(|from| *from < count)
        {
            continue;
        }
        if best.is_none() || count > highest {
            best = Some(BestClaim { index, tied: false });
            highest = count;
        } else if count == highest
            && let Some(best) = &mut best
        {
            best.tied = true;
        }
    }
    best
}

fn art_bytes(data: &str) -> Option<Vec<u8>> {
    vectorcraft_format::base64_decode(data)
}

impl Libraries {
    /// The path of the linked graphic's file called `file`. `None` without a library folder.
    fn linked_path(&self, file: &str) -> Option<String> {
        let dir = std::path::Path::new(self.dir.as_deref()?).join(LINKED_DIR);
        Some(dir.join(file).to_string_lossy().into_owned())
    }

    /// Whether graphics can be placed linked: only with a library folder to keep their files in.
    pub fn can_link(&self) -> bool {
        self.dir.is_some()
    }

    /// The name of the file at `path` when it is in the linked graphics' folder.
    fn linked_name<'a>(&self, path: &'a str) -> Option<&'a str> {
        let name = std::path::Path::new(path).file_name()?.to_str()?;
        self.linked_path(name).is_some_and(|own| fileio::same_file(&own, path)).then_some(name)
    }

    /// The graphic whose linked file is called `name`, as the library files have it now: another window may
    /// have linked or moved it since the libraries were read. The library files that are not here are searched
    /// too, and the one that names it is added. The graphics here are asked where a library's file can't be
    /// read.
    fn graphic_of_file(&mut self, name: &str) -> Option<EditedItem> {
        let name = name.to_lowercase();
        let mut loaded = vec![];
        for id in self.libs.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>() {
            let lib = self.read_again_noting(&id, |lib| {
                if let Some((_, file)) = lib.naming(&id, &name) {
                    loaded.push(lib.claim(&id, file));
                }
            });
            if let Some((at, _)) = lib.as_ref().and_then(|lib| lib.naming(&id, &name)) {
                return Some(at);
            }
        }
        if let Some((at, lib)) = self.unloaded_graphic(&name, loaded) {
            self.libs.push((at.library.clone(), lib));
            self.drop_shared_links();
            self.changed();
            return Some(at);
        }
        self.libs.iter().find_map(|(id, lib)| lib.naming(id, &name).map(|(at, _)| at))
    }

    /// Find the best unlisted library naming the file, accounting for claims read from loaded libraries.
    fn unloaded_graphic(&self, name: &str, loaded: Vec<LinkClaim>) -> Option<(EditedItem, Library)> {
        let mut new = vec![];
        let mut claims = vec![];
        for path in self.dir.as_deref().map(|dir| library_paths(dir).0).unwrap_or_default() {
            let id = stem_of(&path);
            let here = |own: &String| *own == id || self.path(own).is_some_and(|own| fileio::same_file(&own, &path));
            if self.libs.iter().any(|(own, _)| here(own)) {
                continue;
            }
            if let Some(lib) = read_library(&path)
                && let Some((at, file)) = lib.naming(&id, name)
            {
                claims.push(lib.claim(&id, file));
                new.push((at, lib));
            }
        }
        claims.extend(loaded);
        new.into_iter().nth(best_claim(&claims)?.index)
    }

    /// Whether library `id` is kept in a file that is gone.
    pub(super) fn file_gone(&self, id: &str) -> bool {
        // The folder is the app's own, as for [`Self::write_linked`].
        self.path(id).is_some_and(|path| crate::file_access::unconfined(|| matches!(std::path::Path::new(&path).try_exists(), Ok(false))))
    }

    /// Keep each file with its best claimant, taking the first on a tie. The libraries own the links they keep.
    pub(super) fn drop_shared_links(&mut self) {
        let mut named = FileClaims::new();
        for (id, lib) in &self.libs {
            lib.add_claims(id, &mut named);
        }
        let mut owners: HashMap<_, _> =
            named.into_iter().filter_map(|(file, claims)| Some((file, claims.get(best_claim(&claims)?.index)?.library.clone()))).collect();
        for (id, lib) in &mut self.libs {
            for g in &mut lib.graphics {
                // The first graphic of the library takes it.
                g.linked_files.retain(|file| {
                    let file = file.to_lowercase();
                    owners.get(&file).is_some_and(|owner| owner == id) && owners.remove(&file).is_some()
                });
            }
            lib.own_links(id);
        }
    }

    /// The links that library `id` has are its own from now on ([`Library::own_links`]).
    pub(super) fn own_links(&mut self, id: &str) {
        if let Some((_, lib)) = self.libs.iter_mut().find(|(i, _)| i == id) {
            lib.own_links(id);
        }
    }

    /// Claims by linked file name, in lowercase, and the first library file that could not be read, or the
    /// library folder when it could not be listed. Leave out the library `but`.
    fn files_named(&self, but: Option<&str>) -> (FileClaims, Option<String>) {
        let mut named = FileClaims::new();
        let Some(dir) = self.dir.as_deref() else { return (named, None) };
        let (paths, listed) = library_paths(dir);
        let mut unread = listed.is_err().then(|| dir.to_string());
        for path in paths {
            let id = stem_of(&path);
            if but == Some(id.as_str()) {
                continue;
            }
            match read_library(&path) {
                Some(lib) => lib.add_claims(&id, &mut named),
                None => _ = unread.get_or_insert(path),
            }
        }
        (named, unread)
    }

    /// The library folder when it is not there. [`Self::files_named`] takes such a folder for one without files.
    #[cfg(not(target_arch = "wasm32"))]
    fn missing_dir(&self) -> Option<String> {
        self.dir.clone().filter(|dir| !std::path::Path::new(dir).is_dir())
    }

    #[cfg(target_arch = "wasm32")]
    fn missing_dir(&self) -> Option<String> {
        None
    }

    /// Bring [`Self::other_claims`] up to date for the library files beside that of library `id`, when `lib`, which its file
    /// holds, has linked files. A file is read again when its stamp has changed, when it was too new to tell, or when
    /// it could not be read.
    fn refresh_other_claims(&mut self, id: &str, lib: &Library) {
        if lib.linked_files(None).is_empty() {
            return;
        }
        let mut known = std::mem::take(&mut self.other_claims);
        for path in self.dir.as_deref().map(|dir| library_paths(dir).0).unwrap_or_default() {
            let other = stem_of(&path);
            let kept = known.remove(&other);
            if other == id {
                self.other_claims.extend(kept.map(|kept| (other, kept)));
                continue;
            }
            let Some(stamp) = crate::file_access::unconfined(|| fileio::source_stamp(&path)) else { continue };
            if let Some(kept) = kept.filter(|(at, _)| at.link_time.is_some() && *at == stamp) {
                self.other_claims.insert(other, kept);
                continue;
            }
            let Some(library) = read_library(&path) else { continue };
            let mut named = FileClaims::new();
            library.add_claims(&other, &mut named);
            self.other_claims.insert(other, (stamp, named));
        }
    }

    /// Read library `id` and refresh its linked files here. When its file is gone, keep links nobody else
    /// names. When it can't be read, keep all of them.
    pub(super) fn read_again(&mut self, id: &str) -> Option<Library> {
        self.read_again_noting(id, |_| {})
    }

    /// Let the caller see the claims in the library file before resolving them.
    fn read_again_noting(&mut self, id: &str, note: impl FnOnce(&Library)) -> Option<Library> {
        let path = self.path(id)?;
        let here = self.get(id)?;
        let Some(mut lib) = read_library(&path) else {
            if here.graphics.iter().any(|g| !g.linked_files.is_empty()) && self.file_gone(id) {
                let (named, _) = self.files_named(Some(id));
                for g in self.libs.iter_mut().filter(|(i, _)| i == id).flat_map(|(_, lib)| &mut lib.graphics) {
                    g.linked_files.retain(|file| !named.contains_key(&file.to_lowercase()));
                }
                self.own_links(id);
            }
            return None;
        };
        note(&lib);
        self.refresh_other_claims(id, &lib);
        let mut staying = self.links_to_keep(id, &lib, self.get(id)?);
        for g in &mut lib.graphics {
            g.linked_files.retain(|file| staying.remove(&file.to_lowercase()));
        }
        lib.own_links(id);
        if let Some((_, here)) = self.libs.iter_mut().find(|(i, _)| i == id) {
            for g in &mut here.graphics {
                // A change first looks for linked files that this leaves out ([`Self::missed_links`]).
                let there = lib.graphics.iter().find(|x| x.is_still(g));
                g.linked_files = there.map(|x| x.linked_files.clone()).unwrap_or_default();
            }
            here.links_moved.clone_from(&lib.links_moved);
            here.own_links(id);
        }
        Some(lib)
    }

    /// The linked files of `lib` that no other library file has a better claim to, as [`Self::other_claims`] has them. On a
    /// tie, keep a file only if it was here already, or if no library here has it and this one is the first here that
    /// claims it as well, as [`Self::drop_shared_links`] chooses.
    fn links_to_keep(&self, id: &str, lib: &Library, here: &Library) -> HashSet<String> {
        let had: HashSet<_> = here.linked_files(None).into_iter().map(|file| file.to_lowercase()).collect();
        let kept_here: HashSet<_> = self.libs.iter().flat_map(|(_, lib)| lib.linked_files(None)).map(|file| file.to_lowercase()).collect();
        let mut named = FileClaims::new();
        lib.add_claims(id, &mut named);
        named
            .into_iter()
            .filter_map(|(file, mut claims)| {
                let others = self.other_claims.iter().filter(|(other, _)| *other != id);
                claims.extend(others.filter_map(|(_, (_, named))| named.get(&file)).flatten().cloned());
                let best = best_claim(&claims)?;
                let takes_tie = || had.contains(&file) || (!kept_here.contains(&file) && self.first_claimant(&claims).as_deref() == Some(id));
                (best.index == 0 && (!best.tied || takes_tie())).then_some(file)
            })
            .collect()
    }

    /// The first library here, in the order of [`Self::libs`], with the best of `claims`.
    fn first_claimant(&self, claims: &[LinkClaim]) -> Option<String> {
        let place: HashMap<_, _> = self.libs.iter().enumerate().map(|(at, (id, _))| (id.as_str(), at)).collect();
        let mut claims = claims.to_vec();
        claims.retain(|claim| place.contains_key(claim.library.as_str()));
        claims.sort_by_key(|claim| place.get(claim.library.as_str()).copied());
        let best = best_claim(&claims)?;
        claims.get(best.index).map(|claim| claim.library.clone())
    }

    /// Record a count above every claim to each file being moved, including unfinished moves. It is an error while a
    /// library file can't be read, since a higher count in it would win once the file can be read again, and while the
    /// folder is missing, for the files in it.
    pub(super) fn next_link_moves(&self, from: &str, source: &Library, files: &[String]) -> Result<BTreeMap<String, LinkMove>> {
        if files.is_empty() {
            return Ok(BTreeMap::new());
        }
        let (named, unread) = self.files_named(None);
        if let Some(path) = unread.or_else(|| self.missing_dir()) {
            return Err(EngineError::Other(format!(
                "a graphic that is placed linked can't be moved to another library while `{path}` can't be read"
            )));
        }
        files
            .iter()
            .map(|file| {
                let claims = named.get(&file.to_lowercase()).into_iter().flatten();
                let count = claims.filter_map(LinkClaim::count).chain(source.claim(from, file).count()).max().unwrap_or(0);
                let count =
                    count.checked_add(1).ok_or_else(|| EngineError::Other(format!("the linked file `{file}` has reached its move count limit")))?;
                Ok((file.clone(), LinkMove { from: from.to_string(), count }))
            })
            .collect()
    }

    /// Give the graphics of library `id` the linked files that its file gives them ([`Self::read_again`]).
    pub(super) fn refresh_links(&mut self, id: &str) {
        self.read_again(id);
    }

    /// Reads library `id` again when a graphic with a linked file in its file is not here, or has another name
    /// or other art here: another window added, linked, renamed or edited it, and a change from here would
    /// drop the link or put the old art back → the items open for editing that differ there
    /// ([`Self::replace`]). `None` when every linked graphic is the same here.
    fn missed_links(&mut self, id: &str) -> Option<Vec<EditedItem>> {
        let file = self.read_again(id)?;
        let here = &self.get(id)?.graphics;
        let same = |g: &LibraryGraphic| here.iter().any(|x| x.id == g.id && x.name == g.name && x.data == g.data);
        let missed = file.graphics.iter().any(|g| !g.linked_files.is_empty() && !same(g));
        missed.then(|| self.replace(id, file, None))
    }

    /// Take the linked files `files` from the graphics of library `id`, here and not in its file.
    pub(super) fn forget_files(&mut self, id: &str, files: &[String]) {
        if let Some((_, lib)) = self.libs.iter_mut().find(|(i, _)| i == id) {
            lib.give_back_links(files);
            lib.own_links(id);
        }
    }

    /// Write the art `data` (base64) to the linked graphic's file `file`, unless it has it already.
    /// The folder is the app's own: automation roots don't apply, as for the library files. A file that was
    /// written whole, though its folder could not be flushed, is written, as a library's is.
    fn write_linked(&self, file: &str, data: &str) -> std::result::Result<(), WriteFailed> {
        let Some(path) = self.linked_path(file) else { return Ok(()) };
        let bytes = art_bytes(data).ok_or_else(|| EngineError::Other("the graphic's data is damaged".into()))?;
        crate::file_access::unconfined(|| {
            if fileio::read_file(&path).is_ok_and(|now| now == bytes) {
                return Ok(());
            }
            if let Some(dir) = std::path::Path::new(&path).parent() {
                fileio::create_dir(&dir.to_string_lossy())?;
            }
            match fileio::write_file_leaving(&path, &bytes) {
                Err(e) if e.left == fileio::Left::Written => log::warn!("{}", e.error),
                written => written?,
            }
            Ok(())
        })
    }

    /// Delete the linked graphics' files `files` that no library file names any more, or none while the
    /// folder or a library file can't be read → why files stay that no graphic has any more: their links go on
    /// showing the art. The graphics are gone by then, so that is a warning.
    #[must_use]
    pub(super) fn discard_linked(&self, files: Vec<String>) -> Vec<String> {
        if files.is_empty() {
            return vec![];
        }
        let (named, unread) = self.files_named(None);
        if unread.is_some() {
            let why = "links to the deleted graphics still show their art: the linked files are kept while the library folder, or a library file that may name them, can't be read";
            return vec![why.into()];
        }
        let gone = files.into_iter().filter(|file| !named.contains_key(&file.to_lowercase())).filter_map(|file| self.linked_path(&file));
        gone.filter_map(|path| remove_file(&path).err())
            .map(|e| format!("links to a deleted graphic still show its art: its linked file can't be deleted: {e}"))
            .collect()
    }

    /// Delete the linked file `file`, made for a placement that failed. When a library file may name it
    /// already (`named`), it goes as those of a deleted graphic do → why it stays.
    fn remove_new(&self, file: String, named: bool) -> Vec<String> {
        if named {
            return self.discard_linked(vec![file]);
        }
        let removed = self.linked_path(&file).map_or(Ok(()), |path| remove_file(&path));
        removed.err().map(|e| format!("the new linked file can't be deleted: {e}")).into_iter().collect()
    }

    /// Write the linked files of graphic `at` that don't have its art, after a save of it. A save that
    /// `changed` nothing writes them only while the library's file has the same art as here: another
    /// window may have saved newer art. → a warning for each file that was not written: the library has the art
    /// by then, and the next save tries again.
    pub(super) fn write_links_of(&mut self, at: &EditedItem, changed: bool) -> Vec<String> {
        if at.item.kind != ItemKind::Graphic || (!changed && self.read_again(&at.library).is_none_or(|file| file.stored(&at.item) != self.stored(at)))
        {
            return vec![];
        }
        let Some(g) = self.get(&at.library).and_then(|lib| lib.graphics.iter().find(|g| g.id == at.item.item)) else { return vec![] };
        let failed = g.linked_files.iter().filter_map(|file| self.write_linked(file, &g.data).err());
        failed
            .map(|WriteFailed { left, error }| match left {
                fileio::Left::Damaged => format!("the graphic was saved, but its linked file is damaged until the next save writes it: {error}"),
                _ => format!("the graphic was saved, but its linked copies still show the art from before: {error}"),
            })
            .collect()
    }
}

impl LibraryGraphic {
    /// Whether `file` is one of its linked files.
    fn has_file(&self, file: &str) -> bool {
        self.linked_files.iter().any(|own| own.to_lowercase() == file.to_lowercase())
    }

    /// Whether it is the graphic `was`, read again. With another name, other art and none of its linked files
    /// it is another one: a free id is used again, and a linked file's name is not.
    fn is_still(&self, was: &Self) -> bool {
        self.id == was.id && (self.name == was.name || self.data == was.data || was.linked_files.iter().any(|file| self.has_file(file)))
    }
}

/// The library graphic that Edit Original opens ([`Session::linked_graphic`]).
pub struct LinkedGraphic {
    /// Its library's id.
    pub library: String,
    /// Its id.
    pub item: String,
    /// What reading its library again did to other documents that were open, or that its file can't be read.
    pub warning: Option<String>,
}

impl Session {
    /// The library graphic whose linked file is the file at `path`, for `library.editGraphic`. Another
    /// window may have saved or moved it: unless a document is open to edit it, its library is read again
    /// from its file. Documents of other items that were changed or deleted there save to them no more, as
    /// after a save that finds such a change. `None` for a file that is not in the linked graphics' folder. One
    /// there that no library names is an error: what is saved to it could be written over.
    pub fn linked_graphic(&mut self, path: &str) -> Result<Option<LinkedGraphic>> {
        let Some(name) = self.libraries.linked_name(path) else { return Ok(None) };
        let gone = "no library has the graphic of this linked file: it was deleted, or its library's file can't be read";
        let at = self.libraries.graphic_of_file(name).ok_or_else(|| EngineError::Other(gone.into()))?;
        // The id alone could be that of an earlier graphic here.
        let known = self.libraries.get(&at.library).is_some_and(|lib| lib.graphics.iter().any(|g| g.id == at.item.item && g.has_file(name)));
        let unreadable = "the library's file can't be read: the graphic opens as this window has it, and saving a change to it is an error until the file can be read";
        let mut warning = None;
        if known && self.docs.iter().any(|st| self.libraries.edited_in(st) == Some(&at)) {
            if self.libraries.path(&at.library).is_some_and(|path| read_library(&path).is_none()) && !self.libraries.file_gone(&at.library) {
                warning = Some(unreadable.to_string());
            }
        } else {
            let differ = self.libraries.take_from_file(&at, true).unwrap_or_else(|_| {
                warning = Some(unreadable.to_string());
                vec![]
            });
            if differ.iter().any(|item| open_to_edit(self, item)) {
                let why = "items open for editing were changed or deleted in the library's file, which was read again: save their documents to files of their own to keep them";
                warning = Some(why.to_string());
            }
            for item in &differ {
                end_edits(self, &item.library, Some(&item.item));
            }
        }
        Ok(Some(LinkedGraphic { library: at.library, item: at.item.item, warning }))
    }
}

/// Before a change of library `id`: an error when the change would drop the link of a graphic that another
/// window added or changed, or put its old art or name back ([`Libraries::missed_links`]). The library has
/// been read again by then, so the next try starts from what that window saved.
pub(super) fn keep_links(s: &mut Session, id: &str) -> Result<()> {
    let Some(differ) = s.libraries.missed_links(id) else { return Ok(()) };
    let edited = if differ.iter().any(|item| open_to_edit(s, item)) {
        ". Items open for editing were changed or deleted there: save their documents to files of their own to keep them"
    } else {
        ""
    };
    for item in &differ {
        end_edits(s, &item.library, Some(&item.item));
    }
    Err(EngineError::Other(format!("the library was changed outside this window and has been read again: try again{edited}")))
}

impl Library {
    /// The first graphic that names this lowercase linked file name, and the name as stored.
    fn naming(&self, id: &str, name: &str) -> Option<(EditedItem, &str)> {
        let (g, file) = self.graphics.iter().find_map(|g| {
            let file = g.linked_files.iter().find(|file| file.to_lowercase() == name)?;
            Some((g, file.as_str()))
        })?;
        let at = EditedItem { library: id.to_string(), item: ItemRef { kind: ItemKind::Graphic, item: g.id.clone() } };
        Some((at, file))
    }

    /// The linked files of its graphics `refs` names, or of all without `refs`.
    pub(super) fn linked_files(&self, refs: Option<&[ItemRef]>) -> Vec<String> {
        let wanted = |g: &LibraryGraphic| refs.is_none_or(|refs| refs.iter().any(|r| r.kind == ItemKind::Graphic && r.item == g.id));
        self.graphics.iter().filter(|g| wanted(g)).flat_map(|g| g.linked_files.iter().cloned()).collect()
    }

    /// Whether the linked files it has belong to it, as library `id`.
    fn owns_links(&self, id: &str) -> bool {
        self.links_owner.as_deref() == Some(id)
    }

    /// How library `id` names the linked file `file`.
    fn claim(&self, id: &str, file: &str) -> LinkClaim {
        LinkClaim { library: id.to_string(), owned: self.owns_links(id), movement: self.links_moved.get(file).cloned() }
    }

    /// Add one claim per linked file from this library.
    fn add_claims(&self, id: &str, named: &mut FileClaims) {
        for file in self.linked_files(None) {
            let claims = named.entry(file.to_lowercase()).or_default();
            if claims.last().is_none_or(|claim| claim.library != id) {
                claims.push(self.claim(id, &file));
            }
        }
    }

    /// The linked files it has belong to it, as library `id`, from now on.
    fn own_links(&mut self, id: &str) {
        let files: HashSet<String> = self.linked_files(None).into_iter().collect();
        self.links_owner = (!files.is_empty()).then(|| id.to_string());
        self.links_moved.retain(|file, _| files.contains(file));
    }

    /// Without the linked files, which stay with the graphics this library's were copied from.
    pub(super) fn forget_links(&mut self) {
        self.links_owner = None;
        self.links_moved.clear();
        for g in &mut self.graphics {
            g.linked_files.clear();
        }
    }

    /// Record the moves and give existing graphics the links of the graphics merged into them.
    /// Return the files given to those graphics.
    pub(super) fn take_over_links(&mut self, got: &[Received], links: Vec<Vec<String>>, moved: BTreeMap<String, LinkMove>) -> Vec<String> {
        self.links_moved.extend(moved);
        let mut given = vec![];
        for (now, files) in got.iter().filter(|x| x.r.kind == ItemKind::Graphic).zip(links).filter(|(now, _)| now.existing) {
            if let Some(g) = self.graphics.iter_mut().find(|g| g.id == now.r.item) {
                g.linked_files.extend(files.iter().cloned());
                given.extend(files);
            }
        }
        given
    }

    /// Take back the linked files `given` that [`Self::take_over_links`] gave.
    pub(super) fn give_back_links(&mut self, given: &[String]) {
        for g in &mut self.graphics {
            g.linked_files.retain(|file| !given.contains(file));
        }
    }
}

/// `library.use` with `place: "linked"`: place the graphic's file linked, centered as a copy is.
pub(super) fn use_linked(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "library.use";
    let center = place_center(s, p)?;
    // A replay (the journal) places the file that was placed, whatever the library has now.
    let (path, name, new) = match p.get("recorded") {
        Some(r) => {
            let text = |key: &str| str_param(r, key).map(str::to_string).ok_or_else(|| bad(C, "the recorded graphic is damaged"));
            (text("path")?, text("name")?, None)
        }
        None => linked_file(s, p, C)?,
    };
    s.note_journal("recorded", json!({ "path": path, "name": name }));
    // Whether the library may name the new file.
    let mut named = false;
    let placed = in_one_step(s, |s| {
        let placed = s.execute("file.place", &json!({ "path": path, "link": true, "crop": "bounding", "at": [center.x, center.y] }))?;
        let id = placed["ids"][0].as_u64().map(NodeId).ok_or_else(|| bad(C, "the graphic was not placed"))?;
        // Named after the graphic, as its file's name has a code in it.
        s.edit("Place", |d, _| {
            if let Some(n) = d.node_mut(id) {
                n.name = Some(name.clone());
            }
            Ok(())
        })?;
        // Last, so that no other window uses the file of a placement that failed.
        if let Some(new) = &new {
            read_library_of(s, &new.at, C)?;
            named = true;
            give_file(s, new, C)?;
        }
        Ok(placed)
    });
    let placed = match (placed, new) {
        (Err(e), Some(new)) => return Err(with_reasons(e, &s.libraries.remove_new(new.file, named))),
        (placed, _) => placed?,
    };
    let mut r = json!({ "kind": "graphic", "ids": placed["ids"], "linked": true });
    let warnings: Vec<String> = placed["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
    Imported::warn(&warnings, &mut r);
    Ok(r)
}

/// A linked file that [`linked_file`] made, which no library names yet.
struct NewFile {
    /// Its graphic.
    at: EditedItem,
    /// Its name.
    file: String,
    /// The art in it, base64.
    data: String,
}

/// Give the graphic of `new` its file, and save the library.
fn give_file(s: &mut Session, new: &NewFile, cmd: &str) -> Result<()> {
    s.libraries.change(&new.at.library, |lib| {
        let g = lib.graphics.iter_mut().find(|g| g.id == new.at.item.item && g.data == new.data);
        let g = g.ok_or_else(|| bad(cmd, "the graphic was changed outside this window while it was placed: place it again"))?;
        g.linked_files.push(new.file.clone());
        Ok(())
    })
}

/// `error`, followed by why files stay.
fn with_reasons(error: EngineError, left: &[String]) -> EngineError {
    if left.is_empty() { error } else { EngineError::Other(format!("{error}; {}", left.join("; "))) }
}

/// Read the library of graphic `at` again where its file has anything else than here: another window may
/// have linked the graphic, or changed it or other items, and a save from here on would write over that. An
/// error when an item open for editing here was changed or deleted there, and when the file is gone.
fn read_library_of(s: &mut Session, at: &EditedItem, cmd: &str) -> Result<()> {
    let differ = s.libraries.take_from_file(at, true).map_err(|_| bad(cmd, "the library's file can't be read"))?;
    if !differ.is_empty() {
        // As a save does: one from here on would write over the other window's change.
        for item in &differ {
            end_edits(s, &item.library, Some(&item.item));
        }
        let why = "items open for editing were changed or deleted in the library's file, which was read again: save their documents to files of their own to keep them, and place the graphic again";
        return Err(bad(cmd, why));
    }
    // Its linked file may be deleted with it, and a write here would bring both back.
    if s.libraries.file_gone(&at.library) {
        return Err(bad(cmd, "the library's file is gone: the library was deleted or moved outside this window"));
    }
    Ok(())
}

/// The file of the graphic `p` names, holding its art as it is now, the graphic's name, and the file again
/// when it was made for this.
fn linked_file(s: &mut Session, p: &Value, cmd: &str) -> Result<(String, String, Option<NewFile>)> {
    let (id, _, item) = item_param(s, p, cmd)?;
    let lib = s.libraries.get(&id).ok_or_else(|| bad(cmd, format!("no library `{id}`")))?;
    let g = lib.graphics.iter().find(|g| g.id == item).or_else(|| lib.graphics.iter().find(|g| g.name == item));
    let g = g.ok_or_else(|| bad(cmd, format!("the library has no item `{item}`")))?;
    let was = g.clone();
    let at = EditedItem { library: id, item: ItemRef { kind: ItemKind::Graphic, item: g.id.clone() } };
    if !s.libraries.can_link() {
        let why = "a graphic can be placed linked only where libraries are kept in a folder: the web app and sessions without a window have none";
        return Err(bad(cmd, why));
    }
    read_library_of(s, &at, cmd)?;
    let g = s.libraries.get(&at.library).and_then(|lib| lib.graphics.iter().find(|g| g.id == at.item.item));
    let g = g.ok_or_else(|| bad(cmd, format!("the library has no item `{item}`")))?;
    if !g.is_still(&was) {
        let why =
            "the graphic was deleted outside this window and another one has its place: the library has been read again, pick the graphic again";
        return Err(bad(cmd, why));
    }
    let (name, data) = (g.name.clone(), g.data.clone());
    let (file, is_new) = match g.linked_files.first() {
        Some(file) => (file.clone(), false),
        None => (new_file_name(&name)?, true),
    };
    let path = s.libraries.linked_path(&file).ok_or_else(|| bad(cmd, "the library folder is gone"))?;
    // Nothing is written for a caller that may not read the file it would place.
    crate::file_access::check_read(&path).map_err(|e| bad(cmd, e))?;
    if let Err(e) = s.libraries.write_linked(&file, &data) {
        // One cut short would stay with no library that names it.
        let left = if is_new { s.libraries.remove_new(file, false) } else { vec![] };
        return Err(with_reasons(e.error, &left));
    }
    Ok((path, name, is_new.then_some(NewFile { at, file, data })))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    /// While the library folder can't be listed, any linked file may still be in use: it stays, with a warning.
    #[test]
    fn a_folder_that_cannot_be_listed_keeps_the_linked_files() {
        let dir = vectorcraft_testkit::TempDir::new("library-linked-unlisted");
        // A file in place of the folder can't be listed on any system.
        let file = dir.join("folder");
        std::fs::write(&file, b"").unwrap();
        for (path, kept) in [(file, true), (dir.join("missing"), false)] {
            let libraries = Libraries { dir: Some(path.to_string_lossy().into_owned()), ..Default::default() };
            assert_eq!(libraries.files_named(None).1, libraries.dir.clone().filter(|_| kept));
            assert_eq!(libraries.discard_linked(vec!["Logo-1.vectorcraft".into()]).len(), usize::from(kept));
        }
    }

    /// Two library files that claim a linked file alike: the library that has it here keeps it, and when none
    /// does the first one takes it, as after a restart.
    #[test]
    fn a_tied_linked_file_goes_to_the_first_library_when_none_has_it() {
        const FILE: &str = "Logo-1.vectorcraft";
        let library = |id: &str, files: &[&str]| {
            let graphic = LibraryGraphic {
                id: "1".into(),
                name: "Logo".into(),
                width: 10.0,
                height: 10.0,
                data: String::new(),
                thumbnail: String::new(),
                linked_files: files.iter().map(|file| (*file).to_string()).collect(),
            };
            let mut lib = Library { name: id.into(), graphics: vec![graphic], ..Default::default() };
            lib.own_links(id);
            lib
        };
        for (held_by, want) in [(None, "A"), (Some("A"), "A"), (Some("B"), "B")] {
            let here = |id: &str| library(id, if held_by == Some(id) { &[FILE] } else { &[] });
            let mut libraries = Libraries { libs: ["A", "B"].map(|id| (id.to_string(), here(id))).into(), ..Default::default() };
            for id in ["A", "B"] {
                let mut named = FileClaims::new();
                library(id, &[FILE]).add_claims(id, &mut named);
                let stamp = SourceStamp { link_time: Some(1), ..SourceStamp::new(1, None) };
                libraries.other_claims.insert(id.into(), (stamp, named));
            }
            for id in ["A", "B"] {
                let kept = libraries.links_to_keep(id, &library(id, &[FILE]), &here(id));
                assert_eq!(kept.contains(&FILE.to_lowercase()), id == want, "library {id}, held by {held_by:?}");
            }
        }
    }

    /// The libraries of another folder can have the ids and file stamps of those before.
    #[test]
    fn another_library_folder_starts_without_the_claims_of_the_one_before() {
        let dir = vectorcraft_testkit::TempDir::new("library-linked-other-folder");
        let mut libraries = Libraries::default();
        let stamp = SourceStamp { link_time: Some(1), ..SourceStamp::new(1, None) };
        libraries.other_claims.insert("Brand".into(), (stamp, FileClaims::new()));
        libraries.set_dir(Some(dir.to_string_lossy().into_owned()));
        assert_eq!(libraries.other_claims.len(), 0);
    }
}
