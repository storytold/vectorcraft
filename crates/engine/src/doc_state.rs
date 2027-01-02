use craft_geom::Rect;

use super::history::{History, HistoryEntry, Holds, TransformAgain};
use super::interaction::{FirstEdit, Interaction, LastTransform, UndoGroup};
use super::swatch_state::SwatchEdit;
use super::{Arc, Document, NodeId, NodeKind, Paint, Selection, Value, cmd, file_access};
use super::{EngineError, Result};

/// What the tab of a document opened from an older native file adds to its name.
pub(crate) const CONVERTED_MARK: &str = " [Converted]";
/// What the tab of a document Data Recovery opened adds to its name.
pub(crate) const RECOVERED_MARK: &str = " [Recovered]";

/// Rollback tracks edits separately from explicit choices, retaining their order and chosen root.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct IsolationChanges {
    edits: u64,
    choices: u64,
    /// The last explicit scope, including an exit.
    choice: Option<NodeId>,
    /// The explicit choice in force when an edit most recently changed isolation.
    edit_choice: u64,
}

/// A repeatable Select command and the selection it used as its reference.
#[derive(Clone, Debug, PartialEq)]
pub struct LastSelectionCommand {
    pub command: String,
    pub params: Value,
    pub objects: Vec<NodeId>,
    pub target: Option<NodeId>,
    /// Undo or Redo can restore this layer target.
    pub(crate) undone_target: Option<NodeId>,
    pub type_paths: bool,
    /// The object a Select Same command took its reference from, when it had one.
    pub reference: Option<NodeId>,
    /// The active Appearance row's index, the object whose stack it indexes, and that whole stack (a
    /// selected type path's own stack while type paths are selected).
    pub appearance_item: Option<(usize, NodeId, Vec<vectorcraft_doc::AppearanceItem>)>,
}

/// A file that was converted into a document ([`DocState::source_file`]).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SourceFile {
    /// Where the file was read from.
    pub path: String,
    /// The id of the format it was read in.
    pub format: String,
    /// Its stamp from just before it was read; `None` when it wasn't known.
    pub(crate) stamp: Option<SourceStamp>,
}

/// A file's size and modification time ([`SourceFile::stamp_of`]). Stamps are equal when both are.
#[derive(Clone, Copy, Debug, Eq, serde::Serialize, serde::Deserialize)]
pub struct SourceStamp {
    /// In bytes.
    pub(crate) size: u64,
    /// The modification time as the file system gives it: how far it is from the Unix epoch, and
    /// whether it is before it. `None` when the file system keeps none.
    pub(crate) modified: Option<(bool, std::time::Duration)>,
    /// The modification time a link made from the bytes read next keeps ([`crate::cmd::links::settled`]
    /// when the stamp was taken); `None` in a stamp read back from a saved record.
    #[serde(skip)]
    pub(crate) link_time: Option<u64>,
    /// What tells the file apart from another one of the same size and time: on Unix its device, inode and
    /// change time (seconds and nanoseconds). `None` elsewhere, when it isn't known and in a stamp read back
    /// from a saved record.
    #[serde(skip)]
    pub(crate) id: Option<[u64; 4]>,
}

impl PartialEq for SourceStamp {
    fn eq(&self, other: &Self) -> bool {
        (self.size, self.modified) == (other.size, other.modified)
    }
}

impl SourceStamp {
    /// The stamp of a file of `size` bytes last changed at `modified`, from which no link keeps its time.
    pub(crate) fn new(size: u64, modified: Option<std::time::SystemTime>) -> Self {
        let modified = modified.map(|t| match t.duration_since(std::time::UNIX_EPOCH) {
            Ok(after) => (false, after),
            Err(e) => (true, e.duration()),
        });
        Self { size, modified, link_time: None, id: None }
    }

    /// [`Self::new`] for the file with `metadata`, with its identity.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn of(metadata: &std::fs::Metadata) -> Self {
        #[cfg(unix)]
        let id = {
            use std::os::unix::fs::MetadataExt as _;
            Some([metadata.dev(), metadata.ino(), metadata.ctime().cast_unsigned(), metadata.ctime_nsec().cast_unsigned()])
        };
        // Windows can give a file that replaces another one the creation time of that one.
        #[cfg(not(unix))]
        let id = None;
        Self { id, ..Self::new(metadata.len(), metadata.modified().ok()) }
    }
}

impl SourceFile {
    /// The stamp of the file at `path` now; `None` when there is no such file, or automation may
    /// not read it. Taken before the file's bytes are read, it tells a file replaced since.
    pub fn stamp_of(path: &str) -> Option<SourceStamp> {
        cmd::fileio::source_stamp(path)
    }

    /// Whether the file has changed on disk since it was read. A file that is gone, or whose stamp
    /// wasn't known when it was read, has not.
    pub(crate) fn changed(&self) -> bool {
        self.stamp.is_some_and(|was| Self::stamp_of(&self.path).is_some_and(|now| now != was))
    }
}

/// A document's window as the desktop app shows it ([`crate::Session::window_views`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowView {
    /// The document point at the centre of the canvas.
    pub center: craft_geom::Point,
    /// The zoom is 1 at the window's displayed 100%.
    pub zoom: f64,
    /// The camera uses this scale at the window's displayed 100%.
    pub zoom_baseline: f64,
    /// The view's rotation in degrees, clockwise on screen.
    pub rotation: f64,
    /// The canvas's width and height in document points at a zoom of 1.
    pub size: [f64; 2],
    /// View › Screen Mode: 0 Normal, 1 Full Screen Mode with Menu Bar, 2 Full Screen Mode, 3
    /// Presentation Mode (`view.screenMode`).
    pub screen_mode: u8,
    /// The document's canvas, whose kind sets the zoom range ([`Self::camera_range`]).
    pub canvas: vectorcraft_doc::CanvasKind,
}

impl WindowView {
    /// The physical camera scale of a standard canvas stays within these limits.
    pub const ZOOM_RANGE: (f64, f64) = vectorcraft_doc::canvas::ZOOM_STANDARD;

    /// The physical camera scale's limits for this window's canvas: [`Self::ZOOM_RANGE`] for a
    /// standard canvas, wider for an infinite one.
    pub fn camera_range(&self) -> (f64, f64) {
        self.canvas.zoom_range()
    }

    /// `zoom_range` returns this window's allowed displayed zoom ratios.
    pub fn zoom_range(&self) -> (f64, f64) {
        let (min, max) = self.camera_range();
        (min / self.zoom_baseline, max / self.zoom_baseline)
    }

    /// Allowed displayed zoom ratios accounting for whether the document is in Large Canvas mode.
    pub fn zoom_range_for(&self, large: bool) -> (f64, f64) {
        let (min, max) = self.canvas.zoom_range_for(large);
        (min / self.zoom_baseline, max / self.zoom_baseline)
    }

    /// The part of the document the canvas shows: the box around its four corners, which a
    /// rotated view turns.
    pub fn visible(&self) -> craft_geom::Rect {
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        let (w, h) = (self.size[0] / self.zoom / 2.0, self.size[1] / self.zoom / 2.0);
        let (x, y) = (w * cos.abs() + h * sin.abs(), w * sin.abs() + h * cos.abs());
        craft_geom::Rect::new(self.center.x - x, self.center.y - y, self.center.x + x, self.center.y + y)
    }
}

/// How many canceled interactions [`DocState::was_canceled`] remembers.
const CANCELED_INTERACTIONS_KEPT: usize = 32;

/// What an edit gives the undo step it records, besides the document as it was.
#[derive(Clone, Debug)]
pub(crate) struct EditStep {
    /// The name shown in the undo history.
    pub(crate) label: String,
    /// The selection before the edit.
    pub(crate) selection: Arc<Selection>,
    /// The selected gradient stop, midpoint and freeform point before the edit.
    pub(crate) gradient_marks: cmd::gradient::GradientMarks,
    /// Whether to skip inferring which objects the edit acted on.
    pub(crate) suppress_subject: bool,
    /// The active Appearance row before the edit.
    pub(crate) appearance_item: Option<cmd::appearance::ActiveItem>,
}

