//! What the dialogs and panels of this crate use of the app's `keymap`.

use craft::keymap::{Chord, Key, Mods, Platform};
use std::sync::RwLock;

/// Plus alone is Plus; with modifiers the key is Equals (`+` is Shift+`=` on many layouts, so a
/// `Cmd+=` chord answers `+` however it is typed). Every reader of a chord's key goes through it.
pub fn plus_rule(mods: Mods, key: Key) -> Key {
    match key {
        Key::Plus | Key::Equals if mods.is_none() => Key::Plus,
        Key::Plus | Key::Equals => Key::Equals,
        k => k,
    }
}

/// Reads VectorCraft chord text. `~` is the backtick key; `+` and `=` are one key: Plus alone,
/// Equals with modifiers.
pub fn parse_vc(text: &str) -> Option<Chord> {
    let text = text.trim();
    let (prefix, key) = if text == "+" {
        ("", "+")
    } else if let Some(mods) = text.strip_suffix("++") {
        (mods.trim_end_matches('+'), "+")
    } else {
        text.rsplit_once('+').unwrap_or(("", text))
    };
    let with = |k: &str| if prefix.is_empty() { k.to_string() } else { format!("{prefix}+{k}") };
    let chord = match key {
        "+" | "=" => {
            let mods =
                if prefix.is_empty() { Mods { cmd: false, ctrl: false, alt: false, shift: false } } else { Chord::parse(&with("A")).ok()?.mods };
            Chord::new(mods, Key::Equals)
        }
        "~" => Chord::parse(&with("`")).ok()?,
        _ => Chord::parse(text).ok()?,
    };
    Some(Chord::new(chord.mods, plus_rule(chord.mods, chord.key)))
}

/// A VectorCraft chord text as the menus show it on this platform; text that is no chord is
/// shown as written.
pub fn chord_text(s: &str) -> String {
    parse_vc(s).map_or_else(|| s.to_string(), |c| c.display(platform()))
}

/// On the web, the browser's operating system once egui reports it ([`note_os`]).
pub static WEB_PLATFORM: RwLock<Option<Platform>> = RwLock::new(None);

/// The platform shortcuts follow: the build's, and on the web the browser's operating system, so
/// Cmd shortcuts work in a browser on a Mac and Windows' reserved chords stay free on Windows.
pub fn platform() -> Platform {
    let web = if cfg!(target_arch = "wasm32") { WEB_PLATFORM.read().ok().and_then(|p| *p) } else { None };
    web.unwrap_or_else(Platform::current)
}
