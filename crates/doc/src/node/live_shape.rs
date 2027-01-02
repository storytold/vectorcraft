use craft_geom::shapes::EllipseMode;
use craft_geom::{Anchor, AnchorKind, SubPath, Vec2};

use super::{Affine, CornerKind, Deserialize, PathData, Point, Rect, Serialize, cut_corners, flattens, keeps_gradient_fit, shapes};

/// Live shape parameters (Illustrator's "Live Shapes"). The node's path is regenerated from these
/// while the shape stays live; editing anchors directly converts it to a plain path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "lowercase")]
pub enum LiveShape {
    Rectangle {
        /// Untransformed width/height. Transforms fold their scale into these (see
        /// [`LiveShape::transform`]), so they are document lengths unless `xf` shears.
        w: f64,
        h: f64,
        /// Corner radii: top-left, top-right, bottom-right, bottom-left. In the same units as
        /// `w`/`h`: for a shear, absolute radii scale by the mean scale of `xf`.
        radii: [f64; 4],
        /// Corner kinds, in the same order (Live Corners' corner types).
        #[serde(default, skip_serializing_if = "all_round")]
        kinds: [CornerKind; 4],
        /// When true, `radii` are fractions in 0..1 of each corner's largest possible radius.
        #[serde(default, skip_serializing_if = "is_false")]
        radii_relative: bool,
        /// Maps the untransformed shape (origin at its top-left) into the document. A rotation
        /// or reflection plus a move, unless a shear (or a file saved before transforms folded
        /// their scale into `w`/`h`) put more in it. Sheared rectangles cut their corners on
        /// their outline in the document.
        xf: Affine,
    },
    Ellipse {
        w: f64,
        h: f64,
        /// Pie start/end angles in degrees (0/360 = full ellipse).
        pie: (f64, f64),
        xf: Affine,
        /// Anchors on the outline, 2–1000 ([`ellipse_arc_with_anchors`]); a file's count is
        /// clamped when read. A file without one has an ellipse of 4, and 4 isn't written.
        #[serde(default = "four_anchors", skip_serializing_if = "is_four", deserialize_with = "de_anchors")]
        anchors: u32,
    },
    Polygon {
        radius: f64,
        /// 3–1000, as [`LiveShape::set_sides`] gives it; a file's count is clamped when read.
        #[serde(deserialize_with = "de_sides")]
        sides: u32,
        xf: Affine,
        /// Corner radii in document units, by vertex from the first one clockwise (none: sharp).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        radii: Vec<f64>,
        /// Corner kinds, in the same order (none: round).
        #[serde(default, skip_serializing_if = "all_round")]
        kinds: Vec<CornerKind>,
        #[serde(default, skip_serializing_if = "is_false")]
        radii_relative: bool,
    },
    /// A star drawn with the Star tool or `shape.star`: its point count and radii stay editable.
    Star {
        /// Outer radius: centre to each tip.
        r1: f64,
        /// Inner radius: centre to each point between two tips.
        r2: f64,
        /// 2–1000, as [`LiveShape::set_points`] gives it; a file's count is clamped when read.
        #[serde(deserialize_with = "de_points")]
        points: u32,
        /// Maps the star (centred on the origin, first tip straight up) into the document.
        xf: Affine,
        /// Corner radii in document units, by vertex from the first tip clockwise, tips and inner
        /// points alternating (none: sharp).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        radii: Vec<f64>,
        /// Corner kinds, in the same order (none: round).
        #[serde(default, skip_serializing_if = "all_round")]
        kinds: Vec<CornerKind>,
        #[serde(default, skip_serializing_if = "is_false")]
        radii_relative: bool,
    },
    Line {
        a: Point,
        b: Point,
    },
    /// Any other path whose corners Live Corners cut (a pen path, a star saved as a path): it keeps its uncut
    /// outline so the corners stay editable. Without a cut corner it is a plain path again.
    Path {
        /// The path with its corners uncut, in the document.
        base: PathData,
        /// Corner radii in document units, by anchor index of `base` (counting every subpath's
        /// anchors in order; missing: sharp).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        radii: Vec<f64>,
        /// Corner kinds, in the same order (missing: round).
        #[serde(default, skip_serializing_if = "all_round")]
        kinds: Vec<CornerKind>,
        #[serde(default, skip_serializing_if = "is_false")]
        radii_relative: bool,
    },
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl LiveShape {
    pub fn radii_relative(&self) -> bool {
        match self {
            LiveShape::Rectangle { radii_relative, .. }
            | LiveShape::Polygon { radii_relative, .. }
            | LiveShape::Star { radii_relative, .. }
            | LiveShape::Path { radii_relative, .. } => *radii_relative,
            LiveShape::Ellipse { .. } | LiveShape::Line { .. } => false,
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            LiveShape::Rectangle { radii, .. } if radii.iter().any(|r| *r > 0.0) => "Rounded Rectangle",
            LiveShape::Rectangle { .. } => "Rectangle",
            LiveShape::Ellipse { .. } => "Ellipse",
            LiveShape::Polygon { .. } => "Polygon",
            LiveShape::Star { .. } => "Star",
            LiveShape::Line { .. } => "Line",
            LiveShape::Path { .. } => "Path",
        }
    }
    /// Regenerate the path.
    pub fn to_path(&self) -> PathData {
        match self {
            LiveShape::Rectangle { w, h, radii, kinds, radii_relative, xf } => {
                if let Some((base, scale)) = self.sheared_rectangle_outline() {
                    let stored = radii.map(|r| if *radii_relative { r } else { r * scale });
                    let resolved = crate::corners::resolve_stored_radii(&base, &stored, *radii_relative);
                    return cut_corners(&base, &resolved, kinds).0;
                }
                let base = shapes::rectangle(Rect::new(0.0, 0.0, *w, *h));
                let resolved = crate::corners::resolve_stored_radii(&base, radii, *radii_relative);
                let radii = std::array::from_fn(|i| resolved.get(i).copied().unwrap_or(0.0));
                shapes::rectangle_with_corners(Rect::new(0.0, 0.0, *w, *h), radii, *kinds).transformed(*xf)
            }
            LiveShape::Ellipse { w, h, pie, xf, anchors } => {
                ellipse_arc_with_anchors(Rect::new(0.0, 0.0, *w, *h), pie.0, pie.1, EllipseMode::Slice, *anchors).transformed(*xf)
            }
            LiveShape::Polygon { radii, kinds, radii_relative, .. } | LiveShape::Star { radii, kinds, radii_relative, .. } => {
                let outline = self.polygon_outline();
                let radii = crate::corners::resolve_stored_radii(&outline, radii, *radii_relative);
                cut_corners(&outline, &radii, kinds).0
            }
            LiveShape::Line { a, b } => shapes::line(*a, *b),
            LiveShape::Path { base, radii, kinds, radii_relative } => {
                let radii = crate::corners::resolve_stored_radii(base, radii, *radii_relative);
                cut_corners(base, &radii, kinds).0
            }
        }
    }
    /// A polygon's or star's outline with its corners uncut, in the document (empty for other
    /// shapes).
    pub fn polygon_outline(&self) -> PathData {
        match self {
            LiveShape::Polygon { radius, sides, xf, .. } => shapes::polygon(Point::ZERO, *radius, *sides, 0.0).transformed(*xf),
            LiveShape::Star { r1, r2, points, xf, .. } => shapes::star(Point::ZERO, *r1, *r2, *points, 0.0).transformed(*xf),
            _ => PathData::default(),
        }
    }
    /// Give a polygon `n` sides (3–1000). Its corners keep the radius and kind they shared; else
    /// the corners past the old last one are sharp.
    pub fn set_sides(&mut self, n: u64) {
        let LiveShape::Polygon { sides, radii, kinds, .. } = self else { return };
        let old = *sides as usize;
        *sides = n.clamp(3, 1000) as u32;
        spread(radii, old, *sides as usize);
        spread(kinds, old, *sides as usize);
    }
    /// A star's point count. None for other shapes.
    pub fn star_points(&self) -> Option<u32> {
        let LiveShape::Star { points, .. } = self else { return None };
        Some(*points)
    }
    /// Give a star `n` points (2–1000). Its corners keep the radius and kind they shared; else the
    /// corners past the old last one are sharp.
    pub fn set_points(&mut self, n: u64) {
        let LiveShape::Star { points, radii, kinds, .. } = self else { return };
        let old = 2 * *points as usize;
        *points = n.clamp(2, 1000) as u32;
        spread(radii, old, 2 * *points as usize);
        spread(kinds, old, 2 * *points as usize);
    }
    /// A star's ratio: its inner radius over its outer radius (0 when the outer radius is 0). None
    /// for other shapes.
    pub fn star_ratio(&self) -> Option<f64> {
        let LiveShape::Star { r1, r2, .. } = self else { return None };
        Some(if *r1 > 0.0 { *r2 / *r1 } else { 0.0 })
    }
    /// Give a star the ratio `ratio` (0 to 1, see [`LiveShape::star_ratio`]), keeping its outer
    /// radius. Nothing changes for other shapes or a ratio outside 0 to 1.
    pub fn set_star_ratio(&mut self, ratio: f64) {
        let LiveShape::Star { r1, r2, .. } = self else { return };
        if ratio.is_finite() && (0.0..=1.0).contains(&ratio) {
            *r2 = *r1 * ratio;
        }
    }
    /// A polygon's radius in the document, centre to vertex: its own radius by the mean scale of
    /// `xf` (exact while its sides are equal). None for other shapes.
    pub fn polygon_radius(&self) -> Option<f64> {
        let LiveShape::Polygon { radius, xf, .. } = self else { return None };
        Some(radius * xf.determinant().abs().sqrt())
    }
    /// A polygon's angle: the counterclockwise degrees in [0, 360) its first vertex is turned by
    /// from straight up (the Rotate field's sense). None for other shapes.
    pub fn polygon_angle(&self) -> Option<f64> {
        let LiveShape::Polygon { .. } = self else { return None };
        self.shape_angle()
    }
    /// A rectangle's, ellipse's or polygon's angle (Rectangle, Ellipse and Polygon Angle): the
    /// counterclockwise degrees in [0, 360) it is turned by (the Rotate field's sense). A rectangle or
    /// ellipse drawn level reads 0°, as does a polygon drawn with its first vertex straight up. None for
    /// other shapes.
    pub fn shape_angle(&self) -> Option<f64> {
        let (LiveShape::Rectangle { .. } | LiveShape::Ellipse { .. } | LiveShape::Polygon { .. } | LiveShape::Star { .. }) = self else {
            return None;
        };
        // No −0° or 360° from rounding: a shape drawn level reads 0°.
        let a = (-self.angle_deg()).rem_euclid(360.0);
        Some(if a > 360.0 - 1e-9 { 0.0 } else { a + 0.0 })
    }
    /// Turn a rectangle, ellipse or polygon about its center to `angle` (degrees, as
    /// [`LiveShape::shape_angle`]), keeping its size, corners and pie. Nothing changes for other
    /// shapes or an angle that isn't finite.
    pub fn set_shape_angle(&mut self, angle: f64) {
        let Some(now) = self.shape_angle() else { return };
        if !angle.is_finite() {
            return;
        }
        // Brought into [0, 360) first: `now - angle` loses `now` for a very large angle.
        let angle = angle.rem_euclid(360.0);
        let Some(center) = self.center() else { return };
        if let LiveShape::Rectangle { xf, .. } | LiveShape::Ellipse { xf, .. } | LiveShape::Polygon { xf, .. } | LiveShape::Star { xf, .. } = self {
            *xf = Affine::rotate_about((now - angle).to_radians(), center) * *xf;
        }
    }
    /// The center a rectangle, ellipse, polygon or star was drawn about, in the document: the
    /// middle of a rectangle or ellipse (a pie's whole ellipse), and the point a polygon or star
    /// was drawn about, which its vertices or tips are all as far from unless it was scaled
    /// unevenly or sheared. Turning the shape about it leaves it in place. None for lines and
    /// paths.
    pub fn center(&self) -> Option<Point> {
        match self {
            LiveShape::Rectangle { w, h, xf, .. } | LiveShape::Ellipse { w, h, xf, .. } => Some(*xf * Point::new(*w / 2.0, *h / 2.0)),
            LiveShape::Polygon { xf, .. } | LiveShape::Star { xf, .. } => Some(*xf * Point::ZERO),
            LiveShape::Line { .. } | LiveShape::Path { .. } => None,
        }
    }
    /// Whether a polygon's sides are all as long: `xf` scales it evenly and doesn't shear it. True
    /// for other shapes.
    pub fn polygon_sides_equal(&self) -> bool {
        let LiveShape::Polygon { xf, .. } = self else { return true };
        let [a, b, c, d, _, _] = xf.as_coeffs();
        let (sx, sy) = (a.hypot(b), c.hypot(d));
        (sx - sy).abs() <= 1e-9 * sx.max(sy) && (a * c + b * d).abs() <= 1e-9 * sx * sy
    }
    /// Give a polygon the document radius `r` (centre to vertex, see [`LiveShape::polygon_radius`]).
    pub fn set_polygon_radius(&mut self, r: f64) {
        let LiveShape::Polygon { radius, xf, .. } = self else { return };
        let k = xf.determinant().abs().sqrt();
        if k > 1e-12 && r.is_finite() {
            *radius = r.max(0.0) / k;
        }
    }
    /// The document radius that makes a polygon's sides `side` long (with its sides equal).
    pub fn polygon_radius_for_side(&self, side: f64) -> Option<f64> {
        let LiveShape::Polygon { sides, .. } = self else { return None };
        Some(side / (2.0 * (std::f64::consts::PI / f64::from((*sides).max(3))).sin()))
    }
    /// Turn a polygon about its centre to `angle` (degrees, as [`LiveShape::polygon_angle`]).
    pub fn set_polygon_angle(&mut self, angle: f64) {
        if let LiveShape::Polygon { .. } = self {
            self.set_shape_angle(angle);
        }
    }
    /// A line's length in the document, from its first end to its second. None for other shapes.
    pub fn line_length(&self) -> Option<f64> {
        let LiveShape::Line { a, b } = self else { return None };
        Some((*b - *a).hypot())
    }
    /// A line's angle: the counterclockwise degrees in [0, 360) from the page's horizontal to the
    /// direction from its first end to its second (the Rotate field's sense). 0 for a line whose
    /// ends meet. None for other shapes.
    pub fn line_angle(&self) -> Option<f64> {
        let LiveShape::Line { a, b } = self else { return None };
        if a == b {
            return Some(0.0);
        }
        // No −0° or 360° from rounding: a line drawn left to right reads 0°.
        let a = (-self.angle_deg()).rem_euclid(360.0);
        Some(if a > 360.0 - 1e-9 { 0.0 } else { a + 0.0 })
    }
    /// Make a line `len` long (0 or more), keeping its first end in place and its direction, or
    /// pointing it to the right when its ends meet.
    pub fn set_line_length(&mut self, len: f64) {
        let LiveShape::Line { a, b } = self else { return };
        if !len.is_finite() || len < 0.0 {
            return;
        }
        let now = (*b - *a).hypot();
        *b = if now > 0.0 { *a + (*b - *a) * (len / now) } else { Point::new(a.x + len, a.y) };
    }
    /// Turn a line about its midpoint to `angle` (degrees, as [`LiveShape::line_angle`]). A line
    /// whose ends meet stays as it is.
    pub fn set_line_angle(&mut self, angle: f64) {
        let LiveShape::Line { a, b } = self else { return };
        let half = (*b - *a).hypot() / 2.0;
        if !angle.is_finite() || half <= 0.0 {
            return;
        }
        let mid = a.midpoint(*b);
        let t = angle.to_radians();
        // The page's y axis points down, so a counterclockwise angle goes up the page.
        let (dx, dy) = (half * t.cos(), -half * t.sin());
        *a = Point::new(mid.x - dx, mid.y - dy);
        *b = Point::new(mid.x + dx, mid.y + dy);
    }
    /// Make a polygon's sides equal (Make Sides Equal): drop the uneven scale and the shear from
    /// `xf`, keeping its centre, angle, reflection and [`LiveShape::polygon_radius`].
    pub fn make_sides_equal(&mut self) {
        let Some(r) = self.polygon_radius() else { return };
        let LiveShape::Polygon { radius, xf, .. } = self else { return };
        let [a, b, _, _, e, f] = xf.as_coeffs();
        let flip = if xf.determinant() < 0.0 { Affine::FLIP_Y } else { Affine::IDENTITY };
        *xf = Affine::translate((e, f)) * Affine::rotate(b.atan2(a)) * flip;
        *radius = r;
    }
    /// Whether the shape has a corner radius that cuts its outline.
    pub fn cuts_corners(&self) -> bool {
        let radii: &[f64] = match self {
            LiveShape::Rectangle { radii, .. } => radii,
            LiveShape::Polygon { radii, .. } | LiveShape::Star { radii, .. } | LiveShape::Path { radii, .. } => radii,
            LiveShape::Ellipse { .. } | LiveShape::Line { .. } => &[],
        };
        radii.iter().any(|r| *r > 0.0)
    }
    /// Whether the path of this shape, stretched by `a` as a whole, has corners that the shape cannot
    /// have, which are not circular: `a` scales unevenly or shears, or the shape is a rectangle whose
    /// `xf` still has an uneven scale ([`LiveShape::fold_scale`]). A move leaves the shape and its path
    /// alike.
    pub fn stretches_corners(&self, a: Affine) -> bool {
        let uneven = |xf: Affine| keeps_right_angles(xf) && !crate::text::is_similarity(xf);
        self.cuts_corners() && !moves_only(a) && (!crate::text::is_similarity(a) || matches!(self, LiveShape::Rectangle { xf, .. } if uneven(*xf)))
    }
    /// Apply `a` to the shape. True when the shape is no longer `a` applied to the old path, so
    /// the caller must regenerate the path with [`LiveShape::to_path`].
    ///
    /// A rectangle keeps round corners whatever its proportions: when `a` scales it along its own
    /// sides (any rotation or reflection, no shear), the scale goes into `w`/`h` and `xf` keeps
    /// only the rotation, reflection and position. The radii scale by the mean scale (the square
    /// root of the determinant), which [`LiveShape::keep_corners`] undoes for Scale Corners off.
    /// A shear goes into `xf`, as do moves (so files saved with a scale in `xf` keep their exact
    /// geometry until they're next transformed). A sheared rectangle cuts its corners on its
    /// document-space outline ([`LiveShape::sheared_rectangle_outline`]), so they stay circular.
    /// A polygon's or a path's corner radii are document lengths:
    /// they scale by the mean scale and the corners are cut again, circular whatever `a` does.
    pub fn transform(&mut self, a: Affine) -> bool {
        match self {
            LiveShape::Rectangle { xf, radii, .. } => {
                let was_sheared = !keeps_right_angles(*xf);
                *xf = a * *xf;
                if moves_only(a) {
                    return false;
                }
                let cut = radii.iter().any(|r| *r > 0.0);
                if self.fold_scale() {
                    return true;
                }
                cut && (was_sheared || self.sheared_rectangle_outline().is_some())
            }
            LiveShape::Ellipse { xf, .. } => {
                *xf = a * *xf;
                false
            }
            LiveShape::Polygon { xf, radii, radii_relative, .. } | LiveShape::Star { xf, radii, radii_relative, .. } => {
                *xf = a * *xf;
                scale_radii(radii, a, *radii_relative)
            }
            LiveShape::Path { base, radii, radii_relative, .. } => {
                base.transform(a);
                scale_radii(radii, a, *radii_relative)
            }
            LiveShape::Line { a: p, b } => {
                *p = a * *p;
                *b = a * *b;
                false
            }
        }
    }
    /// Move the scale of a rectangle's `xf` into `w`/`h` (and its radii, by the mean scale), so
    /// `xf` keeps only a rotation or reflection plus a move and the corners are circular in the
    /// document. False (and nothing changes) when there is no scale to move, when `xf` shears or
    /// isn't finite, and for other shapes. Files saved before transforms did this (#291) carry an
    /// uneven scale in `xf`: their corners are elliptical until this runs.
    pub fn fold_scale(&mut self) -> bool {
        let LiveShape::Rectangle { w, h, radii, radii_relative, xf, .. } = self else { return false };
        let [m0, m1, m2, m3, m4, m5] = xf.as_coeffs();
        let (sx, sy) = (m0.hypot(m1), m2.hypot(m3));
        let finite = xf.as_coeffs().iter().all(|c| c.is_finite()) && w.is_finite() && h.is_finite();
        let unscaled = (sx - 1.0).abs() < 1e-12 && (sy - 1.0).abs() < 1e-12;
        if !keeps_right_angles(*xf) || !finite || unscaled {
            return false;
        }
        let k = (sx * sy).sqrt();
        if !*radii_relative {
            radii.iter_mut().for_each(|r| *r *= k);
        }
        *w *= sx;
        *h *= sy;
        *xf = Affine::new([m0 / sx, m1 / sx, m2 / sy, m3 / sy, m4, m5]);
        true
    }
    /// This shape with [`LiveShape::fold_scale`] applied: an unsheared rectangle's size and
    /// absolute radii in document units.
    pub fn folded(&self) -> Self {
        let mut s = self.clone();
        s.fold_scale();
        s
    }
    /// The uncut document-space outline of a sheared rectangle and the mean scale of `xf`
    /// (the square root of its absolute determinant). Absolute radii use this scale;
    /// relative radii stay fractions. None for other shapes, unsheared rectangles or
    /// nonfinite or flattened transforms.
    pub fn sheared_rectangle_outline(&self) -> Option<(PathData, f64)> {
        let LiveShape::Rectangle { w, h, xf, .. } = self else { return None };
        let k = xf.determinant().abs().sqrt();
        let finite = xf.as_coeffs().iter().all(|c| c.is_finite()) && w.is_finite() && h.is_finite();
        if keeps_right_angles(*xf) || !finite || !k.is_finite() || k <= 1e-12 {
            return None;
        }
        let base = shapes::rectangle(Rect::new(0.0, 0.0, *w, *h)).transformed(*xf);
        Some((base, k))
    }
    /// Divide live corner radii by `k`, the mean scale of a transform just applied, so the corners
    /// keep their size (Scale Corners off). False when nothing changed.
    pub fn keep_corners(&mut self, k: f64) -> bool {
        let relative = self.radii_relative();
        let radii: &mut [f64] = match self {
            LiveShape::Rectangle { radii, .. } => radii,
            LiveShape::Polygon { radii, .. } | LiveShape::Star { radii, .. } | LiveShape::Path { radii, .. } => radii,
            LiveShape::Ellipse { .. } | LiveShape::Line { .. } => return false,
        };
        if relative || !radii.iter().any(|r| *r > 0.0) || k <= 1e-12 {
            return false;
        }
        radii.iter_mut().for_each(|r| *r /= k);
        true
    }
    /// Rotation angle of the live shape in degrees, clockwise on the page (y points down).
    pub fn angle_deg(&self) -> f64 {
        match self {
            LiveShape::Rectangle { xf, .. } | LiveShape::Ellipse { xf, .. } | LiveShape::Polygon { xf, .. } | LiveShape::Star { xf, .. } => {
                let c = xf.as_coeffs();
                c[1].atan2(c[0]).to_degrees()
            }
            LiveShape::Line { a, b } => (b.y - a.y).atan2(b.x - a.x).to_degrees(),
            LiveShape::Path { .. } => 0.0,
        }
    }
}

fn all_round(kinds: &[CornerKind]) -> bool {
    kinds.iter().all(|k| *k == CornerKind::Round)
}

/// A polygon's side count read from a file, clamped as the commands clamp it: the outline and its
/// corner lists hold one entry per side, so a huge count would allocate gigabytes.
fn de_sides<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    u32::deserialize(d).map(|n| n.clamp(3, 1000))
}

