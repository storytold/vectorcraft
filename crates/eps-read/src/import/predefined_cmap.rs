//! Strings in fonts over Adobe's predefined CMaps (<https://github.com/adobe-type-tools/cmap-resources>)
//! read as characters: the codes of a predefined Unicode CMap are the characters; those of the
//! others map to CIDs of a character collection, whose CID → Unicode CMap gives the characters.
//! Used by legacy `.ai` type in composite fonts and by type in CID-keyed fonts found by name, also
//! over the Identity CMaps and the file's own, whose CIDs [`cid_text`] reads. A CMap of the file that
//! extends a predefined one takes the CIDs of its codes from a [`ParentCMap`].

use std::rc::Rc;

use craft_pdf::interpret::hayro_cmap::{BfString, CMap, CMapName, CidFamily, load_embedded};

/// How a composite font's strings decode.
#[derive(Debug)]
pub(super) enum CMapCodes {
    /// By a predefined CMap's codes to CIDs, then by its character collection's CID → Unicode CMap;
    /// with `high_bit`, each byte 0x21 to 0x7E gets its high bit set first. `space` is the CMap's
    /// code space ([`code_space`]).
    Cids { codes: Box<CMap>, unicode: Box<CMap>, high_bit: bool, space: Option<CodeSpace> },
    /// A predefined Unicode CMap: the codes are the characters.
    Unicode(Unicode),
}

/// A CMap's code space: ranges of codes, each given by its lowest and highest code, both with the
/// code's length in bytes.
type CodeSpace = &'static [(&'static [u8], &'static [u8])];

/// What control byte `b` is in a composite font's string: `\r` a paragraph break, `\t` a tab.
fn control(b: u8) -> Option<char> {
    match b {
        b'\r' => Some('\n'),
        b'\t' => Some('\t'),
        _ => None,
    }
}

impl CMapCodes {
    /// The characters of string `bytes`, leaving out codes the CMaps don't map; a `\r` is a
    /// paragraph break and a `\t` a tab (also as a byte left over after the last whole code of a
    /// UTF-16 or UTF-32 string).
    pub(super) fn decode(&self, bytes: &[u8]) -> String {
        let mut text = String::new();
        self.each_code(bytes, |_, chars| text.extend(chars));
        text
    }

    /// The codes of string `bytes`, each with its value and the characters it stands for (as
    /// [`Self::decode`] reads them; none for a code the CMaps don't map, or for a byte that starts
    /// no code, which counts as a code of its own).
    pub(super) fn codes(&self, bytes: &[u8]) -> Decoded {
        let mut out = Decoded::default();
        self.each_code(bytes, |code, chars| out.push(code, chars));
        out
    }

    /// Calls `emit` with each code of string `bytes` in turn ([`Self::codes`]): its value and the
    /// characters it stands for.
    fn each_code(&self, bytes: &[u8], mut emit: impl FnMut(u32, &mut dyn Iterator<Item = char>)) {
        let value = |b: &[u8]| b.iter().fold(0u32, |c, &b| c << 8 | u32::from(b));
        let (codes, unicode, high_bit, space) = match self {
            Self::Unicode(form) => {
                let unit = match form {
                    Unicode::Utf16 => 2,
                    Unicode::Utf8 => 1,
                    Unicode::Utf32 => 4,
                };
                let (whole, rest) = bytes.split_at_checked(bytes.len() - bytes.len() % unit).unwrap_or((bytes, &[]));
                unicode_codes(whole, *form, |code, c| emit(value(code), &mut c.map(|c| if c == '\r' { '\n' } else { c }).into_iter()));
                if let Some(&last) = rest.last() {
                    emit(value(rest), &mut control(last).into_iter());
                }
                return;
            }
            Self::Cids { codes, unicode, high_bit, space } => (codes, unicode, *high_bit, space),
        };
        // A code's value is that of the string's bytes, also where they're read in their EUC form.
        let original = bytes;
        let value_at = |at: usize, len: usize| original.get(at..at + len).map_or(0, value);
        let euc: Vec<u8>;
        let bytes = if high_bit {
            euc = bytes.iter().map(|&b| if (0x21..0x7f).contains(&b) { b | 0x80 } else { b }).collect();
            euc.as_slice()
        } else {
            bytes
        };
        let mut at = 0;
        while let Some(&first) = bytes.get(at) {
            // VectorCraft reads a 0x0D byte as a paragraph break and a 0x09 byte as a tab in every
            // CMap, as in other fonts' strings, including the row-and-cell CMaps, whose code space
            // has no one-byte codes.
            if let Some(control) = control(first) {
                emit(value_at(at, 1), &mut Some(control).into_iter());
                at += 1;
                continue;
            }
            let rest = bytes.get(at..).unwrap_or_default();
            let code = |len: u8| rest.get(..usize::from(len)).map(value);
            let found = match space {
                // The code is as long as the code space range it falls in; a byte that starts no
                // code in the code space is skipped.
                Some(space) => code_len(space, rest).and_then(|len| code(len).map(|c| (len, codes.lookup_cid_code(c, len)))),
                None => (1..=4u8).find_map(|len| Some((len, Some(codes.lookup_cid_code(code(len)?, len)?)))),
            };
            let Some((len, cid)) = found else {
                emit(value_at(at, 1), &mut None.into_iter());
                at += 1;
                continue;
            };
            let value = value_at(at, usize::from(len));
            at += usize::from(len);
            // A code the CMap leaves out stands for no character.
            match cid.and_then(|cid| unicode.lookup_bf_string(cid)) {
                // A one-byte Roman code whose CID the table gives as a combining mark alone (0x7E in
                // the Mac Shift-JIS CMaps, U+0303): the ASCII character, as Adobe's cid2code.txt lists first.
                Some(BfString::Char('\u{300}'..='\u{36f}')) if len == 1 && (0x20..0x7f).contains(&first) => {
                    emit(value, &mut Some(char::from(first)).into_iter())
                }
                Some(BfString::Char(c)) if c != char::REPLACEMENT_CHARACTER => emit(value, &mut Some(c).into_iter()),
                Some(BfString::String(s)) => emit(value, &mut s.chars().filter(|c| *c != char::REPLACEMENT_CHARACTER)),
                _ => emit(value, &mut None.into_iter()),
            }
        }
    }
}

