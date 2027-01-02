//! EPS and PostScript import: a small clean-room PostScript interpreter that turns what a file
//! draws into document objects.
//!
//! - `lex`: the scanner; `obj`: objects, operators and errors; `interp`: the stacks, running
//!   procedures, and the operators that don't draw.
//! - `graphics`: the graphics state, coordinates, paths, colours (grey, RGB, CMYK, spot inks as
//!   spot swatches at a tint, indexed, patterns), painting, clipping, axial and radial shadings as
//!   gradients and tiling patterns as pattern swatches.
//! - `shading`: function-based and mesh shadings as gradient meshes, sampled functions.
//! - `data`: data the program reads from itself through decoding filters, and images.
//! - `text`: fonts by name and type as point type; Type 3 fonts' glyphs drawn by their procedures.
//! - `preview`: the previews a file carries, for when its PostScript can't be read.
//! - `native`: the layers of an Illustrator file, from the editing copy of its art that it carries.
//!
//! Clipped art comes in as clipping groups. In a file in the legacy Illustrator format (versions
//! 3–8, with the prolog that defines its operators), the group operators `u` … `U` (nested) come in
//! as groups. The format's published specification documents its header comments (`%AI…`,
//! `%%Creator`) and these operators: Adobe Illustrator File Format Specification, version 7.0
//! (1998), listed by PRONOM at https://www.nationalarchives.gov.uk/PRONOM/fmt/423. A file in that
//! format whose program has its layers (`%AI5_BeginLayer`) comes in through them, as `native` reads
//! an Illustrator EPS's editing copy (#1027), and one without layers (Illustrator 3) comes in
//! through its art put on one layer, as its page when that can't be read. One VectorCraft wrote (its prolog the procedure set
//! [`crate::legacy_ai::PROCSET`], which prints its gradients flat and leaves its type out) comes in
//! from those layers alone, without its page.
//!
//! The page is the file's `%%BoundingBox` (`%%HiResBoundingBox` when it has one), the first page
//! of a PostScript file without one. A `.ai` in the legacy format ([`import_ai`]) that comes in
//! through its layers keeps the artboard its header gives, with its art outside it; an EPS comes in
//! on its page. A file whose program can't be read (an operator the
//! interpreter doesn't know, an error, a limit reached) or that draws nothing comes in from its
//! layers when its program has them (a `.ai` in PostScript form whose prolog is named but not
//! included, as other apps write it), or with its art on one layer when it is in the legacy format
//! without layers (Illustrator 3, as image editors still export their paths), else as its preview
//! (a TIFF image, a Windows metafile or an EPSI bitmap), with a warning that names the error, the
//! operator and the procedures it ran in; without a preview, what was drawn before the error is
//! kept (with that warning), else the file is refused.

mod ai;
mod ate;
mod cid;
mod data;
mod file_fonts;
mod font_info;
mod glyph_list;
mod graphics;
mod interp;
mod lex;
mod native;
mod obj;
mod predefined_cmap;
mod preview;
mod rgb_profile;
mod shading;
mod symbol;
mod text;
mod type1;
mod type42;
mod typed;

#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_cid;
#[cfg(test)]
mod tests_color_spaces;
#[cfg(test)]
mod tests_composite;
#[cfg(test)]
mod tests_fontnames;
#[cfg(test)]
mod tests_generators;
#[cfg(test)]
mod tests_glyph_data;
#[cfg(test)]
mod tests_illustrator;
#[cfg(test)]
mod tests_images;
#[cfg(test)]
mod tests_memory;
#[cfg(test)]
mod tests_native;
#[cfg(test)]
mod tests_nesting;
#[cfg(test)]
mod tests_page_fonts;
#[cfg(test)]
mod tests_parts;
#[cfg(test)]
mod tests_reads;
#[cfg(test)]
mod tests_strings;
#[cfg(test)]
mod tests_transfer;
#[cfg(test)]
mod tests_type1;
#[cfg(test)]
mod tests_type42;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, Rect};
use vectorcraft_color::swatch::{REGISTRATION, Swatch};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::clipnest::Drawn;
use vectorcraft_doc::source::{Source, SourceError};
use vectorcraft_doc::{ColorMode, Document, LayerColor, Node, NodeId};

use crate::file::{EpsFile, Marks, Parts, ReadError};
use graphics::{ColorCounts, GState, Out};
use interp::{Fault, Interp};
use lex::Lexer;
use obj::PsError;

