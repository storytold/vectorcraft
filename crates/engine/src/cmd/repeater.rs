//! Object › Repeat › Repeater and the Repeater panel: copies of one or more shapes on a grid that
//! fills a boundary shape, clipped to it.
//!
//! A Repeater is a Repeat (`NodeKind::Repeat`) of kind `RepeatKind::Repeater`: its source holds the
//! shapes, then the boundary (a path or compound path) last. `vectorcraft_doc::repeater` lays the
//! copies out. `object.repeater.make` builds one from the selection, `object.repeater.options`
//! changes its Grid layout as one undo step, and `object.repeater.info` reads the options for the
//! panel. Release and Expand are the Repeat commands (`object.repeat.release`,
//! `object.repeat.expand`): Release gives the shapes and the boundary back, Expand turns the
//! Repeater into a clip group when clipped, otherwise a group of whole copies.

use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::repeater::RepeaterGrid;
use vectorcraft_doc::{Node, NodeId, NodeKind, RepeatKind, RepeatSpec};

use super::patterncmds::{is_repeater, roots, selected_repeats};
use super::{CommandSpec, Result, Session, bad, check_numbers, check_switches, cmd, has_doc, has_selection, id_param, number_or, switch_or};

/// The number options, in the order the panel shows them.
const NUMBERS: [&str; 8] = ["extentW", "extentH", "spaceX", "spaceY", "shiftX", "shiftY", "content", "angle"];

/// The true-or-false options.
const SWITCHES: [&str; 7] =
    ["fixedTileCount", "verticalFirst", "flipRowsHorizontal", "flipRowsVertical", "flipColumnsHorizontal", "flipColumnsVertical", "clipped"];

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "object.repeater.make",
            "Repeater",
            ["Object", "Repeat"],
            None,
            "{ids?: two or more outermost objects (default: the selection), boundary?: id (the path or compound path the copies fill; default: the outermost path or compound path with the largest geometric bounds area, guides excluded, backmost in a tie), extentW?, extentH?: pt (the cell; default: the shapes' size, at least 1 pt wide and high), spaceX?, spaceY?: pt (the gap between cells; default: a quarter of the cell), shiftX?, shiftY?: % (every other row moves across, every other column down, by this much of a step; -1000..1000 inclusive; 0), content?: % of the cell a copy fills (0..1000; 100), angle?: deg clockwise (0), fixedTileCount?: bool (a whole number of cells across and down the boundary), verticalFirst?: bool (draw column by column), flipRowsHorizontal?, flipRowsVertical?, flipColumnsHorizontal?, flipColumnsVertical?: bool (flip every other row or column), clipped?: bool (true: clip the copies to the boundary; false: draw whole copies whose centers are inside it)} make a Repeater: copies of the shapes on a grid that fills the boundary → {id}",
            has_selection,
            make
        ),
        cmd!(
            "object.repeater.options",
            "Repeater Options",
            [],
            None,
            "{ids?: Repeaters (default: the selected ones), extentW?, extentH?, spaceX?, spaceY?, shiftX?, shiftY?, content?, angle?: deg clockwise, fixedTileCount?, verticalFirst?, flipRowsHorizontal?, flipRowsVertical?, flipColumnsHorizontal?, flipColumnsVertical?, clipped? (as object.repeater.make)} set the Grid layout of the Repeaters as one undo step; no undo step when nothing changes → {changed: count}",
            has_doc,
            options
        ),
        cmd!(
            query "object.repeater.info",
            "Repeater Info",
            [],
            None,
            "{} → {repeaters: [{id, boundary: id, shapes: count, copies: count, extentW, extentH, spaceX, spaceY, shiftX, shiftY, content, angle, fixedTileCount, verticalFirst, flipRowsHorizontal, flipRowsVertical, flipColumnsHorizontal, flipColumnsVertical, clipped}]} for the selected Repeaters",
            has_doc,
            info
        ),
        cmd!(
            "object.repeater.tool",
            "Repeater Tool",
            [],
            None,
            "{} choose the Repeater tool: with the shapes to repeat selected, a click on a path or compound path makes it the boundary of a new Repeater (Esc or Enter goes back to the tool before)",
            has_doc,
            tool
        ),
    ]
}

/// Whether `n` can be a Repeater's boundary: a path that is not a guide, or a compound path.
fn boundary_kind(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. })
}

