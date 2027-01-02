//! SVG Options: the SVG settings of `document.export`, `serialize` and `save`, read from the
//! params' top level or from an `svg` object (which wins), and the files an SVG export writes
//! (one per artboard, plus the images it links to). [`read`] reads SVG and SVGZ files.

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

use serde::Deserialize;
use serde_json::{Map, Value};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};
use vectorcraft_svg::ExportOptions;

use super::encode::{ARTBOARD_PARAMS, ArtboardPick, Encoded};
use super::load::{err, importing_drawing, open_svg, restore_or_import};
use super::reader::{Read, Reading, Source, Svg};
use super::{ARTBOARD, ARTBOARDS, FormatOption, RANGE, absolute_path};
use crate::cmd::links::LinkBase;
use crate::cmd::rasterfx::LostImages;

/// Reads an SVG or SVGZ file: its text in order, an SVGZ file unpacked as it is read, then the native
/// document it carries, or the art it draws.
pub(super) fn read(source: Source<'_>, reading: &Reading<'_>) -> crate::Result<Read> {
    let opts = reading.options;
    let text = vectorcraft_svg::read_text(source).map_err(|e| match e {
        vectorcraft_svg::ReadError::Source(e) => e.into(),
        vectorcraft_svg::ReadError::Svg(e) => err(e),
    })?;
    // Nothing is read of the file after this, and a native document installs its color profiles.
    source.finish()?;
    let editing = vectorcraft_svg::editing(&text);
    let size_in_points = editing.as_ref().is_some_and(|e| e.size_in_points);
    let physical_size = editing.as_ref().is_some_and(|e| e.physical_size);
    let editing = editing.map(|e| (e.intact, move || vectorcraft_format::base64_decode(&e.data)));
    // Relative links are found in the SVG's folder (when it has a path, or its name is one).
    let file = opts.path.as_deref().map(absolute_path);
    let folder = std::path::Path::new(file.as_deref().unwrap_or(reading.name))
        .parent()
        .map(|f| f.to_string_lossy())
        .filter(|f| !f.is_empty())
        .map(|f| absolute_path(&f));
    let mut inks = None;
    let mut placeholders = vec![];
    let (mut doc, warnings, restored) = restore_or_import(editing, || {
        let open = || open_svg(&text, folder.as_deref(), file.as_deref(), opts.svg_sizing);
        let read = importing_drawing(&mut inks, reading.through, open)?;
        placeholders = read.placeholders;
        Ok((read.document, read.warnings))
    })?;
    // A point-sized root also establishes provenance for older embedded documents.
    // Responsive roots have no size, so retain the provenance the document carries.
    doc.svg_size_in_points |= size_in_points;
    Ok(Read { restored, inks, svg: Svg { physical_size, placeholders }, ..Read::of(doc, warnings) })
}

/// The options `document.formats` lists for SVG (the defaults are [`ExportOptions::default`]'s).
pub const OPTIONS: &[FormatOption] = &[
    ARTBOARD,
    ARTBOARDS,
    RANGE,
    FormatOption {
        name: "useArtboards",
        ty: "boolean",
        default: "true",
        description: "false: one SVG of the bounds of all art, its brush art and effects included, instead of artboards (several artboards write one file each; a named artboard's file holds only the art over it)",
    },
    FormatOption {
        name: "styling",
        ty: "string",
        default: "\"presentation\"",
        description: "presentation (attributes) | style (style attributes) | entities (style attributes as DOCTYPE entities) | css (internal <style> classes, with the fill, stroke, opacity and display also as attributes)",
    },
    FormatOption {
        name: "outlineText",
        ty: "boolean",
        default: "false",
        description: "Fonts: text as glyph outlines (viewable without the fonts) instead of <text>; default: Document Setup → Type → Export (Preserve Text Appearance: true)",
    },
    FormatOption {
        name: "images",
        ty: "string",
        default: "\"embed\"",
        description: "embed (data: URIs) | link (images and warped pieces keep their source files when they reuse the original pixels. SVG writes embedded or generated image data next to the SVG or returns it as `linked`).",
    },
    FormatOption {
        name: "objectIds",
        ty: "string",
        default: "\"layerNames\"",
        description: "layerNames (readable ids from names) | minimal (only referenced ids) | unique (content-hashed prefix on every id and class)",
    },
    FormatOption {
        name: "decimals",
        ty: "integer",
        default: "3",
        description: "coordinate precision, 1–7 decimal places; positive root width/height and viewBox size stay positive",
    },
    FormatOption { name: "minify", ty: "boolean", default: "false", description: "no XML declaration, indentation or line breaks" },
    FormatOption { name: "responsive", ty: "boolean", default: "false", description: "no width/height: the SVG scales to its container" },
    FormatOption {
        name: "units",
        ty: "string",
        default: "null",
        description: "override the document unit for width and height: document (follow the document unit; a document in points writes bare numbers unless it was opened from an SVG sized in pt; Preserve Editing also infers this from a pt root and retains it for responsive SVGs) | px (bare numbers, one per point) | pt | mm | cm | in; omit to follow the document on export or use the save default, not null (the viewBox stays in points; not with responsive)",
    },
    FormatOption {
        name: "preserveEditing",
        ty: "boolean",
        default: "false",
        description: "embed the native document in <metadata> so VectorCraft reopens the SVG with nothing lost; plain-art import restores units and retained ruler guides when edits outside metadata make the native document stale or it cannot be read, an angled guide at its angle with the root transform applied to its line; pixel documents with no retained guides omit settings when the root reopens in pixels; one artboard omits other artboards' guides, and all-art output restores artboard guides as canvas guides for multiple artboards",
    },
    FormatOption {
        name: "metadata",
        ty: "boolean",
        default: "false",
        description: "write <metadata> with the title, format and File Info (Dublin Core)",
    },
    FormatOption {
        name: "fewerTspans",
        ty: "boolean",
        default: "false",
        description: "type: one positioned <tspan> per line instead of one per style run, tab and justified word (smaller; viewers space the line themselves)",
    },
    FormatOption {
        name: "hiddenLayers",
        ty: "boolean",
        default: "false",
        description: "keep hidden layers and objects, not displayed (display=\"none\"); document.save sets it unless given",
    },
    FormatOption {
        name: "encoding",
        ty: "string",
        default: "\"utf8\"",
        description: "utf8 | utf16 (big-endian, with a byte order mark) | latin1 (ISO 8859-1; other characters as &#x…; references)",
    },
    FormatOption {
        name: "profile",
        ty: "string",
        default: "\"svg11\"",
        description: "svg11 (SVG 1.1) | tiny12 (SVG Tiny 1.2, simplified: presentation attributes only; no filters, masks, symbols, blend modes or embedded fonts)",
    },
    FormatOption {
        name: "embedFonts",
        ty: "boolean",
        default: "false",
        description: "embed the fonts type uses as @font-face, subset to the characters used (whole when the font's licence forbids subsetting or the type has the vowel, tone or joining marks of a script written from left to right, such as Thai or an Indic script, the joined letters of Mongolian or Phags-pa, an accent on a letter the font has no composed form for, or an old Korean syllable in jamo, which a subset can't set, left out with a warning when it forbids embedding, or when a font used from a document's own Fonts folder can only be embedded whole and its file is outside the automation read roots); type in a font only the document carries is written as outlines, with a warning, when this is false or the font can't be embedded with every glyph the type uses; right-to-left or mixed-direction type that needs the kerning, ligatures or joined, mirrored or placed glyphs a subset leaves out, or that uses a font that is left out, is written as outlines, with a warning, when this is true",
    },
    FormatOption {
        name: "variableData",
        ty: "boolean",
        default: "false",
        description: "Include Variable Data: write the text variables, the data sets and the type object each text variable is bound to as a variable library (variableSets) that document.open and variable.loadLibrary read back; variables of other kinds, and what is past the limits variable.loadLibrary reads (256 text variables, 1,000 data sets, 8 MiB), are left out with a warning",
    },
    FormatOption {
        name: "svg",
        ty: "object",
        default: "null",
        description: "these options as one object, e.g. {styling: \"css\", decimals: 2}; it wins over top-level keys and rejects unknown ones",
    },
];

/// Picks the artboards of an SVG export (beside [`ArtboardPick`]).
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Boards {
    #[serde(flatten)]
    pick: ArtboardPick,
    use_artboards: Option<bool>,
}

/// The SVG options in `p`: its top-level option keys overlaid with its `svg` object. Empty when
/// `p` names none.
pub fn options_map(p: &Value) -> Result<Map<String, Value>, String> {
    let mut m = Map::new();
    let Some(o) = p.as_object() else { return Ok(m) };
    for opt in OPTIONS.iter().filter(|opt| opt.name != "svg") {
        if let Some(v) = o.get(opt.name).filter(|v| opt.name == "units" || !v.is_null()) {
            m.insert(opt.name.into(), v.clone());
        }
    }
    match o.get("svg") {
        None | Some(Value::Null) => {}
        Some(Value::Object(svg)) => m.extend(svg.clone()),
        Some(_) => {
            return Err("`svg` must be an object of SVG options (see document.formats)".into());
        }
    }
    Ok(m)
}

