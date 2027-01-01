//! Where the clipping path of a clip group or clipping layer sits among its members: first, under
//! the art, as files keep it, or on top of the art ([`Document::put_clipping_paths`]). A clip finds
//! its clipping path by its mark wherever it is ([`Node::clipping_path_index`]); its place only
//! matters to what reads files by place.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use crate::{ChangedMasks, Document, Node, NodeKind};

/// Where [`Document::put_clipping_paths`] puts each clipping path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClippingPathAt {
    /// First among the clip's members, under the art, as files keep it: versions that take a
    /// clip's first member as its clipping path read it, and a compound path or type, whose mark
    /// files don't keep, is found there again.
    First,
    /// On top of the art (under a layer's ruler guides), marked so that it is still found.
    Top,
}

/// The clips of one tree whose clipping path moved: each by its place (the child indices from the
/// tree's root, as they are once the clips around it have moved theirs), with the index its
/// clipping path moved from and the one it moved to.
type Moves = HashMap<Vec<u32>, (usize, usize)>;

/// Clipping identities resolved once per parent during an immutable document pass.
#[derive(Default)]
pub struct ClippingPathCache(HashMap<crate::NodeId, Option<(usize, crate::NodeId)>>);

impl ClippingPathCache {
    /// The mask of `parent`, or none for a missing parent or a container without a mask.
    /// Discard this cache before editing the document or using another document.
    pub fn get(&mut self, doc: &Document, parent: crate::NodeId) -> Option<crate::NodeId> {
        let entry = self.0.entry(parent).or_insert_with(|| doc.node(parent).and_then(place_and_id));
        entry.map(|(_, id)| id)
    }

    /// The mask among the children of `parent`, a container as the document stores it or a copy
    /// with its members moved, as a blend draws its keys: then the mask is the moved one.
    pub fn child_of<'a>(&mut self, parent: &'a Node) -> Option<&'a Arc<Node>> {
        let (at, _) = (*self.0.entry(parent.id).or_insert_with(|| place_and_id(parent)))?;
        parent.children()?.get(at)
    }
}

/// The index and id of the clipping path of `n`.
fn place_and_id(n: &Node) -> Option<(usize, crate::NodeId)> {
    let at = n.clipping_path_index()?;
    Some((at, n.children()?.get(at)?.id))
}

impl Document {
    /// Whether joining path `taken` on to path `kept`, which removes `taken`, takes the clipping path away
    /// from a clip, or takes a path out of the compound path or group that is one. Two paths in the same
    /// clipping path can be joined.
    pub fn join_takes_clipping_path(&self, kept: crate::NodeId, taken: crate::NodeId) -> bool {
        let around = self.ancestry(kept).unwrap_or_default();
        let held = self.ancestry(taken).unwrap_or_default();
        held.iter().zip(held.iter().skip(1)).any(|(up, id)| {
            let clips = || self.node(*up).zip(self.node(*id)).is_some_and(|(up, n)| up.clips_by(n));
            !around.contains(id) && clips()
        })
    }

    /// Before `replacement` takes the place of the objects `roots`, give it their clip's clipping path
    /// role when that path is all they are, recording in [`Self::clipping_replacements`] that it
    /// replaces that path. One made of the clipping path and other art is art, as a group of them is,
    /// and the clip is released after the edit. A clip group in `roots` does not make its result a
    /// clipping path.
    pub fn mark_clipping_replacement(&mut self, roots: &[crate::NodeId], replacement: &mut Node) {
        let mask = roots.last().and_then(|id| self.parent_of(*id)).and_then(|id| self.node(id)).and_then(Node::clipping_path);
        let source = mask.filter(|mask| roots.iter().all(|id| *id == mask.id)).map(|mask| mask.id);
        replacement.set_clipping_path(source.is_some());
        if let Some(source) = source {
            self.clipping_replacements.push((source, replacement.id));
        }
    }

    /// Forget the clipping paths replaced and copied so far ([`Self::clipping_replacements`],
    /// [`Self::clipping_copies`]) and [`Self::numbered_starts`]: an edit starts and ends with none.
    pub fn clear_clipping_records(&mut self) {
        self.clipping_replacements.clear();
        self.clipping_copies.clear();
        self.numbered_starts.clear();
    }

    /// Whether [`Self::clear_clipping_records`] has something to forget.
    pub fn has_clipping_records(&self) -> bool {
        !self.clipping_replacements.is_empty() || !self.clipping_copies.is_empty() || !self.numbered_starts.is_empty()
    }

    /// Put the clipping path of every clip group and clipping layer in the stored art at `at`: in
    /// the layers with the opacity-mask art of their objects, and in the art of symbols, graph
    /// designs and pattern swatches (the original of a pattern being edited too) and
    /// [`Document::mounted_art`]. What shows doesn't change. With [`ClippingPathAt::Top`] each
    /// clipping path is also marked ([`Node::set_clipping_path`]). The overrides of dynamic symbol
    /// instances ([`crate::SymbolOverride::path`]) go on naming the objects they named in their
    /// symbol's art. Only the branches holding a clip to change are copied.
    pub fn put_clipping_paths(&mut self, at: ClippingPathAt) {
        self.put_clipping_paths_with_native_art(at, 0);
    }

    /// As [`Self::put_clipping_paths`], but the first `native_roots` mounted roots are temporary
    /// projections of serialized art. Keep their clipping paths first even in an open document,
    /// while making their symbol overrides follow the same symbol moves as all other instances.
    pub fn put_clipping_paths_with_native_art(&mut self, at: ClippingPathAt, native_roots: usize) {
        let mut moved: HashMap<String, Moves> = HashMap::new();
        let mut masks = ChangedMasks::default();
        for s in &mut self.symbols {
            let mut moves = Moves::new();
            put_tree(&mut s.art, at, &mut moves, &mut masks);
            moved.entry(s.name.clone()).or_insert(moves);
        }
        moved.retain(|_, moves| !moves.is_empty());
        let mounted_roots = self.mounted_art.len();
        let native_start = self.other_roots_mut().count().saturating_sub(mounted_roots);
        // The temporary roots precede any art already mounted by a caller.
        let mut native_masks = ChangedMasks::default();
        for (i, root) in self.other_roots_mut().enumerate() {
            let native = (native_start..native_start.saturating_add(native_roots)).contains(&i);
            let (order, masks) = if native { (ClippingPathAt::First, &mut native_masks) } else { (at, &mut masks) };
            put_tree(root, order, &mut Moves::new(), masks);
        }
        if moved.is_empty() {
            return;
        }
        let mut masks = ChangedMasks::default();
        for s in &mut self.symbols {
            follow_tree(&mut s.art, &moved, moved_path, &mut masks);
        }
        for root in self.other_roots_mut() {
            follow_tree(root, &moved, moved_path, &mut masks);
        }
    }

