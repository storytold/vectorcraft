//! Opacity masks (Transparency panel): make, release, enable/disable, link/unlink, clip, invert,
//! and the panel's state (`transparency.info`).
//!
//! The mask art is stored on the masked object ([`vectorcraft_doc::OpacityMask`]), outside the
//! layer tree, so it is never hit-tested or selected. Its luminance sets the object's opacity.
//! Mask commands keep their original targets. Whole-object transparency follows the compound that
//! draws the selected member paths.

use std::collections::HashSet;

use craft_geom::{PathData, Point, SubPath};
use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Color, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{Appearance, Document, Knockout, Node, NodeId, NodeKind, OpacityMask};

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
            "{ids?, clip?, invert?, gradient?: false} the topmost of the selected objects (or of `ids`) becomes the mask of the others (grouped if several; a layer among several stands for its art, so the topmost object of a layer on top is the mask; a path of a compound path among several `ids` stands for the compound path; an object in `ids` that is hidden, locked or on a locked artboard is refused). One object gets an empty mask and enters mask editing: draw the mask, then transparency.stopEditingOpacityMask. With gradient: true, one unmasked bitmap gets a linked white-to-black linear fill over its image frame and enters mask editing; edit it with the Gradient Tool. Other targets or an unusable image frame are refused with gradient: true. One target (an object or a layer) is refused in isolation mode and in pattern editing mode → {id, editing}",
            can_make,
            make
        ),
        cmd!(
            "transparency.releaseOpacityMask",
            "Release Opacity Mask",
            ["Window", "Transparency"],
            None,
            "{id?|ids? (a masked object that is hidden, locked or on a locked artboard is refused)} put the mask art back above each masked object (default: the selection, or the object whose mask is being edited, which leaves mask editing)",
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
            "{id?|ids?} → {ids, opacity: 0..100, blend, isolate, knockout: \"on\"|\"off\"|\"neutral\", knockoutShape, editingMask, pageIsolatedBlending, pageKnockoutGroup} the Transparency panel's values for `ids`, the selection, or the object whose mask is being edited. A value is null where those objects differ (or there are none). Without ids or id, the masked object supplies opacity and blend while its mask is edited. Without them, the art of graph designs in graph series, which transparency.set leaves out, counts only when nothing else is selected. Outside mask editing, an object of a dynamic symbol instance selected by Direct Selection supplies its opacity and blend for this instance; editingMask is the id of the object whose mask is being edited, or null; the page values are the document's",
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

/// The objects that `transparency.set` changes without `ids`, as the Transparency panel shows them: the
/// [`transparency_targets`] without the art of graph designs drawn in graph series, unless nothing else is selected.
/// The object whose mask is being edited and type paths are targets in any case.
pub(crate) fn edited_transparency_targets(s: &Session) -> Result<Vec<NodeId>> {
    let st = s.doc()?;
    let ids = transparency_targets(s, &Value::Null)?;
    if st.doc.mask_edit.is_some() || st.selection.is_type_paths() {
        return Ok(ids);
    }
    let editable = super::appearance::drop_design_art(&st.doc, ids.clone());
    Ok(if editable.is_empty() { ids } else { editable })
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
        named_objects(&st.doc, &st.selection.objects).len() <= 1
    };
    if one { super::maskedit::can_edit_mask(s) } else { Ok(()) }
}

/// Why [`make`] refuses a selection without an object to mask.
const NO_ART: &str = "select the art and, on top of it, the mask object";

/// Why [`make`] refuses a single object below the mask object, or a single target, that has a mask.
const HAS_MASK: &str = "the object already has an opacity mask";

/// Make Opacity Mask for the selection: an error when no object is selected (a layer counts only as the target), and when
/// it masks a single object that has a mask already, which is the only one selected or the lower one of two. More objects
/// below the topmost one go into a group, which has no mask.
pub(super) fn can_make_for_selection(s: &Session) -> std::result::Result<(), String> {
    let Ok(roots) = super::appearance::subject_roots(s) else { return Ok(()) };
    let single = match roots[..] {
        [] => return Err(NO_ART.into()),
        [single] | [single, _] => single,
        _ => return Ok(()),
    };
    let masked = s.active().and_then(|st| st.doc.node(single)).is_some_and(|n| n.extras().mask.is_some());
    if masked { Err(HAS_MASK.into()) } else { Ok(()) }
}

