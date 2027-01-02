use super::dimension::{DimensionSource, Relink};
use super::document_ext::free_id;
use super::guides::Guide;
use super::limits::MAX_NEXT_ID;
use super::node::{held_guides, map_held, strip_held};
use super::{Affine, Arc, Document, Node, NodeId, NodeKind, PatternDef, Point, Rect, Selection, Symbol, SymbolBoxes, Vec2, artboard_holds};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;

#[derive(Default)]
struct ConnectorScopes {
    occurrences: HashMap<NodeId, Vec<(usize, NodeId)>>,
    subtree_ends: Vec<usize>,
    groups: Vec<Range<usize>>,
    next: usize,
    /// Whether [`Self::follow`] points linked dimensions at the new IDs too.
    dimensions: bool,
}

impl ConnectorScopes {
    // Preorder positions place each subtree in a contiguous range. The pieces that an object's art holds
    // under the object's own ID count with it as one occurrence.
    fn index(&mut self, source: &Node, copy: &Node) {
        let at = self.subtree_ends.len();
        let occurrences = self.occurrences.entry(source.id).or_default();
        let inside_same = occurrences.last().is_some_and(|&(pos, _)| self.subtree_ends[pos] == 0);
        if !inside_same {
            occurrences.push((at, copy.id));
        }
        self.subtree_ends.push(0);
        if let (Some(a), Some(b)) = (source.children(), copy.children()) {
            for (source, copy) in a.iter().zip(b) {
                self.index(source, copy);
            }
        }
        self.subtree_ends[at] = self.subtree_ends.len();
    }

    fn restore(&mut self, source: &Node, copy: &mut Node) -> bool {
        let at = self.next;
        self.next += 1;
        let mut found = restore_connector(source, copy, |id| self.target(at, source.id, id));
        let group = matches!(source.kind, NodeKind::Group { .. });
        if group {
            self.groups.push(at..self.subtree_ends[at]);
        }
        if let (Some(a), Some(b)) = (source.children(), copy.children_mut()) {
            for (source, copy) in a.iter().zip(b) {
                found |= self.restore(source, Arc::make_mut(copy));
            }
        }
        if group {
            self.groups.pop();
        }
        found
    }

    /// Points the connectors of `n`, a tree that kept its shape while some of its nodes got new IDs, at
    /// the new IDs of their targets. `source` is the tree with the IDs from before. A target that is not
    /// in the tree stays. A dimension whose target repeats without one next to it measures the first.
    fn follow(&mut self, source: &Node, n: &mut Node) {
        let at = self.next;
        self.next += 1;
        let kept_id = source.id == n.id;
        let renamed = |id: NodeId| match self.occurrences.get(&id) {
            None => Some(id),
            Some(targets) => self.target(at, source.id, id).or_else(|| (kept_id && targets.iter().any(|&(_, new)| new == id)).then_some(id)),
        };
        restore_connector(source, n, renamed);
        if self.dimensions
            && let Some(mut measured) = source.extras().dimension.as_ref().and_then(|d| d.source.clone())
            && let Some(dimension) = n.extras_if_any().and_then(|e| e.dimension.as_mut())
        {
            let first = |id: NodeId| self.occurrences.get(&id).and_then(|targets| targets.first()).map_or(id, |&(_, new)| new);
            measured.map_nodes(|id| renamed(id).unwrap_or_else(|| first(id)));
            dimension.source = Some(measured);
        }
        let group = matches!(source.kind, NodeKind::Group { .. });
        if group {
            self.groups.push(at..self.subtree_ends[at]);
        }
        if let (Some(a), Some(b)) = (source.children(), n.children_mut()) {
            for (source, n) in a.iter().zip(b) {
                self.follow(source, Arc::make_mut(n));
            }
        }
        if group {
            self.groups.pop();
        }
    }

    fn target(&self, at: usize, wire: NodeId, target: NodeId) -> Option<NodeId> {
        let wires = self.occurrences.get(&wire)?;
        let targets = self.occurrences.get(&target)?;
        if wires.len() == 1 && targets.len() == 1 {
            return Some(targets[0].1);
        }
        self.in_smallest_group(at, wires, targets).or_else(|| {
            // Copies next to each other without a group each: the second connector goes with the second target.
            if wires.len() != targets.len() {
                return None;
            }
            let place = wires.partition_point(|&(pos, _)| pos <= at).checked_sub(1)?;
            targets.get(place).map(|&(_, id)| id)
        })
    }

    /// The target in the smallest group around the connector at `at` that holds one, when that group
    /// holds the connector and the target once each.
    fn in_smallest_group(&self, at: usize, wires: &[(usize, NodeId)], targets: &[(usize, NodeId)]) -> Option<NodeId> {
        let split = targets.partition_point(|&(pos, _)| pos < at);
        let before = split.checked_sub(1).and_then(|i| targets.get(i));
        let after = targets.get(split);
        // A group containing any target contains at least one of the two nearest occurrences.
        let containing = self
            .groups
            .partition_point(|group| before.is_some_and(|(pos, _)| group.contains(pos)) || after.is_some_and(|(pos, _)| group.contains(pos)));
        let group = self.groups.get(containing.checked_sub(1)?)?;
        // If either ID repeats in this group, it also repeats in every larger group.
        unique_in_group(wires, group)?;
        unique_in_group(targets, group)
    }
}

fn unique_in_group(occurrences: &[(usize, NodeId)], group: &Range<usize>) -> Option<NodeId> {
    let first = occurrences.partition_point(|&(pos, _)| pos < group.start);
    let &(pos, id) = occurrences.get(first)?;
    (group.contains(&pos) && !occurrences.get(first + 1).is_some_and(|(pos, _)| group.contains(pos))).then_some(id)
}

/// Gives `copy` the connector of `source`, attached to what `target` has for each object. A copy that is
/// no open path, such as the outline of the connector's stroke, is no connector.
fn restore_connector(source: &Node, copy: &mut Node, target: impl Fn(NodeId) -> Option<NodeId>) -> bool {
    let Some(mut connector) = source.extras().connector else { return false };
    if !copy.path_data().and_then(|path| path.subpaths.first()).is_some_and(|part| !part.closed) {
        return false;
    }
    let was_fully_bound = connector.start.is_some() && connector.end.is_some();
    for binding in [&mut connector.start, &mut connector.end] {
        *binding = binding.and_then(|mut b| {
            b.object = target(b.object)?;
            Some(b)
        });
    }
    connector.keep_copied_route = match (connector.start, connector.end) {
        (Some(_), Some(_)) => connector.keep_copied_route,
        (None, None) => false,
        _ => connector.keep_copied_route || was_fully_bound,
    };
    copy.extras_mut().connector = Some(connector);
    true
}

/// The ids of the objects in `copies` by those of the objects in `parts` they were copied from, None for an
/// id that repeats in `parts`.
fn copied_ids(parts: &[Arc<Node>], copies: &[Node]) -> HashMap<NodeId, Option<NodeId>> {
    let mut renamed = HashMap::new();
    let mut pairs: Vec<_> = parts.iter().zip(copies).map(|(a, b)| (&**a, b)).collect();
    while let Some((source, copy)) = pairs.pop() {
        renamed.entry(source.id).and_modify(|target| *target = None).or_insert(Some(copy.id));
        if let (Some(a), Some(b)) = (source.children(), copy.children()) {
            pairs.extend(a.iter().zip(b).map(|(a, b)| (&**a, &**b)));
        }
    }
    renamed
}

/// Sets the dimensions in `copy` to be linked to the copies of what those in `source` measure, once the
/// copy is placed ([`Dimension::relink`](crate::dimension::Dimension::relink)). One that measures anything
/// `renamed` has no copy of stays unlinked. A dimension of a whole path that `doc` holds as in `parts`
/// also carries how far outside the path its line is ([`Relink::gap`](crate::dimension::Relink::gap)).
fn restore_measured(doc: &Document, parts: &[Arc<Node>], source: &Node, copy: &mut Node, renamed: &HashMap<NodeId, Option<NodeId>>) {
    let copied = |id: NodeId| renamed.get(&id).copied().flatten();
    if let Some(original) = source.extras().dimension.as_deref()
        && let Some(mut measured) = original.source.clone()
        && measured.nodes().into_iter().all(|id| copied(id).is_some())
        && let Some(dimension) = copy.extras_if_any().and_then(|e| e.dimension.as_mut())
    {
        let gap = match &measured {
            DimensionSource::Extent { node, .. } if doc.node(*node).is_some_and(|n| holds(parts, n)) => original.gap(Some(doc)),
            _ => None,
        };
        measured.map_nodes(|id| copied(id).unwrap_or(id));
        dimension.relink = Some(Relink { source: measured, gap });
    }
    if let (Some(a), Some(b)) = (source.children(), copy.children_mut()) {
        for (source, copy) in a.iter().zip(b) {
            restore_measured(doc, parts, source, Arc::make_mut(copy), renamed);
        }
    }
}

/// Whether `parts` hold a node with the id and content of `node`.
fn holds(parts: &[Arc<Node>], node: &Node) -> bool {
    let mut found = false;
    for part in parts {
        part.walk(&mut |n| found |= n.id == node.id && n == node);
    }
    found
}

fn restore_unique_connectors(source: &Node, copy: &mut Node, renamed: &HashMap<NodeId, Option<NodeId>>) -> bool {
    // Placement can repeat a source ID on clipped pieces.
    let mut found = renamed.get(&source.id) == Some(&Some(copy.id)) && restore_connector(source, copy, |id| renamed.get(&id).copied().flatten());
    if let (Some(a), Some(b)) = (source.children(), copy.children_mut()) {
        for (source, copy) in a.iter().zip(b) {
            found |= restore_unique_connectors(source, Arc::make_mut(copy), renamed);
        }
    }
    found
}

/// The line a transform turns a ruler guide's line into ([`Document::transformed_guide`]): vertical
/// at x `pos`, horizontal at y `pos`, or at `angle` ([`Guide::angle`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GuideTransform {
    pub vertical: bool,
    pub pos: f64,
    pub angle: f64,
}

/// What [`Document::transform_ruler_guides`] makes of a ruler guide that a transform turns to an
/// angle that is not a multiple of 90°.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AngledGuides {
    /// It stays a ruler guide, at its new angle, and runs edge to edge.
    Ruler,
    /// It becomes a guide path along the line it had, its bounding box turned with it when
    /// `turn_box`, else square to the page.
    Path { turn_box: bool },
}

/// Does `r` lie completely outside drawing area `da`?
fn misses(r: Rect, da: Rect) -> bool {
    r.x1 < da.x0 || r.x0 > da.x1 || r.y1 < da.y0 || r.y0 > da.y1
}

/// Does `r` lie inside drawing area `da`, within a rounding error?
fn fits(r: Rect, da: Rect) -> bool {
    r.width() <= da.width() + 1e-4
        && r.height() <= da.height() + 1e-4
        && r.x0 >= da.x0 - 1e-4
        && r.x1 <= da.x1 + 1e-4
        && r.y0 >= da.y0 - 1e-4
        && r.y1 <= da.y1 + 1e-4
}

impl Document {
    /// Union of the geometric bounds of `ids` (their visual bounds when `visual`), with symbol
    /// instances measured by their art ([`Node::geometric_bounds_with`]).
    pub fn bounds_of(&self, ids: &[NodeId], visual: bool) -> Option<Rect> {
        self.bounds_of_with(ids, visual, &self.symbol_boxes())
    }

    /// [`bounds_of`](Document::bounds_of) measuring symbol instances from `symbols`, a cache shared
    /// across calls: measuring many instances one by one otherwise measures their art again for
    /// each.
    pub fn bounds_of_with(&self, ids: &[NodeId], visual: bool, symbols: &crate::SymbolBoxes) -> Option<Rect> {
        ids.iter()
            .filter_map(|id| self.node(*id))
            .fold(None, |acc, n| craft_geom::union_opt(acc, if visual { n.visual_bounds_with(symbols) } else { n.geometric_bounds_with(symbols) }))
    }

    /// Visual bounds of all art, with symbol instances measured by their art.
    pub fn art_bounds(&self) -> Option<Rect> {
        let symbols = self.symbol_boxes();
        self.layers.iter().fold(None, |acc, l| craft_geom::union_opt(acc, l.visual_bounds_with(&symbols)))
    }