#[cfg(any(test, feature = "work-count"))]
pub use ai::ART_STYLE_PARSES;
#[cfg(any(test, feature = "work-count"))]
pub use ai::BRUSH_CHECKS_MADE;
#[cfg(any(test, feature = "work-count"))]
pub use ai::DASH_CHECKS_MADE;
#[cfg(any(test, feature = "work-count"))]
pub use ai::ENVELOPE_DRAWN;
#[cfg(any(test, feature = "work-count"))]
pub use ai::ENVELOPE_TYPE_DRAWN;
pub use ai::MAX_AI_ART_COORD;
#[cfg(any(test, feature = "work-count"))]
pub use ai::MAX_COPY_CHECKS;
#[cfg(any(test, feature = "work-count"))]
pub use ai::WARPED_TYPE_DRAWN;
pub use ai::blend_lays_turned;
#[cfg(any(test, feature = "work-count"))]
pub use ai::blend_work;
#[cfg(any(test, feature = "work-count"))]
pub use ai::objects_read;
pub(crate) use ai::principal_axes;
#[cfg(any(test, feature = "work-count"))]
pub use ai::with_type_paint_limit;
pub use ai::{
    BLEND_BUDGET, BLEND_PLUGIN, BRUSH_MANAGER, BrushWork, BrushesRead, CopyChecks, DEFORM_PLUGIN, EVEN_ALONG_CURVES_KEY, EnvelopeGridPoint,
    IMAGE_RASTER_EFFECTS, KEEP_STROKE_WEIGHT_KEY, MAX_ASSET_ARTS, MAX_ASSET_MEMBERS, MAX_ASSET_TAGGED, MAX_ASSETS, MAX_BLEND_KEYS, MAX_BLEND_OBJECTS,
    MAX_BRUSHED_ART, MAX_BRUSHED_TYPE, MAX_CHECKED as ENVELOPE_CHECKS, MAX_CONTENT_SCALE, MAX_EDITING_OBJECTS, MAX_FLOWED_TEXT, MAX_GRADIENT_STOPS,
    MAX_KEY_SLOTS, MAX_LISTED, MAX_LISTED_NAME, MAX_MESH_LINK_BYTES, MAX_MESH_SIDE, MAX_ON_PATH_IDS, MAX_ON_PATH_RECORDS, MAX_ON_PATH_TAGGED,
    MAX_PATH_WARPS, MAX_PATTERNS, MAX_SYMBOLS, MAX_TYPED_BLENDS, ON_PATH_NAME, ParsedStyle, STOP_MIDPOINTS, TYPE_PAINTS_LEFT_OUT, WarpedTypeSave,
    affine_corners, art_strokes, blend_reads, brush_plugin_name, brushes_kept, designs_read_within, draws_as_look, envelope_outline,
    envelope_upright, flow_left, gradient_size, holds_blend, holds_type, image_draws_as, laid_cost, last_copy_shows, mesh_links_swatch, mesh_reads,
    nested_cost, parse_art_style, parsed_moves_with, parsed_type_color, parsed_type_gradient, parsed_type_pattern, pathfinder_command,
    pathfinder_precision, pathfinder_removes_unpainted, puckers_outline, read_brush_object, read_panel_style, read_parsed_style, read_style_list,
    replaceable, reshapes_whole, same_steps_scaled, short_swatch_name, shows_nothing, symbol_art_member, texts_in, transform_copies,
    turn_brush_art_over, type_as_read, type_paint_limit, warp_number, warps,
};
pub use ai::{GradientLook, GradientPlaces, GradientRow, gradient_rows_to_place, type_gradient_places};
pub use ai::{HYPHENATION_LANGUAGES, MAX_LEGACY_SIZE, MAX_LEGACY_STORY_TABS, MAX_LEGACY_TAB_POSITION, MAX_LEGACY_TABS};
pub use ai::{ImageLook, effects_countable, outlines_countable, save_work};
pub use ai::{
    LINKED_PAGE_PICTURES, LINKED_PLACEHOLDERS, LINKED_PREVIEWS, NameEncoding, PLACED_COPIES_LEFT_OUT, STYLES_UNREAD, UNKNOWN_OPERATORS, UNKNOWN_PART,
    UNREAD_KINDS,
};
#[cfg(any(test, feature = "work-count"))]
pub use ai::{MAX_BRUSH_CHECKS, PAINTED_VISITS, use_test_draw_work, use_test_look_comparisons};
pub use ai::{MAX_DASH_CHECKS, aligns_dashes, dashed_path_opens_live, dashed_type_opens_live};
pub use ai::{MAX_FILE_LOOK_PAIRS, MAX_OUTLINE_LINES, measure_with_strokes};
pub use ai::{MAX_PAGE_COMPARISONS, compared_in_mask, compared_pages, page_comparisons, shown_in_masks};
#[cfg(any(test, feature = "work-count"))]
pub use ai::{OPEN_WORK_LIMIT, SAVE_WORK_LIMIT};
pub use ai::{PathShares, bends_path, blurs_follow, image_checks, path_row_takes, stores_too_many, without_raster_effects};
pub use ate::mojikumi as mojikumi_file;
pub use ate::{
    MAX_AREA_LENGTH, MAX_BYTES as MAX_TEXT_DOCUMENT, MAX_FRAMES, MAX_KERN_RUNS, MAX_PARA_STYLE_TABS, MAX_SEGMENTS, MAX_SHEETS as MAX_TEXT_SHEETS,
    MAX_SPACING_NUMBER, MAX_STORY, MAX_STORY_TABS, MAX_STYLE_NAME_BYTES, MAX_TAB_POSITION, MAX_TABS, MAX_VALUES as MAX_TEXT_VALUES,
    NORMAL_CHAR_STYLE, NORMAL_PARA_STYLE, OpenType, STRAIGHT_TURN, dictionary_language_code, held_features, held_leader, holds_sized_type,
    justification_percent, length_fraction, linked_own_scales, record_version, recover_ai_page_sizes, spacing_share, takes_line, turn_under,
};
pub use file_fonts::PageFonts;
pub use native::{
    AiLayers, ai_alone, ai_alone_decoded, ai_alone_decoded_with_fonts, ai_alone_on_page, ai_alone_on_page_decoded, ai_alone_with, ai_layers_alone,
    ai_layers_alone_decoded, ai_layers_alone_decoded_with_fonts, ai_named_artboard, ai_opened_artboard, ai_opened_artboard_decoded,
    ai_pdf_part_again, decode_ai_private, is_loss, is_page_picture, layered_ai, layered_ai_from, layered_ai_with_mismatch, page_picture_key,
};
pub use native::{MAX_TEXT, MAX_WRAP_WORK, scale_art, scale_blend_distances, scale_document};
pub(crate) use native::{
    data_effect_scaling, keep_steps_in_symbols, place_instances_by, place_instances_in, put_back_in_symbols, scale_read_symbols, scale_symbol_art,
};
pub use predefined_cmap::{JAPANESE, composite_font, japanese_code, with_selectors};
pub(crate) use text::document_font;
pub use text::{document_font_kept, postscript_face, postscript_form, postscript_word};
pub use text::{family_style, page_widths_note};

