//! The most steps a blend can make once it is turned, slanted or scaled with the art it is in.

use std::f64::consts::PI;
use std::sync::Arc;

use craft_geom::{Point, Rect, Vec2};

use super::{
    AppearanceItem, Node, NodeKind, Rail, blend_steps_at, color_distance, counted_bounds, density_steps, item_source, level_steps, ratio_steps,
    requested_steps,
};
use crate::NodeExtras;
use crate::live::{BlendSpacing, BlendSpec};

/// The directions that [`most_ratio`] measures two keys along.
const DIRECTIONS: u32 = 64;

/// What placing art can do to the keys of a blend in it, besides scaling them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyPlacing {
    /// Both axes have the same scale.
    Even,
    /// The axes can have different scales.
    Uneven,
    /// The art can also be turned by any angle or slanted.
    Turned,
}

/// The most steps that `keys` blended with `spec` make between each pair of keys, in art placed at
/// `scale`, a positive number, or a smaller one, as `placing` says. Unless every blend in it makes a set number
/// of steps, the counts are not lowered to [`super::MAX_BLEND_STEPS`] in all: a pair that makes fewer steps at
/// a smaller scale leaves more of them to the others.
pub fn most_blend_steps_at(keys: &[Arc<Node>], spec: &BlendSpec, scale: f64, placing: KeyPlacing) -> Vec<usize> {
    if makes_set_steps(keys, spec) {
        return blend_steps_at(keys, spec, scale);
    }
    let mut steps = requested_steps(keys, spec, Rail::new(keys, spec).as_ref(), Some(scale));
    if matches!(spec.spacing, BlendSpacing::SmoothColor) {
        for (i, (pair, made)) in keys.windows(2).zip(&mut steps).enumerate() {
            if let [a, b] = pair {
                let (a, b, distance) = smooth_sources(a, b, i, spec);
                *made = smooth_steps_turned(a, b, distance, scale, placing, *made);
            }
        }
    }
    steps
}

/// Whether a blend of `keys` and those in its keys all have a number of steps set, which no scale or angle
/// changes.
fn makes_set_steps(keys: &[Arc<Node>], spec: &BlendSpec) -> bool {
    let set = |spec: &BlendSpec| matches!(spec.spacing, BlendSpacing::Steps(_));
    let mut all = set(spec);
    for key in keys {
        key.walk(&mut |n| {
            if let NodeKind::Blend { spec, .. } = &n.kind {
                all &= set(spec);
            }
        });
    }
    all
}

/// The keys that Smooth Color counts the steps of pair `i` from, with the difference between their colors or
/// opacities: `a` and `b`, or the composite ones that a separation plate kept
/// ([`super::retain_plate_sources`]).
pub(super) fn smooth_sources<'a>(a: &'a Arc<Node>, b: &'a Arc<Node>, i: usize, spec: &'a BlendSpec) -> (&'a Node, &'a Node, Option<f64>) {
    match spec.plate_color_distances.get(i) {
        Some(distance) => {
            let (a, b) = spec.plate_source_keys.get(i).zip(spec.plate_source_keys.get(i + 1)).unwrap_or((a, b));
            (a, b, *distance)
        }
        None => (a, b, color_distance(a, b, spec.rings)),
    }
}

/// The most steps [`super::smooth_steps`] makes between two keys at `scale` or a smaller one, when both are
/// placed alike as `placing` says. It makes `requested` steps at `scale`.
fn smooth_steps_turned(a: &Node, b: &Node, distance: Option<f64>, scale: f64, placing: KeyPlacing, requested: usize) -> usize {
    let levels = distance.filter(|d| d * 255.0 > 1e-3);
    let fills = only_fills(a) && only_fills(b);
    // A non-uniform placement can bring a miter within its limit and extend the stroke.
    if let Some(d) = levels
        && !fills
    {
        return level_steps(d) as usize;
    }
    let keeps_steps = match placing {
        KeyPlacing::Even => levels.is_some() || fills,
        KeyPlacing::Uneven => levels.is_some() || (fills && !measured_in_the_other_direction(a, b, scale)),
        KeyPlacing::Turned => false,
    };
    if keeps_steps {
        return requested;
    }
    match levels {
        Some(d) => {
            let Some((ba, bb)) = counted_bounds(a).zip(counted_bounds(b)) else { return requested };
            let (da, db) = (diagonal(ba), diagonal(bb));
            // The center of a turned key's box is at most half a diagonal from that of the box it had.
            let apart = ba.center().distance(bb.center()) + (da + db) / 2.0;
            density_steps(d, apart.max(da).max(db), scale.max(1.0))
        }
        _ => ratio_steps(most_ratio(a, b)),
    }
}

