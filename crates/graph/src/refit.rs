//! Columns and markers whose graph design has another frame since its type was measured again.

use std::collections::BTreeSet;

use craft_geom::Vec2;
use serde_json::Value;
use vectorcraft_doc::pattern::MaskScope;
use vectorcraft_engine_art::each_mut;

use super::columns::{painted_box, without_guides};
use super::designs::series_drawn_designs;
use super::edit::{own_frame, put_plot, regenerate_detached};
use super::generate::has_swatch;
use super::series::{axis_labels, legend_labels};
use super::{Affine, Arc, Document, GraphDesign, GraphKind, Node, NodeKind, PathData, Point, Rect, draws_with, holds, placed, shapes};

/// The most two coordinates of the same art differ after the graph that holds it was moved.
const TOLERANCE: f64 = 1e-6;

/// The part of a coordinate that rounding can add to that. It is less than [`TOLERANCE`] everywhere on a standard canvas
/// and 0.00001 points at the edge of an infinite one, so a change by hand is never taken for rounding.
const ROUNDING: f64 = 1e-14;

/// Fit the columns, markers and legend swatches of the graphs of `d` to their designs `names` again. `d` is `before` with
/// its type measured in other fonts, which gives a design another frame ([`GraphDesign::frame`]) when its backmost object,
/// or its only one, holds type. `names` are the designs with another frame ([`reframed`]). Only a mark that is in `before`
/// as its design draws it there is drawn again, in the layers, opacity masks, symbols and pattern tiles, the tile that
/// canceling pattern editing brings back included, and in `brushes`, the art of the brushes, which is the same in `before`
/// but for its type: it is measured as that of `d`. A mark that was edited, or fitted to the design in other fonts than
/// those of `before`, stays as it is, and so do the marks of a graph that some were deleted from or added to, and all other
/// art of a graph. A new mark keeps the ids of the old one unless its objects refer to one another. The tiles of patterns
/// stay as they are. → the names of the symbols that changed, each with the art it had, or `None` when no mark changed.
pub fn refit_designs(before: &Document, d: &mut Document, names: BTreeSet<String>, brushes: &mut [Arc<Node>]) -> Option<Vec<(String, Arc<Node>)>> {
    let mut fit = Refit { was: before.clone(), names, blank: blank() };
    let mut symbols = vec![];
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
            symbols.push((slot.name.clone(), now));
            changed = true;
        }
    }
    for i in 0..d.patterns.len() {
        let Some((was, now)) = before.patterns.get(i).zip(d.patterns.get(i).map(|p| p.art.clone())) else { continue };
        if let Some(art) = fit.tile(d, &was.art, now)
            && let Some(slot) = d.patterns.get_mut(i)
        {
            slot.art = art;
            changed = true;
        }
    }
    let original = |d: &Document| d.pattern_edit.as_ref().and_then(|e| e.original.as_ref()).map(|p| p.art.clone());
    if let Some((was, now)) = original(before).zip(original(d))
        && let Some(art) = fit.tile(d, &was, now)
        && let Some(slot) = d.pattern_edit.as_mut().and_then(|e| e.original.as_mut())
    {
        slot.art = art;
        changed = true;
    }
    for art in brushes {
        if !holds(art, &fit.names) {
            continue;
        }
        let was = fit.prepare_brush(art);
        if let Some(now) = fit.tree(d, &was, art) {
            *art = now;
            changed = true;
        }
    }
    changed.then_some(symbols)
}

