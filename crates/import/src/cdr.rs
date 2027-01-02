//! `.cdr` drawings of versions 1 to 27 (`.cdr`, and `.cdt` templates): the pages, layers,
//! guidelines, groups, curves, rectangles, ellipses, arcs and polygons with uniform and fountain
//! fills, two-color pattern, vector pattern, bitmap and texture fills and outlines, bitmaps,
//! artistic text as point type or type on a path and paragraph text as area type, blends, hidden and
//! locked object states, fill rules, uniform and graded transparency, and flat drop shadows with
//! their hidden state. VectorCraft maps what `craft-cdr` reads to editable art. Pages become
//! artboards side by side; layers of the same name on different pages become one layer where the
//! pages stack them in the same order. What the reader leaves out is listed in the warnings, one
//! line for each kind ([`note`]). `.cmx` exchange
//! files with 32-bit coordinates are mapped the same way, with their own warnings ([`cmx_note`]).

use std::collections::HashMap;
use std::sync::Arc;

use craft_cdr::model::{self as cd, LayerKind};
use craft_cdr::{Limits, ReadAt, ReadError, Warning};
use kurbo::{Affine, Rect};
use vectorcraft_doc::node::SAVE_LIMITS;
use vectorcraft_doc::source::{Chunks, OpenFile, Source, SourceError};
use vectorcraft_doc::{Artboard, ColorMode, Document, Guide, LayerColor, Node, NodeKind};

use super::load::err;
use crate::blend_depth::{UNBLENDED, unblend_deep};
use crate::{EngineError, Result};

mod arrows;
mod bitmaps;
mod blends;
mod effects;
mod fountain;
mod portion;
mod room;
mod shapes;
mod text;
mod tiles;
mod vector_tiles;
use portion::{CHUNK_BYTES, MemoryCheck, Portion};
pub use text::line_height;

const UNSUPPORTED_OBJECTS: &str = concat!(
    "CDR drop shadows, extrusions, blends of versions before 9, text of versions before 7 and other objects VectorCraft ",
    "doesn't read yet were left out, or blend settings (how the steps spread along a path) or text formatting it doesn't read ",
    "yet (some places of text on a path, shifted or turned characters, character and word spacing, indents, decorations and ",
    "multibyte characters) was not kept"
);
const SHADOWS_LEFT_OUT: &str = "CDR drop shadows that fall away from their object, are farther off or softer than a Drop Shadow effect draws, are a second shadow of one object or are past the import limits were left out";
const SHADOW_INKS: &str = "Registration and spot colors in CDR drop shadows were converted to process colors";
const BLENDS_APPROXIMATED: &str = concat!(
    "CDR blends opened without the turns, hue sweeps and paths a live blend can't follow, their uneven steps were approximated, ",
    "and text and bitmaps with both a drop shadow and a blend mode blend as groups"
);
const BLENDS_SPLIT: &str =
    "CDR blends with different settings between their objects opened as separate blends, with a hidden copy of the object they share";
const BLENDS_FILLED: &str =
    "the steps of CDR blends between a closed object and an open curve with a hidden fill come from a hidden copy of the curve that shows the fill";
const BLEND_STEP_LOCKS_LOST: &str = "locks on CDR blend steps were dropped where a key object was unlocked";
const BLEND_SHADOWS: &str = "the steps of CDR blends next to an object with a drop shadow cast it too";
const BLEND_STEPS_LOST: &str = "steps of some CDR blends were left out: they are hidden while the objects show, an object was left out or is past the import limits, or a live blend can't draw as many";
const UNSUPPORTED_FILLS: &str = concat!(
    "CDR conical or square fountain fills, hue sweeps, radial fountain fills whose axes are not square, fountain fills before ",
    "version 13 or on text or bitmaps and PostScript fills were left out, and so were two-color pattern, vector pattern, ",
    "bitmap and texture fills on text and bitmaps, in versions before 6, without a picture VectorCraft reads or past the ",
    "import limits, and fills inside a vector pattern that are not uniform; tiles that the drawing shifts, mirrors or changes ",
    "with their object were opened as plain tiles"
);
const FOUNTAIN_APPROXIMATED: &str = "Some CDR fountain fill placements or midpoints were approximated";
/// Shown when a fill was hidden and the drawing has no setting for the fills of open curves that the
/// reader knows.
pub(crate) const OPEN_FILLS_HIDDEN: &str = concat!(
    "the fills of CDR open curves were hidden, because the drawing doesn't say whether it shows them: ",
    "Show All Hidden Attributes in the Appearance panel shows them"
);
const UNKNOWN_COLORS: &str = "colors in CDR color models VectorCraft doesn't read were opened as black";
const SPOT_LOOKS: &str = "CDR library colors that the drawing stores only by number were opened as black spot colors";
const ARROWHEADS: &str = "CDR outline arrowheads were left out";
const ENVELOPES: &str = "CDR envelopes were not applied, and the shapes under them keep their outlines";
pub(crate) const LENSES: &str = "CDR lenses, graded transparency of other kinds or versions or on text or bitmaps, and other object transparency were not applied, and the objects they are on show opaque";
const TOO_DEEP: &str = "parts of the drawing nested too deeply, or past the import limits, were left out";
/// Shown for `.cdr` and `.cmx` files alike.
const LITTLE_MEMORY: &str = "there isn't enough free memory for the whole drawing, so more of it may be left out than with more memory";
/// Shown for `.cdr` and `.cmx` files alike.
const TOO_LARGE_TO_SAVE: &str =
    "the drawing has more objects or path points than VectorCraft reads back from its own files: save a copy in another format";
const DAMAGED: &str = "damaged parts of the drawing were left out";
/// Shown only when a PowerClip frame lost all it clips: the reader counts the frames whose contents
/// it left out, and the mapping notes the frames whose contents it could not place or store.
const EMPTY_FRAMES: &str = "CDR PowerClip frames whose contents were left out opened empty";
const PAGES_CUT: &str = "CDR pages longer than 163,830 pt were opened at that length, and art near their edges lies outside the artboard";
const PAGES_ENLARGED: &str = "CDR pages with a side shorter than 1 pt were opened with that side 1 pt long";
const BITMAPS_CUT: &str = "CDR bitmaps past the import limits, placed outside the document's range or too large to store, were left out";
const PATTERN_INKS: &str = "CDR two-color patterns too detailed to open as paths became images, with their CMYK and spot colors as RGB";
const TEXT_STROKES: &str = "outlines on stretched or skewed CDR text were approximated, and their width varies around the characters";
const TEXT_REPAIRED: &str = "CDR text with a damaged frame or size was kept: it opened as point type or at 12 pt";
const TEXT_STRAIGHT: &str = concat!(
    "CDR text on a path was opened straight where it has several lines or a frame, is slanted or mirrored, lies past the ends ",
    "of its path or has no path that can hold it within the import limits"
);
/// Shown for `.cdr` and `.cmx` files alike.
const SPOTS_CUT: &str = "spot colors past the import limits were opened as process colors";
/// Shown for `.cdr` and `.cmx` files alike.
pub(crate) const THIN_HEADS: &str = "arrowheads on lines thinner than 0.25 pt were drawn as large as on a line of 0.25 pt";

