//! The on-canvas value box of a drawing tool ([`vectorcraft_tools::value_box`]): the keys typed for it and how it is
//! shown.
//!
//! The canvas keeps the focus while the box is open, so the tool's other keys, the view keys and the pointer work as
//! without it. [`note_keys`] reads the window's text, Backspace, Tab and pastes before the framework routes them, in the
//! order they came. [`feed`] gives keys up to the first barrier to the open box when the pass starts. After each
//! delivered Enter, Escape or primary button event, its barrier is removed and keys up to the next barrier reach the
//! open box. The Paste command a paste key fires then runs nothing more ([`paste_command`]); a menu's Paste types in
//! the box there.
//! A screen reader hears the box when it opens, after each typed change and when Tab moves to another value
//! ([`announce`]), not while the pointer moves; the box is also a group in the access tree, with a text input for each
//! value, the one typing goes to marked current.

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
    /// whose formats could not be written, gives its text instead ([`VectorcraftApp::event_paste_text`]).
    Delivered(Option<String>),
    /// With no text on the clipboard, the text of a Copy or Cut whose formats could not be written ([`textless_paste`]).
    #[cfg(any(windows, test))]
    Copied(Option<String>),
    /// The deferred text read from the offer Windows captured at the key press.
    #[cfg(any(windows, test))]
    Read(crate::sysclip::DeferredClipboardRead),
}

/// Whether command `id` is Paste or Paste Without Formatting, which the open box takes as a text field does.
pub(crate) fn takes_paste(id: &str) -> bool {
    matches!(id, "edit.paste" | "edit.pasteWithoutFormatting")
}

/// The paste command a press of `key` with `modifiers` is bound to, if it is Paste or Paste Without Formatting.
fn paste_chord(ctx: &egui::Context, key: Key, modifiers: egui::Modifiers) -> Option<String> {
    let chord = crate::keymap::chord_of_press(key, modifiers, crate::keymap::platform())?;
    let command = craft::ui::runtime::commands::holder(ctx, &chord)?;
    takes_paste(&command.id).then_some(command.id)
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
    if raw.viewport_id != host.key_window() || host.typing() || app.dialog_has_keys() || crate::menus::home_covers_document(app) {
        #[cfg(any(windows, test))]
        app.canvas.value_reads.pending.clear();
        app.canvas.value_keys.clear();
        return;
    }
    if !raw.focused {
        #[cfg(any(windows, test))]
        app.canvas.value_reads.pending.clear();
    }
    if !app.session.tool_value_box_open() {
        #[cfg(any(windows, test))]
        app.canvas.value_reads.pending.clear();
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
            _ => {}
        }
    }
}

