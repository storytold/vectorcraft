//! Tabs panel: tab-stop alignment, X position (Y in vertical type; a position typed there for a
//! paragraph with no stops adds a stop at it), leader and "align on", and the
//! framework's text ruler numbered in the General unit, on which a click adds a stop, dragging moves
//! one and dragging it off the ruler deletes it. Ctrl-dragging a stop (Command on macOS) moves all the
//! stops by the same distance. A stop lands on the ruler's step, or free with Alt held. While a stop is
//! dragged, the canvas draws a guide through the selected text where the stop would land.

use std::collections::HashSet;
use std::sync::Arc;

use craft::behavior::{CancelReason, EditEvent, EditEvents, GestureId, PointerButton};
use craft::keymap::CommandRef;
use craft::text::ui::DocUnit;
use craft::text::ui::ruler::{RulerItem, RulerValues, TabAlign as RulerAlign, TabLeader, TabStop as RulerStop, TextRuler};
use craft::theme::variant::Tone;
use craft::ui::buttons::{Button, ToggleButton};
use craft::ui::canvas::CanvasSpace;
use craft::ui::canvas_controls::{SmartGuides, SmartLine};
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout::RowAlign;
use craft::ui::layout_components::Row;
use craft::ui::menu::PanelRow;
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::runtime::commands::{CommandState, CommandStates};
use craft::ui::runtime::env::Label;
use craft::ui::text::{NumberField, TextField};
use craft_geom::{Point, Vec2};
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, ParaStyle, Selection, TabAlign, TabStop, TextKind, TextObject};
use vectorcraft_engine::cmd::type_selection::TYPE_SELECTION;

use super::Live;
use crate::VectorcraftApp;
use crate::canvas::rulers::{general_lengths, unit_kind};
use crate::edits::{apply_number_event, removed_preview_may_commit};

/// Each alignment button's symbol. The interface fonts have a glyph for every character of these.
const ALIGNS: [(TabAlign, &str); 4] = [(TabAlign::Left, "⇥"), (TabAlign::Center, "↔"), (TabAlign::Right, "⇤"), (TabAlign::Decimal, ".⇥")];

/// The name of alignment `a`'s button: its tool tip and what screen readers call it. A line of
/// vertical type runs from top to bottom, so in vertical type a Left stop is named Top-Justified
/// and a Right stop is named Bottom-Justified.
pub(crate) fn align_name(a: TabAlign, vertical: bool) -> &'static str {
    match (a, vertical) {
        (TabAlign::Left, false) => tl!("Left-Justified Tab"),
        (TabAlign::Left, true) => tl!("Top-Justified Tab"),
        (TabAlign::Center, _) => tl!("Center-Justified Tab"),
        (TabAlign::Right, false) => tl!("Right-Justified Tab"),
        (TabAlign::Right, true) => tl!("Bottom-Justified Tab"),
        (TabAlign::Decimal, _) => tl!("Decimal-Justified Tab"),
    }
}

fn align_id(a: TabAlign) -> &'static str {
    match a {
        TabAlign::Left => "left",
        TabAlign::Center => "center",
        TabAlign::Right => "right",
        TabAlign::Decimal => "decimal",
    }
}

/// The panel body's margin and the ruler's own inset: the ruler's 0 is this far right of the panel.
const RULER_LEFT: f32 = 10.0 + 4.0;

/// The largest stop position `text.tabs.set` takes, in points.
const MAX_STOP: f64 = 100_000.0;

/// The salt of the ruler's id: the panel's own pass and the canvas's stop guide name the same ruler by it
/// (`TextRuler::dragging`).
pub(crate) const RULER_ID: &str = "tabs-ruler";

const CLEAR_ALL: &str = "ui.tabs.clearAll";
const DELETE_TAB: &str = "ui.tabs.deleteTab";
const REPEAT_TAB: &str = "ui.tabs.repeatTab";
const COMMANDS: [&str; 3] = [CLEAR_ALL, DELETE_TAB, REPEAT_TAB];

/// What the panel remembers between frames: the stop the fields show, the marker picked on the ruler
/// (it takes the fields over while it is set), the alignment a new stop takes and the text the panel
/// was last placed above.
#[derive(Clone, Debug, Default)]
pub(crate) struct TabsPanel {
    /// The picked stop, clamped to the paragraph's last stop where it is read ([`Self::stop_for`]).
    pub(crate) stop: usize,
    /// The committed X pick recovered for one paragraph.
    recovered_pick: Option<PositionPick>,
    /// The paragraph of the recovered pick that set [`Self::stop`]; `None` for an index picked in any other way.
    stop_recovered_in: Option<StopParagraph>,
    /// The paragraph that lost all its stops after its recovered pick set [`Self::stop`]. Its first stop is picked in
    /// place of that index, which other text keeps. With the number of paragraphs its text had then: another number
    /// means that the paragraph can have another index, which ends this ([`retire_replaced_pick`]).
    stop_cleared_in: Option<(StopParagraph, usize)>,
    /// The indent marker picked on the ruler; the fields show and edit it in place of the stop.
    marker: Option<RulerItem>,
    /// The alignment the buttons show while no stop is picked, and the one a new stop takes.
    align: TabAlign,
    /// The document and text Position Panel Above Text last sized the ruler for.
    above: Option<(u64, NodeId)>,
    /// The numeric position field's active preview.
    edit: Option<PositionEdit>,
    /// Changes when another edit ends the field's preview.
    ended_edits: u64,
    /// The ruler drag that is running.
    drag: Option<RulerDragStart>,
    /// Selects a fresh ruler id when the old ruler may still hold a gesture.
    restart_ruler: bool,
}

/// Where a ruler drag began: the paragraph the panel showed ([`edited_paragraph`]), the ruler's
/// values then, the command targets, and whether the drag moves all stops together.
#[derive(Clone, Debug)]
struct RulerDragStart {
    /// The runtime gesture that owns this pending edit.
    id: GestureId,
    target: egui::IdSalt,
    values: RulerValues,
    indents: Vec<(u64, usize)>,
    stops: StopTargets,
    move_all: bool,
    /// The latest value the ruler proposes during the drag.
    proposed: Option<RulerValues>,
}

/// The frames or the Type tool range that a stop edit reaches.
#[derive(Clone, Debug, PartialEq, Eq)]
enum StopTargets {
    Frames(Vec<NodeId>),
    Range(NodeId, usize, usize),
}

/// What a stop edit reaches now: the Type tool's frame and range, the story after Select All, or
/// the selected stories with the Selection tool ([`apply`]).
fn stop_targets(app: &VectorcraftApp) -> StopTargets {
    match super::character::text_editing_shown(app) {
        Some((id, start, end)) => super::character::text_story(app).map_or(StopTargets::Range(id, start, end), StopTargets::Frames),
        None => StopTargets::Frames(super::character::selected_stories(app)),
    }
}

/// Discards an unapplied ruler drag when its component's gesture is removed.
pub(crate) fn end_removed_ruler_drag(app: &mut VectorcraftApp, removed: &[GestureId]) {
    if app.ui.tabs_panel.drag.as_ref().is_some_and(|drag| removed.contains(&drag.id)) {
        app.ui.tabs_panel.drag = None;
    }
}

impl TabsPanel {
    /// Read the recovered pick only on the paragraph and stop list that own it.
    fn stop_for(&self, target: StopTarget, stops: &[TabStop]) -> usize {
        let stop = if self.stop_cleared_in.is_some_and(|(paragraph, _)| paragraph == target.paragraph) { 0 } else { self.stop };
        self.recovered_pick.as_ref().filter(|pick| pick.matches(target, stops)).map_or(stop.min(stops.len().saturating_sub(1)), |pick| pick.at)
    }

    fn select_stop(&mut self, target: StopTarget, at: usize) {
        self.recovered_pick.take_if(|pick| pick.target.paragraph == target.paragraph);
        self.stop = at;
        self.stop_recovered_in = None;
        self.stop_cleared_in = None;
    }

