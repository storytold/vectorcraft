//! Illustrator's editing data: the document as the app keeps it, which an Illustrator EPS carries
//! after its printed page and a `.ai` file (PDF compatible or not) in its first page's
//! `/PieceInfo /Illustrator /Private` streams.
//!
//! - In an EPS it starts at the `%AI9_PrivateDataBegin` comment: header comments, then
//!   `%AI24_DataStream` (Zstandard) or `%AI9_DataStream` (zlib) and the compressed data as ASCII85
//!   on comment lines, up to `%AI9_PrivateDataEnd`. Data that isn't compressed follows the header
//!   as it is.
//! - In a `.ai` file the streams, read one after the other, start with `%AI24_ZStandard_Data`
//!   (Zstandard) or `%AI12_CompressedData` (zlib), else are the data itself ([`decode_private_from`]).
//!
//! The data is a PostScript-like program of the legacy Illustrator format's operators (layers,
//! groups, paths, colours, gradients, images) with newer ones (transparency, hidden objects) and
//! dictionaries (names, artboards, type). `lex` scans it, `read` builds the document.
//!
//! Reading is bounded by [`max_data`] (or [`large_stream_limit`] for large Zstandard streams), and the reader caps nesting,
//! objects and points. Anything it doesn't read is an error: the caller opens the file the way it
//! did before (the printed page, or the PDF), with a warning saying why.

mod arrowhead;
mod blend;
mod brush;
mod brushed_type;
mod envelope;
mod envelope_symbols;
mod frames;
mod image_look;
mod lex;
mod masked_type;
mod mesh;
mod obj;
mod paint;
mod palette;
pub(crate) mod plates;
mod read;
mod style;
mod type_paint;
mod type_places;

use std::io::Read as _;

use vectorcraft_doc::source::{Chunks, free_memory, need_memory};

use super::lex::find;
use crate::ps;

