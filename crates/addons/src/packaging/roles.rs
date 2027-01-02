//! The cut, crease and other roles of a blank's lines, and their swatches.

use serde_json::{Value, json};
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{Color, Paint, Swatch};
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeId, NodeKind};
use vectorcraft_engine_base::Result;
use vectorcraft_engine_base::params::bad;
use vectorcraft_graph::{SeriesBands, SeriesCounts, kept_graph_stroke};

/// Document unknown key: the role table, `{role id: swatch name}`.
pub const ROLES_KEY: &str = "packagingRoles";

/// The command that gives lines a role.
pub const SET_ROLE: &str = "addon.packaging.setRole";

/// What a fold line does when the blank is cut and folded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Separates the material.
    Cut,
    /// A fold.
    Crease,
    /// A fold cut part way through the board.
    PartialCut,
    /// A fold along a line of cuts.
    Perforation,
}

impl Role {
    pub const ALL: [Role; 4] = [Role::Cut, Role::Crease, Role::PartialCut, Role::Perforation];

    /// The role's id in params and in the role table.
    pub fn id(self) -> &'static str {
        match self {
            Role::Cut => "cut",
            Role::Crease => "crease",
            Role::PartialCut => "partialCut",
            Role::Perforation => "perforation",
        }
    }

    /// The role's name, which is also its default swatch's name.
    pub fn name(self) -> &'static str {
        match self {
            Role::Cut => "Cut",
            Role::Crease => "Crease",
            Role::PartialCut => "Partial Cut",
            Role::Perforation => "Perforation",
        }
    }

    pub fn from_id(id: &str) -> Option<Role> {
        Role::ALL.into_iter().find(|r| r.id() == id)
    }

    /// The color a missing role swatch is made with (VectorCraft's own values): Cut 100% magenta,
    /// Crease 100% cyan, Partial Cut 100% yellow, Perforation 50% magenta and 50% cyan.
    fn color(self) -> Color {
        match self {
            Role::Cut => Color::cmyk(0.0, 1.0, 0.0, 0.0),
            Role::Crease => Color::cmyk(1.0, 0.0, 0.0, 0.0),
            Role::PartialCut => Color::cmyk(0.0, 0.0, 1.0, 0.0),
            Role::Perforation => Color::cmyk(0.5, 0.5, 0.0, 0.0),
        }
    }

    pub fn index(self) -> usize {
        Role::ALL.iter().position(|r| *r == self).unwrap_or(0)
    }
}

/// The swatch each role is carried by, in [`Role::ALL`] order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleTable(pub [String; 4]);

impl RoleTable {
    /// The document's role table, with each missing or damaged entry at its default. When a damaged
    /// table names one swatch for two roles, the later role takes its default name instead, or
    /// "Crease 2" and so on when an earlier role has that.
    pub fn of(d: &Document) -> RoleTable {
        let stored = d.unknown.get(ROLES_KEY).and_then(Value::as_object);
        let mut names: Vec<String> = Vec::with_capacity(Role::ALL.len());
        for r in Role::ALL {
            let name = match stored.and_then(|m| m.get(r.id())).and_then(Value::as_str) {
                Some(name) if !name.is_empty() && !names.iter().any(|n| n == name) => name.to_string(),
                _ => {
                    let base = r.name();
                    std::iter::once(base.to_string())
                        .chain((2..).map(|i| format!("{base} {i}")))
                        .find(|n| !names.contains(n))
                        .unwrap_or_else(|| base.to_string())
                }
            };
            names.push(name);
        }
        RoleTable(Role::ALL.map(|r| names.get(r.index()).cloned().unwrap_or_else(|| r.name().to_string())))
    }

    /// The swatch of `role`.
    pub fn swatch(&self, role: Role) -> &str {
        self.0.get(role.index()).map_or("", String::as_str)
    }

    /// The role swatch `name` carries.
    pub fn role_of_swatch(&self, name: &str) -> Option<Role> {
        Role::ALL.into_iter().find(|r| self.swatch(*r) == name)
    }

