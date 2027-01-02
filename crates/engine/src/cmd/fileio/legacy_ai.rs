//! Save As › `.ai` with `aiVersion: "7"`: legacy `.ai` files of version 7 (the PostScript-form `.ai`
//! that `vectorcraft_eps::export_legacy_ai` writes), which keep the layers, groups, compound
//! paths and clipping groups that a PDF-compatible `.ai` loses in apps reading only its PDF part
//! (#868).
//!
//! The format has one artboard: each chosen artboard (default all) is a file of its own, holding
//! the art that touches it, named `{stem}-{artboard}.ai` beside the path when there are several.
//! Appearances the format can't hold (several fills or strokes, effects, brushes) are expanded into
//! objects, those in the art of symbols too, and a layer stays a layer when its own effects expand
//! (Crop Marks are above its art, outside its clipping). Transparency isn't flattened: flattening
//! merges the art that overlaps transparent objects, across layers, into one flattened result,
//! which empties the layers under them, and editable layers are what this format is saved for.
//! Transparent objects and layers are written opaque (a warning says so).
//!
//! Images are the exception (`transparentImages`): an image with see-through pixels, an enabled
//! opacity mask, opacity or a blending mode written opaque is a box hiding the art under it
//! (version 7 images have no alpha channel, §8.1). With `flatten` (the default) each becomes an
//! opaque image of itself and the art under it, rendered from the document as it is, clipped to
//! the area where it changes what shows (a smooth outline of its rendered pixels, not a staircase
//! of them); the art under it stays as it was. An image in a group with an enabled opacity mask,
//! opacity or a blending mode is flattened the same way, and a pattern fill that paints a
//! transparent image (see-through pixels, or opacity or a blending mode on the image, the fill,
//! the shape or a group it is in) is expanded into its tiles first so its images flatten too.
//! With `omit` the images with see-through pixels, an enabled opacity mask, opacity or a blending
//! mode of their own are left out, and pattern fills stay as the writer draws them (their tiles
//! opaque over white). A black-and-white image colorized with clear white pixels and no other
//! transparency is written as a 1-bit mask in its color. Other images with clear white pixels follow the
//! transparency policy. Opaque colorized images can be written directly when they have no other
//! transparency. An image that can't be decoded is missing from the images that flattening and
//! expanding raster effects draw, and the warnings then carry the raster exports' note once.
//!
//! The format can't hide objects, only layers (`hiddenObjects`): with `layer` (the default) each
//! layer's hidden objects go to a hidden layer of their own just above it, with `omit` they are
//! left out, with `visible` they show where they are. Type is written as text the format's reader
//! lays out again, in the fonts it names; `outlineText` writes its outlines instead. Type that
//! text strings can't hold (characters outside Windows-1252 and the Japanese encoding, Japanese
//! characters in a font without kana or without their glyphs, vertical type, ruby, inline graphics,
//! gradient or pattern fills) and type with rotated characters are always outlines.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Anchor, FillRule, PathData, Point, Rect, SubPath};
use serde_json::Value;
use vectorcraft_color::{BlendMode, Paint};
use vectorcraft_doc::coverage::gradient_has_positive_opacity;
use vectorcraft_doc::{AppearanceItem, Document, ImageBlob, ImageObject, Node, NodeKind};
use vectorcraft_eps::{AiVersion, HiddenObjects};

use super::super::fonts::{UsedFont, flattened_image_fonts};
use super::super::links::LinkBase;
use super::super::{Affine, EngineError, NodeId, Result, bad};
use super::{ArtboardPick, Encoded, Format};

mod symbols;

/// The versions `aiVersion` names.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Version {
    /// `"pdf"`, the default: PDF-compatible, with the newest editing data.
    Pdf,
    /// `"14"`, `"15"` or `"16"`: PDF-compatible, with the editing data of that version's files.
    Older(AiVersion),
    /// `"7"`: a legacy file.
    V7,
}

/// Is `v`, a version as text or a number, version `number`?
fn names(v: &Value, number: u32) -> bool {
    match v {
        Value::String(s) => s.trim() == number.to_string(),
        v => v.as_f64() == Some(f64::from(number)),
    }
}

/// The version `p` asks a save in `f` for. An unknown version is an error, and so is an older one
/// for a `.ait` template.
fn version(cmd: &str, f: &Format, p: &Value) -> Result<Version> {
    let version = match p.get("aiVersion") {
        None | Some(Value::Null) => Version::Pdf,
        Some(Value::String(v)) if v.trim().is_empty() || v.eq_ignore_ascii_case("pdf") => Version::Pdf,
        Some(v) if names(v, 7) => Version::V7,
        Some(v) => match AiVersion::OLDER.into_iter().find(|older| older.number().is_some_and(|n| names(v, n))) {
            Some(older) => Version::Older(older),
            None => {
                return Err(bad(
                    cmd,
                    format!(
                        "aiVersion {v}: \"pdf\" (PDF-compatible, the default), \"16\", \"15\" or \"14\" (PDF-compatible, in the form of that version) or \"7\" (legacy .ai, version 7)"
                    ),
                ));
            }
        },
    };
    match version {
        Version::V7 if f.id == "ait" => Err(bad(cmd, "aiVersion 7 writes legacy .ai files, not .ait templates")),
        Version::Older(older) if f.id == "ait" => {
            Err(bad(cmd, format!("aiVersion {} writes .ai files, not .ait templates", older.number().unwrap_or_default())))
        }
        version => Ok(version),
    }
}

/// Does `p` ask a save in `f` for a legacy `.ai` file of version 7 (`aiVersion: "7"`)? An unknown
/// version is an error, and so is an older one for a `.ait` template ([`version`]).
pub(super) fn wanted(cmd: &str, f: &Format, p: &Value) -> Result<bool> {
    Ok(version(cmd, f, p)? == Version::V7)
}

/// The form of the editing data that a PDF-compatible save in `f` with options `p` carries for
/// other apps: that of the version `aiVersion` names (`"14"`, `"15"` or `"16"`), else the newest.
pub(super) fn editing_version(cmd: &str, f: &Format, p: &Value) -> Result<AiVersion> {
    Ok(match version(cmd, f, p)? {
        Version::Older(older) => older,
        Version::Pdf | Version::V7 => AiVersion::Current,
    })
}

/// `f` (the `.ai` format, whose label names the PDF-compatible file) named, in its errors, as the
/// legacy `.ai` file.
pub(super) fn named(f: &Format) -> Format {
    Format { label: "legacy .ai (version 7)", ..*f }
}

/// The `.ai` options that only a legacy file reads: a PDF-compatible `.ai` file and a `.ai` file
/// without PDF content don't.
pub(super) const LEGACY_ONLY: [&str; 3] = ["transparentImages", "hiddenObjects", "outlineText"];

/// Does an export of a legacy file read option `key`? It reads the version, the file's own
/// options ([`LEGACY_ONLY`]), the artboards to write, and `useArtboards`, which the export reads
/// before [`encode`] runs. It reads none of the other `.ai` options and none of the PDF options
/// that a PDF-compatible `.ai` file takes.
pub(super) fn reads(key: &str) -> bool {
    matches!(key, "aiVersion" | "useArtboards") || LEGACY_ONLY.contains(&key) || super::ARTBOARD_PARAMS.contains(&key)
}

/// What a legacy `.ai` does with the images it can't hold (`transparentImages`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SeeThrough {
    Flatten,
    Omit,
}

/// Where a legacy `.ai`'s hidden objects go (`hiddenObjects`): the format hides only layers.
fn hidden_objects(cmd: &str, p: &Value) -> Result<HiddenObjects> {
    match p.get("hiddenObjects") {
        None | Some(Value::Null) => Ok(HiddenObjects::Layer),
        Some(Value::String(v)) if v.trim().is_empty() || v.trim().eq_ignore_ascii_case("layer") => Ok(HiddenObjects::Layer),
        Some(Value::String(v)) if v.trim().eq_ignore_ascii_case("omit") => Ok(HiddenObjects::Omit),
        Some(Value::String(v)) if v.trim().eq_ignore_ascii_case("visible") => Ok(HiddenObjects::Visible),
        Some(v) => Err(bad(cmd, format!("hiddenObjects {v}: \"layer\" (the default), \"omit\" or \"visible\""))),
    }
}

/// Type as outlines (`outlineText`), not text objects.
fn outline_text(cmd: &str, p: &Value) -> Result<bool> {
    match p.get("outlineText") {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(v) => Err(bad(cmd, format!("outlineText {v}: true or false"))),
    }
}

fn see_through(cmd: &str, p: &Value) -> Result<SeeThrough> {
    match p.get("transparentImages") {
        None | Some(Value::Null) => Ok(SeeThrough::Flatten),
        Some(Value::String(v)) if v.trim().is_empty() || v.trim().eq_ignore_ascii_case("flatten") => Ok(SeeThrough::Flatten),
        Some(Value::String(v)) if v.trim().eq_ignore_ascii_case("omit") => Ok(SeeThrough::Omit),
        Some(v) => Err(bad(cmd, format!("transparentImages {v}: \"flatten\" (the default) or \"omit\""))),
    }
}

/// What the format loses against a VectorCraft document, reported with every save.
const FIDELITY: &str = "a legacy .ai (version 7) keeps layers, groups, compound paths, clipping groups, type, colours, gradients and images, not the rest: save as VectorCraft to keep everything editable";
pub(super) const FLATTENED: &str = "transparent images (see-through pixels, an enabled opacity mask, opacity or a blending mode) are flattened with the art under them into opaque images";
const OMITTED: &str = "transparent images (see-through pixels, an enabled opacity mask, opacity or a blending mode) are left out";
const SEPARATE: &str = "legacy .ai files have one artboard: each artboard is saved to a file of its own";
const SYMBOLS_LEFT: &str = "some symbol instances are written without effects and without all the fills and strokes of their art: \
    expanded they would hold more than 100,000 objects in all, they are more than 8 deep in one another, \
    a random Transform effect stays in them, they are in a blend, repeat or other live object, \
    or expanding symbols took more than 1,000,000 objects, 4,096 images or 1,024 megapixels, with art that was made and not used";
const SYMBOLS_UNCHECKED: &str =
    "the symbol scan reaches its limit: symbols past the limit are not checked, so their fills, strokes and effects can be missing";

pub(super) fn check_save_options(cmd: &str, f: &Format, doc: &Document, p: &Value) -> Result<()> {
    save_options(cmd, f, doc, p).map(drop)
}

fn save_options(cmd: &str, f: &Format, doc: &Document, p: &Value) -> Result<(SeeThrough, HiddenObjects, bool, Vec<usize>)> {
    let n = doc.artboards.len();
    if n == 0 {
        return Err(bad(cmd, "the document has no artboard"));
    }
    let mode = see_through(cmd, p)?;
    let (hidden, outline_text) = (hidden_objects(cmd, p)?, outline_text(cmd, p)?);
    let picked: ArtboardPick = super::encode::options(&named(f), p)?;
    let boards = picked.resolve(n).map_err(|e| bad(cmd, e))?.unwrap_or_else(|| (0..n).collect());
    Ok((mode, hidden, outline_text, boards))
}

/// Adds to `warnings` what expanding the appearances left as it was or lost, as `raster` counted it.
fn note_expansion_losses(warnings: &mut Vec<String>, raster: &super::super::effectcmd::RasterBudget) {
    use super::super::effectcmd::{EFFECTS_LEFT, PATTERNS_LEFT, RASTER_EFFECTS_LEFT, STROKES_LEFT};

    let losses = [
        (raster.left > 0, RASTER_EFFECTS_LEFT),
        (raster.strokes_left > 0, STROKES_LEFT),
        (raster.patterns_left > 0, PATTERNS_LEFT),
        (raster.effects_left > 0, EFFECTS_LEFT),
        (raster.blends_lost, super::super::rasterfx::BLENDS_LOST),
        (raster.random_blend_refused, vectorcraft_flatten::placed::RANDOM_BLEND_REFUSED),
    ];
    for (_, warning) in losses.into_iter().filter(|(lost, _)| *lost) {
        note(warnings, warning);
    }
}

/// Encode `doc` as legacy `.ai` files of version 7: one per chosen artboard (`artboard`, `artboards` or
/// `range`; default all). The document's links are looked for from `base`.
pub(super) fn encode(cmd: &str, f: &Format, doc: &Document, p: &Value, base: LinkBase<'_>) -> Result<Encoded> {
    encode_with_budget(cmd, f, doc, p, base, FlattenBudget::new(MAX_FLATTEN_WORK, MAX_FLATTEN_PIXELS))
}

fn encode_with_budget(cmd: &str, f: &Format, doc: &Document, p: &Value, base: LinkBase<'_>, mut budget: FlattenBudget) -> Result<Encoded> {
    use super::super::rasterfx::{LeftOut, contour_counts, contour_warnings, image_keys, rasterize_band_warning};
    use vectorcraft_render::addons::halftone::uncut_strokes;

    let (mode, hidden, outline_text, boards) = save_options(cmd, f, doc, p)?;
    let mut enc = Encoded { warnings: vec![FIDELITY.to_string()], ..Encoded::default() };
    if boards.len() > 1 {
        enc.warnings.push(SEPARATE.to_string());
    }
    let created = vectorcraft_doc::metadata::output_time();
    let failed = vectorcraft_render::decode_failures();
    let band_fallbacks = vectorcraft_render::rasterize_band_fallbacks();
    let mut left_out = LeftOut::so_far();
    let mut incomplete = false;
    let mut contours = contour_counts();
    let mut uncut = None;
    let mut fonts = BTreeSet::new();
    let drawn = super::save::DrawnBoxes::of(doc);
    for b in boards {
        let uncut_before = uncut_strokes();
        let board_left_out = LeftOut::so_far();
        let one = super::save::artboard_doc(doc, b, &drawn);
        // Before its appearances are expanded: an open path without a fill is written without one.
        let one = one.with_open_fills_hidden();
        let (full, placed) = crate::cmd::place::document::full_documents(&one, base);
        let _reads = full.use_prepared_placed_reads();
        let source = full.into_owned();
        // Expanding makes art of the reshaped placed files, drawn with their own brushes and resources.
        let mut d = vectorcraft_brush::with_placed_brushes(&source).with_placed_art().into_owned();
        let (lost, omitted) = vectorcraft_eps::keep_hidden_members(&mut d, hidden);
        let mut sources = HashMap::new();
        let ((raster, symbols), fallback) = vectorcraft_render::effects::stroke::with_lobe_fallback(|| {
            expand_appearances_with_sources(&mut d, hidden, (!outline_text).then_some(&mut sources))
        });
        if lost || symbols.hidden_lost {
            note(&mut enc.warnings, vectorcraft_eps::HIDDEN);
        }
        if omitted || symbols.hidden_omitted {
            enc.add_setting_notes([vectorcraft_eps::HIDDEN.to_string()]);
        }
        // The expanded art is where the effects drew it.
        if let Some(page) = d.artboards.first().map(|a| a.rect) {
            let drawn = super::save::DrawnBoxes::of(&d);
            super::save::keep_art_on(&mut d, page, &drawn);
        }
        note_expansion_losses(&mut enc.warnings, &raster);
        symbols.warnings(&mut enc.warnings);
        if fallback {
            note(&mut enc.warnings, vectorcraft_render::effects::stroke::STROKE_OUTLINE_LOBES);
        }
        // Flattening gives the images of effects other ids than their objects have.
        let expanded = (mode == SeeThrough::Flatten && !outline_text).then(|| d.clone());
        if mode == SeeThrough::Flatten {
            expand_image_patterns(&mut d)?;
        }
        let images = see_through_images(&d, mode);
        let mut omitted = vec![];
        if !images.is_empty() {
            if mode == SeeThrough::Flatten {
                note(&mut enc.warnings, FLATTENED);
                flatten_images(cmd, &mut d, &images, (!outline_text).then_some(&mut fonts), &mut budget)?;
            } else {
                // A note on the options: `transparentImages: omit` leaves them out.
                enc.add_setting_notes([OMITTED.to_string()]);
                let left_out = images.iter().filter_map(|(_, id)| d.node(*id)).flat_map(image_keys).collect();
                for (_, id) in images {
                    let parent = d.position(id).and_then(|(parent, ..)| parent);
                    let _ = d.remove(id); // Inside an image left out before: gone already.
                    omitted.push(id);
                    // A layer or group whose effects made the image of all its art keeps its own id.
                    omitted.extend(parent.filter(|p| d.node(*p).and_then(Node::children).is_some_and(|c| c.is_empty())));
                }
                // The contour gradients drawn for those images are not in the file.
                let shown = d.layers.iter().flat_map(|l| image_keys(l)).collect();
                let gone = raster.contours_left_out(&left_out, &shown);
                contours = (contours.0 + gone.0, contours.1 + gone.1);
            }
        }
        let o = vectorcraft_eps::LegacyAiOptions { title: doc.info_title().to_owned(), created, hidden, outline_text };
        let (out, opened_clips) = super::super::rasterfx::with_opened_clip_warning(|| vectorcraft_eps::export_legacy_ai(&d, &o));
        let out = out.map_err(|e| bad(cmd, e))?;
        enc.add_warnings(opened_clips);
        let previews = if placed.is_empty() { vec![] } else { written_preview_warnings(&placed, source.clone(), hidden, &omitted) };
        for w in previews.iter().chain(&out.warnings) {
            note(&mut enc.warnings, w);
        }
        if symbols.any {
            note(&mut enc.warnings, vectorcraft_eps::LEGACY_AI_LIVE);
        }
        enc.add_setting_notes(out.setting_notes);
        enc.files.push((Some(b), out.bytes));
        let art = || Cow::Owned(with_plain_templates(expanded.as_ref().unwrap_or(&d).clone()));
        let kept = crate::cmd::fonts::KeptType { written: &out.written_type, art: &art, sources: &sources };
        fonts.extend(written_fonts(source.clone(), hidden, &omitted, (!outline_text).then_some(&kept)));
        // Expanding makes the brushed strokes the art of their brushes, whose effects only `d` has.
        incomplete =
            incomplete || board_left_out.left_incomplete() && [&source, &d].into_iter().any(|art| writes_incomplete_effect(art, hidden, &omitted));
        uncut = written_strokes_warning(source, hidden, uncut_before).or(uncut);
    }
    if !incomplete {
        left_out = left_out.without_incomplete_effects();
    }
    // Expanding raster effects and flattening images draw the art, and an image the renderer
    // couldn't decode drew nothing there.
    if let Some(w) = super::super::rasterfx::undecoded_warning(failed) {
        note(&mut enc.warnings, w);
    }
    for w in rasterize_band_warning(band_fallbacks).into_iter().chain(contour_warnings(contours)).chain(uncut) {
        note(&mut enc.warnings, w);
    }
    // The writer bakes only the art of the artboard it writes.
    super::super::rasterfx::note_left_out(left_out, &mut enc.warnings);
    enc.warnings.extend(crate::cmd::fonts::export_font_warnings_of(fonts));
    Ok(enc)
}

