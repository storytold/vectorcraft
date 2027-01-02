//! Typed characters that egui does not report on Windows: a symbol font's characters, and an emoji
//! another program sends in two halves.
//!
//! [`SymbolChars::message`] notes these characters in order with the other characters and key
//! presses the window gets (it is fed by `windows_input::msg_hook`), and [`SymbolChars::drain`]
//! hands them to that window's frame unchanged, each in its place among the frame's text and key
//! events.
//!
//! # Characters outside the first 65,536
//!
//! An emoji is two UTF-16 units. A program that types with `SendInput` and `KEYEVENTF_UNICODE` gives
//! each unit a key press (`VK_PACKET`) and a key release of its own, and the window gets a `WM_CHAR`
//! for each
//! ([KEYBDINPUT](https://learn.microsoft.com/windows/win32/api/winuser/ns-winuser-keybdinput),
//! [WM_CHAR](https://learn.microsoft.com/windows/win32/inputdev/wm-char)). winit joins only the
//! units of one key press, so it reports no text for either half. The halves are joined here. A half
//! without its other half types nothing.
//!
//! # Symbol fonts
//!
//! A keyboard tool such as NHM Writer, with its legacy Tamil keymaps for SR-Tamil fonts, posts
//! each byte of the font's 8-bit encoding as a `WM_CHAR` holding U+F000 plus the byte, Windows'
//! convention for symbol fonts. Those are Private Use Area characters, which egui-winit drops as
//! unprintable (`is_printable_char`), so the Type tool gets nothing (the tool's Backspace presses,
//! which it sends to rewrite a syllable, still arrive). A symbol font maps exactly these code points
//! (its Windows cmap is (3,0) at U+F020..=U+F0FF), so they draw as typed; turning them into the bytes' Latin-1 characters instead would make byte 0xAD
//! (SR-Tamil's ஷ) a soft hyphen, which the text engine never draws, and bytes 0x80..=0x9F control
//! characters.

#![cfg_attr(not(windows), allow(dead_code))]

use std::collections::{HashMap, VecDeque};

use egui::Event;

const WM_KEYDOWN: u32 = 0x0100;
const WM_KEYUP: u32 = 0x0101;
const WM_CHAR: u32 = 0x0102;
const WM_SYSKEYDOWN: u32 = 0x0104;
const WM_SYSKEYUP: u32 = 0x0105;
const WM_SYSCHAR: u32 = 0x0106;
/// The virtual key an input method uses to process a keystroke.
const VK_PROCESSKEY: usize = 0xE5;
/// `VK_PACKET` (`winuser.h`): the key press a keyboard tool's injected character comes with, which
/// egui reports as no key.
const VK_PACKET: usize = 0xE7;
/// U+F020..=U+F0FF: a symbol font's bytes 0x20..=0xFF.
const SYMBOL_FIRST: u32 = 0xF020;
const SYMBOL_LAST: u32 = 0xF0FF;

/// A keyboard message that becomes an egui event, in the order the window got it.
#[derive(Debug, PartialEq)]
enum Typed {
    /// A character egui does not report: a symbol-font character (U+F020..=U+F0FF), or one whose two
    /// halves came with a key message between them.
    Missing(char),
    /// Another character, which egui reports as text.
    Char(char),
    /// A key press, which egui reports as a key event.
    Key,
}

/// The first half of a character of two UTF-16 units.
#[derive(Clone, Copy)]
struct HighHalf {
    unit: u16,
    /// A key press or release followed it, so winit does not join it with the second half.
    split: bool,
}

/// The characters typed in one window that egui does not report, among its other characters and key
/// presses.
#[derive(Default)]
pub(crate) struct SymbolChars {
    typed: VecDeque<Typed>,
    /// A high surrogate waiting for its low half.
    high: Option<HighHalf>,
}

/// The symbol-font character `unit` is, or `None` for any other code point.
fn symbol_char(unit: u32) -> Option<char> {
    (SYMBOL_FIRST..=SYMBOL_LAST).contains(&unit).then(|| char::from_u32(unit)).flatten()
}

/// A character egui reports as text: not a control character and not in a Private Use Area.
fn is_text(c: char) -> bool {
    let private = matches!(c, '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{FFFFD}' | '\u{100000}'..='\u{10FFFD}');
    !private && !c.is_control()
}

/// Take `typed` up to and including the first entry `is_match` accepts, and return the missing
/// characters before it. When no entry matches, nothing is taken.
fn missing_before(typed: &mut VecDeque<Typed>, is_match: impl Fn(&Typed) -> bool) -> String {
    let Some(i) = typed.iter().position(is_match) else {
        return String::new();
    };
    typed
        .drain(..=i)
        .filter_map(|t| match t {
            Typed::Missing(c) => Some(c),
            _ => None,
        })
        .collect()
}

