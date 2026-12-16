//! Opacity masks (Transparency panel): make, release, enable/disable, link/unlink, clip, invert,
//! and the panel's state (`transparency.info`).
//!
//! The mask art is stored on the masked object ([`vectorcraft_doc::OpacityMask`]), outside the
//! layer tree, so it is never hit-tested or selected. Its luminance sets the object's opacity.
//! Mask commands keep their original targets. Whole-object transparency follows the compound that
//! draws the selected member paths.

use std::collections::HashSet;

use craft_geom::{PathData, SubPath};
use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Color, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{Appearance, Document, Knockout, Node, NodeId, NodeKind, OpacityMask, Selection};

use super::maskedit::{begin, finish, mask_group, mask_parts, show_editing};
use super::pathops::{Beside, separate};
use super::{CommandSpec, Result, Session, always, bad, cmd, has_doc, ids_param, ok, switch_or, targets};
use crate::EngineError;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "transparency.makeOpacityMask",
            "Make Opacity Mask",
            ["Window", "Transparency"],
            None,
            "{ids?, clip?, invert?, gradient?} the topmost of the selected objects (or of `ids`) becomes the mask of the others (grouped if several; a layer among several stands for its art, so the topmost object of a layer on top is the mask; an object in `ids` that is hidden, locked or on a locked artboard is refused). One object gets an empty mask and enters mask editing: draw the mask, then transparency.stopEditingOpacityMask. With one bitmap and `gradient: true`, seed a linked white-to-black linear mask over its exact image frame and enter mask editing; edit its direction and stops with the Gradient Tool. One target is refused in isolation mode and in pattern editing mode → {id, editing}",
            can_make,
            make
        ),
        cmd!(
            "transparency.releaseOpacityMask",
            "Release Opacity Mask",
            ["Window", "Transparency"],
            None,
            "{id?|ids?} put the mask art back above each masked object (default: the selection, or the object whose mask is being edited, which leaves mask editing)",
            can_change_mask,
            release
        ),
        cmd!(
            "transparency.disableOpacityMask",
            "Disable Opacity Mask",
            ["Window", "Transparency"],
            None,
            "{id?|ids?} keep the mask but stop applying it",
            can_change_mask,
            |s, p| set_flags(s, p, "Disable Opacity Mask", &json!({ "disabled": true }))
        ),
        cmd!("transparency.enableOpacityMask", "Enable Opacity Mask", ["Window", "Transparency"], None, "{id?|ids?}", can_change_mask, |s, p| {
            set_flags(s, p, "Enable Opacity Mask", &json!({ "disabled": false }))
        }),
        cmd!(
            "transparency.unlinkOpacityMask",
            "Unlink Opacity Mask",
            ["Window", "Transparency"],
            None,
            "{id?|ids?} the object moves without its mask",
            can_change_mask,
            |s, p| set_flags(s, p, "Unlink Opacity Mask", &json!({ "linked": false }))
        ),
        cmd!("transparency.linkOpacityMask", "Link Opacity Mask", ["Window", "Transparency"], None, "{id?|ids?}", can_change_mask, |s, p| set_flags(
            s,
            p,
            "Link Opacity Mask",
            &json!({ "linked": true })
        )),
        cmd!(
            "transparency.setOpacityMask",
            "Opacity Mask Options",
            [],
            None,
            "{id?|ids?, clip?, invert?, disabled?, linked?} change the opacity masks of `ids`, the selection, or the object whose mask is being edited",
            can_change_mask,
            |s, p| set_flags(s, p, "Opacity Mask Options", p)
        ),
        cmd!(
            "transparency.toggleNewMasksClipping",
            "New Opacity Masks Are Clipping",
            ["Window", "Transparency"],
            None,
            "{value?} → {value}",
            always,
            toggle_new_clip
        ),
        cmd!(
            "transparency.toggleNewMasksInverted",
            "New Opacity Masks Are Inverted",
            ["Window", "Transparency"],
            None,
            "{value?} → {value}",
            always,
            toggle_new_invert
        ),
        cmd!(
            query "transparency.opacityMaskInfo",
            "Opacity Mask Info",
            [],
            None,
            "{id?|ids?} → [{id, clip, invert, disabled, linked, art}] the opacity masks of `ids`, the selection, or the object whose mask is being edited",
            has_doc,
            mask_info
        ),
        cmd!(
            query "transparency.info",
            "Transparency Info",
            [],
            None,
            "{id?|ids?} → {ids, opacity: 0..100, blend, isolate, knockout: \"on\"|\"off\"|\"neutral\", knockoutShape, editingMask, pageIsolatedBlending, pageKnockoutGroup} the Transparency panel's values for `ids`, the selection, or the object whose mask is being edited. A value is null where those objects differ (or there are none). Without ids or id, with an object of a dynamic symbol instance selected by Direct Selection, opacity and blend are that object's for this instance, as transparency.set changes them; editingMask is the id of the object whose mask is being edited, or null; the page values are the document's",
            has_doc,
            info
        ),
        cmd!(
            "transparency.togglePageIsolatedBlending",
            "Page Isolated Blending",
            ["Window", "Transparency"],
            None,
            "{value?} make the page an isolated group (default: toggle): blend modes of top-level objects don't blend with what lies under the page; saved with the document and written to PDF → {value}",
            has_doc,
            |s, p| toggle_page(s, p, false)
        ),
        cmd!(
            "transparency.togglePageKnockoutGroup",
            "Page Knockout Group",
            ["Window", "Transparency"],
            None,
            "{value?} make the page a knockout group (default: toggle): its layers (the contents of neutral layers) hide what they cover instead of showing it through their transparency; saved with the document and written to PDF → {value}",
            has_doc,
            |s, p| toggle_page(s, p, true)
        ),
    ]
}

/// The objects that can carry the mask: explicit ids, else the object whose mask is being edited,
/// else the targeted object, group or layer (`layer.target`), else the selection.
fn mask_targets(s: &Session, p: &Value) -> Result<Vec<NodeId>> {
    let st = s.doc()?;
    if p.get("ids").is_some() || p.get("id").is_some() {
        return targets(s, p);
    }
    Ok(match st.doc.mask_edit {
        Some(edit) => vec![edit.object],
        None => st.selection.subjects().to_vec(),
    })
}