/// Set the options `p` gives on `g`. An option of the wrong type, or values the layout does not
/// take, is an error, and `g` is then left as it was.
fn apply(p: &Value, g: &mut RepeaterGrid, cmd: &str) -> Result<()> {
    check_numbers(p, &NUMBERS, cmd)?;
    check_switches(p, &SWITCHES, cmd)?;
    let mut n = g.clone();
    let num = |key: &str, v: f64| number_or(p, key, v, cmd);
    n.extent_w = num("extentW", n.extent_w)?;
    n.extent_h = num("extentH", n.extent_h)?;
    n.space_x = num("spaceX", n.space_x)?;
    n.space_y = num("spaceY", n.space_y)?;
    n.shift_x = num("shiftX", n.shift_x)?;
    n.shift_y = num("shiftY", n.shift_y)?;
    n.content = num("content", n.content)?;
    n.angle = num("angle", n.angle)?;
    let flag = |key: &str, v: bool| switch_or(p, key, v, cmd);
    n.fixed_tile_count = flag("fixedTileCount", n.fixed_tile_count)?;
    n.vertical_first = flag("verticalFirst", n.vertical_first)?;
    n.flips.rows_horizontal = flag("flipRowsHorizontal", n.flips.rows_horizontal)?;
    n.flips.rows_vertical = flag("flipRowsVertical", n.flips.rows_vertical)?;
    n.flips.columns_horizontal = flag("flipColumnsHorizontal", n.flips.columns_horizontal)?;
    n.flips.columns_vertical = flag("flipColumnsVertical", n.flips.columns_vertical)?;
    n.clipped = flag("clipped", n.clipped)?;
    if !(n.extent_w > 0.0 && n.extent_h > 0.0) {
        return Err(bad(cmd, "extentW and extentH must be above 0"));
    }
    if n.extent_w + n.space_x <= 0.0 || n.extent_h + n.space_y <= 0.0 {
        return Err(bad(cmd, "spaceX and spaceY must be above minus the cell's width and height"));
    }
    if !(0.0..=1000.0).contains(&n.content) {
        return Err(bad(cmd, "content must be 0..1000"));
    }
    for (key, value) in [("shiftX", n.shift_x), ("shiftY", n.shift_y)] {
        if !(-1000.0..=1000.0).contains(&value) {
            return Err(bad(cmd, format!("{key} must be -1000..1000")));
        }
    }
    if !n.valid() {
        return Err(bad(cmd, "the options must be finite numbers"));
    }
    *g = n;
    Ok(())
}

fn make(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.repeater.make";
    let roots = roots(s, p, C)?;
    if roots.len() < 2 {
        return Err(bad(C, "select the shapes to repeat and the boundary they fill (two or more objects)"));
    }
    let st = s.doc()?;
    let doc = &st.doc;
    let boundary = match p.get("boundary") {
        None => {
            // max_by keeps the last tie, so reverse paint order to favor the backmost candidate.
            roots
                .iter()
                .copied()
                .rev()
                .filter_map(|id| {
                    let node = doc.node(id).filter(|node| boundary_kind(node))?;
                    Some((id, node.geometric_bounds().map_or(0.0, |bounds| bounds.area())))
                })
                .max_by(|(_, a), (_, b)| a.total_cmp(b))
                .map(|(id, _)| id)
                .ok_or_else(|| bad(C, "the boundary must be a path or compound path"))?
        }
        Some(v) => {
            let id = id_param(p, "boundary").ok_or_else(|| bad(C, format!("`boundary` must be an object id, not {v}")))?;
            if !roots.contains(&id) {
                return Err(bad(C, format!("the boundary {} is not one of the objects", id.0)));
            }
            id
        }
    };
    if !doc.node(boundary).is_some_and(boundary_kind) {
        return Err(bad(C, "the boundary must be a path or compound path"));
    }
    if !doc.node(boundary).and_then(|n| n.geometric_bounds()).is_some_and(|b| b.width() > 0.0 && b.height() > 0.0) {
        return Err(bad(C, "the boundary must have positive width and height"));
    }
    let shapes: Vec<Arc<Node>> = roots.iter().filter(|id| **id != boundary).filter_map(|id| doc.node(*id).cloned().map(Arc::new)).collect();
    let mut grid = RepeaterGrid::for_source(vectorcraft_doc::live::nodes_bounds(&shapes).unwrap_or(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)));
    apply(p, &mut grid, C)?;
    let boundary_node = doc.node(boundary).ok_or_else(|| bad(C, "missing boundary"))?;
    let proposed = RepeatSpec {
        kind: RepeatKind::Repeater(grid.clone()),
        source: shapes.iter().cloned().chain(std::iter::once(Arc::new(boundary_node.clone()))).collect(),
    };
    if proposed.repeater_frame().is_none() {
        return Err(bad(C, "the boundary must enclose a filled area in a finite grid frame"));
    }
    if !proposed.repeater_fit_valid() {
        return Err(bad(C, "the options must produce finite copy transforms within the layout work limit"));
    }
    let id = s.edit("Make Repeater", |d, sel| {
        let id = d.alloc_id();
        d.wrap(&roots, |nodes| {
            let (mut source, last): (Vec<Arc<Node>>, Vec<Arc<Node>>) = nodes.into_iter().partition(|n| n.id != boundary);
            source.extend(last);
            Node::new(id, NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Repeater(grid), source }))
        })?;
        sel.set([id]);
        Ok(id)
    })?;
    Ok(json!({ "id": id.0 }))
}

