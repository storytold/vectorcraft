//! The native format's options: compression, the version to write (older apps read older
//! versions), an embedded preview, and the save options native and `.ai` files share: each
//! artboard to a separate file, Include Linked Files, Embed ICC Profiles and Create
//! PDF-Compatible File.

use std::borrow::Cow;
use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Value, json};
use vectorcraft_color::cms;
use vectorcraft_doc::Document;
use vectorcraft_format::{PREVIEW_SIDE, SaveOptions};
use vectorcraft_render::effects::settle_document_pieces;

use super::super::links::LinkBase;
use super::super::{EngineError, Result, bad};
use super::reader::{Native, Read, Reading, Source};
use super::{Encoded, Format, FormatOption, Note};

/// The options `document.save` and the native encoder read.
pub const OPTIONS: &[FormatOption] = &[
    FormatOption {
        name: "compress",
        ty: "boolean",
        default: "false",
        description: "gzip the file: smaller, not readable as text (saves default to Preferences → File Handling → Use Compression)",
    },
    FormatOption {
        name: "version",
        ty: "integer",
        default: "5",
        description: "the format version to write: 6 (the newest, which only a document with an infinite canvas, a Pucker & Bloat amount past 100% either way or the Mojikumi set GyomatsuYakumonoZenkakuOrHankaku, TsumeGumi or BetaGumi needs), 5 (which VectorCraft 0.25.3 to 0.27 open), or 4, 3, 2 or 1 for older VectorCraft versions (1 and 2 are never compressed; newer features they don't know are lost there; a document with an infinite canvas can't be written below 6). Default: 6 for a document that needs it, else 5",
    },
    FormatOption {
        name: "preview",
        ty: "boolean",
        default: "true",
        description: "embed a PNG preview of the first artboard (at most 1024 pixels on its longer side) for file browsers; false leaves it out (a smaller file)",
    },
    FormatOption {
        name: "precision",
        ty: "integer",
        default: "null",
        description: "round path anchors and handles to this many decimal places, 0 to 9 (a smaller file; colors, transforms and type are kept exactly); null writes them exactly. Only the save that gives it rounds",
    },
    SEPARATE_ARTBOARDS,
    SEPARATE_RANGE,
    INCLUDE_LINKED,
    EMBED_PROFILES,
    FormatOption {
        name: "pdfCompatible",
        ty: "boolean",
        default: "true",
        description: "also carry a PDF of every artboard, for apps that read PDF (a larger file)",
    },
];

const SEPARATE_ARTBOARDS: FormatOption = FormatOption {
    name: "separateArtboards",
    ty: "boolean",
    default: "false",
    description: "also save each artboard (of range) to a file of its own beside this one, <name>-<artboard>.<ext>, holding that artboard and the art on it",
};
const SEPARATE_RANGE: FormatOption = FormatOption {
    name: "range",
    ty: "string",
    default: "null",
    description: "with separateArtboards: the artboards saved separately, 1-based such as \"1-3, 5\", or \"all\" (default)",
};
const INCLUDE_LINKED: FormatOption = FormatOption {
    name: "includeLinked",
    ty: "boolean",
    default: "false",
    description: "keep the linked files' own pixels in the file (they stay linked), not just a preview: the document shows them in full where the files can't be found",
};
const EMBED_PROFILES: FormatOption = FormatOption {
    name: "embedProfiles",
    ty: "boolean",
    default: "true",
    description: "carry the ICC profiles the document is tagged with that were loaded from files (Edit → Assign Profile), so the document keeps them where they aren't installed",
};