/// Whether `e` is the press winit makes up for a character that came without a key press of its own,
/// such as an Alt code's: it has no physical key, `next` is the character's text,
/// and that character is the first entry of `typed` that egui reports.
fn is_made_up(e: &Event, next: Option<&Event>, typed: &VecDeque<Typed>) -> bool {
    let (Event::Key { pressed: true, physical_key: None, .. }, Some(Event::Text(text))) = (e, next) else {
        return false;
    };
    let first = typed.iter().find(|t| !matches!(t, Typed::Missing(_)));
    matches!(first, Some(Typed::Char(c)) if text.starts_with(*c))
}

/// Leave to egui each missing character that the text of `events` has more often than `typed` has it
/// as a character egui reports.
fn leave_reported(typed: &mut VecDeque<Typed>, events: &[Event]) {
    // How many more of each character the text has than `typed` has as `Typed::Char`.
    let mut surplus: HashMap<char, isize> = HashMap::new();
    for e in events {
        if let Event::Text(text) = e {
            for c in text.chars() {
                *surplus.entry(c).or_default() += 1;
            }
        }
    }
    for t in typed.iter() {
        if let Typed::Char(c) = t {
            *surplus.entry(*c).or_default() -= 1;
        }
    }
    for t in typed.iter_mut() {
        if let Typed::Missing(c) = *t
            && let Some(left) = surplus.get_mut(&c)
            && *left > 0
        {
            *left -= 1;
            *t = Typed::Char(c);
        }
    }
}

/// Take the missing characters at the front of `typed`.
fn leading_missing(typed: &mut VecDeque<Typed>) -> String {
    let mut missing = String::new();
    while let Some(Typed::Missing(c)) = typed.front() {
        missing.push(*c);
        typed.pop_front();
    }
    missing
}

impl SymbolChars {
    /// Note a keyboard message `message` with `wparam` (the virtual-key code, or a UTF-16 unit).
    /// Returns whether it added a character that egui does not report.
    pub(crate) fn message(&mut self, message: u32, wparam: usize) -> bool {
        if matches!(message, WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP)
            && let Some(high) = &mut self.high
        {
            high.split = true;
        }
        match message {
            WM_KEYDOWN | WM_SYSKEYDOWN if !matches!(wparam, VK_PACKET | VK_PROCESSKEY) => {
                self.typed.push_back(Typed::Key);
            }
            WM_CHAR | WM_SYSCHAR => {
                let unit = u16::try_from(wparam & 0xffff).unwrap_or_default();
                if (0xd800..0xdc00).contains(&unit) {
                    self.high = Some(HighHalf { unit, split: false });
                    return false;
                }
                let high = self.high.take();
                let split = high.is_some_and(|high| high.split);
                let units = high.map(|high| high.unit).into_iter().chain([unit]);
                // A half that is not followed by its other half decodes to an error.
                for c in char::decode_utf16(units).filter_map(Result::ok) {
                    let joined = split && c.len_utf16() == 2 && is_text(c);
                    if joined || symbol_char(u32::from(c)).is_some() {
                        self.typed.push_back(Typed::Missing(c));
                        return true;
                    } else if is_text(c) {
                        self.typed.push_back(Typed::Char(c));
                    }
                }
            }
            _ => {}
        }
        false
    }

