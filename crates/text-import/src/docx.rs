//! Placing a Word document (`.docx`): its text set as area type with the character and paragraph
//! formatting VectorCraft has, read as ECMA-376 Part 1 describes WordprocessingML
//! (<https://ecma-international.org/publications-and-standards/standards/ecma-376/>), in its
//! Transitional and Strict namespaces.
//!
//! - The package is a ZIP archive ([`vectorcraft_zip`]). `_rels/.rels` names the main document part
//!   (else `word/document.xml`), and that part's relationships name its styles, numbering and theme
//!   parts (else `styles.xml`, `numbering.xml` and `theme/theme1.xml` next to it).
//! - Text: each paragraph (`w:p`) is a paragraph, and so is each table row, whose cells are
//!   separated by tabs. A text-wrapping break (`w:br`) and a carriage return (`w:cr`) start a new
//!   paragraph; page and column breaks are skipped. `w:tab` and `w:ptab` are tabs, and
//!   `w:noBreakHyphen` and `w:softHyphen` are their hyphens. Text in insertions, moves, hyperlinks,
//!   smart tags, content controls, custom XML and simple fields is read, and of a complex field
//!   ([`fields`]), its result.
//! - Merged cells ([`merged`]): the text of cells merged into one is that of the first. A cell that
//!   continues one to its left has no tab, and one that continues one above it is blank. What a covered
//!   cell holds is left out as deleted text is: its pictures, text boxes, tables and notes with it, and
//!   its paragraphs don't count in lists. The complex fields that begin or end in it still do.
//! - Character formatting: the font (`w:rFonts`: `w:asciiTheme`, `w:ascii`, `w:hAnsiTheme`, then
//!   `w:hAnsi`; a theme font is the theme's major or minor Latin font), the size, bold, italic,
//!   underline (every style but `none`), strikethrough and double strikethrough, all caps, small
//!   caps, superscript and subscript (`w:vertAlign`), raised and lowered text (`w:position`) and
//!   the color.
//! - Paragraph formatting: alignment (`w:jc`), start and end indents (`w:start` or `w:left`,
//!   `w:end` or `w:right`: the right and left indents of a right-to-left paragraph), first-line and
//!   hanging indents, space before and after, and direction (`w:bidi`). A paragraph justified with
//!   a low, medium or high kashida length (`lowKashida`, `mediumKashida`, `highKashida`) is
//!   justified with Short, Medium or Long kashidas; `both` is justified without kashidas.
//! - Styles (§17.7.2): the document defaults, then the paragraph style (else the default paragraph
//!   style) and the styles it is based on, then the run's character style (else the default
//!   character style) and the styles it is based on, then direct formatting. Bold, italic, caps,
//!   small caps, strikethrough and hidden text are toggle properties (§17.7.3): a style that turns
//!   one on reverses the state the levels before it give, and direct formatting sets it.
//! - Lists (§17.9, [`lists`]): a paragraph whose `w:numPr`, or whose style's, names a list gets the
//!   list level's paragraph formatting and its number or bullet: as a paragraph of a VectorCraft
//!   list when that draws the same marker, else as text. In a table the marker is always text, with
//!   a space after it, since a row is one paragraph. The marker goes before the paragraph's first
//!   character, so a paragraph without text has none outside a table, but is counted. A picture
//!   bullet is an inline graphic for each character it replaces, or those characters when the picture
//!   can't be placed, with a warning.
//! - Pictures ([`pictures`]): each one, inline or anchored, is an inline graphic where it is in the
//!   text, or where its anchor is. An embedded object is its preview picture.
//! - Text boxes (`w:txbxContent`, of a DrawingML or a VML shape, in groups and drawing canvases
//!   too): their text is placed after the main text, box after box in the order of their anchors,
//!   each from a new paragraph and without blank paragraphs at its end. A text box inside another
//!   comes right after it. This order is VectorCraft's own. The text of a shape in a locked canvas,
//!   and that of a DrawingML table ([`shape_text`]), is that of a text box too.
//! - Footnotes and endnotes ([`notes`]): their text is placed after the main text and its text
//!   boxes, and their automatic marks are text, at the reference and in the note, with the number
//!   formats, starting numbers and restarts of the document ([`numbers`]).
//! - Headers and footers ([`headers`]): the text of each one that a section's pages show is placed
//!   once, after the notes, and a page number in it is the result its field holds.
//! - Symbol characters (`w:sym` and `w16se:symEx`, [`symbols`]): each one is its character in the
//!   font it names.
//! - Content in several forms (`mc:AlternateContent`, [`alternate`]), among paragraphs, table rows and
//!   cells, runs, the properties of paragraphs, sections and runs, and what a run holds: one form is
//!   read. The pictures that fill the shapes of a drawing and its text boxes can be in two.
//!
//! Hidden text (`w:vanish`), deleted text, table rows and cells, and field instructions, with the
//! pictures and text boxes anchored in them and the notes referred to only in them, hidden shapes,
//! the shapes themselves, charts, objects without a preview picture, symbols that can't be read,
//! comments and their references are left out, and so are headers and footers that no page shows and
//! the page background ([`background`]), with a warning. A package with more than [`MAX_FILES`]
//! files, an XML part that unpacks to more than [`MAX_PART`] bytes or nests elements more than
//! [`MAX_NESTING`] deep, and a document with more than [`MAX_BOXES`] text boxes, or whose main text,
//! text boxes, notes, headers and footers together have more than [`MAX_PARAGRAPHS`] paragraphs,
//! [`MAX_RUNS`] runs of one formatting or [`text::MAX_TEXT`] bytes of text (list markers placed as
//! text and note marks included; a marker that a list draws is not text) are refused. All of these
//! limits but that on nesting hold for each chunk of the document ([`limits`]). A document is
//! placed without its lists, notes, headers or footers when their parts can't be read, with a
//! warning. The main part, the footnotes, the endnotes, the settings, the headers and footers, and the
//! relationships of the theme and the numbering part that name their pictures share [`MAX_PART`] bytes
//! unpacked for each chunk of the package ([`Room`]), in that order, and a part that doesn't fit in what the ones before it leave
//! can't be read. Settings that only the page background asks for come after the headers and footers,
//! whose text is placed. Notes are numbered without settings that can't be read, with a warning. A
//! document whose package lacks the numbering, styles or theme part that a relationship names is placed
//! without what that part holds, with a warning. Tables, content controls and other containers nested
//! more than [`MAX_DEPTH`] deep are skipped, and so are fields nested deeper.

use std::collections::HashMap;

use craft_xml::{Canonical, Doctype, El, Limits, Names, Options};
use vectorcraft_doc::source::{Chunks, Source as FileSource, SourceError, need_memory};
use vectorcraft_doc::text::{INLINE_CHAR, Kashida, ParaList};
use vectorcraft_doc::{CharPosition, CharStyle, Justify, ParaDirection, ParaStyle, ScriptMetrics, TextRun};
use vectorcraft_zip::{self as zip, Archive, ReadError};

pub(super) use self::lists::{Changed, Format, Legal, Level, Lists, MAX_MARKER, Marker, marker_stop, settle, symbol_font};
use super::files::{self, Failed};
use super::limits::{self, past};
use super::pictures::Readers;
use super::text::{self, Story};
use super::{DOCX_EXTS, EngineError, Format as FileFormat, Paint, Result, bad, extension};
use alternate::{Held, contents};

mod alternate;
mod background;
mod fields;
mod headers;
mod lists;
mod merged;
mod notes;
mod numbers;
pub(super) mod pictures;
mod shape_text;
mod symbols;

/// Word documents supported by `file.place` and `document.open`.
pub const FORMAT: FileFormat = FileFormat {
    id: "docx",
    label: "Word",
    extensions: DOCX_EXTS,
    mime: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    read: true,
    write: false,
    raster: false,
    options: &[],
    reader: (),
};

/// The most files a Word document's package may hold for each [`text::MAX_TEXT`] bytes of it.
const MAX_FILES: usize = 10_000;
/// The most bytes a part read from the package may unpack to, for each chunk of the package.
pub(super) const MAX_PART: usize = 16 << 20;
/// The most XML nodes a part read from the package may have for each [`MAX_PART`] bytes of it.
const MAX_NODES: usize = 2_000_000;
/// The memory for a byte of an XML part that is kept with more than [`MAX_PART`] bytes of others: its
/// bytes, its text and its elements.
const TREE: u64 = 16;
/// The memory for a tag, and for an attribute, of an XML part of more than [`MAX_PART`] bytes.
const TAG: u64 = 192;
const ATTRIBUTE: u64 = 128;
/// The deepest nesting of XML elements a part read from the package may have.
const MAX_NESTING: usize = 256;
/// The deepest nesting of tables, content controls and other containers read; deeper ones are
/// skipped, and so are fields nested deeper.
const MAX_DEPTH: usize = 64;
/// The most styles read from the styles part.
const MAX_STYLES: usize = 4096;
/// The most styles one style's `w:basedOn` chain takes in.
const MAX_BASED_ON: usize = 32;
/// The most fonts the document's formatting names.
const MAX_FONTS: usize = 4096;
/// The most bytes of a font name kept.
const MAX_NAME: usize = 256;
/// The most bytes of a style id: a longer one (Word's are under 256 characters) is ignored, both
/// where it is defined and where it is used, since every paragraph and run looks its style up by
/// it.
const MAX_STYLE_ID: usize = 256;
/// The most paragraphs placed type takes from one chunk of a Word document.
const MAX_PARAGRAPHS: usize = 100_000;
/// The most runs of one character formatting placed type takes from one chunk of a Word document.
const MAX_RUNS: usize = 100_000;
/// The most text boxes placed type takes from one chunk of a Word document, blank ones included.
const MAX_BOXES: usize = 10_000;

/// WordprocessingML's namespaces: Transitional, then Strict.
const W: [&str; 2] = ["http://schemas.openxmlformats.org/wordprocessingml/2006/main", "http://purl.oclc.org/ooxml/wordprocessingml/main"];
/// The names of what is read: a `Requires` is parsed to whether its namespaces are read.
const DOCX_NS: Canonical<'static> = Canonical { attr_value: Some(&alternate::requires), ..Canonical::new(&NAMESPACES) };
/// The namespaces read: WordprocessingML's, and those of the drawings in it, each Transitional,
/// then Strict, and that of its extended symbols.
const NAMESPACES: [(&str, &str); 13] = [
    ("w", W[0]),
    ("w", W[1]),
    ("wp", "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"),
    ("wp", "http://purl.oclc.org/ooxml/drawingml/wordprocessingDrawing"),
    ("a", "http://schemas.openxmlformats.org/drawingml/2006/main"),
    ("a", "http://purl.oclc.org/ooxml/drawingml/main"),
    ("pic", "http://schemas.openxmlformats.org/drawingml/2006/picture"),
    ("pic", "http://purl.oclc.org/ooxml/drawingml/picture"),
    ("r", "http://schemas.openxmlformats.org/officeDocument/2006/relationships"),
    ("r", "http://purl.oclc.org/ooxml/officeDocument/relationships"),
    ("mc", "http://schemas.openxmlformats.org/markup-compatibility/2006"),
    ("v", "urn:schemas-microsoft-com:vml"),
    ("w16se", "http://schemas.microsoft.com/office/word/2015/wordml/symex"),
];

