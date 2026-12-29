//! The document tool as the framework's `CanvasTool`: the pointer and key calls of the tool host go to the engine
//! session, and what the session asks of the UI is applied here.

use std::cell::{Cell, RefCell, RefMut};

use craft::behavior::{CancelReason, CanvasView, Cursor, PointerKind as Device, PressPhase};
use craft::color_ui::ui::DropperTool;
use craft::host::target::Caps;
use craft::keymap::{Chord, Key};
use craft::ui::canvas::ToolPath;
use craft::ui::canvas::{
    Autoscroll, CanvasTool, Momentary, MomentaryCommands, MomentaryShift, ToolAction, ToolClaims, ToolContext, ToolHost, ToolHostResponse, ToolKey,
    ToolPass, ToolPointer, ViewTurn, pan,
};
use craft::ui::primitives::{PaintShape, PaintSlot, StrokeWidth, TextRun};
use craft::ui::runtime::drag;
use craft::ui::style::{DataColor, TypeRole};
use craft_geom::Point;
use serde_json::json;
use vectorcraft_engine::ViewInfo;
use vectorcraft_tools::distort::liquify::HOLD_EVERY;
use vectorcraft_tools::{Mods, PenPose, PointerEvent, PointerKind, ToolKey as EngineKey};

use super::{Ui, VectorcraftApp};
use crate::caches::ToolHover;
use crate::color_fields;
use crate::cursors::tool_cursor;
use crate::dialogs::color_picker;

#[cfg(test)]
thread_local! {
    /// How many times [`SessionTool`] asked the session for the tool's cursor on this thread.
    pub(crate) static CURSOR_ASKS: Cell<usize> = const { Cell::new(0) };
}

/// The tools that change only the view: they neither autoscroll nor take the document's presses under a modal.
pub(super) const VIEW_TOOLS: [&str; 3] = ["hand", "zoom", "rotateView"];

const BRACKETS: &[Chord] = &[Chord::plain(Key::OpenBracket), Chord::plain(Key::CloseBracket)];
const BRACKETS_CURLY: &[Chord] = &[
    Chord::plain(Key::OpenBracket),
    Chord::plain(Key::CloseBracket),
    Chord::plain(Key::OpenCurlyBracket),
    Chord::plain(Key::CloseCurlyBracket),
    Chord::new(craft::keymap::Mods::SHIFT, Key::OpenBracket),
    Chord::new(craft::keymap::Mods::SHIFT, Key::CloseBracket),
];
const BRACKETS_CURLY_C: &[Chord] = &[
    Chord::plain(Key::OpenBracket),
    Chord::plain(Key::CloseBracket),
    Chord::plain(Key::OpenCurlyBracket),
    Chord::plain(Key::CloseCurlyBracket),
    Chord::new(craft::keymap::Mods::SHIFT, Key::OpenBracket),
    Chord::new(craft::keymap::Mods::SHIFT, Key::CloseBracket),
    Chord::plain(Key::C),
];
const BRACKETS_C: &[Chord] = &[Chord::plain(Key::OpenBracket), Chord::plain(Key::CloseBracket), Chord::plain(Key::C)];
const CLOSE_BRACKET: &[Chord] = &[Chord::plain(Key::CloseBracket)];
const PLANES: &[Chord] =
    &[Chord::plain(Key::Num1), Chord::plain(Key::Num2), Chord::plain(Key::Num3), Chord::plain(Key::Num4), Chord::plain(Key::Num5)];
const DIGITS: &[Chord] = &[
    Chord::plain(Key::Num0),
    Chord::plain(Key::Num1),
    Chord::plain(Key::Num2),
    Chord::plain(Key::Num3),
    Chord::plain(Key::Num4),
    Chord::plain(Key::Num5),
    Chord::plain(Key::Num6),
    Chord::plain(Key::Num7),
    Chord::plain(Key::Num8),
    Chord::plain(Key::Num9),
];
const BRACKETS_CURLY_PLANES: &[Chord] = &[
    Chord::plain(Key::OpenBracket),
    Chord::plain(Key::CloseBracket),
    Chord::plain(Key::OpenCurlyBracket),
    Chord::plain(Key::CloseCurlyBracket),
    Chord::new(craft::keymap::Mods::SHIFT, Key::OpenBracket),
    Chord::new(craft::keymap::Mods::SHIFT, Key::CloseBracket),
    Chord::plain(Key::Num1),
    Chord::plain(Key::Num2),
    Chord::plain(Key::Num3),
    Chord::plain(Key::Num4),
    Chord::plain(Key::Num5),
];
const BRACKETS_CURLY_DIGITS: &[Chord] = &[
    Chord::plain(Key::OpenBracket),
    Chord::plain(Key::CloseBracket),
    Chord::plain(Key::OpenCurlyBracket),
    Chord::plain(Key::CloseCurlyBracket),
    Chord::new(craft::keymap::Mods::SHIFT, Key::OpenBracket),
    Chord::new(craft::keymap::Mods::SHIFT, Key::CloseBracket),
    Chord::plain(Key::Num0),
    Chord::plain(Key::Num1),
    Chord::plain(Key::Num2),
    Chord::plain(Key::Num3),
    Chord::plain(Key::Num4),
    Chord::plain(Key::Num5),
    Chord::plain(Key::Num6),
    Chord::plain(Key::Num7),
    Chord::plain(Key::Num8),
    Chord::plain(Key::Num9),
];
const TAB: &[Chord] = &[Chord::plain(Key::Tab)];
const HOME_END: &[Chord] = &[Chord::plain(Key::Home), Chord::plain(Key::End)];
const LETTER_E: &[Chord] = &[Chord::plain(Key::E)];

/// The modifiers of an egui key event, as the engine's tools read them.
pub fn mods(m: egui::Modifiers, space: bool) -> Mods {
    held_tool_mods(m, crate::keymap::platform(), space)
}

/// The tools also retain the physical Control flag when Windows reports it as the command key.
pub(super) fn held_tool_mods(raw: egui::Modifiers, platform: craft::keymap::Platform, space: bool) -> Mods {
    let normalized = craft::keymap::Mods::from_egui(&raw, platform);
    Mods { ctrl: raw.ctrl, ..tool_mods(normalized, space) }
}

pub(super) fn tool_mods(m: craft::keymap::Mods, space: bool) -> Mods {
    Mods { shift: m.shift, alt: m.alt, cmd: m.cmd, ctrl: m.ctrl, space }
}

/// `pose` with its tilt, given in screen axes, turned into the document's (the view rotated by Rotate View): the pen
/// leans the same way on the page as on the screen. The rotation is kept.
pub(crate) fn pose_on_page(pose: PenPose, view: &CanvasView) -> PenPose {
    let tilt = pose.tilt.map(|[x, y]| {
        let (tx, ty) = (f64::from(x).to_radians().tan(), f64::from(y).to_radians().tan());
        let (sn, cs) = view.rotation.to_radians().sin_cos();
        let (u, v) = (tx * cs + ty * sn, -tx * sn + ty * cs);
        [u.atan().to_degrees() as f32, v.atan().to_degrees() as f32]
    });
    PenPose { tilt, ..pose }
}

/// The pen's reading of `pointer` on the page; `None` for a mouse or a pen that reads neither tilt nor rotation.
fn pen_pose(pointer: &ToolPointer, view: &CanvasView) -> Option<PenPose> {
    if pointer.kind == Device::Mouse {
        return None;
    }
    let s = pointer.sample;
    let pose = PenPose {
        tilt: (s.tilt != [0.0, 0.0]).then(|| s.tilt.map(f32::to_degrees)),
        rotation: (s.rotation != 0.0).then(|| s.rotation.to_degrees().rem_euclid(360.0)),
        wheel: s.wheel,
    };
    (pose != PenPose::default()).then(|| pose_on_page(pose, view).sanitized())
}

/// The engine's event of `kind` for `pointer`: the document point under it, the modifiers (Space and Backquote from
/// the keys held), the pressure and the pen's pose.
pub(crate) fn pointer_event(kind: PointerKind, pointer: &ToolPointer, cx: &ToolContext<'_>) -> PointerEvent {
    let Some(space) = cx.space() else { return PointerEvent::new(kind, 0.0, 0.0) };
    PointerEvent {
        kind,
        pos: space.view.to_doc(pointer.pos),
        mods: tool_mods(pointer.mods, cx.held(Key::Space)),
        backquote: cx.held(Key::Backtick),
        pressure: pointer.sample.pressure,
        pen: pen_pose(pointer, &space.view),
    }
}

/// The clicks of the press run `clicks` counts, not counting the press the run began with that was no click: an Image
/// Trace pick consumed it, or it dragged, so the next press is a first click. A run that does not outgrow it starts over.
fn run_clicks(app: &mut VectorcraftApp, clicks: u32) -> u32 {
    let picked = app.ui.trace_pick_clicks;
    if clicks > picked {
        clicks - picked
    } else {
        app.ui.trace_pick_clicks = 0;
        clicks
    }
}

/// The artboard the Artboard tool makes active is the active one (the navigator's, the Artboards panel's).
fn sync_artboard(app: &mut VectorcraftApp) {
    if app.session.tool_id() == "artboard"
        && let Some(i) = app.session.tool_options()["active"].as_u64().and_then(|i| usize::try_from(i).ok())
        && app.session.active().is_some_and(|d| i < d.doc.artboards.len())
        && let Some(v) = app.view_mut()
    {
        v.artboard = i;
    }
}

/// Enter that the tool does not claim, while no gesture runs: it takes what the tool asks of the UI (Rotate, Scale,
/// Reflect and Shear open their dialog), and with a selection tool it opens the Move dialog, as a double-click on the
/// tool's button does. Taken only when a dialog opened, so that Enter is not also its OK.
pub(crate) fn tool_enter(app: &mut VectorcraftApp, mods: Mods, view: ViewInfo) -> bool {
    if app.session.tool_busy() {
        return false;
    }
    let open = |app: &VectorcraftApp| app.dialogs().map_or(0, |d| d.with(|h| h.open_dialogs().len()));
    let before = open(app);
    let r = app.session.tool_key(EngineKey::Enter, mods, view);
    apply_requests(app, r);
    let tool = app.session.tool_id().to_owned();
    if open(app) == before && (vectorcraft_tools::catalog::is_selection_tool(&tool) || tool == vectorcraft_tools::select_by_path::ID) {
        // Nothing selected: it fails and nothing opens (the menu item is disabled then too).
        let _ = crate::toolbar::open_options(app, &tool);
    }
    let opened = open(app) > before;
    // The dialog uses the tool a held key chose.
    if opened {
        crate::shortcuts::note_tool_use(app);
    }
    opened
}

/// The session as a tool for one pass. The host's trait takes `&self` for the cursor and the claims, which the
/// session answers through `&mut`, so the app sits in a cell.
struct SessionTool<'a> {
    app: RefCell<&'a mut VectorcraftApp>,
    view: ViewInfo,
    /// The art of this gesture goes to a drag session (another tab or a panel): the view stays.
    carrying: Cell<bool>,
    /// The canvas's context and layer: a window over the canvas (a floating document's) hides it from the pointer.
    ctx: egui::Context,
    layer: egui::LayerId,
    /// The canvas's id, which has the keys when it has the focus.
    canvas: egui::Id,
    /// The drag samples of this pass for a tool that takes every position the pointer passed, handed to the session
    /// together by [`Self::send_samples`].
    samples: RefCell<Vec<PointerEvent>>,
    /// The host's hover sample, converted with its held keys, in case it sends no hover itself.
    rehover: Option<PointerEvent>,
    /// What the tool's on-canvas value box took of the text typed in this pass: the keys of its letters are nothing
    /// else's.
    typed: String,
    /// The pass's UI, used to feed text after each host barrier is delivered.
    ui: &'a Ui,
}

impl<'a> SessionTool<'a> {
    fn new(app: &'a mut VectorcraftApp, view: ViewInfo, ui: &'a Ui, canvas: egui::Id) -> Self {
        let has_keys = canvas_has_keys(app, canvas);
        let typed = super::value_box::feed(app, ui, canvas, has_keys, view);
        Self {
            app: RefCell::new(app),
            view,
            carrying: Cell::new(false),
            ctx: ui.ctx().clone(),
            layer: ui.layer_id(),
            canvas,
            samples: RefCell::new(vec![]),
            rehover: None,
            typed,
            ui,
        }
    }

    /// Removes the first barrier for the delivered event, wherever it waits: the host delivers a pass's pointer events
    /// before its keys. When that barrier led the queue, feeds keys up to the next barrier. The event cancels the pastes
    /// still being read.
    fn value_delivered(&mut self, barrier: super::value_box::ValueKey) {
        let typed = {
            let mut app = self.app();
            super::value_box::cancel_pastes(&mut app);
            let Some(at) = app.canvas.value_keys.iter().position(|key| key.matches_barrier(&barrier)) else { return };
            app.canvas.value_keys.remove(at);
            if at != 0 {
                return;
            }
            let has_keys = canvas_has_keys(&app, self.canvas);
            super::value_box::feed(&mut app, self.ui, self.canvas, has_keys, self.view)
        };
        self.typed.push_str(&typed);
    }

