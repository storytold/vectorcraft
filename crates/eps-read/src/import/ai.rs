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

use std::io::Read as _;

use super::lex::find;
use crate::ps;

pub use blend::blend_lays_turned;
#[cfg(any(test, feature = "work-count"))]
pub use blend::blend_work;
pub(crate) use blend::{DRAWN as BLEND_DRAWN, DrawnSteps, StepRoom, TypedBlends, for_copies, keep_rescaled_steps, scaled_distance};
pub use blend::{
    EVEN_ALONG_CURVES_KEY, MAX_BLEND_OBJECTS, MAX_KEY_SLOTS, MAX_KEYS as MAX_BLEND_KEYS, MAX_TYPED_BLENDS, PLUGIN as BLEND_PLUGIN, blend_reads,
    holds_blend, holds_type, laid_cost, nested_cost, same_steps_scaled, texts_in, type_as_read, wrapped_around,
};
pub(crate) use brush::art_weight;
pub use brush::{
    BrushesRead, MANAGER_NAME as BRUSH_MANAGER, brushes_kept, plugin_name as brush_plugin_name, read_brush_object, turn_over as turn_brush_art_over,
};
#[cfg(any(test, feature = "work-count"))]
pub use brush::{MAX_BRUSH_CHECKS, PAINTED_VISITS, use_test_draw_work, use_test_look_comparisons};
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
pub(crate) use envelope::{MAX_SOLID as ENVELOPE_MAX_SOLID, fitted_any};
#[cfg(any(test, feature = "work-count"))]
pub use envelope::{OPEN_WORK_LIMIT, SAVE_WORK_LIMIT};
pub use envelope::{PathShares, aligns_dashes, bends_path, dashed_path_opens_live, dashed_type_opens_live, save_work};
#[cfg(test)]
pub(crate) use frames::TEXT_FRAME_SCANS;
pub(crate) use frames::text_frames;
pub use image_look::{ImageLook, blurs_follow, checks_needed as image_checks, image_draws_as, stores_too_many};
pub use mesh::{MAX_LINK_BYTES as MAX_MESH_LINK_BYTES, MAX_SIDE as MAX_MESH_SIDE, links_swatch as mesh_links_swatch, mesh_reads};
pub(crate) use obj::SWATCH_NAMES_SHORTENED;
pub use obj::{NameEncoding, Names, short_swatch_name};
pub(crate) use paint::principal_axes;
pub use paint::{MAX_STOPS as MAX_GRADIENT_STOPS, STOP_MIDPOINTS};
#[cfg(test)]
pub(crate) use read::LOOKS_LIMIT;
pub use read::MAX_AI_ART_COORD;
#[cfg(any(test, feature = "work-count"))]
pub use read::MAX_OUTLINE_LINES;
#[cfg(any(test, feature = "work-count"))]
pub use read::objects_read;
pub use read::outlines_countable;
#[cfg(test)]
pub use read::read;
#[cfg(test)]
pub(crate) use read::with_image_limits;
pub(crate) use read::{
    APPEARANCE_LEFT_OUT, INSTANCE_CHANGES_LEFT_OUT, NESTED_MASK_LEFT_OUT, PATHS_MASK_LEFT_OUT, TYPE_MASK_LEFT_OUT, TYPE_STYLE_UNREAD,
};
pub use read::{
    BLEND_BUDGET, MAX_ASSET_ARTS, MAX_ASSET_MEMBERS, MAX_ASSET_TAGGED, MAX_ASSETS, MAX_NODES as MAX_EDITING_OBJECTS, MAX_ON_PATH_IDS,
    MAX_ON_PATH_RECORDS, MAX_ON_PATH_TAGGED, MAX_PATTERNS, MAX_SYMBOLS, ON_PATH_NAME, ParsedStyle, designs_read_within, parse_art_style,
    parsed_moves_with, parsed_type_color, parsed_type_gradient, parsed_type_pattern, puckers_outline, read_panel_style, read_parsed_style,
    read_style_list, reshapes_whole, symbol_art_member,
};
pub use read::{
    BindingRef, Brushes, GraphicStyles, LINKED_PAGE_PICTURES, LINKED_PLACEHOLDERS, LINKED_PREVIEWS, PaletteSwatches, PlacedEps, PlacedPage,
    STYLES_UNREAD, Structure, Symbols, TypeLeftPlain, active_artboard, artboards, bindings_note, brushes, graphic_styles, palette, read_beside,
    read_in, symbols, variables,
};
pub use read::{HYPHENATION_LANGUAGES, MAX_LEGACY_SIZE, MAX_LEGACY_STORY_TABS, MAX_LEGACY_TAB_POSITION, MAX_LEGACY_TABS};
pub use read::{MAX_FILE_LOOK_PAIRS, measure_with_strokes};
pub(crate) use read::{
    MAX_PLACED_ELSEWHERE, default_black, free_swatch_name, join_and, link_copies, linked_styles, listed_inks, program_artboard, read_eps_locks,
    read_leaving_out, read_locks, read_over_page, read_program, scale_perspective, shortened_inks, slot_frame, slot_of, take_plane,
};
#[cfg(any(test, feature = "work-count"))]
pub use style::ART_STYLE_PARSES;
pub use style::RASTER_EFFECTS as IMAGE_RASTER_EFFECTS;

