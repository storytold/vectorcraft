//! The fonts of the type that an export keeping text holds as outlines or pixels: a file that names
//! the font of its live text needs no warning for it, but the rest of its type is drawn in the
//! fallback font. The writer reports the type it writes itself ([`WrittenType`]). The rest is type that
//! became other art before the writer had it, found by comparing the document with the one written.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::mem::discriminant;
use std::ops::ControlFlow;
use std::sync::Arc;

use craft_geom::Rect;
use vectorcraft_doc::{Document, Effect, Node, NodeId, NodeKind, TextObject};
use vectorcraft_text::{FontName, WrittenType};

use super::{HiddenArtwork, PrintAreas, Printed, UsedFont, export_font_warnings_of, laid_out_runs, paint_patterns};

/// The type of a file that keeps type as text, where only the fonts of type it holds as outlines or
/// pixels count. Live text names its font, which a reader draws when it has it.
pub(in crate::cmd) struct KeptType<'a> {
    /// What the writer reports.
    pub(in crate::cmd) written: &'a WrittenType,
    /// The document that the writer writes, with the art that effects and appearances make in the
    /// place of the objects that the file can't hold. It is read only when a font isn't available.
    pub(in crate::cmd) art: &'a dyn Fn() -> Cow<'a, Document>,
    /// The source ids of symbol art with fresh ids. A root can also stand for nested instances.
    pub(in crate::cmd) sources: &'a HashMap<NodeId, Vec<NodeId>>,
}

/// An object of the document, and the object with its id in the document that is written.
type Pair<'n, 'w> = (&'n Node, &'w Node);

/// What a walk for the lost type of a document knows.
struct LostType<'a, 'w> {
    /// The objects of the document that is written, by their ids.
    nodes: HashMap<NodeId, &'w Node>,
    /// Image counts for each object with a written counterpart.
    images: HashMap<NodeId, ImageCounts>,
    /// Counts the type of the document.
    source: TypeCounter<'a>,
    /// Counts the type of the document that is written.
    written: TypeCounter<'w>,
    /// The type in each [`Pair`] compared so far, by the id ([`Self::counts`]).
    counts: HashMap<NodeId, PairCount>,
    /// The source ids of renumbered symbol art.
    sources: &'w HashMap<NodeId, Vec<NodeId>>,
    /// The fonts that the instances written as other art draw, by symbol, overrides and effects.
    drawn: HashMap<(String, String), BTreeSet<UsedFont>>,
    /// The symbols of the instances written as instances, and those whose art is still to be walked.
    instances: BTreeSet<String>,
    pending: Vec<String>,
    /// The symbols that the objects written as other art show.
    replaced: BTreeSet<String>,
    /// Whether the walk is in the art of symbols and patterns.
    in_symbol: bool,
}

/// How many type objects use each font.
#[derive(Clone, Default)]
struct TypeCount {
    fonts: BTreeMap<FontName, usize>,
}

impl TypeCount {
    /// Adds `n` type objects in `font`.
    fn add_font(&mut self, font: FontName, n: usize) {
        let sum = self.fonts.entry(font).or_default();
        *sum = sum.saturating_add(n);
    }

    fn add(&mut self, other: Self) {
        for (font, n) in other.fonts {
            self.add_font(font, n);
        }
    }

    /// The type objects in `font`.
    fn of(&self, font: &FontName) -> usize {
        self.fonts.get(font).copied().unwrap_or(0)
    }
}

/// The fonts that the type `t` is drawn in. Those of characters that don't fit its frame are left out.
fn drawn_type_fonts(t: &TextObject) -> BTreeSet<FontName> {
    let ruby = vectorcraft_text::FontDb::global().has_composite_ruby(t);
    laid_out_runs(t, ruby).fonts(t).into_iter().map(|(family, style, _)| (family, style)).collect()
}

/// Whether the members of `n` are drawn where they lie: those of a group or layer without effects.
fn members_stay(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && n.appearance.effects.is_empty()
}

/// The areas of `n` that its opacity mask is measured against. An effect can move the mask with `n`, so it
/// isn't measured then.
fn mask_areas<'b>(n: &Node, areas: Option<&'b PrintAreas<'b>>) -> Option<&'b PrintAreas<'b>> {
    areas.filter(|_| n.appearance.effects.is_empty())
}

