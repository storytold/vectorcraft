//! The script object model: the global `app`, the open documents, their selection and the art in
//! them, as the help pages <https://ai-scripting.docsforadobe.dev/jsobjref/Application/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Documents/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Document/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/PageItems/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/PageItem/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Views/> and
//! <https://ai-scripting.docsforadobe.dev/jsobjref/View/> describe them.
//!
//! The objects are host classes ([`vectorcraft_js::HostClass`]): each holds the run's number, the
//! document's [`crate::DocState::uid`] and, for art and layers, the object's id and the document's
//! [`crate::DocState::reverts`], and every read looks the document and the
//! object up again. An object that was deleted, a document that was closed, an object from before
//! File › Revert and an object from an earlier run of a named engine throw an error on every member. Every change runs
//! a command, as `vc.run` does, so it joins the run's transaction and its one undo step for each
//! changed document; a change that changes nothing runs no command. A change to a document that is
//! not the active one makes it active for the command and makes the other one active again after.
//!
//! Collections are counted from 0, and `pageItems` lists art topmost first, as
//! <https://ai-scripting.docsforadobe.dev/jsobjref/CMYKColor/> reads the frontmost path as
//! `pathItems[0]`; the `layers` module gives the order of a layer's, a group's and a compound
//! path's lists. A collection read with a name, `pageItems["name"]`, gives the object `getByName`
//! gives, and a script may name the application's members without `app.`, as
//! <https://ai-scripting.docsforadobe.dev/scriptingJavascript/objectReferences/> describes; here
//! that holds for `activeDocument`, `documents` and `selection`. `documents[0]` is the active
//! document, as the same page says.
//!
//! VectorCraft's own rules:
//! - A document's selection lists the selected objects topmost first, as `pageItems` does, whatever
//!   order they were selected or made in. The objectReferences page above says instead that the
//!   first object is the one last added to the page; VectorCraft does not follow that sentence.
//! - A collection read with a name that nothing has throws `Not found`, and `"name" in pageItems` is
//!   false then. Assigning to such a name throws the same error.
//! - Assigning `activeDocument` or `selection` without `app.` assigns `app.activeDocument` or the
//!   active document's selection. A top-level `var selection = ...` does the same and does
//!   not make a variable of the script. An assignment to `documents` is ignored outside strict
//!   mode and throws a `TypeError` in strict mode code or with `#strict on`.
//! - After `documents[0]`, documents are listed from the one active most recently to the one
//!   active longest ago. A change a script makes to a document in the back does not move it.
//! - `pageItems` lists every object, with the objects inside groups and compound paths after the
//!   group or compound path, and leaves out layers and ruler guides. The `layers` module gives the
//!   order of a layer's, a group's and a compound path's lists. An index out of range gives
//!   `undefined`; `index` and `getByName` throw `Not found` when nothing matches.
//! - Script coordinates are points with Y up from the bottom of the first artboard
//!   (`DOCUMENTCOORDINATESYSTEM`, the default) or points with Y down from the top-left corner of
//!   the active artboard (`ARTBOARDCOORDINATESYSTEM`), as `app.coordinateSystem` says for the run.
//! - Enumerated values are strings such as `"ZOrderMethod.BRINGTOFRONT"`.
//! - `app.activeDocument` with no document open throws `No active document`.
//! - `app.undo()` and `app.redo()` act on the active document and reach only the steps the run
//!   made; with no such step they change nothing, and with no document open they throw
//!   `No active document`.
//! - Assigning `Document.selection` takes one object, a list of them, `null` or `[]`; every object
//!   must be one of that document's that can be selected, or nothing changes. `undefined` throws.
//! - `app.selectTool(name)` takes a tool's id, its label, or a name of the list cited at
//!   [`TOOL_NAME_PREFIX`], and the tool becomes the current tool when the run ends without an
//!   error. A run that fails leaves the tool as it was.
//! - `controlBounds` is the visible bounds, widened to take in the anchors and direction points of
//!   the shown paths in the object, every path of a compound path counting as shown; a clip group or
//!   clipping layer takes in only its clipping path's.
//! - `Document.views` holds the document's drawn windows ([`crate::Session::window_views`]),
//!   in view-number order, and none without one. View objects keep their window's identity when
//!   windows are renumbered. The screen mode is the app's:
//!   setting it on one view sets it on every view. Its `zoom` is 1 at the window's displayed 100%;
//!   the physical camera scale ranges from 0.0313 to 640 on a standard canvas, from 0.00313 to 640
//!   on a Large Canvas and from 0.000001 to 100,000 on an infinite canvas. The allowed zoom ratios account for the window's display
//!   density with Display Print Size at 100% Zoom enabled. `screenMode` reads
//!   Presentation Mode as `ScreenMode.FULLSCREEN`. Changing a view runs no command, is not
//!   undoable and stays when the run fails.
//!   A center outside the canvas after coordinate conversion throws a `RangeError`.
//! - Members the help pages list that are not here yet throw an error that says so, and `reflect`
//!   leaves them out.
//! - Assigning `hidden`, `locked`, `opacity`, `blendingMode`, `position`, `left`, `top`, `width` or
//!   `height` to an object in a hidden or locked layer, and `zOrder()` on one, throw `Cannot edit`
//!   and change nothing, even for the value the object has. The exception is `opacity` or
//!   `blendingMode` given the value the object has when that changes nothing; on a graph's mark or
//!   label whose series or kind keeps another opacity or blend mode it would still change the graph,
//!   so it is refused too. Its `name` and `note`
//!   still change. An object that is hidden or locked itself, or is in a hidden or locked group,
//!   takes them.
//! - `sliced` is whether the object is an object slice, as Object › Slice › Make makes it, and an
//!   object inside a group or a compound path can be one. Changing it on an object that is hidden or
//!   locked, itself or by a layer or group it is in, or is on a locked artboard throws `Cannot edit`;
//!   the value the object has changes nothing.
//! - `name` and `note` take a number or a Boolean as the text `String(value)` gives.
//! - A compound path whose last path `move` or `remove()` takes out stays, empty.
//! - An object with nothing in it, such as an empty group or a compound path whose paths moved out,
//!   reads its bounds, `position`, `width` and `height` as zeros, and assigning them does nothing.
//! - `reflect` on an object or a class gives each member's type from the declaration that installs
//!   the member ([`classes`]): a class name, `boolean`, `number`, `string`, `Array` for a list of
//!   numbers, the enumeration's name for an enumerated value, and `*` where the value can be of
//!   more than one type.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use craft_geom::{Point, Rect};
use serde_json::{Value, json};
use vectorcraft_color::BlendMode;
use vectorcraft_js::{Data, HostClass, HostError, HostFunction, HostItem, HostMember, MemberInfo, Realm, RunError, host_ref, host_ref_parts};

pub use vectorcraft_script::dom::MAX_TEXT_BYTES;
use vectorcraft_script::dom::{Answer, arg, boolean, class, colors, coordinate, float, given, named, num, number, pair, point, text, whole};
pub(super) use vectorcraft_script::dom::{Described, returns, typed};

use super::{HISTORY_LOST, Host, Link, Savepoint, command, command_kept, command_value, current, data_size};
use crate::{DocState, Document, NodeId, NodeKind, Session, WindowView};

mod clipboard;
mod defaults;
mod gradients;
mod images;
mod item_settings;
pub(super) mod layers;
mod links;
mod matrix;
mod paths;
mod patterns;
mod perspective;
pub mod preferences;
mod print;
mod raster_capture;
#[cfg(test)]
pub(crate) use raster_capture::BEFORE_CAPTURE_EXPORT;
mod resources;
mod save_open;
mod tags;
mod text;
mod tracing;
mod transform;
mod variables;
mod workspaces;

#[cfg(test)]
pub(crate) use paths::index_builds;
#[cfg(test)]
pub(crate) use paths::{PATH_LIST_BUILDS, POINT_LOOKS, REMOVE_ALL_VISITS};
#[cfg(test)]
pub(crate) use print::postscript_name;
#[cfg(test)]
pub(crate) use save_open::with_extension;

pub(super) use text::selection::ToolText;

pub(super) use resources::{Gone as ResourceGone, gone as resources_gone, held as holds_resources};
pub(super) use text::selection::selects_objects;
pub use variables::{MAX_HANDLES, STALE_DATASET, STALE_VARIABLE};

/// Resources a command's steps removed or renamed and gradients whose stops they changed (a
/// document's uid, which of these the step did, and the name), and the names and stops the steps
/// compared.
type GoneResources = (HashSet<(u64, ResourceGone, String)>, u64);

/// What [`after_command`] compares with, taken before each command a script runs
/// ([`variables::before_command`]). The resources earlier commands removed stay noted until the
/// run next looks up a resource object or [`forget_removed`] runs.
pub(super) fn before_command(h: &Host, id: &str) -> Option<(u64, Vec<crate::doc::DataSet>)> {
    tracing::before_command(h);
    variables::before_command(h, id)
}

/// Charges the run for the resource names the last command's steps compared, whether it was kept
/// or not, and whether `vc.run` or the object model ran it.
pub(super) fn charge_scanned(h: &Host) -> std::result::Result<(), HostError> {
    let scanned = std::mem::take(&mut h.dom.resources_gone.borrow_mut().1);
    if scanned > 0 {
        h.charge_call(scanned)?;
    }
    Ok(())
}

/// After each command a script runs ([`variables::after_command`]).
pub(super) fn after_command(h: &Host, before: Option<(u64, Vec<crate::doc::DataSet>)>) {
    variables::after_command(h, before);
}

/// The error for a member read or called with no document open.
pub const NO_ACTIVE_DOCUMENT: &str = "No active document";
/// The error for an object that was deleted, or that came from an earlier run.
pub const STALE_ITEM: &str = "Stale page item";
/// The error for a new name given to a `PluginItem`.
const TRACING_NAME: &str = "The name of a tracing cannot be changed";
/// The error for the tracing's name given to a group that holds an image first.
const NOT_A_TRACING: &str = "Only Image Trace can make a tracing";
/// The error of `move` and `remove()` for a tracing's source image.
const SOURCE_STAYS: &str = "a tracing's source image cannot leave its tracing";
/// The error for a document that was closed, or that came from an earlier run.
pub const STALE_DOCUMENT: &str = "Stale document";
/// The error of `index` and `getByName` when nothing matches.
pub const NOT_FOUND: &str = "Not found";
/// The error of a `getByName` that refuses a name longer than any object of its collection has.
const NAME_TOO_LONG: &str = "the name is too long";
/// The error for a view whose document no longer has a window, or that came from an earlier run.
pub const STALE_VIEW: &str = "Stale view";
/// The most objects one read of a selection gives, and the most a selection assignment takes.
pub const MAX_LISTED: usize = 10_000;
/// The most artboards `Documents.add` makes.
pub const MAX_ARTBOARDS: f64 = 100.0;
/// The largest width or height `Documents.add` takes, in points, as `file.new` takes them.
pub const MAX_SIZE: f64 = 3_999_856.0;

/// The page item classes, with the typename of each kind of object ([`typename`]).
const ITEM_CLASSES: &[&str] = &[
    "PathItem",
    "CompoundPathItem",
    "GroupItem",
    "GraphItem",
    "TextFrame",
    "PlacedItem",
    "RasterItem",
    "SymbolItem",
    "MeshItem",
    "BlendItem",
    "EnvelopeItem",
    "RepeatItem",
    "PlacedDocumentItem",
    "IntertwineItem",
    "PluginItem",
];

/// `app.coordinateSystem`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Coords {
    #[default]
    Document,
    Artboard,
}

const DOCUMENT_COORDS: &str = "CoordinateSystem.DOCUMENTCOORDINATESYSTEM";
const ARTBOARD_COORDS: &str = "CoordinateSystem.ARTBOARDCOORDINATESYSTEM";

#[cfg(test)]
thread_local! {
    /// How many nodes the layer lists of `Layers` objects have looked at on this thread.
    pub(crate) static LAYER_SCANS: Cell<u64> = const { Cell::new(0) };
    /// How many lists of art the art collections have built on this thread.
    pub(crate) static ART_SCANS: Cell<u64> = const { Cell::new(0) };
}

/// What the object model keeps for one run: its coordinate system, the lists of page items and the
/// answers of which objects are on a locked artboard for the last [`ITEM_LISTS`] documents read,
/// each kept while its document is unchanged, the lists of paths, the point changes of a path not
/// written yet, how many times each path's points went stale and each path as the run last saw its
/// points, the paths to clip by once they are in a group, the swatches, patterns, symbols, styles
/// and brushes the run's objects name, whether a call's own savepoint ([`atomically`]) is open, the
/// settings of each `DocumentPreset` the run made, with the size of the values they hold now and
/// the most they may hold (the run's heap), the `Variable` and `Dataset` objects it gave out, the
/// lists of art and layers its layers and groups gave, the active artboard of each document, the
/// tool `app.selectTool` chose last, and its copy of the workspaces.
#[derive(Default)]
pub(super) struct State {
    coords: Cell<Coords>,
    items: RefCell<Vec<ItemList>>,
    locked: RefCell<Vec<LockedList>>,
    /// The last [`paths::PATH_LISTS`] lists of paths a document's, a layer's or a group's
    /// `pathItems` gave ([`paths`]), least recently used first, each kept while its document is
    /// unchanged.
    paths: RefCell<Vec<paths::PathList>>,
    /// A path and its subpaths with the point changes the run has made to it and not written yet
    /// ([`flush`]).
    pending: RefCell<Option<(Item, Vec<craft_geom::path::SubPath>)>>,
    /// The index of the first point of each subpath of the path whose points the run read last,
    /// and what they were counted from ([`paths`]).
    point_starts: RefCell<Option<(paths::Counted, Rc<Vec<usize>>)>>,
    /// The paths of the type whose `TextPath`s the run read last ([`paths::text_path`]).
    text_outlines: RefCell<Vec<paths::text_path::Outline>>,
    /// How many times the points the run read of each path went stale, by document uid and path id
    /// ([`paths`]).
    point_cuts: RefCell<std::collections::HashMap<(u64, u64), u64>>,
    /// Each path whose points the run read, as the run last saw it, by document uid and then path
    /// id ([`paths`]).
    point_nodes: RefCell<std::collections::HashMap<u64, std::collections::HashMap<u64, Arc<crate::doc::Node>>>>,
    /// Each document, by uid, as it was when the run last looked at all the paths in it whose
    /// points it read ([`paths`]).
    point_docs: RefCell<std::collections::HashMap<u64, Arc<Document>>>,
    /// The item the object model is changing ([`edit_item`]), whose points stay valid through the
    /// change.
    editing: Cell<Option<Item>>,
    /// Paths marked by setting `clipping = true` outside a group, for `clipped = true` to use
    /// when they join a group. Clipping assignments consume individual marks, and commands the
    /// script names check them with [`settle_clip_marks`].
    clip_marks: RefCell<HashSet<ClipMark>>,
    /// The resources the steps of kept commands removed or renamed, which the next lookup of a
    /// resource object or [`forget_removed`] marks stale, and how many names the last command's
    /// steps compared, which [`charge_scanned`] charges when the command ends.
    resources_gone: RefCell<GoneResources>,
    /// The swatches, patterns, symbols, styles and brushes the run's objects name ([`resources`]).
    resources: RefCell<resources::Table>,
    saving: Cell<bool>,
    /// The last [`layers::ART_LISTS`] lists of art [`layers`]' collections gave, least recently
    /// used first, each kept while its document is unchanged.
    art: RefCell<Vec<layers::ArtList>>,
    /// The last [`layers::LAYER_LISTS`] lists of layers `layers` gave, least recently used first,
    /// each kept while its document is unchanged.
    layer_lists: RefCell<Vec<layers::LayerList>>,
    /// The uids of the documents whose active artboard `setActiveArtboardIndex` changed.
    pub(super) active_artboards: RefCell<Vec<u64>>,
    /// Each document's uid and revert generation when `setActiveArtboardIndex` last chose its active
    /// artboard, or the script last added or removed one of its artboards.
    pub(super) chosen_artboards: RefCell<Vec<(u64, u64)>>,
    /// Each open document's uid and the index of its active artboard when the run started.
    pub(super) boards_at_start: Vec<(u64, usize)>,
    /// Each document made during the run whose active artboard `setActiveArtboardIndex` chose,
    /// with the index it chose the first time.
    pub(super) boards_chosen_in_new: RefCell<Vec<(u64, usize)>>,
    /// `app.userInteractionLevel` ([`save_open`]).
    save_options: save_open::State,
    /// The print option objects ([`print`]).
    printing: print::State,
    text: text::TextState,
    presets: RefCell<Vec<Vec<(String, Data)>>>,
    preset_bytes: Cell<u64>,
    preset_limit: u64,
    vars: variables::Handles,
    /// What the placed and raster items keep ([`images::State`]).
    images: images::State,
    /// What the tracings keep ([`tracing::State`]).
    tracing: tracing::State,
    tool: Cell<Option<&'static str>>,
    /// The run's copy of the frontend's workspaces and its changes to it ([`workspaces::State`]).
    pub(super) workspaces: workspaces::State,
}

impl State {
    /// The state of a run that starts with the documents `docs` open and whose heap is `heap_bytes`.
    pub(super) fn new(docs: &[DocState], heap_bytes: usize) -> Self {
        Self { boards_at_start: docs.iter().map(|st| (st.uid, active_artboard(st))).collect(), preset_limit: heap_bytes as u64, ..Self::default() }
    }

    /// Whether a call's own savepoint is open: its commands take none of their own.
    pub(super) fn saving(&self) -> bool {
        self.saving.get()
    }

    /// Gives the run the printers the frontend listed (`None`: none can be printed to here), and
    /// whether jobs an earlier run prepared still wait.
    pub(super) fn start_printing(&self, printers: Option<super::printing::Printers>, waiting: bool) {
        self.printing.start(printers, waiting);
    }

    /// The jobs the run prepared for a printer, which the run no longer holds.
    pub(super) fn take_prints(&self) -> Vec<super::printing::PreparedPrint> {
        self.printing.take_jobs()
    }

    /// The id of the tool `app.selectTool` chose last in the run, which becomes the current tool
    /// when the run ends without an error.
    pub(super) fn chosen_tool(&self) -> Option<&'static str> {
        self.tool.get()
    }

    /// Gives the run the text the person has selected, for [`start_text_selection`]: the
    /// document's uid and the tool's `textSelection` option.
    pub(super) fn start_text(&self, uid: u64, selection: Value) {
        *self.text.users.borrow_mut() = Some((uid, selection));
    }

    /// The text that was selected when the script ended ([`end_text_selection`]).
    pub(super) fn tool_selection(&self) -> Option<ToolText> {
        self.text.tool_selection.borrow().clone()
    }

    /// Whether the script chose the selected objects of the document `uid`.
    pub(super) fn objects_chosen(&self, uid: u64) -> bool {
        self.text.objects_chosen.borrow().contains(&uid)
    }
}

/// Selects the text [`State::start_text`] gave, in the first slice of the run.
pub(super) fn start_text_selection(h: &Host) -> std::result::Result<(), HostError> {
    text::selection::start(h)
}

/// Forgets the text the script selected when the command `id`, which ran with `params` and gave
/// `reply`, changed what it rests on ([`text::selection::after`]). A call that runs several
/// commands looks once, after the last.
pub(super) fn follow_text_selection(h: &Host, id: &str, params: &Value, reply: &Value) -> std::result::Result<(), HostError> {
    if h.dom.saving() { Ok(()) } else { text::selection::after(h, id, params, reply) }
}

/// Selects the text frame the text the script selected is in now, before a call that may read the
/// selected objects or act on them ([`text::selection::settle`]).
pub(super) fn settle_text_selection(h: &Host) -> std::result::Result<(), HostError> {
    text::selection::settle(h)
}

/// The uid of the document the script has text selected in, with that document's selection and its
/// selections while the text was in other frames ([`text::selection::rests_on`]). `None` with no
/// text selected, and inside an object-model call, which sets the selected text itself.
pub(super) fn held_text_selection(h: &Host) -> Option<(u64, crate::Selection, Vec<crate::Selection>)> {
    if h.dom.saving() { None } else { text::selection::rests_on(h) }
}

/// Keeps the text that is selected when the script ends for the Type tool.
pub(super) fn end_text_selection(h: &Host) -> std::result::Result<(), HostError> {
    let selection = text::selection::for_tool(h)?;
    *h.dom.text.tool_selection.borrow_mut() = selection;
    Ok(())
}

/// Runs `f`, whose commands are kept together or put back together: when `f` fails, every
/// document, the selection and the undo histories are as they were before it, with no undo step
/// and no change to the document's saved state, and the growth its commands were charged is not
/// counted. Point changes that wait in [`State`] are written first, so a failure in `f` does not
/// put them back.
fn atomically<T>(h: &Host, f: impl FnOnce(&Host) -> std::result::Result<T, HostError>) -> std::result::Result<T, HostError> {
    if h.dom.saving.get() {
        return f(h);
    }
    flush(h)?;
    // The removals noted before `f` are applied first, so that a failure drops only the ones its
    // commands noted.
    resources::settle_removed(h);
    let save = Savepoint::take(&mut h.session.borrow_mut(), "edit.duplicate");
    let styles = text::styles::mark(h);
    let mark = h.growth_mark();
    h.dom.saving.set(true);
    let r = f(h);
    h.dom.saving.set(false);
    if r.is_ok() {
        save.keep(&mut h.session.borrow_mut());
        text::selection::follow(h)?;
        return r;
    }
    {
        let mut s = h.session.borrow_mut();
        h.put_growth_back(mark);
        if !save.restore(&mut s) {
            return Err(HostError::Abort(HISTORY_LOST.to_string()));
        }
    }
    // The resources `f`'s commands removed are back with the documents.
    h.dom.resources_gone.borrow_mut().0.clear();
    // Style objects are put back with the documents.
    text::styles::put_back(h, styles);
    r
}

/// Makes the run's swatch, symbol, style and brush objects whose resource a command removed or
/// renamed stale, so a new resource that takes the name later is not theirs, and checks every
/// object against the documents after a `vc.run` command. The check is charged to the run.
pub(super) fn forget_removed(h: &Host) -> std::result::Result<(), HostError> {
    resources::forget_removed(h)
}

/// A document's uid, the document as it was, and the ids of its page items then.
type ItemList = (u64, Arc<Document>, Rc<Vec<NodeId>>);

/// A path in [`State`]'s `clip_marks`: its document's uid and revert generation, and its id. The art
/// a revert loads can have the ids of the art before it.
pub(super) type ClipMark = (u64, u64, NodeId);

/// The [`ClipMark`] of the object `id` of `st`.
fn clip_mark(st: &DocState, id: NodeId) -> ClipMark {
    (st.uid, st.reverts, id)
}

/// Whether the path of a mark clips no group or layer yet, in one of `docs` that was not reverted since.
fn waits_to_clip(docs: &[DocState], &(uid, reverts, id): &ClipMark) -> bool {
    let st = docs.iter().find(|st| (st.uid, st.reverts) == (uid, reverts));
    st.is_some_and(|st| st.doc.node(id).is_none_or(|n| !paths::clips_parent(&st.doc, n)))
}

/// The marks when a batch starts, whose steps settle them ([`settle_batch_marks`]). `None` without a mark.
pub(super) fn held_clip_marks(h: &Host) -> Option<HashSet<ClipMark>> {
    let marks = h.dom.clip_marks.borrow();
    (!marks.is_empty()).then(|| marks.clone())
}

/// After a step of a batch, drops from `marks` what [`settle_clip_marks`] drops after a command. → how many it checked.
pub(super) fn settle_batch_marks(docs: &[DocState], marks: &mut HashSet<ClipMark>) -> u64 {
    let checked = marks.len() as u64;
    marks.retain(|mark| waits_to_clip(docs, mark));
    checked
}

/// Before and after a command the script names, drops marks for paths that clip their group or
/// layer and marks from closed or reverted documents. Each check charges for the marks it scans.
pub(super) fn settle_clip_marks(h: &Host) -> std::result::Result<(), HostError> {
    let mut marks = h.dom.clip_marks.borrow_mut();
    if marks.is_empty() {
        return Ok(());
    }
    h.charge_call(marks.len() as u64)?;
    let s = h.session.borrow();
    marks.retain(|mark| waits_to_clip(s.documents(), mark));
    Ok(())
}

/// A document's uid, the document and its new art ([`Document::new_art`]) as they were, and for
/// each object of a layer or sublayer asked about then, whether it was on a locked artboard.
type LockedList = (u64, Arc<Document>, Arc<HashSet<NodeId>>, HashMap<NodeId, bool>);