/// The Repeaters `p` names in `ids`, else the selected ones. An id that is not a Repeater is an
/// error.
fn repeaters(s: &Session, p: &Value, cmd: &str) -> Result<Vec<NodeId>> {
    match super::ids_param(p, "ids", cmd)? {
        Some(mut ids) => {
            let mut seen = std::collections::HashSet::new();
            ids.retain(|id| seen.insert(*id));
            if let Some(id) = ids.iter().find(|id| !is_repeater(s, **id)) {
                return Err(bad(cmd, format!("{} is not a Repeater", id.0)));
            }
            Ok(ids)
        }
        None => Ok(selected_repeats(s).into_iter().filter(|r| is_repeater(s, *r)).collect()),
    }
}

/// The Grid layout of Repeater `id`.
fn grid_of(s: &Session, id: NodeId) -> Option<RepeaterGrid> {
    match &s.active()?.doc.node(id)?.kind {
        NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Repeater(g), .. }) => Some(g.clone()),
        _ => None,
    }
}

fn options(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.repeater.options";
    let reps = repeaters(s, p, C)?;
    if reps.is_empty() {
        return Err(bad(C, "select a Repeater"));
    }
    let mut changes = vec![];
    for r in &reps {
        let Some(old) = grid_of(s, *r) else { continue };
        let mut g = old.clone();
        apply(p, &mut g, C)?;
        if let Some(NodeKind::Repeat(spec)) = s.active().and_then(|st| st.doc.node(*r)).map(|n| &n.kind) {
            let mut proposed = spec.clone();
            proposed.kind = RepeatKind::Repeater(g.clone());
            if !proposed.repeater_fit_valid() {
                return Err(bad(C, "the options must produce finite copy transforms within the layout work limit"));
            }
        }
        if g != old {
            changes.push((*r, g));
        }
    }
    if changes.is_empty() {
        return Ok(json!({ "changed": 0 }));
    }
    let changed = changes.len();
    s.edit("Repeater Options", |d, _| {
        for (r, g) in changes {
            if let Some(NodeKind::Repeat(spec)) = d.node_mut(r).map(|n| &mut n.kind) {
                spec.kind = RepeatKind::Repeater(g);
            }
        }
        Ok(())
    })?;
    Ok(json!({ "changed": changed }))
}

/// The options of `g` as `object.repeater.options` takes them.
pub(crate) fn grid_json(g: &RepeaterGrid) -> Value {
    json!({
        "extentW": g.extent_w,
        "extentH": g.extent_h,
        "spaceX": g.space_x,
        "spaceY": g.space_y,
        "shiftX": g.shift_x,
        "shiftY": g.shift_y,
        "content": g.content,
        "angle": g.angle,
        "fixedTileCount": g.fixed_tile_count,
        "verticalFirst": g.vertical_first,
        "flipRowsHorizontal": g.flips.rows_horizontal,
        "flipRowsVertical": g.flips.rows_vertical,
        "flipColumnsHorizontal": g.flips.columns_horizontal,
        "flipColumnsVertical": g.flips.columns_vertical,
        "clipped": g.clipped,
    })
}

fn info(s: &mut Session, _: &Value) -> Result<Value> {
    let st = s.doc()?;
    let mut out = vec![];
    for r in selected_repeats(s) {
        let Some(n) = st.doc.node(r) else { continue };
        let NodeKind::Repeat(spec) = &n.kind else { continue };
        let RepeatKind::Repeater(g) = &spec.kind else { continue };
        let mut v = grid_json(g);
        v["id"] = json!(r.0);
        v["boundary"] = json!(spec.boundary().map(|b| b.id.0));
        v["shapes"] = json!(spec.repeated().len());
        v["copies"] = json!(spec.instances(Some(&st.doc)));
        out.push(v);
    }
    Ok(json!({ "repeaters": out }))
}

fn tool(s: &mut Session, _: &Value) -> Result<Value> {
    if s.tool_id() == vectorcraft_tools::repeater::ID {
        return Ok(json!({}));
    }
    let prev = s.tool_id().to_owned();
    let view = s.last_view;
    s.select_tool(vectorcraft_tools::repeater::ID, view)?;
    s.set_tool_option("prev", &json!(prev));
    Ok(json!({}))
}
