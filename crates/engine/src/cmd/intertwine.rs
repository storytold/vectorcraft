//! Object › Intertwine (#1763): objects that pass over and under each other.
//!
//! `object.intertwine.make` puts the selected objects in an Intertwine group
//! (`NodeKind::Intertwine`), `object.intertwine.release` gives them back as they were. In between,
//! `object.intertwine.arrange` picks overlap areas, by a click (`at`) or by an enclosed path drawn
//! around them (`area`), and changes the order the members are drawn in there: each member keeps
//! the areas where it is drawn over others, by tier (`NodeExtras::intertwine` and
//! `NodeExtras::intertwine_tiers`, see `vectorcraft_doc::intertwine`). Object › Expand turns the
//! group into a plain group of what it draws ([`expand_intertwines`]), which Ungroup takes apart.
//!
//! An overlap area is a face of the planar arrangement of what the members paint (their fills and
//! strokes, type outlined, with geometry effects and perspective applied; other objects by their
//! bounds): the part where two or more of them overlap, split wherever a member's edge crosses it.
//! The area a member is raised in is that
//! face grown a little ([`SEAM`]) into the parts where only that member paints ([`raised_area`]),
//! so its edge does not lie on the edge of the member it passes over: there, both edges would be
//! anti-aliased and the member below would show through as a hairline (#5337).
//!
//! Behaviour: <https://helpx.adobe.com/illustrator/using/intertwine-objects.html> (Make,
//! Release, clicking or drawing around an overlap, Bring to Front, Bring Forward, Send Backward
//! and Send to Back where three or more objects overlap:
//! <https://helpx.adobe.com/illustrator/desktop/manage-objects/reshape-transform-objects/create-intertwined-objects.html>).

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{FillRule, PathData, Point, SubPath};
use craft_pathops as po;
use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, Selection, TextWrap};
pub(super) use vectorcraft_flatten::intertwine::{evaluated_for, marks_around};
use vectorcraft_tools::builder::{is_live_paint, sources};
use vectorcraft_tools::intertwine::{
    Face, drawn_order, face_at, faces_in, faces_of, in_intertwine, is_intertwine, nonempty, painted_areas, refused_kind, refused_member,
};

use super::edit::{editable_roots, selected_roots};
use super::pathops::Beside;
use super::textwrap_results::{warn_dropped, with_dropped};
use super::{CommandSpec, EngineError, Result, Session, bad, checked_id, checked_ids_param, cmd, has_doc, has_selection, point_param};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "object.intertwine.make",
            "Make",
            ["Object", "Intertwine"],
            None,
            "{ids?: two or more objects (in any order; default: the selection; one that is hidden, locked or on a locked artboard is refused)} put the objects in an Intertwine group, in their stacking order, and choose the Intertwine tool, which arranges its overlap areas (object.intertwine.arrange) → {id}",
            has_selection,
            make
        ),
        cmd!(
            "object.intertwine.edit",
            "Edit",
            ["Object", "Intertwine"],
            None,
            "{} choose the Intertwine tool for the selected Intertwine group (Esc or Enter goes back to the tool before)",
            has_intertwine,
            edit
        ),
        cmd!(
            "object.intertwine.release",
            "Release",
            ["Object", "Intertwine"],
            None,
            "{} give the objects of the selected Intertwine groups back as they were made, dropping the arranged areas → {ids, warning? (objects lost text wrap options because wrapping text around them would take too much work)}",
            has_intertwine,
            release
        ),
        cmd!(
            "object.intertwine.arrange",
            "Arrange Intertwine Area",
            [],
            None,
            "{id?: Intertwine group (default: the selected one), at?: [x,y] (the overlap area under this point, as a click picks it) | area?: [[x,y]…] (a closed polygon drawn around overlap areas: every area whose inside it encloses), order?: toggle|front|forward|backward|back (toggle: the object drawn right below the top comes to the front, so two objects swap; forward and backward move an object one place up or down among the objects in that area; the others keep their order there), member?: id (front, forward, backward and back: the object to move; default: front and forward move the object right below the top, back and backward the top one), trimInnerStrokeLobes?: bool (default: the General preference; the value used joins the journal entry)} → {count: areas changed (an area already in that order is not changed, and with none changed there is no undo step), top: [id of the object now on top in each changed area], warning?: a stroke outline was too complex to trim}",
            has_doc,
            arrange
        ),
    ]
}

// ---------- predicates ----------

/// The Intertwine groups of the selection: selected ones, and those around a selected object.
/// None while an object of a dynamic symbol instance's art is selected.
fn selected_groups(s: &Session) -> Vec<NodeId> {
    let Some(st) = s.active().filter(|st| st.selection.symbol_part.is_none()) else { return vec![] };
    let mut out = vec![];
    let mut seen = HashSet::new();
    for id in &st.selection.objects {
        let group = st.doc.ancestry(*id).unwrap_or_default().into_iter().rev().find(|a| st.doc.node(*a).is_some_and(is_intertwine));
        if let Some(g) = group
            && seen.insert(g)
        {
            out.push(g);
        }
    }
    out
}

fn has_intertwine(s: &Session) -> std::result::Result<(), String> {
    has_selection(s)?;
    super::edit::no_symbol_part(s)?;
    if selected_groups(s).is_empty() { Err("select an Intertwine group".into()) } else { Ok(()) }
}

// ---------- Make / Release ----------

/// Why `n` can't go into an Intertwine group, if it can't (the help page's limits: no nested
/// Intertwine groups, Live Paint, Repeat or graphs).
fn refused(d: &Document, n: &Node) -> Option<&'static str> {
    let around = d.ancestry(n.id).unwrap_or_default();
    if around.iter().filter(|a| **a != n.id).filter_map(|a| d.node(*a)).any(is_intertwine) {
        return Some("an object already in an Intertwine group");
    }
    refused_member(n)
}

fn make(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.intertwine.make";
    let roots = match p.get("ids") {
        Some(_) => editable_roots(&s.doc()?.doc, &checked_ids_param(s, p, "ids", C)?, C)?,
        None => selected_roots(s)?,
    };
    if roots.len() < 2 {
        return Err(bad(C, "select two or more objects to intertwine"));
    }
    {
        let d = &s.doc()?.doc;
        for r in &roots {
            let n = d.node(*r).ok_or(EngineError::NoNode(*r))?;
            if n.is_layer() {
                return Err(bad(C, "layers can't be intertwined: select the objects in them"));
            }
            if let Some(what) = refused(d, n) {
                return Err(bad(C, format!("{what} can't be intertwined")));
            }
        }
    }
    let id = s.edit("Make Intertwine", |d, sel| {
        let id = d.alloc_id();
        super::textwrap::wrap_objects(d, &roots, |children| {
            let mut group = Node::new(id, NodeKind::Intertwine { children });
            group.gather_text_wrap();
            group
        })?;
        sel.set([id]);
        Ok(id)
    })?;
    choose_tool(s)?;
    Ok(json!({ "id": id.0 }))
}

/// Choose the Intertwine tool, which goes back to the tool chosen now.
fn choose_tool(s: &mut Session) -> Result<()> {
    let prev = Some(s.tool_id()).filter(|t| *t != "intertwine");
    let view = s.last_view;
    s.select_tool("intertwine", view)?;
    s.set_tool_option("prev", &json!(prev));
    Ok(())
}

fn edit(s: &mut Session, _: &Value) -> Result<Value> {
    let [g] = selected_groups(s)[..] else { return Err(bad("object.intertwine.edit", "select one Intertwine group")) };
    s.select(|_, sel| sel.set([g]))?;
    choose_tool(s)?;
    Ok(json!({ "id": g.0 }))
}

fn release(s: &mut Session, _: &Value) -> Result<Value> {
    let groups = selected_groups(s);
    let release = |d: &mut Document, sel: &mut Selection| {
        let before = d.clone();
        let mut out = vec![];
        let mut released = Beside::replacing(d, &groups);
        for g in &groups {
            let Some(n) = d.node(*g).cloned() else { continue };
            let mut members: Vec<Node> = n
                .children()
                .into_iter()
                .flatten()
                .map(|c| {
                    let mut c = (**c).clone();
                    without_areas(&mut c);
                    c
                })
                .collect();
            n.give_text_wrap(&mut members);
            out.extend(members.iter().map(|c| c.id));
            released.put(d, *g, members)?;
        }
        released.finish(d)?;
        fit_freed_wraps(&before, d, out.iter().copied())?;
        sel.set(out.iter().copied());
        Ok(out)
    };
    let (ids, wrap_dropped) = with_dropped(|| s.edit_keeping_template_sources("Release Intertwine", &groups, release))?;
    let mut reply = json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() });
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

// ---------- members that come and go ----------

/// Why `n` can't go into `parent`, an Intertwine group or a container inside one, if it can't
/// ([`refused_member`]). Other containers take it as they did.
pub(crate) fn refused_in(d: &Document, parent: Option<NodeId>, n: &Node) -> Option<&'static str> {
    parent.filter(|p| in_intertwine(d, *p)).and_then(|_| refused_member(n))
}

/// The Intertwine group that holds `id`, at any depth: the outermost when they are nested.
fn holder(d: &Document, id: NodeId) -> Option<NodeId> {
    d.ancestry(d.parent_of(id)?)?.into_iter().find(|a| d.node(*a).is_some_and(is_intertwine))
}

