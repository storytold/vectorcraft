//! The app's native windows on Windows, each with the keyboard messages it has received since its
//! last frame.
//!
//! winit's message hook gets every message of the UI thread, whichever window it is for, and each
//! viewport's input is prepared on its own. [`InputWindows`] records which native window a viewport
//! has, and keeps the Alt + keypad digits (`windows_alt_codes`) and the characters egui does not
//! report (`windows_symbol_chars`) of each window apart, so a frame takes only what was typed in its own
//! window. `windows_clipboard::Hooks` keeps the record as eframe creates and drops windows, and
//! hands each frame its input.

#![cfg_attr(not(windows), allow(dead_code))]

use egui::{Context, ViewportId, ViewportIdMap};

use super::windows_alt_codes::AltCodes;
use super::windows_symbol_chars::SymbolChars;

/// What one window's keyboard messages leave for its next frame.
#[derive(Default)]
pub(crate) struct Keyboard {
    /// The keypad digits typed with Alt held, which leave the frame.
    pub(crate) alt_codes: AltCodes,
    /// The symbol-font characters and the emoji that come in two halves, which go into the frame among its text and key presses.
    pub(crate) symbols: SymbolChars,
}

struct InputWindow {
    /// The window's `HWND`.
    handle: usize,
    /// The egui context of its frames, once it has had one.
    context: Option<Context>,
    keyboard: Keyboard,
}

/// The native window of each viewport.
#[derive(Default)]
pub(crate) struct InputWindows {
    windows: ViewportIdMap<InputWindow>,
}

impl InputWindows {
    /// `viewport` got the native window `handle`, with nothing typed in it yet. It replaces the
    /// viewport's earlier window, and any viewport still recorded with that handle, which Windows
    /// can give to a new window once the old one is gone.
    pub(crate) fn created(&mut self, viewport: ViewportId, handle: usize) {
        self.windows.retain(|_, window| window.handle != handle);
        self.windows.insert(viewport, InputWindow { handle, context: None, keyboard: Keyboard::default() });
    }

    /// The window of `viewport` is gone, with what was typed in it.
    pub(crate) fn destroyed(&mut self, viewport: ViewportId) {
        self.windows.remove(&viewport);
    }

    /// The `HWND` of the window `viewport` has.
    pub(crate) fn handle(&self, viewport: ViewportId) -> Option<usize> {
        self.windows.get(&viewport).map(|window| window.handle)
    }

    /// What was typed in the window of `viewport`. Saves its context for repaint requests.
    pub(crate) fn keyboard(&mut self, viewport: ViewportId, ctx: &Context) -> Option<&mut Keyboard> {
        let window = self.windows.get_mut(&viewport)?;
        window.context.get_or_insert_with(|| ctx.clone());
        Some(&mut window.keyboard)
    }

    /// Note a keyboard message for the window `handle`. One for a window that no viewport has, such
    /// as a system dialog's, is left out.
    pub(crate) fn message(&mut self, handle: usize, message: u32, wparam: usize, lparam: isize) {
        if let Some((&viewport, window)) = self.windows.iter_mut().find(|(_, window)| window.handle == handle) {
            window.keyboard.alt_codes.message(message, wparam, lparam);
            // A character posted without a key press can arrive without a winit event.
            if window.keyboard.symbols.message(message, wparam)
                && let Some(ctx) = &window.context
            {
                ctx.request_repaint_of(viewport);
            }
        }
    }
}

