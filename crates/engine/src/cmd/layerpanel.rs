//! The Layers panel menu's operations on rows: Merge Selected, Flatten Artwork, Release to Layers,
//! Reverse Order, Template, Hide/Outline/Lock Others and their Show/Preview/Unlock All
//! counterparts, Locate Object. Rows default to the highlighted ones, else the current layer (see
//! [`super::layer`]).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::SubPath;
use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, Selection, TextKind, TextObject, TextWrap, WrapShape};

use super::buildcmds::LivePaintMove;
use super::intertwine::SettledWraps;
use super::layer::{MAX_ROWS, NewLayers, can_leave, refuse_on_locked_artboard, row_roots, rows_param};
use super::textwrap_results::{warn_dropped, with_dropped};
use super::{CommandSpec, Result, Session, bad, checked_id, cmd, has_doc, object_param, ok, switch_or};
use crate::EngineError;
use crate::session::EditValidation;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "layer.merge",
            "Merge Selected",
            ["Window", "Layers"],
            None,
            "{ids?|id?} (default: the highlighted rows) merge two or more rows into the layer listed (highlighted) last: the other layers' contents and the other rows move into it, keeping their stacking order, and the emptied layers go; refused for the clipping path of another clip group or clipping layer, when a sublayer that is a clipping path would be merged into another layer, when art would leave a clipping path or go into one (a layer inside such a sublayer can be merged into it under these conditions: rows can merge between layers and plain groups of one clipping path when those are shown and have no effects, the clipping path has no Pathfinder effect other than Trap, and nothing up to and including the clipping path has a clipping mask of its own; a live object such as a compound shape or a Live Paint group is not a plain group), when a layer, the masked object, or the contents of the masked layer would go into the opacity mask being edited, or for the sources group of a Live Paint group or a Shaper Group. Rows that leave a Live Paint group's paths or an Intertwine group change that group, and an object that leaves a live object or compound path takes its text wrap options along, and a path that leaves a compound path takes its look, as layer.move does. The clipping masks of the emptied layers are released, and so is that of the layer merged into when an object or sublayer from outside it moves in: their clipping paths become ordinary objects in their places. Every selected object left hidden or locked, such as one merged into a hidden or locked layer, is deselected (the key object too). One undo step → {id, warning? (objects that left a live object or a released clipping path lost text wrap options because wrapping text around them would take too much work)}",
            has_doc,
            merge
        ),
        cmd!(
            "layer.flatten",
            "Flatten Artwork",
            ["Window", "Layers"],
            None,
            "{id?} (default: the highlighted row's top-level layer, else the current one's) move the art of every other visible top-level layer into this one, keeping the stacking order; hidden layers and their art are deleted, template layers stay. An object of a hidden layer, shown or hidden, on a locked artboard is an error, and nothing changes. The clipping masks of the emptied layers are released, and so is that of this layer when an object or sublayer moves in: their clipping paths become ordinary objects in their places. Every selected object left hidden or locked, such as one flattened into a locked layer, is deselected (the key object too). Refused while an opacity mask is edited. One undo step → {id, discarded, warning? (objects lost text wrap options because wrapping text around them would take too much work)}",
            super::maskedit::outside_mask_editing,
            flatten
        ),
        cmd!(
            "layer.releaseToLayers",
            "Release to Layers (Sequence)",
            ["Window", "Layers"],
            None,
            "{id?: layer or group (default: the highlighted row, else the current layer), build?: bool} each object in it goes into a new sublayer of its own, in stacking order (a group's objects go into sublayers of its layer, where the group was). `build`: Release to Layers (Build), each new sublayer holds copies of the objects up to its own, so the layers add up; an error when the copies would hold more than 250,000 objects in all, the art of their opacity masks included. A clipping layer keeps its clipping path below the new sublayers. The shown objects of a group take its text wrap options when it has some (in a clip group, the clipping path does and the art it clipped has none); with `build`, each has them in the lowest layer that holds it, and area type in every layer. Refused for a group that is a clipping path or is inside one, until its clipping mask is released; a plain group in a sublayer that is a clipping path is released where layer.merge could take its objects out of it. Also refused when area type in a clipping path would wrap around objects in another way: the objects of a layer go below its sublayers, and those of a group in another group go to the top of the layer. Refused while an opacity mask is edited. One undo step → {ids, warning? (objects that left a live object lost text wrap options because wrapping text around them would take too much work)}",
            super::maskedit::outside_mask_editing,
            release
        ),
        cmd!(
            "layer.releaseToLayersBuild",
            "Release to Layers (Build)",
            ["Window", "Layers"],
            None,
            "{id?} layer.releaseToLayers with build: true; also refused in a clipping path when the copies can change its shape: a Pathfinder effect other than Trap combines its objects, or one of the objects to copy is or holds a threaded text frame that takes a paragraph, list numbers or polytonic Greek from the rest of its story, or area type with an object below it, or in the same group, that has text wrap options → {ids}",
            super::maskedit::outside_mask_editing,
            |s, p| {
                let mut p = p.clone();
                if let Some(m) = p.as_object_mut() {
                    m.insert("build".into(), json!(true));
                } else {
                    p = json!({"build": true});
                }
                release(s, &p)
            }
        ),
        cmd!(
            "layer.reverse",
            "Reverse Order",
            ["Window", "Layers"],
            None,
            "{ids?|id?} (default: the highlighted rows) reverse the stacking order of two or more rows that share a layer or group, or of two or more top-level layers; each keeps the places the others held. A clipping path, the sources group of a Shaper Group and the boundary of a Repeater keep their places and do not count as rows. Ruler guides stay above the art and are reversed apart from it. One undo step",
            has_doc,
            reverse
        ),
        cmd!(
            "layer.template",
            "Template",
            ["Window", "Layers"],
            None,
            "{ids?|id?, on?: bool (default: toggle the first)} make layers templates (locked, dimmed, left out of print and export) or ordinary layers again (layer.setProps template) → {on}",
            has_doc,
            template
        ),
        cmd!(
            "layer.hideOthers",
            "Hide Others",
            ["Window", "Layers"],
            None,
            "{ids?|id?} hide every top-level layer but those holding the highlighted rows (else the current layer), which show. One undo step → {count}",
            has_doc,
            |s, p| others(s, p, Flag::Visible, false, "layer.hideOthers")
        ),
        cmd!("layer.showAll", "Show All Layers", ["Window", "Layers"], None, "{} show every layer and sublayer → {count}", has_doc, |s, _| all(
            s,
            Flag::Visible,
            true
        )),
        cmd!(
            "layer.outlineOthers",
            "Outline Others",
            ["Window", "Layers"],
            None,
            "{ids?|id?} turn Preview off (outline view) for every top-level layer but those holding the highlighted rows (else the current layer), which preview → {count}",
            has_doc,
            |s, p| others(s, p, Flag::Preview, false, "layer.outlineOthers")
        ),
        cmd!(
            "layer.previewAll",
            "Preview All Layers",
            ["Window", "Layers"],
            None,
            "{} turn Preview on for every layer and sublayer → {count}",
            has_doc,
            |s, _| all(s, Flag::Preview, true)
        ),
        cmd!(
            "layer.lockOthers",
            "Lock Others",
            ["Window", "Layers"],
            None,
            "{ids?|id?} lock every top-level layer but those holding the highlighted rows (else the current layer), which unlock → {count}",
            has_doc,
            |s, p| others(s, p, Flag::Locked, true, "layer.lockOthers")
        ),
        cmd!(
            "layer.unlockAll",
            "Unlock All Layers",
            ["Window", "Layers"],
            None,
            "{} unlock every layer and sublayer → {count}",
            has_doc,
            |s, _| all(s, Flag::Locked, false)
        ),
        cmd!(
            "layer.locate",
            "Locate Object",
            ["Window", "Layers"],
            None,
            "{id?, layersOnly?} (default: the frontmost selected object in the stacking order) highlight the object's row; the Layers panel opens the layers around it, and scrolls to its row when the row is in the list, also when the row was already highlighted (Show Layers Only, a search, the filter, or editing an opacity mask on another layer can leave the row out) → {id, ancestry: [layer…, id]}. layersOnly (default false; the panel sends true while Show Layers Only is on, as Locate Layer) highlights the innermost layer or sublayer holding the object instead, or a layer id itself → {id: layer, objectId, ancestry: [layer…]}",
            has_doc,
            locate
        ),
    ]
}