    /// Visual bounds of all art on the canvas (excluding objects that fall completely off the drawing area),
    /// with symbol instances measured by their art. Objects that intersect the drawing area are included in full
    /// (not clipped to the drawing area boundary) so Fit All shows the entire object. The members of a layer or
    /// group count one by one; a clip group, a clipping layer and a compound shape each count as one object.
    pub fn on_canvas_art_bounds(&self) -> Option<Rect> {
        if self.canvas.is_infinite() {
            return self.art_bounds();
        }
        fn on_area<'a>(n: &'a Node, s: &SymbolBoxes, da: Rect, around: &mut Vec<&'a Node>, paint_from: usize, acc: &mut Option<Rect>) {
            let holds_objects = n.is_layer() || matches!(n.kind, NodeKind::Group { .. }) && !n.is_compound_shape();
            if holds_objects && !n.clips() {
                // A hidden container blocks outer paint but contributes its own paint.
                let paint_from = if n.visible { paint_from } else { around.len() };
                around.push(n);
                for c in n.editing_children() {
                    on_area(c, s, da, around, paint_from, acc);
                }
                around.pop();
                return;
            }
            let paints = around[paint_from..].iter().map(|g| n.painted_by_container(&g.appearance, Some(s)));
            let painted = paints.fold(n.visual_bounds_with(s), craft_geom::union_opt);
            *acc = craft_geom::union_opt(*acc, painted.filter(|b| !misses(*b, da)));
        }
        let (symbols, da) = (self.symbol_boxes(), self.drawing_area());
        let (mut around, mut acc) = (Vec::new(), None);
        for l in &self.layers {
            on_area(l, &symbols, da, &mut around, 0, &mut acc);
        }
        acc
    }

    /// The box around the artboards that meet the drawing area, each in full; None when none does.
    pub fn on_canvas_artboard_bounds(&self) -> Option<Rect> {
        let da = self.drawing_area();
        self.artboards.iter().map(|a| a.rect).filter(|r| !misses(*r, da)).reduce(|a, b| a.union(b))
    }

    /// Artboard index containing point `p` (topmost = last), its edges included
    /// ([`Document::artboard_holding`]).
    pub fn artboard_at(&self, p: Point) -> Option<usize> {
        self.artboard_holding(p, true)
    }

    /// Index of the artboard that holds point `p`: the first (the last when `topmost`) that holds it
    /// inside or on its left or top edge, else the first (the last) that holds it by
    /// [`artboard_holds`]: on its right or bottom edge, or within a millionth of a point outside an
    /// edge. On an edge two artboards share, the artboard to the right of it or below it holds the
    /// point, except at the end of the edge that lies on that artboard's bottom or right edge, such
    /// as the point where both artboards' bottom edges meet; there the first (the last) holds it.
    pub fn artboard_holding(&self, p: Point, topmost: bool) -> Option<usize> {
        let pick = |on: &dyn Fn(Rect) -> bool| {
            let on = |i: &usize| self.artboards.get(*i).is_some_and(|a| on(a.rect));
            let mut all = 0..self.artboards.len();
            if topmost { all.rfind(on) } else { all.find(on) }
        };
        pick(&|r| r.contains(p)).or_else(|| pick(&|r| artboard_holds(r, p)))
    }

    /// Which artboard in the document owns object bounds `b`: the artboard that holds its center,
    /// or the one it has the greatest overlap area with if its center lies outside all artboards.
    /// Bounds with no width or no height (a straight horizontal or vertical line) have no area, so
    /// for them the overlap is the length of the line on the artboard.
    pub fn artboard_for_bounds(&self, b: Rect) -> Option<usize> {
        let c = b.center();
        if let Some(i) = self.artboard_holding(c, false) {
            return Some(i);
        }
        let (flat_x, flat_y) = (b.x1 - b.x0 <= 1e-9, b.y1 - b.y0 <= 1e-9);
        let mut best: Option<(usize, f64)> = None;
        for (i, a) in self.artboards.iter().enumerate() {
            let r = a.rect;
            let w = b.x1.min(r.x1) - b.x0.max(r.x0);
            let h = b.y1.min(r.y1) - b.y0.max(r.y0);
            if w < 0.0 || h < 0.0 {
                continue;
            }
            let overlap = match (flat_x, flat_y) {
                (true, true) => 0.0,
                (true, false) => h,
                (false, true) => w,
                (false, false) => w * h,
            };
            if overlap > 1e-9 && best.is_none_or(|(_, max)| overlap > max + 1e-9) {
                best = Some((i, overlap));
            }
        }
        best.map(|(i, _)| i)
    }

    /// The art wholly on an artboard at `rect`: top-level objects (children of layers and
    /// sublayers) lying entirely inside it, with symbol instances measured by their art. Locked and
    /// hidden objects and layers stay put unless `locked_and_hidden` (Selection & Anchor Display ›
    /// Move Locked and Hidden Artwork with Artboard).
    pub fn art_on_artboard(&self, rect: Rect, locked_and_hidden: bool) -> Vec<NodeId> {
        // Art drawn flush with the artboard can end up a rounding error outside it (a background
        // 3e-14 pt past the top edge, #1295): a millionth of a point is far below anything visible.
        let rect = rect.inflate(1e-6, 1e-6);
        fn collect(n: &Node, s: &SymbolBoxes, rect: Rect, all: bool, out: &mut Vec<NodeId>) {
            for c in n.children().into_iter().flatten().filter(|c| c.rides_with_artboard(all)) {
                if c.is_layer() {
                    collect(c, s, rect, all, out);
                } else if let Some(b) = c.geometric_bounds_with(s)
                    // Inside it, edges included: art flush with the right or bottom edge is on it too
                    // (`Rect::contains` leaves those out, #890).
                    && b.x0 >= rect.x0
                    && b.y0 >= rect.y0
                    && b.x1 <= rect.x1
                    && b.y1 <= rect.y1
                {
                    out.push(c.id);
                }
            }
        }
        let symbols = self.symbol_boxes();
        let mut art = vec![];
        for l in self.layers.iter().filter(|l| l.rides_with_artboard(locked_and_hidden)) {
            collect(l, &symbols, rect, locked_and_hidden, &mut art);
        }
        art
    }

    /// Does artboard `index` take an object with geometric bounds `b` along when it moves, is
    /// copied, cut or scaled? It does when the object lies wholly inside it (edges included, with
    /// a millionth of a point for rounding), when it lies within the artboard's bleed and no other
    /// artboard owns it, and when it overlaps the artboard and the artboard owns it by its center
    /// or its largest overlap ([`Document::artboard_for_bounds`], #4479). A clip group is measured
    /// by its clipping path. False for an index with no artboard.
    pub fn artboard_takes(&self, index: usize, b: Rect) -> bool {
        let Some(rect) = self.artboards.get(index).map(|a| a.rect) else { return false };
        // 1. Wholly inside the artboard.
        if Self::artboard_contains_bounds(rect, b) {
            return true;
        }
        // 2. Within the artboard's bleed rectangle, when the document has a bleed.
        if self.artboard_bleed_contains_bounds(rect, b) {
            return self.artboard_for_bounds(b).is_none_or(|owner| owner == index);
        }
        // 3. Overlapping the artboard, which owns it.
        let r = rect.inflate(1e-6, 1e-6);
        if b.x1.min(r.x1) < b.x0.max(r.x0) || b.y1.min(r.y1) < b.y0.max(r.y0) {
            return false;
        }
        self.artboard_for_bounds(b) == Some(index)
    }

    fn artboard_contains_bounds(rect: Rect, b: Rect) -> bool {
        let r = rect.inflate(1e-6, 1e-6);
        b.x0 >= r.x0 && b.y0 >= r.y0 && b.x1 <= r.x1 && b.y1 <= r.y1
    }

    fn artboard_bleed_contains_bounds(&self, rect: Rect, b: Rect) -> bool {
        self.setup.has_bleed() && Self::artboard_contains_bounds(self.setup.bleed_rect(rect), b)
    }

    /// The one artboard that takes an object with bounds `b` along when artboards move together
    /// (Rearrange). First use [`Document::artboard_for_bounds`]. If it finds no owner, use the
    /// first artboard that contains the bounds within its rectangle or bleed, with the same edge
    /// tolerance as [`Document::artboard_takes`]. Return `None` when neither search finds a match.
    pub fn artboard_owning(&self, b: Rect) -> Option<usize> {
        self.artboard_for_bounds(b).or_else(|| {
            self.artboards.iter().position(|a| Self::artboard_contains_bounds(a.rect, b) || self.artboard_bleed_contains_bounds(a.rect, b))
        })
    }

    /// The art that goes with artboard `index` when it is duplicated or copied: the top-level
    /// objects (children of layers and sublayers) it takes ([`Document::artboard_takes`]), with
    /// symbol instances measured by their art. Locked and hidden objects and layers stay unless
    /// `locked_and_hidden`.
    pub fn art_with_artboard(&self, index: usize, locked_and_hidden: bool) -> Vec<NodeId> {
        if index >= self.artboards.len() {
            return vec![];
        }
        let on_copy = |b: Rect| self.artboard_takes(index, b);
        fn collect(n: &Node, s: &SymbolBoxes, on: &dyn Fn(Rect) -> bool, all: bool, out: &mut Vec<NodeId>) {
            for c in n.children().into_iter().flatten().filter(|c| c.rides_with_artboard(all)) {
                if c.is_layer() {
                    collect(c, s, on, all, out);
                } else if let Some(b) = c.geometric_bounds_with(s)
                    && on(b)
                {
                    out.push(c.id);
                }
            }
        }
        let symbols = self.symbol_boxes();
        let mut art = vec![];
        for l in self.layers.iter().filter(|l| l.rides_with_artboard(locked_and_hidden)) {
            collect(l, &symbols, &on_copy, locked_and_hidden, &mut art);
        }
        art
    }

    /// Does any artwork lie on `rect` (an artboard)? Artwork is any object under the layers,
    /// hidden and locked ones and those on template layers included, whose visual bounds (symbol
    /// instances measured by their art) meet `rect`; touching its edge counts. A group (not a clip
    /// group) counts by its members, so one whose members sit on two other artboards leaves the one
    /// between them empty. A clip group or clipping layer counts by its members inside its clip (and
    /// by its clipping path where that paints). Guides (paths made into guides too) aren't artwork
    /// (Delete Empty Artboards).
    pub fn artboard_has_art(&self, rect: Rect) -> bool {
        self.artboard_has_art_with(&self.symbol_boxes(), rect, &|_, _, _, _| false)
    }

    /// As [`Self::artboard_has_art`], with a brush occupancy check taking the node, its clipping
    /// role, the area to check, and whether the answer must be exact.
    pub fn artboard_has_art_with(&self, symbols: &SymbolBoxes, rect: Rect, brush: &dyn Fn(&Node, bool, Rect, bool) -> bool) -> bool {
        self.art_meets(symbols, rect, true, brush)
    }

    /// Is there a rect in `rects` (artboards) with no artwork on it, by [`Document::artboard_has_art`]?
    /// The symbols are measured once for all of them. A first pass rules art out by a quick box
    /// (paths and compound paths: their control points grown by the farthest their strokes reach),
    /// so a rect away from every path is found without measuring along any; only when every rect
    /// may hold art is each one measured.
    pub fn any_artboard_without_art(&self, rects: impl IntoIterator<Item = Rect>) -> bool {
        self.any_artboard_without_art_with(&self.symbol_boxes(), rects, &|_, _, _, _| false)
    }

    /// As [`Self::any_artboard_without_art`], including the brush bounds supplied by the caller.
    pub fn any_artboard_without_art_with(
        &self,
        symbols: &SymbolBoxes,
        rects: impl IntoIterator<Item = Rect>,
        brush: &dyn Fn(&Node, bool, Rect, bool) -> bool,
    ) -> bool {
        let rects: Vec<Rect> = rects.into_iter().collect();
        rects.iter().any(|r| !self.art_meets(symbols, *r, false, brush)) || rects.iter().any(|r| !self.art_meets(symbols, *r, true, brush))
    }

    /// [`Document::artboard_has_art`] of `rect` when `exact`. Otherwise whether art may lie on it:
    /// paths and compound paths count when their quick box meets it, so a false answer is exact and
    /// a true one may not be.
    fn art_meets(&self, symbols: &SymbolBoxes, rect: Rect, exact: bool, brush: &dyn Fn(&Node, bool, Rect, bool) -> bool) -> bool {
        // As in `art_on_artboard`: a millionth of a point covers rounding at the edges.
        let rect = rect.inflate(1e-6, 1e-6);
        fn meets(b: Option<Rect>, r: Rect) -> bool {
            b.is_some_and(|b| b.x0 <= r.x1 && r.x0 <= b.x1 && b.y0 <= r.y1 && r.y0 <= b.y1)
        }
        /// A box that holds the visual bounds of a path, or of a compound path of paths, found
        /// without measuring along its shape: its control points' box grown by the farthest its
        /// strokes reach ([`crate::Appearance::outset`], as in [`Node::reach_bounds`]), with a
        /// margin for rounding. None for other objects, and when the reach is not finite.
        fn quick_box(c: &Node) -> Option<Rect> {
            let b = match &c.kind {
                NodeKind::Path { path, .. } => path.control_bounds()?,
                NodeKind::Compound { children, .. } => children.iter().try_fold(None, |acc, m| {
                    let NodeKind::Path { path, .. } = &m.kind else { return None };
                    Some(craft_geom::union_opt(acc, path.control_bounds()))
                })??,
                _ => return None,
            };
            let o = c.appearance.outset();
            let o = o * (1.0 + 1e-9) + 1e-6;
            o.is_finite().then(|| b.inflate(o, o))
        }
        /// Does `c`'s visual box meet `rect`? Without `exact`, a quick box that meets it answers yes.
        fn art_box_meets(c: &Node, s: &SymbolBoxes, rect: Rect, exact: bool) -> bool {
            match quick_box(c).map(|b| meets(Some(b), rect)) {
                Some(false) => false,
                Some(true) if !exact => true,
                _ => meets(c.visual_bounds_with(s), rect),
            }
        }
        fn has(c: &Node, s: &SymbolBoxes, rect: Rect, exact: bool, brush: &dyn Fn(&Node, bool, Rect, bool) -> bool) -> bool {
            match &c.kind {
                NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => {
                    let Some((clip, mut rest)) = crate::split_clipping_path(children) else { return false };
                    let paint = clip.clip_paint();
                    if (paint.background.is_some() || paint.fill.is_some() || paint.stroke.is_some()) && art_box_meets(clip, s, rect, exact) {
                        return true;
                    }
                    if brush(clip, true, rect, exact) {
                        return true;
                    }
                    if brush(c, false, rect, exact) {
                        return true;
                    }
                    if !exact {
                        // The part of `rect` inside the clip's box lies inside `rect`.
                        return rest.any(|m| has(m, s, rect, false, brush));
                    }
                    // The members show only inside the clip's box.
                    let Some(b) = clip.clip_box(Some(s)).filter(|b| b.overlaps(rect)) else { return false };
                    let inside = b.intersect(rect);
                    rest.any(|m| has(m, s, inside, true, brush))
                }
                NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => {
                    brush(c, false, rect, exact) || children.iter().any(|m| has(m, s, rect, exact, brush))
                }
                NodeKind::Path { guide: true, .. } | NodeKind::RulerGuide { .. } => false,
                _ => art_box_meets(c, s, rect, exact) || brush(c, false, rect, exact),
            }
        }
        self.layers.iter().any(|l| has(l, symbols, rect, exact, brush))
    }

    /// The art that moves, scales or is cut with artboard `index`: [`Document::art_with_artboard`],
    /// the art partly on it included, without the objects on another locked artboard, which stay
    /// unless `locked_and_hidden`, as locked art does.
    pub fn art_moving_with(&self, index: usize, locked_and_hidden: bool) -> Vec<NodeId> {
        let mut art = self.art_with_artboard(index, locked_and_hidden);
        let locks = self.locked_artboards_except(index);
        if !locked_and_hidden && !locks.is_empty() {
            art.retain(|id| !self.node(*id).is_some_and(|n| locks.holds(n)));
        }
        art
    }

    /// Managed screen print marks on the first tagged top-level layer, with their recorded
    /// artboard ids. Marks moved off that layer are ordinary artwork.
    pub fn screen_print_marks_owners(&self) -> std::collections::HashMap<NodeId, u32> {
        fn tag(n: &Node) -> Option<&str> {
            n.extras().attrs.as_deref()?.data.iter().find(|(k, _)| k == "vc-screen-print-marks").map(|(_, v)| v.as_str())
        }
        self.layers
            .iter()
            .find(|l| tag(l) == Some("layer"))
            .and_then(|l| l.children())
            .into_iter()
            .flatten()
            .filter_map(|n| Some((n.id, tag(n)?.parse().ok()?)))
            .collect()
    }

    /// The existing artboard owning managed marks containing `id`, including the marks group
    /// itself. Descendants move only through that group. Marks whose owner was deleted, or
    /// whose group left the managed layer, are ordinary artwork.
    pub fn screen_print_marks_owner(&self, id: NodeId) -> Option<u32> {
        let owners = self.screen_print_marks_owners();
        self.ancestry(id)?.into_iter().find_map(|id| owners.get(&id).copied()).filter(|owner| self.artboards.iter().any(|a| a.id == *owner))
    }

    /// Put the ruler guide nodes a file holds where ruler guides go: directly in a layer or
    /// sublayer, above its art. A ruler guide below art in a layer moves up to the layer's other
    /// guides, keeping their order. A ruler guide anywhere else (at the top level, in a group or
    /// another object, in opacity-mask art, in a symbol, a graph design or a pattern) is removed.
    /// Returns how many were removed.
    pub fn tidy_ruler_guides(&mut self) -> usize {
        let mut gone = self.layers.len();
        self.layers.retain(|l| !l.is_ruler_guide());
        gone -= self.layers.len();
        for l in &mut self.layers {
            if let Some(found) = untidy(l, &Node::is_ruler_guide) {
                gone += tidy_layer(Arc::make_mut(l), found);
            }
        }
        let others = self
            .symbols
            .iter_mut()
            .map(|s| &mut s.art)
            .chain(self.graph_designs.iter_mut().map(|g| &mut g.art))
            .chain(self.patterns.iter_mut().flat_map(|p| p.art.iter_mut()))
            .chain(self.pattern_edit.iter_mut().filter_map(|pe| pe.original.as_mut()).flat_map(|p| p.art.iter_mut()));
        gone + others.map(Self::drop_ruler_guides).sum::<usize>()
    }

    /// Remove the ruler guides of `art`, the art of a symbol, a graph design or a pattern, which
    /// holds none: those on its layers, in its objects and in its opacity-mask art. Art that is
    /// itself a ruler guide becomes an empty group. Only the nodes holding one are copied. Returns
    /// how many were removed.
    pub fn drop_ruler_guides(art: &mut Arc<Node>) -> usize {
        if art.is_ruler_guide() {
            *art = Arc::new(Node::group(art.id, vec![]));
            1
        } else if let Some(found) = guides_below(art, &Node::is_ruler_guide) {
            drop_guides_below(Arc::make_mut(art), found)
        } else {
            0
        }
    }

    /// Make the saved ruler guides (read from a file: [`Document::guides_to_saved`]'s list) into
    /// [`NodeKind::RulerGuide`] nodes, each at the top of its layer, in list order. A guide on a
    /// layer or sublayer the document has goes on it; one on no layer, or on a layer that is gone,
    /// goes on the top visible, unlocked layer ([`Self::default_layer`]), or on a new "Layer 1"
    /// when there is none. A guide keeps its saved id when no other node, slice or guide has it,
    /// and its name, lock and visibility. The saved list is emptied, so running this again does
    /// nothing. Returns how many guides became nodes.
    pub fn guides_into_nodes(&mut self) -> usize {
        let saved = std::mem::take(&mut self.saved_guides);
        if saved.is_empty() {
            return 0;
        }
        let mut used = HashSet::new();
        self.walk(|n| {
            used.insert(n.id);
        });
        used.extend(self.slices.iter().map(|s| s.id));
        used.extend(self.assets.iter().map(|a| NodeId(a.id)));
        let kept: Vec<Option<NodeId>> = saved.iter().map(|g| g.id.filter(|id| id.0 > 0 && id.0 < MAX_NEXT_ID && used.insert(*id))).collect();
        if let Some(max) = kept.iter().flatten().map(|id| id.0).max() {
            self.raise_next_id(max.saturating_add(1));
        }
        let mut home = None;
        // The guides of each layer, in list order.
        let mut by_layer: BTreeMap<NodeId, Vec<Arc<Node>>> = BTreeMap::new();
        let mut order = vec![];
        for (g, id) in saved.iter().zip(kept) {
            let layer = match g.layer.filter(|l| self.node(*l).is_some_and(Node::is_layer)) {
                Some(l) => l,
                None => match home {
                    Some(h) => h,
                    None => {
                        let h = self.default_layer().unwrap_or_else(|| self.add_layer(None));
                        home = Some(h);
                        h
                    }
                },
            };
            let id = id.unwrap_or_else(|| self.alloc_id());
            let mut n = Node::new(id, guide_kind(g));
            n.name = g.name.clone();
            n.locked = g.locked;
            n.visible = !g.hidden;
            if !by_layer.contains_key(&layer) {
                order.push(layer);
            }
            by_layer.entry(layer).or_default().push(Arc::new(n));
        }
        for layer in order {
            let guides = by_layer.remove(&layer).unwrap_or_default();
            if let Ok(ch) = self.children_mut(Some(layer)) {
                ch.extend(guides);
            }
        }
        saved.len()
    }

    /// Take the ruler guide nodes out of the layers and put them in the saved list, by ascending
    /// id, each naming its layer, after any entries not yet made into nodes: the form a file keeps
    /// them in, readable by versions from before ruler guides were nodes. For saving a copy of
    /// the document; [`Self::guides_into_nodes`] reverses it.
    pub fn guides_to_saved(&mut self) {
        let guides = self.ruler_guides();
        if guides.is_empty() {
            return;
        }
        for l in &mut self.layers {
            if let Some(held) = held_guides(l, &Node::is_ruler_guide) {
                strip_held(Arc::make_mut(l), held);
            }
        }
        self.saved_guides.extend(guides);
    }

    /// Every ruler guide, by ascending id, with the layer or sublayer it is on, its id, name and
    /// its own lock and visibility. A guide's place in this list is its index in the guide
    /// commands.
    pub fn ruler_guides(&self) -> Vec<Guide> {
        if let Some(listed) = self.guide_cache.get(&self.layers) {
            return listed.as_ref().clone();
        }
        fn visit(layer: &Node, out: &mut Vec<Guide>) {
            for c in layer.children().into_iter().flatten() {
                if let Some(g) = guide_of(c, layer.id) {
                    out.push(g);
                } else if c.is_layer() {
                    visit(c, out);
                }
            }
        }
        let mut out = vec![];
        for l in &self.layers {
            visit(l, &mut out);
        }
        out.sort_by_key(|g| g.id);
        self.guide_cache.set(&self.layers, &out);
        out
    }

    /// Ruler guide `id`, as [`Self::ruler_guides`] lists it. None when `id` is not a ruler guide
    /// on a layer.
    pub fn ruler_guide(&self, id: NodeId) -> Option<Guide> {
        let layer = self.parent_of(id)?;
        guide_of(self.node(id)?, layer)
    }

    /// Change ruler guide `id` with `f` (its line, its artboard; the layer, id, name, lock and
    /// visibility fields are not read back). Returns false when `id` is not a ruler guide.
    pub fn edit_ruler_guide(&mut self, id: NodeId, f: impl FnOnce(&mut Guide)) -> bool {
        let Some(mut g) = self.ruler_guide(id) else { return false };
        f(&mut g);
        let Some(n) = self.node_mut(id) else { return false };
        n.kind = guide_kind(&g);
        true
    }

    /// Add ruler guide `g` as a node with a new id at the top of its layer: `g.layer` when the
    /// document has that layer or sublayer, else the top visible, unlocked layer
    /// ([`Self::default_layer`]), or a new "Layer 1" when there is none. Its name, lock and
    /// visibility come from `g`. Returns the new id.
    pub fn add_ruler_guide(&mut self, g: &Guide) -> NodeId {
        let layer = match g.layer.filter(|l| self.node(*l).is_some_and(Node::is_layer)) {
            Some(l) => l,
            None => self.default_layer().unwrap_or_else(|| self.add_layer(None)),
        };
        let id = self.alloc_id();
        let mut n = Node::new(id, guide_kind(g));
        n.name = g.name.clone();
        n.locked = g.locked;
        n.visible = !g.hidden;
        if let Ok(ch) = self.children_mut(Some(layer)) {
            ch.push(Arc::new(n));
        }
        id
    }

    /// The art on `layer`, the temporary layer of opacity-mask, symbol or pattern editing: its
    /// objects without the ruler guides on it and on its sublayers. `None` when no layer has that
    /// id. Only the sublayers that hold a guide are copied.
    pub fn edit_layer_art(&self, layer: NodeId) -> Option<Vec<Arc<Node>>> {
        let mut layer = self.node(layer).filter(|n| n.is_layer())?.clone();
        layer.strip_ruler_guides();
        layer.children().cloned()
    }

    /// Remove node `id`, the temporary layer of opacity-mask, symbol or pattern editing, keeping the
    /// ruler guides on it and on its sublayers: they go to the top of the top visible, unlocked
    /// layer left ([`Self::default_layer`]), or of a new "Layer 1" when no layer is left, where a
    /// saved guide whose layer is gone opens. Returns the removed node, without the guides.
    pub fn remove_edit_layer(&mut self, id: NodeId) -> Result<Arc<Node>, crate::DocError> {
        let mut layer = self.remove(id)?;
        let Some(held) = held_guides(&layer, &Node::is_ruler_guide) else { return Ok(layer) };
        let mut guides = vec![];
        layer.walk(&mut |c| {
            if c.is_ruler_guide() {
                guides.push(Arc::new(c.clone()));
            }
        });
        strip_held(Arc::make_mut(&mut layer), held);
        let home = self.default_layer().unwrap_or_else(|| self.add_layer(None));
        self.children_mut(Some(home))?.extend(guides);
        Ok(layer)
    }

    /// Where ruler guide `g` runs along its line ([`Guide::along`]; the y range of a vertical
    /// guide): across its artboard for an artboard guide (an angled one from where its line enters
    /// the artboard to where it leaves it, and nowhere, from infinity to minus infinity, when it
    /// misses it), None (the whole canvas, edge to edge) for a canvas guide or one whose artboard
    /// is gone.
    pub fn guide_span(&self, g: &Guide) -> Option<(f64, f64)> {
        let r = self.artboards.iter().find(|a| Some(a.id) == g.artboard)?.rect;
        if g.slant().is_none() {
            return Some(if g.vertical { (r.y0, r.y1) } else { (r.x0, r.x1) });
        }
        Some(g.within(r).unwrap_or((f64::INFINITY, f64::NEG_INFINITY)))
    }

    /// The effective span of ruler guide `g` along its line ([`Guide::along`]): across its artboard
    /// for an artboard guide, or for a canvas guide across the document's [`Self::drawing_area`]
    /// ([`Guide::across`]). Returns `None` for a canvas guide on an infinite canvas.
    pub fn guide_effective_span(&self, g: &Guide) -> Option<(f64, f64)> {
        if let Some(span) = self.guide_span(g) {
            return Some(span);
        }
        (!self.canvas.is_infinite()).then(|| g.across(self.drawing_area()))
    }

    /// The line ruler guide `g` stands for as a path: across its artboard for an artboard guide,
    /// across the document's [`Self::drawing_area`] for a canvas guide on a standard or large
    /// canvas, and across the bounds of all the artboards on an infinite canvas. None when there
    /// is no finite span (e.g. an angled artboard guide that misses its artboard, or a canvas
    /// guide on an infinite canvas with no artboards).
    pub fn guide_line(&self, g: &Guide) -> Option<(Point, Point)> {
        let artboards = || self.artboards.iter().map(|a| a.rect).reduce(|a, b| a.union(b));
        let span = self.guide_effective_span(g).or_else(|| artboards().map(|r| g.across(r)));
        let (a, b) = span.filter(|(a, b)| a.is_finite() && b.is_finite())?;
        Some((g.point_at(a), g.point_at(b)))
    }

    /// Returns the endpoints from [`Self::guide_line`] when the segment has finite, nonzero length.
    /// An angled artboard guide must also have corners on both sides of its line, allowing for rounding in the corner offsets.
    pub fn guide_segment(&self, g: &Guide) -> Option<(Point, Point)> {
        let (a, b) = self.guide_line(g)?;
        let length = a.distance(b);
        let segment = (length > 0.0 && length.is_finite()).then_some((a, b))?;
        let artboard = g.artboard.filter(|_| g.slant().is_some()).and_then(|id| self.artboards.iter().find(|artboard| artboard.id == id));
        artboard.is_none_or(|a| g.crosses(a.rect)).then_some(segment)
    }

    /// Returns the line of ruler guide `g` after applying `xf` to two points along its direction.
    /// The first point is the start of [`Self::guide_line`] when available, or `g.point_at(0.0)`.
    /// The points are at least 1 pt apart before the transform. Returns `None` if the transformed
    /// line cannot be represented with finite coordinates.
    pub fn transformed_guide(&self, g: &Guide, xf: Affine) -> Option<GuideTransform> {
        let (a, length) = self.guide_line(g).map_or_else(|| (g.point_at(0.0), 1.0), |(a, b)| (a, a.distance(b).max(1.0)));
        let b = a + length * g.direction();
        let (vertical, pos, angle) = crate::guides::line_through(xf * a, xf * b)?;
        Some(GuideTransform { vertical, pos, angle })
    }

    /// Apply `xf` to the ruler guides selected in `sel`, each as the line [`Self::guide_line`]
    /// gives it. A line that stays vertical or horizontal stays a ruler guide, at its new place. A
    /// line at any other angle stays a ruler guide at that angle with `angled` set to
    /// [`AngledGuides::Ruler`]. With [`AngledGuides::Path`] it becomes a guide path with that line,
    /// on the guide's layer, named as the guide was, with its bounding box transformed from
    /// page-aligned axes ([`crate::orient::transformed_angle`]) when `turn_box`, else square to the
    /// page; `sel` then holds the path as a selected object instead of the guide. A guide that
    /// [`Self::guide_segment`] gives no line for stays a ruler guide at its new place either way.
    /// Guides that cannot be edited ([`Self::guide_editable`]) stay as they are. Returns the ids of
    /// the guide paths it adds, in the order it adds them.
    pub fn transform_ruler_guides(&mut self, sel: &mut Selection, xf: Affine, angled: AngledGuides) -> Vec<NodeId> {
        let mut paths = vec![];
        for id in sel.guides.clone() {
            let Some(g) = self.ruler_guide(id).filter(|g| self.guide_editable(g)) else { continue };
            let Some(GuideTransform { vertical, pos, angle }) = self.transformed_guide(&g, xf) else { continue };
            // A guide with no line to make a path of (an angled artboard guide off its artboard, or
            // touching only a corner of it) stays a ruler guide, at its new place, as with
            // `AngledGuides::Ruler`.
            let path_line = match angled {
                AngledGuides::Path { turn_box } if !vertical && angle != 0.0 => self.guide_segment(&g).map(|(a, b)| (turn_box, xf * a, xf * b)),
                _ => None,
            };
            let Some((turn_box, a, b)) = path_line else {
                self.edit_ruler_guide(id, |g| (g.vertical, g.pos, g.angle) = (vertical, pos, angle));
                continue;
            };
            let Some(layer) = self.parent_of(id) else { continue };
            let path = self.alloc_id();
            let look = crate::Appearance::basic(vectorcraft_color::Paint::None, vectorcraft_color::Paint::None, 0.0);
            let mut n = Node::path(path, craft_geom::shapes::line(a, b), look);
            if let NodeKind::Path { guide, .. } = &mut n.kind {
                *guide = true;
            }
            if turn_box {
                n.bbox_angle = crate::orient::transformed_angle(0.0, xf);
            }
            n.name = g.name.clone();
            if self.insert(Some(layer), usize::MAX, n).is_err() {
                continue;
            }
            self.retain_guides(sel, |g| g.id != Some(id));
            sel.direction_handles = false;
            sel.objects.push(path);
            paths.push(path);
        }
        paths
    }

    /// The ruler guide node `g` names, if this document has it.
    fn guide_node(&self, g: &Guide) -> Option<NodeId> {
        g.id.filter(|id| self.node(*id).is_some_and(Node::is_ruler_guide))
    }

    /// The layer (or sublayer) ruler guide `g` is on, if it is on one this document has.
    fn guide_layer(&self, g: &Guide) -> Option<NodeId> {
        g.layer.filter(|l| self.node(*l).is_some_and(Node::is_layer))
    }

    /// Is ruler guide `g` shown: its node, and the layers it is on, visible? A guide that is not a
    /// node of this document shows unless hidden itself or on a hidden layer.
    pub fn guide_shown(&self, g: &Guide) -> bool {
        match self.guide_node(g) {
            Some(id) => self.is_visible(id),
            None => !g.hidden && self.guide_layer(g).is_none_or(|l| self.is_visible(l)),
        }
    }

    /// Can ruler guide `g` be picked, moved and deleted: shown, and neither it nor its layers
    /// locked?
    pub fn guide_editable(&self, g: &Guide) -> bool {
        match self.guide_node(g) {
            Some(id) => self.is_editable(id),
            None => !g.hidden && !g.locked && self.guide_layer(g).is_none_or(|l| self.is_editable(l)),
        }
    }

    /// The ruler guides directly on layer `layer` (not its sublayers'), by ascending id.
    pub fn guides_on(&self, layer: NodeId) -> Vec<Guide> {
        let mut out: Vec<Guide> = self.children(Some(layer)).into_iter().flatten().filter_map(|c| guide_of(c, layer)).collect();
        out.sort_by_key(|g| g.id);
        out
    }

    /// Does this document qualify as a "Large Canvas" document:
    /// - Not an infinite canvas, AND
    /// - Explicitly marked as [`Self::large_canvas`] (e.g. from an import, user selection, or a
    ///   document whose initial artboards union exceeded [`crate::DRAWING_AREA_SIDE`]), OR
    /// - Any artboard is larger than 16,383 pt ([`crate::DRAWING_AREA_SIDE`]).
    pub fn is_large_canvas(&self) -> bool {
        !self.canvas.is_infinite()
            && (self.large_canvas
                || self.artboards.iter().any(|a| a.rect.width() > crate::DRAWING_AREA_SIDE || a.rect.height() > crate::DRAWING_AREA_SIDE))
    }

    /// The document's drawing area (canvas boundary): a 16,383 pt square (or 163,830 pt in
    /// Large Canvas mode), centered on [`Self::canvas_center`] (or the artboards' center / origin).
    /// On an infinite canvas, returns the full infinite coordinate square `[-MAX_COORD_INFINITE, MAX_COORD_INFINITE]`.
    pub fn drawing_area(&self) -> Rect {
        if self.canvas.is_infinite() {
            let lim = crate::canvas::MAX_COORD_INFINITE;
            return Rect::new(-lim, -lim, lim, lim);
        }
        let half = if self.is_large_canvas() { crate::LARGE_CANVAS_HALF } else { crate::DRAWING_AREA_HALF };
        let center = self.canvas_center.unwrap_or_else(|| self.artboards_center());
        Rect::new(center.x - half, center.y - half, center.x + half, center.y + half)
    }

    /// Does bounding box `r` fall completely off the document's drawing area?
    /// Always `false` on an infinite canvas.
    pub fn falls_off_drawing_area(&self, r: Rect) -> bool {
        !self.canvas.is_infinite() && misses(r, self.drawing_area())
    }

    /// Fast check for whether node `n` falls completely off rectangle `da` (typically
    /// [`Document::drawing_area`]). For paths, avoids measuring Bezier segments whenever any
    /// anchor lies inside `da` or the control-point hull (grown by stroke outset) lies wholly
    /// outside `da`.
    pub fn node_falls_off_rect(n: &Node, da: Rect, symbols: Option<&SymbolBoxes>) -> bool {
        let rect_off = |r: Rect| misses(r, da);
        if let NodeKind::Path { path, .. } = &n.kind {
            let mut any_anchor = false;
            for sp in &path.subpaths {
                for a in &sp.anchors {
                    any_anchor = true;
                    if a.p.x >= da.x0 && a.p.x <= da.x1 && a.p.y >= da.y0 && a.p.y <= da.y1 {
                        return false;
                    }
                }
            }
            if !any_anchor {
                return false;
            }
            if let Some(cb) = path.control_bounds() {
                let o = n.appearance.outset();
                if o.is_finite() && rect_off(cb.inflate(o, o)) {
                    return true;
                }
            }
        }
        let b = match symbols {
            Some(s) => n.visual_bounds_with(s),
            None => n.visual_bounds(),
        };
        b.is_some_and(rect_off)
    }

    /// Does the artboard rectangle `r` fit entirely within the document's drawing area?
    /// Always `true` on an infinite canvas.
    pub fn artboard_fits_drawing_area(&self, r: Rect) -> bool {
        self.canvas.is_infinite() || fits(r, self.drawing_area())
    }

    /// Would any new rectangle in `now` move its artboard from inside the drawing area to outside it?
    /// A move changes both edges on either axis by more than 1e-6 pt. The new sizes determine whether
    /// the drawing area is large ([`Self::is_large_canvas`]). Always `false` on an infinite canvas.
    pub fn moves_artboard_off_drawing_area(&self, now: &[(usize, Rect)]) -> bool {
        if self.canvas.is_infinite() {
            return false;
        }
        let new_rect = |i: usize, a: &crate::Artboard| now.iter().rev().find(|(at, _)| *at == i).map_or(a.rect, |(_, r)| *r);
        let is_long = |r: Rect| r.width().max(r.height()) > crate::DRAWING_AREA_SIDE;
        let large = self.large_canvas || self.artboards.iter().enumerate().any(|(i, a)| is_long(new_rect(i, a)));
        let half = if large { crate::LARGE_CANVAS_HALF } else { crate::DRAWING_AREA_HALF };
        let before = self.drawing_area();
        let after = Rect::from_center_size(before.center(), (2.0 * half, 2.0 * half));
        now.iter().any(|(i, r)| {
            self.artboards.get(*i).is_some_and(|a| {
                let moved_x = (r.x0 - a.rect.x0).abs() > 1e-6 && (r.x1 - a.rect.x1).abs() > 1e-6;
                let moved_y = (r.y0 - a.rect.y0).abs() > 1e-6 && (r.y1 - a.rect.y1).abs() > 1e-6;
                (moved_x || moved_y) && fits(a.rect, before) && !fits(*r, after)
            })
        })
    }

    /// The bounding box of ruler guide `g`:
    /// - For an artboard guide, its span across that artboard.
    /// - For a canvas guide, its span across the document's [`Document::drawing_area`] (or
    ///   across the artboards on an infinite canvas).
    pub fn guide_bounds(&self, g: &Guide) -> Rect {
        if let Some((a, b)) = self.guide_line(g) {
            return Rect::from_points(a, b);
        }
        let da = self.drawing_area();
        if g.vertical { Rect::new(g.pos, da.y0, g.pos, da.y1) } else { Rect::new(da.x0, g.pos, da.x1, g.pos) }
    }

    /// The length of ruler guide `g`:
    /// - For an artboard guide, the length of its segment across that artboard.
    /// - For a canvas guide, its length across the document's [`Document::drawing_area`].
    pub fn guide_length(&self, g: &Guide) -> f64 {
        if let Some((a, b)) = self.guide_line(g) {
            return a.distance(b);
        }
        let b = self.guide_bounds(g);
        if g.vertical { b.height() } else { b.width() }
    }

    /// Does ruler guide `g` run past `p` (up to `tol` beyond its ends)?
    pub fn guide_passes(&self, g: &Guide, p: Point, tol: f64) -> bool {
        let along = g.along(p);
        self.guide_effective_span(g).is_none_or(|(a, b)| along >= a - tol && along <= b + tol)
    }

    /// Keep the ruler guides `keep` accepts, deleting the others; `sel` forgets the deleted ones
    /// (the selected art stays selected). Returns how many went.
    pub fn retain_guides(&mut self, sel: &mut Selection, keep: impl Fn(&Guide) -> bool) -> usize {
        let gone: HashSet<NodeId> = self.ruler_guides().into_iter().filter(|g| !keep(g)).filter_map(|g| g.id).collect();
        if gone.is_empty() {
            return 0;
        }
        let pick = |n: &Node| n.is_ruler_guide() && gone.contains(&n.id);
        for l in &mut self.layers {
            if let Some(held) = held_guides(l, &pick) {
                strip_held(Arc::make_mut(l), held);
            }
        }
        sel.guides.retain(|id| !gone.contains(id));
        if sel.key_guide.is_some_and(|k| gone.contains(&k)) {
            sel.key_guide = None;
        }
        gone.len()
    }

    /// Change the line of every ruler guide on artboard `id` with `f` (whether it is vertical, its
    /// position, its angle).
    fn edit_artboard_guides(&mut self, id: u32, f: &mut impl FnMut(&mut bool, &mut f64, &mut f64)) {
        let pick = |n: &Node| matches!(n.kind, NodeKind::RulerGuide { artboard: Some(a), .. } if a == id);
        for l in &mut self.layers {
            if let Some(held) = held_guides(l, &pick) {
                map_held(Arc::make_mut(l), held, f);
            }
        }
    }

    /// Move the guides of artboard `id` by `d` (along with their artboard).
    pub fn move_artboard_guides(&mut self, id: u32, d: Vec2) {
        self.edit_artboard_guides(id, &mut |vertical, pos, angle| *pos += crate::guides::normal(*vertical, *angle).dot(d));
    }

    /// Map the guides of artboard `id` through `xf`, an axis-aligned scale and move (Scale Artwork
    /// with Artboard). An angled guide keeps running through the points it ran through, mapped.
    pub fn map_artboard_guides(&mut self, id: u32, xf: Affine) {
        self.edit_artboard_guides(id, &mut |vertical, pos, angle| {
            if crate::guides::slant(*vertical, *angle).is_none() {
                *pos = if *vertical { (xf * Point::new(*pos, 0.0)).x } else { (xf * Point::new(0.0, *pos)).y };
                return;
            }
            let g = Guide { angle: *angle, ..Guide::new(*vertical, *pos) };
            if let Some(line) = crate::guides::line_through(xf * g.point_at(0.0), xf * g.point_at(1.0)) {
                (*vertical, *pos, *angle) = line;
            }
        });
    }

    /// Copy the guides of artboard `from` onto artboard `to`, `d` away (with a copy of their
    /// artboard), each on its guide's layer with a new id.
    pub fn copy_artboard_guides(&mut self, from: u32, to: u32, d: Vec2) {
        let copies: Vec<Guide> =
            self.ruler_guides().into_iter().filter(|g| g.artboard == Some(from)).map(|g| Guide { artboard: Some(to), ..g.moved(d) }).collect();
        for g in &copies {
            self.add_ruler_guide(g);
        }
    }

    /// An id for a new artboard: one no artboard has, above the ids given out before and the ids of
    /// the artboards deleted from the document ([`Document::retired_artboard_id`]). The id counts
    /// as given out, so an artboard made after an undo does not take the id of one the undo took
    /// away.
    pub fn next_artboard_id(&self) -> u32 {
        let id = free_id(self.artboards.iter().map(|a| a.id).chain([self.retired_artboard_id.get()]));
        self.retired_artboard_id.raise(id);
        id
    }

    /// [`Document::next_artboard_id`] when `top` is the highest id the artboards have (`None`: there
    /// are none). It reads no artboard unless that id is `u32::MAX`, so a caller that adds many
    /// artboards and keeps `top` up to date gets each id in constant time.
    pub fn next_artboard_id_above(&self, top: Option<u32>) -> u32 {
        match top.unwrap_or(0).max(self.retired_artboard_id.get()).checked_add(1) {
            Some(id) => {
                self.retired_artboard_id.raise(id);
                id
            }
            None => self.next_artboard_id(),
        }
    }

    /// Record that the artboard with `id` was deleted: no later artboard takes its id.
    pub fn retire_artboard_id(&self, id: u32) {
        self.retired_artboard_id.raise(id);
    }

    pub fn pattern(&self, name: &str) -> Option<&PatternDef> {
        self.patterns.iter().find(|p| p.name == name)
    }

    pub fn pattern_mut(&mut self, name: &str) -> Option<&mut PatternDef> {
        self.patterns.iter_mut().find(|p| p.name == name)
    }
    pub fn symbol(&self, name: &str) -> Option<&Symbol> {
        self.symbols.iter().find(|s| s.name == name)
    }
    /// The names of the patterns this document and `before` don't have alike: added, removed or
    /// changed.
    pub fn changed_patterns(&self, before: &Document) -> std::collections::BTreeSet<String> {
        before.patterns.iter().chain(&self.patterns).map(|p| &p.name).filter(|name| before.pattern(name) != self.pattern(name)).cloned().collect()
    }
    /// The names of the symbols this document and `before` don't have alike.
    pub fn changed_symbols(&self, before: &Document) -> std::collections::BTreeSet<String> {
        before.symbols.iter().chain(&self.symbols).map(|s| &s.name).filter(|name| before.symbol(name) != self.symbol(name)).cloned().collect()
    }

    /// The [`Self::unknown`] key that holds each symbol set's Symbol Set Density, `{set id: density}`.
    /// [`Self::reid`] gives a copy of a set in this document's art the density recorded for its source,
    /// [`Self::carry_set_densities`] gives a pasted set the density recorded for it at Copy, and
    /// [`Self::carry_set_densities_from`] gives a set from a placed file the density the file records for it.
    pub const SYMBOL_SET_DENSITY_KEY: &'static str = "symbolSetDensity";

    /// The Symbol Set Densities recorded for `nodes` and their descendants, opacity masks included, by id.
    pub fn set_densities_of(&self, nodes: &[Node]) -> BTreeMap<NodeId, serde_json::Value> {
        self.set_densities_where(nodes, |_| true)
    }

    /// [`Self::set_densities_of`] for `art` stored in this document, or made of its objects, and not yet on a
    /// layer. The density under the id of an object on a layer is that object's, so a set in `art` with its id
    /// has it only while it is the same set.
    pub fn set_densities_in<'a>(&self, art: impl IntoIterator<Item = &'a Node>) -> BTreeMap<NodeId, serde_json::Value> {
        self.set_densities_where(art, |n| self.node(n.id).is_none_or(|on_layer| same_set(on_layer, n)))
    }

    /// [`Self::set_densities_in`] for `art` given for a brush, which can be art that no command made: a set with
    /// the id of one on a layer has its density only while it holds instances of the same symbols too.
    pub fn set_densities_for_brush(&self, art: &Node) -> BTreeMap<NodeId, serde_json::Value> {
        let has_own = |n: &Node| self.node(n.id).is_none_or(|on_layer| same_set(on_layer, n) && set_members(on_layer) == set_members(n));
        self.set_densities_where([art], has_own)
    }

    fn set_densities_where<'a>(
        &self,
        art: impl IntoIterator<Item = &'a Node>,
        has_own: impl Fn(&Node) -> bool,
    ) -> BTreeMap<NodeId, serde_json::Value> {
        let Some(serde_json::Value::Object(record)) = self.unknown.get(Self::SYMBOL_SET_DENSITY_KEY) else { return Default::default() };
        let mut out = BTreeMap::new();
        let mut masks = HashSet::new();
        for n in art {
            crate::swatches::walk_with_masks_once(n, &mut masks, &mut |n| {
                if let Some(v) = record.get(&n.id.0.to_string())
                    && has_own(n)
                {
                    out.insert(n.id, v.clone());
                }
            });
        }
        out
    }

    /// Record `densities`, by set id. A set that has a density keeps it.
    pub fn add_set_densities(&mut self, densities: BTreeMap<NodeId, serde_json::Value>) {
        if densities.is_empty() {
            return;
        }
        if let serde_json::Value::Object(record) =
            self.unknown.entry(Self::SYMBOL_SET_DENSITY_KEY).or_insert_with(|| serde_json::Value::Object(Default::default()))
        {
            for (set, density) in densities {
                record.entry(set.0.to_string()).or_insert(density);
            }
        }
    }

    /// Raises the id counter above the ids `held`, which art keeps that this document is about to store, so that
    /// none of the next `count` ids is one of them. An id in the upper half of the range is only skipped when it
    /// is among those, since raising the counter above it could leave the document no ids. Returns false, with
    /// the counter as it was, when the document has too few ids left.
    fn skip_ids(&mut self, held: &BTreeSet<u64>, count: u64) -> bool {
        let highest = held.range(..MAX_NEXT_ID / 2).next_back().map_or(0, |id| id.saturating_add(1));
        let mut next = self.peek_next_id().max(highest);
        for &id in held.range(next..) {
            if id - next >= count {
                break;
            }
            next = id.saturating_add(1);
        }
        let fits = next.saturating_add(count) <= MAX_NEXT_ID;
        if fits {
            self.raise_next_id(next);
        }
        fits
    }

    /// `art`, which this document is about to store with the ids of the art it was made from, with new ids for
    /// its symbol sets, those in opacity masks included. Each set gets the density that `densities` holds under
    /// its old id, or none. The other objects keep their ids, and so does a set in a key of a blend whose random
    /// Transform effects take their values from the ids ([`Self::renumber_borrowed`]). That set gets its density
    /// only while its id is free here ([`Self::add_kept_set_densities`]). `None` when `art` has no symbol set
    /// or the document has too few ids left.
    pub fn with_own_symbol_sets(&mut self, art: &Node, densities: &BTreeMap<NodeId, serde_json::Value>) -> Option<Node> {
        let mut sets = HashSet::new();
        let mut held = BTreeSet::new();
        crate::swatches::walk_with_masks_once(art, &mut HashSet::new(), &mut |n| {
            held.insert(n.id.0);
            if is_symbol_set(n) {
                sets.insert(n.id);
            }
        });
        if sets.is_empty() {
            return None;
        }
        // The new ids differ from those that the other objects of `art` keep. A set in a mask that objects
        // share gets an id for each of them.
        let mut count = 0;
        crate::swatches::walk_with_masks(art, &mut |n| count += u64::from(is_symbol_set(n)));
        if !self.skip_ids(&held, count) {
            return None;
        }
        let mut own = art.clone();
        let renamed = self.renumber_borrowed(&mut own, |id| sets.contains(&id));
        self.add_set_densities(renamed.into_iter().filter_map(|(old, new)| Some((new, densities.get(&old)?.clone()))).collect());
        self.add_kept_set_densities(&own, &sets, densities);
        Some(own)
    }

    /// Records `densities` for the symbol sets in `art` that still have one of the ids `kept`. One id cannot
    /// hold two densities. A set gets none if its id already has a density or is used by another object in
    /// this document's art, also a set of other symbols, or by a symbol set in its stored brushes.
    fn add_kept_set_densities(&mut self, art: &Node, kept: &HashSet<NodeId>, densities: &BTreeMap<NodeId, serde_json::Value>) {
        let mut sets: HashMap<NodeId, &Node> = HashMap::new();
        crate::swatches::walk_with_masks_once(art, &mut HashSet::new(), &mut |n| {
            if is_symbol_set(n) && kept.contains(&n.id) && densities.contains_key(&n.id) {
                sets.entry(n.id).or_insert(n);
            }
        });
        if sets.is_empty() {
            return;
        }
        let mut masks = HashSet::new();
        for root in self.art_roots() {
            crate::swatches::walk_with_masks_once(root, &mut masks, &mut |n| {
                if sets.get(&n.id).is_some_and(|set| !same_set(n, set) || set_members(n) != set_members(set)) {
                    sets.remove(&n.id);
                }
            });
        }
        if let Some(brushes) = self.unknown.get("brushes") {
            walk_json_symbol_set_ids(brushes, &mut |id| {
                sets.remove(&NodeId(id));
            });
        }
        self.add_set_densities(sets.into_keys().filter_map(|id| Some((id, densities.get(&id)?.clone()))).collect());
    }

    /// The Symbol Set Densities of the symbol sets that `graph` draws from its designs, by their ids in the
    /// graph, which records none for them ([`Self::reid_redrawn`]). Each has the density of the set in a design
    /// with the same instances, as far apart ([`spaced_alike`]), and none when designs have such sets of
    /// different densities.
    pub fn graph_set_densities(&self, graph: &Node) -> BTreeMap<NodeId, serde_json::Value> {
        let mut out = BTreeMap::new();
        let Some(data) = graph.extras().graph.as_deref() else { return out };
        let names: HashSet<&str> = data.design_names().collect();
        let designs: Vec<&Node> = self.graph_designs.iter().filter(|g| names.contains(g.name.as_str())).map(|g| &*g.art).collect();
        let densities = self.set_densities_in(designs.iter().copied());
        if densities.is_empty() {
            return out;
        }
        let mut sets: HashMap<SetMembers<'_>, SetsByDensity<'_>> = HashMap::new();
        let mut masks = HashSet::new();
        for design in designs {
            crate::swatches::walk_with_masks_once(design, &mut masks, &mut |n| {
                if is_symbol_set(n) {
                    let density = densities.get(&n.id);
                    let alike = sets.entry(set_members(n)).or_default();
                    alike.entry(density.map(density_text)).or_insert_with(|| (density, vec![])).1.push(n);
                }
            });
        }
        crate::swatches::walk_with_masks_once(graph, &mut HashSet::new(), &mut |n| {
            if !is_symbol_set(n) {
                return;
            }
            let Some(alike) = sets.get(&set_members(n)) else { return };
            // The first match settles a density, so the other sets of that density are not compared.
            let mut found = alike.values().filter(|(_, sets)| sets.iter().any(|set| spaced_alike(set, n))).map(|(density, _)| *density);
            if let (Some(Some(density)), None) = (found.next(), found.next()) {
                out.insert(n.id, density.clone());
            }
        });
        out
    }

    /// Whether the symbol sets in the first of each of `pairs`, art stored in this document, have the Symbol Set
    /// Densities of the sets at the same places in the second, which is the same art whatever ids it has.
    /// `densities` holds those by id. A set without a density is like another without one only. Opacity masks
    /// are included. The sets that a graph draws are left out, since they take the densities of its designs.
    pub fn has_set_densities<'a>(
        &self,
        pairs: impl IntoIterator<Item = (&'a Node, &'a Node)>,
        densities: &BTreeMap<NodeId, serde_json::Value>,
    ) -> bool {
        let mut left: Vec<(&Node, &Node)> = pairs.into_iter().collect();
        let own = self.set_densities_in(left.iter().map(|(n, _)| *n));
        if own.is_empty() && densities.is_empty() {
            return true;
        }
        let mut masks = HashSet::new();
        while let Some((a, b)) = left.pop() {
            if is_symbol_set(a) && own.get(&a.id).map(density_text) != densities.get(&b.id).map(density_text) {
                return false;
            }
            if let (Some(a), Some(b)) = (a.extras().mask.as_deref(), b.extras().mask.as_deref())
                && masks.insert((Arc::as_ptr(&a.art), Arc::as_ptr(&b.art)))
            {
                left.push((&*a.art, &*b.art));
            }
            if a.extras().graph.is_none()
                && let (Some(a), Some(b)) = (a.children(), b.children())
            {
                left.extend(a.iter().zip(b).map(|(a, b)| (&**a, &**b)));
            }
        }
        true
    }

    /// [`Self::carry_set_densities`] for `copy`, a copy of art `source` of `src`, with the densities that
    /// `src` records.
    pub fn carry_set_densities_from(&mut self, src: &Document, source: &Node, copy: &Node) {
        self.carry_set_densities(source, copy, &src.set_densities_of(std::slice::from_ref(source)));
    }

    /// The Symbol Set Densities that copies of `parts` and of what they hold, opacity masks included, take
    /// from this document: those recorded for the sets that its art holds too ([`same_set`]). An object on a
    /// layer goes before stored art with its id, which a symbol pasted from another document can have. One
    /// walk through the stored art looks for all of the sets.
    fn densities_to_copy<'a>(&self, parts: impl Iterator<Item = &'a Node>) -> SourceDensities {
        let mut found = SourceDensities::new();
        let record = match self.unknown.get(Self::SYMBOL_SET_DENSITY_KEY) {
            Some(serde_json::Value::Object(record)) if !record.is_empty() => record,
            _ => return found,
        };
        // The sets to look for in stored art, by id.
        let mut wanted: HashMap<NodeId, Vec<(&'a Node, &serde_json::Value)>> = HashMap::new();
        let mut masks = HashSet::new();
        let mut left: Vec<&'a Node> = parts.collect();
        while let Some(set) = left.pop() {
            if let Some(density) = record.get(&set.id.0.to_string()) {
                match self.node(set.id) {
                    Some(n) if same_set(n, set) => {
                        found.insert(set, density.clone());
                    }
                    Some(_) => {}
                    None => wanted.entry(set.id).or_default().push((set, density)),
                }
            }
            push_held(set, &mut masks, &mut left);
        }
        // Copies of a symbol's art are the most common, so the layers, which only hold these sets in
        // opacity masks, come last. The parts can share their masks with this art.
        masks.clear();
        for art in self.art_roots().skip(self.layers.len()).chain(self.layers.iter()) {
            let mut left: Vec<&Node> = vec![&**art];
            while let Some(n) = left.pop() {
                if wanted.is_empty() {
                    return found;
                }
                if let Some(sets) = wanted.get_mut(&n.id) {
                    for (set, density) in sets.extract_if(.., |(set, _)| same_set(n, set)) {
                        found.insert(set, density.clone());
                    }
                    if sets.is_empty() {
                        wanted.remove(&n.id);
                    }
                }
                push_held(n, &mut masks, &mut left);
            }
        }
        found
    }

    /// Give `copy`, a [`Self::reid`] copy, the id `id` of the symbol instance it replaces. The Symbol Set
    /// Density recorded for the copy goes to `id`, unless a layer holds another kind of object with that id,
    /// whose record stays.
    pub fn take_instance_id(&mut self, copy: &mut Node, id: NodeId) {
        let old = std::mem::replace(&mut copy.id, id);
        if old == id {
            return;
        }
        let Some(serde_json::Value::Object(record)) = self.unknown.get_mut(Self::SYMBOL_SET_DENSITY_KEY) else { return };
        let Some(density) = record.remove(&old.0.to_string()) else { return };
        if self.node(id).is_none_or(|n| matches!(n.kind, NodeKind::SymbolInstance { .. }))
            && let Some(serde_json::Value::Object(record)) = self.unknown.get_mut(Self::SYMBOL_SET_DENSITY_KEY)
        {
            record.insert(id.0.to_string(), density);
        }
    }

    /// Record for `copy`, a [`Self::reid`] copy of `source`, and its descendants, opacity masks
    /// included, the Symbol Set Densities that `densities` holds for `source` and its descendants, and
    /// none for those it holds none for (whatever [`Self::reid`] recorded).
    pub fn carry_set_densities(&mut self, source: &Node, copy: &Node, densities: &std::collections::BTreeMap<NodeId, serde_json::Value>) {
        if densities.is_empty() && !self.unknown.contains_key(Self::SYMBOL_SET_DENSITY_KEY) {
            return;
        }
        each_copied(source, copy, |s, c| match densities.get(&s.id) {
            Some(v) => {
                if let serde_json::Value::Object(m) =
                    self.unknown.entry(Self::SYMBOL_SET_DENSITY_KEY).or_insert_with(|| serde_json::Value::Object(Default::default()))
                {
                    m.insert(c.id.0.to_string(), v.clone());
                }
            }
            None => {
                if let Some(serde_json::Value::Object(m)) = self.unknown.get_mut(Self::SYMBOL_SET_DENSITY_KEY) {
                    m.remove(&c.id.0.to_string());
                }
            }
        });
    }

    /// What `reid` makes of `art`: a copy with new ids and the same tree. `art` is not in the document yet, and
    /// a command gave the objects in it with ids from `first` on their ids, `first` being what
    /// [`Self::peek_next_id`] was before. [`Self::reid`] does not find the symbol sets among those in the
    /// document, so their copies get the Symbol Set Densities recorded for them here.
    pub fn reid_made(&mut self, first: u64, art: Node, reid: impl FnOnce(&mut Self, Node) -> Node) -> Node {
        let made = first..self.peek_next_id();
        let densities = self.set_densities_where([&art], |n| made.contains(&n.id.0));
        if densities.is_empty() {
            return reid(self, art);
        }
        let copy = reid(self, art.clone());
        let mut copied = BTreeMap::new();
        each_copied(&art, &copy, |s, c| {
            if let Some(density) = densities.get(&s.id) {
                copied.insert(c.id, density.clone());
            }
        });
        self.add_set_densities(copied);
        copy
    }

    /// What `reid` makes of `art`, drawn from the live object `source` of this document or of art made for it:
    /// a copy with new ids and the same tree. `art` can hold an object of `source` more than once, under the id
    /// it has there. Each copy of a symbol set of `source`, spaced as that one is ([`same_set`]), gets the
    /// Symbol Set Density recorded for it ([`Self::set_densities_in`]).
    pub fn reid_placed_copies(&mut self, source: &Node, art: Node, reid: impl FnOnce(&mut Self, Node) -> Node) -> Node {
        let densities = self.set_densities_in([source]);
        if densities.is_empty() {
            return reid(self, art);
        }
        let mut sets: HashMap<NodeId, &Node> = HashMap::new();
        crate::swatches::walk_with_masks_once(source, &mut HashSet::new(), &mut |n| {
            if densities.contains_key(&n.id) {
                sets.entry(n.id).or_insert(n);
            }
        });
        let copy = reid(self, art.clone());
        let mut copied = BTreeMap::new();
        each_copied(&art, &copy, |drawn, c| {
            if drawn.id != c.id
                && let Some(density) = densities.get(&drawn.id)
                && sets.get(&drawn.id).is_some_and(|set| same_set(set, drawn))
            {
                copied.insert(c.id, density.clone());
            }
        });
        self.add_set_densities(copied);
        copy
    }

    /// Copy related artwork with fresh IDs, retaining only connector targets inside the copy.
    /// Ordinary `reid` deliberately drops bindings when copying unrelated artwork.
    pub fn reid_connector_parts(&mut self, parts: &[Arc<Node>]) -> Vec<Node> {
        let densities = self.densities_to_copy(parts.iter().map(|part| &**part));
        self.reid_parts_with(parts, &densities)
    }

    /// [`Self::reid_connector_parts`] for objects that are copied onto a layer: a dimension also keeps its
    /// link when everything it measures is copied with it, and measures the copies. It takes up the link in
    /// the refresh at the end of the edit, after the copy is placed.
    pub fn reid_linked_parts(&mut self, parts: &[Arc<Node>]) -> Vec<Node> {
        let mut copies = self.reid_connector_parts(parts);
        let mut measured = false;
        parts.iter().for_each(|part| part.walk(&mut |n| measured |= n.extras().dimension.as_ref().is_some_and(|d| d.source.is_some())));
        if measured {
            let renamed = copied_ids(parts, &copies);
            parts.iter().zip(&mut copies).for_each(|(part, copy)| restore_measured(self, parts, part, copy, &renamed));
        }
        copies
    }

    /// [`Self::reid_connector_parts`] with the Symbol Set Densities that the copies take.
    fn reid_parts_with(&mut self, parts: &[Arc<Node>], densities: &SourceDensities) -> Vec<Node> {
        let mut copies: Vec<_> = parts.iter().map(|part| self.reid_with(part, densities)).collect();
        self.restore_copied_connectors(parts, &mut copies, false);
        copies
    }

    /// Fresh-ID copies of `placed`, which holds one copy or more of `parts`, each with a node for every
    /// part. The connectors in each copy are attached to its own objects, whatever IDs `placed` has: one that
    /// `parts` has is attached as there, and one made in the placed copy, as brush art is, as in that copy.
    pub fn reid_placed_parts(&mut self, parts: &[Arc<Node>], placed: Vec<Node>) -> Vec<Node> {
        let count = parts.len().max(1);
        let placed: Vec<_> = placed.into_iter().map(Arc::new).collect();
        let mut copies = Vec::with_capacity(placed.len());
        for sources in placed.chunks(count) {
            let mut copy = self.reid_connector_parts(sources);
            self.restore_copied_connectors(parts, &mut copy, false);
            parts.iter().zip(&mut copy).for_each(|(part, copy)| self.restore_mask_connectors(part, copy));
            copies.append(&mut copy);
        }
        copies
    }

    /// Attaches the connectors in the opacity-mask art of `copy` and of everything in it to the objects of
    /// that art, as `source`, the same tree, has them ([`Self::release_moved_connector_ends`]).
    fn restore_mask_connectors(&mut self, source: &Node, copy: &mut Node) {
        if let Some(from) = source.extras().mask.as_deref()
            && let Some(mask) = copy.extras_if_any().and_then(|extras| extras.mask.as_deref_mut())
        {
            let art = Arc::make_mut(&mut mask.art);
            self.restore_drawn_connectors(Node::clone(&from.art), art);
            self.release_moved_connector_ends(art);
            self.restore_mask_connectors(&from.art, art);
        }
        if let (Some(from), Some(to)) = (source.children(), copy.children_mut()) {
            for (from, to) in from.iter().zip(to) {
                self.restore_mask_connectors(from, Arc::make_mut(to));
            }
        }
    }

    /// Give drawn art fresh IDs, with `id` for its root ([`Self::reid_drawn`]).
    pub fn reid_drawn_with_connectors(&mut self, art: Node, id: NodeId) -> Node {
        self.drawn_copy(art, Some(id))
    }

    /// Give drawn art fresh IDs, resolving repeated connector targets within their groups. An end that is
    /// not at its port is detached ([`Self::release_moved_connector_ends`]).
    pub fn reid_drawn(&mut self, art: Node) -> Node {
        self.drawn_copy(art, None)
    }

    /// [`Self::reid_drawn`] for art that is drawn again at each change, as the marks of a graph are. The
    /// symbol sets in the copy get no Symbol Set Density, so the document's record does not grow with
    /// each redraw. [`Self::graph_set_densities`] gives those of a graph.
    pub fn reid_redrawn(&mut self, art: Node) -> Node {
        if self.set_densities_of(std::slice::from_ref(&art)).is_empty() {
            return self.reid_drawn(art);
        }
        let densities = self.unknown.get_mut(Self::SYMBOL_SET_DENSITY_KEY).map(std::mem::take);
        let copy = self.reid_drawn(art);
        if let (Some(densities), Some(record)) = (densities, self.unknown.get_mut(Self::SYMBOL_SET_DENSITY_KEY)) {
            *record = densities;
        }
        copy
    }

    /// Restores a drawn copy's connectors from a source with the same tree structure, pairing nodes
    /// by position and using the copy's IDs for the targets.
    pub fn restore_drawn_connectors(&mut self, source: Node, copy: &mut Node) {
        self.restore_copied_connectors(&[Arc::new(source)], std::slice::from_mut(copy), true);
    }

    fn drawn_copy(&mut self, art: Node, id: Option<NodeId>) -> Node {
        let mut copy = self.reid(&art);
        copy.id = id.unwrap_or(copy.id);
        self.restore_drawn_connectors(art, &mut copy);
        self.release_moved_connector_ends(&mut copy);
        copy
    }

    /// Runs `rename`, which gives nodes of `art` new IDs and keeps the shape of its tree, and points the
    /// connectors in `art` at the new IDs of the objects they are attached to. Where an ID was repeated,
    /// a connector stays attached to the one in the smallest group that holds both. Connectors in
    /// opacity-mask art stay as `rename` leaves them.
    pub fn with_connectors_kept(&mut self, art: &mut Node, rename: impl FnOnce(&mut Document, &mut Node)) {
        self.with_scoped_links(art, false, rename);
    }

    /// [`Self::with_connectors_kept`] that also points the linked dimensions in `art` at the new IDs of
    /// the objects they measure, by the same rule. A dimension that finds no such object measures the
    /// first one with the ID.
    pub(crate) fn with_links_kept(&mut self, art: &mut Node, rename: impl FnOnce(&mut Document, &mut Node)) {
        self.with_scoped_links(art, true, rename);
    }

    fn with_scoped_links(&mut self, art: &mut Node, dimensions: bool, rename: impl FnOnce(&mut Document, &mut Node)) {
        let (mut connected, mut measured) = (false, false);
        art.walk(&mut |n| {
            let extras = n.extras();
            connected |= extras.connector.is_some();
            measured |= dimensions && extras.dimension.as_ref().is_some_and(|d| d.source.is_some());
        });
        let before = (connected || measured).then(|| art.clone());
        rename(self, art);
        if let Some(before) = before {
            let mut scopes = ConnectorScopes { dimensions, ..Default::default() };
            scopes.index(&before, art);
            scopes.follow(&before, art);
            self.connectors |= connected;
        }
    }

    fn restore_copied_connectors(&mut self, parts: &[Arc<Node>], copies: &mut [Node], drawn: bool) {
        let mut linked = false;
        parts.iter().for_each(|part| part.walk(&mut |n| linked |= n.extras().connector.is_some()));
        if !linked {
            return;
        }
        let renamed = copied_ids(parts, copies);
        if drawn && renamed.values().any(Option::is_none) {
            for (source, copy) in parts.iter().zip(copies) {
                let mut scopes = ConnectorScopes::default();
                scopes.index(source, copy);
                self.connectors |= scopes.restore(source, copy);
            }
            return;
        }
        for (source, copy) in parts.iter().zip(copies) {
            self.connectors |= restore_unique_connectors(source, copy, &renamed);
        }
    }

    /// Copy one artwork tree, preserving connector bindings within that tree.
    pub fn reid_with_connectors(&mut self, node: &Node) -> Node {
        // A one-element input always produces one copy.
        self.reid_connector_parts(&[Arc::new(node.clone())]).pop().unwrap_or_else(|| self.reid(node))
    }

    /// [`Self::reid_with_connectors`] for art that a symbol or an opacity mask stores, or that is copied
    /// from one to another. A frame of threaded type stays as it is there: its first paragraph goes on from the
    /// frame before ([`crate::TextObject::first_para_continues`]), as its list numbers do.
    pub fn reid_stored(&mut self, node: &Node) -> Node {
        let mut copy = self.reid_with_connectors(node);
        keep_continued_paragraphs(node, &mut copy);
        copy
    }

    /// [`Self::reid_connector_parts`] for the art of a symbol, a pattern tile or an opacity mask, on its
    /// way into it or onto the layer where it is edited ([`Self::reid_stored`]).
    pub fn reid_stored_parts(&mut self, parts: &[Arc<Node>]) -> Vec<Node> {
        let mut copies = self.reid_connector_parts(parts);
        parts.iter().zip(&mut copies).for_each(|(part, copy)| keep_continued_paragraphs(part, copy));
        copies
    }

    /// Deep-clone `node` with fresh ids for it and all descendants, its images' own pixels taken
    /// in ([`Self::adopt_pixels`]). A copy of a symbol set keeps the Symbol Set Density recorded for its
    /// source, when the source is this document's set with that id, on a layer or in stored art such as a
    /// symbol's; a node from another document may share the id of an unrelated set here.
    pub fn reid(&mut self, node: &Node) -> Node {
        let densities = self.densities_to_copy(std::iter::once(node));
        self.reid_with(node, &densities)
    }

    /// [`Self::reid`] with the Symbol Set Densities that the copies take.
    fn reid_with(&mut self, node: &Node, densities: &SourceDensities) -> Node {
        let mut n = node.clone();
        self.set_fresh_id(&mut n);
        if node.is_clipping_path() && self.node(node.id) == Some(node) {
            self.clipping_copies.push(n.id);
        }
        if let Some(density) = densities.get(&std::ptr::from_ref(node))
            && let Some(serde_json::Value::Object(m)) = self.unknown.get_mut(Self::SYMBOL_SET_DENSITY_KEY)
        {
            m.insert(n.id.0.to_string(), density.clone());
        }
        if let NodeKind::Image(im) = &mut n.kind {
            self.adopt_image_pixels(im);
        }
        // A copied annotation must never bind its source ids to unrelated art in a different
        // document. Keep the measured geometry; [`Self::reid_linked_parts`] links it to copied art.
        if let Some(e) = n.extras_if_any()
            && let Some(dimension) = &mut e.dimension
        {
            dimension.source = None;
        }
        // The copied curve keeps its appearance. A copied binding could point to an unrelated id.
        if let Some(e) = n.extras_if_any() {
            e.connector = None;
        }
        // Text copied without the path it follows follows none. With its group, the copy of the group
        // points it at the copy of the path.
        if let NodeKind::Text(t) = &mut n.kind {
            t.fitted = None;
        }
        // A copy of a threaded frame is in no thread, so its first paragraph starts in it and its
        // layout caches are dropped. A caller that keeps the copy as an object fills them again.
        if let NodeKind::Text(t) = &mut n.kind
            && t.first_para_continues
        {
            t.set_first_para_continues(false);
            t.cached_bounds = None;
            t.cached_baselines.clear();
            t.cached_ink = None;
            t.cached_fit = None;
        }
        // Opacity-mask art is stored art ([`Self::reid_stored`]): the copy's gets ids of its own.
        if let Some(art) = n.extras().mask.as_ref().map(|m| Arc::clone(&m.art)) {
            // One part always gives one copy.
            let copy = self.reid_parts_with(std::slice::from_ref(&art), densities).pop();
            let mut copy = copy.unwrap_or_else(|| self.reid_with(&art, densities));
            keep_continued_paragraphs(&art, &mut copy);
            let art = Arc::new(copy);
            if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
                m.art = art;
            }
        }
        let on_path = n.extras().objects_on_path.is_some();
        let clip_paint = n.extras().clip_paint_bounds.is_some();
        let mut renamed = std::collections::HashMap::new();
        if let Some(ch) = n.children_mut() {
            let old = std::mem::take(ch);
            *ch = old.iter().map(|c| Arc::new(self.reid_with(c, densities))).collect();
            crate::fitted_text::relink(&old, ch);
            if on_path {
                renamed.extend(old.iter().zip(ch.iter()).map(|(o, c)| (o.id, c.id)));
            }
            if let NodeKind::Blend { children, spec } = &mut n.kind {
                spec.remap_matches(&old, children);
            }
        }
        // A clipping holder's separated paint can sit inside a plain group. The copy's bounds keep
        // naming that paint, so include all ordinary descendants, not only the holder's direct children.
        if clip_paint {
            let mut old = Vec::new();
            let mut new = Vec::new();
            node.walk(&mut |child| old.push(child.id));
            n.walk(&mut |child| new.push(child.id));
            let paint_ids = old.into_iter().zip(new).collect();
            if let Some(bounds) = n.extras_if_any().and_then(|extras| extras.clip_paint_bounds.as_mut()) {
                bounds.rename(&paint_ids);
            }
        }
        // An Objects on Path group names its path and its objects by id: the copy names the copies.
        if let Some(on_path) = n.extras_if_any().and_then(|extras| extras.objects_on_path.as_mut()) {
            on_path.rename(&renamed);
        }
        // An Image Trace object names the objects its trace made by id: the copy names the copies of
        // those objects, and no other object.
        if let Some(made) = node.trace_made() {
            let mut old = vec![];
            node.walk(&mut |d| old.push(d.id));
            let mut new = vec![];
            n.walk(&mut |d| new.push(d.id));
            let copies = old.into_iter().zip(new).skip(1).filter(|(o, _)| made.contains(*o)).map(|(_, c)| c);
            n.set_trace_made(&crate::TraceMade::of(copies));
        }
        n
    }
}

