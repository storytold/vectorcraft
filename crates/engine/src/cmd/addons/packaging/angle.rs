//! Set Fold Angle (`addon.packaging.setFoldAngle`): the angle each fold line folds at. A Crease,
//! Partial Cut or Perforation line keeps its own angle in its data under
//! [`KEY`](vectorcraft_addons::packaging::angle::KEY), as a number of
//! degrees from -180 to 180; without one it folds at its role's angle (90° for a Crease or a
//! Perforation, -90° for a Partial Cut). A positive angle folds away from the printed side.

use std::sync::{Arc, Weak};

use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeId};
use vectorcraft_three_d::fold::kept_angle;

use super::super::super::edit::refuse_symbol_part;
use super::super::super::overprint::edit_counted;
use super::super::super::pathops::number_given;
use super::super::super::{CommandSpec, bad, cmd, switch_or};
use super::roles::{RoleTable, role_targets, taken_roots};
use crate::{Result, Session};

pub use vectorcraft_addons::packaging::angle::FoldAngles;
pub(super) use vectorcraft_addons::packaging::angle::folds;
use vectorcraft_addons::packaging::angle::{RANGE, changeable, has_missing_or_foldable_object, store};

const SET_FOLD_ANGLE: &str = "addon.packaging.setFoldAngle";

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "addon.packaging.setFoldAngle",
        "Set Fold Angle…",
        ["Object", "Plug-ins", "Packaging Tools"],
        None,
        "{angle?: degrees -180..180, reset?: bool (false), ids?: [id…] (default: the selection)} give each Crease, Partial Cut and Perforation line among the objects (addon.packaging.roles; through groups and clip groups; objects that are locked or hidden, in a locked or hidden group or layer, or on a locked artboard are left out and counted as skipped, even when named in ids) its own fold angle, rounded to the millionth of a degree, or with reset: true take it away, so the line folds at its role's angle again: 90° for a Crease or a Perforation, -90° for a Partial Cut. A positive angle folds the panel away from the printed side, a negative one toward it; addon.packaging.fold and the Fold Preview window fold each hinge at the angle of the line with the most length in it. Cut lines and objects without a role are skipped and counted. Give exactly one of angle and reset: true. One undo step, none when nothing changes → {ids (the fold lines changed or kept), changed, skipped}",
        has_fold_line,
        set_fold_angle
    )]
}

/// Why Set Fold Angle has nothing to change.
const NO_FOLD_LINE: &str = "select a crease, partial cut or perforation line that is neither locked nor hidden";

/// The last answer of [`has_fold_line`], with what it was for.
struct Answer {
    /// The document (a weak reference keeps another document from taking the same address).
    doc: Weak<Document>,
    revision: u64,
    /// The objects looked at: the selection, or the `ids` a command was given in its place.
    objects: Vec<NodeId>,
    found: bool,
}

thread_local! {
    /// Menus ask [`has_fold_line`] on every refresh, and its answer changes only with the
    /// document, its revision and the objects looked at.
    static LAST_ANSWER: std::cell::RefCell<Option<Answer>> = const { std::cell::RefCell::new(None) };
}

/// The selection holds a line that folds and that Set Fold Angle can change, or an id of no object.
fn has_fold_line(s: &Session) -> std::result::Result<(), String> {
    refuse_symbol_part(s).map_err(|e| e.to_string())?;
    let st = s.doc().map_err(|e| e.to_string())?;
    let objects = &st.selection.objects;
    let kept = LAST_ANSWER.with_borrow(|last| match last {
        Some(a) if a.revision == st.revision && a.objects == *objects && Weak::ptr_eq(&a.doc, &Arc::downgrade(&st.doc)) => Some(a.found),
        _ => None,
    });
    let found = kept.unwrap_or_else(|| {
        let found = has_missing_or_foldable_object(&st.doc, objects);
        LAST_ANSWER.set(Some(Answer { doc: Arc::downgrade(&st.doc), revision: st.revision, objects: objects.clone(), found }));
        found
    });
    if found { Ok(()) } else { Err(NO_FOLD_LINE.into()) }
}

fn set_fold_angle(s: &mut Session, p: &Value) -> Result<Value> {
    let angle = number_given(p, "angle", SET_FOLD_ANGLE)?;
    let reset = switch_or(p, "reset", false, SET_FOLD_ANGLE)?;
    let angle = match (angle, reset) {
        (Some(_), true) => return Err(bad(SET_FOLD_ANGLE, "give `angle` or `reset: true`, not both")),
        (None, false) => return Err(bad(SET_FOLD_ANGLE, "missing `angle`")),
        (Some(a), false) if !RANGE.contains(&a) => return Err(bad(SET_FOLD_ANGLE, "`angle` must be from -180 to 180 degrees")),
        // Kept to the millionth of a degree, the angle the line folds at.
        (a, _) => a.map(kept_angle),
    };
    let (roots, named) = taken_roots(s, p, SET_FOLD_ANGLE)?;
    let d = &s.doc()?.doc;
    let (targets, skipped) = role_targets(d, &roots, false);
    let mut skipped = skipped + named;
    let mut ids = folding(d, &RoleTable::of(d), &targets);
    {
        let editable = d.editable();
        ids.retain(|id| editable(*id));
    }
    skipped += targets.len() - ids.len();
    if ids.is_empty() {
        return Err(bad(SET_FOLD_ANGLE, NO_FOLD_LINE));
    }
    let label = if angle.is_some() { "Set Fold Angle" } else { "Reset Fold Angle" };
    let changed = edit_counted(s, label, |d| Ok(ids.iter().filter(|id| store(d, **id, angle)).count()))?;
    Ok(json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "changed": changed, "skipped": skipped }))
}

/// The lines among `ids` of `d` that fold (Crease, Partial Cut, Perforation), in order.
fn folding(d: &Document, table: &RoleTable, ids: &[NodeId]) -> Vec<NodeId> {
    ids.iter().copied().filter(|id| d.node(*id).and_then(|n| table.role_of(n)).is_some_and(folds)).collect()
}

/// The [`FoldAngles`] of the selected objects of the active document, as Set Fold Angle reads them
/// with no `ids` (nothing, while it would refuse the selection).
pub fn selection_fold_angles(s: &Session) -> FoldAngles {
    match (taken_roots(s, &Value::Null, SET_FOLD_ANGLE), s.doc()) {
        (Ok((roots, _)), Ok(st)) => fold_angles(&st.doc, &roots),
        _ => FoldAngles::default(),
    }
}

/// The lines Set Fold Angle changes among the selected objects of the active document, as it takes
/// them with no `ids` (none, while it would refuse the selection). Given back as `ids`, they are the
/// lines it changes.
pub fn selection_fold_lines(s: &Session) -> Vec<NodeId> {
    match (taken_roots(s, &Value::Null, SET_FOLD_ANGLE), s.doc()) {
        (Ok((roots, _)), Ok(st)) => changeable(&st.doc, &roots).into_iter().map(|(n, _)| n.id).collect(),
        _ => Vec::new(),
    }
}

/// The [`FoldAngles`] of the outermost objects `roots` of `d`.
pub(super) fn fold_angles(d: &Document, roots: &[NodeId]) -> FoldAngles {
    let mut f = FoldAngles::default();
    for (n, role) in changeable(d, roots) {
        f.add(n, role);
    }
    f
}

#[cfg(test)]
mod tests;