/// An Intertwine group and a kind of object in it that it can't take ([`refused_kind`]).
type Refusal = (NodeId, &'static str);

/// What the Intertwine groups around and under `roots` hold in `roots` that they can't take, by the
/// id of the object.
pub(crate) fn refused_under(d: &Document, roots: &[NodeId]) -> BTreeMap<NodeId, Refusal> {
    fn collect(n: &Node, group: Option<NodeId>, found: &mut BTreeMap<NodeId, Refusal>) {
        found.extend(group.zip(refused_kind(n)).map(|refusal| (n.id, refusal)));
        let group = group.or_else(|| is_intertwine(n).then_some(n.id));
        for c in n.children().into_iter().flatten() {
            collect(c, group, found);
        }
    }
    let mut found = BTreeMap::new();
    for n in roots.iter().filter_map(|id| d.node(*id)) {
        collect(n, holder(d, n.id), &mut found);
    }
    found
}

/// What a step that copies nothing put under `roots` that the Intertwine groups can't take: the
/// refusals of the objects that are not in `before` ([`refused_under`] before the step).
pub(crate) fn refused_since(d: &Document, roots: &[NodeId], before: &BTreeMap<NodeId, Refusal>) -> BTreeSet<Refusal> {
    refused_under(d, roots).into_iter().filter(|(id, _)| !before.contains_key(id)).map(|(_, refusal)| refusal).collect()
}

/// Objects that bring art an Intertwine group can't take into it, each with the refusal, in the
/// document they were found in. Later steps can copy that art, or make an image of it.
pub(crate) struct Arrivals {
    doc: Arc<Document>,
    /// The objects that expand: nothing around them is copied.
    roots: HashSet<NodeId>,
    objects: Vec<(NodeId, Refusal)>,
}

impl Arrivals {
    /// The objects under `roots` that the groups can't take and that are not in `before`
    /// ([`refused_under`] before the step that brought them).
    pub(crate) fn placed(d: &Arc<Document>, roots: &[NodeId], before: &BTreeMap<NodeId, Refusal>) -> Self {
        let objects = refused_under(d, roots).into_iter().filter(|(id, _)| !before.contains_key(id)).collect();
        Self { doc: d.clone(), roots: roots.iter().copied().collect(), objects }
    }

    /// The symbol instances under `roots` whose art the next step can bake ([`refused_instances`]).
    pub(crate) fn instances(d: &Arc<Document>, roots: &[NodeId]) -> Self {
        Self { doc: d.clone(), roots: roots.iter().copied().collect(), objects: refused_instances(d, roots) }
    }

    /// [`Self::instances`] for the ones in Repeats that expand, whose sampled copies become art. Of a
    /// kind that the Repeat holds already, only those that become art count: the copies of the others
    /// stay instances, beside copies of that kind.
    pub(crate) fn instances_in_repeats(d: &Arc<Document>, roots: &[NodeId]) -> Self {
        let mut found = Self::instances(d, roots);
        let mut held: HashMap<NodeId, BTreeSet<Refusal>> = HashMap::new();
        found.objects.retain(|(id, refusal)| {
            let around = d.ancestry(*id).unwrap_or_default();
            let expanding = around.iter().skip_while(|a| !found.roots.contains(a)).filter_map(|a| d.node(*a));
            let mut repeats = expanding.filter(|n| vectorcraft_doc::pattern::is_repeat(n)).peekable();
            let Some(outermost) = repeats.peek().map(|n| n.id) else { return false };
            let recolored = repeats.any(|n| matches!(&n.kind, NodeKind::Repeat(spec) if spec.samples_colors()));
            let baked = !super::brushsym::InstanceClip::of(d, *id).adds_nothing
                && d.node(*id).is_some_and(|n| super::brushsym::sampling_makes_art(n, recolored));
            baked || !held.entry(outermost).or_insert_with(|| refused_under(d, &[outermost]).into_values().collect()).contains(refusal)
        });
        found
    }

    /// The refusals whose art is still in the group in `d`, a later state of the document: in the
    /// object that brought it, or in the outermost Blend, Repeat or Intertwine group in the group
    /// around it that expands, which holds the copies made of it. When that is gone, in the nearest
    /// object around it that is left.
    pub(crate) fn still_refused(&self, d: &Document) -> BTreeSet<Refusal> {
        let mut held: HashMap<NodeId, BTreeSet<Refusal>> = HashMap::new();
        let copied = |n: &Node| is_intertwine(n) || matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Repeat(_));
        let left = |id: NodeId, group: NodeId| {
            let mut around = self.doc.ancestry(id).unwrap_or_default();
            let root = around.iter().position(|a| self.roots.contains(a)).unwrap_or_default();
            let inside = around.iter().position(|a| *a == group).map_or(0, |at| at + 1).max(root);
            if let Some(at) = around.iter().skip(inside).position(|a| self.doc.node(*a).is_some_and(copied)) {
                around.truncate(inside + at + 1);
            }
            around.into_iter().rev().find(|a| d.node(*a).is_some())
        };
        let stays = |(id, refusal): &&(NodeId, Refusal)| {
            left(*id, refusal.0).is_none_or(|a| held.entry(a).or_insert_with(|| refused_under(d, &[a]).into_values().collect()).contains(refusal))
        };
        self.objects.iter().filter(stays).map(|(_, refusal)| *refusal).collect()
    }
}

/// The kinds in the art of symbol `symbol` that an Intertwine group can't take, those in the art of
/// the symbols that it places included.
fn refused_in_symbol<'a>(d: &'a Document, symbol: &'a str) -> BTreeSet<&'static str> {
    let (mut kinds, mut seen, mut next) = (BTreeSet::new(), HashSet::from([symbol]), vec![symbol]);
    while let Some(name) = next.pop() {
        let Some(s) = d.symbols.iter().find(|s| s.name == name) else { continue };
        s.art.walk(&mut |c| {
            kinds.extend(refused_kind(c));
            if let NodeKind::SymbolInstance { symbol, .. } = &c.kind
                && seen.insert(symbol)
            {
                next.push(symbol);
            }
        });
    }
    kinds
}

/// The symbol instances under `roots` in an Intertwine group whose art holds objects that the group
/// can't take ([`refused_in_symbol`]): each instance with each of those refusals. A step that bakes
/// one brings them in.
fn refused_instances(d: &Document, roots: &[NodeId]) -> Vec<(NodeId, Refusal)> {
    fn collect<'a>(n: &'a Node, group: Option<NodeId>, found: &mut Vec<(NodeId, NodeId, &'a str)>) {
        if let (Some(group), NodeKind::SymbolInstance { symbol, .. }) = (group, &n.kind) {
            found.push((n.id, group, symbol));
        }
        let group = group.or_else(|| is_intertwine(n).then_some(n.id));
        for c in n.children().into_iter().flatten() {
            collect(c, group, found);
        }
    }
    let mut instances = vec![];
    for n in roots.iter().filter_map(|id| d.node(*id)) {
        collect(n, holder(d, n.id), &mut instances);
    }
    let mut kinds: HashMap<&str, BTreeSet<&'static str>> = HashMap::new();
    let mut out = vec![];
    for (id, group, symbol) in instances {
        let kinds = kinds.entry(symbol).or_insert_with(|| refused_in_symbol(d, symbol));
        out.extend(kinds.iter().map(|kind| (id, (group, *kind))));
    }
    out
}

/// An error of command `cmd` when an Intertwine group holds an object in `roots` that it can't take
/// and that the command brought in. Objects in `before` ([`refused_under`] before the command) stay,
/// and so do new objects of a kind that their group had before, which are copies of those, unless
/// that kind is in `brought` ([`refused_since`], [`Arrivals::still_refused`]): a copy doesn't tell which
/// object it was made from.
pub(crate) fn check_refused_under(
    d: &Document,
    roots: &[NodeId],
    before: &BTreeMap<NodeId, Refusal>,
    brought: &BTreeSet<Refusal>,
    cmd: &str,
) -> Result<()> {
    let had: BTreeSet<Refusal> = before.values().copied().collect();
    let mut now = refused_under(d, roots).into_iter();
    match now.find(|(id, refusal)| before.get(id) != Some(refusal) && (brought.contains(refusal) || !had.contains(refusal))) {
        Some((_, (_, what))) => Err(bad(cmd, format!("{what} can't be intertwined"))),
        None => Ok(()),
    }
}

/// An error of command `cmd` when it would bring an object among `ids` that can't be intertwined into
/// the Intertwine group around the last of them, the innermost when they are nested, where a command
/// that puts `ids` in one group puts it ([`Document::wrap`]). Objects already in that Intertwine group
/// stay as they were. The command checks before it moves them: Make Blend takes the keys out of a blend
/// among them, whose id is then gone.
pub(crate) fn check_joining(d: &Document, ids: &[NodeId], cmd: &str) -> Result<()> {
    let around = |id: NodeId| d.parent_of(id).and_then(|p| d.ancestry(p)).unwrap_or_default();
    let last = ids.last().map(|id| around(*id)).unwrap_or_default();
    let Some(group) = last.into_iter().rev().find(|a| d.node(*a).is_some_and(is_intertwine)) else { return Ok(()) };
    let mut joining = ids.iter().filter(|id| !around(**id).contains(&group));
    match joining.find_map(|id| d.node(*id).and_then(refused_member)) {
        Some(what) => Err(bad(cmd, format!("{what} can't be intertwined"))),
        None => Ok(()),
    }
}

/// [`refused_in`] for objects that command `cmd` has put in place: an error when one of `ids` is in an
/// Intertwine group that can't hold it. An object outside the layer tree is looked up in the
/// opacity-mask art and the art of the symbols, graph designs, patterns and brushes that `d` stores.
/// The edit that placed the objects fails with the error, which leaves the document as it was.
pub(crate) fn check_placed(d: &Document, ids: &[NodeId], cmd: &str) -> Result<()> {
    let refusal = |what: &str| bad(cmd, format!("{what} can't be intertwined"));
    let paths = d.index_paths(ids.iter().copied());
    // Whether each parent is or is in an Intertwine group: many of `ids` share one.
    let mut held: HashMap<&[usize], bool> = HashMap::new();
    for path in ids.iter().filter_map(|id| paths.get(id)) {
        let Some((_, up)) = path.split_last() else { continue };
        if *held.entry(up).or_insert_with(|| d.node_at(up).is_some_and(|p| in_intertwine(d, p.id)))
            && let Some(what) = d.node_at(path).and_then(refused_member)
        {
            return Err(refusal(what));
        }
    }
    let stored: HashSet<NodeId> = ids.iter().copied().filter(|id| !paths.contains_key(id)).collect();
    if stored.is_empty() {
        return Ok(());
    }
    let mut why = None;
    d.visit_stored(|n, _| why = why.or_else(|| refused_of(n, &stored)));
    why.map_or(Ok(()), |what| Err(refusal(what)))
}

/// [`check_placed`] for art that `d` doesn't hold as objects, such as a stored brush's: an error when
/// one of `ids` is in an Intertwine group of `art`, opacity masks included, that can't hold it.
pub(crate) fn check_placed_in(art: &Node, ids: &[NodeId], cmd: &str) -> Result<()> {
    let ids: HashSet<NodeId> = ids.iter().copied().collect();
    let mut why = None;
    vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| why = why.or_else(|| refused_of(n, &ids)));
    why.map_or(Ok(()), |what| Err(bad(cmd, format!("{what} can't be intertwined"))))
}

/// Why `n`, if it is an Intertwine group, can't hold one of `ids` that is in it.
fn refused_of(n: &Node, ids: &HashSet<NodeId>) -> Option<&'static str> {
    let mut why = None;
    for member in n.children().into_iter().flatten().filter(|_| is_intertwine(n)) {
        member.walk(&mut |c| {
            if why.is_none() && ids.contains(&c.id) {
                why = refused_member(c);
            }
        });
    }
    why
}

/// The Intertwine groups that `ids` are members of, each once.
pub(crate) fn groups_of(d: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    let mut seen = std::collections::HashSet::new();
    ids.iter().filter_map(|i| d.parent_of(*i)).filter(|g| d.node(*g).is_some_and(is_intertwine) && seen.insert(*g)).collect()
}

/// `n` without the areas it is drawn over other members in.
fn without_areas(n: &mut Node) {
    if n.extras().intertwine.is_some() || !n.extras().intertwine_tiers.is_empty() {
        let mut e = n.extras_mut();
        e.intertwine = None;
        e.intertwine_tiers = Vec::new();
    }
}

