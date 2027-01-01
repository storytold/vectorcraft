//! The regions that outlines cut each other into, kept from the last time they were made. The plates of a
//! separated job hold the same outlines in other colors.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use craft_geom::FillRule;
use craft_pathops::{Region, Shape, regions, regions_within};
use vectorcraft_doc::kept_results::{KeptResults, Room, path_bytes};

/// The byte budget for outlines and their regions when no [`RegionRoom`] is held.
const BUDGET: usize = 64 << 20;

/// What regions are made from, with the limit for their number.
type Outlines = (Vec<Shape>, Option<usize>);

/// Regions in the order they were made, or `None` when there are more than the limit.
type Regions = Option<Arc<Vec<Region>>>;

static REGIONS: KeptResults<Outlines, Regions> = KeptResults::new_preserving_entries_with_room(BUDGET);

/// Raises the budget from 64 MB to 256 MB while held. New regions that do not fit are returned without
/// keeping them, so later plates can reuse the regions already in the store.
#[derive(Debug)]
pub struct RegionRoom {
    room: Option<Room<'static, Outlines, Regions>>,
}

impl RegionRoom {
    /// Room for more regions until this is dropped.
    #[must_use]
    pub fn take() -> Self {
        Self { room: Some(REGIONS.room()) }
    }
}

impl Drop for RegionRoom {
    fn drop(&mut self) {
        drop(self.room.take());
        REGIONS.trim();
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

/// The regions of `shapes` ([`regions`]), or `None` when there are more than `limit`. The latest ones are
/// given again without making them again.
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
                [a.p, a.h_in, a.h_out].map(|p| (p.x.to_bits(), p.y.to_bits())).hash(&mut hash);
            }
        }
    }
    hash.finish()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use craft_geom::{Rect, shapes};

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

    /// The regions of the same outlines are made once, also when there are more than the limit, and those of
    /// other outlines, rules, paints or limits are made apart.
    #[test]
    fn the_regions_of_the_same_outlines_are_made_once() {
        let both = [square(7.125, FillRule::NonZero, 1), square(12.125, FillRule::NonZero, 2)];
        let (regions, times) = made(&both, None);
        let of: BTreeSet<Vec<usize>> = regions.iter().flat_map(|all| all.iter()).map(|r| r.sources.clone()).collect();
        assert_eq!((of, times), (BTreeSet::from([vec![0], vec![0, 1], vec![1]]), 1));
        assert_eq!(made(&both, None), (regions.clone(), 0));

        assert_eq!([made(&both, Some(2)), made(&both, Some(2))], [(None, 1), (None, 0)], "more than the limit");
        assert_eq!([made(&both, Some(3)), made(&both, Some(3))], [(regions.clone(), 1), (regions, 0)], "as many as the limit");

        let [first, second] = both;
        let others = [
            ("moved", square(7.25, FillRule::NonZero, 1)),
            ("by the other rule", square(7.125, FillRule::EvenOdd, 1)),
            ("in another paint", square(7.125, FillRule::NonZero, 3)),
            ("open", {
                let mut open = first;
                open.path.subpaths[0].closed = false;
                open
            }),
        ];
        for (what, other) in others {
            let shapes = [other, second.clone()];
            let (regions, times) = made(&shapes, None);
            assert_eq!((regions.as_ref().map(|all| all.len()), times), (Some(3), 1), "{what}");
            assert_eq!(made(&shapes, None), (regions, 0), "{what}, again");
        }
    }
}
