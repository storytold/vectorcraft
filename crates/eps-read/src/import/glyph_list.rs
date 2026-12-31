//! The Adobe Glyph List (<https://github.com/adobe-type-tools/agl-aglfn>): the characters of the
//! glyph names that no encoding of [`named_char`] has, such as those of Cyrillic (`afii10017`),
//! Greek and Central European letters (`ccaron`).

use read_fonts::ps::agl;

use super::text::named_char;

/// The character the list gives glyph name `name`, or a `uniXXXX` or `uXXXXX` name's own, when type can
/// be set in it ([`is_letter`]).
///
/// Other names say none here: those of ITC Zapf Dingbats ([`is_dingbat`]) are
/// read by [`super::symbol::char_named`], and a name with a suffix (`a.sc`) is another form of its
/// letter.
pub(super) fn char_named(name: &str) -> Option<char> {
    if is_dingbat(name) || name.contains('.') {
        return None;
    }
    agl::name_to_char(name).filter(|c| is_letter(*c))
}

/// The letter that glyph name `name` says at code `code` of an encoding for any font, as legacy `.ai`
/// files have one: a name of an EPS font's encoding, but for those of ITC Zapf Dingbats.
pub(super) fn letter_named(code: u8, name: &str) -> Option<char> {
    let symbol = || if is_dingbat(name) { None } else { super::symbol::char_named(name) };
    named_char(code, name).or_else(symbol).filter(|c| is_letter(*c))
}

/// Is `name` one of ITC Zapf Dingbats' names (`a12`)? Other fonts use them for any glyph.
fn is_dingbat(name: &str) -> bool {
    name.strip_prefix('a').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Can type that shows its glyphs from left to right be set in character `c` of a glyph name? Not in
/// a control or format character or a line separator, nor in a private character, as the list has for
/// small capitals and old-style figures. Hebrew, Arabic and Indic letters are laid out in another
/// order than their glyphs are shown in.
fn is_letter(c: char) -> bool {
    // The format characters that the layout doesn't list (general category Cf), and U+FFFD.
    let format = matches!(c, '\u{FFF0}'..='\u{FFFF}' | '\u{110BD}' | '\u{110CD}' | '\u{13430}'..='\u{1343F}');
    let private = matches!(c, '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..);
    let reordered = matches!(c, '\u{590}'..='\u{DFF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}');
    let separator = matches!(c, '\u{2028}' | '\u{2029}');
    !(c.is_control() || vectorcraft_text::is_format_control(c) || format || private || reordered || separator)
}

#[cfg(test)]
mod tests {
    use super::{char_named, letter_named};

    #[test]
    fn the_glyph_list_names_letters_of_many_scripts() {
        let named = [("afii10017", 'А'), ("afii10097", 'я'), ("ccaron", 'č'), ("Lslash", 'Ł'), ("ohungarumlaut", 'ő'), ("alphatonos", 'ά')];
        for (name, c) in named {
            assert_eq!(char_named(name), Some(c), "{name}");
        }
    }

    /// Small capitals and old-style figures (private characters), controls, the soft hyphen, letters
    /// that are laid out in another order, dingbats, other forms of a letter, and names that are only
    /// like one of the list's.
    #[test]
    fn names_that_say_no_letter_have_no_character() {
        let unnamed = [
            "Asmall",
            "oneoldstyle",
            "controlCR",
            "sfthyphen",
            "afii57664",
            "afii57415",
            "kadeva",
            "a12",
            "ccaron.sc",
            ".notdef",
            "",
            "afii110",
            "emacute",
        ];
        for name in unnamed {
            assert_eq!(char_named(name), None, "{name}");
        }
    }

    /// Symbol's names, whose characters the list has as private ones, are read, and `uniXXXX` names of
    /// characters that aren't letters are not.
    #[test]
    fn letters_of_an_encoding_for_any_font() {
        for (name, c) in [("registerserif", '®'), ("uni0416", 'Ж'), ("B", 'B'), ("comma", ',')] {
            assert_eq!(letter_named(200, name), Some(c), "{name}");
        }
        let unnamed =
            ["a12", "uni0007", "uni202E", "uniFFF9", "uniFFFD", "u110BD", "u13430", "uni2028", "uniE000", "uF0000", "uni05D0", "nosuchglyph"];
        for name in unnamed {
            assert_eq!(letter_named(200, name), None, "{name}");
        }
    }
}
