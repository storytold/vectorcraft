//! Parallel Offset (`addon.pathtools.parallelOffset`): single-sided parallel curve offset for
//! open and closed paths (one or more copies at `1*d, 2*d, ..., count*d`, with `miter`, `round`,
//! or `bevel` corners and optional `deleteOriginal`).

use craft_geom::{FillRule, PathData, SubPath};
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Node, NodeId, NodeKind};
use vectorcraft_tools::addons::parallel_offset as tool;
use vectorcraft_tools::addons::parallel_offset::geom::{CornerJoin, OffsetError, try_offset_subpath_copies, within_limit};

use super::super::super::draw2::usize_opt;
use super::super::super::{CommandSpec, bad, checked_id, cmd, has_doc, number_or, switch_or, text_param};
use crate::{EngineError, Result, Session};

pub(crate) const COMMAND: &str = tool::COMMAND;
const LABEL: &str = "Parallel Offset";

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "addon.pathtools.parallelOffset",
        "Parallel Offset",
        ["Object", "Plug-ins", "Path Precision Tools"],
        None,
        "{id? (default: the selected paths), subpath?: index (only with a single path; default: every subpath), replace?: [id, ...] (update existing offset paths in place using `source`), source?: SubPath (used with `replace`), distance?: pt 0.01..100000 (10), side?: 1|-1 (1: +normal / outward; -1: -normal / inward; default 1), count?: 1..100 (1), joins?: \"miter\"|\"round\"|\"bevel\" (\"miter\"), miterLimit?: 1..500 (4), deleteOriginal?: bool (false)} create or adjust single-sided parallel offset curves from open or closed paths: open paths stay open stroke-only curves (so fills never cover neighboring curves), closed paths expand outward (side = 1) or inset inward (side = -1), placed in non-occluding per-contour order; clipping masks are skipped/refused; when deleteOriginal is true, removes only contours that produced a copy; selects the created paths in one undo step → {ids}",
        has_doc,
        parallel_offset
    )]
}

/// Appearance for a created offset curve: open curves drop opaque fills whenever a visible stroke
/// is present so their chord polygon never paints over earlier curves underneath.
fn offset_appearance(src: &Appearance, is_open: bool) -> vectorcraft_doc::Shared<Appearance> {
    let mut app = src.clone().without_pressure();
    if is_open {
        let has_stroke = app.items.iter().any(|item| matches!(item, AppearanceItem::Stroke(s) if s.visible && !s.paint.is_none()));
        if has_stroke {
            for item in &mut app.items {
                if let AppearanceItem::Fill(fill) = item {
                    fill.paint = Paint::None;
                }
            }
        }
    }
    vectorcraft_doc::Shared::new(app)
}

/// Collect editable non-clipping path node IDs inside `root` (itself if a path, or path children
/// of groups/compounds).
fn collect_paths(d: &Document, editable: &impl Fn(NodeId) -> bool, id: NodeId, out: &mut Vec<NodeId>) {
    let Some(node) = d.node(id) else { return };
    if !node.visible || node.locked || node.is_template() || node.is_clipping_path() || !editable(id) || tool::is_in_clipping_mask(d, id) {
        return;
    }
    match &node.kind {
        NodeKind::Path { guide: false, clipping: false, .. } => {
            if !out.contains(&id) {
                out.push(id);
            }
        }
        NodeKind::Compound { children, .. } | NodeKind::Group { children, .. } => {
            for c in children {
                collect_paths(d, editable, c.id, out);
            }
        }
        _ => {}
    }
}

fn target_ids(s: &Session, p: &Value) -> Result<Vec<NodeId>> {
    if let Some(v) = p.get("id")
        && !v.is_null()
    {
        return Ok(vec![checked_id(s, v, COMMAND)?]);
    }
    let st = s.doc()?;
    let d = &st.doc;
    let editable = d.editable();
    let mut ids = Vec::new();
    for &id in &st.selection.objects {
        collect_paths(d, &editable, id, &mut ids);
    }
    if ids.is_empty() {
        return Err(bad(COMMAND, "select a path or give `id`"));
    }
    Ok(ids)
}