/// A star's point count read from a file, clamped as the commands clamp it (see [`de_sides`]).
fn de_points<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    u32::deserialize(d).map(|n| n.clamp(2, 1000))
}

/// An ellipse's anchor count read from a file, clamped as `shape.ellipse` bounds it (see [`de_sides`]).
fn de_anchors<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    u32::deserialize(d).map(|n| n.clamp(2, 1000))
}

fn four_anchors() -> u32 {
    4
}

fn is_four(n: &u32) -> bool {
    *n == 4
}

/// The arc of the ellipse in `r` from `start` to `end` (degrees counterclockwise from the right),
/// cut as `mode` says, with `n` anchors (2–1000; others are clamped). 4 draws what
/// [`shapes::ellipse_arc`] draws: an anchor at each end of the arc and one between for every
/// quarter turn it passes. Another count on a whole ellipse draws [`shapes::ellipse_with_anchors`];
/// on an arc it puts `n` anchors on the arc, evenly by angle from one end to the other. An arc too
/// wide for 2 or 3 anchors has one more, so that no curve turns more than one between anchors of
/// the whole ellipse does. A slice's center anchor comes on top of the count, as does the second
/// end of an open arc that runs all the way around. A non-finite angle draws the whole ellipse.
pub fn ellipse_arc_with_anchors(r: Rect, start: f64, end: f64, mode: EllipseMode, n: u32) -> PathData {
    let n = n.clamp(2, 1000);
    if n == 4 {
        return shapes::ellipse_arc(r, start, end, mode);
    }
    if mode == EllipseMode::Whole || !(start.is_finite() && end.is_finite()) {
        return shapes::ellipse_with_anchors(r, n);
    }
    // Within one turn, so that the difference of two large angles neither overflows nor loses the
    // steps between anchors.
    let (start, end) = (start.rem_euclid(360.0), end.rem_euclid(360.0));
    let raw_span = (end - start).rem_euclid(360.0);
    let full = raw_span < 1e-9 || 360.0 - raw_span < 1e-9;
    if full && mode != EllipseMode::Arc {
        return shapes::ellipse_with_anchors(r, n);
    }
    let (span, pieces) = if full {
        (360.0, n)
    } else {
        // The widest turn one curve takes: a quarter, or the whole ellipse's own for fewer anchors.
        let widest = 360.0 / f64::from(n.min(4));
        (raw_span, (n - 1).max((raw_span / widest - 1e-9).ceil() as u32))
    };
    let r = r.abs();
    let c = r.center();
    let (rx, ry) = (r.width() / 2.0, r.height() / 2.0);
    let step = span / f64::from(pieces);
    let k = 4.0 / 3.0 * (step.to_radians() / 4.0).tan();
    let mut anchors = Vec::with_capacity(pieces as usize + 2);
    if mode == EllipseMode::Slice {
        anchors.push(Anchor::corner(c));
    }
    for i in 0..=pieces {
        // The page's y runs down, so a counterclockwise angle goes up the page.
        let (sin, cos) = (start + step * f64::from(i)).to_radians().sin_cos();
        let p = Point::new(c.x + rx * cos, c.y - ry * sin);
        let d = Vec2::new(-rx * sin, -ry * cos) * k;
        let (first, last) = (i == 0, i == pieces);
        anchors.push(Anchor {
            p,
            h_in: if first { p } else { p - d },
            h_out: if last { p } else { p + d },
            kind: if first || last { AnchorKind::Corner } else { AnchorKind::Smooth },
        });
    }
    if n < 4 {
        let bounds = r.inflate(r.width() * 1e-12, r.height() * 1e-12);
        for i in usize::from(mode == EllipseMode::Slice)..anchors.len() - 1 {
            let (left, right) = anchors.split_at_mut(i + 1);
            fit_arc_handles(&mut left[i], &mut right[0], bounds);
        }
    }
    PathData::single(SubPath::new(anchors, mode != EllipseMode::Arc))
}