    /// Drop the recovered pick. When its paragraph lost all its stops (`cleared_among`, the number of paragraphs of its
    /// text), the pick there goes back to the first stop until another one is picked, so stops made again do not
    /// inherit the index that the recovered pick set. In a list that replaced the stops the index is from then on one
    /// like any other.
    fn retire_recovered_pick(&mut self, cleared_among: Option<usize>) {
        let Some(pick) = self.recovered_pick.take() else { return };
        let set_the_index = self.stop_recovered_in.take().filter(|paragraph| *paragraph == pick.target.paragraph);
        if let Some(cleared) = set_the_index.zip(cleared_among) {
            self.stop_cleared_in = Some(cleared);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IndentMarker {
    Upper,
    Lower,
}

#[derive(Clone, Debug)]
struct IndentTarget {
    id: u64,
    start: usize,
    /// The left indent as laid out: the paragraph's own plus its list level's ([`Self::level`]).
    left: f64,
    first_line: f64,
    /// How much further in the paragraph's list level sets it than its own left indent.
    level: f64,
}

fn indent_target(id: NodeId, text: &TextObject, i: usize, start: usize) -> IndentTarget {
    let para = text.para_at(i);
    let left = para.laid_out_left_indent();
    IndentTarget { id: id.0, start, left, first_line: para.first_line_indent, level: left - para.left_indent }
}

fn append_indent_targets(node: &Node, range: std::ops::Range<usize>, targets: &mut Vec<IndentTarget>) {
    let NodeKind::Text(text) = &node.kind else { return };
    let plain = text.plain_text();
    let mut starts = vec![0];
    starts.extend(plain.bytes().enumerate().filter_map(|(i, c)| (c == b'\n').then_some(i + 1)));
    targets.extend(range.filter_map(|i| Some(indent_target(node.id, text, i, *starts.get(i)?))));
}

/// One target for each paragraph of `story` (its frames in thread order), in story order. Where
/// one frame ends and the next begins, the last paragraph of the one and the first of the next are
/// pieces of one story paragraph: a paragraph that runs on into the next frame, or an empty piece
/// after a frame's last paragraph break. Such a paragraph is targeted once, by its last piece with
/// text, the piece whose style the story keeps when it flows again. An empty paragraph takes its
/// style from its last piece when the story flows again, so it is targeted by that piece. Locked and
/// hidden frames are targeted like the others.
fn append_story_targets(doc: &Document, story: &[NodeId], targets: &mut Vec<IndentTarget>) {
    /// The part of a story paragraph in one frame: paragraph `index` there, starting at byte `start`.
    struct Piece<'a> {
        id: NodeId,
        text: &'a TextObject,
        index: usize,
        start: usize,
        has_text: bool,
    }
    // Each story paragraph's pieces, in thread order.
    let mut paragraphs: Vec<Vec<Piece<'_>>> = vec![];
    for frame in story.iter().filter_map(|id| doc.node(*id)) {
        let NodeKind::Text(text) = &frame.kind else { continue };
        let plain = text.plain_text();
        let mut start = 0;
        for (index, part) in plain.split('\n').enumerate() {
            let piece = Piece { id: frame.id, text, index, start, has_text: !part.is_empty() };
            start += part.len() + 1;
            match paragraphs.last_mut() {
                Some(last) if index == 0 => last.push(piece),
                _ => paragraphs.push(vec![piece]),
            }
        }
    }
    for pieces in &paragraphs {
        let pick = pieces.iter().rev().find(|p| p.has_text).or_else(|| pieces.last());
        if let Some(p) = pick {
            targets.push(indent_target(p.id, p.text, p.index, p.start));
        }
    }
}

/// Paragraphs touched by the Type selection (every paragraph of the story after Select All in
/// threaded text), or all paragraphs of selected text objects. A selected frame of a threaded story
/// selects the whole story, its locked and hidden frames included. Each paragraph of a threaded
/// story is listed once, in story order ([`append_story_targets`]).
fn indent_targets(app: &VectorcraftApp, node: &Node) -> Vec<IndentTarget> {
    let Some(st) = app.session.active() else { return vec![] };
    let editing = super::character::text_editing_shown(app).map(|(_, a, b)| (node, a, b));
    indent_targets_in(app, &st.doc, &st.selection, editing)
}

/// [`indent_targets`] in the document a command changes ([`super::character::command_text_doc`]), with `editing`, the
/// Type tool's frame and range in that document.
fn command_indent_targets(app: &VectorcraftApp, editing: Option<(NodeId, usize, usize)>) -> Vec<IndentTarget> {
    let Some(st) = app.session.active() else { return vec![] };
    let doc = super::character::command_text_doc(st);
    let editing = editing.and_then(|(id, a, b)| Some((doc.node(id)?, a, b)));
    indent_targets_in(app, doc, &st.selection, editing)
}

/// [`indent_targets`] in `doc`, for the Type tool's text object and range `editing`, else for the objects of
/// `selection`.
fn indent_targets_in(app: &VectorcraftApp, doc: &Document, selection: &Selection, editing: Option<(&Node, usize, usize)>) -> Vec<IndentTarget> {
    let mut targets = Vec::new();
    if let Some((node, a, b)) = editing {
        if let Some(story) = super::character::text_story(app) {
            append_story_targets(doc, &story, &mut targets);
        } else if let NodeKind::Text(text) = &node.kind {
            append_indent_targets(node, text.paragraphs_in(a, b), &mut targets);
        }
    } else {
        // The selected text objects and the text in selected groups, each once.
        let mut frames = Vec::new();
        let mut taken = HashSet::new();
        for selected in selection.objects.iter().filter_map(|id| doc.node(*id)) {
            selected.walk(&mut |child| {
                if matches!(child.kind, NodeKind::Text(_)) && taken.insert(child.id) {
                    frames.push(child.id);
                }
            });
        }
        let mut done = HashSet::new();
        for id in frames {
            if done.contains(&id) {
                continue;
            }
            let story = doc.story_of(id);
            done.extend(story.iter().copied());
            append_story_targets(doc, &story, &mut targets);
        }
    }
    targets
}

fn marker_position(marker: IndentMarker, para: &ParaStyle) -> f64 {
    match marker {
        IndentMarker::Upper => para.left_indent + para.first_line_indent,
        IndentMarker::Lower => para.left_indent,
    }
}

fn bounded_marker_position(marker: IndentMarker, target: f64, span: f64, targets: &[IndentTarget], both: bool) -> Option<f64> {
    if !target.is_finite() || !span.is_finite() || span < 0.0 || targets.is_empty() {
        return None;
    }
    let (low, high) = match marker {
        IndentMarker::Upper => {
            (targets.iter().map(|p| p.left - 1296.0).fold(0.0_f64, f64::max), targets.iter().map(|p| p.left + 1296.0).fold(span, f64::min))
        }
        // A paragraph's own left indent stays within 0 to 1296 pt, its list level's indent added.
        IndentMarker::Lower if both => (
            targets.iter().map(|p| p.level.max(-p.first_line)).fold(0.0_f64, f64::max),
            targets.iter().map(|p| (span - p.first_line).min(p.level + 1296.0)).fold(span, f64::min),
        ),
        IndentMarker::Lower => (
            targets.iter().map(|p| p.level.max(p.left + p.first_line - 1296.0)).fold(0.0_f64, f64::max),
            targets.iter().map(|p| (p.left + p.first_line + 1296.0).min(p.level + 1296.0)).fold(span, f64::min),
        ),
    };
    (low <= high).then(|| target.clamp(low, high))
}

/// The `text.setFormat` edit that moves an indent marker.
enum IndentEdit {
    /// The indents every paragraph takes.
    Shared(Value),
    /// The marker's place on the ruler, from which `text.setFormat` gives each paragraph indents of its own. An action
    /// that records it puts the marker there in the paragraphs selected when it plays.
    Each {
        /// The undo step's name.
        label: &'static str,
        params: Value,
        /// Whether a paragraph's indents change.
        changes: bool,
    },
}

/// Whether [`IndentEdit::Each`] with `marker` at `target` changes the indents of `p`. An indent stops at 1296 pt either
/// way, as `text.setFormat` keeps it.
fn marker_moves(marker: IndentMarker, target: f64, p: &IndentTarget) -> bool {
    let bound = |v: f64| v.clamp(-1296.0, 1296.0);
    match marker {
        IndentMarker::Upper => p.first_line != bound(target - p.left),
        IndentMarker::Lower => p.left - p.level != bound(target - p.level),
    }
}

/// The edit that puts `marker` at an absolute ruler position, kept in the paragraphs' bounds: one set
/// of indents for them all, or the position where the paragraphs need values of their own.
fn marker_edit(marker: IndentMarker, target: f64, para: &ParaStyle, span: f64, targets: &[IndentTarget], both: bool) -> Option<IndentEdit> {
    let target = bounded_marker_position(marker, target, span, targets, both)?;
    let changes = || targets.iter().any(|p| marker_moves(marker, target, p));
    if marker == IndentMarker::Upper {
        if targets.iter().all(|p| p.left == para.left_indent) {
            return Some(IndentEdit::Shared(json!({"firstLineIndent": target - para.left_indent})));
        }
        let params = json!({"firstLinePosition": target});
        return Some(IndentEdit::Each { label: tl!("First-line Left Indent"), params, changes: changes() });
    }
    // The ruler shows each paragraph's left indent with its list level's added; the paragraph
    // keeps its own.
    let upper = marker_position(IndentMarker::Upper, para);
    let level = targets.first().map(|p| p.level).filter(|l| targets.iter().all(|p| p.level == *l));
    Some(match level {
        Some(level) if both => IndentEdit::Shared(json!({"leftIndent": target - level})),
        Some(level) if targets.iter().all(|p| p.left + p.first_line == upper) => {
            IndentEdit::Shared(json!({"leftIndent": target - level, "firstLineIndent": upper - target}))
        }
        _ => {
            let mut params = json!({"leftIndentPosition": target});
            if both {
                params["moveFirstLine"] = json!(true);
            }
            IndentEdit::Each { label: tl!("Left Indent"), params, changes: changes() }
        }
    })
}

/// Apply an absolute ruler position through one paragraph-format command, so threaded text flows
/// again once. Where the paragraphs need values of their own, it is one undo step with the marker's
/// name, and nothing is run when every paragraph keeps its indents.
fn set_marker(app: &mut VectorcraftApp, marker: IndentMarker, target: f64, para: &ParaStyle, span: f64, targets: &[IndentTarget], both: bool) {
    match marker_edit(marker, target, para, span, targets, both) {
        Some(IndentEdit::Shared(params)) => run_on_targets(app, targets, params),
        Some(IndentEdit::Each { label, params, changes: true }) => run_named_on_targets(app, targets, label, params),
        Some(IndentEdit::Each { changes: false, .. }) | None => {}
    }
}

/// Gives the `text.setFormat` parameters `params` the paragraphs the Paragraph panel acts on while
/// typing, and with the Selection tool every type object of `targets`, so a selected frame of a
/// threaded story sets the whole story ([`indent_targets`]).
fn aim_at_targets(app: &mut VectorcraftApp, targets: &[IndentTarget], params: &mut Value) -> Result<(), String> {
    if super::character::text_editing(app).is_none() {
        let mut seen = HashSet::new();
        params["ids"] = json!(targets.iter().map(|p| p.id).filter(|id| seen.insert(*id)).collect::<Vec<_>>());
        params[TYPE_SELECTION] = json!(true);
    }
    super::paragraph::target_paragraphs(app, params)
}

/// Run one `text.setFormat` with `params` on the paragraphs [`aim_at_targets`] gives it.
fn run_on_targets(app: &mut VectorcraftApp, targets: &[IndentTarget], mut params: Value) {
    if let Err(e) = aim_at_targets(app, targets, &mut params).and_then(|()| app.run("text.setFormat", params)) {
        app.status(e);
    }
}

/// [`run_on_targets`] as one undo step named `label`.
fn run_named_on_targets(app: &mut VectorcraftApp, targets: &[IndentTarget], label: &str, mut params: Value) {
    let ran = aim_at_targets(app, targets, &mut params)
        .and_then(|()| app.run("command.batch", json!({"label": label, "commands": [{"command": "text.setFormat", "params": params}]})));
    if let Err(e) = ran {
        app.status(e);
    }
}

/// The text object, the stops of the active paragraph and the ruler span for panel tests.
#[cfg(test)]
fn current(app: &VectorcraftApp) -> Option<(Node, Vec<TabStop>, f64)> {
    current_para(app).map(|(n, para, span)| (n.as_ref().clone(), para.tabs, span))
}

/// The text object, paragraph attributes and ruler span. The left indent includes the list level's
/// indent ([`ParaStyle::laid_out_left_indent`]). Without the Type tool editing text, the panel
/// shows the first paragraph of the first selected text object, including text in a selected group.
fn current_para(app: &VectorcraftApp) -> Option<(Arc<Node>, ParaStyle, f64)> {
    let st = app.session.active()?;
    let (node, t, para) = stop_paragraph_in(&st.doc, &st.selection, super::character::text_editing_shown(app))?;
    let span = match &t.kind {
        TextKind::Area { frame } => frame.bounds().map_or(360.0, |b| b.width()),
        _ => 360.0,
    };
    let para = t.para_at(para);
    let para = ParaStyle { left_indent: para.laid_out_left_indent(), ..para.clone() };
    // Keep the same selected node as a snapshot even in a document with duplicate ids.
    let snapshot = st.doc.node_arc(node.id).filter(|arc| std::ptr::eq(arc.as_ref(), node)).cloned().unwrap_or_else(|| Arc::new(node.clone()));
    Some((snapshot, para, span.max(72.0)))
}

/// The paragraph addressed by the Type range or object selection in `doc`.
fn stop_paragraph_in<'a>(
    doc: &'a Document,
    selection: &Selection,
    editing: Option<(NodeId, usize, usize)>,
) -> Option<(&'a Node, &'a TextObject, usize)> {
    let node = match editing {
        Some((id, _, _)) => doc.node(id)?,
        None => super::character::first_selected_text_node_in(doc, selection)?,
    };
    let NodeKind::Text(text) = &node.kind else { return None };
    let paragraph = editing.map_or(0, |(_, a, _)| text.paragraphs_in(a, a).start);
    Some((node, text, paragraph))
}

/// The index of the paragraph of text `t` whose stops the panel shows: the paragraph of the Type
/// tool's insertion point, else the first.
fn shown_paragraph(app: &VectorcraftApp, t: &TextObject) -> usize {
    super::character::text_editing_shown(app).map_or(0, |(_, a, _)| t.paragraphs_in(a, a).start)
}

/// The edit target of the panel's fields for text `n`: the active document with how many times
/// File › Revert and Undo or Redo and other rollbacks replaced its content (after which a node id
/// can name another object), the selected objects, the Type tool's range and whether Select All took the threaded
/// story, and the text and paragraph whose stops the panel shows.
/// A value typed in a field is dropped when this changes before it is entered, so it does not set
/// the stops of other text, even text whose stop holds the same values.
fn edited_paragraph(app: &VectorcraftApp, n: &Node) -> egui::IdSalt {
    let para = match &n.kind {
        NodeKind::Text(t) => shown_paragraph(app, t),
        _ => 0,
    };
    let document = app.session.active().map(|st| (st.uid, st.reverts, st.history_restores, st.rollbacks, &st.selection.objects));
    let typed = (super::character::text_editing_shown(app), super::character::text_story(app));
    egui::IdSalt::new((document, typed, n.id, para))
}

/// The edit target of the panel's fields for text `n`: the active document with how many times
/// File › Revert and Undo or Redo and other rollbacks replaced its content (after which a node id
/// can name another object), the selected objects, the Type tool's range and whether Select All took the threaded
/// story, and the text and paragraph whose stops the panel shows.
/// A value typed in a field is dropped when this changes before it is entered, so it does not set
/// the stops of other text, even text whose stop holds the same values.
///
/// The Type tool's range and paragraph are read in the text a preview began with: the X field's own
/// preview can flow threaded text into other frames, which is no change of target.
fn position_paragraph(app: &VectorcraftApp, n: &Node) -> egui::IdSalt {
    let editing = super::character::text_editing_for_preview(app);
    let began = super::character::preview_base(app).and_then(|doc| doc.node(n.id)).unwrap_or(n);
    let para = match (&began.kind, editing) {
        (NodeKind::Text(t), Some((_, caret, _))) => t.paragraphs_in(caret, caret).start,
        _ => 0,
    };
    let document = app.session.active().map(|st| (st.uid, st.reverts, st.history_restores, st.rollbacks, &st.selection.objects));
    let typed = (editing, super::character::text_story(app));
    egui::IdSalt::new((document, typed, n.id, para))
}

/// The ruler's id for the paragraph `edited` ([`edited_paragraph`]): another paragraph gets another
/// ruler, so a drag on the one before ends. The panel also changes the id when it abandons
/// a gesture that may still be running in the ruler.
fn ruler_id(app: &VectorcraftApp, edited: egui::IdSalt) -> egui::Id {
    let id = egui::Id::unique(RULER_ID).with_salt(edited);
    if app.ui.tabs_panel.restart_ruler { id.with("restart") } else { id }
}

/// [`above_text`], then note the active document and text `n`. A floating panel is
/// at least [`crate::panel_docking::PANEL_MIN_WIDTH`] wide, so for narrow text at a low zoom the
/// panel comes out wider than asked; the ruler then draws text `n` at [`screen_scale`] and runs
/// on past the text's width ([`ruler_scale`]).
fn place_above_text(app: &mut VectorcraftApp, n: &Node, span: f64) {
    if above_text(app, n, span).is_some() {
        app.ui.tabs_panel.above = app.session.active().map(|doc| (doc.uid, n.id));
    }
}

/// Text `n`'s bounds on the screen under `view`.
fn on_screen_bounds(view: &craft::behavior::CanvasView, n: &Node) -> Option<egui::Rect> {
    Some(egui::Rect::from_points(&view.quad(n.geometric_bounds()?)))
}

/// Screen points per point of text `n` at the canvas zoom, as [`above_text`] sizes the ruler:
/// across the frame for area type, the zoom for point type.
fn screen_scale(app: &VectorcraftApp, n: &Node, span: f64) -> Option<f64> {
    let view = app.canvas_view()?;
    let per = match &n.kind {
        NodeKind::Text(t) if matches!(t.kind, TextKind::Area { .. }) => f64::from(on_screen_bounds(&view, n)?.width()) / span,
        _ => view.zoom,
    };
    (per.is_finite() && per > 0.0).then_some(per)
}

/// Position Panel Above Text: float the panel just above text `n`, as wide as its ruler needs to
/// put 0 on the text's left edge and its marks at the canvas zoom, so each stop sits over the
/// column it sets (#729). `span`: the ruler's length in the text's points.
fn above_text(app: &mut VectorcraftApp, n: &Node, span: f64) -> Option<()> {
    let view = app.canvas_view()?;
    let on_screen = on_screen_bounds(&view, n)?;
    let per = screen_scale(app, n, span)? as f32;
    let width = span as f32 * per + RULER_LEFT * 2.0;
    let height = crate::panel_docking::floating_height(app, "tabs");
    // Text near the top of the window: the panel goes just below the text when that place is in
    // the window and the panel fits there in the canvas, else at the window's top, so its bar
    // stays where it can be grabbed rather than above the screen.
    let above = on_screen.top() - height - 6.0;
    let below = on_screen.bottom() + 6.0;
    let top = if above >= 0.0 {
        above
    } else if below >= 0.0 && below + height <= view.rect.bottom() {
        below
    } else {
        0.0
    };
    let pos = egui::pos2(on_screen.left() - RULER_LEFT, top);
    crate::panel_docking::place_floating(app, "tabs", pos, width).ok()?;
    Some(())
}

/// Screen points per point of the ruler for a ruler `w` screen points wide over text `node`. After
/// Position Panel Above Text on this text, while the panel floats no wider than the narrowest
/// floating window, a ruler wider than the text is on screen draws the text at its screen scale and
/// runs on past its width. Any other ruler fits the span to its width.
fn ruler_scale(app: &VectorcraftApp, node: &Node, span: f64, w: f32) -> f64 {
    let w = f64::from(w);
    let at = app.session.active().map(|doc| (doc.uid, node.id));
    let narrowest = crate::panel_docking::layout_of(&app.ui)
        .floating
        .iter()
        .find(|f| f.contains("tabs"))
        .is_some_and(|f| f.rect.width() <= crate::panel_docking::PANEL_MIN_WIDTH + 0.5);
    app.ui
        .tabs_panel
        .above
        .filter(|above| Some(*above) == at && narrowest)
        .and_then(|_| screen_scale(app, node, span))
        .filter(|per| span * per + 8.0 < w - 0.5)
        .unwrap_or((w - 8.0) / span)
}

fn stops_json(stops: &[TabStop]) -> Value {
    Value::Array(
        stops
            .iter()
            .map(|s| json!({"position": s.position, "align": align_id(s.align), "leader": s.leader, "alignOn": s.align_on.to_string()}))
            .collect(),
    )
}

/// Run `text.tabs.set` with `stops` on the text the panel acts on: with the Selection tool, every
/// frame of the selected stories ([`super::character::selected_stories`]). Returns false when it
/// fails.
fn apply(app: &mut VectorcraftApp, stops: &[TabStop]) -> bool {
    let Ok(editing) = super::character::text_editing_kept(app) else { return false };
    let panel = &app.ui.tabs_panel;
    let recovered = panel
        .recovered_pick
        .as_ref()
        .filter(|pick| pick.is_committed(app) && pick.is_shown(app))
        .map(|pick| (pick.target.paragraph, pick.at, panel.stop_recovered_in));
    let params = if let Some((id, a, b)) = editing {
        match super::character::text_story(app) {
            // After Select All in threaded text: every paragraph of every frame.
            Some(story) => json!({"stops": stops_json(stops), "ids": story.iter().map(|f| f.0).collect::<Vec<_>>(), TYPE_SELECTION: true}),
            None => json!({"stops": stops_json(stops), "ids": [id.0], "start": a, "end": b, TYPE_SELECTION: true}),
        }
    } else {
        let mut p = json!({"stops": stops_json(stops)});
        super::character::target_selected_stories(app, &mut p);
        p
    };
    if app.run("text.tabs.set", params).is_err() {
        return false;
    }
    if let Some((owner, at, set_the_index_in)) = recovered
        && let Some((target, para)) = current_para(app).map(|(node, para, _)| (shown_stop_target(app, &node), para))
        && target.paragraph == owner
        && !para.tabs.is_empty()
    {
        // Format and Repeat edits replace the list while keeping the pick on this paragraph.
        app.ui.tabs_panel.recovered_pick = Some(PositionPick { at: at.min(para.tabs.len() - 1), target, stops: para.tabs });
        app.ui.tabs_panel.stop_recovered_in = set_the_index_in;
    }
    true
}

/// `stops` with stop `i` moved to `position`, sorted by position, and the index of the first stop
/// within 1e-6 pt of `position`, the stop `text.tabs.set` keeps of those it merges.
fn moved_stops(stops: &[TabStop], i: usize, position: f64) -> Option<(Vec<TabStop>, usize)> {
    let mut moved = stops.to_vec();
    moved.get_mut(i)?.position = position;
    moved.sort_by(|a, b| a.position.total_cmp(&b.position));
    let at = moved.iter().position(|s| (s.position - position).abs() < 1e-6)?;
    Some((moved, at))
}

/// The guide through text `t` for paragraph `para`'s stop at 0 on the ruler, in document space:
/// its two ends and how far it moves per point of stop position. For area type it crosses the frame
/// cell the paragraph starts in, and the ruler's 0 is where the frame lets the paragraph's first
/// line start (the cell's edge inside the inset, or past a wrap object); for point
/// type it crosses the paragraph's lines, and the ruler's 0 is the type's origin. In vertical type
/// it runs across the columns. `None` for type on a path and for a paragraph that does not fit in
/// the frame.
fn guide_axis(t: &TextObject, para: usize) -> Option<(Point, Point, Vec2)> {
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    if lay.on_path {
        return None;
    }
    let text = t.plain_text();
    let start = if para == 0 { 0 } else { text.match_indices('\n').nth(para - 1)?.0 + 1 };
    let end = text.get(start..)?.find('\n').map_or(text.len(), |i| start + i);
    let mut lines = lay.lines.iter().filter(|l| l.start >= start && l.start <= end);
    let to_doc = |x: f64, y: f64| t.xf * lay.physical_point(Point::new(x, y));
    let (x, top, bottom) = match &t.kind {
        TextKind::Area { .. } => {
            // The layout measures a line's stops from where the frame lets the line start (past a
            // wrap object, or in a frame that is not a rectangle): the paragraph's first line's
            // room less its indent, mirrored for a right-to-left list.
            let first = lines.next()?;
            let style = t.para_at(para);
            let indent = if first.rtl && style.list.is_some() {
                style.right_indent
            } else {
                style.laid_out_left_indent() + if para == 0 && t.first_para_continues { 0.0 } else { style.first_line_indent }
            };
            let cell = lay.line_xf.inverse().transform_rect_bbox(*lay.frames.get(first.region)?);
            (first.avail.0 - indent, cell.y0, cell.y1)
        }
        TextKind::Point => {
            let (top, bottom) =
                lines.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), l| (a.min(l.baseline - l.ascent), b.max(l.baseline + l.descent)));
            (0.0, top, bottom)
        }
        _ => return None,
    };
    let (a, b) = (to_doc(x, top), to_doc(x, bottom));
    let along = to_doc(x + 1.0, top) - a;
    [a.x, a.y, b.x, b.y, along.x, along.y].iter().all(|v| v.is_finite()).then_some((a, b, along))
}