pub use blend::blend_lays_turned;
#[cfg(any(test, feature = "work-count"))]
pub use blend::blend_work;
pub(crate) use blend::{DRAWN as BLEND_DRAWN, DrawnSteps, StepRoom, TypedBlends, for_copies, keep_rescaled_steps, scaled_distance};
pub use blend::{
    EVEN_ALONG_CURVES_KEY, MAX_BLEND_OBJECTS, MAX_KEY_SLOTS, MAX_KEYS as MAX_BLEND_KEYS, MAX_TYPED_BLENDS, PLUGIN as BLEND_PLUGIN, blend_reads,
    holds_blend, holds_type, laid_cost, nested_cost, same_steps_scaled, texts_in, type_as_read,
};
pub use brush::{
    BrushWork, BrushesRead, MANAGER_NAME as BRUSH_MANAGER, brushes_kept, plugin_name as brush_plugin_name, read_brush_object,
    turn_over as turn_brush_art_over,
};
#[cfg(any(test, feature = "work-count"))]
pub use brush::{MAX_BRUSH_CHECKS, PAINTED_VISITS, use_test_draw_work, use_test_look_comparisons};
pub(crate) use brush::{art_weight, is_brush_loss};
#[cfg(any(test, feature = "work-count"))]
pub use brushed_type::BRUSH_CHECKS_MADE;
pub use brushed_type::{MAX_BRUSHED_ART, MAX_BRUSHED_TYPE, MAX_FLOWED_TEXT, art_strokes, draws_as_look, flow_left, shows_nothing};
#[cfg(any(test, feature = "work-count"))]
pub use envelope::DASH_CHECKS_MADE;
pub use envelope::DRAWN as ENVELOPE_DRAWN;
#[cfg(any(test, feature = "work-count"))]
pub use envelope::MAX_COPY_CHECKS;
pub use envelope::MAX_DASH_CHECKS;
pub(crate) use envelope::MAX_MOVE_CHECKS;
pub use envelope::TYPE_DRAWN as ENVELOPE_TYPE_DRAWN;
pub(crate) use envelope::{
    ClipBoxes, MASKED_LOOKS_DRAWN, SymbolArt, TypedSettled, WARPED_TYPE_KEPT, WarpedType, shown_bounds, undrawn, without_clear_art,
};
pub use envelope::{
    CopyChecks, GridPoint as EnvelopeGridPoint, KEEP_STROKE_WEIGHT_KEY, MAX_CHECKED, PLUGIN as DEFORM_PLUGIN, WARPED_TYPE_DRAWN, WarpedTypeSave,
    copies as transform_copies, last_copy_shows, outline as envelope_outline, replaceable, upright as envelope_upright, warps,
};
pub use envelope::{MAX_PAGE_COMPARISONS, compared_pages, page_comparisons};
pub(crate) use envelope::{MAX_SOLID as ENVELOPE_MAX_SOLID, fitted_any};
#[cfg(any(test, feature = "work-count"))]
pub use envelope::{OPEN_WORK_LIMIT, SAVE_WORK_LIMIT};
pub use envelope::{PathShares, aligns_dashes, bends_path, dashed_path_opens_live, dashed_type_opens_live, save_work};
#[cfg(test)]
pub(crate) use frames::TEXT_FRAME_SCANS;
pub(crate) use frames::text_frames;
pub use image_look::{ImageLook, blurs_follow, checks_needed as image_checks, image_draws_as, stores_too_many, without_raster_effects};
pub use masked_type::shown_in_masks;
pub use mesh::{MAX_LINK_BYTES as MAX_MESH_LINK_BYTES, MAX_SIDE as MAX_MESH_SIDE, links_swatch as mesh_links_swatch, mesh_reads};
pub(crate) use obj::SWATCH_NAMES_SHORTENED;
pub use obj::{NameEncoding, Names, short_swatch_name};
pub(crate) use paint::principal_axes;
pub use paint::{MAX_STOPS as MAX_GRADIENT_STOPS, STOP_MIDPOINTS};
#[cfg(test)]
pub(crate) use read::LOOKS_LIMIT;
pub use read::MAX_AI_ART_COORD;
pub use read::MAX_OUTLINE_LINES;
#[cfg(any(test, feature = "work-count"))]
pub use read::objects_read;
#[cfg(test)]
pub use read::read;
pub(crate) use read::{
    APPEARANCE_LEFT_OUT, DRAWN_NOTES, FONT_NAMES_CUT, GROUP_CLIPS_NOT_JOINED, GROUP_FILLS_CUT, IN_PLACED_EPS, INSTANCE_CHANGES_LEFT_OUT,
    NESTED_MASK_LEFT_OUT, PATH_EFFECTS_LEFT_OUT, PATHS_MASK_LEFT_OUT, READ_LOSSES, STYLES_PAST_LIMIT, TYPE_MASK_LEFT_OUT, TYPE_STYLE_UNREAD,
};
pub use read::{
    BLEND_BUDGET, MAX_ASSET_ARTS, MAX_ASSET_MEMBERS, MAX_ASSET_TAGGED, MAX_ASSETS, MAX_NODES as MAX_EDITING_OBJECTS, MAX_ON_PATH_IDS,
    MAX_ON_PATH_RECORDS, MAX_ON_PATH_TAGGED, MAX_PATTERNS, MAX_SYMBOLS, ON_PATH_NAME, ParsedStyle, designs_read_within, parse_art_style,
    parsed_moves_with, parsed_type_color, parsed_type_gradient, parsed_type_pattern, puckers_outline, read_panel_style, read_parsed_style,
    read_style_list, reshapes_whole, symbol_art_member,
};
pub use read::{
    BindingRef, Brushes, GraphicStyles, LINKED_PAGE_PICTURES, LINKED_PLACEHOLDERS, LINKED_PREVIEWS, PLACED_COPIES_LEFT_OUT, PaletteSwatches,
    PlacedEps, PlacedPage, STYLES_UNREAD, Structure, Symbols, TypeFills, TypeLeftPlain, UnreadLink, active_artboard, artboards, bindings_note,
    brushes, graphic_styles, palette, read_beside, read_in, symbols, variables,
};
pub use read::{HYPHENATION_LANGUAGES, MAX_LEGACY_SIZE, MAX_LEGACY_STORY_TABS, MAX_LEGACY_TAB_POSITION, MAX_LEGACY_TABS};
pub use read::{MAX_FILE_LOOK_PAIRS, measure_with_strokes};
pub(crate) use read::{
    MAX_PLACED_ELSEWHERE, PLACED_FILES, canvas_scale, data_units, default_black, font_name, free_swatch_name, join_and, link_copies, linked_styles,
    listed_inks, perspective_grid, program_artboard, read_eps_locks, read_leaving_out, read_locks, read_over_page, read_program, scale_perspective,
    shortened_inks, slot_frame, slot_of, take_plane,
};
pub use read::{compared_in_mask, effects_countable, outlines_countable};
#[cfg(test)]
pub(crate) use read::{with_image_limits, with_placed_document_limit};
#[cfg(any(test, feature = "work-count"))]
pub use style::ART_STYLE_PARSES;
pub use style::RASTER_EFFECTS as IMAGE_RASTER_EFFECTS;