/// The warning for white strokes left in halftone dots since the count was `before`, in the art of
/// `d` that its file holds. Expanding appearances also makes the dots of the hidden objects that
/// `hidden` leaves out and of the objects at opacity 0.
fn written_strokes_warning(d: Document, hidden: HiddenObjects, before: u64) -> Option<&'static str> {
    super::super::rasterfx::uncut_strokes_warning(before)?;
    let d = in_one_document(written_art(d, hidden, false));
    super::export::uncut_strokes_warning_over(&d, &[], super::export::HiddenArtwork::Included, before)
}

/// Whether an effect that expanding the appearances of `d` left incomplete is in the art that its file
/// holds, without the objects `omitted`, whose images are left out. Expanding also applies the effects of
/// the hidden objects that `hidden` leaves out.
fn writes_incomplete_effect(d: &Document, hidden: HiddenObjects, omitted: &[NodeId]) -> bool {
    let all = with_plain_templates(vectorcraft_brush::with_placed_brushes(d).into_owned());
    let page = all.artboards.first().map(|a| [a.rect]);
    let mut on_page = super::export::raster_art_over_any(&all, page.as_ref().map_or(&[], |page| &page[..])).into_owned();
    for id in omitted {
        let _ = on_page.remove(*id); // An image of a placed file is not an object of `d`.
    }
    let held = super::export::HeldArt::with_hidden(super::export::HiddenArtwork::Included);
    let (written, visible) = written_art(on_page, hidden, false);
    [Some(written), visible].iter().flatten().any(|written| super::export::loses_effect_in(&all, written, held))
}

/// The layers of both documents of [`written_art`] in the first, for the checks that count the art of
/// a whole file once.
fn in_one_document((mut d, visible): (Document, Option<Document>)) -> Document {
    d.layers.extend(visible.into_iter().flat_map(|visible| visible.layers));
    d
}

/// Those of the warnings `all` about previews of linked files that hold for the art of `d` that its
/// file holds, without the images `omitted`. The file holds template layers too.
fn written_preview_warnings(all: &[String], mut d: Document, hidden: HiddenObjects, omitted: &[NodeId]) -> Vec<String> {
    for id in omitted {
        let _ = d.remove(*id); // An image of a placed file is not an object of `d`.
    }
    let d = in_one_document(written_art_with_templates(d, hidden, false));
    let held = (super::HeldArt::with_hidden(super::HiddenArtwork::Included), crate::cmd::fonts::EffectImages::RasterEffects);
    crate::cmd::fonts::drawn_preview_warnings(all, &d, &[], None, held)
}

/// [`written_art`] with its template layers as ordinary layers, which the file holds too.
fn written_art_with_templates(d: Document, hidden: HiddenObjects, keep_clip_type: bool) -> (Document, Option<Document>) {
    let (d, visible) = written_art(d, hidden, keep_clip_type);
    (with_plain_templates(d), visible.map(with_plain_templates))
}

/// `d` with its template layers, those in symbols and pattern tiles included, as ordinary layers.
fn with_plain_templates(mut d: Document) -> Document {
    let tiles = d.patterns.iter_mut().flat_map(|p| &mut p.art);
    for art in d.layers.iter_mut().chain(d.symbols.iter_mut().map(|s| &mut s.art)).chain(tiles) {
        make_templates_plain(Arc::make_mut(art));
    }
    d
}

/// The fonts of the type in the art of `d` that its file holds as outlines or pixels. Type that the
/// effects of its object move off the artboard isn't in the file, and neither are the objects
/// `omitted`, whose images are left out. `kept`: the type of a file without `outlineText`.
fn written_fonts(
    mut d: Document,
    hidden: HiddenObjects,
    omitted: &[NodeId],
    kept: Option<&crate::cmd::fonts::KeptType<'_>>,
) -> std::collections::BTreeSet<crate::cmd::fonts::UsedFont> {
    for id in omitted {
        let _ = d.remove(*id); // An image of a placed file is not an object of `d`.
    }
    let page = d.artboards.first().map(|a| [a.rect]);
    let page = page.as_ref().map(|page| &page[..]);
    let (d, visible) = written_art_with_templates(d, hidden, true);
    [Some(d), visible].iter().flatten().flat_map(|d| crate::cmd::fonts::legacy_ai_fonts(d, &d.layers, page, kept)).collect()
}

/// Make the template layers in layer or group `n`, and `n` itself, ordinary layers.
fn make_templates_plain(n: &mut Node) {
    if let NodeKind::Layer { template, .. } = &mut n.kind {
        *template = false;
    }
    for c in n.children_mut().into_iter().flatten().filter(|c| c.children().is_some()) {
        make_templates_plain(Arc::make_mut(c));
    }
}

/// `d` without the art that the writer leaves out: the hidden objects that `hidden` leaves out and
/// the objects at opacity 0. `keep_clip_type` retains the source of clipping outlines for font checks.
/// A hidden layer is written with the hidden objects in it and in the symbols and patterns it shows.
/// When `hidden` leaves those objects out elsewhere, the first document has the hidden layers and the
/// second the visible ones.
fn written_art(mut d: Document, hidden: HiddenObjects, keep_clip_type: bool) -> (Document, Option<Document>) {
    let omit = matches!(hidden, HiddenObjects::Omit);
    d.layers.retain(|l| paints(l));
    if !omit || d.layers.iter().all(|l| l.visible) {
        return (without_unwritten(d, omit, keep_clip_type), None);
    }
    let mut visible = d.clone();
    visible.layers.retain(|l| l.visible);
    d.layers.retain(|l| !l.visible);
    (without_unwritten(d, false, keep_clip_type), Some(without_unwritten(visible, true, keep_clip_type)))
}

/// `d` without the members of its layers, symbols and patterns that the writer leaves out: those at
/// opacity 0, and with `omit` the hidden ones.
fn without_unwritten(mut d: Document, omit: bool, keep_clip_type: bool) -> Document {
    for pattern in &mut d.patterns {
        pattern.art.retain(|n| paints(n) && (n.visible || !omit));
    }
    let patterns = d.patterns.iter_mut().flat_map(|p| p.art.iter_mut());
    for art in d.layers.iter_mut().chain(d.symbols.iter_mut().map(|s| &mut s.art)).chain(patterns) {
        drop_unwritten(Arc::make_mut(art), omit, false, keep_clip_type);
    }
    d
}

/// Whether `n` is not at opacity 0, where the writer leaves it out.
fn paints(n: &Node) -> bool {
    n.opacity > 0.0
}

/// Take the members the writer leaves out ([`paints`], and hidden ones with `omit`) out of layer or
/// group `n`. The fills, strokes and effects of a layer or group (`n`'s own, or with `shaping` those
/// of one around it) can take in the shapes of members at opacity 0, which stay then.
fn drop_unwritten(n: &mut Node, omit: bool, shaping: bool, keep_clip_type: bool) {
    let shaping = shaping || !n.appearance.items.is_empty() || !n.appearance.effects.is_empty();
    let clip_at = n.clipping_path_index();
    let (NodeKind::Layer { children, .. } | NodeKind::Group { children, .. }) = &mut n.kind else { return };
    // One that paints nothing in the file still clips.
    if !keep_clip_type && let Some(clip) = clip_at.and_then(|at| children.get_mut(at)).filter(|c| !c.visible && omit || !paints(c)) {
        super::export::keep_clip_outline(Arc::make_mut(clip));
    }
    let mut at = 0;
    children.retain(|c| {
        // The clipping path always stays.
        let clipping = clip_at == Some(at);
        at += 1;
        clipping || ((shaping || paints(c)) && (c.visible || !omit))
    });
    for c in children {
        drop_unwritten(Arc::make_mut(c), omit, shaping, keep_clip_type);
    }
}

/// Expand appearances without collecting source ids.
#[cfg(test)]
pub(super) fn expand_appearances(d: &mut Document, hidden: HiddenObjects) -> (super::super::effectcmd::RasterBudget, symbols::Placed) {
    expand_appearances_with_sources(d, hidden, None)
}

/// Expand Appearance of every layer's art whose appearance the format can't hold.
/// Art that an appearance reads from symbols, graph designs, pattern tiles and mounted brush art is
/// read without its template sublayers ([`Document::without_template_sublayers`]).
/// The instances of symbols whose art has such appearances then become that art ([`symbols::place`]).
/// `hidden`: what the file does with hidden objects. The budget counts objects left as they are.
/// `sources` collects original object IDs by fresh ID in the expanded symbol art, including
/// the instance IDs its roots stand for. `None` collects nothing.
pub(super) fn expand_appearances_with_sources(
    d: &mut Document,
    hidden: HiddenObjects,
    sources: Option<&mut HashMap<NodeId, Vec<NodeId>>>,
) -> (super::super::effectcmd::RasterBudget, symbols::Placed) {
    let brushes = vectorcraft_brush::library(d);
    // Expand the layers first so their appearances can read the symbol instances they contain.
    let apart = match d.with_read_symbols_apart() {
        Cow::Owned(apart) => Some(apart),
        Cow::Borrowed(_) => None,
    };
    if let Some(apart) = apart {
        *d = apart;
    }
    let emptied = match d.without_template_sublayers() {
        Cow::Owned(emptied) => Some(emptied),
        Cow::Borrowed(_) => None,
    };
    let held = emptied.map(|emptied| std::mem::replace(d, emptied));
    if let Some(held) = &held {
        d.layers.clone_from(&held.layers);
    }
    let layers: Vec<NodeId> = d.layers.iter().map(|l| l.id).collect();
    let mut raster = super::super::effectcmd::RasterBudget::new();
    expand_around_templates(d, &layers, hidden, &brushes, &mut raster);
    if let Some(held) = &held {
        let mut templates = HashSet::new();
        for layer in &held.layers {
            layer.walk(&mut |n| {
                if n.is_template() {
                    templates.insert(n.id);
                }
            });
        }
        for layer in &mut d.layers {
            empty_guide_templates(layer, &templates);
        }
    }
    // The art of the symbols as the writer writes it.
    let art = held.as_ref().map_or_else(|| d.symbols.clone(), |held| held.symbols.clone());
    let placed = symbols::place(d, &art, hidden, &brushes, &mut raster, symbols::Limits::FILE, sources);
    if let Some(held) = held {
        // The document keeps this art as it holds it, and the writer draws that of symbols and
        // pattern tiles so.
        for (symbol, was) in d.symbols.iter_mut().zip(held.symbols) {
            symbol.art = was.art;
        }
        for (design, was) in d.graph_designs.iter_mut().zip(held.graph_designs) {
            design.art = was.art;
        }
        for (pattern, was) in d.patterns.iter_mut().zip(held.patterns) {
            pattern.art = was.art;
        }
        for ((art, _), (was, _)) in d.mounted_art.iter_mut().zip(held.mounted_art) {
            *art = was;
        }
    }
    (raster, placed)
}

/// Hide and empty the template layers in `n` that hold only guides, but for those in `held`. An
/// expanded instance of a symbol with 9-slice guides has them: the guide path in each takes the room
/// of the art that [`Document::without_template_sublayers`] took out of it.
fn empty_guide_templates(n: &mut Arc<Node>, held: &HashSet<NodeId>) {
    let only_guides =
        |n: &Node| n.is_template() && !held.contains(&n.id) && n.children().is_some_and(|ch| !ch.is_empty() && ch.iter().all(|c| c.is_guide()));
    let mut found = false;
    n.walk(&mut |c| found |= only_guides(c));
    if !found {
        return;
    }
    let emptied = only_guides(n);
    let n = Arc::make_mut(n);
    n.visible &= !emptied;
    let Some(children) = n.children_mut() else { return };
    if emptied {
        children.clear();
    }
    for c in children {
        empty_guide_templates(c, held);
    }
}

/// Expand Appearance of the layers `ids` of `d`, listed in paint order. A layer's or group's own
/// fills, strokes and effects are expanded without the template sublayers in it
/// ([`Document::empty_template_sublayers`]). Those are then put back ([`put_back_templates`]) and
/// expanded by themselves in the same way. A layer stays a layer ([`keep_layer`]).
fn expand_around_templates(
    d: &mut Document,
    ids: &[NodeId],
    hidden: HiddenObjects,
    brushes: &[vectorcraft_brush::Brush],
    raster: &mut super::super::effectcmd::RasterBudget,
) {
    let mut held: Option<Document> = None;
    let mut templates = vec![];
    for &id in ids {
        let Some(whole) = d.node(id).cloned().map(Arc::new) else { continue };
        let mut layer = [whole.clone()];
        Document::empty_template_sublayers(&mut layer);
        let [emptied] = layer;
        if Arc::ptr_eq(&emptied, &whole) {
            continue;
        }
        held.get_or_insert_with(|| d.clone());
        if let Some(slot) = d.node_mut(id) {
            *slot = Arc::unwrap_or_clone(emptied);
        }
        // The template sublayers that were emptied. The others are the same nodes as before, or
        // hold ones that were emptied.
        whole.walk(&mut |n| {
            let emptied = |e: &Node| !std::ptr::eq(e, n) && e.children().is_some_and(Vec::is_empty);
            if n.id != id && n.is_template() && d.node(n.id).is_some_and(emptied) {
                templates.push(n.id);
            }
        });
    }
    for &id in ids {
        let was = d.node(id).filter(|n| n.is_layer()).cloned();
        super::super::effectcmd::expand_node(d, id, brushes, &mut vec![], raster);
        if let Some(was) = was {
            keep_layer(d, was);
        }
    }
    if let Some(held) = held {
        put_back_templates(d, &held, &templates, hidden);
        expand_around_templates(d, &templates, hidden, brushes, raster);
    }
}

/// Make the object that expanding layer `was` put in its place a layer again, with the settings of
/// `was` and with the name, state and transparency of that object. Crop Marks make a group of the
/// layer and its marks: the layer then holds its own members, in a clipping group when it clips
/// them, and the marks above. The members of another plain group, such as halftone dots or several
/// layers, become the layer's, and any other object its one member.
fn keep_layer(d: &mut Document, was: Node) {
    let Some(mut now) = d.node(was.id).filter(|n| !n.is_layer()).cloned() else { return };
    let mut layer = Node { kind: was.kind, appearance: Default::default(), ..now.clone() };
    if layer.name.is_none() {
        layer.name = was.name;
    }
    let bare = |n: &Node| n.appearance.items.is_empty() && n.appearance.effects.is_empty();
    let plain = matches!(now.kind, NodeKind::Group { clip: false, .. }) && bare(&now);
    let mut members = match now.children_mut().filter(|_| plain) {
        Some(members) => std::mem::take(members),
        None => {
            now.id = d.alloc_id();
            now.name = None;
            (now.visible, now.locked) = (true, false);
            (now.opacity, now.blend, now.isolate) = (1.0, BlendMode::Normal, false);
            (now.knockout, now.knockout_shape) = Default::default();
            now.extras_mut().mask = None;
            vec![Arc::new(now)]
        }
    };
    let whole = |n: &Node| n.is_layer() && n.visible && n.has_default_transparency() && bare(n);
    if members.first().is_some_and(|n| whole(n)) && members.iter().filter(|n| n.is_layer()).count() == 1 {
        let mut inner = Arc::unwrap_or_clone(members.remove(0));
        let clips = inner.clips();
        let mut art = inner.children_mut().map(std::mem::take).unwrap_or_default();
        // Ruler guides stay above the art.
        let guides = art.split_off(Node::guide_run_start(&art));
        if clips {
            let mut clipped = Node::group(inner.id, art);
            clipped.set_clips(true);
            art = vec![Arc::new(clipped)];
        }
        art.append(&mut members);
        art.extend(guides);
        members = art;
    }
    if let Some(children) = layer.children_mut() {
        *children = members;
    }
    layer.set_clips(false);
    if let Some(slot) = d.node_mut(was.id) {
        *slot = layer;
    }
}

