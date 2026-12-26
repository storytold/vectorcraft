//! Fold line roles (`addon.packaging.setRole`, `addon.packaging.roles`,
//! `addon.packaging.setRoleSwatch`). A path, compound path or live shape has a role when its top
//! stroke is painted with the swatch the document's role table gives that role, at any tint. The
//! table lives in [`Document::unknown`] under [`ROLES_KEY`], `{cut, crease, partialCut,
//! perforation}` each naming a swatch; a role it leaves out, or names with something other than a
//! string, takes its default swatch, named after the role.

use serde_json::{Map, Value, json};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

use super::super::super::edit::{outermost, refuse_symbol_part, roots_of};
use super::super::super::overprint::edit_counted;
use super::super::super::{CommandSpec, bad, checked_ids_or_selection, cmd, has_doc, has_selection, switch_or, text_param};
use crate::{Result, Session};

use vectorcraft_addons::packaging::roles::{ROLES_KEY, SET_ROLE, give_role, role_paint, unfit_swatch};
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
/// first merged swatch that carried one, so the lines of that role keep it; a merged swatch's other
/// role keeps its name, which the next `setRole` makes a swatch for.
pub(crate) fn role_swatches_merged(d: &mut Document, merged: &[String], kept: &str, linked: bool) {
    let mut table = RoleTable::of(d);
    if !linked || table.role_of_swatch(kept).is_some() {
        return;
    }
    let Some(role) = merged.iter().find_map(|m| table.role_of_swatch(m)) else { return };
    if let Some(slot) = table.0.get_mut(role.index()) {
        *slot = kept.to_string();
    }
    d.unknown.insert(ROLES_KEY.to_string(), table.to_value());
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
    Ok((roots_of(&st.doc, kept), left))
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
            "{role: cut|crease|partialCut|perforation|none, ids?: [id…] (default: the selection), overprint?: bool (true)} give each path, compound path and live shape among the objects (through groups and clip groups; objects that are locked or hidden, in a locked or hidden group or layer, or on a locked artboard are left out and counted as skipped, even when named in ids) a fold line role: its top stroke is painted with the role's swatch (addon.packaging.roles) at 100% and shown, a path without a stroke gets a 1 pt stroke, and the stroke overprints, or with overprint: false does not. A missing role swatch is made as a global spot swatch (Cut 100% magenta, Crease 100% cyan, Partial Cut 100% yellow, Perforation 50% magenta and 50% cyan, in the document's color mode; named \"Cut 2\" and so on, in the role table too, when a color group or a swatch that can't carry a role, such as a process color that is not global, has the name). none takes the role away: a role stroke keeps the color it shows, no longer linked to the swatch, and stops overprinting. A line keeps its own fold angle (addon.packaging.setFoldAngle) through a role change and through none. Text, images, symbol instances and other objects are skipped and counted. One undo step, none when nothing changes → {ids (the objects that can carry a role), changed, skipped}",
            has_selection,
            set_role
        ),
        cmd!(
            query "addon.packaging.roles",
            "Fold Lines",
            [],
            None,
            "{ids?: [id…] (default: the selection)} the fold line roles → {roles: [{role: cut|crease|partialCut|perforation, name, swatch (the swatch that carries it), exists (the document has the swatch), count}], scope: ids|selection|document, selected (objects given or selected), foldLines, foldAngle, ownAngles, storedAngles}; count is how many of the paths, compound paths and live shapes among the objects (through groups, locked and hidden members included, each object once) have the role, or among every object of the document while nothing is selected and ids is left out. foldLines is how many of the Crease, Partial Cut and Perforation lines among them addon.packaging.setFoldAngle can change (those not locked or hidden; none while nothing is selected and ids is left out, or while the selection holds only a layer and objects in it), foldAngle the angle in degrees they all fold at (their own or their role's), null when they fold at different angles or there are none, ownAngles how many of them have an angle of their own, and storedAngles how many hold stored angle text, an angle or not, which setFoldAngle's reset: true removes",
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

fn set_role(s: &mut Session, p: &Value) -> Result<Value> {
    let role = role_param(p, SET_ROLE, true)?;
    let overprint = switch_or(p, "overprint", true, SET_ROLE)?;
    let (roots, left) = taken_roots(s, p, SET_ROLE)?;
    let (ids, skipped) = role_targets(&s.doc()?.doc, &roots, true);
    let skipped = skipped + left;
    if ids.is_empty() {
        return Err(bad(SET_ROLE, "select a path that is neither locked nor hidden: text, images and symbol instances can't have a fold line role"));
    }
    let label = role.map_or("Remove Fold Line Role", |_| "Make Fold Line");
    let mut changed = 0;
    edit_counted(s, label, |d| {
        let before = (d.swatches.len(), d.unknown.get(ROLES_KEY).cloned());
        let paint = role.map(|r| role_paint(d, r)).transpose()?;
        // A role swatch made again (its strokes may still name it) is a change of its own.
        let made = (d.swatches.len(), d.unknown.get(ROLES_KEY).cloned()) != before;
        let table = RoleTable::of(d);
        changed = ids.iter().filter(|id| give_role(d, &table, **id, paint.as_ref(), overprint)).count();
        Ok(changed + usize::from(made))
    })?;
    Ok(json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "changed": changed, "skipped": skipped }))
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
    for n in ids.iter().filter_map(|id| d.node(*id)) {
        let Some(r) = table.role_of(n) else { continue };
        if let Some(c) = counts.get_mut(r.index()) {
            *c += 1;
        }
        if left == 0 && angles_of_all && super::angle::folds(r) && editable(n.id) {
            angles.add(n, r);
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
    if let Some(slot) = table.0.get_mut(role.index()) {
        *slot = name.to_string();
    }
    let value = table.to_value();
    let changed = RoleTable::of(d) != table;
    if changed {
        s.edit("Role Swatches", |d, _| {
            d.unknown.insert(ROLES_KEY.to_string(), value);
            Ok(())
        })?;
    }
    Ok(json!({ "role": role.id(), "swatch": name, "changed": changed }))
}
