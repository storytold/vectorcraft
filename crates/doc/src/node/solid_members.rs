//! How many objects a 3D effect on a live object is asked to build solids from, counted from the object as
//! it is, before the live object is evaluated.

use std::sync::Arc;

use super::{Node, NodeKind};
use crate::{BlendSpacing, Document, RepeatKind};

/// The most members a 3D effect on a group, or on an object whose art it resolves, builds solids from.
pub const MAX_THREE_D_MEMBERS: usize = 4096;

/// The deepest nesting of objects that are counted.
const MAX_DEPTH: usize = 64;

/// The fewest objects that a 3D effect counts of `members`, `depth` levels into the contents of a live
/// object, once that is evaluated, and whether each member leaves at least one. Counting stops past
/// [`MAX_THREE_D_MEMBERS`]. Members that may leave none are not counted: hidden ones, guides, those with
/// effects of their own or that paint nothing, type, symbol instances, clipping paths and compound shapes
/// with paint of their own, and those nested more than 64 levels deep. `placed` is whether `members` are
/// the source of a repeat or the keys of a blend, whose copies can be turned or scaled: only Specified
/// Steps blends keep their steps then, and a Repeater, laid out again, isn't counted.
pub fn fewest_solid_members(doc: Option<&Document>, members: &[Arc<Node>], depth: usize, placed: bool) -> (usize, bool) {
    let (mut fewest, mut every) = (0usize, true);
    for n in members {
        let counted = n.visible && !n.is_guide() && !super::shown_image::has_visible_effects(n) && depth <= MAX_DEPTH;
        let here = if counted { fewest_of(doc, n, depth, placed) } else { 0 };
        fewest = fewest.saturating_add(here);
        every &= here > 0;
        if fewest > MAX_THREE_D_MEMBERS {
            break;
        }
    }
    (fewest, every)
}

/// [`fewest_solid_members`] for the visible object `n` without effects.
fn fewest_of(doc: Option<&Document>, n: &Node, depth: usize, placed: bool) -> usize {
    let inside = |members: &[Arc<Node>], placed| fewest_solid_members(doc, members, depth + 1, placed);
    match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => usize::from(n.appearance.items.iter().any(super::shown_image::paints)),
        NodeKind::Repeat(r) => match (&r.kind, inside(r.repeated(), true)) {
            // A Repeater may place one source at a time.
            (RepeatKind::Repeater(_), (_, true)) if !placed => r.instances(doc),
            (RepeatKind::Repeater(_), _) | (_, (0, _)) => 0,
            (_, (each, _)) => r.instances(doc).saturating_mul(each),
        },
        NodeKind::Blend { children, spec } => {
            let (keys, every) = inside(children, true);
            let keeps_steps = !placed || matches!(spec.spacing, BlendSpacing::Steps(_));
            if !every || !keeps_steps || keys > MAX_THREE_D_MEMBERS {
                return keys;
            }
            crate::blend::blend_steps(children, spec).into_iter().fold(keys, usize::saturating_add)
        }
        // Each patch gives at least one piece.
        NodeKind::Mesh(m) if m.is_valid() => (m.rows as usize).saturating_mul(m.cols as usize),
        NodeKind::Envelope { content: members, .. } | NodeKind::Intertwine { children: members } => inside(members, placed).0,
        // The clipping path is no object of its own.
        _ if n.clips() => {
            let members = n.children().map(Vec::as_slice).unwrap_or_default();
            let (below, above) = members.split_at(n.clipping_path_index().unwrap_or_default());
            inside(below, placed).0.saturating_add(inside(above.get(1..).unwrap_or_default(), placed).0)
        }
        // Its members can leave no area.
        _ if super::shown_image::builds_area(n) => 0,
        // A Shaper group's original shapes are not drawn.
        NodeKind::Group { .. } | NodeKind::Layer { .. } => inside(n.editing_children(), placed).0,
        _ => 0,
    }
}

impl Node {
    /// Does this live object hold more objects than a 3D effect on it builds solids from
    /// ([`MAX_THREE_D_MEMBERS`])? The effect counts the keys and steps of a blend and the copies of a
    /// repeat before it evaluates them, and the objects that they leave after that, of which the fewest are
    /// counted here ([`fewest_solid_members`]). The effects of the object itself are applied later.
    pub(crate) fn passes_solid_members(&self, doc: Option<&Document>) -> bool {
        let made = match &self.kind {
            NodeKind::Blend { children, spec } => crate::blend::blend_steps(children, spec).into_iter().fold(children.len(), usize::saturating_add),
            NodeKind::Repeat(r) => r.instances(doc),
            _ => 0,
        };
        made > MAX_THREE_D_MEMBERS || fewest_of(doc, self, 0, false) > MAX_THREE_D_MEMBERS
    }
}