/// Each type object in `copy`, the art `from` with new ids, whose first paragraph goes on from another
/// frame in `from` does so again, with the layout measured there. [`Document::reid`] makes it a story of
/// its own, except in the art of opacity masks.
fn keep_continued_paragraphs(from: &Node, copy: &mut Node) {
    if let (NodeKind::Text(from), NodeKind::Text(copy)) = (&from.kind, &mut copy.kind)
        && from.first_para_continues
    {
        copy.first_para_continues = true;
        copy.first_para_lead = from.first_para_lead;
        copy.cached_bounds = from.cached_bounds;
        copy.cached_baselines.clone_from(&from.cached_baselines);
        copy.cached_ink = from.cached_ink;
        copy.cached_fit = from.cached_fit;
    }
    for (from, copy) in from.children().into_iter().flatten().zip(copy.children_mut().into_iter().flatten()) {
        keep_continued_paragraphs(from, Arc::make_mut(copy));
    }
}

/// The name that makes a group a symbol set ([`is_symbol_set`]).
pub const SYMBOL_SET: &str = "Symbol Set";

/// Whether `n` is a symbol set: the group the Symbol Sprayer sprays instances into.
pub fn is_symbol_set(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { clip: false, .. }) && n.name.as_deref() == Some(SYMBOL_SET)
}

