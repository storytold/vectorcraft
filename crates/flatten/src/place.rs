//! Where the flat art of overlapping objects goes, and which of them flatten apart.
//!
//! Flat art takes the place of one of its objects. That moves the others past what stays between them
//! and that place: art that is not flattened, and the paint of clipping paths. It also takes them out
//! of the groups and layers around them. A place fits when the objects look the same there: no object
//! passes anything that it overlaps, and none leaves or enters a group or layer that changes its art.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use vectorcraft_doc::SymbolBoxes;

use super::analysis::{finite, has_effects, masked};
use super::apply::{LayerBounds, LayerState, bounds_in_clip, clips_count, reads_backdrop, state_in};
use super::options::FlattenOptions;
use super::{Arc, BlendMode, Document, FillRule, Knockout, Node, NodeId, NodeKind, PathData, Rect, Result, node_path, po, shapes};

const ANYWHERE: Rect = Rect::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY);

/// How many times one plan compares an object with the outline of a clipping path's fill. Later
/// comparisons use the box of the fill.
const MAX_OUTLINE_CHECKS: usize = 4096;

/// A shared prefix of the objects from a split, after any earlier prefixes.
pub(super) struct Carried {
    pub(super) objects: Arc<Vec<usize>>,
    pub(super) end: usize,
    pub(super) earlier: Option<Arc<Self>>,
}

/// The selected objects beneath a part, in individually sorted slices.
#[derive(Clone, Copy)]
pub(super) struct Below<'a> {
    pub(super) under: &'a [usize],
    pub(super) carried: Option<&'a Carried>,
}

impl<'a> Below<'a> {
    /// Slices from top to bottom.
    fn slices(self) -> impl Iterator<Item = &'a [usize]> {
        std::iter::once(self.under).chain(std::iter::successors(self.carried, |&part| part.earlier.as_deref()).map(|part| &part.objects[..part.end]))
    }

    pub(super) fn is_empty(self) -> bool {
        self.under.is_empty() && self.carried.is_none()
    }

    fn holds(self, item: &Item) -> bool {
        self.slices().any(|slice| Places::holds(item, slice))
    }
}

/// What stays in the document between the objects of a plan.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Paints {
    /// Art that is not flattened.
    Art,
    /// The blend mode of a group or layer that stays, over the art below it.
    Blend,
    /// The type frame or type path behind the region of a clipping path made of type.
    Background,
    /// The fill of a clipping path, behind the art it clips.
    Fill,
    /// The stroke of a clipping path, over the art it clips.
    Stroke,
}

struct Item {
    paints: Paints,
    bounds: Rect,
    /// The outline of a fill, when its box is not all that is known.
    outline: Option<(PathData, FillRule)>,
    /// The objects in the clip group or clipping layer whose clipping path this is.
    holds: Range<usize>,
    /// The clipping path of a layer that flattens with its path when flat art would change it.
    joins: bool,
}

/// The groups and layers around an object.
#[derive(Clone)]
struct Frame {
    /// The clip groups and clipping layers, outermost first.
    clips: Vec<NodeId>,
    /// The innermost one that changes the art in it.
    look: Option<NodeId>,
    /// The isolated ones, outermost first.
    isolates: Vec<NodeId>,
    /// Those whose look flat art composited over their art does not have.
    undrawn: Vec<NodeId>,
    /// Whether the art in the innermost one, or on the page, knocks out the art below it.
    knockout: bool,
    /// How many items and objects are below the art of the innermost one that is an element of its own in
    /// a knockout group, or of the page. Art in it knocks out nothing else.
    element: (usize, usize),
    state: LayerState,
}

#[derive(Clone, Copy)]
struct Object {
    frame: usize,
    /// How many items are below it.
    before: usize,
    state: LayerState,
}

/// Where a group of objects flattens.
pub(super) enum Fit {
    /// All in the place of this object.
    At(usize),
    /// The objects from this position up apart from those below it.
    From(usize),
    /// These objects apart from the others.
    Apart(Vec<usize>, Vec<usize>),
}

