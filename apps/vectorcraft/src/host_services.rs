use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

use craft::dialogs::ShowHook;
use craft::dialogs::service::{ExtensionPolicy, FilePanels, FileService};
use craft::host::Wake;
use craft::platform::clipboard::ClipboardBackend;
use craft::ui::runtime::pen::PenSource;
use vectorcraft_ui_egui::hang_beacon::{Activity, BEACON, Beacon};
use vectorcraft_ui_egui::{LaunchEnd, Launches, OpenedFile};

#[cfg(target_os = "macos")]
use super::mac_tablet;
#[cfg(target_os = "linux")]
use super::tablet;
use super::tablet::WaylandPenStart;
#[cfg(all(windows, not(target_vendor = "win7")))]
use super::windows_stylus;
use super::{Services, clipboard, fileio, printing};

/// The main window, which the pen reader looks at to tell an X11 window from a Wayland one.
pub(crate) type Parent = Option<std::sync::Arc<winit::window::Window>>;

/// Routes a paste after the events that can change its keyboard focus have run.
#[cfg(any(windows, test))]
#[derive(Default)]
pub(crate) struct WindowsClipboardKeys {
    deferred: egui::ViewportIdMap<DeferredClipboardKeys>,
    editor_copies: egui::ViewportIdMap<EditorCopy>,
    native_pending: egui::ViewportIdMap<KeyReceipts>,
    native_ready: egui::ViewportIdMap<KeyReceipts>,
}

/// A Copy or Cut delivered to a text field or to a drawing tool's open value box.
#[cfg(any(windows, test))]
struct EditorCopy {
    value_box: bool,
    /// The clipboard once its text was published.
    offer: Option<Arc<clipboard::ClipboardStamp>>,
}

#[cfg(any(windows, test))]
pub(crate) type KeyReceipts = Vec<Option<clipboard::ClipboardStamp>>;

#[cfg(windows)]
thread_local! {
    pub(crate) static CLIPBOARD_KEYS: std::cell::RefCell<WindowsClipboardKeys> = Default::default();
}

#[cfg(any(windows, test))]
struct DeferredClipboardKeys {
    resume: u64,
    events: Vec<egui::Event>,
    pastes: Vec<Option<PasteKey>>,
}

#[cfg(any(windows, test))]
struct PasteKey {
    offer: Option<Arc<clipboard::ClipboardStamp>>,
    follows_copy: bool,
}

#[cfg(any(windows, test))]
impl PasteKey {
    fn shares_offer(&self, other: &Self) -> bool {
        self.follows_copy == other.follows_copy
            && match (&self.offer, &other.offer) {
                (Some(first), Some(second)) => Arc::ptr_eq(first, second) || (first.sequence != 0 && first == second),
                (None, None) => true,
                _ => false,
            }
    }
}

#[cfg(any(windows, test))]
type TextFocus = egui::ViewportIdMap<bool>;

#[cfg(any(windows, test))]
struct WindowsClipboardFocus;

#[cfg(any(windows, test))]
impl egui::plugin::Plugin for WindowsClipboardFocus {
    fn debug_name(&self) -> &'static str {
        "VectorCraft clipboard focus"
    }

    fn on_end_pass(&mut self, ui: &mut egui::Ui) {
        record_clipboard_focus(ui.ctx());
    }
}

/// Installs the focus recorder after the runtime's end-pass focus updates.
#[cfg(any(windows, test))]
pub(crate) fn install_clipboard_focus(ctx: &egui::Context) {
    ctx.add_plugin(WindowsClipboardFocus);
}

/// Records text focus while the viewport's egui memory is current.
#[cfg(any(windows, test))]
fn record_clipboard_focus(ctx: &egui::Context) {
    let viewport = ctx.viewport_id();
    let typing = ctx.text_edit_focused()
        || craft::ui::runtime::focus::focused_rec(ctx).is_some_and(|rec| rec.stop.keys.owner == craft::behavior::OwnerClass::Text);
    let target = if ctx.text_edit_focused() {
        ctx.memory(|memory| memory.focused()).map(|id| (id, id))
    } else if typing {
        craft::ui::runtime::focus::focused_rec(ctx).map(|rec| (rec.stop.id, rec.stop.root))
    } else {
        None
    };
    ctx.data_mut(|data| {
        let targets = data.get_temp_mut_or_default::<EditorTargets>(egui::Id::unique("vectorcraft.clipboard.editor_targets"));
        let entry = targets.entry(viewport).or_default();
        if entry.0 != target {
            entry.0 = target;
            entry.1 = entry.1.wrapping_add(1);
        }
    });
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<TextFocus>(egui::Id::unique("vectorcraft.clipboard.text_focus")).insert(viewport, typing);
    });
}

#[cfg(any(windows, test))]
pub(crate) fn clipboard_input_typing(ctx: &egui::Context, raw: &egui::RawInput) -> bool {
    ctx.data_mut(|data| {
        let focus = data.get_temp_mut_or_default::<TextFocus>(egui::Id::unique("vectorcraft.clipboard.text_focus"));
        focus.retain(|viewport, _| raw.viewports.contains_key(viewport));
        raw.focused && focus.get(&raw.viewport_id).copied().unwrap_or_default()
    })
}

#[cfg(windows)]
pub(crate) fn forget_clipboard_focus(ctx: &egui::Context, viewport: egui::ViewportId) {
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<TextFocus>(egui::Id::unique("vectorcraft.clipboard.text_focus")).remove(&viewport);
        let entry =
            data.get_temp_mut_or_default::<EditorTargets>(egui::Id::unique("vectorcraft.clipboard.editor_targets")).entry(viewport).or_default();
        entry.0 = None;
        entry.1 = entry.1.wrapping_add(1);
    });
}

#[cfg(any(windows, test))]
type EditorTargets = egui::ViewportIdMap<(Option<(egui::Id, egui::Id)>, u64)>;

#[cfg(any(windows, test))]
type EditorRead = Result<Option<String>, craft::platform::clipboard::ClipboardError>;

#[cfg(any(windows, test))]
struct EditorPaste {
    target: (Option<(egui::Id, egui::Id)>, u64),
    result: std::sync::mpsc::Receiver<EditorRead>,
}

#[cfg(any(windows, test))]
#[derive(Default)]
pub(crate) struct EditorPastes {
    pending: egui::ViewportIdMap<Vec<EditorPaste>>,
    read_finished: Option<Arc<std::sync::Mutex<std::sync::mpsc::Receiver<()>>>>,
}

#[cfg(any(windows, test))]
impl EditorPastes {
    fn target(ctx: &egui::Context, viewport: egui::ViewportId) -> (Option<(egui::Id, egui::Id)>, u64) {
        ctx.data_mut(|data| {
            data.get_temp_mut_or_default::<EditorTargets>(egui::Id::unique("vectorcraft.clipboard.editor_targets"))
                .get(&viewport)
                .copied()
                .unwrap_or_default()
        })
    }

    pub(crate) fn start(&mut self, ctx: &egui::Context, viewport: egui::ViewportId, read: impl FnOnce() -> EditorRead + Send + 'static) {
        let target = Self::target(ctx, viewport);
        let (sender, result) = std::sync::mpsc::channel();
        let wake = ctx.clone();
        let previous = self.read_finished.clone();
        let (finished, wait) = std::sync::mpsc::channel();
        match std::thread::Builder::new().name("clipboard-text".into()).spawn(move || {
            // Keep reads ordered across viewports, even after a pending delivery is cancelled.
            // Channel closure releases the next worker on completion or panic.
            if let Some(previous) = previous {
                let _ = previous.lock().unwrap_or_else(std::sync::PoisonError::into_inner).recv();
            }
            let _finished = finished;
            let _ = sender.send(read());
            wake.request_repaint_of(viewport);
        }) {
            Ok(_) => {
                self.read_finished = Some(Arc::new(std::sync::Mutex::new(wait)));
                self.pending.entry(viewport).or_default().push(EditorPaste { target, result });
            }
            Err(error) => clipboard_key_error(ctx, &error.to_string()),
        }
    }

    pub(crate) fn deliver(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.pending.retain(|viewport, _| raw.viewports.contains_key(viewport));
        let Some(pending) = self.pending.get_mut(&raw.viewport_id) else { return };
        let target = Self::target(ctx, raw.viewport_id);
        // An intervening edit or focus gesture invalidates the saved insertion point.
        let changed = !raw.focused || raw.events.iter().any(editor_insertion_changed);
        if changed || target.0.is_none() {
            pending.clear();
            return;
        }
        while let Some(first) = pending.first() {
            if first.target != target {
                pending.remove(0);
                continue;
            }
            match first.result.try_recv() {
                Ok(Ok(text)) => raw
                    .events
                    .push(text.map_or_else(|| egui::Event::PasteImage(Arc::new(egui::ColorImage::new([0, 0], Vec::new()))), egui::Event::Paste)),
                Ok(Err(error)) => clipboard_key_error(ctx, &vectorcraft_ui_egui::sysclip::ClipboardReadError::from(error).to_string()),
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => clipboard_key_error(ctx, "Clipboard text read stopped"),
            }
            pending.remove(0);
        }
    }
}

#[cfg(any(windows, test))]
pub(crate) fn clipboard_key_error(ctx: &egui::Context, error: &str) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::unique("vectorcraft.clipboard.key_error"), error.to_owned()));
    ctx.request_repaint_of(egui::ViewportId::ROOT);
}

/// A failed publication leaves TextEdit's selection intact.
#[cfg(any(windows, test))]
pub(crate) fn editor_cut_publication<T>(ctx: &egui::Context, result: &std::io::Result<T>) -> bool {
    if let Err(error) = result {
        ctx.data_mut(|data| data.insert_temp(egui::Id::unique("vectorcraft.clipboard.cut_error"), error.to_string()));
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
    if result.is_ok() {
        vectorcraft_ui_egui::sysclip::editor_copy_published(ctx);
    }
    result.is_ok()
}

#[cfg(windows)]
#[derive(Default)]
pub(crate) struct WindowsClipboardRouting {
    editors: std::sync::Mutex<EditorPastes>,
}

#[cfg(windows)]
impl egui::plugin::Plugin for WindowsClipboardRouting {
    fn debug_name(&self) -> &'static str {
        "Windows clipboard keys"
    }

    fn input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let mut editors = self.editors.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let offer = CLIPBOARD_KEYS.with_borrow_mut(|keys| {
            keys.route_editor_pastes(
                ctx,
                raw,
                &mut editors,
                || Some(Arc::new(clipboard::capture_offer())),
                |offer| {
                    let _mark = BEACON.activity(Activity::ClipboardRead);
                    clipboard::shortcut_text(offer.as_ref())
                },
            )
        });
        vectorcraft_ui_egui::VectorcraftApp::remember_routed_value_input(ctx, raw);
        if let Some(offer) = offer {
            let time = raw.time.unwrap_or_else(|| ctx.input_for(raw.viewport_id, |input| input.time + f64::from(raw.predicted_dt)));
            vectorcraft_ui_egui::sysclip::remember_shortcut_offer(ctx, time, move |_| clipboard::prepare_shortcut_paste(Arc::clone(&offer), true));
        }
    }
}