/// The page of a PostScript file without a bounding box (US Letter).
const LETTER: [f64; 4] = [0.0, 0.0, 612.0, 792.0];
/// Largest page side read (points).
const MAX_SIDE: f64 = 1e5;

/// A read file.
#[derive(Debug)]
pub struct Imported {
    pub document: Document,
    pub warnings: Vec<String>,
    /// The document shows the file's preview: its PostScript couldn't be read.
    pub preview: bool,
    /// The strokes of the outlines of lines on the file's page ([`Out::line_strokes`]).
    pub(crate) line_strokes: HashMap<NodeId, Arc<Node>>,
}

/// `img` as a PNG with fast compression, which keeps opening a file with large images quick.
pub(crate) fn png(img: &craft_image_codecs::Image) -> Option<Vec<u8>> {
    let opts = craft_image_codecs::EncodeOptions { png_compression: craft_image_codecs::PngCompression::Fast, ..Default::default() };
    craft_image_codecs::encode(img, craft_image_codecs::Format::Png, &opts).ok()
}

/// The DSC comments the reader uses.
#[derive(Debug, Default, PartialEq)]
struct Dsc {
    /// `llx lly urx ury` in PostScript's default space.
    bbox: Option<[f64; 4]>,
    pages: Option<u32>,
    /// In the legacy Illustrator format: its header has `%AI…` comments or names the app as the
    /// creator (see the module docs for the specification).
    illustrator: bool,
    /// Its prolog is the one VectorCraft's legacy `.ai` writer includes
    /// ([`crate::legacy_ai::PROCSET`] in `%%DocumentSuppliedResources`).
    own_legacy: bool,
    /// The page header identifies our EPS writer. The editing program has its own creator.
    own_eps: bool,
}

/// The four numbers of a bounding box comment's value, when it has them and they make a box
/// within [`MAX_SIDE`].
fn box_of(v: &str) -> Option<[f64; 4]> {
    let n: Vec<f64> = v.split_whitespace().map_while(|w| w.parse::<f64>().ok()).collect();
    let [x0, y0, x1, y1] = n.as_slice() else { return None };
    let b = [*x0, *y0, *x1, *y1];
    (b.iter().all(|v| v.is_finite() && v.abs() <= MAX_SIDE) && x1 > x0 && y1 > y0).then_some(b)
}

