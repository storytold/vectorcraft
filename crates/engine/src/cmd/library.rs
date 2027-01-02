//! Libraries (Window › Libraries): local libraries of graphics, colours and text styles that every
//! document can use. A library is one `.vclibrary` file (JSON) in the library folder next to the
//! preferences, which the desktop app sets; without a folder (the web, headless sessions) libraries
//! live for the session only. A graphic is kept as a native document with a PNG thumbnail: adding
//! one copies the selection as Copy does, and placing it pastes a copy as Paste does (its images,
//! symbols, patterns and swatches come along; a swatch name the document gives another colour is
//! merged into the document's). `library.editGraphic` and `library.editText` open a graphic or a text
//! item as a document of its own, and `document.save` there puts the art or the text back into the
//! library. Items can be put in user-named groups,
//! and a library can be exported to a `.vclibrary` file and imported from one (#926). Items and
//! groups are kept in the order the Libraries panel shows them, which dragging them there changes.
//! Items can be copied or moved to another library. A graphic can also be placed linked to a file
//! that follows it ([`linked`]).
//!
//! Another window of the app, or another program, can change a library's file too. Every change from here
//! first takes over what the file has ([`outside`]).
//!
//! A gradient is kept without the placement it had on its art, and fits each object it paints. A
//! pattern is kept as a native document holding one swatch's worth of the pattern (its
//! definition and the resources its art uses) and a thumbnail; using it adds the pattern to the
//! document, as its swatch, and paints the selection with it. A text style whose characters are
//! painted with patterns is kept with them, and using it adds them to the document.
//!
//! A color theme holds the 1 to 5 colors of a color group of the Swatches panel, and is added to
//! a document's swatches as a color group.
//!
//! A text item is kept as a native document of one type object with the resources it uses, and a
//! thumbnail. It is placed as it was added, without its formatting, or into type.

pub(super) mod layers;
mod linked;
mod outside;
mod text;

pub use linked::LinkedGraphic;
pub use text::TEXT_ITEM_LOSSES;

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use vectorcraft_color::harmony::THEME_SIZE;
use vectorcraft_color::swatch::{REGISTRATION, registration};
use vectorcraft_color::{Color, GradientPaint, Paint, Swatch, SwatchGroup};
use vectorcraft_doc::source::{SourceError, need_memory};
use vectorcraft_doc::{Appearance, CanvasKind, ColorMode, Document, Node, NodeId, NodeKind, TextStyleDef};

use super::clipboard::resources::Imported;
use super::fileio::{Left, WriteFailed};
use super::recovery::{FileVersion, UnflushedFile};
use super::textstyles::StyleAttrs;
use super::{CommandSpec, EngineError, Result, Session, always, bad, cmd, color_value, has_doc, ids_param, index_opt, ok, optional_point, str_param};
use crate::history::Holds;
use crate::{Clipboard, DocState};
use outside::{EDITED_THERE, change, change_items, change_read, items_to_change, read_changes, read_to_change, read_to_save};

/// The extension of a library file.
pub const LIBRARY_EXT: &str = "vclibrary";
/// The extensions of library files (open dialogs).
pub const LIBRARY_EXTS: &[&str] = &[LIBRARY_EXT];
/// The name of a library made without one.
const DEFAULT_NAME: &str = "My Library";
/// Bytes a library file may have when read or written (graphics with large images included), without a
/// look at the free memory, and the most in the web app ([`fits`]).
const MAX_FILE: u64 = 512 << 20;
/// Items of one kind a library may hold.
const MAX_ITEMS: usize = 10_000;
/// The kinds of item a library keeps, each a list of its own.
const KINDS_OF_ITEM: usize = 8;
/// Groups a library may hold.
const MAX_GROUPS: usize = 1_000;
/// Characters of a library, group or item name kept from a file.
const MAX_NAME: usize = 256;
/// Base64 bytes a graphic's thumbnail may have (a 256-pixel PNG is far smaller).
const MAX_THUMBNAIL: usize = 4 << 20;
/// Pixels a side a thumbnail may claim (they are made at most 256).
const MAX_THUMBNAIL_SIDE: u32 = 1024;
/// Stops a gradient read from a file may have (fewer than 2 is no gradient).
const MAX_STOPS: usize = 1024;
/// The name of a color theme that has none.
const DEFAULT_THEME: &str = "Color Theme";
/// The name of a text item that has none.
const DEFAULT_TEXT: &str = "Text";

/// A library: its name and its items, newest last.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Library {
    pub name: String,
    #[serde(default)]
    pub colors: Vec<LibraryColor>,
    /// Files written before color themes have none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub color_themes: Vec<LibraryTheme>,
    #[serde(default)]
    pub char_styles: Vec<LibraryStyle>,
    #[serde(default)]
    pub para_styles: Vec<LibraryStyle>,
    #[serde(default)]
    pub graphics: Vec<LibraryGraphic>,
    /// Files written before gradients and patterns have none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gradients: Vec<LibraryGradient>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patterns: Vec<LibraryPattern>,
    /// Files written before text items have none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub texts: Vec<LibraryText>,
    /// User-named groups of its items, in the order they were made (#926); an item is in one
    /// group at most, the others are ungrouped. Files written before groups have none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<LibraryGroup>,
    /// The id of the library that the linked files of its graphics belong to: its own when its file was
    /// written. Another one in a library file says that the file is a copy ([`linked`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub links_owner: Option<String>,
    /// The last move that brought each linked file here ([`linked`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub links_moved: BTreeMap<String, LinkMove>,
}

/// The source and count recorded when a linked file moves to another library.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkMove {
    /// The ID of the library the linked file came from.
    pub from: String,
    /// One more than the highest count of any claim to the linked file at the time of the move.
    pub count: u32,
}

/// A user-named group of a library's items.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LibraryGroup {
    pub name: String,
    #[serde(default)]
    pub items: Vec<ItemRef>,
}

/// A library item: its kind and its key (its name; a graphic's id).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ItemRef {
    pub kind: ItemKind,
    pub item: String,
}

/// What a library item is, as groups name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ItemKind {
    Color,
    CharStyle,
    ParaStyle,
    Graphic,
    Gradient,
    Pattern,
    ColorTheme,
    Text,
    /// A kind this version doesn't know (a newer one wrote it): dropped when the file is read.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LibraryColor {
    pub name: String,
    /// The colour; a spot colour's full-strength ink (its swatch's colour), without the tint.
    pub color: Color,
    /// A spot colour's ink (its swatch's name): using it adds the document's spot swatch of that
    /// name and links the paint to it (#5812). Files written before spot colours have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spot: Option<String>,
    /// A spot colour's tint (0..1; 1 for a process colour).
    #[serde(default = "full_tint", skip_serializing_if = "is_full_tint")]
    pub tint: f32,
}

/// A color theme: a color group of 1 to [`THEME_SIZE`] colors, in the group's order. A color's name
/// is its swatch's (a tint's or a process color's may repeat).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LibraryTheme {
    pub name: String,
    #[serde(default)]
    pub colors: Vec<LibraryColor>,
}

/// Color `c` in words: its hex value for an RGB color, else its values in its own model
/// ("C=10 M=20 Y=30 K=0", "Gray K=40", "L=52 a=70 b=-30"), as a new swatch of it is named. A
/// library color without a swatch is named this, and the Libraries panel shows it beside a name.
pub fn color_values(c: Color) -> String {
    match c {
        Color::Rgb { .. } => c.to_hex(),
        _ => vectorcraft_doc::swatches::color_name(c),
    }
}

fn full_tint() -> f32 {
    1.0
}

fn is_full_tint(t: &f32) -> bool {
    *t >= 1.0
}

/// A library color as `library.add` reads it from the selection or params, and `swatch.new` from
/// its swatch.
struct NewColor {
    name: String,
    color: Color,
    spot: Option<String>,
    tint: f32,
}

/// A graphic: the art as a native document (its own resources included) and its thumbnail.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryGraphic {
    pub id: String,
    pub name: String,
    /// Size of the art (points).
    pub width: f64,
    pub height: f64,
    /// The native document, base64.
    pub data: String,
    /// A PNG of the art, at most 256 pixels a side, base64 (empty when it draws nothing).
    #[serde(default)]
    pub thumbnail: String,
    /// The names of the files its linked placements show ([`linked`]), once it was placed linked. It has more
    /// than one after a graphic with the same art and a file of its own was moved onto it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub linked_files: Vec<String>,
}

/// A graphic or text item of a library, by the library's id and the item's key.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct EditedItem {
    library: String,
    item: ItemRef,
}

/// A gradient: its stops, kind and angle, without a placement or swatch links.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LibraryGradient {
    pub name: String,
    pub gradient: GradientPaint,
}

/// A pattern: a native document whose objects are painted with pattern `pattern` (its definition
/// and the resources its art uses), and its thumbnail.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LibraryPattern {
    pub name: String,
    /// The pattern's name in `data`.
    pub pattern: String,
    /// The native document, base64.
    pub data: String,
    /// A PNG of one swatch's worth of the pattern, at most 256 pixels a side, base64.
    #[serde(default)]
    pub thumbnail: String,
}

/// Why the folder of a library file that was written whole could not be flushed: a power cut can
/// still bring back the file as it was. `None`: it was flushed, or there is no file.
type Unflushed = Option<EngineError>;

/// A character or paragraph style.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LibraryStyle {
    #[serde(flatten)]
    pub def: TextStyleDef,
    /// A native document, base64, holding the patterns its characters are painted with and the
    /// resources their art uses; empty when they are painted with none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub data: String,
}

/// A text item: a native document of one type object without effects or an appearance of its own
/// (its character and paragraph styles and the resources its characters use included), and its
/// thumbnail.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LibraryText {
    pub name: String,
    /// The native document, base64.
    pub data: String,
    /// A PNG of the type, at most 256 pixels a side, base64.
    #[serde(default)]
    pub thumbnail: String,
}

/// The libraries of a session ([`Session::libraries`]).
#[derive(Clone, Debug, Default)]
pub struct Libraries {
    /// The library folder: none in the web app and headless sessions.
    dir: Option<String>,
    /// (id: the file's stem, library), in name order.
    libs: Vec<(String, Library)>,
    /// The library the panel shows, which commands without a `library` act on.
    current: Option<String>,
    /// See [`Self::changes`].
    changes: u64,
    /// The items `library.editGraphic` and `library.editText` opened, by their documents'
    /// [`DocState::uid`]; `None` once the item is deleted, or once the document came back from the list
    /// of closed ones without the item ([`Self::lost`]). Kept here because a `command.batch` that
    /// fails puts its documents back, but not the libraries: an item deleted in it, whose key a new
    /// one may take, stays deleted here. A closed document keeps its entry, since that batch or File ›
    /// Reopen Closed Document may open it again.
    edits: HashMap<u64, Option<EditedItem>>,
    /// How many times `document.save` has changed an item.
    saves: u64,
    /// The value of `saves` after the last save of each item.
    saved_at: HashMap<EditedItem, u64>,
    /// What the library files of the folder claimed when a library with linked files was last compared with them.
    other_claims: linked::KnownClaims,
    /// The hash of each library's file as it was last taken over or written here, by the library's id. A save
    /// replaces no other file ([`outside`]).
    known: HashMap<String, outside::FileHash>,
}

impl Libraries {
    pub fn dir(&self) -> Option<&str> {
        self.dir.as_deref()
    }

    /// How often the libraries were read, added or changed: while it stays, so does every item.
    pub fn changes(&self) -> u64 {
        self.changes
    }

    /// Set the library folder and read its libraries (unreadable files are skipped). The folder
    /// is the app's own: automation roots don't apply to it ([`crate::file_access`]).
    pub fn set_dir(&mut self, dir: Option<String>) {
        self.dir = dir;
        self.libs.clear();
        self.other_claims.clear();
        self.known.clear();
        if let Some(dir) = self.dir.clone() {
            let (paths, listed) = library_paths(&dir);
            if let Err(e) = listed {
                log::warn!("Libraries may be missing: {dir}: {e}");
            }
            for path in paths {
                if let Some(lib) = read_library(&path) {
                    self.libs.push((stem_of(&path), lib));
                }
            }
        }
        self.changed();
        // In name order, then by id, for the files that no library here owns.
        self.drop_shared_links();
    }

    /// Count a change, and put the libraries back in name order.
    fn changed(&mut self) {
        self.changes += 1;
        self.libs.sort_by(|a, b| a.1.name.to_lowercase().cmp(&b.1.name.to_lowercase()).then(a.0.cmp(&b.0)));
    }

    /// The libraries, as (id, library), in name order.
    pub fn all(&self) -> &[(String, Library)] {
        &self.libs
    }

    /// The library the panel shows: the one chosen last, else the first.
    pub fn current(&self) -> Option<&str> {
        self.current.as_deref().filter(|c| self.get(c).is_some()).or_else(|| self.libs.first().map(|(i, _)| i.as_str()))
    }

    pub fn get(&self, id: &str) -> Option<&Library> {
        self.libs.iter().find(|(i, _)| i == id).map(|(_, l)| l)
    }

    /// The name of item `at` and its native document, base64.
    fn stored(&self, at: &EditedItem) -> Option<(&str, &str)> {
        self.get(&at.library)?.stored(&at.item)
    }

    /// The item `library.editGraphic` or `library.editText` opened `st` from, which a save of `st`
    /// changes. `None` for any other document, once `st` has a file of its own, once the item is
    /// deleted, and once `st` reopened without the item ([`Self::lost`]).
    pub(crate) fn edited_in(&self, st: &DocState) -> Option<&EditedItem> {
        self.edits.get(&st.uid)?.as_ref().filter(|at| st.path.is_none() && self.stored(at).is_some())
    }

    /// Whether `library.editGraphic` or `library.editText` opened `st`, which has no file of its own,
    /// whether or not the item is still there.
    pub(crate) fn opened(&self, st: &DocState) -> bool {
        st.path.is_none() && self.edits.contains_key(&st.uid)
    }

    /// How many times `document.save` has changed an item, for [`Self::holds_art_of`].
    pub(crate) fn saves(&self) -> u64 {
        self.saves
    }

    /// Whether the item `st` was opened from is still there with the contents it had after `saves`
    /// saves ([`Self::saves`]): no document of that item, `st` or another one, has saved to it since.
    pub(crate) fn holds_art_of(&self, st: &DocState, saves: u64) -> bool {
        self.edited_in(st).is_some_and(|at| self.saved_at.get(at).is_none_or(|n| *n <= saves))
    }

    /// Whether `st`, which saved to its item when it closed after `saves` saves ([`Self::saves`]), has
    /// lost that item since: it was deleted, it was saved from another document, or one of the
    /// documents `open` has it open for editing.
    pub(crate) fn lost(&self, st: &DocState, saves: u64, open: &[DocState]) -> bool {
        !self.holds_art_of(st, saves) || open.iter().any(|d| self.edited_in(d) == self.edited_in(st))
    }

    /// Document `uid` saves to no item from now on.
    pub(crate) fn end_edit(&mut self, uid: u64) {
        if let Some(link) = self.edits.get_mut(&uid) {
            *link = None;
        }
    }

    /// Item `from` of library `library`, keyed by its name, is called `name` now: the document open
    /// to edit it saves to it under that name.
    fn follow_rename(&mut self, library: &str, from: &ItemRef, name: &str) {
        let old = EditedItem { library: library.to_string(), item: from.clone() };
        let new = EditedItem { library: library.to_string(), item: ItemRef { kind: from.kind, item: name.to_string() } };
        self.follow_item(&old, new);
    }

    /// Graphic or text item `was` is `now` from here on: a save of a document opened from it changes
    /// it there. The saves of an earlier item of that key don't count.
    fn follow_item(&mut self, was: &EditedItem, now: EditedItem) {
        for link in self.edits.values_mut().flatten().filter(|at| *at == was) {
            link.clone_from(&now);
        }
        self.saved_at.remove(&now);
        if let Some(saves) = self.saved_at.remove(was) {
            self.saved_at.insert(now, saves);
        }
    }

    /// Library `key` by id, else by name (ignoring case).
    fn find(&self, key: &str) -> Option<String> {
        self.libs.iter().find(|(i, _)| i == key).or_else(|| self.libs.iter().find(|(_, l)| l.name.eq_ignore_ascii_case(key))).map(|(i, _)| i.clone())
    }

    /// A new empty library called `name` → its id.
    fn create(&mut self, name: &str) -> Result<String> {
        self.insert(Library { name: name.to_string(), ..Default::default() })
    }

    /// A new library called `name` holding what `put` puts in it → its id and what `put` gives.
    /// When `put` fails or the library can't be saved, there is no new library.
    fn insert_with<T>(&mut self, name: &str, put: impl FnOnce(&mut Library) -> Result<T>) -> Result<(String, T)> {
        let mut lib = Library { name: name.to_string(), ..Default::default() };
        let r = put(&mut lib)?;
        Ok((self.insert(lib)?, r))
    }

    /// `lib` as a new library, its file named after it, made the current one → its id.
    fn insert(&mut self, mut lib: Library) -> Result<String> {
        clip(&mut lib.name);
        let base = file_stem_for(&lib.name);
        let taken = |id: &str| self.libs.iter().any(|(i, _)| i.eq_ignore_ascii_case(id)) || self.file_exists(id);
        let id = std::iter::once(base.clone()).chain((2..).map(|n| format!("{base} {n}"))).find(|id| !taken(id)).unwrap_or_default();
        self.libs.push((id.clone(), lib));
        self.own_links(&id);
        // A file that another window makes there meanwhile is not replaced.
        self.known.remove(&id);
        if let Err(e) = self.save(&id) {
            self.libs.retain(|(i, _)| i != &id);
            return Err(e.error);
        }
        self.changed();
        self.current = Some(id.clone());
        Ok(id)
    }

    /// Whether a file or a link, also one that leads nowhere, has the name of library `id`.
    #[cfg(not(target_arch = "wasm32"))]
    fn file_exists(&self, id: &str) -> bool {
        self.path(id).is_some_and(|p| std::fs::symlink_metadata(p).is_ok())
    }

    #[cfg(target_arch = "wasm32")]
    fn file_exists(&self, _: &str) -> bool {
        false
    }

    fn path(&self, id: &str) -> Option<String> {
        let dir = self.dir.as_deref()?;
        Some(std::path::Path::new(dir).join(format!("{id}.{LIBRARY_EXT}")).to_string_lossy().into_owned())
    }

    /// Write library `id` to its file. Without a folder nothing is written, but a library too large
    /// for a file ([`file_text`]) is an error too: it could not be exported. The folder is the app's
    /// own and ids are safe file names: automation roots don't apply ([`crate::file_access`]). A file
    /// that is written whole is saved, also when flushing its folder fails afterwards: that error
    /// is logged and comes back as [`Unflushed`]. An error means that no file holds the library as it
    /// is now. A file other than the one that was taken over or written here last is an error too
    /// ([`outside::still_known`]).
    fn save(&mut self, id: &str) -> std::result::Result<Unflushed, WriteFailed> {
        let Some(lib) = self.get(id) else { return Ok(None) };
        let Some(path) = self.path(id) else {
            let length = checked_file_len(lib).map_err(EngineError::Other)?;
            if length > max_file() {
                build_file_text(lib).map_err(EngineError::Other)?;
            }
            return Ok(None);
        };
        let text = file_text(lib).map_err(EngineError::Other)?;
        let known = self.known.get(id).copied();
        // Other windows wait until this one knows what its write left.
        let turn = std::cell::OnceCell::new();
        let still = |path: &str| outside::still_known(path, known, &turn);
        let written = crate::file_access::unconfined(|| {
            if let Some(dir) = self.dir.as_deref() {
                super::fileio::create_dir(dir)?;
            }
            super::fileio::write_file_leaving(&path, text.as_bytes(), Some(&still))
        });
        let now: Option<outside::FileHash> = match written.as_ref().map_or_else(|e| e.left, |()| Left::Written) {
            Left::Written => Some(Sha256::digest(&text).into()),
            Left::Damaged => outside::damaged_hash(&path),
            Left::Unchanged => None,
        };
        self.known.extend(now.map(|now| (id.to_string(), now)));
        match written {
            Ok(()) => Ok(None),
            Err(e) if e.left == Left::Written => {
                log::warn!("{}", e.error);
                Ok(Some(e.error))
            }
            Err(e) => Err(e),
        }
    }

    /// An error unless the folder of the file of library `id`, which was just saved, is known to be
    /// flushed. [`Libraries::save`] doesn't wait for a folder that is slow to answer.
    fn flushed(&self, id: &str) -> Result<()> {
        self.path(id).map_or(Ok(()), |path| super::fileio::folder_flushed(&path))
    }

    /// Change library `id` with `f` and save it; when `f` fails, or the save does, the change is
    /// undone. What its file has is taken over before ([`Libraries::take_changes`]), or the save is an error.
    fn change<T>(&mut self, id: &str, f: impl FnOnce(&mut Library) -> Result<T>) -> Result<T> {
        self.change_noting(id, f).map(|(r, _)| r).map_err(|e| e.error)
    }

    /// [`Libraries::change`], with how the save went: [`Unflushed`], or what a failed one left of
    /// the file.
    fn change_noting<T>(&mut self, id: &str, f: impl FnOnce(&mut Library) -> Result<T>) -> std::result::Result<(T, Unflushed), WriteFailed> {
        let i = self.libs.iter().position(|(i, _)| i == id).ok_or_else(|| EngineError::Other(format!("no library `{id}`")))?;
        let before = self.libs.get(i).map(|(_, l)| l.clone()).unwrap_or_default();
        let r = match self.libs.get_mut(i) {
            Some((_, lib)) => f(lib),
            None => return Err(EngineError::Other(format!("no library `{id}`")).into()),
        };
        self.own_links(id);
        let r = r.map_err(WriteFailed::from).and_then(|r| self.save(id).map(|unflushed| (r, unflushed)));
        if let Err(e) = r {
            if let Some((_, lib)) = self.libs.get_mut(i) {
                *lib = before;
            }
            return Err(e);
        }
        self.changed();
        r
    }

