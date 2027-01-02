//! Observe a placement refusal while rendering an entire bitmap without giving
//! each selected part of the bitmap a new expansion allowance.

use std::cell::RefCell;

use craft_geom::{Affine, Rect};

#[derive(Clone)]
pub(crate) struct Observed {
    areas: Vec<Rect>,
    first_hit: Option<u64>,
    uncertain: bool,
    document_space: bool,
    region: Option<RootRegion>,
}

#[derive(Clone, Copy)]
struct RootRegion {
    inverse: Affine,
    area: Rect,
}

thread_local! {
    static OBSERVED: RefCell<Option<Observed>> = const { RefCell::new(None) };
}

/// An export can move part of its preparation to a deep-stack thread.
pub(crate) fn snapshot() -> Option<Observed> {
    OBSERVED.with_borrow(Clone::clone)
}

pub(crate) fn restore(observed: Option<Observed>) {
    OBSERVED.set(observed);
}

/// Draw the bitmap normally, and report whether an actual nested-placement
/// refusal touched any of its selected regions (in final output pixel space).
/// Only the first intersecting refusal is needed; no per-placement storage is
/// retained. A refusal whose reach is unknown counts wherever this bitmap prints.
pub fn with_refusal_areas<T>(areas: Vec<Rect>, draw: impl FnOnce() -> T) -> (T, bool) {
    observe(areas, false, draw)
}

/// Observe actual refused placements during whole-document preparation. Areas
/// are in document coordinates; each root region rendered by the preparation
/// supplies its own output transform. Shared art is drawn with its normal
/// allowance, not cropped to the selected pages.
pub fn with_refusal_regions<T>(areas: Vec<Rect>, draw: impl FnOnce() -> T) -> (T, bool) {
    observe(areas, true, draw)
}

fn observe<T>(areas: Vec<Rect>, document_space: bool, draw: impl FnOnce() -> T) -> (T, bool) {
    struct Restore(Option<Observed>);
    impl Drop for Restore {
        fn drop(&mut self) {
            OBSERVED.set(self.0.take());
        }
    }
    let _restore = Restore(OBSERVED.replace(Some(Observed { areas, first_hit: None, uncertain: false, document_space, region: None })));
    let result = draw();
    let hit = OBSERVED.with_borrow(|observed| observed.as_ref().is_some_and(|o| o.first_hit.is_some()));
    (result, hit)
}

/// Bind a root render region to its output-pixel coordinates for a document
/// observer. A nested renderer (such as a pattern tile) retains its enclosing
/// root region; uncertain effects count only if that root region is selected.
pub(crate) fn with_region_view<T>(view: Affine, pixels: Rect, draw: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            if self.0 {
                OBSERVED.with_borrow_mut(|observed| {
                    if let Some(o) = observed {
                        o.region = None;
                    }
                });
            }
        }
    }
    let installed = OBSERVED.with_borrow_mut(|observed| {
        let Some(o) = observed.as_mut().filter(|o| o.document_space && o.region.is_none()) else { return false };
        let inverse = view.inverse();
        o.region = Some(RootRegion { inverse, area: inverse.transform_rect_bbox(pixels) });
        true
    });
    let _restore = Restore(installed);
    draw()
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
        let hit = if o.document_space {
            if let Some(region) = o.region {
                let bounds = bounds.map(|b| region.inverse.transform_rect_bbox(b));
                o.areas.iter().any(|area| {
                    let selected = area.intersect(region.area);
                    selected.area() > 0.0 && bounds.is_none_or(|b| b.intersect(selected).area() > 0.0)
                })
            } else {
                // A non-region draw has no document-coordinate transform.
                true
            }
        } else {
            o.areas.iter().any(|area| bounds.is_none_or(|b| b.intersect(*area).area() > 0.0))
        };
        if hit {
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

#[test]
fn document_observer_maps_each_root_raster_and_ignores_off_page_refusals() {
    let page = Rect::new(0.0, 0.0, 100.0, 100.0);
    let pixels = Rect::new(0.0, 0.0, 200.0, 200.0);
    let elsewhere = Affine::scale(2.0) * Affine::translate((-1000.0, 0.0));
    assert!(
        !with_refusal_regions(vec![page], || {
            with_region_view(elsewhere, pixels, || with_uncertain_reach(|| record(|| None, 1)));
        })
        .1
    );
    // The same raster spans both pages. Only the placement whose actual
    // refused pixels map to the selected sheet counts.
    let shared = Rect::new(0.0, 0.0, 2200.0, 200.0);
    let view = Affine::scale(2.0);
    assert!(
        !with_refusal_regions(vec![page], || {
            with_region_view(view, shared, || record(|| Some(Rect::new(2020.0, 20.0, 2050.0, 50.0)), 1));
        })
        .1
    );
    assert!(
        with_refusal_regions(vec![page], || {
            with_region_view(elsewhere, pixels, || record(|| None, 1));
            with_region_view(view, shared, || record(|| Some(Rect::new(20.0, 20.0, 50.0, 50.0)), 2));
        })
        .1
    );
}

#[test]
fn document_observer_can_follow_preparation_to_another_thread() {
    let page = Rect::new(0.0, 0.0, 100.0, 100.0);
    assert!(
        with_refusal_regions(vec![page], || {
            let saved = snapshot();
            let finished = std::thread::spawn(move || {
                restore(saved);
                with_region_view(Affine::IDENTITY, page, || record(|| Some(page), 1));
                snapshot()
            })
            .join()
            .unwrap();
            restore(finished);
        })
        .1
    );
}
