//! Type that an envelope bends, as the one object a 3D effect builds its faces from. The bent art is
//! a group of outlines ([`vectorcraft_doc::NodeExtras::bent_type`]): one for the characters of each
//! run, one for the type's own fills and strokes below them and one for those above. Outside an
//! envelope a 3D effect takes all of them as one outline ([`super::profile`]) in one paint
//! ([`super::solid_paints`]), and here they are joined the same way. The art of the type's inline
//! graphics stays beside the joined outline.

use std::sync::Arc;

use craft_geom::{FillRule, PathData, SubPath};
use vectorcraft_doc::{Appearance, AppearanceItem, BentType, Node, NodeKind};

use super::is_container;

/// The deepest nesting of groups and layers looked through for bent type.
const MAX_DEPTH: usize = 64;

/// `n` with each shown group of bent type in it, `n` itself included, as one object ([`one_object`]).
/// `None` when nothing in it changes. A clipping path clips by the flat outlines and stays as it is.
pub(crate) fn joined(n: &Node) -> Option<Node> {
    joined_at(n, 0)
}

fn joined_at(n: &Node, depth: usize) -> Option<Node> {
    if let Some(BentType::Outlines { own_paint }) = n.extras().bent_type {
        return one_object(n, own_paint);
    }
    if depth > MAX_DEPTH || !(is_container(n) || n.clips()) {
        return None;
    }
    let mut out: Option<Node> = None;
    let clip = n.clipping_path_index();
    for (index, c) in n.children()?.iter().enumerate() {
        if !c.visible || Some(index) == clip {
            continue;
        }
        let Some(one) = joined_at(c, depth + 1) else { continue };
        if let Some(slot) = out.get_or_insert_with(|| n.clone()).children_mut().and_then(|children| children.get_mut(index)) {
            *slot = Arc::new(one);
        }
    }
    out
}

/// `n`, the outlines of bent type, as one object with its id, effects and transparency. Type with
/// `own_paint` outlines painted by its own fills and strokes becomes a path of every outline with
/// those fills and strokes. Where Distort Appearance or Distort Pattern Fills made the only one of
/// them art of its own, the group keeps that art alone. Other type becomes a group of one path in the
/// paint of its first painted outline, so that the effects on it are given no stroke, as the type
/// gives them none. With inline graphics, the result is a group in each case, with their art above
/// that of the letters. It then also names the fills and strokes of the type, which its effects are
/// given. `None` when no single paint covers every outline: an own outline is missing, one of two is
/// art of its own, or the only one is and the type has a painted frame, or the first painted
/// characters are pattern tiles.
fn one_object(n: &Node, own_paint: usize) -> Option<Node> {
    let children = n.children()?;
    let own: Vec<&Arc<Node>> = children.iter().filter(|c| c.extras().bent_type == Some(BentType::OwnPaint)).collect();
    if own.len() < own_paint {
        return None;
    }
    let graphics: Vec<Arc<Node>> = children.iter().filter(|c| c.extras().inline_art).cloned().collect();
    let beside_graphics = |letters: Node| std::iter::once(Arc::new(letters)).chain(graphics.iter().cloned()).collect::<Vec<_>>();
    let mut out = n.clone();
    unmark(&mut out);
    if own.iter().any(|c| c.path_data().is_none()) {
        let framed = children.iter().any(|c| c.extras().bent_type == Some(BentType::Frame));
        let [only] = own.as_slice() else { return None };
        if framed {
            return None;
        }
        let mut art = Node::clone(only);
        unmark(&mut art);
        *out.children_mut()? = beside_graphics(art);
        return Some(out);
    }
    let subpaths: Vec<SubPath> = children.iter().flat_map(|c| outline_of(c)).collect();
    if subpaths.is_empty() {
        return None;
    }
    let path = PathData::new(subpaths);
    let shape = |items: Vec<AppearanceItem>| crate::group::shape_node(n.id, path, FillRule::NonZero, Appearance { items, ..Default::default() });
    let items: Vec<AppearanceItem> = own.iter().flat_map(|c| c.appearance.items.iter().cloned()).collect();
    if items.iter().any(crate::paints) {
        out.appearance.contents_index = None;
        if graphics.is_empty() {
            out.extras_mut().type_outlines = false;
            out.kind = shape(vec![]).kind;
        } else {
            out.kind = NodeKind::Group { children: beside_graphics(shape(items.clone())), clip: false };
        }
        out.appearance.items = items;
    } else {
        *out.children_mut()? = beside_graphics(shape(first_paints(children)?));
    }
    Some(out)
}

/// Take the marks of bent type and of an object's flat pieces off `n`.
fn unmark(n: &mut Node) {
    if let Some(extras) = n.extras_if_any() {
        extras.bent_type = None;
        extras.object_pieces = false;
    }
}

/// Is `c`, in the art of bent type, an inline graphic or a piece of a bent image (a bitmap glyph)? Neither is a
/// part of the outline of the letters, here and outside an envelope ([`super::profile`]).
fn is_left_out(c: &Node) -> bool {
    c.extras().inline_art || c.extras().warp_piece
}

/// The subpaths of `c`, one of the outlines of bent type, after the geometry effects on it. A clip group,
/// the tiles of a pattern fill, gives the path that clips it, which is the outline the tiles fill. Art
/// that [`is_left_out`] gives none.
fn outline_of(c: &Node) -> Vec<SubPath> {
    fn add(c: &Node, out: &mut Vec<SubPath>) {
        if is_left_out(c) {
            return;
        }
        if c.path_data().is_some() {
            super::walk_type_shapes(c, &mut |_, path| {
                // The fills and strokes of one outline, taken apart, repeat it.
                if !out.ends_with(&path.subpaths) {
                    out.extend(path.subpaths.iter().cloned());
                }
            });
            return;
        }
        let clip = c.clipping_path().map(std::slice::from_ref);
        let shown = clip.or_else(|| c.children().map(Vec::as_slice)).unwrap_or_default();
        shown.iter().for_each(|c| add(c, out));
    }
    let mut out = vec![];
    add(c, &mut out);
    out
}

/// The painting fills and strokes of the first of `outlines` that has one, or `None` when that
/// outline holds pattern tiles. Art that [`is_left_out`] has none and is no tile.
fn first_paints(outlines: &[Arc<Node>]) -> Option<Vec<AppearanceItem>> {
    /// Puts the first paints in `c` in `first` when it is empty. Returns whether `c` holds tiles.
    fn look(c: &Node, first: &mut Vec<AppearanceItem>) -> bool {
        if is_left_out(c) {
            return false;
        }
        if first.is_empty() && c.path_data().is_some() {
            super::walk_type_shapes(c, &mut |c, path| {
                if first.is_empty() && !path.is_empty() {
                    *first = c.appearance.items.iter().filter(|i| crate::paints(i)).cloned().collect();
                }
            });
        }
        c.children().into_iter().flatten().fold(c.clips(), |tiles, c| look(c, first) || tiles)
    }
    for c in outlines {
        let mut first = vec![];
        if look(c, &mut first) {
            return None;
        }
        if !first.is_empty() {
            return Some(first);
        }
    }
    Some(vec![])
}
