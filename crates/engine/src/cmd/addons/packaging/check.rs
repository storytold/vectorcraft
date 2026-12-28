//! Check Fold Lines (`addon.packaging.check`): the blanks the fold lines make, their panels and
//! hinges, and what is wrong with the lines, found by [`vectorcraft_three_d::fold::blanks`].

use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeId};
use vectorcraft_three_d::fold::{Blank, Issue, IssueCode, blanks};

use super::super::super::pathops::length_given;
use super::super::super::{CommandSpec, bad, checked_ids_or_selection, cmd, has_doc, switch_or};
use super::roles::role_targets;
use crate::{Result, Session};

pub(super) use vectorcraft_addons::packaging::check::{Lines, issue_rows};
use vectorcraft_addons::packaging::check::{lines_of, shown_targets};

const CHECK: &str = "addon.packaging.check";

/// How far apart the ends of two lines may be and still be joined, in points.
pub(super) const TOLERANCE: (f64, f64, f64) = (0.01, 0.1, 10.0);

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "addon.packaging.check",
        "Check Fold Lines",
        ["Object", "Plug-ins", "Packaging Tools"],
        None,
        "{ids?: [id…] (default: the selection), select?: bool (false), tolerance?: pt 0.01..10 (0.1)} check the fold lines (addon.packaging.roles) among the objects (through groups and clip groups), or, while nothing is selected and ids is left out, every fold line of the document; hidden lines are left out, also in a selected group. Cut lines bound the blanks: each connected piece of them that encloses material is one blank, its outline is its largest closed cut line, and a closed cut line inside it is a hole, so a slot drawn as a rectangle across the outline leaves the same material as a notch drawn in it; open cut lines that meet end to end count as one closed cut line. Crease, Partial Cut and Perforation lines divide a blank into panels; the pieces of them between two panels are that pair's hinge. A cut line end that comes within tolerance of another cut line is joined to it. Issues, in this order: noCut, open, looseEnd (errors), gap (a warning: the gap is closed), tooComplex (an error: more than 65,536 segments or 256 panels in a blank, or too many open cut lines close together to find every gap), cutOverCrease (an error), duplicate (two cut lines, or two lines that fold of any role), danglingCrease, noSplit, outside (wholly, or in part for tolerance or more), notStraight (a hinge's pieces are not on one straight line), sliver, ambiguous, loosePanel (joined to the largest panel by no chain of hinges), nonPrinting (warnings). With select, the objects the issues name become the selection, unless no issue names one. Changes nothing in the document → {ok (no error), blanks, panels, hinges, holes, issues: [{severity: error|warning, code, message (English), ids, at?: [x, y]}], scope: ids|selection|document}",
        has_doc,
        check
    )]
}

/// The tolerance `p` gives for `cmd`, or the default.
pub(super) fn tolerance(p: &Value, cmd: &str) -> Result<f64> {
    match length_given(p, "tolerance", cmd)? {
        None => Ok(TOLERANCE.1),
        Some(t) if (TOLERANCE.0..=TOLERANCE.2).contains(&t) => Ok(t),
        Some(_) => Err(bad(cmd, format!("`tolerance` must be from {} to {} pt", TOLERANCE.0, TOLERANCE.2))),
    }
}

/// The fold lines among the objects `p` names for `cmd` (`ids`, else the selection), or, while
/// nothing is selected and `ids` is left out, every shown fold line of the document. Hidden lines
/// are left out in every scope, members of a selected group included.
pub(super) fn lines(s: &Session, p: &Value, cmd: &str) -> Result<Lines> {
    let given = p.get("ids").is_some_and(|v| !v.is_null());
    let roots = checked_ids_or_selection(s, p, cmd)?;
    let d = &s.doc()?.doc;
    let shown = |ids: Vec<NodeId>| ids.into_iter().filter(|id| d.is_visible(*id)).collect::<Vec<_>>();
    Ok(match (given, roots.is_empty()) {
        (true, _) => lines_of(d, "ids", shown(role_targets(d, &roots, false).0)),
        (false, false) => lines_of(d, "selection", shown(role_targets(d, &roots, false).0)),
        (false, true) => document_lines(d),
    })
}

/// Every shown fold line of `d`.
pub(super) fn document_lines(d: &Document) -> Lines {
    lines_of(d, "document", shown_targets(d))
}

/// The blanks `lines` make and their issues, the non-printing one last.
pub(super) fn found(lines: &Lines, tolerance: f64) -> (Vec<Blank>, Vec<Issue>) {
    let (found, mut issues) = blanks(&lines.lines, tolerance);
    if !lines.non_printing.is_empty() {
        issues.push(Issue { code: IssueCode::NonPrinting, keys: lines.non_printing.clone(), at: None });
    }
    (found, issues)
}

fn check(s: &mut Session, p: &Value) -> Result<Value> {
    let select = switch_or(p, "select", false, CHECK)?;
    let tolerance = tolerance(p, CHECK)?;
    let lines = lines(s, p, CHECK)?;
    let scope = lines.scope;
    let (found, issues) = found(&lines, tolerance);
    let d = &s.doc()?.doc;
    let ok = !issues.iter().any(|i| i.code.is_error());
    let rows = issue_rows(&issues, scope);
    if select {
        let mut ids: Vec<NodeId> = issues.iter().flat_map(|i| i.keys.iter().map(|k| NodeId(*k))).filter(|id| d.node(*id).is_some()).collect();
        ids.sort_unstable_by_key(|id| id.0);
        ids.dedup();
        if !ids.is_empty() {
            s.select(|_, sel| sel.set(ids.iter().copied()))?;
        }
    }
    Ok(json!({
        "ok": ok,
        "blanks": found.len(),
        "panels": found.iter().map(|b| b.panels.len()).sum::<usize>(),
        "hinges": found.iter().map(|b| b.hinges.len()).sum::<usize>(),
        "holes": found.iter().map(|b| b.holes.len()).sum::<usize>(),
        "issues": rows,
        "scope": scope,
    }))
}
