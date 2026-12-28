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

use std::collections::HashSet;

use serde_json::{Value, json};
use vectorcraft_doc::NodeId;

use super::super::{EngineError, Result, Session, bad, fileio, str_param};
use super::{
    EditedItem, Imported, ItemKind, ItemRef, Libraries, Library, LibraryGraphic, Received, end_edits, file_stem_for, in_one_step, item_param,
    library_paths, open_to_edit, place_center, read_library, remove_file, stem_of,
};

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
fn new_file_name(name: &str, data: &str) -> String {
    let start: String = file_stem_for(name).chars().take(NAME_PART).collect();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let mark = vectorcraft_doc::links::hash_bytes(format!("{now} {data}").as_bytes());
    format!("{}-{}{SUFFIX}", start.trim_end(), mark.trim_start_matches("img"))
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

    /// The graphic whose linked file is the file at `path`, as the library files have it now: another
    /// window may have linked or moved it since the libraries were read. The graphics here are asked where a
    /// library's file can't be read.
    fn graphic_of_file(&mut self, path: &str) -> Option<EditedItem> {
        let name = std::path::Path::new(path).file_name()?.to_str()?;
        if !self.linked_path(name).is_some_and(|own| fileio::same_file(&own, path)) {
            return None;
        }
        let found = |id: &str, lib: &Library| {
            let g = lib.graphics.iter().find(|g| g.has_file(name))?;
            Some(EditedItem { library: id.to_string(), item: ItemRef { kind: ItemKind::Graphic, item: g.id.clone() } })
        };
        for id in self.libs.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>() {
            if let Some(at) = self.read_again(&id).and_then(|file| found(&id, &file)) {
                return Some(at);
            }
        }
        self.libs.iter().find_map(|(id, lib)| found(id, lib))
    }

    /// Whether library `id` is kept in a file that is gone.
    fn file_gone(&self, id: &str) -> bool {
        // The folder is the app's own, as for [`Self::write_linked`].
        self.path(id).is_some_and(|path| crate::file_access::unconfined(|| matches!(std::path::Path::new(&path).try_exists(), Ok(false))))
    }

    /// Of the graphics that name one linked file (a library file copied in the folder), only the
    /// first keeps it: a save of another would change what the first one's links show.
    pub(super) fn drop_shared_links(&mut self) {
        let mut seen = HashSet::new();
        for g in self.libs.iter_mut().flat_map(|(_, lib)| &mut lib.graphics) {
            g.linked_files.retain(|file| seen.insert(file.to_lowercase()));
        }
    }

    /// The linked files that the library files name, in lower case, and whether each library file could be
    /// read. The file of library `but` is left out.
    fn files_named(&self, but: Option<&str>) -> (HashSet<String>, bool) {
        let mut named = HashSet::new();
        let mut all_read = true;
        for path in self.dir.as_deref().map(library_paths).unwrap_or_default() {
            if but.is_some_and(|id| stem_of(&path) == id) {
                continue;
            }
            match read_library(&path) {
                Some(lib) => named.extend(lib.linked_files(None).iter().map(|file| file.to_lowercase())),
                None => all_read = false,
            }
        }
        (named, all_read)
    }

    /// Library `id` as its file has it now; its graphics here get the linked files they have there. A file
    /// that is new to the library and that another library file names too (one of them is a copy) stays with
    /// the other one. `None` without a library file to read: when it is gone, the graphics here keep only the
    /// linked files that no other library file names; when it can't be read, they keep all.
    pub(super) fn read_again(&mut self, id: &str) -> Option<Library> {
        let path = self.path(id)?;
        let had: HashSet<String> = self.get(id)?.linked_files(None).iter().map(|file| file.to_lowercase()).collect();
        let Some(mut lib) = read_library(&path) else {
            if !had.is_empty() && self.file_gone(id) {
                let (named, _) = self.files_named(Some(id));
                for g in self.libs.iter_mut().filter(|(i, _)| i == id).flat_map(|(_, lib)| &mut lib.graphics) {
                    g.linked_files.retain(|file| !named.contains(&file.to_lowercase()));
                }
            }
            return None;
        };
        let is_new = |file: &String| !had.contains(&file.to_lowercase());
        let elsewhere = if lib.linked_files(None).iter().any(is_new) { self.files_named(Some(id)).0 } else { HashSet::new() };
        let mut seen = HashSet::new();
        for g in &mut lib.graphics {
            g.linked_files.retain(|file| {
                let key = file.to_lowercase();
                (had.contains(&key) || !elsewhere.contains(&key)) && seen.insert(key)
            });
        }
        for g in self.libs.iter_mut().filter(|(i, _)| i == id).flat_map(|(_, lib)| &mut lib.graphics) {
            // With another name, other art and none of its linked files it is another graphic: a free id is
            // used again, and a linked file's name is not.
            let same = |x: &LibraryGraphic| x.name == g.name || x.data == g.data || g.linked_files.iter().any(|file| x.has_file(file));
            let there = lib.graphics.iter().find(|x| x.id == g.id && same(x));
            g.linked_files = there.map(|x| x.linked_files.clone()).unwrap_or_default();
        }
        Some(lib)
    }

    /// Give the graphics of library `id` the linked files that its file gives them ([`Self::read_again`]).
    pub(super) fn refresh_links(&mut self, id: &str) {
        self.read_again(id);
    }

    /// Take the linked files `files` from the graphics of library `id`, here and not in its file.
    pub(super) fn forget_files(&mut self, id: &str, files: &[String]) {
        if let Some((_, lib)) = self.libs.iter_mut().find(|(i, _)| i == id) {
            lib.give_back_links(files);
        }
    }

    /// Write the art `data` (base64) to the linked graphic's file `file`, unless it has it already.
    /// The folder is the app's own: automation roots don't apply, as for the library files.
    pub(super) fn write_linked(&self, file: &str, data: &str) -> Result<()> {
        let Some(path) = self.linked_path(file) else { return Ok(()) };
        let bytes = art_bytes(data).ok_or_else(|| EngineError::Other("the graphic's data is damaged".into()))?;
        crate::file_access::unconfined(|| {
            if fileio::read_file(&path).is_ok_and(|now| now == bytes) {
                return Ok(());
            }
            if let Some(dir) = std::path::Path::new(&path).parent() {
                fileio::create_dir(&dir.to_string_lossy())?;
            }
            fileio::write_file(&path, &bytes)
        })
    }

    /// Delete the linked graphics' files `files` that no library file names any more, or none while a
    /// library file can't be read → why files stay that no graphic has any more: their links go on
    /// showing the art. The graphics are gone by then, so that is a warning.
    #[must_use]
    pub(super) fn discard_linked(&self, files: Vec<String>) -> Vec<String> {
        if files.is_empty() {
            return vec![];
        }
        let (named, all_read) = self.files_named(None);
        if !all_read {
            let why =
                "links to the deleted graphics still show their art: the linked files are kept while a library file that may name them can't be read";
            return vec![why.into()];
        }
        let gone = files.into_iter().filter(|file| !named.contains(&file.to_lowercase())).filter_map(|file| self.linked_path(&file));
        gone.filter_map(|path| remove_file(&path).err())
            .map(|e| format!("links to a deleted graphic still show its art: its linked file can't be deleted: {e}"))
            .collect()
    }

    /// Write the linked files of graphic `at` that don't have its art, after a save of it. A save that
    /// `changed` nothing writes them only while the library's file has the same art as here: another
    /// window may have saved newer art.
    pub(super) fn write_links_of(&mut self, at: &EditedItem, changed: bool) -> Result<()> {
        if at.item.kind != ItemKind::Graphic || (!changed && self.read_again(&at.library).is_none_or(|file| file.stored(&at.item) != self.stored(at)))
        {
            return Ok(());
        }
        let Some(g) = self.get(&at.library).and_then(|lib| lib.graphics.iter().find(|g| g.id == at.item.item)) else { return Ok(()) };
        // One that fails does not keep the others from being written.
        g.linked_files.iter().map(|file| self.write_linked(file, &g.data)).fold(Ok(()), Result::and)
    }
}