/// The guide's two document points for a stop at `position` points from the ruler's 0, on the
/// `axis` [`guide_axis`] gives.
fn guide_at(axis: (Point, Point, Vec2), position: f64) -> (Point, Point) {
    let (a, b, along) = axis;
    (a + along * position, b + along * position)
}

/// The canvas control that shows where a dragged tab stop would land: a guide through the selected
/// text while the ruler reports a dragged stop (`TextRuler::dragging`, which is `None` once the drag
/// ends, is cancelled, leaves the ruler for deleting the stop, or the panel stops showing). Paint
/// only, and none for type on a path.
pub(crate) fn stop_guide(app: &mut VectorcraftApp, ui: &mut Ui, _space: &CanvasSpace) {
    // PLAN: `_space` is unused: `SmartGuides` reads the canvas view from the canvas body itself; canvas-w10 still passes it (ty.S13).
    if app.ui.tabs_panel.drag.is_none() {
        return;
    }
    let Some((node, _, _)) = current_para(app) else { return };
    let id = ruler_id(app, edited_paragraph(app, &node));
    let Some(drag) = TextRuler::dragging(ui.ctx(), id).filter(|d| matches!(d.item, RulerItem::Stop(_))) else { return };
    let Some(revision) = app.session.active().map(|doc| (doc.uid, doc.revision)) else { return };
    let NodeKind::Text(t) = &node.kind else { return };
    let paragraph = shown_paragraph(app, t);
    // Lay the text out once per document change, not in every frame of the drag.
    let key = (revision.0, node.id, paragraph, revision.1);
    // PLAN: assumed `app.canvas.tabs_guide_axis: Option<((u64, NodeId, usize, u64), Option<(Point, Point, Vec2)>)>` (hub-w1, ty.S18)
    let axis = match &app.canvas.tabs_guide_axis {
        Some((k, axis)) if *k == key => *axis,
        _ => {
            let axis = guide_axis(t, paragraph);
            app.canvas.tabs_guide_axis = Some((key, axis));
            axis
        }
    };
    let Some(axis) = axis else { return };
    let (a, b) = guide_at(axis, f64::from(drag.position));
    let line = [SmartLine::new(a, b)];
    SmartGuides::new(&line, &[]).show(ui);
}

