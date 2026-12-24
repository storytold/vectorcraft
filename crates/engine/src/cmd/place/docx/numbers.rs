//! How a Word document numbers its footnotes and endnotes (ECMA-376 Part 1 §17.11).
//!
//! - `w:footnotePr` and `w:endnotePr` give the number format (`w:numFmt`), the starting number
//!   (`w:numStart`) and where the numbers restart (`w:numRestart`): in the settings part for the
//!   whole document (§17.11.12 and §17.11.4), and in a section's properties (`w:sectPr`) for the
//!   section, each property in place of the document's (§17.11.11,
//!   <https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.wordprocessing.footnoteproperties>,
//!   and §17.11.5).
//! - Without a format footnotes are numbered 1, 2, 3 and endnotes i, ii, iii: Word's default for
//!   endnotes, where the standard has 1, 2, 3
//!   (<https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/a910e9f7-f95f-49ad-ad23-68ea9a7922cd>).
//!   As Word does, `bullet` (the same page), `bahtText` and `dollarText`
//!   (<https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/ea3612c8-a099-46c3-99a9-93658a30cb01>)
//!   are written 1, 2, 3.
//! - The starting number, 1 when it is left out, is the number of the document's first note and of
//!   the first one after each restart (§17.11.20,
//!   <https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.wordprocessing.numberingstart>).
//!   It is the starting number of the section that note is in. In a section whose notes go on with the
//!   numbers of an earlier one's, it has no effect. Without `w:numRestart` the numbers go on through
//!   the document (§17.11.19,
//!   <https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.wordprocessing.numberingrestart>).
//! - A section's properties are in its last paragraph's (§17.6.18), and those of the last section are
//!   at the end of the body (§17.6.17). Its `w:type` says where it starts: on a new page, or for
//!   `continuous` and `nextColumn` where the page of the section before it can go on (§17.6.22,
//!   <https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.wordprocessing.sectiontype>).
//!
//! These rules are VectorCraft's own:
//!
//! - Numbers in a format VectorCraft doesn't have are written in the format the file has for programs
//!   without it (`mc:Fallback`), or else 1, 2, 3 or i, ii, iii, with a warning.
//! - Numbers that restart on each page restart at each section that starts on a new page, and at the
//!   first note after such a section without notes. There is a warning when an earlier note can be on
//!   the page of a later one.
//! - Settings that are in the package but can't be read are the default ones, with a warning. A
//!   property that isn't one the standard lists, and a starting number past 65,535, count as left out,
//!   and a starting number of 0 is 1.
//! - A note belongs to the section its reference is in, and one referred to in a text box to the last
//!   section, since text boxes are read after the main text.
//! - A `w:sectPr` in a table, a text box or a note ends no section, and neither does one whose
//!   paragraph mark was deleted or moved away with Track Changes: its text belongs to the next section.

use vectorcraft_doc::text::NumberStyle;

use super::lists::{self, Format};
use super::{Archive, El, MAX_DEPTH, Room, attr, child, local, reason, relationship};

/// The styles of the footnotes and of the endnotes without a format, or with only ones VectorCraft
/// doesn't have.
const STYLES: [NumberStyle; 2] = [NumberStyle::Arabic, NumberStyle::LowerRoman];

/// Where the numbers restart (ST_RestartNumber).
#[derive(Clone, Copy, PartialEq)]
enum Restart {
    Never,
    Section,
    Page,
}

/// The number format that one level gives.
#[derive(Clone, Copy)]
struct Given {
    /// The style that writes it, or the one its compatibility block has in its place; None when
    /// VectorCraft has neither.
    style: Option<NumberStyle>,
    /// VectorCraft doesn't have the format itself.
    replaced: bool,
}

/// The properties one level, the document or a section, gives the notes of one kind.
#[derive(Clone, Copy, Default)]
struct Properties {
    format: Option<Given>,
    start: Option<u16>,
    restart: Option<Restart>,
}