/// How many documents' lists [`State`] keeps at once, of each kind.
const ITEM_LISTS: usize = 4;

/// The kept list of the document `uid` as `doc` is, if there is one.
fn kept_items(lists: &[ItemList], uid: u64, doc: &Arc<Document>) -> Option<Rc<Vec<NodeId>>> {
    lists.iter().find(|(u, d, _)| *u == uid && Arc::ptr_eq(d, doc)).map(|(_, _, ids)| ids.clone())
}

/// Keeps `list` in place of any earlier list of the same document, dropping the least recently
/// kept list beyond [`ITEM_LISTS`].
fn keep_items(lists: &mut Vec<ItemList>, list: ItemList) {
    lists.retain(|(u, _, _)| *u != list.0);
    if lists.len() >= ITEM_LISTS {
        lists.remove(0);
    }
    lists.push(list);
}

/// Whether node `id` of `st` is on a locked artboard ([`Document::on_locked_artboard`]). Each
/// object of a layer or sublayer is measured once while the document and its new art stay as they
/// are, so the members of a group are answered with one measurement of the group.
fn on_locked_artboard(h: &Host, st: &DocState, id: NodeId) -> bool {
    if !st.doc.artboards.iter().any(|a| a.locked) {
        return false;
    }
    let Some(object) = st.doc.layer_object(id).map(|n| n.id) else {
        return false;
    };
    let new_art = st.doc.new_art.get();
    let mut lists = h.dom.locked.borrow_mut();
    let at = match lists.iter().position(|(u, d, n, _)| *u == st.uid && Arc::ptr_eq(d, &st.doc) && Arc::ptr_eq(n, &new_art)) {
        Some(at) => at,
        None => {
            lists.retain(|(u, ..)| *u != st.uid);
            if lists.len() >= ITEM_LISTS {
                lists.remove(0);
            }
            lists.push((st.uid, st.doc.clone(), new_art, HashMap::new()));
            lists.len() - 1
        }
    };
    match lists.get_mut(at) {
        Some((.., held)) => *held.entry(object).or_insert_with(|| st.doc.on_locked_artboard(object)),
        None => st.doc.on_locked_artboard(object),
    }
}

/// A member function: the run's host and the call's arguments, `this` first.
type Member = fn(&Host, &[Data]) -> Answer;

/// A member function that first writes the point changes waiting in [`State`] ([`flush`]).
fn function(link: &Link, f: Member) -> HostFunction {
    call(link, f, true)
}

/// A member function of the points of a path, which reads and adds to the point changes waiting in
/// [`State`] instead of writing them first.
fn point_function(link: &Link, f: Member) -> HostFunction {
    call(link, f, false)
}

fn call(link: &Link, f: Member, flushing: bool) -> HostFunction {
    let l = link.clone();
    Rc::new(move |a: Vec<Data>| {
        let h = current(&l)?;
        h.charge_call(16 + a.iter().map(data_size).sum::<u64>())?;
        if flushing {
            flush(&h)?;
        }
        settle_text_selection(&h)?;
        f(&h, &a)
    })
}

/// Writes the point changes of a path that wait in [`State`] with one command ([`paths::flush`]).
pub(super) fn flush(h: &Host) -> std::result::Result<(), HostError> {
    paths::flush(h)
}

/// Notes the changes a command made to the points of the paths the run has read
/// ([`paths::see_all_points`]).
pub(super) fn see_points(h: &Host) -> std::result::Result<(), HostError> {
    paths::see_all_points(h)
}

fn get(link: &Link, f: Member) -> HostMember {
    HostMember::Get(function(link, f))
}

fn property(link: &Link, g: Member, s: Member) -> HostMember {
    HostMember::Property { get: function(link, g), set: function(link, s) }
}

fn method(link: &Link, f: Member) -> HostMember {
    HostMember::Method(function(link, f))
}

/// [`get`], [`property`] and [`method`] for a member of the points of a path ([`point_function`]).
fn point_get(link: &Link, f: Member) -> HostMember {
    HostMember::Get(point_function(link, f))
}

fn point_property(link: &Link, g: Member, s: Member) -> HostMember {
    HostMember::Property { get: point_function(link, g), set: point_function(link, s) }
}

fn point_method(link: &Link, f: Member) -> HostMember {
    HostMember::Method(point_function(link, f))
}

/// A member the help pages list that is not available yet: reading or assigning it throws, after
/// the check that a document, layer, page item, path point, text path, text range or `GroupItems` collection
/// `this` is still there.
/// `hasOwnProperty` is false for it, so a script that checks for the member first skips it, and
/// `reflect` leaves it out.
pub(super) fn later(link: &Link, class: &'static str, name: &'static str) -> Described {
    let message = format!("{class}.{name} is not available yet");
    let l = link.clone();
    let f: HostFunction = Rc::new(move |a: Vec<Data>| {
        let h = current(&l)?;
        h.charge_call(16)?;
        match class {
            "Document" => {
                doc_of(&h, arg(&a, 0), "Document")?;
            }
            "Layer" => {
                layers::layer_of(&h, arg(&a, 0))?;
            }
            c if c == "PageItem" || ITEM_CLASSES.contains(&c) => {
                item_of(&h, arg(&a, 0))?;
            }
            "PathPoint" => {
                paths::this_point(&h, &a)?;
            }
            "TextPath" => paths::text_path::check(&h, &a)?,
            "TextRange" => {
                text::check_range(&h, arg(&a, 0))?;
            }
            _ => {}
        }
        Err(HostError::Error(message.clone()))
    });
    (name.to_string(), HostMember::Unavailable(f), MemberInfo { unavailable: true, ..MemberInfo::default() })
}

/// A node id in a handle: its high and low 32 bits, each exact as a number.
fn id_parts(id: NodeId) -> [f64; 2] {
    [float(id.0 >> 32), float(id.0 & 0xffff_ffff)]
}

/// The node id [`id_parts`] gave as `high` and `low`.
fn id_of(high: f64, low: f64) -> Option<NodeId> {
    let (high, low) = (whole(high)?, whole(low)?);
    (high <= 0xffff_ffff && low <= 0xffff_ffff).then_some(NodeId((high << 32) | low))
}

/// The handle of `d` when it is an object of `class` (or of a page item class, for `"PageItem"`).
fn handle_of(d: &Data, class: &str) -> Option<Vec<f64>> {
    let (c, handle) = host_ref_parts(d)?;
    let matches = if class == "PageItem" { ITEM_CLASSES.contains(&c) } else { c == class };
    matches.then_some(handle)
}

/// A document an object of the model names: its index among the open documents and its uid.
#[derive(Clone, Copy)]
struct Doc {
    index: usize,
    uid: u64,
}

/// A page item: its document and its id.
#[derive(Clone, Copy)]
struct Item {
    doc: Doc,
    id: NodeId,
}

/// The open document with `uid`, when the run's number in a handle is this run's.
fn find_doc(h: &Host, run: f64, uid: f64) -> Option<Doc> {
    if whole(run) != Some(h.run) {
        return None;
    }
    let uid = whole(uid)?;
    let s = h.session.borrow();
    s.documents().iter().position(|d| d.uid == uid).map(|index| Doc { index, uid })
}

/// The document `d` names: a `Document` or a `PageItems` object.
fn doc_of(h: &Host, d: &Data, class: &str) -> std::result::Result<Doc, HostError> {
    let Some(handle) = handle_of(d, class) else { return Err(HostError::Type(format!("this is not a {class}"))) };
    match handle.as_slice() {
        [run, uid] => find_doc(h, *run, *uid).ok_or_else(|| HostError::Error(STALE_DOCUMENT.into())),
        _ => Err(HostError::Type(format!("this is not a {class}"))),
    }
}

fn node_handle(h: &Host, st: &DocState, id: NodeId) -> [f64; 5] {
    let [high, low] = id_parts(id);
    [float(h.run), float(st.uid), high, low, float(st.reverts)]
}

/// The handle of a collection that lists the art of the layer, group or compound path `id` in the
/// document `uid`, with the document's revert count as [`node_handle`] gives it, so that a
/// collection read before File > Revert is stale.
fn scoped_handle(h: &Host, uid: u64, id: NodeId) -> [f64; 5] {
    let [high, low] = id_parts(id);
    let reverts = h.session.borrow().documents().iter().find(|d| d.uid == uid).map_or(0, |d| d.reverts);
    [float(h.run), float(uid), high, low, float(reverts)]
}

fn node_of(h: &Host, handle: &[f64]) -> Option<(Doc, NodeId)> {
    let &[run, uid, high, low, reverts] = handle else { return None };
    let doc = find_doc(h, run, uid)?;
    if h.session.borrow().documents().get(doc.index)?.reverts != whole(reverts)? {
        return None;
    }
    Some((doc, id_of(high, low)?))
}

/// The page item `d` names, which must still be in its document and still be of its class (an
/// embedded `PlacedItem` is a `RasterItem` after, and its old object is stale).
fn item_of(h: &Host, d: &Data) -> std::result::Result<Item, HostError> {
    let Some((class, handle)) = host_ref_parts(d).filter(|(c, _)| ITEM_CLASSES.contains(c)) else {
        return Err(HostError::Type("this is not a page item".into()));
    };
    let (doc, id) = match handle.as_slice() {
        [_, _, _, _, _] => node_of(h, &handle).ok_or_else(|| HostError::Error(STALE_ITEM.into()))?,
        &[run, uid, _, _, _, slot] => {
            let id = images::pending_id(h, run, uid, slot)?;
            (find_doc(h, run, uid).ok_or_else(|| HostError::Error(STALE_ITEM.into()))?, id)
        }
        _ => return Err(HostError::Type("this is not a page item".into())),
    };
    let original = id;
    let id = if class == "PluginItem" { tracing::follow(h, doc.uid, id) } else { id };
    let s = h.session.borrow();
    let st = &s.documents()[doc.index];
    if st.doc.node(id).is_none_or(|n| typename(n) != Some(class) || (class == "PluginItem" && !tracing::same_source(h, doc.uid, original, n))) {
        return Err(HostError::Error(STALE_ITEM.into()));
    }
    Ok(Item { doc, id })
}

/// The typename of a node, or `None` for one that is not a page item (a layer or a ruler guide).
fn typename(n: &crate::doc::Node) -> Option<&'static str> {
    Some(match &n.kind {
        NodeKind::Layer { .. } | NodeKind::RulerGuide { .. } => return None,
        NodeKind::Group { .. } if n.extras().graph.is_some() => "GraphItem",
        NodeKind::Group { .. } if crate::cmd::is_trace_group(n) => "PluginItem",
        NodeKind::Group { .. } => "GroupItem",
        NodeKind::Path { .. } => "PathItem",
        NodeKind::Compound { .. } => "CompoundPathItem",
        NodeKind::Text(_) => "TextFrame",
        NodeKind::Image(image) if image.link.is_some() => "PlacedItem",
        NodeKind::Image(_) => "RasterItem",
        NodeKind::SymbolInstance { .. } => "SymbolItem",
        NodeKind::Mesh(_) => "MeshItem",
        NodeKind::Blend { .. } => "BlendItem",
        NodeKind::Envelope { .. } => "EnvelopeItem",
        NodeKind::Repeat(_) => "RepeatItem",
        NodeKind::PlacedDocument(_) => "PlacedDocumentItem",
        NodeKind::Intertwine { .. } => "IntertwineItem",
    })
}

fn doc_ref(h: &Host, uid: u64) -> Data {
    host_ref("Document", &[float(h.run), float(uid)])
}

fn item_ref(h: &Host, st: &DocState, id: NodeId) -> Data {
    match st.doc.node(id) {
        Some(n) => match typename(n) {
            Some("PlacedItem") => images::bound_ref(h, st, id).unwrap_or_else(|| host_ref("PlacedItem", &node_handle(h, st, id))),
            Some("PluginItem") => {
                tracing::remember_source(h, st.uid, n);
                host_ref("PluginItem", &node_handle(h, st, tracing::origin(h, st.uid, id)))
            }
            Some(t) => host_ref(t, &node_handle(h, st, id)),
            None => layers::layer_ref(h, st.uid, id),
        },
        None => Data::Null,
    }
}

/// The ids of a document's page items, topmost first, each group or compound path before the
/// objects in it ([`State`] keeps the lists of the last documents read). Building the list again,
/// after an edit or for another document, counts against the run's host-call allowance as a list
/// of that many objects does ([`list_charge`]).
fn page_items(h: &Host, st: &DocState) -> std::result::Result<Rc<Vec<NodeId>>, HostError> {
    if let Some(ids) = kept_items(&h.dom.items.borrow(), st.uid, &st.doc) {
        return Ok(ids);
    }
    fn walk(nodes: &[Arc<crate::doc::Node>], out: &mut Vec<NodeId>) {
        for n in nodes.iter().rev() {
            match &n.kind {
                NodeKind::Layer { children, .. } => walk(children, out),
                NodeKind::RulerGuide { .. } => {}
                _ => {
                    out.push(n.id);
                    if let Some(children) = n.children() {
                        // The source image an Image Trace object keeps hidden as its first child is
                        // reached through that object's `tracing`.
                        let source = usize::from(crate::cmd::is_trace_group(n));
                        walk(children.get(source..).unwrap_or_default(), out);
                    }
                }
            }
        }
    }
    let mut ids = Vec::new();
    walk(&st.doc.layers, &mut ids);
    h.charge_call(list_charge(ids.len()))?;
    let ids = Rc::new(ids);
    keep_items(&mut h.dom.items.borrow_mut(), (st.uid, st.doc.clone(), ids.clone()));
    Ok(ids)
}

/// The bytes a list of `n` objects that a collection builds again counts against the run's
/// host-call allowance, as the selection's list counts them ([`selection_of`]).
pub(super) fn list_charge(n: usize) -> u64 {
    16u64.saturating_mul(n as u64)
}

/// The objects directly in the layers and sublayers of a document: what deleting every page item
/// deletes.
fn top_items(d: &Document) -> Vec<NodeId> {
    fn walk(nodes: &[Arc<crate::doc::Node>], out: &mut Vec<NodeId>) {
        for n in nodes {
            match &n.kind {
                NodeKind::Layer { children, .. } => walk(children, out),
                NodeKind::RulerGuide { .. } => {}
                _ => out.push(n.id),
            }
        }
    }
    let mut out = Vec::new();
    walk(&d.layers, &mut out);
    out
}

/// Whether `n` and every object inside it are shown and unlocked. The source image an Image Trace
/// object keeps hidden as its first child is part of that object and is not counted.
fn all_editable(n: &crate::doc::Node) -> bool {
    let source = usize::from(crate::cmd::is_trace_group(n));
    n.visible && !n.locked && n.children().is_none_or(|c| c.iter().skip(source).all(|c| all_editable(c)))
}

/// Whether the object and every layer and group it is in are shown and unlocked.
fn editable(d: &Document, id: NodeId) -> bool {
    d.ancestry(id).is_some_and(|a| a.iter().chain(std::iter::once(&id)).all(|i| d.node(*i).is_some_and(|n| n.visible && !n.locked)))
}

/// The two rectangles script coordinates are measured from.
struct Frame {
    /// The first artboard's left edge and bottom edge.
    left0: f64,
    bottom0: f64,
    /// The active artboard's left edge and top edge.
    left: f64,
    top: f64,
}

/// The index of the active artboard of `st`, as the view keeps it.
pub(super) fn active_artboard(st: &DocState) -> usize {
    let index_of = |id: u32| st.doc.artboards.iter().position(|a| a.id == id);
    st.active_artboard.and_then(index_of).or_else(|| st.doc.opened_artboard.and_then(index_of)).unwrap_or(0)
}

fn frame(st: &DocState) -> std::result::Result<Frame, HostError> {
    let (Some(first), Some(active)) = (st.doc.artboards.first(), st.doc.artboards.get(active_artboard(st))) else {
        return Err(HostError::Error("the document has no artboards".into()));
    };
    Ok(Frame { left0: first.rect.x0, bottom0: first.rect.y1, left: active.rect.x0, top: active.rect.y0 })
}

impl Frame {
    /// A point in document coordinates as the script sees it in `c`.
    fn to_script(&self, c: Coords, p: Point) -> [f64; 2] {
        match c {
            Coords::Document => [p.x - self.left0, self.bottom0 - p.y],
            Coords::Artboard => [p.x - self.left, p.y - self.top],
        }
    }

    /// A point the script gave in `c`, in document coordinates.
    fn to_document(&self, c: Coords, p: [f64; 2]) -> Point {
        match c {
            Coords::Document => Point::new(p[0] + self.left0, self.bottom0 - p[1]),
            Coords::Artboard => Point::new(p[0] + self.left, p[1] + self.top),
        }
    }

    /// `[left, top, right, bottom]` of `r` as the script sees it.
    fn bounds(&self, c: Coords, r: Rect) -> Data {
        let a = self.to_script(c, Point::new(r.x0, r.y0));
        let b = self.to_script(c, Point::new(r.x1, r.y1));
        Data::Array(vec![num(a[0]), num(a[1]), num(b[0]), num(b[1])])
    }
}

fn coords_of(d: &Data) -> std::result::Result<Coords, HostError> {
    match d {
        Data::String(s) if s == DOCUMENT_COORDS => Ok(Coords::Document),
        Data::String(s) if s == ARTBOARD_COORDS => Ok(Coords::Artboard),
        _ => Err(HostError::Type("give a CoordinateSystem value".into())),
    }
}

/// Selects `before` again in the active document `doc` with the selection commands, so that the
/// journal holds the change: a Layers panel target, a dynamic symbol instance's object or an Objects
/// on Path group's object with its own command, else type paths as type paths or the objects in
/// their order with their direct-selected anchors, then the segments, the ruler guides and the key
/// object, guide or anchor. Objects that are now deleted, hidden or locked are left out.
fn restore_selection(h: &Host, doc: &Document, before: &crate::doc::Selection) -> std::result::Result<(), HostError> {
    // Slices selected with the Slice Selection tool are the whole selection when there are any.
    let slices: Vec<u64> = before.slices.iter().filter(|i| doc.is_slice(**i)).map(|i| i.0).collect();
    if !slices.is_empty() {
        command(h, "object.slice.select", &json!({"slices": slices}))?;
        return Ok(());
    }
    let keep = |id: &NodeId| editable(doc, *id);
    // Each of these commands sets the whole selection. One that refuses (its object is no longer
    // inside the isolated group, or a symbol's object is now hidden) changes nothing, and the
    // objects are selected as below.
    if let Some(t) = before.target.filter(keep)
        && done_unless_refused(command(h, "layer.target", &json!({"id": t.0})))?
    {
        return Ok(());
    }
    if let Some(p) = before.symbol_part.as_ref().filter(|p| keep(&p.instance))
        && done_unless_refused(command(h, "symbol.instance.selectPart", &json!({"id": p.instance.0, "path": p.path})))?
    {
        return Ok(());
    }
    if let Some(m) = before.on_path_member.filter(keep)
        && done_unless_refused(command(h, "object.objectsOnPath.selectMember", &json!({"member": m.0})))?
    {
        return Ok(());
    }
    let partial = |id: &NodeId| before.anchors.contains_key(id) || before.segments.contains_key(id);
    // Anchors and segments the change removed (a path opened or given fewer points) are left out.
    let left = |id: &NodeId, p: usize, test: &dyn Fn(&craft_geom::path::SubPath) -> bool| {
        doc.node(*id).and_then(|n| n.path_data()).is_some_and(|pd| pd.subpaths.get(p).is_some_and(test))
    };
    let anchor_left = |id: &NodeId, p: usize, k: usize| left(id, p, &|sp| k < sp.anchors.len());
    let segment_left = |id: &NodeId, p: usize, k: usize| left(id, p, &|sp| sp.has_segment(k, true));
    let kept: Vec<NodeId> = before.objects.iter().copied().filter(keep).collect();
    let ids = || json!({"ids": kept.iter().map(|i| i.0).collect::<Vec<_>>()});
    if kept.is_empty() {
        command(h, "select.none", &json!({}))?;
    } else if before.is_type_paths() && done_unless_refused(command(h, "select.typePath", &ids()))? {
        // Refused when one of them has no type path now; they are then selected as objects below.
    } else if !kept.iter().any(partial) {
        command(h, "select.set", &ids())?;
    } else {
        // One `select.anchorsMany` selects every object in its order: a partly selected path with
        // its anchors, a whole path with all of them and any other object with none. A path with
        // only segments selected gets no anchors here, so `select.segments` below selects it with
        // just those segments.
        let items: Vec<Value> = kept
            .iter()
            .map(|i| {
                let anchors: Vec<[usize; 2]> = match before.anchors.get(i) {
                    Some(a) => a.iter().filter(|(p, k)| anchor_left(i, *p, *k)).map(|(p, k)| [*p, *k]).collect(),
                    // A path with only segments selected gets them back below, with no anchors.
                    None if before.segments.contains_key(i) => Vec::new(),
                    None => doc.node(*i).and_then(|n| n.path_data()).map(|p| p.anchors().map(|(s, k, _)| [s, k]).collect()).unwrap_or_default(),
                };
                json!({"id": i.0, "anchors": anchors})
            })
            .collect();
        let mut picks = json!({"items": items, "mode": "set"});
        // The handles that Direction Handles showed stay in view while the same anchors are selected.
        let same_picks = kept == before.objects
            && before.segments.is_empty()
            && kept.iter().all(|i| before.anchors.get(i).is_some_and(|a| a.iter().all(|(p, k)| anchor_left(i, *p, *k))));
        if before.direction_handles && same_picks {
            picks["directionHandles"] = json!(true);
        }
        command(h, "select.anchorsMany", &picks)?;
    }
    for (i, segments) in before.segments.iter().filter(|(i, _)| keep(i)) {
        let segments: Vec<[usize; 2]> = segments.iter().filter(|(p, k)| segment_left(i, *p, *k)).map(|(p, k)| [*p, *k]).collect();
        if segments.is_empty() {
            continue;
        }
        command(h, "select.segments", &json!({"id": i.0, "segments": segments, "mode": "add"}))?;
    }
    let guides: Vec<NodeId> = doc.ruler_guides().into_iter().filter_map(|g| g.id).collect();
    let index = |id: &NodeId| guides.iter().position(|g| g == id);
    let picked: Vec<usize> = before.guides.iter().filter_map(index).collect();
    // Guides that are locked now, and a key that no longer qualifies (the objects beside it are
    // gone), stay unselected: those commands refuse them and change nothing.
    if !picked.is_empty() {
        done_unless_refused(command(h, "guide.select", &json!({"indexes": picked, "toggle": true})))?;
    }
    let key = if let Some((id, (p, k))) = before.key_anchor.filter(|(id, _)| keep(id)) {
        Some(json!({"id": id.0, "anchor": [p, k]}))
    } else if let Some(id) = before.key.filter(keep) {
        Some(json!({"id": id.0}))
    } else {
        before.key_guide.as_ref().and_then(index).map(|g| json!({"guide": g}))
    };
    if let Some(key) = key {
        done_unless_refused(command(h, "select.key", &key))?;
    }
    Ok(())
}