    /// Keeps `ev`, a drag or the release, for [`Self::send_samples`] when the tool takes every position the pointer
    /// passed, and a drag while the selection tool moves or copies the selection
    /// ([`vectorcraft_engine::Session::tool_moves_selection`]): the tool still gets every move, and the session
    /// applies only the last move's preview of the pass. Otherwise hands the kept samples and then `ev` to the session.
    fn send_sample(&self, ev: PointerEvent) {
        let keep = {
            let app = self.app();
            app.session.tool_wants_samples() || ev.kind == PointerKind::Drag && app.session.tool_moves_selection()
        };
        if keep {
            self.samples.borrow_mut().push(ev);
        } else {
            self.send_samples();
            dispatch(&mut self.app(), &ev, self.view);
        }
    }

    /// Hands the drag samples kept in this pass to the session ([`vectorcraft_engine::Session::pointer_samples`]),
    /// which applies only the last of the tool's previews, and acts on what they ask of the UI. Each call on the tool
    /// other than a drag runs it first, so every other event reaches the tool after the samples before it.
    fn send_samples(&self) {
        let samples = std::mem::take(&mut *self.samples.borrow_mut());
        let mut rest = samples.as_slice();
        while !rest.is_empty() {
            let mut app = self.app();
            let (fed, r) = app.session.pointer_samples(rest, self.view);
            sync_artboard(&mut app);
            apply_requests(&mut app, r);
            rest = rest.get(fed.max(1)..).unwrap_or_default();
        }
    }

    /// `ev` with Shift, Alt, Cmd and Ctrl as they were held when the gesture's button went up in this pass, latched ones
    /// included (the pointer frame's `pick_mods`), instead of as they are at the end of the pass: a modifier pressed or
    /// let go after the release does not count for it. Space and Backtick stay as the host holds them. Unchanged in a
    /// pass where that button did not come up.
    fn at_release(&self, pointer: &ToolPointer, mut ev: PointerEvent) -> PointerEvent {
        let frame = craft::ui::runtime::pointer::frame(&self.ctx);
        if frame.release == Some(pointer.button) {
            ev.mods = tool_mods(frame.pick_mods, ev.mods.space);
        }
        ev
    }

    /// `ev` with Alt held where art this gesture carried off the canvas keeps the copy it has shown
    /// ([`crate::caches::CanvasCache::kept_copy`]): back on the canvas, its move goes on as a copy.
    fn keeping_copy(&self, mut ev: PointerEvent) -> PointerEvent {
        ev.mods.alt |= self.app().canvas.kept_copy;
        ev
    }

    /// Notes whether the gesture moves only the patterns of the art now ([`crate::caches::CanvasCache::moves_patterns`]):
    /// of the tools whose moves carry art, only Selection reads Backquote.
    fn note_pattern_move(&self, cx: &ToolContext<'_>) {
        let mut app = self.app();
        app.canvas.moves_patterns = cx.held(Key::Backtick) && app.session.tool_id() == "selection";
    }

    /// Whether the release `up` leaves the art to a drop target, or to nothing off the canvas, instead of ending its
    /// move. A move of patterns alone ends in its document wherever the pointer is, and no target gets the art.
    fn gives_up_move(&self, up: &mut PointerEvent, pointer: &ToolPointer, cx: &ToolContext<'_>, covered: bool) -> bool {
        let moved_patterns = self.app().canvas.moves_patterns;
        self.note_pattern_move(cx);
        // Carried art released off the canvas goes to the target the drag session resolves in this pass, a pane drawn
        // later in the pass included: the session delivers the drop in the next pass.
        let carried = super::drops::carried(&self.app(), cx, pointer, covered).is_some();
        if carried && moved_patterns && drag::active::<super::drops::CarriedArt>(&self.ctx).is_none() {
            // Backquote came up in the pass of the release, too late to carry the art: the move ends as it was shown.
            self.app().canvas.moves_patterns = true;
            up.backquote = true;
        }
        if self.app().canvas.moves_patterns {
            // The art may have been carried before Backquote went down.
            drag::end_detached(&self.ctx, self.canvas, drag::started(&self.ctx));
            return false;
        }
        cx.over_drop_target() || carried
    }

    /// Whether another window covers the canvas at `pointer`, so art moved there leaves the canvas: a floating
    /// document's or a floating panel's OS window.
    fn covered(&self, pointer: &ToolPointer) -> bool {
        self.ctx.layer_id_at(pointer.pos).is_some_and(|l| l != self.layer) || crate::panel_docking::os_window_at(&self.app(), &self.ctx, pointer.pos)
    }

    fn app(&self) -> RefMut<'_, &'a mut VectorcraftApp> {
        self.app.borrow_mut()
    }

    fn send(&self, kind: PointerKind, pointer: &ToolPointer, cx: &ToolContext<'_>) {
        dispatch(&mut self.app(), &pointer_event(kind, pointer, cx), self.view);
    }

    /// Takes `key` for the tool when it claims it; whether it did.
    fn send_key(&self, key: EngineKey, mods: Mods) -> bool {
        take_key(&mut self.app(), key, mods, self.view)
    }

    /// [`tool_enter`] in this canvas's view.
    fn enter(&self, mods: Mods) -> bool {
        tool_enter(&mut self.app(), mods, self.view)
    }

    /// Enter places Rearrange waiting for its click: at the pointer over the canvas, else with the first selected
    /// artboard staying where it is → whether one was waiting. The Enter that confirmed its dialog is not taken.
    fn place_rearrange(&self) -> bool {
        use crate::dialogs::rearrange_artboards as rearrange;
        let mut app = self.app();
        if !rearrange::refresh_placement(&mut app) || !rearrange::armed(&app) {
            return false;
        }
        let at = app.hover_doc;
        rearrange::place(&mut app, at);
        true
    }

    /// A key the tool does not claim while its gesture runs: arrows and digits still reach it, with no modifier (a
    /// grid's rows and columns, the Perspective Selection tool's planes) → whether it took the key; other keys are
    /// [`Self::again`]'s.
    fn busy_key(&self, key: EngineKey) -> bool {
        take_busy_key(&mut self.app(), key, self.view)
    }

    /// While the gesture runs, the active tool's own shortcut chooses it again between clicks, which ends the gesture
    /// (W with the Blend tool's first pick held finishes the blend); any other plain key does nothing.
    fn again(&self, chord: Chord) -> bool {
        let mut app = self.app();
        if !busy_tool(&app) {
            return false;
        }
        let active = format!("tool:{}", app.session.tool_id());
        let own = app.ui_ctx.as_ref().and_then(craft::ui::runtime::commands::keymap).is_some_and(|keymap| {
            match keymap.lookup(&chord, false, &craft::keymap::Active::NONE) {
                craft::keymap::Lookup::Run(command) => command.id == active,
                craft::keymap::Lookup::Cycle(commands) => commands.iter().any(|command| command.id == active),
                _ => false,
            }
        });
        if own && !press_held(&app) {
            let tool = app.session.tool_id().to_owned();
            app.select_tool(&tool);
        }
        true
    }
}

/// A press of a tool that samples the screen when the press is let go outside the window
/// ([`vectorcraft_engine::Session::press_samples_screen`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScreenPress {
    /// The document the press was made in ([`crate::screen_color::active_doc`]).
    doc: Option<(u64, u64)>,
    tool: &'static str,
    /// The press and the view it was made in, which the tool gets once it is let go in the window: a zoom meanwhile
    /// can bring a widget over the point. `None` where the screen cannot be captured: the tool then got the press at
    /// once.
    held: Option<(PointerEvent, ViewInfo)>,
}

impl ScreenPress {
    /// The press `ev`, made by `pointer`, when the active tool samples the screen with it. A finger does not leave the
    /// window with a press, and a press during another screen pick goes to the tool at once.
    fn of(app: &mut VectorcraftApp, pointer: &ToolPointer, ev: PointerEvent, view: ViewInfo) -> Option<Self> {
        if pointer.button != craft::behavior::PointerButton::Primary
            || pointer.kind == Device::Touch
            || app.screen_pick.busy()
            || !app.session.press_samples_screen(&ev, view)
        {
            return None;
        }
        let held = crate::screen_color::available(app).then_some((ev, view));
        Some(ScreenPress { doc: crate::screen_color::active_doc(app), tool: app.session.tool_id(), held })
    }

    /// Whether the press's tool and document are the active ones, and the document was not reverted since.
    fn is_for(&self, app: &VectorcraftApp) -> bool {
        app.session.tool_id() == self.tool && crate::screen_color::active_doc(app) == self.doc
    }

    /// The press was let go at `at`: outside the window the screen is sampled there, and inside it the tool gets the
    /// press it waited for. A press that is no longer for the active tool and document ([`Self::is_for`]) does nothing.
    fn let_go(self, app: &mut VectorcraftApp, ctx: &egui::Context, at: egui::Pos2) {
        if !self.is_for(app) {
            return;
        }
        if crate::screen_color::outside_window(ctx, at) {
            crate::screen_color::released_outside(app, ctx, at, self.held.is_some());
        } else if let Some((press, view)) = self.held {
            dispatch(app, &press, view);
        }
    }
}

/// Whether the active tool's gesture runs (a press, an open pick or loop), outside text editing: production gave the
/// keys to the tool then and ran no shortcut. A press that waits for its release ([`ScreenPress`]) counts.
pub(crate) fn busy_tool(app: &VectorcraftApp) -> bool {
    app.session.tool_busy() && !app.session.tool_wants_text() || press_waits(app)
}

/// Whether a press waits for its release before the tool gets it ([`ScreenPress`]). The Home screen shows no canvas to
/// let it go in.
fn press_waits(app: &VectorcraftApp) -> bool {
    app.canvas.screen_press.is_some_and(|press| press.held.is_some() && press.is_for(app)) && !crate::menus::home_showing(app)
}

/// Whether the button is down in a press of the active tool, one that waits for its release included.
pub(crate) fn press_held(app: &VectorcraftApp) -> bool {
    app.session.pointer_held() || press_waits(app)
}

/// Whether an edit on the canvas is under way: an open interaction, or a tool press with the button down.
/// Background work that changes the document or activates another waits for its end, and so does the progress window,
/// which would block the input that ends it.
pub(crate) fn edit_in_progress(app: &VectorcraftApp) -> bool {
    app.session.in_interaction() || press_in_progress(app)
}

/// Whether a tool holds a press with the pointer button down, with or without an interaction open
/// ([`vectorcraft_engine::Session::tool_holds_press`]), or will get one that waits for its release ([`ScreenPress`]).
pub(crate) fn press_in_progress(app: &VectorcraftApp) -> bool {
    app.session.tool_holds_press() || press_waits(app)
}

/// The engine's key for the letter or digit key `key`, from its physical name (`KeyA`, `Digit5`).
fn engine_key(chord: Chord) -> Option<(EngineKey, bool)> {
    let shift = chord.mods.shift;
    Some(match chord.key {
        Key::OpenBracket => (EngineKey::BracketLeft, shift),
        Key::CloseBracket => (EngineKey::BracketRight, shift),
        Key::OpenCurlyBracket => (EngineKey::BracketLeft, true),
        Key::CloseCurlyBracket => (EngineKey::BracketRight, true),
        Key::Tab => (EngineKey::Tab, shift),
        Key::Home => (EngineKey::Home, shift),
        Key::End => (EngineKey::End, shift),
        Key::Left => (EngineKey::Left, shift),
        Key::Right => (EngineKey::Right, shift),
        Key::Up => (EngineKey::Up, shift),
        Key::Down => (EngineKey::Down, shift),
        key => {
            let name = key.code_name();
            if let Some(letter) = name.strip_prefix("Key").and_then(|l| l.chars().next()) {
                (EngineKey::Letter(letter.to_ascii_lowercase()), shift)
            } else {
                (EngineKey::Digit(name.strip_prefix("Digit")?.parse().ok()?), shift)
            }
        }
    })
}