/// A layer flag the panel menu sets on many layers.
#[derive(Clone, Copy)]
enum Flag {
    Visible,
    Locked,
    Preview,
}

impl Flag {
    fn get(self, n: &Node) -> bool {
        match (self, &n.kind) {
            (Flag::Visible, _) => n.visible,
            (Flag::Locked, _) => n.locked,
            (Flag::Preview, NodeKind::Layer { preview, .. }) => *preview,
            (Flag::Preview, _) => true,
        }
    }
    fn set(self, n: &mut Node, v: bool) {
        match (self, &mut n.kind) {
            (Flag::Visible, _) => n.visible = v,
            (Flag::Locked, _) => n.locked = v,
            (Flag::Preview, NodeKind::Layer { preview, .. }) => *preview = v,
            (Flag::Preview, _) => {}
        }
    }
    fn label(self, on: bool) -> &'static str {
        match (self, on) {
            (Flag::Visible, true) => "Show All Layers",
            (Flag::Visible, false) => "Hide Others",
            (Flag::Locked, true) => "Lock Others",
            (Flag::Locked, false) => "Unlock All Layers",
            (Flag::Preview, true) => "Preview All Layers",
            (Flag::Preview, false) => "Outline Others",
        }
    }
}

/// Set `flag` on each of `changes` (id, value; layers that differ) in one undo step labelled `label` → how many
/// changed.
fn set_flag(s: &mut Session, changes: Vec<(NodeId, bool)>, flag: Flag, label: &str) -> Result<Value> {
    let d = &s.doc()?.doc;
    let changes: Vec<(NodeId, bool)> = changes.into_iter().filter(|(id, v)| d.node(*id).is_some_and(|n| flag.get(n) != *v)).collect();
    if !changes.is_empty() {
        s.edit(label, |d, sel| {
            for (id, v) in &changes {
                if let Some(n) = d.node_mut(*id) {
                    flag.set(n, *v);
                }
            }
            sel.deselect_uneditable(d);
            Ok(())
        })?;
    }
    Ok(json!({ "count": changes.len() }))
}

/// The top-level layers holding the rows a command acts on.
fn kept_layers(s: &Session, p: &Value, command: &str) -> Result<HashSet<NodeId>> {
    let ids = rows_param(s, p, command)?;
    let d = &s.doc()?.doc;
    Ok(ids.iter().filter_map(|id| d.layer_of(*id)).collect())
}

