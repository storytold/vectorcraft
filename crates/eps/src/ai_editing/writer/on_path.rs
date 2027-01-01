//! Objects on Path groups, as [`crate::import`]'s `.ai` reader reads them (`read/on_path.rs`): the
//! group as any other, with a `Persistent ID` in the dictionary of each of its members (the path's
//! with `KeyPath` 1, each object's with its place along the path, `ConstraintArtOrderId`, and the
//! angle of its frame, `BBAccumRotation`, in radians counterclockwise in art space), and a record in
//! the `Constraint Data` array of the `/Document` dictionary naming them, with Pivot and Rotate.
//! A group the reader would leave plain, or whose objects a later edit would place differently, is
//! written without a record, with a warning.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

use vectorcraft_doc::objects_on_path::{CENTER, Member, ObjectsOnPath, attachable_path, layout, path_length};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

use super::Writer;
use crate::import::{MAX_ON_PATH_IDS, MAX_ON_PATH_RECORDS, MAX_ON_PATH_TAGGED, ON_PATH_NAME};

pub(in crate::ai_editing) const ON_PATH: &str = "Objects on Path groups with a Space or start of their own, with a sheared object, or a reflected one whose Pivot isn't the center, with an object that has no size or is scaled to almost none, with a blend, envelope, gradient mesh or other live object than a graph, symbol instance or live shape as an object, with type that has an art style, a guide of several parts, an Image Trace, Shaper or compound shape group or an object or symbol whose strokes, patterns, effects or type are written as other art, or of whose image only a part is, as an object, whose path isn't written as one path (one with several parts, an opacity mask, several fills or strokes, a stroke a plain line can't draw or geometry effects among them), written with an art style, inside objects with geometry or Pathfinder effects or a group's own fills and strokes, or in opacity masks, pattern tiles, symbols, live objects, graphs and art cut to a clipping object that isn't a path, and those past 1,000 groups, 9,999 objects in a group or 100,000 paths and objects in all, are written as plain groups in the editing data for other apps";

/// How far each number of a frame, without its angle, may be from an unsheared scale's, against the
/// largest of them.
const FRAME_TOLERANCE: f64 = 1e-6;
/// How far along its path a group may start its objects, against the path's length, to be written as
/// starting at the path's first anchor.
const START_TOLERANCE: f64 = 1e-6;

/// What the Objects on Path groups written so far leave for the art and the `/Document` dictionary.
#[derive(Default)]
pub(super) struct OnPath {
    /// The entries of the dictionary of the group's member being written, and the member's id.
    role: Option<(NodeId, String)>,
    /// The member whose dictionary took its entries last is written with an art style.
    styled: bool,
    /// The member being written holds art written with other bounds than it has ([`Writer::rebound`]).
    pub(super) rebound: bool,
    /// The symbols whose definitions hold such art.
    rebound_symbols: HashSet<String>,
    /// How many ids the members written have.
    ids: usize,
    /// The groups' records.
    records: Vec<String>,
    /// How many of the times in [`Writer::left_out`] were in objects taken out with their art style,
    /// which are written again without it ([`Writer::cut_on_path`]).
    pub(super) cut: usize,
}

/// What [`OnPath`] holds, and whether the [`ON_PATH`] warning is given, before an object is tried with
/// an art style ([`Writer::on_path_mark`]).
pub(super) struct OnPathMark {
    rebound: bool,
    warned: bool,
}

impl OnPath {
    /// What an object's dictionary takes ([`Writer::on_path_role`]), for [`Self::member_back`].
    pub(super) fn member(&self) -> (Option<(NodeId, String)>, bool) {
        (self.role.clone(), self.styled)
    }

    /// The object written since [`Self::member`] was taken out: what its dictionary took is left for
    /// the object written in its place.
    pub(super) fn member_back(&mut self, member: (Option<(NodeId, String)>, bool)) {
        (self.role, self.styled) = member;
    }
}

/// The `Persistent ID` number `n`.
fn uuid(n: usize) -> String {
    format!("00000000-0000-4000-8000-{n:012x}")
}