    /// Delete library `id` and its file, with the links to that file in the library folder: they
    /// would bring the library back, or lead nowhere. When the write guard refuses the file or one of the
    /// links, all of them stay. The links go first: after an error the library is still there, to be
    /// deleted again. The link that a file of another library here has become stays → the warnings of
    /// [`Libraries::discard_linked`].
    fn delete(&mut self, id: &str) -> Result<Vec<String>> {
        if let Some(path) = self.path(id) {
            let mut files = links_to(&path);
            files.retain(|link| self.get(&stem_of(link)).is_none());
            files.push(path);
            crate::file_access::unconfined(|| files.iter().try_for_each(|file| crate::file_access::check_write_unrecorded(file)))
                .map_err(EngineError::Other)?;
            for file in &files {
                remove_file(file)?;
            }
        }
        let linked = self.get(id).map(|lib| lib.linked_files(None)).unwrap_or_default();
        self.libs.retain(|(i, _)| i != id);
        self.known.remove(id);
        let warnings = self.discard_linked(linked);
        self.changed();
        if self.current.as_deref() == Some(id) {
            self.current = None;
        }
        Ok(warnings)
    }
}

impl Library {
    /// Every item as (kind, key: its name, a graphic's id, name shown): colors, color themes,
    /// gradients and patterns, then character and paragraph styles, then text items, then graphics.
    pub fn items(&self) -> impl Iterator<Item = (ItemKind, &str, &str)> {
        fn styles(kind: ItemKind, list: &[LibraryStyle]) -> impl Iterator<Item = (ItemKind, &str, &str)> {
            list.iter().map(move |t| (kind, t.def.name.as_str(), t.def.name.as_str()))
        }
        self.colors
            .iter()
            .map(|c| (ItemKind::Color, c.name.as_str(), c.name.as_str()))
            .chain(self.color_themes.iter().map(|t| (ItemKind::ColorTheme, t.name.as_str(), t.name.as_str())))
            .chain(self.gradients.iter().map(|g| (ItemKind::Gradient, g.name.as_str(), g.name.as_str())))
            .chain(self.patterns.iter().map(|p| (ItemKind::Pattern, p.name.as_str(), p.name.as_str())))
            .chain(styles(ItemKind::CharStyle, &self.char_styles))
            .chain(styles(ItemKind::ParaStyle, &self.para_styles))
            .chain(self.texts.iter().map(|t| (ItemKind::Text, t.name.as_str(), t.name.as_str())))
            .chain(self.graphics.iter().map(|g| (ItemKind::Graphic, g.id.as_str(), g.name.as_str())))
    }

    /// The group of each grouped item: (kind, key) → its index in [`Library::groups`].
    pub fn group_index(&self) -> HashMap<(ItemKind, &str), usize> {
        self.groups.iter().enumerate().flat_map(|(i, g)| g.items.iter().map(move |r| ((r.kind, r.item.as_str()), i))).collect()
    }

    /// Group `name` (else the one of that name ignoring case): its index.
    fn group_position(&self, name: &str) -> Option<usize> {
        let lower = name.to_lowercase();
        self.groups.iter().position(|g| g.name == name).or_else(|| self.groups.iter().position(|g| g.name.to_lowercase() == lower))
    }

    /// Item `item` of `kind` (a graphic by id, else by name) as a group names it.
    fn item_ref(&self, kind: ItemKind, item: &str) -> Option<ItemRef> {
        let found = self.items().find(|(k, key, _)| *k == kind && *key == item);
        let found = found.or_else(|| self.items().find(|(k, _, name)| *k == kind && kind == ItemKind::Graphic && *name == item));
        found.map(|(kind, key, _)| ItemRef { kind, item: key.to_string() })
    }

    /// The items `wanted` names, as [`Library::item_ref`] reads each in the first of `states`, states of one
    /// library, that has it, without repeats. One that none of them has is an error of `cmd`.
    fn item_refs(states: &[&Library], wanted: &[(ItemKind, &str)], cmd: &str) -> Result<Vec<ItemRef>> {
        let mut named = vec![];
        for lib in states {
            let mut keys = HashSet::new();
            let mut graphics: HashMap<&str, &str> = HashMap::new();
            for (kind, key, name) in lib.items() {
                keys.insert((kind, key));
                if kind == ItemKind::Graphic {
                    graphics.entry(name).or_insert(key);
                }
            }
            named.push((keys, graphics));
        }
        let mut seen = HashSet::new();
        let mut refs = vec![];
        for &(kind, item) in wanted {
            let key = named.iter().find_map(|(keys, graphics)| match graphics.get(item) {
                _ if keys.contains(&(kind, item)) => Some(item),
                Some(&id) if kind == ItemKind::Graphic => Some(id),
                _ => None,
            });
            let key = key.ok_or_else(|| bad(cmd, format!("the library has no item `{item}`")))?;
            if seen.insert((kind, key)) {
                refs.push(ItemRef { kind, item: key.to_string() });
            }
        }
        Ok(refs)
    }

    /// Copies of the items `refs`, in the order the library lists them, as a library of their own
    /// without a name or groups.
    fn picked(&self, refs: &[ItemRef]) -> Library {
        let refs: HashSet<(ItemKind, &str)> = refs.iter().map(|r| (r.kind, r.item.as_str())).collect();
        let has = |kind: ItemKind, key: &str| refs.contains(&(kind, key));
        // Every list by name: a kind left out would be lost in a move.
        Library {
            name: String::new(),
            groups: vec![],
            links_owner: None,
            links_moved: BTreeMap::new(),
            colors: self.colors.iter().filter(|c| has(ItemKind::Color, &c.name)).cloned().collect(),
            color_themes: self.color_themes.iter().filter(|t| has(ItemKind::ColorTheme, &t.name)).cloned().collect(),
            gradients: self.gradients.iter().filter(|g| has(ItemKind::Gradient, &g.name)).cloned().collect(),
            patterns: self.patterns.iter().filter(|p| has(ItemKind::Pattern, &p.name)).cloned().collect(),
            char_styles: self.char_styles.iter().filter(|t| has(ItemKind::CharStyle, &t.def.name)).cloned().collect(),
            para_styles: self.para_styles.iter().filter(|t| has(ItemKind::ParaStyle, &t.def.name)).cloned().collect(),
            texts: self.texts.iter().filter(|t| has(ItemKind::Text, &t.name)).cloned().collect(),
            graphics: self.graphics.iter().filter(|g| has(ItemKind::Graphic, &g.id)).cloned().collect(),
        }
    }

    /// Take the items `refs` out of the library and of its groups.
    fn remove_items(&mut self, refs: &[ItemRef]) {
        let refs: HashSet<(ItemKind, &str)> = refs.iter().map(|r| (r.kind, r.item.as_str())).collect();
        let keep = |kind: ItemKind, key: &str| !refs.contains(&(kind, key));
        self.colors.retain(|c| keep(ItemKind::Color, &c.name));
        self.color_themes.retain(|t| keep(ItemKind::ColorTheme, &t.name));
        self.gradients.retain(|g| keep(ItemKind::Gradient, &g.name));
        self.patterns.retain(|p| keep(ItemKind::Pattern, &p.name));
        self.char_styles.retain(|t| keep(ItemKind::CharStyle, &t.def.name));
        self.para_styles.retain(|t| keep(ItemKind::ParaStyle, &t.def.name));
        self.texts.retain(|t| keep(ItemKind::Text, &t.name));
        self.graphics.retain(|g| keep(ItemKind::Graphic, &g.id));
        for g in &mut self.groups {
            g.items.retain(|r| keep(r.kind, &r.item));
        }
    }

    /// Add the items of `from` after those of their kinds, ungrouped ([`merge`] says what a taken
    /// name does) → each as the library keeps it, by kind in the order of [`Library::items`]. A
    /// graphic keeps its id unless another has it. An error of `cmd` leaves some of them added.
    fn receive(&mut self, from: Library, cmd: &str) -> Result<Vec<Received>> {
        let mut got = vec![];
        let mut note = |kind: ItemKind, merged: Vec<Merged>| {
            got.extend(merged.into_iter().map(|m| Received { r: ItemRef { kind, item: m.name.clone() }, name: m.name, existing: m.existing }));
        };
        // A paragraph style's characters are painted by its `char_attrs`.
        let same_style = |a: &LibraryStyle, b: &LibraryStyle, para: bool| {
            let chars = if para { &a.def.char_attrs } else { &a.def.attrs };
            a.def.attrs == b.def.attrs && a.def.char_attrs == b.def.char_attrs && same_style_patterns(chars, &a.data, &b.data)
        };
        note(
            ItemKind::Color,
            merge(&mut self.colors, from.colors, |c| &mut c.name, |a, b| a.color == b.color && a.spot == b.spot && a.tint == b.tint, cmd)?,
        );
        // A theme's contents include the names of its colors: one that differs only in them is not dropped.
        note(ItemKind::ColorTheme, merge(&mut self.color_themes, from.color_themes, |t| &mut t.name, |a, b| a.colors == b.colors, cmd)?);
        note(ItemKind::Gradient, merge(&mut self.gradients, from.gradients, |g| &mut g.name, |a, b| a.gradient == b.gradient, cmd)?);
        note(ItemKind::Pattern, merge(&mut self.patterns, from.patterns, |p| &mut p.name, |a, b| a.data == b.data && a.pattern == b.pattern, cmd)?);
        note(ItemKind::CharStyle, merge(&mut self.char_styles, from.char_styles, |t| &mut t.def.name, |a, b| same_style(a, b, false), cmd)?);
        note(ItemKind::ParaStyle, merge(&mut self.para_styles, from.para_styles, |t| &mut t.def.name, |a, b| same_style(a, b, true), cmd)?);
        note(ItemKind::Text, merge(&mut self.texts, from.texts, |t| &mut t.name, |a, b| a.data == b.data, cmd)?);
        let mut ids: HashSet<String> = self.graphics.iter().map(|g| g.id.clone()).collect();
        let mut next = 1usize;
        for m in merge(&mut self.graphics, from.graphics, |g| &mut g.name, |a, b| a.data == b.data, cmd)? {
            let Some(g) = self.graphics.get_mut(m.at) else { continue };
            if !m.existing {
                while ids.contains(&g.id) {
                    g.id = if next == 1 { "graphic".to_string() } else { format!("graphic-{next}") };
                    next += 1;
                }
                ids.insert(g.id.clone());
            }
            got.push(Received { r: ItemRef { kind: ItemKind::Graphic, item: g.id.clone() }, name: m.name, existing: m.existing });
        }
        Ok(got)
    }

    /// The name of graphic or text item `r` and its native document, base64; `None` for an item of
    /// another kind.
    fn stored(&self, r: &ItemRef) -> Option<(&str, &str)> {
        match r.kind {
            ItemKind::Graphic => self.graphics.iter().find(|g| g.id == r.item).map(|g| (g.name.as_str(), g.data.as_str())),
            ItemKind::Text => self.texts.iter().find(|t| t.name == r.item).map(|t| (t.name.as_str(), t.data.as_str())),
            _ => None,
        }
    }

    /// Take `r` out of its group.
    fn ungroup(&mut self, r: &ItemRef) {
        for g in &mut self.groups {
            g.items.retain(|x| x != r);
        }
    }

    /// Name item `r` `name`, in its place in its kind's list; an item keyed by its name keeps its
    /// group under the new name (a graphic is keyed by its id, which stays).
    fn rename_item(&mut self, r: &ItemRef, name: &str) {
        fn set<'a>(mut names: impl Iterator<Item = &'a mut String>, from: &str, to: &str) {
            if let Some(n) = names.find(|n| n.as_str() == from) {
                *n = to.to_string();
            }
        }
        let from = r.item.as_str();
        match r.kind {
            ItemKind::Color => set(self.colors.iter_mut().map(|c| &mut c.name), from, name),
            ItemKind::ColorTheme => set(self.color_themes.iter_mut().map(|t| &mut t.name), from, name),
            ItemKind::Gradient => set(self.gradients.iter_mut().map(|g| &mut g.name), from, name),
            ItemKind::Pattern => set(self.patterns.iter_mut().map(|p| &mut p.name), from, name),
            ItemKind::CharStyle => set(self.char_styles.iter_mut().map(|t| &mut t.def.name), from, name),
            ItemKind::ParaStyle => set(self.para_styles.iter_mut().map(|t| &mut t.def.name), from, name),
            ItemKind::Text => set(self.texts.iter_mut().map(|t| &mut t.name), from, name),
            ItemKind::Graphic => {
                if let Some(g) = self.graphics.iter_mut().find(|g| g.id == from) {
                    g.name = name.to_string();
                }
                return;
            }
            ItemKind::Unknown => return,
        }
        for x in self.groups.iter_mut().flat_map(|g| g.items.iter_mut()) {
            if x == r {
                x.item = name.to_string();
            }
        }
    }

    /// Move item `r` next to `to`, an item of its kind: just before it, or just after it when
    /// `after`, in their kind's list (the order the panel shows them in).
    fn place_next_to(&mut self, r: &ItemRef, to: &ItemRef, after: bool) {
        fn shift<T>(list: &mut Vec<T>, key: impl Fn(&T) -> &str, from: &str, to: &str, after: bool) {
            let Some(i) = list.iter().position(|x| key(x) == from) else { return };
            let item = list.remove(i);
            let j = list.iter().position(|x| key(x) == to).map_or(list.len(), |j| j + usize::from(after));
            list.insert(j.min(list.len()), item);
        }
        let (from, to_key) = (r.item.as_str(), to.item.as_str());
        match r.kind {
            ItemKind::Color => shift(&mut self.colors, |c| c.name.as_str(), from, to_key, after),
            ItemKind::ColorTheme => shift(&mut self.color_themes, |t| t.name.as_str(), from, to_key, after),
            ItemKind::Gradient => shift(&mut self.gradients, |g| g.name.as_str(), from, to_key, after),
            ItemKind::Pattern => shift(&mut self.patterns, |p| p.name.as_str(), from, to_key, after),
            ItemKind::CharStyle => shift(&mut self.char_styles, |c| c.def.name.as_str(), from, to_key, after),
            ItemKind::ParaStyle => shift(&mut self.para_styles, |c| c.def.name.as_str(), from, to_key, after),
            ItemKind::Text => shift(&mut self.texts, |t| t.name.as_str(), from, to_key, after),
            ItemKind::Graphic => shift(&mut self.graphics, |g| g.id.as_str(), from, to_key, after),
            ItemKind::Unknown => {}
        }
    }

    /// Put item `r` in group `at` (an index; None: in none), out of the one it was in, and with
    /// `next_to` just before or after that item of its kind in its kind's list: in the group too,
    /// next to that item when it is there, else last. → the group's name.
    fn put(&mut self, r: ItemRef, at: Option<usize>, next_to: Option<&(ItemRef, bool)>) -> Option<String> {
        if let Some((other, after)) = next_to
            && *other != r
        {
            self.place_next_to(&r, other, *after);
        }
        self.ungroup(&r);
        at.and_then(|i| self.groups.get_mut(i)).map(|g| {
            let near = next_to.and_then(|(other, after)| g.items.iter().position(|x| x == other).map(|j| j + usize::from(*after)));
            g.items.insert(near.unwrap_or(g.items.len()).min(g.items.len()), r);
            g.name.clone()
        })
    }

    /// Make a library read from a file (hand-edited, imported) safe and consistent: at most
    /// [`MAX_ITEMS`] items of each kind and [`MAX_GROUPS`] groups, names clipped to [`MAX_NAME`]
    /// characters and unique within their kind (a repeated one gets a number), sizes finite, a
    /// thumbnail only when it is a small PNG, gradients of 2 to [`MAX_STOPS`] stops in range
    /// ([`clean_gradient`]; others are dropped), color themes of 1 to [`THEME_SIZE`] colors
    /// ([`clean_theme`]; others are dropped), and groups holding only items there are, each in
    /// one group at most and named as it is named now.
    fn sanitize(&mut self) {
        clip(&mut self.name);
        self.colors.truncate(MAX_ITEMS);
        self.colors.iter_mut().for_each(clean_color);
        self.color_themes.retain_mut(clean_theme);
        self.color_themes.truncate(MAX_ITEMS);
        self.gradients.retain_mut(|g| clean_gradient(&mut g.gradient));
        self.gradients.truncate(MAX_ITEMS);
        self.patterns.truncate(MAX_ITEMS);
        self.char_styles.truncate(MAX_ITEMS);
        self.para_styles.truncate(MAX_ITEMS);
        self.graphics.truncate(MAX_ITEMS);
        self.texts.truncate(MAX_ITEMS);
        self.groups.truncate(MAX_GROUPS);
        // The items as the file names them, for its groups to follow the ones named anew below.
        let keys: Vec<(ItemKind, String)> =
            if self.groups.is_empty() { vec![] } else { self.items().map(|(k, key, _)| (k, key.to_string())).collect() };
        uniquify(self.colors.iter_mut().map(|c| &mut c.name), "Color", " ", false, false);
        uniquify(self.color_themes.iter_mut().map(|t| &mut t.name), DEFAULT_THEME, " ", false, false);
        uniquify(self.gradients.iter_mut().map(|g| &mut g.name), "Gradient", " ", false, false);
        // A document's patterns and styles are looked up by the item's name, which older versions
        // did not cut when they numbered it.
        uniquify(self.patterns.iter_mut().map(|p| &mut p.name), "Pattern", " ", false, true);
        for p in &mut self.patterns {
            if !thumbnail_ok(&p.thumbnail) {
                p.thumbnail.clear();
            }
        }
        uniquify(self.texts.iter_mut().map(|t| &mut t.name), DEFAULT_TEXT, " ", false, false);
        for t in &mut self.texts {
            if !thumbnail_ok(&t.thumbnail) {
                t.thumbnail.clear();
            }
        }
        uniquify(self.char_styles.iter_mut().map(|t| &mut t.def.name), "Character Style", " ", false, true);
        uniquify(self.para_styles.iter_mut().map(|t| &mut t.def.name), "Paragraph Style", " ", false, true);
        uniquify(self.graphics.iter_mut().map(|g| &mut g.name), "Graphic", " ", false, false);
        uniquify(self.graphics.iter_mut().map(|g| &mut g.id), "graphic", "-", false, false);
        uniquify(self.groups.iter_mut().map(|g| &mut g.name), "Group", " ", true, false);
        for g in &mut self.graphics {
            for v in [&mut g.width, &mut g.height] {
                if !(v.is_finite() && *v >= 0.0) {
                    *v = 0.0;
                }
            }
            if !thumbnail_ok(&g.thumbnail) {
                g.thumbnail.clear();
            }
            g.linked_files.retain(|file| linked::is_linked_file(file));
        }
        let mut groups = std::mem::take(&mut self.groups);
        let present: HashSet<(ItemKind, &str)> = self.items().map(|(k, key, _)| (k, key)).collect();
        // Of the items with one name in the file, a group means the first.
        let mut now: HashMap<(ItemKind, &str), &str> = HashMap::new();
        for ((kind, old), (_, key, _)) in keys.iter().zip(self.items()) {
            now.entry((*kind, old.as_str())).or_insert(key);
        }
        let mut seen = HashSet::new();
        for g in &mut groups {
            for r in &mut g.items {
                let key = now.get(&(r.kind, r.item.as_str())).copied();
                if let Some(key) = key.filter(|key| *key != r.item) {
                    r.item = key.to_string();
                }
            }
            g.items.retain(|r| present.contains(&(r.kind, r.item.as_str())) && seen.insert(r.clone()));
        }
        self.groups = groups;
    }
}

/// An item as the library it was copied or moved to keeps it.
struct Received {
    r: ItemRef,
    name: String,
    /// The library had it already.
    existing: bool,
}

/// Where [`merge`] put an item, and its name there.
struct Merged {
    at: usize,
    name: String,
    /// The list had it already.
    existing: bool,
}

/// Add `items`, whose names differ, to the end of `list`, whose items `name` names. One whose name
/// is taken by an item `list` holds and it is the `same` as is that item, and is not added. One
/// whose name another item has gets the first number (`Blue 2`) that neither list uses, or is the
/// item `list` holds under a lower number when that one is the `same`. No two of `items` are one
/// item of `list`: one with the name goes before one that needs a number. A list past
/// [`MAX_ITEMS`] is an error of `cmd`.
fn merge<T>(
    list: &mut Vec<T>,
    mut items: Vec<T>,
    name: impl Fn(&mut T) -> &mut String,
    same: impl Fn(&T, &T) -> bool,
    cmd: &str,
) -> Result<Vec<Merged>> {
    let mut held: HashMap<String, usize> = list.iter_mut().enumerate().map(|(at, item)| (name(item).clone(), at)).collect();
    let mut coming: HashSet<String> = HashSet::with_capacity(items.len());
    // The places in `list` that are one of `items`: first those with its name.
    let mut used: HashSet<usize> = HashSet::new();
    for item in &mut items {
        let own = name(item).clone();
        if let Some(&at) = held.get(&own)
            && list.get(at).is_some_and(|other| same(other, item))
        {
            used.insert(at);
        }
        coming.insert(own);
    }
    let mut merged = Vec::with_capacity(items.len());
    for mut item in items {
        let base = name(&mut item).clone();
        let mut n = 1usize;
        let (free, existing) = loop {
            let candidate = nth_name(&base, n);
            match held.get(&candidate) {
                Some(&at) if (n == 1 || !used.contains(&at)) && list.get(at).is_some_and(|other| same(other, &item)) => break (candidate, Some(at)),
                None if n == 1 || !coming.contains(&candidate) => break (candidate, None),
                _ => n += 1,
            }
        };
        let at = existing.unwrap_or(list.len());
        used.insert(at);
        if existing.is_none() {
            if at >= MAX_ITEMS {
                return Err(bad(cmd, format!("the library holds {MAX_ITEMS} items of this kind already")));
            }
            name(&mut item).clone_from(&free);
            held.insert(free.clone(), at);
            list.push(item);
        }
        merged.push(Merged { at, name: free, existing: existing.is_some() });
    }
    Ok(merged)
}

/// `base`, or from `n` 2 on `base` and that number, cut to fit [`MAX_NAME`] characters.
fn nth_name(base: &str, n: usize) -> String {
    if n < 2 { base.to_string() } else { with_suffix(base, &format!(" {n}")) }
}