/// The ruler's values for `para` and its `stops`: the stops, and the indents the ruler draws its
/// markers at. The ruler's stops carry no "align on" character and no leader text beyond its five
/// leaders ([`ruler_leader`]), so [`apply_ruler_stops`] keeps the app's stops for the ones it shows.
fn ruler_values(para: &ParaStyle, stops: &[TabStop]) -> RulerValues {
    let mut values = RulerValues::default();
    values.stops = stops.iter().map(|s| RulerStop::new(s.position as f32, ruler_align(s.align), ruler_leader(&s.leader))).collect();
    values.left_indent = para.left_indent as f32;
    values.first_line_indent = para.first_line_indent as f32;
    values.right_indent = para.right_indent as f32;
    values
}

fn ruler_align(a: TabAlign) -> RulerAlign {
    match a {
        TabAlign::Left => RulerAlign::Left,
        TabAlign::Center => RulerAlign::Center,
        TabAlign::Right => RulerAlign::Right,
        TabAlign::Decimal => RulerAlign::Decimal,
    }
}

/// The ruler's leader nearest the app's leader text: its own five fills, none for any other text.
fn ruler_leader(leader: &str) -> TabLeader {
    match leader {
        "." => TabLeader::Dot,
        "-" => TabLeader::Hyphen,
        "_" => TabLeader::Underscore,
        "·" => TabLeader::MiddleDot,
        _ => TabLeader::None,
    }
}

/// The indent marker the ruler's `item` stands for; the hanging triangle and the box both move the
/// left indent.
fn indent_marker(item: RulerItem) -> Option<IndentMarker> {
    match item {
        RulerItem::FirstLine => Some(IndentMarker::Upper),
        RulerItem::Hanging | RulerItem::LeftBox => Some(IndentMarker::Lower),
        _ => None,
    }
}

/// Where the ruler draws `item`, in points from the ruler's 0: the stop's position, an indent
/// marker's, or the right indent's distance from the paragraph's end edge.
fn picked_position(item: RulerItem, para: &ParaStyle, span: f64) -> Option<f64> {
    match item {
        RulerItem::Right => Some(span - para.right_indent),
        RulerItem::Stop(i) => para.tabs.get(i).map(|s| s.position),
        marker => indent_marker(marker).map(|m| marker_position(m, para)),
    }
}

/// For each stop of `after`, the index in `old` of the stop it continues. After a drag of all stops
/// together (`move_all`) that moved each by the same distance, each continues the stop in its place
/// in order. Otherwise stops that kept their position come first; the stops left on both sides then
/// continue each other in order, when as many are left on each (a moved stop). A stop with no
/// partner is new.
fn pair_stops(old: &[TabStop], after: &[RulerStop], move_all: bool) -> Vec<Option<usize>> {
    // The ruler adds the same offset to each f32 position, then rounds each sum separately.
    let mut shifts = old.iter().zip(after).map(|(o, s)| {
        let (before, after) = (f64::from(o.position as f32), f64::from(s.position));
        (after - before, before.abs().max(after.abs()))
    });
    if move_all
        && old.len() == after.len()
        && let Some((first, first_scale)) = shifts.clone().next()
        && shifts.all(|(shift, scale)| (shift - first).abs() <= f64::from(f32::EPSILON) * (first_scale + scale))
    {
        return (0..old.len()).map(Some).collect();
    }
    let mut taken = vec![false; old.len()];
    let mut paired: Vec<Option<usize>> = after
        .iter()
        .map(|s| {
            let i = old.iter().enumerate().find_map(|(i, o)| (taken.get(i) == Some(&false) && o.position as f32 == s.position).then_some(i))?;
            if let Some(t) = taken.get_mut(i) {
                *t = true;
            }
            Some(i)
        })
        .collect();
    let free: Vec<usize> = taken.iter().enumerate().filter(|(_, t)| !**t).map(|(i, _)| i).collect();
    let loose: Vec<usize> = paired.iter().enumerate().filter(|(_, p)| p.is_none()).map(|(i, _)| i).collect();
    if free.len() == loose.len() {
        for (at, old_at) in loose.into_iter().zip(free) {
            if let Some(p) = paired.get_mut(at) {
                *p = Some(old_at);
            }
        }
    }
    paired
}

/// Set the stops the ruler shows after an edit: a stop that continues one of the paragraph's keeps
/// its leader and "align on"; a new one takes the panel's alignment. A full list takes no more
/// stops: the edit leaves the stops as they are and the status bar shows the limit. The pick follows
/// the moved stop, or goes to the added one.
fn apply_ruler_stops(app: &mut VectorcraftApp, node: &Node, para: &ParaStyle, after: &[RulerStop], move_all: bool) {
    let max = TabStop::MAX_STOPS;
    if after.len() > max {
        app.status(format!("at most {max} tab stops"));
        return;
    }
    let paired = pair_stops(&para.tabs, after, move_all);
    let target = shown_stop_target(app, node);
    let picked = app.ui.tabs_panel.stop_for(target, &para.tabs);
    let align = app.ui.tabs_panel.align;
    let stops: Vec<TabStop> = after
        .iter()
        .zip(&paired)
        .map(|(s, partner)| {
            let position = f64::from(s.position);
            match partner.and_then(|i| para.tabs.get(i)) {
                Some(old) => TabStop { position, ..old.clone() },
                None => TabStop { position, align, leader: String::new(), align_on: '.' },
            }
        })
        .collect();
    if !apply(app, &stops) {
        return;
    }
    let panel = &mut app.ui.tabs_panel;
    if let Some(added) = paired.iter().position(Option::is_none) {
        panel.marker = None;
        panel.select_stop(target, added);
    } else if let Some(moved) = paired.iter().position(|p| *p == Some(picked)) {
        panel.select_stop(target, moved);
    }
}