/// Shorten tangent handles on wide arcs whose cubic bounds extend past the ellipse.
fn fit_arc_handles(a: &mut Anchor, b: &mut Anchor, bounds: Rect) {
    use craft_geom::kurbo::{CubicBez, ParamCurveExtrema as _};

    let fits = |scale: f64| {
        let c = CubicBez::new(a.p, a.p.lerp(a.h_out, scale), b.p.lerp(b.h_in, scale), b.p);
        bounds.contains_rect(c.bounding_box())
    };
    if fits(1.0) {
        return;
    }
    let (mut inside, mut outside) = (0.0, 1.0);
    for _ in 0..24 {
        let mid = (inside + outside) / 2.0;
        if fits(mid) {
            inside = mid;
        } else {
            outside = mid;
        }
    }
    a.h_out = a.p.lerp(a.h_out, inside);
    b.h_in = b.p.lerp(b.h_in, inside);
}

/// Give a corner list for `old` corners `n` entries: one value all `old` corners shared fills it;
/// otherwise entries past its end are the default (sharp, round) and entries past `n` go. A list
/// shorter than `old` holds the default for its missing corners, so it is shared only when that
/// default is; entries of a longer list past `old` name no corner and go first. An empty list
/// stays empty.
fn spread<T: Copy + PartialEq + Default>(v: &mut Vec<T>, old: usize, n: usize) {
    v.truncate(old);
    if !v.is_empty() && v.len() < old {
        v.resize(old, T::default());
    }
    match v.first().copied() {
        Some(x) if v.iter().all(|y| *y == x) => *v = vec![x; n],
        Some(_) => v.resize(n, T::default()),
        None => {}
    }
}