/// The writer options and the artboards (`None`: the art bounds) an SVG export of `doc` covers,
/// and whether `p` named those artboards (else the first stands for the whole document, as Save
/// writes it).
pub(super) fn plan(doc: &Document, p: &Value) -> Result<(ExportOptions, Vec<Option<usize>>, bool), String> {
    let mut m = options_map(p)?;
    // Fonts: unless chosen, Document Setup → Type → Export decides (appearance = outlines).
    if !m.contains_key("outlineText") && doc.setup.export_text == vectorcraft_doc::ExportText::Appearance {
        m.insert("outlineText".into(), Value::Bool(true));
    }
    let picks: Map<String, Value> = ARTBOARD_PARAMS.iter().chain(["useArtboards"].iter()).filter_map(|k| m.remove_entry(*k)).collect();
    let boards = Boards::deserialize(Value::Object(picks)).map_err(|e| format!("SVG options: {e}"))?;
    let mut opts = ExportOptions::deserialize(Value::Object(m)).map_err(|e| format!("SVG options: {e}"))?;
    opts.may_embed_whole = Some(vectorcraft_svg::WholeFontCheck(crate::cmd::fontfiles::may_copy));
    opts.check().map_err(|e| format!("SVG options: {e}"))?;
    let n = doc.artboards.len();
    if n == 0 || boards.use_artboards == Some(false) {
        return Ok((opts, vec![None], false));
    }
    let named = boards.pick.resolve(n)?;
    let chosen = named.is_some();
    Ok((opts, named.unwrap_or_else(|| vec![0]).into_iter().map(Some).collect(), chosen))
}

/// The art the SVG files of `doc` with options `p` draw, as [`encode`] picks it: with chosen
/// artboards, the art over each one; else all of `doc`. `None` when the options don't read.
pub(super) fn drawn<'a>(doc: &'a Document, p: &Value) -> Option<Vec<Cow<'a, Document>>> {
    let (_, boards, chosen) = plan(doc, p).ok()?;
    if !chosen {
        return Some(vec![Cow::Borrowed(doc)]);
    }
    let mut renderer = vectorcraft_render::Renderer::new();
    let rects: Vec<_> = boards.iter().flatten().filter_map(|b| doc.artboards.get(*b)).map(|a| a.rect).collect();
    Some(rects.into_iter().map(|r| Cow::Owned(super::export::art_over(doc, r, &mut renderer))).collect())
}

/// What a save of `doc` as SVG (format `label`) with options `p` loses of several artboards: the
/// file is one artboard and reopens as one, unless it carries the native document (Preserve
/// Editing Capabilities).
pub(crate) fn lost_artboards_warning(doc: &Document, p: &Value, label: &str) -> Option<String> {
    let n = doc.artboards.len();
    (n > 1 && !preserves_editing(doc, p)).then(|| {
        format!("{label} keeps 1 of the document's {n} artboards: the file reopens with one. Turn on Preserve Editing Capabilities to keep them all.")
    })
}

/// Whether a save of `doc` as SVG with options `p` (flat or nested in `svg`) embeds the native
/// document (Preserve Editing Capabilities), which keeps every artboard.
pub(crate) fn preserves_editing(doc: &Document, p: &Value) -> bool {
    plan(doc, p).is_ok_and(|(opts, ..)| opts.preserve_editing)
}

/// The native document Preserve Editing embeds: `doc`, without an Export for Screens `folder`
/// outside the read roots of the request being served (the open document keeps it).
fn native_attachment(doc: &Document) -> super::native::SavedAttachment {
    let doc = super::access::for_native_file(doc, false);
    super::native::save_attachment(&doc, &vectorcraft_format::SaveOptions { version: vectorcraft_format::version_for(&doc), ..Default::default() })
}

/// The page of an SVG of `doc` without an artboard: what its visible art draws, brush art and
/// effects included ([`super::export_art_bounds`]), and with `hidden` the hidden art the file keeps,
/// measured as if it were shown. The hidden members of compound shapes and Pathfinder effects do not
/// count: the file holds the results, which are made without them. Type is measured in the
/// document's own composite fonts, as the writer draws it. `None` when there is no such art.
pub(crate) fn art_page_bounds(doc: &Document, hidden: bool) -> Option<craft_geom::Rect> {
    let _lent = vectorcraft_text::FontDb::global().lend_composite_fonts(&doc.composite_fonts);
    let page = super::export_art_bounds(doc, "svg");
    let is_hidden = |n: &Node| !n.visible;
    if !hidden || !doc.any_node(is_hidden) {
        return page;
    }
    let mut shown = doc.clone();
    let mut clips = HashSet::new();
    shown.edit_nodes_where(crate::cmd::pathops::cuts_members, |n| drop_hidden_members(n, &mut clips));
    shown.edit_nodes_where(|n| is_hidden(n) && !clips.contains(&n.id), |n| n.visible = true);
    craft_geom::union_opt(page, super::export_art_bounds(&shown, "svg"))
}

/// Takes the hidden members out of `n` and of the groups and sublayers in it. A clipping group or
/// layer keeps a hidden clipping path, wherever it lies, so that no other member clips in its place.
/// The ids of those clipping paths go to `clips`: they stay hidden, as the operation leaves them out.
fn drop_hidden_members(n: &mut Node, clips: &mut HashSet<NodeId>) {
    let clip_path = n.clipping_path().map(|c| c.id);
    let Some(children) = n.children_mut() else { return };
    children.retain(|c| {
        let clips_others = clip_path == Some(c.id);
        if clips_others && !c.visible {
            clips.insert(c.id);
        }
        clips_others || c.visible
    });
    for c in children.iter_mut().filter(|c| matches!(c.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })) {
        drop_hidden_members(Arc::make_mut(c), clips);
    }
}

/// `doc` with its live geometry effects applied and the instances of symbols that hold such effects
/// replaced by their art, as the writer applies and replaces them with `opts`.
fn baked_as_written(doc: &Document, opts: &ExportOptions) -> Document {
    use vectorcraft_render::effects::{self, stroke::without_lobe_fallback};

    let hidden = opts.hidden_layers;
    let masks = opts.profile != vectorcraft_svg::Profile::Tiny12;
    let layers = effects::WrittenLayers { hidden, non_printing: true, hidden_objects: hidden, masks, tiles: true };
    let scoped = vectorcraft_brush::with_placed_brushes(doc);
    without_lobe_fallback(|| effects::bake_document_placing_symbols(&scoped, true, layers)).unwrap_or_else(|| scoped.into_owned())
}

/// Encode `doc` as SVG (or gzipped, SVGZ): one file per chosen artboard, with the images they
/// link to and the writer's warnings. A deeply nested document gets the room that its recursion needs
/// ([`crate::cmd::rasterfx::on_deep_stack_for_svg`]).
pub(super) fn encode(doc: &Document, p: &Value, compressed: bool, base: LinkBase<'_>) -> Result<Encoded, String> {
    use vectorcraft_render::effects::stroke::{trims_inner_lobes, with_raster_lobe_fallbacks};

    let encode = |base: LinkBase<'_>| {
        let encode = || encode_flattening(doc, p, compressed, base, crate::cmd::rasterfx::flatten_pixel_effects_for);
        if trims_inner_lobes() { with_raster_lobe_fallbacks(encode) } else { encode() }
    };
    // The search for alternate paths of a placed document stays on the thread that started it.
    if base.alternate.is_some() {
        return encode(base);
    }
    let LinkBase { doc: file, relative, .. } = base;
    crate::cmd::rasterfx::on_deep_stack_for_svg(doc, || encode(LinkBase { doc: file, relative, alternate: None }))
}

/// What an SVG export has settled and read of a document before it writes the files.
#[derive(Default)]
struct Preparation {
    opts: ExportOptions,
    /// The artboards to write, and whether the export names them ([`plan`]).
    boards: Vec<Option<usize>>,
    chosen: bool,
    /// The native document that Preserve Editing embeds.
    native: Option<super::native::SavedAttachment>,
    /// The warnings of the linked and placed files, and the checks of the links that the files hold.
    warnings: Vec<String>,
    checks: super::super::links::SvgLinkChecks,
    /// The strokes counted by [`vectorcraft_render::addons::halftone::uncut_strokes`] before the export.
    uncut_before: u64,
}

/// Encode SVG files with prepared raster effects and warnings for the artwork they contain. The whole encode runs on
/// a deep thread where `doc` needs one, and is refused before anything is written where none can be started. The files
/// are written where their recursion has room, which the art of the placed files counts toward.
fn encode_flattening(
    doc: &Document,
    p: &Value,
    compressed: bool,
    base: LinkBase<'_>,
    flatten: impl Fn(&Document, bool) -> (Option<Document>, LostImages, crate::cmd::rasterfx::BlendLosses) + Sync,
) -> Result<Encoded, String> {
    crate::cmd::rasterfx::on_deep_stack_refusing(doc, || encode_flattening_here(doc, p, compressed, base, &flatten))?
}