/// Per-document editing state.
#[derive(Clone, Debug)]
pub struct DocState {
    pub doc: Arc<Document>,
    pub selection: Selection,
    pub history: History,
    pub path: Option<String>,
    /// Increments on every change (also selection and view-only changes); UIs re-render when it
    /// moves. Not a dirty flag: see [`DocState::is_dirty`].
    pub revision: u64,
    /// How many of the revisions only laid type out again ([`DocState::revision_but_for_type`]).
    pub(crate) type_revisions: u64,
    /// Increments each time the selection is set through [`crate::Session::select`] and the other
    /// selection entries, even when it ends as it was. Not saved, not undoable.
    pub selections: u64,
    /// The document as last saved (or opened). Structural sharing makes "unchanged" a pointer
    /// comparison, and undoing back to the saved state counts as clean.
    pub(crate) saved_doc: Arc<Document>,
    /// The first and last dates stamped by saves in the current script run.
    pub(crate) script_save_dates: Option<(i64, i64)>,
    /// The documents that changes that are not edits to save replaced ([`DocState::same_content`]).
    unsaved_changes: SameContent,
    /// The layer new art goes into (the "current layer" in the Layers panel).
    pub active_layer: Option<NodeId>,
    /// The rows highlighted in the Layers panel (layers, sublayers, groups or objects, in the order
    /// they were clicked): what the panel's Duplicate, Delete, Merge, Options… and similar act on.
    /// Panel state, not art selection: not saved, not undoable (`layer.setCurrent`,
    /// `layer.highlight`).
    pub layer_rows: Vec<NodeId>,
    /// What the Layers panel reveals at its next pass, until the panel takes it: the panel opens
    /// the layers around the row and scrolls to it, also when the row was already highlighted.
    /// Set by `layer.locate` and, for what a top-level command, an interaction's commit or a
    /// selection changed, by [`DocState::request_reveal`]. Panel state: not saved, not undoable.
    pub layers_reveal: Option<LayersReveal>,
    /// The variable highlighted in the Variables panel: what its Delete, Options… and Select
    /// Bound Object act on. Panel state, not art selection: not saved, not undoable
    /// (`variable.highlight`). A name, so renaming a variable moves the highlight with it.
    pub variables_highlight: Option<String>,
    /// The character settings chosen with no type selected, which the Type tools give the type they
    /// make next: the attributes that differed from what new type has when they were chosen, and a
    /// language or Character Alignment chosen that it has from the preferences or a Japanese
    /// interface, in the form `charStyle.new` takes (`text.newTypeStyle`). Kept while the document is
    /// open: not saved, not undoable.
    pub new_type_attrs: Arc<serde_json::Map<String, Value>>,
    /// The order of the Variables panel's list: the column it is sorted by, and whether it is
    /// reversed. Panel state: not saved, not undoable (`variable.sort`).
    pub variables_sort: cmd::VariableSort,
    /// The names of the swatches selected in the Swatches panel, those of its selected color groups
    /// included, which the UI keeps current before each command and script it runs: a script's
    /// `swatches.getSelected()` reads them. Empty without a window, and in every document but the
    /// active one. Renames and deletions made since are followed
    /// ([`DocState::follow_swatch_edit`]). Panel state: not saved, not undoable.
    pub selected_swatches: std::collections::BTreeSet<String>,
    /// Isolation mode container.
    pub isolation: Option<NodeId>,
    /// Edit-driven changes and explicit choices used to restore canceled isolation changes.
    pub(crate) isolation_changes: crate::doc_state::IsolationChanges,
    /// Select › Start Global Edit: the objects edited together until Stop Global Edit or Escape
    /// ([`cmd::globaledit`]). Editing state: not saved, not undoable.
    pub global_edit: Option<cmd::globaledit::GlobalEdit>,
    /// The objects Start Global Edit would take, highlighted before it starts
    /// ([`cmd::globaledit::similar`]), as of a revision. Not saved, not undoable.
    pub(crate) similar_outlines: cmd::globaledit::SimilarCache,
    /// Whether Start Global Edit supports the one selected object
    /// ([`cmd::globaledit::SupportCache`]), as of a revision. Not saved, not undoable.
    pub(crate) global_edit_support: cmd::globaledit::SupportCache,
    /// The forms Start Global Edit compared the selected object with
    /// ([`cmd::globaledit::FormCache`]). Not saved, not undoable.
    pub(crate) global_edit_forms: cmd::globaledit::FormCache,
    pub interaction: Option<Interaction>,
    /// Edits made while this is open are one undo step (a scrubbed numeric field).
    pub undo_group: Option<UndoGroup>,
    /// The built-in effect the edit in progress applies ([`crate::Session::edit_effect`]): the
    /// undo step it records keeps it ([`DocState::push_undo`]).
    pub(crate) effect_step: Option<&'static str>,
    /// For Object → Transform → Transform Again (⌘D): what the last transformation was. A
    /// transform command keeps the `copy`, `typeAreas` and `patterns` it used, and `strokes` and
    /// `corners` when it scales; a drag keeps the params of its last preview with the values that
    /// preview noted ([`Session::note_journal`]).
    pub last_transform: Option<LastTransform>,
    /// The current history state's repeat value, saved when a history move preserves the live
    /// value or when a transform updates the live value without a history edit. `None` uses the
    /// live value ([`crate::history::TransformAgain::at`]).
    pub(crate) history_transform_again: Option<TransformAgain>,
    /// What Transform Again repeats as a later step of the running batch, or of the next batch of the same action:
    /// the last transform its steps made. `None` until a step transforms something. The next batch that
    /// starts on its own clears it.
    pub(crate) batch_transform_again: Option<TransformAgain>,
    /// The last captured live repeat, shared by consecutive history entries.
    cached_transform_again: TransformAgain,
    /// What Select → Reselect repeats, including the selection modes used by the reference.
    pub last_selection_cmd: Option<LastSelectionCommand>,
    /// The saved selection last recalled (`select.recall`), which Select → Update Selection
    /// changes. It is not saved with the file, and a recall is not an undo step.
    pub recalled_selection: RecalledSelection,
    /// Marked dimensions for resize snapping in this open document.
    pub(crate) snap_size_reference: Option<[f64; 2]>,
    /// Process-unique id of this open document (tab indices shift when tabs close).
    pub uid: u64,
    /// When the document last became the current one: a larger value is more recent
    /// ([`Session::front_order`]). It is not saved.
    pub(crate) activated: u64,
    /// How many times File → Revert replaced the document's content in its tab
    /// ([`Session::replace_document`]). Work started for the document (a file read for Place, a
    /// pasted bitmap) is dropped when this has changed by the time it finishes; edits do not
    /// change it, and a batch that fails puts it back with the document.
    pub reverts: u64,
    /// Ordering of prepared and successfully remembered screen exports, scoped to this document.
    pub(crate) exports_started: u64,
    pub(crate) exports_remembered: u64,
    /// The last export, or change to the export settings, that set their folder or Open Location, numbered like the two above.
    pub(crate) export_folder_remembered: u64,
    /// Advances when Undo, Redo or a canceled undo group restores an older document snapshot. The same node ID can name different objects
    /// across that boundary.
    pub history_restores: u64,
    /// The node IDs freed each time leaving symbol editing with no change took back the step that
    /// entered it: what that step made had one of these, which new nodes can take.
    pub(crate) symbol_entries_taken_back: Vec<std::ops::Range<u64>>,
    /// Identity stamps for recorded SVG Source targets, kept through ordinary deletion for Undo.
    pub(crate) svg_source_targets: std::collections::BTreeMap<NodeId, u64>,
    /// `Weak`s to the selection snapshots of canceled interactions ([`crate::Session::cancel_interaction`]) that
    /// something else held a `Weak` to, also when their previews changed only the tool's paints and left the document
    /// in place, each with the new-art fill and stroke the interaction began with. [`DocState::was_canceled`] tells
    /// whether an interaction is among them. A commit adds nothing. It is not saved.
    canceled_interactions: Vec<(std::sync::Weak<Selection>, Paint, Paint)>,
    /// The step of the last edit when that edit left the document as it was, so that no step was recorded
    /// ([`DocState::record_unchanged_step`]). The next edit or command clears it. It is not saved.
    pub(crate) unchanged_step: Option<Box<EditStep>>,
    /// Whether laying the document out after a change of the Language packs failed, so its threads
    /// flow again the next time it is measured ([`DocState::measuring_failed`]). It is not saved.
    pub(crate) threads_wait_for_packs: bool,
    /// Advances when a canceled interaction, Exit Symbol Editing Mode taking
    /// back the entering step, Discard Empty Type taking back the step that made the text, a failed
    /// `command.batch`, or a command that panicked puts back an older document snapshot. A canceled plug-in run advances it
    /// when its calls changed the document. A preview advances it when it discards an earlier preview
    /// that allocated node IDs, or fails after discarding an earlier preview's document change.
    /// A command run during a tool interaction advances it when it sets aside a preview that allocated
    /// node IDs.
    /// The same node ID can name different objects across that boundary.
    pub rollbacks: u64,
    /// Preferences › User Interface › Open Documents As Tabs when the document opened: cleared,
    /// the UI opens it in a floating window of its own.
    pub opened_as_tab: bool,
    /// View Opacity Mask (Alt-click the mask thumbnail): the masked object whose mask the canvas
    /// shows alone, in greyscale, while that mask is edited (see [`DocState::shown_mask`]).
    pub mask_view: Option<NodeId>,
    /// Check Spelling's Ignore All: the words (as craft-proof keys them, lower case) a spelling
    /// check of this document skips. Kept while the document is open: not saved, not undoable.
    pub spelling_ignored: std::collections::BTreeSet<String>,
    /// The document's Action Studio list: the commands recorded as they run, with the panel's
    /// groups and locks. Stored in an `Arc` so cloning `DocState` for batch rollback is O(1).
    /// Kept while the document is open: not saved, not undoable.
    pub action_studio: Arc<vectorcraft_doc::ActionStudio>,
    /// The latest recorded hand-drawn stroke with Keep Selected off.
    pub(crate) pending_stroke: Option<crate::cmd::actionstudio::PendingStroke>,
    /// The document's explicit transparency grid choice, if set. Saved outside undo history.
    pub(crate) transparency_grid: Option<bool>,
    /// View → Show Missing Links: transient canvas decoration, never document artwork.
    pub show_missing_links: bool,
    /// Last worker scan, tied to the exact document snapshot it inspected.
    pub missing_link_markers: Option<(Arc<Document>, Vec<NodeId>)>,
    /// What the link watch's worker last found of the contents of the linked files, for the desktop views.
    pub(crate) link_contents: Arc<crate::cmd::links::LinkContents>,
    /// The format Save writes ([`cmd::fileio::SAVE_FORMATS`]): the one the document was opened
    /// from or last saved as.
    pub format: &'static str,
    /// Sizing chosen when opening an SVG, reused by Save and File → Revert.
    /// Documents not opened from SVG keep Legacy sizing.
    pub svg_open_sizing: vectorcraft_svg::ImportSizing,
    /// The SVG opened from its native editing data.
    pub svg_open_restored: bool,
    /// Restored SVG output used physical dimensions, independently of the native ruler units.
    pub svg_open_physical: bool,
    /// That format's options as last saved (SVG options for SVG, the Save PDF settings for PDF;
    /// empty for native files): Save reuses them and `file.formatOptions` reads them back.
    pub save_options: serde_json::Map<String, Value>,
    /// The ids of the document's artboards, in order, when `save_options` were stored: the
    /// artboards their `artboard`, `artboards` and `range` named by number then
    /// ([`cmd::fileio::remembered_save_options`]).
    pub save_artboards: Vec<u32>,
    /// Opened from an older native file (former name or format version): the title says
    /// "[Converted]" and Save asks for a new name instead of overwriting it.
    pub converted: bool,
    /// The view saved into native files (`Document::last_view`); the UI keeps it current before a
    /// save and restores it when the document opens.
    pub view: Option<vectorcraft_doc::SavedView>,
    /// The id of the view's active artboard, which the UI keeps current before each command it
    /// runs: a `.ai` save or export names that artboard as the file's active one. `None`, or an
    /// artboard the document no longer has: the artboard the document opened on
    /// ([`vectorcraft_doc::Document::opened_artboard`]), else the first.
    pub active_artboard: Option<u32>,
    /// Restored by Data Recovery: the title says "[Recovered]" and Save asks where to save it
    /// (suggesting `path`, the file it was copied from) instead of overwriting that file.
    pub recovered: bool,
    /// The title Data Recovery gave the document ([`Self::mark_recovered`]).
    recovered_title: Option<String>,
    /// The document's Data Recovery copy, once one was written ([`cmd::recovery`]).
    pub recovery: Option<cmd::recovery::RecoveryCopy>,
    /// View → Show Print Tiling, per document (view state: not saved, not undoable).
    pub print_tiling: bool,
    /// The rows open in the Layers panel (view state: not undoable; native files keep it).
    pub layers_open: OpenRows,
    /// The file this document was read from, and what reading it left out (hidden text, art or
    /// layers it could not read): writing the document over that file would lose those for good,
    /// so an export or save to it asks first ([`cmd::fileio::check_not_lossy_overwrite`]). Not saved.
    pub imported_from: Option<String>,
    /// The other files it was read from, such as the further fonts of one import. An export asks before it replaces one
    /// of them too ([`cmd::fileio::overwrite_losses`]).
    pub also_imported_from: Vec<String>,
    pub import_losses: Vec<String>,
    /// The same for the other files the document was read from: its own file after a Save As, read
    /// by File › Revert while `imported_from` still holds something the document lacks. Not saved.
    pub other_losses: cmd::fileio::OtherLosses,
    /// The file its links' stored relative paths name places from: the file the document was read
    /// from, also when that file is not its own (such as a `.ai` file another app wrote). A save
    /// writes the saved file's relative paths and leaves the open document's links as they are.
    /// `None`: the document's own file. Not saved ([`crate::cmd::links::LinkBase`]).
    pub links_from: Option<String>,
    /// The id of the format of the file [`Self::links_from`], also for a template, which has no
    /// [`Self::source_file`]. `None` when it isn't known, and for a file opened with import options
    /// ([`cmd::fileio::gives_import_options`]). Not saved.
    pub links_format: Option<&'static str>,
    /// The file the document was converted from as a whole, which Save does not write back to:
    /// opening that file again brings the document to the front while it has no file of its own
    /// ([`Self::converted_from`]). `None` for a template, for a file opened with import options
    /// ([`cmd::fileio::gives_import_options`]), for a font drawing and once a save has written over
    /// the file. Not saved.
    pub source_file: Option<SourceFile>,
    /// The version of the document's own file that the app last read or wrote ([`Self::own_file_at`]).
    /// Its writes in the background share the cell. Not saved.
    pub(crate) own_file: cmd::fileio::OwnFileCell,
    /// The `textAs` the document's file was opened with (`document.open`): File › Revert reads the
    /// file again with it. Not saved.
    pub opened_text_as: vectorcraft_pdf::TextAs,
    /// The document was read from the PDF content of a PDF file that carries neither an editor's
    /// copy of its art nor a VectorCraft document, without linking its pages:
    /// opened again, it follows the PDF Text preference. Not saved.
    pub opened_from_pdf_content: bool,
    /// The document opened as the embedded preview of an Affinity file whose native data couldn't be
    /// read, which Place Object in Same Document refuses. Not saved.
    pub preview_only: bool,
    /// Transform Again after a perspective move or scale (Perspective Selection tool): the
    /// `perspective.transform` params it repeats. `None` once an ordinary transform follows.
    pub last_perspective: Option<Value>,
    /// The folders a confined (automation) caller that opened or made the document may read: the
    /// paths the document links to are looked at within them later too, when the Links panel
    /// asks about a link outside any caller's scope.
    pub opened_by: Option<Arc<file_access::AutomationRoots>>,
    /// What the commands scripts ran did to the document since the person last opened or saved it:
    /// `None` when they did nothing. The commands a script runs read and write the document's file,
    /// and read the files it links to, only as the person left them ([`DocState::as_person_left`]).
    /// Not saved.
    pub(crate) by_script: Option<ByScript>,
    /// The live-effect plug-in stages deferred while the document is drawn on screen, and the time
    /// budget of its first view ([`vectorcraft_plugins::deferred`]). Not saved.
    pub plugin_effects: vectorcraft_plugins::deferred::Deferrals,
    /// What [`DocState::any_empty_artboards`] last measured. Not saved.
    empty_artboards: std::cell::RefCell<EmptyArtboards>,
    /// What [`DocState::any_art_to_fit`] last measured. Not saved.
    art_to_fit: std::cell::RefCell<Option<ArtToFit>>,
    /// What [`DocState::clicked_art_bounds`] last measured. Not saved.
    clicked_art: std::cell::RefCell<Option<ClickedArt>>,
    /// The document as [`crate::Session::replace_document`] left it in a tab in the back, with its
    /// type measured in its own composite fonts, and the lowercased names of those fonts. When the
    /// same document comes to the front, its type set in them is not measured again. While this
    /// reference lasts, its allocation holds no other document. Not saved.
    pub(crate) measured_in_own: Option<(std::sync::Weak<Document>, std::collections::HashSet<String>)>,
    /// The document as the last edit's refresh of inline graphics left it, and what that refresh
    /// measured: the next refresh checks only the layer trees that differ from it
    /// ([`cmd::inline::refresh`]). Not saved.
    pub(crate) inline_resolved: Option<cmd::inline::Resolved>,
    /// The selected objects as [`crate::Session::select`] last checked them or the proxies last
    /// read them, with the document they were checked in ([`SelectionRecord`]). Not saved.
    pub(crate) selection_record: Option<SelectionRecord>,
    /// The objects that [`DocState::live_paint_covered_kept`] last found no face or edge of a Live
    /// Paint group among, with the document it read. Not saved.
    outside_live_paint: std::cell::RefCell<Option<OutsideLivePaint>>,
    /// The last move of the selected objects that changed nothing else they show ([`Moved`]).
    /// Not saved.
    pub moved: Option<Moved>,
    /// The object Draw Inside drew into when another document became current, with
    /// [`crate::Session::draw_mode_picks`] at that moment: Draw Inside comes back on it when this
    /// document is current again and no drawing mode was picked meanwhile
    /// ([`crate::Session::resume_draw_inside`]). Not saved.
    pub(crate) draw_inside_left: Option<(NodeId, u64)>,
    /// The document's use of fonts from the files that came with it ([`cmd::documentfonts`]); the
    /// copies of an open document share it. Not saved.
    pub(crate) document_fonts: Option<Arc<cmd::documentfonts::DocumentFonts>>,
    /// The folder, fonts, and versions from the last completed search for missing fonts
    /// ([`cmd::documentfonts`]). Not saved.
    pub(crate) looked_for_document_fonts: Option<Arc<cmd::documentfonts::CompletedSearch>>,
}

/// Objects that hold no face or edge of a Live Paint group that counts with its group
/// ([`cmd::live_paint_covered`] is empty for them), with the document they were read in, held as
/// [`EmptyArtboards::doc`] holds it.
#[derive(Clone, Debug)]
struct OutsideLivePaint {
    doc: std::sync::Weak<Document>,
    ids: Vec<NodeId>,
}

/// A move of whole objects that took document `from` to document `to`: each object the selection
/// shows, the key object and the key anchor included, is the one in `from` moved by `by`, and
/// nothing else they are drawn from changed (no member snapped to the pixel grid, no blend spine
/// they follow, no pass after the edit). A view that drew the selection of `from` can
/// move what it drew by `by` instead of building it again. It holds the documents as
/// [`SelectionRecord::doc`] holds one, so a document changed in place no longer matches.
#[derive(Clone, Debug)]
pub struct Moved {
    pub from: std::sync::Weak<Document>,
    pub to: std::sync::Weak<Document>,
    pub by: craft_geom::Vec2,
    /// The selection the move was made with, which is also the selection after it.
    pub selection: Selection,
}

/// A selection of objects alone ([`objects_only`]) with the document it was checked or read in:
/// while the document and the selected objects stay the same, a command that adds objects checks
/// and reads only the added ones.
#[derive(Clone, Debug)]
pub(crate) struct SelectionRecord {
    /// The document, held as [`EmptyArtboards::doc`] holds it.
    pub(crate) doc: std::sync::Weak<Document>,
    pub(crate) objects: Vec<NodeId>,
    /// Lock Guides as it was when [`crate::Session::select`] left these objects selected; `None`
    /// when it did not.
    pub(crate) settled: Option<bool>,
    /// What the proxies read from these objects; `None` when they were not read.
    pub(crate) paints: Option<cmd::SelectionPaints>,
}

/// Whether `sel` holds selected objects and nothing else: no anchors, segments, key, target,
/// slices, ruler guides, object of a symbol instance's art, object on a path, or type paths.
pub(crate) fn objects_only(sel: &Selection) -> bool {
    sel.anchors.is_empty()
        && !sel.direction_handles
        && sel.segments.is_empty()
        && sel.key.is_none()
        && sel.target.is_none()
        && sel.slices.is_empty()
        && sel.guides.is_empty()
        && sel.key_guide.is_none()
        && sel.key_anchor.is_none()
        && sel.symbol_part.is_none()
        && sel.on_path_member.is_none()
        && sel.type_paths.is_empty()
}

