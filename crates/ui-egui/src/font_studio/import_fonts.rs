//! Import Fonts of Create Font: the fonts added from the file dialog and from drops, and one grid with the glyphs of all of
//! them. Import makes one new drawing with the chosen glyphs.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use craft::behavior::{EditEvent, IconId, Selection};
use craft::theme::TypeRole;
use craft::theme::variant::Variant;
use craft::ui::buttons::{FILLED, IconButton, SplitButton};
use craft::ui::contract::{ActivateOn, CollectionEvent, FieldLayout, ReorderRule, SpaceAction};
use craft::ui::display::{Elide, EmptyFace, Shade};
use craft::ui::layout_components::Grid;
use craft::ui::list::{List, RowEvent, ThumbAspect, ThumbPoints, ThumbSize, ToggleState, TrailingFace, TrailingPart};
use craft::ui::primitives::{
    ContentPainterCx, IconSpec, LoadFailure, LoadedPicture, Priority, Revision, ThumbPaint, ThumbRender, ThumbRequest, ThumbSource, ThumbnailOptions,
    Thumbnails,
};
use craft::ui::runtime::drag::{OsFile, OsFiles};
use craft::ui::runtime::env::Env;
use craft::ui::sections::DropAction;
use craft::ui::tile_grid::{CaptionPlace, ColumnRule, Tile, TileGrid, TileGroup, TilePartEvent};
use egui::emath::GuiRounding as _;
use serde_json::{Map, Value, json};
use vectorcraft_engine::file_access::ScopeHandle;
use vectorcraft_engine::font_export::{MAX_FONT_IMPORT_BYTES, MAX_IMPORT_BYTES, MAX_IMPORT_SOURCES};
use vectorcraft_engine::{EngineError, FontGlyph, FontNames, FontOutlineBrowse, FontOutlineCoverage, FontOutlineScan};

use super::letter_grid::LETTER;
use super::*;
use crate::place::{FontDrop, FontRow};

/// The extensions of the files the dialog offers and a drop takes.
const FORMATS: [&str; 7] = ["ttf", "otf", "woff", "woff2", "ttc", "otc", "ufoz"];

/// The rows of fonts that show before their list scrolls, and the fewest and the most rows of glyphs.
const FONT_ROWS: u16 = 5;
const GLYPH_ROWS: std::ops::RangeInclusive<u16> = 3..=6;

/// The faces of a collection that show before their list scrolls.
const FACE_ROWS: usize = 6;

/// The columns of a line with a control at its end.
pub(super) const LINE: [ColumnWidth; 2] = [ColumnWidth::fill(1.0), ColumnWidth::Content];

/// The store of the pictures of the glyphs.
const STORE: &str = "create-font-import";

/// Why a font whose job was lost has no glyphs.
const UNREAD: &str = tl_later!("The font could not be read.");

/// Why an import with a chosen glyph must wait for its font.
const READING_CHOSEN: &str = tl_later!("Wait for the fonts of the selected glyphs to finish reading.");

/// Why no more fonts can be added.
const TOO_MANY: &str = tl_later!("Import at most 64 fonts at once.");

/// Why a font over the limit for one file is not read.
const TOO_LARGE: &str = tl_later!("Choose a font file of at most 32 MiB.");

/// Why a font that does not fit beside the others is not kept.
const TOO_LARGE_TOGETHER: &str = tl_later!("The fonts are larger than 256 MiB together. Remove one and add this one again.");

/// The files that an import may read again: what a person picked, or the automation roots of the request that did.
#[derive(Clone, Debug)]
struct Access {
    scope: ScopeHandle,
    automated: bool,
}

impl Access {
    fn now(app: &VectorcraftApp) -> Self {
        Self { scope: ScopeHandle::capture(), automated: app.automation_asked() }
    }
}

/// A font still to read.
#[derive(Clone)]
enum Unread {
    Path(String),
    Bytes(Arc<Vec<u8>>),
    /// A face of a collection that was read.
    Face(FontOutlineBrowse, u32),
    /// A face whose glyphs are looked for in steps.
    Rest(FontOutlineBrowse, u32, FontOutlineScan),
}

/// A font that can give glyphs.
#[derive(Clone, Debug)]
struct Font {
    font: FontOutlineBrowse,
    face: u32,
    names: FontNames,
    coverage: FontOutlineCoverage,
}

#[derive(Clone)]
enum State {
    /// The browser still reads a dropped file of this many bytes.
    Arriving(usize),
    Waiting(Unread),
    /// A job reads the font, which has this many bytes in memory.
    Reading(usize),
    Failed(String),
    Ready(Font),
}

/// A row of the list of fonts.
#[derive(Clone)]
struct Added {
    id: u64,
    /// The name of its file or folder.
    file: String,
    path: Option<String>,
    /// The collection it is a face of, with the face.
    face: Option<(u64, u32)>,
    access: Access,
    state: State,
    /// Whether the file was added before and is read another time.
    again: bool,
}

/// A collection file whose faces can be added.
#[derive(Clone)]
struct Collection {
    id: u64,
    file: String,
    path: Option<String>,
    access: Access,
    font: FontOutlineBrowse,
}

impl Collection {
    /// Labels a face by name, with its number when another selectable face has the same name.
    fn face_title(&self, index: u32, lang: crate::i18n::Lang) -> Option<String> {
        let faces = self.font.faces()?;
        let face = faces.get(index as usize)?;
        let family = face.family.as_deref().unwrap_or_else(|| crate::i18n::tr(lang, "Unknown family"));
        let name = face.style.as_ref().map_or_else(|| family.to_owned(), |style| format!("{family} {style}"));
        let duplicate =
            faces.iter().any(|other| other.index != index && other.sfnt_format.is_some() && other.family == face.family && other.style == face.style);
        if duplicate {
            let number = (index + 1).to_string();
            return Some(crate::i18n::fmt(crate::i18n::tr(lang, "{name} (Face {number})"), &[("name", &name), ("number", &number)]));
        }
        Some(name)
    }
}

/// A glyph of the grid and the fonts that have it, by their place in the list.
#[derive(Clone, Debug, PartialEq)]
struct Cell {
    glyph: FontGlyph,
    fonts: Vec<u64>,
}

/// The font that is being read, by its id. The ticket tells it from a font of an earlier import.
type Running = (u64, Arc<()>);

/// An open Import Fonts.
#[derive(Clone, Default)]
pub(crate) struct Import {
    added: Vec<Added>,
    collections: Vec<Collection>,
    running: Option<Running>,
    /// The glyphs of all fonts: the characters in code-point order, then the glyphs with a name only.
    cells: Arc<Vec<Cell>>,
    find: String,
    /// The places in `cells` of the glyphs that `find` finds.
    found: Arc<Vec<usize>>,
    chosen: BTreeSet<FontGlyph>,
    /// The fonts picked for glyphs that more than one font has.
    picked: BTreeMap<FontGlyph, u64>,
    /// The glyph whose font shows below the grid.
    selected: Option<FontGlyph>,
    /// Whether a glyph was left out because the import is full.
    full: bool,
    heights: Heights,
}

/// What the last frame measured.
#[derive(Clone, Copy, Debug, Default)]
struct Heights {
    /// The title and Add Fonts.
    title: f32,
    /// The error, the count and the buttons.
    foot: f32,
    /// The rows of glyphs that show before the grid scrolls; `None` before the first measure.
    rows: Option<u16>,
}

impl Heights {
    fn rows(self) -> u16 {
        self.rows.unwrap_or(*GLYPH_ROWS.end())
    }
}

/// The rows of `row` points each that a grid shows in `room` points.
fn grid_rows(room: f32, row: f32) -> u16 {
    ((room / row.max(1.)) as u16).clamp(*GLYPH_ROWS.start(), *GLYPH_ROWS.end())
}

impl std::fmt::Debug for Import {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let fonts: Vec<_> = self.added.iter().map(|added| &added.file).collect();
        f.debug_struct("Import").field("fonts", &fonts).field("chosen", &self.chosen).finish_non_exhaustive()
    }
}

/// What a frame of the view asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Asked {
    Import,
    Cancel,
}

/// The key of a tile or a heading in the grid.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Key {
    Glyph(FontGlyph),
    Characters,
    Named,
}

impl Added {
    fn font(&self) -> Option<&Font> {
        if let State::Ready(font) = &self.state { Some(font) } else { None }
    }

    /// The name of the font, or of its file until it is read.
    fn title(&self) -> String {
        let Some(FontNames { family, style, .. }) = self.font().map(|font| &font.names) else { return self.file.clone() };
        match (family.as_deref(), style.as_deref()) {
            (Some(family), Some(style)) => format!("{family} {style}"),
            (Some(family), None) => family.to_owned(),
            (None, _) => self.file.clone(),
        }
    }

    /// The bytes of its file, from the moment the browser starts to read it, and the expanded size of a compressed font
    /// that was read. A face has none of its own, since its collection has them.
    fn size(&self) -> usize {
        match &self.state {
            _ if self.face.is_some() => 0,
            State::Arriving(size) | State::Reading(size) => *size,
            State::Waiting(Unread::Bytes(bytes)) => bytes.len(),
            State::Waiting(Unread::Face(font, _) | Unread::Rest(font, ..)) => font.size(),
            State::Ready(font) => font.font.size(),
            State::Waiting(Unread::Path(_)) | State::Failed(_) => 0,
        }
    }
}