pub(crate) use read::{clip_by_type, cut_to_tile, is_look_slot, linked_content_key, settle_label_styles, with_parts};
pub use style::{
    MAX_LISTED, MAX_LISTED_NAME, MAX_PATH_WARPS, affine as affine_corners, path_row_takes, pathfinder_command, pathfinder_precision,
    pathfinder_removes_unpainted, warp_number,
};
pub use type_places::{GradientLook, GradientPlaces, GradientRow, gradient_rows_to_place, type_gradient_places};

#[cfg(test)]
pub(crate) use type_paint::MAX_TYPE_PAINT;
pub(crate) use type_paint::PaintRoom;
#[cfg(any(test, feature = "work-count"))]
pub use type_paint::with_type_paint_limit;
pub use type_paint::{TYPE_PAINTS_LEFT_OUT, TypePaint, gradient_size, type_paint_limit};

#[cfg(test)]
pub(super) mod tests;

/// Least editing data read, decompressed (bytes), whatever the machine: 512 MiB on 64-bit builds (a
/// 30 MB poker box template with embedded rasters unpacks to 322 MiB), 256 MiB in a 32-bit address
/// space (wasm).
pub const MIN_DATA: u64 = if cfg!(target_pointer_width = "64") { 512 << 20 } else { 256 << 20 };
/// Maximum ordinary allowance (bytes). Reading takes about as much memory again as the
/// data (1.1 GB of data with 24 embedded 4096 x 4096 images peaked 1.1 GB above the start).
pub const MAX_DATA: u64 = if cfg!(target_pointer_width = "64") { 2 << 30 } else { 256 << 20 };

/// Ordinary allowance for decompressed editing data (bytes): an eighth of installed memory, from
/// [`MIN_DATA`] to [`MAX_DATA`], so a file whose embedded rasters unpack past 512 MiB keeps its
/// layers on a machine with room for it (#3510), while a small file that unpacks without end
/// still stops early.
pub fn max_data() -> u64 {
    static LIMIT: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *LIMIT.get_or_init(|| data_limit(vectorcraft_render::installed_memory()))
}

/// [`max_data`] on a machine with `memory` bytes installed (`None`: not known).
fn data_limit(memory: Option<u64>) -> u64 {
    memory.map_or(MIN_DATA, |m| (m / 8).clamp(MIN_DATA, MAX_DATA))
}

/// A 32-artboard file with embedded images expands to 5.36 GiB. Only extend the
/// ordinary allowance on large machines, at most to a fifth of memory and never past 6 GiB.
/// At each growth boundary, check the output so far against the input consumed.
fn large_stream_limit(memory: Option<u64>) -> u64 {
    match memory {
        Some(m) if cfg!(target_pointer_width = "64") && m > 16 << 30 => (m / 5).min(6 << 30),
        _ => data_limit(memory),
    }
}

