//! Fold line roles (`addon.packaging.setRole`, `addon.packaging.roles`,
//! `addon.packaging.setRoleSwatch`). A path, compound path or live shape has a role when its top
//! stroke is painted with the swatch the document's role table gives that role, at any tint. The
//! table lives in [`Document::unknown`] under [`ROLES_KEY`], `{cut, crease, partialCut,
//! perforation}` each naming a swatch; a role it leaves out, or names with something other than a
//! string, takes its default swatch, named after the role.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value, json};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

use super::super::super::appearance::{count_changed, series_children_in_paint_order, without_design_art};
use super::super::super::edit::{outermost, refuse_symbol_part, roots_in_paint_order};
use super::super::super::graph::{
    RowWrites, SeriesBands, SeriesCounts, capture_line_row_writes, capture_series_opacity, capture_series_overprint, capture_series_top_paints,
    graph_line, in_graph, kept_graph_stroke, kept_line_rows, label_rows, line_slot, without_bands,
};
use super::super::super::overprint::edit_counted;
use super::super::super::{CommandSpec, bad, checked_ids_or_selection, cmd, has_doc, has_selected_drawn_path, switch_or, text_param};
use crate::{Result, Session};

use vectorcraft_addons::packaging::roles::{ROLES_KEY, SET_ROLE, carries_unknown_role, give_role, move_unknown_roles, role_paint, unfit_swatch};
pub(crate) use vectorcraft_addons::packaging::roles::{Role, RoleTable, role_swatch_edited};
pub(super) use vectorcraft_addons::packaging::roles::{can_carry, editable_members, role_targets};

const ROLES: &str = "addon.packaging.roles";
const SET_ROLE_SWATCH: &str = "addon.packaging.setRoleSwatch";

/// The swatch names the role table stored in `d` holds: none while the roles have never been used.
pub(crate) fn stored_role_swatches(d: &Document) -> impl Iterator<Item = &str> {
    d.unknown.get(ROLES_KEY).and_then(Value::as_object).into_iter().flat_map(Map::values).filter_map(Value::as_str)
}

/// Swatches `merged` of `d` were merged into swatch `kept`, and `linked` says whether their strokes
/// now link to it (it is a global color). When `kept` carries no role, it takes the role of the
/// first merged swatch that carried one, so the lines of that role keep it, also when this version
/// doesn't have the role; a merged swatch's other role keeps its name, which the next `setRole`
/// makes a swatch for.
pub(crate) fn role_swatches_merged(d: &mut Document, merged: &[String], kept: &str, linked: bool) {
    let mut table = RoleTable::of(d);
    if !linked || table.role_of_swatch(kept).is_some() || carries_unknown_role(d, kept) {
        return;
    }
    let Some(first) = merged.iter().find(|m| table.role_of_swatch(m).is_some() || carries_unknown_role(d, m)) else { return };
    let Some(role) = table.role_of_swatch(first) else { return move_unknown_roles(d, first, kept) };
    if let Some(slot) = table.0.get_mut(role.index()) {
        *slot = kept.to_string();
    }
    table.store(d);
}

/// The objects a command that changes roles or angles takes for params `p`: `ids` (the outermost of
/// them), or else the selection (as `selected_roots` takes it), with a path of a compound path that
/// is locked or hidden, or in a locked or hidden group or layer, or on a locked artboard, left out
/// before it stands for its compound, and how many such paths were left out, each once.
pub(super) fn taken_roots(s: &Session, p: &Value, command: &str) -> Result<(Vec<NodeId>, usize)> {
    if p.get("ids").is_some_and(|v| !v.is_null()) {
        let roots = checked_ids_or_selection(s, p, command)?;
        return Ok(editable_members(&s.doc()?.doc, roots));
    }
    refuse_symbol_part(s)?;
    let st = s.doc()?;
    // An object inside another selected one is left out first, as it is from `ids`.
    let (kept, left) = editable_members(&st.doc, outermost(&st.doc, st.selection.in_paint_order(&st.doc)));
    Ok((roots_in_paint_order(&st.doc, &kept), left))
}

