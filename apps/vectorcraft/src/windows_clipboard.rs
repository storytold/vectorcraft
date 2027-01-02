use std::io;
use std::sync::{Arc, Mutex};

use eframe::{NativeKeyToken, ViewportHooks, WindowsClipboardOutput, WindowsClipboardPublication, WindowsClipboardPublisher};
use egui::{Context, Event, RawInput, ViewportId};
use winit::window::Window;

use super::clipboard::{self, ClipboardStamp};
use super::host_services::{CLIPBOARD_KEYS, KeyReceipts};
use super::windows_input::InputWindows;

/// The app's viewport hooks on Windows. They keep the record of the app's windows, which
/// `windows_input::msg_hook` reads too, and before egui reads a viewport's frame they put in what
/// was typed in its window and match its key presses with the clipboard's state at the press. They
/// also have `windows_session_end` watch the main window.
#[derive(Default)]
pub(crate) struct Hooks {
    contexts: Mutex<egui::ViewportIdMap<Context>>,
    windows: Arc<Mutex<InputWindows>>,
}

impl Hooks {
    /// The record of the app's windows these hooks keep, for `windows_input::msg_hook`.
    pub(crate) fn input_windows(&self) -> Arc<Mutex<InputWindows>> {
        Arc::clone(&self.windows)
    }
}

impl ViewportHooks for Hooks {
    fn window_created(&self, viewport: ViewportId, window: &Window) {
        #[cfg(feature = "wgpu")]
        super::window_frame::Hooks.window_created(viewport, window);
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(handle) = window.window_handle()
            && let RawWindowHandle::Win32(handle) = handle.as_raw()
        {
            self.windows.lock().unwrap_or_else(std::sync::PoisonError::into_inner).created(viewport, handle.hwnd.get() as usize);
            if viewport == ViewportId::ROOT {
                super::windows_session_end::watch(windows::Win32::Foundation::HWND(handle.hwnd.get() as *mut std::ffi::c_void));
            }
        }
    }

    fn window_destroyed(&self, viewport: ViewportId) {
        #[cfg(feature = "wgpu")]
        super::window_frame::Hooks.window_destroyed(viewport);
        self.windows.lock().unwrap_or_else(std::sync::PoisonError::into_inner).destroyed(viewport);
        let context = self.contexts.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&viewport);
        if let Some(ctx) = context {
            super::host_services::forget_clipboard_focus(&ctx, viewport);
            if self.contexts.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_empty() {
                ctx.set_text_cut_publisher(None);
            }
        }
        CLIPBOARD_KEYS.with_borrow_mut(|keys| keys.window_destroyed(viewport));
    }

    fn capture_key_token(&self, viewport: ViewportId, _window: &Window, _event: &Event) -> Option<u64> {
        let offer = clipboard::capture_native_offer();
        Some(CLIPBOARD_KEYS.with_borrow_mut(|keys| keys.capture_native(viewport, offer)))
    }

    fn raw_input_with_key_tokens(&self, ctx: &Context, raw: &mut RawInput, tokens: &[NativeKeyToken]) {
        #[cfg(feature = "wgpu")]
        super::window_frame::Hooks.raw_input(ctx, raw);
        self.contexts.lock().unwrap_or_else(std::sync::PoisonError::into_inner).entry(raw.viewport_id).or_insert_with(|| ctx.clone());
        CLIPBOARD_KEYS.with_borrow_mut(|keys| keys.receive_native(raw, tokens));
        typed_input(&self.windows, ctx, raw);
        let windows = Arc::clone(&self.windows);
        let context = ctx.clone();
        ctx.set_text_cut_publisher(Some(Arc::new(move |viewport, text| {
            let owner = windows.lock().unwrap_or_else(std::sync::PoisonError::into_inner).handle(viewport);
            let result = owner
                .ok_or_else(|| io::Error::other("Missing Windows clipboard owner"))
                .and_then(|owner| clipboard::publish_editor_clipboard_owner(owner, WindowsClipboardOutput::Text(text)));
            let success = super::host_services::editor_cut_publication(&context, &result);
            Publisher.publication_finished(viewport, result);
            success
        })));
    }

    fn windows_clipboard_publisher(&self) -> Option<Arc<dyn WindowsClipboardPublisher>> {
        Some(Arc::new(Publisher))
    }
}