    /// Hand the frame `events` the missing characters typed since the last frame, as typed text,
    /// each before the text or key press that followed it.
    pub(crate) fn drain(&mut self, events: &mut Vec<Event>) {
        let mut typed = std::mem::take(&mut self.typed);
        leave_reported(&mut typed, events);
        if !typed.iter().any(|t| matches!(t, Typed::Missing(_))) {
            return;
        }
        let mut out = Vec::with_capacity(events.len() + 1);
        let mut events_left = events.drain(..).peekable();
        while let Some(e) = events_left.next() {
            match e {
                Event::Key { pressed: true, .. } => {
                    let missing = if is_made_up(&e, events_left.peek(), &typed) {
                        leading_missing(&mut typed)
                    } else {
                        missing_before(&mut typed, |t| *t == Typed::Key)
                    };
                    if !missing.is_empty() {
                        out.push(Event::Text(missing));
                    }
                    out.push(e);
                }
                Event::Text(text) => {
                    // Each character of the text was typed on its own: the missing characters typed
                    // before it go first, splitting the text where they fall.
                    let mut run = String::new();
                    for c in text.chars() {
                        let missing = missing_before(&mut typed, |t| *t == Typed::Char(c));
                        if !missing.is_empty() {
                            if !run.is_empty() {
                                out.push(Event::Text(std::mem::take(&mut run)));
                            }
                            out.push(Event::Text(missing));
                        }
                        run.push(c);
                    }
                    if !run.is_empty() {
                        out.push(Event::Text(run));
                    }
                }
                e => out.push(e),
            }
        }
        drop(events_left);
        let rest: String = typed
            .into_iter()
            .filter_map(|t| match t {
                Typed::Missing(c) => Some(c),
                _ => None,
            })
            .collect();
        if !rest.is_empty() {
            out.push(Event::Text(rest));
        }
        *events = out;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Key;

    const VK_BACK: usize = 0x08;
    const VK_LEFT: usize = 0x25;
    const VK_A: usize = 0x41;

    /// A character a keyboard tool injects.
    fn injected(c: &mut SymbolChars, unit: u32) {
        c.message(WM_KEYDOWN, VK_PACKET);
        c.message(WM_CHAR, unit as usize);
    }

    fn key(key: Key, pressed: bool) -> Event {
        Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers: egui::Modifiers::default() }
    }

    fn text(s: &str) -> Event {
        Event::Text(s.into())
    }

    /// The two halves of an emoji.
    fn halves(emoji: char) -> [usize; 2] {
        let mut units = [0; 2];
        emoji.encode_utf16(&mut units);
        units.map(usize::from)
    }

    /// The messages of `text` sent with `SendInput` and `KEYEVENTF_UNICODE`: a press and a release for
    /// each UTF-16 unit.
    fn sent(c: &mut SymbolChars, text: &str) {
        for unit in text.encode_utf16() {
            injected(c, u32::from(unit));
            c.message(WM_KEYUP, VK_PACKET);
        }
    }

    fn drained(c: &mut SymbolChars, mut events: Vec<Event>) -> Vec<Event> {
        c.drain(&mut events);
        events
    }

    #[test]
    fn an_emoji_another_program_sends_is_typed_among_the_other_characters() {
        let mut c = SymbolChars::default();
        sent(&mut c, "a\u{1F600}b");
        // winit reports the two characters of one unit and drops both halves.
        assert_eq!(drained(&mut c, vec![text("a"), text("b")]), [text("a"), text("\u{1F600}"), text("b")]);
        assert!(drained(&mut c, vec![]).is_empty(), "it is typed once");
        sent(&mut c, "\u{1F600}\u{1F3A8}");
        assert_eq!(drained(&mut c, vec![]), [text("\u{1F600}\u{1F3A8}")], "two emoji in a row");
    }

    #[test]
    fn halves_join_in_every_order_of_presses_and_releases() {
        let [high, low] = halves('\u{1F600}');
        for (order, between) in [
            ("press, press, release, release", vec![WM_KEYDOWN]),
            ("press, release, press, release", vec![WM_KEYUP, WM_KEYDOWN]),
            ("with Alt held", vec![WM_SYSKEYUP, WM_SYSKEYDOWN]),
        ] {
            let mut c = SymbolChars::default();
            c.message(WM_KEYDOWN, VK_PACKET);
            assert!(!c.message(WM_CHAR, high), "{order}: the first half types nothing");
            for message in between {
                c.message(message, VK_PACKET);
            }
            assert!(c.message(WM_CHAR, low), "{order}: the second half asks for a frame");
            c.message(WM_KEYUP, VK_PACKET);
            assert_eq!(drained(&mut c, vec![]), [text("\u{1F600}")], "{order}");
        }
    }

    #[test]
    fn halves_join_over_the_end_of_a_frame() {
        let [high, low] = halves('\u{1F600}');
        let mut c = SymbolChars::default();
        injected(&mut c, high as u32);
        assert!(drained(&mut c, vec![]).is_empty(), "the frame after the first half");
        injected(&mut c, low as u32);
        assert_eq!(drained(&mut c, vec![]), [text("\u{1F600}")]);
    }

    #[test]
    fn an_emoji_that_egui_reports_is_typed_once() {
        let [high, low] = halves('\u{1F600}');
        let mut c = SymbolChars::default();
        // Both halves come with one key press, as winit joins them.
        c.message(WM_KEYDOWN, VK_PACKET);
        c.message(WM_CHAR, high);
        assert!(!c.message(WM_CHAR, low));
        assert_eq!(drained(&mut c, vec![text("\u{1F600}")]), [text("\u{1F600}")]);
        // The text holds halves that came apart, and a symbol typed after them keeps its place.
        sent(&mut c, "\u{1F600}");
        injected(&mut c, 0xF0E3);
        assert_eq!(drained(&mut c, vec![text("\u{1F600}")]), [text("\u{1F600}"), text("\u{F0E3}")]);
    }

