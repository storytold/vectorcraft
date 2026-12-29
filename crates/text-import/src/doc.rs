//! Placing a Word 97-2003 document (`.doc`): its main text set as area type with the character and
//! paragraph formatting VectorCraft has, read as \[MS-DOC\] describes the Word Binary File Format
//! (<https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/262caa01-60a5-479e-b710-1e966936a524>)
//! from the compound file \[MS-CFB\] describes
//! (<https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-cfb/53989ce4-7b05-4f8d-829b-d08d6148375b>).
//!
//! - The `WordDocument` stream starts with the file information block (FIB, §2.5.1), which locates
//!   the structures read from the `0Table` or `1Table` stream (`fWhichTblStm`). Documents saved by
//!   Word 97 and later (`nFib` 0x00C1 and above) are read, ones last saved with fast save
//!   (`fComplex`) included; older ones and encrypted or obfuscated ones are refused.
//! - Text: the main document's `ccpText` characters, from the pieces the Clx's PlcPcd lists
//!   (§2.9.38, §2.8.35) in their order, each in 16-bit Unicode or in compressed 8-bit text with the
//!   mapping §2.9.73 gives; a document with half of a surrogate pair in this text is refused. Text no
//!   piece lists, which a fast save can leave in the stream, is not read. A paragraph mark
//!   (U+000D) ends a paragraph, and so does a page or section break (U+000C) at the end of a
//!   paragraph's properties (PapxFkp); a line break
//!   (U+000B) starts a new paragraph in the same formatting. A table's cells (cell marks, U+0007)
//!   are separated by tabs and each row (a table terminating mark) is a paragraph; of merged cells,
//!   only the first gives its text ([`merged`]). Tabs are tabs,
//!   and U+001E and U+001F are the nonbreaking and optional hyphens. Of a field (U+0013, U+0014 and
//!   U+0015), its result is read.
//! - Text boxes: the text of the main text's text boxes is placed after the main text, box after
//!   box in the order of their anchors, each from a new paragraph and without blank paragraphs at
//!   its end ([`boxes`]). A text box anchored in hidden or deleted text or in a field's
//!   instructions is left out with them; one in a group has no anchor of its own and is always
//!   placed. A text box whose anchor can't be read is placed after those with one, among those in a
//!   group in the order the document lists them all, with a warning.
//!   When the text boxes can't be read, the main text is placed without them. These rules are
//!   VectorCraft's own.
//! - Notes: the text of the footnotes and then of the endnotes is placed after the text boxes, each
//!   note from a new paragraph, in the order of their references ([`notes`]). The references of
//!   automatically numbered notes, and the places of the numbers in the notes' own text, are placed
//!   as numbers in their own formatting, with the number format, the starting number and the
//!   restarts the document gives the notes of each section ([`numbers`]). A note
//!   referred to in hidden or deleted text or in a field's instructions, or at the start of a field
//!   without a result, is left out with that reference. When the notes of one kind can't be read,
//!   the rest is placed without them. This order is VectorCraft's own.
//! - Headers and footers: the text of each header and footer the document's sections use is placed
//!   once after the notes, each from a new paragraph ([`headers`]): section after section, first the
//!   headers and then the footers, of the first page, of odd pages (every page, when even pages have
//!   none of their own) and of even pages. One that a section takes from the section before is not
//!   placed again, and one for first or even pages that no section uses is left out, with its text
//!   boxes. A section whose text is hidden or deleted counts like any other. The text of the headers'
//!   and footers' text boxes follows, by the rules of the main text's text boxes. A page number is a
//!   field and is placed as its result, as other fields are. When the headers and footers can't be
//!   read, the rest is placed without them. These rules are VectorCraft's own.
//! - Character formatting: the font (`sprmCRgFtc0`, named by the font table SttbfFfn), the size,
//!   bold, italic, underline (every style but none), strikethrough and double strikethrough, all
//!   caps, small caps, superscript and subscript, raised and lowered text (`sprmCHpsPos`) and the
//!   color (`sprmCIco`, `sprmCCv`).
//! - Symbols: a U+0028 that is a special character (`sprmCFSpec`) stands for the character of the
//!   font that `sprmCSymbol` names (CSymbolOperand, §2.9.47), and is placed as that character in
//!   that font, with the rest of its formatting but all caps and small caps, which would show
//!   another character. This holds in every part of the text, the marks of notes included. A symbol
//!   font keeps its characters at U+F000 to U+F0FF, so a code from 0x20 to 0xFF of a font with the
//!   symbol character set (`FFN.chs`, §2.9.82) is placed as U+F020 to U+F0FF. The type keeps the
//!   font and the character when the font isn't installed or doesn't have the character, and then
//!   shows them as any type in such a font. A symbol is left out when the font table has no name for
//!   its font, or its code is a control character or half of a surrogate pair. Characters with
//!   `sprmCSymbol` that aren't special, or aren't a U+0028, are placed as the text they are, with a
//!   warning. These rules on fonts, caps, codes and other characters are VectorCraft's own.
//! - Paragraph formatting: alignment (`sprmPJc80`, then `sprmPJc`: start and end follow the
//!   direction, and the kashida alignments are justified with Short, Medium or Long kashidas), the
//!   left and right indents (the physical ones Word 97 writes, unless the logical ones later
//!   versions write are given), what `sprmPNest80` adds to the left indent or `sprmPNest` to the start
//!   one (§2.6.2; as in the older specification, the sum is 0 or more), first-line indent, space before
//!   and after, and direction (`sprmPFBiDi`). Properties too long for a property page are read from the
//!   `Data` stream ([`papx`]).
//! - Formatting is resolved as "Determining Formatting Properties" describes: the style sheet's
//!   default font and 10 pt, then the paragraph style (STSH, §2.9.271) and the styles it is based
//!   on, then the run's character style (`sprmCIstd`) and the styles it is based on, then the
//!   direct formatting of the run (Chpx) and of the paragraph (Papx). A toggle operand of 0x80 or
//!   0x81 takes or reverses the value the styles give. A character style or `sprmCPlain` drops the
//!   direct formatting listed before it.
//! - A piece's properties (`Pcd.prm`: one property, a Prm0, or a list of the Clx, a Prm1) follow
//!   the direct formatting of its text, and of the paragraphs whose marks it holds (§2.4.6.1,
//!   §2.4.6.2). They may also change the paragraph's style (`sprmPIstd`, `sprmPIstdPermute`,
//!   `sprmPIncLvl`) or the text's (`sprmCIstdPermute`), and give text back the formatting of its
//!   paragraph's style (`sprmCMajority`). A Prm1 that names no list of the Clx changes nothing.
//! - Properties of pieces that only the older specification of the format has
//!   (<https://download.microsoft.com/download/0/b/e/0be8bdd7-e5e8-422a-abfd-4342ed7ad886/word97-2007binaryfileformat(doc)specification.pdf>)
//!   are read as it says: `sprmCHpsNew50`, `sprmCHpsInc1`, `sprmCMajority50`, the size and the position of
//!   `sprmCSizePos`, and the position of `sprmCHpsPosAdj`. The number of font levels in `sprmCSizePos` and
//!   `sprmCHpsInc`, and the level that a change of the position adds or takes, are left out with a warning:
//!   they are places in a list of font sizes that the specification doesn't give.
//! - Lists ([`lists`]): a paragraph in a list, or in a style that puts it in one, gets the indents and the
//!   number or bullet of its list level, by the rules of a `.docx` document: as a paragraph of a VectorCraft
//!   list when that draws the same marker, else as text.
//! - Pictures ([`pictures`]): an inline picture (U+0001 with `sprmCFSpec` and `sprmCPicLocation`) is
//!   an inline graphic where it is in the text, and so is the picture an embedded object shows. A
//!   floating picture ([`floating`]) is one where its anchor (U+0008) is, and so are the pictures of a
//!   group of shapes and one that fills a shape.
//!
//! Hidden text, deleted revisions, field instructions, drawn shapes, symbols that can't be read,
//! comment references and the comments are left out. The reply's warnings name the kinds of content that
//! were left out or changed: drawn shapes, floating shapes that can't be read, paragraph formatting that
//! can't be read, changes of the type size by font levels, list markers that were changed and lists that
//! can't be read, symbols that can't be read, text that names a symbol but isn't marked as one, fields,
//! fields left out (no result, or nested too deep), text boxes, notes, note numbers that differ
//! from the document's, headers and footers, comments, tracked changes and tables, and the pictures left
//! out for each reason. Each warning comes once; content of one kind that was partly placed and partly
//! left out has a warning for each. The headers and footers of more than 100,000 sections are left out
//! as ones that can't be read are. A stream larger than
//! [`MAX_STREAM`] bytes (the `Data` stream, which holds the inline pictures, has the limits of the
//! pictures instead), a main text, text boxes, notes, headers and footers that together are longer
//! than [`text::MAX_TEXT`] characters, more than [`MAX_PIECES`] pieces or [`MAX_PAGES`] property
//! pages, more than [`MAX_RUNS`] runs of character or of paragraph properties, more than
//! [`MAX_PRL_BYTES`] bytes of properties in the styles, the sections, the property runs and the
//! pieces' lists (some of which count each time they are applied), more than [`MAX_PARAGRAPHS`]
//! paragraphs (hidden and deleted ones and those in field instructions included), and placed type of
//! more than [`MAX_RUNS`] runs are refused, and so are a structure that lies outside its
//! stream, property pages whose runs are listed twice or overlap, and styles based on each other in a
//! loop. Text boxes or notes of one kind, or headers and footers, whose own structures or text are
//! damaged are left out instead, and ones whose lists are missing or damaged don't count toward the
//! characters. A header or footer that no section uses does. These limits, that of the sections and
//! those of the pictures hold for each chunk of the file ([`limits`]). Without the memory for more than one
//! chunk's, sections and drawing records are left out as those past the limit are, so are the properties of
//! the sections when they go past the limit, and covered table cells keep their text.

use std::borrow::Cow;
use std::ops::Range;

use craft_cfb::CompoundFile;
use vectorcraft_doc::source::{Source as FileSource, SourceError};
use vectorcraft_doc::text::{INLINE_CHAR, Kashida, ParaList};
use vectorcraft_doc::{CharPosition, CharStyle, Justify, ParaDirection, ParaStyle, ScriptMetrics, TextRun};

use super::docx::pictures::Limits;
use super::docx::{marker_stop, settle};
use super::files::{self, Failed};
use super::limits::{self, past};
use super::pictures::Readers;
use super::stories::{NOTE_NAMES, story_end};
use super::text::{self, Story};
use super::{DOC_EXTS, EngineError, Format, Paint, Result, bad, extension};

mod boxes;
mod floating;
mod headers;
mod lists;
mod merged;
mod notes;
mod numbers;
mod papx;
mod pictures;
mod sections;

/// Word 97-2003 documents as `file.place` reports them.
pub const FORMAT: Format = Format {
    id: "doc",
    label: "Word 97-2003",
    extensions: DOC_EXTS,
    mime: "application/msword",
    read: true,
    write: false,
    raster: false,
    options: &[],
    reader: (),
};

/// The most bytes a stream read from the compound file may hold, for each chunk of the file.
pub(super) const MAX_STREAM: usize = 64 << 20;
/// The most pieces the document's text may be made of, for each chunk of the file.
const MAX_PIECES: usize = 100_000;
/// The most 512-byte pages of character or of paragraph properties read for each chunk of the file.
const MAX_PAGES: usize = 16_384;
/// The style count `Stshif.cstd` must be below.
const MAX_STYLES: usize = 0x0FFE;
/// The most fonts read from the font table (SttbfFfn's `cData` is at most 0x7FF0).
const MAX_FONTS: usize = 0x7FF0;
/// The most bytes of a font name kept.
const MAX_NAME: usize = 256;
/// The most paragraphs placed type takes from one chunk of a Word document.
const MAX_PARAGRAPHS: usize = 100_000;
/// The most runs of one character formatting placed type takes from one chunk of a Word document, and
/// the most runs of character or of paragraph properties read from its property pages.
const MAX_RUNS: usize = 100_000;
/// The most bytes of properties (Prls) read, for each chunk of the file, from the style sheet's styles, the sections, the
/// property runs and the piece table's lists; each is read once, and a list's paragraph properties,
/// and a list whose character properties depend on the text's formatting, count again each time they
/// are applied.
const MAX_PRL_BYTES: usize = 16 << 20;
/// The lists of properties a piece can name (`Prm1.igrpprl` has 15 bits); later ones are not read.
const MAX_PRCS: usize = 0x8000;
/// The deepest nesting of fields read; deeper ones are left out with their results.
const MAX_FIELDS: usize = 64;
/// `istdBase` of a style that is based on none.
const NO_STYLE: u16 = 0x0FFF;
/// The largest size of text, in half points.
const MAX_HALF_POINTS: u16 = 3276;
/// The istd of the default character style, which text naming no character style has.
const DEFAULT_CHARACTER_STYLE: u16 = 10;

/// The FibRgFcLcb97 pairs read (§2.5.6), by their index.
const STSHF: usize = 1;
const PLCF_BTE_CHPX: usize = 12;
const PLCF_BTE_PAPX: usize = 13;
const STTBF_FFN: usize = 15;
const CLX: usize = 33;
/// The number of pairs FibRgFcLcb97 holds.
const FC_LCB_97: u16 = 0x005D;

/// Do the bytes `head` show the start of a compound file, as a Word 97-2003 document is?
pub fn is_compound_file(head: &[u8]) -> bool {
    craft_cfb::sniff(head)
}

/// Is `file`, named `name`, a Word 97-2003 document: a compound file named `.doc`, or one that holds
/// a `WordDocument` stream? An error when the list of its streams can't be read from the disk.
pub fn is_doc(name: &str, file: FileSource<'_>) -> std::result::Result<bool, SourceError> {
    if !is_compound_file(file.head()) {
        return Ok(false);
    }
    if DOC_EXTS.contains(&extension(name).as_str()) {
        return Ok(true);
    }
    let failed = Failed::default();
    let found = files::compound_file(file, &failed).is_ok_and(|f| f.has_stream("/WordDocument"));
    failed.check()?;
    Ok(found)
}

/// The main text of the Word 97-2003 document `file` (a compound file), then the text of its text
/// boxes, footnotes and endnotes, then its headers and footers and the text of their text boxes, with
/// their character and paragraph formatting and pictures, and a warning for each kind of content left
/// out or changed. Of a file on disk, only the lists of its sectors and streams and the streams that
/// hold these are read, unless it is damaged.
pub fn import(file: FileSource<'_>, readers: Readers, cmd: &str) -> Result<(Story, Vec<String>)> {
    let failed = Failed::default();
    let pictures = Limits::of(files::chunks(file));
    let read = limits::reading(file.len(), || {
        files::compound_file(file, &failed)
            .map_err(|_| damaged(cmd, "its compound file structure is damaged"))
            .and_then(|file| import_streams(file, pictures, readers, cmd))
    });
    failed.check()?;
    read
}

