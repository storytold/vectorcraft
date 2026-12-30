//! PDF export settings for every PDF path (`document.export {format: pdf}`, Export for Screens,
//! `document.exportPdf` and the Save PDF dialog): presets (built-in and saved), the options parsed
//! over them, the warnings that come back, and `document.pdfSettings` (the dialog's Summary).

use std::borrow::Cow;
use std::rc::Rc;
use std::sync::Arc;

use craft_geom::PathData;
use serde::Deserialize;
use serde_json::{Value, json};
use vectorcraft_color::cms;
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Node, NodeKind, open_fills};
use vectorcraft_pdf::{
    APP, ActiveProfiles, Overprint, PdfError, PdfOptions, PdfPreset, PdfSettings, Standard, THUMBNAIL_SIZE, Thumbnail, default_preset_name,
    leaves_out_bleed, page_bleed,
};
use vectorcraft_render::RenderOptions;
use vectorcraft_render::effects::clip_outline;
use vectorcraft_render::effects::stroke::{STROKE_OUTLINE_LOBES, with_lobe_fallback};

use super::super::flatten::{
    FlattenOptions, GAPS_COVERED, GRADIENTS_RASTERIZED, OutputNotes, SPOTS_IN_PROCESS, flatten_document_noting_in, live_instance_warning,
    see_through_images,
};
use super::super::links::{LinkBase, LinkPaths};
use super::super::rasterfx::MovedImages;
use super::super::{CommandSpec, Result, Session, always, bad, bool_or, cmd, has_doc, recorded_switch_or, str_param, switch_or, text_param};
use super::{ArtboardPick, FormatOption, Note, note_texts, write_or_return};
use crate::EngineError;

const C: &str = "document.exportPdf";

/// The PDF options `document.formats` lists; `document.exportPdf` documents every field.
pub(crate) const OPTIONS: &[FormatOption] = &[
    super::ARTBOARD,
    super::ARTBOARDS,
    super::RANGE,
    super::USE_ARTBOARDS,
    FormatOption {
        name: "preset",
        ty: "string",
        default: "\"VectorCraft Default\"",
        description: "the PDF preset the other options apply over (built-in or saved: pdf.preset.list)",
    },
    FormatOption {
        name: "standard",
        ty: "string",
        default: "\"none\"",
        description: "none | pdfA2b | pdfX1a | pdfX3 | pdfX4 (choosing one sets the compatibility it allows; see document.exportPdf)",
    },
    FormatOption {
        name: "compatibility",
        ty: "string",
        default: "\"1.7\"",
        description: "PDF version: 1.3 (transparency flattened) | 1.4 | 1.5 | 1.6 | 1.7 | 2.0 (a pdfA2b file at 1.4 with a page longer than 14,400 pt is written as 1.6, with a UserUnit as at 1.6, and a warning; see document.exportPdf)",
    },
    FormatOption {
        name: "preserveEditing",
        ty: "boolean",
        default: "true",
        description: "embed the native document and preserve off-artboard artwork for compatible editors (the default preset's choice)",
    },
    FormatOption { name: "thumbnails", ty: "boolean", default: "false", description: "each page drawn as a /Thumb image, 106 px on its long side" },
    FormatOption {
        name: "fastWebView",
        ty: "boolean",
        default: "false",
        description: "a linearized file: the first page shows while the rest downloads",
    },
    FormatOption {
        name: "viewAfterSaving",
        ty: "boolean",
        default: "false",
        description: "in the desktop app's document.exportPdf, the written file opens in the system viewer",
    },
    FormatOption { name: "compression", ty: "object", default: "null", description: "{color, gray, mono, compressText} (see document.exportPdf)" },
    FormatOption { name: "marks", ty: "object", default: "null", description: "printer's marks (see document.exportPdf)" },
    FormatOption {
        name: "bleed",
        ty: "object",
        default: "null",
        description: "{useDocument, top, bottom, left, right} in points. The bleed (BleedBox) extends the page beyond its artboard (TrimBox). The export warns if PDF/X omits document bleed or if the measured bounds of artwork centered on another artboard reach the bleed without crossing the trim. On sides with more than 0.5 pt of bleed, it also warns if objects reach within 0.5 pt of the trim edge but stop more than 0.5 pt before the bleed edge.",
    },
    FormatOption {
        name: "output",
        ty: "object",
        default: "null",
        description: "colour conversion to a destination profile, ICC profiles, output intent and Trapped (see document.exportPdf)",
    },
    FormatOption {
        name: "advanced",
        ty: "object",
        default: "null",
        description: "{fontSubsetPercent, outlineText (false: real text in embedded subset fonts), overprint}",
    },
    FormatOption {
        name: "security",
        ty: "object",
        default: "null",
        description: "passwords and permissions (the file is encrypted: RC4 40-bit at 1.3, RC4 128-bit at 1.4–1.5, AES-128 at 1.6, AES-256 at 1.7/2.0)",
    },
    FormatOption {
        name: "includeNonPrinting",
        ty: "boolean",
        default: "false",
        description: "keep the layers whose Print option is off (left out otherwise, unless createLayers)",
    },
    FormatOption {
        name: "longPagesInPoints",
        ty: "boolean",
        default: "true",
        description: "a page with a side longer than 14,400 pt (200 in) is written at its size in points, without a UserUnit, at every PDF version, in files without a standard (PDF/A files keep the UserUnit); false writes it with a UserUnit from PDF 1.6 on",
    },
    FormatOption {
        name: "createLayers",
        ty: "boolean",
        default: "false",
        description: "layers and sublayers as PDF layers (optional content groups with their visibility, print state and lock, sublayers listed under their layers; PDF 1.5 or later)",
    },
    FormatOption {
        name: "tagged",
        ty: "boolean",
        default: "false",
        description: "a tagged PDF: a structure tree with one paragraph for each type object that draws content, in reading order, an element for each link, and everything else marked as an artifact (PDF 1.4 or later). PDF presets don't keep it; null is refused",
    },
    FormatOption {
        name: "flattenerPreset",
        ty: "string",
        default: "\"\"",
        description: "the flattener preset PDF 1.3 files (PDF/X-1a and PDF/X-3 too) flatten transparency with: empty (High Resolution), high, medium, low or a saved one",
    },
    FormatOption {
        name: "flattener",
        ty: "object",
        default: "null",
        description: "object.flattenTransparency preset fields over flattenerPreset. Export trimming follows the General preference",
    },
];

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "document.exportPdf",
            "Export PDF",
            [],
            None,
            "{path?, preset?: \"VectorCraft Default\" (built-in or saved: pdf.preset.list), artboard? | artboards?: [i…] | range?: \"1-3, 5\" (1-based; default all, one page each), useArtboards?: true (false: one page, the bounds of the visible art the page draws (non-printing layers left out unless includeNonPrinting or createLayers keeps them), as document.export writes it; artboard, artboards and range are then ignored, Preserve Editing is left out (with a warning when it is on), and a document with no visible art is refused), standard?: none|pdfA2b|pdfX1a (CMYK, grey and spot colours only: colours and images converted to output.destination or the CMYK output intent, untagged; transparency flattened with flattenerPreset; PDF 1.3)|pdfX3 (colours ICC-tagged, CMYK in the output intent's profile as DeviceCMYK; transparency flattened; PDF 1.3)|pdfX4 (transparency and layers kept; colours ICC-tagged, CMYK in the output intent's profile as DeviceCMYK; PDF 1.6 at most) (PDF/X: a /GTS_PDFX output intent, by default the CMYK profile in effect, embedded; TrimBox, Trapped, GTS_PDFXVersion, title and dates; fonts embedded or outlined), compatibility?: 1.3 (no transparency: it is flattened with flattenerPreset, without the layers the file leaves out; images keep no see-through pixels)|1.4|1.5|1.6|1.7 (default)|2.0 (choosing a standard sets its version: 1.7 for pdfA2b, 1.6 for pdfX4, 1.3 for pdfX1a and pdfX3, which write 1.4 as 1.3 too; pdfA2b refuses 1.3; in pdfA2b files, and with longPagesInPoints: false, a page with a side longer than 14,400 pt keeps its size with a UserUnit from 1.6 on: 1.5 is then written as 1.6, with 1.5's encryption, and so is 1.4 in pdfA2b files, with a warning; PDF/X files and other 1.3 and 1.4 files write it in points, and 1.3 and 1.4 (pdfX1a and pdfX3 too) refuse a page past 32,767 pt whose size or art needs a real number past 32,767; a page whose short side is 3 pt or longer but would be under 3 units at that UserUnit gets a smaller one that keeps the short side at 3 units; a warning gives each such page's size), longPagesInPoints?: true (such a page is written at its size in points, without a UserUnit, at every version, and 1.5 stays 1.5, in files without a standard (PDF/A files keep the UserUnit); apps that keep to the limit cut it to 200 in; false: the UserUnit as above, with a warning that names this option), preserveEditing? (on in VectorCraft Default: the native document as an embedded file, which document.open restores, plus an editing copy for compatible editors when artwork extends outside the artboards; choosing a standard turns it off, a standard refuses it), thumbnails? (each page drawn as a /Thumb image, 106 px on its long side), fastWebView? (a linearised file: the first page shows while the rest downloads; it stays linearised when encrypted), viewAfterSaving? (the app opens the written file), createLayers? (each layer and sublayer but template layers as a PDF layer, an optional content group listed under its layer's: hidden layers off, non-printing ones /PrintState /OFF, locked ones locked; needs 1.5 or later; they reopen as layers; choosing pdfX1a or pdfX3 turns it off; they refuse it), includeNonPrinting? (keep layers whose Print option is off; left out by default unless createLayers), tagged?: false (true: a tagged PDF, a structure tree with one /P paragraph for each type object that draws content in reading order (pages in order, each from the bottom of the stack to the top, threaded frames together) and everything else marked as an artifact; no heading levels; type written as outlines, or painted with a brush or a pattern written as its tiles, keeps its characters as the paragraph's /ActualText; PDF 1.3, pdfX1a and pdfX3 refuse it; a PDF preset doesn't keep it; null is refused), flattenerPreset?: \"\" (High Resolution) | high | medium | low | a saved preset (flattener.presets.list): what PDF 1.3 files flatten transparency with, flattener?: {preset fields of object.flattenTransparency over it} (export trimming follows the General preference), compression?: {color?, gray?: {downsample: none|average|subsample|bicubic, ppi: 300, abovePpi: 450, compression: none|zip|jpeg|jpeg2000|auto, quality: minimum|low|medium|high|maximum}, mono?: {downsample, ppi: 1200, abovePpi: 1800, compression: none|ccittG3|ccittG4|zip|runLength} (black-and-white images), compressText?: true} (images above abovePpi are resampled to ppi; auto keeps JPEGs JPEG, the others lossless; JPEG needs opaque images; none, jpeg2000, CCITT and runLength are written as ZIP with a warning), marks?: {trim, registration, colorBars, pageInfo, kind: roman|japanese, weight: 0.25 (trim marks and targets), offset: 6 (pt from the artboard, at least the bleed)} (printer's marks in [Registration], every plate: trim marks, registration targets mid-side, CMYK/spot/black-tint colour bars on top, page information (title, artboard, date UTC) below), bleed?: {useDocument (the document's bleed, document.setup), top, bottom, left, right} (pt; art in the bleed is kept; a PDF/X file with no bleed on a side where the document's bleed has one comes back with a warning, and so does a count of the visible objects that reach the trim edge (within 0.5 pt) on a side with a bleed greater than 0.5 pt but end more than 0.5 pt before the bleed edge. The export also warns if the measured bounds of artwork centered on another artboard reach the bleed without crossing the trim; layers that don't print are left out unless includeNonPrinting, and art and boxes are written unchanged). Each page: TrimBox = artboard, BleedBox = artboard + bleed, MediaBox = that + the marks' room (art clipped to the BleedBox), output?: {conversion: none (default)|destination (every colour into the destination profile's model, CMYK or RGB, also colours of that model in another profile)|preserveNumbers (only colours of the other model and Lab; those in the destination's model keep their numbers) (grey stays grey; images are converted too, and with destination and an sRGB destination a gray or RGB image tagged with an ICC profile is converted from it and written untagged; with destination and a CMYK destination, or another RGB one images are converted to (not when colours are ICC-tagged), an RGB image tagged with one is converted from it through sRGB; with preserveNumbers (and pdfX1a) an RGB image tagged with a profile is converted from it to sRGB or through sRGB to the destination, and a gray one is converted from it in an sRGB destination, and a CMYK image with a different profile is converted to the CMYK destination and the source profile is removed; untagged CMYK images and images already in the CMYK destination's profile keep their values; a malformed CMYK profile or one that cannot be used with the selected intent leaves the values unchanged and produces a warning (the warning also reports when the PDF version cannot embed the source profile); any other image whose colors are converted (a CMYK image, an RGB one going to a CMYK destination, or with destination to an RGB one other than sRGB) but whose pixels can't be decoded or written that way is left out with a warning; printer's marks are not), destination: profile name (edit.colorSettings lists them; default: the document's profile for its colour mode), profiles: none (device colours; images are written without the ICC profiles they carry, a JPEG without its ICC_PROFILE segments, but in PDF/A, pdfX3 and pdfX4)|all|destination|taggedSource (documents assigned a profile: edit.assignProfile)|default (not set, the default; \"default\" unsets a preset's value, null keeps it: device colours, and gray and RGB images keep the profiles they carry, but in pdfX1a) (ICC-based colours: CMYK with the destination or document CMYK profile, RGB as sRGB, grey with the sRGB tone curve; PDF/A, pdfX3 and pdfX4 always, whatever profiles says, but in pdfX3 and pdfX4 CMYK colors in the profile of a CMYK output intent are DeviceCMYK, and with none and a CMYK output intent pdfX3 and pdfX4 write every CMYK color as DeviceCMYK, unless colors are converted to a CMYK destination of another profile; a CMYK image that keeps its numbers carries the CMYK profile it embeds with all and taggedSource, and in PDF/A, pdfX3 and pdfX4 unless destination, never in pdfX1a, nor when CMYK colors are DeviceCMYK and either its profile is the output intent's or profiles is none), outputIntent: profile name (embedded as the catalog's /GTS_PDFX output intent; a name that isn't a profile is only named, which pdfX1a and pdfX3 allow only with a registry and pdfX4 refuses; pdfX1a needs a CMYK one), outputCondition, outputConditionId (default: outputIntent; FOGRA51 or FOGRA52 for the built-in profiles computed from that data, with registry http://www.color.org unless registry is given), registry, trapped (/Trapped /True; /False when an output intent is written)} (PDF/A files keep their own output intent), advanced?: {fontSubsetPercent: 100 (below 100 is accepted with a warning: fonts are always embedded as subsets), outlineText: false (type as real, selectable and searchable text in embedded subset fonts with a ToUnicode map; fonts whose licence forbids embedding, or allows only whole fonts, stay outlines with a warning; true: every glyph as an outline), overprint: preserve (overprinting fills and strokes set /OP /op true, /OPM 1; white ones not linked to a spot swatch at a tint above 0% knock out with document.setup discardWhiteOverprint)|discard (they knock out)}, security?: {openPassword, permissionsPassword, printing: none|low|high, changes: none|pages|forms|comments|any, copy, screenReader, plaintextMetadata}, acknowledgeLoss?: bool (write over the file the document was read from although reading it left things out), format?: \"pdf\"} → {path, bytes, warnings}; no path → {dataBase64, bytes, warnings}. The options apply over the preset (null keeps its value); options accepted but not applied yet come back as warnings; a standard with a PDF version it doesn't allow and a password with a standard are refused, and so is a PDF/X file that would still break its standard (transparency the flattener left, RGB in pdfX1a, a font not embedded) or a PDF 1.3 file with transparency left. document.export {format: pdf} takes the same options. A format other than pdf, a key PDF doesn't take, and an unknown key inside one of the option objects, are refused. Under automation read roots, a PDF that carries the native document (preserveEditing on, every artboard, useArtboards not false) is refused, before any file is written, while the document links a JavaScript file outside them (svgInteractivity; a URL is not checked)",
            has_doc,
            export_pdf
        ),
        cmd!(
            query "document.pdfSettings",
            "PDF Settings",
            [],
            None,
            "{preset?, includeDocument?: false, …options of document.exportPdf} → {settings (the preset with the options applied), tagged (included when true), presets: [name…], changed: [{option: \"compression.compressText\", value}] (what differs from the preset, including tagged when true), warnings}; includeDocument also exports the active document in memory (one page of the art's bounds with useArtboards: false) and adds its warnings (knockout groups approximated, effects left out…). A key PDF doesn't take, and an unknown key inside one of the option objects, are refused",
            always,
            pdf_settings
        ),
    ]
}