/// Is `c` a variation selector (U+FE00 to U+FE0F, U+E0100 to U+E01EF)?
pub(super) fn variation_selector(c: char) -> bool {
    matches!(c, '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}')
}

/// The characters of `text`, each with the variation selector after it. A selector with no
/// character before it is a character of its own.
pub fn with_selectors(text: &str) -> impl Iterator<Item = (char, Option<char>)> {
    let mut chars = text.chars().peekable();
    std::iter::from_fn(move || Some((chars.next()?, chars.next_if(|&c| variation_selector(c)))))
}

/// The predefined CMap that legacy `.ai` files name for horizontal Japanese type (version 7
/// specification, §15.4.12): Shift-JIS with the Macintosh extensions.
pub const JAPANESE: &str = "83pv-RKSJ-H";

/// The code in [`JAPANESE`] of character `c` with the variation selector `selector` after it, one
/// byte or two (the high byte first): the first code that [`CMapCodes::codes`] reads as those
/// characters. `None` when no code does. A kanji that decodes only with a selector, which names the
/// form of its glyph (鍵 and U+E0100), has that code without one too: Shift-JIS has one code for the
/// kanji. The one-byte codes 0xFD to 0xFF (©, ™, …) are left out: Shift-JIS without the Macintosh
/// extensions doesn't have them.
pub fn japanese_code(c: char, selector: Option<char>) -> Option<u16> {
    type Codes = std::collections::HashMap<(char, Option<char>), u16>;
    static CODES: std::sync::LazyLock<Codes> = std::sync::LazyLock::new(|| {
        let mut table = Codes::new();
        let mut forms = Vec::new();
        let Some(map) = codes(JAPANESE) else { return table };
        let one_byte = [0x09].into_iter().chain(0x20..=0x80).chain(0xa0..=0xdf);
        for code in one_byte.chain(0x8140..=0x9ffc).chain(0xe040..=0xfcfc) {
            let [high, low] = u16::to_be_bytes(code);
            let Decoded { text, codes, .. } = if high == 0 { map.codes(&[low]) } else { map.codes(&[high, low]) };
            if !matches!(codes.as_slice(), [(value, _)] if *value == u32::from(code)) {
                continue;
            }
            let mut chars = with_selectors(&text);
            if let (Some((c, selector)), None) = (chars.next(), chars.next()) {
                table.entry((c, selector)).or_insert(code);
                if selector.is_some() {
                    forms.push((c, code));
                }
            }
        }
        for (c, code) in forms {
            table.entry((c, None)).or_insert(code);
        }
        table
    });
    CODES.get(&(c, selector)).copied()
}

/// A string's characters, and its codes: each code's value and how many of the characters it
/// stands for, in order.
#[derive(Debug, Default)]
pub(super) struct Decoded {
    pub text: String,
    pub codes: Vec<(u32, usize)>,
    /// Which of the codes, in order, have a glyph name that says no character and are read as Latin-1.
    pub unread_names: Vec<usize>,
}

impl Decoded {
    /// Code `code`, standing for characters `chars`.
    pub(super) fn push(&mut self, code: u32, chars: impl IntoIterator<Item = char>) {
        let before = self.text.len();
        self.text.extend(chars);
        let n = self.text.get(before..).map_or(0, |added| added.chars().count());
        self.codes.push((code, n));
    }

    /// Does the glyph name of the code at `i` say no character?
    pub(super) fn is_unread(&self, i: usize) -> bool {
        self.unread_names.binary_search(&i).is_ok()
    }
}

/// How strings in a font over predefined CMap `cmap` decode; `None` when the CMap can't be read.
pub(super) fn codes(cmap: &str) -> Option<CMapCodes> {
    match unicode_cmap(cmap) {
        Some(form) => Some(CMapCodes::Unicode(form)),
        None => cid_codes(cmap),
    }
}

