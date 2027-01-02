//! EPS export for every EPS path (`document.export {format: eps}`, `document.exportEps`, Export As
//! → EPS Options): the options parsed from the params, transparency flattened with a flattener
//! preset, one file of the art's bounds or one per artboard (with a central file of the whole
//! document when there are several and art shows), the preview rendered and the thumbnail made
//! from it, and embeds the native document for reopening when serialization succeeds. On failure,
//! export writes the artwork with a warning and the EPS cannot reopen as the original document, while
//! Save is an error and writes nothing. [`read`] reads EPS and PostScript files.

use std::borrow::Cow;

use craft_geom::{Point, Rect};
use serde::Deserialize;
use serde_json::{Value, json};
use vectorcraft_color::cms;
use vectorcraft_doc::Document;
use vectorcraft_eps::{EpsFile, EpsOptions, Level, Overprint, Preview, Raster, ReadError};
use vectorcraft_flatten::gradient_inks::{MIXES_SHIFTED, SPOTS_TO_PROCESS};
use vectorcraft_render::{RenderOptions, Rendered};

use super::super::flatten::{
    FlattenOptions, GRADIENTS_RASTERIZED, OverWhite, SPOTS_IN_PROCESS, drawn_art_shows_transparency, expand_tiles_noting, flatten_expanded_noting_in,
    flatten_source_noting_in, live_instance_warning,
};
use super::super::links::LinkBase;
use super::super::rasterfx::MovedImages;
use super::super::{CommandSpec, EngineError, Result, Session, bad, cmd, has_doc, str_param, switch_or};
use super::load::{EDITING_DAMAGED, err, importing_drawing, restore};
use super::reader::{Eps, Read, Reading, Source};
use super::{ArtboardPick, Encoded, FormatOption, file_name};

const C: &str = "document.export";

/// Most pixels along a side of a preview.
const MAX_PREVIEW: f64 = 2048.0;
/// Save needs a lightweight compatibility preview, not an uncompressed 16 MiB image beside
/// a small vector. TIFF format choices are unchanged; there is no public resolution option.
const SAVE_PREVIEW: f64 = 1024.0;
/// Most pixels along a side of a thumbnail.
const THUMBNAIL: f64 = 128.0;

/// Reads an EPS or PostScript file, or a `.ai` or `.ait` file in PostScript form: the native document
/// that our EPS files carry, unpacked as it is read, else what the program draws, read in order as it
/// runs. The preview behind a binary header is read only when the program can't be shown.
pub(super) fn read(source: Source<'_>, reading: &Reading<'_>) -> Result<Read> {
    read_boxed(source, reading).map(|read| *read)
}

/// [`read`], what is read kept on the heap. The program can draw placed EPS files, each read in turn while
/// the read of the one around it waits here: the steps before and after it are functions of their own, so
/// that a level takes little stack.
#[inline(never)]
fn read_boxed(source: Source<'_>, reading: &Reading<'_>) -> Result<Box<Read>> {
    let name = file_name(reading.name);
    let refused = |e| match e {
        ReadError::Source(e) => e.into(),
        ReadError::File(why) => err(format!("can't open `{name}`: {why}")),
    };
    let file = EpsFile::open(source).map_err(refused)?;
    // A DCS file's plates print from its file: it is only placed linked.
    if file.is_dcs()? {
        return Err(err(format!("can't open `{name}`: {}", crate::cmd::place::dcs::LINK_ONLY)));
    }
    let carried = file.has_native()?;
    if carried {
        let native = file.native()?;
        // A native document installs its color profiles as it is decoded.
        source.finish()?;
        if let Some(read) = restored(native, &file)? {
            return Ok(read);
        }
    }
    let opts = reading.options;
    // A `.ai` keeps the artboard its header gives; an EPS comes in on its page.
    let ai_file = matches!(super::extension(reading.name).as_str(), "ai" | "ait");
    let mut inks = None;
    let import = || vectorcraft_eps::import_file(&file, opts.editing_data, opts.trust_editing_data, opts.legacy_names, ai_file);
    let drawn = importing_drawing(&mut inks, reading.through, import);
    vectorcraft_doc::cancel::check()?;
    let mut read = drawn_read(drawn.map_err(refused)?);
    read.inks = inks;
    if carried {
        read.warnings.insert(0, EDITING_DAMAGED.to_string());
    }
    Ok(read)
}

/// The native document `native` that `file` carries. `None` when it doesn't read.
#[inline(never)]
fn restored(native: Option<Vec<u8>>, file: &EpsFile<'_>) -> Result<Option<Box<Read>>> {
    let Some((doc, warnings)) = native.and_then(|bytes| restore(&bytes)) else { return Ok(None) };
    let eps = Some(Eps { preview: false, editable: file.has_editable_data()? });
    Ok(Some(Box::new(Read { restored: true, eps, ..Read::of(doc, warnings) })))
}

