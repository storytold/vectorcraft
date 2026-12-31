use super::{Deserialize, NodeId, Point, Rect, Serialize, Vec2};

/// A ruler guide as a value: an entry of the saved `guides` list, or a ruler guide node of a
/// document as [`crate::Document::ruler_guides`] lists it. In a document, ruler guides are
/// [`crate::NodeKind::RulerGuide`] nodes on their layers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Guide {
    /// true = vertical guide at `pos` (x), false = horizontal at `pos` (y), or an angled one
    /// ([`Self::angle`]).
    pub vertical: bool,
    pub pos: f64,
    /// A guide that is not vertical runs at this angle, in degrees counter-clockwise from
    /// horizontal on the page, through the points whose distance from the origin along
    /// [`Self::normal`] is `pos`. 0 (the default) is a horizontal guide at y `pos`. It runs edge to
    /// edge as the others do ([`crate::Document::guide_span`]).
    #[serde(default, skip_serializing_if = "level")]
    pub angle: f64,
    /// An artboard guide: the [`Artboard::id`] it belongs to. It runs across that artboard only
    /// and moves, is copied and is deleted with it. None: a canvas guide, across the whole canvas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artboard: Option<u32>,
    /// The layer (or sublayer) it is on: it shows, hides and locks with that layer and is listed
    /// in it in the Layers panel, and goes when the layer is deleted. None: on no layer (guides
    /// from before guides had layers, and from files that don't say), always there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<NodeId>,
    /// The id of its node. None in an entry written before ruler guides were nodes: it gets a new
    /// id when the document is read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<NodeId>,
    /// The name it shows in the Layers panel, if it was given one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Locked on its own (its layer's lock is separate).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
    /// Hidden on its own (its layer's visibility is separate).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
}

impl Guide {
    /// A canvas guide.
    pub fn new(vertical: bool, pos: f64) -> Self {
        Self { vertical, pos, angle: 0.0, artboard: None, layer: None, id: None, name: None, locked: false, hidden: false }
    }

    /// Applies `xf` to the line and returns a canvas guide. A line close to an axis becomes a vertical or horizontal
    /// guide through the transformed line's closest point to the origin. Other lines keep their transformed angle.
    /// Returns `None` if the direction collapses within rounding error or the mapped direction or position is nonfinite.
    pub fn mapped(&self, xf: craft_geom::Affine) -> Option<Self> {
        let [xx, xy, yx, yy, tx, ty] = xf.as_coeffs();
        let d = self.direction();
        let (x, y) = ((xx * d.x, yx * d.y), (xy * d.x, yy * d.y));
        let rounding = |(a, b): (f64, f64)| f64::EPSILON * a.abs() + f64::EPSILON * b.abs();
        let (round_x, round_y) = (rounding(x), rounding(y));
        let mut d = Vec2::new(x.0 + x.1, y.0 + y.1);
        let length = d.hypot();
        if length == 0.0 || !length.is_finite() {
            return None;
        }
        let (a, b) = (xx * yy, xy * yx);
        let singular = if a == 0.0 && b == 0.0 {
            (xx == 0.0 || yy == 0.0) && (xy == 0.0 || yx == 0.0)
        } else {
            (a - b).abs() <= rounding((a, b)) && a.is_finite() && b.is_finite()
        };
        if singular {
            if length <= round_x.hypot(round_y) {
                return None;
            }
            // The larger column gives the direction of the line through the translation.
            d = if xx.abs().max(xy.abs()) >= yx.abs().max(yy.abs()) { Vec2::new(xx, xy) } else { Vec2::new(yx, yy) };
        } else if d.x.abs() <= 16.0 * round_x && d.y.abs() > 16.0 * round_y {
            d.x = 0.0;
        } else if d.y.abs() <= 16.0 * round_y && d.x.abs() > 16.0 * round_x {
            d.y = 0.0;
        }
        let n = Vec2::new(-d.y, d.x) / d.hypot();
        let mut offset = n.dot(Vec2::new(tx, ty));
        if !singular && (d.x == 0.0 || d.y == 0.0) {
            let linear = craft_geom::Affine::new([xx, xy, yx, yy, 0.0, 0.0]);
            offset += n.dot((linear * self.point_at(0.0)).to_vec2());
        } else if !singular {
            // The distance from the origin grows by the determinant over the direction's stretch. A mapped point of the
            // line can lie so far along it that its distance from the origin is lost to rounding.
            let side = self.direction().cross(self.normal());
            // The shorter column over the stretch cannot overflow where the longer one could.
            let first = xx.hypot(xy) <= yx.hypot(yy);
            let stretch = if first { (xx / length) * yy - (xy / length) * yx } else { (yy / length) * xx - (yx / length) * xy };
            offset += side * self.pos * stretch;
        }
        let (vertical, pos, angle) = line_along((n * offset).to_point(), d)?;
        Some(Self { angle, ..Self::new(vertical, pos) })
    }

