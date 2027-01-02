use std::collections::HashSet;

pub(in super::super) use vectorcraft_flatten::envelope::{ENVELOPE_EFFECT_INCOMPLETE, ENVELOPE_STROKE_TOO_COMPLEX, envelope_art};
use vectorcraft_flatten::own_paint::PaintScope;
use vectorcraft_render::effects::{member_shapes, take_group_effects};

use super::super::expand::{LEFT_AS_THEY_ARE, before_changing, report_left_because};
use super::super::flatten::in_clipping_path;
use super::super::intertwine::{fit_expanded_wraps, fit_freed_wraps};
use super::super::object::choice;
use super::super::pathops::with_trim_param;
use super::super::textwrap_results::{warn_dropped, with_dropped};
use super::common::{ids_json, in_knockout_group, is_envelope, selected_of, whole_roots_param, wrap};
use super::mesh::{
    check_edited_mesh_bounds, contents_edited, envelope_edit_grid, handle_param, index_param, is_top_object, mesh_envelope, place_outline_point,
    warp_point_stays, whole,
};
use super::{
    Affine, Appearance, Arc, Beside, Color, Document, EngineError, EnvelopeKind, EnvelopeMap, EnvelopeOptions, Node, NodeId, NodeKind, Paint,
    PathData, Point, PreserveShape, Result, Selection, Session, Value, bad, check_numbers, f64_or, f64_req, json, live, object_param, ok, switch_or,
    text_param,
};

// ---------- Envelope ----------

/// The number keys of a warp: `bend`, and the two distortions by their short and long names.
const WARP_NUMBERS: &[&str] = &["bend", "h", "v", "horizontalDistortion", "verticalDistortion"];

fn warp_kind(p: &Value, cmd: &str, cur: Option<&EnvelopeKind>) -> Result<EnvelopeKind> {
    check_numbers(p, WARP_NUMBERS, cmd)?;
    // A new warp takes its style's Bézier net; an edited one keeps the map it has unless `version`
    // names one.
    let (mut style, mut bend, mut h, mut v, mut horizontal, mut version) = ("arc".to_string(), 50.0, 0.0, 0.0, true, live::WARP_NET);
    if let Some(EnvelopeKind::Warp { style: s0, bend: b0, h: h0, v: v0, horizontal: z0, version: n0 }) = cur {
        (style, bend, h, v, horizontal, version) = (s0.clone(), *b0, *h0, *v0, *z0, *n0);
    }
    if let Some(n) = p.get("version") {
        version = live::warp_version(n).ok_or_else(|| bad(cmd, format!("`version` must be 0 or {}", live::WARP_NET)))?;
    }
    if let Some(s) = text_param(p, "style", cmd)? {
        let s = s.strip_prefix("warp.").unwrap_or(s);
        if live::WarpStyle::from_id(s).is_none() {
            return Err(bad(cmd, format!("unknown warp style `{s}`")));
        }
        style = s.to_string();
    }
    // A percentage that is left out keeps its value, moved into the range when a file gave one outside it.
    let percent = |key: &str, now: f64| crate::cmd::number_in(p, key, now.clamp(-100.0, 100.0), (-100.0, 100.0), cmd);
    bend = percent("bend", bend)?;
    h = percent("h", percent("horizontalDistortion", h)?)?;
    v = percent("v", percent("verticalDistortion", v)?)?;
    let given = switch_or(p, "horizontal", horizontal, cmd)?;
    horizontal = match choice(p, cmd, "orientation", &["horizontal", "vertical"])? {
        Some(o) => o == "horizontal",
        None => given,
    };
    Ok(EnvelopeKind::Warp { style, bend, h, v, horizontal, version })
}

/// The options and fidelity new envelopes get (Envelope Options with no envelope selected).
fn envelope_defaults(s: &Session) -> (EnvelopeOptions, f64) {
    s.envelope_defaults.unwrap_or((EnvelopeOptions::NEW, live::default_fidelity()))
}

/// A new envelope around `content`, with the text wrap options its objects share
/// ([`Node::gather_text_wrap`]).
fn envelope(id: NodeId, content: Vec<Arc<Node>>, kind: EnvelopeKind, (options, fidelity): (EnvelopeOptions, f64)) -> Node {
    let mut n =
        Node::new(id, NodeKind::Envelope { content, kind: Box::new(kind), fidelity, editing: false, options, frame: Box::new(Affine::IDENTITY) });
    n.gather_text_wrap();
    n
}

