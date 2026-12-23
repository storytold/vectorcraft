//! The room left for brush art past a path's visual box: culling, redraws, masked objects and the
//! exports all use it. It is measured from the object alone, not from its brush: measured boxes
//! are kept for as long as the object is the same, and a brush edit doesn't change the object.

use craft_geom::{Affine, PathData, PathEl, Point, Vec2};

use crate::{Appearance, AppearanceItem, Effect, Node, NodeKind, StrokeLayer, overprint};

/// Turn (degrees) above which an anchor of a path is a corner to a brush.
pub const CORNER_DEG: f64 = 30.0;
/// Turn (degrees) between two edges of an Art brush's art above which they are not run on to a
/// point at a corner of the path. The `.ai` files this was read from draw a point up to 168° and
/// none from 173°; the figure between is ours.
pub const MAX_MITER_DEG: f64 = 170.0;
/// A [`tip`] below this is a joint that is smooth but for rounding (a turn of about 0.05°).
const SMOOTH: f64 = 1.000_000_1;

/// How many times as far from the path as its edges a point at a turn with cosine `cos` is, at most
/// what [`MAX_MITER_DEG`] allows. Sharper turns count as that one: edges that taper can meet there.
pub fn point_at(cos: f64) -> f64 {
    (2.0 / (1.0 + cos).max(0.0)).sqrt().min(most())
}

/// [`point_at`] the sharpest turn that gets a point.
pub(crate) fn most() -> f64 {
    1.0 / (MAX_MITER_DEG / 2.0).to_radians().cos()
}

/// The width brush art along `st` is sized by at its widest: the stroke's weight, times the most its
/// width profile grows it when the art follows the profile.
pub fn art_width(st: &StrokeLayer) -> f64 {
    st.width * if st.brush_uses_width_profile { st.profile_max().max(1.0) } else { 1.0 }
}

/// How far brush art along a stroke `width` wide ([`art_width`]) can paint past the stroke: `16 × width + 8`, with
/// `width` at least 1, times `tip` ([`tip`]) when it is a corner's.
pub fn room(width: f64, tip: f64) -> f64 {
    (16.0 * width.max(1.0) + 8.0) * if is_corner(tip) { tip } else { 1.0 }
}

/// Is `tip` ([`tip`]) that of a turn sharp enough to be a corner to a brush ([`CORNER_DEG`])?
pub fn is_corner(tip: f64) -> bool {
    tip > point_at(CORNER_DEG.to_radians().cos()) + 1e-12
}

/// How many times as far as its edges brush art can reach at the sharpest turn of the paths `n`'s
/// brushed strokes follow: 1 for a smooth path and for an object without a brushed stroke. Where
/// the outline drawn isn't `n`'s own path (type, a compound shape, an effect that reshapes it), it
/// is the most a turn can give.
pub fn tip(n: &Node) -> f64 {
    let own = if brushed(&n.appearance) { outline_tip(n) } else { 1.0 };
    let NodeKind::Text(t) = &n.kind else { return own };
    let frame = t.type_path_appearance().filter(|a| brushed(a) && n.extras().perspective.is_none());
    let frame = frame.and_then(|a| Some(Reshaping::of(n).tip(reshaped(path_tip(&t.type_path_outline()?), a))));
    frame.map_or(own, |f| f.max(own))
}

/// The most `tip` can be of art placed with `xf`: a stretch along one axis `r` times as much as
/// along the other makes the tangent of half the angle at a corner at most `r` times smaller.
pub fn placed_tip(tip: f64, xf: Affine) -> f64 {
    let [a, b, c, d, ..] = xf.as_coeffs();
    // The two singular values of the map are the sum and the difference of these.
    let (turn, flip) = ((a + d).hypot(b - c), (a - d).hypot(b + c));
    let stretch = (turn + flip) / (turn - flip).abs();
    if tip <= 1.0 || stretch <= 1.0 + 1e-9 { tip } else { (1.0 + stretch * stretch * (tip * tip - 1.0)).sqrt().min(most()) }
}

/// `tip` of art stretched by an unknown amount: its corners can turn as sharply as any, and its
/// joints that are smooth but for rounding stay so.
fn sharpened(tip: f64) -> f64 {
    if tip < SMOOTH { tip } else { most() }
}

fn brushed(a: &Appearance) -> bool {
    a.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.visible && s.brush.is_some()))
}

/// [`tip`] of the outlines `n` gives a stroke.
fn outline_tip(n: &Node) -> f64 {
    let own = match &n.kind {
        NodeKind::Path { path, .. } => path_tip(path),
        NodeKind::Compound { children, .. } => children.iter().filter_map(|c| c.path_data()).map(path_tip).fold(1.0, f64::max),
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } if !n.is_compound_shape() => {
            children.iter().map(|c| outline_tip(c)).fold(1.0, f64::max)
        }
        _ => most(),
    };
    reshaped(own, &n.appearance)
}

/// `tip` of an outline once the visible effects of `a` have reshaped it.
fn reshaped(tip: f64, a: &Appearance) -> f64 {
    Reshaping::by(a).tip(tip)
}

/// What the objects around a path do to its corners.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reshaping {
    /// They leave them as they are, or only take corners away.
    #[default]
    Keeps,
    /// They sharpen the corners there are, and make none.
    Sharpens,
    /// They can make corners of any turn.
    Makes,
}

impl Reshaping {
    /// What `n` does to the corners of the art in it: with its visible effects, as an envelope, blend or
    /// distorted Repeater, or by drawing it in perspective.
    pub fn of(n: &Node) -> Self {
        match &n.kind {
            NodeKind::Envelope { .. } | NodeKind::Blend { .. } => Self::Makes,
            NodeKind::Repeat(r) => Self::by_repeat(r).max(Self::by(&n.appearance)),
            _ if n.projection().is_some() => Self::Sharpens.max(Self::by(&n.appearance)),
            _ => Self::by(&n.appearance),
        }
    }