/// The result `r` of a selection command that [`restore_selection`] runs: `true` when it ran and
/// `false` when it refused (an `Error`, which changes nothing). Any other error, such as an
/// internal failure or a request to stop, is returned, so the run ends with it.
fn done_unless_refused(r: std::result::Result<Data, HostError>) -> std::result::Result<bool, HostError> {
    match r {
        Ok(_) => Ok(true),
        Err(HostError::Error(_)) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Makes `layer` the current layer of the active document `uid` again, with `rows` the highlighted
/// Layers panel rows, after selecting objects made the layer of the last of them current and
/// cleared the rows. Nothing runs when `layer` is gone. `layer.highlight` puts the rows back when
/// they changed, and then `layer.setCurrent` with `keepRows` makes `layer` current when it is not.
fn restore_layer(h: &Host, uid: u64, layer: Option<NodeId>, rows: &[NodeId]) -> std::result::Result<(), HostError> {
    let Some(layer) = layer else { return Ok(()) };
    let rows = {
        let s = h.session.borrow();
        let Some(st) = s.active().filter(|st| st.uid == uid) else { return Ok(()) };
        if st.doc.node(layer).is_none() {
            return Ok(());
        }
        let rows: Vec<NodeId> = rows.iter().copied().filter(|r| st.doc.node(*r).is_some()).collect();
        (st.highlighted_rows() != rows).then(|| rows.iter().map(|r| r.0).collect::<Vec<_>>())
    };
    if let Some(rows) = rows {
        command(h, "layer.highlight", &json!({"ids": rows, "mode": "set"}))?;
    }
    let current = h.session.borrow().active().is_some_and(|st| st.active_layer == Some(layer));
    if !current {
        command(h, "layer.setCurrent", &json!({"id": layer.0, "keepRows": true}))?;
    }
    Ok(())
}

/// Runs `f` with the document `uid` active, and makes the document that was active before active
/// again after. With `keep_selection`, the document's selection is put back as it was when `f`'s
/// commands changed it (commands given ids select them first), direct-selected anchors, segments,
/// ruler guides, slices, the key, a Layers panel target and an object chosen inside a dynamic
/// symbol instance or an Objects on Path group included, less the objects that are now deleted,
/// hidden or locked; the current layer, which selecting art changes, is put back too while it is
/// still a layer that can be edited. `f`'s commands and the steps that put things back succeed or fail together
/// ([`atomically`]): when putting back the selection, the layer or the active document fails, `f`'s
/// changes are undone as well.
fn on_doc<T>(
    h: &Host,
    uid: u64,
    keep_selection: bool,
    f: impl FnOnce(&Host) -> std::result::Result<T, HostError>,
) -> std::result::Result<T, HostError> {
    on_doc_layer(h, uid, keep_selection, true, f)
}

/// [`on_doc`], with `keep_layer` false for `f`s that choose the current layer (`layers.add()`,
/// `activeLayer = layer`): the selection is put back, and the layer `f` left current stays current.
fn on_doc_layer<T>(
    h: &Host,
    uid: u64,
    keep_selection: bool,
    keep_layer: bool,
    f: impl FnOnce(&Host) -> std::result::Result<T, HostError>,
) -> std::result::Result<T, HostError> {
    atomically(h, |h| on_doc_steps(h, uid, keep_selection, keep_layer, f))
}

/// The steps of [`on_doc_layer`].
fn on_doc_steps<T>(
    h: &Host,
    uid: u64,
    keep_selection: bool,
    keep_layer: bool,
    f: impl FnOnce(&Host) -> std::result::Result<T, HostError>,
) -> std::result::Result<T, HostError> {
    let (index, active, before, layer, activated) = {
        let s = h.session.borrow();
        let index = s.documents().iter().position(|d| d.uid == uid).ok_or_else(|| HostError::Error(STALE_DOCUMENT.into()))?;
        let st = &s.documents()[index];
        (index, s.active_index(), st.selection.clone(), (st.active_layer, st.highlighted_rows()), st.activated)
    };
    let switch = active != Some(index);
    if switch {
        command(h, "document.activate", &json!({"index": index}))?;
    }
    let r = f(h);
    let layer = if keep_layer {
        layer
    } else {
        let s = h.session.borrow();
        s.active().filter(|st| st.uid == uid).map_or(layer, |st| (st.active_layer, st.highlighted_rows()))
    };
    let mut restored = Ok(());
    if keep_selection {
        let doc = {
            let s = h.session.borrow();
            s.active().filter(|st| st.uid == uid && st.selection != before).map(|st| st.doc.clone())
        };
        if let Some(doc) = doc {
            restored = restore_selection(h, &doc, &before);
        }
        if restored.is_ok() {
            restored = restore_layer(h, uid, layer.0, &layer.1);
        }
    }
    // The document that was active is active again before any error is given: an error that ends
    // the run first, then `f`'s error, then the selection's, then the switch back's.
    let back = match active {
        Some(a) if switch => command(h, "document.activate", &json!({"index": a})).map(drop),
        _ => Ok(()),
    };
    // The switch for the change does not move the document up in `documents`.
    if switch
        && back.is_ok()
        && let Some(st) = h.session.borrow_mut().document_mut(uid)
    {
        st.activated = activated;
    }
    first_error(r, restored, back)
}

/// [`on_doc`]'s result from `f`'s result `r`, then putting back the selection and the layer
/// (`restored`) and the active document (`back`): an error that ends the run first, since a
/// script could catch `f`'s ordinary error, then the first error in that order.
fn first_error<T>(
    r: std::result::Result<T, HostError>,
    restored: std::result::Result<(), HostError>,
    back: std::result::Result<(), HostError>,
) -> std::result::Result<T, HostError> {
    if !r.as_ref().is_err_and(ends_run) {
        restored.as_ref().err().into_iter().chain(back.as_ref().err()).find(|e| ends_run(e)).map_or(Ok(()), |e| Err(e.clone()))?;
    }
    let v = r?;
    restored?;
    back?;
    Ok(v)
}

/// Whether `e` ends the run, so that a script cannot catch it.
fn ends_run(e: &HostError) -> bool {
    match e {
        HostError::Abort(_) | HostError::Limit(_) => true,
        HostError::Marked { error, .. } | HostError::Authored(error) => ends_run(error),
        _ => false,
    }
}

/// Marks stale the style objects whose styles a command the run ran removed or renamed, and notes
/// the swatches, symbols, styles and brushes it removed or renamed with the ones earlier commands
/// removed. No text is selected any more after a batch with a step that ended the text selection, or
/// one that selected objects of its document. A path that a step of a batch gave a group or layer to
/// clip has no mark any more.
pub(super) fn after_kept_command(h: &Host) {
    let (taken, scanned, ends_text_selection, objects_chosen, clip_marks) = {
        let mut s = h.session.borrow_mut();
        let trail = &mut s.script_style_trail;
        (
            std::mem::take(&mut trail.resources_gone),
            std::mem::take(&mut trail.resources_scanned),
            trail.ends_text_selection,
            std::mem::take(&mut trail.objects_chosen),
            trail.clip_marks.take(),
        )
    };
    if let Some(waiting) = clip_marks {
        h.dom.clip_marks.borrow_mut().retain(|mark| waiting.contains(mark));
    }
    if ends_text_selection {
        text::selection::end_for_objects(h);
    }
    // An object-model call that runs a batch sets the selected text itself.
    if !h.dom.saving() {
        for uid in objects_chosen {
            text::selection::end_in(h, uid);
        }
    }
    {
        let mut gone = h.dom.resources_gone.borrow_mut();
        gone.0.extend(taken);
        gone.1 = gone.1.saturating_add(scanned);
    }
    text::styles::after_command(h);
}

/// After a command that is not kept: the resource names its steps compared are charged
/// ([`charge_scanned`]), and the resources they removed are not marked stale.
pub(super) fn keep_scanned(h: &Host) {
    let scanned = std::mem::take(&mut h.session.borrow_mut().script_style_trail.resources_scanned);
    let mut gone = h.dom.resources_gone.borrow_mut();
    gone.1 = gone.1.saturating_add(scanned);
}

/// Runs `id` with `params` on the item's document, its selection kept, as one change: when the
/// selection cannot be put back, the edit is undone too. The points the run read of the item's
/// paths stay valid through the change ([`paths::see_all_points`]).
fn edit_item(h: &Host, item: Item, id: &str, params: &Value) -> std::result::Result<Data, HostError> {
    edit_item_with(h, item, |h| command(h, id, params))
}

/// Runs `f` on the item's document as [`edit_item`] runs its command. `f` runs after the document
/// is made active, so bounds it reads take in type that the switch measured again (in the
/// document's own composite fonts, [`Session::set_active`]).
fn edit_item_with<T>(h: &Host, item: Item, f: impl FnOnce(&Host) -> std::result::Result<T, HostError>) -> std::result::Result<T, HostError> {
    paths::see_all_points(h)?;
    let kept = h.dom.editing.replace(Some(item));
    let r = atomically(h, |h| on_doc(h, item.doc.uid, true, f));
    h.dom.editing.set(kept);
    r
}

/// Runs `f`, whose commands edit `item`'s document, as one change and one undo step.
fn one_step<T>(h: &Host, item: Item, f: impl FnOnce(&Host) -> std::result::Result<T, HostError>) -> std::result::Result<T, HostError> {
    edit_item_with(h, item, |h| {
        h.session.borrow_mut().begin_undo_group();
        let r = f(h);
        h.session.borrow_mut().end_undo_group(false);
        r
    })
}

/// Reads the document of `doc` with `f`.
fn with_doc<T>(h: &Host, doc: Doc, f: impl FnOnce(&Session, &DocState) -> T) -> T {
    let s = h.session.borrow();
    f(&s, &s.documents()[doc.index])
}

// ---- Application ----

fn app_documents(_: &Host, _: &[Data]) -> Answer {
    Ok(host_ref("Documents", &[]))
}

fn app_active(h: &Host, _: &[Data]) -> Answer {
    let s = h.session.borrow();
    let st = s.active().ok_or_else(|| HostError::Error(NO_ACTIVE_DOCUMENT.into()))?;
    Ok(doc_ref(h, st.uid))
}

fn app_set_active(h: &Host, a: &[Data]) -> Answer {
    let doc = doc_of(h, arg(a, 1), "Document")?;
    if h.session.borrow().active_index() != Some(doc.index) {
        command(h, "document.activate", &json!({"index": doc.index}))?;
    }
    Ok(Data::Undefined)
}

/// `app.undo()` and `app.redo()`: `edit.undo` or `edit.redo` in the active document, which reach
/// only the steps the run made. With no step to undo or redo they change nothing.
fn app_history(h: &Host, id: &str, redo: bool) -> Answer {
    let has_step = {
        let s = h.session.borrow();
        let st = s.active().ok_or_else(|| HostError::Error(NO_ACTIVE_DOCUMENT.into()))?;
        if redo { !st.history.redo.is_empty() } else { !st.history.undo.is_empty() }
    };
    if has_step {
        settle_clip_marks(h)?;
        let r = command(h, id, &json!({}));
        settle_clip_marks(h)?;
        r?;
    }
    Ok(Data::Undefined)
}

fn app_undo(h: &Host, _: &[Data]) -> Answer {
    app_history(h, "edit.undo", false)
}

fn app_redo(h: &Host, _: &[Data]) -> Answer {
    app_history(h, "edit.redo", true)
}

fn app_selection(h: &Host, _: &[Data]) -> Answer {
    let uid = h.session.borrow().active().map(|st| st.uid);
    match uid {
        Some(uid) => selection_of(h, uid),
        None => Ok(Data::Null),
    }
}

/// `app.selection = objects`: the active document's selection, as `selection` of that document is
/// assigned.
fn app_set_selection(h: &Host, a: &[Data]) -> Answer {
    let doc = {
        let s = h.session.borrow();
        let active = s.active_index().and_then(|index| s.documents().get(index).map(|st| Doc { index, uid: st.uid }));
        active.ok_or_else(|| HostError::Error(NO_ACTIVE_DOCUMENT.into()))?
    };
    assign_selection(h, doc, arg(a, 1))
}

fn app_coords(h: &Host, _: &[Data]) -> Answer {
    Ok(text(if h.dom.coords.get() == Coords::Document { DOCUMENT_COORDS } else { ARTBOARD_COORDS }))
}

fn app_set_coords(h: &Host, a: &[Data]) -> Answer {
    h.dom.coords.set(coords_of(arg(a, 1))?);
    Ok(Data::Undefined)
}

/// `app.showColorPicker(color)`: the Color Picker on `color`, which must be an `RGBColor`,
/// `CMYKColor`, `GrayColor` or `LabColor` ([`super::dialogs::show_color_picker`]).
fn app_show_color_picker(h: &Host, a: &[Data]) -> Answer {
    let color = colors::solid(arg(a, 1), "showColorPicker's color")?;
    super::dialogs::show_color_picker(h, color)
}

/// A path as `getIsFileOpen` compares it. A Windows path (any path on Windows, or one that starts
/// with a drive letter) takes `\` and `/` alike and letters in one case. On other systems `\` is a
/// character of a file name, so `/work/a\b.ai` and `/work/a/b.ai` are different files.
fn path_key(p: &str) -> String {
    path_key_on(p, cfg!(windows))
}

/// [`path_key`] treating every path as a Windows path when `windows`, else only one that starts
/// with a drive letter.
pub(crate) fn path_key_on(p: &str, windows: bool) -> String {
    let b = p.as_bytes();
    let windows = windows || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':');
    if windows { p.replace('\\', "/").trim_end_matches('/').to_lowercase() } else { p.trim_end_matches('/').to_string() }
}

/// `app.redraw()`: returns without changing anything. The app draws a frame between the run's
/// slices on its own, and it draws the documents as they were before the run until the run ends,
/// so there is nothing for the call to draw. It adds no undo step.
fn app_redraw(_: &Host, _: &[Data]) -> Answer {
    Ok(Data::Undefined)
}

/// `app.getIsFileOpen(path)`: whether a document open in the run has the file `path`. The path is
/// compared as text with the documents' files and is not resolved; a document whose file the
/// automation read roots do not allow does not count, and that check can look the file up on disk.
fn app_is_open(h: &Host, a: &[Data]) -> Answer {
    let Data::String(path) = arg(a, 1) else { return Err(HostError::Type("getIsFileOpen needs a path, as a string".into())) };
    if path.len() > MAX_TEXT_BYTES {
        return Err(HostError::Range("the path is too long".into()));
    }
    let unc = path.starts_with("\\\\") || path.starts_with("//");
    if path.is_empty() || path.contains('\0') || unc || path.split(['/', '\\']).any(|c| c == "..") {
        return Err(HostError::Error("getIsFileOpen cannot check that path".into()));
    }
    let key = path_key(path);
    let s = h.session.borrow();
    let open = s.documents().iter().filter_map(|d| d.path.as_deref()).any(|p| path_key(p) == key && crate::file_access::check_read(p).is_ok());
    Ok(Data::Bool(open))
}

/// The start of the tool names that scripts pass to `app.selectTool`, as the list at
/// <https://community.adobe.com/questions-652/what-s-new-in-illustrator-scripting-cc2020-769942> gives them.
const TOOL_NAME_PREFIX: &str = "Adobe "; // brand-ok: the start of the tool names scripts pass

/// The names on that list, without [`TOOL_NAME_PREFIX`], whose words differ from the label of the
/// VectorCraft tool they choose, with that tool's id. Names whose words are a VectorCraft tool's
/// label (`Pen Tool`) choose that tool without a row here. The pairs are VectorCraft's own.
const TOOL_NAMES: &[(&str, &str)] = &[
    ("Select Tool", "selection"),
    ("Direct Select Tool", "directSelection"),
    ("Direct Object Select Tool", "groupSelection"),
    ("Direct Lasso Tool", "lasso"),
    ("Path Type Tool", "typeOnPath"),
    ("Vertical Path Type Tool", "verticalTypeOnPath"),
    ("Line Tool", "lineSegment"),
    ("Shape Construction Regular Polygon Tool", "polygon"),
    ("Shape Construction Star Tool", "star"),
    ("Shape Construction Spiral Tool", "spiral"),
    ("Brush Tool", "paintbrush"),
    ("Freehand Tool", "pencil"),
    ("Freehand Smooth Tool", "smooth"),
    ("Freehand Erase Tool", "pathEraser"),
    ("Corner Join Tool", "join"),
    ("Knife Tool", "knife"),
    ("New Twirl Tool", "twirl"),
    ("Cyrstallize Tool", "crystallize"),
    ("Planar Paintbucket Tool", "livePaintBucket"),
    ("Planar Face Select Tool", "livePaintSelection"),
    ("Mesh Editing Tool", "mesh"),
    ("Gradient Vector Tool", "gradient"),
    ("Crop Tool", "artboard"),
    ("Slice Select Tool", "sliceSelection"),
    ("Scroll Tool", "hand"),
    ("Page Tool", "printTiling"),
];

/// The id of the tool `name` names: a tool's id (`pen`), its label (`Pen Tool`), a name of the list
/// [`TOOL_NAME_PREFIX`] cites, or a plug-in's name with or without "(Plug-in)" after it. A plug-in's
/// name never hides an id or a name of a built-in tool.
fn tool_named(name: &str) -> Option<&'static str> {
    use vectorcraft_tools::catalog::{all_tools, plugin_tools};
    use vectorcraft_tools::plugin_tool::named_with_suffix;
    let built_in = |label: &str| all_tools().find(|t| t.label == label);
    let plug_in = |label: &str| named_with_suffix(label).or_else(|| plugin_tools().into_iter().find(|t| t.label == label));
    let rest = name.strip_prefix(TOOL_NAME_PREFIX);
    let cited = rest.and_then(|rest| TOOL_NAMES.iter().find(|(n, _)| *n == rest)).map(|(_, id)| *id);
    vectorcraft_tools::tool_info(name)
        .or_else(|| built_in(name))
        .or_else(|| vectorcraft_tools::tool_info(cited?))
        .or_else(|| built_in(rest?))
        .or_else(|| plug_in(name))
        .or_else(|| plug_in(rest?))
        .map(|t| t.id)
}

/// `app.selectTool(name)`: chooses the tool `name` names ([`tool_named`]) and gives `true`. The
/// tool becomes the current tool when the run ends without an error, as a choice on the toolbar
/// does; the tool chosen last in a run is the one that counts. A name no tool has throws. A tool
/// that cannot hold a text selection leaves no text selected.
fn app_select_tool(h: &Host, a: &[Data]) -> Answer {
    let Data::String(name) = arg(a, 1) else { return Err(HostError::Type("selectTool needs a tool name, as a string".into())) };
    if name.len() > MAX_TEXT_BYTES {
        return Err(HostError::Range("the tool name is too long".into()));
    }
    let id = tool_named(name).ok_or_else(|| HostError::Error(format!("No tool is named \"{name}\"")))?;
    h.dom.tool.set(Some(id));
    if !crate::tooling::holds_text_selection(id) {
        text::selection::end(h);
    }
    Ok(Data::Bool(true))
}

/// The menu command strings `app.executeMenuCommand` takes, each with the command it runs. The
/// strings are the ones
/// <https://community.adobe.com/questions-652/a-list-of-illustrator-menu-commands-we-can-call-from-javascript-769510>
/// lists, and `Fit Artboard to artwork bounds` is the one
/// <https://gist.github.com/shalakolee/df3246659d4289eb99149b9ed00a00ee> gives for Object ›
/// Artboards › Fit to Artwork Bounds.
const MENU_COMMANDS: &[(&str, &str)] = &[
    ("selectall", "select.all"),
    ("deselectall", "select.none"),
    ("group", "object.group"),
    ("ungroup", "object.ungroup"),
    ("makeMask", "object.clippingMask.make"),
    ("releaseMask", "object.clippingMask.release"),
    ("compoundPath", "object.compoundPath.make"),
    ("noCompoundPath", "object.compoundPath.release"),
    ("Fit Artboard to artwork bounds", "artboard.fitToArt"),
];

/// The command of the menu item that the menu command string `name` names ([`MENU_COMMANDS`]).
pub fn menu_command(name: &str) -> Option<&'static str> {
    MENU_COMMANDS.iter().find(|(n, _)| *n == name).map(|&(_, id)| id)
}

/// `app.executeMenuCommand(name)`: runs the command of the menu item `name` names
/// ([`MENU_COMMANDS`]) on the active document, as
/// <https://www.indesignjs.de/indesignapi/illustrator/illustrator.d.ts> describes the method. A
/// name it does not list throws an error that names it. A menu item that is not available, with
/// no document open or nothing selected that it acts on, does nothing, as a dimmed menu item does
/// (VectorCraft's own rule). A menu item the menus show as available runs its command, and an error
/// that command returns throws. `Fit Artboard to artwork bounds` fits the active artboard, and does
/// nothing when that artboard is locked or has no art, as the canvas's right-click menu dims
/// the item then ([`DocState::any_art_to_fit`]).
fn app_menu_command(h: &Host, a: &[Data]) -> Answer {
    let Data::String(name) = arg(a, 1) else { return Err(HostError::Type("executeMenuCommand needs a menu command, as a string".into())) };
    if name.len() > MAX_TEXT_BYTES {
        return Err(HostError::Range("the menu command is too long".into()));
    }
    let Some(id) = menu_command(name) else {
        return Err(HostError::Error(format!("executeMenuCommand: unknown menu command \"{name}\"")));
    };
    let params = {
        let s = h.session.borrow();
        let Some(spec) = crate::find_command(id) else { return Err(HostError::Abort(format!("executeMenuCommand: no command {id}"))) };
        if (spec.enabled)(&s).is_err() {
            return Ok(Data::Undefined);
        }
        match (id, s.active()) {
            ("artboard.fitToArt", Some(st)) => {
                let index = active_artboard(st);
                if !st.any_art_to_fit(&[index]) {
                    return Ok(Data::Undefined);
                }
                json!({"index": index})
            }
            _ => json!({}),
        }
    };
    settle_clip_marks(h)?;
    let r = command(h, id, &params);
    settle_clip_marks(h)?;
    r?;
    Ok(Data::Undefined)
}

// ---- Documents ----

fn docs_length(h: &Host, _: &[Data]) -> Answer {
    Ok(num(float(h.session.borrow().documents().len() as u64)))
}

fn app_ref(_: &Host, _: &[Data]) -> Answer {
    Ok(host_ref("Application", &[]))
}

/// The open documents in the order `documents` lists them ([`Session::front_order`]).
fn front_docs(s: &Session) -> impl Iterator<Item = &DocState> {
    s.front_order().into_iter().map(|i| &s.documents()[i])
}

/// `documents[i]`, and `documents["name"]` as `getByName` reads it. A key that is the text of a
/// number but not an array index, such as `-1` or `1.5`, reaches the indexer as a number and is
/// looked up as that name, giving `undefined` when no document has it.
fn docs_at(h: &Host, a: &[Data]) -> Answer {
    let s = h.session.borrow();
    let at = match arg(a, 1) {
        Data::Number(n) => match position(*n) {
            Some(i) => front_docs(&s).nth(i),
            None => {
                let name = vectorcraft_js::number_to_string(*n);
                front_docs(&s).find(|d| d.title() == name)
            }
        },
        Data::String(name) => match front_docs(&s).find(|d| d.title() == *name) {
            None if !probing(a) => return Err(HostError::Error(NOT_FOUND.into())),
            found => found,
        },
        _ => None,
    };
    Ok(at.map_or(Data::Undefined, |st| doc_ref(h, st.uid)))
}

fn docs_by_name(h: &Host, a: &[Data]) -> Answer {
    let Data::String(name) = arg(a, 1) else { return Err(HostError::Type("give a name, as a string".into())) };
    let s = h.session.borrow();
    let st = front_docs(&s).find(|d| d.title() == *name).ok_or_else(|| HostError::Error(NOT_FOUND.into()))?;
    Ok(doc_ref(h, st.uid))
}

fn docs_index(h: &Host, a: &[Data]) -> Answer {
    match arg(a, 1) {
        Data::String(_) => docs_by_name(h, a),
        Data::Number(n) => {
            let s = h.session.borrow();
            let st = position(*n).and_then(|i| front_docs(&s).nth(i)).ok_or_else(|| HostError::Error(NOT_FOUND.into()))?;
            Ok(doc_ref(h, st.uid))
        }
        _ => Err(HostError::Type("give a name or an index".into())),
    }
}

/// `file.new`'s `artboardLayout.layout` and whether it runs right to left, for a
/// `DocumentArtboardLayout` value.
fn layout_of(d: &Data) -> std::result::Result<(&'static str, bool), HostError> {
    let Data::String(s) = d else { return Err(HostError::Type("artboardLayout must be a DocumentArtboardLayout value".into())) };
    Ok(match s.strip_prefix("DocumentArtboardLayout.").unwrap_or("") {
        "GridByRow" => ("gridByRow", false),
        "GridByCol" => ("gridByColumn", false),
        "Row" => ("row", false),
        "Column" => ("column", false),
        "RLGridByRow" => ("gridByRow", true),
        "RLGridByCol" => ("gridByColumn", true),
        "RLRow" => ("row", true),
        _ => return Err(HostError::Type("artboardLayout must be a DocumentArtboardLayout value".into())),
    })
}

/// The settings of a new document a script gives, each `None` when it was left out.
#[derive(Default)]
struct NewDoc<'a> {
    color_space: Option<&'a Data>,
    width: Option<&'a Data>,
    height: Option<&'a Data>,
    artboards: Option<&'a Data>,
    layout: Option<&'a Data>,
    spacing: Option<&'a Data>,
    rows_or_cols: Option<&'a Data>,
    units: Option<&'a Data>,
    title: Option<&'a Data>,
    preview: Option<&'a Data>,
    resolution: Option<&'a Data>,
}