/// The objects of a plan and what stays between them.
pub(super) struct Places<'a> {
    roots: &'a [NodeId],
    /// Where each object can paint.
    reaches: &'a [Option<Rect>],
    /// Whether each object blends with the art below it.
    reads: &'a [bool],
    objects: Vec<Object>,
    frames: Vec<Frame>,
    items: Vec<Item>,
    index: Option<LayerBounds>,
    /// The items in each isolated group and layer.
    isolated: HashMap<NodeId, Range<usize>>,
    /// The items in isolated groups and layers that blend with the art below them.
    blend_index: Option<LayerBounds>,
    /// The reaches of the objects.
    reach_index: Option<LayerBounds>,
    /// The fill of the clipping path of each clip group and clipping layer that has one.
    fills: HashMap<NodeId, usize>,
    outline_checks: Cell<usize>,
}

/// Whether group or layer `n` draws the art in it in a way that flat art over that art does not have.
fn redraws(n: &Node) -> bool {
    masked(n) || has_effects(n) || n.appearance.paints_members() || matches!(n.knockout, Knockout::On)
}

/// Whether group or layer `n` changes the art in it, other than by clipping or isolating it.
fn changes_look(n: &Node) -> bool {
    n.opacity < 1.0 || n.blend != BlendMode::Normal || redraws(n)
}

/// How many ids `a` and `b` start with in common.
fn common(a: &[NodeId], b: &[NodeId]) -> usize {
    a.iter().zip(b).take_while(|(a, b)| a == b).count()
}

struct Walk<'a, 'd> {
    symbols: &'a SymbolBoxes<'d>,
    selected: HashMap<NodeId, usize>,
    /// The groups and layers around the objects.
    holders: HashSet<NodeId>,
    target_clip_layers: HashSet<NodeId>,
    /// Whether art that is not flattened counts.
    art: bool,
    objects: Vec<Object>,
    frames: Vec<Frame>,
    items: Vec<Item>,
    blends: Vec<(usize, Rect)>,
    isolated: HashMap<NodeId, Range<usize>>,
    fills: HashMap<NodeId, usize>,
    /// The number of objects passed so far.
    seen: usize,
}

impl Walk<'_, '_> {
    fn bounds(&self, n: &Node, shown: Option<Rect>) -> Option<Rect> {
        shown.zip(vectorcraft_render::painted_bounds_with(self.symbols, n)).map(|(a, b)| a.intersect(b))
    }

    /// Adds what paints in `bounds` and returns its place in the items. Nothing without an area is added.
    fn push(&mut self, paints: Paints, bounds: Option<Rect>, joins: bool) -> Option<usize> {
        let bounds = bounds.filter(|b| b.area() > 0.0)?;
        self.items.push(Item { paints, bounds, outline: None, holds: 0..0, joins });
        Some(self.items.len() - 1)
    }

    /// Visits `n`, in the groups and layers of `frame`, whose clipping paths show `shown`.
    fn visit(&mut self, n: &Node, frame: usize, shown: Option<Rect>) -> Result<()> {
        vectorcraft_doc::cancel::check()?;
        if let Some(&i) = self.selected.get(&n.id) {
            let object = Object { frame, before: self.items.len(), state: state_in(self.frames[frame].state, n) };
            self.objects[i] = object;
            self.seen = self.seen.max(i + 1);
            // Objects listed inside another one go where it goes.
            if self.holders.contains(&n.id) {
                n.walk(&mut |c| {
                    if let Some(&k) = self.selected.get(&c.id) {
                        self.objects[k] = object;
                    }
                });
            }
        } else if self.holders.contains(&n.id) {
            self.visit_holder(n, frame, shown)?;
        } else if self.art && n.visible && (n.opacity > 0.0 || (self.frames[frame].knockout && !n.knockout_shape)) && !n.is_guide() {
            // Art at 0% opacity in a knockout group still removes the art below it.
            let bounds = self.bounds(n, shown);
            if let Some(at) = self.push(Paints::Art, bounds, false)
                && !self.frames[frame].isolates.is_empty()
                && reads_backdrop(n)
            {
                self.blends.push((at, self.items[at].bounds));
            }
        }
        Ok(())
    }