/// Every preset name: the built-in ones, then the saved ones ([`crate::Prefs::pdf_presets`]).
pub fn presets(s: &Session) -> Vec<String> {
    names(&s.prefs.pdf_presets)
}

/// The built-in preset names, then those of `saved`.
fn names(saved: &[PdfPreset]) -> Vec<String> {
    vectorcraft_pdf::builtin_presets(APP).into_iter().map(|p| p.name).chain(saved.iter().map(|p| p.name.clone())).collect()
}

/// The preset `name` names: a built-in one (any case; `default` is the app default) or one of
/// `saved`.
pub fn find_preset(name: &str, saved: &[PdfPreset]) -> Option<PdfPreset> {
    vectorcraft_pdf::builtin_preset(name, APP).or_else(|| saved.iter().find(|p| p.name.eq_ignore_ascii_case(name.trim())).cloned())
}

fn preset(cmd: &str, name: &str, saved: &[PdfPreset]) -> Result<PdfSettings> {
    find_preset(name, saved)
        .map(|p| p.settings)
        .ok_or_else(|| bad(cmd, format!("unknown PDF preset `{name}` (presets: {})", names(saved).join(", "))))
}

/// The settings of the preset `p` names (default: [`default_preset_name`]), before `p`'s options.
pub fn preset_settings(cmd: &str, p: &Value, saved: &[PdfPreset]) -> Result<PdfSettings> {
    let default = default_preset_name(APP);
    preset(cmd, text_param(p, "preset", cmd)?.unwrap_or(&default), saved)
}

/// Merge `over` into `base`: objects key by key (recursively), `null` keeps the base (the
/// preset's value), anything else replaces.
pub(crate) fn merge(base: &mut Value, over: &Value) {
    match (base, over) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, v) in o.iter().filter(|(_, v)| !v.is_null()) {
                merge(b.entry(k.as_str()).or_insert(Value::Null), v);
            }
        }
        (b, o) => *b = o.clone(),
    }
}

/// A writer error as an engine error: bad settings are bad params of `cmd`.
pub(crate) fn pdf_error(cmd: &str, e: PdfError) -> EngineError {
    match e {
        PdfError::BadSetting(_) | PdfError::Unsupported(_) => bad(cmd, e.to_string()),
        PdfError::Cancelled => EngineError::Cancelled,
        e => EngineError::Other(e.to_string()),
    }
}

/// The settings `p` asks for: its preset (built-in or one of `saved`; default
/// [`default_preset_name`]) with `p`'s options applied over it. Choosing another standard turns
/// Preserve Editing off, the layers off where it has none, and sets the latest compatibility it
/// allows, unless `p` asks for those. Checked as a preset is
/// ([`PdfSettings::check_values`]): profiles that aren't there pass. Keys that aren't PDF options
/// (path, format…) are ignored.
pub fn resolve(cmd: &str, p: &Value, saved: &[PdfPreset]) -> Result<PdfSettings> {
    let base = preset_settings(cmd, p, saved)?;
    if !p.is_object() {
        return Ok(base);
    }
    let mut v = serde_json::to_value(&base).map_err(|e| EngineError::Other(e.to_string()))?;
    merge(&mut v, p);
    let mut s = PdfSettings::deserialize(&v).map_err(|e| bad(cmd, format!("PDF options: {e}")))?;
    let unasked = |key: &str| p.get(key).is_none_or(Value::is_null);
    if s.standard != base.standard {
        if s.standard != Standard::None && unasked("preserveEditing") {
            s.preserve_editing = false;
        }
        if !s.standard.allows_layers() && unasked("createLayers") {
            s.create_layers = false;
        }
        if !s.standard.allows(s.compatibility) && unasked("compatibility") {
            s.compatibility = s.standard.version();
        }
    }
    s.check_values().map_err(|e| pdf_error(cmd, e.into()))?;
    Ok(s)
}

/// [`resolve`], refusing what the writer can't honour ([`PdfSettings::check`]).
pub fn settings_with(cmd: &str, p: &Value, saved: &[PdfPreset]) -> Result<PdfSettings> {
    let s = resolve(cmd, p, saved)?;
    s.check(&ActiveProfiles::default()).map_err(|e| pdf_error(cmd, e.into()))?;
    Ok(s)
}