/// Apply the ruler's whole new values `after` of a finished edit (`before`: the values it showed) to
/// the paragraph `para` of text `node`, whose ruler is `span` points long: the stops, then the
/// indents. A drag has no preview, so this runs once, when the edit commits. `move_all`: the edit
/// is a drag that moved all stops together ([`pair_stops`]).
pub(crate) fn apply_ruler_edit(
    app: &mut VectorcraftApp,
    node: &Node,
    para: &ParaStyle,
    span: f64,
    before: &RulerValues,
    after: &RulerValues,
    move_all: bool,
) {
    if before == after {
        return;
    }
    if before.stops != after.stops {
        apply_ruler_stops(app, node, para, &after.stops, move_all);
    }
    let Ok(editing) = super::character::text_editing_kept(app) else { return };
    let targets = command_indent_targets(app, editing);
    if after.left_indent == before.left_indent && after.first_line_indent != before.first_line_indent {
        let target = para.left_indent + f64::from(after.first_line_indent);
        set_marker(app, IndentMarker::Upper, target, para, span, &targets, false);
    } else if after.left_indent != before.left_indent {
        // The first line keeps its place unless it moved with the left indent.
        let together = after.first_line_indent == before.first_line_indent;
        set_marker(app, IndentMarker::Lower, f64::from(after.left_indent), para, span, &targets, together);
    }
    if after.right_indent != before.right_indent {
        run_on_targets(app, &targets, json!({"rightIndent": f64::from(after.right_indent)}));
    }
}

/// The original paragraph and targets for every value of a position gesture.
#[derive(Clone, Debug)]
struct PositionStart {
    /// The picked stop and marker of [`TabsPanel`].
    stop: usize,
    marker: Option<RulerItem>,
    para: ParaStyle,
    span: f64,
    /// The alignment of a stop added to a paragraph with none.
    align: TabAlign,
    targets: Vec<IndentTarget>,
    /// The command's parameters that name the paragraphs. A preview can flow threaded text into other
    /// frames, so they are not read from the text it shows.
    aim: Value,
}

/// An edit of the X field in progress. The field's target keeps the starting stop index while
/// the panel shows the stop at `at`.
#[derive(Clone, Debug)]
struct PositionEdit {
    id: GestureId,
    start: PositionStart,
    /// The last value, which the field goes on showing where an indent's bounds stop the marker short of it.
    value: Option<f64>,
    /// The index of the moved stop among the stops shown (`None`: a marker moves, or the value was refused).
    at: Option<usize>,
    /// The [`position_paragraph`] of the edit, and that paragraph as the last value left it.
    target: egui::IdSalt,
    /// The component target before this gesture rolled back its own preview.
    key: egui::IdSalt,
    /// The paragraph shown after the preview reflows the text.
    shown_target: StopTarget,
    shown: ParaStyle,
}

/// The paragraph whose stop list owns a recovered pick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StopParagraph {
    document: Option<(u64, u64)>,
    node: NodeId,
    index: usize,
}

impl StopParagraph {
    /// The committed text of the paragraph. `None` when it or its document is gone.
    fn committed_text(self, app: &VectorcraftApp) -> Option<&TextObject> {
        let state = app.session.documents().iter().find(|st| Some((st.uid, st.reverts)) == self.document)?;
        let doc = state.interaction.as_ref().map_or(&state.doc, |interaction| &interaction.doc);
        match &doc.node(self.node)?.kind {
            NodeKind::Text(text) => Some(text),
            _ => None,
        }
    }
}

/// The visible paragraph and the restore counters that guard a pick still in transit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StopTarget {
    paragraph: StopParagraph,
    history_restores: u64,
    rollbacks: u64,
}

fn stop_target(app: &VectorcraftApp, node: NodeId, paragraph: usize) -> StopTarget {
    let state = app.session.active();
    let document = state.map(|st| (st.uid, st.reverts));
    StopTarget {
        paragraph: StopParagraph { document, node, index: paragraph },
        history_restores: state.map_or(0, |st| st.history_restores),
        rollbacks: state.map_or(0, |st| st.rollbacks),
    }
}

fn shown_stop_target(app: &VectorcraftApp, node: &Node) -> StopTarget {
    let paragraph = match &node.kind {
        NodeKind::Text(text) => shown_paragraph(app, text),
        _ => 0,
    };
    stop_target(app, node.id, paragraph)
}

/// A moved stop's index and the visible paragraph and stop list it belongs to.
#[derive(Clone, Debug)]
pub(crate) struct PositionPick {
    at: usize,
    target: StopTarget,
    stops: Vec<TabStop>,
}

impl PositionPick {
    fn matches(&self, target: StopTarget, stops: &[TabStop]) -> bool {
        self.target.paragraph == target.paragraph && self.stops == stops
    }

    fn is_shown(&self, app: &VectorcraftApp) -> bool {
        current_para(app).is_some_and(|(node, para, _)| self.matches(shown_stop_target(app, &node), &para.tabs))
    }

    /// The committed stops of the pick's paragraph. `None` when its document or the paragraph is gone.
    fn committed_stops<'a>(&self, app: &'a VectorcraftApp) -> Option<&'a [TabStop]> {
        let owner = self.target.paragraph;
        let text = owner.committed_text(app)?;
        (owner.index == 0 || owner.index < text.paragraph_count()).then(|| text.para_at(owner.index).tabs.as_slice())
    }

    fn is_committed(&self, app: &VectorcraftApp) -> bool {
        self.committed_stops(app) == Some(self.stops.as_slice())
    }

    /// Pick the moved stop for as long as its paragraph keeps the stop list it was moved in. Its index stays picked in
    /// a list that replaces that one, until the paragraph has no stops ([`TabsPanel::retire_recovered_pick`]).
    pub(crate) fn apply(self, app: &mut VectorcraftApp) {
        let panel = &mut app.ui.tabs_panel;
        panel.select_stop(self.target, self.at);
        panel.stop_recovered_in = Some(self.target.paragraph);
        panel.recovered_pick = Some(self);
    }

    /// A canvas press can select a different text or move the Type insertion point.
    pub(crate) fn apply_if_shown(self, app: &mut VectorcraftApp) {
        if current_para(app).is_some_and(|(node, para, _)| self.target == shown_stop_target(app, &node) && self.stops == para.tabs) {
            self.apply(app);
        }
    }
}

/// Retire a recovered pick as soon as a committed edit changes its list, even while another
/// paragraph is selected or the panel is closed. A preview can temporarily show other stops.
/// The pick of an X edit that waits for the panel's next frame after a command kept its preview is
/// retired in the same way.
pub(crate) fn retire_replaced_pick(app: &mut VectorcraftApp) {
    if let Some(pick) = app.ui.tabs_panel.recovered_pick.as_ref().filter(|pick| !pick.is_committed(app)) {
        let cleared = pick.committed_stops(app).is_some_and(<[TabStop]>::is_empty);
        let among = pick.target.paragraph.committed_text(app).filter(|_| cleared).map(TextObject::paragraph_count);
        app.ui.tabs_panel.retire_recovered_pick(among);
    }
    if let Some((paragraph, among)) = app.ui.tabs_panel.stop_cleared_in
        && paragraph.committed_text(app).map(TextObject::paragraph_count) != Some(among)
    {
        app.ui.tabs_panel.stop_cleared_in = None;
    }
    if pending_pick(app).is_some_and(|pick| !pick.is_committed(app))
        && let Some(edit) = &mut app.ui.tabs_panel.edit
    {
        edit.at = None;
    }
}

/// The picks whose stops a batch clears ([`picks_batch_clears`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ClearedPicks {
    recovered: bool,
    pending: bool,
}

/// An open document while the steps of a batch are followed ([`BatchDocuments`]).
struct BatchDocument {
    /// Its [`vectorcraft_engine::DocState::uid`]; `None` for one that a step opened.
    uid: Option<u64>,
    front: bool,
}

/// The open documents as the steps of a batch leave them.
struct BatchDocuments {
    /// In tab order. `None` once a step moved or closed one while `more` is set: their order is not known then.
    open: Option<Vec<BatchDocument>>,
    /// Whether a step may have opened documents that `open` does not list, in tabs after those it does.
    more: bool,
}

impl BatchDocuments {
    /// The documents `uids`, in tab order, with the one in tab `front` in front.
    fn new(uids: impl IntoIterator<Item = u64>, front: Option<usize>) -> Self {
        let open = uids.into_iter().enumerate().map(|(i, uid)| BatchDocument { uid: Some(uid), front: Some(i) == front });
        Self { open: Some(open.collect()), more: false }
    }

    /// Whether the document `uid` is in front, or can be when the one in front is not known.
    fn may_be_front(&self, uid: u64) -> bool {
        let Some(open) = &self.open else { return true };
        open.iter().find(|doc| doc.front).map_or(self.more, |doc| doc.uid == Some(uid))
    }

    /// Whether the document `uid` is known to be in front.
    fn is_front(&self, uid: u64) -> bool {
        self.open.as_ref().is_some_and(|open| open.iter().any(|doc| doc.front && doc.uid == Some(uid)))
    }