/// The designs of `d` whose frame is another one than in `before`, for markers or for columns, which leave out the
/// guides of the design.
pub fn reframed(before: &Document, d: &Document) -> BTreeSet<String> {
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
    /// Brush art `art`, whose type is measured in the fonts there are now, to compare with a redraw in the
    /// fonts of before. The type in the copies of designs has no bounds here and takes those of the redraw
    /// ([`with_mark_bounds`]). A graph that keeps only the bounds of all its art ([`GraphSpec::placed`])
    /// gets those of its art without type, as a draw of it at its own plot rect has them, so the width of
    /// its labels does not count as a move or scale.
    ///
    /// [`GraphSpec::placed`]: vectorcraft_doc::GraphSpec::placed
    fn prepare_brush(&mut self, art: &Arc<Node>) -> Arc<Node> {
        fn prepare(fit: &mut Refit, n: &mut Node, in_mark: bool) {
            let in_mark = in_mark || n.extras().graph_design_art;
            if let NodeKind::Text(t) = &mut n.kind
                && in_mark
            {
                t.cached_bounds = None;
            }
            if n.extras()
                .graph
                .as_deref()
                .is_some_and(|g| g.placed.is_some() && g.placed_art.is_none() && fit.names.iter().any(|name| draws_with(g, name)))
            {
                let mut drawn = n.clone();
                if let Some(g) = drawn.extras_mut().graph.as_deref_mut() {
                    g.placed = None;
                    g.placed_art = None;
                }
                regenerate_detached(&mut fit.was, &mut drawn);
                if let Some(g) = n.extras_mut().graph.as_deref_mut() {
                    g.placed_art = drawn.extras().graph.as_deref().and_then(|drawn| drawn.placed_art);
                }
            }
            if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_deref_mut()) {
                prepare(fit, Arc::make_mut(&mut mask.art), in_mark);
            }
            for c in n.children_mut().into_iter().flatten() {
                prepare(fit, Arc::make_mut(c), in_mark);
            }
        }
        let mut art = Arc::clone(art);
        prepare(self, Arc::make_mut(&mut art), false);
        art
    }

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
        let measured = with_mark_bounds(was, &redrawn);
        let was = measured.as_ref().unwrap_or(was);
        let (stored, drawn, now) = (design_marks(was), design_marks(&redrawn), design_marks(now));
        if stored.len() != drawn.len() || stored.len() != now.len() {
            return None;
        }
        let across = was.extras().graph.as_deref().is_some_and(|g| matches!(g.kind, GraphKind::Bar | GraphKind::StackedBar));
        let to_frame = own_frame(was);
        let scale = label_scale(was, &redrawn);
        let moves: Vec<Option<Affine>> = stored
            .iter()
            .zip(&drawn)
            .map(|(stored, drawn)| self.as_drawn(stored, drawn, to_frame, across).or_else(|| self.as_scaled(stored, drawn, scale?)))
            .collect();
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
    /// column's copy is clipped to. In the frame of the graph's own axes, which `to_frame` takes the page to, columns run
    /// along x when `across`, as bars do.
    fn as_drawn(&mut self, stored: &Mark, drawn: &Mark, to_frame: Affine, across: bool) -> Option<Affine> {
        let by = swatch_move(stored, drawn);
        let mut art = moved(&drawn.art, by);
        if drawn.column {
            take_cuts(&self.was, &mut art, &stored.art, to_frame, across);
        }
        self.same(&stored.art, &art).then_some(by)
    }

    /// The transform from `drawn`, the marker or legend swatch a redraw makes, to `stored`, when that is the mark scaled by
    /// `scale` about its center, `None` otherwise. Markers and swatches have one size in every redraw, and the art of a
    /// symbol is stored scaled. A scaled marker is at its value, and a swatch can be elsewhere.
    fn as_scaled(&mut self, stored: &Mark, drawn: &Mark, scale: Affine) -> Option<Affine> {
        if stored.column || drawn.column {
            return None;
        }
        let (to, from) = GraphDesign::frame(&stored.art).zip(GraphDesign::frame(&drawn.art)).map(|(to, from)| (to.center(), from.center()))?;
        if !stored.swatch && !(near(to.x, from.x) && near(to.y, from.y)) {
            return None;
        }
        let by = Affine::translate(to.to_vec2()) * scale * Affine::translate(-from.to_vec2());
        self.same(&stored.art, &moved(&drawn.art, by)).then_some(by)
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
    /// around the graph, and coordinates that are [`near`].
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

/// Graph `n` with measured bounds for the type in its marks that has none: those of the type at the same place in the
/// marks of `drawn`, a redraw of it. `None` when no type in the marks lacks them, or `drawn` has another number of marks.
fn with_mark_bounds(n: &Node, drawn: &Node) -> Option<Node> {
    fn lacks(n: &Node) -> bool {
        matches!(&n.kind, NodeKind::Text(t) if t.cached_bounds.is_none()) || n.children().into_iter().flatten().any(|c| lacks(c))
    }
    fn take(n: &mut Node, from: &Node) {
        if let (NodeKind::Text(t), NodeKind::Text(from)) = (&mut n.kind, &from.kind) {
            t.cached_bounds = t.cached_bounds.or(from.cached_bounds);
        }
        for (c, from) in n.children_mut().into_iter().flatten().zip(from.children().into_iter().flatten()) {
            take(Arc::make_mut(c), from);
        }
    }
    let (stored, drawn) = (design_marks(n), design_marks(drawn));
    if stored.len() != drawn.len() || !stored.iter().any(|mark| lacks(&mark.art)) {
        return None;
    }
    let mut marks = stored.into_iter().zip(&drawn).map(|(mut mark, drawn)| {
        take(Arc::make_mut(&mut mark.art), &drawn.art);
        Some(mark.art)
    });
    let mut n = n.clone();
    put_marks(&mut n, &mut marks);
    Some(n)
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

/// The scale of graph `was`, whose art `redrawn` has as a redraw makes it, read from its first legend label, or from the
/// first label of its axes without a legend. `None` when the graph is not scaled or has no labels.
fn label_scale(was: &Node, redrawn: &Node) -> Option<Affine> {
    let linear = |labels: Vec<&Node>| {
        labels.into_iter().find_map(|label| match &label.kind {
            NodeKind::Text(t) => Some(t.xf.with_translation(Vec2::ZERO)),
            _ => None,
        })
    };
    let of_legend = linear(legend_labels(was)).zip(linear(legend_labels(redrawn)));
    let (stored, drawn) = of_legend.or_else(|| linear(axis_labels(was)).zip(linear(axis_labels(redrawn))))?;
    if drawn.determinant() == 0.0 {
        return None;
    }
    let scale = stored * drawn.inverse();
    let [a, b, c, d, ..] = scale.as_coeffs();
    let unscaled = near(a, 1.0) && near(b, 0.0) && near(c, 0.0) && near(d, 1.0);
    (scale.is_finite() && !unscaled).then_some(scale)
}

/// A copy of `art` moved by `by`, all its opacity masks included. When `by` scales it too, its strokes keep their widths, as
/// in the art of a symbol.
fn moved(art: &Node, by: Affine) -> Node {
    if by == Affine::IDENTITY {
        return art.clone();
    }
    if by.with_translation(Vec2::ZERO) == Affine::IDENTITY {
        return placed(art.clone(), by);
    }
    let mut art = art.clone();
    MaskScope::GRAPH.transform(&mut art, by, false);
    art
}

/// Give the cut copies in column `mark` the outlines that cut those of `from`, when a graph can have drawn these
/// ([`drawn_cut`]). `to_frame` takes the page to the frame of the graph's own axes, where the column runs along x when
/// `across`. `d` is the document that `from` was measured in.
fn take_cuts(d: &Document, mark: &mut Node, from: &Node, to_frame: Affine, across: bool) {
    for (part, from) in mark.children_mut().into_iter().flatten().zip(from.children().into_iter().flatten()) {
        let is_cut = |n: &Node| matches!(n.kind, NodeKind::Group { clip: true, .. });
        if !is_cut(part) || !is_cut(from) {
            continue;
        }
        let Some((at, NodeKind::Path { path: cut, .. })) = part.clipping_path_index().zip(from.clipping_path().map(|c| &c.kind)) else { continue };
        let copy = from.children().into_iter().flatten().find(|c| !from.clips_by(c));
        let painted = copy.and_then(|copy| {
            let mut copy = (**copy).clone();
            if to_frame != Affine::IDENTITY {
                copy.transform(to_frame, false);
            }
            painted_box(d, &copy)
        });
        if let Some(clip) = Arc::make_mut(part).children_mut().and_then(|c| c.get_mut(at))
            && let NodeKind::Path { path, .. } = &mut Arc::make_mut(clip).kind
            && let Some((drawn, stored)) = upright(&path.transformed(to_frame)).zip(upright(&cut.transformed(to_frame)))
            && drawn_cut(drawn, stored, painted, across)
        {
            *path = cut.clone();
        }
    }
}

/// Whether a graph can have cut a copy with the outline `stored`, where a redraw cuts it with `drawn`: one of the two
/// sides that cross the column, which runs along x when `across`, is on the same line. The other sides lie around what
/// the copy paints in the fonts it was made in, so each can be elsewhere. When the two sides along the column are both
/// off the box `painted` of the stored copy by the same distance, the outline was moved across the column by hand. A
/// symbol in the copy whose art was moved since gives the same picture, and that column stays as it is too.
fn drawn_cut(drawn: Rect, stored: Rect, painted: Option<Rect>, across: bool) -> bool {
    let ends = |r: Rect| if across { (r.x0, r.x1) } else { (r.y0, r.y1) };
    let sides = |r: Rect| if across { (r.y0, r.y1) } else { (r.x0, r.x1) };
    let ((from, to), (low, high)) = (ends(drawn), ends(stored));
    let (left, right) = sides(stored);
    if near(left, right) || !(near(from, low) || near(to, high)) {
        return false;
    }
    painted.map(sides).is_none_or(|(l, r)| near(left, l) || !near(left + (r - l), right))
}

/// The rectangle that outline `p` is, `None` for any other outline and for one that is turned or slanted.
fn upright(p: &PathData) -> Option<Rect> {
    let b = p.bounds()?;
    let points = |p: &PathData| -> Vec<Point> { p.anchors().flat_map(|(_, _, an)| [an.h_in, an.p, an.h_out]).collect() };
    let (corners, own) = (points(&shapes::rectangle(b)), points(p));
    (own.len() == corners.len() && own.iter().zip(&corners).all(|(p, q)| near(p.x, q.x) && near(p.y, q.y))).then_some(b)
}

/// Whether `a` and `b` are the same number, or the same coordinate once the graph that holds it was moved: within
/// [`TOLERANCE`], or within [`ROUNDING`] of `a` far out on an infinite canvas.
fn near(a: f64, b: f64) -> bool {
    a == b || (a - b).abs() <= TOLERANCE.max(ROUNDING * a.abs())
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
    let mut n = d.reid_with_connectors(mark);
    each_mut(&mut n, &mut |n| {
        if let NodeKind::Text(t) = &mut n.kind {
            t.wrap.clear();
        }
    });
    serde_json::to_value(n).ok()
}

/// Whether `a` and `b` are equal but for numbers that are [`near`].
fn same_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x == y || x.as_f64().zip(y.as_f64()).is_some_and(|(x, y)| near(x, y)),
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_value(a, b)),
        (Value::Object(a), Value::Object(b)) => a.len() == b.len() && a.iter().all(|(key, a)| b.get(key).is_some_and(|b| same_value(a, b))),
        _ => a == b,
    }
}
