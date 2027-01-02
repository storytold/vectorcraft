//! VectorCraft tools: pointer events in → commands and overlays out.
//!
//! Tools never mutate the document directly. They emit [`Action`]s that the engine executes:
//! `Begin` snapshots the document, each `Preview` re-applies one command on top of that snapshot
//! (replacing the previous preview), and `Commit` records the last preview as a single undo step
//! and journal entry. One-shot `Exec` actions run immediately. This makes every gesture replayable
//! by the control channel and MCP, and keeps tools testable without a UI.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod addons;
pub mod angle_ticks;
pub mod bbox;
pub mod blendwidget;
pub mod builder;
pub mod catalog;
pub mod circle;
pub mod corners;
pub mod cropimage;
pub mod curvature_circle;
pub mod cut;
pub mod dimension;
pub mod direct;
pub mod distort;
pub mod draw2;
pub mod drawn;
pub mod extra;
pub mod fit_text;
pub mod guides;
pub mod intertwine;
pub mod marks;
pub mod meshblend;
pub mod meshedit;
pub mod mirror;
pub mod mockupwidget;
pub mod nineslice;
pub mod objects_on_path;
pub mod option_check;
pub mod params;
pub mod pathtype;
pub mod pen;
pub mod pie;
pub mod place;
pub mod plugin_tool;
pub mod printtiling;
pub mod quickpen;
pub mod repeat_grid;
pub mod repeat_radial;
pub mod repeater;
pub mod rotation_step;
pub mod rulerguide;
pub mod select;
pub mod select_by_path;
pub mod settings;
pub mod shape;
pub mod shaperwidget;
pub mod shared;
pub mod sidewidget;
pub mod slice;
pub mod symbolism;
pub mod text;
pub mod three_point_arc;
pub mod touchtype;
pub mod trace_split;
pub mod typewidget;
pub mod value_box;
pub mod xform;

use std::collections::BTreeSet;

use craft_geom::{BezPath, Point, Rect, SubPath, Vec2};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::{AnchorRef, Document, NodeId, Selection, Unit};

pub use catalog::{TOOL_GROUPS, ToolInfo, tool_info};

pub mod connector;
mod context;
mod cursor;
mod input;
mod join_ends;
mod kept_patterns;
mod readout;
mod swatch_place;

pub use context::{
    DEFAULT_THEME_HANDLE_SIDE, GlyphSnap, MarqueeMode, PaintDefaults, PixelOp, PixelSnap, RulerTicks, ScreenFrame, ToolContext, anchor_size_delta,
    box_handle_side, in_isolation, nudge_step, ordinary_isolation,
};
pub use cursor::{BrushCircle, Cursor, TipRing};
pub(crate) use input::PressCmd;
pub use input::{Action, Mods, PenPose, PointerEvent, PointerKind, ToolKey};
pub use kept_patterns::KeptPatterns;
pub use readout::Readout;
pub use swatch_place::{SwatchPlace, SwatchPlaces};

/// Visual feedback drawn by the UI in screen space (coordinates here are document space).
#[derive(Clone, Debug, PartialEq)]
pub enum Overlay {
    /// Marquee / rubber band rectangle.
    Marquee(Rect),
    /// Selection-tool marquee, with its effective rule and pointer position for feedback.
    SelectionMarquee { rect: Rect, enclosed: bool, pointer: Point },
    /// A path preview (e.g. pen rubber band) in a colour (RGB).
    Path { path: BezPath, color: [u8; 3], width: f32, dashed: bool },
    /// A hairline path preview that later calls return again, as the same shared `path`, for as long
    /// as it does not change (the settled outline of a long Blob Brush or Eraser drag, the pieces of a
    /// long drag's line). The host can keep what it built to draw it while `path` is the same
    /// allocation. With `dash`, it is dashed, from `dash` document units along the dash pattern: the
    /// pieces of one line, each starting where the one before it ends, dash as the whole line does.
    SharedPath { path: std::sync::Arc<BezPath>, color: [u8; 3], dash: Option<f64> },
    /// The area a round tip `width` screen points wide covers along the open polyline `path`: an opaque
    /// line with round ends, so a piece that starts where another ends joins it without a gap. `path` is
    /// shared from call to call as a [`Overlay::SharedPath`]'s is.
    Band { path: std::sync::Arc<BezPath>, color: [u8; 3], width: f32 },
    /// Thin solid outlines of many objects in one color (the objects Global Edit takes). Later calls
    /// return the same `paths` with the same `revision` for as long as the outlines do not change, and
    /// a new `revision` when they do. The host strokes them again only when `revision` or the view
    /// changes.
    Outlines { paths: std::sync::Arc<[BezPath]>, color: [u8; 3], revision: u64 },
    /// A line segment (smart guide, handle line).
    Line { a: Point, b: Point, color: [u8; 3], dashed: bool },
    /// An insertion caret or its direction tick, drawn in the canvas theme and blinked by the canvas.
    /// `at` is the caret's byte offset in the text, which can change while the caret keeps its place.
    TextCaret { a: Point, b: Point, dashed: bool, at: usize },
    /// An anchor square: filled = selected.
    Anchor { p: Point, color: [u8; 3], filled: bool, size: f32 },
    /// A Curvature tool point, drawn as a circle; filled = the last touched point.
    CurvePoint { p: Point, color: [u8; 3], filled: bool, size: f32 },
    /// A handle end circle.
    Handle { p: Point, color: [u8; 3] },
    /// Smart-guide style label (e.g. "anchor", "W: 100 pt").
    Label { p: Point, text: String, color: [u8; 3] },
    /// Measurement pill near the cursor (grey box with white text).
    Measure { p: Point, text: String },
    /// The on-canvas value box ([`value_box::ValueBox`]): the values of the shape being drawn along
    /// the line from `from` to `to`. The UI shows it by the middle of the line, inside the circle
    /// `room` (its center and radius) when it fits there, else beside `to`, clear of both points.
    ValueBox { cells: Vec<value_box::ValueCell>, from: Point, to: Point, room: Option<(Point, f64)> },
    /// A Distance Guides measurement: a line from `a` to `b` with a tick across each end, and
    /// `text` (its length) in a pill of `color` on its middle.
    Distance { a: Point, b: Point, text: String, color: [u8; 3] },
    /// Translucent filled quad, RGBA.
    Highlight { quad: [Point; 4], color: [u8; 4] },
    /// A quad over selected text, highlighted as the preferences ask: tinted, or with the colors under it inverted.
    TextSelection { quad: [Point; 4] },
    /// A colour chip of fixed screen size (a gradient stop), RGBA; ringed when selected.
    Swatch { p: Point, color: [u8; 4], selected: bool },
    /// A hairline in a translucent colour (perspective gridlines), RGBA.
    GridLine { a: Point, b: Point, color: [u8; 4] },
    /// A short dotted guide on a gridline that a drawing or edit has reached.
    GridSnapGuide { a: Point, b: Point, color: [u8; 3] },
    /// Hover text for the disc of `radius` (document units) around `center`: while the pointer
    /// rests there and nothing is being dragged, the UI shows `text`, an English UI string it
    /// translates, as a tooltip. Nothing is drawn for it.
    HoverText { center: Point, radius: f64, text: &'static str },
}

/// What an IME's "delete the text around the cursor" counts: UTF-8 bytes (winit's raw
/// `DeleteSurroundingBytes`) or Unicode scalar values (egui's `DeleteSurrounding`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurroundingUnit {
    Bytes,
    Chars,
}

/// What a click would act on ([`Tool::hover_object`]).
#[derive(Clone, Debug, PartialEq)]
pub struct HoverTarget {
    /// The object: what the Eyedropper reads or changes, the type a Type tool edits or the path it
    /// uses, the path the Scissors cut, or the object that the click of a transform tool, a drawing
    /// tool or the Dimension tool snaps to.
    pub id: NodeId,
    /// An arrow (document units) from the path to the side of it that new type along it takes; None
    /// when the click sets no type along a path.
    pub arrow: Option<BezPath>,
}

impl HoverTarget {
    /// The object `id`, with no arrow.
    pub(crate) fn object(id: NodeId) -> Self {
        Self { id, arrow: None }
    }
}

/// An open subpath that a tool is drawing on from one of its ends ([`Tool::continued_end`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContinuedEnd {
    /// The path.
    pub path: NodeId,
    /// The subpath's index in the document shown on the canvas.
    pub subpath: usize,
    /// Where the subpath's other end is.
    pub other: Point,
}