/// What the program of an EPS file draws, as its reader gives it.
#[inline(never)]
fn drawn_read(drawn: Box<vectorcraft_eps::Imported>) -> Box<Read> {
    let eps = Some(Eps { preview: drawn.preview, editable: false });
    Box::new(Read { eps, ..Read::of(drawn.document, drawn.warnings) })
}

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "document.exportEps",
        "Export EPS",
        [],
        None,
        "{path?, level?: 2|3 (default; PostScript language level: 3 writes smooth gradients and masks transparent image pixels out, 2 steps gradients and writes those pixels white), previewFormat?: none|tiffBw|tiffColor (default: a TIFF preview other apps show), transparentPreview?: true (else on white), overprints?: preserve (default; brush art inherits Overprint Stroke; paper white fills and strokes knock out with document.setup discardWhiteOverprint; white linked to a spot swatch that has a color, at a tint above 0%, still overprints)|discard, flattenerPreset?: \"medium\" (default; high, low or a saved preset: flattener.presets.list), flattener?: {preset fields of object.flattenTransparency over the preset} (export trimming follows the General preference), editableEps?: false (include an editing copy for other applications; requires the whole document with one artboard; in a CMYK document's copy RGB and Lab colors without a global or spot swatch are stored in CMYK), embedFonts?: true (type is always written as outlines, so no fonts are needed), includeLinkedFiles?: false (the embedded document keeps linked images whole, not just their previews), thumbnails?: true (a PNG thumbnail in the file), cmykPostScript?: true (RGB documents written in CMYK), compatibleGradients?: false (stepped gradients at level 3 too), selectedOnly?: false, useArtboards?: true (one file per chosen artboard, artboards?/range?, {stem}_{artboard}.eps, the bounding box the artboard; with two or more, also the central file {stem}.eps first: the whole document, the bounding box the visible art; none when no art shows) | false (one file, the bounding box the visible art, y up from the first artboard's bottom-left corner, even when artboards are named; the default when none are named), format?: \"eps\", artboard?: i | artboards?: [i…] | range?: \"1-3, 5\" (the artboards written; naming them without useArtboards works as useArtboards: true)} → {path, bytes, warnings, files?}; no path → {dataBase64, …}. Transparency is flattened with the preset (EPS has none), and so is an image with partly transparent pixels (at level 2, fully clear ones too) over other art; the native document is embedded in comments for reopening. If native serialization fails, export writes the visible artwork with a warning and omits the native document, even with includeLinkedFiles or editableEps. That EPS cannot reopen as the original document. Same as document.export {format: eps}. A format other than eps, a key EPS doesn't take, and an unknown key inside flattener, are refused",
        has_doc,
        export_eps
    )]
}

/// The EPS options `document.formats` lists.
pub(crate) const OPTIONS: &[FormatOption] = &[
    super::ARTBOARD,
    super::ARTBOARDS,
    super::RANGE,
    FormatOption {
        name: "useArtboards",
        ty: "boolean",
        default: "null",
        description: "true: one file per chosen artboard (default all), <file>_<artboard>.eps, and with two or more a central <file>.eps of the whole document (when no art shows, Export writes none and Save writes it on the first artboard); absent: the same when artboard, artboards or range names artboards, else one file of the visible art; false: one file of the visible art, even when artboards are named (Save: the first artboard when no art shows)",
    },
    FormatOption { name: "level", ty: "integer", default: "3", description: "PostScript language level, 2 or 3" },
    FormatOption {
        name: "previewFormat",
        ty: "string",
        default: "\"tiffColor\"",
        description: "none, tiffBw (1 bit) or tiffColor: a TIFF preview other apps show",
    },
    FormatOption {
        name: "transparentPreview",
        ty: "boolean",
        default: "true",
        description: "the colour preview keeps transparency (false: on white)",
    },
    FormatOption { name: "overprints", ty: "string", default: "\"preserve\"", description: "preserve or discard overprinting fills and strokes" },
    FormatOption {
        name: "flattenerPreset",
        ty: "string",
        default: "\"medium\"",
        description: "the flattener preset transparency is flattened with: high, medium, low or a saved one",
    },
    FormatOption {
        name: "flattener",
        ty: "object",
        default: "null",
        description: "object.flattenTransparency preset fields over the preset. Export trimming follows the General preference",
    },
    FormatOption {
        name: "embedFonts",
        ty: "boolean",
        default: "true",
        description: "type is written as outlines, so the file needs no fonts either way",
    },
    FormatOption {
        name: "includeLinkedFiles",
        ty: "boolean",
        default: "false",
        description: "the embedded document keeps linked images whole (else their previews)",
    },
    FormatOption { name: "thumbnails", ty: "boolean", default: "true", description: "a small PNG thumbnail in the file" },
    FormatOption {
        name: "cmykPostScript",
        ty: "boolean",
        default: "true",
        description: "RGB documents are written in CMYK, for devices without RGB",
    },
    FormatOption { name: "compatibleGradients", ty: "boolean", default: "false", description: "gradients as stepped fills at level 3 too" },
    FormatOption { name: "selectedOnly", ty: "boolean", default: "false", description: "only the selected objects, in their layers" },
    FormatOption {
        name: "editableEps",
        ty: "boolean",
        default: "false",
        description: "include an editing copy for other applications in a whole-document EPS with one artboard; in a CMYK document's copy RGB and Lab colors without a global or spot swatch are stored in CMYK",
    },
];

/// The EPS params, as they come (each checked when read).
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Params {
    #[serde(flatten)]
    boards: ArtboardPick,
    use_artboards: Option<bool>,
    level: Option<Value>,
    preview_format: Option<String>,
    transparent_preview: Option<bool>,
    overprints: Option<String>,
    flattener_preset: Option<String>,
    flattener: Option<Value>,
    include_linked_files: Option<bool>,
    thumbnails: Option<bool>,
    cmyk_post_script: Option<bool>,
    compatible_gradients: Option<bool>,
}