/// Every top-level layer but the kept ones set to `v`, and the kept ones to the opposite: Alt-click
/// on a hidden layer's eye shows just that layer (#1158).
fn others(s: &mut Session, p: &Value, flag: Flag, v: bool, command: &str) -> Result<Value> {
    let keep = kept_layers(s, p, command)?;
    let changes = s.doc()?.doc.layers.iter().map(|l| (l.id, keep.contains(&l.id) != v)).collect();
    set_flag(s, changes, flag, flag.label(v))
}

fn all(s: &mut Session, flag: Flag, v: bool) -> Result<Value> {
    let mut ids = vec![];
    s.doc()?.doc.walk(|n| {
        if n.is_layer() {
            ids.push((n.id, v));
        }
    });
    set_flag(s, ids, flag, flag.label(v))
}

fn template(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = rows_param(s, p, "layer.template")?;
    let d = &s.doc()?.doc;
    let ids: Vec<NodeId> = ids.into_iter().filter(|id| d.node(*id).is_some_and(Node::is_layer)).collect();
    let Some(first) = ids.first().and_then(|id| d.node(*id)) else { return Err(bad("layer.template", "select a layer")) };
    let on = switch_or(p, "on", !first.is_template(), "layer.template")?;
    s.execute("layer.setProps", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "template": on}))?;
    Ok(json!({ "on": on }))
}

/// Whether `id` is the clipping path of the clip group or clipping layer that holds it.
pub(super) fn is_clipping_path(d: &Document, id: NodeId) -> bool {
    d.position(id).is_some_and(|(parent, i, _)| parent.and_then(|p| d.node(p)).and_then(Node::clipping_path_index) == Some(i))
}

/// The clipping paths that the art of a layer or group is in.
pub(super) struct ClippingPathsAround {
    holder: Option<NodeId>,
    /// From the outermost to the innermost, which may be the holder.
    paths: Vec<NodeId>,
    /// Whether the innermost clipping path takes its shape from every shown object of the holder, as
    /// that object is. Each container below the clipping path is a shown layer or plain group without
    /// effects. A live object, such as a compound shape or a Live Paint group, is not a plain group.
    /// The clipping path and those containers have no clipping masks of their own. The clipping path
    /// has no Pathfinder effect other than Trap that combines its objects.
    direct: bool,
    /// Whether a container from the outermost clipping path through the holder, inclusive,
    /// has a Pathfinder effect other than Trap.
    combined: bool,
}

impl ClippingPathsAround {
    /// Of the art directly in `holder` (`None`: the top level).
    pub(super) fn of(d: &Document, holder: Option<NodeId>) -> Self {
        let chain = holder.and_then(|id| d.ancestry(id)).unwrap_or_default();
        let paths: Vec<NodeId> = chain.iter().copied().filter(|id| is_clipping_path(d, *id)).collect();
        let innermost = paths.last().copied();
        let combines = |id: Option<NodeId>| id.and_then(|id| d.node(id)).is_some_and(vectorcraft_render::effects::cuts_members);
        let plain = |id: &NodeId| {
            d.node(*id).is_some_and(|n| {
                (n.is_layer() || matches!(n.kind, NodeKind::Group { .. }) && !super::flatten::is_live_group(n))
                    && n.visible
                    && !n.clips()
                    && n.appearance.effects.is_empty()
                    && n.appearance.items.iter().all(|item| item.effects().is_empty())
            })
        };
        let path_clips = innermost.and_then(|id| d.node(id)).is_some_and(Node::clips);
        let direct = !path_clips && !combines(innermost) && chain.iter().rev().take_while(|id| Some(**id) != innermost).all(plain);
        let combined = paths.first().is_some_and(|outermost| chain.iter().skip_while(|id| *id != outermost).any(|id| combines(Some(*id))));
        Self { holder, paths, direct, combined }
    }

    /// Whether art can go from `from` into this layer, or into a new layer in it, with every clipping
    /// path keeping its shape. Both can be outside every clipping path. Inside clipping paths, they
    /// must share the same clipping paths and be the same layer or both be direct. The destination
    /// must also have no combining Pathfinder effect in its clipping path ancestry.
    /// Hidden art and guides made from paths count as art: they join the shape once shown or released.
    pub(super) fn keep_shape(&self, from: &Self) -> bool {
        self.paths == from.paths && (self.paths.is_empty() || !self.combined && (self.holder == from.holder || self.direct && from.direct))
    }
}

/// Whether the objects of group `id` can go into sublayers of the layer holding it with every clipping
/// path keeping its shape. The clipping path that `id` is or is in would lose them, and a clipping
/// path that `id` is a clip group in would also take its shape from the art that `id` clips.
fn release_keeps_clipping_paths(d: &Document, id: NodeId) -> bool {
    ClippingPathsAround::of(d, d.layer_containing(id)).keep_shape(&ClippingPathsAround::of(d, Some(id)))
}

/// Objects released from a layer or group, from bottom to top. A clipping layer keeps its
/// clipping path.
fn releasable_objects(n: &Node) -> impl Iterator<Item = &Arc<Node>> {
    let clip = n.clipping_path_index().filter(|_| n.is_layer());
    let objects = n.children().into_iter().flatten().enumerate().filter(move |(i, _)| Some(*i) != clip).map(|(_, c)| c);
    objects.filter(|c| !c.is_layer() && !c.is_ruler_guide())
}