    /// What the layout of `r` does: nothing, unless its boundary distorts the copies.
    pub(crate) fn by_repeat(r: &crate::RepeatSpec) -> Self {
        if r.distorted() { Self::Makes } else { Self::Keeps }
    }

    /// The most that `n`, or an object in it that holds art, does to the corners of that art.
    pub fn within(n: &Node) -> Self {
        let mut most = Self::Keeps;
        n.walk(&mut |c| {
            if c.children().is_some() || matches!(c.kind, NodeKind::SymbolInstance { .. }) {
                most = most.max(Self::of(c));
            }
        });
        most
    }

    /// What the visible effects of `a` do.
    fn by(a: &Appearance) -> Self {
        let effects = a.effects.iter().chain(a.items.iter().flat_map(AppearanceItem::effects));
        let does = |e: &Effect| match e.id.as_str() {
            "stylize.roundCorners" => Self::Keeps,
            "distort.transform" | "distort.freeDistort" => Self::Sharpens,
            id if overprint::reshapes_only(id) || id.starts_with("plugin.") || id.starts_with("pathfinder.") => Self::Makes,
            _ => Self::Keeps,
        };
        effects.filter(|e| e.visible).map(does).max().unwrap_or_default()
    }

    /// [`tip`] of brushed art inside, given what it is without this.
    pub fn tip(self, tip: f64) -> f64 {
        match self {
            Self::Keeps => tip,
            Self::Sharpens => sharpened(tip),
            Self::Makes => most(),
        }
    }
}

/// [`tip`] of `path`. The anchor a closed subpath starts at doesn't count: brush art starts and
/// ends there.
fn path_tip(path: &PathData) -> f64 {
    let mut sharpest = 1.0f64;
    for sp in &path.subpaths {
        let mut arrived: Option<Vec2> = None;
        for i in 0..sp.segment_count() {
            let c = sp.segment(i);
            if let Some((leaves, arrives)) = end_directions(c.p0, PathEl::CurveTo(c.p1, c.p2, c.p3), c.p0) {
                sharpest = sharpest.min(arrived.map_or(1.0, |a| a.dot(leaves)));
                arrived = Some(arrives);
            }
        }
    }
    point_at(sharpest)
}

/// The unit directions `el` leaves `from` and arrives in, in a subpath from `start`; `None` when it
/// has no length.
pub fn end_directions(from: Point, el: PathEl, start: Point) -> Option<(Vec2, Vec2)> {
    let pts = match el {
        PathEl::MoveTo(_) => return None,
        PathEl::LineTo(p) => [from, from, p, p],
        PathEl::QuadTo(a, p) => [from, a, a, p],
        PathEl::CurveTo(a, b, p) => [from, a, b, p],
        PathEl::ClosePath => [from, from, start, start],
    };
    let far = |a: Point, b: Point| a.distance(b) > 1e-9;
    let leaves = pts.iter().find(|&&p| far(p, pts[0]))?;
    let arrives = pts.iter().rev().find(|&&p| far(p, pts[3]))?;
    Some(((*leaves - pts[0]).normalize(), (pts[3] - *arrives).normalize()))
}

#[cfg(test)]
mod tests {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};

    use super::*;
    use crate::NodeId;

    fn brushed_path(path: craft_geom::PathData) -> Node {
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        ap.stroke_mut().unwrap().brush = Some("Bar".into());
        Node::path(NodeId(1), path, ap)
    }

    fn turning(deg: f64) -> Node {
        let (sin, cos) = deg.to_radians().sin_cos();
        let pts = [(-50.0, 0.0), (0.0, 0.0), (50.0 * cos, 50.0 * sin)].map(Point::from);
        brushed_path(craft_geom::PathData::single(craft_geom::SubPath::polyline(&pts, false)))
    }

    /// The room grows by as much as a corner's point is farther out than the art's edges, up to the
    /// sharpest turn that gets one, and stays as it was on paths without a corner.
    #[test]
    fn the_room_for_brush_art_grows_with_the_sharpest_corner() {
        let base = room(1.0, 1.0);
        let of = |n: &Node| room(1.0, tip(n));
        for deg in [40.0f64, 90.0, -155.0] {
            let want = base / (deg / 2.0).to_radians().cos();
            assert!((of(&turning(deg)) - want).abs() < 1e-6, "{deg}°: {} for {want}", of(&turning(deg)));
        }
        assert!(of(&turning(179.9)) > of(&turning(160.0)) && of(&turning(179.9)).is_finite());
        let circle = brushed_path(shapes::ellipse(Rect::new(0.0, 0.0, 40.0, 40.0)));
        for (name, n) in [("a gentle turn", turning(25.0)), ("a circle", circle.clone())] {
            assert_eq!(of(&n), base, "{name}");
        }
        let mut plain = turning(90.0);
        plain.appearance.stroke_mut().unwrap().brush = None;
        assert_eq!(tip(&plain), 1.0, "no brush, no point");
        // Zig Zag gives the circle corners of its own; a shadow and Round Corners give it none.
        for (id, grows) in [("distort.zigZag", true), ("stylize.dropShadow", false), ("stylize.roundCorners", false)] {
            let mut n = circle.clone();
            n.appearance.effects.push(Effect { id: id.into(), params: Default::default(), visible: true });
            assert_eq!(of(&n) > base, grows, "{id}");
        }
    }
}