/// Make `c` a library color: a spot ink's blank name none, and a tint in range for a spot color only.
/// An ink's name is not clipped: it is the name of the document's swatch, which may be longer.
fn clean_color(c: &mut LibraryColor) {
    c.spot = c.spot.take().filter(|ink| !ink.trim().is_empty());
    c.tint = if c.spot.is_some() && c.tint.is_finite() { c.tint.clamp(0.0, 1.0) } else { 1.0 };
}

/// Make the colors of `t` library colors ([`clean_color`]), each with its swatch's whole name. False
/// when it has none or more than [`THEME_SIZE`], or one with an infinite component.
fn clean_theme(t: &mut LibraryTheme) -> bool {
    if !(1..=THEME_SIZE).contains(&t.colors.len()) || !t.colors.iter().all(|c| super::color_is_finite(&c.color)) {
        return false;
    }
    for c in &mut t.colors {
        clean_color(c);
        // Registration is the same color in every document.
        if c.spot.as_deref() == Some(REGISTRATION)
            && let Some(color) = registration().paint.color()
        {
            c.color = color;
        }
    }
    true
}

/// Whether themes `a` and `b` hold the same colors, inks and tints in the same order, whatever names
/// they have.
fn same_colors(a: &LibraryTheme, b: &LibraryTheme) -> bool {
    a.colors.iter().map(|c| (c.color, &c.spot, c.tint)).eq(b.colors.iter().map(|c| (c.color, &c.spot, c.tint)))
}

/// Make `g` a library gradient: no placement, freeform points, swatch links or process plates (a
/// linked stop keeps the color it shows), the angle its placement showed (a finite one), and stops in order with
/// offsets, opacities and midpoints in range. False when it has fewer than 2 or more than
/// [`MAX_STOPS`] stops.
fn clean_gradient(g: &mut GradientPaint) -> bool {
    if !(2..=MAX_STOPS).contains(&g.gradient.stops.len()) {
        return false;
    }
    g.angle = g.geom.map_or(g.angle, |geom| geom.angle_deg());
    g.geom = None;
    g.shape = None;
    g.freeform = None;
    g.swatch = None;
    if !g.angle.is_finite() {
        g.angle = 0.0;
    }
    let within = |v: f32, lo: f32, hi: f32, or: f32| if v.is_finite() { v.clamp(lo, hi) } else { or };
    for st in &mut g.gradient.stops {
        st.offset = within(st.offset, 0.0, 1.0, 0.0);
        st.opacity = within(st.opacity, 0.0, 1.0, 1.0);
        st.midpoint = within(st.midpoint, 0.13, 0.87, 0.5);
        let color = st.color;
        st.set_color(color, None);
    }
    g.gradient.stops.sort_by(|a, b| a.offset.total_cmp(&b.offset));
    true
}

#[cfg(test)]
thread_local! {
    /// The bytes [`fits`] takes in a test without a look at the free memory, in place of [`MAX_FILE`].
    pub(crate) static MAX_FILE_IN_TEST: std::cell::Cell<u64> = const { std::cell::Cell::new(MAX_FILE) };
    /// How many of the next library reads on this thread fail, as a read that fails for a moment does ([`library_bytes`]).
    pub(crate) static FAILING_READS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// How many of the next [`parses`] checks on this thread pass before they refuse, when set: free memory that
    /// goes away between two checks of one classification.
    pub(crate) static PARSES_PASSES: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
    /// How many times a library's text was built.
    pub(crate) static FILE_TEXT_BUILDS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// What another window does before the next turn on this thread: that of a save, which then looks at the file it
    /// replaces ([`outside::still_known`]), or that of the linked files after it ([`Libraries::write_links_of`]).
    pub(crate) static BEFORE_FILE_CHECK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

/// The bytes one chunk of a library's file may have: [`MAX_FILE`], or fewer in a test.
fn max_file() -> u64 {
    #[cfg(test)]
    return MAX_FILE_IN_TEST.get();
    #[cfg(not(test))]
    MAX_FILE
}

/// Can a library's file of `len` bytes be read? One of more than [`max_file`] bytes needs free memory for
/// its text and for the library read from it, and is not read in the web app.
fn fits(len: u64) -> bool {
    len <= max_file() || (!cfg!(target_family = "wasm") && need_memory(len.saturating_mul(2)).is_ok())
}

/// Can the library's file `text`, now in memory, be parsed? One that [`fits`] only with a look at the
/// free memory also needs room for its values: a long list of small ones takes many times its text.
fn parses(text: &[u8]) -> bool {
    #[cfg(test)]
    if let Some(left) = PARSES_PASSES.get() {
        PARSES_PASSES.set(Some(left.saturating_sub(1)));
        return left > 0;
    }
    text.len() as u64 <= max_file() || (!cfg!(target_family = "wasm") && need_memory(values_memory(text)).is_ok())
}

/// Explains why a library file exceeds the read allowance.
fn library_read_refusal() -> String {
    if cfg!(target_family = "wasm") { format!("the file is larger than {} MB", MAX_FILE >> 20) } else { SourceError::Memory.to_string() }
}

/// The most memory the values of the JSON `text` take, in bytes: its strings, and what each object, list
/// and further item or member takes beside them.
fn values_memory(text: &[u8]) -> u64 {
    const OBJECT: u64 = 4 << 10;
    const VALUE: u64 = 128;
    let (mut in_string, mut escaped) = (false, false);
    let mut memory = text.len() as u64;
    for b in text {
        if in_string {
            in_string = escaped || *b != b'"';
            escaped = !escaped && *b == b'\\';
        } else {
            in_string = *b == b'"';
            let more = match b {
                b'{' => OBJECT,
                b'[' | b',' => VALUE,
                _ => 0,
            };
            memory = memory.saturating_add(more);
        }
    }
    memory
}

fn too_large() -> String {
    if cfg!(target_family = "wasm") {
        format!("the library's file would be larger than {} MB", MAX_FILE >> 20)
    } else {
        format!("the library's file could not be read again: {}", SourceError::Memory)
    }
}

/// The text of `lib`'s file. An error when the file could not be read again ([`fits`], [`parses`]).
fn file_text(lib: &Library) -> std::result::Result<String, String> {
    checked_file_len(lib)?;
    build_file_text(lib)
}

/// Measures the serialized file and checks that memory has room for it.
fn checked_file_len(lib: &Library) -> std::result::Result<u64, String> {
    let mut length = Length(0);
    serde_json::to_writer(&mut length, lib).map_err(|e| e.to_string())?;
    if fits(length.0) { Ok(length.0) } else { Err(too_large()) }
}

/// Builds the library text after its length was checked, then checks that its values can be read.
fn build_file_text(lib: &Library) -> std::result::Result<String, String> {
    #[cfg(test)]
    FILE_TEXT_BUILDS.set(FILE_TEXT_BUILDS.get() + 1);
    let text = serde_json::to_string(lib).map_err(|e| e.to_string())?;
    if parses(text.as_bytes()) { Ok(text) } else { Err(too_large()) }
}

/// Counts the bytes written to it and keeps none: measures a library's file without its text.
struct Length(u64);

impl std::io::Write for Length {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self.0.saturating_add(bytes.len() as u64);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// `name` cut to [`MAX_NAME`] characters.
fn clip(name: &mut String) {
    if let Some((at, _)) = name.char_indices().nth(MAX_NAME) {
        name.truncate(at);
    }
}

/// `base` then `suffix`, with `base` cut so that the name has at most [`MAX_NAME`] characters.
fn with_suffix(base: &str, suffix: &str) -> String {
    base.chars().take(MAX_NAME.saturating_sub(suffix.chars().count())).chain(suffix.chars()).collect()
}

/// Clip each of `names` ([`clip`]) and make it unique among them (ignoring case when `fold`): an
/// empty one becomes `fallback`, a repeated one gets a number after `sep` (`Blue 2`). The number is
/// within the [`MAX_NAME`] characters, so that the names stay as they are when the file is read
/// again in another order; with `whole` it follows the uncut name.
fn uniquify<'a>(names: impl Iterator<Item = &'a mut String>, fallback: &str, sep: &str, fold: bool, whole: bool) {
    let key = |n: &str| if fold { n.to_lowercase() } else { n.to_string() };
    let numbered = |base: &str, n: usize| {
        let suffix = format!("{sep}{n}");
        if whole { format!("{base}{suffix}") } else { with_suffix(base, &suffix) }
    };
    // What the numbered names of a base begin with: bases that a number cuts to one name count on
    // together. A separator and a number have at most 8 characters.
    let stem = |base: &str| if whole { base.to_string() } else { base.chars().take(MAX_NAME - 8).collect() };
    let mut seen = HashSet::new();
    // Per repeated name, the number to try next: a run of one name counts on instead of from 2.
    let mut next: HashMap<String, usize> = HashMap::new();
    for name in names {
        clip(name);
        if name.trim().is_empty() {
            *name = fallback.to_string();
        }
        if seen.contains(&key(name)) {
            let base = name.clone();
            let n = next.entry(key(&stem(&base))).or_insert(2);
            while seen.contains(&key(&numbered(&base, *n))) {
                *n += 1;
            }
            *name = numbered(&base, *n);
            *n += 1;
        }
        seen.insert(key(name));
    }
}

/// Whether `b64` is empty or a PNG of at most [`MAX_THUMBNAIL_SIDE`] pixels a side, judged by its
/// header: the panel decodes it.
fn thumbnail_ok(b64: &str) -> bool {
    if b64.is_empty() {
        return true;
    }
    // 32 base64 characters: 24 bytes, the signature then the IHDR chunk's length, type, width and
    // height.
    let Some(head) = b64.get(..32).filter(|_| b64.len() <= MAX_THUMBNAIL).and_then(vectorcraft_format::base64_decode) else { return false };
    let side = |at: usize| {
        head.get(at..at + 4).and_then(|b| <[u8; 4]>::try_from(b).ok()).map(u32::from_be_bytes).is_some_and(|v| (1..=MAX_THUMBNAIL_SIDE).contains(&v))
    };
    head.starts_with(b"\x89PNG\r\n\x1a\n") && head.get(12..16) == Some(b"IHDR".as_slice()) && side(16) && side(20)
}

/// The library in file `path`; `None` when it can't be read.
fn read_library(path: &str) -> Option<Library> {
    parse_library(path, &library_bytes(path)?)
}

/// The bytes of library file `path`; `None` when it can't be read. The file is the app's own: automation roots
/// don't apply to it ([`crate::file_access`]).
fn library_bytes(path: &str) -> Option<Vec<u8>> {
    #[cfg(test)]
    if FAILING_READS.with(|left| {
        let failing = left.get() > 0;
        left.set(left.get().saturating_sub(1));
        failing
    }) {
        return None;
    }
    crate::file_access::unconfined(|| {
        let (len, _) = super::fileio::file_stamp(path)?;
        if !fits(len) {
            log::warn!("Skipping library `{path}`: {}", library_read_refusal());
            return None;
        }
        super::fileio::read_file(path).ok()
    })
}

/// What parsing a library file's bytes found, with the memory allowance checked once: a file refused for want of
/// memory may still hold a valid library, so it is never taken for one that holds none.
pub(super) enum ParsedLibrary {
    Library(Box<Library>),
    Invalid,
    MemoryRefused,
}

/// [`parse_library`], keeping why there is no library: [`ParsedLibrary::MemoryRefused`] when the one allowance
/// check refuses, [`ParsedLibrary::Invalid`] when the bytes hold no library.
pub(super) fn parse_library_typed(path: &str, bytes: &[u8]) -> ParsedLibrary {
    if !parses(bytes) {
        log::warn!("Skipping library `{path}`: {}", library_read_refusal());
        return ParsedLibrary::MemoryRefused;
    }
    match serde_json::from_slice::<Library>(bytes) {
        Ok(mut lib) => {
            lib.sanitize();
            ParsedLibrary::Library(Box::new(lib))
        }
        Err(_) => ParsedLibrary::Invalid,
    }
}

/// The library in `bytes`, those of file `path`, made safe ([`Library::sanitize`]); `None` when they hold none.
fn parse_library(path: &str, bytes: &[u8]) -> Option<Library> {
    match parse_library_typed(path, bytes) {
        ParsedLibrary::Library(lib) => Some(*lib),
        ParsedLibrary::Invalid | ParsedLibrary::MemoryRefused => None,
    }
}

/// The library files in folder `dir`, without folders and devices that have a library's extension. Of a
/// file and the symbolic links to it only one is listed, the file itself when it is there: two libraries
/// kept in one file would undo each other's changes. With an error some may be missing, as in
/// [`library_entries`].
#[cfg(not(target_arch = "wasm32"))]
fn library_paths(dir: &str) -> (Vec<String>, std::io::Result<()>) {
    let (mut v, listed) = library_entries(std::path::Path::new(dir));
    let mut files = HashSet::new();
    v.retain(|(_, path)| {
        std::fs::canonicalize(path).map_or(true, |file| {
            // One whose kind can't be read is listed: it may be a library.
            crate::file_access::unconfined(|| std::fs::metadata(&file)).map_or(true, |m| m.is_file()) && files.insert(file)
        })
    });
    (v.into_iter().map(|(_, path)| path).collect(), listed)
}

#[cfg(target_arch = "wasm32")]
fn library_paths(_: &str) -> (Vec<String>, std::io::Result<()>) {
    (vec![], Ok(()))
}

/// The entries of folder `dir` with a library's extension, as (whether it is a symbolic link, path):
/// the files, then the links, each in name order. The error is that of a folder that could not be listed, in
/// whole or in part; one that is not there has no entries.
#[cfg(not(target_arch = "wasm32"))]
fn library_entries(dir: &std::path::Path) -> (Vec<(bool, String)>, std::io::Result<()>) {
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (vec![], Ok(())),
        Err(e) => return (vec![], Err(e)),
    };
    let mut listed = Ok(());
    let mut v: Vec<(bool, String)> = rd
        .filter_map(|e| e.map_err(|e| listed = Err(e)).ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.to_string_lossy().eq_ignore_ascii_case(LIBRARY_EXT)))
        .map(|p| (p.is_symlink(), p.to_string_lossy().into_owned()))
        .collect();
    v.sort();
    (v, listed)
}

/// The other symbolic links in the folder of library file `path` that lead to the file it leads to.
#[cfg(not(target_arch = "wasm32"))]
fn links_to(path: &str) -> Vec<String> {
    let (Some(dir), Ok(file)) = (std::path::Path::new(path).parent(), std::fs::canonicalize(path)) else { return vec![] };
    let (mut v, _) = library_entries(dir);
    v.retain(|(link, other)| *link && other != path && std::fs::canonicalize(other).is_ok_and(|f| f == file));
    v.into_iter().map(|(_, other)| other).collect()
}

#[cfg(target_arch = "wasm32")]
fn links_to(_: &str) -> Vec<String> {
    vec![]
}

/// Remove the file at `path` in the library folder, if there is one. The folder is the app's own: no
/// root applies, but the script gate and the write guard do.
#[cfg(not(target_arch = "wasm32"))]
fn remove_file(path: &str) -> Result<()> {
    crate::file_access::unconfined(|| crate::file_access::check_write_unrecorded(path)).map_err(EngineError::Other)?;
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(EngineError::Other(format!("{path}: {e}"))),
    }
}

#[cfg(target_arch = "wasm32")]
fn remove_file(_: &str) -> Result<()> {
    Ok(())
}

/// Library `name` as a file name without its extension: letters, digits, spaces, `-` and `_`
/// kept, other characters as `-`, and a `-` after a Windows device name such as `CON` or `COM1`
/// (`fileio::safe_file_name`); "Library" when nothing is left.
pub fn file_stem_for(name: &str) -> String {
    let safe: String = name.chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' { c } else { '-' }).collect();
    let safe = safe.trim();
    if safe.is_empty() { "Library".to_string() } else { super::fileio::safe_file_name(safe) }
}

fn stem_of(path: &str) -> String {
    std::path::Path::new(path).file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned())
}

/// The kinds of library item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Graphic,
    FillColor,
    StrokeColor,
    FillGradient,
    StrokeGradient,
    FillPattern,
    StrokePattern,
    CharStyle,
    ParaStyle,
    ColorTheme,
    Text,
}

impl Kind {
    fn of(p: &Value, cmd: &str) -> Result<Self> {
        Ok(match str_param(p, "kind") {
            Some("graphic") => Kind::Graphic,
            Some("fillColor") => Kind::FillColor,
            Some("strokeColor") => Kind::StrokeColor,
            Some("color") => Kind::FillColor,
            Some("fillGradient" | "gradient") => Kind::FillGradient,
            Some("strokeGradient") => Kind::StrokeGradient,
            Some("fillPattern" | "pattern") => Kind::FillPattern,
            Some("strokePattern") => Kind::StrokePattern,
            Some("charStyle") => Kind::CharStyle,
            Some("paraStyle") => Kind::ParaStyle,
            Some("colorTheme") => Kind::ColorTheme,
            Some("text") => Kind::Text,
            _ => {
                return Err(bad(
                    cmd,
                    "kind must be graphic, text, fillColor, strokeColor, fillGradient, strokeGradient, fillPattern, strokePattern, charStyle, paraStyle or colorTheme",
                ));
            }
        })
    }

    /// The kind as a group names it (fill and stroke colors, gradients and patterns are one list
    /// each).
    fn item_kind(self) -> ItemKind {
        match self {
            Kind::Graphic => ItemKind::Graphic,
            Kind::FillColor | Kind::StrokeColor => ItemKind::Color,
            Kind::ColorTheme => ItemKind::ColorTheme,
            Kind::FillGradient | Kind::StrokeGradient => ItemKind::Gradient,
            Kind::FillPattern | Kind::StrokePattern => ItemKind::Pattern,
            Kind::CharStyle => ItemKind::CharStyle,
            Kind::ParaStyle => ItemKind::ParaStyle,
            Kind::Text => ItemKind::Text,
        }
    }

