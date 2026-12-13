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
    let a = slant(vertical, angle).unwrap_or(0.0).to_radians();
    if a == 0.0 { Vec2::new(1.0, 0.0) } else { Vec2::new(a.cos(), -a.sin()) }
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
    let distance = a.distance(b);
    if distance == 0.0 || !distance.is_finite() {
        return None;
    }
    let tol = 1e-9 * distance;
    if (a.x - b.x).abs() <= tol {
        return Some((true, (a.x + b.x) / 2.0, 0.0));
    }
    if (a.y - b.y).abs() <= tol {
        return Some((false, (a.y + b.y) / 2.0, 0.0));
    }
    let mut angle = (a.y - b.y).atan2(b.x - a.x).to_degrees();
    if angle > 90.0 {
        angle -= 180.0;
    } else if angle <= -90.0 {
        angle += 180.0;
    }
    let pos = normal(false, angle).dot(a.midpoint(b).to_vec2());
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
