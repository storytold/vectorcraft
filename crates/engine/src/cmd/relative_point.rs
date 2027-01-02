//! A point beside or in some objects, kept so that it can be found again beside or in others: the
//! pivots and SVG filter origins that Action Studio records as `originRel`.

use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, OrientedBox};
use vectorcraft_render::effects::preview::{Measure, oriented_bounds_with};

use super::Session;

/// A side of a box up to this length, in points, counts as no size.
const NO_SIZE: f64 = 1e-9;

/// A point's place from the center of an oriented bounding box, along the box's own axes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RelativePoint {
    /// In parts of the box's width and height.
    part: [f64; 2],
    /// In points from the center of the outline, along an axis on which the objects have no size, such as
    /// the height of a horizontal line. `None` along an axis where `part` gives the place.
    points: [Option<f64>; 2],
}

/// The boxes a [`RelativePoint`] is measured in.
#[derive(Clone, Copy)]
struct Boxes {
    /// The box that the Transform panel and the handles use, with what the objects' strokes and
    /// effects draw when Use Preview Bounds is on.
    shown: OrientedBox,
    /// The box without strokes and effects.
    outline: OrientedBox,
}

impl Boxes {
    /// The boxes of `ids` where they are stored, or with `drawn` where the canvas shows them.
    fn of(s: &Session, ids: &[NodeId], drawn: bool) -> Option<Self> {
        let outline = if drawn { s.kept_box_with(ids, outline_measure(s))? } else { outline_box(s, ids)? };
        let shown = if s.bounds_measure().preview { pivot_box(s, ids, drawn)? } else { outline };
        Some(Self { shown, outline })
    }
}

/// The oriented bounding box of `ids` that the Transform panel measures, or with `drawn` the box where
/// the canvas shows them.
pub(crate) fn pivot_box(s: &Session, ids: &[NodeId], drawn: bool) -> Option<OrientedBox> {
    if drawn { s.kept_box(ids) } else { s.transform_box(ids) }
}

/// How the Transform panel measures, without what strokes and effects draw, also with Use Preview Bounds on.
fn outline_measure(s: &Session) -> Measure {
    Measure { preview: false, ..s.bounds_measure() }
}

/// The oriented bounding box of `ids` measured by [`outline_measure`].
fn outline_box(s: &Session, ids: &[NodeId]) -> Option<OrientedBox> {
    oriented_bounds_with(&s.active()?.doc, ids, outline_measure(s))
}

/// The place of `at` along one axis, as a part of the size of the `shown` side and as a distance in
/// points from the center of the `outline` side. The distance is used outside the shown side of an
/// object without a size: the size of its stroke says nothing about it. It is 0 for a point on the outline
/// that an effect draws the object away from.
fn along(at: f64, shown: (f64, f64), outline: (f64, f64)) -> (f64, Option<f64>) {
    let size = shown.1 - shown.0;
    let beside = outline.1 - outline.0 <= NO_SIZE && !(shown.0 - NO_SIZE..=shown.1 + NO_SIZE).contains(&at);
    if beside {
        (0.0, Some(at - f64::midpoint(outline.0, outline.1)))
    } else if size > NO_SIZE {
        ((at - f64::midpoint(shown.0, shown.1)) / size, None)
    } else {
        (0.0, None)
    }
}

/// The reverse of [`along`].
fn found(part: f64, points: Option<f64>, shown: (f64, f64), outline: (f64, f64)) -> f64 {
    let from = points.map_or_else(|| f64::midpoint(shown.0, shown.1), |points| f64::midpoint(outline.0, outline.1) + points);
    from + part * (shown.1 - shown.0)
}

impl RelativePoint {
    /// The page point `at` relative to the [`pivot_box`] of `ids`, with its `drawn`.
    pub(crate) fn of_objects(s: &Session, ids: &[NodeId], drawn: bool, at: Point) -> Option<Self> {
        Self::measure(at, Boxes::of(s, ids, drawn)?)
    }

    /// The page point `at` relative to the bounding box of `ids` without what their strokes and
    /// effects draw, so an edit of an effect does not change it.
    pub(crate) fn of_outline(s: &Session, ids: &[NodeId], at: Point) -> Option<Self> {
        let outline = outline_box(s, ids)?;
        Self::measure(at, Boxes { shown: outline, outline })
    }

