//! The symbol characters of a Word document (`w:sym`, ECMA-376 Part 1 §17.3.3.30): characters that
//! name their own font (`w:font`) and their code in it (`w:char`, hexadecimal).
//!
//! A symbol is placed as its character in that font, with the rest of its run's formatting. The rest
//! is VectorCraft's own:
//!
//! - All caps and small caps don't apply to it, since they would show another character.
//! - Symbol fonts keep their characters at U+F000 to U+F0FF. A code from 0x20 to 0xFF is placed as
//!   U+F020 to U+F0FF when [`symbol_font`] knows the font or the font table part gives it the symbol
//!   character set (`w:charset` 02). A code already at U+F000 to U+F0FF is placed as it is in any
//!   font, since fonts without that character set can have characters of their own there.
//! - The font table part is read at the first symbol or list number that needs it. When it can't be
//!   read, the document is placed without it, with a warning if a symbol placed or a list number
//!   needed it.
//! - A symbol without a font, or whose code isn't one to four hexadecimal digits or is a control
//!   character or half of a surrogate pair, is left out with a warning, unless another form of it is
//!   read.
//! - The number of a list paragraph whose line starts with a character at U+F000 to U+F0FF, or with
//!   any text in a font that [`symbol_font`] knows or that the font table part gives the symbol
//!   character set, is placed as text, since a list draws it in the font of the line's first
//!   character. The list draws it when that is also the number's own font: the one its list level
//!   names, or the paragraph mark's when the level names none.
//!
//! An extended symbol (`w16se:symEx`, [MS-DOCX] §2.7.1.1,
//! <https://learn.microsoft.com/en-us/openspecs/office_standards/ms-docx/c2aa01cb-206d-4875-afef-5feabb8f124d>)
//! is read as a symbol whose code can have eight digits, for the characters past U+FFFF. An emoji can
//! be held so, with its text as another form ([`super::alternate`]).

use std::collections::HashSet;

use craft_xml::El;

use super::alternate::Held;
use super::lists::symbol_font;
use super::{Archive, Chars, MAX_FONTS, Reader, attr, child, font_name, local, parse, part, reason, relationship};

/// What the symbols of a document need and have changed.
#[derive(Default)]
pub(super) struct Symbols<'a> {
    /// The package, its main part and the command, until the font table part is read.
    package: Option<(&'a Archive<'a>, &'a str, &'a str)>,
    /// The fonts with the symbol character set in the font table part, in lowercase.
    fonts: HashSet<String>,
    /// Why the font table part can't be read.
    unread: Option<String>,
    /// A symbol or a list number that needed the font table has been placed without it.
    without_table: bool,
    /// A symbol has been left out.
    pub(super) left_out: bool,
}

impl<'a> Symbols<'a> {
    /// The symbols of the document whose main part is `main` in the package `zip`.
    pub(super) fn new(zip: &'a Archive<'a>, main: &'a str, cmd: &'a str) -> Self {
        Self { package: Some((zip, main, cmd)), ..Self::default() }
    }

    /// The symbols of the same document, with the same font table, with none placed or left out.
    pub(super) fn unplaced(&self) -> Self {
        Self { package: self.package, fonts: self.fonts.clone(), unread: self.unread.clone(), ..Self::default() }
    }

    /// Does the font table part give `font` the symbol character set?
    fn marked(&mut self, font: &str) -> bool {
        if let Some((zip, main, cmd)) = self.package.take() {
            match marked_fonts(zip, main, cmd) {
                Ok(fonts) => self.fonts = fonts,
                Err(why) => self.unread = Some(why),
            }
        }
        self.fonts.contains(&font.to_lowercase())
    }

    /// What has been left out.
    pub(super) fn warnings(&self) -> Vec<String> {
        let why = self.unread.as_ref().filter(|_| self.without_table);
        let unread = why.map(|why| format!("the Word document was placed without its font table, which marks its symbol fonts: {why}"));
        let left_out = self.left_out.then(|| "the Word document's symbols whose font or character can't be read were left out".to_string());
        unread.into_iter().chain(left_out).collect()
    }
}