    /// The role of object `n`: the role of the swatch its top stroke is painted with.
    pub fn role_of(&self, n: &Node) -> Option<Role> {
        if !can_carry(n) {
            return None;
        }
        match &n.appearance.stroke()?.paint {
            Paint::Solid { swatch: Some(name), .. } => self.role_of_swatch(name),
            _ => None,
        }
    }

    /// The role of the top stroke when it is visible and has positive width and opacity.
    pub fn drawn_role_of(&self, n: &Node) -> Option<Role> {
        n.appearance.stroke().filter(|s| s.visible && s.width > 0.0 && s.opacity > 0.0)?;
        self.role_of(n)
    }

    /// Makes this the role table that `d` stores. The entries of other roles, which this version
    /// doesn't have, stay as they are stored, and so does the entry of each role that keeps its
    /// swatch, also one that can't be read. When the table would then be read as another one, all
    /// four roles are written.
    pub fn store(&self, d: &mut Document) {
        let was = RoleTable::of(d);
        let stored = d.unknown.get(ROLES_KEY).and_then(Value::as_object).cloned().unwrap_or_default();
        for all in [false, true] {
            let mut table = stored.clone();
            for r in Role::ALL {
                if all || self.swatch(r) != was.swatch(r) || !table.contains_key(r.id()) {
                    table.insert(r.id().to_string(), json!(self.swatch(r)));
                }
            }
            d.unknown.insert(ROLES_KEY.to_string(), Value::Object(table));
            if RoleTable::of(d) == *self {
                return;
            }
        }
    }
}

/// The names of the swatches that the table stored in `d` gives to roles that this version doesn't have.
fn unknown_role_swatches(d: &Document) -> impl Iterator<Item = &str> {
    let stored = d.unknown.get(ROLES_KEY).and_then(Value::as_object).into_iter().flatten();
    stored.filter(|(id, _)| Role::from_id(id).is_none()).filter_map(|(_, swatch)| swatch.as_str())
}

/// Whether the table stored in `d` gives swatch `name` to a role that this version doesn't have.
pub fn carries_unknown_role(d: &Document, name: &str) -> bool {
    unknown_role_swatches(d).any(|swatch| swatch == name)
}

/// The roles of the table stored in `d` that this version doesn't have move from swatch `from` to
/// swatch `to`.
pub fn move_unknown_roles(d: &mut Document, from: &str, to: &str) {
    if from == to || !carries_unknown_role(d, from) {
        return;
    }
    let Some(table) = d.unknown.get_mut(ROLES_KEY).and_then(Value::as_object_mut) else { return };
    for (_, swatch) in table.iter_mut().filter(|(id, swatch)| swatch.as_str() == Some(from) && Role::from_id(id).is_none()) {
        *swatch = json!(to);
    }
}

/// Swatch `from` of `d` is now named `to`, and `global` says whether it is still a global color.
/// A role it carried keeps it under the new name, as the strokes linked to it do; when it stopped
/// being global, which unlinks those strokes, the role moves to a new name that `setRole` makes a
/// swatch for. Another role that named `to` without such a swatch moves to a new name too, so no two
/// roles share a swatch. The stored roles that this version doesn't have do the same, but one whose
/// swatch stopped being global stays as it is stored.
pub fn role_swatch_edited(d: &mut Document, from: &str, to: &str, global: bool) {
    let before = RoleTable::of(d);
    let mut table = before.clone();
    for r in Role::ALL {
        let name = table.swatch(r).to_string();
        let moved = if name == from && global {
            Some(to.to_string())
        } else if name == from || (name == to && from != to) {
            Some(free_role_name(d, &table, r))
        } else {
            None
        };
        if let (Some(new), Some(slot)) = (moved, table.0.get_mut(r.index())) {
            *slot = new;
        }
    }
    if table != before {
        table.store(d);
    }
    if from != to && carries_unknown_role(d, to) {
        // `from` is not free for them, since the roles that have it move to `to` next.
        let free = free_name(d, to, |n| n == from || table.role_of_swatch(n).is_some());
        move_unknown_roles(d, to, &free);
    }
    if global {
        move_unknown_roles(d, from, to);
    }
}

