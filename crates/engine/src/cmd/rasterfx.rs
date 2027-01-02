//! Effect → Document Raster Effects Settings, and raster effects for PDF export.
//!
//! PDF has no live shadows, glows or blurs, so PDF export receives a copy of the document in which
//! every object with a raster effect (any kind of object, or one of its fills or strokes) is
//! accompanied by an image rendered with the document's raster effects settings (resolution, colour
//! model, background, anti-aliasing, room around the art). Shadows and outer glows only add the
//! effect: the image (of the shadows and glows alone) goes under the untouched vector object.
//! Effects that change the object itself (inner glow, feather, Gaussian blur) replace it
//! with the image. An object whose only raster effect of its own is a Rasterize is replaced with the
//! process-color image Object › Rasterize makes with that effect's options, or a group of images
//! keeping its spot inks when Preserve Spot Colors applies ([`spots`]). That image holds what the
//! raster effects of its fills and strokes paint. Expand Appearance makes its images with the same
//! helpers.
//!
//! In a CMYK document, images in the document's color model hold the ink amounts of the art, with
//! its coverage in an opacity mask ([`inks`]). SVG files and Windows metafiles hold RGB images.
//!
//! SVG has filters for shadows, glows, blurs and feathers but none for the Photoshop-style
//! effects (Radial Blur, Unsharp Mask…) or Rasterize. Darkness shadows also need rendered images
//! when source colors or gradients cannot be represented by an RGB component-transfer filter.
//! SVG export prepares these images with [`flatten_pixel_effects`].

use std::borrow::Cow;
use std::cell::{Cell, OnceCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Weak};

use craft_geom::{Affine, FillRule, PathData, Rect};
use craft_image_codecs::PngCompression;
use serde_json::{Map, Value, json};
use vectorcraft_color::{BlendMode, GradientKind, Paint};
use vectorcraft_doc::depth::MAX_DEPTH;
use vectorcraft_doc::rastersettings::MAX_ADD_AROUND;
use vectorcraft_doc::setup::Background;
use vectorcraft_doc::symbol_overrides::root_shown;
use vectorcraft_doc::{
    Appearance, AppearanceItem, BlendSpacing, ColorMode, Document, Effect, ImageBlob, ImageObject, Knockout, MaskId, Node, NodeId, NodeKind,
    OpacityMask, RasterColorModel, StrokeLayer,
};
pub(crate) use vectorcraft_engine_art::clip_group;
use vectorcraft_render::addons::halftone::{UNCUT_STROKES_WARNING, uncut_strokes};
pub(crate) use vectorcraft_render::effects::raster_fx_below;
use vectorcraft_render::effects::{self, RasterFx, effect_mode};
use vectorcraft_render::{AntiAlias, RenderOptions};

use super::{CommandSpec, EngineError, Result, Session, bad, cmd, has_doc};

mod hidden;
mod inline;
mod instance_images;
mod lost;
mod masks;
mod members;
mod moved;
mod placed_rasters;
mod report;
mod shadow_cache;
mod sized;
#[cfg(test)]
mod spots_tests;
mod symbols;
pub(super) use hidden::WrittenHidden;
pub(super) use lost::{LostImages, any_undecodable};
pub(crate) use members::members_lose_blend;
pub(super) use moved::MovedImages;
pub(super) use report::MembersLeft;
#[cfg(test)]
pub(crate) use report::UNSIZED_SYMBOLS;
use report::{FlattenReport, LiveRasterBudget, Mixing, Target};
use shadow_cache::ShadowCache;
#[cfg(test)]
pub(crate) use sized::ROOM as SIZED_ROOM;
use symbols::StagedSymbols;
pub(super) use vectorcraft_flatten::inks::InkPixels;
use vectorcraft_flatten::{inks, spots};

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "document.rasterEffectsSettings",
        "Document Raster Effects Settings…",
        ["Effect"],
        None,
        "{resolution?: ppi (1–2400) | \"screen\" (72) | \"medium\" (150) | \"high\" (300), colorModel?: \"rgb\"|\"cmyk\" (the document's mode)|\"grayscale\"|\"bitmap\", background?: \"transparent\"|\"white\", antiAlias?: bool (off: hard edges), clippingMask?: bool (white background only under the art; Rasterize clips to the art), addAround?: pt (0–1000, room around the art), preserveSpotColors?: bool (the images keep the spot inks of the art's colors)} how raster effects (shadows, glows, blurs, feathers) become images in PDF export and Expand Appearance, and the defaults of object.rasterize; one undo step; always → the settings",
        has_doc,
        settings
    )]
}

const C: &str = "document.rasterEffectsSettings";

/// What `document.rasterEffectsSettings` reports (and takes back).
fn settings_json(d: &Document) -> Value {
    let r = &d.raster_effects;
    let model = match (r.color_model, d.color_mode) {
        (RasterColorModel::Document, ColorMode::Rgb) => "rgb",
        (RasterColorModel::Document, ColorMode::Cmyk) => "cmyk",
        (m, _) => m.id(),
    };
    json!({
        "resolution": d.raster_effects_ppi,
        "colorModel": model,
        "background": r.background.id(),
        "antiAlias": r.anti_alias,
        "clippingMask": r.clipping_mask,
        "addAround": r.add_around,
        "preserveSpotColors": r.preserve_spot_colors,
    })
}

fn resolution(v: &Value) -> Result<f64> {
    let ppi = match v {
        Value::String(v) => match v.to_ascii_lowercase().as_str() {
            "screen" => 72.0,
            "medium" => 150.0,
            "high" => 300.0,
            // Digits of other scripts read as ASCII digits do (`"३००"` is 300), as number fields read them,
            // with one digit set for the whole value, exponent included (`"१e2"` is refused).
            other => vectorcraft_doc::ascii_digits_one_number(other.trim_end_matches("ppi").trim())
                .and_then(|n| n.parse::<f64>().ok())
                .ok_or_else(|| bad(C, format!("unknown resolution `{v}`")))?,
        },
        v => v.as_f64().ok_or_else(|| bad(C, "resolution must be a number or screen|medium|high"))?,
    };
    if !(1.0..=2400.0).contains(&ppi) {
        return Err(bad(C, "resolution must be between 1 and 2400 ppi"));
    }
    Ok(ppi)
}

/// `colorModel` for a document in `mode`: its own mode's name means the document's model.
pub(crate) fn color_model(v: &Value, mode: ColorMode, cmd: &str) -> Result<RasterColorModel> {
    let s = v.as_str().unwrap_or_default().to_ascii_lowercase();
    match (s.as_str(), mode) {
        ("document", _) | ("rgb", ColorMode::Rgb) | ("cmyk", ColorMode::Cmyk) => Ok(RasterColorModel::Document),
        ("grayscale" | "gray", _) => Ok(RasterColorModel::Grayscale),
        ("bitmap", _) => Ok(RasterColorModel::Bitmap),
        _ => {
            let own = if mode == ColorMode::Rgb { "rgb" } else { "cmyk" };
            Err(bad(cmd, format!("colorModel must be {own} (the document's mode), grayscale or bitmap")))
        }
    }
}

/// `addAround`/`padding` in points.
pub(crate) fn add_around(v: &Value, cmd: &str, key: &str) -> Result<f64> {
    v.as_f64().filter(|x| (0.0..=MAX_ADD_AROUND).contains(x)).ok_or_else(|| bad(cmd, format!("{key} must be 0–{MAX_ADD_AROUND} pt")))
}

fn flag(k: &str, v: &Value) -> Result<bool> {
    v.as_bool().ok_or_else(|| bad(C, format!("{k} must be true or false")))
}

fn settings(s: &mut Session, p: &Value) -> Result<Value> {
    let empty = Map::new();
    let o = match p {
        Value::Null => &empty,
        Value::Object(o) => o,
        _ => return Err(bad(C, "params must be an object")),
    };
    let d = &s.doc()?.doc;
    let (mut ppi, mut r) = (d.raster_effects_ppi, d.raster_effects.clone());
    // A null value leaves its setting as it is.
    for (k, v) in o.iter().filter(|(_, v)| !v.is_null()) {
        match k.as_str() {
            "resolution" => ppi = resolution(v)?,
            "colorModel" => r.color_model = color_model(v, d.color_mode, C)?,
            "background" => r.background = super::docsetup::background_param(v, C)?,
            "antiAlias" => r.anti_alias = flag(k, v)?,
            "clippingMask" => r.clipping_mask = flag(k, v)?,
            "addAround" => r.add_around = add_around(v, C, k)?,
            "preserveSpotColors" => r.preserve_spot_colors = flag(k, v)?,
            _ => return Err(bad(C, format!("unknown setting `{k}`"))),
        }
    }
    if ppi != d.raster_effects_ppi || r != d.raster_effects {
        s.edit("Document Raster Effects Settings", |d, _| {
            d.raster_effects_ppi = ppi;
            d.raster_effects = r;
            Ok(())
        })?;
    }
    Ok(settings_json(&s.doc()?.doc))
}

/// How the images of raster effects are stored.
#[derive(Clone, Copy)]
pub(crate) struct Stored {
    /// The zlib effort of their PNGs.
    png: PngCompression,
    /// In a CMYK document, images in the document's color model hold ink amounts
    /// ([`inks::holds_inks`]) instead of RGB pixels.
    inks: bool,
}

impl Default for Stored {
    fn default() -> Self {
        Self { png: PngCompression::default(), inks: true }
    }
}

/// Render `node` alone over transparency with the anti-aliasing and the kinds of art that `how`
/// asks for: premultiplied pixels. Templates are left out.
fn render(doc: &mut Document, node: Node, region: Rect, scale: f64, how: RenderOptions) -> vectorcraft_render::Rendered {
    render_with(doc, node, (region, scale), how, |r, doc, opts| r.render_region_with(doc, region, scale, opts))
}

/// [`render`] in a CMYK document, with the ink amounts of the pixels; `None` when they are not drawn
/// by ink.
fn render_inks(doc: &mut Document, node: Node, region: Rect, scale: f64, how: RenderOptions) -> Option<Inked> {
    let drawn = render_with(doc, node, (region, scale), how, |r, doc, opts| r.render_region_sample(doc, region, scale, opts));
    let alpha = drawn.display.pixels.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
    Some(Inked { width: drawn.display.width, height: drawn.display.height, inks: drawn.inks?, alpha })
}

/// What [`render_inks`] draws.
struct Inked {
    width: u32,
    height: u32,
    /// C, M, Y and K bytes, as much of each as the coverage carries.
    inks: Vec<u8>,
    alpha: Vec<u8>,
}

impl Inked {
    /// Take `art` out of these pixels, which show it with what effects add: each keeps what lies [`under`] it.
    fn take_out(&mut self, art: &Self) {
        let own = self.inks.as_chunks_mut::<4>().0.iter_mut().zip(&mut self.alpha);
        for ((inks, alpha), (over, covered)) in own.zip(art.inks.as_chunks::<4>().0.iter().zip(&art.alpha)) {
            (*inks, *alpha) = under((*inks, *alpha), (*over, *covered));
        }
    }

    /// The pixels as `look`, the raster effects settings of their document, finishes them.
    fn finished(mut self, look: &vectorcraft_doc::RasterEffectsSettings) -> InkPixels {
        look.finish_coverage(&mut self.alpha);
        InkPixels::new(self.width, self.height, self.inks, self.alpha)
    }
}

/// What `draw` returns for a renderer, `doc` with `node` as its only art and the options raster
/// effect images are drawn with, `how` among them. `draw` draws the region at the scale of `frame`: a
/// render allowance was charged for that image of `node`'s own raster effects before.
fn render_with<R>(
    doc: &mut Document,
    node: Node,
    frame: (Rect, f64),
    how: RenderOptions,
    draw: impl FnOnce(&mut vectorcraft_render::Renderer, &Document, &RenderOptions) -> R,
) -> R {
    struct RestoreLayers<'a> {
        doc: &'a mut Document,
        original: Vec<Arc<Node>>,
        original_page_knockout: bool,
    }

    impl Drop for RestoreLayers<'_> {
        fn drop(&mut self) {
            let Document { layers, page_knockout, .. } = &mut *self.doc;
            std::mem::swap(layers, &mut self.original);
            *page_knockout = self.original_page_knockout;
        }
    }

    let mut layer = Node::layer(NodeId(u64::MAX), "raster", vectorcraft_doc::LayerColor::Preset(0));
    let root = (effects::render_allowance::is_active() && !raster_fx(&node).is_empty()).then_some(node.id);
    if let Some(ch) = layer.children_mut() {
        *ch = vec![Arc::new(node)];
    }
    // Keep the same resource tables, including images made by earlier effects, without
    // copying them for each render. Restore the original layers even if rendering unwinds.
    let original = std::mem::replace(&mut doc.layers, vec![Arc::new(layer)]);
    // The node holds the knockout it takes from around it, and it is in no layer of the page.
    let original_page_knockout = std::mem::take(&mut doc.page_knockout);
    let scoped = RestoreLayers { doc, original, original_page_knockout };
    let mut r = vectorcraft_render::Renderer::new();
    r.threads = 0;
    if let Some(root) = root {
        let (w, h) = vectorcraft_render::region_pixels(frame.0, frame.1);
        r.prepay_effect_image(root, u64::from(w) * u64::from(h));
    }
    // Art Optimized is supersampled, as in exports: shapes meeting edge to edge leave no seam.
    let opts = RenderOptions { skip_templates: true, supersample: true, rasterize_bands: true, ..how };
    draw(&mut r, scoped.doc, &opts)
}

/// The note for an image that couldn't be decoded and drew nothing.
pub const UNDECODED: &str = "an image couldn't be decoded and is missing from the picture";

/// The note for pixels drawn since [`vectorcraft_render::decode_failures`] stood at `failed`, when
/// an image among them couldn't be decoded and so drew nothing; `None` otherwise.
pub(crate) fn undecoded_warning(failed: u64) -> Option<&'static str> {
    (vectorcraft_render::decode_failures() > failed).then_some(UNDECODED)
}

/// An error when the pixels drawn since [`vectorcraft_render::decode_failures`] stood at `failed`
/// lack an image whose inks there isn't enough memory for: for commands that would replace the art
/// with those pixels or read its colors from them.
pub(crate) fn refuse_without_inks(failed: u64) -> Result<()> {
    if vectorcraft_render::DecodeFailures::since(failed).no_memory_for_inks() {
        return Err(EngineError::Other("there isn't enough memory for the inks of a CMYK image in the art".into()));
    }
    Ok(())
}

/// Reports white strokes left in halftone dots since the count was `before`.
pub(crate) fn uncut_strokes_warning(before: u64) -> Option<&'static str> {
    (uncut_strokes() != before).then_some(UNCUT_STROKES_WARNING)
}

/// Reports a brush cut if a piece was refused at the stroke limit since the count
/// ([`vectorcraft_brush::strokes_cut`]) was `before`.
pub(crate) fn cut_brush_warning(before: u64) -> Option<&'static str> {
    (vectorcraft_brush::strokes_cut() != before).then_some(vectorcraft_brush::STROKE_CUT)
}

/// The note for an eligible Rasterize image drawn at the surrounding drawing's resolution.
pub(crate) const RASTERIZE_BAND_FALLBACK: &str =
    "a Rasterize image could not be drawn on its own grid and was made at the resolution of the drawing around it";

/// [`RASTERIZE_BAND_FALLBACK`] when an eligible Rasterize image was drawn at the surrounding
/// drawing's resolution since `before`.
pub(crate) fn rasterize_band_warning(before: u64) -> Option<&'static str> {
    (vectorcraft_render::rasterize_band_fallbacks() != before).then_some(RASTERIZE_BAND_FALLBACK)
}

/// The note for a contour gradient drawn with its first stop.
pub const CONTOUR_FALLBACK: &str = "a contour gradient could not be rasterized and uses its first color stop";

/// The contour gradients drawn with their first stop, and at a lower resolution, on this thread so far.
pub(crate) fn contour_counts() -> (usize, usize) {
    (vectorcraft_render::contour_fallbacks(), vectorcraft_render::contour_reductions())
}

/// The notes for the contour gradients drawn since [`contour_counts`] stood at `before`:
/// [`CONTOUR_FALLBACK`], and the one for a gradient drawn at a lower resolution to fit the cell or
/// work limit.
pub(crate) fn contour_warnings(before: (usize, usize)) -> impl Iterator<Item = &'static str> {
    let (fallbacks, reduced) = contour_counts();
    let coarser = effects::contour::ContourRaster::REDUCED_WARNING;
    (fallbacks != before.0).then_some(CONTOUR_FALLBACK).into_iter().chain((reduced != before.1).then_some(coarser))
}

/// What baking has left out on this thread so far, for [`left_out_warnings`].
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct LeftOut {
    /// [`effects::group_effects_left_out`].
    group_effects: u64,
    /// [`effects::blend_steps_left_out`].
    blend_steps: u64,
    /// [`effects::files_shown_unbaked`].
    files: u64,
    /// [`effects::art_left_out`].
    art: u64,
    /// [`effects::incomplete_bakes`].
    incomplete: u64,
    /// [`effects::incomplete_brush_art`].
    incomplete_brush_art: u64,
}

impl LeftOut {
    pub(crate) fn so_far() -> Self {
        Self {
            group_effects: effects::group_effects_left_out(),
            blend_steps: effects::blend_steps_left_out(),
            files: effects::files_shown_unbaked(),
            art: effects::art_left_out(),
            incomplete: effects::incomplete_bakes(),
            incomplete_brush_art: effects::incomplete_brush_art(),
        }
    }

    /// Whether [`effects::incomplete_bakes`] has changed since then.
    pub(crate) fn left_incomplete(self) -> bool {
        effects::incomplete_bakes() != self.incomplete
    }

    /// `self`, with the effects left incomplete so far forgotten when the art of `doc` that reaches any of
    /// `regions` and that `held` lets a file hold has none ([`super::fileio::shows_incomplete_effect`]).
    /// `None` is all of `doc`, and an empty list none of it. The check bakes that art again, so this comes
    /// before [`Self::blend_steps_over`].
    pub(crate) fn incomplete_effects_over(self, doc: &Document, regions: Option<&[Rect]>, held: super::fileio::HeldArt) -> Self {
        let shown = || match regions {
            Some([]) => false,
            regions => super::fileio::shows_incomplete_effect(doc, regions.unwrap_or_default(), held),
        };
        if !self.left_incomplete() || shown() {
            return self;
        }
        self.without_incomplete_effects()
    }

    /// Forget incomplete effects so far while keeping the brush art count. A writer bakes only
    /// the brush art it writes.
    pub(crate) fn without_incomplete_effects(self) -> Self {
        Self { incomplete: effects::incomplete_bakes(), ..self }
    }

    /// Whether baking has left out the steps of a blend since then.
    pub(crate) fn lost_blend_steps(self) -> bool {
        effects::blend_steps_left_out() != self.blend_steps
    }

    /// `self`, with the blends left out so far forgotten when the art of `doc` that reaches any of
    /// `regions`, the parts of it that a file shows, holds none of them
    /// ([`super::fileio::shows_blend_left_out`]). A file that shows no part of `doc` holds none.
    pub(crate) fn blend_steps_over(self, doc: &Document, regions: &[Rect], hidden: super::fileio::HiddenArtwork) -> Self {
        // Too many to tell apart count as shown.
        let shown = |doc: &Document| {
            effects::blends_left_out_since(self.blend_steps).is_none_or(|lost| super::fileio::shows_blend_left_out(doc, regions, hidden, &lost))
        };
        if !self.lost_blend_steps() || !regions.is_empty() && shown(doc) {
            return self;
        }
        Self { blend_steps: effects::blend_steps_left_out(), ..self }
    }
}

/// The warnings for what baking has left out since `before`, without those that the warnings `given`
/// tell already. [`effects::REPEATER_UNDISTORTED`] when placed files were taken into other art without
/// the distortion of their Repeaters, which no writer sees, or else
/// [`effects::GROUP_EFFECTS_LEFT_OUT`] when the effects of a group or layer were left out. And
/// [`effects::BLEND_STEPS_LEFT_OUT`] when a blend was left to be blended from its baked keys, and
/// [`effects::ART_LEFT_OUT`] when what the effects in other objects make did not fit. And
/// [`effects::INCOMPLETE_EFFECTS`] when an effect was left incomplete, also beside the others: which
/// objects lost what isn't known here.
pub(crate) fn left_out_warnings<'a>(before: LeftOut, given: impl Iterator<Item = &'a str>) -> Vec<&'static str> {
    let now = LeftOut::so_far();
    let (mut undistorted, mut group_effects) = (now.files != before.files, now.group_effects != before.group_effects);
    let (mut blend_steps, mut art) = (now.blend_steps != before.blend_steps, now.art != before.art);
    let mut incomplete = now.incomplete != before.incomplete || now.incomplete_brush_art != before.incomplete_brush_art;
    for w in given {
        undistorted &= w != effects::REPEATER_UNDISTORTED;
        group_effects &= w != effects::REPEATER_UNDISTORTED && w != effects::GROUP_EFFECTS_LEFT_OUT;
        blend_steps &= w != effects::BLEND_STEPS_LEFT_OUT;
        art &= w != effects::ART_LEFT_OUT;
        incomplete &= w != effects::INCOMPLETE_EFFECTS;
    }
    let left_out = if undistorted { Some(effects::REPEATER_UNDISTORTED) } else { group_effects.then_some(effects::GROUP_EFFECTS_LEFT_OUT) };
    let others = [
        blend_steps.then_some(effects::BLEND_STEPS_LEFT_OUT),
        art.then_some(effects::ART_LEFT_OUT),
        incomplete.then_some(effects::INCOMPLETE_EFFECTS),
    ];
    left_out.into_iter().chain(others.into_iter().flatten()).collect()
}

/// Add [`left_out_warnings`] to `warnings`.
pub(crate) fn note_left_out(before: LeftOut, warnings: &mut Vec<String>) {
    let left_out = left_out_warnings(before, warnings.iter().map(String::as_str));
    warnings.extend(left_out.into_iter().map(str::to_owned));
}

/// The warning for bounds measured with clipping paths open: for artboards fitted to art, and for the page
/// or the crop of an export.
pub const OPENED_CLIP_FIT: &str = "Artwork bounds were approximated with clipping paths open because their copies exceeded the object limit";

/// What `measure` returns, with [`OPENED_CLIP_FIT`] when it measured art with clipping paths open
/// ([`vectorcraft_render::encode::opened_for_size`]).
pub(crate) fn with_opened_clip_warning<R>(measure: impl FnOnce() -> R) -> (R, Option<&'static str>) {
    let before = vectorcraft_render::encode::opened_sizes();
    let measured = measure();
    (measured, (vectorcraft_render::encode::opened_sizes() != before).then_some(OPENED_CLIP_FIT))
}

/// What `draw` returns, with the notes a raster export gives for the pixels it draws on this thread,
/// in a PNG export's order: an image that couldn't be decoded ([`undecoded_warning`]), then a
/// Rasterize image made at the surrounding drawing's resolution, then contour gradients drawn with
/// their first stop or at a lower resolution, then white strokes left in halftone dots, then brush
/// strokes cut at their limit.
pub fn with_render_warnings<R>(draw: impl FnOnce() -> R) -> (R, Vec<&'static str>) {
    let cut_before = vectorcraft_brush::strokes_cut();
    let failed = vectorcraft_render::decode_failures();
    let band_fallbacks = vectorcraft_render::rasterize_band_fallbacks();
    let contours = contour_counts();
    let uncut_before = uncut_strokes();
    let drawn = draw();
    let warnings = undecoded_warning(failed)
        .into_iter()
        .chain(rasterize_band_warning(band_fallbacks))
        .chain(contour_warnings(contours))
        .chain(uncut_strokes_warning(uncut_before))
        .chain(cut_brush_warning(cut_before));
    (drawn, warnings.collect())
}

/// What a PNG export of `s`'s document on `background` renders with when it is given no other
/// options: [`RasterExportOptions`]' own, with pure CMYK black as Appearance of Black › Printing /
/// Exporting sets it.
///
/// [`RasterExportOptions`]: vectorcraft_render::encode::RasterExportOptions
pub fn png_export_render_options(s: &Session, background: [u8; 3]) -> RenderOptions {
    use vectorcraft_render::encode::{RasterExportOptions, RasterFormat};

    let rich_black = s.prefs.black_output == "rich";
    RasterExportOptions { background: Some(background), rich_black, ..Default::default() }.render_options(RasterFormat::Png)
}

pub use super::fonts::checking_type_edges;

/// What `draw` returns when it draws `doc`'s artboard `artboard` (0-based) as a PNG export does,
/// with that export's notes in its order. `draw` is given `doc` with its linked images and placed
/// documents read from their files (`place::document::full_documents`), without the opacity-mask or
/// symbol editing layer ([`Document::without_edit_modes`]) and its template sublayers
/// ([`Document::without_template_sublayers`]), and with the artboard's background color behind its
/// art ([`Document::with_artboard_fills`]). The notes are type on the artboard that doesn't fit its
/// frame or (File Handling › Warn When Type Runs Over an Artboard's Edge, [`checking_type_edges`])
/// runs over its edge, then a stroke outline drawn with its inner lobes
/// (`STROKE_OUTLINE_LOBES`), then those of [`with_render_warnings`], then type in a missing font or
/// style (drawn in another one), then linked files drawn from their previews. A canceled draw gives
/// no notes. The document's links are looked for from `base`. `trace_options` identifies
/// which Image Trace views draw their source images in the render.
pub fn with_png_export_warnings<R>(
    doc: &Document,
    base: super::links::LinkBase<'_>,
    artboard: usize,
    trace_options: Option<&RenderOptions>,
    draw: impl FnOnce(&Document) -> R,
) -> (R, Vec<String>) {
    use vectorcraft_render::effects::stroke::{STROKE_OUTLINE_LOBES, with_lobe_fallback};

    let _output = vectorcraft_doc::placed_document::OutputReads::begin();
    let _layouts = vectorcraft_text::OutputLayouts::begin();
    let (full, linked) = super::place::document::full_documents(doc, base);
    let _reads = full.use_prepared_placed_reads();
    let art = full.without_edit_modes();
    let art = art.without_template_sublayers();
    let filled = art.with_artboard_fills([artboard]);
    let shown = filled.as_ref().unwrap_or(&art);
    let ((drawn, notes), lobes) = with_lobe_fallback(|| with_render_warnings(|| draw(shown)));
    if vectorcraft_doc::cancel::is_cancelled() {
        return (drawn, Vec::new());
    }
    let regions: Vec<Rect> = shown.artboards.get(artboard).map(|a| a.rect).into_iter().collect();
    let mut warnings: Vec<String> = super::fonts::export_type_warnings(shown, &shown.layers, Some(&regions));
    if lobes {
        warnings.push(STROKE_OUTLINE_LOBES.into());
    }
    warnings.extend(notes.into_iter().map(str::to_owned));
    let hidden = super::fileio::HiddenArtwork::Omitted;
    warnings.extend(super::fonts::export_font_warnings(shown, &shown.layers, Some(&regions), hidden));
    warnings.extend(super::fonts::drawn_bitmap_preview_warnings(&linked, shown, &[], Some(&regions), hidden, trace_options));
    (drawn, warnings)
}

/// Pixels per point of raster effects rendered as images (the document's raster effects
/// resolution).
pub(crate) fn effects_scale(doc: &Document) -> f64 {
    (doc.raster_effects_ppi / 72.0).clamp(1.0 / 72.0, 2400.0 / 72.0)
}

thread_local! {
    /// Whether the images of raster effects made on this thread start on whole pixels ([`OnWholePixels`]).
    static ON_WHOLE_PIXELS: Cell<bool> = const { Cell::new(false) };
}

/// Until it is dropped, each image of raster effects made on this thread starts on a whole pixel, counted from the
/// document's origin at the resolution of the image. The images of copies then share one pixel grid. At 72 ppi it is
/// the grid of the page at 100 %, so a hard edge covers as much of each pixel as in an export at that size. Both draw
/// edges at several times the size, which rounds them to parts of a pixel.
#[must_use = "it counts only while it is held"]
pub(super) struct OnWholePixels(bool);

impl OnWholePixels {
    /// Start the images on whole pixels when the copies of `n` each have some ([`copies_carry`]). For any other object
    /// they start as those around it do.
    pub(super) fn for_copies_of(n: &Node) -> Self {
        Self(ON_WHOLE_PIXELS.replace(ON_WHOLE_PIXELS.get() || copies_carry(n)))
    }
}

impl Drop for OnWholePixels {
    fn drop(&mut self) {
        ON_WHOLE_PIXELS.set(self.0);
    }
}

/// The whole pixel that `at` is on or past, at `scale` pixels per point from the document's origin. A place that
/// rounding moves a little before a whole pixel counts as on it.
fn whole_pixel(at: f64, scale: f64) -> f64 {
    (at * scale + 1e-6).floor() / scale
}

/// The region [`effect_image`] renders `whole` over in `d`, and the scale it renders at (`scale`, or
/// less for an image past 64 Mpx or a side the renderer can't address). `None` when it paints
/// nothing, when the area it covers overflows `f64` or the scale is not positive. [`OnWholePixels`] tells where it
/// starts.
fn effect_region(d: &Document, whole: &Node, scale: f64) -> Option<(Rect, f64)> {
    // What it paints (its members' effects included), and how far its fills' and strokes' raster
    // effects reach beyond that.
    let b = effects::stroke::without_lobe_fallback(|| vectorcraft_render::painted_extent(d, whole))?;
    let rows = whole.appearance.items.iter().filter(|i| effects::draws_effects(whole, i));
    let reach = rows.map(|i| effects::outset(i.effects(), b, whole.id.0)).fold(0.0, f64::max) + 2.0 + d.raster_effects.add_around;
    let b = b.inflate(reach, reach);
    // An area too large for f64 gives a zero scale and an image transform that is not finite.
    let area = b.width() * b.height();
    if !area.is_finite() {
        return None;
    }
    // Whole pixels, no larger than 64 Mpx, and no side longer than the renderer can address
    // (a long thin object stays within the area but not within a side).
    let side = f64::from(vectorcraft_render::MAX_RASTER_SIDE) - 2.0;
    let scale = scale.min((64.0e6 / area.max(1.0)).sqrt()).min(side / b.width().max(b.height()).max(1.0));
    if !(scale.is_finite() && scale > 0.0) {
        return None;
    }
    let b = if ON_WHOLE_PIXELS.get() { Rect::new(whole_pixel(b.x0, scale), whole_pixel(b.y0, scale), b.x1, b.y1) } else { b };
    let region = Rect::new(b.x0, b.y0, b.x0 + (b.width() * scale).ceil().max(1.0) / scale, b.y0 + (b.height() * scale).ceil().max(1.0) / scale);
    Some((region, scale))
}

/// What [`effect_image`]'s image holds.
pub(crate) enum Holds<'a> {
    /// All the object paints.
    Everything,
    /// All the placed copies on a transparent background.
    PlacedCopies,
    /// Its shadows and outer glows alone, under its art too.
    Shadows,
    /// What the effects add around and under this art, the object without them: the art is taken out ([`under`]).
    Around(&'a Node),
}

#[cfg(test)]
thread_local! {
    pub(crate) static SHADOW_RENDER_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// An embedded image (a new node of `out`, its pixels in `out.images`) of what `holds` says of
/// `whole`, rendered alone with `out`'s resources at `scale` over all it paints (the reach of its
/// own, its members' and its fills' and strokes' raster effects included). The document's raster
/// effects settings add room around it and finish its pixels.
/// `None` when it paints nothing, when the area it covers overflows `f64` or the scale is not
/// positive, or when its pixels can't be encoded. Art that keeps the spot inks it is painted with
/// makes a group of images ([`spots::group`]). With the ink amounts of a CMYK document, a
/// see-through image has an opacity mask; the image of [`Holds::Everything`] is then in a group.
pub(crate) fn effect_image(out: &mut Document, whole: &Node, holds: Holds, scale: f64, stored: Stored) -> Option<Node> {
    effect_image_with_cache(out, whole, holds, scale, stored, None, SpotJob::default())
}

/// The job that an image with spot inks is made for.
#[derive(Clone, Copy, Default)]
struct SpotJob<'a> {
    /// The spot inks that it prints on plates of their own ([`spots::Spots::for_plates`]).
    plates: Option<&'a BTreeSet<String>>,
    /// Where to note that the image mixes a stain by the amounts of each ink.
    mixes: Option<&'a InkMixes>,
}

/// Whether an image mixes a stain by the amounts of each ink ([`spots::Spots::mixes_ink_amounts`]).
#[derive(Default)]
struct InkMixes {
    /// The spot swatches that the job prints in process colors.
    converted: Arc<BTreeSet<String>>,
    found: Cell<bool>,
}

impl InkMixes {
    fn of_job(report: Option<&FlattenReport>) -> Self {
        Self { converted: report.map(|r| Arc::clone(&r.converted)).unwrap_or_default(), found: Cell::default() }
    }
}

impl SpotJob<'_> {
    /// Note how the images that keep the inks `found` in `art` mix the stains in it.
    fn note_mixes(self, d: &Document, art: &Node, found: &spots::Spots) {
        if let Some(mixes) = self.mixes.filter(|mixes| !mixes.found.get()) {
            mixes.found.set(found.mixes_ink_amounts(d, art, &mixes.converted));
        }
    }
}

/// [`effect_image`] with the kept images of shadows, for the job `job`.
fn effect_image_with_cache(
    out: &mut Document,
    whole: &Node,
    holds: Holds,
    scale: f64,
    stored: Stored,
    cache: Option<&mut ShadowCache>,
    job: SpotJob<'_>,
) -> Option<Node> {
    debug_assert!(cache.is_none() || matches!(holds, Holds::Shadows));
    let (region, scale) = effect_region(out, whole, scale)?;
    let key = cache.as_ref().and_then(|cache| cache.key(out, whole, region, scale, stored.png));
    if let Some((cache, key)) = cache.as_ref().zip(key.as_ref())
        && let Some((blob, size)) = cache.get(key)
    {
        return Some(effect_node(out, blob, size, region, scale));
    }
    let mut look = out.raster_effects.clone();
    if matches!(holds, Holds::PlacedCopies) {
        // Each copy already has the background and color model of its Rasterize effect.
        look.background = Background::Transparent;
        look.color_model = RasterColorModel::Document;
    }
    // Anti-alias off: hard edges (the effects themselves stay smooth).
    let anti_alias = if look.anti_alias { AntiAlias::Art } else { AntiAlias::None };
    let ink_amounts = stored.inks && inks::holds_inks(out);
    let whole_object = matches!(holds, Holds::Everything | Holds::PlacedCopies);
    if whole_object
        && let Some(found) = spots::Spots::for_plates(out, whole, job.plates)
        && let Some(images) = effect_images_in_spots(out, whole, &found, (region, scale, anti_alias), &look, ink_amounts)
    {
        job.note_mixes(out, whole, &found);
        return Some(images);
    }
    if effects::render_allowance::refused() {
        return None;
    }
    let shadows_only = matches!(holds, Holds::Shadows);
    #[cfg(test)]
    if shadows_only {
        SHADOW_RENDER_PASSES.with(|count| count.set(count.get() + 1));
    }
    // The art that the image leaves out.
    let bare = if let Holds::Around(bare) = holds { Some(bare) } else { None };
    let how = RenderOptions { anti_alias, shadows_only, ..Default::default() };
    if ink_amounts {
        let mut px = render_inks(out, whole.clone(), region, scale, how.clone())?;
        if effects::render_allowance::refused() {
            return None;
        }
        if let Some(bare) = bare {
            px.take_out(&render_inks(out, bare.clone(), region, scale, how)?);
        }
        if effects::render_allowance::refused() {
            return None;
        }
        let image = ink_node(out, &px.finished(&look), stored.png, region, scale)?;
        if !whole_object {
            return Some(image);
        }
        // The object that the image replaces keeps an opacity mask of its own.
        let mut image = nest_masked(out, image);
        vectorcraft_doc::note_recolored_meshes(Some(&*out), whole, &mut image);
        return Some(image);
    }
    let mut img = render(out, whole.clone(), region, scale, how.clone());
    if effects::render_allowance::refused() {
        return None;
    }
    if let Some(bare) = bare {
        take_out(&mut img.pixels, &render(out, bare.clone(), region, scale, how).pixels);
    }
    if effects::render_allowance::refused() {
        return None;
    }
    // Document Raster Effects Settings: colour model, background.
    look.finish_pixels(&mut img.pixels);
    let compression = png_compression(stored.png, img.pixels.len());
    // Can't encode: keep the object as it is (vector, effects ignored) rather than fail the export.
    let blob = ImageBlob::png(img.to_png_with(compression).ok()?);
    let size = (img.width, img.height);
    if let Some((cache, key)) = cache.zip(key) {
        cache.remember(key, &blob, size);
    }
    let mut image = effect_node(out, blob, size, region, scale);
    if whole_object {
        vectorcraft_doc::note_recolored_meshes(Some(&*out), whole, &mut image);
    }
    Some(image)
}

/// Limit fast compression to small effect images (`bytes` of pixels), where it shortens the whole
/// PDF save.
fn png_compression(asked: PngCompression, bytes: usize) -> PngCompression {
    if asked == PngCompression::Fast && bytes > 16 * 1024 { PngCompression::Default } else { asked }
}

/// Take `art` out of `pixels`, which show it with what effects add: each pixel keeps what lies [`under`] it. Both are
/// premultiplied RGBA8.
fn take_out(pixels: &mut [u8], art: &[u8]) {
    for (px, over) in pixels.as_chunks_mut::<4>().0.iter_mut().zip(art.as_chunks::<4>().0) {
        let ([r, g, b, a], [art_r, art_g, art_b, covered]) = (*px, *over);
        let ([r, g, b], a) = under(([r, g, b], a), ([art_r, art_g, art_b], covered));
        *px = [r, g, b, a];
    }
}

/// What has to lie under `art` in a pixel so that the two together give `full`, as near as a pixel can hold it. Each is
/// `N` premultiplied samples and their coverage. There is nothing under opaque art, or where the coverage differs by no
/// more than a rounding error.
fn under<const N: usize>((mut full, alpha): ([u8; N], u8), (art, covered): ([u8; N], u8)) -> ([u8; N], u8) {
    let added = alpha.saturating_sub(covered);
    if covered > 0 && added <= 1 {
        return ([0; N], 0);
    }
    let open = 255 - covered;
    let alpha = inks::divided(added, open);
    for (sample, over) in full.iter_mut().zip(art) {
        *sample = inks::divided(sample.saturating_sub(over), open).min(alpha);
    }
    (full, alpha)
}

/// The image node of `out` that shows the ink amounts `px` over `region`, `scale` pixels a point,
/// with an opacity mask of their coverage when they are see-through; `None` when an image can't be
/// made.
fn ink_node(out: &mut Document, px: &InkPixels, png: PngCompression, region: Rect, scale: f64) -> Option<Node> {
    let blob = px.image()?;
    let mask = px.mask(png_compression(png, px.alpha().len())).ok()?;
    let mut image = effect_node(out, blob, px.size(), region, scale);
    if let Some(mask) = mask {
        let art = effect_node(out, ImageBlob::png(mask), px.size(), region, scale);
        image.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
    }
    Some(image)
}

/// `image` in a group when it has an opacity mask, so that an object can take the place of the
/// group's members and keep a mask of its own ([`replace_with_image`]).
fn nest_masked(d: &mut Document, image: Node) -> Node {
    if image.extras().mask.is_none() {
        return image;
    }
    Node::group(d.alloc_id(), vec![Arc::new(image)])
}

/// The images [`effect_image`] makes of `whole` over `region`, keeping the spot inks `found` in it,
/// the process colors as ink amounts with `ink_amounts`; `None` when an image can't be made.
fn effect_images_in_spots(
    out: &mut Document,
    whole: &Node,
    found: &spots::Spots,
    (region, scale, anti_alias): (Rect, f64, AntiAlias),
    look: &vectorcraft_doc::RasterEffectsSettings,
    ink_amounts: bool,
) -> Option<Node> {
    // The plates are drawn in RGB: where the process colors are ink amounts, they are drawn as finely
    // as those are, so each plate and the process image sample the same art.
    let ink_amounts = ink_amounts || found.holds_inks();
    let fine_images = out.color_mode == ColorMode::Cmyk || found.holds_inks();
    let how = RenderOptions { anti_alias, fine_images, overprint_preview: found.overprints(), ..Default::default() };
    let raster = |(mut doc, art): (Document, Node)| {
        let img = render(&mut doc, art, region, scale, how.clone());
        (!effects::render_allowance::refused()).then_some(img)
    };
    // A cancelled export drops the result.
    let plates = found.plates(out, whole, &mut |plate| Some(spots::coverage(&raster(plate)?.pixels)))?;
    let (mut doc, art) = found.process(out, whole);
    let (process, size) = if ink_amounts {
        let px = render_inks(&mut doc, art, region, scale, how.clone())?;
        if effects::render_allowance::refused() {
            return None;
        }
        let px = px.finished(look);
        let size = px.size();
        (spots::Process::Inks(px), size)
    } else {
        let mut px = raster((doc, art))?;
        look.finish_pixels(&mut px.pixels);
        (spots::Process::Rgba(px.to_straight(), px.width), (px.width, px.height))
    };
    let place = |d: &mut Document, blob: ImageBlob| effect_node(d, blob, size, region, scale);
    let mut images = spots::group(out, process, plates, found.keeps_process(), &place)?;
    // The images have the inks of the mesh pieces, but not those that an effect took from them.
    if let Some(lost) = vectorcraft_doc::existing_mesh_ink_losses(out, whole) {
        images.extras_mut().mesh_ink_sources = Some(lost);
    }
    Some(images)
}

/// The image node of `out` that shows `blob`, `width` × `height` pixels of raster effects over
/// `region`, `scale` pixels a point.
fn effect_node(out: &mut Document, blob: ImageBlob, (width, height): (u32, u32), region: Rect, scale: f64) -> Node {
    let id = out.alloc_id();
    let mut key = format!("raster-effect-{}", id.0);
    while out.images.contains_key(&key) {
        key.push('+');
    }
    out.images.insert(key.clone(), blob);
    let xf = Affine::translate(region.origin().to_vec2()) * Affine::scale(1.0 / scale);
    let mut image =
        Node::new(id, NodeKind::Image(Box::new(ImageObject { key, width, height, xf, link: None, placement: Default::default(), pixels: None })));
    image.name = Some("Raster effect".into());
    image
}

/// The raster effects `n` draws with: its own visible ones and those of its fills and strokes
/// ([`effects::draws_effects`]: not a hidden one's). None on guides and clipping paths, which
/// paint nothing.
pub(crate) fn raster_fx(n: &Node) -> Vec<RasterFx> {
    raster_fx_below(n, n.appearance.items.len())
}

/// Remove the raster effects that [`raster_fx_below`] lists. Its Transform effects keep their
/// reference points ([`effects::pin_transforms`]).
pub(crate) fn strip_raster_below(n: &mut Node, row: usize) {
    effects::pin_transforms(n);
    n.appearance.effects.retain(|e| !effects::is_raster(&e.id));
    for it in n.appearance.items.iter_mut().take(row) {
        it.effects_mut().retain(|e| !effects::is_raster(&e.id));
    }
}

/// Remove the raster effects of the fills and strokes of `n` from `row` up. Its Transform effects
/// keep their reference points ([`effects::pin_transforms`]).
pub(crate) fn strip_raster_rows(n: &mut Node, row: usize) {
    effects::pin_transforms(n);
    for it in n.appearance.items.iter_mut().skip(row) {
        it.effects_mut().retain(|e| !effects::is_raster(&e.id));
    }
}

/// Remove the raster effects of `n` (its own and its fills' and strokes') and, with `members`, of
/// everything inside it.
pub(crate) fn strip_raster(n: &mut Node, members: bool) {
    retain_effects(n, members, &|e| !effects::is_raster(&e.id));
}

/// Keep the effects of `n` (its own and its fills' and strokes') that `keep` accepts and, with
/// `members`, of everything inside it. The Transform effects among them keep their reference points
/// ([`effects::pin_transforms`]).
fn retain_effects(n: &mut Node, members: bool, keep: &dyn Fn(&Effect) -> bool) {
    effects::pin_transforms(n);
    n.appearance.effects.retain(keep);
    for it in &mut n.appearance.items {
        it.effects_mut().retain(keep);
    }
    if members {
        for c in n.children_mut().into_iter().flatten().filter(|c| !c.is_ruler_guide()) {
            retain_effects(Arc::make_mut(c), true, keep);
        }
    }
}

/// The blend modes of the shadows and outer glows `fx`, in the order they first come.
fn below_modes(fx: &[RasterFx]) -> Vec<BlendMode> {
    let mut seen = HashSet::new();
    fx.iter().filter_map(RasterFx::mode).filter(|mode| seen.insert(*mode)).collect()
}

/// `n` with those of its shadows and outer glows that paint in `mode`.
fn with_below_mode(n: &Node, mode: BlendMode) -> Node {
    let mut only = n.clone();
    retain_effects(&mut only, false, &|e| effect_mode(e).is_none_or(|m| m == mode));
    only
}

/// The blend mode that all the shadows and glows in `fx` that show paint in. `None` when they use several, and
/// when none shows.
fn common_mode(fx: &[RasterFx]) -> Option<BlendMode> {
    let mut modes = fx.iter().filter(|fx| effects::paints_with_mode(fx)).filter_map(RasterFx::mode);
    let mode = modes.next()?;
    modes.all(|next| next == mode).then_some(mode)
}

/// Does an image in `mode` leave the art under its white pixels as it is?
fn white_is_clear(mode: BlendMode) -> bool {
    matches!(mode, BlendMode::Multiply | BlendMode::Darken | BlendMode::ColorBurn)
}

/// Do the Document Raster Effects Settings of `d` put white behind the images of raster effects?
fn on_white(d: &Document) -> bool {
    d.raster_effects.background == Background::White
}

/// The blend modes that have an image each in [`below_images`], the lowest image first. Empty when one image holds
/// all of `fx`: with one mode, and where the white behind an upper image would hide the images under it.
fn modes_apart(d: &Document, fx: &[RasterFx]) -> Vec<BlendMode> {
    let mut modes = below_modes(fx);
    let hides = on_white(d) && modes.iter().skip(1).any(|mode| !white_is_clear(*mode));
    if modes.len() < 2 || hides {
        modes.clear();
    }
    modes
}

/// The images of the shadows and outer glows of `n`, one per blend mode they use ([`modes_apart`]),
/// each composited with its mode: rendered alone, over nothing, they can't blend with the art below
/// the object, so the image does. One image of several modes is composited with the one that shows, or
/// with Normal when more of them do.
fn below_images(d: &mut Document, n: &Node, stored: Stored, cache: Option<&mut ShadowCache>) -> Option<Vec<Node>> {
    let fx = raster_fx(n);
    let modes = modes_apart(d, &fx);
    if modes.is_empty() {
        let mut image = raster_image_as(d, n, true, false, stored, cache, None)?;
        image.blend = match below_modes(&fx)[..] {
            [mode] => mode,
            _ => common_mode(&fx).unwrap_or_default(),
        };
        return Some(vec![image]);
    }
    modes
        .into_iter()
        .map(|mode| {
            let only = with_below_mode(n, mode);
            let mut image = raster_image_as(d, &only, true, false, stored, None, None)?;
            image.blend = mode;
            Some(image)
        })
        .collect()
}

/// The raster effects of `n` (its own, its fills' and strokes') as an embedded image of `d`
/// rendered at the document's raster effects resolution, or at a Rasterize effect's finer one (an
/// object whose only raster effect of its own is a Rasterize gets [`rasterize_effect_image`]'s image),
/// without `n`'s transparency (that stays on the object). With `below` (they all paint below it:
/// shadows and outer glows) the image holds just them; with `members` too, a group's or layer's
/// image leaves out its members' raster effects (they get images of their own), though its shadows
/// and glows fall from what those effects paint too, as on the canvas ([`effect_art`]).
pub(crate) fn raster_image(d: &mut Document, n: &Node, below: bool, members: bool) -> Option<Node> {
    raster_image_as(d, n, below, members, Stored::default(), None, None)
}

/// [`raster_image`] stored as `stored` says.
fn raster_image_as(
    d: &mut Document,
    n: &Node,
    below: bool,
    members: bool,
    stored: Stored,
    cache: Option<&mut ShadowCache>,
    report: Option<&mut FlattenReport>,
) -> Option<Node> {
    use effects::stroke::{record_raster_lobe_fallback, tracks_raster_lobe_fallbacks, with_lobe_fallback, without_lobe_fallback};

    let make = |d: &mut Document| make_raster_image(d, n, below, members, stored, cache, report);
    let make = |d: &mut Document| {
        if !vectorcraft_render::tracks_band_fallback_images() {
            return make(d);
        }
        // The image holds the fallbacks drawn while it was made, those of the images made inside
        // it included: the ones given to those images move to it.
        let (given, before) = (vectorcraft_render::band_fallbacks_given(), vectorcraft_render::rasterize_band_fallbacks());
        let image = make(d);
        let drawn = vectorcraft_render::rasterize_band_fallbacks().wrapping_sub(before);
        // Without an image the fallbacks stay with nothing, and the export counts them as written.
        if drawn > 0
            && let Some(image) = &image
        {
            let inside = vectorcraft_render::band_fallbacks_given().wrapping_sub(given);
            let mut bytes = vec![];
            vectorcraft_doc::swatches::walk_with_masks(image, &mut |n| {
                if let NodeKind::Image(im) = &n.kind
                    && let Some(blob) = d.image_blob(im)
                {
                    bytes.push(blob.bytes.clone());
                }
            });
            if !bytes.is_empty() {
                vectorcraft_render::give_band_fallbacks(drawn.wrapping_sub(inside), &bytes);
            }
        }
        image
    };
    if !tracks_raster_lobe_fallbacks() {
        return make(d);
    }
    let (image, fallback) = without_lobe_fallback(|| with_lobe_fallback(|| make(d)));
    if fallback && let Some(image) = &image {
        vectorcraft_doc::swatches::walk_with_masks(image, &mut |n| {
            if let NodeKind::Image(im) = &n.kind
                && let Some(blob) = d.image_blob(im)
            {
                record_raster_lobe_fallback(&blob.bytes);
            }
        });
    }
    image
}

fn make_raster_image(
    d: &mut Document,
    n: &Node,
    below: bool,
    members: bool,
    stored: Stored,
    cache: Option<&mut ShadowCache>,
    mut report: Option<&mut FlattenReport>,
) -> Option<Node> {
    let mut placements_refused = false;
    if !below && let Some(image) = rasterize_effect_image(d, n, stored.inks, report.as_deref_mut(), &mut placements_refused) {
        return Some(image);
    }
    // An expansion that has no room for the placements drops what is made here.
    if !vectorcraft_doc::live::reserve_placement_work(|| 0) {
        return None;
    }
    let whole = effect_art(d, n, below, members);
    let scale = image_scale(d, n);
    if !below {
        let mixes = InkMixes::of_job(report.as_deref());
        let job = report.as_deref().map_or_else(SpotJob::default, |r| SpotJob { plates: r.spot_plates.as_ref(), mixes: Some(&mixes) });
        let holds = if placements_refused { Holds::PlacedCopies } else { Holds::Everything };
        let image = effect_image_with_cache(d, &whole, holds, scale, stored, None, job)?;
        if let Some(report) = report {
            report.record_svg_previews(d, &whole, std::slice::from_ref(&image));
            report.record_ink_mix(d, &image, mixes.found.get());
        }
        return Some(image);
    }
    if shadows_alone(d, &whole) {
        let cache = cache.filter(|_| n.extras().only_ports());
        return effect_image_with_cache(d, &whole, Holds::Shadows, scale, stored, cache, SpotJob::default());
    }
    let mut bare = whole.clone();
    strip_raster(&mut bare, false);
    effect_image(d, &whole, Holds::Around(&bare), scale, stored)
}

/// Does the pass that draws shadows and outer glows alone ([`Holds::Shadows`]) make the image of those of
/// `whole` ([`effect_art`])? That pass draws those of the object and of the lowest fill or stroke that draws.
/// An image that also holds those of a fill or stroke over other art is made around the art.
fn shadows_alone(d: &Document, whole: &Node) -> bool {
    let row = split_at(d, whole);
    let holds_upper = row == whole.appearance.items.len() && !effects::below_only_from(whole, over_art(whole));
    !holds_upper && vectorcraft_render::casts_alone(whole, row)
}

/// The art [`raster_image`] renders the raster effects of `n` from with `below` and `members`:
/// `n` without its transparency. With both, a group's or layer's members keep their raster effects
/// only where the group's or layer's shadows and glows draw alone ([`shadows_alone`]):
/// the silhouette that casts those holds what the members' effects paint, as on the canvas, and the
/// image does not.
fn effect_art(doc: &Document, n: &Node, below: bool, members: bool) -> Node {
    let mut whole = effect_source(n);
    if below && members && is_container(&whole) && !shadows_alone(doc, &whole) {
        for c in whole.children_mut().into_iter().flatten() {
            strip_raster(Arc::make_mut(c), true);
        }
    }
    whole
}

/// Object transparency is applied to the generated image by its wrapper.
fn effect_source(n: &Node) -> Node {
    let mut whole = n.clone().with_mask(None);
    (whole.opacity, whole.blend) = (1.0, Default::default());
    whole
}

/// Pixels per point of the image of the raster effects of `n`: the document's raster effects
/// resolution, or a Rasterize effect's finer one, which is rendered at its own. A Rasterize effect
/// of type's painted frame or path counts: an image of type holds what the frame paints.
fn image_scale(d: &Document, n: &Node) -> f64 {
    let frame = if effects::has_painted_type_frame(n) { n.type_path_shape() } else { None };
    let fx = std::iter::once(n).chain(&frame).flat_map(raster_fx);
    fx.filter_map(|fx| if let RasterFx::Rasterize(r) = fx { r.ppi } else { None }).fold(effects_scale(d), |s, ppi| s.max(ppi / 72.0))
}

/// The most images [`raster_image`] makes of the raster effects of `n` in `d` with `below` and
/// `members`: one, two when it holds ink amounts and can need an opacity mask, or the images that
/// keep its spot inks ([`spots::Spots::images`]).
pub(crate) fn raster_images(d: &Document, n: &Node, below: bool, members: bool) -> u32 {
    raster_images_for(d, n, (below, members), None, true)
}

/// [`raster_images`] for a job that prints the spot inks of `plates` on plates of their own
/// ([`spots::Spots::for_plates`]), and for a file whose images can hold ink amounts (`inks`) or not.
fn raster_images_for(d: &Document, n: &Node, (below, members): (bool, bool), plates: Option<&BTreeSet<String>>, inks: bool) -> u32 {
    if !below && let Some(spots) = spots::Spots::for_plates(d, &effect_art(d, n, below, members), plates) {
        return spots.images(|| raster_pixels(d, n, below, members));
    }
    let masked = inks
        && d.color_mode == ColorMode::Cmyk
        && match (!below).then(|| rasterize_effect_size(d, n)).flatten() {
            Some((r, _)) => r.color_model == RasterColorModel::Document && !r.white,
            None => inks::can_need_mask(d),
        };
    1 + u32::from(masked)
}

/// The keys of the images `n` shows, an opacity mask's included.
pub(crate) fn image_keys(n: &Node) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
        if let NodeKind::Image(im) = &n.kind {
            found.insert(im.key.clone());
        }
    });
    found
}

/// The images [`raster_image`] made in `n`: those it shows ([`image_keys`]), each once.
pub(crate) fn images_made(n: &Node) -> u32 {
    u32::try_from(image_keys(n).len()).unwrap_or(u32::MAX)
}

/// The pixels of each image [`raster_image`] makes of the raster effects of `n` in `d` with `below`
/// and `members`, as [`effect_image`] sizes it, or at the resolution and with the room around the
/// art of the object's own Rasterize effect when that makes the image ([`rasterize_effect_image`]);
/// 0 when it paints nothing.
pub(crate) fn raster_pixels(d: &Document, n: &Node, below: bool, members: bool) -> u64 {
    if !below && let Some((_, pixels)) = rasterize_effect_size(d, n) {
        return pixels;
    }
    effect_pixels(d, &effect_art(d, n, below, members), image_scale(d, n))
}

/// The pixels of the image that [`effect_image`] makes of `art` at `scale` pixels per point.
fn effect_pixels(d: &Document, art: &Node, scale: f64) -> u64 {
    effect_region(d, art, scale).map_or(0, |(r, scale)| ((r.width() * scale).round() * (r.height() * scale).round()) as u64)
}

/// The options and the pixels of the image that [`rasterize_effect_image`] makes of `n`: 0 pixels
/// when `n` draws only guides and template layers. `None` when [`effect_image`] makes the image of
/// `n`, when the image is past the limits of Object › Rasterize, and when `n` paints nothing.
fn rasterize_effect_size(d: &Document, n: &Node) -> Option<(effects::Rasterize, u64)> {
    let (mut art, r, _) = rasterize_effect_art(d, n)?;
    rasterize_pixels(d, &mut art, r).map(|pixels| (r, pixels))
}

/// The pixels of the image that Object › Rasterize makes of `art` with the options `r`, measured as it
/// measures it, hidden art as if shown. `None` past its limits and for art that paints nothing.
fn rasterize_pixels(d: &Document, art: &mut Node, r: effects::Rasterize) -> Option<u64> {
    art.visible = true;
    if draws_view_items_alone(d, art) {
        return Some(0);
    }
    let scale = r.ppi.unwrap_or(d.raster_effects_ppi) / 72.0;
    let side = f64::from(vectorcraft_render::MAX_RASTER_SIDE);
    let b = vectorcraft_render::rasterize_bounds(d, art)?;
    // With room for the letters that the image draws on whole pixels.
    let image = r.at_document_ppi(d.raster_effects_ppi);
    let b = effects::with_letters_room_of(&d.symbol_boxes(), std::slice::from_ref(&*art), &image, b, None);
    let b = b.inflate(image.add_around, image.add_around);
    let (w, h) = (effects::Rasterize::whole_pixels(b.width() * scale), effects::Rasterize::whole_pixels(b.height() * scale));
    (w * h <= super::menucmds::MAX_PIXELS && w <= side && h <= side).then_some((w * h) as u64)
}

/// Does `whole` draw only guides and template layers, which an image of it leaves out? The dots that an
/// inverted Vector Halftone fills their area with are other art.
fn draws_view_items_alone(d: &Document, whole: &Node) -> bool {
    effects::stroke::without_lobe_fallback(|| {
        vectorcraft_render::rasterize_bounds(d, whole).is_none() && vectorcraft_render::drawn_bounds(d, whole).is_some()
    })
}

/// The images Effect › Rasterize makes of `n` ([`rasterize_effect_art`]), keeping spot inks when eligible.
/// The image includes what the raster effects of the fills and strokes paint, while the object's
/// transparency stays on the object. When Transform
/// effects after the Rasterize effect move or copy its image ([`vectorcraft_render::rasterize_stage`]),
/// the image is made of the art before them once and placed by each of their maps, as the canvas
/// draws it: with copies, a group of the placements with the lowest first. A Rasterize effect right
/// after such Transform effects makes its image of what they place. An empty group when `n`
/// holds only guides and template layers, which no image shows. `None` otherwise, when
/// those Transform effects flatten every placement, when the image can't be made, or when the
/// placements do not fit in the limit that `report` keeps ([`FlattenReport::placements_left`]), so that
/// one image shows them all, or in that of an expansion around this. With `ink_amounts`, images in the
/// document's color model hold the inks of a CMYK document, a see-through one in a group with its
/// opacity mask.
/// Sets `placements_refused` when the copies exceed the report's placement budget.
fn rasterize_effect_image(
    d: &mut Document,
    n: &Node,
    ink_amounts: bool,
    mut report: Option<&mut FlattenReport>,
    placements_refused: &mut bool,
) -> Option<Node> {
    use vectorcraft_doc::live::reserve_placement_work;

    let (whole, r, maps) = rasterize_effect_art(d, n)?;
    if draws_view_items_alone(d, &whole) {
        return Some(Node::group(d.alloc_id(), vec![]));
    }
    // The first placement takes the place of `n`.
    let added = maps.as_ref().map_or(0, |maps| maps.len() - 1);
    let room = report.as_ref().map_or(usize::MAX, |report| report.placements_left);
    if added > room {
        *placements_refused = true;
        return None;
    }
    let p = json!({
        "ppi": r.ppi.unwrap_or(d.raster_effects_ppi),
        "colorModel": r.color_model.id(),
        "background": if r.white { "white" } else { "transparent" },
        "antiAlias": if !r.anti_alias { "none" } else if r.hinted { "type" } else { "art" },
        "clippingMask": r.clipping_mask,
        "addAround": r.add_around,
    });
    let placement_cost = |image: &Node| added.saturating_mul(image.count_with_masks());
    let mixes = InkMixes::of_job(report.as_deref());
    let noted = report.is_some().then_some(&mixes);
    let mut make = |d: &mut Document, plates: Option<&BTreeSet<String>>| {
        let image = match rasterize_in_spots(d, &whole, &p, ink_amounts, SpotJob { plates, mixes: noted }) {
            Some(image) => image,
            None => {
                let image =
                    super::menucmds::rasterize_art(d, vec![whole.clone()], &p, "object.rasterize", ink_amounts, false, false).ok()?.into_node(d);
                // The replacement can keep its own opacity mask.
                let mut image = nest_masked(d, image);
                vectorcraft_doc::note_recolored_meshes(Some(&*d), &whole, &mut image);
                image
            }
        };
        if placement_cost(&image) > room {
            *placements_refused = true;
            // These keys are fresh and have not entered the document art or cache.
            for key in image_keys(&image) {
                d.images.remove(&key);
            }
            return None;
        }
        Some(image)
    };
    let key = maps.as_ref().and_then(|_| placed_rasters::Key::new(&whole, &p));
    // `n` holds the knockout it takes from the objects and the page around it ([`with_taken_knockout`]).
    // The page adds none to the copy, which is in no layer.
    let page_knockout = std::mem::take(&mut d.page_knockout);
    let made = vectorcraft_doc::live::undoing_failed_work(|| {
        if !reserve_placement_work(|| added) {
            return Ok(None);
        }
        let image = match (report.as_deref_mut(), key) {
            (Some(report), Some(key)) => shared_raster(d, report, key, make),
            (report, _) => make(d, report.and_then(|r| r.spot_plates.as_ref())),
        };
        // Only the first use of a shared raster looks for mixes, so they are noted before that use can be refused.
        if let (Some(report), Some(image)) = (report.as_deref_mut(), &image) {
            report.record_ink_mix(d, image, mixes.found.get());
        }
        // A shared raster can cost more than the remaining allowance.
        let past_room = image.as_ref().is_some_and(|image| placement_cost(image) > room);
        // Without an image nothing is placed, so the placements take nothing. A refusal stays.
        if past_room || image.is_none() && reserve_placement_work(|| 0) { Err(past_room) } else { Ok(image) }
    });
    d.page_knockout = page_knockout;
    let mut image = match made {
        Ok(image) => image?,
        Err(past_room) => {
            *placements_refused |= past_room;
            return None;
        }
    };
    let cost = placement_cost(&image);
    if !reserve_placement_work(|| cost.saturating_sub(added)) {
        return None;
    }
    if let Some(report) = report.as_deref_mut() {
        report.placements_left -= cost;
    }
    let image = match maps.as_deref() {
        None => image,
        Some([map]) => {
            image.transform(*map, false);
            image
        }
        Some(maps) => {
            // Each placement is an object of its own on the one image's pixels.
            let placed: Vec<Arc<Node>> = maps
                .iter()
                .map(|map| {
                    let mut copy = d.reid(&image);
                    copy.transform(*map, false);
                    Arc::new(copy)
                })
                .collect();
            Node::group(d.alloc_id(), placed)
        }
    };
    if let Some(report) = report {
        report.record_svg_previews(d, &whole, std::slice::from_ref(&image));
        report.keep_resolution(&image);
    }
    Some(image)
}

/// The image that `make` gives of the art of `key`, before it is placed, or a copy with an id of its own
/// of the one `report` keeps of the same art. An image that a warning counts is not kept.
fn shared_raster(
    d: &mut Document,
    report: &mut FlattenReport,
    key: placed_rasters::Key,
    make: impl FnOnce(&mut Document, Option<&BTreeSet<String>>) -> Option<Node>,
) -> Option<Node> {
    if let Some(image) = report.placed_rasters.get(&key) {
        return Some(d.reid(image));
    }
    let warnings = || (vectorcraft_render::decode_failures(), vectorcraft_render::rasterize_band_fallbacks(), uncut_strokes());
    let before = warnings();
    let (image, lobes) = effects::stroke::with_lobe_fallback(|| make(d, report.spot_plates.as_ref()));
    let image = image?;
    if !lobes && before == warnings() {
        report.placed_rasters.keep(key, image.clone());
    }
    Some(image)
}

/// The images Effect › Rasterize makes of `whole` with the params `p`, keeping the spot inks it is
/// painted with ([`spots::group`]), for the job `job`, and the process colors as ink amounts in a CMYK
/// document with `ink_amounts`; `None` when it keeps none, or an image can't be made.
fn rasterize_in_spots(d: &mut Document, whole: &Node, p: &Value, ink_amounts: bool, job: SpotJob<'_>) -> Option<Node> {
    if p["colorModel"] != RasterColorModel::Document.id() {
        return None;
    }
    let found = spots::Spots::for_plates(d, whole, job.plates)?;
    // As in `effect_images_in_spots`: the plates sample the art as the process image does.
    let ink_amounts = ink_amounts || found.holds_inks();
    let (fine, overprints) = (d.color_mode == ColorMode::Cmyk || found.holds_inks(), found.overprints());
    let raster = |(doc, art): (Document, Node), p: &Value| {
        super::menucmds::rasterize_art(&doc, vec![art], p, "object.rasterize", ink_amounts, fine, overprints).ok()
    };
    // The paper white of a white background goes in the process image.
    let mut clear = p.clone();
    clear["background"] = json!("transparent");
    let plates = found.plates(d, whole, &mut |plate| raster(plate, &clear)?.blob.coverage().map(|(_, _, cover)| cover))?;
    let process = raster(found.process(d, whole), p)?;
    let pixels = if process.blob.is_cmyk() {
        spots::Process::Inks(InkPixels::read(&process.blob, process.alpha.as_deref())?)
    } else {
        let (width, _, pixels) = process.blob.rgba()?;
        spots::Process::Rgba(pixels, width)
    };
    let place = |d: &mut Document, blob: ImageBlob| {
        let mut image = process.clone();
        (image.blob, image.alpha) = (blob, None);
        image.into_node(d)
    };
    let mut images = spots::group(d, pixels, plates, found.keeps_process(), &place)?;
    job.note_mixes(d, whole, &found);
    if let Some(lost) = vectorcraft_doc::existing_mesh_ink_losses(d, whole) {
        images.extras_mut().mesh_ink_sources = Some(lost);
    }
    Some(images)
}

/// What [`rasterize_effect_image`] makes its image of: `n`, or the art before the Transform effects
/// that move or copy the image, without the Rasterize effect and without its transparency; that
/// effect's options; and the maps those Transform effects place the image by, the lowest first,
/// without those that flatten it. The Rasterize effect is `n`'s own, or that of its one fill or stroke
/// that paints, with an image that Transform effects move ([`one_item_image`]). One that makes its image
/// of what Transform effects place of an earlier one's, or of copies that carry raster effects, keeps
/// those effects in the art. Those of the fills and strokes of `n` paint before its own, so the art
/// keeps them too. `None` when `n` has other raster effects of its own, when the last of its own is not
/// such a Rasterize effect, or when those Transform effects flatten every placement.
fn rasterize_effect_art(d: &Document, n: &Node) -> Option<(Node, effects::Rasterize, Option<Vec<Affine>>)> {
    let item = one_item_image(n);
    let n = item.as_ref().unwrap_or(n);
    let own = raster_fx_below(n, 0);
    let [before @ .., RasterFx::Rasterize(r)] = &own[..] else { return None };
    let r = *r;
    let rows = raster_fx(n).len() > own.len();
    let (stage, maps) = match vectorcraft_render::rasterize_stage(d, n) {
        Some((stage, maps)) => {
            let maps: Vec<Affine> = maps.into_iter().filter(|m| places(*m)).collect();
            if maps.is_empty() {
                return None;
            }
            (Some(stage), Some(maps))
        }
        // Past the limits on placed images, the art is copied and the last image holds the copies.
        None if !before.is_empty() && effects::placed_image_group(n).is_none() => return None,
        None => (None, None),
    };
    let n = stage.as_ref().unwrap_or(n);
    let images_copies = stage.is_some()
        && effects::images_copies(n)
        && matches!(&effects::raster_effects_of(effects::outer_effects(n), n.id.0)[..], [RasterFx::Rasterize(_)]);
    let at = n.appearance.effects.iter().rposition(|e| e.visible && e.id == effects::RASTERIZE)?;
    let mut whole = effect_source(n);
    if !before.is_empty() {
        // The limits on placed images count this effect, so they apply before it is taken out.
        whole = effects::staged(&whole, &[]);
    }
    whole.appearance.effects.remove(at);
    if !before.is_empty() && !images_copies && vectorcraft_render::rasterize_stage(d, &whole).is_none() {
        return None;
    }
    if rows && matches!(whole.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
        // This effect draws the images that Transform effects place of a path's fill or stroke
        // ([`effects::item_image_group`]) once more, and they count that way in the limits on placed
        // images. The images in the art of a symbol instance count without it.
        let mut extras = whole.extras_mut();
        let marks = extras.image_marks.get_or_insert_default();
        marks.draws = marks.draws.max(1).saturating_mul(2);
    }
    if images_copies && effects::images_transform_art(n) {
        // The copies' own appearances determine the image bounds and clipping outline.
        whole = effects::reshape(Some(d), &whole, None)?;
    }
    Some((whole, r, maps))
}

/// The one fill or stroke of path or compound path `n` that paints, as a path of its own, when
/// Transform effects move the image of its Rasterize effect ([`effects::item_image_group`]) and `n` has
/// no raster effect around it.
fn one_item_image(n: &Node) -> Option<Node> {
    let group = effects::item_image_group(n).filter(|g| g.appearance.effects.is_empty())?;
    match &group.children()?[..] {
        [image] => Some(Node::clone(image)),
        _ => None,
    }
}

/// The blend mode that the image of path or compound path `n` takes from its one fill or stroke that
/// paints, when Transform effects move that image ([`one_item_image`]). Normal for any other object,
/// and when the image holds a shadow or glow that the canvas draws with a mode of its own.
pub(crate) fn item_image_blend(n: &Node) -> BlendMode {
    one_item_image(n).map_or(BlendMode::Normal, |image| image.blend)
}

/// Does `map`, one of those a Rasterize image is placed by ([`vectorcraft_render::rasterize_stage`]),
/// place it? Not when it flattens it to a line or a point: the canvas draws nothing there.
fn places(map: Affine) -> bool {
    let det = map.determinant();
    det.is_finite() && det.abs() > 1e-12
}

/// The blend mode that an image of a path or compound path inherits from the one fill or stroke that
/// draws ([`effects::draws`]). The object must use Normal blending without isolation or object-level raster effects.
/// A fill or stroke in Normal returns `None`, as does one with a shadow or outer glow that draws
/// beside its pixels. A later pixel-changing effect on the same fill or stroke absorbs that shadow
/// or glow into the image.
pub(crate) fn row_blend(n: &Node) -> Option<BlendMode> {
    let alone = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        && n.blend == BlendMode::Normal
        && !n.isolate
        && effects::raster_effects(&n.appearance.effects).is_empty();
    let mut drawn = n.appearance.items.iter().filter(|i| effects::draws(i));
    let item = drawn.next().filter(|_| alone && drawn.next().is_none())?;
    let fx = effects::raster_effects(item.effects());
    if effects::beside_pixels(&fx).iter().any(RasterFx::is_below) {
        return None;
    }
    Some(item.blend()).filter(|blend| *blend != BlendMode::Normal)
}

/// `v` (an object without its raster effects) replaced by `image` of the object with them: the
/// image takes its place with its id, name and transparency (a layer keeps the image as its only
/// member). An image with a blend mode of its own gives it to `v`, or is the member of a group when
/// `v` has transparency that applies to the blended result.
pub(crate) fn replace_with_image(mut v: Node, image: Node) -> Node {
    // Raster preparation recorded the fallback with the pixels. The source's own
    // opacity mask still carries any fallback in its art independently.
    if v.extras().baked_stroke_lobes {
        v.extras_mut().baked_stroke_lobes = false;
    }
    if !v.is_layer() {
        // The mesh inks that the image is without, for a warning.
        let lost_inks = image.extras().mesh_ink_sources.clone();
        if lost_inks.is_some() || v.extras().mesh_ink_sources.is_some() {
            v.extras_mut().mesh_ink_sources = lost_inks;
        }
        if let Some(e) = v.extras_if_any() {
            // The new pixels already show a distorted image's distortion and a colorized image's
            // color.
            e.image_quad = None;
            (e.colorize, e.colorize_overprint) = (None, false);
            // An image or a group of images is none of the kinds of group `v` may have been.
            (e.graph, e.shaper, e.dimension, e.flare, e.trace) = (None, None, None, None, None);
            (e.live_paint_gaps, e.objects_on_path, e.generated) = (None, None, None);
            (e.compound_shape, e.type_outlines) = (false, false);
            // Nor does it clip by its members' overlap or come apart on Release.
            (e.clip_intersect, e.clip_wrapper) = (false, false);
        }
        if matches!(image.kind, NodeKind::Group { .. }) {
            // Its images don't knock each other out.
            v.knockout = Default::default();
        }
        let kind = if image.blend == BlendMode::Normal {
            image.kind
        } else if v.has_default_transparency() {
            v.blend = image.blend;
            image.kind
        } else {
            NodeKind::Group { children: vec![Arc::new(image)], clip: false }
        };
        let mut n = Node { kind, appearance: Default::default(), ..v };
        // A clip group's marks do not carry over to an image or a group of images.
        n.drop_marks_of_other_kinds();
        return n;
    }
    v.appearance = Default::default();
    v.set_clips(false);
    if let Some(ch) = v.children_mut() {
        // Its ruler guides stay above the image.
        let guides = ch.split_off(Node::guide_run_start(ch));
        *ch = std::iter::once(Arc::new(image)).chain(guides).collect();
    }
    v
}

/// [`replace_with_image`], with the members that the image does not show ([`hidden::image_members`])
/// beside it after `prepare` ([`hidden::put_beside`]), and with the hidden paint of its clipping path
/// ([`hidden::clip_paint`]).
fn replace_with_hidden_members(out: &mut Document, v: Node, mut image: Node, report: &mut FlattenReport, prepare: Prepare) -> Node {
    let hidden::ImageMembers { members, below, .. } = hidden::image_members(out, &v);
    let paint = hidden::clip_paint(out, &v);
    let paints = paint.background.is_some() || paint.fill.is_some() || paint.stroke.is_some();
    if members.is_empty() && !paints {
        return replace_with_image(v, image);
    }
    let enclosing = report.knocked_out;
    report.knocked_out = v.knocks_out(enclosing);
    // Keep a group when the image would take its place directly.
    if !v.is_layer() && !is_container(&image) && (image.blend == BlendMode::Normal || v.has_default_transparency()) {
        let blend = std::mem::take(&mut image.blend);
        image = Node::group(out.alloc_id(), vec![Arc::new(image)]);
        image.blend = blend;
    }
    let clip = v.clipping_path().cloned();
    let mut replacement = replace_with_image(v, image);
    // A layer's ruler guides already stay with the image.
    let kept: BTreeSet<_> = replacement.children().into_iter().flatten().map(|c| c.id).collect();
    let members = members.into_iter().filter(|c| !kept.contains(&c.id));
    let mut members: Vec<_> = members.map(|c| prepare(out, &c, report).map_or(c, Arc::new)).collect();
    let above = members.split_off(below.min(members.len()));
    hidden::put_beside(out, &mut replacement, (members, above), clip.as_deref(), paint);
    report.knocked_out = enclosing;
    replacement
}

/// `m` with `image` of its shadows and outer glows painted below its art: the image goes first in
/// a plain group or a layer (after a layer's clipping path). Anything else, a clip group included,
/// is grouped with the image under its id, name, visibility, lock and transparency, with the art in
/// the group shown and unlocked, and the clip group's clipping path does not clip the image. The
/// group alone has the object's attributes (SVG id, data, events, URL, tags) and slice options, but
/// the art keeps the data that tools read from a path itself ([`vectorcraft_doc::ObjectAttributes::tool_data`]).
pub(crate) fn put_below(d: &mut Document, m: &mut Node, image: Node) {
    let above_clip = usize::from(m.clipping_path_index() == Some(0));
    match &mut m.kind {
        NodeKind::Group { children, clip: false } => children.insert(0, Arc::new(image)),
        NodeKind::Layer { children, .. } => children.insert(above_clip.min(children.len()), Arc::new(image)),
        _ => {
            // Taken before the copy is made, as tags can hold megabytes of text.
            let mut extras = m.extras_mut();
            let (attrs, slice) = (extras.attrs.take(), extras.slice.take());
            drop(extras);
            let mut inner = m.clone();
            if let Some(tool_data) = attrs.as_deref().and_then(vectorcraft_doc::ObjectAttributes::tool_data) {
                inner.extras_mut().attrs = Some(tool_data);
            }
            (m.extras_mut().attrs, m.extras_mut().slice) = (attrs, slice);
            d.set_fresh_id(&mut inner);
            (inner.name, inner.opacity, inner.blend, inner.isolate) = (None, 1.0, Default::default(), false);
            (inner.visible, inner.locked) = (true, false);
            inner.extras_mut().mask = None;
            inner.extras_mut().wrap = None;
            // Knockout is between the object's own parts (a blend's steps): it stays with them,
            // so the image doesn't knock out the art over it.
            m.knockout = Default::default();
            inner.knockout_shape = false;
            m.appearance = Default::default();
            m.kind = NodeKind::Group { children: vec![Arc::new(image), Arc::new(inner)], clip: false };
            // A clip group's or an image's own marks stay with `inner`.
            m.drop_marks_of_other_kinds();
        }
    }
}

/// [`put_below`] with `images` (bottom first), which draws as the object of `m` does with its shadows and
/// outer glows. Members of `m` that knock each other out go in a group of their own above the images
/// ([`nest_knockout_members`]). With `enclosing`, the objects around `m` knock each other out, so a group of
/// the art and its images is one element there, and the art in it keeps the knockout it takes from them.
pub(crate) fn lay_below(d: &mut Document, m: &mut Node, images: Vec<Node>, enclosing: bool) {
    nest_knockout_members(d, m, enclosing);
    let wraps = !matches!(m.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { .. });
    // Each goes in first: the last one put is the lowest.
    for image in images.into_iter().rev() {
        put_below(d, m, image);
    }
    if !enclosing || !wraps {
        return;
    }
    m.knockout = Knockout::Off;
    if let Some(art) = m.children_mut().and_then(|children| children.last_mut())
        && art.knockout == Knockout::Neutral
        && matches!(art.kind, NodeKind::Group { clip: true, .. } | NodeKind::Blend { .. })
    {
        Arc::make_mut(art).knockout = Knockout::On;
    }
}

/// `n` with the knockout it takes from the objects around it (`enclosing`) as its own setting, when it is
/// a group, a layer or a blend: the image of its effects is drawn apart from them.
pub(crate) fn with_taken_knockout(n: &Node, enclosing: bool) -> Cow<'_, Node> {
    if !enclosing || n.knockout != Knockout::Neutral || !n.members_knock_out(enclosing) {
        return Cow::Borrowed(n);
    }
    Cow::Owned(Node { knockout: Knockout::On, ..n.clone() })
}

fn is_container(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
}

/// Can the raster effects of `n` go in an image under its untouched vector art? They must all
/// paint below it (shadows, outer glows) and belong to the object or to fills and strokes with
/// nothing painted under them (a stroke's shadow falls on the fills below it, and type's
/// characters or a group's members paint below its upper fills and strokes). The shadows-only
/// pass must also be able to draw any of type's row effects.
fn below_only(n: &Node) -> bool {
    effects::below_only_from(n, over_art(n)) && (!effects::has_type_row_raster(n) || vectorcraft_render::casts_alone(n, n.appearance.items.len()))
}

/// The place of the lowest fill or stroke of `n` with art of `n` painted under it: another fill
/// or stroke, type's characters or painted frame, or a group's or layer's members. Their number when
/// there is none.
fn over_art(n: &Node) -> usize {
    if effects::has_painted_type_frame(n) {
        return 0;
    }
    effects::over_art_without_frame(n)
}

/// Do shadows `fx` of paint without clear parts ([`paints_solid`]) cover the white behind their image themselves? The
/// Clipping Mask of the Document Raster Effects Settings of `d` leaves white only under the pixels that they draw. Those
/// of shadows without blur at full opacity are opaque, except along the edges.
fn cover_white(d: &Document, fx: &[RasterFx]) -> bool {
    let opaque = |fx: &RasterFx| matches!(fx, RasterFx::DropShadow { opacity, blur, .. } if *opacity >= 1.0 && *blur <= 0.0);
    d.raster_effects.clipping_mask && fx.iter().filter(|fx| effects::paints_with_mode(fx)).all(opaque)
}

/// Does fill or stroke `item` paint all of its shape in opaque colors? The art of a brush can have clear parts.
fn paints_solid(item: &AppearanceItem) -> bool {
    !translucent(item) && !matches!(item, AppearanceItem::Stroke(stroke) if stroke.brush.is_some())
}

/// Would the white behind the images of raster effects `fx`, those of an object or of a fill or stroke that paints
/// in `blend`, cover the art under it? Shadows and outer glows have an image below what casts them, which takes
/// their blend mode: with `apart` one for each mode, and otherwise one that is Normal when they use several. With
/// other raster effects the image holds the object, the fill or the stroke too. White covers nothing in some modes
/// ([`white_is_clear`]), and some shadows of `solid` paint show none ([`cover_white`]).
fn covers_in_white(d: &Document, fx: &[RasterFx], blend: BlendMode, apart: bool, solid: bool) -> bool {
    if !fx.iter().all(RasterFx::is_below) {
        return !white_is_clear(blend);
    }
    if solid && cover_white(d, fx) {
        return false;
    }
    if apart {
        return below_modes(fx).into_iter().any(|mode| !white_is_clear(mode));
    }
    !fx.is_empty() && !common_mode(fx).is_some_and(white_is_clear)
}

/// Does the Rasterize effect of `n`, or of its one fill or stroke, make the image of its raster effects
/// ([`rasterize_effect_image`])? That image has the background that the effect sets, as on the canvas.
fn sets_background(d: &Document, n: &Node) -> bool {
    raster_fx(n).iter().any(|fx| matches!(fx, RasterFx::Rasterize(_))) && rasterize_effect_art(d, n).is_some()
}

/// [`covers_in_white`] for the image of fill or stroke `item` of `n` alone. `which`: the raster effects that an
/// export makes into images, or `None` for Expand Appearance, which makes an image of each and one of several modes.
fn row_covers(d: &Document, n: &Node, item: &AppearanceItem, which: Option<Which>) -> bool {
    let covers = || covers_in_white(d, &effects::raster_effects(item.effects()), item.blend(), which.is_some(), paints_solid(item));
    if !effects::draws_effects(n, item) || !covers() {
        return false;
    }
    let mut alone = n.clone().with_mask(None);
    alone.appearance = Appearance { items: vec![item.clone()], ..Default::default() }.into();
    which.is_none_or(|which| imaged(&alone, which)) && !sets_background(d, &alone)
}

/// Does each copy that Transform effects make of `n` carry raster effects: its own, those of its fills and strokes, or
/// those of the solids of its 3D effect?
fn copies_carry(n: &Node) -> bool {
    effects::copies_carry_raster(n) || effects::has_copied_row_raster(n) || effects::solids_may_carry_raster(n)
}

/// Does Expand Appearance make one image of the raster effects of `n` for all the copies that Transform effects make
/// of it, although each copy carries them? It does with the white background of the Document Raster Effects
/// Settings, as the image of a copy would cover the copies under it with white. The image lies below all copies when
/// it holds only shadows and outer glows, and replaces them otherwise. White covers nothing in Multiply, Darken and
/// Color Burn: when the shadows and glows that show all use the same one of those modes, which their images take,
/// each copy has images of its own. So it has when the shadows of a path show no white ([`cover_white`]), and when a
/// Rasterize effect sets the background of the images ([`sets_background`]).
pub(crate) fn copies_share_image(d: &Document, n: &Node) -> bool {
    if !on_white(d) || !copies_carry(n) || sets_background(d, n) {
        return false;
    }
    let fx = raster_fx(n);
    if fx.iter().all(RasterFx::is_below) {
        let path = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
        let solid = path && n.appearance.items.iter().filter(|i| effects::draws(i)).all(paints_solid);
        return covers_in_white(d, &fx, BlendMode::Normal, false, solid);
    }
    let own = effects::raster_effects(&n.appearance.effects);
    covers_in_white(d, &own, BlendMode::Normal, false, false) || n.appearance.items.iter().any(|i| row_covers(d, n, i, None))
}

/// Would an image for each copy of `n`, or for each of its fills and strokes, cover the paint of `n` under it with the
/// white background of the Document Raster Effects Settings? One image then holds all raster effects of `n`: it lies
/// below all of its paint when they are shadows and outer glows, and replaces `n` otherwise. `which`: see
/// [`row_covers`].
fn white_covers(d: &Document, n: &Node, which: Option<Which>) -> bool {
    on_white(d) && (copies_share_image(d, n) || n.appearance.items.iter().skip(over_art(n)).any(|i| row_covers(d, n, i, which)))
}

/// Do the images of the raster effects that `which` takes from `n` lie below its untouched vector art: those of an
/// object of [`below_only`], and one image of all its shadows and outer glows that would cover its paint in white
/// ([`white_covers`])?
fn goes_below(d: &Document, n: &Node, which: Which) -> bool {
    below_only(n) || (raster_fx(n).iter().all(RasterFx::is_below) && white_covers(d, n, Some(which)))
}

/// Does one image that replaces `n` hold all its raster effects, as the white behind the images of its fills and
/// strokes would cover the paint under them ([`white_covers`])?
pub(super) fn one_image_on_white(d: &Document, n: &Node) -> bool {
    !raster_fx(n).iter().all(RasterFx::is_below) && white_covers(d, n, Some(Which::All))
}

/// The place of the lowest fill or stroke of `n` whose shadows and outer glows Expand Appearance
/// makes into images with the object that fill or stroke becomes, as they fall on the art under
/// it; the number of fills and strokes when there is none, and when one image holds them all so that its white
/// covers no paint of `n` ([`white_covers`]). With raster effects that do not paint below what
/// has them, every fill and stroke becomes an object where one image of them all would lose a blend
/// mode ([`splits_for_blends`]), and none does otherwise.
pub(crate) fn split_at(doc: &Document, n: &Node) -> usize {
    let items = &n.appearance.items;
    let has_fx = |i: &AppearanceItem| effects::draws_effects(n, i) && !effects::raster_effects(i.effects()).is_empty();
    let three_d = effects::has_solid(n) || effects::has_revolve(n);
    if three_d || white_covers(doc, n, None) {
        return items.len();
    }
    if !raster_fx(n).iter().all(RasterFx::is_below) {
        // An image that Transform effects move is made of the art before them.
        let splits = splits_for_blends(n) && effects::item_image_group(n).is_none() && casts_apart(n) && effects::type_row_split_fits(doc, n);
        return if splits { 0 } else { items.len() };
    }
    let over = over_art(n);
    let at = match n.kind {
        // Each copy of the object has the raster effects of its fills and strokes, and an image's
        // fills and strokes paint a shape of their own on each.
        NodeKind::Text(_) | NodeKind::Image(_) | NodeKind::SymbolInstance { .. } if effects::copies_carry_raster(n) => 0,
        // Each copy has its own fills and strokes: the shadows of one fall on the copies under it.
        NodeKind::Path { .. } | NodeKind::Compound { .. } if effects::has_transform_art(n) || effects::has_transform_copies(n) => {
            if items.iter().skip(over).any(has_fx) { 0 } else { items.len() }
        }
        // Split every row if the shadows-only pass cannot draw the lowest row's shadow.
        NodeKind::Text(_) if effects::has_type_row_raster(n) => {
            if vectorcraft_render::casts_alone(n, over) {
                over
            } else {
                0
            }
        }
        NodeKind::Path { .. } | NodeKind::Compound { .. } => over,
        // Its fills and strokes become objects among its members.
        NodeKind::Group { .. } | NodeKind::Layer { .. } => 0,
        _ => items.len(),
    };
    if items.iter().skip(at).any(has_fx) { at } else { items.len() }
}

/// A path along `path` with stroke `st` alone.
pub(crate) fn stroke_piece(d: &mut Document, path: &PathData, rule: FillRule, st: &StrokeLayer) -> Node {
    let mut p = super::pathops::shape_node(d, path.clone(), None);
    p.appearance = Appearance { items: vec![AppearanceItem::Stroke(st.clone())], ..Default::default() }.into();
    if let NodeKind::Path { rule: r, .. } | NodeKind::Compound { rule: r, .. } = &mut p.kind {
        *r = rule;
    }
    p
}

/// The warning for objects whose image keeps a blend mode from the art behind them ([`loses_blend`]).
pub(crate) const BLENDS_LOST: &str =
    "raster effects made some objects into images: the blend modes of their fills, strokes and shadows don't reach the art behind them";

/// The warning for objects whose image mixes a partial stain of a symbol by the amounts of each ink
/// ([`spots::Spots::mixes_ink_amounts`]).
pub(crate) const INKS_MIXED: &str =
    "raster effects made some partly tinted symbols into images that mix each ink on its own: spot inks can print where the mixed color has none";

/// Whether `art`, whose raster effects are images, shows one of `mixed`, images that mix a stain by the
/// amounts of each ink, in `regions`. An opacity mask prints no ink of the images in it.
pub(super) fn writes_ink_mix(art: &Document, regions: &[Rect], hidden: super::fileio::HiddenArtwork, mixed: &BlendLosses) -> bool {
    if mixed.is_empty() {
        return false;
    }
    let mut unmasked = art.clone();
    unmasked.edit_nodes_where(|n| n.extras().mask.is_some(), |n| n.extras_mut().mask = None);
    super::fileio::writes_blend_loss(&unmasked, regions, hidden, mixed)
}

/// Does an image of all that `n` paints lose a blend mode: that of a fill or stroke of its own, or of
/// a shadow, outer glow or inner glow over translucent paint? The image is rendered over nothing
/// and composited with the blend mode of the object alone, where the canvas blends each of these
/// with the art behind the object. An object that isolates its blending blends them within itself on
/// the canvas too, and so do the fills and strokes of one whose own effects draw its content as pixels.
pub(crate) fn loses_blend(n: &Node) -> bool {
    loses_row_or_shadow_blend(n) || loses_inner_glow(n)
}

/// [`loses_blend`] for an image of `n` that takes the blend mode of its one fill or stroke
/// ([`row_blend`]). The image keeps that mode. Shadows and glows drawn beside the pixels can lose
/// their separate blending.
pub(crate) fn image_loses_blend(n: &Node) -> bool {
    if row_blend(n).is_none() {
        return loses_blend(n);
    }
    let beside = |i: &AppearanceItem| effects::beside_pixels(&effects::raster_effects(i.effects())).iter().any(effects::paints_with_mode);
    effects::pixels_blend(n) != BlendMode::Normal || n.appearance.items.iter().filter(|i| effects::draws(i)).any(beside) || loses_inner_glow(n)
}

/// Does the image that raster effects `fx` make have an opaque white background? No effect after that
/// Rasterize effect changes its pixels.
fn opaque_background(fx: &[RasterFx]) -> bool {
    let changes = fx.iter().rev().find(|fx| effects::changes_pixels(fx));
    matches!(changes, Some(RasterFx::Rasterize(r)) if r.white && !r.clipping_mask)
}

/// Does shadow or outer glow `fx` paint with a blend mode?
fn blends_below(fx: &RasterFx) -> bool {
    fx.is_below() && effects::paints_with_mode(fx) && fx.mode() != Some(BlendMode::Normal)
}

/// The most of red, green and blue in the color of a shadow that looks the same multiplied as painted over the art.
/// Black ink alone is below it.
const NEAR_BLACK: f32 = 0.15;

/// Does shadow or outer glow `fx` have another color over art than it would without its blend mode? A black one
/// that multiplies or darkens does not, nor does a white one that screens or lightens.
fn tints_below(fx: &RasterFx) -> bool {
    let plain = match fx {
        RasterFx::DropShadow { mode, color, darkness: None, .. } | RasterFx::OuterGlow { mode, color, .. } => match mode {
            BlendMode::Multiply | BlendMode::Darken => color.to_rgb().iter().all(|c| *c < NEAR_BLACK),
            BlendMode::Screen | BlendMode::Lighten => color.to_rgb().iter().all(|c| *c > 1.0 - NEAR_BLACK),
            _ => false,
        },
        _ => false,
    };
    blends_below(fx) && !plain
}

/// Does `item` let the art under it show in a way that an EMF loses? An image keeps its opacity there, and the file
/// holds a gradient as one, with its clear stops. A contour gradient becomes one opaque color, and the opacity of a
/// stroke with a brush is that of paths.
fn fades_in_emf(item: &AppearanceItem) -> bool {
    match item.paint() {
        Paint::Gradient(g) if g.gradient.kind == GradientKind::Contour => translucent(item),
        Paint::Gradient(_) => item.opacity() < 1.0 && matches!(item, AppearanceItem::Stroke(s) if s.brush.is_some()),
        _ => item.opacity() < 1.0,
    }
}

/// Does a fill or stroke of `n` mix with the art of the object under it ([`over_art`]) in a way that a file which
/// keeps `mixing` loses when each of them is an object of its own? One image of the object then has its colors.
fn rows_mix(n: &Node, mixing: Mixing) -> bool {
    if mixing == Mixing::Kept {
        return false;
    }
    let opaque = mixing == Mixing::Opaque;
    n.appearance.items.iter().enumerate().skip(over_art(n)).filter(|(_, i)| effects::draws(i)).any(|(at, i)| {
        let fx = effects::raster_effects(i.effects());
        // Only an effect can paint anything for a fill or stroke at 0% opacity.
        if i.opacity() <= 0.0 && fx.is_empty() {
            return false;
        }
        let below = fx.iter().all(RasterFx::is_below);
        // Paint that no effect makes into pixels stays a vector object.
        let fades = if opaque { translucent(i) } else { fades_in_emf(i) };
        i.blend() != BlendMode::Normal
            || (fades && below)
            || ((fx.iter().any(tints_below) || opaque && !fx.is_empty()) && !(below && covers_own_art(n, at)))
    })
}

/// Does fill `at` of `n` hide all that the object paints under it, so that its shadow shows on none of that? The
/// fills of a path have one area, which an effect that is not a raster effect may change.
fn covers_own_art(n: &Node, at: usize) -> bool {
    let shown = |i: &AppearanceItem| i.effects().iter().filter(|e| e.visible).count();
    let (under, rest) = n.appearance.items.split_at(at);
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        && under.iter().filter(|i| effects::draws(i)).all(|i| i.is_fill() && shown(i) == 0)
        && rest.first().is_some_and(|i| i.is_fill() && !translucent(i) && shown(i) == effects::raster_effects(i.effects()).len())
}

fn loses_row_or_shadow_blend(n: &Node) -> bool {
    // The image of a fill or stroke whose shadow or glow has a mode of its own.
    if effects::pixels_blend(n) != BlendMode::Normal {
        return true;
    }
    let shadows = |effects: &[Effect]| effects::beside_pixels(&effects::raster_effects(effects)).iter().any(blends_below);
    let row_blends = |i: &AppearanceItem| effects::draws(i) && (i.blend() != BlendMode::Normal || shadows(i.effects()));
    let rows = || row_blends_reach_backdrop(n) && n.appearance.items.iter().any(row_blends);
    !n.isolate && (shadows(&n.appearance.effects) || rows())
}

fn loses_inner_glow(n: &Node) -> bool {
    !n.isolate && inner_glow_blends(n)
}

/// Do raster effects `fx` paint an Inner Glow that has a blend mode beside the pixels?
fn blended_inner_glow(fx: &[RasterFx]) -> bool {
    let mode_glow = |fx: &RasterFx| matches!(fx, RasterFx::InnerGlow { mode, opacity, .. } if *mode != BlendMode::Normal && *opacity > 0.0);
    effects::beside_pixels(fx).iter().any(mode_glow)
}

/// Can `paint` show what is under it? A pattern can.
fn see_through(paint: &Paint) -> bool {
    matches!(paint, Paint::Pattern { .. }) || effects::opaque_paint(paint).1.is_some()
}

fn translucent(item: &AppearanceItem) -> bool {
    item.opacity() < 1.0 || see_through(item.paint())
}

/// Does the effect stack in `fx` leave what it applies to faded, cleared, or spread?
/// A Rasterize effect on white ends any softness from earlier effects.
/// Shadows and outer glows do not count. Every SVG filter counts regardless of what it does to the alpha.
fn soft_edges(fx: &[RasterFx]) -> bool {
    fx.iter().filter(|fx| !fx.is_below()).fold(false, |soft, fx| effects::paints_silhouette(soft, std::slice::from_ref(fx)))
}

/// Does an Inner Glow with a blend mode, of `n` or of a fill or stroke of it, blend with the art under
/// what it paints on, through translucent paint? That of a group or layer over translucent members does
/// too ([`members_lose_blend`]).
fn inner_glow_blends(n: &Node) -> bool {
    let blends = blended_inner_glow;
    let own = effects::raster_effects(&n.appearance.effects);
    if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_)) && blends(&own) {
        let soft = effects::inner_glow_over_soft_paint(&own);
        // An opaque fill with hard edges covers all that the glow paints on, unless an effect of the
        // object changed them, and a stroke does not. So does a fill with the white background of a
        // Rasterize effect, where no geometry effect moves it.
        let covers_glow = |i: &AppearanceItem| {
            let fx = effects::raster_effects(i.effects());
            let opaque = (!translucent(i) && !soft_edges(&fx)) || (opaque_background(&fx) && !effects::has_geometry(i.effects()));
            !soft && i.is_fill() && opaque
        };
        // The white background of the object's own Rasterize effect lies under all of the glow.
        let on_white = !soft && opaque_background(&own);
        let mut rows = n.appearance.items.iter().filter(|i| effects::draws(i)).peekable();
        // Type without fills and strokes of its own has those of its characters.
        let shows = |fill: &Paint| !fill.is_none() && (soft || see_through(fill));
        // Characters with a stroke and no fill leave their outline clear, where the glow paints.
        let characters = matches!(&n.kind, NodeKind::Text(t) if members::drawn_runs(t).any(|r| shows(&r.style.fill) || members::stroked_only(r)));
        if !on_white && (characters || rows.peek().is_some()) && !rows.any(covers_glow) {
            return true;
        }
    } else if effects::inner_glow_over_soft_paint(&own) {
        // An image, a group or a layer, whose glow falls on what the effects before it painted.
        return true;
    }
    draws_rows_directly(n)
        && n.appearance.items.iter().any(|i| {
            let fx = effects::raster_effects(i.effects());
            effects::draws(i) && blends(&fx) && ((translucent(i) && !opaque_background(&fx)) || effects::inner_glow_over_soft_paint(&fx))
        })
}

/// Do the fills and strokes of `n` blend with the art behind it on the canvas? Its own shadows and
/// glows let the rows draw directly, as do Gaussian Blur and Feather at radius zero.
fn row_blends_reach_backdrop(n: &Node) -> bool {
    !n.isolate && draws_rows_directly(n)
}

/// Do the fills and strokes of `n` blend with the art under them, at least that in the object?
fn draws_rows_directly(n: &Node) -> bool {
    let direct = |fx: &RasterFx| !effects::changes_pixels(fx);
    effects::raster_effects(&n.appearance.effects).iter().all(direct) && !matches!(n.kind, NodeKind::SymbolInstance { .. })
}

/// Do the fills and strokes of type `n` become one image with its painted frame or path? The image of
/// one with a shadow or glow in a blend mode and a blur too can't blend with a frame under it.
pub(crate) fn image_needs_frame(n: &Node) -> bool {
    effects::has_type_row_raster(n) && effects::has_painted_type_frame(n) && (mixes_blends(n) || inner_glow_blends(n))
}

/// Would type `n`, whose fills and strokes keep their blend modes as objects of their own, copy too
/// many outlines for them? One image then holds them, with the frame or path they blend with.
pub(crate) fn rows_over_budget(doc: &Document, n: &Node) -> bool {
    effects::has_type_row_raster(n) && splits_for_blends(n) && !effects::type_row_split_fits(doc, n)
}

/// Do the raster effects of the fills and strokes of type `n` have one image around or below the type with its
/// painted frame or path, which then stays in one object with it: for their blend modes ([`image_needs_frame`],
/// [`rows_over_budget`]), and where the white behind an image of theirs would cover the frame ([`white_covers`])?
fn joins_frame(doc: &Document, n: &Node, which: Option<Which>) -> bool {
    let covers = || effects::has_type_row_raster(n) && effects::has_painted_type_frame(n) && white_covers(doc, n, which);
    image_needs_frame(n) || rows_over_budget(doc, n) || covers()
}

/// [`joins_frame`] when Expand Appearance makes the images.
pub(crate) fn expands_with_frame(doc: &Document, n: &Node) -> bool {
    joins_frame(doc, n, None)
}

/// [`joins_frame`] for type `n` with a painted frame or path and with raster effects that `which` makes into images.
fn exports_with_frame(doc: &Document, n: &Node, which: Which) -> bool {
    imaged(n, which) && effects::has_painted_type_frame(n) && joins_frame(doc, n, Some(which))
}

/// Does staging make type `n` and its painted frame one image? Its fills and strokes then blend with the frame in it
/// ([`image_needs_frame`]), would copy too many outlines ([`rows_over_budget`]), or mix in a way that the file `to`
/// loses ([`rows_mix`]). So does type whose frame holds an image that moves ([`holds_stage`]), where the
/// white behind the images of its characters would cover the frame ([`exports_with_frame`]).
fn staged_with_frame(n: &Node, to: Target) -> bool {
    let mixes = || effects::has_type_row_raster(n) && rows_mix(n, to.mixing);
    let moves = || n.type_path_shape().is_some_and(|shape| holds_stage(&shape, to)) && exports_with_frame(to.doc, n, to.which);
    image_needs_frame(n) || (effects::has_painted_type_frame(n) && (mixes() || rows_over_budget(to.doc, n) || moves()))
}

/// Does staging make one image of all that `n` draws, for more than an image that moves? It does so for type with its
/// painted frame ([`staged_with_frame`]), and for a group or layer with raster effects whose fills and strokes mix with
/// its members or with each other in a way that the file loses ([`rows_mix`]). A group without raster effects keeps its
/// vector art. So does a compound shape here, because its fills and strokes paint one path that the bake makes.
fn staged_whole(n: &Node, to: Target) -> bool {
    let whole = match n.kind {
        NodeKind::Text(_) => staged_with_frame(n, to),
        NodeKind::Group { .. } | NodeKind::Layer { template: false, .. } => !n.is_compound_shape() && rows_mix(n, to.mixing),
        _ => false,
    };
    whole && imaged(n, to.which)
}

/// Do the raster effects on `n` itself all paint below its art?
fn own_below(n: &Node) -> bool {
    effects::raster_effects(&n.appearance.effects).iter().all(RasterFx::is_below)
}

/// Do the fills and strokes of `n`, a path, a compound path or type, become objects of their own so
/// that they keep the blend modes that one image of them all loses ([`loses_blend`])? A path needs
/// something to take apart: several fills and strokes, or one under a shadow of the object or with a
/// blend mode that goes on the object it becomes ([`effects::hoists_blend`]). A stroke of no weight whose
/// raster effects draw ([`effects::draws`]) counts as any other stroke. Not for an object whose own
/// effects draw its content as pixels, or for one with a fill or stroke whose image would mix blend modes
/// ([`mixes_blends`]).
pub(crate) fn splits_for_blends(n: &Node) -> bool {
    let raster = |i: &AppearanceItem| !effects::raster_effects(i.effects()).is_empty();
    let items = || n.appearance.items.iter().filter(|i| effects::draws(i));
    let goes_on_object = |i: &AppearanceItem| i.blend() != BlendMode::Normal && effects::hoists_blend(i);
    let apart = || items().count() > 1 || items().any(goes_on_object) || !effects::raster_effects(&n.appearance.effects).is_empty();
    loses_row_or_shadow_blend(n)
        && own_below(n)
        && items().any(raster)
        && !mixes_blends(n)
        && match n.kind {
            NodeKind::Text(_) => !image_needs_frame(n),
            NodeKind::Path { .. } | NodeKind::Compound { .. } => apart(),
            _ => false,
        }
}

/// An image of a fill or stroke of `n` has one blend mode for the paint and its effects.
/// The canvas can blend the paint separately even when a pixel effect takes an earlier shadow or
/// glow into its pixels. Only shadows and glows after the last pixel effect blend with the backdrop
/// on their own. Effects that paint only below have an image of their own.
fn mixes_blends(n: &Node) -> bool {
    n.appearance.items.iter().any(|i| item_mixes_blends(i, i.blend()))
}

/// [`mixes_blends`] for fill or stroke `item`, painted with `blend`.
fn item_mixes_blends(item: &AppearanceItem, blend: BlendMode) -> bool {
    if !effects::draws(item) {
        return false;
    }
    let mut fx = effects::raster_effects(item.effects());
    fx.retain(|fx| fx.mode().is_none() || effects::paints_with_mode(fx));
    let blended = blend != BlendMode::Normal;
    !fx.iter().all(RasterFx::is_below)
        && (effects::beside_pixels(&fx).iter().any(blends_below) || (blended && fx.iter().any(|fx| fx.mode().is_some())))
}

/// Note in `report` which images of `split`, the objects that [`split_items`] makes of the fills and
/// strokes of `n`, lose a blend mode that these no longer show: the image of a fill or stroke that
/// mixes blend modes ([`mixes_blends`]), whose own mode can have moved to the object it became, and the
/// one image of them all that an Inner Glow or a pixel effect of `n` itself needs.
fn note_split_losses(n: &Node, split: &Node, report: &mut FlattenReport) {
    if !own_below(n) {
        report.split_losses.insert(split.id, loses_blend(n));
    }
    for piece in split.children().into_iter().flatten() {
        let blend = |i: &AppearanceItem| if i.blend() == BlendMode::Normal { piece.blend } else { i.blend() };
        if piece.appearance.items.iter().any(|i| item_mixes_blends(i, blend(i))) {
            report.split_losses.insert(piece.id, true);
        }
    }
}

/// Can one image hold the shadows and outer glows of `n` itself, cast from its fills and strokes with
/// their raster effects, without the shadows of those ([`casting_group`])? Geometry effects of the
/// object change its shadows too, and the group has none, so an object with such effects casts from
/// itself when its lowest fill or stroke that draws has a shadow of its own ([`shadows_hold_row`]).
fn casts_apart(n: &Node) -> bool {
    let own = &n.appearance.effects;
    effects::raster_effects(own).is_empty() || (vectorcraft_render::casts_alone(n, 0) && !(shadows_hold_row(n, 0) && effects::has_geometry(own)))
}

/// `n`, a path, a compound path or type, in a group that has the raster effects of `n` itself, as the
/// Transform effects of `n` listed after them scale, turn and reflect them ([`effects::without_geometry`]).
/// The pass that draws shadows alone ([`Holds::Shadows`]) draws those that the group casts, from all that
/// `n` paints, without the shadows of its fills and strokes.
pub(crate) fn casting_group(d: &mut Document, n: &Node) -> Node {
    let mut art = effect_source(n);
    strip_raster_below(&mut art, 0);
    let mut group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(art)], clip: false });
    group.appearance.effects = effects::without_geometry(&n.appearance.effects, n.id.0);
    group.appearance.effects.retain(|e| effects::is_raster(&e.id));
    group
}

/// Does the pass that draws the shadows of `n` alone ([`Holds::Shadows`]) draw those of a fill or
/// stroke from `row` up too, the lowest one that draws?
pub(crate) fn shadows_hold_row(n: &Node, row: usize) -> bool {
    let Some(lowest) = n.appearance.items.iter().position(effects::draws) else { return false };
    let drawn = match n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => true,
        NodeKind::Text(_) => lowest < n.appearance.contents_at() && !effects::has_painted_type_frame(n),
        _ => false,
    };
    drawn && lowest >= row && n.appearance.items.get(lowest).is_some_and(|i| effects::raster_effects(i.effects()).iter().any(RasterFx::is_below))
}

/// Note in `report` that one of `images`, those of the shadows and outer glows of `n` below it, has several blend
/// modes ([`modes_apart`]): it does not blend them with the art behind the object.
fn note_mixed_modes(out: &Document, n: &Node, images: &[Node], report: &mut FlattenReport) {
    let fx = raster_fx(n);
    if let [image] = images
        && !n.isolate
        && common_mode(&fx).is_none()
        && fx.iter().any(blends_below)
    {
        report.record_blend_loss(out, image);
    }
}

/// Does one image take the place of `n` although its fills and strokes could have images of their own
/// ([`split_items`])? The object's own Rasterize effect, last of its raster effects, makes one image of all of them,
/// each as it paints on the object: apart, one takes its opacity after its raster effects. So does a white background
/// that would cover the paint under those images ([`white_covers`]).
fn takes_whole(d: &Document, n: &Node, which: Which) -> bool {
    matches!(raster_fx_below(n, 0).last(), Some(RasterFx::Rasterize(_))) || white_covers(d, n, Some(which))
}

/// A path or compound path with several fills and strokes, some of them with raster effects, as a
/// group of one path per fill and stroke (each keeping its own effects, so each gets an image of
/// its own) under the object's transparency and effects. Also one with a single fill or stroke, and
/// type ([`effects::split_type_rows`]), where that keeps their blend modes ([`splits_for_blends`]).
/// Knockout Group is off on the group, whatever it is on `n`: the canvas draws the object as one element,
/// whose fills and strokes never knock each other out. `None` for other objects.
fn split_items(out: &mut Document, n: &Node) -> Option<Node> {
    let blends = splits_for_blends(n);
    let mut split = if matches!(n.kind, NodeKind::Text(_)) {
        if blends { effects::split_type_rows(out, n) } else { None }
    } else if blends || splits_items(n) {
        expand_split_path(out, n, &mut |d, path, rule, st| Some(stroke_piece(d, path, rule, st)), blends, false)
    } else {
        None
    }?;
    if matches!(split.kind, NodeKind::Group { .. }) {
        split.knockout = Knockout::Off;
    }
    Some(split)
}

/// The group of one path per fill and stroke of `n`. With `one_element` they composite as one element in
/// an enclosing knockout group.
pub(crate) fn expand_split_path(d: &mut Document, n: &Node, stroke_art: effects::StrokeArt<'_>, one_element: bool, rows_only: bool) -> Option<Node> {
    let mut expanded = if rows_only { effects::expand_leaf_rows(d, n, stroke_art) } else { effects::expand_leaf(d, n, stroke_art) }?;
    if one_element
        && n.knockout == Knockout::Neutral
        && matches!(expanded.kind, NodeKind::Group { clip: false, .. })
        && !effects::has_solid(n)
        && !effects::has_revolve(n)
    {
        expanded.knockout = Knockout::Off;
    }
    Some(expanded)
}

/// Whether [`split_items`] makes a path of each fill and stroke of `n` that draws ([`effects::draws`]): of a
/// stroke of no weight too, when its raster effects draw without paint.
pub(super) fn splits_items(n: &Node) -> bool {
    let drawn = || n.appearance.items.iter().filter(|i| effects::draws(i));
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        && drawn().count() >= 2
        && drawn().any(|i| !effects::raster_effects(i.effects()).is_empty())
}

/// Symbol instance `n` as a group of its symbol's art (placed, through its 9-slice guides when it
/// has them, clipped to their cells with `clips`, and tinted as the instance tints it) with the
/// instance's appearance and transparency, which PDF export draws the same: the instance alone has
/// no size to render its effects' image over. `None` for other objects.
fn placed_symbol(d: &Document, n: &Node, clips: bool) -> Option<Node> {
    let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return None };
    let art = vectorcraft_render::instance_art(&d.symbols.iter().find(|s| s.name == *symbol)?.art, n);
    let art = if clips { d.place_symbol_art(symbol, &art, *xf) } else { d.place_symbol_art_unclipped(symbol, &art, *xf) }?;
    let mut g = n.clone();
    g.appearance.effects = vectorcraft_doc::symbol_overrides::art_effects(n);
    g.kind = NodeKind::Group { children: vec![Arc::new(art)], clip: false };
    Some(g)
}

/// Which objects' raster effects become images.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Which {
    /// Every raster effect (PDF).
    All,
    /// Effects SVG cannot represent faithfully, with their other raster effects; `filters`: the SVG
    /// written has filters (SVG Tiny 1.2 has none).
    Pixel { cmyk: bool, filters: bool },
}

impl Which {
    /// Whether the file has opacity masks: SVG Tiny 1.2 has none.
    fn writes_masks(self) -> bool {
        !matches!(self, Self::Pixel { filters: false, .. })
    }
}

/// Has `n` (its own, its fills' or strokes') raster effects `which` turns into an image?
fn imaged(n: &Node, which: Which) -> bool {
    let fx = raster_fx(n);
    match which {
        Which::All => !fx.is_empty(),
        Which::Pixel { cmyk, filters } => {
            // An SVG filter that is the object's last effect, and its only pixel effect, stays a filter.
            let pixels = fx.iter().filter(|f| matches!(f, RasterFx::Pixel(_) | RasterFx::Rasterize(_))).count();
            let live = filters
                && pixels == 1
                && effects::svg_filter::writes_live(&n.appearance.effects)
                && fx
                    .iter()
                    .any(|f| matches!(f, RasterFx::Pixel(effects::PixelFx::Svg(s)) if (!s.measured() || fx.len() == 1) && s.writes_as_svg11() && s.opens_again()));
            (pixels > 0 && !live)
                || (fx.iter().any(|f| matches!(f, RasterFx::DropShadow { darkness: Some(_), .. })) && (cmyk || !simple_rgb_shadow_source(n, &fx)))
        }
    }
}

/// A filter on one uniform RGB paint can express the source-color adjustment exactly.
/// Other paints need the existing rendered-effect image to keep their source-model semantics.
fn simple_rgb_shadow_source(n: &Node, fx: &[RasterFx]) -> bool {
    if !vectorcraft_color::cms::active().rgb_is_srgb() || !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) || fx.len() != 1 {
        return false;
    }
    // Other effects can generate varying source colors even from a single plain paint.
    let only_shadow = std::iter::once(&n.appearance.effects)
        .chain(n.appearance.items.iter().filter(|i| effects::draws_effects(n, i)).map(AppearanceItem::effects))
        .flatten()
        .all(|e| !e.visible || e.id == "stylize.dropShadow");
    if !only_shadow || n.extras().mask.is_some() {
        return false;
    }
    let mut paints = n.appearance.items.iter().filter(|i| effects::paints(i));
    let Some(item) = paints.next() else {
        return false;
    };
    paints.next().is_none() && matches!(item.paint(), Paint::Solid { color: vectorcraft_color::Color::Rgb { .. }, swatch: None, .. })
}

/// Does `n` hold raster effects that `which` turns into images: its own, its fills' and strokes',
/// its opacity mask's or (groups, layers and the live objects of [`draws_members`]) its members'? A
/// clipping path counts by what it paints ([`clip_paint_needs`]). Template layers, disabled opacity masks
/// and the hidden objects that the file leaves out ([`hidden::written`]) aren't drawn.
fn needs(n: &Node, which: Which) -> bool {
    hidden::written(n) && needs_shown(n, which)
}

/// [`needs`] of the root of a symbol's art or of an opacity mask's, which is drawn whatever its own
/// visibility ([`root_shown`]).
fn needs_shown(n: &Node, which: Which) -> bool {
    !matches!(n.kind, NodeKind::Layer { template: true, .. })
        && (imaged(n, which)
            || n.type_path_shape().is_some_and(|shape| needs(&shape, which))
            || (which.writes_masks() && n.extras().mask.as_ref().is_some_and(|m| !m.disabled && needs_shown(&m.art, which)))
            || (is_container(n) && members_need(n, which))
            || live_members_need(n, which))
}

/// [`needs`] of the members of a live object of [`draws_members`]. What a blend hides in its keys counts
/// when a step between them shows it.
fn live_members_need(n: &Node, which: Which) -> bool {
    if !draws_members(n) {
        return false;
    }
    if n.children().is_some_and(|ch| ch.iter().any(|c| needs(c, which))) {
        return true;
    }
    let NodeKind::Blend { children: keys, spec } = &n.kind else { return false };
    // Checked first: the steps are copies.
    let mut listed = false;
    for key in keys {
        vectorcraft_doc::swatches::walk_with_masks(key, &mut |n| {
            listed |= !raster_fx(n).is_empty() || n.type_path_shape().is_some();
        });
    }
    listed && vectorcraft_doc::blend::any_blend_step_from_hidden(keys, spec, |step| needs(&step, which))
}

/// The warning for an SVG that [`holds_member_effects`].
pub(crate) const MEMBER_EFFECTS_LOST: &str =
    "raster effects on the members of some blends, repeats, Intertwine groups or envelopes were not made into images and can be missing";

/// Does `doc`, prepared by [`flatten_pixel_effects_for`] with the same `filters`, still show a live
/// object whose members have raster effects that need images ([`live_object_group`]), or an object of
/// `left` ([`LostImages::members_left`]): a group in the place of a live object that still has such
/// members, or the art of a live object that lost those effects?
pub(in crate::cmd) fn holds_member_effects(doc: &Document, filters: bool, left: &MembersLeft) -> bool {
    fn holds(n: &Node, which: Which, left: &MembersLeft) -> bool {
        if matches!(n.kind, NodeKind::Layer { template: true, .. }) {
            return false;
        }
        if left.stripped.contains(&n.id) {
            return true;
        }
        // A clipping path only gives a region: what it paints is apart from it by now.
        let clip = usize::from(n.clipping_path().is_some());
        // The objects around one of `left.stripped` need no images themselves.
        (!left.stripped.is_empty() || needs_shown(n, which))
            && (live_members_need(n, which)
                || (left.unmade.contains(&n.id) && is_container(n) && members_need(n, which))
                || (which.writes_masks() && n.extras().mask.as_ref().is_some_and(|m| !m.disabled && holds(&m.art, which, left)))
                || (is_container(n) && n.children_over_clipping_path().skip(clip).any(|c| hidden::written(c) && holds(c, which, left))))
    }
    let which = Which::Pixel { cmyk: doc.color_mode == ColorMode::Cmyk, filters };
    let shown = |nodes: &[Arc<Node>]| nodes.iter().any(|n| hidden::written(n) && holds(n, which, left));
    if shown(&doc.layers) {
        return true;
    }
    let _resources = WrittenHidden::in_resources();
    doc.symbols.iter().any(|s| holds(&s.art, which, left)) || doc.patterns.iter().any(|p| shown(&p.art))
}

/// Is `n` a blend, an envelope, a repeat or an Intertwine group, which draws the art it makes of its
/// members with their raster effects?
fn draws_members(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. })
}

/// [`needs`] of the members of group or layer `n`. The clipping path of one with a Pathfinder effect
/// counts as the member it is in that effect, too.
fn members_need(n: &Node, which: Which) -> bool {
    let clip = n.clipping_path_index();
    n.children()
        .into_iter()
        .flatten()
        .enumerate()
        .any(|(i, c)| if clip == Some(i) { clip_paint_needs(c, which) || (effects::has_pathfinder(n) && needs(c, which)) } else { needs(c, which) })
}

/// Does what `clip`, the clipping path of a clip group or clipping layer, paints
/// ([`Node::clip_paint`]) hold raster effects that `which` turns into images? The region it clips to
/// has none, and an object that only gives a region, such as a nested clip group, paints nothing.
fn clip_paint_needs(clip: &Node, which: Which) -> bool {
    // Checked first: the painted parts are copies.
    let effected = |n: &Node| {
        !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
            || !n.appearance.effects.is_empty()
            || n.appearance.items.iter().any(|i| !i.effects().is_empty())
            || n.extras().mask.is_some()
    };
    if !hidden::written(clip) || !effected(clip) {
        return false;
    }
    let clip = if clip.visible { Cow::Borrowed(clip) } else { Cow::Owned(Node { visible: true, ..clip.clone() }) };
    let paint = clip.clip_paint_kept(true);
    [paint.background, paint.fill, paint.stroke].into_iter().flatten().any(|mut part| {
        part.set_clipping_path(false);
        needs(&part, which)
    })
}

/// Whether [`flatten_pixel_effects_for`] without filters (SVG Tiny 1.2) draws visible object `n` of
/// `doc`, all but its own opacity mask, into an image. A live object of [`draws_members`] counts when
/// any of its members has effects for an image, because it becomes a group. So does any other object
/// that is no group or layer with `baked` ([`bakes_whole`] of `n` or of an object around it).
pub(crate) fn tiny_svg_image(doc: &Document, n: &Node, baked: bool) -> bool {
    // What a clipping path paints is taken apart from the region it clips to.
    fn drawn(n: &Node, which: Which) -> bool {
        if !matches!(n.kind, NodeKind::Path { clipping: true, .. }) {
            return imaged(n, which);
        }
        let mut paint = n.clone();
        paint.set_clipping_path(false);
        effects::clip_paints(n) && imaged(&paint, which)
    }
    fn holds(n: &Node, which: Which) -> bool {
        drawn(n, which) || n.children().is_some_and(|ch| ch.iter().any(|c| holds(c, which)))
    }
    let which = tiny_svg_effects(doc);
    if !is_container(n) {
        return drawn(n, which) || (baked || draws_members(n)) && holds(n, which);
    }
    // Baking takes a container's own fills and strokes apart from its members.
    let mut unpainted = n.clone();
    unpainted.appearance.items.clear();
    imaged(&unpainted, which)
}

/// The part of visible object `n` that gets an image without the rest of `n` in it, as
/// [`tiny_svg_image`] finds images: the frame or path of type, or a group's or layer's own fills and
/// strokes, here on a group without members.
pub(crate) fn tiny_svg_paint_image(doc: &Document, n: &Node) -> Option<Node> {
    let paint = if is_container(n) {
        let mut paint = Node::group(n.id, vec![]);
        paint.appearance.items = n.appearance.items.clone();
        paint
    } else {
        n.type_path_shape()?
    };
    imaged(&paint, tiny_svg_effects(doc)).then_some(paint)
}

/// Whether `n`'s own effects, not those of its members or of its fills and strokes, make baking
/// evaluate all of `n`.
pub(crate) fn bakes_whole(n: &Node) -> bool {
    let mut own = n.clone();
    own.appearance.items.clear();
    if let Some(members) = own.children_mut() {
        members.clear();
    }
    effects::needs_bake(&own)
}

fn tiny_svg_effects(doc: &Document) -> Which {
    Which::Pixel { cmyk: doc.color_mode == ColorMode::Cmyk, filters: false }
}

pub(crate) fn has_raster_symbols(doc: &Document) -> bool {
    doc.symbols.iter().any(|s| needs_shown(&s.art, Which::All))
}

/// `doc` with each symbol's art as its instances draw it ([`root_shown`]); `doc` itself when no
/// art has a hidden root.
fn symbol_roots_shown(doc: &Document) -> Cow<'_, Document> {
    if doc.symbols.iter().all(|s| s.art.visible) {
        return Cow::Borrowed(doc);
    }
    let mut out = doc.clone();
    for s in &mut out.symbols {
        // test-lint: allow lost-symbol-size hidden art has the same box
        s.art = root_shown(&s.art);
    }
    Cow::Owned(out)
}

/// For pre-rasterization culling, measure ordinary paths with the same pixel rectangle used
/// to generate the image. Retain more complex sources whose prepared pieces can have different
/// bounds, including Rasterize images placed by later transforms and images in symbol instances.
pub(super) fn raster_export_reaches(doc: &Document, n: &Node, raster_symbols: bool, over: &dyn Fn(Rect) -> bool) -> bool {
    if raster_symbols {
        let mut instance = false;
        n.walk(&mut |n| {
            instance |= matches!(n.kind, NodeKind::SymbolInstance { .. })
                || matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_some()));
        });
        if instance {
            return true;
        }
    }
    if !needs(n, Which::All) {
        return false;
    }
    let raster = raster_fx(n);
    if !matches!(n.kind, NodeKind::Path { .. }) || effects::needs_bake(n) || splits_items(n) || raster.len() != 1 || n.extras().mask.is_some() {
        return true;
    }
    // The artwork bounds already cover Rasterize on its own grid. The fallback image
    // also includes padding from Document Raster Effects Settings.
    let art = effect_art(doc, n, below_only(n), false);
    effect_region(doc, &art, image_scale(doc, n)).is_none_or(|(region, _)| over(region))
}

/// The art of `n`'s opacity mask with its raster effects as images. A disabled mask is not drawn
/// and keeps its art as it is, as do the masks in SVG Tiny, which has none: they take nothing from
/// what the Repeaters in tiles may generate. The hidden root of a mask's art is drawn, and stays
/// hidden.
fn walk_mask(out: &mut Document, n: &mut Node, report: &mut FlattenReport) {
    if matches!(report.which, Which::Pixel { filters: false, .. }) {
        return;
    }
    let id = n.id;
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut())
        && !m.disabled
        && let Some(art) = report.in_mask_of(id, |report| report.prepare_mask(m, |report| walk_baked(out, &m.drawn_art(), report)))
    {
        m.art = art;
    }
}

/// [`walk`] for `art` of an opacity mask or a pattern's tile, with its geometry effects baked first,
/// as those of the layers are: writers bake them too, which would reshape an object but not the
/// image made for it. A mask in a symbol's art keeps them live: an instance that scales the art does
/// not scale what they do. So do the tiles of a pattern that nothing drawn uses, so that the Repeaters
/// in them take nothing from what those in the others may generate.
fn walk_baked(out: &mut Document, art: &Node, report: &mut FlattenReport) -> Option<Node> {
    if !needs(art, report.which) {
        return None;
    }
    // Type whose rows blend with its painted frame is one image already ([`staged`]).
    let baked = if report.keeps_live { None } else { effects::bake_art_for_export_within(out, art, &mut report.art_left) };
    let Some(baked) = baked else { return walk(out, art, report) };
    Some(walk(out, &baked, report).unwrap_or(baked))
}

/// `n` with its raster effects (and its members' and its opacity mask's) as images, `None` when it
/// has none. An object whose effects all paint below it keeps its vector art over an image of
/// them; one whose effects change it (blur, feather, inner glow) becomes the image.
fn walk(out: &mut Document, n: &Node, report: &mut FlattenReport) -> Option<Node> {
    // A cancelled export leaves the rest of the document as it is: the caller drops the result.
    if vectorcraft_doc::cancel::is_cancelled() {
        return None;
    }
    let checkpoint = report.checkpoint();
    report.in_object(n, |report| {
        let result = hidden::prepared(out, n, |out, n| walk_inner(out, n, report));
        report.attribute_since(checkpoint, n);
        result
    })
}

fn walk_inner(out: &mut Document, n: &Node, report: &mut FlattenReport) -> Option<Node> {
    let which = report.which;
    if !needs(n, which) {
        return None;
    }
    let separate = |n: &Node| separate_raster_type_clip(n, which).or_else(|| separate_raster_clip(n, which));
    if let Some(mut group) = hidden::separated(n, separate) {
        effects::keep_knockout_element(n, report.knocked_out, &mut group);
        let mut prepared = walk(out, &group, report).unwrap_or(group);
        // A retained vector part can still carry ID-seeded geometry for its writer.
        if !effects::needs_bake(&prepared) {
            effects::preserving_shared_mask_ids(|| effects::fresh_ids(out, &mut prepared, &mut Default::default()));
        }
        return Some(prepared);
    }
    let mixed = rows_mix(n, report.mixing);
    let framed_rows = effects::has_type_row_raster(n) && effects::has_painted_type_frame(n) && imaged(n, which);
    if n.type_path_shape().is_some_and(|shape| framed_rows || needs(&shape, which))
        && !(framed_rows && mixed)
        && !exports_with_frame(out, n, which)
        && let Some(group) = effects::separate_type_path(out, n)
    {
        let mut prepared = walk(out, &group, report).unwrap_or(group);
        // A retained vector part can still carry ID-seeded geometry for its writer.
        if !effects::needs_bake(&prepared) {
            effects::preserving_shared_mask_ids(|| effects::fresh_ids(out, &mut prepared, &mut Default::default()));
        }
        return Some(prepared);
    }
    if !imaged(n, which) {
        return Some(walk_members(out, n, report));
    }
    if let Some(prepared) = instance_images::prepared(out, n, report) {
        return Some(prepared);
    }
    let settled = with_taken_knockout(n, report.knocked_out);
    let n = &*settled;
    let below = goes_below(out, n, which);
    if !below
        && !takes_whole(out, n, which)
        && !mixed
        && let Some(g) = split_items(out, n)
    {
        note_split_losses(n, &g, report);
        let prepared = walk(out, &g, report);
        report.split_losses.remove(&g.id);
        // The faces of a 3D effect or Vector Bevel are not objects of one fill or stroke each.
        let faces = effects::has_solid(n) || effects::has_revolve(n) || effects::has_vector_bevel(n);
        if let Some(art) = &prepared
            && faces
            && (mixes_blends(n) || loses_inner_glow(n))
        {
            report.record_blend_loss(out, art);
        }
        return Some(prepared.unwrap_or(g));
    }
    let undecoded = vectorcraft_render::decode_failures();
    // An image that can't be made leaves the object as it is (the writer reports its effects).
    let mut v = n.clone();
    strip_raster(&mut v, false);
    let mut m = if below {
        let images = instance_images::shared(out, report, |out, report| below_images(out, n, report.stored, report.shadow_cache.as_mut()))?;
        report.record_lost(n, undecoded);
        if report.svg_previews.is_some() {
            report.record_svg_previews(out, &effect_source(n), &images);
        }
        for image in &images {
            report.record(out, n, image);
        }
        note_mixed_modes(out, n, &images, report);
        let mut m = walk(out, &v, report).unwrap_or(v);
        lay_below(out, &mut m, images, report.knocked_out);
        m
    } else {
        let make = |out: &mut Document, report: &mut FlattenReport| {
            raster_image_as(out, n, false, false, report.stored, None, Some(report)).map(|image| vec![image])
        };
        let image = instance_images::shared(out, report, make)?.pop()?;
        report.record_lost(n, undecoded);
        report.record(out, n, &image);
        // An image with a blend mode of its own keeps it ([`replace_with_image`]).
        v.blend = row_blend(n).filter(|_| image.blend == BlendMode::Normal).unwrap_or(v.blend);
        if report.split_losses.remove(&n.id).unwrap_or_else(|| image_loses_blend(n) || members_lose_blend(out, n)) {
            report.record_blend_loss(out, &image);
        }
        replace_with_hidden_members(out, v, image, report, walk)
    };
    walk_mask(out, &mut m, report);
    Some(m)
}

/// `n`, which gets no image of its own, with the raster effects of its members and of its opacity mask as
/// images. A live object whose members have some becomes the group of [`live_object_group`].
fn walk_members(out: &mut Document, n: &Node, report: &mut FlattenReport) -> Node {
    if let Some(group) = live_object_group(out, n, report) {
        return walk(out, &group, report).unwrap_or(group);
    }
    let mut m = n.clone();
    walk_mask(out, &mut m, report);
    if !is_container(&m) {
        return m;
    }
    // The clipping path of a clip group gives the region it clips to: an image in its place would
    // clip to the image's frame.
    let clip = n.clipping_path_index().zip(n.clipping_path().cloned());
    let members: Vec<Arc<Node>> = n.children_over_clipping_path().skip(usize::from(clip.is_some())).cloned().collect();
    // The images that staging did not make in the group of a live object count like those of other live objects.
    let counted = !report.reserved && report.live_groups.contains(&n.id);
    if counted && reserve_member_images(out, &members, report).is_none() {
        report.members_left.unmade.insert(n.id);
        return m;
    }
    let enclosing = (report.knocked_out, report.reshaping, report.reserved);
    (report.knocked_out, report.reshaping) = (n.knocks_out(report.knocked_out), report.reshaping || reshapes_members(n));
    report.reserved |= counted;
    let ch = report.in_members(|report| walk_all(out, &members, report));
    (report.knocked_out, report.reshaping, report.reserved) = enclosing;
    if let Some(mut ch) = ch
        && let Some(slot) = m.children_mut()
    {
        if let Some((at, clip)) = clip {
            ch.insert(at.min(ch.len()), clip);
        }
        *slot = ch;
    }
    m
}

/// Does `n` still reshape or combine its members, or have a fill or stroke that paints on their paths?
/// Baking separates a container's paint from its members when it evaluates the container. A
/// container that still has its own paint, such as one in a symbol, needs its members' paths.
fn reshapes_members(n: &Node) -> bool {
    effects::has_geometry(&n.appearance.effects)
        || effects::has_solid(n)
        || effects::has_revolve(n)
        || effects::has_vector_bevel(n)
        || effects::addons::halftone::has_halftone(n)
        || n.projection().is_some()
        || matches!(&n.kind, NodeKind::Repeat(r) if r.distorted())
        || (is_container(n) && (effects::has_pathfinder(n) || n.is_compound_shape() || n.appearance.items.iter().any(effects::paints)))
}

/// Does live object `n` stay live whatever its members hold: in the art of a symbol whose instances
/// recolor it or name its parts by their place, as a blend in a symbol or pattern whose number of steps
/// can depend on the size it is placed at, and with blends between spot colors that the caller keeps
/// ([`effects::keeps_spot_blends`])?
fn stays_live(d: &Document, n: &Node, report: &FlattenReport) -> bool {
    let spaced = matches!(&n.kind, NodeKind::Blend { spec, .. } if !matches!(spec.spacing, BlendSpacing::Steps(_)));
    report.keeps_parts || (report.defining && spaced) || effects::keeps_spot_blends(d, n)
}

/// The group of the objects that live object `n` draws ([`draws_members`]), with the effects and
/// attributes of `n`, when some of them have raster effects for an image: the writers draw a live object
/// without those effects. `None` when there are none, when the objects or their images exceed what is
/// left for the document ([`FlattenReport::live_left`], [`FlattenReport::live_raster`]) now or in staging
/// ([`FlattenReport::unstaged`]), when a live effect of `n` or around it still has to reshape it, and for
/// one that [`stays_live`].
fn live_object_group(out: &mut Document, n: &Node, report: &mut FlattenReport) -> Option<Node> {
    let which = report.which;
    // Live objects among the steps and copies of others can share the id 0. One that still holds a turned
    // image had no room in staging.
    let unstaged = if n.id == NodeId(0) { moves_live_images(n, Target::of(out, report)) } else { report.is_unstaged(n.id) };
    if !draws_members(n) || unstaged || !needs(&n.clone().with_mask(None), which) {
        return None;
    }
    if report.reshaping || reshapes_members(n) || stays_live(out, n, report) {
        return None;
    }
    // The steps of a blend can have groups with fills and strokes of their own.
    let group = drawn_live_group(out, n, report, true)?;
    // The images of the object's own opacity mask are made whether it stays live or not.
    let unmasked = group.clone().with_mask(None);
    if !needs(&unmasked, which) {
        return None;
    }
    let mut budget = report.live_raster;
    reserve_images(out, &unmasked, which, report.spot_plates.as_ref(), &mut budget)?;
    report.live_raster = budget;
    Some(in_place_of(out, n, report, group))
}

/// The group of the objects that live object `n` draws, with the effects of `n`, charged to
/// [`FlattenReport::live_left`]: `None` when they exceed it, with some of it used. With `paint`, the fills
/// and strokes of the groups in it are art among their members.
fn drawn_live_group(out: &Document, n: &Node, report: &mut FlattenReport, paint: bool) -> Option<Node> {
    // This bounds the copies and the members that make no images, too.
    let limit = report.live_left.min(2 * effects::MAX_IMAGE_DRAWS + 1);
    let mut left = limit;
    let group = vectorcraft_doc::symbol_overrides::with_source_inks(|| {
        let (mut group, _) = effects::expanded_live_group_charged(Some(out), n, &mut left)?;
        group.take_effects_as_group(n);
        (!paint || effects::paint_groups_charged(out, &mut group, &mut left)).then_some(group)
    });
    report.live_left -= limit - left;
    group
}

/// `group`, the objects that live object `n` draws, with what `n` has as an object ([`Node::stand_in_for`])
/// and its text wrap and knockout. The group of an object other than a blend is one element of a
/// knockout group around it.
fn in_place_of(out: &mut Document, n: &Node, report: &FlattenReport, mut group: Node) -> Node {
    group.stand_in_for(n);
    if group.extras().wrap != n.extras().wrap {
        group.extras_mut().wrap = n.extras().wrap;
    }
    if !matches!(n.kind, NodeKind::Blend { .. }) {
        group.knockout = Knockout::Off;
        return group;
    }
    let steps_knock_out = n.knockout.resolve(report.knocked_out) && vectorcraft_doc::blend::knockout_shows(&group);
    // A definition with no enclosing knockout keeps the setting for its instances to resolve.
    if n.knockout == Knockout::Neutral && (!report.defining || report.knocked_out) {
        group.knockout = if steps_knock_out { Knockout::On } else { Knockout::Off };
    }
    if steps_knock_out && group.appearance.effects.iter().any(|e| e.visible) {
        nest_knockout_members(out, &mut group, report.knocked_out);
    }
    group
}

/// Move the members of plain group or layer `m` into a group of their own when they knock each other out,
/// inside a group or page where that is `enclosing`: the effects of `m` draw around the composite of its
/// members, and the images of those effects are no elements of that knockout group. A layer keeps its
/// ruler guides and its clipping path. One whose clipping path paints is left as it is, since that paint
/// is an element of the same knockout group, and so is one with sublayers, which the writers look for
/// only in layers and in the clip groups directly in them.
fn nest_knockout_members(d: &mut Document, m: &mut Node, enclosing: bool) {
    fn holds_layer(n: &Node) -> bool {
        n.children().into_iter().flatten().any(|c| c.is_layer() || (matches!(c.kind, NodeKind::Group { clip: true, .. }) && holds_layer(c)))
    }
    if !m.knocks_out(enclosing) || matches!(m.kind, NodeKind::Group { clip: true, .. }) || (m.is_layer() && holds_layer(m)) {
        return;
    }
    let paints_clip = m.clipping_path().is_some_and(|clip| {
        let paint = clip.clip_paint();
        paint.background.is_some() || paint.fill.is_some() || paint.stroke.is_some()
    });
    if paints_clip {
        return;
    }
    let clip_at = m.clipping_path_index();
    let Some(children) = m.children_mut() else { return };
    let clip = clip_at.map(|at| children.remove(at));
    let guides = children.split_off(Node::guide_run_start(children));
    let mut members = Node::group(d.alloc_id(), std::mem::take(children));
    members.knockout = Knockout::On;
    children.extend(clip);
    children.push(Arc::new(members));
    children.extend(guides);
    m.knockout = Knockout::Off;
    m.drop_marks_of_other_kinds();
}

/// Take the images that [`walk`] makes in `members` from [`FlattenReport::live_raster`]
/// ([`reserve_images`]), or nothing when they do not fit.
fn reserve_member_images(out: &mut Document, members: &[Arc<Node>], report: &mut FlattenReport) -> Option<()> {
    let mut budget = report.live_raster;
    for member in members {
        reserve_images(out, member, report.which, report.spot_plates.as_ref(), &mut budget)?;
    }
    report.live_raster = budget;
    Some(())
}

/// Take the images that [`walk`] makes in `n` from `budget`, `None` when they do not fit, or when an
/// opacity mask in `n` has raster effects and effects that make copies of its art. `plates`: the
/// spot inks that print on plates of their own ([`FlattenReport::spot_plates`]). The live objects in `n`
/// take their own images ([`live_object_group`]).
fn reserve_images(d: &mut Document, n: &Node, which: Which, plates: Option<&BTreeSet<String>>, budget: &mut LiveRasterBudget) -> Option<()> {
    if !needs(n, which) {
        return Some(());
    }
    vectorcraft_doc::cancel::check().ok()?;
    if let Some(mask) = n.extras().mask.as_ref().filter(|m| which.writes_masks() && !m.disabled) {
        let art = mask.drawn_art();
        // The number of images is not known before the mask is baked ([`walk_baked`]).
        if needs(&art, which) && effects::holds_copying_effects(&art) {
            return None;
        }
        // No plate separates a mask ([`FlattenReport::in_mask`]).
        reserve_images(d, &art, which, Some(&BTreeSet::new()), budget)?;
    }
    if let Some(frame) = n.type_path_shape() {
        reserve_images(d, &frame, which, plates, budget)?;
    }
    if imaged(n, which) {
        if let Some(placed) = placed_symbol(d, n, budget.clips) {
            return reserve_images(d, &placed.with_mask(None), which, plates, budget);
        }
        let below = goes_below(d, n, which);
        if !below
            && !takes_whole(d, n, which)
            && !rows_mix(n, budget.mixing)
            && let Some(group) = split_items(d, n)
        {
            return reserve_images(d, &group.with_mask(None), which, plates, budget);
        }
        let modes = if below { modes_apart(d, &raster_fx(n)) } else { Vec::new() };
        if modes.is_empty() {
            let images = raster_images_for(d, n, (below, false), plates, budget.inks) as usize;
            budget.take(images, raster_pixels(d, n, below, false))?;
        } else {
            for mode in modes {
                let only = with_below_mode(n, mode);
                let images = raster_images_for(d, &only, (true, false), plates, budget.inks) as usize;
                budget.take(images, raster_pixels(d, &only, true, false))?;
            }
        }
        if !below {
            return Some(());
        }
    }
    if !is_container(n) {
        return Some(());
    }
    if let Some(clip) = n.clipping_path().filter(|c| clip_paint_needs(c, which)) {
        let paint = clip.clip_paint();
        for mut part in [paint.background, paint.fill, paint.stroke].into_iter().flatten() {
            part.set_clipping_path(false);
            reserve_images(d, &part, which, plates, budget)?;
        }
    }
    let members = n.children_over_clipping_path().skip(usize::from(n.clipping_path().is_some()));
    for c in members {
        reserve_images(d, c, which, plates, budget)?;
    }
    Some(())
}

/// Freeze a type clipping region before rasterizing its paint can turn the clip into an image rectangle.
fn separate_raster_type_clip(n: &Node, which: Which) -> Option<Node> {
    if !n.visible || matches!(n.kind, NodeKind::Layer { template: true, .. }) {
        return None;
    }
    let first = n.clipping_path()?;
    let rasterizes = match &first.kind {
        NodeKind::Group { .. } if first.clips_as_type() => {
            let paint = first.clip_paint_kept(true);
            [paint.background, paint.fill, paint.stroke].iter().flatten().any(|part| needs(part, which))
        }
        _ => {
            let frame = first.type_path_shape().is_some_and(|shape| needs(&shape, which));
            frame || first.visible && effects::has_type_row_raster(first) && imaged(first, which)
        }
    };
    rasterizes.then(|| effects::separate_type_clip(n)).flatten()
}

/// Clip group or clipping layer `n` with the region it clips to and what its clipping path paints
/// taken apart ([`effects::expand_clipping`]), when that paint becomes an image. `None` for a layer
/// with a Pathfinder effect, whose members the effect replaces.
fn separate_raster_clip(n: &Node, which: Which) -> Option<Node> {
    let clip = n.clipping_path().filter(|_| !effects::has_pathfinder(n))?;
    clip_paint_needs(clip, which).then(|| effects::expand_clipping(n)).flatten()
}

/// Does the fill or stroke of the clipping path meet `placed` when it paints on its own?
fn clip_paint_places(n: &Node, placed: impl FnMut(&Node) -> bool) -> bool {
    let Some(clip) = n.clipping_path().filter(|_| !effects::has_pathfinder(n)) else { return false };
    if !hidden::written(n) || !hidden::written(clip) || matches!(n.kind, NodeKind::Layer { template: true, .. }) {
        return false;
    }
    // Look for Rasterize before copying the clipping path's painted parts.
    let appearance = &clip.appearance;
    if !appearance.effects.iter().chain(appearance.items.iter().flat_map(|i| i.effects())).any(|e| e.visible && e.id == effects::RASTERIZE) {
        return false;
    }
    let paint = clip.clip_paint();
    [paint.fill.as_ref(), paint.stroke.as_ref()].into_iter().flatten().any(placed)
}

/// [`separate_raster_clip`] before geometry effects are baked: when a part that the clipping path
/// paints places a Rasterize image by its Transform effects, as the canvas draws that part. A part
/// of a path marked as a clipping path does so for the effects of the object only.
fn separate_staged_clip(out: &Document, n: &Node) -> Option<Node> {
    clip_paint_places(n, |part| {
        effects::placed_image_group(part).is_some()
            || effects::stroke::without_lobe_fallback(|| vectorcraft_render::rasterize_stage(out, part)).is_some()
    })
    .then(|| effects::expand_clipping(n))
    .flatten()
}

/// `nodes` with their raster effects as images, `None` when none has any.
fn walk_all(out: &mut Document, nodes: &[Arc<Node>], report: &mut FlattenReport) -> Option<Vec<Arc<Node>>> {
    nodes
        .iter()
        .any(|n| needs(n, report.which))
        .then(|| nodes.iter().map(|n| walk(out, n, report).map(Arc::new).unwrap_or_else(|| n.clone())).collect())
}

/// `n` as an image when its Rasterize image moves with the Transform effects after it, or as a
/// group of that image's placements when they copy it ([`vectorcraft_render::rasterize_stage`]):
/// the image is made of the art before those Transform effects and placed by them, as the canvas
/// draws it, which baking the geometry effects first would lose. Maps that flatten every placement
/// leave an empty group, as the canvas draws nothing. With shadows and outer glows after those
/// Transform effects, it is a group of that with them as its effects
/// ([`effects::placed_image_group`]), and with other raster effects there, one image. A blend, repeat or
/// Intertwine group that holds such objects is the group of the objects it draws
/// ([`live_images_group`]). Inside groups, layers and opacity masks, the members are looked at the same
/// way, after the effects, fills and strokes of the group or layer itself ([`drawn_before_images`]), which
/// stay live in a symbol and in what draws nothing ([`FlattenReport::groups_live`]). A symbol instance or live
/// object whose own effects reshape its art shows the live art of the symbols in it to them
/// ([`StagedSymbols::reshapes_own_art`]). The color adjustments
/// of a group, layer or symbol instance recolor what is in it before the images are made
/// ([`placed_instance`] for an instance), so that the white behind an image stays white, as on the
/// canvas. Inline graphics of type get symbols of their own for such art ([`inline::staged_graphics`]). In the
/// art of a symbol whose instances change its parts or recolor it, adjusted and live objects stay as they
/// are ([`FlattenReport::keeps_parts`]). `None` when nothing in `n` changes; template layers and the hidden
/// objects that the file leaves out stay as they are.
fn staged(out: &mut Document, n: &Node, report: &mut FlattenReport) -> Option<Node> {
    staged_with_own_effects(out, n, report, true)
}

/// When `stage_own` is false, stage the contents of recolored art without revisiting its own image
/// placement. The remaining effects still count for knockout and geometry baking.
fn staged_with_own_effects(out: &mut Document, n: &Node, report: &mut FlattenReport, stage_own: bool) -> Option<Node> {
    // A canceled export leaves the rest of the document as it is: the caller drops the result.
    if vectorcraft_doc::cancel::is_cancelled() {
        return None;
    }
    let checkpoint = report.checkpoint();
    let live = report.groups_live;
    report.groups_live |= n.opacity <= 0.0;
    let mut result = hidden::prepared(out, n, |out, n| staged_inner(out, n, report, stage_own));
    report.groups_live = live;
    // Keep the replacement as one element when the enclosing group knocks out its members.
    if report.knocked_out
        && !n.passes_knockout_through()
        && let Some(group) = result.as_mut().filter(|group| group.passes_knockout_through())
    {
        group.knockout = Knockout::Off;
    }
    report.attribute_since(checkpoint, n);
    result
}

fn has_own_adjustment(n: &Node) -> bool {
    n.appearance.effects.iter().any(|e| e.visible && effects::is_adjustment(&e.id))
}

/// Type `n` whose painted frame has raster effects, as the group of the frame and the characters that staging makes
/// of it. `None` for a frame that draws nothing, which stays with its text, whose image keeps its place. Also `None`
/// for one that the white behind the images of the characters would cover: [`walk_inner`] lays one image below both.
fn frame_apart(doc: &Document, n: &Node, which: Which) -> Option<Node> {
    let frame = n.type_path_shape()?;
    let apart = effects::type_path_draws(&frame) && needs(&frame, which) && !exports_with_frame(doc, n, which);
    if apart { effects::separate_type_path(doc, n) } else { None }
}

fn staged_inner(out: &mut Document, n: &Node, report: &mut FlattenReport, stage_own: bool) -> Option<Node> {
    let separate = |n: &Node| separate_raster_type_clip(n, report.which).or_else(|| separate_staged_clip(out, n));
    if let Some(mut group) = hidden::separated(n, separate) {
        effects::keep_knockout_element(n, report.knocked_out, &mut group);
        let mut prepared = staged_with_own_effects(out, &group, report, stage_own).unwrap_or(group);
        // Ordinary geometry may still be pending here, including ID-seeded effects.
        if !effects::needs_bake(&prepared) {
            effects::preserving_shared_mask_ids(|| effects::fresh_ids(out, &mut prepared, &mut Default::default()));
        }
        return Some(prepared);
    }
    // The instances of a symbol name the members of its groups, which then stay where they are ([`placed_instance`]).
    if n.visible && !(report.keeps_parts && is_container(n)) && staged_whole(n, Target::of(out, report)) {
        let settled = with_taken_knockout(n, report.knocked_out);
        let mut v = Node::clone(&settled);
        strip_raster(&mut v, false);
        let made = staged_image(out, &settled, v, report);
        // Without an image of the group, its members still get those that move.
        if made.is_some() || !is_container(n) {
            return made;
        }
    }
    if n.visible
        && let Some(group) = frame_apart(out, n, report.which)
    {
        let mut prepared = staged_with_own_effects(out, &group, report, stage_own).unwrap_or(group);
        // Ordinary geometry may still be pending here, including ID-seeded effects.
        if !effects::needs_bake(&prepared) {
            effects::preserving_shared_mask_ids(|| effects::fresh_ids(out, &mut prepared, &mut Default::default()));
        }
        return Some(prepared);
    }
    if !n.visible || matches!(n.kind, NodeKind::Layer { template: true, .. }) {
        return None;
    }
    let outlined = builds_from_outlines(n, &report.symbols, Target::of(out, report));
    if let Some(prepared) = staged_before_own_image(out, n, report, stage_own, outlined) {
        return Some(prepared);
    }
    if stage_own && let Some(group) = effects::placed_image_group(n) {
        // Shadows and outer glows stay effects of the group, around the images in it.
        if below_only(&group) {
            let outer = std::mem::replace(&mut report.alone, only_image(out, n, &group));
            let images = staged(out, &group, report);
            report.alone = outer;
            let mut images = images?;
            separate_ids(out, &mut images);
            return Some(images);
        }
        // What changes the art of the group, such as a blur, changes all its images together.
        let mut v = n.clone();
        strip_raster(&mut v, false);
        if effects::stroke::without_lobe_fallback(|| vectorcraft_render::painted_bounds(out, n)).is_none() {
            return Some(without_art(v));
        }
        return staged_image(out, n, v, report);
    }
    if stage_own && let Some((_, maps)) = effects::stroke::without_lobe_fallback(|| vectorcraft_render::rasterize_stage(out, n)) {
        let mut v = n.clone();
        strip_raster(&mut v, false);
        if !maps.iter().any(|m| places(*m)) {
            return Some(without_art(v));
        }
        return staged_image(out, n, v, report);
    }
    if outlined || report.symbols.reshapes_own_art(n) || bakes_reshaped_members(n, &report.symbols, Target::of(out, report)) {
        // The symbols of instances in `n` show their live art to its effects.
        let mut m = n.clone();
        let named = report.symbols.show_live_art(&mut m);
        return (staged_masks(out, &mut m, report) || named).then_some(m);
    }
    if let Some(group) = staged_live_group(out, n, report, stage_own) {
        return Some(group);
    }
    // Only a live object past the limits still holds images that move here.
    let past_limits = !report.groups_live && moves_live_images(n, Target::of(out, report)) && !stays_live(out, n, report);
    let drawn = if past_limits {
        let mut plain = n.clone();
        strip_member_images(&mut plain, report.which);
        report.members_left.stripped.insert(n.id);
        Some(plain)
    } else {
        drawn_before_images(out, n, report)
    };
    let evaluated = drawn.is_some();
    let nested = evaluated && report.symbols.reshapes_nested(n);
    let mut m = drawn.unwrap_or_else(|| n.clone());
    let changed = staged_for(n, nested, report, |report| {
        let mask = staged_mask(out, &mut m, report);
        let members = is_container(&m) && staged_members(out, &mut m, report);
        let graphics = inline::staged_graphics(out, &mut m, report);
        mask || members || graphics
    });
    (evaluated || changed).then_some(m)
}

/// Run `make` on the art that group or layer `n` draws. With `nested`, it holds the art of symbols that the
/// members of `n` show, whose objects keep their ids: the reductions of their images note `n`, as those in the
/// art of an instance note the instance ([`FlattenReport::in_instance`]).
fn staged_for<T>(n: &Node, nested: bool, report: &mut FlattenReport, make: impl FnOnce(&mut FlattenReport) -> T) -> T {
    if nested { report.in_instance(n.id, make) } else { make(report) }
}

/// The part of [`staged_inner`] that comes before the image of `n` itself: its crop marks apart from it
/// ([`marks_apart`]), and an instance placed or art recolored before the images in it are made. `None` for
/// any other object, and with `outlined`, [`builds_from_outlines`] of `n`, whose color adjustments the bake
/// applies.
fn staged_before_own_image(out: &mut Document, n: &Node, report: &mut FlattenReport, stage_own: bool, outlined: bool) -> Option<Node> {
    let own_image = stage_own && (effects::placed_image_group(n).is_some() || effects::rasterize_stage(n).is_some());
    if outlined {
        return None;
    }
    if !own_image && let Some(marked) = marks_apart(out, n, report) {
        return Some(staged(out, &marked, report).unwrap_or(marked));
    }
    if is_container(n) && effects::has_adjustment(n) && !report.keeps_parts {
        // The adjustments recolor the art that the effects of `n` make of the symbols its members show.
        let nested = !own_image && report.symbols.reshapes_nested(n);
        let drawn = if nested { drawn_before_images(out, n, report) } else { None };
        report.refused_group = (nested && drawn.is_none()).then_some(n.id);
        if (drawn.is_some() || holds_stage(n, Target::of(out, report)))
            && let Some(recolored) = effects::adjust_in_document(out, drawn.as_ref().unwrap_or(n), None).or(drawn)
        {
            let stage_own = stage_own && !has_own_adjustment(n);
            let made = staged_for(n, nested, report, |report| staged_with_own_effects(out, &recolored, report, stage_own));
            return Some(made.unwrap_or(recolored));
        }
    }
    placed_instance(out, n, report)
}

/// Does group, layer, live object or symbol instance `n` hold an image that moves ([`holds_moved_members`])
/// and draw it through art of another kind, which is made of the outlines of its members: with a 3D effect
/// that takes them ([`effects::takes_three_d_art`]), Vector Bevel or Vector Halftone? An image in place of a
/// member has no outline, so the members stay live, and so does the art of the symbols they show
/// ([`StagedSymbols::show_live_art`]). Vector Bevel makes no facets of an instance
/// ([`effects::vector_bevel_art`]), which draws the images of its symbol.
fn builds_from_outlines(n: &Node, symbols: &StagedSymbols, to: Target) -> bool {
    let solid = effects::has_solid(n) || effects::has_revolve(n);
    let halftone = effects::addons::halftone::has_halftone(n);
    ((solid || halftone) && holds_moved_members(n, symbols, to) && (halftone || effects::takes_three_d_art(Some(to.doc), n)))
        || (effects::has_vector_bevel(n) && holds_moved_members(n, &StagedSymbols::default(), to))
}

/// Does a member of group, layer or live object `n`, or the art of symbol instance `n`, hold an image that
/// moves ([`holds_stage`]), also through the instances in it?
fn holds_moved_members(n: &Node, symbols: &StagedSymbols, to: Target) -> bool {
    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
        return symbols.moves(symbol);
    }
    (is_container(n) || vectorcraft_doc::live::is_live(n)) && n.children().is_some_and(|ch| ch.iter().any(|c| symbols.holds(c, to)))
}

/// Object `n` that holds an image that moves, as the group of it and its crop marks
/// ([`effects::crop_marks_art`]): the canvas draws the marks around the object's own box, not around the
/// images in it. `None` without such marks, and where the effects of groups stay live.
fn marks_apart(d: &Document, n: &Node, report: &FlattenReport) -> Option<Node> {
    let moved = || holds_moved_members(n, &report.symbols, Target::of(d, report));
    if report.groups_live || report.keeps_parts || !effects::has_outer_crop_marks(n) || !moved() {
        return None;
    }
    let mut marked = effects::crop_marks_art(Some(d), n)?;
    // The group holds the slice options that describe its link.
    if let Some(slice) = n.slice_for_art()
        && let Some(object) = marked.children_mut().and_then(|children| children.first_mut())
    {
        Arc::make_mut(object).extras_mut().slice = None;
        marked.extras_mut().slice = Some(slice);
    }
    Some(marked)
}

/// [`staged_mask`] for `n` and, in a group or layer, for the visible members at any depth, which stay as
/// they are otherwise; `true` when one changed.
fn staged_masks(out: &mut Document, n: &mut Node, report: &mut FlattenReport) -> bool {
    fn holds_mask(n: &Node, symbols: &StagedSymbols, to: Target) -> bool {
        n.visible
            && (n.extras().mask.as_ref().is_some_and(|m| !m.disabled && symbols.holds(&m.art, to))
                || is_container(n) && n.children().is_some_and(|ch| ch.iter().any(|c| holds_mask(c, symbols, to))))
    }
    let mut changed = staged_mask(out, n, report);
    if is_container(n) {
        for c in n.children_mut().into_iter().flatten() {
            if holds_mask(c, &report.symbols, Target::of(out, report)) {
                changed |= staged_masks(out, Arc::make_mut(c), report);
            }
        }
    }
    changed
}

/// Apply [`staged`] to the members of group or layer `n` and return `true` when one changes.
/// The clipping path of a clip group defines the clip region, so stage only its opacity mask and the
/// inline graphics of type that also paints there, and only when the file holds the clipping path.
fn staged_members(out: &mut Document, n: &mut Node, report: &mut FlattenReport) -> bool {
    let clip_at = n.clipping_path_index();
    let clipped: Vec<Arc<Node>> = n.children_over_clipping_path().skip(usize::from(clip_at.is_some())).cloned().collect();
    let enclosing = (report.knocked_out, report.reshaping);
    let around = (n.knocks_out(report.knocked_out), report.reshaping || (report.groups_live && reshapes_outlines(n)));
    let Some(members) = n.children_mut() else { return false };
    (report.knocked_out, report.reshaping) = around;
    let mut changed = false;
    if let Some(clip) = clip_at.and_then(|at| members.get_mut(at)).filter(|c| hidden::written(c)) {
        if clip.extras().mask.is_some() {
            changed = staged_mask(out, Arc::make_mut(clip), report);
        }
        if report.symbols.shows_moving_inline(clip) && clip.paints_as_clip() {
            changed |= inline::staged_clip_graphics(out, Arc::make_mut(clip), report);
        }
    }
    if let Some(mut ch) = staged_all(out, &clipped, report) {
        if let Some((at, clip)) = clip_at.and_then(|at| Some((at, members.get(at)?.clone()))) {
            ch.insert(at.min(ch.len()), clip);
        }
        *members = ch;
        changed = true;
    }
    (report.knocked_out, report.reshaping) = enclosing;
    changed
}

/// Does group or layer `n` reshape or combine the outlines of its members, or paint on them? An image in
/// place of a live object would give such an effect, fill or stroke the image's frame. A Transform effect
/// moves an image as it moves the outlines.
fn reshapes_outlines(n: &Node) -> bool {
    n.appearance.effects.iter().any(|e| e.visible && effects::is_geometry(&e.id) && e.id != "distort.transform")
        || effects::has_pathfinder(n)
        || n.appearance.items.iter().any(effects::paints)
}

/// Group or layer `n` with its own geometry and Pathfinder effects, fills and strokes evaluated as the
/// canvas draws them ([`effects::drawn_container_before_raster`]), when it holds a Rasterize image that
/// Transform effects move ([`holds_shown_stage`]): those effects reshape the path that the image is made of, and
/// those fills and strokes paint its shape, which the image alone would lose. Also when a symbol that its members
/// show holds the image and those effects reshape it ([`StagedSymbols::reshapes_nested`]). That art takes the
/// place of the instance, so its images count here ([`reserve_added_images`]). When they do not fit, record
/// the fallback. A group with a Pathfinder effect stays live so the bake applies its effects to the
/// finished images. Otherwise, evaluate only if a member holds a shown stage of its own, keeping the
/// moving symbol instances in place. `None` where the effects of groups stay live or there is no art to evaluate.
fn drawn_before_images(d: &Document, n: &Node, report: &mut FlattenReport) -> Option<Node> {
    if report.refused_group.take() == Some(n.id) || report.groups_live || !effects::draws_members(n) {
        return None;
    }
    let nested = report.symbols.reshapes_nested(n);
    let to = Target::of(d, report);
    let direct = || n.children().is_some_and(|ch| ch.iter().any(|c| holds_shown_stage(c, to)));
    if !nested && !direct() {
        return None;
    }
    let drawn = effects::drawn_container_before_raster(d, n)?;
    if nested && reserve_added_images(d, n, &drawn, report).is_none() {
        report.record_staging_fallback(n);
        // Only instances can stay in place, not the inline graphics of type.
        if effects::has_pathfinder(n) || !direct() || report.symbols.shows_moving_inline(n) {
            return None;
        }
        drop(drawn);
        return report.symbols.drawn_with_instances(d, n);
    }
    Some(drawn)
}

/// Take the images that `drawn` makes besides those of `n`, the group it is made of, from the staging budget.
/// Those of `n` itself count where they already do: in the art of a symbol, blend, repeat or Intertwine group.
fn reserve_added_images(d: &Document, n: &Node, drawn: &Node, report: &mut FlattenReport) -> Option<()> {
    let before = report.live_raster;
    let all = LiveRasterBudget { images: usize::MAX, pixels: u64::MAX, placements: usize::MAX, ..before };
    let mut left = all;
    reserve_stage_images(d, n, 1, report.spot_plates.as_ref(), &mut left)?;
    let mut budget = LiveRasterBudget {
        images: before.images.saturating_add(all.images - left.images),
        pixels: before.pixels.saturating_add(all.pixels - left.pixels),
        placements: before.placements.saturating_add(all.placements - left.placements),
        ..before
    };
    reserve_stage_images(d, drawn, 1, report.spot_plates.as_ref(), &mut budget)?;
    report.live_raster = LiveRasterBudget {
        images: budget.images.min(before.images),
        pixels: budget.pixels.min(before.pixels),
        placements: budget.placements.min(before.placements),
        ..before
    };
    Some(())
}

/// Symbol instance `n` as the group of the art that the canvas draws for it, when that art holds an image
/// that moves ([`holds_stage`]) and the symbol cannot hold the image for `n`: `n` has a color adjustment,
/// which recolors the art here, staging leaves groups or changed parts live in the symbol
/// ([`StagedSymbols::placed_apart`]), or `n` changes type that is one image with its frame there
/// ([`StagedSymbols::changes_framed_type`]). When the staging budget has room, [`staged`] makes the images.
/// Otherwise the bake makes those of a recolored instance from its moved art, and any other instance shows the
/// images in its symbol. `None` for that instance and any other object, for an instance whose placement exceeds
/// the remaining work, for one with raster effects on a clipping path in it, and inside the art of its own
/// symbol or of [`MAX_DEPTH`] placed instances.
fn placed_instance(out: &mut Document, n: &Node, report: &mut FlattenReport) -> Option<Node> {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return None };
    let adjusted = effects::has_adjustment(n);
    let apart = report.symbols.placed_apart(symbol, report.groups_live) || report.symbols.changes_framed_type(n, symbol);
    if report.keeps_parts || !(adjusted || apart) || !effects::keeps_canvas_type(n) {
        return None;
    }
    if report.placed_symbols.len() >= MAX_DEPTH || report.placed_symbols.contains(symbol) {
        return None;
    }
    let source = out.symbols.iter().find(|s| s.name == *symbol)?.art.clone();
    let to = Target::of(out, report);
    if !(apart || holds_stage(&source, to)) || holds_raster_clip(&source, to) {
        return None;
    }
    let mut art = placed_instance_art(out, &source, n, report)?;
    let mut budget = report.live_raster;
    let reserved = reserve_stage_images(out, &art, 1, report.spot_plates.as_ref(), &mut budget).is_some();
    if adjusted {
        art = effects::adjust_in_document(out, &art, None)?;
    }
    if !reserved {
        report.record_staging_fallback(n);
        if !adjusted {
            return None;
        }
        if !report.groups_live {
            strip_live_images(out, &mut art, report);
        }
        return Some(art);
    }
    report.live_raster = budget;

    report.placed_symbols.push(symbol.clone());
    let made = report.in_instance(n.id, |report| staged_with_own_effects(out, &art, report, !has_own_adjustment(n)));
    report.placed_symbols.pop();
    Some(made.unwrap_or(art))
}

/// The group of the art `source` of its symbol that the canvas draws for instance `n`
/// ([`effects::instance_as_drawn`]), charged to the remaining work. `None` when it does not fit, which is
/// recorded for the warning, and when `n` draws no art.
fn placed_instance_art(d: &Document, source: &Node, n: &Node, report: &mut FlattenReport) -> Option<Node> {
    let to = Target::of(d, report);
    let limit = report.live_left.min(2 * effects::MAX_IMAGE_DRAWS + 1);
    let mut left = limit;
    let placed = vectorcraft_doc::live::with_placement_work(&mut left, || {
        // The placement hook reserves only the growth from slicing the source.
        if !vectorcraft_doc::live::reserve_placement_work(|| source.count_with_masks() + 1) {
            return (None, 0);
        }
        let mut shown = vectorcraft_render::instance_art(source, n);
        // As outlines, the fills and strokes of such type would be objects beside the characters and the frame.
        symbols::mark_framed_type(&mut shown, to);
        let art = effects::instance_as_drawn(Some(d), n, Some(&shown));
        let used = art.as_ref().map_or(0, Node::count_with_masks);
        (art, used)
    });
    report.live_left -= limit - left;
    let Some((art, _)) = placed else {
        report.record_staging_fallback(n);
        return None;
    };
    art
}

/// Does live object `n` draw its members' own images, as a group does ([`draws_member_images`]), and hold
/// one that the Transform effects after a Rasterize effect move ([`holds_stage`])?
fn moves_live_images(n: &Node, to: Target) -> bool {
    draws_member_images(n, to) && n.children().is_some_and(|ch| ch.iter().any(|c| holds_stage(c, to)))
}

/// Does live object `n` draw its members' own images, as a group does ([`effects::keeps_canvas_type`])?
/// Not when a clipping path in it has raster effects ([`holds_raster_clip`]).
fn draws_member_images(n: &Node, to: Target) -> bool {
    vectorcraft_doc::live::is_live(n) && effects::keeps_canvas_type(n) && !holds_raster_clip(n, to)
}

/// Does live object `n` hold objects that reshape images in the symbols they show
/// ([`StagedSymbols::reshapes_inside`]), while the bake makes one object of its art
/// ([`draws_member_images`])? Those objects then need the live art of the symbols.
fn bakes_reshaped_members(n: &Node, symbols: &StagedSymbols, to: Target) -> bool {
    vectorcraft_doc::live::is_live(n) && symbols.reshapes_inside(n, to) && !draws_member_images(n, to)
}

/// Does `n` or anything inside it clip by art with raster effects? Images in a clipping path would
/// contribute their boxes instead of the live outlines.
fn holds_raster_clip(n: &Node, to: Target) -> bool {
    fn has_raster(n: &Node, to: Target) -> bool {
        !raster_fx(n).is_empty() || holds_stage(n, to) || n.children().is_some_and(|ch| ch.iter().any(|c| has_raster(c, to)))
    }
    n.clipping_path().is_some_and(|clip| has_raster(clip, to)) || n.children().is_some_and(|ch| ch.iter().any(|c| holds_raster_clip(c, to)))
}

/// [`live_images_group`] of `n` with [`staged_with_own_effects`] applied. When only the symbols that its
/// members show hold images that move, and one of its objects does not get its images, record the fallback
/// for `n` and return `None`: `n` stays as it is, so that all its copies look the same. The images and places
/// that its other objects took are free again. Their pixels stay taken, which limits the drawing in one export.
fn staged_live_group(out: &mut Document, n: &Node, report: &mut FlattenReport, stage_own: bool) -> Option<Node> {
    let LiveRasterBudget { images, placements, .. } = report.live_raster;
    let graphics = report.symbols.graphics.checkpoint();
    let (group, stage_group_own) = live_images_group(out, n, report)?;
    let before = report.checkpoint();
    let made = staged_with_own_effects(out, &group, report, stage_own && stage_group_own).unwrap_or(group);
    if !moves_live_images(n, Target::of(out, report)) && report.checkpoint().2 > before.2 {
        report.forget_since(before);
        inline::forget_graphics_since(graphics, out, report);
        report.record_staging_fallback(n);
        (report.live_raster.images, report.live_raster.placements) = (images, placements);
        return None;
    }
    Some(made)
}

/// Remove the raster effects of the members of live object `n`, at any depth, that `which` turns into
/// images, those of their painted type frames and opacity masks included. The bake writes `n` as the
/// objects it draws, and each copy of a member would get an image of its own past the export's limits.
fn strip_member_images(n: &mut Node, which: Which) {
    fn strip(n: &mut Node, which: Which) {
        if let Some(mut frame) = n.type_path_shape().filter(|frame| imaged(frame, which)) {
            strip_raster(&mut frame, false);
            if let NodeKind::Text(t) = &mut n.kind {
                t.type_path_paint = Some(Box::new((*frame.appearance).clone()));
            }
        }
        if imaged(n, which) {
            strip_raster(n, false);
        }
        if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()).filter(|m| !m.disabled) {
            strip(Arc::make_mut(&mut mask.art), which);
        }
        strip_member_images(n, which);
    }
    for c in n.children_mut().into_iter().flatten() {
        strip(Arc::make_mut(c), which);
    }
}

/// [`strip_member_images`] for each live object in `n` that [`moves_live_images`] finds. `report` lists
/// them ([`report::MembersLeft::stripped`]).
fn strip_live_images(d: &Document, n: &mut Node, report: &mut FlattenReport) {
    if moves_live_images(n, Target::of(d, report)) {
        strip_member_images(n, report.which);
        report.members_left.stripped.insert(n.id);
    } else if is_container(n) {
        for c in n.children_mut().into_iter().flatten() {
            strip_live_images(d, Arc::make_mut(c), report);
        }
    }
}

/// The group of the objects that `n` draws, with the effects and attributes of `n`, for a live object
/// whose members' images move ([`moves_live_images`]), or which holds objects that reshape such images in the
/// symbols they show ([`StagedSymbols::reshapes_inside`]) where the effects of groups do not stay live: each
/// of those objects then gets its image as one in a group does. The color adjustments of `n` recolor the
/// objects in the group. A repeat or an Intertwine group stays one element of a knockout group around it.
/// `None` for any other object, and when expansion or the members' images exceed the export's remaining
/// work: [`staged`] then leaves the images of the members themselves out ([`strip_member_images`]). `None`,
/// too, for one that [`stays_live`], and in a group whose live effects still have to reshape the outlines of
/// `n` ([`FlattenReport::reshaping`]): the members keep their effects. The flag tells the caller whether to
/// stage the group's own effects.
fn live_images_group(out: &mut Document, n: &Node, report: &mut FlattenReport) -> Option<(Node, bool)> {
    let to = Target::of(out, report);
    let reshaped = || !report.groups_live && draws_member_images(n, to) && report.symbols.reshapes_inside(n, to);
    if report.reshaping || !(moves_live_images(n, to) || reshaped()) || stays_live(out, n, report) {
        return None;
    }
    // At 0% opacity it paints nothing and, outside knockout groups, hides nothing: its images would take the
    // work that those of visible objects need. The art of a symbol can be drawn in a knockout group.
    if n.opacity <= 0.0 && !report.knocked_out && !report.defining && moves_live_images(n, to) {
        let mut clear = n.clone();
        strip_member_images(&mut clear, report.which);
        return Some((clear, true));
    }
    let Some(mut group) = reserve_live_images_group(out, n, report) else {
        report.record_staging_fallback(n);
        return None;
    };
    let stage_own = if effects::has_adjustment(&group)
        && let Some(recolored) = effects::adjust_in_document(out, &group, None)
    {
        let stage_own = !has_own_adjustment(&group);
        group = recolored;
        stage_own
    } else {
        true
    };
    let group = in_place_of(out, n, report, group);
    report.live_groups.insert(group.id);
    Some((group, stage_own))
}

fn reserve_live_images_group(out: &Document, n: &Node, report: &mut FlattenReport) -> Option<Node> {
    if report.live_raster.images == 0 || report.live_raster.pixels == 0 {
        return None;
    }
    // A translated grid uses the same image sizes in each cell. Check one cell before making copies, unless
    // the images are made of recolored art, which can have other spot inks.
    if let NodeKind::Repeat(r) = &n.kind
        && !effects::has_adjustment(n)
        && matches!(&r.kind, vectorcraft_doc::RepeatKind::Grid { flip_rows: false, flip_cols: false, .. })
    {
        let copies = r.instances(Some(out));
        let mut budget = report.live_raster;
        for source in r.repeated() {
            reserve_stage_images(out, source, copies, report.spot_plates.as_ref(), &mut budget)?;
        }
    }
    // Baking paints the fills and strokes of the groups in it.
    let group = drawn_live_group(out, n, report, false)?;
    let mut budget = report.live_raster;
    reserve_stage_images(out, &group, 1, report.spot_plates.as_ref(), &mut budget)?;
    report.live_raster = budget;
    Some(group)
}

/// Estimate the images that staging makes in this subtree, those of opacity masks only when the file has
/// masks ([`staged_mask`]). Nested live objects reserve their own work.
fn reserve_stage_images(
    out: &Document,
    n: &Node,
    copies: usize,
    spot_plates: Option<&BTreeSet<String>>,
    budget: &mut LiveRasterBudget,
) -> Option<()> {
    if copies == 0 || !hidden::written(n) || matches!(n.kind, NodeKind::Layer { template: true, .. }) {
        return Some(());
    }
    vectorcraft_doc::cancel::check().ok()?;
    let to = Target { doc: out, which: budget.which, mixing: budget.mixing };
    // Recoloring can add spot plates to the images that staging makes.
    let recolored = if is_container(n) && effects::has_adjustment(n) && holds_stage(n, to) {
        let swatches = |name: &str| effects::addons::duotone::swatch_kind(out, name);
        effects::adjust(n, &[], &swatches, &mut |_, _, _| None, &|key| out.images.contains_key(key))
    } else {
        None
    };
    let stage_own = recolored.is_none() || !has_own_adjustment(n);
    let n = recolored.as_ref().unwrap_or(n);
    let whole = staged_whole(n, to);
    if !whole && let Some(group) = frame_apart(out, n, budget.which) {
        return reserve_stage_images(out, &group, copies, spot_plates, budget);
    }
    if let Some(mask) = n.extras().mask.as_ref().filter(|m| budget.masks && !m.disabled) {
        reserve_stage_images(out, &mask.drawn_art(), copies, Some(&BTreeSet::new()), budget)?;
    }
    let placed = (stage_own && !whole).then(|| effects::placed_image_group(n)).flatten();
    if let Some(group) = placed.as_ref().filter(|g| below_only(g)) {
        return reserve_stage_members(out, group, copies, spot_plates, budget);
    }
    if whole || placed.is_some() || (stage_own && effects::rasterize_stage(n).is_some()) {
        // Each painted stage makes at least one placement and one image.
        if copies > budget.images.min(budget.placements) {
            return None;
        }
        let (images, masked, pixels, maps) = stage_raster_work(out, n, spot_plates);
        let images = copies.checked_mul(images as usize)?;
        budget.placements = budget.placements.checked_sub(images.checked_mul(maps)?)?;
        // An opacity mask is an image of the same size, placed with the image it masks.
        let images = images.checked_add(if masked && budget.inks { copies } else { 0 })?;
        budget.take(images, pixels)?;
    } else if is_container(n) && !builds_from_outlines(n, &StagedSymbols::default(), to) {
        // Instances in `n` reserve their own work, so the symbols do not matter here. Each copy that the
        // Transform effects of `n` make holds images of its own ([`drawn_before_images`]).
        let drawn = if effects::draws_members(n) { effects::geometry_copies(&n.appearance.effects) } else { 1 };
        reserve_stage_members(out, n, copies.checked_mul(drawn)?, spot_plates, budget)?;
    }
    Some(())
}

fn reserve_stage_members(
    out: &Document,
    n: &Node,
    copies: usize,
    spot_plates: Option<&BTreeSet<String>>,
    budget: &mut LiveRasterBudget,
) -> Option<()> {
    // Only the opacity mask of a clipping path is staged ([`staged_members`]).
    let clip = n.clipping_path().filter(|c| budget.masks && hidden::written(c));
    if let Some(mask) = clip.and_then(|c| c.extras().mask.as_ref()).filter(|m| !m.disabled) {
        reserve_stage_images(out, &mask.drawn_art(), copies, Some(&BTreeSet::new()), budget)?;
    }
    n.children_over_clipping_path()
        .skip(usize::from(n.clipping_path().is_some()))
        .try_for_each(|child| reserve_stage_images(out, child, copies, spot_plates, budget))
}

/// The image count, whether an image of ink amounts can need an opacity mask besides
/// ([`raster_images`]), pixels per image including earlier stages, and placements per image.
fn stage_raster_work(out: &Document, n: &Node, spot_plates: Option<&BTreeSet<String>>) -> (u32, bool, u64, usize) {
    const MAX_NESTED_STAGES: usize = 8;
    let images =
        |art: &Node, masked: bool, pixels: u64| spots::Spots::for_plates(out, art, spot_plates).map_or((1, masked), |s| (s.images(|| pixels), false));
    if let Some((mut art, r, maps)) = rasterize_effect_art(out, n)
        && let Some(pixels) = rasterize_pixels(out, &mut art, r)
    {
        let (count, masked) = if r.color_model == RasterColorModel::Document {
            images(&art, out.color_mode == ColorMode::Cmyk && !r.white, pixels)
        } else {
            (1, false)
        };
        return (count, masked, pixels.saturating_add(nested_stage_pixels(out, &art, MAX_NESTED_STAGES)), maps.as_ref().map_or(1, Vec::len));
    }
    let art = effect_art(out, n, false, false);
    let pixels = effect_pixels(out, &art, image_scale(out, n));
    let (count, masked) = images(&art, inks::can_need_mask(out), pixels);
    // The fallback draws the outermost placed stage as well as the images nested in it.
    (count, masked, pixels.saturating_add(nested_stage_pixels(out, &art, MAX_NESTED_STAGES + 1)), 1)
}

/// Estimate each placed image on its own pixel grid before its Transform effects place it, those in a symbol
/// instance at its size and those in a blend, repeat or Intertwine group once for each object it draws.
/// A traversal that exceeds a work limit or revisits a symbol on the same branch exceeds the pixel budget.
fn nested_stage_pixels(out: &Document, art: &Node, left: usize) -> u64 {
    // `copies` is how many objects placing symbols and expanding live objects may still make. It counts
    // those that the visit leaves out too, such as those in a hidden group.
    fn visit(out: &Document, art: &Node, left: usize, depth: usize, visits: &mut usize, copies: &mut usize, symbols: &mut Vec<usize>) -> Option<u64> {
        *visits = visits.checked_sub(1)?;
        if !art.visible || matches!(art.kind, NodeKind::Layer { template: true, .. }) {
            return Some(0);
        }
        let depth = depth.checked_sub(1)?;
        let earlier = left.checked_sub(1)?;
        let mut pixels = 0u64;
        if let Some(mask) = art.extras().mask.as_ref().filter(|m| !m.disabled) {
            pixels = visit(out, &mask.drawn_art(), left, depth, visits, copies, symbols)?;
        }
        let group = effects::placed_image_group(art);
        if group.is_none()
            && let Some((stage, _)) = vectorcraft_render::rasterize_stage(out, art).filter(|(_, maps)| maps.iter().any(|m| places(*m)))
            && let Some(at) = stage.appearance.effects.iter().rposition(|e| e.visible && e.id == effects::RASTERIZE)
            && let [RasterFx::Rasterize(r)] = effects::raster_effects_of(&stage.appearance.effects[at..=at], stage.id.0)[..]
        {
            let mut source = effect_source(&stage);
            source.appearance.effects.truncate(at);
            let inner = visit(out, &source, earlier, depth, visits, copies, symbols)?;
            let own =
                rasterize_pixels(out, &mut source, r).unwrap_or_else(|| effect_pixels(out, &stage, r.ppi.unwrap_or(out.raster_effects_ppi) / 72.0));
            return pixels.checked_add(inner)?.checked_add(own);
        }
        // The member of a group and the source of an image, both visited above or below, are type with its frame.
        if group.is_none()
            && let Some(frame) = art.type_path_shape()
        {
            // Each copy that the Transform effects of the type make shows the image of its frame.
            let shown = effects::geometry_copies(&art.appearance.effects) as u64;
            let frame = visit(out, &frame, left, depth, visits, copies, symbols)?;
            pixels = pixels.checked_add(frame.checked_mul(shown)?)?;
        }
        let mut inner = 0u64;
        for child in group.as_ref().unwrap_or(art).children().into_iter().flatten() {
            inner = inner.checked_add(visit(out, child, left, depth, visits, copies, symbols)?)?;
        }
        if group.is_none() && effects::draws_members(art) {
            // Each copy that its Transform effects make holds images of its own.
            inner = inner.checked_mul(effects::geometry_copies(&art.appearance.effects) as u64)?;
        }
        if inner > 0 && group.is_none() && vectorcraft_doc::live::is_live(art) && effects::keeps_canvas_type(art) {
            // Its members hold images: each object it draws makes them at the size it has.
            let limit = (*visits).min(*copies);
            let mut room = limit;
            let (drawn, _) = effects::expanded_live_group_charged(Some(out), art, &mut room)?;
            *copies = copies.checked_sub(limit.saturating_sub(room))?;
            inner = 0;
            for child in drawn.children().into_iter().flatten() {
                inner = inner.checked_add(visit(out, child, left, depth, visits, copies, symbols)?)?;
            }
        }
        pixels = pixels.checked_add(inner)?;
        if let NodeKind::SymbolInstance { symbol, xf } = &art.kind
            && group.is_none()
            && let Some(index) = out.symbols.iter().position(|s| s.name == *symbol)
        {
            let source = root_shown(&out.symbols.get(index)?.art);
            let room = (*visits).min(*copies);
            if symbols.contains(&index) || source.count_with_masks() > room {
                return None;
            }
            // The images in it have the size of the placed art.
            let shown = vectorcraft_render::instance_art(&source, art);
            let placed = out.place_symbol_art_reserving(symbol, &shown, *xf, |pieces| pieces <= room as u64)?;
            *copies = copies.checked_sub(placed.count_with_masks())?;
            symbols.push(index);
            let inner = visit(out, &placed, left, depth, visits, copies, symbols);
            symbols.pop();
            pixels = pixels.checked_add(inner?)?;
        }
        Some(pixels)
    }

    let limit = 2 * effects::MAX_IMAGE_DRAWS + 1;
    let (mut visits, mut copies) = (limit, limit);
    visit(out, art, left, MAX_DEPTH, &mut visits, &mut copies, &mut Vec::new()).unwrap_or(u64::MAX)
}

/// The member of `group`, the images of `n` ([`effects::placed_image_group`]), whose image has nothing
/// under it: `n` isolates its blending, casts no shadow or glow under the group, and has one member,
/// whose image is placed once.
fn only_image(doc: &Document, n: &Node, group: &Node) -> Option<NodeId> {
    if !n.isolate || !effects::raster_effects(&group.appearance.effects).is_empty() {
        return None;
    }
    let [member] = group.children()?.as_slice() else { return None };
    let mut placements = None;
    let _ = vectorcraft_doc::live::dropping_unused_copies(|| {
        let stage = effects::stroke::without_lobe_fallback(|| vectorcraft_render::rasterize_stage(doc, member));
        placements = stage.map(|(_, maps)| maps.len());
        None::<()>
    });
    placements.is_none_or(|count| count <= 1).then_some(member.id)
}

/// Give the members of `group`, the images and paths of several fills and strokes of one object
/// ([`effects::item_image_group`]), ids of their own. A member whose geometry effects are still to be
/// applied keeps the object's, which seeds them.
fn separate_ids(out: &mut Document, group: &mut Node) {
    let mut seen = std::collections::HashSet::from([group.id]);
    let Some(members) = group.children_mut().filter(|c| c.len() > 1) else { return };
    for c in members.iter_mut().filter(|c| !effects::needs_bake(c)) {
        effects::fresh_ids(out, Arc::make_mut(c), &mut seen);
    }
}

/// `n` as an empty group, which draws nothing.
fn without_art(mut n: Node) -> Node {
    n.appearance = Default::default();
    n.kind = NodeKind::Group { children: vec![], clip: false };
    n
}

/// `v`, `n` without its raster effects, with the image of `n`, or the group of images its
/// placements make, in place of its art. `None` when the image cannot be made.
fn staged_image(out: &mut Document, n: &Node, mut v: Node, report: &mut FlattenReport) -> Option<Node> {
    let undecoded = vectorcraft_render::decode_failures();
    let image = raster_image_as(out, n, false, false, report.stored, None, Some(report))?;
    report.record_lost(n, undecoded);
    if members_lose_blend(out, n) {
        report.record_blend_loss(out, &image);
    }
    // The placements share one image: its resolution is the first one's.
    let first = match &image.kind {
        NodeKind::Group { children, clip: false } => children.first().map_or(&image, |c| &**c),
        _ => &image,
    };
    report.record(out, n, first);
    if report.alone != Some(n.id) && image_loses_blend(n) {
        report.record_blend_loss(out, &image);
    }
    vectorcraft_doc::swatches::walk_with_masks(&image, &mut |n| {
        if let NodeKind::Image(im) = &n.kind
            && let Some(blob) = out.image_blob(im)
        {
            report.staged_images.push(blob.clone());
        }
    });
    v.blend = row_blend(n).filter(|_| image.blend == BlendMode::Normal).unwrap_or(v.blend);
    let mut m = replace_with_hidden_members(out, v, image, report, staged);
    staged_mask(out, &mut m, report);
    Some(m)
}

/// The art of `n`'s opacity mask with [`staged`] applied; `true` when it changed. A disabled mask
/// keeps its art as it is, as do the masks in SVG Tiny, which has none. The hidden root of a mask's art
/// is drawn, and stays hidden.
fn staged_mask(out: &mut Document, n: &mut Node, report: &mut FlattenReport) -> bool {
    if matches!(report.which, Which::Pixel { filters: false, .. }) {
        return false;
    }
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut())
        && !m.disabled
        && let Some(art) = report.prepare_mask(m, |report| staged(out, &m.drawn_art(), report))
    {
        m.art = art;
        return true;
    }
    false
}

/// Does `n`, its drawable type path, its clipping path's paint, or anything inside it or its enabled
/// opacity mask list a Rasterize effect that a later Transform moves ([`effects::rasterize_stage`]),
/// with or without raster effects after the Transform ([`effects::placed_image_group`])? Type that
/// needs its frame for blending ([`image_needs_frame`]) also triggers staging before the frame's
/// geometry effects are applied. So do type and groups whose art becomes one image in the file `to`
/// ([`staged_whole`]), which [`staged_inner`] asks too.
fn holds_stage(n: &Node, to: Target) -> bool {
    lists_stage(n, to) || n.children().is_some_and(|ch| ch.iter().any(|c| holds_stage(c, to)))
}

/// [`holds_stage`] without template layers and without hidden objects, which the evaluation of the
/// container leaves out ([`effects::drawn_container_before_raster`]).
fn holds_shown_stage(n: &Node, to: Target) -> bool {
    n.visible
        && !matches!(n.kind, NodeKind::Layer { template: true, .. })
        && (lists_stage(n, to) || n.children().is_some_and(|ch| ch.iter().any(|c| holds_shown_stage(c, to))))
}

/// [`holds_stage`] of `n` without its members.
fn lists_stage(n: &Node, to: Target) -> bool {
    effects::rasterize_stage(n).is_some()
        || effects::placed_image_group(n).is_some()
        || clip_paint_places(n, |part| effects::rasterize_stage(part).is_some() || effects::placed_image_group(part).is_some())
        || image_needs_frame(n)
        || staged_whole(n, to)
        || n.type_path_shape().is_some_and(|shape| holds_stage(&shape, to))
        || n.extras().mask.as_ref().is_some_and(|m| !m.disabled && holds_stage(&m.art, to))
}

/// Make the images of raster effects in `out` ones that a file with images `stored` so can hold. One
/// of RGB images, such as an SVG file or a metafile, has no spot inks to keep, and a metafile has no
/// blending mode that prints the image of a spot ink over that of the process colors.
fn inks_for(out: &mut Document, stored: Stored) {
    out.raster_effects.preserve_spot_colors &= stored.inks;
}

/// A copy of `doc` with [`staged`] applied in its layers, symbol definitions and pattern tiles,
/// `None` when nothing changes. Its placed files are mounted, so that the images are drawn with the
/// images, symbols and patterns of those files.
fn staged_document(doc: &Document, report: &mut FlattenReport) -> Option<Document> {
    // The symbols and patterns of the placed files are among those of the mounted copy.
    let mounted = doc.with_placed_art();
    report.number_pieces_after(&mounted);
    let to = Target::of(&mounted, report);
    let holds = doc.layers.iter().any(|n| holds_stage(n, to))
        || mounted.symbols.iter().any(|s| holds_stage(&s.art, to))
        || mounted.patterns.iter().any(|p| p.art.iter().any(|n| holds_stage(n, to)))
        || !mounted.placed_files_where(|n| holds_stage(n, to)).is_empty();
    if !holds {
        return None;
    }
    let mut out = Document::clone(&mounted);
    out.keep_inline_sizes_of(&mounted);
    report.reserve_piece_ids(&mut out);
    inks_for(&mut out, report.stored);
    let mut changed = false;
    report.overridden_symbols = overridden_symbols(&out);
    report.symbols = StagedSymbols::of(Target::of(&out, report), &report.overridden_symbols);
    report.knocked_out = doc.page_knockout;
    if let Some(layers) = staged_all(&mut out, &doc.layers, report) {
        out.layers = layers;
        changed = true;
    }
    report.knocked_out = false;
    // An instance can need an image of its own in a file whose own art holds none ([`placed_instance`]).
    let files = placed_file_images(&mut out, report, |n| holds_stage(n, to) || shows_symbols(n), staged);
    changed |= !files.is_empty();
    changed |= replace_definitions(&mut out, report, staged_symbol, (staged, None));
    for (key, art) in files {
        out.bake_placed_art(&key, art);
    }
    changed.then_some(out)
}

/// Is a symbol instance in `n` or in the opacity masks in it?
fn shows_symbols(n: &Node) -> bool {
    let mut found = false;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| found |= matches!(c.kind, NodeKind::SymbolInstance { .. }));
    found
}

/// The art of the placed files of `out` that `holds` is true for, as `prepare` makes it in the
/// coordinates of each file, by placement key. Each file is prepared once, however often it is placed,
/// and [`Document::bake_placed_art`] then shows the result at every place, moved and scaled with the
/// placement as the canvas draws the file. The files placed in others have keys of their own. This is
/// done while `out` still has the definitions and the other files as they were, as in
/// [`replace_definitions`]. Only files reached by [`drawn_files`] are prepared.
fn placed_file_images(out: &mut Document, report: &mut FlattenReport, holds: impl Fn(&Node) -> bool, prepare: Prepare) -> Vec<(String, Node)> {
    let mut made = vec![];
    let mut keys = {
        let _resources = WrittenHidden::in_resources();
        out.placed_files_where(holds)
    };
    if keys.is_empty() {
        return made;
    }
    // SVG Tiny has no masks.
    let drawn = drawn_files(out, !matches!(report.which, Which::Pixel { filters: false, .. }));
    keys.retain(|key| drawn.contains(key));
    let _resources = WrittenHidden::in_resources();
    for key in keys {
        let Some(art) = out.placed_file_art(&key) else { continue };
        if let Some(art) = report.in_placed_file(&key, |report| prepare(&mut *out, &art, report)) {
            made.push((key, art));
        }
    }
    made
}

/// The keys of the files reached from drawn layers, symbols, patterns, brush art and other placed files.
/// Includes enabled opacity masks when `masks` is true.
fn drawn_files(d: &Document, masks: bool) -> BTreeSet<String> {
    // The root of a definition or mask can draw while hidden (`root`). So can everything in the keys of a
    // blend (`stepped`): the steps show what the groups in the keys hold.
    fn placed_in(n: &Node, root: bool, stepped: bool, masks: bool, keys: &mut Vec<String>) {
        if !(root || stepped || hidden::written(n)) || matches!(n.kind, NodeKind::Layer { template: true, .. }) {
            return;
        }
        if let NodeKind::PlacedDocument(p) = &n.kind {
            keys.push(p.key.clone());
        }
        if let Some(m) = n.extras().mask.as_ref()
            && masks
            && !m.disabled
        {
            placed_in(&m.art, true, false, masks, keys);
        }
        let stepped = stepped || matches!(n.kind, NodeKind::Blend { .. });
        for c in n.children().into_iter().flatten() {
            placed_in(c, root && !n.visible, stepped, masks, keys);
        }
    }
    let mut left = vec![];
    for n in &d.layers {
        placed_in(n, false, false, masks, &mut left);
    }
    let _resources = WrittenHidden::in_resources();
    for n in d.patterns.iter().flat_map(|p| &p.art) {
        placed_in(n, false, false, masks, &mut left);
    }
    for s in &d.symbols {
        placed_in(&s.art, true, false, masks, &mut left);
    }
    let mounted = vectorcraft_brush::mounted_libraries(d).flat_map(|(_, brushes)| brushes.into_values());
    for brush in vectorcraft_brush::library(d).into_iter().chain(mounted) {
        for art in brush.art() {
            placed_in(art, true, false, masks, &mut left);
        }
    }
    let mut found = BTreeSet::new();
    while let Some(key) = left.pop() {
        if found.insert(key.clone())
            && let Some(art) = d.placed_file_art(&key)
        {
            placed_in(&art, true, false, masks, &mut left);
        }
    }
    found
}

/// [`staged`] for the art of a symbol. Effects in a symbol apply to the art of each instance, at its
/// size, and the overrides of an instance name the members of the symbol's groups by their place
/// ([`vectorcraft_doc::SymbolOverride`]), so the groups stay live.
fn staged_symbol(out: &mut Document, art: &Node, report: &mut FlattenReport) -> Option<Node> {
    let live = std::mem::replace(&mut report.groups_live, true);
    let made = staged(out, art, report);
    report.groups_live = live;
    made
}

/// The names of the symbols whose instances in `d`, in the files placed in it or in brush art change parts of
/// their art ([`vectorcraft_doc::SymbolOverride`]) or recolor it, and of the symbols that the art of those
/// shows, which takes the new colors too.
fn overridden_symbols(d: &Document) -> BTreeSet<String> {
    changed_symbols(d, &|n| {
        let extras = n.extras();
        !extras.symbol_overrides.is_empty() || extras.repeater_color.is_some() || vectorcraft_doc::symbol_overrides::stain(n).is_some()
    })
}

/// The names of the symbols that the instances in `art` show: of those that `changes` is true for and those that a Repeat
/// recolors.
fn symbols_changed_in(art: &Node, changes: &dyn Fn(&Node) -> bool) -> BTreeSet<String> {
    fn collect(n: &Node, sampled: bool, changes: &dyn Fn(&Node) -> bool, names: &mut BTreeSet<String>) {
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
            && (sampled || changes(n))
        {
            names.insert(symbol.clone());
        }
        if let Some(mask) = &n.extras().mask {
            collect(&mask.art, false, changes, names);
        }
        if let NodeKind::Repeat(repeat) = &n.kind {
            let sampled = sampled || repeat.samples_colors();
            for child in repeat.repeated() {
                collect(child, sampled, changes, names);
            }
            if let Some(boundary) = repeat.boundary() {
                collect(boundary, false, changes, names);
            }
        } else {
            for child in n.children().into_iter().flatten() {
                collect(child, sampled, changes, names);
            }
        }
    }

    let mut names = BTreeSet::new();
    collect(art, false, changes, &mut names);
    names
}

/// [`overridden_symbols`] for the instances that `changes` is true for and those that a Repeat recolors.
fn changed_symbols(d: &Document, changes: &dyn Fn(&Node) -> bool) -> BTreeSet<String> {
    let changed_in = |art: &Node| symbols_changed_in(art, changes);
    let art = d.layers.iter().chain(d.symbols.iter().map(|s| &s.art)).chain(d.patterns.iter().flat_map(|p| &p.art));
    let mut names: BTreeSet<String> = art.flat_map(|art| changed_in(art)).collect();
    // The art of a placed file, and that of its brushes, takes the names that this document has for the file's
    // symbols once it is taken out.
    for art in d.placed_files_where(|art| !changed_in(art).is_empty()).iter().filter_map(|key| d.placed_file_art(key)) {
        names.extend(changed_in(&art));
    }
    let mounted = vectorcraft_brush::mounted_libraries(d).flat_map(|(_, brushes)| brushes.into_values());
    for brush in vectorcraft_brush::library(d).into_iter().chain(mounted) {
        names.extend(brush.art().into_iter().flat_map(changed_in));
    }
    // Reversed: the first symbol of a name stays in the map.
    let art_of: HashMap<&str, &Node> = d.symbols.iter().rev().map(|s| (s.name.as_str(), &*s.art)).collect();
    let mut pending: Vec<String> = names.iter().cloned().collect();
    while let Some(name) = pending.pop() {
        let Some(&art) = art_of.get(name.as_str()) else { continue };
        vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
                && names.insert(symbol.clone())
            {
                pending.push(symbol.clone());
            }
        });
    }
    names
}

/// Prepares the art of a definition: [`staged`], [`staged_symbol`], [`walk`] or [`walk_baked`].
type Prepare = fn(&mut Document, &Node, &mut FlattenReport) -> Option<Node>;

/// Replace the art of the symbols of `out` with what `symbol` makes of it, and that of the pattern
/// tiles with what `tile` makes of it; `true` when any changed. All of it is made while `out` still
/// has the definitions as they were, and only then replaced: an image of one definition shows the
/// live art of the symbols in it, whatever the order of the definitions, and counts the images they
/// place. Definitions that opacity masks draw are made as [`FlattenReport::in_definition`] says.
/// `masks`: the tiles of the patterns that the art with its new symbols does not paint with keep
/// their geometry effects live ([`FlattenReport::keeps_live`]), and whether opacity masks paint.
/// The live art of symbols that staged objects show ([`symbols::live_art`]) is added here, and stays as it is.
/// So do the symbols that staging has made for inline graphics, without `masks`: their art is staged.
fn replace_definitions(out: &mut Document, report: &mut FlattenReport, symbol: Prepare, (tile, masks): (Prepare, Option<bool>)) -> bool {
    fn put(symbols: &mut [vectorcraft_doc::Symbol], art: &[Option<Arc<Node>>]) {
        for (symbol, art) in symbols.iter_mut().zip(art) {
            if let Some(art) = art {
                symbol.art = art.clone();
            }
        }
    }

    /// The art `art` of the definition `name`, prepared by `make`. Only the `first` definition of a name
    /// is drawn, so the others report no resolution reductions.
    fn prepared(
        out: &mut Document,
        report: &mut FlattenReport,
        pattern: bool,
        (name, art, first): &(String, Arc<Node>, bool),
        make: Prepare,
    ) -> Option<Node> {
        let mut made = |report: &mut FlattenReport| report.in_definition(pattern, name, |report| make(out, art, report));
        if *first { made(report) } else { report.without_reductions(made) }
    }

    let _resources = WrittenHidden::in_resources();
    let (mut symbol_names, mut pattern_names) = (HashSet::new(), HashSet::new());
    let symbols: Vec<(String, Arc<Node>, bool)> =
        out.symbols.iter().map(|s| (s.name.clone(), s.art.clone(), symbol_names.insert(s.name.clone()))).collect();
    let mut tiles: Vec<(String, Arc<Node>, bool)> = vec![];
    for pattern in &out.patterns {
        let first = pattern_names.insert(pattern.name.clone());
        tiles.extend(pattern.art.iter().map(|art| (pattern.name.clone(), art.clone(), first)));
    }
    let symbols: Vec<Option<Arc<Node>>> = symbols
        .iter()
        .map(|definition| {
            let name = &definition.0;
            if report.symbols.is_live_art(name) || (masks.is_none() && report.symbols.graphics.is_staged(name)) {
                return None;
            }
            prepared(out, report, false, definition, symbol).map(Arc::new)
        })
        .collect();
    let painted = masks.map(|masks| {
        let held = out.symbols.clone();
        put(&mut out.symbols, &symbols);
        let painted = effects::drawn_patterns(out, masks);
        out.symbols = held;
        painted
    });
    let tiles: Vec<Option<Node>> = tiles
        .iter()
        .map(|definition| {
            if let Some(painted) = &painted {
                report.keeps_live = !painted.contains(&definition.0);
            }
            prepared(out, report, true, definition, tile)
        })
        .collect();
    let live = symbols::live_art(out, report);
    let mut changed = !live.is_empty() || symbols.iter().any(Option::is_some);
    put(&mut out.symbols, &symbols);
    symbols::add_live_art(out, live);
    keep_stand_ins(out, &tiles);
    for (slot, prepared) in out.patterns.iter_mut().flat_map(|p| p.art.iter_mut()).zip(tiles) {
        if let Some(art) = prepared {
            *slot = Arc::new(art);
            changed = true;
        }
    }
    changed
}

/// Keep the paint that stands in for the tiles of each pattern of `out` that gets new art from `tiles`,
/// which holds one entry for each root of their art ([`vectorcraft_doc::PatternDef::stand_in_art`]): the
/// images in the new art have no color to look up.
fn keep_stand_ins(out: &mut Document, tiles: &[Option<Node>]) {
    let brushes = vectorcraft_brush::BrushLookup::default();
    let mut tiles = tiles.iter();
    let kept: Vec<Option<Arc<Node>>> = out
        .patterns
        .iter()
        .map(|p| {
            // The count takes the entries of all its roots, so the next pattern starts at its own.
            let changed = tiles.by_ref().take(p.art.len()).flatten().count() > 0;
            if changed { p.art_to_stand_in(&|st| brushes.stroke(out, st).is_some()) } else { None }
        })
        .collect();
    for (pattern, art) in out.patterns.iter_mut().zip(kept).filter(|(_, art)| art.is_some()) {
        pattern.stand_in_art = art;
    }
}

/// `nodes` with [`staged`] applied, `None` when none changes.
fn staged_all(out: &mut Document, nodes: &[Arc<Node>], report: &mut FlattenReport) -> Option<Vec<Arc<Node>>> {
    let mut changed = false;
    let all = nodes
        .iter()
        .map(|n| match staged(out, n, report) {
            Some(m) => {
                changed = true;
                Arc::new(m)
            }
            None => n.clone(),
        })
        .collect();
    changed.then_some(all)
}

/// A copy of `doc` with raster effects turned into images at the document's raster effects
/// resolution, or `None` when there are none: on every kind of object (paths, groups and layers,
/// type, images, symbol instances, live objects) and on single fills and strokes, in the layers,
/// opacity masks, symbol definitions and pattern tiles. The images of a CMYK document hold its ink
/// amounts, in the document's color model.
pub fn flatten_raster_effects(doc: &Document) -> Option<Document> {
    flatten_raster_effects_noting(doc, None).0
}

/// [`flatten_raster_effects`] for a print job with the settings `set`. Where the job separates, the
/// images of art whose spot inks all print on plates of their own keep those inks whatever the
/// blending modes in it ([`spots::Spots::for_plates`]), and the pieces of gradient meshes keep the
/// inks they mix ([`vectorcraft_pdf::keeping_mesh_inks`]).
pub fn flatten_raster_effects_for_print(doc: &Document, set: &vectorcraft_pdf::PrintSettings) -> Option<Document> {
    flatten_raster_effects_noting(doc, Some(set)).0
}

/// [`flatten_raster_effects`], or [`flatten_raster_effects_for_print`] with the settings `print`,
/// with the images that failed to decode in the effects and those that lose a blend mode.
pub(super) fn flatten_raster_effects_noting(doc: &Document, print: Option<&vectorcraft_pdf::PrintSettings>) -> (Option<Document>, LostImages) {
    #[cfg(test)]
    FLATTENED.with(|n| n.set(n.get() + 1));
    on_deep_stack(doc, || flatten_raster_effects_here(doc, print))
}

/// [`flatten_raster_effects_noting`] on this thread ([`on_deep_stack`]).
fn flatten_raster_effects_here(doc: &Document, print: Option<&vectorcraft_pdf::PrintSettings>) -> (Option<Document>, LostImages) {
    let mut report = FlattenReport::new(Which::All, doc);
    if let Some(set) = print.filter(|set| set.output.mode.separates()) {
        let mut plates: BTreeSet<String> = vectorcraft_pdf::print_inks(doc, set).0.into_iter().filter(|ink| ink.spot).map(|ink| ink.name).collect();
        let spots = doc.spot_ink_names();
        // In a CMYK document without spot inks, the process colors of Registration are its tint already.
        if !spots.is_empty() || doc.color_mode == ColorMode::Rgb {
            // The plates separate the display color of a swatch that the job converts to process.
            let converted = vectorcraft_pdf::spots_printed_as_process(doc, set, None);
            let process = spots.into_iter().filter(|name| vectorcraft_doc::inks::spot_color(doc, name).is_none() && !converted.contains(name));
            plates.extend(process.chain([vectorcraft_color::swatch::REGISTRATION.to_owned()]));
            report.converted = Arc::new(converted);
        }
        report.spot_plates = Some(plates);
    }
    let mut run = || flatten_with_mask_definitions(doc, &mut report);
    match print {
        Some(set) => vectorcraft_pdf::keeping_mesh_inks(doc, set, run),
        None => run(),
    }
}

/// [`flatten_noting`], with copies of the symbols, patterns and placed files that opacity masks show where
/// the images in them differ from those on the page ([`masks::own_definitions`]).
fn flatten_with_mask_definitions(doc: &Document, report: &mut FlattenReport) -> (Option<Document>, LostImages) {
    // The copies and the flattening both mount the placed files.
    let _output = vectorcraft_doc::placed_document::OutputReads::begin();
    if let Some(masked) = masks::own_definitions(doc, report.kept_plates()) {
        report.mask_definitions = masked.names;
        report.mask_sources = masked.sources;
        flatten_noting(&masked.doc, report)
    } else {
        flatten_noting(doc, report)
    }
}

/// [`flatten_raster_effects_noting`] for a file that holds RGB images alone: those of a CMYK document
/// hold screen colors with their transparency.
pub(super) fn flatten_raster_effects_in_rgb(doc: &Document) -> (Option<Document>, LostImages) {
    flatten_in_rgb(doc, true)
}

/// [`flatten_raster_effects_in_rgb`] for a writer that can't clip art, such as WMF's.
pub(super) fn flatten_raster_effects_in_rgb_unclipped(doc: &Document) -> (Option<Document>, LostImages) {
    flatten_in_rgb(doc, false)
}

fn flatten_in_rgb(doc: &Document, clips: bool) -> (Option<Document>, LostImages) {
    on_deep_stack(doc, || {
        let mut report = FlattenReport::new(Which::All, doc);
        (report.stored.inks, report.live_raster.inks) = (false, false);
        (report.clips, report.live_raster.clips) = (clips, clips);
        let mixing = if clips { Mixing::Translucent } else { Mixing::Opaque };
        (report.mixing, report.live_raster.mixing) = (mixing, mixing);
        flatten_noting(doc, &mut report)
    })
}

/// What the engine and the crates below it count on a thread for the warnings and output of an export,
/// carried to the thread that [`on_deep_stack`] runs the export on, and read back when it ends.
#[derive(Clone)]
struct Carried {
    effects: vectorcraft_render::effects::carry::Carried,
    render: vectorcraft_render::carry::Carried,
    brush: vectorcraft_brush::Carried,
    held: super::fileio::HiddenArtwork,
    output_files: Option<super::links::OutputFiles>,
    read_limit: Option<usize>,
}

impl Carried {
    /// The counts of this thread.
    fn here() -> Self {
        Self {
            effects: vectorcraft_render::effects::carry::carried(),
            render: vectorcraft_render::carry::carried(),
            brush: vectorcraft_brush::carried(),
            held: hidden::held_artwork(),
            output_files: super::links::captured_output_files(),
            read_limit: super::fileio::read_limit(),
        }
    }

    /// Puts these counts on this thread.
    fn set(&self) {
        self.effects.set();
        self.render.set();
        self.brush.set();
        hidden::set_held_artwork(self.held);
        super::links::set_captured_output_files(self.output_files.clone());
        super::fileio::set_read_limit(self.read_limit);
    }
}

thread_local! {
    /// Whether this thread is doing the work of an export on a deep stack ([`on_deep_stack_if`]), where an
    /// export that the work starts runs where it is.
    static ON_DEEP_STACK: Cell<bool> = const { Cell::new(false) };
}

/// Marks this thread as doing the work of an export on a deep stack, while it lives.
struct OnDeepStack(bool);

impl OnDeepStack {
    fn enter() -> Self {
        Self(ON_DEEP_STACK.replace(true))
    }
}

impl Drop for OnDeepStack {
    fn drop(&mut self) {
        ON_DEEP_STACK.set(self.0);
    }
}

/// Runs the work of an export of `doc` on a deep stack when `doc` draws deeper than a small stack is
/// sized for ([`vectorcraft_doc::depth::draws_past_max_depth`]): the recursion of such a document needs the
/// room of a thread of its own. Any other document runs where it is asked for, as it always has.
fn on_deep_stack<T: Send>(doc: &Document, work: impl Fn() -> T + Sync) -> T {
    let deep = !ON_DEEP_STACK.get() && vectorcraft_doc::depth::draws_past_max_depth(doc);
    on_deep_stack_if(deep, work)
}

/// [`on_deep_stack`] for work that is deep when `deep` is set, and that does not run on a deep stack already.
/// The counts and scopes of this thread that the work reads or notes (the engine's, those of the crates below
/// it, the document's own and the text crate's) are put on that thread, and what the work leaves on it is put
/// back here when it ends, so the warnings the export gives are the same.
fn on_deep_stack_if<T: Send>(deep: bool, work: impl Fn() -> T + Sync) -> T {
    if !deep || ON_DEEP_STACK.get() {
        return work();
    }
    let inherited = Carried::here();
    let (done, ended) = vectorcraft_text::with_deep_stack(|| {
        inherited.set();
        let _deep = OnDeepStack::enter();
        (work(), Carried::here())
    });
    ended.set();
    done
}

/// [`flatten`], with the images that failed to decode in the effects it drew and those that lose a
/// blend mode.
fn flatten_noting(doc: &Document, report: &mut FlattenReport) -> (Option<Document>, LostImages) {
    let before = vectorcraft_render::decode_failures();
    let flat = flatten(doc, report);
    (flat, LostImages::take(report, before))
}

#[cfg(test)]
thread_local! {
    /// How many times this thread called [`flatten_raster_effects`].
    pub(crate) static FLATTENED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A copy of `doc` in which the objects with Photoshop-style raster effects (Radial Blur, Unsharp
/// Mask…) or Rasterize are images as [`flatten_raster_effects`] makes them (SVG export: its
/// filters draw the other raster effects live), or `None` when there are none.
pub fn flatten_pixel_effects(doc: &Document) -> Option<Document> {
    flatten_pixel_effects_for(doc, true).0
}

/// The keys and pixels of generated images that lose a blend mode, or of those that mix a stain by the
/// amounts of each ink.
pub(in crate::cmd) type BlendLosses = std::collections::BTreeMap<String, Arc<Vec<u8>>>;

/// [`flatten_pixel_effects`] for SVG that has filters (`filters`) or not (SVG Tiny 1.2): without
/// them an SVG filter (Effect › SVG Filters) also makes its object an image. Reports the images that
/// failed to decode in the effects, and those that lose a blend mode.
pub(in crate::cmd) fn flatten_pixel_effects_for(doc: &Document, filters: bool) -> (Option<Document>, LostImages, BlendLosses) {
    on_deep_stack(doc, || {
        let mut report = FlattenReport::new(Which::Pixel { cmyk: doc.color_mode == ColorMode::Cmyk, filters }, doc);
        let (flat, lost) = flatten_noting(doc, &mut report);
        (flat, lost, report.blends_lost)
    })
}

/// What [`flatten_svg_link_effects`] makes of a document: what [`flatten_pixel_effects_for`] does, with
/// the previews of its links.
pub(super) type FlattenedLinks = (Option<Document>, Option<report::SvgPreviews>, LostImages, BlendLosses);

/// [`flatten_pixel_effects_for`] for SVG Images: Link, which still uses saved pixels when effects
/// turn artwork into generated images: with those previews.
pub(super) fn flatten_svg_link_effects(doc: &Document, filters: bool) -> FlattenedLinks {
    on_deep_stack(doc, || {
        let mut report = FlattenReport::new(Which::Pixel { cmyk: doc.color_mode == ColorMode::Cmyk, filters }, doc);
        report.track_svg_previews(doc);
        let (flat, lost) = flatten_noting(doc, &mut report);
        (flat, report.svg_previews, lost, report.blends_lost)
    })
}

/// Whether the symbols or pattern tiles of `doc` hold raster effects that `which` turns into images
/// ([`needs`]).
fn definitions_need(doc: &Document, which: Which) -> bool {
    let _resources = WrittenHidden::in_resources();
    doc.symbols.iter().any(|s| needs_shown(&s.art, which)) || doc.patterns.iter().any(|p| p.art.iter().any(|n| needs(n, which)))
}

/// `doc` with the brushes of its placed files as a writer resolves them
/// ([`vectorcraft_brush::with_placed_brushes`]), when `own` says that the document itself needs images
/// made, or when it, or a brush that it draws with, places a file. `None` otherwise: no brushes are
/// resolved then.
fn scoped_when(own: bool, doc: &Document) -> Option<Cow<'_, Document>> {
    let needed = own || doc.mounts_placed(vectorcraft_brush::brush_dependencies);
    needed.then(|| vectorcraft_brush::with_placed_brushes(doc))
}

/// [`scoped_when`] the layers, symbols or pattern tiles of `doc`, or the art, symbols or pattern tiles
/// of its placed files, hold raster effects that `which` turns into images ([`needs`]). `None`
/// otherwise.
fn scoped_for_images(doc: &Document, which: Which) -> Option<Cow<'_, Document>> {
    let own = doc.layers.iter().any(|n| needs(n, which)) || definitions_need(doc, which);
    let scoped = scoped_when(own, doc)?;
    let _resources = WrittenHidden::in_resources();
    let in_files = |mounted: &Document| definitions_need(mounted, which) || !mounted.placed_files_where(|n| needs(n, which)).is_empty();
    let needed = own || matches!(&scoped.with_placed_art(), Cow::Owned(mounted) if in_files(mounted));
    needed.then_some(scoped)
}

/// [`staged_document`], for `doc` whose geometry effects are not baked yet: the Rasterize images that
/// Transform effects after them move are made before those effects are baked.
fn staged_before_effects(doc: &Document, report: &mut FlattenReport) -> Option<Document> {
    report.staging = true;
    let staged = effects::evaluating_before_raster(|| staged_document(doc, report));
    report.staging = false;
    report.placed_rasters.clear();
    report.clear_prepared_masks();
    staged
}

fn flatten(doc: &Document, report: &mut FlattenReport) -> Option<Document> {
    if vectorcraft_doc::cancel::is_cancelled() {
        return None;
    }
    let _output = vectorcraft_doc::placed_document::OutputReads::begin();
    let which = report.which;
    let scoped = scoped_for_images(doc, which)?;
    let shown = symbol_roots_shown(&scoped);
    let sized = sized::sized_symbols(&shown, report);
    let doc = sized.as_ref().unwrap_or(&shown);
    let staged = staged_before_effects(doc, report);
    if staged.is_some() || doc.symbols.iter().any(|s| effects::needs_bake(&s.art)) {
        // The images made so far, and those made in symbols, draw effects that the bake below does not see.
        effects::count_effects_left_incomplete(doc);
    }
    let pre = staged.or_else(|| report.with_piece_ids(doc));
    let doc = pre.as_ref().unwrap_or(doc);
    // Geometry effects first, so the vector objects kept above shadows are final.
    // The writer gets the baked art, so an effect left incomplete is counted here.
    let baked = effects::counting_incomplete_bakes(|| effects::bake_document(doc));
    let src = baked.as_ref().unwrap_or(doc);
    let mut out = src.clone();
    report.overridden_symbols = overridden_symbols(src);
    // The images can reach past the art of a symbol, or fall short of it. Type that shows the symbol
    // inline keeps its layout. The art of placed files is mounted by now, and only sizing and staging,
    // which keep the sizes themselves, have changed the art of symbols.
    out.keep_inline_sizes_of(src);
    inks_for(&mut out, report.stored);
    report.knocked_out = doc.page_knockout;
    if let Some(layers) = walk_all(&mut out, &src.layers, report) {
        out.layers = layers;
    }
    report.knocked_out = false;
    let files = placed_file_images(&mut out, report, |n| needs(n, which), walk_baked);
    report.keeps_live = true;
    // SVG Tiny has no masks.
    let masks = !matches!(which, Which::Pixel { filters: false, .. });
    replace_definitions(&mut out, report, walk, (walk_baked, Some(masks)));
    report.symbols.drop_live_art(&mut out);
    report.clear_prepared_masks();
    // Staging keeps shared source IDs while geometry is pending. Repair those duplicates
    // only after baking and raster rendering have consumed the original seeds.
    effects::preserving_shared_mask_ids(|| {
        let mut masks = HashMap::new();
        let mut layers = std::mem::take(&mut out.layers);
        for layer in &mut layers {
            finish_raster_ids(&mut out, Arc::make_mut(layer), &mut masks, false);
        }
        out.layers = layers;
        let mut symbols = std::mem::take(&mut out.symbols);
        for symbol in &mut symbols {
            finish_raster_ids(&mut out, Arc::make_mut(&mut symbol.art), &mut masks, false);
        }
        out.symbols = symbols;
        let mut patterns = std::mem::take(&mut out.patterns);
        for pattern in &mut patterns {
            for art in &mut pattern.art {
                finish_raster_ids(&mut out, Arc::make_mut(art), &mut masks, false);
            }
        }
        out.patterns = patterns;
        for (key, mut art) in files {
            finish_raster_ids(&mut out, &mut art, &mut masks, false);
            out.bake_placed_art(&key, art);
        }
    });
    Some(out)
}

/// Finish separated subtrees whose geometry has been evaluated. Resource art can still carry
/// live geometry for its writer, so keep its seeds until that writer evaluates it.
fn finish_raster_ids(out: &mut Document, n: &mut Node, masks: &mut HashMap<MaskId, (Weak<Node>, Arc<Node>)>, ids_done: bool) {
    let done = ids_done || !effects::needs_bake(n);
    if done && !ids_done {
        effects::fresh_ids(out, n, &mut Default::default());
    }
    for child in n.children_mut().into_iter().flatten() {
        finish_raster_ids(out, Arc::make_mut(child), masks, done);
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        let id = mask.id();
        if let Some((_, finished)) = masks.get(&id) {
            mask.art = finished.clone();
        } else {
            // The result already belongs to the output graph. The map only keeps it reachable
            // by the original mask address until every reference has been assigned.
            let source = (Arc::strong_count(&mask.art) > 1).then(|| Arc::downgrade(&mask.art));
            finish_raster_ids(out, Arc::make_mut(&mut mask.art), masks, false);
            if let Some(source) = source {
                masks.insert(id, (source, mask.art.clone()));
            }
        }
    }
}

/// PDF bytes for `doc`, with raster effects rendered as images.
pub fn export_pdf(doc: &Document, opts: &vectorcraft_pdf::PdfOptions) -> std::result::Result<Vec<u8>, vectorcraft_pdf::PdfError> {
    export_pdf_with_report(doc, opts).map(|r| r.bytes)
}

/// Like [`export_pdf`], also returning the writer's warnings (features approximated or left out)
/// and its notes on the options (options not applied yet).
pub fn export_pdf_with_report(
    doc: &Document,
    opts: &vectorcraft_pdf::PdfOptions,
) -> std::result::Result<vectorcraft_pdf::ExportReport, vectorcraft_pdf::PdfError> {
    use super::fileio::HiddenArtwork;

    on_deep_stack(doc, || -> std::result::Result<vectorcraft_pdf::ExportReport, vectorcraft_pdf::PdfError> {
        let (mut r, lost) = export_pdf_noting_here(doc, opts)?;
        let hidden = if vectorcraft_pdf::writes_hidden_layers(doc, opts)? { HiddenArtwork::PdfLayers } else { HiddenArtwork::Omitted };
        lost.note_unturned(doc, Some(&vectorcraft_pdf::page_art_areas(doc, opts)?), hidden, false, &mut r.warnings);
        Ok(r)
    })
}

/// The hidden objects that a PDF of `doc` with `opts` holds.
pub(super) fn pdf_hidden_artwork(
    doc: &Document,
    opts: &vectorcraft_pdf::PdfOptions,
) -> std::result::Result<super::fileio::HiddenArtwork, vectorcraft_pdf::PdfError> {
    use super::fileio::HiddenArtwork;

    Ok(if vectorcraft_pdf::writes_hidden_layers(doc, opts)? { HiddenArtwork::PdfLayers } else { HiddenArtwork::Omitted })
}

/// Keep in `report` the resolution reductions of the images that the pages of a PDF with `opts` show:
/// those of objects on the pages, and those in the symbols and patterns that the pages of `written`
/// use. `written` is `doc` with its raster effects as images. An image that staging made for a symbol
/// or pattern can be drawn into another image, so it counts when the pages of `doc` use that symbol or
/// pattern. An image made for a symbol instance that has raster effects of its own counts when the pages
/// show the instance. An image made for an object in a placed file counts when its source key is drawn
/// in `doc` or `written`. An object that is not in the trees of `doc` or of a placed file counts wherever
/// it is.
fn keep_written_reductions(
    report: &mut FlattenReport,
    doc: &Document,
    written: &Document,
    opts: &vectorcraft_pdf::PdfOptions,
) -> std::result::Result<(), vectorcraft_pdf::PdfError> {
    use super::fileio::{pdf::pdf_art, shown_art};

    let hidden = pdf_hidden_artwork(written, opts)?;
    // The pages write the objects within 1 pt of their area.
    let pages: Vec<Rect> = vectorcraft_pdf::page_art_areas(written, opts)?.iter().map(|r| r.inflate(1.0, 1.0)).collect();
    keep_shown_reductions(report, doc, written, |d| shown_art(&pdf_art(d, &opts.settings), &pages, hidden));
    Ok(())
}

/// [`keep_written_reductions`] for a file that shows what `shown` keeps of `doc` and of `written`.
fn keep_shown_reductions(report: &mut FlattenReport, doc: &Document, written: &Document, shown: impl Fn(&Document) -> Document) {
    use super::fileio::{drawn_definitions, drawn_ids, ids_with_masks};

    let (before, after) = (OnceCell::new(), OnceCell::new());
    let art_before = || {
        before.get_or_init(|| {
            // Flattening mounts the files that brushes place, too.
            let scoped = vectorcraft_brush::with_placed_brushes(doc);
            shown(&scoped.with_placed_art())
        })
    };
    let art_after = || after.get_or_init(|| shown(written));
    let (used_before, used_after) = (OnceCell::new(), OnceCell::new());
    let (in_layers, on_pages) = (OnceCell::new(), OnceCell::new());
    let shown_ids = || &drawn_ids(art_before()) | &drawn_ids(art_after());
    let drawn_before = || used_before.get_or_init(|| drawn_definitions(art_before()));
    let drawn_after = || used_after.get_or_init(|| drawn_definitions(art_after()));
    let shows = |id: NodeId, definition: Option<&report::Definition>| match definition {
        Some(made) if made.staged => drawn_before().0.contains(&made.key),
        Some(made) => drawn_after().0.contains(&made.key),
        None => !in_layers.get_or_init(|| ids_with_masks(doc)).contains(&id) || on_pages.get_or_init(shown_ids).contains(&id),
    };
    report.keep_reductions(shows, |file| drawn_before().1.contains(file) || drawn_after().1.contains(file));
}

/// Keep in `report` the resolution reductions ([`keep_written_reductions`]), the lost blend modes and the
/// mixed inks of the images that the pages of a PDF of `doc` with `opts` show. `written` is `doc` with
/// those images.
fn keep_written_losses(
    report: &mut FlattenReport,
    doc: &Document,
    written: &Document,
    opts: &vectorcraft_pdf::PdfOptions,
) -> std::result::Result<(), vectorcraft_pdf::PdfError> {
    if !report.blends_lost.is_empty() || !report.inks_mixed.is_empty() {
        // An image in a symbol or pattern that nothing uses is not in the file, nor is one off its
        // pages. The pages write the objects within 1 pt of their area.
        let hidden = pdf_hidden_artwork(doc, opts)?;
        let shown: Vec<_> = vectorcraft_pdf::page_art_areas(doc, opts)?.into_iter().map(|area| area.inflate(1.0, 1.0)).collect();
        if !super::fileio::writes_blend_loss(written, &shown, hidden, &report.blends_lost) {
            report.blends_lost.clear();
        }
        // The writer puts spot inks into process colors in a PDF/A file, and tells of it.
        if opts.settings.standard == vectorcraft_pdf::Standard::PdfA2b || !writes_ink_mix(written, &shown, hidden, &report.inks_mixed) {
            report.inks_mixed.clear();
        }
    }
    keep_written_reductions(report, doc, written, opts)
}

/// [`export_pdf_with_report`], with the images that failed to decode in the raster effects. The caller adds
/// the warning about objects with too many turned images ([`LostImages::note_unturned`]).
pub(super) fn export_pdf_noting(
    doc: &Document,
    opts: &vectorcraft_pdf::PdfOptions,
) -> std::result::Result<(vectorcraft_pdf::ExportReport, LostImages), vectorcraft_pdf::PdfError> {
    on_deep_stack(doc, || export_pdf_noting_here(doc, opts))
}

/// [`export_pdf_noting`] on this thread ([`on_deep_stack`]).
fn export_pdf_noting_here(
    doc: &Document,
    opts: &vectorcraft_pdf::PdfOptions,
) -> std::result::Result<(vectorcraft_pdf::ExportReport, LostImages), vectorcraft_pdf::PdfError> {
    let _layouts = vectorcraft_text::OutputLayouts::begin();
    // Flattening and the writer both mount the placed files.
    let _output = vectorcraft_doc::placed_document::OutputReads::begin();
    let hidden = pdf_hidden_artwork(doc, opts)?;
    let _written = WrittenHidden::enter(hidden);
    let left_out = LeftOut::so_far();
    let new_report = |doc: &Document| {
        let mut report = FlattenReport::new(Which::All, doc);
        // The PDF writer decodes these temporary PNGs before compressing the PDF image streams.
        report.stored.png = PngCompression::Fast;
        report.shadow_cache = Some(ShadowCache::new());
        report
    };
    let mut report = new_report(doc);
    // The effects of all of the art are prepared. A brush stroke cut in them counts only when it is on the
    // pages, which write the objects within 1 pt of their area. The writer counts what it cuts itself.
    let shown: Vec<_> = vectorcraft_pdf::page_art_areas(doc, opts)?.into_iter().map(|area| area.inflate(1.0, 1.0)).collect();
    let again = |art: &Document| flatten_with_mask_definitions(art, &mut new_report(art));
    let prepare = || super::fileio::counting_cuts_over(doc, &shown, hidden, || flatten_with_mask_definitions(doc, &mut report), again);
    let ((flat, lost), fallback) = effects::stroke::with_lobe_fallback(prepare);
    // Flattening stops early when cancelled, leaving a half-flattened copy that must not be written.
    vectorcraft_doc::cancel::check().map_err(|_| vectorcraft_pdf::PdfError::Cancelled)?;
    let written = flat.as_ref().unwrap_or(doc);
    let mut exported = vectorcraft_pdf::export_with_report(written, opts)?;
    keep_written_losses(&mut report, doc, written, opts)?;
    exported.warnings.extend(report.warnings());
    let warning = effects::stroke::STROKE_OUTLINE_LOBES;
    if fallback && !exported.warnings.iter().any(|w| w == warning) {
        exported.warnings.push(warning.into());
    }
    // The caller checks which blends and document effects the pages show.
    let left_out = LeftOut { blend_steps: effects::blend_steps_left_out(), ..left_out.without_incomplete_effects() };
    note_left_out(left_out, &mut exported.warnings);
    Ok((exported, lost))
}

#[cfg(test)]
mod tests {
    /// Art painted over what [`super::under`] leaves of a pixel gives the pixel again, whatever the art covers of it.
    /// What is left is a pixel too: no sample is above its coverage.
    #[test]
    fn art_over_what_lies_under_it_gives_the_pixel_again() {
        // `n` of 255, for a premultiplied sample of 255, 100 or 0 in a paint that covers `n`.
        let paint = |n: u8| ([n, (f32::from(n) * 100.0 / 255.0).round() as u8, 0], n);
        let mirrored = |([r, g, b], a): ([u8; 3], u8)| ([b, g, r], a);
        let over = |top: ([u8; 3], u8), below: ([u8; 3], u8)| {
            let open = f32::from(255 - top.1) / 255.0;
            let mut samples = top.0;
            for (sample, below) in samples.iter_mut().zip(below.0) {
                *sample += (f32::from(below) * open).round() as u8;
            }
            (samples, top.1 + (f32::from(below.1) * open).round() as u8)
        };
        let differs = |a: ([u8; 3], u8), b: ([u8; 3], u8), by: u8| {
            let mut pairs = a.0.into_iter().zip(b.0).chain([(a.1, b.1)]);
            pairs.any(|(a, b)| a.abs_diff(b) > by)
        };
        for covered in [0, 1, 60, 128, 200, 254, 255] {
            for shadow in [0, 2, 90, 255] {
                let (art, shadow) = (paint(covered), mirrored(paint(shadow)));
                let full = over(art, shadow);
                let left = super::under(full, art);
                let ([r, g, b], coverage) = left;
                assert!(r.max(g).max(b) <= coverage, "{left:?} under {art:?}");
                assert!(!differs(over(art, left), full, 2), "{art:?} over {left:?}, which should give {full:?}");
                if covered <= 128 {
                    assert!(!differs(left, shadow, 3), "{left:?} in place of {shadow:?} under {art:?}");
                }
            }
        }
        // A rounding error under art is no shadow. Without art, the faintest one stays.
        assert_eq!(super::under(([129, 50, 0], 129), ([128, 50, 0], 128)), ([0; 3], 0));
        assert_eq!(super::under(([1, 0, 0], 1), ([0; 3], 0)), ([1, 0, 0], 1));
    }

    /// The brush counts an export makes on the thread it runs on are counted on the thread that started it,
    /// and the work starts with the counts that thread had.
    #[test]
    fn an_export_on_a_deep_stack_counts_its_cuts_on_the_thread_that_started_it() {
        use vectorcraft_brush::{restore_strokes_cut, strokes_cut};

        restore_strokes_cut(3);
        super::on_deep_stack_if(true, || {
            assert_eq!(strokes_cut(), 3, "the work starts with the count of the thread that asked for it");
            restore_strokes_cut(4);
        });
        assert_eq!(strokes_cut(), 4);
    }

    /// A document nested `levels` groups deep in its first layer, built without the checks of an edit.
    fn nested_document(levels: usize) -> vectorcraft_doc::Document {
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Document, Node};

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

    /// A document that draws no deeper than a small stack is sized for stays on the thread that exports it.
    #[test]
    fn a_shallow_export_stays_on_its_thread() {
        let shallow = vectorcraft_doc::Document::new(100.0, 100.0);
        let here = std::thread::current().id();
        assert_eq!(super::on_deep_stack(&shallow, || std::thread::current().id()), here);
    }

    /// A document that draws past the depth cap is exported on a thread of its own.
    #[test]
    fn a_deep_export_runs_on_a_thread_of_its_own() {
        let deep = nested_document(vectorcraft_doc::depth::MAX_DEPTH);
        let here = std::thread::current().id();
        assert_ne!(super::on_deep_stack(&deep, || std::thread::current().id()), here);
    }

    /// Blends between spot colors stay live in a separation that is made on a deep stack, as they do on the
    /// thread that asks for it.
    #[test]
    fn keeping_spot_blends_survives_the_deep_stack() {
        let kept = vectorcraft_render::effects::keeping_spot_blends(|| {
            super::on_deep_stack_if(true, vectorcraft_render::effects::keeps_spot_blends_in_scope)
        });
        assert!(kept);
    }

    /// The placed reads that an output prepares are used by the export of a deep document on its deep stack.
    #[test]
    fn prepared_placed_reads_are_used_by_a_deep_export() {
        let deep = nested_document(vectorcraft_doc::depth::MAX_DEPTH);
        let _reads = deep.use_prepared_placed_reads();
        assert!(super::on_deep_stack(&deep, vectorcraft_doc::placed_document::prepared_placed_reads_in_scope));
    }

    #[test]
    fn finishing_clipping_parts_keeps_nested_masks_shared() {
        use std::sync::Arc;
        use vectorcraft_doc::{Document, Node, NodeId, OpacityMask};

        let make_pair = |id, mask: Arc<Node>| {
            let masked = |id| {
                let mut node = Node::group(NodeId(id), vec![]);
                node.extras_mut().mask = Some(Box::new(OpacityMask { art: mask.clone(), clip: true, invert: false, disabled: false, linked: true }));
                Arc::new(node)
            };
            Node::group(NodeId(id), vec![masked(id + 1), masked(id + 2)])
        };
        let mut marked = Node::group(NodeId(30), vec![Arc::new(Node::group(NodeId(30), vec![]))]);
        marked.extras_mut().drawn_object = true;
        let inner = Arc::new(make_pair(20, Arc::new(marked)));
        let mut parts: Vec<_> = (0..257)
            .map(|i| {
                let id = 100 + i * 4;
                Arc::new(make_pair(id, Arc::new(Node::group(NodeId(id + 3), vec![]))))
            })
            .collect();
        parts.push(Arc::new(make_pair(10, inner)));
        let mut layer = Node::group(NodeId(1), parts);
        let mut doc = Document::new(100.0, 100.0);
        super::effects::preserving_shared_mask_ids(|| super::finish_raster_ids(&mut doc, &mut layer, &mut Default::default(), false));

        fn shared_children(node: &Node) -> &Arc<Node> {
            let [a, b] = node.children().expect("two painted parts").as_slice() else { panic!("fixture must have two parts") };
            let a = &a.extras().mask.as_ref().unwrap().art;
            let b = &b.extras().mask.as_ref().unwrap().art;
            assert!(Arc::ptr_eq(a, b));
            a
        }
        let last_pair = layer.children().unwrap().last().unwrap();
        let inner = shared_children(last_pair);
        let marked = shared_children(inner);
        assert_eq!(marked.id, NodeId(30));
        assert_ne!(marked.children().unwrap()[0].id, marked.id);
    }

    use serde_json::json;
    use vectorcraft_doc::NodeKind;

    use crate::Session;
    use crate::cmd::fonts::SharedArt;

    include!("../tests/support/cmd/rasterfx/tests.rs");

    /// A fill can have its own blend mode when a blur takes its shadow into its pixels.
    #[test]
    fn a_blurred_shadow_mixes_blends_with_a_multiply_fill() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_color::BlendMode;
        use vectorcraft_doc::{Appearance, Effect, Node, NodeId};

        let mut n = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let fill = n.appearance.fill_mut().unwrap();
        fill.effects = vec![
            Effect { id: "stylize.dropShadow".into(), params: json!({"mode": "multiply", "opacity": 75}), visible: true },
            Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true },
        ];
        fill.blend = BlendMode::Multiply;
        assert!(super::mixes_blends(&n));
        n.appearance.fill_mut().unwrap().blend = BlendMode::Normal;
        assert!(!super::mixes_blends(&n));
    }

    /// The shadow of an object in the group that casts it alone is as large as the object's later Transform
    /// effect makes it. One that a Transform effect comes before keeps its values.
    #[test]
    fn a_casting_group_scales_the_shadow_that_a_transform_follows() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Document, Effect, Node};

        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let shadow = effect("stylize.dropShadow", json!({"x": 10, "y": 4, "blur": 2, "opacity": 100}));
        let double = effect("distort.transform", json!({"scaleH": 200, "scaleV": 200}));
        for (own, scale) in [(vec![shadow.clone(), double.clone()], 2.0), (vec![double, shadow], 1.0)] {
            let mut d = Document::new(100.0, 100.0);
            let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), Appearance::default_art());
            n.appearance.effects = own;
            let group = super::casting_group(&mut d, &n);
            let cast = super::raster_fx(&group);
            let [super::RasterFx::DropShadow { dx, dy, blur, .. }] = cast.as_slice() else { panic!("one shadow: {cast:?}") };
            assert_eq!([*dx, *dy, *blur], [10.0, 4.0, 2.0].map(|v| v * scale));
        }
    }

    /// Each fill and stroke of a path gets an image of its own, and only that of the stroke, whose
    /// Multiply shadow is part of it, loses a blend mode.
    #[test]
    fn only_the_image_of_the_row_that_loses_a_blend_mode_is_noted() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, Document, Effect, Node};

        let rasterize =
            || Effect { id: super::effects::RASTERIZE.into(), params: json!({"useDocumentResolution": false, "resolution": 72}), visible: true };
        let params = json!({"mode": "multiply", "x": 6, "y": 6, "blur": 0, "opacity": 75});
        let shadow = Effect { id: "stylize.dropShadow".into(), params, visible: true };
        let mut look = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 4.0);
        look.fill_mut().unwrap().effects = vec![rasterize()];
        look.stroke_mut().unwrap().effects = vec![rasterize(), shadow];
        let mut d = Document::new(100.0, 100.0);
        let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), look);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, n).unwrap();

        let (flat, _, lost) = super::flatten_pixel_effects_for(&d, true);
        // The images lie from the bottom to the top, the fill's first.
        let mut images = vec![];
        flat.unwrap().layers[0].walk(&mut |n| {
            if let NodeKind::Image(im) = &n.kind {
                images.push(im.key.clone());
            }
        });
        assert_eq!(images.len(), 2);
        assert_eq!(lost.into_keys().collect::<Vec<_>>(), images[1..]);
    }

    #[test]
    fn a_multiply_fill_passes_its_blend_to_an_image_when_its_shadow_is_blurred() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_color::{BlendMode, Color, Paint};
        use vectorcraft_doc::{Appearance, Effect, Node, NodeId};

        // Its one painted row is the fill.
        let look = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
        let mut n = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
        let fill = n.appearance.fill_mut().unwrap();
        fill.blend = BlendMode::Multiply;
        fill.effects = vec![
            Effect { id: "stylize.dropShadow".into(), params: json!({"mode": "normal", "opacity": 75}), visible: true },
            Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true },
        ];
        assert_eq!(super::row_blend(&n), Some(BlendMode::Multiply));
        n.appearance.fill_mut().unwrap().effects.reverse();
        assert_eq!(super::row_blend(&n), None);
    }

    /// An export says that Repeaters are not distorted when baking took placed files into other art as
    /// the files have them, which no writer sees. One such warning is enough.
    #[test]
    fn placed_files_taken_into_art_unbaked_are_reported_once() {
        use std::sync::Arc;

        use craft_geom::{Affine, Rect, shapes};
        use vectorcraft_doc::{Appearance, Document, ImageBlob, LinkInfo, Node, NodeId, PlacedDocument};
        use vectorcraft_render::effects::{GROUP_EFFECTS_LEFT_OUT, REPEATER_UNDISTORTED, expand_live_deep};

        use super::{LeftOut, left_out_warnings};

        let squares = |n| {
            let square = Arc::new(Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
            Node::group(NodeId(0), vec![square; n])
        };
        let p = PlacedDocument {
            link: LinkInfo::new("squares.vectorcraft"),
            key: "engine-baked-too-large".into(),
            bounding: false,
            page_box: Default::default(),
            width: 100.0,
            height: 100.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let key = p.key.clone();
        let blob = ImageBlob::new("application/json", vec![48]);
        let read = (Document::new(100.0, 100.0), squares(1), Rect::new(0.0, 0.0, 100.0, 100.0));
        vectorcraft_doc::placed_document::prime(&p, blob.bytes.clone(), read);
        let mut doc = Document::new(100.0, 100.0);
        doc.images.insert(key.clone(), blob);
        let placed = Node::new(doc.alloc_id(), NodeKind::PlacedDocument(Box::new(p)));
        doc.insert(Some(doc.layers[0].id), 0, placed.clone()).unwrap();
        let mut doc = doc.with_placed_art().into_owned();
        doc.bake_placed_art(&key, squares(200));

        let before = LeftOut::so_far();
        let expand = |room| vectorcraft_doc::live::with_generation_budget(room, || expand_live_deep(Some(&doc), &placed));
        expand(1_000);
        assert!(left_out_warnings(before, std::iter::empty()).is_empty(), "the baked art fits");
        expand(150);
        for (given, want) in
            [(None, Some(REPEATER_UNDISTORTED)), (Some(GROUP_EFFECTS_LEFT_OUT), Some(REPEATER_UNDISTORTED)), (Some(REPEATER_UNDISTORTED), None)]
        {
            assert_eq!(left_out_warnings(before, given.into_iter()), Vec::from_iter(want), "after {given:?}");
        }
    }

    /// The Rasterize image of a symbol in a placed file is made before the Transform effect after it and
    /// turned with it, also when the document itself has no such object or no raster effect at all.
    #[test]
    fn a_placed_files_symbol_is_an_image_before_its_transform_turns_it() {
        use std::sync::Arc;

        use craft_geom::{Affine, Rect, shapes};
        use vectorcraft_doc::{Appearance, Document, Effect, ImageBlob, LinkInfo, Node, NodeId, PlacedDocument, Symbol};

        let fx = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
        let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(20.0, 30.0, 60.0, 50.0)), Appearance::default_art());
        let mut file = Document::new(100.0, 100.0);
        let mut art = square(2);
        art.appearance.effects.push(fx("rasterize", json!({"useDocumentResolution": false, "resolution": 72})));
        art.appearance.effects.push(fx("distort.transform", json!({"rotate": 90})));
        file.symbols.push(Symbol { dynamic: false, name: "Turned".into(), art: Arc::new(art) });
        let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Turned".into(), xf: Affine::IDENTITY });
        let p = PlacedDocument {
            link: LinkInfo::new("turned.vectorcraft"),
            key: "engine-staged-symbol".into(),
            bounding: false,
            page_box: Default::default(),
            width: 100.0,
            height: 100.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let blob = ImageBlob::new("application/json", vec![49]);
        let read = (file, Node::group(NodeId(4), vec![Arc::new(instance)]), Rect::new(0.0, 0.0, 100.0, 100.0));
        vectorcraft_doc::placed_document::prime(&p, blob.bytes.clone(), read);

        let mut d = Document::new(100.0, 100.0);
        d.images.insert(p.key.clone(), blob);
        let placed = Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(p)));
        d.insert(Some(d.layers[0].id), 0, placed).unwrap();
        // No Transform effect moves the shadow.
        let mut with_shadow = d.clone();
        let mut shadowed = square(5);
        shadowed.id = with_shadow.alloc_id();
        shadowed.appearance.effects.push(fx("stylize.dropShadow", json!({})));
        with_shadow.insert(Some(with_shadow.layers[0].id), 0, shadowed).unwrap();

        for (case, d) in [("no raster effect of its own", d), ("a shadow of its own", with_shadow)] {
            let flat = super::flatten_raster_effects(&d).expect(case);
            let mut turned = vec![];
            for symbol in &flat.symbols {
                symbol.art.walk(&mut |n| {
                    if let NodeKind::Image(im) = &n.kind {
                        let [a, b, ..] = im.xf.as_coeffs();
                        turned.push(b.abs() > 0.5 && a.abs() < 1e-6);
                    }
                });
            }
            assert_eq!(turned, [true], "{case}: one image, placed by the turn");
        }
    }

    /// A document of its own that places the file `file` with the art `art` at its size, under `key`, and
    /// the node that shows it. `bytes` stand for the file.
    pub(super) fn placing(key: &str, bytes: u8, file: super::Document, art: Vec<super::Node>) -> (super::Document, super::Node) {
        use std::sync::Arc;

        use craft_geom::{Affine, Rect};
        use vectorcraft_doc::{Document, ImageBlob, LinkInfo, Node, NodeId, PlacedDocument};

        let p = PlacedDocument {
            link: LinkInfo::new("effects.vectorcraft"),
            key: key.into(),
            bounding: false,
            page_box: Default::default(),
            width: 100.0,
            height: 100.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let blob = ImageBlob::new("application/json", vec![bytes]);
        let art = Node::group(NodeId(90), art.into_iter().map(Arc::new).collect());
        vectorcraft_doc::placed_document::prime(&p, blob.bytes.clone(), (file, art, Rect::new(0.0, 0.0, 100.0, 100.0)));
        let mut d = Document::new(100.0, 100.0);
        d.images.insert(p.key.clone(), blob);
        let placed = Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(p)));
        d.insert(Some(d.layers[0].id), 0, placed.clone()).unwrap();
        (d, placed)
    }

    /// The raster effects of objects in a placed file become images in the art that the document shows
    /// for the file, though the document has no raster effect. A Rasterize image is made before the
    /// Transform effect after it and turned with it. The PDF holds the images and tells of no lost effect.
    #[test]
    fn raster_effects_of_the_objects_in_a_placed_file_become_images() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeId};

        let square = |id, effects: &[(&str, serde_json::Value)]| {
            let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(20.0, 30.0, 60.0, 50.0)), Appearance::default_art());
            for (id, params) in effects {
                n.appearance.effects.push(Effect { id: (*id).into(), params: params.clone(), visible: true });
            }
            n
        };
        let (plain, _) = placing("engine-file-plain", 50, Document::new(100.0, 100.0), vec![square(2, &[])]);
        assert!(super::flatten_raster_effects(&plain).is_none(), "a file without raster effects");

        let shadowed = square(2, &[("stylize.dropShadow", json!({}))]);
        let moved =
            square(3, &[("rasterize", json!({"useDocumentResolution": false, "resolution": 72})), ("distort.transform", json!({"rotate": 90}))]);
        let radial = square(4, &[("blur.radial", json!({}))]);
        let key = "engine-file-effects";
        let (d, _) = placing(key, 51, Document::new(100.0, 100.0), vec![shadowed, moved, radial]);
        // How many images are turned, how many are not, and how many objects still have raster effects.
        let made = |flat: &Document| {
            let (mut turned, mut upright, mut live) = (0, 0, 0);
            flat.placed_art_of(key).unwrap().walk(&mut |n| {
                live += usize::from(!super::raster_fx(n).is_empty());
                if let NodeKind::Image(im) = &n.kind {
                    let [a, b, ..] = im.xf.as_coeffs();
                    if b.abs() > 0.5 && a.abs() < 1e-6 { turned += 1 } else { upright += 1 }
                }
            });
            (turned, upright, live)
        };
        let pdf_flat = super::flatten_raster_effects(&d).unwrap();
        assert_eq!(made(&pdf_flat), (1, 2, 0), "PDF and print");
        // The filters of SVG draw the shadow.
        let svg_flat = super::flatten_pixel_effects(&d).unwrap();
        assert_eq!(made(&svg_flat), (1, 1, 1), "SVG");

        let pdf = super::export_pdf_with_report(&d, &Default::default()).unwrap();
        assert_eq!(pdf.warnings, Vec::<String>::new());
        assert!(String::from_utf8_lossy(&pdf.bytes).contains("/Subtype/Image"), "the PDF holds the images");
    }

    /// For separations, an opacity mask shows a copy of its own of a placed file with raster effects, so
    /// that the file's images elsewhere keep their spot inks.
    #[test]
    fn an_opacity_mask_shows_a_copy_of_a_placed_file_with_raster_effects() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeId, OpacityMask};

        let mut shadowed = Node::path(NodeId(2), shapes::rectangle(Rect::new(20.0, 30.0, 60.0, 50.0)), Appearance::default_art());
        shadowed.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });
        let key = "engine-masked-file";
        let (mut d, placed) = placing(key, 52, Document::new(100.0, 100.0), vec![shadowed]);
        assert!(super::masks::own_definitions(&d, super::report::KeptPlates::OfJob).is_none(), "no opacity mask");

        let mut masked = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 90.0)), Appearance::default_art());
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(placed, true)));
        let masked_id = masked.id;
        d.insert(Some(d.layers[0].id), 0, masked).unwrap();
        assert!(super::masks::own_definitions(&d, super::report::KeptPlates::Composite).is_none(), "composite colors");
        assert!(super::masks::own_definitions(&d, super::report::KeptPlates::All).is_none(), "no image with spot plates");
        let super::masks::OwnMaskArt { doc: out, names, sources } =
            super::masks::own_definitions(&d, super::report::KeptPlates::OfJob).expect("a copy for the mask");
        let NodeKind::PlacedDocument(p) = &out.node(masked_id).unwrap().extras().mask.as_ref().unwrap().art.kind else { panic!("the placed file") };
        assert_ne!(p.key, key);
        assert_eq!(sources.get(&SharedArt::File(p.key.clone())), Some(&SharedArt::File(key.into())));
        assert!(names.contains(&p.key) && !names.contains(key), "{names:?}");
        assert!(out.placed_art_of(&p.key).is_some(), "the copy shows the file");
    }

    /// An opacity mask in a placed file shows a copy of its own of a file placed in that one, too.
    #[test]
    fn an_opacity_mask_in_a_placed_file_shows_a_copy_of_the_file_placed_in_it() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeId, OpacityMask};

        let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(20.0, 30.0, 60.0, 50.0)), Appearance::default_art());
        let mut shadowed = square(2);
        shadowed.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });
        let (outer, inner) = ("engine-file-around", "placed:engine-file-around/inner");
        let (read, mut visible) = placing(inner, 53, Document::new(100.0, 100.0), vec![shadowed]);
        let NodeKind::PlacedDocument(p) = &mut visible.kind else { panic!("a placed file") };
        p.key = "inner".into();
        visible.id = NodeId(4);
        let mut masked = square(5);
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(Node { id: NodeId(6), ..visible.clone() }, true)));
        let mut file = Document::new(100.0, 100.0);
        file.images.insert("inner".into(), read.images[inner].clone());
        let (d, _) = placing(outer, 54, file, vec![visible, masked]);

        let super::masks::OwnMaskArt { doc: out, names, sources } =
            super::masks::own_definitions(&d, super::report::KeptPlates::OfJob).expect("a copy for the mask");
        let (mut shown, mut in_masks) = (vec![], vec![]);
        out.placed_art_of(outer).unwrap().walk(&mut |n| {
            let mask = n.extras().mask.as_ref().map(|m| &m.art.kind);
            for (kind, keys) in [(Some(&n.kind), &mut shown), (mask, &mut in_masks)] {
                if let Some(NodeKind::PlacedDocument(p)) = kind {
                    keys.push(p.key.clone());
                }
            }
        });
        assert_eq!(shown, [inner]);
        assert_eq!(in_masks.len(), 1);
        assert_ne!(in_masks[0], inner);
        assert!(names.contains(&in_masks[0]) && !names.contains(inner), "{names:?}");
        assert_eq!(sources.get(&SharedArt::File(in_masks[0].clone())), Some(&SharedArt::File(inner.into())), "what the copy is made of");
    }

    /// Baking puts the art of a placed file with a geometry effect into a group with the id of the placed
    /// file, and the objects in it keep the ids of the file. The report tells them from the document's own
    /// objects by that group.
    #[test]
    fn baking_puts_the_art_of_a_placed_file_in_a_group_with_its_id() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeId};

        let square = Node::path(NodeId(1), shapes::rectangle(Rect::new(20.0, 30.0, 60.0, 50.0)), Appearance::default_art());
        let (mut d, placed) = placing("engine-baked-group", 66, Document::new(100.0, 100.0), vec![square]);
        let moved = Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true };
        d.node_mut(placed.id).unwrap().appearance.effects.push(moved);
        let baked = super::effects::bake_document(&d).expect("the effect is baked");
        let group = baked.node(placed.id).expect("a group for the placed file");
        assert!(matches!(group.kind, NodeKind::Group { .. }));
        let mut ids = vec![];
        group.walk(&mut |n| ids.push(n.id));
        assert!(ids.contains(&NodeId(1)), "{ids:?}");
    }

    /// The copy of a placed file that an opacity mask shows brings copies of the symbols of the file and of
    /// the files placed in it, and an image lost in one of those counts as one of its source.
    #[test]
    fn the_symbols_and_files_in_a_masks_copy_of_a_placed_file_have_their_sources() {
        use std::sync::Arc;

        use craft_geom::{Affine, Rect, shapes};
        use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeId, OpacityMask, Symbol};

        let mut shadowed = Node::path(NodeId(2), shapes::rectangle(Rect::new(20.0, 30.0, 60.0, 50.0)), Appearance::default_art());
        shadowed.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });
        let (outer, inner) = ("engine-masked-outer", "placed:engine-masked-outer/inner");
        let (read, mut nested) = placing(inner, 63, Document::new(100.0, 100.0), vec![shadowed.clone()]);
        let NodeKind::PlacedDocument(p) = &mut nested.kind else { panic!("a placed file") };
        p.key = "inner".into();
        nested.id = NodeId(4);
        let mut file = Document::new(100.0, 100.0);
        file.images.insert("inner".into(), read.images[inner].clone());
        file.symbols.push(Symbol { name: "Badge".into(), art: Arc::new(shadowed), dynamic: false });
        let instance = Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::IDENTITY });
        let (mut d, placed) = placing(outer, 64, file, vec![nested, instance]);
        d.remove(placed.id).unwrap();
        let mut masked = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 90.0)), Appearance::default_art());
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(placed, true)));
        d.insert(Some(d.layers[0].id), 0, masked).unwrap();

        let sources = super::masks::own_definitions(&d, super::report::KeptPlates::OfJob).expect("a copy for the mask").sources;
        let mut found: Vec<String> = sources.values().map(|source| format!("{source:?}")).collect();
        found.sort();
        let expected = [SharedArt::File(outer.into()), SharedArt::File(inner.into()), SharedArt::Symbol("placed:engine-masked-outer/Badge".into())];
        assert_eq!(found, expected.map(|source| format!("{source:?}")));
        assert!(!sources.keys().any(|copy| sources.values().any(|source| source == copy)), "{sources:?}");
    }

    /// No images are made for a placed file that shows only in a disabled opacity mask or in a hidden
    /// object. The hidden root of an enabled mask's art draws.
    #[test]
    fn a_placed_file_that_does_not_draw_gets_no_images() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeId, OpacityMask};

        let mut shadowed = Node::path(NodeId(2), shapes::rectangle(Rect::new(20.0, 30.0, 60.0, 50.0)), Appearance::default_art());
        shadowed.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });
        let key = "engine-file-undrawn";
        let (mut d, mut placed) = placing(key, 55, Document::new(100.0, 100.0), vec![shadowed]);
        let draws = |d: &Document, masks| super::drawn_files(&d.with_placed_art(), masks).contains(key);
        assert!(draws(&d, true));

        d.node_mut(placed.id).unwrap().visible = false;
        assert!(!draws(&d, true));
        let made = super::flatten_raster_effects(&d);
        assert!(made.is_none_or(|flat| flat.baked_placed_art(key).is_none()), "no images");

        placed.visible = false;
        placed.id = d.alloc_id();
        let mut masked = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 90.0)), Appearance::default_art());
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(placed, true)));
        let masked_id = masked.id;
        d.insert(Some(d.layers[0].id), 0, masked).unwrap();
        assert!(draws(&d, true));
        assert!(!draws(&d, false), "a format without masks draws none");
        d.node_mut(masked_id).unwrap().extras_mut().mask.as_mut().unwrap().disabled = true;
        assert!(!draws(&d, true));
    }

    /// The steps of a blend show a placed file that is hidden in a group of the blend's keys, so the file
    /// gets its images. An opacity mask in the keys draws only what it shows, and without the blend the
    /// file does not draw.
    #[test]
    fn a_file_hidden_in_the_groups_of_blend_keys_draws_in_the_steps() {
        use std::sync::Arc;

        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::live::{BlendSpacing, BlendSpec};
        use vectorcraft_doc::{Appearance, Document, Node, OpacityMask};

        let key = "engine-file-hidden-in-blend-keys";
        let (mut d, mut placed) = placing(key, 66, Document::new(100.0, 100.0), vec![]);
        d.node_mut(placed.id).unwrap().visible = false;
        placed.visible = false;
        let mut group_of = |placed: &Node, in_mask: bool| {
            let member = Node { id: d.alloc_id(), ..placed.clone() };
            let group = |d: &mut Document, member: Node| Node::group(d.alloc_id(), vec![Arc::new(member)]);
            if !in_mask {
                return group(&mut d, member);
            }
            let mask = group(&mut d, member);
            let mut masked = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 90.0)), Appearance::default_art());
            masked.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
            group(&mut d, masked)
        };
        let [plain, masked] = [false, true].map(|in_mask| [group_of(&placed, in_mask), group_of(&placed, in_mask)]);
        for (keys, blended, draws) in [(&plain, true, true), (&plain, false, false), (&masked, true, false)] {
            let mut doc = d.clone();
            let children: Vec<_> = keys.iter().cloned().map(Arc::new).collect();
            let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(2), ..BlendSpec::default() });
            let id = doc.alloc_id();
            let art = if blended { Node::new(id, NodeKind::Blend { children, spec }) } else { Node::group(id, children) };
            doc.insert(Some(doc.layers[0].id), 0, art).unwrap();
            let found = super::drawn_files(&doc.with_placed_art(), true).contains(key);
            assert_eq!(found, draws, "in a blend: {blended}, in a mask: {}", std::ptr::eq(keys, &masked));
        }
    }

    #[test]
    fn a_visible_brush_reaches_a_file_also_placed_on_a_hidden_layer() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_brush::{Brush, BrushKind, Scatter};
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeId};

        let mut art = Node::path(NodeId(2), shapes::rectangle(Rect::new(20.0, 30.0, 60.0, 50.0)), Appearance::default_art());
        art.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });
        let key = "engine-file-brushed";
        let (mut d, placed) = placing(key, 56, Document::new(100.0, 100.0), vec![art.clone()]);
        let hidden = d.layers[0].id;
        d.node_mut(hidden).unwrap().visible = false;
        let kind = BrushKind::Scatter(Scatter { art: placed, ..Default::default() });
        let brush = Brush { name: "File Dots".into(), kind };
        let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        appearance.stroke_mut().unwrap().brush = Some(brush.name.clone());
        vectorcraft_brush::store(&mut d, &[brush]);
        let stroke = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)), appearance);
        let visible = d.add_layer(Some("Visible"));
        d.insert(Some(visible), 0, stroke).unwrap();

        {
            let scoped = vectorcraft_brush::with_placed_brushes(&d);
            assert!(super::drawn_files(&scoped.with_placed_art(), true).contains(key));
        }

        // The brush of a placed file reaches a file placed in that one.
        let inner = format!("placed:engine-file-with-brushes/{key}");
        let (read, _) = placing(&inner, 60, Document::new(100.0, 100.0), vec![art]);
        d.images.insert(key.into(), read.images[&inner].clone());
        let layers = d.layers.iter().map(|layer| (**layer).clone()).collect();
        let (host, _) = placing("engine-file-with-brushes", 57, d, layers);
        let scoped = vectorcraft_brush::with_placed_brushes(&host);
        let mounted = scoped.with_placed_art();
        let drawn = super::drawn_files(&mounted, true);
        let files = mounted.placed_files_where(|n| super::needs(n, super::Which::All));
        assert_eq!(files, [inner.as_str()]);
        assert!(drawn.contains(&inner), "{drawn:?}");
    }

    /// Brushes are resolved for a document that has raster effects or draws with a file that has them.
    #[test]
    fn brushes_are_resolved_only_for_raster_effects_or_placed_files() {
        use std::borrow::Cow;

        use craft_geom::{Rect, shapes};
        use vectorcraft_brush::{Brush, BrushKind, Scatter};
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeId};

        let shadow = || Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true };
        let square = || Node::path(NodeId(2), shapes::rectangle(Rect::new(20.0, 30.0, 60.0, 50.0)), Appearance::default_art());
        // A stroke drawn with a brush of this art.
        let draw = |d: &mut Document, art: Node| {
            let brush = Brush { name: "Resolved Dots".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) };
            let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
            appearance.stroke_mut().unwrap().brush = Some(brush.name.clone());
            vectorcraft_brush::store(d, &[brush]);
            let stroke = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)), appearance);
            let id = stroke.id;
            d.insert(Some(d.layers[0].id), 0, stroke).unwrap();
            id
        };
        // Whether a file is mounted, and whether the brushes are resolved for images.
        let resolved = |d: &Document| {
            let scoped = super::scoped_for_images(d, super::Which::All);
            (d.mounts_placed(vectorcraft_brush::brush_dependencies), scoped.map(|scoped| matches!(scoped, Cow::Owned(_))))
        };

        let mut d = Document::new(100.0, 100.0);
        let stroke = draw(&mut d, square());
        assert_eq!(resolved(&d), (false, None));
        d.node_mut(stroke).unwrap().appearance.effects.push(shadow());
        assert_eq!(resolved(&d), (false, Some(true)));

        let mut shadowed = square();
        shadowed.appearance.effects.push(shadow());
        let files = [("engine-file-brush-plain", 61, square(), None), ("engine-file-brush-shadow", 62, shadowed, Some(true))];
        for (key, bytes, art, scoped) in files {
            // Only the brush places the file.
            let (mut d, placed) = placing(key, bytes, Document::new(100.0, 100.0), vec![art]);
            d.remove(placed.id).unwrap();
            draw(&mut d, placed);
            assert_eq!(resolved(&d), (true, scoped), "{key}");
        }
    }

    #[test]
    fn a_file_inside_a_group_replaced_by_an_image_gets_no_baked_art() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeId, NodeKind};

        let mut art = Node::path(NodeId(2), shapes::rectangle(Rect::new(20.0, 30.0, 60.0, 50.0)), Appearance::default_art());
        art.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });
        let key = "engine-file-in-raster-group";
        let (mut d, placed) = placing(key, 58, Document::new(100.0, 100.0), vec![art]);
        let placed = d.remove(placed.id).unwrap();
        let mut group = Node::group(d.alloc_id(), vec![placed]);
        group.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
        d.insert(Some(d.layers[0].id), 0, group).unwrap();

        let flat = super::flatten_raster_effects(&d).unwrap();
        let (mut images, mut files) = (0, 0);
        flat.walk(|n| {
            images += usize::from(matches!(n.kind, NodeKind::Image(_)));
            files += usize::from(matches!(n.kind, NodeKind::PlacedDocument(_)));
        });
        assert_eq!((images, files), (1, 0));
        assert!(flat.baked_placed_art(key).is_none());
    }

    #[test]
    fn a_placed_file_object_with_a_high_id_keeps_its_warning() {
        use craft_geom::Affine;
        use vectorcraft_doc::{Document, ImageObject, Node, NodeId, NodeKind};

        fn prepare(doc: &mut Document, art: &Node, report: &mut super::FlattenReport) -> Option<Node> {
            let child = &art.children().unwrap()[0];
            let piece = Node::group(doc.alloc_id(), vec![]);
            let image = |scale| {
                Node::new(
                    NodeId(0),
                    NodeKind::Image(Box::new(ImageObject {
                        key: "effect".into(),
                        width: 10,
                        height: 10,
                        xf: Affine::scale(scale),
                        link: None,
                        placement: Default::default(),
                        pixels: None,
                    })),
                )
            };
            let checkpoint = report.checkpoint();
            report.record(doc, child, &image(1.0));
            report.record(doc, &piece, &image(2.0));
            report.attribute_since(checkpoint, child);
            report.attribute_since(checkpoint, art);
            None
        }

        let key = "engine-file-high-id";
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(20.0, 20.0, 60.0, 60.0));
        let child = Node::path(NodeId(1000), square, vectorcraft_doc::Appearance::default_art());
        let (mut d, _) = placing(key, 59, Document::new(100.0, 100.0), vec![child]);
        d.reserve_ids(100);
        d.raster_effects_ppi = 300.0;
        let second = vectorcraft_doc::Artboard { id: 2, rect: craft_geom::Rect::new(0.0, 200.0, 100.0, 300.0), ..d.artboards[0].clone() };
        d.artboards.push(second);
        let mounted = d.with_placed_art().into_owned();
        // The warnings of a PDF of one artboard: the file shows on the first.
        let warnings = |artboard: usize| {
            let mut report = super::FlattenReport::new(super::Which::All, &d);
            report.number_pieces_after(&mounted);
            let mut out = report.with_piece_ids(&mounted).expect("the file has an id that the document has not given out");
            assert!(super::placed_file_images(&mut out, &mut report, |_| true, prepare).is_empty());
            let opts = vectorcraft_pdf::PdfOptions { artboards: Some(vec![artboard]), ..Default::default() };
            super::keep_written_reductions(&mut report, &d, &mounted, &opts).unwrap();
            report.warnings()
        };
        let shown = warnings(0);
        assert!(matches!(&shown[..], [w] if w.contains("object 1000:") && w.contains("achieved 36.0 ppi")), "{shown:?}");
        assert_eq!(warnings(1), Vec::<String>::new());
    }

    /// Art that did not fit is warned of once, also beside the warning of a distorted Repeater.
    #[test]
    fn art_left_out_is_warned_of_beside_a_distorted_repeater() {
        use vectorcraft_render::effects::{ART_LEFT_OUT, REPEATER_UNDISTORTED};

        use super::{LeftOut, left_out_warnings};

        let now = LeftOut::so_far();
        let before = LeftOut { art: now.art.wrapping_sub(1), ..now };
        let warned = |before, given: &[&'static str]| left_out_warnings(before, given.iter().copied());
        assert_eq!(warned(before, &[REPEATER_UNDISTORTED]), [ART_LEFT_OUT]);
        assert_eq!(warned(before, &[ART_LEFT_OUT]), [""; 0]);
        assert_eq!(warned(now, &[]), [""; 0]);
    }

    /// An effect left incomplete is warned of once, also beside the warning of art left out: another
    /// object can have lost it.
    #[test]
    fn an_incomplete_effect_is_warned_of_once() {
        use vectorcraft_render::effects::{ART_LEFT_OUT, INCOMPLETE_EFFECTS};

        use super::{LeftOut, left_out_warnings};

        let now = LeftOut::so_far();
        let before = LeftOut { incomplete: now.incomplete.wrapping_sub(1), ..now };
        let warned = |before, given: &'static str| left_out_warnings(before, std::iter::once(given));
        assert_eq!(warned(before, ART_LEFT_OUT), [INCOMPLETE_EFFECTS]);
        assert_eq!(warned(before, INCOMPLETE_EFFECTS), [""; 0]);
        assert_eq!(warned(now, ART_LEFT_OUT), [""; 0]);
    }

    /// The image of a shadow on a wide brushed stroke is as large as its art, so it keeps the
    /// resolution asked for: the room for art at the star's points would take it past 64 Mpx.
    #[test]
    fn a_wide_brushed_strokes_shadow_keeps_its_resolution() {
        use craft_geom::{PathData, Point, SubPath};
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, Document, Effect, Node};

        let points: Vec<_> = (0..10)
            .map(|i| {
                let (sin, cos) = (f64::from(i) * 36.0).to_radians().sin_cos();
                Point::new(300.0, 300.0) + craft_geom::Vec2::new(cos, sin) * if i % 2 == 0 { 250.0 } else { 95.5 }
            })
            .collect();
        let mut doc = Document::new(600.0, 600.0);
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 60.0);
        ap.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
        ap.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });
        let star = Node::path(doc.alloc_id(), PathData::single(SubPath::polyline(&points, true)), ap);
        let art = vectorcraft_brush::expand(&doc, &star).unwrap().visual_bounds().unwrap();
        let (region, scale) = super::effect_region(&doc, &star, 300.0 / 72.0).unwrap();
        assert_eq!(scale, 300.0 / 72.0);
        assert!(region.union(art) == region, "{region:?} holds {art:?}");
    }

    /// Named frames keep their source identity only on the wrapper after raster preparation.
    fn named_raster_type_ids(stage: bool) {
        use craft_geom::{Point, Rect, shapes};
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, CharStyle, Document, Effect, Node, NodeId, TextKind, TextObject};

        for on_path in [false, true] {
            for row in [false, true] {
                let mut doc = Document::new(100.0, 100.0);
                let mut text = TextObject::point(Point::ZERO, "Type", CharStyle::default());
                let path = shapes::rectangle(Rect::new(10.0, 10.0, 80.0, 60.0));
                text.kind = if on_path { TextKind::OnPath { path, start: 0.0, end: None } } else { TextKind::Area { frame: path } };
                let mut frame = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
                if stage && row {
                    frame.items[0].effects_mut().push(Effect {
                        id: "blur.radial".into(),
                        params: json!({"amount": 4, "quality": "draft"}),
                        visible: true,
                    });
                }
                // Staging places a frame's Rasterize image; row effects are drawn into that image.
                let effects = if row && !stage { frame.items[0].effects_mut() } else { &mut frame.effects };
                if stage {
                    effects.push(Effect { id: "rasterize".into(), params: json!({"useDocumentResolution": false, "resolution": 72}), visible: true });
                    effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true });
                } else {
                    effects.push(Effect { id: "blur.radial".into(), params: json!({"amount": 4, "quality": "draft"}), visible: true });
                }
                text.type_path_paint = Some(Box::new(frame));
                let id = doc.alloc_id();
                let mut node = Node::new(id, NodeKind::Text(Box::new(text)));
                node.name = Some("NamedType".into());
                doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
                let before = doc.clone();
                let mut out = doc.clone();
                let mut report = super::FlattenReport::new(super::Which::Pixel { cmyk: false, filters: true }, &doc);
                report.knocked_out = doc.layers[0].knocks_out(doc.page_knockout);
                let source = doc.node(id).unwrap();
                let prepared = if stage { super::staged(&mut out, source, &mut report) } else { super::walk(&mut out, source, &mut report) }.unwrap();
                assert_eq!(prepared.id, id, "the wrapper retains the source identity");
                let mut ids = std::collections::HashSet::<NodeId>::new();
                let mut images = 0;
                let mut characters = 0;
                prepared.walk(&mut |n| {
                    assert!(ids.insert(n.id), "duplicate prepared ID {}; stage={stage}, on_path={on_path}, row={row}", n.id);
                    images += usize::from(matches!(n.kind, NodeKind::Image(_)));
                    characters += usize::from(matches!(n.kind, NodeKind::Text(_)));
                });
                assert!(images > 0 && characters > 0, "frame effects become images while characters remain text");
                let flat = super::flatten_pixel_effects(&doc).unwrap();
                let svg = vectorcraft_svg::export(&flat, &Default::default());
                assert!(svg.contains("<image") && svg.contains("<text"), "{svg}");
                assert!(svg.contains("id=\"NamedType\""), "the source name survives: {svg}");
                let mut ids = std::collections::HashSet::new();
                for attr in svg.split(" id=\"").skip(1) {
                    let id = attr.split('"').next().unwrap();
                    assert!(ids.insert(id), "duplicate SVG ID {id}: {svg}");
                }
                assert_eq!(doc, before, "preparation preserves the source");
            }
        }
    }

    #[test]
    fn named_raster_type_walk_has_unique_ids() {
        named_raster_type_ids(false);
    }

    #[test]
    fn named_raster_type_staged_has_unique_ids() {
        named_raster_type_ids(true);
    }

    /// The images that Transform effects place of the fills of an object fit in the limits as often in the
    /// art of its Rasterize image as on the object: two of three with 1,001 places each.
    #[test]
    fn the_art_of_a_rasterize_image_keeps_the_limits_on_the_images_of_its_fills() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, FillLayer, Node, NodeId};
        use vectorcraft_render::effects;

        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let mut n = Node::path(NodeId(9), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        let fill = AppearanceItem::Fill(FillLayer {
            effects: vec![effect("rasterize", json!({})), effect("distort.transform", json!({"moveH": 1, "copies": 1000}))],
            ..FillLayer::new(Paint::solid(Color::BLACK))
        });
        n.appearance.items = vec![fill; 3];
        n.appearance.effects = vec![effect("rasterize", json!({"addAround": 6}))];
        let placed = |n: &Node| {
            let group = effects::item_image_group(n).unwrap();
            group.children().unwrap().iter().filter(|c| effects::rasterize_stage(c).is_some()).count()
        };
        let (art, r, maps) = super::rasterize_effect_art(&Document::new(100.0, 100.0), &n).unwrap();
        assert!(art.appearance.effects.is_empty() && r.add_around == 6.0 && maps.is_none());
        assert_eq!((placed(&n), placed(&art)), (2, 2));
    }

    #[test]
    fn rasterized_copies_keep_their_pixel_grid_and_carried_shadows() {
        use craft_geom::{Affine, Point, Rect, shapes};
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, Document, Effect, Node};

        let mut d = Document::new(120.0, 80.0);
        d.raster_effects_ppi = 72.0;
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let square = shapes::rectangle(Rect::new(20.0, 20.0, 30.0, 30.0));
        let mut n = Node::path(d.alloc_id(), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        n.appearance.effects = vec![
            effect("stylize.dropShadow", json!({"x": 0, "y": 8, "blur": 0, "opacity": 50, "mode": "normal"})),
            effect("distort.transform", json!({"moveH": 35, "copies": 1})),
            effect("rasterize", json!({"antiAlias": "none", "background": "transparent", "clippingMask": false, "addAround": 3})),
            effect("distort.transform", json!({"moveH": 0.375})),
        ];
        let (stage, _) = vectorcraft_render::rasterize_stage(&d, &n).unwrap();
        let bounds = vectorcraft_render::effect_source_bounds(&d.symbol_boxes(), &stage).unwrap().inflate(3.0, 3.0);
        let id = n.id;
        d.insert(d.default_layer(), 0, n).unwrap();
        let mut report = super::FlattenReport::new(super::Which::All, &d);
        let flat = super::flatten(&d, &mut report).unwrap();
        let baked = flat.node(id).unwrap();
        assert!(baked.appearance.effects.is_empty());
        let NodeKind::Image(image) = &baked.kind else { panic!("expected one image of the copies") };
        let (width, height, pixels) = flat.image_blob(image).unwrap().rgba().unwrap();
        assert_eq!(image.xf, Affine::translate((bounds.x0 + 0.375, bounds.y0)));
        let whole = super::effects::Rasterize::whole_pixels;
        assert_eq!((f64::from(width), f64::from(height)), (whole(bounds.width()), whole(bounds.height())));
        let alpha_at = |point: Point| {
            let pixel = image.xf.inverse() * point;
            assert!(pixel.x >= 0.0 && pixel.y >= 0.0 && pixel.x < f64::from(width) && pixel.y < f64::from(height));
            pixels[4 * (pixel.y as usize * width as usize + pixel.x as usize) + 3]
        };
        for x in [25.375, 60.375] {
            assert_eq!(alpha_at(Point::new(x, 25.0)), 255);
            assert!((126..=129).contains(&alpha_at(Point::new(x, 35.0))), "one shadow at {x}");
        }
        assert_eq!(alpha_at(Point::new(42.375, 35.0)), 0);
    }

    /// The images that Transform effects place of all objects share a limit. An object whose placements do
    /// not fit is one image that holds its copies, and takes nothing from those after it.
    #[test]
    fn placed_images_share_a_limit() {
        use craft_geom::{Rect, shapes};
        use std::sync::Arc;
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeId};

        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let mut d = Document::new(400.0, 400.0);
        let layer = d.default_layer().unwrap();
        for (i, copies) in [4, 6, 3].into_iter().enumerate() {
            let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
            let mut n = Node::path(NodeId(900 + i as u64), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            n.appearance.effects = vec![effect("rasterize", json!({})), effect("distort.transform", json!({"moveH": 20, "copies": copies}))];
            d.insert(Some(layer), i, n).unwrap();
        }
        d.fix_next_id();
        let images = |room: usize| {
            let mut report = super::FlattenReport::new(super::Which::All, &d);
            report.placements_left = room;
            let flat = super::flatten(&d, &mut report).expect("the squares become images");
            let squares: &[Arc<Node>] = flat.node(layer).unwrap().children().unwrap();
            let found: Vec<_> = squares
                .iter()
                .map(|n| {
                    let mut images = 0;
                    n.walk(&mut |n| images += usize::from(matches!(n.kind, NodeKind::Image(_))));
                    (images, n.geometric_bounds().unwrap().width())
                })
                .collect();
            (found, report.placements_left)
        };
        // Each placement after the first adds an object.
        let (whole, left) = images(13);
        assert_eq!((whole.iter().map(|(n, _)| *n).collect::<Vec<_>>(), left), (vec![5, 7, 4], 0));
        let (short, left) = images(8);
        assert_eq!((short.iter().map(|(n, _)| *n).collect::<Vec<_>>(), left), (vec![5, 1, 4], 1));
        // The one image shows all the copies, with the 2 pt around them that `effect_region` adds.
        assert_eq!((whole[1].1, short[1].1), (130.0, 134.0));
    }

    /// A square in a new document that Rasterize makes an image of and Transform copies four times.
    fn placed_square() -> (vectorcraft_doc::Document, vectorcraft_doc::Node) {
        use craft_geom::{Rect, shapes};
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, Document, Effect, Node};

        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let mut d = Document::new(200.0, 100.0);
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut n = Node::path(d.alloc_id(), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        n.appearance.effects = vec![effect("rasterize", json!({})), effect("distort.transform", json!({"moveH": 20, "copies": 4}))];
        (d, n)
    }

    /// [`placed_square`] as an ellipse in a CMYK document. Its image has see-through corners, so it gets a mask.
    fn placed_ellipse() -> (vectorcraft_doc::Document, vectorcraft_doc::Node) {
        use craft_geom::{Rect, shapes};

        let (mut d, mut n) = placed_square();
        d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        n.appearance.effects[0].params = json!({"background": "transparent"});
        let vectorcraft_doc::NodeKind::Path { path, .. } = &mut n.kind else { panic!("expected a path") };
        *path = shapes::ellipse(Rect::new(0.0, 0.0, 10.0, 10.0));
        (d, n)
    }

    /// An image that cannot be made places no copies, so they take nothing from an expansion's limit.
    #[test]
    fn copies_of_an_image_that_cannot_be_made_take_nothing_from_the_limit() {
        let left_after = |ppi: f64| {
            let (mut d, n) = placed_square();
            d.raster_effects_ppi = ppi;
            let mut left = 100;
            let made = vectorcraft_doc::live::with_placement_work(&mut left, || {
                (super::rasterize_effect_image(&mut d, &n, false, None, &mut false).is_some(), 0)
            });
            (made.unwrap().0, left)
        };
        assert_eq!(left_after(72.0), (true, 96));
        // Rasterize takes at most 2400 pixels per inch.
        assert_eq!(left_after(5000.0), (false, 100));
    }

    /// The copies of an image that another object has already had made are refused like those of the first.
    #[test]
    fn copies_of_a_shared_image_are_refused_past_the_limit() {
        let (mut d, n) = placed_ellipse();
        let mut report = super::FlattenReport::new(super::Which::All, &d);
        let mut place = |report: &mut super::FlattenReport, left: &mut usize, refused: &mut bool| {
            let make = || (super::rasterize_effect_image(&mut d, &n, true, Some(report), refused), 0);
            vectorcraft_doc::live::with_placement_work(left, make).and_then(|(image, _)| image)
        };
        let mut left = 100;
        let first = place(&mut report, &mut left, &mut false).unwrap();
        let images = first.children().unwrap();
        assert_eq!(images.len(), 5);
        assert!(images[0].count_with_masks() > 1);
        // Four bare copies fit the report's budget, but their masks also count.
        report.placements_left = 4;
        let before = left;
        let mut refused = false;
        assert!(place(&mut report, &mut left, &mut refused).is_none());
        assert!(refused);
        assert_eq!(left, before, "nothing is placed");
    }

    /// Refusing the bare copies leaves the placement budget refused.
    #[test]
    fn copies_that_do_not_fit_without_masks_stay_refused() {
        use vectorcraft_doc::live::{reserve_placement_work, with_placement_work};

        let (mut d, n) = placed_square();
        let mut left = 3;
        let placed = with_placement_work(&mut left, || {
            let mut refused = false;
            assert!(super::rasterize_effect_image(&mut d, &n, false, None, &mut refused).is_none());
            assert!(!reserve_placement_work(|| 0));
            ((), 0)
        });
        assert_eq!(placed, None);
        assert_eq!(left, 3);
        assert!(d.images.is_empty());
    }

    /// The opacity masks of the images placed count toward an expansion's limit with the copies.
    #[test]
    fn copies_that_fit_without_their_masks_are_refused() {
        let placed_within = |room: usize| {
            let (mut d, n) = placed_ellipse();
            let mut left = room;
            let make = || (super::rasterize_effect_image(&mut d, &n, true, None, &mut false), 0);
            vectorcraft_doc::live::with_placement_work(&mut left, make).and_then(|(image, _)| image)
        };
        let whole = placed_within(100).unwrap();
        let one = whole.children().unwrap()[0].count_with_masks();
        assert!(one > 1, "each image has a mask");
        assert!(placed_within(4 * one).is_some());
        assert!(placed_within(4 * one - 1).is_none());
    }

    #[test]
    fn placed_image_fallback_keeps_gaps_transparent() {
        use craft_geom::{Point, Rect, shapes};
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::setup::Background;
        use vectorcraft_doc::{Appearance, Document, Effect, Node};

        for background in ["transparent", "white"] {
            let mut d = Document::new(120.0, 60.0);
            d.raster_effects_ppi = 72.0;
            d.raster_effects.background = Background::White;
            d.raster_effects.clipping_mask = false;
            d.raster_effects.color_model = super::RasterColorModel::Grayscale;
            let square = shapes::rectangle(Rect::new(20.0, 20.0, 30.0, 30.0));
            let mut n = Node::path(d.alloc_id(), square, Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0));
            let params =
                json!({"colorModel": super::RasterColorModel::Document.id(), "background": background, "clippingMask": false, "addAround": 4});
            n.appearance.effects = vec![
                Effect { id: "rasterize".into(), params, visible: true },
                Effect { id: "distort.transform".into(), params: json!({"moveH": 30, "copies": 2}), visible: true },
            ];
            let id = n.id;
            d.insert(d.default_layer(), 0, n).unwrap();
            let mut report = super::FlattenReport::new(super::Which::All, &d);
            report.placements_left = 1;
            let flat = super::flatten(&d, &mut report).unwrap();
            assert_eq!(flat.raster_effects, d.raster_effects);
            assert_eq!(report.placements_left, 1);
            let NodeKind::Image(im) = &flat.node(id).unwrap().kind else { panic!("expected one image of the copies") };
            let pixels = image::load_from_memory(&flat.image_blob(im).unwrap().bytes).unwrap().to_rgba8();
            let pixel_at = |x| {
                let p = im.xf.inverse() * Point::new(x, 25.0);
                pixels.get_pixel(p.x.floor() as u32, p.y.floor() as u32).0
            };
            assert_eq!(pixel_at(40.0)[3], 0, "gap with a {background} Rasterize background");
            assert_eq!(pixel_at(55.0), [255, 0, 0, 255], "copy with a {background} Rasterize background");
            if background == "white" {
                assert_eq!(pixel_at(18.0), [255; 4], "white padding inside the Rasterize image");
            } else {
                assert_eq!(pixel_at(18.0)[3], 0, "transparent padding inside the Rasterize image");
            }
        }
    }

    #[test]
    fn raster_preparation_drops_refused_clip_copies_in_an_opacity_mask() {
        use craft_geom::{Rect, Shape, shapes};
        use vectorcraft_doc::{Appearance, Document, Effect, Node, OpacityMask};

        let mut d = Document::new(100.0, 100.0);
        let area = Rect::new(0.0, 0.0, 10.0, 10.0);
        let mut clip = Node::path(d.alloc_id(), shapes::rectangle(area), Appearance::default());
        clip.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 1, "copies": 50}), visible: true });
        let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 70.0, 10.0)), Appearance::default_art());
        art.appearance.effects.push(Effect { id: "rasterize".into(), params: json!({}), visible: true });
        let mask = Node::new(d.alloc_id(), NodeKind::Group { children: vec![clip.into(), art.into()], clip: true });
        let mut n = Node::path(d.alloc_id(), shapes::rectangle(area), Appearance::default_art());
        n.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));

        let mut report = super::FlattenReport::new(super::Which::All, &d);
        report.art_left = report.art_left.with_added_objects(10);
        super::walk_mask(&mut d, &mut n, &mut report);
        let written = &n.extras().mask.as_ref().unwrap().art;
        let region = super::effects::clip_outline(written.clipping_path().unwrap()).unwrap().0.bounding_box();
        assert_eq!(region, area);
        assert!(!super::image_keys(written).is_empty());
    }

    #[test]
    fn masked_raster_placements_fall_back_when_the_full_cost_does_not_fit() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, ColorMode, Document, Effect, Node};

        let mut d = Document::new(200.0, 100.0);
        d.color_mode = ColorMode::Cmyk;
        let mut n = Node::path(
            d.alloc_id(),
            shapes::ellipse(Rect::new(10.0, 10.0, 20.0, 20.0)),
            Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), Paint::None, 0.0),
        );
        n.appearance.effects = vec![
            Effect { id: "rasterize".into(), params: json!({"background": "transparent"}), visible: true },
            Effect { id: "distort.transform".into(), params: json!({"moveH": 20, "copies": 4}), visible: true },
        ];
        let id = n.id;
        d.insert(d.default_layer(), 0, n).unwrap();
        let flattened = |room| {
            let mut report = super::FlattenReport::new(super::Which::All, &d);
            report.placements_left = room;
            let out = super::flatten(&d, &mut report).unwrap();
            (out, report.placements_left)
        };
        let (full, left) = flattened(12);
        assert_eq!(left, 0);
        let full = full.node(id).unwrap();
        assert_eq!(full.children().unwrap().len(), 5);
        assert_eq!(super::image_keys(full).len(), 2);

        let (short, left) = flattened(4);
        assert_eq!(left, 4);
        let written = short.node(id).unwrap();
        let mut images = 0;
        written.walk(&mut |n| images += usize::from(matches!(n.kind, NodeKind::Image(_))));
        assert_eq!(images, 1);
        assert!(written.geometric_bounds().unwrap().width() >= full.geometric_bounds().unwrap().width());
        assert_eq!(short.images.keys().cloned().collect::<std::collections::BTreeSet<_>>(), super::image_keys(written));
    }

    #[test]
    fn raster_staging_preserves_random_type_geometry() {
        use craft_geom::{Point, Rect, shapes};
        use std::sync::Arc;
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, CharStyle, Document, Effect, Node, TextKind, TextObject};

        for clipping in [false, true] {
            let mut doc = Document::new(400.0, 200.0);
            let mut text = TextObject::point(Point::ZERO, "H", CharStyle::default());
            // ClipPaint selects its unclipped stroke branch from character paint.
            if clipping {
                text.runs[0].style.stroke = Paint::solid(Color::BLACK);
                text.runs[0].style.stroke_width = 1.0;
            }
            text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(30.0, 30.0, 100.0, 100.0)) };
            let red = Paint::solid(Color::from_hex("#ff0000").unwrap());
            // A clipping frame's fill is covered by its members; its stroke paints above them.
            let mut frame = Appearance::basic(red.clone(), if clipping { red } else { Paint::None }, if clipping { 4.0 } else { 0.0 });
            frame.effects = vec![
                Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true },
                Effect { id: "distort.transform".into(), params: json!({"moveH": 120, "moveV": 30, "random": true}), visible: true },
            ];
            text.type_path_paint = Some(Box::new(frame));
            let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
            let art = if clipping {
                let blue = Node::path(
                    doc.alloc_id(),
                    shapes::rectangle(Rect::new(0.0, 0.0, 240.0, 200.0)),
                    Appearance::basic(Paint::solid(Color::from_hex("#0000ff").unwrap()), Paint::None, 0.0),
                );
                Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(text), Arc::new(blue)], clip: true })
            } else {
                text
            };
            if clipping {
                assert!(super::separate_raster_type_clip(&art, super::Which::All).is_some(), "the fixture exercises clipping-type separation");
            }
            let root = doc.layers[0].id;
            doc.insert(Some(root), 0, art).unwrap();
            let baseline = super::flatten_raster_effects(&doc).unwrap();
            let mut trigger = Node::path(
                doc.alloc_id(),
                shapes::rectangle(Rect::new(320.0, 20.0, 350.0, 50.0)),
                Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
            );
            trigger.appearance.effects = vec![
                Effect { id: "rasterize".into(), params: json!({"useDocumentResolution": false, "resolution": 72}), visible: true },
                Effect { id: "distort.transform".into(), params: json!({"moveV": 10}), visible: true },
            ];
            doc.insert(Some(root), 1, trigger).unwrap();
            let before = doc.clone();
            let staged = super::flatten_raster_effects(&doc).unwrap();
            let pixels = |d: &Document| vectorcraft_render::Renderer::new().render(d, 400, 200, craft_geom::Affine::IDENTITY, &Default::default());
            let a = pixels(&baseline);
            let b = pixels(&staged);
            let mut red = 0;
            for y in 0..200 {
                for x in 0..260 {
                    let expected = a.pixel(x, y);
                    red += usize::from(expected[0] > expected[2]);
                    assert_eq!(b.pixel(x, y), expected, "unrelated staging moved frame art at {x},{y}; clipping={clipping}");
                }
            }
            assert!(red > 0, "the random frame paints visible artwork; clipping={clipping}");
            let mut ids = std::collections::HashSet::new();
            for layer in &staged.layers {
                vectorcraft_doc::swatches::walk_with_masks(layer, &mut |n| assert!(ids.insert(n.id), "duplicate final ID {}", n.id));
            }
            assert_eq!(doc, before, "export preparation preserves its source");
        }
    }

    #[test]
    fn raster_type_clip_walk_preserves_glyphs_and_frame() {
        for (layer, mask) in [(false, false), (true, false), (false, true)] {
            let doc = type_clip_fixture(layer, mask, false, true);
            let mut out = doc.clone();
            let mut report = super::FlattenReport::new(super::Which::All, &doc);
            report.knocked_out = doc.page_knockout;
            out.layers = doc.layers.iter().map(|n| std::sync::Arc::new(super::walk(&mut out, n, &mut report).unwrap())).collect();
            assert_type_clip_art(&doc, &out);
            let pdf = super::export_pdf(&doc, &Default::default()).unwrap();
            let exported = vectorcraft_pdf::import(&pdf).unwrap();
            assert_type_clip_art(&doc, &exported);
        }
    }

    #[test]
    fn raster_type_clip_staged_preserves_glyphs_and_frame() {
        for (layer, mask) in [(false, false), (true, false), (false, true)] {
            let doc = type_clip_fixture(layer, mask, true, true);
            let mut report = super::FlattenReport::new(super::Which::All, &doc);
            let out = super::staged_document(&doc, &mut report).unwrap();
            assert_type_clip_art(&doc, &out);
            let pdf = super::export_pdf(&doc, &Default::default()).unwrap();
            assert_type_clip_art(&doc, &vectorcraft_pdf::import(&pdf).unwrap());
        }
    }

    /// The images of the members of a recolored group are made before its own Rasterize image, which holds
    /// them where the group's Transform effect puts them.
    #[test]
    fn a_recolored_group_keeps_its_own_rasterize_when_its_members_become_images() {
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Document, Effect, Node};
        use vectorcraft_render::effects;

        let mut doc = Document::new(100.0, 100.0);
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 30.0, 30.0));
        let stage = vec![
            Effect { id: "rasterize".into(), params: json!({}), visible: true },
            Effect { id: "distort.transform".into(), params: json!({"rotate": 45}), visible: true },
        ];
        let mut member = Node::path(doc.alloc_id(), square, Appearance::default_art());
        member.appearance.effects = stage.clone();
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(member)]);
        group.appearance.effects = stage;
        group.appearance.effects.push(Effect { id: "addon.color.invert".into(), params: json!({}), visible: true });
        assert!(effects::rasterize_stage(&group).is_none());

        let mut report = super::FlattenReport::new(super::Which::All, &doc);
        let mut budget = report.live_raster;
        budget.images = 1;
        super::reserve_stage_images(&doc, &group, 1, None, &mut budget).unwrap();
        assert_eq!(budget.images, 0);
        doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
        let out = super::staged_document(&doc, &mut report).unwrap();
        let group = &out.layers[0].children().unwrap()[0];
        let (mut own, mut images) = (vec![], 0);
        group.walk(&mut |n| {
            own.extend(n.appearance.effects.iter().filter(|e| e.visible).map(|e| e.id.clone()));
            images += usize::from(matches!(n.kind, NodeKind::Image(_)));
        });
        assert_eq!((own, images), (vec!["rasterize".to_string()], 1));
    }

    /// The groups in the art of a symbol keep their color adjustments when an instance changes a part of
    /// that art, so that the changed part is recolored too. Otherwise the group is recolored before its
    /// images are made.
    #[test]
    fn a_symbol_with_changed_parts_keeps_its_adjusted_groups() {
        use vectorcraft_doc::Document;
        use vectorcraft_render::effects;

        for changed in [true, false] {
            let mut doc = Document::new(100.0, 100.0);
            let instance = instance_of_an_adjusted_symbol(&mut doc, changed);
            doc.insert(Some(doc.layers[0].id), 0, instance).unwrap();

            let mut report = super::FlattenReport::new(super::Which::All, &doc);
            let out = super::staged_document(&doc, &mut report).unwrap();
            let art = &out.symbols[0].art;
            assert_eq!(effects::has_adjustment(art), changed);
            assert!(matches!(art.children().unwrap()[0].kind, NodeKind::Image(_)), "changed: {changed}");
            // The adjustment recolors the changed art, and not the image in it.
            let shown = &out.layers[0].children().unwrap()[0];
            assert_eq!(matches!(shown.kind, NodeKind::Group { .. }), changed);
            assert_eq!((images_and_effects(shown).0, adjusted_containers(shown)), (usize::from(changed), 0), "changed: {changed}");
        }
    }

    /// An instance that changes a part of its symbol counts in a placed file and in the art of a brush too: the
    /// adjusted group in the symbol stays live for it.
    #[test]
    fn instances_in_placed_files_and_brush_art_keep_the_changed_parts_of_their_symbol() {
        use vectorcraft_brush::{Brush, BrushKind, Scatter};
        use vectorcraft_doc::Document;

        for (bytes, changed) in [(71, true), (72, false)] {
            let mut file = Document::new(100.0, 100.0);
            let instance = instance_of_an_adjusted_symbol(&mut file, changed);
            let (placed, _) = placing(&format!("engine-changed-parts-{changed}"), bytes, file.clone(), vec![instance.clone()]);
            let kind = BrushKind::Scatter(Scatter { art: instance, ..Default::default() });
            vectorcraft_brush::store(&mut file, &[Brush { name: "Dots".into(), kind }]);
            for (what, doc) in [("a placed file", placed), ("a brush", file)] {
                let mut report = super::FlattenReport::new(super::Which::All, &doc);
                let out = super::staged_document(&doc, &mut report).unwrap();
                let symbol = out.symbols.iter().find(|s| s.name.ends_with('S')).expect("the symbol of the instance");
                assert_eq!(vectorcraft_render::effects::has_adjustment(&symbol.art), changed, "{what}, changed: {changed}");
            }
        }
    }

    /// An instance of a new symbol of `doc`, a group with Invert that holds a square with a turned Rasterize
    /// image and a plain square. With `changed`, the instance gives the plain square another fill.
    fn instance_of_an_adjusted_symbol(doc: &mut vectorcraft_doc::Document, changed: bool) -> vectorcraft_doc::Node {
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Effect, Node, Symbol, SymbolOverride};

        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 30.0, 30.0));
        let mut turned = Node::path(doc.alloc_id(), square.clone(), Appearance::default_art());
        turned.appearance.effects = vec![
            Effect { id: "rasterize".into(), params: json!({}), visible: true },
            Effect { id: "distort.transform".into(), params: json!({"rotate": 45}), visible: true },
        ];
        let plain = Node::path(doc.alloc_id(), square, Appearance::default_art());
        let mut art = Node::group(doc.alloc_id(), vec![Arc::new(turned), Arc::new(plain)]);
        art.appearance.effects.push(Effect { id: "addon.color.invert".into(), params: json!({}), visible: true });
        doc.symbols.push(Symbol { dynamic: true, name: "S".into(), art: Arc::new(art) });
        let mut instance = instance_of(doc, "S");
        if changed {
            let fill = Some(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK));
            instance.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![1], fill, ..Default::default() }];
        }
        instance
    }

    /// How many images `n` holds, and the ids of the effects in it.
    fn images_and_effects(n: &vectorcraft_doc::Node) -> (usize, Vec<String>) {
        let (mut images, mut ids) = (0, vec![]);
        n.walk(&mut |c| {
            images += usize::from(matches!(c.kind, NodeKind::Image(_)));
            ids.extend(c.appearance.effects.iter().map(|e| e.id.clone()));
        });
        (images, ids)
    }

    /// How many objects in `n` have a color adjustment.
    fn adjusted_containers(n: &vectorcraft_doc::Node) -> usize {
        let mut found = 0;
        n.walk(&mut |c| found += usize::from(vectorcraft_render::effects::has_adjustment(c)));
        found
    }

    /// An instance of symbol `name` in place.
    fn instance_of(doc: &mut vectorcraft_doc::Document, name: &str) -> vectorcraft_doc::Node {
        let kind = NodeKind::SymbolInstance { symbol: name.into(), xf: craft_geom::Affine::IDENTITY };
        vectorcraft_doc::Node::new(doc.alloc_id(), kind)
    }

    /// An instance of a symbol with a group whose effects reshape an image that moves is staged as the group
    /// of its art, also through a symbol that shows the other. A group that only moves its image stays in the
    /// symbol, which keeps the effect for its instances.
    #[test]
    fn an_instance_applies_the_effects_of_groups_in_its_symbol_before_the_images() {
        use std::sync::Arc;
        use vectorcraft_doc::{Effect, Node, Symbol};

        for (id, params, placed) in [
            ("path.offsetPath", json!({"offset": 5}), true),
            (super::effects::CROP_MARKS, json!({}), true),
            ("distort.transform", json!({"moveH": 5}), false),
        ] {
            for nested in [false, true] {
                let (mut doc, turned) = turned_square();
                let mut art = Node::group(doc.alloc_id(), vec![Arc::new(turned)]);
                art.appearance.effects.push(Effect { id: id.into(), params: params.clone(), visible: true });
                doc.symbols.push(Symbol { dynamic: false, name: "Inner".into(), art: Arc::new(art) });
                let inner = instance_of(&mut doc, "Inner");
                let outer = Node::group(doc.alloc_id(), vec![Arc::new(inner)]);
                doc.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(outer) });
                let shown = instance_of(&mut doc, if nested { "Outer" } else { "Inner" });
                doc.insert(Some(doc.layers[0].id), 0, shown).unwrap();

                let mut report = super::FlattenReport::new(super::Which::All, &doc);
                let out = super::effects::evaluating_before_raster(|| super::staged_document(&doc, &mut report)).unwrap();
                let shown = &out.layers[0].children().unwrap()[0];
                assert_eq!(matches!(shown.kind, NodeKind::Group { .. }), placed, "{id}, nested: {nested}");
                assert_eq!(images_and_effects(shown), (usize::from(placed), vec![]), "{id}, nested: {nested}");
                assert!(images_and_effects(&out.symbols[0].art).1.contains(&id.to_string()), "{id} stays live in the symbol");
                assert!(report.placed_symbols.is_empty());
            }
        }
    }

    /// Without room for its images, an instance whose symbol has a group that reshapes them shows the
    /// images in the symbol, and is recorded for the warning.
    #[test]
    fn an_instance_past_the_image_limit_shows_the_images_of_its_symbol() {
        use std::sync::Arc;
        use vectorcraft_doc::{Effect, Node, Symbol};

        let (mut doc, turned) = turned_square();
        let mut art = Node::group(doc.alloc_id(), vec![Arc::new(turned)]);
        art.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true });
        doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
        let instance = instance_of(&mut doc, "S");
        for (room, placed) in [(0, false), (1, true)] {
            let mut report = super::FlattenReport::new(super::Which::All, &doc);
            report.symbols = super::StagedSymbols::of(super::Target::of(&doc, &report), &Default::default());
            report.live_raster.images = room;
            let staged = super::staged(&mut doc.clone(), &instance, &mut report);
            assert_eq!(staged.is_some(), placed, "room for {room} images");
            assert_eq!(report.checkpoint(), (0, 0, usize::from(!placed)));
        }
    }

    /// The width that `n` covers.
    fn drawn_width(n: &vectorcraft_doc::Node) -> f64 {
        n.visual_bounds().unwrap().width()
    }

    /// Offset Path on a group reshapes the path of an image that moves in a symbol its member shows, itself or
    /// through another symbol, as it does for a member that is no instance: for a group on a layer and for one in
    /// a symbol. The image in the symbol keeps its size. The effects of a group with a Pathfinder effect are
    /// evaluated too. Transform moves the instance as a whole, and a hidden member needs no image.
    #[test]
    fn a_group_reshapes_the_images_in_the_symbols_it_shows() {
        use std::sync::Arc;
        use vectorcraft_doc::{Effect, Node, Symbol};

        let staged = |id: &str, member: &str, in_symbol: bool| {
            let (mut doc, turned) = turned_square();
            doc.symbols.push(Symbol { dynamic: false, name: "Inner".into(), art: Arc::new(turned.clone()) });
            let inner = instance_of(&mut doc, "Inner");
            doc.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(inner) });
            let mut shown = match member {
                "path" => turned,
                "two symbols" => instance_of(&mut doc, "Outer"),
                _ => instance_of(&mut doc, "Inner"),
            };
            shown.visible = member != "hidden";
            let params = if id == "distort.transform" { json!({"moveH": 5}) } else { json!({"offset": 5}) };
            let mut object = Node::group(doc.alloc_id(), vec![Arc::new(shown)]);
            object.appearance.effects.push(Effect { id: id.into(), params, visible: true });
            if in_symbol {
                doc.symbols.push(Symbol { dynamic: false, name: "Group".into(), art: Arc::new(object) });
                object = instance_of(&mut doc, "Group");
            }
            doc.insert(Some(doc.layers[0].id), 0, object).unwrap();
            let mut report = super::FlattenReport::new(super::Which::All, &doc);
            let out = super::effects::evaluating_before_raster(|| super::staged_document(&doc, &mut report)).unwrap();
            assert_eq!(report.checkpoint(), (0, 0, 0), "{id}, {member}");
            assert!(report.placed_symbols.is_empty(), "{id}, {member}");
            out
        };
        for in_symbol in [false, true] {
            let direct = drawn_width(&staged("path.offsetPath", "path", in_symbol).layers[0]);
            for member in ["symbol", "two symbols"] {
                let out = staged("path.offsetPath", member, in_symbol);
                let object = &out.layers[0].children().unwrap()[0];
                assert_eq!(images_and_effects(object), (1, vec![]), "{member}, in a symbol: {in_symbol}");
                let (width, alone) = (drawn_width(object), drawn_width(&out.symbols[0].art));
                assert!((width - direct).abs() < 1.0, "{member}, in a symbol: {in_symbol}, {width} wide and not {direct}");
                assert!(width > alone + 10.0, "{member}, in a symbol: {in_symbol}, {width} wide beside {alone}");
            }
        }
        let (_, left) = images_and_effects(&staged("pathfinder.add", "symbol", false).layers[0]);
        assert!(!left.iter().any(|id| id == "pathfinder.add"), "{left:?}");
        for (id, member) in [("distort.transform", "symbol"), ("path.offsetPath", "hidden")] {
            let out = staged(id, member, false);
            assert_eq!(images_and_effects(&out.layers[0]), (0, vec![id.to_string()]), "{id}, {member}");
        }
    }

    /// Without room for the images in the symbol that its member shows, a group with Offset Path, also one with a
    /// color adjustment, stays as it is, and is recorded once for the warning.
    #[test]
    fn a_group_past_the_image_limit_keeps_the_symbols_it_shows() {
        use std::sync::Arc;
        use vectorcraft_doc::{Effect, Node, Symbol};

        let (mut doc, turned) = turned_square();
        doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(turned) });
        let mut group = Node::group(doc.alloc_id(), vec![]);
        group.children_mut().unwrap().push(Arc::new(instance_of(&mut doc, "S")));
        group.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true });
        group.appearance.effects.push(Effect { id: "addon.color.invert".into(), params: json!({}), visible: false });
        for (room, left, adjusted) in [(0, 0, false), (1, 0, false), (3, 2, false), (0, 0, true), (3, 2, true)] {
            group.appearance.effects[1].visible = adjusted;
            let mut report = super::FlattenReport::new(super::Which::All, &doc);
            report.symbols = super::StagedSymbols::of(super::Target::of(&doc, &report), &Default::default());
            report.live_raster.images = room;
            let staged = super::staged(&mut doc.clone(), &group, &mut report);
            assert_eq!(staged.is_some(), room > 0, "room for {room} images");
            assert_eq!(report.checkpoint(), (0, 0, usize::from(room == 0)), "room for {room} images");
            assert_eq!(report.live_raster.images, left, "room for {room} images");
        }
    }

    /// Past the image limit, Offset Path still reshapes the image of a direct member, with or without
    /// Invert Colors. The symbol instance keeps its original mark and uses the symbol's image. With Invert
    /// Colors around it, the recolored art of the symbol takes its place.
    #[test]
    fn a_group_past_the_image_limit_still_reshapes_its_direct_image() {
        use std::sync::Arc;
        use vectorcraft_doc::{Effect, Node, Symbol};

        let (mut doc, turned) = turned_square();
        doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(turned.clone()) });
        let member = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: craft_geom::Affine::translate((50.0, 0.0)) });
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(turned.clone()), Arc::new(member)]);
        group.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true });

        let alone = super::staged(&mut doc.clone(), &turned, &mut super::FlattenReport::new(super::Which::All, &doc)).unwrap();
        for inverted in [false, true] {
            let around: Option<Arc<[String]>> = inverted.then(|| Arc::from(["Around".to_string()]));
            Arc::make_mut(&mut group.children_mut().unwrap()[1]).extras_mut().inside_symbols.clone_from(&around);
            if inverted {
                group.appearance.effects.push(Effect { id: "addon.color.invert".into(), params: json!({}), visible: true });
            }
            let mut report = super::FlattenReport::new(super::Which::All, &doc);
            report.symbols = super::StagedSymbols::of(super::Target::of(&doc, &report), &Default::default());
            report.live_raster.images = 0;
            let mut out = doc.clone();
            let staged = super::staged(&mut out, &group, &mut report).unwrap();
            let [direct, instance] = staged.children().unwrap().as_slice() else { panic!("expected two members") };
            assert!(drawn_width(direct) > drawn_width(&alone) + 10.0);
            if inverted {
                // The recolored art of the instance keeps its effects live, which is a fallback of its own.
                assert_eq!(report.checkpoint(), (0, 0, 2));
                assert_eq!(images_and_effects(&staged), (1, vec!["rasterize".to_string(), "distort.transform".to_string()]));
                assert!(matches!(&instance.kind, NodeKind::Group { .. }));
            } else {
                assert_eq!(report.checkpoint(), (0, 0, 1));
                assert_eq!(images_and_effects(&staged), (1, vec![]));
                assert!(matches!(&instance.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "S"));
                assert_eq!(instance.extras().inside_symbols, around);
            }

            out.insert(Some(out.layers[0].id), 0, staged).unwrap();
            for x in [20.0, 70.0] {
                let area = craft_geom::Rect::new(x, 20.0, x + 1.0, 21.0);
                let drawn = vectorcraft_render::Renderer::new().render_region(&out, area, 1.0, false);
                assert_eq!((drawn.pixels[0] < 128, drawn.pixels[3]), (inverted, 255), "at {x}");
            }
        }
    }

    /// Past the image limit, a group with Offset Path stays live for the bake when type in it also shows a
    /// symbol with an image that moves: only instances can stay in place in its art. Its direct member is one
    /// image, and the fallback is recorded once.
    #[test]
    fn a_group_past_the_image_limit_that_shows_a_moving_image_inline_keeps_its_effects_live() {
        use std::sync::Arc;
        use vectorcraft_doc::{Effect, Node, Symbol};

        let (mut doc, turned) = turned_square();
        doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(turned.clone()) });
        let text = type_showing(&mut doc, "S");
        let instance = instance_of(&mut doc, "S");
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(turned), Arc::new(instance), Arc::new(text)]);
        group.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true });

        let mut report = super::FlattenReport::new(super::Which::All, &doc);
        report.symbols = super::StagedSymbols::of(super::Target::of(&doc, &report), &Default::default());
        report.live_raster.images = 0;
        let staged = super::staged(&mut doc, &group, &mut report).unwrap();
        assert_eq!(report.checkpoint(), (0, 0, 1));
        assert_eq!(images_and_effects(&staged), (1, vec!["path.offsetPath".to_string()]));
        let [_, instance, text] = staged.children().unwrap().as_slice() else { panic!("expected three members") };
        assert!(matches!(&instance.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "S"));
        assert_eq!(super::effects::inline_symbols(text).collect::<Vec<_>>(), ["S"]);
    }

    /// Past the image limit, Trap and Offset Path stay live for the bake, and the fallback is recorded once.
    #[test]
    fn a_group_past_the_image_limit_keeps_its_pathfinder_effects_live() {
        use std::sync::Arc;
        use vectorcraft_doc::{Effect, Node, Symbol};

        let (mut doc, turned) = turned_square();
        doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(turned.clone()) });
        let member = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: craft_geom::Affine::translate((10.0, 0.0)) });
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(turned), Arc::new(member)]);
        group.appearance.effects.extend([
            Effect { id: "pathfinder.trap".into(), params: json!({"thickness": 1}), visible: true },
            Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true },
        ]);

        let mut report = super::FlattenReport::new(super::Which::All, &doc);
        report.symbols = super::StagedSymbols::of(super::Target::of(&doc, &report), &Default::default());
        report.live_raster.images = 0;
        let staged = super::staged(&mut doc, &group, &mut report).unwrap();
        assert_eq!(images_and_effects(&staged).0, 1);
        assert_eq!(staged.appearance.effects, group.appearance.effects);
        assert_eq!(report.checkpoint(), (0, 0, 1));
    }

    /// A group with Offset Path in a symbol, which holds an image that moves and shows a symbol with another,
    /// needs room for those two images and no more.
    #[test]
    fn a_group_in_a_symbol_counts_each_image_in_it_once() {
        use std::sync::Arc;
        use vectorcraft_doc::{Effect, Node, Symbol};

        let (mut doc, turned) = turned_square();
        doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(turned.clone()) });
        let member = instance_of(&mut doc, "S");
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(turned), Arc::new(member)]);
        group.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true });
        doc.symbols.push(Symbol { dynamic: false, name: "Around".into(), art: Arc::new(group) });
        let instance = instance_of(&mut doc, "Around");
        for (room, fallbacks) in [(1, 1), (2, 0)] {
            let mut report = super::FlattenReport::new(super::Which::All, &doc);
            report.symbols = super::StagedSymbols::of(super::Target::of(&doc, &report), &Default::default());
            report.live_raster.images = room;
            let staged = super::staged(&mut doc.clone(), &instance, &mut report).unwrap();
            assert_eq!(report.checkpoint(), (0, 0, fallbacks), "room for {room} images");
            assert_eq!(report.live_raster.images, 0, "room for {room} images");
            assert_eq!(images_and_effects(&staged), (room, vec![]), "room for {room} images");
        }
    }

    /// Invert Colors on a group with Offset Path recolors the art that the effect makes of the symbol its member
    /// shows, on the canvas and in the export: the white square is black.
    #[test]
    fn a_group_recolors_the_art_it_reshapes_of_the_symbols_it_shows() {
        use std::sync::Arc;
        use vectorcraft_doc::{Document, Effect, Node, Symbol};

        // Whether the pixel in the middle of the square is dark, and its opacity.
        let middle = |d: &Document| {
            let area = craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0);
            let drawn = vectorcraft_render::Renderer::new().render_region(d, area, 1.0, false);
            let at = (20 * 100 + 20) * 4;
            (drawn.pixels[at] < 128, drawn.pixels[at + 3])
        };
        for inverted in [false, true] {
            let (mut doc, turned) = turned_square();
            doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(turned) });
            let member = instance_of(&mut doc, "S");
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(member)]);
            group.appearance.effects = vec![
                Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true },
                Effect { id: "addon.color.invert".into(), params: json!({}), visible: inverted },
            ];
            doc.insert(Some(doc.layers[0].id), 0, group).unwrap();

            let flat = super::flatten_raster_effects(&doc).unwrap();
            let object = &flat.layers[0].children().unwrap()[0];
            assert_eq!((images_and_effects(object).0, adjusted_containers(object)), (1, 0), "inverted: {inverted}");
            for (shown, d) in [("the canvas", &doc), ("the export", &flat)] {
                assert_eq!(middle(d), (inverted, 255), "inverted: {inverted}, {shown}");
            }
        }
    }

    /// Offset Path on a symbol instance reshapes the path of the image that moves in its symbol, on a layer and
    /// in the art of another symbol, and the finished document has no live art.
    #[test]
    fn an_instance_reshapes_the_images_in_its_symbol() {
        use std::sync::Arc;
        use vectorcraft_doc::{Effect, Symbol};

        for nested in [false, true] {
            let widths = [false, true].map(|visible| {
                let (mut doc, turned) = turned_square();
                doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(turned) });
                let mut object = instance_of(&mut doc, "S");
                object.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible });
                if nested {
                    doc.symbols.push(Symbol { dynamic: false, name: "Around".into(), art: Arc::new(object) });
                    object = instance_of(&mut doc, "Around");
                }
                doc.insert(Some(doc.layers[0].id), 0, object).unwrap();

                let flat = super::flatten_raster_effects(&doc).unwrap();
                assert_eq!(flat.symbols.len(), doc.symbols.len(), "nested: {nested}, visible: {visible}");
                let object = &flat.layers[0].children().unwrap()[0];
                assert_eq!(images_and_effects(object).0, usize::from(visible), "nested: {nested}, visible: {visible}");
                drawn_width(if visible { object } else { &flat.symbols[0].art })
            });
            assert!(widths[1] > widths[0] + 10.0, "nested: {nested}, {widths:?}");
        }
    }

    /// A symbol instance, or a repeat of one, with Offset Path shows the live art of the symbol to the effect, also
    /// with an opacity mask that holds an image that moves. With Transform it shows the symbol.
    #[test]
    fn an_object_shows_the_live_art_of_its_symbols_to_its_effects() {
        use std::sync::Arc;
        use vectorcraft_doc::{Effect, Node, OpacityMask, RepeatSpec, Symbol};

        for (repeated, masked, id) in [
            (true, false, "path.offsetPath"),
            (true, false, "distort.transform"),
            (false, false, "distort.transform"),
            (false, false, "path.offsetPath"),
            (false, true, "path.offsetPath"),
        ] {
            let (mut doc, turned) = turned_square();
            doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(turned.clone()) });
            let mut object = instance_of(&mut doc, "S");
            if repeated {
                let grid = RepeatSpec::grid(vec![Arc::new(object)], 40.0, 40.0);
                object = Node::new(doc.alloc_id(), NodeKind::Repeat(grid));
            }
            if masked {
                object.extras_mut().mask = Some(Box::new(OpacityMask::new(turned, true)));
            }
            object.appearance.effects.push(Effect { id: id.into(), params: json!({}), visible: true });

            let mut report = super::FlattenReport::new(super::Which::All, &doc);
            report.symbols = super::StagedSymbols::of(super::Target::of(&doc, &report), &Default::default());
            let staged = super::staged(&mut doc, &object, &mut report).unwrap_or(object);
            let instance = if repeated { &staged.children().unwrap()[0] } else { &staged };
            let NodeKind::SymbolInstance { symbol, .. } = &instance.kind else { panic!("the instance stays") };
            let case = format!("repeated: {repeated}, masked: {masked}, {id}");
            assert_eq!(report.symbols.is_live_art(symbol), id == "path.offsetPath", "{case}");
            let mask = staged.extras().mask.as_ref().map(|m| images_and_effects(&m.art).0);
            assert_eq!(mask, masked.then_some(1), "{case}");
        }
    }

    /// Offset Path in a repeat reshapes the path of the image that moves in a symbol: on a group around an
    /// instance of the symbol, in the art of another symbol, or on the instance. The repeat is on a layer or in a
    /// symbol, and each of its two cells gets one image.
    #[test]
    fn a_repeat_reshapes_the_images_in_the_symbols_its_members_show() {
        use std::sync::Arc;
        use vectorcraft_doc::{Effect, Node, RepeatKind, RepeatSpec, Symbol};

        let image_widths = |n: &Node| {
            let mut widths = vec![];
            n.walk(&mut |c| widths.extend(matches!(c.kind, NodeKind::Image(_)).then(|| drawn_width(c))));
            widths
        };
        for (member, in_symbol) in [("group", false), ("group", true), ("symbol with the group", false), ("instance", false), ("instance", true)] {
            let (mut doc, turned) = turned_square();
            doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(turned) });
            let mut cell = instance_of(&mut doc, "S");
            if member != "instance" {
                cell = Node::group(doc.alloc_id(), vec![Arc::new(cell)]);
            }
            cell.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true });
            if member == "symbol with the group" {
                doc.symbols.push(Symbol { dynamic: false, name: "Group".into(), art: Arc::new(cell) });
                cell = instance_of(&mut doc, "Group");
            }
            let mut repeat = RepeatSpec::grid(vec![Arc::new(cell)], 40.0, 40.0);
            let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("a grid repeat") };
            (*rows, *cols) = (1, 2);
            let mut object = Node::new(doc.alloc_id(), NodeKind::Repeat(repeat));
            if in_symbol {
                doc.symbols.push(Symbol { dynamic: false, name: "Around".into(), art: Arc::new(object) });
                object = instance_of(&mut doc, "Around");
            }
            doc.insert(Some(doc.layers[0].id), 0, object).unwrap();

            let flat = super::flatten_raster_effects(&doc).unwrap();
            let case = format!("{member}, in a symbol: {in_symbol}");
            let alone = drawn_width(&flat.symbols[0].art);
            let widths = image_widths(&flat.layers[0]);
            assert_eq!(widths.len(), 2, "{case}");
            for width in widths {
                assert!(width > alone + 10.0, "{case}: {width} wide beside {alone}");
            }
        }
    }

    /// A blend with two keys can show a hidden one in its steps, so a hidden group that reshapes the image in a
    /// symbol makes it a group of the objects it draws. A blend with that key alone draws nothing of it.
    #[test]
    fn a_blend_with_a_hidden_key_that_reshapes_a_symbol_becomes_a_group() {
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec, Effect, Node, Symbol};

        for beside in [false, true] {
            let (mut doc, turned) = turned_square();
            doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(turned) });
            let instance = instance_of(&mut doc, "S");
            let mut key = Node::group(doc.alloc_id(), vec![Arc::new(instance)]);
            key.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true });
            key.visible = false;
            let mut children = vec![Arc::new(key)];
            if beside {
                let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(60.0, 10.0, 80.0, 30.0));
                children.push(Arc::new(Node::path(doc.alloc_id(), square, Appearance::default_art())));
            }
            let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
            let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children, spec });

            let mut report = super::FlattenReport::new(super::Which::All, &doc);
            report.symbols = super::StagedSymbols::of(super::Target::of(&doc, &report), &Default::default());
            let staged = super::staged(&mut doc, &blend, &mut report).unwrap_or(blend);
            assert_eq!(matches!(staged.kind, NodeKind::Group { .. }), beside, "a key beside it: {beside}");
        }
    }

    /// Without room for the images of all its cells, a repeat of a group that reshapes the image in a symbol stays
    /// as it is, and is recorded once. With a Transform effect of its own, which the bake applies to one object made
    /// of its cells, it shows the live art of the symbol to the group.
    #[test]
    fn a_repeat_that_stays_one_object_shows_the_images_or_the_live_art_of_its_symbols() {
        use std::sync::Arc;
        use vectorcraft_doc::{Effect, Node, RepeatSpec, Symbol};

        for (moved, room) in [(false, 0), (false, 1), (true, 0)] {
            let (mut doc, turned) = turned_square();
            doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(turned) });
            let instance = instance_of(&mut doc, "S");
            let mut cell = Node::group(doc.alloc_id(), vec![Arc::new(instance)]);
            cell.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true });
            let grid = RepeatSpec::grid(vec![Arc::new(cell)], 40.0, 40.0);
            let mut repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(grid));
            repeat.appearance.effects.extend(moved.then(|| Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true }));

            let mut report = super::FlattenReport::new(super::Which::All, &doc);
            report.symbols = super::StagedSymbols::of(super::Target::of(&doc, &report), &Default::default());
            report.live_raster.images = room;
            let staged = super::staged(&mut doc, &repeat, &mut report);
            assert_eq!(staged.is_some(), moved, "moved: {moved}, room for {room} images");
            assert_eq!(report.checkpoint(), (0, 0, usize::from(!moved)), "moved: {moved}, room for {room} images");
            assert_eq!(report.live_raster.images, room, "moved: {moved}: the images of a repeat that stays are free again");
            let repeat = staged.unwrap_or(repeat);
            let NodeKind::SymbolInstance { symbol, .. } = &repeat.children().unwrap()[0].children().unwrap()[0].kind else {
                panic!("the instance stays")
            };
            assert_eq!(report.symbols.is_live_art(symbol), moved, "moved: {moved}");
        }
    }

    /// Offset Path on a group reshapes the image in the symbol its member shows, also when the group is the art of
    /// an opacity mask or of a pattern tile.
    #[test]
    fn a_group_in_a_mask_or_a_tile_reshapes_the_images_in_the_symbols_it_shows() {
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Effect, Node, OpacityMask, PatternDef, Symbol};

        let (mut doc, turned) = turned_square();
        doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(turned) });
        let [masking, tile] = [(); 2].map(|()| {
            let instance = instance_of(&mut doc, "S");
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(instance)]);
            group.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true });
            group
        });
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 50.0, 50.0));
        let mut masked = Node::path(doc.alloc_id(), square, Appearance::default_art());
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(masking, true)));
        doc.insert(Some(doc.layers[0].id), 0, masked).unwrap();
        doc.patterns.push(PatternDef::new("P", vec![Arc::new(tile)]));

        let mut report = super::FlattenReport::new(super::Which::All, &doc);
        let out = super::effects::evaluating_before_raster(|| super::staged_document(&doc, &mut report)).unwrap();
        let alone = drawn_width(&out.symbols[0].art);
        let mask = &out.layers[0].children().unwrap()[0].extras().mask.as_ref().unwrap().art;
        for (place, art) in [("mask", mask), ("tile", &out.patterns[0].art[0])] {
            assert_eq!(images_and_effects(art), (1, vec![]), "{place}");
            assert!(drawn_width(art) > alone + 10.0, "{place}");
        }
    }

    /// Type that shows symbol `name` inline.
    fn type_showing(doc: &mut vectorcraft_doc::Document, name: &str) -> vectorcraft_doc::Node {
        use vectorcraft_doc::{CharStyle, InlineArt, TextObject, TextRun};

        let mut text = TextObject::point(craft_geom::Point::new(10.0, 40.0), "A", CharStyle::default());
        text.runs.push(TextRun::inline(InlineArt::new(name), CharStyle::default()));
        vectorcraft_doc::Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)))
    }

    /// A document with the symbol "S", a group with Offset Path around an image that moves.
    fn offset_group_in_a_symbol() -> vectorcraft_doc::Document {
        use std::sync::Arc;

        let (mut doc, turned) = turned_square();
        let mut art = vectorcraft_doc::Node::group(doc.alloc_id(), vec![Arc::new(turned)]);
        art.appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true });
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
        doc
    }

    /// An inline graphic of a symbol with a group that reshapes an image that moves shows a symbol of its own,
    /// whose image has the effect of the group at the size of the graphic. Two of one size share it, and the
    /// type stays type.
    #[test]
    fn an_inline_graphic_applies_the_effects_of_groups_in_its_symbol_before_the_images() {
        let mut doc = offset_group_in_a_symbol();
        for _ in 0..2 {
            let text = type_showing(&mut doc, "S");
            doc.insert(Some(doc.layers[0].id), 0, text).unwrap();
        }
        let mut report = super::FlattenReport::new(super::Which::All, &doc);
        let out = super::effects::evaluating_before_raster(|| super::staged_document(&doc, &mut report)).unwrap();
        let shown = |n: &vectorcraft_doc::Node| super::effects::inline_symbols(n).next().unwrap().to_string();
        let members = out.layers[0].children().unwrap();
        let names = [shown(&members[0]), shown(&members[1])];
        assert_eq!(names[0], names[1]);
        assert_ne!(names[0], "S");
        assert_eq!(out.symbols.len(), 2);

        // The graphic draws the images at the size of its line, where the effect adds its 5 pt on each side.
        let NodeKind::Text(text) = &members[0].kind else { panic!("expected type") };
        let graphic = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &out.inline_resolved(text)).inlines[0].xf;
        let [plain, staged] = ["S", names[0].as_str()].map(|name| {
            let mut art = vectorcraft_doc::Node::clone(&out.symbols.iter().find(|s| s.name == name).unwrap().art);
            assert_eq!(images_and_effects(&art).0, 1, "{name:?}");
            art.appearance.effects.clear();
            out.inline_placement(name, text.xf * graphic).place(&mut art);
            art
        });
        assert_eq!(images_and_effects(&staged), (1, vec![]));
        assert!(drawn_width(&staged) > drawn_width(&plain) + 9.0, "{} and {}", drawn_width(&staged), drawn_width(&plain));

        let flat = super::flatten_raster_effects(&doc).unwrap();
        let written = shown(&flat.layers[0].children().unwrap()[0]);
        assert_eq!(images_and_effects(&flat.symbols.iter().find(|s| s.name == written).unwrap().art), (1, vec![]));
    }

    /// Type that paints as the clipping path of a clip group draws its inline graphics: one of a symbol with a
    /// group that reshapes an image shows a symbol with that image. With Offset Path on the type, it shows the
    /// live art of the symbol. Type that only clips keeps the symbol.
    #[test]
    fn an_inline_graphic_of_type_that_paints_as_a_clipping_path_gets_its_images() {
        use std::sync::Arc;
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, Effect, Node};

        for (painted, offset) in [(true, false), (true, true), (false, false)] {
            let mut doc = offset_group_in_a_symbol();
            let mut clip = type_showing(&mut doc, "S");
            clip.set_clipping_path(true);
            if let NodeKind::Text(text) = &mut clip.kind {
                for run in &mut text.runs {
                    run.style.fill = if painted { Paint::solid(Color::BLACK) } else { Paint::None };
                }
            }
            if offset {
                clip.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true });
            }
            let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 50.0, 50.0));
            let art = Node::path(doc.alloc_id(), square, Appearance::default_art());
            let children = vec![Arc::new(clip), Arc::new(art)];
            let mut group = Node::new(doc.alloc_id(), NodeKind::Group { children, clip: true });
            let mut report = super::FlattenReport::new(super::Which::All, &doc);
            report.symbols = super::StagedSymbols::of(super::Target::of(&doc, &report), &Default::default());

            let case = format!("painted: {painted}, with Offset Path: {offset}");
            assert_eq!(super::staged_members(&mut doc, &mut group, &mut report), painted, "{case}");
            let name = super::effects::inline_symbols(group.clipping_path().unwrap()).next().unwrap();
            assert_eq!((name != "S", report.symbols.is_live_art(name)), (painted, offset), "{case}");
            let made = doc.symbols.iter().find(|s| s.name == name && name != "S").map(|s| images_and_effects(&s.art));
            assert_eq!(made, if painted && !offset { Some((1, vec![])) } else { None }, "{case}");
        }
    }

    /// A group with Offset Path reshapes the image in an inline graphic of its clipping type only when the type
    /// has a paint: type that only clips draws no graphics, in the art of a symbol too.
    #[test]
    fn a_group_reshapes_no_inline_graphic_of_type_that_only_clips() {
        use std::sync::Arc;
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Effect, Node, Symbol};

        for painted in [true, false] {
            let mut doc = offset_group_in_a_symbol();
            let mut clip = type_showing(&mut doc, "S");
            let NodeKind::Text(text) = &mut clip.kind else { panic!("expected type") };
            for run in &mut text.runs {
                run.style.fill = if painted { Paint::solid(Color::BLACK) } else { Paint::None };
            }
            let mut clipped = Node::group(doc.alloc_id(), vec![Arc::new(clip)]);
            clipped.set_clips(true);
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(clipped.clone())]);
            for n in [&mut clipped, &mut group] {
                n.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true });
            }
            doc.symbols.push(Symbol { dynamic: false, name: "Around".into(), art: Arc::new(group.clone()) });

            let symbols = super::StagedSymbols::of(blending(&doc), &Default::default());
            assert_eq!([symbols.moves("S"), symbols.moves("Around")], [true, painted], "painted: {painted}");
            let found = [symbols.reshapes_nested(&group), symbols.reshapes_nested(&clipped), symbols.shows_moving_inline(&group)];
            assert_eq!(found, [painted; 3], "painted: {painted}");

            // The steps of a blend can take the paint of the other key's type.
            let keys = vec![Arc::new(clipped.clone()), Arc::new(clipped)];
            let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys, spec: Default::default() });
            let mut around = Node::group(doc.alloc_id(), vec![Arc::new(blend)]);
            around.appearance.effects.clone_from(&group.appearance.effects);
            let found = [symbols.reshapes_nested(&around), symbols.shows_moving_inline(&around)];
            assert_eq!(found, [true; 2], "painted: {painted}, in a blend");
        }
    }

    /// The inline graphics of type that only clips in a symbol count when something else can paint the type: an
    /// instance that gives it a fill, or a step of a blend that takes the fill of the other key. The instances of
    /// such a symbol are staged as groups of its art, since Offset Path reshapes the image in the graphic.
    #[test]
    fn a_symbol_counts_the_inline_graphics_of_type_that_an_instance_or_a_blend_can_paint() {
        use std::sync::Arc;
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Effect, Node, Symbol, SymbolOverride};

        let (mut doc, turned) = turned_square();
        let [mut clipped, painted] = [Paint::None, Paint::solid(Color::BLACK)].map(|fill| {
            let mut clip = type_showing(&mut doc, "S");
            let NodeKind::Text(text) = &mut clip.kind else { panic!("expected type") };
            for run in &mut text.runs {
                run.style.fill = fill.clone();
            }
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(clip)]);
            group.set_clips(true);
            group
        });
        clipped.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true });
        let keys = vec![Arc::new(clipped.clone()), Arc::new(painted)];
        let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys, spec: Default::default() });
        for (name, art) in [("S", turned), ("Clipped", clipped), ("Blended", blend)] {
            doc.symbols.push(Symbol { dynamic: true, name: name.into(), art: Arc::new(art) });
        }
        let found = |doc: &vectorcraft_doc::Document| {
            let symbols = super::StagedSymbols::of(blending(doc), &super::overridden_symbols(doc));
            ["S", "Clipped", "Blended"].map(|name| (symbols.moves(name), symbols.placed_apart(name, false)))
        };
        assert_eq!(found(&doc), [(true, false), (false, false), (true, true)]);

        // Another opacity does not paint the type.
        let faded = SymbolOverride { path: vec![0], opacity: Some(0.5), ..Default::default() };
        let filled = SymbolOverride { path: vec![0], fill: Some(Paint::solid(Color::BLACK)), ..Default::default() };
        for (change, counts) in [(faded, false), (filled, true)] {
            let kind = NodeKind::SymbolInstance { symbol: "Clipped".into(), xf: craft_geom::Affine::IDENTITY };
            let mut instance = Node::new(doc.alloc_id(), kind);
            instance.extras_mut().symbol_overrides = vec![change];

            // An instance in a placed file counts as one in the layers does.
            let key = format!("engine-painted-clip-{counts}");
            let (host, _) = placing(&key, 61 + u8::from(counts), doc.clone(), vec![instance.clone()]);
            let mounted = host.with_placed_art();
            let symbols = super::StagedSymbols::of(blending(&mounted), &super::overridden_symbols(&mounted));
            let clipped = mounted.symbols.iter().find(|s| s.name.ends_with("Clipped")).expect("the file shows the symbol");
            assert_eq!(symbols.placed_apart(&clipped.name, false), counts, "in a placed file");

            doc.insert(Some(doc.layers[0].id), 0, instance).unwrap();
            assert_eq!(found(&doc), [(true, false), (counts, counts), (true, true)]);
        }
    }

    /// Past the image limit, an inline graphic keeps showing its symbol, and the fallback is recorded.
    #[test]
    fn an_inline_graphic_past_the_image_limit_shows_its_symbol() {
        let mut doc = offset_group_in_a_symbol();
        let text = type_showing(&mut doc, "S");
        for room in [0, 1] {
            let mut report = super::FlattenReport::new(super::Which::All, &doc);
            report.symbols = super::StagedSymbols::of(super::Target::of(&doc, &report), &Default::default());
            report.live_raster.images = room;
            let staged = super::staged(&mut doc.clone(), &text, &mut report);
            assert_eq!(staged.is_some(), room > 0, "room for {room} images");
            assert_eq!(report.checkpoint(), (0, 0, usize::from(room == 0)), "room for {room} images");
        }
    }

    /// Each inline graphic takes a place from the limits, also when it shares its images. A repeat in which one
    /// graphic does not fit leaves no symbols of its graphics behind, and has given their places back.
    #[test]
    fn inline_graphics_that_share_images_keep_to_the_limit_on_places() {
        use std::sync::Arc;
        use vectorcraft_doc::{Node, RepeatSpec};

        for (room, in_repeat) in [(2, false), (1, false), (1, true)] {
            let mut doc = offset_group_in_a_symbol();
            let members = [(); 2].map(|()| Arc::new(type_showing(&mut doc, "S"))).to_vec();
            let object = if in_repeat {
                Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(members, 0.0, 0.0)))
            } else {
                Node::group(doc.alloc_id(), members)
            };
            let mut report = super::FlattenReport::new(super::Which::All, &doc);
            report.symbols = super::StagedSymbols::of(super::Target::of(&doc, &report), &Default::default());
            report.live_raster.placements = room;
            let staged = super::staged(&mut doc, &object, &mut report);
            let case = format!("room for {room} places, in a repeat: {in_repeat}");
            assert_eq!(staged.is_some(), !in_repeat, "{case}");
            assert_eq!(report.checkpoint().2, usize::from(room < 2), "{case}");
            assert_eq!(doc.symbols.len(), if in_repeat { 1 } else { 2 }, "{case}");
            assert_eq!(report.live_raster.placements, usize::from(in_repeat), "{case}");
        }
    }

    /// Each use of a partially staged inline graphic records its own fallback.
    #[test]
    fn inline_graphics_with_a_staging_fallback_do_not_share_art() {
        use std::sync::Arc;
        use vectorcraft_doc::{Node, OpacityMask, Symbol};

        let mut doc = offset_group_in_a_symbol();
        let original = doc.symbols[0].art.clone();
        let inner = Node::group(doc.alloc_id(), vec![original.clone(); 8]);
        doc.symbols.push(Symbol { dynamic: false, name: "Inner".into(), art: Arc::new(inner) });
        let mask = type_showing(&mut doc, "Inner");
        let mut outer = Node::group(doc.alloc_id(), vec![original]);
        outer.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, false)));
        doc.symbols[0].art = Arc::new(outer);

        let mut report = super::FlattenReport::new(super::Which::All, &doc);
        report.symbols = super::StagedSymbols::of(super::Target::of(&doc, &report), &Default::default());
        report.live_left = 2 * doc.symbols[0].art.count_with_masks();
        let names = [(); 2].map(|()| {
            let text = type_showing(&mut doc, "S");
            let staged = super::staged(&mut doc, &text, &mut report).unwrap();
            super::effects::inline_symbols(&staged).next().unwrap().to_owned()
        });
        assert!(names.iter().all(|name| name != "S"));
        assert_ne!(names[0], names[1]);
        assert_eq!(report.checkpoint().2, 2);
    }

    /// Offset Path on type reshapes the image that moves in a symbol the type shows inline: it takes the live
    /// art of the symbol, which is gone from the finished document.
    #[test]
    fn an_effect_on_type_takes_the_live_art_of_its_inline_graphics() {
        use std::sync::Arc;

        let (mut doc, turned) = turned_square();
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(turned) });
        let mut text = type_showing(&mut doc, "S");
        text.appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true });
        doc.insert(Some(doc.layers[0].id), 0, text).unwrap();

        let mut report = super::FlattenReport::new(super::Which::All, &doc);
        let out = super::effects::evaluating_before_raster(|| super::staged_document(&doc, &mut report)).unwrap();
        let name = super::effects::inline_symbols(&out.layers[0].children().unwrap()[0]).next().unwrap();
        assert!(report.symbols.is_live_art(name), "{name:?}");
        let flat = super::flatten_raster_effects(&doc).unwrap();
        assert_eq!(flat.symbols.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["S"]);
    }

    /// The opacity mask of an object in a symbol, in a symbol that the symbol shows, or in a repeat applies the
    /// effects of a group in it to the art of the images that move there, the group's own member or that of a
    /// symbol its member shows.
    #[test]
    fn a_group_in_the_mask_of_an_object_in_a_symbol_or_a_repeat_reshapes_the_images() {
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Effect, Node, OpacityMask, RepeatSpec, Symbol};

        for (place, through) in [("symbol", false), ("symbol", true), ("two symbols", true), ("repeat", true)] {
            let case = format!("in a {place}, through a symbol: {through}");
            let (mut doc, turned) = turned_square();
            doc.symbols.push(Symbol { dynamic: false, name: "Inner".into(), art: Arc::new(turned.clone()) });
            let member = if through { instance_of(&mut doc, "Inner") } else { turned };
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(member)]);
            group.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true });
            let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 50.0, 50.0));
            let mut object = Node::path(doc.alloc_id(), square, Appearance::default_art());
            object.extras_mut().mask = Some(Box::new(OpacityMask::new(group, true)));
            if place == "repeat" {
                object = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(object)], 0.0, 0.0)));
            } else {
                doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(object) });
                object = instance_of(&mut doc, "S");
                if place == "two symbols" {
                    doc.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(object) });
                    object = instance_of(&mut doc, "Outer");
                }
            }
            doc.insert(Some(doc.layers[0].id), 0, object).unwrap();

            let mut report = super::FlattenReport::new(super::Which::All, &doc);
            let out = super::effects::evaluating_before_raster(|| super::staged_document(&doc, &mut report)).unwrap();
            let alone = drawn_width(&out.symbols[0].art);
            let mut masks = vec![];
            out.layers[0].walk(&mut |n| masks.extend(n.extras().mask.as_ref().map(|m| m.art.clone())));
            assert!(!masks.is_empty(), "{case}");
            for art in &masks {
                assert_eq!(images_and_effects(art), (1, vec![]), "{case}");
                assert!(drawn_width(art) > alone + 10.0, "{case}");
            }
        }
    }

    /// Staging ends for a group with Offset Path whose member is an instance of a symbol that shows itself, and
    /// for one in that symbol. The member stays an instance, and the group in the symbol makes one image.
    #[test]
    fn a_group_that_reshapes_a_symbol_that_shows_itself_ends_staging() {
        use std::sync::Arc;
        use vectorcraft_doc::{Effect, Node, Symbol};

        for in_symbol in [false, true] {
            let (mut doc, turned) = turned_square();
            let offset = Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true };
            let again = instance_of(&mut doc, "S");
            let mut art = Node::group(doc.alloc_id(), vec![Arc::new(turned), Arc::new(again)]);
            art.appearance.effects.extend(in_symbol.then(|| offset.clone()));
            doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
            let mut object = instance_of(&mut doc, "S");
            if !in_symbol {
                object = Node::group(doc.alloc_id(), vec![Arc::new(object)]);
                object.appearance.effects.push(offset);
            }
            doc.insert(Some(doc.layers[0].id), 0, object).unwrap();

            let mut report = super::FlattenReport::new(super::Which::All, &doc);
            let out = super::effects::evaluating_before_raster(|| super::staged_document(&doc, &mut report)).unwrap();
            if !in_symbol {
                let member = &out.layers[0].children().unwrap()[0].children().unwrap()[0].kind;
                assert!(matches!(member, NodeKind::SymbolInstance { symbol, .. } if symbol == "S"), "{member:?}");
            }
            assert_eq!(images_and_effects(&out.layers[0]).0, usize::from(in_symbol), "in the symbol: {in_symbol}");
            assert!(report.placed_symbols.is_empty(), "in the symbol: {in_symbol}");
        }
    }

    /// The images in a symbol instance count at the size of the instance, those in a repeat once for each
    /// object it draws, and those in a group once for each copy that its Transform effect makes.
    #[test]
    fn nested_images_count_at_the_size_and_number_they_are_drawn() {
        use std::sync::Arc;
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, Document, Effect, Node, RepeatKind, RepeatSpec, Symbol};

        let mut doc = Document::new(100.0, 100.0);
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 30.0, 30.0));
        let mut turned = Node::path(doc.alloc_id(), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        turned.appearance.effects = vec![
            Effect { id: "rasterize".into(), params: json!({"useDocumentResolution": false, "resolution": 72, "addAround": 0}), visible: true },
            Effect { id: "distort.transform".into(), params: json!({"rotate": 30}), visible: true },
        ];
        doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(turned.clone()) });
        let mut twice = instance_of(&mut doc, "S");
        twice.kind = NodeKind::SymbolInstance { symbol: "S".into(), xf: craft_geom::Affine::scale(2.0) };
        let mut repeat = RepeatSpec::grid(vec![Arc::new(turned.clone())], 0.0, 0.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("a grid repeat") };
        (*rows, *cols) = (2, 3);
        let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(repeat));

        let mut copied = Node::group(doc.alloc_id(), vec![Arc::new(turned.clone())]);
        copied.appearance.effects = vec![Effect { id: "distort.transform".into(), params: json!({"moveH": 40, "copies": 2}), visible: true }];

        let pixels = [turned, twice, repeat, copied].map(|n| super::nested_stage_pixels(&doc, &n, 2));
        assert_eq!(pixels, [400, 1600, 2400, 1200]);
    }

    /// Each instance of a symbol, and each cell of a repeat, counts all objects in its art against the work
    /// limit of the estimate, those in a hidden group too, as the art is copied whole.
    #[test]
    fn hidden_objects_count_for_each_copy_of_the_art_around_them() {
        use std::sync::Arc;
        use vectorcraft_doc::{Node, RepeatKind, RepeatSpec, Symbol};

        let (mut doc, turned) = turned_square();
        let members = (0..1000).map(|_| Arc::new(Node::group(doc.alloc_id(), vec![]))).collect();
        let mut hidden = Node::group(doc.alloc_id(), members);
        hidden.visible = false;
        let art = Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(hidden), Arc::new(turned)]));
        doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: art.clone() });
        let fits = [2, 9].map(|count| {
            let instances = (0..count).map(|_| Arc::new(instance_of(&mut doc, "S"))).collect();
            let group = Node::group(doc.alloc_id(), instances);
            super::nested_stage_pixels(&doc, &group, 2) < u64::MAX
        });
        assert_eq!(fits, [true, false], "instances");

        // Three repeats of three cells each: one of them alone is below the limit.
        let fits = [1, 3].map(|count| {
            let repeats = (0..count).map(|_| {
                let mut repeat = RepeatSpec::grid(vec![art.clone()], 0.0, 0.0);
                let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("a grid repeat") };
                (*rows, *cols) = (1, 3);
                Arc::new(Node::new(doc.alloc_id(), NodeKind::Repeat(repeat)))
            });
            let repeats = repeats.collect();
            let group = Node::group(doc.alloc_id(), repeats);
            super::nested_stage_pixels(&doc, &group, 2) < u64::MAX
        });
        assert_eq!(fits, [true, false], "repeats");
    }

    /// Each copy that the Transform effects of a group make of its members holds images of its own.
    #[test]
    fn staging_reserves_the_images_of_the_copies_a_group_makes() {
        use std::sync::Arc;
        use vectorcraft_doc::{Effect, Node};

        let (mut doc, turned) = turned_square();
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(turned)]);
        let mut used = vec![];
        for copies in [0, 2] {
            group.appearance.effects = vec![Effect { id: "distort.transform".into(), params: json!({"moveH": 5, "copies": copies}), visible: true }];
            let report = super::FlattenReport::new(super::Which::All, &doc);
            let mut budget = report.live_raster;
            super::reserve_stage_images(&doc, &group, 1, None, &mut budget).unwrap();
            used.push(report.live_raster.images - budget.images);
        }
        assert_eq!(used, [1, 3]);
    }

    /// A square with Rasterize and then Transform, in an empty document.
    fn turned_square() -> (vectorcraft_doc::Document, vectorcraft_doc::Node) {
        use vectorcraft_doc::{Appearance, Document, Effect, Node};

        let mut doc = Document::new(100.0, 100.0);
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 30.0, 30.0));
        let mut turned = Node::path(doc.alloc_id(), square, Appearance::default_art());
        turned.appearance.effects = vec![
            Effect { id: "rasterize".into(), params: json!({}), visible: true },
            Effect { id: "distort.transform".into(), params: json!({"rotate": 30}), visible: true },
        ];
        (doc, turned)
    }

    /// The export of `doc` to a file that keeps blend modes and opacity.
    fn blending(doc: &vectorcraft_doc::Document) -> super::Target<'_> {
        super::Target { doc, which: super::Which::All, mixing: super::Mixing::Kept }
    }

    /// An instance with a color adjustment stays an instance when the symbol's art clips by a path with
    /// raster effects, whose image would clip by its box.
    #[test]
    fn a_recolored_instance_whose_symbol_clips_by_a_raster_effect_stays_an_instance() {
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Effect, Node, Symbol};

        for clip in [false, true] {
            let (mut doc, turned) = turned_square();
            let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 30.0, 30.0));
            let below = Node::path(doc.alloc_id(), square, Appearance::default_art());
            let art = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(turned), Arc::new(below)], clip });
            assert!(super::holds_stage(&art, blending(&doc)), "clip: {clip}");
            doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
            let mut instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: craft_geom::Affine::IDENTITY });
            instance.appearance.effects.push(Effect { id: "addon.color.invert".into(), params: json!({}), visible: true });

            let mut report = super::FlattenReport::new(super::Which::All, &doc);
            let placed = super::staged(&mut doc, &instance, &mut report);
            assert_eq!(placed.is_none(), clip, "{placed:?}");
        }
    }

    /// The effects that build art from the outlines of a group's or a repeat's members leave those members
    /// live, since an image has no outline. Without such an effect the member becomes an image.
    #[test]
    fn the_members_of_solids_bevels_and_halftones_stay_live() {
        use std::sync::Arc;
        use vectorcraft_doc::{Effect, Node, RepeatSpec};

        for repeat in [false, true] {
            let made = [None, Some("threeD.extrude"), Some("threeD.revolve"), Some("stylize.vectorBevel"), Some("addon.color.halftone")];
            for id in made {
                let (mut doc, turned) = turned_square();
                let mut object = Node::group(doc.alloc_id(), vec![Arc::new(turned.clone())]);
                if repeat {
                    object.kind = NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(turned)], 40.0, 40.0));
                }
                object.appearance.effects.extend(id.map(|id| Effect { id: id.into(), params: json!({}), visible: true }));

                let mut report = super::FlattenReport::new(super::Which::All, &doc);
                let staged = super::staged(&mut doc, &object, &mut report);
                assert_eq!(staged.is_some(), id.is_none(), "repeat: {repeat}, {id:?}");
            }
        }
    }

    /// Vector Bevel makes no facets of an instance, on the canvas or in an export. In a beveled group, the
    /// instance shows the image of its symbol, not its live art, and the square beside it becomes facets.
    #[test]
    fn a_bevel_leaves_the_instances_in_its_group_the_images_of_their_symbols() {
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Effect, Node, Symbol};

        let (mut doc, turned) = turned_square();
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(50.0, 50.0, 90.0, 90.0));
        let beside = Arc::new(Node::path(doc.alloc_id(), square, Appearance::default_art()));
        doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(turned) });
        let instance = Arc::new(instance_of(&mut doc, "S"));
        let mut group = Node::group(doc.alloc_id(), vec![instance, beside]);
        group.appearance.effects.push(Effect { id: "stylize.vectorBevel".into(), params: json!({}), visible: true });
        doc.insert(Some(doc.layers[0].id), 0, group.clone()).unwrap();

        let mut report = super::FlattenReport::new(super::Which::All, &doc);
        let staged = super::staged_document(&doc, &mut report).unwrap();
        assert_eq!(staged.symbols.len(), 1, "staging adds no live art of the symbol");

        let canvas = vectorcraft_render::effects::vector_bevel_art(&doc, &group).unwrap();
        let flat = super::flatten_raster_effects(&doc).unwrap();
        for (what, art) in [("canvas", &canvas), ("export", &*flat.layers[0].children().unwrap()[0])] {
            let members = art.children().unwrap();
            assert!(matches!(&members[0].kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "S"), "{what}: {:?}", members[0].kind);
            let mut paths = 0;
            members[1].walk(&mut |n| paths += usize::from(matches!(n.kind, NodeKind::Path { .. })));
            assert!(paths > 1, "{what}: {paths} facets");
        }
        assert!(matches!(flat.symbols[0].art.kind, NodeKind::Image(_)), "the art of the symbol is an image");
    }

    /// An instance with a 3D effect, and one in a group with a 3D effect, is made of the live art of its
    /// symbol, also through a symbol that shows the other, while the symbol itself becomes an image. The live
    /// art is gone from the finished document.
    #[test]
    fn solids_take_the_live_art_of_the_symbols_they_hold() {
        use std::sync::Arc;
        use vectorcraft_doc::{Effect, Node, Symbol};

        let id = "threeD.extrude";
        for (grouped, nested) in [(false, false), (true, false), (true, true)] {
            let case = format!("grouped: {grouped}, nested: {nested}");
            let (mut doc, turned) = turned_square();
            doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(turned) });
            let inner = instance_of(&mut doc, "S");
            doc.symbols.push(Symbol { dynamic: false, name: "Around".into(), art: Arc::new(inner) });
            let mut object = instance_of(&mut doc, if nested { "Around" } else { "S" });
            if grouped {
                object = Node::group(doc.alloc_id(), vec![Arc::new(object)]);
            }
            object.appearance.effects.push(Effect { id: id.into(), params: json!({}), visible: true });
            doc.insert(Some(doc.layers[0].id), 0, object).unwrap();

            let mut report = super::FlattenReport::new(super::Which::All, &doc);
            let out = super::staged_document(&doc, &mut report).unwrap();
            let shows = |n: &Node| {
                let mut found = None;
                n.walk(&mut |c| {
                    if let NodeKind::SymbolInstance { symbol, .. } = &c.kind {
                        found = Some(symbol.clone());
                    }
                });
                found
            };
            let object = &out.layers[0].children().unwrap()[0];
            assert_eq!(images_and_effects(object), (0, vec![id.to_string()]), "{case}");
            let mut art = object.clone();
            for _ in 0..=usize::from(nested) {
                let name = shows(&art).unwrap();
                assert!(report.symbols.is_live_art(&name), "{case}: {name:?}");
                art = out.symbols.iter().find(|s| s.name == name).unwrap().art.clone();
            }
            assert_eq!(images_and_effects(&art), (0, vec!["rasterize".to_string(), "distort.transform".to_string()]), "{case}");
            assert!(matches!(out.symbols[0].art.kind, NodeKind::Image(_)), "{case}: the art of the symbol is an image");

            let flat = super::flatten_raster_effects(&doc).unwrap();
            assert_eq!(flat.symbols.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["S", "Around"], "{case}");
            assert_eq!(shows(&flat.layers[0]), None, "{case}: the effect made art of the instance");
        }
    }

    /// An instance of a symbol with an extruded group is staged as the group of its art, whose members, or the
    /// symbols that those show, stay live for the extrusion. The same group hidden in the symbol leaves the
    /// instance as it is.
    #[test]
    fn a_solid_in_a_symbol_takes_the_live_art_of_its_members() {
        use std::sync::Arc;
        use vectorcraft_doc::{Effect, Node, Symbol};

        for (through, visible) in [(false, true), (true, true), (true, false)] {
            let case = format!("through a symbol: {through}, visible: {visible}");
            let (mut doc, turned) = turned_square();
            doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(turned.clone()) });
            let member = if through { instance_of(&mut doc, "S") } else { turned };
            let mut solid = Node::group(doc.alloc_id(), vec![Arc::new(member)]);
            solid.appearance.effects.push(Effect { id: "threeD.extrude".into(), params: json!({}), visible: true });
            solid.visible = visible;
            let art = Node::group(doc.alloc_id(), vec![Arc::new(solid)]);
            doc.symbols.push(Symbol { dynamic: false, name: "Solid".into(), art: Arc::new(art) });
            let instance = instance_of(&mut doc, "Solid");
            doc.insert(Some(doc.layers[0].id), 0, instance).unwrap();

            let mut report = super::FlattenReport::new(super::Which::All, &doc);
            let out = super::staged_document(&doc, &mut report).unwrap();
            let shown = &out.layers[0].children().unwrap()[0];
            assert_eq!(matches!(shown.kind, NodeKind::Group { .. }), visible, "{case}");
            let (images, ids) = images_and_effects(shown);
            assert_eq!((images, ids.iter().any(|id| id == "threeD.extrude")), (0, visible), "{case}");
            let mut live = 0;
            shown
                .walk(&mut |c| live += usize::from(matches!(&c.kind, NodeKind::SymbolInstance { symbol, .. } if report.symbols.is_live_art(symbol))));
            assert_eq!(live, usize::from(through && visible), "{case}");
        }
    }

    /// Live art is added under names that no symbol of the document has, and an instance that no effect made
    /// into other art gets its symbol back.
    #[test]
    fn live_art_leaves_the_names_of_the_document_alone() {
        use std::sync::Arc;
        use vectorcraft_doc::Symbol;

        let (mut doc, turned) = turned_square();
        let taken = "\0live art 0:S";
        for name in ["S", taken] {
            doc.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(turned.clone()) });
        }
        let mut report = super::FlattenReport::new(super::Which::All, &doc);
        report.symbols = super::StagedSymbols::of(super::Target::of(&doc, &report), &Default::default());
        let mut instance = instance_of(&mut doc, "S");
        assert!(report.symbols.show_live_art(&mut instance));
        let made = super::symbols::live_art(&mut doc, &mut report);
        super::symbols::add_live_art(&mut doc, made);
        doc.insert(Some(doc.layers[0].id), 0, instance).unwrap();
        assert_eq!(doc.symbols.len(), 3);

        report.symbols.drop_live_art(&mut doc);
        assert_eq!(doc.symbols.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["S", taken]);
        let shown = &doc.layers[0].children().unwrap()[0].kind;
        assert!(matches!(shown, NodeKind::SymbolInstance { symbol, .. } if symbol == "S"), "{shown:?}");
    }

    /// The crop marks of a group stay where the canvas draws them when its member becomes an image, or is
    /// an instance of a symbol whose art does.
    #[test]
    fn crop_marks_stay_in_place_around_an_object_that_holds_turned_images() {
        use std::sync::Arc;
        use vectorcraft_doc::{Effect, Node, Symbol};
        use vectorcraft_render::effects;

        for in_symbol in [false, true] {
            let (mut doc, turned) = turned_square();
            let member = if in_symbol {
                doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(turned) });
                instance_of(&mut doc, "S")
            } else {
                turned
            };
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(member)]);
            group.appearance.effects.push(Effect { id: effects::CROP_MARKS.into(), params: json!({}), visible: true });
            let marks = |n: &Node| n.children().unwrap()[1].visual_bounds().unwrap();
            let canvas = marks(&effects::crop_marks_art(Some(&doc), &group).unwrap());

            let mut report = super::FlattenReport::new(super::Which::All, &doc);
            report.symbols = super::StagedSymbols::of(super::Target::of(&doc, &report), &Default::default());
            let staged = super::staged(&mut doc, &group, &mut report).unwrap();
            assert_eq!(marks(&staged), canvas, "in a symbol: {in_symbol}");
            let object = &staged.children().unwrap()[0];
            assert!(object.appearance.effects.is_empty(), "in a symbol: {in_symbol}");
            let member = &object.children().unwrap()[0].kind;
            let expected = if in_symbol { matches!(member, NodeKind::SymbolInstance { .. }) } else { matches!(member, NodeKind::Image(_)) };
            assert!(expected, "in a symbol: {in_symbol}, {member:?}");
        }
    }

    /// A symbol whose opacity mask shows a recolored instance of the symbol itself, and whose only image
    /// that moves is hidden, is staged once: the instance in the mask stays an instance.
    #[test]
    fn a_recolored_instance_in_its_symbols_own_mask_ends_staging() {
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Document, Effect, Node, OpacityMask, Symbol};

        let mut d = Document::new(100.0, 100.0);
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let mut instance = || {
            let kind = NodeKind::SymbolInstance { symbol: "S".into(), xf: craft_geom::Affine::IDENTITY };
            let mut n = Node::new(d.alloc_id(), kind);
            n.appearance.effects = vec![effect("addon.color.invert", json!({}))];
            n
        };
        let (shown, masking) = (instance(), instance());
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 30.0, 30.0));
        let mut hidden = Node::path(d.alloc_id(), square, Appearance::default_art());
        hidden.appearance.effects = vec![effect("rasterize", json!({})), effect("distort.transform", json!({"rotate": 45}))];
        hidden.visible = false;
        let mut art = Node::group(d.alloc_id(), vec![Arc::new(hidden)]);
        assert!(super::holds_stage(&art, blending(&d)));
        art.extras_mut().mask = Some(Box::new(OpacityMask::new(masking, true)));
        d.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
        d.insert(Some(d.layers[0].id), 0, shown).unwrap();

        let mut report = super::FlattenReport::new(super::Which::All, &d);
        let out = super::staged_document(&d, &mut report).unwrap();
        let object = &out.layers[0].children().unwrap()[0];
        assert!(matches!(object.kind, NodeKind::Group { .. }), "the art takes the place of the instance");
        let mut masks = vec![];
        object.walk(&mut |n| {
            if let Some(mask) = &n.extras().mask {
                masks.push(matches!(mask.art.kind, NodeKind::SymbolInstance { .. }));
            }
        });
        assert_eq!(masks, [true]);
        assert!(report.placed_symbols.is_empty());
    }

    /// A see-through image of ink amounts takes a second image and its pixels for its opacity mask, and
    /// one placement. An image on white, and one in a file of RGB images, takes one image.
    #[test]
    fn staging_reserves_the_opacity_mask_of_an_image_of_ink_amounts() {
        use vectorcraft_doc::{Appearance, ColorMode, Document, Effect, Node};

        for (mode, background, inks, made) in [
            (ColorMode::Cmyk, "transparent", true, 2),
            (ColorMode::Cmyk, "white", true, 1),
            (ColorMode::Cmyk, "transparent", false, 1),
            (ColorMode::Rgb, "transparent", true, 1),
        ] {
            let mut doc = Document::new(100.0, 100.0);
            doc.color_mode = mode;
            let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 30.0, 30.0));
            let mut stage = Node::path(doc.alloc_id(), square, Appearance::default_art());
            stage.appearance.effects = vec![
                Effect {
                    id: "rasterize".into(),
                    params: json!({"colorModel": "document", "background": background, "useDocumentResolution": false, "resolution": 72}),
                    visible: true,
                },
                Effect { id: "distort.transform".into(), params: json!({"rotate": 45}), visible: true },
            ];
            let report = super::FlattenReport::new(super::Which::All, &doc);
            let left = |inks: bool| {
                let mut budget = report.live_raster;
                budget.inks = inks;
                super::reserve_stage_images(&doc, &stage, 1, None, &mut budget).unwrap();
                let full = report.live_raster;
                (full.images - budget.images, full.pixels - budget.pixels, full.placements - budget.placements)
            };
            let case = format!("{mode:?}, {background}, ink amounts {inks}");
            let (images, pixels, placements) = left(inks);
            assert_eq!((images, placements), (made, 1), "{case}");
            assert_eq!(pixels, left(false).1 * made as u64, "{case}");
            assert!(pixels > 0, "{case}");
        }
    }

    /// The images in the opacity masks of an object and of a clipping path count only for files that have
    /// masks: SVG Tiny 1.2 has none.
    #[test]
    fn staging_reserves_no_images_for_the_masks_that_svg_tiny_leaves_out() {
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Node, OpacityMask};

        for clip in [false, true] {
            let (mut doc, turned) = turned_square();
            let mask = Some(Box::new(OpacityMask::new(doc.reid(&turned), true)));
            let mut member = turned;
            let object = if clip {
                let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 50.0, 50.0));
                let mut path = Node::path(doc.alloc_id(), square, Appearance::default_art());
                path.extras_mut().mask = mask;
                Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(path), Arc::new(member)], clip })
            } else {
                member.extras_mut().mask = mask;
                member
            };
            for (filters, images) in [(true, 2), (false, 1)] {
                let mut budget = super::FlattenReport::new(super::Which::Pixel { cmyk: false, filters }, &doc).live_raster;
                let full = budget.images;
                super::reserve_stage_images(&doc, &object, 1, None, &mut budget).unwrap();
                assert_eq!(full - budget.images, images, "clip: {clip}, filters: {filters}");
            }
        }
    }

    /// A repeat in a symbol's group stays live under an effect of the group that reshapes outlines, at any
    /// depth, and one with a geometry effect of its own does, too. Under a Transform effect, which moves
    /// images as well, its members become images.
    #[test]
    fn a_repeat_that_a_symbols_group_reshapes_keeps_its_members() {
        use std::sync::Arc;
        use vectorcraft_doc::{Effect, Node, RepeatSpec};

        let offset = Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true };
        let transform = Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true };
        for (on_group, on_repeat, stays) in
            [(None, None, false), (Some(transform), None, false), (Some(offset.clone()), None, true), (None, Some(offset), true)]
        {
            let (mut doc, turned) = turned_square();
            let case = format!("group: {on_group:?}, repeat: {on_repeat:?}");
            let mut repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(turned)], 40.0, 40.0)));
            repeat.appearance.effects.extend(on_repeat);
            let inner = Node::group(doc.alloc_id(), vec![Arc::new(repeat)]);
            let mut art = Node::group(doc.alloc_id(), vec![Arc::new(inner)]);
            art.appearance.effects.extend(on_group);

            let mut report = super::FlattenReport::new(super::Which::All, &doc);
            let staged = super::staged_symbol(&mut doc, &art, &mut report);
            let mut images = 0;
            staged.as_ref().unwrap_or(&art).walk(&mut |n| images += usize::from(matches!(n.kind, NodeKind::Image(_))));
            assert_eq!(images == 0, stays, "{case}: {images} images");
            assert!(!report.reshaping, "{case}");
        }
    }

    /// Past the export's image limit, a recolored instance is the group of its recolored art, whose
    /// Rasterize and Transform effects are left for the bake.
    #[test]
    fn a_recolored_instance_stays_placed_when_the_staging_image_budget_is_empty() {
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Document, Effect, Node, Symbol};
        use vectorcraft_render::effects;

        let mut doc = Document::new(100.0, 100.0);
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 30.0, 30.0));
        let mut member = Node::path(doc.alloc_id(), square, Appearance::default_art());
        member.appearance.effects = vec![
            Effect { id: "rasterize".into(), params: json!({}), visible: true },
            Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true },
        ];
        assert!(effects::rasterize_stage(&member).is_some());
        doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(member) });
        let mut instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: craft_geom::Affine::IDENTITY });
        instance.appearance.effects.push(Effect { id: "addon.color.invert".into(), params: json!({}), visible: true });

        let mut report = super::FlattenReport::new(super::Which::All, &doc);
        report.live_raster.images = 0;
        let group = super::staged(&mut doc, &instance, &mut report).unwrap();
        assert!(matches!(group.kind, NodeKind::Group { .. }));
        assert!(!effects::has_adjustment(&group));
        let member = &group.children().unwrap()[0];
        assert_eq!(member.appearance.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["rasterize", "distort.transform"]);
    }

    /// A group's geometry effects run before the image of its member is made, except in a group under
    /// 0% opacity, which draws nothing and keeps them.
    #[test]
    fn groups_that_draw_nothing_keep_their_effects_while_images_are_made() {
        use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeId};

        let fx = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
        for (opacity, left) in [(1.0, 0), (0.0, 1)] {
            let mut d = Document::new(200.0, 200.0);
            let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(60.0, 60.0, 100.0, 80.0));
            let mut member = Node::path(NodeId(801), square, Appearance::default_art());
            member.appearance.effects.push(fx("rasterize", json!({"useDocumentResolution": false, "resolution": 72})));
            member.appearance.effects.push(fx("distort.transform", json!({"rotate": 90})));
            let mut group = Node::group(NodeId(800), vec![std::sync::Arc::new(member)]);
            group.opacity = opacity;
            group.appearance.effects.push(fx("path.offsetPath", json!({"offset": 10.0})));
            d.insert(Some(d.layers[0].id), 0, group).unwrap();
            d.fix_next_id();

            let mut report = super::FlattenReport::new(super::Which::All, &d);
            let staged = super::effects::evaluating_before_raster(|| super::staged_document(&d, &mut report)).unwrap();
            let (mut offsets, mut images) = (0, 0);
            staged.walk(|n| {
                offsets += n.appearance.effects.iter().filter(|e| e.id == "path.offsetPath").count();
                images += usize::from(matches!(n.kind, NodeKind::Image(_)));
            });
            assert_eq!(offsets, left, "opacity {opacity}");
            assert!(images > 0, "opacity {opacity}: the member is an image");

            // Without a member that shows, no image is made and the group is not evaluated.
            let mut group = Node::clone(&d.layers[0].children().unwrap()[0]);
            assert!(super::drawn_before_images(&d, &group, &mut report).is_some());
            std::sync::Arc::make_mut(&mut group.children_mut().unwrap()[0]).visible = false;
            assert!(super::drawn_before_images(&d, &group, &mut report).is_none());
        }
    }

    /// The image of a symbol's shadow reaches past the symbol's art. Type that shows the symbol inline
    /// is still written with the layout it has in the document, so a clip group whose clipping path is
    /// that type is clipped where the letters are written.
    #[test]
    fn clipping_type_with_a_shadowed_inline_symbol_clips_where_its_letters_are_written() {
        use std::sync::Arc;

        use craft_geom::{Point, Rect, shapes};
        use vectorcraft_doc::{Appearance, CharStyle, Document, Effect, InlineArt, Node, Symbol, TextObject, TextRun};
        use vectorcraft_render::effects::clip_outline;

        let mut doc = Document::new(200.0, 100.0);
        let square = |doc: &mut Document, r: Rect| Node::path(doc.alloc_id(), shapes::rectangle(r), Appearance::default_art());
        let mut art = square(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0));
        art.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({"x": 12, "y": 8, "blur": 0}), visible: true });
        doc.symbols.push(Symbol { dynamic: false, name: "Shadowed".into(), art: Arc::new(art) });
        let style = CharStyle { size: 40.0, ..Default::default() };
        let mut text = TextObject::point(Point::new(20.0, 60.0), "A", style.clone());
        text.runs.push(TextRun::inline(InlineArt::new("Shadowed"), style.clone()));
        text.runs.push(TextRun::new("B", style));
        let clip = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
        let id = clip.id;
        let covered = square(&mut doc, Rect::new(0.0, 0.0, 200.0, 100.0));
        let group = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(covered)], clip: true });
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, group).unwrap();
        doc.resolve_inline_art();

        let flat = super::flatten_raster_effects(&doc).unwrap();
        let art_box = |d: &Document| d.symbol_art_bounds("Shadowed").unwrap();
        assert!(art_box(&flat).x1 > art_box(&doc).x1 + 1.0, "the image of the shadow reaches past the art");
        let written = flat.node(id).unwrap();
        let NodeKind::Text(t) = &written.kind else { panic!("the clipping path is still type") };
        // The writers lay the letters out through this.
        let letters = Node { kind: NodeKind::Text(Box::new(flat.inline_resolved(t).into_owned())), ..written.clone() };
        let drawn = clip_outline(&letters).unwrap();
        let region = clip_outline(written).unwrap();
        assert!(!region.0.elements().is_empty());
        assert_eq!(region, drawn);
    }

    #[test]
    fn raster_type_group_preserves_glyphs_when_character_paint_becomes_an_image() {
        use std::sync::Arc;
        use vectorcraft_color::Paint;
        use vectorcraft_doc::{Effect, Node};

        for stroke in [false, true] {
            let mut doc = type_clip_fixture(false, false, false, true);
            let pieces_id = doc.alloc_id();
            let layer = Arc::make_mut(&mut doc.layers[0]);
            let clip = Arc::make_mut(&mut layer.children_mut().unwrap()[0]);
            let mask = &mut clip.children_mut().unwrap()[0];
            let text = Arc::make_mut(mask);
            let NodeKind::Text(t) = &mut text.kind else { panic!("text fixture") };
            t.type_path_paint = None;
            for run in &mut t.runs {
                if stroke {
                    run.style.fill = Paint::None;
                } else {
                    run.style.stroke = Paint::None;
                }
            }
            text.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 3}), visible: true });
            let mut pieces = Node::group(pieces_id, vec![mask.clone()]);
            pieces.extras_mut().clip_pieces = true;
            let glyphs = super::effects::clip_region_path(&pieces).unwrap();
            assert!(!glyphs.path_data().unwrap().subpaths.is_empty());
            *mask = Arc::new(pieces);

            let mut out = doc.clone();
            let mut report = super::FlattenReport::new(super::Which::All, &doc);
            let prepared = super::walk(&mut out, &doc.layers[0], &mut report).unwrap();
            let mut has_image = false;
            let mut keeps_glyph_clip = false;
            prepared.walk(&mut |n| {
                has_image |= matches!(n.kind, NodeKind::Image(_));
                if n.clips() {
                    let mask = &n.children().unwrap()[0];
                    keeps_glyph_clip |= mask.is_clipping_path() && mask.path_data() == glyphs.path_data();
                }
            });
            assert!(has_image, "character paint becomes an image; stroke={stroke}");
            assert!(keeps_glyph_clip, "clipped art stays inside the glyph outlines; stroke={stroke}");
        }
    }

    /// The Rasterize image of area type is turned with the type by the Transform effect after it when the
    /// blurred frame has only a hidden fill.
    #[test]
    fn a_blurred_frame_that_draws_nothing_leaves_the_image_of_its_text_in_place() {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, Effect};

        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let area = json!({"x": 20, "y": 20, "size": 48, "area": {"width": 160, "height": 120}, "text": "H"});
        let id = vectorcraft_doc::NodeId(s.execute("text.create", &area).unwrap()["id"].as_u64().unwrap());
        let mut doc = (*s.doc().unwrap().doc).clone();
        let fx = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
        let text = doc.node_mut(id).unwrap();
        text.appearance.effects =
            vec![fx("rasterize", json!({"useDocumentResolution": false, "resolution": 72})), fx("distort.transform", json!({"rotate": 30}))];
        let NodeKind::Text(t) = &mut text.kind else { panic!("area type") };
        let mut frame = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        frame.fill_mut().unwrap().visible = false;
        frame.effects.push(fx("blur.gaussian", json!({"radius": 3})));
        t.type_path_paint = Some(Box::new(frame));

        let mut report = super::FlattenReport::new(super::Which::All, &doc);
        let staged = super::staged_document(&doc, &mut report).unwrap();
        let (mut texts, mut turned) = (0, 0);
        staged.walk(|n| match &n.kind {
            NodeKind::Text(_) => texts += 1,
            NodeKind::Image(im) => turned += usize::from(im.xf.as_coeffs()[1].abs() > 1e-3),
            _ => {}
        });
        assert_eq!((texts, turned), (0, 1));
    }

    /// The groups that stand in for a symbol instance while its raster effects become images and
    /// while transparency is flattened take its effects without its Pathfinder effect.
    #[test]
    fn placed_symbols_leave_out_an_instances_pathfinder_effect() {
        use vectorcraft_doc::{Document, Effect, Node, NodeId, Symbol};

        let mut d = Document::new(100.0, 100.0);
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 30.0, 30.0));
        let art = Node::path(NodeId(800), square, vectorcraft_doc::Appearance::default_art());
        d.symbols.push(Symbol { dynamic: false, name: "S".into(), art: std::sync::Arc::new(art) });
        let mut n = Node::new(NodeId(900), NodeKind::SymbolInstance { symbol: "S".into(), xf: craft_geom::Affine::IDENTITY });
        for id in ["pathfinder.add", "stylize.dropShadow"] {
            n.appearance.effects.push(Effect { id: id.into(), params: json!({}), visible: true });
        }
        for group in [super::placed_symbol(&d, &n, true), crate::cmd::flatten::instance_group(&d, &n)] {
            let group = group.unwrap();
            assert!(matches!(group.kind, NodeKind::Group { .. }));
            assert_eq!(group.appearance.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["stylize.dropShadow"]);
        }
    }

    /// A repeat whose only raster effect is in a member's opacity mask needs no image in SVG Tiny 1.2,
    /// which has no masks.
    #[test]
    fn a_masks_effect_in_a_repeat_needs_no_image_without_masks() {
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Effect, Node, NodeId, OpacityMask, RepeatSpec};

        let square = |id| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 30.0, 30.0));
            Node::path(NodeId(id), path, Appearance::default_art())
        };
        let mut art = square(1);
        art.appearance.effects.push(Effect { id: "rasterize".into(), params: json!({}), visible: true });
        let member = square(2).with_mask(Some(Box::new(OpacityMask::new(art, true))));
        let repeat = Node::new(NodeId(3), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(member)], 5.0, 5.0)));
        let needed = [true, false].map(|filters| super::needs(&repeat, super::Which::Pixel { cmyk: false, filters }));
        assert_eq!(needed, [true, false]);
    }

    /// The turned images of the members of a repeat take all of the room for images. In SVG Tiny 1.2, which
    /// has no opacity masks, the turned image in the mask of a member takes none of it. In SVG with masks it
    /// does, and the repeat gets no images.
    #[test]
    fn turned_images_in_masks_take_no_room_in_a_file_without_masks() {
        use std::sync::Arc;
        use vectorcraft_doc::{Node, OpacityMask, RepeatSpec};

        let (mut doc, turned) = turned_square();
        doc.raster_effects_ppi = 72.0;
        let mut art = turned.clone();
        art.id = doc.alloc_id();
        let member = turned.with_mask(Some(Box::new(OpacityMask::new(art, true))));
        let spec = RepeatSpec::grid(vec![Arc::new(member)], 10.0, 10.0);
        let copies = spec.instances(Some(&doc));
        let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(spec));
        let left = [false, true].map(|filters| {
            let mut out = doc.clone();
            let mut report = super::FlattenReport::new(super::Which::Pixel { cmyk: false, filters }, &doc);
            report.live_raster.images = copies;
            super::staged(&mut out, &repeat, &mut report);
            (report.members_left.stripped.contains(&repeat.id), report.live_raster.images)
        });
        assert_eq!(left, [(false, 0), (true, copies)]);
    }

    /// Two shadows in different blend modes reserve the pixels of an image each, not twice those of an
    /// image that both would fit in. They share one Normal image when a white background of the upper image
    /// would cover the lower one, which it does not in Multiply.
    #[test]
    fn each_shadow_mode_reserves_its_own_image() {
        use vectorcraft_color::BlendMode;
        use vectorcraft_doc::setup::Background;
        use vectorcraft_doc::{Appearance, Document, Effect, Node};

        let cases: [(_, _, &[_]); _] = [
            (Background::Transparent, ["multiply", "screen"], &[BlendMode::Multiply, BlendMode::Screen]),
            (Background::White, ["screen", "multiply"], &[BlendMode::Screen, BlendMode::Multiply]),
            (Background::White, ["multiply", "screen"], &[BlendMode::Normal]),
        ];
        for (background, modes, blends) in cases {
            let mut d = Document::new(400.0, 400.0);
            d.raster_effects_ppi = 72.0;
            d.raster_effects.background = background;
            let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(190.0, 190.0, 210.0, 210.0));
            let mut n = Node::path(d.alloc_id(), square, Appearance::default_art());
            for (mode, offset) in modes.into_iter().zip([-100.0, 100.0]) {
                let params = json!({"mode": mode, "x": offset, "y": offset, "blur": 0.0, "opacity": 75.0});
                n.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params, visible: true });
            }
            let made = super::below_images(&mut d, &n, Default::default(), None).unwrap();
            let drawn: u64 =
                made.iter().map(|image| if let NodeKind::Image(im) = &image.kind { u64::from(im.width) * u64::from(im.height) } else { 0 }).sum();
            let pixels = 2 * super::raster_pixels(&d, &n, true, false) - 1;
            let full = super::FlattenReport::new(super::Which::All, &d).live_raster;
            let mut budget = super::LiveRasterBudget { images: 2, pixels, placements: 0, ..full };
            let before = budget.pixels;
            super::reserve_images(&mut d, &n, super::Which::All, None, &mut budget).unwrap();
            assert!(drawn > 0);
            assert_eq!((budget.images, before - budget.pixels), (2 - blends.len(), drawn), "{background:?}, {modes:?}");
            assert_eq!(made.iter().map(|image| image.blend).collect::<Vec<_>>(), blends, "{background:?}, {modes:?}");
        }
    }

    /// Two feathered fills, of which the upper one multiplies, take an image each where the file has blend modes,
    /// and one image together in a metafile.
    #[test]
    fn a_member_whose_fills_mix_reserves_one_image_for_a_metafile() {
        use super::Mixing;
        use vectorcraft_color::{BlendMode, Color, Paint};
        use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, Node};

        let mut d = Document::new(400.0, 400.0);
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(100.0, 100.0, 200.0, 200.0));
        let mut n = Node::path(d.alloc_id(), square, Appearance::basic(Paint::solid(Color::rgb8(108, 81, 36)), Paint::None, 0.0));
        let lower = n.appearance.fill_mut().unwrap();
        lower.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 5.0}), visible: true });
        let mut upper = lower.clone();
        upper.blend = BlendMode::Multiply;
        n.appearance.items.push(AppearanceItem::Fill(upper));
        let full = super::FlattenReport::new(super::Which::All, &d).live_raster;
        let taken = [Mixing::Kept, Mixing::Translucent, Mixing::Opaque].map(|mixing| {
            let mut budget = super::LiveRasterBudget { mixing, ..full };
            super::reserve_images(&mut d, &n, super::Which::All, None, &mut budget).unwrap();
            full.images - budget.images
        });
        assert_eq!(taken, [2, 1, 1]);
    }

    /// A blue fill that multiplies and has a Feather.
    fn multiplied_fill() -> vectorcraft_doc::AppearanceItem {
        use vectorcraft_color::{BlendMode, Color, Paint};
        use vectorcraft_doc::{AppearanceItem, Effect, FillLayer};

        let mut fill = FillLayer::new(Paint::solid(Color::rgb8(32, 96, 208)));
        fill.blend = BlendMode::Multiply;
        fill.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 5.0}), visible: true });
        AppearanceItem::Fill(fill)
    }

    /// A group with a brown square and [`multiplied_fill`] over it.
    fn group_that_mixes(doc: &mut vectorcraft_doc::Document) -> vectorcraft_doc::Node {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, Node};

        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 90.0, 90.0));
        let brown = Appearance::basic(Paint::solid(Color::rgb8(108, 81, 36)), Paint::None, 0.0);
        let member = Node::path(doc.alloc_id(), square, brown);
        let mut group = Node::group(doc.alloc_id(), vec![std::sync::Arc::new(member)]);
        group.appearance.items.push(multiplied_fill());
        group
    }

    /// A document, and area type of it with a white frame and [`multiplied_fill`] over its characters.
    fn framed_type_that_mixes() -> (vectorcraft_doc::Document, vectorcraft_doc::Node) {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::Appearance;

        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let area = json!({"x": 20, "y": 20, "size": 48, "area": {"width": 160, "height": 120}, "text": "H"});
        let id = vectorcraft_doc::NodeId(s.execute("text.create", &area).unwrap()["id"].as_u64().unwrap());
        let doc = (*s.doc().unwrap().doc).clone();
        let mut text = doc.node(id).unwrap().clone();
        text.appearance.items.push(multiplied_fill());
        let NodeKind::Text(t) = &mut text.kind else { panic!("area type") };
        t.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0)));
        (doc, text)
    }

    /// How many images the limit counts for `n` in a file that keeps blend modes, in an EMF, and in a WMF or PICT.
    fn stage_images_reserved(doc: &vectorcraft_doc::Document, n: &vectorcraft_doc::Node) -> [usize; 3] {
        use super::Mixing;

        let full = super::FlattenReport::new(super::Which::All, doc).live_raster;
        [Mixing::Kept, Mixing::Translucent, Mixing::Opaque].map(|mixing| {
            let mut budget = super::LiveRasterBudget { mixing, ..full };
            super::reserve_stage_images(doc, n, 1, None, &mut budget).unwrap();
            full.images - budget.images
        })
    }

    /// A metafile has one image of a group or layer whose fill multiplies over the members, and the limit on images
    /// counts it. There is none for a template layer, and none for a fill without a raster effect.
    #[test]
    fn a_group_whose_fill_mixes_reserves_one_image_for_a_metafile() {
        use vectorcraft_doc::{Document, Node};

        let mut doc = Document::new(100.0, 100.0);
        let group = group_that_mixes(&mut doc);
        let mut layer = Node::clone(&doc.layers[0]);
        layer.appearance = group.appearance.clone();
        layer.children_mut().unwrap().push(group.children().unwrap()[0].clone());
        let mut template = layer.clone();
        let NodeKind::Layer { template: on, .. } = &mut template.kind else { panic!("a layer") };
        *on = true;
        let mut vector = group.clone();
        vector.appearance.items[0].effects_mut().clear();
        for (what, n, want) in
            [("group", &group, [0, 1, 1]), ("layer", &layer, [0, 1, 1]), ("template", &template, [0; 3]), ("no effect", &vector, [0; 3])]
        {
            assert_eq!(stage_images_reserved(&doc, n), want, "{what}");
        }
    }

    /// An instance that gives a member of the symbol's group another color shows that color under the fill of the
    /// group, in one image that takes the place of the instance.
    #[test]
    fn an_instance_with_changed_parts_keeps_them_in_the_image_of_a_group_whose_fill_mixes() {
        use std::sync::Arc;
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Document, Symbol, SymbolOverride};

        let mut doc = Document::new(100.0, 100.0);
        let art = group_that_mixes(&mut doc);
        doc.symbols.push(Symbol { dynamic: true, name: "S".into(), art: Arc::new(art) });
        let mut instance = instance_of(&mut doc, "S");
        let fill = Some(Paint::solid(Color::rgb(1.0, 1.0, 0.0)));
        instance.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![0], fill, ..Default::default() }];
        doc.insert(Some(doc.layers[0].id), 0, instance).unwrap();

        let mut report = super::FlattenReport::new(super::Which::All, &doc);
        report.mixing = super::Mixing::Opaque;
        report.live_raster.mixing = super::Mixing::Opaque;
        let out = super::staged_document(&doc, &mut report).unwrap();
        assert_eq!(images_and_effects(&out.layers[0]), (1, vec![]));
        let area = craft_geom::Rect::new(50.0, 50.0, 51.0, 51.0);
        let drawn = vectorcraft_render::Renderer::new().render_region(&out, area, 1.0, false);
        // Blue that multiplies with yellow is a dark green.
        let off = [32, 96, 0, 255].iter().zip(&drawn.pixels[..4]).map(|(want, got)| got.abs_diff(*want)).max();
        assert!(off < Some(4), "{:?}", &drawn.pixels[..4]);
    }

    /// An instance that gives the framed type of its symbol another color or another stroke width gets an image of
    /// its own, in a layer and in a placed file. An instance without changes stays an instance, which shows the
    /// image in the symbol and takes none from the limit. "Around" shows the type beside type of its own, and its
    /// instances do the same. "Holder" has an instance that changes the type. Its instances share that image until
    /// one of them changes another part of it.
    #[test]
    fn only_the_instance_that_changes_framed_type_gets_an_image_of_its_own() {
        use std::sync::Arc;
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, Node, Symbol, SymbolOverride};

        let white = |path: Vec<u32>| vec![SymbolOverride { path, fill: Some(Paint::solid(Color::WHITE)), ..Default::default() }];
        let (mut file, text) = framed_type_that_mixes();
        let mut own = text.clone();
        own.id = file.alloc_id();
        let [inner, mut white_inner] = [(); 2].map(|()| instance_of(&mut file, "S"));
        white_inner.extras_mut().symbol_overrides = white(vec![]);
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let square = Node::path(file.alloc_id(), square, Appearance::default_art());
        let around = Node::group(file.alloc_id(), vec![Arc::new(own), Arc::new(inner)]);
        let holder = Node::group(file.alloc_id(), vec![Arc::new(square), Arc::new(white_inner)]);
        for (name, art) in [("S", text), ("Around", around), ("Holder", holder)] {
            file.symbols.push(Symbol { dynamic: true, name: name.into(), art: Arc::new(art) });
        }
        // The second of two instances gives a part another color or scales the strokes. The numbers are those of the
        // instances that are left, of the images beside them and of the images in the symbol.
        for (byte, name, part, strokes, [left, beside, shared]) in [
            (93, "S", Some(vec![]), None, [1, 1, 1]),
            (94, "S", None, Some(2.0), [1, 1, 1]),
            (95, "Around", Some(vec![0]), None, [2, 1, 1]),
            (96, "Around", Some(vec![1]), None, [1, 2, 1]),
            (97, "Around", None, Some(2.0), [1, 2, 1]),
            (98, "Holder", None, None, [2, 0, 1]),
            (99, "Holder", Some(vec![0]), None, [0, 2, 0]),
        ] {
            let what = format!("{name}, another color at {part:?}, strokes scaled by {strokes:?}");
            let [plain, mut changed] = [(); 2].map(|()| instance_of(&mut file, name));
            changed.extras_mut().symbol_overrides = part.map(white).unwrap_or_default();
            changed.extras_mut().art_stroke_scale = strokes;
            let key = format!("engine-changed-frame-{byte}");
            let (host, _) = placing(&key, byte, file.clone(), vec![plain.clone(), changed.clone()]);
            let mut doc = file.clone();
            for n in [plain, changed] {
                doc.insert(Some(doc.layers[0].id), 0, n).unwrap();
            }

            for (place, source) in [("layer", &doc), ("placed file", &host)] {
                let mut report = super::FlattenReport::new(super::Which::All, source);
                report.mixing = super::Mixing::Opaque;
                report.live_raster.mixing = super::Mixing::Opaque;
                let out = super::staged_document(source, &mut report).unwrap();
                let art = if place == "layer" { (*out.layers[0]).clone() } else { out.placed_file_art(&key).unwrap() };
                let mut changes = vec![];
                art.walk(&mut |n| {
                    if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
                        changes.push(super::moved::changes_symbol_art(n));
                    }
                });
                assert_eq!(changes, vec![false; left], "{what}, {place}: only instances without changes are left");
                assert_eq!(images_and_effects(&art).0, beside, "{what}, {place}: images beside them");
                let symbol = out.symbols.iter().find(|s| s.name.ends_with(name)).expect("the symbol of both");
                assert_eq!(images_and_effects(&symbol.art).0, shared, "{what}, {place}: images in the symbol");
            }
        }
    }

    /// On a page whose objects knock each other out, the image of a group whose fill mixes shows the top member
    /// without the member below it, as the canvas does.
    #[test]
    fn the_image_of_a_group_whose_fill_mixes_keeps_the_knockout_of_the_page() {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, Document};

        let mut doc = Document::new(100.0, 100.0);
        doc.page_knockout = true;
        let mut group = group_that_mixes(&mut doc);
        let mut upper = vectorcraft_doc::Node::clone(&group.children().unwrap()[0]);
        upper.id = doc.alloc_id();
        upper.appearance = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0).into();
        upper.opacity = 0.5;
        group.children_mut().unwrap().push(std::sync::Arc::new(upper));
        doc.insert(Some(doc.layers[0].id), 0, group).unwrap();

        let mut report = super::FlattenReport::new(super::Which::All, &doc);
        report.mixing = super::Mixing::Opaque;
        report.live_raster.mixing = super::Mixing::Opaque;
        let out = super::staged_document(&doc, &mut report).unwrap();
        assert_eq!(images_and_effects(&out.layers[0]), (1, vec![]));
        let area = craft_geom::Rect::new(50.0, 50.0, 51.0, 51.0);
        for (what, d) in [("canvas", &doc), ("file", &out)] {
            let drawn = vectorcraft_render::Renderer::new().render_region(d, area, 1.0, false);
            // Blue that multiplies with white alone stays blue. The brown member would make it darker.
            let off = [32, 96, 208, 255].iter().zip(&drawn.pixels[..4]).map(|(want, got)| got.abs_diff(*want)).max();
            assert!(off < Some(4), "{what}: {:?}", &drawn.pixels[..4]);
        }
    }

    /// A group whose fill mixes stays a group when its image cannot be made. A member that Transform effects move still
    /// becomes an image, and the fill, a path over it, keeps its blend mode and its Feather.
    #[test]
    fn a_group_whose_fill_mixes_keeps_its_members_when_it_gets_no_image() {
        use super::effects::render_allowance::{Allowance, with_allowance};
        use vectorcraft_color::BlendMode;
        use vectorcraft_doc::{Document, Effect, Node};

        let mut doc = Document::new(100.0, 100.0);
        let mut group = group_that_mixes(&mut doc);
        let mut member = Node::clone(&group.children().unwrap()[0]);
        for (id, params) in [("rasterize", json!({})), ("distort.transform", json!({"moveH": 5}))] {
            member.appearance.effects.push(Effect { id: id.into(), params, visible: true });
        }
        group.children_mut().unwrap()[0] = std::sync::Arc::new(member);
        doc.insert(Some(doc.layers[0].id), 0, group).unwrap();

        let mut report = super::FlattenReport::new(super::Which::All, &doc);
        report.mixing = super::Mixing::Opaque;
        report.live_raster.mixing = super::Mixing::Opaque;
        let none_left = Allowance { images: 0, pixels: 0, refused: true };
        let out = with_allowance(none_left, || super::staged_document(&doc, &mut report)).0.unwrap();
        let group = &out.layers[0].children().unwrap()[0];
        assert!(matches!(group.kind, NodeKind::Group { .. }));
        assert_eq!(images_and_effects(group).0, 1);
        let mut feathered = vec![];
        group.walk(&mut |n| feathered.extend(n.appearance.items.iter().filter(|i| !i.effects().is_empty()).map(|i| i.blend())));
        assert_eq!(feathered, [BlendMode::Multiply]);
    }

    /// Whether type with a painted frame needs staging in a file depends on how its fills mix, also when a Transform
    /// effect moves all of it, in a group, in an opacity mask, and in a placed file.
    #[test]
    fn moved_framed_type_whose_fills_mix_is_found_wherever_it_is() {
        use super::Mixing;
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Effect, Node, OpacityMask};

        let (mut doc, mut text) = framed_type_that_mixes();
        text.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true });
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 200.0, 200.0));
        let masked = Node::path(doc.alloc_id(), square, Appearance::default_art());
        let masked = masked.with_mask(Some(Box::new(OpacityMask::new(text.clone(), true))));
        let group = Node::group(doc.alloc_id(), vec![Arc::new(text.clone())]);
        let files = [Mixing::Kept, Mixing::Translucent, Mixing::Opaque];
        for (place, n) in [("alone", &text), ("group", &group), ("mask", &masked)] {
            let found = files.map(|mixing| super::holds_stage(n, super::Target { mixing, ..blending(&doc) }));
            assert_eq!(found, [false, true, true], "{place}");
        }

        let (host, _) = placing("engine-file-framed-type", 92, doc.clone(), vec![text]);
        let staged = files.map(|mixing| {
            let mut report = super::FlattenReport::new(super::Which::All, &host);
            (report.mixing, report.live_raster.mixing) = (mixing, mixing);
            super::staged_document(&host, &mut report).is_some()
        });
        assert_eq!(staged, [false, true, true], "placed file");
    }

    /// An EMF holds the opacity of a gradient and of its stops, except in a contour gradient, which is one opaque
    /// color there, and in a stroke with a brush at partial opacity. A WMF or PICT holds none of them. The black shadow
    /// of each fill or stroke has one color with its blend mode and without it.
    #[test]
    fn a_contour_gradient_that_fades_mixes_in_an_emf() {
        use super::Mixing;
        use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
        use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, FillLayer, Node, StrokeLayer};

        let mut doc = Document::new(100.0, 100.0);
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 90.0, 90.0));
        let id = doc.alloc_id();
        for (item, kind, opacity, stop, want) in [
            ("fill", GradientKind::Linear, 0.6, 1.0, [false, true]),
            ("fill", GradientKind::Linear, 1.0, 0.6, [false, true]),
            ("fill", GradientKind::Radial, 0.6, 1.0, [false, true]),
            ("fill", GradientKind::Radial, 1.0, 0.6, [false, true]),
            ("fill", GradientKind::Diamond, 0.6, 1.0, [false, true]),
            ("fill", GradientKind::Diamond, 1.0, 0.6, [false, true]),
            ("fill", GradientKind::Freeform, 0.6, 1.0, [false, true]),
            ("fill", GradientKind::Conic, 1.0, 0.6, [false, true]),
            ("fill", GradientKind::Contour, 0.6, 1.0, [true, true]),
            ("fill", GradientKind::Contour, 1.0, 0.6, [true, true]),
            ("fill", GradientKind::Contour, 1.0, 1.0, [false, false]),
            ("stroke", GradientKind::Linear, 0.6, 1.0, [false, true]),
            ("brush", GradientKind::Linear, 0.6, 1.0, [true, true]),
            ("brush", GradientKind::Linear, 1.0, 1.0, [false, true]),
        ] {
            let stops = [0.0, 1.0].map(|offset| GradientStop { opacity: stop, ..GradientStop::new(offset, Color::WHITE) });
            let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(kind, stops.to_vec()))));
            let mut over = if item == "fill" {
                AppearanceItem::Fill(FillLayer { opacity, ..FillLayer::new(paint) })
            } else {
                let brush = (item == "brush").then(|| "3 pt. Round".to_string());
                AppearanceItem::Stroke(StrokeLayer { opacity, brush, ..StrokeLayer::new(paint, 8.0) })
            };
            over.effects_mut().push(Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });
            let mut n = Node::path(id, square.clone(), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            n.appearance.items.push(over);
            let mixes = [Mixing::Translucent, Mixing::Opaque].map(|mixing| super::rows_mix(&n, mixing));
            assert_eq!(mixes, want, "{item}, {kind:?}, opacity {opacity}, stops {stop}");
        }
    }

    /// In a metafile, staging makes one image of type and its painted frame when a fill of the type multiplies over
    /// them. The limit on images counts it.
    #[test]
    fn framed_type_whose_fills_mix_reserves_the_image_that_staging_makes() {
        let (doc, text) = framed_type_that_mixes();
        assert_eq!(stage_images_reserved(&doc, &text), [0, 1, 1]);
    }

    /// Type and its painted frame both have Rasterize and then Transform. Staging makes the image of the frame in each
    /// copy of the type, and the limits count these images and their pixels once each. This also holds with a shadow
    /// on the type. The image of a group with the type in it counts the same pixels.
    #[test]
    fn moved_framed_type_takes_the_images_of_its_frame_once() {
        use vectorcraft_doc::{Effect, Node};

        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let moved = |copies: usize| vec![effect("rasterize", json!({})), effect("distort.transform", json!({"moveH": 5, "copies": copies}))];
        let (doc, mut text) = framed_type_that_mixes();
        text.appearance.items.pop();
        let NodeKind::Text(t) = &mut text.kind else { panic!("area type") };
        t.type_path_paint.as_mut().unwrap().effects = moved(0);

        let full = super::FlattenReport::new(super::Which::All, &doc).live_raster;
        let taken = |n: &Node| {
            let mut budget = full;
            super::reserve_stage_images(&doc, n, 1, None, &mut budget).unwrap();
            (full.images - budget.images, full.pixels - budget.pixels)
        };
        let (images, pixels) = taken(&text.type_path_shape().unwrap());
        assert!(images == 1 && pixels > 0, "{images} images, {pixels} pixels");

        for (copies, shadow) in [(0, false), (0, true), (2, false), (2, true)] {
            let mut n = text.clone();
            n.appearance.effects = moved(copies);
            if shadow {
                n.appearance.effects.push(effect("stylize.dropShadow", json!({})));
            }
            let shown = copies + 1;
            let mut report = super::FlattenReport::new(super::Which::All, &doc);
            let staged = super::staged(&mut doc.clone(), &n, &mut report).unwrap();
            assert_eq!(images_and_effects(&staged).0, shown, "images made, {copies} copies, shadow {shadow}");
            assert_eq!(taken(&n), (shown, pixels * shown as u64), "{copies} copies, shadow {shadow}");
            let group = Node::group(n.id, vec![std::sync::Arc::new(n)]);
            assert_eq!(super::nested_stage_pixels(&doc, &group, 8), pixels * shown as u64, "{copies} copies, shadow {shadow}, in a group");
        }
    }

    /// The painted frame of type holds an image that moves, and a stroke of the type has a shadow whose white
    /// background would cover the frame. PDF has one image of the type with its frame, which shows the image of the
    /// frame. SVG keeps the shadow as a filter and has only the image of the frame. Each fits where one image is left.
    #[test]
    fn framed_type_reserves_the_image_of_a_shadow_only_where_the_file_has_one() {
        use super::Which;
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, Effect};

        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let area = json!({"x": 20, "y": 20, "size": 48, "area": {"width": 160, "height": 120}, "text": "H"});
        let id = vectorcraft_doc::NodeId(s.execute("text.create", &area).unwrap()["id"].as_u64().unwrap());
        let mut doc = (*s.doc().unwrap().doc).clone();
        doc.raster_effects.background = vectorcraft_doc::Background::White;
        let mut text = doc.node(id).unwrap().clone();
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        text.appearance.set_stroke(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        let shadow = json!({"mode": "normal", "x": 7, "y": 7, "blur": 0, "opacity": 100});
        text.appearance.stroke_mut().unwrap().effects.push(effect("stylize.dropShadow", shadow));
        let mut frame = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
        frame.effects = vec![effect("rasterize", json!({})), effect("distort.transform", json!({"moveH": 5}))];
        let NodeKind::Text(t) = &mut text.kind else { panic!("area type") };
        t.type_path_paint = Some(Box::new(frame));
        let left = [Which::All, Which::Pixel { cmyk: false, filters: true }].map(|which| {
            let full = super::FlattenReport::new(which, &doc).live_raster;
            let mut budget = super::LiveRasterBudget { images: 1, ..full };
            super::reserve_stage_images(&doc, &text, 1, None, &mut budget).map(|()| budget.images)
        });
        assert_eq!(left, [Some(0); 2]);
    }

    /// A see-through Rasterize image of ink amounts takes a second image for its opacity mask, and one in a
    /// file of RGB images does not.
    #[test]
    fn a_member_reserves_an_opacity_mask_only_with_ink_amounts() {
        use vectorcraft_doc::ColorMode;

        let (mut doc, mut square) = turned_square();
        doc.color_mode = ColorMode::Cmyk;
        square.appearance.effects.truncate(1);
        square.appearance.effects[0].params = json!({"colorModel": "document", "background": "transparent"});
        let full = super::FlattenReport::new(super::Which::All, &doc).live_raster;
        let taken = [true, false].map(|inks| {
            let mut budget = super::LiveRasterBudget { inks, ..full };
            super::reserve_images(&mut doc, &square, super::Which::All, None, &mut budget).unwrap();
            full.images - budget.images
        });
        assert_eq!(taken, [2, 1]);
    }

    /// The turned images and the shadows of the members of one repeat come out of the same image limit.
    /// Without room for the shadows, their effects stay on the members, and the group is listed.
    #[test]
    fn the_shadows_beside_turned_images_count_toward_the_same_limit() {
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Effect, Node, RepeatSpec};

        let (mut doc, turned) = turned_square();
        doc.raster_effects_ppi = 72.0;
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(40.0, 10.0, 60.0, 30.0));
        let mut shaded = Node::path(doc.alloc_id(), square, Appearance::default_art());
        shaded.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });
        let spec = RepeatSpec::grid(vec![Arc::new(turned), Arc::new(shaded)], 10.0, 10.0);
        let copies = spec.instances(Some(&doc));
        let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(spec));
        let id = repeat.id;
        doc.insert(Some(doc.layers[0].id), 0, repeat).unwrap();

        for (limit, made) in [(copies, copies), (2 * copies, 2 * copies)] {
            let mut report = super::FlattenReport::new(super::Which::All, &doc);
            report.live_raster.images = limit;
            let flat = super::flatten(&doc, &mut report).unwrap();
            let mut images = 0;
            flat.layers[0].walk(&mut |n| images += usize::from(matches!(n.kind, NodeKind::Image(_))));
            assert_eq!((images, report.live_raster.images), (made, 0), "a limit of {limit}");
            assert_eq!(report.members_left.unmade.contains(&id), limit == copies, "a limit of {limit}");
        }
    }

    /// The group that keeps the Rasterize effects of its members for want of room is in the prepared
    /// document under the listed id, where the SVG warning finds it. So is the art of the repeat that has no
    /// images, without room for the turned ones either. With room for all, there is no warning.
    #[test]
    fn the_svg_warning_finds_the_group_without_room_for_its_other_images() {
        use std::sync::Arc;
        use vectorcraft_doc::{Node, RepeatSpec};

        let (mut doc, turned) = turned_square();
        doc.raster_effects_ppi = 72.0;
        let mut still = turned.clone();
        still.id = doc.alloc_id();
        still.appearance.effects.truncate(1);
        let spec = RepeatSpec::grid(vec![Arc::new(turned), Arc::new(still)], 10.0, 10.0);
        let copies = spec.instances(Some(&doc));
        let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(spec));
        doc.insert(Some(doc.layers[0].id), 0, repeat).unwrap();

        let warned = [copies - 1, copies, 2 * copies].map(|limit| {
            let mut report = super::FlattenReport::new(super::Which::Pixel { cmyk: false, filters: true }, &doc);
            report.live_raster.images = limit;
            let flat = super::flatten(&doc, &mut report).unwrap();
            (flat.images.is_empty(), super::holds_member_effects(&flat, true, &report.members_left))
        });
        assert_eq!(warned, [(true, true), (false, true), (false, false)]);
    }

    /// Live objects made as copies share the id 0. One whose turned image had no room in staging stays
    /// live, and another with a shadow still becomes a group.
    #[test]
    fn a_live_copy_without_room_does_not_keep_the_other_copies_live() {
        use std::sync::Arc;
        use vectorcraft_doc::{Effect, Node, NodeId, RepeatSpec};

        let (mut doc, turned) = turned_square();
        doc.raster_effects_ppi = 72.0;
        let mut shaded = turned.clone();
        shaded.appearance.effects = vec![Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true }];
        let mut report = super::FlattenReport::new(super::Which::All, &doc);
        let [no_room, other] =
            [turned, shaded].map(|source| Node::new(NodeId(0), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(source)], 10.0, 10.0))));
        report.record_staging_fallback(&no_room);
        let made = [&no_room, &other].map(|n| super::live_object_group(&mut doc, n, &mut report).map(|group| group.kind_label()));
        assert_eq!(made, [None, Some("Group")]);
    }

    /// An effect image and its opacity mask count as two of the images Expand Appearance makes in a CMYK
    /// document, where the mask is an image of its own.
    #[test]
    fn an_effect_image_and_its_mask_each_count_as_an_image() {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, NodeId};

        for (mode, images) in [("cmyk", 2), ("rgb", 1)] {
            for (effect, below) in [("stylize.feather", false), ("stylize.dropShadow", true)] {
                let mut s = Session::new();
                s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": mode})).unwrap();
                s.execute("document.rasterEffectsSettings", &json!({"resolution": 72})).unwrap();
                let id = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
                s.execute("effect.apply", &json!({"effect": effect, "ids": [id]})).unwrap();
                let mut d = (*s.doc().unwrap().doc).clone();
                let black = Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), Paint::None, 0.0);
                d.node_mut(NodeId(id)).unwrap().appearance.items = black.items;
                let n = d.node(NodeId(id)).unwrap().clone();
                let counted = super::raster_images(&d, &n, below, true);
                let made = super::raster_image(&mut d, &n, below, true).unwrap();
                assert_eq!((counted, super::images_made(&made)), (images, images), "{mode}, {effect}");
            }
        }
    }
}