/// How a predefined Unicode CMap's codes encode their characters.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Unicode {
    /// Two bytes a character (`UCS2`) or a UTF-16 surrogate pair, the high byte first.
    Utf16,
    Utf8,
    /// Four bytes, the high byte first.
    Utf32,
}

/// The encoding of predefined Unicode CMap `name`: `Uni` and a character collection, then `-UCS2`,
/// `-UTF8`, `-UTF16` or `-UTF32` (and `-HW` for half-width forms), then `-H` or `-V`
/// (`UniJIS-UCS2-H`, `UniGB-UTF16-V`: <https://github.com/adobe-type-tools/cmap-resources>).
pub(super) fn unicode_cmap(name: &str) -> Option<Unicode> {
    let rest = name.strip_suffix("-H").or_else(|| name.strip_suffix("-V"))?;
    let rest = rest.strip_suffix("-HW").unwrap_or(rest);
    let (collection, form) = rest.rsplit_once('-')?;
    let collections = ["UniJIS", "UniJISPro", "UniJIS2004", "UniJISX0213", "UniJISX02132004", "UniHojo", "UniGB", "UniCNS", "UniKS", "UniAKR"];
    if !collections.contains(&collection) {
        return None;
    }
    match form {
        "UCS2" | "UTF16" => Some(Unicode::Utf16),
        "UTF8" => Some(Unicode::Utf8),
        "UTF32" => Some(Unicode::Utf32),
        _ => None,
    }
}

/// Calls `out` with each code of string `s` in Unicode form `form` in turn, and the character it
/// encodes (none for an invalid code: a lone surrogate, a byte that starts no UTF-8 character, a
/// value past U+10FFFF).
fn unicode_codes(s: &[u8], form: Unicode, mut out: impl FnMut(&[u8], Option<char>)) {
    match form {
        Unicode::Utf16 => {
            let unit = |i: usize| s.get(i..i + 2).and_then(|b| <[u8; 2]>::try_from(b).ok()).map(u16::from_be_bytes);
            let mut at = 0;
            while let Some(u) = unit(at) {
                let next = unit(at + 2);
                let pair = next.filter(|n| (0xd800..0xdc00).contains(&u) && (0xdc00..0xe000).contains(n));
                let len = if pair.is_some() { 4 } else { 2 };
                let c = char::decode_utf16([u].into_iter().chain(pair)).next().and_then(Result::ok);
                out(s.get(at..at + len).unwrap_or_default(), c);
                at += len;
            }
        }
        Unicode::Utf8 => {
            let mut at = 0;
            for chunk in s.utf8_chunks() {
                for c in chunk.valid().chars() {
                    out(s.get(at..at + c.len_utf8()).unwrap_or_default(), Some(c));
                    at += c.len_utf8();
                }
                for _ in chunk.invalid() {
                    out(s.get(at..at + 1).unwrap_or_default(), None);
                    at += 1;
                }
            }
        }
        Unicode::Utf32 => {
            for b in s.as_chunks::<4>().0 {
                out(b.as_slice(), char::from_u32(u32::from_be_bytes(*b)));
            }
        }
    }
}

/// Predefined CMap `name` among those VectorCraft carries, leaving out the Identity CMaps, whose
/// codes are CIDs of no known character collection.
fn predefined(name: &str) -> Option<CMapName<'_>> {
    match CMapName::from_bytes(name.as_bytes()) {
        CMapName::Custom(_) | CMapName::IdentityH | CMapName::IdentityV => None,
        name => Some(name),
    }
}

/// Adobe's predefined CMaps that VectorCraft doesn't carry, by name without `-H` or `-V`
/// (<https://github.com/adobe-type-tools/cmap-resources>): the nearest carried CMap with the same
/// code space, and whether each byte of a row-and-cell code gets its high bit set first (the EUC
/// form of the same code; `GB-H`, `CNS1-H` and `KSC-H` have no one-byte codes, their code space
/// is `<2121>` to `<7E7E>`); `None` for those no carried CMap reads.
fn stand_in(stem: &str) -> Option<Option<(&'static str, bool)>> {
    Some(match stem {
        "RKSJ" | "78-RKSJ" | "78ms-RKSJ" => Some(("90ms-RKSJ-H", false)),
        "78-EUC" => Some(("EUC-H", false)),
        "78" | "Add" | "Ext" | "NWP" => Some(("H", false)),
        "GB" => Some(("GB-EUC-H", true)),
        "CNS1" => Some(("CNS-EUC-H", true)),
        "KSC" => Some(("KSC-EUC-H", true)),
        "B5" => Some(("ETen-B5-H", false)),
        "ETHK-B5" | "HKdla-B5" | "HKdlb-B5" | "HKgccs-B5" | "HKm314-B5" | "HKm471-B5" => Some(("HKscs-B5-H", false)),
        "GBT" | "GBT-EUC" | "GBTpc-EUC" | "CNS2" | "KSC-Johab" => None,
        _ => return None,
    })
}