/// Gives the keys [`note_keys`] kept, up to the first Enter, Escape or primary button event, to the open box when the
/// canvas `canvas` has the keys. Tab goes to the box only while the canvas itself has the focus: with nothing focused
/// it moves the focus into the window. The barrier stays until its event is delivered. The text the box took, in lowercase.
pub(super) fn feed(app: &mut VectorcraftApp, ui: &egui::Ui, canvas: egui::Id, has_keys: bool, view: ViewInfo) -> String {
    let mut taken = String::new();
    if !has_keys {
        #[cfg(any(windows, test))]
        app.canvas.value_reads.pending.clear();
        return taken;
    }
    let decimal = decimal_sign(&Env::of(ui).units());
    #[cfg(any(windows, test))]
    {
        let editing = app.canvas.value_keys.iter().any(|key| !matches!(key, ValueKey::Paste { .. }));
        take_reads(app, editing, decimal, view);
    }
    // Keep the offer even when a host event holds the paste until a later pass.
    #[cfg(any(windows, test))]
    if app.canvas.value_keys.iter().any(|key| matches!(key, ValueKey::Paste { input: PasteInput::Clipboard, .. })) {
        let textless = textless_paste(app);
        let publishing = publishing(app, ui.ctx());
        for key in &mut app.canvas.value_keys {
            if let ValueKey::Paste { arrival, input, .. } = key
                && matches!(input, PasteInput::Clipboard)
                && let Some(read) = crate::sysclip::shortcut_paste_text(ui.ctx(), *arrival)
            {
                *input = captured(read, textless.as_ref(), publishing);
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
            ValueKey::Text(text) => {
                let text = swap_marks(&text, decimal);
                if !app.session.tool_value_box_takes(&text) {
                    continue;
                }
                taken.push_str(&text.to_lowercase());
                app.session.tool_typed_text(&text, view)
            }
            ValueKey::Erase => app.session.tool_key(ToolKey::Backspace, Mods::default(), view),
            ValueKey::Next { back } if focused => app.session.tool_key(ToolKey::Tab, Mods { shift: back, ..Mods::default() }, view),
            ValueKey::Next { .. } | ValueKey::Host(_) | ValueKey::Pointer { .. } => continue,
        };
        super::apply_requests(app, r);
    }
    taken
}

/// Whether the active tool's value box is open and has the keys: the canvas has them ([`keys_on_canvas`]), the Home
/// screen does not cover it, and no text field, dialog or Type tool edit has them.
pub(crate) fn has_keys(app: &mut VectorcraftApp, ctx: &egui::Context) -> bool {
    !WindowHost::of(ctx).typing()
        && !app.dialog_has_keys()
        && !crate::menus::home_covers_document(app)
        && !app.session.tool_wants_text()
        && app.session.tool_value_box_open()
        && keys_on_canvas(app, ctx)
}

/// Whether the keys are on the current document window's canvas: nothing or that canvas has the focus. While the menu
/// bar is open or has the keys, whether they were on the canvas after the last pass without it ([`note_has_keys`]).
fn keys_on_canvas(app: &VectorcraftApp, ctx: &egui::Context) -> bool {
    if craft::ui::menu::bar::is_focused(ctx) || craft::ui::menu::bar::is_open(ctx) {
        return ctx.data(|data| data.get_temp::<bool>(egui::Id::unique(ON_CANVAS))).unwrap_or(false);
    }
    let canvas = crate::doc_windows::current(app).map(super::canvas_id);
    ctx.memory(|m| m.focused()).is_none_or(|id| Some(id) == canvas)
}

/// Where each pass saves [`has_keys`] ([`note_has_keys`]).
const HAS_KEYS: &str = "vectorcraft.value-box.has-keys";

/// Where each pass without the menu bar saves [`keys_on_canvas`] ([`note_has_keys`]).
const ON_CANVAS: &str = "vectorcraft.value-box.keys-on-canvas";

/// Saves after the window's pass whether the box has the keys, for a paste the host takes between passes
/// ([`had_keys`]), and, while the menu bar is neither open nor focused, whether the canvas has them, for a menu's Paste
/// ([`keys_on_canvas`]). The keys [`note_keys`] kept in a pass that ends with the Home screen over the canvas are dropped,
/// so the box does not take them once the document shows again.
pub(crate) fn note_has_keys(app: &mut VectorcraftApp, ctx: &egui::Context) {
    if crate::menus::home_covers_document(app) {
        app.canvas.value_keys.clear();
    }
    let has = has_keys(app, ctx);
    if !craft::ui::menu::bar::is_focused(ctx) && !craft::ui::menu::bar::is_open(ctx) {
        let on_canvas = keys_on_canvas(app, ctx);
        ctx.data_mut(|data| data.insert_temp(egui::Id::unique(ON_CANVAS), on_canvas));
    }
    ctx.data_mut(|data| data.insert_temp(egui::Id::unique(HAS_KEYS), has));
}

/// Whether the box had the keys after the last pass ([`note_has_keys`]).
pub(crate) fn had_keys(ctx: &egui::Context) -> bool {
    ctx.data(|data| data.get_temp::<bool>(egui::Id::unique(HAS_KEYS))).unwrap_or(false)
}

/// Paste and Paste Without Formatting for the open value box: they type in its active value as in a text field, and
/// the document does not change. A Paste its key fired, which [`feed`] already ran in the order of the keys, runs
/// nothing more. Another, from a menu, runs here while the box has the keys ([`has_keys`]). Returns whether the command
/// went to the box; a text field, a dialog or the Type tool with the keys keeps it.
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
    if !has_keys(app, ctx) {
        return false;
    }
    let input = if let Some(content) = &fired.pasted {
        PasteInput::Delivered(content.text.as_deref().map(str::to_owned))
    } else {
        #[cfg(any(windows, test))]
        if fired.source == FireSource::Key
            && let Some(read) = crate::sysclip::shortcut_paste_text(ctx, fired.time)
        {
            let input = captured(read, textless_paste(app).as_ref(), publishing(app, ctx));
            paste(app, ctx, input, decimal_sign(&Env::of_root(ctx).units()), app.view_info());
            return true;
        }
        PasteInput::Clipboard
    };
    paste(app, ctx, input, decimal_sign(&Env::of_root(ctx).units()), app.view_info());
    true
}

/// What the status bar says when a paste brings no text for the box.
pub(crate) const NO_TEXT: &str = "The clipboard holds no text to paste";

