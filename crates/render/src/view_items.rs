//! The view items, paths made into guides and template layers, that a frame leaves out: View › Hide
//! Guides and View › Hide Template on screen, and both kinds in exports and thumbnails. The box of a
//! Rasterize image is measured without the ones its frame leaves out
//! ([`ViewItems::measure_without`]).

use std::cell::Cell;

use vectorcraft_doc::Node;

/// The kinds of view items that a frame leaves out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ViewItems {
    pub(crate) templates: bool,
    pub(crate) guides: bool,
}

/// What is measured on this thread: the view items left out, and how many more objects
/// [`ViewItems::charge`] admits.
type Measuring = Option<(ViewItems, u64)>;

// Not carried: one drawing sets it and reads it, on one thread.
thread_local! {
    static MEASURING: Cell<Measuring> = const { Cell::new(None) };
}

impl ViewItems {
    /// Exports and thumbnails leave out both kinds.
    pub(crate) const EXPORT: Self = Self { templates: true, guides: true };

    /// The view items that a frame drawn with `opts` leaves out.
    pub(crate) fn left_out(opts: &crate::RenderOptions) -> Self {
        Self { templates: opts.skip_templates || opts.hide_templates, guides: opts.skip_templates || opts.hide_guides }
    }

    /// Is `n` itself one of these view items?
    pub(crate) fn hold(self, n: &Node) -> bool {
        n.hidden_by_view(self.templates, self.guides)
    }

    /// The view items that the measurement on this thread leaves out ([`Self::measure_without`]).
    pub(crate) fn now() -> Option<Self> {
        MEASURING.get().map(|(items, _)| items)
    }

    /// Does the measurement on this thread leave out `n` itself?
    pub(crate) fn leave_out(n: &Node) -> bool {
        Self::now().is_some_and(|items| items.hold(n))
    }

    /// Measure without these view items on this thread until the guard returned is dropped. The
    /// measurement can evaluate as many objects as the one around it has left, at most
    /// [`crate::effects::SYMBOL_ART_MAX_NODES`].
    pub(crate) fn measure_without(self) -> Measurement {
        let left = MEASURING.get().map_or(crate::effects::SYMBOL_ART_MAX_NODES, |(_, left)| left);
        Measurement(MEASURING.replace(Some((self, left))))
    }

    /// Measure with every view item on this thread until the guard returned is dropped.
    pub(crate) fn measure_all() -> Measurement {
        Measurement(MEASURING.replace(None))
    }

    /// Charge `objects` evaluated objects to the measurement on this thread. False when it has no
    /// room for them, and from then on for any others.
    pub(crate) fn charge(objects: u64) -> bool {
        let Some((items, left)) = MEASURING.get() else { return false };
        let after = left.checked_sub(objects);
        MEASURING.set(Some((items, after.unwrap_or(0))));
        after.is_some()
    }
}

/// While alive: art on this thread is measured without some view items, or with all of them. Once
/// dropped, as before it, less the objects charged to it.
#[must_use]
pub(crate) struct Measurement(Measuring);

impl Drop for Measurement {
    fn drop(&mut self) {
        let left = MEASURING.get().map(|(_, left)| left);
        MEASURING.set(self.0.map(|(items, before)| (items, left.unwrap_or(before))));
    }
}