/// [`encode_flattening`] on the thread that runs it.
fn encode_flattening_here<F>(doc: &Document, p: &Value, compressed: bool, base: LinkBase<'_>, flatten: &F) -> Result<Encoded, String>
where
    F: Fn(&Document, bool) -> (Option<Document>, LostImages, crate::cmd::rasterfx::BlendLosses) + Sync,
{
    let uncut_before = vectorcraft_render::addons::halftone::uncut_strokes();
    let (opts, boards, chosen) = plan(doc, p)?;
    // Preserve editing embeds the native document (once, shared by every file).
    let native = opts.preserve_editing.then(|| native_attachment(doc));
    // Draw linked files as vectors when available, or their previews with a warning. Keep
    // that preparation out of the native attachment so missing links remain relinkable.
    let checks = super::super::links::SvgLinkChecks::default();
    let (full, warnings) = if opts.images == vectorcraft_svg::ImageMode::Link {
        crate::cmd::place::document::full_documents_for_svg_links(doc, base, &checks)
    } else {
        crate::cmd::place::document::full_documents(doc, base)
    };
    let prepared = Mutex::new(Preparation { opts, boards, chosen, native, warnings, checks, uncut_before });
    crate::cmd::rasterfx::on_deep_stack_for_svg_with_files(&full, || {
        // The work runs once, so it takes what was prepared.
        let prepared = std::mem::take(&mut *prepared.lock().unwrap_or_else(PoisonError::into_inner));
        write_prepared(&full, prepared, p, compressed, flatten)
    })
}

/// The files of [`encode_flattening`] for `full`, the document with its linked and placed files read.
fn write_prepared(
    full: &Document,
    prepared: Preparation,
    p: &Value,
    compressed: bool,
    flatten: impl Fn(&Document, bool) -> (Option<Document>, LostImages, crate::cmd::rasterfx::BlendLosses),
) -> Result<Encoded, String> {
    let Preparation { mut opts, boards, chosen, native, mut warnings, checks, uncut_before } = prepared;
    let links = opts.images == vectorcraft_svg::ImageMode::Link;
    let _reads = full.use_prepared_placed_reads();
    // The artboards' background colors, behind the art (the editing data keeps them as colors).
    let filled = super::export::with_artboard_fills(full, p, boards.iter().flatten().copied())?;
    let art = filled.without_template_sublayers();
    // The art draws no fill in an open path when Document Setup says so; the editing data keeps it.
    let art = art.with_open_fills_hidden();
    let doc = &*art;
    // A chosen artboard's file holds the art over it; otherwise the file holds all of it.
    let regions: Option<Vec<craft_geom::Rect>> =
        chosen.then(|| boards.iter().flatten().filter_map(|b| doc.artboards.get(*b)).map(|a| a.rect).collect());
    let hidden = if opts.hidden_layers { super::export::HiddenArtwork::Included } else { super::export::HiddenArtwork::Omitted };
    let _written = crate::cmd::rasterfx::WrittenHidden::enter(hidden);
    let held = super::HeldArt { masks: opts.profile != vectorcraft_svg::Profile::Tiny12, ..super::HeldArt::with_hidden(hidden) };
    // Linked images written as links are checked where they are written.
    if !links && !warnings.is_empty() {
        let over = regions.as_deref().map(|regions| super::export::art_over_any(doc, regions));
        let written = over.as_ref().unwrap_or(doc);
        warnings = crate::cmd::fonts::drawn_preview_warnings(&warnings, written, &[], None, (held, crate::cmd::fonts::EffectImages::SvgTiny));
    }
    // Inspect the original text that the file holds before effects are flattened. Some SVG export
    // paths turn type into pixels, bypassing the lower-level text writer's omission warning.
    let text_warnings = crate::cmd::fonts::export_text_warnings_in(doc, &doc.layers, regions.as_deref(), hidden);
    use crate::cmd::rasterfx::{BLENDS_LOST, contour_counts, contour_warnings, cut_brush_warning, rasterize_band_warning};
    use vectorcraft_render::effects::stroke::{STROKE_OUTLINE_LOBES, note_lobe_fallback, with_lobe_fallback, without_lobe_fallback};
    use vectorcraft_render::{rasterize_band_fallbacks, without_rasterize_band_fallbacks};

    // Render effects SVG cannot represent faithfully, including source-model Darkness shadows.
    let filters = opts.profile != vectorcraft_svg::Profile::Tiny12;
    let flatten = |source: &Document| {
        if links {
            crate::cmd::rasterfx::flatten_svg_link_effects(source, filters)
        } else {
            let (flat, lost, blends_lost) = flatten(source, filters);
            (flat, None, lost, blends_lost)
        }
    };
    // Preparation can report a fallback anywhere in the document. Keep its counts local
    // and check its warnings against the source art that the SVG writes.
    let prepare = |source: &Document| {
        without_rasterize_band_fallbacks(|| {
            let before = rasterize_band_fallbacks();
            let cut_before = vectorcraft_brush::strokes_cut();
            let (prepared, outline) = with_lobe_fallback(|| flatten(source));
            let cut = cut_brush_warning(cut_before);
            if cut.is_some() {
                vectorcraft_brush::restore_strokes_cut(cut_before);
            }
            (prepared, outline, rasterize_band_warning(before), cut)
        })
    };
    let contours = contour_counts();
    let ((flat, previews, lost, blends_lost), outline, band, cut) = without_lobe_fallback(|| prepare(doc));
    let drew_contours = contour_warnings(contours).next().is_some();
    let native = native.and_then(|saved| super::encode::editing_attachment(saved, |warning| warnings.push(warning)));
    opts.preserve_editing = native.is_some();
    let mut enc = Encoded { warnings, ..Encoded::default() };
    if outline || cut.is_some() {
        let regions = regions.as_deref().unwrap_or_default();
        let (written_outline, written_cut) = without_lobe_fallback(|| {
            let artwork = warning_art(doc, regions, &opts);
            let (_, written_outline, _, written_cut) = prepare(&artwork);
            let padding_reports = |reports: fn(bool, Option<&'static str>) -> bool| {
                !regions.is_empty()
                    && padding_sources_report_warning(doc, regions, &opts, |source| {
                        let ((prepared, ..), outline, _, cut) = prepare(source);
                        reports(outline, cut)
                            && super::export::art_over_any(prepared.as_ref().unwrap_or(source), regions)
                                .layers
                                .iter()
                                .any(|layer| holds_artwork(layer))
                    })
            };
            (
                outline && (written_outline || padding_reports(|outline, _| outline)),
                cut.filter(|_| written_cut.is_some() || padding_reports(|_, cut| cut.is_some())),
            )
        });
        if written_outline {
            note_lobe_fallback();
            enc.warnings.push(STROKE_OUTLINE_LOBES.into());
        }
        enc.add_warnings(written_cut);
    }
    if band.is_some() {
        let regions = regions.as_deref().unwrap_or_default();
        // The SVG writes the art over its artboards, and only the symbols and patterns that art
        // uses: the warning covers the images made for them.
        let written_band = super::export::band_fallback_over(doc, regions, regions, hidden, Some(doc), |artwork| flatten(artwork).0);
        enc.warnings.extend(band.filter(|_| written_band).map(str::to_owned));
    }
    if drew_contours {
        let regions = regions.as_deref().unwrap_or_default();
        enc.add_warnings(super::export::contour_warnings_over(doc, regions, hidden, |artwork| flatten(artwork).0));
    }
    // Outlines and fonts embedded in SVG 1.1 use the fallback font. Check the source while it still
    // contains type that the raster preparation turns into images. A chosen artboard's file shows
    // only the type of the art over it: an image that reaches the artboard with nothing but its
    // padding shows none. Without those options only type the writer can't keep as text uses the
    // fallback font, so the check waits for the files.
    let font_warnings = |kept: &crate::cmd::fonts::KeptType<'_>| {
        let over = regions.as_deref().map(|regions| super::export::art_over_any(doc, regions));
        let kept = (!(opts.outline_text || (opts.embed_fonts && filters))).then_some(kept);
        crate::cmd::fonts::svg_font_warnings(doc, &over.as_ref().unwrap_or(doc).layers, hidden, !filters, kept)
    };
    let mut written_type = vectorcraft_svg::WrittenType::default();
    let source = doc;
    let doc = flat.as_ref().unwrap_or(source);
    // One renderer measures the art over every artboard: each 3D solid is built once.
    let mut renderer = vectorcraft_render::Renderer::new();
    let written_blend_loss = std::cell::Cell::new(false);
    let observe = |source: &Document, key: &str, image: vectorcraft_svg::ImageSource<'_>| match image {
        vectorcraft_svg::ImageSource::External { link, blob: Some(blob) } if links => checks.href_written(blob, link),
        vectorcraft_svg::ImageSource::External { .. } => {}
        vectorcraft_svg::ImageSource::Pixels(blob) => {
            if blends_lost.get(key).is_some_and(|bytes| Arc::ptr_eq(bytes, &blob.bytes)) {
                written_blend_loss.set(true);
            }
            if let Some(previews) = &previews {
                previews.image_written(source, key, blob);
            }
        }
    };
    let verified = |link: &vectorcraft_doc::LinkInfo| checks.verified(link);
    let observer = (links || !blends_lost.is_empty()).then_some(&observe as &vectorcraft_svg::ImageSourceObserver<'_>);
    // SVG Tiny leaves out the raster effects that are not images by now, so its page has no room for them.
    let unfiltered = (!filters && boards.contains(&None)).then(|| {
        let mut d = doc.clone();
        d.edit_nodes_where(|n| !crate::cmd::rasterfx::raster_fx(n).is_empty(), |n| crate::cmd::rasterfx::strip_raster(n, false));
        d
    });
    let measured = unfiltered.as_ref().unwrap_or(doc);
    for artboard in boards {
        // A chosen artboard's file holds the art over it (#550) and is named after it (#3544).
        let over = artboard.filter(|_| chosen).and_then(|b| doc.artboards.get(b)).map(|a| super::export::art_over(doc, a.rect, &mut renderer));
        let art_bounds = if artboard.is_none() { without_lobe_fallback(|| art_page_bounds(measured, opts.hidden_layers)) } else { None };
        let file = ExportOptions { artboard, art_bounds, artboard_title: chosen, ..opts.clone() };
        let cut_before = vectorcraft_brush::strokes_cut();
        let mut out =
            vectorcraft_svg::export_full_with_image_checks(over.as_ref().unwrap_or(doc), &file, native.as_deref(), observer, Some(&verified));
        let bytes = out.take_bytes();
        for l in out.linked {
            if !enc.linked.iter().any(|e| e.name == l.name) {
                enc.linked.push(l);
            }
        }
        for w in out.warnings {
            if !enc.warnings.contains(&w) {
                enc.warnings.push(w);
            }
        }
        enc.add_warnings(cut_brush_warning(cut_before));
        enc.add_setting_notes(out.setting_notes);
        written_type.add(out.written_type);
        enc.files.push((artboard, if compressed { vectorcraft_svg::compress_bytes(&bytes) } else { bytes }));
    }
    // The writer finds only the finished pixels of the raster effects made into images.
    lost.note_over(source, regions.as_deref(), hidden, !filters, &mut enc.warnings);
    lost.note_unturned(source, regions.as_deref(), hidden, !filters, &mut enc.warnings);
    lost.note_resolution_over(source, doc, regions.as_deref(), hidden, !filters, &mut enc.warnings);
    checks.warn(&mut enc.warnings);
    if let Some(previews) = previews {
        let over = regions.as_deref().map(|regions| super::export::art_over_any(doc, regions));
        let (past_limits, without_file) = crate::cmd::fonts::placed_left_out(over.as_ref().unwrap_or(doc), held);
        previews.left_out(past_limits, without_file);
        previews.warn(&mut enc.warnings);
    }
    if written_blend_loss.get() {
        enc.warnings.push(BLENDS_LOST.into());
    }
    let art = || Cow::Owned(baked_as_written(doc, &opts));
    enc.warnings.extend(font_warnings(&crate::cmd::fonts::KeptType { written: &written_type, art: &art, sources: &Default::default() }));
    for warning in text_warnings {
        if !enc.warnings.contains(&warning) {
            enc.warnings.push(warning);
        }
    }
    let uncut = written_strokes_warning(source, regions.as_deref().unwrap_or_default(), &opts, uncut_before);
    enc.warnings.extend(uncut.map(str::to_owned));
    let members = member_effects_warning(doc, regions.as_deref().unwrap_or_default(), &opts, &lost.members_left);
    enc.warnings.extend(members.map(str::to_owned));
    enc.areas = regions;
    enc.held = held;
    Ok(enc)
}