/// Whether `n`, in the art of a symbol or pattern, can be drawn elsewhere than its bounds there say. An
/// instance scales the art but not the lengths in its effects, such as how far a Transform moves it.
/// Art with an instance in it counts too, whose symbol can have such effects.
fn moves_with_scale(n: &Node) -> bool {
    // Scaling writes a length as a fraction, also one the effect stores whole or leaves out.
    let scaled = |e: &Effect, by: f64| {
        let mut e = e.clone();
        vectorcraft_render::effects::scale_effect(&mut e, by);
        e.params
    };
    let has_length = |e: &Effect| e.visible && scaled(e, 1.0) != scaled(e, 2.0);
    let moves = |c: &Node| {
        let mut own = c.appearance.effects.iter().chain(c.appearance.items.iter().flat_map(|i| i.effects()));
        matches!(c.kind, NodeKind::SymbolInstance { .. }) || own.any(has_length)
    };
    n.try_walk(&mut |c| if moves(c) { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }).is_break()
}

/// Counts the type objects that use each font, those of a symbol or pattern once for each object that
/// shows it. Type outside the clipping paths around it draws nothing, so it doesn't count.
struct TypeCounter<'a> {
    /// Measures the objects of the document.
    walk: Printed<'a>,
    /// Whether hidden objects count.
    hidden: bool,
    /// Whether the outlines of type that clips count. They are never type in a written document.
    clips: bool,
    /// The counts of the symbols (`true`) and patterns counted so far, by name, apart for those in a
    /// clipping path whose type doesn't count (the second `true`).
    shared: HashMap<(bool, bool, String), TypeCount>,
}

impl<'a> TypeCounter<'a> {
    /// Counts the type of `d`, of which the output writes the objects that `hidden` names. `clips` is as in
    /// [`Self::clips`].
    fn new(d: &'a Document, hidden: HiddenArtwork, clips: bool) -> Self {
        let mut walk = Printed::new(d);
        walk.hidden = hidden;
        Self { walk, hidden: matches!(hidden, HiddenArtwork::Included), clips, shared: HashMap::new() }
    }

    /// The type in `n`, which counts also when it is hidden.
    fn count(&mut self, n: &Node) -> TypeCount {
        let mut count = TypeCount::default();
        self.add(n, Place { shown: true, ..Place::default() }, &mut count);
        count
    }

    /// Adds the fonts of the type objects among `n` and its members to `fonts`. The type that opacity masks,
    /// patterns and symbols draw is left out. `shown`: whether `n` counts also when it is hidden.
    fn add_own_fonts(&self, n: &Node, shown: bool, fonts: &mut BTreeSet<FontName>) {
        if !(n.visible || self.hidden || shown) || n.is_template() {
            return;
        }
        if let NodeKind::Text(t) = &n.kind {
            fonts.extend(drawn_type_fonts(t));
        }
        let clip = n.clipping_path_index();
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            let clips = clip == Some(i);
            if !clips || self.clips {
                self.add_own_fonts(c, clips, fonts);
            }
        }
    }

    /// Adds the type in `n`, which is at `place`, to `count`. The type of a clipping path doesn't count
    /// without [`Self::clips`]. The type that its opacity masks and patterns draw clips nothing, so it
    /// counts there too.
    fn add(&mut self, n: &Node, place: Place<'_>, count: &mut TypeCount) {
        if self.leaves_out(n, place) {
            return;
        }
        let outlines = place.clips && !self.clips;
        match &n.kind {
            NodeKind::Text(_) if outlines => {}
            NodeKind::Text(t) => drawn_type_fonts(t).into_iter().for_each(|font| count.add_font(font, 1)),
            NodeKind::SymbolInstance { symbol, .. } => count.add(self.shared_count(true, outlines, symbol)),
            _ => {}
        }
        if let Some(mask) = n.extras().mask.as_deref().filter(|m| !m.disabled) {
            self.add(&mask.art, place.of_mask(n), count);
        }
        for name in paint_patterns(n) {
            count.add(self.shared_count(false, false, name));
        }
        let areas = place.areas.filter(|_| members_stay(n));
        let clipped = self.walk.clip_areas(n, areas, place.in_symbol);
        let inside = Place { areas: clipped.as_ref().or(areas), ..place };
        let clip = n.clipping_path_index();
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            self.add(c, inside.of_member(clip == Some(i)), count);
        }
    }

    /// Whether `n`, which is at `place`, draws nothing there: it is hidden, on a template layer or outside
    /// the clipping paths around it.
    fn leaves_out(&self, n: &Node, place: Place<'_>) -> bool {
        !(n.visible || self.hidden || place.shown) || n.is_template() || self.walk.is_outside(n, place.areas, place.in_symbol)
    }

    /// The type in the art of the symbol, or else the pattern, called `name`. One inside itself has none.
    /// `outlines`: whether it is in a clipping path whose type doesn't count.
    fn shared_count(&mut self, symbol: bool, outlines: bool, name: &str) -> TypeCount {
        let key = (symbol, outlines, name.to_string());
        if let Some(count) = self.shared.get(&key) {
            return count.clone();
        }
        self.shared.insert(key.clone(), TypeCount::default());
        let mut count = TypeCount::default();
        let d = self.walk.d;
        let place = Place { shown: symbol, in_symbol: true, clips: outlines, areas: None };
        if symbol {
            if let Some(s) = d.symbol(name) {
                self.add(&s.art, place, &mut count);
            }
        } else {
            for n in d.pattern(name).into_iter().flat_map(|p| &p.art) {
                self.add(n, place, &mut count);
            }
        }
        self.shared.insert(key, count.clone());
        count
    }
}