    /// Moved by `d` (a vertical guide across, a horizontal one down, an angled one square to its
    /// line).
    pub fn moved(&self, d: Vec2) -> Self {
        Self { pos: self.pos + self.normal().dot(d), ..self.clone() }
    }

    /// The angle of a guide that runs at one ([`Self::angle`]), in degrees; None for a vertical
    /// or horizontal guide, and for an angle that is not a finite number.
    pub fn slant(&self) -> Option<f64> {
        slant(self.vertical, self.angle)
    }

    /// The unit direction the guide runs in: down for a vertical guide, right for a horizontal
    /// one, else at its angle.
    pub fn direction(&self) -> Vec2 {
        direction(self.vertical, self.angle)
    }

    /// The unit direction square to the guide that `pos` measures along: right for a vertical
    /// guide, down for a horizontal one.
    pub fn normal(&self) -> Vec2 {
        normal(self.vertical, self.angle)
    }

    /// How far `p` lies from the guide's line, along [`Self::normal`].
    pub fn offset(&self, p: Point) -> f64 {
        self.normal().dot(p.to_vec2()) - self.pos
    }

    /// Where `p` lies along the guide's line: its y for a vertical guide, its x for a horizontal
    /// one.
    pub fn along(&self, p: Point) -> f64 {
        self.direction().dot(p.to_vec2())
    }

    /// The point of the guide's line at `t` along it ([`Self::along`]).
    pub fn point_at(&self, t: f64) -> Point {
        (self.normal() * self.pos + self.direction() * t).to_point()
    }

    /// Where the guide's line runs inside `r` (edges included), from and to along it
    /// ([`Self::along`]); None when it misses `r`.
    pub fn within(&self, r: Rect) -> Option<(f64, f64)> {
        let (base, d) = (self.point_at(0.0), self.direction());
        let (mut lo, mut hi) = (f64::NEG_INFINITY, f64::INFINITY);
        for (b, d, min, max) in [(base.x, d.x, r.min_x(), r.max_x()), (base.y, d.y, r.min_y(), r.max_y())] {
            if d == 0.0 {
                if b < min || b > max {
                    return None;
                }
                continue;
            }
            let (a, c) = ((min - b) / d, (max - b) / d);
            lo = lo.max(a.min(c));
            hi = hi.min(a.max(c));
        }
        (lo <= hi).then_some((lo, hi))
    }

    /// Does the guide's line run through the inside of `r`, with corners of `r` on both sides of it? A line
    /// along an edge or through one corner alone, within a rounding error, does not.
    pub fn crosses(&self, r: Rect) -> bool {
        let n = self.normal();
        let (mut positive, mut negative) = (false, false);
        for (x, y) in [(r.x0, r.y0), (r.x1, r.y0), (r.x0, r.y1), (r.x1, r.y1)] {
            let (nx, ny) = (n.x * x, n.y * y);
            let offset = nx + ny - self.pos;
            let bound = 4.0 * f64::EPSILON * (nx.abs() + ny.abs() + self.pos.abs());
            positive |= offset > bound;
            negative |= offset < -bound;
        }
        positive && negative
    }

    /// Where the guide's line runs across `r` ([`Self::within`]). A line that does not cross the inside of
    /// `r` ([`Self::crosses`]) runs as far as the corners of `r` reach along it.
    pub fn across(&self, r: Rect) -> (f64, f64) {
        self.within(r).filter(|_| self.crosses(r)).unwrap_or_else(|| {
            let ts = [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x0, r.y1), Point::new(r.x1, r.y1)].map(|p| self.along(p));
            (ts.into_iter().fold(f64::INFINITY, f64::min), ts.into_iter().fold(f64::NEG_INFINITY, f64::max))
        })
    }
}

/// Is `angle` the angle of a horizontal guide ([`Guide::angle`])?
pub(crate) fn level(angle: &f64) -> bool {
    *angle == 0.0
}

/// The angle of a guide with these fields that runs at one ([`Guide::slant`]).
pub(crate) fn slant(vertical: bool, angle: f64) -> Option<f64> {
    (!vertical && angle != 0.0 && angle.is_finite()).then_some(angle)
}

