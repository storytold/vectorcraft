//! Encapsulated PostScript and `.ai` files read: the reading half of `vectorcraft-eps`.
//!
//! [`import()`] reads EPS and PostScript files: the native document when the file carries one
//! is [`native`]'s job; other files are run through a small PostScript interpreter, or come in as
//! their TIFF preview. [`import_ai`] and the `ai_*` functions read the editing copy of the art a
//! PDF-compatible `.ai` file carries.
//!
//! The writers are in `vectorcraft-eps`, which depends on this crate, exports what it reads again and
//! checks what it writes against the reader here. The modules both halves use are here too:
//!
//! - [`mod@import`]: the PostScript interpreter and the `.ai` reader.
//! - [`dcs`]: DCS files, an EPS file with one program per printing plate, read for placing.
//! - [`ps`]: numbers, strings, paths and the data encodings (ASCII85, run-length, Flate).
//! - [`tiff`]: the TIFF preview.
//! - [`latin`]: the character codes of legacy type.
//! - [`ink_names`]: the shortened names PostScript pages give spot inks with long names.
//! - [`ai_ops`]: the path and line style operators the two `.ai` writers write.
//! - [`ai_graph`]: the records of a live graph those two write around its group, and what the reader
//!   checks a graph's art against.
//! - [`gradient_key`]: the key those two find gradient definitions by.
//! - [`ai_editing`] and [`legacy_ai`]: the names and marks by which the reader knows the writers' data.
//! - [`symbol_guides`]: symbols' 9-slice guides as `.ai` files hold them.
#![doc(test(attr(deny(unsafe_code))))]

pub mod ai_editing;
pub mod ai_graph;
pub mod ai_ops;
pub mod dcs;
pub mod gradient_key;
pub mod import;
pub mod ink_names;
pub mod latin;
pub mod legacy_ai;
pub mod ps;
pub mod symbol_guides;
pub mod tiff;

#[cfg(any(test, feature = "work-count"))]
pub use import::blend_work;
pub use import::{
    AiLayers, Imported, LINKED_PAGE_PICTURES, LINKED_PLACEHOLDERS, LINKED_PREVIEWS, NameEncoding, POSTSCRIPT_ERRORS, PageFonts, STYLES_UNREAD,
    ai_alone, ai_alone_decoded, ai_alone_decoded_with_fonts, ai_alone_on_page, ai_alone_on_page_decoded, ai_alone_with, ai_layers_alone,
    ai_layers_alone_decoded, ai_layers_alone_decoded_with_fonts, ai_named_artboard, ai_opened_artboard, ai_opened_artboard_decoded,
    decode_ai_private, family_style, import, import_ai, import_names, import_trusting, import_with, is_graphic_style_tile_loss, is_loss,
    is_page_picture, layered_ai, layered_ai_from, layered_ai_with_mismatch, page, page_picture_key, page_widths_note,
};

#[cfg(any(test, feature = "work-count"))]
std::thread_local! {
    static AI_LIMITS: std::cell::Cell<Option<(u64, u64)>> = const { std::cell::Cell::new(None) };
    static AI_DECODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Included EPS files parsed by open checks on this thread.
    pub(crate) static INCLUDED_EPS_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Run an import with small decoded-byte allowances so tests need no multi-GiB allocation.
#[cfg(any(test, feature = "work-count"))]
pub fn with_ai_decode_limits<T>(ordinary: u64, ceiling: u64, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<(u64, u64)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            AI_LIMITS.set(self.0);
        }
    }
    let _restore = Restore(AI_LIMITS.replace(Some((ordinary, ceiling))));
    run()
}

/// Attempts to decode an editing copy on this thread, including failed attempts.
#[cfg(any(test, feature = "work-count"))]
pub fn ai_decodes() -> usize {
    AI_DECODES.get()
}