/// [`import`] of the compound file `file`, with its pictures within `allowed`.
fn import_streams(file: CompoundFile<'_>, allowed: Limits, readers: Readers, cmd: &str) -> Result<(Story, Vec<String>)> {
    let wd = stream(&file, "WordDocument", cmd)?.ok_or_else(|| bad(cmd, "not a Word document: its compound file has no WordDocument stream"))?;
    let fib = Fib::read(&wd, cmd)?;
    let table_name = if fib.table_one { "1Table" } else { "0Table" };
    let table = stream(&file, table_name, cmd)?.ok_or_else(|| damaged(cmd, format!("it has no {table_name} stream")))?;
    let clx = fib.part(&table, CLX, cmd)?.ok_or_else(|| damaged(cmd, "it has no piece table"))?;
    let mut prl_left = limits::count(MAX_PRL_BYTES);
    let (pieces, modifiers) = pieces(clx, &mut prl_left, cmd)?;
    let mut text = main_text(&wd, &pieces, fib.ccp_text, cmd)?;
    let main = text.len();
    let anchors = boxes::anchor_places(&text);
    // The characters the document stores in the texts counted so far, also of ones that can't be read
    // or are not placed.
    let mut stored = fib.ccp_text as usize;
    let boxes = boxes::append(&mut text, (boxes::Owner::MainText, &anchors), (&wd, &table), &pieces, &fib, &mut stored, cmd)?;
    // Only notes that are numbered automatically, and headers and footers whose own list can be read,
    // need the sections.
    let mut notes = notes::append(&mut text, main, (&wd, &table), &pieces, &fib, &mut stored, cmd)?;
    let numbered = notes::any_automatic(&notes);
    let [_, headers, ..] = fib.stories;
    let needed = sections::Needed {
        notes: numbered && numbers::by_section(&fib),
        headers: headers > 0 && headers::has_list(&table, &fib, cmd),
        pages: numbered && numbers::paged_by_document(&table, &fib, cmd),
    };
    let sections = if numbered || needed.headers { sections::read((&wd, &table), &fib, needed, &mut prl_left, cmd)? } else { None };
    notes::set_rules(&mut notes, &numbers::Numbering::of(&table, &fib, sections.as_ref(), cmd));
    let headers = headers::append(&mut text, (&wd, &table), &pieces, &fib, sections.as_ref(), &mut stored, cmd)?;
    // Without the headers and footers, their text boxes are left out with them.
    let header_boxes = match &headers {
        Some(h) => boxes::append(&mut text, (boxes::Owner::Headers, &h.anchors), (&wd, &table), &pieces, &fib, &mut stored, cmd)?,
        None => Some(vec![]),
    };
    let header_anchors = headers.as_ref().map(|h| h.anchors.as_slice()).unwrap_or_default();
    let floating = floating::Floating::read([&anchors, header_anchors], &wd, &table, &fib, cmd);
    let chpx = match fib.part(&table, PLCF_BTE_CHPX, cmd)? {
        Some(plc) => runs(&wd, plc, Fkp::Chpx, &mut prl_left, cmd)?,
        None => vec![],
    };
    let (papx, unread_formatting) = match fib.part(&table, PLCF_BTE_PAPX, cmd)? {
        Some(plc) => papx::read((&wd, plc), &file, &mut prl_left, cmd)?,
        None => (vec![], false),
    };
    let sheet = match fib.part(&table, STSHF, cmd)? {
        Some(stsh) => Sheet::read(stsh, &mut prl_left, cmd)?,
        None => Sheet::default(),
    };
    let fonts = match fib.part(&table, STTBF_FFN, cmd)? {
        Some(sttb) => fonts(sttb, cmd)?,
        None => vec![],
    };
    let mut r = Reader::new(&sheet, &fonts, &modifiers);
    r.items = lists::Items::read(&table, &fib, &sheet, &fonts, cmd);
    r.seen.unread_formatting = unread_formatting;
    let boxes = [boxes, header_boxes];
    r.seen.unread_boxes = boxes.each_ref().map(Option::is_none);
    r.boxes = boxes.map(Option::unwrap_or_default);
    r.seen.unread_notes = notes.each_ref().map(Option::is_none);
    r.notes = notes.map(Option::unwrap_or_default);
    r.seen.unread_headers = headers.is_none();
    let headers = headers.unwrap_or_default();
    r.seen.unused_headers = headers.unused;
    r.headers = headers.starts;
    r.pictures = pictures::Inline::new(&file, allowed, readers);
    r.floating = floating;
    r.read(&text, &chpx, &papx, &mut prl_left, cmd)?;
    // Pictures aren't read after Cancel.
    vectorcraft_doc::cancel::check()?;
    let warnings = r.warnings(&fib);
    Ok((r.finish(cmd)?, warnings))
}

/// The error for a Word document whose structures can't be read.
fn damaged(cmd: &str, why: impl std::fmt::Display) -> EngineError {
    bad(cmd, format!("can't read this Word document: {why}"))
}

/// The error for a Word document with more than [`text::MAX_TEXT`] characters for each chunk.
fn too_long(cmd: &str) -> EngineError {
    bad(cmd, format!("the Word document has too much text to place as type (at most {} MB)", limits::count(text::MAX_TEXT) >> 20))
}

/// Takes `bytes` of properties from `left`, the bytes not yet read of the [`MAX_PRL_BYTES`] for each
/// chunk; an error when fewer are left, or when there isn't the memory for the chunks that are read then.
fn spend(left: &mut usize, bytes: usize, cmd: &str) -> Result<()> {
    let most = limits::count(MAX_PRL_BYTES);
    let after = left.checked_sub(bytes).filter(|after| !past(most.saturating_sub(*after), MAX_PRL_BYTES));
    *left = after.ok_or_else(|| {
        let most = most >> 20;
        bad(cmd, format!("the Word document has more than {most} MB of formatting properties, too many to place"))
    })?;
    Ok(())
}

/// [`spend`] for properties that the document can go without: false, with nothing taken, when there isn't the
/// memory for the chunks that are read then.
fn spend_spare(left: &mut usize, bytes: usize, cmd: &str) -> Result<bool> {
    let used = left.checked_sub(bytes).map(|after| limits::count(MAX_PRL_BYTES).saturating_sub(after));
    if used.is_some_and(|used| limits::left_out(used, MAX_PRL_BYTES)) {
        return Ok(false);
    }
    spend(left, bytes, cmd)?;
    Ok(true)
}

/// The stream `name` of the compound file; None when it has no such stream. One of more than
/// [`MAX_STREAM`] bytes needs free memory for them.
fn stream(file: &CompoundFile<'_>, name: &str, cmd: &str) -> Result<Option<Vec<u8>>> {
    if !file.has_stream(name) {
        return Ok(None);
    }
    let most = limits::count(MAX_STREAM) as u64;
    let size = file.find(name).ok().and_then(|id| file.entry(id)).map_or(0, |entry| entry.size);
    if size > MAX_STREAM as u64 && size <= most {
        limits::room(size)?;
    }
    file.read_path_capped(name, most).map(Some).map_err(|error| match error {
        craft_cfb::Error::LimitExceeded(_) => {
            bad(cmd, format!("the Word document is too large to place (its {name} stream holds more than {} MB)", most >> 20))
        }
        _ => damaged(cmd, format!("its {name} stream is damaged")),
    })
}

/// The little-endian 16-bit integer at `at`.
fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at.checked_add(2)?).and_then(|s| s.try_into().ok()).map(u16::from_le_bytes)
}

/// The little-endian 32-bit integer at `at`.
fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at.checked_add(4)?).and_then(|s| s.try_into().ok()).map(u32::from_le_bytes)
}

/// `len` bytes of `b` from `at`.
fn bytes_at(b: &[u8], at: usize, len: usize) -> Option<&[u8]> {
    b.get(at..at.checked_add(len)?)
}

/// What the reader takes from the file information block.
struct Fib {
    /// The version of the file format (§2.5.14).
    nfib: u16,
    /// The table stream is `1Table` (else `0Table`).
    table_one: bool,
    /// The main document's length in characters.
    ccp_text: u32,
    /// The lengths of the footnotes, headers and footers, comments, endnotes, text boxes and
    /// header text boxes (`ccpFtn`, `ccpHdd`, `ccpAtn`, `ccpEdn`, `ccpTxbx`, `ccpHdrTxbx`).
    stories: [u32; 6],
    /// FibRgFcLcb's offset and size pairs.
    fc_lcb: Vec<(u32, u32)>,
}

impl Fib {
    /// The FIB at the start of the WordDocument stream `wd` (§2.5.1).
    fn read(wd: &[u8], cmd: &str) -> Result<Self> {
        if u16_at(wd, 0) != Some(0xA5EC) {
            return Err(bad(cmd, "not a Word document: its WordDocument stream doesn't start with a file information block"));
        }
        let field = |at: usize| u16_at(wd, at).ok_or_else(|| damaged(cmd, "its file information block is cut short"));
        if field(2)? < 0x00C1 {
            return Err(bad(
                cmd,
                "the Word document was saved by Word 6.0 or Word 95, which VectorCraft doesn't read; save it as a Word 97-2003 document",
            ));
        }
        let flags = field(10)?;
        // fEncrypted (fObfuscated only says how).
        if flags & 0x0100 != 0 {
            return Err(bad(cmd, "the Word document is encrypted or protected with a password; save it without one to place it"));
        }
        // csw (14 16-bit values) and cslw (22 32-bit values) are fixed.
        if field(32)? != 0x000E || field(62)? != 0x0016 {
            return Err(damaged(cmd, "its file information block is damaged"));
        }
        let count = field(152)?;
        if count < FC_LCB_97 {
            return Err(damaged(cmd, "its file information block is damaged"));
        }
        let pair = |i: usize| Some((u32_at(wd, 154 + 8 * i)?, u32_at(wd, 158 + 8 * i)?));
        let fc_lcb =
            (0..usize::from(count)).map(pair).collect::<Option<Vec<_>>>().ok_or_else(|| damaged(cmd, "its file information block is cut short"))?;
        // The pairs are followed by cswNew and, when that isn't 0, nFibNew, which replaces nFib.
        let new = 154 + 8 * usize::from(count);
        let nfib = u16_at(wd, new).filter(|csw| *csw != 0).and_then(|_| u16_at(wd, new + 2)).unwrap_or(field(2)?);
        // FibRgLw97 starts at 64: ccpText is its fourth value.
        let lw = |i: usize| u32_at(wd, 64 + 4 * i).unwrap_or_default();
        Ok(Self { nfib, table_one: flags & 0x0200 != 0, ccp_text: lw(3), stories: [lw(4), lw(5), lw(7), lw(8), lw(9), lw(10)], fc_lcb })
    }

    /// The structure FibRgFcLcb's pair `index` locates in the table stream `table`; None when it
    /// is empty.
    fn part<'a>(&self, table: &'a [u8], index: usize, cmd: &str) -> Result<Option<&'a [u8]>> {
        let Some(&(fc, lcb)) = self.fc_lcb.get(index).filter(|(_, lcb)| *lcb > 0) else { return Ok(None) };
        bytes_at(table, fc as usize, lcb as usize).map(Some).ok_or_else(|| damaged(cmd, "a table it lists lies outside its table stream"))
    }
}

/// A piece of the text (Pcd): characters `cp..end`, stored from file position `fc`.
struct Piece {
    cp: u32,
    end: u32,
    fc: u32,
    /// Compressed 8-bit text (else 16-bit Unicode).
    compressed: bool,
    /// Its properties (Prm, §2.9.214): 0 is none.
    prm: u16,
}

/// The pieces the Clx `clx` lists (§2.9.38), in character order, and the lists of properties
/// (Prc) their Prm1s name, whose bytes are taken from `prl_left`.
fn pieces(clx: &[u8], prl_left: &mut usize, cmd: &str) -> Result<(Vec<Piece>, Vec<Modifier>)> {
    let broken = || damaged(cmd, "its piece table is damaged");
    let mut at = 0usize;
    // Prc records (property modifiers for pieces) come first.
    let mut modifiers = vec![];
    while clx.get(at) == Some(&0x01) {
        let size = u16_at(clx, at + 1).map(|v| v as i16).and_then(|v| usize::try_from(v).ok()).ok_or_else(broken)?;
        let grpprl = bytes_at(clx, at + 3, size).ok_or_else(broken)?;
        if modifiers.len() < MAX_PRCS {
            spend(prl_left, size, cmd)?;
            modifiers.push(Modifier::of(grpprl));
        }
        at += 3 + size;
    }
    if clx.get(at) != Some(&0x02) {
        return Err(broken());
    }
    let lcb = u32_at(clx, at + 1).ok_or_else(broken)? as usize;
    let plc = bytes_at(clx, at + 5, lcb).ok_or_else(broken)?;
    if lcb < 4 || !(lcb - 4).is_multiple_of(12) {
        return Err(broken());
    }
    let n = (lcb - 4) / 12;
    if past(n, MAX_PIECES) {
        let most = limits::count(MAX_PIECES);
        return Err(bad(cmd, format!("the Word document's text is made of more than {most} pieces, too many to place")));
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let (cp, end) = (u32_at(plc, 4 * i).ok_or_else(broken)?, u32_at(plc, 4 * i + 4).ok_or_else(broken)?);
        // A Pcd: 2 bytes of flags, FcCompressed (fc in bits 0 to 29, fCompressed in bit 30), then
        // the Prm.
        let pcd = 4 * (n + 1) + 8 * i;
        let raw = u32_at(plc, pcd + 2).ok_or_else(broken)?;
        let prm = u16_at(plc, pcd + 6).ok_or_else(broken)?;
        if end <= cp || out.last().is_some_and(|p: &Piece| p.end != cp) || (i == 0 && cp != 0) {
            return Err(broken());
        }
        let compressed = raw & 0x4000_0000 != 0;
        let fc = raw & 0x3FFF_FFFF;
        out.push(Piece { cp, end, fc: if compressed { fc / 2 } else { fc }, compressed, prm });
    }
    Ok((out, modifiers))
}

/// The sprms the reader knows that a Prm0 can name, by their `isprm` (§2.9.215); each has a
/// one-byte operand.
const PRM0: [(u16, u16); 20] = [
    (0x04, 0x2602),
    (0x05, 0x2461),
    (0x0C, 0x260A),
    (0x18, 0x2416),
    (0x19, 0x2417),
    (0x41, 0x0800),
    (0x42, 0x0801),
    (0x47, 0x0806),
    (0x53, 0x2A33),
    (0x55, 0x0835),
    (0x56, 0x0836),
    (0x57, 0x0837),
    (0x5A, 0x083A),
    (0x5B, 0x083B),
    (0x5C, 0x083C),
    (0x5E, 0x2A3E),
    (0x62, 0x2A42),
    (0x68, 0x2A48),
    (0x73, 0x2A53),
    (0x75, 0x0855),
];

/// A piece's properties.
#[derive(Clone, Debug, Default)]
struct Modifier {
    /// The Prls of paragraph properties whose operands have a fixed size, and `sprmPIstdPermute`;
    /// the reader knows no others.
    para: Vec<u8>,
    /// The character properties, when they are the same for any text.
    chars: Direct,
    /// The whole list, when what it does to text depends on the text's formatting
    /// (`sprmCIstdPermute`, `sprmCMajority`, `sprmCMajority50`, `sprmCHpsInc1`) or on the style sheet
    /// (a character style replaces one listed before it, or keeps a flag listed before it that takes or
    /// reverses the value of the text's own style); else empty.
    listed: Vec<u8>,
}