/// `art` with Random off in the Transform effects of its symbol sets, which keep the values they have under
/// their ids: what [`Document::with_own_symbol_sets`] gives apart from the new ids. Stored art is compared with
/// the art it was copied from in this form.
pub fn with_settled_symbol_sets(art: &[Arc<Node>]) -> Vec<Arc<Node>> {
    let (mut sets, mut masks) = (HashSet::new(), HashSet::new());
    for n in art {
        crate::swatches::walk_with_masks_once(n, &mut masks, &mut |n| {
            if is_symbol_set(n) {
                sets.insert(n.id);
            }
        });
    }
    let mut art = art.to_vec();
    if !sets.is_empty() {
        for n in &mut art {
            crate::random_transform::settle_where(Arc::make_mut(n), &|id| sets.contains(&id));
        }
    }
    art
}

/// Calls `f` with `source` and its copy `copy`, and with each object in `source`, opacity masks included, and
/// its copy.
fn each_copied(source: &Node, copy: &Node, mut f: impl FnMut(&Node, &Node)) {
    let mut pairs = vec![(source, copy)];
    while let Some((s, c)) = pairs.pop() {
        f(s, c);
        if let (Some(sc), Some(cc)) = (s.children(), c.children()) {
            pairs.extend(sc.iter().zip(cc.iter()).map(|(a, b)| (&**a, &**b)));
        }
        if let (Some(sm), Some(cm)) = (&s.extras().mask, &c.extras().mask) {
            pairs.push((&*sm.art, &*cm.art));
        }
    }
}