/// Is `file`, named `name`, a Word document: a ZIP archive named `.docx`, or one that holds
/// `word/document.xml`? One with more files than one chunk may have isn't known as one by its files when there
/// isn't the memory for their list: another format's reader may take it. An error when a read fails.
pub fn is_docx(name: &str, file: FileSource<'_>) -> std::result::Result<bool, SourceError> {
    if !zip::is_zip(file.head()) {
        return Ok(false);
    }
    if DOCX_EXTS.contains(&extension(name).as_str()) {
        return Ok(true);
    }
    let failed = Failed::default();
    let found = files::archive(file, MAX_FILES..=max_files(file), &failed).is_ok_and(|z| z.contains("word/document.xml"));
    match failed.check() {
        Err(SourceError::Memory) => Ok(false),
        read => read.map(|()| found),
    }
}

/// The most files that the package `file` may hold.
fn max_files(file: FileSource<'_>) -> usize {
    files::chunks(file).count(MAX_FILES)
}

/// The text of the Word document `file` (a ZIP package) with its character and paragraph formatting
/// and its pictures, and warnings about what it changed. For a file on disk, the list of parts
/// and the parts needed for import are read on demand.
pub fn import(file: FileSource<'_>, readers: Readers, cmd: &str) -> Result<(Story, Vec<String>)> {
    import_within(file, pictures::Limits::of(files::chunks(file)), readers, cmd)
}

/// [`import`], with its pictures within `allowed`.
fn import_within(file: FileSource<'_>, allowed: pictures::Limits, readers: Readers, cmd: &str) -> Result<(Story, Vec<String>)> {
    let failed = Failed::default();
    let most = max_files(file);
    let read = limits::reading_package(file.len(), || {
        let zip = files::archive(file, MAX_FILES..=most, &failed).map_err(|e| match e {
            ReadError::TooManyFiles => too_many_files(cmd, most),
            e => package_error(cmd, e),
        })?;
        import_package(zip, allowed, readers, cmd)
    });
    failed.check()?;
    read
}

/// [`import_within`] of the package `zip`.
fn import_package(zip: Archive<'_>, allowed: pictures::Limits, readers: Readers, cmd: &str) -> Result<(Story, Vec<String>)> {
    let main = relationship(&zip, "", "officeDocument", cmd)?.unwrap_or_else(|| "word/document.xml".into());
    let Some(xml) = part(&zip, &main, cmd)? else { return Err(bad(cmd, "not a Word document: its package has no main document part")) };
    let doc = parse(&xml, &main, cmd)?;
    if local(&doc) != Some("document") {
        return Err(bad(cmd, "not a Word document: its main part is not a WordprocessingML document"));
    }
    let folder = main.rfind('/').and_then(|i| main.get(..=i)).unwrap_or_default();
    let (notes, headers);
    // The theme and the numbering part, whose drawings the reader refers to.
    let (mut theme_doc, mut numbering_doc) = (None, None);
    let mut r = Reader { pictures: pictures::Drawings::new(&zip, &main, allowed, readers, cmd)?, ..Reader::default() };
    // What is left out because the package lacks a part that a relationship names.
    let mut missing = vec![];
    let mut named = |kind: &str, default: &str, what: &str| -> Result<String> {
        let Some(name) = relationship(&zip, &main, kind, cmd)? else { return Ok(format!("{folder}{default}")) };
        if !zip.contains(&name) {
            // The name is kept as short as a font's.
            missing.push(format!("the Word document's {what} were left out: its package has no `{}`", font_name(&name)));
        }
        Ok(name)
    };
    let theme = named("theme", "theme/theme1.xml", "theme fonts")?;
    let mut theme_drawings = None;
    if let Some(xml) = part(&zip, &theme, cmd)? {
        let doc = &*theme_doc.insert(parse(&xml, &theme, cmd)?);
        r.theme_fonts(doc);
        theme_drawings = Some(doc);
    }
    r.symbols = symbols::Symbols::new(&zip, &main, cmd);
    // Read before the styles, which name its lists. A document whose numbering part can't be read
    // is placed without its lists.
    let lists = "list numbers, bullets and list indents";
    let numbering = named("numbering", "numbering.xml", lists)?;
    let (mut numbering_drawings, mut unread) = (None, None);
    match part(&zip, &numbering, cmd).and_then(|xml| xml.map(|xml| parse(&xml, &numbering, cmd)).transpose()) {
        Ok(Some(doc)) => {
            let doc = &*numbering_doc.insert(doc);
            r.numbering(doc);
            numbering_drawings = Some(doc);
        }
        Ok(None) => {}
        Err(e) => unread = Some(format!("the Word document's {lists} were left out: {}", reason(e))),
    }
    let styles = named("styles", "styles.xml", "styles")?;
    if let Some(xml) = part(&zip, &styles, cmd)? {
        r.styles(&parse(&xml, &styles, cmd)?);
    }
    let mut headers_placed = false;
    let body = child(&doc, "body");
    let mut room = Room::after(&zip, &main, limits::unpack(MAX_PART));
    // The styles tell which references are in hidden text. The text's pictures, which can tell which
    // text boxes are placed, share their limits with those of the theme and the picture bullets.
    let alone = !theme_drawings.into_iter().chain(numbering_drawings).any(pictures::shown_in_other_parts);
    notes = notes::read(&zip, &main, body.map(|body| r.refers(body, alone)).unwrap_or_default(), &mut room, cmd);
    // The settings are read for the notes only when there are some to place.
    let noted = notes.iter().flatten().any(|part| part.is_ok());
    let note_numbers = if noted { numbers::read(&zip, &main, &doc, &mut room, cmd) } else { numbers::Numbering::default() };
    headers = headers::read(&zip, (&main, &doc), &r.pictures, &mut room, cmd);
    let background = background::warning(&zip, (&main, &doc), &mut room, cmd);
    // The pictures of the theme and the picture bullets take what the text leaves.
    if let Some(doc) = theme_drawings {
        r.pictures.theme(doc, &theme, &mut room, cmd);
    }
    if let Some(doc) = numbering_drawings {
        r.pictures.bullets(doc, &numbering, &mut room, cmd);
    }
    if let Some(body) = body {
        r.notes = notes::Notes::new(&notes);
        r.notes.numbering = note_numbers;
        r.pictures.define(body);
        r.read_story(body);
        r.text_boxes();
        r.place_notes(cmd);
        headers_placed = r.place_headers(&headers, cmd);
    }
    // Pictures aren't read after Cancel.
    vectorcraft_doc::cancel::check()?;
    let boxes = r.boxes_placed.then(|| "the Word document's text boxes were placed after its text".to_string());
    let after = r.notes.warnings().into_iter().chain(headers.warnings(headers_placed));
    let changed = r.lists.warnings("Word document").into_iter().chain(boxes).chain(after).chain(r.pictures.warnings());
    let warnings = missing.into_iter().chain(unread).chain(changed).chain(r.symbols.warnings()).chain(background).collect();
    Ok((r.finish(cmd)?, warnings))
}

/// Why a part can't be read.
fn reason(e: EngineError) -> String {
    if let EngineError::BadParams { msg, .. } = e { msg } else { e.to_string() }
}

/// The error for a package with more than `most` files.
fn too_many_files(cmd: &str, most: usize) -> EngineError {
    bad(cmd, format!("the Word document's package has more than {most} files"))
}

/// The error for a package (or a part of it) the ZIP reader can't read.
fn package_error(cmd: &str, e: ReadError) -> EngineError {
    bad(
        cmd,
        match e {
            ReadError::NotZip => "not a Word document: it isn't a ZIP package".to_string(),
            ReadError::TooManyFiles => "the Word document's package has too many files".to_string(),
            ReadError::Zip64 => "the Word document's package uses ZIP64 records, which VectorCraft doesn't read".to_string(),
            ReadError::Encrypted(name) => format!("`{name}` in the Word document is encrypted"),
            ReadError::Method(name, m) => format!("`{name}` in the Word document uses compression method {m}, which VectorCraft doesn't read"),
            ReadError::TooLarge(name) => {
                format!("`{name}` in the Word document is too large to place (at most {} MB unpacked)", limits::unpack(MAX_PART) >> 20)
            }
            ReadError::Damaged(name) if name.is_empty() => "the Word document's package is damaged".to_string(),
            ReadError::Damaged(name) => format!("the Word document's package is damaged: `{name}` can't be read"),
        },
    )
}

/// The part `name` of the package as text (UTF-8, or UTF-16 with a byte-order mark); None: the
/// package has no such part.
fn part(zip: &Archive, name: &str, cmd: &str) -> Result<Option<String>> {
    unpacked_to(zip, name, tree_room(zip, name)?.max(MAX_PART), cmd)
}

/// The size the package gives the part `name`, at most what a part may unpack to. An error when the
/// part is read for more than [`MAX_PART`] bytes and the memory for them and their text isn't free.
fn tree_room(zip: &Archive, name: &str) -> Result<usize> {
    let (size, most) = (zip.size(name).unwrap_or_default(), limits::unpack(MAX_PART));
    if size > MAX_PART && size <= most {
        need_memory((size as u64).saturating_mul(text::COPIES))?;
    }
    Ok(size.min(most))
}

/// The text of the part `name`, unpacked to at most `size` bytes: one that unpacks to more is damaged,
/// or too large when a part may not have more.
fn unpacked_to(zip: &Archive, name: &str, size: usize, cmd: &str) -> Result<Option<String>> {
    let bytes = zip.read(name, size).map_err(|e| match e {
        ReadError::TooLarge(name) if size < limits::unpack(MAX_PART) => ReadError::Damaged(name),
        e => e,
    });
    text_of(bytes, name, cmd)
}

/// [`part`], unpacked no further than the size the package gives it: one that unpacks to more is
/// damaged.
fn sized_part(zip: &Archive, name: &str, cmd: &str) -> Result<Option<String>> {
    unpacked_to(zip, name, tree_room(zip, name)?, cmd)
}

/// The text of the part `name`, whose bytes the package gives as `read`.
fn text_of(read: std::result::Result<Option<Vec<u8>>, ReadError>, name: &str, cmd: &str) -> Result<Option<String>> {
    let Some(bytes) = read.map_err(|e| package_error(cmd, e))? else { return Ok(None) };
    let utf16 = |rest: &[u8], le: bool| -> String {
        let units = rest.as_chunks::<2>().0.iter().map(|&c| if le { u16::from_le_bytes(c) } else { u16::from_be_bytes(c) });
        char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
    };
    let text = match &bytes[..] {
        [0xEF, 0xBB, 0xBF, rest @ ..] => std::str::from_utf8(rest).map(str::to_string),
        [0xFF, 0xFE, rest @ ..] => Ok(utf16(rest, true)),
        [0xFE, 0xFF, rest @ ..] => Ok(utf16(rest, false)),
        _ => std::str::from_utf8(&bytes).map(str::to_string),
    };
    let text = text.map_err(|_| bad(cmd, format!("`{name}` in the Word document is not UTF-8 or UTF-16 text")))?;
    limits::unpacked(name, bytes.len());
    Ok(Some(text))
}

/// What the settings part (§17.15.1.78) says of how the document's pages look and its notes are
/// numbered.
#[derive(Clone, Copy, Default)]
struct Settings {
    /// Even pages have headers and footers of their own (`w:evenAndOddHeaders`, §17.10.1).
    even_and_odd: bool,
    /// The pages show the document's background (`w:displayBackgroundShape`, §17.15.1.25).
    background: bool,
    /// How the footnotes and the endnotes are numbered (`w:footnotePr`, §17.11.12, and `w:endnotePr`,
    /// §17.11.4).
    notes: [numbers::Properties; 2],
}

