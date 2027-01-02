//! The on-canvas value box of a drawing tool ([`vectorcraft_tools::value_box`]): the keys typed for it and how it is
//! shown.
//!
//! The canvas keeps the focus while the box is open, so the tool's other keys, the view keys and the pointer work as
//! without it. [`note_keys`] reads the window's text, Backspace, Tab and pastes before the framework routes them, in the
//! order they came. [`feed`] gives keys up to the first barrier to the open box when the pass starts. After each
//! delivered Enter, Escape or primary button event, its barrier is removed and keys up to the next barrier reach the
//! open box. The Paste command a paste key fires then runs nothing more ([`paste_command`]); a menu's Paste types in
//! the box there. Select All, Copy and Cut act on the box's active value as in a text field, in the order of the keys
//! too ([`edit_command`]).
//! A screen reader hears the box when it opens, after each typed change, when Tab moves to another value and when
//! Select All selects a typed value ([`announce`]), not while the pointer moves; the box is also a group in the access
//! tree, with a text input for each value, the one typing goes to marked current.

use craft::behavior::PartKey;
use craft::ui::canvas::canvas_space;
use craft::ui::contract::{Access, Common, Component, Cx, Input, MeasureCx, Name, PaintUi, Props as _, Role, Show as _};
use craft::ui::primitives::{PaintShape, StrokeWidth, TextRun};
use craft::ui::runtime::access::Politeness;
use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};
use craft::ui::runtime::env::{Env, Units};
use craft::ui::runtime::windows::WindowHost;
use craft::ui::style::{ComponentStyle, Metrics, StyleColor, StyleCx, SurfaceKind, TypeRole, UiTokens};
use egui::{CornerRadius, Event, Key, Pos2, Rect, Response, Vec2};
use vectorcraft_engine::ViewInfo;
use vectorcraft_tools::value_box::ValueCell;
use vectorcraft_tools::{Mods, Overlay, ToolKey};

use super::VectorcraftApp;
use super::overlays::BADGE_OFFSET;

/// The part key of a value's node.
const CELL: PartKey = PartKey::new("value");

/// One key typed while the box is open or after an event the tool host handles.
pub(crate) enum ValueKey {
    Text(String),
    /// Backspace or Delete.
    Erase,
    /// Tab, back with Shift.
    Next {
        back: bool,
    },
    /// A primary button event: the keys after it wait for the tool host's pointer delivery.
    Pointer {
        pressed: bool,
    },
    /// Enter or Escape: the keys after it wait for the tool host's key delivery.
    Host(Key),
    /// A paste: the input time it arrived at, the paste command its key is bound to and the text it brings.
    Paste {
        arrival: f64,
        command: String,
        input: PasteInput,
    },
    /// Select All, Copy or Cut ([`edit`]): the input time it arrived at, the command its key is bound to, whether a
    /// Copy or Cut event brought it rather than a key press, whether the press or event sent with it has been matched
    /// to it, and how many times the key stage fires the command for it ([`note_edit`]).
    Edit {
        arrival: f64,
        command: String,
        by_event: bool,
        paired: bool,
        fires: u8,
    },
}

/// Keeps an edit of `command` that a key press (`by_event` false) or a Copy or Cut event brought, unless it is the
/// other half of the press or event kept last: the platform sends a Copy or Cut chord's press and its event next to each
/// other, in either order, and they are one edit. Each press pairs with at most one event.
///
/// The key stage fires the command once for each press, and once for an event unless a press of the same chord came
/// before it in the batch, so a chord whose event comes first fires twice. `fires` counts those fires, which
/// [`edit_command`] then runs nothing for.
fn note_edit(keys: &mut Vec<ValueKey>, arrival: f64, command: String, by_event: bool) {
    let pressed_before =
        keys.iter().any(|key| matches!(key, ValueKey::Edit { arrival: at, command: id, by_event: false, .. } if *at == arrival && *id == command));
    match keys.last_mut() {
        Some(ValueKey::Edit { arrival: at, command: id, by_event: other, paired, fires })
            if *at == arrival && *id == command && *other != by_event && !*paired =>
        {
            *paired = true;
            // A press after its event fires too.
            if !by_event {
                *fires += 1;
            }
        }
        _ => {
            let fires = u8::from(!(by_event && pressed_before));
            keys.push(ValueKey::Edit { arrival, command, by_event, paired: false, fires });
        }
    }
}

/// Matches only the input events delivered by the tool host.
impl ValueKey {
    /// Whether this barrier matches the event delivered by the tool host.
    pub(super) fn matches_barrier(&self, event: &Self) -> bool {
        match (self, event) {
            (Self::Host(a), Self::Host(b)) => a == b,
            (Self::Pointer { pressed: a }, Self::Pointer { pressed: b }) => a == b,
            _ => false,
        }
    }
}

/// Where a paste in the value box takes its text from.
pub(crate) enum PasteInput {
    /// A paste key that brought no paste event: the clipboard's text.
    Clipboard,
    /// The text a paste event brought; `None` for a picture or no text. A Copy or Cut that is writing its formats, or
    /// whose formats could not be written, gives its text instead ([`read_text`]).
    Delivered(Option<String>),
    /// The clipboard's text once the Copy or Cut that was writing its formats at the paste key has ended.
    #[cfg(any(windows, test))]
    Written,
    /// The deferred text read from the offer Windows captured at the key press.
    #[cfg(any(windows, test))]
    Read(crate::sysclip::DeferredClipboardRead),
}

/// Whether command `id` is Paste or Paste Without Formatting, which the open box takes as a text field does.
pub(crate) fn takes_paste(id: &str) -> bool {
    matches!(id, "edit.paste" | "edit.pasteWithoutFormatting")
}

/// What Select All, Copy and Cut do in the open box ([`edit`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BoxEdit {
    SelectAll,
    Copy,
    Cut,
}

/// The edit command `id` makes in the open box, as in a text field: Select All (the document's or the framework's),
/// Copy or Cut.
fn box_edit(id: &str) -> Option<BoxEdit> {
    match id {
        "select.all" | "edit.select_all" => Some(BoxEdit::SelectAll),
        "edit.copy" => Some(BoxEdit::Copy),
        "edit.cut" => Some(BoxEdit::Cut),
        _ => None,
    }
}

/// Whether command `id` is Select All, Copy or Cut, which the open box takes as a text field does.
pub(crate) fn takes_edit(id: &str) -> bool {
    box_edit(id).is_some()
}

/// The paste command a press of `key` with `modifiers` is bound to, if it is Paste or Paste Without Formatting.
fn paste_chord(ctx: &egui::Context, key: Key, modifiers: egui::Modifiers) -> Option<String> {
    bound_command(ctx, key, modifiers, takes_paste)
}