/// The warning for raster effects that prepared `doc` still has on the members of live objects, or that
/// the objects of `left` have or lost ([`LostImages::members_left`]), in the art over `regions` that an SVG
/// with options `opts` writes ([`warning_art`]). An empty region list means the whole document.
fn member_effects_warning(
    doc: &Document,
    regions: &[craft_geom::Rect],
    opts: &ExportOptions,
    left: &crate::cmd::rasterfx::MembersLeft,
) -> Option<&'static str> {
    use crate::cmd::rasterfx::{MEMBER_EFFECTS_LOST, holds_member_effects};
    use vectorcraft_render::effects::stroke::without_lobe_fallback;

    let filters = opts.profile != vectorcraft_svg::Profile::Tiny12;
    // Checked first: the written art is a copy.
    if !holds_member_effects(doc, filters, left) {
        return None;
    }
    // Finding the art over the regions draws again, which reports nothing of its own.
    let written = without_lobe_fallback(|| vectorcraft_render::without_rasterize_band_fallbacks(|| warning_art(doc, regions, opts)));
    holds_member_effects(&written, filters, left).then_some(MEMBER_EFFECTS_LOST)
}

/// An SVG warns about the Rasterize effect of a live object's members that it leaves out, when the
/// live object is in the art of the chosen artboard.
#[cfg(test)]
#[test]
fn svg_warns_of_member_effects_only_when_it_writes_their_object() {
    use crate::cmd::rasterfx::MEMBER_EFFECTS_LOST;
    use craft_geom::{Affine, Rect, shapes};
    use serde_json::json;
    use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec, Symbol};
    use vectorcraft_render::effects::new_effect;

    let mut base = Document::new(100.0, 100.0);
    base.raster_effects_ppi = 72.0;
    let mut second = base.artboards[0].clone();
    second.id += 1;
    second.rect = Rect::new(700.0, 0.0, 800.0, 100.0);
    base.artboards.push(second);
    let mut appearance = Appearance::default_art();
    appearance.effects.push(new_effect("rasterize", &json!({})).unwrap());

    // Preparation keeps a blend spaced by distance live in a symbol.
    for (spacing, kept) in [(BlendSpacing::Steps(1), false), (BlendSpacing::Distance(10.0), true)] {
        let mut doc = base.clone();
        let mut key = |x: f64| Arc::new(Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(x, 20.0, x + 20.0, 40.0)), appearance.clone()));
        let children = vec![key(710.0), key(760.0)];
        let blend = NodeKind::Blend { children, spec: Box::new(BlendSpec { spacing, ..Default::default() }) };
        let art = Arc::new(Node::new(doc.alloc_id(), blend));
        doc.symbols.push(Symbol { name: "Blend".into(), art, dynamic: false });
        let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Blend".into(), xf: Affine::IDENTITY });
        doc.insert(Some(doc.layers[0].id), 0, instance).unwrap();
        for profile in ["svg11", "tiny12"] {
            for artboard in [0, 1] {
                let out = encode(&doc, &json!({"profile": profile, "artboard": artboard}), false, LinkBase::default()).unwrap();
                let warned = out.warnings.iter().any(|w| w == MEMBER_EFFECTS_LOST);
                assert_eq!(warned, kept && artboard == 1, "kept {kept}, {profile}, artboard {artboard}: {:?}", out.warnings);
            }
        }
    }
}

/// The warning is for effects that show: a repeat with more images than one export makes gives it, in an
/// opacity mask only in a file with masks. A hidden key whose Rasterize effect no step takes gives none.
#[cfg(test)]
#[test]
fn svg_warns_of_member_effects_past_the_image_limit_and_in_masks() {
    use crate::cmd::rasterfx::MEMBER_EFFECTS_LOST;
    use craft_geom::{Rect, shapes};
    use serde_json::json;
    use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec, OpacityMask, RepeatKind, RepeatSpec};
    use vectorcraft_render::effects::{MAX_IMAGE_DRAWS, new_effect};

    for (what, warned) in [("a hidden key", [false, false]), ("a repeat", [true, true]), ("a repeat in a mask", [true, false])] {
        let mut doc = Document::new(100.0, 100.0);
        doc.raster_effects_ppi = 72.0;
        let mut rasterized = Appearance::default_art();
        rasterized.effects.push(new_effect("rasterize", &json!({})).unwrap());
        let mut square = |x: f64, size: f64, look: &Appearance| {
            Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(x, 20.0, x + size, 20.0 + size)), look.clone())
        };
        let object = if what == "a hidden key" {
            let mut hidden = square(10.0, 20.0, &rasterized);
            hidden.visible = false;
            let children = vec![Arc::new(hidden), Arc::new(square(60.0, 20.0, &Appearance::default_art()))];
            let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
            Node::new(doc.alloc_id(), NodeKind::Blend { children, spec })
        } else {
            let mut spec = RepeatSpec::grid(vec![Arc::new(square(10.0, 1.0, &rasterized))], 0.0, 0.0);
            let backdrop = square(0.0, 80.0, &Appearance::default_art());
            if let RepeatKind::Grid { rows, cols, .. } = &mut spec.kind {
                let side = MAX_IMAGE_DRAWS.isqrt() as u32 + 1;
                (*rows, *cols) = (side, side);
            }
            let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(spec));
            if what == "a repeat" { repeat } else { backdrop.with_mask(Some(Box::new(OpacityMask::new(repeat, true)))) }
        };
        doc.insert(Some(doc.layers[0].id), 0, object).unwrap();
        let found = ["svg11", "tiny12"].map(|profile| {
            let out = encode(&doc, &json!({"profile": profile}), false, LinkBase::default()).unwrap();
            out.warnings.iter().any(|w| w == MEMBER_EFFECTS_LOST)
        });
        assert_eq!(found, warned, "{what}");
    }
}

/// The warning for white strokes left in halftone dots since the count was `before`, in the art of
/// `doc` over `regions` that an SVG with options `opts` writes ([`warning_art`]). Preparing the
/// effects makes the dots of the whole document: other artboards, hidden objects and unused symbols
/// too. An empty region list means the whole document. SVG Tiny 1.2 has no masks, but the images and
/// halftones that preparation makes hold the masked art inside their objects.
fn written_strokes_warning(doc: &Document, regions: &[craft_geom::Rect], opts: &ExportOptions, before: u64) -> Option<&'static str> {
    use vectorcraft_render::effects::stroke::without_lobe_fallback;

    crate::cmd::rasterfx::uncut_strokes_warning(before)?;
    let written = |over: &Document| {
        if opts.profile == vectorcraft_svg::Profile::Tiny12 {
            art_written_as(over, |art| crate::cmd::links::svg_tiny_source_art(art, opts.hidden_layers))
        } else {
            warning_art(over, &[], opts)
        }
    };
    // Placed files are drawn again to look at their art, which reports nothing of its own.
    let artwork =
        without_lobe_fallback(|| vectorcraft_render::without_rasterize_band_fallbacks(|| written(&super::export::raster_art_over_any(doc, regions))));
    // The hidden objects still in that art are the ones the file keeps.
    super::export::uncut_strokes_warning_over(&artwork, &[], super::export::HiddenArtwork::Included, before)
}