/// How much the parts that hold a document's text can unpack to together.
struct Room {
    /// The bytes for all of them, and the ones left.
    most: usize,
    left: usize,
    /// The bytes left of [`MAX_PART`] by the parts that fit in them, which are all there are once there isn't
    /// the memory for more ([`Self::keep_to_one_chunk`]).
    first: usize,
    /// The settings, or why they can't be read, once they have been asked for.
    settings: Option<std::result::Result<Settings, String>>,
}

impl Room {
    /// What the main part `main` leaves of `most` bytes.
    fn after(zip: &Archive, main: &str, most: usize) -> Self {
        let size = zip.size(main).unwrap_or_default();
        Self { most, left: most.saturating_sub(size), first: most.min(MAX_PART).saturating_sub(size), settings: None }
    }

    /// Takes `size` bytes; false when they don't fit.
    fn take(&mut self, size: usize) -> bool {
        let Some(left) = self.left.checked_sub(size) else { return false };
        self.left = left;
        self.first = self.first.checked_sub(size).unwrap_or(self.first);
        true
    }

    /// Keeps to what the parts of a package of one chunk may unpack to: there isn't the memory for more.
    fn keep_to_one_chunk(&mut self) {
        self.most = self.most.min(MAX_PART);
        self.left = self.left.min(self.first);
    }

    /// Takes the bytes of the relationships of the part `source`; false when they don't fit.
    fn take_rels(&mut self, zip: &Archive, source: &str) -> bool {
        let size = zip.work(&rels_part(source).1).unwrap_or_default();
        self.take(size)
    }

    /// The settings of the document whose main part is `main`, read the first time they are asked
    /// for. An error is why they can't be read.
    fn settings(&mut self, zip: &Archive, main: &str, cmd: &str) -> std::result::Result<Settings, String> {
        if let Some(settings) = &self.settings {
            return settings.clone();
        }
        let settings = self.read_settings(zip, main, cmd);
        self.settings = Some(settings.clone());
        settings
    }

    fn read_settings(&mut self, zip: &Archive, main: &str, cmd: &str) -> std::result::Result<Settings, String> {
        let name = match relationship(zip, main, "settings", cmd).map_err(reason)? {
            Some(name) => name,
            None => {
                let name = format!("{}settings.xml", rels_part(main).0);
                if !zip.contains(&name) {
                    return Ok(Settings::default());
                }
                name
            }
        };
        let settings = self.read(zip, &name, &["settings"], "the document's settings", cmd)?;
        let is_on = |name: &str| child(&settings, name).is_some_and(on);
        Ok(Settings {
            even_and_odd: is_on("evenAndOddHeaders"),
            background: is_on("displayBackgroundShape"),
            notes: numbers::Properties::of(Some(&settings)),
        })
    }

    /// The XML of the part `name`, which holds `what` when its root is one of the WordprocessingML
    /// elements `roots`. It takes the bytes of the part and of its relationships. An error is why the
    /// part can't be read, which is that there isn't the memory for a part past the first chunk's bytes: the
    /// document is placed without it, as without one that doesn't fit.
    fn read(&mut self, zip: &Archive, name: &str, roots: &[&str], what: &str, cmd: &str) -> std::result::Result<El, String> {
        // The name is kept as short as a font's.
        let shown = font_name(name);
        let Some(size) = zip.work(name) else { return Err(format!("its package has no `{shown}`")) };
        let size = size.saturating_add(zip.work(&rels_part(name).1).unwrap_or_default());
        // The parts read before it are kept.
        let after = self.left.checked_sub(size);
        if after.is_some_and(|left| self.most - left > MAX_PART)
            && let Err(e) = need_memory((size as u64).saturating_mul(TREE))
        {
            self.keep_to_one_chunk();
            if size > self.left {
                return Err(e.to_string());
            }
        }
        if !self.take(size) {
            return Err(format!("with the parts before it, `{shown}` unpacks to more than {} MB", self.most >> 20));
        }
        let read = sized_part(zip, name, cmd).and_then(|xml| parse(&xml.unwrap_or_default(), name, cmd));
        let doc = read.map_err(|e| {
            let why = reason(e);
            if why == SourceError::Memory.to_string() {
                self.keep_to_one_chunk();
            }
            why
        })?;
        if !local(&doc).is_some_and(|root| roots.contains(&root)) {
            return Err(format!("`{shown}` doesn't hold {what}"));
        }
        Ok(doc)
    }
}

/// The XML of the part `name`. The elements of one of more than [`MAX_PART`] bytes need free memory.
fn parse(xml: &str, name: &str, cmd: &str) -> Result<El> {
    let chunks = Chunks::of(xml.len() as u64, MAX_PART as u64);
    // UTF-16 text can be longer than one chunk once it is UTF-8, also in the web app, which has only one.
    if chunks.count(1) > 1 && limits::unpacked_size(name).unwrap_or(xml.len()) > MAX_PART {
        let count = |byte: u8| xml.bytes().filter(|b| *b == byte).count() as u64;
        need_memory(count(b'<').saturating_mul(TAG).saturating_add(count(b'=').saturating_mul(ATTRIBUTE)))?;
    }
    let opts = Options {
        names: Names::Canonical(&DOCX_NS),
        doctype: Doctype::Reject,
        limits: Limits {
            max_depth: MAX_NESTING,
            max_input: chunks.count(Limits::DEFAULT.max_input),
            max_nodes: chunks.count(MAX_NODES),
            max_attrs_total: chunks.count(Limits::DEFAULT.max_attrs_total),
            ..Limits::DEFAULT
        },
        ..Options::default()
    }
    .strict();
    let doc = opts.parse(xml.as_bytes()).map_err(|e| match e {
        craft_xml::Error::TooDeep(_) => bad(cmd, format!("`{name}` in the Word document nests elements more than {MAX_NESTING} deep")),
        _ => bad(cmd, format!("`{name}` in the Word document is not well-formed XML: {e}")),
    })?;
    Ok(doc)
}

/// The part that the first relationship of part `source` (`""`: the package) whose type ends in
/// `/{kind}` points to; None when the package has no relationships part for `source` or it names
/// no such part.
fn relationship(zip: &Archive, source: &str, kind: &str, cmd: &str) -> Result<Option<String>> {
    let (folder, rels) = rels_part(source);
    let Some(xml) = part(zip, &rels, cmd)? else { return Ok(None) };
    let doc = parse(&xml, &rels, cmd)?;
    let target = doc
        .elements()
        .filter(|n| n.local() == "Relationship" && n.attr("TargetMode") != Some("External"))
        .find(|n| n.attr("Type").is_some_and(|t| t.rsplit('/').next() == Some(kind)))
        .and_then(|n| n.attr("Target"));
    Ok(target.map(|t| resolve(folder, t)))
}

/// The folder of part `source` (`""` or ending in `/`), and the name of its relationships part.
fn rels_part(source: &str) -> (&str, String) {
    let (folder, file) = source.rfind('/').map_or(("", source), |i| (source.get(..=i).unwrap_or_default(), source.get(i + 1..).unwrap_or_default()));
    (folder, format!("{folder}_rels/{file}.rels"))
}

/// The part name `target` gives, relative to the folder `folder` (`""` or ending in `/`).
fn resolve(folder: &str, target: &str) -> String {
    let joined = match target.strip_prefix('/') {
        Some(absolute) => absolute.to_string(),
        None => format!("{folder}{target}"),
    };
    let mut parts: Vec<&str> = vec![];
    for segment in joined.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

/// `n`'s local name when it is a WordprocessingML element.
fn local(n: &El) -> Option<&str> {
    n.name.strip_prefix("w:")
}

/// `n`'s first WordprocessingML child element named `name`, which can be in the form taken of alternate
/// content.
fn child<'a>(n: &'a El, name: &str) -> Option<&'a El> {
    contents(n).find(|c| local(c) == Some(name))
}

/// `n`'s WordprocessingML attribute `name`.
fn attr<'a>(n: &'a El, name: &str) -> Option<&'a str> {
    n.attrs.iter().find_map(|(k, v)| k.strip_prefix("w:").filter(|&l| l == name).map(|_| v.as_str()))
}

/// An on/off property (ST_OnOff): on unless `w:val` is `false`, `0` or `off`.
fn on(n: &El) -> bool {
    !matches!(attr(n, "val"), Some("false" | "0" | "off"))
}

/// A measure `v` in units of `1 / per_pt` point: a number in those units, or a number with a unit
/// (`mm`, `cm`, `in`, `pt`, `pc`, `pi`).
fn measure(v: &str, per_pt: f64) -> Option<f64> {
    const UNITS: [(&str, f64); 6] = [("mm", 72.0 / 25.4), ("cm", 72.0 / 2.54), ("in", 72.0), ("pt", 1.0), ("pc", 12.0), ("pi", 12.0)];
    let v = v.trim();
    let n = match UNITS.iter().find_map(|(unit, pt)| v.strip_suffix(unit).map(|n| (n, pt))) {
        Some((n, pt)) => n.trim().parse::<f64>().ok()? * pt * per_pt,
        None => v.parse::<f64>().ok()?,
    };
    n.is_finite().then_some(n)
}

/// Twentieths of a point.
fn twips(n: &El, name: &str) -> Option<f64> {
    attr(n, name).and_then(|v| measure(v, 20.0))
}

/// The red, green and blue of a color written as six hexadecimal digits.
fn hex(v: &str) -> Option<[u8; 3]> {
    let v = v.trim();
    if v.len() != 6 || !v.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| v.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok());
    Some([byte(0)?, byte(2)?, byte(4)?])
}

/// Half points.
fn half_points(n: &El) -> Option<f64> {
    attr(n, "val").and_then(|v| measure(v, 2.0))
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Script {
    #[default]
    Normal,
    Super,
    Sub,
}

/// The run properties one level of the style hierarchy sets (None: it doesn't set that one).
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct RunProps {
    /// The font's number in [`Reader::fonts`].
    pub(super) font: Option<usize>,
    pub(super) half_points: Option<f64>,
    pub(super) bold: Option<bool>,
    pub(super) italic: Option<bool>,
    pub(super) caps: Option<bool>,
    pub(super) small_caps: Option<bool>,
    pub(super) strike: Option<bool>,
    dstrike: Option<bool>,
    pub(super) hidden: Option<bool>,
    pub(super) underline: Option<bool>,
    pub(super) script: Option<Script>,
    /// Raised (positive) or lowered text in half points.
    pub(super) shift: Option<f64>,
    /// Some(None): automatic (the default color).
    pub(super) color: Option<Option<[u8; 3]>>,
}

/// Character formatting.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Chars {
    font: Option<usize>,
    /// None: VectorCraft's default size.
    half_points: Option<f64>,
    bold: bool,
    italic: bool,
    caps: bool,
    small_caps: bool,
    strike: bool,
    dstrike: bool,
    hidden: bool,
    underline: bool,
    script: Script,
    shift: f64,
    color: Option<[u8; 3]>,
    /// The number of the picture that the one character with this formatting is.
    picture: Option<usize>,
    /// That picture is the marker of a list.
    marker: bool,
}