/// A tool state machine.
pub trait Tool: Send {
    fn id(&self) -> &'static str;
    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action>;
    /// The press `ev`, made on the document `shown` while an edit the press entered (a length typed in a panel) has
    /// already made it `now`. The selection tools, Free Transform, Magic Wand and Eyedropper pick from `shown`, where the
    /// press was aimed, and drag the art as it is `now`. Other tools press on the document as it is now.
    fn press_shown(&mut self, _shown: &ToolContext, now: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        self.pointer(now, ev)
    }
    /// Cmd/Ctrl was released during the current press.
    fn pointer_cmd_released(&mut self) {}
    fn key(&mut self, _cx: &ToolContext, _key: ToolKey, _mods: Mods) -> Vec<Action> {
        vec![]
    }
    /// The press in progress is dropped (a long touch, a canceled touch, a second finger): the
    /// engine has undone its interaction and sends a release after this. By default the tool takes
    /// Escape, as during a drag.
    fn drop_press(&mut self, cx: &ToolContext) -> Vec<Action> {
        self.key(cx, ToolKey::Escape, Mods::default())
    }
    /// Does a press of the tool, let go outside the app's window, sample the color on the screen
    /// there ([`Self::screen_sample`])? The frontend then gives the tool the press only once it is
    /// let go inside the window.
    fn samples_screen(&self) -> bool {
        false
    }
    /// Where a color sampled from the screen goes: the params of `paint.sampleColor` besides the
    /// color. By default it becomes the active fill or stroke of the selection.
    fn screen_sample(&self, _cx: &ToolContext) -> Value {
        json!({})
    }
    fn overlays(&self, _cx: &ToolContext) -> Vec<Overlay> {
        vec![]
    }
    /// Does the tool draw the measured page bounds during a deferred transform?
    fn draws_deferred_square_box(&self) -> bool {
        false
    }
    /// Does the drag in progress ask the host to show the outlines of the art as it was before the
    /// drag, beside the tool's own overlays?
    fn shows_original(&self) -> bool {
        false
    }
    /// Did the last [`Tool::overlays`] leave part of its overlays for later calls (the outline of a
    /// long Blob Brush or Eraser drag, the band of a long smoothing drag outlined again after a
    /// zoom change)? The host then draws again on the next frame, even when the pointer holds still.
    fn overlays_pending(&self) -> bool {
        false
    }
    fn cursor(&self, _cx: &ToolContext, _p: Point, _mods: Mods) -> Cursor {
        Cursor::Arrow
    }
    /// Tool options as JSON (shown by the Control bar / tool options dialog).
    fn options(&self) -> Value {
        Value::Null
    }
    /// The selected mesh points exposed in this tool's options, without encoding them as JSON.
    fn mesh_point_selection(&self) -> Option<&meshedit::MeshPointSelection> {
        None
    }
    /// Mesh point picks held for use or transfer, including picks held without selecting points.
    fn held_mesh_points(&self) -> Option<&meshedit::MeshPointSelection> {
        self.mesh_point_selection()
    }
    /// Replace the picked mesh points after a command renumbered some, during a drag too.
    fn keep_mesh_points(&mut self, _picked: meshedit::MeshPointSelection) {}
    /// Were the held mesh points picked together with the selection (by a marquee or a Lasso loop), so
    /// that Direct Selection moves both? The session hands this over with the points.
    fn mesh_points_join_selection(&self) -> bool {
        false
    }
    /// Take over what [`Tool::mesh_points_join_selection`] said of the points another tool held, after
    /// [`Tool::keep_mesh_points`].
    fn set_mesh_points_join_selection(&mut self, _join: bool) {}
    /// Move the pending selection restoration along with a Type or Eyedropper text range.
    fn replace_text_reselection(&mut self, _before: Option<DrawingSelection>) -> Option<DrawingSelection> {
        None
    }
    /// Whether the text being edited is point type the tool made, which is discarded when it is
    /// empty at the end of the edit.
    fn edits_new_type(&self) -> bool {
        false
    }
    /// Take the point type being edited as type the tool made ([`Self::edits_new_type`]), or as type
    /// that stays when it is empty.
    fn set_new_type(&mut self, _new_type: bool) {}