/// The most editing data (bytes) that [`Room::grow`] may make room for: no limit where the free memory is
/// known, which is then checked at each growth boundary, else [`large_stream_limit`].
fn growth_ceiling() -> u64 {
    if cfg!(target_pointer_width = "64") && free_memory().is_some() { u64::MAX } else { large_stream_limit(vectorcraft_render::installed_memory()) }
}

/// The most bytes read of the editing data before its room is checked: a buffer of [`READ_BUFFER`] and a
/// marker.
const PAST_ROOM: usize = 2 * READ_BUFFER;
/// The buffer that the streams of the editing data are read through (bytes).
const READ_BUFFER: usize = 64 << 10;

/// How much of the editing data is held in a buffer that doubles as it fills (bytes). A larger buffer grows by
/// half, as the data is in memory twice while it moves to the next one.
const DOUBLED: usize = 64 << 20;

/// The room for the editing data being read (bytes).
struct Room {
    max: u64,
    /// The most that `max` may become.
    ceiling: u64,
    /// [`DOUBLED`], or what a test takes in its place.
    doubled: usize,
}

impl Room {
    fn new(max: u64, ceiling: u64) -> Self {
        Self { max, ceiling, doubled: DOUBLED }
    }

    /// The space (bytes) that a full buffer with `len` bytes of the data grows by.
    fn step(&self, len: usize) -> usize {
        if len < self.doubled { len } else { len / 2 }
    }

    /// Makes room for more of the data, of which `out` holds all that has room now, read from `stored` bytes
    /// of the file. Fails when that is more than 16 times those bytes, at the ceiling, and when the free
    /// memory has no room.
    fn grow(&mut self, out: &mut Vec<u8>, stored: u64) -> Result<(), String> {
        // Compare the output at this boundary, not the space for the next read.
        let next = self.ceiling.min(self.max.saturating_add(self.max / 2));
        if next <= self.max || self.max > stored.saturating_mul(16) {
            return Err(too_large_at(self.max));
        }
        if free_memory().is_some() {
            need_memory(next).map_err(|_| no_memory())?;
        }
        let len = usize::try_from(next).map_err(|_| too_large_at(self.max))?;
        out.try_reserve_exact(len.saturating_sub(out.len()).saturating_add(PAST_ROOM)).map_err(|_| no_memory())?;
        self.max = next;
        Ok(())
    }

    /// Reserves space in `out` for `more` bytes, at most [`PAST_ROOM`], which may go past the room there is.
    /// A larger step ([`Self::step`]) stops there too.
    fn reserve(&self, out: &mut Vec<u8>, more: usize) -> Result<(), String> {
        if out.capacity().saturating_sub(out.len()) >= more {
            return Ok(());
        }
        let most = usize::try_from(self.max).unwrap_or(usize::MAX).saturating_add(PAST_ROOM);
        let space = self.step(out.len()).min(most.saturating_sub(out.len())).max(more);
        out.try_reserve_exact(space).map_err(|_| no_memory())
    }

    /// Makes room for the first `len` bytes of `out`, which the file holds as they are.
    fn hold(&mut self, out: &mut Vec<u8>, len: usize) -> Result<(), String> {
        while len as u64 > self.max {
            self.grow(out, len as u64)?;
        }
        Ok(())
    }