impl Dsc {
    /// The comments of `ps`: from the header, or (`(atend)`) the last ones in the file, bounded by
    /// `craft_eps::MAX_EXTENDED_HEADER` / `craft_eps::MAX_TRAILER`. Preserves the last in-range
    /// header box within [`MAX_SIDE`].
    fn read(ps: &[u8]) -> Self {
        let shared = craft_eps::Comments::read_with_header_limit(ps, craft_eps::MAX_EXTENDED_HEADER);
        let head = &ps[..ps.len().min(craft_eps::MAX_EXTENDED_HEADER)];
        let (mut bbox, mut hires, mut atend, mut own_legacy, mut own_eps) = (None, None, false, false, false);
        for raw in head.split(|b| matches!(b, b'\n' | b'\r')).filter(|l| !l.is_empty()) {
            let line = String::from_utf8_lossy(raw);
            let line = line.trim_end();
            if line.starts_with("%%EndComments") || !line.starts_with('%') {
                break;
            }
            let value = |key: &str| line.strip_prefix(key).map(str::trim);
            if value("%%DocumentSuppliedResources:").is_some_and(|v| v.strip_prefix("procset ") == Some(crate::legacy_ai::PROCSET)) {
                own_legacy = true;
            }
            own_eps |= value("%%Creator:").is_some_and(|creator| creator.starts_with("VectorCraft "));
            if let Some(v) = value("%%HiResBoundingBox:") {
                if v.starts_with("(atend)") {
                    atend = true;
                } else {
                    hires = box_of(v).or(hires);
                }
            } else if let Some(v) = value("%%BoundingBox:") {
                if v.starts_with("(atend)") {
                    atend = true;
                } else {
                    bbox = box_of(v).or(bbox);
                }
            }
        }
        if atend {
            let tail = &ps[ps.len().saturating_sub(craft_eps::MAX_TRAILER)..];
            for raw in tail.split(|b| matches!(b, b'\n' | b'\r')).filter(|l| !l.is_empty()) {
                if !raw.starts_with(b"%%") {
                    continue;
                }
                let line = String::from_utf8_lossy(raw);
                let line = line.trim_end();
                if let Some(v) = line.strip_prefix("%%HiResBoundingBox:").map(str::trim) {
                    hires = box_of(v).or(hires);
                } else if let Some(v) = line.strip_prefix("%%BoundingBox:").map(str::trim) {
                    bbox = box_of(v).or(bbox);
                }
            }
        }
        Self { bbox: hires.or(bbox), pages: shared.pages, illustrator: shared.illustrator, own_legacy, own_eps }
    }
}

/// The PostScript errors the reader raises and what each means, which import warnings and errors
/// show after the error's name. `undefined` is not listed: its message names the undefined name
/// and leaves the error's name out.
pub const POSTSCRIPT_ERRORS: &[(&str, &str)] = &[
    ("dictstackunderflow", "the program ends a dictionary it didn't begin"),
    ("invalidaccess", "the program writes into a string that is read-only"),
    ("invalidfileaccess", "the program opens a file, which the reader can't do"),
    ("invalidrestore", "the program restores a saved state that was already restored"),
    ("ioerror", "data the program reads is damaged or cut short, or the program asks for a position in a file that has none"),
    ("limitcheck", "the program goes past one of the reader's limits"),
    ("nocurrentpoint", "the path has no point to continue from"),
    ("rangecheck", "a value is outside the range the operator takes"),
    ("stackunderflow", "the operator needs more values than the stack holds"),
    ("syntaxerror", "part of the program isn't valid PostScript text"),
    ("typecheck", "a value has the wrong type for the operator"),
    ("undefinedfilename", "the program runs, deletes or renames a file, which the reader can't do"),
    ("undefinedresource", "the program asks for a resource that isn't defined"),
    ("undefinedresult", "a calculation has no result, as in a division by zero"),
    ("unmatchedmark", "the operator looks for a mark on the stack and finds none"),
];

/// What went wrong, for the user (and for us, reading a report): the PostScript error with what
/// it means ([`POSTSCRIPT_ERRORS`]), the operator that raised it and the procedure it ran in
/// (`fault`).
fn reason(e: &PsError, fault: Option<&Fault>) -> String {
    let what = match e {
        PsError::Ps("undefined", at) => format!("it uses `{at}`, which VectorCraft's PostScript reader doesn't know"),
        PsError::Ps(name, at) => {
            let detail = match fault.and_then(|f| f.op) {
                Some(op) if at.is_empty() || at == op => format!("{name} in `{op}`"),
                Some(op) => format!("{name} in `{op}`: {at}"),
                None if at.is_empty() => name.to_string(),
                None => format!("{name} in `{at}`"),
            };
            match POSTSCRIPT_ERRORS.iter().find(|(n, _)| n == name) {
                Some((_, meaning)) => format!("a PostScript error ({detail}; {meaning})"),
                None => format!("a PostScript error ({detail})"),
            }
        }
        PsError::Limit(what) => return what.to_string(),
        PsError::Exit | PsError::Stop => return "the program stopped with an error".into(),
        PsError::Quit => return "the program ended early".into(),
    };
    match fault.map(|f| f.procs.as_slice()).unwrap_or_default() {
        [] => what,
        procs => {
            let names: Vec<String> = procs.iter().map(|p| format!("`{p}`")).collect();
            format!("{what}, in {}", names.join(" in "))
        }
    }
}