/// How `after` starts with objects of `before` kept in their order: → how many objects of `after`
/// do, and the objects of `before` that are not among them, in order.
pub(crate) fn kept_from(before: &[NodeId], after: &[NodeId]) -> (usize, Vec<NodeId>) {
    let (mut at, mut kept, mut removed) = (0, 0, Vec::new());
    for id in after {
        let Some(i) = before[at..].iter().position(|b| b == id) else { break };
        removed.extend_from_slice(&before[at..at + i]);
        at += i + 1;
        kept += 1;
    }
    removed.extend_from_slice(&before[at..]);
    (kept, removed)
}

/// The objects of `ids` that are not in `of`, each named once, in order.
fn left_out(ids: &[NodeId], of: &[NodeId]) -> Vec<NodeId> {
    if ids.is_empty() {
        return vec![];
    }
    let mut out: std::collections::HashSet<NodeId> = ids.iter().copied().collect();
    for id in of {
        out.remove(id);
    }
    let mut seen = std::collections::HashSet::new();
    ids.iter().copied().filter(|id| out.contains(id) && seen.insert(*id)).collect()
}

/// What the commands scripts ran did to an open document since the person last opened or saved it
/// ([`DocState::by_script`]).
#[derive(Clone, Debug)]
pub(crate) enum ByScript {
    /// A command a script ran opened it (or made it).
    Opened,
    /// A command a script ran changed it or gave it another file: the document, its file and the
    /// file it was read from as they were before the first such command.
    Changed { doc: Arc<Document>, path: Option<String>, links_from: Option<String> },
}

/// Whether a document has an artboard for Delete Empty Artboards to delete, with the document that
/// was measured.
#[derive(Clone, Debug, Default)]
struct EmptyArtboards {
    /// The document measured. While this reference lasts, its allocation holds no other document,
    /// and `Arc::make_mut` moves a document it changes to a new allocation.
    doc: std::sync::Weak<Document>,
    outside: (u64, u64, u64),
    trim: u64,
    any: bool,
}

/// Whether an unlocked artboard of those asked about has art that Fit to Artwork Bounds fits it
/// to, with what was measured: the document (held as [`EmptyArtboards::doc`] holds it), the
/// artboards, and the generations of what the measure reads outside the document. One is kept for
/// each open document, and its weak reference keeps the measured document's allocation (not its
/// contents) until the next measure or until the document closes.
#[derive(Clone, Debug)]
struct ArtToFit {
    doc: std::sync::Weak<Document>,
    indices: Vec<usize>,
    outside: (u64, u64, u64),
    trim: u64,
    any: bool,
}

/// The bounds [`DocState::clicked_art_bounds`] measured in one version of a document, with what it
/// measured by, held as [`ArtToFit`] holds them.
#[derive(Clone, Debug)]
struct ClickedArt {
    doc: std::sync::Weak<Document>,
    outside: (u64, u64, u64),
    trim: u64,
    bounds: std::collections::HashMap<NodeId, Option<Rect>>,
}

impl ClickedArt {
    /// These bounds, when they were measured in `doc` with these inputs.
    fn of(&self, doc: &Arc<Document>, outside: (u64, u64, u64), trim: u64) -> Option<&Self> {
        (std::ptr::eq(self.doc.as_ptr(), Arc::as_ptr(doc)) && self.outside == outside && self.trim == trim).then_some(self)
    }
}

/// The document `before`, with the state that commands change without an undo step as `now` has it, for comparing batch
/// steps. It is `before` itself when both have the same state.
fn with_unrecorded_of(now: &Document, before: &Arc<Document>) -> Arc<Document> {
    let mut was = before.clone();
    cmd::distortcmds::copy_grid_view(now, &mut was);
    cmd::put_unrecorded(cmd::Unrecorded::of(now), &mut was);
    was
}

/// The generations of what measuring art reads outside the document: the plug-ins, the layout
/// inputs ([`vectorcraft_text::layout_inputs`]) and the placed files' reads, with the access to them
/// ([`vectorcraft_doc::placed_document::reads_state`]).
fn outside_inputs() -> (u64, u64, u64) {
    (vectorcraft_plugins::registry::revision(), vectorcraft_text::layout_inputs(), vectorcraft_doc::placed_document::reads_state())
}

/// The bounds an artboard fits the objects `ids` of `doc` to: where the canvas shows them, each
/// measured on its own as Fit to Artwork Bounds measures art, with its strokes, brush art and effects
/// ([`vectorcraft_render::encode::output_bounds_of`]). What the groups and layers that hold an object
/// apply to it doesn't count. A member of a compound path that [`paints_members_apart`] has the
/// compound path's appearance. For any other member of a compound path or compound shape, the whole
/// that draws it counts ([`Document::appearance_owner`]). Objects that an export draws nothing of,
/// such as guides alone, have their visual bounds. `None` when they have no bounds.
fn objects_art_bounds(doc: &Document, ids: Vec<NodeId>) -> Option<Rect> {
    let mut measured = std::collections::HashSet::new();
    let ids: Vec<NodeId> = cmd::outermost(doc, ids)
        .into_iter()
        .filter_map(|id| {
            let whole = doc.appearance_owner(doc.node(id)?);
            Some(if paints_members_apart(whole) { id } else { whole.id })
        })
        .filter(|id| measured.insert(*id))
        .collect();
    let shown = vectorcraft_doc::hit::drawn_document(doc, ids.iter().copied());
    let mut objects: Vec<Arc<_>> = ids
        .iter()
        .filter_map(|id| {
            let mut object = Arc::clone(shown.node_arc(*id)?);
            let whole = shown.appearance_owner(&object);
            if whole.id != *id {
                let look = whole.appearance.clone();
                Arc::make_mut(&mut object).appearance = look;
            }
            Some(object)
        })
        .collect();
    Document::empty_template_sublayers(&mut objects);
    let art = doc.without_template_sublayers();
    vectorcraft_render::encode::output_bounds_of(&art.symbol_boxes(), &objects).or_else(|| shown.bounds_of(&ids, true))
}

/// Does `n` paint each of its members as it would alone? A compound path does without visible effects
/// and without strokes that are aligned inside or outside or have a brush, arrowheads or a width
/// profile: those go by its whole outline. Fills and strokes that paint nothing don't count.
fn paints_members_apart(n: &vectorcraft_doc::Node) -> bool {
    use vectorcraft_doc::{AppearanceItem, StrokeAlign};
    let look = &n.appearance;
    let apart = |item: &AppearanceItem| match item {
        AppearanceItem::Stroke(s) => {
            s.align == StrokeAlign::Center && s.brush.is_none() && s.start_arrow.is_none() && s.end_arrow.is_none() && s.profile.is_none()
        }
        AppearanceItem::Fill(_) => true,
    };
    let painted = |item: &&AppearanceItem| vectorcraft_render::effects::paints(item) && item.opacity() > 0.0;
    matches!(n.kind, NodeKind::Compound { .. })
        && !look.effects.iter().any(|e| e.visible)
        && look.items.iter().filter(painted).all(|i| apart(i) && !i.effects().iter().any(|e| e.visible))
}

#[cfg(test)]
thread_local! {
    /// Tests: how many times [`DocState::any_empty_artboards`] measured a document on this thread.
    pub(crate) static EMPTY_ARTBOARD_MEASURES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Tests: how many times [`DocState::any_art_to_fit`] measured a document on this thread.
    pub(crate) static ART_TO_FIT_MEASURES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Tests: how many times [`DocState::clicked_art_bounds`] measured an object on this thread.
    pub(crate) static CLICKED_ART_MEASURES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Tests: how many times [`DocState::live_paint_covered_kept`] read the objects' groups on this thread.
    pub(crate) static LIVE_PAINT_COVER_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

static NEXT_DOC_UID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// What the Layers panel is asked to reveal ([`DocState::layers_reveal`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayersReveal {
    /// Open the layers around this row and scroll to it: it was highlighted, located or isolated.
    Row(NodeId),
    /// The current layer changed with no row highlighted: reveal that layer.
    Current(NodeId),
    /// The last selected object changed: reveal its row when Panel Options › Locate Selected
    /// Objects is on.
    Selected(NodeId),
}

/// What decides a [`LayersReveal`], as of one moment: the isolation, the highlighted rows, the
/// current layer and the last selected object of one document, with the request pending then.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LayersView {
    uid: u64,
    isolation: Option<NodeId>,
    rows: Vec<NodeId>,
    active_layer: Option<NodeId>,
    last_selected: Option<NodeId>,
    reveal: Option<LayersReveal>,
}

/// The rows open in the Layers panel: the layers, sublayers and groups that show what they hold.
/// A document opens with the ones it was saved with ([`Document::layers_open`]), else with only
/// its top-level layers open (a `.ai` another app wrote opens with none open).
#[derive(Clone, Debug, Default)]
pub struct OpenRows {
    ids: std::collections::HashSet<NodeId>,
    /// Counts the changes, so views can keep what they work out from the open rows.
    generation: u64,
}

impl OpenRows {
    /// The rows `saved` in a file, else `doc`'s top-level layers.
    fn new(doc: &Document, saved: Option<Vec<NodeId>>) -> Self {
        let ids = match saved {
            Some(ids) => ids.into_iter().collect(),
            None => doc.layers.iter().map(|l| l.id).collect(),
        };
        Self { ids, generation: 0 }
    }
    pub fn contains(&self, id: NodeId) -> bool {
        self.ids.contains(&id)
    }
    /// Open or close row `id`.
    pub fn set(&mut self, id: NodeId, open: bool) {
        let changed = if open { self.ids.insert(id) } else { self.ids.remove(&id) };
        self.generation += u64::from(changed);
    }
    /// Changes so far: the same number means the same open rows.
    pub fn generation(&self) -> u64 {
        self.generation
    }
    /// What a native file keeps of the open rows: those of `doc` that hold others, in id order;
    /// `None` when they are the default (only the top-level layers).
    pub fn saved(&self, doc: &Document) -> Option<Vec<NodeId>> {
        let mut ids = vec![];
        doc.walk(|n| {
            if n.children().is_some() && self.ids.contains(&n.id) {
                ids.push(n.id);
            }
        });
        ids.sort_unstable();
        let mut layers: Vec<NodeId> = doc.layers.iter().map(|l| l.id).collect();
        layers.sort_unstable();
        (ids != layers).then_some(ids)
    }
}

/// The saved selection last recalled, which Select → Update Selection changes. The Select commands
/// give each saved selection an id for the session and keep the ids for every version of the
/// document's saved selections they make or read, so the recalled one is found again after Edit
/// Selection…, Undo and Redo. A version that nothing holds any more (neither the document nor its
/// undo history) is dropped the next time a version is added.
#[derive(Clone, Debug, Default)]
pub struct RecalledSelection {
    /// The recalled saved selection's id.
    id: Option<u64>,
    /// Each version of the saved selections (identified by its allocation), with the id of each saved
    /// selection in it.
    versions: Vec<(std::sync::Weak<Vec<vectorcraft_doc::SavedSelection>>, Vec<u64>)>,
    /// The last id given.
    last: u64,
}

impl RecalledSelection {
    /// The ids of `list`'s saved selections; a version not met before gets new ones.
    pub(crate) fn ids(&mut self, list: &vectorcraft_doc::Shared<Vec<vectorcraft_doc::SavedSelection>>) -> Vec<u64> {
        let version = vectorcraft_doc::Shared::downgrade(list);
        if let Some((_, ids)) = self.versions.iter().find(|(v, _)| v.ptr_eq(&version)) {
            return ids.clone();
        }
        let ids: Vec<u64> = (0..list.len()).map(|_| self.new_id()).collect();
        self.remember(list, ids.clone());
        ids
    }
    /// An id no saved selection has had.
    pub(crate) fn new_id(&mut self) -> u64 {
        self.last += 1;
        self.last
    }
    /// Keep `ids` as those of `list`'s saved selections, dropping versions nothing holds any more.
    pub(crate) fn remember(&mut self, list: &vectorcraft_doc::Shared<Vec<vectorcraft_doc::SavedSelection>>, ids: Vec<u64>) {
        let version = vectorcraft_doc::Shared::downgrade(list);
        self.versions.retain(|(v, _)| v.strong_count() > 0 && !v.ptr_eq(&version));
        self.versions.push((version, ids));
    }
    /// Whether both lists have known ids and those ids differ.
    fn ids_differ(
        &self,
        a: &vectorcraft_doc::Shared<Vec<vectorcraft_doc::SavedSelection>>,
        b: &vectorcraft_doc::Shared<Vec<vectorcraft_doc::SavedSelection>>,
    ) -> bool {
        if vectorcraft_doc::Shared::ptr_eq(a, b) {
            return false;
        }
        let known = |list| {
            let version = vectorcraft_doc::Shared::downgrade(list);
            self.versions.iter().find(|(v, _)| v.ptr_eq(&version)).map(|(_, ids)| ids)
        };
        known(a).zip(known(b)).is_some_and(|(a, b)| a != b)
    }
    /// Recall the saved selection at `index` in `list`.
    pub(crate) fn recall(&mut self, list: &vectorcraft_doc::Shared<Vec<vectorcraft_doc::SavedSelection>>, index: usize) {
        self.id = self.ids(list).get(index).copied();
    }
    /// Where the recalled saved selection is in `list`, if `list` holds it.
    pub fn index_in(&self, list: &vectorcraft_doc::Shared<Vec<vectorcraft_doc::SavedSelection>>) -> Option<usize> {
        let id = self.id?;
        let version = vectorcraft_doc::Shared::downgrade(list);
        let (_, ids) = self.versions.iter().find(|(v, _)| v.ptr_eq(&version))?;
        ids.iter().position(|&x| x == id).filter(|&i| i < list.len())
    }
}

/// The documents that changes that are not edits to save (Puppet Warp pins dropped, Edit Text ended,
/// type laid out again after a font change) replaced, each counted as having the content of the
/// document it was replaced by ([`DocState::change_unsaved`]). Each chain of such changes is kept
/// while its last document is held: type measured again in a state Undo brought back does not
/// forget the state Redo returns to, which a save taken before may name. A document that nothing
/// holds any more is dropped the next time one is added.
#[derive(Clone, Debug, Default)]
struct SameContent {
    /// Each chain: the document its last change made, and the documents with its content that its
    /// changes replaced, oldest first.
    chains: Vec<(std::sync::Weak<Document>, Vec<std::sync::Weak<Document>>)>,
}