/// Whether the copies that Build makes of the objects of layer or group `id` keep the shape of every
/// clipping path `id` is or is in. A Pathfinder effect takes each copy as another object, and the glyphs
/// of copied type can lie elsewhere ([`copies_keep_glyphs`]).
fn build_keeps_clipping_paths(d: &Document, id: NodeId) -> bool {
    let around = ClippingPathsAround::of(d, Some(id));
    if around.paths.is_empty() {
        return true;
    }
    let objects: Vec<&Arc<Node>> = d.node(id).into_iter().flat_map(releasable_objects).collect();
    // The top layer keeps the originals.
    let copied = objects.split_last().map_or(&[][..], |(_, copied)| copied);
    copied.is_empty() || !around.combined && copies_keep_glyphs(copied)
}

/// Whether type in the copies that Build makes of `copied`, bottom first, is laid out as in the
/// originals. The copy of a frame that takes list numbers, a paragraph or polytonic Greek from its thread
/// starts a story of its own. Area type wraps around objects above it only, and an object with text wrap
/// options that lies below the type is above the copy of that type in a lower layer.
fn copies_keep_glyphs(copied: &[&Arc<Node>]) -> bool {
    let mut wraps_below = false;
    copied.iter().all(|o| {
        let (mut threaded, mut area) = (false, false);
        o.walk(&mut |c| {
            let wraps = c.extras().wrap.is_some();
            wraps_below |= wraps;
            if let NodeKind::Text(t) = &c.kind {
                threaded |= super::threads::holds_frame_state(t);
                area |= !wraps && matches!(t.kind, TextKind::Area { .. });
            }
        });
        !(threaded || area && wraps_below)
    })
}

/// Refuses an edit of the art in top-level layer `layer` after which type in a clipping path wraps around
/// other shapes than before.
fn keep_clipping_type_wrap(stage: EditValidation<'_>, layer: Option<NodeId>) -> Result<()> {
    let EditValidation::BeforeCommit { before, doc, .. } = stage else { return Ok(()) };
    let (mut was, mut now) = (HashMap::new(), HashMap::new());
    if let Some(layer) = layer.and_then(|id| before.node(id)) {
        clipping_type(layer, false, &mut was);
    }
    if was.is_empty() {
        return Ok(());
    }
    if let Some(layer) = layer.and_then(|id| doc.node(id)) {
        clipping_type(layer, false, &mut now);
    }
    if was.iter().any(|(id, t)| now.get(id).is_some_and(|now| !same_wrap(&t.wrap, &now.wrap))) {
        return Err(bad(
            "layer.releaseToLayers",
            "type in a clipping path would wrap around objects in another way; release the clipping mask first",
        ));
    }
    Ok(())
}

/// The type objects of `n` that are clipping paths or in one. `clips`: `n` is one or in one.
fn clipping_type<'a>(n: &'a Node, clips: bool, out: &mut HashMap<NodeId, &'a TextObject>) {
    if clips && let NodeKind::Text(t) = &n.kind {
        out.insert(n.id, t);
    }
    let path = n.clipping_path_index();
    for (i, c) in n.children().into_iter().flatten().enumerate() {
        clipping_type(c, clips || Some(i) == path, out);
    }
}

/// Whether type wraps around the same outlines with the same options in `a` and `b`. The outlines of a
/// group's members can be together in one shape or apart, and copies can repeat them. Together and apart
/// differ with Invert Wrap, where type keeps to the area that all shapes share, with a negative
/// offset, which shrinks the joined area once, and for a group that type wraps around by its bounding
/// rectangle ([`vectorcraft_text::wraps_by_box`]): such shapes compare whole.
fn same_wrap(a: &[WrapShape], b: &[WrapShape]) -> bool {
    fn same<T: PartialEq>(a: &[T], b: &[T]) -> bool {
        a == b || a.iter().all(|o| b.contains(o)) && b.iter().all(|o| a.contains(o))
    }
    if a == b {
        return true;
    }
    // The shapes that compare whole, with whether type wraps by their box, and the outlines of the others.
    type Parts = (Vec<(WrapShape, bool)>, Vec<(TextWrap, SubPath)>);
    let parts = |shapes: &[WrapShape]| -> Parts {
        let boxed = vectorcraft_text::wraps_by_box(shapes);
        let (split, whole): (Vec<_>, Vec<_>) = shapes.iter().zip(boxed).partition(|(s, by_box)| !by_box && !s.wrap.invert && s.wrap.offset >= 0.0);
        let outlines = split.into_iter().flat_map(|(s, _)| s.path.subpaths.iter().map(|p| (s.wrap, p.clone()))).collect();
        (whole.into_iter().map(|(s, by_box)| (s.clone(), by_box)).collect(), outlines)
    };
    let ((whole_a, outlines_a), (whole_b, outlines_b)) = (parts(a), parts(b));
    same(&whole_a, &whole_b) && same(&outlines_a, &outlines_b)
}

/// Whether [`can_release_to_layers`] allows Release to Layers (Build) for `id` too: its copies keep the
/// shape of every clipping path.
pub fn can_build_layers(d: &Document, id: NodeId) -> bool {
    can_release_to_layers(d, id) && build_keeps_clipping_paths(d, id)
}

/// Whether `id` is a layer or group with objects to release. A group whose release could change the
/// shape of a clipping path is excluded, and no layer or group is released while an opacity mask is
/// edited. The command also refuses a release that changes how type in a clipping path wraps, which it
/// finds out from the result.
pub fn can_release_to_layers(d: &Document, id: NodeId) -> bool {
    let released = |n: &Node| n.is_layer() || matches!(n.kind, NodeKind::Group { .. }) && release_keeps_clipping_paths(d, id);
    d.mask_edit.is_none() && d.node(id).is_some_and(|n| released(n) && releasable_objects(n).next().is_some())
}