/// Read an EPS or PostScript file (its first page), an Illustrator EPS through the editing copy of
/// its art when it carries one (see `native`).
pub fn import(bytes: &[u8]) -> Result<Imported, String> {
    import_with(bytes, true)
}

/// The PostScript of an EPS or PostScript file (behind its binary header, if it has one).
fn program(bytes: &[u8]) -> Result<&[u8], String> {
    let (ps, _) = crate::sections(bytes).ok_or("the file's preview header points outside the file")?;
    if !ps.starts_with(b"%!") {
        return Err(NOT_POSTSCRIPT.into());
    }
    Ok(ps)
}

/// Why a file whose program doesn't start as PostScript does isn't read.
const NOT_POSTSCRIPT: &str = "this is not a PostScript file";

/// An EPS or PostScript file's page at the origin, read from its comments without running its
/// program: its bounding box (`%%HiResBoundingBox` when it has one), a US Letter page without
/// one. [`import_with`] runs the program on the same page when it reads what the page prints.
pub fn page(bytes: &[u8]) -> Result<Rect, String> {
    let [llx, lly, urx, ury] = Dsc::read(program(bytes)?).bbox.unwrap_or(LETTER);
    Ok(Rect::new(0.0, 0.0, urx - llx, ury - lly))
}

/// An EPS or PostScript file's bounding box (`%%HiResBoundingBox` when it has one) in its own
/// space, as `[llx, lly, urx, ury]`, read from its comments; `None` without one.
pub(crate) fn bounding_box(bytes: &[u8]) -> Option<[f64; 4]> {
    Dsc::read(program(bytes).ok()?).bbox
}

/// [`import`], an Illustrator EPS through the editing copy of its art only when `editing_data`
/// (else what its page prints, as any EPS).
pub fn import_with(bytes: &[u8], editing_data: bool) -> Result<Imported, String> {
    import_trusting(bytes, editing_data, false)
}

/// [`import_with`]; `trust`: an Illustrator EPS's layers are used even where they draw differently
/// from its page, with a note (`editingData: "always"`, as for a `.ai`).
pub fn import_trusting(bytes: &[u8], editing_data: bool, trust: bool) -> Result<Imported, String> {
    import_names(bytes, editing_data, trust, NameEncoding::default())
}

/// [`import_trusting`], with the names in the editing copy that aren't UTF-8 (layers, objects,
/// artboards, colors, gradients, patterns, graphic styles, swatches, brushes, symbols, variables
/// and data sets) read in `names`. The type of the document it gives that is set in families that
/// aren't available shows in the fallback font, and a warning names them.
pub fn import_names(bytes: &[u8], editing_data: bool, trust: bool, names: NameEncoding) -> Result<Imported, String> {
    read_checked(bytes, editing_data, trust, names, false).map(|read| *read)
}

/// [`import_names`] for a `.ai` (or `.ait`) in PostScript form: a program in the legacy format
/// keeps the artboard its header gives, with its art outside it, whether it comes in through its
/// layers or as its page, where an EPS comes in on its page, its art's box. A `.ai` of versions 3
/// and 4, which doesn't give its artboard's size, has a US Letter artboard around its template
/// box's center.
pub fn import_ai(bytes: &[u8], editing_data: bool, trust: bool, names: NameEncoding) -> Result<Imported, String> {
    read_checked(bytes, editing_data, trust, names, true).map(|read| *read)
}

/// [`import_names`] of a file in memory or on disk, or [`import_ai`] when `ai_file`. The program of a
/// file on disk is read in order as it runs. One that carries an editing copy of its art, or that is in
/// the legacy format, is held whole when that copy is read (`editing_data`): it is gone through more
/// than once. The caller calls [`Source::finish`] afterward to check whether the file changed during the read.
/// What is read is on the heap ([`read_checked`]).
pub fn import_file(file: &EpsFile<'_>, editing_data: bool, trust: bool, names: NameEncoding, ai_file: bool) -> Result<Box<Imported>, ReadError> {
    read_file(file, editing_data, trust, names, ai_file)
}

/// [`import_names`] (a `.ai` when `ai_file`, see [`import_ai`]). An EPS file can include others,
/// each read while the read of the one around it waits: what is read is kept on the heap, and the
/// steps that don't read an included file are functions of their own, so that a level takes little
/// stack.
fn read_checked(bytes: &[u8], editing_data: bool, trust: bool, names: NameEncoding, ai_file: bool) -> Result<Box<Imported>, String> {
    let file = EpsFile::open(Source::Borrowed(bytes)).map_err(|e| e.to_string())?;
    read_file(&file, editing_data, trust, names, ai_file).map_err(|e| e.to_string())
}

