//! The symbols of a `.ai` file that the import leaves out alone: those with type that its text
//! document doesn't make, those with type that is to come in as outlines, and those that hold an
//! instance of one. An instance the page draws leaves its box on the layers for the page's art, as
//! the reader leaves one for an object it can't read ([`ai::Structure::unread`]). A hidden instance
//! or one on a layer the page doesn't draw leaves the layers, with the blend or masked object that
//! holds it, if one does.

use std::collections::{BTreeSet, HashMap, HashSet, hash_map::Entry};

use craft_geom::shapes;
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::symbol_overrides::root_shown;
use vectorcraft_doc::{Appearance, Knockout, SymbolBoxes, SymbolRegistration};

use super::build::inside;
use super::compare::{non_printing_in, on_page};
use super::slots::{MAX_PAIRS, MAX_SLOTS, SYMBOLS_LEFT_OUT, collect_slots, extent, few};
use super::symbol_type::{SYMBOL_TYPE_PLACES, holds_slot};
use super::{Arc, BlendMode, Document, Node, NodeId, NodeKind, Rect, ai};

/// Why a file isn't read from its layers when the page's art can't stand for an instance of a symbol
/// with type that the text document doesn't make.
const SYMBOL_TYPE_UNREAD: &str = "a symbol holds type that its text document doesn't make";

/// Why a file isn't read from its layers when type that shows on them is to come in as outlines.
pub(super) const TYPE_AS_OUTLINES: &str = "its type is to come in as outlines, which only its page has";

/// What the notes call the instances of symbols that the page's art stands for, as the reader does.
const KIND: &str = "symbols";

/// What they call the objects that leave whole with such an instance ([`Finder::drop_undrawn`]).
const HOLDERS: &str = "whole blends and masked objects with symbols that are left out";

/// The page's text objects, each with the strokes around it.
type Objects = [Vec<Arc<Node>>];

/// What the import can still put on the layers in place of what they hold.
pub(super) struct Waiting<'a> {
    /// The art kept beside the document.
    art: Vec<&'a Node>,
    /// The groups of the key objects of the blends that wait for their type.
    keys: HashSet<NodeId>,
    /// The objects that the page's art takes the place of.
    unread: HashSet<NodeId>,
    /// Whether the page draws layers with Print off, as in [`super::build::Frame::non_printing`].
    non_printing: bool,
}

impl<'a> Waiting<'a> {
    /// The drawn art of live envelopes, what `warped_type` and `blends` keep until their type is made, and
    /// the objects `unread` ([`ai::Structure::unread`]), with the page's `non_printing` setting.
    pub(super) fn new(
        envelopes_drawn: &'a [(NodeId, Node)],
        warped_type: &'a ai::WarpedType,
        blends: &ai::TypedBlends,
        unread: &[(NodeId, Vec<String>)],
        non_printing: bool,
    ) -> Self {
        Self {
            art: envelopes_drawn.iter().map(|(_, n)| n).chain(warped_type.art()).collect(),
            keys: blends.own_groups(),
            unread: unread.iter().map(|(id, _)| *id).collect(),
            non_printing,
        }
    }
}

