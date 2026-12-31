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
    /// In points, along an axis on which the objects have no size, such as the height of a
    /// horizontal line.
    points: [f64; 2],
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
    fn of(s: &Session, ids: &[NodeId]) -> Option<Self> {
        let outline = outline_box(s, ids)?;
        let shown = if s.bounds_measure().preview { s.transform_box(ids)? } else { outline };
        Some(Self { shown, outline })
    }
}

/// The oriented bounding box of `ids` without what their strokes and effects draw, also with Use
/// Preview Bounds on.
fn outline_box(s: &Session, ids: &[NodeId]) -> Option<OrientedBox> {
    oriented_bounds_with(&s.active()?.doc, ids, Measure { preview: false, ..s.bounds_measure() })
}

/// The place of `at` along one axis, as a part of the size of the `shown` side and as a distance in
/// points from the center of the `outline` side. The distance is used outside the shown side of an
/// object without a size: the size of its stroke says nothing about it.
fn along(at: f64, shown: (f64, f64), outline: (f64, f64)) -> (f64, f64) {
    let size = shown.1 - shown.0;
    let beside = outline.1 - outline.0 <= NO_SIZE && !(shown.0 - NO_SIZE..=shown.1 + NO_SIZE).contains(&at);
    if beside {
        (0.0, at - f64::midpoint(outline.0, outline.1))
    } else if size > NO_SIZE {
        ((at - f64::midpoint(shown.0, shown.1)) / size, 0.0)
    } else {
        (0.0, 0.0)
    }
}

/// The reverse of [`along`].
fn found(part: f64, points: f64, shown: (f64, f64), outline: (f64, f64)) -> f64 {
    let center = if points == 0.0 { f64::midpoint(shown.0, shown.1) } else { f64::midpoint(outline.0, outline.1) };
    center + part * (shown.1 - shown.0) + points
}

impl RelativePoint {
    /// The page point `at` relative to the bounding box of `ids` that the Transform panel measures.
    pub(crate) fn of_objects(s: &Session, ids: &[NodeId], at: Point) -> Option<Self> {
        Self::measure(at, Boxes::of(s, ids)?)
    }

    /// The page point `at` relative to the bounding box of `ids` without what their strokes and
    /// effects draw, so an edit of an effect does not change it.
    pub(crate) fn of_outline(s: &Session, ids: &[NodeId], at: Point) -> Option<Self> {
        let outline = outline_box(s, ids)?;
        Self::measure(at, Boxes { shown: outline, outline })
    }

    /// The page point at this place of `ids`, for a place from [`RelativePoint::of_objects`].
    pub(crate) fn in_objects(self, s: &Session, ids: &[NodeId]) -> Option<Point> {
        self.resolve(Boxes::of(s, ids)?)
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

    fn finite(part: [f64; 2], points: [f64; 2]) -> Option<Self> {
        part.iter().chain(&points).all(|v| v.is_finite()).then_some(Self { part, points })
    }

    /// Whether this is the center of the box.
    pub(crate) fn is_center(self) -> bool {
        self.part.iter().chain(&self.points).all(|v| v.abs() <= NO_SIZE)
    }

    /// The `originRel` param of a transform: `[rx, ry]` in parts of the box's width and height, or
    /// `[rx, ry, dx, dy]` with the distances in points along an axis without a size.
    pub(crate) fn to_param(self) -> Value {
        if self.points == [0.0; 2] { json!(self.part) } else { self.to_effect_param() }
    }

    /// The `originRel` param of an SVG filter: always `[rx, ry, dx, dy]`, since
    /// [`RelativePoint::for_effect`] measures two numbers in another box.
    pub(crate) fn to_effect_param(self) -> Value {
        let ([rx, ry], [dx, dy]) = (self.part, self.points);
        json!([rx, ry, dx, dy])
    }

    /// The page point that the `originRel` param of an SVG filter gives on `ids`: beside their outline
    /// for the four numbers recorded now, and in the box that the Transform panel measures for the two
    /// that earlier versions saved.
    pub(crate) fn for_effect(s: &Session, ids: &[NodeId], param: &Value) -> Option<Point> {
        let place = Self::from_param(param)?;
        if param.as_array()?.len() == 2 { place.in_objects(s, ids) } else { place.in_outline(s, ids) }
    }

    /// The place that an `originRel` param gives ([`RelativePoint::to_param`]), or `None` when it is
    /// not two or four finite numbers.
    pub(crate) fn from_param(value: &Value) -> Option<Self> {
        let numbers: Vec<f64> = value.as_array().filter(|a| a.len() <= 4)?.iter().map(Value::as_f64).collect::<Option<_>>()?;
        match numbers[..] {
            [rx, ry] => Self::finite([rx, ry], [0.0; 2]),
            [rx, ry, dx, dy] => Self::finite([rx, ry], [dx, dy]),
            _ => None,
        }
    }
}