/// [`settings_with`] the built-in presets only (what the encoders know: see [`expand_preset`]).
pub fn settings(cmd: &str, p: &Value) -> Result<PdfSettings> {
    settings_with(cmd, p, &[])
}

/// `p` with the saved presets it names (a PDF preset, a flattener preset: see
/// [`super::eps::with_flattener`]) written out as options, for the encoders, which know only the
/// built-in presets. Params naming none come back as they are.
pub fn expand_preset<'a>(s: &Session, cmd: &str, p: &'a Value) -> Result<Cow<'a, Value>> {
    let expanded = match text_param(p, "preset", cmd)? {
        Some(name) if vectorcraft_pdf::builtin_preset(name, APP).is_none() => {
            let set = settings_with(cmd, p, &s.prefs.pdf_presets)?;
            let mut q = p.clone();
            merge(&mut q, &serde_json::to_value(set).map_err(|e| EngineError::Other(e.to_string()))?);
            if let Some(o) = q.as_object_mut() {
                o.remove("preset");
            }
            Cow::Owned(q)
        }
        _ => Cow::Borrowed(p),
    };
    super::eps::with_flattener(s, cmd, expanded)
}

/// The full export options for `doc`: settings plus the artboards `p` picks (default all), created
/// at `doc`'s File Info creation date (the time of writing when it has none) and modified at the
/// time of writing. On the web, which has no clock, the creation date is the modification date too,
/// and a document without one gets neither.
pub fn options(cmd: &str, doc: &Document, p: &Value) -> Result<PdfOptions> {
    options_at(cmd, doc, p, vectorcraft_doc::metadata::output_time())
}

/// [`options`] modified at `now` (Unix seconds) instead of the time of writing.
fn options_at(cmd: &str, doc: &Document, p: &Value, now: Option<i64>) -> Result<PdfOptions> {
    let pick = if p.is_object() { ArtboardPick::deserialize(p).map_err(|e| bad(cmd, format!("PDF options: {e}")))? } else { ArtboardPick::default() };
    let artboards = pick.resolve(doc.artboards.len()).map_err(|e| bad(cmd, e))?;
    let settings = settings(cmd, p)?;
    Ok(PdfOptions {
        tagged: tagged(cmd, p, &settings)?,
        settings,
        artboards,
        display_doc_title: bool_or(p, "_displayDocTitle", super::has_own_title(doc)),
        created: doc.metadata.created.or(now),
        modified: now,
        ..Default::default()
    })
}

/// Whether `p` asks for a tagged PDF (`tagged`, off when it is left out), refused for a file with
/// the settings `set` that can't have tags.
fn tagged(cmd: &str, p: &Value, set: &PdfSettings) -> Result<bool> {
    let tagged = switch_or(p, "tagged", false, cmd)?;
    if tagged {
        vectorcraft_pdf::check_tagged(set).map_err(|e| pdf_error(cmd, e))?;
    }
    Ok(tagged)
}

pub(super) fn check_save_options(cmd: &str, doc: &Document, p: &Value) -> Result<()> {
    if super::encode::use_artboards(cmd, p)? == Some(false) {
        // The encoder derives its page from the art's bounds and ignores the artboard selection.
        let settings = settings(cmd, p)?;
        tagged(cmd, p, &settings)?;
        return flattener_options(cmd, &settings, p).map(drop);
    }
    check_page_options(cmd, doc, p)
}

/// Validate PDF options for writers that always use the artboards as pages.
pub(super) fn check_page_options(cmd: &str, doc: &Document, p: &Value) -> Result<()> {
    let options = options_at(cmd, doc, p, None)?;
    vectorcraft_pdf::check_page_sizes(doc, &options).map_err(|e| pdf_error(cmd, e))?;
    flattener_options(cmd, &options.settings, p).map(drop)
}

/// Why a PDF of some artboards carries no editing data.
pub const EDITING_NEEDS_EVERY_ARTBOARD: &str =
    "Preserve editing was left out: it needs a PDF of every artboard, in order (reopened, this one would show the others too)";

/// Why a PDF of the art's bounds (`useArtboards: false`) carries no editing data.
pub const EDITING_NEEDS_THE_ARTBOARDS: &str =
    "Preserve editing was left out: it needs a PDF of the artboards (reopened, this one would replace them with one artboard around the art)";

/// With `useArtboards: false` in `p`: the PDF of one page, the bounds of `doc`'s visible art
/// ([`super::encode::art_page`]) → (bytes, notes). It carries no editing data: with Preserve
/// Editing on, the notes end with [`EDITING_NEEDS_THE_ARTBOARDS`]. `None` when `p` asks for the
/// artboards.
pub(super) fn encode_art_page(cmd: &str, doc: &Document, p: &Value, base: LinkBase<'_>) -> Result<Option<(Vec<u8>, Vec<Note>)>> {
    let Some((art, mut q)) = art_page(cmd, doc, p, base)? else { return Ok(None) };
    let left_out = settings(cmd, &q)?.preserve_editing;
    if left_out && let Some(o) = q.as_object_mut() {
        o.insert("preserveEditing".into(), json!(false));
    }
    let (bytes, mut notes) = encode_with_base(cmd, &art, &q, base)?;
    // The page is the art's bounds, so every object at its edge would count.
    notes.retain(|n| !is_short_of_bleed(&n.text));
    if left_out {
        notes.push(Note::setting(EDITING_NEEDS_THE_ARTBOARDS));
    }
    Ok(Some((bytes, notes)))
}

/// [`super::encode::art_page`] of a PDF with the options in `p`: the bounds of the visible art on
/// the layers its pages draw, without the non-printing ones unless `includeNonPrinting` or
/// `createLayers` keeps them. The files of its links are looked for from `base`.
pub(super) fn art_page(cmd: &str, doc: &Document, p: &Value, base: LinkBase<'_>) -> Result<Option<(Document, Value)>> {
    if super::encode::use_artboards(cmd, p)? != Some(false) {
        return Ok(None);
    }
    let set = settings(cmd, p)?;
    let keeps = set.include_non_printing || set.create_layers;
    // The bounds leave template sublayers out of a layer's own fills, strokes and effects, so the
    // page, which carries no editing data, does too.
    let left_out = |l: &Node| !keeps && matches!(l.kind, NodeKind::Layer { printable: false, .. });
    super::encode::art_page(cmd, "pdf", &doc.without_template_sublayers(), p, base, false, left_out)
}

/// The warning for a PDF/X file that leaves out the document's bleed
/// ([`vectorcraft_pdf::leaves_out_bleed`]).
pub const BLEED_LEFT_OUT: &str = "the document sets a bleed that this PDF/X file leaves out: turn on Use document bleed settings";

/// How far, in points, an object's edge may sit inside the trim edge, or short of the bleed edge,
/// and still count as reaching it in [`short_of_bleed`]. A side whose bleed is no larger has none.
const EDGE_TOLERANCE: f64 = 0.5;

/// How many objects of `doc` reach the trim edge (an artboard's edge, within [`EDGE_TOLERANCE`]) of
/// one of `artboards` (`None`: all of them) on a side where `bleed` (`[top, bottom, left, right]`
/// in points) is set, but end before that side's bleed edge. The objects are the members of the
/// visible layers and sublayers, a group counted as one, measured as [`drawn_bounds`] measures them
/// with what the fills and strokes of the layers they are on paint along them ([`PaintRows`]),
/// and cut to the clipping paths of those layers. What is painted along the clipping path of a
/// clipping layer is one object. Fills of the objects on the pages that Don't Fill Open Paths leaves
/// out do not count. Template layers, also those in groups and symbol art
/// ([`Document::measuring_without_template_layers`]) and layers with an opacity mask are left out.
/// Unless `non_printing` is true, layers whose Print option is off are left out of the walk and
/// supply no shapes for group or layer paint. A layer with Print off still counts inside a clip
/// group because `without_left_out` skips clip groups and the pages still draw the layer.
/// A side whose bleed is [`EDGE_TOLERANCE`] or less counts as having none. Each object counts once.
pub fn short_of_bleed(doc: &Document, bleed: [f64; 4], artboards: Option<&[usize]>, non_printing: bool) -> usize {
    check_bleed(&doc.with_open_fills_hidden(), bleed, artboards, non_printing, false).0
}

/// Check both bleed concerns in the same walk, with excluded layers hidden and emptied.
fn check_bleed(doc: &Document, bleed: [f64; 4], artboards: Option<&[usize]>, non_printing: bool, check_neighbours: bool) -> (usize, bool) {
    let bleed = bleed.map(|b| if b.is_finite() && b > 0.0 { b } else { 0.0 });
    let short_bleed = bleed.map(|b| if b > EDGE_TOLERANCE { b } else { 0.0 });
    let check_short = short_bleed.iter().any(|b| *b > 0.0);
    let check_neighbours = check_neighbours && doc.artboards.len() > 1 && bleed.iter().any(|b| *b > 0.0);
    if !check_short && !check_neighbours {
        return (0, false);
    }
    // The pages draw no template layers, and nothing for the instances of symbols without other art.
    let doc = &doc.measuring_without_template_layers();
    let printing = without_left_out(&doc.layers, non_printing);
    let layers = printing.as_deref().unwrap_or(&doc.layers);
    let trims: Vec<craft_geom::Rect> = match artboards {
        Some(picked) => picked.iter().filter_map(|&i| doc.artboards.get(i)).map(|a| a.rect).collect(),
        None => doc.artboards.iter().map(|a| a.rect).collect(),
    };
    let symbols = doc.symbol_boxes();
    let mut count = 0;
    let mut neighbours = false;
    let mut check = |b: craft_geom::Rect| {
        if b.area() > 0.0 {
            if check_short && trims.iter().any(|t| stops_short(b, *t, short_bleed)) {
                count += 1;
            }
            if check_neighbours && !neighbours {
                neighbours = neighbouring_bleed(b, &trims, doc, bleed);
            }
        }
    };
    let mut stack: Vec<OnLayers> = layers.iter().map(|n| OnLayers { n, clip: None, around: Rc::default(), shown: true }).collect();
    while let Some(at) = stack.pop() {
        let drawn = if at.n.is_layer() { layer_drawn(&at, &symbols, &mut stack) } else { at.drawn(&symbols) };
        if let Drawn::Bounds(b) = drawn {
            check(b);
        }
    }
    (count, neighbours)
}