/// The objects that supply the drawn transparency. A compound represents the members it draws.
pub(crate) fn transparency_targets(s: &Session, p: &Value) -> Result<Vec<NodeId>> {
    let st = s.doc()?;
    let mut ids = mask_targets(s, p)?;
    if st.doc.mask_edit.is_some() && p.get("ids").is_none() && p.get("id").is_none() {
        return Ok(ids);
    }
    for id in &mut ids {
        if let Some(node) = st.doc.node(*id) {
            *id = super::appearance_owner(&st.doc, node).id;
        }
    }
    if ids.len() > 1 {
        let mut seen = HashSet::new();
        ids.retain(|id| seen.insert(*id));
    }
    Ok(ids)
}

/// An opacity parameter, in percent (0..100) everywhere, as the model's 0..1.
pub(crate) fn percent(o: f64) -> f32 {
    (o / 100.0).clamp(0.0, 1.0) as f32
}

/// Refuses a command that would change [`transparency_targets`] when they are the selection, without
/// `id` or `ids` and outside mask editing, while an object of a dynamic symbol instance's art is
/// selected: the instance's transparency and mask change only when the instance is selected.
pub(crate) fn refuse_symbol_part_unnamed(s: &Session, p: &Value) -> Result<()> {
    if p.get("ids").is_none() && p.get("id").is_none() && s.doc()?.doc.mask_edit.is_none() {
        super::edit::refuse_symbol_part(s)?;
    }
    Ok(())
}

/// The [`mask_targets`] that have an opacity mask, refused as
/// [`refuse_symbol_part_unnamed`] says.
fn masked_targets(s: &Session, p: &Value) -> Result<Vec<NodeId>> {
    let d = &s.doc()?.doc;
    refuse_symbol_part_unnamed(s, p)?;
    let ids: Vec<NodeId> = mask_targets(s, p)?.into_iter().filter(|id| d.node(*id).is_some_and(|n| n.extras().mask.is_some())).collect();
    if ids.is_empty() {
        return Err(EngineError::Other("no target object has an opacity mask: select one or give `id`".into()));
    }
    Ok(ids)
}

/// The commands that change an existing opacity mask: a document is open, and outside mask editing
/// no object of a dynamic symbol instance's art is selected ([`masked_targets`]).
fn can_change_mask(s: &Session) -> std::result::Result<(), String> {
    has_doc(s)?;
    if s.active().is_some_and(|st| st.doc.mask_edit.is_some()) { Ok(()) } else { super::edit::no_symbol_part(s) }
}

/// Make Opacity Mask: a document is open, and one selected object, which [`make`] gives an empty
/// mask and takes into mask editing, is where mask editing can be entered
/// ([`super::maskedit::can_edit_mask`]: not in isolation mode or pattern editing mode). The
/// selection is one object when it has one subject root, which `make` masks without `ids`, and at
/// most one outermost object, which it masks with `ids` (a call's `ids` stand in for the selection
/// here). A targeted layer is one subject root however many objects it selects. `make` itself
/// refuses any single target in those modes, a layer included, so a selection with a target counts
/// as one object. The check sorts the selection into paint order for its outermost objects only when it has one
/// subject root and no target.
fn can_make(s: &Session) -> std::result::Result<(), String> {
    has_doc(s)?;
    let Some(st) = s.active() else { return Ok(()) };
    let roots = super::appearance::subject_roots(s).map_or(0, |r| r.len());
    if roots != 1 {
        return Ok(());
    }
    let one = st.selection.target.is_some() || {
        #[cfg(test)]
        OUTERMOST_FOUND.set(OUTERMOST_FOUND.get() + 1);
        super::edit::outermost(&st.doc, st.selection.in_paint_order(&st.doc)).len() <= 1
    };
    if one { super::maskedit::can_edit_mask(s) } else { Ok(()) }
}