/// An id for a font or a collection that no other one of this run of the app has, also in a later import. The pictures of
/// the glyphs are stored by it.
fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Import {
    /// The name of `added` in the list, with its file where another font has the same name.
    fn title(&self, added: &Added, lang: crate::i18n::Lang) -> String {
        let label = |added: &Added| {
            added
                .face
                .and_then(|(id, index)| self.collections.iter().find(|collection| collection.id == id)?.face_title(index, lang))
                .unwrap_or_else(|| added.title())
        };
        let title = label(added);
        let same = |other: &Added| other.id != added.id && other.font().is_some() && label(other) == title;
        if added.font().is_some() && self.added.iter().any(same) { format!("{title} ({})", added.file) } else { title }
    }

    /// Collects the glyphs again after a change of the fonts or of their order. While a font is read again, the glyphs
    /// and choices stay, and the fonts of each glyph follow the list.
    fn collect(&mut self) {
        if self.added.iter().any(|added| added.again && matches!(added.state, State::Waiting(_) | State::Reading(_))) {
            let places: BTreeMap<u64, usize> = self.added.iter().enumerate().map(|(at, added)| (added.id, at)).collect();
            for cell in Arc::make_mut(&mut self.cells) {
                cell.fonts.retain(|id| places.contains_key(id));
                cell.fonts.sort_by_key(|id| places.get(id).copied());
            }
            self.picked.retain(|_, id| places.contains_key(id));
            return;
        }
        let fonts = || self.added.iter().filter_map(|added| Some((added.id, &added.font()?.coverage)));
        // The sort keeps the fonts of one glyph in the order of the list.
        let mut characters: Vec<(char, u64)> = fonts().flat_map(|(id, coverage)| coverage.characters.iter().map(move |ch| (*ch, id))).collect();
        characters.sort_by_key(|(ch, _)| *ch);
        let mut names: Vec<(&String, u64)> = fonts().flat_map(|(id, coverage)| coverage.glyphs.iter().map(move |name| (name, id))).collect();
        names.sort_by_key(|(name, _)| *name);
        let ids = |run: &[(char, u64)]| run.iter().map(|(_, id)| *id).collect();
        let mut cells: Vec<Cell> =
            characters.chunk_by(|a, b| a.0 == b.0).map(|run| Cell { glyph: FontGlyph::Character(run[0].0), fonts: ids(run) }).collect();
        let named = |run: &[(&String, u64)]| Cell { glyph: FontGlyph::Named(run[0].0.clone()), fonts: run.iter().map(|(_, id)| *id).collect() };
        cells.extend(names.chunk_by(|a, b| a.0 == b.0).map(named));
        self.cells = Arc::new(cells);
        let cells = self.cells.clone();
        self.chosen.retain(|glyph| cell(&cells, glyph).is_some());
        self.picked.retain(|glyph, font| cell(&cells, glyph).is_some_and(|cell| cell.fonts.contains(font)));
        self.selected = self.selected.take().filter(|glyph| cell(&cells, glyph).is_some());
        self.full &= self.chosen.len() >= MAX_IMPORT_GLYPHS;
        self.search();
    }

    fn search(&mut self) {
        let find = self.find.trim();
        self.found = Arc::new((0..self.cells.len()).filter(|at| finds(find, &self.cells[*at].glyph)).collect());
    }

    /// The font that gives the glyph of `cell`: the one picked for it, or the first in the list.
    fn giver(&self, cell: &Cell) -> Option<&Added> {
        let id = self.picked.get(&cell.glyph).or(cell.fonts.first())?;
        self.added.iter().find(|added| added.id == *id)
    }

    /// Whether a chosen glyph has no ready giver.
    fn reading_chosen(&self) -> bool {
        self.chosen.iter().any(|glyph| cell(&self.cells, glyph).and_then(|cell| self.giver(cell)).and_then(Added::font).is_none())
    }

    /// Adds or removes `glyph`. One more than an import holds stays out, and the view says so.
    fn toggle(&mut self, glyph: &FontGlyph) {
        self.full = false;
        if !self.chosen.remove(glyph) {
            self.full = self.chosen.len() >= MAX_IMPORT_GLYPHS;
            if !self.full {
                self.chosen.insert(glyph.clone());
            }
        }
    }

    /// Chooses the glyphs that the search shows, up to the most an import holds.
    fn select_all(&mut self) {
        for at in self.found.iter() {
            let glyph = &self.cells[*at].glyph;
            if self.chosen.contains(glyph) {
                continue;
            }
            if self.chosen.len() >= MAX_IMPORT_GLYPHS {
                self.full = true;
                return;
            }
            self.chosen.insert(glyph.clone());
        }
        self.full = false;
    }

    fn remove(&mut self, id: u64) {
        self.added.retain(|added| added.id != id);
        if self.running.as_ref().is_some_and(|(running, _)| *running == id) {
            self.running = None;
        }
        self.collect();
    }

    /// Moves the font `id` to the place `to` among the others.
    fn move_to(&mut self, id: u64, to: usize) {
        let Some(from) = self.added.iter().position(|added| added.id == id) else { return };
        let to = to.min(self.added.len() - 1);
        if from != to {
            let added = self.added.remove(from);
            self.added.insert(to, added);
            self.collect();
        }
    }

    /// Adds the face `index` of the collection `id` to the list, or takes it out.
    fn set_face(&mut self, id: u64, index: u32, on: bool) {
        let row = self.added.iter().find(|added| added.face == Some((id, index))).map(|added| added.id);
        match (row, on) {
            (Some(row), false) => self.remove(row),
            (None, true) if self.added.len() < MAX_IMPORT_SOURCES => {
                let Some(collection) = self.collections.iter().find(|collection| collection.id == id).cloned() else { return };
                let Collection { file, path, access, font, .. } = collection;
                let state = State::Waiting(Unread::Face(font, index));
                let added = Added { id: next_id(), file, path, face: Some((id, index)), access, state, again: false };
                self.added.push(added);
            }
            _ => {}
        }
    }

    /// Reads the file of the font at `at` in the list again. It gets a new id, since the pictures of its glyphs can
    /// change, and keeps the glyphs picked from it.
    fn read_again(&mut self, at: usize, unread: Unread, access: &Access) {
        let added = &mut self.added[at];
        if !matches!(added.state, State::Ready(_)) {
            return;
        }
        let old = std::mem::replace(&mut added.id, next_id());
        added.access = access.clone();
        added.state = State::Waiting(unread);
        added.again = true;
        for font in Arc::make_mut(&mut self.cells).iter_mut().flat_map(|cell| &mut cell.fonts).filter(|font| **font == old) {
            *font = added.id;
        }
        for font in self.picked.values_mut().filter(|font| **font == old) {
            *font = added.id;
        }
    }

    fn remove_collection(&mut self, id: u64) {
        self.collections.retain(|collection| collection.id != id);
        self.added.retain(|added| added.face.is_none_or(|(collection, _)| collection != id));
        self.collect();
    }

    /// The bytes of the files in memory and the expanded sizes of compressed fonts, counting each file once.
    fn size(&self) -> usize {
        self.added.iter().map(Added::size).chain(self.collections.iter().map(|collection| collection.font.size())).sum()
    }

    fn is_full(&self) -> bool {
        self.added.len() + self.collections.len() >= MAX_IMPORT_SOURCES
    }

    /// Adds a font to the end of the list. A file that is in the list is read again in its place. A file that could not be
    /// read moves to the end, as does a collection, whose faces are then chosen again. → its row, or `None` when the list
    /// is full.
    fn push(&mut self, file: String, state: State, access: Access) -> Option<u64> {
        let path = if let State::Waiting(Unread::Path(path)) = &state { Some(path.clone()) } else { None };
        if path.is_some() {
            self.added.retain(|added| added.path != path || !matches!(added.state, State::Failed(_)));
            if let Some(id) = self.collections.iter().find(|collection| collection.path == path).map(|collection| collection.id) {
                self.remove_collection(id);
            }
            if let Some(at) = self.added.iter().position(|added| added.path == path) {
                if let State::Waiting(unread) = state {
                    self.read_again(at, unread, &access);
                }
                return Some(self.added[at].id);
            }
        }
        if self.is_full() {
            return None;
        }
        let mut added = Added { id: next_id(), file, path, face: None, access, state, again: false };
        if added.size() > MAX_IMPORT_BYTES.saturating_sub(self.size()) {
            added.state = State::Failed(TOO_LARGE_TOGETHER.into());
        }
        let id = added.id;
        self.added.push(added);
        Some(id)
    }

    /// The dropped font `row` while the browser reads it.
    fn arriving(&mut self, row: u64) -> Option<&mut Added> {
        self.added.iter_mut().find(|added| added.id == row && matches!(added.state, State::Arriving(_)))
    }

    /// The options of the import command, and the access to the files of the fonts it reads.
    fn params(&self) -> (Value, Vec<(Option<String>, Access)>) {
        let mut chosen: BTreeMap<u64, (String, Vec<String>)> = BTreeMap::new();
        for glyph in &self.chosen {
            let Some(font) = cell(&self.cells, glyph).and_then(|cell| self.giver(cell)) else { continue };
            let (characters, names) = chosen.entry(font.id).or_default();
            match glyph {
                FontGlyph::Character(ch) => characters.push(*ch),
                FontGlyph::Named(name) => names.push(name.clone()),
            }
        }
        let used: Vec<_> = self.added.iter().filter_map(|added| Some((added, added.font()?, chosen.remove(&added.id)?))).collect();
        let entries = used.iter().enumerate().map(|(index, (added, font, (characters, names)))| {
            let same_file = used[..index].iter().position(|(_, earlier, _)| earlier.font.shares_file(&font.font));
            (font.font.import_source(font.face, characters, names, same_file), (added.path.clone(), added.access.clone()))
        });
        let (sources, access): (Vec<Map<String, Value>>, Vec<_>) = entries.unzip();
        let characters: String = self.chosen.iter().filter_map(|glyph| if let FontGlyph::Character(ch) = glyph { Some(*ch) } else { None }).collect();
        (json!({"sources": sources, "characters": characters}), access)
    }
}

/// The cell of `glyph` in `cells`, which are in order.
fn cell<'a>(cells: &'a [Cell], glyph: &FontGlyph) -> Option<&'a Cell> {
    cells.binary_search_by(|cell| cell.glyph.cmp(glyph)).ok().map(|at| &cells[at])
}

/// Whether the search text `find` finds `glyph`: by its character, the start of its `U+` code, or a part of its name.
fn finds(find: &str, glyph: &FontGlyph) -> bool {
    match glyph {
        _ if find.is_empty() => true,
        FontGlyph::Character(ch) => match find.strip_prefix("U+").or_else(|| find.strip_prefix("u+")) {
            Some(code) => format!("{:04X}", u32::from(*ch)).starts_with(&code.to_ascii_uppercase()),
            None => find.contains(*ch),
        },
        FontGlyph::Named(name) => name.contains(find),
    }
}

/// How a glyph is named in the grid: `A, U+0041`, or its own name.
fn glyph_name(glyph: &FontGlyph) -> String {
    match glyph {
        FontGlyph::Character(ch) => format!("{ch}, U+{:04X}", u32::from(*ch)),
        FontGlyph::Named(name) => name.clone(),
    }
}

/// Opens the dialog for font files, or for a UFO folder.
pub(super) fn pick(app: &mut VectorcraftApp, folder: bool) -> Result<(), String> {
    const NO_PICKER: &str = "No file picker is available.";
    if app.session.tool_editing() {
        return Err(EDITING.into());
    }
    if !file_asks::can(app, if folder { PickKind::Folder } else { PickKind::OpenMany }) {
        return Err(NO_PICKER.into());
    }
    let request = if folder {
        PickRequest::folder("font outlines")
    } else {
        let name = file_asks::filter_name(crate::i18n::current(), "Font");
        PickRequest::open_many("font outlines").filter(name, &FORMATS)
    };
    let ticket = Arc::new(());
    app.ui.font_import_pick = Some(ticket.clone());
    let pending = file_asks::ask_reading_at_most(app, request, MAX_FONT_IMPORT_BYTES, Owner::Free, move |app, picked| {
        // A dialog opened later, or a closed window, retires this one.
        if app.ui.font_import_pick.take_if(|current| Arc::ptr_eq(current, &ticket)).is_none() || !window_open(app) {
            return Ok(Value::Null);
        }
        let result = add_picked(app, picked);
        if let Err(error) = &result {
            clear_panel_error(app);
            set_import_error(app, Some(error.clone()));
        }
        result.map(|()| Value::Null)
    });
    if pending.is_null() {
        app.ui.font_import_pick = None;
        return Err(NO_PICKER.into());
    }
    Ok(())
}