const CMX_UNSUPPORTED_OBJECTS: &str =
    "CMX text, images, rectangles, ellipses, clipping paths and other objects VectorCraft doesn't read yet were left out";
const CMX_UNSUPPORTED_FILLS: &str = "CMX fills other than uniform colors were left out";
const CMX_UNKNOWN_COLORS: &str = "colors in CMX color models VectorCraft doesn't read were opened as black";
const CMX_SPOT_LOOKS: &str = "CMX library colors that the file stores only by number were opened as black spot colors";
const CMX_ARROWHEADS: &str = "CMX outline arrowheads were left out";
/// Shown while CMX export writes arrowheads as filled outlines, so that a save over the file asks.
const CMX_ARROWHEADS_FLATTEN: &str = "saving this file as CMX again turns its arrowheads into plain shapes";
const CMX_LENSES: &str = "CMX lenses were not applied";
const CMX_PAGES_CUT: &str = "CMX pages longer than 163,830 pt were opened at that length, and art near their edges lies outside the artboard";
const CMX_PAGES_ENLARGED: &str = "CMX pages with a side shorter than 1 pt were opened with that side 1 pt long";
const CMX_BITMAPS_CUT: &str = "CMX bitmaps past the import limits, placed outside the document's range or too large to store, were left out";

/// What reading a drawing left out or changed, for each kind the reader reports.
fn note(w: Warning) -> &'static str {
    match w {
        Warning::UnsupportedObjects => UNSUPPORTED_OBJECTS,
        Warning::UnsupportedFills => UNSUPPORTED_FILLS,
        Warning::UnknownColors => UNKNOWN_COLORS,
        Warning::SpotLooks => SPOT_LOOKS,
        Warning::Arrowheads => ARROWHEADS,
        Warning::Envelopes => ENVELOPES,
        Warning::Lenses => LENSES,
        Warning::TooDeep => TOO_DEEP,
        Warning::Damaged => DAMAGED,
    }
}

/// What reading a `.cmx` file left out or changed. The reader reports no envelopes in one.
fn cmx_note(w: Warning) -> &'static str {
    match w {
        Warning::UnsupportedObjects | Warning::Envelopes => CMX_UNSUPPORTED_OBJECTS,
        Warning::UnsupportedFills => CMX_UNSUPPORTED_FILLS,
        Warning::UnknownColors => CMX_UNKNOWN_COLORS,
        Warning::SpotLooks => CMX_SPOT_LOOKS,
        Warning::Arrowheads => CMX_ARROWHEADS,
        Warning::Lenses => CMX_LENSES,
        Warning::TooDeep => TOO_DEEP,
        Warning::Damaged => DAMAGED,
    }
}

/// The page size used when neither the page nor the document settings give one: US Letter,
/// VectorCraft's own choice.
const FALLBACK_PAGE: (f64, f64) = (612.0, 792.0);
/// The layer that holds guidelines at angles other than horizontal and vertical, as guide paths.
const GUIDES_LAYER: &str = "Guides";
/// The hidden layer that holds hidden guidelines.
const HIDDEN_GUIDES_LAYER: &str = "Hidden guides";
/// The most pages read, as artboards: the most a new document may have.
const MAX_PAGES: usize = crate::MAX_ARTBOARDS as usize;
/// The shortest page side, in points.
const MIN_PAGE_SIDE: f64 = 1.0;
/// The longest page side, in points: the side of a large canvas's drawing area.
const MAX_PAGE_SIDE: f64 = 16383.0 * 10.0;
/// The gap between pages laid side by side, in points.
const PAGE_GAP: f64 = 36.0;
/// The most objects, subpaths, path segments and dashes, and text paragraphs, runs, text bytes and
/// font name bytes, copied from master layers onto pages, all pages together: the `.af` importer's
/// budget for its master pages (`affinity/master_copies.rs`), for each chunk of the drawing. Text paths
/// have their own limit.
const MAX_MASTER_COPIES: usize = 1 << 23;
/// The most guides and guide paths made for each chunk of the drawing, the master page's copied onto
/// every page included.
const MAX_GUIDES: usize = 100_000;
/// The most layers made from the master page's and the pages' layers: VectorCraft's own limit.
const MAX_LAYERS: usize = 10_000;
/// The most spot colors kept as swatches: VectorCraft's own limit. The others become process colors.
const MAX_SPOTS: usize = 10_000;
/// The bytes of one point of a curve in a `.cmx` file: two coordinates of 4 bytes and its type.
const CMX_POINT_BYTES: usize = 9;
/// The fewest bytes a curve or group takes in a `.cmx` file: a curve has a header of 4 bytes and at
/// least two points, and a group takes more.
const CMX_OBJECT_BYTES: usize = 4 + 2 * CMX_POINT_BYTES;
/// The points of one coordinate unit, 0.1 µm, of the `.cmx` files that `craft_cdr::write_cmx` writes.
const CMX_UNIT: f64 = 1e-7 / 0.0254 * 72.0;
/// The coordinate units per point, as `craft_cdr::write_cmx` computes them before it rounds a length.
const CMX_UNITS_PER_PT: f64 = 0.0254 / 72.0 / 1e-7;

/// The length or coordinate `v` as it is read back from a written `.cmx` file: in whole units.
fn as_written(v: f64) -> f64 {
    (v * CMX_UNITS_PER_PT).round() * CMX_UNIT
}

/// Is `bytes` a `.cdr` drawing this importer reads?
pub fn is_cdr(bytes: &[u8]) -> bool {
    craft_cdr::is_cdr(bytes)
}