/// Every object of the document that can carry a role, through layers and groups.
fn document_targets(d: &Document) -> Vec<NodeId> {
    fn walk(n: &Node, out: &mut Vec<NodeId>) {
        match &n.kind {
            NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => children.iter().for_each(|c| walk(c, out)),
            _ if can_carry(n) => out.push(n.id),
            _ => {}
        }
    }
    let mut out = vec![];
    d.layers.iter().for_each(|l| walk(l, &mut out));
    out
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "addon.packaging.setRole",
            "Make Fold Line",
            ["Object", "Plug-ins", "Packaging Tools"],
            None,
            "{role: cut|crease|partialCut|perforation|none, ids?: [id…] (default: the selection), overprint?: bool (true)} give each path, compound path and live shape among the objects (through groups and clip groups; objects that are locked or hidden, in a locked or hidden group or layer, or on a locked artboard are left out and counted as skipped, even when named in ids) a fold line role: its top stroke is painted with the role's swatch (addon.packaging.roles) at 100% and shown, a path without a stroke gets a 1 pt stroke, and the stroke overprints, or with overprint: false does not. A missing role swatch is made as a global spot swatch (Cut 100% magenta, Crease 100% cyan, Partial Cut 100% yellow, Perforation 50% magenta and 50% cyan, in the document's color mode; named \"Cut 2\" and so on, in the role table too, when a color group or a swatch that can't carry a role, such as a process color that is not global, has the name). none takes the role away: a role stroke keeps the color it shows, no longer linked to the swatch, and stops overprinting. A line keeps its own fold angle (addon.packaging.setFoldAngle) through a role change and through none. A graph keeps the paint and overprint of the stroke for a mark's whole series, and for its axis lines, tick marks and radar rings, when it is drawn again; it keeps no stroke for its Filled Lines bands and its drop shadows, and giving them a role returns their IDs in notKept and a warning that the role is lost when the graph is drawn again. The markers and legend swatch beside Filled Lines bands keep theirs, which becomes the stroke of the series' line when Filled Lines is turned off. Text, images, symbol instances, the art of graph designs in a graph and other objects are skipped and counted. One undo step, none when nothing changes → {ids (the objects that can carry a role), changed (the number of target nodes changed), storedChanged (whether stored graph strokes change), skipped, notKept?, warning?}",
            has_role_target,
            set_role
        ),
        cmd!(
            query "addon.packaging.roles",
            "Fold Lines",
            [],
            None,
            "{ids?: [id…] (default: the selection)} the fold line roles → {roles: [{role: cut|crease|partialCut|perforation, name, swatch (the swatch that carries it), exists (the document has the swatch), count}], scope: ids|selection|document, selected (objects given or selected), foldLines, foldAngle, ownAngles, storedAngles}; count is how many of the paths, compound paths and live shapes among the objects (through groups, locked and hidden members included, each object once) have the role, or among every object of the document while nothing is selected and ids is left out. foldLines is how many of the Crease, Partial Cut and Perforation lines among them addon.packaging.setFoldAngle can change (those not locked or hidden; none while nothing is selected and ids is left out, or while the selection holds only a layer and objects in it), foldAngle the angle in degrees they all fold at (their own or their role's), null when they fold at different angles or there are none, ownAngles how many of them have an angle of their own, and storedAngles how many hold angle text or have a fold angle their graph stores for their series or line kind, both cleared by setFoldAngle with reset: true",
            has_doc,
            roles
        ),
        cmd!(
            "addon.packaging.setRoleSwatch",
            "Role Swatches…",
            ["Object", "Plug-ins", "Packaging Tools"],
            None,
            "{role: cut|crease|partialCut|perforation, swatch: a global or spot color swatch's name} make the swatch carry the role, in the document's role table, as one undo step (none when it already does). Objects stroked with the role's old swatch keep their color and no longer have the role. Refused: a missing swatch, a gradient or pattern swatch, a process color that is not global, a tint swatch, [None], [Registration], and a swatch another role has → {role, swatch, changed}",
            has_doc,
            set_role_swatch
        ),
    ]
}

/// The role `p` gives: `Some(None)` for `none` when `none` is allowed.
fn role_param(p: &Value, cmd: &str, none: bool) -> Result<Option<Role>> {
    let id = text_param(p, "role", cmd)?.ok_or_else(|| bad(cmd, "missing `role`"))?;
    match Role::from_id(id) {
        Some(r) => Ok(Some(r)),
        None if none && id == "none" => Ok(None),
        None if none => Err(bad(cmd, format!("unknown role `{id}`: cut, crease, partialCut, perforation or none"))),
        None => Err(bad(cmd, format!("unknown role `{id}`: cut, crease, partialCut or perforation"))),
    }
}