/// The Symbol Set Densities that copies take, by the node that is copied ([`Document::densities_to_copy`]).
type SourceDensities = HashMap<*const Node, serde_json::Value>;

/// Adds the children of `n` and the art of its opacity mask to `left`. `masks` holds the masks added so
/// far, which objects can share.
fn push_held<'a>(n: &'a Node, masks: &mut HashSet<*const Node>, left: &mut Vec<&'a Node>) {
    if let Some(mask) = n.extras().mask.as_deref()
        && masks.insert(Arc::as_ptr(&mask.art))
    {
        left.push(&mask.art);
    }
    left.extend(n.children().into_iter().flatten().map(|c| &**c));
}

/// Is `n` the symbol set `set`: a group of its id and name with the same objects in it, as far apart
/// ([`spaced_alike`])? They can be painted otherwise.
fn same_set(n: &Node, set: &Node) -> bool {
    fn ids(n: &Node) -> impl Iterator<Item = NodeId> {
        n.children().into_iter().flatten().map(|c| c.id)
    }
    n.id == set.id
        && n.name == set.name
        && std::mem::discriminant(&n.kind) == std::mem::discriminant(&set.kind)
        && ids(n).eq(ids(set))
        && (n == set || spaced_alike(n, set))
}

/// Runs `f` on the numeric `id` of each JSON object in `value` named `SYMBOL_SET`.
fn walk_json_symbol_set_ids(value: &serde_json::Value, f: &mut dyn FnMut(u64)) {
    match value {
        serde_json::Value::Array(items) => items.iter().for_each(|item| walk_json_symbol_set_ids(item, f)),
        serde_json::Value::Object(fields) => {
            if fields.get("name").and_then(serde_json::Value::as_str) == Some(SYMBOL_SET)
                && let Some(id) = fields.get("id").and_then(serde_json::Value::as_u64)
            {
                f(id);
            }
            fields.values().for_each(|field| walk_json_symbol_set_ids(field, f));
        }
        _ => {}
    }
}