/// [`is_cdr`] for a file on disk. Of a zipped drawing it reads the directory at the end and the headers
/// of its members. The answer holds for the file at the path: one that changed since it was opened is an
/// error.
pub fn is_cdr_file(file: &OpenFile) -> std::result::Result<bool, SourceError> {
    let source = Source::File(file);
    let is = craft_cdr::is_cdr_from(&InParts { file: source, memory: None })?;
    // The read of the drawing reports the progress.
    vectorcraft_doc::cancel::quiet(|| source.finish())?;
    Ok(is)
}

/// What `craft-cdr` calls the only limit it refuses a drawing for that doesn't grow with the chunks.
const MEMBERS_LIMIT: &str = "package member count";

/// A file that `craft-cdr` reads in ranges.
struct InParts<'a> {
    file: Source<'a>,
    /// Set when the reads check the free memory.
    memory: Option<MemoryCheck>,
}

impl ReadAt for InParts<'_> {
    fn len(&self) -> u64 {
        self.file.len()
    }

    fn read_at(&self, offset: u64, out: &mut [u8]) -> std::io::Result<()> {
        if let Some(memory) = &self.memory {
            // The reader has the memory for `out` by now.
            memory.take(out.len() as u64, 0).map_err(std::io::Error::other)?;
        }
        std::io::Read::read_exact(&mut self.file.reader(offset), out)
    }
}

/// What `whole` reads from the bytes of a file in memory, or `parts` from one that is on disk or gets the
/// limits of more than one chunk, within the limits of its `portion`. An error of the file itself is that
/// of its [`Source`]; `refused` tells what is wrong with a drawing that can't be read.
fn read_drawing<T>(
    file: Source<'_>,
    portion: Portion,
    whole: fn(&[u8], Limits) -> std::result::Result<T, craft_cdr::Error>,
    parts: fn(&dyn ReadAt, Limits) -> std::result::Result<T, ReadError>,
    refused: fn(craft_cdr::Error) -> EngineError,
) -> Result<T> {
    let limits = portion.limits(usize::try_from(file.len()).unwrap_or(usize::MAX));
    let read = match file {
        Source::Borrowed(_) | Source::Shared(_) if !portion.is_checked() => whole(file.head(), limits).map_err(ReadError::File),
        _ => parts(&InParts { file, memory: portion.is_checked().then(MemoryCheck::default) }, limits),
    };
    read.map_err(|e| read_error(e, portion, refused))
}

/// The import's error for `e`: the memory error where memory ran out or gave the drawing smaller limits, and
/// `refused`'s for a drawing that can't be read.
fn read_error(e: ReadError, portion: Portion, refused: fn(craft_cdr::Error) -> EngineError) -> EngineError {
    match e {
        ReadError::Source(e) if e.kind() == std::io::ErrorKind::OutOfMemory => SourceError::Memory.into(),
        ReadError::Source(e) => SourceError::from(e).into(),
        // With more free memory the drawing would have got more, but no more members.
        ReadError::File(craft_cdr::Error::Limit(what)) if portion.short && what != MEMBERS_LIMIT => SourceError::Memory.into(),
        ReadError::File(why) => refused(why),
    }
}

#[cfg(test)]
#[test]
fn read_errors_distinguish_memory_from_file_limits() {
    use std::io::{Error, ErrorKind};

    let refused = |why: craft_cdr::Error| err(format!("drawing refused ({why})"));
    let memory = SourceError::Memory.to_string();
    let mut portion = Portion::default();
    for short in [false, true] {
        portion.short = short;
        for e in [Error::other(SourceError::Memory), Error::from(ErrorKind::OutOfMemory)] {
            assert_eq!(read_error(ReadError::Source(e), portion, refused).to_string(), memory);
        }
        for what in ["inflated size", MEMBERS_LIMIT] {
            let limit = craft_cdr::Error::Limit(what);
            let expected = if short && what == "inflated size" { memory.clone() } else { refused(limit).to_string() };
            let got = read_error(ReadError::File(craft_cdr::Error::Limit(what)), portion, refused);
            assert_eq!(got.to_string(), expected);
        }
    }
}

#[cfg(test)]
#[test]
fn the_reader_reports_the_package_member_limit() {
    use craft_cdr::synth;

    let package = synth::sample_file(1400, false);
    let read = craft_cdr::read(&package, Limits { members: 0, ..Limits::default() });
    assert!(matches!(read, Err(craft_cdr::Error::Limit(MEMBERS_LIMIT))));
}

#[cfg(all(test, not(target_family = "wasm")))]
#[test]
fn a_read_in_parts_fails_when_the_memory_check_is_due() {
    use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

    let memory = MemoryCheck::default();
    memory.take(portion::CHECK_BYTES - 1, 0).unwrap();
    let parts = InParts { file: Source::Borrowed(b"x"), memory: Some(memory) };
    let got = with_free(Some(SPARE_MEMORY - 1), None, || parts.read_at(0, &mut [0]));
    assert!(matches!(got.map_err(SourceError::from), Err(SourceError::Memory)));
}

/// [`import_from`] of a file in memory.
pub fn import(bytes: &[u8]) -> Result<(Document, Vec<String>)> {
    import_from(Source::Borrowed(bytes))
}

/// The drawing of a `.cdr` or `.cdt` file, with its warnings. Of a file on disk, only the parts that the
/// drawing needs are read, or all of one of version 1 or 2. The caller runs [`Source::finish`] after it,
/// also after an error. The import limits hold for each 64 MB of the file, as far as the free memory goes.
pub fn import_from(file: Source<'_>) -> Result<(Document, Vec<String>)> {
    import_in_chunks(file, CHUNK_BYTES)
}

/// [`import_from`] with the import limits for each `chunk_bytes` of the file.
pub(crate) fn import_in_chunks(file: Source<'_>, chunk_bytes: u64) -> Result<(Document, Vec<String>)> {
    let portion = Portion::of(file.len(), chunk_bytes)?;
    let read = read_drawing(file, portion, craft_cdr::read_with_effects, craft_cdr::read_with_effects_from, |e| match e {
        craft_cdr::Error::Version(v) => {
            let version = v / 100;
            err(format!("CDR {version} drawings can't be opened: VectorCraft reads versions 1 to 27"))
        }
        why => err(format!("this CDR drawing can't be read ({why})")),
    })?;
    let effects = (read.blends.as_slice(), read.shadows.as_slice());
    let (doc, mut warnings, frames_emptied) = build(&read.drawing, effects, portion, note, (PAGES_CUT, PAGES_ENLARGED), BITMAPS_CUT, None)?;
    if read.drawing.left_out.emptied_clips > 0 || frames_emptied {
        warnings.push(EMPTY_FRAMES.to_string());
    }
    Ok((doc, warnings))
}