/// Stores on their graphs the stroke paint and overprint that a role edit (from `before` to `d`) wrote to the series marks
/// and graph lines of `written` (each with its topmost shown stroke row), so that they are there when a graph is drawn
/// again. They are stored too when a mark or line already showed them. Giving a role preserves the line kind's finite
/// positive weight or replaces a missing or zero weight in kept rows with the line's own weight. `marks` leaves out Filled
/// Lines bands, whose stroke a graph does not store ([`without_bands`]). Returns whether what a graph stores changed.
fn keep_on_graphs(before: &Document, d: &mut Document, written: &[(NodeId, usize)], mut marks: Vec<NodeId>, gives: bool) -> bool {
    let mut graphs = HashSet::new();
    for id in marks.iter().copied().chain(written.iter().filter_map(|(id, _)| graph_line(d, *id).map(|(graph, _)| graph))) {
        if let Some(path) = d.ancestry(id) {
            graphs.extend(path.into_iter().filter(|id| d.node(*id).is_some_and(|n| n.extras().graph.is_some())));
        }
    }
    if graphs.is_empty() {
        return false;
    }
    let table = RoleTable::of(before);
    let shows_role = |id: NodeId| before.node(id).is_some_and(|n| table.role_of(n).is_some());
    if !gives {
        // A shown role supplies the kept stroke after stale marks of the same series.
        marks.sort_by_key(|id| shows_role(*id));
    }
    let strokes: Vec<(NodeId, bool)> = marks.iter().map(|id| (*id, false)).collect();
    capture_series_top_paints(before, d, &strokes);
    capture_series_overprint(d, &strokes);
    // Store opacity and blend mode when the role adds a stroke, shows a hidden stroke, or paints an unpainted stroke.
    let unseen = |id: NodeId| gives && before.node(id).and_then(|n| n.appearance.stroke()).is_none_or(|st| !st.visible || st.paint.is_none());
    let shown: Vec<(NodeId, bool)> = strokes.into_iter().filter(|(id, _)| unseen(*id)).collect();
    capture_series_opacity(d, &shown);
    // Choose one line per kind before any capture changes the stored stroke.
    let mut lines: Vec<_> = written.iter().copied().filter(|(id, _)| graph_line(d, *id).is_some()).collect();
    lines.sort_by_cached_key(|(id, _)| (!gives && shows_role(*id), d.index_path(*id)));
    let shown: Vec<_> = lines.iter().copied().filter(|(id, _)| unseen(*id)).collect();
    let mut winners = HashMap::new();
    let mut orders = HashMap::new();
    for (id, at) in lines {
        if let Some(kind) = graph_line(d, id) {
            winners.insert(kind, (id, at));
            if gives
                && before.node(id).and_then(|n| n.appearance.stroke()).is_some_and(|stroke| !stroke.visible)
                && let Some(rows) = d.node(id).and_then(label_rows)
                && rows.paint.fill.is_some()
                && rows.paint.stroke.is_some()
            {
                orders.insert(kind, rows.stroke_under);
            }
        }
    }
    for ((graph, kind), (id, at)) in winners {
        let weight = gives
            && before
                .node(graph)
                .and_then(|n| n.extras().graph.as_deref())
                .and_then(|g| kept_line_rows(&g.label_styles, kind))
                .is_some_and(|rows| rows.paint.stroke_width.is_none_or(|w| w <= 0.0));
        let wrote = RowWrites { paint: true, overprint: true, weight, ..RowWrites::NONE };
        capture_line_row_writes(d, &[(id, at)], RowWrites::NONE, wrote);
        // A revealed stroke keeps its place relative to the fill when the graph is drawn again.
        if let Some(order) = orders.get(&(graph, kind)).copied()
            && let Some(spec) = d.node_mut(graph).and_then(|n| n.extras_if_any().and_then(|e| e.graph.as_deref_mut()))
            && let Some(rows) = line_slot(&mut spec.label_styles, kind).as_mut()
            && rows.stroke_under != order
        {
            rows.stroke_under = order;
        }
    }
    capture_line_row_writes(d, &shown, RowWrites::NONE, RowWrites { opacity: true, blend: true, ..RowWrites::NONE });
    graphs.into_iter().any(|id| {
        let Some(was) = before.node(id).and_then(|n| n.extras().graph.as_deref()) else { return false };
        d.node(id)
            .and_then(|n| n.extras().graph.as_deref())
            .is_some_and(|now| was.series_paints != now.series_paints || was.label_styles != now.label_styles)
    })
}