/// `rows` and `cols` (or `columns`), whole numbers 1..50 each, defaulting to `default`.
pub(super) fn rows_cols(p: &Value, cmd: &str, default: (u32, u32)) -> Result<(u32, u32)> {
    check_numbers(p, &["rows", "cols", "columns"], cmd)?;
    let rows = f64_or(p, "rows", default.0 as f64);
    let cols_key = if p.get("cols").and_then(Value::as_f64).is_some() { "cols" } else { "columns" };
    let cols = f64_or(p, cols_key, default.1 as f64);
    if !(1.0..=50.0).contains(&rows) || !(1.0..=50.0).contains(&cols) {
        return Err(bad(cmd, "rows and cols must be 1..50"));
    }
    Ok((whole(rows, "rows", cmd)? as u32, whole(cols, cols_key, cmd)? as u32))
}

pub(super) fn env_make_warp(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.envelope.makeWithWarp";
    let kind = warp_kind(p, C, None)?;
    let roots = whole_roots_param(s, p, C)?;
    if roots.is_empty() {
        return Err(EngineError::Other("nothing selected".into()));
    }
    let defaults = envelope_defaults(s);
    let id = s.edit("Make Envelope", |d, sel| wrap(d, sel, &roots, C, |id, content| envelope(id, content, kind, defaults)))?;
    Ok(json!({ "id": id.0 }))
}

/// A mesh envelope of `rows`×`cols` patches for an envelope with map `map`: following its
/// current surface (`maintain`), or a flat grid over its content.
fn mesh_kind(map: &EnvelopeMap, maintain: bool, rows: u32, cols: u32) -> EnvelopeKind {
    if !maintain {
        return EnvelopeKind::Mesh { rows, cols, points: map.grid(rows, cols), handles: vec![] };
    }
    // The surface's points with handles along it: the grid lines keep the current shape.
    mesh_envelope(&map.surface_mesh(rows, cols, Color::BLACK))
}

pub(super) fn env_make_mesh(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.envelope.makeWithMesh";
    let (rows, cols) = rows_cols(p, C, (4, 4))?;
    let roots = whole_roots_param(s, p, C)?;
    let st = s.doc()?;
    let nodes: Vec<Arc<Node>> = roots.iter().filter_map(|id| st.doc.node(*id).cloned()).map(Arc::new).collect();
    let src = live::envelope_content_bounds(&nodes).ok_or_else(|| bad(C, "selection has no bounds"))?;
    let kind = EnvelopeKind::Mesh { rows, cols, points: live::grid_points(src, rows, cols), handles: vec![] };
    let defaults = envelope_defaults(s);
    let id = s.edit("Make Envelope", |d, sel| wrap(d, sel, &roots, C, |id, content| envelope(id, content, kind, defaults)))?;
    Ok(json!({ "id": id.0 }))
}

/// Path data of a path or compound path.
pub(super) fn outline_of(n: &Node) -> Option<PathData> {
    match &n.kind {
        NodeKind::Path { path, .. } => Some(path.clone()),
        NodeKind::Compound { children, .. } => {
            Some(PathData::new(children.iter().filter_map(|c| c.path_data()).flat_map(|p| p.subpaths.clone()).collect()))
        }
        _ => None,
    }
}

pub(super) fn env_make_top(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.envelope.makeWithTopObject";
    let roots = whole_roots_param(s, p, C)?;
    if roots.len() < 2 {
        return Err(bad(C, "select the content and a path on top"));
    }
    let Some((&top, content)) = roots.split_last() else { return Err(bad(C, "select the content and a path on top")) };
    let content = content.to_vec();
    let path = s.doc()?.doc.node(top).and_then(outline_of).filter(|p| p.bounds().is_some()).ok_or_else(|| bad(C, "the top object must be a path"))?;
    let defaults = envelope_defaults(s);
    let kind = EnvelopeKind::top_object(path);
    let id = s.edit("Make Envelope", |d, sel| {
        d.keep_template_sources(&roots, |d| {
            let id = wrap(d, sel, &content, C, |id, content| envelope(id, content, kind, defaults))?;
            d.remove(top)?;
            Ok(id)
        })
    })?;
    Ok(json!({ "id": id.0 }))
}