impl SameContent {
    /// Note that `now` replaced `before` without a change to its content.
    fn replaced(&mut self, before: std::sync::Weak<Document>, now: &Arc<Document>) {
        self.chains.retain(|(last, _)| last.strong_count() > 0);
        let at = self.chains.iter().position(|(last, _)| last.ptr_eq(&before));
        let (last, replaced) = match at {
            Some(i) => &mut self.chains[i],
            None => {
                self.chains.push((before.clone(), vec![]));
                let Some(chain) = self.chains.last_mut() else { return };
                chain
            }
        };
        replaced.retain(|d| d.strong_count() > 0);
        if before.strong_count() > 0 {
            replaced.push(before);
        }
        *last = Arc::downgrade(now);
    }
    /// Whether `doc` is one of the documents with the content of `now`.
    fn holds(&self, now: &Arc<Document>, doc: &Arc<Document>) -> bool {
        self.chains.iter().any(|(last, replaced)| {
            std::ptr::eq(last.as_ptr(), Arc::as_ptr(now)) && replaced.iter().any(|d| std::ptr::eq(d.as_ptr(), Arc::as_ptr(doc)))
        })
    }
    /// Whether `a` and `b` have the same content: they are one document, or one chain holds both.
    fn same(&self, a: &Arc<Document>, b: &Arc<Document>) -> bool {
        let holds = |(last, replaced): &(std::sync::Weak<Document>, Vec<std::sync::Weak<Document>>), doc: &Arc<Document>| {
            std::iter::once(last).chain(replaced).any(|d| std::ptr::eq(d.as_ptr(), Arc::as_ptr(doc)))
        };
        Arc::ptr_eq(a, b) || self.chains.iter().any(|chain| holds(chain, a) && holds(chain, b))
    }
}

/// A document with the content it had when this was taken ([`DocState::content_stamp`]), for work that
/// goes on later and no longer fits a document edited meanwhile, such as a file picked for it. The
/// document's revision does not tell: type laid out again at the end of the fonts' first scan moves it
/// too.
#[derive(Clone, Debug)]
pub struct ContentStamp {
    uid: u64,
    doc: Arc<Document>,
}

impl DocState {
    /// The document with its content now, to compare with [`DocState::has_content`].
    pub fn content_stamp(&self) -> ContentStamp {
        ContentStamp { uid: self.uid, doc: Arc::clone(&self.doc) }
    }

    /// Whether this is the document `stamp` was taken of, with the same content
    /// ([`DocState::same_content`]).
    pub fn has_content(&self, stamp: &ContentStamp) -> bool {
        self.uid == stamp.uid && self.same_content(&stamp.doc)
    }

    /// [`DocState::revision`] without the revisions that only laid type out again in the fonts
    /// ([`crate::Session::poll_fonts`]), which the Type tool's selection follows to another frame. It
    /// moves on every other change, also of the selection, so a pick armed on the document as it is
    /// compares it.
    pub fn revision_but_for_type(&self) -> u64 {
        self.revision.saturating_sub(self.type_revisions)
    }

    /// Keep the document fonts used by this document alive while a snapshot uses them.
    pub fn document_fonts(&self) -> Option<Arc<cmd::documentfonts::DocumentFonts>> {
        cmd::documentfonts::snapshot_fonts(self)
    }

    /// How many times Export for Screens settings were prepared for this document. The document keeps
    /// the settings of the export prepared last, also when an earlier one is written after it
    /// ([`cmd::fileio::ScreenExportSettings::remember`]).
    pub fn screen_exports_started(&self) -> u64 {
        self.exports_started
    }

    /// The document on the current history row, before any interaction preview.
    pub fn history_document(&self) -> &Arc<Document> {
        self.interaction.as_ref().map_or(&self.doc, |it| &it.doc)
    }

    pub(crate) fn note_history_restore(&mut self, previous_next_id: u64) {
        self.history_restores += 1;
        self.take_freed_svg_source_targets(previous_next_id);
    }

    /// Take stamps for ordinary IDs freed by restoring an earlier document. Later entries of the Action
    /// Studio list no longer name the objects that had them.
    pub(crate) fn take_freed_svg_source_targets(&mut self, previous_next_id: u64) -> Vec<(NodeId, u64)> {
        let next_id = self.doc.peek_next_id();
        if next_id >= previous_next_id {
            return Vec::new();
        }
        vectorcraft_doc::ActionStudio::note_undone(&mut self.action_studio, next_id);
        self.svg_source_targets.extract_if(NodeId(next_id)..NodeId(previous_next_id), |_, _| true).collect()
    }

    /// The document's transparency grid visibility, inheriting the preference when unset.
    pub fn transparency_grid_enabled(&self, default: bool) -> bool {
        self.transparency_grid.unwrap_or(default)
    }

    /// Cached missing links still present and visible in the current art. Geometry-only edits
    /// keep their markers moving with the objects; relinking or embedding drops them immediately.
    pub fn marked_missing_links(&self) -> Vec<NodeId> {
        if !self.show_missing_links {
            return vec![];
        }
        let Some((before, ids)) = &self.missing_link_markers else { return vec![] };
        fn link(n: &vectorcraft_doc::Node) -> Option<&vectorcraft_doc::LinkInfo> {
            match &n.kind {
                NodeKind::Image(im) => im.link.as_ref(),
                NodeKind::PlacedDocument(p) => Some(&p.link),
                _ => None,
            }
        }
        ids.iter()
            .copied()
            .filter(|id| {
                let old = before.node(*id).and_then(link);
                let now = self.doc.node(*id).and_then(link);
                now.is_some() && now == old && self.doc.is_visible(*id)
            })
            .collect()
    }

    pub fn new(mut doc: Document, path: Option<String>) -> Self {
        doc.ensure_canvas_center();
        let active_layer = doc.default_layer();
        // Saved view state lives here while the document is open (saves write it back).
        let view = doc.last_view.take();
        let action_studio = Arc::new(vectorcraft_doc::ActionStudio::default());
        let transparency_grid = doc.transparency_grid.take();
        let saved_open = doc.layers_open.take();
        let layers_open = OpenRows::new(&doc, saved_open);
        // Type not measured yet is measured in the fonts now as the document opens: a document
        // measured before (New Document from State) keeps when, and is measured again when that
        // was before the fonts changed ([`crate::Session::poll_fonts`]).
        if doc.type_measured.get() == 0 {
            doc.type_measured.set(crate::cmd::fonts::generation());
        }
        let doc = Arc::new(doc);
        Self {
            saved_doc: doc.clone(),
            script_save_dates: None,
            unsaved_changes: SameContent::default(),
            doc,
            selection: Selection::default(),
            history: History { limit: 500, ..Default::default() },
            path,
            revision: 1,
            type_revisions: 0,
            selections: 0,
            active_layer,
            layer_rows: vec![],
            layers_reveal: None,
            variables_highlight: None,
            new_type_attrs: Default::default(),
            variables_sort: Default::default(),
            selected_swatches: Default::default(),
            isolation: None,
            isolation_changes: Default::default(),
            global_edit: None,
            similar_outlines: Default::default(),
            global_edit_support: Default::default(),
            global_edit_forms: Default::default(),
            interaction: None,
            undo_group: None,
            effect_step: None,
            last_transform: None,
            history_transform_again: None,
            batch_transform_again: None,
            cached_transform_again: TransformAgain::default(),
            last_selection_cmd: None,
            recalled_selection: RecalledSelection::default(),
            snap_size_reference: None,
            uid: NEXT_DOC_UID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            activated: 0,
            reverts: 0,
            exports_started: 0,
            exports_remembered: 0,
            export_folder_remembered: 0,
            history_restores: 0,
            symbol_entries_taken_back: Vec::new(),
            svg_source_targets: Default::default(),
            canceled_interactions: Vec::new(),
            unchanged_step: None,
            threads_wait_for_packs: false,
            rollbacks: 0,
            opened_as_tab: true,
            mask_view: None,
            spelling_ignored: Default::default(),
            action_studio,
            pending_stroke: None,
            transparency_grid,
            show_missing_links: false,
            missing_link_markers: None,
            link_contents: Default::default(),
            format: "vectorcraft",
            svg_open_sizing: vectorcraft_svg::ImportSizing::Legacy,
            svg_open_restored: false,
            svg_open_physical: false,
            save_options: Default::default(),
            save_artboards: vec![],
            converted: false,
            view,
            active_artboard: None,
            recovered: false,
            recovered_title: None,
            recovery: None,
            print_tiling: false,
            layers_open,
            imported_from: None,
            also_imported_from: vec![],
            import_losses: vec![],
            other_losses: Default::default(),
            links_from: None,
            links_format: None,
            source_file: None,
            own_file: Default::default(),
            opened_text_as: Default::default(),
            opened_from_pdf_content: false,
            preview_only: false,
            last_perspective: None,
            opened_by: file_access::current(),
            by_script: None,
            empty_artboards: Default::default(),
            plugin_effects: Default::default(),
            art_to_fit: Default::default(),
            clicked_art: Default::default(),
            measured_in_own: None,
            inline_resolved: None,
            selection_record: None,
            outside_live_paint: Default::default(),
            moved: None,
            draw_inside_left: None,
            document_fonts: None,
            looked_for_document_fonts: None,
        }
    }
    /// The [`SelectionRecord`] of the selection now: `None` when the document or the selected
    /// objects changed since it was made, or when anything besides whole objects is selected
    /// ([`objects_only`]). Only a new [`Document`] makes the record stale: the document's new art
    /// is the one state that changes in place and matters to it, and [`crate::Session::select`]
    /// checks the whole selection while there is new art.
    pub(crate) fn selection_record(&self) -> Option<&SelectionRecord> {
        self.selection_record
            .as_ref()
            .filter(|r| std::ptr::eq(r.doc.as_ptr(), Arc::as_ptr(&self.doc)) && objects_only(&self.selection) && r.objects == self.selection.objects)
    }
    /// What the proxies read from the selected objects, when the [`SelectionRecord`] of the
    /// selection now holds it.
    pub(crate) fn selection_paints(&self) -> Option<&cmd::SelectionPaints> {
        self.selection_record().and_then(|r| r.paints.as_ref())
    }
    /// The faces and edges of Live Paint groups among `ids` that count with their group
    /// ([`cmd::live_paint_covered`]). An empty answer is kept for this version of the document and
    /// these objects, so the proxies and the Stroke panel, which ask on every frame, read the
    /// objects' groups once after an edit.
    pub(crate) fn live_paint_covered_kept(&self, ids: &[NodeId]) -> std::collections::HashSet<NodeId> {
        let kept = |k: &OutsideLivePaint| std::ptr::eq(k.doc.as_ptr(), Arc::as_ptr(&self.doc)) && k.ids == ids;
        if self.outside_live_paint.try_borrow().is_ok_and(|k| k.as_ref().is_some_and(kept)) {
            return std::collections::HashSet::new();
        }
        #[cfg(test)]
        LIVE_PAINT_COVER_READS.with(|c| c.set(c.get() + 1));
        let covered = cmd::live_paint_covered(&self.doc, ids);
        if covered.is_empty()
            && let Ok(mut k) = self.outside_live_paint.try_borrow_mut()
        {
            *k = Some(OutsideLivePaint { doc: Arc::downgrade(&self.doc), ids: ids.to_vec() });
        }
        covered
    }
    /// Keep the [`SelectionRecord`] of the selection that [`crate::Session::select`] left, with
    /// Lock Guides `guides_locked`. `record` is the record of the selection before, in the same
    /// document: the objects that leave the selection are taken out of its paints and the objects
    /// that join it are read into them, unless that reads more objects than reading the selection
    /// again would, counting the contents of groups and containers on both sides
    /// ([`cmd::SelectionPaints::reads_no_more_than`]), or the paints left can't be told apart
    /// without reading them again.
    pub(crate) fn record_selection(&mut self, record: Option<SelectionRecord>, guides_locked: bool) {
        if !objects_only(&self.selection) {
            self.selection_record = None;
            return;
        }
        let objects = &self.selection.objects;
        self.selection_record = Some(match record {
            Some(mut r) => {
                if let Some(p) = &mut r.paints {
                    let (kept, removed) = kept_from(&r.objects, objects);
                    let gone = left_out(&removed, objects);
                    let joined = left_out(&objects[kept..], &r.objects);
                    let changed = [gone.as_slice(), joined.as_slice()].concat();
                    if !cmd::SelectionPaints::reads_no_more_than(&self.doc, &changed, objects) || !p.remove(&self.doc, &gone) {
                        r.paints = None;
                    } else {
                        p.add(&self.doc, &joined);
                    }
                }
                r.objects.clone_from(objects);
                r.settled = Some(guides_locked);
                r
            }
            None => SelectionRecord { doc: Arc::downgrade(&self.doc), objects: objects.clone(), settled: Some(guides_locked), paints: None },
        });
    }

    /// The file the document was converted from ([`Self::source_file`]), until a save gives the
    /// document a file of its own.
    pub fn converted_from(&self) -> Option<&SourceFile> {
        self.source_file.as_ref().filter(|_| self.path.is_none())
    }

    /// The document, its file and the file it was read from as the person last left them, for the
    /// commands scripts run ([`DocState::by_script`]): `None` for a document a script's command
    /// opened.
    pub(crate) fn as_person_left(&self) -> Option<(&Arc<Document>, Option<&str>, Option<&str>)> {
        match &self.by_script {
            None => Some((&self.doc, self.path.as_deref(), self.links_from.as_deref())),
            Some(ByScript::Opened) => None,
            Some(ByScript::Changed { doc, path, links_from }) => Some((doc, path.as_deref(), links_from.as_deref())),
        }
    }

