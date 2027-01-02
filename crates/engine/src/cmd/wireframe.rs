//! Window › 3D and Materials › Quick Actions › Expand as Wireframes: each object with a 3D effect
//! becomes a group of stroked paths, the edges of the faces its effect draws.

use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::appearance::AppearanceItem;
use vectorcraft_doc::{Appearance, Document, LineJoin, Node, NodeId, NodeKind, Selection, StrokeLayer};
use vectorcraft_render::effects::{self, WireStrokes};

use super::edit::check_editable;
use super::{CommandSpec, Result, Session, bad, checked_ids_or_selection, cmd, given, has_doc, switch_or};

const C: &str = "effect.expandAsWireframes";

/// The name of the undo step.
const LABEL: &str = "Expand as Wireframes";

/// The weight of a wireframe edge's stroke, in points (VectorCraft's own).
pub const WIRE_WEIGHT: f64 = 0.5;

/// The param that tells what the strokes give ([`wire_strokes`]).
const SINGLE_LINES: &str = "singleLineStrokes";

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "effect.expandAsWireframes",
        "Expand as Wireframes",
        [],
        None,
        "{ids?: [..] (default: the selected objects; an object with a 3D effect that is hidden, locked or on a locked artboard is refused), singleLineStrokes?: bool (default: the wireframesTraceStrokesAsLines preference, off unless changed)} replace each object that has a visible 3D effect (Extrude & Bevel, Revolve, Inflate, Rotate or one of their 3D (Classic) forms, on the object or on its fills and strokes) with a group of paths: the edges of the faces the effect draws, as the object is turned and projected now, each edge once (edges that meet end to end make one path, closed where it comes back to its start; curved edges stay curves; geometry effects after the 3D effect, on the object or on a fill or stroke, reshape them too; a stroke gives the edges of the band it is outlined to, both sides of it; with singleLineStrokes a stroked shape gives its own path, once and without arrowheads, with Rotate, and the edges of the solid inside its path with Extrude & Bevel and Inflate, where a shape with an open or a straight subpath, or with parts of its path that run along each other, keeps both sides of its strokes, as a stroke in a clipping group does with any effect; Revolve sweeps the path itself either way), stroked 0.5 pt black with round joins and no fill (VectorCraft's own); the group takes the object's place, id, name, opacity, blending mode, opacity mask, attributes, slice and text wrap and is selected (a layer stays a layer holding the edges, which are selected, and its ruler guides and paths made into guides). Without ids, a selected member of a compound shape stands for the compound shape when a visible 3D effect is on the shape itself (one on its fill or stroke does not count), unless the member is targeted by its circle in the Layers panel. Paths of a compound path stand for the compound path, which without ids can stand for a compound shape around it in the same way. Objects without a visible 3D effect are left as they are. One undo step. An error, with nothing changed, when no object is selected or given, when none has a visible 3D effect, when an object's solid can't be built or the canvas draws its source art in its place, or when one object's wireframe has more than 1,000,000 edges → {ids}",
        has_doc,
        expand_as_wireframes
    )]
}

/// A wireframe edge's appearance: a 0.5 pt black stroke with round joins and no fill.
fn wire_appearance() -> Appearance {
    let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), WIRE_WEIGHT);
    stroke.join = LineJoin::Round;
    Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() }
}

/// The guides (ruler guides and paths made into guides) of layer `n` and then those of the groups
/// and sublayers inside it, in order, added to `out`. A guide from a hidden or locked sublayer, or
/// from one inside a hidden or locked group or sublayer, is hidden or locked itself.
fn guides(n: &Node, hidden: bool, locked: bool, out: &mut Vec<Arc<Node>>) {
    let Some(children) = n.children() else { return };
    for c in children.iter().filter(|c| c.is_guide()) {
        let mut g = c.clone();
        if hidden || locked {
            let g = Arc::make_mut(&mut g);
            g.visible &= !hidden;
            g.locked |= locked;
        }
        out.push(g);
    }
    for c in children.iter().filter(|c| !c.is_guide()) {
        guides(c, hidden || !c.visible, locked || c.locked, out);
    }
}

/// Error unless `p` is an object or null whose [`SINGLE_LINES`], when given, is true or false.
pub(super) fn check_params(p: &Value) -> Result<()> {
    if !matches!(p, Value::Null | Value::Object(_)) {
        return Err(bad(C, "params must be an object"));
    }
    switch_or(p, SINGLE_LINES, false, C).map(|_| ())
}

/// What the strokes give: the `singleLineStrokes` param, else the 3D and Materials panel's Trace
/// Strokes as Single Lines. Noted in the journal, so a replay gives the same edges whatever the
/// preference is at the time. A saved step without the param was recorded before the preference
/// existed, so its strokes are outlined.
fn wire_strokes(s: &mut Session, p: &Value) -> Result<WireStrokes> {
    let single = switch_or(p, SINGLE_LINES, s.prefs.wireframes_trace_strokes_as_lines && !s.replaying(), C)?;
    s.note_journal(SINGLE_LINES, json!(single));
    Ok(if single { WireStrokes::SingleLines } else { WireStrokes::Outlined })
}