/// [`import_file`], what is read kept on the heap.
fn read_file(file: &EpsFile<'_>, editing_data: bool, trust: bool, names: NameEncoding, ai_file: bool) -> Result<Box<Imported>, ReadError> {
    let read = read_names(file, editing_data, trust, names, ai_file);
    // The PostScript reader can fall back to the page or preview when the editing data fails.
    vectorcraft_doc::cancel::check()?;
    let mut r = read?;
    text::drop_unshown_note(&mut r.warnings);
    r.document.limit_depth_noting(&mut r.warnings);
    r.warnings.extend(vectorcraft_text::FontDb::global().bind_document_file_fonts(&mut r.document));
    // The fonts of the document's type, whether it came from the page or from an editing copy: none
    // for type only measured or outlined.
    r.warnings.extend(vectorcraft_text::FontDb::global().unavailable_fonts(&r.document).notes());
    Ok(r)
}

/// The program of `file`, whose header is `dsc`, when the read needs all of it at once: it is in memory
/// already, or it can have an editing copy of the art to read (`editing_data`).
fn held_program<'a>(file: &EpsFile<'a>, dsc: &Dsc, editing_data: bool) -> Result<Option<Cow<'a, [u8]>>, SourceError> {
    if let Some(ps) = file.program_in_memory()? {
        return Ok(Some(ps));
    }
    let has_copy = |marks: Marks| marks.private || marks.layers;
    if editing_data && (dsc.own_legacy || dsc.illustrator || has_copy(file.marks()?)) { file.editing_program().map(Some) } else { Ok(None) }
}

/// [`import_names`] before the type's fonts are checked (a `.ai` when `ai_file`, see [`import_ai`]).
fn read_names(file: &EpsFile<'_>, editing_data: bool, trust: bool, names: NameEncoding, ai_file: bool) -> Result<Box<Imported>, ReadError> {
    let ends = file.ends(craft_eps::MAX_EXTENDED_HEADER, craft_eps::MAX_TRAILER)?;
    if !ends.starts_with(b"%!") {
        return Err(NOT_POSTSCRIPT.to_string().into());
    }
    let dsc = Dsc::read(&ends);
    drop(ends);
    let held = held_program(file, &dsc, editing_data)?;
    // The program to look for an editing copy in. One that is read in order has none.
    let copied = held.as_deref().filter(|_| editing_data);
    // A legacy `.ai` VectorCraft wrote: its prolog prints the art plainly (gradients flat, no
    // type), and its program has all of it, which is read as the format (as before the file
    // printed).
    if let Some(ps) = copied.filter(|_| dsc.own_legacy)
        && let Some(Ok(read)) = native::program_alone(ps, dsc.illustrator, ai_file, names)
    {
        return Ok(read);
    }
    vectorcraft_doc::cancel::check()?;
    let [llx, lly, urx, ury] = dsc.bbox.unwrap_or(LETTER);
    let frame = Rect::new(0.0, 0.0, urx - llx, ury - lly);
    let page = Affine::new([1.0, 0.0, 0.0, -1.0, -llx, ury]);
    let program = held.as_deref().map_or_else(|| Program::Parts(file.parts()), Program::Held);
    let mut ran = run_program(program, &dsc, page, frame);
    // What was drawn of a file that can't be read to its end isn't the file's art.
    if let Some(e) = ran.unread.take() {
        return Err(e.into());
    }
    let why = match &ran.result {
        Ok(()) if ran.drew() => {
            let Some(ps) = copied else { return Ok(ran.finish()) };
            return Ok(native::layered(ps, ran.finish(), page, trust, &dsc, ai_file, names)?);
        }
        Ok(()) => "it draws nothing VectorCraft's PostScript reader can show".to_string(),
        Err(why) => why.clone(),
    };
    // A file in the legacy Illustrator format whose program can't be run (a `.ai` that names the
    // prolog defining its operators without including it): its layers, which the program has, or
    // its art on one layer when it has none (Illustrator 3).
    let why = match copied.and_then(|ps| native::program_alone(ps, dsc.illustrator, ai_file, names)) {
        Some(Ok(read)) => return Ok(read),
        Some(Err(e)) => format!("{why}; its layers couldn't be read either ({e})"),
        None => why,
    };
    vectorcraft_doc::cancel::check()?;
    // Only a `.ai` still needs its program, for the artboard.
    let held = held.filter(|_| ai_file && editing_data);
    let mut read = preview_or_drawn(file, frame, ran, &why)?;
    // What a legacy `.ai` drew before the error keeps the file's artboard, as its whole page does.
    if let Some(ps) = held.as_deref().filter(|_| !read.preview) {
        native::on_header_artboard(&mut read, ps, page);
    }
    Ok(read)
}