/// Whether [`codes`] reads predefined CMap `cmap` with a carried CMap that has other characters, or
/// other forms of them, for some codes: a [`stand_in`] other than the EUC form of the same codes. A
/// vertical CMap read with its own horizontal one gives the same characters.
pub(super) fn read_by_near(cmap: &str) -> bool {
    let stem = cmap.strip_suffix("-H").or_else(|| cmap.strip_suffix("-V"));
    matches!(stem.and_then(stand_in), Some(Some((_, false))))
}

/// Predefined CMap `cmap`'s codes to CIDs, and its character collection's CID → Unicode CMap. A
/// vertical CMap's codes are read with its horizontal CMap when VectorCraft carries that: the two
/// differ only in the CIDs of vertical glyph forms. A CMap VectorCraft doesn't carry is read with
/// its [`stand_in`].
fn cid_codes(cmap: &str) -> Option<CMapCodes> {
    let horizontal = cmap.strip_suffix('V').map(|stem| format!("{stem}H"));
    let stem = cmap.strip_suffix("-H").or_else(|| cmap.strip_suffix("-V"));
    let (codes, high_bit) = horizontal.iter().map(String::as_str).chain([cmap]).find_map(|n| Some((read_carried(n)?, false))).or_else(|| {
        let (name, high_bit) = stand_in(stem?).flatten()?;
        Some((read_carried(name)?, high_bit))
    })?;
    let unicode = cid_unicode(codes.metadata().character_collection.as_ref()?.family.ucs2_cmap()?)?;
    // A row-and-cell code read in its EUC form falls in the EUC CMap's code space.
    let space = if high_bit { stand_in(stem?).flatten().and_then(|(name, _)| code_space(name)) } else { code_space(cmap) };
    Some(CMapCodes::Cids { codes: Box::new(codes), unicode: Box::new(unicode), high_bit, space })
}

/// A predefined CMap that a CMap of the file extends with `usecmap`: its code space, and the CIDs of
/// its codes, looked up in the CMap VectorCraft carries for it.
pub(super) struct ParentCMap {
    /// The carried CMap; `None` when no carried CMap has its CIDs.
    cids: Option<Rc<CMap>>,
    form: CodeForm,
    unicode: Option<Unicode>,
    /// Whether the carried CMap gives each code the CID its own CMap file gives it.
    exact: bool,
    space: CodeSpace,
    family: Option<CidFamily>,
}

/// How a predefined CMap's codes are looked up in the carried CMap that reads them.
#[derive(Clone, Copy)]
enum CodeForm {
    /// As they are.
    Same,
    /// With the high bit of both bytes set (a row-and-cell code in its EUC form).
    HighBit,
    /// As the UTF-16 form of the character they encode.
    Unicode(Unicode),
}

impl ParentCMap {
    /// Predefined CMap `cmap`; `read` gives the carried CMap of a name. `None` when `cmap` isn't the
    /// name of a predefined CMap whose code space is known.
    pub(super) fn new(cmap: &str, read: impl FnOnce(&str) -> Option<Rc<CMap>>) -> Option<Self> {
        let space = parent_space(cmap)?;
        let (cids, form, exact) = match carried(cmap) {
            Some((name, form, exact)) => (read(&name), form, exact),
            None => (None, CodeForm::Same, true),
        };
        let family = match &cids {
            Some(cids) => cids.metadata().character_collection.as_ref().map(|c| c.family.clone()),
            None => uncarried_family(cmap),
        };
        Some(Self { cids, form, unicode: unicode_cmap(cmap), exact, space, family })
    }

    /// Whether the CIDs it gives are the predefined CMap's own, not those of a stand-in that has
    /// another form of some characters.
    pub(super) fn exact(&self) -> bool {
        self.exact
    }

    /// The character encoded by a code of `len` bytes with value `code`.
    pub(super) fn character(&self, code: u32, len: usize) -> Option<char> {
        unicode_char(self.unicode?, code, len)
    }

    /// The ranges of its code space, each the bounds of a code's bytes.
    pub(super) fn ranges(&self) -> impl Iterator<Item = Vec<(u8, u8)>> {
        self.space.iter().map(|(lo, hi)| lo.iter().copied().zip(hi.iter().copied()).collect())
    }

    /// The CID of the code of `len` bytes whose value is `code`: that of its character mapping, else
    /// of its notdef mapping. The notdef mappings of the predefined CMaps are those of the codes below
    /// 0x20, which have no character mapping.
    pub(super) fn cid(&self, code: u32, len: usize) -> Option<u32> {
        if !self.has_code(code, len) {
            return None;
        }
        let (code, len) = match self.form {
            CodeForm::Same => (code, len),
            CodeForm::HighBit => (code | 0x8080, len),
            CodeForm::Unicode(form) => utf16_code(form, code, len)?,
        };
        self.cids.as_ref()?.lookup_cid_code(code, u8::try_from(len).ok()?)
    }