    #[test]
    fn an_emoji_typed_twice_in_a_frame_is_typed_twice_when_egui_reports_one() {
        let [high, low] = halves('\u{1F600}');
        for joined_first in [true, false] {
            let mut c = SymbolChars::default();
            if !joined_first {
                sent(&mut c, "\u{1F600}");
            }
            // Both halves come with one key press, as winit joins them.
            c.message(WM_KEYDOWN, VK_PACKET);
            c.message(WM_CHAR, high);
            c.message(WM_CHAR, low);
            c.message(WM_KEYUP, VK_PACKET);
            if joined_first {
                sent(&mut c, "\u{1F600}");
            }
            let typed = drained(&mut c, vec![text("\u{1F600}")]);
            assert_eq!(typed, [text("\u{1F600}"), text("\u{1F600}")], "joined first: {joined_first}");
        }
    }

    #[test]
    fn a_half_without_its_other_half_types_nothing() {
        let [high, low] = halves('\u{1F600}');
        for units in [vec![high], vec![low], vec![low, high], vec![high, high]] {
            let mut c = SymbolChars::default();
            for &unit in &units {
                injected(&mut c, unit as u32);
            }
            assert!(drained(&mut c, vec![]).is_empty(), "{units:x?}");
        }
        let mut c = SymbolChars::default();
        injected(&mut c, high as u32);
        sent(&mut c, "b");
        injected(&mut c, low as u32);
        assert_eq!(drained(&mut c, vec![text("b")]), [text("b")], "a character between the halves");
        injected(&mut c, high as u32);
        sent(&mut c, "\u{1F600}");
        assert_eq!(drained(&mut c, vec![]), [text("\u{1F600}")], "a first half before a whole emoji");
    }

    #[test]
    fn an_emoji_keeps_its_place_around_key_presses() {
        let mut c = SymbolChars::default();
        sent(&mut c, "\u{1F600}");
        c.message(WM_KEYDOWN, VK_BACK);
        sent(&mut c, "\u{1F3A8}");
        let backspace = key(Key::Backspace, true);
        assert_eq!(drained(&mut c, vec![backspace.clone()]), [text("\u{1F600}"), backspace.clone(), text("\u{1F3A8}")]);

        c.message(WM_KEYDOWN, VK_PROCESSKEY);
        sent(&mut c, "\u{1F600}");
        c.message(WM_KEYDOWN, VK_BACK);
        assert_eq!(drained(&mut c, vec![backspace.clone()]), [text("\u{1F600}"), backspace]);
    }

    #[test]
    fn a_symbol_font_character_is_typed_as_it_came() {
        let mut c = SymbolChars::default();
        injected(&mut c, 0xF0E3);
        injected(&mut c, 0xF05B);
        let mut events = vec![];
        c.drain(&mut events);
        assert_eq!(events, vec![text("\u{F0E3}\u{F05B}")]);
        let mut events = vec![];
        c.drain(&mut events);
        assert!(events.is_empty(), "nothing carries over to a later frame");
    }

    #[test]
    fn characters_keep_their_place_around_backspace() {
        // What NHM Writer sends while rewriting a syllable (from a real log).
        let mut c = SymbolChars::default();
        injected(&mut c, 0xF0E3);
        c.message(WM_KEYDOWN, VK_BACK);
        injected(&mut c, 0xF0C7);
        injected(&mut c, 0xF0DF);
        c.message(WM_KEYDOWN, VK_BACK);
        injected(&mut c, 0xF0C4);
        let mut events = vec![key(Key::Backspace, true), key(Key::Backspace, false), key(Key::Backspace, true), key(Key::Backspace, false)];
        c.drain(&mut events);
        assert_eq!(
            events,
            vec![
                text("\u{F0E3}"),
                key(Key::Backspace, true),
                key(Key::Backspace, false),
                text("\u{F0C7}\u{F0DF}"),
                key(Key::Backspace, true),
                key(Key::Backspace, false),
                text("\u{F0C4}"),
            ]
        );
    }