    fn visit_holder(&mut self, n: &Node, frame: usize, shown: Option<Rect>) -> Result<()> {
        let clip = n.clipping_path();
        let paint = clip.map(|c| c.clip_paint()).unwrap_or_default();
        let painted = paint.background.is_some() || paint.fill.is_some() || paint.stroke.is_some();
        let joins = painted && n.is_layer() && self.target_clip_layers.contains(&n.id);
        // Effects can move the paint and the art.
        let moved = has_effects(n);

        let mut inner = self.frames[frame].clone();
        inner.state = state_in(inner.state, n);
        if n.clips() {
            inner.clips.push(n.id);
        }
        if n.isolate {
            inner.isolates.push(n.id);
        }
        let around = inner.knockout;
        inner.knockout = n.knocks_out(around);
        if !n.passes_knockout_through() {
            inner.element = (self.items.len(), self.seen);
        }
        if !joins && (changes_look(n) || inner.knockout != around) {
            inner.look = Some(n.id);
        }
        if !joins && redraws(n) {
            inner.undrawn.push(n.id);
        }
        self.frames.push(inner);
        let inner = self.frames.len() - 1;

        let start = self.items.len();
        let from = self.seen;
        let part_bounds = |walk: &Self, part: Option<&Node>| part.and_then(|p| if moved { Some(ANYWHERE) } else { walk.bounds(p, shown) });
        let background = part_bounds(&*self, paint.background.as_ref());
        let background = self.push(Paints::Background, background, joins);
        let fill = part_bounds(&*self, paint.fill.as_ref());
        let fill = self.push(Paints::Fill, fill, joins);
        if let Some(at) = fill {
            self.fills.insert(n.id, at);
            let outlined = |p: &&Node| !moved && matches!(p.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && !has_effects(p);
            self.items[at].outline = paint.fill.as_ref().filter(outlined).and_then(node_path);
        }

        let inside = if n.clips() { shown.and_then(|shown| bounds_in_clip(n, shown)) } else { shown };
        for c in n.children().into_iter().flatten() {
            let clips = clip.is_some_and(|clip| clip.id == c.id);
            if !clips || self.selected.contains_key(&c.id) || self.holders.contains(&c.id) {
                self.visit(c, inner, inside)?;
            }
        }

        let stroke = part_bounds(&*self, paint.stroke.as_ref());
        let stroke = self.push(Paints::Stroke, stroke, joins);
        for at in [background, fill, stroke].into_iter().flatten() {
            self.items[at].holds = from..self.seen;
        }
        // Effects, and fills and strokes of the group or layer, paint beside the art in it too.
        if self.art && (moved || n.appearance.paints_members()) && !joins {
            let bounds = self.bounds(n, shown);
            self.push(Paints::Art, bounds, false);
        }
        if n.isolate {
            self.isolated.insert(n.id, start..self.items.len());
        }
        if self.art && !self.frames[frame].isolates.is_empty() && n.blend != BlendMode::Normal {
            let bounds = self.bounds(n, shown);
            if let Some(at) = self.push(Paints::Blend, bounds, false) {
                self.blends.push((at, self.items[at].bounds));
            }
        }
        Ok(())
    }
}

impl<'a> Places<'a> {
    /// `roots` of `src` in paint order, with where each can paint and whether it blends with the art
    /// below it. Those of `staying` count as art that is not flattened.
    pub(super) fn new(
        src: &Document,
        roots: &'a [NodeId],
        reaches: &'a [Option<Rect>],
        reads: &'a [bool],
        staying: &[usize],
        o: &FlattenOptions,
    ) -> Result<Self> {
        let symbols = src.symbol_boxes();
        let paths = src.index_paths(roots.iter().copied());
        let around = |path: &Vec<usize>| src.ancestry_at(path.split_last()?.1);
        let state = (true, true, false);
        let mut walk = Walk {
            symbols: &symbols,
            selected: roots.iter().enumerate().filter(|(i, _)| staying.binary_search(i).is_err()).map(|(i, id)| (*id, i)).collect(),
            holders: paths.values().filter_map(around).flatten().collect(),
            target_clip_layers: o.target_clip_layers.iter().copied().collect(),
            art: o.in_layers,
            objects: vec![Object { frame: 0, before: 0, state }; roots.len()],
            frames: vec![Frame { clips: vec![], look: None, isolates: vec![], undrawn: vec![], knockout: src.page_knockout, element: (0, 0), state }],
            items: vec![],
            blends: vec![],
            isolated: HashMap::new(),
            fills: HashMap::new(),
            seen: 0,
        };
        // The frame of the layers that are not in the knockout page.
        let apart = Frame { knockout: false, ..walk.frames[0].clone() };
        walk.frames.push(apart);
        let on_page = src.layers_in_knockout_page();
        for layer in &src.layers {
            let frame = usize::from(src.page_knockout && !on_page(layer.id));
            walk.visit(layer, frame, Some(ANYWHERE))?;
        }
        let Walk { objects, frames, items, fills, isolated, mut blends, .. } = walk;
        let mut entries: Vec<(usize, Rect)> = items.iter().map(|item| item.bounds).enumerate().collect();
        let index = LayerBounds::build(&mut entries)?;
        let mut entries: Vec<(usize, Rect)> = reaches.iter().enumerate().filter_map(|(i, reach)| Some((i, (*reach)?))).collect();
        let reach_index = LayerBounds::build(&mut entries)?;
        let blend_index = LayerBounds::build(&mut blends)?;
        let outline_checks = Cell::new(MAX_OUTLINE_CHECKS);
        Ok(Self { roots, reaches, reads, objects, frames, items, index, isolated, blend_index, reach_index, fills, outline_checks })
    }

