//! Opacity-mask editing mode (click the mask thumbnail in the Transparency panel).
//!
//! The mask art moves onto a temporary isolated layer where every tool and command can edit it.
//! After each edit [`sync`] writes the layer's art back into the object's mask, so the masked
//! object updates live; the renderer doesn't paint the editing layer (the mask is seen through its
//! effect, as in the reference app). Leaving the mode removes the layer, and saving or exporting
//! never writes it ([`Document::without_edit_modes`]). Meanwhile the Transparency panel's commands
//! act on the masked object (see `opacitymask::transparency_targets`). Mask editing is not entered
//! in isolation mode or pattern editing mode ([`can_edit_mask`]), and neither mode is entered while
//! a mask is edited ([`outside_mask_editing`]).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::{Document, MaskEdit, Node, NodeId, NodeKind, Selection};

use super::{CommandSpec, EngineError, Result, Session, bad, cmd, has_doc, object_param, switch_or};

/// Name of the temporary mask-editing layer.
pub const MASK_EDIT_LAYER: &str = "Opacity Mask Editing";

/// The error for an edit that requires leaving opacity mask editing.
pub const STOP_EDITING_OPACITY_MASK: &str = "stop editing the opacity mask first";

/// Name of the group that holds several mask objects (or none) as one mask art node.
const MASK_GROUP: &str = "Opacity Mask";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "transparency.editOpacityMask",
            "Edit Opacity Mask",
            ["Window", "Transparency"],
            None,
            "{id?} edit the mask art of `id` (default: the first selected object with a mask) in place, as clicking the mask thumbnail in the Transparency panel does; refused in isolation mode and in pattern editing mode → {layer}",
            can_enter,
            enter
        ),
        cmd!(
            "transparency.stopEditingOpacityMask",
            "Stop Editing Opacity Mask",
            ["Window", "Transparency"],
            None,
            "{} leave mask editing (the object thumbnail). Looking at a mask without editing or saving it restores the previous Undo and Redo steps. A save started before entering can finish during the visit → {id}",
            has_doc,
            leave
        ),
        cmd!(
            "transparency.viewOpacityMask",
            "View Opacity Mask",
            ["Window", "Transparency"],
            None,
            "{on?: bool (default: toggle), id?} show only the opacity mask of `id` (default: the object whose mask is edited, else the first selected object with a mask) on the canvas, as greyscale coverage, and edit it, as Alt-clicking the mask thumbnail does; off shows the artwork again (still editing); refused in isolation mode and in pattern editing mode → {on, id}",
            can_edit_mask,
            view_mask
        ),
    ]
}

/// Is the document in isolation mode? Pattern editing mode and opacity mask editing isolate their
/// art too, and do not count as isolation mode here.
pub(crate) fn in_isolation_mode(st: &crate::DocState) -> bool {
    st.isolation.is_some() && st.doc.pattern_edit.is_none() && st.doc.mask_edit.is_none()
}

/// Why opacity mask editing is not entered now, if it is not: in isolation mode
/// ([`in_isolation_mode`]) and in pattern editing mode, whose tile layer the mask editing layer
/// would replace as the isolated layer.
pub(crate) fn mask_editing_refused(st: &crate::DocState) -> Option<&'static str> {
    if st.doc.pattern_edit.is_some() {
        Some("finish editing the pattern first")
    } else if in_isolation_mode(st) {
        Some("exit isolation mode first")
    } else {
        None
    }
}

/// A document is open and opacity mask editing can be entered ([`mask_editing_refused`]).
pub(crate) fn can_edit_mask(s: &Session) -> std::result::Result<(), String> {
    let st = s.active().ok_or("no document open")?;
    mask_editing_refused(st).map_or(Ok(()), |why| Err(why.into()))
}

/// Edit Opacity Mask: mask editing can be entered ([`can_edit_mask`]), and outside it no object of a
/// dynamic symbol instance's art is selected, since its instance's mask is not edited from it.
fn can_enter(s: &Session) -> std::result::Result<(), String> {
    can_edit_mask(s)?;
    if s.active().is_some_and(|st| st.doc.mask_edit.is_some()) { Ok(()) } else { super::edit::no_symbol_part(s) }
}