impl Modifier {
    /// The properties `grpprl` lists.
    fn of(grpprl: &[u8]) -> Self {
        let mut para = vec![];
        let (mut listed, mut chars, sheet) = (false, Direct::default(), Sheet::default());
        each_prl(grpprl, |sprm, op| {
            let style = matches!(sprm, 0x4A30 | 0x2A33);
            listed |= matches!(sprm, 0xCA31 | 0xCA47 | 0xCA4A | 0xCA4C) || (style && chars.asks_style());
            // Until it is listed it replaces no style of its own, so no style is looked up.
            chars.set(sprm, op, &sheet);
            // sgc 1: a paragraph property.
            if (sprm >> 10) & 7 == 1 && (sprm >> 13 != 6 || sprm == 0xC601) {
                para.extend(sprm.to_le_bytes());
                if sprm == 0xC601 {
                    // The operand's size, at most 255.
                    para.push(op.len() as u8);
                }
                para.extend(op);
            }
        });
        if listed { Self { para, chars: Direct::default(), listed: grpprl.to_vec() } } else { Self { para, chars, listed: vec![] } }
    }

    /// The one property the Prm0 `prm` gives (`fComplex` in bit 0, `isprm` in bits 1 to 7 and `val`
    /// in bits 8 to 15); none when the reader doesn't know it.
    fn single(prm: u16) -> Self {
        let [isprm, val] = prm.to_le_bytes();
        let sprm = PRM0.iter().find(|(k, _)| *k == u16::from(isprm >> 1)).map(|(_, sprm)| sprm.to_le_bytes());
        sprm.map_or_else(Self::default, |[a, b]| Self::of(&[a, b, val]))
    }
}

/// The style an SPPOperand (§2.9.257) without its size, `op`, gives in place of style `istd`; None
/// when it leaves that style as it is.
fn permuted(op: &[u8], istd: u16) -> Option<u16> {
    // fLong, istdFirst, istdLast, then the new style of each style from the first to the last.
    let (first, last) = (u16_at(op, 1)?, u16_at(op, 3)?);
    if !(first..=last).contains(&istd) {
        return None;
    }
    u16_at(op, 5 + 2 * usize::from(istd - first))
}

/// The style that the paragraph property `sprm` with operand `op` gives a paragraph in style `istd`
/// (`sprmPIstd`, `sprmPIstdPermute`), which replaces the formatting listed before it; None when it gives
/// none.
fn style_given(sprm: u16, op: &[u8], istd: u16) -> Option<u16> {
    match sprm {
        0x4600 => u16_at(op, 0),
        0xC601 => permuted(op, istd),
        _ => None,
    }
}

/// The style that a `sprmPIncLvl` with operand `op` puts under the formatting of a paragraph in style
/// `istd`: another heading level for a heading.
fn incremented(op: &[u8], istd: u16) -> u16 {
    if !(1..=9).contains(&istd) {
        return istd;
    }
    let by = op.first().map_or(0, |&by| i16::from(by as i8));
    istd.saturating_add_signed(by).clamp(1, 9)
}

/// A character of the text: the character, the file position of its bytes, their number, and its
/// piece's properties (Prm).
type Char = (char, u32, u8, u16);

/// The first `ccp` characters of the pieces, read from the WordDocument stream `wd`.
fn main_text(wd: &[u8], pieces: &[Piece], ccp: u32, cmd: &str) -> Result<Vec<Char>> {
    if past(ccp as usize, text::MAX_TEXT) {
        return Err(too_long(cmd));
    }
    if pieces.last().is_none_or(|p| p.end < ccp) {
        return Err(damaged(cmd, "its piece table doesn't cover its text"));
    }
    let outside = || damaged(cmd, "a piece of its text lies outside its WordDocument stream");
    // Each character position's UTF-16 code unit, file position, byte count and Prm, in character
    // order; a surrogate pair may be split between two pieces.
    let mut units: Vec<(u16, u32, u8, u16)> = Vec::with_capacity(ccp as usize);
    for p in pieces.iter().take_while(|p| p.cp < ccp) {
        let n = (p.end.min(ccp) - p.cp) as usize;
        if p.compressed {
            let b = bytes_at(wd, p.fc as usize, n).ok_or_else(outside)?;
            // Every character compressed text maps to is in the Basic Multilingual Plane.
            units.extend(b.iter().zip(p.fc..).map(|(&c, fc)| (u16::try_from(u32::from(compressed(c))).unwrap_or(0xFFFD), fc, 1, p.prm)));
            continue;
        }
        let b = bytes_at(wd, p.fc as usize, n.checked_mul(2).ok_or_else(outside)?).ok_or_else(outside)?;
        units.extend(b.as_chunks::<2>().0.iter().zip((p.fc..).step_by(2)).map(|(&u, fc)| (u16::from_le_bytes(u), fc, 2, p.prm)));
    }
    let mut out = Vec::with_capacity(units.len());
    let mut i = 0;
    while let Some(&(u, fc, width, prm)) = units.get(i) {
        let low = units.get(i + 1).map(|&(low, _, w, _)| (low, w)).filter(|(low, _)| (0xD800..0xDC00).contains(&u) && (0xDC00..0xE000).contains(low));
        let c = match low {
            Some((low, _)) => char::decode_utf16([u, low]).next().and_then(|c| c.ok()),
            None => char::from_u32(u32::from(u)),
        };
        let c = c.ok_or_else(|| damaged(cmd, "its text holds half of a UTF-16 surrogate pair"))?;
        out.push((c, fc, low.map_or(width, |(_, w)| width + w), prm));
        i += if low.is_some() { 2 } else { 1 };
    }
    Ok(out)
}

/// Byte `b` of compressed text (§2.9.73): the byte as a Unicode character, except the ones that
/// stand for these.
fn compressed(b: u8) -> char {
    const MAPPED: [(u8, char); 24] = [
        (0x82, '\u{201A}'),
        (0x83, '\u{0192}'),
        (0x84, '\u{201E}'),
        (0x85, '\u{2026}'),
        (0x86, '\u{2020}'),
        (0x87, '\u{2021}'),
        (0x88, '\u{02C6}'),
        (0x89, '\u{2030}'),
        (0x8A, '\u{0160}'),
        (0x8B, '\u{2039}'),
        (0x8C, '\u{0152}'),
        (0x91, '\u{2018}'),
        (0x92, '\u{2019}'),
        (0x93, '\u{201C}'),
        (0x94, '\u{201D}'),
        (0x95, '\u{2022}'),
        (0x96, '\u{2013}'),
        (0x97, '\u{2014}'),
        (0x98, '\u{02DC}'),
        (0x99, '\u{2122}'),
        (0x9A, '\u{0161}'),
        (0x9B, '\u{203A}'),
        (0x9C, '\u{0153}'),
        (0x9F, '\u{0178}'),
    ];
    MAPPED.iter().find(|(k, _)| *k == b).map_or(char::from(b), |(_, c)| *c)
}

/// Which property pages a bin table points to.
#[derive(Clone, Copy, PartialEq)]
enum Fkp {
    /// ChpxFkp (§2.9.33): character properties.
    Chpx,
    /// PapxFkp (§2.9.174): paragraph properties.
    Papx,
}

/// The file positions `start..end` and the properties a property page gives them.
struct Run<'a> {
    start: u32,
    end: u32,
    /// The paragraph style (Papx only).
    istd: u16,
    /// The properties, in their property page, or from the `Data` stream ([`papx`]).
    grpprl: Cow<'a, [u8]>,
}

impl Run<'_> {
    /// Counts the bytes from the `Data` stream that [`Reader::modified`] applies again when the
    /// piece's properties change the heading level without giving a style.
    fn reapplied(&self, grpprl: &[u8]) -> usize {
        let Cow::Owned(list) = &self.grpprl else { return 0 };
        if !(1..=9).contains(&self.istd) {
            return 0;
        }
        let (mut istd, mut given) = (self.istd, false);
        each_prl(grpprl, |sprm, op| {
            if let Some(to) = style_given(sprm, op, istd) {
                (istd, given) = (to, true);
            } else if sprm == 0x2602 {
                istd = incremented(op, istd);
            }
        });
        if !given && istd != self.istd { list.len() } else { 0 }
    }
}

/// The runs of the property pages the bin table `plc` (PlcBteChpx or PlcBtePapx) points to, in
/// the WordDocument stream `wd`, ordered by file position. The bin table's file positions rise
/// ("MUST be sorted in ascending order", and a PlcBteChpx "MUST NOT contain duplicate stream
/// offsets"), and so do the runs of its pages one after another: a page listed twice, or pages
/// whose runs overlap, are damaged. More than [`MAX_RUNS`] runs for each chunk are refused, and each run's
/// properties are taken from `prl_left`.
fn runs<'a>(wd: &'a [u8], plc: &[u8], kind: Fkp, prl_left: &mut usize, cmd: &str) -> Result<Vec<Run<'a>>> {
    let broken = || damaged(cmd, "its character or paragraph properties are damaged");
    if plc.len() < 4 || !(plc.len() - 4).is_multiple_of(8) {
        return Err(broken());
    }
    let n = (plc.len() - 4) / 8;
    if past(n, MAX_PAGES) {
        let most = limits::count(MAX_PAGES);
        return Err(bad(cmd, format!("the Word document has more than {most} pages of properties, too many to place")));
    }
    let fcs = (0..=n).map(|i| u32_at(plc, 4 * i)).collect::<Option<Vec<_>>>().ok_or_else(broken)?;
    if fcs.windows(2).any(|w| w.first() >= w.get(1)) {
        return Err(broken());
    }
    let mut out: Vec<Run<'a>> = vec![];
    for i in 0..n {
        // PnFkpChpx and PnFkpPapx: the page number in bits 0 to 21.
        let pn = u32_at(plc, 4 * (n + 1) + 4 * i).ok_or_else(broken)? & 0x003F_FFFF;
        let page = bytes_at(wd, pn as usize * 512, 512).ok_or_else(broken)?;
        let first = out.len();
        page_runs(page, kind, &mut out).ok_or_else(broken)?;
        // A page's own runs rise (rgfc); its first starts at or after the end of the page before.
        let before = first.checked_sub(1).and_then(|k| out.get(k)).map(|r| r.end);
        if before.zip(out.get(first)).is_some_and(|(end, r)| r.start < end) {
            return Err(broken());
        }
        if past(out.len(), MAX_RUNS) {
            let most = limits::count(MAX_RUNS);
            return Err(bad(cmd, format!("the Word document has more than {most} runs of character or paragraph properties, too many to place")));
        }
        spend(prl_left, out.get(first..).unwrap_or_default().iter().map(|r| r.grpprl.len()).sum(), cmd)?;
    }
    Ok(out)
}

/// The runs of one 512-byte property page; None when it is damaged.
fn page_runs<'a>(page: &'a [u8], kind: Fkp, out: &mut Vec<Run<'a>>) -> Option<()> {
    let count = usize::from(*page.get(511)?);
    let most = if kind == Fkp::Chpx { 0x65 } else { 0x1D };
    if count == 0 || count > most {
        return None;
    }
    for i in 0..count {
        let (start, end) = (u32_at(page, 4 * i)?, u32_at(page, 4 * i + 4)?);
        // ChpxFkp's rgb: one byte each; PapxFkp's rgbx: 13-byte BxPap, its first byte the offset.
        let entry = 4 * (count + 1) + if kind == Fkp::Chpx { i } else { 13 * i };
        let offset = usize::from(*page.get(entry)?) * 2;
        let (istd, grpprl) = match (offset, kind) {
            (0, _) => (0, &[][..]),
            (_, Fkp::Chpx) => {
                let cb = usize::from(*page.get(offset)?);
                (0, bytes_at(page, offset + 1, cb).filter(|_| offset + 1 + cb <= 511)?)
            }
            (_, Fkp::Papx) => {
                // PapxInFkp: 2 × cb − 1 bytes, or (cb = 0) 2 × cb′ bytes after cb′.
                let (at, len) = match usize::from(*page.get(offset)?) {
                    0 => (offset + 2, usize::from(*page.get(offset + 1)?) * 2),
                    cb => (offset + 1, 2 * cb - 1),
                };
                let grp = bytes_at(page, at, len).filter(|_| at + len <= 511 && len >= 2)?;
                (u16_at(grp, 0)?, grp.get(2..)?)
            }
        };
        // rgfc "MUST be sorted in ascending order and MUST NOT contain duplicates": each run ends
        // where the next starts.
        if end <= start {
            return None;
        }
        out.push(Run { start, end, istd, grpprl: Cow::Borrowed(grpprl) });
    }
    Some(())
}

/// The run of `runs` (ordered by file position) that holds file position `fc`.
fn run_at(runs: &[Run], fc: u32) -> Option<usize> {
    let i = runs.partition_point(|r| r.start <= fc).checked_sub(1)?;
    runs.get(i).filter(|r| fc < r.end).map(|_| i)
}

/// The size of the operand of `sprm` (§2.2.5.1) whose bytes start `rest`.
fn operand_len(sprm: u16, rest: &[u8]) -> Option<usize> {
    Some(match sprm >> 13 {
        0 | 1 => 1,
        2 | 4 | 5 => 2,
        3 => 4,
        7 => 3,
        // sprmTDefTable: a 2-byte size of the rest, plus 1.
        _ if sprm == 0xD608 => usize::from(u16_at(rest, 0)?) + 1,
        // sprmPChgTabs with cb 255: the deleted tabs with their close tolerances, then the added
        // tabs with their descriptors.
        _ if sprm == 0xC615 && rest.first() == Some(&255) => {
            let deleted = usize::from(*rest.get(1)?);
            let added = usize::from(*rest.get(2 + 4 * deleted)?);
            3 + 4 * deleted + 3 * added
        }
        _ => usize::from(*rest.first()?) + 1,
    })
}