/// The kinds of the objects in a symbol set in order, with the symbols of the instances ([`set_members`]).
type SetMembers<'a> = Vec<(std::mem::Discriminant<NodeKind>, Option<&'a str>)>;

/// A recorded density as text to compare it by: the same for `2` and `2.0`.
fn density_text(density: &serde_json::Value) -> String {
    density.as_f64().map_or_else(|| density.to_string(), |number| number.to_string())
}

/// Symbol sets by the density recorded for them ([`density_text`]).
type SetsByDensity<'a> = BTreeMap<Option<String>, (Option<&'a serde_json::Value>, Vec<&'a Node>)>;

/// What two sets have in common that hold instances of the same symbols in the same order, whatever ids they
/// have and however far apart the instances are.
fn set_members(set: &Node) -> SetMembers<'_> {
    let mut members = vec![];
    for n in set.children().into_iter().flatten() {
        let symbol = if let NodeKind::SymbolInstance { symbol, .. } = &n.kind { Some(symbol.as_str()) } else { None };
        members.push((std::mem::discriminant(&n.kind), symbol));
    }
    members
}

#[cfg(test)]
thread_local! {
    /// How many pairs of sets [`spaced_alike`] compared on this thread.
    pub(crate) static SPACINGS_COMPARED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Are the symbol instances in `a` placed as those in `b`, apart from one transform of them all? A set
/// packed at another density is not. An instance that draws another symbol in `b` is not compared, since
/// its transform has the size of that symbol. Positions are compared to a millionth of the size of the set,
/// wherever it is, and to the rounding of its coordinates.
fn spaced_alike(a: &Node, b: &Node) -> bool {
    #[cfg(test)]
    SPACINGS_COMPARED.with(|n| n.set(n.get() + 1));
    let pairs: Vec<(Affine, Affine)> = a
        .children()
        .into_iter()
        .flatten()
        .zip(b.children().into_iter().flatten())
        .filter_map(|(a, b)| match (&a.kind, &b.kind) {
            (NodeKind::SymbolInstance { symbol: old, xf: from }, NodeKind::SymbolInstance { symbol: new, xf: to }) if old == new => {
                Some((*from, *to))
            }
            _ => None,
        })
        .collect();
    // The largest instance gives the turn and scale of them all. When every instance is flat, only sets that
    // were moved without a turn or scale match.
    let area = |xf: &Affine| xf.determinant().abs();
    let Some(&(from, to)) = pairs.iter().max_by(|(a, _), (b, _)| area(a).total_cmp(&area(b))) else { return true };
    let turn = if area(&from) == 0.0 { Affine::IDENTITY } else { (to * from.inverse()).with_translation(Vec2::ZERO) };
    let largest = |values: &[f64]| values.iter().fold(0.0_f64, |size, v| size.max(v.abs()));
    let apart = |xf: &Affine, first: &Affine| xf.translation() - first.translation();
    let size = pairs.iter().fold(0.0_f64, |size, (_, xf)| size.max(apart(xf, &to).hypot()));
    let scale = largest(&turn.as_coeffs()[..4]);
    let far = pairs.iter().fold(0.0_f64, |far, (a, b)| far.max(scale * largest(&a.as_coeffs()[4..])).max(largest(&b.as_coeffs()[4..])));
    let near = 1e-6 * size + 1e-12 * far + 1e-9;
    pairs.iter().all(|(a, b)| {
        let (there, here) = ((turn * *a).as_coeffs(), b.as_coeffs());
        let turned = there[..4].iter().zip(&here[..4]).all(|(x, y)| (x - y).abs() <= 1e-6 * largest(&here[..4]) + 1e-9);
        let place = (turn * apart(a, &from).to_point()).to_vec2();
        turned && (place - apart(b, &to)).hypot() <= near
    })
}

/// What a walk picked in a node: its children by index in order, each with what was picked
/// inside it, and what was picked in its opacity-mask art. Empty for a node picked itself.
#[derive(Debug, Default)]
struct Picked {
    children: Vec<(usize, Picked)>,
    mask: Option<Box<Picked>>,
}

impl Picked {
    fn is_empty(&self) -> bool {
        self.children.is_empty() && self.mask.is_none()
    }

    /// `self`, or `None` when nothing was picked.
    fn some(self) -> Option<Self> {
        (!self.is_empty()).then_some(self)
    }
}

/// `n` picked itself when it is a ruler guide by `is_guide`, else the ruler guides below it
/// ([`guides_below`]).
fn guide_or_below(n: &Node, is_guide: &impl Fn(&Node) -> bool) -> Option<Picked> {
    if is_guide(n) { Some(Picked::default()) } else { guides_below(n, is_guide) }
}

/// The ruler guides below `n`, by `is_guide`: those among its members and its opacity-mask art
/// (each with nothing inside), and the members and mask art holding one further down (with what
/// they hold), or `None` when there is none. `is_guide` looks at each node below `n` once, and at
/// nothing inside a ruler guide.
fn guides_below(n: &Node, is_guide: &impl Fn(&Node) -> bool) -> Option<Picked> {
    let mask = n.extras().mask.as_deref().and_then(|m| guide_or_below(&m.art, is_guide)).map(Box::new);
    let children = n.children().into_iter().flatten().enumerate().filter_map(|(i, c)| guide_or_below(c, is_guide).map(|p| (i, p))).collect();
    Picked { children, mask }.some()
}

/// Remove the ruler guides below `n` that [`guides_below`] `found`, in its members and its
/// opacity-mask art (`n` itself stays). Mask art that is a ruler guide becomes an empty group.
/// Only the nodes holding one are copied, and only those are visited. Returns how many went.
fn drop_guides_below(n: &mut Node, found: Picked) -> usize {
    let mut gone = drop_mask_guides(n, found.mask);
    if let Some(ch) = n.children_mut() {
        let mut found = found.children.into_iter().peekable();
        let mut next = 0;
        ch.retain_mut(|c| {
            let at = next;
            next += 1;
            let Some((_, inner)) = found.next_if(|(i, _)| *i == at) else { return true };
            if inner.is_empty() {
                gone += 1;
                return false;
            }
            gone += drop_guides_below(Arc::make_mut(c), inner);
            true
        });
    }
    gone
}

/// Remove the ruler guides `found` in the opacity-mask art of `n` ([`guides_below`]'s mask
/// part). Mask art that is a ruler guide becomes an empty group. Returns how many went.
fn drop_mask_guides(n: &mut Node, found: Option<Box<Picked>>) -> usize {
    let Some(found) = found else { return 0 };
    let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_deref_mut()) else { return 0 };
    if found.is_empty() {
        mask.art = Arc::new(Node::group(mask.art.id, vec![]));
        1
    } else {
        drop_guides_below(Arc::make_mut(&mut mask.art), *found)
    }
}