/// Is `bytes` a `.cmx` file, of any byte order or coordinate size?
pub fn is_cmx(bytes: &[u8]) -> bool {
    craft_cdr::is_cmx(bytes)
}

/// [`import_cmx_from`] of a file in memory.
pub fn import_cmx(bytes: &[u8]) -> Result<(Document, Vec<String>)> {
    import_cmx_from(Source::Borrowed(bytes))
}

/// A `.cmx` file with 32-bit coordinates: its pages, layers, groups and curves with uniform fills
/// and outlines, mapped as a `.cdr` drawing's are, except that open curves always show their fills.
/// Of a file on disk, only the parts that the drawing needs are read. The caller runs
/// [`Source::finish`] after it, also after an error. The import limits hold for each 64 MB of the
/// file, as far as the free memory goes.
pub fn import_cmx_from(file: Source<'_>) -> Result<(Document, Vec<String>)> {
    import_cmx_in_chunks(file, CHUNK_BYTES)
}

/// [`import_cmx_from`] with the import limits for each `chunk_bytes` of the file.
pub(crate) fn import_cmx_in_chunks(file: Source<'_>, chunk_bytes: u64) -> Result<(Document, Vec<String>)> {
    let refused = |why: craft_cdr::Error| err(format!("this CMX file can't be read ({why})"));
    let portion = Portion::of(file.len(), chunk_bytes)?;
    let d = read_drawing(file, portion, craft_cdr::read_cmx, craft_cdr::read_cmx_from, refused)?;
    let page_notes = (CMX_PAGES_CUT, CMX_PAGES_ENLARGED);
    let (doc, warnings, _) = build(&d, (&[], &[]), portion, cmx_note, page_notes, CMX_BITMAPS_CUT, Some(CMX_ARROWHEADS_FLATTEN))?;
    Ok((doc, warnings))
}

/// What the import of a written `.cmx` file makes of its pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CmxPages {
    /// It keeps every page and layer, and all the art is in the document's range.
    pub whole: bool,
    /// It opens a page with a side shorter than 1 pt at 1 pt, or one longer than 163,830 pt at 163,830 pt.
    pub resized: bool,
}

/// How the pages of the `.cmx` file that `craft_cdr::write_cmx` makes of `d` open. `d` holds only what the
/// file will hold: no hidden layers, and only curves and groups of curves. This frees its art.
pub fn cmx_pages_opened(mut d: cd::Drawing) -> CmxPages {
    // The rounded widths of many pages can add up to more than the document has room for.
    for (w, h) in d.pages.iter_mut().filter_map(|p| p.size.as_mut()).chain(d.page_size.as_mut()) {
        (*w, *h) = (as_written(*w), as_written(*h));
    }
    // The import of the pages without their art finds a page that has no place here.
    let Layout { placed, cut, enlarged, .. } = place_pages(&d);
    let resized = cut || enlarged;
    let mut art = d.pages.iter().zip(&placed).flat_map(|(page, p)| page.layers.iter().map(move |l| (&l.objects, p.to_doc)));
    if !art.all(|(objects, to_doc)| shapes::all_written_in_range(objects, to_doc)) {
        return CmxPages { whole: false, resized };
    }
    for l in d.pages.iter_mut().flat_map(|p| &mut p.layers) {
        l.objects = Vec::new();
    }
    let mut b = shapes::Builder::in_chunks(Chunks::default());
    b.document(&d);
    CmxPages { whole: !b.notes.contains(&Warning::TooDeep), resized }
}

/// Whether [`import_cmx`] has room for every object and anchor of `bytes`, a `.cmx` file that
/// `craft_cdr::write_cmx` wrote within the default [`Limits`].
pub fn cmx_opens_whole(bytes: &[u8]) -> bool {
    cmx_opens_within(bytes, room::Room::FULL.anchors, room::Room::FULL.objects)
}

/// [`cmx_opens_whole`] for a document that may hold `anchors` anchors and `objects` objects besides its
/// layers. `bytes` is only read when it is long enough to hold more than that; when it is read and is not
/// a valid `.cmx` file, this is false.
pub fn cmx_opens_within(bytes: &[u8], anchors: usize, objects: usize) -> bool {
    let limits = Limits::default();
    // The file's length bounds its anchors and objects, so a small file is not read.
    let most_anchors = limits.coordinates.min(bytes.len() / CMX_POINT_BYTES);
    let most_objects = limits.objects.min(bytes.len() / CMX_OBJECT_BYTES);
    if most_anchors <= anchors && most_objects <= objects {
        return true;
    }
    craft_cdr::read_cmx(bytes, limits).is_ok_and(|d| {
        let takes = room::Room::of_curves(d.pages.iter().flat_map(|p| &p.layers).flat_map(|l| &l.objects));
        takes.anchors <= anchors && takes.objects <= objects
    })
}

/// Maps a `.cdr` file within the given limits and returns the document and the mapping's own notes.
/// Reader warnings are excluded. The `objects` limit excludes layers.
#[cfg(test)]
pub(crate) fn document_within(bytes: &[u8], anchors: usize, objects: usize) -> (Document, Vec<Warning>) {
    let d = craft_cdr::read(bytes, Limits::default()).unwrap();
    let mut b = shapes::Builder::new();
    b.room = room::Room { anchors, objects };
    let doc = b.document(&d);
    (doc, b.notes)
}