pub(crate) use read::{clip_by_type, cut_to_tile, is_look_slot, linked_content_key, settle_label_styles, with_parts};
pub use style::{
    MAX_LISTED, MAX_LISTED_NAME, MAX_PATH_WARPS, affine as affine_corners, path_row_takes, pathfinder_command, pathfinder_precision,
    pathfinder_removes_unpainted, warp_number,
};
#[cfg(test)]
pub(crate) use type_paint::MAX_TYPE_PAINT;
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
/// Largest Zstandard window accepted (a frame asking for more is damaged data).
const MAX_ZSTD_WINDOW: u64 = 64 << 20;
/// Most Zstandard frames read (the app writes one).
const MAX_FRAMES: usize = 4096;

#[cfg(test)]
thread_local! {
    /// How many bytes [`Codec::decode`] has looked at on this thread to find whether another
    /// Zstandard frame follows or only zero padding is left.
    static PADDING_LOOKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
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

/// The editing data between the EPS markers: header comments, then the data (encoded or not).
fn eps_section(section: &[u8]) -> Result<Vec<u8>, String> {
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
        if header.len() as u64 > max_data() {
            return Err(too_large());
        }
    }
    let Some(codec) = codec else {
        // Not compressed: the section is the data, as it is (images' samples are binary).
        if section.len() as u64 > max_data() {
            return Err(too_large());
        }
        return Ok(section.to_vec());
    };
    let mut text = String::new();
    for line in lines {
        let body = line.strip_prefix(b"%").unwrap_or(line);
        text.push_str(std::str::from_utf8(body).map_err(|_| damaged("its ASCII85 encoding"))?);
        if text.len() as u64 > max_data() {
            return Err(too_large());
        }
    }
    if !text.contains("~>") {
        text.push_str("~>");
    }
    let packed = ps::ascii85_decode(&text).ok_or_else(|| damaged("its ASCII85 encoding"))?;
    let mut data = header;
    data.extend(codec.decode(packed.as_slice(), max_data().saturating_sub(data.len() as u64))?);
    Ok(data)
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
/// [`max_data`] bytes unless reading layers from unfiltered streams, and at most
/// [`max_encoded`] bytes are read from `raw`.
pub fn decode_private_from(raw: impl std::io::Read, unfiltered_layers: bool) -> Result<Vec<u8>, String> {
    decode_private_within(raw, max_encoded(), unfiltered_layers)
}

/// [`decode_private_from`], reading at most `most` bytes of `raw`.
fn decode_private_within(raw: impl std::io::Read, most: u64, unfiltered_layers: bool) -> Result<Vec<u8>, String> {
    #[cfg(any(test, feature = "work-count"))]
    crate::AI_DECODES.set(crate::ai_decodes().saturating_add(1));
    let ordinary = max_data();
    let ceiling = if unfiltered_layers { large_stream_limit(vectorcraft_render::installed_memory()) } else { ordinary };
    #[cfg(any(test, feature = "work-count"))]
    let (ordinary, ceiling) =
        crate::AI_LIMITS.get().map_or((ordinary, ceiling), |(small, large)| (small, if unfiltered_layers { large } else { small }));
    let mut counted = Counted { inner: raw.take(most + 1), read: 0 };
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
    let longest = PRIVATE_MARKERS.iter().map(|(m, _)| m.len()).max().unwrap_or(0);
    let mut src = std::io::BufReader::with_capacity(64 << 10, raw);
    let mut data = Vec::new();
    loop {
        let buf = src.fill_buf().map_err(|e| e.to_string())?;
        if buf.is_empty() {
            return Ok(data);
        }
        let (read, from) = (buf.len(), data.len().saturating_sub(longest - 1));
        data.extend_from_slice(buf);
        src.consume(read);
        let tail = data.get(from..).unwrap_or_default();
        let marker = PRIVATE_MARKERS.iter().filter_map(|&(m, codec)| Some((from + find(tail, m)?, m.len(), codec))).min_by_key(|&(at, ..)| at);
        if let Some((at, len, codec)) = marker {
            if at as u64 > ordinary {
                return Err(too_large_at(ordinary));
            }
            let body = data.split_off(at + len);
            data.truncate(at);
            let input = std::io::Cursor::new(body).chain(src);
            return codec.decode_with_room(input, data, ordinary, ceiling);
        }
        if data.len() as u64 > ordinary {
            return Err(too_large_at(ordinary));
        }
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
    fn decode(self, data: impl std::io::Read, max: u64) -> Result<Vec<u8>, String> {
        self.decode_with_room(data, Vec::new(), max, max)
    }

    /// Append to the uncompressed header in place. Both limits include the header.
    fn decode_with_room(self, data: impl std::io::Read, mut out: Vec<u8>, mut max: u64, ceiling: u64) -> Result<Vec<u8>, String> {
        use std::io::BufRead as _;
        let header = out.len() as u64;
        if header > max {
            return Err(too_large());
        }
        match self {
            Codec::Zlib => {
                flate2::read::ZlibDecoder::new(data).take(max + 1 - header).read_to_end(&mut out).map_err(|_| damaged("its zlib compression"))?;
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
                    let mut d =
                        ruzstd::decoding::StreamingDecoder::new_with_max_window_size(&mut src, MAX_ZSTD_WINDOW).map_err(|_| zstd_damaged())?;
                    loop {
                        let left = max - out.len() as u64;
                        d.by_ref().take(left).read_to_end(&mut out).map_err(|_| zstd_damaged())?;
                        // Probe separately so refusing one extra byte doesn't double a GiB-sized buffer.
                        let mut probe = [0];
                        if (out.len() as u64) < max || d.read(&mut probe).map_err(|_| zstd_damaged())? == 0 {
                            break;
                        }
                        // Count only compressed bytes consumed, excluding the reader's lookahead.
                        let input = d.get_ref();
                        let consumed = input.get_ref().read.saturating_sub(input.buffer().len() as u64);
                        // Compare the output at this boundary, not the space for the next read.
                        let next = ceiling.min(max.saturating_add(max / 2));
                        if next <= max || max > consumed.saturating_mul(16) {
                            return Err(too_large_at(max));
                        }
                        let extra = usize::try_from(next - max).map_err(|_| too_large())?;
                        out.try_reserve_exact(extra).map_err(|_| too_large())?;
                        out.push(probe[0]);
                        max = next;
                    }
                }
            }
        }
        if out.len() as u64 > max {
            return Err(too_large());
        }
        Ok(out)
    }
}

fn damaged(what: &str) -> String {
    format!("{what} is damaged")
}

fn too_large() -> String {
    too_large_at(max_data())
}

fn too_large_at(limit: u64) -> String {
    format!("it decompresses to more than {} MB", limit >> 20)
}

/// Name the unread kinds that keep a file from opening without page art.
pub(super) fn unread_error<'a>(unread: impl Iterator<Item = &'a String>) -> String {
    use std::collections::BTreeSet;

    let kinds: BTreeSet<&str> = unread.map(String::as_str).collect();
    let (ops, other): (Vec<&str>, Vec<&str>) = kinds.into_iter().partition(|k| k.starts_with('`'));
    let mut list: BTreeSet<String> = other.into_iter().map(String::from).collect();
    if !ops.is_empty() {
        list.insert(format!("operators VectorCraft doesn't know ({})", ops.join(", ")));
    }
    let list: Vec<&str> = list.iter().map(String::as_str).collect();
    format!("it has {}, which VectorCraft doesn't read from it yet", join_and(&list))
}