    /// Follows `step`. Returns whether it is a command that opens, closes, moves or shows a document, which leaves the
    /// selection of the others as it is.
    fn follow(&mut self, step: &Value) -> bool {
        /// Puts the document in tab `index` in front, or with `None` one that is not in `open`.
        fn bring_front(open: &mut Vec<BatchDocument>, index: Option<usize>) {
            for (i, doc) in open.iter_mut().enumerate() {
                doc.front = Some(i) == index;
            }
            if index.is_none_or(|index| index >= open.len()) {
                open.push(BatchDocument { uid: None, front: true });
            }
        }

        let index = |key: &str| step["params"][key].as_u64().map(|i| usize::try_from(i).unwrap_or(usize::MAX));
        // While the order is not known, the steps change an empty list that is dropped.
        let mut unknown = Vec::new();
        let open = self.open.as_mut().unwrap_or(&mut unknown);
        let given_or_front =
            |open: &[BatchDocument], key: &str| index(key).or_else(|| open.iter().position(|doc| doc.front)).filter(|i| *i < open.len());
        match step["command"].as_str().unwrap_or_default() {
            "document.activate" => {
                if let Some(index) = index("index") {
                    bring_front(open, Some(index));
                }
            }
            "document.move" | "file.close" if self.more => self.open = None,
            "document.move" => {
                if let (Some(from), Some(to)) = (given_or_front(open, "from"), index("to")) {
                    let doc = open.remove(from);
                    open.insert(to.min(open.len()), doc);
                }
            }
            "file.close" => {
                if let Some(at) = given_or_front(open, "index")
                    && open.remove(at).front
                    && let Some(last) = open.len().checked_sub(1)
                {
                    bring_front(open, Some(at.min(last)));
                }
            }
            "file.closeAll" => *self = Self::new([], None),
            "file.new"
            | "document.open"
            | "file.newFromTemplate"
            | "file.newProfiles.edit"
            | "edit.newDocumentFromState"
            | "document.importFontOutlines" => bring_front(open, None),
            // These show the document when it is open already, or open each one that was recovered.
            "library.editGraphic" | "library.editText" | "stroke.arrowheads.edit" | "threeD.bevels.edit" | "file.recovery.restore" => {
                for doc in open {
                    doc.front = false;
                }
                self.more = true;
            }
            // It brings the document that was in front back.
            "addon.document.batchTraceFolder" => {}
            _ => return false,
        }
        true
    }
}

/// The picks of the Tabs panel, the recovered and the pending one, whose text loses all its stops in the
/// `command.batch` with `params`. A later step can make the same list again, so the list after the batch can
/// equal the one before it.
pub(crate) fn picks_batch_clears(app: &VectorcraftApp, params: &Value) -> ClearedPicks {
    let steps = params["commands"].as_array().filter(|_| params["discard"] != true).map_or(&[][..], Vec::as_slice);
    let clears = |pick: &PositionPick| steps_clear_pick(app, steps, pick);
    ClearedPicks { recovered: app.ui.tabs_panel.recovered_pick.as_ref().is_some_and(clears), pending: pending_pick(app).as_ref().is_some_and(clears) }
}

/// The text that holds a pick, as the steps of a batch in its document leave it.
struct PickedText<'a> {
    /// The document before the batch.
    doc: &'a Document,
    /// The text, and the groups and layers that hold it in `doc`.
    within: Vec<NodeId>,
    /// Whether the text is in the selection, or can be when the selection is not known.
    selected: bool,
    /// Whether a step may have put the text in another group or layer.
    moved: bool,
}

impl<'a> PickedText<'a> {
    fn new(doc: &'a Document, selection: &Selection, text: NodeId) -> Self {
        let within = doc.ancestry(text).unwrap_or_else(|| vec![text]);
        let selected = selection.objects.iter().any(|id| within.contains(id));
        Self { doc, within, selected, moved: false }
    }

    /// Whether the object `id` is the text or holds it, or can hold it once the text may have moved.
    fn held_by(&self, id: &Value) -> bool {
        let Some(id) = id.as_u64().map(NodeId) else { return true };
        let can_hold = || self.doc.node(id).is_none_or(|node| node.children().is_some());
        self.within.contains(&id) || self.moved && can_hold()
    }

    /// Follows `step`, which runs in the text's document for certain when `in_front` is set. Tab commands leave the
    /// selection as it is, and `select.set` and `select.none` say what they select. After any other command the text
    /// counts as selected.
    fn follow(&mut self, step: &Value, in_front: bool) {
        let command = step["command"].as_str().unwrap_or_default();
        let params = &step["params"];
        let only_ids = || params["ids"].as_array().filter(|_| params.as_object().is_some_and(|given| given.len() == 1));
        let selects = match command {
            _ if command.starts_with("text.tabs.") => return,
            "select.none" => false,
            "select.set" => only_ids().is_none_or(|ids| ids.iter().any(|id| self.held_by(id))),
            _ => {
                self.moved = true;
                true
            }
        };
        self.selected = selects || self.selected && !in_front;
    }
}

/// Whether one of the batch's `steps` clears all the stops of the text that holds `pick`, or sets an empty list there,
/// in its own document: another document can have an object with the same id. A step for a group or layer that holds the
/// text counts, and so does one that names no object while the text is selected or the selection is not known
/// ([`PickedText::follow`]). A step for a range of the text does not count.
fn steps_clear_pick(app: &VectorcraftApp, steps: &[Value], pick: &PositionPick) -> bool {
    let Some((uid, _)) = pick.target.paragraph.document else { return false };
    let Some(state) = app.session.documents().iter().find(|st| st.uid == uid) else { return false };
    let mut documents = BatchDocuments::new(app.session.documents().iter().map(|st| st.uid), app.session.active_index());
    let mut text = PickedText::new(&state.doc, &state.selection, pick.target.paragraph.node);
    steps.iter().any(|step| {
        if documents.follow(step) || !documents.may_be_front(uid) {
            return false;
        }
        let given = &step["params"];
        let empties =
            step["command"] == "text.tabs.clear" || step["command"] == "text.tabs.set" && given["stops"].as_array().is_some_and(Vec::is_empty);
        let clears = empties && given["start"].is_null() && given["end"].is_null() && given[TYPE_SELECTION] != true;
        text.follow(step, documents.is_front(uid));
        clears
            && match (&given["ids"], &given["id"]) {
                (Value::Null, Value::Null) => text.selected,
                (Value::Null, id) => text.held_by(id),
                (ids, _) => ids.as_array().is_some_and(|ids| ids.iter().any(|id| text.held_by(id))),
            }
    })
}

/// Drop those of the recovered pick and the pick of an X edit whose preview is kept that `cleared` names.
pub(crate) fn retire_picks(app: &mut VectorcraftApp, cleared: ClearedPicks) {
    if cleared.recovered {
        let text = app.ui.tabs_panel.recovered_pick.as_ref().and_then(|pick| pick.target.paragraph.committed_text(app));
        let among = text.map(TextObject::paragraph_count);
        app.ui.tabs_panel.retire_recovered_pick(among);
    }
    if cleared.pending
        && pending_pick(app).is_some()
        && let Some(edit) = &mut app.ui.tabs_panel.edit
    {
        edit.at = None;
    }
}

/// The stop that an X edit moved, once the edit's preview is kept and until the panel ends the edit.
fn pending_pick(app: &VectorcraftApp) -> Option<PositionPick> {
    let edit = app.ui.tabs_panel.edit.as_ref()?;
    let open = app.edit_previews.get(&edit.id).filter(|open| !crate::edits::is_open(open, app))?;
    if app.session.active().is_none_or(|st| open.was_canceled(st)) {
        return None;
    }
    Some(PositionPick { at: edit.at?, target: edit.shown_target, stops: edit.shown.tabs.clone() })
}

/// What the X field's next value moves, with the Type tool's typing kept first. `None` with no text,
/// or when the typing cannot be kept or the text is absent from the preview's original document.
/// The field's live run takes a dialog's live preview over and previews on the document without it
/// ([`super::character::preview_base`]), so the Type tool's range and the paragraphs are read in that
/// document, as a Character field's gesture reads them.
fn position_start(app: &mut VectorcraftApp) -> Option<PositionStart> {
    super::character::text_editing_kept(app).ok()?;
    app.text_preview = true;
    let start = position_start_in_preview(app);
    app.text_preview = false;
    start
}

/// [`position_start`] after the typing is kept, while `app.text_preview` is set.
fn position_start_in_preview(app: &mut VectorcraftApp) -> Option<PositionStart> {
    let editing = super::character::text_editing_kept(app).ok()?;
    let (node, para, span) = current_para(app)?;
    let (doc, selection) = super::character::preview_base_with_selection(app.session.active()?);
    // A text created only by another interaction's preview cannot be edited from that interaction's base.
    doc.node(node.id)?;
    let editing = editing.and_then(|(id, a, b)| Some((doc.node(id)?, a, b)));
    let targets = indent_targets_in(app, doc, selection, editing);
    let panel = &app.ui.tabs_panel;
    let (stop, marker, align) = (panel.stop_for(shown_stop_target(app, &node), &para.tabs), panel.marker, panel.align);
    let mut aim = json!({});
    if marker.is_some() {
        aim_at_targets(app, &targets, &mut aim).ok()?;
    } else {
        super::paragraph::target_paragraphs(app, &mut aim).ok()?;
    }
    Some(PositionStart { stop, marker, para, span, align, targets, aim })
}

/// The X field's `value` in its phase `live`: a picked marker moves to it, else the picked stop
/// does. A paragraph with no stops and no picked marker gets a stop there with the panel's
/// alignment, as a click on the ruler adds one. A position past [`MAX_STOP`] is refused by
/// `text.tabs.set` and nothing changes. Returns the index of the moved or added stop; a released
/// value picks it.
fn preview_position(app: &mut VectorcraftApp, start: &PositionStart, value: f64, live: Live) -> Option<usize> {
    let PositionStart { stop, marker, para, span, align, targets, aim } = start;
    let mut params = aim.clone();
    let mut name = None;
    let mut at = None;
    let command = match marker {
        Some(RulerItem::Right) => {
            params["rightIndent"] = json!((span - value).max(0.0));
            "text.setFormat"
        }
        Some(item) => {
            // A position that changes nothing runs too, so the preview of an earlier value goes.
            let indents = match marker_edit(indent_marker(*item)?, value, para, *span, targets, false)? {
                IndentEdit::Shared(indents) => indents,
                IndentEdit::Each { label, params, .. } => {
                    name = Some(label);
                    params
                }
            };
            let Value::Object(indents) = indents else { return None };
            indents.into_iter().for_each(|(key, indent)| params[key] = indent);
            "text.setFormat"
        }
        None => {
            let position = value.max(0.0);
            let (stops, moved) = if para.tabs.is_empty() {
                (vec![TabStop { position, align: *align, leader: String::new(), align_on: '.' }], 0)
            } else {
                moved_stops(&para.tabs, *stop, position)?
            };
            params["stops"] = stops_json(&stops);
            at = Some(moved);
            "text.tabs.set"
        }
    };
    let label = name.unwrap_or_else(|| vectorcraft_engine::find_command(command).map_or(command, |spec| spec.label));
    super::try_live_run(app, label, command, params, live).ok()?;
    if let Some(at) = at
        && live == Live::Released
        && let Some((node, _, _)) = current_para(app)
    {
        let target = shown_stop_target(app, &node);
        app.ui.tabs_panel.select_stop(target, at);
    }
    at
}