/// The edit command a press of `key` with `modifiers` is bound to, if it is Select All, Copy or Cut.
fn edit_chord(ctx: &egui::Context, key: Key, modifiers: egui::Modifiers) -> Option<String> {
    bound_command(ctx, key, modifiers, takes_edit)
}

/// The command a press of `key` with `modifiers` is bound to in the window's keymap, if `takes` takes it.
fn bound_command(ctx: &egui::Context, key: Key, modifiers: egui::Modifiers, takes: fn(&str) -> bool) -> Option<String> {
    let chord = crate::keymap::chord_of_press(key, modifiers, crate::keymap::platform())?;
    let command = craft::ui::runtime::commands::holder(ctx, &chord)?;
    takes(&command.id).then_some(command.id)
}

/// Whether a press of `key` with `modifiers` is the platform's own shortcut for selecting the text of a field and runs no
/// command on the canvas. A text field takes that shortcut whatever shortcut Select All has, and so does the open box. A
/// command that has the shortcut only in a part of its own, such as the raw develop dialog, leaves it to the box.
fn selects_text(ctx: &egui::Context, key: Key, modifiers: egui::Modifiers) -> bool {
    let platform = crate::keymap::platform();
    let own = craft::keymap::Chord::new(craft::keymap::Mods::CMD, craft::keymap::Key::A).effective(platform);
    crate::keymap::chord_of_press(key, modifiers, platform)
        .is_some_and(|chord| chord.effective(platform) == own && !crate::shortcuts::is_shortcut(ctx, chord))
}

/// What a paste event brings: its text, or no text for a picture.
fn delivered_paste(event: &Event) -> Option<PasteInput> {
    match event {
        Event::Paste(text) => Some(PasteInput::Delivered(Some(text.clone()))),
        Event::PasteImage(_) => Some(PasteInput::Delivered(None)),
        _ => None,
    }
}

/// Keeps the keys of `raw` in order. Keys before any Enter, Escape or primary button event are kept only if the box
/// is open; keys after one wait for its delivery by the tool host. Keys left while the host holds a press lead the
/// next frame's keys while the box stays open. Otherwise, keys left at the end of the pass are dropped. No keys of a
/// frame that starts with the Home screen over the document are kept, also when the frame closes it.
pub(crate) fn note_keys(app: &mut VectorcraftApp, ctx: &egui::Context, raw: &egui::RawInput, mut modifiers: egui::Modifiers) {
    let host = WindowHost::of(ctx);
    if raw.viewport_id != host.key_window() {
        app.canvas.value_keys.clear();
        return;
    }
    let home = crate::menus::home_covers_document(app);
    if host.typing() || app.dialog_has_keys() || home {
        // An open menu of the menu bar is a popup too, and only borrows the keys.
        if home || !craft::ui::menu::bar::is_open(ctx) {
            cancel_pastes(app);
        }
        app.canvas.value_keys.clear();
        return;
    }
    if !app.session.tool_value_box_open() {
        cancel_pastes(app);
        app.canvas.value_keys.clear();
    }
    let mut keep = app.session.tool_value_box_open();
    let arrival = raw.time.unwrap_or_else(|| ctx.input_for(raw.viewport_id, |i| i.time + f64::from(raw.predicted_dt)));
    let mut events = raw.events.iter().peekable();
    while let Some(event) = events.next() {
        if let Event::ModifiersChanged(held) = event {
            modifiers = *held;
        }
        if let Event::PointerButton { button: egui::PointerButton::Primary, pressed, .. } = event {
            app.canvas.value_keys.push(ValueKey::Pointer { pressed: *pressed });
            keep = true;
            continue;
        }
        if let Event::Key { key: key @ (Key::Enter | Key::Escape), pressed: true, modifiers, .. } = event
            && !(modifiers.command || modifiers.ctrl)
        {
            app.canvas.value_keys.push(ValueKey::Host(*key));
            keep = true;
            continue;
        }
        if !keep {
            continue;
        }
        match event {
            Event::Text(text) => app.canvas.value_keys.push(ValueKey::Text(text.clone())),
            Event::Paste(_) | Event::PasteImage(_) => {
                let chord = egui::Modifiers { command: true, ..modifiers };
                if let Some(command) = paste_chord(ctx, Key::V, chord)
                    && let Some(input) = delivered_paste(event)
                {
                    app.canvas.value_keys.push(ValueKey::Paste { arrival, command, input });
                }
            }
            // A Copy or Cut event stands for its chord, as the key stage reads it. The platform may also send the chord's
            // press, before or after it, and the two are one edit ([`note_edit`]).
            Event::Copy | Event::Cut => {
                let key = if matches!(event, Event::Copy) { Key::C } else { Key::X };
                if let Some(command) = edit_chord(ctx, key, egui::Modifiers { command: true, ..modifiers }) {
                    note_edit(&mut app.canvas.value_keys, arrival, command, true);
                }
            }
            // The box's own editing keys come before a paste binding on the same key.
            Event::Key { key: Key::Backspace | Key::Delete, pressed: true, modifiers, .. } if !(modifiers.command || modifiers.ctrl) => {
                app.canvas.value_keys.push(ValueKey::Erase);
            }
            Event::Key { key: Key::Tab, pressed: true, modifiers, .. } if !(modifiers.command || modifiers.ctrl || modifiers.alt) => {
                app.canvas.value_keys.push(ValueKey::Next { back: modifiers.shift });
            }
            Event::Key { key, pressed: true, modifiers, .. } if let Some(command) = paste_chord(ctx, *key, *modifiers) => {
                let input = if let Some(input) = events.peek().and_then(|next| delivered_paste(next)) {
                    events.next();
                    input
                } else {
                    PasteInput::Clipboard
                };
                app.canvas.value_keys.push(ValueKey::Paste { arrival, command, input });
            }
            Event::Key { key, pressed: true, modifiers, .. } if let Some(command) = edit_chord(ctx, *key, *modifiers) => {
                note_edit(&mut app.canvas.value_keys, arrival, command, false);
            }
            Event::Key { key, pressed: true, modifiers, .. } if selects_text(ctx, *key, *modifiers) => {
                let command = "select.all".to_owned();
                app.canvas.value_keys.push(ValueKey::Edit { arrival, command, by_event: false, paired: true, fires: 0 });
            }
            _ => {}
        }
    }
}