    /// Appends to `out` what `src` decompresses to. `stored`: the compressed bytes that `src` has read so
    /// far. `damaged`: the error when they can't be decompressed.
    fn fill<R: std::io::Read>(
        &mut self,
        out: &mut Vec<u8>,
        mut src: R,
        stored: impl Fn(&R) -> u64,
        damaged: impl Fn() -> String,
    ) -> Result<(), String> {
        loop {
            let left = self.max.saturating_sub(out.len() as u64);
            // `read_to_end` doubles a full buffer, so past `doubled` bytes it gets no more than there is space for.
            let space = match self.doubled.checked_sub(out.len()) {
                Some(small @ 1..) => small,
                _ => out.capacity().saturating_sub(out.len()),
            };
            let part = left.min(space as u64);
            if (src.by_ref().take(part).read_to_end(out).map_err(|_| damaged())? as u64) < part {
                return Ok(());
            }
            // Probe separately so refusing one extra byte doesn't double a GiB-sized buffer.
            let mut probe = [0];
            if src.read(&mut probe).map_err(|_| damaged())? == 0 {
                return Ok(());
            }
            let left = self.max.saturating_sub(out.len() as u64);
            if left == 0 {
                self.grow(out, stored(&src))?;
            } else if out.capacity() == out.len() {
                let step = usize::try_from(left).unwrap_or(usize::MAX).min(self.step(out.len()).max(1));
                out.try_reserve_exact(step).map_err(|_| no_memory())?;
            }
            out.push(probe[0]);
        }
    }
}

/// Largest Zstandard window accepted (a frame asking for more is damaged data).
const MAX_ZSTD_WINDOW: u64 = 64 << 20;
/// Most Zstandard frames read (the app writes one).
const MAX_FRAMES: usize = 4096;