/// The type in the two objects of a [`Pair`].
struct PairCount {
    source: TypeCount,
    written: TypeCount,
    /// The fonts of the type in the art of symbols that the written object holds as other art, however many
    /// type objects use them there ([`SymbolType::lost`]).
    lost: BTreeSet<FontName>,
}

/// Objects by their ids. An object inside another one with its id is left out.
type ById<'n> = HashMap<NodeId, Vec<&'n Node>>;

/// The members of `n` and its opacity mask by source id, including source ids deeper than `root`.
fn members_by_id<'n>(n: &'n Node, sources: &HashMap<NodeId, Vec<NodeId>>, root: NodeId) -> ById<'n> {
    /// Adds the outermost occurrence of each source id along a branch.
    fn add<'n>(n: &'n Node, ids: &[NodeId], sources: &HashMap<NodeId, Vec<NodeId>>, around: &mut HashSet<NodeId>, found: &mut ById<'n>) {
        let outermost: Vec<_> = ids.iter().copied().filter(|id| around.insert(*id)).collect();
        for id in &outermost {
            found.entry(*id).or_default().push(n);
        }
        let mask = n.extras().mask.as_deref().filter(|m| !m.disabled).map(|m| &m.art);
        for c in mask.into_iter().chain(n.children().into_iter().flatten()) {
            let ids = sources.get(&c.id).map_or_else(|| std::slice::from_ref(&c.id), Vec::as_slice);
            add(c, ids, sources, around, found);
        }
        for id in outermost {
            around.remove(&id);
        }
    }
    let mut found = ById::new();
    let aliases = sources.get(&n.id).map_or(&[][..], Vec::as_slice);
    // A root can stand for several nested instances. Their ids run from innermost to outermost.
    let depth = aliases.iter().position(|id| *id == root).unwrap_or(aliases.len());
    add(n, &aliases[..depth], sources, &mut HashSet::new(), &mut found);
    found
}

/// A walk that finds the type in the art of symbols whose written object holds none.
struct SymbolType<'c, 'a, 'w> {
    source: &'c mut TypeCounter<'a>,
    written: &'c mut TypeCounter<'w>,
    lost: BTreeSet<FontName>,
    /// The source ids of renumbered symbol art.
    sources: &'w HashMap<NodeId, Vec<NodeId>>,
}

/// Where [`TypeCounter::add`] or [`SymbolType::find`] is in the document.
#[derive(Clone, Copy, Default)]
struct Place<'p> {
    /// Whether the object counts also when it is hidden.
    shown: bool,
    /// Whether it is in the art of a symbol or pattern.
    in_symbol: bool,
    /// Whether it clips, which makes outlines of its type.
    clips: bool,
    /// What the clipping paths around the object show, where they are measured.
    areas: Option<&'p PrintAreas<'p>>,
}