/// Gives the keys [`note_keys`] kept, up to the first Enter, Escape or primary button event, to the open box when the
/// canvas `canvas` has the keys. Tab goes to the box only while the canvas itself has the focus: with nothing focused
/// it moves the focus into the window. The barrier stays until its event is delivered. Pastes whose text has come are
/// typed before the keys, and a key the box takes cancels the others ([`cancel_pastes`]). The text the box took, in
/// lowercase.
pub(super) fn feed(app: &mut VectorcraftApp, ui: &egui::Ui, canvas: egui::Id, has_keys: bool, view: ViewInfo) -> String {
    let mut taken = String::new();
    let decimal = decimal_sign(&Env::of(ui).units());
    let current = crate::doc_windows::current(app).map(super::canvas_id) == Some(canvas);
    // egui keeps the focus of each OS window, and [`note_has_keys`] sees only the main window's.
    if current && ui.ctx().viewport_id() != egui::ViewportId::ROOT {
        save_focus(app, ui.ctx());
    }
    if !has_keys {
        // The menu bar only borrows the keys. [`settle_focus`] cancels the pastes when a panel takes them.
        if keys_on_canvas(app, ui.ctx()) && current && app.session.tool_value_box_open() {
            type_finished(app, ui.ctx(), decimal, view);
        }
        return taken;
    }
    if !app.session.tool_value_box_open() {
        cancel_pastes(app);
    }
    type_finished(app, ui.ctx(), decimal, view);
    // Keep the offer even when a host event holds the paste until a later pass.
    #[cfg(any(windows, test))]
    if app.canvas.value_keys.iter().any(|key| matches!(key, ValueKey::Paste { input: PasteInput::Clipboard, .. })) {
        let publishing = publishing(app, ui.ctx());
        for key in &mut app.canvas.value_keys {
            if let ValueKey::Paste { arrival, input, .. } = key
                && matches!(input, PasteInput::Clipboard)
                && let Some(read) = crate::sysclip::shortcut_paste_text(ui.ctx(), *arrival)
            {
                *input = captured(read, publishing);
            }
        }
    }
    let host = app.canvas.value_keys.iter().position(|k| matches!(k, ValueKey::Host(_) | ValueKey::Pointer { .. }));
    let later = host.map(|i| app.canvas.value_keys.split_off(i)).unwrap_or_default();
    let keys = std::mem::replace(&mut app.canvas.value_keys, later);
    let focused = ui.ctx().memory(|m| m.focused()) == Some(canvas);
    for key in keys {
        if !app.session.tool_value_box_open() {
            break;
        }
        let r = match key {
            ValueKey::Paste { arrival, command, input } => {
                app.canvas.value_pastes.push((arrival, command));
                paste(app, ui.ctx(), input, decimal, view);
                continue;
            }
            ValueKey::Edit { arrival, command, fires, .. } => {
                // The box does not take the command its key fires when it showed no value here, whatever the keys after
                // it type ([`edit_command`]).
                let taken = edit(app, ui.ctx(), &command, decimal, view).is_some();
                for _ in 0..fires {
                    app.canvas.value_edits.push((arrival, command.clone(), taken));
                }
                continue;
            }
            ValueKey::Text(text) => {
                let text = swap_marks(&text, decimal);
                if !app.session.tool_value_box_takes(&text) {
                    continue;
                }
                taken.push_str(&text.to_lowercase());
                cancel_pastes(app);
                app.session.tool_typed_text(&text, view)
            }
            ValueKey::Erase => {
                cancel_pastes(app);
                app.session.tool_key(ToolKey::Backspace, Mods::default(), view)
            }
            ValueKey::Next { back } if focused => {
                cancel_pastes(app);
                app.session.tool_key(ToolKey::Tab, Mods { shift: back, ..Mods::default() }, view)
            }
            ValueKey::Next { .. } | ValueKey::Host(_) | ValueKey::Pointer { .. } => continue,
        };
        super::apply_requests(app, r);
    }
    taken
}

/// Whether the active tool's value box is open and has the keys: the canvas has them ([`keys_on_canvas`]), the Home
/// screen does not cover it, and no text field, dialog or Type tool edit has them.
pub(crate) fn has_keys(app: &mut VectorcraftApp, ctx: &egui::Context) -> bool {
    has_keys_for(app, ctx, false)
}

fn has_keys_for(app: &mut VectorcraftApp, ctx: &egui::Context, menu_pick: bool) -> bool {
    !WindowHost::of(ctx).typing()
        && !(if menu_pick { app.dialog_has_keys_for_menu_pick() } else { app.dialog_has_keys() })
        && !crate::menus::home_covers_document(app)
        && !app.session.tool_wants_text()
        && app.session.tool_value_box_open()
        && keys_on_canvas(app, ctx)
}

/// Whether the keys are on the current document window's canvas ([`focus_on_canvas`]). While the menu bar is open or has
/// the keys, whether they were on the canvas after the last pass without it ([`settle_focus`]).
fn keys_on_canvas(app: &VectorcraftApp, ctx: &egui::Context) -> bool {
    if menu_bar_has_keys(ctx) {
        return ctx.data(|data| data.get_temp::<bool>(egui::Id::unique(ON_CANVAS))).unwrap_or(false);
    }
    focus_on_canvas(app, ctx)
}

/// Whether nothing or the current document window's canvas has the focus.
fn focus_on_canvas(app: &VectorcraftApp, ctx: &egui::Context) -> bool {
    let canvas = crate::doc_windows::current(app).map(super::canvas_id);
    ctx.memory(|m| m.focused()).is_none_or(|id| Some(id) == canvas)
}

/// Whether the menu bar was open or had the keys in the window's last pass.
fn menu_bar_has_keys(ctx: &egui::Context) -> bool {
    craft::ui::menu::bar::is_focused(ctx) || craft::ui::menu::bar::is_open(ctx)
}

/// Where each pass saves [`has_keys`] ([`note_has_keys`]).
const HAS_KEYS: &str = "vectorcraft.value-box.has-keys";

/// Where each pass saves [`focus_on_canvas`] ([`save_focus`]).
const FOCUS: &str = "vectorcraft.value-box.focus-on-canvas";

/// Where [`settle_focus`] saves [`focus_on_canvas`] of the last pass without the menu bar.
const ON_CANVAS: &str = "vectorcraft.value-box.keys-on-canvas";

/// Where each pass saves the menu-specific key ownership and whether the box shows a value.
const MENU_KEY: &str = "vectorcraft.value-box.menu-key";

/// Takes, as the window's pass starts, what the pass before it saved of the focus ([`save_focus`]). The menu bar
/// takes the focus in the pass it opens in and is known to be open only in the next one. When that pass had the focus on
/// neither the canvas nor the bar, the pastes that have not typed are canceled, even if the canvas has the focus again.
pub(crate) fn settle_focus(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(was) = ctx.data_mut(|data| data.remove_temp::<bool>(egui::Id::unique(FOCUS))) else { return };
    if menu_bar_has_keys(ctx) {
        return;
    }
    ctx.data_mut(|data| data.insert_temp(egui::Id::unique(ON_CANVAS), was));
    if !was {
        cancel_pastes(app);
    }
}

