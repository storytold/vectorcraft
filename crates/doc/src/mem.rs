//! How much memory a document keeps that another doesn't share: what an undo step costs.
//!
//! Documents share structure (`Arc<Node>` children, [`crate::Shared`] resources), so an old
//! version kept in the undo history holds only what the edits after it replaced. The estimate
//! walks two versions side by side and visits only what isn't shared: a subtree whose `Arc` both
//! hold costs nothing and isn't entered, so the walk is about as long as the edit was (plus a pass
//! over each changed child list). When an edit leaves many bytes that an unchanged object may hold
//! too (an appearance, the anchors of a copied path), the unchanged objects are searched for them,
//! for a time that grows with those bytes. One walk gives both directions: what the older version
//! keeps that the newer one doesn't (the undo step's cost) and the other way round (the cost of the
//! redo step that undoing it makes), so undo and redo needn't walk again. It counts the heap the
//! values own (struct sizes, vector capacities, strings, JSON) plus a typical allocator overhead per
//! allocation, without following every last field: an estimate in the right ballpark, for a
//! memory budget, not an exact figure.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hash};
use std::mem::size_of;
use std::sync::Arc;

use craft_geom::{Affine, Anchor, PathData, SubPath};
use serde_json::Value;
use vectorcraft_color::{Paint, Swatch, SwatchGroup};

use crate::id_index::IdHasher;
use crate::live::{BlendSpec, EnvelopeKind};
use crate::repeater::BackdropSample;
use crate::repeater_template::RepeaterTemplate;
use crate::text::{ParaStyle, TextObject, TextRun, TextStyleDef};
use crate::{
    Appearance, AppearanceItem, Document, Effect, GraphicStyle, ImageObject, Node, NodeExtras, NodeId, NodeKind, RepeatKind, SavedSelection, Shared,
};