/// Included EPS files parsed by open checks on this thread, for tests that count work instead of timing it.
#[cfg(any(test, feature = "work-count"))]
pub fn included_eps_reads() -> usize {
    INCLUDED_EPS_READS.with(std::cell::Cell::get)
}

/// An image the caller rendered: straight (not premultiplied) RGBA, row by row from the top.
#[derive(Clone, Debug, Default)]
pub struct Raster {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Comment lines that start a data section the file carries (`%VectorCraft_BeginData: <name>`)
/// and end it; between them, ASCII85 lines after `% `.
pub const BEGIN_DATA: &str = "%VectorCraft_BeginData: ";
/// The line that ends a data section (see [`BEGIN_DATA`]).
pub const END_DATA: &str = "%VectorCraft_EndData";
/// The data section of the native document.
pub const NATIVE: &str = "native";
/// The data section of the thumbnail.
pub const THUMBNAIL: &str = "thumbnail";
/// Largest native document [`native`] inflates (bytes).
const MAX_NATIVE: u64 = 1 << 30;

/// The bytes of data section `name` in the PostScript `ps`, when it has one that decodes.
fn read_data(ps: &[u8], name: &str) -> Option<Vec<u8>> {
    let text = String::from_utf8_lossy(ps);
    let mut lines = text.lines();
    lines.find(|l| l.strip_prefix(BEGIN_DATA).is_some_and(|n| n.trim() == name))?;
    let mut encoded = String::new();
    for l in lines {
        if l.starts_with(END_DATA) {
            return ps::ascii85_decode(&encoded);
        }
        encoded.push_str(l.strip_prefix('%').unwrap_or(l));
    }
    None
}

pub use craft_eps::{DOS_HEADER, DOS_MAGIC, Sections, is_eps};

/// `ps` behind a binary header, followed by the TIFF preview `tiff`.
pub fn dos_eps(ps: &[u8], tiff: &[u8]) -> Result<Vec<u8>, String> {
    craft_eps::wrap(ps, Some(tiff), None).map_err(|e| e.to_string())
}

/// The sections of an EPS file: its PostScript and its TIFF preview (binary header), or the whole
/// file as PostScript. `None` when a binary header points outside the file.
pub fn sections(bytes: &[u8]) -> Option<(&[u8], Option<&[u8]>)> {
    let s = craft_eps::sections(bytes).ok()?;
    Some((s.postscript, s.tiff))
}

/// The Windows metafile preview behind an EPS file's binary header, if it has one.
pub fn metafile_preview(bytes: &[u8]) -> Option<&[u8]> {
    craft_eps::sections(bytes).ok()?.metafile
}

/// The native document an EPS file VectorCraft wrote carries, if any.
pub fn native(bytes: &[u8]) -> Option<Vec<u8>> {
    let (ps, _) = sections(bytes)?;
    ps::inflate(&read_data(ps, NATIVE)?, MAX_NATIVE)
}

/// Does the EPS file carry a native document (readable or not)?
pub fn has_native(bytes: &[u8]) -> bool {
    let marker = format!("{BEGIN_DATA}{NATIVE}");
    sections(bytes).is_some_and(|(ps, _)| ps.windows(marker.len()).any(|w| w == marker.as_bytes()))
}

/// Whether an EPS we wrote carries an additional editing section after its printing program.
pub fn has_editable_eps_data(bytes: &[u8]) -> bool {
    sections(bytes).is_some_and(|(ps, _)| {
        let mut lines = ps.split(|byte| *byte == b'\n').map(|line| line.strip_suffix(b"\r").unwrap_or(line));
        let mut printing_end = false;
        lines.any(|line| {
            let found = printing_end && line == b"%AI9_PrivateDataBegin";
            printing_end = line == b"%AI9_PrintingDataEnd";
            found
        })
    })
}

/// The PNG thumbnail an EPS file VectorCraft wrote carries, if any.
pub fn thumbnail(bytes: &[u8]) -> Option<Vec<u8>> {
    read_data(sections(bytes)?.0, THUMBNAIL)
}
