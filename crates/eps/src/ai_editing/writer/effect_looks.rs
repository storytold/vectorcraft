//! The drawn looks of objects with a shadow, a glow, a Feather or a Gaussian Blur
//! ([`super::super::AiEditingOptions::effect_pixels`]). Other apps draw the look as the file has it
//! until the object is edited, so the look holds what these effects draw:
//! - Drop Shadow and Outer Glow: a rectangle in the effect's color under the art, with the effect's
//!   blending mode and opacity and an opacity mask of the pixels it covers. A shadow with a Darkness
//!   is an image, in the art's own colors.
//! - Inner Glow: such a rectangle over the art.
//! - Feather: an opacity mask when it matches the feathered pixels, or an image otherwise.
//!   Gradient art keeps its mask and warns if the colors differ.
//! - Gaussian Blur: an image of the blurred art in place of the art.
//! - An Inner Glow, Feather or blur listed after a shadow or glow works on that too: one image of the
//!   art with all of them.
//!
//! The pixels have the document's raster effects resolution, or a lower one for a large object.
//! RGB images in CMYK looks give a warning. A zero-radius Feather or Gaussian Blur adds no pixels.

use std::collections::HashSet;
use std::sync::Arc;

use craft_geom::{Affine, Rect, Vec2, shapes};
use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, PngCompression, SampleType, encode};
use serde_json::json;
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::swatches::walk_with_masks_once;
use vectorcraft_doc::{
    Appearance, AppearanceItem, ColorMode, Document, Effect, ImageBlob, ImageObject, Knockout, LayerColor, Node, NodeId, NodeKind, OpacityMask,
};
use vectorcraft_effects::RasterFx;

use super::Writer;
use super::styles::{brushed, corner_dashed, raster_effect, varying_profile};
use crate::ai_ops;

/// The most pixels one effect of an object is drawn in.
const MAX_AREA: f64 = 4_194_304.0;
/// The most pixels a side.
const MAX_SIDE: f64 = 8192.0;
/// The most pixels the looks of a file take together.
pub(super) const MAX_LOOK_PIXELS: usize = 32 << 20;
/// The farthest a Drop Shadow is drawn from its object (points), as the renderer reads its distance.
const MAX_SHADOW_DISTANCE: f64 = 10_000.0;
/// The room for objects that a look with pixels leaves to the art after it.
const SPARE_OBJECTS: usize = 1024;

/// The document that looks are drawn in, with nothing in it but the art being drawn.
pub(super) struct EffectStage {
    of: *const Document,
    doc: Document,
    renderer: vectorcraft_render::Renderer,
}

/// The pixel grid an object's effects are drawn on.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Area {
    region: Rect,
    /// Pixels per point.
    scale: f64,
    w: usize,
    h: usize,
}

impl Area {
    /// The whole pixels over `bounds` at `scale` pixels per point, or at the scale at which they
    /// are within [`MAX_AREA`] and [`MAX_SIDE`]. `None` when `bounds` is empty or not finite.
    fn over(bounds: Rect, scale: f64) -> Option<Self> {
        let (w, h) = (bounds.width(), bounds.height());
        if !(bounds.is_finite() && scale.is_finite() && w > 0.0 && h > 0.0 && scale > 0.0) {
            return None;
        }
        // One pixel a side is kept for rounding out.
        let scale = scale.min((MAX_AREA / (w * h)).sqrt()).min((MAX_SIDE - 2.0) / w.max(h));
        let (x0, y0) = ((bounds.x0 * scale).floor(), (bounds.y0 * scale).floor());
        let (x1, y1) = ((bounds.x1 * scale).ceil(), (bounds.y1 * scale).ceil());
        let region = Rect::new(x0 / scale, y0 / scale, x1 / scale, y1 / scale);
        let side = |v: f64| (1.0..=MAX_SIDE).contains(&v).then_some(v as usize);
        Some(Self { region, scale, w: side(x1 - x0)?, h: side(y1 - y0)? })
    }

    fn pixels(&self) -> usize {
        self.w * self.h
    }

