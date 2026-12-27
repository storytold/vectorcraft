//! Which lines of a blank can't fold, and why.

use craft_geom::PathData;
use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};
use vectorcraft_three_d::fold::{FoldLine, Issue, IssueCode, LineKind, MAX_SEGMENTS};

use crate::packaging::angle::own_angle;
use crate::packaging::roles::{Role, RoleTable, can_carry};

/// The English message for an issue (the Fold Lines panel shows it in the interface language).
fn message(code: IssueCode, scope: &str) -> &'static str {
    match code {
        IssueCode::NoCut if scope == "document" => "No cut lines are in the document.",
        IssueCode::NoCut if scope == "ids" => "No cut lines are among the given objects.",
        IssueCode::NoCut => "No cut lines are in the selection.",
        IssueCode::Open => "The cut lines do not enclose an area.",
        IssueCode::LooseEnd => "A cut line ends without meeting another cut line.",
        IssueCode::Gap => "A gap between cut lines was closed.",
        IssueCode::TooComplex => "The fold lines are too complex to check.",
        IssueCode::CutOverCrease => "A cut line and a crease lie on top of each other.",
        IssueCode::Duplicate => "Two fold lines lie on top of each other.",
        IssueCode::DanglingCrease => "A crease ends inside a panel.",
        IssueCode::NoSplit => "A crease does not divide two panels.",
        IssueCode::Outside => "A crease lies outside the cut outline, wholly or in part.",
        IssueCode::NotStraight => "The pieces of a hinge are not on one straight line.",
        IssueCode::Sliver => "A gap between cut lines is too narrow to tell apart.",
        IssueCode::Ambiguous => "A cut-out area holds other fold lines or another blank.",
        IssueCode::LoosePanel => "A panel is not joined to the rest by a crease.",
        IssueCode::NonPrinting => "A fold line is on a non-printing layer.",
    }
}

/// Every object of the document that can carry a role and is shown: on a shown layer, in shown
/// groups, and shown itself.
pub fn shown_targets(d: &Document) -> Vec<NodeId> {
    fn walk(n: &Node, out: &mut Vec<NodeId>) {
        if !n.visible {
            return;
        }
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

/// The path of object `n` in document coordinates: a path's own, or a compound path's members'.
fn path_of(n: &Node) -> Option<PathData> {
    match &n.kind {
        NodeKind::Path { path, .. } => Some(path.clone()),
        NodeKind::Compound { children, .. } => Some(PathData::new(
            children
                .iter()
                .filter_map(|c| match &c.kind {
                    NodeKind::Path { path, .. } => Some(path.subpaths.iter().cloned()),
                    _ => None,
                })
                .flatten()
                .collect(),
        )),
        _ => None,
    }
}

/// Whether object `id` is on a layer, or a sublayer, that does not print.
fn on_non_printing_layer(d: &Document, id: NodeId) -> bool {
    d.ancestry(id).unwrap_or_default().iter().filter_map(|a| d.node(*a)).any(|n| matches!(n.kind, NodeKind::Layer { printable: false, .. }))
}

/// The kind of fold line a line with `role` is.
pub(crate) fn kind(role: Role) -> LineKind {
    match role {
        Role::Cut => LineKind::Cut,
        Role::Crease => LineKind::Crease,
        Role::PartialCut => LineKind::PartialCut,
        Role::Perforation => LineKind::Perforation,
    }
}

/// The fold lines a check or a fold reads: where they came from (`ids`, `selection` or
/// `document`), the lines, and the ids of those on a non-printing layer.
pub struct Lines {
    pub scope: &'static str,
    pub lines: Vec<FoldLine>,
    pub non_printing: Vec<u64>,
}

/// The [`Lines`] among the objects `targets` of `d`, which came from `scope`.
pub fn lines_of(d: &Document, scope: &'static str, targets: Vec<NodeId>) -> Lines {
    let table = RoleTable::of(d);
    let mut lines = vec![];
    let mut non_printing = vec![];
    let mut segments = 0usize;
    for id in targets {
        // Once the lines have more segments than the check takes, it reports them as too complex:
        // the rest are not copied.
        if segments > MAX_SEGMENTS {
            break;
        }
        let Some(n) = d.node(id) else { continue };
        let (Some(role), Some(path)) = (table.role_of(n), path_of(n)) else { continue };
        if on_non_printing_layer(d, id) {
            non_printing.push(id.0);
        }
        segments = segments.saturating_add(path.subpaths.iter().map(|sp| sp.segment_count()).sum());
        lines.push(FoldLine { path, kind: kind(role), key: id.0, angle: own_angle(n) });
    }
    Lines { scope, lines, non_printing }
}

/// `issues` as the rows `addon.packaging.check` and `addon.packaging.fold` answer with.
pub fn issue_rows(issues: &[Issue], scope: &str) -> Vec<Value> {
    issues
        .iter()
        .map(|i| {
            let mut row = json!({
                "severity": if i.code.is_error() { "error" } else { "warning" },
                "code": i.code.id(),
                "message": message(i.code, scope),
                "ids": i.keys,
            });
            if let (Some(at), Some(o)) = (i.at, row.as_object_mut()) {
                o.insert("at".into(), json!([at.x, at.y]));
            }
            row
        })
        .collect()
}
