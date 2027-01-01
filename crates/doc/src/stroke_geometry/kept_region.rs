//! The areas that the outlines of strokes paint, kept from the last time they were made.

use std::hash::{DefaultHasher, Hash, Hasher};

use craft_geom::PathData;
use kurbo::{BezPath, PathEl, Point};

use crate::kept_results::{KeptResults, path_bytes};

/// The most bytes that [`REGIONS`] holds of outlines and their areas.
const BUDGET: usize = 64 << 20;

static REGIONS: KeptResults<BezPath, PathData> = KeptResults::new(BUDGET);

// Not carried: only tests read it.
thread_local! {
    /// [`regions_made`] of this thread.
    static REGIONS_MADE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many areas [`kept_region`] has made on this thread because it did not have them, including those it
/// made again after they were removed to make room.
pub fn regions_made() -> u64 {
    REGIONS_MADE.get()
}

/// The area that the stroke outline `outline` paints as one clean path, as [`craft_pathops::stroke_region`]
/// makes it. The latest areas are given again without making them again.
#[must_use]
pub fn kept_region(outline: &BezPath) -> PathData {
    REGIONS.get_or_make(key_of(outline), |from| from == outline, || make(outline), || outline.clone())
}

/// The area of `outline`, and the bytes that copies of both take.
fn make(outline: &BezPath) -> (PathData, usize) {
    REGIONS_MADE.set(REGIONS_MADE.get() + 1);
    let region = craft_pathops::stroke_region(std::slice::from_ref(outline));
    let bytes = size_of_val(outline.elements()) + path_bytes(&region);
    (region, bytes)
}

/// A hash of `outline`.
fn key_of(outline: &BezPath) -> u64 {
    let mut hash = DefaultHasher::new();
    for el in outline.elements() {
        let (kind, points): (u8, [Point; 3]) = match *el {
            PathEl::MoveTo(p) => (0, [p; 3]),
            PathEl::LineTo(p) => (1, [p; 3]),
            PathEl::QuadTo(a, p) => (2, [a, p, p]),
            PathEl::CurveTo(a, b, p) => (3, [a, b, p]),
            PathEl::ClosePath => (4, [Point::ZERO; 3]),
        };
        kind.hash(&mut hash);
        points.map(|p| (p.x.to_bits(), p.y.to_bits())).hash(&mut hash);
    }
    hash.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two bars that cross.
    const CROSS: &str = "M0 10H40V14H0ZM18 0H22V30H18Z";

    fn outline(d: &str) -> BezPath {
        BezPath::from_svg(d).unwrap()
    }

    /// The area of `d`, and how many areas were made for it.
    fn region(d: &str) -> (PathData, u64) {
        let before = regions_made();
        let region = kept_region(&outline(d));
        (region, regions_made() - before)
    }

    #[test]
    fn an_outline_is_cleaned_up_once() {
        let (first, made) = region(CROSS);
        assert_eq!(made, 1);
        assert_eq!(first, craft_pathops::stroke_region(&[outline(CROSS)]));
        assert_eq!(first.subpaths.len(), 1, "the bars are one area");
        assert_eq!(region(CROSS), (first.clone(), 0));
        let (moved, made) = region("M1 10H41V14H1ZM19 0H23V30H19Z");
        assert_eq!(made, 1);
        assert_ne!(moved, first);
        assert_eq!(region(CROSS), (first, 0));
    }

    /// An area that is empty, as that of an outline too complex to unite, is kept as well.
    #[test]
    fn an_empty_area_is_made_once() {
        let line = "M0 0L10 0Z";
        assert_eq!(region(line), (PathData::default(), 1));
        assert_eq!(region(line), (PathData::default(), 0));
    }

    /// Every coordinate, and what joins the points, is in the hash.
    #[test]
    fn the_hash_tells_outlines_apart() {
        let curve = "M0 0C1 2 3 4 5 6Z";
        let others = ["M1 0C1 2 3 4 5 6Z", "M0 0C2 2 3 4 5 6Z", "M0 0C1 2 3 5 5 6Z", "M0 0C1 2 3 4 5 7Z", "M0 0C1 2 3 4 5 6", "M0 0L1 2L3 4L5 6Z"];
        for other in others {
            assert_ne!(key_of(&outline(other)), key_of(&outline(curve)), "{other}");
        }
        assert_ne!(key_of(&outline("M0 0L1 2Z")), key_of(&outline("M0 0M1 2Z")));
        assert_eq!(key_of(&outline(curve)), key_of(&outline(curve)));
    }
}