impl Place<'_> {
    /// The place of the opacity mask of `n`, which is here. The mask of a clipping path clips nothing, so its
    /// type can stay type.
    fn of_mask(self, n: &Node) -> Self {
        Self { shown: false, clips: false, areas: mask_areas(n, self.areas), ..self }
    }

    /// The place of a member here. `clips`: whether it is the clipping path, which also clips when it is
    /// hidden, so it isn't measured.
    fn of_member(self, clips: bool) -> Self {
        Self { shown: clips, clips: self.clips || clips, areas: self.areas.filter(|_| !clips), ..self }
    }
}

impl SymbolType<'_, '_, '_> {
    /// Looks for the type of `n`, which is at `place`, in `written`.
    fn find(&mut self, n: &Node, place: Place<'_>, written: &ById<'_>) {
        if self.source.leaves_out(n, place) {
            return;
        }
        let found = written.get(&n.id).map_or(&[][..], Vec::as_slice);
        match &n.kind {
            NodeKind::Text(t) if place.in_symbol && !found.is_empty() => {
                self.find_text(t, place.clips, found);
            }
            NodeKind::SymbolInstance { symbol, .. } => self.find_in_symbol(n, symbol, place.clips, found),
            _ => {}
        }
        if let Some(mask) = n.extras().mask.as_deref().filter(|m| !m.disabled) {
            self.find(&mask.art, place.of_mask(n), written);
        }
        let areas = place.areas.filter(|_| members_stay(n));
        let clipped = self.source.walk.clip_areas(n, areas, place.in_symbol);
        let inside = Place { areas: clipped.as_ref().or(areas), ..place };
        let clip = n.clipping_path_index();
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            self.find(c, inside.of_member(clip == Some(i)), written);
        }
    }

    /// Looks for the type of `t` in its written objects. Type in the art of their opacity masks and patterns
    /// is not the type of `t`.
    fn find_text(&mut self, t: &TextObject, clips: bool, written: &[&Node]) {
        let mut kept = BTreeSet::new();
        if !clips {
            written.iter().for_each(|w| self.written.add_own_fonts(w, true, &mut kept));
        }
        self.lost.extend(drawn_type_fonts(t).into_iter().filter(|font| !kept.contains(font)));
    }

    /// Looks for the type that `instance` of `symbol` draws in each of `written`, the objects written in its
    /// place.
    fn find_in_symbol(&mut self, instance: &Node, symbol: &str, clips: bool, written: &[&Node]) {
        if written.is_empty() || self.source.shared_count(true, false, symbol).fonts.is_empty() {
            return;
        }
        let Some(s) = self.source.walk.d.symbol(symbol) else { return };
        let art = vectorcraft_doc::symbol_overrides::instance_art(&s.art, instance);
        for w in written {
            self.find(&art, Place { shown: true, in_symbol: true, clips, areas: None }, &members_by_id(w, self.sources, instance.id));
        }
    }
}

impl LostType<'_, '_> {
    /// The type in the two objects of `pair`.
    fn counts(&mut self, (source, written): Pair<'_, '_>) -> &PairCount {
        self.counts.entry(written.id).or_insert_with(|| {
            let mut at = members_by_id(written, self.sources, source.id);
            at.insert(source.id, vec![written]);
            let mut symbols = SymbolType { source: &mut self.source, written: &mut self.written, lost: BTreeSet::new(), sources: self.sources };
            symbols.find(source, Place { shown: true, ..Place::default() }, &at);
            let lost = symbols.lost;
            PairCount { source: self.source.count(source), written: self.written.count(written), lost }
        })
    }

    /// Whether raster effects of `n` made an image, as beside live type with a shadow.
    fn has_image_of(&self, n: &Node, pair: Option<Pair<'_, '_>>) -> bool {
        let Some((source, _)) = pair.filter(|_| !crate::cmd::rasterfx::raster_fx(n).is_empty()) else { return false };
        let Some(counts) = self.images.get(&source.id) else { return false };
        let members = if n.id == source.id { counts.member_effects } else { 0 };
        counts.written.saturating_sub(counts.source) > members
    }
}

