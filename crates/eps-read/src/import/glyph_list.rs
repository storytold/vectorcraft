//! The Adobe Glyph List (<https://github.com/adobe-type-tools/agl-aglfn>): the characters of the
//! glyph names that no encoding of [`named_char`] has, such as those of Cyrillic (`afii10017`),
//! Hebrew (`afii57664`), Arabic, Greek and Central European letters (`ccaron`), and the characters of
//! a ligature's name (`f_f_i`).

use read_fonts::ps::agl;

use super::text::named_char;

/// Most characters read from one glyph name ([`chars_named`]).
const MAX_CHARS: usize = 8;

/// The character the list gives glyph name `name`, or a `uniXXXX` or `uXXXXX` name's own, when type can
/// be set in it ([`is_letter`]).
///
/// Other names say none here: those of ITC Zapf Dingbats ([`is_dingbat`]) are
/// read by [`super::symbol::char_named`], and a name with a suffix (`a.sc`) is another form of its
/// letter ([`chars_named`]).
pub(super) fn char_named(name: &str) -> Option<char> {
    if is_dingbat(name) || name.contains('.') {
        return None;
    }
    agl::name_to_char(name).filter(|c| is_letter(*c))
}

/// Is `name` that of a code that shows nothing: `.notdef`, or the list's name of a control character
/// (`controlHT`)?
pub(super) fn names_nothing(name: &str) -> bool {
    [".notdef", ".null", "nonmarkingreturn"].contains(&name) || agl::name_to_char(name).is_some_and(char::is_control)
}

/// The characters of a glyph name that is made of others, as the list's specification reads it
/// (<https://github.com/adobe-type-tools/agl-specification>): the name before a suffix (`a.sc` is an a),
/// the parts of a ligature (`f_f_i`) and a `uni` name of several characters (`uni00410042`). `None` when
/// a part says no character, and for more than [`MAX_CHARS`] of them.
pub(super) fn chars_named(name: &str) -> Option<String> {
    let base = name.split_once('.').map_or(name, |(base, _)| base);
    let mut text = String::new();
    for part in base.split('_') {
        if is_dingbat(part) {
            return None;
        }
        match named_char(0, part).or_else(|| super::symbol::char_named(part)) {
            Some(c) if c.is_control() => return None,
            Some(c) => text.push(c),
            None => text.push_str(&uni_chars(part).or_else(|| listed_chars(part))?),
        }
        if text.chars().count() > MAX_CHARS {
            return None;
        }
    }
    (!text.is_empty()).then_some(text)
}

/// The characters of a `uni` name with four hexadecimal digits for each.
fn uni_chars(name: &str) -> Option<String> {
    let hex = name.strip_prefix("uni").filter(|h| !h.is_empty() && h.len().is_multiple_of(4) && h.len() <= 4 * MAX_CHARS)?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let char_at = |at: usize| char::from_u32(u32::from_str_radix(hex.get(at..at + 4)?, 16).ok()?).filter(|c| is_letter(*c));
    (0..hex.len()).step_by(4).map(char_at).collect()
}

/// The characters of a name that the list has for several, such as a Hebrew letter with its points
/// (`dalethatafpatah`).
fn listed_chars(name: &str) -> Option<String> {
    // It reads `uni` names too, up to the first group of digits that is no character.
    if name.starts_with("uni") {
        return None;
    }
    let text: String = agl::name_to_chars(name).collect();
    (!text.is_empty() && text.chars().all(is_letter)).then_some(text)
}

/// The letter that glyph name `name` says at code `code` of an encoding for any font, as legacy `.ai`
/// files have one: a name of an EPS font's encoding, but for those of ITC Zapf Dingbats and of
/// right-to-left letters, whose order in the file isn't known.
pub(super) fn letter_named(code: u8, name: &str) -> Option<char> {
    let symbol = || if is_dingbat(name) { None } else { super::symbol::char_named(name) };
    named_char(code, name).or_else(symbol).filter(|c| is_letter(*c) && !is_right_to_left(*c))
}