#[cfg(test)]
thread_local! {
    /// How many bytes [`Codec::decode`] has looked at on this thread to find whether another
    /// Zstandard frame follows or only zero padding is left.
    static PADDING_LOOKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// What [`eps_ascii85`] takes in place of [`ps::MAX_ASCII85`] on this thread.
    static TEST_MAX_ASCII85: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// [`PADDING_LOOKS`] of this thread.
#[cfg(test)]
fn padding_looks() -> u64 {
    PADDING_LOOKS.get()
}

const EPS_BEGIN: &[u8] = b"%AI9_PrivateDataBegin";
const EPS_END: &[u8] = b"%AI9_PrivateDataEnd";

/// The editing data an Illustrator EPS carries (`ps`: its PostScript), decoded: `None` without
/// one, an error when it can't be decoded.
pub fn eps_data(ps: &[u8]) -> Option<Result<Vec<u8>, String>> {
    let start = find(ps, EPS_BEGIN)? + EPS_BEGIN.len();
    let rest = ps.get(start..)?;
    let section = rest.get(..find(rest, EPS_END).unwrap_or(rest.len())).unwrap_or_default();
    Some(eps_section(section))
}

/// Does the EPS `ps` carry editing data ([`eps_data`] isn't `None`)?
pub fn has_eps_data(ps: &[u8]) -> bool {
    find(ps, EPS_BEGIN).is_some()
}

/// The editing data between the EPS markers: header comments, then the data (encoded or not). A section
/// larger than [`max_data`] needs free memory for a copy of it and for what it decodes to.
fn eps_section(section: &[u8]) -> Result<Vec<u8>, String> {
    let ceiling = growth_ceiling();
    let len = section.len() as u64;
    if len > max_data() {
        if len > ceiling {
            return Err(too_large());
        }
        if free_memory().is_some() {
            need_memory(len.saturating_mul(2)).map_err(|_| no_memory())?;
        }
    }
    let mut header = Vec::new();
    let mut lines = section.split(|b| matches!(b, b'\n' | b'\r')).filter(|l| !l.is_empty());
    let mut codec = None;
    for line in lines.by_ref() {
        if line.starts_with(b"%AI24_DataStream") {
            codec = Some(Codec::Zstd);
            break;
        }
        if line.starts_with(b"%AI9_DataStream") {
            codec = Some(Codec::Zlib);
            break;
        }
        header.extend_from_slice(line);
        header.extend_from_slice(b"\n");
    }
    let Some(codec) = codec else {
        // Not compressed: the section is the data, as it is (images' samples are binary).
        return Ok(section.to_vec());
    };
    let mut text = String::new();
    for line in lines {
        let body = line.strip_prefix(b"%").unwrap_or(line);
        text.push_str(std::str::from_utf8(body).map_err(|_| damaged("its ASCII85 encoding"))?);
    }
    if !text.contains("~>") {
        text.push_str("~>");
    }
    let packed = eps_ascii85(&text)?;
    drop(text);
    let mut room = Room::new(max_data(), ceiling);
    let len = header.len();
    room.hold(&mut header, len)?;
    codec.decode_with_room(packed.as_slice(), header, room.max, ceiling)
}

/// Decodes the ASCII85 text of EPS editing data. Output past one chunk's limit needs free memory.
fn eps_ascii85(text: &str) -> Result<Vec<u8>, String> {
    let limit = ps::MAX_ASCII85;
    #[cfg(test)]
    let limit = TEST_MAX_ASCII85.get().unwrap_or(limit);
    let most = Chunks::of_art(text.len() as u64).count(limit);
    let bad_encoding = || damaged("its ASCII85 encoding");
    if most == limit || text.len() <= limit / 4 {
        return ps::ascii85_decode_within(text, limit).ok_or_else(bad_encoding);
    }

    // Measure the decoded data without keeping it while the encoded text is held.
    let decoder = || craft_eps::ascii85::Decoder::new(text.as_bytes(), most);
    let len = std::io::copy(&mut decoder(), &mut std::io::sink()).map_err(|_| bad_encoding())?;
    if len > limit as u64 {
        need_memory(len).map_err(|_| no_memory())?;
    }
    let mut packed = Vec::new();
    packed.try_reserve_exact(len as usize).map_err(|_| no_memory())?;
    packed.resize(len as usize, 0);
    decoder().read_exact(&mut packed).map_err(|_| bad_encoding())?;
    Ok(packed)
}

/// The markers the compressed editing data of a `.ai` file follows, with its compression.
const PRIVATE_MARKERS: [(&[u8], Codec); 2] = [(b"%AI24_ZStandard_Data", Codec::Zstd), (b"%AI12_CompressedData", Codec::Zlib)];

/// The editing data of a `.ai` file: its `AIPrivateData` streams joined (`raw`), decompressed, as
/// [`decode_private_from`] reads them.
pub fn decode_private(raw: &[u8]) -> Result<Vec<u8>, String> {
    decode_private_from(raw, false)
}

/// The editing data of a `.ai` file, read from its `AIPrivateData` streams one after the other
/// (`raw`) and decompressed as it is read: the streams are never joined in memory. The compressed
/// data follows the first [`PRIVATE_MARKERS`] marker, which may follow header comments that aren't
/// compressed; without a marker the streams are the data itself. The data decompresses to at most
/// [`max_data`] bytes, and at most [`max_encoded`] bytes are read from `raw`. Layers in distinct
/// unfiltered streams (`unfiltered_layers`), which the file holds once each, may take more ([`Room::grow`]),
/// and where the free memory is known all of those streams is read.
pub fn decode_private_from(raw: impl std::io::Read, unfiltered_layers: bool) -> Result<Vec<u8>, String> {
    let most = if unfiltered_layers && growth_ceiling() == u64::MAX { u64::MAX } else { max_encoded() };
    decode_private_within(raw, most, unfiltered_layers)
}

/// [`decode_private_from`], reading at most `most` bytes of `raw`.
fn decode_private_within(raw: impl std::io::Read, most: u64, unfiltered_layers: bool) -> Result<Vec<u8>, String> {
    #[cfg(any(test, feature = "work-count"))]
    crate::AI_DECODES.set(crate::ai_decodes().saturating_add(1));
    let ordinary = max_data();
    let ceiling = if unfiltered_layers { growth_ceiling() } else { ordinary };
    #[cfg(any(test, feature = "work-count"))]
    let (ordinary, ceiling) =
        crate::AI_LIMITS.get().map_or((ordinary, ceiling), |(small, large)| (small, if unfiltered_layers { large } else { small }));
    let mut counted = Counted { inner: raw.take(most.saturating_add(1)), read: 0 };
    let data = private_from(&mut counted, ordinary, ceiling);
    if counted.read > most {
        return Err(too_large());
    }
    data
}

/// Most bytes of a `.ai` file's editing data streams read ([`decode_private_from`]): [`max_data`]
/// and a sixteenth more. Compressed data that decompresses to at most [`max_data`] bytes takes no
/// more than that: the compression's own block headers add a few bytes in 64 KiB, and only zero
/// padding or blocks that hold nothing would go past it.
fn max_encoded() -> u64 {
    max_data().saturating_add(max_data() >> 4)
}

/// [`decode_private_from`] of `raw`, with no limit on what it reads of `raw`.
fn private_from(raw: impl std::io::Read, ordinary: u64, ceiling: u64) -> Result<Vec<u8>, String> {
    use std::io::BufRead as _;
    let mut room = Room::new(ordinary, ceiling);
    let longest = PRIVATE_MARKERS.iter().map(|(m, _)| m.len()).max().unwrap_or(0);
    let mut src = std::io::BufReader::with_capacity(READ_BUFFER, raw);
    let mut data = Vec::new();
    loop {
        let buf = src.fill_buf().map_err(|e| e.to_string())?;
        if buf.is_empty() {
            return Ok(data);
        }
        let (read, from) = (buf.len(), data.len().saturating_sub(longest - 1));
        room.reserve(&mut data, read)?;
        data.extend_from_slice(buf);
        src.consume(read);
        let tail = data.get(from..).unwrap_or_default();
        let marker = PRIVATE_MARKERS.iter().filter_map(|&(m, codec)| Some((from + find(tail, m)?, m.len(), codec))).min_by_key(|&(at, ..)| at);
        if let Some((at, len, codec)) = marker {
            room.hold(&mut data, at)?;
            let body = data.split_off(at + len);
            data.truncate(at);
            let input = std::io::Cursor::new(body).chain(src);
            return codec.decode_with_room(input, data, room.max, ceiling);
        }
        let len = data.len();
        room.hold(&mut data, len)?;
    }
}

/// A reader that counts the bytes read from `inner`.
struct Counted<R> {
    inner: R,
    read: u64,
}

impl<R: std::io::Read> std::io::Read for Counted<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read = self.read.saturating_add(n as u64);
        Ok(n)
    }
}