/// Paste or Paste Without Formatting (`id`) that an automation client invokes as a menu item (`ui.menu.invoke`), as
/// [`paste_command`] runs the menu's: `None` when the box does not have the keys ([`has_keys`]), else an error when the
/// clipboard could not be read or held no text or the box took none of it.
pub(crate) fn menu_paste(app: &mut VectorcraftApp, ctx: &egui::Context, id: &str) -> Option<Result<(), String>> {
    if !takes_paste(id) || !has_keys(app, ctx) {
        return None;
    }
    let view = app.view_info();
    let decimal = decimal_sign(&Env::of_root(ctx).units());
    #[cfg(any(windows, test))]
    take_reads(app, true, decimal, view);
    let before = cells(&app.session.overlays(view)).map(<[ValueCell]>::to_vec);
    let text = app.field_paste_text();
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
/// value does not take are left out. With no text to paste the status bar says so. A paste that types at once first
/// types the earlier keyboard pastes whose reads have finished and cancels the others ([`take_reads`]), so none of
/// them types after it.
fn paste(app: &mut VectorcraftApp, ctx: &egui::Context, input: PasteInput, decimal: char, view: ViewInfo) {
    #[cfg(any(windows, test))]
    if let PasteInput::Read(read) = input {
        if let Some(ctx) = app.ui_ctx.clone() {
            let jobs = app.jobs();
            let copied = app.unwritten_copy_unchecked().map(|copy| copy.copied);
            app.canvas.value_reads.start(&ctx, &*jobs, read, copied);
        }
        return;
    }
    #[cfg(any(windows, test))]
    take_reads(app, true, decimal, view);
    let text = match input {
        PasteInput::Clipboard => app.field_paste_text(),
        PasteInput::Delivered(text) => app.event_paste_text(ctx, text),
        #[cfg(any(windows, test))]
        PasteInput::Copied(text) => Ok(text),
        #[cfg(any(windows, test))]
        PasteInput::Read(_) => return,
    };
    finish_paste(app, text, decimal, view);
}

/// Types the reads of earlier keyboard pastes that have finished, in paste order, so a read that drops a failed Copy or
/// Cut's text does so before the next read uses it. With `cancel`, as before an edit, drops the reads still running and
/// says so ([`ValueReads::finish`]).
#[cfg(any(windows, test))]
fn take_reads(app: &mut VectorcraftApp, cancel: bool, decimal: char, view: ViewInfo) {
    if app.canvas.value_reads.pending.is_empty() {
        return;
    }
    let open = app.session.tool_value_box_open();
    let (completed, dropped) = app.canvas.value_reads.finish(open, cancel);
    for (result, copied) in completed {
        let text = result.map(|held| read_text(app, held, copied));
        finish_paste(app, text, decimal, view);
    }
    if dropped > 0 {
        app.status("The paste was canceled before the clipboard could be read");
    }
}

/// The text a paste takes when the clipboard holds no text: that of a Copy or Cut whose formats could not be written
/// while the clipboard held no text, empty when that copy has none ([`VectorcraftApp::field_paste_text`]).
#[cfg(any(windows, test))]
fn textless_paste(app: &VectorcraftApp) -> Option<String> {
    app.unwritten_copy_unchecked().filter(|copy| copy.held.is_none()).map(|copy| copy.text.unwrap_or_default().to_owned())
}

/// What a keyboard paste takes from the offer captured at its key: the offer's read, or with no text on the clipboard,
/// `textless` ([`textless_paste`]). While a Copy or Cut is still writing its formats (`publishing`), the paste takes the
/// clipboard's text once they are written or have failed, as a paste into a text field does
/// ([`VectorcraftApp::field_paste_text`]).
#[cfg(any(windows, test))]
fn captured(read: Option<crate::sysclip::DeferredClipboardRead>, textless: Option<&String>, publishing: bool) -> PasteInput {
    match (read, textless) {
        _ if publishing => PasteInput::Clipboard,
        (Some(read), _) => PasteInput::Read(read),
        (None, textless) => PasteInput::Copied(textless.cloned()),
    }
}

/// Whether a Copy or Cut is writing its formats, or was when this frame's tick began: a write the tick finished came
/// after the offer a paste key captured, as for a paste into a text field
/// ([`VectorcraftApp::write_formats_before_text_input`]).
#[cfg(any(windows, test))]
fn publishing(app: &VectorcraftApp, ctx: &egui::Context) -> bool {
    app.clipboard_publishing.is_pending() || ctx.data(|d| d.get_temp::<bool>(egui::Id::unique("clipboard.pending-at-tick"))).unwrap_or(false)
}

/// The text a finished read of `held` types, for a paste pressed while `copied` was the number of the latest Copy or
/// Cut whose formats could not be written. While that copy is still the latest and the clipboard still holds the text
/// it held when the write failed, that copy's text, or nothing when it has none, as
/// [`VectorcraftApp::field_paste_text`] gives a text field; other text there drops that copy. A Copy or Cut after the
/// press leaves the read's text as it is.
#[cfg(any(windows, test))]
fn read_text(app: &mut VectorcraftApp, held: Option<Vec<u8>>, copied: Option<u64>) -> Option<String> {
    let newer = match app.unwritten_copy_unchecked().filter(|copy| Some(copy.copied) == copied) {
        Some(copy) if copy.held == held.as_deref() => return Some(copy.text.unwrap_or_default().to_owned()),
        // As `holds_unwritten_copy`: only other text shows another app's copy.
        Some(copy) => held.is_some().then_some(copy.copied),
        None => None,
    };
    if let Some(copied) = newer {
        app.forget_unwritten_copy(copied);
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
#[cfg(any(windows, test))]
type ReadText = Result<Option<Vec<u8>>, String>;

/// A text read in flight for the current box, with the number of the failed Copy or Cut that was the latest when its
/// paste was pressed ([`read_text`]).
#[cfg(any(windows, test))]
type TextRead = (std::sync::mpsc::Receiver<ReadText>, Option<u64>);

/// Pending Windows text reads, served in shortcut order.
#[cfg(any(windows, test))]
#[derive(Default)]
pub(crate) struct ValueReads {
    lane: crate::background::Lane,
    pending: std::collections::VecDeque<TextRead>,
}

#[cfg(any(windows, test))]
impl ValueReads {
    /// Runs the captured offer's read on a worker and wakes the input viewport. `copied` is the number of the latest
    /// Copy or Cut whose formats could not be written, if any.
    fn start(&mut self, ctx: &egui::Context, jobs: &dyn craft::host::Jobs, mut read: crate::sysclip::DeferredClipboardRead, copied: Option<u64>) {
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
        self.pending.push_back((receive, copied));
    }

    /// Takes completed reads before the next edit. An edit cancels unfinished reads as in a text editor.
    /// Returns the completed reads, each with its failed Copy or Cut's number, and how many unfinished ones were dropped.
    fn finish(&mut self, open: bool, editing: bool) -> (Vec<(ReadText, Option<u64>)>, usize) {
        use std::sync::mpsc::TryRecvError;

        let mut completed = Vec::new();
        if open {
            while let Some((first, copied)) = self.pending.front() {
                completed.push((
                    match first.try_recv() {
                        Ok(result) => result,
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => Err("Clipboard text read stopped".into()),
                    },
                    *copied,
                ));
                self.pending.pop_front();
            }
        }
        let dropped = if editing || !open { self.pending.drain(..).count() } else { 0 };
        (completed, dropped)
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
fn cells(overlays: &[Overlay]) -> Option<&[ValueCell]> {
    overlays.iter().find_map(|o| match o {
        Overlay::ValueBox { cells, .. } => Some(cells.as_slice()),
        _ => None,
    })
}

/// A cell as a screen reader says it: `Diameter 30 mm`.
fn spoken(cell: &ValueCell, decimal: char) -> String {
    let said = format!("{} {}", crate::i18n::t(cell.name), swap_marks(&cell.text, decimal));
    if cell.invalid { format!("{said}, {}", tl!("not a valid value")) } else { said }
}

/// Announces the active value of the box among `overlays` when the box opened, its typed text changed or another value
/// became active since the last call. A value that follows the pointer is not announced again.
pub(super) fn announce(app: &mut VectorcraftApp, ctx: &egui::Context, units: &Units, overlays: &[Overlay]) {
    let Some(cell) = cells(overlays).and_then(|cells| cells.iter().find(|c| c.active)) else {
        app.canvas.value_said = None;
        return;
    };
    let now = (cell.name, cell.typed.then(|| cell.text.clone()), cell.invalid);
    if app.canvas.value_said.as_ref() != Some(&now) {
        craft::ui::runtime::access::announce(ctx, spoken(cell, decimal_sign(units)), Politeness::Polite);
        app.canvas.value_said = Some(now);
    }
}

/// What [`announce`] said last: the value's name, its typed text and whether it gives nothing to draw.
pub(crate) type Said = (&'static str, Option<String>, bool);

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
