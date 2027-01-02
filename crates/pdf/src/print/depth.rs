//! Drawing-depth checks for temporary separation art. Each layer or definition root has a
//! summary of its own depth and its deepest references. Reverse edges keep a change local to
//! the art that actually draws it, including text that uses it as an inline graphic.

use std::cell::{Ref, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::{Arc, Weak};

use vectorcraft_color::Paint;
use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeKind, TextObject};
use vectorcraft_effects::WrittenLayers;

use super::DefinitionRoot;

const INLINE_LEVELS: usize = crate::export::MAX_INLINE_DEPTH as usize + 1;
const TOO_DEEP: usize = MAX_DRAWN_DEPTH + 1;

#[cfg(test)]
thread_local! {
    pub(super) static SUMMARY_NODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static SUMMARIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static SOURCE_COUNTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

// Height for each number of inline expansions still available on a draw path.
type Heights = [usize; INLINE_LEVELS];

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum ReferenceKind {
    Art,
    Inline,
    // The instance's effective art was measured in its user's summary.
    Overridden,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct Reference {
    target: usize,
    kind: ReferenceKind,
}

impl Reference {
    fn height(self, height: Heights, at: usize, remaining: usize) -> usize {
        if self.kind == ReferenceKind::Overridden || (self.kind == ReferenceKind::Inline && remaining == 0) {
            return 0;
        }
        (at + height[remaining - usize::from(self.kind == ReferenceKind::Inline)]).min(TOO_DEEP)
    }
}

#[derive(Default, PartialEq, Eq)]
struct Summary {
    own: usize,
    uses: HashMap<Reference, usize>,
    slots: HashMap<String, usize>,
}

impl Summary {
    fn add(&mut self, reference: Option<Reference>, at: usize) {
        let deepest = match reference {
            Some(r) => self.uses.entry(r).or_default(),
            None => &mut self.own,
        };
        *deepest = (*deepest).max(at);
    }
}

#[derive(Clone, Copy)]
enum ArtRoot {
    Layer(usize),
    Definition(DefinitionRoot),
}

impl ArtRoot {
    fn art(self, doc: &Document) -> (&Arc<Node>, bool) {
        match self {
            Self::Layer(i) => (&doc.layers[i], false),
            Self::Definition(root) => (root.art(doc), true),
        }
    }
}

#[derive(Default)]
struct Art {
    summary: Summary,
    users: HashSet<(usize, ReferenceKind)>,
    height: Heights,
    printed_root: bool,
    root: Option<ArtRoot>,
}

struct OverriddenArt {
    left: u64,
    watch: Option<usize>,
    watched_parent: bool,
    watched_depths: Summary,
}

impl OverriddenArt {
    fn place(&mut self, doc: &Document, art: &Node, instance: &Node, source: u64) -> Option<Node> {
        let NodeKind::SymbolInstance { symbol, xf } = &instance.kind else { return None };
        self.left = self.left.checked_sub(source)?;
        let art = vectorcraft_doc::symbol_overrides::instance_art(art, instance);
        doc.place_symbol_art_reserving(symbol, &art, *xf, |most| {
            let Some(left) = self.left.checked_sub(most.saturating_sub(source)) else { return false };
            self.left = left;
            true
        })
    }

    fn record(&mut self, visit: &mut impl FnMut(Option<Reference>, usize), reference: Option<Reference>, at: usize) {
        visit(reference, at);
        if self.watched_parent {
            self.watched_depths.add(reference, at);
        }
    }
}

enum StructuralHeight {
    Exact(usize),
    AtLeast(usize),
}

#[derive(Default)]
pub(super) struct PlacementDepth {
    art: Vec<Art>,
    layers: Vec<usize>,
    symbol_art: Vec<usize>,
    pattern_art: Vec<Vec<usize>>,
    symbols: HashMap<String, usize>,
    patterns: HashMap<String, usize>,
    structural_symbols: HashMap<usize, StructuralHeight>,
    source_counts: RefCell<HashMap<String, (Weak<Node>, usize)>>,
    /// The art of each symbol before placement changes it.
    sources: HashMap<String, Arc<Node>>,
    drawn_definitions: RefCell<Option<Vec<DefinitionRoot>>>,
    definition_revision: usize,
    starts_over_depth: bool,
}

impl PlacementDepth {
    /// A staged replacement can change the art under the same name. A weak pointer tracks
    /// the exact source without keeping the old tree alive or surviving an in-place Arc edit.
    pub(super) fn source_count(&self, symbol: &str, art: &Arc<Node>) -> usize {
        let mut counts = self.source_counts.borrow_mut();
        if let Some((previous, count)) = counts.get(symbol)
            && std::ptr::eq(previous.as_ptr(), Arc::as_ptr(art))
        {
            return *count;
        }
        #[cfg(test)]
        SOURCE_COUNTS.with(|count| count.set(count.get() + 1));
        let count = art.count_with_masks();
        counts.insert(symbol.to_owned(), (Arc::downgrade(art), count));
        count
    }

    /// The art of `symbol` for its instance `n`: `placed`, its definition with the placements made so
    /// far, or its own art when `n` repaints it. A stain on `n` also colors the stains of the instances
    /// in that art, which `placed` can have mixed into theirs already.
    pub(super) fn source_for<'a>(&'a self, symbol: &str, placed: &'a Arc<Node>, n: &Node) -> &'a Arc<Node> {
        self.sources.get(symbol).filter(|_| vectorcraft_doc::symbol_overrides::repaints(n)).unwrap_or(placed)
    }

    pub(super) fn of(doc: &Document) -> Self {
        let mut out = Self::default();
        for (i, symbol) in doc.symbols.iter().enumerate() {
            out.sources.entry(symbol.name.clone()).or_insert_with(|| symbol.art.clone());
            let id = out.add_art();
            out.symbols.entry(symbol.name.clone()).or_insert(id);
            out.symbol_art.push(id);
            out.art[id].root = Some(ArtRoot::Definition(DefinitionRoot::InlineSymbol(i)));
        }
        for pattern in &doc.patterns {
            let id = out.add_art();
            out.patterns.entry(pattern.name.clone()).or_insert(id);
            // A pattern draws its roots at the same level, so each contributes with no offset.
            let mut summary = Summary::default();
            let roots: Vec<_> = pattern.art.iter().map(|_| out.add_art()).collect();
            for &root in &roots {
                summary.uses.insert(Reference { target: root, kind: ReferenceKind::Art }, 0);
            }
            out.set_summary(id, summary);
            out.pattern_art.push(roots);
        }
        for (i, symbol) in doc.symbols.iter().enumerate() {
            out.set_summary(out.symbol_art[i], out.summarize(doc, &symbol.art, 1, true));
        }
        for (i, pattern) in doc.patterns.iter().enumerate() {
            for (j, root) in pattern.art.iter().enumerate() {
                out.art[out.pattern_art[i][j]].root = Some(ArtRoot::Definition(DefinitionRoot::Pattern(i, j)));
                out.set_summary(out.pattern_art[i][j], out.summarize(doc, root, 1, true));
            }
        }
        for (i, layer) in doc.layers.iter().enumerate() {
            let id = out.add_art();
            out.layers.push(id);
            out.art[id].printed_root = true;
            out.art[id].root = Some(ArtRoot::Layer(i));
            out.set_summary(id, out.summarize(doc, layer, 1, false));
        }
        out.settle_heights();
        out.starts_over_depth = out.layers.iter().any(|&id| out.art[id].height[INLINE_LEVELS - 1] > MAX_DRAWN_DEPTH);
        out
    }

    fn settle_heights(&mut self) {
        // Saturation bounds propagation even for malformed recursive definitions.
        let mut queue = VecDeque::new();
        for (i, art) in self.art.iter_mut().enumerate() {
            art.height = [art.summary.own; INLINE_LEVELS];
            if art.summary.own > 0 {
                queue.push_back((i, [0; INLINE_LEVELS]));
            }
        }
        self.propagate(queue, None);
    }

    /// Definitions drawn from the printed layers, in document order with patterns first.
    pub(super) fn definition_roots(&self) -> Ref<'_, [DefinitionRoot]> {
        if self.drawn_definitions.borrow().is_none() {
            self.drawn_definitions.replace(Some(self.reachable_definitions()));
        }
        Ref::map(self.drawn_definitions.borrow(), |roots| roots.as_deref().unwrap_or_default())
    }

    pub(super) fn definition_revision(&self) -> usize {
        self.definition_revision
    }

    fn invalidate_definitions(&mut self) {
        *self.drawn_definitions.get_mut() = None;
        self.definition_revision += 1;
    }

    fn reachable_definitions(&self) -> Vec<DefinitionRoot> {
        let mut reached = vec![None; self.art.len()];
        let mut inline = vec![false; self.art.len()];
        let mut pending: Vec<_> = self.layers.iter().map(|&id| (id, INLINE_LEVELS - 1)).collect();
        while let Some((id, remaining)) = pending.pop() {
            if reached[id].is_some_and(|previous| previous >= remaining) {
                continue;
            }
            reached[id] = Some(remaining);
            for reference in self.art[id].summary.uses.keys() {
                match reference.kind {
                    ReferenceKind::Art => pending.push((reference.target, remaining)),
                    ReferenceKind::Inline if remaining > 0 => {
                        inline[reference.target] = true;
                        pending.push((reference.target, remaining - 1));
                    }
                    // The effective art of an overridden instance already contributes its own edges.
                    ReferenceKind::Inline | ReferenceKind::Overridden => {}
                }
            }
        }
        let mut roots: Vec<_> = self
            .art
            .iter()
            .enumerate()
            .filter_map(|(id, art)| match art.root {
                Some(ArtRoot::Definition(root @ DefinitionRoot::Pattern(..))) if reached[id].is_some() => Some(root),
                Some(ArtRoot::Definition(root @ DefinitionRoot::InlineSymbol(_))) if inline[id] => Some(root),
                _ => None,
            })
            .collect();
        roots.sort_unstable();
        roots
    }

    fn add_art(&mut self) -> usize {
        let id = self.art.len();
        self.art.push(Art::default());
        id
    }

    fn summarize(&self, doc: &Document, root: &Node, level: usize, force: bool) -> Summary {
        self.summarize_watching(doc, root, level, force, None).0
    }

    fn summarize_watching(&self, doc: &Document, root: &Node, level: usize, force: bool, watch: Option<usize>) -> (Summary, Summary) {
        let mut out = Summary::default();
        let mut slots = HashMap::new();
        let watched = self.each_depth(doc, root, level, force, |reference, at| out.add(reference, at), (&mut slots, watch));
        out.slots = slots;
        (out, watched)
    }

    fn each_depth(
        &self,
        doc: &Document,
        root: &Node,
        level: usize,
        force: bool,
        mut visit: impl FnMut(Option<Reference>, usize),
        (slots, watch): (&mut HashMap<String, usize>, Option<usize>),
    ) -> Summary {
        #[cfg(test)]
        SUMMARIES.with(|count| count.set(count.get() + 1));
        let mut overridden =
            OverriddenArt { left: vectorcraft_doc::MAX_SYMBOL_NODES, watch, watched_parent: false, watched_depths: Summary::default() };
        self.measure_art(doc, root, (level, force), &mut visit, slots, &mut overridden);
        overridden.watched_depths
    }

    fn measure_art(
        &self,
        doc: &Document,
        root: &Node,
        (level, force): (usize, bool),
        visit: &mut impl FnMut(Option<Reference>, usize),
        slots: &mut HashMap<String, usize>,
        overridden: &mut OverriddenArt,
    ) {
        for (node, at) in drawn_nodes(doc, root, (level, force), PRINTED) {
            self.node_depth(doc, node, at.min(TOO_DEEP), visit, slots, overridden);
        }
    }

    fn node_depth(
        &self,
        doc: &Document,
        node: &Node,
        at: usize,
        visit: &mut impl FnMut(Option<Reference>, usize),
        slots: &mut HashMap<String, usize>,
        overridden: &mut OverriddenArt,
    ) {
        #[cfg(test)]
        SUMMARY_NODES.with(|count| count.set(count.get() + 1));
        overridden.record(visit, None, at);
        if let NodeKind::SymbolInstance { symbol, xf } = &node.kind
            && let Some(&target) = self.symbols.get(symbol)
        {
            let extra = node.extras();
            // Even unchanged paints can be placed inside cell clipping groups.
            if extra.symbol_overrides.is_empty()
                && extra.repeater_color.is_none()
                && vectorcraft_doc::symbol_overrides::stain(node).is_none()
                && (doc.symbol_nine_slice(symbol).is_none() || doc.symbol_slice_map(symbol, *xf).is_none())
            {
                overridden.record(visit, Some(Reference { target, kind: ReferenceKind::Art }), at);
            } else if let Some(root) = self.art[target].root {
                overridden.record(visit, Some(Reference { target, kind: ReferenceKind::Overridden }), at);
                let watched = overridden.watched_parent || overridden.watch == Some(target);
                // Finish and release this copy before any sibling is placed. The absolute
                // drawing limit bounds the number of copies on the active path.
                let source = root.art(doc).0;
                if at < MAX_DRAWN_DEPTH
                    && let Some(art) = overridden.place(doc, source, node, self.source_count(symbol, source) as u64)
                {
                    let parent = std::mem::replace(&mut overridden.watched_parent, watched);
                    self.measure_art(doc, &art, (at + 1, true), visit, slots, overridden);
                    overridden.watched_parent = parent;
                } else {
                    visit(None, TOO_DEEP);
                    if watched {
                        overridden.watched_depths.add(None, TOO_DEEP);
                    }
                }
            }
        }
        if let NodeKind::Text(text) = &node.kind {
            for art in text.runs.iter().filter_map(|run| run.inline.as_ref()) {
                *slots.entry(art.symbol.clone()).or_default() += 1;
            }
            for symbol in drawn_inline_symbols(doc, text) {
                if let Some(&target) = self.symbols.get(symbol) {
                    overridden.record(visit, Some(Reference { target, kind: ReferenceKind::Inline }), at);
                }
            }
        }
        for paint in drawn_paints(doc, node) {
            if let Paint::Pattern { pattern, .. } = paint
                && let Some(&target) = self.patterns.get(pattern)
            {
                overridden.record(visit, Some(Reference { target, kind: ReferenceKind::Art }), at);
            }
        }
    }

    fn height(&self, summary: &Summary, remaining: usize) -> usize {
        summary
            .uses
            .iter()
            .fold(summary.own, |height, (&reference, &depth)| height.max(reference.height(self.art[reference.target].height, depth, remaining)))
    }

    pub(super) fn deepest(&self, doc: &Document, root: &Node, level: usize) -> usize {
        self.height(&self.summarize(doc, root, level, false), INLINE_LEVELS - 1)
    }

    fn set_summary(&mut self, id: usize, summary: Summary) -> Summary {
        let old = std::mem::replace(&mut self.art[id].summary, summary);
        let uses = &self.art[id].summary.uses;
        if uses.len() != old.uses.len() || old.uses.keys().any(|r| !uses.contains_key(r)) {
            self.invalidate_definitions();
        }
        for reference in old.uses.keys() {
            self.art[reference.target].users.remove(&(id, reference.kind));
        }
        // Copy these cheap keys since a definition may refer to itself.
        let references: Vec<_> = self.art[id].summary.uses.keys().copied().collect();
        for reference in references {
            self.art[reference.target].users.insert((id, reference.kind));
        }
        old
    }

    /// Propagate changed maxima to users. An increase or a decrease that did not supply the
    /// maximum needs only the changed edge. Recompute a user's maximum when its old maximum fell.
    fn propagate(&mut self, mut queue: VecDeque<(usize, Heights)>, mut rollback: Option<&mut HashMap<usize, Heights>>) {
        while let Some((id, old)) = queue.pop_front() {
            let height = self.art[id].height;
            let users: Vec<_> = self.art[id].users.iter().copied().collect();
            for (user, kind) in users {
                if kind == ReferenceKind::Overridden {
                    continue;
                }
                let reference = Reference { target: id, kind };
                let summary = &self.art[user].summary;
                let Some(&at) = summary.uses.get(&reference) else { continue };
                let before = self.art[user].height;
                let after = std::array::from_fn(|i| {
                    let from = reference.height(old, at, i);
                    let to = reference.height(height, at, i);
                    if to < from && from >= before[i] { self.height(summary, i) } else { before[i].max(to) }
                });
                if before == after {
                    continue;
                }
                if let Some(rollback) = &mut rollback {
                    rollback.entry(user).or_insert(before);
                }
                self.art[user].height = after;
                queue.push_back((user, before));
            }
        }
    }

    pub(super) fn replace_layer(&mut self, doc: &Document, i: usize, art: &Node) {
        let id = self.layers[i];
        let summary = self.summarize(doc, art, 1, false);
        self.art[id].height = std::array::from_fn(|i| self.height(&summary, i));
        self.set_summary(id, summary);
    }

    fn definition_id(&self, root: DefinitionRoot) -> usize {
        match root {
            DefinitionRoot::Pattern(pattern, i) => self.pattern_art[pattern][i],
            DefinitionRoot::InlineSymbol(symbol) => self.symbol_art[symbol],
        }
    }

    /// A layer can already be over depth because of a live arrangement. Check the proposed
    /// branch's contribution even if the layer's saturated maximum would stay the same.
    fn fits_users(&self, id: usize, heights: Heights) -> bool {
        if !self.starts_over_depth {
            return true;
        }
        let mut reached = HashMap::from([(id, heights)]);
        let mut pending = VecDeque::from([id]);
        while let Some(id) = pending.pop_front() {
            let height = reached[&id];
            if self.art[id].printed_root && height[INLINE_LEVELS - 1] > MAX_DRAWN_DEPTH {
                return false;
            }
            for &(user, kind) in &self.art[id].users {
                if kind == ReferenceKind::Overridden {
                    continue;
                }
                let reference = Reference { target: id, kind };
                let at = self.art[user].summary.uses[&reference];
                let old = reached.entry(user).or_insert([0; INLINE_LEVELS]);
                let next = std::array::from_fn(|i| {
                    let remaining = i.saturating_sub(usize::from(kind == ReferenceKind::Inline));
                    if height[remaining] == 0 { old[i] } else { old[i].max(reference.height(height, at, i)) }
                });
                if *old != next {
                    *old = next;
                    pending.push_back(user);
                }
            }
        }
        true
    }

    /// A lower bound from groups and unsliced symbol instances. Appearance overrides can
    /// change paint references and placement can change live layouts, so neither contributes
    /// here. Memoize the structural contribution when many copies use the same definition.
    fn structural_depth(&self, doc: &Document, node: &Node, force: bool, left: usize, symbols: &mut HashMap<usize, StructuralHeight>) -> usize {
        if left == 0 || !super::shown_for_placement(node, force) {
            return 0;
        }
        #[cfg(test)]
        SUMMARY_NODES.with(|count| count.set(count.get() + 1));
        match &node.kind {
            NodeKind::Group { children, .. } => {
                1 + children.iter().map(|child| self.structural_depth(doc, child, false, left - 1, symbols)).max().unwrap_or(0)
            }
            NodeKind::SymbolInstance { symbol, .. } => {
                let Some(&id) = self.symbols.get(symbol) else { return 1 };
                match symbols.get(&id) {
                    Some(StructuralHeight::Exact(height)) => return (*height).min(left),
                    Some(StructuralHeight::AtLeast(height)) if *height >= left => return left,
                    _ => {}
                }
                let height = if doc.symbol_nine_slice(symbol).is_none()
                    && let Some(root) = self.art[id].root
                {
                    1 + self.structural_depth(doc, root.art(doc).0, true, left - 1, symbols)
                } else {
                    1
                };
                let measured = if height < left { StructuralHeight::Exact(height) } else { StructuralHeight::AtLeast(left) };
                symbols.insert(id, measured);
                height
            }
            _ => 1,
        }
    }

    fn fits_structural_depth<'a>(
        &mut self,
        doc: &Document,
        id: usize,
        branches: impl IntoIterator<Item = &'a Node>,
        level: usize,
        force: bool,
    ) -> bool {
        if !self.starts_over_depth {
            return true;
        }
        let mut symbols = std::mem::take(&mut self.structural_symbols);
        let height = branches.into_iter().map(|node| self.structural_depth(doc, node, force, TOO_DEEP, &mut symbols)).max().unwrap_or(0);
        self.structural_symbols = symbols;
        height == 0 || self.fits_users(id, [(level - 1 + height).min(TOO_DEEP); INLINE_LEVELS])
    }

    /// Try new outgoing edges and restore them and all changed heights on refusal.
    pub(super) fn replace_definition(&mut self, doc: &Document, root: DefinitionRoot, art: &Node) -> bool {
        let id = self.definition_id(root);
        if let Some(result) = self.refresh_symbol_users(doc, root, art, &[], 1) {
            return result;
        }
        if !self.fits_structural_depth(doc, id, [art], 1, true) {
            return false;
        }
        let summary = self.summarize(doc, art, 1, true);
        let height = std::array::from_fn(|i| self.height(&summary, i));
        if !self.fits_users(id, height) {
            return false;
        }
        let old_summary = self.set_summary(id, summary);
        if self.try_height(id, height) {
            if matches!(root, DefinitionRoot::InlineSymbol(_)) {
                self.structural_symbols.clear();
            }
            return true;
        }
        self.set_summary(id, old_summary);
        false
    }

    pub(super) fn has_symbol_layout_users(&self, root: DefinitionRoot) -> bool {
        let DefinitionRoot::InlineSymbol(_) = root else { return false };
        let replaced = self.definition_id(root);
        self.art[replaced].users.iter().any(|&(_, kind)| kind == ReferenceKind::Overridden)
            || self.art.iter().any(|entry| !entry.summary.slots.is_empty())
    }

    /// Stage the new symbol before measuring placed overrides and text layout. The symbol's
    /// bounds may also change which inline graphics draw, including formerly overset slots.
    pub(super) fn refresh_symbol_users(
        &mut self,
        doc: &Document,
        root: DefinitionRoot,
        art: &Node,
        replacements: &[(usize, Arc<Node>)],
        level: usize,
    ) -> Option<bool> {
        let DefinitionRoot::InlineSymbol(_) = root else { return None };
        let replaced = self.definition_id(root);
        let overridden = Reference { target: replaced, kind: ReferenceKind::Overridden };
        let has_overrides = self.art[replaced].users.iter().any(|&(_, kind)| kind == ReferenceKind::Overridden);
        let names: HashSet<_> = self.art.iter().flat_map(|art| art.summary.slots.keys()).cloned().collect();
        if names.is_empty() && !has_overrides {
            return None;
        }
        let mut staged = doc.clone();
        *root.art_mut(&mut staged) = Arc::new(art.clone());
        let names: Vec<_> = names.into_iter().collect();
        let changed: HashSet<_> = if names.is_empty() {
            HashSet::new()
        } else {
            let before = doc.inline_art_bounds_for(names.iter().map(String::as_str));
            let after = staged.inline_art_bounds_for(names.iter().map(String::as_str));
            names.into_iter().zip(before.into_iter().zip(after)).filter_map(|(name, (a, b))| (a != b).then_some(name)).collect()
        };
        if changed.is_empty() && !has_overrides {
            return None;
        }

        let affected = |entry: &Art| entry.summary.uses.contains_key(&overridden) || entry.summary.slots.keys().any(|name| changed.contains(name));
        let mut updates = Vec::new();
        let mut overridden_checks = Vec::new();
        for (id, entry) in self.art.iter().enumerate() {
            if id != replaced
                && affected(entry)
                && let Some(root) = entry.root
            {
                let (art, force) = root.art(&staged);
                // Check the changed instance on its own when unrelated artwork already
                // saturates this layer's depth.
                let watch = (self.starts_over_depth && entry.summary.uses.contains_key(&overridden)).then_some(replaced);
                let (refreshed, contribution) = self.summarize_watching(&staged, art, 1, force, watch);
                if watch.is_some() {
                    overridden_checks.push((id, contribution));
                }
                if refreshed != entry.summary {
                    updates.push((id, refreshed));
                }
            }
        }
        let replacing_children = !replacements.is_empty();
        // A bound can change without changing the printed references. Keep the
        // incremental sibling path when the changed children have no text to reflow.
        if updates.is_empty()
            && overridden_checks.is_empty()
            && !affected(&self.art[replaced])
            && replacing_children
            && replacements.iter().all(|(_, child)| {
                !drawn_nodes(&staged, child, (level, false), PRINTED)
                    .any(|(node, _)| matches!(&node.kind, NodeKind::Text(text) if text.runs.iter().any(|r| r.inline.is_some())))
            })
        {
            return None;
        }
        updates.push((replaced, self.summarize(&staged, art, 1, true)));
        let mut proposed = Summary::default();
        if self.starts_over_depth && replacing_children {
            let mut slots = HashMap::new();
            for (_, child) in replacements {
                self.each_depth(&staged, child, level, false, |reference, at| proposed.add(reference, at), (&mut slots, None));
            }
        }
        let accepted = self.try_layout_updates(replaced, replacing_children.then_some(proposed), updates, overridden_checks);
        if accepted {
            self.structural_symbols.clear();
        }
        Some(accepted)
    }

    fn try_layout_updates(
        &mut self,
        replaced: usize,
        proposed: Option<Summary>,
        updates: Vec<(usize, Summary)>,
        overridden_checks: Vec<(usize, Summary)>,
    ) -> bool {
        let heights: Vec<_> = self.art.iter().map(|art| art.height).collect();
        let old: Vec<_> = updates.into_iter().map(|(id, summary)| (id, self.set_summary(id, summary))).collect();
        self.settle_heights();
        // Check newly drawing paths even on a layer that was already saturated.
        let proposed_height = proposed.map_or(self.art[replaced].height, |summary| std::array::from_fn(|i| self.height(&summary, i)));
        let fits = self.fits_users(replaced, proposed_height)
            && overridden_checks.iter().all(|(id, summary)| self.fits_users(*id, std::array::from_fn(|i| self.height(summary, i))))
            && self.layers.iter().all(|&id| self.art[id].height[INLINE_LEVELS - 1] <= MAX_DRAWN_DEPTH || self.art[id].height == heights[id])
            && old.iter().all(|(id, before)| {
                let summary = &self.art[*id].summary;
                (*id == replaced || before.own >= summary.own || self.fits_users(*id, [summary.own; INLINE_LEVELS]))
                    && summary.uses.iter().all(|(&reference, &at)| {
                        before.uses.get(&reference).is_some_and(|&old_at| old_at >= at)
                            || self.fits_users(*id, std::array::from_fn(|i| reference.height(self.art[reference.target].height, at, i)))
                    })
            });
        if !fits {
            for (id, summary) in old {
                self.set_summary(id, summary);
            }
            for (art, height) in self.art.iter_mut().zip(heights) {
                art.height = height;
            }
        }
        fits
    }

    /// Check the settled depths from printing layers. An unused symbol or tile imposes
    /// no limit on a definition it references.
    fn try_height(&mut self, id: usize, height: Heights) -> bool {
        let old = std::mem::replace(&mut self.art[id].height, height);
        if height == old {
            return true;
        }
        let mut rollback = HashMap::from([(id, old)]);
        self.propagate(VecDeque::from([(id, old)]), Some(&mut rollback));
        if rollback.keys().all(|&id| !self.art[id].printed_root || self.art[id].height[INLINE_LEVELS - 1] <= MAX_DRAWN_DEPTH) {
            return true;
        }
        for (id, height) in rollback {
            self.art[id].height = height;
        }
        false
    }

    pub(super) fn definition_counts(&self, doc: &Document, root: &Node) -> DepthCounts {
        let mut counts = DepthCounts::default();
        self.each_depth(
            doc,
            root,
            1,
            true,
            |reference, at| *counts.depths.entry(reference).or_default().entry(at).or_default() += 1,
            (&mut counts.slots, None),
        );
        counts
    }

    /// Update only the depths contributed by the siblings being replaced. Their parent and other
    /// children still contribute to the definition's own depth and outgoing references.
    pub(super) fn replace_children(
        &mut self,
        doc: &Document,
        root: DefinitionRoot,
        counts: &mut DepthCounts,
        children: &[Arc<Node>],
        replacements: &[(usize, Arc<Node>)],
        level: usize,
    ) -> bool {
        let id = self.definition_id(root);
        if !self.fits_structural_depth(doc, id, replacements.iter().map(|(_, node)| node.as_ref()), level, false) {
            return false;
        }
        let mut deltas = HashMap::new();
        let mut previous_slots = HashMap::new();
        let mut next_slots = HashMap::new();
        let mut proposed = self.starts_over_depth.then(Summary::default);
        for (slot, new) in replacements {
            self.each_depth(
                doc,
                &children[*slot],
                level,
                false,
                |reference, at| *deltas.entry((reference, at)).or_insert(0) -= 1,
                (&mut previous_slots, None),
            );
            self.each_depth(
                doc,
                new,
                level,
                false,
                |reference, at| {
                    *deltas.entry((reference, at)).or_insert(0) += 1;
                    if let Some(summary) = &mut proposed {
                        summary.add(reference, at);
                    }
                },
                (&mut next_slots, None),
            );
        }
        if let Some(summary) = proposed
            && !self.fits_users(id, std::array::from_fn(|i| self.height(&summary, i)))
        {
            return false;
        }
        let mut maxima = HashMap::new();
        for (&(reference, at), &delta) in &deltas {
            if delta != 0 {
                maxima.entry(reference).or_insert_with(|| counts.max(reference));
                counts.adjust(reference, at, delta);
            }
        }

        let mut changes = Vec::new();
        for (reference, before) in maxima {
            let after = counts.max(reference);
            if before != after {
                self.set_depth(id, reference, after);
                changes.push((reference, before, after));
            }
        }
        // Increases need only the changed edge. If a maximum fell, look for the next
        // deepest path in the definition's updated summary.
        let height = std::array::from_fn(|remaining| {
            let old = self.art[id].height[remaining];
            let contribution = |reference: Option<Reference>, at| match reference {
                Some(r) if at != 0 => r.height(self.art[r.target].height, at, remaining),
                _ => at,
            };
            let mut height = old;
            for &(reference, before, after) in &changes {
                let from = contribution(reference, before);
                let to = contribution(reference, after);
                if from >= old && to < from {
                    return self.height(&self.art[id].summary, remaining);
                }
                height = height.max(to);
            }
            height
        });
        if self.try_height(id, height) {
            if matches!(root, DefinitionRoot::InlineSymbol(_)) {
                self.structural_symbols.clear();
            }
            counts.update_slots(previous_slots, next_slots);
            self.art[id].summary.slots.clone_from(&counts.slots);
            return true;
        }
        for (reference, before, _) in changes {
            self.set_depth(id, reference, before);
        }
        for ((reference, at), delta) in deltas {
            if delta != 0 {
                counts.adjust(reference, at, -delta);
            }
        }
        false
    }

    fn set_depth(&mut self, id: usize, reference: Option<Reference>, at: usize) {
        if let Some(r) = reference {
            if at == 0 {
                if self.art[id].summary.uses.remove(&r).is_some() {
                    self.invalidate_definitions();
                }
                self.art[r.target].users.remove(&(id, r.kind));
            } else {
                if self.art[id].summary.uses.insert(r, at).is_none() {
                    self.invalidate_definitions();
                }
                self.art[r.target].users.insert((id, r.kind));
            }
        } else {
            self.art[id].summary.own = at;
        }
    }
}