/// The ruler guides, by `is_guide`, that layer `l` holds out of place, or `None` when it holds
/// none: those below art (each with nothing inside), those in its mask art and in its objects
/// ([`guides_below`]), and its sublayers holding one out of place (with what they hold).
/// `is_guide` looks at each node once; the guides at the end of a layer are in place and are
/// not looked at.
fn untidy(l: &Node, is_guide: &impl Fn(&Node) -> bool) -> Option<Picked> {
    let ch = l.children()?;
    let mask = l.extras().mask.as_deref().and_then(|m| guide_or_below(&m.art, is_guide)).map(Box::new);
    let children = ch
        .iter()
        .enumerate()
        .take(Node::guide_run_start(ch))
        .filter_map(|(i, c)| {
            let found = if is_guide(c) {
                Some(Picked::default())
            } else if c.is_layer() {
                untidy(c, is_guide)
            } else {
                guides_below(c, is_guide)
            };
            found.map(|p| (i, p))
        })
        .collect();
    Picked { children, mask }.some()
}

/// [`Document::tidy_ruler_guides`] for layer `l`, whose guides out of place [`untidy`] `found`.
/// Only the nodes holding one are copied, and only those are visited. Returns how many guides
/// were removed.
fn tidy_layer(l: &mut Node, found: Picked) -> usize {
    let mut gone = drop_mask_guides(l, found.mask);
    let Some(ch) = l.children_mut() else { return gone };
    let mut below_art = false;
    for (i, inner) in found.children {
        let Some(c) = ch.get_mut(i) else { continue };
        if inner.is_empty() {
            below_art = true;
        } else if c.is_layer() {
            gone += tidy_layer(Arc::make_mut(c), inner);
        } else {
            gone += drop_guides_below(Arc::make_mut(c), inner);
        }
    }
    if below_art {
        let (guides, art): (Vec<_>, Vec<_>) = std::mem::take(ch).into_iter().partition(|c| c.is_ruler_guide());
        *ch = art;
        ch.extend(guides);
    }
    gone
}

/// Node `n`, on layer `layer`, as a [`Guide`] value, if it is a ruler guide.
fn guide_of(n: &Node, layer: NodeId) -> Option<Guide> {
    let NodeKind::RulerGuide { vertical, pos, angle, artboard } = n.kind else { return None };
    Some(Guide { vertical, pos, angle, artboard, layer: Some(layer), id: Some(n.id), name: n.name.clone(), locked: n.locked, hidden: !n.visible })
}

/// The [`NodeKind::RulerGuide`] of guide `g`'s line and artboard.
fn guide_kind(g: &Guide) -> NodeKind {
    NodeKind::RulerGuide { vertical: g.vertical, pos: g.pos, angle: if g.vertical { 0.0 } else { g.angle }, artboard: g.artboard }
}

/// The list [`Document::ruler_guides`] last made, with weak pointers to the top-level layers it was
/// made from. While a weak pointer to a layer's allocation is held, nothing else can be at that
/// address, and the layer can't be changed in place (`Arc::get_mut` refuses it and `Arc::make_mut`
/// moves it), so any edit inside a layer, and any layer added, removed or replaced, gives a list of
/// layers the cache does not match. Clones of a document share the cached list.
#[derive(Default)]
pub(crate) struct GuideCache(std::sync::RwLock<Option<Listed>>);

/// The top-level layers a guide list was made from, and the list.
type Listed = (Vec<std::sync::Weak<Node>>, Arc<Vec<Guide>>);

impl GuideCache {
    /// The cached list, when it was made from `layers`.
    fn get(&self, layers: &[Arc<Node>]) -> Option<Arc<Vec<Guide>>> {
        let g = self.0.read().ok()?;
        let (from, listed) = g.as_ref()?;
        let same = from.len() == layers.len() && from.iter().zip(layers).all(|(w, l)| std::ptr::eq(w.as_ptr(), Arc::as_ptr(l)));
        same.then(|| listed.clone())
    }

    /// Keep `listed`, made from `layers`.
    fn set(&self, layers: &[Arc<Node>], listed: &[Guide]) {
        if let Ok(mut g) = self.0.write() {
            *g = Some((layers.iter().map(Arc::downgrade).collect(), Arc::new(listed.to_vec())));
        }
    }
}

impl Clone for GuideCache {
    fn clone(&self) -> Self {
        GuideCache(std::sync::RwLock::new(self.0.read().ok().and_then(|g| g.clone())))
    }
}