impl Properties {
    /// The properties that `n`, a `w:settings` or a `w:sectPr`, holds for the footnotes and for the
    /// endnotes.
    fn of(n: Option<&El>) -> [Self; 2] {
        ["footnotePr", "endnotePr"].map(|name| {
            let Some(n) = n.and_then(|n| child(n, name)) else { return Self::default() };
            let value = |name: &str| child(n, name).and_then(|c| attr(c, "val")).map(str::trim);
            // A custom format is in a compatibility block, before the one for programs without it.
            let mut styles = n.descendants().filter(|c| local(c) == Some("numFmt") && attr(c, "val").is_some()).map(style);
            Self {
                format: styles.next().map(|first| Given { style: first.or_else(|| styles.flatten().next()), replaced: first.is_none() }),
                start: value("numStart").and_then(|v| v.parse().ok()),
                restart: match value("numRestart") {
                    Some("continuous") => Some(Restart::Never),
                    Some("eachSect") => Some(Restart::Section),
                    Some("eachPage") => Some(Restart::Page),
                    _ => None,
                },
            }
        })
    }

    /// These properties, and for the ones left out those of `document`.
    fn or(self, document: Self) -> Self {
        Self { format: self.format.or(document.format), start: self.start.or(document.start), restart: self.restart.or(document.restart) }
    }
}

/// The style that writes the format of the `w:numFmt` element `n`; None for one VectorCraft doesn't
/// have.
fn style(n: &El) -> Option<NumberStyle> {
    if let Some("bullet" | "bahtText" | "dollarText" | "decimalHalfWidth") = attr(n, "val") {
        return Some(NumberStyle::Arabic);
    }
    match lists::number_format(n) {
        Format::Number(style) => Some(style),
        Format::Bullet | Format::None | Format::Other => None,
    }
}

/// How the notes of one kind that are referred to in one section are numbered.
#[derive(Clone, Copy)]
pub(super) struct Rule {
    style: NumberStyle,
    /// The document gives a format VectorCraft doesn't have.
    replaced: bool,
    /// The number of the document's first note, and of the first one after a restart: 1 or more.
    start: u16,
    /// The numbers restart on each page.
    paged: bool,
    /// The number of the section.
    section: u32,
    /// The number of the last section up to this one that starts on a new page: a note of an earlier
    /// one can't be on a page of this one.
    page: u32,
    /// The number of the section the notes are counted from: this one, or the last one before it whose
    /// numbers restart.
    from: u32,
}

impl Rule {
    /// The rule for the notes of `kind` (0: footnotes, 1: endnotes) with the properties `p` in the
    /// document's first section.
    fn new(kind: usize, p: Properties) -> Self {
        let default = STYLES.get(kind).copied().unwrap_or_default();
        Self {
            style: p.format.and_then(|format| format.style).unwrap_or(default),
            replaced: p.format.is_some_and(|format| format.replaced),
            start: p.start.unwrap_or(1).max(1),
            paged: p.restart == Some(Restart::Page),
            section: 0,
            page: 0,
            from: 0,
        }
    }
}

/// A section of the main text.
struct Section<'a> {
    /// The properties that end it, in its last paragraph; None for the last section.
    end: Option<&'a El>,
    /// The rules for its footnotes and for its endnotes.
    rules: [Rule; 2],
}

/// How a document numbers its notes.
#[derive(Default)]
pub(super) struct Numbering<'a> {
    /// None are kept for a document without notes.
    sections: Vec<Section<'a>>,
    /// The number of the section being read.
    at: usize,
    /// The main text has been read and its text boxes are next. They can be on the page of any note.
    pub(super) in_boxes: bool,
    /// Why the settings part can't be read.
    unread: Option<String>,
}