impl Chars {
    /// `p` applied over this formatting: as a style's (a toggle property turned on reverses its
    /// state, turned off leaves it) or as direct formatting (it sets each property).
    fn apply(&mut self, p: &RunProps, style: bool) {
        let toggle = |state: &mut bool, v: Option<bool>| match v {
            Some(true) if style => *state = !*state,
            Some(v) if !style => *state = v,
            _ => {}
        };
        toggle(&mut self.bold, p.bold);
        toggle(&mut self.italic, p.italic);
        toggle(&mut self.caps, p.caps);
        toggle(&mut self.small_caps, p.small_caps);
        toggle(&mut self.strike, p.strike);
        toggle(&mut self.hidden, p.hidden);
        self.font = p.font.or(self.font);
        self.half_points = p.half_points.or(self.half_points);
        self.dstrike = p.dstrike.unwrap_or(self.dstrike);
        self.underline = p.underline.unwrap_or(self.underline);
        self.script = p.script.unwrap_or(self.script);
        self.shift = p.shift.unwrap_or(self.shift);
        self.color = p.color.unwrap_or(self.color);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Align {
    #[default]
    Left,
    Center,
    Right,
    /// Justified, the last line at the start (the right of a right-to-left paragraph), with the
    /// kashida length of `lowKashida`, `mediumKashida` and `highKashida` (§17.18.44).
    Both(Kashida),
    /// Justified, the last line too.
    Distribute,
    Start,
    End,
}

/// The list one level of the style hierarchy puts a paragraph in (`w:numPr`).
#[derive(Clone, Copy, Debug, Default)]
struct NumProps {
    /// The list instance's number in [`lists::Lists`]. Some(None): no list.
    num: Option<Option<usize>>,
    /// The paragraph's level in its list, 0 to 8.
    level: Option<usize>,
}

/// The paragraph properties one level of the style hierarchy sets; lengths in twips.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ParaProps {
    align: Option<Align>,
    /// The indent at the paragraph's start (the left of a left-to-right paragraph).
    pub(super) start: Option<f64>,
    /// The indent at the paragraph's end.
    end: Option<f64>,
    pub(super) first: Option<f64>,
    before: Option<f64>,
    after: Option<f64>,
    bidi: Option<bool>,
    numbering: NumProps,
}

impl ParaProps {
    /// Only a start indent and a first-line indent.
    pub(super) fn indents(start: Option<f64>, first: Option<f64>) -> Self {
        Self { start, first, ..Self::default() }
    }
}

/// Paragraph formatting; lengths in twips.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Para {
    align: Align,
    start: f64,
    end: f64,
    first: f64,
    before: f64,
    after: f64,
    rtl: Option<bool>,
    /// The list that draws the paragraph's marker; a numbered one starts at the paragraph's number.
    list: Option<ParaList>,
    /// The paragraph starts with a marker placed as text and a tab, which goes to its start indent.
    marker_tab: bool,
    /// The paragraph's marker ends where the first line starts and a tab goes after it, so
    /// [`text::area_text`] starts the line further out by the marker's width.
    right_marker: bool,
}

impl Para {
    /// This formatting for the text after a line break in a paragraph with a list marker: without
    /// the marker, and starting at the start indent like the paragraph's other lines.
    fn after_break(self) -> Self {
        Self { first: 0.0, list: None, marker_tab: false, right_marker: false, ..self }
    }

    fn apply(&mut self, p: &ParaProps) {
        self.align = p.align.unwrap_or(self.align);
        self.start = p.start.unwrap_or(self.start);
        self.end = p.end.unwrap_or(self.end);
        self.first = p.first.unwrap_or(self.first);
        self.before = p.before.unwrap_or(self.before);
        self.after = p.after.unwrap_or(self.after);
        self.rtl = p.bidi.or(self.rtl);
    }
}

/// A style of the styles part.
#[derive(Clone)]
struct Style {
    based_on: Option<String>,
    run: RunProps,
    para: ParaProps,
}

/// Where a story (the main text, a text box, a note, a header or a footer) starts in what a
/// [`Reader`] has read.
#[derive(Clone, Copy, Default)]
struct StoryStart {
    /// The bytes of text and the ended paragraphs before it.
    len: usize,
    paras: usize,
    /// The paragraph before it, whose break is not yet written.
    pending: Option<(Para, Chars)>,
}

/// What a [`Reader`] has read and dropped again: the blank ends of stories. It counts towards the
/// limits as what is kept does.
#[derive(Default)]
struct Dropped {
    /// The bytes of text.
    len: usize,
    /// The ended paragraphs.
    paras: usize,
    /// The runs of one character formatting.
    runs: usize,
    /// The formatting of the last paragraph mark dropped with no text before it. `runs` counts its
    /// run, in which the next text can go on.
    mark: Option<Chars>,
}

#[derive(Default)]
struct Reader<'a> {
    /// The theme's major and minor Latin fonts.
    theme: [Option<String>; 2],
    fonts: Vec<String>,
    font_numbers: HashMap<String, usize>,
    styles: HashMap<String, Style>,
    lists: lists::Lists,
    pictures: pictures::Drawings<'a>,
    notes: notes::Notes<'a>,
    symbols: symbols::Symbols<'a>,
    default_run: RunProps,
    default_para: ParaProps,
    /// The default paragraph style's id.
    default_style: Option<String>,
    /// The default character style's id.
    default_char_style: Option<String>,
    /// The paragraph being read: its formatting, and its run formatting before character styles
    /// and direct formatting.
    para: Para,
    base: Chars,
    /// The properties of the run, or of the form of what is in one, being read, which can be in a form.
    run_rpr: Option<&'a El>,
    /// Its mark's formatting, which its list marker takes.
    mark: Chars,
    /// Its list instance and level, until its marker is placed.
    numbered: Option<(usize, usize)>,
    /// Its marker has been placed.
    marked: bool,
    /// How many tables the paragraph is in.
    tables: usize,
    /// A paragraph that has ended (its formatting and its mark's): its break goes before the
    /// next text.
    pending: Option<(Para, Chars)>,
    /// A paragraph that goes on in the next one, since its mark is hidden or deleted.
    joined: Option<(Para, Chars)>,
    /// The last cell's paragraph, which its row's break ends.
    cell_end: Option<(Para, Chars)>,
    /// A cell just ended: a tab goes before the next character of its row.
    cell_tab: bool,
    /// The complex fields of the story.
    fields: fields::Fields<'a>,
    /// The text, in runs of one character formatting; paragraphs end with `\n`.
    spans: Vec<(String, Chars)>,
    /// The bytes of text in `spans`.
    len: usize,
    /// The formatting of each paragraph that has ended.
    paras: Vec<Para>,
    /// What is no longer in `spans` and `paras`.
    dropped: Dropped,
    /// The story being read.
    story: StoryStart,
    /// The text boxes found in the story being read, in the order of their anchors.
    boxes: Vec<&'a El>,
    /// How many text boxes have been found.
    box_count: usize,
    /// A text box with text or a picture has been placed.
    boxes_placed: bool,
    /// Past [`MAX_PARAGRAPHS`], [`MAX_RUNS`], [`MAX_BOXES`] or [`text::MAX_TEXT`].
    full: bool,
}

impl<'a> Reader<'a> {
    /// The major and minor fonts of a theme part's font scheme.
    fn theme_fonts(&mut self, doc: &El) {
        for (slot, scheme) in self.theme.iter_mut().zip(["majorFont", "minorFont"]) {
            *slot = std::iter::once(doc)
                .chain(doc.descendants())
                .find(|n| n.local() == scheme)
                .and_then(|n| n.elements().find(|c| c.local() == "latin"))
                .and_then(|n| n.attr("typeface"))
                .map(font_name)
                .filter(|f| !f.is_empty());
        }
    }

    /// The document defaults and the styles of the styles part.
    fn styles(&mut self, doc: &El) {
        for n in doc.elements() {
            match local(n) {
                Some("docDefaults") => {
                    let props = |outer: &str, inner: &str| child(n, outer).and_then(|d| child(d, inner));
                    if let Some(rpr) = props("rPrDefault", "rPr") {
                        self.default_run = self.run_props(rpr);
                    }
                    if let Some(ppr) = props("pPrDefault", "pPr") {
                        self.default_para = self.para_props(ppr, None);
                    }
                }
                Some("style") if self.styles.len() < MAX_STYLES => {
                    let Some(id) = attr(n, "styleId").filter(|id| id.len() <= MAX_STYLE_ID) else { continue };
                    let default = match attr(n, "type") {
                        Some("paragraph") => Some(&mut self.default_style),
                        Some("character") => Some(&mut self.default_char_style),
                        _ => None,
                    };
                    if let Some(default) = default.filter(|_| attr(n, "default").is_some_and(|v| matches!(v, "1" | "true" | "on"))) {
                        default.get_or_insert_with(|| id.to_string());
                    }
                    let run = child(n, "rPr").map(|r| self.run_props(r)).unwrap_or_default();
                    let para = child(n, "pPr").map(|p| self.para_props(p, Some(id))).unwrap_or_default();
                    let based_on = child(n, "basedOn").and_then(|b| attr(b, "val")).filter(|v| v.len() <= MAX_STYLE_ID).map(str::to_string);
                    self.styles.entry(id.to_string()).or_insert(Style { based_on, run, para });
                }
                _ => {}
            }
        }
    }

    /// Style `id` and the styles it is based on, the first of the chain first.
    fn chain(&self, id: Option<&str>) -> Vec<&Style> {
        let mut ids: Vec<&str> = vec![];
        let mut chain = vec![];
        let mut next = id;
        while let Some(id) = next {
            if ids.contains(&id) || ids.len() >= MAX_BASED_ON {
                break;
            }
            let Some(style) = self.styles.get(id) else { break };
            ids.push(id);
            chain.push(style);
            next = style.based_on.as_deref();
        }
        chain.reverse();
        chain
    }

    /// The number of the font a `w:rFonts` element names.
    fn font(&mut self, n: &El) -> Option<usize> {
        let theme = |v: &str| self.theme.get(usize::from(v.starts_with("minor"))).and_then(Option::as_deref);
        let name = attr(n, "asciiTheme")
            .and_then(theme)
            .or_else(|| attr(n, "ascii"))
            .or_else(|| attr(n, "hAnsiTheme").and_then(theme))
            .or_else(|| attr(n, "hAnsi"))
            .map(font_name)?;
        self.font_number(name)
    }

    /// The number of the font `name`. None: it has no name, or is past [`MAX_FONTS`].
    fn font_number(&mut self, name: String) -> Option<usize> {
        if name.is_empty() {
            return None;
        }
        if let Some(&i) = self.font_numbers.get(&name) {
            return Some(i);
        }
        if self.fonts.len() >= MAX_FONTS {
            return None;
        }
        self.fonts.push(name.clone());
        self.font_numbers.insert(name, self.fonts.len() - 1);
        Some(self.fonts.len() - 1)
    }

    /// The run properties of a `w:rPr` element.
    fn run_props(&mut self, rpr: &El) -> RunProps {
        let mut p = RunProps::default();
        for n in contents(rpr) {
            match local(n) {
                Some("rFonts") => p.font = self.font(n).or(p.font),
                Some("b") => p.bold = Some(on(n)),
                Some("i") => p.italic = Some(on(n)),
                Some("caps") => p.caps = Some(on(n)),
                Some("smallCaps") => p.small_caps = Some(on(n)),
                Some("strike") => p.strike = Some(on(n)),
                Some("dstrike") => p.dstrike = Some(on(n)),
                Some("vanish") => p.hidden = Some(on(n)),
                Some("u") => p.underline = Some(attr(n, "val") != Some("none")),
                Some("vertAlign") => {
                    p.script = match attr(n, "val") {
                        Some("superscript") => Some(Script::Super),
                        Some("subscript") => Some(Script::Sub),
                        Some("baseline") => Some(Script::Normal),
                        _ => p.script,
                    }
                }
                Some("position") => p.shift = half_points(n).or(p.shift),
                Some("sz") => p.half_points = half_points(n).filter(|v| *v > 0.0).or(p.half_points),
                Some("color") => {
                    p.color = match attr(n, "val") {
                        Some("auto") => Some(None),
                        Some(v) => hex(v).map(Some).or(p.color),
                        None => p.color,
                    }
                }
                _ => {}
            }
        }
        p
    }