impl CanvasTool for SessionTool<'_> {
    fn each_pass(&mut self, cx: &mut ToolContext<'_>) {
        // The host supplies its latest pointer sample here, including the pen pose while the pen is still.
        self.rehover = cx.pointer.filter(|_| cx.space().is_some()).map(|pointer| pointer_event(PointerKind::Move, &pointer, cx));
    }

    fn press(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) -> ToolAction {
        self.send_samples();
        let mut app = self.app();
        if app.ui.screen_mode == 3 {
            // Presentation Mode: the tool gets nothing; the release of a click steps to the next artboard.
            app.canvas.last_drag = None;
            return ToolAction::Claimed;
        }
        // Rearrange waiting for its click takes the press whole: the grid's top-left goes where it was pressed, and the
        // tool gets no press, drag or release.
        if crate::dialogs::rearrange_artboards::refresh_placement(&mut app) && !app.any_dialog_open() {
            let at = pointer_event(PointerKind::Down, pointer, cx).pos;
            app.session.tool_press_elsewhere();
            crate::dialogs::rearrange_artboards::place(&mut app, Some(at));
            return ToolAction::Done;
        }
        // Text typed into a panel's field (its preview) goes to the object it edits before the press can select another.
        let mut tabs_pick = None;
        if app.session.active().and_then(|st| st.interaction.as_ref()).is_some_and(|it| it.keep_on_switch) {
            let shown_stop = app.session.previews_stop().then(|| app.session.shown_stop());
            let tabs_gesture = crate::panels::tabs::owned_position_gesture(&app);
            match crate::edits::commit_panel_preview(&mut app, tabs_gesture) {
                Ok(pick) => {
                    tabs_pick = pick;
                    // The tool press acts on the stop shown by the gradient panel's preview.
                    if let Some(index) = shown_stop
                        && let Err(e) = app.run("gradient.selectStop", json!({"index": index}))
                    {
                        app.status(e.to_string());
                    }
                }
                Err(e) => app.status(e.to_string()),
            }
            app.sync_views();
            // An owned Tabs gesture ignores its late events through its settled record.
            app.canvas.committed_preview = tabs_gesture.is_none();
        }
        crate::panels::properties::commit_tool_draft_on_press(&mut app, self.ui);
        // A length being typed in the Path Length panel goes to the paths it was typed for. The canvas has not shown them at
        // that length yet, so the press still picks from the art it was aimed at.
        let shown = crate::panels::path_length::commit_draft(&mut app);
        let mut ev = pointer_event(PointerKind::Down, pointer, cx);
        // Brush Options' Key Color pick samples the click whatever is held: Cmd or Ctrl lends no selection tool.
        let key_pick = crate::dialogs::brush_art_options::key_color_pick_active(&app);
        if key_pick {
            (ev.mods.cmd, ev.mods.ctrl) = (false, false);
        }
        let sampler = key_pick
            || app.ui.trace_ignore_sampler.is_some() && app.session.tool_id() == "eyedropper" && app.session.lent_tool_id(&ev.mods).is_none();
        let intercepted = sampler || std::mem::take(&mut app.ui.trace_pick_stale);
        if !intercepted {
            run_clicks(&mut app, pointer.clicks);
            // Where the art was grabbed, should a move carry it off the canvas.
            app.canvas.grab = Some(ev.pos);
            app.canvas.kept_copy = false;
            app.canvas.moves_patterns = false;
            app.canvas.last_drag = None;
            app.canvas.drag_out.press(&self.ctx);
        }
        app.canvas.screen_press = if intercepted { None } else { ScreenPress::of(&mut app, pointer, ev, self.view) };
        if app.canvas.screen_press.as_ref().is_some_and(|press| press.held.is_some()) {
            // The tool gets the press when it is let go in the window. It uses the tool of a held key already.
            crate::shortcuts::note_tool_use(&mut app);
        } else if sampler || !intercepted {
            super::context_widget::landed(&mut app, &self.ctx, self.view);
            app.session.set_press_shown(shown);
            dispatch(&mut app, &ev, self.view);
            app.session.set_press_shown(None);
            // An Alt-press that sizes the brush, and a press a running script refused, began no stroke.
            app.canvas.brush_press = app.session.tool_wants_ticks() && !app.session.script_running();
        }
        if let Some(pick) = tabs_pick {
            pick.apply_if_shown(&mut app);
        }
        if intercepted {
            // An armed pick takes this press whole, as does the one of the pass that ended a stale pick: no drag or
            // release follows, and it is not a click of a run.
            app.ui.trace_pick_clicks = pointer.clicks;
            app.session.forget_tool_press();
            return ToolAction::Done;
        }
        drop(app);
        // The value box's keys after the press reach it now. A press the tool did not get above opens no value box, and
        // the keys after it are dropped when the pass ends.
        if pointer.button == craft::behavior::PointerButton::Primary {
            self.value_delivered(super::value_box::ValueKey::Pointer { pressed: true });
        }
        ToolAction::Claimed
    }

    fn drag(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) {
        if self.app().ui.screen_mode == 3 {
            // A drag in Presentation Mode is no click.
            self.app().canvas.last_drag = Some((pointer.pos, pointer_event(PointerKind::Drag, pointer, cx)));
            return;
        }
        self.note_pattern_move(cx);
        // Art carried off the canvas waits where it last moved; back on the canvas the move goes on.
        let covered = self.covered(pointer);
        if !self.samples.borrow().is_empty()
            && (covered || !cx.rect.contains(pointer.pos))
            && super::drops::carried(&self.app(), cx, pointer, covered).is_some()
        {
            // A carry records the source's revision: the moves kept in this pass are applied first.
            self.send_samples();
        }
        let carried = super::drops::carry_out(&mut self.app(), cx, pointer, covered);
        if !carried {
            // The moves of the pass that releases the press came before its release, with the keys held then.
            let ev = self.keeping_copy(self.at_release(pointer, pointer_event(PointerKind::Drag, pointer, cx)));
            self.send_sample(ev);
            self.app().canvas.last_drag = Some((pointer.pos, ev));
        }
        self.carrying.set(carried);
    }

    fn release(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) {
        let mut app = self.app();
        if app.ui.screen_mode == 3 {
            // Presentation Mode: a click steps to the next artboard, a drag does nothing; a modal blocks it. A press
            // that becomes a touch gesture is cancelled, so a tap of two fingers steps nowhere.
            if app.canvas.last_drag.take().is_none() && !app.any_dialog_open() {
                crate::shortcuts::presentation_step(&mut app, true);
            }
            return;
        }
        drop(app);
        // The press ends where it went up, with the keys held at its release.
        let mut up = self.keeping_copy(self.at_release(pointer, pointer_event(PointerKind::Up, pointer, cx)));
        let covered = self.covered(pointer);
        let screen_press = self.app().canvas.screen_press.take();
        if let Some(press) = screen_press {
            press.let_go(&mut self.app(), &self.ctx, pointer.pos);
        }
        let given_up = self.gives_up_move(&mut up, pointer, cx, covered);
        if given_up {
            // The art goes to the drop target, or nowhere off the canvas: the move is given up where it started.
            self.send_samples();
            let _ = self.app().session.cancel_interaction();
        }
        self.app().canvas.grab = None;
        // When the pointer moved or the keys changed since the drag's last move, the tool gets a move where the press went
        // up first, as it does while held: the last move of the release's pass still sizes the shape, and Shift pressed in
        // that pass still draws a square. A move that was given up gets none.
        let last = self.app().canvas.last_drag.map(|(_, ev)| ev);
        if !given_up && last.is_some_and(|last| (last.pos, last.mods, last.backquote) != (up.pos, up.mods, up.backquote)) {
            self.send_sample(PointerEvent { kind: PointerKind::Drag, ..up });
        }
        // The release goes to the session after the samples of its pass, which preview the stroke once before it.
        self.send_sample(up);
        self.send_samples();
        // The Puppet tool drops its stale idle turn ring when a drag ends at a different point.
        // Ask for a new hover only if the release is available to this canvas.
        if pointer.button == craft::behavior::PointerButton::Primary && !given_up && !covered && cx.rect.contains(pointer.pos) {
            let mut app = self.app();
            if app.session.tool_id() == "puppetWarp" && app.session.tool_wants_rehover() {
                app.canvas.tool_hover = ToolHover::Pending;
                self.ctx.request_repaint();
            }
        }
        // The value box's keys after the release reach it now, before this pass's Enter or Escape.
        if pointer.button == craft::behavior::PointerButton::Primary {
            self.value_delivered(super::value_box::ValueKey::Pointer { pressed: false });
        }
        if self.app().canvas.last_drag.is_some() {
            // A press that dragged is no click, and the framework counts presses: the next press starts a new run.
            self.app().ui.trace_pick_clicks = pointer.clicks;
            return;
        }
        let clicks = run_clicks(&mut self.app(), pointer.clicks);
        let follow = match clicks {
            2 => PointerKind::DoubleClick,
            3 => PointerKind::TripleClick,
            _ => return,
        };
        let before = self.app().session.tool_id();
        dispatch(&mut self.app(), &PointerEvent { kind: follow, ..up }, self.view);
        // A double click on type switched a selection tool to the Type tool: the caret goes where the type was
        // clicked, so typing edits it at once, on a port of the type too.
        let switched = follow == PointerKind::DoubleClick && before != "type" && self.app().session.tool_id() == "type";
        if switched {
            self.app().session.set_tool_option("prevTool", &json!(before));
            self.app().session.set_tool_option("editAtPress", &json!(true));
            for kind in [PointerKind::Down, PointerKind::Up] {
                // Without Cmd, so the Type tool takes the click instead of lending a selection tool.
                let mut ev = pointer_event(kind, pointer, cx);
                ev.mods.cmd = false;
                dispatch(&mut self.app(), &ev, self.view);
            }
        }
    }

    fn hover(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) {
        self.send_samples();
        let mut app = self.app();
        // Presentation Mode shows no guides of a plug-in's tool ([`run`]).
        if app.ui.screen_mode == 3 && plugin_tool(&app) {
            return;
        }
        if hover_withheld(&app, &self.ctx) {
            app.canvas.tool_hover = ToolHover::Pending;
            // No code of the plug-in runs while a button is held.
            if self.ctx.input(|i| i.pointer.any_down()) {
                app.session.tool_press_elsewhere();
            } else {
                app.session.tool_hover_ended(self.view);
            }
            self.ctx.request_repaint();
            return;
        }
        app.canvas.tool_hover = ToolHover::picked(self.view, &app.session, tool_mods(pointer.mods, cx.held(Key::Space)));
        drop(app);
        self.send(PointerKind::Move, pointer, cx);
    }

    fn cancel(&mut self, reason: CancelReason, cx: &mut ToolContext<'_>) {
        self.send_samples();
        let mut app = self.app();
        if app.ui.screen_mode == 3 {
            // The tool had no press of Presentation Mode's.
            app.canvas.last_drag = None;
            return;
        }
        app.canvas.grab = None;
        app.canvas.screen_press = None;
        let view = self.view;
        let mods = tool_mods(cx.mods, cx.held(Key::Space));
        let r = if reason == CancelReason::Escape {
            app.canvas.escaped_press = true;
            app.session.forget_tool_press();
            app.session.tool_key(EngineKey::Escape, mods, view)
        } else {
            app.session.drop_tool_press(view).map(|()| vec![])
        };
        apply_requests(&mut app, r);
        drop(app);
        if reason == CancelReason::Escape {
            self.value_delivered(super::value_box::ValueKey::Host(egui::Key::Escape));
        }
    }

    fn claims(&self) -> ToolClaims {
        self.send_samples();
        let mut app = self.app();
        let view = self.view;
        let claim = |app: &mut VectorcraftApp, key: EngineKey| app.session.tool_claims_key(key, view);
        let curly = app.session.tool_claims_key_with(EngineKey::BracketLeft, Mods { shift: true, ..Mods::default() }, view);
        let (left, right, c) =
            (claim(&mut app, EngineKey::BracketLeft), claim(&mut app, EngineKey::BracketRight), claim(&mut app, EngineKey::Letter('c')));
        // shortcut: the sets are the combinations the tools have; a tool with another mix needs its own slice.
        let keys = match (left, right, curly, c) {
            (true, true, true, true) => BRACKETS_CURLY_C,
            // Presentation Mode only shows the document: its number keys edit nothing, nor do the Paintbrush's brackets,
            // which step the stroke weight.
            (true, true, true, false) if app.ui.screen_mode == 3 && app.session.tool_id() == "paintbrush" => &[],
            (true, true, true, false) if app.ui.screen_mode == 3 => BRACKETS_CURLY,
            // The Paintbrush's number keys set a Bristle brush's paint opacity; no plane has the 0.
            (true, true, true, false) if claim(&mut app, EngineKey::Digit(0)) => BRACKETS_CURLY_DIGITS,
            (true, true, true, false) if claim(&mut app, EngineKey::Digit(1)) => BRACKETS_CURLY_PLANES,
            (true, true, true, false) => BRACKETS_CURLY,
            (true, true, false, true) => BRACKETS_C,
            (true, true, false, false) => BRACKETS,
            (false, true, ..) => CLOSE_BRACKET,
            _ if app.ui.screen_mode == 3 && claim(&mut app, EngineKey::Digit(1)) => &[],
            _ if claim(&mut app, EngineKey::Digit(0)) => DIGITS,
            _ if claim(&mut app, EngineKey::Digit(1)) => PLANES,
            _ if claim(&mut app, EngineKey::Tab) => TAB,
            _ if claim(&mut app, EngineKey::Home) => HOME_END,
            // The Extend Path tool's E cycles its shape with no drag running too.
            _ if claim(&mut app, EngineKey::Letter('e')) => LETTER_E,
            _ => &[],
        };
        let mut claims = ToolClaims::NONE.keys(keys);
        // While a gesture runs the plain keys are the tool's: no single-key shortcut runs then.
        if busy_tool(&app) {
            claims = claims.keyboard();
        }
        if claim(&mut app, EngineKey::Delete) {
            claims = claims.deletes();
        }
        if claim(&mut app, EngineKey::Left) || claim(&mut app, EngineKey::Up) || claim(&mut app, EngineKey::Down) {
            claims = claims.nudges();
        }
        // A lone Alt while the canvas has the keys is the tools' modifier let go without a click: the canvas takes it,
        // so it does not give the menu bar the keys and the next tool letter still chooses its tool. F10 still reaches
        // the bar, and with General › Alt Key Selects the Menu Bar on, so does Alt with a letter, while a lone Alt in a
        // field or the bar keeps the framework's rule.
        if canvas_has_keys(&app, self.canvas) || claim(&mut app, EngineKey::AltTap) {
            claims = claims.alt_tap();
        }
        claims
    }

    fn key(&mut self, key: &ToolKey, cx: &mut ToolContext<'_>) -> bool {
        self.send_samples();
        let space = cx.held(Key::Space);
        let held = tool_mods(cx.mods, space);
        // The value box got its characters, Backspace and Tab from this pass's keys in their order
        // ([`super::value_box::feed`]). A key it left does what it does without the box.
        let value_box = self.app().session.tool_value_box_open();
        let taken = (|| match key {
            ToolKey::Delete { .. } if value_box => true,
            ToolKey::Kept(chord) if value_box => match engine_key(*chord) {
                Some((EngineKey::Letter(c), _)) if !self.typed.contains(c) => self.again(*chord),
                _ => true,
            },
            ToolKey::Nudge { direction, mods, held: with, .. } => {
                run_arrow(&mut self.app(), *direction, *mods, with.contains(&Key::Backtick), space, self.view);
                true
            }
            ToolKey::Delete { forward, .. } => self.send_key(if *forward { EngineKey::Delete } else { EngineKey::Backspace }, held),
            ToolKey::Submit => {
                // In Presentation Mode Enter opens no dialog: the tool takes none.
                let presenting = self.app().ui.screen_mode == 3;
                if !presenting && self.place_rearrange() {
                    return true;
                }
                !presenting && (self.send_key(EngineKey::Enter, held) || self.enter(held))
            }
            ToolKey::Cancel => {
                // In Presentation Mode Escape leaves the mode, and an open popup whose field gave up the focus closes: the
                // tool takes none.
                if self.app().ui.screen_mode == 3 || self.app().dialog_has_keys() {
                    return false;
                }
                // Escape drops Rearrange waiting for its click.
                let mut app = self.app();
                if crate::dialogs::rearrange_artboards::refresh_placement(&mut app) {
                    crate::dialogs::rearrange_artboards::cancel_placement(&mut app);
                    return true;
                }
                // And ends Compare Fonts, or closes the Context widget.
                if super::font_comparison::cancel(&mut app) || super::context_widget::close(&mut app) {
                    return true;
                }
                drop(app);
                let ends = self.app().session.tool_ends_on_escape(self.view);
                if self.send_key(EngineKey::Escape, held) {
                    return true;
                }
                // What Escape ends (a loop, a path being drawn, a running gesture) gets it whether or not the tool
                // claims it.
                let mut app = self.app();
                if !ends && !app.session.tool_busy() {
                    return false;
                }
                let r = app.session.tool_key(EngineKey::Escape, held, self.view);
                apply_requests(&mut app, r);
                true
            }
            ToolKey::Kept(chord) => {
                // A busy tool receives plain arrows as kept chords, without the nudge's held-key list.
                if self.app().session.tool_id() == vectorcraft_tools::quickpen::ID
                    && matches!(chord.key, Key::Up | Key::Down)
                    && cx.held(Key::Backtick)
                {
                    return true;
                }
                engine_key(*chord).is_some_and(|(k, shift)| {
                    // The canvas keeps a number key only plain, or for a gesture. With no gesture to constrain, or none
                    // left, it goes plain: Cmd pressed later in the frame does not take it from the tool.
                    let plain = matches!(k, EngineKey::Digit(_)) && !busy_tool(&self.app());
                    let mods = if plain { Mods::default() } else { Mods { shift, ..held } };
                    self.send_key(k, mods) || self.busy_key(k)
                }) || self.again(*chord)
            }
            ToolKey::AltTap => self.send_key(EngineKey::AltTap, held),
            _ => false,
        })();
        match key {
            ToolKey::Submit => self.value_delivered(super::value_box::ValueKey::Host(egui::Key::Enter)),
            ToolKey::Cancel => self.value_delivered(super::value_box::ValueKey::Host(egui::Key::Escape)),
            _ => {}
        }
        taken
    }

    fn paint(&self, _draw: &craft::ui::primitives::Draw<'_>, _cx: &ToolContext<'_>) {
        // The document's overlays are shown by `overlays::show` after the host, in one list.
    }

    /// While the view moves under the pointer, the cursor the tool last gave for the same tool and keys stays: asking
    /// the tool again would hit-test the art under the pointer in every frame of a pan or zoom (#2452).
    fn cursor(&self, cx: &ToolContext<'_>) -> Cursor {
        self.send_samples();
        let Some(space) = cx.space() else { return tool_cursor(vectorcraft_tools::Cursor::Arrow) };
        let at = cx.pointer.map_or(Point::ZERO, |p| space.view.to_doc(p.pos));
        let mods = tool_mods(cx.mods, cx.held(Key::Space));
        let mut app = self.app();
        let wait =
            super::cursor::hover_wait(&mut app.canvas.view_moved, super::ViewKey::of(&space.view), craft::ui::runtime::frame::clock(&self.ctx));
        let id = app.session.tool_id();
        let kept = app.canvas.hover_cursor.filter(|&(was, with, _)| wait.is_some() && (was, with) == (id, mods)).map(|(.., c)| c);
        let c = match kept {
            Some(c) => c,
            None => {
                #[cfg(test)]
                CURSOR_ASKS.with(|n| n.set(n.get() + 1));
                let c = app.session.cursor(at, mods, self.view);
                app.canvas.hover_cursor = Some((id, mods, c));
                c
            }
        };
        // Once the view has been still long enough, the next pass asks the tool again.
        if let Some(secs) = wait {
            self.ctx.request_repaint_after_secs(secs as f32);
        }
        // A tool with a brush tip shows the tip round the pointer, one cursor with its center marked.
        if crate::cursors::takes_tip(c, cx.precise())
            && pointer_shows_tip(&app, &self.ctx)
            && let Some(ring) = app.session.tool_pointer_ring(self.view)
        {
            return crate::cursors::tip_cursor(c, ring, cx, &space.view);
        }
        // PLAN: assumed the engine's own precise step is dropped (canvas-w25); the canvas's Caps Lock/preference state arrives as `cx.precise()`.
        tool_cursor(if cx.precise() { c.precise() } else { c })
    }

    fn takes_every_move(&self) -> bool {
        let app = self.app();
        app.session.tool_wants_samples()
            || app.session.active().is_some_and(|st| st.interaction.as_ref().is_some_and(|i| i.label == "Move" || i.label == "Copy"))
    }

    fn autoscrolls(&self) -> bool {
        // Sampled freehand tools trace the pointer on the artwork. Scrolling
        // under a held pen would extend the stroke without another sample.
        // A press that can end on the desktop leaves the view where it is.
        if self.carrying.get() || self.view_only() {
            return false;
        }
        let app = self.app();
        !app.session.tool_wants_samples() && app.canvas.screen_press.is_none()
    }

    fn view_only(&self) -> bool {
        VIEW_TOOLS.contains(&self.app().session.tool_id())
    }

    fn command_form(&self) -> ToolPath {
        if self.app().session.tool_wants_samples() {
            ToolPath::Freehand("It follows the pointer; the Object and Path commands make the same shapes by number.")
        } else {
            ToolPath::Command("the Object and Path commands")
        }
    }
}