/// Whether `xf` maps a rectangle's sides to perpendicular sides of nonzero length: a rotation,
/// reflection or scale (even or uneven) plus a move, with no shear.
fn keeps_right_angles(xf: Affine) -> bool {
    let [m0, m1, m2, m3, _, _] = xf.as_coeffs();
    let (sx, sy) = (m0.hypot(m1), m2.hypot(m3));
    sx > 1e-12 && sy > 1e-12 && (m0 * m2 + m1 * m3).abs() <= 1e-9 * sx * sy
}

/// Whether `a` only moves (no rotation, scale, shear or reflection).
pub(super) fn moves_only(a: Affine) -> bool {
    let [a0, a1, a2, a3, _, _] = a.as_coeffs();
    (a0 - 1.0).abs() < 1e-12 && a1.abs() < 1e-12 && a2.abs() < 1e-12 && (a3 - 1.0).abs() < 1e-12
}

/// Scale corner radii in document units by the mean scale of `a`, applied to their path; relative
/// radii stay fractions. True when the path must be cut again: some corner is cut and `a` does
/// more than move it (an uneven scale or a shear would otherwise make the cuts elliptical).
fn scale_radii(radii: &mut [f64], a: Affine, relative: bool) -> bool {
    if moves_only(a) || !radii.iter().any(|r| *r > 0.0) {
        return false;
    }
    if relative {
        return true;
    }
    let k = a.determinant().abs().sqrt();
    radii.iter_mut().for_each(|r| *r *= k);
    true
}

