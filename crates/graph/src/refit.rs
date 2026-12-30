//! Columns and markers whose graph design has another frame since its type was measured again.

use std::collections::BTreeSet;

use serde_json::Value;
use vectorcraft_engine_art::each_mut;

use super::columns::without_guides;
use super::designs::series_drawn_designs;
use super::edit::{put_plot, regenerate_detached};
use super::generate::has_swatch;
use super::series::legend_labels;
use super::{Affine, Arc, Document, GraphDesign, GraphKind, Node, NodeKind, PathData, Point, Rect, draws_with, holds, placed};

/// The most two coordinates of the same art differ after the graph that holds it was moved.
const TOLERANCE: f64 = 1e-6;

/// The stored art whose graphs [`refit_designs`] changed.
#[derive(Debug, Default)]
pub struct Refitted {
    /// The symbols, each by its name, with the art it had.
    pub symbols: Vec<(String, Arc<Node>)>,
    /// The names of the patterns.
    pub patterns: BTreeSet<String>,
    /// Whether the tile that canceling pattern editing brings back changed.
    pub original: bool,
}

/// Fit the columns, markers and legend swatches of the graphs of `d` to their designs again. `d` is `before` with its
/// type measured in other fonts, which gives a design another frame ([`GraphDesign::frame`]) when its backmost object, or
/// its only one, holds type. Only a mark that is in `before` as its design draws it there is drawn again, in the layers,
/// opacity masks, symbols and pattern tiles, the tile that canceling pattern editing brings back included. A mark that was
/// edited, or fitted to the design in other fonts than those of `before`, stays as it is, and so do the marks of a graph
/// that some were deleted from or added to, and all other art of a graph. A new mark keeps the ids of the old one unless
/// its objects refer to one another. The tiles of patterns stay as they are. → `None` when no mark changed.
pub fn refit_designs(before: &Document, d: &mut Document) -> Option<Refitted> {
    let names = reframed(before, d);
    if names.is_empty() {
        return None;
    }
    let mut fit = Refit { was: before.clone(), names, blank: blank() };
    let mut stored = Refitted::default();
    let mut changed = false;
    for i in 0..d.layers.len() {
        let Some((was, now)) = before.layers.get(i).zip(d.layers.get(i).cloned()) else { continue };
        if let Some(art) = fit.tree(d, was, &now)
            && let Some(slot) = d.layers.get_mut(i)
        {
            *slot = art;
            changed = true;
        }
    }
    for i in 0..d.symbols.len() {
        let Some((was, now)) = before.symbols.get(i).zip(d.symbols.get(i).map(|s| s.art.clone())) else { continue };
        if let Some(art) = fit.tree(d, &was.art, &now)
            && let Some(slot) = d.symbols.get_mut(i)
        {
            slot.art = art;
            stored.symbols.push((slot.name.clone(), now));
            changed = true;
        }
    }
    for i in 0..d.patterns.len() {
        let Some((was, now)) = before.patterns.get(i).zip(d.patterns.get(i).map(|p| p.art.clone())) else { continue };
        if let Some(art) = fit.tile(d, &was.art, now)
            && let Some(slot) = d.patterns.get_mut(i)
        {
            slot.art = art;
            stored.patterns.insert(slot.name.clone());
            changed = true;
        }
    }
    let original = |d: &Document| d.pattern_edit.as_ref().and_then(|e| e.original.as_ref()).map(|p| p.art.clone());
    if let Some((was, now)) = original(before).zip(original(d))
        && let Some(art) = fit.tile(d, &was, now)
        && let Some(slot) = d.pattern_edit.as_mut().and_then(|e| e.original.as_mut())
    {
        slot.art = art;
        stored.original = true;
        changed = true;
    }
    changed.then_some(stored)
}

