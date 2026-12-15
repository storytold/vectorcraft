//! Canvas images for paints that follow the outline of their geometry.

use std::cell::RefCell;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Once};

use craft_geom::kurbo::{Affine, BezPath, PathEl, Rect, Shape as _};
use vectorcraft_color::GradientPaint;
use vectorcraft_effects::contour::ContourRaster;
use vello_cpu::color::PremulRgba8;
use vello_cpu::peniko::{Extend, Fill, ImageQuality, ImageSampler};
use vello_cpu::{Image, ImageSource, Pixmap, RenderContext};

use crate::ink::Ink;
use crate::lru::FrameCache;
use crate::{FillRule, Frame, Renderer};

type ContourImage = (Rect, Arc<Pixmap>);

thread_local! {
    static IMAGES: RefCell<FrameCache<u64, ContourImage>> = RefCell::new(FrameCache::new(24 << 20, 64));
}

fn key(g: &GradientPaint, path: &BezPath, even_odd: bool, scale: f64, fill: bool, ink: Ink) -> u64 {
    let mut key = DefaultHasher::new();
    (even_odd, scale.to_bits(), fill, ink, Arc::as_ptr(&vectorcraft_color::cms::active()) as usize).hash(&mut key);
    if let Some(c) = g.contour() {
        (c.direction as u8, c.distance.to_bits()).hash(&mut key);
    }
    (g.gradient.method as u8, g.gradient.dither).hash(&mut key);
    for s in &g.gradient.stops {
        (s.offset.to_bits(), s.opacity.to_bits(), s.midpoint.to_bits(), s.color.key()).hash(&mut key);
    }
    for el in path.elements() {
        std::mem::discriminant(el).hash(&mut key);
        let mut point = |p: &craft_geom::Point| (p.x.to_bits(), p.y.to_bits()).hash(&mut key);
        match el {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => point(p),
            PathEl::QuadTo(p, q) => {
                point(p);
                point(q);
            }
            PathEl::CurveTo(p, q, r) => {
                point(p);
                point(q);
                point(r);
            }
            PathEl::ClosePath => {}
        }
    }
    key.finish()
}

impl Renderer {
    pub(crate) fn draw_contour(&mut self, ctx: &mut RenderContext, f: &Frame, g: &GradientPaint, path: &BezPath, rule: FillRule, fill: bool) {
        if draw(ctx, g, path, rule == FillRule::EvenOdd, f.ink, fill) {
            self.stats.contour_fallbacks += 1;
        }
    }
}

/// Draw a contour, returning true when it painted its first stop as a fallback.
fn draw(ctx: &mut RenderContext, g: &GradientPaint, path: &BezPath, even_odd: bool, ink: Ink, fill: bool) -> bool {
    let Some(contour) = g.contour() else { return false };
    if path.elements().is_empty() {
        return false;
    }
    let bounds = contour.bounds(path.bounding_box());
    let view = *ctx.transform();
    let screen = view.transform_rect_bbox(bounds);
    let target = Rect::new(0.0, 0.0, f64::from(ctx.width()), f64::from(ctx.height()));
    if !screen.is_finite() || screen.intersect(target).area() <= 0.0 {
        return false;
    }
    let [a, b, c, d, _, _] = view.as_coeffs();
    // Quantized steps let redraws at nearby zooms use the same raster.
    let scale = 2.0f64.powf((4.0 * a.hypot(b).max(c.hypot(d)).log2()).ceil() / 4.0);
    let adjusted = ink.gradient(&g.gradient).map(|gradient| GradientPaint { gradient, ..g.clone() });
    let ink = if adjusted.is_some() { ink.base() } else { ink };
    let g = adjusted.as_ref().unwrap_or(g);
    if !contour.valid() || !ContourRaster::can_sample(path) || !crate::node_checks::device_bounds(screen) {
        return fallback(ctx, g, path, ink, even_odd);
    }
    let image = cached_image(g, path, even_odd, scale, ink, fill);
    let Some((bounds, image)) = image else {
        return fallback(ctx, g, path, ink, even_odd);
    };
    let sampler = ImageSampler { x_extend: Extend::Pad, y_extend: Extend::Pad, quality: ImageQuality::Medium, alpha: 1.0 };
    let scale = Affine::scale_non_uniform(bounds.width() / f64::from(image.width()), bounds.height() / f64::from(image.height()));
    ctx.set_paint(Image { image: ImageSource::Pixmap(image), sampler });
    ctx.set_paint_transform(Affine::translate(bounds.origin().to_vec2()) * scale);
    ctx.set_fill_rule(Fill::NonZero);
    ctx.fill_path(&bounds.to_path(0.0));
    false
}

fn cached_image(g: &GradientPaint, path: &BezPath, even_odd: bool, scale: f64, ink: Ink, fill: bool) -> Option<ContourImage> {
    let k = key(g, path, even_odd, scale, fill, ink);
    let cached = IMAGES.with(|images| {
        let mut cache = images.borrow_mut();
        let tick = cache.tick();
        cache.get(&k, tick).cloned()
    });
    cached.or_else(|| {
        let raster = ContourRaster::new(g, path, even_odd, scale, fill, &|c| ink.rgb(c))?;
        let data = raster
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&[r, g, b, a]| {
                let premul = |v: u8| ((u16::from(v) * u16::from(a) + 127) / 255) as u8;
                PremulRgba8 { r: premul(r), g: premul(g), b: premul(b), a }
            })
            .collect();
        let image = (raster.bounds, Arc::new(Pixmap::from_parts(data, raster.width, raster.height)));
        IMAGES.with(|images| {
            let mut cache = images.borrow_mut();
            let tick = cache.tick();
            cache.insert(k, image.clone(), usize::from(raster.width) * usize::from(raster.height) * 4, tick);
        });
        Some(image)
    })
}

fn fallback(ctx: &mut RenderContext, g: &GradientPaint, path: &BezPath, ink: Ink, even_odd: bool) -> bool {
    let Some(stop) = g.gradient.stops.first() else { return false };
    if !crate::node_checks::device_bounds(ctx.transform().transform_rect_bbox(path.control_box())) {
        return false;
    }
    static WARNING: Once = Once::new();
    WARNING.call_once(|| log::warn!("A contour gradient could not be rasterized. The canvas uses its first stop."));
    ctx.set_paint(ink.color(&stop.color, stop.opacity));
    ctx.set_fill_rule(if even_odd { Fill::EvenOdd } else { Fill::NonZero });
    ctx.fill_path(path);
    true
}