    /// The clip groups and clipping layers around object `i`, outermost first.
    fn clips(&self, i: usize) -> &[NodeId] {
        if clips_count() { &self.frames[self.objects[i].frame].clips } else { &[] }
    }

    /// Whether the clip group or clipping layer of `item` holds one of `g`, objects in paint order.
    fn holds(item: &Item, g: &[usize]) -> bool {
        g.get(g.partition_point(|&i| i < item.holds.start)).is_some_and(|i| item.holds.contains(i))
    }

    /// Whether `item`, whose box overlaps `reach`, paints there.
    fn meets(&self, item: &Item, reach: Rect) -> bool {
        let Some((path, rule)) = &item.outline else { return true };
        let left = self.outline_checks.get();
        if left == 0 || !finite(&reach) {
            return true;
        }
        self.outline_checks.set(left - 1);
        let reach = shapes::rectangle(reach);
        let hit = po::try_boolean_checked(&reach, FillRule::NonZero, path, *rule, po::BoolOp::Intersect, po::DEFAULT_PRECISION);
        !hit.is_ok_and(|hit| hit.is_empty())
    }

    /// Whether an object of `g` can't pass item `k` on the way up (`up`) or down. The flat art has the
    /// fills of the clipping paths around its objects in it, unless it `keeps_alpha`.
    fn stops(&self, k: usize, g: &[usize], up: bool, keeps_alpha: bool) -> bool {
        let item = &self.items[k];
        match item.paints {
            Paints::Art => true,
            Paints::Blend => false,
            Paints::Fill if up => !item.joins && (keeps_alpha || !Self::holds(item, g)),
            Paints::Fill => true,
            Paints::Background | Paints::Stroke => !item.joins,
        }
    }

    /// The lowest and highest number of items that can be below the flat art of `g` for object `i` of it.
    fn limits(&self, i: usize, g: &[usize], (first, last): (usize, usize), keeps_alpha: bool) -> Result<(usize, usize)> {
        let Some((index, reach)) = self.index.as_ref().zip(self.reaches[i]).filter(|_| first < last) else { return Ok((first, last)) };
        let before = self.objects[i].before;
        let stops = |k: usize, up: bool| self.stops(k, g, up, keeps_alpha) && self.meets(&self.items[k], reach);
        let down = index.last_between(first, before, reach, &|k| stops(k, false))?;
        let up = index.first_between(before, last, reach, &|k| stops(k, true))?;
        Ok((down, up))
    }

    /// Whether the art that stays above object `i` and blends in an isolated group or layer can keep its
    /// backdrop when `i` flattens with an object in isolated groups and layers `top`. Extends `isolates`,
    /// those that the objects below have to be in, by the ones that `i` can't leave.
    fn fits_blends<'b>(&'b self, i: usize, top: &[NodeId], isolates: &mut &'b [NodeId]) -> Result<bool> {
        let Some((index, reach)) = self.blend_index.as_ref().zip(self.reaches[i]) else { return Ok(true) };
        let object = self.objects[i];
        let mine = &self.frames[object.frame].isolates;
        let overlaps = |from, to| -> Result<bool> { Ok(from < to && index.first_between(from, to, reach, &|_| true)? < to) };
        for (pos, c) in mine.iter().enumerate().rev() {
            if overlaps(object.before, self.isolated[c].end)? {
                let required = &mine[..=pos];
                if !top.starts_with(required) {
                    return Ok(false);
                }
                if required.len() > isolates.len() {
                    *isolates = required;
                }
                break;
            }
        }
        let Some(c) = top.get(common(mine, top)) else { return Ok(true) };
        let range = &self.isolated[c];
        Ok(!overlaps(object.before.max(range.start), range.end)?)
    }