/// The save and export options of a `.ai` file (a PDF carrying the native document; its PDF
/// options come on top, see document.exportPdf). Saves always retain every artboard.
pub const AI_OPTIONS: &[FormatOption] = &[
    super::ARTBOARD,
    super::ARTBOARDS,
    super::USE_ARTBOARDS,
    FormatOption {
        name: "range",
        ty: "string",
        default: "null",
        description: "1-based artboards such as \"1-3, 5\", or \"all\": the PDF pages to export, or with separateArtboards the files to save separately",
    },
    SEPARATE_ARTBOARDS,
    INCLUDE_LINKED,
    FormatOption {
        description: "carry the ICC profiles the document is tagged with (Edit → Assign Profile): in the native document those that were loaded from files, so the document keeps them where they aren't installed, and in the editing copy for other apps (editingData) the one assigned for the document's color mode, with a warning when it can't be written",
        ..EMBED_PROFILES
    },
    FormatOption {
        name: "pdfCompatible",
        ty: "boolean",
        default: "true",
        description: "write the artwork as PDF pages that other apps show; false keeps only the native document (smaller, faster; other apps show empty pages)",
    },
    FormatOption {
        name: "compress",
        ty: "boolean",
        default: "true",
        description: "compress the PDF's content and the native document it carries (the PDF option compression.compressText)",
    },
    FormatOption {
        name: "editingData",
        ty: "boolean",
        default: "true",
        description: "also carry an editing copy of the artwork in the form other apps that open .ai files read: layers and sublayers, groups, compound paths, paths, fills and strokes, colors, linear and radial gradients, patterns (one whose tiles aren't a grid, or whose art reaches past the tile, as one repeat of its tiling), swatches, artboards and which one is active, the transparency of objects and layers, objects' opacity masks, clipping groups and layers clipped by a path, embedded images with their pixels, linked images as placed files with a preview (copies of images past 512 MB of image data in all are left out), point type, area type and type on a path as text, and symbols and their instances, with other type, pattern fills in pattern tiles and patterns whose repeat holds more than 20,000 objects, other clipping objects, other symbol instances and live objects as plain filled and stroked paths, freeform gradients as gradient meshes, gradients along or across a stroke as pieces of the stroke filled with linear gradients, gradients of more than 256 stops and radial gradients too narrow for the copy's 4 decimals as their average color, gradients that dither or mix perceptually as classic ones, and gradient stops linked to global process colors as their colors (written only with every artboard, as Preserve Editing is)",
    },
    FormatOption {
        name: "aiVersion",
        ty: "string",
        default: "\"pdf\"",
        description: "pdf (a PDF-compatible .ai carrying the VectorCraft document), 16, 15 or 14 (the same file with its editing copy in the older form of that version, for apps that don't read the newer one: linked images are embedded; in 15 and 14, strokes with a gradient are written as filled outlines; in 14, artboard names are left out too, strokes with a width profile are written as filled outlines, strokes with an Art brush as the brush's art, type with a stroke of its own whose dashes are aligned to corners as its outlines, such strokes on paths and compound paths as filled outlines and gradient meshes with see-through points as their drawn look; in a CMYK document, 16 and 15, as the newer one, also write a stroke with an Art brush in Tints or in Tints and Shades as the brush's art where its RGB or Lab colors would mix to other colors in CMYK; each needs editingData and every artboard, at most 100 and together within 16,381 pt by 16,381 pt: an export refuses a choice that leaves some out, and a save writes them all; an error for a .ait template) or 7 (the legacy, PostScript-form .ai of version 7, which keeps layers, groups, compound paths and clipping groups in apps that read it; one file per artboard, transparent objects opaque; the other .ai options don't apply; an error for a .ait template)",
    },
    FormatOption {
        name: "transparentImages",
        ty: "string",
        default: "\"flatten\"",
        description: "with aiVersion 7, the images version 7 can't hold (see-through pixels, opacity, a blending mode, or a colorize color unless every pixel is black or white): flatten (the default: each becomes an opaque image of itself and the art under it, clipped to where it changes what shows; that art stays as it is) or omit (left out)",
    },
    FormatOption {
        name: "hiddenObjects",
        ty: "string",
        default: "\"layer\"",
        description: "with aiVersion 7, hidden objects, which version 7 can't hide (it hides only layers): layer (the default: each layer's hidden objects in a hidden layer of their own just above it, out of their groups), omit (left out) or visible (shown where they are)",
    },
    FormatOption {
        name: "outlineText",
        ty: "boolean",
        default: "false",
        description: "with aiVersion 7, type as its outlines instead of text (which apps reading the file set in the fonts it names: they need them installed); type the text can't hold (characters outside Windows Latin-1 and the file's Japanese encoding, Japanese characters in a font without kana or without their glyphs, vertical type, ruby, warichu, inline graphics, gradient or pattern fills) and type with rotated characters are always outlines",
    },
];

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct NativeOptions {
    compress: Option<bool>,
    version: Option<u32>,
    preview: Option<bool>,
    precision: Option<Value>,
    include_linked: bool,
    embed_profiles: Option<bool>,
    pdf_compatible: Option<bool>,
}