    /// Whether the kind paints strokes by default.
    fn stroke(self) -> bool {
        matches!(self, Kind::StrokeColor | Kind::StrokeGradient | Kind::StrokePattern)
    }
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "library.list",
            "Libraries",
            [],
            None,
            "{} → {libraries: [{id, name, graphics, colors, colorThemes, gradients, patterns, charStyles, paraStyles, texts, groups} (counts)], current: the current library's id or null, folder: the library folder, or null when libraries last for the session only (the web, headless)}",
            always,
            list
        ),
        cmd!(
            query "library.get",
            "Library",
            [],
            None,
            "{library?: id or name (default: the current library)} → {id, name, graphics: [{id, name, width, height, thumbnail: PNG base64}], colors: [{name, hex, color, spot: ink name or null, tint: 0..1}], colorThemes: [{name, colors: [as `colors`]}], gradients: [{name, gradient: {gradient: {kind, stops}, angle}}], patterns: [{name, pattern: its name in the item, thumbnail: PNG base64}], charStyles: [{name, attrs}], paraStyles: [{name, attrs, charAttrs: the character attributes the style gives}], texts: [{name, thumbnail: PNG base64}], groups: [{name, items: [{kind: color|colorTheme|gradient|pattern|charStyle|paraStyle|text|graphic, item: name (graphic: id)}]}] (an item is in one group at most; the others are ungrouped)}",
            always,
            get
        ),
        cmd!(
            "library.setCurrent",
            "Show Library",
            [],
            None,
            "{library: id or name} the library the Libraries panel shows, which library commands without a `library` act on → {id}",
            always,
            set_current
        ),
        cmd!(
            "library.create",
            "Create New Library",
            [],
            None,
            "{name?: string (default: \"My Library\"; trimmed; cut to 256 characters)} a new empty library (its file in the library folder), made the current one → {id, name}",
            always,
            create
        ),
        cmd!(
            "library.rename",
            "Rename Library",
            [],
            None,
            "{library?, name: string (trimmed; 1 to 256 characters)} rename a library (default: the current one); when another window or program has renamed it in its file, this is an error that reads the library again, and the next try renames it → {id, name}",
            always,
            rename
        ),
        cmd!(
            "library.delete",
            "Delete Library",
            [],
            None,
            "{library?} delete a library (default: the current one) and its file; when another window or program has changed the library in its file, this is an error that reads it again, and the next try deletes it; not undoable → null, or {warnings: [text]} when the files of graphics placed linked could not be deleted with it, whose links then still show the art",
            always,
            delete
        ),
        cmd!(
            "library.add",
            "Add to Library",
            [],
            None,
            "{library?: id or name (default: the current library, made when there is none), kind: graphic|text|fillColor|strokeColor|fillGradient|strokeGradient|fillPattern|strokePattern|charStyle|paraStyle|colorTheme, ids?: objects (default: the selection), name?: string (trimmed; an item's name is cut to 256 characters, and one that another item of its kind has gets a number: use the `name` in the reply), colorGroup?: name (colorTheme, required: the document's color group to add), color?: colour (a colour to add, instead of the selection's; #rrggbbaa and #rgba are refused), swatch?: a gradient or pattern swatch of the document (fillGradient…strokePattern: added instead of the selection's paint; with `color`, the swatch it is: the item takes its name, and a spot swatch is kept as a spot colour), sourceDocument?: uid of the open document that contains a named gradient or pattern swatch (default: the active document), sourceReverts?: that document's revert count when offered (refuses replaced contents), tint?: 0..100 (with `color` and a spot `swatch`: its %), group?: name, before?: item | after?: item (an item of the same kind)} add an item from the selection: graphic: a copy of the objects, stacked as in the document whatever the order of `ids` (an object inside a group that is listed too stays in the group), with every resource they use, an error when the copies of an opacity mask they share would hold more than 250,000 objects; text: one type object of `ids` or the selection (several frames: all of one threaded text, whose whole text it takes in its first frame's shape), or without `ids` the characters the Type tool has selected, as point type (at a caret, or with all its characters selected: the whole object, in its own shape), with its character and paragraph attributes and styles and the resources its characters use, named after its object, else after its first line that shows something (its first 32 characters), else \"Text\"; effects and an appearance of the object itself (its opacity, blend mode, opacity mask, isolated blending and knockout settings, added fills and strokes, a type path's paint), its perspective, flow around wrap objects, text wrap, slice options and attributes (URL, note, image map, SVG events and the like) are not kept, and `warning` names those it had: add it as a graphic to keep them (the flow needs the wrap objects it flows around too; a wrap object from another top-level layer can change it when it keeps its text wrap options as the graphic is placed, and so can a clipping path without the clip group or layer it clips); type without characters is refused; fillColor/strokeColor: the first selected object's solid fill/stroke colour (else the default fill/stroke), a colour linked to a spot swatch kept as a spot colour (the swatch's name, its colour and the tint), named after its swatch, else by its values (hex for RGB, else \"C=10 M=20 Y=30 K=0\", \"Gray K=40\" or \"L=52 a=70 b=-30\"); fillGradient/strokeGradient: the first selected object's fill/stroke gradient (else the default's), without its placement or swatch links, named after its swatch, else \"Gradient\"; fillPattern/strokePattern: the first selected object's fill/stroke pattern (else the default's) with the resources its art uses, named after it; charStyle/paraStyle: the selected text's character/paragraph attributes (the Type tool's range, else the first selected text object), with the patterns its characters are painted with and the resources their art uses; colorTheme: the colors of color group `colorGroup`, named after it, each with its swatch's name and its own color model, a spot swatch and a tint of one kept as a spot color, a tint of Registration with `spot` \"[Registration]\" (a group with no color or more than 5 is refused). A new item goes into `group` (default: none) and, with `before` or `after`, just before or after that item in the order its kind is shown in, as dropping it among the Libraries panel's items does; an item the library already has (same kind and contents) isn't added again, nor moved → {library, kind, name, id?: graphic id, existing: bool, group?: name or null (a new item's), warning?: text (what a text item does not keep of its object)}",
            has_doc,
            add
        ),
        cmd!(
            "library.use",
            "Use Library Item",
            [],
            None,
            "{library?, kind, item: name (graphic: id or name), center?: [x, y] (graphic, and text that isn't put inline; default: the first artboard's centre), place?: copy|linked (graphic; default: copy) | copy|withoutStyles|inline (text; default: copy), id?: type object, start?: byte, end?: byte, clear?: [id…] (text put inline; default: the type the Type tool edits, over its selection or at its caret, or with another `id` the end of its text; one of `start` and `end` alone is a caret; `clear` as in text.editRange), selectedText?: {id, start, end, clear?} (text put inline: the journal records the Type tool's selection here, for a replay), to?: fill|stroke (colors, gradients, patterns; default: the kind's), meshPoints?: [{id, index | points: [index…]}…] (a color for the fill, as paint.setFill; the journal records the picked ones), defaultsOnly?: bool (colors, gradients, patterns: paint only the defaults, as with paint.setFill's; the journal records it for an item used while the Live Paint Bucket is the active tool), recorded?: the item as it was when used (recorded in the journal so a replay matches)} graphic: place a copy centered on `center` by its pasted bounds, its resources pasted along (in a document in CMYK mode its RGB colors become CMYK, as edit.paste brings them), selected, one undo step; its area type keeps its lines: an object that would wrap type of another of the layers its art came from is placed without its text wrap options (objects in it keep theirs unless they would change its lines too), and `warning` tells when one keeps them because it wraps type of its own layer or holds area type; with `place: \"linked\"` the graphic is placed as a placed document linked to a file of its own, kept in the library folder, one undo step: a save of the graphic (library.editGraphic) writes the file again, and the link then updates as Preferences > File Handling > Update Links says; the link follows the graphic when it is renamed or moved to another library, and is missing once the graphic or its library is deleted; an error without a library folder (the web app, sessions without a window), when the library's file is gone and where the automation roots don't let the file be read; text: copy and withoutStyles center it on `center` by its pasted bounds; copy keeps its formatting and styles; withoutStyles places its text with the attributes of the document's [Normal Character Style] and [Normal Paragraph Style] and no styles; inline puts its text, with its formatting, into a type object in place of the range, the caret after it, one undo step (typing in progress is a step of its own); colors and gradients: paint the selection (and the defaults) as paint.setFill/paint.setStroke, a gradient fitting each object; a spot color links to the document's spot swatch of its ink's name, added when the document has none of that colour (a name taken by another colour gets a number), one undo step; patterns: add the pattern and its swatch to the document under the item's name (a name the document gives another pattern or swatch, or that a pattern or swatch the item's art uses has, gets a number; the same pattern is reused, whatever name the document gives it, or, when its art links to the document's own color of a name, under the item's name, the pattern's name in the item or a numbered copy of one; a global or spot color its art links to whose name the document gives another color comes in numbered, or as the document's numbered copy of the same color, and the pattern links to it) and paint the selection (and the defaults) with it, one undo step; charStyle/paraStyle: add the style to the document (a name taken by different attributes gets a number; a character style's color linked to a swatch that isn't a global or spot swatch of the document keeps the color it shows, unlinked; the patterns its characters are painted with come along, a pattern whose name the document gives another one under a number) and apply it to the selected text, one undo step; colorTheme: refused (library.addToSwatches adds one) → {kind, ids?, linked?: true (a graphic placed linked), style?, id?, caret?, warning?: as symbol.addFromLibrary (a graphic: its type can flow another way), warnings?: [as symbol.addFromLibrary's warning, for a graphic, as separate strings; as edit.paste's, for a graphic placed as a copy or text placed on the point that could not be centered]} (id and caret: the type object and the byte in it where the caret goes, after the text put inline; in threaded text that can be another frame, and between two frames it is the one the text was put into). A graphic with a Mockup whose settings can't be used is placed as a plain group with a `warning`.",
            has_doc,
            use_item
        ),
        cmd!(
            "library.editGraphic",
            "Edit Library Graphic",
            [],
            None,
            "{library?: id or name (default: the current library), item: the graphic's id or name} open the graphic's art as a document named after it, without a file, or bring the document it is open in already to the front. document.save without a path, format or options puts the document's art back into the library, in place of the graphic's art, size and thumbnail, with warnings for what the graphic does not keep (template layers, layers that do not print, Page Isolated Blending and Page Knockout Group); hidden art, guides made from paths, template layers in a symbol's art and instances of symbols that draw nothing are kept without adding to the size (a blend, envelope or repeat counts its symbols whole); copies placed before stay as they are. A library file in which another program changed, renamed or deleted the graphic is an error: the library then has what its file has, and the document stays open as one that was never saved. A change there to the graphic's group or place, or to anything else in the library, is not an error and stays; `warnings` say when another item that is open for editing was changed or deleted there. A library file that is there but can't be read is an error that leaves the file, the library and the document as they are. The document stops saving to the library once it is saved to a file of its own (file.saveAs, document.save with a path), the graphic is moved to another library, or the graphic or its library is deleted; a move or deletion leaves the document not saved; a copy Data Recovery brings back is an ordinary document → {library, item: the graphic's id, index, title, warnings, missingLinks?, modifiedLinks?: as document.open gives them, unless the document was open already}",
            always,
            edit_graphic
        ),
        cmd!(
            "library.editText",
            "Edit Library Text",
            [],
            None,
            "{library?: id or name (default: the current library), item: the text item's name} open the text item as a document named after it, without a file, or bring the document it is open in already to the front. document.save without a path, format or options puts the document's text back into the library with its character and paragraph attributes and styles, in place of the item's text and thumbnail; the item keeps its name, group and place, and copies placed before stay as they are. The document must hold one text then: one type object, or the frames of one threaded text, whose whole text is saved in its first frame's shape (guides, empty type objects and groups around the text do not count); other art, a second text or no characters is an error that leaves the item as it was. `warnings` say what the item does not keep: effects, transparency, fills, strokes, perspective, text wrap, slice options and attributes (URL, note, image map, SVG events and the like) of the type object or of its groups and layers, that the text is hidden or does not print, Page Isolated Blending and Page Knockout Group, changed Document Raster Effects Settings, variables and data sets. A library file in which another program changed, renamed or deleted the item is an error too: the library then has what its file has, and the document stays open as one that was never saved. A change there to the item's group or place, or to anything else in the library, is not an error and stays; `warnings` say when another item that is open for editing was changed or deleted there. A library file that is there but can't be read is an error that leaves the file, the library and the document as they are. The document follows the item when it is renamed. It stops saving to the library once it is saved to a file of its own (file.saveAs, document.save with a path), the item is moved to another library, or the item or its library is deleted; a move or deletion leaves the document not saved; a copy Data Recovery brings back is an ordinary document → {library, item: the text item's name, index, title, warnings, missingLinks?, modifiedLinks?: as document.open gives them, unless the document was open already}",
            always,
            edit_text
        ),
        cmd!(
            "library.removeItem",
            "Delete Library Item",
            [],
            None,
            "{library?, kind, item: name (graphic: id or name) | items: [{kind, item}] (in place of `kind` and `item`)} delete an item, or several (out of their groups too); an item that another window or program has changed or deleted in the library's file is an error that reads the library again and deletes nothing → null, or {warnings: [text]} when the file of a graphic placed linked could not be deleted with it, whose links then still show the art",
            always,
            remove_item
        ),
        cmd!(
            "library.copyItems",
            "Copy Library Items",
            [],
            None,
            "{library?: id or name (default: the current library), items: [{kind, item: name (graphic: id or name)}], to: id or name of another library (one kept in the same file is an error)} copy items to another library, after its items of their kinds and in none of its groups; the originals stay; an item `to` has already (same kind, name and contents) is not added again; a name another item of its kind has there gets a number (`Blue 2`), and an item `to` has under such a numbered name with the same contents is not added again either, unless another of `items` is that one; all are copied or, on an error, none; not undoable → {library, to: its id, items: [{kind, item: name in `to` (graphic: id), name, existing: bool}]}",
            always,
            copy_items
        ),
        cmd!(
            "library.moveItems",
            "Move Library Items",
            [],
            None,
            "{library?: id or name (default: the current library), items: [{kind, item: name (graphic: id or name)}], to: id or name of another library (one kept in the same file is an error)} move items to another library: they are added there as library.copyItems adds them, then, once its file is known to be flushed, removed from the library they were in and from its groups; a document open to edit one of them keeps saving to it, or has no file from then on when `to` had the item already; all are moved or, on an error, none (both libraries keep them when the file of the first is left damaged or the file of `to` can't be written again); an item that another window or program has changed or deleted in the library's file is an error that reads the library again; a graphic that is placed linked can't be moved while the library folder is missing, or it or a library file in it can't be read; not undoable → {library, to: its id, items: [{kind, item: name in `to` (graphic: id), name, existing: bool}]}",
            always,
            move_items
        ),
        cmd!(
            "library.renameItem",
            "Rename Library Item",
            [],
            None,
            "{library?, kind, item: name (graphic: id or name), name: string (trimmed; 1 to 256 characters)} rename an item; it keeps its place and its group; another item of its kind with that name is an error, and its own name changes nothing; an item that another window or program has changed or deleted in the library's file is an error that reads the library again; a document open to edit it (library.editGraphic, library.editText) keeps saving to it; not undoable → {library, kind, item: its key now (graphic: its id), name}",
            always,
            rename_item
        ),
        cmd!(
            "library.addToCharacterStyles",
            "Add to Character Styles",
            [],
            None,
            "{library?, item: a character style's name, recorded?: the style as it was when added (recorded in the journal so a replay matches)} add a library character style to the document's character styles without applying it (no text needs to be selected): a document style of that name with the same attributes is reused, a name taken by different attributes gets a number; a color linked to a swatch that isn't a global or spot swatch of the document keeps the color it shows, unlinked; its patterns come along as library.use brings them; a new style is one undo step, a reused one none unless it gets back a pattern the document lost → {style: its name in the document, existing: bool, warning?: as symbol.addFromLibrary}",
            has_doc,
            add_to_char_styles
        ),
        cmd!(
            "library.addToSwatches",
            "Add to Swatches",
            [],
            None,
            "{library?, item: a color theme's name, recorded?: the theme as it was when added (recorded in the journal so a replay matches)} add a library color theme to the document's swatches as a new color group named after it, holding its 1 to 5 colors in order, each in its own color model (in a CMYK document too): a name the document's swatches and color groups have gets a number; a process color, a global one included, comes in as a process swatch that is not global; a spot color as the spot swatch of its ink, or as a tint of the document's spot swatch when the document has the ink in that color (100% for the full ink, named \"Ink 100%\" unless the theme's swatch has a name of its own); a tint of an ink as a tint swatch, the ink's own swatch added ungrouped when neither the document nor the theme holds it; one undo step → {group: its name, swatches: [the group's swatch names], inks: [names of the spot swatches added ungrouped]}",
            has_doc,
            add_to_swatches
        ),
        cmd!(
            "library.createGroup",
            "New Library Group",
            [],
            None,
            "{library?, name?: \"Group\" (a name the library's groups have, ignoring case, gets a number), items?: [{kind, item}] (moved into it out of their groups)} a new group of items, after the others; an item that another window or program has changed or deleted in the library's file is an error that reads the library again → {library, group: its name}",
            always,
            create_group
        ),
        cmd!(
            "library.renameGroup",
            "Rename Library Group",
            [],
            None,
            "{library?, group: name, name} rename a group (another group's name, ignoring case, is an error) → {library, group: the new name}",
            always,
            rename_group
        ),
        cmd!(
            "library.deleteGroup",
            "Delete Library Group",
            [],
            None,
            "{library?, group: name} delete a group: its items stay in the library, ungrouped → {library, ungrouped: how many}",
            always,
            delete_group
        ),
        cmd!(
            "library.moveItem",
            "Move Library Item to Group",
            [],
            None,
            "{library?, kind, item: name (graphic: id or name) | items: [{kind, item}] (in place of `kind` and `item`), group?: name (null or none: out of its group), before?: item | after?: item (an item of the same kind, named as `item` is)} put an item, or several in the order given, in a group (out of the one it was in); with `before` or `after`, also move it just before or after that item in the order its kind is shown in, as dragging it in the Libraries panel does (`items` are then of one kind); an item that another window or program has changed or deleted in the library's file is an error that reads the library again → {library, kind, item, group: name or null}; for `items` {library, items: [{kind, item}], group}",
            always,
            move_item
        ),
        cmd!(
            "library.moveGroup",
            "Move Library Group",
            [],
            None,
            "{library?, group: name, to: index} move a group to position `to` of the library's groups (0 = first; past the end: last), as dragging its header in the Libraries panel does → {library, group, to: where it went}",
            always,
            move_group
        ),
        cmd!(
            query "library.export",
            "Export Library",
            [],
            None,
            "{library?: id or name (default: the current library), path?} write a library (its colours, gradients, patterns, styles, color themes, text items, graphics with their art and thumbnails, and groups) as a .vclibrary file (JSON, as libraries are kept) → {path, name}; without path → {data: the file's text, name}",
            always,
            export
        ),
        cmd!(
            query "library.import",
            "Import Library",
            [],
            None,
            "{path? | data?: file text | dataBase64?, name?: the library's name (default: the file's)} add the library of a .vclibrary file (as library.export writes) as a new library, made the current one; a name another library has gets a number (`Brand (2)`) → {id, name, graphics, colors, colorThemes, gradients, patterns, charStyles, paraStyles, texts, groups (counts)}",
            always,
            import
        ),
    ]
}

/// The library `p` names (`library`: id or name), else the current one.
fn library_id(s: &Session, p: &Value, cmd: &str) -> Result<String> {
    match key_param(p, "library", cmd)? {
        Some(key) => s.libraries.find(key).ok_or_else(|| bad(cmd, format!("no library `{key}`"))),
        None => s.libraries.current().map(str::to_string).ok_or_else(|| bad(cmd, "there is no library: create one first")),
    }
}

/// The name (or id) `p` gives for `key`; `None` when it is left out or null. Any other value is an error.
fn key_param<'a>(p: &'a Value, key: &str, cmd: &str) -> Result<Option<&'a str>> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(name)) => Ok(Some(name)),
        Some(_) => Err(bad(cmd, format!("`{key}` must be a string"))),
    }
}

fn set_current(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "library.setCurrent";
    let key = str_param(p, "library").ok_or_else(|| bad(C, "missing `library`"))?;
    let id = s.libraries.find(key).ok_or_else(|| bad(C, format!("no library `{key}`")))?;
    s.libraries.current = Some(id.clone());
    Ok(json!({ "id": id }))
}

fn counts(lib: &Library) -> Value {
    json!({
        "graphics": lib.graphics.len(),
        "colors": lib.colors.len(),
        "colorThemes": lib.color_themes.len(),
        "gradients": lib.gradients.len(),
        "patterns": lib.patterns.len(),
        "charStyles": lib.char_styles.len(),
        "paraStyles": lib.para_styles.len(),
        "texts": lib.texts.len(),
        "groups": lib.groups.len(),
    })
}

fn list(s: &mut Session, _: &Value) -> Result<Value> {
    let libraries: Vec<Value> = s
        .libraries
        .all()
        .iter()
        .map(|(id, lib)| {
            let mut v = json!({ "id": id, "name": lib.name });
            if let (Some(o), Value::Object(c)) = (v.as_object_mut(), counts(lib)) {
                o.extend(c);
            }
            v
        })
        .collect();
    Ok(json!({ "libraries": libraries, "current": s.libraries.current(), "folder": s.libraries.dir() }))
}

fn get(s: &mut Session, p: &Value) -> Result<Value> {
    let id = library_id(s, p, "library.get")?;
    let lib = s.libraries.get(&id).ok_or_else(|| bad("library.get", format!("no library `{id}`")))?;
    let color = |c: &LibraryColor| json!({"name": c.name, "hex": c.color.to_hex(), "color": c.color, "spot": c.spot, "tint": c.tint});
    Ok(json!({
        "id": id,
        "name": lib.name,
        "graphics": lib.graphics.iter().map(|g| json!({"id": g.id, "name": g.name, "width": g.width, "height": g.height, "thumbnail": g.thumbnail})).collect::<Vec<_>>(),
        "colors": lib.colors.iter().map(color).collect::<Vec<_>>(),
        "colorThemes": lib.color_themes.iter().map(|t| json!({"name": t.name, "colors": t.colors.iter().map(color).collect::<Vec<_>>()})).collect::<Vec<_>>(),
        "gradients": lib.gradients.iter().map(|g| json!({"name": g.name, "gradient": g.gradient})).collect::<Vec<_>>(),
        "patterns": lib.patterns.iter().map(|p| json!({"name": p.name, "pattern": p.pattern, "thumbnail": p.thumbnail})).collect::<Vec<_>>(),
        "charStyles": lib.char_styles.iter().map(|LibraryStyle { def: t, .. }| json!({"name": t.name, "attrs": t.attrs})).collect::<Vec<_>>(),
        "paraStyles": lib.para_styles.iter().map(|LibraryStyle { def: t, .. }| json!({"name": t.name, "attrs": t.attrs, "charAttrs": t.char_attrs})).collect::<Vec<_>>(),
        "texts": lib.texts.iter().map(|t| json!({"name": t.name, "thumbnail": t.thumbnail})).collect::<Vec<_>>(),
        "groups": lib.groups,
    }))
}

fn create(s: &mut Session, p: &Value) -> Result<Value> {
    let name = name_param(p, "library.create")?.unwrap_or_else(|| DEFAULT_NAME.to_string());
    let id = s.libraries.create(&name)?;
    Ok(json!({ "id": id, "name": name }))
}

fn rename(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "library.rename";
    let id = library_id(s, p, C)?;
    let name = str_param(p, "name").map(str::trim).filter(|n| !n.is_empty()).ok_or_else(|| bad(C, "missing `name`"))?.to_string();
    check_name(&name, C)?;
    let was = read_to_change(s, &id)?;
    // As for an item: a name given in another window since stays.
    if let Some((was, now)) = was.zip(s.libraries.get(&id))
        && now.name != was.name
        && now.name != name
    {
        let why = format!("the library was renamed `{}` outside this window and has been read again: try again to change that name", now.name);
        return Err(EngineError::Other(why));
    }
    s.libraries.change(&id, |l| {
        l.name.clone_from(&name);
        Ok(())
    })?;
    Ok(json!({ "id": id, "name": name }))
}

fn delete(s: &mut Session, p: &Value) -> Result<Value> {
    let id = library_id(s, p, "library.delete")?;
    // No other window saves the library between the look at its file and the deletion.
    let _turn = s.libraries.turn(&id)?;
    // What another window put in the library since is not deleted unseen. A file that can't be read at either look is
    // kept, though the first look may have failed only for a moment: it may hold a library that is still valid. A file
    // that is read and is not a library is deleted, as it always was when asked; so is a damaged file this window wrote
    // itself, which `read_changes` takes as written.
    match read_changes(s, &id) {
        Ok(None) => {}
        Ok(Some(changes)) => {
            let read = if changes.edited.is_empty() { "the library was changed outside this window and has been read again" } else { EDITED_THERE };
            return Err(EngineError::Other(format!("{read}. Look at what the library has now, then delete it again")));
        }
        Err(e) if !s.libraries.readable_non_library(&id) => {
            return Err(EngineError::Other(format!("{e}: the library was not deleted, so its file stays")));
        }
        Err(_) => {}
    }
    let warnings = s.libraries.delete(&id)?;
    end_edits(s, &id, None);
    deleted(&warnings)
}

/// The reply of a command that deleted a library or items of one: null, or `{warnings}`.
fn deleted(warnings: &[String]) -> Result<Value> {
    if warnings.is_empty() { ok() } else { Ok(json!({ "warnings": warnings })) }
}

/// `base`, or `base 2`, `base 3`… the first that `taken` doesn't hold, with `base` cut so that the
/// name has at most [`MAX_NAME`] characters ([`with_suffix`]).
fn unique(base: &str, taken: impl Fn(&str) -> bool) -> String {
    let suffixes = std::iter::once(String::new()).chain((2..).map(|n| format!(" {n}")));
    suffixes.map(|suffix| with_suffix(base, &suffix)).find(|n| !taken(n)).unwrap_or_else(|| base.to_string())
}