impl NewDoc<'_> {
    /// `file.new`'s params for these settings, checked before anything is made.
    fn params(&self) -> std::result::Result<serde_json::Map<String, Value>, HostError> {
        let mut p = serde_json::Map::new();
        if let Some(d) = self.color_space {
            let mode = match d {
                Data::String(s) if s == "DocumentColorSpace.RGB" => "rgb",
                Data::String(s) if s == "DocumentColorSpace.CMYK" => "cmyk",
                _ => return Err(HostError::Type("colorSpace must be a DocumentColorSpace value".into())),
            };
            p.insert("colorMode".into(), json!(mode));
        }
        for (d, key) in [(self.width, "width"), (self.height, "height")] {
            if let Some(d) = d {
                let v = number(d, key)?;
                if v <= 0.0 || v > MAX_SIZE {
                    return Err(HostError::Range(format!("{key} must be more than 0 and at most 3999856 points")));
                }
                p.insert(key.into(), json!(v));
            }
        }
        let count = match self.artboards {
            Some(d) => {
                let n = number(d, "numArtBoards")?;
                if n.fract() != 0.0 || !(1.0..=MAX_ARTBOARDS).contains(&n) {
                    return Err(HostError::Range("numArtBoards must be a whole number from 1 to 100".into()));
                }
                p.insert("artboards".into(), json!(n));
                n
            }
            None => 1.0,
        };
        let mut layout = serde_json::Map::new();
        if let Some(d) = self.layout {
            let (name, rtl) = layout_of(d)?;
            layout.insert("layout".into(), json!(name));
            layout.insert("rightToLeft".into(), json!(rtl));
        }
        if let Some(d) = self.spacing {
            let v = number(d, "artboardSpacing")?;
            if !(0.0..=crate::cmd::newdoc::MAX_SPACING).contains(&v) {
                return Err(HostError::Range("artboardSpacing must be from 0 to 100000 points".into()));
            }
            layout.insert("spacing".into(), json!(v));
        }
        if let Some(d) = self.rows_or_cols {
            let n = number(d, "artboardRowsOrCols")?;
            if n.fract() != 0.0 || n < 1.0 || n > count {
                return Err(HostError::Range("artboardRowsOrCols must be a whole number from 1 to numArtBoards".into()));
            }
            // A grid filled by column takes the number of rows.
            let by_column = layout.get("layout").is_some_and(|l| l == "gridByColumn");
            layout.insert((if by_column { "rows" } else { "columns" }).into(), json!(n));
        }
        if !layout.is_empty() {
            p.insert("artboardLayout".into(), Value::Object(layout));
        }
        if let Some(d) = self.units {
            let units = match d {
                Data::String(s) => match s.strip_prefix("RulerUnits.").unwrap_or("") {
                    u @ ("Points" | "Picas" | "Inches" | "Millimeters" | "Centimeters" | "Pixels") => u,
                    "Qs" | "Unknown" => return Err(HostError::Range(format!("a new document cannot have the units {s}"))),
                    _ => return Err(HostError::Type("units must be a RulerUnits value".into())),
                },
                _ => return Err(HostError::Type("units must be a RulerUnits value".into())),
            };
            p.insert("units".into(), json!(units));
        }
        if let Some(d) = self.title {
            let Data::String(t) = d else { return Err(HostError::Type("title must be a string".into())) };
            if t.len() > MAX_TEXT_BYTES {
                return Err(HostError::Range("the title is too long".into()));
            }
            p.insert("name".into(), json!(t));
        }
        if let Some(d) = self.preview {
            let mode = match d {
                Data::String(s) if s == "DocumentPreviewMode.DefaultPreview" => "default",
                // Pixel Preview is a setting of the app's view, which a script cannot turn on.
                Data::String(s) if s == "DocumentPreviewMode.PixelPreview" => {
                    return Err(HostError::Error("DocumentPreviewMode.PixelPreview is not available yet".into()));
                }
                Data::String(s) if s == "DocumentPreviewMode.OverprintPreview" => "overprint",
                _ => return Err(HostError::Type("previewMode must be a DocumentPreviewMode value".into())),
            };
            p.insert("previewMode".into(), json!(mode));
        }
        if let Some(d) = self.resolution {
            let ppi = match d {
                Data::String(s) if s == "DocumentRasterResolution.ScreenResolution" => 72,
                Data::String(s) if s == "DocumentRasterResolution.MediumResolution" => 150,
                Data::String(s) if s == "DocumentRasterResolution.HighResolution" => 300,
                _ => return Err(HostError::Type("rasterResolution must be a DocumentRasterResolution value".into())),
            };
            p.insert("rasterEffectsPpi".into(), json!(ppi));
        }
        Ok(p)
    }
}

/// Runs `file.new` with `p`. → the new document, which is the active one.
fn new_document(h: &Host, p: serde_json::Map<String, Value>) -> Answer {
    command(h, "file.new", &Value::Object(p))?;
    let s = h.session.borrow();
    let st = s.active().ok_or_else(|| HostError::Error(NO_ACTIVE_DOCUMENT.into()))?;
    Ok(doc_ref(h, st.uid))
}

/// `documents.add(colorSpace?, width?, height?, numArtBoards?, artboardLayout?, artboardSpacing?,
/// artboardRowsOrCols?)`: a new document from `file.new`, which becomes the active one.
fn docs_add(h: &Host, a: &[Data]) -> Answer {
    let settings = NewDoc {
        color_space: given(arg(a, 1)),
        width: given(arg(a, 2)),
        height: given(arg(a, 3)),
        artboards: given(arg(a, 4)),
        layout: given(arg(a, 5)),
        spacing: given(arg(a, 6)),
        rows_or_cols: given(arg(a, 7)),
        ..NewDoc::default()
    };
    new_document(h, settings.params()?)
}

/// The error of `addDocument` with `showOptionsDialog` true: a script cannot open the New
/// Document dialog.
pub const DIALOG_UNAVAILABLE: &str = "Dialog unavailable";

/// The New Document profile a startup preset names (`None`: no profile), and the color mode the
/// basic presets give.
fn startup_preset(name: &str) -> Option<(Option<&'static str>, Option<&'static str>)> {
    let name = name.strip_prefix("DocumentPresetType.").unwrap_or(name);
    let squashed: String = name.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    Some(match squashed.as_str() {
        "basiccmyk" => (None, Some("cmyk")),
        "basicrgb" => (None, Some("rgb")),
        "video" | "film&video" => (Some("Film & Video"), None),
        _ => {
            let same = |p: &&str| p.chars().filter(|c| !c.is_whitespace()).collect::<String>().eq_ignore_ascii_case(&squashed);
            (Some(crate::cmd::newdoc::profile_names().find(same)?), None)
        }
    })
}

/// The `file.newPresets` fields `addDocument` gives `file.new`: those of the profile's first
/// built-in preset with `presetSettings` over them.
const BUILT_IN_SETTINGS: &[&str] = &[
    "width",
    "height",
    "units",
    "artboards",
    "artboardLayout",
    "bleed",
    "backgroundContents",
    "colorMode",
    "rasterEffectsPpi",
    "previewMode",
    "alignNewObjectsToPixelGrid",
];

/// `documents.addDocument(startupPreset, presetSettings?, showOptionsDialog?)`: a new document from
/// the New Document profile `startupPreset` names, with the settings `presetSettings` gives in
/// place of the profile's.
fn docs_add_document(h: &Host, a: &[Data]) -> Answer {
    let Data::String(name) = arg(a, 1) else { return Err(HostError::Type("addDocument needs a startup preset's name".into())) };
    if name.len() > MAX_TEXT_BYTES {
        return Err(HostError::Range("the startup preset's name is too long".into()));
    }
    let (profile, mode) = startup_preset(name).ok_or_else(|| HostError::Error(format!("no startup preset called {name}")))?;
    // Only an object `new DocumentPreset()` made: a plain object such as `{width: 500}` is refused.
    let settings = match given(arg(a, 2)) {
        None | Some(Data::Null) => Vec::new(),
        Some(d) => {
            let i = preset_of(h, d).ok_or_else(|| HostError::Type("presetSettings must be a DocumentPreset".into()))?;
            // The settings are charged as data passed to the call before they are copied.
            let bytes = h.dom.presets.borrow()[i].iter().map(|(k, v)| k.len() as u64 + 2 + data_size(v)).sum::<u64>();
            h.charge_call(bytes)?;
            h.dom.presets.borrow()[i].clone()
        }
    };
    let field = |k: &str| settings.iter().find(|(n, _)| n == k).map(|(_, v)| v).and_then(given);
    for k in ["documentBleedLink", "documentBleedOffsetRect", "transparencyGrid"] {
        if field(k).is_some_and(|d| !matches!(d, Data::Null)) {
            return Err(HostError::Error(format!("DocumentPreset.{k} is not available yet")));
        }
    }
    let new = NewDoc {
        color_space: field("colorMode"),
        width: field("width"),
        height: field("height"),
        artboards: field("numArtboards"),
        layout: field("artboardLayout"),
        spacing: field("artboardSpacing"),
        rows_or_cols: field("artboardRowsOrCols"),
        units: field("units"),
        title: field("title"),
        preview: field("previewMode"),
        resolution: field("rasterResolution"),
    };
    let mut p = new.params()?;
    match given(arg(a, 3)) {
        None => {}
        Some(Data::Bool(false)) => {}
        Some(Data::Bool(true)) => return Err(HostError::Error(DIALOG_UNAVAILABLE.into())),
        Some(_) => return Err(HostError::Type("showOptionsDialog must be true or false".into())),
    }
    if let Some(m) = mode {
        p.entry("colorMode").or_insert_with(|| json!(m));
    }
    // The document starts from the first built-in preset of the profile's category (Print:
    // Letter) with `presetSettings` over it, given in full so that a saved preset of the same name
    // does not stand in for it. Settings the built-in preset refuses are an error.
    let first = profile.and_then(|n| crate::cmd::newdoc::category(&h.session.borrow(), n)?.into_iter().next());
    let mut shadowed_by = None;
    if let Some(first) = first {
        let full = first.clone().with_params(&Value::Object(p.clone()), "file.new").map_err(|e| HostError::Error(e.to_string()))?;
        let shadowed = h.session.borrow().prefs.new_doc_presets.iter().any(|q| q.name.trim().eq_ignore_ascii_case(first.name.trim()));
        if shadowed {
            // `file.new` would find the saved preset of that name first, so the name is left out
            // and the built-in preset's settings, with `presetSettings` over them, go as params.
            shadowed_by = Some(first.clone());
        } else {
            p.insert("preset".into(), json!(first.name));
        }
        if let Value::Object(settings) = full.to_json() {
            for key in BUILT_IN_SETTINGS {
                if let Some(v) = settings.get(*key) {
                    p.insert((*key).into(), v.clone());
                }
            }
        }
    }
    p.insert("profile".into(), profile.map_or(Value::Null, |n| json!(n)));
    // A profile whose file could not be read throws, and the document `file.new` made with the
    // defaults is put back, with the Recent sizes as they were.
    atomically(h, |h| {
        let (_, value) = command_value(h, "file.new", &Value::Object(p))?;
        if let Some(e) = value.get("profileError") {
            let profile = e["profile"].as_str().unwrap_or_default();
            let reason = e["reason"].as_str().unwrap_or_default();
            return Err(HostError::Error(format!("the New Document profile {profile} could not be read: {reason}")));
        }
        // The built-in preset's settings went as params: Recent keeps its name, as `file.new`
        // keeps a preset's name, unless its size changed (turning it doesn't count).
        if let Some(first) = &shadowed_by {
            let sorted = |d: &crate::cmd::newdoc::DocSettings| (d.width.min(d.height), d.width.max(d.height), d.units);
            let mut s = h.session.borrow_mut();
            if let Some(r) = s.prefs.recent_new_docs.first_mut().filter(|r| sorted(r) == sorted(first)) {
                r.name.clone_from(&first.name);
            }
        }
        // Each warning from reading the profile's file goes to the console.
        for w in value.get("warnings").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
            super::each_line(&format!("addDocument: {w}"), |line, cut| h.line(super::console::Entry::Log(line), cut));
        }
        let s = h.session.borrow();
        let st = s.active().ok_or_else(|| HostError::Error(NO_ACTIVE_DOCUMENT.into()))?;
        Ok(doc_ref(h, st.uid))
    })
}

/// `documents.addDocumentNoUI(startupPreset)`: a new document from the New Document profile
/// `startupPreset` names, as `addDocument(startupPreset)` makes it, without the New Document
/// dialog. Arguments after `startupPreset` are ignored.
fn docs_add_document_no_ui(h: &Host, a: &[Data]) -> Answer {
    docs_add_document(h, &a[..a.len().min(2)])
}

/// `new DocumentPreset()`: a record of new-document settings with the defaults the help page
/// <https://ai-scripting.docsforadobe.dev/jsobjref/DocumentPreset/> gives; the other settings are
/// left out. The settings stay with the run, which hands the script an object of the
/// `DocumentPreset` class.
fn new_preset(h: &Host) -> Answer {
    let item = |k: &str, v: Data| (k.to_string(), v);
    add_preset(
        h,
        vec![
            item("artboardLayout", text("DocumentArtboardLayout.GridByRow")),
            item("artboardRowsOrCols", num(1.0)),
            item("artboardSpacing", num(20.0)),
            item("height", num(792.0)),
            item("numArtboards", num(1.0)),
            item("width", num(612.0)),
        ],
    )
}

/// A new `DocumentPreset` of the run with the settings `fields`, which `new DocumentPreset()` and
/// `app.getPresetSettings` both make.
fn add_preset(h: &Host, fields: Vec<(String, Data)>) -> Answer {
    let mut presets = h.dom.presets.borrow_mut();
    if presets.len() >= MAX_PRESETS {
        return Err(HostError::Range(format!("a script can make at most {MAX_PRESETS} DocumentPresets")));
    }
    hold_preset_bytes(h, 0, fields.iter().map(|(_, v)| held_bytes(v)).sum())?;
    presets.push(fields);
    Ok(host_ref("DocumentPreset", &[float(h.run), float(presets.len() as u64 - 1)]))
}

/// Counts that the run's presets now hold `added` bytes of values in place of `replaced`, and
/// refuses when they would hold more than the run's heap.
fn hold_preset_bytes(h: &Host, replaced: u64, added: u64) -> std::result::Result<(), HostError> {
    let total = h.dom.preset_bytes.get().saturating_sub(replaced).saturating_add(added);
    if total > h.dom.preset_limit {
        return Err(HostError::Range(format!("the DocumentPreset settings would hold more than {} bytes", h.dom.preset_limit)));
    }
    h.dom.preset_bytes.set(total);
    Ok(())
}

/// The bytes the host's copy of `d` takes: a `Data` for the value and each element or property
/// in it, plus the text of its strings and property names.
fn held_bytes(d: &Data) -> u64 {
    let owned = match d {
        Data::String(s) => s.len() as u64,
        Data::Units(units) => 2 * units.len() as u64,
        Data::Array(a) => a.iter().map(held_bytes).sum(),
        Data::Object(o) => o.iter().map(|(k, v)| (size_of::<String>() + k.len()) as u64 + held_bytes(v)).sum(),
        Data::Undefined | Data::Null | Data::Bool(_) | Data::Number(_) => 0,
    };
    size_of::<Data>() as u64 + owned
}

/// The most `DocumentPreset` objects one run can make.
const MAX_PRESETS: usize = 10_000;

/// The settings a `DocumentPreset` has, each a property a script reads and assigns.
const PRESET_FIELDS: &[&str] = &[
    "artboardLayout",
    "artboardRowsOrCols",
    "artboardSpacing",
    "colorMode",
    "documentBleedLink",
    "documentBleedOffsetRect",
    "height",
    "numArtboards",
    "previewMode",
    "rasterResolution",
    "title",
    "transparencyGrid",
    "units",
    "width",
];

/// The index in the run's presets of the `DocumentPreset` `d` is, when it is one this run made.
fn preset_of(h: &Host, d: &Data) -> Option<usize> {
    let handle = handle_of(d, "DocumentPreset")?;
    let [run, i] = handle.as_slice() else { return None };
    if whole(*run) != Some(h.run) {
        return None;
    }
    let i = usize::try_from(whole(*i)?).ok()?;
    (i < h.dom.presets.borrow().len()).then_some(i)
}

/// `DocumentPreset.typename`: a `TypeError` for a preset from an earlier run, as its settings give.
fn preset_typename(h: &Host, a: &[Data]) -> Answer {
    preset_of(h, arg(a, 0)).ok_or_else(|| HostError::Type("this is not a DocumentPreset".into()))?;
    Ok(text("DocumentPreset"))
}

/// `DocumentPreset.toString()`: `[DocumentPreset]`, or a `TypeError` for a preset from an earlier
/// run.
fn preset_to_string(h: &Host, a: &[Data]) -> Answer {
    preset_of(h, arg(a, 0)).ok_or_else(|| HostError::Type("this is not a DocumentPreset".into()))?;
    Ok(text("[DocumentPreset]"))
}

/// The enumeration whose values the `DocumentPreset` setting `key` takes, when it takes one.
fn preset_enum(key: &str) -> Option<&'static str> {
    Some(match key {
        "artboardLayout" => "DocumentArtboardLayout",
        "colorMode" => "DocumentColorSpace",
        "previewMode" => "DocumentPreviewMode",
        "rasterResolution" => "DocumentRasterResolution",
        "transparencyGrid" => "DocumentTransparencyGrid",
        "units" => "RulerUnits",
        _ => return None,
    })
}

/// Checks that `value` is of the kind the `DocumentPreset` setting `key` holds: a value of its
/// enumeration, a finite number, a title of at most [`MAX_TEXT_BYTES`] bytes, `true` or `false` for
/// `documentBleedLink`, or four finite numbers for `documentBleedOffsetRect`. `undefined` unsets any
/// setting, and the three settings `addDocument` does not apply yet also take `null`.
fn check_preset_value(key: &str, value: &Data) -> std::result::Result<(), HostError> {
    let wrong = |kind: &str| Err(HostError::Type(format!("DocumentPreset.{key} must be {kind}")));
    match value {
        Data::Undefined => return Ok(()),
        Data::Null if matches!(key, "documentBleedLink" | "documentBleedOffsetRect" | "transparencyGrid") => return Ok(()),
        _ => {}
    }
    if let Some(name) = preset_enum(key) {
        let member = ENUMS.iter().find(|(n, _)| *n == name).map_or(&[][..], |(_, m)| *m);
        return match value {
            Data::String(s) if s.strip_prefix(name).and_then(|r| r.strip_prefix('.')).is_some_and(|m| member.contains(&m)) => Ok(()),
            _ => wrong(&format!("a {name} value")),
        };
    }
    match key {
        "title" => match value {
            Data::String(t) if t.len() > MAX_TEXT_BYTES => Err(HostError::Range("the title is too long".into())),
            Data::String(_) => Ok(()),
            _ => wrong("a string"),
        },
        "documentBleedLink" => match value {
            Data::Bool(_) => Ok(()),
            _ => wrong("true or false"),
        },
        "documentBleedOffsetRect" => match value {
            Data::Array(r) if r.len() == 4 && r.iter().all(|n| matches!(n, Data::Number(n) if n.is_finite())) => Ok(()),
            _ => wrong("an array of four finite numbers"),
        },
        _ => number(value, &format!("DocumentPreset.{key}")).map(|_| ()),
    }
}

/// The getter and setter of the `DocumentPreset` setting `key`: an unset one reads `undefined`. The
/// setter checks the kind and size of a value ([`check_preset_value`]) and keeps the old value when
/// it throws; `addDocument` checks the ranges.
fn preset_field(link: &Link, key: &'static str) -> HostMember {
    let not_preset = || HostError::Type("this is not a DocumentPreset".into());
    let l = link.clone();
    let get: HostFunction = Rc::new(move |a: Vec<Data>| {
        let h = current(&l)?;
        // The value handed back is charged as the setter charges it, before it is copied.
        let i = preset_of(&h, arg(&a, 0));
        let bytes = i.map_or(0, |i| h.dom.presets.borrow()[i].iter().find(|(k, _)| k == key).map_or(0, |(_, v)| data_size(v)));
        h.charge_call(16 + bytes)?;
        let i = i.ok_or_else(not_preset)?;
        let presets = h.dom.presets.borrow();
        Ok(presets[i].iter().find(|(k, _)| k == key).map_or(Data::Undefined, |(_, v)| v.clone()))
    });
    let l = link.clone();
    let set: HostFunction = Rc::new(move |a: Vec<Data>| {
        let h = current(&l)?;
        let value = arg(&a, 1).clone();
        h.charge_call(16 + data_size(&value))?;
        let i = preset_of(&h, arg(&a, 0)).ok_or_else(not_preset)?;
        check_preset_value(key, &value)?;
        let mut presets = h.dom.presets.borrow_mut();
        let fields = &mut presets[i];
        // The values the presets hold now count against the run's heap: a value assigned again
        // replaces the one before it.
        let at = fields.iter().position(|(k, _)| k == key);
        hold_preset_bytes(&h, at.map_or(0, |n| held_bytes(&fields[n].1)), held_bytes(&value))?;
        match at {
            Some(n) => fields[n].1 = value,
            None => fields.push((key.to_string(), value)),
        }
        Ok(Data::Undefined)
    });
    HostMember::Property { get, set }
}

// ---- Document ----

fn this_doc(h: &Host, a: &[Data]) -> std::result::Result<Doc, HostError> {
    doc_of(h, arg(a, 0), "Document")
}

fn doc_typename(h: &Host, a: &[Data]) -> Answer {
    this_doc(h, a)?;
    Ok(text("Document"))
}

fn doc_parent(h: &Host, a: &[Data]) -> Answer {
    this_doc(h, a)?;
    Ok(host_ref("Application", &[]))
}

fn doc_name(h: &Host, a: &[Data]) -> Answer {
    let doc = this_doc(h, a)?;
    Ok(text(with_doc(h, doc, |_, st| st.title())))
}

fn doc_size(h: &Host, a: &[Data], width: bool) -> Answer {
    let doc = this_doc(h, a)?;
    with_doc(h, doc, |_, st| {
        let r = st.doc.artboards.first().map(|b| b.rect).ok_or_else(|| HostError::Error("the document has no artboards".into()))?;
        Ok(num(if width { r.width() } else { r.height() }))
    })
}

fn doc_width(h: &Host, a: &[Data]) -> Answer {
    doc_size(h, a, true)
}

fn doc_height(h: &Host, a: &[Data]) -> Answer {
    doc_size(h, a, false)
}

fn doc_units(h: &Host, a: &[Data]) -> Answer {
    use crate::doc::Unit;
    let doc = this_doc(h, a)?;
    let unit = with_doc(h, doc, |_, st| st.doc.units);
    Ok(text(match unit {
        Unit::Points => "RulerUnits.Points",
        Unit::Picas => "RulerUnits.Picas",
        Unit::Inches => "RulerUnits.Inches",
        Unit::Millimeters => "RulerUnits.Millimeters",
        Unit::Centimeters => "RulerUnits.Centimeters",
        Unit::Pixels => "RulerUnits.Pixels",
        Unit::Q => "RulerUnits.Qs",
        _ => "RulerUnits.Unknown",
    }))
}

fn doc_color_space(h: &Host, a: &[Data]) -> Answer {
    let doc = this_doc(h, a)?;
    let cmyk = with_doc(h, doc, |_, st| st.doc.color_mode == crate::doc::ColorMode::Cmyk);
    Ok(text(if cmyk { "DocumentColorSpace.CMYK" } else { "DocumentColorSpace.RGB" }))
}

fn doc_ruler_origin(h: &Host, a: &[Data]) -> Answer {
    let doc = this_doc(h, a)?;
    with_doc(h, doc, |_, st| {
        let f = frame(st)?;
        Ok(pair(f.to_script(Coords::Document, st.doc.ruler_origin_for(active_artboard(st)))))
    })
}

/// `rulerOrigin = [x, y]`, in document coordinates: `document.setRulerOrigin` for the active
/// artboard. The art stays where it is.
fn doc_set_ruler_origin(h: &Host, a: &[Data]) -> Answer {
    let doc = this_doc(h, a)?;
    let p = point(arg(a, 1), "rulerOrigin")?;
    let (to, now, artboard) = with_doc(h, doc, |_, st| {
        let f = frame(st)?;
        let artboard = active_artboard(st);
        Ok::<_, HostError>((f.to_document(Coords::Document, p), st.doc.ruler_origin_for(artboard), artboard))
    })?;
    if to.distance(now) > 1e-9 {
        on_doc(h, doc.uid, false, |h| command(h, "document.setRulerOrigin", &json!({"x": to.x, "y": to.y, "artboard": artboard})))?;
    }
    Ok(Data::Undefined)
}