    fn set_option(&mut self, _key: &str, _value: &Value) {}
    /// Set an option with the current document and selection.
    fn set_option_on(&mut self, key: &str, value: &Value, _drawing: Option<(&Document, &Selection)>) {
        self.set_option(key, value);
    }
    /// Whether [`Self::set_option`] takes `value` for option `key` as it is: an error names an
    /// option the tool doesn't have, a value of the wrong type or a number out of range
    /// (`tool.setOption` checks every option it is given with this before it sets any). A tool
    /// without options takes none.
    fn check_option(&self, key: &str, _value: &Value) -> Result<(), String> {
        Err(option_check::unknown(key))
    }
    /// Whether [`Self::set_option`] takes all of `values`, set together in one call: by default
    /// each one checked on its own with [`Self::check_option`].
    fn check_options(&self, values: &serde_json::Map<String, Value>) -> Result<(), String> {
        values.iter().try_for_each(|(k, v)| self.check_option(k, v))
    }
    /// Is an interaction in progress (drag, open pen path)?
    fn busy(&self) -> bool {
        false
    }
    /// Whether a drag that turns the selection (the Rotate tool's) turns only its bounding box. `None` while no such
    /// drag runs, or when the selection has no box that can turn on its own (a ruler guide).
    fn rotating_box_only(&self) -> Option<bool> {
        None
    }
    /// Is the pointer loaded with text from a port, with no press placing it? The tool is
    /// [`Self::busy`] then, and commands still run.
    fn holds_loaded_text(&self) -> bool {
        false
    }
    /// Can releasing the held press edit the document?
    fn edits_on_release(&self) -> bool {
        true
    }
    /// Is a drag moving, scaling or rotating the selection (the canvas then hides the bounding box,
    /// so only the art is seen going with the pointer, except during a handle resize, and during a
    /// move with General › Show Bounding Box While Moving and Drawing on)?
    fn transforming(&self) -> bool {
        false
    }
    /// Is the transforming drag a resize by a bounding-box handle? The canvas then keeps drawing
    /// the bounding box at the changing bounds.
    fn resizing(&self) -> bool {
        false
    }
    /// Is the transforming drag a move of the selection (an Alt-drag copy included)? With General ›
    /// Show Bounding Box While Moving and Drawing on, the canvas then draws the bounding box where
    /// the drag has moved the selection.
    fn moving(&self) -> bool {
        false
    }
    /// Is a drag drawing a new shape that the tool shows the bounding box of once drawn? With
    /// General › Show Bounding Box While Moving and Drawing on, the canvas then draws the box around
    /// the shape as it is drawn.
    fn drawing_boxed(&self) -> bool {
        false
    }
    /// Does the tool take `key` now, ahead of the command shortcuts bound to it (the Gradient tool
    /// with a stop selected takes Delete and the arrows)?
    fn claims_key(&self, _cx: &ToolContext, _key: ToolKey) -> bool {
        false
    }
    /// [`Self::claims_key`] for a press with `mods` held. By default the modifiers do not matter;
    /// a tool that takes a key only without modifiers leaves the modified presses to the shortcuts.
    fn claims_key_with(&self, cx: &ToolContext, key: ToolKey, _mods: Mods) -> bool {
        self.claims_key(cx, key)
    }
    /// The on or off state of a toggle the tool can change with `key` now.
    fn key_toggle_state(&self, _cx: &ToolContext, _key: ToolKey) -> Option<bool> {
        None
    }
    /// Has the tool started something that Escape ends while no button is pressed (a path being
    /// drawn, the Blend tool's first pick)? That Escape ends nothing else, such as isolation mode or
    /// a rotated view.
    fn ends_on_escape(&self, _cx: &ToolContext) -> bool {
        false
    }
    /// The point a path the tool is drawing goes on from, and the direction the path arrives there
    /// in (none for a path of one point), while the tool draws one: the Quick Pen toolbar sits
    /// beside it.
    fn drawing_end(&self, _cx: &ToolContext) -> Option<(Point, Option<Vec2>)> {
        None
    }
    /// The end of an open path that the tool is drawing on from. The tools that reverse a path to go
    /// on from its first anchor (the Pen, Smart Pen and Quick Pen) return none: they always go on
    /// from the last anchor of the selected path.
    fn continued_end(&self, _cx: &ToolContext) -> Option<ContinuedEnd> {
        None
    }
    /// The outline of the tool's brush tip while its center is at the pointer. The canvas shows it
    /// as part of the pointer, so the tool does not also draw it in [`Self::overlays`].
    fn pointer_ring(&self, _cx: &ToolContext) -> Option<TipRing> {
        None
    }
    /// The circle of the tool's brush while the tool shows one about the pointer. The canvas shows
    /// it round the tool's own cursor as part of the pointer, and draws it itself for a finger or
    /// a window with no painted pointer, so the tool does not also draw it in [`Self::overlays`].
    /// Only the cursors the canvas knows as those of a tool with a brush take it (`takes_circle` in
    /// the egui app).
    fn pointer_circle(&self, _cx: &ToolContext) -> Option<BrushCircle> {
        None
    }
    /// Does the tool want typed text (Type tool editing)? Single-key shortcuts are suppressed.
    fn wants_text(&self) -> bool {
        false
    }
    /// The tool a one-shot pick for a gradient stop, a freeform point or the active fill or stroke
    /// switches back to after its click (the Eyedropper armed by the Gradient panel's or the Fill and
    /// Stroke popover's eyedropper); None when no such pick is armed.
    fn returns_to(&self) -> Option<&str> {
        None
    }
    /// Typed text: for the tool's editor ([`Self::wants_text`]), or for its open value box
    /// ([`Self::value_box_open`]), which takes only the characters a value can hold.
    fn text_input(&mut self, _cx: &ToolContext, _s: &str) -> Vec<Action> {
        vec![]
    }
    /// The text [`Self::text_input`] would insert for `s` now, such as a document's own quote for a
    /// straight one; `None` when it would insert nothing.
    fn text_as_inserted(&self, _cx: &ToolContext, _s: &str) -> Option<String> {
        None
    }
    /// Is the tool's on-canvas value box ([`value_box::ValueBox`]) open? Digits, Backspace and Tab
    /// then go to it, ahead of the shortcuts, while every other key keeps its meaning.
    fn value_box_open(&self) -> bool {
        false
    }
    /// Would the open value box take a character of `text`?
    fn value_box_takes(&self, _text: &str) -> bool {
        false
    }
    /// Select All, or the emptying half of Cut, in the open value box's active value
    /// ([`value_box::ValueEdit`]). Returns whether the box changed; with the box closed nothing
    /// changes.
    fn value_box_edit(&mut self, _cx: &ToolContext, _edit: value_box::ValueEdit) -> bool {
        false
    }
    /// IME composition (marked text) for the tool that wants text: `text` replaces the previous
    /// marked text (or the selection); an empty `text` ends the composition. `active_chars` is the
    /// clause being converted, in characters of `text`. The committed result arrives through
    /// [`Tool::text_input`].
    fn ime_preedit(&mut self, _cx: &ToolContext, _text: &str, _active_chars: Option<std::ops::Range<usize>>) -> Vec<Action> {
        vec![]
    }
    /// An input method replaces text around its composition: delete `before` and `after` units
    /// (bytes or characters, per [`SurroundingUnit`]) around the selection or pre-edit, in the
    /// same typing session as the commit that follows. The selection/pre-edit itself is preserved
    /// (the following commit replaces it), its direction is kept, and a unit count ending inside a
    /// UTF-8 scalar leaves that scalar whole.
    fn ime_delete_surrounding(&mut self, _cx: &ToolContext, _before: usize, _after: usize, _unit: SurroundingUnit) -> Vec<Action> {
        vec![]
    }
    /// Stable IME owner data for the tool's current edit target: `(document uid, target id,
    /// replacement epoch)`. The owner survives ordinary edits and caret moves; the replacement
    /// epoch changes when the same target is started afresh (a new edit session).
    fn ime_target(&self, _cx: &ToolContext) -> Option<(u64, u64, u64)> {
        None
    }
    /// Is uncommitted IME text being shown? Keys, shortcuts and Undo wait while it is.
    fn composing(&self) -> bool {
        false
    }
    /// Where the IME candidate window goes: the caret line (top, bottom) in document space.
    fn ime_caret(&self, _cx: &ToolContext) -> Option<(Point, Point)> {
        None
    }
    fn notify(&mut self, _cx: &ToolContext, _what: &str) {}
    /// A command the tool ran returned an object ID.
    fn drew(&mut self, _cx: &ToolContext, _id: NodeId) {}
    /// The pointer stopped hovering for the tool while it holds no press: it left the canvas (for a
    /// panel or out of the window), went under a floating panel, menu, popup or dialog, or a press
    /// started panning, zooming or turning the view. Drop what shows only for the hover (the
    /// Selection tool's Distance Guides).
    fn hover_ended(&mut self, _cx: &ToolContext) {}
    /// Whether what the tool shows for the hover depends on what lies under a still pointer: then
    /// the canvas hovers it again where the pointer is when the view, the document or the
    /// selection changes (the Selection tool while Alt shows Distance Guides).
    fn wants_rehover(&self) -> bool {
        false
    }
    /// The object a click at `p` with `mods` would act on, which the canvas outlines while the
    /// pointer is there: the Eyedropper's source and the object whose anchor, center or path a
    /// transform, drawing or Dimension tool's click snaps to or the Scissors cut, as Smart Guides ›
    /// Object Highlighting says, and the type a Type tool would edit or the path it would set type in
    /// or along, whatever it says.
    /// A snapping tool answers from its last snap, which can come from a hover, a press, or a
    /// dragged reference point. None when a click there acts on no object, or the tool does not name one.
    fn hover_object(&self, _cx: &ToolContext, _p: Point, _mods: Mods) -> Option<HoverTarget> {
        None
    }
    /// Does a press at `p` with Cmd/Ctrl and `mods` held stay with the tool, instead of going to
    /// the selection tool the session lends for Cmd/Ctrl? Direct Selection keeps a press on a shown
    /// direction handle, where Cmd/Ctrl mirrors or scales the opposite handle.
    fn keeps_cmd_press(&self, _cx: &ToolContext, _p: Point, _mods: Mods) -> bool {
        false
    }
    /// What the Info panel shows for the tool as it is now: the drag in progress (a move of the
    /// selection, a gradient vector, a handle the Pen pulls out, a Scale, Rotate, Reflect or Shear
    /// tool drag), or the Paintbrush's brush. None for a tool with nothing of its own to show.
    fn readout(&self, _cx: &ToolContext) -> Option<Readout> {
        None
    }
    /// Called when the user switches away (finish pending work).
    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        vec![]
    }
    /// The tool, already active, is chosen again (its toolbar button, its shortcut, `tool.select`).
    /// Most tools keep their state; the Blend tool finishes the blend it is adding to, and the Pen
    /// ends the path it is drawing.
    fn chosen_again(&mut self, _cx: &ToolContext) -> Vec<Action> {
        vec![]
    }
    /// A command from outside the tool ran (a menu, a panel, an agent): finish work it ended (the
    /// Type tool stops editing text the command took out of the selection).
    fn after_command(&mut self, _cx: &ToolContext) -> Vec<Action> {
        vec![]
    }
    /// Does the tool hold points that it names by number, which a command from outside it can change
    /// ([`Self::after_command`])? Direct Selection holds the points it picked on a blend's spine, and the point or
    /// segment of a spine it pressed or drags.
    fn holds_numbered_points(&self) -> bool {
        false
    }
    /// Whether a command from outside the tool must commit the tool's open interaction before it
    /// runs, as its own undo step, and let go of the held input that kept it open. The Gradient
    /// tool holds a click that joined freeform points in an interaction until the next press or
    /// double-click shows whether it opens the point's colour popover; an outside command must
    /// keep the join.
    fn take_held_interaction_commit(&mut self) -> bool {
        false
    }
    /// The undo history moved outside the tool (an edit, Undo or Redo the tool did not make), or
    /// another document became active. The Blend tool drops its first pick and stops adding to the
    /// blend it just made.
    fn history_moved(&mut self) {}
    /// The meshes and envelopes whose points the drag under way names by index, from its press on.
    /// Points that only move along with the selection count once the drag has begun. The session ends the drag when a command from outside the tool adds or removes their lines.
    fn dragged_meshes(&self) -> Vec<NodeId> {
        vec![]
    }
    /// The blend whose spine points or segments the drag under way names by index, once it has begun. The session
    /// ends the drag when a command from outside the tool numbers them anew.
    fn dragged_spine(&self) -> Option<NodeId> {
        None
    }
    /// The paths, and the type on a path, whose anchors or segments the drag under way names by index,
    /// once it has begun. Include paths whose selected anchors or segments the drag moves. The session
    /// ends the drag when a command from outside the tool numbers them anew.
    fn dragged_paths(&self) -> Vec<NodeId> {
        vec![]
    }
    /// The paths, the type on a path and the blends (for their spines) whose points or segments the press under way
    /// names by index, while its drag has not begun. When an edit from outside the tool numbers them anew, the
    /// session drops the press ([`Self::drop_press`]) before the tool gets its next drag or release.
    fn pressed_art(&self) -> Vec<NodeId> {
        vec![]
    }
    /// The anchors of other paths that move with the direct-selected ones and the shapes selected whole when an
    /// arrow key nudges them, and the curves that bend with a picked one, as the `with` of `object.nudge`.
    fn nudged_along(&self, _cx: &ToolContext) -> Vec<Value> {
        vec![]
    }
    /// The picked mesh points that an arrow key moves with the rest of the selection, instead of their whole
    /// meshes, as the `meshPoints` of `object.nudge`.
    fn nudged_mesh_points(&self, _cx: &ToolContext) -> Vec<Value> {
        vec![]
    }
    /// A press on the canvas went to a view tool, the borrowed selection tool, or the Plane
    /// Switching Widget. The Live Paint Bucket counts it among the clicks a triple-click compares.
    fn press_elsewhere(&mut self) {}
    /// Time passes (`dt` seconds since the last tick, whether or not the pointer moved): tools
    /// that keep working while the brush holds still (Twirl, Pucker, Bloat) act on it while the
    /// pointer button is held, and a tool that counts time with no button held (the Gradient
    /// tool's joined click) acts on it then too. The host supplies the time, so tests and agents
    /// drive it exactly.
    fn tick(&mut self, _cx: &ToolContext, _dt: f64) -> Vec<Action> {
        vec![]
    }
    /// Does the tool want [`Tool::tick`]s now (the host keeps time only then)?
    fn wants_ticks(&self) -> bool {
        false
    }
    /// Does the tool count time with no pointer button held ([`Tool::tick`]), so that the host
    /// ticks it also when the canvas did not start the press? Only the Gradient tool's waiting
    /// joined click does; a stroke a control request started gets no time from a hold on the canvas.
    fn wants_ticks_without_press(&self) -> bool {
        false
    }
    /// Does the tool build a stroke from the drag's samples (the Pencil and the other freehand
    /// tools)? The host then hands it every position the pointer passed between two frames, not
    /// only the last, so a fast stroke keeps its curve. Every other tool gets one drag a frame, so
    /// one whose drag preview is costly (moving a large selection, Free Distort, the Width tool)
    /// doesn't redo it for each sample.
    fn wants_samples(&self) -> bool {
        false
    }
    /// Does a stroke the tool draws now vary with an airbrush pen's finger wheel (a brush or tip
    /// with Stylus Wheel variation)? A host that has to open a tablet interface of its own to read
    /// the wheel opens it only while this is so.
    fn reads_wheel(&self, _cx: &ToolContext) -> bool {
        false
    }
    /// Does a stroke the tool draws now take anything a pen reports besides its place: its pressure,
    /// tilt, bearing, rotation or finger wheel? A host that has to open a tablet interface of its own
    /// to read a pen opens it only while this is so.
    fn reads_pen(&self) -> bool {
        false
    }
    /// Is the tool waiting for work it runs on another thread (the planar map of a large selection
    /// for the Shape Builder and the Live Paint Bucket, a Shape Builder merge of one)? It
    /// highlights nothing under the pointer until a map is done. While this holds, the desktop app
    /// calls [`Tool::poll`] each frame, and hosts without frames call it with `wait` after each
    /// pointer event.
    fn waiting(&self) -> bool {
        false
    }
    /// Is the tool computing an edit on another thread, which [`Tool::poll`] applies once it is
    /// done (a Shape Builder merge of a large selection)?
    fn editing(&self) -> bool {
        false
    }
    /// Checks on the work [`Tool::waiting`] reports, waiting for it to finish with `wait`. Once a
    /// map is done, the tool shows the highlight under the pointer where it last moved; once an
    /// edit is done, the actions returned apply it.
    fn poll(&mut self, _cx: &ToolContext, _wait: bool) -> Vec<Action> {
        vec![]
    }
    /// Waits for the edit [`Tool::editing`] reports and returns the actions that apply it, before
    /// a command runs on the document; none when the document's revision or the selection changed
    /// since the gesture.
    fn finish_edit(&mut self, _cx: &ToolContext) -> Vec<Action> {
        vec![]
    }
    /// Drops the edit [`Tool::editing`] reports without applying it (Escape), and tells whether
    /// there was one to drop. A tool that cannot drop its edit returns false.
    fn cancel_edit(&mut self) -> bool {
        false
    }
    /// The Shape Builder's planar map of the selection, with the outline edges, and the gap it
    /// closes, when the tool has one. `shapeBuilder.merge` uses it in place of a map of its own
    /// when the map's inputs are the merge's inputs.
    fn shape_builder_map(&self) -> Option<(std::sync::Arc<builder::BuilderMap>, f64)> {
        None
    }
    /// The inputs of [`Tool::shape_builder_map`] with the art they were read from.
    /// `shapeBuilder.merge` uses them in place of reading the same art again
    /// ([`builder::ReadArt::leaves_in`]).
    fn shape_builder_art(&self) -> Option<builder::ReadArt> {
        None
    }
    /// The Shape Builder merge the tool computed on another thread for its last gesture, which
    /// `shapeBuilder.merge` takes when it would compute the same ([`builder::PreparedMerge`]).
    fn shape_builder_merge(&self) -> Option<std::sync::Arc<builder::PreparedMerge>> {
        None
    }
}

