//! The names a PPD file gives its printer and its page sizes. Any part of a name can be written as
//! hexadecimal codes, `ausw<E4>hlen`, in the encoding that the file's `*LanguageEncoding` states.

use std::borrow::Cow;

/// The longest name kept, in characters.
const MAX_KEPT: usize = 255;
/// The most characters of a written name that are read: enough for [`MAX_KEPT`] letters of four
/// bytes with each byte in a part of its own, `<F0><9F><98><80>`.
const MAX_WRITTEN: usize = MAX_KEPT * 16;

/// What the bytes and the hexadecimal codes of a PPD file's names stand for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Encoding {
    /// ISO 8859-1, also for a file that states no encoding. It has no letters at 80 to 9F.
    #[default]
    Latin1,
    /// Windows code page 1252: ISO 8859-1 with letters and punctuation at 80 to 9F.
    WindowsAnsi,
    /// The codes are the bytes of UTF-8 text.
    Utf8,
    /// An encoding without a table here: the ASCII codes before the first code or letter that is not
    /// ASCII are read. In an encoding with letters of several bytes, a later ASCII code can be a
    /// part of a letter.
    Other,
}

impl Encoding {
    /// The encoding that the `*LanguageEncoding` value `stated` names.
    pub(crate) fn of(stated: &str) -> Self {
        let is = |name: &str| stated.eq_ignore_ascii_case(name);
        if is("ISOLatin1") {
            Self::Latin1
        } else if is("WindowsANSI") {
            Self::WindowsAnsi
        } else if is("UTF-8") || is("UTF8") {
            Self::Utf8
        } else {
            Self::Other
        }
    }

    /// The label of the option `keyword`: its `translation` as [`Self::name`] reads it, or the
    /// keyword with its codes as written when the translation is blank.
    pub(crate) fn label(self, keyword: &str, translation: &str) -> String {
        let label = self.name(translation);
        if label.is_empty() { self.line(keyword) } else { label }
    }

    /// `written`, from the text [`file_text`] gives, with its hexadecimal parts read, on one line. A
    /// part that is not pairs of digits, or that holds a code without a letter in this encoding,
    /// stays as written.
    pub(crate) fn name(self, written: &str) -> String {
        // 85 is a letter of Windows code page 1252 and a space in Unicode.
        let written = written.trim_ascii();
        let mut rest = written.char_indices().nth(MAX_WRITTEN).map_or(written, |(end, _)| &written[..end]);
        let mut read = String::with_capacity(rest.len());
        while let Some((before, after)) = rest.split_once('<') {
            if self == Self::Other && !before.is_ascii() {
                break;
            }
            read.push_str(before);
            if let Some((letters, after)) = self.coded_letters(after) {
                read.push_str(&letters);
                rest = after;
            } else {
                read.push('<');
                rest = after;
                if self == Self::Other && hex_part(after).is_some() {
                    break;
                }
            }
        }
        read.push_str(rest);
        self.line(&read)
    }

    /// `s` on one line as [`clean`] gives it. In Windows code page 1252, the characters 80 to 9F
    /// that [`file_text`] gives for single bytes are the letters of that code page.
    fn line(self, s: &str) -> String {
        let windows = |c: char| match u8::try_from(c) {
            Ok(b @ 0x80..=0x9f) => craft_codepage::cp1252(b),
            _ => c,
        };
        if self == Self::WindowsAnsi { clean(&s.chars().map(windows).collect::<String>()) } else { clean(s) }
    }

    /// The letters of the hexadecimal part whose `<` comes right before `text`, and the text after
    /// it. UTF-8 bytes that end inside a letter go on in the next part when that follows directly.
    fn coded_letters(self, text: &str) -> Option<(String, &str)> {
        let (mut bytes, mut after) = hex_part(text)?;
        while self == Self::Utf8 && std::str::from_utf8(&bytes).is_err_and(|e| e.error_len().is_none()) {
            let (more, next) = after.strip_prefix('<').and_then(hex_part)?;
            bytes.extend(more);
            after = next;
        }
        Some((self.letters(&bytes)?, after))
    }

    /// The letters `bytes` stand for; `None` when one of them has no letter.
    fn letters(self, bytes: &[u8]) -> Option<String> {
        // A byte without a letter comes out as a control character from 80 to 9F.
        let letter = |c: &char| !('\u{80}'..'\u{a0}').contains(c);
        match self {
            Self::Utf8 => std::str::from_utf8(bytes).ok().map(str::to_owned),
            Self::Latin1 => bytes.iter().map(|&b| Some(char::from(b)).filter(letter)).collect(),
            Self::WindowsAnsi => bytes.iter().map(|&b| Some(craft_codepage::cp1252(b)).filter(letter)).collect(),
            Self::Other => bytes.iter().map(|&b| b.is_ascii().then(|| char::from(b))).collect(),
        }
    }
}

/// The text of the PPD file `bytes`: UTF-8 when it is valid UTF-8, else each byte as the character
/// with its number, as in ISO 8859-1.
pub(crate) fn file_text(bytes: &[u8]) -> Cow<'_, str> {
    std::str::from_utf8(bytes).map_or_else(|_| Cow::Owned(bytes.iter().map(|&b| char::from(b)).collect()), Cow::Borrowed)
}

/// The bytes of the hexadecimal part whose `<` comes right before `text` (pairs of digits, with
/// spaces and tabs between them ignored), and the text after its `>`.
fn hex_part(text: &str) -> Option<(Vec<u8>, &str)> {
    let end = text.find(|c: char| !(c.is_ascii_hexdigit() || matches!(c, ' ' | '\t')))?;
    let after = text[end..].strip_prefix('>')?;
    let digits: Vec<u32> = text[..end].chars().filter_map(|c| c.to_digit(16)).collect();
    let (pairs, odd) = digits.as_chunks::<2>();
    if pairs.is_empty() || !odd.is_empty() {
        return None;
    }
    let bytes = pairs.iter().filter_map(|[high, low]| u8::try_from(high * 16 + low).ok()).collect();
    Some((bytes, after))
}

/// `s` on one line, at most [`MAX_KEPT`] characters: line breaks and control characters become one
/// space between the words around them.
fn clean(s: &str) -> String {
    let breaks = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    let line = if s.contains(breaks) {
        let words: Vec<&str> = s.split(|c: char| c == ' ' || breaks(c)).filter(|word| !word.is_empty()).collect();
        Cow::Owned(words.join(" "))
    } else {
        Cow::Borrowed(s)
    };
    line.trim().chars().take(MAX_KEPT).collect()
}
