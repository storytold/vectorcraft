//! CAD text values as plain text: control codes (`%%d`), Unicode escapes (`\U+00B0`), caret
//! escapes (`^I`) and, in multiline text, the formatting codes (`\P` paragraph breaks, `{\fArial;…}`
//! font changes, `\S1/2;` stacked fractions…).

/// A single-line text value (TEXT, ATTRIB) as plain text.
pub(crate) fn plain(s: &str) -> String {
    percent_codes(&escapes(s, false))
}

/// A multiline text value (MTEXT) as plain text with `\n` between paragraphs, and the font family
/// its first font change names.
pub(crate) fn mtext(s: &str) -> (String, Option<String>) {
    let s = escapes(s, true);
    let mut out = String::with_capacity(s.len());
    let mut family = None;
    // Whether what is before `read` in `out` ends in a digit, once its `%%` codes are decoded.
    let (mut after_digit, mut read) = (false, 0);
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' | '}' => {}
            '\\' => match chars.next() {
                Some('P' | 'X' | 'N') => out.push('\n'),
                Some('~') => out.push('\u{A0}'),
                Some(c @ ('\\' | '{' | '}')) => out.push(c),
                Some('L' | 'l' | 'O' | 'o' | 'K' | 'k') => {}
                Some('S') => {
                    // A stacked fraction `\Snum^den;` (or / or #): written as num/den, after a space
                    // where it follows a digit (`2\S1/2;` is 2 1/2, not 21/2).
                    let arg = until_semicolon(&mut chars);
                    let before = percent_codes(out.get(read..).unwrap_or(""));
                    after_digit = before.chars().next_back().map_or(after_digit, |c| c.is_ascii_digit());
                    let fraction = percent_codes(&arg);
                    if after_digit && fraction.starts_with(|c: char| c.is_ascii_digit()) {
                        out.push(' ');
                    }
                    out.push_str(&arg.replace("^ ", "^").replace(['^', '#'], "/"));
                    after_digit = fraction.chars().next_back().map_or(after_digit, |c| c.is_ascii_digit());
                    read = out.len();
                }
                Some(f @ ('f' | 'F')) => {
                    let arg = until_semicolon(&mut chars);
                    if family.is_none() && f == 'f' {
                        family = arg.split('|').next().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
                    }
                }
                // Height, colour, tracking, oblique, width, alignment, paragraph: settings with
                // an argument.
                Some('H' | 'C' | 'c' | 'T' | 'Q' | 'W' | 'A' | 'p') => {
                    until_semicolon(&mut chars);
                }
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            },
            c => out.push(c),
        }
    }
    (percent_codes(&out), family)
}

/// The characters up to the next `;` (dropped).
fn until_semicolon(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut arg = String::new();
    for c in chars.by_ref() {
        if c == ';' {
            break;
        }
        arg.push(c);
    }
    arg
}

/// The character a `\U+XXXX` escape writes (`after` is the text just after its backslash), with
/// the escape's length; a UTF-16 surrogate pair written as two escapes is one character.
fn unicode_escape(after: &str) -> Option<(char, usize)> {
    let hex = after.strip_prefix("U+").or_else(|| after.strip_prefix("u+"))?.get(..4)?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(hex, 16).ok()?;
    if (0xD800..=0xDBFF).contains(&value) {
        let next = after.get(6..)?;
        let low = next.strip_prefix("\\U+").or_else(|| next.strip_prefix("\\u+"))?.get(..4)?;
        if !low.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let low = u32::from_str_radix(low, 16).ok()?;
        if !(0xDC00..=0xDFFF).contains(&low) {
            return None;
        }
        let scalar = 0x1_0000 + ((value - 0xD800) << 10) + (low - 0xDC00);
        return char::from_u32(scalar).map(|ch| (ch, 13));
    }
    if (0xDC00..=0xDFFF).contains(&value) {
        return None;
    }
    char::from_u32(value).map(|ch| (ch, 6))
}

/// `\U+XXXX` Unicode escapes (how files before DXF 2007 hold characters outside their code page)
/// and caret escapes: `^ ` is a caret and `^I` a tab. Multiline text keeps `^J` and decoded
/// line feeds as paragraph breaks. Other control characters are dropped. In multiline text,
/// `\\` is kept so that a `U+` after it stays literal, and the `^` in a stacked fraction
/// `\Snum^den;` is left for the caller.
fn escapes(s: &str, mtext: bool) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        let after = rest.get(c.len_utf8()..).unwrap_or("");
        if mtext && c == '\\' && after.starts_with('\\') {
            out.push_str("\\\\");
            rest = after.get(1..).unwrap_or("");
            continue;
        }
        if c == '\\'
            && let Some((ch, consumed)) = unicode_escape(after)
        {
            out.push(ch);
            rest = after.get(consumed..).unwrap_or("");
            continue;
        }
        if mtext
            && c == '\\'
            && let Some(tail) = after.strip_prefix('S')
        {
            let end = tail.find(';').map_or(tail.len(), |i| i + 1);
            out.push_str("\\S");
            out.push_str(tail.get(..end).unwrap_or(""));
            rest = tail.get(end..).unwrap_or("");
            continue;
        }
        if c == '^'
            && let Some(next) = after.chars().next()
        {
            match next {
                ' ' => out.push('^'),
                'I' => out.push('\t'),
                'J' if mtext => out.push('\n'),
                _ => {}
            }
            rest = after.get(next.len_utf8()..).unwrap_or("");
            continue;
        }
        if !c.is_control() || c == '\t' || (mtext && c == '\n') {
            out.push(c);
        }
        rest = after;
    }
    out
}