/// A document is open and no opacity mask is being edited: isolation mode and pattern editing mode
/// are not entered while an opacity mask is edited, and the commands that make layers are off.
pub(crate) fn outside_mask_editing(s: &Session) -> std::result::Result<(), String> {
    let st = s.active().ok_or("no document open")?;
    if st.doc.mask_edit.is_some() { Err(STOP_EDITING_OPACITY_MASK.into()) } else { Ok(()) }
}

/// Refuse the edit from `before` to `d` when it puts a layer, or the masked object itself, into the mask
/// being edited. Mask art is a plain group, which holds no layers ([`mask_group`]), and an object in
/// its own mask is removed with the editing layer. Refuse it too when the masked object or its mask is
/// gone after it and the editing layer holds new or changed art: [`discard_invalid_editor`] deletes that
/// art with the layer. Edits of a stored mask that already holds a layer are not refused, so the layer can
/// be taken out.
pub(crate) fn check_edited_mask(before: &Document, d: &Document) -> Result<()> {
    fn add_layers(around: &Node, found: &mut HashSet<NodeId>) {
        for layer in around.children().into_iter().flatten().filter(|c| c.is_layer()) {
            found.insert(layer.id);
            add_layers(layer, found);
        }
    }
    let Some(me) = d.mask_edit.filter(|me| before.mask_edit == Some(*me)) else { return Ok(()) };
    let layers = |d: &Document| -> HashSet<NodeId> {
        let mut found = HashSet::new();
        if let Some(editing) = d.node(me.layer) {
            add_layers(editing, &mut found);
        }
        found
    };
    let masks_itself = |d: &Document| d.ancestry(me.object).is_some_and(|around| around.contains(&me.layer));
    if !layers(d).is_subset(&layers(before)) || (masks_itself(d) && !masks_itself(before)) {
        return Err(EngineError::Other(STOP_EDITING_OPACITY_MASK.into()));
    }
    if d.node(me.object).is_none_or(|n| n.extras().mask.is_none())
        && let Some(children) = d.node(me.layer).and_then(Node::children)
    {
        let old: HashMap<NodeId, &Arc<Node>> = before.node(me.layer).and_then(Node::children).into_iter().flatten().map(|c| (c.id, c)).collect();
        if children.iter().any(|c| old.get(&c.id).is_none_or(|was| *was != c)) {
            return Err(EngineError::Other(STOP_EDITING_OPACITY_MASK.into()));
        }
    }
    Ok(())
}

/// Mask art made of `children`: a plain group, so the mask keeps one art node. Editing spreads it
/// back out onto the editing layer.
pub(crate) fn mask_group(children: Vec<Arc<Node>>) -> Node {
    let mut g = Node::group(NodeId(u64::MAX - 1), children);
    g.name = Some(MASK_GROUP.into());
    g
}

/// A group [`mask_group`] made (named so, with nothing of its own that its members would lose).
fn is_mask_group(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { clip: false, .. })
        && n.name.as_deref() == Some(MASK_GROUP)
        && n.has_default_transparency()
        && n.appearance.items.is_empty()
        && n.appearance.effects.is_empty()
        && n.extras().wrap.is_none()
}

/// The objects mask art is made of: the members of a [`mask_group`], else the art itself.
pub(crate) fn mask_parts(art: &Arc<Node>) -> Vec<Arc<Node>> {
    match art.children() {
        Some(ch) if is_mask_group(art) => ch.clone(),
        _ => vec![art.clone()],
    }
}

fn enter(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "transparency.editOpacityMask";
    let st = s.doc()?;
    if st.doc.mask_edit.is_some() {
        return Err(bad(C, "already editing an opacity mask"));
    }
    let given = object_param(p, "id", C)?;
    if given.is_none() {
        super::edit::refuse_symbol_part(s)?;
    }
    let id = given.or_else(|| first_masked(st)).ok_or_else(|| bad(C, "select an object with an opacity mask"))?;
    let layer = start(s, id)?;
    Ok(json!({ "layer": layer.0 }))
}