/// winit's message hook for the keyboard: notes each keyboard message in `windows` for the window
/// it is sent to. It never consumes the message.
#[cfg(windows)]
#[allow(unsafe_code)]
pub(crate) fn msg_hook(windows: &std::sync::Mutex<InputWindows>, msg: *const std::ffi::c_void) {
    use windows::Win32::UI::WindowsAndMessaging::{MSG, WM_KEYDOWN, WM_SYSCHAR};
    // SAFETY: winit passes the `MSG` that `PeekMessageW` has just filled, which lives for this
    // call; `as_ref` gives `None` for a null pointer.
    let Some(msg) = (unsafe { msg.cast::<MSG>().as_ref() }) else {
        return;
    };
    if (WM_KEYDOWN..=WM_SYSCHAR).contains(&msg.message) {
        let mut windows = windows.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        windows.message(msg.hwnd.0 as usize, msg.message, msg.wParam.0, msg.lParam.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Key, Modifiers};

    const WM_KEYDOWN: u32 = 0x0100;
    const WM_CHAR: u32 = 0x0102;
    const WM_SYSKEYDOWN: u32 = 0x0104;
    const WM_SYSCHAR: u32 = 0x0106;
    const VK_NUMPAD0: usize = 0x60;
    const VK_BACK: usize = 0x08;

    /// What `viewport`'s frame holds after its window's keyboard has gone through `events`, in the
    /// order `windows_clipboard` uses.
    fn frame(windows: &mut InputWindows, viewport: ViewportId, mut events: Vec<Event>) -> Vec<Event> {
        let keyboard = windows.keyboard(viewport, &Context::default()).expect("the viewport has a window");
        keyboard.symbols.drain(&mut events);
        keyboard.alt_codes.drain(&mut events);
        events
    }

    #[test]
    fn each_window_gets_only_what_was_typed_in_it() {
        let floating = ViewportId::from_hash_of("floating");
        let mut windows = InputWindows::default();
        windows.created(ViewportId::ROOT, 1);
        windows.created(floating, 2);
        windows.message(2, WM_SYSKEYDOWN, VK_NUMPAD0, 0);
        windows.message(2, WM_CHAR, 0xF0E3, 0);
        windows.message(2, WM_KEYDOWN, VK_BACK, 0);

        let digit = Event::Key { key: Key::Num0, physical_key: Some(Key::Numpad0), pressed: true, repeat: false, modifiers: Modifiers::ALT };
        let backspace = Event::Key { key: Key::Backspace, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        // The main window's frame comes first, with an Alt and keypad digit of its own.
        assert_eq!(frame(&mut windows, ViewportId::ROOT, vec![digit.clone()]), std::slice::from_ref(&digit));
        assert_eq!(frame(&mut windows, floating, vec![digit, backspace.clone()]), [Event::Text("\u{F0E3}".into()), backspace]);
        assert!(frame(&mut windows, floating, vec![]).is_empty(), "nothing carries over to a later frame");
    }

    /// An emoji's halves join only within one window, and the second half asks for a frame of it.
    #[test]
    fn an_emojis_halves_join_in_their_own_window() {
        const VK_PACKET: usize = 0xE7;
        let floating = ViewportId::from_hash_of("floating");
        let ctx = Context::default();
        let mut windows = InputWindows::default();
        windows.created(ViewportId::ROOT, 1);
        windows.created(floating, 2);
        windows.keyboard(floating, &ctx).expect("the window was made");
        for (handle, unit) in [(2, 0xD83D), (1, 0xDE00), (2, 0xDE00)] {
            assert!(!ctx.has_requested_repaint_for(&floating), "no character is whole yet");
            windows.message(handle, WM_KEYDOWN, VK_PACKET, 0);
            windows.message(handle, WM_CHAR, unit, 0);
        }
        assert!(ctx.has_requested_repaint_for(&floating));
        assert!(frame(&mut windows, ViewportId::ROOT, vec![]).is_empty(), "the other window got a lone half");
        assert_eq!(frame(&mut windows, floating, vec![]), [Event::Text("\u{1F600}".into())]);
    }

    /// A symbol posted before the window has had a frame, when there is no context to ask for one,
    /// is in its first frame.
    #[test]
    fn a_symbol_posted_before_the_first_frame_is_typed_in_it() {
        let mut windows = InputWindows::default();
        windows.created(ViewportId::ROOT, 1);
        windows.message(1, WM_CHAR, 0xF0E3, 0);
        assert_eq!(frame(&mut windows, ViewportId::ROOT, vec![]), [Event::Text("\u{F0E3}".into())]);
        assert!(frame(&mut windows, ViewportId::ROOT, vec![]).is_empty());
    }

    #[test]
    fn a_new_window_starts_with_nothing_typed() {
        let (a, b) = (ViewportId::from_hash_of("a"), ViewportId::from_hash_of("b"));
        let mut windows = InputWindows::default();
        // A window no viewport has.
        windows.message(1, WM_CHAR, 0xF0E3, 0);
        windows.created(a, 1);
        assert!(frame(&mut windows, a, vec![]).is_empty());

        // The viewport's window is made again.
        windows.message(1, WM_CHAR, 0xF0E3, 0);
        windows.created(a, 2);
        assert_eq!(windows.handle(a), Some(2));
        assert!(frame(&mut windows, a, vec![]).is_empty());

        // Another viewport's window gets the handle.
        windows.message(2, WM_CHAR, 0xF0E3, 0);
        windows.created(b, 2);
        assert_eq!((windows.handle(a), windows.handle(b)), (None, Some(2)));
        assert!(frame(&mut windows, b, vec![]).is_empty());

        windows.message(2, WM_CHAR, 0xF0E3, 0);
        windows.destroyed(b);
        assert_eq!(windows.handle(b), None);
        windows.created(b, 2);
        assert!(frame(&mut windows, b, vec![]).is_empty());
    }

    #[test]
    fn a_posted_symbol_requests_a_repaint_of_its_viewport() {
        // A new context counts a repaint of the root viewport as requested, so both are others.
        let (floating, other) = (ViewportId::from_hash_of("floating"), ViewportId::from_hash_of("other"));
        let mut windows = InputWindows::default();
        windows.created(other, 1);
        for (handle, message) in [(2, WM_CHAR), (3, WM_SYSCHAR)] {
            let ctx = Context::default();
            windows.created(floating, handle);
            assert!(windows.keyboard(other, &ctx).is_some());
            assert!(windows.keyboard(floating, &ctx).is_some());

            windows.message(handle, message, usize::from(b'a'), 0);
            assert!(!ctx.has_requested_repaint_for(&floating));
            windows.message(handle, message, 0xF0E3, 0);
            assert!(ctx.has_requested_repaint_for(&floating));
            assert!(!ctx.has_requested_repaint_for(&other));
            assert_eq!(frame(&mut windows, floating, vec![]), [Event::Text("\u{F0E3}".into())]);
        }
    }
}