#[cfg(any(test, feature = "test-access"))]
thread_local! {
    /// The Prls [`each_prl`] read on this thread.
    pub static PRLS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Calls `f` with each Prl of `grpprl`: its sprm and its operand. False when the list is cut short: its
/// last Prl has no whole operand and is not zero bytes that fill the list up.
fn each_prl(grpprl: &[u8], mut f: impl FnMut(u16, &[u8])) -> bool {
    each_prl_at(grpprl, |_, sprm, op| f(sprm, op))
}

/// [`each_prl`], with the bytes of `grpprl` that each Prl takes.
fn each_prl_at(grpprl: &[u8], mut f: impl FnMut(Range<usize>, u16, &[u8])) -> bool {
    let mut at = 0;
    while let Some(sprm) = u16_at(grpprl, at) {
        #[cfg(any(test, feature = "test-access"))]
        PRLS_READ.with(|n| n.set(n.get() + 1));
        let rest = grpprl.get(at + 2..).unwrap_or_default();
        let Some((n, op)) = operand_len(sprm, rest).and_then(|n| Some((n, rest.get(..n)?))) else { break };
        // A variable operand's bytes follow its size.
        let op = if sprm >> 13 == 6 && !matches!(sprm, 0xD608 | 0xC615) { op.get(1..).unwrap_or_default() } else { op };
        f(at..at + 2 + n, sprm, op);
        at += 2 + n;
    }
    grpprl.iter().skip(at).all(|b| *b == 0)
}

/// A style of the style sheet.
struct Style {
    /// 1: paragraph style, 2: character style.
    stk: u8,
    base: u16,
    papx: Vec<u8>,
    chpx: Vec<u8>,
}

/// The style sheet: each style's formatting with that of the styles it is based on, by istd, and
/// its default font.
#[derive(Default)]
struct Sheet {
    /// Paragraph styles: their paragraph formatting and their text's.
    paragraph: Vec<Option<(Para, Chars)>>,
    /// Character styles: what they do to the formatting of the text they are applied to.
    character: Vec<Option<CharsChange>>,
    /// `Stshif.ftcAsci`.
    font: Option<u16>,
}

impl Sheet {
    /// The style sheet STSH (§2.9.271); its styles' properties are taken from `prl_left`.
    fn read(stsh: &[u8], prl_left: &mut usize, cmd: &str) -> Result<Self> {
        let broken = || damaged(cmd, "its style sheet is damaged");
        let size = usize::from(u16_at(stsh, 0).ok_or_else(broken)?);
        let stshi = bytes_at(stsh, 2, size).ok_or_else(broken)?;
        let count = usize::from(u16_at(stshi, 0).ok_or_else(broken)?);
        if count >= MAX_STYLES {
            return Err(broken());
        }
        // cbSTDBaseInFile: StdfBase, and StdfPost2000 when it is 18.
        let base_size = usize::from(u16_at(stshi, 2).ok_or_else(broken)?).max(10);
        let font = u16_at(stshi, 12);
        let mut at = 2 + size;
        let mut styles = Vec::with_capacity(count);
        for _ in 0..count {
            let len = u16_at(stsh, at).ok_or_else(broken)?;
            let std = bytes_at(stsh, at + 2, usize::from(len)).ok_or_else(broken)?;
            styles.push(if std.is_empty() { None } else { Some(style(std, base_size).ok_or_else(broken)?) });
            // LPStd records start on even offsets.
            at += 2 + usize::from(len) + usize::from(len) % 2;
        }
        spend(prl_left, styles.iter().flatten().map(|s| s.papx.len() + s.chpx.len()).sum(), cmd)?;
        let root = (Para::default(), Chars { font, ..Chars::default() });
        let paragraph = resolve(&styles, 1, root, |(mut para, chars), s| {
            para.apply(&s.papx);
            (para, chars.with(&CharsChange::of(&s.chpx)))
        })
        .ok_or_else(broken)?;
        let character = resolve(&styles, 2, CharsChange::default(), |change, s| change.then(&CharsChange::of(&s.chpx))).ok_or_else(broken)?;
        Ok(Self { paragraph, character, font })
    }

    /// Paragraph style `istd`'s paragraph formatting and its text's; the document defaults when
    /// it is no paragraph style.
    fn paragraph_style(&self, istd: u16) -> (Para, Chars) {
        self.paragraph.get(usize::from(istd)).copied().flatten().unwrap_or((Para::default(), Chars { font: self.font, ..Chars::default() }))
    }

    /// What character style `istd` does to text; nothing when it is no character style.
    fn character_style(&self, istd: u16) -> CharsChange {
        self.character.get(usize::from(istd)).copied().flatten().unwrap_or_default()
    }
}

/// The formatting of each style of `styles` of kind `stk` with that of the styles it is based on:
/// `root` with `own` applied for each style of its chain of `istdBase`, the first of the chain
/// first. Each style's formatting is worked out once, on that of the style it is based on. A chain
/// ends at a style of another kind or none. None when `istdBase` makes a loop (which it "MUST
/// NOT", StdfBase).
fn resolve<T: Copy>(styles: &[Option<Style>], stk: u8, root: T, own: impl Fn(T, &Style) -> T) -> Option<Vec<Option<T>>> {
    let of_kind = |istd: usize| styles.get(istd).and_then(Option::as_ref).filter(|s| s.stk == stk);
    let mut done: Vec<Option<T>> = vec![None; styles.len()];
    let mut walking = vec![false; styles.len()];
    for istd in 0..styles.len() {
        // The styles from `istd` to the first one worked out, `istd` first.
        let mut walk: Vec<usize> = vec![];
        let mut value = root;
        let mut next = istd;
        while let Some(s) = of_kind(next) {
            if let Some(v) = done.get(next).copied().flatten() {
                value = v;
                break;
            }
            if walking.get(next).copied().unwrap_or_default() {
                return None;
            }
            walk.push(next);
            if let Some(w) = walking.get_mut(next) {
                *w = true;
            }
            if s.base == NO_STYLE {
                break;
            }
            next = usize::from(s.base);
        }
        for &i in &walk {
            if let Some(w) = walking.get_mut(i) {
                *w = false;
            }
        }
        for &i in walk.iter().rev() {
            if let Some(s) = of_kind(i) {
                value = own(value, s);
            }
            if let Some(slot) = done.get_mut(i) {
                *slot = Some(value);
            }
        }
    }
    Some(done)
}

/// A style definition (STD, §2.9.258) whose Stdf takes `base_size` bytes; None when it is damaged.
fn style(std: &[u8], base_size: usize) -> Option<Style> {
    let kind = u16_at(std, 2)?;
    let (stk, base) = ((kind & 0x000F) as u8, kind >> 4);
    let cupx = usize::from(u16_at(std, 4)? & 0x000F);
    // xstzName: a length, the characters and a terminating zero.
    let name = usize::from(u16_at(std, base_size)?);
    let mut at = base_size + 2 + 2 * name + 2;
    let mut upx = vec![];
    for _ in 0..cupx {
        let len = usize::from(u16_at(std, at)?);
        upx.push(bytes_at(std, at + 2, len)?);
        // Each LPUpx is padded to an even length.
        at += 2 + len + len % 2;
    }
    let (papx, chpx) = match (stk, upx.as_slice()) {
        // UpxPapx: the istd, then the paragraph properties; then UpxChpx.
        (1, [p, c, ..]) => (p.get(2..)?.to_vec(), c.to_vec()),
        (2, [c, ..]) => (vec![], c.to_vec()),
        _ => (vec![], vec![]),
    };
    Some(Style { stk, base, papx, chpx })
}

/// A font of the font table.
struct Font {
    name: String,
    /// It has the symbol character set (`SYMBOL_CHARSET`).
    symbols: bool,
}

/// The fonts of the font table SttbfFfn (§2.9.286).
fn fonts(sttb: &[u8], cmd: &str) -> Result<Vec<Font>> {
    let broken = || damaged(cmd, "its font table is damaged");
    let count = usize::from(u16_at(sttb, 0).ok_or_else(broken)?).min(MAX_FONTS);
    let mut at = 4;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let len = usize::from(*sttb.get(at).ok_or_else(broken)?);
        let ffn = bytes_at(sttb, at + 1, len).ok_or_else(broken)?;
        // FFN: 39 bytes of family, weight, character set (the fourth byte), PANOSE and signature,
        // then the name.
        let units = ffn.get(39..).unwrap_or_default().as_chunks::<2>().0.iter().map(|&u| u16::from_le_bytes(u)).take_while(|&u| u != 0);
        let name: String = char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
        out.push(Font { name: font_name(&name), symbols: ffn.get(3) == Some(&2) });
        at += 1 + len;
    }
    Ok(out)
}

/// Font name `name` trimmed, and cut at the last character that ends within [`MAX_NAME`] bytes.
fn font_name(name: &str) -> String {
    let name = name.trim();
    let end = (0..=MAX_NAME.min(name.len())).rev().find(|&i| name.is_char_boundary(i)).unwrap_or_default();
    name.get(..end).unwrap_or_default().to_string()
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Script {
    #[default]
    Normal,
    Super,
    Sub,
}

/// Character formatting.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Chars {
    /// The font's number in the font table.
    font: Option<u16>,
    half_points: u16,
    /// The size was also changed by a number of font levels, which isn't in `half_points`.
    unread_size: bool,
    bold: bool,
    italic: bool,
    caps: bool,
    small_caps: bool,
    strike: bool,
    dstrike: bool,
    hidden: bool,
    /// The kind of underline (Kul); 0 is none.
    underline: u8,
    script: Script,
    /// Raised (positive) or lowered text in half points.
    shift: i16,
    color: Option<[u8; 3]>,
    /// Deleted and inserted revisions.
    deleted: bool,
    inserted: bool,
    /// A special character (sprmCFSpec): a picture, a note reference or a symbol.
    special: bool,
    /// Of a symbol, its font's number in the font table and its character code (sprmCSymbol).
    symbol: Option<(u16, u16)>,
    /// Of a picture character, the position of its picture in the `Data` stream (sprmCPicLocation),
    /// and whether it stands for binary data instead (sprmCFData).
    location: Option<i32>,
    data: bool,
    /// Of an [`INLINE_CHAR`], the number of the picture it shows.
    picture: Option<usize>,
}

impl Default for Chars {
    fn default() -> Self {
        Self {
            font: None,
            // The default size: 20 half points.
            half_points: 20,
            unread_size: false,
            bold: false,
            italic: false,
            caps: false,
            small_caps: false,
            strike: false,
            dstrike: false,
            hidden: false,
            underline: 0,
            script: Script::Normal,
            shift: 0,
            color: None,
            deleted: false,
            inserted: false,
            special: false,
            symbol: None,
            location: None,
            data: false,
            picture: None,
        }
    }
}

/// The colors of `sprmCIco` (Ico, §2.9.119), 1 to 16; 0 is automatic.
const ICO: [[u8; 3]; 16] = [
    [0, 0, 0],
    [0, 0, 0xFF],
    [0, 0xFF, 0xFF],
    [0, 0xFF, 0],
    [0xFF, 0, 0xFF],
    [0xFF, 0, 0],
    [0xFF, 0xFF, 0],
    [0xFF, 0xFF, 0xFF],
    [0, 0, 0x80],
    [0, 0x80, 0x80],
    [0, 0x80, 0],
    [0x80, 0, 0x80],
    [0x80, 0, 0],
    [0x80, 0x80, 0],
    [0x80, 0x80, 0x80],
    [0xC0, 0xC0, 0xC0],
];

impl Chars {
    /// This formatting with `change` applied.
    fn with(self, change: &CharsChange) -> Chars {
        let c = change;
        Chars {
            font: c.font.or(self.font),
            half_points: c.half_points.unwrap_or(self.half_points),
            unread_size: c.unread_size.unwrap_or(self.unread_size) || c.raised.is_some_and(|raised| raised != (self.shift != 0)),
            bold: c.bold.on(self.bold),
            italic: c.italic.on(self.italic),
            caps: c.caps.on(self.caps),
            small_caps: c.small_caps.on(self.small_caps),
            strike: c.strike.on(self.strike),
            dstrike: c.dstrike.on(self.dstrike),
            hidden: c.hidden.on(self.hidden),
            underline: c.underline.unwrap_or(self.underline),
            script: c.script.unwrap_or(self.script),
            shift: c.shift.unwrap_or(self.shift),
            color: c.color.unwrap_or(self.color),
            deleted: c.deleted.on(self.deleted),
            inserted: c.inserted.on(self.inserted),
            special: c.special.on(self.special),
            symbol: c.symbol.or(self.symbol),
            location: c.location.or(self.location),
            data: c.data.on(self.data),
            picture: self.picture,
        }
    }
}

/// What character properties do to a property that is on or off.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Toggle {
    #[default]
    Keep,
    /// The value the styles give, whatever the direct formatting listed before said (toggle
    /// operand 0x80).
    Style,
    /// The reverse of the value the properties are applied over (toggle operand 0x81).
    Reverse,
    /// The value the paragraph gives, whatever the character style says: what [`Toggle::Style`] gave
    /// over a style that has been replaced ([`Toggle::kept`]).
    Paragraph,
    /// The reverse of that value: what [`Toggle::Reverse`] gave over a style that has been replaced.
    ReverseParagraph,
    Set(bool),
}

impl Toggle {
    /// The value this gives a property that was `value`.
    fn on(self, value: bool) -> bool {
        match self {
            Toggle::Keep | Toggle::Style | Toggle::Paragraph => value,
            Toggle::Reverse | Toggle::ReverseParagraph => !value,
            Toggle::Set(v) => v,
        }
    }

    /// This, worked out over the character style the text has, as it stays when another style
    /// replaces that one.
    fn kept(self) -> Toggle {
        match self {
            Toggle::Style => Toggle::Paragraph,
            Toggle::Reverse => Toggle::ReverseParagraph,
            t => t,
        }
    }

    /// This of a style, then `later` of what is applied over the style.
    fn then(self, later: Toggle) -> Toggle {
        match (self, later) {
            (Toggle::Keep, t) => t,
            (t, Toggle::Keep | Toggle::Style) => t,
            (_, t @ (Toggle::Set(_) | Toggle::Paragraph | Toggle::ReverseParagraph)) => t,
            (Toggle::Style | Toggle::Paragraph, Toggle::Reverse) => Toggle::Reverse,
            (Toggle::Reverse | Toggle::ReverseParagraph, Toggle::Reverse) => Toggle::Style,
            (Toggle::Set(v), Toggle::Reverse) => Toggle::Set(!v),
        }
    }

    /// This, then `later` in the same list of properties: the last one listed holds.
    fn followed_by(self, later: Toggle) -> Toggle {
        if later == Toggle::Keep { self } else { later }
    }
}

/// What a list of character properties does to the formatting it is applied over: each property
/// it sets (None keeps the property as it was).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct CharsChange {
    font: Option<u16>,
    half_points: Option<u16>,
    /// Whether the last size given is followed by a change by font levels.
    unread_size: Option<bool>,
    /// The first position given that adjusts the size raises or lowers the text (true) or takes it to the
    /// baseline: it changes the size by a font level when the formatting this is applied over doesn't.
    raised: Option<bool>,
    bold: Toggle,
    italic: Toggle,
    caps: Toggle,
    small_caps: Toggle,
    strike: Toggle,
    dstrike: Toggle,
    hidden: Toggle,
    underline: Option<u8>,
    script: Option<Script>,
    shift: Option<i16>,
    color: Option<Option<[u8; 3]>>,
    deleted: Toggle,
    inserted: Toggle,
    special: Toggle,
    symbol: Option<(u16, u16)>,
    location: Option<i32>,
    data: Toggle,
}

impl CharsChange {
    /// What the character properties of `grpprl` do; a toggle operand of 0x80 or 0x81 takes or
    /// reverses the value of the formatting they are applied over.
    fn of(grpprl: &[u8]) -> Self {
        let mut c = Self::default();
        each_prl(grpprl, |sprm, op| c.set(sprm, op));
        c
    }