const EDITING: &str = "Finish the current tool edit before working with the font.";

fn window_open(app: &VectorcraftApp) -> bool {
    app.ui.font_studio.as_ref().is_some_and(|studio| studio.open)
}

fn add_picked(app: &mut VectorcraftApp, picked: Picked) -> Result<(), String> {
    let fonts = match picked {
        // The browser picker refuses a file over the read limit before reading it, with its own English sentence.
        Picked::Failed(error) if error.starts_with(&format!("Choose a file no larger than {MAX_FONT_IMPORT_BYTES} bytes.")) => {
            return Err(TOO_LARGE.into());
        }
        Picked::Failed(error) => return Err(error),
        Picked::Paths(paths) => paths.iter().map(|path| at_path(path)).collect(),
        Picked::Contents(files) => files.into_iter().map(|(name, bytes)| (name, Unread::Bytes(Arc::new(bytes)))).collect(),
        _ => return Ok(()),
    };
    add(app, fonts);
    Ok(())
}

fn at_path(path: &std::path::Path) -> (String, Unread) {
    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
    (name, Unread::Path(path.to_string_lossy().into_owned()))
}

/// Takes the font files and folders that the OS drops on the part of the window `ui` shows.
pub(super) fn dropped(ui: &mut egui::Ui) -> Option<OsFiles> {
    let area = ui.max_rect().intersect(ui.clip_rect());
    // A hovered file can have no name yet.
    let target = DropAction::<OsFiles>::new(|files| files.files.iter().any(|file| file.name.is_empty() || is_font(&file.name)));
    target.id_salt("create-font-files").show_at(ui, area, |_, _| {}).output.dropped
}

fn is_font(name: &str) -> bool {
    let extension = std::path::Path::new(name).extension().and_then(|extension| extension.to_str());
    extension.is_some_and(|extension| FORMATS.iter().chain(&["ufo"]).any(|format| extension.eq_ignore_ascii_case(format)))
}

/// Adds what was dropped on the window.
pub(super) fn add_dropped(app: &mut VectorcraftApp, files: OsFiles) {
    app.canvas.windows.os_drop_viewport = None;
    // A file without a name has its first bytes to tell what it is.
    let font = |file: &OsFile| match (&file.path, &file.bytes) {
        _ if !file.name.is_empty() => is_font(&file.name),
        (Some(path), _) => is_font(&path.to_string_lossy()),
        (None, Some(bytes)) => matches!(bytes.get(..4), Some(b"\0\x01\0\0" | b"true" | b"OTTO" | b"ttcf" | b"wOFF" | b"wOF2")),
        (None, None) => true,
    };
    let read = |file: OsFile| match (file.path, file.bytes) {
        (Some(path), _) => Some(at_path(&path)),
        (None, Some(bytes)) => {
            let name = if file.name.is_empty() { "Font".into() } else { file.name };
            Some((name, Unread::Bytes(Arc::new(bytes.to_vec()))))
        }
        (None, None) => None,
    };
    let (fonts, others): (Vec<_>, Vec<_>) = files.files.into_iter().partition(font);
    if !fonts.is_empty() || others.is_empty() {
        add_files(app, fonts.into_iter().filter_map(read).collect());
    }
    if !others.is_empty() {
        crate::place::os_drop(app, others, crate::place::DropSpot::Elsewhere, false);
    }
}

/// Whether Create Font shows and adds a dropped file called `name` to its import.
pub(crate) fn takes(app: &VectorcraftApp, name: &str) -> bool {
    window_open(app) && is_font(name)
}

impl VectorcraftApp {
    /// Lists the font `name` of `size` bytes that a browser drops on Create Font, before the browser reads it. So the fonts
    /// keep the order of the drop, and their bytes count from the start. A font that is too large shows why instead.
    pub fn font_drop(&mut self, name: &str, size: f64) -> FontDrop {
        if !takes(self, name) {
            return FontDrop::Other;
        }
        if self.session.tool_editing() {
            clear_panel_error(self);
            set_import_error(self, Some(EDITING.into()));
            return FontDrop::Refused;
        }
        let state = if size > MAX_FONT_IMPORT_BYTES as f64 { State::Failed(TOO_LARGE.into()) } else { State::Arriving(size.ceil() as usize) };
        match add_row(self, name.to_owned(), state) {
            Some(row) if self.ui.font_import.as_mut().is_some_and(|import| import.arriving(row).is_some()) => FontDrop::Reads(FontRow(row)),
            _ => FontDrop::Refused,
        }
    }

    /// Shows that the browser could not read the dropped font `row`, whose bytes no longer count.
    pub fn font_unread(&mut self, row: FontRow) {
        arrived(self, row, None);
    }
}

/// Gives a dropped font the bytes that the browser read, or `None` when it could not read them. A font that was removed
/// from the list, or whose import ended, takes nothing.
pub(crate) fn arrived(app: &mut VectorcraftApp, FontRow(row): FontRow, bytes: Option<Vec<u8>>) {
    let Some(added) = app.ui.font_import.as_mut().and_then(|import| import.arriving(row)) else { return };
    added.state = bytes.map_or_else(|| State::Failed(UNREAD.into()), |bytes| State::Waiting(Unread::Bytes(Arc::new(bytes))));
    read_next(app);
}

/// Adds a file dropped beside the window.
pub(crate) fn add_file(app: &mut VectorcraftApp, name: String, path: Option<String>, bytes: Vec<u8>) {
    let unread = path.map_or_else(|| Unread::Bytes(Arc::new(bytes)), Unread::Path);
    add_files(app, vec![(name, unread)]);
}

fn add_files(app: &mut VectorcraftApp, fonts: Vec<(String, Unread)>) {
    let error = if app.session.tool_editing() {
        EDITING
    } else if fonts.is_empty() {
        tl_later!("The dropped files could not be read. Add them with Import Fonts.")
    } else {
        return add(app, fonts);
    };
    clear_panel_error(app);
    set_import_error(app, Some(error.into()));
}

/// Adds fonts to the list and starts to read them.
fn add(app: &mut VectorcraftApp, fonts: Vec<(String, Unread)>) {
    for (file, unread) in fonts {
        add_row(app, file, State::Waiting(unread));
    }
    read_next(app);
}

/// Adds a font to the list ([`Import::push`]), or shows that the list is full. → its row
fn add_row(app: &mut VectorcraftApp, file: String, state: State) -> Option<u64> {
    // The files of one drop come one after another, so the message stays while the list is full.
    let told = app.ui.font_import_error.as_deref() == Some(TOO_MANY);
    clear_panel_error(app);
    let access = Access::now(app);
    let import = app.ui.font_import.get_or_insert_default();
    let told = told && import.is_full();
    let row = import.push(file, state, access);
    if told || row.is_none() {
        set_import_error(app, Some(TOO_MANY.into()));
    }
    row
}

/// What reading a font found.
enum Read {
    Font(Font),
    /// One step of a font, and what is left to read.
    Step(Unread),
    Collection(FontOutlineBrowse),
}

/// Reads the first font that waits, on a job. The next one follows it, so that one file at a time is read, in the order of
/// the list. A font whose bytes the browser still reads holds back those after it.
pub(super) fn read_next(app: &mut VectorcraftApp) {
    let Some(import) = app.ui.font_import.as_mut().filter(|import| import.running.is_none()) else { return };
    let waits = |added: &&mut Added| matches!(added.state, State::Arriving(_) | State::Waiting(_));
    let Some(added) = import.added.iter_mut().find(waits) else { return };
    let size = added.size();
    if matches!(added.state, State::Arriving(_)) {
        return;
    }
    let State::Waiting(unread) = std::mem::replace(&mut added.state, State::Reading(size)) else { return };
    let running: Running = (added.id, Arc::new(()));
    let (file, access) = (added.file.clone(), added.access.clone());
    import.running = Some(running.clone());
    let lost = running.clone();
    let lost = Box::new(move |app: &mut VectorcraftApp| finish(app, &lost, Err(UNREAD.into())));
    access.scope.within_current().run(|| {
        crate::background::look_up(app, "vectorcraft-font-import", lost, move || {
            // A browser runs jobs between two frames, so each one reads a part.
            let read = read(file, unread, cfg!(target_arch = "wasm32"));
            Box::new(move |app: &mut VectorcraftApp| finish(app, &running, read))
        });
    });
    if let Some(ctx) = &app.ui_ctx {
        ctx.request_repaint();
    }
}

/// Reads a font, or only its next step when `in_steps`.
fn read(file: String, unread: Unread, in_steps: bool) -> Result<Read, String> {
    let message = |error: EngineError| match error {
        EngineError::BadParams { msg, .. } => msg,
        error => error.to_string(),
    };
    let (font, face, scan) = match unread {
        Unread::Path(path) => (FontOutlineBrowse::read(&json!({"path": path})).map_err(message)?, None, None),
        Unread::Bytes(bytes) => (FontOutlineBrowse::from_captured(file, Arc::unwrap_or_clone(bytes)).map_err(message)?, None, None),
        Unread::Face(font, face) => (font, Some(face), None),
        Unread::Rest(font, face, scan) => (font, Some(face), Some(scan)),
    };
    let face = match (face, font.faces()) {
        (Some(face), _) => face,
        (None, None) => 0,
        (None, Some(faces)) => {
            let mut supported = faces.iter().filter(|face| face.sfnt_format.is_some());
            match (supported.next(), supported.next()) {
                (None, _) => return Err(tl_later!("The font collection has no face with supported outlines.").into()),
                (Some(only), None) => only.index,
                _ => return Ok(Read::Collection(font)),
            }
        }
    };
    let mut scan = match scan {
        Some(scan) => scan,
        None => font.start_scan(face).map_err(message)?,
    };
    while !font.scan(face, &mut scan).map_err(message)? {
        if in_steps {
            return Ok(Read::Step(Unread::Rest(font, face, scan)));
        }
    }
    let coverage = scan.coverage();
    if coverage.characters.is_empty() && coverage.glyphs.is_empty() {
        return Err(tl_later!("The font has no glyph with an outline.").into());
    }
    let names = font.names(face);
    Ok(Read::Font(Font { font, face, names, coverage }))
}