/// The Objects on Path groups on `doc`'s layers whose path baking leaves as it is, inside no object
/// that baking changes for effects, fills or strokes of its own ([`vectorcraft_effects::needs_bake`]),
/// and the objects of these groups that it leaves as they are.
pub(in crate::ai_editing) fn unbaked_on_path(doc: &Document) -> HashSet<NodeId> {
    let mut any = false;
    doc.walk(|n| any |= n.extras().objects_on_path.is_some());
    if !any {
        return HashSet::new();
    }
    // An instance is placed by its symbol's art.
    let changed = changed_symbols(doc);
    let baked = |n: &Node| vectorcraft_effects::needs_bake(n) || uses(n, &changed);
    fn walk(nodes: &[Arc<Node>], baked: &dyn Fn(&Node) -> bool, out: &mut HashSet<NodeId>) {
        for n in nodes {
            let Some(children) = n.children() else { continue };
            let mut own = (**n).clone();
            if let Some(c) = own.children_mut() {
                c.clear();
            }
            if vectorcraft_effects::needs_bake(&own) {
                continue;
            }
            if let Some(on_path) = n.extras().objects_on_path.as_deref()
                && children.iter().any(|c| c.id == on_path.path && !baked(c))
            {
                out.insert(n.id);
                out.extend(children.iter().filter(|c| !baked(c)).map(|c| c.id));
            }
            walk(children, baked, out);
        }
    }
    let mut out = HashSet::new();
    walk(&doc.layers, &baked, &mut out);
    out
}

/// Does `n` hold an instance of a symbol of `symbols`?
fn uses(n: &Node, symbols: &HashSet<&str>) -> bool {
    let mut found = false;
    if !symbols.is_empty() {
        n.walk(&mut |c| found |= matches!(&c.kind, NodeKind::SymbolInstance { symbol, .. } if symbols.contains(symbol.as_str())));
    }
    found
}

/// The symbols whose art baking changes, instances of other such symbols in it included.
fn changed_symbols(doc: &Document) -> HashSet<&str> {
    let baked = doc.symbols.iter().filter(|s| vectorcraft_effects::needs_bake(&s.art));
    let mut changed: HashSet<&str> = baked.map(|s| s.name.as_str()).collect();
    loop {
        let left = doc.symbols.iter().filter(|s| !changed.contains(s.name.as_str()));
        let more: Vec<&str> = left.filter(|s| uses(&s.art, &changed)).map(|s| s.name.as_str()).collect();
        if more.is_empty() {
            return changed;
        }
        changed.extend(more);
    }
}

/// Does `on_path` start its objects at the first anchor of the path `n`, as [`layout`] takes its
/// start? One that is off by rounding does.
fn starts_at_the_path(on_path: &ObjectsOnPath, n: &Node) -> bool {
    let Some((len, closed)) = attachable_path(n).and_then(path_length) else { return false };
    let (start, _) = layout(len, closed, on_path.members.len(), None, on_path.start);
    let near = len * START_TOLERANCE;
    start <= near || (closed && len - start <= near)
}

/// Does `m`'s frame, without its angle, only scale the object, so that the frame the reader gives it
/// (turned by the angle, not scaled) puts the reference point `pivot` where this one does? One that
/// also reflects does for the center alone. One with almost no area does not: the object stays where
/// it is when the path changes ([`Member::has_area`]), and would follow the path in the reader's.
fn frame_reads_back(m: &Member, pivot: u8) -> bool {
    if !m.has_area() {
        return false;
    }
    let [a, b, c, d, ..] = m.frame.as_coeffs();
    let (sin, cos) = m.angle.sin_cos();
    let shape = [cos * a + sin * b, cos * b - sin * a, cos * c + sin * d, cos * d - sin * c];
    let most = shape.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    if !shape.iter().all(|v| v.is_finite()) || most <= 0.0 {
        return false;
    }
    let [x, skew_x, skew_y, y] = shape.map(|v| v / most);
    let scales = if pivot == CENTER { x != 0.0 && y != 0.0 } else { x > 0.0 && y > 0.0 };
    scales && skew_x.abs() <= FRAME_TOLERANCE && skew_y.abs() <= FRAME_TOLERANCE
}

