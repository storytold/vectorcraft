//! How much memory a document keeps that another doesn't share: what an undo step costs.
//!
//! Documents share structure (`Arc<Node>` children, [`crate::Shared`] resources), so an old
//! version kept in the undo history holds only what the edits after it replaced. The estimate
//! walks two versions side by side and visits only what isn't shared: a subtree whose `Arc` both
//! hold costs nothing and isn't entered, so the walk is about as long as the edit was (plus a pass
//! over each changed child list). One walk gives both directions: what the older version keeps
//! that the newer one doesn't (the undo step's cost) and the other way round (the cost of the redo
//! step that undoing it makes), so undo and redo needn't walk again. It counts the heap the values
//! own (struct sizes, vector capacities, strings, JSON) plus a typical allocator overhead per
//! allocation, without following every last field: an estimate in the right ballpark, for a
//! memory budget, not an exact figure.

use std::collections::HashSet;
use std::mem::size_of;
use std::sync::Arc;

use craft_geom::{Affine, Anchor, PathData, SubPath};
use serde_json::Value;
use vectorcraft_color::{Paint, Swatch, SwatchGroup};

use crate::live::{BlendSpec, EnvelopeKind};
use crate::text::{ParaStyle, TextObject, TextRun, TextStyleDef};
use crate::{Appearance, AppearanceItem, Document, Effect, GraphicStyle, ImageObject, Node, NodeExtras, NodeKind, SavedSelection, Shared};

/// Bookkeeping and rounding a typical allocator adds to each allocation.
const ALLOC: usize = 16;
/// An `Arc`'s two reference counts.
const ARC: usize = 16;
/// The kinds of node this doesn't break down (meshes, repeats' settings, placed documents…): a
/// typical size of what they own besides the node.
const OTHER_KIND: usize = 256;

impl Document {
    /// Roughly how many bytes of heap this document keeps that `newer` doesn't share with it: what
    /// keeping this version in the undo history costs while `newer` (a later version) is kept too.
    /// Visits only the parts that aren't shared (see the [module docs](self)).
    pub fn retained_bytes(&self, newer: &Document) -> usize {
        self.retained_bytes_each(newer).0
    }

    /// [`Document::retained_bytes`] both ways in one walk: what this document keeps that `other`
    /// doesn't share, and what `other` keeps that this one doesn't.
    pub fn retained_bytes_each(&self, other: &Document) -> (usize, usize) {
        if std::ptr::eq(self, other) {
            return (0, 0);
        }
        let own = size_of::<Document>() + ALLOC + ARC;
        let mut w = Walk {
            docs: [self, other],
            seen: [None, None],
            bytes: [own, own],
            appearances: Default::default(),
            text_chunks: Default::default(),
            counted_text_chunks: Default::default(),
        };
        w.list(&self.layers, &other.layers);
        for i in 0..self.symbols.len().max(other.symbols.len()) {
            match (self.symbols.get(i), other.symbols.get(i)) {
                (Some(a), Some(b)) => w.pair(&a.art, &b.art),
                (a, b) => {
                    a.into_iter().for_each(|a| w.alone(0, &a.art));
                    b.into_iter().for_each(|b| w.alone(1, &b.art));
                }
            }
        }
        for i in 0..self.patterns.len().max(other.patterns.len()) {
            match (self.patterns.get(i), other.patterns.get(i)) {
                (Some(a), Some(b)) => w.list(&a.art, &b.art),
                (a, b) => {
                    a.into_iter().flat_map(|a| &a.art).for_each(|n| w.alone(0, n));
                    b.into_iter().flat_map(|b| &b.art).for_each(|n| w.alone(1, n));
                }
            }
        }
        let [mut a, mut b] = w.bytes;
        a += self.lists_bytes() + self.resources_bytes(other);
        b += other.lists_bytes() + other.resources_bytes(self);
        (a, b)
    }

    /// The symbol and pattern lists themselves (their art is counted as nodes).
    fn lists_bytes(&self) -> usize {
        vec_bytes(&self.symbols)
            + self.symbols.iter().map(|s| s.name.capacity()).sum::<usize>()
            + vec_bytes(&self.patterns)
            + self.patterns.iter().map(|p| p.name.capacity()).sum::<usize>()
    }