    /// `bytes` as an image over the area moved by `by`.
    fn image(&self, layout: ChannelLayout, bytes: Vec<u8>, by: Vec2) -> Option<Node> {
        let (width, height) = (u32::try_from(self.w).ok()?, u32::try_from(self.h).ok()?);
        let image = Image::from_raw(width, height, layout, SampleType::U8, bytes).ok()?;
        let png = encode(&image, Format::Png, &EncodeOptions { png_compression: PngCompression::Fast, ..Default::default() }).ok()?;
        let blob = ImageBlob::png(png);
        let xf = Affine::translate(self.region.origin().to_vec2() + by) * Affine::scale(1.0 / self.scale);
        let key = blob.content_key();
        let im = ImageObject { key, width, height, xf, link: None, placement: Default::default(), pixels: Some(Arc::new(blob)) };
        Some(Node::new(NodeId(0), NodeKind::Image(Box::new(im))))
    }

    /// An opacity mask that shows what `coverage` (0 to 255 a pixel) covers, moved by `by`.
    fn mask(&self, coverage: &[f32], by: Vec2) -> Option<Box<OpacityMask>> {
        let gray = coverage.iter().map(|v| v.round().clamp(0.0, 255.0) as u8).collect();
        Some(Box::new(OpacityMask::new(self.image(ChannelLayout::Gray, gray, by)?, true)))
    }

    /// `color` over what `coverage` covers, moved by `by`.
    fn tint(&self, color: Color, coverage: &[f32], by: Vec2) -> Option<Node> {
        let fill = Appearance::basic(Paint::solid(color), Paint::None, 0.0);
        let mut n = Node::path(NodeId(0), shapes::rectangle(self.region + by), fill);
        n.extras_mut().mask = Some(self.mask(coverage, by)?);
        Some(n)
    }

    /// `plane` blurred by the effect distance `blur` (points).
    fn blur(&self, plane: &mut Vec<f32>, blur: f64) {
        vectorcraft_effects::pixel::blur_plane(plane, self.w, self.h, blur / 2.0 * self.scale);
    }
}

/// Channel `at` of the RGBA `pixels`.
fn channel(pixels: &[u8], at: usize) -> Vec<f32> {
    pixels.as_chunks::<4>().0.iter().map(|p| f32::from(p[at])).collect()
}

