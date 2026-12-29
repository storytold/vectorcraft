//! The symbols of a `.ai` file that the import leaves out alone: those with type that its text
//! document doesn't make, those with type that is to come in as outlines, and those that hold an
//! instance of one. An instance the page draws leaves its box on the layers for the page's art, as
//! the reader leaves one for an object it can't read ([`ai::Structure::unread`]). A hidden instance
//! or one on a layer the page doesn't draw leaves the layers, with the blend or masked object that
//! holds it, if one does.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use craft_geom::shapes;
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::symbol_overrides::{part, root_shown};
use vectorcraft_doc::{Appearance, GraphicStyle, Knockout, SymbolBoxes, SymbolOverride, SymbolRegistration, TextObject, art_symbol_references};
use vectorcraft_effects::{appearance_graphic_symbols, graphic_symbols};

use super::build::inside;
use super::compare::{non_printing_in, on_page};
use super::slots::{MAX_PAIRS, MAX_SLOTS, SYMBOLS_LEFT_OUT, collect_slots, extent, few};
use super::symbol_type::{SYMBOL_TYPE_PLACES, holds_slot};
use super::{Arc, BlendMode, Document, Node, NodeId, NodeKind, Rect, ai};

/// Why a file isn't read from its layers when the page's art can't stand for an instance of a symbol
/// with type that the text document doesn't make.
pub(crate) const SYMBOL_TYPE_UNREAD: &str = "a symbol holds type that its text document doesn't make";

/// Why a file isn't read from its layers when type that shows on them is to come in as outlines.
pub(super) const TYPE_AS_OUTLINES: &str = "its type is to come in as outlines, which only its page has";

/// What the notes call the instances of symbols that the page's art stands for, as the reader does.
const KIND: &str = "symbols";

/// What they call the objects that leave whole with such an instance ([`Finder::drop_undrawn`]).
const HOLDERS: &str = "whole blends and masked objects with symbols that are left out";

/// What they call the disabled opacity masks that leave without their object ([`Instances::masks`]).
const MASKS: &str = "opacity masks";

/// How many objects and overrides of symbols' art [`shown_symbols`] searches at most for the looks that
/// instances' overrides give it.
const MAX_LOOK_WORK: usize = 1_000_000;

/// The page's text objects, each with the strokes around it.
type Objects = [Vec<Arc<Node>>];

/// What the import can still put on the layers in place of what they hold.
pub(super) struct Waiting<'a> {
    /// The art kept beside the document.
    art: Vec<(NodeId, &'a Node)>,
    /// The groups of the key objects of the blends that wait for their type.
    keys: HashSet<NodeId>,
    /// The drawn steps and key groups of waiting blends in leave-out mode.
    steps: HashMap<NodeId, NodeId>,
    /// The objects that the page's art takes the place of.
    unread: HashSet<NodeId>,
    /// Whether the page draws layers with Print off, as in [`super::build::Frame::non_printing`].
    non_printing: bool,
    /// Whether the instances that show leave the layers, as the hidden ones do ([`Self::leaving_out`]).
    leave_out: bool,
}

impl<'a> Waiting<'a> {
    /// With `leave_out`, for a file that opens without a page: no page art can take the place of the
    /// instances that show, so they leave the layers too.
    pub(super) fn leaving_out(self, leave_out: bool) -> Self {
        Self { leave_out, ..self }
    }

    /// The drawn art of live envelopes, what `warped_type` and `blends` keep until their type is made, and
    /// the objects `unread` ([`ai::Structure::unread`]). `page` is the `non_printing` setting of the page
    /// the layers are compared with, if there is one.
    pub(super) fn new(
        envelopes_drawn: &'a [(NodeId, Node)],
        warped_type: &'a ai::WarpedType,
        blends: &ai::TypedBlends,
        unread: &[(NodeId, Vec<String>)],
        page: Option<bool>,
    ) -> Self {
        Self {
            art: envelopes_drawn.iter().map(|(id, n)| (*id, n)).chain(warped_type.owned_art(page.is_some())).collect(),
            keys: blends.own_groups(),
            steps: blends.steps_and_keys().collect(),
            unread: unread.iter().map(|(id, _)| *id).collect(),
            non_printing: page == Some(true),
            leave_out: false,
        }
    }
}

/// Is `n` visible and above 0% opacity, with ancestors that meet those conditions when `shown`?
fn shows(n: &Node, shown: bool) -> bool {
    shown && n.visible && n.opacity > 0.0
}

/// Does the group `n` clip its art or change how it draws? The page's art in it then stands for all of it
/// or for nothing. Groups are written with knockout off, which changes nothing.
fn draws_as_one(n: &Node) -> bool {
    let extras = n.extras();
    n.clips()
        || extras.clip_intersect
        || extras.mask.is_some()
        || n.opacity < 1.0
        || n.blend != BlendMode::Normal
        || n.isolate
        || n.knockout == Knockout::On
        || !n.appearance.items.is_empty()
        || !n.appearance.effects.is_empty()
}

/// Gives `f` the name of the symbol of each instance in `n`, those in opacity masks included.
fn instances<'a>(n: &'a Node, f: &mut dyn FnMut(&'a str)) {
    walk_with_masks(n, &mut |n| {
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            f(symbol);
        }
    });
}

/// The symbols that `n` uses, in instances, inline graphics and effects, its opacity masks included.
fn references(n: &Node) -> HashSet<String> {
    let mut names: HashSet<String> = art_symbol_references(n, true).into_iter().map(str::to_owned).collect();
    walk_with_masks(n, &mut |n| names.extend(graphic_symbols(n)));
    names
}

/// Does `n` use one of the symbols `left` ([`references`])?
fn holds(n: &Node, left: &BTreeSet<String>) -> bool {
    references(n).iter().any(|name| left.contains(name))
}

/// Do the inline graphics or the effects of `n` itself use one of the symbols `left`?
fn draws_with(n: &Node, left: &BTreeSet<String>) -> bool {
    let inline = |t: &TextObject| t.runs.iter().filter_map(|r| r.inline.as_ref()).any(|i| left.contains(&i.symbol));
    matches!(&n.kind, NodeKind::Text(t) if inline(t)) || graphic_symbols(n).iter().any(|name| left.contains(name))
}

/// Does a brush or a graphic style of `doc` use one of the symbols `left`?
fn presets_use(doc: &Document, left: &BTreeSet<String>) -> bool {
    let in_effects = |s: &GraphicStyle| appearance_graphic_symbols(&s.appearance).iter().any(|name| left.contains(name));
    doc.graphic_styles.iter().any(in_effects) || vectorcraft_brush::library(doc).iter().flat_map(|b| b.art()).any(|n| holds(n, left))
}

/// Does `n` use a dropped symbol outside disabled masks, in an instance, an inline graphic or an effect?
fn needs_symbol(n: &Node, left: &BTreeSet<String>) -> bool {
    matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if left.contains(symbol))
        || draws_with(n, left)
        || n.extras().mask.as_deref().is_some_and(|m| !m.disabled && needs_symbol(&m.art, left))
        || n.children().into_iter().flatten().any(|c| needs_symbol(c, left))
}

/// The art of `doc` outside its layers and symbols: graph designs and pattern tiles.
fn other_art(doc: &Document) -> impl Iterator<Item = &Arc<Node>> {
    doc.graph_designs.iter().map(|g| &g.art).chain(doc.patterns.iter().flat_map(|p| p.art.iter()))
}

/// The names of the symbols that an instance in `doc`, or in the art `waiting` keeps beside it, has
/// overrides for.
pub(super) fn overridden_symbols(doc: &Document, waiting: &Waiting<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    let art = doc.layers.iter().chain(doc.symbols.iter().map(|s| &s.art)).chain(other_art(doc)).map(|n| &**n);
    for n in art.chain(waiting.art.iter().map(|(_, art)| *art)) {
        walk_with_masks(n, &mut |n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
                && !n.extras().symbol_overrides.is_empty()
                && !names.contains(symbol)
            {
                names.insert(symbol.clone());
            }
        });
    }
    names
}

/// Whether an instance paints the fill and the stroke of an object of its symbol's art, or `None` for one
/// it leaves as the art has it.
pub(super) type PaintsSet = [Option<bool>; 2];

/// What an instance's overrides turn on and off in its symbol's art. The art as it is by default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct Look {
    /// Everything visible counts as above 0% opacity when a look that raises opacity exceeds the budget.
    any_opacity: bool,
    /// The objects that are above 0% opacity in the instance and not in the art, or the other way round.
    opacity: BTreeMap<NodeId, bool>,
    /// The text slots, by their ids, that the instance takes the fill or the stroke from.
    paints: BTreeMap<NodeId, PaintsSet>,
    /// The text slots, groups and layers that the instance gives a fill or a stroke. The type in them can
    /// take it.
    painted: BTreeSet<NodeId>,
    /// Every object counts as in `painted` when a look that gives a paint exceeds the budget.
    any_painted: bool,
}

impl Look {
    /// The look of the symbol art `art`, using the last override for each property of an object.
    fn of(art: &Node, overrides: &[SymbolOverride]) -> Self {
        let mut look = Self::default();
        let mut paints = HashMap::new();
        let paints_members = |n: &Node| matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
        for o in overrides {
            let Some(n) = part(art, &o.path) else { continue };
            if let Some(opacity) = o.opacity.filter(|o| o.is_finite()) {
                if (opacity > 0.0) == (n.opacity > 0.0) {
                    look.opacity.remove(&n.id);
                } else {
                    look.opacity.insert(n.id, opacity > 0.0);
                }
            }
            let set = [&o.fill, &o.stroke].map(|p| p.as_ref().map(|p| !p.is_none()));
            if set != [None; 2] && (paints_members(n) || plain_slot(n)) {
                let (_, _, [fill, stroke]) = paints.entry(n.id).or_insert((n, o.path.as_slice(), [None; 2]));
                *fill = set[0].or(*fill);
                *stroke = set[1].or(*stroke);
            }
        }
        let has_paint = |n: &Node| {
            let set = paints.get(&n.id).filter(|_| paints_members(n)).map_or([None; 2], |(_, _, set)| *set);
            set.contains(&Some(true)) || keeps_paint(n, set)
        };
        for (&id, &(n, path, set)) in &paints {
            if set.contains(&Some(false)) && plain_slot(n) && !in_painted_ancestor(art, path, has_paint) {
                look.paints.insert(id, set);
            }
        }
        look.painted = paints.iter().filter(|(_, (_, _, set))| set.contains(&Some(true))).map(|(id, _)| *id).collect();
        look
    }

    /// Is `n`, an object of the symbol's art, visible and above 0% opacity in the instance?
    pub(super) fn shows(&self, n: &Node) -> bool {
        n.visible && (self.any_opacity || self.opacity.get(&n.id).copied().unwrap_or(n.opacity > 0.0))
    }

    /// Which paints the instance sets on the type of the text slot `slot`.
    pub(super) fn paints(&self, slot: NodeId) -> PaintsSet {
        self.paints.get(&slot).copied().unwrap_or_default()
    }

    /// Does the instance give a fill or a stroke to the object `id` of the symbol's art, a text slot, group
    /// or layer?
    pub(super) fn gives_paint(&self, id: NodeId) -> bool {
        self.any_painted || self.painted.contains(&id)
    }

    /// Can the instance show an object of the art `art` that is at 0% opacity there?
    pub(super) fn raises_opacity(&self, art: &Node) -> bool {
        self.opacity.values().any(|above| *above) || (self.any_opacity && has_zero_opacity(art))
    }
}

/// Is `n` a text slot that draws nothing but the characters of its type: no fill, stroke or painted
/// frame of its own, and no type that a look draws?
fn plain_slot(n: &Node) -> bool {
    let name = n.name.as_deref();
    ai::slot_of(name).is_some() && !ai::is_look_slot(name) && !matches!(n.kind, NodeKind::Text(_)) && n.appearance.items.is_empty()
}

/// Adds to `out` the ids of the text slots in `n` whose type has the paints of its characters and no
/// others: plain slots ([`plain_slot`]) that no object around them paints.
pub(super) fn self_painted_slots(n: &Node, out: &mut HashSet<NodeId>) {
    if plain_slot(n) {
        out.insert(n.id);
    } else if !keeps_paint(n, [None; 2]) {
        n.children().into_iter().flatten().for_each(|c| self_painted_slots(c, out));
    }
}