    /// The document-wide lists and settings: a copy of the document copies those that aren't
    /// [`Shared`]; the shared ones count only when `newer` has its own.
    fn resources_bytes(&self, newer: &Document) -> usize {
        fn shared<T>(a: &Shared<T>, b: &Shared<T>, f: impl FnOnce(&T) -> usize) -> usize {
            if Shared::ptr_eq(a, b) { 0 } else { ALLOC + ARC + f(a) }
        }
        let mut n = 0;
        n += vec_bytes(&self.artboards) + self.artboards.iter().map(|a| a.name.capacity()).sum::<usize>();
        n += vec_bytes(&self.saved_guides) + vec_bytes(&self.views) + vec_bytes(&self.slices) + vec_bytes(&self.assets);
        n += vec_bytes(&self.text_threads) + self.text_threads.iter().map(vec_bytes).sum::<usize>();
        n += self.images.iter().map(|(k, b)| 4 * size_of::<usize>() + k.capacity() + b.mime.capacity() + size_of_val(b)).sum::<usize>();
        n += map_bytes(&self.export_settings) + map_bytes(&self.extra) + self.print_setup.as_ref().map_or(0, json_bytes);
        n += self.title.capacity();
        n += shared(&self.swatches, &newer.swatches, |s| swatches_bytes(s));
        n += shared(&self.swatch_groups, &newer.swatch_groups, |g| {
            vec_bytes(g) + g.iter().map(|g: &SwatchGroup| g.name.capacity() + swatches_bytes(&g.swatches)).sum::<usize>()
        });
        n += shared(&self.graphic_styles, &newer.graphic_styles, |g| {
            vec_bytes(g) + g.iter().map(|g: &GraphicStyle| g.name.capacity() + appearance_heap_bytes(&g.appearance)).sum::<usize>()
        });
        let styles = |s: &Vec<TextStyleDef>| vec_bytes(s) + s.iter().map(|s| s.name.capacity() + map_bytes(&s.attrs)).sum::<usize>();
        n += shared(&self.char_styles, &newer.char_styles, styles);
        n += shared(&self.para_styles, &newer.para_styles, styles);
        n += shared(&self.composite_fonts, &newer.composite_fonts, |c| {
            let part = |p: &crate::CompositePart| p.font.capacity() + p.style.capacity();
            let custom = |f: &crate::CompositeFont| {
                vec_bytes(&f.custom) + f.custom.iter().map(|s| s.name.capacity() + s.characters.capacity() + part(&s.part)).sum::<usize>()
            };
            vec_bytes(c)
                + c.iter()
                    .map(|f| f.name.capacity() + crate::CharClass::ALL.into_iter().map(|k| part(f.parts.get(k))).sum::<usize>() + custom(f))
                    .sum::<usize>()
        });
        n += shared(&self.kinsoku_sets, &newer.kinsoku_sets, |k| {
            vec_bytes(k)
                + k.iter()
                    .map(|s: &crate::KinsokuSet| {
                        s.name.capacity()
                            + vec_bytes(&s.cannot_start)
                            + vec_bytes(&s.cannot_end)
                            + vec_bytes(&s.hanging)
                            + vec_bytes(&s.inseparable)
                            + s.inseparable.iter().map(String::capacity).sum::<usize>()
                    })
                    .sum::<usize>()
        });
        n += shared(&self.saved_selections, &newer.saved_selections, |s| {
            vec_bytes(s) + s.iter().map(|s: &SavedSelection| s.name.capacity() + vec_bytes(&s.objects)).sum::<usize>()
        });
        n += shared(&self.variables, &newer.variables, |v| {
            // Map entries: the key and value plus a share of the tree's nodes.
            let entry = 2 * size_of::<usize>();
            vec_bytes(&v.variables)
                + v.variables.iter().map(|v| v.name.capacity()).sum::<usize>()
                + vec_bytes(&v.datasets)
                + v.datasets.iter().map(|d| d.name.capacity() + d.values.keys().map(|k| entry + k.capacity() + 32).sum::<usize>()).sum::<usize>()
                + v.bindings.values().map(|b| entry + 8 + b.iter().map(|s| entry + s.capacity()).sum::<usize>()).sum::<usize>()
        });
        n += shared(&self.unknown, &newer.unknown, map_bytes);
        n
    }
}

/// One estimate in progress: two documents walked side by side.
struct Walk<'a> {
    docs: [&'a Document; 2],
    /// For each side, every node the other document holds (by address), built the first time a
    /// node of that side that the other may share has no counterpart in place: then a node moved
    /// elsewhere (grouped, say) is still found shared.
    seen: [Option<HashSet<usize>>; 2],
    /// For each side, what it keeps that the other doesn't.
    bytes: [usize; 2],
    /// For each side, the appearances counted so far (by address): objects that share one (a
    /// graphic style applied to them all) count it once.
    appearances: [HashSet<usize>; 2],
    /// Anchor chunks held anywhere by the other document, built as soon as a text frame is counted.
    text_chunks: [Option<HashSet<usize>>; 2],
    /// Anchor chunks already counted across all text nodes on each side.
    counted_text_chunks: [HashSet<usize>; 2],
}

