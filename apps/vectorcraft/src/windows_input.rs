//! Routes Windows keyboard workarounds to the native viewport that received the message.
//! The eframe viewport hooks cover the main window and both kinds of native child window.

#[cfg(windows)]
use std::cell::RefCell;
use std::collections::HashMap;
use std::num::NonZeroIsize;

use egui::{RawInput, ViewportId};
#[cfg(windows)]
use winit::raw_window_handle::{HasWindowHandle as _, RawWindowHandle};

use super::windows_alt_codes::AltCodes;
use super::windows_symbol_chars::SymbolChars;

#[derive(Default)]
struct Keyboard {
    alt: AltCodes,
    symbols: SymbolChars,
}

#[derive(Default)]
struct Viewports {
    windows: HashMap<ViewportId, (NonZeroIsize, Keyboard)>,
}

impl Viewports {
    fn register(&mut self, id: ViewportId, hwnd: NonZeroIsize) {
        self.windows.retain(|_, (old, _)| *old != hwnd);
        self.windows.insert(id, (hwnd, Keyboard::default()));
    }

    fn remove(&mut self, id: ViewportId) {
        self.windows.remove(&id);
    }

    fn message(&mut self, hwnd: NonZeroIsize, message: u32, wparam: usize, lparam: isize) {
        if let Some((_, keyboard)) = self.windows.values_mut().find(|(registered, _)| *registered == hwnd) {
            keyboard.alt.message(message, wparam, lparam);
            keyboard.symbols.message(message, wparam);
        }
    }

    fn drain(&mut self, ctx: &egui::Context, raw: &mut RawInput) {
        if let Some((_, keyboard)) = self.windows.get_mut(&raw.viewport_id) {
            if keyboard.alt.drain(&mut raw.events) {
                craft::ui::runtime::egui::input::alt_code_digits_taken(ctx, raw.viewport_id);
            }
            keyboard.symbols.drain(&mut raw.events);
        }
    }
}

#[cfg(windows)]
thread_local! {
    // winit's message hook and eframe's viewport hooks both run on the UI thread.
    static VIEWPORTS: RefCell<Viewports> = RefCell::new(Viewports::default());
}

#[cfg(windows)]
pub(super) struct Hooks;

#[cfg(windows)]
impl eframe::ViewportHooks for Hooks {
    fn window_created(&self, id: ViewportId, window: &winit::window::Window) {
        if let Ok(handle) = window.window_handle()
            && let RawWindowHandle::Win32(win32) = handle.as_raw()
        {
            VIEWPORTS.with(|viewports| viewports.borrow_mut().register(id, win32.hwnd));
        }
        // The frame guard may send window messages, so bind keyboard input first.
        #[cfg(feature = "wgpu")]
        eframe::ViewportHooks::window_created(&super::window_frame::Hooks, id, window);
    }

    fn window_destroyed(&self, id: ViewportId) {
        VIEWPORTS.with(|viewports| viewports.borrow_mut().remove(id));
        #[cfg(feature = "wgpu")]
        eframe::ViewportHooks::window_destroyed(&super::window_frame::Hooks, id);
    }

