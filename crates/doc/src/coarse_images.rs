//! Which images of an imported file are drawn with hard pixels
//! ([`pixelated`](crate::NodeExtras::pixelated)): the coarse ones that the file doesn't ask to smooth.

use kurbo::{Affine, Vec2};

/// Warning: a use of a pattern takes the swatch that its cell was drawn for at another size.
pub const NEAREST_SIZE: &str =
    "a pattern is used at more sizes than its cell is read for: at some of them, its images and lines can look as they do at another size";

/// Points across an image's samples from which they are coarse ([`coarse`]): 36 samples an inch.
const COARSE_SAMPLE: f64 = 2.0;

/// Are the samples of an image coarse, which `xf` maps into the document: each at least
/// [`COARSE_SAMPLE`] across both ways? PostScript and PDF paint an enlarged image without `Interpolate`
/// (PLRM 3rd ed. §4.10 and ISO 32000-1 §8.9.5.3, false when an image dictionary leaves it out) with hard
/// pixels, which show in such an image at the document's own size. A finer one (a photo) is smoothed when
/// the view enlarges it, as placed images are, and keeps its smooth reduced views.
pub fn coarse(xf: Affine) -> bool {
    let [a, b, c, d, ..] = xf.as_coeffs();
    // `xf` comes from inverted matrices: a size within rounding of the limit counts as at it.
    let wide = |v: f64| v >= COARSE_SAMPLE - 1e-6;
    wide(a.hypot(b)) && wide(c.hypot(d))
}

/// Most sizes listed in a [`SampleSizes`].
const MAX_SIZES: usize = 64;

/// The sizes of the images drawn in one space (a pattern's cell, or the document) whose size tells whether
/// they are [`coarse`], with those of the patterns painted there: what maps their samples into the space,
/// without its translation, each once.
#[derive(Clone, Debug, Default)]
pub struct SampleSizes {
    listed: Vec<Affine>,
    /// Are there more sizes than [`MAX_SIZES`]?
    more: bool,
}

impl SampleSizes {
    /// Lists an image whose samples `samples` maps into the space.
    pub fn note(&mut self, samples: Affine) {
        let samples = samples.with_translation(Vec2::ZERO);
        if self.listed.contains(&samples) {
            return;
        }
        if self.listed.len() < MAX_SIZES {
            self.listed.push(samples);
        } else {
            self.more = true;
        }
    }

    /// Adds the images of a pattern's `cell`, which `placed` maps into this space.
    pub fn add(&mut self, cell: &Self, placed: Affine) {
        cell.listed.iter().for_each(|samples| self.note(placed * *samples));
        self.more |= cell.more;
    }

    /// How many sizes are listed: what [`Self::same_pixels`] compares.
    pub fn count(&self) -> usize {
        self.listed.len()
    }

    /// Are the same images coarse in the space placed in the document by `a` as in the space placed by
    /// `b`? With images of more sizes than are listed, only a space of the same size and shape (moved,
    /// turned or reflected) surely has the same.
    pub fn same_pixels(&self, a: Affine, b: Affine) -> bool {
        if self.more {
            return same_lengths(a, b);
        }
        self.listed.iter().all(|samples| coarse(a * *samples) == coarse(b * *samples))
    }
}

/// Do `a` and `b` map every line to one of the same length, but for rounding? They do when what
/// takes `b`'s lines to `a`'s only turns or reflects them: its axes are 1 long and square to each
/// other. That compares the short lines of a stretched cell as closely as its long ones. `false`
/// for two that flatten the plane, unless they are the same.
fn same_lengths(a: Affine, b: Affine) -> bool {
    let [a, b] = [a, b].map(|xf| xf.with_translation(Vec2::ZERO));
    let [p, q, r, s, ..] = (a * b.inverse()).as_coeffs();
    a == b || [p * p + q * q - 1.0, p * r + q * s, r * r + s * s - 1.0].iter().all(|v| v.abs() <= 1e-9)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cell placed at another size has the same hard pixels while each of its images stays on its side of
    /// the limit. Images of the patterns painted in it count at the size those draw them.
    #[test]
    fn a_cell_has_the_same_hard_pixels_while_no_image_passes_the_limit() {
        let mut inner = SampleSizes::default();
        inner.note(Affine::scale(0.5));
        let mut cell = SampleSizes::default();
        cell.note(Affine::scale(1.0));
        cell.add(&inner, Affine::scale(8.0));
        // Samples of 1 and of 4 in the cell: the first passes the limit at scale 2, the second at 0.5.
        for (a, b, same) in [(1.0, 1.9, true), (1.9, 2.0, false), (0.5, 1.0, true), (0.4, 0.5, false), (2.0, 50.0, true)] {
            assert_eq!(cell.same_pixels(Affine::scale(a), Affine::scale(b)), same, "{a} and {b}");
        }
        assert!(SampleSizes::default().same_pixels(Affine::scale(0.1), Affine::scale(90.0)), "a cell without images");
    }

    /// With images of more sizes than are listed, only a cell that is moved, turned or reflected is known to
    /// have the same hard pixels.
    #[test]
    fn past_the_sizes_listed_only_a_cell_of_the_same_size_has_the_same_hard_pixels() {
        let mut cell = SampleSizes::default();
        for i in 0..=MAX_SIZES {
            cell.note(Affine::scale(3.0 + i as f64));
        }
        assert_eq!(cell.count(), MAX_SIZES);
        assert!(!cell.same_pixels(Affine::IDENTITY, Affine::scale(1.5)));
        assert!(cell.same_pixels(Affine::IDENTITY, Affine::translate((9.0, 4.0)) * Affine::FLIP_Y * craft_geom::rotate_deg(30.0)));
    }
}