/// The unit direction of a guide with these fields ([`Guide::direction`]).
pub(crate) fn direction(vertical: bool, angle: f64) -> Vec2 {
    if vertical {
        return Vec2::new(0.0, 1.0);
    }
    let angle = slant(vertical, angle).unwrap_or(0.0);
    match angle % 360.0 {
        0.0 => Vec2::new(1.0, 0.0),
        90.0 | -270.0 => Vec2::new(0.0, -1.0),
        180.0 | -180.0 => Vec2::new(-1.0, 0.0),
        270.0 | -90.0 => Vec2::new(0.0, 1.0),
        _ => {
            let a = angle.to_radians();
            Vec2::new(a.cos(), -a.sin())
        }
    }
}

/// The unit normal of a guide with these fields ([`Guide::normal`]).
pub(crate) fn normal(vertical: bool, angle: f64) -> Vec2 {
    if vertical {
        return Vec2::new(1.0, 0.0);
    }
    let d = direction(vertical, angle);
    Vec2::new(-d.y, d.x)
}

/// The ruler guide line through `a` and `b`, as `(vertical, pos, angle)`: vertical when they
/// share an x, horizontal when they share a y (each within a billionth of their distance), else
/// at the angle between -90° and 90° the line runs at. Coincident or nonfinite points give None.
pub(crate) fn line_through(a: Point, b: Point) -> Option<(bool, f64, f64)> {
    if !(a.is_finite() && b.is_finite()) {
        return None;
    }
    line_along(a.midpoint(b), b - a)
}

/// The ruler guide line through `p` that runs in direction `d`, as [`line_through`] gives it for two points `d` apart
/// with `p` halfway between them. A zero or nonfinite direction, or a nonfinite `p`, gives None.
fn line_along(p: Point, d: Vec2) -> Option<(bool, f64, f64)> {
    let length = d.hypot();
    if !p.is_finite() || length == 0.0 || !length.is_finite() {
        return None;
    }
    let tol = 1e-9 * length;
    if d.x.abs() <= tol {
        return Some((true, p.x, 0.0));
    }
    if d.y.abs() <= tol {
        return Some((false, p.y, 0.0));
    }
    let mut angle = (-d.y).atan2(d.x).to_degrees();
    if angle > 90.0 {
        angle -= 180.0;
    } else if angle <= -90.0 {
        angle += 180.0;
    }
    let pos = normal(false, angle).dot(p.to_vec2());
    pos.is_finite().then_some((false, pos, angle))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GridPrefs {
    pub spacing: f64,
    pub subdivisions: u32,
}

impl Default for GridPrefs {
    fn default() -> Self {
        Self { spacing: 72.0, subdivisions: 8 }
    }
}

/// What the rulers measure from (View › Rulers): the active artboard's origin, the default of a
/// new document, or one origin for the whole document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RulerMode {
    #[default]
    Artboard,
    Global,
}

impl RulerMode {
    /// The mode of a document saved before the choice existed: global, as its rulers measured.
    pub fn legacy() -> Self {
        Self::Global
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A transform can take a point of the line so far along it that its distance from the origin is lost to rounding.
    #[test]
    fn a_mapped_guide_keeps_its_offset_under_a_large_transform() {
        let m = 2_f64.powi(62);
        let guide = Guide { angle: 45.0, ..Guide::new(false, 100.0) };
        let mapped = guide.mapped(craft_geom::Affine::new([m, m, 0.0, 1.0, 0.0, 0.0])).unwrap();
        // The point (0, 141.42) of the guide stays where it is.
        assert!(mapped.offset(Point::new(0.0, 100.0 * std::f64::consts::SQRT_2)).abs() < 1e-9, "{mapped:?}");
        // One axis stretched near the largest number: (1e-308, 0) maps to (1, 0).
        let far = Guide::new(true, 1e-308).mapped(craft_geom::Affine::new([1e308, 0.0, 0.1, 0.1, 0.0, 0.0])).unwrap();
        assert!(far.offset(Point::new(1.0, 0.0)).abs() < 1e-9, "{far:?}");
        // The other way round, and moved: the same line as its points give.
        let xf = craft_geom::Affine::new([0.0, 2.0, 3.0, 0.5, 7.0, -4.0]);
        for angle in [45.0, -30.0, 100.0] {
            let guide = Guide { angle, ..Guide::new(false, 100.0) };
            let mapped = guide.mapped(xf).unwrap();
            for t in [-50.0, 80.0] {
                assert!(mapped.offset(xf * guide.point_at(t)).abs() < 1e-9, "{angle}: {mapped:?}");
            }
        }
    }
}