/// Saves [`focus_on_canvas`] in `ctx`'s window for [`settle_focus`], which runs in the next pass.
fn save_focus(app: &VectorcraftApp, ctx: &egui::Context) {
    let on_canvas = focus_on_canvas(app, ctx);
    ctx.data_mut(|data| data.insert_temp(egui::Id::unique(FOCUS), on_canvas));
    if !on_canvas && app.canvas.value_reads.waits() {
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
}

/// Saves after the window's pass whether the box has the keys, for a paste the host takes between passes
/// ([`had_keys`]), whether it also shows a value, for the menus ([`menu_key`]), and whether the canvas has the focus, for
/// [`settle_focus`]. The keys [`note_keys`] kept in a pass that ends with the Home screen over the canvas are dropped and
/// the pastes that have not typed are canceled, so the box does not take them once the document shows again. The text of
/// a Copy or Cut made in the pass goes to the system clipboard with the pass's output, so a later paste reads it there.
pub(crate) fn note_has_keys(app: &mut VectorcraftApp, ctx: &egui::Context) {
    app.canvas.value_copied = None;
    if crate::menus::home_covers_document(app) {
        app.canvas.value_keys.clear();
        cancel_pastes(app);
    }
    let has = has_keys(app, ctx);
    let menu_has = has_keys_for(app, ctx, true);
    let shows = menu_has && active_cell(app, app.view_info()).is_some();
    // A document in an OS window of its own has saved that window's focus in this pass ([`feed`]). While the bar has the
    // keys the focus is not saved: the bar still has it in the pass that closes its menu.
    if ctx.data(|data| data.get_temp::<bool>(egui::Id::unique(FOCUS))).is_none() && !menu_bar_has_keys(ctx) {
        save_focus(app, ctx);
    }
    ctx.data_mut(|data| {
        data.insert_temp(egui::Id::unique(HAS_KEYS), has);
        data.insert_temp(egui::Id::unique(MENU_KEY), (menu_has, shows));
    });
    // A canceled read can end after the box has closed: what it shows of the clipboard is taken here.
    while let Some((paste, result)) = app.canvas.value_reads.take_finished(false) {
        let _ = result.map(|held| read_text(app, held, paste.failed, paste.delivered));
    }
}

/// Whether the box had the keys after the last pass ([`note_has_keys`]).
pub(crate) fn had_keys(ctx: &egui::Context) -> bool {
    ctx.data(|data| data.get_temp::<bool>(egui::Id::unique(HAS_KEYS))).unwrap_or(false)
}

/// What the Edit and Select menus' rows read of the box after the last pass ([`note_has_keys`]): whether it had the keys, for
/// Paste, and whether it also showed a value, for Select All, Copy and Cut.
pub(crate) fn menu_key(app: &VectorcraftApp) -> (bool, bool) {
    let Some(ctx) = &app.ui_ctx else { return (false, false) };
    ctx.data(|data| data.get_temp::<(bool, bool)>(egui::Id::unique(MENU_KEY))).unwrap_or_default()
}

/// Whether menu row `id` acts on the open box ([`paste_command`], [`edit_command`]), so it is on whatever is selected
/// or on the clipboard.
pub(crate) fn menu_takes(app: &VectorcraftApp, id: &str) -> bool {
    let (keys, shows) = menu_key(app);
    (takes_paste(id) && keys) || (takes_edit(id) && shows)
}

/// Select All, Copy and Cut for the open value box ([`edit`]). One its key fired, which [`feed`] already ran in the
/// order of the keys, runs nothing more, unless the box showed no value then. Another, from a menu, runs here while the
/// box has the keys ([`has_keys`]). Returns whether the command went to the box; with no value shown it goes on as any
/// other shortcut or menu command.
pub(crate) fn edit_command(app: &mut VectorcraftApp, ctx: &egui::Context, fired: &Fired) -> bool {
    if !takes_edit(&fired.command.id) || fired.phase == FirePhase::Release {
        return false;
    }
    if fired.source == FireSource::Key {
        // A deferred shortcut keeps the time its input arrived, even if the box has since closed.
        app.canvas.value_edits.retain(|(arrival, _, _)| *arrival >= fired.time);
        if let Some(at) = app.canvas.value_edits.iter().position(|(arrival, id, _)| *arrival == fired.time && *id == fired.command.id) {
            return app.canvas.value_edits.remove(at).2;
        }
    }
    has_keys_for(app, ctx, fired.source == FireSource::Menu)
        && edit(app, ctx, &fired.command.id, decimal_sign(&Env::of_root(ctx).units()), app.view_info()).is_some()
}

/// Select All, Copy or Cut (`id`) that an automation client invokes as a menu item (`ui.menu.invoke`), as
/// [`edit_command`] runs the menu's: `None` when the box does not have the keys or shows no value, else the result of
/// the edit.
pub(crate) fn menu_edit(app: &mut VectorcraftApp, ctx: &egui::Context, id: &str) -> Option<Result<(), String>> {
    if !takes_edit(id) || !has_keys_for(app, ctx, true) {
        return None;
    }
    edit(app, ctx, id, decimal_sign(&Env::of_root(ctx).units()), app.view_info())
}

/// The open box's active value as it shows it, if it shows one.
fn active_cell(app: &mut VectorcraftApp, view: ViewInfo) -> Option<ValueCell> {
    cells(&app.session.overlays(view)).and_then(|cells| cells.iter().find(|cell| cell.active)).cloned()
}

/// Select All, Copy or Cut (`id`) in the open box's active value, as in a text field. Select All selects its typed
/// text, so the next character replaces it. Copy puts the value's text, as the box shows it, on the clipboard; Cut does
/// the same and empties a typed value. The document does not change and no undo step is recorded. Returns `None` when
/// the box does not take the command, while it shows no value (measurement labels off and nothing typed), else the
/// result of the edit: one the tool refuses leaves the value, the clipboard and the pastes that wait as they were, and
/// the status bar says why.
fn edit(app: &mut VectorcraftApp, ctx: &egui::Context, id: &str, decimal: char, view: ViewInfo) -> Option<Result<(), String>> {
    let edit = box_edit(id)?;
    // Pastes whose text has come type first. Select All and Cut cancel the others, as typing does. A Copy leaves the
    // ones whose read has started; one that still waits for an earlier Copy's or Cut's formats is canceled, since this
    // Copy replaces them ([`start_reads`]).
    type_finished(app, ctx, decimal, view);
    let cell = active_cell(app, view)?;
    let text = swap_marks(&cell.text, decimal);
    let change = match edit {
        BoxEdit::SelectAll => vectorcraft_tools::value_box::ValueEdit::SelectAll,
        BoxEdit::Copy => {
            ctx.copy_text(text.clone());
            app.canvas.value_copied = Some(text);
            return Some(Ok(()));
        }
        BoxEdit::Cut => vectorcraft_tools::value_box::ValueEdit::Clear,
    };
    match app.session.tool_value_box_edit(change, view) {
        Ok(_) => {
            cancel_pastes(app);
            if edit == BoxEdit::Cut {
                ctx.copy_text(text.clone());
                app.canvas.value_copied = Some(text);
            }
            Some(Ok(()))
        }
        Err(e) => {
            let message = e.to_string();
            super::apply_requests(app, Err(e));
            Some(Err(message))
        }
    }
}

/// Paste and Paste Without Formatting for the open value box: they type in its active value as in a text field, and
/// the document does not change. A Paste its key fired, which [`feed`] already ran in the order of the keys, runs
/// nothing more. Another, from a menu, runs here while the box has the keys, with the bar's own popup left out of the
/// dialog check, and cancels the keyboard pastes still being read. Returns whether the command went to the box; a text
/// field, a dialog or the Type tool with the keys keeps it.
pub(crate) fn paste_command(app: &mut VectorcraftApp, ctx: &egui::Context, fired: &Fired) -> bool {
    if !takes_paste(&fired.command.id) || fired.phase == FirePhase::Release {
        return false;
    }
    if fired.source == FireSource::Key {
        // A deferred shortcut keeps the time its input arrived, even if the box has since closed.
        app.canvas.value_pastes.retain(|(arrival, _)| *arrival >= fired.time);
        if let Some(at) = app.canvas.value_pastes.iter().position(|(arrival, id)| *arrival == fired.time && *id == fired.command.id) {
            app.canvas.value_pastes.remove(at);
            return true;
        }
    }
    if !has_keys_for(app, ctx, fired.source == FireSource::Menu) {
        return false;
    }
    let (decimal, view) = (decimal_sign(&Env::of_root(ctx).units()), app.view_info());
    if fired.source != FireSource::Key {
        type_finished(app, ctx, decimal, view);
        cancel_pastes(app);
    }
    let input = if let Some(content) = &fired.pasted {
        PasteInput::Delivered(content.text.as_deref().map(str::to_owned))
    } else {
        #[cfg(any(windows, test))]
        if fired.source == FireSource::Key
            && let Some(read) = crate::sysclip::shortcut_paste_text(ctx, fired.time)
        {
            let input = captured(read, publishing(app, ctx));
            paste(app, ctx, input, decimal, view);
            return true;
        }
        PasteInput::Clipboard
    };
    paste(app, ctx, input, decimal, view);
    true
}

/// What the status bar says when a paste brings no text for the box.
pub(crate) const NO_TEXT: &str = "The clipboard holds no text to paste";

/// Paste or Paste Without Formatting (`id`) that an automation client invokes as a menu item (`ui.menu.invoke`), as
/// [`paste_command`] runs the menu's: `None` when the box does not have the keys, else an error when the
/// clipboard could not be read or held no text or the box took none of it.
pub(crate) fn menu_paste(app: &mut VectorcraftApp, ctx: &egui::Context, id: &str) -> Option<Result<(), String>> {
    if !takes_paste(id) || !has_keys_for(app, ctx, true) {
        return None;
    }
    let view = app.view_info();
    let decimal = decimal_sign(&Env::of_root(ctx).units());
    type_finished(app, ctx, decimal, view);
    cancel_pastes(app);
    let before = cells(&app.session.overlays(view)).map(<[ValueCell]>::to_vec);
    // A Copy or Cut of the box's value earlier in the pass is not on the system clipboard yet ([`paste`]).
    let text = match app.canvas.value_copied.clone() {
        Some(copied) => Ok(Some(copied)),
        None => app.field_paste_text(),
    };
    let error = match &text {
        Err(error) => Some(format!("Couldn't paste from the clipboard: {error}")),
        Ok(text) => text.as_deref().is_none_or(str::is_empty).then(|| NO_TEXT.to_owned()),
    };
    finish_paste(app, text, decimal, view);
    let changed = cells(&app.session.overlays(app.view_info())).map(<[ValueCell]>::to_vec) != before;
    Some(match (error, changed) {
        (Some(error), _) => Err(error),
        (None, false) => Err("The value box took none of the pasted text".to_owned()),
        (None, true) => Ok(()),
    })
}

/// Types the first line of `input`'s text, trimmed, in the open box's active value, as typed characters: those the
/// value does not take are left out. With no text to paste the status bar says so. While a Copy or Cut is writing its
/// formats, or an earlier paste waits for its text, the paste waits too ([`PendingPaste`]). After a Copy or Cut of the
/// box's value in the same pass, whose text reaches the system clipboard only at the end of the pass, it types that text
/// ([`edit`]), behind any earlier paste that waits.
fn paste(app: &mut VectorcraftApp, ctx: &egui::Context, input: PasteInput, decimal: char, view: ViewInfo) {
    if let Some(copied) = app.canvas.value_copied.clone() {
        let stage = Stage::Read(Ok(Some(copied.into_bytes())));
        app.canvas.value_reads.pending.push(PendingPaste { stage, failed: None, delivered: false, canceled: false });
        return type_finished(app, ctx, decimal, view);
    }
    let latest = app.clipboard_publishing.latest();
    let stage = match input {
        PasteInput::Clipboard if !app.canvas.value_reads.waits() && !publishing(app, ctx) => {
            let text = app.field_paste_text();
            return finish_paste(app, text, decimal, view);
        }
        PasteInput::Clipboard => Stage::Waiting(latest),
        PasteInput::Delivered(_) if publishing(app, ctx) => Stage::Waiting(latest),
        PasteInput::Delivered(text) => Stage::Read(app.event_paste_text(text).map(|text| text.map(String::into_bytes))),
        #[cfg(any(windows, test))]
        PasteInput::Written => Stage::Waiting(latest),
        #[cfg(any(windows, test))]
        PasteInput::Read(read) => app.canvas.value_reads.spawn(ctx, &*app.jobs(), read),
    };
    app.drop_replaced_copy();
    let failed = FailedCopy::latest(app);
    // Only a paste event's text is here already.
    let delivered = matches!(stage, Stage::Read(_));
    app.canvas.value_reads.pending.push(PendingPaste { stage, failed, delivered, canceled: false });
    type_finished(app, ctx, decimal, view);
}

/// Once no Copy or Cut is writing its formats, starts the reads of the pastes that waited for one. A paste that waited
/// for a Copy or Cut that a later one replaced is canceled: the replaced one's formats are never written.
fn start_reads(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let latest = app.clipboard_publishing.latest();
    let pending = &mut app.canvas.value_reads.pending;
    let waited = pending.len();
    pending.retain(|paste| !matches!(paste.stage, Stage::Waiting(copy) if copy != latest));
    if pending.len() < waited {
        app.status(CANCELED);
    }
    if app.clipboard_publishing.is_pending() {
        return;
    }
    for at in 0..app.canvas.value_reads.pending.len() {
        if matches!(app.canvas.value_reads.pending[at].stage, Stage::Waiting(_)) {
            let read = app.read_text_later();
            // After the read is prepared: a host can read the clipboard then.
            app.drop_replaced_copy();
            let stage = app.canvas.value_reads.spawn(ctx, &*app.jobs(), read);
            app.canvas.value_reads.pending[at] = PendingPaste { stage, failed: FailedCopy::latest(app), delivered: false, canceled: false };
        }
    }
}

/// Starts the reads that can start ([`start_reads`]) and types the pastes whose reads have ended, in paste order, so a
/// read that drops a failed Copy or Cut's text does so before the next read uses it.
fn type_finished(app: &mut VectorcraftApp, ctx: &egui::Context, decimal: char, view: ViewInfo) {
    start_reads(app, ctx);
    while let Some((paste, result)) = app.canvas.value_reads.take_finished(true) {
        let text = result.map(|held| read_text(app, held, paste.failed, paste.delivered));
        if !paste.canceled {
            finish_paste(app, text, decimal, view);
        }
    }
}

/// Cancels the pastes that have not typed and says so: an edit, an event the tool host delivers, the box closing and
/// the canvas losing the keys each do. A read that runs goes on, for what it shows of the clipboard ([`PendingPaste`]).
pub(super) fn cancel_pastes(app: &mut VectorcraftApp) {
    let reads = &mut app.canvas.value_reads;
    if !reads.waits() {
        return;
    }
    reads.pending.retain(|paste| !matches!(paste.stage, Stage::Waiting(_)));
    for paste in &mut reads.pending {
        paste.canceled = true;
    }
    app.status(CANCELED);
}

/// What the status bar says when a paste is canceled.
const CANCELED: &str = "The paste was canceled before the clipboard could be read";

/// What a keyboard paste takes from the offer captured at its key: the offer's read, or no text. While a Copy or Cut is
/// still writing its formats (`publishing`), the paste takes the clipboard's text once they are written or have failed,
/// as a paste into a text field does ([`VectorcraftApp::field_paste_text`]).
#[cfg(any(windows, test))]
fn captured(read: Option<crate::sysclip::DeferredClipboardRead>, publishing: bool) -> PasteInput {
    match read {
        _ if publishing => PasteInput::Written,
        Some(read) => PasteInput::Read(read),
        None => PasteInput::Delivered(None),
    }
}

/// Whether a Copy or Cut is writing its formats, or was when this frame's tick began: a write the tick finished came
/// after the offer a paste key captured, as for a paste into a text field
/// ([`VectorcraftApp::write_formats_before_text_input`]).
fn publishing(app: &VectorcraftApp, ctx: &egui::Context) -> bool {
    app.clipboard_publishing.is_pending() || ctx.data(|d| d.get_temp::<bool>(egui::Id::unique("clipboard.pending-at-tick"))).unwrap_or(false)
}

/// A Copy or Cut whose formats could not be written, as it was when a paste's read started: a later Copy or Cut does not
/// change what that paste types.
struct FailedCopy {
    /// The copy's number.
    copied: u64,
    /// The clipboard's text when the write failed.
    held: Option<Vec<u8>>,
    /// The copy's text, if it has any.
    text: Option<String>,
}

impl FailedCopy {
    /// The latest Copy or Cut, if its formats could not be written ([`VectorcraftApp::unwritten_copy_unchecked`]).
    fn latest(app: &VectorcraftApp) -> Option<Self> {
        let copy = app.unwritten_copy_unchecked()?;
        Some(Self { copied: copy.copied, held: copy.held.map(<[u8]>::to_vec), text: copy.text.map(str::to_owned) })
    }
}

/// The text a finished read of `held` types, for a paste whose read started while `failed` was the latest Copy or Cut
/// and its formats could not be written. While the clipboard still holds the text it held when the write failed, that
/// copy's text, or nothing when it has none, as [`VectorcraftApp::field_paste_text`] gives a text field. Other text
/// there drops that copy, for the pastes after this one too. A Copy or Cut that failed after the read started leaves
/// the read's text as it is. `delivered`: a paste event brought `held`, with LF line ends for the clipboard's CRLF. A
/// read of the clipboard has its own line ends, so other line ends there are other text.
fn read_text(app: &mut VectorcraftApp, held: Option<Vec<u8>>, failed: Option<FailedCopy>, delivered: bool) -> Option<String> {
    // Something else may have dropped the copy since, with no later Copy or Cut.
    let dropped = |copied| app.clipboard_publishing.latest() == copied && app.unwritten_copy_unchecked().is_none();
    if let Some(failed) = failed.filter(|failed| !dropped(failed.copied)) {
        let same = match (&held, &failed.held) {
            (Some(now), Some(then)) if delivered => std::str::from_utf8(now).is_ok_and(|now| crate::fields::is_held(now, then)),
            (now, then) => now == then,
        };
        if same {
            return Some(failed.text.unwrap_or_default());
        }
        // As `holds_unwritten_copy`: only other text shows another app's copy.
        if held.is_some() {
            app.forget_unwritten_copy(failed.copied);
            for paste in &mut app.canvas.value_reads.pending {
                paste.failed.take_if(|later| later.copied == failed.copied);
            }
        }
    }
    held.and_then(|data| String::from_utf8(data).ok())
}

/// Types the completed read or reports why the clipboard could not be read.
fn finish_paste(app: &mut VectorcraftApp, text: Result<Option<String>, String>, decimal: char, view: ViewInfo) {
    let text = match text {
        Ok(text) => text,
        Err(error) => {
            app.status(format!("Couldn't paste from the clipboard: {error}"));
            return;
        }
    };
    let Some(text) = text.filter(|text| !text.is_empty()) else {
        app.status(NO_TEXT);
        return;
    };
    let line = swap_marks(text.lines().next().unwrap_or_default().trim(), decimal);
    let r = app.session.tool_text(&line, view);
    super::apply_requests(app, r);
}

/// A finished text read: the clipboard's text as read ([`read_text`]), or why it could not be read.
type ReadText = Result<Option<Vec<u8>>, String>;

/// How far a paste that has not typed has come: [`start_reads`] takes it from `Waiting` to `Reading`, and
/// [`PendingPaste::finished`] from there to `Read`.
enum Stage {
    /// The Copy or Cut of this number, the latest at the paste, is still writing its formats; the read starts when it has
    /// ended.
    Waiting(u64),
    /// A worker reads the clipboard's text.
    Reading(std::sync::mpsc::Receiver<ReadText>),
    /// The text is here, behind an earlier paste's.
    Read(ReadText),
}

/// A paste into the value box that has not typed.
struct PendingPaste {
    stage: Stage,
    /// The failed Copy or Cut that was the latest when the read started ([`read_text`]).
    failed: Option<FailedCopy>,
    /// Whether a paste event brought the text, not a read of the clipboard ([`read_text`]).
    delivered: bool,
    /// Canceled ([`cancel_pastes`]): its read types nothing, and only shows whether another app has copied since a failed
    /// Copy or Cut.
    canceled: bool,
}

impl PendingPaste {
    /// The read's result once it has ended.
    fn finished(&self) -> Option<ReadText> {
        use std::sync::mpsc::TryRecvError;

        match &self.stage {
            Stage::Read(result) => Some(result.clone()),
            Stage::Reading(read) => match read.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Disconnected) => Some(Err("Clipboard text read stopped".into())),
                Err(TryRecvError::Empty) => None,
            },
            Stage::Waiting(_) => None,
        }
    }
}