/// The settings of one EPS export.
struct Settings {
    /// The writer's options (the region, origin and native document are set per file).
    eps: EpsOptions,
    flatten: FlattenOptions,
    include_linked: bool,
    thumbnails: bool,
    boards: ArtboardPick,
    use_artboards: Option<bool>,
    editable: bool,
}

/// An option read by `read`, or an error listing what it may be.
fn choice<T>(field: &str, v: Option<String>, read: impl Fn(&str) -> Option<T>, default: T, allowed: &str) -> Result<T> {
    match v {
        None => Ok(default),
        Some(s) => read(&s).ok_or_else(|| bad(C, format!("EPS {field} `{s}`: {allowed}"))),
    }
}

/// The flattener options `p` asks for (`flattenerPreset` and `flattener` over it), built-in
/// presets and `saved` ones; discarded overprints are dropped from the flattened art too.
fn flattener(p: &Params, saved: &[super::super::FlattenerPreset]) -> Result<FlattenOptions> {
    FlattenOptions::for_export(p.flattener_preset.as_deref(), p.flattener.as_ref(), saved).map_err(|e| bad(C, format!("EPS flattener: {e}")))
}

fn params(p: &Value) -> Result<Params> {
    if p.is_object() { Params::deserialize(p).map_err(|e| bad(C, format!("EPS options: {e}"))) } else { Ok(Params::default()) }
}

fn parse(p: &Value) -> Result<Settings> {
    let q = params(p)?;
    let d = EpsOptions::default();
    let overprint = choice("overprints", q.overprints.clone(), Overprint::from_id, d.overprint, "preserve or discard")?;
    let mut flatten = flattener(&q, &[])?;
    flatten.discards_overprints = flatten.preserve_overprints && overprint == Overprint::Discard;
    flatten.preserve_overprints &= overprint == Overprint::Preserve;
    flatten.prints_overprints = flatten.preserve_overprints;
    // The writer draws colorized images in their ink.
    flatten.keeps_colorize = true;
    let level = q.level.as_ref().map(super::dxf::text);
    let eps = EpsOptions {
        level: choice("level", level, Level::from_id, d.level, "2 or 3")?,
        preview: choice("previewFormat", q.preview_format.clone(), Preview::from_id, d.preview, "none, tiffBw or tiffColor")?,
        transparent_preview: q.transparent_preview.unwrap_or(true),
        overprint,
        cmyk: q.cmyk_post_script.unwrap_or(true),
        compatible_gradients: q.compatible_gradients.unwrap_or(false),
        ..d
    };
    Ok(Settings {
        eps,
        flatten,
        include_linked: q.include_linked_files.unwrap_or(false),
        thumbnails: q.thumbnails.unwrap_or(true),
        boards: q.boards,
        use_artboards: q.use_artboards,
        editable: editable_requested(p, C)?,
    })
}

fn editable_requested(p: &Value, command: &str) -> Result<bool> {
    switch_or(p, "editableEps", false, command)
}

const EDITABLE_SCOPE: &str = "Editable EPS requires the whole document with one artboard";

/// An export that crops the document cannot carry a whole-document editing copy.
pub fn check_scoped_export(p: &Value, command: &str) -> Result<()> {
    if editable_requested(p, command)? {
        return Err(bad(command, EDITABLE_SCOPE));
    }
    Ok(())
}

/// Refuse editing copies of cropped exports before scheduling any file work.
pub fn check_editable_scope(doc: &Document, p: &Value) -> Result<()> {
    editable_scope(doc, p, || switch_or(p, "selectedOnly", false, C))
}

/// [`check_editable_scope`] with `selected_only` read when the file is to be editable.
fn editable_scope(doc: &Document, p: &Value, selected_only: impl FnOnce() -> Result<bool>) -> Result<()> {
    let set = params(p)?;
    if editable_requested(p, C)?
        && (doc.artboards.len() != 1
            || set.use_artboards == Some(true)
            || (set.use_artboards != Some(false) && set.boards.resolve(doc.artboards.len()).map_err(|e| bad(C, e))?.is_some())
            || selected_only()?)
    {
        return Err(bad(C, EDITABLE_SCOPE));
    }
    Ok(())
}

/// `p` checked (dialogs keep themselves open on an error) and with a saved flattener preset of
/// `saved` it names written out, as the encoder needs it.
pub fn resolve(p: &Value, saved: &[super::super::FlattenerPreset]) -> std::result::Result<Value, String> {
    let run = || -> Result<Value> {
        let q = expanded(C, p, saved)?.unwrap_or_else(|| p.clone());
        parse(&q)?;
        Ok(q)
    };
    run().map_err(|e| e.to_string())
}

/// `p` with a saved flattener preset it names written out as `flattener` options, for the
/// encoder, which knows only the built-in presets; `None` when `p` names none.
fn expanded(cmd: &str, p: &Value, saved: &[super::super::FlattenerPreset]) -> Result<Option<Value>> {
    match str_param(p, "flattenerPreset") {
        Some(name) if !name.trim().is_empty() && FlattenOptions::preset(name).is_none() => {
            let o = FlattenOptions::for_export(Some(name), p.get("flattener"), saved).map_err(|e| bad(cmd, format!("flattener: {e}")))?;
            let mut q = p.clone();
            q["flattener"] = serde_json::to_value(o).map_err(|e| EngineError::Other(e.to_string()))?;
            if let Some(m) = q.as_object_mut() {
                m.remove("flattenerPreset");
            }
            Ok(Some(q))
        }
        _ => Ok(None),
    }
}