#[derive(Default)]
struct ImageCounts {
    source: usize,
    written: usize,
    member_effects: usize,
}

/// Count images under their closest surviving object ID in each tree. A nested
/// object with its own ID accounts for its images even if it has been reparented.
fn image_counts(source: &Document, written: &Document, nodes: &HashMap<NodeId, &Node>, hidden: bool) -> HashMap<NodeId, ImageCounts> {
    let shared: HashSet<_> = nodes_by_id(source).into_keys().filter(|id| nodes.contains_key(id)).collect();
    let mut counts = HashMap::<NodeId, ImageCounts>::new();
    for (d, is_source) in [(source, true), (written, false)] {
        for n in artwork(d) {
            count_images(n, &shared, None, is_source, hidden, &mut counts);
        }
    }
    counts
}

fn count_images(n: &Node, shared: &HashSet<NodeId>, owner: Option<NodeId>, source: bool, hidden: bool, counts: &mut HashMap<NodeId, ImageCounts>) {
    if n.is_template() {
        return;
    }
    let matched = shared.contains(&n.id);
    let owner = if matched { Some(n.id) } else { owner };
    if let Some(id) = owner {
        let count = counts.entry(id).or_default();
        let image = usize::from(matches!(n.kind, NodeKind::Image(_)));
        if source {
            count.source += image;
            if !matched {
                // A member whose ID changed can still account for newly written images.
                count.member_effects += crate::cmd::rasterfx::raster_fx(n).len();
            }
        } else {
            count.written += image;
        }
    }
    if let Some(mask) = n.extras().mask.as_deref().filter(|m| !m.disabled) {
        count_images(&mask.art, shared, owner, source, hidden, counts);
    }
    for c in n.children().into_iter().flatten().filter(|c| c.visible || hidden) {
        count_images(c, shared, owner, source, hidden, counts);
    }
}

fn artwork(d: &Document) -> impl Iterator<Item = &Node> {
    let patterns = d.patterns.iter().flat_map(|p| &p.art);
    d.layers.iter().chain(d.symbols.iter().map(|s| &s.art)).chain(patterns).map(Arc::as_ref)
}

/// The objects of the layers, symbols and patterns of `d` by their ids, those in opacity masks included.
fn nodes_by_id(d: &Document) -> HashMap<NodeId, &Node> {
    let mut nodes = HashMap::new();
    for n in artwork(d) {
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
            nodes.entry(n.id).or_insert(n);
        });
    }
    nodes
}

impl<'a> Printed<'a> {
    /// The fonts of the type in `layers` over `areas`. With `kept`, only those that the writer outlined
    /// type in, those that no live text has, and those of type that became other art
    /// ([`Self::lost_type`]).
    pub(super) fn outlined_fonts(mut self, layers: &[Arc<Node>], areas: Option<&[Rect]>, kept: Option<&KeptType<'_>>) -> BTreeSet<UsedFont> {
        let areas = areas.map(PrintAreas::Sheet);
        self.children(layers, areas.as_ref());
        let mut fonts = std::mem::take(&mut self.fonts);
        let Some(kept) = kept.filter(|_| !export_font_warnings_of(fonts.clone()).is_empty()) else { return fonts };
        let art = (kept.art)();
        let hidden = matches!(self.hidden, HiddenArtwork::Included);
        let nodes = nodes_by_id(&art);
        let mut lost = LostType {
            images: image_counts(self.d, &art, &nodes, hidden),
            nodes,
            source: TypeCounter::new(self.d, self.hidden, true),
            written: TypeCounter::new(&art, self.hidden, false),
            counts: HashMap::new(),
            sources: kept.sources,
            drawn: HashMap::new(),
            instances: BTreeSet::new(),
            pending: vec![],
            replaced: BTreeSet::new(),
            in_symbol: false,
        };
        self.lost_type(layers, areas.as_ref(), &mut lost);
        fonts.retain(|font| {
            let face = (font.0.clone(), font.1.clone());
            kept.written.outlined_fonts.contains(&face) || !kept.written.live_fonts.contains(&face) || self.fonts.contains(font)
        });
        fonts
    }

