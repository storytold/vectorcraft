//! The Type tools: Type (T), Area Type and Type on a Path.
//!
//! Type: click places point type, drag draws an area-type frame, clicking into existing text
//! places the caret, and a click on a path's outline makes type in or along it: area type inside a
//! closed path and type on a path along an open one, as the reference app's Type tool does ("Select
//! the Type tool […] and click anywhere on the object's path", [Create text](https://web.archive.org/web/20220127090642/https://helpx.adobe.com/illustrator/using/creating-text.html);
//! "To create horizontal text along a path, select the Type tool or the Type On A Path tool […] If
//! the path is closed, rather than open, you must use the Type On A Path tool", [Create type on a
//! path](https://web.archive.org/web/20220127090635/https://helpx.adobe.com/illustrator/using/creating-type-path.html)),
//! Alt or not: type along a closed path stays with Type on a Path.
//! Area Type / Type on a Path: click a path to turn it into a text frame or a baseline
//! (`text.createInPath`). Type along a path takes the side of it the pointer is on
//! ([`side::PathSide`]), and while the pointer hovers, the canvas outlines the path the click would
//! use and shows that side ([`Tool::hover_object`]). Over type that a click would edit, the canvas
//! shows that type's baselines, and no Smart Guides show. While type is being edited, a click that lands
//! on no type only ends the editing, and the next click makes new type. Point type placed by a click and left
//! empty is discarded when editing ends (`text.discardEmpty`); frames keep their shape. Where new
//! type goes (the click, the frame's corners) snaps to Smart Guides ([`DrawSnap`]), hovering too.
//! While no type is being edited, a press with Shift held makes the new type with the tool's
//! horizontal or vertical counterpart, and a press with Alt (Option) held makes it with Type on a
//! Path in place of Area Type or the reverse ([`TypeTool::acting`]); the pointer shows that tool.
//! A click on an in port or out port of selected type ends the editing and loads the pointer with
//! the type's text, which the next click or drag threads as with the Selection tool
//! ([`LoadedText`]); a double-click on a threaded port breaks the thread there.
//!
//! While editing: caret movement by character / word (Cmd or Alt) / line (Up/Down) / line ends
//! (Home/End; Cmd = whole text), Shift extends the selection, drag selects, double-click selects a
//! word and triple-click a paragraph, typing replaces the selection. Edits are coalesced into one
//! undo step per typing session: the tool keeps the styled runs locally and previews a single
//! `text.editRange` (the changed span, with its styled runs) against the session snapshot.
//! Styling a selected range goes through `text.setRangeStyle` (the Character panel reads the
//! selection from [`Tool::options`]); Alt+arrows step it by the Preferences › Type increments
//! (`type.step`). New type starts with placeholder text, selected, when Fill New Type Objects With
//! Placeholder Text is on. A space typed on its own after "1.", "1)", "A.", "A)", "*", "#", ">" or
//! "+" at the start of a paragraph in no list makes that paragraph a list (`text.startList`).
//!
//! IME: the marked text of a composition is part of the typing session (so it lays out in place),
//! underlined, until the IME commits it (it then goes through [`Tool::text_input`]) or clears it.

use std::borrow::Cow;
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};

use craft_geom::{BezPath, Homography, Point, Rect, Shape, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::hit::hit_test;
use vectorcraft_doc::text::TypeStyles;
use vectorcraft_doc::{CharStyle, Node, NodeId, NodeKind, QuoteContext, Quotes, TextKind, TextObject, TextRun, TypeFragment};
use vectorcraft_text::{FontDb, LayoutSharing, TextLayout, edit};

use crate::guides::DrawSnap;
use crate::{Action, Cursor, DrawingSelection, HoverTarget, Mods, Overlay, PointerEvent, PointerKind, SurroundingUnit, Tool, ToolContext, ToolKey};

mod loaded;
mod missing;
mod place;
mod plain;
mod ports;
mod side;
mod tool;

pub(crate) use loaded::{LoadedText, double_click_port};
pub use missing::MISSING_FONT_EDIT;
use missing::PendingEdit;
pub use place::{TypePlace, TypePlaces};
#[cfg(test)]
use plain::char_range_to_bytes;
use plain::common_affixes;
pub use plain::{step_key, surrounding_byte_ranges};
pub use ports::{PORT_RISE_PX, PORTS_MAX, Port, PortMarks, PortState, port_centre, port_states, ported, ports_shown, push_port, thread_ports};
pub(crate) use ports::{port_at, port_near};
use side::PathSide;

/// Which of the Type tools this is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Type,
    Area,
    OnPath,
}

/// A coalesced typing session: its starting text and formatting and its latest semantic state.
struct Typing {
    base: Vec<TextRun>,
    cur: Vec<TextRun>,
    base_paras: Vec<vectorcraft_doc::ParaStyle>,
    base_ruby: Vec<vectorcraft_doc::RubySpan>,
    /// Paragraph attributes and ruby after the latest edit, including an unapplied preview.
    paras: Vec<vectorcraft_doc::ParaStyle>,
    ruby: Vec<vectorcraft_doc::RubySpan>,
    /// The first byte any edit of the session touched (the text before it is unchanged): the
    /// previewed span starts no later, so Return at a paragraph's end splits that paragraph (its
    /// style continues), not the next one.
    lo: usize,
    /// The other frames of the story whose text the session removed: it began by replacing the
    /// whole story that Select All selected ([`TypeTool::story`]).
    clear: Vec<NodeId>,
    /// The bytes at the end of the text that no edit of the session touched.
    tail: usize,
    /// Styled type was inserted, so canceling an IME composition must retain its formatting.
    pasted: bool,
}

impl Typing {
    /// A session on `t` that also removes the text of the frames in `clear`.
    fn new(t: &TextObject, clear: Vec<NodeId>) -> Self {
        Self {
            base: t.runs.clone(),
            cur: t.runs.clone(),
            base_paras: t.paragraph_styles(),
            base_ruby: t.ruby.clone(),
            paras: t.paragraph_styles(),
            ruby: t.ruby.clone(),
            lo: usize::MAX,
            clear,
            tail: usize::MAX,
            pasted: false,
        }
    }

    /// Restore the session's semantic text even when its preview has not reached the document.
    fn apply_to(&self, t: &mut TextObject) {
        t.runs.clone_from(&self.cur);
        t.set_paragraph_styles(self.paras.clone());
        t.ruby.clone_from(&self.ruby);
    }

    fn keep(&mut self, t: &TextObject) {
        self.cur.clone_from(&t.runs);
        self.paras = t.paragraph_styles();
        self.ruby.clone_from(&t.ruby);
    }

    /// An edit of bytes `a..b` of the text, `len` bytes long before it.
    fn touch(&mut self, a: usize, b: usize, len: usize) {
        self.lo = self.lo.min(a);
        self.tail = self.tail.min(len.saturating_sub(b));
    }

    /// Keep `after`, the edited object with the session's edits, and make the one preview for the
    /// whole session: the `text.editRange` params that make the changed span of `base` the one of
    /// `cur`, with its runs, and the text before and after the session with the byte where the span
    /// ends in each.
    fn preview(&mut self, id: NodeId, mut after: TextObject, styles: &TypeStyles) -> (Value, (String, usize), (String, usize)) {
        self.keep(&after);
        let base: String = self.base.iter().map(|r| r.text.as_str()).collect();
        let cur: String = self.cur.iter().map(|r| r.text.as_str()).collect();
        let (p, s) = common_affixes(&base, &cur, self.lo);
        let s = s.min(self.tail);
        let (from, to) = (base.len() - s, cur.len() - s);
        let runs = edit::slice_runs(&self.cur, p, to);
        let values = if runs.is_empty() { json!([]) } else { serde_json::to_value(&runs).unwrap_or(json!([])) };
        let mut params = json!({"id": id.0, "start": p, "end": from, "runs": values});
        if !self.clear.is_empty() {
            params["clear"] = json!(self.clear.iter().map(|f| f.0).collect::<Vec<_>>());
        }
        let paras: Vec<_> = after.paragraphs_in(p, to).map(|i| after.para_at(i).clone()).collect();
        params["paras"] = json!(paras);
        params["ruby"] = json!(after.ruby);
        if styles.holds_chars() {
            // The preview moves the characters around the span from the paragraph style they had
            // before the session to the one they are in now. Moved by one edit after another, an
            // override equal to a style on the way would have been taken for that style's value.
            let ruby = Some(std::mem::take(&mut after.ruby));
            after.runs.clone_from(&self.base);
            after.set_paragraph_styles(self.base_paras.clone());
            after.ruby.clone_from(&self.base_ruby);
            let new = edit::Replacement { runs: Some(&runs), paras: Some(paras), ruby, ..Default::default() };
            edit::replace_styled(&mut after, p, from, new, styles);
            self.keep(&after);
        }
        (params, (base, from), (cur, to))
    }
}

/// IME marked text inside the typing session, not yet committed.
#[derive(Clone, Debug, PartialEq)]
struct Preedit {
    /// Byte range of the marked text in the session's runs.
    range: Range<usize>,
    /// The clause being converted, in bytes relative to `range.start` (empty: the IME's cursor).
    active: Option<Range<usize>>,
}

/// A list that typed characters started ([`TypeTool::start_typed_list`]).
struct TypedList {
    /// The type object.
    id: NodeId,
    /// The bytes of the typed characters and the space: from the paragraph's start to the caret.
    start: usize,
    end: usize,
    /// The plain text with the typed characters, before the list started.
    text: String,
    list: vectorcraft_doc::text::ParaList,
}

/// An undo step that changed the text of the type object the tool edits, in the order the history
/// holds them. The plain text before and after it is kept as a hash. For a step the tool made (a
/// typing session or a typed list), `ends` holds the byte where the changed span ends before and
/// after it, so that Undo and Redo of the step put the caret there even where the change repeats
/// the characters next to it; a step a command from outside the tool made has none.
#[derive(Clone)]
struct OwnEdit {
    id: NodeId,
    before: u64,
    after: u64,
    ends: Option<(usize, usize)>,
    /// False once Undo took the step back, until Redo makes it again.
    done: bool,
}