/// A name for `role`'s swatch that no other role of `table` uses ([`free_name`]): the role's name, else
/// "Cut 2", "Cut 3"…
fn free_role_name(d: &Document, table: &RoleTable, role: Role) -> String {
    free_name(d, role.name(), |n| Role::ALL.into_iter().any(|r| r != role && table.swatch(r) == n))
}

/// The first of `base`, "`base` 2", "`base` 3"… that no swatch or color group of `d` has, nor a stored
/// role that this version doesn't have, and that `taken` doesn't hold for. The document holds finitely
/// many names, so the search always ends at a free one.
fn free_name(d: &Document, base: &str, taken: impl Fn(&str) -> bool) -> String {
    let free = |n: &str| !d.swatch_name_taken(n) && !carries_unknown_role(d, n) && !taken(n);
    if free(base) {
        return base.to_string();
    }
    (2usize..).map(|i| format!("{base} {i}")).find(|n| free(n)).unwrap_or_else(|| base.to_string())
}

/// Whether `n` can carry a role: a path (a live shape too) that is neither a clipping path nor a
/// guide, or a compound path.
pub fn can_carry(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Path { clipping, guide, .. } => !clipping && !guide,
        NodeKind::Compound { .. } => true,
        _ => false,
    }
}

/// `ids` less the paths of compound paths among them that are locked or hidden (or in a locked or
/// hidden group or layer, or on a locked artboard), and how many different ones were left out.
pub fn editable_members(d: &Document, ids: Vec<NodeId>) -> (Vec<NodeId>, usize) {
    let ok = d.editable();
    let member = |id: NodeId| d.parent_of(id).is_some_and(|p| matches!(d.node(p).map(|n| &n.kind), Some(NodeKind::Compound { .. })));
    let mut left = std::collections::HashSet::new();
    let kept = ids
        .into_iter()
        .filter(|id| {
            let out = member(*id) && !ok(*id);
            if out {
                left.insert(*id);
            }
            !out
        })
        .collect();
    (kept, left.len())
}

/// The objects under the outermost objects `roots` that can carry a role, through groups and clip
/// groups, each once, and
/// how many of `roots` and their members can't (text, images, symbol instances and other objects).
/// With `editable`, objects that are locked or hidden, are in a locked or hidden group or layer, or
/// are on a locked artboard are left out and counted as skipped.
pub fn role_targets(d: &Document, roots: &[NodeId], editable: bool) -> (Vec<NodeId>, usize) {
    fn walk(n: &Node, out: &mut Vec<NodeId>, skipped: &mut usize) {
        match &n.kind {
            NodeKind::Group { children, .. } => {
                for c in children {
                    // A group's clipping path draws no stroke: it is skipped.
                    if matches!(c.kind, NodeKind::Path { clipping: true, .. }) {
                        *skipped += 1;
                    } else {
                        walk(c, out, skipped);
                    }
                }
            }
            _ if can_carry(n) => out.push(n.id),
            _ => *skipped += 1,
        }
    }
    let (mut out, mut skipped) = (vec![], 0);
    // A path of a compound path is painted with the compound's appearance: the compound takes the
    // role. `roots` come from `checked_ids_or_selection`, which keeps only outermost objects, so a
    // group and its member are never both roots.
    let mut seen = std::collections::HashSet::new();
    let compound_of = |id: NodeId| d.parent_of(id).filter(|p| matches!(d.node(*p).map(|n| &n.kind), Some(NodeKind::Compound { .. })));
    for n in roots.iter().map(|id| compound_of(*id).unwrap_or(*id)).filter(|id| seen.insert(*id)).filter_map(|id| d.node(id)) {
        walk(n, &mut out, &mut skipped);
    }
    if editable {
        // Named directly or not, a locked or hidden object, or one in a locked or hidden group or
        // layer or on a locked artboard, stays as it is.
        let ok = d.editable();
        let before = out.len();
        out.retain(|id| ok(*id));
        skipped += before - out.len();
    }
    (out, skipped)
}

