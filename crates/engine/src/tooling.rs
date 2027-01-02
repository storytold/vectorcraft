//! Hosting the active tool: pointer/key events → actions → commands.

use std::collections::HashSet;

use craft_geom::Point;
use serde_json::{Map, Value, json};
use vectorcraft_doc::{NodeId, NodeKind, Selection, TextKind};
use vectorcraft_render::effects::stroke::trim_key;
use vectorcraft_tools::distort::perspective::widget::{WidgetOptions, WidgetPlace};
use vectorcraft_tools::draw2::FEEDBACK;
use vectorcraft_tools::meshedit::MeshPointSelection;
use vectorcraft_tools::shape::MAX_CORNER_RADIUS;
use vectorcraft_tools::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey, plugin_tool, settings};

use crate::cmd::prefscmds::ReplacedPrefs;
use crate::interaction::MeshPickSnapshot;
use crate::session::TextAffinity;
use crate::{EngineError, Prefs, Result, Session};

/// Whether Smart Guides are active for the tools and for the canvas's modifier contract: both read
/// the same condition so a Ctrl press's meaning agrees with what the tools see.
pub fn smart_guides_active(prefs: &Prefs, view: &ViewInfo) -> bool {
    prefs.allow_snapping && view.smart_guides && !view.pixel_preview
}

/// A document as the canvas showed it ([`Session::shown_document`]).
#[derive(Clone, Debug)]
pub struct ShownDocument {
    uid: u64,
    revision: u64,
    doc: std::sync::Arc<vectorcraft_doc::Document>,
    selection: Selection,
}

/// The selection of the art a press was made on, when it held picked points, and the active document's
/// uid and revision, which moves with the selection, at the press.
pub(crate) struct ShownPicks {
    state: Option<(u64, u64)>,
    selection: Selection,
}

/// Whether `action` changes the selection: `Some(true)` when it keeps the rest of it, as a Shift-click or a click that
/// picks the key does.
fn changes_selection(action: &Action) -> Option<bool> {
    let Action::Exec(cmd, args) = action else { return None };
    match cmd.as_str() {
        "select.toggle" | "select.add" | "select.remove" | "select.key" => Some(true),
        "guide.select" => Some(args["toggle"] == true),
        cmd if cmd.starts_with("select.") => Some(matches!(args["mode"].as_str(), Some("toggle" | "add" | "subtract"))),
        _ => None,
    }
}

pub(crate) struct FreeformPointPick {
    /// The document it is for ([`picked_document`]).
    document: (u64, u64, u64),
    index: usize,
}

/// What tells whether `doc` is the document that a pick was armed on, unchanged since but for type laid
/// out again.
fn picked_document(doc: &crate::DocState) -> (u64, u64, u64) {
    (doc.uid, doc.revision_but_for_type(), doc.reverts)
}

/// Where a color sampled from the screen goes ([`Session::tool_screen_sample`]).
#[derive(Clone, Debug)]
pub struct ScreenSample {
    /// The params of `paint.sampleColor` besides the color, with the fill or stroke named.
    params: Value,
    /// The picked points of the gradient meshes that `params` names ([`Session::sampled_mesh_points`]).
    points: Vec<(NodeId, usize)>,
    /// The selected characters ([`Session::proxy_text_selection`]).
    characters: Option<(NodeId, usize, usize, bool)>,
}

/// What a hover's lend decision holds for ([`Session::hover_tool_at`]).
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct HoverKey {
    /// The active document's uid and revision, which moves with the selection.
    doc: Option<(u64, u64)>,
    /// The stroke trimming setting used for the hover hit test.
    trim: u64,
    tool: &'static str,
    mods: Mods,
    /// The selection tool and the part selection tool chosen last.
    last_tools: (Option<&'static str>, Option<&'static str>),
    ctrl_click_selects_behind: bool,
    object_selection_by_path_only: bool,
    select_blends_and_envelopes_by_art: bool,
    select_inside_unfilled_shapes: bool,
    type_selection_by_path_only: bool,
    selection_tolerance: f64,
    anchor_size: u32,
    use_preview_bounds: bool,
    type_glyph_bounds: bool,
    bounding_box_stays_square: bool,
    show_handles_multiple_anchors: bool,
    /// [`Session::behind_armed`].
    behind_armed: bool,
}

/// The handle a borrowed Direct Selection or Shared Points tool would take from the Pen at the last hover.
#[derive(Clone, Copy)]
pub(crate) struct BorrowedHandleHover {
    key: HoverKey,
    view: ViewInfo,
    widget: WidgetOptions,
    pointer: Point,
    point: Point,
}

/// The press under way ([`Session::press_drag`]).
#[derive(Clone, Copy)]
pub(crate) struct PressDrag {
    /// The [`crate::Interaction::id`] of the interaction open when the press began.
    before: Option<u64>,
    /// The drag another press or a double-click cut off: its release never came.
    cut_off: Option<u64>,
    /// The last event the tool got with the button held.
    last: PointerEvent,
}

/// The documents a press found whose drag has not begun ([`Session::pressed_art_in`]).
pub(crate) struct PressDocuments {
    /// The [`crate::Interaction::id`] of the interaction open then.
    interaction: Option<u64>,
    /// The document on show, in which the press took its point or segment.
    shown: std::sync::Arc<vectorcraft_doc::Document>,
    /// The document its drag would preview from.
    base: std::sync::Arc<vectorcraft_doc::Document>,
}

impl PressDocuments {
    /// Whether the points or segments of `id` that the press named have other numbers `now`. While the same
    /// interaction is open, the document on show and the one beneath it are each compared with what they were. Once
    /// it has closed or another has opened, a drag previews from what `now` has beneath it.
    fn renumbered(&self, id: NodeId, now: &Self) -> bool {
        use crate::session::pressed_art_renumbered;
        if self.interaction == now.interaction {
            pressed_art_renumbered(id, &self.shown, &now.shown) || pressed_art_renumbered(id, &self.base, &now.base)
        } else {
            pressed_art_renumbered(id, &self.shown, &now.base)
        }
    }
}

/// The tool whose radius is General › Corner Radius.
const ROUNDED_RECTANGLE: &str = "roundedRectangle";

/// The Smooth tool's options, each with the option in which the Pencil, Paintbrush and Blob Brush
/// hold it for Alt smoothing. Their `options()` leave these out.
const ALT_SMOOTHING: [(&str, &str); 2] = [("fidelity", "smoothFidelity"), ("smoothness", "smoothSmoothness")];

/// The error for text input whose story range falls outside the frame it can edit without the preview.
pub const TEXT_EDIT_OUTSIDE_ONE_FRAME: &str =
    "Without the preview, the selected characters are not in one frame this input can edit. Select them again.";

/// View state the tools need from the frontend.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewInfo {
    pub zoom: f64,
    pub outline: bool,
    /// View → Show Artboards: the canvas draws the artboard backgrounds.
    pub show_artboards: bool,
    pub smart_guides: bool,
    /// View → Show Guides: the ruler guides show (and, unlocked, can be picked).
    pub guides: bool,
    /// View → Hide Template.
    pub hide_templates: bool,
    pub snap_to_grid: bool,
    /// View → Pixel Preview: while it is on, the tools use no Smart Guides.
    pub pixel_preview: bool,
    pub show_bbox: bool,
    /// View → Snap to Pixel: drawing, moving and scaling land on whole pixels (points at 72 ppi),
    /// each while its Pixel Snapping option (`view.snapToPixel.options`) is on.
    pub snap_to_pixel: bool,
    /// View → Snap to Point: picked points (a transform's reference point) land on anchors.
    pub snap_to_point: bool,
    /// View → Snap to Glyph: drawing snaps to live-text glyph bounds, and on a single line of type to
    /// its baseline, x-height, character widths and glyph anchor points (needs Smart Guides).
    pub snap_to_glyph: bool,
    /// View → Show Corner Widget.
    pub corner_widgets: bool,
    /// View → Show Edges: the Shared Points tool marks the edges under the pointer and the selected ones.
    pub edges: bool,
    /// The Control bar's Show Shape Widgets: selected live shapes show their corner, pie and side
    /// widgets to the Selection tool and the shape tools.
    pub shape_widgets: bool,
    /// The document window (none headless): screen-fixed widgets sit in it.
    pub screen: Option<vectorcraft_tools::ScreenFrame>,
    /// The view's active artboard (an index): artboard rulers measure from it.
    pub artboard: usize,
    /// The ticks of the rulers while they do not count the General unit from the ruler origin (View →
    /// Rulers → Show Video Rulers): a ruler guide dragged with Shift lands on them.
    pub ruler_ticks: Option<vectorcraft_tools::RulerTicks>,
    /// The theme's standard handle side (screen points, `size.handle.md`) the canvas draws the
    /// bounding box's handles from ([`vectorcraft_tools::box_handle_side`]); without a window,
    /// [`vectorcraft_tools::DEFAULT_THEME_HANDLE_SIDE`].
    pub theme_handle_side: f64,
}

impl Default for ViewInfo {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            outline: false,
            show_artboards: true,
            smart_guides: true,
            guides: true,
            hide_templates: false,
            snap_to_grid: false,
            pixel_preview: false,
            show_bbox: true,
            snap_to_pixel: false,
            snap_to_point: true,
            snap_to_glyph: false,
            corner_widgets: true,
            edges: true,
            shape_widgets: true,
            screen: None,
            artboard: 0,
            ruler_ticks: None,
            theme_handle_side: vectorcraft_tools::DEFAULT_THEME_HANDLE_SIDE,
        }
    }
}

/// The RGB of a colour preference (`#rrggbb`), or `fallback` when it doesn't parse.
fn rgb(hex: &str, fallback: [u8; 3]) -> [u8; 3] {
    vectorcraft_color::Color::from_hex(hex).map_or(fallback, |c| {
        let [r, g, b, _] = c.to_rgba8(1.0);
        [r, g, b]
    })
}

/// Whether a tool preview of `cmd` with params `p` sets only a symbol's 9-slice guides: a
/// `symbol.options` whose params hold `nineSliceGuides` and nothing besides `name`.
fn nine_slice_guide_preview(cmd: &str, p: &Value) -> bool {
    cmd == "symbol.options"
        && p.as_object().is_some_and(|m| m.contains_key("nineSliceGuides") && m.keys().all(|k| k == "name" || k == "nineSliceGuides"))
}

/// Prepend one status message with the warnings that `ui` doesn't already show.
fn with_status(mut ui: Vec<UiRequest>, warnings: Vec<String>) -> Vec<UiRequest> {
    let shown = |w: &String| {
        ui.iter().any(|r| match r {
            UiRequest::Status(s) => s == w,
            UiRequest::Warnings(list) => list.contains(w),
            _ => false,
        })
    };
    let new = warnings.into_iter().filter(|w| !shown(w)).collect();
    if let Some(request) = UiRequest::warnings(new) {
        ui.insert(0, request);
    }
    ui
}

/// Ask for a status message with the warnings of the preview that gave `reply`, unless `ui` already
/// holds the same request.
fn push_preview_warnings(ui: &mut Vec<UiRequest>, reply: &Value) {
    let warnings = Session::reply_warnings(reply).into_iter().map(str::to_string).collect();
    if let Some(request) = UiRequest::warnings(warnings)
        && !ui.contains(&request)
    {
        ui.push(request);
    }
}

#[cfg(test)]
#[test]
fn with_status_groups_warnings_missing_from_the_requests() {
    let ui = vec![UiRequest::Panel("transform".into()), UiRequest::Status("Already shown".into())];
    let warnings = ["First warning", "Already shown", "Second warning"].map(String::from).to_vec();
    let mut expected = vec![UiRequest::Warnings(vec!["First warning".into(), "Second warning".into()])];
    expected.extend(ui.clone());
    assert_eq!(with_status(ui.clone(), warnings), expected);
    assert_eq!(with_status(expected.clone(), vec!["Second warning".into()]), expected);
    assert_eq!(with_status(ui.clone(), vec!["Already shown".into()]), ui);
    assert_eq!(with_status(ui.clone(), Vec::new()), ui);
}

/// The warnings and the `warnings` of a command's reply as one status message, each once.
fn warnings_of(reply: &Value) -> Option<UiRequest> {
    let mut warnings = Session::reply_warnings(reply);
    for warning in reply["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        if !warnings.contains(&warning) {
            warnings.push(warning);
        }
    }
    UiRequest::warnings(warnings.into_iter().map(str::to_string).collect())
}

/// [`warnings_of`] the reply of a command a tool ran, or of the first step that warned when the
/// command is a `command.batch` without a warning of its own.
fn command_warnings_of(reply: &Value) -> Option<UiRequest> {
    std::iter::once(reply).chain(reply["results"].as_array().into_iter().flatten()).find_map(warnings_of)
}

#[cfg(test)]
#[test]
fn a_batch_reports_the_first_step_that_warned() {
    let batch = serde_json::json!({"results": [{"id": 1}, {"warning": "First"}, {"warning": "Second"}]});
    assert_eq!(command_warnings_of(&batch), Some(UiRequest::Status("First".into())));
    let own = serde_json::json!({"warning": "Own", "results": [{"warning": "First"}]});
    assert_eq!(command_warnings_of(&own), Some(UiRequest::Status("Own".into())));
    assert_eq!(command_warnings_of(&serde_json::json!({"results": [{"id": 1}]})), None);
}

/// A reply that lists its warnings keeps them apart, whether a command or a preview gave it. One
/// warning is a status message, and a preview's warnings are asked for once.
#[cfg(test)]
#[test]
fn listed_warnings_stay_apart_in_the_status_request() {
    let listed = serde_json::json!({"warning": "First; Second", "warningDetails": ["First", "Second"], "warnings": ["Second", "Third"]});
    assert_eq!(warnings_of(&listed), Some(UiRequest::Warnings(["First", "Second", "Third"].map(String::from).to_vec())));
    let one = serde_json::json!({"warning": "First; still first"});
    assert_eq!(warnings_of(&one), Some(UiRequest::Status("First; still first".into())));
    assert_eq!(warnings_of(&serde_json::json!({"id": 1})), None);
    let mut ui = Vec::new();
    for reply in [&listed, &listed, &one] {
        push_preview_warnings(&mut ui, reply);
    }
    let both = UiRequest::Warnings(["First", "Second"].map(String::from).to_vec());
    assert_eq!(ui, [both.clone(), UiRequest::Status("First; still first".into())]);
    assert!(both.is_for_status_bar(), "warnings do not end a run of pointer samples");
    assert!(!UiRequest::Panel("transform".into()).is_for_status_bar());
}

/// Requests from tools that only the frontend can fulfil.
#[derive(Clone, Debug, PartialEq)]
pub enum UiRequest {
    Dialog(String, Value),
    /// Show and select the panel with this id where it is (Window › Transform for `transform`).
    Panel(String),
    SwitchTool(String),
    /// A message for the status bar, including warnings and refused tool edits.
    Status(String),
    /// Two or more warnings for the status bar to show in one message. They stay apart so that the
    /// frontend can translate each one by itself. One warning alone is a [`UiRequest::Status`].
    Warnings(Vec<String>),
    /// Clear the status bar when it still shows this message (the tool's [`Action::ClearStatus`]).
    ClearStatus(String),
    /// Place a file with these `file.place` params: a click or drag of the place cursor, when
    /// [`Session::place_cursor_requests`] is set.
    Place(Value),
    /// A press held while the tool computed an edit on another thread was made now, at `pos` in the
    /// document with [`crate::DocState::uid`] `doc`, with tool `tool` active (the selection tool Cmd
    /// lent): the frontend does what it does after a press it hands over itself.
    HeldPress {
        doc: Option<u64>,
        pos: Point,
        tool: &'static str,
    },
}

impl UiRequest {
    /// The status message for `warnings`; `None` without any.
    fn warnings(mut warnings: Vec<String>) -> Option<Self> {
        match warnings.len() {
            0 => None,
            1 => warnings.pop().map(Self::Status),
            _ => Some(Self::Warnings(warnings)),
        }
    }

    /// Whether the request only shows or clears a status message, so the pointer samples after it
    /// still go to the tool.
    fn is_for_status_bar(&self) -> bool {
        matches!(self, Self::Status(_) | Self::Warnings(_) | Self::ClearStatus(_))
    }
}

/// Pointer or key input that came while the active tool computed an edit on another thread
/// ([`Tool::editing`]), made in order once the edit is applied ([`Session::tool_poll`],
/// [`Session::finish_tool_edit`]).
#[derive(Clone, Copy, Debug)]
pub(crate) enum HeldInput {
    Pointer(PointerEvent),
    Key(ToolKey, Mods),
}

/// Where the pointer went with the button up after the input held for an edit
/// ([`Session::pointer`], [`Session::tool_hover_ended`]). The tool was told at once, and is told
/// again when the held input is made.
#[derive(Clone, Copy, Debug)]
pub(crate) struct HeldHover {
    /// The last move and its view, or `None` when the pointer left the canvas.
    moved: Option<(PointerEvent, ViewInfo)>,
    /// The number of the first event after it ([`Session::input_count`]).
    next: u64,
}

impl HeldHover {
    /// Whether a later pointer event ends the held hover: Down after a leave, or Down, Drag or Up
    /// after a move.
    fn ends_at(&self, n: u64, kind: PointerKind) -> bool {
        n >= self.next && (kind == PointerKind::Down || (self.moved.is_some() && matches!(kind, PointerKind::Drag | PointerKind::Up)))
    }
}

/// Whether the tool `id` can hold a text selection: a type tool or the Eyedropper.
pub(crate) fn holds_text_selection(id: &str) -> bool {
    matches!(id, "type" | "areaType" | "typeOnPath" | "verticalType" | "verticalAreaType" | "verticalTypeOnPath" | "eyedropper")
}

impl Session {
    /// Whether tools can pick guides that the current view shows.
    pub fn guides_pickable(&self, guides_visible: bool) -> bool {
        guides_visible && !self.guides_locked()
    }