#[cfg(test)]
#[test]
fn svg_warns_once_when_rasterize_loses_a_fills_shadow_blend() {
    use craft_geom::{Rect, shapes};
    use serde_json::json;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::Appearance;
    use vectorcraft_render::effects::new_effect;

    let mut doc = Document::new(160.0, 100.0);
    doc.raster_effects_ppi = 72.0;
    // A shadow listed before the Rasterize effect is part of its image and loses nothing.
    let mut appearance = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
    let effects = appearance.items[0].effects_mut();
    effects.push(new_effect("rasterize", &json!({})).unwrap());
    effects.push(new_effect("stylize.dropShadow", &json!({"x": 6, "y": 6, "blur": 0, "opacity": 75, "mode": "multiply"})).unwrap());
    for x in [20.0, 90.0] {
        let n = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(x, 20.0, x + 40.0, 60.0)), appearance.clone());
        doc.insert(Some(doc.layers[0].id), 0, n).unwrap();
    }
    for images in ["embed", "link"] {
        let out = encode(&doc, &json!({"images": images}), false, LinkBase::default()).unwrap();
        assert_eq!(out.warnings.iter().filter(|w| w.as_str() == crate::cmd::rasterfx::BLENDS_LOST).count(), 1, "{images}");
    }
}

#[cfg(test)]
#[test]
fn svg_warns_only_when_it_writes_an_image_that_loses_a_blend() {
    use crate::cmd::rasterfx::BLENDS_LOST;
    use craft_geom::{Rect, shapes};
    use serde_json::json;
    use vectorcraft_doc::{Appearance, Symbol};
    use vectorcraft_render::effects::new_effect;

    let mut doc = Document::new(100.0, 100.0);
    doc.raster_effects_ppi = 72.0;
    let mut second = doc.artboards[0].clone();
    second.id += 1;
    second.rect = Rect::new(700.0, 0.0, 800.0, 100.0);
    doc.artboards.push(second);

    let mut appearance = Appearance::default_art();
    let effects = appearance.items[0].effects_mut();
    effects.push(new_effect("rasterize", &json!({})).unwrap());
    effects.push(new_effect("stylize.dropShadow", &json!({"x": 6, "y": 6, "blur": 0, "opacity": 75, "mode": "multiply"})).unwrap());
    let make = |doc: &mut Document, x| Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(x, 20.0, x + 30.0, 50.0)), appearance.clone());
    let unused = make(&mut doc, 10.0);
    doc.symbols.push(Symbol { name: "Unused".into(), art: Arc::new(unused), dynamic: false });
    let mut hidden = make(&mut doc, 20.0);
    hidden.visible = false;
    let visible = make(&mut doc, 720.0);
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, hidden).unwrap();
    doc.insert(Some(layer), 1, visible).unwrap();

    for images in ["embed", "link"] {
        for artboard in [0, 1] {
            let out = encode(&doc, &json!({"images": images, "artboard": artboard}), false, LinkBase::default()).unwrap();
            assert_eq!(out.warnings.iter().any(|w| w == BLENDS_LOST), artboard == 1, "{images}, artboard {artboard}");
        }
    }
}

#[cfg(test)]
#[test]
fn tiny_reports_fallbacks_in_rasterized_child_masks() {
    use craft_geom::{Affine, Rect, shapes};
    use serde_json::json;
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Effect, ImageBlob, ImageObject, Node, NodeKind, OpacityMask};
    use vectorcraft_render::effects::stroke::{STROKE_OUTLINE_LOBES, record_raster_lobe_fallback, with_raster_lobe_fallbacks};

    let mut doc = Document::new(100.0, 100.0);
    doc.raster_effects_ppi = 72.0;
    let mut second = doc.artboards[0].clone();
    second.id += 1;
    second.rect = Rect::new(700.0, 0.0, 800.0, 100.0);
    doc.artboards.push(second);
    // Stand in for pixels from an earlier raster stage that had to keep a stroke's lobes.
    let mask_pixels =
        craft_image_codecs::Image::from_raw(1, 1, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, vec![255; 4]).unwrap();
    let png = craft_image_codecs::encode(&mask_pixels, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let blob = ImageBlob::png(png);
    doc.images.insert("mask".into(), blob.clone());
    let mask = Node::new(
        doc.alloc_id(),
        NodeKind::Image(Box::new(ImageObject {
            key: "mask".into(),
            width: 1,
            height: 1,
            xf: Affine::translate((720.0, 20.0)) * Affine::scale(30.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    let mut child = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(720.0, 20.0, 750.0, 50.0)), Appearance::default_art());
    let root = doc.alloc_id();
    let mask = OpacityMask::new(mask, true);
    for (enabled, rasterized, board) in [(true, true, 1), (true, true, 0), (false, true, 1), (true, false, 1)] {
        child.extras_mut().mask = Some(Box::new(OpacityMask { disabled: !enabled, ..mask.clone() }));
        let mut group = Node::group(root, vec![Arc::new(child.clone())]);
        if rasterized {
            group.appearance.effects.push(Effect { id: "blur.radial".into(), params: json!({"amount": 10}), visible: true });
        }
        let mut art = doc.clone();
        art.insert(Some(doc.layers[0].id), 0, group).unwrap();
        let out = with_raster_lobe_fallbacks(|| {
            record_raster_lobe_fallback(&blob.bytes);
            encode_flattening(
                &art,
                &json!({"profile": "tiny12", "artboard": board}),
                false,
                LinkBase::default(),
                crate::cmd::rasterfx::flatten_pixel_effects_for,
            )
            .unwrap()
        });
        let svg = std::str::from_utf8(&out.files[0].1).unwrap();
        assert_eq!(svg.contains("<image"), rasterized && board == 1, "{enabled}, {rasterized}, {board}");
        assert_eq!(out.warnings.iter().filter(|w| *w == STROKE_OUTLINE_LOBES).count(), usize::from(enabled && rasterized && board == 1));
    }
}

/// The white background that a Rasterize paints on a clipping path's stroke reads back from SVG as the
/// canvas draws it, in SVG 1.1 and SVG Tiny 1.2.
#[test]
fn svg_writes_the_white_rasterize_of_a_clipping_paths_stroke() {
    use craft_geom::{Rect, shapes};
    use serde_json::json;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Effect, Node, NodeKind};
    use vectorcraft_render::{Renderer, effects};

    let page = Rect::new(0.0, 0.0, 100.0, 100.0);
    for (width, params) in [(0.0, json!({})), (4.0, json!({})), (0.0, json!({"profile": "tiny12"}))] {
        let mut doc = Document::new(100.0, 100.0);
        doc.raster_effects_ppi = 72.0;
        let dark = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let background = Node::path(doc.alloc_id(), shapes::rectangle(page), dark);
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), width);
        let white = Effect { id: effects::RASTERIZE.into(), params: json!({"background": "white", "addAround": 5.0}), visible: true };
        look.stroke_mut().unwrap().effects.push(white);
        let mut clip = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(25.0, 25.0, 75.0, 75.0)), look);
        clip.set_clipping_path(true);
        let blue = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
        let content = Node::path(doc.alloc_id(), shapes::rectangle(page), blue);
        let group = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(content)], clip: true });
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, background).unwrap();
        doc.insert(Some(layer), 1, group).unwrap();

        let out = encode(&doc, &params, false, LinkBase::default()).unwrap();
        let svg = std::str::from_utf8(&out.files[0].1).unwrap();
        assert!(svg.contains("<image"), "{width}, {params}");
        let opened = vectorcraft_svg::import(svg).unwrap();
        let canvas = Renderer::new().render_region(&doc, page, 1.0, true);
        let written = Renderer::new().render_region(&opened, page, 1.0, true);
        let diff: u64 = canvas.pixels.iter().zip(&written.pixels).map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
        assert!((diff as f64) < 0.02 * 255.0 * canvas.pixels.len() as f64, "{width}, {params}");
    }
}