/// Put the layers `templates` of `held`, listed in paint order, back into `d`: `held` with those
/// layers emptied and its appearances expanded. Containers whose clipping regions change clip
/// runs of expanded art around the templates, so each template can keep its place and original
/// clipping regions. A template whose place is gone (the art around it becomes an image or copies)
/// goes into the innermost remaining layer or group, next to the expanded art. It goes above that
/// art when nothing is painted above the template in `held`, by other art or by the layers and
/// groups around it, and below it otherwise. Hidden art in copies counts when `hidden` shows it. The
/// stroke of an expanded clipping path stays above both. The template retains the visibility,
/// locking, opacity, blending modes and opacity masks of its missing containers, in groups around it
/// where one object can't hold them all, and the clipping regions of containers that no longer clip it.
fn put_back_templates(d: &mut Document, held: &Document, templates: &[NodeId], hidden: HiddenObjects) {
    let mut places = HashSet::new();
    let mut released = HashSet::new();
    let mut releases = vec![];
    for &id in templates {
        let Some(up) = held.ancestry(id) else { continue };
        let mut outer_released = false;
        for (i, &member) in up.iter().enumerate() {
            let Some(now) = d.ancestry(member) else { continue };
            let Some(clips) = new_clips(d, held, &up[..=i], &now) else { continue };
            places.insert(member);
            for clip in clips {
                places.insert(clip.group);
                if clip.changed {
                    outer_released = true;
                    released.insert(clip.container);
                    if released.insert(clip.group) {
                        releases.push((d.ancestry(clip.group).map_or(0, |a| a.len()), clip.group));
                    }
                }
            }
            if member != id
                && d.node(member).is_some_and(|n| n.clips() && n.children().is_some_and(|ch| !ch.is_empty()))
                && (outer_released || clip_changed(d, held, member))
            {
                outer_released = true;
                if released.insert(member) {
                    releases.push((now.len(), member));
                }
            }
        }
    }
    releases.sort_by_key(|(depth, _)| std::cmp::Reverse(*depth));
    for (_, container) in releases {
        separate_changed_clip(d, container, &places);
    }
    let mut put: HashSet<NodeId> = HashSet::new();
    for &id in templates {
        let (Some(up), Some(template)) = (held.ancestry(id), held.node(id)) else { continue };
        let Some((_, around)) = up.split_last() else { continue };
        let mut art = template.clone();
        if places.contains(&id) && d.node(id).is_some() {
            for container in around.iter().rev().filter(|id| released.contains(*id)) {
                art = original_template_clip(d, held, *container, art);
            }
            if let Some(slot) = d.node_mut(id) {
                *slot = art;
            }
            continue;
        }
        // The emptied layer is in a copy or a new group.
        let _ = d.remove(id);
        let left = |i: &usize| {
            places.contains(&around[*i]) && d.node(around[*i]).is_some_and(|n| matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }))
        };
        let Some(at) = (0..around.len()).rev().find(left) else { continue };
        let Some(into) = d.node(around[at]) else { continue };
        let clips = into.clips();
        let children = into.children().map_or(&[][..], Vec::as_slice);
        // A rasterized container can occupy its place inside a clipping group.
        let rest = up.get(at + 1).and_then(|c| {
            let holds = |m: &Node| m.children().is_some_and(|ch| ch.len() == 2) && m.children_over_clipping_path().nth(1).is_some_and(|n| n.id == *c);
            children.iter().position(|m| m.id == *c || (m.clips() && holds(m)))
        });
        // Expanding a clipping path that paints a stroke leaves the clipped art in one clipping group
        // below that stroke.
        let clipped = || {
            let mut groups = children.iter().enumerate().filter(|(_, c)| c.clips() && !put.contains(&c.id));
            let was_clipping = !clips && held.node(around[at]).is_some_and(Node::clips);
            groups.next().filter(|_| was_clipping && groups.next().is_none()).map(|(i, _)| i)
        };
        let clipped = if rest.is_none() { clipped() } else { None };
        // An image that expanding made holds no hidden art, unless it was made of an image, but copies
        // do. The pixels of such an image are new in the document.
        let made = |n: &Node| {
            matches!(&n.kind, NodeKind::Image(im) if d.images.contains_key(&im.key) && !held.images.contains_key(&im.key))
                && !held.node(n.id).is_some_and(|was| matches!(was.kind, NodeKind::Image(_)))
        };
        let mut expanded = children.iter().enumerate().filter(|(i, c)| rest.is_none_or(|r| r == *i) && !put.contains(&c.id));
        let shows_hidden = hidden == HiddenObjects::Visible && expanded.any(|(_, c)| holds_hidden(c, &made));
        // In each container whose members became one with the art around the template.
        let on_top = around.iter().zip(up.iter().skip(1)).enumerate().skip(at + usize::from(rest.is_some())).all(|(i, (container, inside))| {
            let Some(n) = held.node(*container) else { return true };
            // The stroke of the clipping path that is above the clipping group is not in that group.
            let apart = i == at && clipped.is_some();
            let clip = n.clipping_path();
            let stroke = || clip.filter(|_| !apart).and_then(|c| vectorcraft_render::effects::shown_clip_paint(c).stroke);
            // The clipping path paints its fill under the art, wherever it is among the members.
            let above = n.children().into_iter().flatten().skip_while(|c| c.id != *inside).skip(1);
            let mut members = above.filter(|c| clip.is_none_or(|clip| clip.id != c.id));
            !(n.appearance.split_contents().1.iter().any(draws) && holds_shape(n))
                && stroke().is_none_or(|s| adds_nothing(&s, false, false))
                && members.all(|c| adds_nothing(c, false, shows_hidden))
        });
        let mut index = match (rest.or(clipped), on_top) {
            (Some(i), on_top) => i + usize::from(on_top),
            (None, true) => Node::guide_run_start(children),
            // Over a clipping path that lies at the bottom.
            (None, false) => usize::from(into.clipping_path_index() == Some(0)),
        };
        while children.get(index).is_some_and(|c| put.contains(&c.id)) {
            index += 1;
        }
        for (i, container) in around.iter().enumerate().rev() {
            let Some(n) = held.node(*container) else { continue };
            if i > at {
                let masked = |n: &Node| n.extras().mask.as_ref().is_some_and(|m| !m.disabled);
                let blends = |n: &Node| n.blend != BlendMode::Normal;
                // An object holds one blending mode and one mask: a second one goes on a group around it.
                if (blends(n) && blends(&art)) || (masked(n) && masked(&art)) {
                    let visible = art.visible;
                    art = Node::group(d.alloc_id(), vec![Arc::new(art)]);
                    art.visible = visible;
                }
                art.visible &= n.visible;
                art.locked |= n.locked;
                // Images are checked for the transparency of the containers around them, and art without
                // opacity is not written, unlike hidden art (`hiddenObjects`).
                art.opacity *= n.opacity;
                if blends(n) {
                    art.blend = n.blend;
                }
                if masked(n) {
                    art.extras_mut().mask = n.extras().mask.clone();
                }
            }
            if i > at || (i == at && !clips) || released.contains(container) {
                art = original_template_clip(d, held, *container, art);
            }
        }
        put.insert(art.id);
        let _ = d.insert(Some(around[at]), index, art);
    }
}

/// Whether `n` adds nothing to the expanded art around it: a hidden object, unless `shows_hidden`,
/// one without opacity, a template layer, a guide, a path without paint and effects, or a layer or
/// group of those. `painted`: a fill, stroke or effect of a group or layer around `n` can draw
/// something for its paths.
fn adds_nothing(n: &Node, painted: bool, shows_hidden: bool) -> bool {
    if (!n.visible && !shows_hidden) || n.opacity <= 0.0 || n.is_template() || n.is_guide() {
        return true;
    }
    let paints = n.appearance.items.iter().any(draws);
    // The fills and strokes of a group or layer also paint the shapes of members without opacity.
    if paints && holds_shape(n) {
        return false;
    }
    let painted = painted || paints || n.appearance.effects.iter().any(|e| e.visible);
    match &n.kind {
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().all(|c| adds_nothing(c, painted, shows_hidden)),
        NodeKind::Path { .. } | NodeKind::Compound { .. } => !painted,
        _ => false,
    }
}

/// Whether the fill or stroke `item` can draw: one with paint that has a width and opacity and is not
/// a gradient with only clear stops, or a visible effect. A brush can draw art in colors of its own
/// over such a gradient.
fn draws(item: &AppearanceItem) -> bool {
    let brushed = matches!(item, AppearanceItem::Stroke(s) if s.brush.is_some());
    let clear = !brushed && matches!(item.paint(), Paint::Gradient(g) if !g.gradient.stops.is_empty() && !gradient_has_positive_opacity(g));
    let shows = item.opacity() > 0.0 && !clear && !matches!(item, AppearanceItem::Stroke(s) if s.width <= 0.0);
    item.visible() && !item.paint().is_none() && (shows || item.effects().iter().any(|e| e.visible))
}

/// Whether the layer or group `n` holds a shape that its own fills and strokes can paint
/// ([`vectorcraft_render::effects::member_shapes`]), leaving out template layers.
fn holds_shape(n: &Node) -> bool {
    let shape = |c: &Node| match c.kind {
        NodeKind::Group { .. } | NodeKind::Layer { .. } => holds_shape(c),
        NodeKind::Image(_) | NodeKind::SymbolInstance { .. } => false,
        _ => true,
    };
    n.clips() || n.children().into_iter().flatten().any(|c| c.visible && !c.is_template() && !c.is_guide() && shape(c))
}

/// Whether `n` is a hidden object or holds one, leaving out template layers, clipping paths and the
/// images made of containers (`made`), which hold no hidden art of their own.
fn holds_hidden(n: &Node, made: &dyn Fn(&Node) -> bool) -> bool {
    let mut members = n.children_over_clipping_path().skip(usize::from(n.clips()));
    !n.is_template() && ((!n.visible && !made(n)) || members.any(|c| holds_hidden(c, made)))
}

/// A clipping group that expanding a clipping path with a stroke or a background makes in the
/// container of that path, for the art the path clips.
struct NewClip {
    group: NodeId,
    container: NodeId,
    /// Whether it clips to another region than its container does before the expansion.
    changed: bool,
}

/// The new clipping groups among the containers `now` of a node of `d` that is in the containers
/// `up` in `held`. Both lists end with the node. `None` when its containers changed in another way.
fn new_clips(d: &Document, held: &Document, up: &[NodeId], now: &[NodeId]) -> Option<Vec<NewClip>> {
    let mut was = up.iter().peekable();
    let mut container = None;
    let mut found = vec![];
    for id in now {
        if was.peek() == Some(&id) {
            container = was.next();
            continue;
        }
        let parent = *container?;
        let clip = held.node(parent)?.clipping_path()?;
        let group = d.node(*id)?;
        let plain = matches!(group.kind, NodeKind::Group { clip: true, .. })
            && group.visible
            && group.has_default_transparency()
            && group.appearance.items.is_empty()
            && group.appearance.effects.is_empty();
        // Copies of a clip group have a clipping group each.
        let only = d.node(parent)?.children()?.iter().filter(|c| c.clips()).count() == 1;
        if !plain || !only {
            return None;
        }
        // Compared as paths, as the new group holds its region.
        let before = vectorcraft_render::effects::clip_region_path(clip).and_then(|c| vectorcraft_render::effects::clip_outline(&c));
        let after = group.clipping_path().and_then(|c| vectorcraft_render::effects::clip_outline(c));
        found.push(NewClip { group: *id, container: parent, changed: before.is_none() || before != after });
    }
    was.next().is_none().then_some(found)
}

/// Wraps a template in the original clipping region of `container`, if it clips.
fn original_template_clip(d: &mut Document, held: &Document, container: NodeId, mut art: Node) -> Node {
    if let Some(n) = held.node(container).filter(|n| n.clips()) {
        let region = n.clipping_path().and_then(|c| vectorcraft_render::effects::clip_outline(c));
        if let Some((outline, rule)) = region.filter(|(outline, _)| !outline.elements().is_empty()) {
            let visible = art.visible;
            art = super::super::rasterfx::clip_group(d, PathData::from_bezpath(&outline), rule, art);
            art.visible = visible;
        } else if let Some(children) = art.children_mut() {
            // An empty clipping region leaves out the art it clips, as the legacy writer does.
            children.clear();
        }
    }
    art
}

/// Whether the container's clipping region changes when its appearance expands.
fn clip_changed(d: &Document, held: &Document, id: NodeId) -> bool {
    let before = held.node(id).and_then(Node::clipping_path);
    let after = d.node(id).and_then(Node::clipping_path);
    match (before, after) {
        (Some(before), Some(after)) => {
            !Arc::ptr_eq(before, after) && vectorcraft_render::effects::clip_outline(before) != vectorcraft_render::effects::clip_outline(after)
        }
        _ => true,
    }
}

/// Releases a clipping region, painting its background, fill and stroke once around the clipped runs.
fn separate_changed_clip(d: &mut Document, id: NodeId, places: &HashSet<NodeId>) {
    let Some(mut container) = d.node(id).cloned() else { return };
    let Some(clip_at) = container.clipping_path_index() else { return };
    let Some(children) = container.children_mut() else { return };
    let clip = children.remove(clip_at);
    // An empty region hides the art it clips.
    let region = vectorcraft_render::effects::clip_region_path(&clip);
    let mut paint = clip.clip_paint();
    paint.stroke = clip.strokes_over_clip(paint.stroke.take(), || region.is_some());
    let region = region.filter(|p| p.path_data().is_some_and(|p| !p.is_empty()));
    let mut piece = |part: Node| {
        let mut part = d.reid(&part);
        part.set_clipping_path(false);
        Arc::new(part)
    };
    let background = paint.background.map(&mut piece);
    let stroke = paint.stroke.map(&mut piece);
    if let Some(fill) = paint.fill.map(piece) {
        children.insert(0, fill);
    }
    container.set_clips(false);
    clip_around_templates(d, &mut container, region.as_ref(), places);
    if let Some(children) = container.children_mut() {
        if let Some(background) = background {
            children.insert(0, background);
        }
        if let Some(stroke) = stroke {
            children.insert(Node::guide_run_start(children), stroke);
        }
    }
    if let Some(slot) = d.node_mut(id) {
        *slot = container;
    }
}

/// Clips consecutive members together, keeping templates, their containers and ruler guides in place.
fn clip_around_templates(d: &mut Document, container: &mut Node, clip: Option<&Node>, places: &HashSet<NodeId>) {
    let clip_at = container.clipping_path_index();
    let Some(children) = container.children_mut() else { return };
    let mut members = std::mem::take(children);
    // A clipping path of its own goes under the runs, where a file has it.
    children.extend(clip_at.filter(|at| *at < members.len()).map(|at| members.remove(at)));
    let mut members = members.into_iter().peekable();
    let boundary = |n: &Node| places.contains(&n.id) || n.is_ruler_guide();
    while let Some(mut member) = members.next() {
        let place = boundary(&member);
        if place && (member.children().is_some() || member.is_ruler_guide()) {
            clip_around_templates(d, Arc::make_mut(&mut member), clip, places);
            children.push(member);
        } else if let Some(clip) = clip {
            let mut run = vec![Arc::new(d.reid(clip)), member];
            // A rasterized container gets its own clipping group to keep the template beside it.
            if !place {
                while let Some(next) = members.next_if(|n| !boundary(n)) {
                    run.push(next);
                }
            }
            let mut group = Node::group(d.alloc_id(), run);
            group.set_clips(true);
            children.push(Arc::new(group));
        }
    }
}

/// Expand every layer's pattern fills that paint an image with see-through pixels, a colorize paint,
/// opacity or blending into their tiles, so those images can be flattened.
fn expand_image_patterns(d: &mut Document) -> Result<()> {
    let keys = super::super::flatten::see_through_images(d);
    let layers: Vec<NodeId> = d.layers.iter().map(|l| l.id).collect();
    for id in layers {
        super::super::expand::expand_transparent_image_patterns(d, id, &keys, &|_, _| true)?;
    }
    Ok(())
}

/// The images of `d` a legacy `.ai` can't hold, in paint order with their places in it (as
/// [`Document::walk`] counts). These have see-through pixels (a color-masked image's masked pixels
/// counted as its own) or a colorize paint that is not opaque ([`vectorcraft_doc::Node::colorize_opaque`])
/// (except the colorized images the writer writes as image masks, clear pixels included,
/// [`vectorcraft_eps::writes_image_mask`]), or
/// have an enabled opacity mask, opacity or a blending mode of their own or, with `flatten`,
/// of a group they are in.
/// With `flatten` only visible images are returned, because a hidden one (which the hidden objects
/// option may write) is written over white. With `omit` all of them are returned.
fn see_through_images(d: &Document, mode: SeeThrough) -> Vec<(usize, NodeId)> {
    let keys = super::super::flatten::see_through_images(d);
    let mut out = vec![];
    let mut at = 0;
    d.walk(|n| {
        if let NodeKind::Image(im) = &n.kind
            && (((keys.contains(&im.key) || keys.contains(&d.shown_image(n, im).key) || (n.extras().colorize.is_some() && !n.colorize_opaque()))
                && !vectorcraft_eps::writes_image_mask(d, n))
                || n.extras().mask.as_ref().is_some_and(|m| !m.disabled)
                || n.opacity < 1.0
                || n.blend != BlendMode::Normal
                || (mode == SeeThrough::Flatten && transparent(d, n.id)))
        {
            out.push((at, n.id));
        }
        at += 1;
    });
    if mode == SeeThrough::Flatten {
        out.retain(|(_, id)| d.is_visible(*id));
    }
    out
}