fn has_canvas_keys(ctx: &egui::Context, canvas: egui::Id) -> bool {
    ctx.memory(|m| m.focused()).is_none_or(|id| id == canvas) && !craft::ui::menu::bar::is_focused(ctx) && !craft::ui::menu::bar::is_open(ctx)
}

/// Whether the canvas `canvas` has the keys: nothing has the focus or the canvas itself has it (after a click on it),
/// and the menu bar is neither focused nor open.
pub(crate) fn canvas_has_keys(app: &VectorcraftApp, canvas: egui::Id) -> bool {
    app.ui_ctx.as_ref().is_some_and(|ctx| has_canvas_keys(ctx, canvas))
}

/// An arrow key the canvas took and the tool left. An arrow an application command is bound to runs it, as
/// production's keymap ran it first: the canvas takes every arrow, so no shortcut runs it otherwise. One it leaves
/// moves the selection, with Backtick held (`patterns_only`) only its pattern paint. A panel's own arrows (a page
/// preview's) are not the canvas's.
fn canvas_arrow(app: &mut VectorcraftApp, direction: egui::Vec2, mods: craft::keymap::Mods, arrow: Key, patterns_only: bool) {
    if !fire_arrow_shortcut(app, mods, arrow) {
        crate::shortcuts::nudge(app, direction, mods, patterns_only);
    }
}

/// An arrow pressed in a window that has no canvas and leaves the key to it: what the canvas does with it, in the
/// current view.
pub(crate) fn window_arrow(app: &mut VectorcraftApp, direction: egui::Vec2, mods: craft::keymap::Mods, patterns_only: bool) {
    let view = app.view_info();
    run_arrow(app, direction, mods, patterns_only, false, view);
}

/// An arrow key of the canvas: the tool takes it when it claims it or while its gesture runs, else it is
/// [`canvas_arrow`]'s. With Quick Pen, an application command bound to Up or Down runs before the tool sees the key, and
/// Backtick (`patterns_only`) keeps the key from the tool. With no gesture running, Direct Selection and Shared Points
/// take no arrow with Backtick held, and no tool takes one in Presentation Mode. `space`: Space is held.
fn run_arrow(app: &mut VectorcraftApp, direction: egui::Vec2, mods: craft::keymap::Mods, patterns_only: bool, space: bool, view: ViewInfo) {
    let (key, arrow) = arrow_key(direction);
    let quick_pen_vertical = matches!(key, EngineKey::Up | EngineKey::Down) && app.session.tool_id() == vectorcraft_tools::quickpen::ID;
    if quick_pen_vertical && fire_arrow_shortcut(app, mods, arrow) {
        return;
    }
    if quick_pen_vertical && patterns_only {
        if !take_busy_key(app, key, view) {
            crate::shortcuts::nudge(app, direction, mods, true);
        }
        return;
    }
    let nudges_patterns = patterns_only && matches!(app.session.tool_id(), "directSelection" | vectorcraft_tools::shared::ID);
    let passes_idle_tool = (nudges_patterns || app.ui.screen_mode == 3) && !busy_tool(app);
    if passes_idle_tool || !take_key(app, key, tool_mods(mods, space), view) && !take_busy_key(app, key, view) {
        canvas_arrow(app, direction, mods, arrow, patterns_only);
    }
}

/// `busy_key` of the canvas, in `view`: gives an arrow or a digit to a tool whose gesture runs; whether it did.
fn take_busy_key(app: &mut VectorcraftApp, key: EngineKey, view: ViewInfo) -> bool {
    if !busy_tool(app) || !matches!(key, EngineKey::Left | EngineKey::Right | EngineKey::Up | EngineKey::Down | EngineKey::Digit(_)) {
        return false;
    }
    // Quick Pen claims the plain arrows it uses. A modified arrow must not be retried as a plain one.
    if app.session.tool_id() == vectorcraft_tools::quickpen::ID {
        return true;
    }
    let r = app.session.tool_key(key, Mods::default(), view);
    apply_requests(app, r);
    true
}

/// Gives the tool `key` when it claims it; whether it did.
fn take_key(app: &mut VectorcraftApp, key: EngineKey, mods: Mods, view: ViewInfo) -> bool {
    if !app.session.tool_claims_key_with(key, mods, view) {
        return false;
    }
    let r = app.session.tool_key(key, mods, view);
    if r.is_ok() {
        sync_artboard(app);
    }
    apply_requests(app, r);
    true
}

/// The arrow key that points the way of `direction`, as the engine and the keymap name it.
fn arrow_key(direction: egui::Vec2) -> (EngineKey, Key) {
    match (direction.x.abs() > direction.y.abs(), direction.x < 0.0, direction.y < 0.0) {
        (true, true, _) => (EngineKey::Left, Key::Left),
        (true, false, _) => (EngineKey::Right, Key::Right),
        (false, _, true) => (EngineKey::Up, Key::Up),
        (false, _, false) => (EngineKey::Down, Key::Down),
    }
}