    /// Notes what a command a script ran did to the document, which was `was` (the document, its
    /// file and the file it was read from) before the command ran, or not open when `was` is
    /// `None`. The first change is kept until the person saves the document.
    pub(crate) fn note_script_command(&mut self, was: Option<(&Arc<Document>, &Option<String>, &Option<String>)>) {
        if self.by_script.is_some() {
            return;
        }
        let Some((doc, path, links_from)) = was else {
            self.by_script = Some(ByScript::Opened);
            return;
        };
        if !Arc::ptr_eq(doc, &self.doc) || *path != self.path || *links_from != self.links_from {
            self.by_script = Some(ByScript::Changed { doc: doc.clone(), path: path.clone(), links_from: links_from.clone() });
        }
    }
    /// `measure`'s answer for this document while its external measurement inputs stay the same.
    /// The selection and the view leave this answer intact.
    pub(crate) fn any_empty_artboards(&self, measure: impl FnOnce(&Document) -> bool) -> bool {
        let (outside, trim) = (outside_inputs(), vectorcraft_render::effects::stroke::trim_key());
        let Ok(mut last) = self.empty_artboards.try_borrow_mut() else {
            return measure(&self.doc);
        };
        if !std::ptr::eq(last.doc.as_ptr(), Arc::as_ptr(&self.doc)) || last.outside != outside || last.trim != trim {
            #[cfg(test)]
            EMPTY_ARTBOARD_MEASURES.with(|c| c.set(c.get() + 1));
            *last = EmptyArtboards { doc: Arc::downgrade(&self.doc), outside, trim, any: measure(&self.doc) };
        }
        last.any
    }
    /// Whether an unlocked artboard of `indices` has art that Fit to Artwork Bounds fits it to. A
    /// menu asks on every frame it is open, and measuring builds the solids of 3D effects, so the
    /// answer is kept for this version of the document and those artboards, and a change of the
    /// selection or the view keeps it. It is measured again when what the measure reads outside the
    /// document changes. Those inputs include the installed plug-ins, the fonts and hyphenation
    /// exceptions, the placed files read, let go or allowed to be read, and stroke trimming.
    pub fn any_art_to_fit(&self, indices: &[usize]) -> bool {
        self.any_art_to_fit_with(indices, outside_inputs())
    }
    /// [`Self::any_art_to_fit`], with `outside` the generations of the plug-ins, the layout inputs
    /// ([`vectorcraft_text::layout_inputs`]) and the placed files' reads
    /// ([`vectorcraft_doc::placed_document::reads_state`]).
    pub(crate) fn any_art_to_fit_with(&self, indices: &[usize], outside: (u64, u64, u64)) -> bool {
        let trim = vectorcraft_render::effects::stroke::trim_key();
        // Measuring runs renderer and plug-in code; should it ever ask again while measuring, it
        // is measured without being kept rather than borrowed twice.
        let Ok(mut last) = self.art_to_fit.try_borrow_mut() else {
            return self.measure_art_to_fit(indices);
        };
        if let Some(k) = last.as_ref()
            && std::ptr::eq(k.doc.as_ptr(), Arc::as_ptr(&self.doc))
            && k.indices == indices
            && k.outside == outside
            && k.trim == trim
        {
            return k.any;
        }
        #[cfg(test)]
        ART_TO_FIT_MEASURES.with(|c| c.set(c.get() + 1));
        let any = self.measure_art_to_fit(indices);
        *last = Some(ArtToFit { doc: Arc::downgrade(&self.doc), indices: indices.to_vec(), outside, trim, any });
        any
    }
    /// [`Self::any_art_to_fit`], measured now, without template sublayers as the fit measures it.
    fn measure_art_to_fit(&self, indices: &[usize]) -> bool {
        let art = self.doc.without_template_sublayers();
        let unlocked = indices.iter().filter_map(|i| art.artboards.get(*i)).filter(|a| !a.locked);
        let mut rects = unlocked.map(|a| a.rect).peekable();
        rects.peek().is_some() && vectorcraft_render::encode::has_art_on_any(&vectorcraft_render::encode::sized_document(&art), rects)
    }
    /// The bounds Fit to Selected Art fits an artboard to: those of the selected objects
    /// ([`objects_art_bounds`]). `None` when they have none.
    pub fn selected_art_bounds(&self) -> Option<Rect> {
        objects_art_bounds(&self.doc, self.selection.objects.clone())
    }
    /// The bounds the Artboard tool's click on object `id` of `doc` fits an artboard to
    /// ([`objects_art_bounds`]). The tool asks for its cursor on every move over art, so the answers
    /// are kept for a version of the document while what they read outside it stays as it is.
    pub(crate) fn clicked_art_bounds(&self, doc: &Arc<Document>, id: NodeId) -> Option<Rect> {
        let (outside, trim) = (outside_inputs(), vectorcraft_render::effects::stroke::trim_key());
        let kept = self.clicked_art.borrow().as_ref().and_then(|k| k.of(doc, outside, trim).and_then(|k| k.bounds.get(&id).copied()));
        if let Some(bounds) = kept {
            return bounds;
        }
        #[cfg(test)]
        CLICKED_ART_MEASURES.with(|c| c.set(c.get() + 1));
        let bounds = objects_art_bounds(doc, vec![id]);
        let mut last = self.clicked_art.borrow_mut();
        if last.as_ref().is_none_or(|k| k.of(doc, outside, trim).is_none()) {
            *last = Some(ClickedArt { doc: Arc::downgrade(doc), outside, trim, bounds: Default::default() });
        }
        if let Some(k) = last.as_mut() {
            k.bounds.insert(id, bounds);
        }
        bounds
    }
    /// Whether the document has a size marked for resizes to snap to (`select.markSizeReference`).
    pub fn has_size_reference(&self) -> bool {
        self.snap_size_reference.is_some()
    }
    /// Unsaved changes: the document differs from the saved one (selection changes and changes that
    /// are not edits to save don't count, [`DocState::same_content`]).
    pub fn is_dirty(&self) -> bool {
        !self.same_content(&self.saved_doc)
    }
    /// Whether `doc`, the document now or the one a preview on show started from, has the content of
    /// the saved one.
    pub(crate) fn is_saved(&self, doc: &Arc<Document>) -> bool {
        self.unsaved_changes.same(&self.saved_doc, doc)
    }
    /// Record the current document as saved.
    pub fn mark_saved(&mut self) {
        self.saved_doc = self.doc.clone();
    }
    /// Record `snapshot` (the document as a background save took it) as saved: edits made since
    /// keep the document modified.
    pub fn mark_saved_as(&mut self, snapshot: &Arc<Document>) {
        self.saved_doc = snapshot.clone();
    }
    /// Whether `doc` counts as having the content of the document now: it is the document, or one
    /// that changes that are not edits to save replaced since ([`DocState::change_unsaved`]).
    pub fn same_content(&self, doc: &Arc<Document>) -> bool {
        Arc::ptr_eq(&self.doc, doc) || self.unsaved_changes.holds(&self.doc, doc)
    }
    /// Whether the document has the same content and the same layer object for each id, or the
    /// same node if it has no layer object. A member edit or layout replaces its enclosing object,
    /// whose bounds determine whether its members are on a locked artboard.
    pub fn same_objects(&self, doc: &Arc<Document>, ids: &[NodeId]) -> bool {
        let object = |doc: &Document, id: &NodeId| doc.layer_object(*id).or_else(|| doc.node(*id)).map(std::ptr::from_ref);
        Arc::ptr_eq(&self.doc, doc) || (self.same_content(doc) && ids.iter().all(|id| object(&self.doc, id) == object(doc, id)))
    }
    /// The document a save or a recovery copy writes: the one now, or while a dialog's live preview
    /// is on show ([`Interaction::dialog_preview`]) the one the preview started from, since the
    /// dialog has not confirmed its values.
    pub fn confirmed_doc(&self) -> &Arc<Document> {
        self.interaction.as_ref().filter(|it| it.dialog_preview).map_or(&self.doc, |it| &it.doc)
    }
    /// Whether [`DocState::confirmed_doc`] has unsaved changes: [`DocState::is_dirty`] without what
    /// only a dialog's live preview shows.
    pub fn has_unsaved_work(&self) -> bool {
        !self.confirmed_same_content(&self.saved_doc)
    }
    /// Whether `doc` counts as having the content of [`DocState::confirmed_doc`]. A change that is
    /// not an edit to save can replace the document on show and the saved one while the preview's
    /// baseline stays, so either can be the later one.
    pub fn confirmed_same_content(&self, doc: &Arc<Document>) -> bool {
        self.unsaved_changes.same(self.confirmed_doc(), doc)
    }
    /// Make a change that is not an edit to save with `f`, without an undo step: editing state that
    /// is never saved, or type laid out again after a font scan (which can also refit the frame of
    /// Auto Size area type). A saved document stays saved, and a save or recovery copy taken of the
    /// document before counts as having its content ([`DocState::same_content`]).
    pub(crate) fn change_unsaved(&mut self, f: impl FnOnce(&mut Arc<Document>)) {
        let saved = !self.is_dirty();
        let before = Arc::downgrade(&self.doc);
        f(&mut self.doc);
        if !std::ptr::eq(before.as_ptr(), Arc::as_ptr(&self.doc)) {
            self.unsaved_changes.replaced(before, &self.doc);
        }
        if saved {
            self.mark_saved();
        }
    }
    /// Change the dates a save stamps with `f`, which is not an edit: an interaction that has not
    /// changed the document goes on from the stamped one, so it records no undo step for the dates,
    /// and the document before counts as having the content of the one now
    /// ([`DocState::same_content`]).
    pub(crate) fn stamp_dates(&mut self, f: impl FnOnce(&mut Arc<Document>)) {
        if let Some(it) = &self.interaction
            && self.interaction_is_unchanged(it)
        {
            let baseline = it.doc.clone();
            self.restore_equivalent_document(&baseline);
        }
        // A weak pointer, so a document nothing else holds gets its dates without a copy.
        let before = Arc::downgrade(&self.doc);
        f(&mut self.doc);
        if crate::file_access::in_script_command()
            && let Some(at) = self.doc.metadata.modified
        {
            self.script_save_dates.get_or_insert((at, at)).1 = at;
        }
        if std::ptr::eq(before.as_ptr(), Arc::as_ptr(&self.doc)) {
            return;
        }
        if let Some(it) = &mut self.interaction
            && std::ptr::eq(Arc::as_ptr(&it.doc), before.as_ptr())
        {
            it.doc = self.doc.clone();
        }
        self.history.rebind_bookmarks(before.as_ptr(), &self.doc);
        self.unsaved_changes.replaced(before, &self.doc);
    }
    /// The document an undo step brings back for `start`, a document from before: the saved one
    /// when a save stamped its dates on `start` without an edit between, else `start`.
    pub(crate) fn saved_from(&self, start: &Arc<Document>) -> Arc<Document> {
        if self.unsaved_changes.holds(&self.saved_doc, start) { self.saved_doc.clone() } else { start.clone() }
    }

    /// Record `command` with `params` in the Action Studio list under `label`. `ran_on_stroke` is the
    /// entry of the stroke it ran on. `stroke_art` is the art this command drew or changed, when it is
    /// itself a hand-drawn stroke with Keep Selected off. `made` is what it made ([`vectorcraft_doc::LiveEntry::made`]).
    pub(crate) fn record_live_entry(
        &mut self,
        label: &str,
        command: &str,
        params: serde_json::Value,
        ran_on_stroke: Option<u64>,
        stroke_art: Option<NodeId>,
        made: Vec<vectorcraft_doc::MadeArt>,
    ) -> Option<crate::journal::LiveTakeBack> {
        let recorded =
            Arc::make_mut(&mut self.action_studio).record_tracked_with_art(label.to_owned(), command.to_owned(), params, ran_on_stroke, made)?;
        let previous_stroke =
            recorded.id.zip(stroke_art).and_then(|(entry, art)| self.pending_stroke.replace(cmd::actionstudio::PendingStroke { entry, art }));
        Some(crate::journal::LiveTakeBack { doc_uid: self.uid, reverts: self.reverts, recorded, previous_stroke })
    }

    /// When what interaction `it` (taken from this document) did left the document as it was, the document is
    /// the one `it` began with again, so [`DocState::keep_interaction`] records no undo step. A save made during
    /// the interaction still counts as a save of it. Changes to new-art paints or weight, swatch names or
    /// saved selection IDs keep the step.
    pub(crate) fn settle_unchanged_interaction(&mut self, it: &Interaction) {
        if self.interaction_is_unchanged(it) {
            self.restore_equivalent_document(&it.doc);
        }
    }

    /// Whether the interaction replaced the document without changing anything its undo step keeps.
    fn interaction_is_unchanged(&self, it: &Interaction) -> bool {
        !Arc::ptr_eq(&it.doc, &self.doc)
            && it.color_mode_paints.as_ref().is_none_or(|(before, after)| before == after)
            && it.new_art_weight.is_none_or(|(before, after)| before == after)
            && it.swatch_edits.is_empty()
            && self.unchanged_for_history(&it.doc)
    }

    /// Whether the document and its saved selection IDs match the earlier state.
    pub(crate) fn unchanged_for_history(&self, before: &Arc<Document>) -> bool {
        self.same_history_state(before, &self.doc)
    }

    /// Whether `next` and its saved selection IDs match `before`.
    fn same_history_state(&self, before: &Document, next: &Document) -> bool {
        !self.recalled_selection.ids_differ(&before.saved_selections, &next.saved_selections) && next.unchanged_since(before)
    }

    /// Restore an equivalent history baseline and keep saves of the document it replaces.
    pub(crate) fn restore_equivalent_document(&mut self, before: &Arc<Document>) {
        let dropped = Arc::downgrade(&self.doc);
        self.restore_document(before);
        self.unsaved_changes.replaced(dropped, &self.doc);
        self.revision += 1;
    }

    /// Whether interaction `it` (taken from this document) changed only what commands change without an undo step
    /// ([`cmd::Unrecorded`]).
    fn changed_only_unrecorded(&self, it: &Interaction) -> bool {
        if !it.swatch_edits.is_empty() || it.color_mode_paints.is_some() || it.new_art_weight.is_some() {
            return false;
        }
        let was = with_unrecorded_of(&self.doc, &it.doc);
        !Arc::ptr_eq(&was, &it.doc) && self.unchanged_for_history(&was)
    }

    /// Note in the interaction of a running batch that its step named `label` edited the document, which was `before`. The
    /// first edit that changes something after an undo group began names the group's undo step ([`UndoGroup::first_edit`]).
    pub(crate) fn note_batch_edit(&mut self, label: &str, before: &Arc<Document>) {
        let Some(it) = &mut self.interaction else { return };
        it.edited_unrecorded = it.edited_unrecorded.and(cmd::Unrecorded::changed(before, &self.doc));
        let Some(group) = self.undo_group.as_mut().filter(|group| group.label.is_none() && group.first.is_none()) else { return };
        if Arc::ptr_eq(before, &it.doc) {
            group.first_edit = None;
        }
        if group.first_edit.is_none() && !self.doc.unchanged_since(before) {
            group.first_edit = Some(FirstEdit { label: label.to_string(), named: None, effect: self.effect_step });
        }
    }

    /// Whether the open undo group began in the batch that `began` describes. Its undo step at `at`, if any, then takes the
    /// name of its first edit, unless the group has a name.
    fn name_step_of_batch_group(&mut self, at: Option<usize>, began: &crate::history::BatchBegan<'_>) -> bool {
        let Some(group) = &self.undo_group else { return false };
        let was_open = |st: &Self| st.uid == self.uid && st.undo_group.as_ref().is_some_and(|before| Arc::ptr_eq(&before.id, &group.id));
        if began.docs.iter().any(was_open) {
            return false;
        }
        if group.label.is_none()
            && let Some(first) = &group.first_edit
            && let Some(step) = at.and_then(|at| self.history.undo.get_mut(at))
        {
            if step.label != first.label {
                step.label.clone_from(&first.label);
                step.subject = None;
            }
            (step.named, step.effect) = (first.named.clone(), first.effect);
        }
        true
    }