impl Walk<'_> {
    /// Two versions of a child list: the nodes in the same place on both sides (the same `Arc`, or
    /// versions of the same object) are compared in place; the others (inserted, deleted, moved)
    /// may still be shared from elsewhere.
    fn list(&mut self, a: &[Arc<Node>], b: &[Arc<Node>]) {
        let same = |x: &Arc<Node>, y: &Arc<Node>| Arc::ptr_eq(x, y) || x.id == y.id;
        // In place from the start and from the end: an insertion or deletion shifts only what is
        // between.
        let head = a.iter().zip(b).take_while(|(x, y)| same(x, y)).count();
        let (a_rest, b_rest) = (a.get(head..).unwrap_or_default(), b.get(head..).unwrap_or_default());
        let tail = a_rest.iter().rev().zip(b_rest.iter().rev()).take_while(|(x, y)| same(x, y)).count();
        for (x, y) in a.iter().zip(b).take(head).chain(a_rest.iter().rev().zip(b_rest.iter().rev()).take(tail)) {
            self.pair(x, y);
        }
        let a_mid = a_rest.get(..a_rest.len().saturating_sub(tail)).unwrap_or_default();
        let b_mid = b_rest.get(..b_rest.len().saturating_sub(tail)).unwrap_or_default();
        for i in 0..a_mid.len().max(b_mid.len()) {
            match (a_mid.get(i), b_mid.get(i)) {
                (Some(x), Some(y)) if same(x, y) => self.pair(x, y),
                (x, y) => {
                    x.into_iter().for_each(|x| self.alone(0, x));
                    y.into_iter().for_each(|y| self.alone(1, y));
                }
            }
        }
    }

    /// Node `a` and `b` in the same place on the two sides: nothing when they are the same `Arc`,
    /// both nodes and what under them isn't shared when they are versions of the same object.
    fn pair(&mut self, a: &Arc<Node>, b: &Arc<Node>) {
        if Arc::ptr_eq(a, b) {
            return;
        }
        if a.id != b.id {
            self.alone(0, a);
            self.alone(1, b);
            return;
        }
        let has_text_frame = |n: &Node| matches!(&n.kind, NodeKind::Text(t) if text_frame_paths(t).next().is_some());
        if has_text_frame(a) || has_text_frame(b) {
            self.ensure_text_chunks(0);
            self.ensure_text_chunks(1);
        }
        self.bytes[0] += node_bytes(a, Some(b), &mut self.appearances[0], self.text_chunks[0].as_ref(), &mut self.counted_text_chunks[0]);
        self.bytes[1] += node_bytes(b, Some(a), &mut self.appearances[1], self.text_chunks[1].as_ref(), &mut self.counted_text_chunks[1]);
        match (a.children(), b.children()) {
            (Some(x), Some(y)) => self.list(x, y),
            (x, y) => {
                x.into_iter().flatten().for_each(|c| self.alone(0, c));
                y.into_iter().flatten().for_each(|c| self.alone(1, c));
            }
        }
        match (&a.extras().mask, &b.extras().mask) {
            (Some(x), Some(y)) => self.pair(&x.art, &y.art),
            (x, y) => {
                x.iter().for_each(|m| self.alone(0, &m.art));
                y.iter().for_each(|m| self.alone(1, &m.art));
            }
        }
    }

    /// Node `n` of side `side` without a counterpart in place, and what under it the other side
    /// doesn't hold.
    fn alone(&mut self, side: usize, n: &Arc<Node>) {
        if self.other_holds(side, n) {
            return;
        }
        if matches!(&n.kind, NodeKind::Text(t) if text_frame_paths(t).next().is_some()) && self.text_chunks[side].is_none() {
            self.ensure_text_chunks(side);
        }
        if let (Some(b), Some(counted)) = (self.bytes.get_mut(side), self.appearances.get_mut(side)) {
            *b += node_bytes(n, None, counted, self.text_chunks[side].as_ref(), &mut self.counted_text_chunks[side]);
        }
        for c in n.children().into_iter().flatten() {
            self.alone(side, c);
        }
        if let Some(m) = &n.extras().mask {
            self.alone(side, &m.art);
        }
    }

    fn ensure_text_chunks(&mut self, side: usize) {
        if self.text_chunks[side].is_some() {
            return;
        }
        type OwnershipIndex = HashSet<usize>;
        type CachedIndex = (std::sync::Weak<Node>, Arc<OwnershipIndex>);
        thread_local! {
            static OWNERSHIP: std::cell::RefCell<std::collections::BTreeMap<usize, CachedIndex>> = const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
        }
        fn index(n: &Arc<Node>, cache: &mut std::collections::BTreeMap<usize, CachedIndex>) -> Arc<OwnershipIndex> {
            let key = Arc::as_ptr(n) as usize;
            if let Some((owner, chunks)) = cache.get(&key)
                && owner.upgrade().is_some_and(|owner| Arc::ptr_eq(&owner, n))
            {
                return chunks.clone();
            }
            let mut chunks = HashSet::new();
            let mut path_chunks = |path: &PathData| {
                chunks.extend(path.subpaths.iter().flat_map(|sp| sp.anchors.chunk_allocations().map(|(id, _)| id)));
            };
            match &n.kind {
                NodeKind::Text(t) => {
                    text_frame_paths(t).for_each(&mut path_chunks);
                    if let crate::TextKind::OnPath { path, .. } = &t.kind {
                        path_chunks(path);
                    }
                }
                NodeKind::Path { path, live, .. } => {
                    path_chunks(path);
                    if let Some(crate::LiveShape::Path { base, .. }) = live.as_deref() {
                        path_chunks(base);
                    }
                }
                _ => {}
            }
            for child in n.children().into_iter().flatten() {
                chunks.extend(index(child, cache).iter().copied());
            }
            if let Some(mask) = &n.extras().mask {
                chunks.extend(index(&mask.art, cache).iter().copied());
            }
            let chunks = Arc::new(chunks);
            if cache.len() < 1024 {
                cache.insert(key, (Arc::downgrade(n), chunks.clone()));
            }
            chunks
        }
        let other = self.docs[1 - side];
        let mut chunks = HashSet::new();
        OWNERSHIP.with_borrow_mut(|cache| {
            cache.retain(|_, (owner, _)| owner.strong_count() > 0);
            for root in other.layers.iter().chain(other.symbols.iter().map(|s| &s.art)).chain(other.patterns.iter().flat_map(|p| &p.art)) {
                chunks.extend(index(root, cache).iter().copied());
            }
        });
        self.text_chunks[side] = Some(chunks);
    }

    /// Whether the document across from `side` holds node `n` somewhere.
    fn other_holds(&mut self, side: usize, n: &Arc<Node>) -> bool {
        // Held only where it was found: not in the other document (which would hold it too). So
        // new art inserted by the edit is told apart without looking.
        if Arc::strong_count(n) == 1 {
            return false;
        }
        let (Some(other), Some(seen)) = (self.docs.get(1 - side.min(1)), self.seen.get_mut(side)) else { return false };
        let seen = seen.get_or_insert_with(|| {
            fn add(n: &Arc<Node>, out: &mut HashSet<usize>) {
                // A node already seen was entered already (a node shared within the document).
                if !out.insert(Arc::as_ptr(n) as usize) {
                    return;
                }
                for c in n.children().into_iter().flatten() {
                    add(c, out);
                }
                if let Some(m) = &n.extras().mask {
                    add(&m.art, out);
                }
            }
            let mut out = HashSet::new();
            let roots = other.layers.iter().chain(other.symbols.iter().map(|s| &s.art)).chain(other.patterns.iter().flat_map(|p| &p.art));
            for n in roots {
                add(n, &mut out);
            }
            out
        });
        seen.contains(&(Arc::as_ptr(n) as usize))
    }
}