/// A cache, not document content: two documents are equal whatever their caches hold.
impl PartialEq for GuideCache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for GuideCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GuideCache")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Appearance, OpacityMask, Symbol};
    use craft_geom::shapes;
    use std::cell::Cell;

    /// The sublayers in [`nested`]'s chain: with the top-level layer around them and the objects in
    /// the innermost, the deepest a document goes ([`crate::MAX_DEPTH`]).
    const CHAIN: u64 = 30;

    fn rect(id: u64) -> Arc<Node> {
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()))
    }

    fn guide(id: u64, artboard: Option<u32>) -> Arc<Node> {
        Arc::new(Node::new(NodeId(id), NodeKind::RulerGuide { vertical: false, pos: id as f64, angle: 0.0, artboard }))
    }

    fn group(id: u64, children: Vec<Arc<Node>>) -> Arc<Node> {
        Arc::new(Node::group(NodeId(id), children))
    }

    /// `n` with `art` as its opacity-mask art.
    fn masked(n: Arc<Node>, art: Arc<Node>) -> Arc<Node> {
        let mut n = (*n).clone();
        n.extras_mut().mask = Some(Box::new(OpacityMask { art, clip: true, invert: false, disabled: false, linked: true }));
        Arc::new(n)
    }

    /// A sublayer like a new document's first layer, holding `children`.
    fn sublayer(id: u64, children: Vec<Arc<Node>>) -> Arc<Node> {
        let mut l = (*Document::new(1.0, 1.0).layers[0]).clone();
        l.id = NodeId(id);
        if let Some(ch) = l.children_mut() {
            *ch = children;
        }
        Arc::new(l)
    }

    /// A document whose first layer holds `children`.
    fn doc(children: Vec<Arc<Node>>) -> Document {
        let mut d = Document::new(100.0, 100.0);
        if let Some(ch) = d.layers.first_mut().and_then(|l| Arc::make_mut(l).children_mut()) {
            *ch = children;
        }
        d
    }

    /// The ids of the nodes in the layers, in tree order.
    fn ids(d: &Document) -> Vec<u64> {
        fn walk(n: &Node, out: &mut Vec<u64>) {
            out.push(n.id.0);
            for c in n.children().into_iter().flatten() {
                walk(c, out);
            }
        }
        let mut out = vec![];
        for l in &d.layers {
            walk(l, &mut out);
        }
        out
    }

    /// [`CHAIN`] sublayers, each inside the one before and holding an object, a canvas guide and a
    /// guide of artboard 7 (the innermost: object 150, guides 200 and 201). Beside the chain, a
    /// sublayer with a canvas guide only. Returns the document and that sublayer.
    fn nested() -> (Document, Arc<Node>) {
        let mut chain = sublayer(100, vec![rect(150), guide(200, None), guide(201, Some(7))]);
        for depth in 1..CHAIN {
            chain = sublayer(100 + depth, vec![rect(600 + depth), chain, guide(300 + depth * 2, None), guide(301 + depth * 2, Some(7))]);
        }
        let still = sublayer(500, vec![rect(502), guide(501, None)]);
        (doc(vec![chain, Arc::clone(&still)]), still)
    }

    /// How many children the layers of [`nested`] hold: the first layer's 2, the untouched
    /// sublayer's 2, the innermost sublayer's 3 and 4 in each sublayer around it.
    const NESTED_CHILDREN: usize = 2 + 2 + 3 + (CHAIN as usize - 1) * 4;

    fn on_artboard_7(n: &Node) -> bool {
        matches!(n.kind, NodeKind::RulerGuide { artboard: Some(7), .. })
    }

    #[test]
    fn removing_guides_looks_at_each_child_of_nested_layers_once() {
        let (mut d, still) = nested();
        assert!(!d.clone().limit_depth(), "the chain is as deep as a document goes");
        let mut deeper = doc(vec![sublayer(999, d.layers[0].children().cloned().unwrap_or_default())]);
        assert!(deeper.limit_depth(), "a document nested deeper is brought within the cap when it is read");
        let mut whole = d.clone();
        let looked = Cell::new(0_usize);
        let pick = |n: &Node| {
            looked.set(looked.get() + 1);
            on_artboard_7(n)
        };
        let held = held_guides(&d.layers[0], &pick).unwrap();
        assert_eq!(looked.get(), NESTED_CHILDREN, "each child of the layers is looked at once");
        strip_held(Arc::make_mut(&mut d.layers[0]), held);
        assert_eq!(looked.get(), NESTED_CHILDREN, "removing looks at nothing again");
        assert!(d.layers[0].children().is_some_and(|c| Arc::ptr_eq(&c[1], &still)), "a sublayer with nothing to remove is not copied");

        // The command's own entry point removes the same guides.
        let before = whole.clone();
        let mut sel = Selection::default();
        sel.set_guides([NodeId(200), NodeId(201), NodeId(501)]);
        sel.objects.push(NodeId(150));
        sel.key_guide = Some(NodeId(201));
        assert_eq!(whole.retain_guides(&mut sel, |g| g.artboard != Some(7)), CHAIN as usize);
        assert_eq!(ids(&whole), ids(&d));
        assert_eq!(ids(&whole).len(), ids(&before).len() - CHAIN as usize);
        assert!(whole.ruler_guides().iter().all(|g| g.artboard.is_none()));
        assert_eq!(whole.ruler_guides().len(), CHAIN as usize + 1);
        assert_eq!((sel.objects.as_slice(), sel.guides.as_slice(), sel.key_guide), (&[NodeId(150)][..], &[NodeId(200), NodeId(501)][..], None));
        assert!(whole.layers[0].children().is_some_and(|c| Arc::ptr_eq(&c[1], &still)));
        // The document as it was (an undo step's copy) still holds every guide.
        assert_eq!(before.ruler_guides().len(), CHAIN as usize * 2 + 1);

        // Saving the guides as a list, and removing a layer but not its guides, take the guides
        // out of the nested layers too.
        let mut saved = before.clone();
        saved.guides_to_saved();
        assert_eq!(saved.saved_guides, before.ruler_guides());
        assert_eq!(ids(&saved).len(), 1 + CHAIN as usize * 2 + 2);
        assert!(saved.layers[0].children().is_some_and(|c| !Arc::ptr_eq(&c[1], &still) && c[1].children().is_some_and(|c| c.len() == 1)));
        let mut edited = before.clone();
        let chain = edited.remove_edit_layer(NodeId(100 + CHAIN - 1)).unwrap();
        assert!(!chain.holds_ruler_guides());
        assert_eq!(edited.ruler_guides().len(), before.ruler_guides().len(), "the removed layer's guides stay in the document");
        assert_eq!(edited.guides_on(edited.layers[0].id).len(), CHAIN as usize * 2);

        // Keeping every guide changes nothing and copies no layer.
        let kept = whole.clone();
        assert_eq!(whole.retain_guides(&mut sel, |_| true), 0);
        assert!(Arc::ptr_eq(&whole.layers[0], &kept.layers[0]));
        // Removing every guide leaves the objects.
        assert_eq!(whole.retain_guides(&mut sel, |_| false), CHAIN as usize + 1);
        assert!(whole.ruler_guides().is_empty() && sel.guides.is_empty());
        assert_eq!(ids(&whole).len(), 1 + CHAIN as usize * 2 + 2);
        assert_eq!(sel.objects, [NodeId(150)]);
        // A document without layers, and one without guides, have nothing to remove.
        let mut empty = Document::new(10.0, 10.0);
        assert_eq!(empty.retain_guides(&mut sel, |_| false), 0);
        empty.layers.clear();
        assert_eq!(empty.retain_guides(&mut sel, |_| false), 0);
    }

    #[test]
    fn moving_an_artboards_guides_looks_at_each_child_of_nested_layers_once() {
        let (mut d, still) = nested();
        let mut whole = d.clone();
        let looked = Cell::new(0_usize);
        let pick = |n: &Node| {
            looked.set(looked.get() + 1);
            on_artboard_7(n)
        };
        let held = held_guides(&d.layers[0], &pick).unwrap();
        assert_eq!(looked.get(), NESTED_CHILDREN, "each child of the layers is looked at once");
        let mut seen = vec![];
        map_held(Arc::make_mut(&mut d.layers[0]), held, &mut |vertical: &mut bool, pos: &mut f64, _: &mut f64| {
            seen.push((*vertical, *pos));
            *pos += 9.0;
        });
        assert_eq!(looked.get(), NESTED_CHILDREN, "changing looks at nothing again");
        // A sublayer comes before its layer's own guides, so the innermost guide is changed first.
        let order: Vec<(bool, f64)> = [201.0].into_iter().chain((1..CHAIN).map(|depth| (301 + depth * 2) as f64)).map(|pos| (false, pos)).collect();
        assert_eq!(seen, order, "each guide of the artboard is changed once, in the order the guides lie in");
        assert!(d.layers[0].children().is_some_and(|c| Arc::ptr_eq(&c[1], &still)), "a sublayer with no guide of the artboard is not copied");

        // The public moves change the same guides by the same amount.
        let before = whole.clone();
        whole.move_artboard_guides(7, Vec2::new(5.0, 9.0));
        assert_eq!(whole, d);
        assert_eq!(ids(&whole), ids(&before));
        for g in whole.ruler_guides() {
            let id = g.id.map_or(0, |id| id.0) as f64;
            assert_eq!(g.pos, if g.artboard == Some(7) { id + 9.0 } else { id }, "guide {id}");
        }
        assert!(whole.layers[0].children().is_some_and(|c| Arc::ptr_eq(&c[1], &still)));
        assert_eq!(before.ruler_guide(NodeId(201)).map(|g| g.pos), Some(201.0), "the document as it was keeps its guides");
        whole.map_artboard_guides(7, Affine::scale(2.0));
        assert_eq!(whole.ruler_guide(NodeId(201)).map(|g| g.pos), Some(420.0));
        assert_eq!(whole.ruler_guide(NodeId(200)).map(|g| g.pos), Some(200.0), "a canvas guide stays");

        // An artboard without guides, and a document without layers, change nothing and copy no layer.
        let kept = whole.clone();
        whole.move_artboard_guides(99, Vec2::new(5.0, 9.0));
        assert!(Arc::ptr_eq(&whole.layers[0], &kept.layers[0]));
        let mut empty = Document::new(10.0, 10.0);
        empty.layers.clear();
        empty.move_artboard_guides(7, Vec2::new(5.0, 9.0));
        assert!(empty.layers.is_empty());
    }

    #[test]
    fn guides_in_objects_are_found_by_looking_at_each_node_once() {
        // Groups, each inside the one before and holding an object and a guide. Beside them, an
        // object whose mask art holds a guide, one whose mask art is a guide, and a group with none.
        let mut chain = group(100, vec![rect(150), guide(200, None)]);
        for depth in 1..CHAIN {
            chain = group(100 + depth, vec![rect(600 + depth), chain, guide(300 + depth, None)]);
        }
        let still = group(700, vec![rect(701)]);
        let root = group(
            1,
            vec![chain, masked(rect(800), group(801, vec![guide(802, None), rect(803)])), masked(rect(810), guide(811, None)), Arc::clone(&still)],
        );
        let looked = Cell::new(0_usize);
        let is_guide = |n: &Node| {
            looked.set(looked.get() + 1);
            n.is_ruler_guide()
        };
        // The chain's groups, objects and guides; a masked object, its mask group and the two in
        // it; a masked object and its mask guide; the last group and its object.
        let nodes = CHAIN as usize * 3 + 4 + 2 + 2;
        let found = guides_below(&root, &is_guide).unwrap();
        assert_eq!(looked.get(), nodes, "each node below the root is looked at once");
        let mut cleared = (*root).clone();
        assert_eq!(drop_guides_below(&mut cleared, found), CHAIN as usize + 2);
        assert_eq!(looked.get(), nodes, "removing looks at nothing again");
        assert!(guides_below(&cleared, &Node::is_ruler_guide).is_none());
        let ch = cleared.children().unwrap();
        assert!(Arc::ptr_eq(&ch[3], &still), "a group without guides is not copied");
        assert_eq!(
            ch[1].extras().mask.as_deref().map(|m| m.art.children().map(|c| c.iter().map(|c| c.id.0).collect::<Vec<_>>())),
            Some(Some(vec![803]))
        );
        assert_eq!(ch[2].extras().mask.as_deref().map(|m| (m.art.id, m.art.children().map(Vec::len))), Some((NodeId(811), Some(0))));

        // Opening a file removes the same guides from an object on a layer and from a symbol's art.
        let mut d = doc(vec![Arc::clone(&root), guide(900, None)]);
        d.symbols = vec![Symbol { name: "s".into(), art: Arc::clone(&root), dynamic: false }];
        assert_eq!(d.tidy_ruler_guides(), (CHAIN as usize + 2) * 2);
        assert_eq!(d.layers[0].children().map(|c| (*c[0]).clone()), Some(cleared.clone()));
        assert_eq!(*d.symbols[0].art, cleared);
        assert_eq!(d.ruler_guides().iter().map(|g| g.id).collect::<Vec<_>>(), [Some(NodeId(900))]);
    }

    #[test]
    fn guides_out_of_place_are_found_by_looking_at_each_node_once() {
        // Sublayers, each inside the one before, with their guides in place; the innermost also
        // holds a guide below its art. Beside them, a group holding a guide, a sublayer with its
        // guide in place, and a sublayer whose mask art holds a guide.
        let mut chain = sublayer(100, vec![guide(200, None), rect(150), guide(201, None)]);
        for depth in 1..CHAIN {
            chain = sublayer(100 + depth, vec![rect(600 + depth), chain, guide(300 + depth, None)]);
        }
        let still = sublayer(500, vec![rect(502), guide(501, None)]);
        let with_mask = masked(sublayer(510, vec![rect(513)]), group(511, vec![guide(512, None)]));
        let mut d = doc(vec![chain, group(700, vec![rect(701), guide(702, None)]), Arc::clone(&still), with_mask, guide(900, None)]);
        let mut whole = d.clone();
        let looked = Cell::new(0_usize);
        let is_guide = |n: &Node| {
            looked.set(looked.get() + 1);
            n.is_ruler_guide()
        };
        // Below the guides at the end of each layer: the first layer's 4, the group's 2, the
        // untouched sublayer's 1, the masked sublayer's mask group, its guide and the object, 2 in
        // the innermost sublayer and 2 in each sublayer around it.
        let nodes = 4 + 2 + 1 + 3 + 2 + (CHAIN as usize - 1) * 2;
        let found = untidy(&d.layers[0], &is_guide).unwrap();
        assert_eq!(looked.get(), nodes, "each node below the guides in place is looked at once");
        assert_eq!(tidy_layer(Arc::make_mut(&mut d.layers[0]), found), 2);
        assert_eq!(looked.get(), nodes, "tidying looks at nothing again");
        assert!(d.layers[0].children().is_some_and(|c| Arc::ptr_eq(&c[2], &still)), "a sublayer with its guides in place is not copied");
        assert!(untidy(&d.layers[0], &Node::is_ruler_guide).is_none());

        // Opening a file does the same.
        let before = whole.clone();
        assert_eq!(whole.tidy_ruler_guides(), 2);
        assert_eq!(whole, d);
        let all = ids(&whole);
        assert!(!all.contains(&702) && all.len() == ids(&before).len() - 1);
        let innermost = whole.node(NodeId(100)).and_then(|n| n.children()).map(|c| c.iter().map(|c| c.id.0).collect::<Vec<_>>());
        assert_eq!(innermost, Some(vec![150, 200, 201]), "a guide below art moves up to the other guides");
        assert!(whole.node(NodeId(510)).is_some_and(|n| n.extras().mask.as_deref().is_some_and(|m| m.art.children().is_some_and(Vec::is_empty))));
        // A tidy document is left alone, and no layer is copied.
        let kept = whole.clone();
        assert_eq!(whole.tidy_ruler_guides(), 0);
        assert!(Arc::ptr_eq(&whole.layers[0], &kept.layers[0]));
    }

    #[test]
    fn artboard_guide_angles_survive_extreme_scaling() {
        let mut d = Document::new(1e6, 1e6);
        let board = d.artboards[0].id;
        for (vertical, angle) in [(false, 89.95), (false, 0.05), (true, 0.0), (false, 0.0)] {
            let id = d.add_ruler_guide(&Guide { angle, artboard: Some(board), ..Guide::new(vertical, 0.0) });
            d.map_artboard_guides(board, Affine::scale(1e-6));
            let small = d.ruler_guide(id).unwrap();
            assert_eq!(small.vertical, vertical);
            assert!((small.angle - angle).abs() < 1e-8, "{small:?}");
            d.map_artboard_guides(board, Affine::scale(1e6));
            assert!((d.ruler_guide(id).unwrap().angle - angle).abs() < 1e-8);
        }
        assert!(crate::guides::line_through(Point::new(f64::NAN, 0.0), Point::ZERO).is_none());
        assert!(crate::guides::line_through(Point::ZERO, Point::ZERO).is_none());
        assert!(crate::guides::line_through(Point::new(f64::MAX, 0.0), Point::new(-f64::MAX, 0.0)).is_none());
        assert_eq!(crate::guides::line_through(Point::ZERO, Point::new(0.0, 1e-6)), Some((true, 0.0, 0.0)));
        assert_eq!(crate::guides::line_through(Point::ZERO, Point::new(1e-6, 0.0)), Some((false, 0.0, 0.0)));
    }

    /// An angled artboard guide that touches only a corner has no segment, even if rounding separates its endpoints.
    /// Guides that cross the artboard retain their segments, including a short sliver and a nearly horizontal crossing far from the origin.
    /// The nearly horizontal guide also retains its segment as a canvas guide.
    #[test]
    fn a_guide_through_a_corner_only_has_no_segment() {
        let mut d = Document::new(100.0, 100.0);
        let board = d.artboards[0].id;
        let at = |angle: f64, p: Point, inward: f64| {
            let g = Guide { angle, artboard: Some(board), ..Guide::new(false, 0.0) };
            Guide { pos: g.normal().dot(p.to_vec2()) + inward, ..g }
        };
        for (x0, angle) in [(0.0, 45.0), (1.0, 15.0), (100_000.0, 45.0), (3.0, 0.001)] {
            d.artboards[0].rect = Rect::new(x0, 0.0, x0 + 100.0, 100.0);
            let corner = at(angle, Point::new(x0, 0.0), 0.0);
            assert_eq!(d.guide_segment(&corner), None, "{x0}, {angle}°: {:?}", d.guide_line(&corner));
        }
        d.artboards[0].rect = Rect::new(100_000.0, 0.0, 100_100.0, 100.0);
        let sliver = at(45.0, Point::new(100_000.0, 0.0), 0.00001);
        let (a, b) = d.guide_segment(&sliver).unwrap();
        assert!(a.distance(b) > 1e-5, "{a:?} {b:?}");
        let across = Guide { artboard: Some(board), ..Guide::new(false, 50.0) };
        assert!(d.guide_segment(&across).is_some());

        d.artboards[0].rect = Rect::new(2_000_000.0, 0.0, 2_000_100.0, 100.0);
        let shallow = at(0.0000001, Point::new(2_000_005.0, 0.0), 0.0);
        let (a, b) = d.guide_segment(&shallow).unwrap();
        assert!(a.distance(b) > 4.99, "{a:?} {b:?}");

        d.artboards[0].rect = Rect::new(0.0, 1_000_000.0, 100.0, 1_000_100.0);
        let shallow = at(0.0000001, Point::new(5.0, 1_000_000.0), 0.0);
        let (a, b) = d.guide_segment(&shallow).unwrap();
        assert!(a.distance(b) > 4.99, "{a:?} {b:?}");

        d.artboards[0].rect = Rect::new(2_000_000.0, 0.0, 2_000_001.0, 1.0);
        let near_axis = at(0.000001, Point::new(2_000_000.5, 0.5), 0.0);
        let (a, b) = d.guide_segment(&near_axis).unwrap();
        assert!((b.x - a.x).abs() > 0.99, "{a:?} {b:?}");
        let canvas = Guide { artboard: None, ..near_axis };
        assert!(d.guide_segment(&canvas).is_some());
    }

    /// A ruler guide turned to 30° stays a ruler guide at that angle through the turn's center: a
    /// canvas guide runs edge to edge and an artboard guide across its artboard. It moves square to
    /// its line, moves and scales with its artboard, and is saved with its angle. With
    /// [`AngledGuides::Path`] it becomes a guide path instead.
    #[test]
    fn an_angled_ruler_guide_runs_edge_to_edge() {
        let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
        let mut d = Document::new(100.0, 100.0);
        let board = d.artboards[0].id;
        let canvas = d.add_ruler_guide(&Guide::new(false, 50.0));
        let on_board = d.add_ruler_guide(&Guide { artboard: Some(board), ..Guide::new(false, 50.0) });
        let mut sel = Selection { guides: vec![canvas, on_board], ..Selection::default() };
        let center = Point::new(50.0, 50.0);
        // Counter-clockwise on the page, whose y runs down.
        let turn = Affine::translate(center.to_vec2()) * Affine::rotate(-30_f64.to_radians()) * Affine::translate(-center.to_vec2());
        assert!(d.transform_ruler_guides(&mut sel, turn, AngledGuides::Ruler).is_empty(), "no guide path is made");
        assert_eq!(sel.guides, [canvas, on_board], "both stay selected");
        let g = d.ruler_guide(canvas).unwrap();
        assert!(!g.vertical && g.slant().is_some_and(|a| close(a, 30.0)) && g.offset(center).abs() < 1e-9, "{g:?}");
        assert_eq!(d.guide_span(&g), None, "a canvas guide runs edge to edge");
        let far = g.point_at(1000.0);
        assert!(d.guide_passes(&g, far, 0.5) && g.offset(far).abs() < 1e-6, "it runs past the artboards");
        assert!(!d.guide_passes(&g, g.point_at(1e5), 0.5), "it stops at the drawing area");
        let b = d.ruler_guide(on_board).unwrap();
        let (lo, hi) = d.guide_span(&b).unwrap();
        let r = d.artboards[0].rect;
        for end in [b.point_at(lo), b.point_at(hi)] {
            let edge = [end.x - r.x0, r.x1 - end.x, end.y - r.y0, r.y1 - end.y];
            assert!(edge.iter().all(|e| *e > -1e-9) && edge.iter().any(|e| e.abs() < 1e-9), "it ends on its artboard's edge: {end:?}");
        }
        assert!(d.guide_passes(&b, center, 0.5) && !d.guide_passes(&b, b.point_at(hi + 10.0), 0.5), "it stops at its artboard");
        // A move goes square to the line; the artboard's moves and scales carry its guide.
        let down = Vec2::new(0.0, 10.0);
        assert!(d.edit_ruler_guide(canvas, |g| *g = g.moved(down)));
        assert!(d.ruler_guide(canvas).unwrap().offset(center + down).abs() < 1e-9);
        d.move_artboard_guides(board, Vec2::new(20.0, 0.0));
        let b = d.ruler_guide(on_board).unwrap();
        assert!(b.offset(Point::new(70.0, 50.0)).abs() < 1e-9 && b.slant().is_some_and(|a| close(a, 30.0)), "{b:?}");
        d.map_artboard_guides(board, Affine::scale(2.0));
        let b = d.ruler_guide(on_board).unwrap();
        assert!(b.offset(Point::new(140.0, 100.0)).abs() < 1e-9 && b.slant().is_some_and(|a| close(a, 30.0)), "{b:?}");
        // Moved off its artboard, it runs nowhere: no line, no pick, but a transform still finds it.
        assert!(d.edit_ruler_guide(on_board, |g| *g = g.moved(Vec2::new(0.0, 1000.0))));
        let off = d.ruler_guide(on_board).unwrap();
        assert_eq!((d.guide_line(&off), d.guide_passes(&off, off.point_at(0.0), 0.5)), (None, false));
        assert!(d.transformed_guide(&off, Affine::translate((0.0, -1000.0))).is_some_and(|t| close(t.angle, off.angle)));
        // One touching only a corner of its artboard keeps its direction through a transform.
        let corner = Guide { angle: 45.0, artboard: Some(board), ..Guide::new(false, 0.0) };
        let (a, b) = d.guide_line(&corner).unwrap();
        assert!(a.distance(b) < 1e-9, "it touches the corner only: {a:?} {b:?}");
        let nudge = Affine::rotate(-5_f64.to_radians());
        assert!(d.transformed_guide(&corner, nudge).is_some_and(|t| !t.vertical && close(t.angle, 50.0)));
        let near_corner = Guide { pos: 1e-10, ..corner };
        let (a, b) = d.guide_line(&near_corner).unwrap();
        assert!(a.distance(b) > 0.0 && a.distance(b) < 1e-9);
        assert!(d.transformed_guide(&near_corner, nudge).is_some_and(|t| !t.vertical && close(t.angle, 50.0)));
        // Saved with its angle; a level guide writes none.
        let saved = serde_json::to_value(d.ruler_guide(canvas).unwrap()).unwrap();
        assert!(saved["angle"].as_f64().is_some_and(|a| close(a, 30.0)), "{saved}");
        let back: Guide = serde_json::from_value(saved).unwrap();
        assert_eq!(back, d.ruler_guide(canvas).unwrap());
        assert!(serde_json::to_value(Guide::new(false, 5.0)).unwrap().get("angle").is_none());
        // As a guide path.
        let mut d = Document::new(100.0, 100.0);
        let id = d.add_ruler_guide(&Guide::new(false, 50.0));
        let mut sel = Selection { guides: vec![id], ..Selection::default() };
        let paths = d.transform_ruler_guides(&mut sel, turn, AngledGuides::Path { turn_box: true });
        assert_eq!((paths.len(), d.ruler_guides().len(), sel.objects.clone()), (1, 0, paths));
    }
}
