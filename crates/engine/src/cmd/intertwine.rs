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
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{FillRule, PathData, Point, SubPath};
use craft_pathops as po;
use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, TextWrap};
pub(super) use vectorcraft_flatten::intertwine::{evaluated_for, marks_around};
use vectorcraft_tools::intertwine::{
    Face, drawn_order, face_at, faces_in, faces_of, in_intertwine, is_intertwine, nonempty, painted_areas, refused_kind, refused_member,
};

use super::edit::{editable_roots, selected_roots};
use super::pathops::Beside;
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
            "{} give the objects of the selected Intertwine groups back as they were made, dropping the arranged areas → {ids}",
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
    let ids = s.edit_keeping_template_sources("Release Intertwine", &groups, |d, sel| {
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
        sel.set(out.iter().copied());
        Ok(out)
    })?;
    Ok(json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() }))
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
}

impl Placed {
    /// The objects `ids` before they move into container `to`. What they leave is measured here, while
    /// the objects still count in it, and once for all of them.
    pub(crate) fn leaving(d: &Document, ids: &[NodeId], to: Option<NodeId>) -> Vec<Self> {
        let mut outlines = HashMap::new();
        ids.iter()
            .map(|&id| {
                let from = d.parent_of(id);
                Self { id, from, wrap: from.and_then(|from| super::textwrap::wrap_to_take_along_among(d, id, from, to, &mut outlines)) }
            })
            .collect()
    }