    /// Make the overrides of the dynamic symbol instances in `n`, art as this document holds it, name
    /// their objects as a file does: by their places in the symbols' art with each clipping path
    /// first ([`ClippingPathAt::First`]), as [`Self::put_clipping_paths`] leaves them.
    pub fn overrides_to_file_order(&self, n: &mut Node) {
        self.follow_overrides(n, &[], moved_path);
    }

    /// Undo [`Self::overrides_to_file_order`] for `n`, art read in that form. `sent` holds the art of
    /// symbols that takes the place of this document's, by name.
    pub fn overrides_from_file_order(&self, n: &mut Node, sent: &[(String, Node)]) {
        self.follow_overrides(n, sent, path_before);
    }

    /// Before `sent`, art for symbols by name, takes the place of this document's: the overrides of
    /// the dynamic instances of those symbols go on naming the same places of the art in file order
    /// ([`ClippingPathAt::First`]), where `sent` may have its clipping paths elsewhere.
    pub fn overrides_follow_new_art(&mut self, sent: &[(String, Node)]) {
        let names = || sent.iter().map(|(name, _)| name.clone());
        let (before, after) = (self.moves_to_file_order(names(), &[]), self.moves_to_file_order(names(), sent));
        if before == after {
            return;
        }
        for (moved, follow) in [(&before, moved_path as Follow), (&after, path_before as Follow)] {
            let mut masks = ChangedMasks::default();
            let symbols = self.symbols.iter_mut().map(|s| &mut s.art);
            for root in symbols {
                follow_tree(root, moved, follow, &mut masks);
            }
            for root in self.other_roots_mut() {
                follow_tree(root, moved, follow, &mut masks);
            }
        }
    }

    /// Change each override path in `n` by `follow`, given the moves that put the clipping paths in
    /// its symbol's art first. Only the art of the symbols that `n` overrides is read.
    fn follow_overrides(&self, n: &mut Node, sent: &[(String, Node)], follow: Follow) {
        let mut names = BTreeSet::new();
        overridden_symbols(n, &mut names);
        let moved = self.moves_to_file_order(names, sent);
        if !moved.is_empty()
            && let Some(after) = followed(&Arc::new(n.clone()), &moved, follow, &mut ChangedMasks::default())
        {
            *n = after;
        }
    }

    /// The moves that put the clipping paths first in the art of the symbols `names`, as `sent` has
    /// it (by name, the last one of a name) or else this document. Symbols without a move are left out.
    fn moves_to_file_order(&self, names: impl IntoIterator<Item = String>, sent: &[(String, Node)]) -> HashMap<String, Moves> {
        let mut moved = HashMap::new();
        for name in names {
            let art = match sent.iter().rfind(|(sent, _)| *sent == name) {
                Some((_, art)) => Arc::new(art.clone()),
                None => match self.symbols.iter().find(|s| s.name == name) {
                    Some(s) => s.art.clone(),
                    None => continue,
                },
            };
            let mut moves = Moves::new();
            placed(&art, ClippingPathAt::First, &mut vec![], &mut moves, &mut ChangedMasks::default());
            if !moves.is_empty() {
                moved.insert(name, moves);
            }
        }
        moved
    }

    /// Untrusted, in a document just read from a file: a clip's clipping path is its first member
    /// there, so a mark anywhere else is taken off. Versions that took a clip's first member as its clipping path kept the
    /// mark on a path moved within its clip or out of it, and clipped by the member that came first
    /// instead; a mark on another member of a clip, or outside any clip, is such a mark (or one
    /// written by hand). The first member of each clip is then its clipping path, as those versions
    /// showed it. In the same stored art as `put_clipping_paths`, opacity-mask art included.
    pub fn tidy_clipping_marks(&mut self) {
        for s in &mut self.symbols {
            tidy_tree(&mut s.art);
        }
        for root in self.other_roots_mut() {
            tidy_tree(root);
        }
    }

    /// The roots of the stored art other than the symbols': the layers, the art of graph designs
    /// and pattern swatches (the original of a pattern being edited too) and the mounted art.
    fn other_roots_mut(&mut self) -> impl Iterator<Item = &mut Arc<Node>> {
        self.layers
            .iter_mut()
            .chain(self.graph_designs.iter_mut().map(|g| &mut g.art))
            .chain(self.patterns.iter_mut().flat_map(|p| p.art.iter_mut()))
            .chain(self.pattern_edit.iter_mut().filter_map(|pe| pe.original.as_mut()).flat_map(|p| p.art.iter_mut()))
            .chain(self.mounted_art.iter_mut().map(|(n, _)| n))
    }
}

impl Node {
    /// Put the clipping path of every clip in this object (itself, its members and their
    /// opacity-mask art) at `at`, as [`Document::put_clipping_paths`] puts those of a document's
    /// stored art: for art kept elsewhere, as a brush keeps its art (first, as files keep it) and
    /// the art it draws into a document (on top, marked).
    pub fn put_clipping_paths(&mut self, at: ClippingPathAt) {
        self.put_clipping_paths_with(at, &mut ChangedMasks::default());
    }

    /// [`Self::put_clipping_paths`] for one tree of a pass over several, with `masks` for all of them.
    pub fn put_clipping_paths_with(&mut self, at: ClippingPathAt, masks: &mut ChangedMasks) {
        if let Some(n) = placed(self, at, &mut vec![], &mut Moves::new(), masks) {
            *self = n;
        }
    }

    /// Untrusted, in art just read from a file: take off the clipping marks that name no clipping
    /// path of a file, as [`Document::tidy_clipping_marks`] does in a document. This object is the
    /// root of its art, so its own mark comes off too.
    pub fn tidy_clipping_marks(&mut self) {
        if let Some(n) = tidied(self, false) {
            *self = n;
        }
    }
}

/// [`placed`] in place for the tree `root`.
fn put_tree(root: &mut Arc<Node>, at: ClippingPathAt, moves: &mut Moves, masks: &mut ChangedMasks) {
    if let Some(n) = placed(root, at, &mut vec![], moves, masks) {
        *root = Arc::new(n);
    }
}