/// The document of `d` with its `blends` and `shadows`, one warning for each kind of content left out
/// or changed, and whether a container was left clipping nothing because the mapping left out its
/// contents. `pages_cut` and `pages_enlarged` are the warnings of a drawing with a page side past the
/// longest or the shortest. `with_arrowheads` is the warning of a drawing that opens with arrowheads. An error when
/// the memory ran out.
fn build(
    d: &cd::Drawing,
    (blends, shadows): (&[cd::BlendChain], &[cd::DropShadow]),
    portion: Portion,
    note: fn(Warning) -> &'static str,
    (pages_cut, pages_enlarged): (&str, &str),
    bitmaps_cut: &str,
    with_arrowheads: Option<&str>,
) -> Result<(Document, Vec<String>, bool)> {
    let mut b = shapes::Builder::in_chunks(portion.chunks);
    b.checks_memory = portion.is_checked();
    b.blends = blends::chains(d, blends);
    b.shadows = effects::shadows(d, shadows);
    let mut doc = b.document(d);
    if b.no_memory {
        return Err(SourceError::Memory.into());
    }
    let mut warnings: Vec<String> = Vec::new();
    for w in d.warnings.iter().chain(&b.notes) {
        if !warnings.iter().any(|x| x == note(*w)) {
            warnings.push(note(*w).to_string());
        }
    }
    if may_have_left_more_out(portion, &d.warnings, &b, &doc) {
        warnings.push(LITTLE_MEMORY.to_string());
    }
    let resized = [(b.pages_cut, pages_cut), (b.pages_enlarged, pages_enlarged)];
    warnings.extend(resized.into_iter().filter(|(shown, _)| *shown).map(|(_, warning)| warning.to_string()));
    if b.bitmaps_left_out > 0 {
        warnings.push(bitmaps_cut.to_string());
    }
    if b.spots_cut {
        warnings.push(SPOTS_CUT.to_string());
    }
    if b.pattern_inks_lost {
        warnings.push(PATTERN_INKS.to_string());
    }
    if b.text_strokes_approximated {
        warnings.push(TEXT_STROKES.to_string());
    }
    if b.text_repaired {
        warnings.push(TEXT_REPAIRED.to_string());
    }
    if b.text_straightened {
        warnings.push(TEXT_STRAIGHT.to_string());
    }
    if b.fountain_approximated {
        warnings.push(FOUNTAIN_APPROXIMATED.to_string());
    }
    if b.open_fills_hidden && d.open_curves_filled.is_none() {
        warnings.push(OPEN_FILLS_HIDDEN.to_string());
    }
    if b.shadows_left_out {
        warnings.push(SHADOWS_LEFT_OUT.to_string());
    }
    if b.shadow_inks_lost {
        warnings.push(SHADOW_INKS.to_string());
    }
    warnings.extend(blend_warnings(&mut b, &mut doc));
    if b.thin_heads {
        warnings.push(THIN_HEADS.to_string());
    }
    if let Some(warning) = with_arrowheads.filter(|_| b.arrows.any()) {
        warnings.push(warning.to_string());
    }
    doc.limit_depth_noting(&mut warnings);
    if b.is_too_large_to_save(&doc, SAVE_LIMITS) {
        warnings.push(TOO_LARGE_TO_SAVE.to_string());
    }
    Ok((doc, warnings, b.frames_emptied))
}

/// Whether more memory might have let the drawing keep more of its contents.
fn may_have_left_more_out(portion: Portion, warnings: &[Warning], b: &shapes::Builder, doc: &Document) -> bool {
    portion.short
        && (warnings.contains(&Warning::TooDeep)
            || b.notes.contains(&Warning::TooDeep)
            || b.text_straightened
            || b.bitmaps_left_out > 0
            || b.recolored_cut
            || b.pattern_art_left == 0
            || b.blend_copies_cut
            || doc.patterns.len().max(b.patterns.len()) >= b.chunks.count(tiles::MAX_PATTERNS))
}

#[cfg(test)]
#[test]
fn a_drawing_short_on_chunks_warns_when_it_may_have_left_more_out() {
    use vectorcraft_doc::pattern::PatternDef;

    let mut portion = Portion::default();
    portion.chunks = Chunks::of(2, 1);
    let mut b = shapes::Builder::in_chunks(portion.chunks);
    let mut doc = Document::new(1.0, 1.0);
    assert!(!may_have_left_more_out(portion, &[Warning::TooDeep], &b, &doc));
    portion.short = true;
    assert!(!may_have_left_more_out(portion, &[], &b, &doc));
    assert!(may_have_left_more_out(portion, &[Warning::TooDeep], &b, &doc));
    b.notes.push(Warning::TooDeep);
    assert!(may_have_left_more_out(portion, &[], &b, &doc));
    b.notes.clear();
    b.text_straightened = true;
    assert!(may_have_left_more_out(portion, &[], &b, &doc));
    b.text_straightened = false;
    b.bitmaps_left_out = 1;
    assert!(may_have_left_more_out(portion, &[], &b, &doc));
    b.bitmaps_left_out = 0;
    let max_patterns = b.chunks.count(tiles::MAX_PATTERNS);
    let pattern = PatternDef::new("Tile", vec![]);
    doc.patterns.resize(max_patterns - 1, pattern.clone());
    assert!(!may_have_left_more_out(portion, &[], &b, &doc));
    b.pattern_art_left = 0;
    assert!(may_have_left_more_out(portion, &[], &b, &doc));
    b.pattern_art_left = 1;
    b.blend_copies_cut = true;
    assert!(may_have_left_more_out(portion, &[], &b, &doc));
    b.blend_copies_cut = false;
    doc.patterns.push(pattern);
    assert!(may_have_left_more_out(portion, &[], &b, &doc));
    doc.patterns.truncate(max_patterns - 1);
    let raster = Arc::new(cd::Raster { width: 2, height: 1, pixels: cd::Pixels::Mono(vec![0]), alpha: None });
    b.patterns.extend((0..max_patterns).map(|at| ((at, [None, None], [0, 0]), (Arc::clone(&raster), None))));
    assert!(may_have_left_more_out(portion, &[], &b, &doc));
    b.patterns.clear();
    b.recolored_left = 1;
    assert!(b.stored_bitmap(&raster, [Some([0; 3]), None]).is_some());
    assert!(!may_have_left_more_out(portion, &[], &b, &doc));
    assert!(b.stored_bitmap(&raster, [Some([255; 3]), None]).is_none());
    assert!(may_have_left_more_out(portion, &[], &b, &doc));
}

/// The warnings for the blends that `b` changed, and for those nested too deep for `doc`, which it
/// takes apart.
fn blend_warnings(b: &mut shapes::Builder, doc: &mut Document) -> Vec<String> {
    // First, because this removes the copies of the blends it takes apart.
    let unblended = unblend_deep(&mut doc.layers, 1, &mut b.shared_copies);
    let filled = b.shared_copies.intersection(&b.filled_copies).count();
    [
        (b.blends_approximated, BLENDS_APPROXIMATED),
        (b.shared_copies.len() > filled, BLENDS_SPLIT),
        (filled > 0, BLENDS_FILLED),
        (b.blend_step_locks_lost, BLEND_STEP_LOCKS_LOST),
        (b.blend_shadows, BLEND_SHADOWS),
        (b.blend_steps_lost, BLEND_STEPS_LOST),
        (unblended, UNBLENDED),
    ]
    .into_iter()
    .filter(|(shown, _)| *shown)
    .map(|(_, warning)| warning.to_string())
    .collect()
}

