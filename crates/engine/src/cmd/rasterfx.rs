//! Effect → Document Raster Effects Settings, and raster effects for PDF export.
//!
//! PDF has no live shadows, glows or blurs, so PDF export receives a copy of the document in which
//! every object with a raster effect (any kind of object, or one of its fills or strokes) is
//! accompanied by an image rendered with the document's raster effects settings (resolution, colour
//! model, background, anti-aliasing, room around the art). Shadows and outer glows only add the
//! effect: the image (of the shadows and glows alone) goes under the untouched vector object.
//! Effects that change the object itself (inner glow, feather, Gaussian blur) replace it
//! with the image. An object whose only raster effect is a Rasterize of its own is replaced with
//! process-color image Object › Rasterize makes with that effect's options, or a group of images
//! keeping its spot inks when Preserve Spot Colors applies ([`spots`]). Expand Appearance makes
//! its images with the same helpers.
//!
//! SVG has filters for shadows, glows, blurs and feathers but none for the Photoshop-style
//! effects (Radial Blur, Unsharp Mask…) or Rasterize. Darkness shadows also need rendered images
//! when source colors or gradients cannot be represented by an RGB component-transfer filter.
//! SVG export prepares these images with [`flatten_pixel_effects`].

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, Rect};
use craft_image_codecs::PngCompression;
use serde_json::{Map, Value, json};
use vectorcraft_color::{BlendMode, Paint};
use vectorcraft_doc::rastersettings::MAX_ADD_AROUND;
use vectorcraft_doc::symbol_overrides::root_shown;
use vectorcraft_doc::{
    Appearance, AppearanceItem, ColorMode, Document, Effect, ImageBlob, ImageObject, Knockout, Node, NodeId, NodeKind, RasterColorModel, StrokeLayer,
};
pub(crate) use vectorcraft_engine_art::clip_group;
use vectorcraft_render::addons::halftone::{UNCUT_STROKES_WARNING, uncut_strokes};
pub(crate) use vectorcraft_render::effects::raster_fx_below;
use vectorcraft_render::effects::{self, RasterFx, effect_mode};
use vectorcraft_render::{AntiAlias, RenderOptions};

use super::{CommandSpec, Result, Session, bad, cmd, has_doc};

mod masks;
mod report;
mod shadow_cache;
mod spots;
use report::FlattenReport;
use shadow_cache::ShadowCache;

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

/// Render `nodes` alone over transparency with the anti-aliasing and the kinds of art that `how`
/// asks for: (premultiplied pixels, width, height). Templates are left out.
fn render(doc: &mut Document, nodes: Vec<Node>, region: Rect, scale: f64, how: RenderOptions) -> vectorcraft_render::Rendered {
    struct RestoreLayers<'a> {
        doc: &'a mut Document,
        original: Vec<Arc<Node>>,
    }

    impl Drop for RestoreLayers<'_> {
        fn drop(&mut self) {
            std::mem::swap(&mut self.doc.layers, &mut self.original);
        }
    }

    let mut layer = Node::layer(NodeId(u64::MAX), "raster", vectorcraft_doc::LayerColor::Preset(0));
    if let Some(ch) = layer.children_mut() {
        *ch = nodes.into_iter().map(Arc::new).collect();
    }
    // Keep the same resource tables, including images made by earlier effects, without
    // copying them for each render. Restore the original layers even if rendering unwinds.
    let original = std::mem::replace(&mut doc.layers, vec![Arc::new(layer)]);
    let scoped = RestoreLayers { doc, original };
    let mut r = vectorcraft_render::Renderer::new();
    r.threads = 0;
    // Art Optimized is supersampled, as in exports: shapes meeting edge to edge leave no seam.
    let opts = RenderOptions { skip_templates: true, supersample: true, rasterize_bands: true, ..how };
    r.render_region_with(scoped.doc, region, scale, &opts)
}

/// The note for an image that couldn't be decoded and drew nothing.
pub const UNDECODED: &str = "an image couldn't be decoded and is missing from the picture";

/// The note for pixels drawn since [`vectorcraft_render::decode_failures`] stood at `failed`, when
/// an image among them couldn't be decoded and so drew nothing; `None` otherwise.
pub(crate) fn undecoded_warning(failed: u64) -> Option<&'static str> {
    (vectorcraft_render::decode_failures() > failed).then_some(UNDECODED)
}

/// Reports white strokes left in halftone dots since the count was `before`.
pub(crate) fn uncut_strokes_warning(before: u64) -> Option<&'static str> {
    (uncut_strokes() != before).then_some(UNCUT_STROKES_WARNING)
}

/// The note for an eligible Rasterize image drawn at the surrounding drawing's resolution.
pub(crate) const RASTERIZE_BAND_FALLBACK: &str =
    "a Rasterize image could not be drawn on its own grid and was made at the resolution of the drawing around it";

/// [`RASTERIZE_BAND_FALLBACK`] when an eligible Rasterize image was drawn at the surrounding
/// drawing's resolution since `before`.
pub(crate) fn rasterize_band_warning(before: u64) -> Option<&'static str> {
    (vectorcraft_render::rasterize_band_fallbacks() != before).then_some(RASTERIZE_BAND_FALLBACK)
}

/// [`effects::GROUP_EFFECTS_LEFT_OUT`] when baking has left out the effects of a group or layer since
/// [`effects::group_effects_left_out`] stood at `before`, unless one of the warnings `given` says that
/// they can be missing.
pub(crate) fn group_effects_warning<'a>(before: u64, mut given: impl Iterator<Item = &'a str>) -> Option<&'static str> {
    let left_out = effects::group_effects_left_out() != before;
    let told = given.any(|w| w == effects::REPEATER_UNDISTORTED || w == effects::GROUP_EFFECTS_LEFT_OUT);
    (left_out && !told).then_some(effects::GROUP_EFFECTS_LEFT_OUT)
}

/// Add [`group_effects_warning`] to `warnings`.
pub(crate) fn note_group_effects(before: u64, warnings: &mut Vec<String>) {
    let warning = group_effects_warning(before, warnings.iter().map(String::as_str));
    warnings.extend(warning.map(str::to_owned));
}

/// What `draw` returns, with the notes a raster export gives for the pixels it draws on this thread,
/// in a PNG export's order: an image that couldn't be decoded ([`undecoded_warning`]), then a
/// Rasterize image made at the surrounding drawing's resolution, then white strokes left in halftone dots.
pub fn with_render_warnings<R>(draw: impl FnOnce() -> R) -> (R, Vec<&'static str>) {
    let failed = vectorcraft_render::decode_failures();
    let band_fallbacks = vectorcraft_render::rasterize_band_fallbacks();
    let uncut_before = uncut_strokes();
    let drawn = draw();
    let warnings = undecoded_warning(failed).into_iter().chain(rasterize_band_warning(band_fallbacks)).chain(uncut_strokes_warning(uncut_before));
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
/// no notes.
pub fn with_png_export_warnings<R>(doc: &Document, artboard: usize, draw: impl FnOnce(&Document) -> R) -> (R, Vec<String>) {
    use vectorcraft_render::effects::stroke::{STROKE_OUTLINE_LOBES, with_lobe_fallback};

    let (full, linked) = super::place::document::full_documents(doc);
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
    warnings.extend(super::fonts::substitution_warning(shown, &shown.layers, Some(&regions), super::fileio::HiddenArtwork::Omitted));
    warnings.extend(linked);
    (drawn, warnings)
}

/// Pixels per point of raster effects rendered as images (the document's raster effects
/// resolution).
pub(crate) fn effects_scale(doc: &Document) -> f64 {
    (doc.raster_effects_ppi / 72.0).clamp(1.0 / 72.0, 2400.0 / 72.0)
}

/// The region [`effect_image`] renders `whole` over in `d`, and the scale it renders at (`scale`, or
/// less for an image past 64 Mpx or a side the renderer can't address). `None` when it paints
/// nothing, when the area it covers overflows `f64` or the scale is not positive.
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
    let region = Rect::new(b.x0, b.y0, b.x0 + (b.width() * scale).ceil().max(1.0) / scale, b.y0 + (b.height() * scale).ceil().max(1.0) / scale);
    Some((region, scale))
}

