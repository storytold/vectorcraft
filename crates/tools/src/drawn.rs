//! The anchors, handles and mesh points of objects where the canvas draws them, and the `drawn`
//! param that sends an edit of them in those coordinates. A blend can draw a key turned or away
//! from where it is stored ([`vectorcraft_doc::hit::drawn_object`]); the tools pick and drag the
//! points the user sees, and the engine takes them back to where the key is stored.

use std::borrow::Cow;

use craft_geom::{Affine, Anchor, PathData, SubPath};
use serde_json::{Value, json};
use vectorcraft_doc::hit::{drawn_object, drawn_transform};
use vectorcraft_doc::{Document, Node, NodeId};

use crate::ToolContext;

#[cfg(test)]
thread_local! {
    /// How many objects [`drawn_part`] has read on this thread.
    pub(crate) static OBJECT_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What `f` reads from object `id` of `doc` as the canvas draws it.
pub(crate) fn drawn_part<T: Clone>(doc: &Document, id: NodeId, f: impl for<'n> Fn(&'n Node) -> Option<Cow<'n, T>>) -> Option<Cow<'_, T>> {
    #[cfg(test)]
    OBJECT_READS.with(|n| n.set(n.get() + 1));
    match drawn_object(doc, id)? {
        Cow::Borrowed(n) => f(n),
        Cow::Owned(n) => f(&n).map(|part| Cow::Owned(part.into_owned())),
    }
}

/// The path of object `id` ([`Node::path_data`]) where the canvas draws it.
pub(crate) fn path(doc: &Document, id: NodeId) -> Option<Cow<'_, PathData>> {
    drawn_part(doc, id, |n| n.path_data().map(Cow::Borrowed))
}

/// Subpath `si` of object `id` where the canvas draws it.
pub(crate) fn subpath(doc: &Document, id: NodeId, si: usize) -> Option<Cow<'_, SubPath>> {
    match path(doc, id)? {
        Cow::Borrowed(pd) => pd.subpaths.get(si).map(Cow::Borrowed),
        Cow::Owned(mut pd) => (si < pd.subpaths.len()).then(|| Cow::Owned(pd.subpaths.swap_remove(si))),
    }
}

/// The path whose anchors the anchor tools edit ([`Node::anchor_path`]) where the canvas draws it.
pub(crate) fn anchor_path(doc: &Document, id: NodeId) -> Option<Cow<'_, PathData>> {
    drawn_part(doc, id, Node::anchor_path)
}

/// Anchor `ai` of subpath `si` of object `id`, a path or type on a path, where the canvas draws it.
pub(crate) fn anchor(doc: &Document, id: NodeId, si: usize, ai: usize) -> Option<Anchor> {
    anchor_path(doc, id)?.subpaths.get(si)?.anchors.get(ai).copied()
}

/// `params` of an edit of the objects `ids`, whose points or offset are where the canvas draws
/// them, with `drawn` set when a blend draws one of them away from where it is stored. A preview
/// runs on the document as the interaction began, so that document decides.
pub(crate) fn on_canvas(cx: &ToolContext, ids: impl IntoIterator<Item = NodeId>, mut params: Value) -> Value {
    let doc = cx.interaction_doc.unwrap_or(cx.doc);
    if ids.into_iter().any(|id| drawn_transform(doc, id) != Affine::IDENTITY) {
        params["drawn"] = json!(true);
    }
    params
}