/// Whether Intertwine group `g` has nothing of its own that changes how its members are drawn:
/// it is visible and unlocked, with full opacity, normal blending, no appearance and no extras
/// (an opacity mask among them) but text wrap options ([`gives_way`]).
fn bare(g: &Node) -> bool {
    let plain = Node::new(g.id, NodeKind::Intertwine { children: vec![] });
    let mut extras = g.extras().clone();
    extras.wrap = None;
    (g.visible, g.locked, g.opacity, g.blend, g.isolate, g.knockout, g.knockout_shape)
        == (plain.visible, plain.locked, plain.opacity, plain.blend, plain.isolate, plain.knockout, plain.knockout_shape)
        && g.appearance == plain.appearance
        && extras == *plain.extras()
}

/// Whether the one member of Intertwine group `g` can go in its place with nothing lost: the group is
/// [`bare`], and the member takes the text wrap options it has. A hidden member takes none, and neither
/// does one whose outline is too large for them ([`Node::text_wrap_to_give`]).
fn gives_way(g: &Node) -> bool {
    let member = g.children().and_then(|c| c.first());
    bare(g) && (g.extras().wrap.is_none() || member.is_some_and(|m| m.visible && g.text_wrap_to_give([m.as_ref()]).is_some()))
}

/// An object that a command puts in another place, as [`settle_members`] takes it.
#[derive(Clone, Copy)]
pub(crate) struct Placed {
    id: NodeId,
    /// The container it came from, `None` for a copy.
    from: Option<NodeId>,
    /// The text wrap options it takes along ([`super::textwrap::wrap_to_take_along`]).
    wrap: Option<TextWrap>,
    /// Whether it leaves a live object or compound path ([`super::textwrap::leaves_live_object`]).
    freed: bool,
}

impl Placed {
    /// The objects `ids` before they move into container `to`. What they leave is measured here, while
    /// the objects still count in it, and once for all of them.
    pub(crate) fn leaving(d: &Document, ids: &[NodeId], to: Option<NodeId>) -> Vec<Self> {
        let mut outlines = HashMap::new();
        let mut leaving = super::textwrap::Leaving::new(d, to);
        ids.iter()
            .map(|&id| {
                let Some((from, freed)) = leaving.from(id) else { return Self { id, from: None, wrap: None, freed: false } };
                let wrap = if freed { super::textwrap::wrap_to_take_along_among(d, id, from, to, &mut outlines) } else { None };
                Self { id, from: Some(from), wrap, freed }
            })
            .collect()
    }

    /// A copy, which has the text wrap options it takes along already. `freed`: the original stays in
    /// a live object or compound path that the copy is not in.
    pub(crate) fn copy(id: NodeId, freed: bool) -> Self {
        Self { id, from: None, wrap: None, freed }
    }

    /// Whether fitting the wraps from [`settle_members`] needs the document before the edit.
    pub(crate) fn needs_before(placed: &[Self], left: &[NodeId]) -> bool {
        !left.is_empty() || placed.iter().any(|p| p.freed)
    }
}

/// Groups and members whose text wraps may need to be fitted after moving objects.
#[must_use]
pub(crate) struct SettledWraps {
    /// The Intertwine groups that are now plain groups of one member, and whether that member replaces
    /// the group once its wrap is gone ([`bare`]).
    kept: Vec<(NodeId, bool)>,
    /// The last members, the objects that left a live object or compound path, and the released clipping
    /// paths.
    freed: Vec<NodeId>,
}

impl SettledWraps {
    /// These and the clipping paths `released`, which clipped to where their members overlap.
    pub(crate) fn with(mut self, released: Vec<NodeId>) -> Self {
        self.freed.extend(released);
        self
    }

    /// Fit the wraps once the edit has rebuilt any affected Live Paint groups.
    pub(crate) fn fit(self, before: Option<&Document>, d: &mut Document) -> Result<()> {
        let Some(before) = before else { return Ok(()) };
        let mut roots = Vec::new();
        for (g, bare) in self.kept {
            if d.node(g).is_some_and(Node::holds_text_wrap) {
                roots.push((g, bare));
            }
            // A group around it counts the outline of its member.
            roots.extend(outermost_wrap_with(d, g).filter(|around| *around != g).map(|around| (around, false)));
        }
        roots.extend(freed_roots(d, self.freed));
        if roots.is_empty() { Ok(()) } else { fit_plain_wraps(before, d, &roots, super::textwrap::fit_limit()) }
    }
}

/// After objects moved in the Layers panel: each of `placed` (the objects now in place) that is not in
/// the container it came from loses the areas it was drawn over other members in, so it joins an
/// Intertwine group at no tier and leaves one as ordinary art. One that left a live object or compound
/// path has its text wrap options ([`Placed::leaving`]), and a path that left a compound path for a
/// layer or a group has its look ([`super::object::take_compound_look`]). Then each of `left` (the
/// Intertwine groups objects came from) that has fewer than two members is taken apart: its one member
/// goes in its place without areas and with the group's text wrap options, and an empty one is removed.
/// A group with one member and something of its own, or text wrap options that the member does not take
/// ([`gives_way`]), becomes a plain group of that member instead, keeping its id and all it has but its
/// visible Pathfinder effects, which only combine the faces that a 3D effect builds from an Intertwine
/// group. The other members keep their areas. Returns the groups and members to fit once the edit has
/// rebuilt any affected Live Paint groups ([`SettledWraps::fit`]). Returns an error before settling anything if the opacity masks for the
/// paths that left compound paths would hold too many objects.
pub(crate) fn settle_members(d: &mut Document, placed: &[Placed], left: &[NodeId]) -> Result<SettledWraps> {
    let taken_out = placed.iter().filter_map(|p| p.from.filter(|_| !super::object::in_compound(d, p.id)));
    super::object::check_mask_copies(d, taken_out)?;
    for Placed { id, from, wrap, .. } in placed {
        if d.node(*id).is_some_and(|n| n.extras().intertwine.is_some() || !n.extras().intertwine_tiers.is_empty())
            && from.is_none_or(|f| d.parent_of(*id) != Some(f))
        {
            without_areas(d.node_mut(*id).ok_or(EngineError::NoNode(*id))?);
        }
        if wrap.is_some() {
            d.node_mut(*id).ok_or(EngineError::NoNode(*id))?.extras_mut().wrap = *wrap;
        }
        if let Some(from) = *from {
            super::object::take_compound_look(d, *id, from);
        }
    }
    let lone: Vec<NodeId> =
        left.iter().copied().filter(|g| d.node(*g).is_some_and(|n| is_intertwine(n) && n.children().is_none_or(|c| c.len() < 2))).collect();
    let (kept, lone): (Vec<NodeId>, Vec<NodeId>) =
        lone.into_iter().partition(|g| d.node(*g).is_some_and(|n| n.children().is_some_and(|c| c.len() == 1) && !gives_way(n)));
    let mut plain = Vec::with_capacity(kept.len());
    for g in kept {
        let enclosing = super::live::in_knockout_group(d, g);
        let n = d.node_mut(g).ok_or(EngineError::NoNode(g))?;
        plain.push((g, bare(n)));
        n.knockout = vectorcraft_doc::live::group_knockout(n, enclosing);
        make_plain(n);
        if n.extras().object_pieces {
            let mut plain = n.clone();
            vectorcraft_render::effects::settle_object_pieces(d, &mut plain, super::flatten::in_clipping_path(d, g));
            *d.node_mut(g).ok_or(EngineError::NoNode(g))? = plain;
        }
    }
    let last_members: Vec<NodeId> = lone.iter().filter_map(|g| d.node(*g)?.children()?.first().map(|c| c.id)).collect();
    replace_groups(d, &lone)?;
    let freed = last_members.into_iter().chain(placed.iter().filter(|p| p.freed).map(|p| p.id)).collect();
    Ok(SettledWraps { kept: plain, freed })
}

/// The roots that [`fit_plain_wraps`] takes for the objects `ids`: each object that has text wrap
/// options or holds some, or the outermost group with options around it, whose outline it is part of.
fn freed_roots(d: &Document, ids: impl IntoIterator<Item = NodeId>) -> Vec<(NodeId, bool)> {
    let mut seen = HashSet::new();
    ids.into_iter()
        .filter_map(|id| outermost_wrap_with(d, id).or_else(|| d.node(id).is_some_and(Node::holds_text_wrap).then_some(id)))
        .filter(|root| seen.insert(*root))
        .map(|root| (root, false))
        .collect()
}

/// The outermost object with text wrap options whose outline counts that of object `id`: it or a group or
/// compound path around it. The shown paths in a Live Paint group's hidden sources group give it
/// faces and edges. Other hidden objects count for none around them, and what a clip group clips
/// does not count for the group.
fn outermost_wrap_with(d: &Document, id: NodeId) -> Option<NodeId> {
    let mut outermost = None;
    let mut inside: Option<&Node> = None;
    for n in d.ancestry(id)?.into_iter().rev().filter_map(|at| d.node(at)) {
        let counted = inside.is_none_or(|c| {
            c.visible
                && match &n.kind {
                    NodeKind::Group { clip, .. } => !clip || n.clips_by(c),
                    NodeKind::Compound { .. } => true,
                    _ => false,
                }
                || is_live_paint(n) && sources(n).is_some_and(|src| src.id == c.id)
        });
        if !counted || n.is_layer() {
            break;
        }
        if n.extras().wrap.is_some() {
            outermost = Some(n.id);
        }
        inside = Some(n);
    }
    outermost
}

/// Take text wrap options off the objects `ids`, the largest first, as far as the edit from `before` to
/// `d` needs it to fit the work limit ([`fit_plain_wraps`]). The type below did not wrap around the
/// outlines that they have after the edit: it took them out of live objects or compound paths, released
/// a clipping mask that they were or were in, or made them, as a Live Paint group or of brushed paths or
/// gradient meshes.
pub(crate) fn fit_freed_wraps(before: &Document, d: &mut Document, ids: impl IntoIterator<Item = NodeId>) -> Result<()> {
    fit_freed_wraps_within(before, d, ids, super::textwrap::fit_limit())
}

/// [`fit_freed_wraps`] with room for `limit` work.
pub(super) fn fit_freed_wraps_within(before: &Document, d: &mut Document, ids: impl IntoIterator<Item = NodeId>, limit: usize) -> Result<()> {
    let roots = freed_roots(d, ids);
    if roots.is_empty() { Ok(()) } else { fit_plain_wraps(before, d, &roots, limit) }
}