/// Does `n` still have a fill or stroke with a paint in an instance that sets `set` on it? An instance changes
/// the paint of the topmost fill and of the topmost stroke, and leaves those below.
fn keeps_paint(n: &Node, [mut fill, mut stroke]: PaintsSet) -> bool {
    n.appearance.items.iter().rev().any(|i| {
        // The first of each kind from the top takes what is set, so nothing is left for those below.
        let set = if i.is_fill() { fill.take() } else { stroke.take() };
        set != Some(false) && !i.paint().is_none()
    })
}

/// Does an ancestor of the object at `path` paint its type, as `has_paint` says for each?
fn in_painted_ancestor(art: &Node, path: &[u32], has_paint: impl Fn(&Node) -> bool) -> bool {
    let mut n = art;
    for &i in path {
        if has_paint(n) {
            return true;
        }
        let Some(member) = n.children().and_then(|c| c.get(i as usize)) else { return false };
        n = member;
    }
    false
}

/// Does `n` or any of its members have zero opacity?
fn has_zero_opacity(n: &Node) -> bool {
    n.opacity == 0.0 || n.children().into_iter().flatten().any(|c| has_zero_opacity(c))
}

/// Adds to `out` the names of the symbols of the instances in `n` that the page draws, each with the
/// instance's overrides. `look` says what shows in `n`. Without one, as in opacity masks, groups of
/// `keys`, and art beside the layers, visibility and opacity are ignored.
fn shown_in<'a>(n: &'a Node, keys: &HashSet<NodeId>, non_printing: bool, look: Option<&Look>, out: &mut Vec<(&'a str, &'a [SymbolOverride])>) {
    let look = look.filter(|_| !keys.contains(&n.id));
    if !on_page(n, non_printing) || look.is_some_and(|look| !look.shows(n)) {
        return;
    }
    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
        out.push((symbol, &n.extras().symbol_overrides));
    }
    let non_printing = non_printing_in(n, non_printing);
    if let Some(mask) = n.extras().mask.as_deref() {
        shown_in(&mask.art, keys, non_printing, None, out);
    }
    n.children().into_iter().flatten().for_each(|c| shown_in(c, keys, non_printing, look, out));
}

/// The names of the symbols the page draws in `doc` or `waiting`, directly or in other symbols, each
/// with the looks its drawn instances give it.
pub(super) fn shown_symbols(doc: &Document, waiting: &Waiting<'_>) -> HashMap<String, HashSet<Look>> {
    looks_within(doc, waiting, MAX_LOOK_WORK)
}

/// [`shown_symbols`], searching a symbol's art once for each of its looks. The searches for looks other
/// than the art's own spend `budget`, an object and an override each counting as one. Past the budget,
/// a look that raises opacity shows everything visible, and one that adds a paint still does. Other
/// looks use the art's default appearance.
fn looks_within(doc: &Document, waiting: &Waiting<'_>, mut budget: usize) -> HashMap<String, HashSet<Look>> {
    let weight = |art: &Node| {
        let mut weight = 0_usize;
        walk_with_masks(art, &mut |n| weight = weight.saturating_add(1 + n.extras().symbol_overrides.len()));
        weight
    };
    let arts: HashMap<&str, (Arc<Node>, usize)> = doc.symbols.iter().map(|s| (s.name.as_str(), (root_shown(&s.art), weight(&s.art)))).collect();
    let mut open = vec![];
    doc.layers.iter().for_each(|l| shown_in(l, &waiting.keys, waiting.non_printing, Some(&Look::default()), &mut open));
    let beside = other_art(doc).map(|n| &**n).chain(waiting.art.iter().map(|(_, art)| *art));
    beside.for_each(|n| shown_in(n, &waiting.keys, true, None, &mut open));
    let mut shown: HashMap<&str, HashSet<Look>> = HashMap::new();
    while let Some((name, overrides)) = open.pop() {
        let Some((art, weight)) = arts.get(name) else { continue };
        let looks = shown.entry(name).or_default();
        let mut look = Look::of(art, overrides);
        if looks.contains(&look) {
            continue;
        }
        if look != Look::default() {
            if let Some(left) = budget.checked_sub(*weight) {
                budget = left;
            } else {
                look = Look { any_opacity: look.raises_opacity(art), any_painted: !look.painted.is_empty(), ..Look::default() };
                if looks.contains(&look) {
                    continue;
                }
            }
        }
        shown_in(art, &waiting.keys, true, Some(&look), &mut open);
        looks.insert(look);
    }
    shown.into_iter().map(|(name, looks)| (name.to_owned(), looks)).collect()
}

/// `names` with the names of the symbols of `doc` that use one of them ([`references`]), directly or in
/// other symbols. Each symbol's art is searched once.
pub(super) fn with_users(doc: &Document, mut names: BTreeSet<String>) -> BTreeSet<String> {
    if names.is_empty() {
        return names;
    }
    let mut users: HashMap<String, Vec<&str>> = HashMap::new();
    for s in &doc.symbols {
        references(&s.art).into_iter().for_each(|used| users.entry(used).or_default().push(s.name.as_str()));
    }
    let mut open: Vec<String> = names.iter().cloned().collect();
    while let Some(name) = open.pop() {
        for user in users.get(name.as_str()).into_iter().flatten() {
            if names.insert((*user).to_string()) {
                open.push((*user).to_string());
            }
        }
    }
    names
}

/// The instances of the symbols left out that are on the layers.
#[derive(Default)]
struct Instances {
    /// Each stand-in's box in the document: `None` for a dropped instance the page doesn't draw, or the
    /// object it leaves with ([`Finder::drop_undrawn`]).
    found: HashMap<NodeId, Option<Rect>>,
    /// The owners of disabled masks that leave by themselves.
    masks: HashSet<NodeId>,
    /// Paths to the disabled masks, including paths through mask art.
    mask_holders: HashSet<NodeId>,
    removed: Removed,
    /// Whether a dropped instance is hidden on a layer the page otherwise draws.
    hidden: bool,
    /// Whether an object the page doesn't draw leaves with the instance it holds.
    with_holder: bool,
    /// What leaves the layers though it shows ([`Waiting::leave_out`]), as the notes call it.
    shown_kinds: BTreeSet<&'static str>,
    /// The layers and groups that hold them.
    holders: HashSet<NodeId>,
    /// What the page's art takes the place of for each drawn instance, in order and each once: the
    /// outermost enclosing group that clips or changes how its art draws, or that is already unread,
    /// and without one the instance itself.
    tops: Vec<NodeId>,
    /// The boxes of drawn objects with retained instances outside replacement targets.
    live: Vec<Rect>,
}

impl Instances {
    /// The instances of the symbols `left` on `doc`'s layers, where only layers and groups hold them. `None`
    /// when `waiting` or anything else holds one, such as a blend or an opacity mask, or uses the symbol
    /// in an inline graphic or an effect, unless the page
    /// doesn't draw it and it can leave whole ([`Finder::drop_undrawn`]), when a clipping group or layer
    /// would lose its clipping path, when type can wrap around an instance, when a knockout or the look
    /// of a group uses the shape of one at 0% opacity, when a drawn instance is
    /// of a symbol in `unmeasured` or in perspective, or when its box is empty. Also `None` when a layer
    /// that draws as one has a new replacement target inside it and no enclosing candidate group. The
    /// page's art can already carry the layer's look, which would then apply twice.
    ///
    /// In leave-out mode ([`Waiting::leave_out`]) what holds one leaves whole, whether it shows or not. It is
    /// still `None` for an instance in a saved look, saved envelope art or a definition off the layers, and
    /// for a clipping path or a masked layer that would leave.
    fn of(doc: &Document, left: &BTreeSet<String>, unmeasured: &BTreeSet<String>, waiting: &Waiting<'_>) -> Option<Self> {
        let beside = waiting.art.iter().map(|(_, art)| *art);
        if other_art(doc).map(|n| &**n).chain(beside).any(|n| holds(n, left)) || presets_use(doc, left) {
            return None;
        }
        let Waiting { keys, unread, .. } = waiting;
        let mut finder = Finder {
            left,
            unmeasured,
            keys,
            unread,
            steps: &waiting.steps,
            boxes: doc.symbol_boxes(),
            instances: Self::default(),
            targets: HashSet::new(),
            drawn: vec![],
            retained: vec![],
            around: Around { knockout: doc.page_knockout, ..Around::default() },
            leave_out: waiting.leave_out,
        };
        for l in &doc.layers {
            finder.find(l, true, true, waiting.non_printing || waiting.leave_out, None)?;
            if waiting.leave_out {
                finder.instances.find_disabled_masks(l, left);
            }
        }
        if waiting.leave_out {
            finder.instances.drop_blend_keys(doc, &waiting.steps)?;
        }
        if !finder.targets.is_empty() {
            finder.measure()?;
        }
        Some(finder.instances)
    }

    /// Find disabled masks to strip, including masks on blend parts and inside other masks.
    fn find_disabled_masks(&mut self, n: &Node, left: &BTreeSet<String>) -> bool {
        let mut changed = false;
        if let Some(mask) = n.extras().mask.as_deref() {
            if mask.disabled && holds(&mask.art, left) {
                self.masks.insert(n.id);
                self.removed.add(&mask.art);
                changed = true;
            } else {
                changed = self.find_disabled_masks(&mask.art, left);
            }
        }
        for child in n.children().into_iter().flatten() {
            changed |= self.find_disabled_masks(child, left);
        }
        if changed {
            self.mask_holders.insert(n.id);
        }
        changed
    }

    /// Drop the separate key group next to any waiting blend whose steps are gone.
    fn drop_blend_keys(&mut self, doc: &Document, steps: &HashMap<NodeId, NodeId>) -> Option<()> {
        let edits =
            steps.iter().filter_map(|(&drawn, &edit)| (self.removed.ids.contains(&drawn) && !self.removed.ids.contains(&edit)).then_some(edit));
        for (edit, path) in doc.index_paths(edits) {
            let (&at, parent) = path.split_last()?;
            if at == 0 && doc.node_at(parent).is_some_and(Node::clips) {
                return None;
            }
            for depth in 1..=parent.len() {
                self.holders.insert(doc.node_at(&parent[..depth])?.id);
            }
            self.found.insert(edit, None);
            self.removed.add(doc.node_at(&path)?);
        }
        Some(())
    }

    /// Puts the stand-ins in `nodes`, with the look of their instances, and takes out the dropped
    /// instances the page doesn't draw.
    fn replace(&self, nodes: &mut Vec<Arc<Node>>) {
        nodes.retain(|n| self.found.get(&n.id) != Some(&None));
        for n in nodes {
            if let Some(Some(bounds)) = self.found.get(&n.id) {
                let mut stand_in = Node::path(n.id, shapes::rectangle(*bounds), Appearance::default());
                stand_in.name.clone_from(&n.name);
                (stand_in.visible, stand_in.locked) = (n.visible, n.locked);
                (stand_in.opacity, stand_in.blend) = (n.opacity, n.blend);
                (stand_in.isolate, stand_in.knockout) = (n.isolate, n.knockout);
                *n = Arc::new(stand_in);
            } else if self.holders.contains(&n.id) || self.mask_holders.contains(&n.id) {
                self.replace_members(n);
            }
        }
    }

    fn replace_members(&self, n: &mut Arc<Node>) {
        let n = Arc::make_mut(n);
        if self.masks.contains(&n.id) {
            n.extras_mut().mask = None;
        } else if !self.mask_holders.is_empty()
            && n.extras().mask.as_ref().is_some_and(|m| self.mask_holders.contains(&m.art.id))
            && let Some(mask) = n.extras_mut().mask.as_deref_mut()
        {
            self.replace_members(&mut mask.art);
        }
        if let Some(children) = n.children_mut() {
            self.replace(children);
        }
    }
}

/// The IDs and story frames of objects that leave without replacements.
#[derive(Default)]
struct Removed {
    ids: HashSet<NodeId>,
    slots: HashMap<NodeId, (u32, usize)>,
}

impl Removed {
    fn add(&mut self, n: &Node) {
        walk_with_masks(n, &mut |n| {
            self.ids.insert(n.id);
            let name = n.name.as_deref();
            if let Some(Some(story)) = ai::slot_of(name) {
                self.slots.insert(n.id, (story, ai::slot_frame(name)));
            }
        });
    }

