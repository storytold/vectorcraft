//! Reuse finished shadow pixels for matching silhouettes of integer-translated PDF rectangles.

use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{FillRule, Rect};
use craft_image_codecs::PngCompression;
use vectorcraft_color::{
    BlendMode, Color, Paint,
    cms::{self, Cms},
};
use vectorcraft_doc::{AppearanceItem, ColorMode, Document, ImageBlob, LiveShape, Node, NodeKind};

use super::{RasterFx, effects, raster_fx};

const MAX_ENTRIES: usize = 256;
const MAX_BYTES: usize = 2 << 20;
// Coordinates in this range remain exact when represented in the raster's phase units.
const MAX_COORD: f64 = 1_048_576.;
const PHASE_UNITS: f64 = 8.0;

#[derive(Eq, Hash, PartialEq)]
pub(super) struct Key {
    size: [i32; 2],
    region_at_rectangle: [i32; 4],
    fill: Option<[u32; 3]>,
    shadow: Shadow,
}

#[derive(Eq, Hash, PartialEq)]
struct Shadow {
    mode: BlendMode,
    opacity: u32,
    offset: [i32; 2],
    blur: u64,
    color: [u32; 3],
    darkness: Option<u32>,
}

pub(super) struct ShadowCache {
    cms: Arc<Cms>,
    saved: HashMap<Key, (ImageBlob, (u32, u32))>,
    bytes: usize,
}

impl ShadowCache {
    pub(super) fn new() -> Self {
        Self { cms: cms::active(), saved: HashMap::new(), bytes: 0 }
    }

    pub(super) fn key(&self, doc: &Document, whole: &Node, region: Rect, scale: f64, compression: PngCompression) -> Option<Key> {
        if scale != 1.0
            || compression != PngCompression::Fast
            || doc.color_mode != ColorMode::Rgb
            || doc.raster_effects != Default::default()
            || !self.cms.rgb_is_srgb()
            || !Arc::ptr_eq(&self.cms, &cms::active())
            || whole.extras != Default::default()
            || whole.isolate
            || whole.knockout != Default::default()
            || whole.knockout_shape
            || whole.bbox_angle != 0.0
        {
            return None;
        }
        let NodeKind::Path { path, rule: FillRule::NonZero, live, clipping: false, guide: false } = &whole.kind else {
            return None;
        };
        // The renderer paints the stored path. Unrounded live rectangles can use the same
        // geometry checks as ordinary paths.
        if live.as_deref().is_some_and(|shape| !matches!(shape, LiveShape::Rectangle { radii, .. } if radii.iter().all(|&r| r == 0.0))) {
            return None;
        }
        let [contour] = &path.subpaths[..] else { return None };
        if !contour.closed || contour.anchors.len() != 4 || !(0..4).all(|i| contour.segment_is_line(i)) {
            return None;
        }
        let [a, b, c, d] = [0, 1, 2, 3].map(|i| contour.anchors[i].p);
        if !(a.x < b.x && a.y == b.y && b.x == c.x && b.y < c.y && c.y == d.y && c.x > d.x && d.x == a.x)
            || ![a.x, a.y, c.x, c.y].into_iter().all(is_exact_integer)
        {
            return None;
        }

        // Require an exact pixel phase and keep the region's size and relative origin
        // in the key. A fractional translation or a resolution cap can change the raster.
        let edges = [region.x0, region.y0, region.x1, region.y1];
        if !edges.into_iter().all(|edge| edge.abs() <= MAX_COORD / 2.0 && (PHASE_UNITS * edge).fract() == 0.0) {
            return None;
        }
        let region_at_rectangle = [region.x0 - a.x, region.y0 - a.y, region.x1 - a.x, region.y1 - a.y].map(|offset| (offset * PHASE_UNITS) as i32);

        let mut painted = whole.appearance.items.iter().filter(|item| effects::paints(item));
        let AppearanceItem::Fill(fill) = painted.next()? else { return None };
        let Paint::Solid { color: fill_color, swatch: None, tint } = &fill.paint else { return None };
        let [effect] = &whole.appearance.effects[..] else { return None };
        if painted.next().is_some()
            || *tint != 1.0
            || fill.opacity != 1.0
            || fill.blend != BlendMode::Normal
            || fill.overprint
            || fill.source_inks.is_some()
            || whole.appearance.items.iter().any(|item| !item.effects().is_empty())
            || !effect.visible
            || effect.id != "stylize.dropShadow"
        {
            return None;
        }
        let effects = raster_fx(whole);
        let [RasterFx::DropShadow { mode, opacity, dx, dy, blur, color, darkness }] = effects.as_slice() else { return None };
        let offset = [*dx, *dy];
        if !offset.into_iter().all(is_exact_integer) || !(0.0..=MAX_COORD).contains(blur) {
            return None;
        }
        let fill = rgb_bits(*fill_color)?;
        let uses_fill_color = darkness.is_some() || !matches!(mode, BlendMode::Normal | BlendMode::Multiply);
        Some(Key {
            size: [(c.x - a.x) as i32, (c.y - a.y) as i32],
            region_at_rectangle,
            // Ordinary drop shadows read only the silhouette. Darkness uses the source color.
            fill: uses_fill_color.then_some(fill),
            shadow: Shadow {
                mode: *mode,
                opacity: opacity.to_bits(),
                offset: offset.map(|value| value as i32),
                blur: blur.to_bits(),
                color: rgb_bits(*color)?,
                darkness: darkness.map(f32::to_bits),
            },
        })
    }