/// The numbering of the document whose main part `main` is `doc`. The settings part takes its bytes
/// from `room`.
pub(super) fn read<'a>(zip: &Archive, main: &str, doc: &'a El, room: &mut Room, cmd: &str) -> Numbering<'a> {
    let (settings, unread) = match settings(zip, main, room, cmd) {
        Ok(settings) => (settings, None),
        Err(why) => (None, Some(why)),
    };
    Numbering { sections: sections(doc, Properties::of(settings.as_ref())), unread, ..Numbering::default() }
}

/// The settings part; None when the package has none. An error is why it can't be read.
fn settings(zip: &Archive, main: &str, room: &mut Room, cmd: &str) -> Result<Option<El>, String> {
    let folder = main.rfind('/').and_then(|i| main.get(..=i)).unwrap_or_default();
    let name = relationship(zip, main, "settings", cmd).map_err(reason)?.unwrap_or_else(|| format!("{folder}settings.xml"));
    if !zip.contains(&name) {
        return Ok(None);
    }
    room.read(zip, &name, &["settings"], "the document's settings", cmd).map(Some)
}

/// The sections of the main part `doc`, whose settings give the properties `document`.
fn sections(doc: &El, document: [Properties; 2]) -> Vec<Section<'_>> {
    let Some(body) = child(doc, "body") else { return vec![] };
    let mut ends = vec![];
    section_ends(body, 0, &mut ends);
    let properties = ends.iter().map(|end| Some(*end)).chain([child(body, "sectPr")]).enumerate();
    let (mut from, mut page) = ([0, 0], 0);
    let section = |(i, section): (usize, Option<&El>)| {
        let [footnotes, endnotes] = Properties::of(section);
        let [document_footnotes, document_endnotes] = document;
        let [from_footnotes, from_endnotes] = &mut from;
        let i = u32::try_from(i).unwrap_or(u32::MAX);
        // These can start on the page that the section before ends on.
        let same_page = matches!(section.and_then(|s| child(s, "type")).and_then(|t| attr(t, "val")), Some("continuous" | "nextColumn"));
        if !same_page {
            page = i;
        }
        let rule = |kind, p: Properties, from: &mut u32| {
            if p.restart == Some(Restart::Section) || p.restart == Some(Restart::Page) && !same_page {
                *from = i;
            }
            Rule { section: i, page, from: *from, ..Rule::new(kind, p) }
        };
        [rule(0, footnotes.or(document_footnotes), from_footnotes), rule(1, endnotes.or(document_endnotes), from_endnotes)]
    };
    let rules: Vec<_> = properties.map(section).collect();
    let ends = ends.into_iter().map(Some).chain([None]);
    ends.zip(rules).map(|(end, rules)| Section { end, rules }).collect()
}

/// Adds the section properties that end a section in the paragraphs of `n`, those that
/// [`super::Reader::block`] reads outside tables, to `ends`.
fn section_ends<'a>(n: &'a El, depth: usize, ends: &mut Vec<&'a El>) {
    if depth > MAX_DEPTH {
        return;
    }
    for c in n.elements() {
        match local(c) {
            Some("p") => {
                let Some(ppr) = child(c, "pPr") else { continue };
                let deleted = child(ppr, "rPr").is_some_and(|rpr| ["del", "moveFrom"].into_iter().any(|name| child(rpr, name).is_some()));
                ends.extend(child(ppr, "sectPr").filter(|_| !deleted));
            }
            Some("sdt") => {
                if let Some(content) = child(c, "sdtContent") {
                    section_ends(content, depth + 1, ends);
                }
            }
            Some("customXml" | "ins" | "moveTo") => section_ends(c, depth + 1, ends),
            _ => {}
        }
    }
}