/// An object, layer or sublayer in the walk of [`check_bleed`], with what the layers it is on do to it.
struct OnLayers<'a> {
    n: &'a Node,
    /// The clipping paths of the layers.
    clip: Option<craft_geom::Rect>,
    /// The fills and strokes of the layers, which paint along the shapes of `n`.
    around: Rc<Vec<Rc<PaintRows>>>,
    /// Whether `n` draws itself: no layer it is on is at 0% opacity. The layers around that one still
    /// paint along its shapes.
    shown: bool,
}

impl OnLayers<'_> {
    /// What the object and its layers paint, with each contribution clipped before it is joined.
    fn drawn(&self, symbols: &vectorcraft_doc::SymbolBoxes) -> Drawn {
        let own = if self.shown { drawn_bounds(self.n, symbols) } else { Drawn::Nothing };
        self.clipped(own).join(self.painted_around(symbols))
    }

    /// What each layer paints along the object's shapes within the enclosing clips.
    fn painted_around(&self, symbols: &vectorcraft_doc::SymbolBoxes) -> Drawn {
        self.around.iter().fold(Drawn::Nothing, |acc, paint| acc.join(self.clipped(paint.along(self.n, symbols))))
    }

    /// The part of `drawn` in the clipping paths of the layers.
    fn clipped(&self, drawn: Drawn) -> Drawn {
        match self.clip {
            Some(region) => drawn.within(region),
            None => drawn,
        }
    }
}

/// Adds the members of layer `at` to `stack` and returns what is painted along the clipping path of a
/// clipping layer, which is an object of its own: the fills and strokes of the path, of the layer
/// (inside the path) and of the layers around it.
fn layer_drawn<'a>(at: &OnLayers<'a>, symbols: &vectorcraft_doc::SymbolBoxes, stack: &mut Vec<OnLayers<'a>>) -> Drawn {
    let n = at.n;
    let NodeKind::Layer { children, clip: clipping, .. } = &n.kind else { return Drawn::Nothing };
    // An opacity mask decides what shows, so a masked layer's art is not measured.
    if !n.visible || n.extras().mask.is_some() {
        return Drawn::Nothing;
    }
    let shown = at.shown && n.opacity > 0.0;
    if !shown && at.around.is_empty() {
        return Drawn::Nothing;
    }
    let paint = if shown { PaintRows::of(n, symbols) } else { None };
    if !*clipping {
        let around = paint.map_or_else(|| at.around.clone(), |p| Rc::new(at.around.iter().cloned().chain([Rc::new(p)]).collect()));
        stack.extend(children.iter().map(|n| OnLayers { n, clip: at.clip, around: around.clone(), shown }));
        return Drawn::Nothing;
    }
    let Some((path, clipped)) = vectorcraft_doc::split_clipping_path(children) else { return Drawn::Nothing };
    let Some(region) = clip_region(path, symbols) else { return Drawn::Nothing };
    let mut drawn = at.painted_around(symbols);
    if shown {
        let inner = at.clip.map_or(region, |c| c.intersect(region));
        // The layers' fills and strokes paint along the clipping path and not along the art it clips.
        stack.extend(clipped.map(|n| OnLayers { n, clip: Some(inner), around: Rc::default(), shown }));
        let own = paint.map_or(Drawn::Nothing, |p| p.along(n, symbols));
        drawn = drawn.join(at.clipped(own.within(region))).join(at.clipped(clip_paint_drawn(path, region, symbols)));
    }
    drawn
}

/// Art centred on an artboard whose bounds reach the bleed of a different page, but not its trim.
/// Bounds can overstate painted pixels, so the warning describes a possible intrusion.
fn neighbouring_bleed(b: craft_geom::Rect, trims: &[craft_geom::Rect], doc: &Document, [top, bottom, left, right]: [f64; 4]) -> bool {
    if !doc.artboards.iter().any(|a| a.rect.contains(b.center())) {
        return false;
    }
    trims.iter().any(|t| {
        b.intersect(*t).area() == 0.0 && b.intersect(craft_geom::Rect::new(t.x0 - left, t.y0 - top, t.x1 + right, t.y1 + bottom)).area() > 0.0
    })
}

pub const NEIGHBOURING_BLEED: &str = "Artwork from another artboard may appear in the bleed. Check the page before printing";

/// What [`drawn_bounds`] finds an object draws.
enum Drawn {
    /// Nothing: it is hidden, a guide, at 0% opacity, or a path that paints nothing.
    Nothing,
    /// Art within these bounds.
    Bounds(craft_geom::Rect),
    /// Art whose bounds aren't known, which is not measured: brush art paints past the visual
    /// bounds by an amount they don't give, an opacity mask hides part of what they hold, and area
    /// type and type on a path are bounded by their frame or path.
    Unknown,
}

impl Drawn {
    /// Art within `bounds`; nothing where they have no area.
    fn of(bounds: Option<craft_geom::Rect>) -> Self {
        bounds.filter(|b| b.area() > 0.0).map_or(Self::Nothing, Self::Bounds)
    }

    /// This art and `other` together.
    fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            (Self::Nothing, drawn) | (drawn, Self::Nothing) => drawn,
            (Self::Bounds(a), Self::Bounds(b)) => Self::Bounds(a.union(b)),
        }
    }

    /// The part of this art in `region`.
    fn within(self, region: craft_geom::Rect) -> Self {
        match self {
            Self::Bounds(b) => Self::of(Some(b.intersect(region))),
            drawn => drawn,
        }
    }
}

/// Whether path or compound path `n` paints: one of its fills and strokes does ([`item_paints`]).
/// Other objects count as painting.
fn paints(n: &Node) -> bool {
    !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) || n.appearance.items.iter().any(item_paints)
}

/// Whether fill or stroke `i` paints: it is visible, has a paint and an opacity above 0 and, a stroke,
/// a width above 0, or its effects paint without it ([`AppearanceItem::paints_without_input`]).
fn item_paints(i: &AppearanceItem) -> bool {
    let draws = i.visible() && i.opacity() > 0.0 && !i.paint().is_none() && !matches!(i, AppearanceItem::Stroke(s) if s.width <= 0.0);
    draws || i.paints_without_input()
}

/// What `n` draws on a page, by its visual bounds (strokes included): a path by the subpaths that its
/// fills and strokes paint, a group or a layer in one without a clipping path by the members that draw,
/// and a clip group by the part of them inside its clipping path together with what the clipping path
/// paints itself ([`clip_paint_drawn`]). The group's own fills and strokes count along the shapes of
/// its members, or inside its clipping path, also where those paint nothing themselves
/// ([`PaintRows::along`]).
/// Hidden objects, guides, template layers, objects at 0% opacity and paths that paint nothing draw
/// nothing. Painted brush strokes, opacity masks, and the paint of area type and type on a path
/// can leave the bounds [`Drawn::Unknown`].
fn drawn_bounds(n: &Node, symbols: &vectorcraft_doc::SymbolBoxes) -> Drawn {
    if !n.visible || n.is_guide() || n.is_template() || n.opacity <= 0.0 || !paints(n) {
        return Drawn::Nothing;
    }
    // An opacity mask decides what shows of the object, and the bounds of area type and type on a
    // path are its frame or path, not its glyphs.
    if n.extras().mask.is_some() || bounded_by_frame(n) {
        return Drawn::Unknown;
    }
    let own = || PaintRows::of(n, symbols).map_or(Drawn::Nothing, |paint| paint.along(n, symbols));
    match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => own(),
        NodeKind::Group { clip, children } | NodeKind::Layer { clip, children, .. } => {
            let own = own();
            if !*clip {
                // The members of a compound shape draw only as its area.
                let members: &[Arc<Node>] = if n.is_compound_shape() { &[] } else { n.editing_children() };
                return members.iter().fold(own, |acc, c| acc.join(drawn_bounds(c, symbols)));
            }
            let Some((path, clipped)) = vectorcraft_doc::split_clipping_path(children) else { return Drawn::Nothing };
            let Some(region) = clip_region(path, symbols) else { return Drawn::Nothing };
            let inside = clipped.fold(own.within(region), |acc, c| acc.join(drawn_bounds(c, symbols).within(region)));
            inside.join(clip_paint_drawn(path, region, symbols))
        }
        // Symbol art that is empty, at any depth of symbols, draws nothing: its instance would
        // measure as a default square.
        NodeKind::SymbolInstance { symbol, .. } if symbols.is_empty(symbol) => Drawn::Nothing,
        _ if vectorcraft_brush::reach_within(symbols, n) > 0.0 => Drawn::Unknown,
        _ => Drawn::of(n.visual_bounds_with(symbols)),
    }
}

/// Whether `n` is area type or type on a path, whose box is that of its frame or path and not of its
/// glyphs.
fn bounded_by_frame(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Text(t) if !matches!(t.kind, vectorcraft_doc::TextKind::Point))
}

/// Whether `n` shows type that is [`bounded_by_frame`], itself or in the objects it holds.
fn shows_framed_type(n: &Node) -> bool {
    n.visible && (bounded_by_frame(n) || n.children().into_iter().flatten().any(|c| shows_framed_type(c)))
}

/// The region clipping path `clip` clips to: the box of its shapes ([`Node::clip_box`]), without its
/// strokes.
fn clip_region(clip: &Node, symbols: &vectorcraft_doc::SymbolBoxes) -> Option<craft_geom::Rect> {
    clip.clip_box(Some(symbols))
}

/// What clipping path `clip` paints itself ([`Node::clip_paint`]): its fills inside `region`, the
/// region it clips to, and its strokes over the clipped art, unclipped.
fn clip_paint_drawn(clip: &Node, region: craft_geom::Rect, symbols: &vectorcraft_doc::SymbolBoxes) -> Drawn {
    let paint = clip.clip_paint();
    let drawn = |part: Option<Node>| part.map_or(Drawn::Nothing, |p| drawn_bounds(&p, symbols));
    drawn(paint.background).join(drawn(paint.fill).within(region)).join(drawn(paint.stroke))
}

/// The fills and strokes of a path, group or layer that paint. Those of a group or layer paint along the
/// shapes in it.
struct PaintRows {
    /// Those that paint every shape.
    all: Appearance,
    /// The fills that paint only closed subpaths ([`open_fills::fills_only_closed`]).
    closed: Appearance,
    /// Whether one of the strokes has a brush.
    brushed: bool,
}