impl Writer<'_> {
    /// Writes the members `children` of Objects on Path group `g` with their ids and adds the
    /// group's record. False, writing nothing, when `g` isn't such a group or is written as a plain
    /// group, with a warning. The record is left out, with the warning, when a member wasn't written
    /// as itself or its path as one path: the reader passes over ids no record names.
    #[inline(never)]
    pub(super) fn on_path_members(&mut self, g: &Node, children: &[Arc<Node>]) -> bool {
        // An object's drawn look and art drawn for an object aren't the document's own group.
        let Some(on_path) = g.extras().objects_on_path.as_deref().filter(|_| !self.in_look && self.drawn == 0) else { return false };
        let Some(places) = self.on_path_places(g, on_path, children) else {
            self.warn(ON_PATH);
            return false;
        };
        let charged = self.charges();
        // The group may itself be an object of a group being written, whose entries its own
        // dictionary takes after its members.
        let outer = self.on_path.role.take();
        let first = self.on_path.ids;
        self.on_path.ids += places.len();
        let (mut whole, mut rebound) = (true, self.on_path.rebound);
        for c in children {
            let Some(at) = places.get(&c.id) else { continue };
            let id = uuid(first + at);
            let entries = match at.checked_sub(1).and_then(|i| Some((i, on_path.members.get(i)?))) {
                None => format!("%_({id}) /String (Persistent ID) ,\n%_1 /Bool (KeyPath) ,\n"),
                Some((i, m)) => {
                    // Art space's y points up, the document's down.
                    let angle = 0.0 - m.angle;
                    format!("%_{i} /Int (ConstraintArtOrderId) ,\n%_({id}) /String (Persistent ID) ,\n%_({angle}) /String (BBAccumRotation) ,\n")
                }
            };
            self.on_path.role = Some((c.id, entries));
            let (objects, definitions) = (self.objects, self.definition_objects);
            self.on_path.rebound = false;
            self.node(c);
            whole &= self.on_path.role.take().is_none();
            // The written object has to have the object's bounds, which place it on the path. An art
            // style keeps the object itself, but what a group or symbol with one holds is written as
            // other art too. The path is one path, not a group of its fills and strokes.
            let own = self.objects.saturating_sub(objects).saturating_sub(self.definition_objects.saturating_sub(definitions));
            let changed = std::mem::take(&mut self.on_path.rebound);
            let holder = |orig: &Node| matches!(orig.kind, NodeKind::Group { .. } | NodeKind::SymbolInstance { .. });
            let kept = self.on_path.styled && !self.styled.get(&c.id).is_some_and(|orig| holder(orig));
            let one = self.on_path.styled || (self.unbaked_on_path.contains(&c.id) && (*at > 0 || own == 1));
            whole &= one && (kept || !changed);
            rebound |= changed;
        }
        // For the object this group is of another group.
        self.on_path.rebound = rebound;
        self.on_path.role = outer;
        // Groups on a path inside this one have added their records.
        let left_out = self.left_out - charged.left_out != self.on_path.cut - charged.on_path_cut;
        if !whole || left_out || self.on_path.records.len() >= MAX_ON_PATH_RECORDS {
            self.warn(ON_PATH);
            return true;
        }
        self.on_path.records.push(record(on_path, first));
        true
    }

    /// An object taken out since `c` is written again without its art style: the times art of it was left
    /// out don't count for the Objects on Path group it is in.
    pub(super) fn cut_on_path(&mut self, c: super::Charges) {
        self.on_path.cut = c.on_path_cut + (self.left_out - c.left_out);
    }

    /// The place of each member of Objects on Path group `g` in its record: the path at 0, then the
    /// objects in their order along it. `None` when the group is written as a plain group.
    fn on_path_places(&self, g: &Node, on_path: &ObjectsOnPath, children: &[Arc<Node>]) -> Option<HashMap<NodeId, usize>> {
        let placed = self.hidden == 0 && self.nest == 0 && self.clip.is_none() && !self.in_symbol && !self.in_graph;
        if !placed || !self.unbaked_on_path.contains(&g.id) {
            return None;
        }
        // Other values count as Auto.
        let spaced = on_path.spacing.is_some_and(|s| s.is_finite() && s >= 0.0);
        let starts = children.iter().any(|c| c.id == on_path.path && starts_at_the_path(on_path, c));
        if spaced || !starts || on_path.pivot > 8 || !on_path.rotate.is_finite() {
            return None;
        }
        let count = on_path.members.len() + 1;
        if count < 2 || count != children.len() || count > MAX_ON_PATH_IDS || self.on_path.ids + count > MAX_ON_PATH_TAGGED {
            return None;
        }
        let mut places = HashMap::from([(on_path.path, 0)]);
        for (i, m) in on_path.members.iter().enumerate() {
            if places.insert(m.id, i + 1).is_some() || !frame_reads_back(m, on_path.pivot) {
                return None;
            }
        }
        let reads = |c: &Node| match places.get(&c.id) {
            Some(0) => attachable_path(c).is_some_and(|p| p.subpaths.iter().filter(|s| !s.anchors.is_empty()).count() == 1),
            Some(_) => self.on_path_object(c),
            None => false,
        };
        children.iter().all(|c| reads(c)).then_some(places)
    }

    /// Does object `n` of an Objects on Path group open as one object that has a size, under the id
    /// the reader gives it first? Blends, envelopes and type with an art style take the place of
    /// their drawn look under another id, the other live objects are written as their art, and the
    /// source kept in Image Trace and Shaper groups isn't in their bounds but in the plain group's.
    fn on_path_object(&self, n: &Node) -> bool {
        let styled_type = self.styled.get(&n.id).is_some_and(|orig| matches!(orig.kind, NodeKind::Text(_)));
        let mut sources = false;
        n.walk(&mut |c| sources |= c.extras().trace.is_some() || c.extras().shaper.is_some() || c.is_compound_shape());
        !styled_type
            && !sources
            && super::finite_bounds(n).is_some()
            && match &n.kind {
                NodeKind::Path { path, guide: true, .. } => path.subpaths.iter().filter(|s| !s.anchors.is_empty()).count() == 1,
                NodeKind::Image(_) => !n.is_distorted_image(),
                NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Group { .. } => true,
                NodeKind::Text(_) | NodeKind::SymbolInstance { .. } => true,
                _ => false,
            }
    }

    /// Art other than an object's drawn look is written with other bounds than it has: a stroke as its
    /// outline or a brush's art, type as its outlines, a pattern as its tiles, a live object as its
    /// art, art cut to a clipping object, part of an image, or an instance with the rectangle text
    /// wraps around. That of an opacity mask or a pattern's definition is no matter to the object, and
    /// a symbol's definition passes it on to the instances ([`Self::rebound_instance`]).
    pub(super) fn rebound(&mut self) {
        self.on_path.rebound |= !self.in_look;
    }

    /// The art of symbol `name`'s definition was written; `outer` says what [`Self::rebound`] said of
    /// the object before it.
    pub(super) fn rebound_symbol(&mut self, name: &str, outer: bool) {
        if std::mem::replace(&mut self.on_path.rebound, outer) {
            self.on_path.rebound_symbols.insert(name.to_string());
        }
    }

    /// An instance of symbol `name`, which is defined, is written: its bounds are its symbol's art's.
    pub(super) fn rebound_instance(&mut self, name: &str) {
        if self.on_path.rebound_symbols.contains(name) {
            self.rebound();
        }
    }

    /// Where the groups written so far are, for [`Self::on_path_back`].
    pub(super) fn on_path_mark(&self) -> OnPathMark {
        OnPathMark { rebound: self.on_path.rebound, warned: self.warnings.iter().any(|w| w == ON_PATH) }
    }

    /// An object tried with an art style since `mark` is written again without it: a group in it, or
    /// itself one, may still be written live. The [`ON_PATH`] warning stays with `defined`, as a
    /// definition written since may have given it. [`OnPath::member_back`] leaves the object's entries
    /// for its dictionary again.
    pub(super) fn on_path_back(&mut self, mark: OnPathMark, defined: bool) {
        self.on_path.rebound = mark.rebound;
        if !mark.warned && !defined {
            self.warnings.retain(|w| w != ON_PATH);
        }
    }

    /// The entries that `n`'s dictionary gives it as a member of the Objects on Path group being
    /// written.
    pub(super) fn on_path_role(&mut self, n: NodeId) -> Option<String> {
        if self.in_look || self.drawn > 0 {
            return None;
        }
        let (_, entries) = self.on_path.role.take_if(|(id, _)| *id == n)?;
        // An object with an art style is on `%_` lines after its drawn look; the group is not.
        self.on_path.styled = self.hidden > 0;
        Some(entries)
    }

    /// The `/Document` dictionary's entry for the groups' records, once the art is written (empty
    /// without any).
    pub(in crate::ai_editing) fn constraint_data(&self) -> String {
        if self.on_path.records.is_empty() {
            return String::new();
        }
        format!("%_/Array :\n{}%_; (Constraint Data) ,\n", self.on_path.records.concat())
    }
}