/// Create a tool by id. Unknown or not-yet-implemented tools fall back to a no-op tool that keeps the id.
pub fn create(id: &str) -> Box<dyn Tool> {
    match id {
        "selection" => Box::new(select::SelectionTool::default()),
        select_by_path::ID => Box::new(select_by_path::SelectByPathTool::default()),
        "directSelection" => Box::new(direct::DirectSelectionTool::new(false)),
        "groupSelection" => Box::new(direct::DirectSelectionTool::new(true)),
        shared::ID => Box::new(direct::DirectSelectionTool::shared_points()),
        "pen" => Box::new(pen::PenTool::default()),
        "dimension" => Box::new(dimension::DimensionTool::default()),
        connector::ID => Box::new(connector::ConnectorTool::default()),
        "type" | "areaType" | "typeOnPath" | "verticalType" | "verticalAreaType" | "verticalTypeOnPath" => Box::new(text::TypeTool::new(id)),
        "rectangle" | "roundedRectangle" | "ellipse" | "polygon" | "star" | "lineSegment" => Box::new(shape::ShapeTool::new(id)),
        circle::ID => Box::new(circle::CircleTool::default()),
        curvature_circle::ID => Box::new(curvature_circle::CurvatureCircleTool::default()),
        quickpen::ID => Box::new(quickpen::QuickPenTool::default()),
        // Not in the toolbar: `file.place.queue` loads it.
        "place" => Box::new(place::PlaceTool::default()),
        // Not in the toolbar: `type.fitTextToPath` loads it.
        fit_text::ID => Box::new(fit_text::FitTextTool::default()),
        three_point_arc::ID => Box::new(three_point_arc::ThreePointArcTool::default()),
        other => symbolism::create(other)
            .or_else(|| builder::create(other))
            .or_else(|| draw2::create(other))
            .or_else(|| xform::create(other))
            .or_else(|| meshblend::create(other))
            .or_else(|| distort::create(other))
            .or_else(|| extra::create(other))
            .or_else(|| slice::create(other))
            .or_else(|| printtiling::create(other))
            .or_else(|| cropimage::create(other))
            .or_else(|| cut::create(other))
            .or_else(|| intertwine::create(other))
            .or_else(|| repeater::create(other))
            .or_else(|| objects_on_path::create(other))
            .or_else(|| touchtype::create(other))
            .or_else(|| addons::create(other))
            .or_else(|| plugin_tool::create(other))
            .unwrap_or_else(|| Box::new(NoopTool(tool_info(other).map(|t| t.id).unwrap_or("selection")))),
    }
}

/// Placeholder for tools whose behaviour hasn't landed yet (selecting them still works).
pub struct NoopTool(&'static str);

impl Tool for NoopTool {
    fn id(&self) -> &'static str {
        self.0
    }
    fn pointer(&mut self, _cx: &ToolContext, _ev: &PointerEvent) -> Vec<Action> {
        vec![]
    }
}

/// The most samples a drawn stroke (freehand, Liquify) keeps: later drags add nothing to it.
pub(crate) const MAX_STROKE_SAMPLES: usize = 100_000;

/// Samples up to which every drag previews the whole stroke; past it, a drag previews it every
/// `n / PREVIEW_ALL_UNTIL` samples. Each preview carries every sample so far, so previewing at
/// every sample cost the square of the stroke's length (a gesture of many drags sent at once
/// spent seconds); this way it is about `PREVIEW_ALL_UNTIL` per sample.
pub(crate) const PREVIEW_ALL_UNTIL: usize = 1000;

/// Whether a drag that made the stroke `n` samples long previews it ([`PREVIEW_ALL_UNTIL`]).
pub(crate) fn previews_at(n: usize) -> bool {
    n <= PREVIEW_ALL_UNTIL || n.is_multiple_of(n / PREVIEW_ALL_UNTIL)
}

/// The selection before drawing and the subpaths its point and segment picks refer to.
#[derive(Clone, Debug, PartialEq)]
pub struct DrawingSelection {
    selection: Selection,
    subpaths: Vec<(NodeId, Vec<SubPath>)>,
}

impl DrawingSelection {
    /// `selection`, with the subpaths its picks refer to in `doc`.
    pub fn new(doc: &Document, selection: Selection) -> Self {
        let ids: BTreeSet<_> =
            selection.anchors.keys().chain(selection.segments.keys()).copied().chain(selection.key_anchor.map(|(id, _)| id)).collect();
        let subpaths = ids.into_iter().filter_map(|id| Some((id, doc.node(id)?.path_data()?.subpaths.clone()))).collect();
        Self { selection, subpaths }
    }

    /// Return the saved selection with picks cleared on paths whose subpaths changed or disappeared.
    pub fn into_selection(self, doc: &Document) -> Selection {
        let mut selection = self.selection;
        for (id, subpaths) in self.subpaths {
            if doc.node(id).and_then(|n| n.path_data()).is_none_or(|path| path.subpaths != subpaths) {
                selection.select_path_whole(id);
            }
        }
        selection
    }
}

/// With Select Newly Drawn Objects off ([`ToolContext::select_new_art`]), the action that selects
/// `before` again once the tool has finished `made`, the new object it drew ([`Action::Reselect`]).
/// Keep the current selection if the preference is on or it includes another object, a type path,
/// a segment, an anchor other than `tool_anchor` on `made`, or a guide or Layers target absent from `before`.
pub(crate) fn reselect_after_drawing(cx: &ToolContext, before: DrawingSelection, made: NodeId, tool_anchor: Option<AnchorRef>) -> Option<Action> {
    if cx.select_new_art
        || cx.selection.objects != [made]
        || cx.selection.is_type_paths()
        || !cx.selection.segments.is_empty()
        || cx.selection.anchors.iter().any(|(&id, anchors)| anchors.iter().any(|&anchor| id != made || Some(anchor) != tool_anchor))
        || cx.selection.guides.iter().any(|id| !before.selection.guides.contains(id))
        || cx.selection.target.is_some_and(|id| before.selection.target != Some(id))
    {
        return None;
    }
    Some(Action::Reselect(Box::new(before)))
}