/// The premultiplied RGBA `pixels` with straight alpha.
fn straight(pixels: &[u8]) -> Vec<u8> {
    let color = |v: u8, a: u8| if a == 0 { 0 } else { ((u32::from(v) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8 };
    pixels.as_chunks::<4>().0.iter().flat_map(|p| [color(p[0], p[3]), color(p[1], p[3]), color(p[2], p[3]), p[3]]).collect()
}

/// Whether masking `plain` by `shares` matches the feathered premultiplied RGBA pixels.
fn mask_matches(plain: &[u8], soft: &[u8], shares: &[f32]) -> bool {
    plain.as_chunks::<4>().0.iter().zip(soft.as_chunks::<4>().0).zip(shares).all(|((p, s), share)| {
        let cover = share.round().clamp(0.0, 255.0) / 255.0;
        p.iter().zip(s).all(|(&before, &after)| (f32::from(before) * cover - f32::from(after)).abs() <= 4.0)
    })
}

/// Whether a fill or stroke of `n` is a gradient.
fn gradient(n: &Node) -> bool {
    n.appearance.items.iter().any(|i| matches!(i.paint(), Paint::Gradient(_)))
}

/// `n` with the opacity and blending mode an effect draws with.
fn composited(mut n: Node, mode: BlendMode, opacity: f32) -> Node {
    (n.blend, n.opacity) = (mode, opacity);
    n
}

/// Whether the look of `orig` may hold the pixels of its effects: the reader takes the object
/// without comparing it with its look, and places no gradient or pattern of it by its look. The effects
/// shown are the raster effects, with Round Corners on a path, and the fills and strokes are solid
/// colors, or one is a path's gradient fill, which the object itself is written with.
fn takes_pixels(orig: &Node) -> bool {
    let path = matches!(orig.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
    let solid = |p: &Paint| matches!(p, Paint::None | Paint::Solid { .. });
    let own = match &orig.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => true,
        // The reader compares a group with fills or strokes of its own with its look.
        NodeKind::Group { .. } => {
            let unpainted = orig.appearance.items.iter().all(|i| i.paint().is_none());
            unpainted && orig.extras().objects_on_path.is_none() && orig.extras().graph.is_none()
        }
        NodeKind::Text(t) => t.runs.iter().all(|r| solid(&r.style.fill) && solid(&r.style.stroke)),
        _ => false,
    };
    let mut shown = orig.appearance.effects.iter().filter(|e| e.visible).peekable();
    let effects = shown.peek().is_some() && shown.all(|e| raster_effect(e) || path && e.id == "stylize.roundCorners");
    let items = &orig.appearance.items;
    let plain = items.iter().all(|i| {
        let stroke = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if varying_profile(s).is_some());
        i.effects().is_empty() && !corner_dashed(i) && !stroke(i)
    });
    let mut painted = items.iter().filter(|i| !solid(i.paint()));
    let placed = match (painted.next(), painted.next()) {
        (None, _) => true,
        (Some(AppearanceItem::Fill(f)), None) => path && matches!(f.paint, Paint::Gradient(_)),
        _ => false,
    };
    own && effects && plain && placed && !brushed(orig)
}

/// The effects of an object that its look draws: at most one of each.
#[derive(Default)]
struct Effects {
    below: Option<RasterFx>,
    glow: Option<RasterFx>,
    feather: bool,
    blur: bool,
    /// An effect works on the shadow or glow that one listed before it paints, so one image holds the
    /// art with all of them.
    joined: bool,
}

impl Effects {
    /// Those of `effects`. `None` for others, and for two of one kind, which act on each other.
    fn of(effects: &[Effect]) -> Option<Self> {
        let mut out = Self::default();
        for fx in vectorcraft_effects::raster_effects(effects) {
            out.joined |= match fx {
                RasterFx::InnerGlow { .. } => out.below.is_some(),
                RasterFx::Feather { .. } | RasterFx::GaussianBlur { .. } if vectorcraft_effects::changes_pixels(&fx) => {
                    out.below.is_some() || out.glow.is_some()
                }
                _ => false,
            };
            let second = match fx {
                RasterFx::DropShadow { .. } | RasterFx::OuterGlow { .. } => out.below.replace(fx).is_some(),
                RasterFx::InnerGlow { .. } => out.glow.replace(fx).is_some(),
                RasterFx::Feather { .. } | RasterFx::GaussianBlur { .. } if !vectorcraft_effects::changes_pixels(&fx) => continue,
                RasterFx::Feather { .. } => std::mem::replace(&mut out.feather, true),
                RasterFx::GaussianBlur { .. } => std::mem::replace(&mut out.blur, true),
                _ => true,
            };
            if second {
                return None;
            }
        }
        (out.below.is_some() || out.glow.is_some() || out.feather || out.blur).then_some(out)
    }

    /// How many images the look holds.
    fn images(&self) -> usize {
        if self.joined {
            return 1;
        }
        usize::from(self.below.is_some()) + usize::from(self.glow.is_some()) + usize::from(self.feather || self.blur)
    }
}

/// How far the raster effects of `effects` spread past the art (points), at `ppi` pixels an inch.
/// A shadow's distance counts only in the one image of `joined` effects: the pixels of another are
/// placed at it.
fn spread(effects: &[Effect], joined: bool, ppi: f64) -> f64 {
    let away = |dx: f64, dy: f64| if joined { dx.abs().max(dy.abs()) } else { 0.0 };
    // Each spreads from what those before it paint.
    let blurred = vectorcraft_effects::raster_effects(effects).into_iter().map(|fx| match fx {
        RasterFx::DropShadow { blur, dx, dy, .. } => 1.5 * blur + away(dx, dy),
        RasterFx::OuterGlow { blur, .. } => 1.5 * blur,
        RasterFx::GaussianBlur { radius, .. } => 1.5 * radius,
        _ => 0.0,
    });
    blurred.sum::<f64>() + 2.0 * 72.0 / ppi
}

impl Writer<'_> {
    /// The members of the look of `orig` (`n` as baking left it) with what its shadow, glows, Feather and
    /// Gaussian Blur draw, in paint order. `None` for an object whose look is its art alone: one
    /// without such effects or that [`takes_pixels`] turns down, and one without room for the pixels.
    /// An object that shows with such an effect, its own or a member's, gives a warning when its look
    /// lacks it. `live`: the object is live art, whose look is its art alone.
    pub(super) fn effect_look(&mut self, n: &Node, orig: &Node, live: bool) -> Option<Vec<Node>> {
        if !self.effect_pixels || !n.visible {
            return None;
        }
        let raster = |effects: &[Effect]| effects.iter().any(draws_raster);
        let affected = |n: &Node| raster(&n.appearance.effects) || n.appearance.items.iter().any(|i| i.visible() && raster(i.effects()));
        let own = affected(orig);
        // The look holds the members of a group without their effects.
        let (mut members, mut seen) = (false, HashSet::new());
        for c in orig.children().into_iter().flatten() {
            walk_with_masks_once(c, &mut seen, &mut |c| members |= c.visible && affected(c));
        }
        if !(own || members) || vectorcraft_render::painted_bounds(self.doc, n).is_none() {
            return None;
        }
        let look = if live || !own { None } else { self.pixel_look(n, orig) };
        if look.is_none() || members {
            self.warn(super::EFFECT_LOOKS);
        }
        look
    }

    /// [`Self::effect_look`] of an object that has one.
    fn pixel_look(&mut self, n: &Node, orig: &Node) -> Option<Vec<Node>> {
        if self.clip.is_some() || !takes_pixels(orig) {
            return None;
        }
        let shown = Effects::of(&n.appearance.effects)?;
        // The reader may place a gradient by the look, which an image of the art lacks.
        if (shown.blur || shown.joined) && gradient(orig) {
            return None;
        }
        let knockout = n.knockout.resolve(self.knocks_out);
        let mut art = look_art(n);
        if n.knocks_out(self.knocks_out) {
            art.knockout = Knockout::On;
        }
        let scale = if self.writes_reduced_art() { self.canvas_scale } else { 1.0 };
        let ppi = self.doc.raster_ppi() * scale;
        let spread = spread(&n.appearance.effects, shown.joined, ppi);
        let bounds = vectorcraft_render::painted_bounds(self.doc, &art)?;
        let area = Area::over(bounds.inflate(spread, spread), ppi / 72.0)?;
        // A shadow with a Darkness is drawn beside the art ([`shadowed`]).
        if matches!(shown.below, Some(RasterFx::DropShadow { darkness: Some(_), .. })) && area.region.width() > MAX_SHADOW_DISTANCE {
            return None;
        }
        let pixels = area.pixels() * shown.images();
        // Copies of the document's images have the other half of the limit on image data.
        let data = self.payload_bytes.saturating_add(4 * pixels) <= super::images::max_image_data() / 2;
        if !data || !self.has_room(SPARE_OBJECTS) || pixels > self.look_pixels_left {
            return None;
        }
        let deep = self.nest >= super::MAX_NEST;
        if deep && pixels > self.unwritten_pixels_left {
            return None;
        }
        let look = self.effect_members(n, &shown, &art, &area, ppi);
        // The dictionary leaves masks at this depth out, which would expose the full tint. Such a look
        // leaves its pixels to those that are written.
        if deep && look.iter().flatten().any(|m| m.extras().mask.is_some()) {
            self.unwritten_pixels_left -= pixels;
            return None;
        }
        self.look_pixels_left -= pixels;
        let mut look = look?;
        if self.doc.color_mode == ColorMode::Cmyk && look.iter().any(|m| matches!(m.kind, NodeKind::Image(_))) {
            self.warn(super::CMYK_EFFECT_LOOKS);
        }
        for member in &mut look {
            member.locked = n.locked;
        }
        // Effects composite with the art before the object's knockout applies.
        if knockout && look.len() > 1 {
            let mut stack = Node::group(NodeId(0), look.into_iter().map(Arc::new).collect());
            stack.knockout = Knockout::Off;
            stack.locked = n.locked;
            look = vec![stack];
        }
        Some(look)
    }

    /// [`Self::effect_look`] of the effects `shown`, drawn on `area` over `art`, the object without them.
    fn effect_members(&mut self, n: &Node, shown: &Effects, art: &Node, area: &Area, ppi: f64) -> Option<Vec<Node>> {
        let color_mode = self.doc.color_mode;
        if shown.joined {
            let all = self.drawn_pixels(&with_effects(art, n, |_| true), area, color_mode)?;
            return Some(vec![area.image(ChannelLayout::Rgba, straight(&all), Vec2::ZERO)?]);
        }
        let plain = self.drawn_pixels(art, area, color_mode)?;
        let alpha = channel(&plain, 3);
        let soft = if shown.feather || shown.blur { Some(self.drawn_pixels(&with_effects(art, n, softens), area, color_mode)?) } else { None };
        // A shadow or glow falls from the softened art: what softens it is listed first.
        let shape = soft.as_ref().map_or_else(|| alpha.clone(), |soft| channel(soft, 3));
        let mut members = vec![];
        if let Some(fx) = &shown.below {
            members.push(match fx {
                RasterFx::DropShadow { mode, opacity, dx, dy, darkness: Some(_), .. } => {
                    // The shadow alone, drawn beside the area of the art.
                    let away = Area { region: area.region + Vec2::new(area.region.width(), 0.0), ..*area };
                    let shadow = self.drawn_pixels(&shadowed(art, n, area.region.width()), &away, color_mode)?;
                    composited(area.image(ChannelLayout::Rgba, straight(&shadow), Vec2::new(*dx, *dy))?, *mode, *opacity)
                }
                _ => self.cast(fx, &shape, area, ppi)?,
            });
        }
        members.push(match &soft {
            Some(soft) if shown.blur => area.image(ChannelLayout::Rgba, straight(soft), Vec2::ZERO)?,
            Some(soft) => {
                let shares = channel(soft, 3);
                let shares: Vec<f32> = shares.iter().zip(&alpha).map(|(soft, whole)| if *whole > 0.0 { soft / whole * 255.0 } else { 0.0 }).collect();
                let fits = mask_matches(&plain, soft, &shares);
                // The reader may use the look to place a gradient.
                if fits || gradient(n) {
                    if !fits {
                        self.warn(super::EFFECT_LOOKS);
                    }
                    let mut feathered = art.clone();
                    feathered.extras_mut().mask = Some(area.mask(&shares, Vec2::ZERO)?);
                    feathered
                } else {
                    area.image(ChannelLayout::Rgba, straight(soft), Vec2::ZERO)?
                }
            }
            None => art.clone(),
        });
        // The canvas paints it over the feathered art.
        if let Some(RasterFx::InnerGlow { mode, opacity, color, .. }) = &shown.glow {
            // In RGB, the difference between a white glow and a black glow gives its coverage.
            let white = channel(&self.drawn_pixels(&glowing(art, n, "#ffffff"), area, ColorMode::Rgb)?, 0);
            let black = channel(&self.drawn_pixels(&glowing(art, n, "#000000"), area, ColorMode::Rgb)?, 0);
            let covered: Vec<f32> = white.iter().zip(&black).map(|(w, b)| w - b).collect();
            let color = ai_ops::in_mode(*color, self.doc.color_mode);
            members.push(composited(area.tint(color, &covered, Vec2::ZERO)?, *mode, *opacity));
        }
        Some(members)
    }

    /// The Drop Shadow in a color or the Outer Glow `fx` of the art with the alpha `alpha`.
    fn cast(&self, fx: &RasterFx, alpha: &[f32], area: &Area, ppi: f64) -> Option<Node> {
        match fx {
            RasterFx::DropShadow { mode, opacity, dx, dy, blur, color, darkness: None } => {
                let mut covered = alpha.to_vec();
                area.blur(&mut covered, *blur);
                let color = ai_ops::in_mode(*color, self.doc.color_mode);
                Some(composited(area.tint(color, &covered, Vec2::new(*dx, *dy))?, *mode, *opacity))
            }
            RasterFx::OuterGlow { mode, opacity, blur, color } => {
                // As the canvas draws it: around a solid silhouette grown by a quarter of a pixel of
                // the raster effects resolution.
                let mut covered: Vec<f32> = alpha.iter().map(|a| if *a > 0.0 { 255.0 } else { 0.0 }).collect();
                vectorcraft_effects::pixel::dilate_plane(&mut covered, area.w, area.h, 18.0 / ppi * area.scale);
                area.blur(&mut covered, *blur);
                let color = ai_ops::in_mode(*color, self.doc.color_mode);
                Some(composited(area.tint(color, &covered, Vec2::ZERO)?, *mode, *opacity))
            }
            _ => None,
        }
    }

    /// `n` drawn alone on `area` in `mode`, as premultiplied RGBA.
    fn drawn_pixels(&mut self, n: &Node, area: &Area, mode: ColorMode) -> Option<Vec<u8>> {
        let doc = self.doc;
        if self.effect_stage.as_ref().is_none_or(|stage| !std::ptr::eq(stage.of, doc)) {
            let mut stage = doc.clone();
            (stage.page_isolate, stage.page_knockout) = (false, false);
            // The looks of a file have many sizes, most of them small.
            let renderer = vectorcraft_render::Renderer::for_pictures();
            self.effect_stage = Some(Box::new(EffectStage { of: std::ptr::from_ref(doc), doc: stage, renderer }));
        }
        let stage = self.effect_stage.as_mut()?;
        let mut layer = Node::layer(NodeId(u64::MAX), "look", LayerColor::Preset(0));
        layer.children_mut()?.push(Arc::new(n.clone()));
        stage.doc.layers = vec![Arc::new(layer)];
        let options = vectorcraft_render::RenderOptions { background: None, skip_templates: true, ..Default::default() };
        let mode = std::mem::replace(&mut stage.doc.color_mode, mode);
        let drawn = stage.renderer.render_region_with(&stage.doc, area.region, area.scale, &options);
        stage.doc.color_mode = mode;
        ((drawn.width as usize, drawn.height as usize) == (area.w, area.h)).then_some(drawn.pixels)
    }
}