/// `n` with the clipping paths of the clips in it (itself, its members, and the opacity-mask art of
/// each) put at `at`, or None when none changes. Each clip whose clipping path moved is added to
/// `moves` with its place (`path` is `n`'s), except those in opacity-mask art, which no override
/// names. `masks` holds the mask art changed so far in a pass with the same `at`.
fn placed(n: &Node, at: ClippingPathAt, path: &mut Vec<u32>, moves: &mut Moves, masks: &mut ChangedMasks) -> Option<Node> {
    let mut out = own(n, at).map(|(m, from, to)| {
        if from != to {
            moves.insert(path.clone(), (from, to));
        }
        m
    });
    let put_art = |art: &Arc<Node>, masks: &mut ChangedMasks| placed(art, at, &mut vec![], &mut Moves::new(), masks).map(Arc::new);
    if let Some(art) = n.extras().mask.as_deref().and_then(|m| masks.changed(&m.art, put_art)) {
        let m = out.get_or_insert_with(|| n.clone());
        if let Some(mask) = m.extras_mut().mask.as_mut() {
            mask.art = art;
        }
    }
    let mut changed = vec![];
    let mut starts = vec![];
    for (i, c) in out.as_ref().unwrap_or(n).children().into_iter().flatten().enumerate() {
        path.push(u32::try_from(i).unwrap_or(u32::MAX));
        let start = match &n.kind {
            NodeKind::Blend { spec, .. } => spec.starts.get(i).copied().flatten(),
            _ => None,
        };
        if let Some(start) = start {
            // Only an explicit key start needs its moves isolated. These are the same moves
            // used for symbol overrides, including moves inside a group used as a key.
            let mut key_moves = Moves::new();
            if let Some(after) = placed(c, at, &mut vec![], &mut key_moves, masks) {
                if !key_moves.is_empty() {
                    let remapped = crate::blend::moved_start(c, &after, start as usize, |p, i| {
                        key_moves.get(p).map_or(i, |&(from, to)| child_index_after_move(i, from, to))
                    });
                    starts.push((i, u32::try_from(remapped).unwrap_or(start)));
                }
                changed.push((i, after));
            }
            for (suffix, movement) in key_moves {
                let mut full = path.clone();
                full.extend(suffix);
                moves.insert(full, movement);
            }
        } else if let Some(after) = placed(c, at, path, moves, masks) {
            changed.push((i, after));
        }
        path.pop();
    }
    if !changed.is_empty() {
        let m = out.get_or_insert_with(|| n.clone());
        if let Some(children) = m.children_mut() {
            for (i, c) in changed {
                if let Some(slot) = children.get_mut(i) {
                    *slot = Arc::new(c);
                }
            }
        }
    }
    if !starts.is_empty()
        && let Some(Node { kind: NodeKind::Blend { spec, .. }, .. }) = out.as_mut()
    {
        for (i, start) in starts {
            if let Some(slot) = spec.starts.get_mut(i) {
                *slot = Some(start);
            }
        }
    }
    out
}

/// `n` with its own clipping path at `at` (and marked, for [`ClippingPathAt::Top`]), with the index
/// it moved from and to. Clearing other marks before moving the chosen path preserves which
/// member clips, even if a caller supplies a clip whose members carry conflicting marks.
fn own(n: &Node, at: ClippingPathAt) -> Option<(Node, usize, usize)> {
    let from = n.clipping_path_index()?;
    let children = n.children()?;
    let path = children.get(from).filter(|c| !c.is_ruler_guide())?;
    let to = match at {
        ClippingPathAt::First => 0,
        ClippingPathAt::Top => Node::guide_run_start(children).checked_sub(1)?,
    };
    let mark = at == ClippingPathAt::Top && !path.is_clipping_path();
    let other_marked = |(i, c): (usize, &Arc<Node>)| i != from && c.is_clipping_path();
    if from == to && !mark && !children.iter().enumerate().any(other_marked) {
        return None;
    }
    let mut m = n.clone();
    let children = m.children_mut()?;
    for (i, child) in children.iter_mut().enumerate() {
        if other_marked((i, child)) {
            Arc::make_mut(child).set_clipping_path(false);
        }
    }
    let mut path = children.remove(from);
    if mark {
        Arc::make_mut(&mut path).set_clipping_path(true);
    }
    children.insert(to.min(children.len()), path);
    Some((m, from, to))
}

/// [`tidied`] in place for the tree `root`, whose root is in no clip.
fn tidy_tree(root: &mut Arc<Node>) {
    if let Some(n) = tidied(root, false) {
        *root = Arc::new(n);
    }
}

/// `n` with the clipping marks in it taken off except on the first member of each clip (`first`:
/// `n` is one, or a member of a group or compound path that is), or None when none is. The members
/// of a compound clipping path keep the marks an imported file gave them. The root of opacity-mask
/// art is in no clip.
fn tidied(n: &Node, first: bool) -> Option<Node> {
    let mut out = (!first && n.is_clipping_path()).then(|| {
        let mut m = n.clone();
        m.set_clipping_path(false);
        m
    });
    if let Some(art) = n.extras().mask.as_deref().and_then(|m| tidied(&m.art, false)) {
        let m = out.get_or_insert_with(|| n.clone());
        if let Some(mask) = m.extras_mut().mask.as_mut() {
            mask.art = Arc::new(art);
        }
    }
    let clips = n.clips();
    let changed: Vec<(usize, Node)> =
        n.children().into_iter().flatten().enumerate().filter_map(|(i, c)| tidied(c, if clips { i == 0 } else { first }).map(|c| (i, c))).collect();
    if !changed.is_empty() {
        let m = out.get_or_insert_with(|| n.clone());
        if let Some(children) = m.children_mut() {
            for (i, c) in changed {
                if let Some(slot) = children.get_mut(i) {
                    *slot = Arc::new(c);
                }
            }
        }
    }
    out
}

/// [`followed`] in place for the tree `root`.
fn follow_tree(root: &mut Arc<Node>, moved: &HashMap<String, Moves>, follow: Follow, masks: &mut ChangedMasks) {
    if let Some(n) = followed(root, moved, follow, masks) {
        *root = Arc::new(n);
    }
}

/// How an override's path follows the moves in its symbol's art: [`moved_path`] or [`path_before`].
type Follow = fn(&[u32], &Moves) -> Vec<u32>;