/// `join` puts the objects `ids` in one group or compound path, which it returns, where the last of them
/// is. Those that leave a live object or compound path for it are then fitted to the work limit
/// ([`fit_freed_wraps`]), and the joined object is when one of them, such as a group, is gone.
pub(crate) fn joining_with_wraps_fitted(d: &mut Document, ids: &[NodeId], join: impl FnOnce(&mut Document) -> Result<NodeId>) -> Result<NodeId> {
    let to = ids.last().and_then(|id| d.parent_of(*id));
    let mut leaving = super::textwrap::Leaving::new(d, to);
    let freed: Vec<NodeId> = ids.iter().copied().filter(|id| leaving.live_from(*id).is_some()).collect();
    let before = (!freed.is_empty()).then(|| d.clone());
    let joined = join(d)?;
    if let Some(before) = &before {
        let roots: Vec<NodeId> = freed.into_iter().map(|id| if d.node(id).is_some() { id } else { joined }).collect();
        fit_freed_wraps(before, d, roots)?;
    }
    Ok(joined)
}

/// [`super::textwrap_results::fit_made_wraps`] for the live objects of `before` in and under `roots` that
/// the edit made plain groups of their art, each with the id it had.
pub(crate) fn fit_expanded_wraps(before: &Document, d: &mut Document, roots: &[NodeId]) -> Result<()> {
    use super::textwrap::stands_in_for_children;

    let mut expanded = vec![];
    for root in roots.iter().filter_map(|id| before.node(*id)) {
        root.walk(&mut |n| {
            if stands_in_for_children(n) && d.node(n.id).is_some_and(|n| !stands_in_for_children(n)) {
                expanded.push(n.id);
            }
        });
    }
    super::textwrap_results::fit_made_wraps(before, d, expanded)
}

/// Put the member of each of `groups`, which have one or none, in the group's place without areas and
/// with the group's text wrap options when it takes them. An empty group is removed.
fn replace_groups(d: &mut Document, groups: &[NodeId]) -> Result<()> {
    let mut apart = Beside::replacing(d, groups);
    for g in groups {
        let Some(n) = d.node(*g) else { continue };
        let mut members: Vec<Node> = n
            .children()
            .into_iter()
            .flatten()
            .map(|c| {
                let mut c = (**c).clone();
                without_areas(&mut c);
                c
            })
            .collect();
        n.give_text_wrap(&mut members);
        apart.put(d, *g, members)?;
    }
    apart.finish(d)
}

/// Turn Intertwine group `n` into a plain group with no member areas, for the caller to settle where it
/// is marked: its visible Pathfinder effects stay only with a 3D effect ([`Node::take_effects_as_group`]).
fn make_plain(n: &mut Node) {
    let woven = n.clone();
    if let NodeKind::Intertwine { children } = &woven.kind {
        let children = children
            .iter()
            .map(|c| {
                let mut c = (**c).clone();
                without_areas(&mut c);
                Arc::new(c)
            })
            .collect();
        n.kind = NodeKind::Group { children, clip: false };
        n.take_effects_as_group(&woven);
    }
}

/// Text wrap options that [`fit_plain_wraps`] can take off.
#[derive(Clone, Copy)]
struct PlainWrap {
    /// The size of the object's outline.
    units: usize,
    id: NodeId,
    /// Whether the object is a group that its one member replaces.
    bare: bool,
    /// The index of the root that the object is, or is in ([`find_plain_wraps`]).
    root: usize,
}

/// Drops wraps from `roots` and released clips together in the order of [`plain_wrap_order`] until the
/// refresh fits in `limit`. Each root is marked true when its member replaces it. Keeps wraps with area
/// type below them before the edit when their kind and options match and their outline does not grow.
/// Keeps the original wraps if the refresh still exceeds the budget after all candidates are gone.
fn fit_plain_wraps(before: &Document, d: &mut Document, roots: &[(NodeId, bool)], limit: usize) -> Result<()> {
    use super::textwrap::WrapRefreshBudget;

    // The copy accounts for clips that stop clipping and can then lose their wraps too.
    let mut settled = d.clone();
    super::refresh_clips(before, &mut settled)?;
    let released = super::released_clips(before, &settled);
    if released.is_empty() && WrapRefreshBudget::fits_within(before, d, limit) {
        return Ok(());
    }
    // The edit rebuilds Shaper Groups that lose shapes, or removes them when empty, before type layout.
    let rebuilt = super::shaper::refresh(before, &mut settled)?;
    let released = if rebuilt { super::released_clips(before, &settled) } else { released };
    if (rebuilt || !released.is_empty()) && WrapRefreshBudget::fits_within(before, &settled, limit) {
        return Ok(());
    }
    let mut roots = roots.to_vec();
    let mut seen: HashSet<NodeId> = roots.iter().map(|&(id, _)| id).collect();
    roots.extend(freed_roots(&settled, released).into_iter().filter(|&(id, _)| seen.insert(id)));
    let mut order = plain_wrap_order(before, &settled, &roots)?;
    order.retain(|w| d.node(w.id).is_some());
    if order.is_empty() {
        return Ok(());
    }
    let fits_without = |count: usize| -> Result<bool> {
        let mut trial = settled.clone();
        drop_plain_wraps(&mut trial, &order[..count])?;
        Ok(WrapRefreshBudget::fits_within(before, &trial, limit))
    };
    let Some(count) = first_fitting(order.len(), fits_without)? else { return Ok(()) };
    drop_plain_wraps(d, &order[..count])?;
    super::textwrap_results::note_dropped(true);
    Ok(())
}

/// How many prefixes [`first_fitting`] tries one after the other.
const PREFIXES_IN_ORDER: usize = 32;

/// The length of a short prefix of a list of `len` that `fits`, or `None` when none was found. A longer prefix can
/// fit worse than a shorter one. This tries the first [`PREFIXES_IN_ORDER`] in order, doubles the length until one
/// fits, halves the interval below that one until it is that short, and tries what is left of it in order. When the
/// whole list does not fit either, it tries as many again in order after the first ones. So the number of trials
/// grows with the logarithm of `len`.
fn first_fitting(len: usize, mut fits: impl FnMut(usize) -> Result<bool>) -> Result<Option<usize>> {
    let tried = len.min(PREFIXES_IN_ORDER);
    for count in 1..=tried {
        if fits(count)? {
            return Ok(Some(count));
        }
    }
    if tried == len {
        return Ok(None);
    }
    let (mut low, mut high) = (tried + 1, len.min(2 * tried));
    while !fits(high)? {
        if high == len {
            for count in tried + 1..len.min(tried + 1 + PREFIXES_IN_ORDER) {
                if fits(count)? {
                    return Ok(Some(count));
                }
            }
            return Ok(None);
        }
        low = high + 1;
        high = high.saturating_mul(2).min(len);
    }
    while high - low > PREFIXES_IN_ORDER {
        let mid = low.midpoint(high);
        if fits(mid)? {
            high = mid;
        } else {
            low = mid + 1;
        }
    }
    for count in low..high {
        if fits(count)? {
            return Ok(Some(count));
        }
    }
    Ok(Some(high))
}

/// Orders candidate wraps by outline size, largest first. A wrap exposed by dropping another
/// joins the order after the wrap that exposes it. Each wrap appears once.
fn plain_wrap_order(before: &Document, d: &Document, roots: &[(NodeId, bool)]) -> Result<Vec<PlainWrap>> {
    use std::cmp::Reverse;

    use vectorcraft_doc::text::wrap_ids_with_area_type_below;

    let mut staged = d.clone();
    let bare: HashSet<NodeId> = roots.iter().filter_map(|&(id, bare)| bare.then_some(id)).collect();
    let wrapped_before = wrap_ids_with_area_type_below(before).collect();
    let mut found = find_plain_wraps(d, roots.iter().map(|&(id, _)| id), &bare, before, &wrapped_before);
    let mut found_ids: HashSet<_> = found.iter().map(|wrap| wrap.id).collect();
    let shown = found.len();
    // The indexes of the wraps that dropping each one exposes.
    let mut exposes: Vec<Vec<usize>> = vec![vec![]; shown];
    let mut from = 0;
    while from < found.len() {
        let round = &found[from..];
        let inside: Vec<NodeId> = round
            .iter()
            .map(|w| {
                let member = staged.node(w.id).filter(|_| w.bare).and_then(|n| Some(n.children()?.first()?.id));
                member.unwrap_or(w.id)
            })
            .collect();
        drop_plain_wraps(&mut staged, round)?;
        let next = found.len();
        for wrap in find_plain_wraps(&staged, inside, &bare, before, &wrapped_before) {
            if found_ids.insert(wrap.id) {
                exposes[from + wrap.root].push(found.len());
                exposes.push(vec![]);
                found.push(wrap);
            }
        }
        from = next;
    }
    let ranked = |i: usize| (found[i].units, Reverse(i));
    let mut ready: BinaryHeap<_> = (0..shown).map(ranked).collect();
    let mut order = Vec::with_capacity(found.len());
    while let Some((_, Reverse(i))) = ready.pop() {
        order.push(found[i]);
        ready.extend(exposes[i].iter().map(|&inner| ranked(inner)));
    }
    Ok(order)
}

/// Finds wraps with area type below them at or inside each root. Marks groups in `bare_groups`
/// for replacement by their single member when dropped. Skips wraps that already affect area
/// type and keep their kind and options without growing. Includes wraps whose clipping changes
/// to expose more of their members. Includes wraps that lose a wrapped ancestor.
fn find_plain_wraps(
    d: &Document,
    roots: impl IntoIterator<Item = NodeId>,
    bare_groups: &HashSet<NodeId>,
    before: &Document,
    wrapped_before: &HashSet<NodeId>,
) -> Vec<PlainWrap> {
    use vectorcraft_doc::text::{overlap_masks_in, wrap_ids_with_area_type_below, wrap_outline_units};

    let with_text_below: HashSet<_> = wrap_ids_with_area_type_below(d).collect();
    let mut seen = HashSet::new();
    let mut found = vec![];
    for (root, id) in roots.into_iter().enumerate() {
        let Some(n) = d.node(id) else { continue };
        n.walk(&mut |c| {
            if with_text_below.contains(&c.id) && seen.insert(c.id) {
                let old = wrapped_before.get(&c.id).and_then(|&id| before.node(id)).filter(|old| {
                    std::mem::discriminant(&old.kind) == std::mem::discriminant(&c.kind)
                        && old.extras().wrap == c.extras().wrap
                        && (!old.clips() || c.clips())
                        && overlap_masks_in(before, old) <= overlap_masks_in(d, c)
                        && wrapped_ancestor_count(d, c.id) >= wrapped_ancestor_count(before, c.id)
                });
                let units = wrap_outline_units(c);
                let unchanged = old.is_some_and(|old| wrap_outline_units(old) >= units);
                if units > 0 && !unchanged {
                    found.push(PlainWrap { units, id: c.id, bare: bare_groups.contains(&c.id), root });
                }
            }
        });
    }
    found
}

fn wrapped_ancestor_count(d: &Document, id: NodeId) -> usize {
    d.ancestry(id).into_iter().flatten().filter(|&ancestor| ancestor != id && d.node(ancestor).is_some_and(|n| n.extras().wrap.is_some())).count()
}