/// Run the application's binding for a canvas arrow, if there is one.
fn fire_arrow_shortcut(app: &VectorcraftApp, mods: craft::keymap::Mods, arrow: Key) -> bool {
    let chord = Chord::new(mods, arrow);
    let ctx = app.ui_ctx.clone();
    let bound = ctx.as_ref().and_then(craft::ui::runtime::commands::keymap).and_then(|keymap| {
        let global = |command: &craft::keymap::CommandRef| {
            keymap.bindable(command).is_some_and(|def| keymap.scopes().kind(&def.scope) == craft::keymap::ScopeKind::Application)
        };
        match keymap.lookup_where(&chord, false, &craft::keymap::Active::NONE, &[], &global) {
            craft::keymap::Lookup::Run(command) => Some(command),
            // The key's own press fires the group's first tool, as here.
            craft::keymap::Lookup::Cycle(commands) => commands.into_iter().next(),
            _ => None,
        }
    });
    let Some((ctx, command)) = ctx.zip(bound) else { return false };
    craft::ui::runtime::commands::fire(&ctx, command, craft::ui::runtime::commands::FireSource::Key);
    true
}

/// The selected Rotate View tool: turns the view under a drag via [`ViewTurn`] (without the
/// framework's cursor-tracking angle readout or compass rose) and draws an angle guide
/// (straight-up reference line, rotated angle line, arc, and degree readout) while dragging.
/// Escape goes to the app, which first ends pattern editing, isolation mode or Global Edit and only
/// then resets the view (`shortcuts::escape_ends_one_thing`). An arrow key is kept for the app,
/// which runs it after the pass as it runs an arrow with the other tools ([`canvas_arrow`]). While
/// the canvas has the keys (the third field), a lone Alt is the canvas's, as with the other tools,
/// so it does not give the menu bar the keys.
#[derive(Clone, Debug, Default)]
pub(crate) struct RotateViewCanvasTool(
    craft::ui::canvas::RotateViewTool,
    Vec<(egui::Vec2, craft::keymap::Mods, Key, bool)>,
    bool,
    Option<(ViewTurn, CanvasView, f64, f64)>,
    bool,
    bool,
);

impl CanvasTool for RotateViewCanvasTool {
    fn each_pass(&mut self, cx: &mut ToolContext<'_>) {
        self.0.each_pass(cx);
    }

    fn press(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) -> ToolAction {
        self.3 = cx.space().map(|space| {
            let rot = space.view.rotation;
            (ViewTurn::begin(&space.view, pointer.pos), space.view, rot, if rot < 0.0 { -1.0 } else { 1.0 })
        });
        self.4 = false;
        ToolAction::Claimed
    }

    fn drag(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) {
        let Some((turn, start, current, last_sign)) = &mut self.3 else { return };
        self.4 = true;
        let mut view = *start;
        view.rotation = turn.drag(pointer.pos, pointer.mods.shift, start.flip_x);
        let mut norm = view.rotation.rem_euclid(360.0);
        if norm > 180.0 {
            norm -= 360.0;
        }
        if norm.abs() > 0.05 && (norm.abs() - 180.0).abs() > 0.05 {
            *last_sign = norm.signum();
        }
        *current = view.rotation;
        // A second press resets only this view on release, so its interim turns stay local too.
        if pointer.clicks >= 2 {
            cx.set_view(view);
        } else {
            cx.rotate_view(view);
        }
    }

    fn release(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) {
        self.5 = false;
        let Some((turn, start, _, _)) = self.3.take() else { return };
        let mut view = start;
        view.rotation = if pointer.clicks >= 2 { 0.0 } else { turn.drag(pointer.pos, pointer.mods.shift, start.flip_x) };
        if std::mem::take(&mut self.4) && pointer.clicks < 2 {
            cx.rotate_view(view);
        } else {
            cx.set_view(view);
        }
    }

    fn hover(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) {
        self.0.hover(pointer, cx);
    }

    fn cancel(&mut self, _reason: CancelReason, cx: &mut ToolContext<'_>) {
        self.5 = false;
        self.4 = false;
        if let Some((_, view, _, _)) = self.3.take() {
            cx.set_view(view);
        }
    }

    fn claims(&self) -> ToolClaims {
        if self.2 { self.0.claims().alt_tap() } else { self.0.claims() }
    }

    fn key(&mut self, key: &ToolKey, _cx: &mut ToolContext<'_>) -> bool {
        if self.5 {
            return false;
        }
        let ToolKey::Nudge { direction, mods, held, .. } = key else {
            return false;
        };
        let arrow = match (direction.x.abs() > direction.y.abs(), direction.x < 0.0, direction.y < 0.0) {
            (true, true, _) => Key::Left,
            (true, false, _) => Key::Right,
            (false, _, true) => Key::Up,
            (false, _, false) => Key::Down,
        };
        self.1.push((*direction, *mods, arrow, held.contains(&Key::Backtick)));
        true
    }

    fn paint(&self, draw: &craft::ui::primitives::Draw<'_>, cx: &ToolContext<'_>) {
        if let Some((_, _, angle, last_sign)) = self.3 {
            paint_rotate_angle_guide(draw, cx, angle, last_sign);
        }
    }

    fn cursor(&self, cx: &ToolContext<'_>) -> Cursor {
        self.0.cursor(cx)
    }

    fn autoscrolls(&self) -> bool {
        self.0.autoscrolls()
    }

    fn view_only(&self) -> bool {
        self.0.view_only()
    }

    fn command_form(&self) -> ToolPath {
        self.0.command_form()
    }
}

/// Returns the signed sweep angle in radians (`[-π, π]`) for the Rotate View angle guide,
/// preserving `last_sign` at an exact half-turn so the arc and label never jump sides at 180°.
fn rotate_guide_sweep(rotation: f64, last_sign: f64, flip_x: bool) -> f64 {
    let mut deg = rotation.rem_euclid(360.0);
    if deg > 180.0 {
        deg -= 360.0;
    } else if (deg - 180.0).abs() < 1e-6 && last_sign < 0.0 {
        deg = -180.0;
    }
    (if flip_x { -deg } else { deg }).to_radians()
}

/// Draws an angle guide while dragging with the Rotate View tool: a straight-up
/// reference line, a line showing the newly rotated angle, an arc between them, a small pivot dot,
/// and a pill showing the current rotation angle in degrees.
fn paint_rotate_angle_guide(draw: &craft::ui::primitives::Draw<'_>, cx: &ToolContext<'_>, rotation: f64, last_sign: f64) {
    let (Some(space), Some(style)) = (cx.space(), cx.style()) else { return };
    let view = &space.view;
    let center = view.rect.center();
    let swept = rotate_guide_sweep(rotation, last_sign, view.flip_x);
    let up = egui::Vec2::new(swept.sin() as f32, -swept.cos() as f32);
    if !up.is_finite() || up.length_sq() < f32::EPSILON || !center.is_finite() {
        return;
    }
    let up = up.normalized();
    let ref_up = egui::Vec2::new(0.0, -1.0);
    const LINE_LEN: f32 = 72.0;
    const ARC_RADIUS: f32 = 38.0;
    const PIVOT_RADIUS: f32 = 3.0;
    const ARC_STEPS: usize = 32;

    let white = style.color(style.tokens.color.overlay.marquee);
    let halo = DataColor::new(style.color(style.tokens.color.overlay.halo).egui().to_opaque());
    let rotated_color = style.color(style.tokens.color.data.red);

    // Connecting arc from straight-up (0°) to the rotated up direction.
    if swept.abs() > 0.5_f64.to_radians() {
        let steps = ((swept.abs() / std::f64::consts::PI) * ARC_STEPS as f64).ceil().max(6.0) as usize;
        let arc: Vec<egui::Pos2> = (0..=steps)
            .map(|i| {
                let a = swept * (i as f64 / steps as f64);
                center + egui::Vec2::new(a.sin() as f32, -a.cos() as f32) * ARC_RADIUS
            })
            .collect();
        let shape = PaintShape::Path(arc);
        draw.stroke(&shape, StrokeWidth::Medium, halo);
        draw.stroke(&shape, StrokeWidth::Thin, white);
    }

    // Reference line pointing straight up (0°).
    let ref_tip = center + ref_up * LINE_LEN;
    let ref_pts = [center, ref_tip];
    draw.stroke(&PaintShape::Path(ref_pts.to_vec()), StrokeWidth::Medium, halo);
    draw.dashed(&ref_pts, draw.dashes(), StrokeWidth::Thin, white);

    // Line showing the newly rotated angle.
    let rot_tip = center + up * LINE_LEN;
    let rot_shape = PaintShape::Path(vec![center, rot_tip]);
    draw.stroke(&rot_shape, StrokeWidth::Thick, halo);
    draw.stroke(&rot_shape, StrokeWidth::Medium, rotated_color);

    // Small center pivot dot.
    let pivot = PaintShape::Circle(center, PIVOT_RADIUS);
    draw.fill(&pivot, white);
    draw.stroke(&pivot, StrokeWidth::Thin, halo);

    // Rotation angle label placed opposite the swept side so neither line crosses it.
    let text = format_rotate_degrees(&cx.units(), rotation);
    let layout = draw.layout(&TextRun::new(text.as_str()).role(TypeRole::Caption).data_color(DataColor::new(egui::Color32::WHITE)), f32::INFINITY);
    let pad = egui::Vec2::new(6.0, 2.5);
    let size = layout.size() + 2.0 * pad;
    let label_pos = if swept >= 0.0 {
        egui::pos2(center.x - 12.0 - size.x, center.y - size.y * 0.5)
    } else {
        egui::pos2(center.x + 12.0, center.y - size.y * 0.5)
    };
    let pill = egui::Rect::from_min_size(label_pos, size);
    draw.data_fill(&PaintShape::Rect(pill, egui::CornerRadius::same(4)), DataColor::new(egui::Color32::from_black_alpha(200)));
    draw.galley(pill.min + pad, &layout);
}

/// Formats a rotation angle in degrees (`0°`, `45°`, `-12.5°` or `-12,5°`), respecting the
/// region's decimal separator and avoiding `-0°`.
fn format_rotate_degrees(units: &craft::ui::runtime::env::Units, deg: f64) -> String {
    let rounded = (deg * 10.0).round() / 10.0;
    let clean = if rounded.abs() < 0.05 { 0.0 } else { rounded };
    format!("{}°", units.number_ungrouped(clean, 0..=1))
}

/// Whether plain `Space` is currently bound to `MomentaryCommands::Hand`.
fn space_binds_hand(ctx: &egui::Context) -> bool {
    let Some(keymap) = craft::ui::runtime::commands::keymap(ctx) else {
        return true;
    };
    let hand = craft::keymap::CommandRef::from(MomentaryCommands::Hand);
    let chord = Chord::new(craft::keymap::Mods::NONE, Key::Space);
    matches!(keymap.lookup_where(&chord, false, &craft::keymap::Active::NONE, &[], &|c| c == &hand), craft::keymap::Lookup::Run(_))
}

/// Drains newly fired [`MomentaryCommands`] events while `MomentaryCommands::RotateView` is held
/// so releasing a key bound to Rotate View (Hold) ends the hold even when the custom angle-guide
/// host runs without `.momentary(&mut momentary)`.
fn reconcile_rotate_view_release(ui: &Ui, pass: &ToolPass, momentary: &mut Momentary) {
    if momentary.held() != Some(MomentaryCommands::RotateView) {
        return;
    }
    let env = craft::ui::runtime::env::Env::of(ui);
    while let Some((command, event)) = craft::ui::runtime::commands::take_around::<MomentaryCommands>(ui.ctx(), pass.id, env.view().command_chain()) {
        momentary.fired(command, event.phase);
    }
}

/// Whether momentary Rotate View (`Space+Shift` or dedicated `MomentaryCommands::RotateView`)
/// should run through [`RotateViewCanvasTool`] so every way of turning the view uses the same
/// angle guide. Latches the `Shift`-before-`Space` hold across frames until `Space` is released.
fn want_momentary_rotate(ui: &Ui, pass: &ToolPass, momentary: &mut Momentary, momentary_drag_active: bool) -> bool {
    if ToolHost::in_gesture(ui.ctx(), pass.id) {
        return momentary_drag_active;
    }
    reconcile_rotate_view_release(ui, pass, momentary);
    if crate::touch::finger_navigates_only() {
        return false;
    }
    if momentary.held() == Some(MomentaryCommands::RotateView) {
        return true;
    }
    let hold_id = pass.id.with("shift-space-rotate-hold");
    let space_down = ui.input(|i| i.key_down(egui::Key::Space));
    let was_held = ui.data(|d| d.get_temp::<bool>(hold_id)).unwrap_or(false);
    let (ui_mods, pass_mods) = (ui.input(|i| i.modifiers), pass.press.mods);
    let shift = ui_mods.shift || pass_mods.shift;
    let other = ui_mods.alt || ui_mods.command || ui_mods.ctrl || ui_mods.mac_cmd || pass_mods.alt || pass_mods.cmd || pass_mods.ctrl;
    let held = momentary.held() == Some(MomentaryCommands::Hand)
        || (has_canvas_keys(ui.ctx(), pass.id) && space_binds_hand(ui.ctx()) && (ui.input(|i| i.key_pressed(egui::Key::Space)) || was_held));
    ui.data_mut(|d| {
        if space_down && held {
            d.insert_temp(hold_id, true);
        } else {
            d.remove_temp::<bool>(hold_id);
        }
    });
    space_down && held && shift && !other
}