/// Move the contents of `others` (layers give their children, anything else itself; none inside
/// another) into layer `into`, keeping the document's stacking order, then delete the emptied
/// layers. Their clipping masks are released, and so is that of `into` when an object or
/// sublayer comes in from outside it. Objects that leave an Intertwine group, another live object or
/// a compound path are settled as `layer.move` settles them ([`super::intertwine::settle_members`]).
/// Returns the roots to fit and the document before the edit when those roots may need fitting.
fn merge_into(d: &mut Document, into: NodeId, others: &[NodeId]) -> Result<(SettledWraps, Option<Document>)> {
    let listed: HashSet<NodeId> = others.iter().copied().collect();
    let own: Vec<NodeId> =
        d.node(into).and_then(|n| n.children()).map(|c| c.iter().map(|c| c.id).filter(|c| !listed.contains(c)).collect()).unwrap_or_default();
    // `rows`: the listed rows that are not layers.
    let (mut moved, mut emptied, mut rows) = (vec![], vec![], vec![]);
    for id in others {
        let n = d.node(*id).ok_or(EngineError::NoNode(*id))?;
        if n.is_layer() {
            moved.extend(n.children().into_iter().flatten().map(|c| c.id));
            emptied.push(*id);
        } else {
            moved.push(*id);
            rows.push(*id);
        }
    }
    let placed = super::intertwine::Placed::leaving(d, &rows, Some(into));
    let left = super::intertwine::groups_of(d, others);
    // The emptied layers' clipping masks go with them. The target's goes when an object or sublayer
    // comes in from outside it: the mask would clip it, or it would clip in place of the clipping path.
    let outside = |id: &NodeId| d.node(*id).is_some_and(|n| !n.is_ruler_guide()) && !d.ancestry(*id).is_some_and(|above| above.contains(&into));
    let released = moved.iter().any(outside).then_some(into);
    let unclipped: Vec<NodeId> = emptied.iter().copied().chain(released).collect();
    // A clipping path that clipped to where its members, or those of a group in it, overlap has the
    // outline of all of them after it.
    let masks: Vec<NodeId> = unclipped
        .iter()
        .filter_map(|id| d.node(*id)?.clipping_path())
        .filter(|c| c.holds_clip_overlap() && c.holds_text_wrap())
        .map(|c| c.id)
        .collect();
    let before = (!masks.is_empty() || super::intertwine::Placed::needs_before(&placed, &left)).then(|| d.clone());
    for id in unclipped {
        super::object::release_clip(d, id);
    }
    // Where everything is now: the merged layer stacks its contents in this order.
    let keys: HashMap<NodeId, Vec<usize>> = own.iter().chain(&moved).filter_map(|id| Some((*id, d.index_path(*id)?))).collect();
    let taken = d.remove_many(&moved)?;
    d.remove_many(&emptied)?;
    let ch = d.children_mut(Some(into))?;
    let mut all = std::mem::take(ch);
    all.extend(taken);
    all.sort_by(|a, b| keys.get(&a.id).cmp(&keys.get(&b.id)));
    // Ruler guides (the merged layers' among them) stay above the art, each kind in that order.
    all.sort_by_key(|c| c.is_ruler_guide());
    *ch = all;
    let wraps = super::intertwine::settle_members(d, &placed, &left)?.with(masks);
    Ok((wraps, before))
}

/// The layer the rows `ids` merge into, the other rows, none inside another, and what the merge does
/// to the Live Paint groups whose paths are among them, or why `layer.merge` does not take the rows.
fn merge_plan(d: &Document, ids: Vec<NodeId>) -> Result<(NodeId, Vec<NodeId>, LivePaintMove)> {
    const C: &str = "layer.merge";
    let mut seen = HashSet::new();
    let ids: Vec<NodeId> = ids.into_iter().filter(|id| d.node(*id).is_some() && seen.insert(*id)).collect();
    if ids.len() < 2 {
        return Err(bad(C, "highlight two or more rows to merge"));
    }
    // The last highlighted layer that is not inside another highlighted row: with a layer and its
    // sublayer both highlighted (Select All in the panel), the sublayer travels with its layer
    // instead of becoming the target (#2383).
    let roots: HashSet<NodeId> = row_roots(d, &ids).into_iter().collect();
    let is_layer = |id: &NodeId| d.node(*id).is_some_and(Node::is_layer);
    let into = ids
        .iter()
        .rev()
        .copied()
        .filter(is_layer)
        .find(|id| roots.contains(id))
        .or_else(|| ids.iter().rev().copied().find(is_layer))
        .ok_or_else(|| bad(C, "highlight a layer to merge into"))?;
    let around = d.ancestry(into).unwrap_or_default();
    // (Rows inside the target layer merge too: only rows inside other listed rows go with those.)
    let rest: Vec<NodeId> = ids.iter().copied().filter(|id| *id != into).collect();
    let others = row_roots(d, &rest);
    if others.iter().any(|o| around.contains(o)) {
        return Err(bad(C, "a layer can't be merged into its own sublayer"));
    }
    // Keep clipping paths in their containers. The target layer's own path can be included if it
    // stays in place. Merging a sublayer moves its children up and removes the sublayer.
    if others.iter().any(|o| is_clipping_path(d, *o) && (d.parent_of(*o) != Some(into) || is_layer(o))) {
        return Err(bad(C, "a clipping path stays in its layer or clip group; release the clipping mask first"));
    }
    // A listed layer gives the art in it, and another row leaves its layer or group. An empty layer
    // gives none.
    let target = ClippingPathsAround::of(d, Some(into));
    let keeps = |o: &NodeId| {
        let node = d.node(*o);
        if node.is_some_and(Node::is_ruler_guide) {
            return true;
        }
        let layer = node.filter(|n| n.is_layer());
        let holder = if layer.is_some() { Some(*o) } else { d.parent_of(*o) };
        // An object directly in the target keeps its place as an operand of the clipping path.
        if holder == Some(into) {
            return true;
        }
        let empty = layer.is_some_and(|n| n.children().is_none_or(|c| c.iter().all(|c| c.is_ruler_guide())));
        empty || target.keep_shape(&ClippingPathsAround::of(d, holder))
    };
    if !others.iter().all(keeps) {
        return Err(bad(C, "this can change the shape of a clipping path; release the clipping mask first"));
    }
    super::shaper::keep_source_groups(d, &others)?;
    super::object::check_moved_masks(d, &others, Some(into))?;
    let live_paint = LivePaintMove::plan(d, &others, Some(into), false)?;
    Ok((into, others, live_paint))
}