/// A Drop Shadow on a clipping path's fill is a filter in SVG 1.1. SVG Tiny 1.2 has no filters: the
/// shadow is left out with a warning.
#[test]
fn svg_writes_the_drop_shadow_of_a_clipping_paths_fill() {
    use craft_geom::{Rect, shapes};
    use serde_json::json;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Effect, Node, NodeKind};

    let mut doc = Document::new(100.0, 100.0);
    let mut look = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"x": 6.0, "y": 6.0, "blur": 3.0, "opacity": 75.0}), visible: true };
    let fill = look.fill_mut().unwrap();
    fill.opacity = 0.5;
    fill.effects.push(shadow);
    let mut clip = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(25.0, 25.0, 75.0, 75.0)), look);
    clip.set_clipping_path(true);
    let blue = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
    let content = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(50.0, 50.0, 90.0, 90.0)), blue);
    let group = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(content)], clip: true });
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, group).unwrap();

    let mut plain = doc.clone();
    crate::cmd::rasterfx::strip_raster(Arc::make_mut(&mut plain.layers[0]), true);
    let draw = |d: &Document| vectorcraft_render::Renderer::new().render_region(d, Rect::new(0.0, 0.0, 100.0, 100.0), 1.0, true);
    let (shadowed, bare) = (draw(&doc).pixel(40, 40), draw(&plain).pixel(40, 40));
    assert!(bare[0].saturating_sub(shadowed[0]) > 30, "the shadow shows through the fill: {shadowed:?}, {bare:?}");
    for (params, filter) in [(json!({}), true), (json!({"profile": "tiny12"}), false)] {
        let out = encode(&doc, &params, false, LinkBase::default()).unwrap();
        let svg = std::str::from_utf8(&out.files[0].1).unwrap();
        let warned = out.warnings.iter().any(|w| w.contains("SVG Tiny 1.2 has no filters"));
        assert_eq!((svg.contains("<filter"), warned), (filter, !filter), "{params}: {:?}", out.warnings);
        assert!(!svg.contains("<image"), "{params}");
        let expected = draw(if filter { &doc } else { &plain });
        let written = draw(&vectorcraft_svg::import(svg).unwrap());
        // Beside the shadow, which is offset, on it, on the clipped art, and outside the clip where the
        // shadow and that art would show without it.
        for at in [27, 40, 60, 78, 85] {
            let (expected, written) = (expected.pixel(at, at), written.pixel(at, at));
            let close = expected.iter().zip(&written).filter(|(a, b)| a.abs_diff(**b) <= 8).count();
            assert_eq!(close, 4, "{params}, ({at}, {at}): {written:?} instead of {expected:?}");
        }
    }
}

#[test]
fn svg_and_emf_report_baked_fallback_only_when_its_raster_padding_is_written() {
    use craft_geom::{Rect, shapes};
    use serde_json::json;
    use vectorcraft_doc::{Appearance, Effect, Node, setup::Background};
    use vectorcraft_render::effects::stroke::{STROKE_OUTLINE_LOBES, with_trim_inner_lobes};

    for (x, baked_fallback, writes_image) in [(110.0, true, true), (110.0, false, true), (700.0, true, false)] {
        let mut doc = Document::new(100.0, 100.0);
        doc.raster_effects_ppi = 72.0;
        doc.raster_effects.background = Background::White;
        doc.raster_effects.clipping_mask = false;
        doc.raster_effects.add_around = 20.0;
        let mut art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(x, 30.0, x + 12.0, 42.0)), Appearance::default_art());
        // Stand in for geometry already baked by Outline Stroke before the raster effect runs.
        art.extras_mut().baked_stroke_lobes = baked_fallback;
        art.appearance.effects.push(Effect { id: "blur.radial".into(), params: json!({"amount": 4, "quality": "draft"}), visible: true });
        doc.insert(Some(doc.layers[0].id), 0, art).unwrap();
        let emf = with_trim_inner_lobes(true, || super::metafile::encode(&doc, &json!({}), None, vectorcraft_metafile::Kind::Emf)).unwrap();
        assert_eq!(emf.warnings.iter().filter(|w| *w == STROKE_OUTLINE_LOBES).count(), usize::from(baked_fallback && writes_image), "EMF, x={x}");
        for profile in ["svg11", "tiny12"] {
            let out = with_trim_inner_lobes(true, || encode(&doc, &json!({"artboard": 0, "profile": profile}), false, LinkBase::default())).unwrap();
            let svg = std::str::from_utf8(&out.files[0].1).unwrap();
            assert_eq!(svg.contains("<image"), writes_image, "{profile}, source x={x}");
            assert_eq!(
                out.warnings.iter().filter(|w| *w == STROKE_OUTLINE_LOBES).count(),
                usize::from(baked_fallback && writes_image),
                "{profile}, source x={x}"
            );
        }
    }
}

/// A stroke outline fallback while preparing an object's raster effects counts when only the
/// image's padding reaches the artboard.
#[test]
fn svg_reports_preparation_fallback_when_only_raster_padding_reaches_the_artboard() {
    use craft_geom::{Rect, shapes};
    use serde_json::json;
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Effect, LayerColor, Node, NodeKind, Symbol, setup::Background};
    use vectorcraft_render::effects::stroke::{STROKE_OUTLINE_LOBES, note_lobe_fallback, with_trim_inner_lobes};

    let blur = || Effect { id: "blur.radial".into(), params: json!({"amount": 4, "quality": "draft"}), visible: true };
    for (x, kind, writes_image) in [
        (110.0, "path", Some(true)),
        (700.0, "path", Some(false)),
        (110.0, "group", Some(true)),
        (110.0, "plain group", Some(true)),
        (110.0, "distant effect group", Some(true)),
        (700.0, "sublayer", Some(false)),
        (125.7, "group", None),
        (700.0, "group", Some(false)),
        (128.0, "symbol", None),
        (700.0, "symbol", Some(false)),
        (27.0, "enlarged symbol", Some(true)),
        (240.0, "reduced symbol", None),
        (700.0, "mixed symbol", None),
    ] {
        let mut doc = Document::new(100.0, 100.0);
        doc.raster_effects_ppi = 72.0;
        doc.raster_effects.background = Background::White;
        doc.raster_effects.clipping_mask = false;
        doc.raster_effects.add_around = 20.0;
        let mut path = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(x, 30.0, x + 12.0, 42.0)), Appearance::default_art());
        let mut fallback_id = None;
        let art = match kind {
            "group" => {
                let mut group = Node::group(doc.alloc_id(), vec![Arc::new(path)]);
                group.appearance.effects.push(blur());
                group
            }
            "plain group" | "distant effect group" => {
                path.appearance.effects.push(blur());
                let distant = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(700.0, 30.0, 712.0, 42.0)), Appearance::default_art());
                let distant = if kind == "distant effect group" {
                    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(distant)]);
                    group.appearance.effects.push(blur());
                    group
                } else {
                    distant
                };
                fallback_id = Some(distant.id);
                Node::group(doc.alloc_id(), vec![Arc::new(path), Arc::new(distant)])
            }
            "sublayer" => {
                // Multiple raster effects retain the source conservatively before rasterization.
                path.appearance.effects.extend([blur(), blur()]);
                fallback_id = Some(path.id);
                let mut layer = Node::layer(doc.alloc_id(), "Sublayer", LayerColor::Preset(0));
                layer.children_mut().unwrap().push(Arc::new(path));
                layer
            }
            "symbol" | "enlarged symbol" | "reduced symbol" | "mixed symbol" => {
                path.appearance.effects.push(blur());
                let art = if kind == "mixed symbol" {
                    let ordinary = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(115.0, 30.0, 127.0, 42.0)), Appearance::default_art());
                    Node::group(doc.alloc_id(), vec![Arc::new(ordinary), Arc::new(path)])
                } else {
                    path
                };
                doc.symbols.push(Symbol { name: "Blurred".into(), art: Arc::new(art), dynamic: false });
                let xf = match kind {
                    "enlarged symbol" => craft_geom::Affine::scale(4.0),
                    "reduced symbol" => craft_geom::Affine::scale(0.5),
                    _ => craft_geom::Affine::IDENTITY,
                };
                Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Blurred".into(), xf })
            }
            _ => {
                path.appearance.effects.push(blur());
                path
            }
        };
        let id = fallback_id.unwrap_or(art.id);
        doc.insert(Some(doc.layers[0].id), 0, art).unwrap();
        if kind == "sublayer" {
            let regions = [doc.artboards[0].rect];
            assert!(super::export::art_over_any(&doc, &regions).node(id).is_none());
            assert!(super::export::raster_art_over_any(&doc, &regions).node(id).is_some());
        }
        // Stand in for a stroke outline that keeps its lobes while the object's effects are prepared.
        let flatten = |d: &Document, filters| {
            if d.node(id).is_some() {
                note_lobe_fallback();
            }
            crate::cmd::rasterfx::flatten_pixel_effects_for(d, filters)
        };
        with_trim_inner_lobes(true, || {
            for profile in ["svg11", "tiny12"] {
                let p = json!({"artboard": 0, "profile": profile});
                let out = encode_flattening(&doc, &p, false, LinkBase::default(), flatten).unwrap();
                let svg = std::str::from_utf8(&out.files[0].1).unwrap();
                let has_image = svg.contains("<image");
                if let Some(expected) = writes_image {
                    assert_eq!(has_image, expected, "{profile}, {kind} at x={x}");
                }
                assert_eq!(
                    out.warnings.iter().filter(|w| *w == STROKE_OUTLINE_LOBES).count(),
                    usize::from(has_image && !matches!(kind, "plain group" | "distant effect group")),
                    "stroke outline warning for {profile}, {kind} at x={x}"
                );
            }
        });
    }
}

