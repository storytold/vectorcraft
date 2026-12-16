use std::io;
use std::sync::{Arc, Mutex};

use eframe::{NativeKeyToken, ViewportHooks, WindowsClipboardOutput, WindowsClipboardPublication, WindowsClipboardPublisher};
use egui::{Context, Event, RawInput, ViewportId};
use winit::window::Window;

use super::clipboard::{self, ClipboardStamp};
use super::host_services::{CLIPBOARD_KEYS, KeyReceipts};

#[derive(Default)]
pub(crate) struct Hooks {
    contexts: Mutex<egui::ViewportIdMap<Context>>,
    owners: Arc<Mutex<egui::ViewportIdMap<usize>>>,
}

impl ViewportHooks for Hooks {
    fn window_created(&self, viewport: ViewportId, window: &Window) {
        #[cfg(feature = "wgpu")]
        super::window_frame::Hooks.window_created(viewport, window);
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(handle) = window.window_handle()
            && let RawWindowHandle::Win32(handle) = handle.as_raw()
        {
            self.owners.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(viewport, handle.hwnd.get() as usize);
        }
    }

    fn window_destroyed(&self, viewport: ViewportId) {
        #[cfg(feature = "wgpu")]
        super::window_frame::Hooks.window_destroyed(viewport);
        self.owners.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&viewport);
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
        let owners = Arc::clone(&self.owners);
        let context = ctx.clone();
        ctx.set_text_cut_publisher(Some(Arc::new(move |viewport, text| {
            let owner = owners.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&viewport).copied();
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

        super::super::windows_symbol_chars::message(0x0100, 0xe7);
        super::super::windows_symbol_chars::message(0x0102, 0xf0e3);
        super::super::windows_symbol_chars::message(0x0100, 0x56);
        rewrite_text_with_key_receipts(&mut raw, &mut receipts, super::super::windows_symbol_chars::raw_input_hook);
        assert!(matches!(raw.events.first(), Some(Event::Text(text)) if text == "\u{f0e3}"));
        assert_eq!(receipts.iter().map(|offer| offer.as_ref().map(|offer| offer.sequence)).collect::<Vec<_>>(), [None, Some(11), Some(12)]);

        raw.events.remove(1);
        remove_key_receipts(&mut receipts, &[1]);
        assert_eq!(receipts.iter().map(|offer| offer.as_ref().map(|offer| offer.sequence)).collect::<Vec<_>>(), [None, Some(12)]);
    }

    #[test]
    fn successive_app_filters_remove_receipts_by_sorted_original_event_slots() {
        let receipt = |sequence| Some(ClipboardStamp { sequence, owner: Some(1), formats: None });
        let mut receipts = vec![receipt(10), receipt(11), receipt(12), receipt(13)];

        // The input capture removed a non-key at original slot 1; layout text then removed
        // compacted slot 1, remapped to original slot 2. The app reports both original slots.
        remove_key_receipts(&mut receipts, &[1, 2]);

        assert_eq!(receipts.iter().map(|offer| offer.as_ref().map(|offer| offer.sequence)).collect::<Vec<_>>(), [Some(10), Some(13)]);
    }
}