    /// The paragraph properties of a `w:pPr` element (`style`: the id of the style it is in).
    fn para_props(&self, ppr: &El, style: Option<&str>) -> ParaProps {
        ParaProps { numbering: self.num_props(ppr, style), ..para_props(ppr) }
    }

    /// The paragraphs, tables and containers of them that are `n`'s children.
    fn block(&mut self, n: &'a El, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        for c in contents(n) {
            if self.full {
                return;
            }
            match local(c) {
                Some("p") => self.paragraph(c, depth),
                Some("tbl") => self.table(c, depth),
                Some("sdt") => {
                    if let Some(content) = child(c, "sdtContent") {
                        self.block(content, depth + 1);
                    }
                }
                Some("customXml" | "ins" | "moveTo") => self.block(c, depth + 1),
                _ => {}
            }
        }
    }

    /// A table: each row a paragraph, its cells separated by tabs.
    fn table(&mut self, tbl: &'a El, depth: usize) {
        let rows = merged::word_rows(tbl, depth);
        // A paragraph with a hidden or deleted mark doesn't go on in a table with cells.
        if rows.iter().flatten().any(|content| content.is_cell()) {
            let joined = self.joined.take();
            if self.in_line() {
                self.pending = self.pending.or(joined);
            }
        }
        let blank = self.default_paragraph();
        self.rows(rows, blank, depth, |r, cell| r.block(cell, depth + 1));
    }

    /// The formatting of an empty paragraph in the default paragraph style, and of its mark.
    fn default_paragraph(&self) -> (Para, Chars) {
        let (mut para, mut mark) = (Para::default(), Chars::default());
        para.apply(&self.default_para);
        mark.apply(&self.default_run, true);
        for s in self.chain(self.default_style.as_deref()) {
            para.apply(&s.para);
            mark.apply(&s.run, true);
        }
        (para, mark)
    }

    /// The rows of a table at `depth`, each a paragraph whose cells, which `read` reads, are separated by
    /// tabs. A covered cell takes the formatting of the cell before it in its row, and `blank` has that of
    /// the first one.
    fn rows<'e>(&mut self, rows: merged::Rows<'e>, blank: (Para, Chars), depth: usize, read: impl Fn(&mut Self, &'e El)) {
        use merged::Content;
        for row in rows {
            let has_cells = row.iter().any(|content| content.is_cell());
            for content in row {
                if self.full {
                    return;
                }
                self.left_out(content, depth);
                if !content.is_cell() {
                    continue;
                }
                self.flush();
                self.tables += 1;
                match content {
                    Content::Placed(cell) => read(self, cell),
                    _ => {
                        // No line is drawn along the tab to a blank cell.
                        let (para, mark) = self.cell_end.unwrap_or(blank);
                        self.pending = Some((para, Chars { underline: false, strike: false, dstrike: false, ..mark }));
                    }
                }
                // The cell's last paragraph goes on in the next cell, after a tab, whether or not
                // its mark is hidden.
                let joined = self.joined.take();
                if joined.is_some() {
                    self.flush();
                    self.marker(None);
                }
                self.tables -= 1;
                let end = self.pending.take().or(joined);
                if self.cell_tab
                    && let Some((_, mark)) = end
                {
                    self.push('\t', mark);
                }
                self.cell_end = end.or(self.cell_end);
                self.cell_tab = true;
            }
            if has_cells {
                self.cell_tab = false;
                self.pending = self.cell_end.take();
            }
        }
    }

    /// A paragraph.
    fn paragraph(&mut self, p: &'a El, depth: usize) {
        self.flush();
        let joined = self.joined.take().is_some();
        let ppr = child(p, "pPr");
        let style = ppr
            .and_then(|n| child(n, "pStyle"))
            .and_then(|n| attr(n, "val"))
            .filter(|v| v.len() <= MAX_STYLE_ID)
            .map(str::to_string)
            .or_else(|| self.default_style.clone());
        let mut base = Chars::default();
        base.apply(&self.default_run, true);
        let mut levels = vec![self.default_para];
        for s in self.chain(style.as_deref()) {
            levels.push(s.para);
            base.apply(&s.run, true);
        }
        levels.extend(ppr.map(|n| self.para_props(n, None)));
        // The list's level formats the paragraph before the level of the hierarchy that puts the
        // paragraph in the list does. `w:numId` and `w:ilvl` are inherited apart (§17.7.2): a
        // paragraph that names only another list keeps its style's level, or is at that list's first
        // level when the list doesn't have the style's.
        let (mut num, mut list_level, mut set_by) = (None, 0, None);
        for (i, props) in levels.iter().enumerate() {
            let NumProps { num: n, level } = props.numbering;
            if n.is_some() || level.is_some() {
                num = n.unwrap_or(num);
                let missing = num.is_some_and(|n| self.lists.para(n, list_level).is_none());
                list_level = level.unwrap_or(if missing { 0 } else { list_level });
                set_by = Some(i);
            }
        }
        let mut para = Para::default();
        for (i, props) in levels.iter().enumerate() {
            // A table row has one paragraph for all its cells, which no cell's list indents.
            if set_by == Some(i)
                && self.tables == 0
                && let Some(p) = num.and_then(|n| self.lists.para(n, list_level))
            {
                para.apply(p);
            }
            para.apply(props);
        }
        // The paragraph mark's run properties are direct formatting over the paragraph style's.
        let mut mark = base;
        if let Some(rpr) = ppr.and_then(|n| child(n, "rPr")) {
            let props = self.run_props(rpr);
            mark.apply(&props, false);
            // A paragraph whose mark was deleted or moved away with Track Changes goes on in the
            // next one, as one whose mark is hidden does.
            mark.hidden |= contents(rpr).any(|c| matches!(local(c), Some("del" | "moveFrom")));
        }
        // Text that goes on after a hidden paragraph mark keeps the marker its line starts with, or
        // none after a line break, and the indents that go with it.
        if self.marked && joined {
            let line = self.para;
            (para.list, para.marker_tab, para.rtl) = (line.list, line.marker_tab, line.rtl.or(para.rtl));
            (para.start, para.end, para.first, para.right_marker) = (line.start, line.end, line.first, line.right_marker);
            self.numbered = None;
        } else {
            self.numbered = num.map(|n| (n, list_level));
            self.marked = false;
        }
        (self.para, self.base, self.mark) = (para, base, mark);
        self.inline(p, depth + 1);
        // A line break at the paragraph's end is written before the paragraph ends, and a hidden
        // paragraph mark joins the paragraph to the next.
        if !mark.hidden {
            self.flush();
            self.marker(None);
            self.pending = Some((self.para, mark));
        } else {
            self.joined = Some((self.para, mark));
        }
        if let Some(ppr) = ppr {
            self.notes.numbering.end_paragraph(ppr);
        }
    }

    /// Has the paragraph or cell being written got text on its line?
    fn in_line(&self) -> bool {
        !self.cell_tab && self.spans.last().is_some_and(|(s, _)| !s.ends_with('\n'))
    }

    /// The first character of the line being written and its font's number; None before its text.
    fn line_start(&self) -> Option<(char, Option<usize>)> {
        let mut start = None;
        for (s, chars) in self.spans.iter().rev() {
            let line = s.rsplit('\n').next().unwrap_or_default();
            start = line.chars().next().map(|c| (c, chars.font)).or(start);
            if line.len() < s.len() {
                break;
            }
        }
        start
    }

    /// Is font number `font` a symbol font that lists know?
    fn symbol_font(&self, font: usize) -> bool {
        self.fonts.get(font).is_some_and(|f| lists::symbol_font(f).is_some())
    }

    /// Places the marker of the paragraph being read, if it is in a list and its marker isn't
    /// placed yet, before its first character, which `first` gives with its font's number (None: at
    /// the end of a paragraph without text). A marker that would be text in the middle of a line, after
    /// a hidden paragraph mark, is left out.
    fn marker(&mut self, first: Option<(char, Option<usize>)>) {
        let Some((num, level)) = self.numbered.take() else { return };
        let Some(mut m) = self.lists.marker(num, level, self.mark.font, &self.fonts) else { return };
        let in_table = self.tables > 0;
        self.marked = true;
        let mut picture = None;
        if let Some((bullet, characters)) = m.picture {
            if self.in_line() || (first.is_none() && !in_table) {
                // The marker isn't placed, and no list draws one like it.
                m.list = None;
            } else {
                picture = self.pictures.bullet(bullet, characters);
            }
            if picture.is_some() {
                // How wide a picture is isn't known here, so its marker starts where the first line
                // does, whichever side of that its level puts it on.
                (m.list, m.right) = (None, false);
                m.text = std::iter::repeat_n(INLINE_CHAR, characters).collect();
            }
        }
        if m.text.is_empty() {
            // The tab after a blank marker takes the first line's text to the start indent.
            if !in_table && m.suffix == "\t" {
                self.para.first = self.para.first.max(0.0);
            }
            return;
        }
        // A paragraph with a marker is left to right unless it says otherwise, whatever script its
        // text starts in, so that its marker is on that side.
        let direction = self.para.rtl.or(Some(false));
        // A list draws its number in the font of the line's first character, which is in the paragraph
        // before after a hidden paragraph mark. A symbol font has other characters in place of digits
        // and letters, so the number is text, unless it is in that font anyway.
        let own = m.run.font.or(self.mark.font);
        let mut symbol = || self.line_start().or(first).is_some_and(|(c, font)| !self.same_font(font, own) && self.in_symbol_font(c, font));
        let list = m.list.filter(|l| !in_table && (l.number.is_none() || !symbol()));
        if list.is_some() {
            // A list draws no marker in a line without text.
            if self.line_start().or(first).is_some() {
                self.lists.tell(m.changed);
            }
            self.para.rtl = direction;
            self.para.list = list;
            self.para.right_marker = m.right;
            return;
        }
        if self.in_line() {
            // The line has no marker to hang before the start indent.
            if !in_table {
                self.para.first = self.para.first.max(0.0);
            }
            return;
        }
        if !in_table {
            if first.is_none() {
                return;
            }
            self.para.rtl = direction;
        }
        let rtl = self.para.rtl == Some(true);
        // In right-aligned type a tab would leave the marker at the left edge, away from its text,
        // and in a right-to-left paragraph its width would follow the length of the text.
        let spaced = in_table || rtl || matches!(self.para.align, Align::Right | Align::End);
        if !in_table {
            self.para.marker_tab = m.suffix == "\t" && !spaced;
            self.para.right_marker = m.right && self.para.marker_tab;
            // Only a list's first line hangs at the right of a right-to-left paragraph.
            if rtl {
                self.para.first = self.para.first.max(0.0);
            }
        }
        if picture.is_none() {
            self.lists.tell(m.changed);
        }
        let mut chars = self.mark;
        if m.not_in_mark_font {
            chars.font = self.base.font.filter(|&f| !self.symbol_font(f));
        }
        chars.apply(&m.run, false);
        // The marker isn't underlined or hidden like the paragraph's mark.
        (chars.underline, chars.hidden) = (m.run.underline.unwrap_or_default(), false);
        if std::mem::take(&mut self.cell_tab) {
            self.push('\t', chars);
        }
        let suffix = match m.suffix {
            _ if first.is_none() => "",
            "\t" if spaced => " ",
            s => s,
        };
        for c in m.text.chars() {
            self.push(c, Chars { picture, marker: picture.is_some(), ..chars });
        }
        for c in suffix.chars() {
            self.push(c, chars);
        }
    }

    /// The runs of a paragraph, and the containers of runs in it.
    fn inline(&mut self, n: &'a El, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        for c in contents(n) {
            match local(c) {
                Some("r") => self.run(c),
                Some("hyperlink" | "ins" | "moveTo" | "smartTag" | "customXml" | "fldSimple" | "dir" | "bdo") => self.inline(c, depth + 1),
                Some("sdt") => {
                    if let Some(content) = child(c, "sdtContent") {
                        self.inline(content, depth + 1);
                    }
                }
                _ => {}
            }
        }
    }

    /// A run.
    fn run(&mut self, r: &'a El) {
        self.run_rpr = child(r, "rPr");
        let chars = self.run_chars(self.run_rpr);
        self.run_content(r, chars);
    }

    /// The formatting of a run of the paragraph with the properties `rpr`.
    fn run_chars(&mut self, rpr: Option<&El>) -> Chars {
        let mut chars = self.base;
        let style = rpr
            .and_then(|n| contents(n).find(|c| local(c) == Some("rStyle")))
            .and_then(|n| attr(n, "val"))
            .filter(|v| v.len() <= MAX_STYLE_ID)
            .or(self.default_char_style.as_deref());
        for s in self.chain(style) {
            chars.apply(&s.run, true);
        }
        if let Some(n) = rpr {
            let props = self.run_props(n);
            chars.apply(&props, false);
        }
        chars
    }

    /// What `r`, a run in formatting `chars` or a form of what is in one, holds.
    fn run_content(&mut self, r: &'a El, chars: Chars) -> Held {
        let mut held = Held::Nothing;
        for c in r.elements() {
            let mut read = Held::Read;
            // Nothing is placed past a limit, so no other form is tried either.
            if self.full {
                return read;
            }
            match local(c) {
                Some("t") if !c.text().is_empty() => {
                    // A line end in the XML is a space: only `w:br` and `w:cr` break the line.
                    for ch in c.text().chars() {
                        self.put(if matches!(ch, '\n' | '\r') { ' ' } else { ch }, chars);
                    }
                }
                Some("tab" | "ptab") => self.put('\t', chars),
                Some("noBreakHyphen") => self.put('\u{2011}', chars),
                Some("softHyphen") => self.put('\u{AD}', chars),
                Some("sym") => read = self.symbol(c, chars),
                None if c.name == "w16se:symEx" => read = self.symbol(c, chars),
                None if c.name == "mc:AlternateContent" => read = self.alternate(c, chars),
                Some("br") if matches!(attr(c, "type"), None | Some("textWrapping")) => self.line_break(chars),
                Some("cr") => self.line_break(chars),
                Some("fldChar") => self.fields.read(c, false),
                Some("footnoteReference" | "endnoteReference" | "footnoteRef" | "endnoteRef") if !self.skipped(&chars) => {
                    for ch in self.notes.number(c).unwrap_or_default().chars() {
                        self.put(ch, chars);
                    }
                }
                // A hidden picture's file isn't read.
                Some("drawing" | "pict" | "object") if !self.skipped(&chars) => {
                    let found = self.pictures.read(c);
                    read = self.found(found, chars);
                }
                _ if self.skipped(&chars) => {}
                _ => read = Held::Nothing,
            }
            held = held.max(read);
        }
        held
    }

    /// The pictures and text boxes `found` in a drawing of a run in formatting `chars`.
    fn found(&mut self, found: pictures::Found<'a>, chars: Chars) -> Held {
        let held = if found.unread() { Held::Unread } else { Held::Read };
        for picture in found.pictures {
            self.put(INLINE_CHAR, Chars { picture: Some(picture), ..chars });
        }
        self.box_count += found.boxes.len();
        self.full |= past(self.box_count, MAX_BOXES);
        self.boxes.extend(found.boxes);
        held
    }

    /// Ends the story being read and reads the text boxes found in it, each followed by the ones
    /// anchored in its own text.
    fn text_boxes(&mut self) {
        if self.boxes.is_empty() {
            return;
        }
        self.end_story();
        self.notes.numbering.in_boxes = true;
        // The next text box is the last one.
        let mut boxes: Vec<&'a El> = self.boxes.drain(..).rev().collect();
        while !self.full
            && let Some(content) = boxes.pop()
        {
            match content.name.as_str() {
                "a:txBody" => self.shape_text(content),
                "a:tbl" => self.shape_table(content),
                _ => self.read_story(content),
            }
            self.boxes_placed |= self.end_story();
            boxes.extend(self.boxes.drain(..).rev());
        }
    }

    /// Ends the story being read: no field is open in the next one, the blank paragraphs at its end are
    /// dropped, and the next story starts a paragraph. Does the story have text or a picture?
    fn end_story(&mut self) -> bool {
        // Past a limit nothing is placed, and `len` counts text that isn't in `spans`.
        if self.full {
            return false;
        }
        self.fields = fields::Fields::default();
        // The paragraph a hidden mark ends doesn't go on in the next story.
        let joined = self.joined.take().map(|(_, mark)| (self.para, mark));
        let last = self.pending.take().or(joined);
        let from = self.story;
        // The first of the breaks after the story's last text: its place, its formatting, and the
        // number of breaks from it on.
        let mut cut: Option<(usize, Chars, usize)> = None;
        let (mut breaks, mut blank, mut end) = (0, true, self.len);
        'story: for (s, chars) in self.spans.iter().rev() {
            for c in s.chars().rev() {
                if end <= from.len {
                    break 'story;
                }
                end -= c.len_utf8();
                if c == '\n' {
                    breaks += 1;
                    cut = Some((end, *chars, breaks));
                } else if !c.is_whitespace() {
                    blank = false;
                    break 'story;
                }
            }
        }
        if blank {
            // Nothing of the story is kept.
            if from.pending.is_none() {
                // No text is before the story, so no paragraph break is written again before the
                // next text. The story's last paragraph and its break count here, and so do its first
                // run and the break's, unless the break goes on in the run before it.
                let run = self.spans.last().map(|(_, chars)| *chars).or(self.dropped.mark);
                self.dropped.runs += usize::from(!self.spans.is_empty());
                if let Some((_, mark)) = last {
                    self.dropped.paras += 1;
                    self.dropped.len += 1;
                    self.dropped.runs += usize::from(run != Some(mark));
                    self.dropped.mark = Some(mark);
                }
            }
            self.keep(from.len, from.paras);
            self.full |= past(self.paras.len() + self.dropped.paras, MAX_PARAGRAPHS);
            self.pending = from.pending;
        } else if let Some((len, mark, breaks)) = cut {
            let paras = self.paras.len().saturating_sub(breaks);
            self.pending = self.paras.get(paras).map(|para| (*para, mark));
            self.keep(len, paras);
        } else {
            self.pending = Some(last.unwrap_or((self.para, self.mark)));
        }
        self.story = StoryStart { len: self.len, paras: self.paras.len(), pending: self.pending };
        !blank
    }

    /// Drops what was read after the first `len` bytes of text and the first `paras` paragraphs. It
    /// still counts towards the limits.
    fn keep(&mut self, len: usize, paras: usize) {
        self.dropped.len += self.len.saturating_sub(len);
        self.dropped.paras += self.paras.len().saturating_sub(paras);
        while self.len > len
            && let Some((s, _)) = self.spans.last_mut()
        {
            let kept = s.len().saturating_sub(self.len - len);
            self.len -= s.len() - kept;
            s.truncate(kept);
            // The run at `len` starts with the paragraph break that is written again before the next
            // text, and counts then. [`Self::end_story`] counts one that no break starts.
            if self.spans.pop_if(|(s, _)| s.is_empty()).is_some() && self.len > len {
                self.dropped.runs += 1;
            }
        }
        self.paras.truncate(paras);
    }

    /// Text is not read: hidden, or a field's instructions.
    fn skipped(&self, chars: &Chars) -> bool {
        chars.hidden || self.fields.hide_text()
    }

    /// Character `c` of the document's text in formatting `chars`.
    fn put(&mut self, c: char, chars: Chars) {
        if self.skipped(&chars) {
            return;
        }
        self.flush();
        self.marker(Some((c, chars.font)));
        if std::mem::take(&mut self.cell_tab) {
            self.push('\t', Chars { picture: None, ..chars });
        }
        self.push(c, chars);
    }

    /// A line break: the rest of the paragraph is a new paragraph in the same formatting, without
    /// the paragraph's list marker.
    fn line_break(&mut self, chars: Chars) {
        if self.skipped(&chars) {
            return;
        }
        self.flush();
        self.pending = Some((self.para, chars));
        if self.marked {
            self.para = self.para.after_break();
        }
    }

    /// Writes the break of the paragraph that has ended.
    fn flush(&mut self) {
        let Some((para, mark)) = self.pending.take() else { return };
        if past(self.paras.len() + self.dropped.paras + 1, MAX_PARAGRAPHS) {
            self.full = true;
            return;
        }
        self.paras.push(para);
        // A cell that starts with a break is still separated from the cell before it.
        if std::mem::take(&mut self.cell_tab) {
            self.push('\t', mark);
        }
        self.push('\n', mark);
    }

    /// Adds `c` to the text in formatting `chars`.
    fn push(&mut self, c: char, chars: Chars) {
        self.len += c.len_utf8();
        if past(self.len + self.dropped.len, text::MAX_TEXT) {
            self.full = true;
            return;
        }
        let runs = self.spans.len() + self.dropped.runs;
        match self.spans.last_mut() {
            Some((s, f)) if *f == chars && chars.picture.is_none() => s.push(c),
            // It goes on in the run of the dropped break before it, which is counted in `spans` now.
            None if self.dropped.mark == Some(chars) && !past(runs, MAX_RUNS) => {
                self.dropped.runs = self.dropped.runs.saturating_sub(1);
                self.spans.push((c.to_string(), chars));
            }
            _ if past(runs + 1, MAX_RUNS) => self.full = true,
            _ => self.spans.push((c.to_string(), chars)),
        }
    }

    /// The character attributes of formatting `c`.
    fn style(&self, c: &Chars) -> CharStyle {
        let mut s = CharStyle::default();
        if let Some(name) = c.font.and_then(|i| self.fonts.get(i)) {
            s.font_family.clone_from(name);
        }
        s.font_style = match (c.bold, c.italic) {
            (true, true) => "Bold Italic",
            (true, false) => "Bold",
            (false, true) => "Italic",
            (false, false) => "Regular",
        }
        .into();
        if let Some(v) = c.half_points {
            s.size = (v / 2.0).clamp(0.1, 1296.0);
        }
        s.baseline_shift = (c.shift / 2.0).clamp(-1296.0, 1296.0);
        if let Some([r, g, b]) = c.color {
            s.fill = Paint::solid(vectorcraft_color::Color::rgb8(r, g, b));
        }
        s.underline = c.underline;
        s.strikethrough = c.strike || c.dstrike;
        s.all_caps = c.caps;
        // Document Setup's proportions replace these when the type is placed.
        s.small_caps = c.small_caps.then_some(70.0);
        s.position = match c.script {
            Script::Normal => CharPosition::Normal,
            Script::Super => CharPosition::Superscript(ScriptMetrics::DEFAULT),
            Script::Sub => CharPosition::Subscript(ScriptMetrics::DEFAULT),
        };
        s
    }

    /// The text read, without blank paragraphs at its end, and each paragraph's attributes.
    fn finish(mut self, cmd: &str) -> Result<Story> {
        let too_much = || {
            bad(
                cmd,
                format!(
                    "the Word document has too much text or formatting to place as type (at most {} paragraphs, {} runs, {} text boxes and {} MB of text)",
                    limits::count(MAX_PARAGRAPHS),
                    limits::count(MAX_RUNS),
                    limits::count(MAX_BOXES),
                    limits::count(text::MAX_TEXT) >> 20
                ),
            )
        };
        if self.full {
            return Err(too_much());
        }
        let last = self.pending.take();
        // Where all of the text was blank, [`Self::end_story`] has counted its last paragraph.
        let counted = usize::from(last.is_none() && self.dropped.paras > 0);
        self.paras.push(last.map_or(self.para, |(para, _)| para));
        // [`Self::flush`] doesn't count the last paragraph, which no text follows.
        if past((self.paras.len() + self.dropped.paras).saturating_sub(counted), MAX_PARAGRAPHS) {
            return Err(too_much());
        }
        let mut all: String = self.spans.iter().map(|(s, _)| s.as_str()).collect();
        while self.paras.len() > 1
            && let Some(at) = all.rfind('\n')
            && all.get(at + 1..).is_some_and(|tail| tail.trim().is_empty())
        {
            all.truncate(at);
            self.paras.pop();
        }
        let right = lists::settle(&all, &self.spans, self.paras.iter_mut().map(|p| (&mut p.list, p.marker_tab, p.right_marker)));
        let right_markers = right.into_iter().map(|(i, text, chars)| (i, TextRun::new(text, self.style(&chars)))).collect();
        let mut pictures = std::mem::take(&mut self.pictures.found);
        let mut keep = all.len();
        let mut runs: Vec<TextRun> = vec![];
        for (s, chars) in &self.spans {
            let piece = s.get(..keep.min(s.len())).unwrap_or_default();
            keep -= piece.len();
            if piece.is_empty() {
                continue;
            }
            let style = self.style(chars);
            if let Some(picture) = chars.picture {
                runs.push(super::pictures::run(style));
                if chars.marker {
                    pictures.markers.insert(pictures.shown.len());
                }
                pictures.shown.push(picture);
                continue;
            }
            match runs.last_mut() {
                Some(r) if r.style == style && r.inline.is_none() => r.text.push_str(piece),
                _ => runs.push(TextRun::new(piece, style)),
            }
        }
        let points = |v: f64| (v / 20.0).clamp(-1296.0, 1296.0);
        let paras = self
            .paras
            .iter()
            .map(|p| {
                let rtl = p.rtl == Some(true);
                // A right-to-left list paragraph measures its left indent from the right.
                let (left, right) = if rtl && p.list.is_none() { (p.end, p.start) } else { (p.start, p.end) };
                // The layout adds the indent of the paragraph's list level to its left indent.
                let left = left - p.list.map_or(0.0, |l| 20.0 * l.level_indent());
                ParaStyle {
                    list: p.list,
                    tabs: lists::marker_stop(p.marker_tab, p.first, left).into_iter().collect(),
                    justify: match p.align {
                        Align::Left => Justify::Left,
                        Align::Center => Justify::Center,
                        Align::Right => Justify::Right,
                        Align::Both(_) if rtl => Justify::JustifyRight,
                        Align::Both(_) => Justify::JustifyLeft,
                        Align::Distribute => Justify::JustifyAll,
                        Align::Start => Justify::Auto,
                        Align::End if rtl => Justify::Left,
                        Align::End => Justify::Right,
                    },
                    left_indent: points(left),
                    right_indent: points(right),
                    first_line_indent: points(p.first),
                    space_before: points(p.before),
                    space_after: points(p.after),
                    direction: p.rtl.map(|rtl| if rtl { ParaDirection::RightToLeft } else { ParaDirection::LeftToRight }),
                    kashida: if let Align::Both(k) = p.align { k } else { Kashida::None },
                    ..ParaStyle::default()
                }
            })
            .collect();
        Ok(Story { runs, paras, right_markers, pictures, one_chunk: false })
    }
}