/// `n` as its look holds it: without its name, transparency, opacity mask and effects. A group that
/// doesn't clip is a plain group of its members.
fn look_art(n: &Node) -> Node {
    if let NodeKind::Group { children, clip: false } = &n.kind {
        return Node::group(NodeId(0), children.clone());
    }
    let mut art = n.clone();
    (art.name, art.opacity, art.blend, art.isolate, art.knockout, art.knockout_shape) =
        (None, 1.0, BlendMode::Normal, false, Knockout::Neutral, false);
    if art.extras().mask.is_some() {
        art.extras_mut().mask = None;
    }
    art.appearance.effects.clear();
    art
}

/// `art` with the shown effects of `n` that `takes`.
fn with_effects(art: &Node, n: &Node, takes: impl Fn(&Effect) -> bool) -> Node {
    let mut out = art.clone();
    out.appearance.effects = n.appearance.effects.iter().filter(|e| takes(e) && draws_raster(e)).cloned().collect();
    out
}

/// `art` with the Drop Shadow of `n` at its full strength, `away` points to the right of the art, as it
/// falls from the art with the effects listed before it.
fn shadowed(art: &Node, n: &Node, away: f64) -> Node {
    let mut out = with_effects(art, n, |e| e.id != "stylize.outerGlow");
    if let Some(at) = out.appearance.effects.iter().position(|e| e.id == "stylize.dropShadow") {
        out.appearance.effects.truncate(at + 1);
    }
    for e in out.appearance.effects.iter_mut().filter(|e| e.id == "stylize.dropShadow") {
        let mut params = vectorcraft_effects::merged_params(&e.id, &e.params);
        (params["mode"], params["opacity"], params["x"], params["y"]) = (json!("normal"), json!(100.0), json!(away), json!(0.0));
        e.params = params;
    }
    out
}