#[cfg(test)]
thread_local! {
    /// How many times [`can_make`] found the selection's outermost objects on this thread.
    static OUTERMOST_FOUND: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn make(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "transparency.makeOpacityMask";
    let gradient = switch_or(p, "gradient", false, C)?;
    let d = &s.doc()?.doc;
    if d.mask_edit.is_some() {
        return Err(bad(C, "stop editing the opacity mask first"));
    }
    // A layer among several targets stands for its art that can be edited: visible and unlocked,
    // with every layer it is in, and not on a locked artboard. A hidden, locked or template layer
    // gives none. An object among the targets, or named in `ids` inside another one, must be
    // editable in the same way.
    let editable = d.editable();
    let check = |ids: &[NodeId]| match ids.iter().find(|id| d.node(**id).is_some_and(|n| !n.is_layer()) && !editable(**id)) {
        Some(id) => Err(bad(C, format!("object {} is hidden or locked, or on a locked artboard", id.0))),
        None => Ok(()),
    };
    let mut ids = match ids_param(p, "ids", C)? {
        Some(ids) => {
            if let Some(id) = ids.iter().find(|id| d.node(**id).is_none()) {
                return Err(EngineError::NoNode(*id));
            }
            check(&ids)?;
            super::edit::outermost(d, Selection { objects: ids, ..Default::default() }.in_paint_order(d))
        }
        None => super::appearance::subject_roots(s)?,
    };
    check(&ids)?;
    if gradient {
        let [id] = ids.as_slice() else { return Err(bad(C, "gradient masks need one selected bitmap")) };
        let Some(node) = d.node(*id) else { return Err(EngineError::NoNode(*id)) };
        if !matches!(&node.kind, NodeKind::Image(_)) {
            return Err(bad(C, "gradient masks need one selected bitmap"));
        }
        if node.extras().mask.is_some() {
            return Err(bad(C, "the bitmap already has an opacity mask"));
        }
    }
    let art_of = |id: NodeId| match d.node(id) {
        Some(n) if n.is_layer() && (!n.visible || n.locked || n.is_template()) => vec![],
        Some(n) if n.is_layer() => n.layer_art(true).into_iter().filter(|c| editable(*c)).collect(),
        _ => vec![id],
    };
    // A layer on top: the topmost object of its art is the mask, and the rest of it is masked.
    if ids.len() > 1
        && let Some(&top) = ids.last()
        && d.node(top).is_some_and(Node::is_layer)
    {
        let top_art = super::edit::outermost(d, d.paint_order(art_of(top)));
        if top_art.is_empty() {
            return Err(bad(C, "select the art and, on top of it, the mask object"));
        }
        ids.pop();
        ids.extend(top_art);
    }
    let Some((&top, below)) = ids.split_last() else { return Err(bad(C, "select the art and, on top of it, the mask object")) };
    // One target gets an empty mask and enters mask editing, which isolation mode and pattern
    // editing mode do not allow.
    if below.is_empty()
        && let Some(why) = super::maskedit::mask_editing_refused(s.doc()?)
    {
        return Err(bad(C, why));
    }
    let clip = switch_or(p, "clip", !s.menu.new_masks_unclipped, C)?;
    let invert = switch_or(p, "invert", s.menu.new_masks_inverted, C)?;
    // Several objects: the top one is the mask. One: an empty mask, drawn in mask editing.
    let (art, mask_id) = if below.is_empty() { (&ids[..], None) } else { (below, Some(top)) };
    // Several objects go into a new group, and a layer can't: the group takes a layer's art.
    let contents;
    let art = if art.len() > 1 && art.iter().any(|id| d.node(*id).is_some_and(Node::is_layer)) {
        contents = super::edit::outermost(d, d.paint_order(art.iter().flat_map(|id| art_of(*id))));
        if contents.is_empty() {
            return Err(bad(C, "the layers hold no art to mask"));
        }
        &contents[..]
    } else {
        art
    };
    drop(editable);
    let (id, layer) = s.edit("Make Opacity Mask", |d, sel| {
        let mask_art = match mask_id {
            Some(m) => (*d.remove(m)?).clone(),
            None if gradient => {
                let target = *art.first().ok_or_else(|| bad(C, "select one bitmap"))?;
                let image = d.node(target).ok_or(EngineError::NoNode(target))?;
                let corners = image.image_corners().ok_or_else(|| bad(C, "the selected bitmap has no image frame"))?;
                gradient_mask(d.alloc_id(), corners)
            }
            None => mask_group(vec![]),
        };
        // Several objects are grouped so they share one mask.
        let target = if let [one] = art {
            *one
        } else if separate(d, art) {
            let gid = d.alloc_id();
            d.wrap(art, |children| Node::group(gid, children))?
        } else {
            let last = art[art.len() - 1];
            let (par, idx, _) = d.position(last).ok_or(EngineError::NoNode(last))?;
            let gid = d.alloc_id();
            d.insert(par, idx + 1, Node::group(gid, vec![]))?;
            for id in art {
                d.move_node(*id, Some(gid), usize::MAX)?;
            }
            gid
        };
        let n = d.node_mut(target).ok_or(EngineError::NoNode(target))?;
        if n.extras().mask.is_some() {
            return Err(EngineError::Other("the object already has an opacity mask".into()));
        }
        let mut m = OpacityMask::new(mask_art, clip);
        m.invert = invert;
        n.extras_mut().mask = Some(Box::new(m));
        sel.set_target(d, target);
        let layer = if mask_id.is_none() { Some(begin(d, sel, target)?) } else { None };
        Ok((target, layer))
    })?;
    if layer.is_some() {
        show_editing(s, layer)?;
    }
    Ok(json!({ "id": id.0, "editing": layer.is_some() }))
}

/// A linked opacity mask over an image's exact quadrilateral frame, with its existing editable
/// linear paint running from opaque to transparent across the frame.
fn gradient_mask(id: NodeId, corners: [craft_geom::Point; 4]) -> Node {
    let start = corners[0] + (corners[3] - corners[0]) * 0.5;
    let end = corners[1] + (corners[2] - corners[1]) * 0.5;
    let gradient = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, Color::WHITE), GradientStop::new(1.0, Color::BLACK)]);
    let mut paint = GradientPaint::new(gradient);
    paint.geom = Some(GradientGeom { start, end, aspect: 1.0, focal: None });
    Node::path(id, PathData::single(SubPath::polyline(&corners, true)), Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 1.0))
}

fn release(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = masked_targets(s, p)?;
    let editing = s.doc()?.doc.mask_edit.is_some();
    s.edit("Release Opacity Mask", |d, sel| {
        // Leave mask editing first: its art goes back into the mask, which is released below.
        finish(d, sel);
        let mut out = vec![];
        let mut released = Beside::above(d, &ids);
        for id in &ids {
            let Some(m) = d.node_mut(*id).and_then(|n| n.extras_mut().mask.take()) else { continue };
            out.push(*id);
            // Fresh ids: copies of a masked object share the ids inside their mask art.
            let parts = d.reid_connector_parts(&mask_parts(&m.art));
            out.extend(parts.iter().map(|p| p.id));
            released.put(d, *id, parts)?;
        }
        released.finish(d)?;
        // Copied type whose layout caches `reid` dropped has them again.
        super::typecmd::refresh_bounds_of(d, &out);
        sel.set(out);
        Ok(())
    })?;
    if editing {
        show_editing(s, None)?;
    }
    ok()
}

/// Set the mask flags given in `p` on the masked objects among `target`'s targets.
fn set_flags(s: &mut Session, target: &Value, label: &str, p: &Value) -> Result<Value> {
    let get = |k: &str| -> Result<Option<bool>> {
        match super::given(p, k) {
            None => Ok(None),
            Some(_) => switch_or(p, k, false, "transparency.setOpacityMask").map(Some),
        }
    };
    let (clip, invert, disabled, linked) = (get("clip")?, get("invert")?, get("disabled")?, get("linked")?);
    if clip.is_none() && invert.is_none() && disabled.is_none() && linked.is_none() {
        return Err(bad("transparency.setOpacityMask", "give at least one of clip, invert, disabled, linked"));
    }
    let ids = masked_targets(s, target)?;
    // When every mask already has the flags given, the document and its undo history stay as they
    // are.
    let has_flags = |m: &OpacityMask| {
        clip.is_none_or(|v| m.clip == v)
            && invert.is_none_or(|v| m.invert == v)
            && disabled.is_none_or(|v| m.disabled == v)
            && linked.is_none_or(|v| m.linked == v)
    };
    let d = &s.doc()?.doc;
    if ids.iter().all(|id| d.node(*id).and_then(|n| n.extras().mask.as_deref()).is_none_or(has_flags)) {
        return ok();
    }
    s.edit(label, |d, _| {
        for id in &ids {
            if let Some(m) = d.node_mut(*id).and_then(|n| n.extras_if_any().and_then(|e| e.mask.as_mut())) {
                m.clip = clip.unwrap_or(m.clip);
                m.invert = invert.unwrap_or(m.invert);
                m.disabled = disabled.unwrap_or(m.disabled);
                m.linked = linked.unwrap_or(m.linked);
            }
        }
        Ok(())
    })?;
    ok()
}