/// Is `n` visible and above 0% opacity, with ancestors that meet those conditions when `shown`?
pub(super) fn shows(n: &Node, shown: bool) -> bool {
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

/// Does `n` hold an instance of one of the symbols `left`?
fn holds(n: &Node, left: &BTreeSet<String>) -> bool {
    let mut any = false;
    instances(n, &mut |name| any |= left.contains(name));
    any
}

/// The art of `doc` outside its layers and symbols: graph designs and pattern tiles.
fn other_art(doc: &Document) -> impl Iterator<Item = &Arc<Node>> {
    doc.graph_designs.iter().map(|g| &g.art).chain(doc.patterns.iter().flat_map(|p| p.art.iter()))
}

/// Adds to `out` the names of the symbols of the instances in `n` that the page draws. In opacity
/// masks, groups of `keys`, and art beside the layers, visibility and opacity are ignored. Records
/// whether each instance overrides opacity.
fn shown_in<'a>(n: &'a Node, keys: &HashSet<NodeId>, non_printing: bool, include_hidden: bool, out: &mut Vec<(&'a str, bool)>) {
    let include_hidden = include_hidden || keys.contains(&n.id);
    if !on_page(n, non_printing) || (!include_hidden && !shows(n, true)) {
        return;
    }
    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
        out.push((symbol, n.extras().symbol_overrides.iter().any(|o| o.opacity.is_some())));
    }
    let non_printing = non_printing_in(n, non_printing);
    if let Some(mask) = n.extras().mask.as_deref() {
        shown_in(&mask.art, keys, non_printing, true, out);
    }
    n.children().into_iter().flatten().for_each(|c| shown_in(c, keys, non_printing, include_hidden, out));
}

/// The names of the symbols the page draws in `doc` or `waiting`, directly or in other symbols,
/// and whether any drawn instance overrides their opacity. An opacity override skips visibility
/// and opacity checks in the symbol's art. Each symbol's art is searched at most twice, once with
/// those checks and once without.
pub(super) fn shown_symbols(doc: &Document, waiting: &Waiting<'_>) -> HashMap<String, bool> {
    let arts: HashMap<&str, Arc<Node>> = doc.symbols.iter().map(|s| (s.name.as_str(), root_shown(&s.art))).collect();
    let mut open = vec![];
    doc.layers.iter().for_each(|l| shown_in(l, &waiting.keys, waiting.non_printing, false, &mut open));
    let beside = other_art(doc).map(|n| &**n).chain(waiting.art.iter().copied());
    beside.for_each(|n| shown_in(n, &waiting.keys, true, true, &mut open));
    let mut shown = HashMap::new();
    while let Some((name, overrides_opacity)) = open.pop() {
        match shown.entry(name) {
            Entry::Occupied(mut entry) if overrides_opacity && !*entry.get() => {
                entry.insert(true);
            }
            Entry::Occupied(_) => continue,
            Entry::Vacant(entry) => {
                entry.insert(overrides_opacity);
            }
        }
        if let Some(art) = arts.get(name) {
            shown_in(art, &waiting.keys, true, overrides_opacity, &mut open);
        }
    }
    shown.into_iter().map(|(name, overrides_opacity)| (name.to_owned(), overrides_opacity)).collect()
}

/// `names` with the names of the symbols of `doc` that hold an instance of one of them, directly or in
/// other symbols. Each symbol's art is searched once.
pub(super) fn with_users(doc: &Document, mut names: BTreeSet<String>) -> BTreeSet<String> {
    if names.is_empty() {
        return names;
    }
    let mut users: HashMap<&str, Vec<&str>> = HashMap::new();
    for s in &doc.symbols {
        instances(&s.art, &mut |held| users.entry(held).or_default().push(s.name.as_str()));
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
    /// Whether a dropped instance is hidden on a layer the page otherwise draws.
    hidden: bool,
    /// Whether an object the page doesn't draw leaves with the instance it holds.
    with_holder: bool,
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
    /// when `waiting` or anything else holds one, such as a blend or an opacity mask, unless the page
    /// doesn't draw it and it can leave whole ([`Finder::drop_undrawn`]), when a clipping group or layer
    /// would lose its clipping path, when a drawn instance is
    /// of a symbol in `unmeasured` or in perspective, or when its box is empty. Also `None` when a layer
    /// that draws as one has a new replacement target inside it and no enclosing candidate group. The
    /// page's art can already carry the layer's look, which would then apply twice.
    fn of(doc: &Document, left: &BTreeSet<String>, unmeasured: &BTreeSet<String>, waiting: &Waiting<'_>) -> Option<Self> {
        if other_art(doc).map(|n| &**n).chain(waiting.art.iter().copied()).any(|n| holds(n, left)) {
            return None;
        }
        let Waiting { keys, unread, .. } = waiting;
        let mut finder = Finder {
            left,
            unmeasured,
            keys,
            unread,
            boxes: doc.symbol_boxes(),
            instances: Self::default(),
            targets: HashSet::new(),
            drawn: vec![],
            retained: vec![],
            in_hidden: false,
            in_wrap: false,
        };
        for l in &doc.layers {
            finder.find(l, true, true, waiting.non_printing, None)?;
        }
        if !finder.targets.is_empty() {
            finder.measure()?;
        }
        Some(finder.instances)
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
            } else if self.holders.contains(&n.id)
                && let Some(children) = Arc::make_mut(n).children_mut()
            {
                self.replace(children);
            }
        }
    }
}