/// Runs the selected [`RotateViewCanvasTool`] directly without double-taking `app.canvas.rotate_view_tool`,
/// keeping momentary Rotate View (`Space+Shift` or `MomentaryCommands::RotateView`) on the angle guide.
fn host_run_rotate_selected(app: &mut VectorcraftApp, ui: &Ui, pass: &ToolPass, rotate: &mut RotateViewCanvasTool) -> ToolHostResponse {
    let options = crate::app::view::navigation(&app.session.prefs);
    let mut momentary = app.canvas.momentary.take().unwrap_or_else(|| Momentary::new(options).shift(MomentaryShift::RotateView));
    momentary.set_options(options);
    momentary.hand_selected(false);
    let in_gesture = ToolHost::in_gesture(ui.ctx(), pass.id);
    let use_custom_momentary = want_momentary_rotate(ui, pass, &mut momentary, rotate.5);
    let response = if use_custom_momentary {
        if !in_gesture {
            rotate.5 = true;
        }
        ToolHost::new().navigates(crate::touch::finger_navigates_only()).run(ui, pass, rotate)
    } else {
        if !in_gesture {
            rotate.5 = false;
        }
        ToolHost::new().momentary(&mut momentary).navigates(crate::touch::finger_navigates_only()).run(ui, pass, rotate)
    };
    app.canvas.momentary = Some(momentary);
    response
}

fn clear_unused_rotate_view(app: &mut VectorcraftApp, ui: &Ui, pass: &ToolPass) {
    let keep = ToolHost::in_gesture(ui.ctx(), pass.id) && app.canvas.rotate_view_tool.as_ref().is_some_and(|r| r.5);
    if !keep {
        app.canvas.rotate_view_tool = None;
    }
}

/// Runs the tool host on `tool` with the app's momentary set, which the app keeps across passes. A finger, once a pen
/// has been seen, only navigates (palm rejection).
fn host_run(app: &mut VectorcraftApp, ui: &Ui, pass: &ToolPass, tool: &mut dyn CanvasTool) -> ToolHostResponse {
    let options = crate::app::view::navigation(&app.session.prefs);
    let mut momentary = app.canvas.momentary.take().unwrap_or_else(|| Momentary::new(options).shift(MomentaryShift::RotateView));
    momentary.set_options(options);
    momentary.hand_selected(app.session.tool_id() == "hand");
    let in_gesture = ToolHost::in_gesture(ui.ctx(), pass.id);
    let momentary_active = app.canvas.rotate_view_tool.as_ref().is_some_and(|r| r.5);
    let response = if want_momentary_rotate(ui, pass, &mut momentary, momentary_active) {
        let mut rotate = app.canvas.rotate_view_tool.take().unwrap_or_default();
        rotate.2 = canvas_has_keys(app, pass.id);
        if !in_gesture {
            rotate.5 = true;
        }
        let response = ToolHost::new().navigates(crate::touch::finger_navigates_only()).run(ui, pass, &mut rotate);
        app.canvas.rotate_view_tool = Some(rotate);
        response
    } else {
        ToolHost::new().momentary(&mut momentary).navigates(crate::touch::finger_navigates_only()).run(ui, pass, tool)
    };
    app.canvas.momentary = Some(momentary);
    response
}

fn sample_for_picker(app: &mut VectorcraftApp, ui: &Ui, pass: &ToolPass, id: craft::ui::dialog::DialogId) -> ToolHostResponse {
    // The tool host gives the accepted points in order. Only the last sample in a pass reaches the picker.
    let mut at = None;
    let response = {
        let mut dropper = DropperTool::new(|[x, y]| {
            at = Some(Point::new(x, y));
            None
        });
        host_run(app, ui, pass, &mut dropper)
    };
    if color_picker::canvas_request(app, id).is_some()
        && let (Some(at), Some(view)) = (at, pass.space.map(|s| s.view))
        && let Some(color) = super::raster::sample_color(app, ui, &view, at)
    {
        color_picker::answer_canvas_pick(app, id, color);
        ui.ctx().request_repaint();
    }
    response
}

/// Runs the eyedropper of the active color field: it samples while the button is held, and turns off at the release or
/// when the gesture is canceled.
fn sample_for_field(app: &mut VectorcraftApp, ui: &Ui, pass: &ToolPass) -> ToolHostResponse {
    let mut at = None;
    let (response, canceled) = {
        let mut dropper = DropperTool::new(|[x, y]| {
            at = Some(Point::new(x, y));
            None
        });
        let response = host_run(app, ui, pass, &mut dropper);
        (response, dropper.cancelled())
    };
    let released = ui.input(|i| {
        i.events.iter().rev().find_map(|event| match event {
            egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, .. } => Some(*pos),
            _ => None,
        })
    });
    let outside = released.is_some_and(|pos| crate::screen_color::outside_window(ui.ctx(), pos));
    if let (Some(at), Some(view), false) = (at, pass.space.map(|s| s.view), outside)
        && let Some(color) = super::raster::sample_color(app, ui, &view, at)
    {
        color_fields::sampled_on_canvas(app, at, color);
    }
    if canceled {
        color_fields::stop_sampling(app);
    } else if at.is_some()
        && let Some(pos) = released
    {
        color_fields::sample_released(app, ui.ctx(), pos);
    }
    response
}

/// Runs the eyedropper of the open Color Picker or of the active color field; `None` when neither samples this canvas.
fn sample_color(app: &mut VectorcraftApp, ui: &Ui, pass: &ToolPass) -> Option<ToolHostResponse> {
    if let Some(id) = color_picker::canvas_picker(app, pass.id) {
        return Some(sample_for_picker(app, ui, pass, id));
    }
    color_fields::sampling(app).then(|| sample_for_field(app, ui, pass))
}

/// Gives the active color field the input of this canvas's window, and the canvas as a place to sample.
fn follow_color_field(app: &mut VectorcraftApp, ui: &Ui, pass: &ToolPass) {
    color_fields::follow_window(app, ui.ctx());
    if let Some(space) = pass.space.filter(|_| color_fields::sampling(app)) {
        color_fields::note_area(app, ui, color_fields::AreaOf::Canvas(pass.id), space.view.rect.intersect(ui.clip_rect()));
    }
}

/// Tells the tool that the pointer left the canvas. No code of a plug-in runs while a button is held.
fn end_tool_hover(app: &mut VectorcraftApp, view: ViewInfo, button_down: bool) {
    if button_down && plugin_tool(app) {
        app.session.tool_press_elsewhere();
    } else {
        app.session.tool_hover_ended(view);
    }
}

/// Takes the pointer and keys through the host, updates the view and finds the document point under the pointer.
/// The returned view info is for painting overlays after the canvas has settled its transform.
pub(super) fn run(app: &mut VectorcraftApp, ui: &mut Ui, pass: &ToolPass) -> (ToolHostResponse, Option<ViewInfo>) {
    if crate::dialogs::three_d::gizmo_shown(app) {
        // The 3D dialog's gizmo owns the pointer.
        app.canvas.tool_hover = ToolHover::None;
        return (ToolHostResponse::default(), None);
    }
    follow_color_field(app, ui, pass);
    // Once a frame, before its press, which then uses the new tool; a held press (its grab) waits for the frame after
    // the release, and a pointer over another window for the pointer to come in.
    if ui.ctx().current_pass_index() == 0
        && app.canvas.grab.is_none()
        && !ToolHost::in_gesture(ui.ctx(), pass.id)
        && ui.input(|i| i.pointer.has_pointer())
        && crate::stylus::sync_eraser_tool(app)
    {
        // Before the press, which holds what the host was told about the pen until its release.
        crate::stylus::sync_pen_use(app);
    }
    // A press on the canvas that a view tool takes (a middle-button pan, a held Space's Hand) counts as a press
    // elsewhere for the clicks the tool's double-click or triple-click compares.
    let over = |at: Option<egui::Pos2>| at.zip(pass.space).is_some_and(|(at, space)| space.view.rect.contains(at));
    let held = view_tool_held(app);
    let view_press = ui.input(|i| {
        let pressed = i.pointer.button_pressed(egui::PointerButton::Middle) || held && i.pointer.primary_pressed();
        pressed && over(i.pointer.press_origin())
    });
    if ui.ctx().current_pass_index() == 0 && view_press {
        app.session.tool_press_elsewhere();
    }
    // A press on the canvas, and a key while the canvas or nothing has the focus, change what the menus show only through
    // the document, the tool or a command, which the menus' state key reads, so the key leaves them out
    // (`menus::model::last_press`). While the tool edits text, a press on the canvas can move the caret, so the menus check what it changed.
    let input_pass = crate::menus::model::input_pass(ui.ctx());
    let presses = ui.input(|i| {
        i.events
            .iter()
            .filter_map(|event| match event {
                egui::Event::PointerButton { pos, button, pressed, .. } => Some((*pos, *button, *pressed)),
                _ => None,
            })
            .collect::<Vec<_>>()
    });
    let on_canvas = |at| over(Some(at)) && ui.ctx().layer_id_at(at) == Some(ui.layer_id());
    if !presses.is_empty() && presses.iter().all(|&(at, _, _)| on_canvas(at)) {
        app.canvas.pressed_at = Some(input_pass);
    }
    let canvas_presses =
        presses.iter().filter(|&&(at, _, pressed)| pressed && on_canvas(at)).fold(0_u8, |mask, &(_, button, _)| mask | (1_u8 << (button as usize)));
    if canvas_presses != 0 {
        app.canvas.pointer_presses_at = Some((input_pass, canvas_presses));
    }
    if ui.ctx().memory(|m| m.focused()).is_none_or(|id| id == pass.id) {
        app.canvas.keys_at = Some(input_pass);
    }
    let view_info = app.view_info();
    let mut picked = ToolHostResponse::default();
    let mut rehover = None;
    let mut response = if let Some(sampled) = sample_color(app, ui, pass) {
        sampled
    } else if crate::dialogs::recolor::edit_tab::with_theme_pick(app, |app, tool| picked = host_run(app, ui, pass, tool))
        || crate::panels::retype::scan::run_on_canvas(app, |app, tool| picked = host_run(app, ui, pass, tool))
    {
        picked
    } else if VIEW_TOOLS.contains(&app.session.tool_id()) && app.ui.screen_mode != 3 && app.ui.rearrange_placement.is_none() {
        let options = crate::app::view::navigation(&app.session.prefs);
        let response = match app.session.tool_id() {
            "zoom" => {
                app.canvas.hand = None;
                clear_unused_rotate_view(app, ui, pass);
                let mut zoom = app.canvas.zoom_tool.take().unwrap_or_else(|| craft::ui::canvas::ZoomTool::new(options));
                zoom.options = options;
                let response = host_run(app, ui, pass, &mut zoom);
                app.canvas.zoom_tool = Some(zoom);
                response
            }
            "rotateView" => {
                app.canvas.hand = None;
                app.canvas.zoom_tool = None;
                let mut rotate = app.canvas.rotate_view_tool.take().unwrap_or_default();
                rotate.2 = canvas_has_keys(app, pass.id);
                let response = host_run_rotate_selected(app, ui, pass, &mut rotate);
                for (direction, mods, arrow, patterns_only) in std::mem::take(&mut rotate.1) {
                    canvas_arrow(app, direction, mods, arrow, patterns_only);
                }
                app.canvas.rotate_view_tool = Some(rotate);
                response
            }
            _ => {
                app.canvas.zoom_tool = None;
                clear_unused_rotate_view(app, ui, pass);
                let mut hand = app.canvas.hand.take().unwrap_or_else(|| craft::ui::canvas::HandTool::new(options));
                hand.options = options;
                let response = host_run(app, ui, pass, &mut hand);
                app.canvas.hand = Some(hand);
                response
            }
        };
        if response.gesture.is_some() && !view_tool_held(app) && ui.input(|i| i.pointer.primary_down() || i.pointer.primary_pressed()) {
            crate::shortcuts::note_tool_use(app);
        }
        response
    } else {
        app.canvas.hand = None;
        app.canvas.zoom_tool = None;
        clear_unused_rotate_view(app, ui, pass);
        let mut tool = SessionTool::new(app, view_info, ui, pass.id);
        let response = host_run_session(&mut tool, ui, pass);
        rehover = tool.rehover.take();
        tool.send_samples();
        drop(tool);
        work_held_brush(app, ui, pass, view_info, rehover);
        // Keep undelivered keys only while the host holds the press.
        let has_keys = canvas_has_keys(app, pass.id);
        if !has_keys || !app.session.tool_value_box_open() || app.canvas.grab.is_none() || !ToolHost::in_gesture(ui.ctx(), pass.id) {
            app.canvas.value_keys.clear();
        }
        response
    };
    drop_lost_press(app, ui, pass);
    // The framework ends a press at Escape; the engine's tool still takes the release that ends it.
    if app.canvas.escaped_press && !ui.input(|i| i.pointer.primary_down()) {
        app.canvas.escaped_press = false;
        dispatch(
            app,
            &PointerEvent { kind: PointerKind::Up, pos: Point::ZERO, mods: Mods::default(), backquote: false, pressure: 1.0, pen: None },
            view_info,
        );
    }
    if app.session.tool_waiting() {
        let r = app.session.tool_poll(view_info, false);
        apply_requests(app, r);
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
    }
    pan_with_space(app, ui, pass, &mut response);
    let mut view = response.view.or(pass.view).or_else(|| pass.space.map(|s| s.view));
    let mut scrolled = false;
    if let (Some(v), Some(step)) = (view.as_mut(), response.scroll)
        && Autoscroll::scroll_in(v, step, super::infinite_bounds(app.canvas_of(None)).unwrap_or_else(|| super::document_bounds(app.content_bounds())))
            .is_some()
    {
        ui.ctx().request_repaint();
        // The body takes the reply's view as the one the canvas showed.
        response.view = Some(*v);
        scrolled = true;
    }
    let scaling = app.ui_scaling();
    if let (Some(v), Some(view)) = (app.view_mut(), view.as_ref()) {
        v.set_canvas(view, scaling);
    }
    // The view scrolled under the held pointer: the drag goes on where the pointer now is in the document.
    if let (true, Some(view), Some((at, mut ev))) = (scrolled && app.session.in_interaction(), view, app.canvas.last_drag) {
        ev.pos = view.to_doc(at);
        let info = app.view_info();
        dispatch(app, &ev, info);
    }
    // The press phase says whether the canvas has the pointer: a dialog, floating panel or menu over it hides the
    // document point, and a drag that began on the canvas keeps its own phase over them.
    let was_over = app.hover_doc.is_some();
    let pointer = ui.input(|i| i.pointer.hover_pos());
    app.hover_doc = match (pass.press.phase, view) {
        (PressPhase::Idle, _) | (_, None) => None,
        (_, Some(view)) => pointer.map(|p| view.to_doc(p)),
    };
    // Clear plug-in guides before a pointer leave can send hoverEnd.
    if app.ui.screen_mode == 3 && plugin_tool(app) {
        app.session.tool_press_elsewhere();
        if app.canvas.tool_hover != ToolHover::None {
            app.canvas.tool_hover = ToolHover::Pending;
        }
    }
    let free = app.canvas.grab.is_none() && !ToolHost::in_gesture(ui.ctx(), pass.id);
    if app.hover_doc.is_none() || !pointer.zip(view).is_some_and(|(at, view)| view.rect.contains(at)) {
        app.canvas.tool_hover = ToolHover::None;
        if was_over && app.hover_doc.is_none() && free {
            end_tool_hover(app, view_info, ui.input(|i| i.pointer.any_down()));
            ui.ctx().request_repaint();
        }
    } else if let Some(view) = view {
        let settled = app.view_info();
        let picked = ToolHover::picked(settled, &app.session, super::held_mods(ui.ctx()));
        if app.canvas.tool_hover != picked {
            app.canvas.tool_hover = ToolHover::Pending;
        }
        if let (ToolHover::Pending, Some(ev), PressPhase::Hover) = (app.canvas.tool_hover, rehover, pass.press.phase)
            && free
            && !app.session.pointer_held()
            && !ui.input(|i| i.pointer.any_down())
            && app.ui.screen_mode != 3
            && !hover_withheld(app, ui.ctx())
        {
            // Wait for a still view before hit-testing again (#2452). If this pass moved the view, the host's
            // sample needs the next pass's tool context.
            let now = craft::ui::runtime::frame::clock(ui.ctx());
            if let Some(secs) = super::cursor::hover_wait(&mut app.canvas.view_moved, super::ViewKey::of(&view), now) {
                ui.ctx().request_repaint_after_secs(secs as f32);
            } else if view_info.screen == settled.screen {
                app.canvas.tool_hover = picked;
                dispatch(app, &ev, settled);
            } else {
                ui.ctx().request_repaint();
            }
        }
    }
    // Rearrange waiting for its click: dropped with its document or tool, and from the next pass Enter places it.
    if crate::dialogs::rearrange_artboards::refresh_placement(app) {
        crate::dialogs::rearrange_artboards::arm(app);
    }
    (response, pass.space.map(|_| view_info))
}

