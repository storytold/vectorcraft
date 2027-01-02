//! Fits a repeating tile to the positions the painter can find in it.
//!
//! The painter wraps a position into the tile in `f32`. Too far out, the wrapped position falls
//! before the tile's first pixel. [`near_placement`](super::near_placement) keeps the frame's corner
//! near the tile. If the frame still reaches too far along an axis, the tile is averaged down to
//! about one tile pixel per device pixel, or to a single pixel that fills the axis. The axes are the
//! tile's own, so a tile squeezed that far along its diagonal becomes one color.

use std::cell::RefCell;
use std::sync::{Arc, Weak};

use craft_geom::Affine;
use vello_cpu::Pixmap;
use vello_cpu::color::PremulRgba8;
use vello_cpu::peniko::Extend;

use crate::lru::{self, FrameCache};

/// The address of a tile's raster, and the size it is averaged down to.
type AveragedKey = (usize, u16, u16);

/// Tiles averaged down, with the raster each was made from. The `Weak` keeps the raster's address
/// from being used again.
type AveragedTiles = FrameCache<AveragedKey, (Weak<Pixmap>, Arc<Pixmap>), std::hash::RandomState>;

// Not carried: a cache, which costs only time where it is empty.
thread_local! {
    /// The tiles averaged down for the paints on this thread.
    static AVERAGED: RefCell<AveragedTiles> = RefCell::new(FrameCache::new(lru::AVERAGED_TILE_BUDGET, usize::MAX));
}

/// The most pixels of the tile that a device pixel crosses, with a start of at most
/// [`MAX_START_PX`], in a placement that stays within [`MAX_REPEAT_PX`] in every frame up to
/// [`MAX_CONTEXT_SIDE`](crate::options::MAX_CONTEXT_SIDE).
const MAX_PER_PIXEL: f64 = 16.0;

/// The farthest the frame's corner is from the tile, in the tile's pixels, in such a placement.
const MAX_START_PX: f64 = 1_048_576.0;

/// The limit for repeating a tile as it is. Wrap error stays under one pixel up to twice this far.
const MAX_REPEAT_PX: f64 = 2_097_152.0;

/// Filter layers can paint this many device pixels past the frame's edges.
const MARGIN: f64 = 1024.0;

/// A tile as the painter can repeat it.
pub(super) struct Fitted {
    pub(super) pixmap: Arc<Pixmap>,
    /// The paint transform: the tile's pixels to the paint's user space.
    pub(super) xf: Affine,
    pub(super) x_extend: Extend,
    pub(super) y_extend: Extend,
    /// Whether fitting the original tile can depend on the frame's size.
    pub(super) sized_by_frame: bool,
}

/// One axis of the tile's raster.
#[derive(Clone, Copy)]
struct Axis {
    /// Pixels in the tile's own raster.
    full: u16,
    /// Pixels it is averaged down to.
    px: u16,
    /// Pattern units a pixel.
    step: f64,
    extend: Extend,
}

impl Axis {
    fn new(full: u16, px_per_unit: f64) -> Self {
        Self { full, px: full, step: 1.0 / px_per_unit, extend: Extend::Repeat }
    }

    /// Fit an axis that reaches `farthest` tile pixels, crossing `per_pixel` per device pixel.
    /// Keep at least two pixels if the tile repeats, or use one pixel to fill the axis.
    /// Returns whether the axis changed.
    fn fit(&mut self, farthest: f64, per_pixel: f64) -> bool {
        if self.extend == Extend::Pad || farthest <= MAX_REPEAT_PX {
            return false;
        }
        let full = f64::from(self.full);
        let period = full / per_pixel;
        let px = period.round().max(2.0);
        if self.px == self.full && period > 1.0 && px < full {
            self.px = px as u16;
            self.step *= full / px;
        } else {
            // Stretch the single pixel across the frame's reach.
            self.px = 1;
            self.step *= farthest;
            self.extend = Extend::Pad;
        }
        true
    }
}