impl PaintRows {
    /// The paint of path, group or layer `n`; `None` when none of its fills and strokes paints.
    fn of(n: &Node, symbols: &vectorcraft_doc::SymbolBoxes) -> Option<Self> {
        let painting = n.appearance.items.iter().filter(|i| item_paints(i)).cloned();
        let (closed, all): (Vec<_>, Vec<_>) = painting.partition(open_fills::fills_only_closed);
        if closed.is_empty() && all.is_empty() {
            return None;
        }
        let has_brush = all.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some()));
        let appearance = |items| Appearance { items, ..Appearance::default() };
        Some(Self { all: appearance(all), closed: appearance(closed), brushed: has_brush && vectorcraft_brush::reach(symbols, n) > 0.0 })
    }

    /// What this paints along the shapes of `n`, the object itself or an object in it. The shapes count also where `n` paints nothing itself or is at 0% opacity.
    fn along(&self, n: &Node, symbols: &vectorcraft_doc::SymbolBoxes) -> Drawn {
        let part = |paint: &Appearance, closed: bool| if paint.items.is_empty() { Drawn::Nothing } else { painted_along(paint, closed, n, symbols) };
        match part(&self.all, false).join(part(&self.closed, true)) {
            Drawn::Bounds(_) if self.brushed => Drawn::Unknown,
            drawn => drawn,
        }
    }
}

/// What `paint` draws along the shapes of `n`. Clip groups and clipping layers use their clipping
/// outlines, including glyph outlines for clipping type. Other area type and type on a path are
/// [`Drawn::Unknown`]. With `closed`, paint only closed subpaths where the open path rule applies.
fn painted_along(paint: &Appearance, closed: bool, n: &Node, symbols: &vectorcraft_doc::SymbolBoxes) -> Drawn {
    if !n.visible || n.is_guide() || n.is_template() {
        return Drawn::Nothing;
    }
    if matches!(n.kind, NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. }) {
        return painted_along_clip(paint, closed, n, symbols);
    }
    let joined = open_fills::joins_members(Some(symbols.document()), n);
    if matches!(n.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. }) && !joined {
        // The original shapes of a Shaper group, which draw nothing themselves, are painted too.
        return n.children().into_iter().flatten().fold(Drawn::Nothing, |acc, c| acc.join(painted_along(paint, closed, c, symbols)));
    }
    if closed && !open_fills::has_closed_part(n) {
        return Drawn::Nothing;
    }
    let grown = |b: craft_geom::Rect| b.inflate(paint.outset(), paint.outset());
    let bounds = match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => painted_along_path(paint, closed, n, symbols),
        _ if bounded_by_frame(n) || (joined && shows_framed_type(n)) => return Drawn::Unknown,
        // The members make one area.
        NodeKind::Group { .. } | NodeKind::Layer { .. } => {
            let members = n.editing_children().iter().filter(|c| c.visible);
            members.fold(None, |acc, c| craft_geom::union_opt(acc, c.geometric_bounds_with(symbols))).map(grown)
        }
        NodeKind::Text(_) => n.geometric_bounds_with(symbols).map(grown),
        _ if vectorcraft_doc::live::is_live(n) => n.geometric_bounds_with(symbols).map(grown),
        _ => None,
    };
    Drawn::of(bounds)
}

/// What `paint` draws along the outline used for clipping in PDF export.
fn painted_along_clip(paint: &Appearance, closed: bool, n: &Node, symbols: &vectorcraft_doc::SymbolBoxes) -> Drawn {
    let Some(path) = n.clipping_path() else { return Drawn::Nothing };
    let Some((outline, rule)) = clip_outline(path) else { return Drawn::Nothing };
    let mut outline = Node::path(path.id, PathData::from_bezpath(&outline), Appearance::default());
    if let NodeKind::Path { rule: fill_rule, .. } = &mut outline.kind {
        *fill_rule = rule;
    }
    Drawn::of(painted_along_path(paint, closed && !open_fills::clips_to_area(path), &outline, symbols))
}

/// The visual bounds of the path or compound path with `paint` applied to it. With `closed`, use
/// only the closed subpaths.
fn painted_along_path(paint: &Appearance, closed: bool, n: &Node, symbols: &vectorcraft_doc::SymbolBoxes) -> Option<craft_geom::Rect> {
    let parts = if closed { open_fills::with_closed_parts(n) } else { None };
    let mut path = parts.unwrap_or_else(|| n.clone());
    path.visible = true;
    path.appearance = paint.clone().into();
    path.visual_bounds_with(symbols)
}

/// Whether bounds `b` reach the trim edge `t` (within [`EDGE_TOLERANCE`] on either side of it) on a
/// side where `bleed` (`[top, bottom, left, right]`) is above 0 and end before the bleed edge there.
/// Document space has y down.
fn stops_short(b: craft_geom::Rect, t: craft_geom::Rect, [top, bottom, left, right]: [f64; 4]) -> bool {
    let tol = EDGE_TOLERANCE;
    let across = b.x0 < t.x1 && b.x1 > t.x0;
    let down = b.y0 < t.y1 && b.y1 > t.y0;
    let reaches = |near: f64, far: f64, edge: f64| near <= edge + tol && far >= edge - tol;
    (across && top > 0.0 && reaches(b.y0, b.y1, t.y0) && b.y0 > t.y0 - top + tol)
        || (across && bottom > 0.0 && reaches(-b.y1, -b.y0, -t.y1) && b.y1 < t.y1 + bottom - tol)
        || (down && left > 0.0 && reaches(b.x0, b.x1, t.x0) && b.x0 > t.x0 - left + tol)
        || (down && right > 0.0 && reaches(-b.x1, -b.x0, -t.x1) && b.x1 < t.x1 + right - tol)
}

/// The warning for `n` objects that [`short_of_bleed`] finds; `None` for none.
pub fn short_of_bleed_warning(n: usize) -> Option<String> {
    match n {
        0 => None,
        1 => Some(format!("1 object {SHORT_OF_BLEED_ONE}")),
        _ => Some(format!("{n} objects {SHORT_OF_BLEED_OTHER}")),
    }
}

/// The end of [`short_of_bleed_warning`] for one object and for more.
const SHORT_OF_BLEED_ONE: &str = "reaches the trim edge but stops short of the bleed";
const SHORT_OF_BLEED_OTHER: &str = "reach the trim edge but stop short of the bleed";

/// Whether `text` is a warning [`short_of_bleed_warning`] gives.
pub fn is_short_of_bleed(text: &str) -> bool {
    text.ends_with(SHORT_OF_BLEED_ONE) || text.ends_with(SHORT_OF_BLEED_OTHER)
}

/// The end of the writer's warning for a page longer than 14,400 pt written with a `UserUnit`
/// above 1.
const SHOWN_SMALLER: &str = "so apps that ignore UserUnit show it that many times smaller";

/// What a PDF without a standard adds to the warning that ends in [`SHOWN_SMALLER`]: the option
/// that writes such a page in points. PDF/A files keep the `UserUnit` with the option on, and
/// `.ai` saves don't have the option.
pub const LONG_PAGES_IN_POINTS: &str = ": turn on Write pages longer than 200 in at full size in points";

/// Encode `doc` as PDF with the options in `p` → (bytes, notes). Raster effects are rendered
/// to images at the document's raster effects resolution. Preserve Editing embeds `doc` itself
/// when the PDF has every artboard and adds an editing copy when artwork extends outside them.
pub fn encode(cmd: &str, doc: &Document, p: &Value) -> Result<(Vec<u8>, Vec<Note>)> {
    encode_with_base(cmd, doc, p, LinkBase::default())
}

/// [`encode`] of a document whose links are looked for from `base`.
pub(crate) fn encode_with_base(cmd: &str, doc: &Document, p: &Value, base: LinkBase<'_>) -> Result<(Vec<u8>, Vec<Note>)> {
    encode_at(cmd, doc, p, base, None)
}

/// [`encode_with_base`] modified at `modified` (Unix seconds) when given, instead of the time of
/// writing.
pub(super) fn encode_at(cmd: &str, doc: &Document, p: &Value, base: LinkBase<'_>, modified: Option<i64>) -> Result<(Vec<u8>, Vec<Note>)> {
    let _output = vectorcraft_doc::placed_document::OutputReads::begin();
    // Keep the editable object tree independent of preview fallbacks used by the drawn pages.
    let (full, placed) = crate::cmd::place::document::full_documents(doc, base);
    let _reads = full.use_prepared_placed_reads();
    let carries_copy = std::cell::Cell::new(false);
    // The editing data leaves out an Export for Screens folder outside the read roots.
    let native = |notes: &mut Vec<Note>| {
        let doc = super::access::for_native_file(doc, false);
        let options = vectorcraft_format::SaveOptions { version: vectorcraft_format::version_for(&doc), ..Default::default() };
        let saved = vectorcraft_format::save_with(&doc, &options);
        Ok(super::encode::editing_attachment(saved, |warning| notes.push(Note::loss(warning))))
    };
    let private = |art: &Document| {
        let art = art.without_edit_modes();
        if !has_pasteboard_art(&art) {
            return Ok(None);
        }
        // A PDF's profiles are its `output.profiles`, on the pages.
        let (mut data, lost) = editor_data(cmd, &art, vectorcraft_eps::AiVersion::Current, false)?;
        data.editable_pdf = true;
        carries_copy.set(true);
        Ok(Some((data, lost)))
    };
    let (bytes, drawn) = encode_carrying_at(cmd, &full, p, modified, true, native, private)?;
    // The editing copy holds all of the art, whatever the pages show. The native document of
    // Preserve Editing holds each linked file as its preview and its link, found or not, as a saved
    // VectorCraft document does without a note.
    let previews = if carries_copy.get() { placed } else { page_preview_warnings(cmd, &full, p, &placed)? };
    let mut notes: Vec<Note> = previews.into_iter().map(Note::loss).collect();
    notes.extend(drawn);
    if notes.iter().any(|n| n.text.ends_with(SHOWN_SMALLER)) && options(cmd, &full, p)?.settings.standard == Standard::None {
        for n in notes.iter_mut().filter(|n| n.text.ends_with(SHOWN_SMALLER)) {
            n.text.push_str(LONG_PAGES_IN_POINTS);
        }
    }
    for warning in text_warnings(cmd, &full, p)? {
        if !notes.iter().any(|note| note.text == warning) {
            notes.push(Note::loss(warning));
        }
    }
    Ok((bytes, notes))
}

/// How far (points) art may reach past every artboard before it counts as outside them: as far as
/// PDF import leaves art unclipped past its page ([`vectorcraft_pdf::PAGE_EDGE_TOLERANCE`]), and a
/// thousandth of a point for rounding.
const PASTEBOARD_TOLERANCE: f64 = vectorcraft_pdf::PAGE_EDGE_TOLERANCE + 0.001;