/// Keep multiplicities so a rejected or accepted branch can be removed without visiting its
/// unchanged siblings, including when several of them reference the same definition.
#[derive(Default)]
pub(super) struct DepthCounts {
    depths: HashMap<Option<Reference>, BTreeMap<usize, usize>>,
    slots: HashMap<String, usize>,
}

impl DepthCounts {
    fn update_slots(&mut self, previous: HashMap<String, usize>, next: HashMap<String, usize>) {
        for (name, old) in previous {
            if let Some(count) = self.slots.get_mut(&name) {
                *count = count.saturating_sub(old);
                if *count == 0 {
                    self.slots.remove(&name);
                }
            }
        }
        for (name, next) in next {
            *self.slots.entry(name).or_default() += next;
        }
    }

    fn max(&self, reference: Option<Reference>) -> usize {
        self.depths.get(&reference).and_then(|depths| depths.last_key_value()).map_or(0, |(&at, _)| at)
    }

    fn adjust(&mut self, reference: Option<Reference>, at: usize, delta: isize) {
        let depths = self.depths.entry(reference).or_default();
        let count = depths.entry(at).or_default();
        *count = count.saturating_add_signed(delta);
        if *count == 0 {
            depths.remove(&at);
        }
        if depths.is_empty() {
            self.depths.remove(&reference);
        }
    }
}