/// Take the objects' own text wrap options off. The member of a `bare` group goes in its place.
fn drop_plain_wraps(d: &mut Document, wraps: &[PlainWrap]) -> Result<()> {
    let mut replace = Vec::new();
    for w in wraps {
        let n = d.node_mut(w.id).ok_or(EngineError::NoNode(w.id))?;
        n.extras_mut().wrap = None;
        if w.bare {
            replace.push(w.id);
        }
    }
    replace_groups(d, &replace)
}

// ---------- Expand ----------

/// The children of an object before an edit, by id.
struct Earlier<'a> {
    nodes: &'a [Arc<Node>],
    by_id: std::cell::OnceCell<HashMap<NodeId, &'a Arc<Node>>>,
}

impl<'a> Earlier<'a> {
    fn new(nodes: &'a [Arc<Node>]) -> Self {
        Self { nodes, by_id: std::cell::OnceCell::new() }
    }

    /// Child `id`, looked for at index `i` first.
    fn get(&self, i: usize, id: NodeId) -> Option<&'a Arc<Node>> {
        self.nodes
            .get(i)
            .filter(|old| old.id == id)
            .or_else(|| self.by_id.get_or_init(|| self.nodes.iter().map(|old| (old.id, old)).collect()).get(&id).copied())
    }
}

/// The member among `children` that each marked copy there, shown or hidden, is drawn from: the id of the
/// copy and that of the member ([`vectorcraft_doc::intertwine::raised_runs`]). `nested` are the marked
/// copies to look up as well that are in an object among `children`. `None` past the limit on comparisons
/// that `compared` counts.
fn copied_members<'a>(
    children: &[Arc<Node>],
    nested: impl Iterator<Item = &'a Arc<Node>>,
    compared: &Cell<usize>,
) -> Option<HashMap<NodeId, NodeId>> {
    let mut shown = std::borrow::Cow::Borrowed(children);
    for copy in nested {
        shown.to_mut().push(copy.clone());
    }
    if shown.iter().any(|c| c.extras().raised_copy && !c.visible) {
        for c in shown.to_mut().iter_mut().filter(|c| c.extras().raised_copy && !c.visible) {
            Arc::make_mut(c).visible = true;
        }
    }
    let runs = vectorcraft_doc::intertwine::raised_runs(&shown, compared);
    if compared.get() == usize::MAX {
        return None;
    }
    let copies = runs.iter().flat_map(|run| &run.copies);
    Some(copies.filter_map(|&(copy, member)| Some((shown.get(copy)?.id, shown.get(member)?.id))).collect())
}

/// The visible geometry effects of `n` itself.
fn geometry_effects(n: &Node) -> impl Iterator<Item = &vectorcraft_doc::Effect> {
    n.appearance.effects.iter().filter(|e| e.visible && vectorcraft_render::effects::is_geometry(&e.id))
}

/// Do `a` and `b`, an object before and after an edit, hold as many objects, with the same visible
/// geometry effects on them and in them? The objects are paired by id. Those without one in the other
/// object are paired in their order.
fn reshaped_alike(a: &Node, b: &Node) -> bool {
    let (inner, others) = (a.children().map_or(&[] as &[_], |c| c.as_slice()), b.children().map_or(&[] as &[_], |c| c.as_slice()));
    if !geometry_effects(a).eq(geometry_effects(b)) || inner.len() != others.len() {
        return false;
    }
    let (was, now) = (Earlier::new(inner), Earlier::new(others));
    let mut replaced = inner.iter().enumerate().filter(|(i, c)| now.get(*i, c.id).is_none()).map(|(_, c)| c);
    others.iter().enumerate().all(|(i, b)| was.get(i, b.id).or_else(|| replaced.next()).is_some_and(|a| Arc::ptr_eq(a, b) || reshaped_alike(a, b)))
}

/// The children of `n`, with its clipping path below the others: its place among them does not change
/// what `n` draws.
fn clip_first(n: &Node) -> Vec<&Arc<Node>> {
    let mut children: Vec<&Arc<Node>> = n.children().into_iter().flatten().collect();
    if let Some(below) = n.clipping_path_index().and_then(|clip| children.get_mut(..=clip)) {
        below.rotate_right(1);
    }
    children
}

/// Are `a` and `b` the same but for names, locks and the places of clipping paths?
fn same_art(a: &Arc<Node>, b: &Arc<Node>) -> bool {
    fn plain(n: &Node) -> Node {
        let children: Vec<Arc<Node>> = clip_first(n).into_iter().map(|c| Arc::new(plain(c))).collect();
        let mut n = Node { name: None, locked: false, ..n.clone() };
        if let Some(c) = n.children_mut() {
            *c = children;
        }
        n
    }
    Arc::ptr_eq(a, b) || plain(a) == plain(b)
}

/// Do clip groups `a` and `b` hold the same objects ([`same_art`])?
fn holds_the_same(a: &Node, b: &Node) -> bool {
    let (a, b) = (clip_first(a), clip_first(b));
    a.len() == b.len() && a.into_iter().zip(b).all(|(a, b)| same_art(a, b))
}

/// Do clip groups `a` and `b` have the same clipping path ([`same_art`])?
fn clips_alike(a: &Node, b: &Node) -> bool {
    match (a.clipping_path(), b.clipping_path()) {
        (Some(a), Some(b)) => same_art(a, b),
        (a, b) => a.is_none() && b.is_none(),
    }
}

/// Does `n` hold a marked copy of a raised member at any depth, or is it one?
fn holds_copies(n: &Node) -> bool {
    n.extras().raised_copy || n.children().into_iter().flatten().any(|c| holds_copies(c))
}

/// Is `n` a marked copy of a raised member, or a group of nothing else?
fn only_copies(n: &Node) -> bool {
    n.extras().raised_copy || n.children().is_some_and(|ch| !ch.is_empty() && ch.iter().all(|c| only_copies(c)))
}

/// How many objects there are beside a marked copy, and how many of them an edit changed or added.
/// Groups of marked copies are not counted, like the copies themselves.
#[derive(Clone, Copy, Default)]
struct Tally {
    objects: usize,
    /// Those that the edit changed, with the added ones.
    changed: usize,
    added: usize,
}

/// The objects beside the marked copies among the children of an object, after an edit of it.
struct Neighbors {
    all: Tally,
    /// The objects that the edit left as they were.
    unchanged: HashSet<NodeId>,
    /// The children before the edit that are not among them now, copies included.
    gone: HashSet<NodeId>,
}

impl Neighbors {
    fn of(earlier: &Earlier, now: &[Arc<Node>]) -> Self {
        let kept: HashSet<NodeId> = now.iter().map(|c| c.id).collect();
        let gone = earlier.nodes.iter().map(|c| c.id).filter(|id| !kept.contains(id)).collect();
        let (mut all, mut unchanged) = (Tally::default(), HashSet::new());
        for (i, c) in now.iter().enumerate().filter(|(_, c)| !only_copies(c)) {
            let one = tally(earlier.get(i, c.id), c);
            all = Tally { objects: all.objects + one.objects, changed: all.changed + one.changed, added: all.added + one.added };
            if one.changed == 0 {
                unchanged.insert(c.id);
            }
        }
        Self { all, unchanged, gone }
    }

    /// The objects without the one that holds `held`.
    fn beside(&self, held: &HeldCopy) -> Tally {
        let (all, one) = (self.all, held.holder.unwrap_or_default());
        Tally {
            objects: all.objects.saturating_sub(one.objects),
            changed: all.changed.saturating_sub(one.changed),
            added: all.added.saturating_sub(one.added),
        }
    }

    /// Did the edit change or add `held` apart from the member it was drawn from, or take that member
    /// away? `member` is its member here before the edit, and `matched` says whether it draws like one of
    /// the objects here now.
    fn sets_apart(&self, held: &HeldCopy, member: Option<&NodeId>, matched: bool) -> bool {
        let beside = self.beside(held);
        let direct = held.holder.is_none();
        let Some(was) = held.was else {
            // Added by itself: a duplicate, or one moved here from another object.
            return !matched && !held.accompanied && beside.added == 0 && self.gone.is_empty() && (direct || beside.objects > 0);
        };
        if member.is_some_and(|m| self.gone.contains(m)) {
            // Its member was deleted or moved to another object, and nothing took its place.
            return !matched && beside.added == 0;
        }
        let alone = match member {
            Some(m) => self.unchanged.contains(m),
            // Without a member before the edit, all the objects beside it tell whether it changed alone.
            None => !held.accompanied && beside.changed == 0 && beside.objects > 0,
        };
        // A copy matches its member by its art alone, so its clipping path is compared in any case.
        let edited =
            || held.reshaped || !reshaped_alike(was, held.copy) || !clips_alike(was, held.copy) || (!matched && !holds_the_same(was, held.copy));
        alone && edited()
    }
}

/// `c`, which was `old` before an edit, in a [`Tally`].
fn tally(old: Option<&Arc<Node>>, c: &Arc<Node>) -> Tally {
    if only_copies(c) {
        return Tally::default();
    }
    let same = old.is_some_and(|old| Arc::ptr_eq(old, c));
    Tally { objects: 1, changed: usize::from(!same), added: usize::from(old.is_none()) }
}

/// A marked copy among the children of an object, or in one of them without its member beside it there.
struct HeldCopy<'a> {
    copy: &'a Arc<Node>,
    /// The copy before the edit, when it was in the same object.
    was: Option<&'a Arc<Node>>,
    /// The child that it is in. `None` for a copy that is a child itself.
    holder: Option<Tally>,
    /// Are there, or were there before the edit, objects beside it in the child it is in? Then only its
    /// member tells whether the child changed apart from it.
    accompanied: bool,
    /// Did the edit change the geometry effects of an object between it and the children?
    reshaped: bool,
    /// Did the edit change or add it apart from the objects beside it in the child it is in? This counts
    /// when no object around it has its member.
    apart: bool,
}