pub(crate) fn json_ids(ids: &[NodeId]) -> Value {
    Value::Array(ids.iter().map(|i| Value::from(i.0)).collect())
}

#[cfg(test)]
pub(crate) mod testutil {
    use super::*;
    use craft_geom::shapes;
    use vectorcraft_doc::{Appearance, Node};

    pub fn doc_with_rect() -> (Document, NodeId) {
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let id = d.alloc_id();
        d.insert(Some(l), 0, Node::path(id, shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), Appearance::default_art())).unwrap();
        (d, id)
    }

    /// A closed triangle through (100, 100), (200, 130) and (140, 200), whose box is
    /// [`doc_with_rect`]'s: its sides lie at 16.70°, 130.60° and 248.20° from the page's right
    /// (y down), so a turn of -16.70°, -40.60° or -68.20° (or that plus a multiple of 90°) puts one
    /// level.
    pub fn doc_with_tilted_triangle() -> (Document, NodeId) {
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let id = d.alloc_id();
        let corners = [Point::new(100.0, 100.0), Point::new(200.0, 130.0), Point::new(140.0, 200.0)];
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&corners, true));
        d.insert(Some(l), 0, Node::path(id, path, Appearance::default_art())).unwrap();
        (d, id)
    }

    /// Adds `path` to `d`'s first layer, on top, as a guide object (a path made into a guide).
    pub fn add_guide_object(d: &mut Document, path: craft_geom::PathData) -> NodeId {
        let (l, id) = (d.layers[0].id, d.alloc_id());
        let mut n = Node::path(id, path, Appearance::default_art());
        if let vectorcraft_doc::NodeKind::Path { guide, .. } = &mut n.kind {
            *guide = true;
        }
        d.insert(Some(l), usize::MAX, n).unwrap();
        id
    }

    /// What `t` draws in the color of the Smart Guides, in order.
    pub fn drawn_smart_guides(t: &dyn Tool, cx: &ToolContext) -> Vec<Overlay> {
        let guide = |o: &Overlay| match o {
            Overlay::Path { color, .. }
            | Overlay::SharedPath { color, .. }
            | Overlay::Line { color, .. }
            | Overlay::Anchor { color, .. }
            | Overlay::CurvePoint { color, .. }
            | Overlay::Handle { color, .. }
            | Overlay::Label { color, .. }
            | Overlay::Distance { color, .. }
            | Overlay::GridSnapGuide { color, .. } => *color == cx.smart_guide_color,
            _ => false,
        };
        t.overlays(cx).into_iter().filter(guide).collect()
    }

    /// `c` with the guides hidden (View → Hide Guides).
    pub fn guides_hidden<'a>(c: &ToolContext<'a>) -> ToolContext<'a> {
        ToolContext { guides_pickable: false, guides_visible: false, ..*c }
    }

    /// Puts `key`, centered on (100, 100), in a blend on top of `d`'s first layer, aligned to a
    /// spine that leaves the first key to the right and comes down to `key`, which turns `key` a
    /// quarter turn about its center. Returns the transform from where the key is stored to where
    /// it is drawn.
    pub fn add_turned_blend_key(d: &mut Document, key: Node) -> craft_geom::Affine {
        use std::sync::Arc;
        use vectorcraft_doc::{BlendOrientation, BlendSpacing, BlendSpec, NodeKind};
        let (l, blend, first, key_id) = (d.layers[0].id, d.alloc_id(), d.alloc_id(), key.id);
        let first = Node::path(first, shapes::rectangle(Rect::new(-210.0, -110.0, -190.0, -90.0)), Appearance::default_art());
        let spine = craft_geom::SubPath::polyline(&[Point::new(-200.0, -100.0), Point::new(100.0, -100.0), Point::new(100.0, 100.0)], false);
        let spec = BlendSpec {
            spacing: BlendSpacing::Steps(1),
            orientation: BlendOrientation::AlignToPath,
            spine: Some(craft_geom::PathData::single(spine)),
            key_anchors: vec![0, 2],
            ..Default::default()
        };
        let keys = vec![Arc::new(first), Arc::new(key)];
        d.insert(Some(l), usize::MAX, Node::new(blend, NodeKind::Blend { children: keys, spec: Box::new(spec) })).unwrap();
        let m = vectorcraft_doc::hit::drawn_transform(d, key_id);
        assert!((m * Point::new(130.0, 100.0)).distance(Point::new(100.0, 130.0)) < 1e-6, "a quarter turn about (100, 100)");
        m
    }

    /// A group as a blend key drawn a quarter turn from where it is stored ([`add_turned_blend_key`]):
    /// a one-patch gradient mesh at (70, 90)–(130, 110) and `count` paths, each a line across it from
    /// x = 70 to x = 130 and a lone anchor at x = 80, the first of them at y = 90. A stored point
    /// (x, y) is drawn at (200 - y, x). Returns the document, the group, the paths and the mesh.
    pub fn doc_with_turned_rows(count: u32) -> (Document, NodeId, Vec<NodeId>, NodeId) {
        use std::sync::Arc;
        let mut d = Document::new(500.0, 500.0);
        let (group, mesh) = (d.alloc_id(), d.alloc_id());
        let rows: Vec<NodeId> = (0..count).map(|_| d.alloc_id()).collect();
        let grid = vectorcraft_doc::live::GradientMesh::from_surface(1, 1, &|u, v| Point::new(70.0 + 60.0 * u, 90.0 + 20.0 * v), &|_, _| {
            vectorcraft_color::Color::WHITE
        });
        let mut art = vec![Arc::new(Node::new(mesh, vectorcraft_doc::NodeKind::Mesh(grid)))];
        art.extend(rows.iter().zip(0..).map(|(&id, i)| {
            let y = 90.0 + 20.0 * f64::from(i) / f64::from(count);
            let part = |xs: &[f64]| craft_geom::SubPath::polyline(&xs.iter().map(|&x| Point::new(x, y)).collect::<Vec<_>>(), false);
            let path = craft_geom::PathData { subpaths: vec![part(&[70.0, 130.0]), part(&[80.0])] };
            Arc::new(Node::path(id, path, Appearance::default_art()))
        }));
        add_turned_blend_key(&mut d, Node::group(group, art));
        (d, group, rows, mesh)
    }

    /// Adds to `d`'s first layer, on top, page 1 of file `path` linked as a placed document, in the
    /// box `r`; returns its id. Its file is never read.
    pub fn add_linked_page(d: &mut Document, r: Rect, path: &str) -> NodeId {
        let placed = vectorcraft_doc::PlacedDocument {
            link: vectorcraft_doc::LinkInfo { page: Some(1), ..vectorcraft_doc::LinkInfo::new(path) },
            key: "linked-page".into(),
            bounding: false,
            page_box: Default::default(),
            width: r.width(),
            height: r.height(),
            xf: craft_geom::Affine::translate((r.x0, r.y0)),
            placement: Default::default(),
        };
        let l = d.layers[0].id;
        let id = d.alloc_id();
        d.insert(Some(l), usize::MAX, Node::new(id, vectorcraft_doc::NodeKind::PlacedDocument(Box::new(placed)))).unwrap();
        id
    }

    /// #8531: 21 polygons of 1000 sides at (40, 30)–(80, 70), 21,000 anchors (more than the
    /// snap targets gather), drawn first, and over them a rectangle (200, 100)–(400, 300): the
    /// document and the rectangle.
    pub fn doc_with_rect_over_many_anchors() -> (Document, NodeId) {
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        for i in 0..21 {
            let id = d.alloc_id();
            d.insert(Some(l), i, Node::path(id, shapes::polygon(Point::new(60.0, 50.0), 20.0, 1000, 0.0), Appearance::default_art())).unwrap();
        }
        let id = d.alloc_id();
        d.insert(Some(l), 21, Node::path(id, shapes::rectangle(Rect::new(200.0, 100.0, 400.0, 300.0)), Appearance::default_art())).unwrap();
        (d, id)
    }

    /// A live 100 × 100 rectangle at (100, 100)–(200, 200) with no paint: its centre point
    /// (Attributes › Show Center) is at (150, 150), and a press in the middle of it hits no art.
    pub fn doc_with_live_rect() -> (Document, NodeId) {
        use vectorcraft_doc::{LiveShape, NodeKind};
        let shape = LiveShape::Rectangle {
            w: 100.0,
            h: 100.0,
            radii: [0.0; 4],
            kinds: Default::default(),
            radii_relative: false,
            xf: craft_geom::Affine::translate((100.0, 100.0)),
        };
        let mut d = Document::new(500.0, 500.0);
        let (l, id) = (d.layers[0].id, d.alloc_id());
        let mut n = Node::path(id, shape.to_path(), Appearance::default());
        if let NodeKind::Path { live: slot, .. } = &mut n.kind {
            *slot = Some(Box::new(shape));
        }
        d.insert(Some(l), 0, n).unwrap();
        (d, id)
    }

    /// A live three-sided polygon drawn about (200, 200) with radius 60, first vertex straight up:
    /// its vertices are at (200, 140) and (200 ± 51.96, 230), so its bounding box's centre is
    /// (200, 185), 15 pt above the point the polygon was drawn about.
    pub fn doc_with_live_triangle() -> (Document, NodeId) {
        use vectorcraft_doc::{LiveShape, NodeKind};
        let shape = LiveShape::Polygon {
            radius: 60.0,
            sides: 3,
            xf: craft_geom::Affine::translate((200.0, 200.0)),
            radii: vec![],
            kinds: vec![],
            radii_relative: false,
        };
        let mut d = Document::new(500.0, 500.0);
        let (l, id) = (d.layers[0].id, d.alloc_id());
        let mut n = Node::path(id, shape.to_path(), Appearance::default_art());
        if let NodeKind::Path { live: slot, .. } = &mut n.kind {
            *slot = Some(Box::new(shape));
        }
        d.insert(Some(l), 0, n).unwrap();
        (d, id)
    }

    /// [`doc_with_rect`] plus a clip group: a filled 200 × 200 square (350, 350)–(550, 550)
    /// clipped to an unpainted rectangle (400, 400)–(500, 500), so the art lies over the mask's
    /// edges. The group, the clipping path and the art.
    pub fn doc_with_masked_square() -> (Document, NodeId, NodeId, NodeId) {
        let (mut d, _) = doc_with_rect();
        let l = d.layers[0].id;
        let (g, clip, art) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
        let mut path = Node::path(clip, shapes::rectangle(Rect::new(400.0, 400.0, 500.0, 500.0)), Default::default());
        if let vectorcraft_doc::NodeKind::Path { clipping, .. } = &mut path.kind {
            *clipping = true;
        }
        let picture = Node::path(art, shapes::rectangle(Rect::new(350.0, 350.0, 550.0, 550.0)), Appearance::default_art());
        let group =
            Node::new(g, vectorcraft_doc::NodeKind::Group { children: vec![std::sync::Arc::new(path), std::sync::Arc::new(picture)], clip: true });
        d.insert(Some(l), 1, group).unwrap();
        (d, g, clip, art)
    }

    /// A clip group whose clipping path is a large letter O, over a filled path. `art` makes that path
    /// from a point in the middle of the letter's hole and one on its left stroke. Returns the document,
    /// the group, the path and the two points.
    pub fn doc_masked_by_a_letter(art: impl Fn(Point, Point) -> craft_geom::PathData) -> (Document, NodeId, NodeId, [Point; 2]) {
        use craft_geom::Shape as _;
        use vectorcraft_doc::{CharStyle, NodeKind, TextObject};

        let mut d = Document::new(500.0, 500.0);
        let style = CharStyle { size: 200.0, ..Default::default() };
        let letter = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(100.0, 300.0), "O", style))));
        let (outline, rule) = vectorcraft_effects::clip_outline(&letter).expect("the letter has an outline");
        let r = outline.bounding_box();
        let (hole, ink) = (r.center(), Point::new(r.x0 + 0.02 * r.width(), r.center().y));
        let outline = craft_geom::PathData::from_bezpath(&outline);
        assert_eq!([hole, ink].map(|p| crate::builder::path_contains(&outline, rule, p)), [false, true], "the letter is a ring in {r:?}");
        let path = Node::path(d.alloc_id(), art(hole, ink), Appearance::default_art());
        let id = path.id;
        let mut group = Node::group(d.alloc_id(), vec![std::sync::Arc::new(letter), std::sync::Arc::new(path)]);
        let group_id = group.id;
        group.set_clips(true);
        d.insert(Some(d.layers[0].id), 0, group).unwrap();
        (d, group_id, id, [hole, ink])
    }

    /// A document with the rectangle of [`doc_with_rect`] and a clip group whose clipping path,
    /// (400, 400)–(500, 500), has a live effect that moves the region it clips to 100 pt right
    /// (registered with [`vectorcraft_doc::hit::set_clip_region`]), over art at (420, 420)–(480, 480),
    /// inside the clipping path's own shape and outside the moved region: the document, the clip
    /// group and the art.
    pub fn doc_with_moved_clip_region() -> (Document, NodeId, NodeId) {
        fn moved(clip: &Node) -> Option<Option<(craft_geom::BezPath, craft_geom::FillRule)>> {
            let mut moves = false;
            clip.walk(&mut |n| moves |= n.appearance.effects.iter().any(|e| e.visible && e.id == "test.move"));
            if !moves {
                return vectorcraft_effects::reshaped_clip_outline(clip);
            }
            Some(vectorcraft_doc::hit::clip_regions(clip).into_iter().next().map(|(mut bp, rule)| {
                bp.apply_affine(craft_geom::Affine::translate((100.0, 0.0)));
                (bp, rule)
            }))
        }
        vectorcraft_doc::hit::set_clip_region(moved);
        let (mut d, _) = doc_with_rect();
        let l = d.layers[0].id;
        let (g, clip, art) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
        let mut path = Node::path(clip, shapes::rectangle(Rect::new(400.0, 400.0, 500.0, 500.0)), Default::default());
        path.appearance.effects.push(vectorcraft_doc::Effect { id: "test.move".into(), params: serde_json::json!({}), visible: true });
        let picture = Node::path(art, shapes::rectangle(Rect::new(420.0, 420.0, 480.0, 480.0)), Appearance::default_art());
        let group =
            Node::new(g, vectorcraft_doc::NodeKind::Group { children: vec![std::sync::Arc::new(path), std::sync::Arc::new(picture)], clip: true });
        d.insert(Some(l), 1, group).unwrap();
        (d, g, art)
    }

    /// A clip made from a wide outlined stroke, with a diagonal edge entirely inside its inner lobe.
    pub fn doc_with_stroke_lobe_clip() -> (Document, Point, Point) {
        use vectorcraft_effects::stroke::trim_key;

        let (mut doc, group, art) = doc_with_moved_clip_region();
        vectorcraft_doc::hit::set_live_art(|_, n| vectorcraft_doc::live::expand_live(n), trim_key);
        let mask = doc.node(group).unwrap().children().unwrap()[0].id;
        let center = Point::new(450.0, 450.0);
        let mut arc = craft_geom::BezPath::new();
        arc.move_to(center + (30.0, 0.0));
        kurbo::Arc::new(center, (30.0, 30.0), 0.0, 1.5 * std::f64::consts::PI, 0.0).to_cubic_beziers(0.01, |a, b, c| arc.curve_to(a, b, c));
        let mut clip = Node::path(mask, craft_geom::PathData::from_bezpath(&arc), Appearance::default());
        clip.appearance.effects.push(vectorcraft_doc::Effect {
            id: "path.outlineStroke".into(),
            params: serde_json::json!({"width": 150}),
            visible: true,
        });
        *doc.node_mut(mask).unwrap() = clip;
        let (a, b) = (center + (8.0, -21.0), center + (24.0, -13.0));
        let mut edge = craft_geom::BezPath::new();
        edge.move_to(a);
        edge.line_to(b);
        let paint = Appearance::basic(vectorcraft_color::Paint::None, vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), 1.0);
        *doc.node_mut(art).unwrap() = Node::path(art, craft_geom::PathData::from_bezpath(&edge), paint);
        (doc, a, b)
    }

    /// A new layer of `d`, above the others, with the unpainted rectangle `mask` as its clipping
    /// mask and `art` clipped by it: the layer and the clipping mask.
    pub fn add_masked_layer(d: &mut Document, mask: Rect, art: Node) -> (NodeId, NodeId) {
        let l = d.add_layer(Some("Masked"));
        let clip = d.alloc_id();
        let mut path = Node::path(clip, shapes::rectangle(mask), Default::default());
        if let vectorcraft_doc::NodeKind::Path { clipping, .. } = &mut path.kind {
            *clipping = true;
        }
        d.insert(Some(l), 0, path).unwrap();
        d.insert(Some(l), 1, art).unwrap();
        d.node_mut(l).unwrap().set_clips(true);
        (l, clip)
    }

    /// A layer clipped to (250, 250)–(360, 400), its mask's right edge through 120 × 40 area type
    /// at (300, 300): the type, and a point on it just inside the mask's edge, within the
    /// selection tolerance, where the selection tools take the mask.
    pub fn doc_with_type_on_a_layer_masks_edge() -> (Document, NodeId, Point) {
        let (mut d, _) = doc_with_rect();
        let id = d.alloc_id();
        let mut t = vectorcraft_doc::TextObject::point(Point::new(300.0, 300.0), "Some words", Default::default());
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 120.0, 40.0)) };
        add_masked_layer(&mut d, Rect::new(250.0, 250.0, 360.0, 400.0), Node::new(id, vectorcraft_doc::NodeKind::Text(Box::new(t))));
        (d, id, Point::new(358.5, 320.0))
    }

    /// [`doc_with_rect`] plus 120 × 40 area type at (300, 300).
    pub fn doc_with_area_type() -> (Document, NodeId) {
        let (mut d, _) = doc_with_rect();
        let l = d.layers[0].id;
        let id = d.alloc_id();
        let mut t = vectorcraft_doc::TextObject::point(Point::new(300.0, 300.0), "Some words", Default::default());
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 120.0, 40.0)) };
        d.insert(Some(l), 1, Node::new(id, vectorcraft_doc::NodeKind::Text(Box::new(t)))).unwrap();
        (d, id)
    }

    /// [`doc_with_rect`] plus type on a 300 pt path from (100, 300) to the right, from 20 % on.
    pub fn doc_with_path_type() -> (Document, NodeId) {
        let (mut d, _) = doc_with_rect();
        let l = d.layers[0].id;
        let id = d.alloc_id();
        let mut t = vectorcraft_doc::TextObject::point(Point::ZERO, "Path type", Default::default());
        let path = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_vec(vec![
            craft_geom::PathEl::MoveTo(Point::new(100.0, 300.0)),
            craft_geom::PathEl::LineTo(Point::new(400.0, 300.0)),
        ]));
        t.kind = vectorcraft_doc::TextKind::OnPath { path, start: 0.2, end: None };
        d.insert(Some(l), 1, Node::new(id, vectorcraft_doc::NodeKind::Text(Box::new(t)))).unwrap();
        (d, id)
    }

    /// [`doc_with_rect`] plus a Shaper Group of two source squares (x from 0 to 100 and from 50 to
    /// 150, y from 300 to 400) whose visible face is the first square: the document, the group, its
    /// source shapes and the face.
    pub fn doc_with_shaper_group() -> (Document, NodeId, NodeId, NodeId) {
        use std::sync::Arc;
        let (mut d, _) = doc_with_rect();
        let l = d.layers[0].id;
        let square = |x: f64| shapes::rectangle(Rect::new(x, 300.0, x + 100.0, 400.0));
        let a = Node::path(d.alloc_id(), square(0.0), Appearance::default_art());
        let b = Node::path(d.alloc_id(), square(50.0), Appearance::default_art());
        let mut sources = Node::group(d.alloc_id(), vec![Arc::new(a), Arc::new(b)]);
        sources.name = Some(vectorcraft_doc::shaper::SOURCES.into());
        sources.opacity = 0.0;
        let mut face = Node::path(d.alloc_id(), square(0.0), Appearance::default_art());
        face.name = Some(format!("{}0", vectorcraft_doc::shaper::FILL_PREFIX));
        let (sources_id, face_id) = (sources.id, face.id);
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(sources), Arc::new(face)]);
        group.extras_mut().shaper = Some(Box::default());
        let group_id = group.id;
        d.insert(Some(l), 1, group).unwrap();
        (d, group_id, sources_id, face_id)
    }

    pub fn paint() -> PaintDefaults {
        PaintDefaults::default()
    }

    /// With the Selection tool, a widget pressed at `at` and dragged to `q`, then released at `r`, is
    /// dragged to `r` before the drag ends: the release keeps what a drag to `r` shows. Switching
    /// tools during the drag cancels it, and the release after it commits nothing.
    pub fn check_widget_release_and_tool_switch(cx: &ToolContext, at: Point, q: Point, r: Point) {
        let pressed = || {
            let mut t = crate::select::SelectionTool::default();
            t.pointer(cx, &PointerEvent::new(PointerKind::Down, at.x, at.y));
            assert!(!t.pointer(cx, &PointerEvent::new(PointerKind::Drag, q.x, q.y)).is_empty(), "the drag to {q:?} changes the widget");
            t
        };
        let mut want = pressed().pointer(cx, &PointerEvent::new(PointerKind::Drag, r.x, r.y));
        assert!(!want.is_empty(), "the drag to {r:?} changes the widget");
        want.push(Action::Commit);
        assert_eq!(pressed().pointer(cx, &PointerEvent::new(PointerKind::Up, r.x, r.y)), want, "released at {r:?}");
        let mut t = pressed();
        assert_eq!(t.deactivate(cx), vec![Action::Cancel], "a tool switch cancels the drag");
        assert!(!t.busy() && !t.transforming());
        assert!(t.pointer(cx, &PointerEvent::new(PointerKind::Up, q.x, q.y)).is_empty(), "the release commits nothing");
    }

    /// An 800 × 600 window on a view at 100% turned `deg` degrees clockwise (Rotate View): at 90°
    /// one pixel right on screen is one point up the page.
    pub fn turned_view(deg: f64) -> Option<ScreenFrame> {
        let (sn, cs) = deg.to_radians().sin_cos();
        Some(ScreenFrame { origin: Point::ORIGIN, right: Vec2::new(cs, -sn), down: Vec2::new(sn, cs), size: (800.0, 600.0), bars: (0.0, 0.0) })
    }

    /// Where the measurement label `t` shows is.
    fn measure_label(t: &dyn Tool, c: &ToolContext) -> Option<Point> {
        t.overlays(c).iter().find_map(|o| if let Overlay::Measure { p, .. } = o { Some(*p) } else { None })
    }

    /// `drive` uses a tool in the view it is given and returns it with the point its measurement label
    /// belongs to: the label shows right of and below that point on screen, by the same amount in views
    /// turned 90° and 180° as in one that is not turned.
    pub fn check_label_beside_point(what: &str, c: &ToolContext, drive: impl Fn(&ToolContext) -> (Box<dyn Tool>, Point)) {
        let offset = |deg: f64| {
            let c = ToolContext { screen: turned_view(deg), ..*c };
            let (t, at) = drive(&c);
            crate::select::screen_offset(&c, measure_label(&*t, &c).unwrap_or_else(|| panic!("{what} at {deg}: no label")) - at)
        };
        let straight = offset(0.0);
        assert!(straight.0 > 0.0 && straight.1 > 0.0, "{what}: {straight:?}");
        for deg in [90.0, 180.0] {
            let turned = offset(deg);
            assert!((turned.0 - straight.0).abs() < 0.01 && (turned.1 - straight.1).abs() < 0.01, "{what} at {deg}: {turned:?}, not {straight:?}");
        }
    }

    /// `drive` uses a tool in the view it is given; the measurement label it shows for `r` is right of
    /// and below every corner of `r` on screen, in views turned 90° and 180° too.
    pub fn check_label_beside_box(what: &str, c: &ToolContext, r: Rect, drive: impl Fn(&ToolContext) -> Box<dyn Tool>) {
        for deg in [0.0, 90.0, 180.0] {
            let c = ToolContext { screen: turned_view(deg), ..*c };
            let label = measure_label(&*drive(&c), &c).unwrap_or_else(|| panic!("{what} at {deg}: no label"));
            for corner in [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)] {
                let (x, y) = crate::select::screen_offset(&c, label - corner);
                assert!(x > 0.0 && y > 0.0, "{what} at {deg}: {label:?} is ({x}, {y}) from {corner:?}");
            }
        }
    }

    pub fn cx<'a>(d: &'a Document, s: &'a Selection, p: &'a PaintDefaults) -> ToolContext<'a> {
        ToolContext {
            doc: d,
            ruler_origin: d.ruler_origin_for(0),
            ruler_ticks: None,
            revision: (0, 0),
            undo_step: 0,
            step_undone: None,
            deferred_text_preview: false,
            selection: s,
            cancel_selection: None,
            fit_bounds: None,
            zoom: 1.0,
            marquee_mode: MarqueeMode::Touching,
            new_art_basic: true,
            isolation: None,
            paint: p,
            outline: false,
            show_artboards: true,
            show_transparency_grid: false,
            mask_view: false,
            smart_guides: true,
            snap_size_reference: None,
            snap_to_slices: false,
            guides_pickable: true,
            guides_visible: true,
            allow_snapping: true,
            hide_templates: false,
            snap_to_grid: false,
            force_snap_to_grid: true,
            prefer_snap_targets_over_grid: false,
            show_bbox: true,
            snap_to_pixel: false,
            pixel_snap: crate::PixelSnap::default(),
            snap_to_point: true,
            snap_tangent: true,
            snap_perpendicular: true,
            snap_to_glyph: false,
            glyph_snap: GlyphSnap::default(),
            corner_widgets: true,
            edges: true,
            shape_widgets: true,
            radial_repeat_center: false,
            fill_active: true,
            gradient_stop: None,
            tool_paints: false,
            appearance_item: None,
            constrain_angle: 0.0,
            keyboard_increment: 1.0,
            freeform_point: None,
            freeform_point_mark: None,
            freeform_point_added: false,
            freeform_point_removed: false,
            raster_sample: 1,
            preview_bounds: false,
            transform_key_object_each: false,
            scale_strokes: false,
            scale_symbol_art_strokes: false,
            glyph_bounds: false,
            square_box: false,
            deferred_box: None,
            preview_memo: None,
            unit: Unit::Points,
            bare_numbers_are_points: true,
            stroke_unit: Unit::Points,
            paste_plain_text: false,
            typed_from_keyboard: false,
            slices_hidden: false,
            slices_locked: false,
            auto_add_delete: true,
            ease_arc_ends: false,
            select_new_art: true,
            select_width_edited_paths: false,
            width_start_arrow: false,
            selection_tolerance: 3.0,
            anchor_size: 3,
            theme_handle_side: DEFAULT_THEME_HANDLE_SIDE,
            path_only: false,
            painted_live_art_only: false,
            unfilled_interiors: false,
            type_path_only: false,
            double_click_isolate: true,
            double_click_adds_anchor: false,
            paintbrush_click_dot: false,
            select_behind: true,
            behind_armed: false,
            highlight_anchors: true,
            highlight_nearest_scissors_cut: false,
            snap_tolerance: 2.0,
            handles_multiple: true,
            cmd_drag_scales_handles: false,
            arrow_keys_move_handles: false,
            alt_drag_keeps_copy: false,
            // The engine has shown each preview a tool asked for, copies included.
            copy_shown: true,
            reflect_drag_draws_axis: false,
            corner_widget_max_angle: 177.0,
            move_locked_with_artboard: false,
            pen_rubber_band: true,
            curvature_rubber_band: true,
            placeholder_text: false,
            new_type_attrs: None,
            typed_lists: true,
            smart_guide_color: guides::MAGENTA,
            alignment_guides: true,
            anchor_path_labels: true,
            measurement_labels: true,
            measure_curve_normal_divisions: addons::measure_inspect::DIVISIONS,
            transform_tools_guides: true,
            spacing_guides: true,
            drawing_spacing_guides: false,
            distance_guides: true,
            rotation_angle_ticks: false,
            rotation_ctrl_axis_lock: false,
            rotation_tick_step: rotation_step::DEFAULT_TICK,
            rotation_shift_step: rotation_step::DEFAULT_SHIFT,
            rotation_level_guides: false,
            snap_to_last_location: false,
            snap_moved_nearest: true,
            snap_moved_tangent: true,
            snap_scope: Default::default(),
            snapping_tolerance: 4.0,
            construction_angles: guides::construction_angles(guides::DEFAULT_CONSTRUCTION_ANGLES),
            type_path_angle_ticks: false,
            screen: None,
            plane_widget: Some(Default::default()),
            plane_targets: distort::perspective::widget::PlaneTargets::ALL,
            global_edit: &[],
            interaction_doc: None,
            interaction_base: None,
        }
    }

    /// Held for reading by tests that count the layouts the Type tool keeps, and for writing by
    /// tests that change what layout reads (fonts, hyphenation exceptions): tests run in parallel,
    /// and a count must not include a refresh another test caused.
    static LAYOUT_INPUTS: std::sync::RwLock<()> = std::sync::RwLock::new(());

    /// Catalogs the installed fonts, then also holds back the font changes other tests make without
    /// [`changing_layout_inputs`] (a system font loaded for a character no loaded font covers, a
    /// rescan) until it is dropped.
    pub fn steady_layout_inputs() -> (std::sync::RwLockReadGuard<'static, ()>, vectorcraft_text::test_fonts::SteadyFonts) {
        let inputs = LAYOUT_INPUTS.read().unwrap_or_else(|e| e.into_inner());
        (inputs, vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global()))
    }

    pub fn changing_layout_inputs() -> std::sync::RwLockWriteGuard<'static, ()> {
        LAYOUT_INPUTS.write().unwrap_or_else(|e| e.into_inner())
    }

    thread_local! {
        /// What [`hold_outside_inputs`] holds on this thread.
        pub static HELD_OUTSIDE_INPUTS: std::cell::Cell<Option<(u64, u64)>> = const { std::cell::Cell::new(None) };
    }

    /// Lets the outside inputs of this thread's measurements change again once dropped.
    pub struct HeldOutsideInputs(());

    impl Drop for HeldOutsideInputs {
        fn drop(&mut self) {
            HELD_OUTSIDE_INPUTS.set(None);
        }
    }

    /// Holds [`crate::select::outside_inputs`] as they are on this thread, for tests that count what
    /// a [`crate::select::PreviewMemo`] keeps: tests run in parallel, and a font change or a placed
    /// file read in another one must not drop it.
    pub fn hold_outside_inputs() -> HeldOutsideInputs {
        HELD_OUTSIDE_INPUTS.set(Some(crate::select::outside_inputs()));
        HeldOutsideInputs(())
    }
}