#[derive(Clone, Copy)]
enum Codec {
    Zstd,
    Zlib,
}

impl Codec {
    /// `data` decompressed, at most `max` bytes.
    #[cfg(test)]
    fn decode(self, data: impl std::io::Read, max: u64) -> Result<Vec<u8>, String> {
        self.decode_with_room(data, Vec::new(), max, max)
    }

    /// Append to the uncompressed header in place: at most `max` bytes, and up to `ceiling` as
    /// [`Room::grow`] allows. Both limits include the header.
    fn decode_with_room(self, data: impl std::io::Read, mut out: Vec<u8>, max: u64, ceiling: u64) -> Result<Vec<u8>, String> {
        use std::io::BufRead as _;
        if out.len() as u64 > max {
            return Err(too_large_at(max));
        }
        let mut room = Room::new(max, ceiling);
        match self {
            Codec::Zlib => {
                room.fill(&mut out, flate2::read::ZlibDecoder::new(data), |d| d.total_in(), || damaged("its zlib compression"))?;
            }
            Codec::Zstd => {
                // The data may be several frames one after the other, padded with zeros. A frame
                // can itself end in a zero byte, so the padding is what is left after the last frame.
                let zstd_damaged = || damaged("its Zstandard compression");
                let mut src = std::io::BufReader::new(Counted { inner: data, read: 0 });
                let mut frames = 0usize;
                loop {
                    // Zeros before a frame aren't padding: the frame that would start there is damaged.
                    let mut after_zeros = false;
                    loop {
                        let buf = src.fill_buf().map_err(|_| zstd_damaged())?;
                        let Some(&first) = buf.first() else { break };
                        #[cfg(test)]
                        PADDING_LOOKS.set(PADDING_LOOKS.get().saturating_add(1));
                        if first != 0 {
                            break;
                        }
                        let zeros = buf.iter().position(|b| *b != 0);
                        #[cfg(test)]
                        PADDING_LOOKS.set(PADDING_LOOKS.get().saturating_add(zeros.unwrap_or(buf.len()) as u64));
                        // (Zeros that end a buffer may go on in the next one, or end the data.)
                        after_zeros = true;
                        let n = zeros.unwrap_or(buf.len());
                        src.consume(n);
                    }
                    if src.fill_buf().map_err(|_| zstd_damaged())?.is_empty() {
                        break;
                    }
                    frames += 1;
                    if frames > MAX_FRAMES {
                        return Err(zstd_damaged());
                    }
                    if after_zeros {
                        return Err(zstd_damaged());
                    }
                    let d = ruzstd::decoding::StreamingDecoder::new_with_max_window_size(&mut src, MAX_ZSTD_WINDOW).map_err(|_| zstd_damaged())?;
                    // Count only compressed bytes consumed, excluding the reader's lookahead.
                    let consumed = |input: &std::io::BufReader<Counted<_>>| input.get_ref().read.saturating_sub(input.buffer().len() as u64);
                    room.fill(&mut out, d, |d| consumed(d.get_ref()), zstd_damaged)?;
                }
            }
        }
        Ok(out)
    }
}