/// Paints the writer reads from shapes, characters, and type paths.
fn drawn_paints<'a>(doc: &Document, node: &'a Node) -> impl Iterator<Item = &'a Paint> + use<'a> {
    let items = match &node.kind {
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } | NodeKind::Text(_) => node.appearance.items.as_slice(),
        _ => &[],
    };
    let (runs, drawn_runs, type_path) = match &node.kind {
        NodeKind::Text(text) => {
            let path = if node.extras().perspective.is_none() { text.type_path_appearance() } else { None };
            let has_pattern = text
                .runs
                .iter()
                .any(|r| matches!(r.style.fill, Paint::Pattern { .. }) || (r.style.has_stroke() && matches!(r.style.stroke, Paint::Pattern { .. })));
            let drawn = has_pattern.then(|| {
                let (resolved, layout) = crate::export::text_layout(doc, text);
                let mut drawn = vec![false; text.runs.len()];
                for glyph in layout.glyphs.iter().chain(&layout.ruby).filter(|glyph| !glyph.outline.is_empty()) {
                    if let Some(visible) = drawn.get_mut(glyph.run) {
                        *visible = true;
                    }
                }
                for (run, _) in vectorcraft_text::decorations(&layout, vectorcraft_text::FontDb::global(), &resolved) {
                    if let Some(visible) = drawn.get_mut(run) {
                        *visible = true;
                    }
                }
                drawn
            });
            (text.runs.as_slice(), drawn, path.map_or(&[][..], |a| a.items.as_slice()))
        }
        _ => (&[][..], None, &[][..]),
    };
    items
        .iter()
        .chain(type_path)
        .filter_map(|item| match item {
            AppearanceItem::Fill(fill) if fill.visible => Some(&fill.paint),
            AppearanceItem::Stroke(stroke) if stroke.visible && stroke.width > 0.0 => Some(&stroke.paint),
            _ => None,
        })
        .chain(
            runs.iter()
                .enumerate()
                .filter(move |(i, _)| drawn_runs.as_ref().is_some_and(|drawn| drawn[*i]))
                .flat_map(|(_, run)| [Some(&run.style.fill), run.style.has_stroke().then_some(&run.style.stroke)].into_iter().flatten()),
        )
}