/// One file to write: its artboard, region and origin.
type Page = (Option<usize>, Rect, Point);

/// The files to write: `(artboard, region, origin)` each — every chosen artboard with its corner
/// as the origin, or the visible art's bounds with the first artboard's corner. With two or more
/// chosen artboards, a central file of the visible art comes first (none when no art shows).
/// `saving`: Save always writes the file it names, so with no visible art that file's region is
/// the first artboard, and the second value is true.
fn pages(doc: &Document, set: &Settings, saving: bool) -> Result<(Vec<Page>, bool)> {
    let n = doc.artboards.len();
    let named = set.boards.resolve(n).map_err(|e| bad(C, e))?;
    let boards = match (set.use_artboards, named) {
        (Some(false), _) => None,
        (_, Some(b)) => Some(b),
        (Some(true), None) => Some((0..n).collect()),
        (None, None) => None,
    };
    let corner = |r: Rect| Point::new(r.x0, r.y1);
    let art = |art: Rect| (None, art, doc.artboards.first().map_or(corner(art), |a| corner(a.rect)));
    // The visible art's bounds; for Save with no visible art, the first artboard (true).
    let visible = || match vectorcraft_render::encode::read_output_bounds(doc) {
        Some(bounds) => Some((bounds, false)),
        None if saving => doc.artboards.first().map(|a| (a.rect, true)),
        None => None,
    };
    match boards {
        Some(boards) => {
            let central = (boards.len() > 1).then(visible).flatten();
            let each = boards
                .into_iter()
                .map(|b| doc.artboards.get(b).map(|a| (Some(b), a.rect, corner(a.rect))).ok_or_else(|| bad(C, format!("no artboard {}", b + 1))));
            let pages = central.map(|(bounds, _)| Ok(art(bounds))).into_iter().chain(each).collect::<Result<_>>()?;
            Ok((pages, central.is_some_and(|(_, blank)| blank)))
        }
        None => {
            let missing = if saving { "the document has no artboard" } else { "nothing to export: the document has no visible art" };
            let (bounds, blank) = visible().ok_or_else(|| bad(C, missing))?;
            Ok((vec![art(bounds)], blank))
        }
    }
}

/// Pixels a point for `rect`: one, or fewer when it is larger than `max` a side.
fn fit(rect: Rect, max: f64) -> f64 {
    let long = rect.width().max(rect.height());
    if long > max { max / long } else { 1.0 }
}

/// `rect` of `doc` drawn at [`fit`]'s scale for `max`, transparent or on white.
fn render(r: &mut vectorcraft_render::Renderer, doc: &Document, rect: Rect, max: f64, transparent: bool) -> Result<Rendered> {
    let scale = fit(rect, max);
    vectorcraft_render::raster_size(rect, scale).map_err(|e| bad(C, e))?;
    let opts = RenderOptions {
        background: (!transparent).then_some([255; 4]),
        skip_templates: true,
        rasterize_bands: true,
        made_art: Some(vectorcraft_render::PICTURE_ART),
        ..Default::default()
    };
    Ok(r.render_region_with(doc, rect, scale, &opts))
}

/// `img` as the writer takes it: straight RGBA.
fn straight(img: &Rendered) -> Raster {
    Raster { width: img.width, height: img.height, rgba: img.to_straight() }
}

/// The thumbnail of `rect` made from `preview`, the same rect rendered larger: at the size a
/// thumbnail render of `rect` has, each pixel the average of the preview's pixels under it, on white.
fn thumbnail_of(preview: &Rendered, rect: Rect) -> Result<Raster> {
    let (width, height) = vectorcraft_render::raster_size(rect, fit(rect, THUMBNAIL)).map_err(|e| bad(C, e))?;
    let mut rgba = preview.area_resized(width, height).map_err(|e| bad(C, e))?.pixels;
    // Premultiplied over white: each channel gains the white the pixel's alpha leaves showing.
    for px in rgba.as_chunks_mut::<4>().0 {
        let clear = 255 - px[3];
        for c in &mut px[..3] {
            *c = c.saturating_add(clear);
        }
        px[3] = 255;
    }
    Ok(Raster { width, height, rgba })
}

/// What the file carries to reopen: `doc` (with only artboard `board` when the file is one of
/// several artboards), with linked images whole when `include_linked`, and without an Export for
/// Screens folder outside the read roots ([`super::access::for_native_file`]).
fn native(doc: &Document, board: Option<usize>, include_linked: bool) -> super::native::SavedAttachment {
    let doc = &*super::access::for_native_file(doc, include_linked);
    let options = vectorcraft_format::SaveOptions { version: vectorcraft_format::version_for(doc), ..Default::default() };
    let several = board.filter(|_| doc.artboards.len() > 1);
    if several.is_none() && !include_linked {
        return super::native::save_attachment(doc, &options);
    }
    let mut d = doc.clone();
    if let Some(a) = several.and_then(|b| doc.artboards.get(b)) {
        d.artboards = vec![a.clone()];
    }
    if include_linked {
        // A blob keeps its preview only while its file hasn't been read.
        for blob in d.images.values_mut().filter(|b| !b.is_proxy()) {
            blob.proxy = None;
        }
    }
    super::native::save_attachment(&d, &options)
}