    /// Include saved art of removed objects and keep IDs that shared art still uses.
    fn finish(&mut self, doc: &Document, waiting: &Waiting<'_>) {
        if self.ids.is_empty() {
            return;
        }
        let mut saved: HashMap<NodeId, Vec<&Node>> = HashMap::new();
        for &(id, art) in &waiting.art {
            saved.entry(id).or_default().push(art);
        }
        let mut open: Vec<NodeId> = self.ids.iter().copied().collect();
        let mut expanded = HashSet::new();
        while let Some(id) = open.pop() {
            for art in saved.get(&id).filter(|_| expanded.insert(id)).into_iter().flatten() {
                walk_with_masks(art, &mut |n| open.push(n.id));
                self.add(art);
            }
        }
        let mut live: Vec<&Node> = doc.layers.iter().chain(doc.symbols.iter().map(|s| &s.art)).chain(other_art(doc)).map(Arc::as_ref).collect();
        while let Some(art) = live.pop() {
            walk_with_masks(art, &mut |n| {
                self.ids.remove(&n.id);
                live.extend(saved.remove(&n.id).into_iter().flatten());
            });
        }
    }
}

/// Finds replacement targets and measures drawn objects with symbol instances.
struct Finder<'a> {
    left: &'a BTreeSet<String>,
    unmeasured: &'a BTreeSet<String>,
    keys: &'a HashSet<NodeId>,
    unread: &'a HashSet<NodeId>,
    steps: &'a HashMap<NodeId, NodeId>,
    boxes: SymbolBoxes<'a>,
    instances: Instances,
    targets: HashSet<NodeId>,
    /// The objects with symbol instances the page draws, in measurement order.
    drawn: Vec<Drawn<'a>>,
    /// The indices of retained objects outside known targets.
    retained: Vec<usize>,
    /// What is around the object being looked at.
    around: Around,
    /// As in [`Waiting::leave_out`].
    leave_out: bool,
}

/// What the layers and groups around an object do to it.
#[derive(Clone, Copy, Default)]
struct Around {
    /// Whether one is hidden, whatever their opacity.
    hidden: bool,
    /// Whether a group has text wrap options.
    wrap: bool,
    /// Whether the art in the nearest one knocks out.
    knockout: bool,
    /// Whether one at 0% opacity knocks out by its shape, or has a look of its own that its art's shape goes into.
    shape_used: bool,
}

impl Around {
    /// What is around the members of `n`, a layer or group.
    fn within(self, n: &Node) -> Self {
        Self {
            hidden: self.hidden || !n.visible,
            wrap: self.wrap || (!n.is_layer() && n.extras().wrap.is_some()),
            knockout: n.knocks_out(self.knockout),
            shape_used: self.uses_shape(n) || !n.appearance.items.is_empty() || !n.appearance.effects.is_empty(),
        }
    }

    /// Does a knockout or a look around `n` use its shape, though it is at 0% opacity?
    fn uses_shape(self, n: &Node) -> bool {
        self.shape_used || (n.opacity <= 0.0 && self.knockout && !n.knockout_shape)
    }
}

/// Where the box of a drawn object with symbol instances goes.
enum Drawn<'a> {
    Dropped(&'a Node),
    Retained(&'a Node),
    InTarget(&'a Node),
}

impl<'a> Finder<'a> {
    /// Finds objects with symbol instances in `n`, with candidate group `top`.
    /// Ancestors pass the visibility and opacity checks when `shown` and the layer rules when `drawn_layer`.
    /// Gives whether `n` holds or is an object that may need replacing, or `None` as in [`Instances::of`].
    fn find(&mut self, n: &'a Node, shown: bool, drawn_layer: bool, non_printing: bool, top: Option<NodeId>) -> Option<bool> {
        let shown = shows(n, shown);
        let drawn_layer = drawn_layer && on_page(n, non_printing);
        let mask_needs_symbol = |m: &vectorcraft_doc::OpacityMask| {
            if self.leave_out { !m.disabled && needs_symbol(&m.art, self.left) } else { holds(&m.art, self.left) }
        };
        if draws_with(n, self.left) || n.extras().mask.as_deref().is_some_and(mask_needs_symbol) {
            return self.drop_undrawn(n, drawn_layer);
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            return self.find_instance(n, symbol, shown, drawn_layer, top);
        }
        if self.keys.contains(&n.id) || !matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) {
            return self.find_whole(n, shown, drawn_layer, top);
        }
        if self.leave_out && self.steps.contains_key(&n.id) {
            return self.find_whole(n, shown, drawn_layer, top);
        }
        self.find_members(n, shown, drawn_layer, non_printing, top)
    }

    /// Check a holder whose children stay or leave together.
    fn find_whole(&mut self, n: &'a Node, shown: bool, drawn_layer: bool, top: Option<NodeId>) -> Option<bool> {
        let mut children = n.children().into_iter().flatten();
        if self.leave_out {
            return if children.any(|c| needs_symbol(c, self.left)) { self.drop_undrawn(n, drawn_layer) } else { Some(false) };
        }
        let mut holds_instance = false;
        let mut dropped = false;
        for c in children {
            instances(c, &mut |_| holds_instance = true);
            dropped |= holds(c, self.left);
        }
        if dropped {
            return self.drop_undrawn(n, drawn_layer);
        }
        Some(!self.keys.contains(&n.id) && shown && drawn_layer && holds_instance && self.record_retained(n, top))
    }

    /// Find instances in the children of a layer or group.
    fn find_members(&mut self, n: &'a Node, shown: bool, drawn_layer: bool, non_printing: bool, top: Option<NodeId>) -> Option<bool> {
        let draws_as_one = draws_as_one(n);
        let whole = draws_as_one || self.unread.contains(&n.id);
        let top = top.or((!n.is_layer() && whole).then_some(n.id));
        let start = self.retained.len();
        let targets_before = self.targets.len();
        let mut any = false;
        let non_printing = non_printing_in(n, non_printing);
        let around = self.around;
        self.around = around.within(n);
        for c in n.children().into_iter().flatten() {
            any |= self.find(c, shown, drawn_layer, non_printing, top)?;
        }
        self.around = around;
        // Without its clipping path, the group would be clipped by its next object.
        if n.clipping_path().is_some_and(|c| self.instances.found.contains_key(&c.id)) {
            return None;
        }
        if self.targets.len() > targets_before && top.is_none() && n.is_layer() && draws_as_one {
            return None;
        }
        if self.targets.contains(&n.id) {
            // Every retained object recorded in this group gets a stand-in.
            for index in self.retained.drain(start..) {
                if let Some(entry) = self.drawn.get_mut(index)
                    && let Drawn::Retained(node) = *entry
                {
                    *entry = Drawn::InTarget(node);
                }
            }
        }
        if any {
            self.instances.holders.insert(n.id);
        }
        Some(any)
    }

    /// Records that `n`, which holds an instance of the symbols left out in a blend, an opacity mask or
    /// other art that needs it, or uses one in an inline graphic or an effect, leaves the layers whole, in
    /// leave-out mode with its text slots. `None` when `n` is a layer. With page art, also `None` when `n` is
    /// on a layer the page draws and isn't hidden (at 0% opacity it can still knock out other art), when it
    /// holds a text slot or anything else the import has yet to put in place, or when type can wrap around it.
    fn drop_undrawn(&mut self, n: &Node, drawn_layer: bool) -> Option<bool> {
        let hidden = self.around.hidden || !n.visible;
        let shown = drawn_layer && !hidden;
        if n.is_layer() || (!self.leave_out && (shown || self.wraps_type(n) || self.waits(n))) {
            return None;
        }
        self.instances.hidden |= drawn_layer && hidden;
        self.instances.with_holder |= !shown;
        self.instances.shown_kinds.extend(shown.then_some(HOLDERS));
        self.instances.found.insert(n.id, None);
        if self.leave_out {
            self.instances.removed.add(n);
        }
        Some(true)
    }

    /// Does the holder contain art that still needs to be filled or replaced?
    fn waits(&self, n: &Node) -> bool {
        let mut waits = false;
        walk_with_masks(n, &mut |n| {
            waits |= self.keys.contains(&n.id) || self.unread.contains(&n.id) || ai::slot_of(n.name.as_deref()).is_some();
        });
        waits
    }

    /// Can type wrap around `n`, by the text wrap options of `n`, of an object in it or of a group around
    /// it? It wraps around visible art, at 0% opacity too.
    fn wraps_type(&self, n: &Node) -> bool {
        fn wraps(n: &Node) -> bool {
            n.visible && (n.extras().wrap.is_some() || n.children().is_some_and(|c| c.iter().any(|c| wraps(c))))
        }
        !self.around.hidden && ((n.visible && self.around.wrap) || wraps(n))
    }

    /// Records a dropped instance or a retained instance the page draws. In leave-out mode a dropped one
    /// leaves whether it draws or not. With page art, `None` for a dropped one that type
    /// can wrap around, whether it draws or not, and for one at 0% opacity whose shape is used
    /// ([`Around::uses_shape`]) on a layer the page draws.
    fn find_instance(&mut self, n: &'a Node, symbol: &str, shown: bool, drawn_layer: bool, top: Option<NodeId>) -> Option<bool> {
        let drawn = shown && drawn_layer;
        if !self.left.contains(symbol) {
            return Some(drawn && self.record_retained(n, top));
        }
        self.instances.hidden |= drawn_layer && !shown;
        if !self.leave_out && self.wraps_type(n) {
            return None;
        }
        if !drawn || self.leave_out {
            if !self.leave_out && drawn_layer && n.visible && !self.around.hidden && self.around.uses_shape(n) {
                return None;
            }
            self.instances.shown_kinds.extend(drawn.then_some(KIND));
            self.instances.found.insert(n.id, None);
            if self.leave_out {
                self.instances.removed.add(n);
            }
            return Some(true);
        }
        if self.unmeasured.contains(symbol) || n.extras().perspective.is_some() {
            return None;
        }
        self.drawn.push(Drawn::Dropped(n));
        let target = top.unwrap_or(n.id);
        if self.targets.insert(target) {
            self.instances.tops.push(target);
        }
        Some(true)
    }

    /// Records a retained object and gives whether its candidate group may need a stand-in for it.
    fn record_retained(&mut self, n: &'a Node, top: Option<NodeId>) -> bool {
        self.retained.push(self.drawn.len());
        self.drawn.push(Drawn::Retained(n));
        top.is_some()
    }

    /// Measures drawn objects in order for stand-ins and overlap checks.
    fn measure(&mut self) -> Option<()> {
        let bounds = |n: &Node| n.visual_bounds_with(&self.boxes).filter(|b| b.is_finite());
        for entry in &self.drawn {
            match *entry {
                Drawn::Dropped(n) => {
                    // An instance of art without a box is measured as a square the page doesn't draw.
                    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                        self.boxes.art_bounds(symbol)?;
                    }
                    self.instances.found.insert(n.id, Some(bounds(n).filter(|b| b.area() > 0.0)?));
                }
                Drawn::Retained(n) => self.instances.live.extend(bounds(n)),
                Drawn::InTarget(n) => {
                    if let Some(b) = bounds(n).filter(|b| b.area().is_finite() && b.area() > 0.0) {
                        self.instances.found.insert(n.id, Some(b));
                    }
                }
            }
        }
        Some(())
    }
}

/// Puts boxes in place of text slots and empty groups in place of art that doesn't show, preserving
/// child indices for instance overrides.
pub(super) fn box_slots(n: &mut Arc<Node>, boxes: &HashMap<NodeId, Rect>) {
    if shows(n, true) {
        box_members(n, boxes);
    } else {
        *n = Arc::new(Node::group(n.id, vec![]));
    }
}

/// Boxes the slots in `n`, which shows or serves as a clipping path, including their painted frames.
fn box_members(n: &mut Arc<Node>, boxes: &HashMap<NodeId, Rect>) {
    if let Some(r) = boxes.get(&n.id) {
        let mut bounds = *r;
        if !n.appearance.items.is_empty()
            && let Some(paint) = n.visual_bounds().filter(|b| b.is_finite())
        {
            bounds = bounds.union(paint);
        }
        *n = Arc::new(Node::path(n.id, shapes::rectangle(bounds), Appearance::default()));
        return;
    }
    // The clipping path of a clipping group clips the others, shown or not.
    let clip = if matches!(n.kind, NodeKind::Group { .. }) { n.clipping_path().map(|c| c.id) } else { None };
    if n.children().is_some_and(|c| !c.is_empty())
        && let Some(children) = Arc::make_mut(n).children_mut()
    {
        for c in children {
            if clip == Some(c.id) {
                box_members(c, boxes);
            } else {
                box_slots(c, boxes);
            }
        }
    }
}