#[cfg(any(windows, test))]
impl WindowsClipboardKeys {
    pub(crate) fn capture_native(&mut self, viewport: egui::ViewportId, offer: clipboard::ClipboardStamp) -> u64 {
        let pending = self.native_pending.entry(viewport).or_default();
        let token = pending.len() as u64;
        pending.push(Some(offer));
        token
    }

    pub(crate) fn receive_native(&mut self, raw: &egui::RawInput, tokens: &[eframe::NativeKeyToken]) {
        self.native_ready.remove(&raw.viewport_id);
        let Some(mut pending) = self.native_pending.remove(&raw.viewport_id) else { return };
        if tokens.is_empty() {
            return;
        }
        let mut receipts = Vec::new();
        receipts.resize_with(raw.events.len(), || None);
        for token in tokens {
            if matches!(raw.events.get(token.event_index), Some(egui::Event::Key { pressed: true, .. }))
                && let Some(offer) = usize::try_from(token.token).ok().and_then(|index| pending.get_mut(index)).and_then(Option::take)
            {
                receipts[token.event_index] = Some(offer);
            }
        }
        self.set_native(raw.viewport_id, receipts);
    }

    pub(crate) fn take_native(&mut self, viewport: egui::ViewportId) -> KeyReceipts {
        self.native_ready.remove(&viewport).unwrap_or_default()
    }

    pub(crate) fn set_native(&mut self, viewport: egui::ViewportId, receipts: KeyReceipts) {
        if !receipts.is_empty() {
            self.native_ready.insert(viewport, receipts);
        }
    }

    pub(crate) fn window_destroyed(&mut self, viewport: egui::ViewportId) {
        self.native_pending.remove(&viewport);
        self.native_ready.remove(&viewport);
        self.deferred.remove(&viewport);
        self.editor_copies.remove(&viewport);
    }

    pub(crate) fn publication_finished(&mut self, viewport: egui::ViewportId, offer: Option<clipboard::ClipboardStamp>) {
        if let (Some(copy), Some(offer)) = (self.editor_copies.get_mut(&viewport), offer) {
            copy.offer = Some(Arc::new(offer));
        }
    }

    fn route_editor_pastes(
        &mut self,
        ctx: &egui::Context,
        raw: &mut egui::RawInput,
        editors: &mut EditorPastes,
        capture: impl FnMut() -> Option<Arc<clipboard::ClipboardStamp>>,
        read: impl Fn(Option<clipboard::ClipboardStamp>) -> EditorRead + Clone + Send + 'static,
    ) -> Option<Arc<clipboard::ClipboardStamp>> {
        let mut requests = Vec::new();
        let offer = self.route_pending(
            ctx,
            raw,
            |raw| clipboard_input_typing(ctx, raw),
            capture,
            |offer| {
                requests.push(offer.cloned());
                None
            },
        );
        // Replay focus gestures before deciding whether an old editor request can still be delivered.
        editors.deliver(ctx, raw);
        for offer in requests {
            let read = read.clone();
            editors.start(ctx, raw.viewport_id, move || read(offer));
        }
        offer
    }

    #[cfg(test)]
    pub(crate) fn route(
        &mut self,
        ctx: &egui::Context,
        raw: &mut egui::RawInput,
        typing: impl FnOnce(&egui::RawInput) -> bool,
        capture_offer: impl FnMut() -> Option<Arc<clipboard::ClipboardStamp>>,
        mut text: impl FnMut(Option<&clipboard::ClipboardStamp>) -> Result<Option<String>, craft::platform::clipboard::ClipboardError>,
    ) -> Option<Arc<clipboard::ClipboardStamp>> {
        self.route_pending(ctx, raw, typing, capture_offer, |offer| Some(text(offer)))
    }

    fn route_pending(
        &mut self,
        ctx: &egui::Context,
        raw: &mut egui::RawInput,
        typing: impl FnOnce(&egui::RawInput) -> bool,
        mut capture_offer: impl FnMut() -> Option<Arc<clipboard::ClipboardStamp>>,
        mut text: impl FnMut(Option<&clipboard::ClipboardStamp>) -> Option<EditorRead>,
    ) -> Option<Arc<clipboard::ClipboardStamp>> {
        let viewport = raw.viewport_id;
        let mut native = self.take_native(viewport).into_iter();
        let mut captured = None;
        let frame = ctx.cumulative_frame_nr_for(viewport);
        let canvas_pastes = raw.events.iter().any(|event| matches!(event, egui::Event::Key { pressed: true, .. })).then(|| {
            let keymap = craft::ui::runtime::commands::keymap(ctx);
            let bindings = vectorcraft_ui_egui::keymap::paste_bindings(keymap.as_deref(), craft::keymap::Platform::Windows);
            (bindings, craft::ui::runtime::env::Env::of_root(ctx))
        });
        // Copy and Cut under other keys than Windows' own put text on the clipboard as well. Under a paste key of
        // Windows the event stays a paste, which a text field makes of it.
        let copies = (canvas_pastes.is_some() || self.deferred.contains_key(&viewport)).then(|| {
            let keymap = craft::ui::runtime::commands::keymap(ctx);
            let bindings = vectorcraft_ui_egui::keymap::copy_bindings(keymap.as_deref(), craft::keymap::Platform::Windows);
            (bindings, craft::ui::runtime::env::Env::of_root(ctx))
        });
        let writes = |event: &egui::Event| {
            windows_clipboard_write(event).is_some()
                || (!windows_text_paste_key(event)
                    && copies.as_ref().is_some_and(|(bindings, env)| bound_key(bindings, env.view().keyboard_layout(), event)))
        };
        let mut follows_copy = self.deferred.get(&viewport).is_some_and(|earlier| earlier.events.iter().any(writes));
        let mut paste_key = |event: &egui::Event| {
            let offer = native.next().flatten();
            if writes(event) {
                follows_copy = true;
                return None;
            }
            let text_paste = windows_text_paste_key(event);
            (text_paste || canvas_pastes.as_ref().is_some_and(|(bindings, env)| bound_key(bindings, env.view().keyboard_layout(), event))).then(
                || PasteKey {
                    offer: offer.map_or_else(|| captured.get_or_insert_with(&mut capture_offer).clone(), |offer| Some(Arc::new(offer))),
                    follows_copy,
                },
            )
        };
        let mut pastes: Vec<_> = raw.events.iter().map(&mut paste_key).collect();
        self.adopt_editor_copy(viewport, writes);
        if let Some(mut earlier) = self.deferred.remove(&viewport) {
            earlier.events.append(&mut raw.events);
            earlier.pastes.append(&mut pastes);
            if frame < earlier.resume {
                self.deferred.insert(viewport, earlier);
                ctx.request_repaint_of(viewport);
                return None;
            }
            raw.events = earlier.events;
            pastes = earlier.pastes;
        }
        // Shortcuts in one pass share an input time. Give different offers separate passes.
        let mut indexed = pastes.iter().enumerate().filter_map(|(at, paste)| paste.as_ref().map(|paste| (at, paste)));
        let offer_boundary = indexed.next().and_then(|(_, first)| indexed.find_map(|(at, paste)| (!first.shares_offer(paste)).then_some(at)));
        if let Some(at) = clipboard_focus_boundary(&raw.events, &pastes).into_iter().chain(offer_boundary).min() {
            let later = raw.events.split_off(at);
            let later_pastes = pastes.split_off(at);
            if later.iter().any(|event| matches!(event, egui::Event::WindowFocused(_))) {
                let focused = raw
                    .events
                    .iter()
                    .rev()
                    .find_map(|event| match event {
                        egui::Event::WindowFocused(focused) => Some(*focused),
                        _ => None,
                    })
                    .unwrap_or_else(|| ctx.input_for(viewport, |input| input.focused));
                raw.focused = focused;
                if let Some(info) = raw.viewports.get_mut(&viewport) {
                    info.focused = Some(focused);
                }
            }
            // egui can apply navigation focus after the end-pass plugins run.
            let settles_late = matches!(
                raw.events.last(),
                Some(egui::Event::Key {
                    key: egui::Key::Tab | egui::Key::ArrowLeft | egui::Key::ArrowRight | egui::Key::ArrowUp | egui::Key::ArrowDown,
                    pressed: true,
                    ..
                })
            );
            let resume = frame + if settles_late { 2 } else { 1 };
            self.deferred.insert(viewport, DeferredClipboardKeys { resume, events: later, pastes: later_pastes });
            ctx.request_repaint_of(viewport);
        }
        let typing = typing(raw);
        // The box can have opened since the keys arrived, so this reads it as the Copy or Cut is delivered.
        let value_box = !typing && vectorcraft_ui_egui::VectorcraftApp::paste_origin(ctx).value_box;
        if (typing || value_box) && raw.events.iter().any(writes) {
            self.editor_copies.insert(viewport, EditorCopy { value_box, offer: None });
        }
        let canvas_offer =
            raw.events.iter().zip(&pastes).find_map(|(event, paste)| {
                paste.as_ref().filter(|_| !(typing && windows_text_paste_key(event))).and_then(|paste| paste.offer.clone())
            });
        let text_offer = if typing {
            let paste = raw.events.iter().zip(&pastes).find_map(|(event, paste)| paste.as_ref().filter(|_| windows_text_paste_key(event)));
            paste.and_then(|paste| paste.offer.clone())
        } else {
            None
        };
        route_clipboard_keys(&mut raw.events, typing, || {
            text(text_offer.as_deref()).map(|result| {
                result
                    .inspect_err(|error| clipboard_key_error(ctx, &vectorcraft_ui_egui::sysclip::ClipboardReadError::from(error.clone()).to_string()))
            })
        });
        canvas_offer
    }

    /// Gives the clipboard an [`EditorCopy`] published to the waiting pastes that follow it: a text field's to its own
    /// paste keys, the value box's to every paste binding, since the box also takes Paste without Formatting. `writes`
    /// tells the events that put another copy there.
    fn adopt_editor_copy(&mut self, viewport: egui::ViewportId, writes: impl Fn(&egui::Event) -> bool) {
        let Some(copy) = self.editor_copies.remove(&viewport) else { return };
        let Some(earlier) = self.deferred.get_mut(&viewport) else { return };
        for (event, paste) in earlier.events.iter().zip(&mut earlier.pastes) {
            if writes(event) {
                break;
            }
            let Some(paste) = paste else { continue };
            if paste.follows_copy
                && (copy.value_box || windows_text_paste_key(event))
                && let Some(offer) = &copy.offer
            {
                paste.offer = Some(Arc::clone(offer));
            }
            paste.follows_copy = false;
        }
    }
}

/// Keeps a paste separate from an event that can change its target or publish clipboard text.
#[cfg(any(windows, test))]
fn clipboard_focus_boundary(events: &[egui::Event], pastes: &[Option<PasteKey>]) -> Option<usize> {
    use egui::Event;

    // Keep the runtime's one-pointer-press rule here, before it can hold back an already routed paste.
    let press =
        events.iter().position(|event| matches!(event, Event::PointerButton { pressed: true, .. })).map(|at| at + 1).filter(|&at| at < events.len());
    // Use the delivery guard here too: text and IME input can move the insertion
    // point just as keys and focus gestures do. Replay them before delivery.
    let needs_own_frame = |(event, paste): (&Event, &Option<PasteKey>)| paste.is_none() && editor_insertion_changed(event);
    let paste = pastes.iter().position(Option::is_some).and_then(|at| {
        events[..at]
            .iter()
            .zip(&pastes[..at])
            .position(needs_own_frame)
            .map(|before| before + 1)
            .or_else(|| events[at + 1..].iter().zip(&pastes[at + 1..]).position(needs_own_frame).map(|after| at + 1 + after))
    });
    press.into_iter().chain(paste).min()
}