    /// Adds the property `sprm` with operand `op`, listed after the ones this holds.
    fn set(&mut self, sprm: u16, op: &[u8]) {
        let byte = op.first().copied();
        let word = u16_at(op, 0);
        let toggle = |state: &mut Toggle| match byte {
            Some(0) => *state = Toggle::Set(false),
            Some(1) => *state = Toggle::Set(true),
            Some(0x80) => *state = Toggle::Style,
            Some(0x81) => *state = Toggle::Reverse,
            _ => {}
        };
        match sprm {
            0x0800 => toggle(&mut self.deleted),
            0x0801 => toggle(&mut self.inserted),
            0x0806 => toggle(&mut self.data),
            0x6A03 => self.location = u32_at(op, 0).map(|v| v as i32).or(self.location),
            0x0835 => toggle(&mut self.bold),
            0x0836 => toggle(&mut self.italic),
            0x0837 => toggle(&mut self.strike),
            0x083A => toggle(&mut self.small_caps),
            0x083B => toggle(&mut self.caps),
            0x083C => toggle(&mut self.hidden),
            0x0855 => toggle(&mut self.special),
            0x2A53 => toggle(&mut self.dstrike),
            0x2A3E => self.underline = byte.or(self.underline),
            0x2A42 => self.color = Some(byte.and_then(|i| usize::from(i).checked_sub(1)).and_then(|i| ICO.get(i)).copied()),
            // sprmCHps, and Word 97's sprmCHpsNew50.
            0x4A43 | 0xCA49 => self.resize(word.filter(|v| (2..=MAX_HALF_POINTS).contains(v))),
            // Word 97's sprmCHpsInc: a number of font levels.
            0x2A44 => {
                if byte.is_some_and(|levels| levels != 0) {
                    self.unread_size = Some(true);
                }
            }
            0x4845 => self.shift = word.map(|v| v as i16).or(self.shift),
            // Word 97's sprmCHpsPosAdj.
            0x2A46 => {
                if let Some(v) = byte {
                    self.adjust(v as i8);
                }
            }
            // Word 97's sprmCSizePos: a size, or 0 for none, a number of font levels in the upper 7 bits,
            // whether the position adjusts the size, and a position in half points, or 0x80 for none.
            0xEA3F => {
                if let [size, levels, position] = *op {
                    self.resize(Some(u16::from(size)).filter(|v| *v >= 2));
                    if levels >> 1 != 0 {
                        self.unread_size = Some(true);
                    }
                    match position {
                        0x80 => {}
                        _ if levels & 1 != 0 => self.adjust(position as i8),
                        _ => self.shift = Some((position as i8).into()),
                    }
                }
            }
            0x2A48 => {
                self.script = Some(match byte {
                    Some(1) => Script::Super,
                    Some(2) => Script::Sub,
                    _ => Script::Normal,
                })
            }
            0x4A4F => self.font = word.or(self.font),
            // CSymbolOperand: the font, then the character.
            0x6A09 => self.symbol = word.zip(u16_at(op, 2)).or(self.symbol),
            // COLORREF: red, green, blue, then 0xFF for the automatic color.
            0x6870 => {
                if let [r, g, b, auto] = *op {
                    self.color = Some((auto != 0xFF).then_some([r, g, b]));
                }
            }
            _ => {}
        }
    }

    /// Sets the size to `half_points`, when there is one, whatever the size was before.
    fn resize(&mut self, half_points: Option<u16>) {
        if half_points.is_some() {
            (self.half_points, self.unread_size, self.raised) = (half_points, Some(false), None);
        }
    }

    /// Raises the text to `position`, in half points. Text that leaves the baseline gets a font level
    /// smaller, and text that comes back to it a level larger.
    fn adjust(&mut self, position: i8) {
        match self.shift {
            Some(before) if (before != 0) != (position != 0) => self.unread_size = Some(true),
            Some(_) => {}
            None => self.raised = Some(position != 0),
        }
        self.shift = Some(position.into());
    }

    /// This of a style, then `later` of what is applied over the style.
    fn then(&self, later: &CharsChange) -> CharsChange {
        self.merge(later, Toggle::then)
    }

    /// This, then `later` in the same list of properties.
    fn followed_by(&self, later: &CharsChange) -> CharsChange {
        self.merge(later, Toggle::followed_by)
    }

    /// Drops each property whose value in `now`, the text's formatting, is the one in `like`; the
    /// ones `sprmCMajority` does not list stay.
    fn reset(&mut self, now: &Chars, like: &Chars) {
        fn clear<T: PartialEq, U: Default>(slot: &mut U, now: T, like: T) {
            if now == like {
                *slot = U::default();
            }
        }
        clear(&mut self.font, now.font, like.font);
        clear(&mut self.half_points, now.half_points, like.half_points);
        // What changed that size goes with it.
        clear(&mut self.unread_size, now.half_points, like.half_points);
        clear(&mut self.raised, now.half_points, like.half_points);
        clear(&mut self.bold, now.bold, like.bold);
        clear(&mut self.italic, now.italic, like.italic);
        clear(&mut self.caps, now.caps, like.caps);
        clear(&mut self.small_caps, now.small_caps, like.small_caps);
        clear(&mut self.strike, now.strike, like.strike);
        clear(&mut self.dstrike, now.dstrike, like.dstrike);
        clear(&mut self.hidden, now.hidden, like.hidden);
        clear(&mut self.underline, now.underline, like.underline);
        clear(&mut self.script, now.script, like.script);
        clear(&mut self.shift, now.shift, like.shift);
        clear(&mut self.color, now.color, like.color);
    }

    /// This, then `later`, with `toggle` giving each property that is on or off.
    fn merge(&self, later: &CharsChange, toggle: impl Fn(Toggle, Toggle) -> Toggle) -> CharsChange {
        let level = later.raised.zip(self.shift).is_some_and(|(raised, before)| raised != (before != 0));
        CharsChange {
            font: later.font.or(self.font),
            half_points: later.half_points.or(self.half_points),
            unread_size: if level { Some(true) } else { later.unread_size.or(self.unread_size) },
            raised: match self.shift {
                Some(_) => self.raised.filter(|_| later.unread_size != Some(false)),
                None => later.raised,
            },
            bold: toggle(self.bold, later.bold),
            italic: toggle(self.italic, later.italic),
            caps: toggle(self.caps, later.caps),
            small_caps: toggle(self.small_caps, later.small_caps),
            strike: toggle(self.strike, later.strike),
            dstrike: toggle(self.dstrike, later.dstrike),
            hidden: toggle(self.hidden, later.hidden),
            underline: later.underline.or(self.underline),
            script: later.script.or(self.script),
            shift: later.shift.or(self.shift),
            color: later.color.or(self.color),
            deleted: toggle(self.deleted, later.deleted),
            inserted: toggle(self.inserted, later.inserted),
            special: toggle(self.special, later.special),
            symbol: later.symbol.or(self.symbol),
            location: later.location.or(self.location),
            data: toggle(self.data, later.data),
        }
    }
}

/// The direct formatting of text: its character style and what is applied over it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Direct {
    /// The character style (`sprmCIstd`), or Some(None) for none (`sprmCPlain`); None when the
    /// properties name neither.
    style: Option<Option<u16>>,
    change: CharsChange,
}

impl Direct {
    /// The direct formatting `grpprl` lists, with the character styles of `sheet`.
    fn of(grpprl: &[u8], sheet: &Sheet) -> Self {
        let mut d = Self::default();
        each_prl(grpprl, |sprm, op| d.set(sprm, op, sheet));
        d
    }

    /// Adds the property `sprm` with operand `op`, listed after the ones this holds.
    fn set(&mut self, sprm: u16, op: &[u8], sheet: &Sheet) {
        match sprm {
            0x4A30 => self.restyle(u16_at(op, 0), sheet),
            0x2A33 => self.restyle(None, sheet),
            _ => self.change.set(sprm, op),
        }
    }

    /// The character style's istd.
    fn istd(&self) -> u16 {
        self.style.flatten().unwrap_or(DEFAULT_CHARACTER_STYLE)
    }

    /// Takes character style `istd`, or none, dropping the formatting listed before it and the style
    /// this has, apart from whether they make the text deleted, inserted or a special character, and
    /// the symbol or picture it stands for.
    fn restyle(&mut self, istd: Option<u16>, sheet: &Sheet) {
        let CharsChange { deleted, inserted, special, symbol, location, data, .. } = self.over_style(sheet);
        let (deleted, inserted, special, data) = (deleted.kept(), inserted.kept(), special.kept(), data.kept());
        *self = Self { style: Some(istd), change: CharsChange { deleted, inserted, special, symbol, location, data, ..CharsChange::default() } };
    }

    /// Does what this leaves when a style replaces its own ([`Direct::restyle`]) depend on a style: its
    /// own, or the one of the text it is applied to, whose flags it takes or reverses?
    fn asks_style(&self) -> bool {
        let CharsChange { deleted, inserted, special, data, .. } = self.change;
        self.style.is_some() || [deleted, inserted, special, data].iter().any(|t| matches!(t, Toggle::Style | Toggle::Reverse))
    }

    /// What this does to the formatting its paragraph gives: its character style, then the rest.
    fn over_style(&self, sheet: &Sheet) -> CharsChange {
        self.style.flatten().map_or(self.change, |istd| sheet.character_style(istd).then(&self.change))
    }

    /// This, then `later` in the same list of properties.
    fn followed_by(mut self, later: &Direct, sheet: &Sheet) -> Self {
        if let Some(istd) = later.style {
            self.restyle(istd, sheet);
        }
        self.change = self.change.followed_by(&later.change);
        self
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Align {
    #[default]
    Left,
    Center,
    Right,
    /// Justified, the last line at the start, with the kashida length of the kashida alignments.
    Both(Kashida),
    /// Justified, the last line too.
    Distribute,
    Start,
    End,
}

/// Paragraph formatting; lengths in twips.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Para {
    align: Align,
    /// The physical left and right indents (`sprmPDxaLeft80`, `sprmPDxaRight80`).
    left: Option<i16>,
    right: Option<i16>,
    /// The logical start and end indents (`sprmPDxaLeft`, `sprmPDxaRight`).
    start: Option<i16>,
    end: Option<i16>,
    /// When `left`, `right`, `start` and `end` were last set, counted in [`Para::applied`]: of a
    /// physical and a logical indent on the same side, the one set later holds.
    set_at: [u32; 4],
    /// The indent properties applied so far.
    applied: u32,
    /// What `sprmPNest80` adds to the physical left indent, and `sprmPNest` to the logical start one.
    /// The second holds instead of the first.
    nest80: Option<i32>,
    nest: Option<i32>,
    first: i16,
    before: u16,
    after: u16,
    rtl: Option<bool>,
    /// The paragraph's mark ends a table row (`sprmPFTtp`, or `sprmPFInnerTtp` in a nested table).
    row_end: bool,
    /// The paragraph's mark ends a cell of a nested table (`sprmPFInnerTableCell`).
    cell_end: bool,
    /// The paragraph is in a table (`sprmPFInTable`).
    in_table: bool,
    /// The list the paragraph is in, and its level there (`sprmPIlfo`, `sprmPIlvl`).
    ilfo: i16,
    ilvl: u8,
    /// The list that draws the paragraph's marker; a numbered one starts at the paragraph's number.
    list: Option<ParaList>,
    /// The paragraph starts with a marker placed as text and a tab, which goes to its start indent.
    marker_tab: bool,
    /// The paragraph's marker ends where the first line starts and a tab goes after it.
    right_marker: bool,
}

impl Para {
    /// This formatting for the text after a line break in a paragraph with a list marker: without the
    /// marker, and starting at the start indent like the paragraph's other lines.
    fn after_break(self) -> Self {
        Self { first: 0, list: None, marker_tab: false, right_marker: false, ..self }
    }

    /// The paragraph properties of `grpprl` applied over this formatting.
    fn apply(&mut self, grpprl: &[u8]) {
        each_prl(grpprl, |sprm, op| self.set(sprm, op));
    }

    /// The paragraph property `sprm` with operand `op` applied over this formatting.
    fn set(&mut self, sprm: u16, op: &[u8]) {
        let byte = op.first().copied();
        let word = u16_at(op, 0);
        match sprm {
            0x2403 => {
                self.align = match byte {
                    Some(1) => Align::Center,
                    Some(2) => Align::Right,
                    Some(3..=5) => Align::Both(Kashida::None),
                    Some(_) => Align::Left,
                    None => self.align,
                }
            }
            0x2461 => {
                self.align = match byte {
                    Some(0) => Align::Start,
                    Some(1) => Align::Center,
                    Some(2) => Align::End,
                    Some(3) => Align::Both(Kashida::None),
                    Some(5) => Align::Both(Kashida::Medium),
                    Some(7) => Align::Both(Kashida::Long),
                    Some(8) => Align::Both(Kashida::Short),
                    Some(4 | 9) => Align::Distribute,
                    _ => self.align,
                }
            }
            0x840F | 0x840E | 0x845E | 0x845D => {
                let (field, slot) = match sprm {
                    0x840F => (&mut self.left, 0),
                    0x840E => (&mut self.right, 1),
                    0x845E => (&mut self.start, 2),
                    _ => (&mut self.end, 3),
                };
                *field = word.map(|v| v as i16);
                self.applied = self.applied.saturating_add(1);
                if let Some(at) = self.set_at.get_mut(slot) {
                    *at = self.applied;
                }
            }
            0x4610 | 0x465F => {
                let nest = if sprm == 0x4610 { &mut self.nest80 } else { &mut self.nest };
                if let Some(by) = word {
                    *nest = Some(nest.unwrap_or_default().saturating_add(i32::from(by as i16)));
                }
            }
            0x8411 | 0x8460 => self.first = word.map_or(self.first, |v| v as i16),
            0xA413 => self.before = word.unwrap_or(self.before),
            0xA414 => self.after = word.unwrap_or(self.after),
            0x2441 => self.rtl = byte.map(|v| v != 0),
            0x2417 | 0x244C => self.row_end = byte.is_some_and(|v| v != 0),
            0x244B => self.cell_end = byte.is_some_and(|v| v != 0),
            0x2416 => self.in_table = byte.is_some_and(|v| v != 0),
            0x260A => self.ilvl = byte.unwrap_or(self.ilvl),
            0x460B => self.ilfo = word.map_or(self.ilfo, |v| v as i16),
            _ => {}
        }
    }