/// Does art of `doc` reach past every artboard by more than [`PASTEBOARD_TOLERANCE`]?
///
/// Measure a layer's own appearance when it paints or transforms its children. Check the
/// children of plain layers individually so artwork on separate artboards counts separately.
pub(super) fn has_pasteboard_art(doc: &Document) -> bool {
    let artboards: Vec<_> = doc.artboards.iter().map(|a| a.rect.inflate(PASTEBOARD_TOLERANCE, PASTEBOARD_TOLERANCE)).collect();
    let symbols = doc.symbol_boxes();
    let mut objects: Vec<(&Node, bool, bool)> = doc.layers.iter().map(|layer| (layer.as_ref(), true, false)).collect();
    while let Some((node, measure_drawn, ancestor_hidden)) = objects.pop() {
        if matches!(node.kind, NodeKind::Layer { template: true, .. }) || node.is_guide() {
            continue;
        }
        let hidden = ancestor_hidden || !node.visible;
        let plain_layer = node.is_layer() && !vectorcraft_render::effects::has_container_appearance(node);
        let container = matches!(node.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
        if container {
            let measure_children = measure_drawn && plain_layer;
            // Drawn container bounds already account for visible members. Walk the stored
            // members too, including those that inherit a hidden parent's visibility.
            objects.extend(node.children().into_iter().flatten().map(|child| (child.as_ref(), measure_children, hidden)));
        }
        let bounds = if hidden && !container {
            node.geometric_bounds_with(&symbols)
        } else if !hidden && measure_drawn && !plain_layer {
            vectorcraft_render::bounds_within_limit(&symbols, node, vectorcraft_render::drawn_bounds_with)
                .or_else(|| node.geometric_bounds_with(&symbols))
        } else {
            None
        };
        if bounds.is_some_and(|bounds| !artboards.iter().any(|artboard| artboard.contains_rect(bounds))) {
            return true;
        }
    }
    false
}

/// The text warnings for a PDF of `doc` with the options in `p`: on the pages chosen, as far as
/// each draws the art (its bleed box: with printer's marks, the art is clipped there and type cut
/// off short of the marks runs over the page's edge), leaving out the layers that don't print
/// unless the PDF writes them.
fn text_warnings(cmd: &str, doc: &Document, p: &Value) -> Result<Vec<String>> {
    let opts = options(cmd, doc, p)?;
    let areas = vectorcraft_pdf::page_art_areas(doc, &opts).map_err(|e| pdf_error(cmd, e))?;
    let hidden = hidden_artwork(cmd, doc, &opts)?;
    Ok(crate::cmd::fonts::export_text_warnings(doc, &pdf_art(doc, &opts.settings).layers, &areas, hidden))
}

/// Those of the warnings `all` about previews of linked files
/// ([`crate::cmd::place::document::full_documents`]) that hold for the pages of a PDF of `doc` with
/// the options in `p`: on the pages chosen, with the layers and hidden layers the PDF writes.
pub(super) fn page_preview_warnings(cmd: &str, doc: &Document, p: &Value, all: &[String]) -> Result<Vec<String>> {
    if all.is_empty() {
        return Ok(vec![]);
    }
    let opts = options(cmd, doc, p)?;
    let hidden = hidden_artwork(cmd, doc, &opts)?;
    Ok(crate::cmd::fonts::drawn_preview_warnings(all, &pdf_art(doc, &opts.settings), &[], Some(&page_regions(doc, &opts)), hidden))
}

/// The areas of `doc` whose art the pages of a PDF with `opts` hold: the chosen artboards with
/// their bleed.
fn page_regions(doc: &Document, opts: &PdfOptions) -> Vec<craft_geom::Rect> {
    let [top, bottom, left, right] = page_bleed(&opts.settings.bleed, doc);
    doc.artboards
        .iter()
        .enumerate()
        .filter(|(i, _)| opts.artboards.as_ref().is_none_or(|boards| boards.contains(i)))
        .map(|(_, a)| craft_geom::Rect::new(a.rect.x0 - left, a.rect.y0 - top, a.rect.x1 + right, a.rect.y1 + bottom))
        .collect()
}

/// The hidden objects that a PDF of `doc` with `opts` writes.
fn hidden_artwork(cmd: &str, doc: &Document, opts: &PdfOptions) -> Result<super::export::HiddenArtwork> {
    super::super::rasterfx::pdf_hidden_artwork(doc, opts).map_err(|e| pdf_error(cmd, e))
}

/// [`encode`] the pages of `doc`, carrying `native()` as the editing data (a `.ai` file: the
/// native document with its save options, whose pages may be left blank), and `private()`, the
/// editing copy of the art for other apps with what it couldn't hold, on every page. It doesn't
/// warn about art that stops short of the bleed ([`short_of_bleed`]), which PDF export does.
pub(super) fn encode_carrying(
    cmd: &str,
    doc: &Document,
    p: &Value,
    native: impl FnOnce() -> Result<Vec<u8>>,
    private: impl FnOnce() -> Result<Option<(vectorcraft_pdf::PrivateData, Vec<String>)>>,
) -> Result<(Vec<u8>, Vec<Note>)> {
    encode_carrying_at(cmd, doc, p, None, false, |_| native().map(Some), |_| private())
}

/// The editing copy for compatible editors in the form of `version`, with any losses reported by
/// its writer. `embed_profiles`: whether it carries the document's assigned profile. Colors are
/// worked out in the document's own spaces, whichever document is in front.
pub(super) fn editor_data(
    cmd: &str,
    doc: &Document,
    version: vectorcraft_eps::AiVersion,
    embed_profiles: bool,
) -> Result<(vectorcraft_pdf::PrivateData, Vec<String>)> {
    let options = vectorcraft_eps::AiEditingOptions {
        title: doc.info_title().to_owned(),
        created: doc.metadata.created.or_else(vectorcraft_doc::metadata::output_time),
        version,
        embed_profiles,
        effect_pixels: true,
    };
    let spaces = crate::cmd::colormgmt::doc_cms(doc);
    cms::with_active(spaces, || vectorcraft_eps::ai_private_data(doc, &options)).map_err(|e| bad(cmd, e))
}

/// [`encode_carrying`] modified at `modified` (Unix seconds) when given, instead of the time of
/// writing, warning about art that stops short of the bleed when `bleed_check` is true.
fn encode_carrying_at(
    cmd: &str,
    doc: &Document,
    p: &Value,
    modified: Option<i64>,
    bleed_check: bool,
    native: impl FnOnce(&mut Vec<Note>) -> Result<Option<Vec<u8>>>,
    private: impl FnOnce(&Document) -> Result<Option<(vectorcraft_pdf::PrivateData, Vec<String>)>>,
) -> Result<(Vec<u8>, Vec<Note>)> {
    // The pages and the editing copy draw no fill in an open path when Document Setup says so; the
    // native document keeps it.
    let hidden = doc.with_open_fills_hidden();
    let doc = &*hidden;
    let mut opts = options_at(cmd, doc, p, modified.or_else(vectorcraft_doc::metadata::output_time))?;
    // Measured before the pages' background colors join the art. Only art that prints counts:
    // createLayers writes non-printing layers with /PrintState /OFF, so they count only with
    // includeNonPrinting, which writes them as printing art.
    let set = &opts.settings;
    let (short, neighbours) = if bleed_check {
        check_bleed(doc, page_bleed(&set.bleed, doc), opts.artboards.as_deref(), set.include_non_printing, true)
    } else {
        (0, false)
    };
    // The pages' background colors, behind the art (the editing data keeps them as colors).
    let pages = opts.artboards.clone().unwrap_or_else(|| (0..doc.artboards.len()).collect());
    let filled = super::export::with_artboard_fills(doc, p, pages).map_err(|e| bad(cmd, e))?;
    let doc = &*filled;
    // A page the file can't hold fails the export before the thumbnails and the flattening.
    vectorcraft_pdf::check_page_sizes(doc, &opts).map_err(|e| pdf_error(cmd, e))?;
    let band_fallbacks = vectorcraft_render::rasterize_band_fallbacks();
    let left_out = super::super::rasterfx::LeftOut::so_far();
    let uncut_before = vectorcraft_render::addons::halftone::uncut_strokes();
    if opts.settings.thumbnails {
        opts.thumbnails = thumbnails(doc, &opts).map_err(|e| pdf_error(cmd, e))?;
    }
    let mut notes = vec![];
    // A loss, ahead of the flattening note: the PDF/X pages leave out the bleed that Document
    // Setup gives.
    if leaves_out_bleed(&opts.settings, doc) {
        notes.push(Note::loss(BLEED_LEFT_OUT));
    }
    // Art that reaches the trim edge but leaves part of the page's bleed empty.
    notes.extend(short_of_bleed_warning(short).map(Note::loss));
    if neighbours {
        notes.push(Note::loss(NEIGHBOURING_BLEED));
    }
    // The editing copy holds all of the art, whatever the pages show.
    let before_copy = vectorcraft_render::addons::halftone::uncut_strokes();
    let left_out_before_copy = super::super::rasterfx::LeftOut::so_far();
    if opts.settings.preserve_editing {
        if opts.artboards.as_ref().is_none_or(|v| v.iter().copied().eq(0..doc.artboards.len())) {
            vectorcraft_doc::cancel::check()?;
            if let Some(bytes) = native(&mut notes)? {
                opts.native = Some(bytes.into());
                if let Some((data, lost)) = private(doc)? {
                    opts.private_data = Some(data);
                    notes.extend(lost.into_iter().map(Note::loss));
                }
            } else {
                opts.settings.preserve_editing = false;
            }
        } else {
            opts.settings.preserve_editing = false;
            notes.push(Note::setting(EDITING_NEEDS_EVERY_ARTBOARD));
        }
    }
    let uncut_in_copy = vectorcraft_render::addons::halftone::uncut_strokes() != before_copy;
    let blend_steps_in_copy = left_out_before_copy.lost_blend_steps();
    let set = opts.settings.clone();
    if set.pdf13() {
        vectorcraft_doc::cancel::progress(0, 0, "Flattening transparency");
    }
    let regions = page_regions(doc, &opts);
    let art = pdf_art(doc, &set);
    let hidden = hidden_artwork(cmd, doc, &opts)?;
    let _written = super::super::rasterfx::WrittenHidden::enter(hidden);
    // Count the type the pages draw, leaving out hidden type the file doesn't write.
    let substituted = crate::cmd::fonts::export_font_warnings(&art, &art.layers, Some(&regions), hidden);
    // The flattener and the pages prepare the raster effects of more art than the pages show (the
    // other artboards): the warnings cover the art they write.
    // The pages write the objects within 1 pt of their area.
    let shown: Vec<_> = regions.iter().map(|r| r.inflate(1.0, 1.0)).collect();
    let (written, prepared) = super::export::with_band_warning_over(
        &art,
        &art,
        &shown,
        hidden,
        || write_pages(cmd, &art, opts, p, &regions, hidden),
        // In a knockout page the layers at 0% opacity are flattened too: they remove the art below them.
        |written| {
            let (_, options, ..) = written.as_ref().ok()?;
            let knocks = art.layers_in_knockout_page();
            options.as_ref().map(|o| (o.line_art_ppi.min(o.gradient_ppi), !art.layers.iter().any(|l| knocks(l.id))))
        },
        |art| {
            let moved = moved_images(art, &set);
            let art = moved.as_ref().map_or(art, |m| &m.doc);
            let (flat, ..) = flatten_for(cmd, art, &set, p, &regions).ok()?;
            // As in write_pages, crop the art to the exact page areas before preparing raster effects.
            let prepared = {
                let source = flat.as_ref().unwrap_or(art);
                let cropped = super::export::trim_raster_export_source(source, &regions);
                // The crop leaves out flattener images the pages do not write, and the fallbacks they hold.
                if let std::borrow::Cow::Owned(d) = &cropped {
                    let all = super::export::image_bytes(source);
                    let kept: std::collections::HashSet<_> = super::export::image_bytes(d).iter().map(Arc::as_ptr).collect();
                    vectorcraft_render::leave_out_band_fallback_images(all.iter().filter(|b| !kept.contains(&Arc::as_ptr(b))));
                }
                match super::super::rasterfx::flatten_raster_effects(&cropped) {
                    Some(d) => Some(d),
                    None => match cropped {
                        std::borrow::Cow::Owned(d) => Some(d),
                        std::borrow::Cow::Borrowed(_) => None,
                    },
                }
            };
            prepared.or(flat).or_else(|| moved.map(|m| m.doc))
        },
    );
    let (r, flattened, flat_notes, fallback) = written?;
    // The warning's check flattens again and stops early when cancelled.
    vectorcraft_doc::cancel::check()?;
    // An image the flattener draws into a raster on the pages is not one the PDF writer checks.
    let undecoded = flat_notes.undecoded.then_some(super::super::rasterfx::UNDECODED);
    if let Some(o) = flattened.filter(|_| flat_notes.flattened_on_pages) {
        let kind = if set.standard.flattens() { set.standard.label() } else { set.compatibility.label() };
        let line_ppi = o.line_art_ppi.round() as u32;
        let grad_ppi = o.gradient_ppi.round() as u32;
        notes.push(Note::loss(format!(
            "transparency is flattened into opaque art and images ({kind} files have none) at {line_ppi} ppi line art and text, {grad_ppi} ppi gradients and meshes: see the flattener preset"
        )));
        if flat_notes.gradients {
            notes.push(Note::loss(GRADIENTS_RASTERIZED));
        }
        if flat_notes.covers_gaps {
            notes.push(Note::loss(GAPS_COVERED));
        }
        if flat_notes.spots {
            notes.push(Note::loss(SPOTS_IN_PROCESS));
        }
    }
    // Convert Text to Outlines writes the type that stays as outlines too.
    notes.extend(live_instance_warning(flat_notes.live_text && !set.advanced.outline_text, flat_notes.live_strokes).map(Note::loss));
    if !set.advanced.outline_text {
        notes.extend(flat_notes.clipping_text_warning().map(Note::loss));
    }
    // The flattener, the editing data and the PDF pages can report the same loss.
    let fallback = fallback.then(|| STROKE_OUTLINE_LOBES.to_string());
    for warning in undecoded.map(str::to_owned).into_iter().chain(flat_notes.nested).chain(r.warnings).chain(fallback) {
        super::encode::add_note(&mut notes, Note::loss(warning));
    }
    // Fallbacks counted outside that preparation come from the thumbnails and the editing data.
    let drawn = super::super::rasterfx::rasterize_band_warning(band_fallbacks);
    for warning in drawn.into_iter().chain(prepared) {
        super::encode::add_note(&mut notes, Note::loss(warning));
    }
    let left_out = if blend_steps_in_copy { left_out } else { left_out.blend_steps_over(&art, &shown, hidden) };
    let lost = super::super::rasterfx::left_out_warnings(left_out, notes.iter().map(|n| n.text.as_str()));
    notes.extend(lost.into_iter().map(Note::loss));
    let uncut = if uncut_in_copy {
        super::super::rasterfx::uncut_strokes_warning(uncut_before)
    } else {
        super::export::uncut_strokes_warning_over(&art, &regions, hidden, uncut_before)
    };
    if let Some(w) = uncut {
        super::encode::add_note(&mut notes, Note::loss(w));
    }
    notes.extend(r.setting_notes.into_iter().map(Note::setting));
    notes.extend(substituted.into_iter().map(Note::loss));
    Ok((r.bytes, notes))
}

/// The PDF pages `opts` export of `doc`, the art they draw ([`pdf_art`]), over `regions`: its
/// transparency flattened when the file needs that ([`moved_images`], [`flatten_for`]), then its raster
/// effects drawn and the pages written, with the links of the objects as they are before flattening. →
/// the written file, the flattener's options when it flattened, what the flattening reports ([`OutputNotes`]),
/// and whether the flattening drew a complex stroke without trimming it. `hidden` names the hidden
/// objects the pages hold.
fn write_pages(
    cmd: &str,
    doc: &Document,
    mut opts: PdfOptions,
    p: &Value,
    regions: &[craft_geom::Rect],
    hidden: super::export::HiddenArtwork,
) -> Result<(vectorcraft_pdf::ExportReport, Option<FlattenOptions>, OutputNotes, bool)> {
    // The pages are drawn without template sublayers; the editing data keeps them.
    let doc = &*doc.without_template_sublayers();
    // The transparency flattener can extend an opaque image and its clip past the source art.
    // Select the artwork for raster effects after those edges have been generated.
    let ((moved, flat), fallback) = with_lobe_fallback(|| {
        let moved = moved_images(doc, &opts.settings);
        let flat = flatten_for(cmd, moved.as_ref().map_or(doc, |m| &m.doc), &opts.settings, p, regions);
        (moved, flat)
    });
    let (flat, flattened, flat_notes) = flat?;
    vectorcraft_doc::cancel::check()?;
    let unflattened = moved.as_ref().map_or(doc, |m| &m.doc);
    let artwork = super::export::trim_raster_export_source(flat.as_ref().unwrap_or(unflattened), regions);
    // PDF 1.3 links use unflattened artwork cropped to the page regions.
    if flat.is_some() || moved.is_some() {
        opts.links_from = Some(super::export::trim_raster_export_source(doc, regions).into_owned());
    }
    let (mut r, lost) = super::super::rasterfx::export_pdf_noting(&artwork, &opts).map_err(|e| pdf_error(cmd, e))?;
    // The PDF writer finds only the finished pixels of raster effects.
    lost.note_over(&artwork, Some(regions), hidden, false, &mut r.warnings);
    // The objects that `moved` left with too many turned images are left again here, and it tells of them.
    if moved.is_none() {
        lost.note_unturned(&artwork, Some(regions), hidden, false, &mut r.warnings);
    }
    drop(artwork);
    if let Some(moved) = moved {
        r.warnings.extend(moved.pdf_warnings(doc, regions, hidden, &opts).map_err(|e| pdf_error(cmd, e))?);
    }
    Ok((r, flattened, flat_notes, fallback))
}

/// `doc` with the Rasterize images that Transform effects move in their places, for a file with the
/// settings `set` whose transparency is flattened ([`flatten_for`]). `None` for other files, whose
/// images are made as the pages are written, and when there is no such image.
fn moved_images(doc: &Document, set: &PdfSettings) -> Option<MovedImages> {
    if set.pdf13() { MovedImages::of(doc) } else { None }
}

/// The flattener preset of PDF 1.3 files whose `flattenerPreset` is empty.
pub const DEFAULT_FLATTENER: &str = "High Resolution";

fn flattener_options(cmd: &str, set: &PdfSettings, p: &Value) -> Result<Option<FlattenOptions>> {
    if !set.pdf13() {
        return Ok(None);
    }
    let name = Some(set.flattener_preset.trim()).filter(|n| !n.is_empty()).unwrap_or(DEFAULT_FLATTENER);
    FlattenOptions::for_export(Some(name), p.get("flattener"), &[]).map(Some).map_err(|e| bad(cmd, format!("PDF flattener: {e}")))
}

/// `doc`, the art the pages draw ([`pdf_art`]), with its transparency flattened for a PDF 1.3 file
/// (asked for, or PDF/X-1a and PDF/X-3, whose files have none), with `flattenerPreset` (default High
/// Resolution) and `p`'s `flattener` options over it; images with see-through pixels and colorized
/// images, including those in pattern tiles, count as transparency. Rasterized areas are clipped to
/// their regions and keep no alpha, and discarded overprints are dropped. → the document to write
/// (`None`: `doc` as it is), the flattener's options when it was flattened, whether an image
/// made on the pages holds a gradient or mesh, can cover gaps in its art or misses an image that
/// couldn't be decoded, whether the outline options left type or strokes on the pages, and whether art
/// in a spot ink on them is in process inks.
fn flatten_for(
    cmd: &str,
    doc: &Document,
    set: &PdfSettings,
    p: &Value,
    regions: &[craft_geom::Rect],
) -> Result<(Option<Document>, Option<FlattenOptions>, OutputNotes)> {
    let Some(mut o) = flattener_options(cmd, set, p)? else { return Ok((None, None, OutputNotes::default())) };
    o.discards_overprints = o.preserve_overprints && set.advanced.overprint == Overprint::Discard;
    o.preserve_overprints &= set.advanced.overprint == Overprint::Preserve;
    o.prints_overprints = o.preserve_overprints;
    o.no_transparency = Some(see_through_images(doc));
    o.converts_process = !vectorcraft_pdf::keeps_process_numbers(doc, set);
    o.process_images = !vectorcraft_pdf::keeps_spot_plates(doc, set);
    o.process_mixes = o.process_images;
    (o.keeps_images, o.separates_images) = (true, vectorcraft_pdf::separates_images_as_shown(doc, set));
    o.converts_profiled_images = vectorcraft_pdf::converts_profiled_images(doc, set);
    let color = &set.compression.color;
    o.downsamples_images = (color.downsample != vectorcraft_pdf::Downsample::None).then_some((color.ppi, color.above_ppi));
    // Without soft masks a rasterized area can't be a rectangle with see-through pixels around
    // its art: it is clipped to its regions (opaque inside them). Rasters keep no alpha either.
    o.clip_complex_regions = true;
    o.preserve_alpha = false;
    let (flat, notes) = flatten_document_noting_in(doc, &o, regions)?;
    Ok(match flat {
        Some(flat) => (Some(flat), Some(o), notes),
        // Art that stays as it is can be all the outline options find.
        None => (None, None, notes),
    })
}

/// The pages `opts` export of `doc` drawn on white, [`THUMBNAIL_SIZE`] pixels on their long side:
/// the thumbnails Embed Page Thumbnails embeds. Layers the pages leave out ([`pdf_art`]) are left
/// out of them too. A canceled export stops before the next page.
pub(super) fn thumbnails(doc: &Document, opts: &PdfOptions) -> std::result::Result<Vec<Thumbnail>, PdfError> {
    let areas = vectorcraft_pdf::page_areas(doc, opts)?;
    let art = pdf_art(doc, &opts.settings);
    let doc = &*art;
    let mut r = vectorcraft_render::Renderer::new();
    let render_opts = RenderOptions {
        background: Some([255; 4]),
        skip_templates: true,
        rasterize_bands: true,
        made_art: Some(vectorcraft_render::PICTURE_ART),
        ..Default::default()
    };
    let doc = &*doc.without_template_sublayers();
    areas
        .into_iter()
        .map(|a| {
            vectorcraft_doc::cancel::check().map_err(|_| PdfError::Cancelled)?;
            let img = r.render_region_with(doc, a, f64::from(THUMBNAIL_SIZE) / a.width().max(a.height()).max(1.0), &render_opts);
            // Drawn on white: every pixel is opaque.
            let rgb = img.pixels.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
            Ok(Thumbnail { width: img.width, height: img.height, rgb })
        })
        .collect()
}

/// `doc` without the art of the layers and sublayers that a PDF with the settings `set` leaves out:
/// template layers and, unless includeNonPrinting or createLayers keeps them, those whose Print
/// option is off. A layer's own fills, strokes and effects read its sublayers, so this comes before
/// they are evaluated.
pub(crate) fn pdf_art<'a>(doc: &'a Document, set: &PdfSettings) -> Cow<'a, Document> {
    match without_left_out(&doc.layers, set.include_non_printing || set.create_layers) {
        Some(layers) => {
            let mut d = doc.clone();
            d.layers = layers;
            Cow::Owned(d)
        }
        None => Cow::Borrowed(doc),
    }
}