/// What [`save_options`] leaves to [`encode`] (rendering and encoding take time).
pub(super) struct Extras {
    preview: bool,
    pdf: bool,
}

/// Reads a native file: its JSON, then each image and profile after it into a buffer of its own.
pub(super) fn read(file: Source<'_>, reading: &Reading<'_>) -> Result<Read> {
    let (mut doc, info, mut warnings) = super::load::decode_native(file)?;
    super::wait_for_native_type_fonts(&doc)?;
    warnings.extend(vectorcraft_text::FontDb::global().bind_document_file_fonts(&mut doc));
    let native = Native {
        pdf_compatible: info.pdf_compatible,
        has_preview: info.has_preview,
        old: info.is_old() || super::extension(reading.name) == vectorcraft_format::LEGACY_EXTENSION,
    };
    Ok(Read { native: Some(native), ..Read::of(doc, warnings) })
}

/// The options in `p` for saving `doc`, checked, with the profiles to embed (the preview and PDF
/// are left to [`encode`]).
pub(super) fn save_options(cmd: &str, f: &Format, doc: &Document, p: &Value) -> Result<(SaveOptions, Extras)> {
    let o: NativeOptions = super::encode::options(f, p)?;
    // Pretty or compact is decided by [`encode_to`] on the document it writes.
    let mut so = SaveOptions {
        compress: o.compress.unwrap_or(false),
        version: o.version.unwrap_or_else(|| vectorcraft_format::version_for(doc)),
        include_linked: o.include_linked,
        precision: o.precision.map(|v| precision(cmd, &v)).transpose()?,
        settle_groups: Some(settle_document_pieces),
        ..SaveOptions::default()
    };
    if o.embed_profiles.unwrap_or(true) {
        so.profiles = embedded_profiles(doc);
    }
    so.check().map_err(|e| bad(cmd, e.to_string()))?;
    let pdf = o.pdf_compatible.unwrap_or(true);
    so.pdf_compatible = Some(pdf);
    Ok((so, Extras { preview: o.preview.unwrap_or(true), pdf }))
}

/// The `precision` option `v`: a whole number of decimal places, 0 to
/// [`vectorcraft_format::MAX_PRECISION`]. Any other value, a string included, gets the range message.
fn precision(cmd: &str, v: &Value) -> Result<u8> {
    let (key, min, max) = ("precision", 0u8, vectorcraft_format::MAX_PRECISION);
    if let Some(x) = v.as_f64()
        && x.fract() == 0.0
        && (f64::from(min)..=f64::from(max)).contains(&x)
    {
        return Ok(x as u8);
    }
    let x = v.as_f64().map_or_else(|| v.to_string(), |x| x.to_string());
    Err(bad(cmd, format!("`{key}` must be a whole number between {min} and {max} (got {x})")))
}

/// The warning of a file whose version can't hold a Pucker & Bloat amount of the document.
const PUCKER_BLOAT_LIMITED: &str =
    "the file's version can't hold Pucker & Bloat amounts past 100% either way: they are saved at 100%, and their art changes shape";
/// The warning of a file whose version can't hold a Color Halftone radius of the document.
const HALFTONE_LIMITED: &str =
    "the file's version can't hold Color Halftone radii under 4 pt or over 127 pt: they are saved at 4 pt or 127 pt, and their dots change size";

