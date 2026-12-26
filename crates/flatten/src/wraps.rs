//! The text wrap options of art that takes the place of several objects.

use std::sync::Arc;

use vectorcraft_doc::text::{MAX_TAKEN_WRAP, wrap_members, wrap_outline_units};
use vectorcraft_doc::{Node, NodeKind, TextWrap};

/// Whether type looks for wrap objects inside `n`: only groups and layers hold any.
pub fn holds_objects(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
}

/// The options type runs around `n` itself with. A layer has none.
fn own_wrap(n: &Node) -> Option<TextWrap> {
    n.extras().wrap.filter(|_| !n.is_layer())
}

/// Whether `n` is a wrap object that type runs around.
pub fn is_wrap_object(n: &Node) -> bool {
    own_wrap(n).is_some()
}

/// Calls `f` with the visible wrap objects in `n` that type runs around: `n` itself, or the
/// outermost ones in its groups and layers.
fn each_wrap_object<'a>(n: &'a Node, f: &mut impl FnMut(&'a Node)) {
    if !n.visible {
        return;
    }
    if is_wrap_object(n) {
        f(n);
    } else if holds_objects(n) {
        n.children().into_iter().flatten().for_each(|c| each_wrap_object(c, f));
    }
}

/// Whether type runs around `n` or something in it.
pub fn shows_wrap_object(n: &Node) -> bool {
    n.visible && (is_wrap_object(n) || (holds_objects(n) && n.children().into_iter().flatten().any(|c| shows_wrap_object(c))))
}

/// The options that every wrap object in `art` has. `None` when they differ or there is no wrap
/// object.
pub fn shared_by_wrap_objects<'a>(art: impl IntoIterator<Item = &'a Node>) -> Option<TextWrap> {
    let (mut first, mut same) = (None, true);
    for n in art {
        each_wrap_object(n, &mut |w| same &= *first.get_or_insert(w.extras().wrap) == w.extras().wrap);
    }
    first.flatten().filter(|_| same)
}

/// Whether type runs around all of the region that clipping path `n` clips to: around `n` itself,
/// around each of its members that clip, or around one of them when `n` clips to where they overlap,
/// which lies in each.
pub fn wraps_clip_region(n: &Node) -> bool {
    wraps_clip_part(n, n.clips_by_overlap())
}

/// [`wraps_clip_region`] of a clipping path or part of one. Only the members of a clipping path as a
/// whole can clip to their `overlap`: groups inside it clip to all of theirs.
fn wraps_clip_part(n: &Node, overlap: bool) -> bool {
    if !n.visible || is_wrap_object(n) || !holds_objects(n) {
        return n.visible && is_wrap_object(n);
    }
    let children = n.children().map(Vec::as_slice).unwrap_or_default();
    if n.clips() {
        return children.first().is_some_and(|c| wraps_clip_part(c, overlap));
    }
    let mut wraps = children.iter().filter(|c| c.visible && c.has_clip_shapes()).map(|c| wraps_clip_part(c, false));
    if overlap { wraps.any(|w| w) } else { wraps.reduce(|all, w| all && w).unwrap_or(false) }
}

/// How much the outlines that type takes from the wrap objects in `art` hold, in anchors and
/// subpaths.
pub fn wrapped_units<'a>(art: impl IntoIterator<Item = &'a Node>) -> usize {
    let mut units = 0usize;
    for n in art {
        each_wrap_object(n, &mut |w| units = units.saturating_add(wrap_outline_units(w)));
    }
    units
}

/// The most anchors and subpaths that the pieces of a group have for type to run around their joined
/// area. Past it, layout takes the box of the group without a negative offset, or one piece of it
/// with Invert Wrap. The groups that type in one frame runs around share the work of joining, so
/// layout can do the same for a smaller group next to others.
const MAX_JOINED_UNITS: usize = 800;

/// Whether a group of `pieces` keeps the options `wrap` of sources whose outlines hold
/// `source_units` anchors and subpaths. Pieces with more than the sources and [`MAX_TAKEN_WRAP`] do
/// not, nor do pieces that type would not run into, or inside, as it does with the sources.
pub fn pieces_keep(wrap: TextWrap, pieces: &[Arc<Node>], source_units: usize) -> bool {
    let units = pieces.iter().fold(0usize, |sum, n| sum.saturating_add(wrap_outline_units(n)));
    let joins = || units <= MAX_JOINED_UNITS || pieces.iter().map(|n| wrap_members(n).len()).sum::<usize>() < 2;
    units <= source_units.max(MAX_TAKEN_WRAP) && (!(wrap.invert || wrap.offset < 0.0) || joins())
}

pub fn holds_wrap(n: &Node) -> bool {
    n.extras().wrap.is_some() || n.children().into_iter().flatten().any(|c| holds_wrap(c))
}

/// Gives `n` the options `wrap`, or none, and takes those of everything in it.
pub fn set_wrap_alone(n: &mut Node, wrap: Option<TextWrap>) {
    if holds_wrap(n) {
        clear_wraps(n);
    }
    if wrap.is_some() {
        n.extras_mut().wrap = wrap;
    }
}

fn clear_wraps(n: &mut Node) {
    if n.extras().wrap.is_some() {
        n.extras_mut().wrap = None;
    }
    for c in n.children_mut().into_iter().flatten().filter(|c| holds_wrap(c)) {
        clear_wraps(Arc::make_mut(c));
    }
}

/// Gives `plain`, the art that `source` is drawn as, the options type runs around `source` with.
/// Nothing in it has any: type does not run around the objects in the symbol of an instance.
pub fn carry_wrap(source: &Node, plain: &mut Node) {
    set_wrap_alone(plain, own_wrap(source));
}