/// The pastes into the value box that have not typed, in the order they were pressed.
#[derive(Default)]
pub(crate) struct ValueReads {
    lane: crate::background::Lane,
    pending: Vec<PendingPaste>,
}

impl ValueReads {
    /// Whether a paste that is not canceled waits for its text.
    fn waits(&self) -> bool {
        self.pending.iter().any(|paste| !paste.canceled)
    }

    /// Runs `read` on a worker, which wakes the input viewport when it ends.
    fn spawn(&self, ctx: &egui::Context, jobs: &dyn craft::host::Jobs, mut read: crate::sysclip::DeferredClipboardRead) -> Stage {
        use craft::platform::clipboard::TEXT;

        let (send, receive) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        let viewport = ctx.viewport_id();
        self.lane.push(
            jobs,
            "clipboard-value-text",
            Box::new(move |_| {
                let result = read(&[TEXT]).map(|text| text.map(|f| f.data)).map_err(|error| error.to_string());
                let _ = send.send(result);
                ctx.request_repaint_of(viewport);
            }),
        );
        Stage::Reading(receive)
    }

    /// Removes the next paste whose read has ended: any canceled one and, with `typing`, the first that is not canceled.
    fn take_finished(&mut self, typing: bool) -> Option<(PendingPaste, ReadText)> {
        for at in 0..self.pending.len() {
            let paste = &self.pending[at];
            if !paste.canceled && !typing {
                return None;
            }
            if let Some(result) = paste.finished() {
                return Some((self.pending.remove(at), result));
            }
            if !paste.canceled {
                return None;
            }
        }
        None
    }
}