/// Puts the symbol-font characters into the frame `raw` and takes the keypad digits of Alt codes
/// out of it, both as typed in the window of the frame's viewport. Each key press left in the
/// frame keeps its clipboard receipt.
fn typed_input(windows: &Mutex<InputWindows>, ctx: &Context, raw: &mut RawInput) {
    let mut windows = windows.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(keyboard) = windows.keyboard(raw.viewport_id, ctx) else {
        return;
    };
    let mut receipts = CLIPBOARD_KEYS.with_borrow_mut(|keys| keys.take_native(raw.viewport_id));
    // The symbols take their places among all the key presses the window got, the digits' included.
    rewrite_text_with_key_receipts(raw, &mut receipts, |raw| keyboard.symbols.drain(&mut raw.events));
    let mut removed = Vec::new();
    keyboard.alt_codes.raw_input(ctx, raw, |index| removed.push(index));
    remove_key_receipts(&mut receipts, &removed);
    CLIPBOARD_KEYS.with_borrow_mut(|keys| keys.set_native(raw.viewport_id, receipts));
}

struct Publisher;

impl WindowsClipboardPublisher for Publisher {
    fn publish(&self, window: &Window, _viewport: ViewportId, output: WindowsClipboardOutput<'_>) -> io::Result<WindowsClipboardPublication> {
        clipboard::publish_editor_clipboard(window, output)
    }

    fn publication_finished(&self, viewport: ViewportId, result: io::Result<WindowsClipboardPublication>) {
        let offer = result
            .inspect_err(|error| log::warn!("Could not publish the Windows clipboard: {error}"))
            .ok()
            .map(|publication| ClipboardStamp { sequence: publication.sequence.get(), owner: publication.owner, formats: Some(publication.formats) });
        CLIPBOARD_KEYS.with_borrow_mut(|keys| keys.publication_finished(viewport, offer));
    }
}

pub(crate) fn remove_key_receipts(receipts: &mut KeyReceipts, removed: &[usize]) {
    if removed.is_empty() {
        return;
    }
    let mut removed = removed.iter().copied().peekable();
    let mut index = 0;
    receipts.retain(|_| {
        let keep = removed.next_if_eq(&index).is_none();
        index += 1;
        keep
    });
}