/// The kind `f` makes of each selected envelope (from the envelope and its current kind).
fn reshaped(s: &Session, f: impl Fn(&Node, &EnvelopeKind) -> Result<EnvelopeKind>) -> Result<Vec<(NodeId, EnvelopeKind)>> {
    let doc = &s.doc()?.doc;
    let mut out = vec![];
    for e in selected_of(s, is_envelope) {
        if let Some(n) = doc.node(e)
            && let NodeKind::Envelope { kind, .. } = &n.kind
        {
            out.push((e, f(n, kind)?));
        }
    }
    Ok(out)
}

/// Give each envelope of `kinds` its new kind (as one undo step `label`, and none when every envelope has its kind
/// already).
fn set_kinds(s: &mut Session, label: &str, mut kinds: Vec<(NodeId, EnvelopeKind)>) -> Result<Value> {
    let doc = &s.doc()?.doc;
    kinds.retain(|(e, k)| !matches!(doc.node(*e).map(|n| &n.kind), Some(NodeKind::Envelope { kind, .. }) if **kind == *k));
    if kinds.is_empty() {
        return ok();
    }
    s.edit(label, |d, _| {
        for (e, k) in kinds {
            if let Some(NodeKind::Envelope { kind, .. }) = d.node_mut(e).map(|n| &mut n.kind) {
                **kind = k;
            }
        }
        Ok(())
    })?;
    ok()
}

pub(super) fn env_reset_warp(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.envelope.resetWithWarp";
    let kinds = reshaped(s, |_, k| warp_kind(p, C, Some(k)))?;
    set_kinds(s, "Reset with Warp", kinds)
}

pub(super) fn env_reset_mesh(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.envelope.resetWithMesh";
    let maintain = switch_or(p, "maintainShape", true, C)?;
    let kinds = reshaped(s, |env, kind| {
        let own = match kind {
            EnvelopeKind::Mesh { rows, cols, .. } => (*rows, *cols),
            _ => (4, 4),
        };
        let (rows, cols) = rows_cols(p, C, own)?;
        let map = EnvelopeMap::of(env).ok_or_else(|| bad(C, "the envelope's content has no bounds"))?;
        // A mesh with these counts has the shape to maintain already. Sampling its surface would change its handles.
        if maintain && matches!(kind, EnvelopeKind::Mesh { .. }) && own == (rows, cols) {
            return Ok(kind.clone());
        }
        Ok(mesh_kind(&map, maintain, rows, cols))
    })?;
    set_kinds(s, "Reset with Mesh", kinds)
}

/// `v` with an envelope's options and fidelity added.
fn envelope_options_json(mut v: Value, o: &EnvelopeOptions, fidelity: f64) -> Value {
    v["fidelity"] = json!(fidelity);
    v["antiAlias"] = json!(o.anti_alias);
    v["preserveShape"] = json!(o.preserve_shape.id());
    v["distortAppearance"] = json!(o.distort_appearance);
    v["distortLinearGradients"] = json!(o.distort_linear_gradients);
    v["distortPatternFills"] = json!(o.distort_pattern_fills);
    if o.bounds_margin != [0.0; 4] {
        v["boundsMargin"] = json!(o.bounds_margin);
    }
    if o.bounds_shift != [0.0; 4] {
        v["boundsShift"] = json!(o.bounds_shift);
    }
    if o.keep_stroke_weight {
        v["keepStrokeWeight"] = json!(true);
    }
    v
}

/// `cur` with the options `p` sets.
fn options_param(p: &Value, cmd: &str, cur: EnvelopeOptions) -> Result<EnvelopeOptions> {
    let preserve_shape = match text_param(p, "preserveShape", cmd)? {
        Some(v) => PreserveShape::parse(v).ok_or_else(|| bad(cmd, "preserveShape must be clippingMask|transparency"))?,
        None => cur.preserve_shape,
    };
    let distort_appearance = switch_or(p, "distortAppearance", cur.distort_appearance, cmd)?;
    // It says how Distort Appearance bends, and goes with it.
    if switch_or(p, "keepStrokeWeight", false, cmd)? && !distort_appearance {
        return Err(bad(cmd, "keepStrokeWeight needs distortAppearance"));
    }
    Ok(EnvelopeOptions {
        anti_alias: switch_or(p, "antiAlias", cur.anti_alias, cmd)?,
        preserve_shape,
        distort_appearance,
        distort_linear_gradients: switch_or(p, "distortLinearGradients", cur.distort_linear_gradients, cmd)?,
        distort_pattern_fills: switch_or(p, "distortPatternFills", cur.distort_pattern_fills, cmd)?,
        bounds_margin: cur.bounds_margin,
        bounds_shift: cur.bounds_shift,
        keep_stroke_weight: distort_appearance && switch_or(p, "keepStrokeWeight", cur.keep_stroke_weight, cmd)?,
    })
}