/// `nodes` with the template layers among them and, unless `non_printing`, the layers that do not
/// print, at any depth, hidden and emptied, without their appearance and opacity mask, so the
/// symbols and patterns that only they or their art name count as unused. `None` when it holds none.
fn without_left_out(nodes: &[Arc<Node>], non_printing: bool) -> Option<Vec<Arc<Node>>> {
    let mut out: Option<Vec<Arc<Node>>> = None;
    for (i, n) in nodes.iter().enumerate() {
        let left_out = matches!(n.kind, NodeKind::Layer { template, printable, .. } if template || !(printable || non_printing));
        let (NodeKind::Layer { children, .. } | NodeKind::Group { children, clip: false }) = &n.kind else { continue };
        let children = if left_out { Some(vec![]) } else { without_left_out(children, non_printing) };
        let Some(children) = children else { continue };
        let mut new = if left_out { Node { visible: false, ..Node::new(n.id, n.kind.clone()) } } else { (**n).clone() };
        if let Some(held) = new.children_mut() {
            *held = children;
        }
        if let Some(slot) = out.get_or_insert_with(|| nodes.to_vec()).get_mut(i) {
            *slot = Arc::new(new);
        }
    }
    out
}

fn export_pdf(s: &mut Session, p: &Value) -> Result<Value> {
    let _output = vectorcraft_doc::placed_document::OutputReads::begin();
    super::export::own_format(C, p, "pdf", &[])?;
    if let Some(path) = str_param(p, "path") {
        super::check_not_lossy_overwrite(s.doc()?, path, p, C)?;
    }
    let expanded = expand_preset(s, C, p)?;
    let p = &*expanded;
    let st = s.doc()?;
    super::check_linked_scripts(C, "pdf", st, p)?;
    super::check_linked_images(C, "pdf", st, &st.doc, p)?;
    let display_doc_title = super::has_own_title(&st.doc);
    let titled = super::titled_for_export(&st.doc, st.path.as_deref(), "pdf");
    let mut q = p.clone();
    if let Some(o) = q.as_object_mut() {
        o.insert("_displayDocTitle".into(), json!(display_doc_title));
    } else {
        q = json!({ "_displayDocTitle": display_doc_title });
    }
    // The opacity-mask or symbol editing layer is left out.
    let doc = titled.as_ref().unwrap_or(&st.doc).without_edit_modes();
    let base = LinkBase::of(st);
    let (bytes, notes) = match encode_art_page(C, &doc, &q, base)? {
        Some(encoded) => encoded,
        None => encode_with_base(C, &doc, &q, base)?,
    };
    write_or_return(str_param(p, "path"), &bytes, json!({ "warnings": note_texts(&notes) }))
}