/// The story and frame of each text slot in the art of the symbols `names` of `doc`.
fn frames_in(doc: &Document, names: &BTreeSet<String>) -> Vec<(u32, usize)> {
    let mut infos = vec![];
    for s in doc.symbols.iter().filter(|s| names.contains(&s.name)) {
        collect_slots(std::slice::from_ref(&s.art), true, &mut infos);
    }
    infos.iter().filter_map(|i| Some((i.story?, i.frame))).collect()
}

/// The symbols left out of a document, and what their instances leave on its layers.
#[derive(Default)]
pub(super) struct LeftOut {
    names: BTreeSet<String>,
    /// The story frames of discarded text slots.
    pub(super) frames: Vec<(u32, usize)>,
    /// The IDs removed from the layers and their saved art in leave-out mode.
    removed: HashSet<NodeId>,
    /// The replacement targets in order, with the boxes the page's art fills.
    targets: Vec<(NodeId, Rect)>,
    /// The targets with text slots of the layers in them, whose boxes don't hold that type yet.
    unfilled: HashSet<NodeId>,
    /// Each descendant's replacement target and whether a group clips it within that target.
    target_of: HashMap<NodeId, (NodeId, bool)>,
    live: Vec<Rect>,
    hidden: bool,
    with_holder: bool,
    masks_removed: bool,
    /// What left the layers though it shows, as the notes call it.
    shown_kinds: BTreeSet<&'static str>,
    outlined: bool,
}

impl LeftOut {
    /// The text slots' frames of the symbols `names`, for a file that opens without a page to take their
    /// art from. `None` when the page draws an instance of one or it is where [`Instances::of`] doesn't look.
    pub(super) fn alone(doc: &Document, names: &BTreeSet<String>, waiting: &Waiting<'_>) -> Option<Vec<(u32, usize)>> {
        Instances::of(doc, names, names, waiting)?;
        Some(frames_in(doc, names))
    }

    /// Takes the symbols `names`, which have the text slots `frames`, out of `doc`, with what it keeps by
    /// their names, and puts a box in place of each instance the page draws. The box is that
    /// of the symbol's art, whose text slots have theirs ([`box_slots`]) but in the symbols `unmeasured`. An
    /// error when the page's art can't stand for the instances.
    pub(super) fn take(
        doc: &mut Document,
        names: BTreeSet<String>,
        unmeasured: &BTreeSet<String>,
        mut frames: Vec<(u32, usize)>,
        waiting: &Waiting<'_>,
        outlined: bool,
    ) -> Result<Self, &'static str> {
        let Some(instances) = Instances::of(doc, &names, unmeasured, waiting) else { return Err(why(outlined)) };
        let mut target_of = HashMap::new();
        // The targets are disjoint. Record their descendants before stand-ins replace any subtrees.
        for &id in &instances.tops {
            let target = doc.node(id).ok_or_else(|| why(outlined))?;
            record_descendants(target, id, false, &mut target_of);
        }
        doc.symbols.retain(|s| !names.contains(&s.name));
        for name in &names {
            doc.set_symbol_registration(name, SymbolRegistration::CENTER);
            doc.clear_symbol_export_type(name);
        }
        doc.drop_broken_variants();
        if !instances.found.is_empty() || !instances.masks.is_empty() {
            instances.replace(&mut doc.layers);
            doc.drop_lookup_cache();
        }
        let mut targets = Vec::with_capacity(instances.tops.len());
        let mut unfilled = HashSet::new();
        for id in instances.tops {
            let target = doc.node(id).ok_or_else(|| why(outlined))?;
            let bounds = target.visual_bounds().filter(|b| b.area().is_finite() && b.area() > 0.0).ok_or_else(|| why(outlined))?;
            if holds_slot(target, 0) {
                unfilled.insert(id);
            }
            targets.push((id, bounds));
        }
        let Instances { live, hidden, with_holder, shown_kinds, mut removed, masks, .. } = instances;
        removed.finish(doc, waiting);
        if waiting.leave_out {
            frames.extend(removed.slots.into_iter().filter_map(|(id, frame)| removed.ids.contains(&id).then_some(frame)));
            frames.sort_unstable();
            frames.dedup();
        }
        let masks_removed = masks.iter().any(|id| !removed.ids.contains(id));
        Ok(Self {
            names,
            frames,
            removed: removed.ids,
            targets,
            unfilled,
            target_of,
            live,
            hidden,
            with_holder,
            shown_kinds,
            masks_removed,
            outlined,
        })
    }

    /// Does a hidden instance on a layer the page otherwise draws go with the symbols? The page's
    /// hidden type can be its type.
    pub(super) fn had_hidden(&self) -> bool {
        self.hidden
    }

    /// Add what left the layers though it shows to `kinds`, in a file that leaves out what isn't read.
    pub(super) fn name_shown(&self, kinds: &mut Option<BTreeSet<String>>) {
        if let Some(kinds) = kinds {
            kinds.extend(self.shown_kinds.iter().map(|kind| kind.to_string()));
        }
    }

    /// Clear pending text and saved art for objects that left the layers.
    pub(super) fn discard_removed(
        &self,
        infos: &mut Vec<super::slots::SlotInfo>,
        blends: &mut ai::TypedBlends,
        warped: &mut ai::WarpedType,
        envelopes: &mut Vec<(NodeId, Node)>,
    ) {
        if !self.removed.is_empty() {
            infos.retain(|info| !self.removed.contains(&info.id));
            blends.discard_removed(&self.removed);
            warped.discard_removed(&self.removed);
            envelopes.retain(|(id, _)| !self.removed.contains(id));
        }
    }

    /// Adds the objects that the page's art takes the place of ([`Instances::tops`]) to `unread`, each with
    /// the reasons of the unread objects in it, which leave the list, each reason once. Adds what the
    /// hidden layers miss to `hidden_unread`. Gives the note that names the symbols, if there are any.
    /// `page` has the page's text objects that show and its lone glyphs, and `elsewhere` the other boxes
    /// that placed objects can have there ([`ai::Structure::unread_elsewhere`]). An error when there is no
    /// page to take replacement art from, when visible text or a glyph straddles a target's box, or when a
    /// box of drawn art with retained instances is inside a target's box or overlaps it with positive
    /// area ([`meets`]). The targets with text slots in them are given to be compared once these are
    /// filled, with the boxes outside their target that descendants can have on the page. At most
    /// [`MAX_SLOTS`] replacement targets and [`MAX_PAIRS`] pairs are allowed.
    pub(super) fn settle(
        self,
        page: Option<[&Objects; 2]>,
        elsewhere: &[(NodeId, Rect)],
        unread: &mut Vec<(NodeId, Vec<String>)>,
        hidden_unread: &mut BTreeSet<String>,
    ) -> Result<(Option<String>, Unfilled), &'static str> {
        if self.names.is_empty() {
            return Ok((None, Unfilled::default()));
        }
        if self.targets.len() > MAX_SLOTS {
            return Err(SYMBOL_TYPE_PLACES);
        }
        let mut page_boxes = vec![];
        if !self.targets.is_empty() {
            let Some([shown, lone]) = page else { return Err(why(self.outlined)) };
            let compared = shown.len().saturating_add(lone.len()).saturating_add(self.live.len());
            if compared.saturating_mul(self.targets.len()) > MAX_PAIRS {
                return Err(SYMBOL_TYPE_PLACES);
            }
            let boxes: Vec<Rect> = self.targets.iter().filter(|(id, _)| !self.unfilled.contains(id)).map(|(_, b)| *b).collect();
            page_boxes.extend(shown.iter().chain(lone).filter_map(|o| extent(o)));
            if meets(&boxes, &page_boxes, &self.live) {
                return Err(why(self.outlined));
            }
        }
        // The other boxes of what no group clips in its target, with that target, but for those in the box
        // of a target without text slots.
        let boxes: HashMap<NodeId, Rect> = self.targets.iter().filter(|(id, _)| !self.unfilled.contains(id)).copied().collect();
        let others = elsewhere.iter().filter_map(|(id, other)| match self.target_of.get(id) {
            Some((target, false)) => Some((*target, *other)),
            _ => None,
        });
        let elsewhere = others.filter(|(target, other)| boxes.get(target).is_none_or(|b| !inside(*other, *b))).collect();
        if self.had_hidden() {
            hidden_unread.insert(KIND.into());
        }
        if self.with_holder {
            hidden_unread.insert(HOLDERS.into());
        }
        if self.masks_removed {
            hidden_unread.insert(MASKS.into());
        }
        let mut added: HashMap<NodeId, BTreeSet<String>> = HashMap::new();
        unread.retain_mut(|(id, kinds)| {
            let Some((target, _)) = self.target_of.get(id) else { return true };
            added.entry(*target).or_default().extend(std::mem::take(kinds));
            false
        });
        let known: HashMap<NodeId, usize> = unread.iter().enumerate().map(|(i, (id, _))| (*id, i)).collect();
        for (id, _) in self.targets {
            let mut more = added.remove(&id).unwrap_or_default();
            more.insert(KIND.into());
            if let Some((_, kinds)) = known.get(&id).and_then(|i| unread.get_mut(*i)) {
                kinds.iter().for_each(|k| _ = more.remove(k));
                kinds.extend(more);
            } else {
                unread.push((id, more.into_iter().collect()));
            }
        }
        let unfilled = Unfilled { targets: self.unfilled, page: page_boxes, live: self.live, elsewhere, outlined: self.outlined };
        Ok((Some(format!("{SYMBOLS_LEFT_OUT} ({})", few(self.names))), unfilled))
    }
}

/// The replacement targets whose boxes are known once the layers' text slots in them are filled, and the
/// boxes outside their targets where the page can draw placed files.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Unfilled {
    targets: HashSet<NodeId>,
    /// The boxes of the page's visible text objects and lone glyphs.
    page: Vec<Rect>,
    live: Vec<Rect>,
    /// The other boxes that objects in the targets can have on the page, each with its target: any of a
    /// target with text slots, and those outside of another target.
    elsewhere: Vec<(NodeId, Rect)>,
    outlined: bool,
}

impl Unfilled {
    /// Compares the boxes of the targets in `doc`, whose slots are filled, as [`LeftOut::settle`] does the
    /// others. It has counted their pairs. Gives the other boxes of objects that are outside of their
    /// targets: the page art in them must come in with the targets.
    pub(super) fn check(&self, doc: &Document) -> Result<Vec<Rect>, &'static str> {
        let by_target: HashMap<NodeId, Rect> = self.targets.iter().filter_map(|id| Some((*id, doc.node(*id)?.visual_bounds()?))).collect();
        let boxes: Vec<Rect> = by_target.values().copied().collect();
        if meets(&boxes, &self.page, &self.live) {
            return Err(why(self.outlined));
        }
        let outside = self.elsewhere.iter().filter(|(target, other)| by_target.get(target).is_none_or(|b| !inside(*other, *b)));
        Ok(outside.map(|(_, other)| *other).collect())
    }
}

/// Does a box of `page`, of visible text or a lone glyph, straddle one of `boxes`, or art of `live` meet one?
fn meets(boxes: &[Rect], page: &[Rect], live: &[Rect]) -> bool {
    let sticks_out = |r: &Rect| boxes.iter().any(|b| b.intersect(*r).area() > 0.0 && !inside(*r, *b));
    page.iter().any(sticks_out) || live.iter().any(|r| boxes.iter().any(|b| inside(*r, *b) || b.intersect(*r).area() > 0.0))
}

/// Adds what `n`, in `target`, holds to `target_of`, `clipped` when a group in the target clips it.
fn record_descendants(n: &Node, target: NodeId, clipped: bool, target_of: &mut HashMap<NodeId, (NodeId, bool)>) {
    // A clip group's visual box contains its first member's clipping region.
    let clipped = clipped || matches!(&n.kind, NodeKind::Group { clip: true, children } if !children.is_empty());
    for child in n.children().into_iter().flatten() {
        target_of.insert(child.id, (target, clipped));
        record_descendants(child, target, clipped, target_of);
    }
}