/// One node's own heap: the node, and what it owns besides its children and mask art (counted
/// as nodes of their own). Its appearance counts unless `other`, its other version, shares it, or
/// another node of the same side shares it and was counted already (its address is in `counted`).
fn node_bytes(
    n: &Node,
    other: Option<&Node>,
    counted: &mut HashSet<usize>,
    shared_text_chunks: Option<&HashSet<usize>>,
    counted_text_chunks: &mut HashSet<usize>,
) -> usize {
    fn boxed<T>(b: &Option<Box<T>>) -> usize {
        b.as_ref().map_or(0, |_| ALLOC + size_of::<T>())
    }
    let mut b = ALLOC + ARC + size_of::<Node>();
    b += n.name.as_ref().map_or(0, String::capacity);
    if !other.is_some_and(|m| Shared::ptr_eq(&m.appearance, &n.appearance)) && counted.insert(&*n.appearance as *const Appearance as usize) {
        b += ALLOC + ARC + appearance_heap_bytes(&n.appearance);
    }
    if let Some(e) = n.extras_box() {
        b += ALLOC + size_of::<NodeExtras>();
        b += boxed(&e.mask) + boxed(&e.graph) + boxed(&e.shaper) + boxed(&e.attrs) + boxed(&e.slice) + boxed(&e.perspective);
        b += e.attrs.as_deref().map_or(0, attrs_bytes);
        b += boxed(&e.dimension) + boxed(&e.live_paint_gaps) + boxed(&e.colorize);
        b += e
            .color_mask
            .as_deref()
            .map_or(0, |m| ALLOC + size_of::<crate::color_mask::ColorMask>() + m.key.capacity() + m.from.capacity() + m.colors.capacity() * 3);
        b += e.trace.as_ref().map_or(0, |t| ALLOC + size_of::<Value>() + json_bytes(t));
        b += e.flare.as_ref().map_or(0, |f| ALLOC + size_of::<crate::flare::FlareSpec>() + json_bytes(&f.params));
        b += e
            .generated
            .as_ref()
            .map_or(0, |g| ALLOC + size_of::<crate::generated::GeneratedArt>() + g.plugin.capacity() + g.name.capacity() + map_bytes(&g.params));
        b += e.intertwine.as_deref().map_or(0, |a| ALLOC + size_of::<PathData>() + path_bytes(a));
        if e.intertwine_tiers.capacity() > 0 {
            b += ALLOC + e.intertwine_tiers.capacity() * size_of::<PathData>() + e.intertwine_tiers.iter().map(path_bytes).sum::<usize>();
        }
        b += e.symbol_overrides.capacity() * size_of::<crate::SymbolOverride>();
        b += e.objects_on_path.as_deref().map_or(0, |o| {
            ALLOC + size_of::<crate::objects_on_path::ObjectsOnPath>() + o.members.capacity() * size_of::<crate::objects_on_path::Member>()
        });
    }
    b += match &n.kind {
        NodeKind::Path { path, live, .. } => {
            let was = other.and_then(|o| match &o.kind {
                NodeKind::Path { path, .. } => Some(path),
                _ => None,
            });
            path_bytes_besides(path, was) + boxed(live)
        }
        NodeKind::Layer { children, .. }
        | NodeKind::Group { children, .. }
        | NodeKind::Compound { children, .. }
        | NodeKind::Intertwine { children } => vec_bytes(children),
        NodeKind::Blend { children, .. } => vec_bytes(children) + ALLOC + size_of::<BlendSpec>(),
        NodeKind::Envelope { content, .. } => vec_bytes(content) + 2 * ALLOC + size_of::<EnvelopeKind>() + size_of::<Affine>(),
        NodeKind::Repeat(r) => vec_bytes(&r.source) + OTHER_KIND,
        NodeKind::Text(t) => ALLOC + text_bytes(t) + text_frame_bytes(t, shared_text_chunks, counted_text_chunks),
        NodeKind::Image(im) => ALLOC + size_of::<ImageObject>() + im.key.capacity(),
        NodeKind::SymbolInstance { symbol, .. } => symbol.capacity(),
        _ => OTHER_KIND,
    };
    b
}

fn path_bytes(p: &PathData) -> usize {
    path_bytes_besides(p, None)
}

fn text_frame_paths(t: &TextObject) -> impl Iterator<Item = &PathData> {
    let frame = match &t.kind {
        crate::TextKind::Area { frame } => Some(frame),
        _ => None,
    };
    let base = match t.frame_corners.as_deref() {
        Some(crate::LiveShape::Path { base, .. }) => Some(base),
        _ => None,
    };
    frame.into_iter().chain(base)
}