/// Put into `out` the marked copies of raised members in `n`, `old` before the edit, that the edit
/// changed or added apart from the member they were drawn from, or whose member it took away. A copy that
/// the edit changed together with its member stays one, and so does a new one that comes with other
/// objects, such as those that Expand makes of a live object.
///
/// Returns the copies without a member in `n`, for the object around `n`: the member of a copy in a group
/// can be beside that group. Those that the edit left as they were are only returned when `all` asks for
/// them. Once there is no object around `n` to look in, [`HeldCopy::apart`] decides. Only the objects that
/// the edit changed are visited, unless it took one away beside them or changed the geometry effects
/// around them.
fn copies_apart<'a>(old: Option<&'a Node>, n: &'a Node, all: bool, compared: &Cell<usize>, out: &mut Vec<NodeId>) -> Vec<HeldCopy<'a>> {
    let Some(now) = n.children() else { return vec![] };
    let old = old.filter(|old| old.children().is_some());
    let was: &'a [Arc<Node>] = old.and_then(|old| old.children()).map_or(&[], |ch| ch.as_slice());
    let earlier = Earlier::new(was);
    let neighbors = Neighbors::of(&earlier, now);
    let reshaped = old.is_some_and(|old| !geometry_effects(old).eq(geometry_effects(n)));
    let all = all || reshaped || old.is_none();
    let clip = n.clipping_path_index();
    let mut held = vec![];
    for (i, c) in now.iter().enumerate() {
        let same = earlier.get(i, c.id);
        let marked = c.extras().raised_copy;
        if marked && Some(i) != clip {
            held.push(HeldCopy { copy: c, was: same, holder: None, accompanied: false, reshaped: false, apart: false });
        }
        let all = all || !neighbors.gone.is_empty();
        if all || !same.is_some_and(|same| Arc::ptr_eq(same, c)) {
            let nested = copies_apart(same.map(|same| &**same), c, all, compared, out);
            if marked {
                // The art of a copy goes with that copy.
                out.extend(nested.iter().filter(|h| h.apart).map(|h| h.copy.id));
            } else {
                let holder = Some(tally(same, c));
                held.extend(nested.into_iter().map(|h| HeldCopy { holder, ..h }));
            }
        }
    }
    // The copies that Expand makes of an Intertwine group come with their members.
    if old.is_some_and(is_intertwine) && !is_intertwine(n) {
        held.retain(|h| h.holder.is_some());
    }
    // Without an object that is gone, a copy that the edit left as it was still has its member.
    let kept = |h: &HeldCopy| !h.reshaped && h.was.is_some_and(|was| Arc::ptr_eq(was, h.copy));
    if held.is_empty() || (!all && neighbors.gone.is_empty() && held.iter().all(kept)) {
        return vec![];
    }
    let nested = || held.iter().filter(|h| h.holder.is_some());
    let Some(members_were) = copied_members(was, nested().filter_map(|h| h.was), compared) else { return vec![] };
    let Some(members) = copied_members(now, nested().map(|h| h.copy), compared) else { return vec![] };
    let mut rest = vec![];
    for h in held {
        let (member, matched) = (members_were.get(&h.copy.id), members.contains_key(&h.copy.id));
        let apart = old.is_some() && neighbors.sets_apart(&h, member, matched);
        if member.is_none() && !matched {
            let moved_here = h.was.is_none() && !neighbors.gone.is_empty();
            let accompanied = h.accompanied || moved_here || neighbors.beside(&h).objects > 0;
            rest.push(HeldCopy { accompanied, reshaped: h.reshaped || reshaped, apart: h.apart || apart, ..h });
        } else if apart {
            out.push(h.copy.id);
        }
    }
    rest
}

/// Clear the marks of the copies of raised members that the edit from `before` to `doc` left outside
/// every compound shape and every group or layer with a Pathfinder effect, and of those in such an object
/// that it changed, added or left without their member ([`copies_apart`]): they are clip groups like
/// others. Only what the edit changed is visited. The art of a symbol, a pattern or an opacity mask
/// keeps its marks, also while it is edited, since it can be drawn inside such an object.
pub(crate) fn settle_moved_copies(before: &Document, doc: &mut Arc<Document>) {
    use vectorcraft_render::effects::holds_pathfinder;

    fn outside(before: &[Arc<Node>], after: &[Arc<Node>], editing: Option<NodeId>, compared: &Cell<usize>, out: &mut Vec<NodeId>) {
        for (_, n, old) in vectorcraft_doc::changed_nodes(before, after) {
            if editing == Some(n.id) {
                continue;
            }
            if holds_pathfinder(n) {
                if let Some(old) = old.filter(|old| holds_pathfinder(old) && holds_copies(n)) {
                    let rest = copies_apart(Some(old), n, false, compared, out);
                    out.extend(rest.iter().filter(|h| h.apart).map(|h| h.copy.id));
                }
                continue;
            }
            if n.extras().raised_copy {
                out.push(n.id);
            }
            let old = old.filter(|old| !holds_pathfinder(old)).and_then(|old| old.children());
            outside(old.map_or(&[], |ch| ch.as_slice()), n.children().map_or(&[], |ch| ch.as_slice()), editing, compared, out);
        }
    }

    let mut moved = vec![];
    outside(&before.layers, &doc.layers, super::shaper::editing_layer(doc), &Cell::new(0), &mut moved);
    for id in moved {
        if let Some(n) = Arc::make_mut(doc).node_mut(id) {
            n.extras_mut().raised_copy = false;
        }
    }
}

/// Replace Intertwine group `id` by a plain group of the art it draws
/// ([`vectorcraft_doc::intertwine::expand`]: its objects, then each part drawn over the others as a
/// clip group), keeping everything about the group itself but three things: its visible Pathfinder
/// effects, which would combine its art, unless its 3D effect builds faces for them, a Knockout Group
/// that would make the art knock itself out ([`vectorcraft_doc::live::group_knockout`]), and the fills
/// and strokes of its own, which it does not draw ([`super::expand::drop_unused_paint`]). The
/// generated art gets ids of its own. The objects of the blends that expand in the copies are taken
/// from `left`.
fn expand_group(d: &mut Document, id: NodeId, left: &mut usize) -> Result<()> {
    let Some(g) = d.node(id).cloned() else { return Ok(()) };
    let NodeKind::Intertwine { children } = &g.kind else { return Ok(()) };
    let room = Cell::new(Some(*left));
    let charge = |count: usize| {
        room.set(room.get().and_then(|left| left.checked_sub(count)));
        room.get().is_some()
    };
    let mut art = evaluated_for(d, id, || {
        let art = vectorcraft_doc::intertwine::expand_charging_blends(children, &charge).into_iter().map(Arc::new).collect();
        let mut art = Node { kind: NodeKind::Group { children: art, clip: false }, ..g.clone() };
        // By the group as it was, whose effects are still those of an Intertwine group.
        let mut own = g.clone();
        super::expand::drop_unused_paint(d, &mut own);
        art.appearance = own.appearance;
        // A Pathfinder effect of the group combines faces, not shapes, so the copies of raised members
        // are evaluated without it and get no marks for it.
        art.appearance.effects = g.appearance.effects_on_art();
        art.knockout = vectorcraft_doc::live::group_knockout(&g, super::live::in_knockout_group(d, id));
        Ok(art)
    })?;
    art.take_effects_as_group(&g);
    vectorcraft_render::effects::settle_object_pieces(d, &mut art, super::flatten::in_clipping_path(d, id));
    *left = room.get().ok_or_else(|| EngineError::Other(super::live::TOO_MANY_BLEND_OBJECTS.into()))?;
    super::live::fix_ids(d, &mut art);
    *d.node_mut(id).ok_or(EngineError::NoNode(id))? = art;
    Ok(())
}

/// Object › Expand: every Intertwine group in the subtrees of `roots` but those in `kept` becomes a
/// group of the art it draws ([`expand_group`]), inner ones first so an outer one copies plain art. Returns how
/// many. Copies of groups in `expanded_blends` and the blends that expand in the copies take their
/// object counts from `left`.
/// A live Intertwine is expanded before it can be ungrouped:
/// <https://community.adobe.com/questions-652/expand-ungroup-800281>.
pub(crate) fn expand_intertwines(
    d: &mut Document,
    roots: &[NodeId],
    kept: &HashSet<NodeId>,
    expanded_blends: &HashSet<NodeId>,
    left: &mut usize,
) -> Result<usize> {
    let mut groups = vec![];
    for r in roots {
        if let Some(n) = d.node(*r) {
            if !expanded_blends.is_empty() {
                charge_blend_copies(n, expanded_blends, 1, left)?;
            }
            n.walk(&mut |c| {
                if is_intertwine(c) && !kept.contains(&c.id) {
                    groups.push(c.id);
                }
            });
        }
    }
    groups.reverse();
    d.keep_envelope_sources_each(&groups, |d, g| expand_group(d, g, left))?;
    Ok(groups.len())
}

/// Reserve the additional copies of expanded blend groups before generating Intertwine art.
fn charge_blend_copies(n: &Node, blends: &HashSet<NodeId>, copies: usize, left: &mut usize) -> Result<()> {
    if blends.contains(&n.id) {
        let made = expanded_count(n).saturating_mul(copies).saturating_sub(n.count_with_masks());
        *left = left.checked_sub(made).ok_or_else(|| EngineError::Other(super::live::TOO_MANY_BLEND_OBJECTS.into()))?;
        return Ok(());
    }
    for child in n.children().into_iter().flatten() {
        let count = raised_copies(n, child).saturating_add(1);
        charge_blend_copies(child, blends, copies.saturating_mul(count), left)?;
    }
    Ok(())
}

/// The number of raised copies of a member that expansion makes.
fn raised_copies(parent: &Node, child: &Node) -> usize {
    if is_intertwine(parent) && child.visible { vectorcraft_doc::intertwine::tier_areas(child).count() } else { 0 }
}

/// The objects in a subtree after its Intertwine groups expand, including masks and raised clips.
fn expanded_count(n: &Node) -> usize {
    let mask = n.extras().mask.as_ref().map_or(0, |m| m.art.count_with_masks());
    let mut total = usize::from(!n.is_ruler_guide()).saturating_add(mask);
    for child in n.children().into_iter().flatten() {
        let count = expanded_count(child);
        let raised = raised_copies(n, child).saturating_mul(count.saturating_add(2));
        total = total.saturating_add(count).saturating_add(raised);
    }
    total
}

// ---------- Arrange ----------

#[derive(Clone, Copy, PartialEq)]
enum Order {
    Toggle,
    Front,
    Forward,
    Backward,
    Back,
}

/// The most points a drawn `area` may have (a long freehand loop has a few thousand).
const MAX_AREA_POINTS: usize = 100_000;

/// A closed polygon from `[[x,y]…]` (three to [`MAX_AREA_POINTS`] points, finite).
fn polygon(v: &Value) -> Option<PathData> {
    let pts = v.as_array().filter(|a| a.len() <= MAX_AREA_POINTS)?;
    let pts: Vec<Point> = pts.iter().map(|q| Some(Point::new(q.get(0)?.as_f64()?, q.get(1)?.as_f64()?))).collect::<Option<_>>()?;
    if pts.len() < 3 || pts.iter().any(|q| !(q.x.is_finite() && q.y.is_finite())) {
        return None;
    }
    Some(PathData::single(SubPath::polyline(&pts, true)))
}

/// Area `old` with `face` added (`add`) or taken out, or why the two cannot be combined.
fn with_face(old: Option<PathData>, face: &PathData, add: bool) -> std::result::Result<Option<PathData>, po::PathOpsError> {
    let Some(old) = old else { return Ok(if add { nonempty(face.clone()) } else { None }) };
    let op = if add { po::BoolOp::Union } else { po::BoolOp::Difference };
    po::try_boolean(&old, FillRule::NonZero, face, FillRule::NonZero, op, po::DEFAULT_PRECISION).map(nonempty)
}