/// Text events can change position. Key presses keep their order.
pub(crate) fn rewrite_text_with_key_receipts(raw: &mut RawInput, receipts: &mut KeyReceipts, rewrite: impl FnOnce(&mut RawInput)) {
    if receipts.is_empty() {
        rewrite(raw);
        return;
    }
    let pressed = |event: &Event| matches!(event, Event::Key { pressed: true, .. });
    let key_receipts: Vec<_> = raw.events.iter().zip(receipts.drain(..)).filter_map(|(event, offer)| pressed(event).then_some(offer)).collect();
    rewrite(raw);
    let mut keys = key_receipts.into_iter();
    receipts.extend(raw.events.iter().map(|event| if pressed(event) { keys.next().flatten() } else { None }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbol_text_and_key_filters_preserve_each_surviving_press_receipt() {
        let key = Event::Key {
            key: egui::Key::V,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers { ctrl: true, command: true, ..egui::Modifiers::NONE },
        };
        let receipt = |sequence| Some(ClipboardStamp { sequence, owner: Some(1), formats: None });
        let mut raw = RawInput { events: vec![key.clone(), key.clone(), key], ..Default::default() };
        let mut receipts = vec![receipt(10), receipt(11), receipt(12)];
        raw.events.remove(0);
        remove_key_receipts(&mut receipts, &[0]);

        let mut symbols = super::super::windows_symbol_chars::SymbolChars::default();
        symbols.message(0x0100, 0xe7);
        symbols.message(0x0102, 0xf0e3);
        symbols.message(0x0100, 0x56);
        rewrite_text_with_key_receipts(&mut raw, &mut receipts, |raw| symbols.drain(&mut raw.events));
        assert!(matches!(raw.events.first(), Some(Event::Text(text)) if text == "\u{f0e3}"));
        assert_eq!(receipts.iter().map(|offer| offer.as_ref().map(|offer| offer.sequence)).collect::<Vec<_>>(), [None, Some(11), Some(12)]);

        raw.events.remove(1);
        remove_key_receipts(&mut receipts, &[1]);
        assert_eq!(receipts.iter().map(|offer| offer.as_ref().map(|offer| offer.sequence)).collect::<Vec<_>>(), [None, Some(12)]);
    }

    /// The main window's frame comes first and leaves a floating window's input alone, and the paste
    /// key pressed there keeps its receipt when a digit before it goes and a symbol comes in.
    #[test]
    fn a_floating_window_gets_its_own_typed_input_and_key_receipts() {
        let ctx = Context::default();
        let floating = ViewportId::from_hash_of("floating");
        let windows = Mutex::new(InputWindows::default());
        {
            let mut windows = windows.lock().unwrap();
            windows.created(ViewportId::ROOT, 1);
            windows.created(floating, 2);
            windows.message(2, 0x0104, 0x60, 0); // WM_SYSKEYDOWN, VK_NUMPAD0
            windows.message(2, 0x0102, 0xf0e3, 0); // WM_CHAR
            windows.message(2, 0x0100, 0x56, 0); // WM_KEYDOWN, V
        }
        let digit = Event::Key {
            key: egui::Key::Num0,
            physical_key: Some(egui::Key::Numpad0),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::ALT,
        };
        let paste = Event::Key {
            key: egui::Key::V,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers { ctrl: true, command: true, ..egui::Modifiers::NONE },
        };

        let mut root = RawInput { events: vec![digit.clone()], ..Default::default() };
        typed_input(&windows, &ctx, &mut root);
        assert_eq!(root.events, std::slice::from_ref(&digit));

        let receipt = |sequence| Some(ClipboardStamp { sequence, owner: Some(1), formats: None });
        CLIPBOARD_KEYS.with_borrow_mut(|keys| keys.set_native(floating, vec![receipt(10), receipt(11)]));
        let mut raw = RawInput { viewport_id: floating, events: vec![digit, paste.clone()], ..Default::default() };
        typed_input(&windows, &ctx, &mut raw);
        assert_eq!(raw.events, [Event::Text("\u{f0e3}".into()), paste]);
        let sequences = || {
            let receipts = CLIPBOARD_KEYS.with_borrow_mut(|keys| keys.take_native(floating));
            receipts.iter().map(|offer| offer.as_ref().map(|offer| offer.sequence)).collect::<Vec<_>>()
        };
        assert_eq!(sequences(), [None, Some(11)]);

        // A viewport whose window is gone keeps its frame and receipts as they are.
        windows.lock().unwrap().destroyed(floating);
        CLIPBOARD_KEYS.with_borrow_mut(|keys| keys.set_native(floating, vec![None, receipt(12)]));
        let events = raw.events.clone();
        typed_input(&windows, &ctx, &mut raw);
        assert_eq!(raw.events, events);
        assert_eq!(sequences(), [None, Some(12)]);
    }

    #[test]
    fn paste_keeps_its_receipt_after_an_alt_code_carrier_is_removed() {
        let ctx = Context::default();
        let viewport = ViewportId::ROOT;
        let windows = Mutex::new(InputWindows::default());
        let mut raw = RawInput::default();
        {
            let mut windows = windows.lock().unwrap();
            windows.created(viewport, 1);
            windows.message(1, 0x0104, 0x12, 0); // WM_SYSKEYDOWN, VK_MENU
            for (key, physical_key, vk) in [
                (egui::Key::Num0, egui::Key::Numpad0, 0x60),
                (egui::Key::Num0, egui::Key::Numpad0, 0x60),
                (egui::Key::Num8, egui::Key::Numpad8, 0x68),
                (egui::Key::Num6, egui::Key::Numpad6, 0x66),
            ] {
                windows.message(1, 0x0104, vk, 0); // WM_SYSKEYDOWN
                windows.message(1, 0x0105, vk, 0); // WM_SYSKEYUP
                raw.events.extend([true, false].map(|pressed| Event::Key {
                    key,
                    physical_key: Some(physical_key),
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::ALT,
                }));
            }
        }
        typed_input(&windows, &ctx, &mut raw);
        assert!(raw.events.is_empty());

        {
            let mut windows = windows.lock().unwrap();
            windows.message(1, 0x0101, 0x12, 0); // WM_KEYUP, VK_MENU
            windows.message(1, 0x0102, 0x56, 0); // WM_CHAR, V
            windows.message(1, 0x0100, 0x56, 0); // WM_KEYDOWN, V
        }
        let carrier = |pressed| Event::Key { key: egui::Key::V, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        let paste = Event::Key {
            key: egui::Key::V,
            physical_key: Some(egui::Key::V),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::CTRL | egui::Modifiers::COMMAND,
        };
        let text = Event::Text("V".into());
        let receipt = |sequence| Some(ClipboardStamp { sequence, owner: Some(1), formats: None });
        CLIPBOARD_KEYS.with_borrow_mut(|keys| keys.set_native(viewport, vec![receipt(10), None, None, receipt(11)]));
        let mut raw = RawInput { events: vec![carrier(true), text.clone(), carrier(false), paste.clone()], ..Default::default() };
        typed_input(&windows, &ctx, &mut raw);
        assert_eq!(raw.events, [text, paste]);
        let receipts = CLIPBOARD_KEYS.with_borrow_mut(|keys| keys.take_native(viewport));
        assert_eq!(receipts.iter().map(|offer| offer.as_ref().map(|offer| offer.sequence)).collect::<Vec<_>>(), [None, Some(11)]);
    }
}