fn text_frame_bytes(t: &TextObject, shared: Option<&HashSet<usize>>, counted: &mut HashSet<usize>) -> usize {
    // A drawn contour may share anchor chunks with its live base or the other history version.
    // Its chunks are already indexed in `shared`; count only allocations retained here.
    let has_frame_paths =
        matches!(&t.kind, crate::TextKind::Area { .. }) || matches!(t.frame_corners.as_deref(), Some(crate::LiveShape::Path { .. }));
    let geometry: usize = if has_frame_paths { text_frame_paths(t).map(|p| path_bytes_excluding(p, counted, None, shared)).sum() } else { 0 };
    geometry
        + t.frame_corners.as_deref().map_or(0, |live| {
            ALLOC
                + size_of::<crate::LiveShape>()
                + match live {
                    crate::LiveShape::Path { radii, kinds, .. }
                    | crate::LiveShape::Polygon { radii, kinds, .. }
                    | crate::LiveShape::Star { radii, kinds, .. } => vec_bytes(radii) + vec_bytes(kinds),
                    _ => 0,
                }
        })
}

/// [`path_bytes`] without the anchor chunks that `other` (another version of the path) holds too:
/// a version made by changing one anchor shares every chunk but the one it changed.
fn path_bytes_besides(p: &PathData, other: Option<&PathData>) -> usize {
    let mut shared: HashSet<usize> =
        other.map(|o| o.subpaths.iter().flat_map(|s| s.anchors.chunk_allocations()).map(|(id, _)| id).collect()).unwrap_or_default();
    path_bytes_counted(p, &mut shared)
}

fn path_bytes_counted(p: &PathData, counted: &mut HashSet<usize>) -> usize {
    path_bytes_excluding(p, counted, None, None)
}

fn path_bytes_excluding(p: &PathData, counted: &mut HashSet<usize>, excluded: Option<&HashSet<usize>>, shared: Option<&HashSet<usize>>) -> usize {
    let chunk = ALLOC + ARC + size_of::<Vec<Anchor>>() + ALLOC;
    let anchors: usize = p
        .subpaths
        .iter()
        .map(|s| {
            let table = s.anchors.table_bytes();
            let own: usize = s
                .anchors
                .chunk_allocations()
                .filter(|(id, _)| !excluded.is_some_and(|set| set.contains(id)) && !shared.is_some_and(|set| set.contains(id)) && counted.insert(*id))
                .map(|(_, capacity)| chunk + capacity * size_of::<Anchor>())
                .sum();
            if table == 0 { own } else { ALLOC + table + own }
        })
        .sum();
    anchors + if p.subpaths.capacity() == 0 { 0 } else { ALLOC + p.subpaths.capacity() * size_of::<SubPath>() }
}

fn text_bytes(t: &TextObject) -> usize {
    size_of::<TextObject>()
        + vec_bytes(&t.runs)
        + t.runs.iter().map(|r: &TextRun| r.text.capacity()).sum::<usize>()
        + t.paras.capacity() * size_of::<ParaStyle>()
        + vec_bytes(&t.wrap)
        + vec_bytes(&t.cached_baselines)
}

/// Approximate retained memory of an appearance and its owned buffers, without serialization.
pub fn appearance_heap_bytes(a: &Appearance) -> usize {
    size_of::<Appearance>()
        + vec_bytes(&a.items)
        + a.items
            .iter()
            .map(|item| {
                let paint = paint_heap_bytes(item.paint());
                let effects = effects_heap(item.effects());
                let stroke = match item {
                    AppearanceItem::Stroke(s) => {
                        s.dash.as_ref().map_or(0, |d| vec_bytes(&d.pattern))
                            + s.profile.as_ref().map_or(0, |p| vec_bytes(&p.points))
                            + [&s.pressure, &s.tilt, &s.wheel].into_iter().flatten().map(|p| vec_bytes(&p.points)).sum::<usize>()
                            + [&s.bearing, &s.rotation].into_iter().flatten().map(|p| vec_bytes(&p.points)).sum::<usize>()
                            + s.brush.as_ref().map_or(0, String::capacity)
                    }
                    _ => 0,
                };
                paint + effects + stroke
            })
            .sum::<usize>()
        + effects_heap(&a.effects)
}

fn effects_heap(effects: &Vec<Effect>) -> usize {
    vec_bytes(effects) + effects.iter().map(|e| e.id.capacity() + json_bytes(&e.params)).sum::<usize>()
}

/// Approximate heap retained by one paint, without serializing it.
pub fn paint_heap_bytes(p: &Paint) -> usize {
    match p {
        Paint::Solid { swatch, .. } => swatch.as_ref().map_or(0, String::capacity),
        Paint::Gradient(g) => {
            ALLOC
                + size_of_val(&**g)
                + vec_bytes(&g.gradient.stops)
                + g.gradient.stops.iter().map(|s| s.swatch.as_ref().map_or(0, String::capacity)).sum::<usize>()
                + g.swatch.as_ref().map_or(0, String::capacity)
                + g.freeform.as_ref().map_or(0, |f| vec_bytes(&f.points) + vec_bytes(&f.lines) + f.lines.iter().map(vec_bytes).sum::<usize>())
        }
        Paint::Pattern { pattern, .. } => pattern.capacity(),
        Paint::None => 0,
    }
}

fn swatches_bytes(s: &[Swatch]) -> usize {
    ALLOC + std::mem::size_of_val(s) + s.iter().map(|w| w.name.capacity() + paint_heap_bytes(&w.paint)).sum::<usize>()
}