/// The warning of a file with something beyond the canvas, which opening it removes or resets.
pub const BEYOND_CANVAS: &str = "the document has objects, artboards, guides, a ruler origin or the center of the drawing area beyond the canvas: they are removed or reset when the file is opened again";
/// The warning of a file whose version can't hold a Mojikumi set of the document.
const MOJIKUMI_LIMITED: &str = "the file's version can't hold the Mojikumi sets GyomatsuYakumonoZenkakuOrHankaku, TsumeGumi and BetaGumi: their type is saved with the closest set that version has, and its spacing changes";

/// The warning of a file with type whose own fill or stroke opacity VectorCraft 0.27 does not know.
pub const SEE_THROUGH_TYPE: &str = "VectorCraft 0.27 and earlier show type with a fill or stroke opacity below 100% as opaque when they open this file, and can drop the opacity when they save it";
/// The warning of a file with Warichu whose Line Breaking Options VectorCraft 0.27 does not know.
pub const WARICHU_BREAKS: &str =
    "VectorCraft 0.27 and earlier ignore the Line Breaking Options of Warichu when they open this file, and can drop them when they save it";

/// The warning of a file with a smooth gradient midpoint, which VectorCraft 0.27 does not know.
pub const SMOOTH_MIDPOINTS: &str = "VectorCraft 0.27 and earlier mix gradients with Smooth midpoints in straight lines when they open this file, and can drop the setting when they save it";
/// The warning of a file with a brush that follows the width profile of its stroke, which VectorCraft
/// 0.27 does not know.
pub const BRUSH_PROFILE: &str = "VectorCraft 0.27 and earlier draw brushes that follow the stroke's width profile at the brush's own size when they open this file, and can drop the setting when they save it";
/// The warning of a file with an envelope that keeps the weight of its strokes, which VectorCraft 0.27
/// does not know.
pub const ENVELOPE_STROKES: &str = "VectorCraft 0.27 and earlier bend the strokes in envelopes that keep their stroke weight when they open this file, and can drop the setting when they save it";
/// The warning of a file with a blend whose options for strokes VectorCraft 0.27 does not know.
pub const BLEND_STROKES: &str = "VectorCraft 0.27 and earlier ignore Fill to Stroke as Rings and Blend Stroke Edges when they open this file, and can drop them from its blends when they save it";
/// The warning of a file with a Repeater whose hex grid VectorCraft 0.27 does not know.
pub const HEX_GRID: &str = "VectorCraft 0.27 and earlier can draw Repeaters with a hex grid differently when they open this file, and can drop the grid from them and from Repeater styles when they save it";
/// The warning of a file with a mockup, which VectorCraft 0.27 does not know.
pub const MOCKUP: &str =
    "VectorCraft 0.27 and earlier open the mockups in this file as plain groups, and can drop the mockup settings when they save it";
/// The warning of a file with a paragraph style whose character attributes VectorCraft 0.27 does not
/// know.
pub const PARAGRAPH_CHARACTERS: &str =
    "VectorCraft 0.27 and earlier ignore the character attributes of paragraph styles when they open this file, and can drop them when they save it";

/// The warning of a file with a character style that sets an attribute VectorCraft 0.27 does not know.
pub const CHARACTER_STYLES: &str = "VectorCraft 0.27 and earlier can't apply the character styles in this file that set a fill or stroke opacity, the Line Breaking Options of Warichu or a PostScript font name";