/// The decimal sign the length fields write.
fn decimal_sign(units: &Units) -> char {
    units.number_ungrouped(0.5, 1..=1).chars().find(|c| !c.is_alphanumeric()).unwrap_or('.')
}

/// `text` between the box's own marks, a decimal point and a grouping comma, and the marks of a locale whose decimal
/// sign is `decimal`: with a decimal comma, the two change places. The same change goes both ways.
fn swap_marks(text: &str, decimal: char) -> String {
    if decimal != ',' {
        return text.to_owned();
    }
    text.chars()
        .map(|c| match c {
            '.' => ',',
            ',' => '.',
            c => c,
        })
        .collect()
}

/// The box among `overlays`: its cells.
pub(crate) fn cells(overlays: &[Overlay]) -> Option<&[ValueCell]> {
    overlays.iter().find_map(|o| match o {
        Overlay::ValueBox { cells, .. } => Some(cells.as_slice()),
        _ => None,
    })
}

/// A cell as a screen reader says it: `Diameter 30 mm`, with `selected` after a typed value the next character
/// replaces.
fn spoken(cell: &ValueCell, decimal: char) -> String {
    let mut said = format!("{} {}", crate::i18n::t(cell.name), swap_marks(&cell.text, decimal));
    if cell.invalid {
        said = format!("{said}, {}", tl!("not a valid value"));
    }
    if cell.typed && cell.selected { format!("{said}, {}", tl!("selected")) } else { said }
}