/// The heap an object's attributes own: their text, data, events, classes, foreign attributes and
/// tags.
fn attrs_bytes(a: &crate::ObjectAttributes) -> usize {
    let pairs = |v: &Vec<(String, String)>| vec_bytes(v) + v.iter().map(|(k, v)| k.capacity() + v.capacity()).sum::<usize>();
    a.url.capacity()
        + a.note.capacity()
        + pairs(&a.data)
        + pairs(&a.events)
        + vec_bytes(&a.classes)
        + a.classes.iter().map(String::capacity).sum::<usize>()
        + vec_bytes(&a.foreign)
        + a.foreign.iter().map(|f| f.ns.capacity() + f.prefix.capacity() + f.name.capacity() + f.value.capacity()).sum::<usize>()
        + vec_bytes(&a.tags)
        + a.tags.iter().map(|t| t.name.capacity() + t.value.capacity()).sum::<usize>()
}

/// A vector's buffer (not what its elements own).
fn vec_bytes<T>(v: &Vec<T>) -> usize {
    if v.capacity() == 0 { 0 } else { ALLOC + v.capacity() * size_of::<T>() }
}

fn map_bytes(m: &serde_json::Map<String, Value>) -> usize {
    m.iter().map(|(k, v)| ALLOC + 4 * size_of::<usize>() + k.capacity() + size_of::<Value>() + json_bytes(v)).sum()
}