/// Whether two keys have a width and no height, or the other way round. [`super::spatial_steps`] then divides
/// the distance across them by their size along the other axis, so scaling the axes unevenly changes the steps.
fn measured_in_the_other_direction(a: &Node, b: &Node, scale: f64) -> bool {
    counted_bounds(a).zip(counted_bounds(b)).is_some_and(|(ba, bb)| {
        let none = |length: f64| length / 2.0 * scale <= 1e-9;
        none(ba.width() + bb.width()) != none(ba.height() + bb.height())
    })
}

/// Plain filled paths and their containers have no stroke or effect reach to account for. The axes of a
/// path's ports, which every transform sets, paint nothing.
fn only_fills(n: &Node) -> bool {
    let e = n.extras();
    *e == NodeExtras { port_frame: e.port_frame, port_segment_delta: e.port_segment_delta, ..NodeExtras::default() }
        && n.appearance.effects.is_empty()
        && n.appearance.items.iter().all(|row| {
            row.effects().is_empty()
                && match row {
                    AppearanceItem::Fill(_) => true,
                    AppearanceItem::Stroke(stroke) => !stroke.visible || stroke.width <= 0.0 || stroke.opacity <= 0.0 || item_source(row).is_none(),
                }
        })
        && match &n.kind {
            NodeKind::Path { .. } => true,
            NodeKind::Group { clip: false, .. } | NodeKind::Compound { .. } => n.editing_children().iter().all(|c| only_fills(c)),
            _ => false,
        }
}

fn diagonal(r: Rect) -> f64 {
    r.width().hypot(r.height())
}

/// The most that the distance between the corresponding edges of two keys can be, in mean key widths, along
/// any direction. Turning, slanting or scaling both keys alike only changes the direction their edges are
/// compared along. Infinite for keys other than paths and plain groups of them, whose outlines are not known
/// here, and for keys that are nearly flat.
///
/// A stroke's outset adds at most twice the increase in mean width to the edge distance. The stroke
/// adds that width even when the outline shrinks. A ratio of 2 still makes one step, so the bound starts at 2.
fn most_ratio(a: &Node, b: &Node) -> f64 {
    let (Some(a), Some(b)) = (Outline::of(a), Outline::of(b)) else { return f64::INFINITY };
    let half = (diagonal(a.bounds) + diagonal(b.bounds)) / 2.0;
    let apart = a.bounds.center().distance(b.bounds.center()) + half;
    // Each direction stands for those up to half way to the next one. Between them the mean width changes by
    // at most the mean diagonal times the angle, and the distance by at most `apart` times it.
    let turn = PI / f64::from(DIRECTIONS);
    let mut most = 2.0_f64;
    for k in 0..DIRECTIONS {
        let along = Vec2::from_angle(turn * f64::from(k));
        let (ea, eb) = (a.extent(along), b.extent(along));
        let width = (ea.width() + eb.width()) / 2.0 - turn / 2.0 * half;
        if width.is_nan() || width <= 1e-9 {
            return f64::INFINITY;
        }
        most = most.max((ea.edges_apart(eb) + turn / 2.0 * apart) / width);
    }
    most
}

/// The points of a key made of paths.
struct Outline {
    /// Each anchor point, on the outline, and the ends of its handles, which the outline can reach toward.
    anchors: Vec<[Point; 3]>,
    /// The box around all of them.
    bounds: Rect,
}