    /// The paragraph attributes of this formatting.
    fn style(&self) -> ParaStyle {
        let rtl = self.rtl == Some(true);
        let [left_at, right_at, start_at, end_at] = self.set_at;
        let (physical_start, physical_end) =
            if rtl { ((self.right, right_at), (self.left, left_at)) } else { ((self.left, left_at), (self.right, right_at)) };
        let side = |logical: (Option<i16>, u32), physical: (Option<i16>, u32)| {
            let (first, second) = if physical.1 > logical.1 { (physical.0, logical.0) } else { (logical.0, physical.0) };
            first.or(second).unwrap_or_default()
        };
        let (start, end) = (side((self.start, start_at), physical_start), side((self.end, end_at), physical_end));
        let (left, right) = if rtl { (end, start) } else { (start, end) };
        // An indent that was added to is 0 or more.
        let nested = |indent: i16, by: Option<i32>| by.map_or(i32::from(indent), |by| by.saturating_add(i32::from(indent)).max(0));
        let (left, right) = match (self.nest, rtl) {
            (None, _) => (nested(left, self.nest80), i32::from(right)),
            (by, false) => (nested(left, by), i32::from(right)),
            (by, true) => (i32::from(left), nested(right, by)),
        };
        let (left, right) = (f64::from(left), f64::from(right));
        // A right-to-left list paragraph measures its left indent from the right.
        let (left, right) = if rtl && self.list.is_some() { (right, left) } else { (left, right) };
        // The layout adds the indent of the paragraph's list level to its left indent.
        let left = left - self.list.map_or(0.0, |l| 20.0 * l.level_indent());
        let points = |v: f64| (v / 20.0).clamp(-1296.0, 1296.0);
        ParaStyle {
            list: self.list,
            tabs: marker_stop(self.marker_tab, f64::from(self.first), left).into_iter().collect(),
            justify: match self.align {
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
            first_line_indent: points(f64::from(self.first)),
            space_before: points(f64::from(self.before)),
            space_after: points(f64::from(self.after)),
            direction: self.rtl.map(|rtl| if rtl { ParaDirection::RightToLeft } else { ParaDirection::LeftToRight }),
            kashida: if let Align::Both(k) = self.align { k } else { Kashida::None },
            ..ParaStyle::default()
        }
    }
}

/// The kinds of content a warning names.
#[derive(Clone, Copy, Default)]
struct Seen {
    /// Paragraph formatting in the `Data` stream that could not be read.
    unread_formatting: bool,
    /// Text whose size was changed by font levels.
    unread_sizes: bool,
    /// Symbols that could not be read.
    symbols: bool,
    /// Text that names a symbol but isn't marked as one.
    unmarked_symbols: bool,
    /// Fields with a result.
    fields: bool,
    /// Fields with no result, or nested past [`MAX_FIELDS`].
    unread_fields: bool,
    revisions: bool,
    tables: bool,
    /// Text boxes whose text was placed.
    text_boxes: bool,
    /// Text boxes anchored in text that is left out.
    hidden_boxes: bool,
    /// Text boxes whose text was placed though their anchor could not be read.
    unread_anchors: bool,
    /// Text boxes of the main text, and of headers and footers, that could not be read.
    unread_boxes: [bool; 2],
    /// Footnotes and endnotes whose text was placed, ones whose references are in text that is left
    /// out, and ones that could not be read.
    notes: [bool; 2],
    hidden_notes: [bool; 2],
    unread_notes: [bool; 2],
    /// Headers and footers whose text was placed, ones that no section uses, and ones that could not
    /// be read.
    headers: bool,
    unused_headers: bool,
    unread_headers: bool,
}

/// Sets the flag of the notes of `kind` in `flags`, the footnotes' and the endnotes'.
fn set(flags: &mut [bool; 2], kind: usize) {
    if let Some(flag) = flags.get_mut(kind) {
        *flag = true;
    }
}

/// A story of the text a [`Reader`] reads.
#[derive(Clone, Copy, Default)]
enum Part {
    #[default]
    Main,
    /// Text box `index` of the main text (`kind` 0) or of the headers and footers (1), in the
    /// reader's lists.
    TextBox { kind: usize, index: usize },
    /// Footnote (`kind` 0) or endnote (1) `index` of the reader's.
    Note { kind: usize, index: usize },
    /// A header or footer.
    Header,
}

/// Where a story (the main text, a text box, a note, a header or a footer) starts in what a
/// [`Reader`] has read.
#[derive(Default)]
struct StoryStart {
    /// The runs before it, and the bytes of text in the last of them.
    spans: usize,
    last: usize,
    /// The bytes of text before it.
    len: usize,
    /// The paragraphs before it, and the one that has ended with its break not yet written.
    paras: usize,
    pending: Option<(Para, Chars)>,
}

/// The runs of character and of paragraph properties of the text, and what each one gives, worked out the
/// first time the text reaches it.
struct Formats<'r> {
    chpx: &'r [Run<'r>],
    papx: &'r [Run<'r>],
    /// The formatting of the paragraphs of each of `papx`, and of their text before any of its own.
    paragraphs: Vec<Option<(Para, Chars)>>,
    /// The direct formatting of each of `chpx`.
    directs: Vec<Option<Direct>>,
}

impl Formats<'_> {
    /// What the formatting of the character `ch` depends on: its run of `chpx` and its piece's properties
    /// (Prm).
    fn key(&self, ch: &Char) -> (Option<usize>, u16) {
        (run_at(self.chpx, ch.1), ch.3)
    }

    /// Does the character end a paragraph? A paragraph or cell mark does, and so does a page or section break
    /// at the end of its paragraph properties.
    fn ends(&self, &(c, fc, width, _): &Char) -> bool {
        matches!(c, '\r' | '\u{7}')
            || (c == '\u{C}' && run_at(self.papx, fc).and_then(|i| self.papx.get(i)).is_some_and(|r| r.end == fc + u32::from(width)))
    }

    /// Where the paragraph that starts at `start` of the story `text` ends, after its mark.
    fn paragraph_end(&self, text: &[Char], start: usize) -> usize {
        text.get(start..).and_then(|rest| rest.iter().position(|ch| self.ends(ch))).map_or(text.len(), |at| start + at + 1)
    }
}

struct Reader<'a> {
    sheet: &'a Sheet,
    fonts: &'a [Font],
    /// The lists of properties the pieces' Prm1s name.
    modifiers: &'a [Modifier],
    pictures: pictures::Inline<'a>,
    floating: floating::Floating<'a>,
    /// The document's lists, and the place in them of the paragraph being read.
    items: lists::Items,
    /// The paragraph being read.
    para: Para,
    /// A paragraph that has ended (its formatting and its mark's): its break goes before the
    /// next text.
    pending: Option<(Para, Chars)>,
    /// The last cell's paragraph, which its row's break ends.
    cell_end: Option<(Para, Chars)>,
    /// A cell just ended: a tab goes before the next character of its row.
    cell_tab: bool,
    /// The cells of the story being read that merged cells cover.
    cells: merged::Cells,
    /// The fields open: true while their instructions are being read.
    fields: Vec<bool>,
    /// The fields of `fields` whose instructions are being read.
    in_instructions: usize,
    /// The start of the outermost of those fields, where a note's reference can be: the note is shown
    /// once the field has a result.
    field_start: Option<usize>,
    /// Fields begun past [`MAX_FIELDS`] and not yet ended.
    field_overflow: usize,
    /// The text, in runs of one character formatting; paragraphs end with `\n`.
    spans: Vec<(String, Chars)>,
    /// The bytes of text in `spans`.
    len: usize,
    /// The bytes of text before the blank text that [`Reader::end_story`] drops if the story ends
    /// here; None: it drops none. The blank text counts towards the limit once text follows it.
    blank_from: Option<usize>,
    /// The formatting of each paragraph that has ended.
    paras: Vec<Para>,
    /// Past [`MAX_PARAGRAPHS`], [`MAX_RUNS`] or [`text::MAX_TEXT`].
    full: bool,
    seen: Seen,
    /// The text boxes in the text to read: the main text's, right after it, and the headers' and
    /// footers', after everything else.
    boxes: [Vec<boxes::Start>; 2],
    /// The footnotes, then the endnotes in the text to read, after the main text's text boxes.
    notes: [notes::Notes; 2],
    /// Where the headers and footers start in the text to read, after the notes.
    headers: Vec<usize>,
    /// The character of the text being read.
    at: usize,
    /// The story being read, and its start.
    part: Part,
    story: StoryStart,
}

impl<'a> Reader<'a> {
    /// A reader of text formatted with the styles of `sheet`, the fonts of `fonts` and the piece
    /// properties of `modifiers`.
    fn new(sheet: &'a Sheet, fonts: &'a [Font], modifiers: &'a [Modifier]) -> Self {
        Self {
            sheet,
            fonts,
            modifiers,
            pictures: pictures::Inline::default(),
            floating: floating::Floating::default(),
            items: lists::Items::default(),
            para: Para::default(),
            pending: None,
            cell_end: None,
            cell_tab: false,
            cells: merged::Cells::default(),
            fields: vec![],
            in_instructions: 0,
            field_start: None,
            field_overflow: 0,
            spans: vec![],
            len: 0,
            blank_from: Some(0),
            paras: vec![],
            full: false,
            seen: Seen::default(),
            boxes: Default::default(),
            notes: Default::default(),
            headers: vec![],
            at: 0,
            part: Part::Main,
            story: StoryStart::default(),
        }
    }

    /// The text `text`, with the character properties of `chpx` and the paragraph properties of
    /// `papx`; the properties of its pieces that are applied one by one are taken from `prl_left`
    /// each time.
    fn read(&mut self, text: &[Char], chpx: &[Run], papx: &[Run], prl_left: &mut usize, cmd: &str) -> Result<()> {
        let mut formats = Formats { chpx, papx, paragraphs: vec![None; papx.len()], directs: vec![None; chpx.len()] };
        // The paragraphs read, shown or not: each paragraph's segment and each line break.
        let mut paragraphs_read = 0usize;
        // The stories after the main text whose start has been reached.
        let mut parts_read = 0;
        // The story being read is left out.
        let mut left_out = false;
        let mut start = 0;
        while start < text.len() && !self.full {
            if let Some((_, shown, part)) = self.part_after(parts_read).filter(|(at, ..)| *at == start) {
                self.end_story();
                self.part = part;
                parts_read += 1;
                // A text box anchored in text that is left out, or a note whose reference is in such
                // text, is left out with it.
                left_out = !shown;
                match part {
                    _ if shown || self.in_covered_cell(part) => {}
                    Part::Note { kind, .. } => set(&mut self.seen.hidden_notes, kind),
                    _ => self.seen.hidden_boxes = true,
                }
            }
            let story_end = self.part_after(parts_read).map_or(text.len(), |(at, ..)| at);
            if !left_out {
                self.find_covered_cells(text, start..story_end, chpx, papx, |ch| formats.ends(ch));
            }
            let story = text.get(..story_end).unwrap_or_default();
            let end = formats.paragraph_end(story, start);
            let segment = text.get(start..end).unwrap_or_default();
            // The mark that guards a header or footer, after the mark of its last paragraph.
            if matches!(self.part, Part::Header) && end == story_end && matches!(segment, [('\r', ..)]) {
                start = end;
                self.at = start;
                continue;
            }
            paragraphs_read += 1 + segment.iter().filter(|&&(c, ..)| c == '\u{B}').count();
            if past(paragraphs_read, MAX_PARAGRAPHS) {
                self.full = true;
                return Ok(());
            }
            if left_out {
                start = end;
                self.at = start;
                continue;
            }
            // A story can have no text.
            let Some(end_mark) = segment.last() else {
                start = end;
                continue;
            };
            let (para, base) = self.paragraph_with(end_mark, &mut formats, prl_left, cmd)?;
            // The formatting of the last character read, and of the mark of a list paragraph.
            let (mut last, mut last_mark) = (None::<((Option<usize>, u16), Chars)>, None);
            if self.begin_paragraph(para, base) {
                let key = formats.key(end_mark);
                let mark = self.chars(key, &base, &mut formats, prl_left, cmd)?;
                // The properties applied to look ahead count only once the text they are in is read. When they are
                // more than are left, that refuses the document.
                let mut ahead = *prl_left;
                let in_cell = self.line_in_cell(story, start..end, (para, base, mark), &mut formats, &mut ahead, cmd).unwrap_or(false);
                self.set_mark(mark, in_cell);
                last_mark = Some((key, mark));
            }
            for (k, ch) in segment.iter().enumerate() {
                let key = formats.key(ch);
                let chars = match last.iter().chain(&last_mark).find(|(of, _)| *of == key) {
                    Some(&(_, chars)) => chars,
                    None => self.chars(key, &base, &mut formats, prl_left, cmd)?,
                };
                last = Some((key, chars));
                if !self.covered(ch.0, &chars) {
                    self.character(ch.0, chars, k + 1 == segment.len() && formats.ends(ch));
                }
                self.at += 1;
            }
            start = end;
        }
        if parts_read > 0 {
            self.end_story();
        }
        Ok(())
    }

    /// The formatting of the paragraph that ends with the character `mark`, and of its text before any of its
    /// own. The properties of the mark's piece are taken from `prl_left`.
    fn paragraph_with(&self, mark: &Char, formats: &mut Formats, prl_left: &mut usize, cmd: &str) -> Result<(Para, Chars)> {
        let papx = formats.papx;
        let at = run_at(papx, mark.1);
        let own = at.and_then(|i| papx.get(i));
        let (para, base) = match at.and_then(|i| formats.paragraphs.get_mut(i)) {
            Some(slot) => *slot.get_or_insert_with(|| self.paragraph(own)),
            None => self.paragraph(None),
        };
        let Some(m) = self.modifier(mark.3).filter(|m| !m.para.is_empty()) else { return Ok((para, base)) };
        spend(prl_left, m.para.len(), cmd)?;
        spend(prl_left, own.map_or(0, |r| r.reapplied(&m.para)), cmd)?;
        Ok(self.modified(own, para, base, &m.para))
    }

    /// The formatting of text whose [`Formats::key`] is `key`, in a paragraph whose text is formatted as
    /// `base`. The piece's properties that are applied one by one are taken from `prl_left`.
    fn chars(&self, (run, prm): (Option<usize>, u16), base: &Chars, formats: &mut Formats, prl_left: &mut usize, cmd: &str) -> Result<Chars> {
        let own = match run.and_then(|i| Some((formats.chpx.get(i)?, formats.directs.get_mut(i)?))) {
            Some((r, slot)) => *slot.get_or_insert_with(|| Direct::of(&r.grpprl, self.sheet)),
            None => Direct::default(),
        };
        let direct = match self.modifier(prm) {
            Some(m) if m.listed.is_empty() => own.followed_by(&m.chars, self.sheet),
            Some(m) => {
                spend(prl_left, m.listed.len(), cmd)?;
                self.listed(own, base, &m.listed)
            }
            None => own,
        };
        Ok(base.with(&direct.over_style(self.sheet)))
    }

    /// The story after the main text and the first `n` stories that follow it: where it starts,
    /// whether it is placed, and which one it is.
    fn part_after(&self, n: usize) -> Option<(usize, bool, Part)> {
        let [boxes, header_boxes] = &self.boxes;
        if let Some(b) = boxes.get(n) {
            return Some((b.at, b.shown, Part::TextBox { kind: 0, index: n }));
        }
        let mut index = n - boxes.len();
        for (kind, notes) in self.notes.iter().enumerate() {
            if let Some(note) = notes.get(index) {
                return Some((note.at, note.shown, Part::Note { kind, index }));
            }
            index -= notes.len();
        }
        if let Some(&at) = self.headers.get(index) {
            return Some((at, true, Part::Header));
        }
        index -= self.headers.len();
        header_boxes.get(index).map(|b| (b.at, b.shown, Part::TextBox { kind: 1, index }))
    }