/// Font name `name` trimmed, and cut at the last character that ends within [`MAX_NAME`] bytes.
fn font_name(name: &str) -> String {
    let name = name.trim();
    let end = (0..=MAX_NAME.min(name.len())).rev().find(|&i| name.is_char_boundary(i)).unwrap_or_default();
    name.get(..end).unwrap_or_default().to_string()
}

/// The paragraph properties of a `w:pPr` element.
fn para_props(ppr: &El) -> ParaProps {
    let mut p = ParaProps::default();
    for n in contents(ppr) {
        match local(n) {
            Some("jc") => {
                p.align = match attr(n, "val") {
                    Some("left") => Some(Align::Left),
                    Some("center") => Some(Align::Center),
                    Some("right") => Some(Align::Right),
                    Some("both") => Some(Align::Both(Kashida::None)),
                    Some("lowKashida") => Some(Align::Both(Kashida::Short)),
                    Some("mediumKashida") => Some(Align::Both(Kashida::Medium)),
                    Some("highKashida") => Some(Align::Both(Kashida::Long)),
                    Some("distribute" | "thaiDistribute") => Some(Align::Distribute),
                    Some("start") => Some(Align::Start),
                    Some("end") => Some(Align::End),
                    _ => p.align,
                }
            }
            Some("ind") => {
                // `w:left` and `w:right` (Transitional) are the start and end indents too.
                p.start = twips(n, "start").or_else(|| twips(n, "left")).or(p.start);
                p.end = twips(n, "end").or_else(|| twips(n, "right")).or(p.end);
                // A hanging indent wins over a first-line indent.
                p.first = twips(n, "hanging").map(|v| -v).or_else(|| twips(n, "firstLine")).or(p.first);
            }
            Some("spacing") => {
                p.before = twips(n, "before").or(p.before);
                p.after = twips(n, "after").or(p.after);
            }
            Some("bidi") => p.bidi = Some(on(n)),
            _ => {}
        }
    }
    p
}