/// `convertCoordinate(point, source, destination)`: `point` from one coordinate system of the
/// document to another. Nothing changes.
fn doc_convert(h: &Host, a: &[Data]) -> Answer {
    let doc = this_doc(h, a)?;
    let p = point(arg(a, 1), "point")?;
    let (from, to) = (coords_of(arg(a, 2))?, coords_of(arg(a, 3))?);
    with_doc(h, doc, |_, st| {
        let f = frame(st)?;
        Ok(pair(f.to_script(to, f.to_document(from, p))))
    })
}

fn doc_page_items(h: &Host, a: &[Data]) -> Answer {
    let doc = this_doc(h, a)?;
    Ok(host_ref("PageItems", &[float(h.run), float(doc.uid)]))
}

fn doc_selection(h: &Host, a: &[Data]) -> Answer {
    let doc = this_doc(h, a)?;
    selection_of(h, doc.uid)
}

fn doc_views(h: &Host, a: &[Data]) -> Answer {
    let doc = this_doc(h, a)?;
    Ok(host_ref("Views", &[float(h.run), float(doc.uid)]))
}

// ---- Views and View ----

fn views_doc(h: &Host, a: &[Data]) -> std::result::Result<Doc, HostError> {
    doc_of(h, arg(a, 0), "Views")
}

fn window_of(h: &Host, doc: Doc, id: u64) -> Option<WindowView> {
    h.session.borrow().window_views.iter().find(|((uid, window), _)| *uid == doc.uid && *window == id).map(|(_, v)| *v)
}

fn views_length(h: &Host, a: &[Data]) -> Answer {
    let doc = views_doc(h, a)?;
    Ok(num(h.session.borrow().window_views.iter().filter(|((uid, _), _)| *uid == doc.uid).count() as f64))
}

fn views_typename(h: &Host, a: &[Data]) -> Answer {
    views_doc(h, a)?;
    Ok(text("Views"))
}

fn views_parent(h: &Host, a: &[Data]) -> Answer {
    let doc = views_doc(h, a)?;
    Ok(doc_ref(h, doc.uid))
}

fn views_to_string(h: &Host, a: &[Data]) -> Answer {
    views_doc(h, a)?;
    Ok(text("[Views]"))
}

fn views_at(h: &Host, a: &[Data]) -> Answer {
    let doc = views_doc(h, a)?;
    let index = match arg(a, 1) {
        Data::Number(n) => whole(*n).and_then(|n| usize::try_from(n).ok()),
        _ => None,
    };
    let Some(index) = index else { return Ok(Data::Undefined) };
    let key = h.session.borrow().window_views.iter().filter(|((uid, _), _)| *uid == doc.uid).nth(index).map(|(key, _)| *key);
    Ok(key.map_or(Data::Undefined, |(uid, id)| host_ref("View", &[float(h.run), float(uid), float(id)])))
}

/// `views.index(key)`: the view at index `key`. A view has no name, so a name finds nothing.
fn views_index(h: &Host, a: &[Data]) -> Answer {
    match arg(a, 1) {
        Data::String(_) => {
            views_doc(h, a)?;
            Err(HostError::Error(NOT_FOUND.into()))
        }
        Data::Number(_) => match views_at(h, a)? {
            Data::Undefined => Err(HostError::Error(NOT_FOUND.into())),
            d => Ok(d),
        },
        _ => Err(HostError::Type("give a name or an index".into())),
    }
}

/// The document of a `View` and its window, which must still be shown.
fn this_view(h: &Host, a: &[Data]) -> std::result::Result<(Doc, u64, WindowView), HostError> {
    let Some(handle) = handle_of(arg(a, 0), "View") else { return Err(HostError::Type("this is not a View".into())) };
    let &[run, uid, id] = handle.as_slice() else { return Err(HostError::Type("this is not a View".into())) };
    let doc = find_doc(h, run, uid).ok_or_else(|| HostError::Error(STALE_DOCUMENT.into()))?;
    let id = whole(id).ok_or_else(|| HostError::Error(STALE_VIEW.into()))?;
    let v = window_of(h, doc, id).ok_or_else(|| HostError::Error(STALE_VIEW.into()))?;
    Ok((doc, id, v))
}

/// Reads the view with `f`, given the document's script coordinates.
fn read_view(h: &Host, a: &[Data], f: impl FnOnce(&Frame, Coords, &WindowView) -> Data) -> Answer {
    let (doc, _, v) = this_view(h, a)?;
    with_doc(h, doc, |_, st| Ok(f(&frame(st)?, h.dom.coords.get(), &v)))
}

/// Changes the window of `doc` with `f`. No command runs: the change is not undoable, does not
/// join the run's undo step and stays when the run fails.
fn set_window(h: &Host, doc: Doc, id: u64, f: impl FnOnce(&mut WindowView)) -> Answer {
    let mut s = h.session.borrow_mut();
    let v = s
        .window_views
        .iter_mut()
        .find(|((uid, window), _)| *uid == doc.uid && *window == id)
        .map(|(_, v)| v)
        .ok_or_else(|| HostError::Error(STALE_VIEW.into()))?;
    f(v);
    Ok(Data::Undefined)
}

fn view_typename(h: &Host, a: &[Data]) -> Answer {
    this_view(h, a)?;
    Ok(text("View"))
}

fn view_parent(h: &Host, a: &[Data]) -> Answer {
    let (doc, _, _) = this_view(h, a)?;
    Ok(doc_ref(h, doc.uid))
}

fn view_to_string(h: &Host, a: &[Data]) -> Answer {
    this_view(h, a)?;
    Ok(text("[View]"))
}

/// `bounds`: `[left, top, right, bottom]` of the part of the document the canvas shows.
fn view_bounds(h: &Host, a: &[Data]) -> Answer {
    read_view(h, a, |f, c, v| f.bounds(c, v.visible()))
}

fn view_center(h: &Host, a: &[Data]) -> Answer {
    read_view(h, a, |f, c, v| pair(f.to_script(c, v.center)))
}

fn view_set_center(h: &Host, a: &[Data]) -> Answer {
    let (doc, id, _) = this_view(h, a)?;
    let p = point(arg(a, 1), "centerPoint")?;
    let to = with_doc(h, doc, |_, st| frame(st).map(|f| f.to_document(h.dom.coords.get(), p)))?;
    // The document's canvas now, which a command earlier in the script may have changed.
    let limit = with_doc(h, doc, |_, st| st.doc.coord_limit());
    if to.x.abs() > limit || to.y.abs() > limit {
        return Err(HostError::Range("centerPoint is outside the canvas".into()));
    }
    set_window(h, doc, id, |v| v.center = to)
}

fn view_zoom(h: &Host, a: &[Data]) -> Answer {
    let (_, _, v) = this_view(h, a)?;
    Ok(num(v.zoom))
}

/// Sets the view's zoom factor within the document's own zoom range (wider in Large Canvas mode
/// and on infinite canvases).
fn view_set_zoom(h: &Host, a: &[Data]) -> Answer {
    let (doc, id, v) = this_view(h, a)?;
    let z = number(arg(a, 1), "zoom")?;
    let (canvas, large) = with_doc(h, doc, |_, st| (st.doc.canvas, !st.doc.canvas.is_infinite() && st.doc.is_large_canvas()));
    let (min, max) = WindowView { canvas, ..v }.zoom_range_for(large);
    if !(min..=max).contains(&z) {
        return Err(HostError::Range(format!("zoom must be from {min} to {max}")));
    }
    set_window(h, doc, id, |v| v.zoom = z)
}

/// The `ScreenMode` value of each of the app's screen modes: Presentation Mode reads as
/// `FULLSCREEN`.
fn screen_mode_name(mode: u8) -> &'static str {
    match mode {
        0 => "ScreenMode.MULTIWINDOW",
        1 => "ScreenMode.DESKTOP",
        _ => "ScreenMode.FULLSCREEN",
    }
}

fn view_screen_mode(h: &Host, a: &[Data]) -> Answer {
    let (_, _, v) = this_view(h, a)?;
    Ok(text(screen_mode_name(v.screen_mode)))
}

fn view_set_screen_mode(h: &Host, a: &[Data]) -> Answer {
    let (_, _, v) = this_view(h, a)?;
    let mode = match arg(a, 1) {
        Data::String(s) if s == "ScreenMode.MULTIWINDOW" => 0,
        Data::String(s) if s == "ScreenMode.DESKTOP" => 1,
        Data::String(s) if s == "ScreenMode.FULLSCREEN" => 2,
        _ => return Err(HostError::Type("give a ScreenMode value".into())),
    };
    if screen_mode_name(v.screen_mode) == screen_mode_name(mode) {
        return Ok(Data::Undefined);
    }
    // The screen mode is the app's, so every view shows the new one.
    for (_, v) in &mut h.session.borrow_mut().window_views {
        v.screen_mode = mode;
    }
    Ok(Data::Undefined)
}

/// The selection of the document `uid`: the text range the script selected in it, or else a new
/// list of the selected objects, topmost first as `pageItems` lists them, empty when nothing is
/// selected.
fn selection_of(h: &Host, uid: u64) -> Answer {
    if let Some(range) = text::selection::selected_range(h, uid)? {
        return Ok(range);
    }
    let s = h.session.borrow();
    let st = s.documents().iter().find(|d| d.uid == uid).ok_or_else(|| HostError::Error(STALE_DOCUMENT.into()))?;
    let picked: HashSet<NodeId> = st.selection.objects.iter().copied().filter(|i| st.doc.node(*i).and_then(typename).is_some()).collect();
    if picked.len() > MAX_LISTED {
        return Err(HostError::Range(format!("the selection has more than {MAX_LISTED} objects")));
    }
    // Only the selected objects are ordered, by their place in the tree, so the cost follows the
    // size of the selection and not of the document. `pageItems` walks each list of children
    // topmost first and puts a group before the objects in it: a higher index comes first, and an
    // ancestor's path, a prefix of its descendants' paths, sorts before them.
    let mut placed: Vec<(Vec<std::cmp::Reverse<usize>>, NodeId)> = Vec::with_capacity(picked.len());
    let mut unplaced: Vec<NodeId> = Vec::new();
    let mut seen: HashSet<NodeId> = HashSet::with_capacity(picked.len());
    let mut steps = 0u64;
    for id in st.selection.objects.iter().copied().filter(|i| picked.contains(i) && seen.insert(*i)) {
        match st.doc.index_path(id) {
            Some(path) => {
                steps += path.len() as u64;
                placed.push((path.into_iter().map(std::cmp::Reverse).collect(), id));
            }
            // A selected object outside the tree's walk still comes last, in the order it was
            // selected.
            None => unplaced.push(id),
        }
    }
    placed.sort();
    let ids: Vec<NodeId> = placed.into_iter().map(|(_, id)| id).chain(unplaced).collect();
    h.charge_call(steps + 16 * ids.len() as u64)?;
    Ok(Data::Array(ids.iter().map(|i| item_ref(h, st, *i)).collect()))
}

/// The ids an assignment to a document's selection gives: one page item, a list of them, `null` or
/// `[]`. Every one must be an object of that document that can be selected. `undefined`, such as
/// an index past the end of `pageItems`, is refused and clears nothing.
fn selection_ids(h: &Host, doc: Doc, v: &Data) -> std::result::Result<Vec<NodeId>, HostError> {
    let list: Vec<&Data> = match v {
        Data::Null => Vec::new(),
        Data::Undefined => return Err(HostError::Type("a selection is a page item, a list of them, null or []".into())),
        Data::Array(a) if a.len() > MAX_LISTED => return Err(HostError::Range(format!("a selection takes at most {MAX_LISTED} objects"))),
        Data::Array(a) => a.iter().collect(),
        d => vec![d],
    };
    let mut ids: Vec<NodeId> = Vec::with_capacity(list.len());
    // The ids listed so far; `ids` keeps them in the order they were first listed.
    let mut seen: HashSet<NodeId> = HashSet::with_capacity(list.len());
    // The document is read once for every object: nothing changes it while the list is checked.
    let (d, isolation, guides_locked) = with_doc(h, doc, |s, st| (st.doc.clone(), st.isolation, s.guides_locked()));
    let locks = d.locked_artboards();
    for v in list {
        let item = item_of(h, v)?;
        // A path made into a guide is not selected while Lock Guides is on, as the selection
        // commands leave it out.
        let ok = item.doc.uid == doc.uid
            && crate::cmd::select::is_selectable(&d, isolation, &locks, item.id)
            && !(guides_locked && crate::is_guide_path(&d, item.id));
        if !ok {
            let name = with_doc(h, item.doc, |_, st| st.doc.node(item.id).and_then(typename).unwrap_or("page item"));
            return Err(HostError::Error(format!("Cannot select {name} {}", item.id.0)));
        }
        // Repeated objects are kept once.
        if seen.insert(item.id) {
            ids.push(item.id);
        }
    }
    Ok(ids)
}

fn doc_set_selection(h: &Host, a: &[Data]) -> Answer {
    let doc = this_doc(h, a)?;
    assign_selection(h, doc, arg(a, 1))
}

/// `selection = v` of `doc`: a text range is selected as its `select()` does, and page items
/// ([`selection_ids`]) are selected as objects, with no text selected.
fn assign_selection(h: &Host, doc: Doc, v: &Data) -> Answer {
    if let Some(r) = text::selection::assign(h, doc, v) {
        return r;
    }
    let ids = selection_ids(h, doc, v)?;
    set_selection(h, doc, ids)?;
    text::selection::end_in(h, doc.uid);
    Ok(Data::Undefined)
}

/// Makes `ids` the selection of `doc`, with no command when it already is: the same objects, each
/// selected as a whole (no dynamic symbol instance's object or Objects on Path group's object
/// chosen in it, and no type by its type path alone), and no ruler guide, slice, key or Layers
/// panel target.
fn set_selection(h: &Host, doc: Doc, ids: Vec<NodeId>) -> Answer {
    let same = with_doc(h, doc, |_, st| {
        let sel = &st.selection;
        sel.objects == ids
            && sel.target.is_none()
            && sel.symbol_part.is_none()
            && sel.on_path_member.is_none()
            && sel.anchors.is_empty()
            && sel.segments.is_empty()
            && sel.guides.is_empty()
            && sel.slices.is_empty()
            && sel.key.is_none()
            && sel.key_guide.is_none()
            && sel.key_anchor.is_none()
            && sel.type_paths.is_empty()
    });
    if same {
        return Ok(Data::Undefined);
    }
    on_doc(h, doc.uid, false, |h| {
        if ids.is_empty() {
            command(h, "select.none", &json!({}))
        } else {
            command(h, "select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()}))
        }
    })?;
    Ok(Data::Undefined)
}

// ---- PageItems ----

fn items_doc(h: &Host, a: &[Data]) -> std::result::Result<Doc, HostError> {
    doc_of(h, arg(a, 0), "PageItems")
}

fn items_length(h: &Host, a: &[Data]) -> Answer {
    if layers::is_scoped(a) {
        return layers::scoped_length(h, a);
    }
    let doc = items_doc(h, a)?;
    let n = with_doc(h, doc, |_, st| page_items(h, st).map(|ids| ids.len()))?;
    Ok(num(float(n as u64)))
}

fn items_typename(h: &Host, a: &[Data]) -> Answer {
    if layers::is_scoped(a) {
        return layers::scoped_typename(h, a);
    }
    items_doc(h, a)?;
    Ok(text("PageItems"))
}

fn items_to_string(h: &Host, a: &[Data]) -> Answer {
    if layers::is_scoped(a) {
        layers::scoped_typename(h, a)?;
        return Ok(text("[PageItems]"));
    }
    items_doc(h, a)?;
    Ok(text("[PageItems]"))
}

fn items_parent(h: &Host, a: &[Data]) -> Answer {
    if layers::is_scoped(a) {
        return layers::scoped_parent(h, a);
    }
    let doc = items_doc(h, a)?;
    Ok(doc_ref(h, doc.uid))
}

/// Whether an indexer was called for `name in collection` ([`vectorcraft_js::HostClass::index`]),
/// where a name nothing has gives `undefined` instead of the `Not found` error a read throws.
fn probing(a: &[Data]) -> bool {
    matches!(arg(a, 2), Data::Bool(true))
}

/// The answer of an indexer called with a name, from `found`, the collection's `getByName`: a
/// name nothing has gives `undefined` for `name in collection` ([`probing`]) and throws otherwise,
/// and so does a name too long for any object to have.
fn by_name_or_probe(a: &[Data], found: Answer) -> Answer {
    match found {
        Err(HostError::Error(e)) if e == NOT_FOUND && probing(a) => Ok(Data::Undefined),
        Err(HostError::Range(e)) if e == NAME_TOO_LONG && probing(a) => Ok(Data::Undefined),
        r => r,
    }
}

/// The position an indexer key names when it is an array index, 0 to 2^32 - 2.
fn position(n: f64) -> Option<usize> {
    whole(n).filter(|i| *i < u64::from(u32::MAX)).and_then(|i| usize::try_from(i).ok())
}

/// The arguments of an indexer called with a number that is not an array index, such as `-1` or
/// `1.5`, with that key given as the text of the number, the name it is looked up by: a key such
/// as `"-1"` reaches an indexer as a number.
fn number_named(a: &[Data]) -> Option<Vec<Data>> {
    let Data::Number(n) = arg(a, 1) else { return None };
    if position(*n).is_some() {
        return None;
    }
    let mut named = a.to_vec();
    named[1] = text(vectorcraft_js::number_to_string(*n));
    Some(named)
}

/// The answer of an indexer for a number key looked up as a name ([`number_named`]), from `found`,
/// the collection's `getByName`: `undefined` when nothing has the name.
fn named_or_undefined(found: Answer) -> Answer {
    match found {
        Err(HostError::Error(e)) if e == NOT_FOUND => Ok(Data::Undefined),
        r => r,
    }
}

/// The answer of the indexer of a collection whose members have names, called with `a`: `by_name`,
/// the collection's `getByName`, answers a name ([`by_name_or_probe`]) and the text of a number that
/// is not an array index ([`number_named`]), and `at` answers a position.
fn at_key(a: &[Data], at: impl FnOnce(&[Data]) -> Answer, by_name: impl FnOnce(&[Data]) -> Answer) -> Answer {
    if let Data::String(_) = arg(a, 1) {
        return by_name_or_probe(a, by_name(a));
    }
    match number_named(a) {
        Some(named) => named_or_undefined(by_name(&named)),
        None => at(a),
    }
}

/// `pageItems[i]`, and `pageItems["name"]` as `getByName` reads it. A key that is the text of a
/// number but not an array index, such as `-1` or `1.5`, reaches the indexer as a number and is
/// looked up as that name, giving `undefined` when no object has it.
fn items_at(h: &Host, a: &[Data]) -> Answer {
    if layers::is_scoped(a) {
        return layers::scoped_at(h, a);
    }
    let doc = items_doc(h, a)?;
    match arg(a, 1) {
        Data::String(_) => by_name_or_probe(a, items_by_name(h, a)),
        Data::Number(n) => match position(*n) {
            Some(i) => item_at(h, doc, i),
            None => named_or_undefined(items_named(h, doc, &vectorcraft_js::number_to_string(*n))),
        },
        _ => Ok(Data::Undefined),
    }
}

/// The object at position `i` of `pageItems`, or `undefined` past the end.
fn item_at(h: &Host, doc: Doc, i: usize) -> Answer {
    with_doc(h, doc, |_, st| Ok(page_items(h, st)?.get(i).map_or(Data::Undefined, |id| item_ref(h, st, *id))))
}

fn items_by_name(h: &Host, a: &[Data]) -> Answer {
    if layers::is_scoped(a) {
        return layers::scoped_by_name(h, a);
    }
    let doc = items_doc(h, a)?;
    let Data::String(name) = arg(a, 1) else { return Err(HostError::Type("give a name, as a string".into())) };
    items_named(h, doc, name)
}

/// The first object of `pageItems` named `name`, or `Not found`.
fn items_named(h: &Host, doc: Doc, name: &str) -> Answer {
    with_doc(h, doc, |_, st| {
        let ids = page_items(h, st)?;
        h.charge_call(ids.len() as u64)?;
        let id = ids.iter().find(|i| st.doc.node(**i).and_then(|n| n.name.as_deref()) == Some(name));
        id.map(|id| item_ref(h, st, *id)).ok_or_else(|| HostError::Error(NOT_FOUND.into()))
    })
}

fn items_index(h: &Host, a: &[Data]) -> Answer {
    if layers::is_scoped(a) {
        return layers::scoped_index(h, a);
    }
    match arg(a, 1) {
        Data::String(_) => items_by_name(h, a),
        Data::Number(n) => {
            let doc = items_doc(h, a)?;
            match position(*n).map(|i| item_at(h, doc, i)).transpose()? {
                None | Some(Data::Undefined) => Err(HostError::Error(NOT_FOUND.into())),
                Some(d) => Ok(d),
            }
        }
        _ => Err(HostError::Type("give a name or an index".into())),
    }
}

/// `pageItems.removeAll()`: deletes every object of the document in one command. A hidden or
/// locked object, or one in a hidden or locked layer or group, stops it before anything is deleted,
/// and so does an object on a locked artboard.
fn items_remove_all(h: &Host, a: &[Data]) -> Answer {
    if layers::is_scoped(a) {
        return layers::scoped_remove_all(h, a);
    }
    let doc = items_doc(h, a)?;
    let (ids, refused, on_locked, released, tracing) = with_doc(h, doc, |_, st| {
        let ids = top_items(&st.doc);
        let whole = |id: &NodeId| editable(&st.doc, *id) && st.doc.node(*id).is_some_and(all_editable);
        let refused: Vec<u64> = ids.iter().filter(|i| !whole(i)).map(|i| i.0).take(20).collect();
        let locks = st.doc.locked_artboards();
        let on_locked: Vec<u64> = ids.iter().filter(|i| locks.holds_id(**i)).map(|i| i.0).take(20).collect();
        // A clipping layer emptied of its art releases its mask, so art added later is not made its
        // clipping path.
        let released = masks_cleared_by(&st.doc, &ids);
        let tracing = release_makes_tracing(&st.doc, &released, &ids);
        (ids, refused, on_locked, released, tracing)
    });
    if !refused.is_empty() {
        let list = refused.iter().map(u64::to_string).collect::<Vec<_>>().join(", ");
        return Err(HostError::Error(format!("cannot delete hidden or locked objects: {list}")));
    }
    if !on_locked.is_empty() {
        let list = on_locked.iter().map(u64::to_string).collect::<Vec<_>>().join(", ");
        return Err(HostError::Error(format!("{ON_LOCKED_ARTBOARD}: {list}")));
    }
    if tracing {
        return Err(HostError::Error(NOT_A_TRACING.into()));
    }
    if !ids.is_empty() {
        on_doc(h, doc.uid, true, |h| clear_releasing(h, &released, &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})))?;
    }
    Ok(Data::Undefined)
}

// ---- PageItem ----

fn this_item(h: &Host, a: &[Data]) -> std::result::Result<Item, HostError> {
    item_of(h, arg(a, 0))
}

/// Reads the item `this` names with `f`, given its document and node.
fn read_item(h: &Host, a: &[Data], f: impl FnOnce(&DocState, &crate::doc::Node) -> Answer) -> Answer {
    let item = this_item(h, a)?;
    with_doc(h, item.doc, |_, st| match st.doc.node(item.id) {
        Some(n) => f(st, n),
        None => Err(HostError::Error(STALE_ITEM.into())),
    })
}

fn item_typename(h: &Host, a: &[Data]) -> Answer {
    read_item(h, a, |_, n| Ok(text(typename(n).unwrap_or("PageItem"))))
}

fn item_parent(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    Ok(with_doc(h, item.doc, |_, st| st.doc.parent_of(item.id).map_or(Data::Null, |p| item_ref(h, st, p))))
}

fn item_name(h: &Host, a: &[Data]) -> Answer {
    read_item(h, a, |_, n| Ok(text(n.name.clone().unwrap_or_default())))
}

/// Runs `object.setProps` with `props` for the item, unless `unchanged` says the node has them.
fn set_props(h: &Host, a: &[Data], unchanged: impl FnOnce(&crate::doc::Node) -> bool, props: Value) -> Answer {
    let item = this_item(h, a)?;
    let same = with_doc(h, item.doc, |_, st| st.doc.node(item.id).is_some_and(unchanged));
    if !same {
        let mut p = props;
        if let Some(o) = p.as_object_mut() {
            o.insert("ids".into(), json!([item.id.0]));
        }
        edit_item(h, item, "object.setProps", &p)?;
    }
    Ok(Data::Undefined)
}