/// Draw `n` at `tier` in `face` (0: in its own order): `face` joins its area of that tier and
/// leaves its areas of the other tiers. An error leaves `n` as it was.
fn set_tier(n: &mut Node, face: &PathData, tier: usize) -> std::result::Result<(), po::PathOpsError> {
    let e = n.extras();
    let mut areas: Vec<Option<PathData>> =
        std::iter::once(e.intertwine.as_deref().cloned()).chain(e.intertwine_tiers.iter().map(|a| (!a.is_empty()).then(|| a.clone()))).collect();
    if areas.len() < tier {
        areas.resize(tier, None);
    }
    for (k, a) in areas.iter_mut().enumerate() {
        *a = with_face(a.take(), face, k + 1 == tier)?;
    }
    while areas.len() > 1 && areas.last().is_some_and(Option::is_none) {
        areas.pop();
    }
    let mut areas = areas.into_iter();
    let first = areas.next().flatten();
    let rest: Vec<PathData> = areas.map(Option::unwrap_or_default).collect();
    if first.as_ref() != n.extras().intertwine.as_deref() || rest != n.extras().intertwine_tiers {
        let mut e = n.extras_mut();
        e.intertwine = first.map(Box::new);
        e.intertwine_tiers = rest;
    }
    Ok(())
}

/// The tiers that draw members in `order` (bottom first): each member one tier above the member
/// below it when it comes before that member in the group's order, else at the same tier.
fn tiers(order: &[usize]) -> Vec<(usize, usize)> {
    let mut tier = 0;
    let mut below: Option<usize> = None;
    order
        .iter()
        .map(|&i| {
            if below.is_some_and(|b| i < b) {
                tier += 1;
            }
            below = Some(i);
            (i, tier)
        })
        .collect()
}

/// How far (pt) the area a member is raised in reaches past its overlap face, into the parts only
/// that member paints ([`raised_area`]).
const SEAM: f64 = 2.0;

/// The area member `i` is raised in for `face`: the face, and the parts within [`SEAM`] of it
/// where only `i` paints (`areas`: what each member paints, [`painted_areas`]). Drawing `i` again
/// there changes nothing, and the edge of the area then lies inside `i`, not on the edge of a
/// member it passes over (where the anti-aliased edges of both would let that member show
/// through as a hairline).
fn raised_area(face: &PathData, i: usize, areas: &[Option<PathData>]) -> PathData {
    let Some(own) = areas.get(i).and_then(Option::as_ref) else { return face.clone() };
    let ring = po::offset_path(face, SEAM, po::Join::Round, 4.0);
    let Some(near) = ring.bounds() else { return face.clone() };
    let mut paths = vec![(&ring, FillRule::NonZero), (own, FillRule::NonZero)];
    paths.extend(
        areas
            .iter()
            .enumerate()
            .filter(|(k, _)| *k != i)
            .filter_map(|(_, a)| a.as_ref())
            .filter(|a| a.bounds().is_some_and(|b| b.overlaps(near)))
            .map(|a| (a, FillRule::NonZero)),
    );
    // Where the parts beside the face cannot be found or added, `i` is raised in the face alone.
    let Ok(only) = po::try_boolean_n(&paths, |inside| inside == [0, 1]) else { return face.clone() };
    if only.is_empty() {
        return face.clone();
    }
    let grown = po::try_boolean(face, FillRule::NonZero, &only, FillRule::NonZero, po::BoolOp::Union, po::DEFAULT_PRECISION);
    grown.ok().and_then(nonempty).unwrap_or_else(|| face.clone())
}

/// Draw the members of `face` in `order` there (bottom first), leaving the other areas as they
/// are (`areas`: what each member paints, [`painted_areas`]). An error when the face and the area a
/// member has cross too often to combine.
fn arrange_face(children: &mut [Arc<Node>], face: &Face, order: &[usize], areas: &[Option<PathData>]) -> std::result::Result<(), po::PathOpsError> {
    for (i, tier) in tiers(order) {
        let Some(c) = children.get_mut(i) else { continue };
        // A member drawn in its own order there with no areas has nothing to change.
        if tier == 0 && c.extras().intertwine.is_none() && c.extras().intertwine_tiers.is_empty() {
            continue;
        }
        set_tier(Arc::make_mut(c), &raised_area(&face.path, i, areas), tier)?;
    }
    Ok(())
}

/// `drawn` (the members of an area, bottom first) with member `x` moved as `order` says.
fn moved(drawn: &[usize], x: usize, order: Order) -> Vec<usize> {
    let mut out = drawn.to_vec();
    let Some(at) = out.iter().position(|i| *i == x) else { return out };
    match order {
        Order::Toggle | Order::Front => {
            out.remove(at);
            out.push(x);
        }
        Order::Back => {
            out.remove(at);
            out.insert(0, x);
        }
        Order::Forward if at + 1 < out.len() => out.swap(at, at + 1),
        Order::Backward if at > 0 => out.swap(at - 1, at),
        Order::Forward | Order::Backward => {}
    }
    out
}

fn arrange(s: &mut Session, p: &Value) -> Result<Value> {
    super::pathops::with_trim_param(s, p, "object.intertwine.arrange", |s| arrange_overlap(s, p))
}