    fn raw_input(&self, ctx: &egui::Context, raw: &mut RawInput) {
        #[cfg(feature = "wgpu")]
        eframe::ViewportHooks::raw_input(&super::window_frame::Hooks, ctx, raw);
        VIEWPORTS.with(|viewports| viewports.borrow_mut().drain(ctx, raw));
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
pub(super) fn msg_hook(msg: *const std::ffi::c_void) {
    use windows::Win32::UI::WindowsAndMessaging::{MSG, WM_KEYDOWN, WM_SYSCHAR};

    // SAFETY: winit passes a live MSG from PeekMessageW for the duration of this call.
    let Some(msg) = (unsafe { msg.cast::<MSG>().as_ref() }) else { return };
    if (WM_KEYDOWN..=WM_SYSCHAR).contains(&msg.message)
        && let Some(hwnd) = NonZeroIsize::new(msg.hwnd.0 as isize)
    {
        VIEWPORTS.with(|viewports| {
            if let Ok(mut viewports) = viewports.try_borrow_mut() {
                viewports.message(hwnd, msg.message, msg.wParam.0, msg.lParam.0);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Key, Modifiers};

    const WM_KEYDOWN: u32 = 0x0100;
    const WM_CHAR: u32 = 0x0102;
    const WM_SYSKEYDOWN: u32 = 0x0104;
    const WM_SYSKEYUP: u32 = 0x0105;
    const WM_KEYUP: u32 = 0x0101;
    const ALT: usize = 0x12;

    fn raw(viewport_id: ViewportId, events: Vec<Event>) -> RawInput {
        RawInput { viewport_id, events, ..Default::default() }
    }

    fn press(key: Key, modifiers: Modifiers) -> Event {
        Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers }
    }

    #[test]
    fn each_window_drains_its_own_keypad_and_symbol_input_once() {
        let ctx = egui::Context::default();
        let mut viewports = Viewports::default();
        let root = ViewportId::ROOT;
        let floating = ViewportId::from_hash_of("floating");
        let root_hwnd = NonZeroIsize::new(1).unwrap();
        let float_hwnd = NonZeroIsize::new(2).unwrap();
        viewports.register(root, root_hwnd);
        viewports.register(floating, float_hwnd);

        viewports.message(float_hwnd, WM_SYSKEYDOWN, 0x60, 0); // VK_NUMPAD0
        viewports.message(root_hwnd, WM_KEYDOWN, 0x41, 0); // A
        viewports.message(float_hwnd, WM_CHAR, 0x00B0, 0); // Alt-code result from winit
        viewports.message(float_hwnd, WM_CHAR, 0xF0E3, 0); // Tamil symbol
        viewports.message(float_hwnd, WM_KEYDOWN, 0x08, 0); // Backspace
        let digit = Event::Key { key: Key::Num0, physical_key: Some(Key::Numpad0), pressed: true, repeat: false, modifiers: Modifiers::ALT };
        let backspace = press(Key::Backspace, Modifiers::NONE);
        let mut root_frame = raw(root, vec![digit.clone(), Event::Text("a".into())]);
        viewports.drain(&ctx, &mut root_frame);
        assert_eq!(root_frame.events, [digit.clone(), Event::Text("a".into())]);

        let alt_character = Event::Text("°".into());
        let symbol = Event::Text("\u{F0E3}".into());
        let mut floating_frame = raw(floating, vec![digit, alt_character.clone(), backspace.clone()]);
        viewports.drain(&ctx, &mut floating_frame);
        assert_eq!(floating_frame.events, [alt_character, symbol, backspace]);
        let mut next = raw(floating, vec![]);
        viewports.drain(&ctx, &mut next);
        assert!(next.events.is_empty());
    }

    #[test]
    fn recreated_windows_do_not_inherit_queued_messages() {
        let ctx = egui::Context::default();
        let mut viewports = Viewports::default();
        let a = ViewportId::from_hash_of("a");
        let b = ViewportId::from_hash_of("b");
        let hwnd = NonZeroIsize::new(1).unwrap();
        let other = NonZeroIsize::new(2).unwrap();
        viewports.message(hwnd, WM_CHAR, 0xF0E3, 0);
        viewports.register(a, hwnd);
        let mut fresh = raw(a, vec![]);
        viewports.drain(&ctx, &mut fresh);
        assert!(fresh.events.is_empty());

        viewports.message(hwnd, WM_CHAR, 0xF0E3, 0);
        viewports.register(a, other);
        viewports.register(b, hwnd);
        let mut reused = raw(b, vec![]);
        viewports.drain(&ctx, &mut reused);
        viewports.drain(&ctx, &mut fresh);
        assert!(reused.events.is_empty() && fresh.events.is_empty());

        viewports.message(hwnd, WM_CHAR, 0xF0E3, 0);
        viewports.remove(b);
        viewports.register(b, hwnd);
        viewports.drain(&ctx, &mut reused);
        assert!(reused.events.is_empty());
    }

    /// After a code Windows composed, the framework does not read Alt's release as a lone Alt: a
    /// tool that claims the Alt tap gets none, and the code's character, which winit reports after
    /// the release, is typed once. A lone Alt after it is a tap again.
    #[test]
    fn the_alt_release_after_a_composed_code_is_no_lone_alt() {
        use craft::ui::runtime::env::{AltCodeKeys, RootEnv};
        use craft::ui::runtime::keys::{claim_alt_tap, take_alt_tap};
        use std::cell::{Cell, RefCell};
        use std::rc::Rc;

        let root = ViewportId::ROOT;
        let hwnd = NonZeroIsize::new(1).unwrap();
        let mut viewports = Viewports::default();
        viewports.register(root, hwnd);
        let mut frames = craft::ui::testing::Frames::new();
        craft::ui::testing::windows::set_os(&frames.ctx, craft::host::target::Os::Windows);
        frames.root(RootEnv::default().alt_code_keys(AltCodeKeys::Keypad));
        let tool = craft::ui::testing::focus::named_id("alt tap tool");
        let (taps, text) = (Rc::new(Cell::new(0)), Rc::new(RefCell::new(String::new())));
        let mut show = {
            let (taps, text) = (Rc::clone(&taps), Rc::clone(&text));
            move |ui: &mut egui::Ui| {
                taps.set(taps.get() + usize::from(take_alt_tap(ui.ctx(), tool)));
                claim_alt_tap(ui.ctx(), tool);
                ui.input(|input| {
                    for event in &input.events {
                        if let Event::Text(t) = event {
                            text.borrow_mut().push_str(t);
                        }
                    }
                });
            }
        };
        frames.frame(vec![], &mut show);
        frames.frame(vec![], &mut show);

        let mut hooked_frame =
            |frames: &mut craft::ui::testing::Frames, show: &mut dyn FnMut(&mut egui::Ui), messages: &[(u32, usize)], events: Vec<Event>| {
                for &(message, wparam) in messages {
                    viewports.message(hwnd, message, wparam, 0);
                }
                let mut input = raw(root, events);
                viewports.drain(&frames.ctx, &mut input);
                frames.frame(input.events, &mut *show);
            };

        let alt = |down: bool| Event::ModifiersChanged(if down { egui::Modifiers::ALT } else { egui::Modifiers::NONE });
        let keypad = |key: Key, physical: Key, pressed: bool| Event::Key {
            key,
            physical_key: Some(physical),
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::ALT,
        };
        hooked_frame(&mut frames, &mut show, &[(WM_SYSKEYDOWN, ALT)], vec![alt(true)]);
        for (vk, key, physical) in
            [(0x60, Key::Num0, Key::Numpad0), (0x62, Key::Num2, Key::Numpad2), (0x63, Key::Num3, Key::Numpad3), (0x63, Key::Num3, Key::Numpad3)]
        {
            hooked_frame(
                &mut frames,
                &mut show,
                &[(WM_SYSKEYDOWN, vk), (WM_SYSKEYUP, vk)],
                vec![keypad(key, physical, true), keypad(key, physical, false)],
            );
        }
        // Alt's release, then the character winit reports for the `WM_CHAR` that follows it.
        hooked_frame(&mut frames, &mut show, &[(WM_KEYUP, ALT), (WM_CHAR, 0xE9)], vec![alt(false), Event::Text("é".into())]);
        frames.frame(vec![], &mut show);
        assert_eq!((taps.get(), text.take()), (0, "é".to_owned()), "the code's Alt release is no Alt tap, and its character is typed once");

        hooked_frame(&mut frames, &mut show, &[(WM_SYSKEYDOWN, ALT)], vec![alt(true)]);
        hooked_frame(&mut frames, &mut show, &[(WM_KEYUP, ALT)], vec![alt(false)]);
        frames.frame(vec![], &mut show);
        assert_eq!(taps.get(), 1, "a lone Alt after the code is a tap");
    }
}