impl LibraryGraphic {
    /// Whether `file` is one of its linked files.
    fn has_file(&self, file: &str) -> bool {
        self.linked_files.iter().any(|own| own.to_lowercase() == file.to_lowercase())
    }
}

/// The library graphic that Edit Original opens ([`Session::linked_graphic`]).
pub struct LinkedGraphic {
    /// Its library's id.
    pub library: String,
    /// Its id.
    pub item: String,
    /// What reading its library again did to other documents that were open.
    pub warning: Option<String>,
}

impl Session {
    /// The library graphic whose linked file is the file at `path`, for `library.editGraphic`. Another
    /// window may have saved or moved it: unless a document is open to edit it, its library is read again
    /// from its file. Documents of other items that were changed or deleted there save to them no more, as
    /// after a save that finds such a change.
    pub fn linked_graphic(&mut self, path: &str) -> Option<LinkedGraphic> {
        let at = self.libraries.graphic_of_file(path)?;
        let name = std::path::Path::new(path).file_name()?.to_str()?;
        // The id alone could be that of an earlier graphic here.
        let known = self.libraries.get(&at.library).is_some_and(|lib| lib.graphics.iter().any(|g| g.id == at.item.item && g.has_file(name)));
        let mut warning = None;
        if !(known && self.docs.iter().any(|st| self.libraries.edited_in(st) == Some(&at))) {
            // A file that can't be read leaves the graphic as it is here.
            let differ = self.libraries.changed_in_file(&at).unwrap_or_default();
            if differ.iter().any(|item| open_to_edit(self, item)) {
                let why = "items open for editing were changed or deleted in the library's file, which was read again: save their documents to files of their own to keep them";
                warning = Some(why.to_string());
            }
            for item in &differ {
                end_edits(self, &item.library, Some(&item.item));
            }
        }
        Some(LinkedGraphic { library: at.library, item: at.item.item, warning })
    }
}