/// The first selected object with an opacity mask. Callers refuse first while an object of a
/// dynamic symbol instance's art is selected ([`super::edit::refuse_symbol_part`]).
fn first_masked(st: &crate::DocState) -> Option<NodeId> {
    st.selection.subjects().iter().copied().find(|i| st.doc.node(*i).is_some_and(|n| n.extras().mask.is_some()))
}

/// Enter mask editing for `id` (one undo step) and isolate the editing layer. Returns the layer. A
/// saved document stays saved unless entering changed the mask's art: no save writes the editing layer.
fn start(s: &mut Session, id: NodeId) -> Result<NodeId> {
    if !s.previewing && super::typing_in_progress(s) {
        // The typing is an edit of its own, from before the state that leaving goes back to.
        super::settle_interaction(s)?;
    }
    let before = s.doc()?.doc.clone();
    let mut entered = None;
    let layer = super::symboledit::enter_with_return(s, |s| {
        s.edit("Edit Opacity Mask", |d, sel| {
            let layer = begin(d, sel, id)?;
            entered = Some(d.clone());
            Ok(layer)
        })
    })?;
    // The edit can change the copied art after `begin` (pixel-aligned art goes back on the pixel
    // grid), and the mask takes that art: a change to save.
    let st = s.doc_mut()?;
    if let Some(mut entered) = entered {
        sync(&mut entered);
        if entered == *st.doc {
            st.note_same_content(&before);
        }
    }
    show_editing(s, Some(layer))?;
    Ok(layer)
}

fn view_mask(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "transparency.viewOpacityMask";
    let given = object_param(p, "id", C)?;
    let st = s.doc()?;
    let editing = st.doc.mask_edit.map(|m| m.object);
    if !switch_or(p, "on", st.shown_mask().is_none(), C)? {
        let st = s.doc_mut()?;
        let id = st.mask_view.take();
        st.revision += 1;
        return Ok(json!({ "on": false, "id": id.map(|i| i.0) }));
    }
    if given.is_none() && editing.is_none() {
        super::edit::refuse_symbol_part(s)?;
    }
    let id = given.or(editing).or_else(|| first_masked(st)).ok_or_else(|| bad(C, "select an object with an opacity mask"))?;
    match editing {
        Some(e) if e != id => return Err(bad(C, "already editing another object's opacity mask")),
        Some(_) => {}
        None => {
            start(s, id)?;
        }
    }
    let st = s.doc_mut()?;
    st.mask_view = Some(id);
    st.revision += 1;
    Ok(json!({ "on": true, "id": id.0 }))
}

/// Enter mask editing for `id` inside an edit: copy its mask art onto a new editing layer and
/// select it. Returns the layer.
pub(crate) fn begin(d: &mut Document, sel: &mut Selection, id: NodeId) -> Result<NodeId> {
    let art = d
        .node(id)
        .and_then(|n| n.extras().mask.as_ref())
        .map(|m| m.art.clone())
        .ok_or_else(|| EngineError::Other("the object has no opacity mask".into()))?;
    let layer = d.add_layer(Some(MASK_EDIT_LAYER));
    let parts = mask_parts(&art);
    let mut ids = Vec::with_capacity(parts.len());
    for mut copy in d.reid_stored_parts(&parts) {
        // The mask may have been turned with its object: the connectors stay as the mask draws them.
        copy.keep_connector_routes();
        // Fresh IDs keep separate instances of mask art independent.
        ids.push(d.insert(Some(layer), usize::MAX, copy)?);
    }
    // Type that the mask holds without its layout gets it.
    super::typecmd::refresh_bounds_of(d, &ids);
    d.mask_edit = Some(MaskEdit { object: id, layer });
    sel.set(ids);
    Ok(layer)
}

