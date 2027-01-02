//! The size that art is shown at, which shapes some of what it opens as: how the lines that a matrix
//! stretches are drawn ([`super::stretched`]), and which images are drawn with hard pixels
//! ([`vectorcraft_doc::coarse_images`]). The cell of a tiling pattern and the art of a soft mask are read
//! again for a use at another size where they would open otherwise ([`ArtSize::fits`]).

use craft::pdf::interpret::RasterImage;
use vectorcraft_doc::coarse_images::{SampleSizes, coarse};
use vectorcraft_doc::stroke_geometry::stretched::shown_scale;

use super::Affine;
use super::state::Builder;
use crate::import_image::{interpolates, mask_sampling};

/// The size that the art read now is shown at, and what of the art read so far depends on it.
#[derive(Clone, Debug)]
pub(super) struct ArtSize {
    /// How many times larger than drawn the art is shown: more than 1 in the cell of a tiling pattern that is
    /// placed enlarged.
    pub(super) enlarged: f64,
    /// Whether the art depends on [`enlarged`](Self::enlarged).
    pub(super) sized: bool,
    /// The space the art is drawn in → the document: the placement of a tiling pattern (and of those around
    /// it) while its cell is read, else the identity.
    cell: Affine,
    /// The images in the art whose size tells whether their pixels are hard.
    pub(super) samples: SampleSizes,
}

impl Default for ArtSize {
    /// The size of a page's art.
    fn default() -> Self {
        Self { enlarged: 1.0, sized: false, cell: Affine::IDENTITY, samples: SampleSizes::default() }
    }
}

impl ArtSize {
    /// This size, with no art read at it yet.
    pub(super) fn unread(&self) -> Self {
        Self { enlarged: self.enlarged, cell: self.cell, ..Self::default() }
    }

    /// The size of the cell of a pattern that `placed` places in art of this size, with none of it read yet.
    pub(super) fn of_cell(&self, placed: Affine) -> Self {
        Self { enlarged: shown_scale(self.enlarged, placed), cell: self.cell * placed, ..Self::default() }
    }

    /// Does the art read at this size open the same at the size `other`? `false` also when that is not told
    /// ([`SampleSizes::same_pixels`]).
    pub(super) fn fits(&self, other: &Self) -> bool {
        self.same_lines(other) && self.samples.same_pixels(self.cell, other.cell)
    }

    /// Are the lines of the art read at this size drawn the same at the size `other`?
    pub(super) fn same_lines(&self, other: &Self) -> bool {
        !self.sized || self.enlarged == other.enlarged
    }

    /// How far this size is from the size `other`: 0 for art shown in the same area, and the same for one shown
    /// twice as large as for one shown half as large.
    pub(super) fn apart(&self, other: &Self) -> f64 {
        (self.cell.determinant() / other.cell.determinant()).abs().ln().abs()
    }

    /// Adds what depends on its size in art read at the size `part`, which `placed` places in this art.
    pub(super) fn add(&mut self, part: &Self, placed: Affine) {
        self.sized |= part.sized;
        self.samples.add(&part.samples, placed);
    }
}

/// Where an image is drawn and how.
#[derive(Clone, Copy)]
pub(super) struct Placed {
    /// The image's pixels → the space of the art.
    pub(super) xf: Affine,
    /// Whether it is drawn with hard pixels ([`vectorcraft_doc::NodeExtras::pixelated`]).
    pub(super) hard: bool,
}

impl Builder<'_> {
    /// Ends the reading of art on its own, which `placed` places in the art of the size `around`, and returns
    /// the size it was read at. `None`: it was not read.
    pub(super) fn leave_size(&mut self, around: Option<ArtSize>, placed: Affine) -> ArtSize {
        let Some(around) = around else { return self.art_size.unread() };
        let read = std::mem::replace(&mut self.art_size, around);
        self.art_size.add(&read, placed);
        read
    }

    /// Is an image drawn with hard pixels, whose samples `samples` maps into the space of the art read now? It
    /// is when they are [`coarse`] and the file doesn't ask to smooth it (`interpolate`, see
    /// [`interpolates`]). In a PDF/A file that this app wrote no image can ask, so none is.
    pub(super) fn hard_pixels(&mut self, interpolate: bool, samples: Affine) -> bool {
        if interpolate || self.pdf_a_here {
            return false;
        }
        self.art_size.samples.note(samples);
        coarse(self.art_size.cell * samples)
    }

    /// [`Self::hard_pixels`] of the image `r`, whose pixels `transform` maps into the space of the art.
    pub(super) fn raster_is_hard(&mut self, r: &RasterImage<'_>, transform: Affine) -> bool {
        self.hard_pixels(interpolates(r.stream().dict()), transform)
    }

    /// [`Self::hard_pixels`] of the mask of the image `r` (`transform`), by its own samples and its own
    /// `Interpolate`. A mask that the image's own samples give is as the image.
    pub(super) fn mask_is_hard(&mut self, r: &RasterImage<'_>, transform: Affine) -> bool {
        let Some((interpolate, (w, h))) = mask_sampling(r.stream()) else { return self.raster_is_hard(r, transform) };
        let grid = Affine::scale_non_uniform(f64::from(r.width()) / f64::from(w), f64::from(r.height()) / f64::from(h));
        self.hard_pixels(interpolate, transform * grid)
    }
}