    /// Whether a lookup miss for this code leaves its CID unknown.
    pub(super) fn unread(&self, code: u32, len: usize) -> bool {
        (self.cids.is_none() || !self.exact) && self.has_code(code, len)
    }

    /// Whether its code space has the code of `len` bytes whose value is `code`.
    fn has_code(&self, code: u32, len: usize) -> bool {
        let bytes = code.to_be_bytes();
        let Some(bytes) = bytes.len().checked_sub(len).and_then(|at| bytes.get(at..)) else { return false };
        self.space.iter().any(|(lo, hi)| lo.len() == len && lo.iter().zip(*hi).zip(bytes).all(|((lo, hi), b)| (lo..=hi).contains(&b)))
    }

    /// The character collection of its CIDs.
    pub(super) fn family(&self) -> Option<CidFamily> {
        self.family.clone()
    }
}

/// The character collection of predefined CMap `cmap` when no carried CMap has its CIDs; `None` for
/// one of a collection without a carried CID → Unicode CMap (Adobe-Japan2, Adobe-KR).
fn uncarried_family(cmap: &str) -> Option<CidFamily> {
    match cmap.strip_suffix("-H").or_else(|| cmap.strip_suffix("-V"))? {
        "GBT" | "GBT-EUC" | "GBTpc-EUC" => Some(CidFamily::AdobeGB1),
        "CNS2" => Some(CidFamily::AdobeCNS1),
        "KSC-Johab" => Some(CidFamily::AdobeKorea1),
        _ => None,
    }
}

/// The code of `len` bytes with value `code` in Unicode form `form`, as the UTF-16 code of its
/// character: its value and its length in bytes. `None` when it encodes no character.
fn utf16_code(form: Unicode, code: u32, len: usize) -> Option<(u32, usize)> {
    if form == Unicode::Utf16 {
        return Some((code, len));
    }
    let c = unicode_char(form, code, len)?;
    let mut units = [0; 2];
    let units = c.encode_utf16(&mut units);
    Some((units.iter().fold(0, |code, &unit| (code << 16) | u32::from(unit)), 2 * units.len()))
}

/// The character encoded by a single code in Unicode form `form`.
fn unicode_char(form: Unicode, code: u32, len: usize) -> Option<char> {
    match form {
        Unicode::Utf16 => match len {
            2 => char::from_u32(code),
            4 => char::decode_utf16([(code >> 16) as u16, code as u16]).next()?.ok().filter(|c| c.len_utf16() == 2),
            _ => None,
        },
        Unicode::Utf8 => {
            let bytes = code.to_be_bytes();
            let bytes = bytes.get(bytes.len().checked_sub(len)?..)?;
            std::str::from_utf8(bytes).ok()?.chars().next().filter(|c| c.len_utf8() == len)
        }
        Unicode::Utf32 => char::from_u32(code),
    }
}

/// The name of the carried CMap with the CIDs of predefined CMap `cmap`, and the form its codes have
/// there: `cmap` itself, the horizontal CMap of a vertical one, or its stand-in (the UTF-16 CMap of
/// the same character collection for a Unicode CMap, or the half-width UCS-2 one for a half-width
/// CMap, else its [`stand_in`]), the vertical one for a vertical CMap. With whether it gives each
/// code the CID `cmap` gives it, which the encoding forms of one Unicode CMap and the row-and-cell
/// forms of an EUC CMap do; the others have another form of some characters.
fn carried(cmap: &str) -> Option<(String, CodeForm, bool)> {
    let in_the_app = |name: String| Some(name).filter(|name| predefined(name).is_some());
    if let Some(name) = in_the_app(cmap.to_string()) {
        return Some((name, CodeForm::Same, true));
    }
    let horizontal = cmap.strip_suffix('V').map(|stem| format!("{stem}H"));
    if let Some(name) = horizontal.and_then(in_the_app) {
        return Some((name, CodeForm::Same, false));
    }
    let (name, form, exact) = match unicode_cmap(cmap) {
        Some(form) => {
            let (name, exact) = match cmap.split('-').next()? {
                "UniJIS" => ("UniJIS-UTF16-H", true),
                "UniJISPro" if cmap.contains("-UCS2-HW") => ("UniJIS-UCS2-HW-H", false),
                "UniJISPro" | "UniJIS2004" | "UniJISX0213" | "UniJISX02132004" => ("UniJIS-UTF16-H", false),
                "UniGB" => ("UniGB-UTF16-H", true),
                "UniCNS" => ("UniCNS-UTF16-H", true),
                "UniKS" => ("UniKS-UTF16-H", true),
                // Adobe-Japan2 and Adobe-KR: VectorCraft carries no CMap to their CIDs.
                _ => return None,
            };
            (name, CodeForm::Unicode(form), exact)
        }
        None => {
            let (name, high_bit) = stand_in(cmap.strip_suffix("-H").or_else(|| cmap.strip_suffix("-V"))?).flatten()?;
            (name, if high_bit { CodeForm::HighBit } else { CodeForm::Same }, high_bit)
        }
    };
    let down = name.strip_suffix('H').filter(|_| vertical(cmap)).and_then(|stem| in_the_app(format!("{stem}V")));
    Some((down.unwrap_or_else(|| name.to_string()), form, exact))
}