pub(super) fn env_info(s: &mut Session, _: &Value) -> Result<Value> {
    let doc = &s.doc()?.doc;
    let env = selected_of(s, is_envelope).into_iter().find_map(|e| Some((e, &doc.node(e)?.kind)));
    let Some((id, NodeKind::Envelope { kind, fidelity, editing, options, .. })) = env else {
        let (options, fidelity) = envelope_defaults(s);
        return Ok(envelope_options_json(json!({ "id": null }), &options, fidelity));
    };
    let v = match &**kind {
        EnvelopeKind::Warp { style, bend, h, v, horizontal, version } => {
            json!({"type": "warp", "style": style, "bend": bend, "h": h, "v": v, "horizontal": horizontal, "version": version})
        }
        EnvelopeKind::Mesh { rows, cols, .. } => json!({"type": "mesh", "rows": rows, "cols": cols}),
        EnvelopeKind::TopObject { .. } => json!({"type": "topObject"}),
    };
    let mut v = envelope_options_json(v, options, *fidelity);
    v["id"] = json!(id.0);
    v["editing"] = json!(editing);
    Ok(v)
}

/// What Release gives back as the shape of envelope `env` (of `kind`): a top object's path, or the
/// surface of a warp or mesh envelope as a gradient mesh, painted grey (id 0).
fn envelope_shape(env: &Node, kind: &EnvelopeKind) -> Option<Node> {
    let grey = Color::gray(0.25);
    let (rows, cols) = match kind {
        EnvelopeKind::TopObject { path, .. } => {
            return Some(Node::path(NodeId(0), path.clone(), Appearance::basic(Paint::solid(grey), Paint::None, 0.0)));
        }
        // The mesh itself, handles and all.
        EnvelopeKind::Mesh { rows, cols, points, handles } => {
            let mut m = live::envelope_grid(*rows, *cols, points, handles)?;
            m.points.iter_mut().for_each(|q| q.color = grey);
            return Some(Node::new(NodeId(0), NodeKind::Mesh(m)));
        }
        EnvelopeKind::Warp { .. } => (4, 4),
    };
    EnvelopeMap::of(env).map(|map| Node::new(NodeId(0), NodeKind::Mesh(map.surface_mesh(rows, cols, grey))))
}

/// The art a live object `from` (an envelope or a Repeat) releases keeps `from`'s object effects,
/// opacity, blend mode, isolation and opacity mask. Effects go on a group around the art with
/// `from`'s id, which seeds random effects. A visible Pathfinder effect is left off, as it would
/// combine the art in the group, unless a 3D effect builds faces from the art for it to combine
/// ([`take_group_effects`]). The art of a Repeater holds its boundary, which the Repeater does not
/// draw, so the effect is always left off there. `from` is still in the document. Without effects to
/// carry, a single object without transparency of its own takes the rest, else a new group around the
/// art does. As the parts of `from` never knock each other out, what takes the rest has Knockout
/// Group Off where `from`'s setting would make them ([`live::group_knockout`]). It is Off with a
/// visible 3D effect too, as the solids of a live object never knock each other out
/// ([`vectorcraft_render::effects::builds_solid`]). The objects themselves take the text wrap options
/// of `from` ([`Node::give_text_wrap`]).
pub(in super::super) fn carry_look(d: &mut Document, from: &Node, mut nodes: Vec<Node>) -> Vec<Node> {
    from.give_text_wrap(&mut nodes);
    let effects = from.effects_as_group();
    if effects.is_empty() && from.has_default_transparency() {
        return nodes;
    }
    let knockout = live::group_knockout(from, in_knockout_group(d, from.id));
    let carry = |n: &mut Node| {
        n.opacity = from.opacity;
        n.blend = from.blend;
        n.isolate = from.isolate;
        n.knockout = knockout;
        n.knockout_shape = from.knockout_shape;
        n.extras_mut().mask = from.extras().mask.clone();
    };
    if effects.is_empty()
        && let [one] = nodes.as_mut_slice()
        && one.has_default_transparency()
    {
        carry(one);
        return nodes;
    }
    let id = if effects.is_empty() { d.alloc_id() } else { from.id };
    let mut g = Node::group(id, nodes.into_iter().map(Arc::new).collect());
    carry(&mut g);
    if !effects.is_empty() {
        take_group_effects(d, &mut g, from, || in_clipping_path(d, from.id));
        if matches!(&from.kind, NodeKind::Repeat(spec) if spec.boundary().is_some()) {
            g.appearance.effects.retain(vectorcraft_doc::Effect::goes_on_art);
        }
    }
    if vectorcraft_render::effects::builds_solid(from) {
        g.knockout = vectorcraft_doc::Knockout::Off;
    }
    vec![g]
}