/// Input that makes a saved editor insertion point unsafe to reuse.
#[cfg(any(windows, test))]
fn editor_insertion_changed(event: &egui::Event) -> bool {
    !windows_text_paste_key(event)
        && !matches!(
            event,
            egui::Event::PointerMoved(_)
                | egui::Event::MouseMoved(_)
                | egui::Event::PointerGone
                | egui::Event::MouseWheel { .. }
                | egui::Event::ModifiersChanged(_)
                | egui::Event::Key { pressed: false, .. }
        )
}

#[cfg(any(windows, test))]
fn windows_text_paste_key(event: &egui::Event) -> bool {
    use egui::{Event, Key};

    match event {
        Event::Key { key: Key::Paste, pressed: true, .. } => true,
        Event::Key { key: Key::V, pressed: true, modifiers, .. } => modifiers.command_only(),
        Event::Key { key: Key::Insert, pressed: true, modifiers, .. } => modifiers.shift_only() && !modifiers.ctrl,
        _ => false,
    }
}

/// Whether `event` presses a chord of `bindings`, which could run after the preceding events settle focus.
#[cfg(any(windows, test))]
fn bound_key(bindings: &[craft::keymap::Binding], layout: &craft::keymap::Layout, event: &egui::Event) -> bool {
    use craft::keymap::{KeyInput, Platform};

    let platform = Platform::Windows;
    matches!(event, egui::Event::Key { pressed: true, .. })
        && KeyInput::from_egui(event, platform).is_some_and(|input| {
            bindings.iter().filter_map(|binding| binding.trigger.chord()).any(|chord| {
                layout.matches(&chord, &input, platform)
                    || (input.mods.shift && chord.mods.shift && layout.matches(&chord, &input.with_shift_needed(false), platform))
            })
        })
}

/// Returns the clipboard event for a native Cut or Copy shortcut.
#[cfg(any(windows, test))]
fn windows_clipboard_write(event: &egui::Event) -> Option<egui::Event> {
    use egui::{Event, Key};

    let Event::Key { key, pressed: true, modifiers, .. } = event else {
        return matches!(event, Event::Copy | Event::Cut).then(|| event.clone());
    };
    match key {
        Key::Cut => Some(Event::Cut),
        Key::X if modifiers.command_only() => Some(Event::Cut),
        Key::Delete if modifiers.shift => Some(Event::Cut),
        Key::Copy => Some(Event::Copy),
        Key::C if modifiers.command_only() => Some(Event::Copy),
        Key::Insert if modifiers.ctrl => Some(Event::Copy),
        _ => None,
    }
}

#[cfg(test)]
pub(crate) fn windows_clipboard_keys(events: &mut Vec<egui::Event>, typing: bool, mut text: impl FnMut() -> Option<String>) {
    route_clipboard_keys(events, typing, || Some(Ok(text())));
}

/// Keeps Ctrl+V on the canvas keymap and requests text for a paste into an editor.
#[cfg(any(windows, test))]
fn route_clipboard_keys(events: &mut Vec<egui::Event>, typing: bool, mut text: impl FnMut() -> Option<EditorRead>) {
    use egui::{Event, Key, Modifiers};

    if !events.iter().any(|event| matches!(event, Event::Key { pressed: true, .. })) {
        return;
    }
    let input = std::mem::take(events);
    events.reserve(input.len());
    for event in input {
        let Event::Key { key, pressed: true, .. } = event else {
            events.push(event);
            continue;
        };
        if let Some(write) = windows_clipboard_write(&event) {
            events.push(write);
            continue;
        }
        match key {
            _ if typing && windows_text_paste_key(&event) => {
                if let Some(Ok(text)) = text() {
                    events.push(text.map_or_else(
                        // The runtime treats a picture event as a paste without text.
                        || Event::PasteImage(std::sync::Arc::new(egui::ColorImage::new([0, 0], Vec::new()))),
                        Event::Paste,
                    ));
                }
            }
            Key::Paste | Key::Insert if windows_text_paste_key(&event) => {
                for pressed in [true, false] {
                    events.push(Event::Key {
                        key: Key::V,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers: Modifiers { ctrl: true, command: true, ..Modifiers::NONE },
                    });
                }
            }
            _ => events.push(event),
        }
    }
}

/// The native file service and the panels that show its dialogs. `folders` are the folders the last
/// session's picks chose, so a pick of this one starts where that ended.
pub(crate) fn file_service(wake: Wake, folders: HashMap<String, PathBuf>) -> (FileService, FilePanels) {
    let (service, panels) = FileService::new(wake);
    let hook = marking_dialogs(&BEACON, showing_dialog_on(std::env::consts::OS));
    let panels = panels.extension_policy(ExtensionPolicy::AS_TYPED).show_hook(hook);
    (service.with_last_folders(folders), panels)
}

/// What the interface thread does during a dialog's show on `os` ([`std::env::consts::OS`]). On
/// macOS the show makes the panel and begins it, then returns before the user answers, so all of it
/// is timed. Elsewhere a show may last until the user answers.
fn showing_dialog_on(os: &str) -> Activity {
    if os == "macos" { Activity::DialogOpening } else { Activity::Dialog }
}

/// A hook that marks `beacon` as in `showing` ([`showing_dialog_on`]) during a dialog's show, for
/// the hang report (`hang_watch`).
fn marking_dialogs(beacon: &'static Beacon, showing: Activity) -> ShowHook {
    Box::new(move |show: &mut dyn FnMut()| {
        let _mark = beacon.activity(showing);
        show();
    })
}