/// The most time one pass counts as held, in seconds: a frame that stalls adds no more than this.
pub(crate) const MAX_HELD_SECS: f64 = 0.25;

/// How far from where it came to rest the pointer still rests, in screen points: the Liquify tools take a longer move as
/// a new point of the stroke.
const REST_SLOP: f64 = 2.0;

/// Works on with a tool that keeps working while the button is held (Twirl, Pucker, Bloat), after the host's pass, and
/// asks for the next pass. Only the press the canvas gave the tool counts: a pan, or a press an agent sent the session,
/// also while the button is down on the canvas, does not. `pointer` is the pointer in this pass, before the pass
/// scrolls the view.
///
/// The brush works on once the pointer has rested at one point of the document for [`HOLD_EVERY`], so a click whose
/// pointer slips stays one application. A pass in which the pointer or the view moved gives no time, also when the
/// pointer came back within it: how long the pointer rested in it is not known. The hold starts over then. The time is
/// the pass clock's, so a frame's later passes add none.
fn work_held_brush(app: &mut VectorcraftApp, ui: &Ui, pass: &ToolPass, view: ViewInfo, pointer: Option<PointerEvent>) {
    let last = app.canvas.brush_rest.take();
    let pressed = app.canvas.brush_press && app.canvas.grab.is_some() && ToolHost::in_gesture(ui.ctx(), pass.id);
    if !pressed || !app.session.tool_wants_ticks() {
        return;
    }
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
    // A script or a plug-in at work takes no input: the hold starts over after it.
    if app.session.script_running() || app.session.plugin_calls_open() {
        return;
    }
    let (Some(pointer), Some(space)) = (pointer, pass.space) else { return };
    let shown = super::ViewKey::of(&space.view);
    let rests = |at: Point| {
        let near = |pos: Point| at.distance(pos) * view.zoom < REST_SLOP;
        near(pointer.pos)
            && ui.input(|i| i.events.iter().all(|event| !matches!(event, egui::Event::PointerMoved(pos) if !near(space.view.to_doc(*pos)))))
    };
    let Some((at, _, rested)) = last.filter(|(at, seen, _)| *seen == shown && rests(*at)) else {
        app.canvas.brush_rest = Some((pointer.pos, shown, 0.0));
        return;
    };
    let total = rested + craft::ui::runtime::frame::pass_elapsed(ui.ctx()).min(MAX_HELD_SECS);
    app.canvas.brush_rest = Some((at, shown, total));
    // The tool gets whole periods only, so it keeps no part of one when the hold starts over. A hair over, as the tool
    // counts them.
    let periods = |secs: f64| ((secs + 1e-9) / HOLD_EVERY).floor();
    let due = periods(total) - periods(rested);
    if due < 1.0 {
        return;
    }
    // The host gives no drag while the pointer rests or stays within the click distance: the tool gets the point where
    // the pointer rests and the pressure the pen has now.
    dispatch(app, &PointerEvent { kind: PointerKind::Drag, ..pointer }, view);
    let r = app.session.tool_tick(due * HOLD_EVERY, view);
    apply_requests(app, r);
}

/// Whether the tool in use isn't told that the pointer hovers over the canvas: a plug-in's tool, whose code each hover
/// runs, while a button is held or while a menu, list or other popup is open in the canvas's window.
fn hover_withheld(app: &VectorcraftApp, ctx: &egui::Context) -> bool {
    plugin_tool(app) && (ctx.input(|i| i.pointer.any_down()) || !craft::ui::runtime::overlay::open_popups(ctx).is_empty())
}

/// Whether the tool in use is a plug-in's.
fn plugin_tool(app: &VectorcraftApp) -> bool {
    vectorcraft_tools::plugin_tool::plugin_id(app.session.tool_id()).is_some()
}

/// Drops the press the canvas gave the tool ([`crate::caches::CanvasCache::grab`]) when neither its release nor a
/// cancel reached the tool: after this pass the framework holds no gesture on the canvas and no pointer button is down.
/// The tool drops it as it drops a press the framework cancels, so the work that waits for the press to end (a paste, a
/// placed or opened file, a trace) goes on. [`run`] runs only for the current window's canvas, the one that takes
/// presses.
fn drop_lost_press(app: &mut VectorcraftApp, ui: &Ui, pass: &ToolPass) {
    if app.canvas.grab.is_none() || ToolHost::in_gesture(ui.ctx(), pass.id) || ui.input(|i| i.pointer.any_down()) {
        return;
    }
    drop_press(app);
}

/// Drops the press the canvas gave the tool, as the tool drops a press the framework cancels.
pub(crate) fn drop_press(app: &mut VectorcraftApp) {
    app.canvas.grab = None;
    app.canvas.screen_press = None;
    let view = app.view_info();
    let r = app.session.drop_tool_press(view).map(|()| vec![]);
    apply_requests(app, r);
}

/// Ends what the tool started between presses, such as the picks of a dimension, as Escape does. The Circle tool's
/// first Escape only empties the value typed for the circle, so a tool that is still busy gets a second one.
pub(crate) fn end_picks(app: &mut VectorcraftApp) {
    for _ in 0..2 {
        let view = app.view_info();
        let r = app.session.tool_key(EngineKey::Escape, Mods::default(), view);
        apply_requests(app, r);
        // A key made while the tool computes an edit waits for that edit.
        if !busy_tool(app) || app.session.tool_editing() {
            break;
        }
    }
}

/// The optional Space-and-move gesture. Pressed buttons still belong to the tool host.
fn pan_with_space(app: &VectorcraftApp, ui: &Ui, pass: &ToolPass, response: &mut ToolHostResponse) {
    let id = pass.id.with("space-pan-anchor");
    let frame = ui.ctx().cumulative_frame_nr();
    let hand = app.canvas.momentary.as_ref().and_then(Momentary::held) == Some(MomentaryCommands::Hand);
    let canvas_keys = ui.memory(|m| m.focused()).is_none_or(|focus| focus == pass.id);
    let position = if app.session.prefs.pan_with_space_without_click
        && hand
        && canvas_keys
        && matches!(pass.press.phase, PressPhase::Hover)
        && !busy_tool(app)
        && !app.session.tool_wants_text()
    {
        ui.input(|i| {
            i.pointer
                .hover_pos()
                .filter(|_| i.focused && i.key_down(egui::Key::Space) && i.modifiers == egui::Modifiers::NONE && !i.pointer.any_down())
        })
    } else {
        None
    };
    let previous = ui.data_mut(|data| {
        let previous = data.remove_temp::<(u64, egui::Pos2)>(id);
        if let Some(at) = position {
            data.insert_temp(id, (frame, at));
        }
        previous
    });
    if let (Some((last_frame, from)), Some(to), Some(mut view)) = (previous, position, response.view.or(pass.space.map(|space| space.view)))
        && frame.saturating_sub(last_frame) <= 1
        && from != to
    {
        pan(&mut view, to - from);
        response.view = Some(view);
    }
}

fn host_run_session(tool: &mut SessionTool<'_>, ui: &Ui, pass: &ToolPass) -> ToolHostResponse {
    let mut app = tool.app();
    if ToolHost::in_gesture(ui.ctx(), pass.id) && cmd_released_during_press(ui, pass) {
        app.session.pointer_cmd_released();
    }
    // The host borrows the tool and the app both through the cell, one call at a time.
    let options = crate::app::view::navigation(&app.session.prefs);
    let mut momentary = app.canvas.momentary.take().unwrap_or_else(|| Momentary::new(options).shift(MomentaryShift::RotateView));
    momentary.set_options(options);
    momentary.hand_selected(app.session.tool_id() == "hand");
    let in_gesture = ToolHost::in_gesture(ui.ctx(), pass.id);
    let momentary_active = app.canvas.rotate_view_tool.as_ref().is_some_and(|r| r.5);
    let response = if want_momentary_rotate(ui, pass, &mut momentary, momentary_active) {
        let mut rotate = app.canvas.rotate_view_tool.take().unwrap_or_default();
        rotate.2 = canvas_has_keys(&app, pass.id);
        if !in_gesture {
            rotate.5 = true;
        }
        drop(app);
        let response = ToolHost::new().navigates(crate::touch::finger_navigates_only()).run(ui, pass, &mut rotate);
        let mut app = tool.app();
        app.canvas.rotate_view_tool = Some(rotate);
        app.canvas.momentary = Some(momentary);
        response
    } else {
        drop(app);
        let response = ToolHost::new().momentary(&mut momentary).navigates(crate::touch::finger_navigates_only()).run(ui, pass, tool);
        tool.app().canvas.momentary = Some(momentary);
        response
    };
    if tool.carrying.get() {
        // The art goes to the window in front at the pointer: a panel or tab in a window behind it takes nothing.
        craft::ui::runtime::drag::front_window_only(ui.ctx());
    }
    response
}