/// The designs of `d` whose frame is another one than in `before`, for markers or for columns, which leave out the
/// guides of the design.
fn reframed(before: &Document, d: &Document) -> BTreeSet<String> {
    let moved = |a: Option<Rect>, b: Option<Rect>| match (a, b) {
        (Some(a), Some(b)) => [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().any(|by| by.abs() > TOLERANCE),
        (a, b) => a.is_some() != b.is_some(),
    };
    let pairs = before.graph_designs.iter().zip(&d.graph_designs);
    pairs
        .filter(|(was, now)| was.name == now.name && !Arc::ptr_eq(&was.art, &now.art))
        .filter(|(was, now)| {
            moved(GraphDesign::frame(&was.art), GraphDesign::frame(&now.art))
                || moved(GraphDesign::frame(&without_guides(&was.art)), GraphDesign::frame(&without_guides(&now.art)))
        })
        .map(|(_, now)| now.name.clone())
        .collect()
}

/// The work of [`refit_designs`]: the document before measuring, to draw graphs with its designs, the names of the
/// designs whose frame changed, and two documents that give the marks compared the same ids.
struct Refit {
    was: Document,
    names: BTreeSet<String>,
    blank: [Document; 2],
}

/// Two documents that give out the same ids.
fn blank() -> [Document; 2] {
    [Document::new(1.0, 1.0), Document::new(1.0, 1.0)]
}

impl Refit {
    /// The art `now` of a pattern tile with its graphs' marks fitted again, `None` when none changed.
    fn tile(&mut self, d: &mut Document, was: &[Arc<Node>], mut now: Vec<Arc<Node>>) -> Option<Vec<Arc<Node>>> {
        let mut changed = false;
        for (was, now) in was.iter().zip(&mut now) {
            if let Some(art) = self.tree(d, was, now) {
                *now = art;
                changed = true;
            }
        }
        changed.then_some(now)
    }

    /// `now`, which is `was` with its type measured again, with the marks of the graphs in it fitted again, opacity
    /// masks included. `None` when none changed. Only the nodes on the way to a changed mark are copied.
    fn tree(&mut self, d: &mut Document, was: &Node, now: &Arc<Node>) -> Option<Arc<Node>> {
        if !holds(now, &self.names) {
            return None;
        }
        let mut new: Option<Arc<Node>> = None;
        if let Some((was, mask)) = was.extras().mask.as_deref().zip(now.extras().mask.as_deref())
            && let Some(art) = self.tree(d, &was.art, &mask.art)
        {
            let node = Arc::make_mut(new.get_or_insert_with(|| Arc::clone(now)));
            if let Some(mask) = node.extras_if_any().and_then(|e| e.mask.as_deref_mut()) {
                mask.art = art;
            }
        }
        if now.extras().graph.as_deref().is_some_and(|g| self.names.iter().any(|name| draws_with(g, name))) {
            if let Some((marks, plot)) = self.marks(d, was, now) {
                let graph = Arc::make_mut(new.get_or_insert_with(|| Arc::clone(now)));
                put_marks(graph, &mut marks.into_iter());
                put_plot(graph, plot);
            }
            return new;
        }
        let pairs = was.children().into_iter().flatten().zip(now.children().into_iter().flatten());
        for (i, (was, child)) in pairs.enumerate() {
            if let Some(art) = self.tree(d, was, child)
                && let Some(slot) = Arc::make_mut(new.get_or_insert_with(|| Arc::clone(now))).children_mut().and_then(|c| c.get_mut(i))
            {
                *slot = art;
            }
        }
        new
    }

    /// For each mark of graph `now` that a design draws, in paint order, the mark to put in its place, `None` for one that
    /// stays, and the graph's plot rect, which has taken any move or scale of the graph. `None` when all marks stay.
    fn marks(&mut self, d: &mut Document, was: &Node, now: &Node) -> Option<(Vec<Option<Arc<Node>>>, Rect)> {
        let mut redrawn = was.clone();
        regenerate_detached(&mut self.was, &mut redrawn);
        let (stored, drawn, now) = (design_marks(was), design_marks(&redrawn), design_marks(now));
        if stored.len() != drawn.len() || stored.len() != now.len() {
            return None;
        }
        let across = was.extras().graph.as_deref().is_some_and(|g| matches!(g.kind, GraphKind::Bar | GraphKind::StackedBar));
        let moves: Vec<Option<Affine>> = stored.iter().zip(&drawn).map(|(stored, drawn)| self.as_drawn(stored, drawn, across)).collect();
        if moves.iter().all(Option::is_none) {
            return None;
        }
        // Drawn from the graph as it was, whose kept bounds are those of its art before measuring.
        let mut graph = was.clone();
        regenerate_detached(d, &mut graph);
        let plot = graph.extras().graph.as_deref()?.rect;
        let fitted = design_marks(&graph);
        if fitted.len() != now.len() {
            return None;
        }
        // The legend keeps clear of the columns, so columns of another width put it elsewhere. Its labels stay.
        let back = match legend_at(&redrawn).zip(legend_at(&graph)).map(|(to, from)| to - from) {
            Some(by) if by.hypot() > TOLERANCE => Affine::translate(by),
            _ => Affine::IDENTITY,
        };
        let mut marks = Vec::with_capacity(now.len());
        for ((fitted, now), by) in fitted.iter().zip(&now).zip(moves) {
            let by = by.map(|by| if fitted.swatch { by * back } else { by });
            marks.push(by.and_then(|by| self.fitted(&moved(&fitted.art, by), &now.art)));
        }
        marks.iter().any(Option::is_some).then_some((marks, plot))
    }

    /// The move from `drawn`, the mark a redraw makes, to `stored`, `None` when they differ in more than that. The redraw
    /// sets the labels in the fonts there are now, which can move a legend swatch and change the outline that a cut
    /// column's copy is clipped to. Columns run along x when `across`, as bars do.
    fn as_drawn(&mut self, stored: &Mark, drawn: &Mark, across: bool) -> Option<Affine> {
        let by = swatch_move(stored, drawn);
        let mut art = moved(&drawn.art, by);
        if drawn.column {
            take_cuts(&mut art, &stored.art, across);
        }
        self.same(&stored.art, &art).then_some(by)
    }

    /// The mark to put in the place of `now`: `fitted`, with the ids of `now`. `None` when `now` is that mark already.
    fn fitted(&mut self, fitted: &Node, now: &Node) -> Option<Arc<Node>> {
        if self.same(now, fitted) {
            return None;
        }
        let mut mark = fitted.clone();
        take_ids(&mut mark, now);
        // Objects that refer to others in the mark by id, as type fitted to a path does, keep the new ids.
        Some(Arc::new(if self.same(&mark, fitted) { mark } else { fitted.clone() }))
    }

    /// Whether `a` and `b` are the same art but for their ids, the wrap shapes of their type, which follow the wrap objects
    /// around the graph, and coordinates within [`TOLERANCE`].
    fn same(&mut self, a: &Node, b: &Node) -> bool {
        let [for_a, for_b] = &mut self.blank;
        let (a, b) = (comparable(for_a, a), comparable(for_b, b));
        if for_a.alloc_id() != for_b.alloc_id() {
            // They hold different numbers of objects.
            self.blank = blank();
            return false;
        }
        a.zip(b).is_some_and(|(a, b)| same_value(&a, &b))
    }
}

/// A copy of a design in a graph.
struct Mark {
    art: Arc<Node>,
    /// It is the swatch of its series in the legend.
    swatch: bool,
    /// It can be a column or bar, or the shadow of one.
    column: bool,
}

/// The copies of designs in the art of graph `n`, in paint order. Those of a graph inside it are its own.
fn design_marks(n: &Node) -> Vec<Mark> {
    fn collect(n: &Node, column: bool, marks: &mut Vec<Mark>) {
        for c in n.children().into_iter().flatten() {
            if c.extras().graph_design_art {
                marks.push(Mark { art: Arc::clone(c), swatch: false, column });
            } else if c.extras().graph.is_none() {
                collect(c, column, marks);
            }
        }
    }
    let mut marks = vec![];
    let Some(g) = n.extras().graph.as_deref() else { return marks };
    let designs = series_drawn_designs(g);
    let nser = g.rows.iter().map(Vec::len).max().unwrap_or(0).clamp(1, vectorcraft_doc::MAX_GRAPH_SERIES);
    for c in n.children().into_iter().flatten().filter(|c| c.extras().graph.is_none()) {
        let Some(s) = c.extras().series_index.and_then(|s| usize::try_from(s).ok()) else {
            collect(c, true, &mut marks);
            continue;
        };
        let first = marks.len();
        collect(c, designs(s).1.is_some(), &mut marks);
        // The swatch comes last in its series.
        if has_swatch(g, nser, s)
            && marks.len() > first
            && c.children().and_then(|c| c.last()).is_some_and(|c| c.extras().graph_design_art)
            && let Some(last) = marks.last_mut()
        {
            (last.swatch, last.column) = (true, false);
        }
    }
    marks
}

/// The point the first legend label of graph `n` is set from.
fn legend_at(n: &Node) -> Option<Point> {
    legend_labels(n).into_iter().find_map(|label| match &label.kind {
        NodeKind::Text(t) => Some(t.xf * Point::ZERO),
        _ => None,
    })
}

/// The move from legend swatch `drawn` to `stored`, copies of the same design. Other marks do not move.
fn swatch_move(stored: &Mark, drawn: &Mark) -> Affine {
    if !stored.swatch || !drawn.swatch {
        return Affine::IDENTITY;
    }
    match GraphDesign::frame(&stored.art).zip(GraphDesign::frame(&drawn.art)).map(|(to, from)| to.center() - from.center()) {
        Some(by) if by.hypot() > TOLERANCE => Affine::translate(by),
        _ => Affine::IDENTITY,
    }
}

/// A copy of `art` moved by `by`.
fn moved(art: &Node, by: Affine) -> Node {
    if by == Affine::IDENTITY { art.clone() } else { placed(art.clone(), by) }
}

/// Give the cut copies in column `mark` the outlines that cut those of `from`, when these are cut on the same line. The
/// other sides of such an outline lie around what the copy paints in the fonts it was made in. The column runs along x
/// when `across`.
fn take_cuts(mark: &mut Node, from: &Node, across: bool) {
    for (part, from) in mark.children_mut().into_iter().flatten().zip(from.children().into_iter().flatten()) {
        let is_cut = |n: &Node| matches!(n.kind, NodeKind::Group { clip: true, .. });
        if !is_cut(part) || !is_cut(from) {
            continue;
        }
        let Some((at, NodeKind::Path { path: cut, .. })) = part.clipping_path_index().zip(from.clipping_path().map(|c| &c.kind)) else { continue };
        if let Some(clip) = Arc::make_mut(part).children_mut().and_then(|c| c.get_mut(at))
            && let NodeKind::Path { path, .. } = &mut Arc::make_mut(clip).kind
            && share_an_end(path, cut, across)
        {
            *path = cut.clone();
        }
    }
}

/// Whether one of the two sides of the four-sided outline `a` that cross the column lies on the line of the same side of
/// `b`. The outlines start with their top side ([`craft_geom::shapes::rectangle`]), which crosses a column. The sides
/// after and before it cross one that runs along x, `across`.
fn share_an_end(a: &PathData, b: &PathData, across: bool) -> bool {
    let corners = |p: &PathData| -> Option<[Point; 4]> {
        let straight = p.anchors().all(|(_, _, an)| an.h_in.distance(an.p) <= TOLERANCE && an.h_out.distance(an.p) <= TOLERANCE);
        let corners: Vec<Point> = p.anchors().map(|(_, _, an)| an.p).collect();
        straight.then_some(corners)?.try_into().ok()
    };
    let Some((a, b)) = corners(a).zip(corners(b)) else { return false };
    let side = |c: &[Point; 4], i: usize| (c[i], c[(i + 1) % 4]);
    let first = usize::from(across);
    [first, first + 2].into_iter().any(|i| {
        let ((from, to), (p, q)) = (side(&b, i), side(&a, i));
        let along = to - from;
        let off = |p: Point| (along.cross(p - from) / along.hypot()).abs();
        along.hypot() > TOLERANCE && off(p) <= TOLERANCE && off(q) <= TOLERANCE
    })
}

/// Put `marks` in the places of the marks of `n` that [`design_marks`] lists, those that are `Some`.
fn put_marks(n: &mut Node, marks: &mut dyn Iterator<Item = Option<Arc<Node>>>) {
    for c in n.children_mut().into_iter().flatten() {
        if c.extras().graph.is_some() {
            continue;
        }
        if c.extras().graph_design_art {
            if let Some(Some(mark)) = marks.next() {
                *c = mark;
            }
        } else if c.children().is_some() {
            put_marks(Arc::make_mut(c), marks);
        }
    }
}

/// Give `n` and what it holds, opacity masks included, the ids of the nodes at the same places in `from`.
fn take_ids(n: &mut Node, from: &Node) {
    n.id = from.id;
    if let Some(from) = from.extras().mask.as_deref()
        && let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_deref_mut())
    {
        take_ids(Arc::make_mut(&mut mask.art), &from.art);
    }
    for (c, from) in n.children_mut().into_iter().flatten().zip(from.children().into_iter().flatten()) {
        take_ids(Arc::make_mut(c), from);
    }
}

/// `mark` as it is saved, with ids of `d` and without the wrap shapes of its type.
fn comparable(d: &mut Document, mark: &Node) -> Option<Value> {
    let mut n = d.reid(mark);
    each_mut(&mut n, &mut |n| {
        if let NodeKind::Text(t) = &mut n.kind {
            t.wrap.clear();
        }
    });
    serde_json::to_value(n).ok()
}

/// Whether `a` and `b` are equal but for numbers within [`TOLERANCE`].
fn same_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            x == y || x.as_f64().zip(y.as_f64()).is_some_and(|(x, y)| (x - y).abs() <= TOLERANCE * x.abs().max(1.0))
        }
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_value(a, b)),
        (Value::Object(a), Value::Object(b)) => a.len() == b.len() && a.iter().all(|(key, a)| b.get(key).is_some_and(|b| same_value(a, b))),
        _ => a == b,
    }
}