/// Starts the host's tablet reader for `window`: the pen source it writes the pen's pressure and end
/// into. XInput2 under X11 and XWayland, the compositor's tablet v2 protocol on native Wayland
/// with a pen attached ([`crate::tablet::wayland_reader_wanted`]), AppKit's events on macOS, the
/// pen's pointer messages on Windows (and the driver's Wintab interface, [`super::windows_tablet`]); other windows read the pen from touch events only (`None`).
/// For a native Wayland window it also returns the reader, which the host starts once the runtime
/// is installed ([`WaylandPenStart::start`]).
pub(crate) fn start_pen(window: &Parent) -> (Option<PenSource>, Option<WaylandPenStart>) {
    #[cfg(target_os = "linux")]
    {
        use tablet::Reader;
        use winit::raw_window_handle::HasWindowHandle as _;
        let handle = window.as_ref().and_then(|w| w.window_handle().ok()).map(|h| h.as_raw());
        match (tablet::reader_for(handle), window) {
            (Reader::X11, _) => (tablet::start(), None),
            (Reader::Wayland, Some(window)) if tablet::wayland_reader_wanted(super::xwayland::pen_attached) => {
                let (pen, reader) = tablet::start_wayland(window.clone());
                (Some(pen), Some(reader))
            }
            _ => (None, None),
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = window;
        (mac_tablet::start(), None)
    }
    #[cfg(all(windows, not(target_vendor = "win7")))]
    {
        let _ = window;
        (Some(windows_stylus::start()), None)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", all(windows, not(target_vendor = "win7")))))]
    {
        let _ = window;
        (None, None)
    }
}

#[cfg(test)]
#[test]
fn a_dialog_that_is_slow_to_open_is_a_stall_on_macos_and_a_wait_for_the_user_elsewhere() {
    use super::hang_watch::{Event, STALL, Watch};
    use vectorcraft_ui_egui::hang_beacon::Stage;

    // What the watch finds during a show on `os` that lasts STALL, and the activity it reads then.
    let slow_show = |os: &str| {
        let beacon: &'static Beacon = Box::leak(Box::new(Beacon::new()));
        beacon.enter(Stage::Interface);
        let mut watch = Watch::new(STALL);
        let mut hook = marking_dialogs(beacon, showing_dialog_on(os));
        let mut found = None;
        hook(&mut || {
            assert_eq!(watch.check(Duration::ZERO, beacon.sample()), None, "{os}: the show has just begun");
            found = Some((watch.check(STALL, beacon.sample()), beacon.sample().activity));
        });
        assert_eq!(beacon.sample().activity, Activity::None, "{os}: the mark ends with the show");
        // The frame ends with the dialog open, and the window waits for the user.
        beacon.enter(Stage::Idle);
        watch.check(STALL * 2, beacon.sample());
        assert_eq!(watch.check(STALL * 4, beacon.sample()), None, "{os}: an open dialog that waits for the user");
        found
    };
    let (stall, activity) = slow_show("macos").unwrap();
    assert_eq!(stall, Some(Event::Stalled(STALL)), "the system does not finish opening the panel");
    let opening = activity.describe().unwrap();
    assert!(opening.contains("opening") && !opening.contains("user"), "the report says the dialog is opening: {opening}");
    for os in ["windows", "linux"] {
        assert_eq!(slow_show(os), Some((None, Activity::Dialog)), "{os}: the show may be waiting for the user");
    }
}

/// File → Show in Folder: select `path` in Finder / Explorer, or open its folder elsewhere.
fn reveal(path: &str, opener: &SystemOpener) -> Result<(), String> {
    explorer_safe(path)?;
    opener.hand_over(opener.number(), &mut reveal_command(path), path, |path, e| Err(format!("can't show {path}: {e}")))
}

/// Hands files and links to the system, and tells the app what becomes of them ([`Services::launches`]).
#[derive(Clone)]
pub(crate) struct SystemOpener {
    count: Arc<AtomicU64>,
    ended: Sender<LaunchEnd>,
    wake: Wake,
    /// An opener that still runs after this long has not failed.
    most: Duration,
}

impl SystemOpener {
    /// `wake` asks the window for the frame that shows an error → (the opener, what it tells the app).
    pub(crate) fn new(wake: Wake) -> (Self, Launches) {
        let (ended, taken) = channel();
        let count = Arc::new(AtomicU64::new(0));
        (Self { count: count.clone(), ended, wake, most: Duration::from_secs(10) }, Launches { count, ended: taken })
    }

    /// Counts one more file or link and returns its number.
    fn number(&self) -> u64 {
        self.count.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Tells the app that the system is done with the file or the link `launch`, and the error when it could not open or
    /// show it.
    fn end(&self, launch: u64, error: Option<String>) {
        let failed = error.is_some();
        // Nobody takes it once the app is closing.
        let _ = self.ended.send(LaunchEnd { launch, error });
        if failed {
            self.wake.wake();
        }
    }

    /// Starts `c`, which hands `path` to the system. `failed` makes the error out of the path and the reason. The error
    /// of a `c` that does not start is returned, and the error that `c` ends with is told to the app ([`start_opener`]).
    fn hand_over(&self, launch: u64, c: &mut Command, path: &str, failed: fn(&str, &str) -> Result<(), String>) -> Result<(), String> {
        let (opener, late) = (self.clone(), path.to_owned());
        let started = start_opener(c, self.most, move |end| {
            opener.end(launch, end.or_else(|why| failed(&late, &why)).err());
        });
        started.or_else(|e| failed(path, &e.to_string()))
    }
}

/// Starts `c`, a program that hands a file or a link to the system, without the caller waiting for it. Once `c` has
/// ended, `ended` gets the reason of its failure ([`opened`]) on the thread that waited for it. xdg-open can run the app
/// itself until the app is closed, so an error after `most` says nothing about the opening and counts as none. Explorer
/// ends with an error status also when it opened the file, so on Windows `ended` runs at once, without an error.
fn start_opener(c: &mut Command, most: Duration, ended: impl FnOnce(Result<(), String>) + Send + 'static) -> std::io::Result<()> {
    if cfg!(windows) {
        spawn_detached(c)?;
        ended(Ok(()));
        return Ok(());
    }
    // An app that xdg-open runs would keep writing to the pipe.
    if cfg!(target_os = "macos") {
        c.stderr(std::process::Stdio::piped());
    }
    let started = Instant::now();
    let reaper = spawn_waited(c, move |child| {
        let end = child.wait_with_output();
        ended(match &end {
            Ok(end) if started.elapsed() < most => opened(end),
            Ok(_) => Ok(()),
            Err(error) => {
                log::warn!("could not wait for the system opener: {error}");
                Ok(())
            }
        });
        end.map(|end| end.status)
    });
    reaper.map(drop)
}

/// Whether the opener that ended with `end` opened its file, else the reason: what an exit code of xdg-open stands for,
/// and for any other opener or code what it wrote to stderr or its exit status.
fn opened(end: &std::process::Output) -> Result<(), String> {
    let why = match end.status.code() {
        Some(0) => return Ok(()),
        Some(2) if XDG_OPEN => "it was not found",
        Some(3) if XDG_OPEN => "no program that opens it was found",
        Some(4) if XDG_OPEN => "the system could not open it",
        _ => return Err(failure(end)),
    };
    Err(why.to_owned())
}

/// Whether files and links are opened by xdg-open.
const XDG_OPEN: bool = cfg!(not(any(target_os = "macos", windows)));

/// Why a process that ended with `end` failed: what it wrote to stderr, else its exit status.
fn failure(end: &std::process::Output) -> String {
    let why = String::from_utf8_lossy(&end.stderr);
    let why = why.trim();
    if why.is_empty() { end.status.to_string() } else { why.to_owned() }
}

/// An opener that starts and then ends with an error is reported with its path and the reason, and the window is asked
/// for a frame. One that succeeds, or that ends once the wait is over, has no error.
#[cfg(all(test, unix))]
#[test]
fn an_opener_that_ends_with_an_error_is_reported() {
    let path = "/tmp/Poster.pdf";
    // The error that the app gets once an opener that runs `script` and may take `most` has ended.
    let heard = |script: &str, most: Duration| {
        let (woken, wakes) = channel();
        let (opener, launches) = SystemOpener::new(Wake::new(move || woken.send(()).unwrap()));
        let opener = SystemOpener { most, ..opener };
        opener.hand_over(opener.number(), Command::new("sh").args(["-c", script]), path, |path, e| Err(format!("can't open {path}: {e}"))).unwrap();
        // The thread that waits for the program holds the last sender of a wake.
        drop(opener);
        let end = launches.ended.recv().expect("the app hears the end of every file");
        assert_eq!(end.launch, launches.count.load(Ordering::Relaxed));
        assert_eq!(wakes.recv().is_ok(), end.error.is_some(), "an error asks for a frame");
        end.error
    };
    let said = |script: &str| heard(script, Duration::MAX);
    let error = |why: &str| Some(format!("can't open {path}: {why}"));
    assert_eq!(said("exit 0"), None);
    assert_eq!(said("exit 1"), error("exit status: 1"));
    for (code, why) in [(2, "it was not found"), (3, "no program that opens it was found"), (4, "the system could not open it")] {
        let status = format!("exit status: {code}");
        assert_eq!(said(&format!("exit {code}")), error(if XDG_OPEN { why } else { &status }));
    }
    let written = if XDG_OPEN { "exit status: 1" } else { "No application knows how to open it." };
    assert_eq!(said("echo 'No application knows how to open it.' >&2; exit 1"), error(written));
    assert_eq!(heard("exit 4", Duration::ZERO), None, "an app that xdg-open ran was closed later");
}

/// The error that an opener ends with is not reported on Windows, where Explorer ends with one also when it opened the
/// file.
#[cfg(all(test, windows))]
#[test]
fn an_opener_that_ends_with_an_error_is_not_reported_on_windows() {
    let (opener, launches) = SystemOpener::new(Wake::none());
    let mut c = Command::new("cmd");
    opener.hand_over(opener.number(), c.args(["/C", "exit 1"]), "C:\\Poster.pdf", |path, e| Err(format!("can't open {path}: {e}"))).unwrap();
    assert_eq!(launches.ended.recv(), Ok(LaunchEnd { launch: 1, error: None }));
}

/// An opener that does not start is an error at once, and the app gets no report of it as well. The next file has a number
/// of its own.
#[cfg(test)]
#[test]
fn an_opener_that_does_not_start_fails_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing");
    let why = Command::new(&missing).spawn().unwrap_err();
    let (opener, launches) = SystemOpener::new(Wake::none());
    for launch in [1, 2] {
        let error = opener.hand_over(opener.number(), &mut Command::new(&missing), "/tmp/a.pdf", |path, e| Err(format!("can't open {path}: {e}")));
        assert_eq!(error, Err(format!("can't open /tmp/a.pdf: {why}")));
        assert_eq!(launches.count.load(Ordering::Relaxed), launch);
    }
    drop(opener);
    assert_eq!(launches.ended.recv().ok(), None);
}

/// The thread that waits for a process [`spawn_detached`] started; it returns the exit status.
pub(crate) type Reaper = std::thread::JoinHandle<std::io::Result<std::process::ExitStatus>>;

/// Starts `c` without the caller waiting for it. On Windows dropping the `Child` closes its handle,
/// so there is no reaper. Elsewhere a thread waits for the process ([`spawn_waited`]).
pub(crate) fn spawn_detached(c: &mut Command) -> std::io::Result<Option<Reaper>> {
    if cfg!(windows) { c.spawn().map(|_| None) } else { spawn_waited(c, |mut child| child.wait()).map(Some) }
}

/// Starts `c` and gives it to `wait` on a thread of its own, so it is reaped when it ends instead of
/// staying a zombie until the app exits. The thread starts first, so a process is never started
/// without a waiter.
fn spawn_waited(
    c: &mut Command,
    wait: impl FnOnce(std::process::Child) -> std::io::Result<std::process::ExitStatus> + Send + 'static,
) -> std::io::Result<Reaper> {
    let (send, receive) = channel::<std::process::Child>();
    let reaper = std::thread::Builder::new().name("process reaper".into()).spawn(move || match receive.recv() {
        Ok(child) => wait(child),
        Err(_) => Err(std::io::Error::other("the process did not start")),
    })?;
    let child = c.spawn()?;
    // The reaper holds the receiver until it gets the child, so this send always arrives.
    let _ = send.send(child);
    Ok(reaper)
}

/// Linux keeps `/proc/<pid>` in state `Z` for a process that ended until its parent waits for it.
/// A pid the kernel has given to a new process since is not in state `Z`.
#[cfg(all(test, target_os = "linux"))]
#[test]
fn a_started_process_is_reaped_once_it_ends() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    let mut c = std::process::Command::new("sh");
    c.arg("-c").arg("echo $$ > \"$1\"; exit 3").arg("sh").arg(&pid_file);
    let reaper = spawn_detached(&mut c).unwrap().expect("a reaper on Linux");
    let status = reaper.join().unwrap().unwrap();
    let pid = std::fs::read_to_string(&pid_file).unwrap();
    let pid = pid.trim().to_string();
    assert!(!pid.is_empty(), "the process wrote its pid");
    // `/proc/<pid>/stat` is `pid (comm) state ...`; a missing file means the pid is free.
    let state = std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| s.rsplit_once(") ").and_then(|(_, rest)| rest.split(' ').next().map(str::to_string)));
    assert_ne!(state.as_deref(), Some("Z"), "process {pid} is still a zombie");
    assert_eq!(status.code(), Some(3), "the reaper reads the process's own exit");
}

#[cfg(target_os = "macos")]
fn reveal_command(path: &str) -> std::process::Command {
    let mut c = std::process::Command::new("open");
    c.args(["-R", path]);
    c
}

#[cfg(windows)]
fn reveal_command(path: &str) -> std::process::Command {
    use std::os::windows::process::CommandExt as _;
    // Explorer reads `/select,"path"` itself (the usual argument quoting breaks paths with spaces)
    // and needs backslashes.
    let mut c = std::process::Command::new("explorer");
    c.raw_arg(format!("/select,\"{}\"", path.replace('/', "\\")));
    c
}

#[cfg(not(any(target_os = "macos", windows)))]
fn reveal_command(path: &str) -> std::process::Command {
    let folder = std::path::Path::new(path).parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
    let mut c = std::process::Command::new("xdg-open");
    c.arg(folder);
    c
}

/// Opens the `file:` URL of a file the app wrote (Show in Browser) in the
/// default web browser.
fn open_file_url(url: &str) -> Result<(), String> {
    webbrowser::open(url).map_err(|e| format!("can't open {url}: {e}"))
}

/// Opens a link with the system's handler, without the caller waiting for it:
/// `craft::platform::open::open_external` on Windows, the program of [`link_command`] elsewhere.
/// `opener` tells the app the error that is returned, and the one that the program ends with.
pub(crate) fn open_link(url: &str, opener: &SystemOpener) -> Result<(), String> {
    let launch = opener.number();
    #[cfg(not(windows))]
    let handed = link_command(std::env::consts::OS, url).and_then(|mut c| {
        c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        opener.hand_over(launch, &mut c, url, |url, e| Err(format!("can't open {url}: {e}")))
    });
    #[cfg(windows)]
    let handed = craft::platform::open::open_external(url).map_err(|e| format!("can't open {url}: {e}")).inspect(|()| opener.end(launch, None));
    handed.inspect_err(|error| opener.end(launch, Some(error.clone())))
}

/// A link that is refused has one number, and the app gets its error once and is asked for one frame. No program starts for
/// the links here: no system takes a NUL in an argument, and xdg-open gets no link that starts with `-`.
#[cfg(test)]
#[test]
fn a_refused_link_has_one_launch_number_and_one_end() {
    for url in XDG_OPEN.then_some("--help").into_iter().chain(["https://example.invalid/\0"]) {
        let (woken, wakes) = channel();
        let (opener, launches) = SystemOpener::new(Wake::new(move || woken.send(()).unwrap()));
        let error = open_link(url, &opener).unwrap_err();
        drop(opener);
        assert_eq!(launches.count.load(Ordering::Relaxed), 1, "{url:?}");
        assert_eq!(launches.ended.iter().collect::<Vec<_>>(), [LaunchEnd { launch: 1, error: Some(error) }], "{url:?}");
        assert_eq!(wakes.iter().count(), 1, "{url:?}");
    }
}