/// Announces the active value of the box among `overlays` when the box opened, its typed text changed, its typed text
/// was selected or another value became active since the last call. A value that follows the pointer is not announced
/// again.
pub(super) fn announce(app: &mut VectorcraftApp, ctx: &egui::Context, units: &Units, overlays: &[Overlay]) {
    let Some(cell) = cells(overlays).and_then(|cells| cells.iter().find(|c| c.active)) else {
        app.canvas.value_said = None;
        return;
    };
    let now = (cell.name, cell.typed.then(|| cell.text.clone()), cell.invalid, cell.typed && cell.selected);
    if app.canvas.value_said.as_ref() != Some(&now) {
        craft::ui::runtime::access::announce(ctx, spoken(cell, decimal_sign(units)), Politeness::Polite);
        app.canvas.value_said = Some(now);
    }
}

/// What [`announce`] said last: the value's name, its typed text, whether it gives nothing to draw and whether that
/// text is selected.
pub(crate) type Said = (&'static str, Option<String>, bool, bool);

/// Shows the value box among `overlays`, over the canvas of `rect`.
pub(super) fn show(ui: &mut egui::Ui, rect: Rect, overlays: &[Overlay]) {
    let Some(Overlay::ValueBox { cells, from, to, room }) = overlays.iter().find(|o| matches!(o, Overlay::ValueBox { .. })) else { return };
    let decimal = decimal_sign(&Env::of(ui).units());
    let name = cells.iter().map(|c| spoken(c, decimal)).collect::<Vec<_>>().join(", ");
    let shown = Shown { common: Common::new(), cells, decimal, from: *from, to: *to, room: *room }.label(name);
    ui.push_id("tool-value-box", |ui| shown.show_at(ui, rect));
}

/// Where a box of `size` goes on the canvas `canvas`: by the middle of the circle `room`, on the upper side of the line
/// from `from` to `to`, when it fits inside the circle there; else beside `to`. It keeps `gap` from the line and covers
/// neither point where there is a place that does not.
fn place(size: Vec2, from: Pos2, to: Pos2, room: Option<(Pos2, f32)>, canvas: Rect, gap: f32) -> Rect {
    let clear = |r: &Rect| !r.expand(gap / 2.0).contains(from) && !r.expand(gap / 2.0).contains(to);
    if let Some((c, radius)) = room {
        let along = (to - from).normalized();
        let up = if along.x >= 0.0 { Vec2::new(along.y, -along.x) } else { Vec2::new(-along.y, along.x) };
        let half = (up.x.abs() * size.x + up.y.abs() * size.y) / 2.0;
        let r = Rect::from_center_size(c + up * (gap + half), size);
        let corners = [r.left_top(), r.right_top(), r.left_bottom(), r.right_bottom()];
        if corners.iter().all(|p| p.distance(c) <= radius) && canvas.contains_rect(r) && clear(&r) {
            return r;
        }
    }
    let beside = |x: f32, y: f32| {
        let at = to
            + Vec2::new(
                if x > 0.0 { BADGE_OFFSET.x } else { -BADGE_OFFSET.x - size.x },
                if y > 0.0 { BADGE_OFFSET.y } else { -BADGE_OFFSET.y - size.y },
            );
        Rect::from_min_size(at, size)
    };
    let inside = |r: Rect| {
        let shift = |lo: f32, hi: f32, min: f32, max: f32| (min - lo).max(0.0) - (hi - max).max(0.0);
        r.translate(Vec2::new(shift(r.left(), r.right(), canvas.left(), canvas.right()), shift(r.top(), r.bottom(), canvas.top(), canvas.bottom())))
    };
    let sides = [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)].map(|(x, y)| beside(x, y));
    let fits = sides.iter().copied().find(|r| canvas.contains_rect(*r) && clear(r));
    // With no such place, as at a corner of the canvas, past both points.
    let both = Rect::from_two_pos(from, to);
    let past = [
        Rect::from_min_size(Pos2::new(both.right() + BADGE_OFFSET.x, both.top()), size),
        Rect::from_min_size(Pos2::new(both.left() - BADGE_OFFSET.x - size.x, both.top()), size),
        Rect::from_min_size(Pos2::new(both.left(), both.bottom() + BADGE_OFFSET.y), size),
        Rect::from_min_size(Pos2::new(both.left(), both.top() - BADGE_OFFSET.y - size.y), size),
    ];
    fits.or_else(|| sides.into_iter().chain(past).map(inside).find(clear)).unwrap_or_else(|| inside(sides[0]))
}