    /// Keep what the steps of a batch changed in interaction `it` (taken from this document and settled,
    /// [`DocState::settle_unchanged_interaction`]), as an undo step. What commands change without an undo step records
    /// none in a batch either, unless an edit changed it ([`Interaction::edited_unrecorded`]), and the bookmarks of the
    /// current state stay on it.
    pub(crate) fn keep_batch_edits(&mut self, it: Interaction) {
        let edited = it.edited_unrecorded.meet(cmd::Unrecorded::changed(&it.doc, &self.doc));
        if Arc::ptr_eq(&it.doc, &self.doc) || (!edited && self.changed_only_unrecorded(&it)) {
            it.note_not_kept();
            self.history.follow_current(&self.doc);
        } else {
            self.keep_interaction(it);
        }
    }

    /// Keep what the steps of a running batch changed so far, in interaction `it` (taken from this document), as an undo
    /// step: another step is about to use the undo history. `paint` holds the paints of new art now. The batch joins its
    /// steps when it ends ([`DocState::join_batch_steps`]).
    pub(crate) fn keep_batch_steps(&mut self, mut it: Interaction, paint: &vectorcraft_tools::PaintDefaults) {
        if let Some((_, after)) = &mut it.color_mode_paints {
            after.clone_from(paint);
        }
        self.settle_unchanged_interaction(&it);
        self.keep_batch_edits(it);
    }

    /// Join the undo steps that a batch made in this document, those numbered after `since`
    /// ([`crate::history::next_serial`]), into one. The step of an undo group that the batch began and left open stays
    /// apart from those before it, and keeps the selection, the gradient marks and the Appearance row from when the group
    /// began. Several steps take the name `label`. They leave no step when they take each other back and are not the
    /// group's ([`DocState::drop_unchanged_step`]), and the redo steps that they cleared come back
    /// ([`DocState::put_back_redo_of_dropped`]). A view option that an edit changed keeps the step
    /// ([`HistoryEntry::edited_unrecorded`]). Another joined step that goes back to the document the batch `began` with
    /// also puts back the selection, the gradient marks and the Appearance row of then. Changes that record no undo step,
    /// such as the choice of a brush or the dates of a save, can come before that step. `paint_docs` lists the documents
    /// whose last step gets the paints of new art after the command: this one is added when the joined step is the last
    /// one and changes them, and taken out when no step is left.
    pub(crate) fn join_batch_steps(&mut self, since: u64, label: &str, began: &crate::history::BatchBegan<'_>, paint_docs: &mut Vec<u64>) {
        let from = self.history.undo.iter().rposition(|e| e.origin() <= since).map_or(0, |below| below + 1);
        if from >= self.history.undo.len() {
            return;
        }
        let undo = &self.history.undo;
        let group_start = self
            .undo_group
            .as_ref()
            .and_then(|g| g.first.as_ref())
            .and_then(|first| undo[from..].iter().rposition(|e| Arc::ptr_eq(&e.doc, first)).map(|index| from + index));
        // Whether the joined steps are the open group's, and else where its own step is.
        let in_group = group_start == Some(from);
        let group_step = group_start.filter(|_| !in_group);
        let starts_group = self.name_step_of_batch_group(group_start, began) && in_group;
        let undo = &self.history.undo;
        let to = group_step.unwrap_or(undo.len());
        let several = to > from + 1;
        let next = undo.get(to).map_or(&self.doc, |e| &e.doc).clone();
        let edited_after_entry = several
            && self.history.symbol_edit_return.entered_by(&undo[from])
            && !undo[from].edited_after_entry
            && self.history.state_after_entry(&self.doc).is_some_and(|entered| self.edited_apart_from_modes(&entered, &next));
        let later: Vec<HistoryEntry> = self.history.undo.drain(from + 1..to).collect();
        let entered_later = later.iter().any(|e| self.history.symbol_edit_return.entered_by(e));
        let uid = self.uid;
        let step = &mut self.history.undo[from];
        if several {
            step.label = label.to_string();
            step.named = None;
            step.effect = None;
            step.subject = None;
        }
        for e in later {
            step.join(e);
        }
        let same_content = &self.unsaved_changes;
        let goes_back =
            |before: &Arc<Document>| same_content.same(before, &step.doc) || step.doc.unchanged_since(&with_unrecorded_of(&step.doc, before));
        // The steps to redo that go forward from the document that the joined step goes back to.
        let cleared_redo = step.cleared_redo.clone();
        let start = began.docs.iter().find(|st| st.uid == uid && !starts_group).filter(|before| goes_back(&before.doc));
        if let Some(before) = start {
            let (marks, group) = (began.gradient_marks, self.undo_group.as_ref().filter(|_| in_group));
            if *step.selection != before.selection || step.selection.pen_endpoint.0 != before.selection.pen_endpoint.0 {
                step.selection = Arc::new(before.selection.clone());
            }
            step.gradient_marks = Some(group.map_or(marks, |group| marks.with_group_defaults(group.gradient_marks)));
            step.appearance_item = Some(began.appearance_item.clone());
        }
        step.recost_paints();
        if group_step.is_none() && step.color_mode_paints.is_some() {
            paint_docs.push(uid);
        }
        let only_document = step.swatch_edits.is_empty()
            && step.color_mode_paints.as_ref().is_none_or(|(before, after)| before == after)
            && step.new_art_weight.is_none_or(|(before, after)| before == after)
            && !step.edited_unrecorded.meet(cmd::Unrecorded::changed(&step.doc, &next));
        if several {
            step.recost(&next);
            step.edited_after_entry |= edited_after_entry;
        }
        if entered_later {
            self.history.symbol_edit_return.entry = None;
        }
        if several && !in_group && only_document && self.drop_unchanged_step(from, &next) {
            if group_step.is_none() {
                paint_docs.retain(|doc| *doc != uid);
            }
            if let Some(redo) = cleared_redo {
                self.put_back_redo_of_dropped(redo, group_step.is_some());
            }
        }
    }

    /// Puts back `redo`, the redo steps that a dropped batch step cleared. When the open undo group has a step of its own,
    /// to undo (`group_step`) or to redo, that step clears them instead, and a cancel of the group brings them back. They
    /// stay cleared when Undo left other steps.
    fn put_back_redo_of_dropped(&mut self, redo: Arc<Vec<HistoryEntry>>, group_step: bool) {
        let undone = self.history.redo.iter().any(|e| e.group_redo);
        let Some(group) = self.undo_group.as_mut().filter(|_| group_step || undone) else {
            self.history.put_back_redo(redo);
            return;
        };
        if !group.saved_redo().chain(&self.history.redo).any(|e| !e.group_redo) {
            group.earlier_redo.extend(Arc::unwrap_or_clone(redo));
        }
    }

    /// Drop the undo step at `from` when the document after it, `next`, is the one it goes back to, apart from the state
    /// that commands change without an undo step ([`cmd::Unrecorded`]), which stays as `next` has it. The open undo
    /// group's step after it, if any, then goes back to the document from before both. It keeps its selection, which a
    /// cancel of the group puts back. Returns whether the step was dropped.
    fn drop_unchanged_step(&mut self, from: usize, next: &Arc<Document>) -> bool {
        let Some(before) = self.history.undo.get(from).map(|step| step.doc.clone()) else { return false };
        let was = with_unrecorded_of(next, &before);
        if !self.same_history_state(&was, next) {
            return false;
        }
        self.history.undo.remove(from);
        self.history.rebind_bookmarks(Arc::as_ptr(&before), &was);
        if let (Some(group), [step, later @ ..]) = (&mut self.undo_group, &mut self.history.undo[from..]) {
            self.unsaved_changes.replaced(Arc::downgrade(next), &was);
            group.first = Some(was.clone());
            step.doc = was;
            step.recost(later.first().map_or(&self.doc, |entry| &entry.doc));
        } else {
            self.restore_equivalent_document(&was);
        }
        true
    }

    /// Keep what interaction `it` (taken from this document) changed, as one undo step.
    pub(crate) fn keep_interaction(&mut self, it: Interaction) {
        it.kept_rollbacks.store(it.taken_back(self.rollbacks), std::sync::atomic::Ordering::Relaxed);
        if !Arc::ptr_eq(&it.doc, &self.doc) {
            let rows = |d: &Document, id| d.node_uncached(id).map(|n| n.appearance.items.len());
            let changed = it.appearance_rows_changed || it.selection.subjects().first().is_some_and(|id| rows(&it.doc, *id) != rows(&self.doc, *id));
            let selection = match self.history.undo.last() {
                Some(l) if l.selection == it.selection && l.selection.pen_endpoint.0 == it.selection.pen_endpoint.0 => l.selection.clone(),
                _ => it.selection,
            };
            let effect = std::mem::replace(&mut self.effect_step, it.effect);
            let baseline = Arc::as_ptr(&it.doc);
            self.push_undo(it.label, it.doc, selection, Some(it.gradient_marks), it.suppress_subject);
            if let Some(entered) = it.symbol_entered {
                self.note_edit_after_entry(&entered);
            }
            if let Some(e) = self.history.undo.last_mut()
                && Arc::as_ptr(&e.doc) == baseline
                && e.appearance_item.is_none()
            {
                e.appearance_item = Some(it.appearance_item_baseline);
            }
            if let Some(e) = self.history.undo.last_mut() {
                e.appearance_item_changed |= changed;
                e.appearance_item_remaps = e.appearance_item_remaps.saturating_add(u64::from(changed));
                e.edited_unrecorded = e.edited_unrecorded.and(it.edited_unrecorded);
            }
            self.effect_step = effect;
            if let Some(e) = self.history.undo.last_mut() {
                e.swatch_edits.extend(it.swatch_edits);
                e.recost_paints();
            }
            if let Some(paints) = it.color_mode_paints
                && let Some(e) = self.history.undo.last_mut()
            {
                match &mut e.color_mode_paints {
                    Some((_, after)) => *after = paints.1,
                    slot => *slot = Some(paints),
                }
                e.recost_paints();
                self.trim_history();
            }
            if self.undo_group.is_none()
                && let Some(e) = self.history.undo.last_mut()
            {
                e.new_art_weight = it.new_art_weight;
            }
            self.revision += 1;
        }
    }
    /// Add committed identity edits to the interaction or the step that owns the edit.
    pub(crate) fn record_swatch_edits(&mut self, edits: &[crate::swatch_state::SwatchEdit]) {
        if let Some(it) = &mut self.interaction {
            it.swatch_edits.extend_from_slice(edits);
        } else if let Some(e) = self.history.undo.last_mut() {
            e.swatch_edits.extend_from_slice(edits);
            e.recost_paints();
        }
    }

    /// What Transform Again repeats now (`last_transform` and `last_perspective`), as a snapshot
    /// that undo steps share while it stays the same.
    pub(crate) fn live_transform_again(&mut self) -> TransformAgain {
        self.cached_transform_again = self.cached_transform_again.capture(&self.last_transform, &self.last_perspective);
        self.cached_transform_again.clone()
    }

    /// The transform and the perspective transform that Transform Again repeats now: with `in_batch`, those the steps of
    /// the batch made, if any.
    pub(crate) fn transform_to_repeat(&self, in_batch: bool) -> (Option<&LastTransform>, Option<&Value>) {
        match &self.batch_transform_again {
            Some(made) if in_batch => made.parts(),
            _ => (self.last_transform.as_ref(), self.last_perspective.as_ref()),
        }
    }

    /// Keep `repeat`, which `last_transform` and `last_perspective` now hold, as the snapshot
    /// [`DocState::live_transform_again`] shares.
    pub(crate) fn cache_transform_again(&mut self, repeat: TransformAgain) {
        self.cached_transform_again = repeat;
    }

    /// Record an undo step: `doc` and `selection` as they were before an edit (the document now is
    /// the one after it). In an undo group only the group's first edit records one: the edits
    /// after it extend that step. A new step named after the effect in [`DocState::effect_step`]
    /// keeps that effect ([`HistoryEntry::effect`]); a step an undo group names keeps none. A new
    /// step with the edit's label and no effect keeps the objects it acted on ([`HistoryEntry::subject`])
    /// while each later edit of its undo group acts on the same objects. `suppress_subject` skips
    /// subject inference and clears any subject already kept by the group. The step keeps
    /// `gradient_marks`, the selected gradient stop, midpoint and freeform point from before the edit,
    /// with default-paint marks taken from the start of the undo group when one is open. It also keeps
    /// what Transform Again repeats before the edit ([`HistoryEntry::transform_again`]). When it enters
    /// symbol editing, its original serial identifies the return to the saved redo steps.
    pub(crate) fn push_undo(
        &mut self,
        label: String,
        doc: Arc<Document>,
        selection: Arc<Selection>,
        mut gradient_marks: Option<crate::cmd::gradient::GradientMarks>,
        suppress_subject: bool,
    ) {
        let suppress_subject = suppress_subject || self.effect_step.is_some();
        let mut effect = self.effect_step;
        let mut group_label = None;
        if let Some(g) = &mut self.undo_group {
            let recorded = |first: &Arc<Document>| self.history.undo.last().is_some_and(|l| Arc::ptr_eq(&l.doc, first));
            if g.first.as_ref().is_some_and(recorded) {
                // The step names its objects while each edit has the same step name and changes the same objects.
                if let Some(l) = self.history.undo.last()
                    && let Some((kept_step, kept, acted)) = &l.subject
                {
                    let same = !suppress_subject
                        && *acted == crate::history::Acted::Changed
                        && l.selection.objects == selection.objects
                        && crate::history::step_subject(&label, &doc, &selection, &self.doc, &self.selection)
                            .is_some_and(|(step, subject, acted)| step == *kept_step && acted == crate::history::Acted::Changed && subject == *kept);
                    if !same && let Some(l) = self.history.undo.last_mut() {
                        l.subject = None;
                    }
                }
                self.history.recost_last(&self.doc);
                self.note_edit_after_entry(&doc);
                self.trim_history();
                return;
            }
            g.first = Some(doc.clone());
            let edit_marks = gradient_marks.unwrap_or(crate::cmd::gradient::GradientMarks::new(None, None, None));
            gradient_marks = Some(edit_marks.with_group_defaults(g.gradient_marks));
            if let Some(l) = &g.label {
                group_label = Some(l.clone());
                effect = None;
            }
        }
        let subject = if !suppress_subject && group_label.as_ref().is_none_or(|name| name == &label) {
            crate::history::step_subject(&label, &doc, &selection, &self.doc, &self.selection)
        } else {
            None
        };
        let mut e = HistoryEntry::kept(group_label.unwrap_or(label), doc, selection, &self.doc);
        let back = &mut self.history.symbol_edit_return;
        if back.entry.is_none() && self.doc.symbol_edit.is_some() && back.before.as_ref().is_some_and(|before| Arc::ptr_eq(before, &e.doc)) {
            back.entry = Some(e.serial());
        }
        e.effect = effect.filter(|id| crate::history::effect_step_label(id) == Some(e.label.as_str()));
        // A step named after an effect (Distort & Transform › Transform) keeps the effect's name.
        e.subject = subject.filter(|_| e.effect.is_none());
        e.gradient_marks = gradient_marks;
        e.transform_again = TransformAgain::at(self);
        self.history.push_undo(e);
        self.clear_redo(true);
        self.trim_history();
    }

