//! The regions that outlines cut each other into, kept while a job flattens art with the same outlines several
//! times. The plates of a separated job hold the same outlines in other colors.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use craft_geom::FillRule;
use craft_pathops::{Region, Shape, regions, regions_within};
use vectorcraft_doc::kept_results::{KeptResults, Room, path_bytes};

/// The most bytes of outlines and their regions that are kept while a [`RegionRoom`] is held.
const BUDGET: usize = 256 << 20;

/// What regions are made from, with the limit for their number.
type Outlines = (Vec<Shape>, Option<usize>);

/// Regions in the order they were made, or `None` when there are more than the limit.
type Regions = Option<Arc<Vec<Region>>>;

static REGIONS: KeptResults<Outlines, Regions> = KeptResults::only_in_room(BUDGET);

/// Keeps the regions that are made while it is held, up to 256 MB with the outlines they are made from. Those
/// that do not fit are made again each time. Nothing is kept once the last of these is dropped.
#[derive(Debug)]
pub struct RegionRoom {
    _room: Room<'static, Outlines, Regions>,
}

impl RegionRoom {
    /// Room for regions until this is dropped.
    #[must_use]
    pub fn take() -> Self {
        Self { _room: REGIONS.room() }
    }
}

#[cfg(any(test, feature = "test-access"))]
thread_local! {
    /// [`regions_made`] of this thread.
    static REGIONS_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many times the regions of some outlines were made on this thread because they were not kept.
#[cfg(any(test, feature = "test-access"))]
pub fn regions_made() -> usize {
    REGIONS_MADE.get()
}

/// The regions of `shapes` ([`regions`]), or `None` when there are more than `limit`. They are made once for
/// all that ask for them while a [`RegionRoom`] is held.
pub(crate) fn kept_regions(shapes: &[Shape], limit: Option<usize>) -> Regions {
    let same = |(from, within): &Outlines| *within == limit && from.as_slice() == shapes;
    REGIONS.get_or_make(key_of(shapes, limit), same, || make(shapes, limit), || (shapes.to_vec(), limit))
}

/// The regions of `shapes`, and the bytes that they and a copy of `shapes` take.
fn make(shapes: &[Shape], limit: Option<usize>) -> (Regions, usize) {
    #[cfg(any(test, feature = "test-access"))]
    REGIONS_MADE.set(REGIONS_MADE.get() + 1);
    let made = match limit {
        Some(limit) => regions_within(shapes, limit),
        None => Some(regions(shapes)),
    };
    let region_list_bytes = made.as_ref().map_or(0, |all| all.capacity().saturating_mul(size_of::<Region>()));
    let bytes = shapes
        .iter()
        .map(|s| size_of::<Shape>().saturating_add(path_bytes(&s.path)))
        .chain(made.iter().flatten().map(|r| path_bytes(&r.path).saturating_add(r.sources.capacity().saturating_mul(size_of::<usize>()))))
        .fold(region_list_bytes, usize::saturating_add);
    (made.map(Arc::new), bytes)
}

/// A hash of `shapes` and `limit`.
fn key_of(shapes: &[Shape], limit: Option<usize>) -> u64 {
    let mut hash = DefaultHasher::new();
    limit.hash(&mut hash);
    for shape in shapes {
        (shape.rule == FillRule::EvenOdd, shape.key, shape.path.subpaths.len()).hash(&mut hash);
        for sp in &shape.path.subpaths {
            (sp.closed, sp.anchors.len()).hash(&mut hash);
            for a in sp.anchors.iter() {
                ([a.p, a.h_in, a.h_out].map(|p| (p.x.to_bits(), p.y.to_bits())), a.kind).hash(&mut hash);
            }
        }
    }
    hash.finish()
}

#[cfg(test)]
mod tests {
    use craft_geom::{AnchorKind, Rect, SubPath, shapes};

    use super::*;

    fn square(x: f64, rule: FillRule, key: u64) -> Shape {
        Shape::new(shapes::rectangle(Rect::new(x, 3.0625, x + 10.0, 13.0625)), rule, key)
    }

    /// The regions of `shapes`, and how many times regions were made for them.
    fn made(shapes: &[Shape], limit: Option<usize>) -> (Regions, usize) {
        let before = regions_made();
        let regions = kept_regions(shapes, limit);
        (regions, regions_made() - before)
    }

    /// While room is held, the regions of the same outlines are made once, also when there are more than the
    /// limit. Those of other outlines, rules, paints or limits are made apart and take no place of theirs. Without
    /// room, all are made each time.
    #[test]
    fn the_regions_of_the_same_outlines_are_made_once() {
        let both = [square(7.125, FillRule::NonZero, 1), square(12.125, FillRule::NonZero, 2)];
        let (regions, times) = made(&both, None);
        let mut of: Vec<Vec<usize>> = regions.iter().flat_map(|all| all.iter()).map(|r| r.sources.clone()).collect();
        of.sort_unstable();
        assert_eq!((of, times), (vec![vec![0], vec![0, 1], vec![1]], 1));
        assert_eq!(made(&both, None), (regions.clone(), 1), "before the room");

        let room = RegionRoom::take();
        assert_eq!([made(&both, None), made(&both, None)], [(regions.clone(), 1), (regions.clone(), 0)]);
        assert_eq!([made(&both, Some(2)), made(&both, Some(2))], [(None, 1), (None, 0)], "more than the limit");
        assert_eq!([made(&both, Some(3)), made(&both, Some(3))], [(regions.clone(), 1), (regions.clone(), 0)], "as many as the limit");

        let changed = |change: fn(&mut SubPath)| {
            let mut first = both[0].clone();
            change(&mut first.path.subpaths[0]);
            first
        };
        let others = [
            ("moved", square(7.25, FillRule::NonZero, 1)),
            ("by the other rule", square(7.125, FillRule::EvenOdd, 1)),
            ("in another paint", square(7.125, FillRule::NonZero, 3)),
            ("open", changed(|sp| sp.closed = false)),
            ("with a smooth anchor", changed(|sp| sp.anchors[0].kind = AnchorKind::Smooth)),
        ];
        for (what, other) in others {
            let shapes = [other, both[1].clone()];
            let (regions, times) = made(&shapes, None);
            assert_eq!((regions.as_ref().map(|all| all.len()), times), (Some(3), 1), "{what}");
            assert_eq!(made(&shapes, None), (regions, 0), "{what}, again");
        }
        assert_eq!(made(&both, None), (regions.clone(), 0), "after all others");

        drop(room);
        assert_eq!(made(&both, None), (regions, 1), "after the room");
    }
}