/// The program that opens `url` on `os`, as `craft::platform::open::open_external` runs it: `open` on macOS, xdg-open
/// elsewhere. xdg-open stops with "unexpected option" at any argument that starts with `-`, so a URL that starts with
/// `-` is refused there, and `url` is its only argument.
#[cfg(not(windows))]
fn link_command(os: &str, url: &str) -> Result<Command, String> {
    if os == "macos" {
        let mut c = Command::new("open");
        c.args(["--", url]);
        return Ok(c);
    }
    if url.starts_with('-') {
        return Err(format!("can't open {url}: it starts with '-'"));
    }
    let mut c = Command::new("xdg-open");
    c.arg(url);
    Ok(c)
}

#[cfg(all(test, not(windows)))]
#[test]
fn xdg_open_gets_the_link_alone_and_never_an_option() {
    let c = link_command("linux", "https://discord.gg/artcraft").unwrap();
    assert_eq!(c.get_program(), "xdg-open");
    assert_eq!(c.get_args().collect::<Vec<_>>(), ["https://discord.gg/artcraft"], "xdg-open refuses a `--` before the URL");
    assert!(link_command("linux", "--help").is_err(), "xdg-open would read it as an option");
}

#[cfg(all(test, not(windows)))]
#[test]
fn open_gets_the_link_after_its_options_on_macos() {
    let c = link_command("macos", "--help").unwrap();
    assert_eq!(c.get_program(), "open");
    assert_eq!(c.get_args().collect::<Vec<_>>(), ["--", "--help"]);
}

/// Read a whole file. A device or pipe may never end: only a regular file is read.
fn read_file(path: &str) -> Result<Vec<u8>, String> {
    if !std::fs::metadata(path).map_err(|e| e.to_string())?.is_file() {
        return Err(format!("{path}: not a file"));
    }
    std::fs::read(path).map_err(|e| e.to_string())
}

#[cfg(test)]
#[test]
fn read_file_refuses_what_is_not_a_regular_file() {
    assert!(read_file(&std::env::temp_dir().to_string_lossy()).is_err());
    #[cfg(unix)]
    assert!(read_file("/dev/zero").is_err());
}

fn open_reader(path: &str) -> Result<OpenedFile, String> {
    if !std::fs::metadata(path).map_err(|e| e.to_string())?.is_file() {
        return Err(format!("{path}: not a file"));
    }
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err(format!("{path}: not a file"));
    }
    Ok(OpenedFile::new(file, path))
}

/// Read the first `max` bytes of a file (all of it when it is shorter), and nothing past them. Only
/// a regular file is read.
fn read_file_head(path: &str, max: usize) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut out = vec![];
    open_reader(path)?.reader.take(max as u64).read_to_end(&mut out).map_err(|e| e.to_string())?;
    Ok(out)
}

#[cfg(test)]
#[test]
fn read_file_head_reads_no_more_than_it_is_asked_for() {
    use std::io::Write as _;
    let mut f = tempfile::Builder::new().prefix("vectorcraft-read-head-").tempfile().unwrap();
    f.write_all(b"0123456789").unwrap();
    let p = f.path().to_string_lossy();
    assert_eq!(read_file_head(&p, 4).unwrap(), b"0123");
    assert_eq!(read_file_head(&p, 20).unwrap(), b"0123456789", "a shorter file is read whole");
    assert!(read_file_head(&std::env::temp_dir().to_string_lossy(), 4).is_err(), "a folder is not read");
}

/// Write a file the safe way: a failed write keeps the old file ([`fileio::write_atomic`]). A name
/// that was free when it was picked is only created ([`fileio::expect_new`]).
fn write_file(path: &str, bytes: &[u8]) -> Result<(), String> {
    if fileio::expects_new(path) {
        return fileio::write_file_with(path, &mut |f| f.write_all(bytes)).map_err(|e| e.to_string());
    }
    vectorcraft_engine::file_access::check_name(path)?;
    fileio::write_atomic(std::path::Path::new(path), bytes).map_err(|e| e.to_string())
}

/// Create an unapproved export destination without replacing a file that appeared meanwhile.
fn write_new_file(path: &str, bytes: &[u8]) -> Result<bool, String> {
    use std::io::Write;
    match fileio::write_new_file_with(path, |f| f.write_all(bytes)) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

/// The host's services. File dialogs, the clipboard, URLs, the pen and the screen color picker are
/// the framework's. `opener` hands files to the system, and the app takes what becomes of them from `launches`.
pub(crate) fn services(window: Parent, opener: SystemOpener, launches: Launches) -> Services {
    let probe_window = window.clone();
    let file_opener = opener.clone();
    let print = printing::SystemPrint::new(&window);
    #[cfg(unix)]
    let clipboard_offer = Some(clipboard::offer_capture(window.clone()));
    #[cfg(target_os = "macos")]
    let drag_window = window.clone();
    Services {
        // Art dragged out of the app's windows, with the formats Copy offers.
        #[cfg(target_os = "macos")]
        drag_out: Some(super::mac_drag::source(drag_window)),
        // Every format Copy offers and Paste reads. Its calls are marked for the hang report (`hang_watch`).
        clipboard: Some(Box::new(vectorcraft_ui_egui::hang_beacon::Marked(clipboard::system_clipboard(window)))),
        #[cfg(windows)]
        clipboard_read_later: Some(Box::new(clipboard::prepare_paste)),
        #[cfg(windows)]
        clipboard_check: Some(Box::new(clipboard::check_clipboard)),
        #[cfg(unix)]
        clipboard_offer,
        #[cfg(target_os = "macos")]
        clipboard_changes: Some(Box::new(clipboard::change_count)),
        // Linux checks whether Paste has something to take on a background thread: an X11 clipboard
        // owner that never answers holds a text read for up to 4 s for each format it tries, and
        // quitting waits up to `craft::platform::clipboard::PROBE_STOP_WAIT` for that thread. Windows
        // only asks which formats the clipboard holds and macOS asks the pasteboard server, so they
        // check in line. The probe's handle is made on its own thread, from the window (`Send`).
        clipboard_probe: cfg!(target_os = "linux")
            .then(|| Box::new(move || clipboard::system_clipboard(probe_window)) as Box<dyn FnOnce() -> Box<dyn ClipboardBackend> + Send>),
        read: Some(Box::new(read_file)),
        open_reader: Some(Box::new(open_reader)),
        open_source: Some(Box::new(|p: &str| fileio::OpenFile::open(std::path::Path::new(p)))),
        // Load Actions… refuses a file over its size limit without reading all of it.
        read_head: Some(Box::new(read_file_head)),
        write: Some(Box::new(write_file)),
        exists: Some(std::sync::Arc::new(|p: &str| std::path::Path::new(p).exists())),
        // Background Save and Export write from a worker thread.
        write_shared: Some(std::sync::Arc::new(write_file)),
        write_new: Some(std::sync::Arc::new(write_new_file)),
        save_write: Some(std::sync::Arc::new(fileio::write_save_file)),
        save_stream: Some(std::sync::Arc::new(fileio::write_save_file_with)),
        // Streams native saves and exports to disk.
        stream_shared: Some(std::sync::Arc::new(|p: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>| {
            fileio::write_file_with(p, fill).map_err(|e| e.to_string())
        })),
        reveal: Some(Box::new(move |path| reveal(path, &opener))),
        // Edit Original, Show Package and View PDF after Saving use the file's system handler.
        open_file: Some(Box::new(move |path| open_file(path, &file_opener))),
        // Show in Browser opens the file it wrote in the browser.
        open_file_url: Some(Box::new(open_file_url)),
        launches: Some(launches),
        // Edit Original of a raster image with Use System Defaults for Edit Original off (#5236).
        open_in_photocraft: Some(Box::new(open_in_photocraft)),
        check_application: Some(Box::new(|p| check_app(std::path::Path::new(p)))),
        open_in_application: Some(Box::new(open_in_application)),
        // File → Print: the system's printers and print queue.
        print: Some(Box::new(print)),
        // The tablet driver's Wintab contexts, which read an airbrush pen's finger wheel beside
        // Windows Ink and a whole pen without it, open only while the active tool uses them.
        #[cfg(all(windows, not(target_vendor = "win7")))]
        pen_use: Some(Box::new(|used| {
            super::windows_wintab::set_wheel_used(used.wheel);
            super::windows_tablet::set_used(used.pen);
        })),
        ..Default::default()
    }
}

/// Windows passes `path` to Explorer inside quotes it adds itself, so a path holding a quote (which
/// no Windows file name has) is refused rather than split into other arguments.
fn explorer_safe(path: &str) -> Result<(), String> {
    if cfg!(windows) && path.contains('"') { Err(format!("can't open {path}: the path contains a quotation mark")) } else { Ok(()) }
}

/// Edit Original, Show Package, View PDF after Saving: open `path` in the system's default app for it.
fn open_file(path: &str, opener: &SystemOpener) -> Result<(), String> {
    explorer_safe(path)?;
    #[cfg(windows)]
    let mut c = {
        use std::os::windows::process::CommandExt as _;
        let mut c = Command::new("explorer");
        c.raw_arg(format!("\"{}\"", path.replace('/', "\\")));
        c
    };
    #[cfg(target_os = "macos")]
    let mut c = Command::new("open");
    #[cfg(not(any(target_os = "macos", windows)))]
    let mut c = Command::new("xdg-open");
    #[cfg(not(windows))]
    c.arg(path);
    opener.hand_over(opener.number(), &mut c, path, |path, e| Err(format!("can't open {path}: {e}")))
}

/// Edit Original with Preferences › File Handling › Use System Defaults for Edit Original off
/// (#5236): open the raster image `path` in PhotoCraft, found only where it installs
/// ([`find_photocraft`]); `Ok(false)` when it isn't installed. PhotoCraft gets the path as its only
/// argument and is never started through a shell.
fn open_in_photocraft(path: &str) -> Result<bool, String> {
    explorer_safe(path)?;
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(std::path::PathBuf::from);
    let Some(app) = find_photocraft(home.as_deref(), std::env::var_os("PATH").as_deref()) else { return Ok(false) };
    launch_application(&app, path)
}

/// A missing chosen editor falls back; invalid applications and failed launches remain errors.
fn open_in_application(app: &str, path: &str) -> Result<bool, String> {
    explorer_safe(path)?;
    let app = std::path::Path::new(app);
    match std::fs::metadata(app) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("cannot inspect {}: {e}", app.display())),
        Ok(_) => {}
    }
    check_app(app)?;
    launch_application(app, path)
}