/// Puts what a job read into the list, unless its font was removed or its import closed.
fn finish(app: &mut VectorcraftApp, (id, ticket): &Running, read: Result<Read, String>) {
    let Some(import) = &mut app.ui.font_import else { return };
    if import.running.take_if(|(_, running)| Arc::ptr_eq(running, ticket)).is_none() {
        return;
    }
    if let Some(at) = import.added.iter().position(|added| added.id == *id) {
        // The fonts that are not read yet leave the room to this one, since some of them may fail.
        let kept = import.added.iter().filter(|added| matches!(added.state, State::Ready(_) | State::Waiting(Unread::Rest(..)))).map(Added::size);
        let collections = import.collections.iter().map(|collection| collection.font.size());
        let room = MAX_IMPORT_BYTES.saturating_sub(kept.chain(collections).sum());
        let size = match &read {
            Ok(Read::Font(Font { font, .. }) | Read::Step(Unread::Rest(font, ..))) if import.added[at].face.is_none() => font.size(),
            Ok(Read::Collection(font)) => font.size(),
            _ => 0,
        };
        let step = matches!(read, Ok(Read::Step(_)));
        match read {
            _ if size > room => import.added[at].state = State::Failed(TOO_LARGE_TOGETHER.into()),
            Ok(Read::Font(font)) => import.added[at].state = State::Ready(font),
            Ok(Read::Step(rest)) => import.added[at].state = State::Waiting(rest),
            Ok(Read::Collection(font)) => {
                let Added { id, file, path, access, .. } = import.added.remove(at);
                import.collections.push(Collection { id, file, path, access, font });
            }
            Err(error) => import.added[at].state = State::Failed(error),
        }
        if !step {
            import.collect();
        }
    }
    read_next(app);
    if let Some(ctx) = &app.ui_ctx {
        ctx.request_repaint();
    }
}

/// Checks that each of `fonts` may still be read by whoever added it and by whoever imports it. The import compares the
/// contents with those that were read when the font was added.
fn check_access(app: &mut VectorcraftApp, fonts: &[(Option<String>, Access)]) -> Result<(), String> {
    for (path, access) in fonts {
        if let Some(path) = path {
            let automated = access.automated || app.automation_asked();
            file_asks::as_answered(app, access.scope.clone(), automated, |_| vectorcraft_engine::file_access::check_read(path))?;
        }
    }
    Ok(())
}

/// Ends the import. A dialog that is still open adds nothing afterwards.
fn close(app: &mut VectorcraftApp) {
    app.ui.font_import = None;
    app.ui.font_import_pick = None;
}

/// Does what the view asked for. A failed import keeps the fonts and the choices.
pub(super) fn apply(app: &mut VectorcraftApp, asked: Option<Asked>, ctx: &egui::Context) {
    match asked {
        None => {}
        Some(Asked::Cancel) => {
            clear_panel_error(app);
            close(app);
            ctx.request_repaint();
        }
        Some(Asked::Import) => {
            clear_panel_error(app);
            if let Err(error) = import(app) {
                set_import_error(app, Some(error));
            }
            ctx.request_repaint();
        }
    }
    // A view without fonts and collections is the start again.
    if app.ui.font_import.as_ref().is_some_and(|import| import.added.is_empty() && import.collections.is_empty()) {
        app.ui.font_import = None;
        ctx.request_repaint();
    }
    read_next(app);
}

fn import(app: &mut VectorcraftApp) -> Result<(), String> {
    const COMMAND: &str = "document.importFontOutlines";
    if app.session.tool_editing() {
        return Err(EDITING.into());
    }
    let Some(import) = &app.ui.font_import else { return Ok(()) };
    if import.reading_chosen() {
        return Err(READING_CHOSEN.into());
    }
    let (params, access) = import.params();
    check_access(app, &access)?;
    let automated = app.automation_asked() || access.iter().any(|(_, access)| access.automated);
    let result = file_asks::as_automated(app, automated, |app| app.run(COMMAND, params)).map_err(|error| {
        let prefix = EngineError::BadParams { cmd: COMMAND.into(), msg: String::new() }.to_string();
        error.strip_prefix(prefix.as_str()).map_or(error.clone(), str::to_owned)
    })?;
    close(app);
    app.ui.font_studio_view.tab = window::Tab::Glyphs;
    if let Some(warning) = result["warning"].as_str() {
        app.status(warning);
    }
    Ok(())
}

/// The button that opens the file dialog, with a menu for a UFO folder where a folder can be picked: no dialog takes both
/// files and folders. → the action asked for.
pub(super) fn pick_button(ui: &mut egui::Ui, lang: crate::i18n::Lang, label: &'static str, folders: bool, variant: Variant) -> Option<&'static str> {
    let tr = |text: &'static str| crate::i18n::tr(lang, text);
    let tip = tr("TTF, OTF, WOFF, WOFF2, TTC and OTC fonts, and UFO font sources. You can also drop them on this window.");
    if !folders {
        return Button::new(tr(label)).tooltip(tip).variant(variant).show(ui).clicked().then_some("import");
    }
    let entries = [Entry::new("import-folder", tr("UFO Folder…"))];
    let out = SplitButton::new(tr(label), &entries).arrow_label(tr("Import from")).tooltip(tip).variant(variant).show(ui);
    if out.activated { Some("import") } else { out.chosen }
}

impl window::Contents<'_> {
    /// Import Fonts, in place of everything else in the window: the fonts, the faces of collections, the glyphs, and the
    /// button that imports them. The title and that button stay in place while the rest scrolls, down to `bottom`. In a
    /// window too short for that, everything scrolls together.
    pub(super) fn import_fonts(&mut self, ui: &mut egui::Ui, bottom: f32) -> window::Scrolled {
        let before = self.state.font_import.as_ref().map(|import| import.heights).unwrap_or_default();
        let mut heights = Heights::default();
        let gap = ui.spacing().item_spacing.y;
        let room = (bottom - ui.cursor().top()).max(0.);
        let pinned = before.title + before.foot + 2. * gap;
        let together = 2. * pinned > room;
        let scroll = egui::ScrollArea::vertical().id_salt("create-font-import");
        let view = |scroll: egui::ScrollArea, room: f32| scroll.max_height(room).min_scrolled_height(room.min(64.));
        let shown = if together {
            window::scroll_beside_bar(ui, view(scroll, room), false, |ui| {
                heights.title = self.region(ui, "import-title", Self::import_title);
                self.region(ui, "import-glyphs", |contents, ui| contents.import_glyphs(ui, room));
                heights.foot = self.region(ui, "import-foot", |contents, ui| contents.import_foot(ui, true));
                self.reveal_import(ui);
            })
        } else {
            heights.title = self.region(ui, "import-title", Self::import_title);
            let room = (room - pinned).max(0.);
            let shown = window::scroll_beside_bar(ui, view(scroll, room), false, |ui| {
                self.region(ui, "import-glyphs", |contents, ui| contents.import_glyphs(ui, room));
                self.reveal_import(ui);
            });
            heights.foot = self.region(ui, "import-foot", |contents, ui| contents.import_foot(ui, false));
            shown
        };
        if let Some(import) = self.state.font_import.as_mut().filter(|_| window::painted(ui)) {
            if (heights.title, heights.foot) != (before.title, before.foot) {
                ui.ctx().request_repaint();
            } else if !together {
                // The error shows beside the buttons, which are in sight.
                self.state.scroll_to_font_import_error = false;
            }
            (import.heights.title, import.heights.foot) = (heights.title, heights.foot);
        }
        shown
    }

    /// Scrolls to a control that takes the focus from the keyboard. A click is on a control in sight already, and the
    /// glyph under the pointer has to stay there until the release.
    fn reveal_import(&mut self, ui: &mut egui::Ui) {
        if ui.input(|input| !input.pointer.any_down() && !input.pointer.any_released()) {
            reveal_focused(ui, &mut self.s.reveal);
        }
    }

    fn import_title(&mut self, ui: &mut egui::Ui) {
        Grid::new(&LINE).fill_width().show(ui, |ui, _| {
            Text::new(crate::i18n::tr(self.lang, "Import Fonts")).role(TypeRole::BodyStrong).show(ui);
            if let Some(action) = pick_button(ui, self.lang, tl_later!("Add Fonts…"), self.picks_folders, FILLED) {
                self.asked.action = Some(action);
            }
        });
    }

    /// The fonts and their glyphs in `room` points. The grid has as many rows as the fonts leave room for.
    fn import_glyphs(&mut self, ui: &mut egui::Ui, room: f32) {
        let lang = self.lang;
        let Some(import) = &mut self.state.font_import else { return };
        let top = ui.cursor().top();
        import.fonts_list(ui, lang);
        import.faces(ui, lang);
        let grid = if import.cells.is_empty() { 0. } else { import.glyphs(ui, lang) };
        let around = ui.cursor().top() - top - grid;
        if window::painted(ui) && grid > 0. {
            let rows = grid_rows(room - around, grid / f32::from(import.heights.rows()));
            if rows != import.heights.rows() {
                import.heights.rows = Some(rows);
                ui.ctx().request_repaint();
            }
        }
    }

    /// The error of the last action, how many glyphs are chosen, and the buttons.
    fn import_foot(&mut self, ui: &mut egui::Ui, scrolls: bool) {
        let lang = self.lang;
        let tr = |text: &'static str| crate::i18n::tr(lang, text);
        self.panel_error(ui, scrolls);
        let Some(import) = &self.state.font_import else { return };
        let asked = &mut self.asked.import;
        Grid::new(&LINE).fill_width().show(ui, |ui, _| {
            import.count(ui, lang);
            Row::new().show(ui, |ui, _| {
                if Button::new(tr("Cancel")).show(ui).clicked() {
                    *asked = Some(Asked::Cancel);
                }
                let ready = !import.chosen.is_empty() && !import.reading_chosen();
                if Button::new(tr("Import")).variant(Variant::PRIMARY).enabled(ready).show(ui).clicked() {
                    *asked = Some(Asked::Import);
                }
            });
        });
    }
}

impl Import {
    /// The added fonts in the order in which they give their glyphs.
    fn fonts_list(&mut self, ui: &mut egui::Ui, lang: crate::i18n::Lang) {
        if self.added.is_empty() {
            return;
        }
        let list = List::<u64>::new(crate::i18n::tr(lang, "Fonts")).select(SelectMode::None).reorder(ReorderRule::new());
        let list = if self.added.len() > usize::from(FONT_ROWS) { list.max_rows(FONT_ROWS) } else { list.natural_height(true) };
        let several = self.added.len() > 1;
        let events = {
            let source = keyed(&self.added[..], |added: &Added| added.id).with_text(|added| Cow::Owned(self.title(added, lang)));
            let out = list.show_items(ui, &source, &mut |_, item| {
                self.added.get(item.at).map_or_else(|| ListRow::new(""), |added| row(lang, self.title(added, lang), added, several))
            });
            out.events
        };
        for event in events {
            match event {
                CollectionEvent::Reorder(EditEvent::Set { after, .. } | EditEvent::Commit { after, .. }) => self.move_to(after.key, after.to),
                CollectionEvent::Item(id, RowEvent::Trailing { .. }) => self.remove(id),
                _ => {}
            }
        }
        if self.cells.iter().any(|cell| cell.fonts.len() > 1) {
            let note = crate::i18n::tr(lang, "A character that several fonts have comes from the first one. Drag a font to move it.");
            Text::new(note).role(TypeRole::Caption).shade(Shade::Muted).show(ui);
        }
    }