struct GeneratedCopy {
    path: PathData,
    place_below: bool,
}

struct Planned {
    source_id: NodeId,
    compound_parent: Option<NodeId>,
    parent_id: Option<NodeId>,
    remove_whole: bool,
    remove_subpaths: Vec<usize>,
    rule: FillRule,
    appearance: vectorcraft_doc::Shared<vectorcraft_doc::Appearance>,
    opacity: f32,
    blend: vectorcraft_color::BlendMode,
    copies: Vec<GeneratedCopy>,
}

fn offset_err(err: OffsetError) -> EngineError {
    match err {
        OffsetError::TooComplex => bad(COMMAND, "the curve is too complex to offset safely"),
    }
}

/// Update existing offset path(s) in place from `source` at the new distance (for Up/Down arrows).
fn replace_offsets(
    s: &mut Session,
    replace_val: &Value,
    source_val: &Value,
    signed: f64,
    count: u32,
    joins: CornerJoin,
    miter_limit: f64,
) -> Result<Value> {
    let arr = replace_val.as_array().ok_or_else(|| bad(COMMAND, "`replace` must be an array of object IDs"))?;
    if arr.is_empty() {
        return Err(bad(COMMAND, "`replace` must not be empty"));
    }
    let mut replace_ids = Vec::with_capacity(arr.len());
    for v in arr {
        let id = checked_id(s, v, COMMAND)?;
        if replace_ids.contains(&id) {
            return Err(bad(COMMAND, "`replace` must not contain duplicate object IDs"));
        }
        replace_ids.push(id);
    }
    let source: SubPath = serde_json::from_value(source_val.clone()).map_err(|_| bad(COMMAND, "`source` must be a valid subpath"))?;
    let generated = try_offset_subpath_copies(&source, signed, count, joins, miter_limit).map_err(offset_err)?;
    if generated.is_empty() {
        return Err(bad(COMMAND, "the offset left no curve"));
    }
    {
        let st = s.doc()?;
        let coord_limit = st.doc.canvas.coord_limit();
        for path in &generated {
            if !within_limit(path, coord_limit) {
                return Err(bad(COMMAND, "the offset curve reaches past the canvas"));
            }
        }
        let editable = st.doc.editable();
        for &id in &replace_ids {
            let node = st.doc.node(id).ok_or(EngineError::NoNode(id))?;
            if !editable(id) {
                return Err(bad(COMMAND, "the offset path is locked or hidden"));
            }
            if tool::is_in_clipping_mask(&st.doc, id) {
                return Err(bad(COMMAND, "clipping masks cannot be offset"));
            }
            match node.kind {
                NodeKind::Path { guide: false, .. } => {}
                _ => return Err(bad(COMMAND, format!("object {} is not a path", id.0))),
            }
        }
    }

    let place_below = source.closed && signed > 0.0;
    let updated = s.edit(LABEL, |d, sel| {
        let mut kept = Vec::with_capacity(generated.len());
        let shared = generated.len().min(replace_ids.len());
        for i in 0..shared {
            let id = replace_ids[i];
            if let Some(node) = d.node_mut(id)
                && let NodeKind::Path { path, live, .. } = &mut node.kind
            {
                *path = generated[i].clone();
                *live = None;
                kept.push(id);
            }
        }
        // If fewer copies survived (e.g. closed inset collapsed), remove surplus nodes.
        for &extra in &replace_ids[shared..] {
            let _ = d.remove(extra);
        }
        // If more copies appeared (e.g. closed inset expanded back), clone template from last kept
        // while preserving outward-below vs inward-above stacking order.
        if generated.len() > shared
            && let Some(&last_id) = kept.last()
            && let Some(template) = d.node(last_id).cloned()
            && let Some((parent, idx, _)) = d.position(last_id)
        {
            let rule = match template.kind {
                NodeKind::Path { rule, .. } => rule,
                _ => FillRule::NonZero,
            };
            let mut pos = if place_below { idx } else { idx + 1 };
            for path in &generated[shared..] {
                let new_id = d.alloc_id();
                let mut node = Node::new(new_id, NodeKind::Path { path: path.clone(), rule, live: None, clipping: false, guide: false });
                node.appearance = template.appearance.clone();
                node.opacity = template.opacity;
                node.blend = template.blend;
                d.insert(parent, pos, node)?;
                if !place_below {
                    pos += 1;
                }
                kept.push(new_id);
            }
        }
        sel.set(kept.iter().copied());
        Ok(kept)
    })?;
    Ok(json!({ "ids": updated.iter().map(|i| i.0).collect::<Vec<_>>() }))
}

