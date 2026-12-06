//! Where a design lies on the media: scale, mirror, rotation, position and copies.

use std::ops::RangeInclusive;

use kurbo::{Affine, Point, Rect, Vec2};

use crate::{Error, MM_PER_PT};

/// The scales taken (1 is the art's own size).
pub const SCALE: RangeInclusive<f64> = 0.01..=100.0;
/// The rotations taken, degrees.
pub const ROTATION_DEG: RangeInclusive<f64> = -360.0..=360.0;
/// The positions taken on each axis, mm.
pub const POSITION_MM: RangeInclusive<f64> = -100_000.0..=100_000.0;
/// The copies taken.
pub const COPIES: RangeInclusive<u32> = 1..=1000;
/// The gaps taken between copies, mm.
pub const SPACING_MM: RangeInclusive<f64> = 0.0..=10_000.0;

/// The point of the laid-out design that [`Layout::position_mm`] places.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Origin {
    /// The top-left corner of its box.
    #[default]
    Corner,
    /// The center of its box.
    Center,
}

impl Origin {
    pub const ALL: [Self; 2] = [Self::Corner, Self::Center];

    /// The `origin` param value.
    pub fn id(self) -> &'static str {
        match self {
            Self::Corner => "corner",
            Self::Center => "center",
        }
    }

    /// The origin with id `s`, exactly.
    pub fn from_id(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|o| o.id() == s)
    }
}

/// How a design is placed on the media. The design is scaled, mirrored and turned about the center
/// of its box; then the [`Origin`] of the result's box is moved to `position_mm`. Copies follow the
/// first in rows of `columns`, each a box width plus `spacing_mm` right of the one before, and each
/// row a box height plus `spacing_mm` below the one before.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub origin: Origin,
    /// Where the origin lies on the media, mm `(x right, y down)` ([`POSITION_MM`] on each axis).
    pub position_mm: (f64, f64),
    /// 1 is the art's own size ([`SCALE`]).
    pub scale: f64,
    /// Degrees, clockwise on the media ([`ROTATION_DEG`]).
    pub rotation_deg: f64,
    /// Flip left to right.
    pub mirror_horizontal: bool,
    /// Flip top to bottom.
    pub mirror_vertical: bool,
    /// How many times the design is cut ([`COPIES`]).
    pub copies: u32,
    /// Copies in a row; 0 puts every copy in one row ([`COPIES`] otherwise).
    pub columns: u32,
    /// Gap between copies, mm ([`SPACING_MM`]).
    pub spacing_mm: f64,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            origin: Origin::Corner,
            position_mm: (0.0, 0.0),
            scale: 1.0,
            rotation_deg: 0.0,
            mirror_horizontal: false,
            mirror_vertical: false,
            copies: 1,
            columns: 0,
            spacing_mm: 5.0,
        }
    }
}

/// A design laid out on the media.
pub(crate) struct Placed {
    /// Every copy's paths, media mm: the first copy's, then the next copy's.
    pub paths: Vec<craft_plotter::Path>,
    /// Media mm to document points, for the first copy.
    pub to_document: Affine,
}

impl Layout {
    /// An error naming the first setting outside the values it takes.
    pub fn check(&self) -> Result<(), Error> {
        let invalid = |m: &str| Err(Error::Invalid(m.to_string()));
        if !SCALE.contains(&self.scale) {
            return invalid("the scale must be from 0.01 to 100");
        }
        if !ROTATION_DEG.contains(&self.rotation_deg) {
            return invalid("the rotation must be from -360 to 360 degrees");
        }
        if !POSITION_MM.contains(&self.position_mm.0) || !POSITION_MM.contains(&self.position_mm.1) {
            return invalid("the position must be from -100,000 to 100,000 mm on each axis");
        }
        if !COPIES.contains(&self.copies) {
            return invalid("copies must be from 1 to 1,000");
        }
        if self.columns != 0 && !COPIES.contains(&self.columns) {
            return invalid("columns must be from 1 to 1,000");
        }
        if !SPACING_MM.contains(&self.spacing_mm) {
            return invalid("the spacing must be from 0 to 10,000 mm");
        }
        Ok(())
    }

    /// Document points to mm, scaled, mirrored and turned about `center`, which goes to (0, 0).
    fn turn(&self, center: Point) -> Affine {
        let flip = |on: bool| if on { -1.0 } else { 1.0 };
        Affine::rotate(self.rotation_deg.to_radians())
            * Affine::scale_non_uniform(flip(self.mirror_horizontal) * self.scale, flip(self.mirror_vertical) * self.scale)
            * Affine::scale(MM_PER_PT)
            * Affine::translate(-center.to_vec2())
    }

    /// `paths` (document points) laid out on the media. [`Error::TooManyPoints`] when the copies
    /// hold more than craft-plotter's point limit.
    pub(crate) fn place(&self, paths: &[Vec<Point>]) -> Result<Placed, Error> {
        let points: usize = paths.iter().map(Vec::len).sum();
        if points.saturating_mul(self.copies as usize) > craft_plotter::MAX_POINTS {
            return Err(Error::TooManyPoints);
        }
        let all = paths.iter().flatten();
        let Some(bounds) = all.clone().next().map(|&p| all.fold(Rect::from_points(p, p), |r, &q| r.union_pt(q))) else {
            return Err(Error::NothingToCut);
        };
        // The box of the turned design, from its points: the corners of its box would give a box
        // too large for a turned curve.
        let first = self.turn(bounds.center());
        let laid: Vec<Point> = paths.iter().flatten().map(|&p| first * p).collect();
        let Some(&start) = laid.first() else { return Err(Error::NothingToCut) };
        let tight = laid.iter().fold(Rect::from_points(start, start), |r, &q| r.union_pt(q));
        let anchor = match self.origin {
            Origin::Corner => tight.origin(),
            Origin::Center => tight.center(),
        };
        let to_media = Affine::translate(Vec2::new(self.position_mm.0, self.position_mm.1) - anchor.to_vec2()) * first;
        let (w, h) = (tight.width() + self.spacing_mm, tight.height() + self.spacing_mm);
        let columns = if self.columns == 0 { self.copies } else { self.columns.min(self.copies) }.max(1);
        let mut out = Vec::with_capacity(paths.len().saturating_mul(self.copies as usize));
        for k in 0..self.copies {
            let step = Affine::translate((f64::from(k % columns) * w, f64::from(k / columns) * h)) * to_media;
            out.extend(paths.iter().map(|path| path.iter().map(|&p| step * p).map(|q| (q.x, q.y)).collect::<craft_plotter::Path>()));
        }
        Ok(Placed { paths: out, to_document: to_media.inverse() })
    }
}