/// Whether `e` is a Feather or a Gaussian Blur.
fn softens(e: &Effect) -> bool {
    matches!(e.id.as_str(), "stylize.feather" | "blur.gaussian")
}

/// Whether `e` is a visible shadow, glow, Feather or Gaussian Blur that changes what the object shows.
fn draws_raster(e: &Effect) -> bool {
    e.visible
        && raster_effect(e)
        && (!softens(e) || vectorcraft_effects::raster_effects(std::slice::from_ref(e)).iter().any(vectorcraft_effects::changes_pixels))
}

/// `art` with the Inner Glow of `n` at its full strength in `color`, over the softened art.
fn glowing(art: &Node, n: &Node, color: &str) -> Node {
    let mut out = with_effects(art, n, |e| softens(e) || e.id == "stylize.innerGlow");
    for e in out.appearance.effects.iter_mut().filter(|e| e.id == "stylize.innerGlow") {
        let mut params = vectorcraft_effects::merged_params(&e.id, &e.params);
        (params["mode"], params["opacity"], params["color"]) = (json!("normal"), json!(100.0), json!(color));
        e.params = params;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_object_is_drawn_at_a_lower_scale() {
        let small = Area::over(Rect::new(10.1, 20.1, 30.1, 40.1), 2.0).unwrap();
        assert_eq!((small.scale, small.w, small.h), (2.0, 41, 41));
        assert_eq!(small.region, Rect::new(10.0, 20.0, 30.5, 40.5));
        for bounds in [Rect::new(0.0, 0.0, 5000.0, 5000.0), Rect::new(0.0, 0.0, 100_000.0, 1.0)] {
            let large = Area::over(bounds, 4.0).unwrap();
            assert!(large.scale < 4.0, "{large:?}");
            assert!(large.w.max(large.h) as f64 <= MAX_SIDE, "{large:?}");
            // Rounding out adds at most a row and a column.
            assert!(large.pixels() as f64 <= MAX_AREA + 2.0 * MAX_SIDE, "{large:?}");
        }
        for bounds in [Rect::ZERO, Rect::new(0.0, 0.0, f64::INFINITY, 1.0), Rect::new(f64::NAN, 0.0, 1.0, 1.0)] {
            assert_eq!(Area::over(bounds, 1.0), None);
        }
    }

    #[test]
    fn a_look_past_the_pixel_limit_goes_without_them_with_a_warning() {
        let doc = Document::new(100.0, 100.0);
        let square = shapes::rectangle(Rect::new(20.0, 20.0, 40.0, 40.0));
        let mut n = Node::path(NodeId(7), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        n.appearance.effects = vec![vectorcraft_effects::new_effect("stylize.feather", &json!({"radius": 5.0})).unwrap()];
        for (left, members) in [(MAX_LOOK_PIXELS, Some(1)), (100, None)] {
            let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
            (w.effect_pixels, w.look_pixels_left) = (true, left);
            assert_eq!(w.effect_look(&n, &n, false).map(|look| look.len()), members, "{left}");
            assert_eq!(w.warnings.iter().any(|warning| warning == super::super::EFFECT_LOOKS), members.is_none(), "{left}");
        }
        // A look whose mask is nested too deep to be written leaves the pixels to the looks after it, and
        // takes them from a limit of its own.
        let look_at = |nest: u32| {
            let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
            (w.effect_pixels, w.nest) = (true, nest);
            let written = w.effect_look(&n, &n, false).is_some();
            (written, w.look_pixels_left < MAX_LOOK_PIXELS, w.unwritten_pixels_left < MAX_LOOK_PIXELS)
        };
        assert_eq!(look_at(0), (true, true, false));
        assert_eq!(look_at(super::super::MAX_NEST), (false, false, true));
    }

    /// Looks of many sizes share one renderer, which would start its threads again for each size.
    #[test]
    fn small_looks_are_drawn_on_the_calling_thread() {
        let mut doc = Document::new(4000.0, 4000.0);
        doc.raster_effects_ppi = 72.0;
        let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        w.effect_pixels = true;
        for (side, threads) in [(20.0, 0), (1100.0, 2), (30.0, 0)] {
            let square = shapes::rectangle(Rect::new(100.0, 100.0, 100.0 + side, 100.0 + side));
            let mut n = Node::path(NodeId(7), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            n.appearance.effects = vec![vectorcraft_effects::new_effect("stylize.dropShadow", &json!({})).unwrap()];
            assert_eq!(w.effect_look(&n, &n, false).map(|look| look.len()), Some(2), "{side}");
            let renderer = &mut w.effect_stage.as_mut().unwrap().renderer;
            assert_eq!(renderer.stats.threads, threads, "{side}");
            // The looks after the first find workers on every computer.
            renderer.threads = 2;
        }
    }

    #[test]
    fn two_effects_of_one_kind_have_no_pixels() {
        let fx = |id: &str| vectorcraft_effects::new_effect(id, &json!({})).unwrap();
        assert!(Effects::of(&[fx("stylize.dropShadow"), fx("stylize.innerGlow"), fx("stylize.feather")]).is_some());
        assert!(Effects::of(&[fx("stylize.dropShadow"), fx("stylize.outerGlow")]).is_none());
        assert!(Effects::of(&[fx("stylize.feather"), fx("stylize.feather")]).is_none());
        assert!(Effects::of(&[]).is_none());
        let mut hidden = fx("stylize.feather");
        hidden.visible = false;
        assert!(Effects::of(&[hidden]).is_none());
    }
}