/// The look of the box.
#[derive(Clone, Debug, PartialEq, ComponentStyle)]
#[non_exhaustive]
pub struct ValueBoxStyle {
    #[style(metrics)]
    metrics: Metrics,
    name: StyleColor,
    ink: StyleColor,
    /// Behind the text the next character replaces, and that text.
    selection: StyleColor,
    selected_ink: StyleColor,
    caret: StyleColor,
    edge: StyleColor,
    invalid: StyleColor,
    pad: Vec2,
    gap: f32,
    radius: CornerRadius,
}

/// The box: the first value, the active one and the typed ones, each a name and a text.
#[derive(craft::ui::contract::Component, craft::ui::contract::Props)]
#[component(canvas_control)]
struct Shown<'a> {
    #[common]
    common: Common,
    cells: &'a [ValueCell],
    decimal: char,
    from: craft_geom::Point,
    to: craft_geom::Point,
    room: Option<(craft_geom::Point, f64)>,
}

impl Component for Shown<'_> {
    const ROLE: Role = Role::GROUP;
    const INPUT: Input = Input::Display;
    const PARTS: bool = false;
    const STOPS: bool = false;
    const OVERLAYS: bool = false;
    type Style = ValueBoxStyle;
    type Output = Response;

    fn style(cx: &StyleCx<'_>, _: ShownStyleKey) -> ValueBoxStyle {
        let tokens = cx.tokens;
        ValueBoxStyle {
            metrics: Metrics::new(),
            name: cx.color(tokens.color.text.muted),
            ink: cx.color(tokens.color.text.normal),
            selection: cx.color(tokens.color.state.text_selection),
            selected_ink: cx.color(tokens.color.state.text_selection_ink),
            caret: cx.color(tokens.color.overlay.caret),
            edge: cx.color(tokens.color.line.focus),
            invalid: cx.color(tokens.color.status.bad.text),
            pad: Vec2::new(tokens.space.pad.control, tokens.space.gap.tight),
            gap: tokens.space.gap.stack,
            radius: UiTokens::corner(tokens.shape.radius.control),
        }
    }

    fn measure(&mut self, _: &MeasureCx<'_, Self>) -> Vec2 {
        Vec2::ZERO
    }

    fn paint(&mut self, ui: &mut PaintUi<'_>, cx: &Cx<'_, Self>) {
        let Some(space) = canvas_space(&cx.env) else { return };
        let (view, style, draw) = (&space.view, &cx.style, ui.draw());
        let run = |text: &str, color: StyleColor| draw.layout(&TextRun::new(text.to_owned()).role(TypeRole::Body).color(color), f32::INFINITY);
        let cells: Vec<_> = self
            .cells
            .iter()
            .enumerate()
            .filter(|(i, c)| *i == 0 || c.active || c.typed)
            .map(|(_, c)| {
                let ink = match (c.invalid, c.selected) {
                    (_, true) => style.selected_ink,
                    (true, false) => style.invalid,
                    (false, false) => style.ink,
                };
                (c, run(crate::i18n::t(c.name), style.name), run(&swap_marks(&c.text, self.decimal), ink))
            })
            .collect();
        let field = |text: f32| text + 2.0 * style.pad.y;
        let width: f32 = cells.iter().map(|(_, name, text)| name.size().x + style.gap + field(text.size().x)).sum::<f32>()
            + style.gap * cells.len().saturating_sub(1) as f32;
        let height = cells.iter().map(|(_, name, text)| name.size().y.max(text.size().y)).fold(0.0, f32::max);
        let size = Vec2::new(width + 2.0 * style.pad.x, height + 4.0 * style.pad.y);
        let room = self.room.map(|(c, r)| (view.to_screen(c), (r * view.zoom) as f32));
        let r = place(size, view.to_screen(self.from), view.to_screen(self.to), room, view.rect, style.gap);
        draw.surface(r, SurfaceKind::Popup, craft::ui::style::Corners::All);
        let mut x = r.left() + style.pad.x;
        for (cell, name, text) in &cells {
            draw.galley(Pos2::new(x, r.center().y - name.size().y / 2.0), name);
            x += name.size().x + style.gap;
            let frame = Rect::from_min_size(Pos2::new(x, r.top() + style.pad.y), Vec2::new(field(text.size().x), r.height() - 2.0 * style.pad.y));
            let at = Pos2::new(x + style.pad.y, r.center().y - text.size().y / 2.0);
            if cell.selected {
                draw.fill(&PaintShape::Rect(Rect::from_min_size(at, text.size()), CornerRadius::ZERO), style.selection);
            }
            draw.galley(at, text);
            if cell.active && !cell.selected {
                let end = at.x + text.size().x;
                draw.stroke_path(vec![Pos2::new(end, at.y), Pos2::new(end, at.y + text.size().y)], StrokeWidth::Thin, style.caret);
            }
            let (edge, width) = if cell.invalid { (style.invalid, StrokeWidth::Medium) } else { (style.edge, StrokeWidth::Thin) };
            if cell.active || cell.invalid {
                draw.stroke(&PaintShape::Rect(frame, style.radius), width, edge);
            }
            x = frame.right() + style.gap;
        }
    }

    /// Each value is a text input; the one typing goes to is the current one and says so.
    fn access(&self, access: &mut Access, _: &Cx<'_, Self>) {
        for (cell, i) in self.cells.iter().zip(0u64..) {
            let node = access.node(CELL.at(i), Role::TEXT_INPUT);
            node.name = Name::Text(crate::i18n::t(cell.name).to_string());
            node.value(swap_marks(&cell.text, self.decimal)).current(cell.active);
            node.description = cell.active.then(|| tl!("Takes what you type").to_string());
        }
    }

    fn finish(self, cx: Cx<'_, Self>) -> Response {
        cx.response.clone()
    }
}

#[cfg(test)]
mod tests;