fn launch_application(app: &std::path::Path, path: &str) -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    let mut c = {
        let mut c = std::process::Command::new("open");
        c.arg("-a").arg(app).arg(path);
        c
    };
    #[cfg(not(target_os = "macos"))]
    let mut c = {
        let mut c = std::process::Command::new(app);
        c.arg(path);
        c
    };
    // macOS: `open` returns once Launch Services has the request, so a short wait reports an app
    // it can't open (a folder named `.app` that isn't a bundle). The wait is capped so a stalled
    // `open` never holds the window: past it, the launch is left to run. Elsewhere the editor
    // itself runs: waiting would last until it closes.
    #[cfg(target_os = "macos")]
    {
        const WAIT: std::time::Duration = std::time::Duration::from_secs(2);
        let reaper = std::thread::Builder::new().name("process reaper".into());
        launch_within(&mut c, WAIT, reaper).map(|()| true).map_err(|why| format!("can't open {path} in {}: {why}", app.display()))
    }
    #[cfg(not(target_os = "macos"))]
    spawn_detached(&mut c).map(|_| true).map_err(|e| format!("can't open {path} in {}: {e}", app.display()))
}

/// Starts `c` and waits up to `most` for it to fail. The error is what it wrote to stderr, else its
/// exit status. A process that still runs after `most` has not failed and is left to run. As in
/// [`spawn_detached`], a thread waits for the process. It reads stderr to its end first, so a process
/// that ended while another one it started still holds its stderr counts as running. `reaper` makes
/// that thread before `c` starts: when the system does not start it, `c` is not started either.
#[cfg(any(target_os = "macos", all(test, unix)))]
fn launch_within(c: &mut std::process::Command, most: std::time::Duration, reaper: std::thread::Builder) -> Result<(), String> {
    use std::sync::mpsc::RecvTimeoutError;
    let (send, receive) = channel::<std::process::Child>();
    let (tell, ended) = channel();
    reaper
        .spawn(move || {
            if let Ok(child) = receive.recv() {
                // Nobody listens once `most` is over.
                let _ = tell.send(child.wait_with_output());
            }
        })
        .map_err(|e| e.to_string())?;
    let child = c.stderr(std::process::Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    // The reaper holds the receiver until it gets the child, so this send always arrives.
    let _ = send.send(child);
    match ended.recv_timeout(most) {
        Ok(Ok(end)) if end.status.success() => Ok(()),
        Ok(Ok(end)) => Err(failure(&end)),
        Ok(Err(e)) => Err(e.to_string()),
        Err(RecvTimeoutError::Timeout) => Ok(()),
        Err(e @ RecvTimeoutError::Disconnected) => Err(e.to_string()),
    }
}

#[cfg(all(test, unix))]
#[test]
fn a_launch_fails_by_its_exit_status_and_not_by_staying() {
    let run = |script: &str, input: std::process::Stdio, most: std::time::Duration| {
        let mut c = std::process::Command::new("sh");
        launch_within(c.arg("-c").arg(script).stdin(input), most, std::thread::Builder::new())
    };
    let long = std::time::Duration::from_secs(60);
    assert_eq!(run("exit 0", std::process::Stdio::null(), long), Ok(()));
    assert_eq!(run("echo no such app >&2; exit 1", std::process::Stdio::null(), long), Err("no such app".to_string()));
    // More than a pipe holds.
    let much = run("head -c 200000 /dev/zero | tr '\\0' x >&2; exit 1", std::process::Stdio::null(), long);
    assert_eq!(much.unwrap_err().len(), 200_000);
    // With nothing on stderr the exit status is the message.
    assert!(run("exit 3", std::process::Stdio::null(), long).unwrap_err().contains('3'));
    // It waits for its input, which ends when `keep` is dropped.
    let (input, keep) = std::io::pipe().unwrap();
    assert_eq!(run("read line; exit 3", input.into(), std::time::Duration::ZERO), Ok(()));
    drop(keep);
}

#[cfg(all(test, unix, target_pointer_width = "64"))]
#[test]
fn a_launch_without_a_thread_to_wait_for_it_is_an_error_and_starts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let launch = |reaper| {
        let mut missing = std::process::Command::new(dir.path().join("missing"));
        launch_within(&mut missing, std::time::Duration::from_secs(60), reaper).unwrap_err()
    };
    let not_found = launch(std::thread::Builder::new());
    // (No system has room for a stack this large.)
    let no_thread = launch(std::thread::Builder::new().stack_size(1 << 62));
    // The thread's error, so the missing program was not tried.
    assert_ne!(no_thread, not_found);
}

/// PhotoCraft where it is installed: the first of [`photocraft_candidates`] that is an application.
pub(crate) fn find_photocraft(home: Option<&std::path::Path>, path_var: Option<&std::ffi::OsStr>) -> Option<std::path::PathBuf> {
    photocraft_candidates(home, path_var).into_iter().find(|p| check_app(p).is_ok())
}

/// Where PhotoCraft may be installed: the Applications folders on macOS; on Windows where its
/// installer puts it ([`windows_candidates`]); else a `photocraft` program on the `PATH`.
pub(crate) fn photocraft_candidates(home: Option<&std::path::Path>, path_var: Option<&std::ffi::OsStr>) -> Vec<std::path::PathBuf> {
    if cfg!(target_os = "macos") {
        let mut v = vec![std::path::PathBuf::from("/Applications/PhotoCraft.app")];
        v.extend(home.map(|h| h.join("Applications/PhotoCraft.app")));
        return v;
    }
    let name = if cfg!(windows) { "photocraft.exe" } else { "photocraft" };
    let on_path = path_var.map(|p| std::env::split_paths(p).map(|dir| dir.join(name)).collect()).unwrap_or_default();
    if cfg!(windows) {
        let folders: Vec<std::path::PathBuf> = [
            std::env::var_os("LOCALAPPDATA").map(|d| std::path::PathBuf::from(d).join("Programs")),
            std::env::var_os("ProgramW6432").map(std::path::PathBuf::from),
            std::env::var_os("ProgramFiles").map(std::path::PathBuf::from),
        ]
        .into_iter()
        .flatten()
        .collect();
        return windows_candidates(registered_photocraft(), &folders, on_path);
    }
    on_path
}

/// Windows: PhotoCraft's installer puts it in `ArtCraft\PhotoCraft` under a folder of
/// `program_folders` (for the current user `%LOCALAPPDATA%\Programs`, for everyone Program Files)
/// and registers its path under App Paths, which also covers a folder chosen in setup. So: the
/// `registered` paths first, then those folders, then `on_path`.
pub(crate) fn windows_candidates(
    registered: Vec<std::path::PathBuf>,
    program_folders: &[std::path::PathBuf],
    on_path: Vec<std::path::PathBuf>,
) -> Vec<std::path::PathBuf> {
    let mut v = registered;
    for f in program_folders {
        let p = f.join("ArtCraft").join("PhotoCraft").join("photocraft.exe");
        if !v.contains(&p) {
            v.push(p);
        }
    }
    v.extend(on_path);
    v
}

/// The paths PhotoCraft's installer registers under App Paths, for the current user and then for
/// everyone.
#[cfg(windows)]
fn registered_photocraft() -> Vec<std::path::PathBuf> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .filter_map(|hive| registry_default_path(hive, r"Software\Microsoft\Windows\CurrentVersion\App Paths\photocraft.exe"))
        .collect()
}

#[cfg(not(windows))]
fn registered_photocraft() -> Vec<std::path::PathBuf> {
    Vec::new()
}

/// The default `REG_SZ` value of `subkey` under `hive` as a path ([`registered_path`]), or `None`
/// when the key or the value is missing. The value is read as UTF-16, so a folder name in any
/// script comes back as stored.
#[cfg(windows)]
#[allow(unsafe_code)]
fn registry_default_path(hive: windows::Win32::System::Registry::HKEY, subkey: &str) -> Option<std::path::PathBuf> {
    use windows::Win32::System::Registry::{RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::PCWSTR;
    let subkey: Vec<u16> = subkey.encode_utf16().chain([0]).collect();
    let mut size = 0u32;
    // SAFETY: `subkey` is a NUL-terminated UTF-16 string that outlives the call, a null value name
    // reads the default value, and with no buffer the call only writes the value's size to `size`.
    unsafe { RegGetValueW(hive, PCWSTR(subkey.as_ptr()), PCWSTR::null(), RRF_RT_REG_SZ, None, None, Some(&mut size)) }.ok().ok()?;
    let mut value = vec![0u16; (size as usize).div_ceil(2)];
    let mut size = u32::try_from(value.len() * 2).ok()?;
    // SAFETY: as above, and `value` holds the `size` bytes the call may write.
    unsafe { RegGetValueW(hive, PCWSTR(subkey.as_ptr()), PCWSTR::null(), RRF_RT_REG_SZ, None, Some(value.as_mut_ptr().cast()), Some(&mut size)) }
        .ok()
        .ok()?;
    registered_path(&value)
}

/// The path in a registry string value read as UTF-16, up to its first NUL, without surrounding
/// spaces or quotes, like `C:\Program Files\ArtCraft\PhotoCraft\photocraft.exe`.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn registered_path(value: &[u16]) -> Option<std::path::PathBuf> {
    let end = value.iter().position(|&c| c == 0).unwrap_or(value.len());
    let text = String::from_utf16(&value[..end]).ok()?;
    Some(text.trim().trim_matches('"')).filter(|v| !v.is_empty()).map(std::path::PathBuf::from)
}

/// Is `app` an application Edit Original may start: an `.app` bundle on macOS, an `.exe` on
/// Windows, an executable file elsewhere? Anything else (a document, a folder, a script on
/// Windows) found where PhotoCraft installs is not taken for it.
pub(crate) fn check_app(app: &std::path::Path) -> Result<(), String> {
    let ext = app.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let ok = if cfg!(target_os = "macos") {
        ext == "app" && app.is_dir()
    } else if cfg!(windows) {
        ext == "exe" && app.is_file()
    } else {
        executable_file(app)
    };
    if ok { Ok(()) } else { Err(format!("{} isn't an application Edit Original can open files in", app.display())) }
}

