//! Alt + numeric-keypad codes on Windows (#5108): holding Alt, typing a decimal code on the
//! numeric keypad (NumLock on) and releasing Alt types that character (`Alt+0176` → `°`).
//!
//! Windows does the work: when Alt comes up after keypad digits, `TranslateMessage` posts a
//! `WM_CHAR` holding the character the code stands for (in the system's ANSI code page for a code
//! with a leading 0, else its OEM code page), the convention every Windows text field follows
//! (<https://learn.microsoft.com/en-us/windows/win32/inputdev/about-keyboard-input>). winit reports
//! that character as a key press of its own after Alt's release, and egui hands it to the frame as
//! typed text, so the Type tool (or a panel's text field) types it like any other character, in the
//! same undo step as the typing round it. winit's message hook ([`msg_hook`]) sees each keyboard
//! message before winit handles it: [`AltCodes`] notes the keypad digits typed with Alt held, and
//! [`raw_input_hook`] takes them out of the frame, so they don't run a shortcut bound to Alt and a
//! digit and the framework does not compose the same code a second time. [`raw_input_hook`] also
//! tells the framework that the Alt hold had digits typed in it (`alt_code_digits_taken`), so it
//! does not read Alt's release as a lone Alt (an alert in a field that holds drafts, or the menu bar
//! taking the focus).
//!
//! With NumLock off the keypad keys arrive as Insert, End, Down, Page Down, Left, Clear, Right,
//! Home, Up and Page Up, and Windows still composes the code from them. They are told from the
//! separate navigation keys by the extended-key flag, which only the separate keys set
//! (<https://learn.microsoft.com/en-us/windows/win32/inputdev/about-keyboard-input#extended-key-flag>),
//! so with Alt held they count as digits and are taken out of the frame too, rather than moving
//! the caret before the character arrives.
//!
//! egui reports a keypad digit as the same key as the digit above the letters and tells them apart
//! only by the physical key. On the other platforms the framework types keypad codes itself, and on
//! every platform Alt with a top-row digit stays a key press (`AltCodeKeys::Keypad`, set in the
//! app's root values).

#![cfg_attr(not(windows), allow(dead_code))]

use std::cell::RefCell;

use egui::{Event, Key};

#[cfg(windows)]
const WM_KEYDOWN: u32 = 0x0100;
const WM_SYSKEYDOWN: u32 = 0x0104;
const WM_SYSKEYUP: u32 = 0x0105;
#[cfg(windows)]
const WM_SYSCHAR: u32 = 0x0106;
/// `VK_NUMPAD0` to `VK_NUMPAD9` (`winuser.h`): keypad digits with NumLock on.
const VK_NUMPAD0: usize = 0x60;
const VK_NUMPAD9: usize = 0x69;
/// The keypad's virtual keys with NumLock off, by digit (`winuser.h`): `VK_INSERT`, `VK_END`,
/// `VK_DOWN`, `VK_NEXT`, `VK_LEFT`, `VK_CLEAR`, `VK_RIGHT`, `VK_HOME`, `VK_UP` and `VK_PRIOR`.
const NUMLOCK_OFF_KEYS: [usize; 10] = [0x2D, 0x23, 0x28, 0x22, 0x25, 0x0C, 0x27, 0x24, 0x26, 0x21];
/// The physical keys egui reports for the keypad's keys, by digit, with NumLock on or off.
const KEYPAD_KEYS: [Key; 10] =
    [Key::Numpad0, Key::Numpad1, Key::Numpad2, Key::Numpad3, Key::Numpad4, Key::Numpad5, Key::Numpad6, Key::Numpad7, Key::Numpad8, Key::Numpad9];
/// Bit 24 of a key message's `lParam`: an extended key, such as the navigation keys beside the
/// keypad (the keypad's own keys clear it).
const EXTENDED_KEY: isize = 1 << 24;

thread_local! {
    /// The UI thread's sequence: [`msg_hook`] and [`raw_input_hook`] both run on it.
    static CODES: RefCell<AltCodes> = RefCell::new(AltCodes::default());
}