fn parallel_offset(s: &mut Session, p: &Value) -> Result<Value> {
    let distance = number_or(p, "distance", tool::DISTANCE, COMMAND)?;
    if !(tool::DISTANCE_RANGE.0..=tool::DISTANCE_RANGE.1).contains(&distance) {
        return Err(bad(COMMAND, format!("`distance` must be from {} to {} pt", tool::DISTANCE_RANGE.0, tool::DISTANCE_RANGE.1)));
    }
    let side = number_or(p, "side", 1.0, COMMAND)?;
    if side != 1.0 && side != -1.0 {
        return Err(bad(COMMAND, "`side` must be 1 or -1"));
    }
    let count = match p.get("count") {
        None | Some(Value::Null) => tool::COUNT,
        Some(v) => {
            let n = v.as_u64().ok_or_else(|| bad(COMMAND, "`count` must be a whole number from 1 to 100"))?;
            if !(u64::from(tool::COUNT_RANGE.0)..=u64::from(tool::COUNT_RANGE.1)).contains(&n) {
                return Err(bad(COMMAND, "`count` must be from 1 to 100"));
            }
            n as u32
        }
    };
    let joins = match text_param(p, "joins", COMMAND)? {
        None => CornerJoin::Miter,
        Some(j) => CornerJoin::from_key(j).ok_or_else(|| bad(COMMAND, "`joins` must be \"miter\", \"round\", or \"bevel\""))?,
    };
    let miter_limit = number_or(p, "miterLimit", tool::MITER_LIMIT, COMMAND)?;
    if !(tool::MITER_LIMIT_RANGE.0..=tool::MITER_LIMIT_RANGE.1).contains(&miter_limit) {
        return Err(bad(COMMAND, format!("`miterLimit` must be from {} to {}", tool::MITER_LIMIT_RANGE.0, tool::MITER_LIMIT_RANGE.1)));
    }

    if let Some(replace_val) = p.get("replace").filter(|v| !v.is_null()) {
        let source_val = p.get("source").filter(|v| !v.is_null()).ok_or_else(|| bad(COMMAND, "`replace` requires `source`"))?;
        return replace_offsets(s, replace_val, source_val, distance * side, count, joins, miter_limit);
    }

    let ids = target_ids(s, p)?;
    let delete_original = switch_or(p, "deleteOriginal", false, COMMAND)?;
    let subpath_idx = usize_opt(p, "subpath", COMMAND)?;
    if subpath_idx.is_some() && ids.len() != 1 {
        return Err(bad(COMMAND, "`subpath` can only be used with a single path"));
    }

    let st = s.doc()?;
    let d = &st.doc;
    let editable = d.editable();
    let coord_limit = d.canvas.coord_limit();
    let signed = distance * side;
    let mut plans = Vec::with_capacity(ids.len());

    for id in ids {
        let src = d.node(id).ok_or(EngineError::NoNode(id))?;
        if !editable(id) {
            return Err(bad(COMMAND, "the target path is locked or hidden"));
        }
        if tool::is_in_clipping_mask(d, id) {
            return Err(bad(COMMAND, "clipping masks cannot be offset"));
        }
        let (src_path, rule) = match &src.kind {
            NodeKind::Path { path, rule, guide: false, .. } => (path, *rule),
            _ => return Err(bad(COMMAND, format!("object {} is not a path", id.0))),
        };
        let indices: Vec<usize> = match subpath_idx {
            Some(i) => {
                if i >= src_path.subpaths.len() {
                    return Err(bad(COMMAND, format!("subpath {i} is out of range")));
                }
                vec![i]
            }
            None => (0..src_path.subpaths.len()).collect(),
        };

        let mut copies = Vec::new();
        let mut succeeded_subpaths = Vec::new();
        for &i in &indices {
            let sp = &src_path.subpaths[i];
            let generated = try_offset_subpath_copies(sp, signed, count, joins, miter_limit).map_err(offset_err)?;
            if generated.is_empty() {
                continue;
            }
            let place_below = sp.closed && signed > 0.0;
            succeeded_subpaths.push(i);
            for path in generated {
                if !within_limit(&path, coord_limit) {
                    return Err(bad(COMMAND, "the offset curve reaches past the canvas"));
                }
                copies.push(GeneratedCopy { path, place_below });
            }
        }
        if copies.is_empty() {
            continue;
        }

        let remove_whole = succeeded_subpaths.len() == src_path.subpaths.len();
        let (compound_parent, parent_id, style_owner) = match d.position(id) {
            Some((Some(par), _, _)) => {
                if let Some(par_node) = d.node(par)
                    && matches!(par_node.kind, NodeKind::Compound { .. })
                {
                    let target_parent = match d.position(par) {
                        Some((Some(grand), _, _)) => Some(grand),
                        _ => st.target_parent_for_path()?,
                    };
                    let owner = if !par_node.appearance.items.is_empty() || src.appearance.items.is_empty() { par_node } else { src };
                    (Some(par), target_parent, owner)
                } else {
                    (None, Some(par), src)
                }
            }
            _ => return Err(EngineError::NoNode(id)),
        };

        plans.push(Planned {
            source_id: id,
            compound_parent,
            parent_id,
            remove_whole,
            remove_subpaths: if remove_whole { Vec::new() } else { succeeded_subpaths },
            rule,
            appearance: style_owner.appearance.clone(),
            opacity: style_owner.opacity,
            blend: style_owner.blend,
            copies,
        });
    }
    drop(editable);

    if plans.is_empty() {
        return Err(bad(COMMAND, "the offset left no curve"));
    }

    let replaced: Vec<NodeId> = if delete_original { plans.iter().map(|plan| plan.source_id).collect() } else { vec![] };
    let created = s.edit_keeping_template_sources(LABEL, &replaced, |d, sel| {
        let mut all_created = Vec::new();
        for plan in plans {
            let anchor_id = plan.compound_parent.unwrap_or(plan.source_id);
            let (pos_below, mut pos_above) = match d.position(anchor_id) {
                Some((Some(par), idx, _)) if Some(par) == plan.parent_id => (idx, idx + 1),
                _ => (usize::MAX, usize::MAX),
            };
            for copy in plan.copies {
                let is_open = copy.path.subpaths.iter().all(|sp| !sp.closed);
                let new_id = d.alloc_id();
                let mut node = Node::new(new_id, NodeKind::Path { path: copy.path, rule: plan.rule, live: None, clipping: false, guide: false });
                node.appearance = offset_appearance(&plan.appearance, is_open);
                node.opacity = plan.opacity;
                node.blend = plan.blend;
                if copy.place_below && pos_below != usize::MAX {
                    d.insert(plan.parent_id, pos_below, node)?;
                    if pos_above != usize::MAX {
                        pos_above += 1;
                    }
                } else {
                    d.insert(plan.parent_id, pos_above, node)?;
                    if pos_above != usize::MAX {
                        pos_above += 1;
                    }
                }
                all_created.push(new_id);
            }
            if delete_original {
                let mut emptied = plan.remove_whole;
                if !emptied
                    && let Some(node) = d.node_mut(plan.source_id)
                    && let NodeKind::Path { path, live, .. } = &mut node.kind
                {
                    for &sp_i in plan.remove_subpaths.iter().rev() {
                        if sp_i < path.subpaths.len() {
                            path.subpaths.remove(sp_i);
                        }
                    }
                    *live = None;
                    emptied = path.subpaths.is_empty();
                }
                if emptied {
                    let _ = d.remove(plan.source_id);
                    if let Some(comp_id) = plan.compound_parent
                        && d.node(comp_id).is_some_and(|n| n.children().is_some_and(|ch| ch.is_empty()))
                    {
                        let _ = d.remove(comp_id);
                    }
                }
            }
        }
        sel.set(all_created.iter().copied());
        Ok(all_created)
    })?;

    Ok(json!({ "ids": created.iter().map(|i| i.0).collect::<Vec<_>>() }))
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use vectorcraft_doc::{NodeId, NodeKind};

    use super::*;
    use crate::Session;

    fn session_with_line() -> (Session, NodeId) {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let r = s.execute("shape.line", &json!({"x1": 100, "y1": 50, "x2": 100, "y2": 200})).unwrap();
        (s, NodeId(r["id"].as_u64().unwrap()))
    }

    #[test]
    fn open_line_offsets_single_sided_with_count_and_optional_delete() {
        let (mut s, line_id) = session_with_line();
        let r =
            s.execute(COMMAND, &json!({"id": line_id.0, "distance": 10, "side": 1, "count": 2, "joins": "miter", "deleteOriginal": true})).unwrap();
        let ids: Vec<u64> = r["ids"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
        assert_eq!(ids.len(), 2);
        let doc = &s.doc().unwrap().doc;
        assert!(doc.node(line_id).is_none(), "deleteOriginal removes the source path");
        for (idx, nid) in ids.iter().enumerate() {
            let node = doc.node(NodeId(*nid)).unwrap();
            let NodeKind::Path { path, .. } = &node.kind else { panic!("expected path") };
            assert!(!path.subpaths[0].closed, "open path stays open");
            let expected_x = 100.0 - 10.0 * (idx + 1) as f64;
            assert!((path.subpaths[0].anchors[0].p.x - expected_x).abs() < 1e-4);
        }
    }

    #[test]
    fn closed_rect_insets_and_keeps_original_by_default() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let r = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
        let rect_id = NodeId(r["id"].as_u64().unwrap());
        let res = s.execute(COMMAND, &json!({"id": rect_id.0, "distance": 10, "side": -1})).unwrap();
        let ids = res["ids"].as_array().unwrap();
        assert_eq!(ids.len(), 1);
        let doc = &s.doc().unwrap().doc;
        assert!(doc.node(rect_id).is_some(), "original kept when deleteOriginal is false");
        let created = doc.node(NodeId(ids[0].as_u64().unwrap())).unwrap();
        let bb = created.geometric_bounds().unwrap();
        assert!((bb.width() - 80.0).abs() < 0.2 && (bb.height() - 80.0).abs() < 0.2);
    }

    #[test]
    fn open_offset_drops_white_fill_so_it_never_covers_neighboring_curves() {
        let (mut s, line_id) = session_with_line();
        // Give the open line default white fill + black stroke (same as Pen/Freehand default).
        s.execute("paint.setFill", &json!({"id": line_id.0, "color": "#ffffff"})).unwrap();
        s.execute("paint.setStroke", &json!({"id": line_id.0, "color": "#000000"})).unwrap();
        let r = s.execute(COMMAND, &json!({"id": line_id.0, "distance": 10, "side": 1})).unwrap();
        let new_id = NodeId(r["ids"][0].as_u64().unwrap());
        let doc = &s.doc().unwrap().doc;
        let created = doc.node(new_id).unwrap();
        assert!(!created.appearance.has_visible_fill(), "open offset path must not keep opaque fill");
        assert!(!created.appearance.stroke_paint().is_none(), "open offset path keeps its stroke");
    }

    #[test]
    fn replace_mode_updates_created_offset_distance_in_place() {
        let (mut s, line_id) = session_with_line();
        let source_sp = match &s.doc().unwrap().doc.node(line_id).unwrap().kind {
            NodeKind::Path { path, .. } => path.subpaths[0].clone(),
            _ => panic!("expected path"),
        };
        let r = s.execute(COMMAND, &json!({"id": line_id.0, "distance": 10, "side": 1})).unwrap();
        let created_id = NodeId(r["ids"][0].as_u64().unwrap());

        let r2 = s
            .execute(
                COMMAND,
                &json!({
                    "replace": [created_id.0],
                    "source": serde_json::to_value(&source_sp).unwrap(),
                    "distance": 15,
                    "side": 1,
                    "count": 1,
                    "joins": "miter",
                    "miterLimit": 4.0,
                }),
            )
            .unwrap();
        assert_eq!(r2["ids"], json!([created_id.0]));
        let node = s.doc().unwrap().doc.node(created_id).unwrap();
        let NodeKind::Path { path, .. } = &node.kind else { panic!("expected path") };
        assert!((path.subpaths[0].anchors[0].p.x - 85.0).abs() < 1e-4);

        // Duplicate IDs in `replace` are rejected before editing.
        assert!(
            s.execute(
                COMMAND,
                &json!({
                    "replace": [created_id.0, created_id.0],
                    "source": serde_json::to_value(&source_sp).unwrap(),
                    "distance": 12,
                    "side": 1,
                }),
            )
            .is_err()
        );
    }

    #[test]
    fn compound_path_offset_inherits_compound_appearance_and_honors_delete_original() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let a = s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 120, "height": 120})).unwrap()["id"].as_u64().unwrap();
        let b = s.execute("shape.rectangle", &json!({"x": 70, "y": 70, "width": 60, "height": 60})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
        let comp = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setStroke", &json!({"id": comp, "color": "#ff0000"})).unwrap();

        // Explicit `subpath: 0` on a single-contour compound member removes that member instead of leaving an empty path.
        let member_id = s.doc().unwrap().doc.node(NodeId(comp)).unwrap().children().unwrap()[0].id;
        let sub_res = s.execute(COMMAND, &json!({"id": member_id.0, "subpath": 0, "distance": 5, "side": -1, "deleteOriginal": true})).unwrap();
        assert_eq!(sub_res["ids"].as_array().unwrap().len(), 1);
        assert!(s.doc().unwrap().doc.node(member_id).is_none(), "single-contour member removed cleanly");

        // Offsetting the remaining compound removes it once emptied and inherits compound appearance.
        s.execute("select.set", &json!({"ids": [comp]})).unwrap();
        let res = s.execute(COMMAND, &json!({"distance": 5, "side": -1, "deleteOriginal": true})).unwrap();
        let ids = res["ids"].as_array().unwrap();
        assert_eq!(ids.len(), 1);
        let doc = &s.doc().unwrap().doc;
        assert!(doc.node(NodeId(comp)).is_none(), "emptied compound removed when deleteOriginal is true");
        for id in ids {
            let n = doc.node(NodeId(id.as_u64().unwrap())).unwrap();
            assert!(!n.appearance.items.is_empty(), "created offset inherits compound appearance");
        }
    }

    #[test]
    fn clipping_mask_is_skipped_in_group_and_refused_by_id() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let content = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 80, "height": 80})).unwrap()["id"].as_u64().unwrap();
        let mask = s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [content, mask]})).unwrap();
        let clip_group = s.execute("object.clippingMask.make", &json!({})).unwrap()["id"].as_u64().unwrap();

        // Explicit id on the clipping mask is refused.
        assert!(s.execute(COMMAND, &json!({"id": mask, "distance": 10, "side": 1})).is_err());

        // Selecting the clip group offsets only the content path, keeping the clipping mask on top.
        s.execute("select.set", &json!({"ids": [clip_group]})).unwrap();
        let res = s.execute(COMMAND, &json!({"distance": 10, "side": 1})).unwrap();
        assert_eq!(res["ids"].as_array().unwrap().len(), 1);
        let group = s.doc().unwrap().doc.node(NodeId(clip_group)).unwrap();
        assert_eq!(group.clipping_path_index(), Some(2), "clipping mask stays on top in the clip group");
        assert_eq!(group.children().unwrap()[2].id, NodeId(mask));

        // Compound clipping masks and their member paths are also skipped and refused.
        let mut s2 = Session::new();
        s2.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let art = s2.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 80, "height": 80})).unwrap()["id"].as_u64().unwrap();
        let m1 = s2.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
        let m2 = s2.execute("shape.rectangle", &json!({"x": 60, "y": 60, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        s2.execute("select.set", &json!({"ids": [m1, m2]})).unwrap();
        let comp_mask = s2.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
        s2.execute("select.set", &json!({"ids": [art, comp_mask]})).unwrap();
        let comp_clip = s2.execute("object.clippingMask.make", &json!({})).unwrap()["id"].as_u64().unwrap();
        let member_id = s2.doc().unwrap().doc.node(NodeId(comp_mask)).unwrap().children().unwrap()[0].id;

        assert!(s2.execute(COMMAND, &json!({"id": member_id.0, "distance": 10, "side": 1})).is_err(), "compound mask member refused");
        s2.execute("select.set", &json!({"ids": [comp_clip]})).unwrap();
        let comp_res = s2.execute(COMMAND, &json!({"distance": 10, "side": 1})).unwrap();
        assert_eq!(comp_res["ids"].as_array().unwrap().len(), 1, "only clipped content is offset");
        let group = s2.doc().unwrap().doc.node(NodeId(comp_clip)).unwrap();
        assert_eq!(group.clipping_path_index(), Some(2), "compound clipping mask stays on top");
        assert_eq!(group.children().unwrap()[2].id, NodeId(comp_mask));
    }

    #[test]
    fn locked_artboard_and_hidden_group_paths_are_refused() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let a = s.execute("shape.line", &json!({"x1": 50, "y1": 50, "x2": 50, "y2": 150})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [a]})).unwrap();
        let grp = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.hide", &json!({"ids": [grp]})).unwrap();
        assert!(s.execute(COMMAND, &json!({"id": a, "distance": 10, "side": 1})).is_err(), "path in hidden group refused");

        // Lock the artboard and verify a path on it is refused.
        let b = s.execute("shape.line", &json!({"x1": 100, "y1": 50, "x2": 100, "y2": 150})).unwrap()["id"].as_u64().unwrap();
        s.edit("lock artboard", |d, _| {
            d.artboards[0].locked = true;
            Ok(())
        })
        .unwrap();
        assert!(s.execute(COMMAND, &json!({"id": b, "distance": 10, "side": 1})).is_err(), "path on locked artboard refused");
    }

    #[test]
    fn delete_original_keeps_contours_that_produced_no_offset() {
        use craft_geom::{Anchor, Point};
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let big = SubPath::new(
            vec![
                Anchor::corner(Point::new(0.0, 0.0)),
                Anchor::corner(Point::new(100.0, 0.0)),
                Anchor::corner(Point::new(100.0, 100.0)),
                Anchor::corner(Point::new(0.0, 100.0)),
            ],
            true,
        );
        let tiny = SubPath::new(
            vec![
                Anchor::corner(Point::new(200.0, 0.0)),
                Anchor::corner(Point::new(206.0, 0.0)),
                Anchor::corner(Point::new(206.0, 6.0)),
                Anchor::corner(Point::new(200.0, 6.0)),
            ],
            true,
        );
        let multi_id = s
            .edit("test", |d, _| {
                let id = d.alloc_id();
                let node = Node::new(
                    id,
                    NodeKind::Path {
                        path: PathData { subpaths: vec![big, tiny] },
                        rule: FillRule::NonZero,
                        live: None,
                        clipping: false,
                        guide: false,
                    },
                );
                let layer = d.layers[0].id;
                d.insert(Some(layer), usize::MAX, node)?;
                Ok(id)
            })
            .unwrap();
        let res = s.execute(COMMAND, &json!({"id": multi_id.0, "distance": 10, "side": -1, "deleteOriginal": true})).unwrap();
        assert_eq!(res["ids"].as_array().unwrap().len(), 1);
        let leftover = s.doc().unwrap().doc.node(multi_id).expect("source keeps tiny contour");
        let NodeKind::Path { path, .. } = &leftover.kind else { panic!("expected path") };
        assert_eq!(path.subpaths.len(), 1, "only the tiny contour without an offset remains");
        assert!((path.subpaths[0].anchors[0].p.x - 200.0).abs() < 1e-6);
    }

    #[test]
    fn mixed_open_and_closed_contours_place_outward_closed_below_and_open_above() {
        use craft_geom::{Anchor, Point};
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let open = SubPath::new(vec![Anchor::corner(Point::new(0.0, 0.0)), Anchor::corner(Point::new(0.0, 100.0))], false);
        let closed = SubPath::new(
            vec![
                Anchor::corner(Point::new(50.0, 0.0)),
                Anchor::corner(Point::new(150.0, 0.0)),
                Anchor::corner(Point::new(150.0, 100.0)),
                Anchor::corner(Point::new(50.0, 100.0)),
            ],
            true,
        );
        let mixed_id = s
            .edit("test", |d, _| {
                let id = d.alloc_id();
                let node = Node::new(
                    id,
                    NodeKind::Path {
                        path: PathData { subpaths: vec![open, closed] },
                        rule: FillRule::NonZero,
                        live: None,
                        clipping: false,
                        guide: false,
                    },
                );
                let layer = d.layers[0].id;
                d.insert(Some(layer), usize::MAX, node)?;
                Ok(id)
            })
            .unwrap();
        let res = s.execute(COMMAND, &json!({"id": mixed_id.0, "distance": 10, "side": 1})).unwrap();
        let ids: Vec<NodeId> = res["ids"].as_array().unwrap().iter().map(|v| NodeId(v.as_u64().unwrap())).collect();
        assert_eq!(ids.len(), 2);
        let doc = &s.doc().unwrap().doc;
        let src_idx = doc.position(mixed_id).unwrap().1;
        let open_idx = doc.position(ids[0]).unwrap().1;
        let closed_idx = doc.position(ids[1]).unwrap().1;
        assert!(closed_idx < src_idx, "outward closed offset sits below source ({closed_idx} vs {src_idx})");
        assert!(open_idx > src_idx, "open offset sits above source ({open_idx} vs {src_idx})");
    }

    #[test]
    fn side_rejects_values_other_than_one_and_minus_one() {
        let (mut s, line_id) = session_with_line();
        assert!(s.execute(COMMAND, &json!({"id": line_id.0, "distance": 10, "side": 0})).is_err());
        assert!(s.execute(COMMAND, &json!({"id": line_id.0, "distance": 10, "side": 2})).is_err());
    }

    #[test]
    fn too_complex_subpath_rejects_command_before_deleting_source() {
        use craft_geom::{Anchor, Point};
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let line = SubPath::new(vec![Anchor::corner(Point::new(0.0, 0.0)), Anchor::corner(Point::new(100.0, 0.0))], false);
        let zigzag = SubPath::new((0..4200).map(|k| Anchor::corner(Point::new(0.1 * f64::from(k), 100.0 + f64::from(k % 2)))).collect(), false);
        let id = s
            .edit("test", |d, _| {
                let id = d.alloc_id();
                let node = Node::new(
                    id,
                    NodeKind::Path {
                        path: PathData { subpaths: vec![line, zigzag] },
                        rule: FillRule::NonZero,
                        live: None,
                        clipping: false,
                        guide: false,
                    },
                );
                let layer = d.layers[0].id;
                d.insert(Some(layer), usize::MAX, node)?;
                Ok(id)
            })
            .unwrap();
        let res = s.execute(COMMAND, &json!({"id": id.0, "distance": 0.01, "side": 1, "count": 1, "joins": "bevel", "deleteOriginal": true}));
        assert!(res.is_err(), "over-cap subpath must reject the command instead of omitting it");
        let kept = s.doc().unwrap().doc.node(id).expect("source path must stay intact");
        let NodeKind::Path { path, .. } = &kept.kind else { panic!("expected path") };
        assert_eq!(path.subpaths.len(), 2, "both source contours remain untouched");
    }

    #[test]
    fn multiple_selected_paths_offset_in_one_undo_step() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let a = s.execute("shape.line", &json!({"x1": 50, "y1": 50, "x2": 50, "y2": 150})).unwrap()["id"].as_u64().unwrap();
        let b = s.execute("shape.rectangle", &json!({"x": 150, "y": 50, "width": 80, "height": 80})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
        let undo_before = s.doc().unwrap().history.undo.len();
        let res = s.execute(COMMAND, &json!({"distance": 10, "side": 1, "count": 1})).unwrap();
        assert_eq!(res["ids"].as_array().unwrap().len(), 2);
        assert_eq!(s.doc().unwrap().history.undo.len(), undo_before + 1);
    }
}