/// Fit tile `pm`, at `sx` × `sy` pixels per pattern unit and placed by `xf` under `view`, to the
/// painter's repeat range for this frame. `None` when its placement in the frame has no inverse.
pub(super) fn fit(view: Affine, pm: Arc<Pixmap>, xf: Affine, (sx, sy): (f64, f64), (width, height): (u16, u16)) -> Option<Fitted> {
    let mut across = Axis::new(pm.width(), sx);
    let mut down = Axis::new(pm.height(), sy);
    let (width, height) = (f64::from(width) + MARGIN, f64::from(height) + MARGIN);
    let mut sized_by_frame = None;
    // Each axis changes at most twice.
    let (xf, sized_by_frame) = loop {
        let placed = xf * Affine::scale_non_uniform(across.step, down.step);
        // Device pixels to pixels of the tile.
        let inverse = (view * placed).inverse();
        if !inverse.is_finite() {
            return None;
        }
        let [a, b, c, d, e, f] = inverse.as_coeffs();
        let (across_step, down_step) = (a.hypot(c), b.hypot(d));
        let (across_start, down_start) = (e.abs(), f.abs());
        let sized_by_frame = *sized_by_frame
            .get_or_insert_with(|| across_step > MAX_PER_PIXEL || down_step > MAX_PER_PIXEL || across_start.max(down_start) > MAX_START_PX);
        let across_changed = across.fit(across_start + width * a.abs() + height * c.abs(), across_step);
        let down_changed = down.fit(down_start + width * b.abs() + height * d.abs(), down_step);
        if !across_changed && !down_changed {
            break (placed, sized_by_frame);
        }
    };
    let pixmap = if (across.px, down.px) == (pm.width(), pm.height()) { pm } else { averaged_once(&pm, across.px, down.px) };
    Some(Fitted { pixmap, xf, x_extend: across.extend, y_extend: down.extend, sized_by_frame })
}

/// The first output pixel that source pixel `x` meets, and its overlap with that pixel and the next.
fn overlaps(x: usize, from: usize, to: usize) -> (usize, [usize; 2]) {
    let start = x * to;
    let first = to.min(from - start % from);
    (start / from, [first, to - first])
}

/// Average `pm` down to `w` × `h` pixels, neither more than it has. Weight each source pixel by
/// its overlap with each output pixel.
pub(super) fn averaged(pm: &Pixmap, w: u16, h: u16) -> Pixmap {
    let (from_w, from_h) = (usize::from(pm.width()), usize::from(pm.height()));
    let (to_w, to_h) = (usize::from(w), usize::from(h));
    let mut data = Vec::with_capacity(to_w * to_h);
    if w == 0 || h == 0 {
        return Pixmap::from_parts_with_opacity(data, w, h, pm.may_have_transparency());
    }
    let area = from_w as u64 * from_h as u64;
    let mean = |total: u64| ((total + area / 2) / area) as u8;
    // A source row can contribute to at most two output rows.
    let mut current = vec![[0u64; 4]; to_w];
    let mut next = vec![[0u64; 4]; to_w];
    for (y, row) in pm.data().chunks_exact(from_w).enumerate() {
        let (out_y, weights) = overlaps(y, from_h, to_h);
        for (sums, wy) in [&mut current, &mut next].into_iter().zip(weights) {
            if wy == 0 {
                continue;
            }
            for (x, p) in row.iter().enumerate() {
                let (out_x, weights) = overlaps(x, from_w, to_w);
                for (sum, wx) in sums.iter_mut().skip(out_x).zip(weights) {
                    if wx == 0 {
                        continue;
                    }
                    let weight = wx as u64 * wy as u64;
                    for (total, v) in sum.iter_mut().zip([p.r, p.g, p.b, p.a]) {
                        *total += u64::from(v) * weight;
                    }
                }
            }
        }
        if (y + 1) * to_h >= (out_y + 1) * from_h {
            data.extend(current.iter_mut().map(std::mem::take).map(|[r, g, b, a]| PremulRgba8 { r: mean(r), g: mean(g), b: mean(b), a: mean(a) }));
            std::mem::swap(&mut current, &mut next);
        }
    }
    Pixmap::from_parts_with_opacity(data, w, h, pm.may_have_transparency())
}

/// [`averaged`], kept for the other paints that repeat `pm` at the same size.
fn averaged_once(pm: &Arc<Pixmap>, w: u16, h: u16) -> Arc<Pixmap> {
    let key = (Arc::as_ptr(pm) as usize, w, h);
    AVERAGED.with_borrow_mut(|kept| {
        let now = kept.tick();
        if let Some((_, small)) = kept.get_if(&key, now, |(from, _)| std::ptr::eq(from.as_ptr(), Arc::as_ptr(pm))) {
            return small.clone();
        }
        let small = Arc::new(averaged(pm, w, h));
        // Its pixels, its entry, and the two rasters' own structs.
        let bytes = size_of_val(small.data()) + size_of::<AveragedKey>() + 4 * size_of::<Pixmap>();
        kept.insert(key, (Arc::downgrade(pm), small.clone()), bytes, now);
        small
    })
}