impl Numbering<'_> {
    /// The paragraph with the properties `ppr` has been read: the text after it is in the next section
    /// when it ends the one being read.
    pub(super) fn end_paragraph(&mut self, ppr: &El) {
        if let Some(end) = self.sections.get(self.at).and_then(|section| section.end)
            && child(ppr, "sectPr").is_some_and(|section| std::ptr::eq(section, end))
        {
            self.at += 1;
        }
    }

    /// The rule for a note of `kind` (0: a footnote, 1: an endnote) referred to in the section being
    /// read.
    pub(super) fn rule(&self, kind: usize) -> Rule {
        let rule = self.sections.get(self.at).and_then(|section| section.rules.get(kind));
        let rule = rule.copied().unwrap_or_else(|| Rule::new(kind, Properties::default()));
        if self.in_boxes { Rule { page: 0, ..rule } } else { rule }
    }

    /// Why the settings part can't be read.
    pub(super) fn unread(&self) -> Option<&str> {
        self.unread.as_deref()
    }
}

/// The automatic numbers given to the notes of one kind.
#[derive(Default)]
pub(super) struct Numbers {
    /// The first one, as it is written.
    first: Option<String>,
    /// The last one, and its style.
    pub(super) last: Option<(u32, NumberStyle)>,
    /// The section of the last one.
    section: u32,
    /// The section that the last one is counted from.
    from: u32,
    /// One doesn't follow the one before it.
    broken: bool,
    /// The style of the first one in place of a format VectorCraft doesn't have.
    replaced: Option<NumberStyle>,
    /// The page of one that restarts on each page can hold an earlier one.
    paged: bool,
}

impl Numbers {
    /// The number of the next note, which `rule` numbers.
    pub(super) fn add(&mut self, rule: Rule) -> String {
        // The page of this note can hold the last one.
        let same_page = self.last.is_some() && self.section >= rule.page;
        let before = self.last.filter(|_| self.from == rule.from && (same_page || !rule.paged));
        let number = before.map_or(u32::from(rule.start), |(last, _)| last.saturating_add(1));
        self.broken |= self.last.is_some_and(|last| last != (number.saturating_sub(1), rule.style));
        self.paged |= rule.paged && same_page;
        self.replaced = self.replaced.or(rule.replaced.then_some(rule.style));
        (self.last, self.section, self.from) = (Some((number, rule.style)), rule.section, rule.from);
        let written = rule.style.format(number);
        self.first.get_or_insert_with(|| written.clone());
        written
    }

    /// The first number, when one has been given and each one follows the one before it.
    pub(super) fn run_from(&self) -> Option<&str> {
        self.first.as_deref().filter(|_| !self.broken)
    }