/// A warning for each kind of effect or paragraph setting that the version of a file can't hold, one
/// for each kind of setting that earlier apps drop, and one for what lies beyond the canvas.
fn limited_warnings(limited: vectorcraft_format::Limited) -> Vec<&'static str> {
    let vectorcraft_format::Limited { beyond_canvas, pucker_bloat, halftone_radius, mojikumi, late_type, late_values } = limited;
    let vectorcraft_doc::LateType { see_through, warichu_breaks } = late_type;
    let vectorcraft_doc::LateValues {
        smooth_midpoints,
        brush_profile,
        envelope_strokes,
        blend_strokes,
        hex_grid,
        mockup,
        paragraph_characters,
        character_styles,
    } = late_values;
    let kinds = [
        (beyond_canvas, BEYOND_CANVAS),
        (pucker_bloat, PUCKER_BLOAT_LIMITED),
        (halftone_radius, HALFTONE_LIMITED),
        (mojikumi, MOJIKUMI_LIMITED),
        (see_through, SEE_THROUGH_TYPE),
        (warichu_breaks, WARICHU_BREAKS),
        (smooth_midpoints, SMOOTH_MIDPOINTS),
        (brush_profile, BRUSH_PROFILE),
        (envelope_strokes, ENVELOPE_STROKES),
        (blend_strokes, BLEND_STROKES),
        (hex_grid, HEX_GRID),
        (mockup, MOCKUP),
        (paragraph_characters, PARAGRAPH_CHARACTERS),
        (character_styles, CHARACTER_STYLES),
    ];
    kinds.into_iter().filter(|(on, _)| *on).map(|(_, text)| text).collect()
}

/// `Ok` holds the native bytes and the warnings of [`limited_warnings`].
/// `Err` means no native data could be serialized.
pub(in crate::cmd) type SavedAttachment = std::result::Result<(Vec<u8>, Vec<&'static str>), vectorcraft_format::FormatError>;

/// Serialize editing data and report what opening it changes, here or in earlier apps.
pub(in crate::cmd) fn save_attachment(doc: &Document, options: &SaveOptions) -> SavedAttachment {
    let mut bytes = Vec::new();
    let limited = vectorcraft_format::save_to(doc, options, &mut bytes)?;
    Ok((bytes, limited_warnings(limited)))
}

/// The `.vectorcraft` file of `doc` with the options in `p`, with a note for the placed documents
/// (and with Include Linked Files the linked images) of which it holds only the previews, and for
/// each kind of effect setting that its version can't hold. The document's links are looked for from
/// `base`.
pub(super) fn encode(cmd: &str, f: &Format, doc: &Document, p: &Value, base: LinkBase<'_>) -> Result<Encoded> {
    let mut out = Vec::new();
    let warnings = encode_to(cmd, f, doc, p, base, &mut out)?;
    Ok(Encoded::one_with_notes(out, warnings.into_iter().map(Note::loss).collect()))
}

/// `doc` as a file in the native format `f` holds it: without its edit modes, and for a template
/// flagged so that opening it starts a new untitled document.
fn document_for<'a>(doc: &'a Document, f: &Format) -> Cow<'a, Document> {
    let doc = doc.without_edit_modes();
    if f.id != "template" {
        return doc;
    }
    let mut template = doc.into_owned();
    template.template = true;
    Cow::Owned(template)
}

/// [`encode`], written to `w` as it is made ([`vectorcraft_format::save_to`]: give it a buffered
/// writer) → its warnings.
pub(super) fn encode_to(cmd: &str, f: &Format, doc: &Document, p: &Value, base: LinkBase<'_>, w: impl std::io::Write) -> Result<Vec<String>> {
    let _output = vectorcraft_doc::placed_document::OutputReads::begin();
    let _layouts = vectorcraft_text::OutputLayouts::begin();
    let doc = &*document_for(doc, f);
    let (mut so, extras) = save_options(cmd, f, doc, p)?;
    // Include Linked Files keeps placed documents' files; older versions get their art. Without it a
    // linked image is saved as a link with its preview whether or not its file is found.
    let includes_files = so.include_linked && so.version >= vectorcraft_format::PLACED_SINCE;
    let (full, mut warnings) = if so.version < vectorcraft_format::PLACED_SINCE {
        crate::cmd::place::document::editable_documents(doc, base, so.include_linked)
    } else if includes_files {
        crate::cmd::place::document::included_documents(doc, base)
    } else {
        (Cow::Borrowed(doc), Vec::new())
    };
    let _reads = full.use_prepared_placed_reads();
    // With a precision, the preview and PDF show the rounded art the file holds.
    let drawn = match so.precision {
        Some(decimals) if extras.preview || extras.pdf => Cow::Owned(rounded(&full, so.version, decimals)),
        _ => Cow::Borrowed(full.as_ref()),
    };
    if extras.preview {
        so.preview = preview_png(&drawn)?;
    }
    if extras.pdf && !drawn.artboards.is_empty() {
        // Every artboard as PDF pages (no editing data: the file is the native document), dated by
        // the document's File Info, so the same document and dates give the same bytes.
        let at = drawn.metadata.modified.or(drawn.metadata.created);
        so.pdf = Some(super::pdf::encode_at(cmd, &drawn, &json!({ "range": "all", "preserveEditing": false }), base, at)?.0);
    }
    drop(drawn);
    let native = match full {
        Cow::Owned(full) if includes_files => {
            // Include available bytes without replacing missing, relinkable placed objects.
            Cow::Owned(crate::cmd::place::document::with_files_of(doc, &full))
        }
        other => other,
    };
    if includes_files {
        crate::cmd::place::document::warn_links_not_included(&native, &mut warnings);
    }
    // Without an Export for Screens folder outside the read roots.
    let native = super::access::for_native_file(&native, so.include_linked);
    so.pretty = so.pretty_fits(&native);
    let limited = vectorcraft_format::save_to(&native, &so, w).map_err(|e| bad(cmd, e.to_string()))?;
    warnings.extend(limited_warnings(limited).into_iter().map(str::to_owned));
    Ok(warnings)
}