/// The heap a JSON value owns.
fn json_bytes(v: &Value) -> usize {
    match v {
        Value::String(s) => s.capacity(),
        Value::Array(a) => vec_bytes(a) + a.iter().map(json_bytes).sum::<usize>(),
        Value::Object(m) => map_bytes(m),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::shapes;

    fn doc_with_rects(n: usize) -> Document {
        let mut d = Document::new(1000.0, 1000.0);
        let layer = d.layers[0].id;
        for i in 0..n {
            let id = d.alloc_id();
            let r = shapes::rectangle(kurbo::Rect::new(i as f64, 0.0, i as f64 + 10.0, 10.0));
            d.insert(Some(layer), usize::MAX, Node::path(id, r, Appearance::default_art())).unwrap();
        }
        d
    }

    #[test]
    fn every_pen_recording_of_a_stroke_counts() {
        use crate::{AngleProfile, PressureProfile};
        let plain = Appearance::default_art();
        let base = appearance_heap_bytes(&plain);
        let ramp = || PressureProfile { points: (0..100).map(|i| (f64::from(i) / 99.0, 0.5)).collect() };
        let turn = || AngleProfile { points: (0..100).map(|i| (f64::from(i) / 99.0, 10.0)).collect() };
        for i in 0..5 {
            let mut a = plain.clone();
            let s = a.stroke_mut().unwrap();
            match i {
                0 => s.pressure = Some(ramp()),
                1 => s.tilt = Some(ramp()),
                2 => s.bearing = Some(turn()),
                3 => s.rotation = Some(turn()),
                _ => s.wheel = Some(ramp()),
            }
            assert!(appearance_heap_bytes(&a) >= base + 100 * size_of::<(f64, f64)>(), "recording {i}");
        }
    }

    #[test]
    fn an_unchanged_copy_keeps_nothing_of_its_own() {
        let d = doc_with_rects(10);
        let copy = d.clone();
        // Only the document itself and its own lists: no node, no shared resource.
        assert!(d.retained_bytes(&copy) < 2048, "{}", d.retained_bytes(&copy));
        assert_eq!(d.retained_bytes(&d), 0);
    }

    /// Moving every rectangle: each keeps its old node and anchors (its appearance stays shared).
    /// The process grew by about 775 bytes per moved rectangle when measured (#1244), about 490
    /// once nodes kept their rarely set parts out of line.
    #[test]
    fn moving_rectangles_costs_their_nodes() {
        let n = 1000;
        let before = doc_with_rects(n);
        let mut after = before.clone();
        let ids: Vec<_> = after.layers[0].children().unwrap().iter().map(|c| c.id).collect();
        for id in ids {
            let node = after.node_mut(id).unwrap();
            if let NodeKind::Path { path, .. } = &mut node.kind {
                for a in path.subpaths.iter_mut().flat_map(|s| s.anchors.iter_mut()) {
                    a.p.x += 5.0;
                }
            }
        }
        let per = before.retained_bytes(&after) / n;
        assert!((400..1200).contains(&per), "{per} bytes per moved rectangle");
    }

    /// An object's attributes count with their text: a version of a rectangle with a long tag and
    /// a long note keeps both.
    #[test]
    fn tags_and_notes_count() {
        let before = doc_with_rects(1);
        let mut after = before.clone();
        let id = after.layers[0].children().unwrap()[0].id;
        after.node_mut(id).unwrap().edit_attrs(|a| {
            a.note = "n".repeat(30_000);
            a.tags.push(crate::ObjectTag { id: 1, name: "size".into(), value: "v".repeat(60_000) });
        });
        let bytes = after.retained_bytes(&before);
        assert!(bytes >= 90_000, "{bytes} bytes for a rectangle with 90,000 bytes of attributes");
    }

    #[test]
    fn live_area_corner_geometry_counts_toward_retained_memory() {
        let before = Document::new(1000.0, 1000.0);
        let radii = vec![8.0; 1024];
        let kinds = vec![craft_geom::shapes::CornerKind::Chamfer; 1024];
        for live in [
            crate::LiveShape::Path {
                base: shapes::rectangle(kurbo::Rect::new(0.0, 0.0, 100.0, 50.0)),
                radii: radii.clone(),
                kinds: kinds.clone(),
                radii_relative: false,
            },
            crate::LiveShape::Polygon {
                radius: 100.0,
                sides: 4,
                xf: Affine::IDENTITY,
                radii: radii.clone(),
                kinds: kinds.clone(),
                radii_relative: false,
            },
            crate::LiveShape::Star { r1: 100.0, r2: 50.0, points: 4, xf: Affine::IDENTITY, radii, kinds, radii_relative: false },
        ] {
            let mut after = before.clone();
            let mut text = crate::TextObject::point(craft_geom::Point::ZERO, "Frame", crate::CharStyle::default());
            text.kind = crate::TextKind::Area { frame: live.to_path() };
            text.frame_corners = Some(Box::new(live));
            let id = after.alloc_id();
            let layer = after.layers[0].id;
            after.insert(Some(layer), usize::MAX, Node::new(id, NodeKind::Text(Box::new(text)))).unwrap();
            let bytes = after.retained_bytes(&before);
            assert!(bytes >= 1024 * (size_of::<f64>() + size_of::<craft_geom::shapes::CornerKind>()), "{bytes} bytes for live area corners");
        }
    }

    #[test]
    fn drawn_area_frame_allocations_are_counted_once_across_history() {
        let empty = Document::new(1000.0, 1000.0);
        let mut before = empty.clone();
        let mut base = shapes::rectangle(kurbo::Rect::new(0.0, 0.0, 100.0, 50.0));
        base.subpaths[0].anchors = (0..4096).map(|i| Anchor::corner(craft_geom::Point::new(i as f64, 0.0))).collect();
        let mut text = crate::TextObject::point(craft_geom::Point::ZERO, "Frame", crate::CharStyle::default());
        text.kind = crate::TextKind::Area { frame: base.clone() };
        text.frame_corners = Some(Box::new(crate::LiveShape::Path { base: base.clone(), radii: vec![], kinds: vec![], radii_relative: false }));
        let id = before.alloc_id();
        let layer = before.layers[0].id;
        before.insert(Some(layer), usize::MAX, Node::new(id, NodeKind::Text(Box::new(text)))).unwrap();
        let shared = before.retained_bytes(&empty);
        let mut after = before.clone();
        let NodeKind::Text(t) = &mut after.node_mut(id).unwrap().kind else { panic!("area fixture") };
        // Identical geometry, but independently owned anchor chunks in the drawn contour.
        let mut drawn = base.clone();
        drawn.subpaths[0].anchors = base.subpaths[0].anchors.iter().copied().collect();
        t.kind = crate::TextKind::Area { frame: drawn };
        let separate = after.retained_bytes(&empty);
        assert!(separate >= shared + 4096 * size_of::<Anchor>(), "drawn geometry counts independently of live vectors");
        assert!(shared > 4096 * size_of::<Anchor>() && shared < 2 * 4096 * size_of::<Anchor>(), "shared base/frame chunks count once");
        assert!(before.retained_bytes(&after) < 8192, "the other version still owns all the old chunks through its base");
        assert!(after.retained_bytes(&before) >= 4096 * size_of::<Anchor>(), "the newly allocated contour is retained");
    }

    #[test]
    fn deleting_a_duplicated_frame_does_not_retain_chunks_held_by_another_id() {
        let mut original = Document::new(1000.0, 1000.0);
        let mut base = shapes::rectangle(kurbo::Rect::new(0.0, 0.0, 100.0, 50.0));
        base.subpaths[0].anchors = (0..4096).map(|i| Anchor::corner(craft_geom::Point::new(i as f64, 0.0))).collect();
        let mut t = TextObject::point(craft_geom::Point::ZERO, "Frame", crate::CharStyle::default());
        t.kind = crate::TextKind::Area { frame: base.clone() };
        t.frame_corners = Some(Box::new(crate::LiveShape::Path { base, radii: vec![], kinds: vec![], radii_relative: false }));
        let id = original.alloc_id();
        let layer = original.layers[0].id;
        original.insert(Some(layer), usize::MAX, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
        for independent in [false, true] {
            let mut duplicated = original.clone();
            let mut copy = original.node(id).unwrap().clone();
            copy.id = duplicated.alloc_id();
            if independent && let NodeKind::Text(t) = &mut copy.kind {
                let crate::TextKind::Area { frame } = &mut t.kind else { panic!("area fixture") };
                frame.subpaths[0].anchors = frame.subpaths[0].anchors.iter().copied().collect();
            }
            let copy_id = copy.id;
            duplicated.insert(Some(layer), usize::MAX, copy).unwrap();
            let mut removed = duplicated.clone();
            removed.remove(copy_id).unwrap();
            let retained = duplicated.retained_bytes(&removed);
            if independent {
                assert!(retained >= 4096 * size_of::<Anchor>(), "independent drawn chunks count: {retained}");
            } else {
                assert!(retained < 16384, "shared chunks are still held under the original ID: {retained}");
            }
            assert_eq!(duplicated.retained_bytes_each(&removed), (retained, removed.retained_bytes(&duplicated)));
        }
    }

    #[test]
    fn deleting_all_copies_counts_their_shared_frame_chunks_once() {
        let mut duplicated = Document::new(1000.0, 1000.0);
        let mut base = shapes::rectangle(kurbo::Rect::new(0.0, 0.0, 100.0, 50.0));
        base.subpaths[0].anchors = (0..4096).map(|i| Anchor::corner(craft_geom::Point::new(i as f64, 0.0))).collect();
        let mut t = TextObject::point(craft_geom::Point::ZERO, "Frame", crate::CharStyle::default());
        t.kind = crate::TextKind::Area { frame: base };
        let id = duplicated.alloc_id();
        let layer = duplicated.layers[0].id;
        duplicated.insert(Some(layer), usize::MAX, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
        let mut copy = duplicated.node(id).unwrap().clone();
        copy.id = duplicated.alloc_id();
        let copy_id = copy.id;
        duplicated.insert(Some(layer), usize::MAX, copy).unwrap();

        let mut removed = duplicated.clone();
        removed.remove(id).unwrap();
        removed.remove(copy_id).unwrap();
        let mut single = duplicated.clone();
        single.remove(copy_id).unwrap();

        let all_copies = duplicated.retained_bytes(&removed);
        let one_copy = single.retained_bytes(&removed);
        assert!(all_copies <= one_copy + 8192, "shared chunks were counted for each text node: {all_copies} vs {one_copy}");
    }

    #[test]
    fn paired_frame_versions_exclude_chunks_retained_by_a_sibling_frame() {
        let mut before = Document::new(1000.0, 1000.0);
        let count = 1024;
        let anchors = (0..count)
            .map(|i| {
                let angle = std::f64::consts::TAU * i as f64 / count as f64;
                Anchor::corner(craft_geom::Point::new(100.0 * angle.cos(), 100.0 * angle.sin()))
            })
            .collect();
        let base = craft_geom::PathData::single(craft_geom::SubPath::new(anchors, true));
        let mut radii = vec![0.0; count];
        radii[1] = 0.5;
        let live = crate::LiveShape::Path { base, radii, kinds: vec![craft_geom::shapes::CornerKind::Round; count], radii_relative: false };
        let mut t = TextObject::point(craft_geom::Point::ZERO, "Frame", crate::CharStyle::default());
        t.kind = crate::TextKind::Area { frame: live.to_path() };
        t.frame_corners = Some(Box::new(live));
        let id = before.alloc_id();
        let layer = before.layers[0].id;
        before.insert(Some(layer), usize::MAX, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
        let mut copy = before.node(id).unwrap().clone();
        copy.id = before.alloc_id();
        before.insert(Some(layer), usize::MAX, copy).unwrap();

        let mut after = before.clone();
        let NodeKind::Text(t) = &mut after.node_mut(id).unwrap().kind else { panic!("area fixture") };
        let Some(live) = t.frame_corners.as_deref_mut() else { panic!("live frame") };
        let crate::LiveShape::Path { radii, .. } = live else { panic!("path frame") };
        radii[1] = 0.75;
        let next_frame = live.to_path();
        if let crate::TextKind::Area { frame } = &mut t.kind {
            *frame = next_frame;
        }

        let old_only = before.retained_bytes(&after);
        assert!(old_only < 16_384, "the sibling frame still owns the old drawn chunks: {old_only}");
    }

    #[test]
    fn a_grouped_object_is_found_shared() {
        let before = doc_with_rects(100);
        let mut after = before.clone();
        let ids: Vec<_> = after.layers[0].children().unwrap().iter().map(|c| c.id).collect();
        // Put the rectangles in a group (the same Arcs, elsewhere).
        let gid = after.alloc_id();
        let layer = Arc::make_mut(&mut after.layers[0]);
        let kids = std::mem::take(layer.children_mut().unwrap());
        layer.children_mut().unwrap().push(Arc::new(Node::group(gid, kids)));
        assert_eq!(ids.len(), 100);
        let bytes = before.retained_bytes(&after);
        assert!(bytes < 8192, "only the old layer and its child list: {bytes}");
    }

    /// One walk gives both ways, each what a walk the other way gives; an insertion and a deletion
    /// cost the side that has the objects.
    #[test]
    fn both_ways_at_once() {
        let before = doc_with_rects(100);
        let mut after = before.clone();
        let layer = after.layers[0].id;
        for at in [0, 50, usize::MAX] {
            let id = after.alloc_id();
            let r = shapes::rectangle(kurbo::Rect::new(0.0, 0.0, 10.0, 10.0));
            after.insert(Some(layer), at, Node::path(id, r, Appearance::default_art())).unwrap();
        }
        let (kept, added) = before.retained_bytes_each(&after);
        assert_eq!((kept, added), (before.retained_bytes(&after), after.retained_bytes(&before)));
        assert_eq!(after.retained_bytes_each(&before), (added, kept));
        // The old layer and its list are the old version's own; the new one holds three new nodes.
        assert!(kept < 4096, "{kept}");
        assert!(added > kept + 3 * 300, "{added} for three new rectangles");
    }

    /// Objects given one shared appearance (a graphic style applied to them all) count it once.
    #[test]
    fn a_shared_appearance_counts_once() {
        let n = 100;
        let before = doc_with_rects(n);
        let ids: Vec<_> = before.layers[0].children().unwrap().iter().map(|c| c.id).collect();
        let ap = Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), 2.0);
        let restyled = |each: bool| {
            let mut d = before.clone();
            let one = Shared::new(ap.clone());
            for id in &ids {
                d.node_mut(*id).unwrap().appearance = if each { Shared::new(ap.clone()) } else { one.clone() };
            }
            d
        };
        let (shared, copies) = (restyled(false), restyled(true));
        let (kept, added) = before.retained_bytes_each(&shared);
        assert_eq!(shared.retained_bytes_each(&before), (added, kept));
        let (kept_copies, added_copies) = before.retained_bytes_each(&copies);
        assert_eq!(kept, kept_copies, "the old version keeps the same either way");
        assert_eq!(added_copies - added, (n - 1) * (ALLOC + ARC + appearance_heap_bytes(&ap)));
    }

    #[test]
    fn a_resource_counts_only_when_changed() {
        let before = doc_with_rects(1);
        let mut after = before.clone();
        let same = before.retained_bytes(&after);
        after.swatches.push(before.swatches[1].clone());
        assert!(before.retained_bytes(&after) > same + 1000, "the old swatch list is the old version's own");
    }
}