#[cfg(test)]
mod label_place_tests;

#[cfg(test)]
mod widget_order_tests;

#[cfg(test)]
mod cursor_tests {
    use super::testutil::{cx, doc_with_rect, paint};
    use super::*;

    fn cursor_at(id: &str, d: &Document, p: Point) -> Cursor {
        let (s, paint) = (Selection::default(), paint());
        create(id).cursor(&cx(d, &s, &paint), p, Mods::default())
    }

    /// Each of these tools has a cursor of its own, and Use Precise Cursors turns it into the crosshair.
    #[test]
    fn drawing_tools_show_their_own_cursor() {
        let (d, rect) = doc_with_rect();
        let away = Point::new(400.0, 400.0);
        // The Smooth tool shows its own cursor only with a selected path (Not Allowed without one).
        let mut selected = Selection::default();
        selected.set([rect]);
        let paint = paint();
        let cursor_of = |id: &str| match id {
            "smooth" => create(id).cursor(&cx(&d, &selected, &paint), away, Mods::default()),
            _ => cursor_at(id, &d, away),
        };
        for (id, c) in [
            ("lasso", Cursor::Lasso),
            (addons::enclosing_lasso::ID, Cursor::Lasso),
            (addons::polygonal_lasso::ID, Cursor::Lasso),
            ("magicWand", Cursor::MagicWand),
            ("paintbrush", Cursor::Paintbrush),
            ("blobBrush", Cursor::BlobBrush),
            ("eraser", Cursor::Eraser),
            ("smooth", Cursor::Smooth),
            ("pathEraser", Cursor::PathEraser),
            ("join", Cursor::Join),
            ("knife", Cursor::Knife),
            (addons::trim::ID, Cursor::Knife),
            ("shaper", Cursor::Shaper),
            ("livePaintBucket", Cursor::LivePaintBucket),
            ("measure", Cursor::Measure),
            ("printTiling", Cursor::PrintTiling),
            ("symbolSprayer", Cursor::SymbolSprayer),
            ("symbolShifter", Cursor::SymbolShifter),
            ("symbolScruncher", Cursor::SymbolScruncher),
            ("symbolSizer", Cursor::SymbolSizer),
            ("symbolSpinner", Cursor::SymbolSpinner),
            ("symbolStainer", Cursor::SymbolStainer),
            ("symbolScreener", Cursor::SymbolScreener),
            ("symbolStyler", Cursor::SymbolStyler),
            ("mesh", Cursor::MeshAdd),
            ("lineSegment", Cursor::LineSegment),
            ("arc", Cursor::Arc),
            (three_point_arc::ID, Cursor::ThreePointArc),
            ("spiral", Cursor::Spiral),
            ("rectangularGrid", Cursor::RectangularGrid),
            ("polarGrid", Cursor::PolarGrid),
        ] {
            assert_eq!(cursor_of(id), c, "{id}");
            assert_eq!(c.precise(), Cursor::Crosshair, "{id}");
        }
        // Away from a selected path the Pencil shows its new-path cursor, drawn with a star.
        assert_eq!(cursor_at("pencil", &d, away), Cursor::PencilNew);
        // Its badged cursors too: Use Precise Cursors shows the plain crosshair.
        for c in [Cursor::PencilNew, Cursor::PencilClose, Cursor::PencilStraight, Cursor::PencilContinue, Cursor::PaintbrushClose] {
            assert_eq!(c.precise(), Cursor::Crosshair, "{c:?}");
        }
        assert_eq!(Cursor::Pencil.precise(), Cursor::Crosshair);
        // The Objects on Path tool over a path it can attach to: a badged crosshair otherwise.
        assert_eq!(Cursor::ObjectsOnPath.precise(), Cursor::Crosshair);
    }