/// Why a file isn't read from its layers when symbols can't be left out alone, with type `outlined` or not.
pub(super) fn why(outlined: bool) -> &'static str {
    if outlined { TYPE_AS_OUTLINES } else { SYMBOL_TYPE_UNREAD }
}

#[cfg(test)]
mod tests {
    use vectorcraft_doc::{OpacityMask, PerspectiveAttachment, Symbol, SymbolOverride};

    use super::super::Affine;
    use super::*;

    fn waiting() -> Waiting<'static> {
        Waiting { art: vec![], keys: HashSet::new(), steps: HashMap::new(), unread: HashSet::new(), non_printing: false, leave_out: false }
    }

    fn square(doc: &mut Document) -> Node {
        Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default())
    }

    fn instance(doc: &mut Document, symbol: &str) -> Node {
        Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY })
    }

    fn add(doc: &mut Document, node: Node) {
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), usize::MAX, node).unwrap();
    }

    fn bad() -> BTreeSet<String> {
        BTreeSet::from(["Bad".to_string()])
    }

    fn with_bad_symbol() -> Document {
        let mut doc = Document::new(100.0, 100.0);
        let art = Arc::new(square(&mut doc));
        doc.symbols.push(Symbol { name: "Bad".into(), art, dynamic: false });
        doc
    }

    /// A document with the symbol Bad, a square, and an instance of it, `shown` or hidden, on its layer.
    fn with_an_instance(shown: bool) -> Document {
        let mut doc = with_bad_symbol();
        let mut placed = instance(&mut doc, "Bad");
        placed.visible = shown;
        add(&mut doc, placed);
        doc
    }

    fn taken(doc: &mut Document) -> Result<LeftOut, &'static str> {
        LeftOut::take(doc, bad(), &BTreeSet::new(), vec![], &waiting(), false)
    }

    fn wide_blend(doc: &mut Document) -> Node {
        let art = Arc::new(Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 20.0)), Appearance::default()));
        doc.symbols.push(Symbol { name: "Wide".into(), art, dynamic: false });
        let children = vec![Arc::new(instance(doc, "Wide")), Arc::new(instance(doc, "Wide"))];
        Node::new(doc.alloc_id(), NodeKind::Blend { children, spec: Default::default() })
    }

    /// The box of a faded group that the page's art stands for holds the art of the symbols that a blend in
    /// it shows.
    #[test]
    fn a_retained_blend_contributes_its_art_bounds_to_the_group_target() {
        let mut doc = with_bad_symbol();
        let dropped = instance(&mut doc, "Bad");
        let blend = wide_blend(&mut doc);
        let group_id = doc.alloc_id();
        let mut group = Node::group(group_id, vec![Arc::new(dropped), Arc::new(blend)]);
        group.opacity = 0.5;
        add(&mut doc, group);

        let left = taken(&mut doc).unwrap();
        assert_eq!(left.targets.len(), 1, "replacement targets: {:?}", left.targets);
        let (id, bounds) = left.targets[0];
        assert_eq!(id, group_id, "replacement target");
        let width = bounds.width();
        assert!(width >= 300.0, "group target width: {width}");
    }

    /// A blend that stays is compared with the page's art by the art of the symbols it shows.
    #[test]
    fn a_retained_blend_outside_a_target_contributes_one_live_box() {
        let mut doc = with_an_instance(true);
        let blend = wide_blend(&mut doc);
        add(&mut doc, blend);

        let left = taken(&mut doc).unwrap();
        assert_eq!(left.live.len(), 1, "live boxes: {:?}", left.live);
        let width = left.live[0].width();
        assert!(width >= 300.0, "live blend width: {width}");
    }

    /// The box of a faded group doesn't hold the type of a text slot in it before the slot is filled. The
    /// page's text and the art that stays are compared with the box that does.
    #[test]
    fn a_group_with_a_text_slot_is_compared_once_the_slot_is_filled() {
        let filled = Rect::new(0.0, 0.0, 60.0, 20.0);
        let within = Rect::new(10.0, 0.0, 50.0, 20.0);
        let cases = [
            ("text of the group", within, None, None),
            ("text past the type", Rect::new(10.0, 0.0, 90.0, 20.0), None, Some(SYMBOL_TYPE_UNREAD)),
            ("art that stays on the type", within, Some(Rect::new(50.0, 10.0, 90.0, 20.0)), Some(SYMBOL_TYPE_UNREAD)),
            ("art that stays apart", within, Some(Rect::new(70.0, 10.0, 90.0, 20.0)), None),
        ];
        for (what, text, live, error) in cases {
            let mut doc = with_bad_symbol();
            let dropped = instance(&mut doc, "Bad");
            let slot_id = doc.alloc_id();
            let mut slot = Node::group(slot_id, vec![]);
            slot.name = Some("\u{0}text0:0".into());
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(dropped), Arc::new(slot)]);
            group.opacity = 0.5;
            add(&mut doc, group);
            let mut left = taken(&mut doc).unwrap();
            left.live.extend(live);
            let shown = vec![Arc::new(Node::path(doc.alloc_id(), shapes::rectangle(text), Appearance::default()))];
            let page: [&Objects; 2] = [&[shown], &[]];
            let mut unread = vec![];
            let (_, unfilled) = left.settle(Some(page), &[], &mut unread, &mut BTreeSet::new()).unwrap();
            assert_eq!(unread.len(), 1, "{what}");
            *doc.node_mut(slot_id).unwrap() = Node::path(slot_id, shapes::rectangle(filled), Appearance::default());
            assert_eq!(unfilled.check(&doc).err(), error, "{what}");
        }
    }

    /// The other box an object can have on the page is compared with its group's once the group's text slot
    /// is filled too.
    #[test]
    fn the_other_box_of_an_object_beside_a_text_slot_is_compared_once_the_slot_is_filled() {
        let filled = Rect::new(0.0, 0.0, 60.0, 20.0);
        let outside = Rect::new(70.0, 5.0, 80.0, 15.0);
        for (other, given) in [(Rect::new(40.0, 5.0, 50.0, 15.0), vec![]), (outside, vec![outside])] {
            let mut doc = with_bad_symbol();
            let (dropped, placed) = (instance(&mut doc, "Bad"), square(&mut doc));
            let placed_id = placed.id;
            let slot_id = doc.alloc_id();
            let mut slot = Node::group(slot_id, vec![]);
            slot.name = Some("\u{0}text0:0".into());
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(dropped), Arc::new(placed), Arc::new(slot)]);
            group.opacity = 0.5;
            add(&mut doc, group);
            let left = taken(&mut doc).unwrap();
            let none: &Objects = &[];
            let (_, unfilled) = left.settle(Some([none, none]), &[(placed_id, other)], &mut vec![], &mut BTreeSet::new()).unwrap();
            *doc.node_mut(slot_id).unwrap() = Node::path(slot_id, shapes::rectangle(filled), Appearance::default());
            assert_eq!(unfilled.check(&doc), Ok(given), "{other:?}");
        }
    }

    /// The page's art stands for an instance on a plain layer. It doesn't on a layer that changes how its
    /// art draws, or for one in perspective, in a blend or in an opacity mask.
    #[test]
    fn an_instance_the_page_art_cannot_stand_for_turns_the_layers_down() {
        type Case = (&'static str, fn(&mut Document), bool);
        let cases: [Case; _] = [
            ("a plain layer", |_| {}, true),
            ("a faded layer", |doc| Arc::make_mut(&mut doc.layers[0]).opacity = 0.5, false),
            ("a blended layer", |doc| Arc::make_mut(&mut doc.layers[0]).blend = BlendMode::Multiply, false),
            (
                "a clipping layer",
                |doc| {
                    let NodeKind::Layer { clip, .. } = &mut Arc::make_mut(&mut doc.layers[0]).kind else { panic!("a layer") };
                    *clip = true;
                },
                false,
            ),
            (
                "a masked layer",
                |doc| {
                    let mask = OpacityMask::new(square(doc), true);
                    Arc::make_mut(&mut doc.layers[0]).extras_mut().mask = Some(Box::new(mask));
                },
                false,
            ),
            (
                "an opacity mask",
                |doc| {
                    let mask = OpacityMask::new(instance(doc, "Bad"), true);
                    let mut masked = square(doc);
                    masked.extras_mut().mask = Some(Box::new(mask));
                    add(doc, masked);
                },
                false,
            ),
            (
                "a blend",
                |doc| {
                    let children = vec![Arc::new(instance(doc, "Bad")), Arc::new(square(doc))];
                    let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children, spec: Default::default() });
                    add(doc, blend);
                },
                false,
            ),
            (
                "perspective",
                |doc| {
                    let mut placed = instance(doc, "Bad");
                    placed.extras_mut().perspective = Some(Box::new(PerspectiveAttachment::default()));
                    add(doc, placed);
                },
                false,
            ),
        ];
        for (what, change, stands) in cases {
            let mut doc = with_an_instance(true);
            change(&mut doc);
            let left = taken(&mut doc);
            assert_eq!(left.as_ref().err().copied(), (!stands).then_some(SYMBOL_TYPE_UNREAD), "{what}");
            assert_eq!(left.map_or(0, |l| l.targets.len()), usize::from(stands), "{what}");
        }
    }

    /// A hidden instance goes from a faded layer too, and is told as hidden art that isn't read. Without a
    /// page, a file can leave out a symbol with such an instance, and not one whose instance shows.
    #[test]
    fn a_hidden_instance_needs_no_page_art() {
        let mut doc = with_an_instance(false);
        assert_eq!(LeftOut::alone(&doc, &bad(), &waiting()), Some(vec![]));
        assert_eq!(LeftOut::alone(&with_an_instance(true), &bad(), &waiting()), None);
        Arc::make_mut(&mut doc.layers[0]).opacity = 0.5;
        let left = taken(&mut doc).unwrap();
        assert_eq!((left.targets.len(), left.had_hidden()), (0, true));
        assert_eq!((doc.symbols.len(), doc.layers[0].children().map(Vec::len)), (0, Some(0)));
        let (mut unread, mut hidden) = (vec![], BTreeSet::new());
        left.settle(None, &[], &mut unread, &mut hidden).unwrap();
        assert_eq!((unread, hidden), (vec![], BTreeSet::from([KIND.to_string()])));
    }

    /// A blend or a masked object the page doesn't draw goes whole with the instance it holds, and is told
    /// as hidden art that isn't read. One that the page draws, a masked layer, one that waits for type or
    /// is unread, a clipping path, one at 0% opacity and one that type wraps around turn the layers down.
    #[test]
    fn an_undrawn_blend_or_masked_object_goes_with_its_instance() {
        let blend = |doc: &mut Document| {
            let children = vec![Arc::new(instance(doc, "Bad")), Arc::new(square(doc))];
            Node::new(doc.alloc_id(), NodeKind::Blend { children, spec: Default::default() })
        };
        let masked = |doc: &mut Document| {
            let mask = OpacityMask::new(instance(doc, "Bad"), true);
            let mut masked = square(doc);
            masked.extras_mut().mask = Some(Box::new(mask));
            masked
        };
        type Make<'a> = &'a dyn Fn(&mut Document) -> Node;
        let makes: [(&str, Make<'_>); 2] = [("a blend", &blend), ("a masked object", &masked)];
        for (what, make) in makes {
            // Hidden itself, in a hidden group, or on a layer that doesn't print.
            for case in ["itself", "group", "layer", "shown", "slot", "unread", "key", "clipping", "clear", "wrap"] {
                let mut doc = with_bad_symbol();
                let stays = square(&mut doc);
                let stays_id = stays.id;
                let mut holder = make(&mut doc);
                holder.visible = matches!(case, "group" | "layer" | "shown" | "clear" | "wrap");
                let mut waiting = waiting();
                match case {
                    "slot" => holder.name = Some("\u{0}text0:0".into()),
                    "clear" => holder.opacity = 0.0,
                    // On a layer that doesn't print.
                    "wrap" => holder.extras_mut().wrap = Some(Default::default()),
                    "unread" => _ = waiting.unread.insert(holder.id),
                    "key" => _ = waiting.keys.insert(holder.id),
                    _ => {}
                }
                let mut members = vec![Arc::new(stays), Arc::new(holder)];
                if case == "clipping" {
                    members.reverse();
                }
                let mut group = Node::new(doc.alloc_id(), NodeKind::Group { children: members, clip: case == "clipping" });
                group.visible = case != "group";
                let group_id = group.id;
                add(&mut doc, group);
                if matches!(case, "layer" | "wrap") {
                    let NodeKind::Layer { printable, .. } = &mut Arc::make_mut(&mut doc.layers[0]).kind else { panic!("a layer") };
                    *printable = false;
                }
                let left = LeftOut::take(&mut doc, bad(), &BTreeSet::new(), vec![], &waiting, false);
                if !matches!(case, "itself" | "group" | "layer") {
                    assert_eq!(left.err(), Some(SYMBOL_TYPE_UNREAD), "{what}, {case}");
                    continue;
                }
                let left = left.unwrap_or_else(|e| panic!("{what}, {case}: {e}"));
                // The page's hidden type isn't that of a layer the page doesn't draw.
                assert_eq!((left.targets.len(), left.had_hidden(), doc.symbols.len()), (0, case != "layer", 0), "{what}, {case}");
                let mut hidden = BTreeSet::new();
                left.settle(None, &[], &mut vec![], &mut hidden).unwrap();
                let mut told = BTreeSet::from([HOLDERS.to_string()]);
                if case != "layer" {
                    told.insert(KIND.into());
                }
                assert_eq!(hidden, told, "{what}, {case}");
                let ids: Vec<NodeId> = doc.node(group_id).unwrap().children().unwrap().iter().map(|n| n.id).collect();
                assert_eq!(ids, [stays_id], "{what}, {case}");
            }
        }
        // Type wraps around an instance at 0% opacity by its own options or its group's, unless the group
        // is hidden.
        for (own, visible) in [(true, true), (false, true), (true, false), (false, false)] {
            let mut doc = with_bad_symbol();
            let mut clear = instance(&mut doc, "Bad");
            clear.opacity = 0.0;
            clear.extras_mut().wrap = own.then(Default::default);
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(clear)]);
            group.visible = visible;
            group.extras_mut().wrap = (!own).then(Default::default);
            add(&mut doc, group);
            assert_eq!(taken(&mut doc).err(), visible.then_some(SYMBOL_TYPE_UNREAD), "own options: {own}, visible: {visible}");
        }
        let mut doc = with_bad_symbol();
        let mask = OpacityMask::new(instance(&mut doc, "Bad"), true);
        let layer = Arc::make_mut(&mut doc.layers[0]);
        layer.visible = false;
        layer.extras_mut().mask = Some(Box::new(mask));
        assert_eq!(taken(&mut doc).err(), Some(SYMBOL_TYPE_UNREAD), "a masked layer");
    }

    /// For a file without a page, an instance that shows leaves the layers, also where type wraps around
    /// it, and so does a masked object that shows and holds one, which is told apart from hidden art.
    #[test]
    fn what_shows_leaves_the_layers_without_a_page() {
        let mut doc = with_an_instance(true);
        let mut wrapped = instance(&mut doc, "Bad");
        wrapped.extras_mut().wrap = Some(Default::default());
        add(&mut doc, wrapped);
        let stays = square(&mut doc);
        let stays_id = stays.id;
        add(&mut doc, stays);
        let mask = OpacityMask::new(instance(&mut doc, "Bad"), true);
        let mut masked = square(&mut doc);
        masked.extras_mut().mask = Some(Box::new(mask));
        add(&mut doc, masked);

        let left = LeftOut::take(&mut doc, bad(), &bad(), vec![], &waiting().leaving_out(true), false).unwrap();
        let ids: Vec<NodeId> = doc.layers[0].children().unwrap().iter().map(|n| n.id).collect();
        assert_eq!(ids, [stays_id]);
        assert_eq!(left.shown_kinds, BTreeSet::from([KIND, HOLDERS]));
        let (mut unread, mut hidden) = (vec![], BTreeSet::new());
        let (note, _) = left.settle(None, &[], &mut unread, &mut hidden).unwrap();
        assert!(note.is_some_and(|n| n.ends_with("(Bad)")));
        assert_eq!((unread, hidden), (vec![], BTreeSet::new()));
    }

    #[test]
    fn dropped_holders_take_their_text_slots_and_saved_art() {
        let mut doc = with_bad_symbol();
        let slot = |doc: &mut Document, frame| {
            let mut n = Node::group(doc.alloc_id(), vec![]);
            n.name = Some(format!("\u{0}text7:{frame}"));
            n
        };
        let key_slot = slot(&mut doc, 0);
        let key_slot_id = key_slot.id;
        let mut keys = Node::group(doc.alloc_id(), vec![Arc::new(key_slot)]);
        keys.visible = false;
        let keys_id = keys.id;
        let bad_step = instance(&mut doc, "Bad");
        let steps = Node::group(doc.alloc_id(), vec![Arc::new(bad_step)]);
        let steps_id = steps.id;
        add(&mut doc, keys);
        add(&mut doc, steps);

        let mut masked = slot(&mut doc, 1);
        let masked_id = masked.id;
        let mask_art = vec![Arc::new(instance(&mut doc, "Bad")), Arc::new(slot(&mut doc, 2))];
        let mask = Node::group(doc.alloc_id(), mask_art);
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
        add(&mut doc, masked);
        let stays = slot(&mut doc, 3);
        let stays_id = stays.id;
        add(&mut doc, stays);

        let mut infos = vec![];
        collect_slots(&doc.layers, true, &mut infos);
        infos.iter_mut().find(|info| info.id == key_slot_id).unwrap().key = true;
        let mut envelopes = vec![(masked_id, square(&mut doc)), (stays_id, square(&mut doc))];
        let mut warped = ai::WarpedType::unchecked(vec![(key_slot_id, square(&mut doc)), (stays_id, square(&mut doc))]);
        let mut blends = ai::TypedBlends::default();
        let mut waiting = Waiting::new(&envelopes, &warped, &blends, &[], None).leaving_out(true);
        waiting.keys.insert(keys_id);
        waiting.steps.insert(steps_id, keys_id);

        assert_eq!(taken(&mut doc.clone()).err(), Some(SYMBOL_TYPE_UNREAD));
        let left = LeftOut::take(&mut doc, bad(), &bad(), vec![], &waiting, false).unwrap();
        left.discard_removed(&mut infos, &mut blends, &mut warped, &mut envelopes);
        assert_eq!(left.frames, [(7, 0), (7, 1), (7, 2)]);
        assert_eq!(left.shown_kinds, BTreeSet::from([HOLDERS]));
        assert_eq!(doc.layers[0].children().unwrap().iter().map(|n| n.id).collect::<Vec<_>>(), [stays_id]);
        assert_eq!(infos.iter().map(|i| i.id).collect::<Vec<_>>(), [stays_id]);
        assert_eq!(envelopes.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [stays_id]);
        assert_eq!(warped.owned_art(true).map(|(id, _)| id).collect::<Vec<_>>(), [stays_id]);
    }

    /// A waiting blend cannot leave out a key group that clips other art.
    #[test]
    fn a_waiting_blend_with_clipping_keys_cannot_be_left_out() {
        let mut doc = with_bad_symbol();
        let mut keys = Node::group(doc.alloc_id(), vec![Arc::new(square(&mut doc))]);
        keys.set_clipping_path(true);
        let keys_id = keys.id;
        let stays = Arc::new(square(&mut doc));
        let clip = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(keys), stays], clip: true });
        add(&mut doc, clip);

        let steps = Node::group(doc.alloc_id(), vec![Arc::new(instance(&mut doc, "Bad"))]);
        let steps_id = steps.id;
        add(&mut doc, steps);
        let mut waiting = waiting().leaving_out(true);
        waiting.keys.insert(keys_id);
        waiting.steps.insert(steps_id, keys_id);

        assert_eq!(LeftOut::take(&mut doc, bad(), &bad(), vec![], &waiting, false).err(), Some(SYMBOL_TYPE_UNREAD));
    }

    /// A symbol used by saved envelope art cannot be left out.
    #[test]
    fn a_symbol_in_saved_envelope_art_cannot_be_left_out() {
        let mut doc = with_bad_symbol();
        let owner = square(&mut doc);
        let envelopes = [(owner.id, instance(&mut doc, "Bad"))];
        add(&mut doc, owner);
        let warped = ai::WarpedType::default();
        let waiting = Waiting::new(&envelopes, &warped, &ai::TypedBlends::default(), &[], None).leaving_out(true);

        assert_eq!(LeftOut::take(&mut doc, bad(), &bad(), vec![], &waiting, false).err(), Some(SYMBOL_TYPE_UNREAD));
    }

    #[test]
    fn a_disabled_mask_leaves_without_its_object() {
        let mut doc = with_bad_symbol();
        let mut masked = square(&mut doc);
        let mut mask = OpacityMask::new(instance(&mut doc, "Bad"), true);
        mask.disabled = true;
        masked.extras_mut().mask = Some(Box::new(mask));
        let masked_id = masked.id;
        add(&mut doc, masked);

        assert_eq!(taken(&mut doc.clone()).err(), Some(SYMBOL_TYPE_UNREAD));
        let left = LeftOut::take(&mut doc, bad(), &bad(), vec![], &waiting().leaving_out(true), false).unwrap();
        assert!(doc.node(masked_id).unwrap().extras().mask.is_none());
        assert!(left.shown_kinds.is_empty());
        let mut hidden = BTreeSet::new();
        left.settle(None, &[], &mut vec![], &mut hidden).unwrap();
        assert_eq!(hidden, BTreeSet::from([MASKS.to_string()]));
    }

    #[test]
    fn visible_instances_and_holders_count_with_print_off() {
        for (layer_visible, art_visible) in [(true, true), (false, true), (true, false)] {
            let mut doc = with_an_instance(art_visible);
            let mut masked = square(&mut doc);
            masked.visible = art_visible;
            masked.extras_mut().mask = Some(Box::new(OpacityMask::new(instance(&mut doc, "Bad"), true)));
            add(&mut doc, masked);
            let layer = Arc::make_mut(&mut doc.layers[0]);
            layer.visible = layer_visible;
            let NodeKind::Layer { printable, .. } = &mut layer.kind else { panic!("a layer") };
            *printable = false;

            let left = LeftOut::take(&mut doc, bad(), &bad(), vec![], &waiting().leaving_out(true), false).unwrap();
            let expected = if layer_visible && art_visible { BTreeSet::from([KIND, HOLDERS]) } else { BTreeSet::new() };
            assert_eq!(left.shown_kinds, expected, "layer visible {layer_visible}, art visible {art_visible}");
            assert!(doc.layers[0].children().unwrap().is_empty());
        }
    }

    /// An instance that sets the opacity of its symbol's art can show what is at 0% opacity there.
    #[test]
    fn an_opacity_override_shows_the_instances_in_the_symbols_art() {
        for opacity in [None, Some(1.0)] {
            let mut doc = with_an_instance(false);
            let mut clear = instance(&mut doc, "Bad");
            clear.opacity = 0.0;
            let art = Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(clear)]));
            doc.symbols.push(Symbol { name: "Outer".into(), art, dynamic: true });
            let mut outer = instance(&mut doc, "Outer");
            outer.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![0], opacity, ..SymbolOverride::default() }];
            add(&mut doc, outer);
            let shown = shown_symbols(&doc, &waiting());
            let names: BTreeSet<&str> = shown.keys().map(String::as_str).collect();
            let expected = if opacity.is_some() { BTreeSet::from(["Bad", "Outer"]) } else { BTreeSet::from(["Outer"]) };
            assert_eq!(names, expected, "{opacity:?}");
            assert_eq!(shown["Outer"].iter().any(|look| look.raises_opacity(&doc.symbols[1].art)), opacity.is_some(), "{opacity:?}");
        }
    }

    /// An instance that sets its symbol's art to no opacity shows none of the symbols in it, and of two
    /// overrides of one object the last counts.
    #[test]
    fn an_override_to_no_opacity_hides_the_instances_in_the_symbols_art() {
        for (opacities, shows) in [(vec![0.0], false), (vec![1.0, 0.0], false), (vec![0.0, 1.0], true)] {
            let mut doc = with_an_instance(false);
            let held = instance(&mut doc, "Bad");
            let art = Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(held)]));
            doc.symbols.push(Symbol { name: "Outer".into(), art, dynamic: true });
            let mut outer = instance(&mut doc, "Outer");
            outer.extras_mut().symbol_overrides =
                opacities.iter().map(|o| SymbolOverride { path: vec![0], opacity: Some(*o), ..SymbolOverride::default() }).collect();
            add(&mut doc, outer);
            assert_eq!(shown_symbols(&doc, &waiting()).contains_key("Bad"), shows, "{opacities:?}");
        }
    }

    /// Type whose fill an instance removes stays painted when a group or layer paints its members.
    #[test]
    fn type_without_paint_draws_in_a_group_with_a_paint() {
        use vectorcraft_color::{Color, Paint};
        let black = || Paint::solid(Color::BLACK);
        let unfilled = SymbolOverride { path: vec![0], fill: Some(Paint::None), ..SymbolOverride::default() };
        let filled = SymbolOverride { fill: Some(black()), ..SymbolOverride::default() };
        let sibling_filled = SymbolOverride { path: vec![1], ..filled.clone() };
        let group_unfilled = SymbolOverride { fill: Some(Paint::None), ..SymbolOverride::default() };
        for (what, layer, own_fill, overrides, set) in [
            ("a plain group", false, false, vec![unfilled.clone()], [Some(false), None]),
            ("a painted group", false, true, vec![unfilled.clone()], [None, None]),
            ("a group an override paints", false, false, vec![unfilled.clone(), filled.clone()], [None, None]),
            ("a layer an override paints", true, false, vec![unfilled.clone(), filled.clone()], [None, None]),
            ("a painted sibling group", false, false, vec![unfilled.clone(), sibling_filled], [Some(false), None]),
            ("a painted group whose override removes its paint", false, true, vec![unfilled.clone(), group_unfilled.clone()], [Some(false), None]),
            ("a group whose override removes paint", false, false, vec![unfilled, filled, group_unfilled], [Some(false), None]),
        ] {
            let mut doc = Document::new(100.0, 100.0);
            let mut slot = Node::group(doc.alloc_id(), vec![]);
            slot.name = Some("\u{0}text0:0".into());
            let id = slot.id;
            let sibling = Node::group(doc.alloc_id(), vec![]);
            let children = vec![Arc::new(slot), Arc::new(sibling)];
            let mut art = if layer {
                let mut layer = Node::layer(doc.alloc_id(), "Layer", vectorcraft_doc::LayerColor::Preset(0));
                *layer.children_mut().unwrap() = children;
                layer
            } else {
                Node::group(doc.alloc_id(), children)
            };
            if own_fill {
                art.appearance = Appearance::basic(black(), Paint::None, 1.0).into();
            }
            assert_eq!(Look::of(&art, &overrides).paints(id), set, "{what}");
        }
    }

    /// An instance that removes a group's paint changes its topmost fill and its topmost stroke alone.
    #[test]
    fn a_group_keeps_the_paints_that_an_instance_does_not_change() {
        use vectorcraft_color::{Color, Paint};
        let black = || Paint::solid(Color::BLACK);
        let mut n = Node::group(vectorcraft_doc::NodeId(1), vec![]);
        n.appearance = Appearance::basic(black(), black(), 1.0).into();
        for (set, kept) in [([None, None], true), ([Some(false), None], true), ([None, Some(false)], true), ([Some(false); 2], false)] {
            assert_eq!(keeps_paint(&n, set), kept, "{set:?}");
        }
        let fill = n.appearance.items[0].clone();
        n.appearance.items.insert(0, fill);
        assert!(keeps_paint(&n, [Some(false); 2]), "the fill below the topmost one");
    }

    /// Each look is searched once. Past the budget, looks that raise opacity share a look that shows
    /// everything visible, and looks that lower opacity share the default look.
    #[test]
    fn looks_past_the_budget_count_as_showing_everything() {
        for (before, after, raises) in [(0.0, 1.0, true), (1.0, 0.0, false)] {
            let mut doc = Document::new(100.0, 100.0);
            let kids = (0..4)
                .map(|_| {
                    let mut child = square(&mut doc);
                    child.opacity = before;
                    Arc::new(child)
                })
                .collect();
            let art = Arc::new(Node::group(doc.alloc_id(), kids));
            doc.symbols.push(Symbol { name: "Four".into(), art, dynamic: true });
            for at in [0, 1, 2, 3, 0, 1, 2, 3] {
                let mut placed = instance(&mut doc, "Four");
                placed.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![at], opacity: Some(after), ..SymbolOverride::default() }];
                add(&mut doc, placed);
            }
            // The symbol's art is five objects.
            for (budget, looks, fallback) in [(20, 4, 0), (19, 4, 1), (4, 1, 1)] {
                let shown = looks_within(&doc, &waiting(), budget);
                let four = &shown["Four"];
                let everything = four.iter().filter(|l| l.any_opacity).count();
                let defaults = four.iter().filter(|l| **l == Look::default()).count();
                let expected = if raises { (looks, fallback, 0) } else { (looks, 0, fallback) };
                assert_eq!((four.len(), everything, defaults), expected, "{budget}, {before} to {after}");
            }
        }
    }

    /// A look gives a paint to the objects that the instance paints alone. Past the budget, looks that give
    /// one share a look that gives it to every object.
    #[test]
    fn looks_that_give_a_paint_give_it_to_every_object_past_the_budget() {
        use vectorcraft_color::{Color, Paint};
        let mut doc = Document::new(100.0, 100.0);
        let parts = [(); 2].map(|()| Node::group(doc.alloc_id(), vec![]));
        let ids = [parts[0].id, parts[1].id];
        let art = Arc::new(Node::group(doc.alloc_id(), parts.map(Arc::new).to_vec()));
        doc.symbols.push(Symbol { name: "Two".into(), art, dynamic: true });
        for at in [0, 1] {
            let mut placed = instance(&mut doc, "Two");
            let fill = Some(Paint::solid(Color::BLACK));
            placed.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![at], fill, ..SymbolOverride::default() }];
            add(&mut doc, placed);
        }
        // The symbol's art is three objects.
        for (budget, expected) in [(6, vec![[false, true], [true, false]]), (0, vec![[true, true]])] {
            let shown = looks_within(&doc, &waiting(), budget);
            let mut given: Vec<[bool; 2]> = shown["Two"].iter().map(|look| ids.map(|id| look.gives_paint(id))).collect();
            given.sort_unstable();
            assert_eq!(given, expected, "{budget}");
        }
    }

    /// The page's art stands for a group once, which has the reasons of the unread objects in it, each
    /// once, with its own and that of the symbol left out. An unread object outside keeps its place.
    #[test]
    fn a_group_with_a_symbol_left_out_takes_the_reasons_of_the_unread_objects_in_it() {
        type Case = (&'static str, fn(&mut Node), bool);
        let clip = |group: &mut Node| {
            let NodeKind::Group { clip, .. } = &mut group.kind else { panic!("a group") };
            *clip = true;
        };
        let cases: [Case; _] = [
            ("clipping", clip, false),
            ("faded", |group| group.opacity = 0.5, false),
            ("blended", |group| group.blend = BlendMode::Multiply, false),
            ("unread itself", |_| {}, true),
        ];
        let reasons = |kinds: &[&str]| kinds.iter().map(|k| (*k).to_string()).collect::<Vec<_>>();
        for (what, change, listed) in cases {
            let mut doc = with_bad_symbol();
            let (dropped, one, two, deep, outside) =
                (instance(&mut doc, "Bad"), square(&mut doc), square(&mut doc), square(&mut doc), square(&mut doc));
            let ids = [&one, &two, &deep, &outside].map(|n| n.id);
            let nested = Node::group(doc.alloc_id(), vec![Arc::new(deep)]);
            let mut group = Node::group(doc.alloc_id(), [one, dropped, two, nested].map(Arc::new).to_vec());
            change(&mut group);
            let group_id = group.id;
            add(&mut doc, outside);
            add(&mut doc, group);

            let mut unread = vec![
                (ids[0], reasons(&["pattern fills"])),
                (ids[3], reasons(&["meshes"])),
                (ids[1], reasons(&["pattern fills", "meshes"])),
                (ids[2], reasons(&["charts"])),
            ];
            if listed {
                unread.push((group_id, reasons(&["meshes"])));
            }
            let waiting = Waiting { unread: unread.iter().map(|(id, _)| *id).collect(), ..waiting() };
            let left = LeftOut::take(&mut doc, bad(), &BTreeSet::new(), vec![], &waiting, false).unwrap();
            let none: &Objects = &[];
            // The other boxes of an object in the group are in the group's, and that of one outside is anywhere.
            let elsewhere = [(ids[0], Rect::new(5.0, 5.0, 10.0, 10.0)), (ids[3], Rect::new(50.0, 50.0, 60.0, 60.0))];
            left.settle(Some([none, none]), &elsewhere, &mut unread, &mut BTreeSet::new()).unwrap();
            let merged = if listed { ["meshes", "charts", "pattern fills", KIND] } else { ["charts", "meshes", "pattern fills", KIND] };
            assert_eq!(unread, [(ids[3], reasons(&["meshes"])), (group_id, reasons(&merged))], "{what}");
        }
    }

    /// Where the page can draw a placed file of a group outside of the group's box, that other box is given,
    /// as the page art in it must come in with the group. A box inside the group's isn't.
    #[test]
    fn the_box_outside_its_group_that_a_placed_file_can_be_drawn_in_is_given() {
        let (group, object) = (NodeId(1), NodeId(2));
        let reaching_out = Rect::new(10.0, 10.0, 30.0, 30.0);
        for (other, given) in [(reaching_out, vec![reaching_out]), (Rect::new(5.0, 5.0, 15.0, 15.0), vec![])] {
            let left = LeftOut {
                names: bad(),
                targets: vec![(group, Rect::new(0.0, 0.0, 20.0, 20.0))],
                target_of: HashMap::from([(object, (group, false))]),
                ..LeftOut::default()
            };
            let none: &Objects = &[];
            let mut unread = vec![(object, vec!["placed files".to_string()])];
            let (_, unfilled) = left.settle(Some([none, none]), &[(object, other)], &mut unread, &mut BTreeSet::new()).unwrap();
            assert_eq!(unfilled.check(&with_bad_symbol()), Ok(given), "{other:?}");
            assert_eq!(unread, [(group, vec!["placed files".to_string(), KIND.to_string()])], "{other:?}");
        }
    }

    #[test]
    fn a_descendants_other_box_counts_unless_a_group_in_its_target_clips_it() {
        for (target_clips, nested_clips) in [(false, false), (true, false), (false, true)] {
            let mut doc = with_bad_symbol();
            let placed = square(&mut doc);
            let placed_id = placed.id;
            let elsewhere = [(placed_id, Rect::new(50.0, 50.0, 60.0, 60.0))];
            let group = |doc: &mut Document, clip, members: Vec<Arc<Node>>| {
                let mut path = square(doc);
                path.set_clipping_path(clip);
                let children = std::iter::once(Arc::new(path)).chain(members).collect();
                Node::new(doc.alloc_id(), NodeKind::Group { children, clip })
            };
            let nested = group(&mut doc, nested_clips, vec![Arc::new(placed)]);
            let dropped = instance(&mut doc, "Bad");
            let target = group(&mut doc, target_clips, vec![Arc::new(nested), Arc::new(dropped)]);
            let target_id = target.id;
            let listed = vec![(target_id, vec!["meshes".to_string()]), (placed_id, vec!["placed files".to_string()])];
            let waiting = Waiting { unread: listed.iter().map(|(id, _)| *id).collect(), ..waiting() };
            add(&mut doc, target);

            let left = LeftOut::take(&mut doc, bad(), &BTreeSet::new(), vec![], &waiting, false).unwrap();
            let none: &Objects = &[];
            let mut unread = listed;
            let (note, unfilled) = left.settle(Some([none, none]), &elsewhere, &mut unread, &mut BTreeSet::new()).unwrap();
            assert!(note.is_some());
            assert_eq!(unread, [(target_id, vec!["meshes".to_string(), "placed files".to_string(), KIND.to_string()])]);
            let given = if target_clips || nested_clips { vec![] } else { vec![elsewhere[0].1] };
            assert_eq!(unfilled.check(&doc), Ok(given), "{target_clips} {nested_clips}");
        }
    }

    /// The classic extrude effect with the symbol Bad on one of its faces.
    fn mapped() -> Vec<vectorcraft_doc::Effect> {
        let params = serde_json::json!({"mapArt": [{"surface": 1, "symbol": "Bad"}]});
        vec![vectorcraft_doc::Effect { id: "threeD.classicExtrude".into(), params, visible: true }]
    }

    /// A pattern tile, art that waits, a graphic style, an effect of a shown object and an inline graphic can
    /// each use a symbol left out, and turn the layers down. An object that the page doesn't draw goes whole
    /// with the symbol its effect uses.
    #[test]
    fn a_use_outside_the_layers_instances_turns_the_layers_down() {
        let with_effect = |doc: &mut Document, visible: bool| {
            let mut solid = square(doc);
            solid.appearance.effects = mapped();
            solid.visible = visible;
            add(doc, solid);
        };
        type Case<'a> = (&'a str, &'a dyn Fn(&mut Document), bool);
        let cases: [Case<'_>; 6] = [
            ("no other use", &|_| {}, true),
            (
                "a pattern tile",
                &|doc| {
                    let tile = Arc::new(instance(doc, "Bad"));
                    doc.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![tile]));
                },
                false,
            ),
            (
                "a graphic style",
                &|doc| {
                    let look = Appearance { effects: mapped(), ..Appearance::default() };
                    doc.graphic_styles.push(GraphicStyle::new("Solid", look));
                },
                false,
            ),
            ("an effect", &|doc| with_effect(doc, true), false),
            ("a hidden object's effect", &|doc| with_effect(doc, false), true),
            (
                "an inline graphic",
                &|doc| {
                    let mut t = TextObject::point(craft_geom::Point::new(0.0, 0.0), "x", Default::default());
                    t.runs[0].inline = Some(vectorcraft_doc::InlineArt::new("Bad"));
                    let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
                    add(doc, text);
                },
                false,
            ),
        ];
        for (what, change, stays) in cases {
            let mut doc = with_an_instance(true);
            change(&mut doc);
            let left = taken(&mut doc);
            assert_eq!(left.as_ref().err().copied(), (!stays).then_some(SYMBOL_TYPE_UNREAD), "{what}");
            assert_eq!(left.map_or(0, |l| l.targets.len()), usize::from(stays), "{what}");
            // The square stands in for the instance, and an object that goes leaves nothing.
            assert!(!stays || doc.layers[0].children().map(Vec::len) == Some(1), "{what}");
        }
        let mut doc = with_an_instance(true);
        let art = instance(&mut doc, "Bad");
        let waiting = Waiting { art: vec![(art.id, &art)], ..waiting() };
        let left = LeftOut::take(&mut doc, bad(), &BTreeSet::new(), vec![], &waiting, false);
        assert_eq!(left.err(), Some(SYMBOL_TYPE_UNREAD), "art that waits");
    }

    /// A symbol whose effect draws a symbol left out goes with it.
    #[test]
    fn a_symbol_that_uses_one_in_an_effect_is_left_out_with_it() {
        let mut doc = with_bad_symbol();
        let mut solid = square(&mut doc);
        solid.appearance.effects = mapped();
        doc.symbols.push(Symbol { name: "Solid".into(), art: Arc::new(solid), dynamic: false });
        let outer = Arc::new(instance(&mut doc, "Solid"));
        doc.symbols.push(Symbol { name: "Outer".into(), art: outer, dynamic: false });
        let plain = Arc::new(square(&mut doc));
        doc.symbols.push(Symbol { name: "Plain".into(), art: plain, dynamic: false });
        let expected = ["Bad", "Outer", "Solid"].map(str::to_string);
        assert_eq!(with_users(&doc, bad()), BTreeSet::from(expected));
    }

    /// An instance at 0% opacity, or in a group at 0% opacity, leaves the layers without the page's art, and
    /// what is beside it stays.
    #[test]
    fn transparent_instances_leave_the_layers_without_page_replacements() {
        for grouped in [false, true] {
            let mut doc = with_bad_symbol();
            let (mut placed, plain) = (instance(&mut doc, "Bad"), square(&mut doc));
            let plain_id = plain.id;
            placed.opacity = if grouped { 1.0 } else { 0.0 };
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(placed), Arc::new(plain)]);
            group.opacity = if grouped { 0.0 } else { 1.0 };
            add(&mut doc, group);
            let left = taken(&mut doc).unwrap();
            assert_eq!((left.targets.len(), left.had_hidden()), (0, true), "grouped: {grouped}");
            let group = &doc.layers[0].children().unwrap()[0];
            let ids: Vec<NodeId> = group.children().unwrap().iter().map(|n| n.id).collect();
            assert_eq!(ids, [plain_id], "grouped: {grouped}");
        }
    }

    /// Type wraps around an instance by its own options or those of a group around it, whatever their
    /// opacity, so it can't leave the layers. One that is hidden, itself or by what is around it, can.
    #[test]
    fn text_wrap_requires_the_whole_page_for_visible_instances() {
        // The opacity of the layer, the group's opacity and wrap, and the instance's.
        let cases = [
            ("opaque instance wrap", 1.0, (1.0, false), (1.0, true)),
            ("transparent instance wrap", 1.0, (1.0, false), (0.0, true)),
            ("opaque group wrap", 1.0, (1.0, true), (0.0, false)),
            ("transparent group wrap", 1.0, (0.0, true), (1.0, false)),
            ("instance wrap in a transparent group", 1.0, (0.0, false), (1.0, true)),
            ("instance wrap in a transparent layer", 0.0, (1.0, false), (1.0, true)),
            ("group wrap in a transparent layer", 0.0, (1.0, true), (1.0, false)),
        ];
        for (what, layer_opacity, (group_opacity, group_wrap), (opacity, wrap)) in cases {
            for (layer_shown, group_shown, shown) in [(true, true, true), (true, true, false), (true, false, true), (false, true, true)] {
                let mut doc = with_bad_symbol();
                let mut placed = instance(&mut doc, "Bad");
                (placed.opacity, placed.visible) = (opacity, shown);
                placed.extras_mut().wrap = wrap.then(Default::default);
                let mut group = Node::group(doc.alloc_id(), vec![Arc::new(placed)]);
                (group.opacity, group.visible) = (group_opacity, group_shown);
                group.extras_mut().wrap = group_wrap.then(Default::default);
                add(&mut doc, group);
                let layer = Arc::make_mut(&mut doc.layers[0]);
                (layer.opacity, layer.visible) = (layer_opacity, layer_shown);
                let what = format!("{what}: {layer_shown}, {group_shown}, {shown}");
                let left = taken(&mut doc);
                if layer_shown && group_shown && shown {
                    assert_eq!(left.err(), Some(SYMBOL_TYPE_UNREAD), "{what}");
                    continue;
                }
                let left = left.unwrap_or_else(|e| panic!("{what}: {e}"));
                assert_eq!((left.targets.len(), left.had_hidden()), (0, true), "{what}");
                let group = &doc.layers[0].children().unwrap()[0];
                assert_eq!(group.children().map(Vec::len), Some(0), "{what}");
            }
        }
    }

    /// A visible instance at 0% opacity still gives its shape to a knockout group that knocks out by shape,
    /// and to an effect of the group around it. One that a knockout takes by its opacity gives nothing.
    #[test]
    fn transparent_instances_used_by_knockout_or_effects_require_the_whole_page_when_visible() {
        let cases = [
            ("shape-based knockout", Knockout::On, false, false, true),
            ("opacity-based knockout", Knockout::On, true, false, false),
            ("live effect", Knockout::Off, false, true, true),
            ("neither", Knockout::Off, false, false, false),
        ];
        for (what, knockout, knockout_shape, effect, uses_shape) in cases {
            for visible in [true, false] {
                let mut doc = with_bad_symbol();
                let (plain, mut placed) = (square(&mut doc), instance(&mut doc, "Bad"));
                let plain_id = plain.id;
                (placed.opacity, placed.visible, placed.knockout_shape) = (0.0, visible, knockout_shape);
                let mut group = Node::group(doc.alloc_id(), vec![Arc::new(plain), Arc::new(placed)]);
                group.knockout = knockout;
                if effect {
                    group.appearance.effects.push(vectorcraft_doc::Effect {
                        id: "distort.transform".into(),
                        params: Default::default(),
                        visible: true,
                    });
                }
                add(&mut doc, group);
                let left = taken(&mut doc);
                if visible && uses_shape {
                    assert_eq!(left.err(), Some(SYMBOL_TYPE_UNREAD), "{what}");
                    continue;
                }
                let left = left.unwrap_or_else(|e| panic!("{what}, visible: {visible}: {e}"));
                assert_eq!((left.targets.len(), left.had_hidden()), (0, true), "{what}, visible: {visible}");
                let group = &doc.layers[0].children().unwrap()[0];
                let ids: Vec<NodeId> = group.children().unwrap().iter().map(|n| n.id).collect();
                assert_eq!(ids, [plain_id], "{what}, visible: {visible}");
            }
        }
    }

    /// Without a box, nothing tells where the page's art of an instance is, in a group with other art too.
    #[test]
    fn a_visible_instance_without_a_box_requires_the_whole_page_even_in_a_group() {
        let mut doc = with_bad_symbol();
        doc.symbols[0].art = Arc::new(Node::group(doc.alloc_id(), vec![]));
        let (plain, placed) = (square(&mut doc), instance(&mut doc, "Bad"));
        let group = Node::group(doc.alloc_id(), vec![Arc::new(plain), Arc::new(placed)]);
        add(&mut doc, group);
        assert_eq!(taken(&mut doc).err(), Some(SYMBOL_TYPE_UNREAD));
    }

    /// A variant of a symbol left out stays as an ordinary symbol with its instances, unless its art shows
    /// that symbol.
    #[test]
    fn a_variant_outlives_a_base_symbol_that_is_left_out() {
        for shows_base in [false, true] {
            let mut doc = with_bad_symbol();
            let art = if shows_base { instance(&mut doc, "Bad") } else { square(&mut doc) };
            doc.symbols[0].dynamic = true;
            doc.symbols.push(Symbol { name: "Variant".into(), art: Arc::new(art), dynamic: true });
            doc.set_symbol_variant("Variant", Some(&vectorcraft_doc::SymbolVariant { of: "Bad".into(), swaps: vec![] }));
            let base = doc.symbols[0].clone();
            let placed = instance(&mut doc, "Variant");
            add(&mut doc, placed);
            let names = with_users(&doc, bad());
            assert_eq!(names.contains("Variant"), shows_base);
            let left = LeftOut::take(&mut doc, names, &BTreeSet::new(), vec![], &waiting(), false).unwrap();
            assert_eq!(left.targets.len(), usize::from(shows_base), "shows the base: {shows_base}");
            let kept: Vec<&str> = doc.symbols.iter().map(|s| s.name.as_str()).collect();
            assert_eq!(kept, if shows_base { vec![] } else { vec!["Variant"] });
            // It stays an ordinary symbol when a symbol takes the name again.
            doc.symbols.push(base);
            assert_eq!(doc.symbol_variant("Variant"), None, "shows the base: {shows_base}");
        }
    }

    /// The boxes of the page's art, and the pairs of them with the art that stays, are limited. Below the
    /// limits each box becomes an unread object once.
    #[test]
    fn too_many_boxes_for_the_page_art_turn_the_layers_down() {
        let settled = |boxes: usize, live: usize| {
            let targets = (0..boxes as u64).map(|i| (NodeId(i), Rect::new(0.0, 0.0, 10.0, 10.0))).collect();
            let live = vec![Rect::new(50.0, 50.0, 60.0, 60.0); live];
            let left = LeftOut { names: bad(), targets, live, ..LeftOut::default() };
            let none: &Objects = &[];
            let mut unread = vec![(NodeId(0), vec![KIND.to_string()])];
            let error = left.settle(Some([none, none]), &[], &mut unread, &mut BTreeSet::new()).err();
            (error, unread.len())
        };
        assert_eq!(settled(MAX_SLOTS, 1), (None, MAX_SLOTS));
        assert_eq!(settled(MAX_SLOTS + 1, 0), (Some(SYMBOL_TYPE_PLACES), 1));
        assert_eq!(settled(2000, MAX_PAIRS / 2000 + 1), (Some(SYMBOL_TYPE_PLACES), 1));
    }
}