/// Where each page lies in the document: its artboard, and the map from its own space (points
/// from its centre, y up) into the document.
struct Placed {
    rect: Rect,
    to_doc: Affine,
}

/// Pages laid out by [`place_pages`].
struct Layout {
    placed: Vec<Placed>,
    /// Pages past [`MAX_PAGES`] or past the document's range were left out.
    left_out: bool,
    /// A page side longer than [`MAX_PAGE_SIDE`] was cut to it.
    cut: bool,
    /// A page side shorter than [`MIN_PAGE_SIDE`] was made that long.
    enlarged: bool,
}

/// The pages' artboards side by side, each side held to [`MIN_PAGE_SIDE`] to [`MAX_PAGE_SIDE`] points.
fn place_pages(d: &cd::Drawing) -> Layout {
    let mut x = 0.0;
    let size = |p: &cd::Page| p.size.or(d.page_size).unwrap_or(FALLBACK_PAGE);
    let sizes: Vec<(f64, f64)> =
        if d.pages.is_empty() { vec![d.page_size.unwrap_or(FALLBACK_PAGE)] } else { d.pages.iter().take(MAX_PAGES).map(size).collect() };
    let mut placed = Vec::with_capacity(sizes.len());
    let (mut cut, mut enlarged) = (false, false);
    for (w, h) in sizes {
        let long = w > MAX_PAGE_SIDE || h > MAX_PAGE_SIDE;
        let short = w < MIN_PAGE_SIDE || h < MIN_PAGE_SIDE;
        let (w, h) = (w.clamp(MIN_PAGE_SIDE, MAX_PAGE_SIDE), h.clamp(MIN_PAGE_SIDE, MAX_PAGE_SIDE));
        if x + w > crate::MAX_COORD {
            break;
        }
        cut |= long;
        enlarged |= short;
        let rect = Rect::new(x, 0.0, x + w, h);
        placed.push(Placed { rect, to_doc: Affine::translate((x + w / 2.0, h / 2.0)) * Affine::FLIP_Y });
        x += w + PAGE_GAP;
    }
    let left_out = placed.len() < d.pages.len();
    Layout { placed, left_out, cut, enlarged }
}

impl shapes::Builder {
    fn document(&mut self, d: &cd::Drawing) -> Document {
        self.learn_spots(d);
        // A `.cmx` file, which has version 0, never holds the setting.
        self.hides_open_fills = d.open_curves_filled.map_or(d.version != 0, |filled| !filled);
        let Layout { placed, left_out, cut, enlarged } = place_pages(d);
        if left_out {
            self.notes.push(Warning::TooDeep);
        }
        (self.pages_cut, self.pages_enlarged) = (cut, enlarged);
        let (w, h) = placed.first().map_or(FALLBACK_PAGE, |p| (p.rect.width(), p.rect.height()));
        let mut doc = Document::new(w, h);
        doc.artboards = placed
            .iter()
            .enumerate()
            .map(|(i, p)| Artboard {
                id: i as u32 + 1,
                name: format!("Page {}", i + 1),
                rect: p.rect,
                locked: false,
                show_center_mark: false,
                show_cross_hairs: false,
                show_video_safe_areas: false,
                video_ruler_pixel_aspect_ratio: 1.0,
                color: None,
                guide_label: None,
            })
            .collect();
        doc.recenter_canvas();
        self.doc = doc;
        self.name_spots();
        // Bottom to top: the master page's layers, then the pages' in the order first seen.
        let mut layers: Vec<LayerOut> = Vec::new();
        // A layer is known by its name and how many layers of that name the page has below it, so
        // two layers of one name on a page stay two layers. Each key keeps every layer made for
        // it, bottom to top.
        let mut by_name: HashMap<(String, usize), Vec<usize>> = HashMap::new();
        self.master_layers(d, &placed, &mut layers);
        // The pages' layers go above the master page's.
        let pages_from = layers.len();
        for (i, (page, p)) in d.pages.iter().zip(&placed).enumerate() {
            let artboard = Some(i as u32 + 1);
            let mut seen: HashMap<&str, usize> = HashMap::new();
            // The layer this page's last layer went to: the next one goes above it.
            let mut below: Option<usize> = None;
            // The file lists layers front to back.
            for (j, l) in page.layers.iter().rev().enumerate() {
                self.guides(&l.guides, p, artboard);
                if l.kind != LayerKind::Drawing && l.kind != LayerKind::Desktop {
                    continue;
                }
                let n = seen.entry(l.name.as_str()).or_insert(0);
                let key = (l.name.clone(), *n);
                *n += 1;
                // A layer an earlier page stacked below this page's last one would put this page's
                // art in the wrong order, so the page gets a new layer of that name instead, just
                // above its last one. Of the layers of that name above the last one, the lowest
                // takes the art.
                match by_name.get(&key).and_then(|is| is.iter().copied().find(|&i| below.is_none_or(|b| i > b))) {
                    Some(i) => {
                        if let Some(out) = layers.get_mut(i) {
                            out.add(self.objects(&l.objects, p.to_doc), l.flags);
                        }
                        below = Some(i);
                    }
                    None if layers.len() >= MAX_LAYERS => self.notes.push(Warning::TooDeep),
                    None => {
                        // The page's bottom layer goes below the lowest layer that the rest of the
                        // page shares with earlier pages, so the page keeps its own order. When the
                        // page shares none, it goes on top, in the order the layers were first seen.
                        let at = match below {
                            Some(b) => b + 1,
                            None => {
                                let mut counts = seen.clone();
                                page.layers
                                    .iter()
                                    .rev()
                                    .skip(j + 1)
                                    .filter(|l| l.kind == LayerKind::Drawing || l.kind == LayerKind::Desktop)
                                    .filter_map(|l| {
                                        let n = counts.entry(l.name.as_str()).or_insert(0);
                                        let key = (l.name.clone(), *n);
                                        *n += 1;
                                        by_name.get(&key).and_then(|is| is.first().copied())
                                    })
                                    .min()
                                    .unwrap_or(layers.len())
                                    .max(pages_from)
                            }
                        };
                        if at < layers.len() {
                            for i in by_name.values_mut().flatten().filter(|i| **i >= at) {
                                *i += 1;
                            }
                        }
                        let is = by_name.entry(key).or_default();
                        is.insert(is.partition_point(|&i| i < at), at);
                        let mut out = LayerOut::new(l.name.clone());
                        out.add(self.objects(&l.objects, p.to_doc), l.flags);
                        layers.insert(at, out);
                        below = Some(at);
                    }
                }
            }
        }
        // Guidelines every page shows, on each page's artboard.
        for (i, p) in placed.iter().enumerate() {
            self.guides(&d.guides, p, Some(i as u32 + 1));
        }
        let guides_shown = self.guide_list.len() + self.guide_paths.len();
        if !self.guide_paths.is_empty() {
            let paths = std::mem::take(&mut self.guide_paths);
            // At the layer limit the guide paths go on the top shown layer instead of a layer of
            // their own; when every layer is hidden they go on the top one, with the limit warning.
            let full = layers.len() >= MAX_LAYERS;
            let top = layers.iter().rposition(|l| !l.hidden()).unwrap_or(layers.len().saturating_sub(1));
            match layers.get_mut(top) {
                Some(out) if full => {
                    if out.hidden() {
                        self.notes.push(Warning::TooDeep);
                    }
                    out.kids.extend(paths.into_iter().map(|p| (p, cd::Flags::default())));
                }
                _ => {
                    let mut out = LayerOut::new(GUIDES_LAYER.to_string());
                    out.kids.extend(paths.into_iter().map(|p| (p, cd::Flags::default())));
                    layers.push(out);
                }
            }
        }
        // Hidden guidelines go on a hidden layer of their own on top; past the layer limit they
        // are left out.
        if !self.hidden_guides.is_empty() || !self.hidden_paths.is_empty() {
            if layers.len() >= MAX_LAYERS {
                self.notes.push(Warning::TooDeep);
            } else {
                layers.extend(self.hidden_guides_layer(guides_shown));
            }
        }
        let mut doc = std::mem::replace(&mut self.doc, Document::new(1.0, 1.0));
        doc.layers = layers.into_iter().enumerate().map(|(i, out)| out.finish(&mut doc, i)).collect();
        if doc.layers.is_empty() {
            let l = layer(&mut doc, "Layer 1", 0, Vec::new(), cd::Flags::default());
            doc.layers.push(l);
        }
        // Ruler guides go at the top of the top shown layer, in the order they were read. When
        // every layer is hidden they go on a layer of their own on top; past the layer limit they
        // go on the hidden top layer, with the limit warning.
        let guides: Vec<Arc<Node>> = std::mem::take(&mut self.guide_list)
            .into_iter()
            .map(|g| {
                Arc::new(Node::new(doc.alloc_id(), NodeKind::RulerGuide { vertical: g.vertical, pos: g.pos, angle: g.angle, artboard: g.artboard }))
            })
            .collect();
        if !guides.is_empty() && !doc.layers.iter().any(|l| l.visible) && doc.layers.len() < MAX_LAYERS {
            let i = doc.layers.len();
            let l = layer(&mut doc, GUIDES_LAYER, i, Vec::new(), cd::Flags::default());
            doc.layers.push(l);
        }
        let top = doc.layers.iter().rposition(|l| l.visible).unwrap_or(doc.layers.len().saturating_sub(1));
        if !guides.is_empty() && doc.layers.get(top).is_some_and(|l| !l.visible) {
            self.notes.push(Warning::TooDeep);
        }
        if let Some(kids) = doc.layers.get_mut(top).and_then(|l| Arc::make_mut(l).children_mut()) {
            kids.extend(guides);
        }
        self.finish_swatches(&mut doc);
        if self.cmyk > self.rgb {
            doc.color_mode = ColorMode::Cmyk;
        }
        doc
    }