/// Which Repeaters a stretch ([`crate::pattern::is_stretch`]: a scale along two perpendicular axes,
/// the page's or a turned bounding box's, by positive factors, without a turn, skew or reflection)
/// resizes by changing their number of copies. Only a Repeater with Grid geometry and no template
/// can: the stretch then resizes only its boundary ([`crate::RepeatSpec::transform`]). Its cells keep
/// their size and spacing, so more or fewer copies fit. The shapes it repeats and its own strokes and
/// effects keep their size, and Fixed Tile Count fits the steps to the new boundary. A Repeater in the
/// source of another Repeat, or in a graph's art and masks, scales whole.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RepeaterExtent {
    /// None: every Repeater scales whole.
    #[default]
    Whole,
    /// Every one that can, whatever its own choice.
    All,
    /// Each as its own choice says ([`crate::repeater::RepeaterGrid::resize_changes_count`]). One without a choice
    /// follows the value given here, and scales whole when there is none.
    Own(Option<bool>),
}

impl RepeaterExtent {
    /// Whether a stretch changes the number of copies of a Repeater whose own choice is `choice`.
    pub fn changes_count(self, choice: Option<bool>) -> bool {
        match self {
            Self::Whole => false,
            Self::All => true,
            Self::Own(unset) => choice.or(unset).unwrap_or(false),
        }
    }
}