/// Store the new paint order and the paths of the overlap areas.
fn arrange_overlap(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.intertwine.arrange";
    let group = match p.get("id") {
        Some(v) => {
            let id = checked_id(s, v, C)?;
            if !s.doc()?.doc.node(id).is_some_and(is_intertwine) {
                return Err(bad(C, format!("object {} is not an Intertwine group", id.0)));
            }
            id
        }
        None => {
            super::edit::refuse_symbol_part(s)?;
            match selected_groups(s).as_slice() {
                [g] => *g,
                [] => return Err(bad(C, "select an Intertwine group")),
                _ => return Err(bad(C, "select one Intertwine group")),
            }
        }
    };
    let at = match p.get("at") {
        Some(_) => Some(point_param(p, "at").filter(|q| q.x.is_finite() && q.y.is_finite()).ok_or_else(|| bad(C, "at must be [x, y]"))?),
        None => None,
    };
    let lasso = match p.get("area") {
        Some(v) => Some(polygon(v).ok_or_else(|| bad(C, "area must be a closed polygon of 3 to 100000 [x, y] points"))?),
        None => None,
    };
    if at.is_some() == lasso.is_some() {
        return Err(bad(C, "give either at (a click) or area (a path drawn around the overlaps)"));
    }
    let order = match super::recorded_text(p, "order", C)?.unwrap_or("toggle") {
        "toggle" => Order::Toggle,
        "front" => Order::Front,
        "forward" => Order::Forward,
        "backward" => Order::Backward,
        "back" => Order::Back,
        o => return Err(bad(C, format!("unknown order `{o}`: toggle, front, forward, backward or back"))),
    };
    let member = match p.get("member") {
        Some(v) => Some(checked_id(s, v, C)?),
        None => None,
    };
    if member.is_some() && order == Order::Toggle {
        return Err(bad(C, "member is for order front, forward, backward or back"));
    }
    let children: Vec<Arc<Node>> = s.doc()?.doc.node(group).and_then(Node::children).cloned().unwrap_or_default();
    let member = match member {
        Some(m) => Some(children.iter().position(|c| c.id == m).ok_or_else(|| bad(C, format!("object {} is not in this Intertwine group", m.0)))?),
        None => None,
    };
    let painted = painted_areas(&s.doc()?.doc, &children);
    let all = faces_of(&painted);
    let found = match (at, &lasso) {
        (Some(p), _) => face_at(&all, p).into_iter().collect(),
        (None, Some(l)) => faces_in(&all, l),
        (None, None) => vec![],
    };
    if found.is_empty() {
        return Err(bad(
            C,
            if at.is_some() {
                "no overlap there: click where two or more objects of the group overlap"
            } else {
                "the path encloses no overlap of the group's objects"
            },
        ));
    }
    if let Some(m) = member
        && !found.iter().any(|f| f.members.contains(&m))
    {
        return Err(bad(C, "that object is not in the overlap"));
    }
    // The new order of each area that changes; areas already in that order are left out.
    let mut plans: Vec<(&Face, Vec<usize>)> = vec![];
    for face in found.iter().filter(|f| member.is_none_or(|m| f.members.contains(&m))) {
        let drawn = drawn_order(&children, face);
        let x = match (order, member) {
            (_, Some(m)) => Some(m),
            (Order::Toggle | Order::Front | Order::Forward, None) => drawn.iter().rev().nth(1).copied(),
            (Order::Back | Order::Backward, None) => drawn.last().copied(),
        };
        let Some(x) = x else { continue };
        let new = moved(&drawn, x, order);
        if new != drawn {
            plans.push((face, new));
        }
    }
    let tops: Vec<u64> = plans.iter().filter_map(|(_, new)| children.get(*new.last()?)).map(|c| c.id.0).collect();
    if plans.is_empty() {
        return Ok(json!({ "count": 0, "top": tops }));
    }
    s.edit("Intertwine", |d, _| {
        let n = d.node_mut(group).ok_or(EngineError::NoNode(group))?;
        let NodeKind::Intertwine { children } = &mut n.kind else { return Err(EngineError::NoNode(group)) };
        for (face, new) in &plans {
            arrange_face(children, face, new, &painted).map_err(|e| bad(C, e.to_string()))?;
        }
        Ok(())
    })?;
    Ok(json!({ "count": plans.len(), "top": tops }))
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet, HashSet};
    use std::sync::Arc;

    use craft_geom::{Point, Rect, shapes};
    use serde_json::json;
    use vectorcraft_doc::pattern::{RepeatKind, RepeatSpec};
    use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeId, NodeKind};
    use vectorcraft_render::effects::has_pathfinder;

    use super::{Arrivals, expand_intertwines, po, refused_in_symbol, set_tier, settle_members};
    use crate::Session;

    /// The search for how many wraps to take off finds a prefix that fits also where longer ones do not, without
    /// trying each of a long list.
    #[test]
    fn the_first_fitting_prefix_is_found_among_ones_that_fit_worse() {
        let find = |len: usize, fits: &dyn Fn(usize) -> bool| {
            let mut trials = vec![];
            let found = super::first_fitting(len, |count| {
                trials.push(count);
                Ok(fits(count))
            });
            assert!(trials.iter().all(|count| (1..=len).contains(count)), "{trials:?} of {len}");
            (found.unwrap(), trials.len())
        };
        let cases: &[(usize, &[usize], Option<usize>)] = &[
            (0, &[], None),
            (5, &[2], Some(2)),
            (5, &[], None),
            (32, &[32], Some(32)),
            (34, &[33], Some(33)),
            (35, &[33, 35], Some(33)),
            (35, &[35], Some(35)),
            (200, &[64, 50], Some(50)),
            (200, &[], None),
        ];
        for &(len, fitting, want) in cases {
            assert_eq!(find(len, &|count| fitting.contains(&count)).0, want, "{fitting:?} of {len}");
        }
        let (found, trials) = find(1000, &|count| count >= 700);
        assert_eq!(found, Some(700));
        assert!(trials <= 80, "{trials} trials");
    }

    /// An area that cannot be combined with the one an object is raised in is an error, and the object keeps
    /// its area.
    #[test]
    fn a_raised_area_too_complex_to_change_stays() {
        // 1,100 bars across and 1,100 down: 4,840,000 pairs of their edges can cross.
        let bars = (0..1100)
            .map(|i| f64::from(i) * 0.5)
            .flat_map(|at| [Rect::new(0.0, at, 550.0, at + 0.25), Rect::new(at, 0.0, at + 0.25, 550.0)])
            .flat_map(|r| shapes::rectangle(r).subpaths)
            .collect();
        let face = shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0));
        let mut n = Node::path(NodeId(1), face.clone(), Appearance::default_art());
        n.extras_mut().intertwine = Some(Box::new(craft_geom::PathData::new(bars)));
        let before = n.clone();
        for tier in [0, 1] {
            assert_eq!(set_tier(&mut n, &face, tier), Err(po::PathOpsError::TooComplex), "tier {tier}");
            assert!(n == before, "tier {tier}");
        }
        n.extras_mut().intertwine = None;
        assert_eq!(set_tier(&mut n, &face, 1), Ok(()));
        assert_eq!(n.extras().intertwine.as_deref(), Some(&face));
    }

    /// The plain group that Object › Expand makes of an Intertwine group, and the one that stays
    /// when a single member is left, carry the group's effects but for its visible Pathfinder
    /// effects. A member that is a group keeps its own.
    #[test]
    fn a_plain_group_for_an_intertwine_group_leaves_out_its_pathfinder_effects() {
        let effect = |id: &str, visible| Effect { id: id.into(), params: json!({}), visible };
        let hidden = effect("pathfinder.divide", false);
        for members in [1, 2] {
            let mut d = Document::new(200.0, 100.0);
            let children = (0..members)
                .map(|i| {
                    let x = f64::from(i) * 50.0;
                    let look = Appearance::default_art();
                    let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 80.0, 80.0)), look);
                    let mut member = Node::group(d.alloc_id(), vec![Arc::new(square)]);
                    member.appearance.effects = vec![effect("pathfinder.add", true)];
                    Arc::new(member)
                })
                .collect();
            let id = d.alloc_id();
            let mut group = Node::new(id, NodeKind::Intertwine { children });
            group.appearance.effects = vec![effect("pathfinder.add", true), hidden.clone()];
            d.insert(d.default_layer(), 0, group).unwrap();
            if members == 1 {
                let before = d.clone();
                settle_members(&mut d, &[], &[id]).unwrap().fit(Some(&before), &mut d).unwrap();
            } else {
                assert_eq!(expand_intertwines(&mut d, &[id], &HashSet::new(), &HashSet::new(), &mut 100).unwrap(), 1);
            }
            let made = d.node(id).unwrap();
            assert!(matches!(made.kind, NodeKind::Group { clip: false, .. }), "{members}");
            assert_eq!(made.appearance.effects, std::slice::from_ref(&hidden), "{members}");
            assert!(has_pathfinder(&made.children().unwrap()[0]), "{members}: the member still combines its own art");
        }
    }

    /// With a 3D effect on an Intertwine group too, those plain groups keep its Pathfinder effect where
    /// the 3D effect builds faces for it to combine. It builds none from art with an image, or in a
    /// clipping path.
    #[test]
    fn a_plain_group_for_an_intertwine_group_keeps_its_pathfinder_effect_for_3d_faces() {
        let effect = |id: &str| Effect { id: id.into(), params: json!({}), visible: true };
        let (extrude, add) = (effect("threeD.extrude"), effect("pathfinder.add"));
        for (members, image, clips) in [(1, false, false), (2, false, false), (1, true, false), (2, true, false), (2, false, true)] {
            let what = format!("{members} members, image: {image}, clipping path: {clips}");
            let mut d = Document::new(200.0, 100.0);
            let square = |id: NodeId, x: f64| {
                let look = Appearance::default_art();
                Arc::new(Node::path(id, shapes::rectangle(Rect::new(x, 0.0, x + 80.0, 80.0)), look))
            };
            let mut children = vec![];
            for i in 0..members {
                let mut art = vec![square(d.alloc_id(), f64::from(i) * 50.0)];
                if image {
                    let pixels = vectorcraft_doc::ImageObject {
                        key: "k".into(),
                        width: 10,
                        height: 10,
                        xf: craft_geom::Affine::IDENTITY,
                        link: None,
                        placement: Default::default(),
                        pixels: None,
                    };
                    art.push(Arc::new(Node::new(d.alloc_id(), NodeKind::Image(Box::new(pixels)))));
                }
                children.push(Arc::new(Node::group(d.alloc_id(), art)));
            }
            let id = d.alloc_id();
            let mut group = Node::new(id, NodeKind::Intertwine { children });
            group.appearance.effects = vec![extrude.clone(), add.clone()];
            if clips {
                let shown = square(d.alloc_id(), 0.0);
                group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(group), shown], clip: true });
            }
            d.insert(d.default_layer(), 0, group).unwrap();
            if members == 1 {
                let before = d.clone();
                settle_members(&mut d, &[], &[id]).unwrap().fit(Some(&before), &mut d).unwrap();
            } else {
                assert_eq!(expand_intertwines(&mut d, &[id], &HashSet::new(), &HashSet::new(), &mut 100).unwrap(), 1, "{what}");
            }
            let made = d.node(id).unwrap();
            assert!(matches!(made.kind, NodeKind::Group { clip: false, .. }), "{what}");
            let kept = if image || clips { vec![extrude.clone()] } else { vec![extrude.clone(), add.clone()] };
            assert_eq!(made.appearance.effects, kept, "{what}");
            assert!(!made.extras().object_pieces, "{what}: a document holds no marked group");
        }
    }

    /// A symbol that places another symbol's instance holds what that symbol's art holds.
    #[test]
    fn a_graph_in_a_nested_symbol_counts_for_the_symbol_that_places_it() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        s.execute("graph.create", &json!({"type": "column", "x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        for name in ["Chart", "Outer"] {
            s.execute("symbol.new", &json!({"name": name})).unwrap();
        }
        let d = &s.doc().unwrap().doc;
        for name in ["Chart", "Outer"] {
            assert!(refused_in_symbol(d, name).contains("a graph"), "{name}");
        }
        assert!(refused_in_symbol(d, "Missing").is_empty());
    }

    /// A copy that a Repeat's expansion made of a graph counts for it when the graph itself has
    /// become something else.
    #[test]
    fn a_copy_left_of_an_arrived_graph_is_still_refused() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let mut made = |cmd: &str, params| NodeId(s.execute(cmd, &params).unwrap()["id"].as_u64().unwrap());
        let square = |x: i32| json!({"x": x, "y": 100, "width": 20, "height": 20});
        let (a, b) = (made("shape.rectangle", square(10)), made("shape.rectangle", square(20)));
        let group = made("object.intertwine.make", json!({"ids": [a.0, b.0]}));
        let graph = made("graph.create", json!({"type": "column", "x": 10, "y": 10, "width": 50, "height": 50}));
        let mut d = (*s.doc().unwrap().doc).clone();
        let art = d.remove(graph).unwrap();
        let repeat = d.alloc_id();
        let spec = RepeatSpec { kind: RepeatKind::Mirror { angle: 90.0, center: Point::ZERO }, source: vec![art.clone()] };
        d.insert(Some(group), usize::MAX, Node::new(repeat, NodeKind::Repeat(spec))).unwrap();
        let arrived = Arrivals::placed(&Arc::new(d.clone()), &[group], &BTreeMap::new());

        // The graph is a plain square by now, and its copy beside it is a graph.
        let mut plain = (*d.node(a).unwrap()).clone();
        plain.id = graph;
        let mut copy = (*art).clone();
        copy.id = d.alloc_id();
        let copied = copy.id;
        d.remove(repeat).unwrap();
        let children = vec![Arc::new(plain), Arc::new(copy)];
        d.insert(Some(group), usize::MAX, Node::new(repeat, NodeKind::Group { children, clip: false })).unwrap();
        assert_eq!(arrived.still_refused(&d), BTreeSet::from([(group, "a graph")]));
        d.remove(copied).unwrap();
        assert_eq!(arrived.still_refused(&d), BTreeSet::new());
    }

    /// A graph beside an arrived one that became something else counts for it only when a nested
    /// Intertwine group that holds both expands, which copies its members.
    #[test]
    fn a_graph_beside_an_arrived_one_counts_when_the_intertwine_group_of_both_expands() {
        for (nested, whole, counts) in [(false, true, false), (true, true, true), (true, false, false)] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
            let mut made = |cmd: &str, params| NodeId(s.execute(cmd, &params).unwrap()["id"].as_u64().unwrap());
            let square = |x: i32| json!({"x": x, "y": 100, "width": 20, "height": 20});
            let squares = [10, 20, 30, 40].map(|x| made("shape.rectangle", square(x)));
            let group = made("object.intertwine.make", json!({"ids": [squares[0].0, squares[1].0]}));
            let [graph, kept] = [10, 80].map(|x| made("graph.create", json!({"type": "column", "x": x, "y": 10, "width": 50, "height": 50})));
            let around = made("object.group", json!({"ids": [squares[2].0, squares[3].0]}));
            let mut d = (*s.doc().unwrap().doc).clone();
            d.move_node(around, Some(group), usize::MAX).unwrap();
            for id in [graph, kept] {
                d.move_node(id, Some(around), usize::MAX).unwrap();
            }
            if nested {
                let children = d.node(around).unwrap().children().unwrap().to_vec();
                d.node_mut(around).unwrap().kind = NodeKind::Intertwine { children };
            }
            let before = BTreeMap::from([(kept, (group, "a graph")), (around, (group, "an Intertwine group"))]);
            let arrived = Arrivals::placed(&Arc::new(d.clone()), &[if whole { around } else { graph }], &before);
            assert_eq!(arrived.objects, [(graph, (group, "a graph"))]);

            // The arrived graph is a plain square by now.
            let mut plain = (*d.node(squares[0]).unwrap()).clone();
            plain.id = graph;
            d.remove(graph).unwrap();
            d.insert(Some(around), 0, plain).unwrap();
            let expected = if counts { BTreeSet::from([(group, "a graph")]) } else { BTreeSet::new() };
            assert_eq!(arrived.still_refused(&d), expected, "nested: {nested}, whole: {whole}");
        }
    }
}