    /// The faces of each collection file, with a check box for each one that can be imported.
    fn faces(&mut self, ui: &mut egui::Ui, lang: crate::i18n::Lang) {
        let tr = |text: &'static str| crate::i18n::tr(lang, text);
        let (mut changed, mut removed) = (None, None);
        let full = self.added.len() >= MAX_IMPORT_SOURCES;
        for collection in &self.collections {
            let Collection { id, file, font, .. } = collection;
            Grid::new(&LINE).fill_width().show(ui, |ui, _| {
                let title = crate::i18n::fmt(tr("Choose the fonts to add from {file}"), &[("file", file)]);
                Text::new(title).elide(Elide::End).show(ui);
                let remove = crate::i18n::fmt(tr("Remove {name}"), &[("name", file)]);
                if IconButton::new(IconId::new("trash-2")).label(remove.clone()).tooltip(remove).show(ui).clicked() {
                    removed = Some(*id);
                }
            });
            let faces: Vec<_> = font.faces().unwrap_or_default().iter().filter(|face| face.sfnt_format.is_some()).collect();
            // `view` is the part of the screen that a list with a scroll bar shows.
            let mut boxes = |ui: &mut egui::Ui, view: Option<egui::Rect>| {
                for face in &faces {
                    let Some(name) = collection.face_title(face.index, lang) else { continue };
                    let on = self.added.iter().any(|added| added.face == Some((*id, face.index)));
                    let check = Checkbox::new(Bind::given(on)).label(name).id_salt(("face", *id, face.index));
                    let check = if on || !full { check } else { check.enabled(false).tooltip(tr(TOO_MANY)) };
                    let shown = check.show(ui);
                    if let Some(view) = view {
                        reveal_in_list(&shown.response, view);
                    }
                    if let Some(&next) = shown.value()
                        && next != on
                    {
                        changed = Some((*id, face.index, next));
                    }
                }
            };
            if faces.len() > FACE_ROWS {
                let height = FACE_ROWS as f32 * (ui.spacing().interact_size.y + ui.spacing().item_spacing.y);
                control_list(ui, &format!("collection-faces-{id}"), height, |ui, view| boxes(ui, Some(view)));
            } else {
                boxes(ui, None);
            }
        }
        if let Some((id, face, on)) = changed {
            self.set_face(id, face, on);
        }
        if let Some(id) = removed {
            self.remove_collection(id);
        }
    }

    /// The search, the grid, and the font of the selected glyph. → the height of the grid, or zero without one.
    fn glyphs(&mut self, ui: &mut egui::Ui, lang: crate::i18n::Lang) -> f32 {
        let tr = |text: &'static str| crate::i18n::tr(lang, text);
        let before = self.find.clone();
        Grid::new(&LINE).fill_width().show(ui, |ui, _| {
            let search = TextField::search(tr("Find characters"), Bind::bound(&mut self.find)).placeholder(tr("Find characters")).limit(Some(64));
            search.tooltip(tr("Type characters, the start of a code such as U+00E, or a glyph name.")).sizing(Sizing::FillWidth).show(ui);
            Row::new().show(ui, |ui, _| {
                if Button::new(tr("Select All")).show(ui).clicked() {
                    self.select_all();
                }
                if Button::new(tr("Clear")).tooltip(tr("Clear the selection")).show(ui).clicked() {
                    self.chosen.clear();
                    self.full = false;
                }
            });
        });
        if self.find != before {
            self.search();
        }
        if self.found.is_empty() {
            Text::new(tr("No glyph matches the search.")).shade(Shade::Muted).show(ui);
            return 0.;
        }
        let top = ui.cursor().top();
        self.grid(ui, lang);
        let height = ui.cursor().top() - top;
        if self.added.iter().filter(|added| added.font().is_some()).count() > 1 {
            ui.scope(|ui| {
                // The line keeps its height when a click selects a glyph.
                ui.set_min_height(ui.spacing().interact_size.y);
                self.font_of_selected(ui, lang);
            });
        }
        height
    }

    fn grid(&mut self, ui: &mut egui::Ui, lang: crate::i18n::Lang) {
        let tr = |text: &'static str| crate::i18n::tr(lang, text);
        // Room for the letter beside the check box in its corner.
        let side = LETTER + 4. * Env::of(ui).tokens.space.gap.stack;
        let found = self.found.clone();
        let cells = self.cells.clone();
        let characters = found.partition_point(|at| matches!(cells[*at].glyph, FontGlyph::Character(_)));
        let named = found.len() - characters;
        let groups = [
            TileGroup::new(Key::Characters, 0, characters, tr("Characters")),
            TileGroup::new(Key::Named, characters, named, tr("Glyphs without a character")),
        ];
        // One kind of glyph needs a heading only when it is the one without characters.
        let groups = match (characters, named) {
            (_, 0) => &groups[..0],
            (0, _) => &groups[1..],
            _ => &groups[..],
        };
        let source = keyed(&found[..], |at: &usize| Key::Glyph(cells[*at].glyph.clone())).with_text(|at| Cow::Owned(glyph_name(&cells[*at].glyph)));
        let mut selection = self.selected.clone().map_or_else(Selection::default, |glyph| Selection::single(Key::Glyph(glyph)));
        let grid =
            TileGrid::<Key>::new(tr("Glyphs to import")).select(SelectMode::Single).activate(ActivateOn::Click).space(SpaceAction::ActivateLead);
        let grid =
            grid.caption(CaptionPlace::None).column_rule(ColumnRule::FillRow).thumb_size(ThumbSize::Custom(ThumbPoints::new(side.round() as u16)));
        let out = grid.max_rows(self.heights.rows()).groups(groups).selection(Bind::bound(&mut selection)).show_items(ui, &source, &mut |key, _| {
            let cell = if let Key::Glyph(glyph) = key { cell(&cells, glyph) } else { None };
            cell.map_or_else(|| Tile::new(String::new()), |cell| self.tile(lang, side, cell))
        });
        if let Some(Key::Glyph(glyph)) = selection.lead {
            self.selected = Some(glyph);
        }
        // A click on the check box and one beside it do the same.
        let clicked = out.response.events.into_iter().find_map(|event| match event {
            CollectionEvent::Activate(Key::Glyph(glyph)) | CollectionEvent::Item(Key::Glyph(glyph), TilePartEvent::Check { .. }) => Some(glyph),
            _ => None,
        });
        if let Some(glyph) = clicked {
            self.toggle(&glyph);
        }
    }

    fn tile<'a>(&'a self, lang: crate::i18n::Lang, side: f32, cell: &'a Cell) -> Tile<'a> {
        let name = glyph_name(&cell.glyph);
        let tile = Tile::new(name.clone()).check(ToggleState::of(self.chosen.contains(&cell.glyph)));
        let Some((added, font)) = self.giver(cell).and_then(|added| Some((added, added.font()?))) else {
            return tile.empty_face(EmptyFace::Waiting);
        };
        let tip = crate::i18n::fmt(crate::i18n::tr(lang, "{glyph}, {font}"), &[("glyph", &name), ("font", &self.title(added, lang))]);
        let request = Request { font, glyph: &cell.glyph };
        tile.tooltip(tip).thumb(ThumbAspect::SQUARE, move |cx, rect| paint_glyph(cx, rect, side, added.id, &request))
    }

    /// The font that gives the selected glyph, with a choice where several fonts have it.
    fn font_of_selected(&mut self, ui: &mut egui::Ui, lang: crate::i18n::Lang) {
        let tr = |text: &'static str| crate::i18n::tr(lang, text);
        let Some(cell) = self.selected.as_ref().and_then(|glyph| cell(&self.cells, glyph)).cloned() else {
            Text::new(tr("Click a character to choose it and to see its font.")).shade(Shade::Muted).show(ui);
            return;
        };
        let title = |id: &u64| self.added.iter().find(|added| added.id == *id).map(|added| self.title(added, lang)).unwrap_or_default();
        let label = crate::i18n::fmt(tr("Font of {glyph}"), &[("glyph", &glyph_name(&cell.glyph))]);
        let entries: Vec<_> = cell.fonts.iter().map(|id| Entry::new(*id, title(id))).collect();
        let giver = self.giver(&cell).map_or(0, |added| added.id);
        let layout = if ui.available_width() < NARROW_SELECT { FieldLayout::Above } else { FieldLayout::default() };
        let picked = Field::new(label.clone()).layout(layout).show(ui, |ui, _| {
            if entries.len() < 2 {
                Text::new(title(&giver)).elide(Elide::End).show(ui);
                return None;
            }
            Select::new(label.clone(), Bind::given(giver), &entries).sizing(Sizing::FillWidth).show(ui).events.committed().copied()
        });
        if let Some(Some(font)) = picked.inner {
            if cell.fonts.first() == Some(&font) {
                self.picked.remove(&cell.glyph);
            } else {
                self.picked.insert(cell.glyph, font);
            }
        }
    }

    /// How many glyphs are chosen, or what to do first.
    fn count(&self, ui: &mut egui::Ui, lang: crate::i18n::Lang) {
        let tr = |text: &'static str| crate::i18n::tr(lang, text);
        let reading = self.added.iter().any(|added| matches!(added.state, State::Arriving(_) | State::Waiting(_) | State::Reading(_)));
        let text = match self.chosen.len() {
            _ if self.reading_chosen() => tr(READING_CHOSEN).to_owned(),
            _ if self.full => tr("Selected 256 glyphs, the most for one import.").to_owned(),
            0 if !self.cells.is_empty() => tr("Select the characters to import.").to_owned(),
            0 if reading => tr("Reading fonts…").to_owned(),
            0 if !self.collections.is_empty() => tr("Choose the fonts to add.").to_owned(),
            0 => tr("Add a font that can be read.").to_owned(),
            count => crate::i18n::trn(lang, count as u64, "{n} selected", "{n} selected"),
        };
        let tone = if self.full { Tone::Warn } else { Tone::Neutral };
        Notice::new(tone, text).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
    }
}