/// Inline symbols that survive layout, including the area frame's overset cutoff.
pub(super) fn drawn_inline_symbols<'a>(doc: &Document, text: &'a TextObject) -> impl Iterator<Item = &'a str> + use<'a> {
    let layout = text.runs.iter().any(|run| run.inline.is_some()).then(|| crate::export::text_layout(doc, text).1);
    let runs: Vec<usize> = layout.iter().flat_map(|layout| &layout.inlines).map(|graphic| graphic.run).collect();
    runs.into_iter().filter_map(|run| text.runs.get(run)?.inline.as_ref().map(|art| art.symbol.as_str()))
}

/// What a print job writes of a document without the layers that it leaves out.
pub(super) const PRINTED: WrittenLayers = WrittenLayers { hidden: false, non_printing: true, hidden_objects: false, masks: true, tiles: true };

/// Art that can contribute to drawing depth. The PDF writer forces the root of placed symbols,
/// pattern tiles and enabled soft masks. Blend steps can show hidden keys and their interpolated members.
/// The art of soft masks, hidden layers and layers that do not print is left out unless `written`
/// includes it.
pub(super) fn drawn_nodes<'a>(
    doc: &'a Document,
    root: &'a Node,
    (level, force): (usize, bool),
    written: WrittenLayers,
) -> impl Iterator<Item = (&'a Node, usize)> {
    let mut pending = vec![(root, level, force, false)];
    std::iter::from_fn(move || {
        while let Some((node, at, force, blend_step)) = pending.pop() {
            let (hidden_layer, left_out) = match node.kind {
                NodeKind::Layer { printable, .. } => (written.hidden, !(printable || written.non_printing)),
                _ => (false, false),
            };
            if left_out || !super::shown_for_placement(node, force || blend_step || hidden_layer) {
                continue;
            }
            let show_members = matches!(node.kind, NodeKind::Blend { .. }) || (blend_step && matches!(node.kind, NodeKind::Group { .. }));
            let (children, child_at) = match &node.kind {
                // Compound members and Repeater boundaries supply geometry without their paint.
                NodeKind::Compound { .. } => (&[][..], at + 1),
                // Each copy is a group. For a clipped Repeater the live node's draw level
                // already accounts for the outer clipping group.
                NodeKind::Repeat(repeat) if super::repeat_draws_copies(doc, repeat) => (repeat.repeated(), at + 2),
                NodeKind::Repeat(_) => (&[][..], at + 1),
                _ => (node.children().map(Vec::as_slice).unwrap_or_default(), at + 1),
            };
            let intertwine = matches!(node.kind, NodeKind::Intertwine { .. });
            pending.extend(children.iter().map(|child| {
                let raised = intertwine && child.visible && vectorcraft_doc::intertwine::tier_areas(child).next().is_some();
                (&**child, child_at + usize::from(raised), false, show_members)
            }));
            if let Some(mask) = node.extras().mask.as_deref().filter(|mask| written.masks && !mask.disabled) {
                pending.push((&mask.art, at + 1, true, false));
            }
            return Some((node, at));
        }
        None
    })
}