/// What [`effect_image`]'s image holds.
pub(crate) enum Holds<'a> {
    /// All the object paints.
    Everything,
    /// Its shadows and outer glows alone, under its art too.
    Shadows,
    /// What the effects add around this art, the object without them: the coverage of the art is
    /// knocked out.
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
/// positive, or when its PNG can't be encoded. Art that keeps the spot inks it is painted with
/// makes a group of images ([`spots::group`]).
pub(crate) fn effect_image(out: &mut Document, whole: &Node, holds: Holds, scale: f64, compression: PngCompression) -> Option<Node> {
    effect_image_with_cache(out, whole, holds, scale, compression, None, None)
}

/// [`effect_image`] with the kept images of shadows, for a job that prints the spot inks of
/// `spot_plates` on plates of their own ([`spots::Spots::for_plates`]).
fn effect_image_with_cache(
    out: &mut Document,
    whole: &Node,
    holds: Holds,
    scale: f64,
    compression: PngCompression,
    cache: Option<&mut ShadowCache>,
    spot_plates: Option<&BTreeSet<String>>,
) -> Option<Node> {
    debug_assert!(cache.is_none() || matches!(holds, Holds::Shadows));
    let (region, scale) = effect_region(out, whole, scale)?;
    let key = cache.as_ref().and_then(|cache| cache.key(out, whole, region, scale, compression));
    if let Some((cache, key)) = cache.as_ref().zip(key.as_ref())
        && let Some((blob, size)) = cache.get(key)
    {
        return Some(effect_node(out, blob, size, region, scale));
    }
    let look = out.raster_effects.clone();
    // Anti-alias off: hard edges (the effects themselves stay smooth).
    let anti_alias = if look.anti_alias { AntiAlias::Art } else { AntiAlias::None };
    if matches!(holds, Holds::Everything)
        && let Some(found) = spots::Spots::for_plates(out, whole, spot_plates)
        && let Some(images) = effect_images_in_spots(out, whole, &found, region, scale, anti_alias)
    {
        return Some(images);
    }
    #[cfg(test)]
    if matches!(holds, Holds::Shadows) {
        SHADOW_RENDER_PASSES.with(|count| count.set(count.get() + 1));
    }
    let shadows_only = matches!(holds, Holds::Shadows);
    let mut img = render(out, vec![whole.clone()], region, scale, RenderOptions { anti_alias, shadows_only, ..Default::default() });
    if let Holds::Around(bare) = holds {
        let obj = render(out, vec![bare.clone()], region, scale, RenderOptions { anti_alias, ..Default::default() });
        for (px, o) in img.pixels.as_chunks_mut::<4>().0.iter_mut().zip(obj.pixels.as_chunks::<4>().0) {
            let keep = 1.0 - o[3] as f32 / 255.0;
            for c in px.iter_mut() {
                *c = (*c as f32 * keep).round() as u8;
            }
        }
    }
    // Document Raster Effects Settings: colour model, background.
    look.finish_pixels(&mut img.pixels);
    // Limit fast compression to small effect images, where it shortens the whole PDF save.
    let compression = if compression == PngCompression::Fast && img.pixels.len() > 16 * 1024 { PngCompression::Default } else { compression };
    // Can't encode: keep the object as it is (vector, effects ignored) rather than fail the export.
    let blob = ImageBlob::png(img.to_png_with(compression).ok()?);
    let size = (img.width, img.height);
    if let Some((cache, key)) = cache.zip(key) {
        cache.remember(key, &blob, size);
    }
    Some(effect_node(out, blob, size, region, scale))
}