/// How far an outline goes along a direction.
#[derive(Clone, Copy)]
struct Extent {
    /// From the first to the last anchor point: the outline goes at least as far.
    least: [f64; 2],
    /// The same with the ends of the handles: the outline goes at most as far.
    most: [f64; 2],
}

impl Outline {
    /// The points of `n`, or `None` when they do not tell what its box is.
    fn of(n: &Node) -> Option<Self> {
        let mut anchors = vec![];
        if !collect(n, &mut anchors) {
            return None;
        }
        let first = anchors.first().map(|[p, ..]| Rect::from_points(*p, *p))?;
        let bounds = anchors.iter().flatten().fold(first, |r, p| r.union_pt(*p));
        Some(Self { anchors, bounds })
    }

    fn extent(&self, along: Vec2) -> Extent {
        let start = [f64::INFINITY, f64::NEG_INFINITY];
        let grow = |[from, to]: [f64; 2], p: Point| {
            let at = p.to_vec2().dot(along);
            [from.min(at), to.max(at)]
        };
        self.anchors.iter().fold(Extent { least: start, most: start }, |e, points| Extent {
            least: grow(e.least, points[0]),
            most: points.iter().fold(e.most, |most, p| grow(most, *p)),
        })
    }
}

impl Extent {
    /// How wide the outline is at least.
    fn width(self) -> f64 {
        self.least[1] - self.least[0]
    }

    /// How far the first edges of two outlines or their last ones can be apart.
    fn edges_apart(self, other: Self) -> f64 {
        let last = (self.most[1] - other.least[1]).max(other.most[1] - self.least[1]);
        let first = (self.least[0] - other.most[0]).max(other.least[0] - self.most[0]);
        last.max(first)
    }
}