/// Whether node `id` or a group it is in has opacity, a blending mode or an enabled opacity mask. [`Document::ancestry`]
/// lists `id` itself last, so its own transparency counts too.
fn transparent(d: &Document, id: NodeId) -> bool {
    d.ancestry(id)
        .unwrap_or_default()
        .iter()
        .filter_map(|a| d.node(*a))
        .any(|n| n.opacity < 1.0 || n.blend != BlendMode::Normal || n.extras().mask.as_ref().is_some_and(|m| !m.disabled))
}

/// Cap aggregate object visits and output pixels over every selected artboard.
/// Each flattening renders the prefix twice; count both renders' pixels before drawing.
const MAX_FLATTEN_WORK: usize = 1 << 28;
const MAX_FLATTEN_PIXELS: usize = 512 << 20;

struct FlattenBudget {
    work: usize,
    pixels: usize,
}

impl FlattenBudget {
    fn new(work: usize, pixels: usize) -> Self {
        Self { work, pixels }
    }

    fn too_much(cmd: &str, kind: &str) -> EngineError {
        bad(cmd, format!("too much {kind} to flatten for a legacy .ai file: save as another format or flatten the transparency first"))
    }

    fn check_flatten_work(cmd: &str, left: &mut usize, count: usize, each: usize, kind: &str) -> Result<()> {
        *left = count.checked_mul(each).and_then(|cost| left.checked_sub(cost)).ok_or_else(|| Self::too_much(cmd, kind))?;
        Ok(())
    }
}

/// Charge structural visits (including guides and the siblings examined by `up_to`) for
/// every image, but charge expanded art only to prefixes that include it. A retained clipping
/// path can be above the image, so its whole subtree enters with its enclosing group.
fn flatten_work(d: &Document, images: &[(usize, NodeId)], limit: usize) -> Option<(usize, bool)> {
    #[derive(Clone, Copy, Default)]
    struct Cost {
        own: usize,
        expanded: usize,
    }

    impl Cost {
        fn total(self) -> Option<usize> {
            self.own.checked_add(self.expanded)
        }
    }

    /// Round the largest stretch up in the same bounded quarter powers of two used
    /// by the clipboard symbol budget. Placed art can turn or shrink in one direction.
    /// Generated art without a known placement uses the per-pair step limit instead.
    #[derive(Clone, Copy, PartialEq, Eq, Hash)]
    enum Placement {
        Original,
        // The linear part of a known placement. Translation changes neither
        // step counts nor slice stretch, and excluding it lets copies share a count.
        Exact([u64; 4]),
        Scaled(i8),
        Unknown,
    }

    impl Placement {
        fn exact(self) -> Option<Affine> {
            match self {
                Self::Original => Some(Affine::IDENTITY),
                Self::Exact(bits) => {
                    let [a, b, c, d] = bits.map(f64::from_bits);
                    Some(Affine::new([a, b, c, d, 0., 0.]))
                }
                _ => None,
            }
        }

        fn through(self, xf: Affine) -> Self {
            // Translation alone leaves the blend spacing unchanged.
            if xf.as_coeffs()[..4] == [1., 0., 0., 1.] {
                return self;
            }
            if let Some(outer) = self.exact() {
                let [a, b, c, d, _, _] = (outer * xf).as_coeffs();
                if [a, b, c, d].into_iter().all(f64::is_finite) {
                    return Self::Exact([a, b, c, d].map(|v| if v == 0.0 { 0 } else { v.to_bits() }));
                }
                return Self::Unknown;
            }
            self.resized(vectorcraft_doc::image_quad::max_stretch(xf))
        }

        fn resized(self, stretch: f64) -> Self {
            let base = match self {
                Self::Original => 0.0,
                Self::Exact(bits) => {
                    let [a, b, c, d] = bits.map(f64::from_bits);
                    4.0 * vectorcraft_doc::image_quad::max_stretch(Affine::new([a, b, c, d, 0., 0.])).log2()
                }
                Self::Scaled(quarters) => f64::from(quarters),
                Self::Unknown => return Self::Unknown,
            };
            let quarters = (base + 4.0 * stretch.log2()).ceil();
            if quarters.is_nan() || quarters > 80.0 { Self::Unknown } else { Self::Scaled(quarters.max(-80.0) as i8) }
        }

        // A member of a group can grow by more than the enclosing group does.
        // Use the same matching and stretch estimate as the clipboard budget.
        fn between(self, a: &Node, b: &Node, depth: usize) -> Self {
            use vectorcraft_doc::blend::{member_pairs_of, step_stretches};
            if depth > vectorcraft_doc::depth::MAX_DRAWN_DEPTH || crate::cancel::is_cancelled() {
                return Self::Unknown;
            }
            if let Some(pairs) = member_pairs_of(a, b) {
                let mut bound = self.resized(1.0);
                for (a, b) in pairs {
                    if let (Some(a), Some(b)) = (a, b) {
                        bound = match (bound, self.between(a, b, depth + 1)) {
                            (Self::Scaled(a), Self::Scaled(b)) => Self::Scaled(a.max(b)),
                            _ => Self::Unknown,
                        };
                    }
                }
                bound
            } else if a.geometric_bounds().is_some() && b.geometric_bounds().is_some() {
                let (stretches, _) = step_stretches(a, b);
                self.resized(stretches[0].max(stretches[1]))
            } else {
                Self::Unknown
            }
        }

        fn steps(self, keys: &[Arc<Node>], spec: &vectorcraft_doc::BlendSpec) -> Vec<usize> {
            use vectorcraft_doc::blend::{KeyPlacing, blend_steps, most_blend_steps_at};
            match self {
                Self::Original => blend_steps(keys, spec),
                Self::Exact(_) => self.resized(1.0).steps(keys, spec),
                Self::Scaled(quarters) => most_blend_steps_at(keys, spec, (f64::from(quarters) / 4.0).exp2(), KeyPlacing::Turned),
                Self::Unknown => {
                    let steps = match spec.spacing {
                        vectorcraft_doc::BlendSpacing::Steps(n) => n.clamp(1, 1000) as usize,
                        _ => 1000,
                    };
                    vec![steps; keys.len().saturating_sub(1)]
                }
            }
        }
    }

    type InlinePlaces = Arc<HashMap<usize, Affine>>;

    #[derive(Clone, Copy, PartialEq, Eq, Hash)]
    struct Draw {
        shown: bool,
        recolored: bool,
        templates: bool,
        copied: bool,
    }

    impl Draw {
        fn copy(self) -> Self {
            Self { shown: true, copied: true, ..self }
        }
    }

    struct Count<'a> {
        symbols: HashMap<&'a str, &'a Node>,
        boxes: vectorcraft_doc::SymbolBoxes<'a>,
        memo: HashMap<(*const Node, Placement, Draw), Cost>,
        template_images: Vec<(usize, NodeId)>,
        inline_places: HashMap<*const vectorcraft_doc::TextObject, InlinePlaces>,
        // Keep a bounded number of exact placements, as the clipboard budget
        // does for distinct stretches. Other placements share their scale bound.
        exact_ways: HashSet<[u64; 4]>,
        // A cycle is still a cycle when each instance changes the scale.
        active: HashSet<*const Node>,
        limit: usize,
    }

    impl<'a> Count<'a> {
        fn add(&self, a: usize, b: usize) -> Option<usize> {
            a.checked_add(b).filter(|&total| total <= self.limit)
        }

        fn add_cost(&self, total: &mut Cost, extra: Cost) -> Option<()> {
            let own = self.add(total.own, extra.own)?;
            let expanded = self.add(total.expanded, extra.expanded)?;
            self.add(own, expanded)?;
            *total = Cost { own, expanded };
            Some(())
        }

        fn node(&mut self, n: &'a Node, depth: usize, placement: Placement, mut draw: Draw) -> Option<Cost> {
            if depth > vectorcraft_doc::depth::MAX_DRAWN_DEPTH || self.limit == 0 || crate::cancel::is_cancelled() {
                return None;
            }
            let placement = if let Placement::Exact(bits) = placement {
                if self.exact_ways.len() < 64 || self.exact_ways.contains(&bits) {
                    self.exact_ways.insert(bits);
                    placement
                } else {
                    placement.resized(1.0)
                }
            } else {
                placement
            };
            let ptr = std::ptr::from_ref(n);
            draw.shown &= draw.templates || !n.is_template();
            let key = (ptr, placement, draw);
            if let Some(&count) = self.memo.get(&key) {
                return Some(count);
            }
            if !self.active.insert(ptr) {
                return None;
            }
            let mut total = if draw.shown { self.extra(n, depth, placement, draw)? } else { Cost::default() };
            // Placement transforms linked masks even if they are disabled or
            // their owning object is hidden. Count only the stored structure,
            // not symbols or live copies that the mask doesn't draw.
            if draw.copied
                && let Some(mask) = n.extras().mask.as_ref().filter(|m| m.linked && (m.disabled || !draw.shown))
            {
                let cost = self.node(&mask.art, depth + 1, placement, Draw { shown: false, ..draw })?;
                total.own = self.add(total.own, cost.own)?;
            }
            total.own = self.add(total.own, 1)?;
            for child in n.children().into_iter().flatten() {
                let cost = self.node(child, depth + 1, placement, Draw { shown: draw.shown && child.visible, ..draw })?;
                total.own = self.add(total.own, cost.own)?;
                total.expanded = self.add(total.expanded, cost.expanded)?;
            }
            total.total().filter(|&cost| cost <= self.limit)?;
            self.active.remove(&ptr);
            self.memo.insert(key, total);
            Some(total)
        }

        fn inline_places(&mut self, t: &'a vectorcraft_doc::TextObject) -> InlinePlaces {
            self.inline_places
                .entry(std::ptr::from_ref(t))
                .or_insert_with(|| {
                    let doc = self.boxes.document();
                    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &doc.inline_resolved(t));
                    Arc::new(layout.inlines.iter().map(|g| (g.run, g.xf)).collect())
                })
                .clone()
        }

        fn extra(&mut self, n: &'a Node, depth: usize, placement: Placement, draw: Draw) -> Option<Cost> {
            let mut total = Cost::default();
            if let Some(mask) = n.extras().mask.as_ref().filter(|m| !m.disabled) {
                total = self.node(&mask.art, depth + 1, placement, Draw { shown: true, copied: draw.copied && mask.linked, ..draw })?;
            }
            match &n.kind {
                NodeKind::SymbolInstance { symbol, xf } => {
                    if let Some(art) = self.symbols.get(symbol.as_str()).copied() {
                        // Nested placement can be changed by the outer symbol. Bound the
                        // pieces of this symbol's own art, but not its already charged
                        // nested symbol art: the 9-slice map places objects drawing symbol
                        // art once, not once in each of the cells.
                        let (sliced, placed) = if let Some(outer) = placement.exact() {
                            // Use the composed transform, as the renderer does. The map
                            // already includes the surrounding instance's stretch.
                            match self.boxes.slice_map(symbol, outer * *xf) {
                                Some(map) => (true, Placement::Original.resized(map.max_stretch())),
                                None => (false, placement.through(*xf)),
                            }
                        } else if self.boxes.document().symbol_nine_slice(symbol).is_some() {
                            // A containing placement can change the slice map. Its cell
                            // transforms are no longer known from this instance alone.
                            (true, Placement::Unknown)
                        } else {
                            (false, placement.through(*xf))
                        };
                        let recolored = draw.recolored || vectorcraft_doc::symbol_overrides::repaints(n) || n.extras().repeater_color.is_some();
                        let mut cost = self.node(art, depth + 1, placed, Draw { recolored, ..draw.copy() })?;
                        if sliced {
                            cost.own = cost.own.checked_mul(vectorcraft_doc::MAX_SLICE_GROWTH as usize)?;
                        }
                        total.expanded = self.add(total.expanded, cost.total()?)?;
                    }
                }
                NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_some()) => {
                    let places = self.inline_places(t);
                    for (run, inline) in t.runs.iter().enumerate().filter_map(|(i, r)| Some((i, r.inline.as_ref()?))) {
                        let Some(art) = self.symbols.get(inline.symbol.as_str()).copied() else { continue };
                        // Overset graphics have no placement and the renderer does not draw them.
                        let Some(xf) = places.get(&run) else { continue };
                        let placed = placement.through(self.boxes.document().inline_placement(&inline.symbol, t.xf * *xf).xf);
                        let cost = self.node(art, depth + 1, placed, draw.copy())?.total()?;
                        total.expanded = self.add(total.expanded, cost)?;
                    }
                }
                NodeKind::Blend { children, spec } => self.blend_copies(children, spec, depth, placement, draw, &mut total)?,
                NodeKind::Repeat(r) => self.repeat_copies(r, depth, placement, draw, &mut total)?,
                NodeKind::Intertwine { children } => {
                    for child in children.iter().filter(|c| c.visible) {
                        let raised = vectorcraft_doc::intertwine::tier_areas(child).count();
                        if raised != 0 {
                            let cost = self.node(child, depth + 1, placement, draw.copy())?;
                            total.own = self.add(total.own, self.add(cost.own, 2)?.checked_mul(raised)?)?;
                            total.expanded = self.add(total.expanded, cost.expanded.checked_mul(raised)?)?;
                        }
                    }
                }
                _ => {}
            }
            Some(total)
        }

        fn pair_stains(a: &Node, b: &Node, depth: usize) -> bool {
            if depth > vectorcraft_doc::depth::MAX_DRAWN_DEPTH || crate::cancel::is_cancelled() {
                return true;
            }
            let stains = |inst: &Node, other: &Node| {
                matches!(inst.kind, NodeKind::SymbolInstance { .. }) && vectorcraft_doc::symbol_overrides::stain(other).is_some()
            };
            if stains(a, b) || stains(b, a) {
                return true;
            }
            vectorcraft_doc::blend::member_pairs_of(a, b).is_some_and(|pairs| {
                pairs.into_iter().any(|(a, b)| match (a, b) {
                    (Some(a), Some(b)) => Self::pair_stains(a, b, depth + 1),
                    _ => false,
                })
            })
        }

        // A paired group can both reveal hidden members and share a member of
        // one key with several members of the other. The key's existing cost
        // covers its first structural visit; later uses are whole extra copies.
        fn blend_member_extra(
            &mut self,
            member: &'a Node,
            key: &'a Node,
            repeated: bool,
            depth: usize,
            placement: Placement,
            draw: Draw,
        ) -> Option<Cost> {
            if repeated {
                return self.node(member, depth, placement, draw);
            }
            if member.visible || std::ptr::eq(member, key) {
                return Some(Cost::default());
            }
            // Lerp::step makes even a hidden paired member visible. The
            // structural visits (including transformed linked masks) were
            // counted already, so add only the newly drawn work.
            let hidden = self.node(member, depth, placement, Draw { shown: false, ..draw })?;
            let drawn = self.node(member, depth, placement, draw)?;
            Some(Cost { own: drawn.own.checked_sub(hidden.own)?, expanded: drawn.expanded.checked_sub(hidden.expanded)? })
        }

        fn blend_member_copies(&mut self, a: &'a Node, b: &'a Node, depth: usize, placement: Placement, draw: Draw, cost: &mut Cost) -> Option<()> {
            if depth > vectorcraft_doc::depth::MAX_DRAWN_DEPTH || crate::cancel::is_cancelled() {
                return None;
            }
            let Some(pairs) = vectorcraft_doc::blend::member_pairs_of(a, b) else { return Some(()) };
            // A key was counted once, independently of the other key. Use
            // separate sets at each group: equal pointers across sides do not
            // consume each other's first visit, and nested groups have their
            // own pairing (including a path standing in for a group of one).
            let mut seen = [HashSet::new(), HashSet::new()];
            for (left, right) in pairs {
                if crate::cancel::is_cancelled() {
                    return None;
                }
                for ((member, key), seen) in [(left, a), (right, b)].into_iter().zip(&mut seen) {
                    if let Some(member) = member {
                        let repeated = !seen.insert(std::ptr::from_ref(member));
                        let extra = self.blend_member_extra(member, key, repeated, depth + 1, placement, draw)?;
                        self.add_cost(cost, extra)?;
                    }
                }
                match (left, right) {
                    (Some(left), Some(right)) => self.blend_member_copies(left, right, depth + 1, placement, draw, cost)?,
                    // An unmatched group blends against its collapsed copy.
                    // Count hidden descendants on both sides as an upper bound,
                    // since those descendants also become visible in the step.
                    (Some(member), None) | (None, Some(member)) => {
                        self.blend_member_copies(member, member, depth + 1, placement, draw, cost)?;
                    }
                    (None, None) => {}
                }
            }
            Some(())
        }

        fn blend_copies(
            &mut self,
            children: &'a [Arc<Node>],
            spec: &vectorcraft_doc::BlendSpec,
            depth: usize,
            placement: Placement,
            draw: Draw,
            total: &mut Cost,
        ) -> Option<()> {
            if crate::cancel::is_cancelled() {
                return None;
            }
            let mut steps = placement.steps(children, spec);
            if draw.recolored && placement != Placement::Unknown && matches!(spec.spacing, vectorcraft_doc::BlendSpacing::SmoothColor) {
                // Like the clipboard budget, include uniform paint: keys that
                // share one color can space their steps by distance instead.
                // Arbitrary overrides can change their contrast as well.
                use vectorcraft_color::Color;
                for colors in [&[Color::BLACK][..], &[Color::BLACK, Color::WHITE][..]] {
                    let mut painted = vectorcraft_doc::pattern::in_solid_colors(children, colors);
                    for (key, color) in painted.iter_mut().zip(colors.iter().cycle()) {
                        vectorcraft_doc::symbol_overrides::tint_node(Arc::make_mut(key), color, 1.0);
                    }
                    for (made, other) in steps.iter_mut().zip(placement.steps(&painted, spec)) {
                        *made = (*made).max(other);
                    }
                }
            }
            // One intermediate step can contain art from both of its keys.
            // Count expanded art as well as the key objects, separately from the tree walk.
            for (pair, steps) in children.windows(2).zip(steps) {
                if steps == 0 {
                    continue;
                }
                let copied = placement.between(&pair[0], &pair[1], depth + 1);
                let recolored = draw.recolored || Self::pair_stains(&pair[0], &pair[1], depth + 1);
                let copied_draw = Draw { recolored, ..draw.copy() };
                let mut step = self.node(&pair[0], depth + 1, copied, copied_draw)?;
                let other = self.node(&pair[1], depth + 1, copied, copied_draw)?;
                self.add_cost(&mut step, other)?;
                self.blend_member_copies(&pair[0], &pair[1], depth + 1, copied, copied_draw, &mut step)?;
                self.add_cost(total, Cost { own: step.own.checked_mul(steps)?, expanded: step.expanded.checked_mul(steps)? })?;
            }
            Some(())
        }

        fn repeat_copies(
            &mut self,
            r: &'a vectorcraft_doc::RepeatSpec,
            depth: usize,
            placement: Placement,
            draw: Draw,
            total: &mut Cost,
        ) -> Option<()> {
            // Count the source and nested live art for every retained copy.
            // The source's tree visits are accounted separately.
            let doc = self.boxes.document();
            let copied_draw = Draw { recolored: draw.recolored || r.samples_colors(), ..draw.copy() };
            if matches!(r.kind, vectorcraft_doc::RepeatKind::Repeater(_))
                && let Some(outer) = placement.exact()
            {
                // The Repeater lays out its cells after the containing
                // placement, so measure its placed source and boundary.
                let mut placed;
                let repeat = if outer == Affine::IDENTITY {
                    r
                } else {
                    placed = r.clone();
                    placed.transform(outer, false);
                    &placed
                };
                let transforms = repeat.transforms_by_source(Some(doc));
                let source = r.repeated();
                let (mut whole, mut single) = ((0usize, 0.0_f64), vec![(0usize, 0.0_f64); source.len()]);
                total.own = self.add(total.own, transforms.len())?;
                for (xf, index) in transforms {
                    let Some((copies, stretch)) = (if let Some(i) = index { single.get_mut(i) } else { Some(&mut whole) }) else { continue };
                    *copies += 1;
                    let scale = vectorcraft_doc::image_quad::max_stretch(xf * outer);
                    *stretch = if scale.is_finite() { stretch.max(scale) } else { f64::INFINITY };
                }
                // A template can draw only one of its sources per copy.
                for (child, (copies, stretch)) in source.iter().zip(single) {
                    let copies = whole.0.checked_add(copies)?;
                    if copies == 0 {
                        continue;
                    }
                    let copied = Placement::Original.resized(whole.1.max(stretch));
                    let cost = self.node(child, depth + 1, copied, copied_draw)?;
                    total.own = self.add(total.own, cost.own.checked_mul(copies)?)?;
                    total.expanded = self.add(total.expanded, cost.expanded.checked_mul(copies)?)?;
                }
            } else {
                let repeater = matches!(r.kind, vectorcraft_doc::RepeatKind::Repeater(_));
                // A scale bound alone doesn't describe the shear that relays
                // out a Repeater (e.g. distance along a stretched guide).
                // Use its hard copy limit rather than its unstretched layout.
                let copies = if repeater { vectorcraft_doc::repeater::MAX_REPEATER_CELLS } else { r.instances(Some(doc)) };
                if copies != 0 {
                    let copied = if repeater { Placement::Unknown } else { placement.resized(1.0) };
                    let mut source = Cost { own: 1, expanded: 0 };
                    for child in r.repeated() {
                        let cost = self.node(child, depth + 1, copied, copied_draw)?;
                        source.own = self.add(source.own, cost.own)?;
                        source.expanded = self.add(source.expanded, cost.expanded)?;
                    }
                    total.own = self.add(total.own, source.own.checked_mul(copies)?)?;
                    total.expanded = self.add(total.expanded, source.expanded.checked_mul(copies)?)?;
                }
            }
            Some(())
        }

        fn prefix(
            &mut self,
            n: &'a Node,
            images: &[(usize, NodeId)],
            at: &mut usize,
            (forced, parent_shown, parent_template): (Option<usize>, bool, bool),
            depth: usize,
            total: &mut usize,
        ) -> Option<()> {
            if depth > vectorcraft_doc::depth::MAX_DRAWN_DEPTH || crate::cancel::is_cancelled() {
                return None;
            }
            let first = forced.unwrap_or(*at);
            *at += 1;
            *total = self.add(*total, images.len())?;
            let remaining = images.len() - images.partition_point(|&(index, _)| index < first);
            let shown = parent_shown && n.visible;
            let in_template = parent_template || n.is_template();
            let template_count = self.template_images.len() - self.template_images.partition_point(|&(index, _)| index < first);
            if shown {
                for (count, templates) in [(if in_template { 0 } else { remaining - template_count }, false), (template_count, true)] {
                    if count != 0 {
                        let draw = Draw { shown: true, recolored: false, templates, copied: false };
                        let extras = self.extra(n, depth, Placement::Original, draw)?.total()?;
                        *total = self.add(*total, extras.checked_mul(count)?)?;
                    }
                }
            }
            let clip = n.clipping_path_index();
            for (k, child) in n.children().into_iter().flatten().enumerate() {
                self.prefix(child, images, at, (if Some(k) == clip { Some(first) } else { forced }, shown, in_template), depth + 1, total)?;
            }
            Some(())
        }
    }

    let mut symbols = HashMap::new();
    for symbol in &d.symbols {
        symbols.entry(symbol.name.as_str()).or_insert(symbol.art.as_ref());
    }
    // Without symbol templates, appearance_symbols walks only stored symbols.
    // The two filtering calls each walk other roots once; symbols get six
    // walks. With symbol templates, symbol reference discovery visits all roots.
    let (mut templates, mut symbol_templates, mut symbol_nodes, mut other_nodes) = (false, false, 0usize, 0usize);
    for (i, root) in d.art_roots().enumerate() {
        let symbol = i >= d.layers.len() && i - d.layers.len() < d.symbols.len();
        vectorcraft_doc::swatches::walk_with_masks(root, &mut |n| {
            templates |= n.is_template();
            if symbol {
                symbol_templates |= n.is_template();
                symbol_nodes = symbol_nodes.saturating_add(1);
            } else {
                other_nodes = other_nodes.saturating_add(1);
            }
        });
    }
    let template_images: Vec<_> = if templates {
        images
            .iter()
            .copied()
            .filter(|&(_, id)| d.ancestry(id).unwrap_or_default().iter().any(|a| d.node(*a).is_some_and(Node::is_template)))
            .collect()
    } else {
        Vec::new()
    };
    let mut total = if templates {
        let filtering = symbol_nodes.checked_mul(6)?.checked_add(other_nodes.checked_mul(if symbol_templates { 6 } else { 2 })?)?;
        // Template images first convert all template layers, including symbol
        // definitions, to ordinary layers.
        let plain = symbol_nodes.checked_add(other_nodes)?.checked_mul(template_images.len())?;
        filtering.checked_mul(images.len())?.checked_add(plain).filter(|&n| n <= limit)?
    } else {
        0
    };
    let mut count = Count {
        symbols,
        boxes: d.symbol_boxes().quick(),
        memo: HashMap::new(),
        template_images,
        inline_places: HashMap::new(),
        exact_ways: HashSet::new(),
        active: HashSet::new(),
        limit,
    };
    let mut at = 0;
    for layer in &d.layers {
        count.prefix(layer, images, &mut at, (None, true, false), 1, &mut total)?;
    }
    Some((total, templates))
}