    pub fn tool_id(&self) -> &'static str {
        self.tool.id()
    }

    /// Whether the active tool can carry a text selection, including one held by the Eyedropper.
    pub fn tool_has_text_selection(&self) -> bool {
        holds_text_selection(self.tool_id())
    }

    /// The selection tool chosen last (Selection, Direct Selection, Group Selection or Shared Points), which
    /// `tool.selectLastSelection` chooses: the Selection tool until one is chosen.
    pub fn last_selection_tool(&self) -> &'static str {
        self.last_selection_tool.unwrap_or("selection")
    }

    /// How many times switching or closing documents, or replacing the active one (File › Revert),
    /// has started the tool afresh, also inside a `command.batch` or `action.batch`. A frontend
    /// compares it before and after a command.
    pub fn tool_resets(&self) -> u64 {
        self.tool_resets
    }

    /// Whether the tool's options were set ([`Self::set_tool_option`], `tool.setOption`) after
    /// [`Self::tool_resets`] last counted, as a Paste or Cut with the Artboard tool sets them after a
    /// batch's Revert step.
    pub fn tool_set_since_reset(&self) -> bool {
        self.tool_set_since_reset
    }

    /// Choose a tool (the toolbar, its shortcut, MCP), finishing any pending tool work first.
    pub fn select_tool(&mut self, id: &str, view: ViewInfo) -> Result<()> {
        self.finish_tool_edit_later()?;
        // Choosing a perspective tool shows the document's perspective grid; Hide Grid hides it
        // again, the tool staying chosen.
        if matches!(id, "perspectiveGrid" | "perspectiveSelection")
            && self.active().is_some_and(|d| !vectorcraft_tools::distort::perspective::PerspectiveGrid::current(&d.doc).visible)
        {
            crate::cmd::distortcmds::silent(self, |g| g.visible = true)?;
        }
        // When the tool already active, or the tool lent a selection tool for a drag, is chosen again,
        // `select_tool` calls its [`Tool::chosen_again`] (the Blend tool finishes its blend, the Pen
        // ends its path).
        let again = self.lender.as_ref().unwrap_or(&self.tool).id() == id;
        self.switch_tool(id, view)?;
        // Typing begun with the newly chosen tool did not come from the press that took a dialog's preview off.
        if !again && !self.pointer_held && !self.tool_editing() {
            self.press_left_dialog_preview = false;
        }
        // `switch_tool` returns early for the tool already active.
        self.select_whole_instance(id);
        if again {
            let acts = self.with_tool_cx(view, |t, cx| t.chosen_again(cx));
            self.apply_actions(acts)?;
        }
        Ok(())
    }

    /// Switch to tool `id` without choosing it afresh (back from a temporary tool: a hidden
    /// perspective grid stays hidden), finishing any pending tool work first.
    pub fn switch_tool(&mut self, id: &str, view: ViewInfo) -> Result<()> {
        // The edit the tool computes on another thread and the input held for it come first.
        self.finish_tool_edit_later()?;
        self.give_back_tool(view)?;
        if self.tool.id() == id {
            return Ok(());
        }
        // A double-click or triple-click after the switch is the new tool's, also when the switch
        // comes back to the tool a Cmd press was lent from. Select Behind is armed again by the
        // next Cmd press.
        self.press_lent = None;
        self.behind_armed = None;
        // Typing in new type is kept first: the document then holds the text that decides below whether
        // the type is empty.
        if id == "eyedropper" && self.tool.edits_new_type() && crate::cmd::typing_in_progress(self) {
            crate::cmd::settle_interaction(self)?;
        }
        // Sampling type keeps its highlighted characters as the target, and a whole story that
        // Select All selected. Capture before the Type tool deactivates (which commits typing and
        // clears its editing state).
        let is_type = |id: &str| matches!(id, "type" | "areaType" | "typeOnPath" | "verticalType" | "verticalAreaType" | "verticalTypeOnPath");
        let text_selection = ((id == "eyedropper" && is_type(self.tool.id())) || (self.tool.id() == "eyedropper" && is_type(id)))
            .then(|| self.tool.options())
            .filter(|o| o.get("editing").is_some_and(|v| !v.is_null()) && o.get("start") != o.get("end"))
            // Select All in new type that holds no text selects nothing to sample into: leaving the Type tool
            // discards it.
            .filter(|_| id != "eyedropper" || !self.edits_empty_new_type());
        // The gradient mesh points the Mesh tool, Direct Selection, the Lasso or the Polygonal Lasso
        // picked stay picked when another of these tools or the Eyedropper, which samples into
        // them (#8090), is chosen: a fill color then recolors just them. None stay picked when
        // none were. Those picked together with the selection still move with it.
        let mut mesh_points =
            (Self::picks_mesh_points(id) && Self::picks_mesh_points(self.tool.id())).then(|| self.tool.held_mesh_points().cloned()).flatten();
        // Read before the deactivation, in which the Mesh tool lets its points go.
        let join_selection = self.tool.mesh_points_join_selection();
        // Transfer the pending restoration with the range. Without a handoff, deactivation
        // can restore the prior selection.
        let before_text = text_selection.as_ref().and_then(|_| self.tool.replace_text_reselection(None));
        // The edit of type the tool made goes on in the other tool, which discards the type when it is empty
        // at the end of the edit.
        let new_type = text_selection.is_some() && self.tool.edits_new_type();
        if new_type {
            self.tool.set_new_type(false);
        }
        self.deactivate_tool(view)?;
        if let Some(points) = &mut mesh_points
            && points.is_empty()
            && let Some(restored) = self.tool.held_mesh_points()
            && !restored.is_empty()
        {
            *points = restored.clone();
        }
        self.keep_tool_settings();
        let from = self.tool.id();
        self.tool = self.make_tool(id);
        self.tool_pressed = false;
        // A script's own command that switches the tool is not the person's choice.
        if !self.script_in_run
            && let Some(text) = &mut self.script_user_text
        {
            text.tool_switched(from, self.tool.id());
        }
        self.clear_lent_selection_override();
        // A pick is armed for a stop after its tool is chosen (`note_stop_pick`).
        self.stop_pick = None;
        self.freeform_point_pick = None;
        if let Some(selection) = text_selection {
            self.tool.set_option("textSelection", &selection);
            // The tool that Escape goes back to when the edit ends.
            self.tool.set_option("prevTool", &selection["prevTool"]);
            self.tool.replace_text_reselection(before_text);
            self.tool.set_new_type(new_type);
        }
        if let Some(points) = mesh_points {
            self.tool.keep_mesh_points(points);
            self.tool.set_mesh_points_join_selection(join_selection);
        }
        if vectorcraft_tools::catalog::is_selection_tool(id) {
            self.last_selection_tool = Some(self.tool.id());
            if id != "selection" {
                self.last_part_selection_tool = Some(self.tool.id());
            }
            self.select_whole_instance(id);
        }
        Ok(())
    }

    /// Whether the tool edits point type it made that holds no text, which ending the edit discards.
    pub(crate) fn edits_empty_new_type(&self) -> bool {
        self.tool.edits_new_type()
            && self.tool.options()["editing"].as_u64().and_then(|id| self.active()?.doc.node(NodeId(id))).is_some_and(
                |n| matches!(&n.kind, NodeKind::Text(t) if matches!(t.kind, TextKind::Point) && vectorcraft_text::edit::runs_len(&t.runs) == 0),
            )
    }

    /// Does tool `id` pick gradient mesh points (its `meshPoints` option): the Mesh tool, Direct
    /// Selection, Shared Points, the Lasso, the Polygonal Lasso and the Eyedropper? Group Selection,
    /// which selects whole objects, does not.
    pub fn picks_mesh_points(id: &str) -> bool {
        matches!(id, "mesh" | "directSelection" | vectorcraft_tools::shared::ID | "lasso" | "polygonalLasso" | "eyedropper")
    }

    /// Deactivate the tool and apply the actions it returns. In a batch, a Cancel is left out: the
    /// batch settled the tool's drag when it began, and the open interaction holds the batch's
    /// steps, which the batch keeps or rolls back as a whole. A drag with the button still held, or
    /// one whose release never came, that the tool neither kept nor canceled is dropped
    /// ([`Self::drop_tool_press`]): left open, the document would keep it with no undo step, and the
    /// next tool's drag would take it over and undo what it drew.
    pub(crate) fn deactivate_tool(&mut self, view: ViewInfo) -> Result<()> {
        let mut acts = self.with_tool_cx(view, |t, cx| t.deactivate(cx));
        if self.batch_stash.is_some() {
            acts.retain(|a| !matches!(a, Action::Cancel));
        }
        self.apply_actions(acts)?;
        if (self.pointer_held || self.open_press_drag().is_some()) && self.batch_stash.is_none() {
            self.put_back_interaction();
            if self.active().and_then(|st| st.interaction.as_ref()).is_some_and(|it| it.tool) {
                self.drop_tool_press(view)?;
            }
        }
        self.tool_drag = None;
        self.ended_gesture = false;
        Ok(())
    }

    /// The selection tools other than Direct Selection and Shared Points pick whole objects: with one of them chosen,
    /// an object selected in a symbol instance's art gives way to the instance. The revision
    /// changes with it, so panels that cache by revision show the instance.
    fn select_whole_instance(&mut self, id: &str) {
        if !matches!(id, "directSelection" | vectorcraft_tools::shared::ID)
            && vectorcraft_tools::catalog::is_selection_tool(id)
            && let Some(st) = self.active_mut()
            && st.selection.symbol_part.take().is_some()
        {
            st.revision += 1;
        }
    }

    /// The selection tool Cmd lends tool `id` for a drag: the one chosen last; until one is,
    /// Direct Selection to the tools that edit anchors (the Pen) and Selection to the others.
    /// Cmd+Alt lends Group Selection while Direct Selection or Shared Points is active. Cmd still lends the last
    /// selection tool from other tools (Alt on the lent Direct Selection gesture stays copy/subtract).
    /// Cmd alone lends Shared Points nothing: its clicks delete anchors.
    /// Cmd alone lends Direct Selection the Selection tool, whose bounding box transforms the
    /// object (#3901; <https://community.adobe.com/t5/illustrator-discussions/handles-disappar-on-shape-with-direct-selection-tool/m-p/14848662>).
    /// Group Selection lends the Selection tool. The Selection tool lends Group Selection with
    /// Cmd+Alt, or the last-used Direct Selection, Group Selection or Shared Points with Cmd alone.
    /// Perspective Selection keeps Cmd+Alt drags to copy objects on their perspective plane.
    /// None for the view tools.
    fn lent_tool(&self, id: &str, mods: &Mods) -> Option<&'static str> {
        use vectorcraft_tools::catalog::{edits_anchors, is_selection_tool};
        if matches!(id, "hand" | "zoom" | "rotateView") {
            return None;
        }
        if id == vectorcraft_tools::shared::ID && vectorcraft_tools::shared::deletes_points(mods) {
            return None;
        }
        if matches!(id, "directSelection" | vectorcraft_tools::shared::ID) && mods.cmd {
            return Some(if mods.alt { "groupSelection" } else { "selection" });
        }
        if id == "groupSelection" && mods.cmd {
            return Some("selection");
        }
        if id == "selection" && mods.cmd {
            return Some(if mods.alt { "groupSelection" } else { self.last_part_selection_tool.unwrap_or("directSelection") });
        }
        if id == "perspectiveSelection" && mods.cmd && mods.alt {
            return None;
        }
        if is_selection_tool(id) {
            return None;
        }
        let temporary = self.lent_selection_override.filter(|_| self.prefs.keep_drawing_tool_during_selection_hold);
        Some(temporary.or(self.last_selection_tool).unwrap_or(if edits_anchors(id) { "directSelection" } else { "selection" }))
    }

    /// Whether Switch Selection Tools was handled as a temporary choice. The command returns the
    /// drawing tool while it borrows a selection tool. A pointer gesture already underway keeps
    /// the tool that started it.
    pub fn switch_lent_selection_tool(&mut self, mods: &Mods, hold_is_current: bool) -> Option<&'static str> {
        if !self.prefs.keep_drawing_tool_during_selection_hold || !mods.cmd || self.active().is_none() {
            return None;
        }
        let drawing = self.lender.as_deref().map_or_else(|| self.tool.id(), |tool| tool.id());
        if vectorcraft_tools::catalog::is_selection_tool(drawing) {
            return None;
        }
        let current = self.lent_tool(drawing, mods)?;
        if hold_is_current && !self.pointer_held && !self.tool_editing() && self.lender.is_none() {
            self.lent_selection_override = Some(if current == "selection" { "directSelection" } else { "selection" });
            self.hover_lent = None;
            self.borrowed_handle_hover = None;
        }
        Some(drawing)
    }

    /// Whether this Cmd/Ctrl hold has an explicit temporary choice.
    pub fn has_lent_selection_override(&self) -> bool {
        self.lent_selection_override.is_some()
    }

    /// End a temporary choice when Cmd/Ctrl is released, leaving any current gesture in place.
    pub fn clear_lent_selection_override(&mut self) {
        if self.lent_selection_override.take().is_some() {
            self.hover_lent = None;
            self.borrowed_handle_hover = None;
        }
    }

    /// The selection tool a press with `mods` would borrow from the active tool
    /// ([`Self::lend_selection_tool`]), as [`Self::cursor`] shows it: the canvas also shows what
    /// that tool shows (Direct Selection with Cmd held shows the bounding box).
    pub fn lent_tool_id(&self, mods: &Mods) -> Option<&'static str> {
        if !mods.cmd || self.lender.is_some() {
            return None;
        }
        self.lent_tool(self.tool.id(), mods)
    }

    /// The tool the status bar and the help bar name with `mods` held: the selection tool Cmd
    /// lends ([`Self::lent_tool_id`]) while the button is up, Space does not lend a view tool and
    /// the active tool is not computing an edit, else the active tool. Over a selected object where
    /// a Cmd press selects behind, as the cursor last found it, it names the active tool.
    pub fn shown_tool_id(&self, mods: &Mods) -> &'static str {
        match self.hovered_lent(mods) {
            Some(id) if !mods.space && !self.tool_editing() && !self.pointer_held => id,
            _ => self.tool.id(),
        }
    }

    /// The tool whose marks the canvas shows with `mods` held: the selection tool a Cmd press at
    /// the pointer would borrow, as [`Self::hover_tool_at`] or [`Self::cursor`] last found it
    /// (before either has, the one [`Self::lent_tool_id`] names), else the active tool. The canvas
    /// asks this while the view moves, when it does not hit-test the art under the pointer.
    pub fn hover_tool_id(&self, mods: &Mods) -> &'static str {
        match self.hovered_lent(mods) {
            Some(id) if mods.cmd && !mods.space && self.lender.is_none() && !self.tool_editing() && !self.pointer_held => id,
            _ => self.tool.id(),
        }
    }

    /// The selection tool a Cmd press with `mods` would borrow at the pointer: the one
    /// [`Self::hover_tool_at`] or [`Self::cursor`] last found, while the document, the selection,
    /// the active tool and the keys are as they were then (none where the press selects behind),
    /// else the one [`Self::lent_tool_id`] names.
    fn hovered_lent(&self, mods: &Mods) -> Option<&'static str> {
        match self.hover_lent {
            Some((key, lent)) if key == self.hover_key(mods) => lent,
            _ => self.lent_tool_id(mods),
        }
    }

    /// What a hover's lend decision holds for: the active document's state (its uid and revision,
    /// which moves with the selection), the active tool, the keys, the selection tools chosen last
    /// and the preferences a press's hit test reads.
    fn hover_key(&self, mods: &Mods) -> HoverKey {
        let p = &self.prefs;
        HoverKey {
            doc: self.active().map(|d| (d.uid, d.revision)),
            trim: trim_key(),
            tool: self.tool.id(),
            mods: *mods,
            last_tools: (self.last_selection_tool, self.last_part_selection_tool),
            ctrl_click_selects_behind: p.ctrl_click_selects_behind,
            object_selection_by_path_only: p.object_selection_by_path_only,
            select_blends_and_envelopes_by_art: p.select_blends_and_envelopes_by_art,
            select_inside_unfilled_shapes: p.select_inside_unfilled_shapes,
            type_selection_by_path_only: p.type_selection_by_path_only,
            selection_tolerance: p.selection_tolerance,
            anchor_size: p.anchor_size,
            use_preview_bounds: p.use_preview_bounds,
            type_glyph_bounds: p.type_glyph_bounds,
            bounding_box_stays_square: p.bounding_box_stays_square,
            show_handles_multiple_anchors: p.show_handles_multiple_anchors,
            behind_armed: self.behind_armed(),
        }
    }

    /// Has a Cmd press with the Selection tool in the active document armed Select Behind, with
    /// Cmd held since? Then a Cmd-click over the selection selects the object behind it (Selection
    /// & Anchor Display › Command Click to Select Objects Behind); the first Cmd press is lent to
    /// Direct Selection or Group Selection.
    pub fn behind_armed(&self) -> bool {
        self.behind_armed.is_some_and(|doc| doc == self.active().map(|d| d.uid))
    }

    /// Cmd let go ends Select Behind's arming ([`Self::behind_armed`]).
    fn note_cmd_held(&mut self, mods: &Mods) {
        if !mods.cmd {
            self.behind_armed = None;
        }
    }

    /// The tool whose marks and widgets the canvas draws this frame with `mods` held and the
    /// pointer at `p` (None off the canvas): the selection tool a Cmd press there would borrow
    /// ([`Self::lent_tool_at`]; off the canvas, the one [`Self::lent_tool_id`] names), else the
    /// active tool. [`Self::hover_tool_id`] then answers the same until the pointer or the keys move.
    pub fn hover_tool_at(&mut self, p: Option<Point>, mods: &Mods, view: ViewInfo) -> &'static str {
        self.note_cmd_held(mods);
        let lends = mods.cmd && !mods.space && self.lender.is_none() && !self.tool_editing() && !self.pointer_held;
        let lent = match p {
            _ if !lends => None,
            Some(p) => self.lent_tool_at(p, mods, view),
            None => self.lent_tool_id(mods),
        };
        let key = self.hover_key(mods);
        self.hover_lent = lends.then_some((key, lent));
        lent.unwrap_or(self.tool.id())
    }

    /// The selection tool a press at `p` with `mods` borrows ([`Self::lent_tool`]): none when
    /// the Selection tool keeps a Cmd press on a selected object to select the object behind it
    /// (Selection & Anchor Display › Command Click to Select Objects Behind), which an earlier Cmd
    /// press armed ([`Self::behind_armed`]); none either when the active tool keeps the press
    /// ([`vectorcraft_tools::Tool::keeps_cmd_press`]), as Direct Selection keeps one on a shown
    /// direction handle to mirror the opposite handle.
    fn lent_tool_at(&mut self, p: Point, mods: &Mods, view: ViewInfo) -> Option<&'static str> {
        let id = self.lent_tool(self.tool.id(), mods)?;
        let behind = self.tool.id() == "selection"
            && !mods.alt
            && self.with_tool_cx(view, |_, cx| {
                // The handles that Shared Points, once lent, shows on points it picked together keep the press.
                if id == vectorcraft_tools::shared::ID {
                    vectorcraft_tools::select::selects_behind_at(&vectorcraft_tools::shared::tool_context(cx), p)
                } else {
                    vectorcraft_tools::select::selects_behind_at(cx, p)
                }
            });
        let kept = !behind && self.with_tool_cx(view, |t, cx| t.keeps_cmd_press(cx, p, *mods));
        (!behind && !kept).then_some(id)
    }

    /// Is the press `ev` lent a selection tool ([`Self::lend_selection_tool`])? The frontend asks
    /// before the press, to tell a gesture of the tool in hand from one of a lent tool.
    pub fn press_lends_tool(&mut self, ev: &PointerEvent, view: ViewInfo) -> bool {
        ev.kind == PointerKind::Down && ev.mods.cmd && self.lender.is_none() && self.lent_tool_at(ev.pos, &ev.mods, view).is_some()
    }

    /// A press with Cmd held (Ctrl elsewhere): the selection tool [`Self::lent_tool_at`] names
    /// takes the gesture, pressing without Cmd (a plain click, not Select Behind). The tool lent to
    /// stays as it was, unaware, until the release. With a selection tool active, the double-click
    /// or triple-click that follows Cmd-clicks goes to the tool the clicks went to, with Cmd kept
    /// (Cmd+Shift releases a guide), and that tool is given back after it. → the event for the tool,
    /// and the warnings of a preview that keeping the typing applied.
    fn lend_selection_tool(&mut self, ev: &PointerEvent, view: ViewInfo) -> Result<(PointerEvent, Vec<String>)> {
        let follow_up =
            matches!(ev.kind, PointerKind::DoubleClick | PointerKind::TripleClick) && vectorcraft_tools::catalog::is_selection_tool(self.tool.id());
        if ev.kind == PointerKind::Down {
            self.press_lent = None;
        }
        if (ev.kind != PointerKind::Down && !follow_up) || !ev.mods.cmd || self.lender.is_some() {
            return Ok((*ev, vec![]));
        }
        // A follow-up goes where the press before it went, whatever that press selected, while the
        // document and the active tool are the ones that press found.
        let at = (self.active().map(|d| d.uid), self.tool.id());
        let id = if follow_up {
            self.press_lent.filter(|(doc, tool, _)| (*doc, *tool) == at).map(|(.., id)| id)
        } else {
            self.lent_tool_at(ev.pos, &ev.mods, view)
        };
        let Some(id) = id else { return Ok((*ev, vec![])) };
        if !follow_up {
            self.press_lent = Some((at.0, at.1, id));
        }
        // Typing in progress is kept as its own step first: the lent tool's drag previews from the
        // document its interaction started from, which would drop the typing (#1881). When it
        // can't be kept, the press is not lent.
        let mut settled = vec![];
        if crate::cmd::typing_in_progress(self) {
            let (r, warnings) = self.collect_settled_warnings(crate::cmd::settle_interaction);
            r?;
            settled = warnings;
        }
        // A held join is committed before the lent tool previews from the document: its interaction
        // started before the join, so previewing from it would drop the join.
        if self.active().is_some_and(|st| st.interaction.is_some()) && self.tool.take_held_interaction_commit() {
            let (r, warnings) = self.collect_settled_warnings(|s| s.commit_interaction());
            r?;
            settled.extend(warnings);
        }
        // The Selection and Group Selection tools act on the instance whole.
        self.select_whole_instance(id);
        // The lending tool does not see the press: it counts as a press elsewhere for the clicks a
        // double-click or triple-click compares.
        self.tool.press_elsewhere();
        let mut lent = self.make_tool(id);
        // The gradient mesh points the lending tool picked (the Mesh tool's, the Lasso's, the
        // Eyedropper's) are the lent tool's picks, which a Shift click adds to (#8090).
        if Self::picks_mesh_points(self.tool.id())
            && Self::picks_mesh_points(id)
            && let Some(points) = self.tool.held_mesh_points()
        {
            lent.keep_mesh_points(points.clone());
            lent.set_mesh_points_join_selection(self.tool.mesh_points_join_selection());
        }
        // The Cmd/Ctrl held for the loan is not the Cmd/Ctrl that mirrors a dragged handle (#7842),
        // nor one pressed during the drag that suspends snapping.
        lent.set_option("lentByCmd", &Value::Bool(true));
        self.selection_at_lend = self.active().map(|d| (d.uid, d.selection.clone()));
        self.lender = Some(std::mem::replace(&mut self.tool, lent));
        let cmd = follow_up && ev.mods.cmd;
        Ok((PointerEvent { mods: Mods { cmd, ..ev.mods }, ..*ev }, settled))
    }

    /// The lent selection tool's gesture is over: the tool it was lent to is back as it was (the
    /// Pen goes on drawing its path), less the work the gesture ended as a command would: a
    /// Cmd+click that takes the type being edited out of the selection ends its edit (#3779).
    pub(crate) fn give_back_tool(&mut self, view: ViewInfo) -> Result<()> {
        let lent_by_painter = self.lent_by_painter();
        let Some(lender) = self.lender.take() else { return Ok(()) };
        let transfers_mesh_points = Self::picks_mesh_points(lender.id()) && Self::picks_mesh_points(self.tool.id());
        // The lent tool's last actions (a drag it cancels or keeps) still count as those of the tool
        // that lent it when that tool paints with the chosen colors ([`Session::tool_paints`]).
        let outer_painter = self.back_to_painter;
        self.back_to_painter = self.back_to_painter.or(lent_by_painter);
        self.returning_lender = Some(lender);
        let r = self.deactivate_tool(view);
        self.back_to_painter = outer_painter;
        let Some(lender) = self.returning_lender.take() else { return r };
        // Deactivation can cancel a preview and restore the lent tool's picks.
        let mesh_points = transfers_mesh_points
            .then(|| self.tool.held_mesh_points())
            .flatten()
            .filter(|picks| lender.held_mesh_points().is_none_or(|held| !std::sync::Arc::ptr_eq(held, picks)))
            .cloned();
        let changed_mesh_points = mesh_points
            .as_ref()
            .filter(|picks| lender.held_mesh_points() != Some(*picks))
            .and_then(|_| self.tool.options().get("meshPoints").cloned());
        // A Shift gesture can add to the selection and leave the points as they were.
        let join_selection = transfers_mesh_points.then(|| self.tool.mesh_points_join_selection());
        self.keep_tool_settings();
        self.tool = lender;
        // The lent tool took the press, if one is held.
        self.tool_pressed = false;
        // Back with the Selection or Group Selection tool, a symbol part the lent Direct
        // Selection picked gives way to its instance, as choosing the tool does.
        self.select_whole_instance(self.tool.id());
        if let Some(points) = changed_mesh_points {
            self.tool.set_option("meshPoints", &points);
        }
        if let Some(points) = mesh_points {
            self.tool.keep_mesh_points(points);
        }
        if let Some(join) = join_selection {
            self.tool.set_mesh_points_join_selection(join);
        }
        // A gesture that left the selection as it found it (a Shift marquee over nothing) picked
        // nothing: the selection keeps what it was, the Pen's last anchor or an earlier pick.
        let left = self.active().map(|d| (d.uid, d.selection.clone()));
        if left != self.selection_at_lend.take() {
            self.lent_selection = left;
        }
        self.after_command(None);
        r
    }

    /// A fresh `id` tool with the options it keeps ([`settings`]): its last values, from this
    /// session or a saved one.
    pub(crate) fn make_tool(&self, id: &str) -> Box<dyn Tool> {
        let mut t = vectorcraft_tools::create(id);
        Self::restore_tool_settings(&self.prefs, t.as_mut());
        if id == "dimension" && self.prefs.dimension_options_per_document {
            t.set_option("style", &self.effective_dimension_style());
        }
        // General › Corner Radius is the Rounded Rectangle tool's radius (#394).
        if id == ROUNDED_RECTANGLE {
            t.set_option("cornerRadius", &Value::from(self.prefs.corner_radius));
        }
        t
    }

    /// Give `t` the persistent options stored for it in `prefs`.
    fn restore_tool_settings(prefs: &Prefs, t: &mut dyn Tool) {
        Self::restore_stores(prefs, t, |_| true);
    }

    /// Give `t` the persistent options stored for it in `prefs`, from the stores `wanted` accepts.
    fn restore_stores(prefs: &Prefs, t: &mut dyn Tool, wanted: impl Fn(&str) -> bool) {
        for (store, keys) in settings::stores(t.id()) {
            if !wanted(store) {
                continue;
            }
            let Some(saved) = prefs.tool_settings.get(store) else { continue };
            for k in keys {
                if let Some(v) = saved.get(*k) {
                    t.set_option(k, v);
                }
            }
        }
        if wanted("smooth")
            && let Some(saved) = prefs.tool_settings.get("smooth")
        {
            Self::set_alt_smoothing(t, |key| saved.get(key));
        }
    }

    /// Alt switches the Pencil, Paintbrush or Blob Brush to Smooth, using Smooth Tool Options' Fidelity
    /// and Smoothness: give such a `t` those that `smooth` has. Other tools stay as they are.
    fn set_alt_smoothing<'a>(t: &mut dyn Tool, smooth: impl Fn(&str) -> Option<&'a Value>) {
        if !matches!(t.id(), "pencil" | "paintbrush" | "blobBrush") {
            return;
        }
        for (key, alt) in ALT_SMOOTHING {
            if let Some(v) = smooth(key) {
                t.set_option(alt, v);
            }
        }
    }

    fn effective_dimension_style(&self) -> Value {
        use vectorcraft_doc::dimension::DimensionOptions;

        let saved = self.prefs.tool_settings.get("dimension").and_then(|settings| settings.get("style"));
        let measurement =
            self.active().and_then(|state| state.doc.dimension_measurement.as_ref()).filter(|_| self.prefs.dimension_options_per_document);
        let with_measurement = |mut style: DimensionOptions| {
            if let Some(measurement) = measurement {
                measurement.apply_to(&mut style);
            }
            style
        };
        let saved = saved.and_then(|value| serde_json::from_value::<DimensionOptions>(value.clone()).ok()).unwrap_or_default();
        // A style that is invalid after the document's measurement applies falls back to the defaults.
        let style =
            Some(with_measurement(saved)).filter(|style| style.validate().is_ok()).unwrap_or_else(|| with_measurement(DimensionOptions::default()));
        serde_json::json!(style)
    }

    pub(crate) fn refresh_dimension_style(&mut self) {
        if self.tool.id() != "dimension" && !self.lender.as_ref().is_some_and(|tool| tool.id() == "dimension") {
            return;
        }
        let style = self.effective_dimension_style();
        for tool in std::iter::once(&mut self.tool).chain(self.lender.as_mut()) {
            if tool.id() == "dimension" {
                tool.set_option("style", &style);
            }
        }
    }

    /// The preferences are back as they were before `was`, and so is the active document: the
    /// active tool, and the one that lent a selection tool, take the persistent options that
    /// differed in `was`, then those they had without storing them. Such options of a tool that is no
    /// longer one of the two are stored, as choosing another tool stores them.
    pub(crate) fn put_back_tool_settings(&mut self, was: &ReplacedPrefs) {
        fn stored<'a>(prefs: &'a Prefs, store: &str, key: &str) -> Option<&'a Value> {
            prefs.tool_settings.get(store)?.get(key)
        }
        /// Give `t` the options `keys` of `kept`, then those of `kept` that setting them changed: a
        /// Parametric Shape's kind also sets its count and values.
        fn put_back(t: &mut dyn Tool, keys: &[&'static str], kept: &Value) {
            let before = t.options();
            for k in keys {
                if let Some(v) = kept.get(k).filter(|v| before.get(k) != Some(*v)) {
                    t.set_option(k, v);
                }
            }
            for k in settings::stores(t.id()).flat_map(|(_, keys)| keys) {
                let now = t.options();
                if now.get(k) != before.get(k)
                    && let Some(v) = kept.get(k).filter(|v| now.get(k) != Some(*v))
                {
                    t.set_option(k, v);
                }
            }
        }
        let changed = |t: &dyn Tool| -> Option<(Vec<&'static str>, Value)> {
            let keys: Vec<_> = settings::stores(t.id())
                .flat_map(|(store, keys)| keys.iter().map(move |k| (store, *k)))
                .filter(|(store, k)| stored(&was.prefs, store, k) != stored(&self.prefs, store, k))
                .map(|(_, k)| k)
                .collect();
            (!keys.is_empty()).then(|| (keys, self.make_tool(t.id()).options()))
        };
        let (active, lent) = (changed(self.tool.as_ref()), self.lender.as_deref().and_then(changed));
        if let Some((keys, kept)) = active {
            put_back(self.tool.as_mut(), &keys, &kept);
        }
        if let (Some(lender), Some((keys, kept))) = (&mut self.lender, lent) {
            put_back(lender.as_mut(), &keys, &kept);
        }
        for (id, opts) in &was.tool_options {
            if let Some(t) = std::iter::once(&mut self.tool).chain(self.lender.as_mut()).find(|t| t.id() == *id) {
                for (k, v) in opts {
                    // One it has already is not set: a press can be under way.
                    if t.options().get(k) != Some(v) {
                        t.set_option(k, v);
                    }
                }
            } else {
                let mut t = self.make_tool(id);
                for (k, v) in opts {
                    t.set_option(k, v);
                }
                let preserve_dimension_measurement = self.prefs.dimension_options_per_document && self.active().is_some();
                Self::store_tool_settings(&mut self.prefs, t.as_ref(), preserve_dimension_measurement);
            }
        }
        // The Smooth tool's options that Alt smoothing uses, its defaults when none were stored.
        if ALT_SMOOTHING.iter().any(|(k, _)| stored(&was.prefs, "smooth", k) != stored(&self.prefs, "smooth", k)) {
            let smooth = self.make_tool("smooth").options();
            for t in std::iter::once(&mut self.tool).chain(self.lender.as_mut()) {
                Self::set_alt_smoothing(t.as_mut(), |key| smooth.get(key));
            }
        }
        self.refresh_dimension_style();
    }

    /// Store the persistent options of `t` in `prefs` (so they are saved with them too).
    fn store_tool_settings(prefs: &mut Prefs, t: &dyn Tool, preserve_dimension_measurement: bool) {
        let opts = t.options();
        // The radius ↑ and ↓ set while drawing a rounded rectangle (or `tool.setOption`) is the
        // Corner Radius preference from then on, as in the reference app
        // (<https://helpx.adobe.com/illustrator/using/drawing-simple-lines-shapes.html>).
        if t.id() == ROUNDED_RECTANGLE
            && let Some(r) = opts.get("cornerRadius").and_then(Value::as_f64).filter(|r| r.is_finite())
        {
            prefs.corner_radius = r.clamp(0.0, MAX_CORNER_RADIUS);
        }
        for (store, keys) in settings::stores(t.id()) {
            let saved = prefs.tool_settings.entry(store.to_string()).or_default();
            for k in keys {
                if let Some(v) = opts.get(*k) {
                    let mut value = v.clone();
                    if preserve_dimension_measurement && t.id() == "dimension" && *k == "style" {
                        // Keep the application defaults when the tool shows document measurements.
                        let defaults = serde_json::json!(vectorcraft_doc::dimension::DimensionOptions::default());
                        for key in ["units", "precision", "scale"] {
                            value[key] = saved.get("style").and_then(|style| style.get(key)).unwrap_or(&defaults[key]).clone();
                        }
                    }
                    saved.insert(k.to_string(), value);
                }
            }
        }
        prefs.mark_tool_settings_current();
    }

    /// Keep the active tool's persistent options for the next time it, or a tool sharing them, is
    /// made.
    pub(crate) fn keep_tool_settings(&mut self) {
        let preserve_dimension_measurement = self.prefs.dimension_options_per_document && self.active().is_some();
        Self::store_tool_settings(&mut self.prefs, self.tool.as_ref(), preserve_dimension_measurement);
    }

    /// The persistent options of the active tool, and of the one that lent a selection tool, that
    /// differ from the stored ones, by tool: a key can change a tool's option without storing it
    /// (Quick Pen's `]`).
    pub(crate) fn unstored_tool_options(&self) -> Vec<(&'static str, Map<String, Value>)> {
        std::iter::once(&self.tool)
            .chain(self.lender.as_ref())
            .filter_map(|t| {
                let stored = Self::persistent_options(self.make_tool(t.id()).as_ref());
                let mut opts = Self::persistent_options(t.as_ref());
                opts.retain(|k, v| stored.get(k) != Some(&*v));
                (!opts.is_empty()).then(|| (t.id(), opts))
            })
            .collect()
    }

    pub(crate) fn with_tool_cx<R>(&mut self, view: ViewInfo, f: impl FnOnce(&mut dyn vectorcraft_tools::Tool, &ToolContext) -> R) -> R
    where
        R: Default,
    {
        self.with_tool_cx_for(view, false, false, f)
    }

    /// Maps the tool's place and runs a text edit against the document without the dialog preview.
    fn with_text_edit_cx(
        &mut self,
        view: ViewInfo,
        affinity: TextAffinity,
        stay_in_frame: bool,
        f: impl FnOnce(&mut dyn Tool, &ToolContext) -> Vec<Action>,
    ) -> Result<Vec<Action>> {
        self.script_text_left = None;
        let edits_text = self.tool.wants_text();
        if edits_text && self.text_place_to_baseline(affinity, stay_in_frame) {
            return Err(EngineError::Other(TEXT_EDIT_OUTSIDE_ONE_FRAME.into()));
        }
        Ok(self.with_tool_cx_for(view, false, edits_text, f))
    }

    /// [`Self::with_tool_cx`] for the active tool, or for the tool behind a lent one (`lender`). With `confirmed`, the
    /// tool reads the document without a dialog's live preview.
    fn with_tool_cx_for<R>(&mut self, view: ViewInfo, lender: bool, confirmed: bool, f: impl FnOnce(&mut dyn Tool, &ToolContext) -> R) -> R
    where
        R: Default,
    {
        let Some(st) = self.active.and_then(|i| self.docs.get(i)) else { return R::default() };
        let shown = self.press_shown.as_ref().filter(|shown| shown.uid == st.uid);
        let doc = match (shown, &st.interaction) {
            (Some(shown), _) => &shown.doc,
            (None, Some(it)) if confirmed && it.dialog_preview => &it.doc,
            _ => &st.doc,
        };
        // The tools check their geometry against the document's coordinate limit.
        let _limit = vectorcraft_doc::canvas::CoordLimit::set(doc.coord_limit());
        let (unit, stroke_unit) = (self.general_unit(), self.stroke_unit());
        let allow_snapping = self.prefs.allow_snapping;
        let smart_guides = smart_guides_active(&self.prefs, &view);
        let (pick_stop, armed_for_tool) = self.pick_stop();
        let menu = &self.menu;
        let cancel_selection = st.interaction.as_ref().map(|it| {
            move || {
                let mut restored = Selection::clone(&it.selection);
                crate::deselect_hidden(menu, &it.doc, &mut restored);
                restored
            }
        });
        let new_type_attrs = crate::cmd::newtype::in_setup(st, &st.new_type_attrs);
        let fit_bounds = |id| st.clicked_art_bounds(doc, id);
        let step_undone = |step| st.history.undone(step);
        let freeform_point_mark = if self.tool.id() == "eyedropper" {
            None
        } else {
            self.freeform_point.and_then(|(index, owner)| owner.selected_paint().map(|(doc, id, item, stroke)| (index, doc, id, item, stroke)))
        };
        let cx = ToolContext {
            doc,
            ruler_origin: doc.ruler_origin_for(view.artboard),
            ruler_ticks: view.ruler_ticks,
            revision: (st.uid, shown.map_or(st.revision, |shown| shown.revision)),
            undo_step: st.history.undo.last().map_or(0, crate::HistoryEntry::origin),
            step_undone: Some(&step_undone),
            deferred_text_preview: st.interaction.as_ref().is_some_and(|it| {
                it.label == "Typing"
                    && std::sync::Arc::ptr_eq(&it.doc, &st.doc)
                    && it.preview.as_ref().is_some_and(|(cmd, _)| cmd == "text.editRange")
            }),
            selection: shown.map_or(&st.selection, |shown| &shown.selection),
            cancel_selection: cancel_selection.as_ref().map(|restored| restored as &dyn Fn() -> Selection),
            fit_bounds: Some(&fit_bounds),
            zoom: view.zoom,
            isolation: st.isolation,
            paint: &self.paint,
            new_art_basic: self.prefs.new_art_basic,
            outline: view.outline,
            show_artboards: view.show_artboards,
            show_transparency_grid: st.transparency_grid_enabled(self.prefs.transparency_grid_by_default)
                && st.doc.setup.background == vectorcraft_doc::Background::Transparent,
            mask_view: st.shown_mask().is_some(),
            smart_guides,
            snap_size_reference: if allow_snapping && self.prefs.snap_to_size_reference && !view.pixel_preview {
                st.snap_size_reference
            } else {
                None
            },
            snap_to_slices: self.prefs.snap_to_slices && !self.menu.slices_hidden,
            guides_pickable: self.guides_pickable(view.guides),
            guides_visible: view.guides,
            allow_snapping,
            hide_templates: view.hide_templates,
            snap_to_grid: allow_snapping && view.snap_to_grid,
            show_bbox: view.show_bbox,
            // Snap to Grid and Snap to Pixel are exclusive, as in Illustrator; left both on, the grid
            // wins instead of pixels quietly rounding every drag to whole points (#1816).
            snap_to_pixel: allow_snapping && view.snap_to_pixel && !view.snap_to_grid,
            pixel_snap: self.prefs.pixel_snap,
            snap_to_point: allow_snapping && view.snap_to_point,
            snap_tangent: self.prefs.snap_tangent,
            snap_perpendicular: self.prefs.snap_perpendicular,
            snap_to_glyph: view.snap_to_glyph && smart_guides && !view.snap_to_grid,
            glyph_snap: self.prefs.glyph_snap,
            corner_widgets: view.corner_widgets,
            edges: view.edges,
            shape_widgets: view.shape_widgets,
            radial_repeat_center: self.prefs.radial_repeat_center_handle,
            fill_active: self.fill_active,
            gradient_stop: pick_stop,
            tool_paints: self.tool_paints(!self.fill_active) || armed_for_tool,
            appearance_item: self.appearance_item(),
            constrain_angle: self.prefs.constrain_angle,
            keyboard_increment: self.keyboard_increment(),
            freeform_point: if self.tool.id() == "eyedropper" { self.pick_freeform_point() } else { self.selected_freeform_point() },
            freeform_point_mark,
            freeform_point_added: self.selected_freeform_point().is_some_and(|i| self.added_freeform_point_tag(i).is_some()),
            freeform_point_removed: self
                .active()
                .and_then(|st| st.interaction.as_ref()?.preview_removed_point)
                .is_some_and(|removed| removed.after == self.freeform_point),
            raster_sample: self.prefs.eyedropper.sample_size,
            preview_bounds: self.prefs.use_preview_bounds,
            transform_key_object_each: self.prefs.transform_key_object_each,
            scale_strokes: self.prefs.scale_strokes,
            scale_symbol_art_strokes: self.prefs.scale_symbol_art_strokes,
            glyph_bounds: self.prefs.type_glyph_bounds,
            square_box: self.prefs.bounding_box_stays_square,
            deferred_box: None,
            preview_memo: Some(&self.preview_memo),
            unit,
            stroke_unit,
            bare_numbers_are_points: self.prefs.numbers_without_units_are_points,
            paste_plain_text: self.prefs.paste_text_formatting == "plain",
            typed_from_keyboard: self.keyboard_text,
            slices_hidden: self.menu.slices_hidden,
            slices_locked: self.menu.slices_locked,
            auto_add_delete: !self.prefs.disable_auto_add_delete,
            ease_arc_ends: self.prefs.ease_arc_ends,
            select_new_art: self.prefs.select_newly_drawn_objects,
            select_width_edited_paths: self.prefs.select_width_edited_paths,
            width_start_arrow: self.prefs.width_tool_start_arrow,
            selection_tolerance: self.prefs.selection_tolerance,
            marquee_mode: self.prefs.marquee_mode(),
            anchor_size: self.prefs.anchor_size,
            theme_handle_side: view.theme_handle_side,
            path_only: self.prefs.object_selection_by_path_only,
            painted_live_art_only: self.prefs.select_blends_and_envelopes_by_art,
            unfilled_interiors: self.prefs.select_inside_unfilled_shapes,
            type_path_only: self.prefs.type_selection_by_path_only,
            double_click_isolate: self.prefs.double_click_to_isolate,
            double_click_adds_anchor: self.prefs.double_click_adds_anchor_points,
            paintbrush_click_dot: self.prefs.paintbrush_click_draws_dot,
            select_behind: self.prefs.ctrl_click_selects_behind,
            behind_armed: self.behind_armed(),
            highlight_anchors: self.prefs.highlight_anchors_on_hover,
            highlight_nearest_scissors_cut: self.prefs.highlight_nearest_scissors_cut,
            snap_tolerance: self.prefs.snap_to_point_tolerance,
            handles_multiple: self.prefs.show_handles_multiple_anchors,
            cmd_drag_scales_handles: self.prefs.cmd_drag_scales_handles,
            arrow_keys_move_handles: self.prefs.arrow_keys_move_handles,
            alt_drag_keeps_copy: self.prefs.alt_drag_keeps_copy,
            copy_shown: st.interaction.as_ref().is_some_and(|it| it.copy_shown),
            reflect_drag_draws_axis: self.prefs.reflect_drag_draws_axis,
            corner_widget_max_angle: self.prefs.hide_corner_widget_above,
            move_locked_with_artboard: self.prefs.move_locked_with_artboard,
            pen_rubber_band: self.prefs.pen_rubber_band,
            curvature_rubber_band: self.prefs.curvature_rubber_band,
            placeholder_text: self.prefs.placeholder_text,
            new_type_attrs: Some(&*new_type_attrs).filter(|attrs| !attrs.is_empty()),
            typed_lists: self.prefs.typed_lists,
            smart_guide_color: rgb(&self.prefs.smart_guide_color, vectorcraft_tools::guides::MAGENTA),
            alignment_guides: self.prefs.alignment_guides,
            anchor_path_labels: self.prefs.anchor_path_labels,
            measurement_labels: self.prefs.measurement_labels,
            measure_curve_normal_divisions: self.prefs.measure_curve_normal_divisions,
            transform_tools_guides: self.prefs.transform_tools_guides,
            spacing_guides: self.prefs.spacing_guides,
            drawing_spacing_guides: self.prefs.drawing_spacing_guides,
            distance_guides: self.prefs.distance_guides,
            rotation_angle_ticks: self.prefs.rotation_angle_ticks,
            rotation_ctrl_axis_lock: self.prefs.rotation_ctrl_axis_lock,
            rotation_tick_step: self.prefs.tick_step(),
            rotation_shift_step: self.prefs.shift_step(),
            rotation_level_guides: self.prefs.rotation_level_guides,
            snap_to_last_location: self.prefs.snap_to_last_location,
            snap_moved_nearest: self.prefs.snap_moved_nearest,
            snap_moved_tangent: self.prefs.snap_moved_tangent,
            snap_scope: vectorcraft_tools::guides::SnapScope {
                // Pattern, opacity mask and symbol editing draw on a layer of their own, which may
                // lie off every artboard: the artboard limit leaves them alone.
                artboard: (self.prefs.snap_active_artboard_only
                    && view.artboard < st.doc.artboards.len()
                    && st.doc.pattern_edit.is_none()
                    && st.doc.mask_edit.is_none()
                    && st.doc.symbol_edit.is_none())
                .then_some(view.artboard),
                isolated: if self.prefs.snap_isolated_group_only { vectorcraft_tools::ordinary_isolation(&st.doc, st.isolation) } else { None },
            },
            force_snap_to_grid: self.prefs.force_snap_to_grid,
            prefer_snap_targets_over_grid: self.prefs.prefer_snap_targets_over_grid,
            snapping_tolerance: self.prefs.snapping_tolerance,
            construction_angles: if self.prefs.construction_guides {
                vectorcraft_tools::guides::construction_angles(&self.prefs.construction_angles)
            } else {
                &[]
            },
            type_path_angle_ticks: self.prefs.type_path_angle_ticks,
            screen: view.screen,
            plane_widget: self.prefs.perspective_widget.show.then_some(self.prefs.perspective_widget.position),
            plane_targets: self.prefs.perspective_widget.targets(),
            global_edit: st.global_edit.as_ref().map_or(&[], |g| g.members.as_slice()),
            interaction_doc: st.interaction.as_ref().map(|it| &*it.doc),
            interaction_base: st.interaction.as_ref().map(|it| (&*it.selection, it.revision)),
        };
        let tool = if lender {
            let Some(tool) = &mut self.lender else { return R::default() };
            tool
        } else {
            &mut self.tool
        };
        match crate::guard::catch_panic(|| f(tool.as_mut(), &cx)) {
            Ok(r) => r,
            Err(msg) => {
                // A bug in the tool: start it afresh and drop its half-done drag.
                let id = tool.id();
                let tool = self.make_tool(id);
                if lender {
                    self.lender = Some(tool);
                } else {
                    self.tool = tool;
                    self.tool_pressed = false;
                }
                let _ = self.cancel_interaction();
                self.tool_panic = Some(EngineError::Internal { cmd: format!("tool `{id}`"), msg });
                R::default()
            }
        }
    }

    /// Runs `f` with the context the tools read for the active document seen through `view`, for code
    /// outside the engine that draws on the tools' geometry (the canvas's selection widgets).
    /// `R::default()` with no document open.
    pub fn with_tool_context<R: Default>(&mut self, view: ViewInfo, f: impl FnOnce(&ToolContext) -> R) -> R {
        self.with_tool_cx(view, |_, cx| f(cx))
    }

    /// The error of a tool that panicked in the last [`Self::with_tool_cx`] call, if any.
    fn take_tool_panic(&mut self) -> Result<()> {
        self.tool_panic.take().map_or(Ok(()), Err)
    }

    /// The active document (its uid) and its [`crate::History::step`].
    fn history_step(&self) -> Option<(u64, (u64, u64))> {
        self.active().map(|d| (d.uid, d.history.step()))
    }

    /// The active document and its selection as they are, to keep before an edit that a press enters. None with no
    /// document open, and during a dialog's live preview, which a press leaves before it acts.
    pub fn shown_document(&self) -> Option<ShownDocument> {
        let st = self.active().filter(|st| st.interaction.as_ref().is_none_or(|it| !it.dialog_preview))?;
        Some(ShownDocument { uid: st.uid, revision: st.revision, doc: st.doc.clone(), selection: st.selection.clone() })
    }

    /// The document the canvas showed when the next press was made ([`Session::shown_document`]), when an edit that
    /// the press entered has changed it since: the tool then finds what was pressed there
    /// ([`Tool::press_shown`]). The press uses it up; a caller whose press may not reach the tool sets None after it.
    pub fn set_press_shown(&mut self, shown: Option<ShownDocument>) {
        self.press_shown = shown.filter(|shown| self.shows_other_state(shown));
    }

    /// Whether `shown` is the active document in another state than it is in now.
    fn shows_other_state(&self, shown: &ShownDocument) -> bool {
        self.active().is_some_and(|st| st.uid == shown.uid && !std::sync::Arc::ptr_eq(&st.doc, &shown.doc))
    }

    /// Hands the tool the press `ev`, made on `shown`, with the document as it is now.
    fn press_tool_on(&mut self, shown: ShownDocument, ev: &PointerEvent, view: ViewInfo) -> Vec<Action> {
        let Some(st) = self.active() else { return vec![] };
        let (doc, selection, revision) = (st.doc.clone(), st.selection.clone(), (st.uid, st.revision));
        self.press_shown = Some(shown);
        let acts = self.with_tool_cx(view, |t, cx| t.press_shown(cx, &ToolContext { doc: &doc, selection: &selection, revision, ..*cx }, ev));
        self.press_shown = None;
        acts
    }

    /// Picks the points and segments of the art the held press was made on again, on every path that the edit the
    /// press entered left selected as a whole, before the first of `acts` that adds to the selection, takes from it or
    /// picks its key. One command puts them all back, and one more the key anchor.
    fn put_back_shown_picks(&mut self, acts: &mut Vec<Action>) {
        let Some((at, keeps)) = acts.iter().enumerate().find_map(|(at, action)| Some((at, changes_selection(action)?))) else { return };
        let Some(picks) = self.shown_picks.take() else { return };
        let Some(st) = self.active().filter(|st| keeps && picks.state == Some((st.uid, st.revision))) else { return };
        let now = &st.selection;
        let shown = &picks.selection;
        let selected: HashSet<NodeId> = now.objects.iter().copied().collect();
        let items: Vec<Value> = shown
            .anchors
            .iter()
            .filter(|(id, _)| selected.contains(id) && now.partial(**id).is_none())
            .map(|(id, anchors)| match shown.segments.get(id) {
                Some(segments) => json!({ "id": id.0, "anchors": anchors, "segments": segments }),
                None => json!({ "id": id.0, "anchors": anchors }),
            })
            .collect();
        if items.is_empty() {
            return;
        }
        let key = shown.key_anchor.filter(|(id, _)| !now.has_key() && selected.contains(id));
        let key = key.map(|(id, (subpath, anchor))| Action::Exec("select.key".into(), json!({ "id": id.0, "anchor": [subpath, anchor] })));
        let picks = Action::Exec("select.anchorsMany".into(), json!({ "items": items, "mode": "replace" }));
        acts.splice(at..at, std::iter::once(picks).chain(key));
    }

    /// Tell the active tool when the history moved, or another document became active, since it
    /// last handled a pointer event or was last told ([`vectorcraft_tools::Tool::history_moved`]).
    /// A lent selection tool is not told.
    fn tell_tool_history_moved(&mut self) {
        if self.lender.is_some() {
            return;
        }
        let now = self.history_step();
        if self.tool_step.is_some_and(|seen| Some(seen) != now) {
            self.tool.history_moved();
            if self.prefs.dimension_options_per_document {
                self.refresh_dimension_style();
            }
        }
        self.tool_step = now;
    }

    /// Feed a pointer event to the active tool. Returns requests for the UI. While the tool computes
    /// an edit on another thread, a press and what follows it are held and made once the edit is
    /// applied, in order ([`Session::tool_poll`]); moves of the pointer with no button held go to
    /// the tool at once.
    pub fn pointer(&mut self, ev: &PointerEvent, view: ViewInfo) -> Result<Vec<UiRequest>> {
        if self.script_running() {
            return if ev.kind == PointerKind::Move { Ok(vec![]) } else { Err(EngineError::Busy) };
        }
        if ev.kind != PointerKind::Move {
            self.script_text_left = None;
        }
        let n = self.next_input();
        if ev.kind != PointerKind::Move && (!self.held_input.is_empty() || self.tool_edit_pending()) {
            self.held_input.push_back((n, HeldInput::Pointer(*ev), view));
            return Ok(vec![]);
        }
        if ev.kind == PointerKind::Move {
            self.held_hover = (!self.held_input.is_empty()).then_some(HeldHover { moved: Some((*ev, view)), next: self.input_count });
        }
        let r = self.pointer_now(ev, view);
        self.note_edit_start(n);
        r
    }

    /// [`Self::pointer`] for each of `evs`, the samples one frame delivers to a tool that builds its
    /// stroke from every position the pointer passed ([`Self::tool_wants_samples`]), and the release
    /// when it comes in that frame. The tool gets every sample, but of a run of previews of one
    /// command only the last is applied, since each preview replaces the one before it. Every other
    /// action of the tool runs in its order, after the preview held before it. The held preview is
    /// applied before the release or any other event that is not a drag, since the release reads the
    /// document as the drag's preview left it. Every preview is applied during a Global Edit, with
    /// Objects on Path selected, or with multiple objects selected, since a preview can change other
    /// paths or their eligibility for joins. Every preview is also applied with New Art Has Basic
    /// Appearance off when the interaction began with a selection, since previews then carry the
    /// inherited new-art paints forward. None of these apply while the selection tool moves or copies
    /// the selection ([`Self::tool_moves_selection`]): only the last preview of the run is applied.
    /// The drag that opens the move or copy is recognized as soon as it is fed, so later drags
    /// in the batch hold their previews. The decision is made again after each event that is not a drag.
    /// Applied or held, a preview of the batch is not on show until the batch ends, so a copy that Alt
    /// asked for and let go of within it is not kept ([`ToolContext::copy_shown`]).
    /// Feeding stops after a sample that fails, that asks the frontend for more than a status
    /// message, or that leaves the tool computing an edit on another thread, so the frontend acts
    /// on it before the samples after it.
    /// Returns how many of `evs` were fed (at least one unless `evs` is empty) and what they ask of
    /// the frontend.
    pub fn pointer_samples(&mut self, evs: &[PointerEvent], view: ViewInfo) -> (usize, Result<Vec<UiRequest>>) {
        let mut ui = vec![];
        let mut failed = None;
        let mut fed = 0;
        let mut holds = self.holds_previews || self.sampled_previews_held();
        let outer = std::mem::replace(&mut self.holds_previews, holds);
        self.feeds_samples = true;
        for ev in evs {
            fed += 1;
            if ev.kind != PointerKind::Drag && !outer {
                self.holds_previews = false;
                match self.apply_sampled_preview() {
                    Ok(asks) => ui.extend(asks),
                    Err(e) => {
                        failed.get_or_insert(e);
                    }
                }
                self.holds_previews = holds;
            }
            let result = self.pointer(ev, view);
            if ev.kind != PointerKind::Drag {
                holds = outer || self.sampled_previews_held();
                self.holds_previews = holds;
            } else if !holds && self.tool_moves_selection() {
                holds = true;
                self.holds_previews = true;
            }
            match result {
                Ok(asks) => {
                    let stop = asks.iter().any(|a| !a.is_for_status_bar());
                    ui.extend(asks);
                    if stop || self.tool_edit_pending() {
                        break;
                    }
                }
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        self.holds_previews = outer;
        let held = if outer { Ok(vec![]) } else { self.apply_sampled_preview() };
        self.feeds_samples = false;
        if let Some(it) = self.active_mut().and_then(|st| st.interaction.as_mut()) {
            it.copy_shown |= it.preview_copied;
        }
        self.measure_queued_copy();
        let r = match (failed, held) {
            (Some(e), _) | (None, Err(e)) => Err(e),
            (None, Ok(more)) => {
                ui.extend(more);
                Ok(ui)
            }
        };
        (fed, r)
    }

    /// Whether [`Self::pointer_samples`] applies only the last of a run of previews.
    fn sampled_previews_held(&self) -> bool {
        self.tool_moves_selection() || !self.preview_affects_later_samples()
    }

    /// Whether the selection tool's Move or Copy drag is open, its own or lent by Cmd. Each of its
    /// previews comes from the pointer and the snap targets gathered when the move began, not from
    /// the document the preview before it left, so the samples of one frame need only the last
    /// preview applied, however many objects are selected.
    pub fn tool_moves_selection(&self) -> bool {
        self.tool.id() == "selection"
            && self.active().and_then(|st| st.interaction.as_ref()).is_some_and(|it| it.tool_joined && matches!(it.label.as_str(), "Move" | "Copy"))
    }

    /// Whether each preview must run because it can change other paths, their eligibility for joins,
    /// or the new-art paints inherited by later previews: with more than one object selected now or
    /// when the interaction began, since the tool reads the other selected paths for joins. Before an
    /// interaction opens, its starting selection is the active document's current selection.
    fn preview_affects_later_samples(&self) -> bool {
        self.active().is_some_and(|st| {
            let selection = st.interaction.as_ref().map_or(&st.selection, |it| it.selection.as_ref());
            (!self.prefs.new_art_basic && !selection.is_empty())
                || selection.objects.len() > 1
                || st.selection.objects.len() > 1
                || st.global_edit.is_some()
                || !crate::cmd::objects_on_path::groups_of(&st.doc, &st.selection.objects).is_empty()
        })
    }

    /// Applies the preview [`Self::pointer_samples`] held, if any, as the tool's own action.
    fn apply_sampled_preview(&mut self) -> Result<Vec<UiRequest>> {
        match self.sampled_preview.take() {
            Some((cmd, p)) => self.apply_actions(vec![Action::Preview(cmd, p)]),
            None => Ok(vec![]),
        }
    }

    /// The number of the next pointer or key event handed to the session.
    fn next_input(&mut self) -> u64 {
        let n = self.input_count;
        self.input_count = n.wrapping_add(1);
        n
    }

    /// How many pointer and key events have been handed to the session ([`Session::pointer`],
    /// [`Session::tool_key`]); with [`Session::input_applied`], a frontend tells when the events it
    /// handed over have been made.
    pub fn input_count(&self) -> u64 {
        self.input_count
    }

    /// Have the events numbered `from..to` ([`Session::input_count`] before and after handing them
    /// over) been made, and the edit they started on another thread applied?
    pub fn input_applied(&self, from: u64, to: u64) -> bool {
        let ours = |n: &u64| (from..to).contains(n);
        !self.held_input.iter().any(|(n, ..)| ours(n)) && !(self.tool_edit_pending() && self.edit_started_by.as_ref().is_some_and(ours))
    }

    /// After event `n` was made: the event that started the edit being computed, if one is.
    fn note_edit_start(&mut self, n: u64) {
        if !self.tool_edit_pending() {
            self.edit_started_by = None;
        } else if self.edit_started_by.is_none() {
            self.edit_started_by = Some(n);
        }
    }

    /// Is the active tool, or the tool Cmd lent the selection tool's drag away from, computing an
    /// edit on another thread?
    fn tool_edit_pending(&self) -> bool {
        self.tool.editing() || self.lender.as_ref().is_some_and(|t| t.editing())
    }

    /// Replays held input in order until another edit starts. If the pointer left, clears the
    /// hover after each event with the button up. If it moved, repeats its last move after the
    /// replayed events, unless they leave the button held. A later Down ends a held leave, and a
    /// later Down, Drag or Up ends a held move ([`HeldHover::ends_at`]).
    fn replay_held_input(&mut self) -> Result<Vec<UiRequest>> {
        let mut ui = vec![];
        let mut failed = None;
        while !self.tool_edit_pending()
            && let Some((n, input, view)) = self.held_input.pop_front()
        {
            if let HeldInput::Pointer(ev) = &input
                && self.held_hover.is_some_and(|hover| hover.ends_at(n, ev.kind))
            {
                self.held_hover = None;
            }
            let r = match input {
                HeldInput::Pointer(ev) => self.pointer_now(&ev, view).map(|mut r| {
                    if ev.kind == PointerKind::Down {
                        r.push(UiRequest::HeldPress { doc: self.active().map(|d| d.uid), pos: ev.pos, tool: self.tool.id() });
                    }
                    r
                }),
                HeldInput::Key(key, mods) => self.tool_key_now(key, mods, view),
            };
            self.note_edit_start(n);
            if self.held_hover.is_some_and(|hover| hover.moved.is_none()) && !self.pointer_held {
                self.clear_tool_hover(view);
            }
            match r {
                Ok(r) => ui.extend(r),
                // The input after it is still made, as it was when each event came on its own.
                Err(e) => failed = failed.or(Some(e)),
            }
        }
        if let Some(HeldHover { moved: Some((ev, view)), .. }) = self.held_hover
            && !self.pointer_held
        {
            match self.pointer_now(&ev, view) {
                Ok(r) => ui.extend(r),
                Err(e) => failed = failed.or(Some(e)),
            }
        }
        if self.held_input.is_empty() {
            self.held_hover = None;
        }
        failed.map_or(Ok(ui), Err)
    }

    fn pointer_now(&mut self, ev: &PointerEvent, view: ViewInfo) -> Result<Vec<UiRequest>> {
        self.borrowed_handle_hover = None;
        let result = self.pointer_event(ev, view, true);
        if result.is_ok() {
            self.note_borrowed_handle_hover(ev, view);
        }
        result
    }

    fn note_borrowed_handle_hover(&mut self, ev: &PointerEvent, view: ViewInfo) {
        if self.tool.id() != "pen"
            || ev.kind != PointerKind::Move
            || !ev.mods.cmd
            || ev.mods.space
            || self.pointer_held
            || self.tool_editing()
            || self.lender.is_some()
            || !self.prefs.anchor_path_labels
            || !self.prefs.allow_snapping
            || !view.smart_guides
            || view.pixel_preview
        {
            return;
        }
        let lent = match self.lent_tool_at(ev.pos, &ev.mods, view) {
            Some("directSelection") => vectorcraft_tools::direct::DirectSelectionTool::new(false),
            Some(vectorcraft_tools::shared::ID) => vectorcraft_tools::direct::DirectSelectionTool::shared_points(),
            _ => return,
        };
        let point = self.with_tool_cx(view, |_, cx| lent.hovered_handle(cx, ev.pos, Mods { cmd: false, ..ev.mods }));
        self.borrowed_handle_hover = point.map(|point| BorrowedHandleHover {
            key: self.hover_key(&ev.mods),
            view,
            widget: self.prefs.perspective_widget,
            pointer: ev.pos,
            point,
        });
    }

    /// The active document (its uid) and [`Session::history_steps`] while a press is held, until
    /// its release, whose tool edits the document only on the release (the Blob Brush, the Shape
    /// Builder, the Knife): no interaction of the tool holds the gesture, so Undo does not see it.
    /// Returns `None` for gestures whose release leaves the document unchanged.
    pub(crate) fn unrecorded_gesture(&self) -> Option<(u64, u64)> {
        let held = self.press_options.is_some() && self.tool.busy() && self.tool.edits_on_release() && !self.in_tool_actions;
        let recorded = self.holds_interaction() || (self.interaction_joined_by_tool() && !crate::cmd::typing_in_progress(self));
        (held && !recorded).then(|| self.active().map(|st| (st.uid, self.history_steps))).flatten()
    }

    /// Drop the press [`Self::unrecorded_gesture`] told of as `before` when Undo or Redo has run
    /// since in the same document: its release would edit the document the step brought back, and
    /// an edit clears the steps to redo.
    pub(crate) fn drop_gesture_after_history(&mut self, before: (u64, u64)) {
        if self.history_steps == before.1 || self.active().is_none_or(|st| st.uid != before.0) {
            return;
        }
        // The selections the press found belong to the document before the step.
        self.press_type_selection = None;
        self.press_point = None;
        if let Err(e) = self.drop_tool_press(self.last_view) {
            log::warn!("dropping the gesture after a history step: {e}");
        }
    }

    /// Is a gesture with a plug-in's tool in progress, seen from outside the tool's own actions and
    /// previews? What it draws is kept only by its release.
    pub(crate) fn plugin_tool_gesture(&self) -> bool {
        !self.in_tool_actions && !self.previewing && self.tool.busy() && vectorcraft_tools::plugin_tool::plugin_id(self.tool.id()).is_some()
    }

    /// Has the history moved, or another document become active, since the last event of the
    /// [`Self::plugin_tool_gesture`] in progress? The gesture then ends with nothing.
    pub(crate) fn plugin_tool_gesture_outdated(&self) -> bool {
        self.plugin_tool_gesture() && self.tool_step.is_some_and(|seen| Some(seen) != self.history_step())
    }

    /// Take back the [`Self::plugin_tool_gesture`] in progress and its preview; the rest of the drag
    /// and its release do nothing.
    pub(crate) fn drop_plugin_tool_gesture(&mut self) {
        if let Err(e) = self.drop_tool_press(self.last_view) {
            log::warn!("dropping the gesture of a plug-in's tool: {e}");
        }
    }

    /// Drop the press in progress (a long touch, a canceled touch, a second finger): nothing it
    /// began is kept. Its interaction is undone, the tool drops the press ([`Tool::drop_press`]:
    /// Escape, as during a drag, for most tools), and a release returns the tool to rest. Of what
    /// the tool asks for along the way, only a cancel and a notify run, so a marquee selects
    /// nothing and a click opens no size dialog. The tool gets back the persistent options it had
    /// when the press began, and none of the press's changes to them are stored. An option set
    /// during the press with [`Self::set_tool_option`] or [`Self::set_tool_options`], or a General ›
    /// Corner Radius change during a Rounded Rectangle press, keeps its new value, also when the
    /// tool lent a selection tool for the press (a Cmd-drag). Setting an option stores all of the
    /// tool's options, the press's changes included, so the dropped press then stores the options
    /// it puts back. A dropped Type press restores the prior selection. The freeform gradient
    /// point selected once the tool took the press is selected again, keeping any selection or
    /// deselection an outside command made during the press. A press held while the tool
    /// computes an edit on another thread has not reached the tool: it is removed from the held
    /// input with the pointer events and tool keys held after it, and the tool is left as it is.
    /// A perspective plane key held after it stays held, since the plane it picks outlasts a
    /// dropped press. Pointer events held after the last held release belong to the press the tool
    /// has, and are removed with it.
    pub fn drop_tool_press(&mut self, view: ViewInfo) -> Result<()> {
        if self.active().is_some_and(|st| st.interaction.is_some()) && self.tool.take_held_interaction_commit() {
            self.commit_interaction()?;
        }
        let (from, held) = self.held_press();
        let keep: Vec<bool> = (self.held_input.iter().enumerate())
            .map(|(j, (_, input, _))| match input {
                _ if j < from => true,
                HeldInput::Pointer(_) => false,
                HeldInput::Key(key, _) => !held || self.plane_key(*key).is_some(),
            })
            .collect();
        let mut keep = keep.into_iter();
        self.held_input.retain(|_| keep.next().unwrap_or(true));
        if self.held_input.is_empty() {
            self.held_hover = None;
        }
        if held {
            return Ok(());
        }
        // Nothing to roll back without a document; the tool still drops the press and gets the release.
        // An interaction the tool neither began nor joined stays, and so does one its drag has left.
        if !self.ended_gesture && self.tool_drag.is_some() && self.tool_drag == self.open_interaction() {
            let _ = self.cancel_interaction();
        }
        let before = self.press_options.take();
        let stored = std::mem::take(&mut self.press_options_stored);
        let type_selection = self.press_type_selection.take();
        let point = self.press_point.take();
        let mut acts = self.with_tool_cx(view, |t, cx| t.drop_press(cx));
        acts.retain(|a| matches!(a, Action::Cancel | Action::Notify(_)));
        let dropped = self.take_tool_panic().and_then(|()| self.apply_actions(acts));
        if let Some((selected, layer)) = type_selection {
            if self.active().is_some_and(|st| st.selection != selected) {
                if let Some(st) = self.active_mut() {
                    st.selection = selected.clone();
                }
                self.select(|_, selection| *selection = selected)?;
            }
            if let Some(st) = self.active_mut()
                && st.active_layer != layer
            {
                st.active_layer = layer;
                st.layer_rows.clear();
            }
        }
        let up = PointerEvent { kind: PointerKind::Up, pos: Point::ZERO, mods: Mods::default(), backquote: false, pressure: 1.0, pen: None };
        let r = dropped.and(self.pointer_event(&up, view, false));
        self.tool_drag = None;
        // A drag out of the object previews the point's removal, which deselects it.
        if let Some(p) = point {
            self.freeform_point = p;
        }
        if let Some((id, opts)) = before
            && id == self.tool.id()
        {
            let now = self.tool.options();
            for (k, v) in &opts {
                if now.get(k) != Some(v) {
                    self.tool.set_option(k, v);
                }
            }
            // The press-start style predates a Keep Dimension Tool Options change made during the press.
            if id == "dimension" {
                let stored = self.effective_dimension_style();
                let mut style = self.tool.options()["style"].clone();
                for key in ["units", "precision", "scale"] {
                    style[key] = stored[key].clone();
                }
                self.tool.set_option("style", &style);
            }
            // An option set during the press stored every option the tool had then, the press's
            // changes included: those stored values are put back too.
            if stored {
                self.keep_tool_settings();
            }
        }
        r.map(drop)
    }

    /// Where the input of the press in progress starts in the held input, and whether the press
    /// itself is held: the last held press when no release is held after it; otherwise the input
    /// after the last held release (all of it when none is held), which follows a press the tool
    /// already has.
    fn held_press(&self) -> (usize, bool) {
        let ends = |kind: PointerKind| matches!(kind, PointerKind::Down | PointerKind::Up);
        match self.held_input.iter().rposition(|(_, input, _)| matches!(input, HeldInput::Pointer(ev) if ends(ev.kind))) {
            Some(i) if matches!(self.held_input.get(i), Some((_, HeldInput::Pointer(ev), _)) if ev.kind == PointerKind::Down) => (i, true),
            Some(i) => (i + 1, false),
            None => (0, false),
        }
    }

    /// The options of `t` that [`Self::store_tool_settings`] stores.
    fn persistent_options(t: &dyn Tool) -> Map<String, Value> {
        let opts = t.options();
        let radius = (t.id() == ROUNDED_RECTANGLE).then_some("cornerRadius");
        let keys = settings::stores(t.id()).flat_map(|(_, keys)| keys.iter().copied()).chain(radius);
        keys.filter_map(|k| opts.get(k).map(|v| (k.to_string(), v.clone()))).collect()
    }

    /// [`Self::pointer`]. Without `keep` (a dropped press's release), the tool's options are not
    /// stored and only the tool's `Cancel` and `Notify` actions run.
    fn pointer_event(&mut self, ev: &PointerEvent, view: ViewInfo, keep: bool) -> Result<Vec<UiRequest>> {
        self.last_view = view;
        // The tool takes this event also when the release before it fails.
        let (kept_first, lost) = match self.end_lost_drag(ev, view) {
            Ok(ui) => (ui, None),
            Err(e) => (vec![], Some(e)),
        };
        let r = self.held_pointer_event(ev, view, keep, kept_first);
        match lost {
            Some(e) => r.and(Err(e)),
            None => r,
        }
    }

    /// [`Self::pointer_event`] once the drag before it is over. The requests start with
    /// `kept_first`, those of that drag's release.
    fn held_pointer_event(&mut self, ev: &PointerEvent, view: ViewInfo, keep: bool, kept_first: Vec<UiRequest>) -> Result<Vec<UiRequest>> {
        match ev.kind {
            PointerKind::Down | PointerKind::Drag => self.pointer_held = true,
            PointerKind::Up | PointerKind::Move => self.pointer_held = false,
            PointerKind::DoubleClick | PointerKind::TripleClick => {}
        }
        if matches!(ev.kind, PointerKind::Down | PointerKind::Up | PointerKind::Move) {
            self.tool_pressed = false;
        }
        // A press acts on the document without a dialog's live preview, as the edit it begins will.
        if ev.kind == PointerKind::Down {
            self.press_left_dialog_preview = self.leave_dialog_preview()?;
        }
        self.note_press_drag(ev);
        let cut_off = self.press_drag.and_then(|press| press.cut_off).is_some();
        match ev.kind {
            // A press that cut off a drag goes back with it, to what the first press found.
            PointerKind::Down if cut_off => self.forget_ended_gesture(),
            PointerKind::Down => {
                self.forget_ended_gesture();
                self.press_options = Some((self.tool.id().to_string(), Self::persistent_options(self.tool.as_ref())));
                self.press_options_stored = false;
                self.press_type_selection =
                    if matches!(self.tool.id(), "type" | "areaType" | "typeOnPath" | "verticalType" | "verticalAreaType" | "verticalTypeOnPath") {
                        self.active().map(|st| (st.selection.clone(), st.active_layer))
                    } else {
                        None
                    };
            }
            PointerKind::Up => {
                self.press_options = None;
                self.press_options_stored = false;
                self.press_type_selection = None;
            }
            _ => {}
        }
        // The Plane Switching Widget takes its clicks whatever the tool.
        if let Some(r) = self.plane_widget_pointer(ev, view) {
            if ev.kind == PointerKind::Up {
                self.press_drag = None;
            }
            return r.map(|ui| kept_first.into_iter().chain(ui).collect());
        }
        if ev.kind == PointerKind::Down
            && let Some(press) = &mut self.press_drag
        {
            press.last = *ev;
        }
        self.leave_draw_inside(ev, view)?;
        self.tell_tool_history_moved();
        self.note_cmd_held(&ev.mods);
        // A Cmd press with the Selection tool arms Select Behind. Cmd+Alt is for Group Selection.
        let arms = ev.kind == PointerKind::Down && ev.mods.cmd && !ev.mods.alt && self.lender.is_none() && self.tool.id() == "selection";
        let (ev, settled) = self.lend_selection_tool(ev, view)?;
        if arms {
            self.behind_armed = Some(self.active().map(|d| d.uid));
        }
        let ev = &ev;
        let lent = self.lender.is_some();
        // Refuse an unavailable drawing target before Circle accepts its first point and values.
        if self.tool.id() == vectorcraft_tools::circle::ID && !self.tool.busy() && ev.kind == PointerKind::Down {
            self.doc()?.target_parent()?;
        }
        let shown = self.press_shown.take().filter(|shown| ev.kind == PointerKind::Down && self.shows_other_state(shown));
        if ev.kind == PointerKind::Down {
            self.tool_pressed = true;
            let picked = shown.as_ref().map(|shown| &shown.selection).filter(|selection| !selection.anchors.is_empty());
            self.shown_picks =
                picked.map(|selection| ShownPicks { state: self.active().map(|st| (st.uid, st.revision)), selection: selection.clone() });
        }
        self.drop_renumbered_press(ev.kind, view);
        let mut acts = match shown {
            Some(shown) => self.press_tool_on(shown, ev, view),
            None => self.with_tool_cx(view, |t, cx| t.pointer(cx, ev)),
        };
        self.put_back_shown_picks(&mut acts);
        if ev.kind == PointerKind::Up {
            self.shown_picks = None;
        }
        if !keep {
            acts.retain(|a| matches!(a, Action::Cancel | Action::Notify(_)));
        }
        let released = keep && ev.kind == PointerKind::Up;
        let r = self.take_tool_panic().and_then(|()| {
            // A gesture may change options (Alt-drag sizes a Liquify brush): keep them.
            if released {
                self.keep_tool_settings();
            }
            // So may the tool once it hears that its edit has run (the radius a Corner Tool drag left).
            let notified = released && acts.iter().any(|a| matches!(a, Action::Notify(_)));
            let mut ui = kept_first;
            ui.extend(self.apply_actions(acts)?);
            if notified {
                self.keep_tool_settings();
            }
            Ok(with_status(ui, settled))
        });
        self.note_pressed_art(ev.kind);
        let kept = if released { self.keep_cut_off_drag() } else { Ok(vec![]) };
        let r = r.and_then(|mut ui| {
            ui.extend(kept?);
            Ok(ui)
        });
        // The tool's own edits do not move the history for it. A selection tool that Cmd lends
        // edits for the lender, which hears of the edit at its next event.
        if !lent {
            self.tool_step = self.history_step();
        }
        match ev.kind {
            PointerKind::Down if !cut_off => self.press_point = Some(self.freeform_point),
            PointerKind::Up => {
                self.press_point = None;
                self.forget_ended_gesture();
            }
            _ => {}
        }
        if ev.kind == PointerKind::Up || (lent && matches!(ev.kind, PointerKind::DoubleClick | PointerKind::TripleClick)) {
            let given_back = self.give_back_tool(view);
            if ev.kind == PointerKind::Up {
                self.press_drag = None;
            }
            given_back?;
        }
        r
    }

    /// In Draw Inside, a double-click with a selection tool outside the geometric bounds of the
    /// object new art goes inside, grown by the selection tolerance, or after that object is gone,
    /// sets the drawing mode to Draw Normal (`view.drawMode {mode: "normal"}`, as Shift+D does).
    /// The tool then takes the double-click as in Draw Normal.
    fn leave_draw_inside(&mut self, ev: &PointerEvent, view: ViewInfo) -> Result<()> {
        if ev.kind != PointerKind::DoubleClick
            || self.draw_mode != crate::DrawMode::Inside
            || !vectorcraft_tools::catalog::is_selection_tool(self.tool.id())
        {
            return Ok(());
        }
        let Some(d) = self.active() else { return Ok(()) };
        let tol = self.prefs.selection_tolerance / view.zoom.max(1e-9);
        let inside = self.draw_inside.and_then(|t| d.doc.bounds_of(&[t], false)).is_some_and(|b| b.inflate(tol, tol).contains(ev.pos));
        if !inside {
            self.execute("view.drawMode", &serde_json::json!({ "mode": "normal" }))?;
        }
        Ok(())
    }

    /// The artboard a guide made from a ruler belongs to: with the Artboard tool, its active
    /// artboard (an artboard guide); with any other tool, none (a canvas guide).
    pub fn ruler_guide_artboard(&self) -> Option<usize> {
        let boards = self.active().map_or(0, |d| d.doc.artboards.len());
        let active = (self.tool.id() == "artboard").then(|| self.tool.options()["active"].as_u64()).flatten();
        active.and_then(|i| usize::try_from(i).ok()).filter(|i| *i < boards)
    }

    /// A guide dragged out of a ruler, whatever the tool: a vertical one out of the left ruler, a
    /// horizontal one out of the top ruler. `ev` is the pointer in document space (a drag, then the
    /// release), over the canvas or not (`on_canvas`). The guide shows where the pointer is over
    /// the canvas, snapped as a moved guide is, and is made where the button is released over it
    /// (one undo step); released anywhere else, none is. With the Artboard tool it is an artboard
    /// guide of the active artboard. With Preferences › Guides & Grid › Artboard Guides with
    /// Cmd/Ctrl + Ruler Drag on, `mods.cmd` on the drag's first event swaps the two: with another
    /// tool the guide is one of the view's active artboard (`view.artboard`), shown and made only
    /// where it lies within that artboard, and with the Artboard tool it is a canvas guide.
    pub fn ruler_guide(&mut self, vertical: bool, ev: &PointerEvent, on_canvas: bool, view: ViewInfo) -> Result<()> {
        use vectorcraft_tools::rulerguide::NewGuide;
        let g = match self.ruler_guide.take() {
            Some(g) => Some(g),
            None => {
                let artboard_tool = self.tool.id() == "artboard";
                let swap = self.prefs.cmd_ruler_drag_artboard_guides && ev.mods.cmd;
                let artboard = self.ruler_guide_artboard();
                let view_board = view.artboard;
                self.with_tool_cx(view, |_, cx| {
                    Some(match (swap, artboard_tool) {
                        (false, _) => NewGuide::new(cx, vertical, artboard),
                        (true, true) => NewGuide::new(cx, vertical, None),
                        (true, false) => NewGuide::within(cx, vertical, view_board),
                    })
                })
            }
        };
        let Some(mut g) = g else { return Ok(()) };
        let acts = self.with_tool_cx(view, |_, cx| g.pointer(cx, ev, on_canvas));
        if ev.kind != PointerKind::Up {
            self.ruler_guide = Some(g);
        }
        let r = self.apply_actions(acts).map(drop);
        if ev.kind == PointerKind::Up {
            self.ended_gesture = false;
        }
        r
    }

    /// The rulers' origin dragged out of their corner, whatever the tool, with the pointer at `p` in
    /// document space (none off the canvas): where it goes, snapped as a drawn point is
    /// ([`vectorcraft_tools::rulerguide::OriginDrag`]) onto what `view` shows. It changes nothing:
    /// the caller sets the origin where the button is released (`document.setRulerOrigin`) and ends
    /// the drag ([`Session::end_ruler_origin_drag`]).
    pub fn ruler_origin_drag(&mut self, p: Option<Point>, view: ViewInfo) -> Option<Point> {
        let mut drag = self.ruler_origin.take().unwrap_or_default();
        let Some(at) = self.with_tool_cx(view, |_, cx| Some(drag.pointer(cx, p))) else { return p };
        self.ruler_origin = Some(drag);
        at
    }

    /// The drag of the rulers' origin ended, released or cancelled: its guides go.
    pub fn end_ruler_origin_drag(&mut self) {
        self.ruler_origin = None;
    }

    /// A guide is being dragged out of a ruler ([`Session::ruler_guide`]): its first event came
    /// and its release has not.
    pub fn ruler_guide_dragging(&self) -> bool {
        self.ruler_guide.is_some()
    }

    /// Time passed while the pointer button is held (`dt` seconds; see [`Tool::tick`]): the
    /// desktop app ticks every frame of a press, agents with `holdMs` on a pointer event.
    pub fn tool_tick(&mut self, dt: f64, view: ViewInfo) -> Result<Vec<UiRequest>> {
        if !self.tool.wants_ticks() {
            return Ok(vec![]);
        }
        let acts = self.with_tool_cx(view, |t, cx| t.tick(cx, dt));
        self.take_tool_panic()?;
        self.apply_actions(acts)
    }

    /// Would the press `ev` go to a tool that samples the screen when the press is let go outside
    /// the app's window ([`Tool::samples_screen`])? False for a press on the Plane Switching Widget,
    /// one lent to a selection tool, and one that waits for an edit or is refused during a script.
    pub fn press_samples_screen(&mut self, ev: &PointerEvent, view: ViewInfo) -> bool {
        ev.kind == PointerKind::Down
            && self.active().is_some()
            && self.tool.samples_screen()
            && !self.script_running()
            && !self.tool_edit_pending()
            && self.held_input.is_empty()
            && self.plane_widget_hit(ev.pos, view).is_none()
            && !self.press_lends_tool(ev, view)
    }

    /// Where a color the active tool samples from the screen now goes ([`Tool::screen_sample`]):
    /// the active fill or stroke, the picked gradient mesh points and the selected characters.
    pub fn tool_screen_sample(&mut self, view: ViewInfo) -> Result<ScreenSample> {
        let mut params = self.with_tool_cx(view, |t, cx| t.screen_sample(cx));
        self.take_tool_panic()?;
        if params.get("stroke").is_none() {
            params["stroke"] = Value::Bool(!self.fill_active);
        }
        Ok(ScreenSample { points: self.sampled_mesh_points(&params), characters: self.proxy_text_selection(), params })
    }

    /// The params of `paint.sampleColor`, besides the color, that give a color to `target`. None
    /// when the mesh points or characters it was meant for are no longer the picked ones, since the
    /// color would then go to other points, or to whole objects. The selection is named while the
    /// active tool paints with the color itself ([`Self::tool_paints`]), so that the color still
    /// goes to the selection.
    pub fn screen_sample_params(&self, target: &ScreenSample) -> Option<Value> {
        let ScreenSample { params, points, characters } = target;
        if self.sampled_mesh_points(params) != *points || (characters.is_some() && self.proxy_text_selection() != *characters) {
            return None;
        }
        let mut params = params.clone();
        let selected = self.active().map(|st| st.selection.objects.as_slice()).unwrap_or_default();
        if params.get("ids").is_none() && !selected.is_empty() && self.tool_paints(params["stroke"] == true) {
            params["ids"] = selected.iter().map(|id| id.0).collect();
        }
        Some(params)
    }

    /// The active tool's picked points of the gradient meshes in the `ids` of `params`, in order.
    /// Empty without `ids`, and when one of the meshes has no point picked, is locked or is no
    /// longer selected: a tool keeps the picks of a mesh that was deselected.
    fn sampled_mesh_points(&self, params: &Value) -> Vec<(NodeId, usize)> {
        let ids: Vec<_> = params.get("ids").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64).map(NodeId).collect();
        let takes_color = self.active().is_some_and(|st| {
            let editable = st.doc.editable();
            ids.iter().all(|id| st.selection.contains(*id) && editable(*id))
        });
        if !takes_color {
            return vec![];
        }
        let picked = crate::cmd::picked_mesh_points_of(self, &ids).unwrap_or_default();
        let mut points: Vec<_> = picked.into_iter().flat_map(|(id, points)| points.into_iter().map(move |i| (id, i))).collect();
        points.sort_unstable();
        points
    }

    /// Does the active tool want [`Session::tool_tick`]s now?
    pub fn tool_wants_ticks(&self) -> bool {
        self.tool.wants_ticks()
    }

    /// Does the active tool count time with no pointer button held
    /// ([`vectorcraft_tools::Tool::wants_ticks_without_press`])?
    pub fn tool_wants_ticks_without_press(&self) -> bool {
        self.tool.wants_ticks_without_press()
    }

    /// Did the active tool leave part of its overlays for the next frame
    /// ([`vectorcraft_tools::Tool::overlays_pending`])?
    pub fn tool_overlays_pending(&self) -> bool {
        self.tool.overlays_pending()
    }

    /// Does the active tool build a stroke from every position the pointer passed
    /// ([`vectorcraft_tools::Tool::wants_samples`])?
    pub fn tool_wants_samples(&self) -> bool {
        self.tool.wants_samples()
    }

    /// Does a stroke the active tool draws now vary with an airbrush pen's finger wheel
    /// ([`vectorcraft_tools::Tool::reads_wheel`])? False with no document open.
    pub fn tool_reads_wheel(&mut self, view: ViewInfo) -> bool {
        self.with_tool_cx(view, |t, cx| t.reads_wheel(cx))
    }

    /// Does a stroke the active tool draws now take a pen's pressure, tilt, bearing, rotation or
    /// finger wheel ([`vectorcraft_tools::Tool::reads_pen`])? False with no document open.
    pub fn tool_reads_pen(&self) -> bool {
        self.active.is_some() && self.tool.reads_pen()
    }

    /// Is the active tool waiting for work it runs on another thread ([`Tool::waiting`]), is input
    /// held until an edit it computes is applied, or are requests for the UI left from making it?
    pub fn tool_waiting(&self) -> bool {
        self.tool.waiting() || !self.held_input.is_empty() || !self.held_ui.is_empty()
    }

    /// Lets the active tool check on the work [`Session::tool_waiting`] reports, and with `wait`
    /// wait for it to finish ([`Tool::poll`]); an edit the work made is applied, and then the input
    /// held for it is made. Returns requests for the UI, those left from making held input where
    /// nothing could take them first ([`Session::finish_tool_edit_later`]).
    pub fn tool_poll(&mut self, view: ViewInfo, wait: bool) -> Result<Vec<UiRequest>> {
        if self.settling_tool_edit {
            return Ok(vec![]);
        }
        self.settling_tool_edit = true;
        let r = self.tool_poll_now(view, wait);
        self.settling_tool_edit = false;
        // On an error the requests left wait for the next poll.
        let r = r?;
        let mut ui = std::mem::take(&mut self.held_ui);
        ui.extend(r);
        Ok(ui)
    }

    fn tool_poll_now(&mut self, view: ViewInfo, wait: bool) -> Result<Vec<UiRequest>> {
        let acts = self.with_tool_cx(view, |t, cx| t.poll(cx, wait));
        self.take_tool_panic()?;
        let applied = !acts.is_empty();
        let mut ui = self.apply_actions(acts)?;
        if !self.tool_edit_pending() {
            self.edit_started_by = None;
            // The input held for an edit applied now is made at the next poll, so what waits for the
            // edit alone (a `ui.pointer` reply) sees the document as the edit left it.
            if !applied {
                ui.extend(self.replay_held_input()?);
            }
        }
        Ok(ui)
    }

    /// Is the active tool computing an edit on another thread ([`Tool::editing`]), or is input held
    /// until it is applied?
    pub fn tool_editing(&self) -> bool {
        self.tool_edit_pending() || !self.held_input.is_empty()
    }

    /// Waits for the edit the active tool computes on another thread and applies it
    /// ([`Tool::finish_edit`]), then makes the input held for it, waiting in turn for an edit that
    /// starts, so what runs next sees the document as the gestures left it. Commands, saves, option
    /// changes, interactions, undo scopes and tool or document switches call it first. Returns
    /// requests for the UI, with those left from earlier ([`Session::finish_tool_edit_later`]); on
    /// an error, the next [`Session::tool_poll`] returns them.
    pub fn finish_tool_edit(&mut self) -> Result<Vec<UiRequest>> {
        if self.settling_tool_edit {
            return Ok(vec![]);
        }
        let mut ui = std::mem::take(&mut self.held_ui);
        if self.tool_editing() {
            self.settling_tool_edit = true;
            let r = self.finish_tool_edit_now();
            self.settling_tool_edit = false;
            match r {
                Ok(r) => ui.extend(r),
                Err(e) => {
                    ui.append(&mut self.held_ui);
                    self.held_ui = ui;
                    return Err(e);
                }
            }
        }
        Ok(ui)
    }

    /// [`Session::finish_tool_edit`] for a caller that cannot hand requests to the UI (a command, a
    /// tool switch): the next [`Session::tool_poll`] returns them, and [`Session::tool_waiting`]
    /// holds until then.
    pub(crate) fn finish_tool_edit_later(&mut self) -> Result<()> {
        let ui = self.finish_tool_edit()?;
        self.held_ui.extend(ui);
        Ok(())
    }

    fn finish_tool_edit_now(&mut self) -> Result<Vec<UiRequest>> {
        let mut ui = vec![];
        let mut failed = None;
        loop {
            match self.finish_pending_edit() {
                Ok(r) => ui.extend(r),
                Err(e) => failed = failed.or(Some(e)),
            }
            // A tool that cannot finish its edit keeps the input held.
            if self.tool_edit_pending() {
                break;
            }
            self.edit_started_by = None;
            if self.held_input.is_empty() {
                break;
            }
            match self.replay_held_input() {
                Ok(r) => ui.extend(r),
                Err(e) => failed = failed.or(Some(e)),
            }
        }
        match failed {
            None => Ok(ui),
            Some(e) => {
                self.held_ui.extend(ui);
                Err(e)
            }
        }
    }

    /// Waits for the edit being computed and applies it: the active tool's, or that of the tool
    /// Cmd lent the selection tool's drag away from, which is active meanwhile.
    fn finish_pending_edit(&mut self) -> Result<Vec<UiRequest>> {
        if self.tool.editing() {
            let acts = self.with_tool_cx(self.last_view, |t, cx| t.finish_edit(cx));
            self.take_tool_panic()?;
            return self.apply_actions(acts);
        }
        let Some(lender) = self.lender.take_if(|t| t.editing()) else { return Ok(vec![]) };
        let lent = std::mem::replace(&mut self.tool, lender);
        let acts = self.with_tool_cx(self.last_view, |t, cx| t.finish_edit(cx));
        let r = self.take_tool_panic().and_then(|()| self.apply_actions(acts));
        self.lender = Some(std::mem::replace(&mut self.tool, lent));
        r
    }

    /// Reports whether the last queued press or release is a press.
    fn queued_pointer_held(&self) -> bool {
        self.held_input.iter().rev().find_map(|(_, input, _)| match input {
            HeldInput::Pointer(ev) if matches!(ev.kind, PointerKind::Down | PointerKind::Up) => Some(ev.kind),
            _ => None,
        }) == Some(PointerKind::Down)
    }

    /// Drops the edit the active tool, or the tool Cmd lent the selection tool's drag away from,
    /// computes on another thread, with the input held for it. False when there is none, and while
    /// a press held for the edit is not released: Escape cancels that gesture once it is made.
    fn cancel_pending_edit(&mut self) -> bool {
        if self.queued_pointer_held() {
            return false;
        }
        let canceled = self.tool.cancel_edit() || self.lender.as_mut().is_some_and(|t| t.cancel_edit());
        if canceled {
            self.held_input.clear();
            self.held_hover = None;
            self.edit_started_by = None;
        }
        canceled
    }

    /// A key for the active tool. While the tool computes an edit on another thread, Escape cancels
    /// the edit and the input held for it ([`Self::cancel_pending_edit`]), and any other key is held and made once the edit is
    /// applied, after the input held before it.
    pub fn tool_key(&mut self, key: ToolKey, mods: Mods, view: ViewInfo) -> Result<Vec<UiRequest>> {
        if self.script_running() {
            return Err(EngineError::Busy);
        }
        self.script_text_left = None;
        let n = self.next_input();
        if key == ToolKey::Escape && self.cancel_pending_edit() {
            return Ok(vec![]);
        }
        if self.tool_editing() {
            self.held_input.push_back((n, HeldInput::Key(key, mods), view));
            return Ok(vec![]);
        }
        let r = self.tool_key_now(key, mods, view);
        self.note_edit_start(n);
        r
    }

    fn tool_key_now(&mut self, key: ToolKey, mods: Mods, view: ViewInfo) -> Result<Vec<UiRequest>> {
        // A key acts on the text on show: a panel field's preview is kept first as its own undo step.
        if self.field_preview_open() {
            // Escape during a gesture that a command already ended leaves the preview open.
            if key == ToolKey::Escape && self.ended_gesture && self.pointer_held {
                return Ok(vec![]);
            }
            self.commit_interaction()?;
        }
        self.tell_tool_history_moved();
        self.note_cmd_held(&mods);
        // 1–4 pick the active perspective plane while the grid is shown.
        if let Some(plane) = self.plane_key(key) {
            self.execute("perspective.plane.set", &serde_json::json!({ "plane": plane.id() }))?;
            if self.tool_id() == "perspectiveSelection" {
                let acts = self.with_tool_cx(view, |t, cx| t.key(cx, key, mods));
                self.take_tool_panic()?;
                return self.apply_actions(acts);
            }
            return Ok(vec![]);
        }
        // Read the tracked range before the tool clamps its offsets to the frame on show.
        let step_place = (mods.alt
            && matches!(key, ToolKey::Left | ToolKey::Right | ToolKey::Up | ToolKey::Down)
            && self.active().and_then(|st| st.interaction.as_ref()).is_some_and(|it| it.dialog_preview)
            && self.has_preview_text_place())
        .then(|| {
            self.tool_text_offsets().map(|shown| {
                let baseline = self.preview_text_place().and_then(|story| {
                    self.visible_text_place(story)?;
                    Some((story, self.preview_text_offsets()?))
                });
                (shown, baseline)
            })
        })
        .flatten();
        // Keys that move the caret read the layout on show, and so does Cmd+Enter, which ends the edit.
        let ends_edit = key == ToolKey::Enter && mods.cmd && !mods.shift && !mods.alt;
        let mut acts = if matches!(key, ToolKey::Enter | ToolKey::Tab | ToolKey::Backspace | ToolKey::Delete) && !ends_edit {
            let affinity = match key {
                ToolKey::Delete => TextAffinity::After,
                ToolKey::Backspace => TextAffinity::Before,
                _ => TextAffinity::Current,
            };
            if matches!(key, ToolKey::Delete | ToolKey::Backspace) && !self.key_deletion_fits_baseline(affinity, mods.cmd || mods.alt) {
                return Err(EngineError::Other(TEXT_EDIT_OUTSIDE_ONE_FRAME.into()));
            }
            self.with_text_edit_cx(view, affinity, false, |t, cx| t.key(cx, key, mods))?
        } else {
            self.with_tool_cx(view, |t, cx| t.key(cx, key, mods))
        };
        self.take_tool_panic()?;
        // Move the tool and the command's range to the document the step edits.
        if let Some((shown, baseline)) = step_place {
            for action in &mut acts {
                if let Action::Exec(cmd, params) = action
                    && cmd == "type.step"
                    && params.get("id").is_some()
                {
                    let Some((story, place @ (frame, anchor, caret))) = baseline else {
                        self.put_tool_text_place(shown);
                        return Err(EngineError::Other(TEXT_EDIT_OUTSIDE_ONE_FRAME.into()));
                    };
                    self.stage_baseline_text_place(story, shown.0, place);
                    params["id"] = Value::from(frame.0);
                    params["start"] = Value::from(anchor.min(caret));
                    params["end"] = Value::from(anchor.max(caret));
                }
            }
        }
        // A key that cancels a gesture may put back options the gesture changed (Escape on an
        // arc, spiral or grid drag): keep them.
        if acts.contains(&Action::Cancel) {
            self.keep_tool_settings();
        }
        let result = self.apply_actions(acts);
        self.text_place_back_on_show();
        self.note_text_place_moved();
        if self.lender.is_none() {
            self.tool_step = self.history_step();
        }
        result
    }

    /// Typed text for the active tool (Type tool).
    pub fn tool_text(&mut self, text: &str, view: ViewInfo) -> Result<Vec<UiRequest>> {
        if self.script_running() {
            return Err(EngineError::Busy);
        }
        self.tell_tool_history_moved();
        let acts = self.with_text_edit_cx(view, TextAffinity::Current, false, |t, cx| t.text_input(cx, text))?;
        self.take_tool_panic()?;
        let result = self.apply_actions(acts);
        self.text_place_back_on_show();
        if self.lender.is_none() {
            self.tool_step = self.history_step();
        }
        result
    }

    /// Would [`Session::tool_text`] insert `copied`, the characters copied last, for `text` now? The
    /// Type tool pastes them with their formatting only then. While a dialog's preview shows, the
    /// caret can be at another place of the document without it, so the answer is yes there.
    pub fn tool_text_inserts(&mut self, text: &str, copied: &str, view: ViewInfo) -> bool {
        let previewed = self.active().and_then(|st| Some((&st.doc, st.interaction.as_ref()?)));
        previewed.is_some_and(|(doc, it)| it.dialog_preview && !std::sync::Arc::ptr_eq(doc, &it.doc))
            || self.with_tool_cx(view, |t, cx| t.text_as_inserted(cx, text)).as_deref() == Some(copied)
    }

    /// Text typed on the keyboard (a key or an IME commit) for the active tool: as
    /// [`Session::tool_text`], and Typographer's Quotes may also set a lone typed `”` as an opening
    /// quote ([`vectorcraft_tools::ToolContext::typed_from_keyboard`]). The Glyphs panel and pastes
    /// use [`Session::tool_text`], so their quotes stay as inserted.
    pub fn tool_typed_text(&mut self, text: &str, view: ViewInfo) -> Result<Vec<UiRequest>> {
        self.keyboard_text = true;
        let r = self.tool_text(text, view);
        self.keyboard_text = false;
        r
    }

    /// Whether the active tool currently owns keyboard text input, as the Type tool does while editing.
    pub fn tool_wants_text(&self) -> bool {
        self.tool.wants_text()
    }

    /// Whether the active tool's on-canvas value box is open (see `Tool::value_box_open`): typed
    /// digits then go to [`Self::tool_typed_text`].
    pub fn tool_value_box_open(&mut self) -> bool {
        self.tell_tool_history_moved();
        self.tool.value_box_open()
    }

    /// Whether the active tool's open value box takes a character of `text` (see
    /// `Tool::value_box_takes`).
    pub fn tool_value_box_takes(&mut self, text: &str) -> bool {
        self.tell_tool_history_moved();
        self.tool.value_box_takes(text)
    }

    /// Select All, or the emptying half of Cut, in the active tool's open value box (see
    /// `Tool::value_box_edit`). Returns whether the box changed; the document does not.
    pub fn tool_value_box_edit(&mut self, edit: vectorcraft_tools::value_box::ValueEdit, view: ViewInfo) -> Result<bool> {
        if self.script_running() {
            return Err(EngineError::Busy);
        }
        self.tell_tool_history_moved();
        let changed = self.with_tool_cx(view, |t, cx| t.value_box_edit(cx, edit));
        self.take_tool_panic()?;
        Ok(changed)
    }

    /// IME marked text for the active tool (see `Tool::ime_preedit`; `active_chars` counts
    /// characters).
    pub fn tool_preedit(&mut self, text: &str, active_chars: Option<std::ops::Range<usize>>, view: ViewInfo) -> Result<Vec<UiRequest>> {
        if text.is_empty() && !self.tool_composing() {
            return Ok(vec![]);
        }
        let acts = self.with_text_edit_cx(view, TextAffinity::Current, true, |t, cx| t.ime_preedit(cx, text, active_chars))?;
        self.take_tool_panic()?;
        let result = self.apply_actions(acts);
        self.text_place_back_on_show();
        result
    }

    /// An IME replaces text around its composition before committing: delete `before`/`after`
    /// units around the selection or pre-edit. The selection/pre-edit itself is preserved (the
    /// following commit replaces it), and the commit shares the typing session, so the replacement
    /// is one undo step.
    pub fn tool_ime_delete_surrounding(
        &mut self,
        before: usize,
        after: usize,
        unit: vectorcraft_tools::SurroundingUnit,
        view: ViewInfo,
    ) -> Result<Vec<UiRequest>> {
        if !self.surrounding_deletion_fits_baseline(before, after, unit) {
            return Err(EngineError::Other(TEXT_EDIT_OUTSIDE_ONE_FRAME.into()));
        }
        let acts = self.with_text_edit_cx(view, TextAffinity::Current, true, |t, cx| t.ime_delete_surrounding(cx, before, after, unit))?;
        self.take_tool_panic()?;
        let result = self.apply_actions(acts);
        self.text_place_back_on_show();
        result
    }

    /// The active tool's stable IME owner `(document uid, target id, replacement epoch)`: the
    /// document uid changes on document replacement, the epoch when the same target is started
    /// afresh. Ordinary edits and caret moves leave both unchanged.
    pub fn tool_ime_target(&mut self, view: ViewInfo) -> Option<(u64, u64, u64)> {
        self.with_tool_cx(view, |t, cx| t.ime_target(cx))
    }

    /// Is the active tool showing uncommitted IME text?
    pub fn tool_composing(&self) -> bool {
        self.tool.composing()
    }

    /// The caret line (document space) the IME candidate window follows.
    pub fn tool_ime_caret(&mut self, view: ViewInfo) -> Option<(Point, Point)> {
        self.with_tool_cx(view, |t, cx| t.ime_caret(cx))
    }

    /// Ends the active tool's hover ([`vectorcraft_tools::Tool::hover_ended`]). Keeps it cleared on
    /// replay when held input has no unreleased press. A held interaction the tool kept open (the
    /// Gradient tool's joined click) is committed first, so leaving the canvas keeps it as its own
    /// undo step.
    pub fn tool_hover_ended(&mut self, view: ViewInfo) {
        let kept = !self.held_input.is_empty() && !self.queued_pointer_held();
        self.held_hover = kept.then_some(HeldHover { moved: None, next: self.input_count });
        self.clear_tool_hover(view);
    }

    fn clear_tool_hover(&mut self, view: ViewInfo) {
        self.borrowed_handle_hover = None;
        self.with_tool_cx(view, |t, cx| t.hover_ended(cx));
        if self.active().is_some_and(|st| st.interaction.is_some())
            && self.tool.take_held_interaction_commit()
            && let Err(e) = self.commit_interaction()
        {
            log::warn!("committing the tool's held interaction on leaving the canvas: {e}");
        }
    }

    /// Ends the hover on an automation `leave` when the button is up and no queued press is unreleased.
    pub fn pointer_left(&mut self, view: ViewInfo) {
        if !self.pointer_held && !self.queued_pointer_held() {
            self.tool_hover_ended(view);
        }
    }

    /// A press on the canvas went elsewhere ([`vectorcraft_tools::Tool::press_elsewhere`]).
    pub fn tool_press_elsewhere(&mut self) {
        self.borrowed_handle_hover = None;
        self.tool.press_elsewhere();
    }

    /// Whether the active tool's hover depends on what lies under a still pointer
    /// ([`vectorcraft_tools::Tool::wants_rehover`]).
    pub fn tool_wants_rehover(&self) -> bool {
        self.tool.wants_rehover()
    }

    pub fn tool_busy(&self) -> bool {
        self.tool.busy()
    }

    /// Whether the running Rotate drag turns only the selection's bounding box; `None` while none runs
    /// ([`vectorcraft_tools::Tool::rotating_box_only`]).
    pub fn tool_rotating_box_only(&self) -> Option<bool> {
        self.tool.rotating_box_only()
    }

    /// Whether the active tool's pointer is loaded with text from a port and no press is placing it
    /// ([`vectorcraft_tools::Tool::holds_loaded_text`]).
    pub fn tool_holds_loaded_text(&self) -> bool {
        self.tool.holds_loaded_text() && !self.pointer_held
    }

    /// Whether the release of the held press can edit the document (`Tool::edits_on_release`). For a Type tool, a press
    /// away from type can create new type on release. A plain click away during an edit only ends the edit.
    pub fn tool_edits_on_release(&self) -> bool {
        self.tool.edits_on_release()
    }

    /// Whether a tool began or joined the active document's interaction.
    pub fn interaction_joined_by_tool(&self) -> bool {
        self.active().and_then(|st| st.interaction.as_ref()).is_some_and(|it| it.tool_joined)
    }

    /// Is the pointer button held: was the last pointer event a press or a drag, not a release or a
    /// move? A tool that is busy while the button is not held is waiting between its clicks (the
    /// Dimension tool after its first point).
    pub fn pointer_held(&self) -> bool {
        self.pointer_held
    }

    /// Does the active tool, or the tool it lends for the press, hold the press the pointer holds:
    /// did it take that press, and is the press not over ([`Self::forget_tool_press`])? Some tools
    /// take a press before they are busy: the Dimension tool until its first point is picked, and
    /// the Rotate tool until its drag begins. A tool chosen or started afresh during the press (by a
    /// document switch, a script or a pick) holds none, and neither does the tool a Cmd press lent
    /// from once it is given back during the press, though it may be busy between its own clicks.
    pub fn tool_holds_press(&self) -> bool {
        self.pointer_held && self.tool_pressed
    }

    /// The press the active tool took is over with the button still down: the app passes on no drag
    /// of it. A color pick acts when the button goes down, and Escape on the canvas ends a press
    /// ([`Self::tool_holds_press`]).
    pub fn forget_tool_press(&mut self) {
        self.tool_pressed = false;
    }

    /// Whether a tool gesture is holding a dialog's preview until its edit ends.
    pub fn dialog_preview_suspended(&self) -> bool {
        (self.press_left_dialog_preview && (self.pointer_held || self.tool_editing()))
            || self.active().and_then(|st| st.interaction.as_ref()).is_some_and(|it| {
                it.over_dialog_preview
                    || (it.dialog_preview && ((self.pointer_held && self.tool.busy() && self.tool.edits_on_release()) || self.tool_editing()))
            })
    }

    /// Records the Cmd/Ctrl release during a held pointer gesture without moving the tool.
    pub fn pointer_cmd_released(&mut self) {
        if self.pointer_held {
            self.tool.pointer_cmd_released();
        }
    }

    /// What the Info panel shows for the active tool as it is now
    /// ([`vectorcraft_tools::Tool::readout`]), in the view of the last pointer event.
    pub fn tool_readout(&mut self) -> Option<vectorcraft_tools::Readout> {
        self.with_tool_cx(self.last_view, |t, cx| t.readout(cx))
    }

    /// Is the active tool moving, scaling or rotating the selection with a drag?
    pub fn tool_transforming(&self) -> bool {
        self.tool.transforming()
    }

    /// Is the active tool resizing the selection by a bounding-box handle?
    pub fn tool_resizing(&self) -> bool {
        self.tool.resizing()
    }

    /// Does the canvas draw the bounding box around a shape being drawn: the active tool is drawing
    /// a new shape whose box it shows once drawn (see `Tool::drawing_boxed`), and General › Show
    /// Bounding Box While Moving and Drawing is on?
    pub fn draws_new_shape_box(&self) -> bool {
        self.prefs.bounding_box_while_moving_and_drawing && self.tool.drawing_boxed()
    }

    /// Has the interaction no preview applied to the document: none has run yet, the last one failed,
    /// or Real-time Drawing is off and the document is still the interaction's snapshot?
    pub fn interaction_unapplied(&self) -> bool {
        self.active().is_some_and(|d| d.interaction.as_ref().is_some_and(|it| it.preview.is_none() || std::sync::Arc::ptr_eq(&it.doc, &d.doc)))
    }

    /// The bounding box of the selection a move drag is carrying (an Alt-drag copy included).
    /// The box is measured once for the starting document and again when a command or a patch
    /// replaces that document. The latest preview offsets the box by its move.
    /// With General › Show Bounding Box While Moving and Drawing on, this applies to every tool
    /// that moves the selection. With it off, it applies only to the Selection
    /// tool with Real-time Drawing off, where the document moves on release. `None` for any other
    /// drag, and before a preview has moved the selection.
    pub fn move_drag_box(&self) -> Option<vectorcraft_doc::OrientedBox> {
        if !self.tool.moving() {
            return None;
        }
        let st = self.active()?;
        let it = st.interaction.as_ref()?;
        let deferred = std::sync::Arc::ptr_eq(&it.doc, &st.doc);
        if !self.prefs.bounding_box_while_moving_and_drawing && !(self.tool.id() == "selection" && deferred) {
            return None;
        }
        if !matches!(it.label.as_str(), "Move" | "Copy") {
            return None;
        }
        let (cmd, p) = it.preview.as_ref()?;
        if cmd != "object.transform" || p.get("objects").and_then(Value::as_bool) == Some(false) {
            return None;
        }
        let [a, b, c, d, e, f] = crate::cmd::matrix_param(p, "matrix")?.as_coeffs();
        if !(a == 1.0 && b == 0.0 && c == 0.0 && d == 1.0) {
            return None;
        }
        let (measure, square) = (self.bounds_measure(), self.prefs.bounding_box_stays_square);
        let start = (*it.move_box.get_or_init(|| {
            let objects = crate::cmd::outermost(&it.doc, it.selection.objects.clone());
            let shown = vectorcraft_doc::hit::drawn_document(&it.doc, objects.iter().copied());
            vectorcraft_render::effects::preview::box_bounds_with(&shown, &objects, measure, square)
        }))?;
        let moved = start.to_local(Point::new(e, f)).to_vec2();
        Some(vectorcraft_doc::OrientedBox { rect: start.rect + moved, ..start })
    }

    /// Does the active tool take `key` ahead of the shortcuts bound to it (see `Tool::claims_key`)?
    pub fn tool_claims_key(&mut self, key: ToolKey, view: ViewInfo) -> bool {
        self.tell_tool_history_moved();
        self.plane_key(key).is_some() || self.with_tool_cx(view, |t, cx| t.claims_key(cx, key))
    }

    /// Does the active tool take `key`, pressed with `mods` held, ahead of the shortcuts bound to it
    /// (see `Tool::claims_key_with`)? With no gesture running, the perspective grid takes
    /// its plane keys only without Shift, Alt, Cmd or Ctrl; a gesture gets them with the keys that
    /// constrain it.
    pub fn tool_claims_key_with(&mut self, key: ToolKey, mods: Mods, view: ViewInfo) -> bool {
        self.tell_tool_history_moved();
        let plain = !(mods.shift || mods.alt || mods.cmd || mods.ctrl);
        (plain || self.tool_busy()) && self.plane_key(key).is_some() || self.with_tool_cx(view, |t, cx| t.claims_key_with(cx, key, mods))
    }

    /// The anchors of other paths that an arrow key moves with the direct-selected ones, and the curves it
    /// bends with a picked one, as the `with` of `object.nudge` (see `Tool::nudged_along`).
    pub fn tool_nudged_along(&mut self, view: ViewInfo) -> Vec<Value> {
        self.with_tool_cx(view, |t, cx| t.nudged_along(cx))
    }

    /// The picked mesh points that an arrow key moves with the rest of the selection, as the `meshPoints` of
    /// `object.nudge` (see `Tool::nudged_mesh_points`).
    pub fn tool_nudged_mesh_points(&mut self, view: ViewInfo) -> Vec<Value> {
        self.with_tool_cx(view, |t, cx| t.nudged_mesh_points(cx))
    }

    /// The current state of a toggle the active tool can change with `key`.
    pub fn tool_key_toggle_state(&mut self, key: ToolKey, view: ViewInfo) -> Option<bool> {
        self.with_tool_cx(view, |t, cx| t.key_toggle_state(cx, key))
    }

    /// Has the active tool started something that Escape ends while no button is pressed (see
    /// `Tool::ends_on_escape`)?
    pub fn tool_ends_on_escape(&mut self, view: ViewInfo) -> bool {
        self.tell_tool_history_moved();
        self.with_tool_cx(view, |t, cx| t.ends_on_escape(cx))
    }

    /// The point a path the active tool is drawing goes on from, and the direction the path
    /// arrives there in (see `Tool::drawing_end`).
    pub fn tool_drawing_end(&mut self, view: ViewInfo) -> Option<(Point, Option<craft_geom::Vec2>)> {
        self.with_tool_cx(view, |t, cx| t.drawing_end(cx))
    }

    /// The end of an open path that the active tool is drawing on from (see `Tool::continued_end`).
    pub fn tool_continued_end(&mut self, view: ViewInfo) -> Option<vectorcraft_tools::ContinuedEnd> {
        self.with_tool_cx(view, |t, cx| t.continued_end(cx))
    }

    /// The outline of the active tool's brush tip while its center is at the pointer (see
    /// `Tool::pointer_ring`).
    pub fn tool_pointer_ring(&mut self, view: ViewInfo) -> Option<vectorcraft_tools::TipRing> {
        self.with_tool_cx(view, |t, cx| t.pointer_ring(cx))
    }

    /// The circle of the active tool's brush, drawn round the tool's own cursor (see
    /// `Tool::pointer_circle`).
    pub fn tool_pointer_circle(&mut self, view: ViewInfo) -> Option<vectorcraft_tools::BrushCircle> {
        self.with_tool_cx(view, |t, cx| t.pointer_circle(cx))
    }

    /// The perspective grid's overlays: the grid, and the Plane Switching Widget with its Hide Grid
    /// button while the widget shows (the start of [`Self::overlays`]).
    pub fn grid_overlays(&self, view: ViewInfo) -> Vec<Overlay> {
        let Some(d) = self.active() else { return vec![] };
        let w = self.prefs.perspective_widget;
        let place = w.show.then_some(WidgetPlace { screen: view.screen.as_ref(), corner: w.position });
        vectorcraft_tools::distort::perspective::grid_overlays_in(&d.doc, 1.0 / view.zoom.max(1e-9), place)
    }

    /// The outlines of the art a drag of the active tool transforms, where the canvas drew it before
    /// the drag, while the tool asks for them ([`Tool::shows_original`]): the objects selected whole
    /// and the paths with selected anchors. None while no preview has moved the art, as with Real-time
    /// Drawing off, where it stays in place until the release, or with an object selected in a symbol
    /// instance's art, which stays where it is. They are kept for as long as the previews start from
    /// the same document.
    fn original_outlines(&mut self) -> Option<Overlay> {
        let kept = self.original_outlines.take();
        let st = self.active().filter(|_| self.tool.shows_original())?;
        let it = st.interaction.as_ref().filter(|it| it.preview.is_some() && !it.preview_queued && !std::sync::Arc::ptr_eq(&it.doc, &st.doc))?;
        let snapshot = (st.uid, it.revision);
        let outlines = kept.filter(|o| o.snapshot == snapshot).unwrap_or_else(|| {
            let mut ids = it.selection.whole();
            ids.extend(it.selection.anchors.keys());
            let paths = outlines_of(&it.doc, &ids).into();
            let revision = crate::cmd::globaledit::next_outlines_revision();
            OriginalOutlines { snapshot, overlay: Overlay::Outlines { paths, color: FEEDBACK, revision } }
        });
        let overlay = outlines.overlay.clone();
        self.original_outlines = Some(outlines);
        Some(overlay)
    }

    /// What the canvas draws over the document in `view`: the active tool's own marks, the perspective
    /// grid, guides and Global Edit highlights, the outlines of a preview that Real-time Drawing off
    /// holds back, and the outlines of the art as it was, for a drag that asks for them
    /// ([`Tool::shows_original`]).
    pub fn overlays(&mut self, view: ViewInfo) -> Vec<Overlay> {
        // The Blend tool's first pick is not marked after an edit that dropped it.
        self.tell_tool_history_moved();
        let deferred_preview = self.unapplied_interaction_preview();
        let deferred_box = deferred_preview
            .as_ref()
            .filter(|(cmd, _)| self.measures_free_transform_box(cmd))
            .and_then(|(cmd, p)| self.deferred_feedback(cmd, p)?.transform_box.map(|(bx, _)| bx));
        let mut v: Vec<Overlay> = self.original_outlines().into_iter().collect();
        v.extend(self.with_tool_cx(view, |t, cx| t.overlays(&ToolContext { deferred_box, ..*cx })));
        if let Some(hover) = self.borrowed_handle_hover
            && self.prefs.allow_snapping
            && hover.key == self.hover_key(&hover.key.mods)
            && hover.view == view
            && hover.widget == self.prefs.perspective_widget
            && self.prefs.anchor_path_labels
            && !self.pointer_held
            && !self.tool_editing()
            && self.lender.is_none()
        {
            v.retain(|o| !matches!(o, Overlay::Label { .. }));
            let color = self.with_tool_cx(view, |_, cx| cx.smart_guide_color);
            v.push(Overlay::Label { p: hover.point, text: "handle".into(), color });
        }
        // The Type tools draw the ports of selected type themselves.
        if !matches!(self.tool.id(), "type" | "areaType" | "typeOnPath" | "verticalType" | "verticalAreaType" | "verticalTypeOnPath") {
            let mut marks = std::mem::take(&mut self.port_marks);
            v.extend(self.with_tool_cx(view, |_, cx| vectorcraft_tools::text::thread_ports(&mut marks, cx)));
            self.port_marks = marks;
        }
        if let Some(g) = self.ruler_guide.take() {
            v.extend(self.with_tool_cx(view, |_, cx| g.overlays(cx)));
            self.ruler_guide = Some(g);
        }
        if let Some(d) = &self.ruler_origin {
            v.extend(d.overlays());
        }
        v.splice(0..0, self.grid_overlays(view));
        // Global Edit: the objects edited with the selected one are highlighted; before it starts,
        // with the Selection tool, the objects it would take (none with Highlight Similar Objects off).
        let ge_on = self.active().is_some_and(|d| d.global_edit.is_some());
        // One overlay per layer color, sharing the kept outlines.
        if ge_on || self.tool.id() == "selection" {
            let shown = crate::cmd::globaledit::highlights(self);
            for (color, paths) in &shown.groups {
                v.push(Overlay::Outlines { paths: paths.clone(), color: *color, revision: shown.revision });
            }
        }
        if let Some((cmd, p)) = deferred_preview {
            v.extend(self.deferred_preview_overlays_from_command(&cmd, &p));
        }
        v
    }

    /// The pointer the active tool shows at `p`. With Cmd held, the pointer of the selection tool a
    /// press would borrow ([`Self::lend_selection_tool`]).
    pub fn cursor(&mut self, p: Point, mods: Mods, view: ViewInfo) -> Cursor {
        self.tell_tool_history_moved();
        if self.borrowed_handle_hover.is_some_and(|hover| {
            hover.key != self.hover_key(&mods) || hover.pointer != p || hover.view != view || hover.widget != self.prefs.perspective_widget
        }) {
            self.borrowed_handle_hover = None;
        }
        self.note_cmd_held(&mods);
        // While an edit is computed, a Cmd press is held for the active tool, which shows it is busy.
        // Cmd pressed once a drag is under way lends nothing, so the tool keeps its pointer.
        let lends = mods.cmd && self.lender.is_none() && !self.tool_editing() && !self.pointer_held;
        let lent = if lends { self.lent_tool_at(p, &mods, view) } else { None };
        let key = self.hover_key(&mods);
        self.hover_lent = lends.then_some((key, lent));
        match lent {
            Some(id) => {
                let mut lent = self.make_tool(id);
                lent.set_option("lentByCmd", &Value::Bool(true));
                let own = std::mem::replace(&mut self.tool, lent);
                let c = self.with_tool_cx(view, |t, cx| t.cursor(cx, p, Mods { cmd: false, ..mods }));
                self.tool = own;
                c
            }
            None => self.with_tool_cx(view, |t, cx| t.cursor(cx, p, mods)),
        }
    }

    /// The object a click of the active tool at `p` with `mods` would act on
    /// ([`vectorcraft_tools::Tool::hover_object`]), which the canvas outlines. None while Cmd lends
    /// a selection tool to the press ([`Self::lent_tool_at`]).
    pub fn hover_object(&mut self, p: Point, mods: Mods, view: ViewInfo) -> Option<vectorcraft_tools::HoverTarget> {
        if mods.cmd && self.lender.is_none() && !self.tool_editing() && self.lent_tool_at(p, &mods, view).is_some() {
            return None;
        }
        self.with_tool_cx(view, |t, cx| t.hover_object(cx, p, mods))
    }

    /// The topmost editable object of the active document under `p` with `options`, kept with the
    /// hit of the Selection tool's hover at the same point ([`vectorcraft_tools::select::selection_hit`]).
    /// `smart_guides`: Smart Guides are on, so with the Selection tool the tool's hover may look inside
    /// unfilled closed paths next.
    pub fn selection_hit(&self, p: Point, options: vectorcraft_doc::hit::HitOptions, smart_guides: bool) -> Option<vectorcraft_doc::hit::Hit> {
        let st = self.active()?;
        let note_interiors = smart_guides && self.tool_id() == "selection";
        vectorcraft_tools::select::selection_hit(Some(&self.preview_memo), &st.doc, (st.uid, st.revision), p, options, note_interiors).0
    }

    /// How many times [`Self::selection_hit`] and the Selection tool's hover hit-tested a document
    /// ([`vectorcraft_tools::select::PreviewMemo::hit_tests`]).
    pub fn selection_hit_tests(&self) -> u64 {
        self.preview_memo.hit_tests()
    }

    pub fn tool_options(&self) -> Value {
        self.tool_options_of(self.tool.id())
    }

    /// The active tool's mesh point selection, when any points are picked.
    pub fn tool_mesh_points(&self) -> Option<&vectorcraft_tools::meshedit::MeshPointSelection> {
        self.tool.mesh_point_selection().filter(|points| !points.is_empty())
    }

    pub(crate) fn tool_held_mesh_points(&self) -> Option<&vectorcraft_tools::meshedit::MeshPointSelection> {
        self.tool.held_mesh_points().filter(|points| !points.is_empty())
    }

    /// Unpick every mesh point the active tool and the one lending it hold, for a command that
    /// selects objects whole. Preserve the picks when the selection command itself is previewed.
    pub(crate) fn unpick_mesh_points(&mut self) {
        if self.previewing {
            let picks = [Some(&self.tool), self.lender.as_ref()].map(|tool| {
                let picks = tool?.held_mesh_points()?;
                Some((picks.clone(), MeshPointSelection::default()))
            });
            if let Some(st) = self.active_mut()
                && let Some(it) = &mut st.interaction
            {
                for (saved, picks) in it.mesh_picks_before_drop.iter_mut().zip(&picks) {
                    if let Some((picks, cleared)) = picks {
                        if let Some(saved) = saved {
                            saved.cleared = Some(cleared.clone());
                        } else if !picks.is_empty() {
                            *saved = Some(MeshPickSnapshot { doc: st.doc.clone(), picks: picks.clone(), cleared: Some(cleared.clone()) });
                        }
                    }
                }
            }
            for (tool, picks) in std::iter::once(&mut self.tool).chain(self.lender.as_mut()).zip(picks) {
                if let Some((_, cleared)) = picks {
                    tool.keep_mesh_points(cleared);
                }
            }
        } else {
            if let Some(it) = self.active_mut().and_then(|st| st.interaction.as_mut()) {
                it.mesh_picks_before_drop = [None, None];
            }
            let uid = self.active().map(|st| st.uid);
            if let Some(held) = self.held_interaction.as_mut().filter(|held| Some(held.uid) == uid) {
                held.interaction.mesh_picks_before_drop = [None, None];
            }
            for tool in std::iter::once(&mut self.tool).chain(self.lender.as_mut()) {
                tool.keep_mesh_points(Default::default());
            }
        }
    }

    /// Set option `key` of the active tool to `v`, without the checks of [`Self::set_tool_option_cmd`]. Crop Image's
    /// `rect` belongs to the image selected now, or with none selected to the first one selected after it.
    pub fn set_tool_option(&mut self, key: &str, v: &Value) {
        // The active tool's edit being computed is applied with the options it was started with. A
        // failure to apply it was the edit's own, and the option is set all the same.
        let _ = self.finish_tool_edit_later();
        if key == "queue" && self.tool.id() == "place" {
            self.note_place_queue_roots();
        }
        let before_press = self.options_before_press_set();
        let sets_pressed = self.press_taken_by(self.tool.id());
        let drawing = self.active.and_then(|i| self.docs.get(i)).map(|st| (&*st.doc, &st.selection));
        self.tool.set_option_on(key, v, drawing);
        if key == "rect"
            && let Some(image) = self.crop_image_key(self.tool.id())
        {
            self.tool.set_option(vectorcraft_tools::cropimage::RECT_IMAGE, &image);
        }
        self.note_stop_pick(key, self.tool.id() == "eyedropper");
        if key == "freeformPoint" && self.tool.id() == "eyedropper" {
            self.note_freeform_point_pick(v);
        }
        self.tool_set_since_reset = true;
        self.keep_tool_settings();
        self.keep_press_set(before_press, |k| sets_pressed && k == key, sets_pressed);
    }

    /// Keep the automation roots in force now as those the place cursor's queue, being loaded,
    /// is placed under ([`Session::place_queue_roots`]).
    fn note_place_queue_roots(&mut self) {
        self.place_queue_roots = crate::file_access::current();
        self.place_queue_loads = self.place_queue_loads.wrapping_add(1);
    }

    /// How many times the place cursor has been loaded (`file.place.queue`, or a `queue` set on
    /// the Place tool): a frontend that keeps its own state about the loaded cursor compares it to
    /// tell a newer load.
    pub fn place_queue_loads(&self) -> u64 {
        self.place_queue_loads
    }

    /// The automation roots the place cursor's files are placed under: those in force when it
    /// was loaded. A frontend that places them itself ([`UiRequest::Place`]) reads them within
    /// these roots ([`crate::file_access::confine`]).
    pub fn place_queue_roots(&self) -> Option<std::sync::Arc<crate::file_access::AutomationRoots>> {
        self.place_queue_roots.clone()
    }

    /// The options of tool `id`: the active tool's, or those it would have if chosen now.
    pub fn tool_options_of(&self, id: &str) -> Value {
        let mut options = if id == self.tool.id() {
            self.tool.options()
        } else if let Some(lender) = self.lender.as_deref().filter(|l| l.id() == id) {
            // The tool that lent a selection tool for a Cmd-drag holds its options while it waits.
            lender.options()
        } else {
            self.make_tool(id).options()
        };
        if id == "dimension" && self.prefs.dimension_options_per_document {
            options["style"] = self.effective_dimension_style();
        }
        self.show_selected_crop_box(id, &mut options);
        options
    }

    /// The selected image, as [`vectorcraft_tools::cropimage::RECT_IMAGE`] names it, when tool `id` is Crop Image.
    fn crop_image_key(&self, id: &str) -> Option<Value> {
        use vectorcraft_tools::cropimage as crop;
        let st = self.active().filter(|_| id == crop::ID)?;
        let (image, _) = crop::selected_image(&st.doc, &st.selection)?;
        Some(crop::image_key(st.uid, image))
    }

    /// A crop box set while no image was selected becomes that of the first image selected after it.
    pub(crate) fn keep_crop_box_for_selected(&mut self) {
        use vectorcraft_tools::cropimage as crop;
        if self.previewing || self.tool.id() != crop::ID {
            return;
        }
        let options = self.tool.options();
        if options.get("rect").is_some()
            && options.get(crop::RECT_IMAGE).is_none()
            && let Some(image) = self.crop_image_key(crop::ID)
        {
            self.tool.set_option(crop::RECT_IMAGE, &image);
        }
    }

    /// Leaves out of Crop Image's reported `options` the box of an image that is not the selected one, and the name of
    /// the box's image.
    fn show_selected_crop_box(&self, id: &str, options: &mut Value) {
        let Some(options) = options.as_object_mut().filter(|_| id == vectorcraft_tools::cropimage::ID) else { return };
        let image = options.remove(vectorcraft_tools::cropimage::RECT_IMAGE);
        if image.is_some() && image != self.crop_image_key(id) {
            options.remove("rect");
        }
    }

    /// Set options of tool `id` (default: the active tool). Another tool's persistent options are
    /// stored for when it is chosen, and the active tool takes those it shares with it (the
    /// Liquify tools' Global Brush Dimensions, the Smooth tool's Fidelity for Pencil, Paintbrush
    /// and Blob Brush Alt smoothing). Returns the tool's options.
    pub fn set_tool_options(&mut self, id: Option<&str>, values: &Map<String, Value>) -> Value {
        if values.contains_key("queue") && id.unwrap_or(self.tool.id()) == "place" {
            self.note_place_queue_roots();
        }
        // A crop box is set for the image selected now.
        let crop_box = values.contains_key("rect").then(|| self.crop_image_key(id.unwrap_or(self.tool.id()))).flatten().map(|image| {
            let mut values = values.clone();
            values.insert(vectorcraft_tools::cropimage::RECT_IMAGE.into(), image);
            values
        });
        let values = crop_box.as_ref().unwrap_or(values);
        let active = id.is_none_or(|id| id == self.tool.id());
        let before_press = self.options_before_press_set();
        let sets_pressed = self.press_taken_by(id.unwrap_or(self.tool.id()));
        // The tool that lent a selection tool for a Cmd-drag is the tool chosen, and active again
        // when the drag ends.
        let lender = id.is_some_and(|id| self.lender.as_deref().is_some_and(|l| l.id() == id));
        self.tool_set_since_reset |= active || lender;
        // The Place queue and a parametric shape's kind are set first: setting the queue starts
        // again at its first file, and a `current` given with it is an index into it; setting the
        // kind puts the shape's other numbers back to that kind's, and those given with it are its.
        let first = |k: &str| k == "queue" || k == "kind";
        let ordered = || values.iter().filter(|(k, _)| first(k)).chain(values.iter().filter(|(k, _)| !first(k)));
        let drawing = self.active.and_then(|i| self.docs.get(i)).map(|st| (&*st.doc, &st.selection));
        let set_options = |tool: &mut dyn Tool, use_document: bool| {
            for (k, v) in ordered() {
                tool.set_option_on(k, v, drawing.filter(|_| use_document));
            }
        };
        let preserve_dimension_measurement = self.prefs.dimension_options_per_document && self.active().is_some();
        let mut other = (!active).then(|| self.make_tool(id.unwrap_or_default()));
        let t = other.as_deref_mut().unwrap_or(self.tool.as_mut());
        set_options(t, active);
        Self::store_tool_settings(&mut self.prefs, t, preserve_dimension_measurement);
        let mut out = t.options();
        if let Some(other) = other {
            let lender_dimension_style = (self.prefs.dimension_options_per_document
                && self.lender.as_ref().is_some_and(|lender| lender.id() == "dimension"))
            .then(|| self.effective_dimension_style());
            // The tool that lent a selection tool for a Cmd-drag is kept aside, not made again when
            // it is back: when it is the tool set, it takes the writes too (the Rounded Rectangle's
            // radius stays the Corner Radius preference it just set) and what it shares, like the
            // active tool.
            if let Some(lender) = self.lender.as_deref_mut() {
                if lender.id() == other.id() {
                    set_options(lender, true);
                }
                Self::restore_tool_settings(&self.prefs, lender);
                if let Some(style) = lender_dimension_style {
                    lender.set_option("style", &style);
                }
                if lender.id() == other.id() {
                    out = lender.options();
                }
            }
            // Only the stores it shares with the tool set: the active tool's own options stay as they
            // are, also in the middle of a drag that Escape can cancel.
            let set = other.id();
            Self::restore_stores(&self.prefs, self.tool.as_mut(), |store| settings::stores(set).any(|(s, _)| s == store));
        }
        // Another tool's set also names the keys of the stores it shares with the pressed tool.
        let shared: Vec<&str> = match (self.pressed_tool().map(|t| t.id()), id) {
            (Some(pressed), Some(set)) if pressed != set => settings::stores(pressed)
                .filter(|(store, _)| settings::stores(set).any(|(s, _)| s == *store))
                .flat_map(|(_, keys)| keys.iter().copied())
                .collect(),
            _ => Vec::new(),
        };
        self.keep_press_set(before_press, |k| values.contains_key(k) && (sets_pressed || shared.contains(&k)), sets_pressed);
        // The Eyedropper waiting for a Cmd-drag it lent a selection tool to is armed as the active one.
        if active || lender {
            let eyedropper = id.unwrap_or(self.tool.id()) == "eyedropper";
            if values.contains_key("stop") {
                self.note_stop_pick("stop", eyedropper);
            }
            if eyedropper && let Some(v) = values.get("freeformPoint") {
                self.note_freeform_point_pick(v);
            }
        }
        if preserve_dimension_measurement && id.unwrap_or(self.tool.id()) == "dimension" {
            self.refresh_dimension_style();
            return self.tool_options_of("dimension");
        }
        self.show_selected_crop_box(id.unwrap_or(self.tool.id()), &mut out);
        out
    }

    /// After option `key` of the active tool, or of the tool waiting for a Cmd-drag it lent, is set
    /// (`eyedropper`: that tool is the Eyedropper): an Eyedropper armed to sample into a stop of the
    /// gradient a tool paints with (`stop`) keeps whose gradient that is ([`Session::stop_pick`]).
    fn note_stop_pick(&mut self, key: &str, eyedropper: bool) {
        if key == "stop" && eyedropper {
            let selected = self.selected_stop().is_some();
            self.stop_pick = self.gradient_stop.map(|(_, owner)| owner).filter(|owner| selected && owner.painter().is_some());
        }
    }

    /// The stop the Gradient tool marks and acts on, and an armed Eyedropper pick samples into
    /// ([`ToolContext::gradient_stop`]): the one shown as selected ([`Session::shown_stop`]), and
    /// for a pick armed for a stop of the gradient a tool paints with ([`Session::stop_pick`]) only
    /// a stop still selected on that gradient while the active proxy still shows that gradient.
    fn pick_stop(&self) -> (Option<usize>, bool) {
        let armed = self.stop_pick.filter(|owner| self.tool.returns_to().is_some_and(|id| owner.painter() == Some(id)));
        match armed {
            Some(owner) => {
                (self.shown_stop().filter(|_| self.gradient_stop.is_some_and(|(_, o)| o == owner) && self.gradient_owner() == owner), true)
            }
            None => (self.shown_stop(), false),
        }
    }

    fn note_freeform_point_pick(&mut self, option: &Value) {
        self.freeform_point_pick = None;
        if option.is_string()
            && let Some(doc) = self.active()
            && let Some(index) = self.selected_freeform_point()
            && self.proxy_freeform(!self.fill_active).is_some_and(|(f, _)| index < f.points.len())
        {
            self.freeform_point_pick = Some(FreeformPointPick { document: picked_document(doc), index });
        }
    }

    /// An index can outlive its point after a deletion or another paint is applied.
    fn pick_freeform_point(&self) -> Option<usize> {
        let pick = self.freeform_point_pick.as_ref()?;
        let doc = self.active()?;
        self.selected_freeform_point().filter(|&index| index == pick.index && pick.document == picked_document(doc))
    }

    /// The tool that took the press under way: the active tool, or the tool that lent a selection
    /// tool for it (a Cmd-drag), which the dropped press gives its options back to.
    fn pressed_tool(&self) -> Option<&dyn Tool> {
        let (pressed, _) = self.press_options.as_ref()?;
        std::iter::once(&self.tool).chain(self.lender.as_ref()).map(|t| t.as_ref()).find(|t| t.id() == pressed)
    }

    /// Tool `id` took the press under way ([`Self::pressed_tool`]).
    pub(crate) fn press_taken_by(&self, id: &str) -> bool {
        self.pressed_tool().is_some_and(|t| t.id() == id)
    }

    /// The persistent options of the tool that took the press under way ([`Self::pressed_tool`])
    /// before an option is set: a dropped press puts back the options it began with, except those
    /// the set changes ([`Self::keep_press_set`]).
    fn options_before_press_set(&self) -> Option<Map<String, Value>> {
        self.pressed_tool().map(Self::persistent_options)
    }

    /// After an option is set during a held press, the press's saved options take the options of
    /// the tool that took the press that the set changed from `before` or named (`named`), so a
    /// dropped press keeps them. `stored`: the set stored that tool's options, the press's changes
    /// included, so a dropped press stores the options it puts back.
    fn keep_press_set(&mut self, before: Option<Map<String, Value>>, named: impl Fn(&str) -> bool, stored: bool) {
        let Some(before) = before else { return };
        let Some(now) = self.pressed_tool().map(Self::persistent_options) else { return };
        self.press_options_stored |= stored;
        if let Some((_, saved)) = self.press_options.as_mut() {
            for (k, v) in now {
                if before.get(&k) != Some(&v) || named(&k) {
                    saved.insert(k, v);
                }
            }
        }
    }

    /// `tool.setOption {tool?, key?, value?, values?}` (a command of the desktop app and of the
    /// headless host): set one option (`key`, `value`) or several (`values`) of `tool` (default:
    /// the tool active when the call arrives, named before the edit in progress is finished) → its
    /// options. With no option given, the options are read and nothing is set. Parameters that are
    /// not an object are an error; none (null) read the options. Every option given is checked
    /// first ([`vectorcraft_tools::Tool::check_option`]): an unknown option, a value of the wrong
    /// type or a number out of range is an error that sets none of them.
    /// A Dimension `style` that omits all three measurement fields (`units`, `precision`, and
    /// `scale`) keeps the measurements in use.
    /// A style with any of those fields uses defaults for the fields left out.
    pub fn set_tool_option_cmd(&mut self, p: &Value) -> std::result::Result<Value, String> {
        use vectorcraft_doc::dimension::{DimensionMeasurement, DimensionOptions};

        const MEASUREMENT_KEYS: [&str; 3] = ["units", "precision", "scale"];
        let (tool, mut values) = vectorcraft_tools::option_check::set_option_params(p)?;
        if let Some(t) = tool
            && vectorcraft_tools::tool_info(t).is_none()
        {
            return Err(format!("unknown tool `{t}`"));
        }
        // The tool is named before the edit in progress is finished: finishing it can make a held
        // Cmd press, which lends a selection tool and makes that the active tool.
        let id = tool.unwrap_or(self.tool.id());
        let active = id == self.tool.id();
        if values.is_empty() {
            return Ok(self.tool_options_of(id));
        }
        let mut appearance_only = false;
        if id == "dimension"
            && let Some(style) = values.get_mut("style").and_then(Value::as_object_mut)
            && MEASUREMENT_KEYS.iter().all(|key| !style.contains_key(*key))
        {
            appearance_only = true;
            let effective = self.effective_dimension_style();
            for key in MEASUREMENT_KEYS {
                style.insert(key.into(), effective[key].clone());
            }
        }
        // Every value is checked before any is set, so an invalid one changes nothing.
        vectorcraft_tools::builder::check_builder_options(id, &values)?;
        if id == vectorcraft_tools::circle::ID {
            vectorcraft_tools::circle::check_options(&values)?;
        }
        vectorcraft_tools::symbolism::check_options(id, &values)?;
        if id == vectorcraft_tools::cropimage::ID {
            use vectorcraft_tools::cropimage as crop;
            // The most the selected image can be cropped to, when one is selected.
            let max = self.doc().ok().and_then(|st| {
                let (id, _) = crop::selected_image(&st.doc, &st.selection)?;
                match &st.doc.node(id)?.kind {
                    vectorcraft_doc::NodeKind::Image(im) => Some(crop::image_ppi(im).1),
                    _ => None,
                }
            });
            crop::check_options(&values, max)?;
        }
        // The Place queue is read later, by a click outside any automation scope: its files must
        // be readable now, under the roots of whoever sets it.
        if let Some(entries) = values.get("queue").and_then(|q| q.get("entries")).and_then(Value::as_array) {
            for path in entries.iter().filter_map(|e| e.pointer("/params/path").and_then(Value::as_str)) {
                crate::file_access::check_read(path)?;
            }
        }
        if id == "dimension" {
            if let Some(style) = values.get("style") {
                DimensionOptions::from_params(style.clone())?;
            }
            if let Some(mode) = values.get("mode")
                && !mode.as_str().is_some_and(|m| ["linear", "angular", "radial", "radius", "diameter"].contains(&m))
            {
                return Err("Unknown dimension mode".into());
            }
        }
        if active {
            vectorcraft_tools::option_check::check_values(self.tool.as_ref(), &values)?;
        } else {
            vectorcraft_tools::option_check::check_values(self.make_tool(id).as_ref(), &values)?;
        }
        // The active tool's merge being computed is applied with the options it was started with.
        if active {
            self.finish_tool_edit_later().map_err(|e| e.to_string())?;
        }
        if self.prefs.dimension_options_per_document
            && self.active().is_some()
            && id == "dimension"
            && let Some(style) = values.get("style")
        {
            let options = DimensionOptions::from_params(style.clone())?;
            let measurement = DimensionMeasurement::from_options(&options);
            let saved = self.prefs.tool_settings.get("dimension").and_then(|settings| settings.get("style"));
            // Match the document outside_interaction will edit for this command.
            let can_detach = !crate::cmd::typing_in_progress(self);
            let detaches_tool = self.tool.id() != vectorcraft_tools::quickpen::ID;
            let changed = self.active().is_some_and(|st| {
                let base = st.interaction.as_ref().filter(|it| can_detach && (it.dialog || (it.tool && detaches_tool))).map_or(&st.doc, |it| &it.doc);
                if appearance_only {
                    base.dimension_measurement.as_ref() != Some(&measurement)
                        && saved.is_some_and(|style| {
                            !serde_json::from_value::<DimensionOptions>(style.clone()).is_ok_and(|style| style.validate().is_ok())
                        })
                } else {
                    base.dimension_measurement.as_ref() != Some(&measurement)
                }
            });
            // An open tool gesture's cancel restores its snapshot, so the save stays out of it.
            if changed {
                self.outside_interaction("tool.setOption", p, |session| {
                    session.save_dimension_measurement(&options)?;
                    Ok(Value::Null)
                })
                .map_err(|e| e.to_string())?;
            }
            if appearance_only
                && let Some(saved) = self.prefs.tool_settings.get_mut("dimension").and_then(|settings| settings.get_mut("style"))
                && let Some(saved) = saved.as_object_mut()
            {
                // Clear measurement fields that cannot be read or fail validation so the new style can load.
                saved.retain(|key, value| {
                    !MEASUREMENT_KEYS.contains(&key.as_str())
                        || serde_json::from_value::<DimensionOptions>(serde_json::json!({(key): value})).is_ok_and(|style| style.validate().is_ok())
                });
            }
        }
        let result = self.set_tool_options(Some(id), &values);
        if id == "dimension" && self.prefs.dimension_options_per_document {
            self.refresh_dimension_style();
            return Ok(self.tool_options_of("dimension"));
        }
        Ok(result)
    }

    /// Let the active tool finish work a command from outside it ended ([`vectorcraft_tools::Tool::after_command`]):
    /// the Type tool and the Eyedropper clear a character range whose text is no longer selected,
    /// the Selection tool and the Type tools drop text loaded from the port of type that is gone,
    /// the Curvature Circle tool lets the pointer reach its circles after Deselect or a selection change, and
    /// Direct Selection lets go of the points it picked, pressed or drags on a blend's spine whose points got other
    /// numbers.
    /// After `edit.undo` or `edit.redo` (`cmd`), the tool is told first, so the Type tool puts the
    /// caret where the step changed the text.
    pub(crate) fn after_command(&mut self, cmd: Option<&str>) {
        if cmd == Some("select.none") {
            self.notify_deselection();
        }
        self.keep_crop_box_for_selected();
        // A panel field's tentative text stays out of the Type tool's undo tracking while the selection stays the same.
        if self.field_preview_open() && self.active().is_some_and(|st| st.interaction.as_ref().is_some_and(|it| *it.selection == st.selection)) {
            return;
        }
        // A preview can still be canceled: these tools hear of it when it commits.
        let after_commit = self.tool_hears_commits();
        if self.in_tool_actions
            || (after_commit && (self.previewing || self.in_interaction()))
            || !(after_commit || self.tool.wants_text() || self.tool.id() == "eyedropper")
        {
            return;
        }
        if let Some(cmd @ ("edit.undo" | "edit.redo")) = cmd {
            self.notify_text_tool(cmd);
        }
        let acts = self.with_tool_cx(self.last_view, |t, cx| t.after_command(cx));
        let cancel = acts.iter().any(|a| matches!(a, Action::Cancel));
        // The command itself succeeded: a failure here only leaves the edit as it was.
        if let Err(e) = self.apply_actions(acts) {
            log::warn!("ending the text edit: {e}");
        }
        // A canceled drag restores the freeform point selection saved at its press, adjusted for
        // any outside edit; the drag's own gesture is gone, so its release will not restore it.
        if cancel && let Some(point) = self.press_point.take() {
            self.freeform_point = point;
        }
    }

    /// Reports whether the tool hears preview commits, counting loaded text only outside a command batch.
    pub(crate) fn tool_hears_commits(&self) -> bool {
        self.tool.id() == vectorcraft_tools::curvature_circle::ID
            || self.tool.holds_numbered_points()
            || (self.depth == 0 && self.tool.holds_loaded_text())
    }

    /// Let the Curvature Circle tool reach the circles it drew after Deselect.
    pub(crate) fn notify_deselection(&mut self) {
        if self.previewing || self.in_interaction() {
            return;
        }
        let circle = self.tool.id() == vectorcraft_tools::curvature_circle::ID;
        let lending = self.lender.as_ref().is_some_and(|tool| tool.id() == vectorcraft_tools::curvature_circle::ID);
        if circle || lending {
            if self.in_tool_actions {
                self.pending_deselection = true;
            } else {
                self.with_tool_cx_for(self.last_view, lending, false, |t, cx| t.notify(cx, "select.none"));
            }
        }
    }

    /// End the Type tool's text editing before a command saves the art of an editing layer (pattern
    /// editing's Done, Stop Editing Opacity Mask): point type its click placed that is still empty is
    /// discarded first, so it is not saved into the pattern tile or the mask, also when the Eyedropper
    /// holds its edit (Undo with the Eyedropper can empty it). A selection tool that a
    /// Cmd press lent is given back first, so the Type tool behind it ends its edit too; a drag of the
    /// lent tool is kept as its own step, as its release would keep it.
    pub(crate) fn end_text_edit(&mut self) {
        if self.in_tool_actions {
            return;
        }
        if self.lender.is_some() {
            if let Err(e) = self.apply_actions(vec![Action::Commit]) {
                log::warn!("keeping the lent tool's drag before ending the text edit: {e}");
            }
            if let Err(e) = self.give_back_tool(self.last_view) {
                log::warn!("giving back the lent tool before ending the text edit: {e}");
            }
        }
        if !self.tool.wants_text() && !self.edits_empty_new_type() {
            return;
        }
        let acts = self.with_tool_cx(self.last_view, |t, cx| t.deactivate(cx));
        if let Err(e) = self.apply_actions(acts) {
            log::warn!("ending the text edit: {e}");
        }
    }

    /// Tell the active tool that `edit.undo` or `edit.redo` ran, on its own or as a step of
    /// `command.batch`, so the Type tool puts the caret where the step changed the text; or that a
    /// `command.batch` began, ended or was rolled back (`batch.begin`, `batch.end`,
    /// `batch.rollBack`), so the Type tool puts back what its steps changed when it fails. A Type tool
    /// hears of batches with no type being edited too: a step can end the edit.
    pub(crate) fn notify_text_tool(&mut self, what: &str) {
        let batch = what.starts_with("batch.") && holds_text_selection(self.tool.id());
        if self.in_tool_actions || !(batch || self.tool.wants_text() || self.tool.id() == "eyedropper") {
            return;
        }
        self.with_tool_cx(self.last_view, |t, cx| t.notify(cx, what));
    }

    /// Apply tool actions. Errors from previews are reported but keep the interaction alive.
    /// Headless sessions deliver plug-in events after the outer actions finish.
    pub fn apply_actions(&mut self, acts: Vec<Action>) -> Result<Vec<UiRequest>> {
        // The tool acts on its own interaction, which a command from outside it may have set aside.
        if !acts.is_empty() {
            self.put_back_interaction();
        }
        let outer = std::mem::replace(&mut self.in_tool_actions, true);
        let outer_painter = self.back_to_painter;
        // The Eyedropper's sample into a stop of the gradient of a tool that paints with the chosen
        // colors (the Live Paint Bucket, the Shape Builder), which switches back to that tool.
        if self.tool.id() == "eyedropper" {
            let back = acts.iter().find_map(|a| match a {
                Action::SwitchTool(t) => crate::cmd::painting_tool_of(t, false).or_else(|| crate::cmd::painting_tool_of(t, true)),
                _ => None,
            });
            self.back_to_painter = self.back_to_painter.or(back);
        }
        // A preview that settling applied (typing kept as its own step before a drag begins) shows
        // its warning in the status bar, as the tool's own commit shows its preview's.
        let r = if !outer && self.depth == 0 {
            let (r, settled) = self.collect_settled_warnings(|s| s.apply_tool_actions(acts));
            r.map(|ui| with_status(ui, settled))
        } else {
            self.apply_tool_actions(acts)
        };
        self.in_tool_actions = outer;
        self.back_to_painter = outer_painter;
        if !outer && std::mem::take(&mut self.pending_deselection) {
            self.notify_deselection();
        }
        if !outer && self.depth == 0 {
            self.trim_histories();
            self.plugin_events_after_command();
        }
        r
    }

    /// [`Self::run_tool_actions`], holding the previews while [`Self::pointer_samples`] runs. Actions
    /// that these actions lead to run with nothing held.
    fn apply_tool_actions(&mut self, acts: Vec<Action>) -> Result<Vec<UiRequest>> {
        let holds = std::mem::take(&mut self.holds_previews);
        let r = self.run_tool_actions(acts, holds);
        self.holds_previews = holds;
        r
    }

    /// Whether the open interaction is a panel field's preview ([`crate::Interaction::field_preview`]) that no tool
    /// drag joined.
    pub(crate) fn field_preview_open(&self) -> bool {
        self.active().and_then(|st| st.interaction.as_ref()).is_some_and(|it| it.dialog && it.field_preview && !it.tool && !it.tool_joined)
    }

    /// A direct tool edit can arrive without a press or an `Action::Begin`.
    /// Cancel any dialog preview still open so the edit gets its own step.
    fn leave_dialog_preview_for_direct_edit(&mut self, cmd: &str) -> Result<()> {
        if !self.previewing && !cmd.starts_with("select.") && self.active().and_then(|st| st.interaction.as_ref()).is_some_and(|it| it.dialog_preview)
        {
            self.cancel_dialog_preview_for_tool()?;
        }
        Ok(())
    }

    /// Whether the interaction open now is not the one the tool's gesture began or joined: a command
    /// ended that one (it renumbered the points being dragged, say), and a panel or a dialog has opened
    /// another since.
    fn tool_drag_ended(&self) -> bool {
        self.tool_drag.zip(self.open_interaction()).is_some_and(|(drag, open)| drag != open)
    }

    /// End the drag that joined the open interaction, which a caller began, and leave that interaction and its
    /// preview as they are. The rest of the gesture does nothing ([`Self::skips_for_ended_drag`]).
    pub(crate) fn leave_joined_interaction(&mut self) {
        self.ended_gesture = true;
        if let Some(it) = self.active_mut().and_then(|st| st.interaction.as_mut()) {
            it.tool_joined = false;
        }
    }

    /// Forget that the gesture's drag has ended, when the next press begins or the release has been handled. A
    /// drag that left the interaction it joined is no longer in it.
    fn forget_ended_gesture(&mut self) {
        if std::mem::take(&mut self.ended_gesture) {
            self.tool_drag = None;
        }
    }

    /// Note the document the press just taken by the tool found, when the press names points or segments by
    /// number and its drag has not begun ([`vectorcraft_tools::Tool::pressed_art`]). The release forgets it.
    fn note_pressed_art(&mut self, kind: PointerKind) {
        match kind {
            PointerKind::Down if !self.tool.pressed_art().is_empty() => self.pressed_art_in = self.press_documents(),
            PointerKind::Down | PointerKind::Up => self.pressed_art_in = None,
            _ => {}
        }
    }

    /// The documents a press made now would find ([`PressDocuments`]).
    fn press_documents(&self) -> Option<PressDocuments> {
        self.active().map(|st| PressDocuments {
            interaction: st.interaction.as_ref().map(|it| it.id),
            shown: st.doc.clone(),
            base: st.interaction.as_ref().map_or(&st.doc, |it| &it.doc).clone(),
        })
    }

    /// Before the tool moves or releases a press whose drag has not begun, drop the press if an edit from outside
    /// the tool gave the points or segments it names by number other numbers since the press.
    fn drop_renumbered_press(&mut self, kind: PointerKind, view: ViewInfo) {
        if !matches!(kind, PointerKind::Drag | PointerKind::Up) {
            return;
        }
        let Some(pressed) = &self.pressed_art_in else { return };
        let Some(now) = self.press_documents() else { return };
        if std::sync::Arc::ptr_eq(&pressed.shown, &now.shown) && std::sync::Arc::ptr_eq(&pressed.base, &now.base) {
            return;
        }
        let art = self.tool.pressed_art();
        if art.is_empty() {
            self.pressed_art_in = None;
        } else if art.into_iter().any(|id| pressed.renumbered(id, &now)) {
            self.pressed_art_in = None;
            // The press began no interaction, so there is nothing to cancel.
            self.with_tool_cx(view, |t, cx| t.drop_press(cx));
        } else {
            self.pressed_art_in = Some(now);
        }
    }

    /// Whether a command ended the interaction of the drag of the press under way, and none is open
    /// now: the rest of the drag has nothing to preview in.
    fn press_drag_ended(&self) -> bool {
        self.press_drag.is_some() && self.tool_drag.is_some() && self.open_interaction().is_none()
    }

    /// The [`crate::Interaction::id`] of the open interaction, also while a command from outside it runs.
    fn open_interaction(&self) -> Option<u64> {
        self.shown_or_held_interaction().map(|it| it.id)
    }

    /// The open interaction, also while a command from outside it runs.
    fn shown_or_held_interaction(&self) -> Option<&crate::Interaction> {
        let shown = self.active().and_then(|st| st.interaction.as_ref());
        shown.or(self.held_interaction.as_ref().map(|held| &held.interaction))
    }

    /// The [`crate::Interaction::id`] of the interaction the tool began in the press under way and
    /// has not closed. One open since before the press is not the press's to end, and typing, which
    /// the press's release does not end, is no drag.
    fn open_press_drag(&self) -> Option<u64> {
        let press = self.press_drag?;
        let drag = self.shown_or_held_interaction().filter(|it| it.tool && it.label != "Typing")?.id;
        (self.tool_drag == Some(drag) && press.before != Some(drag)).then_some(drag)
    }

    /// Follow the press under way before the tool gets `ev`. A press or a double-click while the
    /// drag of the press before it is open cuts that drag off: its release never came.
    fn note_press_drag(&mut self, ev: &PointerEvent) {
        let (cut_off, before) = (self.open_press_drag(), self.open_interaction());
        match (ev.kind, &mut self.press_drag) {
            (PointerKind::Down, press) if cut_off.is_none() => *press = Some(PressDrag { before, cut_off, last: *ev }),
            (PointerKind::Down | PointerKind::DoubleClick | PointerKind::TripleClick, Some(press)) => press.cut_off = cut_off,
            (PointerKind::Drag, Some(press)) => press.last = *ev,
            _ => {}
        }
    }

    /// Whether the Corner Tool is active with its option Use Last Corner Radius on.
    pub fn corner_tool_uses_last_radius(&self) -> bool {
        use vectorcraft_tools::addons::corner_tool::{ID, USE_LAST_RADIUS};
        self.tool.id() == ID && self.tool.options()[USE_LAST_RADIUS] == true
    }

    /// Before the press or double-click `ev`, give the tool the release that never came of the drag
    /// it has open, when it is a selection tool, which then takes `ev` on the moved art, or when it
    /// does not see `ev` because Cmd lends another tool for it. The Corner Tool gets it too with
    /// its option Use Last Corner Radius on, so that `ev` cuts with the radius that drag left. Any
    /// other tool takes `ev` with its drag open.
    fn end_lost_drag(&mut self, ev: &PointerEvent, view: ViewInfo) -> Result<Vec<UiRequest>> {
        let presses = matches!(ev.kind, PointerKind::Down | PointerKind::DoubleClick | PointerKind::TripleClick);
        if !presses || self.open_press_drag().is_none() {
            return Ok(vec![]);
        }
        if self.corner_tool_uses_last_radius() || vectorcraft_tools::catalog::is_selection_tool(self.tool.id()) || self.press_lends_tool(ev, view) {
            return self.release_lost_press(view);
        }
        Ok(vec![])
    }

    /// Give the tool the release that never came of the drag it has open, where the pointer last was
    /// with the button held.
    pub(crate) fn release_lost_press(&mut self, view: ViewInfo) -> Result<Vec<UiRequest>> {
        let open = self.open_press_drag();
        let Some(press) = self.press_drag.as_mut().filter(|_| open.is_some()) else { return Ok(vec![]) };
        press.cut_off = open;
        let up = PointerEvent { kind: PointerKind::Up, ..press.last };
        self.pointer_event(&up, view, true)
    }

    /// The release of a press that cut off a drag ([`PressDrag::cut_off`]): a drag the tool left open
    /// is kept as an undo step, as its own release would have kept it. A tool still busy goes on
    /// with it (the Flare tool's next click places the rings).
    fn keep_cut_off_drag(&mut self) -> Result<Vec<UiRequest>> {
        let cut_off = self.press_drag.and_then(|press| press.cut_off);
        if cut_off.is_none() || cut_off != self.open_press_drag() || self.tool.busy() {
            return Ok(vec![]);
        }
        self.apply_actions(vec![Action::Commit])
    }

    /// Whether `a` is not applied, because the open interaction is not the tool's own: a preview, a
    /// commit or a cancel of a gesture whose interaction has ended ([`Self::tool_drag_ended`]), an
    /// action of a drag the same gesture then starts over, or a cancel of a gesture that began no
    /// interaction (a marquee). A preview is not applied either when the drag's interaction has ended
    /// and none is open ([`Self::press_drag_ended`]). A commit or a cancel also ends the gesture's drag.
    fn skips_for_ended_drag(&mut self, a: &mut Action) -> bool {
        let closes = matches!(a, Action::Commit | Action::CommitMeshClick { .. } | Action::Cancel);
        let ended = self.tool_drag_ended() || (self.ended_gesture && self.open_interaction().is_some());
        let skips = match a {
            Action::Begin(_) => self.ended_gesture && self.open_interaction().is_some(),
            Action::Preview(cmd, p) => ended || self.press_drag_ended() || !self.keep_tool_preview_targets(cmd, p),
            Action::Commit => ended,
            Action::CommitMeshClick { .. } => ended || self.tool_drag.is_none() || self.tool_drag != self.open_interaction(),
            Action::Cancel => ended || (self.tool_drag.is_none() && self.open_interaction().is_some() && !self.interaction_joined_by_tool()),
            _ => false,
        };
        if closes {
            self.ended_gesture |= self.tool_drag.is_some() && (self.pointer_held || self.ruler_guide.is_some());
            self.tool_drag = None;
            // The drag is over: the dabs of a Liquify stroke have no further use.
            self.liquify_stroke = None;
        }
        skips
    }

    /// Opens the interaction of the tool's gesture, or joins the open one, and keeps its id in
    /// [`Self::tool_drag`].
    fn begin_tool_drag(&mut self, label: &str) -> Result<()> {
        // Typing edits the text on show: a panel field's preview is kept first as its own undo step.
        if label == "Typing" && self.field_preview_open() {
            self.commit_interaction()?;
        }
        // A dialog's live preview on show is not joined.
        let over_dialog = self.tool_leaves_dialog_preview()?;
        // The snapshot of the interaction open before, which the tool's drag then joins.
        let open = self.active().and_then(|st| st.interaction.as_ref()).map(|it| std::sync::Arc::as_ptr(&it.doc));
        // Beginning settles typing in progress and opens a new interaction, even when the
        // typing left the document as it was.
        let settles_typing = label != "Typing" && crate::cmd::typing_in_progress(self);
        self.begin_interaction(label)?;
        self.preview_count += 1;
        self.tool_drag = self.open_interaction();
        self.ended_gesture = false;
        if let Some(it) = self.active_mut().and_then(|st| st.interaction.as_mut()) {
            it.tool_joined = true;
            it.over_dialog_preview |= over_dialog;
            if settles_typing || open != Some(std::sync::Arc::as_ptr(&it.doc)) {
                it.tool = true;
            }
        }
        Ok(())
    }

    /// Runs the tool's actions in order. With `holds`, a preview is kept in [`Self::sampled_preview`]
    /// in place of the one kept before it, and the kept preview is applied before any other action.
    /// The rest of a gesture whose interaction has ended does not act on an interaction opened since
    /// ([`Self::skips_for_ended_drag`]).
    fn run_tool_actions(&mut self, acts: Vec<Action>, holds: bool) -> Result<Vec<UiRequest>> {
        let mut ui = vec![];
        // A preview of these actions failed: the tool's later status messages, and the clearing of
        // one, describe a drawing that did not happen, so they are not applied.
        let mut failure = None;
        // The frame a `text.paste` of these actions pasted into, and the byte of its story where the
        // pasted text ends.
        let mut pasted = None;
        for a in acts {
            let mut a = a;
            if let Some((cmd, p)) = self.sampled_preview.take_if(|(held, _)| !matches!(&a, Action::Preview(cmd, _) if *cmd == *held))
                && let Err(error) = self.run_preview(&cmd, &p, &mut ui)
            {
                failure = Some(error);
            }
            if self.skips_for_ended_drag(&mut a) {
                continue;
            }
            match a {
                Action::Begin(label) => self.begin_tool_drag(&label)?,
                Action::Preview(cmd, p) => {
                    // Performance › Real-time Drawing and Editing (#394): off, remember the latest
                    // params and apply them once on Commit instead of every move. A ruler guide
                    // being dragged still shows: the guide is all there is to see (#4646). So does a
                    // symbol's 9-slice guide being dragged, and so does typing, which is no drag: the
                    // text edited changes with each character (#12824).
                    if !self.prefs.real_time_drawing
                        && !matches!(cmd.as_str(), "guide.add" | "guide.move" | "text.editRange")
                        && !nine_slice_guide_preview(&cmd, &p)
                    {
                        self.queue_tool_preview(cmd, p)?;
                        if !self.feeds_samples {
                            self.measure_queued_copy();
                        }
                        continue;
                    }
                    if holds {
                        self.sampled_preview = Some((cmd, p));
                        self.preview_count += 1;
                        continue;
                    }
                    // This preview replaces a held preview of the same command.
                    self.sampled_preview = None;
                    if let Err(error) = self.run_preview(&cmd, &p, &mut ui) {
                        failure = Some(error);
                    }
                }
                Action::Commit | Action::CommitMeshClick { .. } => {
                    let select = match a {
                        Action::CommitMeshClick { id, points } => Some((id, points)),
                        _ => None,
                    };
                    let mut drawn = None;
                    if let Some((cmd, p)) = self.interaction_preview_for_commit() {
                        match self.preview(&cmd, &p) {
                            Ok(v) => {
                                drawn = v.get("id").and_then(Value::as_u64).map(NodeId);
                                push_preview_warnings(&mut ui, &v);
                            }
                            Err(e) => {
                                log::warn!("preview {cmd}: {e}");
                                let off_area = e.to_string() == crate::interaction::OFF_DRAWING_AREA_ERR;
                                self.cancel_interaction()?;
                                self.tell_plugin_tool_refused(&cmd);
                                if off_area {
                                    return Err(e);
                                }
                                failure = Some(e);
                                continue;
                            }
                        }
                    }
                    self.commit_interaction()?;
                    if let Some((id, points)) = select
                        && self.with_tool_cx(self.last_view, |_, cx| (cx.editable_in_isolation())(id))
                    {
                        self.execute("select.set", &serde_json::json!({"ids": [id.0]}))?;
                        self.tool.keep_mesh_points(std::sync::Arc::new(points.into_iter().map(|i| (id, i)).collect()));
                        self.tool.set_mesh_points_join_selection(false);
                    }
                    if let Some(id) = drawn {
                        self.with_tool_cx(self.last_view, |t, cx| t.drew(cx, id));
                    }
                }
                Action::Cancel => self.cancel_interaction()?,
                // The place cursor's file, placed by the frontend that asked for it.
                Action::Exec(cmd, p) if cmd == "file.place" && self.place_cursor_requests => {
                    self.leave_dialog_preview_for_direct_edit(&cmd)?;
                    ui.push(UiRequest::Place(p));
                }
                // The place cursor's file, read within the roots of whoever loaded the cursor.
                Action::Exec(cmd, mut p) if cmd == "file.place" => {
                    self.leave_dialog_preview_for_direct_edit(&cmd)?;
                    crate::cmd::place::hpgl_cursor_click_at_full_size(&mut p);
                    if let Some(params) = p.as_object_mut() {
                        for key in [vectorcraft_tools::place::SOURCE_INDEX, vectorcraft_tools::place::CLICK, vectorcraft_tools::place::FORMAT] {
                            params.remove(key);
                        }
                    }
                    let roots = self.place_queue_roots.clone();
                    let result = crate::file_access::confine(roots.as_ref(), || self.execute(&cmd, &p))?;
                    ui.extend(warnings_of(&result));
                }
                // The typing the paste goes after was refused, so its range is not the document's.
                Action::Exec(cmd, _) if cmd == "text.paste" && failure.is_some() => break,
                Action::Exec(cmd, mut p) => {
                    self.leave_dialog_preview_for_direct_edit(&cmd)?;
                    // A click that draws (the Flare tool's, a shape the Shaper recognizes) leaves the
                    // selection as it was while Select Newly Drawn Objects is off.
                    if !self.prefs.select_newly_drawn_objects {
                        keep_selection_on_shape_draw(&cmd, &mut p);
                    }
                    // A command's warnings (Crop Image's when the image couldn't be decoded, those of a
                    // paste into type) go to the status bar too.
                    let place = if cmd == "text.paste" { crate::cmd::paste_place(self, &p) } else { None };
                    if cmd == "text.paste" {
                        self.with_tool_cx(self.last_view, |t, cx| t.notify(cx, "text.pasteStarts"));
                    }
                    let outer = self.set_drawn_by_hand(true);
                    let result = self.execute(&cmd, &p);
                    self.set_drawn_by_hand(outer);
                    let result = result?;
                    ui.extend(command_warnings_of(&result));
                    let caret = result["caret"].as_u64().and_then(|caret| usize::try_from(caret).ok());
                    pasted = place.zip(caret).map(|((id, before), caret)| (id, before + caret)).or(pasted);
                    if let Some(id) = result.get("id").and_then(Value::as_u64) {
                        self.with_tool_cx(self.last_view, |t, cx| t.drew(cx, NodeId(id)));
                    }
                }
                Action::Dialog(k, p) => ui.push(UiRequest::Dialog(k, p)),
                Action::Panel(panel) => ui.push(UiRequest::Panel(panel)),
                Action::SwitchTool(t) => ui.push(UiRequest::SwitchTool(t)),
                Action::Status(msg) if failure.is_none() => ui.push(UiRequest::Status(msg)),
                Action::Status(_) => {}
                Action::Reselect(before) => {
                    let st = self.doc()?;
                    let uid = st.uid;
                    let selection = before.into_selection(&st.doc);
                    self.restore_tool_selection(uid, selection)?;
                }
                Action::ClearStatus(msg) if failure.is_none() => ui.push(UiRequest::ClearStatus(msg)),
                Action::ClearStatus(_) => {}
                Action::Notify(what) => {
                    let view = self.last_view;
                    self.with_tool_cx(view, |t, cx| t.notify(cx, &what));
                    if what == "text.paste"
                        && let Some((id, end)) = pasted.take()
                    {
                        crate::cmd::follow_paste(self, id, end)?;
                        self.with_tool_cx(view, |t, cx| t.notify(cx, "text.pasteFollowed"));
                    }
                }
            }
        }
        if let Some(error) = failure {
            ui.push(UiRequest::Status(error.to_string()));
        }
        Ok(ui)
    }

    /// A later event can still name items captured before a layer was locked.
    fn keep_tool_preview_targets(&self, cmd: &str, p: &mut Value) -> bool {
        let Some(it) = self.shown_or_held_interaction() else { return true };
        if it.tool_targets_lost || (cmd == "object.setBounds" && it.selection.objects.is_empty()) {
            return false;
        }
        let Some(start) = &it.tool_start_doc else { return true };
        if cmd != "path.moveHandles" && !["ids", "items", "with", "meshPoints"].iter().any(|key| p.get(*key).is_some_and(Value::is_array)) {
            return true;
        }
        let (was, now) = (start.editable(), it.doc.editable());
        crate::session::retain_drag_items(p, |id| now(id) || !was(id))
    }

    /// With Alt-Drag Keeps the Copy When Alt Is Released First on, whether a drag can show a copy decides
    /// what its next move without Alt does ([`ToolContext::copy_shown`]). With Real-time Drawing off, a
    /// queued copy is therefore measured here until one has shown: after each move, or once for a batch
    /// of samples. The canvas reuses the measurement for its outlines.
    fn measure_queued_copy(&mut self) {
        if !self.prefs.alt_drag_keeps_copy {
            return;
        }
        let queued = self.active().and_then(|st| st.interaction.as_ref()).filter(|it| it.preview_queued && !it.copy_shown);
        if let Some((cmd, p)) = queued.and_then(|it| it.preview.clone()).filter(|(cmd, p)| crate::session::previews_copy(cmd, p)) {
            self.deferred_feedback(&cmd, &p);
        }
    }

    /// Replaces the shown preview with a command to apply when the tool commits.
    pub(crate) fn queue_tool_preview(&mut self, cmd: String, p: Value) -> Result<()> {
        self.clear_deferred_overlay_cache();
        self.journal_dropped_preview_commands();
        let menu = self.menu.clone();
        let text_place = self.active().and_then(|st| self.stored_text_place(st.interaction.as_ref()?, &st.doc));
        let st = self.doc_mut()?;
        if let Some(it) = &mut st.interaction {
            it.text_place = None;
            it.text_place_on_baseline = None;
            // A deferred preview replaces the shown preview and its direct edits,
            // just as an eager preview does. Commit applies the queued command once,
            // unless a direct edit replaces it before release.
            let undone = std::mem::replace(&mut st.doc, it.doc.clone());
            if !std::sync::Arc::ptr_eq(&undone, &st.doc) || st.selection != *it.selection {
                st.revision += 1;
            }
            if undone.peek_next_id() > st.doc.peek_next_id() {
                st.rollbacks += 1;
            }
            st.selection.clone_from(&it.selection);
            let isolation = it.isolation;
            let isolation_changes = it.isolation_changes;
            it.preview = Some((cmd, p));
            it.preview_request = None;
            it.preview_warn_on_snap = false;
            it.preview_queued = true;
            it.tool_preview = true;
            it.preview_copied = false;
            it.clear_preview_commands();
            it.repeater_last = None;
            crate::deselect_hidden(&menu, &st.doc, &mut st.selection);
            st.restore_isolation(isolation, &undone, isolation_changes);
            crate::cmd::globaledit::follow_history(st);
            st.take_freed_svg_source_targets(undone.peek_next_id());
        }
        let uid = st.uid;
        self.restore_baseline_text_place(text_place);
        self.restore_interaction_mesh_picks(uid);
        self.sync_front_profiles();
        crate::cmd::compositefonts::sync(self);
        self.preview_count += 1;
        Ok(())
    }

    /// What still needs to run before a tool edit is kept. Shape previews select what they draw
    /// so the canvas can outline it. On release with auto-selection off, apply the same edit once
    /// more from the snapshot, with selection disabled, also when the drag joined a panel's open
    /// preview. A deferred edit only needs one application at commit. When another command ran
    /// after the last preview, keep its edits in place and settle the selection at commit.
    pub(crate) fn interaction_preview_for_commit(&self) -> Option<(String, Value)> {
        if !self.prefs.select_newly_drawn_objects
            && let Some(it) = self.active().and_then(|d| d.interaction.as_ref()).filter(|it| it.tool_joined && it.preview_commands.is_empty())
            && let Some((cmd, mut params)) = it.preview.clone()
        {
            if cmd == "command.batch" && crate::cmd::fileio::is_shape_trail(&params) {
                return Some(("shape.drawTrail".into(), params));
            }
            if keep_selection_on_shape_draw(&cmd, &mut params) {
                return Some((cmd, params));
            }
        }
        self.unapplied_interaction_preview()
    }

    /// Applies the tool's preview of `cmd` with `p`. Its warnings go to `ui` once; a failed preview
    /// is logged and returned to the caller while the interaction stays open, except a plug-in tool's,
    /// which ends its gesture.
    fn run_preview(&mut self, cmd: &str, p: &Value, ui: &mut Vec<UiRequest>) -> Result<()> {
        self.clear_deferred_overlay_cache();
        match self.preview(cmd, p) {
            Ok(v) => {
                push_preview_warnings(ui, &v);
                Ok(())
            }
            Err(e) => {
                log::warn!("preview {cmd}: {e}");
                // The gesture of a plug-in's tool ends when what the plug-in returned can't be applied.
                if self.applies_plugin_tool_answer(cmd) {
                    if let Err(e) = self.cancel_interaction() {
                        log::warn!("cancel {cmd}: {e}");
                    }
                    self.tell_plugin_tool_refused(cmd);
                }
                Err(e)
            }
        }
    }

    /// When `cmd`, which failed, applies what a plug-in's tool returned, tells the tool, which drops
    /// its gesture ([`plugin_tool::REFUSED`]). The caller shows why it failed.
    fn tell_plugin_tool_refused(&mut self, cmd: &str) {
        if self.applies_plugin_tool_answer(cmd) {
            self.with_tool_cx(self.last_view, |t, cx| t.notify(cx, plugin_tool::REFUSED));
        }
    }

    /// Does `cmd`, previewed by the active tool, apply what a plug-in's tool returned: its objects, or
    /// its transform of the selection, which the built-in tools preview with the same command?
    fn applies_plugin_tool_answer(&self, cmd: &str) -> bool {
        cmd == plugin_tool::COMMAND || (cmd == plugin_tool::TRANSFORM && plugin_tool::plugin_id(self.tool.id()).is_some())
    }

    /// With Real-time Drawing off, the selection's transform box ([`Session::transform_box`]) as the
    /// pending preview of a handle resize or of a shape being drawn leaves it, measured once per
    /// preview step, with the layer color of the first object it measures; `None` when no such
    /// preview is pending, or when the preview fails.
    pub fn deferred_transform_box(&mut self) -> Option<(vectorcraft_doc::OrientedBox, [u8; 3])> {
        if !self.measures_deferred_box() {
            return None;
        }
        let (cmd, p) = self.unapplied_interaction_preview()?;
        self.deferred_feedback(&cmd, &p)?.transform_box
    }

    /// Does the canvas draw the bounding box of what the pending preview leaves: during a handle
    /// resize, or while a shape is drawn by a tool that shows its box ([`Session::draws_new_shape_box`])?
    fn measures_deferred_box(&self) -> bool {
        self.tool.resizing() || self.draws_new_shape_box()
    }

    /// Does the tool draw the box of what the pending `cmd` leaves, square to the page?
    fn measures_free_transform_box(&self, cmd: &str) -> bool {
        !self.prefs.real_time_drawing && self.prefs.bounding_box_stays_square && cmd == "object.transform" && self.tool.draws_deferred_square_box()
    }

    fn deferred_preview_overlays_from_command(&mut self, cmd: &str, p: &Value) -> Vec<Overlay> {
        self.deferred_feedback(cmd, p).map(|f| f.overlays.clone()).unwrap_or_default()
    }

    /// Canvas feedback while Real-time Drawing is off: run the pending preview command once, take
    /// outlines and any box the tool draws, then restore the interaction snapshot.
    fn deferred_feedback(&mut self, cmd: &str, p: &Value) -> Option<&DeferredFeedback> {
        let trim = trim_key();
        if !self.deferred_overlay_cache.as_ref().is_some_and(|f| f.cmd == cmd && f.params == *p && f.trim == trim) {
            let feedback = self.measure_deferred_preview(cmd, p, trim)?;
            self.deferred_overlay_cache = Some(feedback);
        }
        self.deferred_overlay_cache.as_ref()
    }

    fn measure_deferred_preview(&mut self, cmd: &str, p: &Value, trim: u64) -> Option<DeferredFeedback> {
        let text_place = self.tool_text_offsets();
        let (snapshot, selection, isolation, revision, paint, interaction_fields) = {
            let st = self.active()?;
            let it = st.interaction.as_ref()?;
            if !std::sync::Arc::ptr_eq(&it.doc, &st.doc) {
                return None;
            }
            let interaction_fields = (
                it.preview.clone(),
                it.copies.clone(),
                it.perspective_again.clone(),
                it.plane_placed,
                it.preview_commands.clone(),
                it.preview_queued,
                it.preview_selection_changed,
                it.preview_warn_on_snap,
                it.text_place,
                it.text_place_on_baseline.clone(),
                it.repeater_last.clone(),
                it.preview_run,
                it.tool_preview,
                it.preview_request.clone(),
                it.artboards_again.clone(),
                it.origins.clone(),
            );
            (st.doc.clone(), st.selection.clone(), st.isolation, st.revision, self.pending_paint.clone(), interaction_fields)
        };
        let preview_count = self.preview_count;
        // The Selection tool keeps its handles on the key object also while a drag transforms pattern tiles alone.
        let each = p[crate::cmd::KEY_OBJECT_EACH].as_bool() == Some(true) || (self.prefs.transform_key_object_each && self.tool_id() == "selection");
        let (overlays, transform_box) = if self.preview(cmd, p).is_ok() {
            let overlays = self.active().map(|st| outlines_for_selection(&st.doc, &st.selection, cmd, p)).unwrap_or_default();
            let (objects, color) = self
                .active()
                .map(|st| {
                    let key = each.then(|| vectorcraft_doc::hit::transform_each_key(&st.doc, &st.selection)).flatten();
                    let objects = key.map_or_else(|| st.selection.objects.clone(), |key| vec![key]);
                    let color = objects.first().map(|id| st.doc.layer_color(*id));
                    (objects, color)
                })
                .unwrap_or_default();
            let transform_box =
                if self.measures_deferred_box() || self.measures_free_transform_box(cmd) { self.shown_box(&objects).zip(color) } else { None };
            (overlays, transform_box)
        } else {
            (vec![], None)
        };
        if let Ok(st) = self.doc_mut() {
            let previous_next_id = st.doc.peek_next_id();
            st.doc = snapshot;
            st.take_freed_svg_source_targets(previous_next_id);
            st.selection = selection;
            // A measured preview that removed the isolated object leaves isolation mode as it was.
            st.isolation = isolation;
            st.revision = revision;
            if let Some(it) = &mut st.interaction {
                it.preview = interaction_fields.0;
                it.copies = interaction_fields.1;
                it.perspective_again = interaction_fields.2;
                it.plane_placed = interaction_fields.3;
                it.preview_commands = interaction_fields.4;
                it.preview_queued = interaction_fields.5;
                it.preview_selection_changed = interaction_fields.6;
                it.preview_warn_on_snap = interaction_fields.7;
                it.text_place = interaction_fields.8;
                it.text_place_on_baseline = interaction_fields.9;
                it.repeater_last = interaction_fields.10;
                it.preview_run = interaction_fields.11;
                it.tool_preview = interaction_fields.12;
                it.preview_request = interaction_fields.13;
                it.artboards_again = interaction_fields.14;
                it.origins = interaction_fields.15;
            }
            let uid = st.uid;
            self.restore_interaction_mesh_picks(uid);
        }
        if let Some(place) = text_place {
            self.put_tool_text_place(place);
        }
        self.pending_paint = paint;
        // A measurement for canvas feedback leaves the preview count as it was.
        self.preview_count = preview_count;
        Some(DeferredFeedback { cmd: cmd.to_string(), params: p.clone(), trim, overlays, transform_box })
    }
}