/// The keypad digits of Alt + keypad codes, from the keyboard messages of the thread's queue.
#[derive(Default)]
struct AltCodes {
    /// The digits of the keypad presses and releases with Alt held since the last frame, which
    /// egui reports as Alt and a digit (or, with NumLock off, Alt and a navigation key): taken
    /// out of the frame.
    keypad_events: Vec<usize>,
}

/// The digit a keypad key stands for in an Alt code: `wparam` is its virtual-key code and
/// `lparam` the message's flags.
fn keypad_digit(wparam: usize, lparam: isize) -> Option<usize> {
    if (VK_NUMPAD0..=VK_NUMPAD9).contains(&wparam) {
        return Some(wparam - VK_NUMPAD0);
    }
    if lparam & EXTENDED_KEY != 0 {
        return None;
    }
    NUMLOCK_OFF_KEYS.iter().position(|&k| k == wparam)
}

impl AltCodes {
    /// Note a keyboard message `message` with `wparam` (the virtual-key code, or a UTF-16 unit)
    /// and `lparam` (its flags). Windows sends a key pressed or released with Alt held as a system
    /// key.
    fn message(&mut self, message: u32, wparam: usize, lparam: isize) {
        if matches!(message, WM_SYSKEYDOWN | WM_SYSKEYUP)
            && let Some(d) = keypad_digit(wparam, lparam)
        {
            self.keypad_events.push(d);
        }
    }

    /// Take the keypad digits typed with Alt held since the last frame out of the frame `events`.
    /// The characters the codes type stay in `events` as winit reported them. Returns whether it
    /// took any digit out.
    #[cfg(test)]
    fn drain(&mut self, events: &mut Vec<Event>) -> bool {
        self.drain_with_removed(events, |_| {})
    }

    fn drain_with_removed(&mut self, events: &mut Vec<Event>, mut removed: impl FnMut(usize)) -> bool {
        let mut keypad = std::mem::take(&mut self.keypad_events);
        if keypad.is_empty() {
            return false;
        }
        let before = events.len();
        let mut indices = 0..;
        events.retain(|e| {
            let index = indices.next().unwrap_or_default();
            let Event::Key { physical_key, modifiers, .. } = e else {
                return true;
            };
            if !modifiers.alt {
                return true;
            }
            // The first keypad key still to take out on the physical key `physical_key`. egui reports a
            // keypad digit as the same logical key as the top-row digit, so a top-row Alt and digit in
            // the same frame is left in the frame.
            let on_key = |d: &usize| KEYPAD_KEYS.get(*d).is_some_and(|k| *physical_key == Some(*k));
            match keypad.iter().position(on_key) {
                Some(i) => {
                    keypad.remove(i);
                    removed(index);
                    false
                }
                None => true,
            }
        });
        events.len() < before
    }
}

/// winit's message hook for the keyboard: notes the keypad digits typed with Alt held, and hands
/// each message to `windows_symbol_chars`. It never consumes the message.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn msg_hook(msg: *const std::ffi::c_void) {
    use windows::Win32::UI::WindowsAndMessaging::MSG;
    // SAFETY: winit passes the `MSG` that `PeekMessageW` has just filled, which lives for this
    // call; `as_ref` gives `None` for a null pointer.
    let Some(msg) = (unsafe { msg.cast::<MSG>().as_ref() }) else {
        return;
    };
    // Symbol-font characters (NHM Writer legacy Tamil), which egui-winit drops.
    crate::windows_symbol_chars::message(msg.message, msg.wParam.0);
    if (WM_KEYDOWN..=WM_SYSCHAR).contains(&msg.message) {
        CODES.with(|c| {
            if let Ok(mut c) = c.try_borrow_mut() {
                c.message(msg.message, msg.wParam.0, msg.lParam.0);
            }
        });
    }
}