/// What Undo and Redo change in the tool, and what a command that ends the edit clears, kept when a
/// `command.batch` begins so that a batch that fails and is rolled back puts it back
/// ([`TypeTool::batch_notice`]).
struct HistoryState {
    editing: Option<NodeId>,
    fresh: Option<NodeId>,
    before_new: Option<DrawingSelection>,
    story: Vec<NodeId>,
    prev_tool: Option<String>,
    caret: usize,
    anchor: usize,
    goal_x: Option<f64>,
    known: Option<(NodeId, String)>,
    look: Option<SeenLook>,
    edits: Vec<OwnEdit>,
    stepped: bool,
    preedit: Option<Preedit>,
}

/// A story's look ([`TypeTool::story_look`]) and the document revision it was taken at.
type SeenLook = ((u64, u64), u64);

/// Hashes what is written to it, so that a value's `Debug` text is hashed without being kept.
struct HashWriter(std::collections::hash_map::DefaultHasher);

impl std::fmt::Write for HashWriter {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        std::hash::Hasher::write(&mut self.0, s.as_bytes());
        Ok(())
    }
}

/// How many undo steps [`TypeTool::edits`] keeps.
const OWN_EDITS_MAX: usize = 256;

fn text_hash(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// A text's layout, keyed by [`vectorcraft_text::layout_inputs`] and the text.
type CachedLayout = ((u64, TextObject), Arc<TextLayout>);

/// The edited text's layout, with the [`LayoutSharing`] that makes the engine's edits share the
/// layouts they make while the tool keeps it.
type EditedLayout = (CachedLayout, LayoutSharing);

/// The layouts of the frames other than the edited one that the overlays draw (the ports of the
/// selected area type and type on a path, the other frames of a selected story), by frame, each
/// kept with the layout inputs and the text it was made from ([`TypeTool::frame_layout`]).
type FrameLayouts = std::collections::HashMap<NodeId, CachedLayout>;

/// The most other frames' layouts [`TypeTool::frames`] keeps: every port drawn ([`PORTS_MAX`])
/// and a long story's frames. The frames an overlays call draws past it are laid out on each call.
const FRAME_LAYOUTS_MAX: usize = 2_048;

/// Process-global Type-tool edit-session counter: the IME target's replacement epoch.
///
/// A per-tool counter restarts at zero when the tool is recreated (a document switch, File ›
/// Revert), while the document keeps its uid and node ids. The same `(document, node)` would then
/// receive an epoch a still-cached native IME context already used, violating the replacement
/// contract that an old context can never edit the new owner. Sessions are therefore numbered for
/// the process lifetime; the counter only stops changing after 2^64 sessions (unreachable).
/// A mutex (not an `AtomicU64`) keeps this available on wasm targets without 64-bit atomics.
static NEXT_EDIT_SESSION: Mutex<u64> = Mutex::new(0);

/// Return the next process-wide edit-session id. It saturates at `u64::MAX` instead of wrapping to
/// zero; the final id can repeat only after 2^64 sessions.
fn next_edit_session() -> u64 {
    let mut next = NEXT_EDIT_SESSION.lock().unwrap_or_else(PoisonError::into_inner);
    let session = next.checked_add(1).unwrap_or(u64::MAX);
    *next = session;
    session
}

#[derive(Default)]
pub struct TypeTool {
    vertical: bool,
    mode: Mode,
    /// The tool whose double-click on type chose this tool, which Escape and Cmd+Enter return to.
    /// The canvas sets it; choosing the Type tool another way (the toolbar) leaves it unset, and
    /// Escape then goes to the Selection tool. Clicks that end editing or move it to other text
    /// keep it. Choosing another tool clears it, and so does deactivating this tool when another
    /// document or another window of the document becomes active. The Eyedropper holds it with the
    /// highlighted characters and gives it back with them.
    prev_tool: Option<String>,
    /// Text object being edited.
    editing: Option<NodeId>,
    /// Monotonic identity of this edit session (the IME target's replacement epoch): it changes
    /// whenever editing starts afresh, including on the same text object, and never on ordinary
    /// edits or caret moves. Numbered process-wide ([`NEXT_EDIT_SESSION`]), so recreating the tool
    /// (File › Revert, a document switch) cannot reuse an epoch of the same document and node.
    edit_session: u64,
    /// The point type a click just placed (edited now): discarded if empty when editing ends.
    fresh: Option<NodeId>,
    /// What was selected before the tool made the type object being edited, selected again when
    /// editing ends while Select Newly Drawn Objects is off ([`crate::reselect_after_drawing`]).
    before_new: Option<DrawingSelection>,
    /// Caret and selection anchor (byte offsets into the plain text).
    caret: usize,
    anchor: usize,
    /// After Select All in a frame of threaded text: the story's frames in thread order then, the
    /// edited one included. While the selection is the edited frame's whole text and this holds the
    /// edited frame, the text of the other frames of its current thread is selected too. Empty
    /// otherwise.
    story: Vec<NodeId>,
    /// Horizontal position kept by Up/Down (text space).
    goal_x: Option<f64>,
    typing: Option<Typing>,
    preedit: Option<Preedit>,
    insert_font: Option<(String, String)>,
    ime_commit_style: Option<CharStyle>,

    /// Where the button went down, and where new type goes from there (snapped to Smart Guides).
    press: Option<(Point, Point)>,
    /// The other corner of an area dragged out (snapped).
    drag: Option<Point>,
    /// The Type tool the press acts as, with the keys held at the press ([`Self::acting`]).
    held: Option<(Mode, bool)>,
    /// Smart Guides for where new type goes.
    snap: DrawSnap,
    /// The press landed in the edited text: dragging selects.
    selecting: bool,
    /// The text a click on a port of selected type loaded, until a press threads it.
    loaded: Option<LoadedText>,
    /// Where the port press that loaded the text was, when it repeated a click there that had put the
    /// caret in: a double-click or triple-click there selects a word or a paragraph, and a drag from
    /// the press selects text.
    loaded_over_caret: Option<Point>,
    /// The next press edits the type under it, even on a port (the `editAtPress` option).
    edit_at_press: bool,
    /// This saves the edit target, caret, anchor, selected story and loaded text until the press ends.
    before_press: Option<BeforePress>,
    /// Click counting for double/triple click (position of the last click, count).
    clicks: (Option<Point>, u8),
    /// The copied type that a paste of its plain text brings with its formatting (the `copy`
    /// option).
    clipboard: TypeFragment,
    /// The copied type is the clipboard's and uses resources the document may lack (`clipboard` in
    /// the `copy` option): `text.paste` pastes it, which adds them. It holds the params that answer
    /// the paste's questions (`swatchConflict`, `profileMismatch`), empty when none was asked.
    from_clipboard: Option<serde_json::Map<String, Value>>,
    /// The `text.paste` the tool asked for, until it has run ([`Tool::notify`]).
    pasting: Option<Pasting>,
    /// Where the edit was before the `text.paste` that just ran, until the tool has been told where
    /// the edit went ([`PASTE_FOLLOWED`]).
    pasted_from: Option<EditPlace>,
    /// The pastes whose caret followed the text into another frame of the story, oldest first: where
    /// the edit was before each and where it went, so that Undo and Redo move it between the two.
    followed: Vec<(EditPlace, EditPlace)>,
    /// The list typed characters last started (`text.startList`), so that after Undo puts them back
    /// the caret goes on after them, and after Redo it goes back.
    listed: Option<TypedList>,
    /// The edited object's plain text as the tool last left or saw it, so that after Undo or Redo
    /// the caret goes to the end of the span the step changed.
    known: Option<(NodeId, String)>,
    /// How the edited story looked after the last Undo, Redo, command or paste into another frame, while
    /// `followed` has a paste. `None` once the tool has edited the text after that.
    look: Option<SeenLook>,
    /// The tool's own last undo steps, oldest first.
    edits: Vec<OwnEdit>,
    /// The command that ran was Undo or Redo ([`TypeTool::after_history_step`]).
    stepped: bool,
    /// The state at the start of each `command.batch` still running, innermost last.
    batches: Vec<HistoryState>,
    /// The edit of type set in fonts that aren't available whose question is open ([`missing`]).
    pending_edit: Option<PendingEdit>,
    /// The edited text's layout ([`Self::layout`]), dropped when editing ends.
    cache: Mutex<Option<EditedLayout>>,
    /// The other frames' layouts the last overlays drew ([`FrameLayouts`]): each overlays call
    /// keeps only the frames it draws.
    frames: Mutex<FrameLayouts>,
}

/// The command that pastes the clipboard's characters with their resources, and what the tool is
/// told once it has run.
const PASTE: &str = "text.paste";

/// What the tool is told after [`PASTE`], once the engine has moved the edit to the frame that the
/// pasted text ends in.
const PASTE_FOLLOWED: &str = "text.pasteFollowed";

/// What the tool is told right before [`PASTE`] runs, with what was typed before it in the document.
const PASTE_STARTS: &str = "text.pasteStarts";

/// Copied type on its way into the edited object through `text.paste`.
struct Pasting {
    id: NodeId,
    /// The object's plain text before the paste.
    text: String,
    /// The hash of the story's text and formatting before the paste ([`TypeTool::story_look`]).
    look: u64,
    /// Where the replaced text ends.
    end: usize,
    /// Where the pasted text ends.
    caret: usize,
}

/// Where the tool edited: the object, the caret, and the object's text.
#[derive(Clone, Copy)]
struct EditPlace {
    id: NodeId,
    caret: usize,
    /// The hash of the object's plain text then.
    text: u64,
    /// The hash of the whole story's text and formatting then ([`TypeTool::story_look`]).
    look: u64,
}

/// How far (screen px) inside area type's frame, or on the characters' side of a path, a port still
/// takes a press on a character.
const PORT_INSIDE_PX: f64 = 1.5;

/// How far apart (screen px) the clicks of a double-click can be.
const DOUBLE_CLICK_PX: f64 = 6.0;

/// Is `p` in the quad `q` of [`vectorcraft_text::selection_quads`]?
fn quad_contains(q: &[Point; 4], p: Point) -> bool {
    let (along, up, at) = (q[2] - q[3], q[0] - q[3], p - q[3]);
    (0.0..=along.hypot2()).contains(&at.dot(along)) && (0.0..=up.hypot2()).contains(&at.dot(up))
}

struct BeforePress {
    editing: Option<NodeId>,
    fresh: Option<NodeId>,
    before_new: Option<DrawingSelection>,
    caret: usize,
    anchor: usize,
    story: Vec<NodeId>,
    loaded: Option<LoadedText>,
}

impl TypeTool {
    pub(super) fn step_attribute(&mut self, cx: &ToolContext, key: ToolKey, mods: Mods, a: usize, b: usize, vertical: bool) -> Option<Vec<Action>> {
        if !mods.alt {
            return None;
        }
        let id = self.editing?;
        let story = !self.story_others(cx).is_empty();
        let (attribute, by) = plain::step_key(key, mods.shift, a == b && !story, vertical)?;
        let mut out = self.commit();
        let by = if mods.cmd { by * 5.0 } else { by };
        // With the whole story selected, `type.step` steps the text of every frame of it.
        let p = if story {
            json!({"attribute": attribute, "by": by})
        } else {
            // A recorded action steps the text selected when it plays.
            json!({"id": id.0, "start": a, "end": b, "typeSelection": true, "attribute": attribute, "by": by})
        };
        out.push(Action::Exec("type.step".into(), p));
        Some(out)
    }
    pub fn new(id: &str) -> Self {
        let mode = match id {
            "areaType" | "verticalAreaType" => Mode::Area,
            "typeOnPath" | "verticalTypeOnPath" => Mode::OnPath,
            _ => Mode::Type,
        };
        Self { mode, vertical: id.starts_with("vertical"), ..Default::default() }
    }

    /// The Type tool (which tool, and whether vertical) that a press with `mods` held acts as.
    /// While no type is being edited, Shift switches between the horizontal and the vertical tool,
    /// and Alt switches between Area Type and Type on a Path (the Type tool has no counterpart for
    /// Alt); both together do both. While type is being edited, it is the tool chosen.
    fn acting(&self, mods: Mods) -> (Mode, bool) {
        if self.editing.is_some() {
            return (self.mode, self.vertical);
        }
        let mode = match self.mode {
            Mode::Area if mods.alt => Mode::OnPath,
            Mode::OnPath if mods.alt => Mode::Area,
            mode => mode,
        };
        (mode, self.vertical != mods.shift)
    }

    fn text<'a>(cx: &'a ToolContext, id: NodeId) -> Option<&'a TextObject> {
        match &cx.doc.node(id)?.kind {
            NodeKind::Text(t) => Some(t),
            _ => None,
        }
    }

    /// Layout of `t`, cached by content (overlays run every frame) and by the fonts available (the
    /// web build adds fonts after startup) and the hyphenation exceptions. A new one is the layout the
    /// engine's edit of `t` shared ([`vectorcraft_text::shared_layout`]), when there is one.
    fn layout(&self, t: &TextObject) -> Arc<TextLayout> {
        let fonts = vectorcraft_text::layout_inputs();
        let mut c = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((((g, k), l), _)) = c.as_ref()
            && *g == fonts
            && k == t
        {
            return l.clone();
        }
        // Held before the layout kept until now is let go, so that the shared one stays.
        let sharing = LayoutSharing::begin();
        let l = vectorcraft_text::shared_layout(t).unwrap_or_else(|| Arc::new(vectorcraft_text::layout(FontDb::global(), t)));
        *c = Some((((fonts, t.clone()), l.clone()), sharing));
        l
    }

    /// Edit nothing: the edited text's layout goes too.
    fn edit_none(&mut self) {
        self.editing = None;
        *self.cache.get_mut().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// Layout of `t`, frame `id`, for an overlays call that draws a frame other than the edited
    /// one: the layout kept in `now` or `was` for `id` when it was made from the layout inputs
    /// `fonts` and the same text, otherwise a new one. It is kept in `now` either way while `now`
    /// holds fewer than [`FRAME_LAYOUTS_MAX`].
    fn frame_layout(now: &mut FrameLayouts, was: &mut FrameLayouts, fonts: u64, id: NodeId, t: &TextObject) -> Arc<TextLayout> {
        if let Some(((g, k), l)) = now.get(&id)
            && *g == fonts
            && k == t
        {
            return l.clone();
        }
        let kept = match was.remove(&id) {
            Some(((g, k), l)) if g == fonts && &k == t => ((g, k), l),
            _ => ((fonts, t.clone()), Arc::new(vectorcraft_text::layout(FontDb::global(), t))),
        };
        let l = kept.1.clone();
        if now.len() < FRAME_LAYOUTS_MAX {
            now.insert(id, kept);
        }
        l
    }

    /// The edited text used to find word and paragraph boundaries for selection: the typing session's
    /// runs, or the document's current text when there is no live session or it has gone stale.
    fn plain(&self, cx: &ToolContext) -> String {
        let document = self.editing.and_then(|id| Self::text(cx, id));
        match &self.typing {
            // A session the document changed under is not the edited text any more: use the
            // document's own runs (word/paragraph selection must not index stale text).
            Some(ty) if !cx.deferred_text_preview && document.is_some_and(|t| ty.cur != t.runs) => {
                document.map(|t| t.plain_text()).unwrap_or_default()
            }
            Some(ty) => ty.cur.iter().map(|r| r.text.as_str()).collect(),
            None => document.map(|t| t.plain_text()).unwrap_or_default(),
        }
    }

    /// The edited plain text as borrowed run slices: the IME query copies only the bounded window
    /// it needs, never the whole document text. A typing session whose runs no longer match the
    /// document (an external edit) is not used; the document's runs are.
    fn plain_segments<'a>(&'a self, cx: &'a ToolContext) -> Option<Vec<&'a str>> {
        let id = self.editing?;
        let t = Self::text(cx, id)?;
        match &self.typing {
            Some(ty) if cx.deferred_text_preview || ty.cur == t.runs => Some(ty.cur.iter().map(|r| r.text.as_str()).collect()),
            _ => Some(t.runs.iter().map(|r| r.text.as_str()).collect()),
        }
    }

    /// The exact text [`Tool::text_input`] would insert for `s`: control characters removed, `\r`
    /// normalized to `\n`, and Typographer's Quotes applied to a straight quote. `None` when
    /// nothing would be inserted.
    fn input_text(&self, cx: &ToolContext, s: &str) -> Option<String> {
        let s: String = s.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).map(|c| if c == '\r' { '\n' } else { c }).collect();
        if s.is_empty() {
            return None;
        }
        // Use Typographer's Quotes (Document Setup): a typed straight quote becomes the document's
        // opening or closing quote, or an apostrophe, by the characters around it. A `”` typed alone
        // (the macOS Serbian Cyrillic layout's only double quote) becomes the opening quote where one
        // opens, and stays `”` where one closes.
        let setup = &cx.doc.setup;
        if setup.typographers_quotes {
            let mut chars = s.chars();
            if let (Some(c), None) = (chars.next(), chars.next()) {
                if matches!(c, '"' | '\'') {
                    let (mut before, next) = self.chars_around(cx);
                    return Some(setup.quotes.apply(&s, &mut before, next));
                }
                if cx.typed_from_keyboard
                    && let Some(q) = Quotes::typed_as_straight(c)
                {
                    let (mut before, next) = self.chars_around(cx);
                    if before.opens {
                        return Some(setup.quotes.apply(&q.to_string(), &mut before, next));
                    }
                }
            }
        }
        Some(s)
    }

    /// Where the closing single quote before the selection starts, when `s`, typed over the
    /// selection, begins with a letter that makes it an apostrophe
    /// ([`Quotes::closed_as_apostrophe`]), whatever the looks of the two.
    fn apostrophe_before(&self, cx: &ToolContext, s: &str) -> Option<usize> {
        let setup = &cx.doc.setup;
        if !cx.typed_from_keyboard || !setup.typographers_quotes {
            return None;
        }
        let (quotes, typed) = (&setup.quotes, s.chars().next());
        // With these quotes and this character no letter before the quote makes an apostrophe, so the
        // text is not read.
        if !quotes.closed_as_apostrophe(Some('a'), quotes.single[1], typed) {
            return None;
        }
        let [.., before, Some(quote)] = self.chars_around(cx).0.chars else { return None };
        if !quotes.closed_as_apostrophe(before, quote, typed) {
            return None;
        }
        let t = self.edited(cx)?;
        // An edit from elsewhere can leave the selection past the end of a text that is now shorter,
        // or inside a character. A selection that starts inside the quote is edited from before it,
        // so the quote stays.
        edit::floor_run_char(&t.runs, self.sel().0).checked_sub(quote.len_utf8())
    }

    /// The edited plain text before the selection, as a quote typed there sees it, and the character
    /// after the selection, read run by run without copying the text. A selection end inside a
    /// character counts as one before it, where the edit is made.
    fn chars_around(&self, cx: &ToolContext) -> (QuoteContext, Option<char>) {
        let (start, end) = self.sel();
        let mut before = QuoteContext::default();
        let mut at = 0usize;
        for c in self.plain_segments(cx).unwrap_or_default().into_iter().flat_map(str::chars) {
            at += c.len_utf8();
            if at <= start {
                cx.doc.setup.quotes.read(c, &mut before);
            } else if at > end {
                return (before, Some(c));
            }
        }
        (before, None)
    }

    /// The edited object as it currently is (with the typing session's runs). A session the
    /// document changed under is dropped: the document's own runs win. An unapplied typing
    /// preview still uses the session's runs.
    fn current(&self, cx: &ToolContext) -> Option<TextObject> {
        self.edited(cx).map(Cow::into_owned)
    }

    /// [`Self::current`] without a copy while no typing session changes the object.
    fn edited<'a>(&self, cx: &'a ToolContext) -> Option<Cow<'a, TextObject>> {
        let t = Self::text(cx, self.editing?)?;
        match &self.typing {
            Some(ty) if cx.deferred_text_preview || ty.cur == t.runs => {
                let mut t = t.clone();
                ty.apply_to(&mut t);
                Some(Cow::Owned(t))
            }
            _ => Some(Cow::Borrowed(t)),
        }
    }

    fn sel(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    /// End the typing session (one undo step). Marked text left by an IME stays as typed (as
    /// clicking away from a composition does in macOS text views); the UI interrupts the IME.
    fn commit(&mut self) -> Vec<Action> {
        self.preedit = None;
        if self.typing.take().is_some() { vec![Action::Commit] } else { vec![] }
    }

    /// Stop editing. Point type a click placed that is still empty is discarded, with the steps
    /// since its click (`text.discardEmpty`).
    fn finish(&mut self, cx: &ToolContext) -> Vec<Action> {
        let mut out = self.commit();
        let before = self.before_new.take();
        if let Some(id) = self.fresh.take()
            && self.editing == Some(id)
            && Self::text(cx, id).is_some_and(|t| matches!(t.kind, TextKind::Point) && edit::runs_len(&t.runs) == 0)
        {
            out.push(Action::Exec("text.discardEmpty".into(), json!({"id": id.0})));
        }
        // Type the tool made, now finished or discarded, leaves the selection from before it with
        // the preference off.
        if let (Some(before), Some(id)) = (before, self.editing) {
            out.extend(crate::reselect_after_drawing(cx, before, id, None));
        }
        self.edit_none();
        self.story.clear();
        self.selecting = false;
        self.goal_x = None;
        out
    }

    /// Stop editing and go back to the tool whose double-click on type chose this tool (or to the
    /// Selection tool when none did), and leave the type selected.
    fn end_editing(&mut self, cx: &ToolContext) -> Vec<Action> {
        let target = self.prev_tool.take().unwrap_or_else(|| "selection".into());
        let mut out = self.finish(cx);
        out.push(Action::SwitchTool(target));
        out
    }

    /// Enter types a line break, and Shift+Enter types a forced line break. Cmd+Enter (Ctrl+Enter on
    /// Windows and Linux) ends editing as Escape does and keeps the typed text. `Mods` does not tell
    /// Ctrl apart from Cmd+Ctrl, so Cmd+Ctrl+Enter on macOS ends editing too.
    fn enter(&mut self, cx: &ToolContext, mods: Mods) -> Vec<Action> {
        if mods.cmd && !mods.shift && !mods.alt {
            return self.end_editing(cx);
        }
        self.replace(cx, if mods.shift { "\u{2028}" } else { "\n" }, None)
    }

    /// Replace the selection with `insert` (or with the copied type `styled`) inside the typing
    /// session.
    fn replace(&mut self, cx: &ToolContext, insert: &str, styled: Option<TypeFragment>) -> Vec<Action> {
        self.replace_after(cx, None, insert, styled)
    }

    /// [`Self::replace`], where the quote from byte `quote` to the selection
    /// ([`Self::apostrophe_before`]) first becomes `’`. That is an edit of its own, so ruby that
    /// ends with the quote does not grow over the inserted text.
    fn replace_after(&mut self, cx: &ToolContext, quote: Option<usize>, insert: &str, styled: Option<TypeFragment>) -> Vec<Action> {
        let Some(id) = self.editing else { return vec![] };
        let pending = cx.deferred_text_preview.then(|| self.current(cx)).flatten();
        let Some(t) = pending.as_ref().or_else(|| Self::text(cx, id)) else {
            self.edit_none();
            return vec![];
        };
        let mut out = vec![];
        // The whole story is selected: the edit replaces it, so the other frames' text goes too, in
        // a typing session of its own.
        let others = self.story_others(cx);
        self.story.clear();
        // The document changed under us (undo, a panel edit): start a new session.
        if self.typing.as_ref().is_some_and(|ty| ty.cur != t.runs || !others.is_empty()) {
            out.push(Action::Commit);
            self.typing = None;
            self.preedit = None;
        }
        let fresh = self.typing.is_none();
        let mut ty = self.typing.take().unwrap_or_else(|| Typing::new(t, others));
        let len = edit::runs_len(&ty.cur);
        let (a, b) = self.sel();
        let (mut a, mut b) = (edit::floor_run_char(&ty.cur, a), edit::floor_run_char(&ty.cur, b));
        ty.touch(quote.map_or(a, |q| q.min(a)), b, len);
        // The document may still hold the text from before a deferred preview.
        let mut after = t.clone();
        ty.apply_to(&mut after);
        let unedited = (fresh && ty.clear.is_empty()).then(|| after.clone());
        let styles = TypeStyles::of(cx.doc);
        if let Some(quote) = quote {
            let selected = b - a;
            a = edit::replace_plain(&mut after, quote, a, "’", &styles);
            b = a + selected;
        }
        let around = edit::ParagraphEdit::of(&after, a, b);
        let plain = styled.as_ref().is_none_or(|f| f.runs.is_empty());
        let caret = match styled {
            Some(f) => {
                ty.pasted = true;
                // The last paragraph goes on in the later frames of the story whose text the
                // session does not remove.
                let later = cx.doc.story_of(id).into_iter().skip_while(|f| *f != id).skip(1).filter(|f| !ty.clear.contains(f));
                let continues = vectorcraft_text::thread::joins_later(later.filter_map(|f| Self::text(cx, f)));
                edit::paste_range(&mut after, a, b, &f, continues)
            }
            None => edit::replace_text(&mut after, a, b, insert, None),
        };
        around.follow(&mut after, caret, plain, &styles);
        self.caret = caret;
        self.anchor = caret;
        self.goal_x = None;
        // Replacing the selection with the same type edits nothing: no session begins, and a dialog's preview stays on
        // show.
        if unedited.is_some_and(|t| t == after) {
            self.known = Some((id, after.plain_text()));
            return out;
        }
        if fresh {
            out.push(Action::Begin("Typing".into()));
        }
        let (params, before, now) = ty.preview(id, after, &styles);
        self.typing = Some(ty);
        out.push(Action::Preview("text.editRange".into(), params));
        self.note_edit(fresh, id, (&before.0, before.1), (&now.0, now.1));
        out
    }

    /// Replace the selection with the clipboard's characters and add the resources they use to the
    /// document (`text.paste`), as an undo step of its own. The caret and the selection stay where
    /// they are until the command has run ([`Self::pasted`]), so a paste that fails keeps them.
    fn paste_with_resources(&mut self, cx: &ToolContext) -> Vec<Action> {
        let (Some(id), Some(t)) = (self.editing, self.current(cx)) else { return self.replace(cx, "", None) };
        let text = t.plain_text();
        let (start, end) = self.sel();
        let (start, end) = (edit::floor_char(&text, start), edit::floor_char(&text, end));
        let clear: Vec<u64> = self.story_others(cx).iter().map(|f| f.0).collect();
        let mut out = self.commit();
        // What was typed before goes into the document first, and [`PASTE_STARTS`] takes the look then.
        self.pasting = Some(Pasting { id, caret: start + self.clipboard.text().len(), text, look: 0, end });
        let mut params = json!({"id": id.0, "start": start, "end": end, "clear": clear});
        if let (Some(params), Some(answers)) = (params.as_object_mut(), &self.from_clipboard) {
            params.extend(answers.clone());
        }
        out.push(Action::Exec(PASTE.into(), params));
        out.push(Action::Notify(PASTE.into()));
        out
    }

    /// `text.paste` put copied type into the edited object: the caret goes after it.
    fn pasted(&mut self, cx: &ToolContext) {
        let Some(paste) = self.pasting.take().filter(|p| self.editing == Some(p.id)) else { return };
        let id = paste.id;
        let Some(text) = Self::text(cx, id).map(TextObject::plain_text) else { return };
        self.caret = edit::floor_char(&text, paste.caret);
        self.anchor = self.caret;
        self.story.clear();
        self.goal_x = None;
        self.pasted_from = Some(EditPlace { id, caret: paste.end, text: text_hash(&paste.text), look: paste.look });
        if text == paste.text {
            (self.known, self.look) = (Some((id, text)), None);
        } else {
            self.note_edit(true, id, (&paste.text, paste.end), (&text, self.caret));
        }
    }

    /// `text.paste` is about to run: the story looks now as Undo of it leaves it.
    fn paste_starts(&mut self, cx: &ToolContext) {
        if let Some(paste) = &mut self.pasting {
            paste.look = Self::story_look(cx, paste.id);
        }
    }

    /// The edit is in the frame that the text pasted last ends in: when that is another frame than
    /// the one pasted into, note it. A paste that left the story as it was made no step to note.
    fn paste_followed(&mut self, cx: &ToolContext) {
        let (Some(from), Some(id)) = (self.pasted_from.take(), self.editing) else { return };
        if id == from.id {
            return self.note_look(cx);
        }
        let Some(text) = Self::text(cx, id).map(|t| text_hash(&t.plain_text())) else { return };
        let look = Self::story_look(cx, id);
        if look != from.look {
            if self.followed.len() >= OWN_EDITS_MAX {
                self.followed.remove(0);
            }
            self.followed.push((from, EditPlace { id, caret: self.caret, text, look }));
        }
        self.remember(cx);
    }

    /// After Undo of a paste whose caret followed the text into another frame, the edit goes back to
    /// the frame pasted into, and after Redo to the other frame → whether it did. The text and the
    /// formatting of the story before and after the step tell which paste it was, so another step, such
    /// as a style given to the pasted text, leaves the edit where it is.
    fn follow_step(&mut self, cx: &ToolContext, undo: bool) -> bool {
        let Some(id) = self.editing.filter(|_| !self.followed.is_empty()) else { return false };
        let Some((_, was)) = self.look else { return false };
        let now = Self::story_look(cx, id);
        let step = self.followed.iter().rfind(|(from, to)| {
            let (left, entered) = if undo { (to, from) } else { (from, to) };
            left.id == id && left.look == was && entered.look == now
        });
        let Some((from, to)) = step.copied() else { return false };
        let entered = if undo { from } else { to };
        if !Self::is_selected(cx, entered.id) {
            return false;
        }
        if let Some(e) = self.edits.iter_mut().rfind(|e| e.done == undo && e.id == from.id && e.before == from.text) {
            e.done = !undo;
        }
        self.start_editing(entered.id, entered.caret);
        self.remember(cx);
        true
    }

    /// The hash of the text and formatting of the story `id` belongs to: each frame's runs, ruby and
    /// paragraph styles.
    fn story_look(cx: &ToolContext, id: NodeId) -> u64 {
        use std::fmt::Write as _;
        use std::hash::Hasher as _;
        let frames: Vec<_> = cx.doc.story_of(id).into_iter().map(|f| Self::text(cx, f).map(|t| (&t.runs, &t.ruby, &t.para, &t.paras))).collect();
        let mut out = HashWriter(Default::default());
        // A `HashWriter` takes every write.
        let _ = write!(out, "{frames:?}");
        out.0.finish()
    }

    /// Whether `id` or a group or layer that holds it is selected.
    fn is_selected(cx: &ToolContext, id: NodeId) -> bool {
        let mut at = Some(id).filter(|i| cx.doc.node(*i).is_some());
        while let Some(i) = at {
            if cx.selection.contains(i) {
                return true;
            }
            at = cx.doc.parent_of(i);
        }
        false
    }

    /// The copied type as the edited object stores it: at the object's scale, linked only to
    /// paragraph styles the document has. Its inline graphics get the art bounds the document's
    /// symbols give them, which the `copy` option does not carry, so they equal the object's own.
    fn copied_type(&self, cx: &ToolContext) -> TypeFragment {
        let mut f = self.clipboard.clone();
        cx.doc.resolve_runs_inline(&mut f.runs);
        for para in &mut f.paras {
            if para.style_name.as_ref().is_some_and(|name| !cx.doc.para_styles.iter().any(|s| s.name == *name)) {
                para.style_name = None;
            }
        }
        let (a, b) = self.sel();
        let at = if a == b { a.saturating_sub(1) } else { a };
        match self.current(cx) {
            Some(t) => t.fragment_from_document_at(f, at),
            None => f,
        }
    }

    /// Tab (`by` 1) or Shift+Tab (`by` -1) in type `t` (plain text `text`) with the selection
    /// `a..b`: with the caret at the start of a list paragraph, the `text.setFormat` that moves the
    /// paragraph a level down or up (none at the first or the last level: the key then does
    /// nothing). None when the caret is anywhere else, the selection holds characters, or the
    /// paragraph is in no list. The start of a threaded frame whose first paragraph continues from
    /// the frame before ([`TextObject::first_para_continues`]) is not the start of a paragraph.
    fn list_level_step(&self, t: &TextObject, text: &str, a: usize, b: usize, by: i32) -> Option<Vec<Action>> {
        let id = self.editing?;
        if a != b || edit::paragraph_at(text, a).start != a || (a == 0 && t.first_para_continues) {
            return None;
        }
        let para = text.get(..a)?.matches('\n').count();
        let list = t.para_at(para).list?;
        let level = i32::try_from(list.depth()).ok()? + by;
        let max = i32::try_from(vectorcraft_doc::text::LIST_LEVELS).ok()?;
        if !(1..=max).contains(&level) {
            return Some(vec![]);
        }
        Some(vec![Action::Exec("text.setFormat".into(), json!({"id": id.0, "start": a, "end": a, "typeSelection": true, "listLevel": level}))])
    }

    /// Tab (Shift+Tab with `shift`) in type `t` (plain text `text`) with the selection `a..b`: with
    /// the caret at the start of a list paragraph, it moves the paragraph a level down or up
    /// ([`Self::list_level_step`]); anywhere else Tab inserts a tab.
    fn tab(&mut self, cx: &ToolContext, t: &TextObject, text: &str, (a, b): (usize, usize), shift: bool) -> Vec<Action> {
        match self.list_level_step(t, text, a, b, if shift { -1 } else { 1 }) {
            // At the first or the last level the key does nothing, and the typing goes on.
            Some(step) if step.is_empty() => step,
            Some(step) => {
                let mut out = self.commit();
                out.extend(step);
                out
            }
            None => self.replace(cx, "\t", None),
        }
    }

    /// The other frames whose whole text is selected along with the edited frame's after Select
    /// All in threaded text ([`Self::story`]), read from the document's current thread: none once
    /// the selection is not all of the edited frame's text.
    fn story_others(&self, cx: &ToolContext) -> Vec<NodeId> {
        let Some(id) = self.editing.filter(|id| self.story.contains(id)) else { return vec![] };
        let Some(t) = Self::text(cx, id) else { return vec![] };
        let (a, b) = self.sel();
        if a != 0 || b < edit::runs_len(&t.runs) {
            return vec![];
        }
        cx.doc.story_of(id).into_iter().filter(|f| *f != id).collect()
    }

    /// Whether the whole story is selected ([`Self::story_others`]) and its other frames hold text.
    /// The story stays selected when the edited frame holds no text, as after a frame threaded in
    /// before it took the text.
    fn story_selected(&self, cx: &ToolContext) -> bool {
        self.story_others(cx).into_iter().any(|f| Self::text(cx, f).is_some_and(|o| edit::runs_len(&o.runs) > 0))
    }

    /// Put back the caret and anchor `selected` that a key clamped to the edited frame's text, when
    /// the key leaves the whole story selected.
    fn keep_story_offsets(&mut self, story: bool, selected: (usize, usize)) {
        if story {
            (self.caret, self.anchor) = selected;
        }
    }

    /// Move the caret (Shift keeps the anchor). Moving ends the typing session.
    fn move_to(&mut self, byte: usize, extend: bool) -> Vec<Action> {
        let out = self.commit();
        self.caret = byte;
        if !extend {
            self.anchor = byte;
        }
        self.listed = None;
        self.story.clear();
        out
    }

    /// Begin a new edit session for `id` at `caret`, assigning a fresh session id and clearing typing,
    /// pre-edit and goal state.
    fn start_editing(&mut self, id: NodeId, caret: usize) {
        self.edit_session = next_edit_session();
        self.editing = Some(id);
        self.fresh = None;
        self.listed = None;
        (self.known, self.look) = (None, None);
        self.caret = caret;
        self.anchor = caret;
        self.story.clear();
        self.goal_x = None;
        self.typing = None;
        self.preedit = None;
        self.loaded = None;
    }

    /// Typed list detection, after a space typed on its own at the caret: when the characters
    /// from the start of the caret's paragraph up to it start a list ([`TextObject::typed_list_at`]),
    /// the typing session ends as one undo step with those characters, and `text.startList`
    /// removes them and makes the paragraph a list as the next one, so one Undo puts them back.
    /// With Type › Start Lists From Typed Markers off, the characters stay as typed.
    fn start_typed_list(&mut self, cx: &ToolContext) -> Vec<Action> {
        if !cx.typed_lists {
            return vec![];
        }
        let (Some(id), Some(ty)) = (self.editing, &self.typing) else { return vec![] };
        let Some(mut t) = Self::text(cx, id).cloned() else { return vec![] };
        // The document does not have the space yet (its preview is applied after this input).
        ty.apply_to(&mut t);
        let at = self.caret;
        let Some((start, list)) = t.typed_list_at(at) else { return vec![] };
        let mut out = self.commit();
        out.push(Action::Exec("text.startList".into(), json!({"id": id.0, "at": at})));
        self.caret = start;
        self.anchor = start;
        let text = t.plain_text();
        if let Some(listed) = text.get(..start).zip(text.get(at..)).map(|(a, b)| format!("{a}{b}")) {
            self.note_edit(true, id, (&text, at), (&listed, start));
        }
        self.listed = Some(TypedList { id, start, end: at, text, list });
        out
    }

    /// Note the edited object's text as it is in the document now.
    fn remember(&mut self, cx: &ToolContext) {
        self.known = self.editing.and_then(|id| Some((id, Self::text(cx, id)?.plain_text())));
        self.note_look(cx);
    }

    /// Note how the edited story looks in the document now, while a paste is there to follow.
    fn note_look(&mut self, cx: &ToolContext) {
        let Some(id) = self.editing.filter(|_| !self.followed.is_empty()) else {
            self.look = None;
            return;
        };
        if self.look.is_none_or(|(revision, _)| revision != cx.revision) {
            self.look = Some((cx.revision, Self::story_look(cx, id)));
        }
    }

    /// After a command from outside the tool: unless it was Undo or Redo, a command that changed
    /// the edited text recorded a step, which drops the steps Undo took back from Redo, so the tool
    /// drops them too and notes the step. A command that leaves the text as it was (a query) keeps
    /// them.
    fn after_outside_command(&mut self, cx: &ToolContext) {
        let stepped = std::mem::take(&mut self.stepped);
        let known = self.known.take();
        self.remember(cx);
        if stepped || known == self.known {
            return;
        }
        // Marked text with no typing session is a range of the text before the command.
        if self.typing.is_none() {
            self.preedit = None;
        }
        self.edits.retain(|e| e.done);
        if let (Some((was, old)), Some((id, new))) = (&known, &self.known)
            && was == id
        {
            let e = OwnEdit { id: *id, before: text_hash(old), after: text_hash(new), ends: None, done: true };
            self.push_edit(e);
        }
    }

    /// Note an undo step of the tool's own in `id`: the text before it and after it, each with the
    /// byte where the changed span ends. `fresh` starts a new step; otherwise the step the tool
    /// noted last grows (the typing session goes on). A new step drops the steps Undo took back,
    /// as the history drops them from Redo.
    fn note_edit(&mut self, fresh: bool, id: NodeId, before: (&str, usize), after: (&str, usize)) {
        let e = OwnEdit { id, before: text_hash(before.0), after: text_hash(after.0), ends: Some((before.1, after.1)), done: true };
        self.edits.retain(|e| e.done);
        match self.edits.last_mut() {
            Some(last) if !fresh && last.id == id && last.ends.is_some() => *last = e,
            _ => self.push_edit(e),
        }
        self.known = Some((id, after.0.to_string()));
        self.look = None;
    }

    fn push_edit(&mut self, e: OwnEdit) {
        if self.edits.len() >= OWN_EDITS_MAX {
            self.edits.remove(0);
        }
        self.edits.push(e);
    }

    /// After Undo or Redo, the caret goes to the end of the span the step changed in the edited
    /// text, with nothing selected. A step that leaves the text as it was (a formatting change)
    /// leaves the caret and the selection where they are, within the text. A paste that moved the
    /// edit to another frame moves it back ([`Self::follow_step`]).
    fn after_history_step(&mut self, cx: &ToolContext, undo: bool) {
        self.stepped = true;
        self.story.clear();
        // The marked text of an IME was in the text before the step.
        self.preedit = None;
        if self.follow_step(cx, undo) {
            return;
        }
        let Some(id) = self.editing else { return };
        let Some(text) = Self::text(cx, id).map(TextObject::plain_text) else { return };
        match self.known.take() {
            Some((known, old)) if known == id && old != text => {
                let (old_hash, new_hash) = (text_hash(&old), text_hash(&text));
                // Undo takes back the object's last step still made that changed its text, and Redo
                // makes again the one Undo took back last, when its texts match (a step that left
                // the text as it was does not come here). A step the tool made knows where its
                // span ends. Otherwise the text after the changed span is the common suffix (a
                // removal's span is empty).
                let changed = |e: &&mut OwnEdit| e.id == id && e.before != e.after;
                let step = if undo {
                    self.edits.iter_mut().rev().filter(|e| e.done).find(changed).filter(|e| (e.after, e.before) == (old_hash, new_hash))
                } else {
                    self.edits.iter_mut().filter(|e| !e.done).find(changed).filter(|e| (e.before, e.after) == (old_hash, new_hash))
                };
                let own = step.and_then(|e| {
                    e.done = !undo;
                    e.ends.map(|(before, after)| if undo { before } else { after })
                });
                self.caret = match own {
                    Some(end) => edit::floor_char(&text, end),
                    None => text.len() - common_affixes(&old, &text, usize::MAX).1,
                };
                self.anchor = self.caret;
                self.goal_x = None;
            }
            _ => {
                self.caret = edit::floor_char(&text, self.caret);
                self.anchor = edit::floor_char(&text, self.anchor);
            }
        }
        self.known = Some((id, text));
        self.note_look(cx);
    }

    /// The edited text was laid out again in the fonts now, which is no undo step (a threaded story
    /// flowed again between its frames): the caret and the selection stay within the text, and the
    /// tool takes the text as it is now without noting a step (`take_text`). Within a `command.batch`,
    /// or after a command, it takes nothing: what the batch or command changed in the text is noted
    /// when it ends.
    fn after_relayout(&mut self, cx: &ToolContext, take_text: bool) {
        let Some(id) = self.editing else { return };
        let Some(text) = Self::text(cx, id).map(TextObject::plain_text) else { return };
        // Select All's whole story stays selected, however its frames' text flowed.
        let story = !self.story_others(cx).is_empty();
        let selected = (self.caret, self.anchor);
        self.caret = edit::floor_char(&text, self.caret);
        self.anchor = edit::floor_char(&text, self.anchor);
        self.keep_story_offsets(story, selected);
        self.goal_x = None;
        if take_text && self.batches.is_empty() {
            let now = Some((id, text));
            // Marked text with no typing session is a range of the text before the layout.
            if self.typing.is_none() && self.known != now {
                self.preedit = None;
            }
            self.known = now;
        }
    }

    /// A `command.batch` began (`batch.begin`), ended (`batch.end`), or failed and was rolled back
    /// (`batch.rollBack`). After a rollback, the edit the tool had at the batch's start goes on as it
    /// was then, also when a step ended it: type the tool made is still new, and the selection from
    /// before it and the tool to go back to are kept.
    fn batch_notice(&mut self, what: &str) {
        match what {
            "batch.begin" => self.batches.push(HistoryState {
                editing: self.editing,
                fresh: self.fresh,
                before_new: self.before_new.clone(),
                story: self.story.clone(),
                prev_tool: self.prev_tool.clone(),
                caret: self.caret,
                anchor: self.anchor,
                goal_x: self.goal_x,
                known: self.known.clone(),
                look: self.look,
                edits: self.edits.clone(),
                stepped: self.stepped,
                preedit: self.preedit.clone(),
            }),
            "batch.end" => {
                self.batches.pop();
            }
            "batch.rollBack" => {
                if let Some(s) = self.batches.pop()
                    && s.editing.is_some()
                {
                    // A step moved the edit to another frame (Change Case selects characters that
                    // flowed into the next frame) or ended it (Split Text replaces the type): the
                    // rollback puts the document back, and the edit goes back to the frame it was in.
                    if let Some(id) = s.editing.filter(|id| self.editing != Some(*id)) {
                        self.start_editing(id, s.caret);
                    }
                    (self.fresh, self.before_new, self.story, self.prev_tool) = (s.fresh, s.before_new, s.story, s.prev_tool);
                    (self.caret, self.anchor, self.goal_x) = (s.caret, s.anchor, s.goal_x);
                    (self.known, self.look, self.edits, self.stepped, self.preedit) = (s.known, s.look, s.edits, s.stepped, s.preedit);
                }
            }
            _ => {}
        }
    }

    /// After Undo of a list that typed characters started (and of what was typed after it), the
    /// text is as it was typed: the caret goes on after the characters. After Redo the text is as
    /// the list left it: the caret goes back to the paragraph's start.
    fn after_typed_list(&mut self, cx: &ToolContext) {
        let Some(l) = &self.listed else { return };
        if self.editing != Some(l.id) || self.typing.is_some() || self.caret != self.anchor {
            return;
        }
        let Some(t) = Self::text(cx, l.id) else { return };
        let (text, list) = (t.plain_text(), t.para_at(t.paragraphs_in(l.start, l.start).start).list);
        let listed_text = l.text.get(..l.start).zip(l.text.get(l.end..)).map(|(a, b)| format!("{a}{b}"));
        if text == l.text && list.is_none() {
            self.caret = l.end;
        } else if self.caret == l.end && Some(&text) == listed_text.as_ref() && list == Some(l.list) {
            self.caret = l.start;
        }
        self.anchor = self.caret;
    }

    fn point_type_projection(cx: &ToolContext, id: NodeId, t: &TextObject) -> Option<Homography> {
        if !matches!(t.kind, TextKind::Point) {
            return None;
        }
        cx.doc.node(id)?.projection()
    }

    /// Invert the placement of a blend key and the projection applied to point type before
    /// converting a canvas point to layout space.
    fn layout_point(cx: &ToolContext, id: NodeId, t: &TextObject, p: Point) -> Option<Point> {
        Self::unplaced(t, Self::point_type_projection(cx, id, t), crate::direct::to_stored(cx, id) * p)
    }

    /// `p`, a point in the document that holds type `n`, in the layout space of its text `t`. Any type in perspective
    /// is drawn through its projection.
    pub(crate) fn node_layout_point(n: &Node, t: &TextObject, p: Point) -> Option<Point> {
        Self::unplaced(t, n.projection(), p)
    }

    /// Take `p` back through the projection and the transform of `t`.
    pub(crate) fn unplaced(t: &TextObject, projection: Option<Homography>, p: Point) -> Option<Point> {
        let p = match projection {
            Some(h) => h.inverse()?.apply(p)?,
            None => p,
        };
        Some(t.xf.inverse() * p)
    }

    /// Display a layout point in document space, including the type's perspective.
    pub(crate) fn page_point(t: &TextObject, projection: Option<Homography>, p: Point) -> Option<Point> {
        let p = t.xf * p;
        match projection {
            Some(h) => h.apply(p),
            None => Some(p),
        }
    }

    /// Byte under `p` in the edited text if `p` is inside it ([`Self::in_edited`]).
    fn hit_edited(&self, cx: &ToolContext, p: Point) -> Option<usize> {
        let (t, lay, local) = self.in_edited(cx, p)?;
        Some(vectorcraft_text::hit_byte_of(&t, &lay, local))
    }

    /// The edited type, its layout and `p` in that layout, if `p` is inside the type: the box of area
    /// type's frame, or the layout bounds of other type. In area type and type on a path also outside these,
    /// on the letters and their strokes, where a click would edit this type ([`Self::type_under`]) and
    /// not type in front.
    fn in_edited<'a>(&self, cx: &'a ToolContext, p: Point) -> Option<(Cow<'a, TextObject>, Arc<TextLayout>, Point)> {
        let t = self.edited(cx)?;
        let editing = self.editing?;
        let local = Self::layout_point(cx, editing, &t, p)?;
        let lay = self.layout(&t);
        let tol = cx.tol(4.0);
        let within = |b: Rect| b.inflate(tol, tol).contains(local);
        let inside = match &t.kind {
            TextKind::Area { frame } => frame.bounds().is_some_and(within),
            _ => within(lay.bounds),
        };
        let inside = inside || !matches!(t.kind, TextKind::Point) && Self::type_under(cx, p).is_some_and(|(id, _)| id == editing);
        inside.then_some((t, lay, local))
    }

    fn select_word_or_para(&mut self, cx: &ToolContext, para: bool) {
        let s = self.plain(cx);
        let r = if para { edit::paragraph_at(&s, self.caret) } else { edit::word_at(&s, self.caret) };
        self.story.clear();
        self.anchor = r.start;
        self.caret = r.end;
    }

    /// The path whose outline is under `p`, and whether it is closed: within the isolated group
    /// being edited, and no guide while guides are hidden or locked ([`ToolContext::hit_options`]).
    fn path_at(cx: &ToolContext, p: Point) -> Option<(NodeId, bool)> {
        let h = hit_test(cx.doc, p, vectorcraft_doc::hit::HitOptions { tol: cx.tol(4.0), outline: true, ..cx.hit_options() })?;
        match &cx.doc.node(h.leaf)?.kind {
            NodeKind::Path { path, .. } => Some((h.leaf, path.is_closed())),
            _ => None,
        }
    }

    /// What a click at `p` with the tool acting as `mode` makes of the path there: the path, and
    /// whether the type goes along it (else inside it); None when it makes no type in a path. The
    /// Type tools set type inside a closed path and along an open one; Area Type needs a closed
    /// path and Type on a Path takes either.
    fn in_path(cx: &ToolContext, p: Point, mode: Mode) -> Option<(NodeId, bool)> {
        let (id, closed) = Self::path_at(cx, p)?;
        match mode {
            Mode::Type => Some((id, !closed)),
            Mode::Area => closed.then_some((id, false)),
            Mode::OnPath => Some((id, true)),
        }
    }

    /// [`Self::in_path`] for a click at `p` as the tool is now: None also while type is being
    /// edited, when the click only ends the editing, and over type, which the click edits.
    fn click_path(&self, cx: &ToolContext, p: Point, mode: Mode) -> Option<(NodeId, bool)> {
        if self.editing.is_some() {
            return None;
        }
        Self::in_path(cx, p, mode).filter(|_| Self::edit_target(cx, p).is_none())
    }

    /// The side of path `id` that a click at `p` sets type along it on.
    fn side_of(cx: &ToolContext, id: NodeId, p: Point) -> Option<PathSide> {
        match &cx.doc.node(id)?.kind {
            NodeKind::Path { path, .. } => PathSide::of(path, p),
            _ => None,
        }
    }

    /// The type a click at `p` edits: a click among the characters edits them, whatever Type Object
    /// Selection by Path Only says, and so does a click anywhere inside area type's frame.
    fn type_under<'a>(cx: &'a ToolContext, p: Point) -> Option<(NodeId, &'a TextObject)> {
        let opt = vectorcraft_doc::hit::HitOptions { type_path_only: false, area_type_interior: true, ..cx.hit_options() };
        let id = hit_test(cx.doc, p, opt)?.leaf;
        Self::text(cx, id).map(|t| (id, t))
    }

    /// [`Self::type_under`] with `p` in the type's layout, where a click at `p` puts the caret. None
    /// also for type whose placement does not lead back to its layout, which a click does not edit.
    fn edit_target<'a>(cx: &'a ToolContext, p: Point) -> Option<(NodeId, &'a TextObject, Point)> {
        let (id, t) = Self::type_under(cx, p)?;
        Some((id, t, Self::layout_point(cx, id, t, p)?))
    }

    /// The type a press at `p` starts to edit. None where the press moves the caret of the type
    /// being edited ([`Self::in_edited`]), which comes before type in front of it.
    fn edit_starts_in(&self, cx: &ToolContext, p: Point) -> Option<NodeId> {
        let (id, ..) = Self::edit_target(cx, p)?;
        (self.editing != Some(id) && self.in_edited(cx, p).is_none()).then_some(id)
    }

    /// Whether a press at `p` puts the caret in type, the type being edited or other type, and so
    /// makes no new type.
    fn puts_caret(&self, cx: &ToolContext, p: Point) -> bool {
        Self::edit_target(cx, p).is_some() || self.in_edited(cx, p).is_some()
    }

    /// Start editing the type under `p` with the caret there → the actions (ending the previous
    /// edit, selecting the type); None when no type is under `p` ([`Self::edit_target`]). When the
    /// story of that type is drawn in a font that isn't available as named and is not the story
    /// being edited, nothing starts yet: the action asks the UI to open the [`MISSING_FONT_EDIT`]
    /// question, and OK starts the edit ([`Self::resume_edit`]). The edited text's layout stays then,
    /// and the clicked type's is not kept.
    fn edit_at(&mut self, cx: &ToolContext, p: Point) -> Option<Vec<Action>> {
        self.pending_edit = None;
        let (id, t, local) = Self::edit_target(cx, p)?;
        let same_story = self.editing.is_some_and(|e| cx.doc.story_of(e).contains(&id));
        if !same_story {
            let fonts = missing::unavailable_fonts(cx.doc, id);
            if !fonts.0.is_empty() {
                let byte = vectorcraft_text::hit_byte_of(t, &vectorcraft_text::layout(FontDb::global(), t), local);
                let token = next_edit_session();
                self.pending_edit = Some(PendingEdit { token, revision: cx.revision, id, byte, accepted: false });
                self.clicks = (None, 0);
                return Some(vec![Action::Dialog(MISSING_FONT_EDIT.into(), missing::question(token, id, &fonts))]);
            }
        }
        let byte = vectorcraft_text::hit_byte_of(t, &self.layout(t), local);
        Some(self.begin_edit(cx, id, byte, p))
    }

    /// End the previous edit and edit type `id` with the caret at `byte` (clicked at `p`), selecting
    /// it → the actions.
    fn begin_edit(&mut self, cx: &ToolContext, id: NodeId, byte: usize, p: Point) -> Vec<Action> {
        // The click laid `id` out; ending the previous edit would let that layout go.
        let clicked = self.cache.get_mut().unwrap_or_else(PoisonError::into_inner).take();
        let mut out = self.finish(cx);
        *self.cache.get_mut().unwrap_or_else(PoisonError::into_inner) = clicked;
        self.start_editing(id, byte);
        self.remember(cx);
        self.clicks = (Some(p), 1);
        out.push(Action::Exec("select.set".into(), json!({"ids": [id.0]})));
        out
    }

    /// The text a press at `p` on a port of selected type loads. The characters come first: the ports
    /// of area type reach into its frame, and those of type on a closed path lie on the path along the
    /// characters. A press on a character there, more than [`PORT_INSIDE_PX`] on screen from the frame's side
    /// or the path, edits the text (None), and so does one on a character of other type: the type being
    /// edited, or the type a click there edits ([`Self::type_under`]).
    fn port_text(&self, cx: &ToolContext, p: Point) -> Option<LoadedText> {
        let text = LoadedText::at_port(cx, p)?;
        let id = text.source();
        let under = Self::type_under(cx, p).map(|(under, _)| under);
        if [self.editing, under].into_iter().flatten().any(|other| other != id && self.on_character(cx, other, p)) {
            return None;
        }
        let edited = self.current(cx).filter(|_| self.editing == Some(id));
        let t = edited.as_ref().or_else(|| Self::text(cx, id))?;
        let at = Self::layout_point(cx, id, t, p)?;
        // The layout distance along unit `normal` that is PORT_INSIDE_PX on screen from a line across it.
        let inside = |normal: Vec2| {
            let [a, b, c, d, ..] = t.xf.as_coeffs();
            let line = Vec2::new(c * normal.x - a * normal.y, d * normal.x - b * normal.y);
            cx.tol(PORT_INSIDE_PX) * line.hypot() / t.xf.determinant().abs()
        };
        let quads = || vectorcraft_text::selection_quads(&self.layout(t), 0, edit::runs_len(&t.runs));
        let over = if let TextKind::Area { frame } = &t.kind {
            let inside = inside(Vec2::new(1.0, 0.0));
            let within = Point::new(if text.before() { at.x - inside } else { at.x + inside }, at.y);
            // A space at a line's end can lie outside the frame, where the port takes the press.
            frame.bounds().is_some_and(|b| b.contains(within)) && quads().iter().any(|q| quad_contains(q, at))
        } else {
            let port = port_centre(t, if text.before() { Port::In } else { Port::Out }, cx.tol(1.0))?;
            let port = Self::layout_point(cx, id, t, port)?;
            // The characters' side of the path at the port.
            quads().iter().any(|q| {
                let up = (q[0] - q[3]).normalize();
                let side = (q[0].midpoint(q[2]) - port).dot(up).signum();
                quad_contains(q, at) && (at - port).dot(up) * side > inside(up)
            })
        };
        (!over).then_some(text)
    }

    /// Is `p` on a character of the type `id`?
    fn on_character(&self, cx: &ToolContext, id: NodeId, p: Point) -> bool {
        let edited = self.current(cx).filter(|_| self.editing == Some(id));
        let Some(t) = edited.as_ref().or_else(|| Self::text(cx, id)) else { return false };
        let Some(at) = Self::layout_point(cx, id, t, p) else { return false };
        vectorcraft_text::selection_quads(&self.layout(t), 0, edit::runs_len(&t.runs)).iter().any(|q| quad_contains(q, at))
    }

    /// A press on a port of selected type loads its text → the actions that end the edit in
    /// progress; None where there is no port. The type stays selected, so its ports stay to click:
    /// what was selected before the tool made it is not selected again.
    fn load_at(&mut self, cx: &ToolContext, p: Point) -> Option<Vec<Action>> {
        let text = self.port_text(cx, p)?;
        let repeated = self.editing == Some(text.source()) && self.clicks.0.is_some_and(|q| (q - p).hypot() <= cx.tol(DOUBLE_CLICK_PX));
        self.loaded_over_caret = repeated.then_some(p);
        self.clicks = (None, 0);
        self.pending_edit = None;
        self.before_new = None;
        self.snap.clear();
        let out = self.finish(cx);
        self.loaded = Some(text);
        Some(out)
    }

    /// Escape during a press that would make type cancels it: the release makes none, and type being
    /// edited stays in editing. With text loaded it drops the text. False when there was neither.
    fn cancel_press(&mut self) -> bool {
        if self.press.is_none() && self.loaded.is_none() {
            return false;
        }
        (self.press, self.held, self.drag, self.loaded) = (None, None, None, None);
        self.before_press = None;
        self.snap.clear();
        true
    }

    /// A drag or the release with text loaded ([`LoadedText::pointer`]). None with none loaded.
    fn move_loaded(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Option<Vec<Action>> {
        let (text, out) = self.loaded?.pointer(cx, ev);
        self.loaded = text;
        out
    }

    /// The double-click, or triple-click (`para`), at `p` whose last press loaded the text of the
    /// type the clicks before it edited: the text is put down, and the word or the paragraph there
    /// is selected. None after any other press.
    fn select_over_port(&mut self, cx: &ToolContext, p: Point, para: bool) -> Option<Vec<Action>> {
        let out = self.edit_over_port(cx, p, self.loaded_over_caret.is_some_and(|q| (q - p).hypot() <= cx.tol(DOUBLE_CLICK_PX)))?;
        self.select_word_or_para(cx, para);
        self.clicks = (Some(p), if para { 0 } else { 2 });
        Some(out)
    }

    /// A drag to `p` from a press on a port that repeated a click in the text there
    /// ([`Self::loaded_over_caret`]): the text is put down and the drag selects from the press. None
    /// for any other drag, and until it leaves the reach of a double-click.
    fn select_from_port(&mut self, cx: &ToolContext, p: Point) -> Option<Vec<Action>> {
        let press = self.loaded_over_caret.filter(|q| self.before_press.is_some() && (*q - p).hypot() > cx.tol(DOUBLE_CLICK_PX))?;
        let out = self.edit_over_port(cx, press, true)?;
        self.selecting = true;
        Some(out)
    }

    /// Put the loaded text down and edit the type it came from, with the caret at `p`, when `there`.
    fn edit_over_port(&mut self, cx: &ToolContext, p: Point, there: bool) -> Option<Vec<Action>> {
        let id = self.loaded.filter(|text| there && !text.pressed())?.source();
        let t = Self::text(cx, id)?;
        let byte = vectorcraft_text::hit_byte(&self.layout(t), Self::layout_point(cx, id, t, p)?);
        Some(self.begin_edit(cx, id, byte, p))
    }

    /// The answer to the [`MISSING_FONT_EDIT`] question whose token is `token`: OK (`ok`) lets the
    /// next [`Tool::poll`] start the edit, Cancel forgets it. An answer to another question is
    /// ignored.
    fn answer_edit(&mut self, token: u64, ok: bool) {
        let Some(e) = self.pending_edit.as_mut().filter(|e| e.token == token) else { return };
        if ok {
            e.accepted = true;
        } else {
            self.pending_edit = None;
        }
    }

    /// Start the edit OK accepted: the caret goes where the type was clicked. Nothing starts when
    /// the document changed since the question, or the type is gone.
    fn resume_edit(&mut self, cx: &ToolContext) -> Vec<Action> {
        let Some(e) = self.pending_edit.take_if(|e| e.accepted) else { return vec![] };
        if e.revision != cx.revision {
            return vec![];
        }
        let Some(t) = Self::text(cx, e.id) else { return vec![] };
        let text = t.plain_text();
        let mut byte = e.byte.min(text.len());
        while !text.is_char_boundary(byte) {
            byte -= 1;
        }
        let out = self.begin_edit(cx, e.id, byte, Point::ZERO);
        self.clicks = (None, 0);
        out
    }

    /// The button released after a press at `start` (new type goes at `at`). While type is being
    /// edited, a click that lands on no type only ends the editing; the next click makes new type
    /// (#2871). A drag that draws an area-type frame makes it either way.
    fn on_up(&mut self, cx: &ToolContext, start: Point, at: Point) -> Vec<Action> {
        let (mode, vertical) = self.held.take().unwrap_or((self.mode, self.vertical));
        // Click into existing text: place the caret.
        if let Some(out) = self.edit_at(cx, start) {
            return out;
        }
        let was_editing = self.editing.is_some_and(|id| Self::text(cx, id).is_some());
        let mut out = self.finish(cx);
        let drag = self.drag.take();
        // New type is set along General › Constrain Angle's axes (none at 0° or a whole turn): an
        // area's box measured along them, turned about its top-left corner, point type about its
        // first baseline's start.
        let axes = craft_geom::constrain_axes(cx.constrain_angle);
        let back = axes.map(|a| a.inverse());
        let area = drag
            .map(|d| match back {
                Some(b) => Rect::from_points(b * at, b * d),
                None => Rect::from_points(at, d),
            })
            .filter(|r| r.width() > cx.tol(6.0) && r.height() > cx.tol(6.0));
        if was_editing && area.is_none() {
            return out;
        }
        // What is selected when the new type is made: what ending the last edit selected again, or else
        // the selection now, without point type that ending the edit discards.
        self.before_new = Some(
            out.iter()
                .rev()
                .find_map(|a| match a {
                    Action::Reselect(before) => Some(before.as_ref().clone()),
                    _ => None,
                })
                .unwrap_or_else(|| {
                    let discarded = out.iter().find_map(|a| match a {
                        Action::Exec(c, p) if c == "text.discardEmpty" => p["id"].as_u64().map(NodeId),
                        _ => None,
                    });
                    let mut selection = cx.selection.clone();
                    if let Some(id) = discarded {
                        selection.remove(id);
                    }
                    DrawingSelection::new(cx.doc, selection)
                }),
        );
        // A click on a path: type in it or along it.
        if drag.is_none()
            && let Some((pid, on_path)) = Self::in_path(cx, start, mode)
        {
            let mode = if on_path { "onPath" } else { "area" };
            let mut params =
                json!({"path": pid.0, "mode": mode, "text": "", "at": [start.x, start.y], "vertical": vertical, "placeholder": cx.placeholder_text});
            if on_path {
                params["flip"] = json!(Self::side_of(cx, pid, start).is_some_and(|s| s.flip));
            }
            if let Some(attrs) = cx.new_type_attrs {
                params["attrs"] = json!(attrs);
            }
            out.push(Action::Exec("text.createInPath".into(), params));
            out.push(Action::Notify("text.editNew".into()));
            return out;
        }
        let mut params = match area {
            Some(r) => {
                let o = axes.map_or(r.origin(), |a| a * r.origin());
                json!({"x": o.x, "y": o.y, "text": "", "area": {"width": r.width(), "height": r.height()}})
            }
            None => json!({"x": at.x, "y": at.y, "text": ""}),
        };
        if let Some(rotation) = craft_geom::constrain_rotation(cx.constrain_angle) {
            params["rotation"] = json!(rotation);
        }
        params["vertical"] = json!(vertical);
        params["placeholder"] = json!(cx.placeholder_text);
        if let Some(attrs) = cx.new_type_attrs {
            params["attrs"] = json!(attrs);
        }
        out.push(Action::Exec("text.create".into(), params));
        out.push(Action::Notify("text.editNew".into()));
        out
    }

    /// Delete plain-text byte ranges in one typing session, shifting the caret, anchor and any
    /// pre-edit range so the selection's direction and the marked text are preserved.
    fn delete_ranges(&mut self, cx: &ToolContext, ranges: &[(usize, usize)]) -> Vec<Action> {
        let Some(id) = self.editing else { return vec![] };
        let pending = cx.deferred_text_preview.then(|| self.current(cx)).flatten();
        let Some(t) = pending.as_ref().or_else(|| Self::text(cx, id)) else {
            self.edit_none();
            return vec![];
        };
        let mut out = vec![];
        // The document changed under us (undo, a panel edit): start a new session.
        if self.typing.as_ref().is_some_and(|ty| ty.cur != t.runs) {
            out.push(Action::Commit);
            self.typing = None;
            // The marked text belonged to the replaced session; it must not be sliced out of the
            // new document text by a stale range.
            self.preedit = None;
        }
        let fresh = self.typing.is_none();
        if fresh {
            out.push(Action::Begin("Typing".into()));
        }
        let len = match &self.typing {
            Some(ty) => edit::runs_len(&ty.cur),
            None => edit::runs_len(&t.runs),
        };
        let mut sorted: Vec<(usize, usize)> = ranges.iter().map(|&(a, b)| (a.min(b).min(len), a.max(b).min(len))).filter(|(a, b)| a < b).collect();
        sorted.sort_unstable();
        if sorted.is_empty() {
            return out;
        }
        // Shift the selection ends and the pre-edit by the bytes removed before them. The ranges
        // lie outside the selection/pre-edit, so both ends move by the same preceding amount and
        // a reversed selection stays reversed.
        let shift = |at: usize| -> usize {
            let removed: usize = sorted.iter().map(|&(a, b)| if at >= b { b - a } else { at.saturating_sub(a) }).sum();
            at.saturating_sub(removed)
        };
        let (caret, anchor) = (self.caret.min(len), self.anchor.min(len));
        self.caret = shift(caret);
        self.anchor = shift(anchor);
        if let Some(p) = &mut self.preedit {
            p.range.start = shift(p.range.start.min(len));
            p.range.end = shift(p.range.end.min(len));
        }
        self.goal_x = None;
        let ty = self.typing.get_or_insert_with(|| Typing::new(t, vec![]));
        let mut after = t.clone();
        ty.apply_to(&mut after);
        // The one Preview below still makes the whole session one undo step.
        for &(a, b) in &sorted {
            ty.touch(a, b, len);
        }
        let edits: Vec<_> = sorted.iter().map(|&(a, b)| (a, b, "")).collect();
        let styles = TypeStyles::of(cx.doc);
        edit::replace_plain_each(&mut after, &edits, &styles);
        // One preview for the whole session, exactly as `replace` does.
        let (params, before, now) = ty.preview(id, after, &styles);
        out.push(Action::Preview("text.editRange".into(), params));
        self.note_edit(fresh, id, (&before.0, before.1), (&now.0, now.1));
        out
    }
}

#[cfg(test)]
mod tests;