/// Add to `names` the symbols whose dynamic instances in `n` (opacity-mask art included) have
/// overrides.
fn overridden_symbols(n: &Node, names: &mut BTreeSet<String>) {
    n.walk(&mut |n| {
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
            && !n.extras().symbol_overrides.is_empty()
        {
            names.insert(symbol.clone());
        }
        if let Some(mask) = &n.extras().mask {
            overridden_symbols(&mask.art, names);
        }
    });
}

/// `n` with the overrides of the dynamic symbol instances in it (opacity-mask art included)
/// following by `follow` the clipping paths `moved` moved in their symbols' art, or None when none
/// changes. `masks` holds the mask art changed so far in a pass with the same `moved` and `follow`.
fn followed(n: &Arc<Node>, moved: &HashMap<String, Moves>, follow: Follow, masks: &mut ChangedMasks) -> Option<Node> {
    let mut out = None;
    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
        && let Some(moves) = moved.get(symbol)
    {
        let overrides = &n.extras().symbol_overrides;
        let paths: Vec<Vec<u32>> = overrides.iter().map(|o| follow(&o.path, moves)).collect();
        if overrides.iter().zip(&paths).any(|(o, p)| o.path != *p) {
            let mut m = (**n).clone();
            for (o, p) in m.extras_mut().symbol_overrides.iter_mut().zip(paths) {
                o.path = p;
            }
            out = Some(m);
        }
    }
    let follow_art = |art: &Arc<Node>, masks: &mut ChangedMasks| followed(art, moved, follow, masks).map(Arc::new);
    if let Some(art) = n.extras().mask.as_deref().and_then(|m| masks.changed(&m.art, follow_art)) {
        let m = out.get_or_insert_with(|| (**n).clone());
        if let Some(mask) = m.extras_mut().mask.as_mut() {
            mask.art = art;
        }
    }
    let changed: Vec<(usize, Node)> =
        n.children().into_iter().flatten().enumerate().filter_map(|(i, c)| followed(c, moved, follow, masks).map(|c| (i, c))).collect();
    if !changed.is_empty() {
        let m = out.get_or_insert_with(|| (**n).clone());
        if let Some(children) = m.children_mut() {
            for (i, c) in changed {
                if let Some(slot) = children.get_mut(i) {
                    *slot = Arc::new(c);
                }
            }
        }
    }
    out
}

/// `path` (child indices in a tree before `moves`) in the tree after them.
fn moved_path(path: &[u32], moves: &Moves) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::with_capacity(path.len());
    for &i in path {
        let i = match moves.get(&out) {
            Some(&(from, to)) => u32::try_from(child_index_after_move(i as usize, from, to)).unwrap_or(i),
            None => i,
        };
        out.push(i);
    }
    out
}

/// `path` (child indices in a tree after `moves`) in the tree before them.
fn path_before(path: &[u32], moves: &Moves) -> Vec<u32> {
    let before = |(depth, &i): (usize, &u32)| match moves.get(&path[..depth]) {
        Some(&(from, to)) => u32::try_from(child_index_after_move(i as usize, to, from)).unwrap_or(i),
        None => i,
    };
    path.iter().enumerate().map(before).collect()
}

/// Where the member at index `i` goes when the member at `from` moves to `to`.
pub fn child_index_after_move(i: usize, from: usize, to: usize) -> usize {
    if i == from {
        return to;
    }
    let j = if i > from { i - 1 } else { i };
    if j >= to { j + 1 } else { j }
}

#[cfg(test)]
mod tests {
    use craft_geom::Rect;
    use vectorcraft_color::{Color, Paint};

    use super::*;
    use crate::{NodeId, Symbol, SymbolOverride};