/// The outermost objects that `ids` name for [`make`], in paint order. Among several ids, a path of a
/// compound path stands for the compound path, as a selected one does. A path named alone is itself.
fn named_objects(d: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    match ids {
        [first, rest @ ..] if rest.iter().all(|id| id == first) => vec![*first],
        _ => super::edit::outermost_in_paint_order(d, ids),
    }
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
        Some(id) => Err(super::edit::not_editable(C, *id)),
        None => Ok(()),
    };
    let mut ids = match ids_param(p, "ids", C)? {
        Some(ids) => {
            if let Some(id) = ids.iter().find(|id| d.node(**id).is_none()) {
                return Err(EngineError::NoNode(*id));
            }
            check(&ids)?;
            named_objects(d, &ids)
        }
        None => super::appearance::subject_roots(s)?,
    };
    check(&ids)?;
    let seed = if gradient {
        let [id] = ids.as_slice() else { return Err(bad(C, "gradient masks need one selected bitmap")) };
        let node = d.node(*id).ok_or(EngineError::NoNode(*id))?;
        let NodeKind::Image(image) = &node.kind else { return Err(bad(C, "gradient masks need one selected bitmap")) };
        if node.extras().mask.is_some() {
            return Err(bad(C, "the bitmap already has an opacity mask"));
        }
        let frame_error = || bad(C, "the selected bitmap has no usable image frame");
        let corners = node.image_corners().ok_or_else(frame_error)?;
        vectorcraft_doc::image_quad::check_for(image, &corners).map_err(|_| frame_error())?;
        // A projective image keeps its exact outline. Its editable paint uses the local affine
        // approximation at the middle of the image, as for other projective gradient edits.
        let xf = if node.is_distorted_image() { vectorcraft_doc::image_quad::nearest_affine(node).ok_or_else(frame_error)? } else { image.xf };
        let mid = f64::from(image.height) * 0.5;
        let mut geom = GradientGeom { start: Point::new(0.0, mid), end: Point::new(f64::from(image.width), mid), aspect: 1.0, focal: None };
        geom.transform(xf, GradientKind::Linear);
        if !geom.start.is_finite() || !geom.end.is_finite() || geom.start == geom.end {
            return Err(frame_error());
        }
        Some((corners, geom))
    } else {
        None
    };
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
            return Err(bad(C, NO_ART));
        }
        ids.pop();
        ids.extend(top_art);
    }
    let Some((&top, below)) = ids.split_last() else { return Err(bad(C, NO_ART)) };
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
    let taken: Vec<NodeId> = art.iter().copied().chain(mask_id).collect();
    let (id, layer) = s.edit("Make Opacity Mask", |d, sel| {
        // Several objects go into one group, where the topmost of them is.
        super::intertwine::check_joining(d, art, C)?;
        // The mask object leaves its place too, so it counts as a source a Template Repeater loses.
        let (mask_art, target) = d.keep_template_sources(&taken, |d| -> Result<_> {
            let mask_art = match (mask_id, seed) {
                (Some(m), _) => {
                    // Type wraps around the masked object and not around the mask. The mask art holds its
                    // text wrap options, those of a live object it leaves among them, for Release.
                    let mask_art = super::textwrap::taken_to(d, m, None).ok_or(EngineError::NoNode(m))?.into_owned();
                    d.remove(m)?;
                    mask_art
                }
                (None, Some((corners, geom))) => gradient_mask(d.alloc_id(), corners, geom),
                (None, None) => mask_group(vec![]),
            };
            // Several objects are grouped so they share one mask.
            let target = if let [one] = art {
                *one
            } else if separate(d, art) {
                let gid = d.alloc_id();
                super::textwrap::wrap_objects(d, art, |children| Node::group(gid, children))?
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
            Ok((mask_art, target))
        })?;
        let n = d.node_mut(target).ok_or(EngineError::NoNode(target))?;
        if n.extras().mask.is_some() {
            return Err(EngineError::Other(HAS_MASK.into()));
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
        if gradient {
            s.fill_active = true;
        }
    }
    Ok(json!({ "id": id.0, "editing": layer.is_some() }))
}

/// A linked opacity mask over the exact image frame with an editable linear fill.
fn gradient_mask(id: NodeId, corners: [Point; 4], geom: GradientGeom) -> Node {
    let gradient = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, Color::WHITE), GradientStop::new(1.0, Color::BLACK)]);
    let mut paint = GradientPaint::new(gradient);
    paint.geom = Some(geom);
    Node::path(id, PathData::single(SubPath::polyline(&corners, true)), Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 1.0))
}