/// The code space of predefined CMap `cmap` as its own CMap file gives it, the Unicode and
/// row-and-cell CMaps included ([`code_space`] has the others).
fn parent_space(cmap: &str) -> Option<CodeSpace> {
    const UCS2: CodeSpace = &[(b"\x00\x00", b"\xd7\xff"), (b"\xe0\x00", b"\xff\xff")];
    const UTF16: CodeSpace = &[(b"\x00\x00", b"\xd7\xff"), (b"\xd8\x00\xdc\x00", b"\xdb\xff\xdf\xff"), (b"\xe0\x00", b"\xff\xff")];
    const UTF8: CodeSpace =
        &[(b"\x00", b"\x7f"), (b"\xc0\x80", b"\xdf\xbf"), (b"\xe0\x80\x80", b"\xef\xbf\xbf"), (b"\xf0\x80\x80\x80", b"\xf7\xbf\xbf\xbf")];
    const UTF32: CodeSpace = &[(b"\x00\x00\x00\x00", b"\x00\x10\xff\xff")];
    match unicode_cmap(cmap) {
        Some(Unicode::Utf16) if cmap.contains("-UCS2") => Some(UCS2),
        Some(Unicode::Utf16) => Some(UTF16),
        Some(Unicode::Utf8) => Some(UTF8),
        Some(Unicode::Utf32) => Some(UTF32),
        None => {
            let stem = cmap.strip_suffix("-H").or_else(|| cmap.strip_suffix("-V")).unwrap_or(cmap);
            match stand_in(stem) {
                Some(Some((_, true))) => code_space("H"),
                _ => code_space(cmap),
            }
        }
    }
}

/// The CMap VectorCraft carries as `name`.
pub(super) fn read_carried(name: &str) -> Option<CMap> {
    CMap::parse(load_embedded(predefined(name)?)?, load_embedded)
}

/// The CID → Unicode CMap `table` of a character collection ([`CidFamily::ucs2_cmap`]).
pub(super) fn cid_unicode(table: CMapName<'static>) -> Option<CMap> {
    CMap::parse(load_embedded(table)?, load_embedded)
}