    /// The page point at this place of `ids`, for a place from [`RelativePoint::of_objects`] with the
    /// same `drawn`.
    pub(crate) fn in_objects(self, s: &Session, ids: &[NodeId], drawn: bool) -> Option<Point> {
        self.resolve(Boxes::of(s, ids, drawn)?)
    }

    /// The page point at this place of `ids`, for a place from [`RelativePoint::of_outline`].
    fn in_outline(self, s: &Session, ids: &[NodeId]) -> Option<Point> {
        let outline = outline_box(s, ids)?;
        self.resolve(Boxes { shown: outline, outline })
    }

    fn measure(at: Point, Boxes { shown, outline }: Boxes) -> Option<Self> {
        let at = shown.to_local(at);
        let (rx, dx) = along(at.x, (shown.rect.x0, shown.rect.x1), (outline.rect.x0, outline.rect.x1));
        let (ry, dy) = along(at.y, (shown.rect.y0, shown.rect.y1), (outline.rect.y0, outline.rect.y1));
        Self::finite([rx, ry], [dx, dy])
    }

    fn resolve(self, Boxes { shown, outline }: Boxes) -> Option<Point> {
        let x = found(self.part[0], self.points[0], (shown.rect.x0, shown.rect.x1), (outline.rect.x0, outline.rect.x1));
        let y = found(self.part[1], self.points[1], (shown.rect.y0, shown.rect.y1), (outline.rect.y0, outline.rect.y1));
        let at = shown.to_doc() * Point::new(x, y);
        (at.x.is_finite() && at.y.is_finite()).then_some(at)
    }

    fn finite(part: [f64; 2], points: [Option<f64>; 2]) -> Option<Self> {
        part.iter().chain(points.iter().flatten()).all(|v| v.is_finite()).then_some(Self { part, points })
    }

    /// Whether this is the center of the box that the Transform panel measures.
    pub(crate) fn is_center(self) -> bool {
        self.points == [None; 2] && self.part.iter().all(|v| v.abs() <= NO_SIZE)
    }

    /// The `originRel` param of a transform: `[rx, ry]` in parts of the box's width and height, or
    /// `[rx, ry, dx, dy]` with the distance in points along an axis without a size, and null for the other.
    pub(crate) fn to_param(self) -> Value {
        let ([rx, ry], [dx, dy]) = (self.part, self.points);
        if self.points == [None; 2] { json!([rx, ry]) } else { json!([rx, ry, dx, dy]) }
    }

    /// The `originRel` param of an SVG filter: always four numbers, since [`RelativePoint::for_effect`]
    /// measures two in another box. A distance of 0 is the same as none in the outline's own box.
    pub(crate) fn to_effect_param(self) -> Value {
        let ([rx, ry], [dx, dy]) = (self.part, self.points.map(Option::unwrap_or_default));
        json!([rx, ry, dx, dy])
    }

    /// The page point that the `originRel` param of an SVG filter gives on `ids`: beside their outline
    /// for the four numbers recorded now, and in the box that the Transform panel measures for the two
    /// that earlier versions saved.
    pub(crate) fn for_effect(s: &Session, ids: &[NodeId], param: &Value) -> Option<Point> {
        let place = Self::from_param(param)?;
        if param.as_array()?.len() == 2 { place.in_objects(s, ids, false) } else { place.in_outline(s, ids) }
    }

    /// The place that an `originRel` param gives ([`RelativePoint::to_param`]), or `None` when it is
    /// not two or four finite numbers, of which the last two can be null.
    pub(crate) fn from_param(value: &Value) -> Option<Self> {
        match value.as_array()?.as_slice() {
            [rx, ry] => Self::finite([rx.as_f64()?, ry.as_f64()?], [None; 2]),
            [rx, ry, dx, dy] if [dx, dy].iter().all(|v| v.is_null() || v.is_number()) => {
                Self::finite([rx.as_f64()?, ry.as_f64()?], [dx.as_f64(), dy.as_f64()])
            }
            _ => None,
        }
    }
}