fn add(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "library.add";
    let kind = Kind::of(p, C)?;
    let given = super::trimmed_param(p, "name", C)?.map(str::to_string);
    // Read what is added before a library is made for it, so a failure makes none. A `swatch` that is
    // neither a string nor null is an error for every kind.
    let swatch = super::paint::swatch_name(p, C)?;
    let source = swatch_source(s, p, swatch, &kind, C)?;
    let mut warning = None;
    let item = match kind {
        Kind::Graphic => Item::Graphic(graphic_of(s, p, C)?),
        Kind::FillColor | Kind::StrokeColor => Item::Color(color_of(s, p, swatch, kind.stroke(), C)?),
        Kind::ColorTheme => Item::Theme(theme_of(s, p, C)?),
        Kind::FillGradient | Kind::StrokeGradient => Item::Gradient(gradient_of(s, p, swatch, source, kind.stroke(), C)?),
        Kind::FillPattern | Kind::StrokePattern => pattern_of(s, p, swatch, source, kind.stroke(), C)?,
        Kind::CharStyle | Kind::ParaStyle => {
            let para = kind == Kind::ParaStyle;
            let attrs = super::textstyles::selected_style_attrs(s, para)?.ok_or_else(|| bad(C, "select some type first"))?;
            let patterns = super::clipboard::resources::pattern_resources(&s.doc()?.doc, if para { &attrs.chars } else { &attrs.attrs })?;
            let data = patterns.map(|d| encode_art(&d, C)).transpose()?.unwrap_or_default();
            Item::Style(para, attrs, data)
        }
        Kind::Text => {
            let (item, lost) = text::text_of(s, p, C)?;
            warning = lost;
            Item::Text(item)
        }
    };
    let place = Placement::of(p, C)?;
    let kind_name = str_param(p, "kind").unwrap_or_default().to_string();
    let put = |lib: &mut Library| put_item(lib, item, given.as_deref(), &place, C);
    // Into the library `p` names, else the current one, else a new "My Library", which is kept
    // only once the item is in it (a `group` or item to place it by that it lacks makes none).
    let (id, mut r) = if p.get("library").is_some_and(|v| !v.is_null()) || s.libraries.current().is_some() {
        let id = library_id(s, p, C)?;
        let r = change(s, &id, put)?;
        (id, r)
    } else {
        s.libraries.insert_with(DEFAULT_NAME, put)?
    };
    r["library"] = json!(id);
    r["kind"] = json!(kind_name);
    if let Some(warning) = warning {
        r["warning"] = json!(warning);
    }
    Ok(r)
}

/// The open document that owns a dragged gradient or pattern swatch, if specified.
fn swatch_source<'a>(s: &'a Session, p: &Value, swatch: Option<&str>, kind: &Kind, cmd: &str) -> Result<Option<&'a Document>> {
    if super::given(p, "sourceDocument").is_none() {
        return if super::given(p, "sourceReverts").is_some() { Err(bad(cmd, "`sourceReverts` goes with `sourceDocument`")) } else { Ok(None) };
    }
    if swatch.is_none() || !matches!(kind, Kind::FillGradient | Kind::StrokeGradient | Kind::FillPattern | Kind::StrokePattern) {
        return Err(bad(cmd, "`sourceDocument` needs a gradient or pattern `swatch`"));
    }
    let uid = super::u64_req(p, "sourceDocument", cmd)?;
    let reverts = super::given(p, "sourceReverts").map(|_| super::u64_req(p, "sourceReverts", cmd)).transpose()?;
    let state = s
        .documents()
        .iter()
        .find(|d| d.uid == uid && reverts.is_none_or(|reverts| reverts == d.reverts))
        .ok_or_else(|| bad(cmd, "the swatch's original document contents are no longer open"))?;
    Ok(Some(&state.doc))
}

/// `item` added to `lib` where `place` says, called `given` (else its own name), made unique →
/// `{name, id?, existing, group?}`. An item with the same contents is kept as it is and reported
/// as `existing`, also in a library that holds [`MAX_ITEMS`] of its kind; a new one is refused there.
fn put_item(lib: &mut Library, item: Item, given: Option<&str>, place: &Placement, cmd: &str) -> Result<Value> {
    let kind = item.kind();
    let full = |n: usize| if n >= MAX_ITEMS { Err(bad(cmd, format!("the library holds {MAX_ITEMS} items of this kind already"))) } else { Ok(()) };
    let named = |own: String| given.map_or(own, str::to_string);
    let (key, mut v) = match item {
        Item::Graphic(mut g) => {
            if let Some(old) = lib.graphics.iter().find(|o| o.data == g.data) {
                return Ok(json!({ "name": old.name, "id": old.id, "existing": true }));
            }
            full(lib.graphics.len())?;
            g.name = unique(&named(g.name), |n| lib.graphics.iter().any(|o| o.name == n));
            // Ids are `graphic`, `graphic-2`…: taken ones are looked for as they are kept.
            g.id = unique("graphic", |n| lib.graphics.iter().any(|o| o.id == n.replace(' ', "-"))).replace(' ', "-");
            let (key, v) = (g.id.clone(), json!({ "name": g.name, "id": g.id, "existing": false }));
            lib.graphics.push(g);
            (key, v)
        }
        Item::Color(NewColor { name, color, spot, tint }) => {
            // A spot colour is its ink: one of another ink (or a process colour) is another item.
            if let Some(old) = lib.colors.iter().find(|o| o.color == color && o.spot == spot && o.tint == tint) {
                return Ok(json!({ "name": old.name, "existing": true }));
            }
            full(lib.colors.len())?;
            let name = unique(&named(name), |n| lib.colors.iter().any(|o| o.name == n));
            lib.colors.push(LibraryColor { name: name.clone(), color, spot, tint });
            let v = json!({ "name": name, "existing": false });
            (name, v)
        }
        Item::Theme(mut t) => {
            if let Some(old) = lib.color_themes.iter().find(|o| same_colors(o, &t)) {
                return Ok(json!({ "name": old.name, "existing": true }));
            }
            full(lib.color_themes.len())?;
            t.name = unique(&named(t.name), |n| lib.color_themes.iter().any(|o| o.name == n));
            let (key, v) = (t.name.clone(), json!({ "name": t.name, "existing": false }));
            lib.color_themes.push(t);
            (key, v)
        }
        Item::Gradient(mut g) => {
            if let Some(old) = lib.gradients.iter().find(|o| o.gradient == g.gradient) {
                return Ok(json!({ "name": old.name, "existing": true }));
            }
            full(lib.gradients.len())?;
            g.name = unique(&named(g.name), |n| lib.gradients.iter().any(|o| o.name == n));
            let (key, v) = (g.name.clone(), json!({ "name": g.name, "existing": false }));
            lib.gradients.push(g);
            (key, v)
        }
        Item::Pattern(mut pat, doc) => {
            if let Some(old) = lib.patterns.iter().find(|o| same_pattern(o, &pat, &doc)) {
                return Ok(json!({ "name": old.name, "existing": true }));
            }
            full(lib.patterns.len())?;
            pat.name = unique(&named(pat.name), |n| lib.patterns.iter().any(|o| o.name == n));
            let (key, v) = (pat.name.clone(), json!({ "name": pat.name, "existing": false }));
            lib.patterns.push(pat);
            (key, v)
        }
        Item::Text(mut t) => {
            if let Some(old) = lib.texts.iter().find(|o| o.data == t.data) {
                return Ok(json!({ "name": old.name, "existing": true }));
            }
            full(lib.texts.len())?;
            t.name = unique(&named(t.name), |n| lib.texts.iter().any(|o| o.name == n));
            let (key, v) = (t.name.clone(), json!({ "name": t.name, "existing": false }));
            lib.texts.push(t);
            (key, v)
        }
        Item::Style(para, style, data) => {
            let list = if para { &mut lib.para_styles } else { &mut lib.char_styles };
            let chars = if para { &style.chars } else { &style.attrs };
            let same = |o: &&mut LibraryStyle| {
                let same_style = super::textstyles::same_style;
                let attrs = same_style(para, &o.def.attrs, &style.attrs) && same_style(false, &o.def.char_attrs, &style.chars);
                attrs && (o.data.is_empty() || same_style_patterns(chars, &o.data, &data))
            };
            if let Some(old) = list.iter_mut().find(same) {
                // A style kept without its patterns, as older files have it, gets them.
                if old.data.is_empty() {
                    old.data = data;
                }
                return Ok(json!({ "name": old.def.name, "existing": true }));
            }
            full(list.len())?;
            let name = unique(&named(style_name(&style.attrs, para)), |n| list.iter().any(|o| o.def.name == n));
            list.push(LibraryStyle { def: style.def(name.clone()), data });
            let v = json!({ "name": name, "existing": false });
            (name, v)
        }
    };
    v["group"] = json!(place.apply(lib, ItemRef { kind, item: key }, cmd)?);
    Ok(v)
}

/// The library `swatch.new` also adds its swatches to.
pub(super) enum SwatchTarget {
    /// The current library, else a new one called [`DEFAULT_NAME`].
    Current,
    /// The library with this id or name.
    Named(String),
    /// A new library with this name, made the current one.
    New(String),
}

impl SwatchTarget {
    /// What `addToLibrary` and `newLibrary` of `p` ask for; `None` without either.
    pub(super) fn of(p: &Value, cmd: &str) -> Result<Option<Self>> {
        let new = match p.get("newLibrary") {
            None | Some(Value::Null) => None,
            Some(Value::String(n)) => Some(Self::New(Some(n.trim()).filter(|n| !n.is_empty()).unwrap_or(DEFAULT_NAME).to_string())),
            Some(_) => return Err(bad(cmd, "`newLibrary` must be a string")),
        };
        let add = match p.get("addToLibrary") {
            None | Some(Value::Null | Value::Bool(false)) => None,
            Some(Value::Bool(true)) => Some(Self::Current),
            Some(Value::String(key)) => Some(Self::Named(key.clone())),
            Some(_) => return Err(bad(cmd, "`addToLibrary` must be true, false or a library's id or name")),
        };
        match (new, add) {
            (Some(_), Some(_)) => Err(bad(cmd, "give `addToLibrary` or `newLibrary`, not both")),
            (new, add) => Ok(new.or(add)),
        }
    }
}

/// Does `args` ask `swatch.new` to change a library ([`SwatchTarget`])?
pub(super) fn writes_library(id: &str, args: &Value) -> bool {
    id == "swatch.new" && !matches!(SwatchTarget::of(args, id), Ok(None))
}

/// `swatches`, which the document may not hold yet, added to the library `to` in one write, each
/// under its own name → `{id, items: [{kind, name, existing}]}`. When one can't be added, or the
/// library can't be saved, none is.
pub(super) fn add_swatches(s: &mut Session, to: &SwatchTarget, swatches: &[Swatch], cmd: &str) -> Result<Value> {
    let items = swatches.iter().map(|w| Ok((w.name.as_str(), swatch_item(s, w, cmd)?))).collect::<Result<Vec<_>>>()?;
    let put = |lib: &mut Library| {
        let nowhere = Placement { group: None, next_to: None };
        items
            .into_iter()
            .map(|(name, item)| {
                let kind = item.kind();
                let v = put_item(lib, item, Some(name), &nowhere, cmd)?;
                Ok(json!({ "kind": kind, "name": v["name"], "existing": v["existing"] }))
            })
            .collect::<Result<Vec<Value>>>()
    };
    let id = match to {
        SwatchTarget::New(_) => None,
        SwatchTarget::Named(key) => Some(s.libraries.find(key).ok_or_else(|| bad(cmd, format!("no library `{key}`")))?),
        SwatchTarget::Current => s.libraries.current().map(str::to_string),
    };
    let (id, items) = match (id, to) {
        (Some(id), _) => {
            let items = change(s, &id, put)?;
            (id, items)
        }
        (None, SwatchTarget::New(name)) => s.libraries.insert_with(name, put)?,
        (None, _) => s.libraries.insert_with(DEFAULT_NAME, put)?,
    };
    Ok(json!({ "id": id, "items": items }))
}

/// Swatch `w` as a library item: a spot color with its ink, a tint of a spot swatch of the
/// document with that ink and the tint, any other color as it shows, a gradient without its
/// placement, freeform points or links, and a pattern with the resources its art uses.
fn swatch_item(s: &Session, w: &Swatch, cmd: &str) -> Result<Item> {
    Ok(match &w.paint {
        Paint::Solid { color, swatch, tint } => {
            let own = NewColor { name: w.name.clone(), color: *color, spot: w.spot.then(|| w.name.clone()), tint: 1.0 };
            Item::Color(spot_color(s, own, swatch.clone(), *tint))
        }
        Paint::Gradient(g) => Item::Gradient(gradient_item(w.name.clone(), g.clone(), cmd)?),
        Paint::Pattern { pattern, .. } => pattern_item(&s.doc()?.doc, pattern, cmd)?,
        Paint::None => return Err(bad(cmd, "a library holds no None swatch")),
    })
}

enum Item {
    Graphic(LibraryGraphic),
    Color(NewColor),
    Theme(LibraryTheme),
    Gradient(LibraryGradient),
    /// The pattern, and the document its data holds.
    Pattern(LibraryPattern, Box<vectorcraft_doc::Document>),
    /// Whether it is a paragraph style, what it sets, and the [`LibraryStyle::data`] of its patterns.
    Style(bool, StyleAttrs, String),
    Text(LibraryText),
}

impl Item {
    fn kind(&self) -> ItemKind {
        match self {
            Self::Graphic(_) => ItemKind::Graphic,
            Self::Color(_) => ItemKind::Color,
            Self::Theme(_) => ItemKind::ColorTheme,
            Self::Gradient(_) => ItemKind::Gradient,
            Self::Pattern(..) => ItemKind::Pattern,
            Self::Style(true, ..) => ItemKind::ParaStyle,
            Self::Style(false, ..) => ItemKind::CharStyle,
            Self::Text(_) => ItemKind::Text,
        }
    }
}

/// The selected objects (or `ids`, in any order) as a library graphic, stacked as in the document
/// (its id and name set by the caller).
fn graphic_of(s: &Session, p: &Value, cmd: &str) -> Result<LibraryGraphic> {
    let st = s.doc()?;
    let ids = ids_param(p, "ids", cmd)?;
    let roots = super::edit::roots_in_paint_order(&st.doc, ids.as_deref().unwrap_or(&st.selection.objects));
    if roots.is_empty() {
        return Err(bad(cmd, "select the art to add first"));
    }
    let name = match roots.as_slice() {
        [one] => st.doc.node(*one).map(|n| n.display_name()).unwrap_or_default(),
        _ => String::new(),
    };
    let name = if name.trim().is_empty() || name.starts_with('<') { "Graphic".to_string() } else { name };
    let from: Vec<NodeId> = roots.iter().filter_map(|id| st.doc.ancestry(*id)?.first().copied()).collect();
    stored_graphic(&Clipboard::copy(st, &roots, false), &from, st.doc.color_mode, name, "the selection draws nothing", cmd)
}

/// The art of `clip`, from the top-level layers `from` of a document in `mode`, as a library graphic
/// called `name` (its id set by the caller), with its document, size and thumbnail ([`stored_art`]).
fn stored_graphic(clip: &Clipboard, from: &[NodeId], mode: ColorMode, name: String, nothing: &str, cmd: &str) -> Result<LibraryGraphic> {
    let StoredArt { bounds, data, thumbnail } = stored_art(clip, from, mode, nothing, cmd)?;
    Ok(LibraryGraphic { id: String::new(), name, width: bounds.width(), height: bounds.height(), data, thumbnail, linked_files: vec![] })
}

/// Art as a library keeps it.
struct StoredArt {
    bounds: craft_geom::Rect,
    /// Its native document, base64.
    data: String,
    /// Its PNG thumbnail, base64.
    thumbnail: String,
}

/// The art of `clip`, from a document in `mode`, as a library keeps it. Hidden art, guides, template
/// layers in a symbol's art and instances of symbols that draw nothing are kept without adding to
/// the size. Art that draws nothing is the error `nothing`. `from` is the top-level layer of each
/// object, for [`layers::keep_layers_apart`]. The library keeps a copy of an opacity mask for each
/// object that shares it, so too many of them are an error too ([`Clipboard::check_document_masks`]).
fn stored_art(clip: &Clipboard, from: &[NodeId], mode: ColorMode, nothing: &str, cmd: &str) -> Result<StoredArt> {
    clip.check_document_masks()?;
    let bounds = clip.shown_bounds().ok_or_else(|| bad(cmd, nothing))?;
    let mut doc = clip.document_in(mode);
    layers::keep_layers_apart(&mut doc, from);
    // The artboard stops at the edge of the canvas the art needs: a stroke, an effect or the margin
    // may reach past it.
    let limit = doc.canvas.coord_limit();
    let board = bounds.inflate(1.0, 1.0).intersect(craft_geom::Rect::new(-limit, -limit, limit, limit));
    if board.is_zero_area() {
        return Err(bad(cmd, "the graphic's artboard lies beyond the canvas"));
    }
    // One artboard round the art: what the thumbnail shows.
    doc.artboards.truncate(1);
    match doc.artboards.first_mut() {
        Some(a) => a.rect = board,
        None => return Err(bad(cmd, "the graphic's document has no artboard")),
    }
    let data = encode_art(&doc, cmd)?;
    let thumbnail = super::fileio::small_preview_png(&doc)?.map(|b| vectorcraft_format::base64_encode(&b)).unwrap_or_default();
    Ok(StoredArt { bounds, data, thumbnail })
}

/// Serializes library artwork as base64-encoded native document data.
fn encode_art(doc: &Document, cmd: &str) -> Result<String> {
    let doc = &*super::links::with_previews_apart(doc);
    let options = vectorcraft_format::SaveOptions { version: vectorcraft_format::version_for(doc), ..Default::default() };
    let bytes = vectorcraft_format::save_with(doc, &options).map_err(|e| bad(cmd, e.to_string()))?;
    Ok(vectorcraft_format::base64_encode(&bytes))
}

fn edit_graphic(s: &mut Session, p: &Value) -> Result<Value> {
    edit_item(s, p, ItemKind::Graphic, "library.editGraphic")
}

fn edit_text(s: &mut Session, p: &Value) -> Result<Value> {
    edit_item(s, p, ItemKind::Text, "library.editText")
}

/// Open the graphic or text item `p` names (`kind`) as a document of its own
/// ([`Libraries::edited_in`]), or bring the document it is open in already to the front.
fn edit_item(s: &mut Session, p: &Value, kind: ItemKind, cmd: &str) -> Result<Value> {
    let text = kind == ItemKind::Text;
    let id = library_id(s, p, cmd)?;
    let item = str_param(p, "item").ok_or_else(|| bad(cmd, "missing `item`"))?;
    let lib = s.libraries.get(&id).ok_or_else(|| bad(cmd, format!("no library `{id}`")))?;
    let missing = || bad(cmd, if text { format!("the library has no text item `{item}`") } else { format!("the library has no graphic `{item}`") });
    let found = lib.item_ref(kind, item).ok_or_else(missing)?;
    let (name, data) = lib.stored(&found).ok_or_else(missing)?;
    let link = EditedItem { library: id, item: found };
    let mut r = match s.docs.iter().position(|st| s.libraries.edited_in(st) == Some(&link)) {
        Some(index) => {
            let title = s.docs[index].title();
            s.set_active(index);
            json!({ "index": index, "title": title, "warnings": [] })
        }
        None => {
            let name = name.to_string();
            let damaged = || bad(cmd, if text { "the library item is damaged" } else { "the graphic's data is damaged" });
            let unreadable =
                |e: String| bad(cmd, if text { format!("the text can't be read: {e}") } else { format!("the graphic can't be read: {e}") });
            let bytes = vectorcraft_format::base64_decode(data).ok_or_else(damaged)?;
            // test-lint: allow dropped-notes the item is only checked, and the reply has the warnings of opening it
            if text && !text::is_text_item(&vectorcraft_format::load(&bytes).map_err(|e| unreadable(e.to_string()))?) {
                return Err(damaged());
            }
            let mut opened = super::fileio::open_stored(s, &name, &bytes)
                .map_err(|e| if matches!(e, EngineError::Cancelled) { e } else { unreadable(e.to_string()) })?;
            let uid = s.doc()?.uid;
            s.libraries.edits.insert(uid, Some(link.clone()));
            let reply = ["index", "title", "warnings", "missingLinks", "modifiedLinks"].map(|k| (k.to_string(), opened[k].take()));
            Value::Object(reply.into_iter().collect())
        }
    };
    r["library"] = json!(link.library);
    r["item"] = json!(link.item.item);
    Ok(r)
}

/// Put the art or the text of `doc` back into item `at`: its document, thumbnail and a graphic's
/// size. The item keeps its key, name, group and place. With `changed` false the library is left as
/// it is → what `document.save` replies.
pub(crate) fn save_item(s: &mut Session, at: &EditedItem, doc: &Document, changed: bool) -> Result<Value> {
    const C: &str = "document.save";
    let text = at.item.kind == ItemKind::Text;
    let gone = || bad(C, if text { "the library no longer has the text item" } else { "the library no longer has the graphic" });
    let name = s.libraries.stored(at).ok_or_else(gone)?.0.to_string();
    let mut warnings = vec![];
    if changed {
        let mut doc = doc.without_edit_modes().into_owned();
        if doc.pattern_edit.is_some() {
            super::patterncmds::finish_edit(&mut doc, &mut vectorcraft_doc::Selection::default())?;
        }
        let new = if text {
            Item::Text(text::edited_text(&doc, name.clone(), &mut warnings, C)?)
        } else {
            Item::Graphic(edited_graphic(&doc, name.clone(), &mut warnings, C)?)
        };
        read_to_save(s, at, &mut warnings, C)?;
        s.libraries.change(&at.library, |lib| {
            match new {
                Item::Graphic(new) => {
                    let g = lib.graphics.iter_mut().find(|g| g.id == at.item.item).ok_or_else(gone)?;
                    *g = LibraryGraphic { id: g.id.clone(), linked_files: std::mem::take(&mut g.linked_files), ..new };
                }
                Item::Text(new) => *lib.texts.iter_mut().find(|t| t.name == at.item.item).ok_or_else(gone)? = new,
                _ => return Err(gone()),
            }
            Ok(())
        })?;
        s.libraries.saves += 1;
        s.libraries.saved_at.insert(at.clone(), s.libraries.saves);
    }
    // The library has the art by now: a file that can't be written leaves only the links behind, until the
    // next save, which tries again also when nothing changed since. So no recovery copy waits for the flush
    // of these files' folder.
    let (links, _) = vectorcraft_format::noting_unflushed(|| s.libraries.write_links_of(at, changed));
    warnings.extend(links);
    Ok(json!({ "library": at.library, "kind": at.item.kind, "item": at.item.item, "name": name, "warnings": warnings }))
}