/// Is `name` one of ITC Zapf Dingbats' names (`a12`)? Other fonts use them for any glyph.
fn is_dingbat(name: &str) -> bool {
    name.strip_prefix('a').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Can type be set in character `c` of a glyph name? Not in a control or format character or a line
/// separator, nor in a private character, as the list has for small capitals and old-style figures.
/// Indic letters are shown in another order than they are typed in, and join in conjuncts.
fn is_letter(c: char) -> bool {
    let private = matches!(c, '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..);
    let indic = matches!(c, '\u{900}'..='\u{DFF}');
    !(c.is_control() || vectorcraft_text::is_format_control(c) || never_shows(c) || private || indic)
}

/// Is `c` a Hebrew or Arabic letter, or one of another script written from right to left?
fn is_right_to_left(c: char) -> bool {
    matches!(c, '\u{590}'..='\u{8FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}' | '\u{10800}'..='\u{10FFF}' | '\u{1E800}'..='\u{1EFFF}')
}

/// Is `c` a character that no glyph shows, or one that changes the order or the lines of the type
/// around it: a bidirectional control, a line or paragraph separator, an annotation mark, the
/// replacement character or a noncharacter? The soft hyphen and the joiners, which type can hold
/// between letters, are not.
pub(super) fn never_shows(c: char) -> bool {
    let order = matches!(c, '\u{61C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{206F}');
    let separator = matches!(c, '\u{2028}' | '\u{2029}');
    let other = matches!(c, '\u{FDD0}'..='\u{FDEF}' | '\u{FEFF}' | '\u{FFF0}'..='\u{FFFF}');
    // The format characters outside the first plane (general category Cf).
    let format = matches!(c, '\u{110BD}' | '\u{110CD}' | '\u{13430}'..='\u{1343F}');
    order || separator || other || format
}

#[cfg(test)]
mod tests {
    use super::{char_named, chars_named, letter_named};

    #[test]
    fn the_glyph_list_names_letters_of_many_scripts() {
        let named = [
            ("afii10017", 'А'),
            ("afii10097", 'я'),
            ("ccaron", 'č'),
            ("Lslash", 'Ł'),
            ("ohungarumlaut", 'ő'),
            ("alphatonos", 'ά'),
            ("afii57664", '\u{5D0}'),
            ("afii57415", '\u{627}'),
        ];
        for (name, c) in named {
            assert_eq!(char_named(name), Some(c), "{name}");
        }
    }

    /// Small capitals and old-style figures (private characters), controls, the soft hyphen, Indic
    /// letters, dingbats, other forms of a letter, and names that are only like one of the list's.
    #[test]
    fn names_that_say_no_letter_have_no_character() {
        let unnamed =
            ["Asmall", "oneoldstyle", "controlCR", "sfthyphen", "afii299", "kadeva", "a12", "ccaron.sc", ".notdef", "", "afii110", "emacute"];
        for name in unnamed {
            assert_eq!(char_named(name), None, "{name}");
        }
    }

    /// A suffix is another form of its letter, and `_` joins the parts of a ligature. A name with a
    /// part that says no character says none.
    #[test]
    fn names_made_of_others_say_all_their_characters() {
        let named = [
            ("a.sc", "a"),
            ("ccaron.alt", "č"),
            ("f_f_i", "ffi"),
            ("T_h.liga", "Th"),
            ("uni00410042", "AB"),
            ("uni06440627", "\u{644}\u{627}"),
            ("dalethatafpatah", "\u{5D3}\u{5B2}"),
            ("f_f_f_f_f_f_f_f", "ffffffff"),
        ];
        for (name, text) in named {
            assert_eq!(chars_named(name).as_deref(), Some(text), "{name}");
        }
        let unnamed = [".notdef", "", "f_nosuchglyph", "f__i", "a12.alt", "uni0041D800", "uni0041202E", "f_f_f_f_f_f_f_f_f", "nosuchglyph"];
        // The first group of digits is a control character, not the start of a longer number.
        for name in unnamed.into_iter().chain(["uni00010041", "uni00010041.alt", "f_uni00100041"]) {
            assert_eq!(chars_named(name), None, "{name}");
        }
    }

    /// Symbol's names, whose characters the list has as private ones, are read, and `uniXXXX` names of
    /// characters that aren't letters are not, nor are those of right-to-left letters.
    #[test]
    fn letters_of_an_encoding_for_any_font() {
        for (name, c) in [("registerserif", '®'), ("uni0416", 'Ж'), ("B", 'B'), ("comma", ',')] {
            assert_eq!(letter_named(200, name), Some(c), "{name}");
        }
        let unnamed = [
            "a12",
            "uni0007",
            "uni202E",
            "uniFFF9",
            "uniFFFD",
            "u110BD",
            "u13430",
            "uni2028",
            "uniE000",
            "uF0000",
            "uni05D0",
            "afii57664",
            "nosuchglyph",
        ];
        for name in unnamed {
            assert_eq!(letter_named(200, name), None, "{name}");
        }
    }
}