fn toggle_new_clip(s: &mut Session, p: &Value) -> Result<Value> {
    let v = switch_or(p, "value", s.menu.new_masks_unclipped, "transparency.toggleNewMasksClipping")?;
    s.menu.new_masks_unclipped = !v;
    Ok(json!({ "value": v }))
}

/// Set (or toggle) the page's knockout group flag (`knockout`) or isolated blending flag, as one
/// undo step; setting the current value changes nothing.
fn toggle_page(s: &mut Session, p: &Value, knockout: bool) -> Result<Value> {
    fn flag(d: &mut Document, knockout: bool) -> &mut bool {
        if knockout { &mut d.page_knockout } else { &mut d.page_isolate }
    }
    let d = &s.doc()?.doc;
    let cur = if knockout { d.page_knockout } else { d.page_isolate };
    let v = switch_or(p, "value", !cur, if knockout { "transparency.togglePageKnockoutGroup" } else { "transparency.togglePageIsolatedBlending" })?;
    if v != cur {
        s.edit(if knockout { "Page Knockout Group" } else { "Page Isolated Blending" }, |d, _| {
            *flag(d, knockout) = v;
            Ok(())
        })?;
    }
    Ok(json!({ "value": v }))
}

fn toggle_new_invert(s: &mut Session, p: &Value) -> Result<Value> {
    let v = switch_or(p, "value", !s.menu.new_masks_inverted, "transparency.toggleNewMasksInverted")?;
    s.menu.new_masks_inverted = v;
    Ok(json!({ "value": v }))
}

/// The Transparency panel's values for its targets ([`Session::transparency_info`]). A value is
/// `None` where the targets differ, or when there are none.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TransparencyInfo {
    /// The targets (the selection, in selection order, by default).
    pub ids: Vec<NodeId>,
    /// Opacity in percent (0..100), to two decimals.
    pub opacity: Option<f64>,
    pub blend: Option<BlendMode>,
    pub isolate: Option<bool>,
    pub knockout: Option<Knockout>,
    pub knockout_shape: Option<bool>,
}

impl TransparencyInfo {
    fn of(d: &Document, ids: Vec<NodeId>) -> Self {
        let nodes = nodes_of(d, &ids);
        fn same<T: PartialEq>(nodes: &[&Node], f: impl Fn(&Node) -> T) -> Option<T> {
            let first = f(nodes.first()?);
            nodes[1..].iter().all(|n| f(n) == first).then_some(first)
        }
        Self {
            // Compared in hundredths of a percent, as shown.
            opacity: same(&nodes, |n| (n.opacity as f64 * 10_000.0).round() as i64).map(|o| o as f64 / 100.0),
            blend: same(&nodes, |n| n.blend),
            isolate: same(&nodes, |n| n.isolate),
            knockout: same(&nodes, |n| n.knockout),
            knockout_shape: same(&nodes, |n| n.knockout_shape),
            ids,
        }
    }

    /// The opacity of the picked gradient mesh `points` (see `transparency.set`) instead of their
    /// objects': `None` where they differ.
    fn with_mesh_points(mut self, d: &Document, points: Option<Vec<(NodeId, Vec<usize>)>>) -> Self {
        let Some(points) = points else { return self };
        let mut all = points.iter().flat_map(|(id, v)| {
            let m = match d.node(*id).map(|n| &n.kind) {
                Some(NodeKind::Mesh(m)) => Some(m),
                _ => None,
            };
            v.iter().filter_map(move |i| m?.points.get(*i)).map(|q| (q.opacity as f64 * 10_000.0).round() as i64)
        });
        let first = all.next();
        self.opacity = first.filter(|f| all.all(|o| o == *f)).map(|o| o as f64 / 100.0);
        self
    }
}

/// The nodes of `ids` that exist: looked up one by one when few, else in one walk of the tree.
fn nodes_of<'a>(d: &'a Document, ids: &[NodeId]) -> Vec<&'a Node> {
    if ids.len() <= 8 {
        return ids.iter().filter_map(|id| d.node(*id)).collect();
    }
    let set: HashSet<NodeId> = ids.iter().copied().collect();
    let mut out = Vec::with_capacity(ids.len());
    d.walk(|n| {
        if set.contains(&n.id) {
            out.push(n);
        }
    });
    out
}

impl Session {
    /// Defaults for new opacity masks (clip, invert) from the Transparency panel menu.
    pub fn new_mask_defaults(&self) -> (bool, bool) {
        (!self.menu.new_masks_unclipped, self.menu.new_masks_inverted)
    }

    /// The Transparency panel's values for the selection or for the object whose mask is being
    /// edited. An active type-path row supplies matched row values, with mixed values absent.
    /// A selected dynamic symbol part supplies its opacity and blend mode.
    pub fn transparency_info(&self) -> TransparencyInfo {
        match (self.active(), transparency_targets(self, &Value::Null)) {
            (Some(st), Ok(ids)) => {
                let points = self.mesh_points_picked();
                let mut info = TransparencyInfo::of(&st.doc, ids).with_mesh_points(&st.doc, points);
                if st.doc.mask_edit.is_none()
                    && let Some(part) = st.selected_symbol_part()
                {
                    info.opacity = Some((f64::from(part.opacity) * 10_000.0).round() / 100.0);
                    info.blend = Some(part.blend);
                }
                if st.doc.mask_edit.is_none() && st.selection.is_type_paths() {
                    let values: Vec<_> = self
                        .appearance_item()
                        .and_then(|index| super::typepath::rows(self, &st.selection.objects, index, "transparency.info").ok())
                        .into_iter()
                        .flatten()
                        .filter_map(|(id, index)| {
                            let NodeKind::Text(t) = &st.doc.node(id)?.kind else { return None };
                            let item = t.type_path_paint.as_deref()?.items.get(index)?;
                            Some(((f64::from(item.opacity()) * 10_000.0).round() as i64, item.blend()))
                        })
                        .collect();
                    info.opacity = values
                        .first()
                        .filter(|(opacity, _)| values.iter().all(|(other, _)| other == opacity))
                        .map(|(opacity, _)| *opacity as f64 / 100.0);
                    info.blend = values.first().filter(|(_, blend)| values.iter().all(|(_, other)| other == blend)).map(|(_, blend)| *blend);
                }
                info
            }
            _ => TransparencyInfo::default(),
        }
    }