/// `(path, value)` for every leaf of `v` that differs from `default` (`compression.color.ppi`).
pub fn changed(prefix: &str, v: &Value, default: &Value, out: &mut Vec<Value>) {
    match (v, default) {
        (Value::Object(o), Value::Object(d)) => {
            for (k, x) in o {
                let path = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                changed(&path, x, d.get(k).unwrap_or(&Value::Null), out);
            }
        }
        _ if v != default => out.push(json!({ "option": prefix, "value": v })),
        _ => {}
    }
}

/// `[{option, value}]` for every setting of `set` that differs from `base`
/// (`compression.color.ppi`).
pub fn changes(set: &PdfSettings, base: &PdfSettings) -> Vec<Value> {
    let (Ok(v), Ok(base)) = (serde_json::to_value(set), serde_json::to_value(base)) else { return vec![] };
    let mut diff = vec![];
    changed("", &v, &base, &mut diff);
    diff
}

fn pdf_settings(s: &mut Session, p: &Value) -> Result<Value> {
    const Q: &str = "document.pdfSettings";
    let saved = &s.prefs.pdf_presets;
    let set = settings_with(Q, p, saved)?;
    super::encode::use_artboards(Q, p)?;
    let tagged = tagged(Q, p, &set)?;
    let mut diff = changes(&set, &preset_settings(Q, p, saved)?);
    if tagged {
        diff.push(json!({ "option": "tagged", "value": true }));
    }
    let warnings = if recorded_switch_or(p, "includeDocument", false, Q)? {
        snapshot_document_check(s, Q, p)?.warnings()?
    } else {
        set.warnings(&ActiveProfiles::default()).into_iter().map(|w| w.message).collect()
    };
    let v = serde_json::to_value(&set).map_err(|e| EngineError::Other(e.to_string()))?;
    let mut result = json!({ "settings": v, "presets": presets(s), "changed": diff, "warnings": warnings });
    if tagged {
        result["tagged"] = json!(true);
    }
    Ok(result)
}

/// The warnings of `document.pdfSettings {includeDocument: true}`, ready to compute away from the session: the
/// active document's snapshot, the options with the saved presets written out and the color context in force.
/// The PDF settings command and [`document_check`] both capture this snapshot.
pub struct DocumentCheck {
    cmd: &'static str,
    /// The active document, if any.
    doc: Option<Arc<Document>>,
    /// Where the document's links are looked for from.
    links: LinkPaths,
    /// The options as the encoders take them ([`expand_preset`]).
    q: Value,
    /// The settings whose warnings are used when there is no document.
    set: PdfSettings,
    /// The color context in force when the check was made; the encoders read it on the worker.
    cms: Arc<cms::Cms>,
}

impl DocumentCheck {
    /// The warnings of a PDF of the document written in memory in the captured color context (one page
    /// of the art's bounds with `useArtboards: false`), or the settings' own warnings when no document is open.
    pub fn warnings(&self) -> Result<Vec<String>> {
        let _output = vectorcraft_doc::placed_document::OutputReads::begin();
        cms::with_active(self.cms.clone(), || {
            let Some(doc) = &self.doc else {
                return Ok(self.set.warnings(&ActiveProfiles::default()).into_iter().map(|w| w.message).collect());
            };
            let doc = doc.without_edit_modes();
            let base = self.links.base();
            let (_, notes) = match encode_art_page(self.cmd, &doc, &self.q, base)? {
                Some(encoded) => encoded,
                None => encode_with_base(self.cmd, &doc, &self.q, base)?,
            };
            Ok(note_texts(&notes))
        })
    }
}

/// Validate `p` against the `document.pdfSettings` parameters before capturing the active document and
/// color context. Direct callers such as the Save PDF dialog can run [`DocumentCheck::warnings`] on
/// another thread. Errors from interpreting the PDF options use `cmd`.
pub fn document_check(s: &Session, cmd: &'static str, p: &Value) -> Result<DocumentCheck> {
    super::super::params::check_params("document.pdfSettings", p)?;
    snapshot_document_check(s, cmd, p)
}

/// Capture the document check after the caller applies its parameter policy. During replay, the
/// dispatcher permits keys the current command no longer reads.
fn snapshot_document_check(s: &Session, cmd: &'static str, p: &Value) -> Result<DocumentCheck> {
    let set = settings_with(cmd, p, &s.prefs.pdf_presets)?;
    super::encode::use_artboards(cmd, p)?;
    tagged(cmd, p, &set)?;
    let (doc, q) = match s.active() {
        Some(st) => (Some(st.doc.clone()), expand_preset(s, cmd, p)?.into_owned()),
        None => (None, p.clone()),
    };
    let links = s.active().map(LinkPaths::of).unwrap_or_default();
    Ok(DocumentCheck { cmd, doc, links, q, set, cms: cms::active() })
}

/// Is `key` a top-level PDF setting (a [`PdfSettings`] field as `document.exportPdf` names it)?
pub fn is_setting(key: &str) -> bool {
    static DEFAULTS: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| serde_json::to_value(PdfSettings::default()).unwrap_or_default());
    DEFAULTS.get(key).is_some()
}