    pub(super) fn get(&self, key: &Key) -> Option<(ImageBlob, (u32, u32))> {
        self.saved.get(key).cloned()
    }

    pub(super) fn remember(&mut self, key: Key, blob: &ImageBlob, size: (u32, u32)) {
        let bytes = self.bytes.saturating_add(blob.bytes.len());
        if self.saved.len() < MAX_ENTRIES && bytes <= MAX_BYTES {
            self.saved.insert(key, (blob.clone(), size));
            self.bytes = bytes;
        }
    }
}

fn is_exact_integer(value: f64) -> bool {
    value.abs() <= MAX_COORD && value.fract() == 0.0
}

fn rgb_bits(color: Color) -> Option<[u32; 3]> {
    let Color::Rgb { r, g, b } = color else { return None };
    let rgb = [r, g, b];
    rgb.into_iter().all(|value| (0.0..=1.0).contains(&value)).then_some(rgb.map(f32::to_bits))
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::shapes;
    use serde_json::json;
    use vectorcraft_doc::{Appearance, Effect, NodeId};

    #[test]
    fn ordinary_pdf_shadows_share_pixels_with_fractional_blur() {
        let mut doc = Document::new(200.0, 100.0);
        doc.color_mode = ColorMode::Rgb;
        let cache = ShadowCache::new();
        let rectangle = |x, fill, blur, shade| {
            let mut node =
                Node::path(NodeId(2), shapes::rectangle(Rect::new(x, 0.0, x + 12.0, 12.0)), Appearance::basic(Paint::solid(fill), Paint::None, 0.0));
            node.appearance.effects.push(Effect {
                id: "stylize.dropShadow".into(),
                params: json!({"mode": "multiply", "x": 2, "y": 3, "blur": blur, "opacity": 75, "shade": shade, "darkness": 50}),
                visible: true,
            });
            node
        };
        let key = |cache: &ShadowCache, x, fill, blur, shade| {
            let art = rectangle(x, fill, blur, shade);
            let region = Rect::new(x - 5.0, -5.0, x + 25.0, 25.0);
            cache.key(&doc, &art, region, 1.0, PngCompression::Fast).expect("eligible PDF rectangle shadow")
        };
        let red = Color::rgb(1.0, 0.0, 0.0);
        let blue = Color::rgb(0.0, 0.0, 1.0);
        let first = key(&cache, 10.0, red, 2.25, "color");
        let moved = key(&cache, 60.0, blue, 2.25, "color");
        assert!(first == moved, "ordinary shadows use equal silhouettes");
        assert!(first != key(&cache, 60.0, blue, 2.5, "color"));
        assert!(key(&cache, 10.0, red, 2.25, "darkness") != key(&cache, 60.0, blue, 2.25, "darkness"));

        let pixels = |x, fill| {
            let node = rectangle(x, fill, 2.25, "color");
            let mut doc = doc.clone();
            let image = super::super::raster_image(&mut doc, &node, true, false).unwrap();
            let NodeKind::Image(image) = &image.kind else { panic!("expected rasterized shadow") };
            doc.image_blob(image).unwrap().bytes.clone()
        };
        assert_eq!(pixels(10.0, red), pixels(60.0, blue));
    }
}
