//! Observe a placement refusal while rendering an entire bitmap without giving
//! each selected part of the bitmap a new expansion allowance.

use std::cell::RefCell;

use craft_geom::Rect;

struct Observed {
    areas: Vec<Rect>,
    first_hit: Option<u64>,
    uncertain: bool,
}

thread_local! {
    static OBSERVED: RefCell<Option<Observed>> = const { RefCell::new(None) };
}

/// Draw the bitmap normally, and report whether an actual nested-placement
/// refusal touched any of its selected regions (in final output pixel space).
/// Only the first intersecting refusal is needed; no per-placement storage is
/// retained. A refusal whose reach is unknown counts wherever this bitmap prints.
pub fn with_refusal_areas<T>(areas: Vec<Rect>, draw: impl FnOnce() -> T) -> (T, bool) {
    struct Restore(Option<Observed>);
    impl Drop for Restore {
        fn drop(&mut self) {
            OBSERVED.set(self.0.take());
        }
    }
    let _restore = Restore(OBSERVED.replace(Some(Observed { areas, first_hit: None, uncertain: false })));
    let result = draw();
    let hit = OBSERVED.with_borrow(|observed| observed.as_ref().is_some_and(|o| o.first_hit.is_some()));
    (result, hit)
}

/// A temporary raster has its own output coordinates or can spread its
/// source pixels. A refusal here is conservatively attributed to the bitmap.
pub(crate) fn with_uncertain_reach<T>(draw: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            OBSERVED.with_borrow_mut(|observed| {
                if let Some(o) = observed {
                    o.uncertain = self.0;
                }
            });
        }
    }
    let before = OBSERVED.with_borrow_mut(|observed| observed.as_mut().is_some_and(|o| std::mem::replace(&mut o.uncertain, true)));
    let _restore = Restore(before);
    draw()
}

pub(super) fn record(bounds: impl FnOnce() -> Option<Rect>, counter: u64) {
    OBSERVED.with_borrow_mut(|observed| {
        let Some(o) = observed else { return };
        if o.first_hit.is_some() || o.areas.is_empty() {
            return;
        }
        let bounds = if o.uncertain { None } else { bounds() };
        if o.areas.iter().any(|area| bounds.is_none_or(|b| b.intersect(*area).area() > 0.0)) {
            o.first_hit = Some(counter);
        }
    });
}

/// A rejected band or speculative raster can discard a refusal with its
/// drawing. Do not retain that observation in the enclosing bitmap.
pub(super) fn rollback(counter: u64) {
    OBSERVED.with_borrow_mut(|observed| {
        if let Some(o) = observed
            && o.first_hit.is_some_and(|hit| hit > counter)
        {
            o.first_hit = None;
        }
    });
}

#[test]
fn counts_only_intersecting_refusals_that_survive_a_draw() {
    let page = Rect::new(0.0, 0.0, 100.0, 100.0);
    let out = Rect::new(120.0, 0.0, 150.0, 20.0);
    let inside = Rect::new(80.0, 0.0, 120.0, 20.0);
    assert!(!with_refusal_areas(vec![page], || record(|| Some(out), 1)).1);
    assert!(with_refusal_areas(vec![page], || record(|| Some(inside), 1)).1);
    assert!(
        !with_refusal_areas(vec![page], || {
            record(|| Some(inside), 1);
            rollback(0);
            record(|| Some(out), 1);
        })
        .1
    );
    assert!(with_refusal_areas(vec![page], || record(|| None, 2)).1);
    assert!(!with_refusal_areas(vec![], || record(|| None, 2)).1);
    assert!(with_refusal_areas(vec![page], || with_uncertain_reach(|| record(|| Some(out), 2))).1);
    assert!(
        !with_refusal_areas(vec![page], || {
            with_uncertain_reach(|| record(|| Some(out), 2));
            rollback(1);
            record(|| Some(out), 2);
        })
        .1
    );
}