    /// The master page's layers: the desktop's objects once, on the first page's space; other
    /// layers' objects on every page, as many copies as [`MAX_MASTER_COPIES`] allows.
    fn master_layers(&mut self, d: &cd::Drawing, placed: &[Placed], layers: &mut Vec<LayerOut>) {
        for l in d.master.iter().rev() {
            if layers.len() >= MAX_LAYERS {
                self.notes.push(Warning::TooDeep);
                break;
            }
            let frames: Vec<&Placed> = if l.kind == LayerKind::Desktop { placed.iter().take(1).collect() } else { placed.iter().collect() };
            let mut art = Vec::new();
            let count = copy_cost(&l.objects);
            for p in frames {
                if count > self.copies_left {
                    self.notes.push(Warning::TooDeep);
                    break;
                }
                self.copies_left -= count;
                art.extend(self.objects(&l.objects, p.to_doc));
            }
            let name = if l.name.is_empty() { "Master".to_string() } else { l.name.clone() };
            let mut out = LayerOut::new(name);
            out.add(art, l.flags);
            layers.push(out);
        }
    }

    /// The hidden layer of the hidden guides, which take only what the art shown and the `shown` guides
    /// leave of the document's room and of [`MAX_GUIDES`]. `None` when that is nothing.
    fn hidden_guides_layer(&mut self, shown: usize) -> Option<LayerOut> {
        let mut art = std::mem::take(&mut self.hidden_paths);
        let mut guides = std::mem::take(&mut self.hidden_guides);
        let left = self.chunks.count(MAX_GUIDES).saturating_sub(shown);
        if art.len() + guides.len() > left {
            self.note(Warning::TooDeep);
        }
        art.truncate(left);
        art.retain(|path| self.take_room(path.path_data().map_or(0, |p| p.anchor_count()), 1));
        // A path without room leaves its place to a guide, which takes no anchors.
        guides.truncate(left - art.len());
        for g in guides {
            if !self.take_room(0, 1) {
                break;
            }
            let kind = NodeKind::RulerGuide { vertical: g.vertical, pos: g.pos, angle: g.angle, artboard: g.artboard };
            art.push(Arc::new(Node::new(self.doc.alloc_id(), kind)));
        }
        if art.is_empty() {
            return None;
        }
        let mut out = LayerOut::new(HIDDEN_GUIDES_LAYER.to_string());
        out.add(art, cd::Flags { hidden: true, locked: false });
        Some(out)
    }