/// Whether object `id` loses its stroke when a graph around it is drawn again: the graph keeps another stroke, or none,
/// for it ([`kept_graph_stroke`]). An object outside a graph keeps its own.
fn loses_stroke(d: &Document, id: NodeId, bands: &mut SeriesBands, counts: &mut SeriesCounts) -> bool {
    in_graph(d, id) && kept_graph_stroke(d, id, bands, counts) != d.node(id).and_then(|n| n.appearance.stroke()).map(|stroke| &stroke.paint)
}

/// [`has_selected_drawn_path`], or a member of a compound path is selected, also a guide or a clipping
/// path: the compound path takes the role.
fn has_role_target(s: &Session) -> std::result::Result<(), String> {
    has_selected_drawn_path(s).or_else(|why| {
        let is_member = |st: &crate::DocState, id: NodeId| {
            matches!(st.doc.node(id).map(|n| &n.kind), Some(NodeKind::Path { .. }))
                && st.doc.parent_of(id).and_then(|parent| st.doc.node(parent)).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. }))
        };
        if s.active().is_some_and(|st| st.selection.objects.iter().any(|id| is_member(st, *id))) { Ok(()) } else { Err(why) }
    })
}

fn set_role(s: &mut Session, p: &Value) -> Result<Value> {
    let role = role_param(p, SET_ROLE, true)?;
    let overprint = switch_or(p, "overprint", true, SET_ROLE)?;
    let (roots, left) = taken_roots(s, p, SET_ROLE)?;
    let (ids, skipped) = role_targets(&s.doc()?.doc, &roots, true);
    let skipped = skipped + left;
    if ids.is_empty() {
        return Err(bad(SET_ROLE, "select a path that is neither locked nor hidden: text, images and symbol instances can't have a fold line role"));
    }
    // A graph draws the art of its designs again from the design, without a role.
    let found = ids.len();
    let ids = without_design_art(&s.doc()?.doc, ids, SET_ROLE)?;
    let skipped = skipped + (found - ids.len());
    let label = role.map_or("Remove Fold Line Role", |_| "Make Fold Line");
    let before = s.doc()?.doc.clone();
    let mut changed = 0;
    let mut not_kept = Vec::new();
    let mut stored_changed = false;
    edit_counted(s, label, |d| {
        let swatches = (d.swatches.len(), d.unknown.get(ROLES_KEY).cloned());
        let paint = role.map(|r| role_paint(d, r)).transpose()?;
        // A role swatch made again (its strokes may still name it) is a change of its own.
        let made = (d.swatches.len(), d.unknown.get(ROLES_KEY).cloned()) != swatches;
        let table = RoleTable::of(d);
        let mut bands = SeriesBands::new();
        let mut counts = SeriesCounts::default();
        let written: Vec<(NodeId, usize)> =
            ids.iter().filter_map(|id| Some((*id, give_role(d, &table, *id, paint.as_ref(), overprint, &mut bands, &mut counts)?))).collect();
        let mut marks = series_children_in_paint_order(d, &written.iter().map(|(id, _)| *id).collect::<Vec<_>>());
        marks.retain(|id| d.parent_of(*id).and_then(|parent| d.node(parent)).is_some_and(|group| counts.is_group(d, group)));
        let marks = without_bands(d, marks, &mut bands, &mut counts);
        changed = count_changed(d, &before, &ids);
        stored_changed = keep_on_graphs(&before, d, &written, marks, role.is_some());
        if role.is_some() {
            not_kept = written.iter().filter(|(id, _)| loses_stroke(d, *id, &mut bands, &mut counts)).map(|(id, _)| id.0).collect();
        }
        Ok(changed + usize::from(made) + usize::from(stored_changed))
    })?;
    let mut result =
        json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "changed": changed, "storedChanged": stored_changed, "skipped": skipped });
    if !not_kept.is_empty() {
        result["notKept"] = json!(not_kept);
        result["warning"] = json!("Filled Lines bands and drop shadows lose their fold line role when the graph is drawn again");
    }
    Ok(result)
}