/// Encode `doc` as EPS: one file of the visible art, or with Use Artboards one per chosen
/// artboard (after a central file of the whole document when there are several and art shows).
/// Transparency is flattened first (once for all of them); the previews show `doc` itself.
/// The document's links are looked for from `base`.
pub(super) fn encode(doc: &Document, p: &Value, base: LinkBase<'_>) -> Result<Encoded> {
    encode_document(doc, p, base, false)
}

/// Save writes the pages Export does (the visible art's bounds, or with Use Artboards the chosen
/// artboards), with a smaller preview. A single file, the one the document becomes, carries all
/// the native editing data; with no visible art its page is the first artboard.
pub(super) fn encode_save(doc: &Document, p: &Value, base: LinkBase<'_>) -> Result<Encoded> {
    encode_document(doc, p, base, true)
}

pub(super) fn check_save_options(doc: &Document, p: &Value) -> Result<()> {
    let set = parse(p)?;
    check_artwork_scope(doc, p, true)?;
    set.boards.resolve(doc.artboards.len()).map_err(|e| bad(C, e))?;
    Ok(())
}

fn check_artwork_scope(doc: &Document, p: &Value, saving: bool) -> Result<()> {
    if !saving {
        return check_editable_scope(doc, p);
    }
    // A null option of a save counts as left out.
    let selected_only = !matches!(p.get("selectedOnly"), Some(Value::Null)) && switch_or(p, "selectedOnly", false, C)?;
    editable_scope(doc, p, || Ok(selected_only))?;
    if selected_only {
        return Err(bad(C, "EPS Save writes all artwork: use document.export for selected-only EPS"));
    }
    Ok(())
}

/// Encode the EPS artwork and collect drawing warnings for Save and Export.
fn encode_document(doc: &Document, p: &Value, base: LinkBase<'_>, saving: bool) -> Result<Encoded> {
    // The whole encode runs on a deep thread where `doc` needs one, and is refused before anything is written where
    // none can be started: its flattening never falls back to the caller's stack.
    crate::cmd::rasterfx::on_deep_stack_refusing(doc, || encode_with_drawing_warnings(|| encode_document_inner(doc, p, base, saving)))
        .map_err(EngineError::Other)?
}

/// Return the encoded EPS with its outline and raster drawing warnings.
fn encode_with_drawing_warnings(encode: impl FnOnce() -> Result<Encoded>) -> Result<Encoded> {
    use vectorcraft_render::effects::stroke::{STROKE_OUTLINE_LOBES, with_lobe_fallback};

    use crate::cmd::rasterfx::{cut_brush_warning, rasterize_band_warning, uncut_strokes_warning};

    let band_fallbacks = vectorcraft_render::rasterize_band_fallbacks();
    let uncut_before = vectorcraft_render::addons::halftone::uncut_strokes();
    let cut_before = vectorcraft_brush::strokes_cut();
    let (out, fallback) = with_lobe_fallback(encode);
    let mut out = out?;
    if fallback {
        out.warnings.retain(|warning| warning != STROKE_OUTLINE_LOBES);
        out.warnings.push(STROKE_OUTLINE_LOBES.into());
    }
    out.add_warnings(
        rasterize_band_warning(band_fallbacks).into_iter().chain(uncut_strokes_warning(uncut_before)).chain(cut_brush_warning(cut_before)),
    );
    Ok(out)
}

/// `doc` with the Rasterize images that Transform effects move in their places, `None` when it holds
/// none, and the warnings about making those that show in `shown`. The flattener and the writer apply
/// geometry effects to the path that Rasterize makes its image of.
fn moved_images(doc: &Document, shown: &[Rect]) -> Result<(Option<MovedImages>, Vec<String>)> {
    let hidden = super::export::HiddenArtwork::Omitted;
    let make = || super::export::counting_cuts_over(doc, shown, hidden, || MovedImages::of(doc), MovedImages::of);
    let check = |art: &Document| MovedImages::of(art).map(|m| m.doc);
    let refused = vectorcraft_render::refused_placed_expansions();
    let (mut moved, notes) = super::export::with_band_warning_over(doc, doc, shown, hidden, make, |_| None, check);
    vectorcraft_doc::cancel::check()?;
    let mut notes: Vec<String> = notes.into_iter().map(str::to_owned).collect();
    notes.extend(
        super::export::nested_placement_warning_over(refused, doc, shown, hidden, |art| {
            let _ = MovedImages::of(art);
        })
        .map(str::to_owned),
    );
    if let Some(moved) = &mut moved {
        notes.extend(moved.take_reductions(doc, shown, hidden));
    }
    Ok((moved, notes))
}

/// The document that the file's editing data holds: `original`, and with `include_linked` the files that
/// `full`, its copy for output, got back. Missing, relinkable objects stay as they are. With it, a
/// warning for the files that it does not include.
fn editing_document<'a>(original: &'a Document, full: &Document, include_linked: bool) -> (Cow<'a, Document>, Vec<String>) {
    use crate::cmd::place::document::{warn_links_not_included, with_files_of};

    let mut warnings = Vec::new();
    if !include_linked {
        return (Cow::Borrowed(original), warnings);
    }
    let included = with_files_of(original, full);
    warn_links_not_included(&included, &mut warnings);
    (Cow::Owned(included), warnings)
}