    /// A warning for each way the numbers differ from the document's. The notes are called `notes`, and
    /// `unread` is why the document's settings can't be read.
    pub(super) fn warnings(&self, notes: &str, unread: Option<&str>) -> Vec<String> {
        let mut out = vec![];
        if self.last.is_none() {
            return out;
        }
        if let Some(style) = self.replaced {
            let numbers = [1, 2, 3].map(|n| style.format(n)).join(", ");
            out.push(format!("the Word document's {notes} in a number format VectorCraft doesn't have were numbered {numbers}"));
        }
        if self.paged {
            out.push(format!("the Word document's {notes} that restart their numbers on each page were numbered through each section instead"));
        }
        if let Some(why) = unread {
            out.push(format!("the Word document's settings for the numbers of its {notes} can't be read, so its own numbers may be others: {why}"));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::super::{MAX_FILES, W, parse};
    use super::*;
    use crate::cmd::fileio::zip;

    /// A main part with the body `body`.
    fn main_part(body: &str) -> El {
        let xml = format!(r#"<w:document xmlns:w="{}"><w:body>{body}</w:body></w:document>"#, W[0]);
        parse(&xml, "part", "test").unwrap()
    }

    /// A paragraph with the properties `inside`.
    fn paragraph(inside: &str) -> String {
        format!("<w:p><w:pPr>{inside}</w:pPr></w:p>")
    }

    /// The numbering of the main part `doc` without settings, and how many sections end when the
    /// paragraphs of the body are read in their order.
    fn read_through(doc: &El) -> (usize, usize) {
        let mut numbering = Numbering { sections: sections(doc, Default::default()), ..Numbering::default() };
        let body = child(doc, "body").unwrap();
        for ppr in body.descendants().filter(|n| local(n) == Some("pPr")) {
            numbering.end_paragraph(ppr);
        }
        (numbering.sections.len(), numbering.at)
    }

    /// A paragraph ends one section however many section properties it has, and each paragraph is
    /// compared with the end of the section being read only.
    #[test]
    fn a_paragraph_ends_at_most_one_section() {
        assert_eq!(read_through(&main_part(&paragraph(&"<w:sectPr/>".repeat(1000)))), (2, 1));
        assert_eq!(read_through(&main_part(&paragraph("<w:sectPr/>").repeat(1000))), (1001, 1000));
        assert_eq!(read_through(&main_part("")), (1, 0));
    }

    /// Section properties in a table, and those of a paragraph mark that was deleted or moved away, end
    /// no section. Those in content controls, custom XML and insertions do.
    #[test]
    fn sections_end_where_the_main_text_is_read() {
        let end = paragraph("<w:sectPr/>");
        for name in ["sdt", "customXml", "ins", "moveTo"] {
            let inside = if name == "sdt" { format!("<w:sdtContent>{end}</w:sdtContent>") } else { end.clone() };
            assert_eq!(read_through(&main_part(&format!("<w:{name}>{inside}</w:{name}>"))), (2, 1), "{name}");
        }
        let table = format!("<w:tbl><w:tr><w:tc>{end}</w:tc></w:tr></w:tbl>");
        let deleted = paragraph("<w:rPr><w:del/></w:rPr><w:sectPr/>");
        let moved = paragraph("<w:rPr><w:moveFrom/></w:rPr><w:sectPr/>");
        for none in [table, deleted, moved] {
            assert_eq!(read_through(&main_part(&none)), (1, 0), "{none}");
            assert_eq!(read_through(&main_part(&[none.as_str(), &end].concat())), (2, 1), "{none}");
        }
    }

    /// The settings part takes its bytes from what the main part and the notes parts leave. One that
    /// doesn't fit isn't read, and one the package doesn't have is no fault.
    #[test]
    fn the_settings_part_shares_the_bytes_of_the_parts_with_the_text() {
        const MAIN: &str = "word/document.xml";
        let settings = format!(r#"<w:settings xmlns:w="{}"><w:footnotePr><w:numStart w:val="5"/></w:footnotePr></w:settings>"#, W[0]);
        let doc = main_part("");
        let read = |files: &[(&str, &str)], most: usize| {
            let zip = zip::store(files).unwrap();
            let zip = Archive::open(&zip, MAX_FILES).unwrap();
            let mut room = Room { most, left: most };
            let numbering = read(&zip, MAIN, &doc, &mut room, "test");
            (numbering.rule(0).start, numbering.unread().is_some(), room.left)
        };
        let with = [(MAIN, ""), ("word/settings.xml", settings.as_str())];
        let size = settings.len();
        assert_eq!(read(&with, size), (5, false, 0));
        assert_eq!(read(&with, size - 1), (1, true, size - 1));
        assert_eq!(read(&with[..1], size), (1, false, size));
    }

    /// Letters and roman numerals past 3,999 are digits, and the largest starting number is counted on
    /// from.
    #[test]
    fn numbers_past_the_letters_and_roman_numerals_are_digits() {
        let numbers = |start: u16, style: NumberStyle| {
            let mut numbers = Numbers::default();
            let rule = Rule { style, start, ..Rule::new(0, Properties::default()) };
            [numbers.add(rule), numbers.add(rule)]
        };
        assert_eq!(numbers(3999, NumberStyle::LowerRoman), ["mmmcmxcix", "4000"]);
        assert_eq!(numbers(u16::MAX, NumberStyle::UpperLetters), ["65535", "65536"]);
    }
}