/// Leave mask editing (`transparency.stopEditingOpacityMask`). `object.exitIsolation` runs it too
/// while a mask is edited. When nothing changed since editing was entered, the entering step is taken
/// back, as leaving symbol editing takes its step back ([`super::symboledit::leave`]), so the document
/// and its undo and redo steps are as they were. Otherwise leaving is one undo step.
pub(crate) fn leave(s: &mut Session, _: &Value) -> Result<Value> {
    let Some(me) = s.doc()?.doc.mask_edit else { return Err(bad("transparency.stopEditingOpacityMask", "not editing an opacity mask")) };
    if !s.previewing && super::typing_in_progress(s) {
        super::settle_interaction(s)?;
    }
    s.end_text_edit();
    let st = s.doc_mut()?;
    let unchanged = st.history.symbol_edit_return.before.as_ref().is_some_and(|before| st.same_art(before));
    // Saved while editing: taking the entering step back would undo what the save changed.
    // A layer saved before Undo can have the id of this one without being it.
    let saved_here = st.saved_doc.mask_edit == Some(me) && st.same_content(&st.saved_doc);
    let modified = st.doc.metadata.modified;
    // Inside an interaction (a preview, a discarded batch) the entering step stays: canceling the
    // interaction puts the document back, not the steps. An open undo group can put back only its
    // own step, so an entering step from before the group stays too.
    let can_take_back = st.interaction.is_none() && st.undo_group.as_ref().is_none_or(|g| g.has_undo_step(&st.history));
    let back = if unchanged && !saved_here && can_take_back { super::symboledit::take_entering_back(st) } else { None };
    if let Some(outer) = back {
        st.history.symbol_edit_return = outer;
        // We restored the exact document we entered from. Keep any date
        // stamped during the visit, even by a save from an earlier visit.
        if let Some(at) = modified
            && st.doc.metadata.modified != modified
        {
            super::fileio::stamp_save_dates(st, at);
        }
        st.prune_bookmarks();
    } else {
        let before = st.doc.clone();
        super::symboledit::edit_out(s, true, "Stop Editing Opacity Mask", |d, sel| {
            finish(d, sel);
            Ok(())
        })?;
        // The mask has the layer's art since the last edit. What was written on the layer after it
        // (an add-on shape's own data) goes into the mask now, which is a change to save.
        let art = |d: &Document| d.node(me.object).and_then(|n| n.extras().mask.as_ref()).map(|m| m.art.clone());
        let st = s.doc_mut()?;
        if art(&before).zip(art(&st.doc)).is_some_and(|(was, now)| Arc::ptr_eq(&was, &now)) {
            st.note_same_content(&before);
        }
    }
    show_editing(s, None)?;
    Ok(json!({ "id": me.object.0 }))
}

/// Leave mask editing inside an edit (no-op when not editing): write the art back into the mask,
/// drop the editing layer and select the masked object.
pub(crate) fn finish(d: &mut Document, sel: &mut Selection) {
    let Some(me) = d.mask_edit else { return };
    sync(d);
    d.drop_edit_modes();
    if d.node(me.object).is_some() {
        sel.set_target(d, me.object);
    } else {
        sel.clear();
    }
}

/// Isolate the editing layer and draw into it (`Some`), or return to the document (`None`, which
/// also ends View Opacity Mask).
pub(crate) fn show_editing(s: &mut Session, layer: Option<NodeId>) -> Result<()> {
    let st = s.doc_mut()?;
    st.choose_isolation(layer);
    st.active_layer = layer.or_else(|| st.doc.default_layer());
    if layer.is_none() {
        st.mask_view = None;
    }
    st.revision += 1;
    Ok(())
}

/// After undo or redo, isolation follows the restored document into or out of mask editing
/// (`was` is the editing layer before, if any), so it never names a layer that is gone (whose id
/// a later object could reuse). Out of mask editing, View Opacity Mask ends.
pub(crate) fn follow_history(st: &mut crate::DocState, was: Option<NodeId>) {
    match st.doc.mask_edit {
        Some(me) => {
            st.isolation = Some(me.layer);
            st.active_layer = Some(me.layer);
        }
        None => {
            st.mask_view = None;
            if was.is_some() && st.isolation == was {
                st.isolation = None;
                st.active_layer = st.doc.default_layer();
            }
        }
    }
}

/// Close a mask editor whose host, mask or editing layer was removed by the current edit.
pub(crate) fn discard_invalid_editor(d: &mut Document) {
    let Some(me) = d.mask_edit else { return };
    if d.node(me.layer).and_then(Node::children).is_none() || d.node(me.object).is_none_or(|n| n.extras().mask.is_none()) {
        d.mask_edit = None;
        let _ = d.remove_edit_layer(me.layer);
    }
}

