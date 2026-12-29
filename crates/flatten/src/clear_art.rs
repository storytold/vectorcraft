//! Art that draws nothing: objects, groups and sublayers at 0% opacity, and see-through paths made into
//! guides. Flattening does not count it as transparency, so it leaves the art below it as it is.

use std::borrow::Cow;

use super::analysis::{effects_mix_members, uses_hidden_members};
use super::apply::leave_out_unseen_art;
use super::{Arc, Document, Node, NodeId, NodeKind};

/// Whether `n` is at 0% opacity and removes no art below it. In a knockout group, or on a page that is one
/// (`in_knockout`), it removes that art at any opacity, unless its opacity and mask define its knockout
/// shape ([`Node::knockout_shape`]).
pub(super) fn draws_nothing(n: &Node, in_knockout: bool) -> bool {
    n.opacity <= 0.0 && (!in_knockout || n.knockout_shape)
}

/// Whether art at 0% opacity in `n` can change what `n` draws: `n` is no plain group or layer, its effects
/// use the shapes or the size of its members, or its own fills or strokes paint those shapes. Those of a
/// clip group or clipping layer paint the region of its clipping path instead. With `keeps_wraps`, whether
/// type wraps around the shapes of the members counts too.
fn uses_clear_members(n: &Node, keeps_wraps: bool) -> bool {
    (keeps_wraps && n.extras().wrap.is_some())
        || !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
        || uses_hidden_members(n)
        || n.extras().trace.is_some()
        || effects_mix_members(n)
        || (!n.clips() && n.appearance.paints_members())
}

/// Object `id` of `d` without the art in it that draws nothing, as an empty group when it draws nothing
/// itself. It stays whole where the groups, layers and live objects around it use the shapes of clear art.
/// With `keeps_wraps`, objects with text wrap options stay in it, and so does all in them.
pub(super) fn drawn_root(d: &Document, id: NodeId, keeps_wraps: bool) -> Option<Node> {
    let root = d.node(id)?;
    let mut knockout = d.page_knockout;
    for n in d.ancestry(id).into_iter().flatten().filter_map(|a| d.node(a)) {
        if draws_nothing(n, knockout) {
            return Some(Node::group(id, vec![]));
        }
        if n.id == id {
            break;
        }
        if uses_clear_members(n, keeps_wraps) {
            return Some(root.clone());
        }
        knockout = n.knocks_out(knockout);
    }
    Some(without_clear_members(root, knockout, keeps_wraps).unwrap_or_else(|| root.clone()))
}

/// `d` without the art in its layers that draws nothing, for output and for a report on it. Layers at the
/// top of the document that are hidden, templates or at 0% opacity stay as they are.
pub fn without_clear_art(d: &Document) -> Cow<'_, Document> {
    let draws = |l: &Node| l.visible && !l.is_template() && l.opacity > 0.0;
    let drawn = |l: &Arc<Node>| if draws(l) { without_clear_members(l, d.page_knockout, false) } else { None };
    let layers: Vec<Option<Node>> = d.layers.iter().map(drawn).collect();
    if layers.iter().all(Option::is_none) {
        return Cow::Borrowed(d);
    }
    let mut out = d.clone();
    for (layer, drawn) in out.layers.iter_mut().zip(layers) {
        if let Some(drawn) = drawn {
            *layer = Arc::new(drawn);
        }
    }
    Cow::Owned(out)
}

/// `n` without the members at any depth that draw nothing, or `None` when it has none of them or they can
/// change what it draws ([`uses_clear_members`]). Clipping paths stay, since they clip at any opacity.
/// Sublayers stay without their art, and a group that this empties goes too.
fn without_clear_members(n: &Node, in_knockout: bool, keeps_wraps: bool) -> Option<Node> {
    if !n.visible || uses_clear_members(n, keeps_wraps) {
        return None;
    }
    let (clip_at, knockout) = (n.clipping_path_index(), n.knocks_out(in_knockout));
    let children = n.children()?;
    // The members that are left, from the first one that changes.
    let mut left: Option<Vec<Arc<Node>>> = None;
    for (i, c) in children.iter().enumerate() {
        let member = if clip_at == Some(i) { Drawn::Same } else { drawn_member(c, knockout, keeps_wraps) };
        if matches!(member, Drawn::Same) {
            left.iter_mut().for_each(|left| left.push(c.clone()));
            continue;
        }
        let left = left.get_or_insert_with(|| children[..i].to_vec());
        if let Drawn::Changed(drawn) = member {
            left.push(Arc::new(drawn));
        }
    }
    let left = left?;
    let mut out = n.clone();
    *out.children_mut()? = left;
    Some(out)
}

/// What is left of a member without the art in it that draws nothing.
enum Drawn {
    Same,
    Changed(Node),
    Nothing,
}

/// What [`without_clear_members`] leaves of member `c`, in a knockout group when `in_knockout`.
fn drawn_member(c: &Node, in_knockout: bool, keeps_wraps: bool) -> Drawn {
    if !c.visible {
        return Drawn::Same;
    }
    let guide = c.is_guide() && !c.is_ruler_guide() && c.shows_own_transparency();
    if guide || draws_nothing(c, in_knockout) {
        if keeps_wraps && c.holds_text_wrap() {
            return Drawn::Same;
        }
        if !c.is_layer() {
            return Drawn::Nothing;
        }
        let mut layer = c.clone();
        leave_out_unseen_art(&mut layer);
        return Drawn::Changed(layer);
    }
    match without_clear_members(c, in_knockout, keeps_wraps) {
        None => Drawn::Same,
        Some(drawn) if !drawn.is_layer() && drawn.children().is_none_or(Vec::is_empty) => Drawn::Nothing,
        Some(drawn) => Drawn::Changed(drawn),
    }
}