/// Before egui reads the main window's frame: takes the keypad digits typed with Alt held out of
/// it. When it takes any out, it tells the framework in `ctx` that the Alt hold had digits typed in
/// it.
pub fn raw_input_hook(ctx: &egui::Context, raw: &mut egui::RawInput, removed: impl FnMut(usize)) {
    let taken = CODES.with(|c| c.try_borrow_mut().is_ok_and(|mut c| c.drain_with_removed(&mut raw.events, removed)));
    if taken {
        craft::ui::runtime::egui::input::alt_code_digits_taken(ctx, raw.viewport_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALT: usize = 0x12;
    const WM_KEYDOWN: u32 = 0x0100;
    const WM_KEYUP: u32 = 0x0101;
    const WM_CHAR: u32 = 0x0102;

    /// Alt held, keypad digits `code`, Alt released, and the character Windows then posts.
    fn alt_code(c: &mut AltCodes, code: &str, posted: u16) {
        c.message(WM_SYSKEYDOWN, ALT, 0);
        for d in code.bytes() {
            let vk = VK_NUMPAD0 + usize::from(d - b'0');
            c.message(WM_SYSKEYDOWN, vk, 0);
            c.message(WM_SYSKEYUP, vk, 0);
        }
        c.message(WM_KEYUP, ALT, 0);
        c.message(WM_CHAR, usize::from(posted), 0);
    }

    /// The top-row digit keys, by digit: the logical keys egui reports for the keypad digits with
    /// NumLock on.
    const DIGIT_KEYS: [Key; 10] = [Key::Num0, Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];

    /// A key that is not on the keypad: egui reports `key` as both its logical and its physical key.
    fn key(key: Key, alt: bool, pressed: bool) -> Event {
        let modifiers = egui::Modifiers { alt, ..Default::default() };
        Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers }
    }

    /// The keypad's key for digit `d`, which egui reports as the logical key `key`.
    fn keypad_key(key: Key, d: usize, alt: bool, pressed: bool) -> Event {
        let modifiers = egui::Modifiers { alt, ..Default::default() };
        Event::Key { key, physical_key: Some(KEYPAD_KEYS[d]), pressed, repeat: false, modifiers }
    }

    /// The keypad digit `d` with NumLock on.
    fn keypad(d: usize, alt: bool, pressed: bool) -> Event {
        keypad_key(DIGIT_KEYS[d], d, alt, pressed)
    }

    #[test]
    fn an_alt_codes_keypad_digits_are_taken_out_and_its_character_stays() {
        let mut c = AltCodes::default();
        alt_code(&mut c, "0176", 0xB0);
        alt_code(&mut c, "0151", 0x2014);
        // The characters as winit reports them after each Alt release.
        let mut events =
            vec![keypad(0, true, true), keypad(0, true, false), keypad(1, false, true), Event::Text("°".into()), Event::Text("—".into())];
        let mut removed = Vec::new();
        assert!(c.drain_with_removed(&mut events, |index| removed.push(index)));
        assert_eq!(removed, [0, 1]);
        // The keypad digits typed with Alt are gone (eight presses and eight releases, two here);
        // the digit typed without Alt and the characters stay, each once.
        assert_eq!(events, vec![keypad(1, false, true), Event::Text("°".into()), Event::Text("—".into())]);
        let mut events = vec![keypad(0, true, true)];
        assert!(!c.drain(&mut events));
        assert_eq!(events.len(), 1, "counts don't carry over to a later frame");
    }

    /// egui reports keypad 2 and the top-row 2 as the same logical key. When both come with Alt in
    /// one frame, the keypad 2 is taken out and the top-row 2 stays for the shortcuts, whichever
    /// comes first.
    #[test]
    fn a_top_row_alt_digit_in_the_same_frame_stays() {
        let mut c = AltCodes::default();
        c.message(WM_SYSKEYDOWN, ALT, 0);
        c.message(WM_SYSKEYDOWN, VK_NUMPAD0 + 2, 0);
        let mut events = vec![key(Key::Num2, true, true), keypad(2, true, true)];
        assert!(c.drain(&mut events));
        assert_eq!(events, vec![key(Key::Num2, true, true)]);

        c.message(WM_SYSKEYUP, VK_NUMPAD0 + 2, 0);
        let mut events = vec![keypad(2, true, false), key(Key::Num2, true, false)];
        assert!(c.drain(&mut events));
        assert_eq!(events, vec![key(Key::Num2, true, false)]);
    }

    /// winit reports the character a code types, so the hook adds none of its own: a code's
    /// `WM_CHAR`, the two halves of a code above the basic plane, and a character without a code
    /// before it give the frame no text.
    #[test]
    fn the_hook_types_no_character_of_its_own() {
        let mut c = AltCodes::default();
        alt_code(&mut c, "0176", 0xB0);
        c.message(WM_SYSKEYDOWN, ALT, 0);
        c.message(WM_SYSKEYDOWN, VK_NUMPAD0 + 1, 0);
        c.message(WM_KEYUP, ALT, 0);
        c.message(WM_CHAR, 0xD83D, 0);
        c.message(WM_CHAR, 0xDE00, 0);
        c.message(WM_KEYDOWN, 0x41, 0);
        c.message(WM_CHAR, usize::from(b'a'), 0);
        let mut events = vec![];
        c.drain(&mut events);
        assert!(events.is_empty(), "{events:?}");
    }

    #[test]
    fn alt_with_another_key_keeps_its_shortcut() {
        let mut c = AltCodes::default();
        c.message(WM_SYSKEYDOWN, ALT, 0);
        c.message(WM_SYSKEYDOWN, VK_NUMPAD0 + 1, 0);
        // Alt+F: a shortcut, not a code.
        c.message(WM_SYSKEYDOWN, 0x46, 0);
        c.message(WM_KEYUP, ALT, 0);
        let mut events = vec![keypad(1, true, true), key(Key::F, true, true)];
        c.drain(&mut events);
        assert_eq!(events, vec![key(Key::F, true, true)]);
    }

    /// Alt held, keypad digits `code` with NumLock off (keypad Insert, End, …, flags without the
    /// extended-key bit), Alt released, and the character Windows then posts.
    fn alt_code_numlock_off(c: &mut AltCodes, code: &str, posted: u16) {
        c.message(WM_SYSKEYDOWN, ALT, 0);
        for d in code.bytes() {
            let vk = NUMLOCK_OFF_KEYS[usize::from(d - b'0')];
            c.message(WM_SYSKEYDOWN, vk, 0);
            c.message(WM_SYSKEYUP, vk, 0);
        }
        c.message(WM_KEYUP, ALT, 0);
        c.message(WM_CHAR, usize::from(posted), 0);
    }

    #[test]
    fn with_numlock_off_the_keypad_keys_leave_the_caret_alone() {
        let mut c = AltCodes::default();
        alt_code_numlock_off(&mut c, "0176", 0xB0);
        // What egui reports for keypad 0, 1, 7 and 6 with NumLock off and Alt held, a press and a
        // release each, then the character winit reports and a plain Home typed after Alt came up.
        let mut events = vec![];
        for (k, d) in [(Key::Insert, 0), (Key::End, 1), (Key::Home, 7), (Key::ArrowRight, 6)] {
            events.push(keypad_key(k, d, true, true));
            events.push(keypad_key(k, d, true, false));
        }
        events.push(Event::Text("°".into()));
        events.push(key(Key::Home, false, true));
        c.drain(&mut events);
        assert_eq!(events, vec![Event::Text("°".into()), key(Key::Home, false, true)]);
    }

    #[test]
    fn with_numlock_off_keypad_five_counts_too() {
        let mut c = AltCodes::default();
        // Keypad 5 is Clear, which egui reports as the top-row 5. 0151 uses Insert, End and Clear;
        // 0234 uses Insert, Down, Page Down and Left.
        alt_code_numlock_off(&mut c, "0151", 0x2014);
        alt_code_numlock_off(&mut c, "0234", 0xEA);
        let mut events = vec![
            keypad_key(Key::Num5, 5, true, true),
            Event::Text("—".into()),
            keypad_key(Key::ArrowDown, 2, true, true),
            keypad_key(Key::PageDown, 3, true, true),
            keypad_key(Key::ArrowLeft, 4, true, true),
            Event::Text("ê".into()),
        ];
        c.drain(&mut events);
        assert_eq!(events, vec![Event::Text("—".into()), Event::Text("ê".into())]);
    }

    #[test]
    fn the_separate_navigation_keys_still_move_the_caret() {
        let mut c = AltCodes::default();
        c.message(WM_SYSKEYDOWN, ALT, 0);
        c.message(WM_SYSKEYDOWN, NUMLOCK_OFF_KEYS[1], 0);
        c.message(WM_SYSKEYUP, NUMLOCK_OFF_KEYS[1], 0);
        // Alt+Home on the separate Home key (extended): a shortcut, not a digit.
        c.message(WM_SYSKEYDOWN, NUMLOCK_OFF_KEYS[7], EXTENDED_KEY);
        c.message(WM_SYSKEYUP, NUMLOCK_OFF_KEYS[7], EXTENDED_KEY);
        c.message(WM_KEYUP, ALT, 0);
        let mut events =
            vec![keypad_key(Key::End, 1, true, true), keypad_key(Key::End, 1, true, false), key(Key::Home, true, true), key(Key::Home, true, false)];
        c.drain(&mut events);
        assert_eq!(events, vec![key(Key::Home, true, true), key(Key::Home, true, false)]);
    }

    /// One frame of the framework's test window: Windows' key `messages` reach [`msg_hook`]'s
    /// state, then `events` pass through [`raw_input_hook`] before the frame reads them.
    fn hooked_frame(frames: &mut craft::ui::testing::Frames, show: &mut dyn FnMut(&mut egui::Ui), messages: &[(u32, usize)], events: Vec<Event>) {
        CODES.with(|c| {
            let mut c = c.borrow_mut();
            for &(message, wparam) in messages {
                c.message(message, wparam, 0);
            }
        });
        let mut raw = egui::RawInput { events, ..Default::default() };
        raw_input_hook(&frames.ctx, &mut raw, |_| {});
        frames.frame(raw.events, &mut *show);
    }

    /// After a code Windows composed, the framework does not read Alt's release as a lone Alt: a
    /// tool that claims the Alt tap gets none, and the code's character, which winit reports after
    /// the release, is typed once. A lone Alt after it is a tap again.
    #[test]
    fn the_alt_release_after_a_composed_code_is_no_lone_alt() {
        use craft::ui::runtime::env::{AltCodeKeys, RootEnv};
        use craft::ui::runtime::keys::{claim_alt_tap, take_alt_tap};
        use std::cell::Cell;
        use std::rc::Rc;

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

        let alt = |down: bool| Event::ModifiersChanged(if down { egui::Modifiers::ALT } else { egui::Modifiers::NONE });
        let keypad = |d: usize, pressed: bool| Event::Key {
            key: DIGIT_KEYS[d],
            physical_key: Some(KEYPAD_KEYS[d]),
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::ALT,
        };
        hooked_frame(&mut frames, &mut show, &[(WM_SYSKEYDOWN, ALT)], vec![alt(true)]);
        for d in [0, 2, 3, 3] {
            let vk = VK_NUMPAD0 + d;
            hooked_frame(&mut frames, &mut show, &[(WM_SYSKEYDOWN, vk), (WM_SYSKEYUP, vk)], vec![keypad(d, true), keypad(d, false)]);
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

    #[test]
    fn numlock_off_keys_without_alt_are_left_alone() {
        let mut c = AltCodes::default();
        c.message(WM_KEYDOWN, NUMLOCK_OFF_KEYS[7], 0);
        c.message(WM_KEYUP, NUMLOCK_OFF_KEYS[7], 0);
        let mut events = vec![key(Key::Home, false, true), key(Key::Home, false, false)];
        c.drain(&mut events);
        assert_eq!(events.len(), 2);
    }
}