/// What a transform scales besides geometry, by its mean scale (the square root of its
/// determinant). `Scaling::default()` (and `false`) scales nothing else; `true` scales stroke
/// weights and dashes only. Transforms the user asks for take theirs from Scale Strokes & Effects
/// and Scale Corners.
#[derive(Clone, Copy, Debug, Default)]
pub struct Scaling {
    /// Stroke weights, dash lengths and dash offsets scale.
    pub strokes: bool,
    /// With `strokes`: scales an effect's distance parameters (the effects catalogue's).
    pub effects: Option<fn(&mut crate::Effect, f64)>,
    /// Type keeps its character strokes' weight (they otherwise scale with the type).
    pub keep_type_strokes: bool,
    /// With `strokes`: a symbol instance scales the strokes in its symbol's art too
    /// ([`crate::Node::scale_art_strokes`]; General › Scale Strokes in Symbol Instances).
    pub symbol_art_strokes: bool,
    /// Live corner radii keep their size.
    pub keep_corners: bool,
    /// The cut corners of a live shape stretch with its outline, as in art that is drawn under a
    /// placement: where they are no longer circular, the path stays without the live shape
    /// ([`LiveShape::stretches_corners`]). Otherwise the shape cuts them again.
    pub stretch_corners: bool,
    /// Pattern fills and strokes move with the art (Transform Patterns; General › Transform
    /// Pattern Tiles is its default): their tiles transform too, instead of staying put.
    pub patterns: bool,
    /// The frame that maps stored geometry to the canvas for pattern transforms.
    pub pattern_frame: Option<Affine>,
    /// Gradients fitted to the object stay fitted under a transform that flattens it to a line or
    /// a point (no area left), as a Transform effect leaves them, instead of being fixed to their
    /// fit and flattened to one color with the object.
    pub keep_fit_when_flat: bool,
    /// Gradients fitted to the object stay fitted under every transform, and fit the shape it ends
    /// with. Set for snaps to the pixel grid, which change the size of the object only slightly.
    pub keep_fit: bool,
    /// The Repeaters a stretch resizes by changing their number of copies.
    pub repeater_extent: RepeaterExtent,
    /// What a stretch that resizes ([`crate::pattern::is_resizing_stretch`]) leaves with each Repeater it could
    /// resize by the number of copies that has no choice of its own, as that Repeater's choice
    /// ([`crate::repeater::RepeaterGrid::resize_changes_count`]). `None` leaves them without one.
    pub repeater_choice: Option<bool>,
    /// With `strokes`: what strokes, dashes and effects scale by, instead of the transform's mean
    /// scale. An inline graphic's art is sized by the type alone, not by the stretch that takes the
    /// art from symbol space to its natural size ([`crate::InlinePlacement`]).
    pub stroke_scale: Option<f64>,
    /// The bounding box keeps the angle it has: a shear slants the axes instead of turning them,
    /// so no single angle describes them. Set for shear operations; every other transform tracks
    /// where it takes the object's x axis, as before.
    pub keep_box_angle: bool,
    /// The content of an envelope made with a top object that has no corner axes so far, one saved
    /// before top objects had them ([`crate::live::CornerAxes`]), turns with it from here on. Set for
    /// edits ([`Self::for_edit`]): art placed to be drawn, as a symbol's, keeps the look it had.
    pub start_corner_axes: bool,
    /// The brushed strokes of placed files keep their [`crate::StrokeLayer::brush_space`]: a Transform
    /// effect reshapes the paths, and the brush art is made along them afterwards.
    pub keep_brush_spaces: bool,
}