/// Why swatch `name` of `d` can't carry a role, if it can't.
pub fn unfit_swatch(d: &Document, name: &str) -> Option<String> {
    if name == REGISTRATION || name == "[None]" {
        return Some(format!("`{name}` can't carry a role"));
    }
    let Some(sw) = d.swatch(name) else { return Some(format!("no swatch `{name}`")) };
    match &sw.paint {
        Paint::Solid { swatch: Some(_), .. } => Some(format!("`{name}` is a tint swatch: pick its base or another global or spot color")),
        Paint::Solid { .. } if sw.global => None,
        Paint::Solid { .. } => Some(format!("`{name}` is a process color: pick a global or spot color")),
        _ => Some(format!("`{name}` isn't a color swatch")),
    }
}

/// `role`'s swatch in `d`, made as a global spot swatch in the document's color mode when `d`
/// lacks it → its paint at 100%. When a color group or a swatch that can't carry a role (a process
/// color that is not global, a tint, a gradient) has the swatch's name, the swatch is made under a
/// free name, which the role table then gives the role.
pub fn role_paint(d: &mut Document, role: Role) -> Result<Paint> {
    let mut table = RoleTable::of(d);
    let current = table.swatch(role);
    let taken = match d.swatch(current) {
        Some(_) => unfit_swatch(d, current).is_some(),
        None => d.swatch_name_taken(current),
    };
    if taken {
        let free = free_role_name(d, &table, role);
        if let Some(slot) = table.0.get_mut(role.index()) {
            *slot = free;
        }
        table.store(d);
    }
    let name = table.swatch(role);
    if d.swatch(name).is_none() {
        let model = d.color_mode.model();
        let color = role.color();
        let color = if color.model() == model {
            color
        } else {
            let cms = vectorcraft_color::cms::active();
            cms.convert(&color, model, cms.settings().intent)
        };
        d.swatches.push(Swatch { name: name.to_string(), paint: Paint::solid(color), global: true, spot: true });
    }
    if let Some(why) = unfit_swatch(d, name) {
        return Err(bad(SET_ROLE, format!("{why} (the {} role's swatch; addon.packaging.setRoleSwatch picks another)", role.name())));
    }
    d.tint_paint(name, 1.0).ok_or_else(|| bad(SET_ROLE, format!("`{name}` isn't a global or spot color")))
}

/// Gives object `id` of `d` `role`'s `paint` (`None`: takes its role away) → the index of the stroke row it wrote when
/// that row is shown, also when the row already looked that way.
pub fn give_role(
    d: &mut Document,
    table: &RoleTable,
    id: NodeId,
    paint: Option<&Paint>,
    overprint: bool,
    bands: &mut SeriesBands,
    counts: &mut SeriesCounts,
) -> Option<usize> {
    let had = table.role_of(d.node(id)?);
    if paint.is_none() && had.is_none() {
        let kept_role = match kept_graph_stroke(d, id, bands, counts) {
            Some(Paint::Solid { swatch: Some(name), .. }) => table.role_of_swatch(name),
            _ => None,
        };
        kept_role?;
        // A stale mark clears the graph's role without changing its own stroke.
        let items = &d.node(id)?.appearance.items;
        return items.iter().rposition(|it| !it.is_fill()).filter(|at| items.get(*at).is_some_and(AppearanceItem::visible));
    }
    let n = d.node_mut(id)?;
    let mut a = (*n.appearance).clone();
    match paint {
        Some(paint) => {
            a.set_stroke(paint.clone());
            if let Some(st) = a.stroke_mut() {
                if st.width <= 0.0 {
                    st.width = 1.0;
                }
                // A hidden stroke would carry the role without drawing or printing the line.
                st.visible = true;
                st.overprint = overprint;
            }
        }
        None => {
            had?;
            if let Some(st) = a.stroke_mut() {
                if let Paint::Solid { color, .. } = st.paint {
                    st.paint = Paint::solid(color);
                }
                st.overprint = false;
            }
        }
    }
    let row = a.items.iter().rposition(|it| !it.is_fill()).filter(|at| a.items.get(*at).is_some_and(AppearanceItem::visible));
    if a != *n.appearance {
        n.appearance = vectorcraft_doc::Shared::new(a);
    }
    row
}