/// The first [`MAX_FONTS`] fonts of the font table part that have the symbol character set, in
/// lowercase: none when the package has no such part. An error is why the part can't be read.
fn marked_fonts(zip: &Archive, main: &str, cmd: &str) -> Result<HashSet<String>, String> {
    let related = relationship(zip, main, "fontTable", cmd).map_err(reason)?;
    let is_related = related.is_some();
    let folder = main.rfind('/').and_then(|i| main.get(..=i)).unwrap_or_default();
    let name = related.unwrap_or_else(|| format!("{folder}fontTable.xml"));
    // The name is kept as short as a font's.
    let shown = font_name(&name);
    let Some(xml) = part(zip, &name, cmd).map_err(reason)? else {
        return if is_related { Err(format!("its package has no `{shown}`")) } else { Ok(HashSet::new()) };
    };
    let doc = parse(&xml, &name, cmd).map_err(reason)?;
    if local(&doc) != Some("fonts") {
        return Err(format!("`{shown}` doesn't hold fonts"));
    }
    // `w:characterSet` takes the place of `w:val`.
    let marked = |n: &El| {
        let set = child(n, "charset").filter(|c| attr(c, "characterSet").is_none()).and_then(|c| attr(c, "val"));
        set.is_some_and(|v| u8::from_str_radix(v.trim(), 16) == Ok(2))
    };
    let fonts = doc.elements().filter(|n| local(n) == Some("font") && marked(n)).take(MAX_FONTS);
    Ok(fonts.filter_map(|n| attr(n, "name")).map(|name| font_name(name).to_lowercase()).collect())
}

impl Reader<'_> {
    /// The symbol `n` (`w:sym` or `w16se:symEx`) of a run in formatting `chars`.
    pub(super) fn symbol(&mut self, n: &El, chars: Chars) -> Held {
        if self.skipped(&chars) {
            return Held::Read;
        }
        let Some((font, c)) = self.symbol_char(n) else {
            self.symbols.left_out = true;
            return Held::Unread;
        };
        // Capitals would draw another character of the font.
        self.put(c, Chars { font: Some(font), caps: false, small_caps: false, ..chars });
        Held::Read
    }

    /// The font's number and the character of the symbol `n`; None: one of them can't be read.
    fn symbol_char(&mut self, n: &El) -> Option<(usize, char)> {
        let extended = n.name == "w16se:symEx";
        let (font, code, most) = if extended { (n.attr("w16se:font"), n.attr("w16se:char"), 8) } else { (attr(n, "font"), attr(n, "char"), 4) };
        let font = font.map(font_name).filter(|f| !f.is_empty())?;
        let digits = code.map(str::trim).filter(|v| v.len() <= most && v.bytes().all(|b| b.is_ascii_hexdigit()))?;
        let code = u32::from_str_radix(digits, 16).ok()?;
        let low = (0x20..=0xFF).contains(&code);
        let known = symbol_font(&font).is_some();
        let shifted = low && (known || self.symbols.marked(&font));
        let c = char::from_u32(if shifted { 0xF000 | code } else { code }).filter(|c| !c.is_control())?;
        let font = self.font_number(font)?;
        self.symbols.without_table |= low && !known && self.symbols.unread.is_some();
        Some((font, c))
    }

    /// Are font numbers `a` and `b` one font, whose name can be in other capitals?
    pub(super) fn same_font(&self, a: Option<usize>, b: Option<usize>) -> bool {
        let name = |font: Option<usize>| font.and_then(|f| self.fonts.get(f));
        a == b || name(a).zip(name(b)).is_some_and(|(a, b)| a.to_lowercase() == b.to_lowercase())
    }

    /// Has the font of the character `c`, font number `font`, other characters in place of digits and
    /// letters? It is a symbol font, or `c` is a symbol font's.
    pub(super) fn in_symbol_font(&mut self, c: char, font: Option<usize>) -> bool {
        if matches!(c, '\u{F000}'..='\u{F0FF}') {
            return true;
        }
        let Some(name) = font.and_then(|f| self.fonts.get(f)) else { return false };
        if symbol_font(name).is_some() {
            return true;
        }
        let marked = self.symbols.marked(name);
        self.symbols.without_table |= self.symbols.unread.is_some();
        marked
    }
}