    #[test]
    fn the_vertical_type_tools_show_the_turned_i_beam() {
        let (d, _) = doc_with_rect();
        let away = Point::new(400.0, 400.0);
        for id in ["verticalType", "verticalAreaType", "verticalTypeOnPath"] {
            assert_eq!(cursor_at(id, &d, away), Cursor::TypeVertical, "{id}");
        }
        assert_eq!(cursor_at("type", &d, away), Cursor::Text);
    }

    #[test]
    fn the_scissors_say_whether_a_click_cuts() {
        let (d, _) = doc_with_rect();
        assert_eq!(cursor_at("scissors", &d, Point::new(100.0, 150.0)), Cursor::Scissors, "over a segment");
        assert_eq!(cursor_at("scissors", &d, Point::new(400.0, 400.0)), Cursor::ScissorsNotAllowed, "away from paths");
        // An open path cannot be cut at its end, so its end shows the not-allowed cursor.
        let mut d = d;
        let line = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_vec(vec![
            craft_geom::PathEl::MoveTo(Point::new(300.0, 300.0)),
            craft_geom::PathEl::LineTo(Point::new(400.0, 300.0)),
        ]));
        let id = d.alloc_id();
        d.insert(Some(d.layers[0].id), 1, vectorcraft_doc::Node::path(id, line, vectorcraft_doc::Appearance::default_art())).unwrap();
        assert_eq!(cursor_at("scissors", &d, Point::new(300.0, 300.0)), Cursor::ScissorsNotAllowed, "an open path's end");
        assert_eq!(cursor_at("scissors", &d, Point::new(350.0, 300.0)), Cursor::Scissors, "inside an open path");
        assert_eq!(Cursor::ScissorsNotAllowed.precise(), Cursor::ScissorsNotAllowed, "nothing to aim at");
    }
}