/// Replace each of `images` (from [`see_through_images`]) with an opaque image of what shows
/// where it is, clipped to where it changes that; one that changes nothing is left out. Each is
/// rendered from `d` as it was, so images over one another flatten as they look.
fn flatten_images(
    cmd: &str,
    d: &mut Document,
    images: &[(usize, NodeId)],
    mut fonts: Option<&mut BTreeSet<UsedFont>>,
    budget: &mut FlattenBudget,
) -> Result<()> {
    if images.is_empty() {
        return Ok(());
    }
    crate::cancel::check()?;
    let estimated = flatten_work(d, images, budget.work);
    // Cancellation may arrive while estimating, including when the work cap
    // is exceeded. Report that before a limit error or consuming the budget.
    crate::cancel::check()?;
    let (work, templates) = estimated.ok_or_else(|| FlattenBudget::too_much(cmd, "object work"))?;
    budget.work -= work;
    let src = d.clone();
    for &(at, id) in images {
        crate::cancel::check()?;
        let Some((parent, idx, _)) = d.position(id) else { continue };
        let flat = flattened(cmd, &src, at, id, fonts.as_deref_mut(), budget, templates)?;
        d.remove(id)?;
        if let Some(flat) = flat {
            let png = flat.png;
            let key = super::super::menucmds::unique_key(d, "flattened");
            d.images.insert(key.clone(), ImageBlob::new("image/png", png));
            let image =
                ImageObject { key, width: flat.width, height: flat.height, xf: flat.xf, link: None, placement: Default::default(), pixels: None };
            let image = Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)));
            let mut group = super::super::rasterfx::clip_group(d, flat.clip, FillRule::NonZero, image);
            group.name = src.node(id).and_then(|n| n.name.clone());
            d.insert(parent, idx, group)?;
        }
    }
    Ok(())
}

/// An image made by [`flattened`]: PNG pixels, their place, and the outline they are clipped to.
struct Flat {
    png: Vec<u8>,
    width: u32,
    height: u32,
    xf: Affine,
    clip: PathData,
}

/// Highest and lowest resolution of a flattened image (pixels per inch); it takes the image's own
/// in between.
const MAX_PPI: f64 = 600.0;
const MIN_PPI: f64 = 72.0;
/// A rendered pixel channel changes when it changes by more than this.
const CHANGED: u8 = 2;
/// The clip outline follows the rendered pixels, in blocks of them when there would be more than
/// this many: a huge image's clip would have millions of anchors.
const MAX_CELLS: usize = 4 << 20;
/// How far (in cells) the clip outline may stray from the staircase it smooths.
const SMOOTH: f64 = 0.35;

/// The image `id` (the `at`th node in paint order of `src`) flattened: `src` drawn up to and
/// including it, over white, cropped and clipped to the cells where drawing it changes the
/// result. `None` when it changes nothing. An image on a template layer is drawn with the art of the
/// template layers, which the file holds, and none of it dimmed. Other images are drawn without it.
fn flattened(
    cmd: &str,
    src: &Document,
    at: usize,
    id: NodeId,
    fonts: Option<&mut BTreeSet<UsedFont>>,
    budget: &mut FlattenBudget,
    templates: bool,
) -> Result<Option<Flat>> {
    let (Some(n), Some(bounds)) = (src.node(id), src.bounds_of(&[id], true)) else { return Ok(None) };
    let NodeKind::Image(im) = &n.kind else { return Ok(None) };
    // The image's own resolution (points per pixel from its placement).
    let pt = im.xf.determinant().abs().sqrt();
    let ppi = if pt.is_finite() && pt > 0.0 { (72.0 / pt).clamp(MIN_PPI, MAX_PPI) } else { MIN_PPI };
    let area = (bounds.width() * bounds.height()).max(1.0);
    // No side longer than the renderer draws (rounded up to whole pixels below).
    let longest = (f64::from(vectorcraft_render::MAX_RASTER_SIDE) - 2.0) / bounds.width().max(bounds.height()).max(1.0);
    let scale = (ppi / 72.0).min((super::super::menucmds::MAX_PIXELS / area).sqrt()).min(longest);
    if !(scale.is_finite() && scale > 0.0) {
        return Ok(None);
    }
    let region = Rect::new(
        bounds.x0,
        bounds.y0,
        bounds.x0 + (bounds.width() * scale).ceil().max(1.0) / scale,
        bounds.y0 + (bounds.height() * scale).ceil().max(1.0) / scale,
    );
    let (width, height) = vectorcraft_render::region_pixels(region, scale);
    let pixels = (width as usize).checked_mul(height as usize).ok_or_else(|| bad(cmd, "too many pixels to flatten a legacy .ai image"))?;
    FlattenBudget::check_flatten_work(cmd, &mut budget.pixels, 2, pixels, "rendered pixels")?;
    let mut with = src.clone();
    let mut i = 0;
    with.layers = src.layers.iter().filter_map(|l| up_to(l, at, &mut i)).map(Arc::new).collect();
    let around = src.ancestry(id).unwrap_or_default();
    if around.iter().any(|a| src.node(*a).is_some_and(Node::is_template)) {
        with = with_plain_templates(with);
    }
    let mut without = with.clone();
    without.remove(id)?;
    let mut r = vectorcraft_render::Renderer::for_pictures();
    let opts = vectorcraft_render::RenderOptions { background: Some([255; 4]), skip_templates: true, rasterize_bands: true, ..Default::default() };
    let shown_doc = if templates { with.without_template_sublayers() } else { Cow::Borrowed(&with) };
    let under_doc = if templates { without.without_template_sublayers() } else { Cow::Borrowed(&without) };
    let shown = r.render_region_with(&shown_doc, region, scale, &opts);
    let under = r.render_region_with(&under_doc, region, scale, &opts);
    let (w, h) = (shown.width as usize, shown.height as usize);
    if w == 0 || h == 0 || shown.pixels.len() != w * h * 4 || under.pixels.len() != shown.pixels.len() {
        return Ok(None);
    }
    // The cells where it changes anything: its pixels, or blocks of them for a huge image.
    let c = if w * h <= MAX_CELLS { 1 } else { ((w * h) as f64 / MAX_CELLS as f64).sqrt().ceil() as usize };
    let (cw, ch) = (w.div_ceil(c), h.div_ceil(c));
    let mut changed = vec![false; cw * ch];
    for (k, (a, b)) in shown.pixels.as_chunks::<4>().0.iter().zip(under.pixels.as_chunks::<4>().0).enumerate() {
        if a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > CHANGED) {
            let (x, y) = (k % w, k / w);
            if let Some(cell) = changed.get_mut(y / c * cw + x / c) {
                *cell = true;
            }
        }
    }
    // Grown by a cell, so the clip takes in the whole anti-aliased edge: where the image changes
    // nothing it is the art under it, so a clip a little too large shows nothing more.
    let cells = grown(&changed, cw, ch);
    let marked = || cells.iter().enumerate().filter(|(_, on)| **on).map(|(k, _)| (k % cw, k / cw));
    let (Some(x0), Some(x1), Some(y0), Some(y1)) =
        (marked().map(|p| p.0).min(), marked().map(|p| p.0).max(), marked().map(|p| p.1).min(), marked().map(|p| p.1).max())
    else {
        return Ok(None);
    };
    // Crop to them.
    let (px0, py0) = (x0 * c, y0 * c);
    let (px1, py1) = (((x1 + 1) * c).min(w), ((y1 + 1) * c).min(h));
    let mut pixels = Vec::with_capacity((px1 - px0) * (py1 - py0) * 4);
    for y in py0..py1 {
        pixels.extend_from_slice(shown.pixels.get((y * w + px0) * 4..(y * w + px1) * 4).unwrap_or_default());
    }
    let crop = vectorcraft_render::Rendered { width: (px1 - px0) as u32, height: (py1 - py0) as u32, pixels };
    let png = crop.to_png().map_err(EngineError::Other)?;
    let at = |x: usize, y: usize| Point::new(region.x0 + (x.min(w)) as f64 / scale, region.y0 + (y.min(h)) as f64 / scale);
    // A cell corner, in cells, as a point of the page.
    let (wf, hf, cf) = (w as f64, h as f64, c as f64);
    let page = |(x, y): (f64, f64)| Point::new(region.x0 + (x * cf).clamp(0.0, wf) / scale, region.y0 + (y * cf).clamp(0.0, hf) / scale);
    let mut clip = PathData::new(vec![]);
    for comp in vectorcraft_trace::trace_mask(&cells, cw, ch) {
        for lp in std::iter::once(&comp.outer).chain(&comp.holes) {
            let anchors: Vec<Anchor> = smoothed(&lp.pts).into_iter().map(|p| Anchor::corner(page(p))).collect();
            if anchors.len() >= 3 {
                clip.subpaths.push(SubPath::new(anchors, true));
            }
        }
    }
    if let Some(fonts) = fonts {
        // With the image, whose opacity mask can hold type.
        fonts.extend(flattened_image_fonts(&with, &clip));
    }
    let xf = Affine::translate(at(px0, py0).to_vec2()) * Affine::scale(1.0 / scale);
    Ok(Some(Flat { png, width: crop.width, height: crop.height, xf, clip }))
}