/// Bookkeeping and rounding a typical allocator adds to each allocation.
const ALLOC: usize = 16;
/// An `Arc`'s two reference counts.
const ARC: usize = 16;
/// The kinds of node this doesn't break down (repeats' settings, placed documents…): a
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
        let compared = self.compare_bytes(other, false);
        (compared.old, compared.new)
    }

    /// Roughly how many bytes of document data `newer`, a later version, adds to this document: what
    /// it keeps that this one doesn't share ([`Document::retained_bytes_each`]), without the copies
    /// that any edit makes of what was there. A child list that replaces the list of the same object,
    /// and each of the document's own lists, counts only for the places it has more. A changed name
    /// or value in the document's own lists and settings counts in full, without the unchanged ones
    /// beside it. A changed [`Shared`] list counts with all its names and values, and its places count
    /// only as far as it has more of them. Adding up
    /// the edits of a long run then gives what the run added, whatever the number of objects beside
    /// the ones it changed.
    pub fn added_bytes(&self, newer: &Document) -> usize {
        let compared = self.compare_bytes(newer, true);
        compared.new.saturating_sub(compared.copied)
    }

    /// What this document and `other` each keep that the other doesn't share, in one walk.
    /// [`Compared::copied`] is measured only with `growth`, since it compares names and values.
    fn compare_bytes(&self, other: &Document, growth: bool) -> Compared {
        if std::ptr::eq(self, other) {
            return Compared::default();
        }
        let own = size_of::<Document>() + ALLOC + ARC;
        let mut w = Walk {
            docs: [self, other],
            seen: [None, None],
            bytes: [own, own],
            growth,
            copied_lists: 0,
            unplaced: Default::default(),
            counted: Default::default(),
            unentered: Default::default(),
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
        for i in 0..self.graph_designs.len().max(other.graph_designs.len()) {
            match (self.graph_designs.get(i), other.graph_designs.get(i)) {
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
        for i in 0..self.mounted_art.len().max(other.mounted_art.len()) {
            match (self.mounted_art.get(i), other.mounted_art.get(i)) {
                (Some((a, _)), Some((b, _))) => w.pair(a, b),
                (a, b) => {
                    a.into_iter().for_each(|(a, _)| w.alone(0, a));
                    b.into_iter().for_each(|(b, _)| w.alone(1, b));
                }
            }
        }
        let mut copied = if growth { own + w.copied_lists + w.unplaced_copies() } else { 0 };
        let ([mut old, mut new], [in_old, in_new], [rest_old, rest_new]) = (w.bytes, w.counted, w.unentered);
        old += in_old.bytes_besides(&in_new, rest_new.into_iter().flatten().map(Arc::as_ref));
        new += in_new.bytes_besides(&in_old, rest_old.into_iter().flatten().map(Arc::as_ref));
        for (a, b) in self.collections(other, false).into_iter().zip(other.collections(self, growth)) {
            old += a.list + a.values;
            new += b.list + b.values;
            if growth {
                copied += b.list.saturating_sub(b.used.saturating_sub(a.used)) + b.same;
            }
        }
        Compared { old, new, copied }
    }

    /// The document-wide lists and settings, each collection on its own and in the same order for every
    /// document: a copy of the document copies those that aren't [`Shared`]; the shared ones count only
    /// when `newer` has its own, which an edit of them makes. The art of symbols, designs, patterns and
    /// mounts is counted as nodes. Names and values are compared with those of `newer` only with
    /// `compare`.
    fn collections(&self, newer: &Document, compare: bool) -> Vec<Collection> {
        // A list whose places own `values` bytes, of which `same` are in the other document too.
        fn list<T>(list: &Vec<T>, (values, same): (usize, usize)) -> Collection {
            Collection { list: vec_bytes(list), used: size_of_val(list.as_slice()), values, same }
        }
        fn setting((values, same): (usize, usize)) -> Collection {
            Collection { list: 0, used: 0, values, same }
        }
        // A list whose names and values are not compared.
        fn whole<T>(items: &Vec<T>, values: usize) -> Collection {
            list(items, (values, 0))
        }
        // `f` gives a list that is not shared.
        fn shared<T>(a: &Shared<T>, b: &Shared<T>, f: impl FnOnce(&T) -> Collection) -> Collection {
            if Shared::ptr_eq(a, b) {
                return setting((0, 0));
            }
            let own = f(a);
            Collection { list: ALLOC + ARC + own.list, ..own }
        }
        let docs = [self, newer];
        let image_bytes: usize = self.images.values().map(|b| 4 * size_of::<usize>() + size_of_val(b)).sum();
        let (asset_texts, asset_texts_same) =
            text_values(docs, compare, |d| d.assets.iter().flat_map(|a| std::iter::once(&a.name).chain(&a.format_3d)));
        let (asset_nodes, asset_nodes_same) = values(docs, compare, |d| d.assets.iter().map(|a| &a.nodes), |n| vec_bytes(n));
        let (image_texts, image_texts_same) = text_values(docs, compare, |d| d.images.iter().flat_map(|(k, b)| [k, &b.mime]));
        let mut each = vec![
            list(&self.symbols, text_values(docs, compare, |d| d.symbols.iter().map(|s| &s.name))),
            list(&self.graph_designs, text_values(docs, compare, |d| d.graph_designs.iter().map(|g| &g.name))),
            list(&self.patterns, text_values(docs, compare, |d| d.patterns.iter().map(|p| &p.name))),
            list(&self.mounted_art, values(docs, compare, |d| d.mounted_art.iter().map(|(_, owner)| owner), |owner| json_bytes(owner))),
            list(&self.artboards, text_values(docs, compare, |d| d.artboards.iter().map(|a| &a.name))),
            list(&self.saved_guides, (0, 0)),
            list(&self.views, text_values(docs, compare, |d| d.views.iter().map(|v| &v.name))),
            list(&self.slices, text_values(docs, compare, |d| d.slices.iter().flat_map(slice_texts))),
            list(&self.assets, (asset_texts + asset_nodes, asset_texts_same + asset_nodes_same)),
            list(&self.text_threads, values(docs, compare, |d| d.text_threads.iter(), |t| vec_bytes(t))),
            Collection { list: image_bytes, used: image_bytes, values: image_texts, same: image_texts_same },
            setting(values(docs, compare, |d| d.export_settings.iter(), |(k, v)| entry_bytes(k, v))),
            setting(values(docs, compare, |d| d.extra.iter(), |(k, v)| entry_bytes(k, v))),
            setting(values(docs, compare, |d| d.print_setup.iter(), |v| json_bytes(v))),
            setting(text_values(docs, compare, |d| std::iter::once(&d.title))),
        ];
        each.push(shared(&self.swatches, &newer.swatches, |s| {
            let used = size_of_val(s.as_slice());
            Collection { list: ALLOC + used, used, values: swatches_bytes(s) - ALLOC - used, same: 0 }
        }));
        each.push(shared(&self.swatch_groups, &newer.swatch_groups, |g| {
            whole(g, g.iter().map(|g: &SwatchGroup| g.name.capacity() + swatches_bytes(&g.swatches)).sum())
        }));
        each.push(shared(&self.graphic_styles, &newer.graphic_styles, |g| {
            whole(g, g.iter().map(|g: &GraphicStyle| g.name.capacity() + appearance_heap_bytes(&g.appearance)).sum())
        }));
        each.push(shared(&self.materials, &newer.materials, |m| whole(m, m.iter().map(crate::MaterialPreset::heap_bytes).sum())));
        let styles = |s: &Vec<TextStyleDef>| whole(s, s.iter().map(|s| s.name.capacity() + map_bytes(&s.attrs) + map_bytes(&s.char_attrs)).sum());
        each.push(shared(&self.char_styles, &newer.char_styles, styles));
        each.push(shared(&self.para_styles, &newer.para_styles, styles));
        each.push(shared(&self.composite_fonts, &newer.composite_fonts, |c| {
            let part = |p: &crate::CompositePart| p.font.capacity() + p.style.capacity();
            let custom = |f: &crate::CompositeFont| {
                vec_bytes(&f.custom) + f.custom.iter().map(|s| s.name.capacity() + s.characters.capacity() + part(&s.part)).sum::<usize>()
            };
            let values = c
                .iter()
                .map(|f| f.name.capacity() + crate::CharClass::ALL.into_iter().map(|k| part(f.parts.get(k))).sum::<usize>() + custom(f))
                .sum();
            whole(c, values)
        }));
        each.push(shared(&self.kinsoku_sets, &newer.kinsoku_sets, |k| {
            let values = k
                .iter()
                .map(|s: &crate::KinsokuSet| {
                    s.name.capacity()
                        + vec_bytes(&s.cannot_start)
                        + vec_bytes(&s.cannot_end)
                        + vec_bytes(&s.hanging)
                        + vec_bytes(&s.inseparable)
                        + s.inseparable.iter().map(String::capacity).sum::<usize>()
                })
                .sum();
            whole(k, values)
        }));
        each.push(shared(&self.mojikumi_sets, &newer.mojikumi_sets, |sets| whole(sets, sets.iter().map(crate::MojikumiSet::heap_bytes).sum())));
        each.push(shared(&self.saved_selections, &newer.saved_selections, |s| {
            whole(s, s.iter().map(|s: &SavedSelection| s.name.capacity() + vec_bytes(&s.objects)).sum())
        }));
        each.push(shared(&self.variables, &newer.variables, |v| {
            // Map entries: the key and value plus a share of the tree's nodes.
            let entry = 2 * size_of::<usize>();
            let values = v.variables.iter().map(|v| v.name.capacity()).sum::<usize>()
                + v.datasets.iter().map(|d| d.name.capacity() + d.values.keys().map(|k| entry + k.capacity() + 32).sum::<usize>()).sum::<usize>()
                + v.bindings.values().map(|b| entry + 8 + b.iter().map(|s| entry + s.capacity()).sum::<usize>()).sum::<usize>();
            let (variables, datasets) = (whole(&v.variables, values), whole(&v.datasets, 0));
            Collection { list: variables.list + datasets.list, used: variables.used + datasets.used, ..variables }
        }));
        each.push(shared(&self.unknown, &newer.unknown, |m| setting((map_bytes(m), 0))));
        each.push(shared(&self.svg_source_ids, &newer.svg_source_ids, |ids| {
            whole(ids, ids.iter().map(|entry| entry.base.capacity() + entry.id.capacity()).sum())
        }));
        each
    }
}

/// How many bytes the `items` of the first document own, and with `compare` how many of them belong
/// to items that the second document has too, wherever they stand in its list. Each item of the second
/// document is the counterpart of one item at most.
fn values<'a, K: Hash + Eq, I: Iterator<Item = K>>(
    [doc, other]: [&'a Document; 2],
    compare: bool,
    items: impl Fn(&'a Document) -> I,
    bytes: impl Fn(&K) -> usize,
) -> (usize, usize) {
    if !compare {
        return (items(doc).map(|item| bytes(&item)).sum(), 0);
    }
    let (mut all, mut same) = (0, 0);
    // Items with the same one in their place need no lookup.
    let mut theirs = items(other);
    let mut unmatched = Vec::new();
    let mut left: HashMap<K, usize> = HashMap::new();
    for item in items(doc) {
        let size = bytes(&item);
        all += size;
        let counterpart = theirs.next();
        if counterpart.as_ref() == Some(&item) {
            same += size;
            continue;
        }
        unmatched.push((item, size));
        if let Some(other) = counterpart {
            *left.entry(other).or_default() += 1;
        }
    }
    for other in theirs {
        *left.entry(other).or_default() += 1;
    }
    for (item, size) in unmatched {
        if let Some(n) = left.get_mut(&item).filter(|n| **n > 0) {
            *n -= 1;
            same += size;
        }
    }
    (all, same)
}

/// [`values`] of items that are texts.
fn text_values<'a, I: Iterator<Item = &'a String>>(docs: [&'a Document; 2], compare: bool, items: impl Fn(&'a Document) -> I) -> (usize, usize) {
    values(docs, compare, items, |text| text.capacity())
}

/// What one of the document's lists or settings keeps ([`Document::collections`]).
struct Collection {
    /// The bytes of the list's places, with those it has to spare.
    list: usize,
    /// The bytes of the places in use.
    used: usize,
    /// The bytes of the names and values that the places own.
    values: usize,
    /// The part of `values` that the other document was found to have too.
    same: usize,
}

/// What two versions of a document keep that the other doesn't share ([`Document::compare_bytes`]).
#[derive(Default)]
struct Compared {
    old: usize,
    new: usize,
    /// The part of `new` that copies what the old version has: the document itself, its lists up to
    /// the length they have in the old version, and the names and values that are the same.
    copied: usize,
}

/// One estimate in progress: two documents walked side by side.
struct Walk<'a> {
    docs: [&'a Document; 2],
    /// For each side, every node the other document holds (by address), built the first time a
    /// node of that side that the other may share has no counterpart in place: then a node moved
    /// elsewhere (grouped, say) is still found shared.
    seen: [Option<HashSet<usize, AddressHasher>>; 2],
    /// For each side, what it keeps that the other doesn't, without what is in `counted`.
    bytes: [usize; 2],
    /// Whether `copied_lists` and `unplaced` are filled in.
    growth: bool,
    /// The part of the second side's `bytes` that child lists take for the places that the list of
    /// the same object on the first side has too, and for room they don't use.
    copied_lists: usize,
    /// For each side, the entered nodes with a child list that have no counterpart in place: new or
    /// deleted objects, and those that an edit both moved and changed ([`Walk::unplaced_copies`]).
    unplaced: [Vec<&'a Node>; 2],
    /// For each side, what the nodes entered on it can share.
    counted: [Counted; 2],
    /// For each side, the nodes that the walk didn't enter on it, since the other side holds them too, in runs of
    /// siblings and in the order of its document. With the nodes entered, they are all the art of that side.
    unentered: [Vec<&'a [Arc<Node>]>; 2],
}

/// Hashes addresses.
type AddressHasher = BuildHasherDefault<IdHasher>;

/// The allocations that several nodes can share, by address, with the bytes of each: each counts
/// once. Objects share an appearance when a graphic style is applied to them all. A path changed in
/// one anchor shares every chunk of anchors but the one it changed, and so do paths copied from each
/// other or to and from the outline of an envelope, whatever their ids.
#[derive(Default)]
struct Counted {
    bytes: HashMap<usize, usize, AddressHasher>,
    /// Those that both versions of an object hold in the same place, which count on neither side.
    on_both: HashSet<usize, AddressHasher>,
    /// The last shared appearance, so a run using it needs only one set insertion.
    last_shared_appearance: Option<usize>,
    /// The last shared anchor chunk, so repeated copies of a small path skip the set.
    last_shared_chunk: Option<usize>,
}

impl Counted {
    /// From this many bytes on, what one side noted and the other didn't is looked for in the
    /// unchanged nodes of the other document. Less counts as not shared.
    const SEARCH_FROM: usize = 64 << 10;

    /// The search looks at one node, path, subpath or chunk for each this many bytes it looks for, so its
    /// length follows the edit's size and not the document's. What it doesn't reach counts as not shared.
    const BYTES_PER_LOOK: usize = 16;

    /// The bytes that the other side doesn't hold: neither the nodes entered on it, which noted
    /// `other`, nor its nodes that weren't entered, `unchanged`, which are searched.
    fn bytes_besides<'a>(&self, other: &Counted, unchanged: impl IntoIterator<Item = &'a Node>) -> usize {
        let mut left: HashMap<usize, usize, AddressHasher> =
            self.bytes.iter().filter(|(at, _)| !other.bytes.contains_key(*at)).map(|(at, bytes)| (*at, *bytes)).collect();
        if !left.is_empty() {
            for at in &self.on_both {
                left.remove(at);
            }
        }
        let bytes = left.values().sum::<usize>();
        if bytes < Self::SEARCH_FROM {
            return bytes;
        }
        let mut looks = bytes / Self::BYTES_PER_LOOK;
        for n in unchanged {
            if !remove_held(n, &mut left, &mut looks) {
                break;
            }
        }
        left.values().sum()
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: how many nodes [`remove_held`] looked at on this thread.
    static NODES_SEARCHED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Remove from `left` the allocations that `n` or what is under it holds, until `looks` nodes, paths,
/// subpaths and chunks were looked at. Whether there is still something to look for, and a look left.
fn remove_held(n: &Node, left: &mut HashMap<usize, usize, AddressHasher>, looks: &mut usize) -> bool {
    if left.is_empty() || *looks == 0 {
        return false;
    }
    #[cfg(test)]
    NODES_SEARCHED.with(|c| c.set(c.get() + 1));
    *looks -= 1;
    left.remove(&appearance_address(n));
    // A path without subpaths and a subpath without anchors hold no chunk, and are a look each too.
    let steps = anchor_paths(n).flat_map(|p| {
        let chunks = p.subpaths.iter().flat_map(|s| std::iter::once(None).chain(s.anchors.chunk_allocations().map(|(at, _)| Some(at))));
        std::iter::once(None).chain(chunks)
    });
    for at in steps.take(*looks) {
        *looks -= 1;
        if let Some(at) = at {
            left.remove(&at);
        }
    }
    n.children().into_iter().flatten().all(|c| remove_held(c, left, looks))
        && n.extras().mask.as_ref().is_none_or(|m| remove_held(&m.art, left, looks))
}

/// The address of the appearance of `n`, the same for the nodes that share it.
fn appearance_address(n: &Node) -> usize {
    &*n.appearance as *const Appearance as usize
}

/// The paths whose anchors [`node_bytes`] notes for `n` itself: a path's, the outline of an envelope
/// and the areas of an intertwine.
fn anchor_paths(n: &Node) -> impl Iterator<Item = &PathData> {
    let own = match &n.kind {
        NodeKind::Path { path, .. } => Some(path),
        NodeKind::Envelope { kind, .. } => match &**kind {
            EnvelopeKind::TopObject { path, .. } => Some(path),
            _ => None,
        },
        _ => None,
    };
    let areas = n.extras_box().into_iter().flat_map(|e| e.intertwine.as_deref().into_iter().chain(&e.intertwine_tiers));
    own.into_iter().chain(areas)
}

/// The address and capacity of each chunk of the anchors in the [`anchor_paths`] of `n`.
fn anchor_chunks(n: &Node) -> impl Iterator<Item = (usize, usize)> {
    anchor_paths(n).flat_map(|p| &p.subpaths).flat_map(|s| s.anchors.chunk_allocations())
}

/// The bytes of the child list of `new` without the places it has more than the list of `old`, an earlier
/// version of the same object.
fn copied_list_bytes(old: &Node, new: &Node) -> usize {
    new.children().map_or(0, |list| {
        let more = list.len().saturating_sub(old.children().map_or(0, Vec::len));
        vec_bytes(list).saturating_sub(more * size_of::<Arc<Node>>())
    })
}

impl<'a> Walk<'a> {
    /// Two versions of a child list: the nodes in the same place on both sides (the same `Arc`, or
    /// versions of the same object) are compared in place; the others (inserted, deleted, moved)
    /// may still be shared from elsewhere.
    fn list(&mut self, a: &'a [Arc<Node>], b: &'a [Arc<Node>]) {
        let same = |x: &Arc<Node>, y: &Arc<Node>| Arc::ptr_eq(x, y) || x.id == y.id;
        // In place from the start and from the end: an insertion or deletion shifts only what is
        // between.
        let head = a.iter().zip(b).take_while(|(x, y)| same(x, y)).count();
        let (a_rest, b_rest) = (a.get(head..).unwrap_or_default(), b.get(head..).unwrap_or_default());
        let tail = a_rest.iter().rev().zip(b_rest.iter().rev()).take_while(|(x, y)| same(x, y)).count();
        let (a_mid, a_tail) = a_rest.split_at(a_rest.len().saturating_sub(tail));
        let (b_mid, b_tail) = b_rest.split_at(b_rest.len().saturating_sub(tail));
        self.pairs(a.get(..head).unwrap_or_default(), b.get(..head).unwrap_or_default());
        for i in 0..a_mid.len().max(b_mid.len()) {
            match (a_mid.get(i), b_mid.get(i)) {
                (Some(x), Some(y)) if same(x, y) => self.pair(x, y),
                (x, y) => {
                    x.into_iter().for_each(|x| self.alone(0, x));
                    y.into_iter().for_each(|y| self.alone(1, y));
                }
            }
        }
        self.pairs(a_tail, b_tail);
    }

    /// [`Self::pair`] for each place of `a` and `b`. A run of unchanged nodes is noted as one.
    fn pairs(&mut self, mut a: &'a [Arc<Node>], mut b: &'a [Arc<Node>]) {
        while let (Some((x, a_next)), Some((y, b_next))) = (a.split_first(), b.split_first()) {
            let unchanged = a.iter().zip(b).take_while(|(x, y)| Arc::ptr_eq(x, y)).count();
            if unchanged == 0 {
                self.pair(x, y);
                (a, b) = (a_next, b_next);
                continue;
            }
            let (run, rest) = a.split_at(unchanged);
            self.unentered.iter_mut().for_each(|runs| runs.push(run));
            (a, b) = (rest, b.get(unchanged..).unwrap_or_default());
        }
    }

    /// Node `a` and `b` in the same place on the two sides: nothing when they are the same `Arc`,
    /// both nodes and what under them isn't shared when they are versions of the same object.
    fn pair(&mut self, a: &'a Arc<Node>, b: &'a Arc<Node>) {
        if Arc::ptr_eq(a, b) {
            self.unentered.iter_mut().for_each(|runs| runs.push(std::slice::from_ref(a)));
            return;
        }
        if a.id != b.id {
            self.alone(0, a);
            self.alone(1, b);
            return;
        }
        let [ca, cb] = &mut self.counted;
        self.bytes[0] += node_bytes(a, Some(b), ca);
        self.bytes[1] += node_bytes(b, Some(a), cb);
        if self.growth {
            self.copied_lists += copied_list_bytes(a, b);
        }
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
    fn alone(&mut self, side: usize, n: &'a Arc<Node>) {
        if self.other_holds(side, n) {
            if let Some(runs) = self.unentered.get_mut(side) {
                runs.push(std::slice::from_ref(n));
            }
            return;
        }
        if let (Some(b), Some(counted)) = (self.bytes.get_mut(side), self.counted.get_mut(side)) {
            *b += node_bytes(n, None, counted);
        }
        if self.growth
            && n.children().is_some()
            && let Some(nodes) = self.unplaced.get_mut(side)
        {
            nodes.push(n);
        }
        for c in n.children().into_iter().flatten() {
            self.alone(side, c);
        }
        if let Some(m) = &n.extras().mask {
            self.alone(side, &m.art);
        }
    }

    /// What `copied_lists` is for the objects that an edit both moved and changed: each has an unplaced
    /// version on both sides.
    fn unplaced_copies(&self) -> usize {
        let [old, new] = &self.unplaced;
        if old.is_empty() || new.is_empty() {
            return 0;
        }
        let old: HashMap<NodeId, &Node> = old.iter().map(|n| (n.id, *n)).collect();
        new.iter().filter_map(|n| Some(copied_list_bytes(old.get(&n.id)?, n))).sum()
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
            fn add(n: &Arc<Node>, out: &mut HashSet<usize, AddressHasher>) {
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
            let mut out = HashSet::default();
            for n in crate::placed_document::roots(other) {
                add(n, &mut out);
            }
            out
        });
        seen.contains(&(Arc::as_ptr(n) as usize))
    }
}

impl Node {
    /// Roughly how many bytes of heap this object and its descendants hold, whether or not another
    /// object shares them, without the art of opacity masks: what keeping art made of an object costs
    /// at most (see the [module docs](self)).
    pub fn held_bytes(&self) -> usize {
        let mut counted = Counted::default();
        let mut bytes = 0usize;
        self.walk(&mut |n| bytes = bytes.saturating_add(node_bytes(n, None, &mut counted)));
        counted.bytes.values().fold(bytes, |sum, shared| sum.saturating_add(*shared))
    }
}

/// One node's own heap: the node, and what it owns besides its children and mask art (counted
/// as nodes of their own). Its appearance and the chunks of its anchors, which other nodes can share,
/// are only noted in `counted`, not in the bytes returned. Those that `other`, its other version, has in
/// the same place are noted without measuring them, since neither side counts them.
fn node_bytes(n: &Node, other: Option<&Node>, counted: &mut Counted) -> usize {
    fn boxed<T>(b: &Option<Box<T>>) -> usize {
        b.as_ref().map_or(0, |_| ALLOC + size_of::<T>())
    }
    let mut b = ALLOC + ARC + size_of::<Node>();
    b += n.name.as_ref().map_or(0, String::capacity);
    if other.is_some_and(|m| Shared::ptr_eq(&m.appearance, &n.appearance)) {
        let at = appearance_address(n);
        if counted.last_shared_appearance != Some(at) {
            counted.on_both.insert(at);
            counted.last_shared_appearance = Some(at);
        }
    } else {
        counted.bytes.entry(appearance_address(n)).or_insert_with(|| ALLOC + ARC + appearance_heap_bytes(&n.appearance));
    }
    let chunk = ALLOC + ARC + size_of::<Vec<Anchor>>() + ALLOC;
    let mut there = other.into_iter().flat_map(anchor_chunks);
    for (at, capacity) in anchor_chunks(n) {
        if there.next().is_some_and(|(other_at, _)| other_at == at) {
            if counted.last_shared_chunk != Some(at) {
                counted.on_both.insert(at);
                counted.last_shared_chunk = Some(at);
            }
        } else {
            counted.bytes.insert(at, chunk + capacity * size_of::<Anchor>());
        }
    }
    if let Some(e) = n.extras_box() {
        b += ALLOC + size_of::<NodeExtras>();
        b += boxed(&e.mask) + boxed(&e.graph) + boxed(&e.shaper) + boxed(&e.attrs) + boxed(&e.slice) + boxed(&e.perspective);
        b += e.attrs.as_deref().map_or(0, attrs_bytes);
        b += boxed(&e.mockup) + e.mockup.as_deref().map_or(0, crate::mockup::MockupSpec::heap_bytes);
        b += boxed(&e.dimension) + boxed(&e.live_paint_gaps) + boxed(&e.colorize) + boxed(&e.placed_around);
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
            b += ALLOC + e.intertwine_tiers.capacity() * size_of::<PathData>();
            b += e.intertwine_tiers.iter().map(path_bytes).sum::<usize>();
        }
        b += e.symbol_overrides.capacity() * size_of::<crate::SymbolOverride>();
        b += e.objects_on_path.as_deref().map_or(0, |o| {
            ALLOC + size_of::<crate::objects_on_path::ObjectsOnPath>() + o.members.capacity() * size_of::<crate::objects_on_path::Member>()
        });
        b += measured_bytes(e, other.map(Node::extras), counted);
    }
    b += match &n.kind {
        NodeKind::Path { path, live, .. } => path_bytes(path) + boxed(live),
        NodeKind::Layer { children, .. }
        | NodeKind::Group { children, .. }
        | NodeKind::Compound { children, .. }
        | NodeKind::Intertwine { children } => vec_bytes(children),
        NodeKind::Blend { children, spec } => vec_bytes(children) + blend_spec_bytes(spec),
        NodeKind::Envelope { content, kind, .. } => {
            let shape = match &**kind {
                EnvelopeKind::Warp { style, .. } => style.capacity(),
                EnvelopeKind::Mesh { points, handles, .. } => vec_bytes(points) + vec_bytes(handles),
                EnvelopeKind::TopObject { path, .. } => path_bytes(path),
            };
            vec_bytes(content) + 2 * ALLOC + size_of::<EnvelopeKind>() + size_of::<Affine>() + shape
        }
        NodeKind::Mesh(m) => vec_bytes(&m.points) + m.points.iter().filter_map(|p| p.swatch.as_ref()).map(String::capacity).sum::<usize>(),
        NodeKind::Repeat(r) => vec_bytes(&r.source) + OTHER_KIND,
        NodeKind::Text(t) => ALLOC + text_bytes(t),
        NodeKind::Image(im) => ALLOC + size_of::<ImageObject>() + im.key.capacity(),
        NodeKind::SymbolInstance { symbol, .. } => symbol.capacity(),
        _ => OTHER_KIND,
    };
    b
}

/// The objects that `extras` keep to be measured in place of a node ([`NodeExtras::measured_as`],
/// [`NodeExtras::laid_out_as`]), without those that `other`, the extras of its other version, share.
fn measured_bytes(extras: &NodeExtras, other: Option<&NodeExtras>, counted: &mut Counted) -> usize {
    let kept = |x: &NodeExtras| [x.measured_as.clone(), x.laid_out_as.clone()];
    let theirs = other.map_or([None, None], kept);
    let mut b = 0;
    for (kept, shared) in kept(extras).into_iter().zip(theirs) {
        if let Some(kept) = kept.filter(|kept| shared.is_none_or(|shared| !Arc::ptr_eq(kept, &shared))) {
            kept.walk(&mut |n| b += node_bytes(n, None, counted));
        }
    }
    b
}

fn blend_spec_bytes(spec: &BlendSpec) -> usize {
    ALLOC
        + size_of::<BlendSpec>()
        + vec_bytes(&spec.matches)
        + spec
            .matches
            .iter()
            .map(|pair| {
                vec_bytes(&pair.layout)
                    + vec_bytes(&pair.members)
                    + vec_bytes(&pair.contours)
                    + pair.contours.iter().map(|m| vec_bytes(&m.parts) + m.splits.iter().map(vec_bytes).sum::<usize>()).sum::<usize>()
            })
            .sum::<usize>()
}

/// The subpath list of `p` and the tables of its anchors, without the chunks that hold the anchors
/// ([`node_bytes`] notes them).
fn path_bytes(p: &PathData) -> usize {
    let table = |s: &SubPath| match s.anchors.table_bytes() {
        0 => 0,
        bytes => ALLOC + bytes,
    };
    p.subpaths.iter().map(table).sum::<usize>() + if p.subpaths.capacity() == 0 { 0 } else { ALLOC + p.subpaths.capacity() * size_of::<SubPath>() }
}

fn text_bytes(t: &TextObject) -> usize {
    size_of::<TextObject>()
        + vec_bytes(&t.runs)
        + t.runs.iter().map(|r: &TextRun| r.text.capacity()).sum::<usize>()
        + t.paras.capacity() * size_of::<ParaStyle>()
        + vec_bytes(&t.wrap)
        + t.wrap.iter().map(|shape| vec_bytes(&shape.member_ends)).sum::<usize>()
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

/// The bytes that the lists in `kind` take: the areas of a Template with their names, the outlines and
/// effects saved for a boundary, and the pixels sampled from it. The rest of a kind has a fixed size.
/// Anchors and pixels count in full, with the room their lists have left, although a document can
/// share them.
pub(crate) fn repeat_kind_list_bytes(kind: &RepeatKind) -> usize {
    let RepeatKind::Repeater(grid) = kind else { return 0 };
    let anchors = |s: &SubPath| s.anchors.chunk_allocations().map(|(_, capacity)| capacity * size_of::<Anchor>()).sum::<usize>();
    let path = |path: &PathData| path_bytes(path) + path.subpaths.iter().map(anchors).sum::<usize>();
    let areas = grid.template.as_deref().map_or(&[][..], RepeaterTemplate::areas);
    let template = size_of_val(areas) + areas.iter().map(|area| area.name.len()).sum::<usize>();
    let region = grid.boundary_region.as_deref().map_or(0, |(region, _)| path(region));
    let distortion = grid
        .boundary_distortion
        .as_deref()
        .map_or(0, |distortion| distortion.outline.as_ref().map_or(0, |(outline, _)| path(outline)) + effects_heap(&distortion.effects));
    let sample = grid.backdrop.sample.as_deref().map_or(0, BackdropSample::pixel_bytes);
    template + region + distortion + sample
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

/// The texts of a slice's options.
fn slice_texts(s: &crate::Slice) -> [&String; 7] {
    let o = &s.options;
    [&o.name, &o.url, &o.target, &o.message, &o.alt, &o.text, &o.background]
}

/// A vector's buffer (not what its elements own).
fn vec_bytes<T>(v: &Vec<T>) -> usize {
    if v.capacity() == 0 { 0 } else { ALLOC + v.capacity() * size_of::<T>() }
}

fn map_bytes(m: &serde_json::Map<String, Value>) -> usize {
    m.iter().map(|(k, v)| entry_bytes(k, v)).sum()
}

/// What an entry of a JSON map keeps.
fn entry_bytes(key: &String, value: &Value) -> usize {
    ALLOC + 4 * size_of::<usize>() + key.capacity() + size_of::<Value>() + json_bytes(value)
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
    use craft_geom::{FillRule, Point, Rect, shapes};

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
    fn the_lists_of_a_repeater_count() {
        use crate::repeater::{BoundaryDistortion, RepeaterGrid};
        use crate::repeater_template::TemplateArea;
        let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
        let plain = RepeatKind::Repeater(Box::new(RepeaterGrid::for_source(bounds)));
        assert_eq!(repeat_kind_list_bytes(&plain), 0);
        let points: Vec<Point> = (0..1000).map(|i| Point::new(f64::from(i), f64::from(i % 2))).collect();
        let outline = PathData::single(SubPath::polyline(&points, false));
        let bytes = |edit: &dyn Fn(&mut RepeaterGrid)| {
            let mut kind = plain.clone();
            let RepeatKind::Repeater(grid) = &mut kind else { panic!("a Repeater") };
            edit(grid);
            repeat_kind_list_bytes(&kind)
        };
        let distortion = |outline: Option<PathData>, effects: Vec<Effect>| {
            Some(Box::new(BoundaryDistortion { outline: outline.map(|path| (path, FillRule::NonZero)), effects }))
        };
        let xml = Effect { id: "svg.filter".into(), params: serde_json::json!({"xml": "x".repeat(5000)}), visible: true };
        let name = bytes(&|grid| {
            grid.template = RepeaterTemplate::new(vec![TemplateArea { name: "n".repeat(5000), bounds }]).map(Box::new);
        });
        let areas = bytes(&|grid| {
            grid.template = RepeaterTemplate::new(vec![TemplateArea { name: "n".into(), bounds }; 100]).map(Box::new);
        });
        let region = bytes(&|grid| grid.boundary_region = Some(Box::new((outline.clone(), FillRule::NonZero))));
        let distorted = bytes(&|grid| grid.boundary_distortion = distortion(Some(outline.clone()), vec![]));
        let effects = bytes(&|grid| grid.boundary_distortion = distortion(None, vec![xml.clone()]));
        let mut pixels = Vec::with_capacity(3000);
        pixels.resize(2500, [0; 3]);
        let pixel_capacity = pixels.capacity();
        let backdrop = BackdropSample::new(50, 50, Affine::IDENTITY, pixels).map(Arc::new);
        let sample = bytes(&|grid| grid.backdrop.sample = backdrop.clone());
        assert!(name >= 5000 && areas >= 100 * size_of::<TemplateArea>(), "{name} {areas}");
        assert!(region >= 1000 * size_of::<Anchor>() && distorted >= 1000 * size_of::<Anchor>(), "{region} {distorted}");
        assert!(effects >= 5000, "{effects}");
        assert_eq!(sample, pixel_capacity * size_of::<[u8; 3]>());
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

    /// What a node holds counts the anchors and the effect params of all of its members.
    #[test]
    fn held_bytes_count_the_members_with_their_effects() {
        let doc = doc_with_rects(2);
        let [a, b] = [0, 1].map(|i| doc.layers[0].children().unwrap()[i].clone());
        let both = Node::group(a.id, vec![a.clone(), b.clone()]).held_bytes();
        assert!(a.held_bytes() >= size_of::<Node>() + 4 * size_of::<Anchor>());
        assert!(both > a.held_bytes() + b.held_bytes());
        let mut filtered = Node::clone(&b);
        filtered.appearance.effects.push(Effect { id: "svg".into(), params: serde_json::json!({"xml": "x".repeat(1 << 20)}), visible: true });
        assert!(Node::group(a.id, vec![a, Arc::new(filtered)]).held_bytes() >= both + (1 << 20));
    }

    /// The objects kept to be measured in place of a node count with it, and an edit of the node that leaves
    /// them alone costs nothing for them.
    #[test]
    fn the_objects_measured_in_place_of_a_node_count() {
        let mut kept = Node::clone(&doc_with_rects(1).layers[0].children().unwrap()[0]);
        kept.appearance.effects.push(Effect { id: "svg".into(), params: serde_json::json!({"xml": "x".repeat(1 << 20)}), visible: true });
        let kept = Arc::new(kept);
        for layout in [false, true] {
            let mut doc = doc_with_rects(1);
            let id = doc.layers[0].children().unwrap()[0].id;
            {
                let mut extras = doc.node_mut(id).unwrap().extras_mut();
                let measured = if layout { &mut extras.laid_out_as } else { &mut extras.measured_as };
                *measured = Some(kept.clone());
            }
            assert!(doc.node(id).unwrap().held_bytes() > 1 << 20, "layout: {layout}");
            let mut renamed = doc.clone();
            renamed.node_mut(id).unwrap().name = Some("Renamed".into());
            assert!(doc.retained_bytes(&renamed) < kept.held_bytes(), "layout: {layout}");
        }
    }

    #[test]
    fn an_unchanged_copy_keeps_nothing_of_its_own() {
        let d = doc_with_rects(10);
        let copy = d.clone();
        // Only the document itself and its own lists: no node, no shared resource.
        let own = size_of::<Document>() + ALLOC + ARC + d.collections(&d, false).iter().map(|c| c.list + c.values).sum::<usize>();
        assert_eq!(d.retained_bytes(&copy), own);
        assert_eq!(d.retained_bytes(&d), 0);
    }

    #[test]
    fn a_blend_with_stored_matches_retains_more_memory() {
        let mut before = Document::new(1000.0, 1000.0);
        let layer = before.layers[0].id;
        let mut group = |path| {
            let member = Arc::new(Node::path(before.alloc_id(), path, Appearance::default_art()));
            Arc::new(Node::group(before.alloc_id(), vec![member]))
        };
        let triangle = SubPath::polyline(&[kurbo::Point::new(0.0, 0.0), kurbo::Point::new(10.0, 0.0), kurbo::Point::new(5.0, 10.0)], true);
        let children = vec![group(PathData::single(triangle)), group(shapes::rectangle(kurbo::Rect::new(20.0, 0.0, 30.0, 10.0)))];
        let id = before.alloc_id();
        let matches = crate::blend::blend_matches(&children, &BlendSpec::default());
        before.insert(Some(layer), 0, Node::new(id, NodeKind::Blend { children, spec: Box::default() })).unwrap();
        let mut after = before.clone();
        let NodeKind::Blend { spec, .. } = &mut after.node_mut(id).unwrap().kind else { panic!("expected a blend") };
        assert!(!matches[0].members.is_empty());
        assert!(matches[0].contours[0].splits.iter().any(|s| !s.is_empty()));
        let spec_with = |matches| super::blend_spec_bytes(&BlendSpec { matches, ..BlendSpec::default() });
        let mut unsplit = matches.clone();
        unsplit[0].contours[0].splits = Default::default();
        assert!(spec_with(matches.clone()) > spec_with(unsplit), "the splits are counted");
        spec.matches = matches;
        let (without, with) = before.retained_bytes_each(&after);
        assert!(with > without, "the stored matches own heap memory");
    }

    /// A gradient mesh and the mesh or outline of an envelope count each of their points.
    #[test]
    fn mesh_and_envelope_points_count() {
        use crate::live::MeshPoint;
        const POINTS: usize = 1000;
        let at = kurbo::Point::ZERO;
        let mesh = |points: usize| {
            let point = MeshPoint::new(at, vectorcraft_color::Color::BLACK, 1.0, [kurbo::Vec2::ZERO; 4]);
            NodeKind::Mesh(crate::live::GradientMesh { rows: 1, cols: 1, points: vec![point; points] })
        };
        let envelope = |kind| NodeKind::Envelope {
            content: vec![],
            kind: Box::new(kind),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Default::default(),
        };
        let grid = |n: usize| envelope(EnvelopeKind::Mesh { rows: 1, cols: 1, points: vec![at; n], handles: vec![[kurbo::Vec2::ZERO; 4]; n] });
        let outline = |n: usize| {
            let path = PathData::single(SubPath::new(vec![Anchor::corner(at); n], true));
            envelope(EnvelopeKind::TopObject { path, corners: None, axes: None })
        };
        let bytes = |kind| Node::new(crate::NodeId(1), kind).held_bytes();
        for (what, few, many, each) in [
            ("gradient mesh", mesh(4), mesh(4 + POINTS), size_of::<MeshPoint>()),
            ("envelope mesh", grid(4), grid(4 + POINTS), size_of::<kurbo::Point>() + size_of::<[kurbo::Vec2; 4]>()),
            ("envelope outline", outline(4), outline(4 + POINTS), size_of::<Anchor>()),
        ] {
            assert!(bytes(many) - bytes(few) >= POINTS * each, "{what}");
        }
    }

    #[test]
    fn changing_envelope_fidelity_shares_the_outline() {
        const POINTS: usize = 1000;
        let mut before = doc_with_rects(0);
        let layer = before.layers[0].id;
        let id = before.alloc_id();
        let path = PathData::single(SubPath::new(vec![Anchor::corner(kurbo::Point::ZERO); POINTS], true));
        let kind = NodeKind::Envelope {
            content: vec![],
            kind: Box::new(EnvelopeKind::TopObject { path, corners: None, axes: None }),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Default::default(),
        };
        before.insert(Some(layer), 0, Node::new(id, kind)).unwrap();
        let mut after = before.clone();
        let NodeKind::Envelope { fidelity, .. } = &mut after.node_mut(id).unwrap().kind else { panic!("expected an envelope") };
        *fidelity = 75.0;

        let (kept, added) = before.retained_bytes_each(&after);
        let anchors = POINTS * size_of::<Anchor>();
        assert!(kept < anchors && added < anchors, "{kept} and {added} bytes for a fidelity change");
    }

    /// Releasing an envelope gives its outline to a new path, which shares the anchors. An outline that
    /// was changed as well counts on both sides.
    #[test]
    fn an_envelope_outline_given_to_a_path_is_shared() {
        const POINTS: usize = 1000;
        let mut before = doc_with_rects(0);
        let layer = before.layers[0].id;
        let id = before.alloc_id();
        let path = PathData::single(SubPath::new(vec![Anchor::corner(kurbo::Point::ZERO); POINTS], true));
        let kind = NodeKind::Envelope {
            content: vec![],
            kind: Box::new(EnvelopeKind::TopObject { path: path.clone(), corners: None, axes: None }),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Default::default(),
        };
        before.insert(Some(layer), 0, Node::new(id, kind)).unwrap();
        let released = |path: PathData| {
            let mut after = before.clone();
            let shape = after.alloc_id();
            after.layers[0] = Arc::new(Node::layer(layer, "Layer 1", crate::LayerColor::Preset(0)));
            after.insert(Some(layer), 0, Node::path(shape, path, Appearance::default_art())).unwrap();
            after
        };
        let anchors = POINTS * size_of::<Anchor>();
        let (kept, added) = before.retained_bytes_each(&released(path.clone()));
        assert!(kept < anchors && added < anchors, "{kept} and {added} bytes for the same outline");
        let mut moved = path;
        moved.subpaths.iter_mut().flat_map(|s| s.anchors.iter_mut()).for_each(|a| a.p.x += 5.0);
        let (kept, added) = before.retained_bytes_each(&released(moved));
        assert!(kept >= anchors && added >= anchors, "{kept} and {added} bytes for a changed outline");
    }

    #[test]
    fn graph_designs_and_mounted_art_count_unshared_anchors() {
        const POINTS: usize = 1000;
        let mut before = doc_with_rects(0);
        let id = before.alloc_id();
        let path = PathData::single(SubPath::new(vec![Anchor::corner(kurbo::Point::ZERO); POINTS], true));
        let art = Arc::new(Node::path(id, path, Appearance::default_art()));
        let mut design = before.clone();
        design.graph_designs.push(crate::GraphDesign { name: "Design".into(), art: art.clone() });
        let mut mounted = before.clone();
        mounted.mounted_art.push((art, Value::Null));

        let anchors = POINTS * size_of::<Anchor>();
        for (what, doc) in [("graph design", &design), ("mounted art", &mounted)] {
            let (kept, added) = before.retained_bytes_each(doc);
            assert!(added >= kept + anchors, "{kept} before and {added} after adding {what}");
            let shared = doc.retained_bytes(&doc.clone());
            assert!(shared < anchors, "{shared} bytes for shared {what}");
        }
        let (design_bytes, mounted_bytes) = design.retained_bytes_each(&mounted);
        assert!(design_bytes < anchors && mounted_bytes < anchors, "the art is shared between the two lists");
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
        assert!(per >= 400, "{per} bytes per moved rectangle");
        // The node, its subpath and its four anchors, and what the allocations around them add.
        let most = 2 * (size_of::<Node>() + size_of::<SubPath>() + 4 * size_of::<Anchor>());
        assert!(per < most, "{per} bytes per moved rectangle, at most {most}");
    }

    /// The search for what an unchanged object may hold looks at no object that the edit changed: at none when
    /// every rectangle moved, and once for each side at the one that stayed.
    #[test]
    fn the_search_leaves_out_the_objects_the_edit_changed() {
        let before = doc_with_rects(1000);
        let ids: Vec<_> = before.layers[0].children().unwrap().iter().map(|c| c.id).collect();
        let searched = |moved: &[crate::NodeId]| {
            let mut after = before.clone();
            for id in moved {
                after.node_mut(*id).unwrap().transform(Affine::translate((5.0, 0.0)), false);
            }
            NODES_SEARCHED.set(0);
            let (old, new) = before.retained_bytes_each(&after);
            assert!(old.min(new) > Counted::SEARCH_FROM, "the edit keeps enough bytes to search for");
            NODES_SEARCHED.get()
        };
        assert_eq!(searched(&ids), 0);
        assert_eq!(searched(&ids[1..]), 2);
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
        assert_eq!(before.retained_bytes(&after), with_its_layer(&before), "only the old layer and its child list");
    }

    /// What `before` keeps when only its first layer and that layer's child list are its own.
    fn with_its_layer(before: &Document) -> usize {
        before.retained_bytes(&before.clone()) + node_bytes(&before.layers[0], None, &mut Counted::default())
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
        assert_eq!(kept, with_its_layer(&before));
        assert!(added > kept + 3 * 300, "{added} for three new rectangles");
    }

    /// Changing one object after another adds the same bytes beside 1,000 objects as beside ten,
    /// in a group, in a layer and in a compound path.
    #[test]
    fn changed_objects_add_the_same_however_many_there_are() {
        type Wrap = fn(crate::NodeId, Vec<Arc<Node>>) -> Node;
        let in_layer: Wrap = |id, kids| {
            let mut layer = Node::layer(id, "Inner", crate::LayerColor::Preset(0));
            layer.children_mut().unwrap().extend(kids);
            layer
        };
        let in_compound: Wrap = |id, kids| {
            let mut compound = Node::group(id, vec![]);
            compound.kind = NodeKind::Compound { children: kids, rule: FillRule::NonZero };
            compound
        };
        let wraps: [(&str, Wrap); 3] = [("group", Node::group), ("layer", in_layer), ("compound path", in_compound)];
        for (name, wrap) in wraps {
            let added = |n: usize| {
                let mut d = doc_with_rects(n);
                let id = d.alloc_id();
                let layer = Arc::make_mut(&mut d.layers[0]);
                let kids = std::mem::take(layer.children_mut().unwrap());
                layer.children_mut().unwrap().push(Arc::new(wrap(id, kids)));
                let ids: Vec<_> = d.layers[0].children().unwrap()[0].children().unwrap().iter().take(10).map(|c| c.id).collect();
                assert_eq!(ids.len(), 10, "{name}");
                let mut sum = 0;
                for id in ids {
                    let before = d.clone();
                    d.node_mut(id).unwrap().opacity = 0.5;
                    sum += before.added_bytes(&d);
                }
                sum
            };
            let (few, many) = (added(10), added(1000));
            assert_eq!(few, many, "{name}");
            assert!(few >= 10 * size_of::<Node>(), "{name}: {few} bytes for ten changed objects");
        }
    }

    /// An object that is added counts with what it owns, and so does a list that replaces nothing.
    #[test]
    fn added_objects_count_in_full() {
        let before = doc_with_rects(100);
        let mut after = before.clone();
        let layer = after.layers[0].id;
        let kids: Vec<_> = doc_with_rects(50).layers[0].children().unwrap().iter().map(|c| Arc::new(Node::clone(c))).collect();
        let held = kids.iter().map(|k| node_bytes(k, None, &mut Counted::default())).sum::<usize>() + 50 * size_of::<Arc<Node>>();
        let id = after.alloc_id();
        after.insert(Some(layer), usize::MAX, Node::group(id, kids)).unwrap();
        assert!(before.added_bytes(&after) >= held, "{} bytes added, {held} held", before.added_bytes(&after));
        assert!(after.added_bytes(&before) < held, "taking them out adds no more than the layer");
        assert_eq!(before.added_bytes(&before), 0);
    }

    /// A new title counts in full, also when it is as long as the old one, and a copy of the document
    /// counts for nothing.
    #[test]
    fn a_changed_setting_counts_in_full() {
        // A clone holds each list and string without spare room.
        let mut before = doc_with_rects(1).clone();
        for letter in ["x", "y"] {
            let mut after = before.clone();
            after.title = letter.repeat(10_000);
            assert_eq!(before.added_bytes(&after), 10_000, "{letter}");
            before = after.clone();
            assert_eq!(after.added_bytes(&before), 0, "{letter}, copied");
        }
    }

    /// An artboard's shorter name hides nothing of the longer name of another one.
    #[test]
    fn names_of_one_list_do_not_offset_each_other() {
        let mut before = doc_with_rects(1);
        let board = before.artboards[0].clone();
        before.artboards.push(board);
        before.artboards[0].name = "x".repeat(10_000);
        before.artboards[1].name.clear();
        let before = before.clone();
        let mut after = before.clone();
        after.artboards[0].name = String::new();
        after.artboards[1].name = "y".repeat(10_000);
        assert_eq!(before.added_bytes(&after), 10_000);
    }

    /// An export asset counts with its name and the objects it lists, also when the list had a place to
    /// spare for it, and a new name for it counts too.
    #[test]
    fn an_asset_in_a_spare_place_counts() {
        let base = doc_with_rects(1).clone();
        let with_places = |nodes: usize, name: &str| {
            let mut d = base.clone();
            d.assets = Vec::with_capacity(4);
            if nodes > 0 {
                d.assets.push(crate::ExportAsset { id: 1, name: name.into(), nodes: vec![NodeId(1); nodes], format_3d: None });
            }
            d
        };
        let (none, one, renamed) = (with_places(0, ""), with_places(1_000, "a"), with_places(1_000, "b"));
        let values = 1 + ALLOC + 1_000 * size_of::<NodeId>();
        assert_eq!(none.added_bytes(&one), size_of::<crate::ExportAsset>() + values);
        assert_eq!(one.added_bytes(&renamed), 1, "the list of objects is the same");
        assert_eq!(one.added_bytes(&with_places(1_000, "a")), 0);
    }

    /// A change of one name or setting does not count the others of its list again, also when they
    /// moved, and a second copy of a name counts.
    #[test]
    fn unchanged_names_and_settings_beside_a_change_add_nothing() {
        let mut before = doc_with_rects(1);
        let board = before.artboards[0].clone();
        before.artboards = ["a", "b", "c"].map(|n| crate::Artboard { name: n.repeat(10_000), ..board.clone() }).into();
        before.extra.insert("large".into(), "x".repeat(10_000).into());
        before.extra.insert("small".into(), "x".into());
        let before = before.clone();

        let mut after = before.clone();
        after.artboards[1].name = "new".into();
        assert_eq!(before.added_bytes(&after), 3, "renamed");

        let mut after = before.clone();
        after.artboards.remove(0);
        assert_eq!(before.added_bytes(&after), 0, "moved up");

        let mut after = before.clone();
        after.artboards[1].name = "a".repeat(10_000);
        assert_eq!(before.added_bytes(&after), 10_000, "a second copy");

        let mut after = before.clone();
        after.extra.insert("small".into(), "y".into());
        let added = before.added_bytes(&after);
        assert!((1..1_000).contains(&added), "{added} bytes for the small setting");
    }

    /// An edited swatch counts no place of the palette again, and a new swatch counts one.
    #[test]
    fn an_edited_swatch_does_not_count_the_palette_again() {
        let swatch = Swatch { name: String::new(), paint: Paint::None, global: false, spot: false };
        let mut before = doc_with_rects(1).clone();
        *before.swatches = vec![swatch.clone(); 1_000];
        let mut after = before.clone();
        after.swatches[500].global = true;
        assert_eq!(before.added_bytes(&after), 0);
        after.swatches.push(swatch);
        assert_eq!(before.added_bytes(&after), size_of::<Swatch>());
    }

    /// What an edit takes out of one list or setting hides nothing that it adds to another.
    #[test]
    fn a_removed_setting_does_not_offset_a_new_one() {
        let mut before = doc_with_rects(1);
        before.title = "x".repeat(20_000);
        let before = before.clone();
        let mut after = before.clone();
        after.title = String::new();
        after.artboards[0].name = "y".repeat(10_000);
        assert_eq!(before.added_bytes(&after), 10_000);
    }

    /// A group that an edit both moves past a sibling and changes adds the same whether it has ten
    /// members or 1,000.
    #[test]
    fn a_moved_and_changed_group_adds_no_copy_of_its_list() {
        let added = |n: usize| {
            let mut d = doc_with_rects(n + 1);
            let id = d.alloc_id();
            let layer = Arc::make_mut(&mut d.layers[0]);
            let kids = layer.children_mut().unwrap();
            let members = kids.drain(..n).collect();
            kids.insert(0, Arc::new(Node::group(id, members)));
            let before = d.clone();
            let layer = d.layers[0].id;
            d.move_node(id, Some(layer), usize::MAX).unwrap();
            d.node_mut(id).unwrap().opacity = 0.5;
            assert_eq!(d.layers[0].children().unwrap()[1].id, id);
            before.added_bytes(&d)
        };
        let (few, many) = (added(10), added(1000));
        assert_eq!(few, many);
        assert!(few >= size_of::<Node>(), "{few} bytes for the changed group");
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

    /// A graph design made of a path that stays in the document as it was shares the path's anchors, and
    /// so does the old version of a path that was copied before it changed.
    #[test]
    fn anchors_that_an_unchanged_path_holds_are_shared() {
        const POINTS: usize = 4000;
        let anchors = POINTS * size_of::<Anchor>();
        assert!(anchors >= Counted::SEARCH_FROM);
        let mut before = doc_with_rects(0);
        let layer = before.layers[0].id;
        let path = PathData::single(SubPath::new(vec![Anchor::corner(kurbo::Point::ZERO); POINTS], true));
        let mut moved = path.clone();
        moved.subpaths.iter_mut().flat_map(|s| s.anchors.iter_mut()).for_each(|a| a.p.x += 5.0);
        let [source, copy] = [0, 1].map(|_| {
            let id = before.alloc_id();
            before.insert(Some(layer), usize::MAX, Node::path(id, path.clone(), Appearance::default_art())).unwrap();
            id
        });
        let added_by_design_of = |path: &PathData| {
            let mut after = before.clone();
            let art = Arc::new(Node::path(after.alloc_id(), path.clone(), Appearance::default_art()));
            after.graph_designs.push(crate::GraphDesign { name: "Design".into(), art });
            before.retained_bytes_each(&after).1
        };
        assert!(added_by_design_of(&path) < anchors, "the design shares the anchors of the path");
        assert!(added_by_design_of(&moved) >= anchors, "a design of another path has anchors of its own");

        let mut after = before.clone();
        let NodeKind::Path { path: changed, .. } = &mut after.node_mut(source).unwrap().kind else { panic!("expected a path") };
        *changed = moved;
        let (kept, added) = before.retained_bytes_each(&after);
        assert!(kept < anchors && added >= anchors, "{kept} and {added} bytes for a path with a copy");
        after.remove(copy).unwrap();
        assert!(before.retained_bytes(&after) >= anchors, "nothing holds the old anchors once the copy is gone");
    }

    /// The search for shared anchors ends after a number of looks that follows the edit's size: anchors
    /// it doesn't reach count. Paths without subpaths take looks too.
    #[test]
    fn the_search_for_shared_anchors_is_bounded() {
        const POINTS: usize = 4000;
        let anchors = POINTS * size_of::<Anchor>();
        let path = PathData::single(SubPath::new(vec![Anchor::corner(kurbo::Point::ZERO); POINTS], true));
        let added_past = |empty_paths: usize| {
            let mut before = doc_with_rects(0);
            let layer = before.layers[0].id;
            let mut woven = Node::group(before.alloc_id(), vec![]);
            woven.extras_mut().intertwine_tiers = vec![PathData::default(); empty_paths];
            before.insert(Some(layer), usize::MAX, woven).unwrap();
            let id = before.alloc_id();
            before.insert(Some(layer), usize::MAX, Node::path(id, path.clone(), Appearance::default_art())).unwrap();
            let mut after = before.clone();
            let art = Arc::new(Node::path(after.alloc_id(), path.clone(), Appearance::default_art()));
            after.graph_designs.push(crate::GraphDesign { name: "Design".into(), art });
            before.retained_bytes_each(&after).1
        };
        assert!(added_past(1) < anchors, "the path is reached");
        assert!(added_past(2 * anchors / Counted::BYTES_PER_LOOK) >= anchors, "the looks end before the path");
    }

    /// The search goes through the unchanged objects in the order of the document: a copy of the changed path that
    /// the edit brought to the front of the tree is found before the looks end in the layer after it.
    #[test]
    fn the_search_reads_a_moved_copy_in_its_new_place() {
        const POINTS: usize = 4000;
        let anchors = POINTS * size_of::<Anchor>();
        let path = PathData::single(SubPath::new(vec![Anchor::corner(kurbo::Point::ZERO); POINTS], true));
        let mut before = doc_with_rects(0);
        let front = before.layers[0].id;
        let back = before.alloc_id();
        before.layers.push(Arc::new(Node::layer(back, "Back", crate::LayerColor::Preset(1))));
        let mut woven = Node::group(before.alloc_id(), vec![]);
        woven.extras_mut().intertwine_tiers = vec![PathData::default(); 2 * anchors / Counted::BYTES_PER_LOOK];
        before.insert(Some(back), usize::MAX, woven).unwrap();
        let ids = [before.alloc_id(), before.alloc_id()];
        for id in ids {
            before.insert(Some(back), usize::MAX, Node::path(id, path.clone(), Appearance::default_art())).unwrap();
        }
        let mut after = before.clone();
        after.node_mut(ids[0]).unwrap().transform(Affine::translate((5.0, 0.0)), false);
        let copy = after.remove(ids[1]).unwrap();
        Arc::make_mut(&mut after.layers[0]).children_mut().unwrap().push(copy);
        assert_eq!(after.parent_of(ids[1]), Some(front));
        let own = before.retained_bytes_each(&after).0;
        assert!(own < anchors, "{own} bytes: the moved copy holds the anchors of the path as it was");
    }

    /// An object given the appearance of one that didn't change shares it, whatever its size.
    #[test]
    fn an_appearance_that_an_unchanged_object_holds_is_shared() {
        let mut before = doc_with_rects(2);
        let [a, b] = [0, 1].map(|i| before.layers[0].children().unwrap()[i].id);
        let xml = "x".repeat(1 << 20);
        let effect = Effect { id: "svg".into(), params: serde_json::json!({"xml": xml}), visible: true };
        before.node_mut(b).unwrap().appearance.effects.push(effect);
        let restyled = |appearance: Shared<Appearance>| {
            let mut after = before.clone();
            after.node_mut(a).unwrap().appearance = appearance;
            before.retained_bytes_each(&after).1
        };
        let large = &before.node(b).unwrap().appearance;
        assert!(restyled(large.clone()) < xml.len(), "the unchanged object holds the appearance");
        assert!(restyled(Shared::new(Appearance::clone(large))) >= xml.len(), "an equal appearance of its own counts");
    }

    #[test]
    fn the_owners_of_mounted_art_count() {
        let mut before = doc_with_rects(1);
        let art = Arc::clone(&before.layers[0].children().unwrap()[0]);
        before.mounted_art.push((art, Value::Null));
        let mut after = before.clone();
        after.mounted_art[0].1 = Value::String("n".repeat(50_000));
        let (kept, added) = before.retained_bytes_each(&after);
        // The two lists can differ in spare room.
        assert!(added >= kept + 45_000, "{added} with an owner of 50,000 bytes, {kept} without");
    }

    #[test]
    fn a_resource_counts_only_when_changed() {
        let before = doc_with_rects(1);
        let mut after = before.clone();
        let same = before.retained_bytes(&after);
        after.swatches.push(before.swatches[1].clone());
        assert!(before.retained_bytes(&after) > same + 1000, "the old swatch list is the old version's own");
    }

    #[test]
    fn retained_svg_source_ids_count_only_when_replaced() {
        let mut before = doc_with_rects(100);
        let ids: Vec<_> = before.layers[0].children().unwrap().iter().map(|c| c.id).collect();
        let assignments = |suffix: &str| {
            ids.iter().map(|&node| crate::SvgSourceId { node, base: format!("path{}", node.0), id: format!("path{}{suffix}", node.0) }).collect()
        };
        before.retain_svg_source_ids(assignments(""));
        let shared = before.clone();
        let unchanged = before.retained_bytes(&shared);
        let mut after = before.clone();
        after.retain_svg_source_ids(assignments("-renamed"));
        let table = vec_bytes(&before.svg_source_ids) + before.svg_source_ids.iter().map(|e| e.base.capacity() + e.id.capacity()).sum::<usize>();
        assert_eq!(before.retained_bytes(&after), unchanged + ALLOC + ARC + table, "the old ID table is the old version's own");
    }
}