/// Prepare the printable art and write the requested EPS files.
fn encode_document_inner(doc: &Document, p: &Value, base: LinkBase<'_>, saving: bool) -> Result<Encoded> {
    let uncut_before = vectorcraft_render::addons::halftone::uncut_strokes();
    let mut set = parse(p)?;
    // EPS flattens over white and keeps no alpha.
    set.flatten.preserve_alpha = false;
    check_artwork_scope(doc, p, saving)?;
    let original = doc;
    let (full, previews) = crate::cmd::place::document::full_documents(doc, base);
    let _reads = full.use_prepared_placed_reads();
    let doc = &*full;
    let (editing, not_included) = editing_document(original, doc, set.include_linked);
    // The pages draw no fill in an open path when Document Setup says so; the editing data keeps it.
    let hidden = doc.with_open_fills_hidden();
    let doc = &*hidden;
    let (pages, opened_clips) = crate::cmd::rasterfx::with_opened_clip_warning(|| pages(doc, &set, saving));
    let (pages, blank) = pages?;
    if pages.is_empty() {
        return Err(bad(C, "the document has no artboard"));
    }
    // The file Save writes alone becomes the document's own, so it carries every artboard.
    let whole = saving && pages.len() == 1;
    // The artboards' background colors, behind the art (the editing data keeps them as colors);
    // a page on the first artboard because no art shows has that artboard's color.
    let fills = pages.iter().filter_map(|(b, ..)| *b).chain(blank.then_some(0));
    let filled = super::export::with_artboard_fills(doc, p, fills).map_err(|e| bad(C, e))?;
    // The page is drawn without template sublayers; the editing data keeps them.
    let art = filled.without_template_sublayers();
    let doc = &*art;
    let regions: Vec<Rect> = pages.iter().map(|(_, region, _)| *region).collect();
    let trim_regions = if pages.iter().any(|(b, _, _)| b.is_some()) { regions.as_slice() } else { &[] };
    // The EPS pages write the objects within 1 pt of their area when the art is not cropped.
    let shown: Vec<_> = if trim_regions.is_empty() || !vectorcraft_render::effects::stroke::trims_inner_lobes() {
        regions.iter().map(|r| r.inflate(1.0, 1.0)).collect()
    } else {
        regions.clone()
    };
    let (moved, moved_notes) = moved_images(doc, &shown)?;
    let placed = moved.as_ref().map_or(doc, |m| &m.doc);
    // The writer composites see-through pixels over white (Level 3 masks fully clear ones out), so
    // over other art they are flattened with it.
    set.flatten.over_white = Some(OverWhite::of(placed, set.eps.level == Level::Three)?);
    set.flatten.ink_images = true;
    set.flatten.process_images = set.eps.level != Level::Three;
    let refused = vectorcraft_render::refused_placed_expansions();
    let expanded = expand_tiles_noting(placed, &set.flatten)?;
    let source = expanded.as_ref().map_or(placed, |expanded| &expanded.doc);
    // Template layers are not written, so transparency in them does not count.
    let written = source.without_template_layers();
    let shows_transparency = written.layers.iter().any(|l| set.flatten.shows_transparency(&written, l));
    let transparent = shows_transparency
        || written.layers.iter().any(|l| set.flatten.draws_see_through_image(l))
        || drawn_art_shows_transparency(&written, &set.flatten, &regions);
    // The flattener prepares the raster effects of all the art; the warnings cover the art over the
    // pages.
    let hidden = super::export::HiddenArtwork::Omitted;
    let flatten = || flatten_source_noting_in(placed, expanded.as_ref(), &set.flatten, &regions);
    let (flat, prepared) = super::export::with_band_warning_over(
        source,
        source,
        &shown,
        hidden,
        || super::export::counting_cuts_over(source, &shown, hidden, flatten, |art| flatten_expanded_noting_in(art, &set.flatten, &regions)),
        |_| transparent.then_some((set.flatten.line_art_ppi.min(set.flatten.gradient_ppi), true)),
        |art| flatten_expanded_noting_in(art, &set.flatten, &regions).ok().and_then(|(flat, _)| flat),
    );
    let (flat, flat_notes) = flat?;
    let placement_warning = super::export::nested_placement_warning_over(refused, placed, &shown, hidden, |art| {
        if let Ok(expanded) = expand_tiles_noting(art, &set.flatten) {
            let _ = flatten_source_noting_in(art, expanded.as_ref(), &set.flatten, &regions);
        }
    });
    // Raster fringes can reach the page. Level 2 also writes otherwise clear pixels as paper.
    let drawn = super::export::trim_export_source(flat.as_ref().unwrap_or(source), trim_regions);
    let mut enc = Encoded { joiner: Some("_"), ..Encoded::default() };
    enc.add_warnings(opened_clips.filter(|_| !blank));
    enc.add_warnings(placement_warning);
    // See-through images over bare paper are not flattened, and neither is art that draws nothing.
    // A pattern fill that is expanded for the images in its tile counts.
    if transparent && flat_notes.flattened_on_pages {
        enc.warnings.push("transparency is flattened into opaque art and images (EPS has none): see the flattener preset".into());
    }
    if flat_notes.gradients {
        enc.warnings.push(GRADIENTS_RASTERIZED.into());
    }
    if flat_notes.spots {
        enc.warnings.push(SPOTS_IN_PROCESS.into());
    }
    enc.warnings.extend(flat_notes.stroke_inks_lost.then(|| SPOTS_TO_PROCESS.to_owned()));
    if flat_notes.shifted {
        enc.warnings.push(MIXES_SHIFTED.into());
    }
    // An image the flattener draws into a raster on the pages is not one the EPS writer checks.
    if flat_notes.undecoded {
        enc.warnings.push(crate::cmd::rasterfx::UNDECODED.into());
    }
    // The file's type is always written as outlines, so only strokes can stay.
    enc.warnings.extend(live_instance_warning(false, flat_notes.live_strokes));
    enc.warnings.extend(flat_notes.lost_inks_warning(Some(&regions)).map(str::to_owned));
    enc.warnings.extend(flat_notes.nested);
    moved.iter().for_each(|m| m.note_losses(doc, &regions, super::export::HiddenArtwork::Omitted, &mut enc.warnings));
    let preview_limit = if saving { SAVE_PREVIEW } else { MAX_PREVIEW };
    let created = vectorcraft_doc::metadata::output_time();
    let mut renderer = vectorcraft_render::Renderer::new();
    let mut thumbnails = vectorcraft_render::Renderer::for_pictures();
    let mut carries_editing = false;
    let mut carries_native = false;
    for (board, region, origin) in pages {
        let saved = native(&editing, if whole { None } else { board }, set.include_linked);
        let native = super::encode::editing_attachment(saved, |warning| enc.add_warnings([warning.as_str()]));
        carries_native |= native.is_some();
        let editable = if set.editable && native.is_some() {
            let options = vectorcraft_eps::AiEditingOptions {
                title: doc.info_title().to_owned(),
                created: doc.metadata.created.or(created),
                effect_pixels: true,
                ..Default::default()
            };
            // Colors are worked out in the document's own spaces, whichever document is in front.
            let spaces = crate::cmd::colormgmt::doc_cms(doc);
            let refused = vectorcraft_render::refused_placed_expansions();
            let editing = cms::with_active(spaces, || vectorcraft_eps::eps_editing_data(&filled.without_edit_modes(), &options, region));
            let (editing, warnings) = editing.map_err(|e| bad(C, e))?;
            enc.add_warnings(crate::cmd::rasterfx::nested_placement_warning(refused));
            for w in warnings {
                if !enc.warnings.contains(&w) {
                    enc.warnings.push(w);
                }
            }
            carries_editing = true;
            Some(editing)
        } else {
            None
        };
        let rect = vectorcraft_eps::preview_rect(region, origin);
        let shown = match set.eps.preview {
            Preview::None => None,
            kind => Some(render(&mut renderer, doc, rect, preview_limit, set.eps.transparent_preview && kind == Preview::TiffColor)?),
        };
        // The thumbnail is made from the preview; only a file without one renders it.
        let thumbnail = match (set.thumbnails, &shown) {
            (false, _) => None,
            (true, Some(img)) => Some(thumbnail_of(img, rect)?),
            (true, None) => Some(straight(&render(&mut thumbnails, doc, rect, THUMBNAIL, false)?)),
        };
        let preview = shown.as_ref().map(straight);
        drop(shown);
        let o = EpsOptions { region, origin, title: doc.info_title().to_owned(), created, native, editing: editable, ..set.eps.clone() };
        let refused = vectorcraft_render::refused_placed_expansions();
        let out = vectorcraft_eps::export(&drawn, &o, preview.as_ref(), thumbnail.as_ref()).map_err(|e| bad(C, e))?;
        enc.add_warnings(crate::cmd::rasterfx::nested_placement_warning(refused));
        enc.files.push((board, out.bytes));
        for w in out.warnings {
            if !enc.warnings.contains(&w) {
                enc.warnings.push(w);
            }
        }
        enc.add_setting_notes(out.setting_notes);
    }
    for warning in crate::cmd::fonts::export_text_warnings(doc, &doc.layers, &regions, super::export::HiddenArtwork::Omitted) {
        if !enc.warnings.contains(&warning) {
            enc.warnings.push(warning);
        }
    }
    enc.add_warnings(moved_notes.iter().map(String::as_str).chain(prepared));
    // The dots are made for the whole document. The editing copy holds all of it; the pages only
    // the art over them. The images that Transform effects move hold their dots already.
    if !carries_editing {
        let halftones = moved.as_ref().map_or(source, |_| doc);
        enc.warnings.extend(super::export::uncut_strokes_warning_over(halftones, &regions, hidden, uncut_before).map(str::to_owned));
    }
    let warnings = if carries_editing {
        previews
    } else {
        crate::cmd::fonts::drawn_preview_warnings(
            &previews,
            doc,
            &[],
            Some(&regions),
            (super::HeldArt::default(), crate::cmd::fonts::EffectImages::RasterEffects),
        )
    };
    enc.warnings.retain(|warning| !warnings.contains(warning));
    enc.warnings.splice(..0, warnings);
    // The file's type is always outlines or pixels, for Save as for Export.
    enc.warnings.extend(crate::cmd::fonts::export_font_warnings(doc, &doc.layers, Some(&shown), super::export::HiddenArtwork::Omitted));
    // Without the native document, the file holds no placed document.
    enc.warnings.extend(not_included.into_iter().filter(|_| carries_native));
    enc.areas = Some(regions);
    Ok(enc)
}