fn expand_as_wireframes(s: &mut Session, p: &Value) -> Result<Value> {
    check_params(p)?;
    let strokes = wire_strokes(s, p)?;
    let roots = checked_ids_or_selection(s, p, C)?;
    if roots.is_empty() {
        return Err(bad(C, "select an object with a 3D effect, or give its id in ids"));
    }
    // Every wireframe is built before the edit, so a failure leaves the document and its history as
    // they are.
    let st = s.doc()?;
    let d = &st.doc;
    // A path inside a compound path stands for the compound path, which draws it, and a selected member
    // of a compound shape can stand for the compound shape, which then also expands its other members.
    let has_3d = |n: &Node| effects::has_revolve(n) || effects::has_solid(n);
    let roots: Vec<NodeId> = if given(p, "ids").is_some() {
        let targets: Vec<NodeId> = roots.into_iter().filter(|id| d.node(super::path::compound_or_self(d, *id)).is_some_and(has_3d)).collect();
        check_editable(d, &targets, C)?;
        targets.into_iter().map(|id| super::path::compound_or_self(d, id)).collect()
    } else {
        super::edit::outermost(d, roots.into_iter().filter_map(|id| st.three_d_subject(id)).map(|n| n.id).collect())
    };
    let within = effects::three_d_document(d, roots.iter().filter_map(|id| d.node(*id)));
    let mut wires = vec![];
    let mut seen = std::collections::HashSet::new();
    for id in roots {
        // An id given twice is expanded once.
        if !seen.insert(id) {
            continue;
        }
        let Some(n) = d.node(id) else { continue };
        if !has_3d(n) {
            continue;
        }
        let wire = effects::three_d_wireframe_with(Some(&within), n, strokes).map_err(|e| bad(C, format!("object {}: {e}", id.0)))?;
        wires.push((id, wire));
    }
    if wires.is_empty() {
        return Err(bad(C, "no selected or given object has a visible 3D effect"));
    }
    let drawn: Vec<NodeId> = wires.iter().map(|(id, _)| *id).collect();
    let replace = |d: &mut Document, sel: &mut Selection| {
        let mut out = vec![];
        let mut selected = vec![];
        for (id, wire) in wires {
            let Some(source) = d.node(id) else { continue };
            if matches!(source.kind, NodeKind::Layer { .. }) {
                // A layer stays a layer: its members become the edges, and its 3D effect is removed.
                // Its guides and those of its sublayers are not art: they stay, after the edges.
                let mut layer = source.clone();
                let mut kept = vec![];
                guides(source, false, false, &mut kept);
                let mut children: Vec<Arc<Node>> = wire.into_iter().map(|path| Arc::new(Node::path(d.alloc_id(), path, wire_appearance()))).collect();
                selected.extend(children.iter().map(|c| c.id));
                children.extend(kept);
                if let Some(members) = layer.children_mut() {
                    *members = children;
                }
                layer.appearance = Default::default();
                if let Some(slot) = d.node_mut(id) {
                    *slot = layer;
                    out.push(id);
                }
                continue;
            }
            // The group keeps the object's name, visibility, lock, bounding box angle, transparency
            // (opacity, blending mode, isolation, knockout and opacity mask), attributes, slice and text
            // wrap.
            let mut group = Node::group(id, vec![]);
            group.name = source.name.clone();
            group.visible = source.visible;
            group.locked = source.locked;
            group.opacity = source.opacity;
            group.blend = source.blend;
            group.isolate = source.isolate;
            group.knockout = source.knockout;
            group.knockout_shape = source.knockout_shape;
            group.bbox_angle = source.bbox_angle;
            let extras = source.extras();
            let (mask, attrs, slice, wrap) = (extras.mask.clone(), extras.attrs.clone(), extras.slice.clone(), extras.wrap);
            if mask.is_some() || attrs.is_some() || slice.is_some() || wrap.is_some() {
                let mut e = group.extras_mut();
                e.mask = mask;
                e.attrs = attrs;
                e.slice = slice;
                e.wrap = wrap;
            }
            let children = wire.into_iter().map(|path| Arc::new(Node::path(d.alloc_id(), path, wire_appearance()))).collect();
            group.kind = NodeKind::Group { children, clip: false };
            if let Some(slot) = d.node_mut(id) {
                *slot = group;
                out.push(id);
                selected.push(id);
            }
        }
        sel.set(selected);
        out
    };
    // The edges reach past the outline that a 3D effect is on.
    let ids = s.edit(LABEL, |d, sel| Ok(d.keep_envelope_sources(&drawn, |d| replace(d, sel))))?;
    Ok(json!({ "ids": ids.iter().map(|id| id.0).collect::<Vec<_>>() }))
}

#[cfg(test)]
mod tests;