/// The row of a font: its name, its kind and its number of characters, or why it could not be read.
fn row(lang: crate::i18n::Lang, title: String, added: &Added, several: bool) -> ListRow<'static> {
    let tr = |text: &'static str| crate::i18n::tr(lang, text);
    let remove = crate::i18n::fmt(tr("Remove {name}"), &[("name", &title)]);
    let row = ListRow::new(title);
    let row = if several { row.grip() } else { row };
    let row = match &added.state {
        State::Arriving(_) | State::Waiting(_) | State::Reading(_) => row.detail(tr("Reading…").to_owned()),
        State::Failed(error) => row.label_tone(Tone::Bad).lines(error_text(lang, error)),
        State::Ready(font) => {
            let count = font.coverage.characters.len() as u64;
            let mut detail = format!("{}, {}", font.names.kind, crate::i18n::trn(lang, count, "{n} character", "{n} characters"));
            if !font.coverage.glyphs.is_empty() {
                let named = font.coverage.glyphs.len() as u64;
                detail.push_str(", ");
                detail.push_str(&crate::i18n::trn(lang, named, "{n} glyph without a character", "{n} glyphs without a character"));
            }
            if font.coverage.partial {
                detail.push_str(", ");
                detail.push_str(tr("some characters are not listed"));
            }
            row.detail(detail)
        }
    };
    row.trailing_part(TrailingPart::new(0), TrailingFace::Icon(IconSpec::svg(IconId::new("trash-2"))), remove)
}

/// The picture of a glyph, drawn on a job.
struct Request<'a> {
    font: &'a Font,
    glyph: &'a FontGlyph,
}

/// [`Request`] at the size of its tile.
struct Sized<'a> {
    request: &'a Request<'a>,
    size: [u32; 2],
    density: f32,
}

/// A glyph of the added font with this id, in one ink.
type PictureKey = (u64, FontGlyph, [u8; 4]);

impl ThumbSource<PictureKey> for Sized<'_> {
    fn revision(&self, _: &PictureKey, _: &ThumbRequest) -> Revision {
        Revision::of(&(self.size, self.density.to_bits(), crate::panels::color_key()))
    }

    fn render(&self, (_, _, ink): &PictureKey, _: &ThumbRequest) -> ThumbRender {
        let (font, face, glyph) = (self.request.font.font.clone(), self.request.font.face, self.request.glyph.clone());
        let (size, density, colors) = (self.size, self.density, vectorcraft_color::cms::active());
        let [r, g, b, a] = *ink;
        let ink = egui::Color32::from_rgba_premultiplied(r, g, b, a);
        ThumbRender::Later(Box::new(move |cancel| {
            if cancel.is_cancelled() {
                return Err(LoadFailure::Message("cancelled".to_owned()));
            }
            let art = font.picture(face, &glyph).ok_or_else(|| LoadFailure::Message(UNREAD.to_owned()))?;
            let drawn = vectorcraft_color::cms::with_active(colors, || letter_grid::draw(&art, size, density, ink));
            drawn.map(LoadedPicture::Image).map_err(LoadFailure::Message)
        }))
    }
}

/// Paints a glyph in the middle of `rect`, `side` points wide and high, in the ink of the tile. A glyph out of view is not
/// drawn.
fn paint_glyph(cx: &ContentPainterCx<'_>, rect: egui::Rect, side: f32, id: u64, request: &Request<'_>) {
    if !cx.painter.clip_rect().intersects(rect) {
        return;
    }
    let ctx = cx.painter.ctx();
    let rect = egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(side)).round_to_pixels(ctx.pixels_per_point());
    let (size, density) = preview_well::raster(ctx, rect.size());
    if size.contains(&0) {
        return;
    }
    let thumbs = Thumbnails::in_context(ctx, STORE, ThumbnailOptions::new());
    let asked = ThumbRequest::exact(rect.width().max(rect.height()), density);
    let key = (id, request.glyph.clone(), cx.ink().to_array());
    let state = thumbs.state(ctx, &Sized { request, size, density }, &key, &asked, Priority::VISIBLE);
    thumbs.paint(cx, rect, &state, &ThumbPaint::default().checker(false));
}

#[cfg(test)]
mod tests {
    use craft::ui::contract::Role;
    use vectorcraft_engine::file_access::{AutomationRoots, confine};

    use super::super::tests::{collection_fixture, coverage_fixture, write_ufo};
    use super::*;
    use crate::tests::panel_harness::Panel;
    use crate::tests::picks;