    /// A copy, which has the text wrap options it takes along already.
    pub(crate) fn copy(id: NodeId) -> Self {
        Self { id, from: None, wrap: None }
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
/// group. The other members keep their areas. `before` is the document before the edit, needed when `left` is not empty: plain groups whose
/// outlines are too much work for the type below them lose their text wrap options
/// ([`fit_plain_wraps`]). An error, before anything is settled, when the opacity masks for the paths
/// that left compound paths would hold too many objects.
pub(crate) fn settle_members(d: &mut Document, placed: &[Placed], left: &[NodeId], before: Option<&Document>) -> Result<()> {
    let taken_out = placed.iter().filter_map(|p| p.from.filter(|_| !super::object::in_compound(d, p.id)));
    super::object::check_mask_copies(d, taken_out)?;
    for Placed { id, from, wrap } in placed {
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
    let mut wrapped = Vec::new();
    for g in kept {
        let enclosing = super::live::in_knockout_group(d, g);
        let n = d.node_mut(g).ok_or(EngineError::NoNode(g))?;
        if n.extras().wrap.is_some() {
            wrapped.push((g, bare(n)));
        }
        n.knockout = vectorcraft_doc::live::group_knockout(n, enclosing);
        make_plain(n);
        if n.extras().object_pieces {
            let mut plain = n.clone();
            vectorcraft_render::effects::settle_object_pieces(d, &mut plain, super::flatten::in_clipping_path(d, g));
            *d.node_mut(g).ok_or(EngineError::NoNode(g))? = plain;
        }
    }
    replace_groups(d, &lone)?;
    if let Some(before) = before
        && !wrapped.is_empty()
    {
        fit_plain_wraps(before, d, wrapped)?;
    }
    Ok(())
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

/// Drop wraps from plain groups in `wrapped` with area type below them in their layer, largest
/// outlines first, until the refresh from `before` to `d` fits in one budget. Leave all wraps in
/// place if dropping every eligible wrap still exceeds the budget. A group marked true has nothing
/// else of its own.
fn fit_plain_wraps(before: &Document, d: &mut Document, wrapped: Vec<(NodeId, bool)>) -> Result<()> {
    use super::textwrap::WrapRefreshBudget;
    use vectorcraft_doc::text::{wrap_ids_with_area_type_below, wrap_outline_units};

    if WrapRefreshBudget::fits(before, d) {
        return Ok(());
    }
    let with_text_below: HashSet<_> = wrap_ids_with_area_type_below(d).collect();
    let mut ranked: Vec<_> = wrapped
        .into_iter()
        .filter(|(g, _)| with_text_below.contains(g))
        .filter_map(|(g, bare)| {
            let units = wrap_outline_units(d.node(g)?);
            (units > 0).then_some((units, g, bare))
        })
        .collect();
    ranked.sort_by_key(|&(units, _, _)| std::cmp::Reverse(units));
    let fits_without = |count: usize| -> Result<bool> {
        let mut trial = d.clone();
        drop_plain_wraps(&mut trial, &ranked[..count])?;
        Ok(WrapRefreshBudget::fits(before, &trial))
    };
    let mut high = ranked.len();
    if high == 0 || !fits_without(high)? {
        return Ok(());
    }
    let mut low = 1usize;
    while low < high {
        let mid = low.midpoint(high);
        if fits_without(mid)? {
            high = mid;
        } else {
            low = mid + 1;
        }
    }
    drop_plain_wraps(d, &ranked[..low])
}

/// Take the text wrap options off the groups `ranked` (each with the size of its outline). The member
/// of one marked true goes in its place.
fn drop_plain_wraps(d: &mut Document, ranked: &[(usize, NodeId, bool)]) -> Result<()> {
    let mut replace = Vec::new();
    for &(_, g, bare) in ranked {
        d.node_mut(g).ok_or(EngineError::NoNode(g))?.extras_mut().wrap = None;
        if bare {
            replace.push(g);
        }
    }
    replace_groups(d, &replace)
}

// ---------- Expand ----------

/// Clear the marks of the copies of raised members that the edit from `before` to `doc` left outside
/// every compound shape and every group or layer with a Pathfinder effect: they are clip groups like
/// others. Only what the edit changed is visited. The art of a symbol, a pattern or an opacity mask
/// keeps its marks, also while it is edited, since it can be drawn inside such an object.
pub(crate) fn settle_moved_copies(before: &Document, doc: &mut Arc<Document>) {
    use vectorcraft_render::effects::holds_pathfinder;

    fn outside(before: &[Arc<Node>], after: &[Arc<Node>], editing: Option<NodeId>, out: &mut Vec<NodeId>) {
        let by_id = std::cell::OnceCell::new();
        for (i, n) in after.iter().enumerate() {
            let old = before.get(i).filter(|old| old.id == n.id).or_else(|| {
                let by_id = by_id.get_or_init(|| before.iter().map(|old| (old.id, old)).collect::<HashMap<_, _>>());
                by_id.get(&n.id).copied()
            });
            if old.is_some_and(|old| Arc::ptr_eq(old, n)) || editing == Some(n.id) || holds_pathfinder(n) {
                continue;
            }
            if n.extras().raised_copy {
                out.push(n.id);
            }
            let old = old.filter(|old| !holds_pathfinder(old)).and_then(|old| old.children());
            outside(old.map_or(&[], |ch| ch.as_slice()), n.children().map_or(&[], |ch| ch.as_slice()), editing, out);
        }
    }

    let mut moved = vec![];
    outside(&before.layers, &doc.layers, super::shaper::editing_layer(doc), &mut moved);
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
    for g in groups.iter().rev() {
        expand_group(d, *g, left)?;
    }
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

/// Area `old` with `face` added (`add`) or taken out.
fn with_face(old: Option<PathData>, face: &PathData, add: bool) -> Option<PathData> {
    match (old, add) {
        (None, true) => nonempty(face.clone()),
        (None, false) => None,
        (Some(a), true) => nonempty(po::boolean(&a, FillRule::NonZero, face, FillRule::NonZero, po::BoolOp::Union)),
        (Some(a), false) => nonempty(po::boolean(&a, FillRule::NonZero, face, FillRule::NonZero, po::BoolOp::Difference)),
    }
}

/// Draw `n` at `tier` in `face` (0: in its own order): `face` joins its area of that tier and
/// leaves its areas of the other tiers.
fn set_tier(n: &mut Node, face: &PathData, tier: usize) {
    let e = n.extras();
    let mut areas: Vec<Option<PathData>> =
        std::iter::once(e.intertwine.as_deref().cloned()).chain(e.intertwine_tiers.iter().map(|a| (!a.is_empty()).then(|| a.clone()))).collect();
    if areas.len() < tier {
        areas.resize(tier, None);
    }
    for (k, a) in areas.iter_mut().enumerate() {
        *a = with_face(a.take(), face, k + 1 == tier);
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
    let only = po::boolean_n(&paths, |inside| inside == [0, 1]);
    if only.is_empty() {
        return face.clone();
    }
    nonempty(po::boolean(face, FillRule::NonZero, &only, FillRule::NonZero, po::BoolOp::Union)).unwrap_or_else(|| face.clone())
}

/// Draw the members of `face` in `order` there (bottom first), leaving the other areas as they
/// are (`areas`: what each member paints, [`painted_areas`]).
fn arrange_face(children: &mut [Arc<Node>], face: &Face, order: &[usize], areas: &[Option<PathData>]) {
    for (i, tier) in tiers(order) {
        let Some(c) = children.get_mut(i) else { continue };
        // A member drawn in its own order there with no areas has nothing to change.
        if tier == 0 && c.extras().intertwine.is_none() && c.extras().intertwine_tiers.is_empty() {
            continue;
        }
        set_tier(Arc::make_mut(c), &raised_area(&face.path, i, areas), tier);
    }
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
            arrange_face(children, face, new, &painted);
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

    use super::{Arrivals, expand_intertwines, refused_in_symbol, settle_members};
    use crate::Session;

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
                settle_members(&mut d, &[], &[id], Some(&before)).unwrap();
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
                settle_members(&mut d, &[], &[id], Some(&before)).unwrap();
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