#[cfg(test)]
mod tests {
    use super::super::{MAX_FILES, MAX_RUNS, W, text};
    use super::*;
    use crate::cmd::fileio::zip;

    /// The element `xml`, whose first tag has an attribute, with the namespace of `w`.
    fn element(xml: &str) -> El {
        parse(&xml.replacen(' ', &format!(r#" xmlns:w="{}" "#, W[0]), 1), "part", "test").unwrap()
    }

    /// Symbols of one font are one run, and each counts towards the most text and the most runs that a
    /// document places.
    #[test]
    fn symbols_count_towards_the_limits_on_text_and_on_runs() {
        let [square, dot] = ["Wingdings", "Symbol"].map(|font| element(&format!(r#"<w:sym w:font="{font}" w:char="F0A7"/>"#)));
        let mut r = Reader::default();
        r.put('a', Chars::default());
        // Each symbol takes three bytes.
        let most = (text::MAX_TEXT - 1) / 3;
        for _ in 0..most {
            r.symbol(&square, Chars::default());
        }
        assert_eq!((r.spans.len(), r.len, r.full), (2, 1 + 3 * most, false));
        r.symbol(&square, Chars::default());
        assert!(r.full);
        let mut r = Reader::default();
        for n in [&square, &dot].into_iter().cycle().take(MAX_RUNS) {
            r.symbol(n, Chars::default());
        }
        assert_eq!((r.spans.len(), r.full), (MAX_RUNS, false));
        r.symbol(&square, Chars::default());
        assert!(r.full);
    }

    /// A package with a font table part that marks the font Marks as a symbol font.
    fn marks() -> Vec<u8> {
        let table = format!(r#"<w:fonts xmlns:w="{}"><w:font w:name="Marks"><w:charset w:val="02"/></w:font></w:fonts>"#, W[0]);
        zip::store(&[("word/fontTable.xml", &table)]).unwrap()
    }

    /// The font table part isn't read for the first character of a list paragraph whose font tells
    /// without it, or that names no font, and is read once.
    #[test]
    fn the_font_table_is_read_once_and_only_when_a_list_number_needs_it() {
        let zip = marks();
        let zip = Archive::open(&zip, MAX_FILES).unwrap();
        let mut r = Reader { symbols: Symbols::new(&zip, "word/document.xml", "test"), ..Reader::default() };
        let mut symbols = |c: char, font: &str| {
            let font = r.font_number(font.into());
            (r.in_symbol_font(c, font), r.symbols.package.is_none())
        };
        assert_eq!(symbols('a', ""), (false, false));
        assert_eq!(symbols('a', "Wingdings"), (true, false));
        assert_eq!(symbols('\u{F0A7}', "Marks"), (true, false));
        assert_eq!(symbols('a', "Arial"), (false, true));
        assert_eq!(symbols('a', "marks"), (true, true));
        assert_eq!(symbols('\u{2022}', "Marks"), (true, true));
    }

    /// The font table part isn't read for a symbol that doesn't need it, and is read once.
    #[test]
    fn the_font_table_is_read_once_and_only_when_a_symbol_needs_it() {
        let zip = marks();
        let zip = Archive::open(&zip, MAX_FILES).unwrap();
        let mut r = Reader { symbols: Symbols::new(&zip, "word/document.xml", "test"), ..Reader::default() };
        let mut symbol = |font: &str, char: &str| {
            let c = r.symbol_char(&element(&format!(r#"<w:sym w:font="{font}" w:char="{char}"/>"#))).map(|(_, c)| c);
            (c, r.symbols.package.is_none())
        };
        assert_eq!(symbol("Marks", "F0A7"), (Some('\u{F0A7}'), false));
        assert_eq!(symbol("Wingdings", "A7"), (Some('\u{F0A7}'), false));
        assert_eq!(symbol("Arial", "03B1"), (Some('\u{3B1}'), false));
        assert_eq!(symbol("marks", "a7"), (Some('\u{F0A7}'), true));
        assert_eq!(symbol("Arial", "A7"), (Some('\u{A7}'), true));
    }
}
