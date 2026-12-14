//! Drawing-depth checks for temporary separation art. Each layer or definition root has a
//! summary of its own depth and its deepest references. Reverse edges keep a change local to
//! the art that actually draws it, including text that uses it as an inline graphic.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Arc;

use vectorcraft_color::Paint;
use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeKind, TextObject};

use super::DefinitionRoot;

const INLINE_LEVELS: usize = crate::export::MAX_INLINE_DEPTH as usize + 1;
const TOO_DEEP: usize = MAX_DRAWN_DEPTH + 1;

#[cfg(test)]
thread_local! {
    pub(super) static SUMMARY_NODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static SUMMARIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

// Height for each number of inline expansions still available on a draw path.
type Heights = [usize; INLINE_LEVELS];

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct Reference {
    target: usize,
    inline: bool,
}

impl Reference {
    fn height(self, height: Heights, at: usize, remaining: usize) -> usize {
        if self.inline && remaining == 0 {
            return 0;
        }
        (at + height[remaining - usize::from(self.inline)]).min(TOO_DEEP)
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
    fn art(self, doc: &Document) -> (&Node, bool) {
        match self {
            Self::Layer(i) => (&doc.layers[i], false),
            Self::Definition(root) => (root.art(doc), true),
        }
    }
}

#[derive(Default)]
struct Art {
    summary: Summary,
    users: HashSet<(usize, bool)>,
    height: Heights,
    printed_root: bool,
    root: Option<ArtRoot>,
}

#[derive(Default)]
pub(super) struct PlacementDepth {
    art: Vec<Art>,
    layers: Vec<usize>,
    symbol_art: Vec<usize>,
    pattern_art: Vec<Vec<usize>>,
    symbols: HashMap<String, usize>,
    patterns: HashMap<String, usize>,
    starts_over_depth: bool,
}

impl PlacementDepth {
    pub(super) fn of(doc: &Document) -> Self {
        let mut out = Self::default();
        for symbol in &doc.symbols {
            let id = out.add_art();
            out.symbols.entry(symbol.name.clone()).or_insert(id);
            out.symbol_art.push(id);
        }
        for pattern in &doc.patterns {
            let id = out.add_art();
            out.patterns.entry(pattern.name.clone()).or_insert(id);
            // A pattern draws its roots at the same level, so each contributes with no offset.
            let mut summary = Summary::default();
            let roots: Vec<_> = pattern.art.iter().map(|_| out.add_art()).collect();
            for &root in &roots {
                summary.uses.insert(Reference { target: root, inline: false }, 0);
            }
            out.set_summary(id, summary);
            out.pattern_art.push(roots);
        }
        for (i, symbol) in doc.symbols.iter().enumerate() {
            out.art[out.symbol_art[i]].root = Some(ArtRoot::Definition(DefinitionRoot::InlineSymbol(i)));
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

    /// Symbols that surviving inline graphics use in the indexed art.
    pub(super) fn inline_symbols(&self) -> HashSet<String> {
        self.symbols.iter().filter(|&(_, &id)| self.art[id].users.iter().any(|&(_, inline)| inline)).map(|(name, _)| name.clone()).collect()
    }

    fn add_art(&mut self) -> usize {
        let id = self.art.len();
        self.art.push(Art::default());
        id
    }

    fn summarize(&self, doc: &Document, root: &Node, level: usize, force: bool) -> Summary {
        let mut out = Summary::default();
        let mut slots = HashMap::new();
        self.each_depth(doc, root, level, force, |reference, at| out.add(reference, at), &mut slots);
        out.slots = slots;
        out
    }

    fn each_depth(
        &self,
        doc: &Document,
        root: &Node,
        level: usize,
        force: bool,
        mut visit: impl FnMut(Option<Reference>, usize),
        slots: &mut HashMap<String, usize>,
    ) {
        #[cfg(test)]
        SUMMARIES.with(|count| count.set(count.get() + 1));
        for (node, at) in drawn_nodes(doc, root, level, force) {
            #[cfg(test)]
            SUMMARY_NODES.with(|count| count.set(count.get() + 1));
            let at = at.min(TOO_DEEP);
            visit(None, at);
            let mut add = |target: Option<&usize>, inline| {
                if let Some(&target) = target {
                    visit(Some(Reference { target, inline }), at);
                }
            };
            match &node.kind {
                NodeKind::SymbolInstance { symbol, .. } => add(self.symbols.get(symbol), false),
                NodeKind::Text(text) => {
                    for art in text.runs.iter().filter_map(|run| run.inline.as_ref()) {
                        *slots.entry(art.symbol.clone()).or_default() += 1;
                    }
                    for symbol in drawn_inline_symbols(doc, text) {
                        add(self.symbols.get(symbol), true);
                    }
                }
                _ => {}
            }
            for paint in drawn_paints(node) {
                if let Paint::Pattern { pattern, .. } = paint {
                    add(self.patterns.get(pattern), false);
                }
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
        for reference in old.uses.keys() {
            self.art[reference.target].users.remove(&(id, reference.inline));
        }
        // Copy these cheap keys since a definition may refer to itself.
        let references: Vec<_> = self.art[id].summary.uses.keys().copied().collect();
        for reference in references {
            self.art[reference.target].users.insert((id, reference.inline));
        }
        old
    }

    /// Propagate changed maxima to users. An increase or a decrease that did not supply the
    /// maximum needs only the changed edge. Recompute a user's maximum when its old maximum fell.
    fn propagate(&mut self, mut queue: VecDeque<(usize, Heights)>, mut rollback: Option<&mut HashMap<usize, Heights>>) {
        while let Some((id, old)) = queue.pop_front() {
            let height = self.art[id].height;
            let users: Vec<_> = self.art[id].users.iter().copied().collect();
            for (user, inline) in users {
                let reference = Reference { target: id, inline };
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
            for &(user, inline) in &self.art[id].users {
                let reference = Reference { target: id, inline };
                let at = self.art[user].summary.uses[&reference];
                let old = reached.entry(user).or_insert([0; INLINE_LEVELS]);
                let next = std::array::from_fn(|i| {
                    let remaining = i.saturating_sub(usize::from(inline));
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

    /// Try new outgoing edges and restore them and all changed heights on refusal.
    pub(super) fn replace_definition(&mut self, doc: &Document, root: DefinitionRoot, art: &Node) -> bool {
        let id = self.definition_id(root);
        if let Some(result) = self.refresh_inline_layouts(doc, root, art, &[], 1) {
            return result;
        }
        let summary = self.summarize(doc, art, 1, true);
        let height = std::array::from_fn(|i| self.height(&summary, i));
        if !self.fits_users(id, height) {
            return false;
        }
        let old_summary = self.set_summary(id, summary);
        if self.try_height(id, height) {
            return true;
        }
        self.set_summary(id, old_summary);
        false
    }

    /// A symbol's bounds are live inputs to text layout, including for slots that are
    /// currently overset. Stage the new art while resolving those users and check the
    /// resulting graph before accepting either the art or the layout changes.
    pub(super) fn refresh_inline_layouts(
        &mut self,
        doc: &Document,
        root: DefinitionRoot,
        art: &Node,
        replacements: &[(usize, Arc<Node>)],
        level: usize,
    ) -> Option<bool> {
        let DefinitionRoot::InlineSymbol(_) = root else { return None };
        let names: HashSet<_> = self.art.iter().flat_map(|art| art.summary.slots.keys()).cloned().collect();
        if names.is_empty() {
            return None;
        }
        let mut staged = doc.clone();
        *root.art_mut(&mut staged) = Arc::new(art.clone());
        let changed: HashSet<_> = names.into_iter().filter(|name| doc.inline_art_bounds(name) != staged.inline_art_bounds(name)).collect();
        if changed.is_empty() {
            return None;
        }

        let replaced = self.definition_id(root);
        let affected = |entry: &Art| entry.summary.slots.keys().any(|name| changed.contains(name));
        let mut updates = Vec::new();
        for (id, entry) in self.art.iter().enumerate() {
            if id != replaced
                && affected(entry)
                && let Some(root) = entry.root
            {
                let (art, force) = root.art(&staged);
                let refreshed = self.summarize(&staged, art, 1, force);
                if refreshed != entry.summary {
                    updates.push((id, refreshed));
                }
            }
        }
        let replacing_children = !replacements.is_empty();
        // A bound can change without changing the printed references. Keep the
        // incremental sibling path when the changed children have no text to reflow.
        if updates.is_empty()
            && !affected(&self.art[replaced])
            && replacing_children
            && replacements.iter().all(|(_, child)| {
                !drawn_nodes(&staged, child, level, false)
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
                self.each_depth(&staged, child, level, false, |reference, at| proposed.add(reference, at), &mut slots);
            }
        }
        Some(self.try_layout_updates(replaced, replacing_children.then_some(proposed), updates))
    }

    fn try_layout_updates(&mut self, replaced: usize, proposed: Option<Summary>, updates: Vec<(usize, Summary)>) -> bool {
        let heights: Vec<_> = self.art.iter().map(|art| art.height).collect();
        let old: Vec<_> = updates.into_iter().map(|(id, summary)| (id, self.set_summary(id, summary))).collect();
        self.settle_heights();
        // Check newly drawing paths even on a layer that was already saturated.
        let proposed_height = proposed.map_or(self.art[replaced].height, |summary| std::array::from_fn(|i| self.height(&summary, i)));
        let fits = self.fits_users(replaced, proposed_height)
            && self.layers.iter().all(|&id| self.art[id].height[INLINE_LEVELS - 1] <= MAX_DRAWN_DEPTH || self.art[id].height == heights[id])
            && old.iter().all(|(id, before)| {
                self.art[*id].summary.uses.iter().all(|(&reference, &at)| {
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
            &mut counts.slots,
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
                &mut previous_slots,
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
                &mut next_slots,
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
                self.art[id].summary.uses.remove(&r);
                self.art[r.target].users.remove(&(id, r.inline));
            } else {
                self.art[id].summary.uses.insert(r, at);
                self.art[r.target].users.insert((id, r.inline));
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

/// Appearance items from the writer's shape and text paths, including character paints.
fn drawn_paints(node: &Node) -> impl Iterator<Item = &Paint> {
    let items = match &node.kind {
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } | NodeKind::Text(_) => node.appearance.items.as_slice(),
        _ => &[],
    };
    let runs = match &node.kind {
        NodeKind::Text(text) => text.runs.as_slice(),
        _ => &[],
    };
    items
        .iter()
        .filter_map(|item| match item {
            AppearanceItem::Fill(fill) if fill.visible => Some(&fill.paint),
            AppearanceItem::Stroke(stroke) if stroke.visible && stroke.width > 0.0 => Some(&stroke.paint),
            _ => None,
        })
        .chain(runs.iter().flat_map(|run| [Some(&run.style.fill), run.style.has_stroke().then_some(&run.style.stroke)].into_iter().flatten()))
}

/// Inline symbols that survive layout, including the area frame's overset cutoff.
fn drawn_inline_symbols<'a>(doc: &Document, text: &'a TextObject) -> impl Iterator<Item = &'a str> + use<'a> {
    let layout = text.runs.iter().any(|run| run.inline.is_some()).then(|| crate::export::text_layout(doc, text).1);
    layout
        .into_iter()
        .flat_map(|layout| layout.inlines)
        .filter_map(|graphic| text.runs.get(graphic.run)?.inline.as_ref().map(|art| art.symbol.as_str()))
}

/// Art that can contribute to drawing depth. The PDF writer forces the root of placed symbols,
/// pattern tiles and enabled soft masks. Blend steps can show hidden keys and their interpolated members.
fn drawn_nodes<'a>(doc: &'a Document, root: &'a Node, level: usize, force: bool) -> impl Iterator<Item = (&'a Node, usize)> {
    let mut pending = vec![(root, level, force, false)];
    std::iter::from_fn(move || {
        while let Some((node, at, force, blend_step)) = pending.pop() {
            if !super::shown_for_placement(node, force || blend_step) {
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
            pending.extend(children.iter().map(|child| (&**child, child_at, false, show_members)));
            if let Some(mask) = node.extras().mask.as_deref().filter(|mask| !mask.disabled) {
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
            assert!(!index.inline_symbols().contains("Late"));
            let result = index.replace_definition(&doc, DefinitionRoot::InlineSymbol(0), &placed);
            assert_eq!(result, !depth, "a newly visible graphic must also pass the draw depth check");
            assert_eq!(index.inline_symbols().contains("Late"), !depth, "refresh inline users and roll back on refusal");

            assert_eq!(super::super::place_repainted_instances(&mut doc, false), depth);
            assert_eq!(matches!(doc.symbols[0].art.kind, NodeKind::Repeat(_)), depth);
            let mut live_repeat = false;
            doc.symbols[1].art.walk(&mut |node| live_repeat |= matches!(node.kind, NodeKind::Repeat(_)));
            assert_eq!(live_repeat, depth, "the next placement pass must discover newly visible inline art");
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