/// A program to run: one in memory, or one that is read in order as it runs.
#[derive(Clone, Copy)]
enum Program<'a> {
    Held(&'a [u8]),
    Parts(Parts<'a>),
}

/// A PostScript program run to its end, or to the error that stopped it ([`run_program`]).
struct Ran {
    /// `Err` with what stopped it ([`reason`]).
    result: Result<(), String>,
    /// Why the program couldn't be read to where it ended.
    unread: Option<SourceError>,
    art: Box<Art>,
}

impl Ran {
    /// Whether it drew anything.
    fn drew(&self) -> bool {
        !self.art.drawn.is_empty()
    }

    /// The document of what it drew ([`finish`]). Only a caller that uses the document asks for it:
    /// the document of a file with much art takes time and memory to make.
    #[inline(never)]
    fn finish(self) -> Box<Imported> {
        Box::new(finish(*self.art))
    }
}

/// What a program drew: what [`finish`] needs of an [`Out`], which can't leave the thread the
/// program ran on.
struct Art {
    doc: Document,
    drawn: Drawn,
    shadings: HashSet<NodeId>,
    file_glyphs: file_fonts::FileFontGlyphs,
    line_strokes: HashMap<NodeId, Arc<Node>>,
    spots: Vec<(String, Color)>,
    colors: ColorCounts,
    warnings: Vec<String>,
}

impl From<Out> for Art {
    fn from(out: Out) -> Self {
        Self {
            doc: out.doc,
            drawn: out.drawn,
            shadings: out.shadings,
            file_glyphs: out.file_glyphs,
            line_strokes: out.line_strokes,
            spots: out.spots,
            colors: out.colors,
            warnings: out.warnings,
        }
    }
}

/// Run `program`, whose header is `dsc`, drawing on `frame` by `page`, on a thread with a deep stack:
/// its procedures can nest [`interp::MAX_DEPTH`] deep. Nothing in it reads another file, so an EPS
/// file that includes others takes one such thread at a time.
#[inline(never)]
fn run_program(program: Program<'_>, dsc: &Dsc, page: Affine, frame: Rect) -> Ran {
    let caller = std::thread::current().id();
    #[cfg(test)]
    let limits = testing::Limits::here();
    let run = || {
        // It runs on the caller's own stack where there are no threads, or none could be started.
        let room = if std::thread::current().id() == caller { interp::STACK_ROOM } else { interp::DEEP_STACK_ROOM };
        run_within(program, dsc, page, frame, room)
    };
    #[cfg(not(test))]
    return vectorcraft_text::with_deep_stack(run);
    #[cfg(test)]
    {
        let (ran, counts) = vectorcraft_text::with_deep_stack(|| limits.count(run));
        counts.add();
        ran
    }
}

/// [`run_program`] on this thread, its procedures taking at most `stack_room` bytes of stack.
fn run_within(program: Program<'_>, dsc: &Dsc, page: Affine, frame: Rect, stack_room: usize) -> Ran {
    let mut doc = Document::new(frame.width(), frame.height());
    doc.layers.clear();
    let lex = match program {
        Program::Held(ps) => Lexer::new(ps),
        Program::Parts(parts) => Lexer::in_parts(parts),
    };
    let mut it = Interp::over(lex, GState::default(), Out::new(doc, page, frame));
    it.stack_room = stack_room;
    it.illustrator = dsc.illustrator;
    it.own_writer = dsc.own_legacy || dsc.own_eps;
    let result = it.run();
    it.release();
    let result = result.map_err(|e| reason(&e, it.fault.as_ref()));
    let unread = it.lex.take_unread();
    let mut out = it.out;
    if let Some(n) = dsc.pages.filter(|n| *n > 1) {
        out.warn(&format!("only the first of the file's {n} pages was read"));
    }
    Ran { result, unread, art: Box::new(out.into()) }
}

/// The file `file` whose program can't be shown whole, `why` saying what stopped it: its preview, else
/// what the program drew (`ran`).
#[inline(never)]
fn preview_or_drawn(file: &EpsFile<'_>, frame: Rect, mut ran: Ran, why: &str) -> Result<Box<Imported>, ReadError> {
    if let Some(p) = preview::preview(file, frame)? {
        let warnings = vec![format!("this file's PostScript couldn't be read ({why}): {}", p.what)];
        return Ok(Box::new(Imported { document: p.document, warnings, preview: true, line_strokes: HashMap::new() }));
    }
    if ran.drew() {
        ran.art.warnings.insert(0, format!("the file was read up to an error ({why}): what follows it was left out"));
        return Ok(ran.finish());
    }
    match ran.result {
        Ok(()) => {
            ran.art.warnings.push("the file draws nothing".into());
            Ok(ran.finish())
        }
        Err(_) => Err(format!("this PostScript file can't be read ({why}): save it as PDF or SVG in the app that made it").into()),
    }
}

/// The document of `art`: one layer, clipped art in clipping groups (grouped art in groups), the
/// spot inks as spot swatches, in CMYK when most process colours were.
fn finish(mut art: Art) -> Imported {
    #[cfg(test)]
    testing::FINISHED.set(testing::FINISHED.get() + 1);
    let mut drawn = std::mem::take(&mut art.drawn);
    graphics::merge_strips(&mut drawn, &mut art.shadings);
    let mut children = vectorcraft_doc::clipnest::nest(&mut art.doc, drawn);
    if !art.shadings.is_empty() {
        graphics::collapse(&mut children, &art.shadings);
    }
    // The fonts made of the glyphs of fonts the file carries, for their type.
    let kept = std::mem::take(&mut art.file_glyphs).keep(&mut art.doc.images);
    file_fonts::keep_file_fonts(&mut children, &kept, &art.doc.images);
    let mut layer = Node::layer(art.doc.alloc_id(), "Layer 1", LayerColor::Preset(0));
    layer.extras_mut().auto_layer_name = Some(1);
    if let Some(c) = layer.children_mut() {
        *c = children;
    }
    finish_with(art, vec![Arc::new(layer)])
}

pub(crate) const GRAPHIC_STYLE_TILE_UNREAD: &str = "Could not read the pattern tile in a graphic style";
pub(crate) const GRAPHIC_STYLE_LOOK_UNREAD: &str = "Could not restore the pattern appearance of a graphic style";

/// The start of the note that names the graphic styles read without some of their parts, and what
/// each goes without.
pub(crate) const GRAPHIC_STYLES_IN_PART: &str = "Some graphic styles came in without parts that could not be read";
/// The start of the note that names the listed graphic styles that aren't read.
pub(crate) const GRAPHIC_STYLES_LEFT_OUT: &str = "Some graphic styles could not be read and were left out";

/// Whether a listed graphic style lost its pattern tile or the appearance drawn with it.
pub fn is_graphic_style_tile_loss(warning: &str) -> bool {
    warning.starts_with(GRAPHIC_STYLE_TILE_UNREAD) || warning.starts_with(GRAPHIC_STYLE_LOOK_UNREAD)
}

/// The document of `art`, as `layers`: the spot inks as spot swatches, in CMYK when most colors
/// were ([`ColorCounts::mostly_cmyk`]). An ink with the name of a default swatch takes that swatch's
/// place, as a named color of an Illustrator file does, so it keeps its name and its plate. None and
/// Registration, which are reserved, keep theirs.
fn finish_with(art: Art, layers: Vec<Arc<Node>>) -> Imported {
    let mut doc = art.doc;
    if art.colors.mostly_cmyk() {
        doc.color_mode = ColorMode::Cmyk;
        let (swatches, groups) = vectorcraft_color::default_swatches(ColorMode::Cmyk.model());
        (doc.swatches, doc.swatch_groups) = (swatches.into(), groups.into());
    }
    // `taken` holds the names `Document::swatch` finds: each swatch's name, and Registration.
    let mut taken: HashSet<String> = doc.swatches_iter().map(|s| s.name.clone()).chain([REGISTRATION.to_string()]).collect();
    // The default swatches no ink has taken the place of yet.
    let mut defaults: HashSet<String> = doc.swatches_iter().filter(|s| !s.is_reserved()).map(|s| s.name.clone()).collect();
    for (name, color) in art.spots {
        let default = defaults.remove(&name);
        let swatch = Swatch { name, paint: Paint::solid(color), global: true, spot: true };
        if taken.insert(swatch.name.clone()) {
            doc.swatches.push(swatch);
        } else if default && let Some(place) = doc.swatch_mut(&swatch.name) {
            *place = swatch;
        }
    }
    // Tiling patterns are pattern swatches, numbered when an ink has the pattern's name.
    drop(taken);
    if !doc.patterns.is_empty() {
        let mut names = doc.free_swatch_names();
        for pattern in doc.patterns.iter().map(|p| p.name.clone()).collect::<Vec<_>>() {
            let name = names.take(&pattern);
            doc.swatches.push(Swatch { name, paint: Paint::Pattern { pattern, xf: Affine::IDENTITY }, global: false, spot: false });
        }
    }
    doc.layers = layers;
    let mut warnings = art.warnings;
    doc.limit_depth_noting(&mut warnings);
    Imported { document: doc, warnings, preview: false, line_strokes: art.line_strokes }
}