/// Document `uid` was saved into item `at`. `unflushed` are the writes of the library's file by that save whose
/// folder was not known to be flushed when they returned ([`super::recovery::saved`]).
pub(crate) fn saved_item(s: &mut Session, uid: u64, at: &EditedItem, unflushed: Vec<vectorcraft_format::Unflushed>) {
    // Without a folder the library has no file.
    let Some(path) = s.libraries.path(&at.library) else { return };
    let mut files = vec![];
    if !unflushed.is_empty() {
        // The library is as the save wrote it to its file.
        let text = s.libraries.get(&at.library).and_then(|lib| file_text(lib).ok());
        files.push(UnflushedFile { version: text.map(|text| FileVersion::holding(&path, text.as_bytes())), writes: unflushed });
    }
    super::recovery::saved(s, uid, &path, Some(at), files);
}

/// The art of `doc`, which `library.editGraphic` opened, as the graphic called `name` (its id set by
/// the caller), with a note in `warnings` for each thing the graphic does not keep.
fn edited_graphic(doc: &Document, name: String, warnings: &mut Vec<String>, cmd: &str) -> Result<LibraryGraphic> {
    for layer in &doc.layers {
        layer_notes(layer, warnings);
    }
    document_notes(doc, "graphic", warnings);
    let nothing = "the graphic has no art: draw or show something before saving it";
    let (clip, from) = Clipboard::from_layers(doc);
    if doc.units != vectorcraft_doc::Unit::Points {
        warnings.push("the graphic does not keep the document's ruler units".into());
    }
    if doc.artboards.len() > 1 {
        warnings.push("the graphic does not keep extra artboards".into());
    }
    // The stored graphic starts with the default palette and replaces entries that its art brings.
    let (defaults, groups) = vectorcraft_color::default_swatches(doc.color_mode.model());
    let kept: HashMap<_, _> = defaults
        .iter()
        .chain(groups.iter().flat_map(|group| &group.swatches))
        .chain(&clip.swatches)
        .map(|swatch| (swatch.name.as_str(), swatch))
        .collect();
    if doc.swatches_iter().any(|swatch| kept.get(swatch.name.as_str()).copied() != Some(swatch)) {
        warnings.push("the graphic does not keep unused swatches".into());
    }
    stored_graphic(&clip, &from, doc.color_mode, name, nothing, cmd)
}

/// What an `item` (graphic, text item) does not keep of the settings and data of the document `doc`
/// it was edited in.
fn document_notes(doc: &Document, item: &str, notes: &mut Vec<String>) {
    if doc.page_isolate || doc.page_knockout {
        notes.push(format!("the {item} does not keep Page Isolated Blending and Page Knockout Group"));
    }
    let new = Document::new_with_mode(1.0, 1.0, doc.color_mode);
    if doc.raster_effects_ppi != new.raster_effects_ppi || doc.raster_effects != new.raster_effects {
        notes.push(format!("the {item} does not keep the Document Raster Effects Settings"));
    }
    if !doc.variables.variables.is_empty() || !doc.variables.datasets.is_empty() {
        notes.push(format!("the {item} does not keep the variables and data sets"));
    }
}

/// What the graphic of a document does not keep of `layer` and its sublayers: a template layer's
/// art, and that a layer does not print.
fn layer_notes(layer: &Node, notes: &mut Vec<String>) {
    let NodeKind::Layer { children, template, printable, .. } = &layer.kind else { return };
    if children.is_empty() {
        return;
    }
    if *template {
        notes.push(format!("the template layer “{}” is not in the graphic", layer.display_name()));
        return;
    }
    if !printable {
        notes.push(format!("the art of the layer “{}”, which does not print, prints in the graphic", layer.display_name()));
    }
    children.iter().for_each(|c| layer_notes(c, notes));
}

/// Whether a document without a file of its own is open to edit `item`, whether or not the library
/// still has the item. In a running batch, one that a step closed or saved to a file counts too: an
/// error puts it back ([`crate::interaction::BatchStash::item_docs`]).
fn open_to_edit(s: &Session, item: &EditedItem) -> bool {
    let edits_it = |uid: &u64| s.libraries.edits.get(uid).and_then(Option::as_ref) == Some(item);
    s.docs.iter().any(|st| st.path.is_none() && edits_it(&st.uid)) || s.batch_stash.iter().flat_map(|stash| &stash.item_docs).any(edits_it)
}

/// Documents open to edit item `item` of library `library` (`None`: any of its items), which was
/// deleted, joined to one another library had already, or changed by another program, are documents
/// without a file from now on. No item is saved from them any more, and their art or text may be the
/// only copy, so they count as not saved.
fn end_edits(s: &mut Session, library: &str, item: Option<&ItemRef>) {
    for (uid, link) in &mut s.libraries.edits {
        if link.take_if(|at| at.library == library && item.is_none_or(|r| at.item == *r)).is_some()
            && let Some(st) = s.docs.iter_mut().find(|st| st.uid == *uid && st.path.is_none())
        {
            st.mark_unsaved();
        }
    }
}

/// The first selected object's solid fill (`stroke`: stroke) color, else the default one, with a
/// name: its swatch's, else its values ([`color_values`]). A color linked to a spot swatch keeps
/// the ink (the swatch's name and full-strength color) and its tint.
fn color_of(s: &Session, p: &Value, swatch: Option<&str>, stroke: bool, cmd: &str) -> Result<NewColor> {
    // A color given (a swatch dropped on the panel), with its swatch's name when it has one.
    if let Some(c) = p.get("color").filter(|v| !v.is_null()) {
        let color = color_value(c).ok_or_else(|| bad(cmd, "bad colour"))?;
        let swatch = swatch.filter(|n| !n.is_empty()).map(str::to_string);
        let tint = super::paint::tint_param(p, cmd)?.unwrap_or(1.0);
        let name = swatch.clone().unwrap_or_else(|| color_values(color));
        let given = NewColor { name, color, spot: None, tint: 1.0 };
        return Ok(spot_color(s, given, swatch, tint));
    }
    match selected_paint(s, p, stroke, cmd)? {
        Paint::Solid { color, swatch, tint } => {
            let swatch = swatch.filter(|n| !n.is_empty());
            let name = swatch.clone().unwrap_or_else(|| color_values(color));
            Ok(spot_color(s, NewColor { name, color, spot: None, tint: 1.0 }, swatch, tint))
        }
        Paint::None => Err(bad(cmd, if stroke { "the selection has no stroke colour" } else { "the selection has no fill colour" })),
        _ => Err(bad(cmd, "only solid colours can be added (not gradients or patterns)")),
    }
}

/// `c` as the spot colour of the active document's spot swatch `swatch` at `tint` (0..1), when
/// there is one: named after it, with its full-strength colour; else `c` as it is.
fn spot_color(s: &Session, c: NewColor, swatch: Option<String>, tint: f32) -> NewColor {
    let Some(doc) = s.active().map(|st| &st.doc) else { return c };
    let Some(name) = swatch else { return c };
    let Some(ink) = doc.swatch(&name).filter(|w| w.spot).and_then(|w| w.paint.color()) else { return c };
    let tint = if tint.is_finite() { tint.clamp(0.0, 1.0) } else { 1.0 };
    NewColor { name: name.clone(), color: ink, spot: Some(name), tint }
}

/// The first selected object's (or `ids`') fill (`stroke`: stroke) paint (type's: its first
/// character's, as the proxy shows it), else the default one.
fn selected_paint(s: &Session, p: &Value, stroke: bool, cmd: &str) -> Result<Paint> {
    let st = s.doc()?;
    let ids = match ids_param(p, "ids", cmd)? {
        Some(ids) => ids,
        None => st.selection.objects.clone(),
    };
    let from_art = ids.iter().filter_map(|id| st.doc.node(*id)).find_map(|n| {
        // Only a gradient needs the object measured for its placement.
        let paint = n.proxy_paint_only(stroke, None)?;
        if !matches!(paint, Paint::Gradient(_)) {
            return Some(paint.clone());
        }
        let (paint, to_doc, bounds) = n.proxy_paint(stroke, None)?;
        // Type's characters paint in its own space: a gradient there takes its placement in the
        // document, so that it keeps the direction it shows.
        match paint {
            Paint::Gradient(g) if to_doc != craft_geom::Affine::IDENTITY => {
                let mut geom = g.resolve(bounds);
                geom.transform(to_doc, g.gradient.kind);
                Some(Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..(**g).clone() })))
            }
            _ => Some(paint.clone()),
        }
    });
    Ok(match from_art {
        Some(p) => p,
        None => {
            let d = &s.paint;
            if stroke { d.stroke.clone() } else { d.fill.clone() }
        }
    })
}

/// Gradient swatch `swatch` of the document, else the first selected object's fill (`stroke`:
/// stroke) gradient, else the default one, as a library gradient ([`clean_gradient`]) named after
/// its swatch, else "Gradient".
fn gradient_of(s: &Session, p: &Value, swatch: Option<&str>, source: Option<&Document>, stroke: bool, cmd: &str) -> Result<LibraryGradient> {
    let (name, paint) = match swatch {
        Some(name) => {
            let doc = match source {
                Some(doc) => doc,
                None => &s.doc()?.doc,
            };
            let sw = doc.swatch(name).filter(|w| matches!(w.paint, Paint::Gradient(_)));
            (Some(name.to_string()), sw.ok_or_else(|| bad(cmd, format!("no gradient swatch `{name}`")))?.paint.clone())
        }
        None => (None, selected_paint(s, p, stroke, cmd)?),
    };
    let Paint::Gradient(g) = paint else {
        return Err(bad(cmd, if stroke { "the selection has no gradient stroke" } else { "the selection has no gradient fill" }));
    };
    let name = name.or_else(|| g.swatch.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "Gradient".to_string());
    gradient_item(name, g, cmd)
}

/// `g` as a library gradient called `name` ([`clean_gradient`]).
fn gradient_item(name: String, mut g: Box<GradientPaint>, cmd: &str) -> Result<LibraryGradient> {
    if !clean_gradient(&mut g) {
        return Err(bad(cmd, format!("a gradient in a library needs 2 to {MAX_STOPS} color stops")));
    }
    Ok(LibraryGradient { name, gradient: *g })
}

/// Pattern swatch `swatch` of the document, else the first selected object's fill (`stroke`:
/// stroke) pattern, else the default one, as a library pattern ([`pattern_item`]).
fn pattern_of(s: &Session, p: &Value, swatch: Option<&str>, source: Option<&Document>, stroke: bool, cmd: &str) -> Result<Item> {
    let d = match source {
        Some(doc) => doc,
        None => &s.doc()?.doc,
    };
    let name = match swatch {
        Some(name) => match d.swatch(name).map(|w| &w.paint) {
            Some(Paint::Pattern { pattern, .. }) => pattern.clone(),
            _ if d.pattern(name).is_some() => name.to_string(),
            _ => return Err(bad(cmd, format!("no pattern swatch `{name}`"))),
        },
        None => match selected_paint(s, p, stroke, cmd)? {
            Paint::Pattern { pattern, .. } => pattern,
            _ => return Err(bad(cmd, if stroke { "the selection has no pattern stroke" } else { "the selection has no pattern fill" })),
        },
    };
    pattern_item(d, &name, cmd)
}

/// Pattern `name` of `d` as a library pattern named after it: a document of one rectangle painted
/// with it, one period of its tiling, with the resources its art uses → an [`Item::Pattern`] of
/// the library pattern and that document.
fn pattern_item(d: &Document, name: &str, cmd: &str) -> Result<Item> {
    let def = d.pattern(name).ok_or_else(|| bad(cmd, format!("no pattern swatch `{name}`")))?;
    let (w, h) = def.period();
    let r = craft_geom::Rect::from_origin_size((0.0, 0.0), (w, h));
    let paint = vectorcraft_doc::pattern::pattern_paint(name);
    let node = Node::path(NodeId(1), craft_geom::shapes::rectangle(r), Appearance::basic(paint, Paint::None, 0.0));
    let clip = Clipboard::gather(d, vec![node]);
    clip.check_document_masks()?;
    let mut doc = clip.to_document();
    doc.artboards.truncate(1);
    match doc.artboards.first_mut() {
        Some(a) => a.rect = r,
        None => return Err(bad(cmd, "the graphic's document has no artboard")),
    }
    if !CanvasKind::Standard.contains_rect(r) {
        doc.canvas = CanvasKind::Infinite;
    }
    let data = encode_art(&doc, cmd)?;
    let thumbnail = super::fileio::small_preview_png(&doc)?.map(|b| vectorcraft_format::base64_encode(&b)).unwrap_or_default();
    Ok(Item::Pattern(LibraryPattern { name: name.to_string(), pattern: name.to_string(), data, thumbnail }, Box::new(doc)))
}

/// A character style's name from its font, style and size ("Source Sans 3 Bold 24 pt"); a
/// paragraph style's from its alignment and size too, else "Paragraph Style".
fn style_name(attrs: &Map<String, Value>, para: bool) -> String {
    let s = |k: &str| attrs.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let size = attrs.get("size").and_then(Value::as_f64).map(|v| format!("{} pt", (v * 100.0).round() / 100.0));
    let words: Vec<String> = [s("font_family"), s("font_style")].into_iter().chain(size).filter(|w| !w.is_empty()).collect();
    match (para, words.is_empty()) {
        (false, false) => words.join(" "),
        (false, true) => "Character Style".into(),
        (true, _) => "Paragraph Style".into(),
    }
}

/// The library item `p` names: (library id, kind).
fn item_param<'a>(s: &Session, p: &'a Value, cmd: &str) -> Result<(String, Kind, &'a str)> {
    let id = library_id(s, p, cmd)?;
    let kind = Kind::of(p, cmd)?;
    let item = str_param(p, "item").ok_or_else(|| bad(cmd, "missing `item`"))?;
    Ok((id, kind, item))
}

/// Why `library.use` refuses a color theme.
fn theme_not_used() -> EngineError {
    bad("library.use", "a color theme paints nothing: add it to the Swatches panel with library.addToSwatches")
}

/// The art of `doc`, the document of a graphic, to place, with its type measured for the center it is
/// placed on, and whether type can flow around a wrap object of another of its layers
/// ([`layers::put_on_one_layer`]).
fn graphic_to_place(mut doc: Document) -> (Clipboard, bool) {
    let mut rewrapped_designs = Default::default();
    let mut read_warnings = text::measure_all(&mut doc, Some(&mut rewrapped_designs));
    let flows_between_layers = layers::put_on_one_layer(&mut doc);
    if flows_between_layers {
        let again = text::measure_all(&mut doc, Some(&mut rewrapped_designs));
        read_warnings.extend(again.into_iter().filter(|warning| !read_warnings.contains(warning)).collect::<Vec<_>>());
    }
    (Clipboard { rewrapped_designs, read_warnings, ..Clipboard::from_document(&doc) }, flows_between_layers)
}

fn use_item(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "library.use";
    super::switch_or(p, "defaultsOnly", false, C)?;
    super::paint::check_selection_mesh_points(s, p, fills_with_color(p, C)?, C)?;
    match (Kind::of(p, C)?, p.get("place").and_then(Value::as_str)) {
        (Kind::Graphic, _) => match super::text_param(p, "place", C)? {
            Some("linked") => return linked::use_linked(s, p),
            None | Some("copy") => {}
            Some(_) => return Err(bad(C, "`place` must be copy or linked")),
        },
        (_, Some("linked")) => return Err(bad(C, "only a graphic can be placed linked")),
        _ => {}
    }
    // A replay (the journal) carries what the item was, so it doesn't depend on the library.
    let recorded = p.get("recorded").cloned();
    let (kind, data) = match recorded {
        Some(r) => (Kind::of(p, C)?, r),
        None => {
            let (id, kind, item) = item_param(s, p, C)?;
            let lib = s.libraries.get(&id).ok_or_else(|| bad(C, format!("no library `{id}`")))?;
            let missing = || bad(C, format!("the library has no item `{item}`"));
            let data = match kind {
                Kind::Graphic => {
                    let g =
                        lib.graphics.iter().find(|g| g.id == item).or_else(|| lib.graphics.iter().find(|g| g.name == item)).ok_or_else(missing)?;
                    json!({ "data": g.data })
                }
                Kind::FillColor | Kind::StrokeColor => {
                    let c = lib.colors.iter().find(|c| c.name == item).ok_or_else(missing)?;
                    match &c.spot {
                        Some(ink) => json!({ "color": c.color, "spot": ink, "tint": c.tint }),
                        None => json!({ "color": c.color }),
                    }
                }
                Kind::ColorTheme => return Err(theme_not_used()),
                Kind::FillGradient | Kind::StrokeGradient => {
                    let g = lib.gradients.iter().find(|g| g.name == item).ok_or_else(missing)?;
                    json!({ "gradient": g.gradient })
                }
                Kind::FillPattern | Kind::StrokePattern => {
                    let pat = lib.patterns.iter().find(|x| x.name == item).ok_or_else(missing)?;
                    json!({ "name": pat.name, "pattern": pat.pattern, "data": pat.data })
                }
                Kind::CharStyle | Kind::ParaStyle => {
                    let list = if kind == Kind::ParaStyle { &lib.para_styles } else { &lib.char_styles };
                    recorded_style(list.iter().find(|t| t.def.name == item).ok_or_else(missing)?)
                }
                Kind::Text => {
                    let t = lib.texts.iter().find(|t| t.name == item).ok_or_else(missing)?;
                    json!({ "data": t.data })
                }
            };
            s.note_journal("recorded", data.clone());
            (kind, data)
        }
    };
    match kind {
        Kind::Graphic => {
            let bytes = data
                .get("data")
                .and_then(Value::as_str)
                .and_then(vectorcraft_format::base64_decode)
                .ok_or_else(|| bad(C, "the graphic's data is damaged"))?;
            let vectorcraft_format::NativeFile { doc, depth_notes: mut warnings, .. } =
                vectorcraft_format::load_file(&bytes).map_err(|e| bad(C, format!("the graphic can't be read: {e}")))?;
            let (clip, flows_between_layers) = graphic_to_place(doc);
            if clip.is_empty() {
                return Err(bad(C, "the graphic is empty"));
            }
            let center = place_center(s, p)?;
            let mut r = super::edit::place_clip(s, &clip, center)?;
            r["kind"] = json!("graphic");
            if flows_between_layers {
                warnings.push(layers::FLOWS_BETWEEN_LAYERS.to_string());
            }
            Imported::warn(&warnings, &mut r);
            Ok(r)
        }
        Kind::FillColor | Kind::StrokeColor => {
            let stroke = to_stroke(p, kind)?;
            let only = super::paint::defaults_only(s, p, C, stroke)?;
            let color = data.get("color").cloned().ok_or_else(|| bad(C, "no colour"))?;
            let set = if stroke { "paint.setStroke" } else { "paint.setFill" };
            match super::trimmed_param(&data, "spot", C)? {
                Some(ink) => use_spot(s, p, set, ink, &data, only)?,
                None => super::paint::paint_selection(s, p, set, json!({ "color": color }), only)?,
            }
            Ok(json!({ "kind": if stroke { "strokeColor" } else { "fillColor" } }))
        }
        Kind::ColorTheme => Err(theme_not_used()),
        Kind::FillGradient | Kind::StrokeGradient => {
            let stroke = to_stroke(p, kind)?;
            let only = super::paint::defaults_only(s, p, C, stroke)?;
            let damaged = || bad(C, "the library item is damaged");
            let mut g: GradientPaint = data.get("gradient").cloned().and_then(|v| serde_json::from_value(v).ok()).ok_or_else(damaged)?;
            if !clean_gradient(&mut g) {
                return Err(damaged());
            }
            // RGB stops in a CMYK document are stored as CMYK, as a library color is.
            for st in &mut g.gradient.stops {
                st.color = super::paint::new_color(s, &json!({}), st.color);
            }
            super::paint::apply_paint(s, &super::paint::with_defaults_only(json!({}), only), Paint::Gradient(Box::new(g)), !stroke)?;
            Ok(json!({ "kind": if stroke { "strokeGradient" } else { "fillGradient" } }))
        }
        Kind::FillPattern | Kind::StrokePattern => {
            let stroke = to_stroke(p, kind)?;
            let only = super::paint::defaults_only(s, p, C, stroke)?;
            let (pattern, warnings) = use_pattern(s, &data, stroke, only)?;
            let mut out = json!({ "kind": if stroke { "strokePattern" } else { "fillPattern" }, "pattern": pattern });
            Imported::warn(&warnings, &mut out);
            Ok(out)
        }
        Kind::CharStyle | Kind::ParaStyle => {
            let para = kind == Kind::ParaStyle;
            let name = data.get("name").and_then(Value::as_str).map(str::trim).filter(|n| !n.is_empty()).unwrap_or("Style").to_string();
            let map = |key: &str| data.get(key).and_then(Value::as_object).cloned().unwrap_or_default();
            let mut item = StyleAttrs { attrs: map("attrs"), chars: if para { map("charAttrs") } else { Map::new() } };
            let (added, warnings) = relink_style(s, &data, if para { &mut item.chars } else { &mut item.attrs }, C)?;
            let doc = added.as_ref().unwrap_or(&s.doc()?.doc);
            // Compared in the form the document stores them in.
            let item = super::textstyles::stored_style_attrs(doc, para, &item).unwrap_or(item);
            // The document's style of that name when it is the same; else a new one.
            let same = super::textstyles::style_definition(doc, para, &name).is_some_and(|a| a.same(para, &item));
            let style = if same { name } else { free_style_name(doc, para, &name) };
            let prefix = if para { "paraStyle" } else { "charStyle" };
            let mut new = json!({ "name": style, "attrs": item.attrs });
            if !item.chars.is_empty() {
                new["charAttrs"] = Value::Object(item.chars);
            }
            super::variablecmds::settle_typing(s)?;
            in_one_step(s, |s| {
                if let Some(added) = added {
                    add_patterns(s, added)?;
                }
                if !same {
                    s.execute(&format!("{prefix}.new"), &new)?;
                }
                s.execute(&format!("{prefix}.apply"), &json!({ "name": style }))
            })?;
            let mut out = json!({ "kind": if para { "paraStyle" } else { "charStyle" }, "style": style });
            Imported::warn(&warnings, &mut out);
            Ok(out)
        }
        Kind::Text => text::use_text(s, p, &data),
    }
}