    /// Marks the newest undo step ([`HistoryEntry::edited_after_entry`]) when it is the one that entered symbol editing
    /// and the document has changed since `was` in a way that stays when the mode is left. Called for each edit that
    /// joins the newest step, with the document from before that edit, and for the step of a batch, a plug-in run or a
    /// script run, with the state right after entering.
    pub(crate) fn note_edit_after_entry(&mut self, was: &Arc<Document>) {
        if self.history.undo.last().is_some_and(|e| !e.edited_after_entry && self.history.symbol_edit_return.entered_by(e))
            && self.edited_apart_from_modes(was, self.history_document())
            && let Some(e) = self.history.undo.last_mut()
        {
            e.edited_after_entry = true;
        }
    }

    /// Whether edits changed the document from `was` to `now`, apart from the editing layers, which go when their mode is
    /// left ([`Document::without_edit_modes`]). What changes without an undo step does not count: type measured again in
    /// other fonts, the dates of a save, and the state [`cmd::Unrecorded`] holds. Raised IDs alone do not count, as a
    /// script can raise them.
    fn edited_apart_from_modes(&self, was: &Arc<Document>, now: &Arc<Document>) -> bool {
        if self.unsaved_changes.same(was, now) {
            return false;
        }
        let now = now.without_edit_modes();
        let mut was = Arc::new(was.without_edit_modes().into_owned());
        cmd::put_unrecorded(cmd::Unrecorded::of(&now), &mut was);
        Arc::make_mut(&mut was).raise_next_id(now.peek_next_id());
        self.recalled_selection.ids_differ(&was.saved_selections, &now.saved_selections) || !now.unchanged_since(&was)
    }

    /// Whether the edit that made the document from `before` left it as it was. The document is `before` again
    /// then, so a saved one stays saved. In an interaction this is `false`: the interaction decides when it ends.
    pub(crate) fn settle_unchanged(&mut self, before: &Arc<Document>) -> bool {
        if self.interaction.is_some() || !self.doc.unchanged_since(before) {
            return false;
        }
        self.restore_document(before);
        true
    }

    /// Restore the document and keep inline measurements made for it.
    fn restore_document(&mut self, before: &Arc<Document>) {
        self.doc = before.clone();
        self.inline_resolved = self.inline_resolved.take().filter(|(measured, _)| Arc::ptr_eq(measured, &self.doc));
    }

    /// Record the undo step `step` of an edit of `before`. For an `unchanged` edit
    /// ([`DocState::settle_unchanged`]) the undo and redo steps stay as they are, and the step is kept in
    /// [`DocState::unchanged_step`].
    pub(crate) fn record_edit(&mut self, step: EditStep, before: Arc<Document>, unchanged: bool) {
        if unchanged {
            self.unchanged_step = Some(Box::new(step));
            return;
        }
        let baseline = Arc::as_ptr(&before);
        self.push_undo(step.label, before, step.selection, Some(step.gradient_marks), step.suppress_subject);
        if let Some(e) = self.history.undo.last_mut()
            && Arc::as_ptr(&e.doc) == baseline
            && e.appearance_item.is_none()
        {
            e.appearance_item = Some(step.appearance_item);
        }
    }

    /// Whether the last edit left the document as it was, so it recorded no undo step. The newest step is then an
    /// earlier edit's, which can be typing that this edit ended. The next edit or command clears it.
    pub fn last_edit_unchanged(&self) -> bool {
        self.unchanged_step.is_some()
    }

    /// Record the step of the last edit when it left the document as it was, for a command that also changed
    /// something an undo step keeps outside the document, such as the paints of new art.
    pub(crate) fn record_unchanged_step(&mut self) {
        let Some(step) = self.unchanged_step.take() else { return };
        // The states before and after a step are told apart by their address.
        let after = Arc::new(Document::clone(&self.doc));
        let before = std::mem::replace(&mut self.doc, after);
        self.record_edit(*step, before, false);
    }

    /// Clears the redo steps and the Reselect target they could restore, which an open undo group keeps for a
    /// cancel. `by_step` tells that the newest undo step clears them.
    pub(crate) fn clear_redo(&mut self, by_step: bool) {
        let group_redo = self.undo_group.as_mut().map(|group| {
            group.redo.retain(|e| !e.group_redo);
            group.earlier_redo.append(&mut group.redo);
            &mut group.redo
        });
        self.history.clear_redo(by_step, group_redo);
        if let Some(last) = &mut self.last_selection_cmd
            && let Some(target) = last.undone_target.take()
            && let Some(group) = &mut self.undo_group
        {
            group.undone_target = Some(target);
        }
    }
    /// Lets steps go while the history is over its step limit or memory budget, and the bookmarks
    /// on states that nothing keeps within reach ([`crate::history::Holds`]).
    pub fn trim_history(&mut self) {
        self.history.trim(Holds::new(&self.doc, self.interaction.as_ref(), self.undo_group.as_ref()));
    }
    /// Removes the bookmarks on states that nothing keeps within reach ([`crate::history::Holds`]).
    pub(crate) fn prune_bookmarks(&mut self) {
        self.history.prune_bookmarks(Holds::new(&self.doc, self.interaction.as_ref(), self.undo_group.as_ref()));
    }
    /// Whether the interaction whose selection snapshot `selection` points to was canceled. Only an interaction
    /// whose snapshot something held a `Weak` to when a later interaction was canceled is still known.
    pub fn was_canceled(&self, selection: &std::sync::Weak<Selection>) -> bool {
        self.canceled_paints(selection).is_some()
    }
    /// The new-art fill and stroke the canceled interaction whose selection snapshot `selection` points to began
    /// with, or `None` when that interaction is not known to be canceled ([`DocState::was_canceled`]).
    pub fn canceled_paints(&self, selection: &std::sync::Weak<Selection>) -> Option<(&Paint, &Paint)> {
        self.canceled_interactions.iter().find(|(s, ..)| s.as_ptr() == selection.as_ptr()).map(|(_, fill, stroke)| (fill, stroke))
    }
    /// [`Self::new_type_attrs`], or those from before a preview of others on show.
    pub fn chosen_new_type_attrs(&self) -> &Arc<serde_json::Map<String, Value>> {
        self.interaction.as_ref().filter(|it| it.previews_new_type()).map_or(&self.new_type_attrs, |it| &it.new_type_attrs)
    }

    /// Discard an interaction while remembering its cancellation, without restoring its document.
    /// Scope rollback has already restored its own baseline before calling this.
    pub(crate) fn discard_interaction(&mut self) -> Option<Interaction> {
        let it = self.interaction.take()?;
        it.note_not_kept();
        // Only a snapshot something holds a `Weak` to can be asked about. The record keeps a `Weak` too, so the
        // selection still moves back without a copy. Once the selection moves out, a `Weak` cannot tell whether
        // anything else still holds one, so only the most recent records are kept.
        if Arc::weak_count(&it.selection) > 0 {
            if self.canceled_interactions.len() >= CANCELED_INTERACTIONS_KEPT {
                self.canceled_interactions.remove(0);
            }
            self.canceled_interactions.push((Arc::downgrade(&it.selection), it.paint.fill.clone(), it.paint.stroke.clone()));
        }
        Some(it)
    }

    /// Notes that a failed command put back the preview on show when [`DocState::rollbacks`] was `before`:
    /// what that preview made kept its IDs through the advances since.
    pub(crate) fn note_preview_put_back(&mut self, before: u64) {
        let advanced = self.rollbacks.saturating_sub(before);
        if let Some(it) = &mut self.interaction {
            it.resumed_rollbacks += advanced;
        }
    }