/// Finds replacement targets and measures drawn objects with symbol instances.
struct Finder<'a> {
    left: &'a BTreeSet<String>,
    unmeasured: &'a BTreeSet<String>,
    keys: &'a HashSet<NodeId>,
    unread: &'a HashSet<NodeId>,
    boxes: SymbolBoxes<'a>,
    instances: Instances,
    targets: HashSet<NodeId>,
    /// The objects with symbol instances the page draws, in measurement order.
    drawn: Vec<Drawn<'a>>,
    /// The indices of retained objects outside known targets.
    retained: Vec<usize>,
    /// Whether a layer or group around the object being looked at is hidden, whatever their opacity.
    in_hidden: bool,
    /// Whether a group around it has text wrap options.
    in_wrap: bool,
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
        if n.extras().mask.as_deref().is_some_and(|m| holds(&m.art, self.left)) {
            return self.drop_undrawn(n, drawn_layer);
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            return self.find_instance(n, symbol, shown, drawn_layer, top);
        }
        let key = self.keys.contains(&n.id);
        if key || !matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) {
            let mut holds_instance = false;
            let mut dropped = false;
            for c in n.children().into_iter().flatten() {
                instances(c, &mut |symbol| {
                    holds_instance = true;
                    dropped |= self.left.contains(symbol);
                });
            }
            if dropped {
                return self.drop_undrawn(n, drawn_layer);
            }
            if !key && shown && drawn_layer && holds_instance {
                return Some(self.record_retained(n, top));
            }
            return Some(false);
        }
        let draws_as_one = draws_as_one(n);
        let whole = draws_as_one || self.unread.contains(&n.id);
        let top = top.or((!n.is_layer() && whole).then_some(n.id));
        let start = self.retained.len();
        let targets_before = self.targets.len();
        let mut any = false;
        let non_printing = non_printing_in(n, non_printing);
        let around = (self.in_hidden, self.in_wrap);
        self.in_hidden |= !n.visible;
        self.in_wrap |= !n.is_layer() && n.extras().wrap.is_some();
        for c in n.children().into_iter().flatten() {
            any |= self.find(c, shown, drawn_layer, non_printing, top)?;
        }
        (self.in_hidden, self.in_wrap) = around;
        // Without its clipping path, the group would be clipped by its next object.
        let clip = n.children().and_then(|c| c.first()).filter(|_| n.clips());
        if clip.is_some_and(|c| self.instances.found.contains_key(&c.id)) {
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
    /// other art that needs it, leaves the layers whole. `None` when `n` is on a layer the page
    /// draws and isn't hidden (at 0% opacity it can still knock out other art), when it is a layer, when it
    /// holds a text slot or anything else the import has yet to put in place, or when type can wrap
    /// around it.
    fn drop_undrawn(&mut self, n: &Node, drawn_layer: bool) -> Option<bool> {
        let mut waits = false;
        walk_with_masks(n, &mut |n| {
            waits |= self.keys.contains(&n.id) || self.unread.contains(&n.id) || ai::slot_of(n.name.as_deref()).is_some();
        });
        let hidden = self.in_hidden || !n.visible;
        if (drawn_layer && !hidden) || n.is_layer() || waits || self.wraps_type(n) {
            return None;
        }
        self.instances.hidden |= drawn_layer;
        self.instances.with_holder = true;
        self.instances.found.insert(n.id, None);
        Some(true)
    }

    /// Can type wrap around `n`, by the text wrap options of `n`, of an object in it or of a group around
    /// it? It wraps around visible art, at 0% opacity too.
    fn wraps_type(&self, n: &Node) -> bool {
        fn wraps(n: &Node) -> bool {
            n.visible && (n.extras().wrap.is_some() || n.children().is_some_and(|c| c.iter().any(|c| wraps(c))))
        }
        !self.in_hidden && ((n.visible && self.in_wrap) || wraps(n))
    }

    /// Records a dropped instance or a retained instance the page draws.
    fn find_instance(&mut self, n: &'a Node, symbol: &str, shown: bool, drawn_layer: bool, top: Option<NodeId>) -> Option<bool> {
        let drawn = shown && drawn_layer;
        if !self.left.contains(symbol) {
            return Some(drawn && self.record_retained(n, top));
        }
        self.instances.hidden |= drawn_layer && !shown;
        if !drawn {
            if self.wraps_type(n) {
                return None;
            }
            self.instances.found.insert(n.id, None);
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
    let clips = matches!(n.kind, NodeKind::Group { clip: true, .. });
    if n.children().is_some_and(|c| !c.is_empty())
        && let Some(children) = Arc::make_mut(n).children_mut()
    {
        // The first object of a clipping group clips the others, shown or not.
        let mut first = clips;
        for c in children {
            if std::mem::take(&mut first) {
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
    /// The story and frame of each text slot in their art.
    pub(super) frames: Vec<(u32, usize)>,
    /// The replacement targets in order, with the boxes the page's art fills.
    targets: Vec<(NodeId, Rect)>,
    /// The targets with text slots of the layers in them, whose boxes don't hold that type yet.
    unfilled: HashSet<NodeId>,
    live: Vec<Rect>,
    hidden: bool,
    with_holder: bool,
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
        frames: Vec<(u32, usize)>,
        waiting: &Waiting<'_>,
        outlined: bool,
    ) -> Result<Self, &'static str> {
        let Some(instances) = Instances::of(doc, &names, unmeasured, waiting) else { return Err(why(outlined)) };
        doc.symbols.retain(|s| !names.contains(&s.name));
        for name in &names {
            doc.set_symbol_registration(name, SymbolRegistration::CENTER);
            doc.clear_symbol_export_type(name);
        }
        doc.drop_broken_variants();
        if !instances.found.is_empty() {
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
        let Instances { live, hidden, with_holder, .. } = instances;
        Ok(Self { names, frames, targets, unfilled, live, hidden, with_holder, outlined })
    }

    /// Does a hidden instance on a layer the page otherwise draws go with the symbols? The page's
    /// hidden type can be its type.
    pub(super) fn had_hidden(&self) -> bool {
        self.hidden
    }

    /// Adds the objects that the page's art takes the place of ([`Instances::tops`]) to `unread`, and what
    /// the hidden layers miss to `hidden_unread`. Gives the note that names the symbols, if there are any.
    /// `page` has the page's text objects that show and its lone glyphs. An error when there is no page to
    /// take replacement art from, when visible text or a glyph straddles a target's box, or when a box
    /// of drawn art with retained instances is inside a target's box or overlaps it with positive area
    /// ([`meets`]). The targets with text slots in them are given to be compared once these are filled.
    /// At most [`MAX_SLOTS`] replacement targets and [`MAX_PAIRS`] pairs are allowed.
    pub(super) fn settle(
        self,
        page: Option<[&Objects; 2]>,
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
        if self.had_hidden() {
            hidden_unread.insert(KIND.into());
        }
        if self.with_holder {
            hidden_unread.insert(HOLDERS.into());
        }
        let known: HashMap<NodeId, usize> = unread.iter().enumerate().map(|(i, (id, _))| (*id, i)).collect();
        for (id, _) in self.targets {
            match known.get(&id).and_then(|i| unread.get_mut(*i)) {
                Some((_, kinds)) if kinds.iter().any(|k| k == KIND) => {}
                Some((_, kinds)) => kinds.push(KIND.into()),
                None => unread.push((id, vec![KIND.into()])),
            }
        }
        let unfilled = Unfilled { targets: self.unfilled, page: page_boxes, live: self.live, outlined: self.outlined };
        Ok((Some(format!("{SYMBOLS_LEFT_OUT} ({})", few(self.names))), unfilled))
    }
}

/// The replacement targets whose boxes are known once the layers' text slots in them are filled.
#[derive(Default)]
pub(super) struct Unfilled {
    targets: HashSet<NodeId>,
    /// The boxes of the page's visible text objects and lone glyphs.
    page: Vec<Rect>,
    live: Vec<Rect>,
    outlined: bool,
}

impl Unfilled {
    /// Compares the boxes of the targets in `doc`, whose slots are filled, as [`LeftOut::settle`] does the
    /// others. It has counted their pairs.
    pub(super) fn check(&self, doc: &Document) -> Result<(), &'static str> {
        let boxes: Vec<Rect> = self.targets.iter().filter_map(|id| doc.node(*id)?.visual_bounds()).collect();
        if meets(&boxes, &self.page, &self.live) { Err(why(self.outlined)) } else { Ok(()) }
    }
}

/// Does a box of `page`, of visible text or a lone glyph, straddle one of `boxes`, or art of `live` meet one?
fn meets(boxes: &[Rect], page: &[Rect], live: &[Rect]) -> bool {
    let sticks_out = |r: &Rect| boxes.iter().any(|b| b.intersect(*r).area() > 0.0 && !inside(*r, *b));
    page.iter().any(sticks_out) || live.iter().any(|r| boxes.iter().any(|b| inside(*r, *b) || b.intersect(*r).area() > 0.0))
}

/// Why a file isn't read from its layers when symbols can't be left out alone, with type `outlined` or not.
fn why(outlined: bool) -> &'static str {
    if outlined { TYPE_AS_OUTLINES } else { SYMBOL_TYPE_UNREAD }
}

#[cfg(test)]
mod tests {
    use vectorcraft_doc::{OpacityMask, PerspectiveAttachment, Symbol, SymbolOverride};

    use super::super::Affine;
    use super::*;

    fn waiting() -> Waiting<'static> {
        Waiting { art: vec![], keys: HashSet::new(), unread: HashSet::new(), non_printing: false }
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
            let (_, unfilled) = left.settle(Some(page), &mut unread, &mut BTreeSet::new()).unwrap();
            assert_eq!(unread.len(), 1, "{what}");
            *doc.node_mut(slot_id).unwrap() = Node::path(slot_id, shapes::rectangle(filled), Appearance::default());
            assert_eq!(unfilled.check(&doc).err(), error, "{what}");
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
        left.settle(None, &mut unread, &mut hidden).unwrap();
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
                left.settle(None, &mut vec![], &mut hidden).unwrap();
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
            let mut expected = HashMap::from([("Outer".to_string(), opacity.is_some())]);
            if opacity.is_some() {
                expected.insert("Bad".into(), false);
            }
            assert_eq!(shown_symbols(&doc, &waiting()), expected, "{opacity:?}");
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
            let error = left.settle(Some([none, none]), &mut unread, &mut BTreeSet::new()).err();
            (error, unread.len())
        };
        assert_eq!(settled(MAX_SLOTS, 1), (None, MAX_SLOTS));
        assert_eq!(settled(MAX_SLOTS + 1, 0), (Some(SYMBOL_TYPE_PLACES), 1));
        assert_eq!(settled(2000, MAX_PAIRS / 2000 + 1), (Some(SYMBOL_TYPE_PLACES), 1));
    }
}