    /// The first object shown in the Transparency panel's mask row.
    pub fn transparency_target(&self) -> Option<NodeId> {
        mask_targets(self, &Value::Null).ok()?.first().copied()
    }
}

fn info(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc()?;
    // Without non-null `ids` or `id`, the values `transparency.set` without them edits: those of the panel,
    // whose picked mesh points and selected dynamic symbol part take the opacity (and the part the
    // blend mode).
    let named = ["ids", "id"].iter().any(|key| p.get(*key).is_some_and(|v| !v.is_null()));
    let i = if !named {
        s.transparency_info()
    } else {
        let ids = transparency_targets(s, p)?;
        let points = super::paint::picked_mesh_points_of(s, &ids);
        TransparencyInfo::of(&st.doc, ids).with_mesh_points(&st.doc, points)
    };
    Ok(json!({
        "ids": i.ids.iter().map(|id| id.0).collect::<Vec<_>>(),
        "opacity": i.opacity,
        "blend": i.blend.map(BlendMode::label),
        "isolate": i.isolate,
        "knockout": i.knockout.map(Knockout::label),
        "knockoutShape": i.knockout_shape,
        "editingMask": st.doc.mask_edit.map(|me| me.object.0),
        "pageIsolatedBlending": st.doc.page_isolate,
        "pageKnockoutGroup": st.doc.page_knockout,
    }))
}