#[cfg(unix)]
fn executable_file(p: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn executable_file(p: &std::path::Path) -> bool {
    p.is_file()
}

#[cfg(test)]
mod open_with_tests {
    use super::{check_app, find_photocraft, photocraft_candidates, registered_path, windows_candidates};

    /// A fresh, empty folder under the system's temporary folder.
    fn scratch(name: &str) -> tempfile::TempDir {
        tempfile::Builder::new().prefix(&format!("vc-open-with-{name}-")).tempdir().unwrap()
    }

    #[test]
    fn chosen_editor_only_falls_back_when_missing() {
        let dir = scratch("chosen");
        let missing = dir.path().join("Missing.exe");
        assert!(!super::open_in_application(&missing.to_string_lossy(), "image with spaces.png").unwrap());
        let doc = dir.path().join("notes.txt");
        std::fs::write(&doc, "not an application").unwrap();
        assert!(super::open_in_application(&doc.to_string_lossy(), "image.png").is_err());
        assert!(super::open_in_application(&dir.path().to_string_lossy(), "image.png").is_err());
    }

    /// #5236: only an application counts as PhotoCraft, never a document, a folder or a missing
    /// path.
    #[test]
    fn only_applications_are_started() {
        let temp = scratch("check");
        let d = temp.path();
        let doc = d.join("notes.txt");
        std::fs::write(&doc, "hi").unwrap();
        assert!(check_app(&doc).is_err(), "a document");
        assert!(check_app(d).is_err(), "a folder");
        assert!(check_app(&d.join("Missing.app")).is_err(), "a missing path");
        if cfg!(target_os = "macos") {
            let app = d.join("Editor.app");
            std::fs::create_dir_all(&app).unwrap();
            assert!(check_app(&app).is_ok(), "an .app bundle");
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let tool = d.join("editor");
            std::fs::write(&tool, "#!/bin/sh\n").unwrap();
            assert!(check_app(&tool).is_err(), "not executable yet");
            std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(check_app(&tool).is_ok(), "an executable file");
        }
    }

    /// PhotoCraft is looked for only where it installs.
    #[test]
    fn photocraft_is_found_where_it_installs() {
        let temp = scratch("find");
        let d = temp.path();
        if cfg!(target_os = "macos") {
            let candidates = photocraft_candidates(Some(d), None);
            assert_eq!(candidates.first().map(|p| p.to_string_lossy().into_owned()).as_deref(), Some("/Applications/PhotoCraft.app"));
            assert!(candidates.contains(&d.join("Applications/PhotoCraft.app")), "{candidates:?}");
            std::fs::create_dir_all(d.join("Applications/PhotoCraft.app")).unwrap();
            assert!(find_photocraft(Some(d), None).unwrap().ends_with("PhotoCraft.app"));
        } else {
            let bin = d.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            let path_var = std::env::join_paths([&bin]).unwrap();
            // On Windows an installed PhotoCraft (registered, or in a program folder) comes first, so
            // there only the `PATH` candidate is checked.
            if !cfg!(windows) {
                assert!(find_photocraft(None, Some(&path_var)).is_none(), "not installed");
            }
            let exe = bin.join(if cfg!(windows) { "photocraft.exe" } else { "photocraft" });
            std::fs::write(&exe, "").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            if cfg!(windows) {
                assert_eq!(photocraft_candidates(None, Some(&path_var)).last(), Some(&exe));
                assert!(check_app(&exe).is_ok());
            } else {
                assert_eq!(find_photocraft(None, Some(&path_var)), Some(exe));
            }
        }
    }

    /// #5327 review: on Windows PhotoCraft is looked for where its installer puts it: the path it
    /// registers, then `ArtCraft\PhotoCraft` in the per-user and per-machine program folders, then
    /// the `PATH`.
    #[test]
    fn windows_looks_where_the_photocraft_installer_puts_it() {
        use std::path::PathBuf;
        let registered = vec![PathBuf::from("D:/Tools/PhotoCraft/photocraft.exe")];
        let folders = [PathBuf::from("C:/Users/me/AppData/Local/Programs"), PathBuf::from("C:/Program Files"), PathBuf::from("C:/Program Files")];
        let on_path = vec![PathBuf::from("C:/bin/photocraft.exe")];
        let exe = |f: &str| PathBuf::from(f).join("ArtCraft").join("PhotoCraft").join("photocraft.exe");
        assert_eq!(
            windows_candidates(registered, &folders, on_path),
            [
                PathBuf::from("D:/Tools/PhotoCraft/photocraft.exe"),
                exe("C:/Users/me/AppData/Local/Programs"),
                exe("C:/Program Files"),
                PathBuf::from("C:/bin/photocraft.exe"),
            ]
        );
    }

    /// The registered path is read from the UTF-16 value up to its NUL, spaces, quotes and
    /// characters outside ASCII included; an empty value or one that is not UTF-16 gives no path.
    #[test]
    fn the_registered_path_is_read_from_the_utf16_value() {
        let wide = |s: &str| s.encode_utf16().chain([0, 0]).collect::<Vec<u16>>();
        assert_eq!(
            registered_path(&wide(r"C:\Program Files\ArtCraft\PhotoCraft\photocraft.exe")),
            Some(std::path::PathBuf::from(r"C:\Program Files\ArtCraft\PhotoCraft\photocraft.exe"))
        );
        assert_eq!(
            registered_path(&wide(" \"C:\\Prögram Fïles\\Тест\\写真\\photocraft.exe\" ")),
            Some(std::path::PathBuf::from(r"C:\Prögram Fïles\Тест\写真\photocraft.exe"))
        );
        assert_eq!(registered_path(&wide("")), None);
        assert_eq!(registered_path(&[0xD800, 0]), None);
    }

    /// On Windows a registered path with characters outside the console's code page is read as
    /// stored, from a scratch key under the current user's hive.
    #[cfg(windows)]
    #[test]
    fn a_registered_path_outside_ascii_is_read_as_stored() {
        let key = format!(r"Software\VectorCraftTest-app-paths-{}", std::process::id());
        let path = r"C:\Prögram Fïles\Тест\写真\photocraft.exe";
        let reg = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_else(|| r"C:\Windows".into()).join(r"System32\reg.exe");
        let full = format!(r"HKCU\{key}");
        let added = std::process::Command::new(&reg).args(["add", &full, "/ve", "/t", "REG_SZ", "/d", path, "/f"]).output().unwrap();
        assert!(added.status.success(), "{added:?}");
        let read = super::registry_default_path(windows::Win32::System::Registry::HKEY_CURRENT_USER, &key);
        let _ = std::process::Command::new(&reg).args(["delete", &full, "/f"]).output();
        assert_eq!(read, Some(std::path::PathBuf::from(path)));
        assert_eq!(super::registry_default_path(windows::Win32::System::Registry::HKEY_CURRENT_USER, &key), None, "deleted");
    }
}

#[cfg(test)]
mod editor_paste_tests {
    use super::*;
    use std::sync::mpsc;

    fn focused() -> (egui::Context, egui::Id) {
        let ctx = egui::Context::default();
        let editor = egui::Id::unique("async editor");
        install_clipboard_focus(&ctx);
        let mut value = String::new();
        ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.ctx().memory_mut(|memory| memory.request_focus(editor));
            egui::TextEdit::singleline(&mut value).id(editor).show(ui);
        })
        .drop_without_applying_deltas();
        (ctx, editor)
    }

    #[test]
    fn editor_paste_reads_on_a_worker_and_delivers_to_the_requesting_editor() {
        let (ctx, _) = focused();
        let mut pastes = EditorPastes::default();
        let caller = std::thread::current().id();
        let (release, wait) = mpsc::channel();
        let (finished, done) = mpsc::channel();
        pastes.start(&ctx, egui::ViewportId::ROOT, move || {
            assert_ne!(std::thread::current().id(), caller);
            wait.recv().unwrap();
            finished.send(()).unwrap();
            Ok(Some("delayed text".into()))
        });
        let mut raw = egui::RawInput::default();
        pastes.deliver(&ctx, &mut raw);
        assert!(raw.events.is_empty(), "input must return while the owner is rendering");
        release.send(()).unwrap();
        done.recv().unwrap();
        // Joining the worker via its result channel avoids relying on scheduling.
        let pending = &mut pastes.pending.get_mut(&egui::ViewportId::ROOT).unwrap()[0];
        let result = pending.result.recv().unwrap();
        let (sender, receiver) = mpsc::channel();
        sender.send(result).unwrap();
        pending.result = receiver;
        pastes.deliver(&ctx, &mut raw);
        assert!(matches!(raw.events.as_slice(), [egui::Event::Paste(text)] if text == "delayed text"));
    }

    #[test]
    fn editor_paste_serializes_reads_even_after_delivery_is_cancelled() {
        let (ctx, _) = focused();
        let mut pastes = EditorPastes::default();
        let (release, wait) = mpsc::channel();
        let (entered, started) = mpsc::channel();
        let (trace, order) = mpsc::channel();
        let first_trace = trace.clone();
        pastes.start(&ctx, egui::ViewportId::ROOT, move || {
            entered.send(()).unwrap();
            wait.recv().unwrap();
            first_trace.send("first read finished").unwrap();
            Ok(Some("first".into()))
        });
        started.recv().unwrap();
        // Cancelling delivery must not let another viewport race the still-running read.
        let mut raw = egui::RawInput { focused: false, ..Default::default() };
        pastes.deliver(&ctx, &mut raw);
        let (entered, second_started) = mpsc::channel();
        let second_window = egui::ViewportId::from_hash_of("second window");
        pastes.start(&ctx, second_window, move || {
            trace.send("second read started").unwrap();
            entered.send(()).unwrap();
            Ok(Some("second".into()))
        });
        // Give an incorrectly unblocked reader a chance to run, then check the actual
        // read order after both workers finish. A timeout alone proves nothing.
        let _ = second_started.recv_timeout(std::time::Duration::from_millis(100));
        release.send(()).unwrap();
        let result = pastes.pending[&second_window][0].result.recv().unwrap().unwrap();
        assert_eq!(result.as_deref(), Some("second"));
        assert_eq!(order.into_iter().collect::<Vec<_>>(), ["first read finished", "second read started"]);
    }

    #[test]
    fn editor_paste_survives_scrolling_and_pointer_departure() {
        for event in [
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, 20.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
                source: egui::MouseWheelSource::Unknown,
            },
            egui::Event::PointerGone,
        ] {
            let (ctx, _) = focused();
            let mut pastes = EditorPastes::default();
            let (sender, result) = mpsc::channel();
            pastes
                .pending
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .push(EditorPaste { target: EditorPastes::target(&ctx, egui::ViewportId::ROOT), result });
            let mut raw = egui::RawInput { events: vec![event], ..Default::default() };
            pastes.deliver(&ctx, &mut raw);
            assert_eq!(pastes.pending[&egui::ViewportId::ROOT].len(), 1);
            sender.send(Ok(Some("delayed".into()))).unwrap();
            raw.events.clear();
            pastes.deliver(&ctx, &mut raw);
            assert!(matches!(raw.events.as_slice(), [egui::Event::Paste(text)] if text == "delayed"));
        }
    }

    #[test]
    fn editor_paste_survives_shortcut_modifier_release_while_reading() {
        for modifiers in [egui::Modifiers::NONE, egui::Modifiers::CTRL, egui::Modifiers::SHIFT] {
            let (ctx, _) = focused();
            let mut keys = WindowsClipboardKeys::default();
            let mut pastes = EditorPastes::default();
            let (sender, result) = mpsc::channel();
            pastes
                .pending
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .push(EditorPaste { target: EditorPastes::target(&ctx, egui::ViewportId::ROOT), result });
            let mut raw = egui::RawInput { events: vec![egui::Event::ModifiersChanged(modifiers)], ..Default::default() };
            keys.route_editor_pastes(&ctx, &mut raw, &mut pastes, || None, |_| panic!("no new paste requested"));
            assert_eq!(pastes.pending[&egui::ViewportId::ROOT].len(), 1, "modifier changes preserve the insertion point");
            sender.send(Ok(Some("delayed".into()))).unwrap();
            raw.events.clear();
            keys.route_editor_pastes(&ctx, &mut raw, &mut pastes, || None, |_| panic!("no new paste requested"));
            assert!(matches!(raw.events.as_slice(), [egui::Event::Paste(text)] if text == "delayed"));
        }
    }

    #[test]
    fn editor_paste_replays_a_deferred_focus_gesture_before_delivering_text() {
        let (ctx, _) = focused();
        let mut keys = WindowsClipboardKeys::default();
        let mut pastes = EditorPastes::default();
        let click = egui::Event::PointerButton {
            pos: egui::pos2(20.0, 20.0),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        };
        keys.deferred.insert(egui::ViewportId::ROOT, DeferredClipboardKeys { resume: 0, events: vec![click.clone()], pastes: vec![None] });
        let (sender, result) = mpsc::channel();
        sender.send(Ok(Some("stale".into()))).unwrap();
        pastes
            .pending
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .push(EditorPaste { target: EditorPastes::target(&ctx, egui::ViewportId::ROOT), result });
        let mut raw = egui::RawInput::default();
        keys.route_editor_pastes(&ctx, &mut raw, &mut pastes, || None, |_| panic!("no new paste was requested"));
        assert_eq!(raw.events, [click]);
        assert!(pastes.pending[&egui::ViewportId::ROOT].is_empty());
        ctx.run_ui(raw, |_| {}).drop_without_applying_deltas();
        let mut raw = egui::RawInput::default();
        keys.route_editor_pastes(&ctx, &mut raw, &mut pastes, || None, |_| panic!("no new paste was requested"));
        assert!(raw.events.is_empty(), "a stale result must not be replayed in a later frame");
    }

    #[test]
    fn editor_paste_routes_same_batch_edits_before_delivering_new_requests() {
        for edit in [
            egui::Event::Text("typed".into()),
            egui::Event::Ime(egui::ImeEvent::Commit("committed".into())),
            egui::Event::Ime(egui::ImeEvent::DeleteSurroundingBytes { before_bytes: 1, after_bytes: 0 }),
            egui::Event::Paste("native paste".into()),
        ] {
            for paste_first in [true, false] {
                let (ctx, editor) = focused();
                let mut keys = WindowsClipboardKeys::default();
                let mut pastes = EditorPastes::default();
                let shortcut = egui::Event::Key {
                    key: egui::Key::V,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers { ctrl: true, command: true, ..egui::Modifiers::NONE },
                };
                let events = if paste_first { vec![shortcut.clone(), edit.clone()] } else { vec![edit.clone(), shortcut] };
                let mut raw = egui::RawInput { events, ..Default::default() };
                keys.route_editor_pastes(&ctx, &mut raw, &mut pastes, || None, |_| Ok(Some("clipboard".into())));
                assert_eq!(raw.events.as_slice(), if paste_first { &[][..] } else { std::slice::from_ref(&edit) });
                if paste_first {
                    // Complete the worker before replaying the edit, so readiness cannot
                    // hide a stale insertion. Keep the result queued for normal delivery.
                    let pending = &mut pastes.pending.get_mut(&egui::ViewportId::ROOT).unwrap()[0];
                    let result = pending.result.recv().unwrap();
                    let (sender, receiver) = mpsc::channel();
                    sender.send(result).unwrap();
                    pending.result = receiver;
                } else {
                    assert!(pastes.pending.is_empty(), "the earlier edit must run before requesting paste");
                }
                let mut value = String::new();
                ctx.run_ui(raw, |ui| {
                    egui::TextEdit::singleline(&mut value).id(editor).show(ui);
                })
                .drop_without_applying_deltas();
                let mut raw = egui::RawInput::default();
                keys.route_editor_pastes(&ctx, &mut raw, &mut pastes, || None, |_| Ok(Some("clipboard".into())));
                if paste_first {
                    assert_eq!(raw.events.as_slice(), std::slice::from_ref(&edit));
                    assert!(pastes.pending[&egui::ViewportId::ROOT].is_empty(), "a later edit must cancel the new paste");
                    raw.events.clear();
                    keys.route_editor_pastes(&ctx, &mut raw, &mut pastes, || None, |_| panic!("no further paste requested"));
                    assert!(raw.events.is_empty(), "cancelled text must not appear in a later frame");
                } else {
                    assert!(raw.events.is_empty());
                    assert_eq!(pastes.pending[&egui::ViewportId::ROOT].len(), 1, "paste after an earlier edit remains valid");
                }
            }
        }
    }

    #[test]
    fn editor_paste_keeps_request_order_and_preserves_a_textless_result() {
        let (ctx, _) = focused();
        let mut pastes = EditorPastes::default();
        let (first, result) = mpsc::channel();
        let (second, second_result) = mpsc::channel();
        let target = EditorPastes::target(&ctx, egui::ViewportId::ROOT);
        pastes.pending.insert(egui::ViewportId::ROOT, vec![EditorPaste { target, result }, EditorPaste { target, result: second_result }]);
        second.send(Ok(None)).unwrap();
        let mut raw = egui::RawInput::default();
        pastes.deliver(&ctx, &mut raw);
        assert!(raw.events.is_empty(), "a later read must wait for the earlier request");
        first.send(Ok(Some("first".into()))).unwrap();
        pastes.deliver(&ctx, &mut raw);
        assert!(matches!(raw.events.as_slice(), [egui::Event::Paste(text), egui::Event::PasteImage(_)] if text == "first"));
    }

    #[test]
    fn editor_paste_drops_results_after_focus_changes_edits_or_window_closure() {
        for scenario in 0..5 {
            let (ctx, editor) = focused();
            let mut pastes = EditorPastes::default();
            let target = EditorPastes::target(&ctx, egui::ViewportId::ROOT);
            let (sender, result) = mpsc::channel();
            sender.send(Ok(Some("stale".into()))).unwrap();
            pastes.pending.entry(egui::ViewportId::ROOT).or_default().push(EditorPaste { target, result });
            let mut raw = egui::RawInput::default();
            match scenario {
                0 | 1 => {
                    let mut text = String::new();
                    ctx.run_ui(egui::RawInput::default(), |ui| {
                        egui::TextEdit::singleline(&mut text).id(editor).show(ui);
                        ui.ctx().memory_mut(|memory| memory.surrender_focus(editor));
                    })
                    .drop_without_applying_deltas();
                    if scenario == 1 {
                        ctx.run_ui(egui::RawInput::default(), |ui| {
                            ui.ctx().memory_mut(|memory| memory.request_focus(editor));
                            egui::TextEdit::singleline(&mut text).id(editor).show(ui);
                        })
                        .drop_without_applying_deltas();
                    }
                }
                2 => raw.events.push(egui::Event::Text("new edit".into())),
                3 => raw.focused = false,
                _ => {
                    raw.viewports.clear();
                }
            }
            let before = raw.events.clone();
            pastes.deliver(&ctx, &mut raw);
            assert_eq!(raw.events, before, "stale result inserted in scenario {scenario}");
        }
    }

    #[test]
    fn editor_paste_reports_read_errors_and_worker_failure_without_inserting() {
        for (error, expected) in [
            (Some(craft::platform::clipboard::ClipboardError::Busy), "another app is using the clipboard. Try pasting again."),
            (
                Some(vectorcraft_ui_egui::sysclip::ClipboardReadError::OfferChanged.into_platform()),
                "the system clipboard changed. Try pasting again.",
            ),
            (None, "Clipboard text read stopped"),
        ] {
            let (ctx, _) = focused();
            let mut pastes = EditorPastes::default();
            let (sender, result) = mpsc::channel();
            if let Some(error) = error {
                sender.send(Err(error)).unwrap();
            }
            drop(sender);
            pastes
                .pending
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .push(EditorPaste { target: EditorPastes::target(&ctx, egui::ViewportId::ROOT), result });
            let mut raw = egui::RawInput::default();
            pastes.deliver(&ctx, &mut raw);
            assert!(raw.events.is_empty());
            let reported = ctx.data_mut(|data| data.remove_temp::<String>(egui::Id::unique("vectorcraft.clipboard.key_error")));
            assert_eq!(reported.as_deref(), Some(expected));
        }
    }

    #[test]
    fn editor_cut_keeps_selection_on_failure_and_deletes_after_publication() {
        use egui::text::{CCursor, CCursorRange};
        let ctx = egui::Context::default();
        let id = egui::Id::unique("cut editor");
        let mut text = String::from("before selected after");
        ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.ctx().memory_mut(|memory| memory.request_focus(id));
            let mut output = egui::TextEdit::singleline(&mut text).id(id).show(ui);
            output.state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(7), CCursor::new(15))));
            output.state.store(ui.ctx(), id);
        })
        .drop_without_applying_deltas();
        for success in [false, true] {
            let context = ctx.clone();
            ctx.set_text_cut_publisher(Some(Arc::new(move |_, selected| {
                assert_eq!(selected, "selected");
                let result = if success { Ok(()) } else { Err(std::io::Error::other("clipboard is busy")) };
                editor_cut_publication(&context, &result)
            })));
            ctx.run_ui(egui::RawInput { events: vec![egui::Event::Cut], ..Default::default() }, |ui| {
                egui::TextEdit::singleline(&mut text).id(id).show(ui);
            })
            .drop_without_applying_deltas();
            assert_eq!(text, if success { "before  after" } else { "before selected after" });
            let published = ctx.data_mut(|data| data.remove_temp::<bool>(egui::Id::unique("clipboard.editor-copy-published"))).unwrap_or(false);
            assert_eq!(published, success, "only a successful Cut replaces earlier clipboard bookkeeping");
            let error = ctx.data_mut(|data| data.remove_temp::<String>(egui::Id::unique("vectorcraft.clipboard.cut_error")));
            assert_eq!(error.as_deref(), if success { None } else { Some("clipboard is busy") });
        }
        ctx.set_text_cut_publisher(None);
    }
}