/// Sources whose prepared images all miss the artboard are prepared together once, however many
/// there are. When their images reach it together, each one is prepared at most once more.
#[test]
fn svg_prepares_padding_sources_together_before_one_at_a_time() {
    use craft_geom::{Affine, Rect, shapes};
    use serde_json::json;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use vectorcraft_doc::{Appearance, Effect, Node, NodeKind, Symbol, setup::Background};
    use vectorcraft_render::effects::stroke::{STROKE_OUTLINE_LOBES, note_lobe_fallback, with_trim_inner_lobes};

    for near in [false, true] {
        let mut doc = Document::new(100.0, 100.0);
        doc.raster_effects_ppi = 72.0;
        doc.raster_effects.background = Background::White;
        doc.raster_effects.clipping_mask = false;
        doc.raster_effects.add_around = 20.0;
        let mut art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 30.0, 12.0, 42.0)), Appearance::default_art());
        art.appearance.effects.push(Effect { id: "blur.radial".into(), params: json!({"amount": 4, "quality": "draft"}), visible: true });
        doc.symbols.push(Symbol { name: "Blurred".into(), art: Arc::new(art), dynamic: false });
        let mut place = |x: f64| {
            let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Blurred".into(), xf: Affine::translate((x, 0.0)) });
            let id = instance.id;
            doc.insert(Some(doc.layers[0].id), 0, instance).unwrap();
            id
        };
        // A near instance whose padding reaches the artboard reports no fallback of its own.
        if near {
            place(110.0);
        }
        let far: Vec<_> = (0..8).map(|i| place(700.0 + 40.0 * f64::from(i))).collect();
        let preparations = AtomicUsize::new(0);
        // Stand in for a stroke outline that keeps its lobes while the last far instance is prepared.
        let flatten = |d: &Document, filters| {
            preparations.fetch_add(1, Ordering::Relaxed);
            if far.last().is_some_and(|id| d.node(*id).is_some()) {
                note_lobe_fallback();
            }
            crate::cmd::rasterfx::flatten_pixel_effects_for(d, filters)
        };
        let p = json!({"artboard": 0});
        let out = with_trim_inner_lobes(true, || encode_flattening(&doc, &p, false, LinkBase::default(), flatten).unwrap());
        assert!(!out.warnings.iter().any(|w| w == STROKE_OUTLINE_LOBES), "near={near}");
        // The document, the art over the artboard, the padding sources together, and with the
        // near instance each of the nine on its own.
        assert_eq!(preparations.into_inner(), if near { 12 } else { 3 }, "preparations, near={near}");
    }
}

#[test]
fn svg_and_emf_report_baked_fallbacks_in_rasterized_compound_members() {
    use craft_geom::{FillRule, Rect, shapes};
    use serde_json::json;
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Effect, Node, NodeKind};
    use vectorcraft_render::effects::stroke::{STROKE_OUTLINE_LOBES, with_trim_inner_lobes};

    for (as_clip, empty) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut doc = Document::new(100.0, 100.0);
        doc.raster_effects_ppi = 72.0;
        let rect = shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0));
        let affected_path = if empty { Default::default() } else { rect.clone() };
        let mut affected = Node::path(doc.alloc_id(), affected_path, Appearance::default());
        affected.extras_mut().baked_stroke_lobes = true;
        let control = Node::path(doc.alloc_id(), rect.clone(), Appearance::default());
        let mut compound =
            Node::new(doc.alloc_id(), NodeKind::Compound { children: vec![Arc::new(affected), Arc::new(control)], rule: FillRule::NonZero });
        let mut art = if as_clip {
            let content = Node::path(doc.alloc_id(), rect, Appearance::default_art());
            Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(compound), Arc::new(content)], clip: true })
        } else {
            compound.appearance = Appearance::default_art().into();
            Node::group(doc.alloc_id(), vec![Arc::new(compound)])
        };
        art.appearance.effects.push(Effect { id: "blur.radial".into(), params: json!({"amount": 4, "quality": "draft"}), visible: true });
        doc.insert(Some(doc.layers[0].id), 0, art).unwrap();
        with_trim_inner_lobes(true, || {
            let svg = encode(&doc, &json!({"artboard": 0}), false, LinkBase::default()).unwrap();
            let emf = super::metafile::encode(&doc, &json!({}), None, vectorcraft_metafile::Kind::Emf).unwrap();
            assert!(std::str::from_utf8(&svg.files[0].1).unwrap().contains("<image"));
            for warnings in [svg.warnings, emf.warnings] {
                assert_eq!(warnings.iter().filter(|w| *w == STROKE_OUTLINE_LOBES).count(), usize::from(!empty), "clip={as_clip}, empty={empty}");
            }
        });
    }
}

/// Match the SVG writer's artwork and resource reach when checking a preparation warning. The
/// sources that reach `regions` only through raster padding are checked by
/// [`padding_sources_report_warning`], which crops their prepared art as the writer does.
fn warning_art(doc: &Document, regions: &[craft_geom::Rect], opts: &ExportOptions) -> Document {
    let over = if regions.is_empty() { Cow::Borrowed(doc) } else { Cow::Owned(super::export::art_over_any(doc, regions)) };
    let tiny = opts.profile == vectorcraft_svg::Profile::Tiny12;
    art_written_as(&over, |art| crate::cmd::links::svg_written_art(art, opts.hidden_layers, tiny))
}

/// `doc` with its placed files mounted and their brushes named as the writer names them, holding only
/// the art and resources that `written` returns.
fn art_written_as(doc: &Document, written: impl FnOnce(&Document) -> crate::cmd::clipboard::Clipboard) -> Document {
    let mut artwork = vectorcraft_brush::with_placed_brushes(doc).with_placed_art().into_owned();
    let written = written(&artwork);
    artwork.layers = written.nodes.into_iter().map(std::sync::Arc::new).collect();
    artwork.symbols = written.symbols;
    artwork.patterns = written.patterns;
    artwork.graph_designs = written.graph_designs;
    artwork
}

/// Whether the cropped nodes contain artwork, including artwork nested inside sublayers.
fn holds_artwork(n: &Node) -> bool {
    !matches!(n.kind, NodeKind::Layer { .. }) || n.editing_children().iter().any(|child| holds_artwork(child))
}

/// Whether `reports` holds for one of the sources that only the crop before raster effects keeps
/// (an image prepared from it can reach `regions` through its padding). Plain layers and groups
/// are searched member by member. Other missing objects are checked whole, inside their enclosing
/// layers and groups, with the members kept by the raster crop. The sources are checked together
/// first and one at a time only when `reports` holds for all of them together, so sources whose
/// images all miss `regions`, or that report nothing, take one preparation and the rest at most
/// one more for each source.
fn padding_sources_report_warning(doc: &Document, regions: &[craft_geom::Rect], opts: &ExportOptions, reports: impl Fn(&Document) -> bool) -> bool {
    fn padding_only(n: &Node, artwork: &Document, out: &mut Vec<NodeId>) {
        let plain = matches!(n.kind, NodeKind::Layer { clip: false, .. } | NodeKind::Group { clip: false, .. })
            && n.appearance.items.is_empty()
            && n.appearance.effects.is_empty();
        if !plain && artwork.node(n.id).is_none() {
            out.push(n.id);
            return;
        }
        for child in n.editing_children() {
            padding_only(child, artwork, out);
        }
    }

    let artwork = super::export::art_over_any(doc, regions);
    let raster = super::export::raster_art_over_any(doc, regions);
    let mut ids = vec![];
    for layer in &raster.layers {
        padding_only(layer, &artwork, &mut ids);
    }
    let check = |ids: &[NodeId]| {
        let mut source = Document::clone(&raster);
        source.layers = super::export::enclosed(&raster, &ids.iter().copied().collect::<HashSet<_>>(), false);
        reports(&warning_art(&source, &[], opts))
    };
    !ids.is_empty() && check(&ids) && (ids.len() == 1 || ids.iter().any(|id| check(std::slice::from_ref(id))))
}

/// SVG reports cuts in raster effects only when their artwork is written.
#[cfg(test)]
#[test]
fn selected_svg_artboards_report_only_their_cut_brush_strokes() {
    use craft_geom::{Rect, shapes};
    use serde_json::json;
    use vectorcraft_brush::{STROKE_CUT, restore_strokes_cut, strokes_cut};
    use vectorcraft_doc::Appearance;

    let mut doc = Document::new(100.0, 100.0);
    let mut second = doc.artboards[0].clone();
    second.id += 1;
    second.rect = Rect::new(700.0, 0.0, 800.0, 100.0);
    doc.artboards.push(second);
    let id = doc.alloc_id();
    let art = Node::path(id, shapes::rectangle(Rect::new(720.0, 20.0, 750.0, 50.0)), Appearance::default_art());
    doc.insert(Some(doc.layers[0].id), 0, art).unwrap();

    let flatten = |d: &Document, _| {
        if d.node(id).is_some() {
            restore_strokes_cut(strokes_cut() + 1);
        }
        (None, LostImages::default(), Default::default())
    };
    for (params, count) in [(json!({"artboard": 0}), 0), (json!({"artboard": 1}), 1), (json!({"artboards": [0, 1]}), 1)] {
        let svg = encode_flattening(&doc, &params, false, LinkBase::default(), flatten).unwrap();
        assert_eq!(svg.warnings.iter().filter(|w| *w == STROKE_CUT).count(), count, "{params}");
    }

    let preparations = std::sync::atomic::AtomicUsize::new(0);
    let svg = encode_flattening(&doc, &json!({"artboard": 1}), false, LinkBase::default(), |_, _| {
        preparations.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        (None, LostImages::default(), Default::default())
    })
    .unwrap();
    assert!(!svg.warnings.iter().any(|w| w == STROKE_CUT));
    assert_eq!(preparations.into_inner(), 1);
}