    fn rect(id: u64) -> Arc<Node> {
        Arc::new(Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), crate::Appearance::default_art()))
    }

    fn marked(id: u64) -> Arc<Node> {
        let mut n = rect(id);
        Arc::make_mut(&mut n).set_clipping_path(true);
        n
    }

    fn ids(n: &Node) -> Vec<u64> {
        n.children().unwrap().iter().map(|c| c.id.0).collect()
    }

    /// Moving the clipping paths, and the overrides that follow them, changes an opacity mask that objects
    /// of the layers, a symbol and a pattern share once, and they share the result.
    #[test]
    fn an_opacity_mask_that_objects_share_is_changed_once() {
        let mut d = Document::new(100.0, 100.0);
        let clip = |id, art| Node::new(NodeId(id), NodeKind::Group { children: vec![art, marked(id + 1)], clip: true });
        d.symbols.push(Symbol { name: "s".into(), art: Arc::new(clip(10, rect(12))), dynamic: true });
        let mut instance = Node::new(NodeId(20), NodeKind::SymbolInstance { symbol: "s".into(), xf: Default::default() });
        instance.extras_mut().symbol_overrides.push(SymbolOverride { path: vec![0], ..Default::default() });
        let mask = crate::OpacityMask::new(clip(30, Arc::new(instance)), true);
        let masked = |id| Arc::new(Node::clone(&rect(id)).with_mask(Some(Box::new(mask.clone()))));
        let layer = d.layers[0].id;
        for id in [40, 41] {
            d.insert(Some(layer), usize::MAX, Node::clone(&masked(id))).unwrap();
        }
        d.symbols.push(Symbol { name: "masked".into(), art: masked(42), dynamic: false });
        d.patterns.push(crate::PatternDef::new("tile", vec![masked(43), masked(44)]));
        // Two tiles hold the one object that has this mask.
        let owner = Node::clone(&rect(50)).with_mask(Some(Box::new(crate::OpacityMask::new(clip(60, rect(62)), true))));
        let owner = Arc::new(owner);
        for id in [51, 52] {
            d.patterns.push(crate::PatternDef::new("owner", vec![Arc::new(Node::group(NodeId(id), vec![owner.clone()]))]));
        }

        for (at, order, path) in [(ClippingPathAt::First, [31, 20], 1), (ClippingPathAt::Top, [20, 31], 0)] {
            d.put_clipping_paths(at);
            let objects = d.layers[0].children().unwrap().iter().chain([&d.symbols[1].art]).chain(&d.patterns[0].art);
            let arts: Vec<_> = objects.map(|n| &n.extras().mask.as_deref().unwrap().art).collect();
            assert_eq!(arts.len(), 5);
            assert_eq!(arts.iter().filter(|art| Arc::ptr_eq(art, arts[0])).count(), 5);
            assert_eq!(ids(arts[0]), order);
            let instance = arts[0].children().unwrap().iter().find(|n| n.id == NodeId(20)).unwrap();
            assert_eq!(instance.extras().symbol_overrides[0].path, [path]);
            let [first, second] = [1, 2].map(|i| &d.patterns[i].art[0].children().unwrap()[0].extras().mask.as_deref().unwrap().art);
            assert!(Arc::ptr_eq(first, second), "{at:?}");
            assert_eq!(ids(first)[usize::from(path == 0)], 61, "{at:?}");
        }
    }

    /// A file keeps each clipping path first in its clip: a mark on another member (one moved up
    /// within its clip), a second mark in one clip, and marks outside clips (in a group, in the
    /// layer) come off, in symbol art too, and the first member of each clip is its clipping path.
    #[test]
    fn marks_off_a_clips_first_member_come_off_a_file() {
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id;
        let moved_up = Node::new(NodeId(101), NodeKind::Group { children: vec![rect(102), marked(103)], clip: true });
        let two = Node::new(NodeId(104), NodeKind::Group { children: vec![marked(105), marked(106)], clip: true });
        let plain = Node::group(NodeId(107), vec![marked(108), rect(109)]);
        for (i, n) in [moved_up, two, plain, (*marked(110)).clone()].into_iter().enumerate() {
            d.insert(Some(layer), i, n).unwrap();
        }
        let art = Node::new(NodeId(113), NodeKind::Group { children: vec![rect(111), marked(112)], clip: true });
        d.symbols.push(Symbol { name: "s".into(), art: Arc::new(art), dynamic: false });

        d.tidy_clipping_marks();
        d.put_clipping_paths(ClippingPathAt::Top);
        let marks = |d: &Document, id: u64| d.node(NodeId(id)).unwrap().is_clipping_path();
        let clips_by = |n: &Node| n.clipping_path().map(|c| c.id.0);
        let moved_up = d.node(NodeId(101)).unwrap();
        assert_eq!((ids(moved_up), clips_by(moved_up)), (vec![103, 102], Some(102)), "the first member clips, on top");
        assert!(marks(&d, 102) && !marks(&d, 103));
        let two = d.node(NodeId(104)).unwrap();
        assert_eq!((ids(two), clips_by(two)), (vec![106, 105], Some(105)));
        assert!(!marks(&d, 106));
        assert!(!marks(&d, 108) && !marks(&d, 110), "outside clips");
        let art = d.symbols[0].art.clone();
        assert_eq!((ids(&art), clips_by(&art)), (vec![112, 111], Some(111)));
        assert!(!art.children().unwrap()[0].is_clipping_path());
        // A document whose marks are where a file keeps them is left as it is.
        let mut again = d.clone();
        again.put_clipping_paths(ClippingPathAt::First);
        let first = again.clone();
        again.tidy_clipping_marks();
        assert_eq!(serde_json::to_value(&again).unwrap(), serde_json::to_value(&first).unwrap());
    }

    /// A join takes a clipping path away when it removes the path itself or a path in a clipping group, but not
    /// when both paths are in that group or the clipping path is the one kept. The marks that an imported
    /// compound clipping path has on its members do not count.
    #[test]
    fn a_join_that_takes_a_clipping_path_is_found() {
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id;
        let mut mask = Node::group(NodeId(102), vec![rect(103), rect(104)]);
        mask.set_clipping_path(true);
        let by_group = Node::new(NodeId(101), NodeKind::Group { children: vec![rect(105), Arc::new(mask)], clip: true });
        let by_path = Node::new(NodeId(106), NodeKind::Group { children: vec![rect(107), marked(108)], clip: true });
        let members = vec![marked(111), marked(112)];
        let mut compound = Node::new(NodeId(110), NodeKind::Compound { children: members, rule: craft_geom::FillRule::NonZero });
        compound.set_clipping_path(true);
        let by_compound = Node::new(NodeId(109), NodeKind::Group { children: vec![rect(113), Arc::new(compound)], clip: true });
        for n in [(*rect(100)).clone(), by_group, by_path, by_compound] {
            d.insert(Some(layer), 0, n).unwrap();
        }
        let takes = |kept: u64, taken: u64| d.join_takes_clipping_path(NodeId(kept), NodeId(taken));
        assert!(takes(100, 111) && !takes(111, 112));
        assert!(takes(100, 108) && takes(107, 108) && takes(100, 103) && takes(105, 104));
        assert!(!takes(108, 100) && !takes(103, 104) && !takes(103, 100) && !takes(100, 107) && !takes(108, 108));
    }

    /// The first child of a clipping layer without marks is its clipping path, so a join leaves it there. The
    /// other art in the layer can be joined, and so can the first child once the layer does not clip.
    #[test]
    fn a_join_that_takes_an_unmarked_clipping_path_of_a_layer_is_found() {
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id;
        for (i, id) in [100, 101, 102].into_iter().enumerate() {
            d.insert(Some(layer), i, (*rect(id)).clone()).unwrap();
        }
        for clips in [true, false] {
            d.node_mut(layer).unwrap().set_clips(clips);
            assert_eq!(d.join_takes_clipping_path(NodeId(101), NodeId(100)), clips);
            assert!(!d.join_takes_clipping_path(NodeId(101), NodeId(102)), "clips: {clips}");
        }
    }

    /// An imported compound clipping path has marks on its members. They stay, and the marks in the
    /// art it clips and in a clip inside a clipping group come off as elsewhere.
    #[test]
    fn marks_inside_a_clipping_path_stay() {
        let compound = |id: u64, member: u64| {
            Arc::new(Node::new(NodeId(id), NodeKind::Compound { children: vec![marked(member)], rule: craft_geom::FillRule::NonZero }))
        };
        let mut clip = Node::new(NodeId(1), NodeKind::Group { children: vec![compound(2, 3), compound(4, 5)], clip: true });
        clip.tidy_clipping_marks();
        let marks = |n: &Node| {
            let mut out = vec![];
            n.walk(&mut |n| out.extend(n.is_clipping_path().then_some(n.id.0)));
            out
        };
        assert_eq!(marks(&clip), [3]);
        let nested = Node::new(NodeId(6), NodeKind::Group { children: vec![rect(7), marked(8)], clip: true });
        let mut clip = Node::new(NodeId(9), NodeKind::Group { children: vec![Arc::new(nested), rect(10)], clip: true });
        clip.tidy_clipping_marks();
        assert_eq!(marks(&clip), [0; 0]);
    }

    #[test]
    fn duplicate_symbol_names_follow_only_the_first_definition() {
        for first_moves in [false, true] {
            let mut d = Document::new(100.0, 100.0);
            let first = Node::new(
                NodeId(100),
                NodeKind::Group {
                    children: if first_moves { vec![rect(101), rect(102), rect(103)] } else { vec![rect(102), rect(103), marked(101)] },
                    clip: true,
                },
            );
            let second = Node::new(NodeId(200), NodeKind::Group { children: vec![rect(201), rect(202)], clip: true });
            d.symbols = vec![
                Symbol { name: "s".into(), art: Arc::new(first), dynamic: true },
                Symbol { name: "s".into(), art: Arc::new(second), dynamic: true },
            ];
            let mut instance = Node::new(NodeId(300), NodeKind::SymbolInstance { symbol: "s".into(), xf: Default::default() });
            instance.extras_mut().symbol_overrides.push(SymbolOverride {
                path: vec![if first_moves { 2 } else { 1 }],
                fill: Some(Paint::solid(Color::BLACK)),
                ..Default::default()
            });
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, instance).unwrap();
            d.put_clipping_paths(ClippingPathAt::Top);
            assert_eq!(d.node(NodeId(300)).unwrap().extras().symbol_overrides[0].path, [1]);
            assert_eq!(ids(&d.symbols[1].art), [202, 201], "every definition is normalized");
        }
    }

    #[test]
    fn clipping_identity_cache_keeps_masks_absence_and_missing_parents() {
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, Node::new(NodeId(100), NodeKind::Group { children: vec![rect(101), marked(102)], clip: true })).unwrap();
        let mut cache = ClippingPathCache::default();
        let mut looked_up = None;
        for _ in 0..3 {
            assert_eq!(cache.get(&d, NodeId(100)), Some(NodeId(102)));
            assert_eq!(cache.get(&d, layer), None);
            assert_eq!(cache.get(&d, NodeId(999)), None);
            let now = crate::path_lookups();
            if let Some(before) = looked_up {
                assert_eq!(now, before, "repeated sibling queries do not look up parents again, including misses");
            }
            looked_up = Some(now);
        }
    }

    /// What takes a clipping path's place alone, by wrapping or replacing it, is recorded as its
    /// replacement; what takes the clip's art along, or has no shape to clip by, is not.
    #[test]
    fn what_takes_a_clipping_paths_place_is_recorded() {
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, Node::new(NodeId(100), NodeKind::Group { children: vec![rect(101), marked(102)], clip: true })).unwrap();
        let (art, mask, new) = (NodeId(101), NodeId(102), NodeId(200));
        let wrapped = |ids: &[NodeId]| {
            let mut d = d.clone();
            d.wrap(ids, |children| Node::group(new, children)).unwrap();
            d.clipping_replacements
        };
        assert_eq!(wrapped(&[mask]), [(mask, new)]);
        assert_eq!(wrapped(&[art, mask]), []);
        assert_eq!(wrapped(&[art]), []);
        let beside = |items: Vec<(NodeId, Vec<Node>)>, replace| {
            let mut d = d.clone();
            d.insert_beside(items, replace).unwrap();
            d.clipping_replacements
        };
        let path = || vec![(*rect(200)).clone()];
        assert_eq!(beside(vec![(mask, path())], true), [(mask, new)]);
        assert_eq!(beside(vec![(mask, path())], false), [], "put above it");
        assert_eq!(beside(vec![(art, vec![]), (mask, path())], true), [], "the art went too");
        let instance = Node::new(new, NodeKind::SymbolInstance { symbol: "s".into(), xf: Default::default() });
        assert_eq!(beside(vec![(mask, vec![instance])], true), [], "no shape to clip by");
        let swapped = vec![(art, vec![(*marked(102)).clone()]), (mask, vec![(*rect(101)).clone()])];
        assert_eq!(beside(swapped, true), [], "both are still there");
    }

    /// An unchanged copy of a clipping path is recorded as one, and a changed one is not: it can be
    /// what a conversion made of the path.
    #[test]
    fn unchanged_copies_of_a_clipping_path_are_recorded() {
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, Node::new(NodeId(100), NodeKind::Group { children: vec![rect(101), marked(102)], clip: true })).unwrap();
        let path = marked(102);
        let copy = d.reid(&path).id;
        assert_eq!(d.clipping_copies, [copy]);
        d.reid(&rect(101));
        let mut changed = (*path).clone();
        changed.name = Some("Outline".into());
        d.reid(&changed);
        assert_eq!(d.clipping_copies, [copy], "neither art nor a changed clipping path");
        d.clipping_replacements.push((path.id, copy));
        d.clear_clipping_records();
        assert_eq!((d.clipping_copies, d.clipping_replacements), (vec![], vec![]));
    }

    /// A path through a clip and a clip inside it goes to file order and back, and a path to an
    /// object of another symbol stays.
    #[test]
    fn overrides_go_to_file_order_and_back() {
        let mut d = Document::new(100.0, 100.0);
        // [2, clip 3 of [4, 5, mask 6], mask 7], in a file [7, 2, clip 3 of [6, 4, 5]].
        let inner = Node::new(NodeId(3), NodeKind::Group { children: vec![rect(4), rect(5), marked(6)], clip: true });
        let art = Node::new(NodeId(1), NodeKind::Group { children: vec![rect(2), Arc::new(inner), marked(7)], clip: true });
        d.symbols.push(Symbol { name: "s".into(), art: Arc::new(art), dynamic: true });
        d.symbols.push(Symbol { name: "plain".into(), art: rect(8), dynamic: true });
        let instance = |symbol: &str, paths: &[&[u32]]| {
            let mut n = Node::new(NodeId(20), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Default::default() });
            n.extras_mut().symbol_overrides = paths.iter().map(|p| SymbolOverride { path: p.to_vec(), ..Default::default() }).collect();
            Arc::new(n)
        };
        let held = Node::group(NodeId(21), vec![instance("s", &[&[0], &[1, 0], &[1, 1], &[1, 2], &[2]]), instance("plain", &[&[0]])]);
        let paths = |n: &Node| {
            let of = |n: &Arc<Node>| n.extras().symbol_overrides.iter().map(|o| o.path.clone()).collect::<Vec<_>>();
            n.children().unwrap().iter().map(of).collect::<Vec<_>>()
        };
        let mut n = held.clone();
        d.overrides_to_file_order(&mut n);
        assert_eq!(paths(&n), [vec![vec![1], vec![2, 1], vec![2, 2], vec![2, 0], vec![0]], vec![vec![0]]]);
        d.overrides_from_file_order(&mut n, &[]);
        assert_eq!(paths(&n), paths(&held));
        // Art sent for the symbol gives the places instead of the document's.
        let sent = Node::new(NodeId(1), NodeKind::Group { children: vec![rect(2), marked(7)], clip: true });
        let mut n = Node::group(NodeId(22), vec![instance("s", &[&[0], &[1]])]);
        d.overrides_from_file_order(&mut n, &[("s".into(), sent)]);
        assert_eq!(paths(&n), [vec![vec![1], vec![0]]]);
    }

    /// An instance's override goes on naming its object when the symbol's art comes back with its
    /// clipping path, which was between the art, on top.
    #[test]
    fn overrides_follow_art_that_comes_back_in_another_order() {
        let mut d = Document::new(100.0, 100.0);
        let clip = |children| Node::new(NodeId(1), NodeKind::Group { children, clip: true });
        d.symbols.push(Symbol { name: "s".into(), art: Arc::new(clip(vec![rect(2), marked(3), rect(4)])), dynamic: true });
        let mut instance = Node::new(NodeId(20), NodeKind::SymbolInstance { symbol: "s".into(), xf: Default::default() });
        instance.extras_mut().symbol_overrides = [0, 1, 2].map(|i| SymbolOverride { path: vec![i], ..Default::default() }).to_vec();
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, instance).unwrap();
        let places = |d: &Document| d.node(NodeId(20)).unwrap().extras().symbol_overrides.iter().map(|o| o.path[0]).collect::<Vec<_>>();
        d.overrides_follow_new_art(&[("s".into(), clip(vec![rect(2), marked(3), rect(4)]))]);
        assert_eq!(places(&d), [0, 1, 2], "the same order");
        d.overrides_follow_new_art(&[("s".into(), clip(vec![rect(2), rect(4), marked(3)]))]);
        assert_eq!(places(&d), [0, 2, 1]);
    }

    #[test]
    fn moved_index_follows_one_member_moving() {
        // [a, b, c, d]: b to the top, then back first.
        assert_eq!((0..4).map(|i| child_index_after_move(i, 1, 3)).collect::<Vec<_>>(), [0, 3, 1, 2]);
        assert_eq!((0..4).map(|i| child_index_after_move(i, 3, 0)).collect::<Vec<_>>(), [1, 2, 3, 0]);
        assert_eq!((0..3).map(|i| child_index_after_move(i, 1, 1)).collect::<Vec<_>>(), [0, 1, 2]);
    }

    #[test]
    fn moving_a_clip_with_two_marks_retains_the_original_mask() {
        let mut clip = Node::new(NodeId(1), NodeKind::Group { children: vec![marked(2), marked(3)], clip: true });
        clip.put_clipping_paths(ClippingPathAt::Top);
        assert_eq!(ids(&clip), [3, 2]);
        assert_eq!(clip.clipping_path().map(|c| c.id), Some(NodeId(2)));
        assert!(!clip.children().unwrap()[0].is_clipping_path());
    }

    #[test]
    fn persisted_blend_starts_follow_direct_and_nested_clip_moves() {
        use crate::BlendSpec;
        use crate::blend::{Lerp, start_paths, start_point};

        let key = |x: f64, mask_index: usize, wrap: bool| {
            // All IDs repeat. Mask and art have coincident first anchors but different contours.
            let leaf = |y: f64, width: f64| {
                let mut p = craft_geom::shapes::rectangle(Rect::new(x, y, x + width, y + 10.0));
                p.subpaths.extend(craft_geom::shapes::rectangle(Rect::new(x, y + 20.0, x + width, y + 30.0)).subpaths);
                Arc::new(Node::path(NodeId(0), p, crate::Appearance::default_art()))
            };
            let clip = |mut children: Vec<Arc<Node>>, mut mask: Arc<Node>, index| {
                Arc::make_mut(&mut mask).set_clipping_path(true);
                children.insert(index, mask);
                Arc::new(Node::new(NodeId(0), NodeKind::Group { children, clip: true }))
            };
            let inner = clip(vec![leaf(50.0, 30.0)], leaf(50.0, 60.0), mask_index % 2);
            let outer = clip(vec![leaf(0.0, 20.0), inner], leaf(0.0, 80.0), mask_index);
            if wrap { Arc::new(Node::group(NodeId(0), vec![outer])) } else { outer }
        };
        let parts = |n: &Node| match &n.kind {
            NodeKind::Blend { children, spec } => (children.clone(), spec.clone()),
            _ => panic!("expected a blend"),
        };
        // Include the owning contour and local anchor index, so coincident points alone cannot
        // make the selection check pass after a start has moved to another contour.
        let selected = |n: &Node, mut s: usize| {
            for (p, _) in start_paths(n) {
                let count = p.subpaths.iter().map(|sp| sp.anchors.len()).sum::<usize>();
                if s < count {
                    return Some((serde_json::to_value(p).unwrap(), s));
                }
                s -= count;
            }
            None
        };
        for wrap in [false, true] {
            for mask_index in 0..3 {
                // Cover every anchor, including later subpaths, in both an earlier and a later
                // key. The middle key has no explicit start; the trailing reference is malformed.
                for s in 0..32 {
                    let starts = vec![Some(s), None, Some((s + 13) % 32), Some(77)];
                    let mut blend = Node::new(
                        NodeId(0),
                        NodeKind::Blend {
                            children: vec![key(0.0, mask_index, wrap), key(100.0, 0, wrap), key(200.0, (mask_index + 1) % 3, wrap)],
                            spec: Box::new(BlendSpec { starts: starts.clone(), ..Default::default() }),
                        },
                    );
                    let (before, spec) = parts(&blend);
                    let expected = Lerp::new(&before[0], &before[2], (spec.start(0), spec.start(2)));
                    for at in [ClippingPathAt::Top, ClippingPathAt::First] {
                        blend.put_clipping_paths(at);
                        let (after, remapped) = parts(&blend);
                        for i in [0, 2] {
                            assert_eq!(selected(&before[i], spec.start(i).unwrap()), selected(&after[i], remapped.start(i).unwrap()));
                            assert_eq!(start_point(&before[i], spec.start(i).unwrap()), start_point(&after[i], remapped.start(i).unwrap()));
                        }
                        assert_eq!(remapped.starts[1], None);
                        assert_eq!(remapped.starts[3], Some(77));
                        let actual = Lerp::new(&after[0], &after[2], (remapped.start(0), remapped.start(2)));
                        for t in [0.0, 0.5, 1.0] {
                            assert_eq!(
                                serde_json::to_value(actual.at(t)).unwrap(),
                                serde_json::to_value(expected.at(t)).unwrap(),
                                "{at:?}, start {s}, t {t}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn blend_start_normalization_keeps_missing_invalid_and_collapsed_references() {
        use crate::BlendSpec;
        use crate::blend::{Lerp, start_point};

        let clip = Arc::new(Node::new(NodeId(0), NodeKind::Group { children: vec![marked(0), rect(0)], clip: true }));
        // The second child of this plain group has no counterpart and is interpolated against
        // its collapsed copy. Its explicit start must follow the nested clip just the same.
        let a = Arc::new(Node::group(NodeId(0), vec![rect(0), clip.clone()]));
        let b = Arc::new(Node::group(NodeId(0), vec![rect(0)]));
        for starts in [vec![], vec![None], vec![Some(u32::MAX), Some(4)], vec![Some(9), None]] {
            let mut blend = Node::new(
                NodeId(0),
                NodeKind::Blend { children: vec![a.clone(), b.clone()], spec: Box::new(BlendSpec { starts: starts.clone(), ..Default::default() }) },
            );
            let spec = BlendSpec { starts: starts.clone(), ..Default::default() };
            let expected = Lerp::new(&a, &b, (spec.start(0), spec.start(1)));
            for at in [ClippingPathAt::Top, ClippingPathAt::First] {
                blend.put_clipping_paths(at);
                let NodeKind::Blend { children, spec } = &blend.kind else { panic!("expected a blend") };
                assert_eq!(spec.starts.len(), starts.len());
                if starts.first().copied().flatten() == Some(9) {
                    assert_eq!(start_point(&children[0], spec.start(0).unwrap()), start_point(&a, 9));
                } else {
                    assert_eq!(spec.starts, starts);
                }
                let actual = Lerp::new(&children[0], &children[1], (spec.start(0), spec.start(1)));
                assert_eq!(serde_json::to_value(actual.at(0.5)).unwrap(), serde_json::to_value(expected.at(0.5)).unwrap());
            }
        }
    }

    /// A clip group clips by its marked member, or by its first when none is marked, and by no other.
    #[test]
    fn a_clip_group_clips_by_one_member() {
        let clips_by = |children: Vec<Arc<Node>>, clip: bool| -> Vec<bool> {
            let n = Node::new(NodeId(1), NodeKind::Group { children: children.clone(), clip });
            children.iter().map(|c| n.clips_by(c)).collect()
        };
        assert_eq!(clips_by(vec![rect(2), marked(3), marked(4)], true), [false, true, false]);
        assert_eq!(clips_by(vec![rect(2), rect(3)], true), [true, false]);
        assert_eq!(clips_by(vec![rect(2), marked(3)], false), [false, false], "a plain group");
    }

    /// A clip group's first member, unmarked, goes on top marked, and back first; a layer's
    /// clipping path goes under its ruler guides; an instance's override follows the object it
    /// names in its symbol's art.
    #[test]
    fn clipping_paths_go_on_top_and_back_first_and_overrides_follow() {
        let mut d = Document::new(100.0, 100.0);
        // A symbol whose art is a clip group [mask 2, a 3, b 4], and an instance overriding b.
        let art = Node::new(NodeId(1), NodeKind::Group { children: vec![rect(2), rect(3), rect(4)], clip: true });
        d.symbols.push(Symbol { name: "s".into(), art: Arc::new(art), dynamic: true });
        let mut instance = Node::new(NodeId(10), NodeKind::SymbolInstance { symbol: "s".into(), xf: Default::default() });
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        instance.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![2], fill: Some(red), ..Default::default() }];
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, instance).unwrap();
        // A clip group in the layer, with a nested clip group as its art.
        let inner = Node::new(NodeId(21), NodeKind::Group { children: vec![rect(22), rect(23)], clip: true });
        let outer = Node::new(NodeId(20), NodeKind::Group { children: vec![rect(24), Arc::new(inner)], clip: true });
        d.insert(Some(layer), 1, outer).unwrap();

        d.put_clipping_paths(ClippingPathAt::Top);
        let art = d.symbols[0].art.clone();
        assert_eq!(ids(&art), [3, 4, 2]);
        assert!(art.children().unwrap()[2].is_clipping_path(), "marked");
        assert_eq!(d.node(NodeId(10)).unwrap().extras().symbol_overrides[0].path, [1], "b, now second");
        let outer = d.node(NodeId(20)).unwrap();
        assert_eq!(ids(outer), [21, 24]);
        assert_eq!(ids(d.node(NodeId(21)).unwrap()), [23, 22]);
        assert_eq!(outer.clipping_path().map(|c| c.id), Some(NodeId(24)));
        // Again: nothing moves.
        let again = d.clone();
        d.put_clipping_paths(ClippingPathAt::Top);
        assert!(Arc::ptr_eq(&again.layers[0], &d.layers[0]) && Arc::ptr_eq(&again.symbols[0].art, &d.symbols[0].art));

        d.put_clipping_paths(ClippingPathAt::First);
        assert_eq!(ids(&d.symbols[0].art), [2, 3, 4]);
        assert_eq!(d.node(NodeId(10)).unwrap().extras().symbol_overrides[0].path, [2]);
        assert_eq!(ids(d.node(NodeId(20)).unwrap()), [24, 21]);
        assert_eq!(ids(d.node(NodeId(21)).unwrap()), [22, 23]);

        // A clipping layer: its clipping path goes under its ruler guides.
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id;
        for (i, id) in [31, 32].into_iter().enumerate() {
            d.insert(Some(layer), i, (*rect(id)).clone()).unwrap();
        }
        let guide = d.alloc_id();
        d.insert(Some(layer), usize::MAX, Node::new(guide, NodeKind::RulerGuide { vertical: true, pos: 10.0, angle: 0.0, artboard: None })).unwrap();
        d.node_mut(layer).unwrap().set_clips(true);
        d.put_clipping_paths(ClippingPathAt::Top);
        let l = d.node(layer).unwrap();
        assert_eq!(ids(l), [32, 31, guide.0]);
        assert_eq!(l.clipping_path().map(|c| c.id), Some(NodeId(31)));
    }
}