/// Detects Cmd/Ctrl releases during the running primary press, including a release and re-press in the same pass.
fn cmd_released_during_press(ui: &Ui, pass: &ToolPass) -> bool {
    if pass.press.phase.button_down() && !pass.press.mods.cmd {
        return true;
    }
    let platform = craft::keymap::egui::platform(ui.ctx());
    ui.input(|input| {
        input
            .events
            .iter()
            .take_while(|event| !matches!(event, egui::Event::PointerButton { button: egui::PointerButton::Primary, pressed: false, .. }))
            .any(|event| matches!(event, egui::Event::ModifiersChanged(mods) if !craft::keymap::Mods::from_egui(mods, platform).cmd))
    })
}

/// The session's overlays the canvas shows: none while the revolve gizmo shows. View → Hide Gradient Annotator hides the
/// Gradient tool's annotator and keeps the perspective grid with its widget, whose presses the session takes with any
/// tool.
pub(super) fn session_overlays(app: &mut VectorcraftApp, view_info: ViewInfo) -> Vec<vectorcraft_tools::Overlay> {
    if crate::dialogs::three_d::gizmo_shown(app) {
        vec![]
    } else if app.session.tool_id() != "gradient" || app.ui.view.gradient_annotator {
        app.session.overlays(view_info)
    } else {
        app.session.grid_overlays(view_info)
    }
}

/// The session's overlays, then the text threads and Live Paint gaps under them, shown over the picture, and the
/// loaded place cursor's file over them.
pub(super) fn show_overlays(app: &mut VectorcraftApp, ui: &mut Ui, space: &super::CanvasSpace, view_info: ViewInfo, text_inversion: PaintSlot) {
    let revolve = crate::dialogs::three_d::gizmo_shown(app);
    let list = session_overlays(app, view_info);
    if app.session.tool_overlays_pending() {
        ui.ctx().request_repaint();
    }
    // Gap Options' Preview shows the gaps it finds.
    let mut extra = crate::dialogs::live_paint_gaps::overlays(app);
    // Rearrange waiting for its click shows where its artboards go.
    extra.extend(crate::dialogs::rearrange_artboards::placement_overlays(app));
    if app.ui.view.edges && !revolve {
        if app.ui.view.text_threads {
            extra.extend(super::marks::thread_overlays(app, space.view.zoom));
        }
        if app.ui.view.live_paint_gaps {
            extra.extend(super::marks::live_paint_gap_overlays(app));
        }
        if app.ui.view.curvature_comb {
            extra.extend(super::marks::curvature_comb_overlays(app, space.view.zoom));
        }
    }
    if !revolve {
        extra.extend(crate::addons::pathtools::parallel_offset::preview_overlays(app, ui.ctx().cumulative_pass_nr()));
    }
    // A press that began on the canvas keeps `hover_doc` while it is dragged off it, so the pointer must also be over the
    // canvas.
    if !revolve
        && app.hover_doc.is_some()
        && !view_tool_held(app)
        && !pointer_shows_tip(app, ui.ctx())
        && let Some(at) = ui.input(|i| i.pointer.hover_pos())
        && space.view.rect.contains(at)
    {
        extra.extend(tip_on_canvas(app, view_info, space.view.to_doc(at)));
    }
    super::value_box::announce(app, ui.ctx(), &craft::ui::runtime::env::Env::of(ui).units(), &list);
    super::overlays::show(app, ui, space, &list, &extra, text_inversion);
    // The loaded place cursor shows its current file and the files left beside the pointer, while the canvas has the
    // pointer and no view tool is held. A press that began on the canvas keeps `hover_doc` while it is dragged off it,
    // so the pointer must also be over the canvas.
    if app.session.tool_id() == "place"
        && app.ui.screen_mode < 3
        && app.hover_doc.is_some()
        && !view_tool_held(app)
        && let Some(at) = ui.input(|i| i.pointer.hover_pos())
        && space.view.rect.contains(at)
    {
        crate::place::cursor_overlay(app, ui, at, space.view.rect, super::overlays::BADGE_OFFSET);
    }
}

/// Whether the pointer shows the tool's brush tip. Where it does not, [`tip_on_canvas`] does and the tool's cursor leaves
/// the tip out: a finger on the screen, and a shell with no painted cursors (Wayland with no cursor theme), which keeps
/// the system's.
fn pointer_shows_tip(app: &VectorcraftApp, ctx: &egui::Context) -> bool {
    let pen = app.services.pen.as_ref().is_some_and(|pen| pen.current().is_some());
    craft::ui::runtime::env::Env::of_root(ctx).view().shell().caps.contains(Caps::SYSTEM_CURSOR)
        && !crate::touch::without_cursor(ctx.input(|i| i.any_touches()), pen)
}

/// The tool's brush tip as canvas feedback about the pointer `at`, for a pointer that does not show it
/// ([`pointer_shows_tip`]).
fn tip_on_canvas(app: &mut VectorcraftApp, view: ViewInfo, at: Point) -> Vec<vectorcraft_tools::Overlay> {
    let precise = app.precise_cursors();
    if !app.canvas.hover_cursor.is_some_and(|(.., c)| crate::cursors::takes_tip(c, precise)) {
        return vec![];
    }
    app.session.tool_pointer_ring(view).map_or_else(Vec::new, |ring| ring.overlays(at))
}

/// Whether the canvas has a tool gesture in progress. Only the current window's body is live: panes and the other
/// windows take no presses.
pub(crate) fn in_gesture(app: &VectorcraftApp, ctx: &egui::Context) -> bool {
    crate::doc_windows::current(app).is_some_and(|win| ToolHost::in_gesture(ctx, super::canvas_id(win)))
}

/// Whether a momentary view tool (Space, Cmd+Space, ...) is in effect.
pub(crate) fn view_tool_held(app: &VectorcraftApp) -> bool {
    app.canvas.momentary.as_ref().is_some_and(|m| m.held().is_some())
        || app
            .ui_ctx
            .as_ref()
            .zip(crate::doc_windows::current(app))
            .is_some_and(|(ctx, win)| ctx.data(|d| d.get_temp::<bool>(super::canvas_id(win).with("shift-space-rotate-hold"))).unwrap_or(false))
}

/// Send a pointer event to the active tool and act on UI requests (dialogs, tool switches).
pub fn dispatch(app: &mut VectorcraftApp, ev: &PointerEvent, view: ViewInfo) {
    if ev.kind == PointerKind::Down && crate::panels::image_trace::discard_stale_ignore_click(app) {
        return;
    }
    if ev.kind == PointerKind::Down {
        crate::panels::settle_corner_edit_before_press(app);
    }
    // A press lent to a selection tool (Cmd/Ctrl held) does not use the tool of a held key.
    if ev.kind == PointerKind::Down && !app.session.press_lends_tool(ev, view) {
        crate::shortcuts::note_tool_use(app);
    }
    let before = (ev.kind == PointerKind::Down).then(|| app.session.active().map(|d| (d.uid, d.selection.objects.clone()))).flatten();
    let r = app.session.pointer(ev, view);
    // This press began a stroke that takes the time held; the canvas marks its own after this. The stroke before goes on
    // when a running script refused the press or its Alt sizes the brush.
    if ev.kind == PointerKind::Down && app.session.tool_wants_ticks() && !app.session.script_running() {
        app.canvas.brush_press = false;
    }
    sync_artboard(app);
    match ev.kind {
        PointerKind::Down => {
            pressed_with(app, app.session.active_index(), ev.pos, app.session.tool_id());
            app.canvas.press_selection = before.filter(|_| vectorcraft_tools::catalog::is_selection_tool(app.session.tool_id()));
        }
        PointerKind::Up => released_with(app),
        _ => {}
    }
    apply_requests(app, r);
}

/// The release of a selection tool's gesture that changed the selection, a marquee from off the artboards included,
/// makes the artboard of the selected art the active one, as a press on the art does: Copy then measures Paste in
/// Place from the art's artboard, not the one active before (#10842). The active artboard stays when any selected
/// object lies on it (a click on art that spans artboards keeps the one clicked); otherwise the artboard of the
/// topmost selected object that has one becomes active. A selection cleared, unchanged, in another document, or whose
/// art lies wholly on the pasteboard leaves the active artboard.
fn released_with(app: &mut VectorcraftApp) {
    let Some((uid, before)) = app.canvas.press_selection.take() else { return };
    app.sync_views();
    let active = app.view().map(|v| v.artboard);
    let Some(d) = app.session.active() else { return };
    if d.uid != uid || d.selection.objects.is_empty() || d.selection.objects == before {
        return;
    }
    let symbols = d.doc.symbol_boxes();
    let bounds: Vec<_> = d
        .doc
        .paint_order(d.selection.objects.iter().copied())
        .into_iter()
        .filter_map(|id| d.doc.node(id).and_then(|n| n.geometric_bounds_with(&symbols)))
        .collect();
    let lies_on_active = active.and_then(|i| d.doc.artboards.get(i)).is_some_and(|a| {
        let r = a.rect;
        bounds.iter().any(|b| b.x0 <= r.x1 && r.x0 <= b.x1 && b.y0 <= r.y1 && r.y0 <= b.y1)
    });
    if lies_on_active {
        return;
    }
    let Some(board) = bounds.iter().rev().find_map(|b| d.doc.artboard_for_bounds(*b)) else { return };
    if let Some(v) = app.view_mut() {
        v.artboard = board;
    }
}

/// A press at `pos` in document `index` with tool `tool` (a selection tool) inside an artboard makes it that
/// document's active one, as the Artboard tool's does: Paste in Place and in Front or Back then paste onto it, Align
/// to Artboard aligns to it, and All on Active Artboard selects on it.
fn pressed_with(app: &mut VectorcraftApp, index: Option<usize>, pos: Point, tool: &str) {
    if !vectorcraft_tools::catalog::is_selection_tool(tool) {
        return;
    }
    app.sync_views();
    if let Some(i) = index
        && let Some(board) = app.session.documents().get(i).and_then(|d| d.doc.artboard_at(pos))
        && let Some(v) = app.views.get_mut(i)
    {
        v.artboard = board;
    }
}

/// Act on what a tool event asked the UI for (dialogs, tool switches), or show its error. When an edit the tool
/// committed or ran no longer fits in the action being recorded, the edit stays and the status bar names the limit
/// ([`crate::panels::actions::after_journaled_edit`]). An event that left another selection ends the Color panel's
/// picked mode, also when a later event of the same `ui.pointer` request selects the objects again.
pub fn apply_requests(app: &mut VectorcraftApp, r: vectorcraft_engine::Result<Vec<vectorcraft_engine::UiRequest>>) {
    match r {
        Ok(reqs) => {
            let mut sampler_return = None;
            for r in reqs {
                match r {
                    vectorcraft_engine::UiRequest::Dialog(kind, p) => {
                        let back = if kind == "imageTraceIgnoreColor" && p["cancel"] == true {
                            app.ui.trace_ignore_sampler.as_ref().map(|sampler| sampler.back.clone())
                        } else {
                            None
                        };
                        crate::dialogs::open_tool_dialog(app, &kind, p);
                        // A matching callback must actually consume the active sampler.
                        sampler_return = back.filter(|_| app.ui.trace_ignore_sampler.is_none());
                    }
                    vectorcraft_engine::UiRequest::Panel(panel) => activate_panel(app, &panel),
                    vectorcraft_engine::UiRequest::SwitchTool(t) => {
                        if sampler_return.take().is_some_and(|back| back == t) {
                            app.return_to_tool(&t);
                        } else {
                            app.select_tool(&t);
                        }
                    }
                    vectorcraft_engine::UiRequest::Status(msg) => app.status(msg),
                    vectorcraft_engine::UiRequest::ClearStatus(msg) => {
                        if app.ui.status == msg {
                            app.status("");
                        }
                    }
                    vectorcraft_engine::UiRequest::Place(p) => crate::place::place_from_cursor(app, &p),
                    // In the document the press was made in, which may no longer be the active one.
                    vectorcraft_engine::UiRequest::HeldPress { doc, pos, tool } => {
                        let index = doc.and_then(|uid| app.session.documents().iter().position(|d| d.uid == uid));
                        pressed_with(app, index, pos, tool);
                    }
                }
            }
            crate::panels::actions::after_journaled_edit(app);
        }
        Err(e) => {
            let msg = e.to_string();
            if msg.contains(vectorcraft_engine::OFF_DRAWING_AREA_ERR) {
                crate::dialogs::confirm::tell(app, &msg, "");
            }
            app.status(msg);
        }
    }
    crate::panels::color::forget_passed_view(app);
}

/// Show and select `panel` where it is (`window.panel.activate`): a panel already on show stays on show, and a dock
/// hidden by Tab shows again.
fn activate_panel(app: &mut VectorcraftApp, panel: &str) {
    if let Err(e) = app.run("window.panel.activate", json!({ "panel": panel })) {
        app.status(e);
    }
}

#[cfg(test)]
mod tests;
