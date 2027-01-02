//! The Control bar's Transform Each switch ([`ToolContext::transform_key_object_each`]) in the drags
//! of the Selection tool's bounding box and of the transform tools: they measure by the key object, and
//! `keyObjectEach` of `object.transform` and `object.setBounds` transforms each other selected object as
//! much about its own center. A drag that copies, or that transforms pattern tiles alone, acts on the
//! selection as one, about the box of the whole selection.

use vectorcraft_doc::Selection;
use vectorcraft_doc::hit::transform_each_key;

use super::{
    Affine, Handle, NodeId, OrientedBox, Point, Rect, ToolContext, Value, box_size_params, json, remembered, rotate_pivot, selection_bounds,
    selection_box, selection_page_box,
};

/// The key object that a transform drag of the selection measures by: the switch is on and the selection
/// has a key object to measure by ([`transform_each_key`]).
pub fn transform_key(cx: &ToolContext) -> Option<NodeId> {
    if !cx.transform_key_object_each || cx.selection.key.is_none() {
        return None;
    }
    remembered(cx, |m| &mut m.transform_key, || transform_each_key(cx.doc, cx.selection))
}

/// What `measure` gives with `key` alone selected.
pub(crate) fn by_key<T>(cx: &ToolContext, key: NodeId, measure: impl FnOnce(&ToolContext) -> T) -> T {
    let selection = Selection { objects: vec![key], ..Selection::default() };
    measure(&ToolContext { selection: &selection, preview_memo: None, ..*cx })
}

/// What `measure` gives with the switch off, for what acts on the selection as one.
pub(crate) fn as_one<T>(cx: &ToolContext, measure: impl FnOnce(&ToolContext) -> T) -> T {
    match transform_key(cx) {
        Some(_) => measure(&ToolContext { transform_key_object_each: false, preview_memo: None, ..*cx }),
        None => measure(cx),
    }
}

/// [`selection_bounds`] of what a transform drag measures: of the key object with [`transform_key`].
pub(crate) fn transform_selection_bounds(cx: &ToolContext) -> Option<Rect> {
    match transform_key(cx) {
        Some(key) => remembered(cx, |m| &mut m.key_bounds, || by_key(cx, key, selection_bounds)),
        None => selection_bounds(cx),
    }
}

/// [`selection_page_box`] of what a transform drag measures: of the key object with [`transform_key`].
pub(crate) fn transform_page_box(cx: &ToolContext) -> Option<Rect> {
    match transform_key(cx) {
        Some(key) => remembered(cx, |m| &mut m.key_page_box, || by_key(cx, key, selection_page_box)),
        None => selection_page_box(cx),
    }
}

/// [`selection_box`] of what a transform drag measures, which the Selection tool shows its handles on: of
/// the key object with [`transform_key`].
pub fn transform_selection_box(cx: &ToolContext) -> Option<OrientedBox> {
    match transform_key(cx) {
        Some(key) => remembered(cx, |m| &mut m.key_oriented, || by_key(cx, key, selection_box)),
        None => selection_box(cx),
    }
}

/// [`transform_selection_box`] while the canvas shows it, as [`super::shown_box`] is for the selection's.
pub(crate) fn shown_transform_box(cx: &ToolContext) -> Option<OrientedBox> {
    // Smart connectors show their own handles in place of the box.
    (cx.show_bbox && cx.selection.anchors.is_empty() && !crate::connector_edit::only_connectors(cx.doc, cx.selection))
        .then(|| transform_selection_box(cx))
        .flatten()
}

/// A press on the key object's box ([`transform_key`]), which decides for the whole drag: the selection an
/// Alt drag previews is its copies, without a key object.
#[derive(Clone, Copy, Debug)]
pub(super) struct EachDrag {
    key: NodeId,
    /// The box of the whole selection.
    whole: OrientedBox,
    /// The point a rotation of the whole selection turns it about.
    pivot: Point,
}

impl EachDrag {
    /// The press at `cx`, or `None` where the drag transforms the selection as one.
    pub(super) fn begin(cx: &ToolContext) -> Option<Self> {
        let key = transform_key(cx)?;
        let whole = as_one(cx, selection_box)?;
        Some(Self { key, whole, pivot: rotate_pivot(cx, &whole) })
    }

    /// The params of the `object.setBounds` that gives the key object's box the size of `rect`
    /// ([`box_size_params`]).
    pub(super) fn size_params(&self, cx: &ToolContext, rect: Rect, reference: usize) -> Value {
        by_key(cx, self.key, |cx| box_size_params(cx, rect, reference))
    }

    /// `m`, a drag of `handle` of the key object's box, for the selection as one: the opposite handle of the
    /// whole selection's box stays in place, or its center with `from_center`.
    pub(super) fn about_whole(&self, m: Affine, handle: Handle, from_center: bool) -> Affine {
        let rect = self.whole.rect;
        about(self.whole.to_doc() * if from_center { rect.center() } else { handle.opposite().pos(rect) }, m)
    }

    /// The rotation `m` about [`Self::pivot`].
    pub(super) fn turned_whole(&self, m: Affine) -> Affine {
        about(self.pivot, m)
    }

    /// The point a rotation turns about, for the marks of a drag that acts on the selection as one.
    pub(super) fn pivot(&self) -> Point {
        self.pivot
    }
}

/// `m` without its move, about `fixed`.
fn about(fixed: Point, m: Affine) -> Affine {
    let fixed = fixed.to_vec2();
    Affine::translate(fixed) * m.with_translation(craft_geom::Vec2::ZERO) * Affine::translate(-fixed)
}

/// Sets `keyObjectEach` in `params`, the transform of a drag on the key object's box.
pub(crate) fn mark_each(params: &mut Value) {
    params["keyObjectEach"] = json!(true);
}