    /// The first of the most objects from the top of `g` down whose flat art fits in the place of one of
    /// them, and the topmost such object. With `stay`, only the place of the topmost object counts.
    fn scan(&self, g: &[usize], top: usize, keeps_alpha: bool, stay: bool) -> Result<(usize, usize)> {
        let last = self.objects[top];
        let top_frame = &self.frames[last.frame];
        let span = (self.objects[g[0]].before, last.before);
        let chain = self.clips(top);
        // The objects outside each clip group and clipping layer of the topmost object, by how many of
        // those are around them, each with the number of items below it. That number falls.
        let mut places: Vec<Vec<(usize, usize)>> = vec![vec![]; chain.len() + 1];
        let (mut low, mut high, mut held) = (span.0, span.1, chain.len());
        let mut isolates: &[NodeId] = &[];
        let mut found = (g.len() - 1, top);
        for (k, &i) in g.iter().enumerate().rev() {
            let object = self.objects[i];
            let frame = &self.frames[object.frame];
            // An object that blends with the art below it does so only in its isolated groups.
            if frame.look != top_frame.look || !isolates.iter().all(|c| frame.isolates.contains(c)) {
                break;
            }
            if self.reads[i] {
                isolates = &frame.isolates;
            }
            if !self.fits_blends(i, &top_frame.isolates, &mut isolates)? {
                break;
            }
            let (down, up) = self.limits(i, g, span, keeps_alpha)?;
            (low, high) = (low.max(down), high.min(up));
            if low > high {
                break;
            }
            let clips = self.clips(i);
            held = held.min(common(clips, chain));
            if chain.starts_with(clips) && object.state == last.state && (!stay || i == top) {
                places[clips.len()].push((object.before, i));
            }
            let fits = |places: &Vec<(usize, usize)>| {
                let at = places.partition_point(|(before, _)| *before > high);
                places.get(at).filter(|(before, _)| *before >= low).map(|(_, i)| *i)
            };
            if let Some(place) = places[..=held].iter().filter_map(fits).max() {
                found = (k, place);
            }
        }
        Ok(found)
    }

    /// [`Self::scan`] without a place that an object of `g` reaches only by passing an object of
    /// another group that it overlaps.
    fn highest(&self, g: &[usize], top: usize, keeps_alpha: bool) -> Result<(usize, usize)> {
        let found = self.scan(g, top, keeps_alpha, false)?;
        if found.1 < top && self.passes_others(g, found.1)? { self.scan(g, top, keeps_alpha, true) } else { Ok(found) }
    }