/// The record of a group with the ids from number `first` on, the path's first.
fn record(on_path: &ObjectsOnPath, first: usize) -> String {
    let members = on_path.members.len();
    let mut s = format!("%_/Dictionary :\n%_1 /Int (Constraint Verison) ,\n%_({ON_PATH_NAME}) /UnicodeString (Constraint Name) ,\n%_/Array :\n");
    for i in 0..=members {
        let _ = writeln!(s, "%_({}) /UnicodeString ,", uuid(first + i));
    }
    s.push_str("%_; (Constraint IDs) ,\n%_/Dictionary :\n%_0 /Real (StartRangeFraction) ,\n%_/Array :\n");
    s.push_str(&"%_/Dictionary :\n%_; ,\n".repeat(members));
    s.push_str("%_; (ConstraintArtData) ,\n%_/Array :\n");
    for i in 0..members {
        let _ = writeln!(s, "%_{i} /Int ,");
    }
    let _ = write!(
        s,
        "%_; (ObjectsOrder) ,\n%_{} /Int (PivotPosition) ,\n%_1 /Bool (IsEquiSpaced) ,\n%_{} /Real (Rotation) ,\n%_; (Constraint Dict) ,\n%_; ,\n",
        on_path.pivot,
        on_path.rotate.to_radians()
    );
    s
}