fn release(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "transparency.releaseOpacityMask";
    let ids = masked_targets(s, p)?;
    super::edit::check_named_editable(s, p, &ids, C)?;
    let editing = s.doc()?.doc.mask_edit.is_some();
    s.edit("Release Opacity Mask", |d, sel| {
        // Leave mask editing first: its art goes back into the mask, which is released below.
        finish(d, sel);
        let (mut out, mut brought) = (vec![], vec![]);
        let mut released = Beside::above(d, &ids);
        for id in &ids {
            let Some(m) = d.node_mut(*id).and_then(|n| n.extras_mut().mask.take()) else { continue };
            out.push(*id);
            // Fresh ids: copies of a masked object share the ids inside their mask art.
            let mut parts = d.reid_connector_parts(&mask_parts(&m.art));
            // The mask may have been turned with its object: the connectors stay as the mask draws them.
            parts.iter_mut().for_each(Node::keep_connector_routes);
            brought.extend(parts.iter().map(|p| p.id));
            out.extend(parts.iter().map(|p| p.id));
            released.put(d, *id, parts)?;
        }
        released.finish(d)?;
        super::intertwine::check_placed(d, &brought, C)?;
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
    /// Whether any object that `transparency.setOpacityMask` edits has an opacity mask.
    pub has_mask: bool,
    /// Whether any of those objects has no opacity mask.
    pub unmasked: bool,
    /// The Clip option of those masks. An object without a mask does not count.
    pub clip: Option<bool>,
    /// The Invert Mask option of the same masks.
    pub invert: Option<bool>,
    /// Whether the same masks are disabled.
    pub disabled: Option<bool>,
    /// Whether the same masks are linked to their objects.
    pub linked: Option<bool>,
}

impl TransparencyInfo {
    /// The values of `ids` ([`transparency_targets`]), with the mask options of `masked`
    /// ([`mask_targets`]).
    fn of(d: &Document, ids: Vec<NodeId>, masked: &[NodeId]) -> Self {
        fn same<N, T: PartialEq>(items: &[&N], f: impl Fn(&N) -> T) -> Option<T> {
            let (first, rest) = items.split_first()?;
            let first = f(first);
            rest.iter().all(|n| f(n) == first).then_some(first)
        }
        let nodes = nodes_of(d, &ids);
        // A path of a compound path has its own mask, and the compound path supplies the rest.
        let members = (masked != ids).then(|| nodes_of(d, masked));
        let members = members.as_ref().unwrap_or(&nodes);
        let masks: Vec<&OpacityMask> = members.iter().filter_map(|n| n.extras().mask.as_deref()).collect();
        Self {
            // Compared in hundredths of a percent, as shown.
            opacity: same(&nodes, |n| (n.opacity as f64 * 10_000.0).round() as i64).map(|o| o as f64 / 100.0),
            blend: same(&nodes, |n| n.blend),
            isolate: same(&nodes, |n| n.isolate),
            knockout: same(&nodes, |n| n.knockout),
            knockout_shape: same(&nodes, |n| n.knockout_shape),
            has_mask: !masks.is_empty(),
            unmasked: masks.len() < members.len(),
            clip: same(&masks, |m| m.clip),
            invert: same(&masks, |m| m.invert),
            disabled: same(&masks, |m| m.disabled),
            linked: same(&masks, |m| m.linked),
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
    /// A selected dynamic symbol part supplies its opacity and blend mode. The art of graph designs drawn
    /// in graph series, which `transparency.set` leaves out, is a target only when nothing else is selected.
    pub fn transparency_info(&self) -> TransparencyInfo {
        match (self.active(), edited_transparency_targets(self), mask_targets(self, &Value::Null)) {
            (Some(st), Ok(ids), Ok(masked)) => {
                let points = self.mesh_points_picked();
                let mut info = TransparencyInfo::of(&st.doc, ids, &masked).with_mesh_points(&st.doc, points);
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

    /// Reports the objects the ids name, as `transparency.info` with those `ids` does, including art a graph draws
    /// from a design, which `transparency.set` leaves out. An id of a compound's member gives the compound.
    /// Gradient meshes with points picked give the opacity of the points. The opacity is `None` when no id names an
    /// object. With no document open, returns default values.
    pub fn transparency_info_of(&self, ids: &[NodeId]) -> TransparencyInfo {
        let ids: Vec<u64> = ids.iter().map(|id| id.0).collect();
        named_info(self, &json!({ "ids": ids })).unwrap_or_default()
    }

    /// The first object shown in the Transparency panel's mask row.
    pub fn transparency_target(&self) -> Option<NodeId> {
        mask_targets(self, &Value::Null).ok()?.first().copied()
    }
}

/// The transparency values of the objects that `p` names with `ids` or `id`.
fn named_info(s: &Session, p: &Value) -> Result<TransparencyInfo> {
    let ids = transparency_targets(s, p)?;
    let masked = mask_targets(s, p)?;
    let points = super::paint::picked_mesh_points_of(s, &ids);
    Ok(TransparencyInfo::of(&s.doc()?.doc, ids, &masked).with_mesh_points(&s.doc()?.doc, points))
}

fn info(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc()?;
    // Without non-null `ids` or `id`, the values `transparency.set` without them edits: those of the panel,
    // whose picked mesh points and selected dynamic symbol part take the opacity (and the part the
    // blend mode).
    let named = ["ids", "id"].iter().any(|key| p.get(*key).is_some_and(|v| !v.is_null()));
    let i = if !named { s.transparency_info() } else { named_info(s, p)? };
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
    use serde_json::json;

    include!("../tests/support/cmd/opacitymask/tests.rs");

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

    /// Make Opacity Mask is offered for a selection exactly when it can run on it: a single object that would get the
    /// mask has none, and several objects below the topmost one can have masks.
    #[test]
    fn make_is_offered_when_the_object_to_mask_has_no_mask() {
        let (mut s, a, b) = session_with_two();
        let [art, c, top] = [0, 1, 2].map(|i| {
            let id = s.execute("shape.rectangle", &json!({"x": 20 * i, "y": 20, "width": 15, "height": 15})).unwrap();
            id["id"].as_u64().unwrap()
        });
        s.execute("transparency.makeOpacityMask", &json!({"ids": [b, art]})).unwrap();
        let make = crate::find_command("transparency.makeOpacityMask").unwrap();
        for (ids, offered) in [
            (vec![b], false),
            (vec![b, c], false),
            (vec![c, b], false),
            (vec![a, b], true),
            (vec![b, a], true),
            (vec![b, c, top], true),
            (vec![c, top], true),
        ] {
            select(&mut s, &ids);
            assert_eq!(make.offered(&s).is_ok(), offered, "{ids:?}");
            let made = s.execute("transparency.makeOpacityMask", &json!({}));
            assert_eq!(made.is_ok(), offered, "{ids:?}: {made:?}");
            if offered {
                s.execute("edit.undo", &json!({})).unwrap();
            }
        }
    }
}