    /// End the interaction in progress, undoing what it changed.
    pub(crate) fn undo_interaction(&mut self) {
        if let Some(it) = self.discard_interaction() {
            if !Arc::ptr_eq(&self.doc, &it.doc) {
                self.rollbacks += 1;
            }
            let previous_next_id = self.doc.peek_next_id();
            self.doc = it.doc;
            self.take_freed_svg_source_targets(previous_next_id);
            self.selection = Arc::unwrap_or_clone(it.selection);
            // A patch beneath the interaction may have removed objects it had selected.
            self.selection.prune(&self.doc);
            self.sync_new_art();
            cmd::globaledit::follow_history(self);
            self.active_layer = it.active_layer;
            self.layer_rows = it.layer_rows;
            self.variables_highlight = it.variables_highlight;
            self.new_type_attrs = it.new_type_attrs;
            self.isolation = it.isolation;
            self.isolation_changes = it.isolation_changes;
            self.leave_isolation_if_gone();
            self.revision += 1;
        }
    }
    /// Whether a tool that looks for art under its gesture may change an object: it is editable
    /// ([`Document::editable`]), and in isolation mode it is the isolated object or inside it.
    pub(crate) fn editable_in_isolation(&self) -> impl Fn(NodeId) -> bool + '_ {
        let editable = self.doc.editable();
        move |id| editable(id) && vectorcraft_tools::in_isolation(&self.doc, self.isolation, id)
    }
    /// Choose a scope explicitly, even when it is already current. Canceling earlier edits must
    /// preserve this choice, including an explicit exit after an edit already ended isolation.
    pub(crate) fn choose_isolation(&mut self, isolation: Option<NodeId>) {
        self.isolation_changes.choices = self.isolation_changes.choices.wrapping_add(1);
        self.isolation_changes.choice = isolation;
        self.isolation = isolation;
    }
    /// End ordinary isolation as part of an edit, preserving a mask, pattern or symbol editing
    /// layer.
    pub(crate) fn end_edit_isolation(&mut self) {
        let next = self
            .doc
            .mask_edit
            .map(|m| m.layer)
            .or_else(|| self.doc.pattern_edit.as_ref().map(|e| e.layer))
            .or_else(|| self.doc.symbol_edit.as_ref().map(|e| e.layer))
            .filter(|id| self.doc.node(*id).is_some());
        self.set_edit_isolation(next);
    }
    /// Set isolation as part of an edit so rolling back a preview restores the earlier scope.
    pub(crate) fn set_edit_isolation(&mut self, next: Option<NodeId>) {
        if self.isolation != next {
            self.isolation_changes.edit_choice = self.isolation_changes.choices;
            self.isolation_changes.edits = self.isolation_changes.edits.wrapping_add(1);
            self.isolation = next;
        }
    }
    /// End isolation mode when the isolated object is no longer in the document (an edit deleted,
    /// cut, ungrouped or replaced it, or Undo or Redo took it out, such as the clip group Draw
    /// Inside made around it, #3705), rather than naming an id a later object may take. While
    /// opacity mask, pattern or symbol editing is on, isolation goes back to that mode's editing
    /// layer.
    pub(crate) fn leave_isolation_if_gone(&mut self) {
        if self.isolation.is_some_and(|i| self.doc.node(i).is_none()) {
            self.end_edit_isolation();
            self.revision += 1;
        }
    }
    /// Restore `before` when rollback reverses edits that remove the isolated object or change
    /// isolation, unless a later explicit choice supersedes that scope.
    pub(crate) fn restore_isolation(&mut self, before: Option<NodeId>, undone: &Document, isolation_changes: crate::doc_state::IsolationChanges) {
        let valid = |id: NodeId| self.doc.node(id).is_some();
        let changed = self.isolation_changes;
        let edited = changed.edits != isolation_changes.edits || before.is_some_and(|b| undone.node(b).is_none());
        let prior = before.filter(|id| valid(*id));
        let mut next = self.isolation;
        if changed.choices == isolation_changes.choices && edited {
            next = prior;
        } else if changed.choices != isolation_changes.choices && changed.choices == changed.edit_choice && edited {
            // A choice before the edit is restored with its object; a later choice wins instead.
            next = changed.choice.filter(|id| valid(*id));
            if changed.choice.is_some() && next.is_none() {
                next = prior;
            }
        }
        if next.is_some_and(|id| !valid(id)) {
            next = prior;
        }
        let layer = self
            .doc
            .mask_edit
            .map(|e| e.layer)
            .or_else(|| self.doc.pattern_edit.as_ref().map(|e| e.layer))
            .or_else(|| self.doc.symbol_edit.as_ref().map(|e| e.layer));
        if let Some(layer) = layer {
            let inside = |id| vectorcraft_tools::in_isolation(&self.doc, Some(layer), id);
            if next.is_none_or(|id| !inside(id)) {
                next = prior.filter(|id| inside(*id)).or(Some(layer));
            }
        }
        if self.isolation != next {
            self.isolation = next;
            self.revision += 1;
        }
        self.isolation_changes.edits = isolation_changes.edits;
        self.isolation_changes.edit_choice = isolation_changes.edit_choice;
    }
    /// Clear the Variables panel highlight when the document defines no variable of that name
    /// (deleted, or taken out by Undo or Redo), so a variable defined later under that name is
    /// not highlighted without a click.
    pub(crate) fn drop_stale_variables_highlight(&mut self) {
        if self.variables_highlight.as_ref().is_some_and(|h| self.doc.variables.variable(h).is_none()) {
            self.variables_highlight = None;
        }
    }
    /// [`DocState::selected_swatches`] after `edit`: a renamed swatch stays selected, and a removed
    /// one is not selected again when Undo brings it back or another swatch takes its name.
    pub(crate) fn follow_swatch_edit(&mut self, edit: &SwatchEdit) {
        match edit {
            SwatchEdit::Rename { from, to } => {
                if self.selected_swatches.remove(from) {
                    self.selected_swatches.insert(to.clone());
                }
            }
            SwatchEdit::Presence { name, present: false, .. } => {
                self.selected_swatches.remove(name);
            }
            SwatchEdit::Presence { .. } => {}
        }
    }
    /// Count the document as modified, as if never saved (a document restored by Data Recovery).
    pub fn mark_unsaved(&mut self) {
        self.saved_doc = Arc::new(Document::new(1.0, 1.0));
    }
    /// Deselect the art on a locked artboard, except new art ([`Document::new_art`]). New art
    /// becomes the objects of layers on a locked artboard that hold selected objects (a group for
    /// its selected members) and that an edit made (those not in `before`, the document before
    /// it), or that held objects selected in `was` that were new art (`old`, the new art of that
    /// selection), or were inside new art in `before` (the members of an ungrouped group). New art
    /// that a selection leaves out, or that leaves the locked artboards, is protected from then
    /// on. The selection and the document get the new art; the document's changes in place, so a
    /// selection change doesn't replace the document.
    pub(crate) fn protect_locked_artboards(&mut self, was: &[NodeId], old: &std::collections::HashSet<NodeId>, before: Option<&Document>) {
        let new_art = self.new_art_on_locked_artboards(&self.doc.locked_artboards(), &self.selection.objects, was, old, before);
        if new_art != *self.selection.new_art {
            self.selection.new_art = Arc::new(new_art);
        }
        self.sync_new_art();
        self.selection.deselect_on_locked_artboards(&self.doc);
    }

    /// The layer objects that stay editable as new art in `selected`, without changing the
    /// selection or the document. The caller can reuse `locks` to filter the other objects.
    pub(crate) fn new_art_on_locked_artboards(
        &self,
        locks: &vectorcraft_doc::LockedArtboards<'_>,
        selected: &[NodeId],
        was: &[NodeId],
        old: &std::collections::HashSet<NodeId>,
        before: Option<&Document>,
    ) -> std::collections::HashSet<NodeId> {
        if locks.is_empty() || (before.is_none() && old.is_empty()) {
            return Default::default();
        }
        // `was` and `old` name the objects of the document they were selected in.
        let then = before.unwrap_or(&self.doc);
        let was: std::collections::HashSet<NodeId> =
            was.iter().filter_map(|o| then.layer_object(*o)).map(|n| n.id).filter(|o| old.contains(o)).collect();
        let selected: Vec<(NodeId, &vectorcraft_doc::Node)> = selected.iter().filter_map(|o| self.doc.layer_object(*o).map(|n| (*o, n))).collect();
        // One walk of the document before the edit finds where the selected objects were;
        // the objects the edit made aren't in it.
        let paths = before.filter(|_| !selected.is_empty()).map(|b| b.index_paths(selected.iter().flat_map(|(o, n)| [*o, n.id])));
        let new = |o: NodeId, object: NodeId| {
            was.contains(&object)
                || before.zip(paths.as_ref()).is_some_and(|(b, p)| {
                    !p.contains_key(&object) || p.get(&o).and_then(|p| b.layer_object_at(p)).is_some_and(|n| was.contains(&n.id))
                })
        };
        selected.into_iter().filter(|(o, n)| new(*o, n.id) && locks.overlaps(n)).map(|(_, n)| n.id).collect()
    }
    /// Give the document the selection's new art ([`Selection::new_art`]), less the objects the
    /// selection no longer holds: after Undo, Redo or a failed batch brings back a document and
    /// a selection, and after a command that changed the selection directly.
    pub(crate) fn sync_new_art(&mut self) {
        if !self.selection.new_art.is_empty() {
            let held: std::collections::HashSet<NodeId> =
                self.selection.objects.iter().filter_map(|o| self.doc.layer_object(*o)).map(|n| n.id).collect();
            if !self.selection.new_art.is_subset(&held) {
                self.selection.new_art = Arc::new(self.selection.new_art.intersection(&held).copied().collect());
            }
        }
        let doc = self.doc.new_art.get();
        if !Arc::ptr_eq(&doc, &self.selection.new_art) && *doc != *self.selection.new_art {
            self.doc.new_art.set(self.selection.new_art.clone());
        }
    }

    /// A saved selection can hold new art on a locked artboard. Apply that exemption before
    /// checking editability. A layer target survives the loss of its selected art.
    pub(crate) fn filter_restored_selection(&mut self) {
        self.sync_new_art();
        let target = self.selection.target.filter(|&id| self.doc.is_editable(id));
        self.selection.deselect_uneditable(&self.doc);
        self.selection.target = target.filter(|&id| self.selection.target == Some(id) || self.doc.node(id).is_some_and(|n| n.is_layer()));
        self.sync_new_art();
    }

    /// A change in object picks makes the last object's layer current.
    pub(crate) fn follow_selection_layer(&mut self, before: &[NodeId]) {
        if self.selection.objects != before
            && let Some(layer) = self.selection.objects.last().and_then(|id| self.doc.layer_containing(*id)).filter(|l| self.doc.is_editable(*l))
            && self.active_layer != Some(layer)
        {
            self.active_layer = Some(layer);
            self.layer_rows.clear();
        }
    }

    /// The document's name on its tab: its file's name, else its own title, with [`CONVERTED_MARK`]
    /// or [`RECOVERED_MARK`] in place of the file extension where one applies.
    pub fn title(&self) -> String {
        self.title_with(&self.doc)
    }

    /// [`Self::title`] with the title that `doc`, a version of the document, has.
    pub(crate) fn title_with(&self, doc: &Document) -> String {
        if self.converted {
            format!("{}{CONVERTED_MARK}", self.name_stem_with(doc))
        } else if self.recovered {
            format!("{}{RECOVERED_MARK}", self.name_stem_with(doc))
        } else {
            self.file_name().unwrap_or_else(|| doc.title.clone())
        }
    }

    /// The document's name without a file extension: its file's, else its own title's. Only a file
    /// extension the app knows is taken off a title ([`cmd::fileio::title_stem`]), and none off the
    /// title Data Recovery gave a document, which has none.
    pub fn name_stem(&self) -> String {
        self.name_stem_with(&self.doc)
    }

    /// [`Self::name_stem`] with the title that `doc`, a version of the document, has.
    pub(crate) fn name_stem_with(&self, doc: &Document) -> String {
        match self.file_name() {
            Some(name) => cmd::fileio::file_stem(&name),
            None if self.has_recovered_title(doc) => doc.title.clone(),
            None => cmd::fileio::title_stem(&doc.title),
        }
    }

    /// Marks the document as restored by Data Recovery ([`Self::recovered`]) under the title it has now.
    pub fn mark_recovered(&mut self) {
        self.recovered = true;
        self.recovered_title = Some(self.doc.title.clone());
    }

    /// Whether the title of `doc`, a version of the document, is still the one Data Recovery gave it. A title
    /// entered since then can end in a file extension, as any other title can.
    fn has_recovered_title(&self, doc: &Document) -> bool {
        self.recovered && self.recovered_title.as_ref() == Some(&doc.title)
    }

    /// The name a save suggests: the file's stem or, without a file, [`Self::title_file_stem`].
    pub fn save_stem(&self) -> String {
        self.file_name().map_or_else(|| self.title_file_stem(), |name| cmd::fileio::file_stem(&name))
    }

    /// The name for a file that is written without asking for one: the stem of the document's file as
    /// it is or, without a file, [`Self::title_file_stem`] made a valid file name
    /// ([`cmd::fileio::written_stem`]).
    pub fn written_stem(&self) -> String {
        self.file_name().map_or_else(|| cmd::fileio::written_stem(&self.title_file_stem()), |name| cmd::fileio::file_stem(&name))
    }

    /// The name a file made from the document's title takes, whether or not the document has a file
    /// ([`cmd::fileio::title_file_stem`]). A title that is the name of the document's file loses
    /// whatever extension the file has. Data Recovery names a document without its file, and that
    /// name has no extension until the title is changed; one that keeps its file keeps the title it
    /// was stored with.
    pub fn title_file_stem(&self) -> String {
        match self.file_name() {
            Some(name) if name == self.doc.title => cmd::fileio::file_stem(&name),
            file => cmd::fileio::title_file_stem(&self.doc.title, self.has_recovered_title(&self.doc) && file.is_none()),
        }
    }

    /// The name of the document's file, if it has one.
    fn file_name(&self) -> Option<String> {
        let path = std::path::Path::new(self.path.as_deref()?);
        Some(path.file_name()?.to_string_lossy().into_owned())
    }

    /// Where new art is inserted: the isolation container, else the active layer.
    /// The current layer, if the remembered id still names a layer (ids are reused after undo).
    pub fn current_layer(&self) -> Option<NodeId> {
        self.active_layer.filter(|l| self.doc.node(*l).is_some_and(|n| n.is_layer()))
    }
    /// Where new art is inserted: the isolation container (or its parent if the container cannot hold
    /// the art type), else the active layer.
    pub fn insertion_parent(&self) -> Option<NodeId> {
        self.insertion_parent_for(false)
    }

    /// Where new path art is inserted. When a compound path is isolated, returns the compound path
    /// so new paths become members of the compound path.
    pub fn insertion_parent_for_path(&self) -> Option<NodeId> {
        self.insertion_parent_for(true)
    }

    fn insertion_parent_for(&self, for_path: bool) -> Option<NodeId> {
        if let Some(i) = self.isolation {
            if self.doc.node(i).is_some_and(|n| matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })) {
                return Some(i);
            }
            if for_path && self.doc.node(i).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. })) {
                return Some(i);
            }
        }
        if let Some(p) = self.isolation.filter(|i| self.doc.node(*i).is_some_and(|n| !n.is_container())).and_then(|i| self.doc.parent_of(i)) {
            if self.doc.node(p).is_some_and(|n| matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })) {
                return Some(p);
            }
            if for_path && self.doc.node(p).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. })) {
                return Some(p);
            }
        }
        // Non-path art created while a compound path is isolated goes into the compound's parent container:
        if let Some(iso) = self.isolation {
            let compound = if self.doc.node(iso).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. })) {
                Some(iso)
            } else {
                self.doc.parent_of(iso).filter(|p| self.doc.node(*p).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. })))
            };
            if let Some(c) = compound
                && let Some(p) = self.doc.parent_of(c)
                && self.doc.is_editable(p)
            {
                return Some(p);
            }
        }
        // A sublayer takes new art only while it and the layers around it are shown and unlocked.
        self.active_layer.filter(|l| self.doc.node(*l).is_some_and(|n| n.is_layer()) && self.doc.is_editable(*l)).or_else(|| self.doc.default_layer())
    }

    /// [`Self::insertion_parent`] for new art, which a locked or hidden layer never takes: an error
    /// when no layer is shown and unlocked, so the art is refused rather than hidden or locked away.
    pub fn target_parent(&self) -> Result<Option<NodeId>> {
        self.target_parent_for(false)
    }

    /// [`Self::insertion_parent_for_path`] for new path art.
    pub fn target_parent_for_path(&self) -> Result<Option<NodeId>> {
        self.target_parent_for(true)
    }

    fn target_parent_for(&self, for_path: bool) -> Result<Option<NodeId>> {
        match self.insertion_parent_for(for_path) {
            Some(p) if !self.doc.is_editable(p) => Err(EngineError::Other("the target layer is locked or hidden".into())),
            parent => Ok(parent),
        }
    }
    /// The highlighted Layers panel rows that still exist (ids are reused after undo, so a
    /// remembered row must still be in the document).
    pub fn highlighted_rows(&self) -> Vec<NodeId> {
        self.layer_rows.iter().copied().filter(|id| self.doc.node(*id).is_some()).collect()
    }
    /// What decides the Layers panel's reveal request now.
    pub(crate) fn layers_view(&self) -> LayersView {
        LayersView {
            uid: self.uid,
            isolation: self.isolation,
            rows: self.layer_rows.clone(),
            active_layer: self.active_layer,
            last_selected: self.selection.objects.last().copied(),
            reveal: self.layers_reveal,
        }
    }
    /// [`DocState::layers_view`] as it was when interaction `it` began: what a commit of the
    /// interaction changed is compared with that, since the previews changed the state meanwhile.
    pub(crate) fn layers_view_before(&self, it: &Interaction) -> LayersView {
        LayersView {
            uid: self.uid,
            isolation: it.isolation,
            rows: it.layer_rows.clone(),
            active_layer: it.active_layer,
            last_selected: it.selection.objects.last().copied(),
            reveal: self.layers_reveal,
        }
    }
    /// Ask the Layers panel to reveal what changed since `before`, in this order: isolation entered
    /// or left, the highlighted rows, the last selected object, the current layer. A request made
    /// meanwhile (`layer.locate`) stands, and nothing is asked while an interaction is open, so a
    /// drag's previews reveal nothing and its commit does.
    pub(crate) fn request_reveal(&mut self, before: &LayersView) {
        if self.uid != before.uid || self.layers_reveal != before.reveal || self.interaction.is_some() {
            return;
        }
        let now = self.layers_view();
        let mut request = None;
        if now.isolation != before.isolation {
            request = self.reveal_isolation(now.isolation, before.isolation);
        }
        if request.is_none() && now.rows != before.rows {
            request = self.highlighted_rows().first().copied().map(LayersReveal::Row);
        }
        // A new selection asks for its object even when it changed the current layer too: the panel
        // falls back to the current layer when it does not locate the object.
        if request.is_none() && now.last_selected != before.last_selected {
            request = now.last_selected.map(LayersReveal::Selected);
            // An emptied selection leaves no object to locate.
            if request.is_none() && matches!(self.layers_reveal, Some(LayersReveal::Selected(_))) {
                self.layers_reveal = None;
            }
        }
        if request.is_none() && now.active_layer != before.active_layer {
            request = self.current_layer().map(LayersReveal::Current);
        }
        if request.is_some() {
            self.layers_reveal = request;
        }
    }
    /// The request for isolation moving from `before` to `now`: entering opens the isolated row,
    /// leaving opens the layers around the row that was isolated.
    fn reveal_isolation(&mut self, now: Option<NodeId>, before: Option<NodeId>) -> Option<LayersReveal> {
        if let Some(root) = now.filter(|r| self.doc.node(*r).is_some()) {
            self.layers_open.set(root, true);
            return Some(LayersReveal::Row(root));
        }
        let former = before?;
        for around in self.doc.ancestry(former)?.into_iter().filter(|a| *a != former) {
            self.layers_open.set(around, true);
        }
        Some(LayersReveal::Row(former))
    }
    /// The object whose opacity mask View Opacity Mask shows ([`DocState::mask_view`]): only while
    /// its mask is being edited, so leaving editing by any route (undo, deleting the object) ends it.
    pub fn shown_mask(&self) -> Option<NodeId> {
        self.mask_view.filter(|id| self.doc.mask_edit.is_some_and(|m| m.object == *id))
    }
}