fn damaged(what: &str) -> String {
    format!("{what} is damaged")
}

fn no_memory() -> String {
    "there is not enough memory to read it".into()
}

fn too_large() -> String {
    too_large_at(max_data())
}

fn too_large_at(limit: u64) -> String {
    format!("it decompresses to more than {} MB", limit >> 20)
}

/// The kinds of art that [`unread_error`] and the notes on art that is left out list, beside operators in backticks. The
/// interface translates each one by its name here, so a kind that a reader records needs an entry.
pub const UNREAD_KINDS: [&str; 13] = [
    "gradient meshes it can't read",
    "opacity masks",
    "opacity masks of text of an older format version",
    "opacity masks without an owning object",
    "opacity masks without readable art",
    "pattern fills",
    "patterns inside patterns",
    "placed files",
    "symbols",
    "text of an older format version",
    "type in a pattern",
    "very large images",
    "whole blends and masked objects with symbols that are left out",
];

/// The entry of [`unread_error`]'s list for the operators the reader doesn't know: `{ops}` is the operators, each in
/// backticks, separated by commas.
pub const UNKNOWN_OPERATORS: &str = "operators VectorCraft doesn't know ({ops})";

/// The kind of art that is left out with its dictionary, whose type, `{type}`, the reader doesn't know.
pub const UNKNOWN_PART: &str = "art in a part of the file that VectorCraft doesn't know (`{type}`)";

/// Name the unread kinds that keep a file from opening without page art.
pub(super) fn unread_error<'a>(unread: impl Iterator<Item = &'a String>) -> String {
    use std::collections::BTreeSet;

    let kinds: BTreeSet<&str> = unread.map(String::as_str).collect();
    let (ops, other): (Vec<&str>, Vec<&str>) = kinds.into_iter().partition(|k| k.starts_with('`'));
    let mut list: BTreeSet<String> = other.into_iter().map(String::from).collect();
    if !ops.is_empty() {
        list.insert(UNKNOWN_OPERATORS.replace("{ops}", &ops.join(", ")));
    }
    let list: Vec<&str> = list.iter().map(String::as_str).collect();
    format!("it has {}, which VectorCraft doesn't read from it yet", join_and(&list))
}