/// Applies the X field's edits: the text shows each value of a scrub, a wheel run and typing as it
/// comes, and the gesture is one undo step. The moved stop is picked when the edit ends.
fn apply_position(app: &mut VectorcraftApp, events: &EditEvents<Option<f64>>) {
    settle_closed_position(app);
    for event in events {
        let open = match event.id() {
            Some(id) if position_gesture(app) == Some(id) => app.ui.tabs_panel.edit.take(),
            _ => None,
        };
        let owned = event.id().is_some_and(|id| removed_preview_may_commit(app, id));
        let picked = match event {
            EditEvent::Cancel { reason, .. } if owned && (reason.document_moved() || *reason == CancelReason::Removed) => {
                open.as_ref().and_then(|edit| position_pick(app, edit))
            }
            _ => None,
        };
        let cleared_own = owned && matches!(event, EditEvent::Update { value: None, .. });
        let mut start = open.as_ref().map(|open| open.start.clone());
        let mut at = None;
        let mut applied = false;
        apply_number_event(app, event, &mut |app, value, live| {
            applied = true;
            if start.is_none() {
                start = position_start(app);
            }
            at = start.as_ref().and_then(|start| preview_position(app, start, value, live));
        });
        match event {
            EditEvent::Update { id, value: Some(value), .. } if applied => {
                if let (Some(start), Some((node, shown, _))) = (start, current_para(app)) {
                    let target = position_paragraph(app, &node);
                    let key = open.as_ref().map_or(target, |open| open.key);
                    let shown_target = shown_stop_target(app, &node);
                    app.ui.tabs_panel.edit = Some(PositionEdit { id: *id, start, value: Some(*value), at, target, key, shown_target, shown });
                }
            }
            EditEvent::Update { value: None, .. } if cleared_own => {
                if let (Some(mut open), Some((node, shown, _))) = (open, current_para(app)) {
                    // Only this gesture's own rollback advances its target without ending the draft.
                    open.target = position_paragraph(app, &node);
                    open.shown = shown;
                    open.value = None;
                    open.at = None;
                    app.ui.tabs_panel.edit = Some(open);
                }
            }
            _ => {}
        }
        if let Some(pick) = picked
            && !app.session.in_interaction()
        {
            pick.apply(app);
        }
    }
}

/// Finds the moved stop in the preview, using the starting Type range to verify the target.
fn position_pick(app: &VectorcraftApp, edit: &PositionEdit) -> Option<PositionPick> {
    let at = edit.at?;
    let (node, para, _) = current_para(app)?;
    let target = shown_stop_target(app, &node);
    (position_paragraph(app, &node) == edit.target && para.tabs == edit.shown.tabs && at < para.tabs.len()).then_some(PositionPick {
        at,
        target,
        stops: para.tabs,
    })
}

/// Recovers a closed gesture's pick from the committed paragraph after reflow. A later interaction
/// can show different text or roll back to the committed text without canceling this gesture.
fn committed_position_pick(app: &VectorcraftApp, edit: &PositionEdit, preview: &crate::edits::OpenPreview) -> Option<PositionPick> {
    let at = edit.at?;
    let state = app.session.active()?;
    if preview.was_canceled(state) {
        return None;
    }
    let (doc, selection) = super::character::preview_base_with_selection(state);
    let editing = super::character::editing_in(app, doc);
    if editing.is_none() && super::character::text_editing_shown(app).is_some() {
        return None;
    }
    let (node, text, paragraph) = stop_paragraph_in(doc, selection, editing)?;
    let stops = &text.para_at(paragraph).tabs;
    let target = stop_target(app, node.id, paragraph);
    // [`retire_replaced_pick`] took the index out where a command replaced the committed stops, an Undo among them.
    let same_paragraph = target.paragraph == edit.shown_target.paragraph;
    (same_paragraph && *stops == edit.shown.tabs && at < stops.len()).then(|| PositionPick { at, target, stops: stops.clone() })
}

/// Reads the stop to pick before committing a gesture's interaction.
pub(crate) fn owned_position_pick(app: &VectorcraftApp, id: GestureId) -> Option<PositionPick> {
    let edit = app.ui.tabs_panel.edit.as_ref().filter(|edit| edit.id == id)?;
    position_pick(app, edit)
}

/// Ends the gesture's X edit.
pub(crate) fn finish_position(app: &mut VectorcraftApp, id: GestureId) {
    if position_gesture(app) == Some(id) {
        app.ui.tabs_panel.edit = None;
    }
}

/// Clears the removed X field's edit, keeping the pick when its preview is being kept or its
/// committed paragraph still has the same stops.
pub(crate) fn end_removed_position(app: &mut VectorcraftApp, removed: &[GestureId]) {
    if let Some(edit) = app.ui.tabs_panel.edit.as_ref().filter(|edit| removed.contains(&edit.id)) {
        if removed_preview_may_commit(app, edit.id)
            && let Some(pick) = position_pick(app, edit)
        {
            pick.apply(app);
        } else if let Some(open) = app.edit_previews.get(&edit.id).filter(|open| !crate::edits::is_open(open, app))
            && let Some(pick) = committed_position_pick(app, edit, open)
        {
            app.ui.tabs_panel.recovered_pick = Some(pick);
        }
        app.ui.tabs_panel.edit = None;
    }
}

/// Settles a preview ended by another command before a late field event can apply again.
fn settle_closed_position(app: &mut VectorcraftApp) {
    if let Some(id) = position_gesture(app).filter(|id| app.edit_previews.get(id).is_some_and(|open| !crate::edits::is_open(open, app))) {
        crate::edits::settle_open_preview(app, id);
    }
}

/// The active X field gesture.
fn position_gesture(app: &VectorcraftApp) -> Option<GestureId> {
    app.ui.tabs_panel.edit.as_ref().map(|edit| edit.id)
}

/// The X field gesture that owns the interaction and its last preview write.
pub(crate) fn owned_position_gesture(app: &VectorcraftApp) -> Option<GestureId> {
    position_gesture(app).filter(|&id| removed_preview_may_commit(app, id))
}