/// `doc` with its path geometry rounded to `decimals` places, as [`vectorcraft_format::save_to`]
/// writes it for `version`: placed documents, those in the stored brushes' art included, become
/// groups of their art for older versions.
fn rounded(doc: &Document, version: u32, decimals: u8) -> Document {
    let mut d = doc.clone();
    if version < vectorcraft_format::PLACED_SINCE {
        vectorcraft_format::placed_as_groups_settled(&mut d, settle_document_pieces);
    }
    d.round_geometry(decimals.min(vectorcraft_format::MAX_PRECISION));
    d
}

/// The ICC files of the profiles `doc` is tagged with that were loaded from files (the built-in
/// ones are there wherever VectorCraft runs).
fn embedded_profiles(doc: &Document) -> BTreeMap<String, Vec<u8>> {
    [&doc.color_profiles.rgb, &doc.color_profiles.cmyk]
        .into_iter()
        .flatten()
        .filter_map(|name| cms::profile(name).filter(|p| !p.builtin))
        .filter_map(|p| Some((p.name.clone(), cms::icc_bytes(&p.name).ok()?.to_vec())))
        .collect()
}

/// Most profiles read from one file.
const MAX_PROFILES: usize = 8;

/// Make the profiles a file carries available (those not installed here), named as in the file →
/// a warning per profile that can't be used. A profile the document's own file carried
/// ([`cms::register_document_icc`], named with its digest) is registered as the document's again
/// and kept with `doc`, as is a carried profile `doc` is tagged with that another open document
/// has.
pub(super) fn install_profiles(doc: &mut Document, profiles: BTreeMap<String, Vec<u8>>) -> Vec<String> {
    let cannot = |name: &str, e: cms::CmsError| format!("the colour profile “{name}” the file carries can't be used: {e}");
    // A document is tagged with an RGB and a CMYK profile at most: more is junk.
    let warnings = profiles
        .into_iter()
        .take(MAX_PROFILES)
        .filter_map(|(name, icc)| {
            if cms::document_profile_name(&name).is_some() {
                return match cms::register_document_icc(&icc, &name) {
                    Ok((_, owner)) => {
                        doc.profile_owners.extend(owner);
                        None
                    }
                    Err(e) => Some(cannot(&name, e)),
                };
            }
            if cms::profile(&name).is_some() {
                return None;
            }
            cms::register_icc(&icc, Some(name.clone())).err().map(|e| cannot(&name, e))
        })
        .collect();
    // A file saved without its profiles may be tagged with one that only another open document
    // carries. The name holds the digest of the bytes, so it is the same profile.
    let tags = [doc.color_profiles.rgb.as_deref(), doc.color_profiles.cmyk.as_deref()];
    let owners = super::super::colormgmt::carried_owners(tags);
    doc.profile_owners.extend(owners);
    warnings
}