fn export_eps(s: &mut Session, p: &Value) -> Result<Value> {
    let mut q = if p.is_object() { p.clone() } else { json!({}) };
    q["format"] = json!(super::export::own_format("document.exportEps", p, "eps", &[])?);
    super::export::export(s, &q)
}

/// `p` with a saved flattener preset of the session's written out (see [`expanded`]).
pub(super) fn with_flattener<'a>(s: &Session, cmd: &str, p: Cow<'a, Value>) -> Result<Cow<'a, Value>> {
    Ok(match expanded(cmd, &p, &s.prefs.flattener_presets)? {
        Some(q) => Cow::Owned(q),
        None => p,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// EPS Save and Export each report one warning for a brush cut.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn eps_saves_and_exports_report_brush_cuts_once() {
        use super::super::save::{SaveMode, save_job, save_plan};
        use crate::cmd::place::document::{count_brush_cut_on_link_read, with_linked_preview};
        use vectorcraft_brush::STROKE_CUT;

        with_linked_preview(|session| {
            let params = json!({"format": "eps", "useArtboards": true, "previewFormat": "none", "thumbnails": false});
            let plan = save_plan(session, SaveMode::SaveAs, &params).unwrap();
            let job = save_job(session, plan).unwrap();
            let saved = count_brush_cut_on_link_read(|| job.encode()).unwrap();
            assert_eq!(saved.warnings.iter().filter(|w| *w == STROKE_CUT).count(), 1, "save");

            let doc = &session.active().unwrap().doc;
            let exported = count_brush_cut_on_link_read(|| super::super::encode::encode_all(doc, "eps", &params)).unwrap();
            assert_eq!(exported.warnings.iter().filter(|w| *w == STROKE_CUT).count(), 1, "export");
        });
    }

    /// An RGB fill of a CMYK document is separated in that document's own CMYK space, whichever
    /// document is in front while the file is written.
    #[test]
    fn the_editing_copy_of_an_eps_converts_colors_in_the_documents_own_spaces() {
        use vectorcraft_color::Color;
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 180, "height": 120, "colorMode": "cmyk"})).unwrap();
        session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 80, "height": 60})).unwrap();
        session.execute("paint.setFill", &json!({"color": "#2060a0", "keepModel": true})).unwrap();
        let mut doc = Document::clone(&session.active().unwrap().doc);
        doc.color_profiles.cmyk = Some(cms::FOGRA51_CMYK.into());
        let fills = |front: &str| {
            cms::with_active(cms::for_document(None, Some(front)), || {
                let params = json!({"format": "eps", "editableEps": true, "previewFormat": "none", "thumbnails": false});
                let out = encode(&doc, &params, LinkBase::default()).unwrap();
                let read = vectorcraft_eps::import_with(&out.files[0].1, true).unwrap().document;
                let mut fills = vec![];
                read.walk(|n| fills.extend(n.appearance.items.iter().filter(|i| i.is_fill()).filter_map(|i| i.paint().color())));
                fills
            })
        };
        let own = fills(cms::FOGRA51_CMYK);
        assert!(matches!(own.as_slice(), [Color::Cmyk { .. }]), "{own:?}");
        assert_eq!(fills(cms::GENERIC_CMYK), own);
    }

    #[test]
    fn editable_eps_refuses_scoped_exports_before_writing() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 180, "height": 120})).unwrap();
        session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 80, "height": 60})).unwrap();
        let whole = json!({"format": "eps", "editableEps": true, "previewFormat": "none", "thumbnails": false});
        let mut explicit_whole = whole.clone();
        explicit_whole["useArtboards"] = json!(false);
        explicit_whole["artboard"] = json!(0);
        let output = session.execute("document.export", &explicit_whole).unwrap();
        let bytes = vectorcraft_format::base64_decode(output["dataBase64"].as_str().unwrap()).unwrap();
        let (drawing, _) = vectorcraft_eps::sections(&bytes).unwrap();
        assert!(drawing.windows(b"%AI9_PrivateDataBegin".len()).any(|part| part == b"%AI9_PrivateDataBegin"));

        for (command, option, value) in [
            ("document.export", "selectedOnly", json!(true)),
            ("document.export", "useArtboards", json!(true)),
            ("document.export", "artboard", json!(0)),
            ("document.serialize", "range", json!("all")),
            ("document.exportSelection", "editableEps", json!(true)),
        ] {
            let mut params = whole.clone();
            params[option] = value;
            let error = session.execute(command, &params).unwrap_err();
            assert!(error.to_string().contains(EDITABLE_SCOPE), "{command} with {option}: {error}");
        }
        let mut malformed = whole.clone();
        malformed["editableEps"] = json!("yes");
        assert!(session.execute("document.export", &malformed).is_err());
        let mut ordinary = whole.clone();
        ordinary["editableEps"] = json!(false);
        ordinary["useArtboards"] = json!(true);
        assert!(session.execute("document.export", &ordinary).is_ok());
        let screens = json!({"formats": [{"format": "eps", "editableEps": true}]});
        let error = session.execute("document.exportForScreens", &screens).unwrap_err();
        assert!(error.to_string().contains(EDITABLE_SCOPE), "{error}");
        session.execute("artboard.new", &json!({"name": "Second"})).unwrap();
        let error = session.execute("document.export", &whole).unwrap_err();
        assert!(error.to_string().contains(EDITABLE_SCOPE), "{error}");
    }
}