/// The Tabs panel. Every edit's value comes from a component's events, and a component reports
/// only its own pass's input, so a second pass in a frame applies nothing again.
/// The panel also reads the pointer release when a ruler drag is pending.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    retire_replaced_pick(app);
    settle_closed_position(app);
    let Some((node, para, span)) = current_para(app) else {
        app.ui.tabs_panel.drag = None;
        Notice::new(Tone::Neutral, tl!("Select a text object to set its tab stops."))
            .layout(NoticeLayout::Centred)
            .title(tl!("No text selected"))
            .show(ui);
        return;
    };
    let vertical = matches!(&node.kind, NodeKind::Text(text) if text.vertical);
    let edited = edited_paragraph(app, &node);
    let targets = indent_targets(app, &node);
    let mixed_left = targets.iter().any(|p| p.left != para.left_indent);
    let positioned = position_paragraph(app, &node);
    let stop_target = shown_stop_target(app, &node);
    let panel = &mut app.ui.tabs_panel;
    if panel.edit.as_ref().is_some_and(|edit| edit.target == positioned && edit.shown != para) {
        panel.ended_edits += 1;
    }
    let active_edit = panel.edit.as_ref().filter(|edit| edit.target == positioned);
    let position_edit = active_edit.map(|edit| (edit.at, edit.value));
    // Paragraphs with different left indents have no one left-indent marker to pick.
    if mixed_left && matches!(panel.marker, Some(RulerItem::Hanging | RulerItem::LeftBox)) {
        panel.marker = None;
    }
    let picked = active_edit.map_or_else(|| panel.stop_for(stop_target, &para.tabs), |edit| edit.start.stop);
    let position_key = active_edit.map_or(positioned, |edit| edit.key);
    // Clamp the ordinary pick without copying a recovered pick into the shared index.
    if position_edit.is_none() && !app.session.in_interaction() {
        panel.stop = panel.stop.min(para.tabs.len().saturating_sub(1));
    }
    let (marker, align) = (panel.marker, panel.align);
    let position_target = (position_key, picked, marker, panel.ended_edits);
    let stop = position_edit.and_then(|(at, _)| at).unwrap_or(picked);
    let mut stops = para.tabs.clone();

    let shown_align = if marker.is_some() { align } else { stops.get(stop).map_or(align, |s| s.align) };
    let row = Row::new().fill_width().align(RowAlign::SpaceBetween).wrap(true).show(ui, |ui, _| {
        let buttons = Row::new().show(ui, |ui, _| {
            ALIGNS.iter().fold(None, |hit, (a, glyph)| {
                let name = align_name(*a, vertical);
                let out = ToggleButton::new(*glyph, Bind::given(shown_align == *a)).spoken(Label::from(name)).tooltip(name).show(ui);
                hit.or(out.events.committed().map(|_| *a))
            })
        });
        let above = Button::new(tl!("Above Text")).tooltip(tl!("Position Panel Above Text")).show(ui).clicked();
        (buttons.inner.flatten(), above)
    });
    let (clicked, above) = row.inner.unwrap_or_default();
    if let Some(a) = clicked {
        app.ui.tabs_panel.align = a;
        if marker.is_none()
            && let Some(s) = stops.get_mut(stop)
        {
            s.align = a;
            apply(app, &stops);
        }
    }
    if above {
        place_above_text(app, &node, span);
    }

    let lengths = general_lengths(app);
    let label = if vertical { tl!("Y:") } else { tl!("X:") };
    let position = match (position_edit, marker) {
        (Some((_, value)), _) => value,
        (None, Some(item)) => picked_position(item, &para, span),
        (None, None) => stops.get(stop).map(|s| s.position),
    };
    // The three fields share one label column.
    FieldGroup::new(tl!("Tab Stops")).show(ui, |ui, _| {
        let field = Field::new(label)
            .show(ui, |ui, _| NumberField::length(label, Bind::given(position), lengths).range(0.0..=MAX_STOP).edit_target(position_target).show(ui))
            .inner;
        if let Some(out) = field {
            apply_position(app, &out.edit.events);
        }

        let on_stop = marker.is_none() && stop < stops.len();
        let leader = stops.get(stop).filter(|_| marker.is_none()).map(|s| s.leader.clone()).unwrap_or_default();
        let typed = Field::new(tl!("Leader:"))
            .show(ui, |ui, _| {
                TextField::new(tl!("Leader:"), Bind::given(leader.clone())).limit(8_usize).enabled(on_stop).edit_target((edited, stop)).show(ui)
            })
            .inner
            .and_then(|out| out.events.committed().cloned());
        if let (Some(leader), Some(s)) = (typed, stops.get_mut(stop)) {
            s.leader = leader;
            apply(app, &stops);
        }

        let decimal = marker.is_none() && stops.get(stop).is_some_and(|s| s.align == TabAlign::Decimal);
        let on = stops.get(stop).map_or_else(|| ".".to_string(), |s| s.align_on.to_string());
        let typed = Field::new(tl!("Align On:"))
            .show(ui, |ui, _| {
                TextField::new(tl!("Align On:"), Bind::given(on.clone())).limit(1_usize).enabled(decimal).edit_target((edited, stop)).show(ui)
            })
            .inner
            .and_then(|out| out.events.committed().and_then(|text| text.chars().next()));
        if let (Some(c), Some(s)) = (typed, stops.get_mut(stop)) {
            s.align_on = c;
            apply(app, &stops);
        }
    });

    let values = ruler_values(&para, &para.tabs);
    let indent_keys = || targets.iter().map(|p| (p.id, p.start));
    if let Some(drag) = &app.ui.tabs_panel.drag
        && (drag.target != edited || drag.values != values || indent_keys().ne(drag.indents.iter().copied()) || drag.stops != stop_targets(app))
    {
        let restart = drag.target == edited;
        let panel = &mut app.ui.tabs_panel;
        if restart {
            panel.restart_ruler = !panel.restart_ruler;
        }
        panel.drag = None;
    }
    let w = ui.available_width().max(120.0);
    let scale = ruler_scale(app, &node, span, w);
    // Points are pixels in a document: 72 pixels to the inch.
    let unit = DocUnit::new(unit_kind(app.session.general_unit()), 72.0);
    let mut ruler = TextRuler::new(tl!("Tabs"), Bind::given(values.clone()), span as f32)
        .id(ruler_id(app, edited))
        .unit(unit)
        .scale(scale as f32)
        .tooltip(tl!("Click to add a tab stop, drag to move it, drag it off the ruler to delete it"));
    if marker.is_none() && !para.tabs.is_empty() {
        ruler = ruler.picked_stop(stop);
    }
    let out = ruler.show(ui);
    // A drag runs nothing while it moves: the guide through the text shows where a stop goes. Its
    // released values are applied once, to the text as it was when the drag began, and only while
    // the panel still shows that paragraph with those values. A key's value is applied at once.
    // The indent and stop commands must also still reach the same targets.
    for event in out.edit.events.iter() {
        match event {
            EditEvent::Begin { id, .. } => {
                let move_all = craft::ui::runtime::pointer::mods(ui.ctx()).cmd;
                app.ui.tabs_panel.drag = Some(RulerDragStart {
                    id: *id,
                    target: edited,
                    values: values.clone(),
                    indents: indent_keys().collect(),
                    stops: stop_targets(app),
                    move_all,
                    proposed: None,
                });
            }
            EditEvent::Update { value, .. } => {
                if let Some(drag) = &mut app.ui.tabs_panel.drag {
                    drag.proposed = Some(value.clone());
                }
            }
            EditEvent::Commit { after, .. } => {
                if let Some(drag) = app.ui.tabs_panel.drag.take() {
                    apply_ruler_edit(app, &node, &para, span, &values, after, drag.move_all);
                }
            }
            EditEvent::Cancel { .. } => app.ui.tabs_panel.drag = None,
            EditEvent::Set { after, .. } => apply_ruler_edit(app, &node, &para, span, &values, after, false),
            _ => {}
        }
    }
    // A merge can remove the grabbed stop's part before it sees the release.
    if app.ui.tabs_panel.drag.is_some()
        && craft::ui::runtime::pointer::press_state(ui.ctx()).release == Some(PointerButton::Primary)
        && !out.edit.events.iter().any(|event| matches!(event, EditEvent::Commit { .. } | EditEvent::Cancel { .. }))
        && let Some(drag) = app.ui.tabs_panel.drag.take()
    {
        app.ui.tabs_panel.restart_ruler = !app.ui.tabs_panel.restart_ruler;
        ui.ctx().request_repaint();
        if let Some(after) = drag.proposed {
            apply_ruler_edit(app, &node, &para, span, &values, &after, drag.move_all);
        }
    }
    match out.picked {
        Some(RulerItem::Stop(i)) => {
            app.ui.tabs_panel.select_stop(stop_target, i);
            app.ui.tabs_panel.marker = None;
        }
        Some(item) => app.ui.tabs_panel.marker = Some(item),
        None => {}
    }
}

/// Whether a paragraph of the whole story Clear All Tabs acts on has tab stops: after Select All in
/// threaded text, every frame of the edited story; with the Selection tool, every frame of the
/// selected stories ([`super::character::selected_stories`]).
fn story_has_tabs(app: &VectorcraftApp) -> bool {
    let has_tabs = |t: &TextObject| (0..t.paragraph_count()).any(|i| !t.para_at(i).tabs.is_empty());
    match (super::character::text_editing(app), super::character::text_story(app), app.session.active()) {
        (Some(_), Some(story), Some(st)) => {
            story.iter().any(|id| matches!(st.doc.node(*id).map(|n| &n.kind), Some(NodeKind::Text(t)) if has_tabs(t)))
        }
        (Some(_), _, _) => false,
        (None, _, _) => super::character::selected_story_texts(app).into_iter().any(has_tabs),
    }
}

/// The panel menu's rows: Clear All Tabs, Delete Tab and Repeat Tab.
pub(crate) fn menu_rows(_app: &VectorcraftApp) -> Vec<PanelRow> {
    COMMANDS.iter().map(|id| PanelRow::Command(CommandRef::new(*id))).collect()
}

/// Enable or disable the panel menu's commands as [`can`] says.
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    for (id, label) in COMMANDS.into_iter().zip([tl!("Clear All Tabs"), tl!("Delete Tab"), tl!("Repeat Tab")]) {
        states.set(CommandRef::new(id), CommandState::new().enabled(can(app, id)).title(label));
    }
}

/// Whether the panel command `id` can run now. With no text all are off. Clear All needs a stop in
/// the shown paragraph or tab stops anywhere in the story; Delete Tab and Repeat Tab need a picked
/// stop and no picked marker.
fn can(app: &VectorcraftApp, id: &str) -> bool {
    let Some((_, para, _)) = current_para(app) else { return false };
    let panel = &app.ui.tabs_panel;
    let on_stop = panel.marker.is_none() && !para.tabs.is_empty();
    match id {
        CLEAR_ALL => !para.tabs.is_empty() || story_has_tabs(app),
        DELETE_TAB | REPEAT_TAB => on_stop,
        _ => false,
    }
}

/// Run the panel command `id` (`None`: not one of this panel's). A command that [`can`] not run
/// returns an error and changes nothing, whether it was asked for by its menu row, the palette or
/// automation.
// PLAN: assumed `run(app: &mut VectorcraftApp, id: &str, params: &Value) -> Option<Result<Value, String>>` (hub-w2, ty.S8)
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, _params: &Value) -> Option<Result<Value, String>> {
    if !COMMANDS.contains(&id) {
        return None;
    }
    if !can(app, id) {
        return Some(Err(format!("{id} is not available")));
    }
    if let Some(edit) = &app.ui.tabs_panel.edit {
        crate::edits::settle_open_preview(app, edit.id);
    }
    if let Err(e) = super::character::text_editing_kept(app) {
        return Some(Err(e));
    }
    if !can(app, id) {
        return Some(Err(format!("{id} is not available")));
    }
    Some(match id {
        CLEAR_ALL => super::paragraph::run_on_paragraphs(app, "text.tabs.clear", json!({})),
        DELETE_TAB => delete_tab(app),
        _ => repeat_tab(app),
    })
}

/// Set `stops` as the panel's stops.
fn set_stops(app: &mut VectorcraftApp, stops: &[TabStop]) -> Result<Value, String> {
    apply(app, stops).then_some(Value::Null).ok_or_else(|| "the tab stops were not set".to_string())
}

/// Remove the picked stop; the pick moves to the new last stop when it was the last.
fn delete_tab(app: &mut VectorcraftApp) -> Result<Value, String> {
    let (node, para, _) = current_para(app).ok_or("no text")?;
    let target = shown_stop_target(app, &node);
    let mut stops = para.tabs;
    let at = app.ui.tabs_panel.stop_for(target, &stops);
    if at >= stops.len() {
        return Err("no tab stop to delete".into());
    }
    stops.remove(at);
    let done = set_stops(app, &stops)?;
    app.ui.tabs_panel.select_stop(target, at.min(stops.len().saturating_sub(1)));
    Ok(done)
}

/// Copies of the picked stop across the ruler, spaced by its distance from the previous stop, or
/// from the paragraph's left indent plus its list level's indent when it is the first stop. The
/// copies stop at the 256-stop limit, which the status bar then shows.
fn repeat_tab(app: &mut VectorcraftApp) -> Result<Value, String> {
    let (node, para, _) = current_para(app).ok_or("no text")?;
    let mut stops = para.tabs;
    let at = app.ui.tabs_panel.stop_for(shown_stop_target(app, &node), &stops);
    let base = stops.get(at).cloned().ok_or("no tab stop to repeat")?;
    let previous = at.checked_sub(1).and_then(|p| stops.get(p)).map(|s| s.position);
    let step = match previous {
        None => (base.position - para.left_indent).abs(),
        Some(previous) => base.position - previous,
    }
    .max(1.0);
    stops.truncate(at + 1);
    let max = TabStop::MAX_STOPS;
    let mut pos = base.position + step;
    while pos <= base.position + step * 20.0 && pos < 2000.0 {
        if stops.len() >= max {
            app.status(format!("at most {max} tab stops"));
            break;
        }
        stops.push(TabStop { position: pos, ..base.clone() });
        pos += step;
    }
    set_stops(app, &stops)
}

#[cfg(test)]
mod tests;