/// The text a string property such as `name` or `note` is given: a number or a Boolean becomes the
/// text `String(value)` gives, and any other value that is not a string is refused.
fn text_arg(v: &Data, what: &str) -> std::result::Result<String, HostError> {
    match v {
        Data::String(s) => Ok(s.clone()),
        Data::Number(n) => Ok(vectorcraft_js::number_to_string(*n)),
        Data::Bool(b) => Ok(b.to_string()),
        _ => Err(HostError::Type(format!("{what} must be a string"))),
    }
}

/// `name = value`: a number or a Boolean becomes the text `String(value)` gives.
fn item_set_name(h: &Host, a: &[Data]) -> Answer {
    this_item(h, a)?;
    let name = &text_arg(arg(a, 1), "name")?;
    if name.len() > MAX_TEXT_BYTES {
        return Err(HostError::Range("the name is too long".into()));
    }
    // An Image Trace object is known by its name, so renaming one would end the tracing, and giving
    // an ordinary group that holds an image first the tracing's name would make it one.
    let item = this_item(h, a)?;
    let refused = with_doc(h, item.doc, |_, st| {
        st.doc.node(item.id).and_then(|n| {
            let tracing = crate::cmd::is_trace_group(n);
            let would_trace = !tracing
                && name == crate::cmd::TRACE_NAME
                && matches!(n.kind, crate::doc::NodeKind::Group { clip: false, .. })
                && n.children().is_some_and(|c| c.first().is_some_and(|i| matches!(i.kind, crate::doc::NodeKind::Image(_))));
            if tracing && n.name.as_deref() != Some(&**name) {
                Some(TRACING_NAME)
            } else if would_trace {
                Some(NOT_A_TRACING)
            } else {
                None
            }
        })
    });
    if let Some(msg) = refused {
        return Err(HostError::Error(msg.into()));
    }
    set_props(h, a, |n| n.name.as_deref().unwrap_or("") == name, json!({"name": name}))
}

fn note_of(n: &crate::doc::Node) -> &str {
    n.extras().attrs.as_deref().map_or("", |a| a.note.as_str())
}

fn item_note(h: &Host, a: &[Data]) -> Answer {
    read_item(h, a, |_, n| Ok(text(note_of(n))))
}

/// `note = text`: the Attributes panel's note, set with `attributes.set`, which trims it. A number
/// or a Boolean becomes the text `String(value)` gives.
fn item_set_note(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    let note = &text_arg(arg(a, 1), "note")?;
    if note.len() > MAX_TEXT_BYTES {
        return Err(HostError::Range("the note is too long".into()));
    }
    let same = with_doc(h, item.doc, |_, st| st.doc.node(item.id).is_some_and(|n| note_of(n) == note.trim()));
    if !same {
        edit_item(h, item, "attributes.set", &json!({"ids": [item.id.0], "note": note}))?;
    }
    Ok(Data::Undefined)
}

/// Refuses appearance, place, stacking order and size changes in hidden or locked layers and on
/// locked artboards. Names and notes may still change.
fn refuse_protected_edit(h: &Host, item: Item) -> std::result::Result<(), HostError> {
    let refused = with_doc(h, item.doc, |_, st| {
        let d = &st.doc;
        let closed = |i: &NodeId| d.node(*i).is_some_and(|n| matches!(n.kind, NodeKind::Layer { .. }) && (!n.visible || n.locked));
        let why = if d.ancestry(item.id).is_some_and(|a| a.iter().any(closed)) {
            Some("a layer it is in is hidden or locked")
        } else if on_locked_artboard(h, st, item.id) {
            Some("it is on a locked artboard")
        } else {
            None
        };
        why.map(|why| (d.node(item.id).and_then(typename).unwrap_or("page item"), why))
    });
    match refused {
        Some((name, why)) => Err(HostError::Error(format!("Cannot edit {name} {}: {why}", item.id.0))),
        None => Ok(()),
    }
}

fn item_hidden(h: &Host, a: &[Data]) -> Answer {
    read_item(h, a, |_, n| Ok(Data::Bool(!n.visible)))
}

fn item_set_hidden(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    let hidden = boolean(arg(a, 1), "hidden")?;
    refuse_protected_edit(h, item)?;
    set_props(h, a, |n| n.visible != hidden, json!({"visible": !hidden}))
}

fn item_locked(h: &Host, a: &[Data]) -> Answer {
    read_item(h, a, |_, n| Ok(Data::Bool(n.locked)))
}

fn item_set_locked(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    let locked = boolean(arg(a, 1), "locked")?;
    refuse_protected_edit(h, item)?;
    set_props(h, a, |n| n.locked == locked, json!({"locked": locked}))
}

/// The percentage a page item's or a layer's `opacity` reports for `opacity`, rounded to four
/// decimals.
fn reported_opacity(opacity: f32) -> f64 {
    (f64::from(opacity) * 100.0 * 1e4).round() / 1e4
}

fn item_opacity(h: &Host, a: &[Data]) -> Answer {
    read_item(h, a, |_, n| Ok(num(reported_opacity(n.opacity))))
}

fn item_set_opacity(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    let v = number(arg(a, 1), "opacity")?;
    if !(0.0..=100.0).contains(&v) {
        return Err(HostError::Range("opacity must be from 0 to 100".into()));
    }
    // A value the getter reports for the item's opacity runs no command, unless the item is a graph
    // mark or label whose graph keeps another opacity for its series or kind: then the opacity the
    // item has is sent, and replaces the one the graph keeps.
    // The opacity the item already has may be assigned while its layer is hidden or locked, unless
    // it would still replace the opacity a graph keeps for the item's series or kind.
    let (now, keeps_other) = with_doc(h, item.doc, |_, st| {
        let d = &st.doc;
        // Only the exact number the getter reports counts as the same opacity.
        let now = d.node(item.id).filter(|n| reported_opacity(n.opacity) == v).map(|n| f64::from(n.opacity) * 100.0);
        let keeps_other =
            crate::cmd::graph::series_object_opacity_differs(d, &[item.id]) || crate::cmd::graph::label_object_opacity_differs(d, &[item.id]);
        (now, keeps_other)
    });
    if now.is_none() || keeps_other {
        refuse_protected_edit(h, item)?;
    }
    set_props(h, a, |_| now.is_some() && !keeps_other, json!({"opacity": now.unwrap_or(v)}))
}

/// The members of `BlendModes` with the blend mode each one names.
const BLEND_MODES: [(&str, BlendMode); 16] = [
    ("COLORBLEND", BlendMode::Color),
    ("COLORBURN", BlendMode::ColorBurn),
    ("COLORDODGE", BlendMode::ColorDodge),
    ("DARKEN", BlendMode::Darken),
    ("DIFFERENCE", BlendMode::Difference),
    ("EXCLUSION", BlendMode::Exclusion),
    ("HARDLIGHT", BlendMode::HardLight),
    ("HUE", BlendMode::Hue),
    ("LIGHTEN", BlendMode::Lighten),
    ("LUMINOSITY", BlendMode::Luminosity),
    ("MULTIPLY", BlendMode::Multiply),
    ("NORMAL", BlendMode::Normal),
    ("OVERLAY", BlendMode::Overlay),
    ("SATURATIONBLEND", BlendMode::Saturation),
    ("SCREEN", BlendMode::Screen),
    ("SOFTLIGHT", BlendMode::SoftLight),
];

/// `mode` as the `BlendModes` value a script reads.
fn blend_mode_value(mode: BlendMode) -> Data {
    let name = BLEND_MODES.iter().find(|(_, m)| *m == mode).map_or("NORMAL", |(name, _)| name);
    text(format!("BlendModes.{name}"))
}

/// The blend mode a `BlendModes` value names, given to a `blendingMode` property.
fn blend_mode_of(d: &Data) -> std::result::Result<BlendMode, HostError> {
    let mode = match d {
        Data::String(s) => s.strip_prefix("BlendModes.").and_then(|m| BLEND_MODES.iter().find(|(name, _)| *name == m)).map(|(_, mode)| *mode),
        _ => None,
    };
    mode.ok_or_else(|| HostError::Type("blendingMode needs a BlendModes value".into()))
}

fn item_blending_mode(h: &Host, a: &[Data]) -> Answer {
    read_item(h, a, |_, n| Ok(blend_mode_value(n.blend)))
}

/// `blendingMode = BlendModes.<MODE>`: the object's own blend mode, as `object.setProps` sets it.
/// The mode the object already has may be assigned while its layer is hidden or locked, unless it
/// would still replace the blend mode a graph keeps for the item's series or kind.
fn item_set_blending_mode(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    let mode = blend_mode_of(arg(a, 1))?;
    let (same, keeps_other) = with_doc(h, item.doc, |_, st| {
        let d = &st.doc;
        let same = d.node(item.id).is_some_and(|n| n.blend == mode);
        let keeps_other =
            crate::cmd::graph::series_object_opacity_differs(d, &[item.id]) || crate::cmd::graph::label_object_opacity_differs(d, &[item.id]);
        (same, keeps_other)
    });
    if !same || keeps_other {
        refuse_protected_edit(h, item)?;
    }
    set_props(h, a, |_| false, json!({"blend": mode.label()}))
}

fn item_selected(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    Ok(Data::Bool(with_doc(h, item.doc, |_, st| st.selection.objects.contains(&item.id))))
}

/// `selected = true` selects the object whole, as an assignment to the document's `selection` does,
/// next to what is selected already; `false` deselects it with its direct-selected anchors and
/// segments. A value that would change nothing runs no command.
fn item_set_selected(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    let on = boolean(arg(a, 1), "selected")?;
    // A selected object may be selected only in part: a path by its anchors or segments, a group by
    // a path in it that is, type by its type path. `true` selects type itself, and with it any
    // other type selected by its type path: a selection holds type paths only when every selected
    // object is one.
    let same = with_doc(h, item.doc, |_, st| {
        let sel = &st.selection;
        if sel.objects.contains(&item.id) != on || (on && sel.is_part_selected(item.id)) {
            return Ok::<_, HostError>(false);
        }
        let picked = sel.anchors.len().max(sel.segments.len());
        if !on || picked == 0 || !st.doc.node(item.id).is_some_and(|n| n.is_container()) {
            return Ok(true);
        }
        // Looking for picked paths inside the object is charged by the number of picked paths.
        h.charge_call(picked as u64)?;
        Ok(!sel.with_picked_paths(&st.doc).contains(&item.id))
    })?;
    if same {
        if on {
            text::selection::end_in(h, item.doc.uid);
        }
        return Ok(Data::Undefined);
    }
    // Adding or removing the one object keeps how the others are selected (their direct-selected
    // anchors and segments, and the key object).
    let ids = if on { selection_ids(h, item.doc, arg(a, 0))? } else { vec![item.id] };
    let (id, params) = selected_command(&ids, on);
    on_doc(h, item.doc.uid, false, |h| command(h, id, &params))?;
    text::selection::end_in(h, item.doc.uid);
    Ok(Data::Undefined)
}

/// The command and its params that add the objects `ids` to the selection, each selected whole
/// (`on`), or deselect them, which are all selected.
fn selected_command(ids: &[NodeId], on: bool) -> (&'static str, Value) {
    let ids: Vec<u64> = ids.iter().map(|i| i.0).collect();
    if on { ("select.add", json!({"ids": ids, "whole": true})) } else { ("select.toggle", json!({"ids": ids})) }
}

/// Whether the object or layer `n` is an object slice, or a group of one and its crop marks.
fn is_sliced(n: &crate::doc::Node) -> bool {
    n.sliced().is_some()
}

/// The command and its params that make the object or layer `id` an object slice (`on`) or release
/// its slice.
fn slice_command(id: NodeId, on: bool) -> (&'static str, Value) {
    if on { ("object.slice.make", json!({"ids": [id.0]})) } else { ("object.slice.delete", json!({"slices": [id.0]})) }
}

fn item_sliced(h: &Host, a: &[Data]) -> Answer {
    read_item(h, a, |_, n| Ok(Data::Bool(is_sliced(n))))
}

/// `sliced = true` makes the object an object slice, and `false` releases it. A change to an object
/// that is hidden or locked, itself or by a layer or group it is in, or is on a locked artboard is
/// refused. Releasing a slice through its crop marks group checks the sliced object.
fn item_set_sliced(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    let on = boolean(arg(a, 1), "sliced")?;
    let (same, target, class) = with_doc(h, item.doc, |_, st| {
        let n = st.doc.node(item.id);
        let sliced = n.and_then(crate::doc::Node::sliced);
        let target = if on { n } else { sliced.or(n) };
        (
            n.is_some() && sliced.is_some() == on,
            Item { id: target.map_or(item.id, |n| n.id), ..item },
            target.and_then(typename).unwrap_or("page item"),
        )
    });
    if !same {
        text::refuse_protected(h, target, class)?;
        let (id, params) = slice_command(item.id, on);
        edit_item(h, item, id, &params)?;
    }
    Ok(Data::Undefined)
}

/// The item's geometric bounds (`visual`: its visible bounds) in document coordinates and the
/// document's [`Frame`]. An object with nothing in it, such as an empty group or a compound path
/// whose paths moved out, has no bounds: its bounds read as zeros, and moving or resizing it does
/// nothing. Type in a document in the back that is not measured yet is measured first, as the
/// switch to that document would measure it.
fn item_rect(h: &Host, item: Item, visual: bool) -> std::result::Result<(Option<Rect>, Frame), HostError> {
    if h.session.borrow().active_index() != Some(item.doc.index) && rests_on_type(h, item) {
        h.session.borrow_mut().measure_back_type(item.doc.uid);
    }
    with_doc(h, item.doc, |_, st| Ok((st.doc.bounds_of(&[item.id], visual), frame(st)?)))
}

fn bounds(h: &Host, a: &[Data], visual: bool) -> Answer {
    let item = this_item(h, a)?;
    match item_rect(h, item, visual)? {
        (Some(r), f) => Ok(f.bounds(h.dom.coords.get(), r)),
        (None, _) => Ok(Data::Array(vec![num(0.0), num(0.0), num(0.0), num(0.0)])),
    }
}

fn item_geometric(h: &Host, a: &[Data]) -> Answer {
    bounds(h, a, false)
}

fn item_visible(h: &Host, a: &[Data]) -> Answer {
    bounds(h, a, true)
}

/// `controlBounds`: the visible bounds, taking in the anchors and direction handles of the paths
/// in the item.
fn item_control(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    // An object with nothing in it reads zeros, as its other bounds do.
    let (Some(r), f) = item_rect(h, item, true)? else { return Ok(Data::Array(vec![num(0.0), num(0.0), num(0.0), num(0.0)])) };
    // Each object, anchor and sibling checked for a clipping mark is charged, so reading a group's bounds again
    // and again counts against the run.
    let mut steps = 0u64;
    let r = with_doc(h, item.doc, |_, st| st.doc.node(item.id).map_or(r, |n| take_in_handles(n, r, &mut steps, false)));
    h.charge_call(steps)?;
    Ok(f.bounds(h.dom.coords.get(), r))
}

/// `r` with the anchors and direction handles of the shown paths in `n`, adding the objects and
/// anchors it visits to `steps`. Hidden objects, the objects in them and guides are left out, as
/// the visible bounds leave them out, a clip group or clipping layer gives only its clipping
/// path's, and the source art a Shaper Group or a tracing keeps is left out. The paths of a
/// compound path count even when hidden, since the compound path draws them (`drawn`).
fn take_in_handles(n: &crate::doc::Node, mut r: Rect, steps: &mut u64, drawn: bool) -> Rect {
    *steps += 1;
    if !(n.visible || drawn) || matches!(n.kind, NodeKind::Path { guide: true, .. }) {
        return r;
    }
    for a in n.path_data().iter().flat_map(|p| p.subpaths.iter()).flat_map(|s| s.anchors.iter()) {
        *steps += 1;
        r = r.union_pt(a.p).union_pt(a.h_in).union_pt(a.h_out);
    }
    if n.clips()
        && let Some(children) = n.children()
    {
        let mask = children
            .iter()
            .find(|c| {
                *steps += 1;
                c.is_clipping_path()
            })
            .or_else(|| children.first());
        if let Some(mask) = mask {
            return take_in_handles(mask, r, steps, false);
        }
    }
    let compound = matches!(n.kind, NodeKind::Compound { .. });
    for c in n.editing_children() {
        r = take_in_handles(c, r, steps, compound);
    }
    r
}

fn item_position(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    match item_rect(h, item, false)? {
        (Some(r), f) => Ok(pair(f.to_script(h.dom.coords.get(), Point::new(r.x0, r.y0)))),
        (None, _) => Ok(pair([0.0, 0.0])),
    }
}

fn item_left(h: &Host, a: &[Data]) -> Answer {
    match item_position(h, a)? {
        Data::Array(p) => Ok(p.into_iter().next().unwrap_or(Data::Undefined)),
        d => Ok(d),
    }
}

fn item_top(h: &Host, a: &[Data]) -> Answer {
    match item_position(h, a)? {
        Data::Array(p) => Ok(p.into_iter().nth(1).unwrap_or(Data::Undefined)),
        d => Ok(d),
    }
}

fn item_width(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    Ok(num(item_rect(h, item, false)?.0.map_or(0.0, |r| r.width())))
}

fn item_height(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    Ok(num(item_rect(h, item, false)?.0.map_or(0.0, |r| r.height())))
}

/// Whether the item's bounds can rest on laid-out type: it holds type, a symbol instance or a
/// placed document. Such bounds in a document in the back may be laid out in another document's
/// composite fonts, so the setters measure them only after the switch to the document.
fn rests_on_type(h: &Host, item: Item) -> bool {
    with_doc(h, item.doc, |_, st| st.doc.node(item.id).is_none_or(measures_type))
}

/// Whether the bounds of `n` take in type, a symbol instance or a placed document. A clipping group or
/// layer is measured by its clipping path alone. The search ends at the first one found.
fn measures_type(n: &crate::doc::Node) -> bool {
    match n.kind {
        NodeKind::Text(_) | NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_) => true,
        NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. } => n.clipping_path().is_some_and(|c| measures_type(c)),
        _ => n.children().into_iter().flatten().any(|c| measures_type(c)),
    }
}

/// Moves the item so its top-left corner is at `x` and `y` in script coordinates (`None`: that one
/// stays).
fn move_to(h: &Host, a: &[Data], x: Option<f64>, y: Option<f64>) -> Answer {
    let item = this_item(h, a)?;
    refuse_protected_edit(h, item)?;
    selection_ids(h, item.doc, arg(a, 0))?;
    // The distance to move, or `None` when the item is already there or has no bounds.
    let delta = |h: &Host| -> std::result::Result<Option<(f64, f64)>, HostError> {
        let (Some(r), f) = item_rect(h, item, false)? else { return Ok(None) };
        let c = h.dom.coords.get();
        let now = f.to_script(c, Point::new(r.x0, r.y0));
        let to = f.to_document(c, [x.unwrap_or(now[0]), y.unwrap_or(now[1])]);
        let (dx, dy) = (to.x - r.x0, to.y - r.y0);
        Ok((dx.abs() > 1e-9 || dy.abs() > 1e-9).then_some((dx, dy)))
    };
    // An item already in place stays, and its document stays in the back.
    if h.session.borrow().active_index() != Some(item.doc.index) && !rests_on_type(h, item) && delta(h)?.is_none() {
        return Ok(Data::Undefined);
    }
    // Measured again once the document is active.
    edit_item_with(h, item, |h| {
        if let Some((dx, dy)) = delta(h)? {
            command(h, "object.move", &json!({"ids": [item.id.0], "dx": dx, "dy": dy}))?;
        }
        Ok(())
    })?;
    Ok(Data::Undefined)
}

fn item_set_position(h: &Host, a: &[Data]) -> Answer {
    this_item(h, a)?;
    let p = point(arg(a, 1), "position")?;
    move_to(h, a, Some(p[0]), Some(p[1]))
}

fn item_set_left(h: &Host, a: &[Data]) -> Answer {
    this_item(h, a)?;
    let x = coordinate(arg(a, 1), "left")?;
    move_to(h, a, Some(x), None)
}

fn item_set_top(h: &Host, a: &[Data]) -> Answer {
    this_item(h, a)?;
    let y = coordinate(arg(a, 1), "top")?;
    move_to(h, a, None, Some(y))
}

/// Scales the item about its top-left corner along the page's axes to `size` points wide (`width`)
/// or tall, so the page-aligned bounds that `width` and `height` read have that size, rotated
/// objects included.
fn resize(h: &Host, a: &[Data], width: bool) -> Answer {
    let item = this_item(h, a)?;
    let what = if width { "width" } else { "height" };
    let size = number(arg(a, 1), what)?;
    if size <= 0.0 || size > MAX_SIZE {
        return Err(HostError::Range(format!("{what} must be more than 0 and at most 3999856 points")));
    }
    refuse_protected_edit(h, item)?;
    selection_ids(h, item.doc, arg(a, 0))?;
    // The bounds to scale and the percentage, or `None` when the item already has that size or has
    // no bounds.
    let scale = |h: &Host| -> std::result::Result<Option<(Rect, f64)>, HostError> {
        let (Some(r), _) = item_rect(h, item, false)? else { return Ok(None) };
        let now = if width { r.width() } else { r.height() };
        if now <= 0.0 {
            return Err(HostError::Error(format!("the object has no {what} to scale")));
        }
        Ok(((now - size).abs() >= 1e-9).then_some((r, size / now * 100.0)))
    };
    // An item already that size stays, and its document stays in the back.
    if h.session.borrow().active_index() != Some(item.doc.index) && !rests_on_type(h, item) && scale(h)?.is_none() {
        return Ok(Data::Undefined);
    }
    // Measured again once the document is active, so the ratio applies to the bounds the scale
    // works on.
    edit_item_with(h, item, |h| {
        if let Some((r, pct)) = scale(h)? {
            let (sx, sy) = if width { (pct, 100.0) } else { (100.0, pct) };
            command(h, "object.scale", &json!({"ids": [item.id.0], "sx": sx, "sy": sy, "origin": [r.x0, r.y0], "basis": "page"}))?;
        }
        Ok(())
    })?;
    Ok(Data::Undefined)
}

fn item_set_width(h: &Host, a: &[Data]) -> Answer {
    resize(h, a, true)
}

fn item_set_height(h: &Host, a: &[Data]) -> Answer {
    resize(h, a, false)
}

/// `editable`: false for an object that is hidden or locked, in a hidden or locked layer or group,
/// or on a locked artboard.
fn item_editable(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    Ok(Data::Bool(with_doc(h, item.doc, |_, st| editable(&st.doc, item.id) && !on_locked_artboard(h, st, item.id))))
}

/// The item's place in its parent's stacking order, from 1 at the bottom.
fn item_z_order_position(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    let at = with_doc(h, item.doc, |_, st| st.doc.position(item.id).map(|(_, i, _)| i));
    at.map(|i| num(float(i as u64 + 1))).ok_or_else(|| HostError::Error(STALE_ITEM.into()))
}

/// `remove()`: deletes the object. A hidden or locked object, one in a hidden or locked layer or
/// group, a group holding one, or an object on a locked artboard is refused, as [`items_remove_all`]
/// refuses it. A tracing's source image is refused when it is shown as well. A compound path whose
/// last path this is stays, empty.
fn item_remove(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    let (whole, on_locked) = with_doc(h, item.doc, |_, st| {
        (editable(&st.doc, item.id) && st.doc.node(item.id).is_some_and(all_editable), st.doc.on_locked_artboard(item.id))
    });
    if !whole {
        return Err(HostError::Error(format!("cannot delete hidden or locked objects: {}", item.id.0)));
    }
    if on_locked {
        return Err(HostError::Error(format!("{ON_LOCKED_ARTBOARD}: {}", item.id.0)));
    }
    // A tracing keeps its source image when a script has shown it, as `move` keeps it there.
    if with_doc(h, item.doc, |_, st| crate::cmd::is_trace_source(&st.doc, item.id)) {
        return Err(HostError::Error(SOURCE_STAYS.into()));
    }
    // An image left first in an ordinary group named as a tracing would make that group one.
    if with_doc(h, item.doc, |_, st| st.doc.parent_of(item.id).is_some_and(|p| makes_tracing(&st.doc, p, item.id, None))) {
        return Err(HostError::Error(NOT_A_TRACING.into()));
    }
    let released = with_doc(h, item.doc, |_, st| masks_cleared_by(&st.doc, &[item.id]));
    // A clip group named as a tracing, released with an image left first, would become one too.
    if with_doc(h, item.doc, |_, st| release_makes_tracing(&st.doc, &released, &[item.id])) {
        return Err(HostError::Error(NOT_A_TRACING.into()));
    }
    // A compound path whose last path this is stays, empty, as it does after `move`.
    let params = json!({"ids": [item.id.0], "keepEmpty": true});
    paths::see_all_points(h)?;
    let kept = h.dom.editing.replace(Some(item));
    let r = atomically(h, |h| on_doc(h, item.doc.uid, true, |h| clear_releasing(h, &released, &params)));
    h.dom.editing.set(kept);
    r?;
    Ok(Data::Undefined)
}

