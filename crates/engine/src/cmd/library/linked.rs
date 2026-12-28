//! Graphics placed linked (`library.use` with `place: "linked"`). The first time a graphic is placed
//! that way its art is written to a file of its own in the [`LINKED_DIR`] folder of the library
//! folder, and the document gets a placed document linked to that file: the Links panel, exports
//! and Package treat it as any other one. The graphic keeps the file's name, so the file follows
//! it when it is renamed or moved to another library (also onto a graphic there with the same art), and a save of the graphic
//! (`library.editGraphic`) writes it again. Deleting the graphic deletes the file, and the links to
//! it are missing from then on. Graphic ids are used again once they are free, so a link never
//! relies on one.

use std::collections::HashSet;

use serde_json::{Value, json};
use vectorcraft_doc::NodeId;

use super::super::{EngineError, Result, Session, bad, fileio, str_param};
use super::{
    EditedItem, Imported, ItemKind, ItemRef, Kind, Libraries, Library, LibraryGraphic, Received, file_stem_for, in_one_step, item_param,
    place_center, remove_file,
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

    /// The graphic whose linked file is the file at `path`, as (its library's id, its id).
    pub fn linked_graphic(&self, path: &str) -> Option<(&str, &str)> {
        let name = std::path::Path::new(path).file_name()?.to_str()?;
        let is_file = |file: &str| file.eq_ignore_ascii_case(name) && self.linked_path(file).is_some_and(|own| fileio::same_file(&own, path));
        self.libs.iter().find_map(|(id, lib)| {
            let g = lib.graphics.iter().find(|g| g.linked_files.iter().any(|file| is_file(file)))?;
            Some((id.as_str(), g.id.as_str()))
        })
    }

    /// Of the graphics that name one linked file (a library file copied in the folder), only the
    /// first keeps it: a save of another would change what the first one's links show.
    pub(super) fn drop_shared_links(&mut self) {
        let mut seen = HashSet::new();
        for g in self.libs.iter_mut().flat_map(|(_, lib)| &mut lib.graphics) {
            g.linked_files.retain(|file| seen.insert(file.to_lowercase()));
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

    /// Delete the linked graphics' files `files` that no graphic names any more. The graphics are
    /// gone by then, so a file that can't be deleted is only logged.
    pub(super) fn discard_linked(&self, files: Vec<String>) {
        for file in files {
            let named = self.libs.iter().flat_map(|(_, lib)| &lib.graphics).any(|g| g.linked_files.contains(&file));
            if let Some(path) = self.linked_path(&file).filter(|_| !named)
                && let Err(e) = remove_file(&path)
            {
                log::warn!("{e}");
            }
        }
    }

    /// Write the files of graphic `at` again after a save of it: all of them when its art `changed`, else those
    /// that could not be written before.
    pub(super) fn write_links_of(&mut self, at: &EditedItem, changed: bool) -> Result<()> {
        if at.item.kind != ItemKind::Graphic {
            return Ok(());
        }
        let Some(g) = self.get(&at.library).and_then(|lib| lib.graphics.iter().find(|g| g.id == at.item.item)) else { return Ok(()) };
        let files = g.linked_files.iter().filter(|file| changed || self.unwritten.contains(*file));
        let written: Vec<(String, Result<()>)> = files.map(|file| (file.clone(), self.write_linked(file, &g.data))).collect();
        let mut result = Ok(());
        for (file, r) in written {
            if r.is_ok() {
                self.unwritten.remove(&file);
            } else {
                self.unwritten.insert(file);
                result = r;
            }
        }
        result
    }

    /// Add the linked files that `file`, the library file as another program left it, gives graphic `at`: a save
    /// would take them from it.
    pub(super) fn take_links(&mut self, at: &EditedItem, file: &Library) {
        let of = |lib: &Library| lib.graphics.iter().position(|g| at.item.kind == ItemKind::Graphic && g.id == at.item.item);
        let Some(theirs) = of(file).and_then(|i| file.graphics.get(i)) else { return };
        if let Some((_, lib)) = self.libs.iter_mut().find(|(id, _)| *id == at.library)
            && let Some(g) = of(lib).and_then(|i| lib.graphics.get_mut(i))
        {
            g.linked_files.clone_from(&theirs.linked_files);
        }
        self.drop_shared_links();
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
    if Kind::of(p, C)? != Kind::Graphic {
        return Err(bad(C, "only a graphic can be placed linked"));
    }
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
    let (key, name, data) = (g.id.clone(), g.name.clone(), g.data.clone());
    if !s.libraries.can_link() {
        let why = "a graphic can be placed linked only where libraries are kept in a folder: the web app and sessions without a window have none";
        return Err(bad(cmd, why));
    }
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
            s.libraries.discard_linked(vec![file]);
            return Err(e);
        }
    }
    Ok((path, name))
}