/// Merge `others` into layer `into` as [`merge_plan`] planned it.
fn merge_rows(d: &mut Document, sel: &mut Selection, into: NodeId, others: &[NodeId], live_paint: LivePaintMove) -> Result<()> {
    let (wraps, before) = d.keep_template_sources(others, |d| merge_into(d, into, others))?;
    live_paint.finish(d, sel, others)?;
    wraps.fit(before.as_ref(), d)
}

/// Whether `layer.merge` and `layer.reverse` take the highlighted rows `ids` (their first [`MAX_ROWS`]).
#[derive(Clone, Copy)]
pub struct RowsTaken {
    pub merge: bool,
    pub reverse: bool,
}

/// Checks the highlighted rows `ids`, in order, for `layer.merge` and `layer.reverse`.
pub fn rows_taken(d: &Arc<Document>, ids: &[NodeId]) -> RowsTaken {
    TAKEN.with_borrow_mut(|kept| {
        if let Some((doc, rows, taken)) = kept.as_ref()
            && std::ptr::eq(doc.as_ptr(), Arc::as_ptr(d))
            && rows == ids
        {
            return *taken;
        }
        let first: Vec<NodeId> = ids.iter().copied().take(MAX_ROWS).collect();
        let reverse = reverse_plan(d, &first).is_ok();
        let merge = merge_plan(d, first).is_ok_and(|(into, others, live_paint)| {
            can_leave(d, &others, |copy| merge_rows(copy, &mut Selection::default(), into, &others, live_paint))
        });
        let taken = RowsTaken { merge, reverse };
        *kept = Some((Arc::downgrade(d), ids.to_vec(), taken));
        taken
    })
}

/// Holds the last document version weakly, along with its ordered rows and what takes them.
type KeptRows = Option<(std::sync::Weak<Document>, Vec<NodeId>, RowsTaken)>;

// Not carried: a cache, which costs only time where it is empty.
thread_local! {
    static TAKEN: std::cell::RefCell<KeptRows> = const { std::cell::RefCell::new(None) };
}