/// The images [`effect_image`] makes of `whole` over `region`, keeping the spot inks `found` in it;
/// `None` when an image can't be made.
fn effect_images_in_spots(out: &mut Document, whole: &Node, found: &spots::Spots, region: Rect, scale: f64, anti_alias: AntiAlias) -> Option<Node> {
    // The plates are drawn in RGB: in a CMYK document they are drawn as finely as the process
    // colors are, so each plate and the process image sample the same art.
    let fine_images = out.color_mode == ColorMode::Cmyk;
    let how = RenderOptions { anti_alias, fine_images, overprint_preview: found.overprints(), ..Default::default() };
    let raster = |(mut doc, art): (Document, Node)| render(&mut doc, vec![art], region, scale, how.clone());
    let mut plates = vec![];
    for ink in found.inks() {
        // A cancelled export drops the result.
        vectorcraft_doc::cancel::check().ok()?;
        plates.push((ink.to_string(), spots::coverage(&raster(found.plate(out, whole, ink)).pixels)));
    }
    let mut process = raster(found.process(out, whole));
    out.raster_effects.finish_pixels(&mut process.pixels);
    let size = (process.width, process.height);
    let place = |d: &mut Document, blob: ImageBlob| effect_node(d, blob, size, region, scale);
    spots::group(out, (&process.to_straight(), process.width), plates, found.keeps_process(), &place)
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

/// The images of the shadows and outer glows of `n`, one per blend mode they use (in the order
/// the modes first come), each composited with its mode: rendered alone, over nothing, they can't
/// blend with the art below the object, so the image does.
fn below_images(d: &mut Document, n: &Node, compression: PngCompression, cache: Option<&mut ShadowCache>) -> Option<Vec<Node>> {
    let mut modes: Vec<BlendMode> = vec![];
    for mode in raster_fx(n).iter().filter_map(RasterFx::mode) {
        if !modes.contains(&mode) {
            modes.push(mode);
        }
    }
    if modes.len() < 2 {
        let mut image = raster_image_with_compression(d, n, true, false, compression, cache, None)?;
        image.blend = modes.first().copied().unwrap_or_default();
        return Some(vec![image]);
    }
    modes
        .into_iter()
        .map(|mode| {
            let mut only = n.clone();
            retain_effects(&mut only, false, &|e| effect_mode(e).is_none_or(|m| m == mode));
            let mut image = raster_image_with_compression(d, &only, true, false, compression, None, None)?;
            image.blend = mode;
            Some(image)
        })
        .collect()
}

/// The raster effects of `n` (its own, its fills' and strokes') as an embedded image of `d`
/// rendered at the document's raster effects resolution, or at a Rasterize effect's finer one (an
/// object whose only raster effect is its own Rasterize gets [`rasterize_effect_image`]'s image),
/// without `n`'s transparency (that stays on the object). With `below` (they all paint below it:
/// shadows and outer glows) the image holds just them; with `members` too, a group's or layer's
/// image leaves out its members' raster effects (they get images of their own), though its shadows
/// and glows fall from what those effects paint too, as on the canvas ([`effect_art`]).
pub(crate) fn raster_image(d: &mut Document, n: &Node, below: bool, members: bool) -> Option<Node> {
    raster_image_with_compression(d, n, below, members, PngCompression::default(), None, None)
}

fn raster_image_with_compression(
    d: &mut Document,
    n: &Node,
    below: bool,
    members: bool,
    compression: PngCompression,
    cache: Option<&mut ShadowCache>,
    report: Option<&mut FlattenReport>,
) -> Option<Node> {
    use effects::stroke::{record_raster_lobe_fallback, tracks_raster_lobe_fallbacks, with_lobe_fallback, without_lobe_fallback};

    let make = |d: &mut Document| make_raster_image(d, n, below, members, compression, cache, report);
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
    compression: PngCompression,
    cache: Option<&mut ShadowCache>,
    mut report: Option<&mut FlattenReport>,
) -> Option<Node> {
    if !below && let Some(image) = rasterize_effect_image(d, n, report.as_deref_mut()) {
        return Some(image);
    }
    let whole = effect_art(d, n, below, members);
    let scale = image_scale(d, n);
    if !below {
        let spot_plates = report.as_deref().map(|r| &r.spot_plates);
        let image = effect_image_with_cache(d, &whole, Holds::Everything, scale, compression, None, spot_plates)?;
        if let Some(report) = report {
            report.record_svg_previews(d, &whole, std::slice::from_ref(&image));
        }
        return Some(image);
    }
    if vectorcraft_render::casts_alone(&whole, split_at(d, &whole)) {
        let cache = cache.filter(|_| n.extras() == &vectorcraft_doc::NodeExtras::default());
        return effect_image_with_cache(d, &whole, Holds::Shadows, scale, compression, cache, None);
    }
    let mut bare = whole.clone();
    strip_raster(&mut bare, false);
    effect_image(d, &whole, Holds::Around(&bare), scale, compression)
}

/// The art [`raster_image`] renders the raster effects of `n` from with `below` and `members`:
/// `n` without its transparency. With both, a group's or layer's members keep their raster effects
/// only where the group's or layer's shadows and glows draw alone ([`vectorcraft_render::casts_alone`]):
/// the silhouette that casts those holds what the members' effects paint, as on the canvas, and the
/// image does not.
fn effect_art(doc: &Document, n: &Node, below: bool, members: bool) -> Node {
    let mut whole = effect_source(n);
    if below && members && is_container(&whole) && !vectorcraft_render::casts_alone(&whole, split_at(doc, &whole)) {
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
/// `members`: one, or the images that keep its spot inks ([`spots::Spots::images`]).
pub(crate) fn raster_images(d: &Document, n: &Node, below: bool, members: bool) -> u32 {
    if below { 1 } else { spots::Spots::of(d, &effect_art(d, n, below, members)).map_or(1, |s| s.images()) }
}

/// The images [`raster_image`] made in `n`: those it shows, an opacity mask's included, each once.
pub(crate) fn images_made(n: &Node) -> u32 {
    fn keys(n: &Node, found: &mut std::collections::BTreeSet<String>) {
        if let NodeKind::Image(im) = &n.kind {
            found.insert(im.key.clone());
        }
        if let Some(m) = &n.extras().mask {
            keys(&m.art, found);
        }
        n.children().into_iter().flatten().for_each(|c| keys(c, found));
    }
    let mut found = Default::default();
    keys(n, &mut found);
    u32::try_from(found.len()).unwrap_or(u32::MAX)
}

/// The pixels of each image [`raster_image`] makes of the raster effects of `n` in `d` with `below`
/// and `members`, as [`effect_image`] sizes it, or at the resolution and with the room around the
/// art of the object's own Rasterize effect when that is its only one ([`rasterize_effect_image`]);
/// 0 when it paints nothing.
pub(crate) fn raster_pixels(d: &Document, n: &Node, below: bool, members: bool) -> u64 {
    if !below && let Some((mut art, r, _)) = rasterize_effect_art(d, n) {
        // Measured as Object › Rasterize measures it, hidden art as if shown.
        art.visible = true;
        if draws_view_items_alone(d, &art) {
            return 0;
        }
        let scale = r.ppi.unwrap_or(d.raster_effects_ppi) / 72.0;
        let side = f64::from(vectorcraft_render::MAX_RASTER_SIDE);
        let size = vectorcraft_render::rasterize_bounds(d, &art).map(|b| {
            let b = b.inflate(r.add_around, r.add_around);
            (effects::Rasterize::whole_pixels(b.width() * scale), effects::Rasterize::whole_pixels(b.height() * scale))
        });
        // Past Object › Rasterize's limits that image is not made, and the effect's image is.
        if let Some((w, h)) = size
            && w * h <= super::menucmds::MAX_PIXELS
            && w <= side
            && h <= side
        {
            return (w * h) as u64;
        }
    }
    effect_region(d, &effect_art(d, n, below, members), image_scale(d, n))
        .map_or(0, |(r, scale)| ((r.width() * scale).round() * (r.height() * scale).round()) as u64)
}

/// Does `whole` draw only guides and template layers, which an image of it leaves out? The dots that an
/// inverted Vector Halftone fills their area with are other art.
fn draws_view_items_alone(d: &Document, whole: &Node) -> bool {
    effects::stroke::without_lobe_fallback(|| {
        vectorcraft_render::rasterize_bounds(d, whole).is_none() && vectorcraft_render::drawn_bounds(d, whole).is_some()
    })
}

/// The images Effect › Rasterize makes of `n`, keeping its spot inks when eligible, when
/// that is its only visible raster effect and is its own, or that of its one fill or stroke when
/// Transform effects move the image ([`one_item_image`]): made of `n`
/// without that effect and without its transparency, which stays on the object. When Transform
/// effects after the Rasterize effect move or copy its image ([`vectorcraft_render::rasterize_stage`]),
/// the image is made of the art before them once and placed by each of their maps, as the canvas
/// draws it: with copies, a group of the placements with the lowest first. A Rasterize effect right
/// after such Transform effects makes its image of what they place. An empty group when `n`
/// holds only guides and template layers, which no image shows. `None` otherwise, when
/// those Transform effects flatten every placement, or when the image can't be made.
fn rasterize_effect_image(d: &mut Document, n: &Node, report: Option<&mut FlattenReport>) -> Option<Node> {
    let (whole, r, maps) = rasterize_effect_art(d, n)?;
    if draws_view_items_alone(d, &whole) {
        return Some(Node::group(d.alloc_id(), vec![]));
    }
    let p = json!({
        "ppi": r.ppi.unwrap_or(d.raster_effects_ppi),
        "colorModel": r.color_model.id(),
        "background": if r.white { "white" } else { "transparent" },
        "antiAlias": if !r.anti_alias { "none" } else if r.hinted { "type" } else { "art" },
        "clippingMask": r.clipping_mask,
        "addAround": r.add_around,
    });
    // The process-color fallback stays RGB, as the object keeps its own opacity mask and the
    // image's transparency would need one too; upgrade when CMYK images carry alpha.
    let mut image = match rasterize_in_spots(d, &whole, &p, report.as_deref().map(|r| &r.spot_plates)) {
        Some(image) => image,
        None => super::menucmds::rasterize_art(d, vec![whole.clone()], &p, "object.rasterize", false, false, false).ok()?.into_node(d),
    };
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

/// The images Effect › Rasterize makes of `whole` with the params `p`, keeping the spot inks it is
/// painted with ([`spots::group`]), for a job that prints those of `spot_plates` on plates of their
/// own; `None` when it keeps none, or an image can't be made.
fn rasterize_in_spots(d: &mut Document, whole: &Node, p: &Value, spot_plates: Option<&BTreeSet<String>>) -> Option<Node> {
    if p["colorModel"] != RasterColorModel::Document.id() {
        return None;
    }
    let found = spots::Spots::for_plates(d, whole, spot_plates)?;
    // As in `effect_images_in_spots`: the plates sample the art as the process image does.
    let (fine, overprints) = (d.color_mode == ColorMode::Cmyk, found.overprints());
    let raster = |(doc, art): (Document, Node), p: &Value| {
        super::menucmds::rasterize_art(&doc, vec![art], p, "object.rasterize", false, fine, overprints).ok()
    };
    // The paper white of a white background goes in the process image.
    let mut clear = p.clone();
    clear["background"] = json!("transparent");
    let mut plates = vec![];
    for ink in found.inks() {
        vectorcraft_doc::cancel::check().ok()?;
        let (_, _, cover) = raster(found.plate(d, whole, ink), &clear)?.blob.coverage()?;
        plates.push((ink.to_string(), cover));
    }
    let process = raster(found.process(d, whole), p)?;
    let (width, _, pixels) = process.blob.rgba()?;
    let place = |d: &mut Document, blob: ImageBlob| {
        let mut image = process.clone();
        image.blob = blob;
        image.into_node(d)
    };
    spots::group(d, (&pixels, width), plates, found.keeps_process(), &place)
}

/// What [`rasterize_effect_image`] makes its image of: `n`, or the art before the Transform effects
/// that move or copy the image, without the Rasterize effect and without its transparency; that
/// effect's options; and the maps those Transform effects place the image by, the lowest first,
/// without those that flatten it. The Rasterize effect is `n`'s own, or that of its one fill or stroke
/// that paints, with an image that Transform effects move ([`one_item_image`]). One that makes its image
/// of what Transform effects place of an earlier one's keeps the raster effects listed before it in the
/// art. `None` when `n` has other raster effects, when the last one is not such a Rasterize effect, or
/// when those Transform effects flatten every placement.
fn rasterize_effect_art(d: &Document, n: &Node) -> Option<(Node, effects::Rasterize, Option<Vec<Affine>>)> {
    let item = one_item_image(n);
    let n = item.as_ref().unwrap_or(n);
    let fx = raster_fx(n);
    let [before @ .., RasterFx::Rasterize(r)] = &fx[..] else { return None };
    let r = *r;
    // Those of the fills and strokes are listed after its own.
    if !before.is_empty() && raster_fx_below(n, 0).len() != fx.len() {
        return None;
    }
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
    let at = n.appearance.effects.iter().rposition(|e| e.visible && e.id == effects::RASTERIZE)?;
    let mut whole = effect_source(n);
    if !before.is_empty() {
        // The limits on placed images count this effect, so they apply before it is taken out.
        whole = effects::staged(&whole, &[]);
    }
    whole.appearance.effects.remove(at);
    if !before.is_empty() && vectorcraft_render::rasterize_stage(d, &whole).is_none() {
        return None;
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

/// `m` with `image` of its shadows and outer glows painted below its art: the image goes first in
/// a plain group or a layer (after a layer's clipping path). Anything else, a clip group included,
/// is grouped with the image under its id, name, visibility, lock and transparency, with the art in
/// the group shown and unlocked, and the clip group's clipping path does not clip the image.
pub(crate) fn put_below(d: &mut Document, m: &mut Node, image: Node) {
    match &mut m.kind {
        NodeKind::Group { children, clip: false } => children.insert(0, Arc::new(image)),
        NodeKind::Layer { children, clip, .. } => children.insert(usize::from(*clip).min(children.len()), Arc::new(image)),
        _ => {
            let mut inner = m.clone();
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

/// The place of the lowest fill or stroke of `n` whose shadows and outer glows Expand Appearance
/// makes into images with the object that fill or stroke becomes, as they fall on the art under
/// it; the number of fills and strokes when there is none. With raster effects that do not paint
/// below what has them, every fill and stroke becomes an object where one image of them all would
/// lose a blend mode ([`splits_for_blends`]), and none does otherwise.
pub(crate) fn split_at(doc: &Document, n: &Node) -> usize {
    let items = &n.appearance.items;
    let has_fx = |i: &AppearanceItem| effects::draws_effects(n, i) && !effects::raster_effects(i.effects()).is_empty();
    let three_d = effects::has_solid(n) || effects::has_revolve(n);
    if three_d {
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

/// Does an image of all that `n` paints lose a blend mode: that of a fill or stroke of its own, or of
/// a shadow, outer glow or inner glow over translucent paint? The image is rendered over nothing
/// and composited with the blend mode of the object alone, where the canvas blends each of these
/// with the art behind the object. An object that isolates its blending blends them within itself on
/// the canvas too, and so do the fills and strokes of one whose own effects draw its content as pixels.
pub(crate) fn loses_blend(n: &Node) -> bool {
    loses_row_or_shadow_blend(n) || loses_inner_glow(n)
}

/// Does `item`, a fill or stroke of `n`, draw anything: does it paint, or do effects of a stroke of no
/// weight create pixels, as the white background of a Rasterize or an SVG filter does? Type draws
/// such a stroke only as its outlines ([`effects::has_type_row_raster`]).
fn draws_row(n: &Node, item: &AppearanceItem) -> bool {
    let creates_pixels = |fx: &RasterFx| match fx {
        RasterFx::Rasterize(r) => r.white && !r.clipping_mask,
        fx => matches!(fx, RasterFx::Pixel(effects::PixelFx::Svg(_))),
    };
    let on_outlines = || !matches!(n.kind, NodeKind::Text(_)) || effects::has_type_row_raster(n);
    effects::paints(item)
        || (effects::draws_effects(n, item) && on_outlines() && effects::raster_effects(item.effects()).iter().any(creates_pixels))
}

/// Does the image that effects `fx` of a fill or stroke make have an opaque white background over all
/// that the fill or stroke covers? No effect after that Rasterize effect changes its pixels.
fn opaque_background(fx: &[RasterFx]) -> bool {
    let changes = fx.iter().rev().find(|fx| effects::changes_pixels(fx));
    matches!(changes, Some(RasterFx::Rasterize(r)) if r.white && !r.clipping_mask)
}

/// Does shadow or outer glow `fx` paint with a blend mode?
fn blends_below(fx: &RasterFx) -> bool {
    fx.is_below() && effects::paints_with_mode(fx) && fx.mode() != Some(BlendMode::Normal)
}

fn loses_row_or_shadow_blend(n: &Node) -> bool {
    // The image of a fill or stroke whose shadow or glow has a mode of its own.
    if effects::pixels_blend(n) != BlendMode::Normal {
        return true;
    }
    let shadows = |effects: &[Effect]| effects::raster_effects(effects).iter().any(blends_below);
    let row_blends = |i: &AppearanceItem| draws_row(n, i) && (i.blend() != BlendMode::Normal || shadows(i.effects()));
    let rows = || row_blends_reach_backdrop(n) && n.appearance.items.iter().any(row_blends);
    !n.isolate && (shadows(&n.appearance.effects) || rows())
}

fn loses_inner_glow(n: &Node) -> bool {
    !n.isolate && inner_glow_blends(n)
}

/// Does an Inner Glow with a blend mode, of `n` or of a fill or stroke of it, blend with the art under
/// what it paints on, through translucent paint?
fn inner_glow_blends(n: &Node) -> bool {
    let blends = |fx: &RasterFx| matches!(fx, RasterFx::InnerGlow { mode, opacity, .. } if *mode != BlendMode::Normal && *opacity > 0.0);
    let see_through = |paint: &Paint| matches!(paint, Paint::Pattern { .. }) || effects::opaque_paint(paint).1.is_some();
    let translucent = |i: &AppearanceItem| i.opacity() < 1.0 || see_through(i.paint());
    // A positive blur or Feather radius leaves the fill or stroke translucent along its edges.
    let soft_edges =
        |fx: &[RasterFx]| fx.iter().any(|fx| matches!(fx, RasterFx::GaussianBlur { radius, .. } | RasterFx::Feather { radius } if *radius > 0.0));
    if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_))
        && effects::raster_effects(&n.appearance.effects).iter().any(blends)
    {
        // An opaque fill with hard edges covers all that the glow paints on, and a stroke does not. So does
        // a fill with the white background of a Rasterize effect, where no geometry effect moves it.
        let covers_glow = |i: &AppearanceItem| {
            let fx = effects::raster_effects(i.effects());
            i.is_fill() && ((!translucent(i) && !soft_edges(&fx)) || (opaque_background(&fx) && !effects::has_geometry(i.effects())))
        };
        let mut rows = n.appearance.items.iter().filter(|i| draws_row(n, i)).peekable();
        // Type without fills and strokes of its own has those of its characters.
        let characters = matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| !r.style.fill.is_none() && see_through(&r.style.fill)));
        if (characters || rows.peek().is_some()) && !rows.any(covers_glow) {
            return true;
        }
    }
    draws_rows_directly(n)
        && n.appearance.items.iter().any(|i| {
            let fx = effects::raster_effects(i.effects());
            effects::paints(i) && fx.iter().any(blends) && (translucent(i) || soft_edges(&fx)) && !opaque_background(&fx)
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

/// Do the raster effects on `n` itself all paint below its art?
fn own_below(n: &Node) -> bool {
    effects::raster_effects(&n.appearance.effects).iter().all(RasterFx::is_below)
}

/// Do the fills and strokes of `n`, a path, a compound path or type, become objects of their own so
/// that they keep the blend modes that one image of them all loses ([`loses_blend`])? A path needs
/// something to take apart: several fills and strokes, or one under a shadow of the object or with a
/// blend mode, which goes on the object it becomes. A stroke of no weight whose raster effects draw
/// becomes no object, so what has one stays whole, and so does an object whose own effects draw its
/// content as pixels, or with a fill or stroke whose image would mix blend modes ([`mixes_blends`]).
pub(crate) fn splits_for_blends(n: &Node) -> bool {
    let raster = |i: &AppearanceItem| !effects::raster_effects(i.effects()).is_empty();
    let items = || n.appearance.items.iter().filter(|i| effects::paints(i));
    let apart =
        || items().count() > 1 || items().any(|i| i.blend() != BlendMode::Normal) || !effects::raster_effects(&n.appearance.effects).is_empty();
    let unpainted = || n.appearance.items.iter().any(|i| effects::draws_effects(n, i) && !effects::paints(i) && raster(i));
    loses_row_or_shadow_blend(n)
        && own_below(n)
        && items().any(raster)
        && !unpainted()
        && !mixes_blends(n)
        && match n.kind {
            NodeKind::Text(_) => !image_needs_frame(n),
            NodeKind::Path { .. } | NodeKind::Compound { .. } => apart(),
            _ => false,
        }
}

/// Does one image hold a fill or stroke of `n` with a shadow or glow of its own, where the canvas
/// blends one of the two with the art under them: the fill or stroke by its blend mode, or its shadow
/// or outer glow? The image has one blend mode for both. Effects that paint only below have an image
/// of their own.
fn mixes_blends(n: &Node) -> bool {
    n.appearance.items.iter().filter(|i| effects::paints(i)).any(|i| {
        let mut fx = effects::raster_effects(i.effects());
        fx.retain(|fx| fx.mode().is_none() || effects::paints_with_mode(fx));
        let blended = i.blend() != BlendMode::Normal;
        !fx.iter().all(RasterFx::is_below) && fx.iter().any(|fx| blends_below(fx) || (blended && fx.mode().is_some()))
    })
}

/// Can one image hold the shadows and outer glows of `n` itself, cast from its fills and strokes with
/// their raster effects, without the shadows of those ([`casting_group`])? Geometry effects of the
/// object change its shadows too, and the group has none.
fn casts_apart(n: &Node) -> bool {
    let own = &n.appearance.effects;
    effects::raster_effects(own).is_empty() || (vectorcraft_render::casts_alone(n, 0) && !(shadows_hold_row(n, 0) && effects::has_geometry(own)))
}

/// `n`, a path, a compound path or type, in a group that has the raster effects of `n` itself. The
/// pass that draws shadows alone ([`Holds::Shadows`]) draws those that the group casts, from all that
/// `n` paints, without the shadows of its fills and strokes.
pub(crate) fn casting_group(d: &mut Document, n: &Node) -> Node {
    let mut art = effect_source(n);
    strip_raster_below(&mut art, 0);
    let mut group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(art)], clip: false });
    group.appearance.effects = n.appearance.effects.iter().filter(|e| effects::is_raster(&e.id)).cloned().collect();
    group
}

/// Does the pass that draws the shadows of `n` alone ([`Holds::Shadows`]) draw those of a fill or
/// stroke from `row` up too, the lowest one that paints?
pub(crate) fn shadows_hold_row(n: &Node, row: usize) -> bool {
    let Some(lowest) = n.appearance.items.iter().position(effects::paints) else { return false };
    let drawn = match n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => true,
        NodeKind::Text(_) => lowest < n.appearance.contents_at() && !effects::has_painted_type_frame(n),
        _ => false,
    };
    drawn && lowest >= row && n.appearance.items.get(lowest).is_some_and(|i| effects::raster_effects(i.effects()).iter().any(RasterFx::is_below))
}

/// A path or compound path with several fills and strokes, some of them with raster effects, as a
/// group of one path per fill and stroke (each keeping its own effects, so each gets an image of
/// its own) under the object's transparency and effects. Also one with a single fill or stroke, and
/// type ([`effects::split_type_rows`]), where that keeps their blend modes ([`splits_for_blends`]).
/// `None` for other objects.
fn split_items(out: &mut Document, n: &Node) -> Option<Node> {
    let blends = splits_for_blends(n);
    if matches!(n.kind, NodeKind::Text(_)) {
        return if blends { effects::split_type_rows(out, n) } else { None };
    }
    if !blends && !splits_items(n) {
        return None;
    }
    expand_split_path(out, n, &mut |d, path, rule, st| Some(stroke_piece(d, path, rule, st)), blends)
}

pub(crate) fn expand_split_path(d: &mut Document, n: &Node, stroke_art: effects::StrokeArt<'_>, blends: bool) -> Option<Node> {
    let mut expanded = effects::expand_leaf(d, n, stroke_art)?;
    // The split rows composite as one element in an enclosing knockout group.
    if blends
        && n.knockout == Knockout::Neutral
        && matches!(expanded.kind, NodeKind::Group { clip: false, .. })
        && !effects::has_solid(n)
        && !effects::has_revolve(n)
    {
        expanded.knockout = Knockout::Off;
    }
    Some(expanded)
}

fn splits_items(n: &Node) -> bool {
    let items = &n.appearance.items;
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        && items.iter().filter(|i| effects::paints(i)).count() >= 2
        && items.iter().filter(|i| effects::paints(i)).any(|i| !effects::raster_effects(i.effects()).is_empty())
}

/// Symbol instance `n` as a group of its symbol's art (placed, and tinted as the instance tints
/// it) with the instance's appearance and transparency, which PDF export draws the same: the
/// instance alone has no size to render its effects' image over. `None` for other objects.
fn placed_symbol(d: &Document, n: &Node) -> Option<Node> {
    let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return None };
    let mut art = vectorcraft_render::instance_art(&d.symbols.iter().find(|s| s.name == *symbol)?.art, n);
    art.transform(*xf, false);
    let mut g = n.clone();
    g.appearance.effects = vectorcraft_doc::symbol_overrides::art_effects(n);
    g.kind = NodeKind::Group { children: vec![Arc::new(art)], clip: false };
    Some(g)
}

/// Which objects' raster effects become images.
#[derive(Clone, Copy, PartialEq)]
enum Which {
    /// Every raster effect (PDF).
    All,
    /// Effects SVG cannot represent faithfully, with their other raster effects; `filters`: the SVG
    /// written has filters (SVG Tiny 1.2 has none).
    Pixel { cmyk: bool, filters: bool },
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
/// its opacity mask's or (groups and layers) its members'? Hidden objects, template layers and
/// disabled opacity masks aren't drawn.
fn needs(n: &Node, which: Which) -> bool {
    n.visible && needs_shown(n, which)
}

/// [`needs`] of the root of a symbol's art, which instances draw whatever its own visibility
/// ([`root_shown`]).
fn needs_shown(n: &Node, which: Which) -> bool {
    !matches!(n.kind, NodeKind::Layer { template: true, .. })
        && (imaged(n, which)
            || n.type_path_shape().is_some_and(|shape| needs(&shape, which))
            || n.extras().mask.as_ref().is_some_and(|m| !m.disabled && needs(&m.art, which))
            || (is_container(n) && n.children().is_some_and(|ch| ch.iter().any(|c| needs(c, which)))))
}

/// Whether [`flatten_pixel_effects_for`] without filters (SVG Tiny 1.2) draws visible object `n` of
/// `doc`, all but its own opacity mask, into an image. With `baked` ([`bakes_whole`] of `n` or of an
/// object around it) a live object counts when any of its members has effects for an image, because
/// it is a group by then. Other live objects are written without looking at those effects.
pub(crate) fn tiny_svg_image(doc: &Document, n: &Node, baked: bool) -> bool {
    fn holds(n: &Node, which: Which) -> bool {
        imaged(n, which) || n.children().is_some_and(|ch| ch.iter().any(|c| holds(c, which)))
    }
    let which = tiny_svg_effects(doc);
    if !is_container(n) {
        return imaged(n, which) || baked && holds(n, which);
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
/// and keeps its art as it is.
fn walk_mask(out: &mut Document, n: &mut Node, report: &mut FlattenReport) {
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut())
        && !m.disabled
        && let Some(art) = report.in_mask(|report| walk(out, &m.art, report))
    {
        m.art = Arc::new(art);
    }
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
    let result = walk_inner(out, n, report);
    report.attribute_since(checkpoint, n);
    result
}

fn walk_inner(out: &mut Document, n: &Node, report: &mut FlattenReport) -> Option<Node> {
    let which = report.which;
    if !needs(n, which) {
        return None;
    }
    if let Some(group) = separate_raster_type_clip(n, which) {
        let mut prepared = walk(out, &group, report).unwrap_or(group);
        // A retained vector part can still carry ID-seeded geometry for its writer.
        if !effects::needs_bake(&prepared) {
            effects::fresh_ids(out, &mut prepared, &mut Default::default());
        }
        return Some(prepared);
    }
    let framed_rows = effects::has_type_row_raster(n) && effects::has_painted_type_frame(n) && imaged(n, which);
    if n.type_path_shape().is_some_and(|shape| framed_rows || needs(&shape, which))
        && !(framed_rows && (image_needs_frame(n) || rows_over_budget(out, n)))
        && let Some(group) = effects::separate_type_path(out, n)
    {
        let mut prepared = walk(out, &group, report).unwrap_or(group);
        // A retained vector part can still carry ID-seeded geometry for its writer.
        if !effects::needs_bake(&prepared) {
            effects::fresh_ids(out, &mut prepared, &mut Default::default());
        }
        return Some(prepared);
    }
    if !imaged(n, which) {
        let mut m = n.clone();
        walk_mask(out, &mut m, report);
        if is_container(&m)
            && let Some(ch) = walk_all(out, n.children()?, report)
            && let Some(slot) = m.children_mut()
        {
            *slot = ch;
        }
        return Some(m);
    }
    if let Some(g) = placed_symbol(out, n) {
        return Some(walk(out, &g, report).unwrap_or(g));
    }
    let below = below_only(n);
    if !below && let Some(g) = split_items(out, n) {
        let prepared = walk(out, &g, report);
        if let Some(art) = &prepared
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
        let images = below_images(out, n, report.png_compression, report.shadow_cache.as_mut())?;
        report.record_lost(n, undecoded);
        if report.svg_previews.is_some() {
            report.record_svg_previews(out, &effect_source(n), &images);
        }
        for image in &images {
            report.record(n, image);
        }
        let mut m = walk(out, &v, report).unwrap_or(v);
        // Each goes in first: the last one put is the lowest.
        for image in images.into_iter().rev() {
            put_below(out, &mut m, image);
        }
        m
    } else {
        let image = raster_image_with_compression(out, n, false, false, report.png_compression, None, Some(report))?;
        report.record_lost(n, undecoded);
        report.record(n, &image);
        if loses_blend(n) {
            report.record_blend_loss(out, &image);
        }
        replace_with_image(v, image)
    };
    walk_mask(out, &mut m, report);
    Some(m)
}

/// Keep the glyph clip separate from the type paint that becomes an image.
fn separate_raster_type_clip(n: &Node, which: Which) -> Option<Node> {
    let first = n.children().filter(|_| n.clips())?.first()?;
    if !n.visible || matches!(n.kind, NodeKind::Layer { template: true, .. }) {
        return None;
    }
    let frame = first.type_path_shape().is_some_and(|shape| needs(&shape, which));
    let rows = first.visible && effects::has_type_row_raster(first) && imaged(first, which);
    (frame || rows).then(|| effects::separate_type_clip(n)).flatten()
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
/// ([`effects::placed_image_group`]), and with other raster effects there, one image. Inside groups,
/// layers and opacity masks, the members are looked at the same way. `None` when nothing in `n`
/// changes; hidden objects and template layers stay as they are.
fn staged(out: &mut Document, n: &Node, report: &mut FlattenReport) -> Option<Node> {
    let checkpoint = report.checkpoint();
    let result = staged_inner(out, n, report);
    report.attribute_since(checkpoint, n);
    result
}

fn staged_inner(out: &mut Document, n: &Node, report: &mut FlattenReport) -> Option<Node> {
    if let Some(group) = separate_raster_type_clip(n, report.which) {
        let mut prepared = staged(out, &group, report).unwrap_or(group);
        // Ordinary geometry may still be pending here, including ID-seeded effects.
        if !effects::needs_bake(&prepared) {
            effects::fresh_ids(out, &mut prepared, &mut Default::default());
        }
        return Some(prepared);
    }
    if n.visible && imaged(n, report.which) && (image_needs_frame(n) || (effects::has_painted_type_frame(n) && rows_over_budget(out, n))) {
        let mut v = n.clone();
        strip_raster(&mut v, false);
        return staged_image(out, n, v, report);
    }
    if n.visible
        && n.type_path_shape().is_some_and(|shape| needs(&shape, report.which))
        && let Some(group) = effects::separate_type_path(out, n)
    {
        let mut prepared = staged(out, &group, report).unwrap_or(group);
        // Ordinary geometry may still be pending here, including ID-seeded effects.
        if !effects::needs_bake(&prepared) {
            effects::fresh_ids(out, &mut prepared, &mut Default::default());
        }
        return Some(prepared);
    }
    if !n.visible || matches!(n.kind, NodeKind::Layer { template: true, .. }) {
        return None;
    }
    if let Some(group) = effects::placed_image_group(n) {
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
    if let Some((_, maps)) = effects::stroke::without_lobe_fallback(|| vectorcraft_render::rasterize_stage(out, n)) {
        let mut v = n.clone();
        strip_raster(&mut v, false);
        if !maps.iter().any(|m| places(*m)) {
            return Some(without_art(v));
        }
        return staged_image(out, n, v, report);
    }
    let mut m = n.clone();
    let mut changed = staged_mask(out, &mut m, report);
    if is_container(n)
        && let Some(ch) = staged_all(out, n.children()?, report)
        && let Some(slot) = m.children_mut()
    {
        *slot = ch;
        changed = true;
    }
    changed.then_some(m)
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
fn staged_image(out: &mut Document, n: &Node, v: Node, report: &mut FlattenReport) -> Option<Node> {
    let undecoded = vectorcraft_render::decode_failures();
    let image = raster_image_with_compression(out, n, false, false, report.png_compression, None, Some(report))?;
    report.record_lost(n, undecoded);
    // The placements share one image: its resolution is the first one's.
    let first = match &image.kind {
        NodeKind::Group { children, clip: false } => children.first().map_or(&image, |c| &**c),
        _ => &image,
    };
    report.record(n, first);
    if report.alone != Some(n.id) && loses_blend(n) {
        report.record_blend_loss(out, &image);
    }
    vectorcraft_doc::swatches::walk_with_masks(&image, &mut |n| {
        if let NodeKind::Image(im) = &n.kind
            && let Some(blob) = out.image_blob(im)
        {
            report.staged_images.push(blob.clone());
        }
    });
    let mut m = replace_with_image(v, image);
    staged_mask(out, &mut m, report);
    Some(m)
}

/// The art of `n`'s opacity mask with [`staged`] applied; `true` when it changed. A disabled mask
/// keeps its art as it is.
fn staged_mask(out: &mut Document, n: &mut Node, report: &mut FlattenReport) -> bool {
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut())
        && !m.disabled
        && let Some(art) = report.in_mask(|report| staged(out, &m.art, report))
    {
        m.art = Arc::new(art);
        return true;
    }
    false
}

/// Does `n`, its drawable type path, or anything inside it or its enabled opacity mask, list a Rasterize effect whose
/// image the Transform effects after it move ([`effects::rasterize_stage`]), with or without raster
/// effects after those ([`effects::placed_image_group`])? Type that needs its frame for blending
/// ([`image_needs_frame`]) also triggers staging before the frame's geometry effects are applied.
/// Type over the outline-copy budget shares one image with its painted frame during staging,
/// including when the frame's own moved image triggers staging.
fn holds_stage(n: &Node) -> bool {
    effects::rasterize_stage(n).is_some()
        || effects::placed_image_group(n).is_some()
        || image_needs_frame(n)
        || n.type_path_shape().is_some_and(|shape| holds_stage(&shape))
        || n.extras().mask.as_ref().is_some_and(|m| !m.disabled && holds_stage(&m.art))
        || n.children().is_some_and(|ch| ch.iter().any(|c| holds_stage(c)))
}

/// Make the images of `which` in `out` ones its file can hold: SVG has no spot inks to keep.
fn inks_for(out: &mut Document, which: Which) {
    if which != Which::All {
        out.raster_effects.preserve_spot_colors = false;
    }
}

/// A copy of `doc` with [`staged`] applied in its layers, symbol definitions and pattern tiles,
/// `None` when nothing changes. Its placed files are mounted, so that the images are drawn with the
/// images, symbols and patterns of those files.
fn staged_document(doc: &Document, report: &mut FlattenReport) -> Option<Document> {
    let holds = doc.layers.iter().any(|n| holds_stage(n))
        || doc.symbols.iter().any(|s| holds_stage(&s.art))
        || doc.patterns.iter().any(|p| p.art.iter().any(|n| holds_stage(n)));
    if !holds {
        return None;
    }
    let mut out = doc.with_placed_art().into_owned();
    inks_for(&mut out, report.which);
    let mut changed = false;
    if let Some(layers) = staged_all(&mut out, &doc.layers, report) {
        out.layers = layers;
        changed = true;
    }
    for i in 0..out.symbols.len() {
        let symbol = out.symbols.get(i).map(|s| (s.name.clone(), s.art.clone()));
        if let Some(art) = symbol.and_then(|(name, a)| report.in_definition(&name, |report| staged(&mut out, &a, report)))
            && let Some(s) = out.symbols.get_mut(i)
        {
            s.art = Arc::new(art);
            changed = true;
        }
    }
    for i in 0..out.patterns.len() {
        let pattern = out.patterns.get(i).map(|p| (p.name.clone(), p.art.clone()));
        if let Some(art) = pattern.and_then(|(name, a)| report.in_definition(&name, |report| staged_all(&mut out, &a, report)))
            && let Some(p) = out.patterns.get_mut(i)
        {
            p.art = art;
            changed = true;
        }
    }
    changed.then_some(out)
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
/// opacity masks, symbol definitions and pattern tiles.
pub fn flatten_raster_effects(doc: &Document) -> Option<Document> {
    flatten_raster_effects_noting(doc, None).0
}

/// [`flatten_raster_effects`] for a print job with the settings `set`. Where the job separates, the
/// images of art whose spot inks all print on plates of their own keep those inks whatever the
/// blending modes in it ([`spots::Spots::for_plates`]).
pub fn flatten_raster_effects_for_print(doc: &Document, set: &vectorcraft_pdf::PrintSettings) -> Option<Document> {
    flatten_raster_effects_noting(doc, Some(set)).0
}

/// [`flatten_raster_effects`], or [`flatten_raster_effects_for_print`] with the settings `print`,
/// with the images that failed to decode in the effects of each object that lost any, the images
/// that staging makes for later effects, and the images that lose a blend mode. A piece the
/// flattening makes is listed as the innermost object of `doc` around it.
pub(super) fn flatten_raster_effects_noting(doc: &Document, print: Option<&vectorcraft_pdf::PrintSettings>) -> (Option<Document>, RasterImageNotes) {
    #[cfg(test)]
    FLATTENED.with(|n| n.set(n.get() + 1));
    let mut report = FlattenReport::new(Which::All, doc);
    if let Some(set) = print.filter(|set| set.output.mode.separates()) {
        report.spot_plates = vectorcraft_pdf::print_inks(doc, set).0.into_iter().filter(|ink| ink.spot).map(|ink| ink.name).collect();
    }
    let masked = if report.spot_plates.is_empty() { None } else { masks::own_definitions(doc) };
    let flat = match masked {
        Some((masked, names)) => {
            report.mask_definitions = names;
            flatten(&masked, &mut report)
        }
        None => flatten(doc, &mut report),
    };
    (flat, RasterImageNotes { lost: report.lost, staged_images: report.staged_images, blends_lost: report.blends_lost })
}

pub(super) struct RasterImageNotes {
    pub lost: Vec<(NodeId, vectorcraft_render::DecodeFailures)>,
    pub staged_images: Vec<ImageBlob>,
    pub blends_lost: BlendLosses,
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

/// The keys and pixels of generated images that lose a blend mode.
pub(in crate::cmd) type BlendLosses = std::collections::BTreeMap<String, Arc<Vec<u8>>>;

/// [`flatten_pixel_effects`] for SVG that has filters (`filters`) or not (SVG Tiny 1.2): without
/// them an SVG filter (Effect › SVG Filters) also makes its object an image. Reports whether an
/// image loses a blend mode.
pub(in crate::cmd) fn flatten_pixel_effects_for(doc: &Document, filters: bool) -> (Option<Document>, BlendLosses) {
    let mut report = FlattenReport::new(Which::Pixel { cmyk: doc.color_mode == ColorMode::Cmyk, filters }, doc);
    let flat = flatten(doc, &mut report);
    (flat, report.blends_lost)
}

/// SVG Images: Link still uses saved pixels when effects turn artwork into generated images.
pub(super) fn flatten_svg_link_effects(doc: &Document, filters: bool) -> (Option<Document>, BlendLosses, Option<report::SvgPreviews>) {
    let mut report = FlattenReport::new(Which::Pixel { cmyk: doc.color_mode == ColorMode::Cmyk, filters }, doc);
    report.track_svg_previews(doc);
    let flat = flatten(doc, &mut report);
    (flat, report.blends_lost, report.svg_previews)
}

fn flatten(doc: &Document, report: &mut FlattenReport) -> Option<Document> {
    if vectorcraft_doc::cancel::is_cancelled() {
        return None;
    }
    let which = report.which;
    let any = |nodes: &[Arc<Node>]| nodes.iter().any(|n| needs(n, which));
    if !any(&doc.layers) && !doc.symbols.iter().any(|s| needs_shown(&s.art, which)) && !doc.patterns.iter().any(|p| any(&p.art)) {
        return None;
    }
    let scoped = vectorcraft_brush::with_placed_brushes(doc);
    let shown = symbol_roots_shown(&scoped);
    let doc = &*shown;
    // Rasterize images that Transform effects after them move, before those effects are baked.
    let pre = staged_document(doc, report);
    let doc = pre.as_ref().unwrap_or(doc);
    // Geometry effects first, so the vector objects kept above shadows are final.
    let baked = effects::bake_document(doc);
    let src = baked.as_ref().unwrap_or(doc);
    let mut out = src.clone();
    inks_for(&mut out, which);
    if let Some(layers) = walk_all(&mut out, &src.layers, report) {
        out.layers = layers;
    }
    for i in 0..out.symbols.len() {
        let symbol = out.symbols.get(i).map(|s| (s.name.clone(), s.art.clone()));
        if let Some(art) = symbol.and_then(|(name, a)| report.in_definition(&name, |report| walk(&mut out, &a, report)))
            && let Some(s) = out.symbols.get_mut(i)
        {
            s.art = Arc::new(art);
        }
    }
    for i in 0..out.patterns.len() {
        let pattern = out.patterns.get(i).map(|p| (p.name.clone(), p.art.clone()));
        if let Some(art) = pattern.and_then(|(name, a)| report.in_definition(&name, |report| walk_all(&mut out, &a, report)))
            && let Some(p) = out.patterns.get_mut(i)
        {
            p.art = art;
        }
    }
    // Staging keeps shared source IDs while geometry is pending. Repair those duplicates
    // only after baking and raster rendering have consumed the original seeds.
    let mut layers = std::mem::take(&mut out.layers);
    for layer in &mut layers {
        finish_raster_ids(&mut out, Arc::make_mut(layer));
    }
    out.layers = layers;
    let mut symbols = std::mem::take(&mut out.symbols);
    for symbol in &mut symbols {
        finish_raster_ids(&mut out, Arc::make_mut(&mut symbol.art));
    }
    out.symbols = symbols;
    let mut patterns = std::mem::take(&mut out.patterns);
    for pattern in &mut patterns {
        for art in &mut pattern.art {
            finish_raster_ids(&mut out, Arc::make_mut(art));
        }
    }
    out.patterns = patterns;
    Some(out)
}

/// Finish separated subtrees whose geometry has been evaluated. Resource art can still carry
/// live geometry for its writer, so keep its seeds until that writer evaluates it.
fn finish_raster_ids(out: &mut Document, n: &mut Node) {
    fn finish(out: &mut Document, n: &mut Node, ids_done: bool) {
        let done = ids_done || !effects::needs_bake(n);
        if done && !ids_done {
            effects::fresh_ids(out, n, &mut Default::default());
        }
        for child in n.children_mut().into_iter().flatten() {
            finish(out, Arc::make_mut(child), done);
        }
        if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
            finish(out, Arc::make_mut(&mut mask.art), false);
        }
    }
    finish(out, n, false);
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
    let mut report = FlattenReport::new(Which::All, doc);
    // The PDF writer decodes these temporary PNGs before compressing the PDF image streams.
    report.png_compression = PngCompression::Fast;
    report.shadow_cache = Some(ShadowCache::new());
    let (flat, fallback) = effects::stroke::with_lobe_fallback(|| flatten(doc, &mut report));
    // Flattening stops early when cancelled, leaving a half-flattened copy that must not be written.
    vectorcraft_doc::cancel::check().map_err(|_| vectorcraft_pdf::PdfError::Cancelled)?;
    let written = flat.as_ref().unwrap_or(doc);
    let mut exported = vectorcraft_pdf::export_with_report(written, opts)?;
    if !report.blends_lost.is_empty() {
        use super::fileio::HiddenArtwork;
        // An image in a symbol or pattern that nothing uses is not in the file, nor is one off its
        // pages. The pages write the objects within 1 pt of their area.
        let hidden = if vectorcraft_pdf::writes_hidden_layers(doc, opts)? { HiddenArtwork::PdfLayers } else { HiddenArtwork::Omitted };
        let shown: Vec<_> = vectorcraft_pdf::page_art_areas(doc, opts)?.into_iter().map(|area| area.inflate(1.0, 1.0)).collect();
        if !super::fileio::writes_blend_loss(written, &shown, hidden, &report.blends_lost) {
            report.blends_lost.clear();
        }
    }
    exported.warnings.extend(report.warnings());
    let warning = effects::stroke::STROKE_OUTLINE_LOBES;
    if fallback && !exported.warnings.iter().any(|w| w == warning) {
        exported.warnings.push(warning.into());
    }
    Ok(exported)
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use vectorcraft_doc::NodeKind;

    use crate::Session;

    include!("../tests/support/cmd/rasterfx/tests.rs");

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
        for group in [super::placed_symbol(&d, &n), crate::cmd::flatten::instance_group(&d, &n)] {
            let group = group.unwrap();
            assert!(matches!(group.kind, NodeKind::Group { .. }));
            assert_eq!(group.appearance.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["stylize.dropShadow"]);
        }
    }
}