/// 30 symbols nested in one another in a placed file are in the SVG that a thread with a 640 KB stack writes.
#[cfg(test)]
#[test]
fn nested_symbols_of_a_placed_file_are_written_on_a_small_stack() {
    let doc = crate::cmd::rasterfx::placing_nested_symbols("svg-symbols-30", 30);
    assert!(!vectorcraft_doc::depth::nests_art_past(&doc, 0), "the document has no symbols of its own");
    let write = move || encode(&doc, &serde_json::json!({}), false, LinkBase::default()).map(|out| out.files);
    let files = std::thread::Builder::new().stack_size(640 << 10).spawn(write).unwrap().join().unwrap().unwrap();
    let svg = std::str::from_utf8(&files[0].1).unwrap();
    assert!(svg.contains("#00ff00"), "the art of the innermost symbol is written: {svg}");
}

/// A placed file that the export is the first to read counts too: the files are written on a thread of their own
/// when more than nine levels are in one another, the placed file one of them.
#[cfg(test)]
#[test]
fn nested_symbols_of_a_placed_file_count_once_the_export_has_read_it() {
    let dir = vectorcraft_testkit::TempDir::new("svg-placed-symbols");
    // The first session sets how placed files are read.
    let _session = crate::Session::new();
    for (levels, stored, moves) in [(8, false, false), (9, false, true), (10, true, true)] {
        let doc = crate::cmd::rasterfx::placing_unread_symbols(&dir, levels, stored);
        let threads = Mutex::new(HashSet::new());
        let out = encode_flattening(&doc, &serde_json::json!({}), false, LinkBase::default(), |d, filters| {
            threads.lock().unwrap().insert(std::thread::current().id());
            crate::cmd::rasterfx::flatten_pixel_effects_for(d, filters)
        })
        .unwrap();
        let svg = std::str::from_utf8(&out.files[0].1).unwrap();
        assert!(svg.contains("#00ff00"), "{levels} levels: {svg}");
        let here = HashSet::from([std::thread::current().id()]);
        assert_eq!(threads.into_inner().unwrap() != here, moves, "{levels} levels");
    }
}

#[cfg(test)]
#[test]
fn svg_reports_a_cut_live_brush_stroke() {
    use serde_json::json;
    use vectorcraft_brush::STROKE_CUT;

    let mut session = crate::Session::new();
    session.add_document(crate::cmd::webexport::scatter_stroke_at_limit(), None);
    let reply = session.execute("document.serialize", &json!({"format": "svg", "preserveEditing": false})).unwrap();
    assert_eq!(reply["warnings"].as_array().unwrap().iter().filter(|w| w.as_str() == Some(STROKE_CUT)).count(), 1);
}

/// A cut in a raster effect is reported when the prepared image reaches the artboard.
#[cfg(test)]
#[test]
fn svg_reports_brush_cuts_when_raster_padding_reaches_the_artboard() {
    use craft_geom::{Rect, shapes};
    use serde_json::json;
    use std::sync::Arc;
    use vectorcraft_brush::{STROKE_CUT, restore_strokes_cut, strokes_cut};
    use vectorcraft_doc::{Appearance, Effect, setup::Background};

    for (x, reaches) in [(110.0, true), (700.0, false)] {
        let mut doc = Document::new(100.0, 100.0);
        doc.raster_effects_ppi = 72.0;
        doc.raster_effects.background = Background::White;
        doc.raster_effects.clipping_mask = false;
        doc.raster_effects.add_around = 20.0;
        let path = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(x, 30.0, x + 12.0, 42.0)), Appearance::default_art());
        let id = doc.alloc_id();
        let mut art = Node::group(id, vec![Arc::new(path)]);
        art.appearance.effects.push(Effect { id: "blur.radial".into(), params: json!({"amount": 4, "quality": "draft"}), visible: true });
        doc.insert(Some(doc.layers[0].id), 0, art).unwrap();
        let regions = [doc.artboards[0].rect];
        assert!(super::export::art_over_any(&doc, &regions).node(id).is_none());
        assert!(super::export::raster_art_over_any(&doc, &regions).node(id).is_some());

        let before = strokes_cut();
        let svg = encode_flattening(&doc, &json!({"artboard": 0}), false, LinkBase::default(), |d, filters| {
            if d.node(id).is_some() {
                restore_strokes_cut(strokes_cut() + 1);
            }
            crate::cmd::rasterfx::flatten_pixel_effects_for(d, filters)
        })
        .unwrap();
        assert_eq!(std::str::from_utf8(&svg.files[0].1).unwrap().contains("<image"), reaches, "source x={x}");
        assert_eq!(svg.warnings.iter().filter(|w| *w == STROKE_CUT).count(), usize::from(reaches), "source x={x}");
        assert_eq!(strokes_cut(), before, "preparation restores the cut count");
    }
}

/// A raster preparation fallback belongs only to an export whose art includes the affected node.
#[cfg(test)]
#[test]
fn selected_artboards_report_only_their_raster_outline_fallbacks() {
    use craft_geom::{Rect, shapes};
    use serde_json::json;
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Node, NodeKind, Symbol};
    use vectorcraft_render::effects::stroke::{STROKE_OUTLINE_LOBES, note_lobe_fallback, with_lobe_fallback, with_trim_inner_lobes};

    let mut doc = Document::new(100.0, 100.0);
    let mut second = doc.artboards[0].clone();
    second.id += 1;
    second.rect = Rect::new(700.0, 0.0, 800.0, 100.0);
    second.name = "Second".into();
    doc.artboards.push(second);
    let bad = doc.alloc_id();
    let art = Node::path(bad, shapes::rectangle(Rect::new(720.0, 20.0, 750.0, 50.0)), Appearance::default_art());
    doc.insert(Some(doc.layers[0].id), 0, art).unwrap();

    let flatten = |d: &Document| {
        if d.node(bad).is_some() {
            note_lobe_fallback();
        }
        (None, LostImages::default(), Default::default())
    };
    with_trim_inner_lobes(true, || {
        for (p, expected) in [(json!({"artboard": 0}), false), (json!({"artboard": 1}), true), (json!({"artboards": [0, 1]}), true)] {
            let (svg, propagated) = with_lobe_fallback(|| encode_flattening(&doc, &p, false, LinkBase::default(), |d, _| flatten(d)).unwrap());
            assert_eq!(propagated, expected, "{p}");
            assert_eq!(svg.warnings.iter().filter(|w| *w == STROKE_OUTLINE_LOBES).count(), usize::from(expected), "{p}");
        }
        assert!(
            encode_flattening(&doc, &json!({"artboard": 2}), false, LinkBase::default(), |_, _| panic!("validation precedes flattening")).is_err()
        );

        let mut shape = doc.node(bad).unwrap().clone();
        shape.id = doc.alloc_id();
        doc.symbols.push(Symbol { name: "Heavy Arc".into(), art: Arc::new(shape), dynamic: false });
        let placed = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Heavy Arc".into(), xf: craft_geom::Affine::IDENTITY });
        doc.insert(Some(doc.layers[0].id), 0, placed).unwrap();
        let flatten_symbol = |d: &Document, _| {
            if d.symbols.iter().any(|s| s.name == "Heavy Arc") {
                note_lobe_fallback();
            }
            (None, LostImages::default(), Default::default())
        };
        for (board, included) in [(0, false), (1, true)] {
            let svg = encode_flattening(&doc, &json!({"artboard": board}), false, LinkBase::default(), flatten_symbol).unwrap();
            assert_eq!(svg.warnings.iter().any(|w| w == STROKE_OUTLINE_LOBES), included);
        }
    });
}

/// Where no deep thread can be started, the SVG of a deep document is refused before anything is written; the SVG of
/// a shallow document is encoded as it always was.
#[cfg(test)]
mod deep_refusal {
    use std::sync::Arc;

    use vectorcraft_doc::{Appearance, Document, Node};

    use super::{Encoded, LinkBase, encode};

    /// A document nested `levels` groups deep in its first layer, built without the checks of an edit.
    fn nested_document(levels: usize) -> Document {
        let mut doc = Document::new(100.0, 100.0);
        let mut inner = Node::path(doc.alloc_id(), Default::default(), Appearance::default());
        for _ in 0..levels {
            inner = Node::group(doc.alloc_id(), vec![Arc::new(inner)]);
        }
        if let Some(children) = Arc::make_mut(&mut doc.layers[0]).children_mut() {
            children.push(Arc::new(inner));
        }
        doc
    }

    #[test]
    fn a_deep_svg_is_refused_where_no_deep_thread_can_start_and_a_shallow_one_is_not() {
        let deep = nested_document(vectorcraft_doc::depth::MAX_DEPTH);
        let shallow = Document::new(100.0, 100.0);
        let p = serde_json::json!({});
        vectorcraft_doc::depth::fail_deep_threads(true);
        let refused: Result<Encoded, String> = encode(&deep, &p, false, LinkBase::default());
        let plain = encode(&shallow, &p, false, LinkBase::default());
        vectorcraft_doc::depth::fail_deep_threads(false);
        assert!(refused.is_err(), "the deep document is refused, so no SVG is written");
        assert!(plain.is_ok(), "the shallow document is encoded as before: {:?}", plain.err());
    }
}
