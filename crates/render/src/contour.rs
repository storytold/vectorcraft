//! Canvas images for paints that follow the outline of their geometry.

use std::borrow::Cow;
use std::cell::RefCell;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Once, Weak};

use craft_geom::kurbo::{Affine, BezPath, PathEl, Rect, Shape as _};
use vectorcraft_color::{GradientPaint, cms};
use vectorcraft_effects::contour::{ContourRaster, ContourRasterError};
use vello_cpu::color::PremulRgba8;
use vello_cpu::peniko::{Extend, Fill, ImageQuality, ImageSampler};
use vello_cpu::{Image, ImageSource, Pixmap, RenderContext};

use crate::ink::Ink;
use crate::lru::FrameCache;
use crate::thin::Outline;
use crate::{FillRule, Frame, Renderer};

#[derive(Clone)]
struct ContourImage {
    bounds: Rect,
    pixels: Arc<Pixmap>,
    hard_edge_path: Option<Arc<BezPath>>,
    // Reserves this context's address until the entry is evicted.
    _cms: Weak<cms::Cms>,
}

thread_local! {
    static IMAGES: RefCell<FrameCache<u64, ContourImage>> = RefCell::new(FrameCache::new(24 << 20, 64));
}

#[derive(Clone, Copy, Hash)]
struct Sampling {
    even_odd: bool,
    fill: bool,
    hard_edges: bool,
    ink: Ink,
}

fn key(g: &GradientPaint, path: &BezPath, scale: f64, sampling: Sampling, cms: &Arc<cms::Cms>) -> u64 {
    let mut key = DefaultHasher::new();
    (scale.to_bits(), sampling, Arc::as_ptr(cms)).hash(&mut key);
    if let Some(c) = g.contour() {
        (c.direction as u8, c.distance.to_bits()).hash(&mut key);
    }
    (g.gradient.method as u8, g.gradient.dither, g.gradient.midpoints).hash(&mut key);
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
        let sampling = Sampling { even_odd: rule == FillRule::EvenOdd, fill, hard_edges: f.opts.anti_alias == crate::AntiAlias::None, ink: f.ink };
        if draw(ctx, f, g, path, sampling, self.widens(f)) {
            self.stats.contour_fallbacks += 1;
        }
    }
}

/// Draw a contour in frame `f`, returning true when it painted its first stop as a fallback. `widens`:
/// its thin shapes are drawn a pixel thick ([`Renderer::widens`]).
fn draw(ctx: &mut RenderContext, f: &Frame, g: &GradientPaint, path: &BezPath, mut sampling: Sampling, widens: bool) -> bool {
    let Some(contour) = g.contour() else { return false };
    if path.elements().is_empty() || g.has_only_transparent_stops() {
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
    let adjusted = f.gradient(&g.gradient).map(|gradient| GradientPaint { gradient, ..g.clone() });
    if adjusted.is_some() {
        sampling.ink = sampling.ink.base();
    }
    let g = adjusted.as_ref().unwrap_or(g);
    let view = widens.then_some(view);
    let first_stop = |ctx: &mut RenderContext| {
        let (path, rule) = shown(view, path, if sampling.even_odd { FillRule::EvenOdd } else { FillRule::NonZero });
        fallback(ctx, g, &path, sampling.ink, rule == FillRule::EvenOdd)
    };
    if !contour.valid() || !ContourRaster::can_sample(path) || !crate::node_checks::device_bounds(screen) {
        return first_stop(ctx);
    }
    let ContourImage { bounds, pixels: image, hard_edge_path, .. } = match cached_image(g, path, scale, sampling) {
        Ok(Some(image)) => image,
        Ok(None) => return false,
        Err(_) => return first_stop(ctx),
    };
    let sampler = ImageSampler { x_extend: Extend::Pad, y_extend: Extend::Pad, quality: ImageQuality::Medium, alpha: 1.0 };
    let scale = Affine::scale_non_uniform(bounds.width() / f64::from(image.width()), bounds.height() / f64::from(image.height()));
    ctx.set_paint(Image { image: ImageSource::Pixmap(image), sampler });
    ctx.set_paint_transform(Affine::translate(bounds.origin().to_vec2()) * scale);
    ctx.set_fill_rule(Fill::NonZero);
    if let Some(path) = &hard_edge_path {
        ctx.fill_path(&shown(view, path, FillRule::NonZero).0);
    } else {
        ctx.fill_path(&bounds.to_path(0.0));
    }
    ctx.reset_paint_transform();
    false
}

/// `path` with its thin shapes drawn a pixel thick under the transform `view`, if there is one, and the
/// rule that fills it.
fn shown(view: Option<Affine>, path: &BezPath, rule: FillRule) -> (Cow<'_, BezPath>, FillRule) {
    match view {
        Some(view) => crate::thin::shown(view, Cow::Borrowed(path), Outline::Fill(rule)),
        None => (Cow::Borrowed(path), rule),
    }
}

fn cached_image(g: &GradientPaint, path: &BezPath, scale: f64, sampling: Sampling) -> Result<Option<ContourImage>, ContourRasterError> {
    let cms = cms::active();
    let k = key(g, path, scale, sampling, &cms);
    let cached = IMAGES.with(|images| {
        let mut cache = images.borrow_mut();
        let tick = cache.tick();
        cache.get(&k, tick).cloned()
    });
    if cached.is_some() {
        return Ok(cached);
    }
    let Some(raster) = ContourRaster::sample(g, path, sampling.even_odd, scale, sampling.fill, sampling.hard_edges, &|c| sampling.ink.rgb(c))? else {
        return Ok(None);
    };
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
    let bytes = raster.rgba.len() + raster.hard_edge_path.as_ref().map_or(0, |p| std::mem::size_of_val(p.elements()));
    let image = ContourImage {
        bounds: raster.bounds,
        pixels: Arc::new(Pixmap::from_parts(data, raster.width, raster.height)),
        hard_edge_path: raster.hard_edge_path.map(Arc::new),
        _cms: Arc::downgrade(&cms),
    };
    IMAGES.with(|images| {
        let mut cache = images.borrow_mut();
        let tick = cache.tick();
        cache.insert(k, image.clone(), bytes, tick);
    });
    Ok(Some(image))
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

#[cfg(test)]
#[test]
fn contour_cache_reserves_its_color_context_address_until_eviction() {
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientStop};

    let paint =
        GradientPaint::new(Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]));
    let path = Rect::new(5.0, 5.0, 40.0, 40.0).to_path(0.1);
    let sampling = Sampling { fill: true, even_odd: false, hard_edges: false, ink: Ink::Display };
    let first = Arc::new(cms::Cms::default());
    let second = Arc::new(cms::Cms::default());
    let render = |context: &Arc<cms::Cms>| cms::with_active(context.clone(), || cached_image(&paint, &path, 1.0, sampling).unwrap().unwrap().pixels);
    let image = render(&first);
    assert!(Arc::ptr_eq(&image, &render(&first)), "the same color context reuses the image");
    assert!(!Arc::ptr_eq(&image, &render(&second)), "a different context gets a new image");
    assert!(Arc::weak_count(&first) > 0, "the cached image keeps the context address reserved");
    assert_eq!(Arc::strong_count(&first), 1, "the cache permits the context itself to be dropped");
}