/// Check AI options even when chosen PDF pages omit the native editing attachment.
pub(super) fn ai_options(cmd: &str, f: &Format, doc: &Document, p: &Value) -> Result<SaveOptions> {
    let mut q = p.clone();
    if let Some(o) = q.as_object_mut() {
        // AI carries the current native format without a separate preview. Its compression
        // and PDF-content flags are still validated as booleans. Its coordinates are written exactly.
        o.retain(|k, _| !matches!(k.as_str(), "version" | "preview" | "precision"));
        if o.get("pdfCompatible").is_some_and(Value::is_null) {
            o.remove("pdfCompatible");
        }
    }
    let (mut so, _) = save_options(cmd, f, doc, &q)?;
    so.pretty = false;
    so.compress = false; // The PDF compresses its editing attachment.
    Ok(so)
}

/// The native document an AI file carries and its warnings. Links are looked for from `base`.
pub(super) fn ai_native(cmd: &str, doc: &Document, so: &SaveOptions, base: LinkBase<'_>) -> Result<(Vec<u8>, Vec<String>)> {
    let (native, mut warnings) = if so.include_linked {
        let (full, mut warnings) = crate::cmd::place::document::included_documents(doc, base);
        let native = match full {
            Cow::Borrowed(d) => Cow::Borrowed(d),
            // Include available files, retaining placed objects even when their files
            // are missing. Only drawn output substitutes unlinked preview images.
            Cow::Owned(full) => Cow::Owned(crate::cmd::place::document::with_files_of(doc, &full)),
        };
        crate::cmd::place::document::warn_links_not_included(&native, &mut warnings);
        (native, warnings)
    } else {
        (Cow::Borrowed(doc), Vec::new())
    };
    // Without an Export for Screens folder outside the read roots.
    let native = super::access::for_native_file(&native, so.include_linked);
    let (bytes, limited) = save_attachment(&native, so).map_err(|e| bad(cmd, e.to_string()))?;
    warnings.extend(limited.into_iter().map(str::to_owned));
    Ok((bytes, warnings))
}

/// The first artboard (else the art) as a PNG fitted into [`PREVIEW_SIDE`] pixels and compressed at
/// the fast zlib effort (`None`: nothing to show).
pub(crate) fn preview_png(doc: &Document) -> Result<Option<Vec<u8>>> {
    vectorcraft_render::encode::first_artboard(doc, PREVIEW_SIDE)
        .map(|img| img.to_png_with(craft_image_codecs::PngCompression::Fast))
        .transpose()
        .map_err(EngineError::Other)
}

/// [`preview_png`] fitted into [`vectorcraft_format::PREVIEW_MAX`] pixels, for the thumbnails kept with
/// library items (graphics, patterns and text). It shows pure CMYK black in the color of its ink, also
/// when the canvas and the picture saved in a file show it as RGB black.
pub(crate) fn small_preview_png(doc: &Document) -> Result<Option<Vec<u8>>> {
    let opts = vectorcraft_render::RenderOptions { rich_black: false, ..vectorcraft_render::RenderOptions::for_region_preview(false) };
    vectorcraft_render::encode::first_artboard_with(doc, vectorcraft_format::PREVIEW_MAX, opts)
        .map(|img| img.to_png())
        .transpose()
        .map_err(EngineError::Other)
}

/// `p` with `compress` from the Use Compression preference when it doesn't say (saves only;
/// exports and serializing write what they're told).
pub fn with_compression_pref(prefs: &crate::Prefs, p: &Value) -> Value {
    let mut q = if p.is_object() { p.clone() } else { Value::Object(Default::default()) };
    if let Some(o) = q.as_object_mut()
        && o.get("compress").is_none_or(Value::is_null)
        // Older versions can't read compressed files: those saves stay plain.
        && o.get("version").and_then(Value::as_u64).is_none_or(|v| v >= u64::from(vectorcraft_format::COMPRESSED_SINCE))
    {
        o.insert("compress".into(), Value::Bool(prefs.use_compression));
    }
    q
}
