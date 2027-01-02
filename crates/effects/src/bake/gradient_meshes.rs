//! Finds the objects in a bake whose gradient strokes became meshes that a caller wants to know of.
//!
//! An envelope with Distort Appearance makes meshes of a gradient along or across a stroke. A caller that
//! gets only the baked document can't tell what the meshes lost, such as a link to a spot ink.

use std::cell::RefCell;

use vectorcraft_doc::color::Gradient;
use vectorcraft_doc::live::GradientMesh;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

/// Whether the meshes made of a stroke with this gradient count ([`finding_gradient_meshes`]).
pub type MeshTest = fn(&Document, &Gradient, &[GradientMesh]) -> bool;

struct Found {
    counts: MeshTest,
    objects: Vec<NodeId>,
}

// Not carried: one effect sets it and reads it, on one thread.
thread_local! {
    static FOUND: RefCell<Option<Found>> = const { RefCell::new(None) };
}

/// Runs `f` and gives with its result the objects that it baked with meshes of a gradient stroke that `counts`:
/// the outermost object that became other art, or a path by itself. Art that a bake drops doesn't count. Nested
/// runs and unwinding leave the objects of the run around them as they were.
pub fn finding_gradient_meshes<T>(counts: MeshTest, f: impl FnOnce() -> T) -> (T, Vec<NodeId>) {
    struct Restore(Option<Found>);
    impl Drop for Restore {
        fn drop(&mut self) {
            FOUND.set(self.0.take());
        }
    }
    let _outer = Restore(FOUND.replace(Some(Found { counts, objects: vec![] })));
    let made = f();
    (made, FOUND.take().map(|found| found.objects).unwrap_or_default())
}

/// Tells [`finding_gradient_meshes`] of the `meshes` made of a stroke of `n` with `gradient`.
pub(super) fn note(doc: Option<&Document>, n: &Node, gradient: &Gradient, meshes: &[GradientMesh]) {
    let counts = FOUND.with_borrow(|found| found.as_ref().map(|found| found.counts));
    if n.visible && counts.zip(doc).is_some_and(|(counts, doc)| counts(doc, gradient, meshes)) {
        push(n.id);
    }
}

/// How many objects are found so far.
pub(crate) fn mark() -> usize {
    FOUND.with_borrow(|found| found.as_ref().map_or(0, |found| found.objects.len()))
}

/// Forgets the objects found since [`mark`] gave `mark`.
pub(crate) fn drop_since(mark: usize) {
    FOUND.with_borrow_mut(|found| {
        if let Some(found) = found {
            found.objects.truncate(mark);
        }
    });
}

/// Puts `n` in the place of the objects found in its art since `mark`, or forgets them when `n` was not `baked`.
/// A group or layer without a look of its own shows its members where they are, so they stay.
pub(super) fn settle(mark: usize, n: &Node, baked: bool) {
    if self::mark() <= mark {
        return;
    }
    let plain = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && n.appearance.effects.is_empty() && n.appearance.items.is_empty();
    if baked && plain {
        return;
    }
    drop_since(mark);
    if baked {
        push(n.id);
    }
}

fn push(id: NodeId) {
    FOUND.with_borrow_mut(|found| {
        if let Some(found) = found {
            found.objects.push(id);
        }
    });
}