/// Add the points of `n` to `anchors`. False when it is not a path, a compound path or a plain group of them,
/// shown and without effects. A Shaper group or a subpath with fewer than two distinct points also returns false.
fn collect(n: &Node, anchors: &mut Vec<[Point; 3]>) -> bool {
    let effects = !n.appearance.effects.is_empty() || n.appearance.items.iter().any(|i| !i.effects().is_empty());
    if !n.visible || effects || n.extras().shaper.is_some() {
        return false;
    }
    match &n.kind {
        NodeKind::Path { path, .. } => {
            let start = anchors.len();
            for subpath in &path.subpaths {
                anchors.extend(subpath.anchors.iter().map(|a| [a.p, a.h_in, a.h_out]));
            }
            // The box of a path can leave out a subpath that is only a point.
            let mut left = anchors.get(start..).unwrap_or_default();
            path.subpaths.iter().all(|subpath| {
                let (own, rest) = left.split_at(subpath.anchors.len().min(left.len()));
                left = rest;
                own.first().is_some_and(|first| own.iter().any(|a| a[0] != first[0]))
            })
        }
        NodeKind::Group { children, clip: false } | NodeKind::Compound { children, .. } => children.iter().all(|c| collect(c, anchors)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::{Affine, PathData, SubPath, rotate_deg, shapes};
    use vectorcraft_color::Color;

    use super::super::blend_steps;
    use super::*;
    use crate::appearance::Appearance;
    use crate::node::NodeId;

    fn smooth() -> BlendSpec {
        BlendSpec { spacing: BlendSpacing::SmoothColor, ..BlendSpec::default() }
    }

    /// `keys` transformed by `by`.
    fn placed(keys: &[Arc<Node>], by: Affine) -> Vec<Arc<Node>> {
        keys.iter()
            .map(|key| {
                let mut key = (**key).clone();
                key.transform(by, false);
                Arc::new(key)
            })
            .collect()
    }

    /// A blend in turned art counts no fewer steps than it makes at any angle, scale or slant.
    #[test]
    fn smooth_color_counts_the_steps_that_turned_keys_make() {
        // A bar 100 pt long and 4 pt high that is turned by 45 degrees, and a copy 60 pt to the side of its length.
        let bar = Node::path(NodeId(1), shapes::rectangle(Rect::new(-50.0, -2.0, 50.0, 2.0)), Appearance::default());
        let mut beside = bar.clone();
        beside.transform(Affine::translate((0.0, 60.0)), false);
        let keys = placed(&[Arc::new(bar), Arc::new(beside)], rotate_deg(45.0));
        let spec = smooth();
        assert_eq!(blend_steps(&keys, &spec), [1]);
        let flat = blend_steps(&placed(&keys, rotate_deg(-45.0)), &spec);
        assert_eq!(flat, [14], "60 pt are 15 heights of the bar");

        let most = most_blend_steps_at(&keys, &spec, 1.0, KeyPlacing::Turned)[0];
        assert_eq!(most_blend_steps_at(&keys, &spec, 1.0, KeyPlacing::Uneven), [1]);
        for by in (0..12).map(|k| rotate_deg(15.0 * f64::from(k))) {
            for shape in [Affine::IDENTITY, Affine::scale(0.3), Affine::scale_non_uniform(0.2, 1.0)] {
                let made = blend_steps(&placed(&keys, shape * by), &spec)[0];
                assert!(made <= most, "{made} steps, {most} counted");
            }
        }
        assert!(most < 1000, "{most}");
    }

    /// A line has no width across it, so its steps cannot be told from its points and count as the most there
    /// can be.
    #[test]
    fn keys_without_a_width_count_the_most_steps() {
        let line = |id, y: f64| {
            let points = [Point::new(0.0, y), Point::new(100.0, y)];
            Arc::new(Node::path(NodeId(id), PathData::single(SubPath::polyline(&points, false)), Appearance::default()))
        };
        let keys = [line(1, 0.0), line(2, 50.0)];
        assert_eq!(most_blend_steps_at(&keys, &smooth(), 1.0, KeyPlacing::Turned), [1000]);
    }

    /// Filled lines are measured by their length across themselves, so stretching only the distance between them
    /// gives them more steps. Bars keep theirs, because their width is stretched along with the distance.
    #[test]
    fn filled_keys_without_a_width_count_the_steps_of_an_uneven_scale() {
        use vectorcraft_color::Paint;

        let filled = |id, path| Arc::new(Node::path(NodeId(id), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
        // Ten points long and 30 pt apart, upright and level.
        let upright = |id, x: f64| filled(id, PathData::single(SubPath::polyline(&[Point::new(x, 0.0), Point::new(x, 10.0)], false)));
        let level = |id, y: f64| filled(id, PathData::single(SubPath::polyline(&[Point::new(0.0, y), Point::new(10.0, y)], false)));
        let bar = |id, x: f64| filled(id, shapes::rectangle(Rect::new(x, 0.0, x + 2.0, 10.0)));
        let (across, down) = (Affine::scale_non_uniform(10.0, 1.0), Affine::scale_non_uniform(1.0, 10.0));
        let spec = smooth();
        for (keys, by, unplaced, made, most) in [
            ([upright(1, 0.0), upright(2, 30.0)], across, 2, 29, 1000),
            ([level(1, 0.0), level(2, 30.0)], down, 2, 29, 1000),
            ([bar(1, 0.0), bar(2, 30.0)], across, 14, 14, 14),
        ] {
            assert_eq!(blend_steps(&keys, &spec), [unplaced]);
            assert_eq!(blend_steps(&placed(&keys, by), &spec), [made]);
            let counted = [KeyPlacing::Even, KeyPlacing::Uneven].map(|placing| most_blend_steps_at(&keys, &spec, 10.0, placing));
            assert_eq!(counted, [[unplaced], [most]]);
        }
    }

    #[test]
    fn same_color_bars_keep_their_steps_when_scaled_down() {
        use vectorcraft_color::Paint;

        let bar = |id, y| {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, y, 100.0, y + 4.0)), look))
        };
        let keys = [bar(1, 0.0), bar(2, 60.0)];
        let spec = smooth();
        assert_eq!(blend_steps(&placed(&keys, Affine::scale(0.5)), &spec), [14]);
        for placing in [KeyPlacing::Even, KeyPlacing::Uneven] {
            assert_eq!(most_blend_steps_at(&keys, &spec, 0.5, placing), [14]);
        }
    }

    #[test]
    fn uneven_scaling_bounds_steps_when_scaled_height_counts_as_zero() {
        use vectorcraft_color::Paint;

        let bar = |id, y| {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, y, 100.0, y + 1.5e-9)), look))
        };
        let keys = [bar(1, 0.0), bar(2, 1e-6)];
        let spec = smooth();
        let even = blend_steps(&placed(&keys, Affine::scale(0.5)), &spec)[0];
        let uneven = blend_steps(&placed(&keys, Affine::scale_non_uniform(2e-11, 0.5)), &spec)[0];
        let most = most_blend_steps_at(&keys, &spec, 0.5, KeyPlacing::Uneven)[0];
        assert!(even < uneven && uneven <= most, "{even} even, {uneven} uneven, {most} counted");
    }

    /// A lone anchor point far from the shapes in its key, which the key's box leaves out, does not make the
    /// key count as larger than it is.
    #[test]
    fn keys_with_a_lone_anchor_point_count_the_most_steps() {
        let key = |id, x: f64, point: Option<Point>| {
            let mut path = shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));
            path.subpaths.extend(point.map(|p| SubPath::polyline(&[p], false)));
            Arc::new(Node::path(NodeId(id), path, Appearance::default()))
        };
        let far = Some(Point::new(5000.0, 5000.0));
        let counted = [None, far].map(|p| most_blend_steps_at(&[key(1, 0.0, p), key(2, 200.0, p)], &smooth(), 1.0, KeyPlacing::Turned)[0]);
        assert_eq!(counted[1], 1000);
        assert!((19..30).contains(&counted[0]), "{} steps", counted[0]);
    }

    #[test]
    fn shaper_keys_with_retained_sources_have_no_known_outline() {
        let path = |id, bounds| Arc::new(Node::path(NodeId(id), shapes::rectangle(bounds), Appearance::default()));
        let source = path(1, Rect::new(-500.0, -500.0, 500.0, 500.0));
        let face = path(2, Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut shaper = Node::group(NodeId(3), vec![source, face]);
        assert!(Outline::of(&shaper).is_some());
        shaper.extras_mut().shaper = Some(Box::default());
        assert!(Outline::of(&shaper).is_none());
    }

    /// Small keys of two colors make more steps when their boxes grow as they turn, up to one for each level.
    #[test]
    fn smooth_color_counts_the_steps_that_the_larger_box_of_turned_keys_allows() {
        let bar = |id, color| {
            let look = Appearance::basic(vectorcraft_color::Paint::solid(color), vectorcraft_color::Paint::None, 0.0);
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(-5.0, -1.0, 5.0, 1.0)), look))
        };
        let keys = placed(&[bar(1, Color::BLACK), bar(2, Color::WHITE)], rotate_deg(45.0));
        let spec = smooth();
        let made = blend_steps(&keys, &spec)[0];
        let flat = blend_steps(&placed(&keys, rotate_deg(-45.0)), &spec)[0];
        assert!(made < flat, "{made} steps, {flat} when turned back");
        let most = most_blend_steps_at(&keys, &spec, 1.0, KeyPlacing::Turned)[0];
        let distance = color_distance(&keys[0], &keys[1], spec.rings).unwrap();
        assert!(most >= flat && most < level_steps(distance) as usize);
        assert_eq!(most_blend_steps_at(&keys, &spec, 1.0, KeyPlacing::Uneven), [made]);
    }

    #[test]
    fn smooth_color_counts_strokes_that_gain_a_miter_after_non_uniform_placement() {
        use vectorcraft_color::Paint;

        let key = |id, color| {
            let points = [Point::new(-0.15, 2.0), Point::ORIGIN, Point::new(0.15, 2.0)];
            let look = Appearance::basic(Paint::None, Paint::solid(color), 2.0);
            let path = Node::path(NodeId(id), PathData::single(SubPath::polyline(&points, false)), look);
            Arc::new(Node::group(NodeId(id + 2), vec![Arc::new(path)]))
        };
        let keys = [key(1, Color::BLACK), key(2, Color::WHITE)];
        let spec = smooth();
        let distance = color_distance(&keys[0], &keys[1], spec.rings).unwrap();
        let placed = placed(&keys, Affine::scale_non_uniform(1.0, 0.6));
        let made = blend_steps(&placed, &spec)[0];
        assert!(made > blend_steps(&keys, &spec)[0]);
        for placing in [KeyPlacing::Uneven, KeyPlacing::Turned] {
            let count = most_blend_steps_at(&keys, &spec, 1.0, placing)[0];
            assert_eq!(count, level_steps(distance) as usize);
            assert!(made <= count);
        }
    }

    #[test]
    fn smooth_color_bounds_the_steps_of_enlarged_keys_with_unscaled_strokes() {
        use vectorcraft_color::Paint;

        let square = |id, x| {
            let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 8.0);
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 2.0, 2.0)), look))
        };
        let keys = [square(1, 0.0), square(2, 30.0)];
        let spec = smooth();
        // The painted width grows from 10 to 12 pt while the horizontal spacing grows from 30 to 60 pt.
        let unplaced = blend_steps(&keys, &spec)[0];
        let most = most_blend_steps_at(&keys, &spec, 2.0, KeyPlacing::Uneven)[0];
        for by in [Affine::scale(2.0), Affine::scale_non_uniform(2.0, 1.0)] {
            let made = blend_steps(&placed(&keys, by), &spec)[0];
            assert!(unplaced < made && made <= most, "{unplaced} unplaced, {made} placed, {most} counted");
        }
    }

    #[test]
    fn smooth_color_bounds_the_steps_of_shrunk_keys_with_unscaled_strokes() {
        use vectorcraft_color::Paint;

        let square = |id, x, color| {
            let look = Appearance::basic(Paint::None, Paint::solid(color), 8.0);
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 2.0, 2.0)), look))
        };
        let spec = smooth();
        let scale = 0.125;
        for (color, gap) in [(Color::WHITE, 20.0), (Color::BLACK, 240.0)] {
            let keys = [square(1, 0.0, Color::BLACK), square(2, gap, color)];
            for (placing, by) in [(KeyPlacing::Even, Affine::IDENTITY), (KeyPlacing::Turned, rotate_deg(45.0))] {
                let shrunk = placed(&keys, by * Affine::scale(scale));
                let made = blend_steps(&shrunk, &spec)[0];
                let most = most_blend_steps_at(&keys, &spec, scale, placing)[0];
                assert!(made <= most, "{made} steps, {most} counted with {color:?}, {placing:?}");
            }
        }
    }

    /// A blend with too many steps in all makes more of them between its far keys when it is scaled down, because
    /// the pairs of near keys then ask for fewer.
    #[test]
    fn a_pair_counts_the_steps_that_smaller_art_leaves_it() {
        let square = |id, x: f64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default()));
        // 101 pairs 2,000 pt apart, and 100 pairs 500 pt apart.
        let mut at = 0.0;
        let mut keys = vec![square(1, 0.0)];
        for k in 0..201_u32 {
            at += if k % 2 == 0 { 2000.0 } else { 500.0 };
            keys.push(square(2 + u64::from(k), at));
        }
        let spec = BlendSpec { spacing: BlendSpacing::Distance(1.0), ..BlendSpec::default() };
        let small = blend_steps(&placed(&keys, Affine::scale(0.5)), &spec);
        let large = blend_steps(&keys, &spec);
        assert!(large[0] < small[0], "{} and {} steps", large[0], small[0]);
        let most = most_blend_steps_at(&keys, &spec, 1.0, KeyPlacing::Even);
        assert_eq!(most.len(), small.len());
        for (made, most) in small.iter().zip(&most) {
            assert!(made <= most, "{made} steps, {most} counted");
        }

        // A set number of steps is the same at any scale, and is lowered as the blend lowers it.
        let set = BlendSpec { spacing: BlendSpacing::Steps(1000), ..BlendSpec::default() };
        assert_eq!(most_blend_steps_at(&keys, &set, 1.0, KeyPlacing::Turned), blend_steps(&keys, &set));
    }
}