    /// Whether an object of `g` overlaps one of another group between it and `place`, below it.
    fn passes_others(&self, g: &[usize], place: usize) -> Result<bool> {
        let Some(index) = &self.reach_index else { return Ok(false) };
        for &i in &g[g.partition_point(|&i| i <= place)..] {
            if let Some(reach) = self.reaches[i]
                && index.first_between(place + 1, i, reach, &|k| g.binary_search(&k).is_err())? < i
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Where the objects `g`, in paint order, flatten. `None` without objects. `layered` holds objects
    /// that keep their layer.
    pub(super) fn fit(&self, g: &[usize], keeps_alpha: bool, layered: &[NodeId]) -> Result<Option<Fit>> {
        let Some(&top) = g.last() else { return Ok(None) };
        let (start, place) = self.highest(g, top, keeps_alpha)?;
        if start == 0 {
            return Ok(Some(Fit::At(place)));
        }
        if let Some((over, apart)) = self.over_fills_and_apart(g, top)?
            && self.fits_under(&over, &apart, keeps_alpha, layered)?
        {
            return Ok(Some(Fit::Apart(over, apart)));
        }
        Ok(Some(Fit::From(start)))
    }

    /// The objects of `g` in clip groups and clipping layers that have a fill and don't hold every
    /// object, with the objects drawn over them or that fill, and the objects apart from those. `None`
    /// when `top`, the topmost object, is not apart, when no object is in such a group or layer, or when
    /// the objects apart have no place in common because a group or layer changes only some of them.
    fn over_fills_and_apart(&self, g: &[usize], top: usize) -> Result<Option<(Vec<usize>, Vec<usize>)>> {
        if self.fills.is_empty() {
            return Ok(None);
        }
        let chain = self.clips(top);
        let shared = g.iter().map(|&i| common(self.clips(i), chain)).min().unwrap_or(0);
        let look = |i: usize| self.frames[self.objects[i].frame].look;
        let mut covered: Option<Rect> = None;
        let mut fills: HashSet<usize> = HashSet::new();
        let (mut over, mut apart) = (vec![], vec![]);
        for &i in g {
            vectorcraft_doc::cancel::check()?;
            let mine: Vec<usize> = self.clips(i)[shared..].iter().filter_map(|c| self.fills.get(c).copied()).collect();
            if mine.is_empty() && (over.is_empty() || !self.touches(i, covered, &fills)?) {
                if look(i) != look(top) {
                    return Ok(None);
                }
                apart.push(i);
                continue;
            }
            covered = [covered, self.reaches[i]].into_iter().flatten().reduce(|a, b| a.union(b));
            // The topmost object is drawn over these.
            if covered.zip(self.reaches[top]).is_some_and(|(a, b)| a.intersect(b).area() > 0.0) {
                return Ok(None);
            }
            fills.extend(mine);
            over.push(i);
        }
        Ok((!over.is_empty() && over.last() != Some(&top)).then_some((over, apart)))
    }

    /// Whether object `i` can paint in `covered` or over one of `fills`, items.
    fn touches(&self, i: usize, covered: Option<Rect>, fills: &HashSet<usize>) -> Result<bool> {
        let (Some(reach), Some(index)) = (self.reaches[i], &self.index) else { return Ok(false) };
        if !finite(&reach) || covered.is_some_and(|c| c.intersect(reach).area() > 0.0) {
            return Ok(true);
        }
        // 1 pt for antialiasing.
        let near = reach.inflate(1.0, 1.0);
        let end = self.items.len();
        Ok(index.first_between(0, end, near, &|k| fills.contains(&k) && self.meets(&self.items[k], near))? < end)
    }

    /// Whether the flat art of objects `apart` goes under objects `over` (each in paint order): in the
    /// place of an object below the topmost one of `apart`, with none of `over` between the lowest one
    /// and that place. The objects of `apart` from that place up are in one kind of layer, and isolated
    /// alike when one of them is in `layered`.
    fn fits_under(&self, over: &[usize], apart: &[usize], keeps_alpha: bool, layered: &[NodeId]) -> Result<bool> {
        let (Some(&lowest), Some(&top)) = (apart.first(), apart.last()) else { return Ok(false) };
        let (start, place) = self.highest(apart, top, keeps_alpha)?;
        let isolates = |i: usize| &self.frames[self.objects[i].frame].isolates;
        let keeps_layer = || apart.iter().any(|&i| layered.contains(&self.roots[i]));
        Ok(start == 0
            && place != top
            && !over.iter().any(|i| (lowest..place).contains(i))
            && apart.iter().filter(|&&i| i >= place).all(|&i| self.objects[i].state == self.objects[top].state)
            && (!keeps_layer() || apart.iter().all(|&i| isolates(i) == isolates(top))))
    }

    /// Whether opaque flat art of `g` would hide something over objects `under` that it does not have
    /// in it: the paint of a clipping path, or an effect, opacity mask, knockout, fill or stroke of a
    /// group or layer around one of `under`. The objects of `g` and `near` are in paint order. Objects
    /// in `near` can paint where `g` can.
    pub(super) fn hides_look_of(&self, g: &[usize], under: Below<'_>, near: &[usize]) -> Result<bool> {
        let (Some(&lowest), Some(&top)) = (under.slices().filter_map(|slice| slice.first()).min(), g.last()) else { return Ok(false) };
        let from = self.objects[lowest].before;
        let undrawn = |k: usize, reach: Rect| {
            let item = &self.items[k];
            let drawn = match item.paints {
                Paints::Art | Paints::Blend => true,
                Paints::Fill => Self::holds(item, g) || under.holds(item),
                Paints::Background | Paints::Stroke => false,
            };
            !drawn && !item.joins && self.meets(item, reach)
        };
        let mut covered: Option<Rect> = None;
        for &i in g {
            let Some(reach) = self.reaches[i] else { continue };
            covered = Some(covered.map_or(reach, |c| c.union(reach)));
            let to = self.objects[i].before;
            if let Some(index) = &self.index
                && index.first_between(from, to, reach, &|k| undrawn(k, reach))? < to
            {
                return Ok(true);
            }
        }
        let around = &self.frames[self.objects[top].frame].undrawn;
        let changed = |i: usize| self.frames[self.objects[i].frame].undrawn.iter().any(|c| !around.contains(c));
        let meets = |i: usize| covered.zip(self.reaches[i]).is_some_and(|(a, b)| a.intersect(b).area() > 0.0);
        Ok(near.iter().any(|&i| changed(i) && meets(i)))
    }

    /// The objects of `below` that can paint in `area`, in paint order.
    pub(super) fn near(&self, below: Below<'_>, area: Rect) -> Result<Vec<usize>> {
        let mut found = self.near_slice(below.under, area)?;
        for slice in below.slices().skip(1) {
            found.extend(self.near_slice(slice, area)?);
        }
        if below.carried.is_some() {
            found.sort_unstable();
        }
        Ok(found)
    }

    /// Those of one sorted slice that can paint in `area`.
    fn near_slice(&self, among: &[usize], area: Rect) -> Result<Vec<usize>> {
        let mut found = vec![];
        let (Some(index), Some(&first), Some(&last)) = (&self.reach_index, among.first(), among.last()) else { return Ok(found) };
        let (mut next, end) = (first, last + 1);
        while next < end {
            let at = index.first_between(next, end, area, &|k| among.binary_search(&k).is_ok())?;
            if at < end {
                found.push(at);
            }
            next = at + 1;
        }
        Ok(found)
    }

    /// The objects to composite under flat art that covers `area` and whose topmost object is `top`:
    /// `near`, the objects of `staying` that can paint there below `place`, and one object that `draws`
    /// accepts from `under` for each clipping fill below `top`. All are in paint order.
    pub(super) fn backdrop(
        &self,
        (under, near): (Below<'_>, &[usize]),
        staying: &[usize],
        (top, place, area): (usize, usize, Rect),
        draws: Option<&dyn Fn(usize) -> bool>,
    ) -> Result<Vec<usize>> {
        let mut found = near.to_vec();
        found.extend(self.near_slice(&staying[..staying.partition_point(|&i| i < place)], area)?);
        if let Some((index, draws)) = self.index.as_ref().zip(draws).filter(|_| !self.fills.is_empty() && !under.is_empty()) {
            let (mut next, end) = (0, self.objects[top].before);
            let slices: Vec<_> = under.slices().collect();
            let holds = |k: usize| self.items[k].paints == Paints::Fill && under.holds(&self.items[k]);
            while next < end {
                let at = index.first_between(next, end, area, &holds)?;
                if at < end {
                    let held = &self.items[at].holds;
                    let first = |slice: &[usize]| {
                        slice[slice.partition_point(|&i| i < held.start)..].iter().copied().take_while(|i| held.contains(i)).find(|&i| draws(i))
                    };
                    found.extend(slices.iter().rev().copied().find_map(first));
                }
                next = at + 1;
            }
        }
        found.sort_unstable();
        found.dedup();
        Ok(found)
    }

    /// Whether object `i`, in a knockout group or on a knockout page, removes something in `area` that
    /// flattening leaves below it there: art that is not flattened, or the paint of a clipping path.
    pub(super) fn knocks_out_kept(&self, i: usize, area: Rect) -> Result<bool> {
        let object = self.objects[i];
        let frame = &self.frames[object.frame];
        let (item, _) = frame.element;
        let Some(index) = self.index.as_ref().filter(|_| frame.knockout && item < object.before) else { return Ok(false) };
        let paints = |k: usize| self.items[k].paints != Paints::Blend && self.meets(&self.items[k], area);
        Ok(index.first_between(item, object.before, area, &paints)? < object.before)
    }

    /// Whether object `i` removes art accepted by `counts` in `area` below both `i` and `end`.
    pub(super) fn knocks_out_one_of(&self, i: usize, area: Rect, end: usize, counts: &dyn Fn(usize) -> bool) -> Result<bool> {
        self.knocks_out_indexed(i, area, self.reach_index.as_ref(), end, counts)
    }

    /// Checks the indexed bounds within the knockout element's paint-order range.
    pub(super) fn knocks_out_indexed(
        &self,
        i: usize,
        area: Rect,
        index: Option<&LayerBounds>,
        end: usize,
        counts: &dyn Fn(usize) -> bool,
    ) -> Result<bool> {
        let frame = &self.frames[self.objects[i].frame];
        let (from, to) = (frame.element.1, end.min(i));
        let Some(index) = index.filter(|_| frame.knockout && from < to) else { return Ok(false) };
        Ok(index.first_between(from, to, area, counts)? < to)
    }
}