/// The characters CID `cid` stands for in its character collection's CID → Unicode CMap
/// `unicode`; `None` when it stands for none, or for a private-use character only. An accent on
/// its own, which the CMap gives as a combining mark, is the character that takes a space of its
/// own.
pub(super) fn cid_text(unicode: &CMap, cid: u32) -> Option<String> {
    let text: String = match unicode.lookup_bf_string(cid)? {
        BfString::Char(c) => String::from(match c {
            '\u{300}' => '`',
            '\u{301}' => '´',
            '\u{302}' => 'ˆ',
            '\u{303}' => '~',
            '\u{304}' => '¯',
            '\u{305}' => '‾',
            '\u{306}' => '˘',
            '\u{307}' => '˙',
            '\u{308}' => '¨',
            '\u{30a}' => '˚',
            '\u{30b}' => '˝',
            '\u{30c}' => 'ˇ',
            '\u{328}' => '˛',
            c => c,
        }),
        BfString::String(s) => s,
    };
    // Private-use characters say nothing in another font: some CIDs have only one, others one
    // before the characters it says how to join (U+F862).
    let private = |c: char| matches!(c, '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..);
    let text: String = text.chars().filter(|&c| c != char::REPLACEMENT_CHARACTER && !c.is_control() && !private(c)).collect();
    (!text.is_empty()).then_some(text)
}

/// The character collection of the CIDFonts that PostScript printers and PDF readers have
/// installed, which files name without carrying them: the Japanese ones of Adobe Technical Note
/// #5014 (appendix A.2, <https://adobe-type-tools.github.io/font-tech-notes/pdfs/5014.CIDFont_Spec.pdf>)
/// and those of the Asian font packs, as ReportLab lists them
/// (<https://sources.debian.org/data/main/p/python-reportlab/1.13-1/pdfbase/_cidfontdata.py>).
/// `None` for other names.
pub(super) fn known_cid_font(name: &str) -> Option<CidFamily> {
    Some(match name {
        "Ryumin-Light" | "GothicBBB-Medium" | "HeiseiMin-W3" | "HeiseiKakuGo-W5" => CidFamily::AdobeJapan1,
        "STSong-Light" => CidFamily::AdobeGB1,
        "MSung-Light" | "MHei-Medium" => CidFamily::AdobeCNS1,
        // Files spell the second name both ways.
        "HYSMyeongJo-Medium" | "HYGoThic-Medium" | "HYGothic-Medium" => CidFamily::AdobeKorea1,
        _ => return None,
    })
}

/// The code space of predefined CMap `cmap`, as Adobe's CMap files give it
/// (<https://github.com/adobe-type-tools/cmap-resources>); a CMap's vertical form has its
/// horizontal form's. `None` for a CMap not listed here.
fn code_space(cmap: &str) -> Option<CodeSpace> {
    const RKSJ: CodeSpace = &[(b"\x00", b"\x80"), (b"\xa0", b"\xdf"), (b"\x81\x40", b"\x9f\xfc"), (b"\xe0\x40", b"\xfc\xfc")];
    const RKSJ_MAC: CodeSpace = &[(b"\x00", b"\x80"), (b"\xa0", b"\xdf"), (b"\xfd", b"\xff"), (b"\x81\x40", b"\x9f\xfc"), (b"\xe0\x40", b"\xfc\xfc")];
    const EUC_JP: CodeSpace = &[(b"\x00", b"\x80"), (b"\x8e\xa0", b"\x8e\xdf"), (b"\xa1\xa1", b"\xfe\xfe")];
    const ROW_CELL: CodeSpace = &[(b"\x21\x21", b"\x7e\x7e")];
    const EUC: CodeSpace = &[(b"\x00", b"\x80"), (b"\xa1\xa1", b"\xfe\xfe")];
    const GB_PC: CodeSpace = &[(b"\x00", b"\x80"), (b"\xfd", b"\xff"), (b"\xa1\xa1", b"\xfc\xfe")];
    const GBK: CodeSpace = &[(b"\x00", b"\x80"), (b"\x81\x40", b"\xfe\xfe")];
    const GBK2K: CodeSpace = &[(b"\x00", b"\x7f"), (b"\x81\x40", b"\xfe\xfe"), (b"\x81\x30\x81\x30", b"\xfe\x39\xfe\x39")];
    const B5_PC: CodeSpace = &[(b"\x00", b"\x80"), (b"\xfd", b"\xff"), (b"\xa1\x40", b"\xfc\xfe")];
    const B5: CodeSpace = &[(b"\x00", b"\x80"), (b"\xa1\x40", b"\xfe\xfe")];
    const HKSCS: CodeSpace = &[(b"\x00", b"\x80"), (b"\x87\x40", b"\xfe\xfe")];
    const HKDLB: CodeSpace = &[(b"\x00", b"\x80"), (b"\x8e\x40", b"\xfe\xfe")];
    const HKGCCS: CodeSpace = &[(b"\x00", b"\x80"), (b"\x8a\x40", b"\xfe\xfe")];
    const CNS_EUC: CodeSpace = &[(b"\x00", b"\x80"), (b"\xa1\xa1", b"\xfe\xfe"), (b"\x8e\xa1\xa1\xa1", b"\x8e\xa3\xfe\xfe")];
    const KSC_PC: CodeSpace = &[(b"\x00", b"\x84"), (b"\xfe", b"\xff"), (b"\xa1\x41", b"\xfd\xfe")];
    const UHC: CodeSpace = &[(b"\x00", b"\x80"), (b"\x81\x41", b"\xfe\xfe")];
    const JOHAB: CodeSpace = &[(b"\x00", b"\x80"), (b"\x84\x41", b"\xd3\xfe"), (b"\xd8\x31", b"\xde\xfe"), (b"\xe0\x31", b"\xf9\xfe")];
    let stem = match cmap {
        "H" | "V" => "",
        _ => cmap.strip_suffix("-H").or_else(|| cmap.strip_suffix("-V"))?,
    };
    let stem = stem.strip_suffix("-HW").unwrap_or(stem);
    Some(match stem {
        "83pv-RKSJ" | "90pv-RKSJ" => RKSJ_MAC,
        _ if stem.ends_with("RKSJ") => RKSJ,
        "EUC" | "78-EUC" => EUC_JP,
        "" | "78" | "Add" | "Ext" | "NWP" | "GBT" | "CNS2" => ROW_CELL,
        "GB-EUC" | "GBT-EUC" | "KSC-EUC" => EUC,
        "GBpc-EUC" | "GBTpc-EUC" => GB_PC,
        "GBK-EUC" | "GBKp-EUC" => GBK,
        "GBK2K" => GBK2K,
        "B5pc" => B5_PC,
        "B5" | "ETen-B5" | "ETenms-B5" | "HKdla-B5" | "HKm314-B5" | "HKm471-B5" => B5,
        "HKscs-B5" | "ETHK-B5" => HKSCS,
        "HKdlb-B5" => HKDLB,
        "HKgccs-B5" => HKGCCS,
        "CNS-EUC" => CNS_EUC,
        "KSCpc-EUC" => KSC_PC,
        "KSCms-UHC" => UHC,
        "KSC-Johab" => JOHAB,
        _ => return None,
    })
}

/// The length of the code string `bytes` starts with: the length of the code space range whose
/// lowest and highest codes hold each of its bytes between them. `None` when no range does.
fn code_len(space: CodeSpace, bytes: &[u8]) -> Option<u8> {
    space
        .iter()
        .filter(|(lo, hi)| bytes.get(..lo.len()).is_some_and(|b| b.iter().zip(lo.iter().zip(hi.iter())).all(|(b, (lo, hi))| (lo..=hi).contains(&b))))
        .map(|(lo, _)| lo.len())
        .min()
        .and_then(|len| u8::try_from(len).ok())
}

/// Whether `cmap` names a predefined CMap: a predefined Unicode CMap ([`unicode_cmap`]), one of the
/// predefined CMaps VectorCraft carries ([`predefined`]) or one of the others ([`stand_in`]), in
/// its horizontal (`-H`) or vertical (`-V`) form. The Identity CMaps are not among them.
pub(super) fn known(cmap: &str) -> bool {
    let vertical_of_predefined = || cmap.strip_suffix('V').is_some_and(|stem| predefined(&format!("{stem}H")).is_some());
    let other = || cmap.strip_suffix("-H").or_else(|| cmap.strip_suffix("-V")).is_some_and(|stem| stand_in(stem).is_some());
    unicode_cmap(cmap).is_some() || predefined(cmap).is_some() || vertical_of_predefined() || other()
}

/// The codes of string `bytes` in predefined CMap `cmap` when its mappings can't be read, each
/// standing for no character: as long as the code space range it falls in ([`code_space`]; a byte
/// that starts no code is a code of its own, as in the row-and-cell code space of `GBT-H` and
/// `CNS2-H`), or two bytes when the code space isn't listed. A 0x0D or 0x09 byte is always a code
/// of its own.
pub(super) fn unread_codes(cmap: &str, bytes: &[u8]) -> Decoded {
    let mut out = Decoded::default();
    for code in unread(code_space(cmap), bytes) {
        out.push(code.iter().fold(0u32, |c, &b| c << 8 | u32::from(b)), None);
    }
    out
}

/// The bytes of each code of string `bytes` in code space `space`, as [`unread_codes`] splits it.
fn unread(space: Option<CodeSpace>, bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = bytes;
    std::iter::from_fn(move || {
        let first = *rest.first()?;
        let len = match space {
            // A 0x0D or 0x09 byte is a code of its own, as [`CMapCodes::each_code`] reads it.
            _ if control(first).is_some() => 1,
            Some(space) => code_len(space, rest).map_or(1, usize::from),
            None => 2,
        };
        let (code, after) = rest.split_at_checked(len).unwrap_or((rest, &[]));
        rest = after;
        Some(code)
    })
}

/// The characters of string `bytes` in predefined CMap `cmap` when its mappings can't be read
/// ([`unread_codes`]), and whether others are left out. A one-byte code is its ASCII character, but for
/// `$`, `\` and `~`, which national versions of ISO/IEC 646 replace (`\` is the won sign in KS X 1003).
/// Control codes are read as [`CMapCodes::decode`] reads them and don't count as left out, nor does a space.
pub(super) fn unread_text(cmap: &str, bytes: &[u8]) -> (String, bool) {
    let space = code_space(cmap);
    let mut text = String::new();
    let mut left_out = false;
    for code in unread(space, bytes) {
        let byte = if let [b] = code { Some(*b) } else { None };
        if let Some(c) = byte.and_then(control) {
            text.push(c);
        } else if let Some(b) = byte
            && (b == b' ' || (b.is_ascii_graphic() && !b"$\\~".contains(&b)))
            && space.is_some_and(|space| code_len(space, &[b]) == Some(1))
        {
            text.push(char::from(b));
        } else {
            left_out |= !byte.is_some_and(|b| b == b' ' || b.is_ascii_control());
        }
    }
    (text, left_out)
}

/// Whether predefined CMap `cmap` is a vertical CMap (`-V`, or the row-and-cell `V`).
pub(super) fn vertical(cmap: &str) -> bool {
    cmap == "V" || cmap.ends_with("-V")
}

/// A composite font's name `base-CMap`: the base font's name and its CMap's name, when that is a
/// predefined CMap ([`known`]). A name ending in an Identity CMap is not read as one, nor is one
/// that ends in an unknown CMap name with an encoding part (`UniFoo-UTF8-H`), which would otherwise
/// end in `H`.
pub fn composite_font(name: &str) -> Option<(&str, &str)> {
    if !(name.ends_with("-H") || name.ends_with("-V")) {
        return None;
    }
    // The longest CMap name first: `83pv-RKSJ-H` before `H`.
    // No predefined CMap name is longer than 32 bytes.
    for (at, _) in name.match_indices('-').filter(|(at, _)| name.len() - at <= 33) {
        let (Some(base), Some(cmap)) = (name.get(..at).filter(|b| !b.is_empty()), name.get(at + 1..)) else { continue };
        if matches!(cmap, "Identity-H" | "Identity-V") {
            return None;
        }
        let encoding_part =
            base.rsplit('-').next().is_some_and(|part| ["UCS2", "UTF8", "UTF16", "UTF32", "HW", "EUC", "RKSJ", "B5", "UHC", "Johab"].contains(&part));
        if matches!(cmap, "H" | "V") && encoding_part {
            return None;
        }
        if known(cmap) {
            return Some((base, cmap));
        }
    }
    None
}