fn roles(s: &mut Session, p: &Value) -> Result<Value> {
    let given = p.get("ids").is_some_and(|v| !v.is_null());
    // The objects Set Fold Angle takes: a locked or hidden path of a compound path does not stand
    // for its compound there. They are the objects the counts are of unless such a path was left
    // out, and only then are those found apart.
    let (taken, left) = taken_roots(s, p, ROLES)?;
    let (roots, angle_roots) = if left == 0 { (taken, vec![]) } else { (checked_ids_or_selection(s, p, ROLES)?, taken) };
    let st = s.doc()?;
    let d = &st.doc;
    let (scope, ids) = match (given, roots.is_empty()) {
        (true, _) => ("ids", role_targets(d, &roots, false).0),
        (false, false) => ("selection", role_targets(d, &roots, false).0),
        (false, true) => ("document", document_targets(d)),
    };
    let whole = scope == "document";
    // The lines Set Fold Angle can change are those of the objects it takes: with nothing selected,
    // or a selection that holds no such object (only a layer and what is in it), it takes none,
    // though the counts are the document's.
    let angles_of_all = given || !roots.is_empty();
    let table = RoleTable::of(d);
    let mut counts = [0usize; 4];
    let editable = d.editable();
    let mut angles = super::angle::FoldAngles::default();
    let mut series_counts = SeriesCounts::default();
    for n in ids.iter().filter_map(|id| d.node(*id)) {
        let Some(r) = table.role_of(n) else { continue };
        if let Some(c) = counts.get_mut(r.index()) {
            *c += 1;
        }
        if left == 0 && angles_of_all && super::angle::folds(r) && editable(n.id) && super::angle::takes_edit(d, n, false, &mut series_counts) {
            angles.add(d, n, r, &mut series_counts);
        }
    }
    if !whole && left > 0 {
        angles = super::angle::fold_angles(d, &angle_roots);
    }
    let rows: Vec<Value> = Role::ALL
        .into_iter()
        .zip(counts)
        .map(|(r, count)| {
            let swatch = table.swatch(r);
            json!({ "role": r.id(), "name": r.name(), "swatch": swatch, "exists": d.swatch(swatch).is_some(), "count": count })
        })
        .collect();
    Ok(json!({
        "roles": rows, "scope": scope, "selected": roots.len(),
        "foldLines": angles.lines, "foldAngle": angles.angle, "ownAngles": angles.own, "storedAngles": angles.stored,
    }))
}