/// The clip groups and clipping layers whose clipping path is one of `ids`. Deleting a clipping
/// path releases its mask, so the object above it does not become the clipping path.
pub(super) fn masks_cleared_by(d: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    let mut clips = vectorcraft_doc::ClippingPathCache::default();
    ids.iter()
        .filter_map(|i| {
            let p = d.parent_of(*i)?;
            (clips.get(d, p) == Some(*i)).then_some(p)
        })
        .collect()
}

/// Whether releasing the masks of `released` and deleting `removed` would leave one of those groups
/// an ordinary group named as a tracing with an image first in it, which would make it a tracing.
pub(super) fn release_makes_tracing(d: &Document, released: &[NodeId], removed: &[NodeId]) -> bool {
    if released.is_empty() {
        return false;
    }
    let removed: std::collections::HashSet<NodeId> = removed.iter().copied().collect();
    released.iter().filter_map(|g| d.node(*g)).any(|g| {
        matches!(g.kind, NodeKind::Group { .. })
            && g.name.as_deref() == Some(crate::cmd::TRACE_NAME)
            && g.children().and_then(|c| c.iter().find(|n| !removed.contains(&n.id))).is_some_and(|n| matches!(n.kind, NodeKind::Image(_)))
    })
}

/// Releases the masks of `released` ([`masks_cleared_by`]) and runs `edit.clear` with `params`, as
/// one undo step, so that `app.undo()` takes back both.
pub(super) fn clear_releasing(h: &Host, released: &[NodeId], params: &Value) -> std::result::Result<Data, HostError> {
    if released.is_empty() {
        return command(h, "edit.clear", params);
    }
    let release = |g: &NodeId| json!({"command": "layer.clippingMask.toggle", "params": {"id": g.0}});
    let steps: Vec<Value> = released.iter().map(release).chain([json!({"command": "edit.clear", "params": params})]).collect();
    command(h, "command.batch", &json!({"label": "Clear", "commands": steps}))
}

/// Deletes the objects `ids` of `doc`, which the caller found may be deleted, in one command: a clip
/// group or layer that loses its clipping path releases its mask, and an image that would be left
/// first in an ordinary group named as a tracing stops the deletion, as `pageItems.removeAll()` and
/// `remove()` do.
fn delete_items(h: &Host, doc: Doc, ids: &[NodeId]) -> Answer {
    if ids.is_empty() {
        return Ok(Data::Undefined);
    }
    let (released, tracing) = with_doc(h, doc, |_, st| {
        let released = masks_cleared_by(&st.doc, ids);
        let tracing = release_makes_tracing(&st.doc, &released, ids) || removal_makes_tracing(&st.doc, ids);
        (released, tracing)
    });
    if tracing {
        return Err(HostError::Error(NOT_A_TRACING.into()));
    }
    let params = json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()});
    atomically(h, |h| on_doc(h, doc.uid, true, |h| clear_releasing(h, &released, &params)))?;
    Ok(Data::Undefined)
}

/// The error of `remove()` and `removeAll()` for an object on a locked artboard.
pub(super) use crate::cmd::layer::ON_LOCKED_ARTBOARD;

/// The error of `move` and `duplicate` given an object of another document.
pub const CROSS_DOCUMENT: &str = "Cross-document placement is not available";

/// An `ElementPlacement` value.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Placement {
    /// `INSIDE` and `PLACEATBEGINNING`: on top of the container's contents.
    Top,
    /// `PLACEATEND`: under the container's contents.
    Bottom,
    /// `PLACEBEFORE`: directly above the relative object, in its parent.
    Above,
    /// `PLACEAFTER`: directly below the relative object, in its parent.
    Below,
}

fn placement_of(d: &Data) -> std::result::Result<Placement, HostError> {
    match d {
        Data::Undefined => Ok(Placement::Top),
        Data::String(s) => match s.as_str() {
            "ElementPlacement.INSIDE" | "ElementPlacement.PLACEATBEGINNING" => Ok(Placement::Top),
            "ElementPlacement.PLACEATEND" => Ok(Placement::Bottom),
            "ElementPlacement.PLACEBEFORE" => Ok(Placement::Above),
            "ElementPlacement.PLACEAFTER" => Ok(Placement::Below),
            _ => Err(HostError::Type("insertionLocation must be an ElementPlacement value".into())),
        },
        _ => Err(HostError::Type("insertionLocation must be an ElementPlacement value".into())),
    }
}

/// Where `move` and `duplicate` put an object relative to `target`: the parent it goes into and
/// the target it goes beside, checked against the object `item` before anything changes.
struct Destination {
    parent: NodeId,
    beside: Option<NodeId>,
    how: Placement,
}

/// The object a relative object of `move` or `duplicate` names: a page item or a layer of the
/// same document as `item`. An object may go directly above or below itself: a copy goes there, as
/// `layer.move` puts copies, and a move there leaves the object where it is.
fn destination(h: &Host, item: Item, target: &Data, how: &Data, copy: bool) -> std::result::Result<Destination, HostError> {
    let how = placement_of(how)?;
    let beside = matches!(how, Placement::Above | Placement::Below);
    // A page item is looked up as its class names it (a wrapper whose object changed class is
    // stale), a layer by its handle.
    let (doc, target) = if handle_of(target, "PageItem").is_some() {
        let t = item_of(h, target)?;
        (t.doc, t.id)
    } else {
        let Some(handle) = handle_of(target, "Layer").filter(|parts| parts.len() == 5) else {
            if handle_of(target, "Document").is_some() {
                return Err(HostError::Error("a document as the relative object is not available yet".into()));
            }
            return Err(HostError::Type("the relative object must be a page item or a layer".into()));
        };
        node_of(h, &handle).ok_or_else(|| HostError::Error(STALE_ITEM.into()))?
    };
    if doc.uid != item.doc.uid {
        return Err(HostError::Error(CROSS_DOCUMENT.into()));
    }
    with_doc(h, doc, |_, st| {
        let d = &st.doc;
        let t = d.node(target).ok_or_else(|| HostError::Error(STALE_ITEM.into()))?;
        let inside = d.ancestry(target).is_some_and(|a| a.iter().any(|i| *i == item.id && *i != target));
        if inside || (target == item.id && !beside) {
            return Err(HostError::Error("an object cannot go into itself".into()));
        }
        let (parent, beside) = match how {
            Placement::Top | Placement::Bottom => {
                if matches!(t.kind, NodeKind::Compound { .. }) {
                    if !d.node(item.id).is_some_and(|n| matches!(n.kind, NodeKind::Path { guide: false, .. })) {
                        return Err(HostError::Error("a compound path holds only paths".into()));
                    }
                } else if !matches!(t.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) {
                    return Err(HostError::Error(format!("{} cannot hold objects", typename(t).unwrap_or("Layer"))));
                }
                (target, None)
            }
            Placement::Above | Placement::Below => {
                let parent = d.parent_of(target).ok_or_else(|| HostError::Error("an object cannot go beside a top-level layer".into()))?;
                (parent, Some(target))
            }
        };
        if !editable(d, parent) {
            return Err(HostError::Error("the layer or group is hidden or locked".into()));
        }
        // An object on a locked artboard is not moved, as `editable` reads false for it.
        if !editable(d, item.id) || on_locked_artboard(h, st, item.id) {
            let name = d.node(item.id).and_then(typename).unwrap_or("page item");
            return Err(HostError::Error(format!("Cannot move {name} {}", item.id.0)));
        }
        // Checked here as well as in `place`, so `duplicate` refuses before it makes the copy. A
        // tracing's source image moved out keeps the error `place` gives it.
        let image = d.node(item.id).is_some_and(|n| matches!(n.kind, NodeKind::Image(_)));
        if image && (copy || !crate::cmd::is_trace_source(d, item.id)) && named_as_tracing(d, parent) {
            // Where the image comes from: its index in `parent` when it is already there.
            let own = d.position(item.id).and_then(|(p, i, _)| (p == Some(parent)).then_some(i)).filter(|_| !copy);
            let count = d.children(Some(parent)).map_or(0, Vec::len);
            let first = match how {
                Placement::Bottom => true,
                Placement::Top => count == usize::from(own.is_some()),
                Placement::Below => beside.and_then(|b| d.position(b)).is_some_and(|(_, i, _)| i == 0 || (i == 1 && own == Some(0))),
                Placement::Above => false,
            };
            if first {
                return Err(HostError::Error(NOT_A_TRACING.into()));
            }
        }
        Ok(Destination { parent, beside, how })
    })
}

/// Whether `id` is an ordinary group named as an Image Trace object that is not one: an image put
/// first in it would make it a tracing.
fn named_as_tracing(d: &Document, id: NodeId) -> bool {
    d.node(id).is_some_and(|p| {
        !crate::cmd::is_trace_group(p) && matches!(p.kind, NodeKind::Group { clip: false, .. }) && p.name.as_deref() == Some(crate::cmd::TRACE_NAME)
    })
}

/// Whether taking the object `id` out of `parent` and, with `at`, putting it back at that index of
/// what is left would make `parent`, an ordinary group named as a tracing, one: an image first in it.
fn makes_tracing(d: &Document, parent: NodeId, id: NodeId, at: Option<usize>) -> bool {
    if !named_as_tracing(d, parent) {
        return false;
    }
    let image = |n: &crate::doc::Node| matches!(n.kind, NodeKind::Image(_));
    let rest = d.children(Some(parent)).map(|c| c.iter().filter(|n| n.id != id).collect::<Vec<_>>()).unwrap_or_default();
    match at {
        Some(0) => d.node(id).is_some_and(image),
        _ => rest.first().is_some_and(|n| image(n)),
    }
}

/// Whether deleting every object in `removed` together would leave one of their parents, an
/// ordinary group named as a tracing, with an image first in it, which would make it a tracing.
pub(super) fn removal_makes_tracing(d: &Document, removed: &[NodeId]) -> bool {
    let going: std::collections::HashSet<NodeId> = removed.iter().copied().collect();
    let mut parents: Vec<NodeId> = removed.iter().filter_map(|i| d.parent_of(*i)).collect();
    parents.sort_unstable_by_key(|p| p.0);
    parents.dedup();
    parents
        .into_iter()
        .filter(|p| named_as_tracing(d, *p))
        .any(|p| d.children(Some(p)).and_then(|c| c.iter().find(|n| !going.contains(&n.id))).is_some_and(|n| matches!(n.kind, NodeKind::Image(_))))
}

/// Moves the object `id` to `to` with `node.move`, its index worked out once it has left its place.
fn place(h: &Host, doc: Doc, id: NodeId, to: &Destination) -> std::result::Result<(), HostError> {
    let index = with_doc(h, doc, |_, st| {
        let d = &st.doc;
        let from = d.position(id);
        let count = d.children(Some(to.parent)).map_or(0, Vec::len) - usize::from(from.is_some_and(|(p, ..)| p == Some(to.parent)));
        // An Image Trace object's source image stays first.
        if crate::cmd::is_trace_source(d, id) {
            if d.parent_of(id) == Some(to.parent) {
                return Ok(0);
            }
            return Err(HostError::Error(SOURCE_STAYS.into()));
        }
        let tracing = d.node(to.parent).is_some_and(crate::cmd::is_trace_group) && count > 0;
        let at = match (to.how, to.beside) {
            (Placement::Top, _) => count,
            (Placement::Bottom, _) => 0,
            (how, Some(b)) => {
                let (_, mut i, _) = d.position(b).ok_or_else(|| HostError::Error(STALE_ITEM.into()))?;
                if let Some((Some(p), j, _)) = from
                    && p == to.parent
                    && j < i
                {
                    i -= 1;
                }
                let at = if how == Placement::Above { i + 1 } else { i };
                if tracing && at == 0 {
                    return Err(HostError::Error(SOURCE_STAYS.into()));
                }
                at
            }
            (_, None) => count,
        };
        let at = if tracing { at.max(1) } else { at };
        // The index `node.move` puts the object at: art stays below the ruler guides.
        // This is `Node::insert_index` on the parent's children without the object, read in place
        // so that no list of them is copied.
        let node = d.node(id).ok_or_else(|| HostError::Error(STALE_ITEM.into()))?;
        let rest = || d.children(Some(to.parent)).into_iter().flatten().filter(|n| n.id != id);
        let start = rest().enumerate().filter(|(_, n)| !n.is_ruler_guide()).last().map_or(0, |(i, _)| i + 1);
        let i = at.min(rest().count());
        let at = if node.is_ruler_guide() { i.max(start) } else { i.min(start) };
        // An image left or put first in an ordinary group named as a tracing would make that group
        // one, in the group it leaves as in the group it goes into.
        let left = from.and_then(|(p, ..)| p).filter(|p| *p != to.parent);
        let released = if left.is_some() { masks_cleared_by(d, &[id]) } else { vec![] };
        if makes_tracing(d, to.parent, id, Some(at))
            || left.is_some_and(|p| makes_tracing(d, p, id, None))
            || release_makes_tracing(d, &released, &[id])
        {
            return Err(HostError::Error(NOT_A_TRACING.into()));
        }
        Ok::<_, HostError>(at)
    })?;
    let now = with_doc(h, doc, |_, st| st.doc.position(id));
    if now.is_some_and(|(p, i, _)| p == Some(to.parent) && i == index) {
        return Ok(());
    }
    on_doc(h, doc.uid, true, |h| command(h, "node.move", &json!({"id": id.0, "parent": to.parent.0, "index": index})))?;
    Ok(())
}

/// `move(relativeObject, insertionLocation?)`: moves the item into or beside `relativeObject`, a
/// page item or a layer of its document (`insertionLocation` defaults to `PLACEATBEGINNING`). An
/// object that is hidden or locked, in a hidden or locked layer or group, or on a locked artboard
/// is refused. Moving an object directly above or below itself leaves it where it is, and a compound
/// path whose last path moves out stays, empty.
fn item_move(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    if matches!(arg(a, 1), Data::Undefined) {
        return Err(HostError::Type("move needs a relative object".into()));
    }
    let to = destination(h, item, arg(a, 1), arg(a, 2), false)?;
    if to.beside != Some(item.id) {
        place(h, item.doc, item.id, &to)?;
    }
    Ok(arg(a, 0).clone())
}

/// The error of `duplicate` on a path inside a compound path.
pub const COMPOUND_MEMBER: &str = "Duplicating a path inside a compound path is not available yet";

/// The error of `zOrder` on a path inside a compound path.
pub const COMPOUND_MEMBER_ORDER: &str = "Reordering a path inside a compound path is not available yet";

/// Whether `item` is a path inside a compound path.
fn in_compound(h: &Host, item: Item) -> bool {
    with_doc(h, item.doc, |_, st| st.doc.parent_of(item.id).and_then(|p| st.doc.node(p)).is_some_and(|p| matches!(p.kind, NodeKind::Compound { .. })))
}

/// `duplicate(relativeObject?, insertionLocation?)`: a copy of the item, directly above it as
/// Edit › Duplicate makes one, or into or beside `relativeObject` as `move` puts it. → the copy.
/// When `node.move` refuses the place, the copy and every change it made are put back, and the
/// error is thrown.
fn item_duplicate(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    if in_compound(h, item) {
        return Err(HostError::Error(COMPOUND_MEMBER.into()));
    }
    // `edit.duplicate` copies only what it can select.
    let refused = with_doc(h, item.doc, |_, st| {
        (!editable(&st.doc, item.id) || on_locked_artboard(h, st, item.id)).then(|| st.doc.node(item.id).and_then(typename).unwrap_or("page item"))
    });
    if let Some(name) = refused {
        return Err(HostError::Error(format!("Cannot duplicate {name} {}", item.id.0)));
    }
    let to = match arg(a, 1) {
        Data::Undefined => {
            if !matches!(arg(a, 2), Data::Undefined) {
                return Err(HostError::Type("duplicate needs a relative object for an insertionLocation".into()));
            }
            None
        }
        target => Some(destination(h, item, target, arg(a, 2), true)?),
    };
    let id = atomically(h, |h| {
        let (_, made) = on_doc(h, item.doc.uid, true, |h| command_value(h, "edit.duplicate", &json!({"ids": [item.id.0]})))?;
        let id = made["ids"].get(0).and_then(Value::as_u64).ok_or_else(|| HostError::Error("the copy was not made".into()))?;
        if let Some(to) = to {
            place(h, item.doc, NodeId(id), &to)?;
        }
        Ok(id)
    })?;
    let s = h.session.borrow();
    let st = s.documents().iter().find(|d| d.uid == item.doc.uid).ok_or_else(|| HostError::Error(STALE_DOCUMENT.into()))?;
    Ok(item_ref(h, st, NodeId(id)))
}

/// `zOrder(method)`: one of the four Object › Arrange commands for the item. A path inside a
/// compound path is refused. The item must be selectable and outside hidden or locked layers and
/// locked artboards.
fn item_z_order(h: &Host, a: &[Data]) -> Answer {
    let id = match arg(a, 1) {
        Data::String(s) if s == "ZOrderMethod.BRINGTOFRONT" => "object.arrange.bringToFront",
        Data::String(s) if s == "ZOrderMethod.BRINGFORWARD" => "object.arrange.bringForward",
        Data::String(s) if s == "ZOrderMethod.SENDBACKWARD" => "object.arrange.sendBackward",
        Data::String(s) if s == "ZOrderMethod.SENDTOBACK" => "object.arrange.sendToBack",
        _ => return Err(HostError::Type("zOrder needs a ZOrderMethod value".into())),
    };
    let item = this_item(h, a)?;
    if in_compound(h, item) {
        return Err(HostError::Error(COMPOUND_MEMBER_ORDER.into()));
    }
    refuse_protected_edit(h, item)?;
    selection_ids(h, item.doc, arg(a, 0))?;
    // Arrange keeps art below the ruler guides and keeps Shaper and Image Trace source objects
    // first in their containers.
    let (before, floor, art, parent, source, in_trace) = with_doc(h, item.doc, |_, st| {
        let d = &st.doc;
        let at = d.position(item.id);
        let parent = at.and_then(|(p, ..)| p);
        let in_trace = parent.and_then(|p| d.node(p)).is_some_and(crate::cmd::is_trace_group);
        let shaper = parent.and_then(|p| d.node(p)).is_some_and(|n| n.extras().shaper.is_some());
        let floor = usize::from(shaper || in_trace);
        let art = at.and_then(|(p, ..)| d.children(p)).map_or(0, |c| crate::doc::Node::guide_run_start(c));
        (at.map(|(_, i, _)| i), floor, art, parent, crate::cmd::is_trace_source(d, item.id), in_trace)
    });
    let Some(i) = before else { return Err(HostError::Error(STALE_ITEM.into())) };
    if source {
        return Ok(Data::Undefined);
    }
    let unchanged = i < floor
        || match id {
            "object.arrange.bringToFront" | "object.arrange.bringForward" => i + 1 >= art,
            _ => i <= floor,
        };
    if unchanged {
        return Ok(Data::Undefined);
    }
    // Where the Arrange command puts the item among its parent's art, worked out as
    // `object.arrange` works it out for one object. An image put first, or another object moved
    // from above an image that becomes first, in an ordinary group named as a tracing would make
    // that group one.
    let to = match id {
        "object.arrange.bringToFront" => art - 1,
        "object.arrange.bringForward" => i + 1,
        "object.arrange.sendBackward" => i - 1,
        _ => floor,
    };
    if parent.is_some_and(|p| with_doc(h, item.doc, |_, st| makes_tracing(&st.doc, p, item.id, Some(to)))) {
        return Err(HostError::Error(NOT_A_TRACING.into()));
    }
    match parent {
        Some(p) if in_trace && id == "object.arrange.sendToBack" => {
            edit_item(h, item, "node.move", &json!({"id": item.id.0, "parent": p.0, "index": floor}))?;
        }
        _ => {
            edit_item(h, item, id, &json!({"ids": [item.id.0]}))?;
        }
    }
    Ok(Data::Undefined)
}

/// `toString()` of an object with a name: `[Class name]`, `[PathItem ]` for an object with no name.
pub(super) fn named_text(class: &str, name: Answer) -> Answer {
    match name? {
        Data::String(n) => Ok(text(format!("[{class} {n}]"))),
        _ => Ok(text(format!("[{class} ]"))),
    }
}

fn item_to_string(h: &Host, a: &[Data]) -> Answer {
    read_item(h, a, |_, n| Ok(text(format!("[{} {}]", typename(n).unwrap_or("PageItem"), n.name.as_deref().unwrap_or("")))))
}

fn doc_to_string(h: &Host, a: &[Data]) -> Answer {
    named_text("Document", doc_name(h, a))
}

/// `toString()` of an object without a name: `[Class]`.
pub(super) fn class_text(name: &'static str) -> HostMember {
    HostMember::Method(Rc::new(move |_| Ok(text(format!("[{name}]")))))
}

fn typename_of(name: &'static str) -> HostMember {
    HostMember::Get(Rc::new(move |_| Ok(text(name))))
}

/// The type of a `DocumentPreset` field's value.
fn preset_type(field: &str) -> &'static str {
    match field {
        "artboardLayout" => "DocumentArtboardLayout",
        "colorMode" => "DocumentColorSpace",
        "documentBleedLink" => "boolean",
        "documentBleedOffsetRect" => "Array",
        "previewMode" => "DocumentPreviewMode",
        "rasterResolution" => "DocumentRasterResolution",
        "title" => "string",
        "transparencyGrid" => "DocumentTransparencyGrid",
        "units" => "RulerUnits",
        _ => "number",
    }
}

/// The enumerations, as frozen objects whose members are `"Name.MEMBER"` strings.
const ENUMS: &[(&str, &[&str])] = &[
    ("ElementPlacement", &["INSIDE", "PLACEAFTER", "PLACEATBEGINNING", "PLACEATEND", "PLACEBEFORE"]),
    ("ZOrderMethod", &["BRINGFORWARD", "SENDBACKWARD", "BRINGTOFRONT", "SENDTOBACK"]),
    ("KnockoutState", &["DISABLED", "ENABLED", "INHERITED", "Unknown"]),
    ("RulerUnits", &["Centimeters", "Qs", "Inches", "Pixels", "Millimeters", "Unknown", "Picas", "Points"]),
    ("DocumentColorSpace", &["CMYK", "RGB"]),
    ("CoordinateSystem", &["ARTBOARDCOORDINATESYSTEM", "DOCUMENTCOORDINATESYSTEM"]),
    ("Transformation", &["BOTTOM", "BOTTOMLEFT", "BOTTOMRIGHT", "CENTER", "DOCUMENTORIGIN", "LEFT", "RIGHT", "TOP", "TOPLEFT", "TOPRIGHT"]),
    ("ScreenMode", &["DESKTOP", "FULLSCREEN", "MULTIWINDOW"]),
    ("DocumentArtboardLayout", &["Column", "GridByCol", "GridByRow", "RLGridByCol", "RLGridByRow", "RLRow", "Row"]),
    ("DocumentPresetType", &["BasicCMYK", "BasicRGB", "Mobile", "Print", "Video", "Web"]),
    ("DocumentPreviewMode", &["DefaultPreview", "OverprintPreview", "PixelPreview"]),
    ("DocumentRasterResolution", &["ScreenResolution", "HighResolution", "MediumResolution"]),
    (
        "DocumentTransparencyGrid",
        &[
            "TransparencyGridBlue",
            "TransparencyGridDark",
            "TransparencyGridGreen",
            "TransparencyGridLight",
            "TransparencyGridMedium",
            "TransparencyGridNone",
            "TransparencyGridOrange",
            "TransparencyGridPurple",
            "TransparencyGridRed",
        ],
    ),
];

