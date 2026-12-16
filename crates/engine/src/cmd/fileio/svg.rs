//! SVG Options: the SVG settings of `document.export`, `serialize` and `save`, read from the
//! params' top level or from an `svg` object (which wins), and the files an SVG export writes
//! (one per artboard, plus the images it links to).

use std::borrow::Cow;

use serde::Deserialize;
use serde_json::{Map, Value};
use vectorcraft_doc::Document;
use vectorcraft_svg::ExportOptions;

use super::encode::{ARTBOARD_PARAMS, ArtboardPick, Encoded};
use super::{ARTBOARD, ARTBOARDS, FormatOption, RANGE};

/// The options `document.formats` lists for SVG (the defaults are [`ExportOptions::default`]'s).
pub const OPTIONS: &[FormatOption] = &[
    ARTBOARD,
    ARTBOARDS,
    RANGE,
    FormatOption {
        name: "useArtboards",
        ty: "boolean",
        default: "true",
        description: "false: one SVG of the bounds of all art instead of artboards (several artboards write one file each; a named artboard's file holds only the art over it)",
    },
    FormatOption {
        name: "styling",
        ty: "string",
        default: "\"presentation\"",
        description: "presentation (attributes) | style (style attributes) | entities (style attributes as DOCTYPE entities) | css (internal <style> classes)",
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
        description: "embed the fonts type uses as @font-face, subset to the characters used (whole when the font's licence forbids subsetting, left out with a warning when it forbids embedding)",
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
    let opts = ExportOptions::deserialize(Value::Object(m)).map_err(|e| format!("SVG options: {e}"))?;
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
fn native_attachment(doc: &Document) -> Vec<u8> {
    vectorcraft_format::save(&super::access::with_readable_settings_folder(doc), false)
}

/// Encode `doc` as SVG (or gzipped, SVGZ): one file per chosen artboard, with the images they
/// link to and the writer's warnings.
pub(super) fn encode(doc: &Document, p: &Value, compressed: bool, base: crate::cmd::links::LinkBase<'_>) -> Result<Encoded, String> {
    let (opts, boards, chosen) = plan(doc, p)?;
    // Preserve editing embeds the native document (once, shared by every file).
    let native = opts.preserve_editing.then(|| native_attachment(doc));
    // Draw linked files as vectors when available, or their previews with a warning. Keep
    // that preparation out of the native attachment so missing links remain relinkable.
    let links = opts.images == vectorcraft_svg::ImageMode::Link;
    let checks = super::super::links::SvgLinkChecks::default();
    let (full, warnings) = if links {
        crate::cmd::place::document::full_documents_for_svg_links(doc, base, &checks)
    } else {
        crate::cmd::place::document::full_documents(doc)
    };
    let _reads = full.use_prepared_placed_reads();
    // The artboards' background colors, behind the art (the editing data keeps them as colors).
    let filled = super::export::with_artboard_fills(&full, p, boards.iter().flatten().copied())?;
    let doc = &*filled;
    // A chosen artboard's file holds the art over it; otherwise the file holds all of it.
    let regions: Option<Vec<craft_geom::Rect>> =
        chosen.then(|| boards.iter().flatten().filter_map(|b| doc.artboards.get(*b)).map(|a| a.rect).collect());
    let overflow = crate::cmd::fonts::export_overflow_warning(doc, &doc.layers, regions.as_deref());
    // Render effects SVG cannot represent faithfully, including source-model Darkness shadows.
    let filters = opts.profile != vectorcraft_svg::Profile::Tiny12;
    let (flat, previews) = if links {
        crate::cmd::rasterfx::flatten_svg_link_effects(doc, filters)
    } else {
        (crate::cmd::rasterfx::flatten_pixel_effects_for(doc, filters), None)
    };
    let doc = flat.as_ref().unwrap_or(doc);
    let mut enc = Encoded { warnings, ..Encoded::default() };
    // One renderer measures the art over every artboard: each 3D solid is built once.
    let mut renderer = vectorcraft_render::Renderer::new();
    let observe = |source: &Document, key: &str, image: vectorcraft_svg::ImageSource<'_>| match image {
        vectorcraft_svg::ImageSource::External { link, blob: Some(blob) } => checks.href_written(blob, link),
        vectorcraft_svg::ImageSource::External { blob: None, .. } => {}
        vectorcraft_svg::ImageSource::Pixels(blob) => {
            if let Some(previews) = &previews {
                previews.image_written(source, key, blob);
            }
        }
    };
    let observer = links.then_some(&observe as &vectorcraft_svg::ImageSourceObserver<'_>);
    for artboard in boards {
        // A chosen artboard's file holds the art over it (#550) and is named after it (#3544).
        let over = artboard.filter(|_| chosen).and_then(|b| doc.artboards.get(b)).map(|a| super::export::art_over(doc, a.rect, &mut renderer));
        let file = ExportOptions { artboard, artboard_title: chosen, ..opts.clone() };
        let mut out = vectorcraft_svg::export_full_observing_image_sources(over.as_ref().unwrap_or(doc), &file, native.as_deref(), observer);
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
        enc.add_setting_notes(out.setting_notes);
        enc.files.push((artboard, if compressed { vectorcraft_svg::compress_bytes(&bytes) } else { bytes }));
    }
    checks.warn(&mut enc.warnings);
    if let Some(previews) = previews {
        previews.warn(&mut enc.warnings);
    }
    // Live type names its fonts; outlines and embedded fonts are the fallback font's.
    if (opts.outline_text || opts.embed_fonts)
        && let Some(w) = crate::cmd::fonts::substitution_warning(doc)
    {
        enc.warnings.push(w);
    }
    enc.warnings.extend(overflow);
    Ok(enc)
}