    #[test]
    fn a_symbol_goes_before_ordinary_text_typed_after_it() {
        // Two injected characters in one frame: egui reports only the second.
        let mut c = SymbolChars::default();
        injected(&mut c, 0xF0E3);
        injected(&mut c, u32::from('a'));
        let mut events = vec![text("a")];
        c.drain(&mut events);
        assert_eq!(events, vec![text("\u{F0E3}"), text("a")]);
        // A key typed after the symbol: its press and character both come after it.
        injected(&mut c, 0xF0E3);
        c.message(WM_KEYDOWN, VK_A);
        c.message(WM_CHAR, usize::from(b'a'));
        let mut events = vec![key(Key::A, true), text("a"), key(Key::A, false)];
        c.drain(&mut events);
        assert_eq!(events, vec![text("\u{F0E3}"), key(Key::A, true), text("a"), key(Key::A, false)]);
    }

    #[test]
    fn a_symbol_goes_before_a_navigation_key_pressed_after_it() {
        let mut c = SymbolChars::default();
        c.message(WM_KEYDOWN, VK_LEFT);
        injected(&mut c, 0xF0E3);
        c.message(WM_KEYDOWN, VK_LEFT);
        let mut events = vec![key(Key::ArrowLeft, true), key(Key::ArrowLeft, false), key(Key::ArrowLeft, true), key(Key::ArrowLeft, false)];
        c.drain(&mut events);
        assert_eq!(
            events,
            vec![key(Key::ArrowLeft, true), key(Key::ArrowLeft, false), text("\u{F0E3}"), key(Key::ArrowLeft, true), key(Key::ArrowLeft, false)]
        );
    }

    /// An Alt code's character comes without a key press, and winit makes one up with no physical
    /// key. A symbol typed after it stays after it, so Backspace takes the symbol out.
    #[test]
    fn a_symbol_after_an_alt_codes_character_stays_after_it() {
        let made_up = Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::default() };
        for posted in [WM_CHAR, WM_SYSCHAR] {
            let mut c = SymbolChars::default();
            injected(&mut c, 0xF05B);
            c.message(posted, usize::from(b'A'));
            injected(&mut c, 0xF0E3);
            c.message(WM_KEYDOWN, VK_BACK);
            let mut events = vec![made_up.clone(), text("A"), key(Key::Backspace, true)];
            c.drain(&mut events);
            assert_eq!(events, vec![text("\u{F05B}"), made_up.clone(), text("A"), text("\u{F0E3}"), key(Key::Backspace, true)]);
        }
    }

    /// A real key can have no physical key too, when egui does not map it, such as the Ro key of a
    /// Japanese keyboard (`VK_OEM_102`, scan code 0x73). A symbol typed before it stays before it,
    /// also after a character that egui reported no text for.
    #[test]
    fn a_symbol_goes_before_a_real_key_without_a_physical_key() {
        let mut c = SymbolChars::default();
        c.message(WM_CHAR, usize::from(b'x'));
        injected(&mut c, 0xF0E3);
        c.message(WM_KEYDOWN, 0xE2);
        c.message(WM_CHAR, usize::from(b'\\'));
        let unmapped = Event::Key { key: Key::Backslash, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::default() };
        let mut events = vec![unmapped.clone(), text("\\")];
        c.drain(&mut events);
        assert_eq!(events, vec![text("\u{F0E3}"), unmapped, text("\\")]);
    }

    #[test]
    fn a_symbol_between_ordinary_characters_splits_their_text() {
        let mut c = SymbolChars::default();
        injected(&mut c, u32::from('x'));
        injected(&mut c, 0xF0AD);
        injected(&mut c, u32::from('y'));
        let mut events = vec![text("xy")];
        c.drain(&mut events);
        assert_eq!(events, vec![text("x"), text("\u{F0AD}"), text("y")]);
    }

    #[test]
    fn only_the_symbol_range_counts_and_stays_as_it_is() {
        // 0xAD is SR-Tamil's ஷ: as U+00AD it would be a soft hyphen, which never draws.
        assert_eq!(symbol_char(0xF0AD), Some('\u{F0AD}'));
        assert_eq!(symbol_char(0xF092), Some('\u{F092}'));
        assert_eq!(symbol_char(0xF020), Some('\u{F020}'));
        assert_eq!(symbol_char(0xF0FF), Some('\u{F0FF}'));
        assert_eq!(symbol_char(0xF01F), None);
        assert_eq!(symbol_char(0xF100), None);
    }

    #[test]
    fn other_characters_are_left_to_winit() {
        let mut c = SymbolChars::default();
        c.message(WM_KEYDOWN, VK_A);
        c.message(WM_CHAR, usize::from(b'a'));
        injected(&mut c, 0x0B85);
        c.message(WM_KEYDOWN, VK_BACK);
        let mut events = vec![key(Key::A, true), text("aஅ"), key(Key::Backspace, true)];
        c.drain(&mut events);
        assert_eq!(events, vec![key(Key::A, true), text("aஅ"), key(Key::Backspace, true)]);
    }
}