/// Write the editing layer's art into the object's mask (called after every edit). Leaves the
/// mode when the object or the layer is gone (e.g. deleted). Returns whether mask art changed.
pub(crate) fn sync(d: &mut Document) -> bool {
    discard_invalid_editor(d);
    let Some(me) = d.mask_edit else { return false };
    // The layer's art: ruler guides on it are not part of the mask.
    let art: Option<Vec<Arc<Node>>> =
        d.node(me.layer).and_then(|l| l.children()).map(|ch| ch.iter().filter(|c| !c.is_ruler_guide()).cloned().collect());
    let stored = d.node(me.object).and_then(|n| n.extras().mask.as_deref());
    let (Some(art), Some(stored)) = (art, stored) else { return false };
    let new_art = match art.as_slice() {
        [one] if Arc::ptr_eq(&stored.art, one) => return false,
        [one] => one.clone(),
        // Several objects (or none): a group, so the mask keeps one art node.
        many => {
            if is_mask_group(&stored.art)
                && stored
                    .art
                    .children()
                    .is_some_and(|children| children.len() == many.len() && children.iter().zip(many).all(|(a, b)| Arc::ptr_eq(a, b)))
            {
                return false;
            }
            Arc::new(mask_group(art))
        }
    };
    if let Some(m) = d.node_mut(me.object).and_then(|n| n.extras_if_any().and_then(|e| e.mask.as_mut())) {
        m.art = new_art;
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::{NodeId, Session};

    #[test]
    fn edit_mask_art_in_place() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
        let obj = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 200, "height": 200})).unwrap()["id"].as_u64().unwrap();
        let m = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 200})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"color": "#ffffff", "ids": [m]})).unwrap();
        s.execute("select.set", &json!({"ids": [obj, m]})).unwrap();
        s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
        let layer = s.execute("transparency.editOpacityMask", &json!({})).unwrap()["layer"].as_u64().unwrap();
        assert_eq!(s.doc().unwrap().isolation, Some(NodeId(layer)));
        // Edit the mask art with ordinary commands: widen it; the object's mask follows live.
        s.execute("object.move", &json!({"dx": 50, "dy": 0})).unwrap();
        let mask_bounds =
            |s: &Session| s.doc().unwrap().doc.node(NodeId(obj)).unwrap().extras().mask.as_ref().unwrap().art.geometric_bounds().unwrap();
        assert!((mask_bounds(&s).x0 - 50.0).abs() < 1e-6);
        // Drawing while editing adds to the mask.
        s.execute("shape.ellipse", &json!({"x": 180, "y": 150, "width": 40, "height": 40})).unwrap();
        assert!(mask_bounds(&s).x1 > 185.0);
        // Rendered: the object shows through the moved mask; the mask art itself isn't painted
        // (the ellipse pokes out of the object at x = 210).
        let doc = s.doc().unwrap().doc.clone();
        let img = vectorcraft_render::Renderer::new().render(&doc, 300, 300, craft_geom::Affine::IDENTITY, &Default::default());
        assert!(img.pixel(100, 100)[3] > 200);
        assert_eq!(img.pixel(25, 100)[3], 0);
        assert_eq!(img.pixel(212, 170)[3], 0);
        s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
        let st = s.doc().unwrap();
        assert!(st.doc.mask_edit.is_none() && st.isolation.is_none());
        assert!(!st.doc.layers.iter().any(|l| l.name.as_deref() == Some(super::MASK_EDIT_LAYER)));
        assert_eq!(st.selection.objects, vec![NodeId(obj)]);
        // Two mask objects went back as one group; editing again spreads them out on the layer.
        let layer = s.execute("transparency.editOpacityMask", &json!({"id": obj})).unwrap()["layer"].as_u64().unwrap();
        assert_eq!(s.doc().unwrap().doc.node(NodeId(layer)).unwrap().children().unwrap().len(), 2);
        assert_eq!(s.doc().unwrap().selection.len(), 2);
        s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
        // Undo returns to editing mode's last state, then to before.
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc.mask_edit.is_some());
    }
}