/// Commands used by drawing previews that honor Select Newly Drawn Objects.
pub(crate) fn is_drawing_preview(command: &str, params: &Value) -> bool {
    let draw = if command == "perspective.draw" { params["command"].as_str().unwrap_or_default() } else { command };
    draws_selectable_art(draw) || (command == "command.batch" && crate::cmd::fileio::is_shape_trail(params))
}

/// Whether `command` draws art that honors Select Newly Drawn Objects.
pub(crate) fn draws_selectable_art(command: &str) -> bool {
    crate::DRAWS_SHAPE.contains(&command) || crate::DRAWS_NEW_ART.contains(&command)
}

/// Preserve the pre-gesture selection for a single drawing command ([`crate::DRAWS_SHAPE`] or
/// [`crate::DRAWS_NEW_ART`]), flat or in perspective: `select: false` goes into its params. False
/// when `cmd` is no such command or already has `select: false`.
pub(crate) fn keep_selection_on_shape_draw(cmd: &str, params: &mut Value) -> bool {
    fn preserve(params: &mut Value) -> bool {
        let Some(fields) = params.as_object_mut() else { return false };
        fields.insert("select".into(), Value::Bool(false)) != Some(Value::Bool(false))
    }

    match cmd {
        "perspective.draw" => params["command"].as_str().is_some_and(draws_selectable_art) && params.get_mut("params").is_some_and(preserve),
        _ => draws_selectable_art(cmd) && preserve(params),
    }
}