#[cfg(test)]
#[test]
fn exclusive_export_writes_preserve_existing_files_and_report_failures() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("export.svg");
    let name = path.to_string_lossy();
    assert!(write_new_file(&name, b"new export").unwrap());
    assert!(!write_new_file(&name, b"replacement").unwrap());
    assert_eq!(std::fs::read(&path).unwrap(), b"new export");
    let missing = dir.path().join("missing").join("export.svg");
    assert!(write_new_file(&missing.to_string_lossy(), b"new export").is_err());
    assert!(!missing.exists());
}

/// The writer behind Save and Export keeps a file that appeared at a name that was free when it was picked.
#[cfg(test)]
#[test]
fn a_name_picked_while_free_is_only_created() {
    let dir = tempfile::tempdir().unwrap();
    let (taken, free) = (dir.path().join("taken.svg"), dir.path().join("free.svg"));
    for path in [&taken, &free] {
        fileio::expect_new(&path.to_string_lossy());
    }
    std::fs::write(&taken, b"theirs").unwrap();
    assert!(write_file(&taken.to_string_lossy(), b"ours").is_err());
    assert_eq!(std::fs::read(&taken).unwrap(), b"theirs");
    write_file(&free.to_string_lossy(), b"first").unwrap();
    write_file(&free.to_string_lossy(), b"second").unwrap();
    assert_eq!(std::fs::read(&free).unwrap(), b"second", "once written, the name is replaced as usual");
}

#[cfg(test)]
#[test]
fn exclusive_export_writer_obeys_automation_write_roots() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    std::fs::create_dir(&root).unwrap();
    let roots = AutomationRoots::new(&[], &[&root]).unwrap();
    confine(roots.as_ref(), || {
        assert!(write_new_file(&root.join("export.svg").to_string_lossy(), b"new").unwrap());
        let outside = dir.path().join("outside.svg");
        assert!(write_new_file(&outside.to_string_lossy(), b"refused").is_err());
        assert!(!outside.exists());
    });
}
