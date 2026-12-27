//! The fold angle that a line of a blank keeps.

use std::collections::HashSet;

use vectorcraft_doc::{Document, Node, NodeId, NodeKind};
use vectorcraft_three_d::fold::kept_angle;

use crate::packaging::check::kind;
use crate::packaging::roles::{Role, RoleTable, editable_members, role_targets};

/// Object data key: a fold line's own fold angle, in degrees. Native save keeps it; SVG export
/// leaves `vc-` keys out.
pub const KEY: &str = "vc-fold-angle";

/// The range a fold angle may take, in degrees.
pub const RANGE: std::ops::RangeInclusive<f64> = -180.0..=180.0;

#[cfg(any(test, feature = "test-access"))]
thread_local! {
    /// How many times this thread looked through the objects given and their ancestors for a fold line.
    pub static FOLD_ANCESTRY_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Ordinary paths have no folding role. Only selections that might contain one need the
/// ancestry checks for groups, compound paths and selected ancestors.
pub fn has_missing_or_foldable_object(d: &Document, roots: &[NodeId]) -> bool {
    if roots.is_empty() {
        return false;
    }
    let table = RoleTable::of(d);
    for (index, id) in roots.iter().enumerate() {
        let Some(path) = d.index_path(*id) else {
            // Leave an unknown explicit id to the command, which names it.
            return true;
        };
        let Some(node) = d.node_at(&path) else { return true };
        let parent = path.split_last().and_then(|(_, parent)| d.node_at(parent));
        if matches!(node.kind, NodeKind::Group { .. })
            || table.role_of(node).is_some_and(folds)
            || parent.is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. }))
        {
            return roots[index + 1..].iter().any(|id| d.node(*id).is_none()) || any_fold_line(d, roots, &table);
        }
    }
    false
}

/// Whether the objects `roots` of `d` hold a line that folds and can be changed, looking through
/// groups and clip groups as [`role_targets`] does and stopping at the first. As Set Fold
/// Angle takes them, an object inside another one given is left out (a crease in a selected layer counts
/// no more than the layer does), a layer is left out, and a path of a compound path stands for the
/// compound path, which holds its role, unless it is locked or hidden.
fn any_fold_line(d: &Document, roots: &[NodeId], table: &RoleTable) -> bool {
    #[cfg(any(test, feature = "test-access"))]
    FOLD_ANCESTRY_SCANS.update(|count| count + 1);

    fn find(n: &Node, hit: &dyn Fn(&Node) -> bool) -> bool {
        match &n.kind {
            // A group's clipping path draws no stroke.
            NodeKind::Group { children, .. } => children.iter().any(|c| !matches!(c.kind, NodeKind::Path { clipping: true, .. }) && find(c, hit)),
            _ => hit(n),
        }
    }
    let editable = d.editable();
    let hit = |n: &Node| table.role_of(n).is_some_and(folds) && editable(n.id);
    let given: HashSet<NodeId> = roots.iter().copied().collect();
    // Each object's place, from the document's lookup of ids.
    let outer = |id: NodeId| -> Option<NodeId> {
        let a = d.ancestry(id)?;
        let (_, up) = a.split_last()?;
        if up.iter().any(|p| given.contains(p)) {
            return None;
        }
        match up.last().copied().filter(|p| matches!(d.node(*p).map(|n| &n.kind), Some(NodeKind::Compound { .. }))) {
            // A locked or hidden path of a compound path is left out, as `editable_members` leaves it.
            Some(_) if !editable(id) => None,
            Some(compound) => Some(compound),
            None => Some(id),
        }
    };
    // An object given twice is looked through once.
    let mut seen = HashSet::new();
    roots
        .iter()
        .filter_map(|id| outer(*id))
        .filter(|id| seen.insert(*id))
        .filter_map(|id| d.node(id))
        .filter(|n| !n.is_layer())
        .any(|n| find(n, &hit))
}

/// The text `n`'s data holds under [`KEY`], if any.
fn stored(n: &Node) -> Option<&str> {
    n.extras().attrs.as_deref()?.data.iter().find(|(k, _)| k == KEY).map(|(_, v)| v.as_str())
}

/// `n`'s own fold angle: the number its data holds under [`KEY`], when it is a finite number from
/// -180 to 180, to the millionth of a degree it folds at ([`kept_angle`]). Anything else reads as
/// no angle of its own.
pub(crate) fn own_angle(n: &Node) -> Option<f64> {
    stored(n)?.trim().parse::<f64>().ok().filter(|a| a.is_finite() && RANGE.contains(a)).map(kept_angle)
}

/// Whether a line with `role` folds: every role but Cut.
pub fn folds(role: Role) -> bool {
    kind(role).fold_angle().is_some()
}

/// Writes `angle` (`None`: takes it away) into object `id`'s data → whether its data changed.
pub fn store(d: &mut Document, id: NodeId, angle: Option<f64>) -> bool {
    // `+ 0.0` turns -0 into 0, so a line set to 0° reads "0".
    let text = angle.map(|a| format!("{}", a + 0.0));
    // Read first: taking the node to change it copies it, its geometry included. An angle stored
    // as other text for the same number ("45.0") is kept; a reset removes any stored text.
    let same = |n: &Node| match angle {
        Some(a) => own_angle(n) == Some(a),
        None => stored(n).is_none(),
    };
    if d.node(id).is_none_or(same) {
        return false;
    }
    let Some(n) = d.node_mut(id) else { return false };
    n.edit_attrs(|a| match text {
        Some(text) => match a.data.iter_mut().find(|(k, _)| k == KEY) {
            Some(e) => e.1 = text,
            None => a.data.push((KEY.into(), text)),
        },
        None => a.data.retain(|(k, _)| k != KEY),
    });
    true
}

/// What Set Fold Angle can change among the objects `roots` of `d` (through groups and clip
/// groups, leaving out what is locked or hidden, as `addon.packaging.setFoldAngle` does).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FoldAngles {
    /// How many lines that fold it can change.
    pub lines: usize,
    /// The angle they all fold at (their own or their role's); `None` when they differ or there
    /// are none.
    pub angle: Option<f64>,
    /// How many of them have an angle of their own.
    pub own: usize,
    /// How many of them hold text under [`KEY`], an angle or not: what `reset: true` takes away.
    pub stored: usize,
}

/// The lines that fold among the outermost objects `roots` of `d` that Set Fold Angle can change,
/// with their roles, in order.
pub fn changeable<'a>(d: &'a Document, roots: &[NodeId]) -> Vec<(&'a Node, Role)> {
    let table = RoleTable::of(d);
    let editable = d.editable();
    let targets = role_targets(d, &editable_members(d, roots.to_vec()).0, false).0;
    // The role first: whether an object can be edited can take its bounds to find out.
    targets
        .iter()
        .filter_map(|id| d.node(*id))
        .filter_map(|n| table.role_of(n).filter(|r| folds(*r)).filter(|_| editable(n.id)).map(|r| (n, r)))
        .collect()
}

impl FoldAngles {
    /// Counts line `n`, which has `role` and can be changed; a line that does not fold is left out.
    pub fn add(&mut self, n: &Node, role: Role) {
        let Some(default) = kind(role).fold_angle() else { return };
        let own = own_angle(n);
        let a = own.unwrap_or(default);
        self.angle = if self.lines == 0 { Some(a) } else { self.angle.filter(|b| *b == a) };
        self.lines += 1;
        self.own += usize::from(own.is_some());
        self.stored += usize::from(stored(n).is_some());
    }
}