/// Take the `select: false` of [`keep_selection_on_shape_draw`] out of the params of a drawing
/// command, flat or in perspective: it selects what it draws again.
pub(crate) fn select_on_shape_draw(cmd: &str, params: &mut Value) {
    let in_perspective = cmd == "perspective.draw";
    let draw = if in_perspective { params["command"].as_str().unwrap_or_default() } else { cmd };
    if !draws_selectable_art(draw) {
        return;
    }
    let fields = if in_perspective { params.get_mut("params") } else { Some(params) };
    if let Some(Value::Object(fields)) = fields
        && fields.get("select") == Some(&Value::Bool(false))
    {
        fields.remove("select");
    }
}

/// What the canvas shows for a deferred preview: see [`Session::deferred_transform_box`].
pub(crate) struct DeferredFeedback {
    cmd: String,
    params: Value,
    /// The stroke trimming setting used to measure the preview.
    trim: u64,
    overlays: Vec<Overlay>,
    transform_box: Option<(vectorcraft_doc::OrientedBox, [u8; 3])>,
}

/// The most points the outlines of [`outlines_for_selection`] are drawn for, the same number as the
/// canvas's limit on the anchor points it outlines (`OVERLAY_MAX_ANCHORS` in
/// `crates/ui-egui/src/canvas/outline.rs`). Past it the selection's bounds are drawn instead.
const FEEDBACK_MAX_POINTS: usize = 100_000;