/// `base`, or `base 2`, `base 3`… the first that no character style (`para`: paragraph style) of
/// `doc` has. It is not cut: the document's style is looked up by the item's whole name.
fn free_style_name(doc: &vectorcraft_doc::Document, para: bool, base: &str) -> String {
    numbered(base, |n| super::textstyles::style_attrs(doc, para, n).is_some())
}

/// `base`, or `base 2`, `base 3`… the first that `taken` doesn't hold, uncut: a name in a document
/// can be longer than one [`unique`] gives a library item.
fn numbered(base: &str, taken: impl Fn(&str) -> bool) -> String {
    std::iter::once(base.to_string()).chain((2..).map(|n| format!("{base} {n}"))).find(|n| !taken(n)).unwrap_or_else(|| base.to_string())
}

/// The point `library.use` centers a graphic or text item on: `center`, else the center of the first
/// artboard.
fn place_center(s: &Session, p: &Value) -> Result<craft_geom::Point> {
    Ok(match optional_point(p, "center", "library.use")? {
        Some(c) => c,
        None => s.doc()?.doc.artboards.first().map(|a| a.rect.center()).unwrap_or_default(),
    })
}

/// Paint with library spot colour `ink` (`data`'s `color` its full-strength colour, its `tint` the
/// tint) through `set` (paint.setFill or paint.setStroke), linked to the document's spot swatch of
/// that name: the one it has when it is the same colour, else a new one (a name taken by another
/// colour gets a number), one undo step (#5812). With `only`, only the default takes it. `p` are the
/// params of `library.use` ([`super::paint::paint_selection`]).
fn use_spot(s: &mut Session, p: &Value, set: &str, ink: &str, data: &Value, only: bool) -> Result<()> {
    const C: &str = "library.use";
    let color = &data["color"];
    let c = color_value(color).ok_or_else(|| bad(C, "the library item is damaged"))?;
    let tint = data.get("tint").and_then(Value::as_f64).filter(|t| t.is_finite()).map_or(1.0, |t| t.clamp(0.0, 1.0));
    let doc = &s.doc()?.doc;
    let have = doc.swatch(ink).is_some_and(|w| w.spot && w.paint.color() == Some(c));
    // The defaults alone take no edit.
    if !(have && only) {
        super::variablecmds::settle_typing(s)?;
    }
    in_one_step(s, |s| {
        let swatch = if have {
            ink.to_string()
        } else {
            let r = s.execute("swatch.new", &json!({ "name": ink, "color": color, "spot": true, "keepModel": true }))?;
            r.get("name").and_then(Value::as_str).ok_or_else(|| bad(C, "the spot colour couldn't be added"))?.to_string()
        };
        let mut q = json!({ "swatch": swatch });
        if tint < 1.0 {
            q["tint"] = json!(tint * 100.0);
        }
        super::paint::paint_selection(s, p, set, q, only)
    })
}

/// Whether `library.use` with the params `p` paints the fill with a color.
fn fills_with_color(p: &Value, cmd: &str) -> Result<bool> {
    let kind = Kind::of(p, cmd)?;
    Ok(matches!(kind, Kind::FillColor | Kind::StrokeColor) && !to_stroke(p, kind)?)
}

/// The `to` param of `library.use`: whether the item paints the stroke (default: the kind's).
fn to_stroke(p: &Value, kind: Kind) -> Result<bool> {
    match super::recorded_text(p, "to", "library.use")? {
        Some("fill") => Ok(false),
        Some("stroke") => Ok(true),
        Some(_) => Err(bad("library.use", "to must be fill or stroke")),
        None => Ok(kind.stroke()),
    }
}

/// Whether library pattern `old` is `new`, whose document is `doc`, whatever name each has and
/// whatever ids their art has: a renamed item keeps its pattern's first name in its data, and the
/// document it is used in holds the pattern under the item's name.
fn same_pattern(old: &LibraryPattern, new: &LibraryPattern, doc: &vectorcraft_doc::Document) -> bool {
    if old.data == new.data {
        return true;
    }
    // The same art has a thumbnail of the same size, so an item with one of another size is not
    // read. The rest of the PNG doesn't tell: a library file can hold the picture written another
    // way. As in `thumbnail_ok`, 32 base64 characters hold the size.
    let size = |p: &LibraryPattern| p.thumbnail.get(..32).map(str::to_string);
    let likely = size(old).zip(size(new)).is_none_or(|(old, new)| old == new);
    likely
        && vectorcraft_format::base64_decode(&old.data)
            // test-lint: allow dropped-notes the two patterns are only compared
            .and_then(|bytes| vectorcraft_format::load(&bytes).ok())
            .is_some_and(|stored| super::patternlib::holds_pattern_as(doc, &stored, &old.pattern, &new.pattern))
}

/// Add library pattern `data` (`{name, pattern, data}`) to the document under the item's `name`,
/// with its swatch and the resources its art uses (the same pattern there already is reused,
/// whatever name it has there; a name the document gives another pattern or swatch, or another one
/// the item brings has, gets a number), and paint the selection's fill (`stroke`: stroke) and the
/// default with it (with `only`, only the default), one undo step → the pattern's name in the
/// document.
fn use_pattern(s: &mut Session, data: &Value, stroke: bool, only: bool) -> Result<(String, Vec<String>)> {
    const C: &str = "library.use";
    let damaged = || bad(C, "the library item is damaged");
    let bytes = data.get("data").and_then(Value::as_str).and_then(vectorcraft_format::base64_decode).ok_or_else(damaged)?;
    let vectorcraft_format::NativeFile { mut doc, depth_notes: mut read_warnings, .. } =
        vectorcraft_format::load_file(&bytes).map_err(|_| damaged())?;
    let mut name = data.get("pattern").and_then(Value::as_str).filter(|n| doc.pattern(n).is_some()).ok_or_else(damaged)?.to_string();
    // Only what paints with the pattern is brought along.
    let painted = |doc: &vectorcraft_doc::Document, name: &str| {
        let nodes = Clipboard::from_document(doc).nodes;
        Clipboard::gather(doc, nodes.into_iter().filter(|n| vectorcraft_doc::pattern::uses_pattern(n, Some(name))).collect())
    };
    let mut clip = painted(&doc, &name);
    if clip.nodes.is_empty() {
        return Err(damaged());
    }
    // The pattern's name in the document, worked out on a copy: nothing to add is no edit. A global
    // or spot color the pattern's art links to keeps the library's color, as Add to Swatches brings
    // a library pattern's colors.
    let current = s.doc()?.doc.clone();
    let mut found = super::patternlib::probe_import(&current, &doc, &name, &clip, &Default::default())?;
    // A pattern the document does not hold under its stored name is used under the name the document
    // has it by, such as one the item had before, else it comes in under the item's name. One with
    // the item's colors goes before one linked to the document's own, which is the item's only
    // under its stored name, the item's name or a numbered copy of one: under another name it is a
    // pattern of other colors. A step recorded before items were named has no name.
    let item = data.get("name").and_then(Value::as_str).map(str::trim).filter(|n| !n.is_empty());
    let stored = current.pattern(&super::patternlib::imported_name(&found.2, &name)).is_some();
    if let Some(item) = item
        && (!stored || found.2.merged > 0)
    {
        let mut linked = stored.then(|| name.clone());
        let mut own = None;
        for p in &current.patterns {
            let Some(reused) = super::patternlib::reuse_as(&current, &doc, &name, &p.name) else { continue };
            if reused.merged == 0 {
                own = Some(p.name.clone());
                break;
            }
            if [name.as_str(), item].iter().any(|n| super::patternlib::is_name_or_copy(&p.name, n)) {
                linked.get_or_insert_with(|| p.name.clone());
            }
        }
        // Of the item's document's swatches only those it brings count: it has the default ones too.
        let taken = |n: &str| n != name && (doc.pattern(n).is_some() || clip.swatches.iter().any(|w| w.name == n));
        let new = own.or(linked).unwrap_or_else(|| numbered(item, taken));
        if new != name {
            super::patternlib::rename_pattern(&mut doc, &name, &new);
            name = new;
            clip = painted(&doc, &name);
            found = super::patternlib::probe_import(&current, &doc, &name, &clip, &Default::default())?;
        }
    }
    let (choices, probe, imported) = found;
    drop(current);
    let target = super::patternlib::imported_name(&imported, &name);
    let paint = vectorcraft_doc::pattern::pattern_paint(&target);
    // A pattern the document holds without a swatch (an imported SVG's) gets one.
    let has_swatch =
        |d: &vectorcraft_doc::Document| d.swatches_iter().any(|w| matches!(&w.paint, Paint::Pattern { pattern, .. } if *pattern == target));
    let added = imported.added > 0 || !has_swatch(&probe);
    drop(probe);
    // The defaults alone take no edit.
    if added || !only {
        super::variablecmds::settle_typing(s)?;
    }
    let warnings = in_one_step(s, |s| {
        let warnings = if added {
            s.edit("Add to Swatches", |d, _| {
                let imported = clip.import_into(d, &choices, false)?;
                if !has_swatch(d) {
                    let swatch = d.free_swatch_name(&target);
                    d.swatches.push(vectorcraft_color::Swatch { name: swatch, paint: paint.clone(), global: false, spot: false });
                }
                Ok(imported.warnings)
            })?
        } else {
            imported.warnings
        };
        // The pattern itself, not a swatch of its name (a color swatch can share it); `swatch` keeps
        // the placement of a pattern the targets already have, as picking its swatch does.
        super::paint::apply_paint(s, &super::paint::with_defaults_only(json!({ "swatch": target }), only), paint.clone(), !stroke)?;
        Ok(warnings)
    })?;
    read_warnings.extend(warnings);
    Ok((target, read_warnings))
}

/// Run `f`'s commands as one undo step, or as part of the step of an undo group open in the active
/// document, and undo them together when it fails ([`Session::begin_undo_scope`]). The history lets no
/// step go until the scope has ended, so a failure at the step limit or the memory budget leaves the
/// oldest steps in place.
pub(crate) fn in_one_step<T>(s: &mut Session, f: impl FnOnce(&mut Session) -> Result<T>) -> Result<T> {
    in_labelled_step(s, None, f)
}

/// [`in_one_step`] with the step named `label`, unless an undo group is open already. Typing in
/// progress ends first: as an undo step of its own, or as a part of the open group's step.
pub(crate) fn in_one_named_step<T>(s: &mut Session, label: &str, f: impl FnOnce(&mut Session) -> Result<T>) -> Result<T> {
    super::variablecmds::settle_typing(s)?;
    in_labelled_step(s, Some(label.to_string()), f)
}

/// [`in_one_step`] with the step named `label`, else after its first edit.
fn in_labelled_step<T>(s: &mut Session, label: Option<String>, f: impl FnOnce(&mut Session) -> Result<T>) -> Result<T> {
    let scope = s.begin_named_undo_scope(label);
    let mark = scope.as_ref().and_then(|scope| s.document_mut(scope.uid)).map(|st| (st.uid, st.history.mark()));
    // A panic ends the scope too, so that later edits do not join its step.
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(s)));
    if let Some(scope) = scope {
        s.end_undo_scope(scope, !matches!(r, Ok(Ok(_))));
    }
    if let Some((uid, mark)) = mark
        && let Some(st) = s.document_mut(uid)
    {
        st.history.release(&mark, Holds::new(&st.doc, st.interaction.as_ref(), st.undo_group.as_ref()));
    }
    r.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

fn remove_item(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "library.removeItem";
    let id = library_id(s, p, C)?;
    let wanted = item_or_items(p, C)?;
    let (removed, linked) = change_items(s, &id, &wanted, C, |lib, refs| {
        let linked = lib.linked_files(Some(&refs));
        lib.remove_items(&refs);
        Ok((refs, linked))
    })?;
    let warnings = s.libraries.discard_linked(linked);
    for r in &removed {
        end_edits(s, &id, Some(r));
    }
    deleted(&warnings)
}

fn copy_items(s: &mut Session, p: &Value) -> Result<Value> {
    to_library(s, p, "library.copyItems", false)
}

fn move_items(s: &mut Session, p: &Value) -> Result<Value> {
    to_library(s, p, "library.moveItems", true)
}

/// Copy the `items` of the library `p` names to its library `to`, and take them out of the first
/// one when `leave`. All of them go, or on an error none do, except that `to` keeps them when the
/// file they were in was left damaged or the file of `to` can't be written again. A document open to
/// edit an item that leaves saves to it in `to` from then on. Where `to` had the item already, it is a
/// document without a file, as after a delete.
fn to_library(s: &mut Session, p: &Value, cmd: &str, leave: bool) -> Result<Value> {
    let from = library_id(s, p, cmd)?;
    let key = key_param(p, "to", cmd)?.ok_or_else(|| bad(cmd, "missing `to` (a library's id or name)"))?;
    let to = s.libraries.find(key).ok_or_else(|| bad(cmd, format!("no library `{key}`")))?;
    if to == from {
        return Err(bad(cmd, "`to` is the library the items are in"));
    }
    // A link made since the libraries were read: each write would undo the other and lose the items.
    if s.libraries.path(&from).zip(s.libraries.path(&to)).is_some_and(|(a, b)| super::fileio::same_file(&a, &b)) {
        return Err(bad(cmd, "`to` and the library the items are in are kept in one file"));
    }
    let wanted = items_param(p, cmd)?;
    if wanted.is_empty() {
        return Err(bad(cmd, "missing `items`"));
    }
    let shown = if leave { Some(items_to_change(s, &from, &wanted, cmd)?.0) } else { None };
    read_to_change(s, &to)?;
    let lib = s.libraries.get(&from).ok_or_else(|| bad(cmd, format!("no library `{from}`")))?;
    let refs = shown.map_or_else(|| Library::item_refs(&[lib], &wanted, cmd), Ok)?;
    let mut items = lib.picked(&refs);
    if !leave {
        items.forget_links();
    }
    let picked: Vec<ItemRef> = items.items().map(|(kind, key, _)| ItemRef { kind, item: key.to_string() }).collect();
    // The file is written also when `to` has every item already: another program may have changed it.
    let links: Vec<Vec<String>> = items.graphics.iter().map(|g| g.linked_files.clone()).collect();
    let moved_links = links.concat();
    let moves = s.libraries.next_link_moves(&from, lib, &moved_links)?;
    let ((got, handed), unflushed) = s
        .libraries
        .change_noting(&to, |lib| {
            let got = lib.receive(items, cmd)?;
            let handed = lib.take_over_links(&got, links, moves);
            Ok((got, handed))
        })
        .map_err(|e| e.error)?;
    if leave {
        let flushed = unflushed.map_or_else(|| s.libraries.flushed(&to), Err);
        let left = match flushed {
            // A power cut could still lose the items in `to`: they don't leave the other library.
            Err(error) => Err(EngineError::Other(format!("the items were not moved: {error}")).into()),
            Ok(()) => s.libraries.change_noting(&from, |lib| {
                lib.remove_items(&refs);
                Ok(())
            }),
        };
        if let Err(WriteFailed { left, error }) = left {
            // The file they were in is damaged: the file of `to` is the one that holds them.
            if left == Left::Damaged {
                s.libraries.forget_files(&from, &moved_links);
                return Err(error);
            }
            // They stay where they were: what `to` got goes again. When that fails too, both keep them.
            let added: Vec<ItemRef> = got.into_iter().filter(|x| !x.existing).map(|x| x.r).collect();
            if added.is_empty() && handed.is_empty() {
                return Err(error);
            }
            let taken_back = s.libraries.change_noting(&to, |lib| {
                lib.remove_items(&added);
                lib.give_back_links(&handed);
                Ok(())
            });
            if taken_back.is_err() {
                s.libraries.forget_files(&to, &moved_links);
            }
            return Err(match taken_back {
                // The second error names the copies of the file of `to`.
                Err(WriteFailed { left: Left::Damaged, error: damage }) => EngineError::Other(format!("{error}; {damage}")),
                _ => error,
            });
        }
        // `got` has the items in the order they were picked.
        for (item, now) in picked.into_iter().zip(&got).filter(|(r, _)| matches!(r.kind, ItemKind::Graphic | ItemKind::Text)) {
            // Where `to` had the item already, another document may be open for it, and one document
            // edits an item: that of the moved item is a document without a file from now on.
            if now.existing {
                end_edits(s, &from, Some(&item));
            } else {
                let there = EditedItem { library: to.clone(), item: now.r.clone() };
                s.libraries.follow_item(&EditedItem { library: from.clone(), item }, there);
            }
        }
    }
    let items: Vec<Value> = got.iter().map(|x| json!({ "kind": x.r.kind, "item": x.r.item, "name": x.name, "existing": x.existing })).collect();
    Ok(json!({ "library": from, "to": to, "items": items }))
}

fn rename_item(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "library.renameItem";
    let (id, kind, item) = item_param(s, p, C)?;
    let name = match p.get("name") {
        None | Some(Value::Null) => return Err(bad(C, "missing `name`")),
        Some(Value::String(n)) => n.trim().to_string(),
        Some(_) => return Err(bad(C, "`name` must be a string")),
    };
    if name.is_empty() {
        return Err(bad(C, "missing `name`"));
    }
    check_name(&name, C)?;
    let kind = kind.item_kind();
    // Whether an item of the kind has the new name: item `r` itself, or another one.
    let named =
        |lib: &Library, r: &ItemRef, itself: bool| lib.items().any(|(k, key, shown)| k == r.kind && shown == name && (key == r.item) == itself);
    let shown = s.libraries.get(&id).and_then(|lib| lib.item_ref(kind, item).filter(|r| named(lib, r, true)));
    let (r, read) = match shown {
        // Keeping the same name writes nothing, so the file can be unreadable.
        Some(r) if s.libraries.file_of(&id).is_err() => (r, false),
        _ => {
            let (mut refs, read) = items_to_change(s, &id, &[(kind, item)], C)?;
            (refs.pop().ok_or_else(|| bad(C, format!("the library has no item `{item}`")))?, read)
        }
    };
    let key = if r.kind == ItemKind::Graphic { r.item.clone() } else { name.clone() };
    let out = json!({ "library": id, "kind": str_param(p, "kind"), "item": key, "name": name });
    if s.libraries.get(&id).is_some_and(|lib| named(lib, &r, true)) {
        return Ok(out);
    }
    change_read(s, &id, read, |lib| {
        if named(lib, &r, false) {
            return Err(bad(C, format!("the library has another item of that kind named `{name}`")));
        }
        lib.rename_item(&r, &name);
        Ok(())
    })?;
    if r.kind == ItemKind::Text {
        s.libraries.follow_rename(&id, &r, &name);
    }
    Ok(out)
}

fn add_to_char_styles(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "library.addToCharacterStyles";
    // A replay (the journal) carries what the style was, so it doesn't depend on the library.
    let data = match p.get("recorded").cloned() {
        Some(r) => r,
        None => {
            let id = library_id(s, p, C)?;
            let item = str_param(p, "item").ok_or_else(|| bad(C, "missing `item`"))?;
            let lib = s.libraries.get(&id).ok_or_else(|| bad(C, format!("no library `{id}`")))?;
            let t = lib.char_styles.iter().find(|t| t.def.name == item).ok_or_else(|| bad(C, format!("the library has no item `{item}`")))?;
            let data = recorded_style(t);
            s.note_journal("recorded", data.clone());
            data
        }
    };
    let name = data.get("name").and_then(Value::as_str).map(str::trim).filter(|n| !n.is_empty()).unwrap_or("Style").to_string();
    let mut attrs = data.get("attrs").and_then(Value::as_object).cloned().ok_or_else(|| bad(C, "the library item is damaged"))?;
    let (added, warnings) = relink_style(s, &data, &mut attrs, C)?;
    let doc = added.as_ref().unwrap_or(&s.doc()?.doc);
    // Compared in the form the document stores them in.
    let item = StyleAttrs { attrs, chars: Map::new() };
    let StyleAttrs { attrs, .. } = super::textstyles::stored_style_attrs(doc, false, &item).unwrap_or(item);
    // The document's style of that name when it is the same; else a new one, which isn't applied.
    let same = super::textstyles::style_attrs(doc, false, &name).is_some_and(|a| super::textstyles::same_style(false, &a, &attrs));
    let style = if same { name } else { free_style_name(doc, false, &name) };
    if !same || added.is_some() {
        super::variablecmds::settle_typing(s)?;
        in_one_step(s, |s| {
            // The document's own style of that name gets back a pattern the document no longer holds.
            if let Some(added) = added {
                add_patterns(s, added)?;
            }
            if !same {
                s.execute("charStyle.new", &json!({ "name": style, "attrs": attrs }))?;
            }
            Ok(())
        })?;
    }
    let mut out = json!({ "style": style, "existing": same });
    Imported::warn(&warnings, &mut out);
    Ok(out)
}

/// Library style `t` as the journal records it: `{name, attrs, charAttrs?, data?}`.
fn recorded_style(t: &LibraryStyle) -> Value {
    let mut data = json!({ "name": t.def.name, "attrs": t.def.attrs });
    if !t.def.char_attrs.is_empty() {
        data["charAttrs"] = json!(t.def.char_attrs);
    }
    if !t.data.is_empty() {
        data["data"] = json!(t.data);
    }
    data
}

/// Relink `attrs`, the character attributes of library style `item` ([`recorded_style`]), to
/// the active document: colors as [`unlink_missing_swatches`] does, and patterns as
/// [`import_patterns`](super::clipboard::resources::import_patterns) does (the same pattern there is
/// used, any other comes in under a free name with what its art uses) → that document with the
/// patterns it lacked, or `None` when it lacked none, and the warnings of the read and the import.
fn relink_style(s: &mut Session, item: &Value, attrs: &mut Map<String, Value>, cmd: &str) -> Result<(Option<Document>, Vec<String>)> {
    let Some(data) = str_param(item, "data").filter(|d| !d.is_empty()) else {
        unlink_missing_swatches(&s.doc()?.doc, attrs);
        return Ok((None, vec![]));
    };
    let (src, mut warnings) = style_patterns(data).ok_or_else(|| bad(cmd, "the library item is damaged"))?;
    // The typing `s.edit` would settle first is settled now, so the document [`add_patterns`]
    // installs has it.
    if !s.previewing && super::typing_in_progress(s) {
        super::settle_interaction(s)?;
    }
    let doc = &s.doc()?.doc;
    let mut with: vectorcraft_doc::Document = (**doc).clone();
    warnings.extend(super::clipboard::resources::import_patterns(&src, &mut with, attrs)?);
    // After the import: a link to a swatch the patterns bring stays, now and when the style is used
    // again.
    unlink_missing_swatches(&with, attrs);
    Ok(((with != **doc).then_some(with), warnings))
}

