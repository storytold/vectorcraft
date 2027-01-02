//! Keeps the gradients of objects that a command turns, slants, reflects or stretches where the effects draw them.

use std::sync::Arc;

use craft_geom::Affine;
use vectorcraft_doc::node::{flattens, keeps_gradient_fit};
use vectorcraft_doc::{Document, Node, NodeId, Scaling};
use vectorcraft_render::effects::PinnedArt;

use super::Session;

/// The objects that one command transforms, with their gradients pinned where their effects draw them.
///
/// A transform pins a fitted gradient to the box of its object. An effect that changes the shape, such as Offset Path,
/// fits the gradient to the box of the changed shape. So an object gets its gradients pinned here
/// ([`vectorcraft_render::effects::pinned_as_drawn`]) before a map that does not keep the fit. The previews of one drag
/// evaluate each object once ([`Self::of`]).
#[derive(Clone, Debug, Default)]
pub(crate) struct DrawnGradients {
    /// The snapshot of the interaction whose objects `made` has. `None` outside an interaction.
    from: Option<Arc<Document>>,
    made: PinnedArt,
}

#[cfg(test)]
thread_local! {
    /// How many objects were evaluated on this thread.
    static EVALUATED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many objects were evaluated on this thread to find where their effects draw the gradients.
#[cfg(test)]
pub(crate) fn drawn_gradients_evaluated() -> usize {
    EVALUATED.get()
}

/// Does a transform by `xf` with `sc` pin the fitted gradients of what it transforms?
fn pins_fitted(xf: Affine, sc: Scaling) -> bool {
    !keeps_gradient_fit(xf) && !(sc.keep_fit_when_flat && flattens(xf))
}

impl DrawnGradients {
    /// Returns the number of evaluated objects held for the next preview.
    #[cfg(test)]
    pub(crate) fn cached_objects(&self) -> usize {
        self.made.evaluated()
    }

    /// The gradients for a command that starts from the document as it is now. In an interaction whose document is still
    /// its snapshot, as in each preview, these are the ones that the preview before it found ([`Self::keep`]).
    pub(crate) fn of(s: &mut Session) -> Self {
        let Ok(st) = s.doc_mut() else { return Self::default() };
        let Some(it) = st.interaction.as_mut().filter(|it| Arc::ptr_eq(&st.doc, &it.doc)) else { return Self::default() };
        let kept = std::mem::take(&mut it.drawn_gradients);
        if kept.from.as_ref().is_some_and(|from| Arc::ptr_eq(from, &it.doc)) {
            return kept;
        }
        Self { from: Some(it.doc.clone()), made: PinnedArt::default() }
    }

    /// Leaves the gradients with the interaction for its next preview.
    pub(crate) fn keep(self, s: &mut Session) {
        if let Some(from) = &self.from
            && let Ok(st) = s.doc_mut()
            && let Some(it) = st.interaction.as_mut().filter(|it| Arc::ptr_eq(from, &it.doc))
        {
            it.drawn_gradients = self;
        }
    }

    /// The object `id` of `d`, ready for a transform by `xf` with `sc`. `objects` is Transform Objects: without it only
    /// patterns are transformed, and the gradients stay as they are.
    pub(crate) fn node<'d>(&mut self, d: &'d mut Document, id: NodeId, xf: Affine, sc: Scaling, objects: bool) -> Option<&'d mut Node> {
        let path = d.index_path(id)?;
        self.node_at(d, &path, xf, sc, objects)
    }

    /// [`Self::node`] for the object at index path `path`.
    pub(crate) fn node_at<'d>(&mut self, d: &'d mut Document, path: &[usize], xf: Affine, sc: Scaling, objects: bool) -> Option<&'d mut Node> {
        if objects && pins_fitted(xf, sc) { self.pinned_at(d, path) } else { d.node_mut_at(path) }
    }

    /// The object `id` of `d`, ready for a warp, which pins the fitted gradients whatever its map is.
    pub(crate) fn node_for_warp<'d>(&mut self, d: &'d mut Document, id: NodeId) -> Option<&'d mut Node> {
        let path = d.index_path(id)?;
        self.pinned_at(d, &path)
    }

    fn pinned_at<'d>(&mut self, d: &'d mut Document, path: &[usize]) -> Option<&'d mut Node> {
        let pinned = super::transform::node_arc(d, path).and_then(|n| self.pinned(d, &n));
        let n = d.node_mut_at(path)?;
        if let Some(pinned) = pinned {
            *n = Node::clone(&pinned);
        }
        Some(n)
    }

    /// `n`, of which the document `d` gets copies, ready for a transform of a copy by `xf` with `sc`. All copies of `n`
    /// take one evaluation.
    pub(crate) fn source(&mut self, d: &Document, n: &Arc<Node>, xf: Affine, sc: Scaling) -> Arc<Node> {
        if pins_fitted(xf, sc) { self.pinned(d, n).unwrap_or_else(|| n.clone()) } else { n.clone() }
    }

    /// [`Self::source`] for the object `id` of `d`.
    pub(crate) fn stored(&mut self, d: &Document, id: NodeId, xf: Affine, sc: Scaling) -> Option<Arc<Node>> {
        let n = super::transform::node_arc(d, &d.index_path(id)?)?;
        Some(self.source(d, &n, xf, sc))
    }

    /// Pins the gradients of `n`, which the document `d` need not hold, for a transform by `xf` with `sc`.
    pub(crate) fn pin(&mut self, d: &Document, n: &mut Node, xf: Affine, sc: Scaling) {
        if pins_fitted(xf, sc) {
            self.pin_for_warp(d, n);
        }
    }

    /// Pins the gradients of `n` for a warp, which pins the fitted ones whatever its map is.
    pub(crate) fn pin_for_warp(&mut self, d: &Document, n: &mut Node) {
        if let Some(pinned) = self.pinned(d, &Arc::new(n.clone())) {
            *n = Node::clone(&pinned);
        }
    }

    fn pinned(&mut self, d: &Document, n: &Arc<Node>) -> Option<Arc<Node>> {
        #[cfg(test)]
        let known = self.made.evaluated();
        let pinned = self.made.pinned(d, n);
        #[cfg(test)]
        EVALUATED.set(EVALUATED.get() + self.made.evaluated() - known);
        pinned
    }
}