impl Scaling {
    /// The same for an edit of the art, or a trial of one, with [`Self::start_corner_axes`] on.
    pub fn for_edit(self) -> Self {
        Self { start_corner_axes: true, ..self }
    }

    /// The same, with every Repeater scaled whole and none given a choice.
    pub fn with_repeaters_whole(self) -> Self {
        Self { repeater_extent: RepeaterExtent::Whole, repeater_choice: None, ..self }
    }

    /// Whether a transform by `a` fixes the gradients fitted to what it transforms to their fit: when
    /// fitting them again would not follow `a` ([`keeps_gradient_fit`]), unless [`Self::keep_fit`] or
    /// [`Self::keep_fit_when_flat`] keeps them fitted.
    pub fn pins_gradients(&self, a: Affine) -> bool {
        !self.keep_fit && !keeps_gradient_fit(a) && !(self.keep_fit_when_flat && flattens(a))
    }

    /// Whether `other` scales the same as this, whatever the pattern frame and the stroke scale of
    /// each. Effects are compared by the address of the function that scales them.
    pub(super) fn same_choices(&self, other: &Self) -> bool {
        let parts = |s: &Self| {
            let Self {
                strokes,
                effects,
                keep_type_strokes,
                symbol_art_strokes,
                keep_corners,
                stretch_corners,
                patterns,
                pattern_frame: _,
                keep_fit_when_flat,
                keep_fit,
                repeater_extent,
                repeater_choice,
                stroke_scale: _,
                keep_box_angle,
                start_corner_axes,
                keep_brush_spaces,
            } = *s;
            let sizes = [strokes, keep_type_strokes, symbol_art_strokes, keep_corners, stretch_corners];
            let places = [patterns, keep_fit_when_flat, keep_fit, keep_box_angle, start_corner_axes, keep_brush_spaces];
            (effects, (sizes, places, repeater_extent, repeater_choice))
        };
        let ((effects, rest), (other_effects, other_rest)) = (parts(self), parts(other));
        let same_effects = match (effects, other_effects) {
            (Some(a), Some(b)) => std::ptr::fn_addr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        same_effects && rest == other_rest
    }

    /// Map a stored geometry transform to the canvas for its pattern tiles.
    pub(crate) fn pattern_motion(&self, a: Affine) -> Affine {
        self.pattern_frame.map_or(a, |frame| frame * a * frame.inverse())
    }

    /// The mean scale of `a` when it scales (isn't 1): what strokes, effects and corners scale by.
    pub fn factor(a: Affine) -> Option<f64> {
        Self::scales(a.determinant().abs().sqrt())
    }

    /// What strokes, dashes and effects scale by under `a`: `stroke_scale`, or the mean scale of `a`.
    /// `None` when `strokes` is off or nothing changes.
    pub(crate) fn stroke_factor(&self, a: Affine) -> Option<f64> {
        if !self.strokes {
            return None;
        }
        self.stroke_scale.map_or_else(|| Self::factor(a), Self::scales)
    }

    /// `k` when it isn't 1.
    fn scales(k: f64) -> Option<f64> {
        ((k - 1.0).abs() > 1e-9).then_some(k)
    }
}

impl From<bool> for Scaling {
    fn from(strokes: bool) -> Self {
        Self { strokes, ..Self::default() }
    }
}