pub(super) fn env_release(s: &mut Session, _: &Value) -> Result<Value> {
    let envs = selected_of(s, is_envelope);
    let release = |d: &mut Document, sel: &mut Selection| {
        let before = d.clone();
        let mut out = vec![];
        let mut released = Beside::replacing(d, &envs);
        for e in &envs {
            let Some(n) = d.node(*e).cloned() else { continue };
            let NodeKind::Envelope { content, kind, .. } = &n.kind else { continue };
            let mut nodes = carry_look(d, &n, content.iter().map(|c| (**c).clone()).collect());
            if let Some(mut shape) = envelope_shape(&n, kind) {
                shape.id = d.alloc_id();
                nodes.push(shape);
            }
            out.extend(nodes.iter().map(|c| c.id));
            released.put(d, *e, nodes)?;
        }
        released.finish(d)?;
        fit_freed_wraps(&before, d, out.iter().copied())?;
        sel.set(out.iter().copied());
        Ok(out)
    };
    let (ids, wrap_dropped) = with_dropped(|| s.edit_keeping_template_sources("Release Envelope", &envs, release))?;
    let mut reply = ids_json(&ids);
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

pub(super) fn env_options(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.envelope.options";
    check_numbers(p, &["fidelity"], C)?;
    // The warp keys are checked whatever is selected: with nothing or only mesh envelopes, too.
    warp_kind(p, C, None)?;
    let fid = p.get("fidelity").and_then(Value::as_f64);
    if fid.is_some_and(|f| !(0.0..=100.0).contains(&f)) {
        return Err(bad(C, "fidelity must be 0..100"));
    }
    let envs = selected_of(s, is_envelope);
    if envs.is_empty() {
        // No envelope selected: the options new envelopes get.
        let (o, f) = envelope_defaults(s);
        s.envelope_defaults = Some((options_param(p, C, o)?, fid.unwrap_or(f)));
        return ok();
    }
    // Validate everything up front.
    let doc = &s.doc()?.doc;
    let mut updates = vec![];
    for e in &envs {
        if let Some(NodeKind::Envelope { kind, options, fidelity, .. }) = doc.node(*e).map(|n| &n.kind) {
            let next_kind = match &**kind {
                k @ EnvelopeKind::Warp { .. } => warp_kind(p, C, Some(k))?,
                k => k.clone(),
            };
            let (next_options, next_fidelity) = (options_param(p, C, *options)?, fid.unwrap_or(*fidelity));
            if next_kind != **kind || next_options != *options || next_fidelity != *fidelity {
                updates.push((*e, next_kind, next_options, next_fidelity));
            }
        }
    }
    if updates.is_empty() {
        return ok();
    }
    s.edit("Envelope Options", |d, _| {
        for (e, k, o, f) in updates {
            if let Some(NodeKind::Envelope { kind, options, fidelity, .. }) = d.node_mut(e).map(|n| &mut n.kind) {
                (**kind, *options, *fidelity) = (k, o, f);
            }
        }
        Ok(())
    })?;
    ok()
}

/// Replace envelope `id` by the group of its distorted content ([`envelope_art`]). An error leaves
/// the envelope unchanged. In a clipping path, symbol instances add nothing to the region and stay
/// undistorted instances, and the art of each placed document is clipped to its bent frame, so the
/// path clips to the same region.
fn expand_envelope(d: &mut Document, id: NodeId) -> Result<()> {
    use vectorcraft_render::effects::{expanded_clipping_live_group, expanded_live_group};
    let n = d.node(id).cloned().ok_or(EngineError::NoNode(id))?;
    let enclosing = in_knockout_group(d, id);
    let clips = crate::cmd::brushsym::InstanceClip::of(d, id).adds_nothing;
    let framed = d.stored_in_clipping_path(id);
    let clipping = in_clipping_path(d, id);
    let g = envelope_art(d, &n, enclosing, (clipping, false), "object.envelope.expand", |doc, n| {
        Ok(if clips { expanded_clipping_live_group(doc, n, framed) } else { expanded_live_group(Some(doc), n) })
    })?;
    *d.node_mut(id).ok_or(EngineError::NoNode(id))? = g;
    Ok(())
}

/// Those of the envelopes `envs` whose group adds other shapes to what a fill or stroke of a group around them
/// paints than the envelope does: the outlines of strokes that Distort Appearance bends, and the art of
/// symbol instances.
fn reshaped_envelopes(d: &Document, envs: &[NodeId]) -> Vec<NodeId> {
    let mut painted: Vec<NodeId> = envs.iter().copied().filter(|id| PaintScope::of(d, *id).is_painted()).collect();
    if painted.is_empty() {
        return painted;
    }
    let shapes = |d: &Document, id: NodeId| {
        let n = d.node(id)?.clone();
        Some(member_shapes(Some(d), &Node::group(NodeId(0), vec![Arc::new(n)])))
    };
    let mut expanded = d.clone();
    // The command fails at an envelope that can't be expanded. Only the expansion that is kept warns of untrimmed
    // loops.
    vectorcraft_doc::stroke_geometry::without_lobe_fallback(|| {
        painted.retain(|id| expand_envelope(&mut expanded, *id).is_ok() && shapes(d, *id) != shapes(&expanded, *id));
    });
    painted
}

/// Expand envelopes `envs` ([`expand_envelope`]), with the own fills and strokes of the groups around those that
/// change what these paint as paths first ([`before_changing`]). Returns the ones expanded, and puts those
/// that stay in `left`: all of them when it fails with [`LEFT_AS_THEY_ARE`].
fn expand_keeping_paint(d: &mut Document, envs: Vec<NodeId>, left: &mut Vec<NodeId>) -> Result<Vec<NodeId>> {
    let changed = reshaped_envelopes(d, &envs);
    let split = before_changing(d, &envs, &changed);
    *left = envs;
    let (ids, stay) = split?;
    *left = stay;
    d.keep_envelope_sources_each(&ids, expand_envelope)?;
    Ok(ids)
}

/// Object → Expand: each envelope in `envs` expanded ([`expand_keeping_paint`]).
pub(in super::super) fn expand_envelopes(d: &mut Document, envs: Vec<NodeId>, left: &mut Vec<NodeId>) -> Result<()> {
    expand_keeping_paint(d, envs, left).map(|_| ())
}

/// The envelopes in the subtrees of `roots` (themselves included) that Object → Expand expands
/// ([`expand_envelopes`]): not those in `held`, nor those inside other envelopes, which go with them.
pub(in super::super) fn envelopes_under(d: &Document, roots: &[NodeId], held: &HashSet<NodeId>) -> Vec<NodeId> {
    fn collect(n: &Node, held: &HashSet<NodeId>, out: &mut Vec<NodeId>) {
        if is_envelope(n) {
            if !held.contains(&n.id) {
                out.push(n.id);
            }
        } else {
            for c in n.children().into_iter().flatten() {
                collect(c, held, out);
            }
        }
    }
    let mut envs = vec![];
    for n in roots.iter().filter_map(|id| d.node(*id)) {
        collect(n, held, &mut envs);
    }
    envs
}

/// Finds envelopes whose expansion changes the shapes that group paint reaches.
pub(in super::super) fn reshaped_envelopes_under(d: &Document, roots: &[NodeId]) -> Vec<NodeId> {
    reshaped_envelopes(d, &envelopes_under(d, roots, &HashSet::new()))
}

pub(super) fn env_expand(s: &mut Session, p: &Value) -> Result<Value> {
    with_trim_param(s, p, "object.envelope.expand", |s| {
        let envs = selected_of(s, is_envelope);
        let mut left = vec![];
        let expand = |d: &mut Document, sel: &mut Selection| {
            let before = d.clone();
            let ids = expand_keeping_paint(d, envs, &mut left)?;
            fit_expanded_wraps(&before, d, &ids)?;
            sel.set(ids.iter().copied());
            Ok(ids)
        };
        // test-lint: allow kept-box `expand_keeping_paint` keeps the boxes
        let (ids, wrap_dropped) = with_dropped(|| s.edit("Expand Envelope", expand))?;
        let mut reply = ids_json(&ids);
        report_left_because(&mut reply, &left, LEFT_AS_THEY_ARE);
        warn_dropped(&mut reply, wrap_dropped);
        Ok(reply)
    })
}

pub(super) fn env_edit_contents(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.envelope.editContents";
    let envs = selected_of(s, is_envelope);
    let cur = matches!(envs.first().and_then(|e| s.doc().ok()?.doc.node(*e)).map(|n| &n.kind), Some(NodeKind::Envelope { editing: true, .. }));
    let want = switch_or(p, "editing", !cur, C)?;
    s.edit(if want { "Edit Contents" } else { "Edit Envelope" }, |d, sel| {
        let mut content_ids = vec![];
        for e in &envs {
            let Some(n) = d.node_mut(*e) else { continue };
            let start = n.extras().envelope_edit_margin;
            let mut began = None;
            if let NodeKind::Envelope { editing, content, options, frame, .. } = &mut n.kind {
                // Margins stay when the strokes reach as far as when Edit Contents began, whatever
                // transforms the envelope took before that.
                if options.bounds_margin != [0.0; 4] {
                    let now = live::stroke_margin(content, **frame, *options);
                    if want {
                        began = start.filter(|_| *editing).or(Some(now));
                    } else if *editing && start != Some(now) {
                        options.bounds_margin = now;
                    }
                }
                *editing = want;
                content_ids.extend(content.iter().map(|c| c.id));
            }
            if began != start {
                n.extras_mut().envelope_edit_margin = began;
            }
        }
        if want {
            sel.set(content_ids);
        } else {
            sel.set(envs.iter().copied());
        }
        Ok(())
    })?;
    Ok(json!({ "editing": want }))
}

pub(super) fn env_set_mesh_point(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.envelope.setMeshPoint";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing `id`"))?;
    let index = index_param(p, "index", C)?;
    let q = Point::new(f64_req(p, "x", C)?, f64_req(p, "y", C)?);
    let handle = handle_param(p, C)?;
    if s.doc()?.doc.node(id).is_some_and(is_top_object) {
        place_outline_point(s, id, (index, handle), q, p, C)?;
        return ok();
    }
    // A mesh's handles are always independent.
    switch_or(p, "independent", false, C)?;
    // A warp whose point or handle stays where it is stays a warp.
    if warp_point_stays(&s.doc()?.doc, id, index, handle, q, C)? {
        return ok();
    }
    s.edit("Move Envelope Point", |d, _| {
        let Some(n) = d.node(id) else { return Err(bad(C, "not a mesh envelope point")) };
        let NodeKind::Envelope { kind, editing, .. } = &n.kind else { return Err(bad(C, "not a mesh envelope point")) };
        if *editing {
            return Err(contents_edited(C));
        }
        // A warp's first edited point makes it a mesh envelope on its grid, in the same step.
        let converted = if matches!(**kind, EnvelopeKind::Warp { .. }) {
            let grid = envelope_edit_grid(n, C).ok_or_else(|| bad(C, "not a mesh envelope point"))??;
            Some(mesh_envelope(&grid))
        } else {
            None
        };
        let Some(NodeKind::Envelope { kind, .. }) = d.node_mut(id).map(|n| &mut n.kind) else {
            return Err(bad(C, "not a mesh envelope point"));
        };
        if let Some(converted) = converted {
            **kind = converted;
        }
        let EnvelopeKind::Mesh { rows, cols, points, handles } = &mut **kind else {
            return Err(bad(C, "not a mesh envelope point"));
        };
        if !live::valid_envelope_grid_size(*rows, *cols, points.len()) {
            return Err(bad(C, "the envelope's mesh is malformed"));
        }
        let at = *points.get(index).ok_or_else(|| bad(C, "not a mesh envelope point"))?;
        match handle {
            // The handles are offsets: they follow.
            None => points.get_mut(index).into_iter().for_each(|p| *p = q),
            Some(h) => {
                // The first handle edited fills in the smooth mesh's handles.
                if handles.len() != points.len() {
                    *handles = live::smooth_handles(*rows, *cols, points);
                }
                if let Some(hs) = handles.get_mut(index) {
                    hs[h] = q - at;
                }
            }
        }
        check_edited_mesh_bounds(d, &[id], C)
    })?;
    ok()
}
