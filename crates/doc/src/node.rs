//! Document nodes.

use std::sync::Arc;

use craft_geom::corners::cut_corners;
use craft_geom::shapes::{self, CornerKind};
use craft_geom::{Affine, BezPath, FillRule, PathData, Point, Rect, Shape};
use serde::{Deserialize, Serialize};
use vectorcraft_color::{BlendMode, Color, Paint};

use crate::appearance::Appearance;
use crate::live::{BlendSpec, EnvelopeKind, GradientMesh, Outliner};
use crate::pattern::RepeatSpec;
use crate::symbols::{SYMBOL_SQUARE, SymbolBoxes};
use crate::text::TextObject;

mod attributes;
mod changed;
mod clip;
mod clip_live;
mod extras;
mod ids;
mod kind;
mod live_shape;
mod opacity;
mod ops;
mod shown_image;
mod solid_members;
mod wire;

pub(crate) use ops::presized_bezpath;

pub use attributes::{
    ForeignAttribute, ImageMap, MAX_SVG_SCRIPTS, MAX_TAG_TEXT, MAX_TAGS, ObjectAttributes, ObjectTag, SVG_EVENTS, attribute_copies,
};
#[cfg(test)]
pub(crate) use changed::{COUNTERPART_LOOKUPS, COUNTERPARTS_LISTED};
pub use changed::{changed_nodes, changed_nodes_where};
pub use clip::{ClipArea, ClipHooks, ClipPaint, ClipShapes, Intersector, Uniter};
pub use extras::{BentType, ClipPaintBounds, Extras, ExtrasMut, HiddenTextPaint, ImageMarks, NodeExtras, ShapeSource, WovenPart};
pub use ids::{LAYER_COLORS, LayerColor, NodeId};
pub use kind::{ImageObject, MAX_BUFFERED_VALUES, NodeKind, with_buffered_value_budget};
pub(crate) use kind::{TaggedKind, deserialize_tagged_kind};
pub use live_shape::{LiveShape, RepeaterExtent, Scaling, ellipse_arc_with_anchors};
pub use opacity::{ChangedMasks, Knockout, MaskId, OpacityMask, whiten};
pub use ops::{Clipped, SnappedArt, TransformedMasks, clipping_path_in, flattens, keeps_gradient_fit, split_clipping_path};
pub(crate) use ops::{MaskChange, held_guides, map_held, shared_box, strip_held, three_d};
pub(crate) use shown_image::Looked;
pub use solid_members::{MAX_THREE_D_MEMBERS, fewest_solid_members};
use wire::NodeWire;
pub(crate) use wire::counted_list;
pub(crate) use wire::with_separate_node_budget;
pub use wire::{MAX_READ_NODES, SAVE_LIMITS, with_node_budget, with_node_budget_in_chunks};

fn yes() -> bool {
    true
}
fn one() -> f32 {
    1.0
}

/// One object in the tree. Children are `Arc`s so documents share structure between undo states.
///
/// What most objects have is kept inline; what few have is in [`NodeExtras`], allocated only for
/// the objects that have any of it: every undo step of an edit copies the nodes it changed, so a
/// small node is a cheap step. Files keep the flat field list either way: a node is written field
/// by field from where each lives, and read through a flat `NodeWire`.
#[derive(Debug, Deserialize)]
#[serde(from = "NodeWire")]
pub struct Node {
    pub id: NodeId,
    pub name: Option<String>,
    pub visible: bool,
    pub locked: bool,
    pub opacity: f32,
    pub blend: BlendMode,
    pub isolate: bool,
    /// Knockout Group: whether a container's children knock each other out (see [`Knockout`]).
    pub knockout: Knockout,
    /// Opacity & Mask Define Knockout Shape: inside a knockout group, this object's opacity and
    /// opacity mask scale how much of the objects below it in the group it knocks out.
    pub knockout_shape: bool,
    pub appearance: crate::Shared<Appearance>,
    pub kind: NodeKind,
    /// The angle of the object's own axes, counter-clockwise degrees (0: square to the page): its
    /// bounding box and handles stand at this angle. Transforms turn it with the object (see
    /// [`crate::orient`]); Reset Bounding Box sets it back to 0.
    pub bbox_angle: f64,
    /// The rarely set parts, read with [`Node::extras`] and changed with [`Node::extras_mut`]
    /// (public so that `Node { opacity: 1.0, ..node }` works).
    pub extras: Extras,
}

#[cfg(test)]
thread_local! {
    /// How many nodes `==` read the fields of on this thread.
    pub(crate) static NODES_COMPARED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many nodes [`Node::transform`] transformed on this thread, descendants included.
    pub(crate) static NODES_TRANSFORMED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many nodes were copied on this thread. Members that a copy shares do not count.
    pub(crate) static NODES_CLONED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Written out and never inlined: a derived `clone` is `#[inline]`, so every codegen unit that copies
/// a node compiles this and the copies of all the node holds again.
impl Clone for Node {
    #[inline(never)]
    fn clone(&self) -> Self {
        #[cfg(test)]
        NODES_CLONED.with(|c| c.set(c.get() + 1));
        // Every field is named, so that a new one is not left out.
        let Self { id, name, visible, locked, opacity, blend, isolate, knockout, knockout_shape, appearance, kind, bbox_angle, extras } = self;
        Self {
            id: *id,
            name: name.clone(),
            visible: *visible,
            locked: *locked,
            opacity: *opacity,
            blend: *blend,
            isolate: *isolate,
            knockout: *knockout,
            knockout_shape: *knockout_shape,
            appearance: appearance.clone(),
            kind: kind.clone(),
            bbox_angle: *bbox_angle,
            extras: extras.clone(),
        }
    }
}

/// A node equals itself without its fields being read, so comparing two copies of a container
/// reads only the children that the copies do not share. Other nodes are equal when every field is.
impl PartialEq for Node {
    fn eq(&self, other: &Self) -> bool {
        if std::ptr::eq(self, other) {
            return true;
        }
        #[cfg(test)]
        NODES_COMPARED.with(|c| c.set(c.get() + 1));
        // Every field is named, so that a new one is not left out.
        let Self { id, name, visible, locked, opacity, blend, isolate, knockout, knockout_shape, appearance, kind, bbox_angle, extras } = self;
        *id == other.id
            && *name == other.name
            && *visible == other.visible
            && *locked == other.locked
            && *opacity == other.opacity
            && *blend == other.blend
            && *isolate == other.isolate
            && *knockout == other.knockout
            && *knockout_shape == other.knockout_shape
            && *appearance == other.appearance
            && *kind == other.kind
            && *bbox_angle == other.bbox_angle
            && *extras == other.extras
    }
}

#[cfg(test)]
mod tests;