/// `%%` control codes: `%%d` degree, `%%p` plus-minus, `%%c` diameter, `%%%` percent, `%%nnn` a
/// character code; the underline, overline and strike-through toggles (`%%u`, `%%o`, `%%k`) are
/// dropped.
fn percent_codes(s: &str) -> String {
    if !s.contains("%%") {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("%%") {
        out.push_str(rest.get(..i).unwrap_or(""));
        let code = rest.get(i + 2..).unwrap_or("");
        let mut skip = 1;
        match code.chars().next().map(|c| c.to_ascii_lowercase()) {
            Some('d') => out.push('°'),
            Some('p') => out.push('±'),
            Some('c') => out.push('⌀'),
            Some('%') => out.push('%'),
            Some('u' | 'o' | 'k') => {}
            Some(c) if c.is_ascii_digit() => {
                let digits: String = code.chars().take(3).take_while(char::is_ascii_digit).collect();
                skip = digits.len();
                out.extend(digits.parse::<u32>().ok().and_then(char::from_u32).filter(|c| !c.is_control()));
            }
            _ => {
                out.push_str("%%");
                skip = 0;
            }
        }
        rest = code.get(skip..).unwrap_or("");
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_escape_requires_four_hex_digits() {
        assert_eq!(plain("\\U++041"), "\\U++041");
        assert_eq!(plain("\\U+00G1"), "\\U+00G1");
        assert_eq!(plain("\\U+ 041"), "\\U+ 041");
        assert_eq!(plain("\\U+00C9"), "É");
    }

    #[test]
    fn unicode_escape_decodes_surrogate_pairs() {
        assert_eq!(plain("\\U+D83D\\U+DE00"), "😀");
        assert_eq!(plain("\\U+D83D"), "\\U+D83D");
        assert_eq!(plain("\\U+DE00"), "\\U+DE00");
        assert_eq!(plain("\\U+D83D\\U+0041"), "\\U+D83DA");
    }

    #[test]
    fn control_codes_and_escapes() {
        assert_eq!(plain("45%%d %%p0.1 %%c20 100%%% %%uunder%%u"), "45° ±0.1 ⌀20 100% under");
        assert_eq!(plain("caf\\U+00E9 ^ x^I^Jy"), "café ^x\ty", "`^ ` is a caret");
        assert_eq!(plain("%%065%%066"), "AB");
        assert_eq!(plain("50%% off"), "50%% off", "an unknown code stays");
        assert_eq!(plain("\\U+"), "\\U+");
    }

    #[test]
    fn multiline_text_keeps_a_predecoded_line_feed() {
        assert_eq!(mtext("First\nSecond").0, "First\nSecond");
        assert_eq!(plain("First\nSecond"), "FirstSecond");
    }

    #[test]
    fn mtext_formatting_is_dropped() {
        let (t, family) = mtext("{\\fArial|b1|i0|c0|p34;Title}\\P\\H2.5x;Line \\C1;two\\~\\S1/2;\\Pa\\\\b {\\Lunder}");
        assert_eq!(t, "Title\nLine two\u{A0}1/2\na\\b under");
        assert_eq!(family.as_deref(), Some("Arial"));
        // Carets are written "^ " (a caret before another character is a control character).
        assert_eq!(mtext("x\\S3^ 4;").0, "x3/4");
        assert_eq!(mtext("x\\S3#4;").0, "x3/4");
        assert_eq!(mtext("\\S1^2;").0, "1/2");
        assert_eq!(mtext("\\S+1^-2;^I").0, "+1/-2\t");
        assert_eq!(mtext("trailing\\").0, "trailing\\");
        assert_eq!(mtext("a\\\\U+0041b").0, "a\\U+0041b", "an escaped backslash is not a Unicode escape");
        assert_eq!(mtext("a\\U+0041b").0, "aAb");
    }

    #[test]
    fn a_stacked_fraction_stays_apart_from_the_whole_number_before_it() {
        assert_eq!(mtext("2'-6\\S1/2;\"").0, "2'-6 1/2\"");
        assert_eq!(mtext("3{\\H0.7x;\\S3#4;}").0, "3 3/4", "with codes between them");
        assert_eq!(mtext("3 \\S3/4;").0, "3 3/4", "a space already there is enough");
        assert_eq!(mtext("2%%u\\S1/2;").0, "2 1/2", "an underline toggle between them");
        assert_eq!(mtext("%%065\\S1/2;").0, "A1/2", "a character code that ends in a digit");
    }
}