fn set_role_swatch(s: &mut Session, p: &Value) -> Result<Value> {
    let Some(role) = role_param(p, SET_ROLE_SWATCH, false)? else { return Err(bad(SET_ROLE_SWATCH, "missing `role`")) };
    let name = text_param(p, "swatch", SET_ROLE_SWATCH)?.ok_or_else(|| bad(SET_ROLE_SWATCH, "missing `swatch`"))?;
    let d = &s.doc()?.doc;
    if let Some(why) = unfit_swatch(d, name) {
        return Err(bad(SET_ROLE_SWATCH, why));
    }
    let mut table = RoleTable::of(d);
    if let Some(other) = Role::ALL.into_iter().find(|r| *r != role && table.swatch(*r) == name) {
        return Err(bad(SET_ROLE_SWATCH, format!("`{name}` already carries the {} role", other.name())));
    }
    if carries_unknown_role(d, name) {
        return Err(bad(SET_ROLE_SWATCH, format!("`{name}` already carries a role that this version doesn't have")));
    }
    if let Some(slot) = table.0.get_mut(role.index()) {
        *slot = name.to_string();
    }
    let changed = RoleTable::of(d) != table;
    if changed {
        s.edit("Role Swatches", |d, _| {
            table.store(d);
            Ok(())
        })?;
    }
    Ok(json!({ "role": role.id(), "swatch": name, "changed": changed }))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn graph_with_lines() -> (Session, NodeId, Vec<NodeId>) {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
        let params = json!({"type": "column", "x": 10, "y": 10, "width": 300, "height": 200, "csv": ",A\nOne,3\nTwo,5"});
        let graph = NodeId(s.execute("graph.create", &params).unwrap()["id"].as_u64().unwrap());
        let d = &s.doc().unwrap().doc;
        let axes = d.node(graph).unwrap().children().unwrap().iter().find(|n| n.name.as_deref() == Some("Axes")).unwrap();
        let lines: Vec<_> = axes.children().unwrap().iter().filter(|n| graph_line(d, n.id).is_some()).map(|n| n.id).collect();
        assert!(lines.len() >= 2);
        (s, graph, lines)
    }

    #[test]
    fn a_revealed_radar_stroke_without_a_fill_keeps_the_stored_order() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
        let csv = ",A\nOne,3\nTwo,5\nThree,4";
        let params = json!({"type": "radar", "x": 10, "y": 10, "width": 300, "height": 200, "csv": csv});
        let graph = NodeId(s.execute("graph.create", &params).unwrap()["id"].as_u64().unwrap());
        let rings = |d: &Document| {
            let axes = d.node(graph).unwrap().children().unwrap().iter().find(|n| n.name.as_deref() == Some("Axes")).unwrap();
            axes.children()
                .unwrap()
                .iter()
                .filter(|n| matches!(&n.kind, NodeKind::Path { path, .. } if path.is_closed()))
                .map(|n| n.id)
                .collect::<Vec<_>>()
        };
        let ring = rings(&s.doc().unwrap().doc)[0];
        s.execute("paint.setFill", &json!({"ids": [ring.0], "color": "#123456"})).unwrap();
        let before_fixture = s.doc().unwrap().doc.clone();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.node_mut(graph).unwrap().extras_mut().graph.as_deref_mut().unwrap().label_styles.ring_rows.as_mut().unwrap().stroke_under = true;
        let n = d.node_mut(ring).unwrap();
        let mut a = (*n.appearance).clone();
        a.items.retain(|item| !item.is_fill());
        a.stroke_mut().unwrap().visible = false;
        n.appearance = a.into();
        assert!(before_fixture.node(ring).unwrap().appearance.stroke().unwrap().visible);
        assert!(!d.node(ring).unwrap().appearance.stroke().unwrap().visible);
        assert!(d.node(ring).unwrap().appearance.fill_paint().is_none());
        s.execute(SET_ROLE, &json!({"role": "crease", "ids": [ring.0]})).unwrap();
        let spec = s.doc().unwrap().doc.node(graph).unwrap().extras().graph.as_ref().unwrap();
        assert!(spec.label_styles.ring_rows.as_ref().unwrap().stroke_under);
        s.execute("graph.setData", &json!({"id": graph.0, "csv": csv})).unwrap();
        let d = &s.doc().unwrap().doc;
        let drawn = rings(d);
        assert!(!drawn.is_empty());
        for id in drawn {
            let n = d.node(id).unwrap();
            assert!(!n.appearance.fill_paint().is_none());
            assert!(n.appearance.stroke().unwrap().visible);
            assert!(label_rows(n).unwrap().stroke_under);
        }
    }

    #[test]
    fn assigning_a_role_keeps_a_hidden_lines_width_when_stored_rows_have_none() {
        for stored_rows in [false, true] {
            let (mut s, graph, lines) = graph_with_lines();
            let id = lines[0];
            let default = s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().width;
            s.execute("paint.setStroke", &json!({"ids": [id.0], "color": "#123456"})).unwrap();
            let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let rows = &mut d.node_mut(graph).unwrap().extras_if_any().unwrap().graph.as_deref_mut().unwrap().label_styles.axis_rows;
            if stored_rows {
                rows.as_mut().unwrap().paint.stroke_width = None;
            } else {
                *rows = None;
            }
            let n = d.node_mut(id).unwrap();
            let mut a = (*n.appearance).clone();
            a.stroke_mut().unwrap().visible = false;
            a.stroke_mut().unwrap().width = 7.0;
            n.appearance = a.into();
            s.execute(SET_ROLE, &json!({"role": "cut", "ids": [id.0]})).unwrap();
            let expected = s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().width;
            assert_eq!(expected, 7.0);
            assert_ne!(default, expected);
            s.execute("graph.setData", &json!({"id": graph.0, "csv": ",A\nOne,3\nTwo,5"})).unwrap();
            let d = &s.doc().unwrap().doc;
            let axes = d.node(graph).unwrap().children().unwrap().iter().find(|n| n.name.as_deref() == Some("Axes")).unwrap();
            for line in axes.children().unwrap().iter().filter(|n| graph_line(d, n.id).is_some()) {
                // Without stored rows, the lines keep the weight a new graph draws them with.
                assert_eq!(line.appearance.stroke().unwrap().width, if stored_rows { expected } else { default });
            }
        }
    }

    #[test]
    fn filled_lines_warning_lists_only_the_marks_that_lose_the_role() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
        let csv = ",A\nOne,3\nTwo,5";
        let params = json!({"type": "line", "x": 10, "y": 10, "width": 300, "height": 200, "csv": csv});
        let graph = NodeId(s.execute("graph.create", &params).unwrap()["id"].as_u64().unwrap());
        s.execute(SET_ROLE, &json!({"role": "cut", "ids": [graph.0]})).unwrap();
        s.execute("graph.setType", &json!({"id": graph.0, "filledLines": true})).unwrap();
        let marks = |d: &Document| {
            let group = d.node(graph).unwrap().children().unwrap().iter().find(|n| n.extras().series_index == Some(0)).unwrap();
            group.children().unwrap().iter().map(|n| n.id).collect::<Vec<_>>()
        };
        let ids = marks(&s.doc().unwrap().doc);
        assert_eq!(ids.len(), 4, "a band, two markers and the legend swatch");
        let result = s.execute(SET_ROLE, &json!({"role": "cut", "ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
        assert_eq!(result["notKept"], json!([ids[0].0]), "the markers that already had the role keep it");
        assert!(result["warning"].is_string());
        s.execute("graph.setData", &json!({"id": graph.0, "csv": csv})).unwrap();
        let d = &s.doc().unwrap().doc;
        let table = RoleTable::of(d);
        let drawn: Vec<_> = marks(d).into_iter().map(|id| table.role_of(d.node(id).unwrap())).collect();
        assert_eq!(drawn, [None, Some(Role::Cut), Some(Role::Cut), Some(Role::Cut)], "what notKept says");
    }

    #[test]
    fn assigning_a_role_keeps_the_frontmost_lines_weight() {
        let (mut s, graph, lines) = graph_with_lines();
        let back = lines[0];
        let front = *lines.last().unwrap();
        s.execute(SET_ROLE, &json!({"role": "cut", "ids": [back.0]})).unwrap();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        for (id, width) in [(back, 2.0), (front, 7.0)] {
            let n = d.node_mut(id).unwrap();
            let mut a = (*n.appearance).clone();
            a.stroke_mut().unwrap().width = width;
            n.appearance = a.into();
        }
        d.node_mut(graph).unwrap().extras_mut().graph.as_deref_mut().unwrap().label_styles.axis_rows.as_mut().unwrap().paint.stroke_width = Some(0.0);
        s.execute(SET_ROLE, &json!({"role": "crease", "ids": [front.0, back.0]})).unwrap();
        s.execute("graph.setData", &json!({"id": graph.0, "csv": ",A\nOne,3\nTwo,5"})).unwrap();
        let d = &s.doc().unwrap().doc;
        let axes = d.node(graph).unwrap().children().unwrap().iter().find(|n| n.name.as_deref() == Some("Axes")).unwrap();
        for line in axes.children().unwrap().iter().filter(|n| graph_line(d, n.id).is_some()) {
            assert_eq!(line.appearance.stroke().unwrap().width, 7.0);
        }
    }

    #[test]
    fn assigning_a_role_keeps_newly_shown_line_opacity_beside_a_visible_line() {
        let (mut s, graph, lines) = graph_with_lines();
        let back = lines[0];
        let front = *lines.last().unwrap();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let n = d.node_mut(back).unwrap();
        let mut a = (*n.appearance).clone();
        let stroke = a.stroke_mut().unwrap();
        stroke.visible = false;
        stroke.opacity = 0.5;
        stroke.blend = vectorcraft_color::BlendMode::Multiply;
        n.appearance = a.into();
        assert!(d.node(front).unwrap().appearance.stroke().unwrap().visible);
        s.execute(SET_ROLE, &json!({"role": "cut", "ids": [front.0, back.0]})).unwrap();
        s.execute("graph.setData", &json!({"id": graph.0, "csv": ",A\nOne,3\nTwo,5"})).unwrap();
        let d = &s.doc().unwrap().doc;
        let axes = d.node(graph).unwrap().children().unwrap().iter().find(|n| n.name.as_deref() == Some("Axes")).unwrap();
        for line in axes.children().unwrap().iter().filter(|n| graph_line(d, n.id).is_some()) {
            let stroke = line.appearance.stroke().unwrap();
            assert_eq!(stroke.opacity, 0.5);
            assert_eq!(stroke.blend, vectorcraft_color::BlendMode::Multiply);
        }
    }

    #[test]
    fn graph_capture_ignores_stored_rows_outside_its_inputs() {
        let (mut s, graph, _) = graph_with_lines();
        let before = s.doc().unwrap().doc.clone();
        s.execute(SET_ROLE, &json!({"role": "cut", "ids": [graph.0]})).unwrap();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        assert_ne!(before.node(graph).unwrap().extras().graph, d.node(graph).unwrap().extras().graph);
        assert!(!keep_on_graphs(&before, d, &[], Vec::new(), true));
    }

    #[test]
    fn graph_capture_uses_the_filtered_marks() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
        let params = json!({"type": "column", "x": 10, "y": 10, "width": 300, "height": 200, "csv": ",A\nOne,3\nTwo,5"});
        let graph = NodeId(s.execute("graph.create", &params).unwrap()["id"].as_u64().unwrap());
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let group = d.node(graph).unwrap().children().unwrap().iter().find(|n| n.extras().series_index == Some(0)).unwrap();
        let id = group.children().unwrap().iter().find(|n| matches!(n.kind, NodeKind::Path { .. })).unwrap().id;
        let before = d.clone();
        let paint = role_paint(d, Role::Cut).unwrap();
        let row = give_role(d, &RoleTable::of(&before), id, Some(&paint), true, &mut HashMap::new(), &mut SeriesCounts::default()).unwrap();
        let graph_before = d.node(graph).unwrap().extras().graph.clone();
        assert!(!keep_on_graphs(&before, d, &[(id, row)], Vec::new(), true));
        assert_eq!(d.node(graph).unwrap().extras().graph, graph_before);
    }

    #[test]
    fn removing_roles_from_shown_and_unpainted_columns_preserves_stroke_looks_on_redraw() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
        let csv = ",A\nOne,3\nTwo,5";
        let params = json!({"type": "column", "x": 10, "y": 10, "width": 300, "height": 200, "csv": csv});
        let graph = NodeId(s.execute("graph.create", &params).unwrap()["id"].as_u64().unwrap());
        let columns = |d: &Document| {
            let group = d.node(graph).unwrap().children().unwrap().iter().find(|n| n.extras().series_index == Some(0)).unwrap();
            group.children().unwrap().iter().filter(|n| matches!(n.kind, NodeKind::Path { .. })).map(|n| n.id).collect::<Vec<_>>()
        };
        let ids = columns(&s.doc().unwrap().doc);
        assert!(ids.len() >= 2);
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let n = d.node_mut(ids[0]).unwrap();
        let mut a = (*n.appearance).clone();
        let stroke = a.stroke_mut().unwrap();
        assert!(stroke.paint.is_none());
        stroke.opacity = 0.5;
        stroke.blend = vectorcraft_color::BlendMode::Multiply;
        n.appearance = a.into();
        s.execute(SET_ROLE, &json!({"role": "cut", "ids": [ids[0].0]})).unwrap();
        assert!(s.doc().unwrap().doc.node(ids[1]).unwrap().appearance.stroke().unwrap().paint.is_none());
        s.execute(SET_ROLE, &json!({"role": "none", "ids": [ids[0].0, ids[1].0]})).unwrap();
        s.execute("graph.setData", &json!({"id": graph.0, "csv": csv})).unwrap();
        let d = &s.doc().unwrap().doc;
        for id in columns(d) {
            let stroke = d.node(id).unwrap().appearance.stroke().unwrap();
            assert!(!stroke.paint.is_none());
            assert_eq!(stroke.opacity, 0.5);
            assert_eq!(stroke.blend, vectorcraft_color::BlendMode::Multiply);
            assert!(!stroke.overprint);
            assert!(RoleTable::of(d).role_of(d.node(id).unwrap()).is_none());
        }
    }

    #[test]
    fn stored_strokes_are_checked_only_for_stale_removal_and_cache_each_series() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
        let params = json!({"type": "column", "x": 10, "y": 10, "width": 300, "height": 200, "csv": ",A\nOne,3\nTwo,5"});
        let result = s.execute("graph.create", &params).unwrap();
        let graph = NodeId(result["id"].as_u64().unwrap());
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let group = d.node(graph).unwrap().children().unwrap().iter().find(|n| n.extras().series_index == Some(0)).unwrap();
        let ids: Vec<NodeId> = group.children().unwrap().iter().map(|n| n.id).collect();
        assert!(ids.len() > 2);
        let paint = role_paint(d, Role::Cut).unwrap();
        let table = RoleTable::of(d);
        let mut bands = HashMap::new();
        let mut counts = SeriesCounts::default();
        assert!(give_role(d, &table, ids[0], Some(&paint), true, &mut bands, &mut counts).is_some());
        assert!(bands.is_empty(), "assignment does not look up a stored stroke");
        assert!(give_role(d, &table, ids[1], None, true, &mut bands, &mut counts).is_none());
        assert_eq!(bands.len(), 1);
        assert!(give_role(d, &table, ids[2], None, true, &mut bands, &mut counts).is_none());
        assert_eq!(bands.len(), 1, "stale marks share the series check");
        bands.clear();
        assert!(give_role(d, &table, ids[0], None, true, &mut bands, &mut counts).is_some());
        assert!(bands.is_empty(), "a shown role does not look up a stored stroke");
    }
}