/// `n`'s children named `name`, and those inside content controls and custom XML among them.
fn items<'a>(n: &'a El, name: &str, depth: usize) -> Vec<&'a El> {
    let mut out = vec![];
    if depth > MAX_DEPTH {
        return out;
    }
    for c in contents(n) {
        match local(c) {
            Some(l) if l == name => out.push(c),
            Some("sdt") => {
                if let Some(content) = child(c, "sdtContent") {
                    out.extend(items(content, name, depth + 1));
                }
            }
            Some("customXml") => out.extend(items(c, name, depth + 1)),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[cfg(not(target_family = "wasm"))]
    use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

    use super::*;
    use crate::tests::READERS;

    #[test]
    fn measures_read_numbers_and_units() {
        assert_eq!(measure("240", 20.0), Some(240.0));
        assert_eq!(measure("12pt", 20.0), Some(240.0));
        assert_eq!(measure("1in", 2.0), Some(144.0));
        assert_eq!(measure("2.54cm", 1.0).map(|v| (v * 1e9).round() / 1e9), Some(72.0));
        assert_eq!(measure("1e999", 20.0), None);
        assert_eq!(measure("wide", 20.0), None);
    }

    #[test]
    fn targets_resolve_against_their_folder() {
        assert_eq!(resolve("", "word/document.xml"), "word/document.xml");
        assert_eq!(resolve("word/", "styles.xml"), "word/styles.xml");
        assert_eq!(resolve("word/", "../customXml/item1.xml"), "customXml/item1.xml");
        assert_eq!(resolve("word/", "/word/theme/./theme1.xml"), "word/theme/theme1.xml");
    }

    /// The package of the document with the text `body`, then `rest`.
    fn package(body: &str, rest: &[(&str, &[u8])]) -> Vec<u8> {
        let xml = format!(r#"<w:document xmlns:w="{}"><w:body>{body}</w:body></w:document>"#, W[0]);
        zip::deflate(&[&[("word/document.xml", xml.as_bytes())], rest].concat(), zip::FIXED_TIME, || false).unwrap()
    }

    /// How many paragraphs `package` places, with `free` bytes of memory.
    #[cfg(not(target_family = "wasm"))]
    fn placed(package: &[u8], free: u64) -> std::result::Result<usize, String> {
        with_free(Some(free), None, || import(FileSource::Borrowed(package), READERS, "test"))
            .map(|(story, _)| story.paras.len())
            .map_err(|e| e.to_string())
    }

    /// The text of a document of several chunks may have the paragraphs of them all.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_longer_document_may_have_more_paragraphs() {
        let paragraph = "<w:p><w:r><w:t>a</w:t></w:r></w:p>";
        let of = |paragraphs: usize| package(&paragraph.repeat(paragraphs), &[]);
        let long = of(text::MAX_TEXT / paragraph.len() + 1);
        assert_eq!(placed(&long, 1 << 40), Ok(text::MAX_TEXT / paragraph.len() + 1));
        assert_eq!(placed(&long, 0), Err(SourceError::Memory.to_string()));
        let refused = placed(&of(MAX_PARAGRAPHS + 1), 1 << 40).unwrap_err();
        assert!(refused.contains("at most 100000 paragraphs"), "{refused}");
        // The bytes of a part are those it unpacks to, whatever they are as UTF-8.
        let text = format!(r#"<w:document xmlns:w="{}"><w:body>{}</w:body></w:document>"#, W[0], paragraph.repeat(MAX_PARAGRAPHS + 1));
        let utf16: Vec<u8> = "\u{FEFF}".encode_utf16().chain(text.encode_utf16()).flat_map(u16::to_le_bytes).collect();
        let wide = zip::store(&[("word/document.xml", &utf16)]).unwrap();
        assert_eq!(placed(&wide, 1 << 40), Ok(MAX_PARAGRAPHS + 1));
    }

    /// A part may unpack to [`MAX_PART`] bytes for each chunk of the package it is in.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_part_of_a_longer_package_may_unpack_to_more() {
        let body = ["<w:p><w:r><w:t>a</w:t></w:r></w:p>", &" ".repeat(MAX_PART)].concat();
        let refused = placed(&package(&body, &[]), 1 << 40).unwrap_err();
        assert!(refused.contains("at most 16 MB unpacked"), "{refused}");
        // Bytes that don't pack, which make the package longer than a chunk.
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let noise: Vec<u8> = std::iter::repeat_with(|| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()
        })
        .take(text::MAX_TEXT / 8)
        .flatten()
        .collect();
        let long = package(&body, &[("noise.bin", &noise)]);
        assert_eq!(files::chunks(FileSource::Borrowed(&long)), Chunks::of(2, 1));
        assert_eq!(placed(&long, 1 << 40), Ok(1));
        assert_eq!(placed(&long, 0), Err(SourceError::Memory.to_string()));
        // Its elements need more memory than its text.
        let elements = package(&"<w:p/>".repeat(MAX_PART / 6 + 1), &[("noise.bin", &noise)]);
        assert_eq!(placed(&elements, SPARE_MEMORY + 5 * MAX_PART as u64), Err(SourceError::Memory.to_string()));
    }

    /// Text in UTF-16 of one chunk needs no memory, though it is longer than a chunk as UTF-8.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_part_of_one_chunk_in_utf_16_needs_no_memory() {
        let xml = format!(r#"<w:document xmlns:w="{}"><w:body><w:p/><!--{}--></w:body></w:document>"#, W[0], "\u{20AC}".repeat(MAX_PART / 2 - 1000));
        let utf16: Vec<u8> = "\u{FEFF}".encode_utf16().chain(xml.encode_utf16()).flat_map(u16::to_le_bytes).collect();
        assert!(utf16.len() <= MAX_PART && xml.len() > MAX_PART);
        // Bytes that don't pack, which make the package longer than a chunk.
        let noise: Vec<u8> = (0..80_000_u32).map(|i| (i.wrapping_mul(0x9E37_79B1).rotate_left(13).wrapping_mul(0x85EB_CA77) >> 24) as u8).collect();
        let wide = zip::deflate(&[("word/document.xml", &utf16), ("noise.bin", &noise)], zip::FIXED_TIME, || false).unwrap();
        assert_eq!(placed(&wide, 0), Ok(1));
    }

    /// Without the memory for a header or a numbering part of more than one chunk, the document opens with
    /// that part left out and its warning. The other parts are read.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_long_part_that_a_document_can_go_without_is_left_out_without_memory() {
        const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let blank = " ".repeat(MAX_PART);
        let numbering = format!(r#"<w:numbering xmlns:w="{}">{blank}</w:numbering>"#, W[0]);
        let header = |words: &str, blank: &str| format!(r#"<w:hdr xmlns:w="{}"><w:p><w:r><w:t>{words}</w:t></w:r></w:p>{blank}</w:hdr>"#, W[0]);
        let (long, short) = (header("long", &blank), header("short", ""));
        let rel = |id: &str, kind: &str, target: &str| format!(r#"<Relationship Id="{id}" Type="{REL}/{kind}" Target="{target}"/>"#);
        let rels = [rel("n", "numbering", "numbering.xml"), rel("a", "header", "a.xml"), rel("b", "footer", "b.xml")].concat();
        let rels = format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rels}</Relationships>"#);
        let refer = |kind: &str, id: &str| format!(r#"<w:{kind}Reference xmlns:r="{REL}" w:type="default" r:id="{id}"/>"#);
        let body = format!("<w:p><w:r><w:t>text</w:t></w:r></w:p><w:sectPr>{}{}</w:sectPr>", refer("header", "a"), refer("footer", "b"));
        let noise: Vec<u8> = (0..160_000_u32).map(|i| (i.wrapping_mul(0x9E37_79B1).rotate_left(13).wrapping_mul(0x85EB_CA77) >> 24) as u8).collect();
        let short = short.replace("hdr", "ftr");
        let package = package(
            &body,
            &[
                ("word/_rels/document.xml.rels", rels.as_bytes()),
                ("word/numbering.xml", numbering.as_bytes()),
                ("word/a.xml", long.as_bytes()),
                ("word/b.xml", short.as_bytes()),
                ("noise.bin", &noise),
            ],
        );
        let read = |free: u64| {
            let (story, warnings) = with_free(Some(free), None, || import(FileSource::Borrowed(&package), READERS, "test")).unwrap();
            let text = story.plain_text();
            let memory = SourceError::Memory.to_string();
            (["text", "long", "short"].map(|words| text.contains(words)), warnings.iter().filter(|w| w.contains(&memory)).count())
        };
        assert_eq!(read(1 << 40), ([true, true, true], 0));
        assert_eq!(read(0), ([true, false, true], 2), "the numbering and the header");
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_longer_package_may_hold_more_files() {
        let short = many_files(&[]);
        assert!(short.len() <= text::MAX_TEXT);
        assert_eq!(placed(&short, 1 << 40), Err(too_many_files("test", MAX_FILES).to_string()));
        let long = many_files(&vec![0; text::MAX_TEXT]);
        assert!(long.len() > text::MAX_TEXT);
        assert_eq!(placed(&long, 1 << 40), Ok(1));
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_longer_package_needs_memory_for_its_index() {
        use vectorcraft_doc::source::OpenFile;

        let bytes = many_files(&vec![0; text::MAX_TEXT]);
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("document.bin");
        std::fs::write(&path, &bytes).unwrap();
        let file = OpenFile::open(&path).unwrap();
        for source in [FileSource::Borrowed(&bytes), FileSource::File(&file)] {
            with_free(Some(1 << 40), None, || assert!(is_docx("document.bin", source).unwrap()));
            with_free(Some(0), None, || {
                assert!(!is_docx("document.bin", source).unwrap(), "another format's reader can take it");
                let error = import(source, READERS, "test").err().unwrap();
                assert_eq!(error.to_string(), SourceError::Memory.to_string());
            });
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn many_files(padding: &[u8]) -> Vec<u8> {
        let xml = format!(r#"<w:document xmlns:w="{}"><w:body><w:p><w:r><w:t>a</w:t></w:r></w:p></w:body></w:document>"#, W[0]);
        let types = concat!(
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
            r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
            r#"<Default Extension="bin" ContentType="application/octet-stream"/>"#,
            r#"<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>"#,
            "</Types>",
        );
        let rels = concat!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
            r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>"#,
            "</Relationships>",
        );
        let mut files = [
            ("[Content_Types].xml", types.as_bytes()),
            ("_rels/.rels", rels.as_bytes()),
            ("word/document.xml", xml.as_bytes()),
            ("padding.bin", padding),
        ]
        .map(|(name, bytes)| (name.to_string(), bytes))
        .to_vec();
        files.extend((0..=MAX_FILES - files.len()).map(|i| (format!("part{i}.bin"), &[][..])));
        zip::store(&files).unwrap()
    }

    /// The paragraph break before a blank text box is written again for the next one, so it is one
    /// run however many text boxes are blank. Each blank text box's paragraph and text still count,
    /// and as much when no text is before them. The run of the breaks is dropped with them then.
    #[test]
    fn blank_text_boxes_count_the_break_before_them_as_one_run() {
        let story =
            |inside: &str| parse(&format!(r#"<w:txbxContent xmlns:w="{}"><w:p>{inside}</w:p></w:txbxContent>"#, W[0]), "box", "test").unwrap();
        let empty = story("");
        let blank = story("<w:r><w:rPr><w:b/></w:rPr><w:t>\u{A0}</w:t></w:r><w:r><w:t>\u{A0}</w:t></w:r>");
        let dropped = |text: &str, boxes: Vec<&El>| {
            let mut r = Reader { boxes, ..Reader::default() };
            text.chars().for_each(|c| r.push(c, Chars { bold: true, ..Chars::default() }));
            r.text_boxes();
            assert_eq!((r.len, r.spans.len(), r.full), (text.len(), text.len(), false));
            (r.dropped.len, r.dropped.paras, r.dropped.runs)
        };
        for (text, breaks) in [("a", 0), ("", 1)] {
            assert_eq!(dropped(text, vec![&empty; 3]), (3, 3, breaks), "{text:?}");
            assert_eq!(dropped(text, vec![&empty, &blank]), (6, 2, 2 + breaks), "{text:?}");
        }
        // Blank text boxes in the formatting of their marks are one run: the one the break written
        // again starts, or the first text box's.
        let plain = story("<w:r><w:t>\u{A0}</w:t></w:r>");
        assert_eq!(dropped("a", vec![&plain; 3]), (9, 3, 0));
        assert_eq!(dropped("", vec![&plain; 3]), (9, 3, 1));
    }

    /// The last paragraph counts towards the most paragraphs, after text and after blank text boxes,
    /// and that of blank text boxes without text around them counts once.
    #[test]
    fn the_last_paragraph_counts_towards_the_most_paragraphs() {
        let places = |n: usize| {
            let mut r = Reader::default();
            for _ in 0..n {
                r.flush();
                r.push('a', Chars::default());
                r.pending = Some((Para::default(), Chars::default()));
            }
            r.finish("test").is_ok()
        };
        assert!(places(MAX_PARAGRAPHS));
        assert!(!places(MAX_PARAGRAPHS + 1));
        let story = |paragraphs: &str| parse(&format!(r#"<w:txbxContent xmlns:w="{}">{paragraphs}</w:txbxContent>"#, W[0]), "box", "test").unwrap();
        let blank = |n: usize| story(&"<w:p/>".repeat(n));
        let half = MAX_PARAGRAPHS / 2;
        let (first, text) = (blank(half), story("<w:p><w:r><w:t>Box</w:t></w:r></w:p>"));
        let boxes_place = |second: usize, last: Option<&El>| {
            let second = blank(second);
            let mut r = Reader { boxes: [&first, &second].into_iter().chain(last).collect(), ..Reader::default() };
            r.text_boxes();
            r.finish("test").is_ok()
        };
        assert!(boxes_place(half - 1, Some(&text)));
        assert!(!boxes_place(half, Some(&text)));
        assert!(boxes_place(half, None));
        assert!(!boxes_place(half + 1, None));
    }

    /// Text after blank text that has the most runs goes on in the last of them where it has the
    /// formatting of the break between them. In another formatting it is one run more, and so is a
    /// break in a formatting of its own.
    #[test]
    fn text_goes_on_in_the_last_run_of_the_blank_text_before_it() {
        let story = |inside: &str| parse(&format!(r#"<w:txbxContent xmlns:w="{}">{inside}</w:txbxContent>"#, W[0]), "box", "test").unwrap();
        let (bold, mark) = ("<w:rPr><w:b/></w:rPr>", "<w:pPr><w:rPr><w:b/></w:rPr></w:pPr>");
        let pair = format!("<w:r>{bold}<w:t>\u{A0}</w:t></w:r><w:r><w:t>\u{A0}</w:t></w:r>");
        // As many runs as are placed, and one fewer: the last one is in regular type.
        let most = pair.repeat(MAX_RUNS / 2);
        let fewer = most.strip_prefix(&format!("<w:r>{bold}<w:t>\u{A0}</w:t></w:r>")).unwrap();
        let text = |props: &str| story(&format!("<w:p><w:r>{props}<w:t>Box</w:t></w:r></w:p>"));
        // The blank text is a text box's, or the main text's.
        let place = |blank: &str, text: &El| {
            let blank = story(&format!("<w:p>{blank}</w:p>"));
            let results = [true, false].map(|boxed| {
                let mut r = Reader::default();
                if boxed {
                    r.boxes.push(&blank);
                } else {
                    r.block(&blank, 0);
                }
                r.boxes.push(text);
                r.text_boxes();
                let runs = r.spans.len() + r.dropped.runs;
                r.finish("test").is_ok().then_some(runs)
            });
            assert_eq!(results[0], results[1]);
            results[0]
        };
        let (regular_box, bold_box) = (text(""), text(bold));
        assert_eq!(place(&most, &regular_box), Some(MAX_RUNS));
        assert_eq!(place(&most, &bold_box), None);
        assert_eq!(place(fewer, &bold_box), Some(MAX_RUNS));
        assert_eq!(place(&format!("{mark}{fewer}"), &bold_box), Some(MAX_RUNS));
        assert_eq!(place(&format!("{mark}{fewer}"), &regular_box), None);
        assert_eq!(place(&format!("{mark}{most}"), &bold_box), None);
    }
}