/// `n` without the nodes after the `last`th in paint order (`i` counts them, as
/// [`Document::walk`] does); `None` when `n` itself comes after it. A clip group or clipping layer
/// keeps its clipping path wherever it is among its members (on top, as Make Clipping Mask leaves
/// it): it clips what is kept, and its fill is painted under it.
fn up_to(n: &Node, last: usize, i: &mut usize) -> Option<Node> {
    if *i > last {
        return None;
    }
    *i += 1;
    let mut n = n.clone();
    let clip = n.clipping_path_index();
    if let Some(ch) = n.children_mut() {
        let kept: Vec<Arc<Node>> = ch
            .iter()
            .enumerate()
            .filter_map(|(k, c)| match up_to(c, last, i) {
                Some(c) => Some(Arc::new(c)),
                None if Some(k) == clip => Some(c.clone()),
                None => None,
            })
            .collect();
        *ch = kept;
    }
    Some(n)
}

/// `mask` (`w × h` cells) with every cell next to a set one set too.
fn grown(mask: &[bool], w: usize, h: usize) -> Vec<bool> {
    let set = |x: usize, y: usize| mask.get(y * w + x).copied().unwrap_or(false);
    let mut out = vec![false; mask.len()];
    for (k, cell) in out.iter_mut().enumerate() {
        let (x, y) = (k % w, k / w);
        *cell = (y.saturating_sub(1)..(y + 2).min(h)).any(|y| (x.saturating_sub(1)..(x + 2).min(w)).any(|x| set(x, y)));
    }
    out
}

/// A loop of cell corners (a staircase) as a smooth outline, in cells: the middle of each cell
/// edge along it, so that a run of one-cell steps becomes the sloped line it stands for, without
/// the points that lie (within [`SMOOTH`]) on a straight line between their neighbours.
fn smoothed(pts: &[(i32, i32)]) -> Vec<(f64, f64)> {
    let mut mids = Vec::with_capacity(pts.len());
    for (k, &(ax, ay)) in pts.iter().enumerate() {
        let Some(&(bx, by)) = pts.get(k + 1).or(pts.first()) else { break };
        let (dx, dy) = ((bx - ax).signum(), (by - ay).signum());
        let steps = (bx - ax).unsigned_abs().max((by - ay).unsigned_abs());
        for i in 0..steps as i32 {
            let (x, y) = (ax + dx * i, ay + dy * i);
            mids.push((f64::from(x) + 0.5 * f64::from(dx), f64::from(y) + 0.5 * f64::from(dy)));
        }
    }
    simplify_closed(&mids, SMOOTH)
}

/// The points of closed polyline `pts` that Douglas–Peucker keeps with tolerance `tol`.
fn simplify_closed(pts: &[(f64, f64)], tol: f64) -> Vec<(f64, f64)> {
    let n = pts.len();
    if n < 4 {
        return pts.to_vec();
    }
    let d2 = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).powi(2) + (a.1 - b.1).powi(2);
    let Some(&first) = pts.first() else { return vec![] };
    // Split at the first point and the point farthest from it: two open runs.
    let far = (1..n).max_by(|&i, &j| d2(first, pts[i]).total_cmp(&d2(first, pts[j]))).unwrap_or(n / 2);
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[far] = true;
    let mut todo = vec![(0, far), (far, n)];
    while let Some((a, b)) = todo.pop() {
        if b <= a + 1 {
            continue;
        }
        let (p, q) = (pts[a], pts[b % n]);
        let (ux, uy) = (q.0 - p.0, q.1 - p.1);
        let len = ux.hypot(uy);
        let dist = |r: (f64, f64)| if len > 0.0 { ((r.0 - p.0) * uy - (r.1 - p.1) * ux).abs() / len } else { d2(p, r).sqrt() };
        let Some((m, dm)) = (a + 1..b).map(|i| (i, dist(pts[i]))).max_by(|x, y| x.1.total_cmp(&y.1)) else { continue };
        if dm > tol {
            keep[m] = true;
            todo.push((a, m));
            todo.push((m, b));
        }
    }
    pts.iter().zip(&keep).filter(|(_, k)| **k).map(|(p, _)| *p).collect()
}