fn merge(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = rows_param(s, p, "layer.merge")?;
    let (into, others, live_paint) = merge_plan(&s.doc()?.doc, ids)?;
    let ((), wrap_dropped) = with_dropped(|| {
        s.edit("Merge Selected", |d, sel| {
            merge_rows(d, sel, into, &others, live_paint)?;
            sel.prune(d);
            sel.deselect_uneditable(d);
            Ok(())
        })
    })?;
    let st = s.doc_mut()?;
    st.active_layer = Some(into);
    st.layer_rows = vec![into];
    let mut reply = json!({ "id": into.0 });
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

fn flatten(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "layer.flatten";
    let st = s.doc()?;
    let d = &st.doc;
    let from = match p.get("id") {
        Some(id) => Some(checked_id(s, id, C)?),
        None => st.highlighted_rows().last().copied().or(st.current_layer()),
    };
    let into = from.and_then(|id| d.layer_of(id)).ok_or_else(|| bad(C, "no layer"))?;
    if !d.node(into).is_some_and(|n| n.visible) {
        return Err(EngineError::Other("the layer to flatten into is hidden".into()));
    }
    let others: Vec<NodeId> = d.layers.iter().filter(|l| l.id != into && l.visible && !l.is_template()).map(|l| l.id).collect();
    let hidden: Vec<NodeId> = d.layers.iter().filter(|l| l.id != into && !l.visible && !l.is_template()).map(|l| l.id).collect();
    refuse_on_locked_artboard(d, &hidden, C)?;
    let ((), wrap_dropped) = with_dropped(|| {
        // test-lint: allow kept-box no envelope holds a layer
        s.edit("Flatten Artwork", |d, sel| {
            // Hidden layers are discarded with their guides.
            d.remove_many(&hidden)?;
            let (wraps, before) = merge_into(d, into, &others)?;
            wraps.fit(before.as_ref(), d)?;
            sel.prune(d);
            sel.deselect_uneditable(d);
            Ok(())
        })
    })?;
    let st = s.doc_mut()?;
    st.active_layer = Some(into);
    st.layer_rows = vec![into];
    let mut reply = json!({ "id": into.0, "discarded": hidden.len() });
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

/// The members of group `n` as they go to the layer it is in, and whether the group gave them text wrap
/// options ([`Node::members_with_text_wrap`]): its own, or those it takes along from a live object it is
/// in ([`super::textwrap::wrap_to_take_along`]). The clipping path of a clip group comes first, for the
/// lowest layer: above the type it clipped, that type would wrap around it.
fn group_members(d: &Document, n: &Node) -> (Vec<Arc<Node>>, bool) {
    let along = d.parent_of(n.id).and_then(|from| super::textwrap::wrap_to_take_along(d, n.id, from, d.layer_containing(n.id)));
    let mut n = Cow::Borrowed(n);
    if along.is_some() {
        n.to_mut().extras_mut().wrap = along;
    }
    let mut members = n.members_with_text_wrap();
    if let Some(clip) = n.clipping_path_index() {
        members[..=clip].rotate_right(1);
    }
    (members, n.text_wrap_for_members().is_some())
}

/// Object `o` in a layer that Build makes. When a layer below holds it too, with the text wrap options its
/// group gave it (`again`), it goes without them, so type wraps around it once. Area type keeps them:
/// without them it would wrap around the objects above it. So does hidden area type, which can be shown
/// later.
fn built(mut o: Arc<Node>, again: bool) -> Arc<Node> {
    let mut holds_area_type = false;
    o.walk(&mut |c| holds_area_type |= matches!(&c.kind, NodeKind::Text(t) if matches!(t.kind, TextKind::Area { .. })));
    if again && !holds_area_type {
        Arc::make_mut(&mut o).clear_shown_text_wrap();
    }
    o
}

fn release(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "layer.releaseToLayers";
    let build = switch_or(p, "build", false, C)?;
    let st = s.doc()?;
    let id = match object_param(p, "id", C)? {
        Some(id) => id,
        None => match st.highlighted_rows().as_slice() {
            [id] => *id,
            _ => st.current_layer().ok_or_else(|| bad(C, "no layer"))?,
        },
    };
    let n = st.doc.node(id).ok_or(EngineError::NoNode(id))?;
    let group = match n.kind {
        NodeKind::Layer { .. } => false,
        NodeKind::Group { .. } if !release_keeps_clipping_paths(&st.doc, id) => {
            return Err(bad(C, "this can change the shape of a clipping path; release the clipping mask first"));
        }
        NodeKind::Group { .. } => true,
        _ => return Err(bad(C, "release a layer or a group")),
    };
    if build && !build_keeps_clipping_paths(&st.doc, id) {
        return Err(bad(C, "copies can change the shape of a clipping path; release the clipping mask first"));
    }
    // The bottom of the layer, over a clipping path that lies there.
    let layer_insert_index = usize::from(n.clipping_path_index() == Some(0));
    // Its objects, bottom first (sublayers, ruler guides and a layer's clipping path stay as they are).
    let (objects, wraps): (Vec<Arc<Node>>, bool) = if group {
        let (members, wraps) = group_members(&st.doc, n);
        (members.into_iter().filter(|c| !c.is_layer() && !c.is_ruler_guide()).collect(), wraps)
    } else {
        (releasable_objects(n).cloned().collect(), false)
    };
    // Whether a guide in the group has the group's text wrap options too, as its clipping path does.
    let guides_too = n.holds_only_guides() || n.clipping_path_index().is_some();
    let ids: Vec<NodeId> = objects.iter().map(|c| c.id).collect();
    if objects.is_empty() {
        return Err(EngineError::Other("there are no objects to release".into()));
    }
    if build {
        // Each object is copied into every new layer above its own but the top one, which keeps the objects.
        super::object::check_copied_objects(objects.iter().rev().enumerate().map(|(above, o)| (&**o, above)))?;
    }
    // A group's objects leave the live object it is in.
    let into = st.doc.layer_containing(id);
    let freed = group && st.doc.parent_of(id).is_some_and(|from| super::textwrap::leaves_live_object(&st.doc, from, into));
    // The layers that keep separated clipping paint out of their effect bounds, when this is such paint.
    let kept_out = super::addons::layers_keeping_out(&st.doc, id);
    let top = st.doc.layer_of(id);
    let to_layers = |d: &mut Document, sel: &mut Selection| -> Result<Vec<NodeId>> {
        let before = freed.then(|| d.clone());
        // A group's objects go into sublayers of the layer holding it, where it was.
        let (parent, index) = if group {
            let layer = d.layer_containing(id).ok_or(EngineError::NoNode(id))?;
            let (par, i, _) = d.position(id).ok_or(EngineError::NoNode(id))?;
            if par == Some(layer) { (layer, i) } else { (layer, usize::MAX) }
        } else {
            (id, layer_insert_index)
        };
        let new = d.keep_template_sources(&[id], |d| -> Result<Vec<NodeId>> {
            // test-lint: allow unsettled-members the objects leave a layer, or a group whose text wrap `group_members` gives them
            let removed = d.remove_many(&ids)?;
            let originals = if group {
                d.remove(id)?;
                &objects
            } else {
                &removed
            };
            let mut names = NewLayers::of(d);
            let mut layers = Vec::with_capacity(originals.len());
            let last = originals.len().saturating_sub(1);
            for k in 0..originals.len() {
                let mut layer = names.make(d, None);
                let held: Vec<Arc<Node>> = if build {
                    // Copies of the objects below and itself; the top layer keeps the originals.
                    let all = originals.get(..=k).unwrap_or_default();
                    let all = if k == last { all.to_vec() } else { d.reid_connector_parts(all).into_iter().map(Arc::new).collect() };
                    // A guide among artwork has its own options, which the group did not give it.
                    let given = |o: &Node| wraps && (guides_too || !o.holds_only_guides());
                    let again = all.iter().enumerate().map(|(i, o)| i < k && given(o)).collect::<Vec<_>>();
                    all.into_iter().zip(again).map(|(o, again)| built(o, again)).collect()
                } else {
                    originals.get(k).cloned().into_iter().collect()
                };
                if let Some(ch) = layer.children_mut() {
                    ch.extend(held);
                }
                names.add(&layer);
                layers.push(Arc::new(layer));
            }
            let new: Vec<NodeId> = layers.iter().map(|l| l.id).collect();
            let ch = d.children_mut(Some(parent))?;
            // Below the parent's ruler guides.
            let at = index.min(Node::guide_run_start(ch));
            ch.splice(at..at, layers);
            super::addons::keep_out(d, &kept_out, id, &new);
            Ok(new)
        })?;
        // Copied type whose layout caches `reid` dropped has them again.
        if build {
            super::typecmd::refresh_bounds_of(d, &new);
        }
        if let Some(before) = &before {
            super::intertwine::fit_freed_wraps(before, d, new.iter().copied())?;
        }
        sel.prune(d);
        Ok(new)
    };
    let label = if build { "Release to Layers (Build)" } else { "Release to Layers (Sequence)" };
    let (new, wrap_dropped) = with_dropped(|| s.edit_validated(label, to_layers, |stage| keep_clipping_type_wrap(stage, top)))?;
    s.doc_mut()?.layer_rows = new.clone();
    let mut reply = json!({ "ids": new.iter().map(|i| i.0).collect::<Vec<_>>() });
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

/// The places that Reverse Order turns around among the rows `ids`, for each layer or group holding two
/// or more of them (None: the top-level layers), or why `layer.reverse` does not take them. A row whose
/// place gives it its role ([`keeps_place`]) is left out. A layer's ruler guides (true in the key) lie
/// above its art, so they are turned around apart from it.
fn reverse_plan(d: &Document, ids: &[NodeId]) -> Result<ReversedSlots> {
    let mut by_parent = ReversedSlots::new();
    for id in row_roots(d, ids).into_iter().filter(|id| !keeps_place(d, *id)) {
        if let Some((parent, i, _)) = d.position(id) {
            by_parent.entry((parent, d.node(id).is_some_and(Node::is_ruler_guide))).or_default().push(i);
        }
    }
    by_parent.retain(|_, slots| slots.len() >= 2);
    if by_parent.is_empty() {
        return Err(bad(
            "layer.reverse",
            "highlight two or more objects, sublayers or ruler guides of one layer or group, or two or more top-level layers; a clipping path, a Shaper Group's sources group and a Repeater's boundary keep their places, and ruler guides are reversed apart from the art",
        ));
    }
    Ok(by_parent)
}

/// The places [`reverse_plan`] finds, by the container and whether they hold ruler guides.
type ReversedSlots = HashMap<(Option<NodeId>, bool), Vec<usize>>;

/// Whether another object in the place of `id` would take over its role: the clipping path of a clip
/// group or clipping layer, the sources group of a Shaper Group, or the boundary of a Repeater.
fn keeps_place(d: &Document, id: NodeId) -> bool {
    let boundary = || match d.parent_of(id).and_then(|p| d.node(p)).map(|p| &p.kind) {
        Some(NodeKind::Repeat(r)) => r.boundary().is_some_and(|b| b.id == id),
        _ => false,
    };
    is_clipping_path(d, id) || super::shaper::is_source_group(d, id) || boundary()
}

fn reverse(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = rows_param(s, p, "layer.reverse")?;
    let by_parent = reverse_plan(&s.doc()?.doc, &ids)?;
    s.edit("Reverse Order", |d, _| {
        for ((par, _), mut slots) in by_parent {
            slots.sort_unstable();
            let ch = d.children_mut(par)?;
            let nodes: Vec<Arc<Node>> = slots.iter().filter_map(|i| ch.get(*i).cloned()).collect();
            for (slot, n) in slots.iter().zip(nodes.into_iter().rev()) {
                if let Some(c) = ch.get_mut(*slot) {
                    *c = n;
                }
            }
        }
        Ok(())
    })?;
    ok()
}

fn locate(s: &mut Session, p: &Value) -> Result<Value> {
    let id = object_param(p, "id", "layer.locate")?;
    let layers_only = switch_or(p, "layersOnly", false, "layer.locate")?;
    let st = s.doc_mut()?;
    // With no id, the frontmost selected object in the stacking order, whatever order it was selected in.
    let id = id.or_else(|| st.selection.in_paint_order(&st.doc).last().copied()).ok_or_else(|| bad("layer.locate", "nothing selected"))?;
    let mut ancestry = st.doc.ancestry(id).ok_or(EngineError::NoNode(id))?;
    if layers_only {
        // Locate Layer: the innermost layer or sublayer holding the object (a layer locates itself).
        let at = ancestry.iter().rposition(|a| st.doc.node(*a).is_some_and(Node::is_layer)).ok_or(EngineError::NoNode(id))?;
        ancestry.truncate(at + 1);
    }
    let row = ancestry.last().copied().ok_or(EngineError::NoNode(id))?;
    st.layer_rows = vec![row];
    st.layers_reveal = Some(crate::LayersReveal::Row(row));
    st.revision += 1;
    let ancestry: Vec<u64> = ancestry.iter().map(|i| i.0).collect();
    Ok(if layers_only { json!({ "id": row.0, "objectId": id.0, "ancestry": ancestry }) } else { json!({ "id": id.0, "ancestry": ancestry }) })
}