/// The document [`LibraryStyle::data`] holds, and the warnings of reading it.
fn style_patterns(data: &str) -> Option<(vectorcraft_doc::Document, Vec<String>)> {
    let file = vectorcraft_format::base64_decode(data).and_then(|bytes| vectorcraft_format::load_file(&bytes).ok())?;
    Some((file.doc, file.depth_notes))
}

/// Whether the patterns that style attributes `attrs` paint with are the same in the
/// [`LibraryStyle::data`] `old` and `new`, whatever ids their art has.
fn same_style_patterns(attrs: &Map<String, Value>, old: &str, new: &str) -> bool {
    if old == new {
        return true;
    }
    let (Some((old, _)), Some((new, _))) = (style_patterns(old), style_patterns(new)) else { return false };
    let mut painted = ["fill", "stroke"].iter().filter_map(|k| super::textstyles::attr_pattern(attrs, k));
    painted.all(|n| super::patternlib::holds_pattern_as(&new, &old, &n, &n))
}

/// Make the active document `with`, which is it with the patterns of a library style added.
fn add_patterns(s: &mut Session, with: vectorcraft_doc::Document) -> Result<()> {
    s.edit("Add to Swatches", |d, _| {
        *d = with;
        Ok(())
    })
}

/// Color group `colorGroup` of the document as a library color theme named after it: each swatch's
/// name and color, a spot swatch and a tint of one kept as [`spot_color`] keeps a library color, and
/// a tint of Registration as a tint of an ink of that name. The group must hold 1 to [`THEME_SIZE`]
/// swatches.
fn theme_of(s: &Session, p: &Value, cmd: &str) -> Result<LibraryTheme> {
    let name = super::text_param(p, "colorGroup", cmd)?.ok_or_else(|| bad(cmd, "missing `colorGroup`"))?;
    let doc = &s.doc()?.doc;
    let group = doc.swatch_groups.iter().find(|g| g.name == name).ok_or_else(|| bad(cmd, format!("no color group `{name}`")))?;
    let count = group.swatches.len();
    if !(1..=THEME_SIZE).contains(&count) {
        return Err(bad(cmd, format!("a color theme holds 1 to {THEME_SIZE} colors, and the color group `{name}` has {count}")));
    }
    let colors = group
        .swatches
        .iter()
        .map(|w| {
            let color = w.paint.color().ok_or_else(|| bad(cmd, format!("`{}` is not a solid color", w.name)))?;
            let (ink, tint) = w.tint_of().map_or((w.name.as_str(), 1.0), |(base, tint)| (base, tint));
            if ink == REGISTRATION {
                return Ok(LibraryColor { name: w.name.clone(), color, spot: Some(ink.to_string()), tint });
            }
            let c = spot_color(s, NewColor { name: String::new(), color, spot: None, tint: 1.0 }, Some(ink.to_string()), tint);
            Ok(LibraryColor { name: w.name.clone(), color: c.color, spot: c.spot, tint: c.tint })
        })
        .collect::<Result<Vec<_>>>()?;
    let name = if name.trim().is_empty() { DEFAULT_THEME.to_string() } else { name.to_string() };
    let mut theme = LibraryTheme { name, colors };
    if !clean_theme(&mut theme) {
        return Err(bad(cmd, format!("the color group `{}` has a damaged color", theme.name)));
    }
    Ok(theme)
}

fn add_to_swatches(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "library.addToSwatches";
    let damaged = || bad(C, "the library item is damaged");
    // A replay (the journal) carries what the theme was, so it doesn't depend on the library.
    let mut theme = match p.get("recorded").cloned() {
        Some(r) => serde_json::from_value::<LibraryTheme>(r).map_err(|_| damaged())?,
        None => {
            let id = library_id(s, p, C)?;
            let item = str_param(p, "item").ok_or_else(|| bad(C, "missing `item`"))?;
            let lib = s.libraries.get(&id).ok_or_else(|| bad(C, format!("no library `{id}`")))?;
            let theme = lib.color_themes.iter().find(|t| t.name == item).ok_or_else(|| bad(C, format!("the library has no item `{item}`")))?;
            let theme = theme.clone();
            s.note_journal("recorded", json!(theme));
            theme
        }
    };
    if !clean_theme(&mut theme) {
        return Err(damaged());
    }
    let (group, swatches, inks) = s.edit("Add to Swatches", |d, _| {
        let mut free = d.free_swatch_names();
        // Each ink of the theme: its name in the document, and the full-strength color of the theme
        // that becomes its swatch (the one named after the ink, else the first). The inks take
        // their names before the group and the other colors do, since a plate prints under its
        // ink's name.
        let mut inks: Vec<(&str, Color, String, Option<usize>)> = vec![];
        let mut added = vec![];
        // An ink that keeps its name goes first, so that no numbered ink takes that name. One is
        // numbered when the document has its name, or the theme has it before in another color.
        let mut spots: Vec<(bool, &str, &LibraryColor)> = vec![];
        for c in &theme.colors {
            if let Some(ink) = c.spot.as_deref() {
                let repeated = spots.iter().any(|(_, n, o)| *n == ink && o.color != c.color);
                spots.push((repeated || d.swatch_name_taken(ink), ink, c));
            }
        }
        spots.sort_by_key(|(numbered, ..)| *numbered);
        for (numbered, ink, c) in spots {
            if inks.iter().any(|(n, color, ..)| *n == ink && *color == c.color) {
                continue;
            }
            if let Some(have) = ink_in(d, ink, c.color, numbered, &theme) {
                inks.push((ink, c.color, have, None));
                continue;
            }
            let name = free.take(ink);
            let full = |o: &LibraryColor| o.spot.as_deref() == Some(ink) && o.color == c.color && is_full_tint(&o.tint);
            let full = theme.colors.iter().position(|o| full(o) && o.name == ink).or_else(|| theme.colors.iter().position(full));
            if full.is_none() {
                // The theme holds only tints of the ink, which need its swatch: it goes in ungrouped.
                d.swatches.push(spot_swatch(name.clone(), c.color));
                added.push(name.clone());
            }
            inks.push((ink, c.color, name, full));
        }
        let base = theme.name.trim();
        let group = free.take(if base.is_empty() { DEFAULT_THEME } else { base });
        let mut swatches = Vec::with_capacity(theme.colors.len());
        for (i, c) in theme.colors.iter().enumerate() {
            let ink = inks.iter().find(|(n, color, ..)| Some(*n) == c.spot.as_deref() && *color == c.color);
            swatches.push(match ink {
                None => {
                    let name = free.take(if c.name.trim().is_empty() { "Color" } else { &c.name });
                    Swatch { name, paint: Paint::solid(c.color), global: false, spot: false }
                }
                Some((_, _, name, own)) if *own == Some(i) => spot_swatch(name.clone(), c.color),
                // A tint links to the ink's swatch; so does the full ink when that swatch is
                // outside the group, which keeps one plate for the ink.
                Some((ink, _, name, _)) => {
                    let percent = vectorcraft_color::tint_percent(c.tint);
                    let named_by_ink = c.name.trim().is_empty() || c.name == *ink || c.name == format!("{ink} {percent}%");
                    let label = if named_by_ink { format!("{name} {percent}%") } else { c.name.clone() };
                    let color = d.linked_color(c.color, true).tinted(c.tint);
                    Swatch {
                        name: free.take(&label),
                        paint: Paint::Solid { color, swatch: Some(name.clone()), tint: c.tint },
                        global: false,
                        spot: false,
                    }
                }
            });
        }
        let names: Vec<String> = swatches.iter().map(|w| w.name.clone()).collect();
        d.swatch_groups.push(SwatchGroup { name: group.clone(), swatches });
        Ok((group, names, added))
    })?;
    Ok(json!({ "group": group, "swatches": swatches, "inks": inks }))
}

/// The spot swatch of ink `name`, `color` its full-strength color.
fn spot_swatch(name: String, color: Color) -> Swatch {
    Swatch { name, paint: Paint::solid(color), global: true, spot: true }
}

/// The name of the document's swatch of ink `ink` of `theme` with full-strength color `color`: the
/// spot swatch of that name, else, when the ink is `numbered` because the document or another color
/// of the theme has the name, a numbered copy of it ("Ink 2") that is not another ink of the theme.
/// Registration is in every document.
fn ink_in(d: &vectorcraft_doc::Document, ink: &str, color: Color, numbered: bool, theme: &LibraryTheme) -> Option<String> {
    let same = |w: &&Swatch| w.spot && w.tint_of().is_none() && w.paint.color() == Some(color);
    if ink == REGISTRATION || d.swatch(ink).as_ref().is_some_and(same) {
        return Some(ink.to_string());
    }
    if !numbered {
        return None;
    }
    let copy =
        |name: &str| name.strip_prefix(ink).and_then(|n| n.strip_prefix(' ')).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    let other = |name: &str| theme.colors.iter().any(|c| c.spot.as_deref() == Some(name));
    d.swatches_iter().filter(|w| copy(&w.name) && !other(&w.name)).find(same).map(|w| w.name.clone())
}

/// Unlink the `fill` and `stroke` colors (solid, and each gradient stop) of a library style's
/// character attributes
/// from swatches that are not global or spot swatches of `doc`: an unlinked color keeps the color
/// it shows at full tint, and an unlinked stop has no process plates, as [`clean_gradient`] keeps
/// a library gradient's stops. A link to a
/// global or spot swatch `doc` has stays, and takes that swatch's color.
fn unlink_missing_swatches(doc: &vectorcraft_doc::Document, attrs: &mut Map<String, Value>) {
    let keep = |name: &str| doc.global_color(name).is_some();
    for key in ["fill", "stroke"] {
        let Some(mut paint) = attrs.get(key).and_then(|v| serde_json::from_value::<Paint>(v.clone()).ok()) else { continue };
        // `map_links` gives an unlinked color full tint, and an unlinked stop no process plates.
        let changed = paint.map_links(&mut |_, swatch, _| swatch.take_if(|n| !keep(n.as_str())).is_some());
        if changed && let Ok(v) = serde_json::to_value(&paint) {
            attrs.insert(key.to_string(), v);
        }
    }
}

/// The `name` that `p` gives command `cmd`, trimmed and clipped, or `None` when it is left out or blank.
fn name_param(p: &Value, cmd: &str) -> Result<Option<String>> {
    Ok(super::trimmed_param(p, "name", cmd)?.map(|name| {
        let mut name = name.to_string();
        clip(&mut name);
        name
    }))
}

/// An error of command `cmd` when `name`, the new name of a library or an item, has more than [`MAX_NAME`] characters.
fn check_name(name: &str, cmd: &str) -> Result<()> {
    if name.chars().count() > MAX_NAME {
        let (label, max) = ("`name`", MAX_NAME);
        return Err(bad(cmd, format!("{label} must be at most {max} characters")));
    }
    Ok(())
}

/// `p`'s `group`.
fn group_param<'a>(p: &'a Value, cmd: &str) -> Result<&'a str> {
    str_param(p, "group").ok_or_else(|| bad(cmd, "missing `group`"))
}

/// Group `name` of `lib`: its index.
fn group_at(lib: &Library, name: &str, cmd: &str) -> Result<usize> {
    lib.group_position(name).ok_or_else(|| bad(cmd, format!("the library has no group `{name}`")))
}

/// `p`'s `items`, each a kind and an item (a graphic by id or name); none when `p` has no list.
fn items_param<'a>(p: &'a Value, cmd: &str) -> Result<Vec<(ItemKind, &'a str)>> {
    match p.get("items") {
        None | Some(Value::Null) => Ok(vec![]),
        // A list may hold every item of a library, of whichever kinds.
        Some(Value::Array(items)) if items.len() <= KINDS_OF_ITEM * MAX_ITEMS => items
            .iter()
            .map(|v| Ok((Kind::of(v, cmd)?.item_kind(), str_param(v, "item").ok_or_else(|| bad(cmd, "each of `items` is {kind, item}"))?)))
            .collect(),
        Some(_) => Err(bad(cmd, "`items` is a list of {kind, item}")),
    }
}

/// The items `p` names: its `items`, else the one its `kind` and `item` give.
fn item_or_items<'a>(p: &'a Value, cmd: &str) -> Result<Vec<(ItemKind, &'a str)>> {
    if p.get("items").is_none_or(Value::is_null) {
        let kind = Kind::of(p, cmd)?.item_kind();
        let item = str_param(p, "item").ok_or_else(|| bad(cmd, "missing `item`"))?;
        return Ok(vec![(kind, item)]);
    }
    if ["kind", "item"].iter().any(|key| p.get(key).is_some_and(|value| !value.is_null())) {
        return Err(bad(cmd, "give `kind` and `item`, or `items`, not both"));
    }
    let items = items_param(p, cmd)?;
    if items.is_empty() { Err(bad(cmd, "`items` is empty")) } else { Ok(items) }
}

fn create_group(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "library.createGroup";
    let id = library_id(s, p, C)?;
    let base = name_param(p, C)?.unwrap_or_else(|| "Group".to_string());
    let wanted = items_param(p, C)?;
    let name = change_items(s, &id, &wanted, C, |lib, items| {
        if lib.groups.len() >= MAX_GROUPS {
            return Err(bad(C, format!("the library holds {MAX_GROUPS} groups already")));
        }
        let name = unique(&base, |n| lib.group_position(n).is_some());
        for r in &items {
            lib.ungroup(r);
        }
        lib.groups.push(LibraryGroup { name: name.clone(), items });
        Ok(name)
    })?;
    Ok(json!({ "library": id, "group": name }))
}

fn rename_group(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "library.renameGroup";
    let id = library_id(s, p, C)?;
    let group = group_param(p, C)?;
    let name = name_param(p, C)?.ok_or_else(|| bad(C, "missing `name`"))?;
    change(s, &id, |lib| {
        let i = group_at(lib, group, C)?;
        if lib.group_position(&name).is_some_and(|j| j != i) {
            return Err(bad(C, format!("the library has a group `{name}` already")));
        }
        if let Some(g) = lib.groups.get_mut(i) {
            g.name.clone_from(&name);
        }
        Ok(())
    })?;
    Ok(json!({ "library": id, "group": name }))
}

fn delete_group(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "library.deleteGroup";
    let id = library_id(s, p, C)?;
    let group = group_param(p, C)?;
    let ungrouped = change(s, &id, |lib| {
        let i = group_at(lib, group, C)?;
        Ok(if i < lib.groups.len() { lib.groups.remove(i).items.len() } else { 0 })
    })?;
    Ok(json!({ "library": id, "ungrouped": ungrouped }))
}

fn move_item(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "library.moveItem";
    let id = library_id(s, p, C)?;
    let wanted = item_or_items(p, C)?;
    let place = Placement::of(p, C)?;
    let (refs, to) = change_items(s, &id, &wanted, C, |lib, refs| {
        let to = place.apply_all(lib, &refs, C)?;
        Ok((refs, to))
    })?;
    // One item answers as it was asked for, `items` with their list.
    Ok(match (refs.as_slice(), str_param(p, "item")) {
        ([r], Some(_)) => json!({ "library": id, "kind": str_param(p, "kind"), "item": r.item, "group": to }),
        _ => json!({ "library": id, "items": refs, "group": to }),
    })
}

/// Where `library.add` and `library.moveItem` put an item: its `group` (none: out of any), and
/// the item of its kind it goes `before` or `after`.
struct Placement<'a> {
    group: Option<&'a str>,
    next_to: Option<(&'a str, bool)>,
}

impl<'a> Placement<'a> {
    fn of(p: &'a Value, cmd: &str) -> Result<Self> {
        let next_to = match (key_param(p, "before", cmd)?, key_param(p, "after", cmd)?) {
            (Some(_), Some(_)) => return Err(bad(cmd, "give `before` or `after`, not both")),
            (Some(b), None) => Some((b, false)),
            (None, Some(a)) => Some((a, true)),
            (None, None) => None,
        };
        Ok(Self { group: key_param(p, "group", cmd)?, next_to })
    }

    /// Put item `r` of `lib` where this says ([`Library::put`]) → its group's name.
    fn apply(&self, lib: &mut Library, r: ItemRef, cmd: &str) -> Result<Option<String>> {
        let at = self.group.map(|g| group_at(lib, g, cmd)).transpose()?;
        let next_to = self
            .next_to
            .map(|(other, after)| {
                lib.item_ref(r.kind, other).map(|o| (o, after)).ok_or_else(|| bad(cmd, format!("the library has no item `{other}`")))
            })
            .transpose()?;
        Ok(lib.put(r, at, next_to.as_ref()))
    }

    /// Put the items `refs` of `lib` where this says, in their order: `before` or `after` puts the
    /// first there and each other after the one before it, so they are of one kind → their group.
    fn apply_all(&self, lib: &mut Library, refs: &[ItemRef], cmd: &str) -> Result<Option<String>> {
        let Some((first, rest)) = refs.split_first() else { return Ok(None) };
        if self.next_to.is_some() && rest.iter().any(|r| r.kind != first.kind) {
            return Err(bad(cmd, "`before` and `after` take items of one kind"));
        }
        let to = self.apply(lib, first.clone(), cmd)?;
        let at = self.group.map(|g| group_at(lib, g, cmd)).transpose()?;
        if self.next_to.is_some() {
            let mut last = first;
            for r in rest {
                lib.place_next_to(r, last, true);
                last = r;
            }
        }
        // The others leave their groups in one pass, and follow the first one into its group.
        let moving: HashSet<(ItemKind, &str)> = rest.iter().map(|r| (r.kind, r.item.as_str())).collect();
        for g in &mut lib.groups {
            g.items.retain(|r| !moving.contains(&(r.kind, r.item.as_str())));
        }
        if let Some(g) = at.and_then(|i| lib.groups.get_mut(i)) {
            let i = g.items.iter().position(|r| r == first).map_or(g.items.len(), |i| i + 1);
            g.items.splice(i..i, rest.iter().cloned());
        }
        Ok(to)
    }
}

fn move_group(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "library.moveGroup";
    let id = library_id(s, p, C)?;
    let group = group_param(p, C)?;
    let to = index_opt(p, "to", C)?.ok_or_else(|| bad(C, "missing `to` (an index)"))?;
    let (name, at) = change(s, &id, |lib| {
        let i = group_at(lib, group, C)?;
        let g = lib.groups.remove(i);
        let at = to.min(lib.groups.len());
        let name = g.name.clone();
        lib.groups.insert(at, g);
        Ok((name, at))
    })?;
    Ok(json!({ "library": id, "group": name, "to": at }))
}

fn export(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "library.export";
    let id = library_id(s, p, C)?;
    let lib = s.libraries.get(&id).ok_or_else(|| bad(C, format!("no library `{id}`")))?;
    // The files of its linked graphics stay here.
    let mut lib = std::borrow::Cow::Borrowed(lib);
    if lib.graphics.iter().any(|g| !g.linked_files.is_empty()) {
        lib.to_mut().forget_links();
    }
    let text = file_text(&lib).map_err(|e| bad(C, e))?;
    let name = lib.name.clone();
    match super::text_or_null(p, "path", C)? {
        Some(path) => {
            super::fileio::write_data_file(s, path, text.as_bytes(), C)?;
            Ok(json!({ "path": path, "name": name }))
        }
        None => Ok(json!({ "data": text, "name": name })),
    }
}

fn import(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "library.import";
    let name = super::trimmed_param(p, "name", C)?;
    let too_big = || bad(C, library_read_refusal());
    let bytes: std::borrow::Cow<[u8]> = match (str_param(p, "path"), str_param(p, "data"), str_param(p, "dataBase64")) {
        (Some(path), ..) => {
            if super::fileio::file_stamp(path).is_some_and(|(len, _)| !fits(len)) {
                return Err(too_big());
            }
            super::fileio::read_file(path)?.into()
        }
        (None, Some(text), _) => text.as_bytes().into(),
        (None, None, Some(b64)) => {
            if !fits(vectorcraft_format::base64_decoded_len(b64)) {
                return Err(too_big());
            }
            vectorcraft_format::base64_decode(b64).ok_or_else(|| bad(C, "bad dataBase64"))?.into()
        }
        _ => return Err(bad(C, "give `path`, `data` or `dataBase64`")),
    };
    if !parses(&bytes) {
        return Err(too_big());
    }
    let not_library = |e: String| bad(C, format!("not a library file: {e}"));
    let v: Value = serde_json::from_slice(&bytes).map_err(|e| not_library(e.to_string()))?;
    drop(bytes);
    // A library names itself; another file of ours (swatches, styles) says what it is.
    if !v.get("name").is_some_and(Value::is_string) || v.get("format").is_some_and(|f| f.as_str() != Some(LIBRARY_EXT)) {
        return Err(not_library("it has no library name".into()));
    }
    let mut lib: Library = serde_json::from_value(v).map_err(|e| not_library(e.to_string()))?;
    lib.sanitize();
    lib.forget_links();
    let base = name.unwrap_or(lib.name.trim()).to_string();
    let base = if base.is_empty() { "Library".to_string() } else { base };
    let taken = |n: &str| s.libraries.all().iter().any(|(_, l)| l.name.to_lowercase() == n.to_lowercase());
    let suffixes = std::iter::once(String::new()).chain((2..).map(|n| format!(" ({n})")));
    lib.name = suffixes.map(|suffix| with_suffix(&base, &suffix)).find(|n| !taken(n)).unwrap_or(base);
    let mut r = json!({ "name": lib.name });
    if let (Some(o), Value::Object(c)) = (r.as_object_mut(), counts(&lib)) {
        o.extend(c);
    }
    r["id"] = json!(s.libraries.insert(lib)?);
    Ok(r)
}