fn note(warnings: &mut Vec<String>, w: &str) {
    if !warnings.iter().any(|x| x == w) {
        warnings.push(w.to_string());
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod flatten_budget_tests {
    use super::*;
    use serde_json::json;

    fn partial_image(d: &mut Document, x: f64) -> Node {
        if !d.images.contains_key("partial") {
            let png = craft_image_codecs::Image::from_raw(
                10,
                10,
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U8,
                [255, 0, 0, 127].repeat(100),
            )
            .unwrap();
            let png = craft_image_codecs::encode(&png, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
            d.images.insert("partial".into(), ImageBlob::new("image/png", png));
        }
        Node::new(
            d.alloc_id(),
            NodeKind::Image(Box::new(ImageObject {
                key: "partial".into(),
                width: 10,
                height: 10,
                xf: Affine::translate((x, 10.)),
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        )
    }

    #[test]
    fn legacy_ai_flattening_counts_opacity_mask_art() {
        use craft_geom::shapes;
        use vectorcraft_color::Color;
        use vectorcraft_doc::{Appearance, OpacityMask};

        let mut d = Document::new(50., 50.);
        let parent = d.layers[0].id;
        let image = partial_image(&mut d, 10.);
        let image_id = image.id;
        let group = d.alloc_id();
        d.insert(Some(parent), 0, Node::group(group, vec![Arc::new(image)])).unwrap();

        let flatten = |doc: &mut Document, work| {
            let images = see_through_images(doc, SeeThrough::Flatten);
            assert_eq!(images.len(), 1);
            flatten_images("document.save", doc, &images, None, &mut FlattenBudget::new(work, 10_000))
        };
        // Layer + group + image fit without mask art.
        flatten(&mut d.clone(), 3).unwrap();

        let path = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(10., 10., 20., 20.)),
            Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0),
        );
        let mask = Node::group(d.alloc_id(), vec![Arc::new(path)]);
        d.node_mut(group).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));

        d.node_mut(group).unwrap().extras_mut().mask.as_mut().unwrap().disabled = true;
        flatten(&mut d.clone(), 3).unwrap();
        d.node_mut(group).unwrap().extras_mut().mask.as_mut().unwrap().disabled = false;

        let error = flatten(&mut d, 3).unwrap_err().to_string();
        assert!(error.contains("object work"), "{error}");
        assert!(d.node(image_id).is_some(), "budget rejection precedes removal");
        // The two additional nodes form the mask root and its drawn path.
        flatten(&mut d, 5).unwrap();
    }

    fn instance(d: &mut Document, name: &str) -> Node {
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY })
    }

    fn symbol(d: &mut Document, name: &str, art: Node) {
        d.symbols.push(vectorcraft_doc::Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
    }

    #[test]
    fn legacy_ai_flattening_counts_nested_symbol_instances_and_guides() {
        use craft_geom::shapes;
        use vectorcraft_color::Color;
        use vectorcraft_doc::Appearance;

        let mut d = Document::new(50., 50.);
        let layer = d.layers[0].id;
        let path = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(10., 10., 20., 20.)),
            Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0),
        );
        symbol(&mut d, "inner", path);
        let inner = instance(&mut d, "inner");
        let outer = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
        symbol(&mut d, "outer", outer);
        for idx in 0..2 {
            let placed = instance(&mut d, "outer");
            d.insert(Some(layer), idx, placed).unwrap();
        }
        let image = partial_image(&mut d, 10.);
        d.insert(Some(layer), 2, image).unwrap();
        let guide = Node::new(d.alloc_id(), NodeKind::RulerGuide { vertical: true, pos: 12., artboard: None, angle: 0. });
        d.insert(Some(layer), 3, guide).unwrap();

        // Layer, image, guide and two instances each of outer(group, inner instance, path).
        assert_eq!(flatten_work(&d, &see_through_images(&d, SeeThrough::Flatten), 11), Some((11, false)));
        assert_eq!(flatten_work(&d, &see_through_images(&d, SeeThrough::Flatten), 10), None, "the ruler guide still costs a visit");
        let error = encode_with_budget(
            "document.save",
            super::super::format("ai").unwrap(),
            &d,
            &json!({"aiVersion": "7"}),
            LinkBase::file(None),
            FlattenBudget::new(5, 10_000),
        )
        .err()
        .expect("the plain instances exceed the flattening work limit")
        .to_string();
        assert!(error.contains("object work"), "{error}");
        let images = see_through_images(&d, SeeThrough::Flatten);
        assert_eq!(images.len(), 1);
        let error = flatten_images("document.save", &mut d.clone(), &images, None, &mut FlattenBudget::new(5, 10_000)).unwrap_err().to_string();
        assert!(error.contains("object work"), "{error}");
        flatten_images("document.save", &mut d, &images, None, &mut FlattenBudget::new(11, 10_000)).unwrap();
    }

    #[test]
    fn legacy_ai_flattening_counts_sliced_symbol_art() {
        use craft_geom::shapes;
        use vectorcraft_color::{Gradient, GradientPaint};
        use vectorcraft_doc::{Appearance, SymbolNineSlice};

        let mut d = Document::new(50., 50.);
        let layer = d.layers[0].id;
        let path = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0., 0., 20., 20.)),
            Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(Gradient::default()))), Paint::None, 0.),
        );
        symbol(&mut d, "sliced", path);
        let xf = Affine::scale_non_uniform(2., 1.5);
        let placed = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "sliced".into(), xf });
        d.insert(Some(layer), 0, placed).unwrap();
        let image = partial_image(&mut d, 10.);
        d.insert(Some(layer), 1, image).unwrap();
        let images = see_through_images(&d, SeeThrough::Flatten);
        assert_eq!(images.len(), 1);
        let run = |doc: &mut Document| flatten_images("document.save", doc, &images, None, &mut FlattenBudget::new(4, 10_000));
        run(&mut d.clone()).unwrap();
        d.set_symbol_nine_slice("sliced", Some(SymbolNineSlice::default()));
        let map = d.symbol_slice_map("sliced", xf).unwrap();
        assert!(map.most_placed(&d.symbols[0].art, &d) > 1);
        assert!(run(&mut d).unwrap_err().to_string().contains("object work"));
    }

    #[test]
    fn legacy_ai_flattening_keeps_short_blends_in_slightly_scaled_slices() {
        use craft_geom::shapes;
        use vectorcraft_color::Color;
        use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec, SymbolNineSlice};

        for nested in [false, true] {
            let mut d = Document::new(100., 100.);
            let layer = d.layers[0].id;
            let keys = [0., 60.]
                .map(|x| {
                    Arc::new(Node::path(
                        d.alloc_id(),
                        shapes::rectangle(Rect::new(x, 0., x + 10., 20.)),
                        Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.),
                    ))
                })
                .to_vec();
            let spec = BlendSpec { spacing: BlendSpacing::Distance(10.), ..Default::default() };
            assert!(vectorcraft_doc::blend::blend_steps(&keys, &spec)[0] < 10);
            let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: keys, spec: Box::new(spec) });
            symbol(&mut d, "sliced blend", blend);
            d.set_symbol_nine_slice("sliced blend", Some(SymbolNineSlice::default()));
            let xf = Affine::scale(1.1);
            let both = xf * xf;
            let map = d.symbol_slice_map("sliced blend", both).unwrap();
            assert!(map.max_stretch() > 1.0 && map.max_stretch() < 2.0);
            let (name, placed_xf) = if nested {
                let inner = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "sliced blend".into(), xf });
                symbol(&mut d, "outer", inner);
                ("outer", xf)
            } else {
                ("sliced blend", both)
            };
            let placed = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: placed_xf });
            d.insert(Some(layer), 0, placed).unwrap();
            let image = partial_image(&mut d, 10.);
            d.insert(Some(layer), 1, image).unwrap();
            let images = see_through_images(&d, SeeThrough::Flatten);
            assert_eq!(images.len(), 1);
            // The 28-piece allowance applies to at most the short placed blend,
            // not 1,000 generated steps. The latter would cost over 56,000 visits.
            assert!(flatten_work(&d, &images, 3).is_none());
            flatten_images("document.save", &mut d, &images, None, &mut FlattenBudget::new(28 * 25 + 4, 10_000)).unwrap();
        }
    }

    #[test]
    fn legacy_ai_flattening_counts_short_blends_at_repeater_copy_scale() {
        use craft_geom::shapes;
        use vectorcraft_color::Color;
        use vectorcraft_doc::blend::{KeyPlacing, blend_steps, most_blend_steps_at};
        use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec, RepeatKind, RepeatSpec};

        for content in [100., 200.] {
            let mut d = Document::new(100., 100.);
            let layer = d.layers[0].id;
            let fill = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.);
            let keys =
                [0., 60.].map(|x| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 0., x + 10., 20.)), fill.clone()))).to_vec();
            let spec = BlendSpec { spacing: BlendSpacing::Distance(10.), ..Default::default() };
            let plain_steps = blend_steps(&keys, &spec)[0];
            let source = Node::new(d.alloc_id(), NodeKind::Blend { children: keys.clone(), spec: Box::new(spec.clone()) });
            let boundary = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-200., -150., 400., 160.)), fill);
            let mut repeat = RepeatSpec::repeater(vec![Arc::new(source)], Arc::new(boundary));
            let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("expected a Repeater") };
            grid.content = content;
            let transforms = repeat.transforms_by_source(Some(&d));
            let copies = transforms.len();
            assert!(copies > 1);
            let stretch = transforms.iter().map(|(xf, _)| vectorcraft_doc::image_quad::max_stretch(*xf)).fold(0.0, f64::max);
            let rounded = ((4.0 * stretch.log2()).ceil() / 4.0).exp2();
            let placed_steps = most_blend_steps_at(&keys, &spec, rounded, KeyPlacing::Turned)[0];
            assert!(placed_steps < 100, "short placed blends: {placed_steps}");
            if content > 100. {
                assert!(placed_steps > plain_steps);
            }
            let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(repeat));
            d.insert(Some(layer), 0, repeat).unwrap();
            let image = partial_image(&mut d, 10.);
            d.insert(Some(layer), 1, image).unwrap();
            let images = see_through_images(&d, SeeThrough::Flatten);
            assert_eq!(images.len(), 1);
            // Seven structural visits, the original key pair's steps, and the
            // measured steps of each retained copy (including its group).
            let limit = 7 + 2 * plain_steps + copies * (4 + 2 * placed_steps);
            assert!(flatten_work(&d, &images, limit - 1).is_none());
            flatten_images("document.save", &mut d, &images, None, &mut FlattenBudget::new(limit, 10_000)).unwrap();
        }
    }

    #[test]
    fn legacy_ai_flattening_keeps_short_blends_in_inline_and_blended_art() {
        use craft_geom::shapes;
        use vectorcraft_color::Color;
        use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec, CharStyle, InlineArt, TextObject, TextRun};

        for inline in [false, true] {
            let mut d = Document::new(100., 100.);
            let layer = d.layers[0].id;
            let mut blend = |y| {
                let keys = [0., 60.]
                    .map(|x| {
                        Arc::new(Node::path(
                            d.alloc_id(),
                            shapes::rectangle(Rect::new(x, y, x + 10., y + 20.)),
                            Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.),
                        ))
                    })
                    .to_vec();
                Node::new(
                    d.alloc_id(),
                    NodeKind::Blend { children: keys, spec: Box::new(BlendSpec { spacing: BlendSpacing::Distance(10.), ..Default::default() }) },
                )
            };
            let first = blend(0.);
            let art = if inline {
                symbol(&mut d, "inline blend", first);
                let mut t = TextObject::point(Point::new(10., 20.), "", CharStyle::default());
                t.runs = vec![TextRun::inline(InlineArt::new("inline blend"), CharStyle::default())];
                // The renderer can lay out the actual placement.
                assert_eq!(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &d.inline_resolved(&t)).inlines.len(), 1);
                Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))
            } else {
                let second = blend(40.);
                Node::new(
                    d.alloc_id(),
                    NodeKind::Blend {
                        children: vec![Arc::new(first), Arc::new(second)],
                        spec: Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() }),
                    },
                )
            };
            d.insert(Some(layer), 0, art).unwrap();
            let image = partial_image(&mut d, 10.);
            d.insert(Some(layer), 1, image).unwrap();
            let images = see_through_images(&d, SeeThrough::Flatten);
            assert_eq!(images.len(), 1);
            assert!(flatten_work(&d, &images, 100).is_some(), "short blends should not be counted as 1,000 steps");
        }
    }

    #[test]
    fn legacy_ai_flattening_does_not_compound_slice_growth_for_nested_symbols() {
        use craft_geom::shapes;
        use vectorcraft_color::Color;
        use vectorcraft_doc::{Appearance, SymbolNineSlice};

        let mut d = Document::new(50., 50.);
        let layer = d.layers[0].id;
        let xf = Affine::scale_non_uniform(2., 1.5);
        for level in 0..4 {
            let path = Node::path(
                d.alloc_id(),
                shapes::rectangle(Rect::new(0., 0., 20., 20.)),
                Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.),
            );
            let mut art = vec![Arc::new(path)];
            if level > 0 {
                art.push(Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: format!("S{}", level - 1), xf })));
            }
            let group = Node::group(d.alloc_id(), art);
            let name = format!("S{level}");
            symbol(&mut d, &name, group);
            d.set_symbol_nine_slice(&name, Some(SymbolNineSlice::default()));
        }
        let placed = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S3".into(), xf });
        d.insert(Some(layer), 0, placed).unwrap();
        let image = partial_image(&mut d, 10.);
        d.insert(Some(layer), 1, image).unwrap();
        assert!(d.symbol_slice_map("S3", xf).is_some());
        let images = see_through_images(&d, SeeThrough::Flatten);
        assert_eq!(images.len(), 1);
        // 11 own objects across the four symbols, charged at most 28 each,
        // plus the three structural visits. Growth is additive, not 28^4.
        flatten_images("document.save", &mut d, &images, None, &mut FlattenBudget::new(311, 10_000)).unwrap();
    }

    #[test]
    fn legacy_ai_flattening_counts_live_blend_and_repeat_copies() {
        use craft_geom::shapes;
        use vectorcraft_color::Color;
        use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec, RepeatSpec};

        for blend in [false, true] {
            let mut d = Document::new(50., 50.);
            let layer = d.layers[0].id;
            let mut key = |x| {
                Arc::new(Node::path(
                    d.alloc_id(),
                    shapes::rectangle(Rect::new(x, 10., x + 5., 15.)),
                    Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.),
                ))
            };
            let first = key(10.);
            let kind = if blend {
                NodeKind::Blend {
                    children: vec![first, key(20.)],
                    spec: Box::new(BlendSpec { spacing: BlendSpacing::Steps(10), ..Default::default() }),
                }
            } else {
                NodeKind::Repeat(RepeatSpec::radial(vec![first], 10, Some(10.)))
            };
            let live = Node::new(d.alloc_id(), kind);
            let image = partial_image(&mut d, 10.);
            d.insert(Some(layer), 0, live).unwrap();
            d.insert(Some(layer), 1, image).unwrap();
            let images = see_through_images(&d, SeeThrough::Flatten);
            assert_eq!(images.len(), 1);
            // Both fit at five structural visits, but not after generated copies.
            assert!(
                flatten_images("document.save", &mut d.clone(), &images, None, &mut FlattenBudget::new(5, 10_000))
                    .unwrap_err()
                    .to_string()
                    .contains("object work")
            );
            flatten_images("document.save", &mut d, &images, None, &mut FlattenBudget::new(30, 10_000)).unwrap();
        }
    }

    #[test]
    fn legacy_ai_flattening_counts_inline_symbols_only_in_rendered_prefixes() {
        use craft_geom::shapes;
        use vectorcraft_color::Color;
        use vectorcraft_doc::{Appearance, CharStyle, InlineArt, TextObject, TextRun};

        let mut d = Document::new(50., 50.);
        let layer = d.layers[0].id;
        let path = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(10., 10., 20., 20.)),
            Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.),
        );
        symbol(&mut d, "inline", path);
        let image = partial_image(&mut d, 10.);
        d.insert(Some(layer), 0, image).unwrap();
        let mut t = TextObject::point(Point::new(10., 20.), "", CharStyle::default());
        t.runs = vec![TextRun::inline(InlineArt::new("inline"), CharStyle::default())];
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        let text_id = text.id;
        d.insert(Some(layer), 1, text).unwrap();
        let run = |doc: &mut Document, work| {
            let images = see_through_images(doc, SeeThrough::Flatten);
            assert_eq!(images.len(), 1);
            flatten_images("document.save", doc, &images, None, &mut FlattenBudget::new(work, 10_000))
        };
        run(&mut d.clone(), 3).unwrap();
        let text = d.node(text_id).unwrap().clone();
        d.remove(text_id).unwrap();
        d.insert(Some(layer), 0, text).unwrap();
        assert!(run(&mut d.clone(), 3).unwrap_err().to_string().contains("object work"));
        run(&mut d, 4).unwrap();
    }

    #[test]
    fn legacy_ai_flattening_does_not_charge_symbol_art_above_the_image() {
        let mut d = Document::new(50., 50.);
        let layer = d.layers[0].id;
        let art = Node::group(d.alloc_id(), vec![]);
        symbol(&mut d, "symbol", art);
        let image = partial_image(&mut d, 10.);
        d.insert(Some(layer), 0, image).unwrap();
        let placed = instance(&mut d, "symbol");
        let placed_id = placed.id;
        d.insert(Some(layer), 1, placed).unwrap();
        let run = |doc: &mut Document| {
            let images = see_through_images(doc, SeeThrough::Flatten);
            assert_eq!(images.len(), 1);
            flatten_images("document.save", doc, &images, None, &mut FlattenBudget::new(3, 10_000))
        };
        run(&mut d.clone()).unwrap();
        let placed = d.node(placed_id).unwrap().clone();
        d.remove(placed_id).unwrap();
        d.insert(Some(layer), 0, placed).unwrap();
        assert!(run(&mut d).unwrap_err().to_string().contains("object work"));
    }

    #[test]
    fn legacy_ai_flattening_keeps_visits_to_hidden_nodes_but_not_their_symbol_art() {
        let mut d = Document::new(50., 50.);
        let layer = d.layers[0].id;
        let art = Node::group(d.alloc_id(), vec![]);
        symbol(&mut d, "symbol", art);
        let placed = instance(&mut d, "symbol");
        let placed_id = placed.id;
        let group = Node::group(d.alloc_id(), vec![Arc::new(placed)]);
        let group_id = group.id;
        d.insert(Some(layer), 0, group).unwrap();
        let image = partial_image(&mut d, 10.);
        d.insert(Some(layer), 1, image).unwrap();
        let run = |doc: &mut Document, work| {
            let images = see_through_images(doc, SeeThrough::Flatten);
            assert_eq!(images.len(), 1);
            flatten_images("document.save", doc, &images, None, &mut FlattenBudget::new(work, 10_000))
        };
        d.node_mut(group_id).unwrap().visible = false;
        assert!(run(&mut d.clone(), 3).is_err(), "hidden nodes still cost structural visits");
        run(&mut d.clone(), 4).unwrap();
        d.node_mut(group_id).unwrap().visible = true;
        d.node_mut(placed_id).unwrap().visible = false;
        run(&mut d.clone(), 4).unwrap();
        d.node_mut(placed_id).unwrap().visible = true;
        assert!(run(&mut d.clone(), 4).unwrap_err().to_string().contains("object work"));
        run(&mut d, 5).unwrap();
    }

    #[test]
    fn legacy_ai_flattening_counts_distance_blends_at_symbol_placements() {
        use craft_geom::shapes;
        use vectorcraft_color::Color;
        use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec};

        for rotated in [false, true] {
            let mut d = Document::new(50., 50.);
            let layer = d.layers[0].id;
            let fill = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.);
            let paths = if rotated {
                // Same bounds before rotation; the square and diamond differ after it.
                [
                    PathData::single(SubPath::polyline(&[(-50., -50.), (50., -50.), (50., 50.), (-50., 50.)].map(Point::from), true)),
                    PathData::single(SubPath::polyline(&[(0., -50.), (50., 0.), (0., 50.), (-50., 0.)].map(Point::from), true)),
                ]
            } else {
                [shapes::rectangle(Rect::new(0., 0., 5., 5.)), shapes::rectangle(Rect::new(20., 0., 25., 5.))]
            };
            let keys = paths.map(|path| Arc::new(Node::path(d.alloc_id(), path, fill.clone()))).to_vec();
            let spec = BlendSpec { spacing: BlendSpacing::Distance(10.), ..Default::default() };
            let plain_steps = vectorcraft_doc::blend::blend_steps(&keys, &spec)[0];
            let xf = if rotated { craft_geom::rotate_deg(45.) } else { Affine::scale(100.) };
            let placed_keys = keys
                .iter()
                .map(|key| {
                    let mut key = (**key).clone();
                    key.transform(xf, false);
                    Arc::new(key)
                })
                .collect::<Vec<_>>();
            assert!(vectorcraft_doc::blend::blend_steps(&placed_keys, &spec)[0] > plain_steps);
            let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: keys, spec: Box::new(spec) });
            symbol(&mut d, "blend", blend);
            let first = instance(&mut d, "blend");
            let second = instance(&mut d, "blend");
            let second_id = second.id;
            d.insert(Some(layer), 0, first).unwrap();
            d.insert(Some(layer), 1, second).unwrap();
            let image = partial_image(&mut d, 10.);
            d.insert(Some(layer), 2, image).unwrap();
            let images = see_through_images(&d, SeeThrough::Flatten);
            assert_eq!(images.len(), 1);
            // Both unplaced copies fit; the first natural-size instance must not
            // seed a memo entry erroneously reused for the placed second instance.
            let limit = 10 + 4 * plain_steps;
            flatten_images("document.save", &mut d.clone(), &images, None, &mut FlattenBudget::new(limit, 10_000)).unwrap();
            let NodeKind::SymbolInstance { xf: placed, .. } = &mut d.node_mut(second_id).unwrap().kind else { panic!("expected a symbol instance") };
            *placed = xf;
            assert!(
                flatten_images("document.save", &mut d, &images, None, &mut FlattenBudget::new(limit, 10_000))
                    .unwrap_err()
                    .to_string()
                    .contains("object work")
            );
        }
    }

    #[test]
    fn legacy_ai_flattening_skips_overset_inline_graphics() {
        use craft_geom::shapes;
        use vectorcraft_color::Color;
        use vectorcraft_doc::{Appearance, CharStyle, InlineArt, TextKind, TextObject, TextRun};

        let mut d = Document::new(50., 50.);
        let layer = d.layers[0].id;
        let art =
            Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0., 0., 10., 10.)), Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.));
        symbol(&mut d, "inline", art);
        let style = CharStyle::default();
        let mut t = TextObject::point(Point::new(10., 20.), &"word ".repeat(40), style.clone());
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0., 0., 40., 20.)) };
        t.runs.push(TextRun::inline(InlineArt::new("inline"), style));
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &d.inline_resolved(&t));
        assert!(layout.overflow && layout.inlines.is_empty(), "the graphic is overset");
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        d.insert(Some(layer), 0, text).unwrap();
        let image = partial_image(&mut d, 10.);
        d.insert(Some(layer), 1, image).unwrap();
        let images = see_through_images(&d, SeeThrough::Flatten);
        assert_eq!(images.len(), 1);
        // Only the layer, text frame and image, not the inline symbol.
        flatten_images("document.save", &mut d, &images, None, &mut FlattenBudget::new(3, 10_000)).unwrap();
    }

    #[test]
    fn legacy_ai_flattening_counts_only_visible_intertwine_raised_copies() {
        use craft_geom::shapes;
        use vectorcraft_color::Color;
        use vectorcraft_doc::Appearance;

        let mut d = Document::new(50., 50.);
        let layer = d.layers[0].id;
        let art = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(10., 10., 20., 20.)),
            Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.),
        );
        symbol(&mut d, "raised", art);
        let raised = instance(&mut d, "raised");
        let raised_id = raised.id;
        let mut hidden = instance(&mut d, "raised");
        hidden.visible = false;
        let area = shapes::rectangle(Rect::new(10., 10., 20., 20.));
        hidden.extras_mut().intertwine = Some(Box::new(area.clone()));
        let intertwine = Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(raised), Arc::new(hidden)] });
        d.insert(Some(layer), 0, intertwine).unwrap();
        let image = partial_image(&mut d, 10.);
        d.insert(Some(layer), 1, image).unwrap();
        let images = see_through_images(&d, SeeThrough::Flatten);
        assert_eq!(images.len(), 1);
        // Five structural visits and one visible symbol's art. Hidden tiers
        // don't count. Each visible tier adds a group, clip, instance and art.
        assert_eq!(flatten_work(&d, &images, 6), Some((6, false)));
        let raised = d.node_mut(raised_id).unwrap();
        raised.extras_mut().intertwine = Some(Box::new(area.clone()));
        raised.extras_mut().intertwine_tiers = vec![area];
        assert!(
            flatten_images("document.save", &mut d.clone(), &images, None, &mut FlattenBudget::new(6, 10_000))
                .unwrap_err()
                .to_string()
                .contains("object work")
        );
        flatten_images("document.save", &mut d, &images, None, &mut FlattenBudget::new(14, 10_000)).unwrap();
    }

    #[test]
    fn legacy_ai_flattening_charges_unused_symbol_walks_only_with_templates() {
        use craft_geom::shapes;
        use vectorcraft_color::Color;
        use vectorcraft_doc::{Appearance, LayerColor};

        let mut d = Document::new(50., 50.);
        let layer = d.layers[0].id;
        let mut unused = Node::layer(d.alloc_id(), "Unused", LayerColor::Preset(1));
        let art = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(10., 10., 20., 20.)),
            Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.),
        );
        unused.children_mut().unwrap().push(Arc::new(art));
        symbol(&mut d, "unused", unused);
        let image = partial_image(&mut d, 10.);
        d.insert(Some(layer), 0, image).unwrap();
        let images = see_through_images(&d, SeeThrough::Flatten);
        assert_eq!(images.len(), 1);
        assert_eq!(flatten_work(&d, &images, 2), Some((2, false)));
        flatten_images("document.save", &mut d.clone(), &images, None, &mut FlattenBudget::new(2, 10_000)).unwrap();
        let NodeKind::Layer { template, .. } = &mut Arc::make_mut(&mut d.symbols[0].art).kind else { panic!("expected a layer") };
        *template = true;
        assert!(flatten_work(&d, &images, 2).is_none());
        assert_eq!(flatten_work(&d, &images, 100), Some((26, true)));
        flatten_images("document.save", &mut d, &images, None, &mut FlattenBudget::new(26, 10_000)).unwrap();
    }

    #[test]
    fn legacy_ai_flattening_counts_stained_smooth_color_blends() {
        use craft_geom::shapes;
        use vectorcraft_color::Color;
        use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec};

        let mut d = Document::new(50., 50.);
        let layer = d.layers[0].id;
        let keys = [(0., Color::BLACK), (1000., Color::WHITE)]
            .map(|(x, color)| {
                Arc::new(Node::path(
                    d.alloc_id(),
                    shapes::rectangle(Rect::new(x, 0., x + 1., 10.)),
                    Appearance::basic(Paint::solid(color), Paint::None, 0.),
                ))
            })
            .to_vec();
        let spec = BlendSpec { spacing: BlendSpacing::SmoothColor, ..Default::default() };
        let plain = vectorcraft_doc::blend::blend_steps(&keys, &spec)[0];
        let same = vectorcraft_doc::pattern::in_solid_colors(&keys, &[Color::BLACK]);
        let stained = vectorcraft_doc::blend::blend_steps(&same, &spec)[0];
        assert!(stained > plain);
        let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        symbol(&mut d, "blend", blend);
        let first = instance(&mut d, "blend");
        let second = instance(&mut d, "blend");
        let second_id = second.id;
        d.insert(Some(layer), 0, first).unwrap();
        d.insert(Some(layer), 1, second).unwrap();
        let image = partial_image(&mut d, 10.);
        d.insert(Some(layer), 2, image).unwrap();
        let images = see_through_images(&d, SeeThrough::Flatten);
        assert_eq!(images.len(), 1);
        // The first plain instance must not seed the memo used for a stained one.
        let limit = 10 + 4 * plain;
        assert_eq!(flatten_work(&d, &images, limit), Some((limit, false)));
        d.node_mut(second_id).unwrap().appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.).into();
        assert!(
            flatten_images("document.save", &mut d, &images, None, &mut FlattenBudget::new(limit, 10_000))
                .unwrap_err()
                .to_string()
                .contains("object work")
        );
    }

    #[test]
    fn legacy_ai_flattening_skips_template_live_copies_in_ordinary_images() {
        use craft_geom::shapes;
        use vectorcraft_color::Color;
        use vectorcraft_doc::{Appearance, LayerColor, RepeatSpec};

        let mut d = Document::new(50., 50.);
        let layer = d.layers[0].id;
        let mut template = Node::layer(d.alloc_id(), "Template", LayerColor::Preset(1));
        let template_id = template.id;
        let NodeKind::Layer { template: flag, .. } = &mut template.kind else { panic!("expected a layer") };
        *flag = true;
        let art = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(10., 10., 15., 15.)),
            Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.),
        );
        let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::radial(vec![Arc::new(art)], 3, Some(10.))));
        template.children_mut().unwrap().push(Arc::new(repeat));
        d.insert(Some(layer), 0, template).unwrap();
        let image = partial_image(&mut d, 10.);
        let image_id = image.id;
        d.insert(Some(layer), 1, image).unwrap();
        let images = see_through_images(&d, SeeThrough::Flatten);
        // Five structural visits plus two filtering visits per stored object,
        // with no symbol templates and no rendered repeat copies.
        assert_eq!(flatten_work(&d, &images, 15), Some((15, true)));
        flatten_images("document.save", &mut d.clone(), &images, None, &mut FlattenBudget::new(15, 10_000)).unwrap();
        let image = d.node(image_id).unwrap().clone();
        d.remove(image_id).unwrap();
        d.insert(Some(template_id), 1, image).unwrap();
        let images = see_through_images(&d, SeeThrough::Flatten);
        assert_eq!(images.len(), 1);
        // The template image converts template layers to plain ones and draws
        // all three repeat copies. Both changes must consume the allowance.
        assert!(flatten_work(&d, &images, 15).is_none());
        assert_eq!(flatten_work(&d, &images, 26), Some((26, true)));
    }

    #[test]
    fn legacy_ai_flattening_counts_transformed_disabled_linked_masks_in_symbols() {
        use craft_geom::shapes;
        use vectorcraft_color::Color;
        use vectorcraft_doc::{Appearance, OpacityMask};

        let mut d = Document::new(50., 50.);
        let layer = d.layers[0].id;
        let mut path =
            Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0., 0., 20., 20.)), Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.));
        let mut mask = OpacityMask::new(Node::group(d.alloc_id(), vec![]), true);
        mask.disabled = true;
        mask.linked = false;
        path.extras_mut().mask = Some(Box::new(mask));
        symbol(&mut d, "masked", path);
        let placed = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "masked".into(), xf: Affine::scale(2.) });
        d.insert(Some(layer), 0, placed).unwrap();
        let image = partial_image(&mut d, 10.);
        d.insert(Some(layer), 1, image).unwrap();
        let images = see_through_images(&d, SeeThrough::Flatten);
        assert_eq!(flatten_work(&d, &images, 4), Some((4, false)));
        Arc::make_mut(&mut d.symbols[0].art).extras_mut().mask.as_mut().unwrap().linked = true;
        assert!(
            flatten_images("document.save", &mut d.clone(), &images, None, &mut FlattenBudget::new(4, 10_000))
                .unwrap_err()
                .to_string()
                .contains("object work")
        );
        flatten_images("document.save", &mut d, &images, None, &mut FlattenBudget::new(5, 10_000)).unwrap();
    }

    #[test]
    fn legacy_ai_flattening_counts_stains_that_blend_steps_give_instances() {
        use craft_geom::shapes;
        use vectorcraft_color::Color;
        use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec};

        let mut d = Document::new(50., 50.);
        let layer = d.layers[0].id;
        let inner_keys = [(0., Color::BLACK), (1000., Color::WHITE)]
            .map(|(x, color)| {
                Arc::new(Node::path(
                    d.alloc_id(),
                    shapes::rectangle(Rect::new(x, 0., x + 1., 10.)),
                    Appearance::basic(Paint::solid(color), Paint::None, 0.),
                ))
            })
            .to_vec();
        let inner = Node::new(d.alloc_id(), NodeKind::Blend { children: inner_keys, spec: Box::new(BlendSpec::default()) });
        symbol(&mut d, "blend", inner);
        let inst = instance(&mut d, "blend");
        let path = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0., 0., 20., 20.)), Appearance::default());
        let path_id = path.id;
        let outer = Node::new(
            d.alloc_id(),
            NodeKind::Blend {
                children: vec![Arc::new(inst.clone()), Arc::new(path)],
                spec: Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() }),
            },
        );
        d.insert(Some(layer), 0, outer).unwrap();
        let image = partial_image(&mut d, 10.);
        d.insert(Some(layer), 1, image).unwrap();
        let images = see_through_images(&d, SeeThrough::Flatten);
        let (plain, _) = flatten_work(&d, &images, 100_000).unwrap();
        d.node_mut(path_id).unwrap().appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.).into();
        let step = vectorcraft_doc::blend::lerp_node(&inst, d.node(path_id).unwrap(), 0.25);
        assert!(matches!(step.kind, NodeKind::SymbolInstance { .. }) && vectorcraft_doc::symbol_overrides::stain(&step).is_some());
        assert!(flatten_work(&d, &images, plain).is_none());
    }

    #[test]
    fn legacy_ai_flattening_bounds_uneven_repeater_layouts_of_blend_keys() {
        use craft_geom::shapes;
        use vectorcraft_color::Color;
        use vectorcraft_doc::repeater::RepeaterGeometry;
        use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec, RepeatKind, RepeatSpec};

        let mut d = Document::new(50., 50.);
        let layer = d.layers[0].id;
        let fill = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.);
        let source = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0., 0., 4., 4.)), fill.clone());
        let boundary = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0., 0., 10., 100.)), fill);
        let mut repeat = RepeatSpec::repeater(vec![Arc::new(source)], Arc::new(boundary));
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("expected a Repeater") };
        grid.geometry = RepeaterGeometry::AlongPath;
        grid.path_options.spacing = 10.;
        let stretch = Affine::scale_non_uniform(1., 10.);
        let original = repeat.instances(Some(&d));
        let mut stretched = repeat.clone();
        stretched.transform(stretch, false);
        let grown = stretched.instances(Some(&d));
        assert!(original > 0 && grown > original, "{original} -> {grown} copies");
        let art = Node::new(d.alloc_id(), NodeKind::Repeat(repeat));
        symbol(&mut d, "repeated", art);
        let first = instance(&mut d, "repeated");
        let second = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "repeated".into(), xf: stretch });
        let blend = Node::new(
            d.alloc_id(),
            NodeKind::Blend {
                children: vec![Arc::new(first), Arc::new(second)],
                spec: Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() }),
            },
        );
        d.insert(Some(layer), 0, blend).unwrap();
        let image = partial_image(&mut d, 10.);
        d.insert(Some(layer), 1, image).unwrap();
        let images = see_through_images(&d, SeeThrough::Flatten);
        // A bound for a step's scale, unlike its exact transform, does not
        // bound the number of Repeater instances at the unstretched shape.
        assert!(flatten_work(&d, &images, 20 + 8 * (original + grown)).is_none());
    }

    #[test]
    fn legacy_ai_flattening_counts_hidden_paired_members_that_blends_draw() {
        use craft_geom::shapes;
        use vectorcraft_color::Color;
        use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec};

        let mut d = Document::new(50., 50.);
        let layer = d.layers[0].id;
        let path = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(10., 10., 20., 20.)),
            Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.),
        );
        symbol(&mut d, "hidden", path);
        let mut key = |x| {
            let mut hidden = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "hidden".into(), xf: Affine::translate((x, 0.)) });
            hidden.visible = false;
            let inner = Node::group(d.alloc_id(), vec![Arc::new(hidden)]);
            Arc::new(Node::group(d.alloc_id(), vec![Arc::new(inner)]))
        };
        let keys = vec![key(0.), key(5.)];
        let step = vectorcraft_doc::blend::lerp_node(&keys[0], &keys[1], 0.5);
        let mut visible = 0;
        step.walk(&mut |n| {
            if n.visible && matches!(n.kind, NodeKind::SymbolInstance { .. }) {
                visible += 1;
            }
        });
        assert_eq!(visible, 1, "a paired hidden instance is shown in the step");
        let blend = Node::new(
            d.alloc_id(),
            NodeKind::Blend { children: keys, spec: Box::new(BlendSpec { spacing: BlendSpacing::Steps(2), ..Default::default() }) },
        );
        d.insert(Some(layer), 0, blend).unwrap();
        let image = partial_image(&mut d, 10.);
        d.insert(Some(layer), 1, image).unwrap();
        let images = see_through_images(&d, SeeThrough::Flatten);
        assert_eq!(images.len(), 1);
        // Nine structural visits, two steps with six key objects each, and
        // two symbol-art visits in each step's conservative allowance.
        assert!(flatten_work(&d, &images, 21).is_none());
        assert_eq!(flatten_work(&d, &images, 25), Some((25, false)));
        flatten_images("document.save", &mut d, &images, None, &mut FlattenBudget::new(25, 10_000)).unwrap();
    }

    #[test]
    fn legacy_ai_flattening_counts_hidden_descendants_of_unmatched_blend_groups() {
        use craft_geom::shapes;
        use vectorcraft_color::Color;
        use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec, blend};

        for reverse in [false, true] {
            let mut d = Document::new(50., 50.);
            let layer = d.layers[0].id;
            let fill = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.);
            let path = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10., 10., 20., 20.)), fill.clone());
            symbol(&mut d, "hidden", path);
            let mut hidden = instance(&mut d, "hidden");
            hidden.visible = false;
            let unmatched = Node::group(d.alloc_id(), vec![Arc::new(hidden)]);
            let mut matched = |x| {
                let path = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 0., x + 10., 10.)), fill.clone());
                Arc::new(Node::group(d.alloc_id(), vec![Arc::new(path)]))
            };
            let (a, b) = (matched(0.), matched(10.));
            let mut keys = [Arc::new(Node::group(d.alloc_id(), vec![a, Arc::new(unmatched)])), Arc::new(Node::group(d.alloc_id(), vec![b]))];
            if reverse {
                keys.swap(0, 1);
            }
            let pairs = blend::member_pairs_of(&keys[0], &keys[1]).unwrap();
            assert_eq!(pairs.iter().filter(|(a, b)| a.is_none() != b.is_none()).count(), 1);
            let step = blend::lerp_node(&keys[0], &keys[1], 0.5);
            let mut visible = 0;
            step.walk(&mut |n| {
                if n.visible && matches!(n.kind, NodeKind::SymbolInstance { .. }) {
                    visible += 1;
                }
            });
            assert_eq!(visible, 1, "the unmatched group's hidden instance is shown in the step");
            let blend = Node::new(
                d.alloc_id(),
                NodeKind::Blend {
                    children: keys.into_iter().collect(),
                    spec: Box::new(BlendSpec { spacing: BlendSpacing::Steps(2), ..Default::default() }),
                },
            );
            d.insert(Some(layer), 0, blend).unwrap();
            let image = partial_image(&mut d, 10.);
            d.insert(Some(layer), 1, image).unwrap();
            let images = see_through_images(&d, SeeThrough::Flatten);
            assert_eq!(images.len(), 1);
            // Eleven structural visits plus two copies of the eight key objects.
            // The collapsed counterpart adds a conservative two symbol-art
            // visits per intermediate step, even though the stored group hides it.
            assert!(flatten_work(&d, &images, 27).is_none());
            assert_eq!(flatten_work(&d, &images, 31), Some((31, false)));
        }
    }

    #[test]
    fn legacy_ai_flattening_charges_each_shared_symbol_member_of_a_blend_step() {
        use craft_geom::shapes;
        use vectorcraft_color::Color;
        use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec, blend};

        fn check_case(nested: bool, reverse: bool, hidden: bool, paths: usize) {
            let mut d = Document::new(100., 100.);
            let layer = d.layers[0].id;
            let fill = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.);
            let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0., 0., 10., 10.)), fill.clone());
            symbol(&mut d, "leaf", art);
            let children = (0..3).map(|_| Arc::new(instance(&mut d, "leaf"))).collect();
            let art = Node::group(d.alloc_id(), children);
            symbol(&mut d, "shared", art);
            let mut member = instance(&mut d, "shared");
            member.visible = !hidden;
            let one = Node::group(d.alloc_id(), vec![Arc::new(member)]);
            let many = (0..paths)
                .map(|i| {
                    let x = i as f64 * 4.;
                    Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 20., x + 4., 24.)), fill.clone()))
                })
                .collect();
            let many = Node::group(d.alloc_id(), many);
            // Also count sharing inside a matched nested group.
            let mut enclose = |n: Node| {
                if nested { Arc::new(Node::group(d.alloc_id(), vec![Arc::new(n)])) } else { Arc::new(n) }
            };
            let mut keys = [enclose(one), enclose(many)];
            if reverse {
                keys.swap(0, 1);
            }
            let step = blend::lerp_node(&keys[0], &keys[1], if reverse { 0.75 } else { 0.25 });
            let mut visible = 0;
            step.walk(&mut |n| {
                if n.visible && matches!(n.kind, NodeKind::SymbolInstance { .. }) {
                    visible += 1;
                }
            });
            assert_eq!(visible, paths, "each shared instance is visible in the step");
            let blend = Node::new(
                d.alloc_id(),
                NodeKind::Blend {
                    children: keys.into_iter().collect(),
                    spec: Box::new(BlendSpec { spacing: BlendSpacing::Steps(2), ..Default::default() }),
                },
            );
            d.insert(Some(layer), 0, blend).unwrap();
            let image = partial_image(&mut d, 10.);
            d.insert(Some(layer), 1, image).unwrap();
            let images = see_through_images(&d, SeeThrough::Flatten);
            assert_eq!(images.len(), 1);

            // The shared symbol expands to a group, three
            // instances and three leaves: seven visits per use.
            // Each extra paired use also copies the instance itself.
            let outer = if nested { 2 } else { 0 };
            let art = 7;
            let original = paths + 6 + outer + if hidden { 0 } else { art };
            let step = paths + 3 + outer + art + (paths - 1) * (1 + art);
            let limit = original + 2 * step;
            assert_eq!(flatten_work(&d, &images, limit), Some((limit, false)));
            assert!(flatten_work(&d, &images, limit - 1).is_none());
            if paths > 1 {
                let old = original + 2 * (paths + 3 + outer + if hidden { paths * art } else { art });
                assert!(flatten_work(&d, &images, old).is_none(), "a budget missing repeated member visits must refuse");
            }
        }
        for nested in [false, true] {
            for reverse in [false, true] {
                for hidden in [false, true] {
                    for paths in [1, 20] {
                        check_case(nested, reverse, hidden, paths);
                    }
                }
            }
        }
    }

    #[test]
    fn legacy_ai_flattening_prioritizes_cancellation_over_work_budget() {
        use crate::cancel::{self, CancelToken};

        let mut d = Document::new(50., 50.);
        let layer = d.layers[0].id;
        let image = partial_image(&mut d, 10.);
        let image_id = image.id;
        d.insert(Some(layer), 0, image).unwrap();
        let images = see_through_images(&d, SeeThrough::Flatten);
        assert_eq!(images.len(), 1);
        assert_eq!(flatten_work(&d, &images, 2), Some((2, false)));
        assert!(flatten_work(&d, &images, 1).is_none());
        let token = CancelToken::new();
        token.cancel();
        for work in [1, 2] {
            let mut budget = FlattenBudget::new(work, 10_000);
            let result = cancel::scope(&token, None, || flatten_images("document.save", &mut d, &images, None, &mut budget));
            assert!(matches!(result, Err(EngineError::Cancelled)));
            assert_eq!(budget.work, work, "cancelled work does not consume the budget");
            assert!(d.node(image_id).is_some(), "cancelled flattening does not remove the image");
        }
    }

    #[test]
    fn legacy_ai_flattening_refuses_cyclic_and_explosive_symbol_counts() {
        let mut d = Document::new(50., 50.);
        let layer = d.layers[0].id;
        let leaf = Node::group(d.alloc_id(), vec![]);
        symbol(&mut d, "S0", leaf);
        for level in 1..30 {
            let previous = format!("S{}", level - 1);
            let first = instance(&mut d, &previous);
            let second = instance(&mut d, &previous);
            let group = Node::group(d.alloc_id(), vec![Arc::new(first), Arc::new(second)]);
            symbol(&mut d, &format!("S{level}"), group);
        }
        let placed = instance(&mut d, "S29");
        d.insert(Some(layer), 0, placed).unwrap();
        assert_eq!(flatten_work(&d, &[(1, d.layers[0].id)], 100_000), None, "a compact graph can contain too much expanded art");

        // A cycle is invalid as drawn art. The count must refuse, not follow it forever.
        let cyclic = instance(&mut d, "S29");
        d.symbols[29].art = Arc::new(cyclic);
        assert_eq!(flatten_work(&d, &[(1, d.layers[0].id)], 100_000), None);
    }

    #[test]
    fn legacy_ai_flattening_shares_work_and_pixel_limits_across_artboards() {
        let mut d = Document::new(50., 50.);
        let parent = d.layers[0].id;
        let mut board = d.artboards[0].clone();
        board.id += 1;
        board.name = "Second".into();
        board.rect = Rect::new(100., 0., 150., 50.);
        d.artboards.push(board);
        for x in [10., 110.] {
            let image = partial_image(&mut d, x);
            d.insert(Some(parent), 0, image).unwrap();
        }
        let run = |p: Value, work, pixels| {
            encode_with_budget("document.save", super::super::format("ai").unwrap(), &d, &p, LinkBase::file(None), FlattenBudget::new(work, pixels))
        };
        for board in 0..2 {
            assert_eq!(run(json!({"aiVersion": "7", "artboard": board}), 3, 200).unwrap().files.len(), 1);
        }
        let all = json!({"aiVersion": "7"});
        for (work, pixels, kind) in [(3, 400, "object work"), (6, 399, "rendered pixels")] {
            let error = run(all.clone(), work, pixels).err().expect("combined artboards must exceed the limit").to_string();
            assert!(error.contains(kind) && error.contains("document.save"), "{error}");
        }
        assert_eq!(run(all, 6, 400).unwrap().files.len(), 2);
    }
}