    /// `areas` cut to what the clipping path of `n` shows. Type outside it draws nothing. `None` when `n`
    /// has no clipping path, its members aren't drawn where they lie ([`members_stay`]), or its clipping
    /// path in the art of a symbol or pattern (`in_symbol`) isn't ([`moves_with_scale`]).
    fn clip_areas<'b>(&self, n: &Node, areas: Option<&'b PrintAreas<'b>>, in_symbol: bool) -> Option<PrintAreas<'b>> {
        let stays = || members_stay(n) && !(in_symbol && n.clipping_path().is_some_and(|c| moves_with_scale(c)));
        let bounds = if n.clips() && stays() { self.written_bounds(n) } else { None };
        bounds.map(|bounds| PrintAreas::Clip(bounds, areas))
    }

    /// Whether `n` draws nothing in `areas`. In the art of a symbol or pattern (`in_symbol`), an object that
    /// can be drawn elsewhere there ([`moves_with_scale`]) isn't measured.
    fn is_outside(&self, n: &Node, areas: Option<&PrintAreas<'_>>, in_symbol: bool) -> bool {
        areas.is_some_and(|areas| !(in_symbol && moves_with_scale(n)) && !self.meets(n, areas))
    }

    /// The names of the symbols that the walk showed.
    fn shown_symbols(&self) -> BTreeSet<String> {
        self.symbols.iter().map(|(name, _)| name).chain(self.overridden.iter().map(|(name, ..)| name)).cloned().collect()
    }

    /// Adds the fonts of the type objects in `layers`, and in the symbols and patterns that the walk of
    /// them showed, that became other art.
    fn lost_type(&mut self, layers: &[Arc<Node>], areas: Option<&PrintAreas<'_>>, lost: &mut LostType<'a, '_>) {
        let d = self.d;
        let shown = self.shown_symbols();
        let patterns: BTreeSet<String> = self.patterns.iter().map(|(name, _)| name.clone()).collect();
        self.lost_type_in(layers, areas, None, lost);
        lost.in_symbol = true;
        for p in patterns.iter().filter_map(|name| d.pattern(name)) {
            self.lost_type_in(&p.art, None, None, lost);
        }
        self.lost_type_in_instances(lost);
        // The symbols that inline graphics show.
        for name in shown {
            if !lost.replaced.contains(&name) && lost.instances.insert(name.clone()) {
                lost.pending.push(name);
                self.lost_type_in_instances(lost);
            }
        }
    }

    /// [`Self::lost_type_in`] for the art of the symbols still to be walked, and of those they show.
    fn lost_type_in_instances(&mut self, lost: &mut LostType<'a, '_>) {
        while let Some(name) = lost.pending.pop() {
            if let Some(s) = self.boxes.symbol(&name) {
                self.lost_type_in(std::slice::from_ref(&s.art), None, None, lost);
            }
        }
    }