    /// `guides` of a page placed by `p`: horizontal and vertical ones as guides of the page's
    /// artboard, others as guide paths. Hidden ones leave the number of guides to those shown.
    fn guides(&mut self, guides: &[cd::Guideline], p: &Placed, artboard: Option<u32>) {
        let most = self.chunks.count(MAX_GUIDES);
        for g in guides {
            let shown = self.guide_list.len() + self.guide_paths.len();
            if shown >= most {
                self.note(Warning::TooDeep);
                return;
            }
            if g.hidden && shown + self.hidden_guides.len() + self.hidden_paths.len() >= most {
                self.note(Warning::TooDeep);
                continue;
            }
            let at = p.to_doc * kurbo::Point::new(g.at.x, g.at.y);
            let turn = g.angle.rem_euclid(180.0);
            if !(at.x.is_finite() && at.y.is_finite() && at.x.abs() <= crate::MAX_COORD && at.y.abs() <= crate::MAX_COORD) {
                self.notes.push(Warning::TooDeep);
                continue;
            }
            let vertical = (turn - 90.0).abs() < 1e-9;
            let straight = vertical || turn.abs() < 1e-9;
            if !straight {
                self.angled_guide(at, g.angle, p.rect, g.hidden);
            } else if g.hidden || self.take_room(0, 1) {
                let list = if g.hidden { &mut self.hidden_guides } else { &mut self.guide_list };
                list.push(Guide { artboard, ..Guide::new(vertical, if vertical { at.x } else { at.y }) });
            }
        }
    }
}

/// What one copy of `objects` takes: each object, each subpath and segment of its path, each dash
/// of its outline, and each paragraph of its text and each run with its text bytes, font name
/// bytes and dashes, since every copy builds its own path, dash pattern, text and font family.
/// Text paths have their own limit.
fn copy_cost(objects: &[cd::Object]) -> usize {
    let mut n: usize = 0;
    let mut stack: Vec<&cd::Object> = objects.iter().collect();
    while let Some(o) = stack.pop() {
        n = n.saturating_add(1);
        match o {
            cd::Object::Group { objects: kids, .. } => stack.extend(kids),
            cd::Object::Shape(s) => n = n.saturating_add(shape_cost(s)),
            // A bitmap's copies share their pixels, but each clip needs its own path and group.
            cd::Object::Image(i) => {
                if let Some(path) = &i.clip {
                    n = n.saturating_add(2).saturating_add(segments_cost(path));
                }
            }
            cd::Object::Text(t) => n = n.saturating_add(text_cost(t)),
            cd::Object::Clip { container, objects } => {
                // A container whose outline is behind its fill is built twice, as that outline
                // and as the clipping path, inside a group of their own.
                n = n.saturating_add(shape_cost(container));
                // The second path, without the dashes, which only the outline shape has, and the
                // group around the two.
                if container.outline.as_ref().is_some_and(|o| o.behind_fill) {
                    n = n.saturating_add(2 + path_cost(container));
                }
                stack.extend(objects);
            }
        }
    }
    n
}

/// What one copy of shape `s` takes past the object itself: its path's subpaths and segments and
/// its outline's dashes and its editable gradient's stops.
fn shape_cost(s: &cd::Shape) -> usize {
    path_cost(s).saturating_add(s.outline.as_ref().map_or(0, |o| o.dashes.len())).saturating_add(s.fountain.as_ref().map_or(0, |f| f.stops.len()))
}

/// What one copy of text `t` takes past the object itself: each paragraph with its line break,
/// and each run with its text bytes, font name bytes and outline dashes.
fn text_cost(t: &cd::Text) -> usize {
    t.paragraphs.iter().fold(0usize, |n, p| {
        p.runs.iter().fold(n.saturating_add(1), |n, r| {
            n.saturating_add(1)
                .saturating_add(r.text.len())
                .saturating_add(r.font.as_ref().map_or(0, |f| f.len()))
                .saturating_add(r.outline.as_ref().map_or(0, |o| o.dashes.len()))
        })
    })
}

/// The subpaths and segments of shape `s`'s path.
fn path_cost(s: &cd::Shape) -> usize {
    geometry_cost(&s.geometry)
}

/// The subpaths and segments of a path; none for a shape made from its sides.
fn geometry_cost(geometry: &cd::Geometry) -> usize {
    match geometry {
        cd::Geometry::Path(p) => segments_cost(p),
        _ => 0,
    }
}

fn segments_cost(path: &cd::Path) -> usize {
    path.subpaths.iter().fold(0usize, |n, sp| n.saturating_add(1 + sp.segments.len()))
}

/// A document layer being made from the drawing's layers of one name: its art bottom to top, each
/// part with the flags of the layer it came from, and those flags for every layer merged into it.
struct LayerOut {
    name: String,
    kids: Vec<(Arc<Node>, cd::Flags)>,
    merged: Vec<cd::Flags>,
}

impl LayerOut {
    fn new(name: String) -> Self {
        LayerOut { name, kids: Vec::new(), merged: Vec::new() }
    }

    /// Whether the layer node will be hidden: every drawing layer merged into it is.
    fn hidden(&self) -> bool {
        !self.merged.is_empty() && self.merged.iter().all(|f| f.hidden)
    }

    /// Adds the art of a drawing layer with flags `flags`.
    fn add(&mut self, art: Vec<Arc<Node>>, flags: cd::Flags) {
        self.kids.extend(art.into_iter().map(|n| (n, flags)));
        self.merged.push(flags);
    }

    /// The layer node, as the `i`th layer from the bottom. It is hidden or locked when every
    /// drawing layer merged into it is; otherwise the art of a hidden or locked drawing layer is
    /// hidden or locked object by object.
    fn finish(self, doc: &mut Document, i: usize) -> Arc<Node> {
        let all = |f: fn(&cd::Flags) -> bool| !self.merged.is_empty() && self.merged.iter().all(f);
        let own = cd::Flags { hidden: all(|f| f.hidden), locked: all(|f| f.locked) };
        let kids = self
            .kids
            .into_iter()
            .map(|(n, f)| shapes::with_flags(n, cd::Flags { hidden: f.hidden && !own.hidden, locked: f.locked && !own.locked }))
            .collect();
        layer(doc, &self.name, i, kids, own)
    }
}

/// A layer of the document named `name` holding `kids` (bottom to top), hidden or locked as
/// `flags` say.
fn layer(doc: &mut Document, name: &str, i: usize, kids: Vec<Arc<Node>>, flags: cd::Flags) -> Arc<Node> {
    let name = if name.is_empty() { format!("Layer {}", i + 1) } else { name.to_string() };
    let mut n = Node::layer(doc.alloc_id(), &name, LayerColor::Preset((i % 9) as u8));
    n.visible = !flags.hidden;
    n.locked = flags.locked;
    if let Some(c) = n.children_mut() {
        *c = kids;
    }
    Arc::new(n)
}