    /// The properties the Prm `prm` gives its piece; None when it gives none.
    fn modifier(&self, prm: u16) -> Option<Cow<'a, Modifier>> {
        match prm {
            0 => None,
            // A Prm1: igrpprl in bits 1 to 15.
            _ if prm & 1 != 0 => self.modifiers.get(usize::from(prm >> 1)).map(Cow::Borrowed),
            _ => Some(Cow::Owned(Modifier::single(prm))),
        }
    }

    /// The paragraph formatting `para` and its text's `base`, of a paragraph with the properties
    /// `run`, with its piece's paragraph properties `grpprl` applied. A style the piece gives
    /// (`sprmPIstd`, `sprmPIstdPermute`) replaces the formatting listed before it, apart from the
    /// table marks; a heading level (`sprmPIncLvl`) changes the style under that formatting.
    fn modified(&self, run: Option<&Run>, mut para: Para, base: Chars, grpprl: &[u8]) -> (Para, Chars) {
        let old = run.map_or(0, |r| r.istd);
        let mut istd = old;
        // The Prls read, and how many of them the last style given replaces.
        let (mut n, mut replaced) = (0usize, None);
        each_prl(grpprl, |sprm, op| {
            n += 1;
            if let Some(to) = style_given(sprm, op, istd) {
                istd = to;
                replaced = Some(n);
            } else if sprm == 0x2602 {
                istd = incremented(op, istd);
            } else {
                para.set(sprm, op);
            }
        });
        if istd == old && replaced.is_none() {
            return (para, base);
        }
        let (mut restyled, base) = self.sheet.paragraph_style(istd);
        if let (None, Some(r)) = (replaced, run) {
            restyled.apply(&r.grpprl);
        }
        let mut n = 0;
        each_prl(grpprl, |sprm, op| {
            n += 1;
            if replaced.is_none_or(|k| n > k) {
                restyled.set(sprm, op);
            }
        });
        (restyled.row_end, restyled.cell_end, restyled.in_table) = (para.row_end, para.cell_end, para.in_table);
        (restyled, base)
    }

    /// Ends the story being read ([`Reader::part`]): its open fields and cells end with it, the
    /// blank paragraphs at its end are dropped, and the next story starts a paragraph.
    fn end_story(&mut self) {
        // A field still in its instructions has no result.
        self.seen.unread_fields |= self.in_instructions > 0;
        self.fields.clear();
        self.in_instructions = 0;
        self.field_start = None;
        self.field_overflow = 0;
        self.cell_tab = false;
        self.items.end_story();
        let from = std::mem::take(&mut self.story);
        let cell = self.cell_end.take();
        let last = self.pending.take().or(cell).unwrap_or_else(|| (self.para, self.spans.last().map_or(Chars::default(), |s| s.1)));
        let (blank, cut) = story_end(&self.spans, from.spans, from.last);
        if blank {
            // Nothing of the story is kept.
            self.keep(from.spans, from.last, from.paras);
            self.pending = from.pending;
        } else if let Some(cut) = cut {
            let paras = self.paras.len().saturating_sub(cut.breaks);
            let mark = self.spans.get(cut.span).map_or(Chars::default(), |s| s.1);
            self.pending = self.paras.get(paras).map(|para| (*para, mark));
            self.keep(cut.span + 1, cut.at, paras);
        } else {
            self.pending = Some(last);
        }
        match self.part {
            Part::TextBox { kind, index } => {
                let textbox = self.boxes.get(kind).and_then(|boxes| boxes.get(index));
                if blank {
                    self.pictures.shapes |= textbox.is_some_and(|b| b.shown && !b.covered && self.floating.omits_box_shape(b.anchor, b.shape));
                } else {
                    self.seen.text_boxes = true;
                    self.seen.unread_anchors |= textbox.is_some_and(|b| b.unread_anchor);
                }
            }
            Part::Note { kind, .. } if !blank => set(&mut self.seen.notes, kind),
            Part::Header if !blank => self.seen.headers = true,
            _ => {}
        }
        // The stories read so far, without the blank paragraphs dropped at their ends.
        self.full |= past(self.len, text::MAX_TEXT) || past(self.spans.len(), MAX_RUNS);
        self.blank_from = Some(self.len);
        self.story = StoryStart {
            spans: self.spans.len(),
            last: self.spans.last().map_or(0, |(s, _)| s.len()),
            len: self.len,
            paras: self.paras.len(),
            pending: self.pending,
        };
    }

    /// Drops what was read after the first `spans` runs, with `last` bytes of the last of them, and
    /// the first `paras` paragraphs.
    fn keep(&mut self, spans: usize, last: usize, paras: usize) {
        let mut dropped: usize = self.spans.iter().skip(spans).map(|(s, _)| s.len()).sum();
        self.spans.truncate(spans);
        if let Some((s, _)) = self.spans.last_mut() {
            dropped += s.len().saturating_sub(last);
            s.truncate(last);
        }
        self.len = self.len.saturating_sub(dropped);
        self.spans.pop_if(|(s, _)| s.is_empty());
        self.paras.truncate(paras);
    }

    /// A paragraph's formatting and its text's formatting before character styles and direct
    /// formatting, from its properties `run`.
    fn paragraph(&self, run: Option<&Run>) -> (Para, Chars) {
        let (mut para, chars) = self.sheet.paragraph_style(run.map_or(0, |r| r.istd));
        if let Some(r) = run {
            para.apply(&r.grpprl);
        }
        (para, chars)
    }

    /// The direct formatting `direct` of text in a paragraph whose text is formatted as `base`, with
    /// its piece's properties `grpprl` applied one after another.
    fn listed(&self, mut direct: Direct, base: &Chars, grpprl: &[u8]) -> Direct {
        each_prl(grpprl, |sprm, op| match sprm {
            // sprmCIstdPermute gives another character style and keeps the formatting over it.
            0xCA31 => {
                if let Some(to) = permuted(op, direct.istd()) {
                    direct.style = Some(Some(to));
                }
            }
            // sprmCMajority gives text with no character style the paragraph's formatting where its
            // own is the same as the formatting listed (or the default). sprmCMajority50 does the same.
            0xCA47 | 0xCA4C => {
                if direct.istd() == DEFAULT_CHARACTER_STYLE {
                    let like = Chars { font: self.sheet.font, ..Chars::default() }.with(&CharsChange::of(op));
                    let now = base.with(&direct.over_style(self.sheet));
                    direct.change.reset(&now, &like);
                }
            }
            // sprmCHpsInc1 adds half points to the text's size, which stays 4 pt or more.
            0xCA4A => {
                if let Some(by) = u16_at(op, 0) {
                    let now = base.with(&direct.over_style(self.sheet)).half_points;
                    let size = i32::from(now) + i32::from(by as i16);
                    direct.change.half_points = Some(size.clamp(8, i32::from(MAX_HALF_POINTS)) as u16);
                }
            }
            _ => direct.set(sprm, op, self.sheet),
        });
        direct
    }

    /// Character `c` of the text in formatting `chars`; `mark`: it ends its paragraph's
    /// properties (a page or section break that does is a paragraph's end).
    fn character(&mut self, c: char, chars: Chars, mark: bool) {
        // Text past a limit is refused, and the rest of its paragraph isn't read.
        if self.full {
            return;
        }
        let (symbol, unread_size) = (chars.symbol, chars.unread_size);
        // The runs of other characters aren't split where these change.
        let chars = Chars { symbol: None, unread_size: false, ..chars };
        if chars.inserted || chars.deleted {
            self.seen.revisions = true;
        }
        if chars.deleted {
            self.items.leave_out(mark);
            return;
        }
        // A note is placed with its reference, whatever character that is. Its mark can start with a
        // field, and then it is placed with the field's result.
        let left_out = self.field_overflow > 0 || self.in_instructions > 0 || chars.hidden;
        let number = match self.part {
            Part::Main if !left_out && c != '\u{13}' => notes::refer(&mut self.notes, self.at),
            Part::Note { kind, index } if c == '\u{2}' => self.notes.get(kind).and_then(|n| n.number(index)).map(str::to_string),
            _ => None,
        };
        match c {
            '\u{13}' => {
                if self.fields.len() < MAX_FIELDS && self.field_overflow == 0 {
                    self.fields.push(true);
                    if self.in_instructions == 0 {
                        self.field_start = (!left_out && matches!(self.part, Part::Main)).then_some(self.at);
                    }
                    self.in_instructions += 1;
                } else {
                    self.seen.unread_fields = true;
                    self.field_overflow += 1;
                }
                return;
            }
            '\u{14}' if self.field_overflow == 0 => {
                if let Some(instructions) = self.fields.last_mut() {
                    if std::mem::take(instructions) {
                        self.in_instructions = self.in_instructions.saturating_sub(1);
                    }
                    self.seen.fields = true;
                }
                if self.in_instructions == 0
                    && let Some(at) = self.field_start.take()
                {
                    // The reference of an automatically numbered note is never a field's start, so
                    // there is no number to write.
                    notes::refer(&mut self.notes, at);
                }
                return;
            }
            '\u{15}' => {
                if self.field_overflow > 0 {
                    self.field_overflow -= 1;
                } else if self.fields.pop() == Some(true) {
                    // A field that ends without a separator has no result.
                    self.in_instructions = self.in_instructions.saturating_sub(1);
                    if self.in_instructions == 0 {
                        self.field_start = None;
                    }
                    self.seen.unread_fields = true;
                }
                return;
            }
            _ => {}
        }
        if left_out {
            self.items.leave_out(mark);
            return;
        }
        self.seen.unread_sizes |= unread_size && (c == '\u{2}' || !c.is_control());
        let para = self.para;
        let (location, data) = (chars.location, chars.data);
        // They are of no other character, whose run they would split.
        let chars = Chars { location: None, data: false, ..chars };
        match c {
            // The number of an automatically numbered note, at its reference and in its own text.
            '\u{2}' => number.iter().flat_map(|n| n.chars()).for_each(|c| self.put(c, chars)),
            '\r' if para.row_end => self.row_end(para, chars),
            '\r' if para.cell_end => self.cell(para, chars),
            '\r' => self.end_paragraph(chars),
            '\u{7}' if para.row_end => self.row_end(para, chars),
            '\u{7}' => self.cell(para, chars),
            '\u{C}' if mark => self.end_paragraph(chars),
            '\u{B}' => {
                self.seen.unmarked_symbols |= symbol.is_some();
                self.line_break(chars);
            }
            // The data of a form field or a hyperlink, which shows nothing.
            '\u{1}' if data => {}
            '\u{1}' => {
                let picture = self.pictures.read(location);
                self.put_picture(picture, chars);
            }
            '\u{8}' => {
                let boxed = self.boxes.iter_mut().any(|b| boxes::show(b, self.at));
                for picture in self.floating.show(self.at, boxed, &mut self.pictures) {
                    self.put_picture(Some(picture), chars);
                }
            }
            // A symbol (`sprmCSymbol`).
            '(' if chars.special => match symbol.and_then(|s| self.symbol(s)) {
                // Capitals would draw another character of the font.
                Some((font, c)) => self.put(c, Chars { font: Some(font), special: false, caps: false, small_caps: false, ..chars }),
                None => self.seen.symbols = true,
            },
            c if c.is_control() && !matches!(c, '\u{1E}' | '\u{1F}' | '\t') => {}
            c => {
                self.seen.unmarked_symbols |= symbol.is_some();
                let c = match c {
                    '\u{1E}' => '\u{2011}',
                    '\u{1F}' => '\u{AD}',
                    c => c,
                };
                self.put(c, chars);
            }
        }
    }

    /// The font's number and the character of the symbol with character code `code` of font `font`
    /// of the font table; None when the table has no name for that font, or the code is a control
    /// character or half of a surrogate pair.
    fn symbol(&self, (font, code): (u16, u16)) -> Option<(u16, char)> {
        let named = self.fonts.get(usize::from(font)).filter(|f| !f.name.is_empty())?;
        // A symbol font keeps its characters at U+F000 to U+F0FF.
        let code = if named.symbols && (0x20..=0xFF).contains(&code) { 0xF000 | code } else { code };
        char::from_u32(u32::from(code)).filter(|c| !c.is_control()).map(|c| (font, c))
    }

    /// Adds the picture with the number `picture` to the text, in formatting `chars`. None: it is left
    /// out.
    fn put_picture(&mut self, picture: Option<usize>, chars: Chars) {
        if picture.is_some() {
            self.put(INLINE_CHAR, Chars { picture, ..chars });
        }
    }

    /// The end of the paragraph being read, whose mark is in formatting `mark`.
    fn end_paragraph(&mut self, mark: Chars) {
        self.flush();
        self.marker(None);
        self.pending = Some((self.para, mark));
    }

    /// A line break in formatting `chars`: the rest of the paragraph is a new paragraph in the same
    /// formatting, without the paragraph's list marker.
    fn line_break(&mut self, chars: Chars) {
        self.flush();
        self.pending = Some((self.para, chars));
        if self.items.is_marked() {
            self.para = self.para.after_break();
        }
    }

    /// The end of a table cell: its paragraph goes on in the next cell, after a tab.
    fn cell(&mut self, para: Para, mark: Chars) {
        self.seen.tables = true;
        self.flush();
        self.marker(None);
        if self.cell_tab {
            self.push('\t', mark);
        }
        self.cell_end = Some((para, mark));
        self.cell_tab = true;
    }

    /// The end of a table row: its cells' paragraph ends.
    fn row_end(&mut self, para: Para, mark: Chars) {
        self.seen.tables = true;
        self.flush();
        self.cell_tab = false;
        self.pending = Some(self.cell_end.take().unwrap_or((para, mark)));
    }

    /// Character `c` of the document's text in formatting `chars`.
    fn put(&mut self, c: char, chars: Chars) {
        self.flush();
        self.marker(Some((c, chars.font)));
        if std::mem::take(&mut self.cell_tab) {
            self.push('\t', chars);
        }
        self.push(c, chars);
    }

    /// Writes the break of the paragraph that has ended.
    fn flush(&mut self) {
        let Some((para, mark)) = self.pending.take() else { return };
        if past(self.paras.len() + 1, MAX_PARAGRAPHS) {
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

    /// Adds `c` to the text in formatting `chars`; each picture is a run of its own. The limits hold
    /// for the story being read alone: [`Self::end_story`] checks it with the ones before it, once the
    /// blank paragraphs at its end are dropped. The blank paragraphs the text ends with so far may be
    /// dropped, so they don't count toward [`text::MAX_TEXT`] until text follows them.
    fn push(&mut self, c: char, mut chars: Chars) {
        // A tab or a break written in the formatting of a picture shows none.
        if c != INLINE_CHAR {
            chars.picture = None;
        }
        if !c.is_whitespace() {
            self.blank_from = None;
        } else if c == '\n' {
            self.blank_from.get_or_insert(self.len);
        }
        self.len += c.len_utf8();
        if past(self.blank_from.unwrap_or(self.len).saturating_sub(self.story.len), text::MAX_TEXT) {
            self.full = true;
            return;
        }
        let runs = self.spans.len().saturating_sub(self.story.spans);
        match self.spans.last_mut() {
            Some((s, f)) if *f == chars && chars.picture.is_none() => s.push(c),
            _ if past(runs + 1, MAX_RUNS) => self.full = true,
            _ => self.spans.push((c.to_string(), chars)),
        }
    }

    /// A warning for each kind of content that was left out or changed: what the text held, and
    /// the other stories `fib` gives a length.
    fn warnings(&self, fib: &Fib) -> Vec<String> {
        let mut out = vec![];
        if self.pictures.shapes {
            out.push("the Word document's drawn shapes were left out".to_string());
        }
        if self.floating.unread {
            out.push("the Word document's floating pictures and shapes that can't be read were left out".to_string());
        }
        if self.seen.unread_formatting {
            out.push("the Word document's paragraphs whose formatting can't be read were placed in its default paragraph style".to_string());
        }
        if self.seen.unread_sizes {
            out.push("the Word document's changes of the type size by font levels were left out".to_string());
        }
        out.extend(self.items.warnings());
        if self.seen.symbols {
            out.push("the Word document's symbols whose font or character can't be read were left out".to_string());
        }
        if self.seen.unmarked_symbols {
            out.push("the Word document's text that names a symbol but isn't marked as one was placed as it is".to_string());
        }
        if self.seen.fields {
            out.push("the Word document's fields were placed as the text of their results".to_string());
        }
        // A field still in its instructions when the text ends has no result either.
        if self.seen.unread_fields || self.in_instructions > 0 {
            out.push("the Word document's fields without a result that could be read were left out".to_string());
        }
        if self.seen.revisions {
            out.push("the Word document's tracked changes were accepted: deleted text was left out and inserted text kept".to_string());
        }
        if self.seen.tables {
            out.push("the Word document's tables were placed as paragraphs with their cells separated by tabs".to_string());
        }
        if self.seen.text_boxes {
            out.push("the Word document's text boxes were placed after its text".to_string());
        }
        if self.seen.hidden_boxes {
            out.push("the Word document's text boxes anchored in hidden or deleted text or in a field's instructions were left out".to_string());
        }
        if self.seen.unread_anchors {
            out.push("the Word document's text boxes whose anchors can't be read were placed, hidden or deleted ones included".to_string());
        }
        for (kind, ((name, notes), placed)) in NOTE_NAMES.iter().zip(&self.notes).zip(self.seen.notes).enumerate() {
            if placed {
                let numbered = notes.numbered_from().map(|n| format!(", numbered from {n}")).unwrap_or_default();
                out.push(format!("the Word document's {name} were placed after its text{numbered}"));
            }
            out.extend(notes.number_warnings(kind));
        }
        for (name, _) in NOTE_NAMES.iter().zip(self.seen.hidden_notes).filter(|(_, hidden)| *hidden) {
            out.push(format!("the Word document's {name} referred to in hidden or deleted text or in a field's instructions were left out"));
        }
        if self.seen.headers {
            out.push("the Word document's headers and footers were placed after its text, each one once".to_string());
        }
        if self.seen.unused_headers {
            out.push("the Word document's headers and footers for first or even pages that no section uses were left out".to_string());
        }
        let names = ["footnotes", "headers and footers", "comments", "endnotes", "text boxes", "text boxes in headers and footers"];
        let [_, _, atn, ..] = fib.stories;
        let [footnotes, endnotes] = self.seen.unread_notes;
        let [boxes, header_boxes] = self.seen.unread_boxes;
        let present = [footnotes, self.seen.unread_headers, atn > 0, endnotes, boxes, header_boxes];
        let stories: Vec<&str> = names.iter().zip(present).filter(|(_, left_out)| *left_out).map(|(name, _)| *name).collect();
        if let Some((last, rest)) = stories.split_last() {
            let list = if rest.is_empty() { (*last).to_string() } else { format!("{} and {last}", rest.join(", ")) };
            out.push(format!("the Word document's {list} were left out"));
        }
        out.extend(self.pictures.warnings());
        out
    }

    /// The character attributes of formatting `c`.
    fn style(&self, c: &Chars) -> CharStyle {
        let mut s = CharStyle::default();
        if let Some(name) = c.font.and_then(|i| self.fonts.get(usize::from(i))).map(|f| &f.name).filter(|n| !n.is_empty()) {
            s.font_family.clone_from(name);
        }
        s.font_style = match (c.bold, c.italic) {
            (true, true) => "Bold Italic",
            (true, false) => "Bold",
            (false, true) => "Italic",
            (false, false) => "Regular",
        }
        .into();
        s.size = (f64::from(c.half_points) / 2.0).clamp(0.1, 1296.0);
        s.baseline_shift = (f64::from(c.shift) / 2.0).clamp(-1296.0, 1296.0);
        if let Some([r, g, b]) = c.color {
            s.fill = Paint::solid(vectorcraft_color::Color::rgb8(r, g, b));
        }
        s.underline = c.underline != 0;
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
        let refused = || {
            bad(
                cmd,
                format!(
                    "the Word document has too much text or formatting to place as type (at most {} paragraphs, {} runs and {} MB of text)",
                    limits::count(MAX_PARAGRAPHS),
                    limits::count(MAX_RUNS),
                    limits::count(text::MAX_TEXT) >> 20
                ),
            )
        };
        if self.full {
            return Err(refused());
        }
        let last = self.pending.take().map_or(self.para, |(para, _)| para);
        self.paras.push(last);
        let mut all: String = self.spans.iter().map(|(s, _)| s.as_str()).collect();
        while self.paras.len() > 1
            && let Some(at) = all.rfind('\n')
            && all.get(at + 1..).is_some_and(|tail| tail.trim().is_empty())
        {
            all.truncate(at);
            self.paras.pop();
        }
        // The blank first paragraph of a document without text is kept.
        if past(all.len(), text::MAX_TEXT) {
            return Err(refused());
        }
        let right = settle(&all, &self.spans, self.paras.iter_mut().map(|p| (&mut p.list, p.marker_tab, p.right_marker)));
        let right_markers = right.into_iter().map(|(i, text, chars)| (i, TextRun::new(text, self.style(&chars)))).collect();
        let mut pictures = self.pictures.take();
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
                pictures.shown.push(picture);
                continue;
            }
            match runs.last_mut() {
                Some(r) if r.style == style && r.inline.is_none() => r.text.push_str(piece),
                _ => runs.push(TextRun::new(piece, style)),
            }
        }
        let paras = self.paras.iter().map(Para::style).collect();
        Ok(Story { runs, paras, right_markers, pictures, one_chunk: false })
    }
}