#[cfg(test)]
mod tests {
    use vectorcraft_doc::{CharStyle, InlineArt, PatternDef, Symbol, TextObject};

    use super::*;

    fn square(id: vectorcraft_doc::NodeId) -> Node {
        use craft_geom::{Rect, shapes};

        Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), vectorcraft_doc::Appearance::default_art())
    }

    #[test]
    fn overridden_symbol_copies_are_measured_before_placing_siblings() {
        use craft_geom::Affine;
        use vectorcraft_doc::symbol_overrides::SymbolOverride;

        let mut doc = Document::new(100.0, 100.0);
        let tile = Arc::new(square(doc.alloc_id()));
        doc.patterns.push(PatternDef::new("Tile", vec![tile]));
        let art = Arc::new(square(doc.alloc_id()));
        doc.symbols.push(Symbol { name: "Stamp".into(), dynamic: true, art });
        let mut children = Vec::new();
        for _ in 0..24 {
            let mut instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Stamp".into(), xf: Affine::IDENTITY });
            instance
                .extras_mut()
                .symbol_overrides
                .push(SymbolOverride { fill: Some(vectorcraft_doc::pattern::pattern_paint("Tile")), ..Default::default() });
            children.push(Arc::new(instance));
        }
        let root = Node::group(doc.alloc_id(), children);
        let index = PlacementDepth::of(&doc);
        let mut awaiting_copy = false;
        let mut copies = 0;
        index.each_depth(
            &doc,
            &root,
            1,
            true,
            |reference, _| {
                if let Some(reference) = reference {
                    if reference.kind == ReferenceKind::Overridden {
                        assert!(!awaiting_copy, "a sibling was encountered before measuring the placed paint");
                        awaiting_copy = true;
                    } else if reference.target == index.patterns["Tile"] {
                        assert!(awaiting_copy);
                        awaiting_copy = false;
                        copies += 1;
                    }
                }
            },
            (&mut HashMap::new(), None),
        );
        assert_eq!(copies, root.children().unwrap().len());
    }

    #[test]
    fn rejected_overrides_reuse_the_source_count() {
        use craft_geom::Affine;
        use vectorcraft_doc::color::Color;

        let mut doc = Document::new(100.0, 100.0);
        let members = (0..64).map(|_| Arc::new(square(doc.alloc_id()))).collect();
        let art = Arc::new(Node::group(doc.alloc_id(), members));
        doc.symbols.push(Symbol { name: "Stamp".into(), dynamic: true, art });
        let children = (0..24)
            .map(|_| {
                let mut instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Stamp".into(), xf: Affine::IDENTITY });
                instance.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));
                Arc::new(instance)
            })
            .collect();
        let root = Node::group(doc.alloc_id(), children);
        let index = PlacementDepth::of(&doc);
        let measure = |doc: &Document, left| {
            let mut overridden = OverriddenArt { left, watch: None, watched_parent: false, watched_depths: Summary::default() };
            let mut refused = 0;
            index.measure_art(
                doc,
                &root,
                (1, true),
                &mut |reference, at| refused += usize::from(reference.is_none() && at == TOO_DEEP),
                &mut HashMap::new(),
                &mut overridden,
            );
            refused
        };

        let source = doc.symbols[0].art.count_with_masks() as u64;
        let copies = root.children().unwrap().len();
        SOURCE_COUNTS.set(0);
        assert_eq!(measure(&doc, source), copies - 1, "one copy fits");
        assert_eq!(measure(&doc, source - 1), copies, "all copies exceed the remaining allowance");
        assert_eq!(SOURCE_COUNTS.get(), 1, "measure the same definition once even across passes");
        let mask = square(doc.alloc_id());
        Arc::make_mut(&mut doc.symbols[0].art).extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
        assert_eq!(measure(&doc, source), copies, "a changed definition needs a fresh count including its mask");
        assert_eq!(SOURCE_COUNTS.get(), 2);
    }

    #[test]
    fn saturated_structural_depth_reuses_shared_symbol_branches() {
        use craft_geom::Affine;

        let mut doc = Document::new(100.0, 100.0);
        let instance =
            |doc: &mut Document, name: &str| Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
        let mut art = square(doc.alloc_id());
        for _ in 0..MAX_DRAWN_DEPTH {
            art = Node::group(doc.alloc_id(), vec![Arc::new(art)]);
        }
        let branches = 12;
        for i in 0..branches {
            let name = format!("Branch {i}");
            doc.symbols.push(Symbol { name: name.clone(), dynamic: false, art: Arc::new(art) });
            let children = vec![Arc::new(instance(&mut doc, &name)), Arc::new(instance(&mut doc, &name))];
            art = Node::group(doc.alloc_id(), children);
        }
        let tile = Arc::new(square(doc.alloc_id()));
        doc.patterns.push(PatternDef::new("Tile", vec![tile]));
        let mut mark = square(doc.alloc_id());
        mark.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tile"));
        doc.insert(doc.default_layer(), usize::MAX, mark).unwrap();
        let unrelated = instance(&mut doc, "Branch 0");
        doc.insert(doc.default_layer(), usize::MAX, unrelated).unwrap();
        let mut index = PlacementDepth::of(&doc);
        assert!(index.starts_over_depth);
        SUMMARY_NODES.with(|count| count.set(0));
        assert!(!index.replace_definition(&doc, DefinitionRoot::Pattern(0, 0), &art));
        let visited = SUMMARY_NODES.with(std::cell::Cell::get);
        assert!(visited < MAX_DRAWN_DEPTH + 4 * branches, "{visited} visits for {branches} shared branches");

        let branch = instance(&mut doc, "Branch 0");
        let mut symbols = HashMap::new();
        assert_eq!(index.structural_depth(&doc, &branch, true, 2, &mut symbols), 2);
        assert_eq!(index.structural_depth(&doc, &branch, true, 4, &mut symbols), 4, "a larger remaining depth must refine the cached cutoff");
    }

    #[test]
    fn raised_intertwine_members_use_the_clipped_draw_depth() {
        for raised in [false, true] {
            let mut doc = Document::new(100.0, 100.0);
            let tile = Arc::new(square(doc.alloc_id()));
            doc.patterns.push(PatternDef::new("Tile", vec![Arc::clone(&tile)]));
            let mut member = square(doc.alloc_id());
            member.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tile"));
            if raised {
                member.extras_mut().intertwine = member.path_data().cloned().map(Box::new);
            }
            let mut art = Node::new(doc.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(member)] });
            for _ in 0..MAX_DRAWN_DEPTH - 5 {
                art = Node::group(doc.alloc_id(), vec![Arc::new(art)]);
            }
            doc.insert(doc.default_layer(), usize::MAX, art).unwrap();
            let replacement = Node::group(doc.alloc_id(), vec![tile]);
            let mut index = PlacementDepth::of(&doc);
            assert_eq!(index.replace_definition(&doc, DefinitionRoot::Pattern(0, 0), &replacement), !raised);
        }
    }

    #[test]
    fn pattern_depth_follows_the_effective_symbol_override() {
        use craft_geom::Affine;
        use vectorcraft_doc::symbol_overrides::SymbolOverride;

        for overridden in [false, true] {
            let mut doc = Document::new(100.0, 100.0);
            let tile = Arc::new(square(doc.alloc_id()));
            doc.patterns.push(PatternDef::new("Tile", vec![Arc::clone(&tile)]));
            let art = Arc::new(square(doc.alloc_id()));
            doc.symbols.push(Symbol { name: "Stamp".into(), dynamic: true, art });
            let mut instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Stamp".into(), xf: Affine::IDENTITY });
            if overridden {
                instance
                    .extras_mut()
                    .symbol_overrides
                    .push(SymbolOverride { fill: Some(vectorcraft_doc::pattern::pattern_paint("Tile")), ..Default::default() });
            }
            for _ in 0..MAX_DRAWN_DEPTH - 4 {
                instance = Node::group(doc.alloc_id(), vec![Arc::new(instance)]);
            }
            doc.insert(doc.default_layer(), usize::MAX, instance).unwrap();
            let replacement = Node::group(doc.alloc_id(), vec![tile]);
            let mut index = PlacementDepth::of(&doc);
            assert_eq!(index.replace_definition(&doc, DefinitionRoot::Pattern(0, 0), &replacement), !overridden);
        }
    }

    #[test]
    fn pattern_depth_includes_the_clipping_groups_of_unpainted_nine_slice_instances() {
        use craft_geom::Affine;
        use vectorcraft_doc::SymbolNineSlice;

        for scaled in [false, true] {
            let mut doc = Document::new(100.0, 100.0);
            let tile = Arc::new(square(doc.alloc_id()));
            doc.patterns.push(PatternDef::new("Tile", vec![Arc::clone(&tile)]));
            let mut art = square(doc.alloc_id());
            art.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tile"));
            doc.symbols.push(Symbol { name: "Panel".into(), art: Arc::new(art), dynamic: false });
            doc.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
            let xf = if scaled { Affine::scale(2.0) } else { Affine::IDENTITY };
            let mut instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf });
            // The original tile fits even after the cell wrapper and its clip group. One more
            // level still fits under the unsliced instance, but exceeds the scaled one's limit.
            for _ in 0..MAX_DRAWN_DEPTH - 6 {
                instance = Node::group(doc.alloc_id(), vec![Arc::new(instance)]);
            }
            doc.insert(doc.default_layer(), usize::MAX, instance).unwrap();
            let replacement = Node::group(doc.alloc_id(), vec![tile]);
            let mut index = PlacementDepth::of(&doc);
            assert_eq!(index.replace_definition(&doc, DefinitionRoot::Pattern(0, 0), &replacement), !scaled);
        }
    }

    #[test]
    fn symbol_replacement_rechecks_overridden_drawing_depth() {
        use craft_geom::{Affine, Point};
        use vectorcraft_doc::symbol_overrides::SymbolOverride;

        for (deep, saturated) in [(true, false), (true, true), (false, false), (false, true)] {
            let mut doc = Document::new(100.0, 100.0);
            let leaf = Arc::new(square(doc.alloc_id()));
            let symbol = Arc::new(Node::group(doc.alloc_id(), vec![leaf.clone()]));
            doc.symbols.push(Symbol { name: "Stamp".into(), dynamic: true, art: symbol.clone() });
            let mut text = TextObject::point(Point::ZERO, "\u{FFFC}", CharStyle::default());
            text.runs[0].inline = Some(InlineArt::new("Stamp"));
            let inline = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
            doc.insert(doc.default_layer(), usize::MAX, inline).unwrap();

            let mut instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Stamp".into(), xf: Affine::IDENTITY });
            instance.extras_mut().symbol_overrides.push(SymbolOverride {
                path: vec![0],
                fill: Some(Paint::solid(vectorcraft_color::Color::BLACK)),
                ..Default::default()
            });
            if deep {
                for _ in 0..MAX_DRAWN_DEPTH - 4 {
                    instance = Node::group(doc.alloc_id(), vec![Arc::new(instance)]);
                }
            }
            doc.insert(doc.default_layer(), usize::MAX, instance).unwrap();
            if saturated {
                // Model a printing layer already saturated by an independent branch.
                let mut unrelated = square(doc.alloc_id());
                for _ in 0..MAX_DRAWN_DEPTH {
                    unrelated = Node::group(doc.alloc_id(), vec![Arc::new(unrelated)]);
                }
                doc.insert(doc.default_layer(), usize::MAX, unrelated).unwrap();
            }

            let grown = Arc::new(Node::group(doc.alloc_id(), vec![leaf]));
            let candidate = Node::group(symbol.id, vec![grown.clone()]);
            let root = DefinitionRoot::InlineSymbol(0);
            let mut staged = doc.clone();
            staged.symbols[0].art = Arc::new(candidate.clone());
            assert_eq!(doc.inline_art_bounds_for(["Stamp"]), staged.inline_art_bounds_for(["Stamp"]), "the inline bounds stay the same");
            let mut index = PlacementDepth::of(&doc);
            assert_eq!(index.starts_over_depth, saturated);
            assert_eq!(index.replace_definition(&doc, root, &candidate), !deep, "whole replacement, saturated={saturated}");
            let mut index = PlacementDepth::of(&doc);
            assert_eq!(
                index.refresh_symbol_users(&doc, root, &candidate, &[(0, grown)], 2),
                Some(!deep),
                "branch replacement, saturated={saturated}"
            );
            if deep {
                assert!(index.replace_definition(&doc, root, &symbol), "a refusal restores the original summary and edges");
            }
        }
    }

    #[test]
    fn review_live_repeat_copy_group_counts_toward_pattern_depth() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, RepeatKind, RepeatSpec};

        for clipped in [None, Some(false), Some(true)] {
            let mut doc = Document::new(100.0, 100.0);
            let tile = Arc::new(square(doc.alloc_id()));
            doc.patterns.push(PatternDef::new("Tile", vec![tile.clone()]));
            let shape = |id| Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
            let mut source = shape(doc.alloc_id());
            source.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tile"));
            let source = vec![Arc::new(source)];
            let repeat = if let Some(clipped) = clipped {
                let mut repeat = RepeatSpec::repeater(source, Arc::new(shape(doc.alloc_id())));
                let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("expected a Repeater") };
                grid.clipped = clipped;
                repeat
            } else {
                RepeatSpec::grid(source, 0.0, 0.0)
            };
            let mut deep = Node::new(doc.alloc_id(), NodeKind::Repeat(repeat));
            for _ in 0..MAX_DRAWN_DEPTH - 5 {
                deep = Node::group(doc.alloc_id(), vec![Arc::new(deep)]);
            }
            doc.insert(doc.default_layer(), usize::MAX, deep).unwrap();
            let mut index = PlacementDepth::of(&doc);
            let layer = &doc.layers[0];
            assert_eq!(index.deepest(&doc, layer, 1), MAX_DRAWN_DEPTH);
            let replacement = Node::group(doc.alloc_id(), vec![tile]);
            assert!(!index.replace_definition(&doc, DefinitionRoot::Pattern(0, 0), &replacement), "clipped={clipped:?}");
        }
    }

    #[test]
    fn review_empty_repeat_does_not_use_source_pattern() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, RepeatKind, RepeatSpec};

        let mut doc = Document::new(100.0, 100.0);
        let tile = Arc::new(square(doc.alloc_id()));
        doc.patterns.push(PatternDef::new("Tile", vec![tile.clone()]));
        let mut source = square(doc.alloc_id());
        source.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tile"));
        doc.insert(doc.default_layer(), usize::MAX, source.clone()).unwrap();
        let mut ring = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
        let hole = shapes::rectangle(Rect::new(5.0, 5.0, 15.0, 15.0));
        ring.subpaths.extend(hole.subpaths);
        let mut boundary = Node::path(doc.alloc_id(), ring, Appearance::default_art());
        let NodeKind::Path { rule, .. } = &mut boundary.kind else { panic!("expected a path") };
        *rule = craft_geom::FillRule::EvenOdd;
        let mut repeat = RepeatSpec::repeater(vec![Arc::new(source)], Arc::new(boundary));
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("expected a Repeater") };
        grid.clipped = false;
        grid.space_x = 30.0;
        grid.space_y = 30.0;
        assert!(repeat.repeater_fit_valid());
        assert!(repeat.expand(Some(&doc)).is_empty(), "the center cell falls in the hole");
        let mut deep = Node::new(doc.alloc_id(), NodeKind::Repeat(repeat));
        for _ in 0..MAX_DRAWN_DEPTH - 5 {
            deep = Node::group(doc.alloc_id(), vec![Arc::new(deep)]);
        }
        doc.insert(doc.default_layer(), usize::MAX, deep).unwrap();
        let replacement = Node::group(doc.alloc_id(), vec![tile]);
        assert!(PlacementDepth::of(&doc).replace_definition(&doc, DefinitionRoot::Pattern(0, 0), &replacement));
    }

    #[test]
    fn review_symbol_placement_refreshes_overset_inline_users() {
        use craft_geom::{Point, Rect, shapes};
        use vectorcraft_doc::repeater::BackdropMode;
        use vectorcraft_doc::{Appearance, RepeatKind, RepeatSpec, TextKind};

        for depth in [false, true] {
            let mut doc = Document::new(100.0, 100.0);
            let shape = |id, bounds| Node::path(id, shapes::rectangle(bounds), Appearance::default_art());
            let mut source = shape(doc.alloc_id(), Rect::new(0.0, 0.0, 8.0, 30.0));
            source.appearance.stroke_mut().unwrap().width = 20.0;
            let boundary = shape(doc.alloc_id(), Rect::new(0.0, 0.0, 10.0, 40.0));
            let mut spec = RepeatSpec::repeater(vec![Arc::new(source)], Arc::new(boundary));
            let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("expected a Repeater") };
            grid.backdrop.colorizer = BackdropMode::BackdropContent;
            let live = Arc::new(Node::new(doc.alloc_id(), NodeKind::Repeat(spec)));
            let placed = Arc::new(vectorcraft_effects::expanded_live_group(Some(&doc), &live));
            doc.symbols.push(Symbol { dynamic: false, name: "Lead".into(), art: live.clone() });
            let mut late = Node::new(doc.alloc_id(), live.kind.clone());
            for _ in 0..3 {
                late = Node::group(doc.alloc_id(), vec![Arc::new(late)]);
            }
            doc.symbols.push(Symbol { dynamic: false, name: "Late".into(), art: Arc::new(late) });
            let mut text = TextObject::point(Point::ZERO, "\u{FFFC}", CharStyle::default());
            text.runs[0].inline = Some(InlineArt::new("Lead"));
            let mut run = text.runs[0].clone();
            run.inline = Some(InlineArt::new("Late"));
            text.runs.push(run);
            let mut staged = doc.clone();
            staged.symbols[0].art = placed.clone();
            // Find a one-line frame whose second slot fits only after the lead graphic narrows.
            let fits = (10..100).any(|width| {
                text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, f64::from(width) / 2.0, 18.0)) };
                drawn_inline_symbols(&doc, &text).eq(["Lead"]) && drawn_inline_symbols(&staged, &text).eq(["Lead", "Late"])
            });
            assert!(fits, "the expanded clip group must bring the second graphic into the frame");
            let mut user = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
            if depth {
                for _ in 0..MAX_DRAWN_DEPTH - 7 {
                    user = Node::group(doc.alloc_id(), vec![Arc::new(user)]);
                }
            }
            doc.insert(doc.default_layer(), usize::MAX, user).unwrap();
            let mut index = PlacementDepth::of(&doc);
            let late = DefinitionRoot::InlineSymbol(1);
            assert!(!index.definition_roots().contains(&late));
            let result = index.replace_definition(&doc, DefinitionRoot::InlineSymbol(0), &placed);
            assert_eq!(result, !depth, "a newly visible graphic must also pass the draw depth check");
            assert_eq!(index.definition_roots().contains(&late), !depth, "refresh inline users and roll back on refusal");

            // Placement keeps the size of the lead graphic, so the second one stays out of the frame.
            let size = doc.inline_art_bounds("Lead");
            assert!(!super::super::place_repainted_instances(&mut doc, false).placement_limited);
            assert!(!matches!(doc.symbols[0].art.kind, NodeKind::Repeat(_)), "the lead graphic is placed");
            assert_eq!(doc.inline_art_bounds("Lead"), size);
            assert_ne!(doc.symbol_art_bounds("Lead"), size);
            let mut shown = vec![];
            for layer in &doc.layers {
                layer.walk(&mut |node| {
                    if let NodeKind::Text(text) = &node.kind {
                        shown.extend(drawn_inline_symbols(&doc, text).map(str::to_owned));
                    }
                });
            }
            assert_eq!(shown, ["Lead"]);
            let mut live_repeat = false;
            doc.symbols[1].art.walk(&mut |node| live_repeat |= matches!(node.kind, NodeKind::Repeat(_)));
            assert!(live_repeat, "art that nothing draws is not placed");
        }
    }

    #[test]
    fn review_overset_inline_does_not_constrain_definition_placement() {
        use craft_geom::{Point, Rect, shapes};
        use vectorcraft_doc::TextKind;

        for fits in [false, true] {
            let mut doc = Document::new(100.0, 100.0);
            let art = Arc::new(square(doc.alloc_id()));
            doc.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: art.clone() });
            let mut text = TextObject::point(Point::ZERO, "\u{FFFC}", CharStyle::default());
            text.runs[0].inline = Some(InlineArt::new("Art"));
            let shallow = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text.clone())));
            doc.insert(doc.default_layer(), usize::MAX, shallow).unwrap();
            let height = if fits { 60.0 } else { 1.0 };
            text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 80.0, height)) };
            let resolved = doc.inline_resolved(&text);
            let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &resolved);
            assert_eq!(!layout.inlines.is_empty(), fits, "fixture must match PDF text layout");
            let mut deep = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
            for _ in 0..MAX_DRAWN_DEPTH - 3 {
                deep = Node::group(doc.alloc_id(), vec![Arc::new(deep)]);
            }
            doc.insert(doc.default_layer(), usize::MAX, deep).unwrap();
            let replacement = Node::group(doc.alloc_id(), vec![art]);
            assert_eq!(PlacementDepth::of(&doc).replace_definition(&doc, DefinitionRoot::InlineSymbol(0), &replacement), !fits);
        }
    }

    #[test]
    fn only_drawn_pattern_paints_constrain_definition_placement() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::Appearance;

        for (visible, stroke_width, draws) in
            [(false, None, false), (false, Some(2.0), false), (true, Some(0.0), false), (true, Some(2.0), true), (true, None, true)]
        {
            let mut doc = Document::new(100.0, 100.0);
            let tile = Arc::new(Node::group(doc.alloc_id(), vec![]));
            doc.patterns.push(PatternDef::new("Tile", vec![Arc::clone(&tile)]));
            let pattern = vectorcraft_doc::pattern::pattern_paint("Tile");
            let path = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
            let mut shallow = Node::path(doc.alloc_id(), path.clone(), Appearance::default_art());
            shallow.appearance.set_fill(pattern.clone());
            doc.insert(doc.default_layer(), usize::MAX, shallow).unwrap();
            let mut appearance = if let Some(width) = stroke_width {
                // Add a real stroke first so the zero-width case still has a stored stroke.
                let mut appearance = Appearance::basic(Paint::None, pattern, 2.0);
                let stroke = appearance.stroke_mut().unwrap();
                stroke.visible = visible;
                stroke.width = width;
                appearance
            } else {
                let mut appearance = Appearance::basic(pattern, Paint::None, 0.0);
                let fill = appearance.fill_mut().unwrap();
                fill.visible = visible;
                appearance
            };
            // Give the path a visible solid fill even when its pattern paint does not draw.
            appearance.items.extend(Appearance::default_art().items);
            let mut deep = Node::path(doc.alloc_id(), path, appearance);
            for _ in 0..MAX_DRAWN_DEPTH - 3 {
                deep = Node::group(doc.alloc_id(), vec![Arc::new(deep)]);
            }
            Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(deep));

            let replacement = Node::group(doc.alloc_id(), vec![tile]);
            let mut index = PlacementDepth::of(&doc);
            assert_eq!(index.replace_definition(&doc, DefinitionRoot::Pattern(0, 0), &replacement), !draws, "{visible} {stroke_width:?}");
        }
    }

    #[test]
    fn type_path_patterns_constrain_definition_placement_when_drawn() {
        use craft_geom::{Point, Rect, shapes};
        use vectorcraft_doc::{Appearance, TextKind};

        let mut doc = Document::new(100.0, 100.0);
        let tile = Arc::new(Node::group(doc.alloc_id(), vec![]));
        doc.patterns.push(PatternDef::new("Tile", vec![Arc::clone(&tile)]));
        let replacement = Node::group(doc.alloc_id(), vec![tile]);
        let mut text = TextObject::point(Point::ZERO, "", CharStyle::default());
        text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)) };
        let mut appearance = Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Tile"), Paint::None, 0.0);
        let id = doc.alloc_id();
        let root = DefinitionRoot::Pattern(0, 0);
        for (visible, projected, draws) in [(false, false, false), (true, true, false), (true, false, true)] {
            appearance.fill_mut().unwrap().visible = visible;
            text.type_path_paint = Some(Box::new(appearance.clone()));
            let mut frame = Node::new(id, NodeKind::Text(Box::new(text.clone())));
            if projected {
                frame.extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment::new("left", 1.0)));
            }
            Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().clear();
            Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(frame.clone()));
            assert!(PlacementDepth::of(&doc).replace_definition(&doc, root, &replacement), "a shallow user fits");
            let mut deep = frame;
            for _ in 0..MAX_DRAWN_DEPTH - 3 {
                deep = Node::group(doc.alloc_id(), vec![Arc::new(deep)]);
            }
            Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap()[0] = Arc::new(deep);
            assert_eq!(PlacementDepth::of(&doc).replace_definition(&doc, root, &replacement), !draws, "visible={visible}, projected={projected}");
        }
    }

    #[test]
    fn replacing_an_inline_dependency_checks_its_settled_depth() {
        let mut doc = Document::new(100.0, 100.0);
        let inline = |doc: &mut Document, name| {
            let mut text = TextObject::point(craft_geom::Point::ZERO, "\u{FFFC}", CharStyle::default());
            text.runs[0].inline = Some(InlineArt::new(name));
            Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)))
        };
        let mut deep = square(doc.alloc_id());
        for _ in 1..(MAX_DRAWN_DEPTH - 3) {
            deep = Node::group(doc.alloc_id(), vec![Arc::new(deep)]);
        }
        doc.symbols.push(Symbol { dynamic: false, name: "Deep".into(), art: Arc::new(deep) });
        let previous = inline(&mut doc, "Deep");
        doc.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(previous) });
        let user = inline(&mut doc, "Art");
        doc.insert(doc.default_layer(), usize::MAX, user).unwrap();
        let mut index = PlacementDepth::of(&doc);
        let initial = index.deepest(&doc, &doc.layers[0], 1);
        assert_eq!(initial, MAX_DRAWN_DEPTH);
        let mut replacement = inline(&mut doc, "Art");
        for _ in 0..3 {
            replacement = Node::group(doc.alloc_id(), vec![Arc::new(replacement)]);
        }
        assert!(index.replace_definition(&doc, DefinitionRoot::InlineSymbol(1), &replacement));
        assert!(index.deepest(&doc, &doc.layers[0], 1) < initial);
    }

    #[test]
    fn only_drawn_inline_users_constrain_definition_placement() {
        for in_mask in [false, true] {
            for draws in [false, true] {
                let mut doc = Document::new(100.0, 100.0);
                let inline = |doc: &mut Document| {
                    let mut text = TextObject::point(craft_geom::Point::ZERO, "\u{FFFC}", CharStyle::default());
                    text.runs[0].inline = Some(InlineArt::new("Art"));
                    Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)))
                };
                let visible = inline(&mut doc);
                doc.insert(doc.default_layer(), usize::MAX, visible).unwrap();
                let mut deep = inline(&mut doc);
                for _ in 0..MAX_DRAWN_DEPTH - 4 {
                    deep = Node::group(doc.alloc_id(), vec![Arc::new(deep)]);
                }
                let other = if in_mask {
                    // The exporter forces the root of an enabled soft mask.
                    deep.visible = false;
                    let mut host = Node::group(doc.alloc_id(), vec![]);
                    let mut mask = vectorcraft_doc::node::OpacityMask::new(deep, true);
                    mask.disabled = !draws;
                    host.extras_mut().mask = Some(Box::new(mask));
                    host
                } else {
                    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(deep)]);
                    group.visible = draws;
                    group
                };
                doc.insert(doc.default_layer(), usize::MAX, other).unwrap();
                let leaf = Arc::new(square(doc.alloc_id()));
                doc.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: leaf.clone() });
                let replacement = Node::group(doc.alloc_id(), vec![leaf]);
                let mut index = PlacementDepth::of(&doc);
                assert_eq!(index.replace_definition(&doc, DefinitionRoot::InlineSymbol(0), &replacement), !draws, "mask={in_mask}, prints={draws}");
            }
        }
    }

    #[test]
    fn shrinking_a_root_and_rejecting_a_cycle_preserve_the_other_roots_maximum() {
        let mut doc = Document::new(100.0, 100.0);
        let mut group = |children| Node::group(doc.alloc_id(), children);
        let leaf = Arc::new(group(vec![]));
        let middle = Arc::new(group(vec![leaf.clone()]));
        let deep = Arc::new(group(vec![middle.clone()]));
        doc.patterns.push(PatternDef::new("Tile", vec![deep, middle]));
        let mut user = Node::path(
            doc.alloc_id(),
            craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 20.0, 20.0)),
            vectorcraft_doc::Appearance::default_art(),
        );
        user.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tile"));
        let cycle = user.clone();
        doc.insert(doc.default_layer(), usize::MAX, user).unwrap();
        let mut index = PlacementDepth::of(&doc);
        let initial = index.deepest(&doc, &doc.layers[0], 1);
        assert!(index.replace_definition(&doc, DefinitionRoot::Pattern(0, 0), &leaf));
        let shortened = index.deepest(&doc, &doc.layers[0], 1);
        assert!(shortened < initial);
        assert!(!index.replace_definition(&doc, DefinitionRoot::Pattern(0, 1), &cycle));
        assert_eq!(index.deepest(&doc, &doc.layers[0], 1), shortened);
        assert!(index.replace_definition(&doc, DefinitionRoot::Pattern(0, 1), &leaf));
        assert!(index.deepest(&doc, &doc.layers[0], 1) < shortened);
    }
}