impl Library {
    /// The linked files of its graphics `refs` names, or of all without `refs`.
    pub(super) fn linked_files(&self, refs: Option<&[ItemRef]>) -> Vec<String> {
        let wanted = |g: &LibraryGraphic| refs.is_none_or(|refs| refs.iter().any(|r| r.kind == ItemKind::Graphic && r.item == g.id));
        self.graphics.iter().filter(|g| wanted(g)).flat_map(|g| g.linked_files.iter().cloned()).collect()
    }

    /// Without the linked files, which stay with the graphics this library's were copied from.
    pub(super) fn forget_links(&mut self) {
        for g in &mut self.graphics {
            g.linked_files.clear();
        }
    }

    /// Give the graphics it had already the linked files `links` of the graphics it received as them (`got`,
    /// in the order of `links`) → the files given.
    pub(super) fn take_over_links(&mut self, got: &[Received], links: Vec<Vec<String>>) -> Vec<String> {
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
    // A replay (the journal) places the file that was placed, whatever the library has now.
    let (path, name) = match p.get("recorded") {
        Some(r) => {
            let text = |key: &str| str_param(r, key).map(str::to_string).ok_or_else(|| bad(C, "the recorded graphic is damaged"));
            (text("path")?, text("name")?)
        }
        None => linked_file(s, p, C)?,
    };
    s.note_journal("recorded", json!({ "path": path, "name": name }));
    let center = place_center(s, p)?;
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
        Ok(placed)
    })?;
    let mut r = json!({ "kind": "graphic", "ids": placed["ids"], "linked": true });
    let warnings: Vec<String> = placed["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
    Imported::warn(&warnings, &mut r);
    Ok(r)
}

/// The file of the graphic `p` names, holding its art as it is now, and the graphic's name.
fn linked_file(s: &mut Session, p: &Value, cmd: &str) -> Result<(String, String)> {
    let (id, _, item) = item_param(s, p, cmd)?;
    let lib = s.libraries.get(&id).ok_or_else(|| bad(cmd, format!("no library `{id}`")))?;
    let g = lib.graphics.iter().find(|g| g.id == item).or_else(|| lib.graphics.iter().find(|g| g.name == item));
    let g = g.ok_or_else(|| bad(cmd, format!("the library has no item `{item}`")))?;
    let key = g.id.clone();
    if !s.libraries.can_link() {
        let why = "a graphic can be placed linked only where libraries are kept in a folder: the web app and sessions without a window have none";
        return Err(bad(cmd, why));
    }
    // Another window may have linked the graphic, or saved newer art, since the library was read here.
    let at = EditedItem { library: id.clone(), item: ItemRef { kind: ItemKind::Graphic, item: key.clone() } };
    let differ = s.libraries.changed_in_file(&at).map_err(|_| bad(cmd, "the library's file can't be read"))?;
    if !differ.is_empty() {
        // As a save does: one from here on would write over the other window's change.
        for item in &differ {
            end_edits(s, &item.library, Some(&item.item));
        }
        let why = "items open for editing were changed or deleted in the library's file, which was read again: save their documents to files of their own to keep them, and place the graphic again";
        return Err(bad(cmd, why));
    }
    // Its linked file may be deleted with it, and a write here would bring both back.
    if s.libraries.file_gone(&id) {
        return Err(bad(cmd, "the library's file is gone: the library was deleted or moved outside this window"));
    }
    let g = s.libraries.get(&id).and_then(|lib| lib.graphics.iter().find(|g| g.id == key));
    let g = g.ok_or_else(|| bad(cmd, format!("the library has no item `{item}`")))?;
    let (name, data) = (g.name.clone(), g.data.clone());
    let (file, new) = match g.linked_files.first() {
        Some(file) => (file.clone(), false),
        None => (new_file_name(&name, &data), true),
    };
    let path = s.libraries.linked_path(&file).ok_or_else(|| bad(cmd, "the library folder is gone"))?;
    // Nothing is written for a caller that may not read the file it would place.
    crate::file_access::check_read(&path).map_err(|e| bad(cmd, e))?;
    s.libraries.write_linked(&file, &data)?;
    if new {
        let kept = s.libraries.change(&id, |lib| {
            if let Some(g) = lib.graphics.iter_mut().find(|g| g.id == key) {
                g.linked_files.push(file.clone());
            }
            Ok(())
        });
        if let Err(e) = kept {
            let left = s.libraries.discard_linked(vec![file]);
            return Err(if left.is_empty() { e } else { EngineError::Other(format!("{e}; {}", left.join("; "))) });
        }
    }
    Ok((path, name))
}