#[cfg(test)]
mod tests {
    #[cfg(not(target_family = "wasm"))]
    use vectorcraft_doc::source::with_free;

    use super::*;

    #[test]
    fn compressed_text_maps_the_bytes_the_specification_lists() {
        let decoded: String = [b'a', 0x80, 0x82, 0x93, 0x94, 0x9E, 0x9F, 0xE9].map(compressed).iter().collect();
        assert_eq!(decoded, "a\u{80}‚“”\u{9E}Ÿé", "not Windows-1252: 0x80 and 0x9E are themselves");
    }

    #[test]
    fn operands_take_the_size_their_sprm_gives() {
        let mut seen = vec![];
        // sprmCFBold 1, sprmCHps 24, sprmCCv, a variable operand of 2 bytes, then a cut-off Prl.
        let grpprl = [0x35, 0x08, 0x01, 0x43, 0x4A, 24, 0, 0x70, 0x68, 1, 2, 3, 0, 0x2A, 0xC6, 2, 9, 9, 0x43, 0x4A, 1];
        assert!(!each_prl(&grpprl, |sprm, op| seen.push((sprm, op.to_vec()))));
        assert_eq!(seen, [(0x0835, vec![1]), (0x4A43, vec![24, 0]), (0x6870, vec![1, 2, 3, 0]), (0xC62A, vec![9, 9])]);
        // Whole ones, alone and with a byte of 0 after them, and half of a sprm.
        for (end, whole) in [(&[][..], true), (&[0][..], true), (&[0x43][..], false)] {
            assert_eq!(each_prl(&[&grpprl[..18], end].concat(), |_, _| {}), whole, "{end:?}");
        }
    }

    #[test]
    fn blank_text_dropped_at_the_end_of_a_story_does_not_count_toward_the_limit() {
        let sheet = Sheet::default();
        let mut r = Reader::new(&sheet, &[], &[]);
        let bold = Chars { bold: true, ..Chars::default() };
        let mut sizes = vec![];
        // Blank paragraphs after text, a blank story in two runs, then text.
        for story in [&[("a\r\r\r", bold)][..], &[("\u{3000}\r", bold), (" \r\r", Chars::default())], &[("é\r", bold)]] {
            for (text, chars) in story {
                text.chars().for_each(|c| r.character(c, *chars, false));
            }
            r.end_story();
            sizes.push((r.spans.iter().map(|(s, _)| s.as_str()).collect::<String>(), r.len));
        }
        assert_eq!(sizes, [("a".to_string(), 1), ("a".to_string(), 1), ("a\né".to_string(), 4)]);
    }

    /// A file of two chunks may have twice the text of one, when there is the memory for it.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_longer_document_may_have_more_text() {
        let sheet = Sheet::default();
        let long = ["\u{3000}".repeat(text::MAX_TEXT / 3 + 1), "b\r".to_string()].concat();
        let read = |bytes: usize, free: u64| {
            with_free(Some(free), None, || {
                limits::reading(bytes as u64, || {
                    let mut r = Reader::new(&sheet, &[], &[]);
                    long.chars().for_each(|c| r.character(c, Chars::default(), false));
                    r.end_story();
                    r.finish("test").map(|story| story.runs.iter().map(|run| run.text.len()).sum::<usize>())
                })
            })
            .map_err(|e| e.to_string())
        };
        let refused = read(text::MAX_TEXT, 1 << 40).unwrap_err();
        assert!(refused.contains("4 MB of text"), "{refused}");
        assert_eq!(read(text::MAX_TEXT + 1, 1 << 40), Ok(long.len() - 1));
        assert_eq!(read(text::MAX_TEXT + 1, 0), Err(SourceError::Memory.to_string()));
    }

    /// The properties of a second chunk need its memory, those of the first one none.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn more_formatting_properties_than_one_chunk_has_need_free_memory() {
        let read = |free: u64, lists: &[usize]| {
            let spent = with_free(Some(free), None, || {
                limits::reading(text::MAX_TEXT as u64 + 1, || {
                    let mut left = limits::count(MAX_PRL_BYTES);
                    lists.iter().try_for_each(|bytes| spend(&mut left, *bytes, "test"))?;
                    Ok(left)
                })
            });
            spent.map_err(|e| e.to_string())
        };
        assert_eq!(read(0, &[MAX_PRL_BYTES]), Ok(MAX_PRL_BYTES));
        assert_eq!(read(0, &[MAX_PRL_BYTES, 1]), Err(SourceError::Memory.to_string()));
        assert_eq!(read(1 << 40, &[MAX_PRL_BYTES, 1]), Ok(MAX_PRL_BYTES - 1));
        let refused = read(1 << 40, &[MAX_PRL_BYTES, MAX_PRL_BYTES, 1]).unwrap_err();
        assert!(refused.contains("more than 32 MB of formatting properties"), "{refused}");
    }

    /// Blank text longer than the limit is dropped at the end of a story, and refused when text
    /// follows it in the story or when it is kept.
    #[test]
    fn blank_text_past_the_limit_is_refused_only_when_it_is_kept() {
        let sheet = Sheet::default();
        let spaces = "\u{3000}".repeat(text::MAX_TEXT / 3 + 1);
        let read = |stories: &[&str]| {
            let mut r = Reader::new(&sheet, &[], &[]);
            for story in stories {
                story.chars().for_each(|c| r.character(c, Chars::default(), false));
                r.end_story();
            }
            r.finish("test").map(|story| story.runs.iter().map(|run| run.text.as_str()).collect::<String>()).map_err(|e| e.to_string())
        };
        assert_eq!(read(&["a\r", &spaces, "b\r"]).as_deref(), Ok("a\nb"));
        assert_eq!(read(&[&format!("a\r{spaces}\r"), "b\r"]).as_deref(), Ok("a\nb"));
        let [between, before, after] = [format!("a\r{spaces}b\r"), format!("{spaces}b\r"), format!("a{spaces}\r")];
        for kept in [&[between.as_str()][..], &["a\r", before.as_str()], &[after.as_str(), "b\r"]] {
            let refused = read(kept);
            assert!(refused.as_ref().is_err_and(|e| e.contains("4 MB of text")), "{refused:?}");
        }
        // Without a story after it, the main text's own end isn't one: its first paragraph is kept.
        let mut r = Reader::new(&sheet, &[], &[]);
        spaces.chars().for_each(|c| r.character(c, Chars::default(), false));
        assert!(!r.full);
        assert!(r.finish("test").is_err_and(|e| e.to_string().contains("4 MB of text")));
    }

    #[test]
    fn symbols_count_toward_the_limit_on_text_and_split_no_other_runs() {
        let sheet = Sheet::default();
        let fonts = [Font { name: "Wingdings".into(), symbols: true }];
        let mut r = Reader::new(&sheet, &fonts, &[]);
        let symbol = Chars { special: true, symbol: Some((0, 0xF0A7)), ..Chars::default() };
        // Text with a symbol's property that isn't marked as one is in one run with the text after it.
        r.character('a', Chars { special: false, ..symbol }, false);
        r.character('b', Chars::default(), false);
        assert_eq!((r.spans.len(), r.len, r.seen.unmarked_symbols), (1, 2, true));
        // As many symbols as fit, of three bytes each, are one run.
        let most = (text::MAX_TEXT - 2) / 3;
        (0..most).for_each(|_| r.character('(', symbol, false));
        assert_eq!((r.spans.len(), r.len, r.full), (2, 2 + 3 * most, false));
        r.character('(', symbol, false);
        assert!(r.full);
    }

    #[test]
    fn a_blank_story_past_the_limits_is_dropped_and_text_past_them_is_refused() {
        let sheet = Sheet::default();
        let (plain, bold) = (Chars::default(), Chars { bold: true, ..Chars::default() });
        // Main texts two bytes and one run short of a limit, the last run bold.
        let text = vec![("a".repeat(text::MAX_TEXT - 2), bold)];
        let runs = (1..MAX_RUNS).map(|i| ("a".to_string(), if i % 2 == 0 { plain } else { bold })).collect();
        for (limit, main) in [("text", text), ("runs", runs)] {
            let mut r = Reader::new(&sheet, &[], &[]);
            r.len = main.iter().map(|(s, _)| s.len()).sum();
            r.spans = main;
            let before = (r.len, r.spans.len());
            // The end of the main text, a blank story past the limit, one that ends at it, one past it.
            let mut full = vec![];
            let mut blank = None;
            for story in [&[('\r', bold)][..], &[('\u{3000}', plain), (' ', bold), ('\r', plain)], &[('b', plain), ('\r', bold)], &[('c', plain)]] {
                story.iter().for_each(|&(c, chars)| r.character(c, chars, false));
                r.end_story();
                full.push(r.full);
                if full.len() == 2 {
                    blank = Some((r.len, r.spans.len()));
                }
            }
            assert_eq!((blank, full), (Some(before), vec![false, false, false, true]), "{limit}");
        }
    }
}