/// The outlines of every selected object, a group's members each with their own, or the selection's
/// bounds when the outlines' points and the objects evaluated to make them come to more than
/// [`FEEDBACK_MAX_POINTS`]. A `dimension.update` preview (`cmd`, `p`) that names its dimensions,
/// as the Dimension tool sends for a dimension it drags, outlines those dimensions instead.
fn outlines_for_selection(doc: &vectorcraft_doc::Document, selection: &Selection, cmd: &str, p: &Value) -> Vec<Overlay> {
    let named: Vec<NodeId> = if cmd == "dimension.update" {
        p.get("ids").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64).map(NodeId).collect()
    } else {
        vec![]
    };
    let objects = if named.is_empty() { &selection.objects } else { &named };
    outlines_of(doc, objects).into_iter().map(|path| Overlay::Path { path, color: FEEDBACK, width: 1.0, dashed: false }).collect()
}

/// The outlines of the outermost listed objects where the canvas draws them, a group's members each
/// with their own, or the bounds of them all past [`FEEDBACK_MAX_POINTS`].
fn outlines_of(doc: &vectorcraft_doc::Document, objects: &[NodeId]) -> Vec<craft_geom::BezPath> {
    let objects = vectorcraft_doc::hit::outermost(doc, objects);
    let doc = vectorcraft_doc::hit::drawn_document(doc, objects.iter().copied());
    let nodes = objects.iter().filter_map(|&id| doc.node(id));
    vectorcraft_render::drawn_outlines(&doc, nodes, FEEDBACK_MAX_POINTS)
        .unwrap_or_else(|| doc.bounds_of(&objects, true).map(|b| craft_geom::shapes::rectangle(b).to_bezpath()).into_iter().collect())
}

/// The outlines of what the active tool's drag transforms, as it was before the drag
/// ([`Session::original_outlines`]).
pub(crate) struct OriginalOutlines {
    /// The document, and the revision of the snapshot the previews start from.
    snapshot: (u64, u64),
    overlay: Overlay,
}