    /// Create Font without a drawing, in a browser or on the desktop.
    fn create_font(browser: bool) -> (Panel, picks::Picker) {
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let picker = if browser { picks::scripted_browser(&mut app) } else { picks::scripted(&mut app) };
        app.ui.font_studio = Some(Studio { open: true, ..Default::default() });
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 1200.)).frame();
        (panel, picker)
    }

    /// Lets the app take the answer of the file dialog and read the fonts.
    fn read_all(panel: &mut Panel) {
        file_asks::poll(&mut panel.app());
        // One file is read at a time, and the window takes a few frames to fit the new fonts.
        for _ in 0..8 {
            crate::background::wait_lookups(&mut panel.app());
            panel.advance(1.);
            panel.frame();
        }
    }

    /// Presses `button` and answers the dialog it opens with `files`.
    fn pick_files(panel: &mut Panel, picker: &picks::Picker, button: &str, files: &[(&str, &[u8])]) {
        panel.click(button);
        picker.answer_contents(files);
        read_all(panel);
    }

    fn state<R>(panel: &Panel, read: impl FnOnce(&Import) -> R) -> R {
        read(panel.app().ui.font_import.as_ref().expect("Import Fonts is open"))
    }

    fn error(app: &VectorcraftApp) -> &str {
        app.ui.font_import_error.as_deref().unwrap_or_default()
    }

    fn boards(app: &VectorcraftApp) -> Vec<String> {
        app.session.active().map(|state| state.doc.artboards.iter().map(|board| board.name.clone()).collect()).unwrap_or_default()
    }

    /// The file of the font that gives `ch`.
    fn giver(panel: &Panel, ch: char) -> String {
        state(panel, |import| {
            let cell = cell(&import.cells, &FontGlyph::Character(ch)).expect("a font has the character");
            import.giver(cell).expect("the font is in the list").file.clone()
        })
    }

    #[test]
    fn fonts_picked_together_and_later_import_as_one_drawing() -> Result<(), String> {
        let (one, two, three) = (coverage_fixture("AB")?, coverage_fixture("BC")?, coverage_fixture("D")?);
        let (mut panel, picker) = create_font(true);
        pick_files(&mut panel, &picker, "Import Fonts…", &[("One.ttf", &one), ("Two.ttf", &two)]);
        assert_eq!(picker.requests()[0].kind, PickKind::OpenMany);
        assert_eq!(picker.requests()[0].filters[0].extensions, FORMATS);
        assert!(!panel.shows("Draw your first letter"), "the import takes the place of the first letter");
        pick_files(&mut panel, &picker, "Add Fonts…", &[("Three.ttf", &three)]);
        assert_eq!(state(&panel, |import| import.added.len()), 3, "the fonts added before stay");
        assert!(!panel.enabled("Import") && panel.shows("Select the characters to import."));

        panel.click("Select All");
        panel.frame();
        assert!(panel.shows("4 selected"), "a character of two fonts counts once");
        panel.click("Import");
        assert_eq!(boards(&panel.app()), ["U+0041", "U+0042", "U+0043", "U+0044"]);
        assert_eq!(panel.app().session.documents().len(), 1);
        assert!(panel.app().ui.font_import.is_none());
        Ok(())
    }

    #[test]
    fn the_first_font_gives_a_shared_character_until_another_is_picked() -> Result<(), String> {
        let (one, two) = (coverage_fixture("AB")?, coverage_fixture("BC")?);
        let (mut panel, picker) = create_font(true);
        pick_files(&mut panel, &picker, "Import Fonts…", &[("One.ttf", &one), ("Two.ttf", &two)]);
        assert_eq!(giver(&panel, 'B'), "One.ttf");
        let last = state(&panel, |import| import.added[1].id);
        panel.app().ui.font_import.as_mut().ok_or("The import closed")?.move_to(last, 0);
        assert_eq!(giver(&panel, 'B'), "Two.ttf");

        panel.click("B, U+0042");
        panel.frame();
        panel.click_role("Font of B, U+0042", Role::COMBO_BOX);
        panel.frame();
        let entry = panel.texts().into_iter().map(|(text, _)| text).find(|text| text.ends_with("(One.ttf)")).ok_or("The fonts have the same name")?;
        panel.click_menu_item(&entry);
        panel.frame();
        assert_eq!(giver(&panel, 'B'), "One.ttf");
        let (params, _) = state(&panel, Import::params);
        assert_eq!(params["sources"].as_array().map(Vec::len), Some(1), "only the fonts that give a glyph are read again");
        assert_eq!((&params["sources"][0]["name"], &params["characters"]), (&json!("One.ttf"), &json!("B")));

        let first = state(&panel, |import| import.added[1].id);
        panel.app().ui.font_import.as_mut().ok_or("The import closed")?.remove(first);
        assert_eq!(giver(&panel, 'B'), "Two.ttf", "a font that was removed gives no glyph");
        Ok(())
    }

    #[test]
    fn an_unreadable_file_keeps_the_other_fonts_and_says_why() -> Result<(), String> {
        let font = coverage_fixture("A")?;
        let (mut panel, picker) = create_font(true);
        pick_files(&mut panel, &picker, "Import Fonts…", &[("Broken.ttf", b"invalid"), ("Good.ttf", &font)]);
        let reason = state(&panel, |import| {
            assert!(import.added[1].font().is_some());
            if let State::Failed(reason) = &import.added[0].state { reason.clone() } else { String::new() }
        });
        assert!(!reason.is_empty() && !reason.contains("document."), "{reason}");
        assert!(panel.shows("A, U+0041"));

        panel.click("Remove Broken.ttf");
        panel.frame();
        assert_eq!(state(&panel, |import| import.added.len()), 1);
        panel.click("Cancel");
        panel.frame();
        assert!(panel.app().ui.font_import.is_none());
        assert!(panel.app().session.documents().is_empty());
        assert!(panel.shows("Draw your first letter"));
        Ok(())
    }

    #[test]
    fn a_collection_adds_a_font_for_each_face_ticked() -> Result<(), String> {
        let data = collection_fixture()?;
        let (mut panel, picker) = create_font(true);
        pick_files(&mut panel, &picker, "Import Fonts…", &[("Poster.ttc", &data)]);
        assert!(state(&panel, |import| import.added.is_empty()), "no face is added before a person chooses it");
        for (face, count) in [("Poster Regular", 1), ("Poster Bold", 2)] {
            panel.click_role(face, Role::CHECK_BOX);
            read_all(&mut panel);
            assert_eq!(state(&panel, |import| import.added.iter().filter(|added| added.font().is_some()).count()), count);
        }
        let fonts = state(&panel, |import| import.added.iter().filter_map(Added::font).map(|font| font.font.clone()).collect::<Vec<_>>());
        assert!(fonts[0].shares_file(&fonts[1]), "the import passes the bytes of the collection once");
        panel.click_role("Poster Regular", Role::CHECK_BOX);
        panel.frame();
        assert_eq!(state(&panel, |import| import.added.iter().map(|added| added.face.map(|(_, face)| face)).collect::<Vec<_>>()), [Some(1)]);
        panel.click("A, U+0041");
        panel.click("Import");
        assert_eq!(boards(&panel.app()), ["U+0041"]);
        Ok(())
    }

    #[test]
    fn faces_with_the_same_name_have_distinct_labels() -> Result<(), String> {
        let font = coverage_fixture("A")?;
        let collection = craft::font_store::encode_font_collection(&[&font, &font], MAX_FONT_IMPORT_BYTES).map_err(|e| e.to_string())?;
        let (mut panel, picker) = create_font(true);
        pick_files(&mut panel, &picker, "Import Fonts…", &[("Duplicate.ttc", &collection)]);
        let labels = state(&panel, |import| [0, 1].map(|index| import.collections[0].face_title(index, crate::i18n::Lang::EN).expect("Face label")));
        for (index, label) in labels.iter().enumerate() {
            assert!(label.ends_with(&format!("(Face {})", index + 1)), "{label}");
            panel.click_role(label, Role::CHECK_BOX);
            read_all(&mut panel);
        }
        let rows = state(&panel, |import| import.added.iter().map(|added| import.title(added, crate::i18n::Lang::EN)).collect::<Vec<_>>());
        assert_eq!(rows.as_slice(), labels.as_slice());
        panel.click("A, U+0041");
        panel.frame();
        panel.click_role("Font of A, U+0041", Role::COMBO_BOX);
        panel.frame();
        for label in &labels {
            assert!(panel.shows(label), "{label}");
        }
        panel.click_menu_item(&labels[1]);
        let chosen =
            state(&panel, |import| cell(&import.cells, &FontGlyph::Character('A')).and_then(|cell| import.giver(cell)).and_then(|added| added.face));
        assert_eq!(chosen.map(|(_, index)| index), Some(1));
        Ok(())
    }

    /// Without background jobs a large font is read in steps, and it gives the same glyphs.
    #[test]
    fn a_font_read_in_steps_gives_all_its_glyphs() -> Result<(), String> {
        let bytes = Arc::new(include_bytes!("../../../../assets/fonts/SourceSans3-Regular.ttf").to_vec());
        let Read::Font(whole) = read("Font.ttf".into(), Unread::Bytes(bytes.clone()), false)? else { return Err("Read at once".into()) };
        let (mut unread, mut steps) = (Unread::Bytes(bytes), 0);
        let stepped = loop {
            match read("Font.ttf".into(), unread, true)? {
                Read::Step(rest) => unread = rest,
                Read::Font(font) => break font,
                Read::Collection(_) => return Err("Not a collection".into()),
            }
            steps += 1;
        };
        assert!(steps > 0);
        assert_eq!(stepped.coverage.characters, whole.coverage.characters);
        Ok(())
    }

    #[test]
    fn a_click_chooses_a_character_and_the_pointer_over_it_does_not() -> Result<(), String> {
        let font = coverage_fixture("AB")?;
        let (mut panel, picker) = create_font(true);
        pick_files(&mut panel, &picker, "Import Fonts…", &[("One.ttf", &font)]);
        let chosen = |panel: &Panel| state(panel, |import| import.chosen.iter().map(glyph_name).collect::<Vec<_>>());
        panel.hover("A, U+0041");
        panel.hover("B, U+0042");
        assert!(chosen(&panel).is_empty());
        panel.click("A, U+0041");
        panel.click("B, U+0042");
        assert_eq!(chosen(&panel), ["A, U+0041", "B, U+0042"]);
        panel.click("A, U+0041");
        assert_eq!(chosen(&panel), ["B, U+0042"]);
        panel.key(egui::Key::Space, egui::Modifiers::NONE);
        assert_eq!(chosen(&panel), ["A, U+0041", "B, U+0042"], "Space does the same as a click");
        panel.click("Clear");
        assert!(chosen(&panel).is_empty());
        let shown = |panel: &mut Panel| {
            panel.frame();
            ["Select A, U+0041", "Select B, U+0042"].map(|name| panel.toggled(name))
        };
        let same = |on| Some(craft::behavior::Mixed::Same(on));
        assert_eq!(shown(&mut panel), [same(false), same(false)]);
        panel.click("Select All");
        assert_eq!(shown(&mut panel), [same(true), same(true)], "the check boxes show what is chosen");
        Ok(())
    }

    /// The import holds 256 glyphs. More stay out, the view says so, and the ones chosen before stay chosen.
    #[test]
    fn a_full_import_says_so_and_keeps_what_was_chosen() {
        let cells = ('\u{4E00}'..).take(MAX_IMPORT_GLYPHS + 2).map(|ch| Cell { glyph: FontGlyph::Character(ch), fonts: vec![] }).collect();
        let mut import = Import { cells: Arc::new(cells), ..Default::default() };
        import.search();
        import.select_all();
        assert!(import.full && import.chosen.len() == MAX_IMPORT_GLYPHS);
        let (first, more) = (import.cells[0].glyph.clone(), import.cells[MAX_IMPORT_GLYPHS].glyph.clone());
        import.toggle(&more);
        assert!(import.full && import.chosen.contains(&first) && !import.chosen.contains(&more));
        import.toggle(&first);
        assert!(!import.full && !import.chosen.contains(&first));
        import.toggle(&more);
        assert!(!import.full && import.chosen.contains(&more));
    }

    #[test]
    fn the_search_finds_characters_codes_and_names() {
        let (letter, accent, named) = (FontGlyph::Character('A'), FontGlyph::Character('\u{E9}'), FontGlyph::Named("A.alt".into()));
        for (find, found) in [
            ("", [true, true, true]),
            ("A\u{E9}", [true, true, false]),
            ("u+00", [true, true, false]),
            ("U+00E", [false, true, false]),
            ("alt", [false, false, true]),
        ] {
            assert_eq!([&letter, &accent, &named].map(|glyph| finds(find, glyph)), found, "{find:?}");
        }
    }

    #[test]
    fn a_ufo_folder_shows_its_named_glyphs_apart() -> Result<(), String> {
        let folder = crate::tests_folder::Folder::new("font-import-ufo");
        let path = folder.join("Test.ufo");
        write_ufo(&path).map_err(|error| error.to_string())?;
        let path = path.to_str().ok_or("Expected a Unicode test path")?;
        let (mut panel, picker) = create_font(false);
        panel.click("Import from");
        panel.frame();
        panel.click_menu_item("UFO Folder…");
        assert_eq!(picker.requests()[0].kind, PickKind::Folder);
        picker.answer(&[path]);
        read_all(&mut panel);
        assert!(panel.shows("Glyphs without a character"));
        assert!(panel.shows("A, U+0041") && panel.rect("A, U+0041").bottom() <= panel.rect("Glyphs without a character").top());
        panel.type_into("Find characters", "alt");
        panel.frame();
        assert!(!panel.shows("A, U+0041"));
        panel.click("A.alt");
        panel.click("Import");
        assert_eq!(boards(&panel.app()), ["glyph:A.alt"]);
        assert_eq!(panel.app().session.active().and_then(|state| state.imported_from.clone()).as_deref(), Some(path));
        Ok(())
    }

    /// The import reads a file again with the access of its pick, and only when it did not change. A failed import keeps
    /// the fonts and the choices.
    #[test]
    fn a_picked_file_is_read_again_with_the_access_of_its_pick() -> Result<(), String> {
        let folder = crate::tests_folder::Folder::new("font-import-access");
        let other = crate::tests_folder::Folder::new("font-import-access-other");
        let (path, other) = (folder.join("Test.ttf"), other.join("unused"));
        let font = coverage_fixture("A")?;
        std::fs::write(&path, &font).map_err(|error| error.to_string())?;
        let roots = AutomationRoots::new(&[path.parent().ok_or("Missing parent")?], &[])?;
        let others = AutomationRoots::new(&[other.parent().ok_or("Missing parent")?], &[])?;
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.ui.font_studio = Some(Studio { open: true, ..Default::default() });
        let ctx = egui::Context::default();
        confine(roots.as_ref(), || add_picked(&mut app, Picked::Paths(vec![path.clone()])))?;
        crate::background::wait_lookups(&mut app);
        app.ui.font_import.as_mut().ok_or("The font was not added")?.select_all();

        confine(others.as_ref(), || apply(&mut app, Some(Asked::Import), &ctx));
        assert!(app.session.documents().is_empty() && !error(&app).is_empty());
        std::fs::write(&path, coverage_fixture("AB")?).map_err(|error| error.to_string())?;
        apply(&mut app, Some(Asked::Import), &ctx);
        assert_eq!(error(&app), "The selected font changed. Choose it again.\nTest.ttf");
        assert!(app.session.documents().is_empty());
        add_picked(&mut app, Picked::Paths(vec![path.clone()]))?;
        crate::background::wait_lookups(&mut app);
        let import = app.ui.font_import.as_ref().ok_or("The font was not kept")?;
        assert_eq!((import.added.len(), import.cells.len(), import.chosen.len()), (1, 2, 1), "the changed file is read again in its place");
        apply(&mut app, Some(Asked::Import), &ctx);
        assert_eq!(boards(&app), ["U+0041"]);
        assert_eq!(app.session.active().and_then(|state| state.imported_from.as_deref()), path.to_str());
        Ok(())
    }

    /// A full list says so for each file it cannot take, and still reads a file again that it has.
    #[test]
    fn a_full_list_reads_its_own_files_again() -> Result<(), String> {
        let folder = crate::tests_folder::Folder::new("font-import-full");
        let (path, new) = (folder.join("Test.ttf"), folder.join("New.ttf"));
        for path in [&path, &new] {
            std::fs::write(path, coverage_fixture("A")?).map_err(|error| error.to_string())?;
        }
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.ui.font_studio = Some(Studio { open: true, ..Default::default() });
        add_picked(&mut app, Picked::Paths(vec![path.clone()]))?;
        crate::background::wait_lookups(&mut app);
        let large = MAX_FONT_IMPORT_BYTES as f64 + 1.;
        assert!((1..MAX_IMPORT_SOURCES).all(|_| app.font_drop("Large.ttf", large) == FontDrop::Refused));
        assert_eq!(app.ui.font_import_error, None);
        assert_eq!(app.font_drop("Large.ttf", large), FontDrop::Refused);
        assert_eq!(app.ui.font_import_error.as_deref(), Some(TOO_MANY));

        std::fs::write(&path, coverage_fixture("AB")?).map_err(|error| error.to_string())?;
        add_picked(&mut app, Picked::Paths(vec![new, path]))?;
        crate::background::wait_lookups(&mut app);
        assert_eq!(app.ui.font_import_error.as_deref(), Some(TOO_MANY));
        let import = app.ui.font_import.as_ref().ok_or("The import closed")?;
        assert_eq!((import.added.len(), import.cells.len()), (MAX_IMPORT_SOURCES, 2));
        // The rest of a drop that arrives later leaves the message.
        add_picked(&mut app, Picked::Paths(vec![folder.join("Test.ttf")]))?;
        assert_eq!(app.ui.font_import_error.as_deref(), Some(TOO_MANY));
        Ok(())
    }

    /// The row in which Create Font waits for the bytes of a dropped font.
    fn dropped(app: &mut VectorcraftApp, name: &str, size: f64) -> Result<FontRow, String> {
        match app.font_drop(name, size) {
            FontDrop::Reads(row) => Ok(row),
            other => Err(format!("{name}: {other:?}")),
        }
    }

    /// A drop fills the list in its own order, whichever of its fonts the browser reads first.
    #[test]
    fn a_drop_keeps_its_order_and_its_places() -> Result<(), String> {
        let font = coverage_fixture("A")?;
        let large = MAX_FONT_IMPORT_BYTES as f64 + 1.;
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.ui.font_studio = Some(Studio { open: true, ..Default::default() });
        for _ in 2..MAX_IMPORT_SOURCES {
            assert_eq!(app.font_drop("Large.ttf", large), FontDrop::Refused);
        }
        let first = dropped(&mut app, "First.ttf", font.len() as f64)?;
        let second = dropped(&mut app, "Second.ttf", font.len() as f64)?;
        assert_eq!(app.ui.font_import_error, None);
        assert_eq!(app.font_drop("Large.ttf", large), FontDrop::Refused);
        assert_eq!(app.ui.font_import_error.as_deref(), Some(TOO_MANY), "the last place went to the font before");

        arrived(&mut app, second, Some(font));
        crate::background::wait_lookups(&mut app);
        let import = app.ui.font_import.as_ref().ok_or("The import closed")?;
        assert!(import.cells.is_empty(), "the glyphs of the second font wait for the first one, which may give them");
        arrived(&mut app, first, None);
        crate::background::wait_lookups(&mut app);
        let import = app.ui.font_import.as_ref().ok_or("The import closed")?;
        let [.., first, second] = import.added.as_slice() else { return Err("The list is short".into()) };
        assert_eq!([first.file.as_str(), second.file.as_str()], ["First.ttf", "Second.ttf"]);
        assert!(matches!(&first.state, State::Failed(error) if error == UNREAD), "the browser could not read it");
        assert!(second.font().is_some());
        Ok(())
    }

    /// The bytes of a font that was removed, or whose import was canceled, are thrown away.
    #[test]
    fn a_dropped_font_arrives_only_in_its_own_import() -> Result<(), String> {
        let font = coverage_fixture("A")?;
        let size = font.len() as f64;
        let (mut panel, _) = create_font(true);
        let canceled = dropped(&mut panel.app(), "Canceled.ttf", size)?;
        panel.frame();
        panel.click("Cancel");
        assert!(panel.app().ui.font_import.is_none());
        arrived(&mut panel.app(), canceled, Some(font.clone()));
        assert!(panel.app().ui.font_import.is_none(), "a canceled import does not open again");

        let removed = dropped(&mut panel.app(), "Removed.ttf", size)?;
        let kept = dropped(&mut panel.app(), "Kept.ttf", size)?;
        panel.app().ui.font_import.as_mut().ok_or("The import closed")?.remove(removed.0);
        for row in [canceled, removed, kept] {
            arrived(&mut panel.app(), row, Some(font.clone()));
        }
        read_all(&mut panel);
        let read = state(&panel, |import| import.added.iter().map(|added| (added.file.clone(), added.font().is_some())).collect::<Vec<_>>());
        assert_eq!(read, [("Kept.ttf".to_owned(), true)]);
        Ok(())
    }

    /// The fonts of a drop share the 256 MiB before the browser reads any of them.
    #[test]
    fn dropped_fonts_count_before_they_are_read() -> Result<(), String> {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.ui.font_studio = Some(Studio { open: true, ..Default::default() });
        let largest = MAX_FONT_IMPORT_BYTES as f64;
        let rows = (0..MAX_IMPORT_BYTES / MAX_FONT_IMPORT_BYTES).map(|_| dropped(&mut app, "Large.ttf", largest)).collect::<Result<Vec<_>, _>>()?;
        assert_eq!(app.font_drop("More.ttf", 1.), FontDrop::Refused);
        let import = app.ui.font_import.as_mut().ok_or("The import closed")?;
        assert!(matches!(import.added.last().map(|added| &added.state), Some(State::Failed(error)) if error == TOO_LARGE_TOGETHER));
        import.remove(rows[0].0);
        dropped(&mut app, "More.ttf", largest)?;
        // A font that could not be read gives its room back.
        arrived(&mut app, rows[1], None);
        dropped(&mut app, "Again.ttf", largest)?;
        assert_eq!(app.font_drop("More.ttf", 1.), FontDrop::Refused);

        // A font can take more room once it is read, as a compressed one does. It takes it before the fonts after it.
        app.ui.font_import = None;
        let first = dropped(&mut app, "First.ttf", 1.)?;
        for size in [largest; MAX_IMPORT_BYTES / MAX_FONT_IMPORT_BYTES - 1].into_iter().chain([largest - 1.]) {
            dropped(&mut app, "Large.ttf", size)?;
        }
        arrived(&mut app, first, Some(coverage_fixture("A")?));
        crate::background::wait_lookups(&mut app);
        assert!(app.ui.font_import.as_ref().is_some_and(|import| import.added[0].font().is_some()));
        Ok(())
    }

    /// Tab scrolls the list of a collection's faces to the face that has the keyboard focus.
    #[test]
    fn tab_shows_each_face_of_a_long_collection() -> Result<(), String> {
        let font = coverage_fixture("A")?;
        // A row can be lower than a control of the standard height, so the list can show a few faces more.
        let faces = 2 * FACE_ROWS;
        let collection =
            craft::font_store::encode_font_collection(&vec![font.as_slice(); faces], MAX_FONT_IMPORT_BYTES).map_err(|e| e.to_string())?;
        let (mut panel, picker) = create_font(true);
        pick_files(&mut panel, &picker, "Import Fonts…", &[("Long.ttc", &collection)]);
        let label = |index| state(&panel, |import| import.collections[0].face_title(index, crate::i18n::Lang::EN)).ok_or("Missing face");
        let (first, last) = (label(0)?, label(faces as u32 - 1)?);
        // Whether the list and the dialog around it show the whole row.
        let whole = |panel: &Panel, name: &str| {
            let row = panel.rect_role(name, Role::CHECK_BOX).shrink(0.5);
            panel.seen_rect_role(name, Role::CHECK_BOX).is_some_and(|seen| seen.contains_rect(row))
        };
        assert!(whole(&panel, &first), "the list starts at {first}");
        assert!(!whole(&panel, &last), "the list cuts off {last}");
        panel.focus_role(&first, Role::CHECK_BOX);
        for _ in 1..faces {
            panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        }
        for _ in 0..6 {
            panel.advance(0.1);
            panel.frame();
        }
        assert!(panel.focused_role(&last, Role::CHECK_BOX), "{}", panel.focus_stop());
        assert!(whole(&panel, &last), "the list scrolls to {last}");
        assert!(!whole(&panel, &first), "{first} scrolls out");
        Ok(())
    }

    #[test]
    fn import_waits_for_a_font_giving_a_chosen_glyph() -> Result<(), String> {
        let first = coverage_fixture("AC")?;
        let second = coverage_fixture("B")?;
        let third = coverage_fixture("C")?;
        let (mut panel, picker) = create_font(true);
        pick_files(&mut panel, &picker, "Import Fonts…", &[("First.ttf", &first), ("Second.ttf", &second), ("Third.ttf", &third)]);
        panel.click("Select All");
        {
            let mut app = panel.app();
            let access = Access::now(&app);
            let import = app.ui.font_import.as_mut().ok_or("The import closed")?;
            import.read_again(1, Unread::Bytes(Arc::new(second)), &access);
        }
        assert_eq!(import(&mut panel.app()), Err(READING_CHOSEN.into()));
        assert!(panel.app().session.documents().is_empty());
        for (to, name) in [(0, "Third.ttf"), (2, "First.ttf")] {
            {
                let mut app = panel.app();
                let import = app.ui.font_import.as_mut().ok_or("The import closed")?;
                let third = import.added.iter().find(|added| added.file == "Third.ttf").ok_or("Missing font")?.id;
                import.move_to(third, to);
            }
            assert_eq!(giver(&panel, 'C'), name, "the order of the list applies while a font is read");
        }
        {
            let mut app = panel.app();
            let import = app.ui.font_import.as_mut().ok_or("The import closed")?;
            import.toggle(&FontGlyph::Character('B'));
            let first = import.added[0].id;
            import.remove(first);
        }
        assert_eq!(giver(&panel, 'C'), "Third.ttf");
        assert_eq!(import(&mut panel.app()), Err(READING_CHOSEN.into()));
        panel.frame();
        assert!(!panel.enabled("Import") && panel.shows(READING_CHOSEN));

        panel.app().ui.font_import.as_mut().ok_or("The import closed")?.toggle(&FontGlyph::Character('B'));
        read_all(&mut panel);
        assert!(panel.enabled("Import"));
        panel.click("Import");
        assert_eq!(boards(&panel.app()), ["U+0042", "U+0043"]);
        Ok(())
    }

    /// Only the last dialog adds its fonts, and none does in a window that was closed in the meantime.
    #[test]
    fn an_old_dialog_adds_no_fonts() -> Result<(), String> {
        let font = coverage_fixture("A")?;
        let (mut panel, picker) = create_font(true);
        panel.click("Import Fonts…");
        panel.click("Import Fonts…");
        picker.answer_contents(&[("New.ttf", &font)]);
        read_all(&mut panel);
        picker.answer_contents(&[("Old.ttf", &font)]);
        read_all(&mut panel);
        assert_eq!(state(&panel, |import| import.added.iter().map(|added| added.file.clone()).collect::<Vec<_>>()), ["New.ttf"]);

        panel.click("Add Fonts…");
        panel.click("Cancel");
        picker.answer_contents(&[("Canceled.ttf", &font)]);
        read_all(&mut panel);
        assert!(panel.app().ui.font_import.is_none(), "Cancel ends the dialog's request too");

        panel.click("Import Fonts…");
        let open = |panel: &Panel, open: bool| panel.app().ui.font_studio.as_mut().map(|studio| studio.open = open);
        open(&panel, false).ok_or("Missing Create Font")?;
        panel.frame();
        open(&panel, true).ok_or("Missing Create Font")?;
        picker.answer_contents(&[("Late.ttf", &font)]);
        read_all(&mut panel);
        assert!(panel.app().ui.font_import.is_none());
        Ok(())
    }
}