/// Adds `app`, its classes and the enumerations to `realm`; their members act for the run `link`
/// holds.
pub(super) fn install(realm: &mut Realm, link: &Link) -> std::result::Result<(), RunError> {
    text::install_enums(realm)?;
    // An enumeration the save or rasterize options also define (`SVGFontType`, `AntiAliasingMethod`) is defined once,
    // with every member.
    let screens = save_open::screens::ENUMS.iter().filter(|(n, _)| !save_open::ENUMS.iter().chain(raster_capture::ENUMS).any(|(m, _)| m == n));
    for (name, members) in ENUMS
        .iter()
        .chain(save_open::ENUMS)
        .chain(screens)
        .chain(print::ENUMS)
        .chain(raster_capture::ENUMS)
        .chain(images::ENUMS)
        .chain(tracing::ENUMS)
    {
        let mut items: Vec<_> = members.iter().map(|m| (m.to_string(), HostItem::Value(text(format!("{name}.{m}"))))).collect();
        let aliases = save_open::ALIASES.iter().filter(|(e, _, _)| e == name);
        items.extend(aliases.map(|(_, alias, m)| (alias.to_string(), HostItem::Value(text(format!("{name}.{m}"))))));
        realm.define_host_object(name, items)?;
    }
    for (name, members) in perspective::enums() {
        let items = members.iter().map(|m| (m.to_string(), HostItem::Value(text(format!("{name}.{m}"))))).collect();
        realm.define_host_object(name, items)?;
    }
    let blend_modes = BLEND_MODES.iter().map(|(m, _)| (m.to_string(), HostItem::Value(text(format!("BlendModes.{m}"))))).collect();
    realm.define_host_object("BlendModes", blend_modes)?;
    variables::define_enums(realm)?;
    paths::install_enums(realm)?;
    resources::install_enums(realm)?;
    realm.define_host_classes(classes(link), vec![("app".into(), host_ref("Application", &[]))])?;
    let l = link;
    // The application's members a script may name without `app.`, assigned as `app.<member>` is.
    realm.define_host_globals(vec![
        ("activeDocument".into(), function(l, app_active), Some(function(l, app_set_active))),
        ("documents".into(), function(l, app_documents), None),
        ("selection".into(), function(l, app_selection), Some(function(l, app_set_selection))),
    ])
}

/// The classes of the object model, each member with the type `reflect` gives for it.
fn classes(link: &Link) -> Vec<HostClass> {
    let l = link;
    let placement = [("relativeObject", "*"), ("insertionLocation", "ElementPlacement")];
    let mut application = named(vec![
        ("typename", typename_of("Application"), typed("string")),
        ("documents", get(l, app_documents), MemberInfo { collection: true, ..typed("Documents") }),
        ("activeDocument", property(l, app_active, app_set_active), typed("Document")),
        ("selection", property(l, app_selection, app_set_selection), typed("*")),
        ("coordinateSystem", property(l, app_coords, app_set_coords), typed("CoordinateSystem")),
        ("getIsFileOpen", method(l, app_is_open), returns("boolean", &[("filePath", "string")])),
        ("showColorPicker", method(l, app_show_color_picker), returns("Color", &[("color", "Color")])),
        ("redraw", method(l, app_redraw), returns("undefined", &[])),
        ("selectTool", method(l, app_select_tool), returns("boolean", &[("toolName", "string")])),
        ("undo", method(l, app_undo), returns("undefined", &[])),
        ("redo", method(l, app_redo), returns("undefined", &[])),
        ("executeMenuCommand", method(l, app_menu_command), returns("undefined", &[("menuCommandString", "string")])),
        ("toString", class_text("Application"), returns("string", &[])),
    ]);
    application.push(("textFonts".into(), text::app_text_fonts(l), MemberInfo { collection: true, ..typed("TextFonts") }));
    application.push(later(l, "Application", "beep"));
    application.extend(perspective::application_members(l));
    application.extend(workspaces::application_members(l));
    application.extend(preferences::app_members());
    application.extend(matrix::app_members(l));
    application.extend(clipboard::app_members(l));
    application.extend(save_open::application_members(l));
    application.extend(print::application_members(l));
    application.extend(super::actions::app_members(l));
    let preset = {
        let l = link.clone();
        let f: HostFunction = Rc::new(move |_: Vec<Data>| {
            let h = current(&l)?;
            h.charge_call(64)?;
            new_preset(&h)
        });
        let mut members = vec![
            ("typename".to_string(), get(link, preset_typename), typed("string")),
            ("toString".to_string(), method(link, preset_to_string), returns("string", &[])),
        ];
        members.extend(PRESET_FIELDS.iter().map(|k| (k.to_string(), preset_field(link, k), typed(preset_type(k)))));
        HostClass { construct: Some(f), ..class("DocumentPreset", None, members, None) }
    };
    let mut classes = vec![
        class("Application", None, application, None),
        preferences::class(l),
        preset,
        class(
            "Documents",
            None,
            named(vec![
                ("typename", typename_of("Documents"), typed("string")),
                ("length", get(l, docs_length), typed("number")),
                ("parent", get(l, app_ref), typed("Application")),
                ("index", method(l, docs_index), returns("Document", &[("itemKey", "*")])),
                ("getByName", method(l, docs_by_name), returns("Document", &[("name", "string")])),
                (
                    "add",
                    method(l, docs_add),
                    returns(
                        "Document",
                        &[
                            ("colorSpace", "DocumentColorSpace"),
                            ("width", "number"),
                            ("height", "number"),
                            ("numArtBoards", "number"),
                            ("artboardLayout", "DocumentArtboardLayout"),
                            ("artboardSpacing", "number"),
                            ("artboardRowsOrCols", "number"),
                        ],
                    ),
                ),
                (
                    "addDocument",
                    method(l, docs_add_document),
                    returns("Document", &[("startupPreset", "string"), ("presetSettings", "DocumentPreset"), ("showOptionsDialog", "boolean")]),
                ),
                ("addDocumentNoUI", method(l, docs_add_document_no_ui), returns("Document", &[("startupPreset", "string")])),
                ("toString", class_text("Documents"), returns("string", &[])),
            ]),
            Some(function(l, docs_at)),
        ),
    ];
    let mut document = named(vec![
        ("typename", get(l, doc_typename), typed("string")),
        ("parent", get(l, doc_parent), typed("Application")),
        ("name", get(l, doc_name), typed("string")),
        ("width", get(l, doc_width), typed("number")),
        ("height", get(l, doc_height), typed("number")),
        ("rulerUnits", get(l, doc_units), typed("RulerUnits")),
        ("documentColorSpace", get(l, doc_color_space), typed("DocumentColorSpace")),
        ("rulerOrigin", property(l, doc_ruler_origin, doc_set_ruler_origin), typed("Array")),
        (
            "convertCoordinate",
            method(l, doc_convert),
            returns("Array", &[("point", "Array"), ("source", "CoordinateSystem"), ("destination", "CoordinateSystem")]),
        ),
        ("pageItems", get(l, doc_page_items), MemberInfo { collection: true, ..typed("PageItems") }),
        ("pathItems", get(l, paths::doc_path_items), MemberInfo { collection: true, ..typed("PathItems") }),
        ("textFrames", text::doc_text_frames(l), MemberInfo { collection: true, ..typed("TextFrames") }),
        ("stories", text::threads::doc_stories(l), MemberInfo { collection: true, ..typed("Stories") }),
        ("selection", property(l, doc_selection, doc_set_selection), typed("*")),
        ("views", get(l, doc_views), MemberInfo { collection: true, ..typed("Views") }),
        ("toString", method(l, doc_to_string), returns("string", &[])),
    ]);
    document.extend(resources::document_members(l));
    document.extend(defaults::document_members(l));
    document.extend(text::styles::doc_members(l));
    document.extend(layers::document_members(l));
    document.extend(perspective::document_members(l));
    document.extend(item_settings::document_members(l));
    document.extend(variables::document_members(l));
    document.extend(save_open::document_members(l));
    document.extend(print::document_members(l));
    document.extend(images::document_members(l));
    document.push(("tags".into(), get(l, tags::doc_tags), MemberInfo { collection: true, ..typed("Tags") }));
    document.extend(raster_capture::document_members(l));
    classes.push(class("Document", None, document, None));
    classes.push(class(
        "Views",
        None,
        named(vec![
            ("typename", get(l, views_typename), typed("string")),
            ("length", get(l, views_length), typed("number")),
            ("parent", get(l, views_parent), typed("Document")),
            ("index", method(l, views_index), returns("View", &[("itemKey", "*")])),
            ("toString", method(l, views_to_string), returns("string", &[])),
        ]),
        Some(function(l, views_at)),
    ));
    classes.push(class(
        "View",
        None,
        named(vec![
            ("typename", get(l, view_typename), typed("string")),
            ("parent", get(l, view_parent), typed("Views")),
            ("bounds", get(l, view_bounds), typed("Array")),
            ("centerPoint", property(l, view_center, view_set_center), typed("Array")),
            ("zoom", property(l, view_zoom, view_set_zoom), typed("number")),
            ("screenMode", property(l, view_screen_mode, view_set_screen_mode), typed("ScreenMode")),
            ("toString", method(l, view_to_string), returns("string", &[])),
        ]),
        None,
    ));
    classes.push(class(
        "PageItems",
        None,
        named(vec![
            ("typename", get(l, items_typename), typed("string")),
            ("length", get(l, items_length), typed("number")),
            ("parent", get(l, items_parent), typed("*")),
            ("index", method(l, items_index), returns("PageItem", &[("itemKey", "*")])),
            ("getByName", method(l, items_by_name), returns("PageItem", &[("name", "string")])),
            ("removeAll", method(l, items_remove_all), returns("undefined", &[])),
            ("toString", method(l, items_to_string), returns("string", &[])),
        ]),
        Some(function(l, items_at)),
    ));
    let mut page_item = named(vec![
        ("typename", get(l, item_typename), typed("string")),
        ("parent", get(l, item_parent), typed("*")),
        ("name", property(l, item_name, item_set_name), typed("string")),
        ("note", property(l, item_note, item_set_note), typed("string")),
        ("tags", get(l, tags::item_tags), MemberInfo { collection: true, ..typed("Tags") }),
        ("hidden", property(l, item_hidden, item_set_hidden), typed("boolean")),
        ("locked", property(l, item_locked, item_set_locked), typed("boolean")),
        ("selected", property(l, item_selected, item_set_selected), typed("boolean")),
        ("sliced", property(l, item_sliced, item_set_sliced), typed("boolean")),
        ("opacity", property(l, item_opacity, item_set_opacity), MemberInfo { min: Some(0.0), max: Some(100.0), ..typed("number") }),
        ("blendingMode", property(l, item_blending_mode, item_set_blending_mode), typed("BlendModes")),
        ("position", property(l, item_position, item_set_position), typed("Array")),
        ("left", property(l, item_left, item_set_left), typed("number")),
        ("top", property(l, item_top, item_set_top), typed("number")),
        ("width", property(l, item_width, item_set_width), typed("number")),
        ("height", property(l, item_height, item_set_height), typed("number")),
        ("geometricBounds", get(l, item_geometric), typed("Array")),
        ("visibleBounds", get(l, item_visible), typed("Array")),
        ("controlBounds", get(l, item_control), typed("Array")),
        ("editable", get(l, item_editable), typed("boolean")),
        ("zOrderPosition", get(l, item_z_order_position), typed("number")),
        ("duplicate", method(l, item_duplicate), returns("PageItem", &placement)),
        ("move", method(l, item_move), {
            let mut info = returns("PageItem", &placement);
            if let Some(at) = info.arguments.get_mut(1) {
                at.default = Some(text("ElementPlacement.PLACEATBEGINNING"));
            }
            info
        }),
        ("remove", method(l, item_remove), returns("undefined", &[])),
        ("zOrder", method(l, item_z_order), returns("undefined", &[("zOrderCmd", "ZOrderMethod")])),
        ("toString", method(l, item_to_string), returns("string", &[])),
        (
            "translate",
            method(l, transform::translate),
            returns(
                "undefined",
                &[
                    ("deltaX", "number"),
                    ("deltaY", "number"),
                    ("transformObjects", "boolean"),
                    ("transformFillPatterns", "boolean"),
                    ("transformFillGradients", "boolean"),
                    ("transformStrokePatterns", "boolean"),
                ],
            ),
        ),
        (
            "rotate",
            method(l, transform::rotate),
            returns(
                "undefined",
                &[
                    ("angle", "number"),
                    ("changePositions", "boolean"),
                    ("changeFillPatterns", "boolean"),
                    ("changeFillGradients", "boolean"),
                    ("changeStrokePattern", "boolean"),
                    ("rotateAbout", "Transformation"),
                ],
            ),
        ),
        (
            "resize",
            method(l, transform::resize),
            returns(
                "undefined",
                &[
                    ("scaleX", "number"),
                    ("scaleY", "number"),
                    ("changePositions", "boolean"),
                    ("changeFillPatterns", "boolean"),
                    ("changeFillGradients", "boolean"),
                    ("changeStrokePattern", "boolean"),
                    ("changeLineWidths", "number"),
                    ("scaleAbout", "Transformation"),
                ],
            ),
        ),
        (
            "transform",
            method(l, transform::transform),
            returns(
                "undefined",
                &[
                    ("transformationMatrix", "Matrix"),
                    ("changePositions", "boolean"),
                    ("changeFillPatterns", "boolean"),
                    ("changeFillGradients", "boolean"),
                    ("changeStrokePattern", "boolean"),
                    ("changeLineWidths", "number"),
                    ("transformAbout", "Transformation"),
                ],
            ),
        ),
    ]);
    page_item.extend(layers::page_item_members(l));
    page_item.extend(item_settings::page_item_members(l));
    page_item.extend(perspective::page_item_members(l));
    page_item.extend(variables::page_item_members(l));
    classes.push(class("PageItem", None, page_item, None));
    let own = |c: &&&str| **c == "TextFrame" || images::CLASSES.contains(c) || tracing::CLASSES.contains(c);
    classes.extend(ITEM_CLASSES.iter().filter(|c| !own(c)).map(|c| {
        let mut members = layers::members(c, l);
        members.extend(variables::item_members(l, c));
        match *c {
            "PathItem" => members.extend(paths::path_item_members(l)),
            "SymbolItem" => members.extend(resources::symbol_item_members(l)),
            _ => {}
        }
        class(c, Some("PageItem"), members, None)
    }));
    classes.extend(paths::classes(l));
    classes.extend(colors::classes(&l.run));
    classes.extend(resources::classes(l));
    classes.extend(text::classes(l));
    classes.extend(variables::classes(l));
    classes.extend(layers::classes(l));
    classes.extend(images::classes(l));
    tracing::add_trace(&mut classes, l);
    classes.extend(tracing::classes(l));
    classes.extend(save_open::classes(l));
    classes.extend(print::classes(l));
    classes.extend(raster_capture::classes(l));
    classes.extend(tags::classes(l));
    classes
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Type inside a clipping group doesn't change the group's bounds, and type that clips does.
    #[test]
    fn a_clipping_groups_bounds_rest_on_the_type_that_clips_only() {
        use crate::doc::Node;
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        s.execute("text.create", &json!({"x": 40, "y": 40, "text": "a"})).unwrap();
        let art = s.doc().unwrap().doc.layers[0].children().unwrap().clone();
        let (path, type_) = (art[0].clone(), art[1].clone());
        assert_eq!((measures_type(&path), measures_type(&type_)), (false, true));
        let group = |children: [&Arc<Node>; 2], clip| {
            let children = children.map(Arc::clone).to_vec();
            measures_type(&Node::new(NodeId(900), NodeKind::Group { children, clip }))
        };
        assert!(group([&path, &type_], false));
        assert!(!group([&path, &type_], true), "the type is clipped");
        assert!(group([&type_, &path], true), "the type clips");
    }

    #[test]
    fn restoring_the_selection_falls_back_only_on_a_refusal() {
        assert_eq!(done_unless_refused(Ok(Data::Undefined)), Ok(true));
        assert_eq!(done_unless_refused(Err(HostError::Error("refused".into()))), Ok(false));
        // An internal failure or a stop ends the run instead of being taken for a refusal.
        assert_eq!(done_unless_refused(Err(HostError::Abort("canceled".into()))), Err(HostError::Abort("canceled".into())));
        assert_eq!(done_unless_refused(Err(HostError::Range("too large".into()))), Err(HostError::Range("too large".into())));
    }

    /// A stop from putting back the selection or the active document is not hidden by the edit's
    /// own error, which a script could catch; ordinary errors keep their order.
    #[test]
    fn an_edit_gives_a_stop_ahead_of_its_own_error() {
        let error = |m: &str| HostError::Error(m.into());
        let stop = || HostError::Abort("stop".into());
        let marked = || HostError::Marked { error: Box::new(stop()), mark: 0 };
        assert_eq!(first_error::<()>(Err(error("edit")), Err(stop()), Ok(())), Err(stop()));
        assert_eq!(first_error::<()>(Err(error("edit")), Ok(()), Err(stop())), Err(stop()));
        assert_eq!(first_error::<()>(Err(error("edit")), Err(error("selection")), Err(marked())), Err(marked()));
        assert_eq!(first_error(Ok(1), Ok(()), Err(stop())), Err(stop()));
        // The edit's own stop comes first, and with no stop the edit's error does.
        assert_eq!(first_error::<()>(Err(HostError::Abort("edit".into())), Err(stop()), Ok(())), Err(HostError::Abort("edit".into())));
        assert_eq!(first_error::<()>(Err(error("edit")), Err(error("selection")), Err(error("back"))), Err(error("edit")));
        assert_eq!(first_error::<()>(Ok(()), Err(error("selection")), Err(error("back"))), Err(error("selection")));
        assert_eq!(first_error(Ok(1), Ok(()), Ok(())), Ok(1));
    }

    #[test]
    fn page_item_lists_are_kept_for_several_documents() {
        let docs: Vec<Arc<Document>> = (0..=ITEM_LISTS).map(|_| Arc::new(Document::new(100.0, 100.0))).collect();
        let ids = |n: u64| Rc::new(vec![NodeId(n)]);
        let mut lists = Vec::new();
        keep_items(&mut lists, (1, docs[0].clone(), ids(1)));
        keep_items(&mut lists, (2, docs[1].clone(), ids(2)));
        // Reading two documents in turn keeps both lists.
        assert_eq!(kept_items(&lists, 1, &docs[0]), Some(ids(1)));
        assert_eq!(kept_items(&lists, 2, &docs[1]), Some(ids(2)));
        // A changed document has no kept list, and its new list replaces the old one.
        let changed = Arc::new(Document::new(100.0, 100.0));
        assert_eq!(kept_items(&lists, 1, &changed), None);
        keep_items(&mut lists, (1, changed.clone(), ids(3)));
        assert_eq!(lists.len(), 2);
        assert_eq!(kept_items(&lists, 1, &changed), Some(ids(3)));
        // Past the limit, the list kept longest ago goes.
        for (uid, d) in (10..).zip(&docs[2..]) {
            keep_items(&mut lists, (uid, d.clone(), ids(uid)));
        }
        assert_eq!(lists.len(), ITEM_LISTS);
        assert_eq!(kept_items(&lists, 2, &docs[1]), None);
        assert_eq!(kept_items(&lists, 1, &changed), Some(ids(3)));
    }

    /// A script function that writes a reflection as one line, in the form [`expected_line`] gives.
    const LINE: &str = "function line(r) {\
           function args(a) { var s = []; for (var i = 0; i < a.length; i++) s.push([a[i].name, a[i].type, a[i].dataType, a[i].defaultValue].join('=')); return s.join(','); }\
           function list(a) { var s = []; for (var i = 0; i < a.length; i++) { var e = a[i];\
             s.push([e.name, e.type, e.dataType, e.isCollection, e.min, e.max, e.defaultValue, args(e.arguments)].join(':')); } return s.join(' '); }\
           return r.name + '|' + list(r.properties) + '|' + list(r.methods); }";

    fn shown(d: Option<&Data>) -> String {
        match d {
            None | Some(Data::Undefined) => String::new(),
            Some(Data::String(s)) => s.clone(),
            Some(Data::Number(n)) => n.to_string(),
            Some(other) => panic!("no form for {other:?}"),
        }
    }

    /// The line [`LINE`] should write for `class`: its parents' members, then its own, a member it
    /// declares again in its parent's place, without the members that are not available.
    fn expected_line(classes: &[HostClass], class: &HostClass) -> String {
        let mut chain = vec![class];
        while let Some(p) = chain.last().and_then(|c| c.parent.as_ref()) {
            chain.push(classes.iter().find(|c| &c.name == p).unwrap_or_else(|| panic!("no class {p}")));
        }
        let mut members: Vec<(String, &'static str, MemberInfo)> = Vec::new();
        for c in chain.iter().rev() {
            for (name, member) in &c.members {
                let info = c.info.iter().find(|(n, _)| n == name).map(|(_, i)| i.clone()).unwrap_or_default();
                let kind = match member {
                    HostMember::Get(_) => "readonly",
                    HostMember::Property { .. } | HostMember::Unavailable(_) => "readwrite",
                    HostMember::Method(_) => "method",
                };
                match members.iter_mut().find(|(n, ..)| n == name) {
                    Some(slot) => *slot = (name.clone(), kind, info),
                    None => members.push((name.clone(), kind, info)),
                }
            }
        }
        members.retain(|(.., i)| !i.unavailable);
        let one = |(name, kind, i): &(String, &str, MemberInfo)| {
            let args: Vec<String> =
                i.arguments.iter().map(|a| format!("{}=parameter={}={}", a.name, a.data_type, shown(a.default.as_ref()))).collect();
            let number = |n: Option<f64>| n.map(|n| n.to_string()).unwrap_or_default();
            format!(
                "{name}:{kind}:{}:{}:{}:{}:{}:{}",
                i.data_type,
                i.collection,
                number(i.min),
                number(i.max),
                shown(i.default.as_ref()),
                args.join(",")
            )
        };
        let properties: Vec<String> = members.iter().filter(|m| m.1 != "method").map(one).collect();
        let methods: Vec<String> = members.iter().filter(|m| m.1 == "method").map(one).collect();
        format!("{}|{}|{}", class.name, properties.join(" "), methods.join(" "))
    }

    fn logged(s: &mut Session, source: &str) -> Vec<String> {
        let r = s.execute("script.run", &json!({"source": source, "name": "t.js"})).unwrap_or_else(|e| panic!("{source}: {e}"));
        r["log"].as_array().unwrap_or_else(|| panic!("{r}")).iter().map(|v| v.as_str().unwrap_or_default().to_string()).collect()
    }

    #[test]
    fn reflect_of_every_class_equals_its_declaration() {
        let link = Link::default();
        let classes = classes(&link);
        // Every member that is available declares its type, so `reflect` never answers `unknown`.
        for c in &classes {
            for (name, _) in &c.members {
                let info = c.info.iter().find(|(n, _)| n == name).map(|(_, i)| i);
                assert!(info.is_some_and(|i| i.unavailable || !i.data_type.is_empty()), "{}.{name} declares no type", c.name);
            }
        }
        let mut s = Session::new();
        let logs: Vec<String> = classes.iter().map(|c| format!("vc.log(line({}.reflect));", c.name)).collect();
        let script = format!("{LINE} {}", logs.join(" "));
        let got = logged(&mut s, &script);
        let want: Vec<String> = classes.iter().map(|c| expected_line(&classes, c)).collect();
        assert_eq!(got, want);
        assert!(want.iter().any(|w| w.contains("insertionLocation=parameter=ElementPlacement=ElementPlacement.PLACEATBEGINNING")));
    }

    #[test]
    fn reflect_of_an_object_equals_its_class_and_calls_no_member() {
        let link = Link::default();
        let classes = classes(&link);
        let want = |name: &str| expected_line(&classes, classes.iter().find(|c| c.name == name).unwrap_or_else(|| panic!("no class {name}")));
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap_or_else(|e| panic!("{e}"));
        s.execute("shape.rectangle", &json!({"x": 10, "y": 20, "width": 30, "height": 40})).unwrap_or_else(|e| panic!("{e}"));
        let script = format!(
            "{LINE} var d = app.activeDocument, p = d.pageItems[0]; vc.log(line(app.reflect)); vc.log(line(app.documents.reflect));\
             vc.log(line(d.reflect)); vc.log(line(d.pageItems.reflect)); vc.log(line(p.reflect)); vc.log(line(new DocumentPreset().reflect));\
             p.remove(); vc.log(line(p.reflect)); vc.log(String(p.reflect.find('opacity').max));"
        );
        let got = logged(&mut s, &script);
        let path = want("PathItem");
        let expected =
            [want("Application"), want("Documents"), want("Document"), want("PageItems"), path.clone(), want("DocumentPreset"), path, "100".into()];
        assert_eq!(got, expected);
    }
}