fn mask_info(s: &mut Session, p: &Value) -> Result<Value> {
    let d = &s.doc()?.doc;
    let v: Vec<Value> = nodes_of(d, &mask_targets(s, p)?)
        .into_iter()
        .filter_map(|n| {
            let m = n.extras().mask.as_deref()?;
            Some(json!({ "id": n.id.0, "clip": m.clip, "invert": m.invert, "disabled": m.disabled, "linked": m.linked, "art": m.art.id.0 }))
        })
        .collect();
    Ok(json!(v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{Affine, Point, Vec2};
    use serde_json::json;
    use vectorcraft_doc::{ImageBlob, ImageObject, LinkInfo};

    fn session_with_two() -> (Session, u64, u64) {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let a = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
        let b = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 100})).unwrap()["id"].as_u64().unwrap();
        (s, a, b)
    }

    fn select(s: &mut Session, ids: &[u64]) {
        s.execute("select.set", &json!({ "ids": ids })).unwrap();
    }

    fn test_png() -> Vec<u8> {
        let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(2, 2, image::Rgba([220, 30, 10, 255])));
        let mut bytes = Vec::new();
        image.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
        bytes
    }

    #[test]
    fn an_image_gradient_mask_follows_the_exact_frame_and_keeps_its_source() {
        let corners = [Point::new(10.0, 20.0), Point::new(130.0, 25.0), Point::new(120.0, 90.0), Point::new(5.0, 80.0)];
        for link in [None, Some(LinkInfo::new("photo.png"))] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 200, "height": 150})).unwrap();
            let source = ImageObject {
                key: "source".into(),
                width: 100,
                height: 50,
                xf: Affine::IDENTITY,
                link: link.clone(),
                placement: Default::default(),
                pixels: None,
            };
            let id = s
                .edit("Place test image", |d, sel| {
                    let id = d.alloc_id();
                    let mut image = Node::new(id, NodeKind::Image(Box::new(source.clone())));
                    image.set_image_corners(corners).map_err(|e| EngineError::Other(e.to_string()))?;
                    d.images.insert(source.key.clone(), ImageBlob::new("image/png", test_png()));
                    let id = d.insert(Some(d.layers[0].id), usize::MAX, image)?;
                    sel.set([id]);
                    Ok(id)
                })
                .unwrap();

            let result = s.execute("transparency.makeOpacityMask", &json!({"gradient": true})).unwrap();
            assert_eq!(result["id"], json!(id.0));
            assert_eq!(result["editing"], json!(true));
            let doc = &s.doc().unwrap().doc;
            let image = doc.node(id).unwrap();
            assert_eq!(image.image_corners(), Some(corners));
            let NodeKind::Image(image_source) = &image.kind else { panic!("image source kind") };
            assert_eq!(image_source.link, link, "the linked or embedded source is unchanged");
            let source_bytes = doc.images["source"].bytes.as_ref();
            assert!(source_bytes.starts_with(b"\x89PNG\r\n\x1a\n"), "the unchanged image source is a valid PNG");
            let mask = image.extras().mask.as_deref().unwrap();
            assert!(mask.linked && !mask.disabled && !mask.invert);
            let path = mask.art.path_data().unwrap().clone();
            assert_eq!(path.subpaths[0].anchors.iter().map(|a| a.p).collect::<Vec<_>>(), corners);
            let Paint::Gradient(paint) = mask.art.appearance.fill_paint() else { panic!("gradient mask paint") };
            assert_eq!(paint.gradient.kind, GradientKind::Linear);
            assert_eq!(paint.gradient.stops.len(), 2);
            assert_eq!((paint.gradient.stops[0].color, paint.gradient.stops[1].color), (Color::WHITE, Color::BLACK));
            let geom = paint.geom.unwrap();
            assert_eq!(geom.start, corners[0] + (corners[3] - corners[0]) * 0.5);
            assert_eq!(geom.end, corners[1] + (corners[2] - corners[1]) * 0.5);

            s.execute("edit.undo", &json!({})).unwrap();
            assert!(s.doc().unwrap().doc.node(id).unwrap().extras().mask.is_none(), "one Undo removes the new mask");
            assert_eq!(s.doc().unwrap().doc.node(id).unwrap().image_corners(), Some(corners));
            s.execute("edit.redo", &json!({})).unwrap();
            assert!(s.doc().unwrap().doc.mask_edit.is_some(), "Redo restores the editable mask session");

            let start = corners[1] + (corners[2] - corners[1]) * 0.5;
            let end = corners[0] + (corners[3] - corners[0]) * 0.5;
            s.execute("paint.setGradientGeom", &json!({"start": [start.x, start.y], "end": [end.x, end.y]})).unwrap();
            s.execute("paint.editGradient", &json!({"stops": [{"offset": 0.0, "color": "#dddddd"}, {"offset": 1.0, "color": "#000000"}]})).unwrap();

            s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
            let bytes = serde_json::to_vec(&s.doc().unwrap().doc).unwrap();
            let reopened: Document = serde_json::from_slice(&bytes).unwrap();
            let reopened_image = reopened.node(id).unwrap();
            assert_eq!(reopened_image.image_corners(), Some(corners));
            assert_eq!(reopened_image.extras().mask.as_deref().unwrap().art.path_data().unwrap(), &path);
            let Paint::Gradient(reopened_paint) = reopened_image.extras().mask.as_deref().unwrap().art.appearance.fill_paint() else {
                panic!("reopened gradient mask paint")
            };
            let reopened_geom = reopened_paint.geom.unwrap();
            assert_eq!((reopened_geom.start, reopened_geom.end), (start, end), "the gradient vector remains editable and is saved");
            assert_eq!(reopened_paint.gradient.stops[0].color, Color::rgb8(221, 221, 221));

            s.edit("Move and scale linked image mask", |d, _| {
                d.node_mut(id).unwrap().transform(Affine::translate(Vec2::new(5.0, 6.0)) * Affine::scale(1.25), false);
                Ok(())
            })
            .unwrap();
            let doc = &s.doc().unwrap().doc;
            let image = doc.node(id).unwrap();
            let affine_corners = image.image_corners().unwrap();
            let affine_mask = image.extras().mask.as_deref().unwrap().art.path_data().unwrap();
            assert_eq!(affine_mask.subpaths[0].anchors.iter().map(|a| a.p).collect::<Vec<_>>(), affine_corners);

            let before_warp = s.doc().unwrap().doc.node(id).unwrap().image_corners().unwrap();
            let bounds = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
            let warped = [[12.0, 14.0], [145.0, 28.0], [124.0, 103.0], [7.0, 79.0]];
            s.execute("object.distort", &json!({"ids": [id.0], "from": [bounds.x0, bounds.y0, bounds.x1, bounds.y1], "corners": warped})).unwrap();
            let doc = &s.doc().unwrap().doc;
            let image = doc.node(id).unwrap();
            let moved = image.image_corners().unwrap();
            assert_ne!(moved, before_warp);
            let mask_path = image.extras().mask.as_deref().unwrap().art.path_data().unwrap();
            assert_eq!(
                mask_path.subpaths[0].anchors.iter().map(|a| a.p).collect::<Vec<_>>(),
                moved,
                "a projective image warp carries its linked mask frame"
            );
            s.execute("edit.undo", &json!({})).unwrap();
            assert!(s.doc().unwrap().doc.node(id).unwrap().extras().mask.is_some());
            assert_eq!(s.doc().unwrap().doc.node(id).unwrap().image_corners(), Some(before_warp));
        }
    }

    /// Selecting compound members edits the opacity the compound draws, once for both selected paths.
    #[test]
    fn transparency_of_selected_members_lives_on_the_compound() {
        for make in ["object.compoundPath.make", "object.compoundShape.make"] {
            let (mut s, a, b) = session_with_two();
            select(&mut s, &[a, b]);
            let compound = s.execute(make, &json!({})).unwrap()["id"].as_u64().unwrap();
            select(&mut s, &[a, b]);
            s.execute("transparency.set", &json!({"opacity": 50})).unwrap();

            let opacity = |s: &Session, id| s.doc().unwrap().doc.node(NodeId(id)).unwrap().opacity;
            assert_eq!(opacity(&s, compound), 0.5, "{make}: the drawn compound takes the edit");
            assert_eq!((opacity(&s, a), opacity(&s, b)), (1.0, 1.0), "{make}: both member paths keep their stored opacity");
            let info = s.execute("transparency.info", &json!({})).unwrap();
            assert_eq!(info["ids"], json!([compound]), "{make}: one target represents both selected paths");
            assert_eq!(info["opacity"], json!(50.0), "{make}: the panel reads the drawn opacity");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(opacity(&s, compound), 1.0, "{make}: one Undo restores the compound");
        }
    }

    /// An opacity mask created on a compound member remains accessible by selection and by ID.
    #[test]
    fn a_compound_members_opacity_mask_remains_editable() {
        for make in ["object.compoundPath.make", "object.compoundShape.make"] {
            let (mut s, a, b) = session_with_two();
            select(&mut s, &[a, b]);
            s.execute(make, &json!({})).unwrap();
            let created = s.execute("transparency.makeOpacityMask", &json!({"ids": [a]})).unwrap();
            assert_eq!(created["id"], json!(a), "{make}: the mask belongs to the named member");
            s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
            select(&mut s, &[a]);
            for target in [json!({}), json!({"id": a})] {
                let info = s.execute("transparency.opacityMaskInfo", &target).unwrap();
                assert_eq!(info[0]["id"], json!(a), "{make}: the member's mask remains visible");
            }
            s.execute("transparency.disableOpacityMask", &json!({"id": a})).unwrap();
            let info = s.execute("transparency.opacityMaskInfo", &json!({"id": a})).unwrap();
            assert_eq!(info[0]["disabled"], json!(true));
            s.execute("transparency.releaseOpacityMask", &json!({"id": a})).unwrap();
            let info = s.execute("transparency.opacityMaskInfo", &json!({"id": a})).unwrap();
            assert_eq!(info, json!([]));
        }
    }

    #[test]
    fn make_moves_top_object_into_mask() {
        let (mut s, a, b) = session_with_two();
        select(&mut s, &[a, b]);
        let r = s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
        assert_eq!(r["id"].as_u64(), Some(a));
        assert_eq!(r["editing"], false);
        let d = &s.doc().unwrap().doc;
        assert!(d.node(NodeId(b)).is_none(), "mask art left the layer tree");
        let m = d.node(NodeId(a)).unwrap().extras().mask.as_deref().unwrap();
        assert!(m.clip && m.linked && !m.invert && !m.disabled);
        assert_eq!(m.art.id, NodeId(b));
    }

    #[test]
    fn make_groups_several_objects() {
        let (mut s, a, b) = session_with_two();
        let c = s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        select(&mut s, &[a, b, c]);
        let g = s.execute("transparency.makeOpacityMask", &json!({"clip": false})).unwrap()["id"].as_u64().unwrap();
        let d = &s.doc().unwrap().doc;
        let n = d.node(NodeId(g)).unwrap();
        assert_eq!(n.children().unwrap().len(), 2);
        assert!(!n.extras().mask.as_ref().unwrap().clip);
    }

    #[test]
    fn make_masks_the_art_of_layers_under_a_mask_object() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let rect = |s: &mut Session, x: u64| {
            s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap()
        };
        let l1 = s.doc().unwrap().doc.layers[0].id.0;
        let (a, a2) = (rect(&mut s, 0), rect(&mut s, 30));
        let l2 = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
        let (b, b2) = (rect(&mut s, 60), rect(&mut s, 90));
        s.execute("layer.new", &json!({})).unwrap();
        let top = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 150, "height": 50})).unwrap()["id"].as_u64().unwrap();
        let layer_ids = |s: &Session| s.doc().unwrap().doc.layers.iter().map(|l| l.id.0).collect::<Vec<_>>();
        let before = s.doc().unwrap().doc.layers.clone();
        // Two layers, and a layer with an object of another layer: the masked group takes the
        // layers' art, and the layers stay where they are.
        for (ids, grouped, left) in [(vec![l1, l2, top], vec![a, a2, b, b2], vec![]), (vec![l1, b, top], vec![a, a2, b], vec![b2])] {
            let g = s.execute("transparency.makeOpacityMask", &json!({ "ids": ids })).unwrap()["id"].as_u64().unwrap();
            let d = &s.doc().unwrap().doc;
            assert_eq!(layer_ids(&s), before.iter().map(|l| l.id.0).collect::<Vec<_>>(), "{ids:?}: no layer moved");
            let n = d.node(NodeId(g)).unwrap();
            assert!(!n.is_layer() && n.extras().mask.is_some(), "{ids:?}");
            assert!(d.parent_of(NodeId(g)).and_then(|p| d.node(p)).is_some_and(Node::is_layer), "{ids:?}: the group is in a layer");
            assert_eq!(n.children().unwrap().iter().map(|c| c.id.0).collect::<Vec<_>>(), grouped, "{ids:?}");
            for id in left {
                assert_eq!(d.parent_of(NodeId(id)), Some(NodeId(l2)), "{ids:?}: {id} stays in its layer");
            }
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc.layers, before, "{ids:?}: undo");
        }
        // A hidden layer gives none of its art.
        s.execute("layer.setProps", &json!({"id": l2, "visible": false})).unwrap();
        let g = s.execute("transparency.makeOpacityMask", &json!({ "ids": [l1, l2, top] })).unwrap()["id"].as_u64().unwrap();
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.node(NodeId(g)).unwrap().children().unwrap().iter().map(|c| c.id.0).collect::<Vec<_>>(), vec![a, a2]);
        assert_eq!((d.parent_of(NodeId(b)), d.parent_of(NodeId(b2))), (Some(NodeId(l2)), Some(NodeId(l2))));
    }

    #[test]
    fn make_takes_the_mask_from_the_art_of_a_layer_on_top() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let rect = |s: &mut Session, x: u64| {
            s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap()
        };
        let l1 = s.doc().unwrap().doc.layers[0].id.0;
        let (a, a2) = (rect(&mut s, 0), rect(&mut s, 30));
        let l2 = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
        let (b, b2) = (rect(&mut s, 60), rect(&mut s, 90));
        let l3 = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
        let top = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 150, "height": 50})).unwrap()["id"].as_u64().unwrap();
        let before = s.doc().unwrap().doc.layers.clone();
        let layer_ids: Vec<u64> = before.iter().map(|l| l.id.0).collect();
        // The topmost object of the top layer is the mask, and the rest of that layer's art is
        // masked with the art below it. No layer leaves the layer tree.
        for (ids, mask, grouped) in [(vec![a, l3], top, None), (vec![l1, l2], b2, Some(vec![a, a2, b])), (vec![a, l2], b2, Some(vec![a, b]))] {
            let r = s.execute("transparency.makeOpacityMask", &json!({ "ids": ids })).unwrap();
            let id = NodeId(r["id"].as_u64().unwrap());
            assert_eq!(r["editing"], false, "{ids:?}");
            let d = &s.doc().unwrap().doc;
            assert_eq!(d.layers.iter().map(|l| l.id.0).collect::<Vec<_>>(), layer_ids, "{ids:?}: every layer stays");
            assert!(d.node(NodeId(mask)).is_none(), "{ids:?}: the mask art left the layer tree");
            let n = d.node(id).unwrap();
            assert_eq!(n.extras().mask.as_ref().unwrap().art.id, NodeId(mask), "{ids:?}");
            match grouped {
                Some(g) => assert_eq!(n.children().unwrap().iter().map(|c| c.id.0).collect::<Vec<_>>(), g, "{ids:?}"),
                None => assert_eq!(id, NodeId(a), "{ids:?}"),
            }
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc.layers, before, "{ids:?}: undo");
        }
        // A top layer without art gives no mask, and nothing changes.
        s.execute("layer.setProps", &json!({"id": l3, "visible": false})).unwrap();
        let hidden = s.doc().unwrap().doc.layers.clone();
        assert!(s.execute("transparency.makeOpacityMask", &json!({ "ids": [a, l3] })).is_err());
        assert_eq!(s.doc().unwrap().doc.layers, hidden);
    }

    #[test]
    fn make_leaves_out_layer_art_that_cannot_be_edited() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let rect = |s: &mut Session, x: u64, y: u64| {
            s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap()
        };
        let a = rect(&mut s, 300, 10);
        // A visible sublayer of a hidden layer holds no art that can be edited.
        let l2 = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
        let sub = s.execute("layer.newSublayer", &json!({"parent": l2})).unwrap()["id"].as_u64().unwrap();
        let inner = rect(&mut s, 300, 40);
        assert_eq!(s.doc().unwrap().doc.parent_of(NodeId(inner)), Some(NodeId(sub)));
        s.execute("layer.setProps", &json!({"id": l2, "visible": false})).unwrap();
        let before = s.doc().unwrap().doc.layers.clone();
        assert!(s.execute("transparency.makeOpacityMask", &json!({ "ids": [a, sub] })).is_err());
        assert_eq!(s.doc().unwrap().doc.layers, before, "the hidden layer's art stays");
        // Art on a locked artboard acts as locked: the topmost object off it is the mask.
        let l3 = s.execute("layer.new", &json!({"top": true})).unwrap()["id"].as_u64().unwrap();
        let off = rect(&mut s, 300, 70);
        let on = rect(&mut s, 10, 10);
        s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
        let r = s.execute("transparency.makeOpacityMask", &json!({ "ids": [a, l3] })).unwrap();
        let d = &s.doc().unwrap().doc;
        let n = d.node(NodeId(r["id"].as_u64().unwrap())).unwrap();
        assert_eq!(n.id, NodeId(a));
        assert_eq!(n.extras().mask.as_ref().unwrap().art.id, NodeId(off));
        assert_eq!(d.parent_of(NodeId(on)), Some(NodeId(l3)), "the object on the locked artboard stays");
    }

    #[test]
    fn make_refuses_objects_given_by_ids_that_cannot_be_edited() {
        let (mut s, a, b) = session_with_two();
        let off = s.execute("shape.rectangle", &json!({"x": 300, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let inner = s.execute("shape.rectangle", &json!({"x": 300, "y": 40, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let g = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        select(&mut s, &[inner]);
        s.execute("object.lock", &json!({})).unwrap();
        select(&mut s, &[b]);
        s.execute("object.lock", &json!({})).unwrap();
        let before = s.doc().unwrap().doc.layers.clone();
        // A locked object is neither the mask, nor masked, nor given an empty mask, also when it is
        // named with the group that holds it.
        for ids in [vec![a, b], vec![b, off], vec![b], vec![a, g, inner]] {
            assert!(s.execute("transparency.makeOpacityMask", &json!({ "ids": ids })).is_err(), "{ids:?}");
            assert_eq!(s.doc().unwrap().doc.layers, before, "{ids:?}: nothing changes");
        }
        // Art on a locked artboard acts as locked.
        s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
        let before = s.doc().unwrap().doc.layers.clone();
        assert!(s.execute("transparency.makeOpacityMask", &json!({ "ids": [off, a] })).is_err());
        assert_eq!(s.doc().unwrap().doc.layers, before, "the object on the locked artboard stays");
    }

    #[test]
    fn release_restores_mask_art_and_undo_restores_mask() {
        let (mut s, a, b) = session_with_two();
        select(&mut s, &[a, b]);
        s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
        s.execute("transparency.releaseOpacityMask", &json!({})).unwrap();
        let st = s.doc().unwrap();
        assert!(st.doc.node(NodeId(a)).unwrap().extras().mask.is_none());
        assert_eq!(st.selection.len(), 2);
        assert_eq!(st.doc.layers[0].children().unwrap().len(), 2);
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc.node(NodeId(a)).unwrap().extras().mask.is_some());
    }

    #[test]
    fn flags_and_linking() {
        let (mut s, a, b) = session_with_two();
        select(&mut s, &[a, b]);
        s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
        s.execute("transparency.setOpacityMask", &json!({"invert": true, "clip": false})).unwrap();
        s.execute("transparency.disableOpacityMask", &json!({})).unwrap();
        s.execute("transparency.unlinkOpacityMask", &json!({})).unwrap();
        let info = s.execute("transparency.opacityMaskInfo", &json!({})).unwrap();
        assert_eq!(info[0]["invert"], true);
        assert_eq!(info[0]["clip"], false);
        assert_eq!(info[0]["disabled"], true);
        assert_eq!(info[0]["linked"], false);
        // Unlinked: moving the object leaves the mask art where it was.
        let before = s.doc().unwrap().doc.node(NodeId(a)).unwrap().extras().mask.as_ref().unwrap().art.clone();
        s.execute("object.move", &json!({"dx": 30, "dy": 0})).unwrap();
        let after = s.doc().unwrap().doc.node(NodeId(a)).unwrap().extras().mask.as_ref().unwrap().art.clone();
        assert_eq!(before.geometric_bounds(), after.geometric_bounds());
        s.execute("transparency.linkOpacityMask", &json!({})).unwrap();
        s.execute("object.move", &json!({"dx": 30, "dy": 0})).unwrap();
        let moved = s.doc().unwrap().doc.node(NodeId(a)).unwrap().extras().mask.as_ref().unwrap().art.clone();
        assert!((moved.geometric_bounds().unwrap().x0 - after.geometric_bounds().unwrap().x0 - 30.0).abs() < 1e-9);
    }

    #[test]
    fn new_masks_clipping_toggle() {
        let (mut s, a, b) = session_with_two();
        assert_eq!(s.execute("transparency.toggleNewMasksClipping", &json!({})).unwrap()["value"], false);
        select(&mut s, &[a, b]);
        s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
        assert!(!s.doc().unwrap().doc.node(NodeId(a)).unwrap().extras().mask.as_ref().unwrap().clip);
        s.execute("transparency.toggleNewMasksInverted", &json!({})).unwrap();
        assert_eq!(s.new_mask_defaults(), (false, true));
    }

    #[test]
    fn masks_survive_native_round_trip() {
        let (mut s, a, b) = session_with_two();
        select(&mut s, &[a, b]);
        s.execute("transparency.makeOpacityMask", &json!({"invert": true})).unwrap();
        let d = s.doc().unwrap().doc.clone();
        let bytes = vectorcraft_format::save(&d, false);
        let back = vectorcraft_format::load(&bytes).unwrap();
        assert_eq!(back.node(NodeId(a)).unwrap().extras().mask, d.node(NodeId(a)).unwrap().extras().mask);
    }

    /// Make Opacity Mask's check sorts the selection for its outermost objects only when the selection has one
    /// subject root; with several roots it is enabled without that sort.
    #[test]
    fn the_make_check_sorts_only_a_selection_with_one_root() {
        let (mut s, a, b) = session_with_two();
        let found = || OUTERMOST_FOUND.get();
        select(&mut s, &[a, b]);
        let before = found();
        assert_eq!(can_make(&s), Ok(()));
        assert_eq!(found(), before, "two roots: no paint-order sort");
        select(&mut s, &[a]);
        assert_eq!(can_make(&s), Ok(()));
        assert_eq!(found(), before + 1, "one root: the outermost objects are found");
        s.execute("select.none", &json!({})).unwrap();
        assert_eq!(can_make(&s), Ok(()));
        assert_eq!(found(), before + 1, "no roots: no sort");
    }
}