    /// Adds the fonts of the type in `nodes`, their members and their enabled opacity masks that became
    /// other art, and those whose outlines clip them, hidden or not. Template layers are left out, and
    /// other hidden objects unless the output writes them. `around`: the closest object around `nodes`
    /// that is written.
    fn lost_type_in<'n, 'w>(
        &mut self,
        nodes: &'n [Arc<Node>],
        areas: Option<&PrintAreas<'_>>,
        around: Option<Pair<'n, 'w>>,
        lost: &mut LostType<'a, 'w>,
    ) {
        let hidden = matches!(self.hidden, HiddenArtwork::Included);
        for n in nodes.iter().filter(|n| (n.visible || hidden) && !n.is_template()) {
            let n: &'n Node = n;
            let here = lost.nodes.get(&n.id).copied();
            let pair = here.map(|w| (n, w)).or(around);
            let same = here.is_some_and(|w| discriminant(&w.kind) == discriminant(&n.kind));
            if lost.has_image_of(n, pair) {
                self.replaced(n, areas, None, lost);
                continue;
            }
            let group = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
            // An image took its place, or a group got other ids as its art was made.
            if !same && here.is_some_and(|w| matches!(w.kind, NodeKind::Image(_))) || group && here.is_none() && pair.is_some() {
                self.replaced(n, areas, pair, lost);
                continue;
            }
            if let Some(clip) = n.clipping_path() {
                self.clip_fonts(clip);
            }
            let mask = n.extras().mask.as_deref().filter(|m| !m.disabled && !self.omit_masks);
            // The mask of an object outside `areas` draws nothing, and neither do its members. An effect can move
            // both with the object, so they aren't measured where they lie ([`mask_areas`]): the object is, with
            // its effects.
            let measured = mask.is_some() || (n.children().is_some() && !members_stay(n));
            if measured && self.is_outside(n, areas, lost.in_symbol) {
                continue;
            }
            if let Some(mask) = mask {
                self.lost_type_in(std::slice::from_ref(&mask.drawn_art()), mask_areas(n, areas), pair, lost);
            }
            match &n.kind {
                // The writer reports the type it had, as text or as outlines.
                NodeKind::Text(_) if same => {}
                NodeKind::Text(_) => self.replaced(n, areas, pair, lost),
                NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
                    let areas = areas.filter(|_| members_stay(n));
                    let clipped = self.clip_areas(n, areas, lost.in_symbol);
                    self.lost_type_in(children, clipped.as_ref().or(areas), pair, lost);
                }
                NodeKind::SymbolInstance { .. } if !same && pair.is_some() => self.replaced(n, areas, pair, lost),
                NodeKind::SymbolInstance { symbol, .. } => {
                    if lost.instances.insert(symbol.clone()) {
                        lost.pending.push(symbol.clone());
                    }
                }
                // The writers bend the outlines of the type in it, which they do not report as type.
                NodeKind::Envelope { .. } if same => self.replaced(n, areas, None, lost),
                // A blend, repeat, compound or intertwined object, or an envelope that became other art.
                _ => match n.children().filter(|members| !members.is_empty()) {
                    Some(members) if same => self.lost_type_in(members, None, pair, lost),
                    Some(_) => self.replaced(n, areas, pair, lost),
                    None => {}
                },
            }
        }
    }

    /// Adds the fonts of the type that `n`, which is written as other art, draws. With `pair`, only those
    /// that fewer type objects use in its written object than in the document's, and those of the type in
    /// the art of symbols that it holds as other art.
    fn replaced(&mut self, n: &Node, areas: Option<&PrintAreas<'_>>, pair: Option<Pair<'_, '_>>, lost: &mut LostType<'a, '_>) {
        if self.is_outside(n, areas, lost.in_symbol) {
            return;
        }
        let fonts = self.fonts_drawn_by(n, lost);
        if fonts.is_empty() {
            return;
        }
        let Some(pair) = pair else {
            self.fonts.extend(fonts);
            return;
        };
        let count = lost.counts(pair);
        self.fonts.extend(fonts.into_iter().filter(|(family, style, _)| {
            let font = (family.clone(), style.clone());
            count.written.of(&font) < count.source.of(&font).max(1) || count.lost.contains(&font)
        }));
    }

    /// The fonts that `n` draws its type in, as if nothing was found before.
    fn fonts_drawn_by(&mut self, n: &Node, lost: &mut LostType<'a, '_>) -> BTreeSet<UsedFont> {
        let key = match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } if n.extras().mask.is_none() => {
                Some((symbol.clone(), format!("{:?} {:?}", n.extras().symbol_overrides, n.appearance.effects)))
            }
            _ => None,
        };
        if let Some(fonts) = key.as_ref().and_then(|key| lost.drawn.get(key)) {
            return fonts.clone();
        }
        let found = (
            std::mem::take(&mut self.fonts),
            std::mem::take(&mut self.symbols),
            std::mem::take(&mut self.overridden),
            std::mem::take(&mut self.patterns),
        );
        self.node(n, None);
        lost.replaced.extend(self.shown_symbols());
        let fonts = std::mem::take(&mut self.fonts);
        (self.fonts, self.symbols, self.overridden, self.patterns) = found;
        if let Some(key) = key {
            lost.drawn.insert(key, fonts.clone());
        }
        fonts
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::{Point, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, CharStyle, OpacityMask, PatternDef, Symbol};

    use super::super::svg_font_warnings;
    use super::*;

    const FONT: &str = "No Such Clipping Mask Family";

    /// How a clipping path draws the type that isn't its own.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Drawn {
        Mask,
        Pattern,
        /// The opacity mask of an object in a symbol whose instance is in the clipping path.
        SymbolMask,
    }

    fn square(d: &mut Document, fill: Paint) -> Node {
        Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), Appearance::basic(fill, Paint::None, 0.0))
    }

    fn type_in_font(d: &mut Document) -> Node {
        let style = CharStyle { font_family: FONT.into(), ..Default::default() };
        Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(30.0, 60.0), "Ab", style))))
    }

    fn group(d: &mut Document, children: Vec<Arc<Node>>, clip: bool) -> Node {
        Node::new(d.alloc_id(), NodeKind::Group { children, clip })
    }

    fn instance(d: &mut Document, name: &str, art: Node) -> Node {
        d.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Default::default() })
    }

    /// The warnings that name [`FONT`] for an instance written as the art of its symbol: live type beside
    /// a clip group whose clipping path draws other type as `drawn` says. `outlined`: whether that other
    /// type is written as a path.
    fn named(drawn: Drawn, visible: bool, outlined: bool) -> usize {
        let mut source = Document::new(100.0, 100.0);
        let d = &mut source;
        let black = Paint::solid(Color::BLACK);
        let other = type_in_font(d);
        let other_id = other.id;
        let mut clip = if drawn == Drawn::Pattern {
            d.patterns.push(PatternDef::new("Letters", vec![Arc::new(other)]));
            square(d, Paint::Pattern { pattern: "Letters".into(), xf: Default::default() })
        } else {
            let mut masked = square(d, black.clone());
            masked.extras_mut().mask = Some(Box::new(OpacityMask::new(other, false)));
            if drawn == Drawn::SymbolMask {
                // A symbol shapes no region, so a path beside it does.
                let badge = instance(d, "Badge", masked);
                let shape = square(d, black.clone());
                group(d, vec![Arc::new(shape), Arc::new(badge)], false)
            } else {
                masked
            }
        };
        clip.visible = visible;
        let content = square(d, black.clone());
        let clipped = group(d, vec![Arc::new(clip), Arc::new(content)], true);
        let live = type_in_font(d);
        let NodeKind::Text(t) = &live.kind else { panic!("type_in_font makes type") };
        let face = (FONT.to_string(), t.runs[0].style.font_style.clone());
        let art = group(d, vec![Arc::new(live), Arc::new(clipped)], false);
        let sign = instance(d, "Sign", art.clone());
        let sign_id = sign.id;
        let mut layer = Node::layer(d.alloc_id(), "Art", vectorcraft_doc::LayerColor::Preset(0));
        layer.children_mut().unwrap().push(Arc::new(sign));
        d.layers = vec![Arc::new(layer)];

        let mut written = source.clone();
        written.node_mut(sign_id).unwrap().kind = NodeKind::Group { children: vec![Arc::new(art)], clip: false };
        if outlined {
            let path = square(&mut written, black).kind;
            written.edit_nodes_where(|n| n.id == other_id, |n| n.kind = path.clone());
            let other = nodes_by_id(&written)[&other_id];
            assert!(matches!(other.kind, NodeKind::Path { .. }), "CONTROL: the other type is a path");
        }
        let report = WrittenType { live_fonts: BTreeSet::from([face]), outlined_fonts: BTreeSet::new() };
        let art = || Cow::Borrowed(&written);
        let kept = KeptType { written: &report, art: &art, sources: &HashMap::new() };
        let warnings = svg_font_warnings(&source, &source.layers, HiddenArtwork::Omitted, false, Some(&kept));
        warnings.iter().filter(|w| w.contains(FONT)).count()
    }

    /// The type in the opacity masks and patterns of a clipping path isn't what clips. Written as live
    /// type it names no font, also when the clipping path is hidden. Written as outlines it names its font.
    #[test]
    fn live_type_that_a_clipping_path_draws_is_not_lost() {
        for drawn in [Drawn::Mask, Drawn::Pattern, Drawn::SymbolMask] {
            for visible in [true, false] {
                assert_eq!(named(drawn, visible, false), 0, "{drawn:?}, visible {visible}");
            }
            assert_eq!(named(drawn, true, true), 1, "{drawn:?} as outlines");
        }
    }
}
