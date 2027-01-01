//! The latest results of the Offset Path effect. Drawing an object makes its geometry once to measure
//! it and once more to paint it, and a dialog's preview asks again for values it showed before.

use std::hash::{DefaultHasher, Hash, Hasher};

use craft_geom::{FillRule, PathData};
use craft_pathops::{Join, PathOpsError};
use vectorcraft_doc::kept_results::{self, KeptResults, Room, path_bytes};

/// The most bytes that [`KEPT`] holds of paths and their offsets. The results used least recently make
/// room for new ones.
const BUDGET: usize = 64 << 20;

/// What a path is offset by.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Values {
    /// The rule that tells what the closed subpaths fill.
    pub(crate) rule: FillRule,
    /// The offset in points. Positive grows, negative insets.
    pub(crate) delta: f64,
    /// The shape of outer corners.
    pub(crate) join: Join,
    /// The longest miter, as a multiple of the offset, before a [`Join::Miter`] corner is beveled.
    pub(crate) miter_limit: f64,
}

/// The offset of a path and a flag, or why the path can't be offset. The flag is false when the
/// outline of what the rule fills was found but could not be offset, so the path was offset as it is.
/// Copies of a path share its anchors.
pub(super) type Made = Result<(PathData, bool), PathOpsError>;

/// Offsets with the path and the values they were made from.
static KEPT: KeptResults<(PathData, Values), Made> = KeptResults::new(BUDGET);

/// Keeps more Offset Path results (256 MB instead of 64 MB) while it is held, so that the results made ahead for a
/// preview of many objects are all there when it draws. The results over the usual size go when the next one is made
/// after the last of these was dropped.
#[derive(Debug)]
pub struct OffsetRoom {
    _room: Room<'static, (PathData, Values), Made>,
}

impl OffsetRoom {
    /// Room for more results until this is dropped.
    #[must_use]
    pub fn take() -> Self {
        Self { _room: KEPT.room() }
    }
}

#[cfg(any(test, feature = "work-count"))]
thread_local! {
    /// The results made on this thread because [`KEPT`] did not have them.
    pub(crate) static OFFSETS_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A hash of `path` and `values`. Two of them with the same hash are told apart by comparing them.
fn key_of(path: &PathData, values: Values) -> u64 {
    let mut hash = DefaultHasher::new();
    let Values { rule, delta, join, miter_limit } = values;
    (rule == FillRule::EvenOdd, delta.to_bits(), miter_limit.to_bits()).hash(&mut hash);
    std::mem::discriminant(&join).hash(&mut hash);
    for sp in &path.subpaths {
        (sp.closed, sp.anchors.len()).hash(&mut hash);
        for a in sp.anchors.iter() {
            [a.p, a.h_in, a.h_out].map(|p| (p.x.to_bits(), p.y.to_bits())).hash(&mut hash);
        }
    }
    hash.finish()
}

/// What `make` makes of `path` offset by `values`, or what it made of the same path and values before.
/// `make` runs without the lock: threads that ask for the same result at once each make it.
pub(super) fn kept_or(path: &PathData, values: Values, make: impl FnOnce() -> Made) -> Made {
    let make = || {
        #[cfg(any(test, feature = "work-count"))]
        OFFSETS_MADE.set(OFFSETS_MADE.get() + 1);
        let result = make();
        let bytes = path_bytes(path) + result.as_ref().map_or(0, |(offset, _)| path_bytes(offset));
        kept_results::Made { from: (path.clone(), values), result, bytes }
    };
    KEPT.get_or_make(key_of(path, values), |(p, v)| *v == values && p == path, make)
}

#[cfg(test)]
mod tests {
    use kurbo::Rect;

    use super::*;

    const VALUES: Values = Values { rule: FillRule::NonZero, delta: 2.0, join: Join::Miter, miter_limit: 4.0 };

    fn square(x: f64) -> PathData {
        craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0))
    }

    /// A result is given again for the same path and values only, also when it is an error.
    #[test]
    fn a_result_is_only_given_for_its_own_path_and_values() {
        let deeper = Values { delta: 3.0, ..VALUES };
        let asked = [(square(500.0), VALUES), (square(500.0), deeper), (square(501.0), VALUES)];
        let results = [Ok((square(1.0), true)), Ok((square(2.0), false)), Err(PathOpsError::TooComplex)];
        for ((path, values), result) in asked.iter().zip(&results) {
            assert_eq!(kept_or(path, *values, || result.clone()), *result);
        }
        for ((path, values), result) in asked.iter().zip(&results) {
            let again = kept_or(path, *values, || Err(PathOpsError::NonFinite));
            assert_eq!(again, *result, "{values:?}");
        }
    }

    /// Every value of the effect, and every coordinate of the path, is in the hash.
    #[test]
    fn the_hash_tells_values_and_paths_apart() {
        let mut handle = square(0.0);
        handle.subpaths[0].anchors[1].h_out.y += 1.0;
        let mut open = square(0.0);
        open.subpaths[0].closed = false;
        let others = [
            (square(0.0), Values { rule: FillRule::EvenOdd, ..VALUES }),
            (square(0.0), Values { delta: -2.0, ..VALUES }),
            (square(0.0), Values { join: Join::Round, ..VALUES }),
            (square(0.0), Values { miter_limit: 5.0, ..VALUES }),
            (square(1.0), VALUES),
            (handle, VALUES),
            (open, VALUES),
        ];
        let own = key_of(&square(0.0), VALUES);
        for (path, values) in others {
            assert_ne!(key_of(&path, values), own, "{values:?} {path:?}");
        }
        assert_eq!(key_of(&square(0.0), VALUES), own);
    }
}
